//! Keeps every gallery source read: one task per enabled source reads it
//! (a folder scan off the UI thread, the provider's listing and its
//! downloads, or a collection's manifest and the few pictures shown
//! next, see [`super::paged`]), sleeps until it is due again and reports
//! into the shared state, which only the UI thread writes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use freya::radio::RadioStation;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::manifest::{self, Orientation};
use super::online::{Collection, Fetcher, KeyNeed, OnlineError};
use super::paged::Follow;
use super::{
    GalleryState, Item, MediaKind, Source, SourceKind, Status, cache, folder, keys::Keys, picture,
};
use crate::state::{AppChannel, AppState};

/// Most online pictures one source keeps.
const MAX_ONLINE: usize = 40;
/// Narrowest web-page picture worth a screen.
const MIN_WEB_WIDTH: i32 = 640;
/// How often the downloads are cleaned up.
const PRUNE_EVERY: Duration = Duration::from_hours(1);

enum Command {
    /// The sources as Settings has them now.
    Sources(Vec<Source>),
    /// Read this source again now (its key changed).
    Refresh(Uuid),
    /// The screen showed this picture.
    Shown(PathBuf),
}

pub(super) enum Update {
    Status(Uuid, Status),
    Items(Uuid, Vec<Item>),
}

type Commands = (
    mpsc::UnboundedSender<Command>,
    Mutex<Option<mpsc::UnboundedReceiver<Command>>>,
);

/// The process's command queue; [`run`] takes the receiving end.
static COMMANDS: LazyLock<Commands> = LazyLock::new(|| {
    let (tx, rx) = mpsc::unbounded_channel();
    (tx, Mutex::new(Some(rx)))
});

fn send(command: Command) {
    if COMMANDS.0.send(command).is_err() {
        tracing::debug!("gallery not running; command dropped");
    }
}

/// Follow the sources as Settings has them now.
pub fn apply(sources: &[Source]) {
    send(Command::Sources(sources.to_vec()));
}

/// Read source `id` again now.
pub fn refresh(id: Uuid) {
    send(Command::Refresh(id));
}

/// The screen is a portrait one.
static PORTRAIT: AtomicBool = AtomicBool::new(false);

/// The screen, turned `screen`, showed the picture at `path`: collections
/// download the next of theirs, turned the same way when they can.
pub fn shown(path: PathBuf, screen: Orientation) {
    PORTRAIT.store(screen == Orientation::Portrait, Ordering::Relaxed);
    send(Command::Shown(path));
}

/// The way the screen showing the gallery is turned, as last told.
#[must_use]
pub fn screen() -> Orientation {
    if PORTRAIT.load(Ordering::Relaxed) {
        Orientation::Portrait
    } else {
        Orientation::Landscape
    }
}

/// A source's task, and where to tell a collection what was shown.
struct Task {
    kind: SourceKind,
    handle: tokio::task::AbortHandle,
    shown: Option<mpsc::UnboundedSender<PathBuf>>,
}

impl Task {
    /// Start following `source`.
    fn start(source: &Source, fetcher: &Fetcher, updates: &mpsc::UnboundedSender<Update>) -> Self {
        let (handle, shown) = if let Some(Ok(collection)) = Collection::of(&source.kind) {
            let (shown_tx, shown) = mpsc::unbounded_channel();
            let task = tokio::spawn(Follow::run(
                source.clone(),
                collection,
                fetcher.clone(),
                updates.clone(),
                shown,
            ));
            (task.abort_handle(), Some(shown_tx))
        } else {
            // A collection link that cannot be read fails like any source.
            let task = tokio::spawn(follow(source.clone(), fetcher.clone(), updates.clone()));
            (task.abort_handle(), None)
        };
        Self {
            kind: source.kind.clone(),
            handle,
            shown,
        }
    }
}

/// Tell the collection that gave the picture at `path` it was shown, and
/// keep the download as recently used.
fn route_shown(gallery: &GalleryState, tasks: &HashMap<Uuid, Task>, path: PathBuf) {
    let owner = gallery
        .items
        .iter()
        .find(|(_, items)| items.iter().any(|i| i.path == path))
        .map(|(id, _)| *id);
    if let Some(shown) = owner
        .and_then(|id| tasks.get(&id))
        .and_then(|task| task.shown.as_ref())
    {
        let _ = shown.send(path.clone());
    }
    if path.starts_with(cache::dir()) {
        // Recently shown downloads are the last the clean-up removes.
        tokio::task::spawn_blocking(move || cache::touch(&path));
    }
}

/// Read the sources and keep them fresh, for as long as the app runs.
/// Runs on the UI thread (it writes the shared state); the reading runs
/// on tokio.
pub async fn run(mut station: RadioStation<AppState, AppChannel>) {
    let Some(mut commands) = COMMANDS
        .1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        tracing::warn!("gallery already running");
        return;
    };
    let fetcher = match Fetcher::new() {
        Ok(fetcher) => fetcher,
        Err(e) => {
            tracing::warn!("gallery without online sources: {e}");
            return;
        }
    };
    tokio::spawn(async {
        loop {
            let _ = tokio::task::spawn_blocking(cache::prune).await;
            tokio::time::sleep(PRUNE_EVERY).await;
        }
    });
    let (updates_tx, mut updates) = mpsc::unbounded_channel::<Update>();
    let mut tasks: HashMap<Uuid, Task> = HashMap::new();
    let start = |source: &Source| Task::start(source, &fetcher, &updates_tx);
    let initial = station
        .peek()
        .settings
        .as_ref()
        .map(|s| s.reception.sources.clone())
        .unwrap_or_default();
    let mut pending = Some(Command::Sources(initial));
    loop {
        let command = if let Some(command) = pending.take() {
            Some(command)
        } else {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => Some(command),
                    None => return,
                },
                update = updates.recv() => {
                    if let Some(update) = update {
                        let mut state = station.write_channel(AppChannel::Gallery);
                        match update {
                            Update::Status(id, status) => state.gallery.set_status(id, status),
                            Update::Items(id, items) => state.gallery.set_items(id, items),
                        }
                    }
                    None
                }
            }
        };
        match command {
            None => {}
            Some(Command::Sources(sources)) => {
                let all: Vec<Uuid> = sources.iter().map(|s| s.id).collect();
                tokio::task::spawn_blocking(move || manifest::retain(&all));
                let wanted: HashMap<Uuid, &Source> = sources
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|s| (s.id, s))
                    .collect();
                let gone: Vec<Uuid> = tasks
                    .iter()
                    .filter(|(id, task)| wanted.get(id).is_none_or(|s| s.kind != task.kind))
                    .map(|(id, _)| *id)
                    .collect();
                if !gone.is_empty() {
                    let mut state = station.write_channel(AppChannel::Gallery);
                    for id in gone {
                        if let Some(task) = tasks.remove(&id) {
                            task.handle.abort();
                        }
                        state.gallery.forget(id);
                    }
                }
                for (id, source) in wanted {
                    tasks.entry(id).or_insert_with(|| start(source));
                }
            }
            Some(Command::Refresh(id)) => {
                let source = station
                    .peek()
                    .settings
                    .as_ref()
                    .and_then(|s| s.reception.sources.iter().find(|s| s.id == id).cloned());
                if let Some(task) = tasks.remove(&id) {
                    task.handle.abort();
                }
                if let Some(source) = source.filter(|s| s.enabled) {
                    tasks.insert(id, start(&source));
                }
            }
            Some(Command::Shown(path)) => route_shown(&station.peek().gallery, &tasks, path),
        }
    }
}

/// Read `source` now and again whenever it is due.
async fn follow(source: Source, fetcher: Fetcher, updates: mpsc::UnboundedSender<Update>) {
    let _ = updates.send(Update::Status(source.id, Status::Loading));
    loop {
        match read(&source, &fetcher).await {
            Ok(items) => {
                let photos = items.iter().filter(|i| i.kind == MediaKind::Photo).count();
                let videos = items.len() - photos;
                let _ = updates.send(Update::Items(source.id, items));
                let _ = updates.send(Update::Status(source.id, Status::Ready { photos, videos }));
            }
            Err(message) => {
                tracing::info!(source = %source.name, "gallery source: {message}");
                let _ = updates.send(Update::Status(source.id, Status::Failed(message)));
            }
        }
        tokio::time::sleep(source.kind.refresh_every()).await;
    }
}

/// The pictures of `source` now, or what to tell the user.
async fn read(source: &Source, fetcher: &Fetcher) -> Result<Vec<Item>, String> {
    if let SourceKind::Folder {
        path,
        subfolders,
        videos,
    } = &source.kind
    {
        let (path, subfolders, videos) = (path.clone(), *subfolders, *videos);
        let scan = tokio::task::spawn_blocking(move || folder::scan(&path, subfolders, videos))
            .await
            .map_err(|e| format!("Couldn't read the folder: {e}"))?
            .map_err(|e| format!("Couldn't read the folder: {e}"))?;
        if scan.items.is_empty() {
            return Err("No photos in this folder.".to_owned());
        }
        return Ok(scan.items);
    }
    let Some(provider) = source.kind.provider() else {
        return Ok(Vec::new());
    };
    let reach = |e: &OnlineError| format!("Couldn't reach {}: {e}", provider.service());
    let key = match provider.key() {
        KeyNeed::None => None,
        KeyNeed::Required => Keys::get().load_for(source).await,
    };
    let remotes = fetcher
        .list(&source.kind, key.as_deref())
        .await
        .map_err(|e| reach(&e))?;
    let web = matches!(source.kind, SourceKind::WebPage { .. });
    let mut items = Vec::new();
    let mut first_error = None;
    for remote in remotes {
        if items.len() >= MAX_ONLINE {
            break;
        }
        match cache::fetch(fetcher, &remote).await {
            Ok(path) => {
                if web && !wide_enough(&path).await {
                    continue;
                }
                items.push(Item {
                    path,
                    kind: MediaKind::Photo,
                    title: remote.title.clone(),
                });
            }
            Err(e) => {
                tracing::debug!(url = %remote.url, "gallery download: {e}");
                first_error.get_or_insert(e);
            }
        }
    }
    match (items.is_empty(), first_error) {
        (true, Some(e)) => Err(reach(&e)),
        (true, None) => Err(reach(&OnlineError::Empty)),
        (false, _) => Ok(items),
    }
}

/// Whether the picture at `path` is at least a screen picture wide.
async fn wide_enough(path: &std::path::Path) -> bool {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| picture::dimensions(&bytes))
            .is_some_and(|(w, _)| w >= MIN_WEB_WIDTH)
    })
    .await
    .unwrap_or(false)
}
