//! What a collection holds, kept between runs: sources whose pictures
//! are a fixed set read a page at a time (an Unsplash collection, an
//! Immich album) list it once into a manifest under
//! `<cache>/gallery/manifests/<source id>.json`, check it again now and
//! then, and download only the few pictures the screen shows next.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The way a screen or a picture is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Landscape,
    Portrait,
}

impl Orientation {
    /// The orientation of a `width × height` box.
    #[must_use]
    pub fn of(width: f32, height: f32) -> Self {
        if height > width {
            Self::Portrait
        } else {
            Self::Landscape
        }
    }
}

/// One picture of a collection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The provider's stable id for it.
    pub id: String,
    /// The picture at screen size.
    pub url: String,
    /// What it shows, for the credit line.
    pub title: String,
    /// Its pixel size; 0 when the provider does not say.
    pub width: u32,
    pub height: u32,
}

impl Entry {
    /// Whether it suits a screen turned `screen`: square-ish pictures and
    /// those of unknown size suit both.
    #[must_use]
    pub fn fits(&self, screen: Orientation) -> bool {
        if self.width == 0 || self.height == 0 {
            return true;
        }
        let ratio = f64::from(self.width) / f64::from(self.height);
        match screen {
            Orientation::Landscape => ratio >= 0.9,
            Orientation::Portrait => ratio <= 1.1,
        }
    }
}

/// One page of a collection, as the provider gave it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// How many pictures the provider says the collection holds.
    pub total: Option<usize>,
    /// No page follows it.
    pub last: bool,
}

/// What a collection holds, as far as it has been read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The collection it lists (`unsplash:<id>`), so an edited source
    /// starts over.
    of: String,
    pub entries: Vec<Entry>,
    /// How many pictures the provider says it holds.
    pub total: Option<usize>,
    /// Pages read in the current pass.
    pub pages: u32,
    /// Every page has been read.
    pub complete: bool,
    /// When the whole collection was last read or confirmed unchanged.
    pub checked: Option<SystemTime>,
    /// The provider's mark of the collection's version, compared on a check.
    pub stamp: Option<String>,
    /// The pages of a new pass after the collection changed; they replace
    /// `entries` once every page is read, so the screen keeps the old ones
    /// meanwhile.
    incoming: Option<Vec<Entry>>,
    /// Ids shown in this round; a round ends once every fitting picture
    /// has been shown.
    seen: BTreeSet<String>,
}

impl Manifest {
    /// An empty manifest of collection `of`.
    #[must_use]
    pub fn new(of: impl Into<String>) -> Self {
        Self {
            of: of.into(),
            entries: Vec::new(),
            total: None,
            pages: 0,
            complete: false,
            checked: None,
            stamp: None,
            incoming: None,
            seen: BTreeSet::new(),
        }
    }

    /// The manifest saved at `path`, or a new one when there is none, it
    /// cannot be read or it lists another collection.
    #[must_use]
    pub fn load(path: &Path, of: &str) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|json| serde_json::from_slice::<Self>(&json).ok())
            .filter(|saved| saved.of == of)
            .unwrap_or_else(|| Self::new(of))
    }

    /// Save it at `path`: written aside and renamed, so a cut write never
    /// leaves half a manifest.
    ///
    /// # Errors
    /// The folder or the file could not be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;
        let partial = path.with_extension("tmp");
        std::fs::write(&partial, json)?;
        std::fs::rename(&partial, path)
    }

    /// Add the next page, read at `now`.
    pub fn add_page(&mut self, page: Page, now: SystemTime) {
        self.pages += 1;
        if page.total.is_some() {
            self.total = page.total;
        }
        let last = page.last || page.entries.is_empty();
        let into = self.incoming.as_mut().unwrap_or(&mut self.entries);
        for entry in page.entries {
            if !into.iter().any(|known| known.id == entry.id) {
                into.push(entry);
            }
        }
        if last {
            if let Some(incoming) = self.incoming.take() {
                self.entries = incoming;
            }
            self.complete = true;
            self.checked = Some(now);
            if self.total.is_none() {
                self.total = Some(self.entries.len());
            }
        }
    }

    /// Whether a complete manifest is due a check, `every` after the last.
    #[must_use]
    pub fn due(&self, now: SystemTime, every: Duration) -> bool {
        self.complete
            && self
                .checked
                .and_then(|at| at.checked_add(every))
                .is_none_or(|next| next <= now)
    }

    /// When the next check is due; `now` when it already is.
    #[must_use]
    pub fn next_check(&self, now: SystemTime, every: Duration) -> SystemTime {
        self.checked
            .and_then(|at| at.checked_add(every))
            .map_or(now, |next| next.max(now))
    }

    /// The provider's answer to a check at `now`: `total` pictures,
    /// version `stamp`. A changed collection is read again from its
    /// first page.
    pub fn check(&mut self, total: usize, stamp: Option<String>, now: SystemTime) {
        if self.total == Some(total) && self.stamp == stamp {
            self.checked = Some(now);
        } else {
            self.stamp = stamp;
            self.relist();
        }
    }

    /// Read every page again; the entries known stay until the new pass
    /// is complete.
    pub fn relist(&mut self) {
        self.pages = 0;
        self.complete = false;
        self.incoming = Some(Vec::new());
    }

    /// Whether a new pass is reading a changed collection again.
    #[must_use]
    pub const fn relisting(&self) -> bool {
        self.incoming.is_some()
    }

    /// Picture `id` was shown.
    pub fn shown(&mut self, id: &str) {
        self.seen.insert(id.to_owned());
    }

    /// Up to `n` pictures to download next, none of them in `held`:
    /// pictures that suit the `screen` when there are any (else any
    /// picture), not shown in this round, the ones `cached` already
    /// first, in the order `random_below` shuffles them.
    #[must_use]
    pub fn pick(
        &mut self,
        n: usize,
        screen: Orientation,
        held: &[String],
        cached: impl Fn(&Entry) -> bool,
        random_below: impl FnMut(usize) -> usize,
    ) -> Vec<Entry> {
        let entries = &self.entries;
        let seen = &mut self.seen;
        let fit: Vec<&Entry> = entries.iter().filter(|e| e.fits(screen)).collect();
        let fitting = if fit.is_empty() {
            entries.iter().collect()
        } else {
            fit
        };
        let open = |seen: &BTreeSet<String>| -> Vec<Entry> {
            fitting
                .iter()
                .filter(|e| !seen.contains(&e.id) && !held.contains(&e.id))
                .map(|e| (*e).clone())
                .collect()
        };
        let mut candidates = open(seen);
        if candidates.is_empty() {
            // Every fitting picture was shown: a new round.
            seen.clear();
            candidates = open(seen);
        }
        Self::draw(candidates, n, cached, random_below)
    }

    /// `n` of `candidates`, shuffled, the cached ones first.
    fn draw(
        mut candidates: Vec<Entry>,
        n: usize,
        cached: impl Fn(&Entry) -> bool,
        mut random_below: impl FnMut(usize) -> usize,
    ) -> Vec<Entry> {
        for i in (1..candidates.len()).rev() {
            candidates.swap(i, random_below(i + 1));
        }
        // Stable: the shuffle holds within each group.
        candidates.sort_by_key(|e| !cached(e));
        candidates.truncate(n);
        candidates
    }
}

/// The folder manifests are kept in.
#[must_use]
pub fn dir() -> PathBuf {
    super::cache::dir().join("manifests")
}

/// Where source `id`'s manifest is kept.
#[must_use]
pub fn path_for(id: Uuid) -> PathBuf {
    dir().join(format!("{id}.json"))
}

/// Remove the manifests of sources not in `keep`. Blocking.
pub fn retain(keep: &[Uuid]) {
    retain_in(&dir(), keep);
}

fn retain_in(dir: &Path, keep: &[Uuid]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let kept = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| Uuid::parse_str(stem).ok())
            .is_some_and(|id| keep.contains(&id));
        if !kept && let Err(e) = std::fs::remove_file(&path) {
            tracing::debug!(path = %path.display(), "gallery manifest: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, width: u32, height: u32) -> Entry {
        Entry {
            id: id.to_owned(),
            url: format!("https://images.example/{id}"),
            title: format!("Photo {id}"),
            width,
            height,
        }
    }

    fn page(ids: &[&str], total: Option<usize>, last: bool) -> Page {
        Page {
            entries: ids.iter().map(|id| entry(id, 3000, 2000)).collect(),
            total,
            last,
        }
    }

    /// Always the first choice: no shuffle.
    fn first(_: usize) -> usize {
        0
    }

    fn ids(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[test]
    fn round_trips_through_an_atomic_write() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("manifests").join("a.json");
        let mut manifest = Manifest::new("unsplash:1");
        manifest.add_page(page(&["a", "b"], Some(40), false), SystemTime::UNIX_EPOCH);
        manifest.shown("a");
        manifest.save(&path).expect("manifest saves");
        assert!(!path.with_extension("tmp").exists());
        assert_eq!(Manifest::load(&path, "unsplash:1"), manifest);
        // Another collection, or a broken file, starts over.
        assert_eq!(
            Manifest::load(&path, "unsplash:2"),
            Manifest::new("unsplash:2")
        );
        std::fs::write(&path, b"{").expect("write");
        assert_eq!(
            Manifest::load(&path, "unsplash:1"),
            Manifest::new("unsplash:1")
        );
    }

    #[test]
    fn pages_fill_it_until_the_last() {
        let now = SystemTime::UNIX_EPOCH;
        let mut manifest = Manifest::new("unsplash:1");
        manifest.add_page(page(&["a", "b"], Some(3), false), now);
        assert!(!manifest.complete);
        // A photo listed twice across pages is kept once.
        manifest.add_page(page(&["b", "c"], None, true), now);
        assert!(manifest.complete);
        assert_eq!(ids(&manifest.entries), ["a", "b", "c"]);
        assert_eq!((manifest.pages, manifest.total), (2, Some(3)));
        assert_eq!(manifest.checked, Some(now));
    }

    #[test]
    fn a_changed_collection_is_read_again_behind_the_old_entries() {
        let day = Duration::from_hours(24);
        let start = SystemTime::UNIX_EPOCH;
        let mut manifest = Manifest::new("unsplash:1");
        manifest.add_page(page(&["a", "b"], Some(2), true), start);
        manifest.stamp = Some("v1".to_owned());
        assert!(!manifest.due(start + day / 2, day));
        assert!(manifest.due(start + day, day));
        assert_eq!(manifest.next_check(start, day), start + day);

        manifest.check(2, Some("v1".to_owned()), start + day);
        assert!(manifest.complete);
        assert_eq!(manifest.checked, Some(start + day));

        manifest.check(3, Some("v2".to_owned()), start + day * 2);
        assert!(!manifest.complete);
        assert_eq!(manifest.pages, 0);
        manifest.add_page(page(&["c", "a"], Some(3), false), start);
        // The old entries stay until the new pass ends.
        assert_eq!(ids(&manifest.entries), ["a", "b"]);
        manifest.add_page(page(&["d"], None, true), start);
        assert_eq!(ids(&manifest.entries), ["c", "a", "d"]);
    }

    #[test]
    fn picks_prefer_the_screen_orientation() {
        let mut manifest = Manifest::new("x");
        manifest.entries = vec![
            entry("wide", 3000, 2000),
            entry("tall", 2000, 3000),
            entry("square", 2000, 2000),
            entry("unknown", 0, 0),
        ];
        let picked = manifest.pick(9, Orientation::Landscape, &[], |_| false, first);
        assert_eq!(ids(&picked).len(), 3);
        assert!(!ids(&picked).contains(&"tall"));
        let picked = manifest.pick(9, Orientation::Portrait, &[], |_| false, first);
        assert!(!ids(&picked).contains(&"wide"));
        assert_eq!(Orientation::of(1080., 1920.), Orientation::Portrait);
    }

    #[test]
    fn a_portrait_only_collection_still_shows() {
        let mut manifest = Manifest::new("x");
        manifest.entries = vec![entry("a", 1000, 3000), entry("b", 1000, 3000)];
        let picked = manifest.pick(1, Orientation::Landscape, &[], |_| false, first);
        assert_eq!(picked.len(), 1);
    }

    #[test]
    fn picks_go_round_the_whole_collection() {
        let mut manifest = Manifest::new("x");
        manifest.entries = ["a", "b", "c"].map(|id| entry(id, 3000, 2000)).to_vec();
        let held = vec!["a".to_owned()];
        // Not what is held, the cached ones first.
        let picked = manifest.pick(9, Orientation::Landscape, &held, |e| e.id == "c", first);
        assert_eq!(ids(&picked), ["c", "b"]);
        manifest.shown("b");
        manifest.shown("c");
        // Every picture not held was shown: a new round.
        let picked = manifest.pick(9, Orientation::Landscape, &held, |_| false, first);
        assert_eq!(picked.len(), 2);
        assert!(manifest.seen.is_empty());
    }

    #[test]
    fn removes_manifests_of_gone_sources() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (kept, gone) = (Uuid::new_v4(), Uuid::new_v4());
        for id in [kept, gone] {
            std::fs::write(dir.path().join(format!("{id}.json")), b"{}").expect("write");
        }
        retain_in(dir.path(), &[kept]);
        assert!(dir.path().join(format!("{kept}.json")).exists());
        assert!(!dir.path().join(format!("{gone}.json")).exists());
    }
}
