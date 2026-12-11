//! Keeps a collection source (an Unsplash collection, an Immich album)
//! showing: its manifest filled a page at a time within the provider's
//! request budget and checked again now and then, and a few of its
//! pictures, drawn at random, downloaded ahead of the screen. Each one
//! the screen shows is replaced by the next draw.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tokio::sync::mpsc;

use super::manifest::{self, Entry, Manifest};
use super::online::{self, Collection, Fetcher, OnlineError};
use super::refresh::Update;
use super::{Item, MediaKind, Source, Status, budget, cache, keys::Keys};

/// Pictures of one source downloaded ahead of the screen.
const AHEAD: usize = 4;
/// The pause between pages while a manifest fills, so every source of a
/// provider gets its share of the budget.
const PAGE_PAUSE: Duration = Duration::from_mins(2);
/// The wait before trying again after a failure.
const RETRY: Duration = Duration::from_mins(30);
/// Most pages of an Immich album read at once (1000 assets each).
const IMMICH_PAGES: u32 = 50;

/// A downloaded picture waiting for its turn on screen.
struct Held {
    entry: Entry,
    item: Item,
}

/// What the screen tells a collection.
pub(super) enum Notice {
    /// It showed the picture at this path.
    Shown(PathBuf),
    /// It turned (see [`super::screen`]).
    Turned,
}

/// One collection source being followed.
pub(super) struct Follow {
    source: Source,
    collection: Collection,
    key: String,
    fetcher: Fetcher,
    updates: mpsc::UnboundedSender<Update>,
    manifest: Manifest,
    path: PathBuf,
    held: Vec<Held>,
    /// The pictures the screen was last given.
    published: Vec<PathBuf>,
    /// The provider's request limit is spent until then.
    limited: Option<SystemTime>,
    /// What the last read failed with.
    failed: Option<OnlineError>,
}

impl Follow {
    /// Follow `source`, reading `collection`, until the task is dropped;
    /// `notices` say what the screen showed and when it turned.
    pub(super) async fn run(
        source: Source,
        collection: Collection,
        fetcher: Fetcher,
        updates: mpsc::UnboundedSender<Update>,
        mut notices: mpsc::UnboundedReceiver<Notice>,
    ) {
        let _ = updates.send(Update::Status(source.id, Status::Loading));
        let key = Keys::get().load_for(&source).await.unwrap_or_default();
        if key.is_empty() {
            let status = Status::Failed(reach(&source, &OnlineError::MissingKey));
            let _ = updates.send(Update::Status(source.id, status));
            return;
        }
        let path = manifest::path_for(source.id);
        let name = collection.name();
        let manifest = {
            let (path, name) = (path.clone(), name.clone());
            tokio::task::spawn_blocking(move || Manifest::load(&path, &name))
        }
        .await
        .unwrap_or_else(|_| Manifest::new(name));
        let mut follow = Self {
            source,
            collection,
            key,
            fetcher,
            updates,
            manifest,
            path,
            held: Vec::new(),
            published: Vec::new(),
            limited: None,
            failed: None,
        };
        loop {
            let wait = follow.list().await;
            follow.top_up().await;
            follow.report();
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => break,
                    notice = notices.recv() => {
                        match notice {
                            Some(Notice::Shown(path)) => follow.shown(&path),
                            Some(Notice::Turned) => follow.turned(),
                            None => return,
                        }
                        follow.top_up().await;
                        follow.report();
                    }
                }
            }
        }
    }

    /// Read what is due of the collection; how long until more is.
    async fn list(&mut self) -> Duration {
        let now = SystemTime::now();
        self.failed = None;
        self.limited = None;
        let every = self.source.kind.refresh_every();
        if self.manifest.complete {
            if !self.manifest.due(now, every) {
                return wait_until(self.manifest.next_check(now, every));
            }
            if let Err(wait) = self.check().await {
                return wait;
            }
            if self.manifest.complete {
                self.save();
                return every;
            }
        }
        let turn = match self.collection {
            // One page a turn: Unsplash's hour goes round every source.
            Collection::Unsplash { .. } => 1,
            Collection::Immich { .. } => IMMICH_PAGES,
        };
        for _ in 0..turn {
            if self.manifest.complete {
                break;
            }
            if let Err(wait) = self.spend() {
                self.save();
                return wait;
            }
            let page = self.manifest.pages + 1;
            match self.fetcher.page(&self.collection, page, &self.key).await {
                Ok(paged) => {
                    self.observe(paged.left);
                    self.manifest.add_page(paged.page, SystemTime::now());
                }
                Err(e) => {
                    self.save();
                    return self.fail(e);
                }
            }
        }
        self.save();
        if self.manifest.complete {
            every
        } else {
            PAGE_PAUSE
        }
    }

    /// Ask whether the complete collection changed; a changed one starts
    /// a new pass.
    async fn check(&mut self) -> Result<(), Duration> {
        if let Collection::Immich { .. } = self.collection {
            // A server of the user's own: read the album again.
            self.manifest.relist();
            return Ok(());
        }
        self.spend()?;
        match self.fetcher.stamp(&self.collection, &self.key).await {
            Ok(Some(stamp)) => {
                self.observe(stamp.left);
                self.manifest
                    .check(stamp.total, stamp.mark, SystemTime::now());
                Ok(())
            }
            Ok(None) => {
                self.manifest.relist();
                Ok(())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// Take a request from the provider's budget, or say how long until
    /// one is left.
    fn spend(&mut self) -> Result<(), Duration> {
        let Collection::Unsplash { .. } = self.collection else {
            return Ok(());
        };
        budget::unsplash().take(SystemTime::now()).map_err(|until| {
            self.limited = Some(until);
            wait_until(until)
        })
    }

    fn observe(&self, left: Option<u32>) {
        if let (Collection::Unsplash { .. }, Some(left)) = (&self.collection, left) {
            budget::unsplash().observe(SystemTime::now(), left);
        }
    }

    /// Note why a read failed; how long until the next try.
    fn fail(&mut self, e: OnlineError) -> Duration {
        if e == OnlineError::RateLimited {
            let now = SystemTime::now();
            let until = match self.collection {
                Collection::Unsplash { .. } => {
                    let mut budget = budget::unsplash();
                    budget.refused(now);
                    budget.take(now).err()
                }
                Collection::Immich { .. } => None,
            }
            .unwrap_or(now + RETRY);
            self.limited = Some(until);
            return wait_until(until);
        }
        tracing::info!(source = %self.source.name, "gallery source: {e}");
        self.failed = Some(e);
        RETRY
    }

    /// Download pictures until [`AHEAD`] wait for the screen, and give
    /// the screen the ones that do.
    async fn top_up(&mut self) {
        self.draw().await;
        let paths: Vec<PathBuf> = self.held.iter().map(|h| h.item.path.clone()).collect();
        if paths != self.published {
            let items = self.held.iter().map(|h| h.item.clone()).collect();
            let _ = self.updates.send(Update::Items(self.source.id, items));
            self.published = paths;
        }
    }

    /// Download the next draws of the manifest.
    async fn draw(&mut self) {
        let want = AHEAD.saturating_sub(self.held.len());
        if want == 0 || self.manifest.entries.is_empty() {
            return;
        }
        let downloaded = tokio::task::spawn_blocking(cache::downloaded)
            .await
            .unwrap_or_default();
        let held: Vec<String> = self.held.iter().map(|h| h.entry.id.clone()).collect();
        let picks = self.manifest.pick(
            want,
            super::screen(),
            &held,
            |entry| downloaded.contains(&cache::name(&entry.url)),
            online::random_below,
        );
        let mut first_error = None;
        for entry in picks {
            let remote = self.collection.remote(&entry, &self.key);
            match cache::fetch(&self.fetcher, &remote).await {
                Ok(path) => {
                    let item = Item {
                        path,
                        kind: MediaKind::Photo,
                        title: entry.title.clone(),
                    };
                    self.held.push(Held { entry, item });
                }
                Err(e) => {
                    tracing::debug!(url = %remote.url, "gallery download: {e}");
                    // Not drawn again this round.
                    self.manifest.shown(&entry.id);
                    first_error.get_or_insert(e);
                }
            }
        }
        if self.held.is_empty()
            && let Some(e) = first_error
        {
            self.failed.get_or_insert(e);
        }
    }

    /// The screen showed `path`: it makes room for the next draw.
    fn shown(&mut self, path: &Path) {
        let Some(at) = self.held.iter().position(|h| h.item.path == path) else {
            return;
        };
        let held = self.held.remove(at);
        self.manifest.shown(&held.entry.id);
        self.save();
    }

    /// The screen turned: pictures waiting that no longer suit it make
    /// room for ones that do, when the collection has any.
    fn turned(&mut self) {
        let screen = super::screen();
        if self.manifest.entries.iter().any(|e| e.fits(screen)) {
            self.held.retain(|h| h.entry.fits(screen));
        }
    }

    fn report(&self) {
        let empty = self.manifest.complete && self.manifest.entries.is_empty();
        let failed = match &self.failed {
            Some(e) => Some(reach(&self.source, e)),
            None if empty => Some(reach(&self.source, &OnlineError::Empty)),
            None => None,
        };
        let status = status(&self.manifest, self.limited, failed);
        let _ = self.updates.send(Update::Status(self.source.id, status));
    }

    /// Write the manifest off the async thread.
    fn save(&self) {
        let (manifest, path) = (self.manifest.clone(), self.path.clone());
        tokio::task::spawn_blocking(move || {
            if let Err(e) = manifest.save(&path) {
                tracing::debug!(path = %path.display(), "gallery manifest: {e}");
            }
        });
    }
}

/// "Couldn't reach Unsplash: …".
fn reach(source: &Source, e: &OnlineError) -> String {
    let service = source.kind.provider().map_or("the source", |p| p.service());
    format!("Couldn't reach {service}: {e}")
}

/// The time from now until `at`.
fn wait_until(at: SystemTime) -> Duration {
    at.duration_since(SystemTime::now()).unwrap_or_default()
}

/// Where a collection source stands: why its last read failed, that it
/// waits for the provider's limit, how far its manifest is, or its size.
fn status(manifest: &Manifest, limited: Option<SystemTime>, failed: Option<String>) -> Status {
    if let Some(why) = failed {
        return Status::Failed(why);
    }
    if let Some(until) = limited {
        return Status::Limited { until };
    }
    if manifest.complete {
        return Status::Ready {
            photos: manifest.total.unwrap_or(manifest.entries.len()),
            videos: 0,
        };
    }
    match manifest.total {
        Some(total) if manifest.relisting() => Status::Ready {
            photos: total,
            videos: 0,
        },
        Some(total) => Status::Listing {
            total,
            listed: manifest.entries.len(),
        },
        None => Status::Loading,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::manifest::Page;

    fn page(n: usize, total: usize, last: bool) -> Page {
        Page {
            entries: (0..n)
                .map(|i| Entry {
                    id: format!("{total}-{i}"),
                    url: String::new(),
                    title: String::new(),
                    width: 0,
                    height: 0,
                })
                .collect(),
            total: Some(total),
            last,
        }
    }

    #[test]
    fn status_follows_the_manifest() {
        let now = SystemTime::UNIX_EPOCH;
        let mut manifest = Manifest::new("unsplash:1");
        assert_eq!(status(&manifest, None, None), Status::Loading);
        manifest.add_page(page(30, 312, false), now);
        assert_eq!(
            status(&manifest, None, None),
            Status::Listing {
                total: 312,
                listed: 30
            }
        );
        assert_eq!(
            status(&manifest, Some(now), None),
            Status::Limited { until: now }
        );
        assert_eq!(
            status(
                &manifest,
                Some(now),
                Some("Couldn't reach Unsplash".to_owned())
            ),
            Status::Failed("Couldn't reach Unsplash".to_owned())
        );
        manifest.add_page(page(2, 312, true), now);
        assert_eq!(
            status(&manifest, None, None),
            Status::Ready {
                photos: 312,
                videos: 0
            }
        );
        // Read again after a change: the known pictures keep showing.
        manifest.check(320, None, now);
        assert_eq!(
            status(&manifest, None, None),
            Status::Ready {
                photos: 312,
                videos: 0
            }
        );
    }
}
