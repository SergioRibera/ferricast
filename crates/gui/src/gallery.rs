//! The reception screen's gallery: the sources the user lists in
//! Settings · Receiver (folders on this computer and online providers),
//! the pictures each one yields, and the task that keeps them fresh.
//!
//! Sources are settings ([`crate::config::Reception::sources`]); their
//! API keys are not, they live in the system keyring ([`keys`]). Online
//! pictures are downloaded into the istmo cache folder, so the screen
//! only ever shows local files.

mod budget;
mod cache;
pub mod folder;
pub mod keys;
pub mod luma;
pub mod manifest;
pub mod online;
mod paged;
pub mod picture;
mod refresh;
pub mod video;

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use cache::Limits;
pub use manifest::Orientation;
pub use online::Provider;
pub use refresh::{apply, cache_usage, clear_cache, limit, refresh, run, screen, shown, turn};

/// Whether `path` is a downloaded online picture.
#[must_use]
pub fn is_download(path: &std::path::Path) -> bool {
    path.starts_with(cache::dir())
}

/// One entry of Settings › Gallery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: Uuid,
    pub name: String,
    pub enabled: bool,
    #[serde(flatten)]
    pub kind: SourceKind,
}

impl Source {
    /// A new, enabled source.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: SourceKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            enabled: true,
            kind,
        }
    }
}

/// Where a source's pictures come from. Secrets are not part of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceKind {
    /// A folder on this computer.
    Folder {
        path: PathBuf,
        subfolders: bool,
        videos: bool,
    },
    /// Bing's image of the day (the last eight).
    Bing,
    /// NASA's Astronomy Picture of the Day.
    Nasa,
    /// Wikimedia Commons' Picture of the day (the last eight).
    Wikimedia,
    /// Public-domain artworks of the Art Institute of Chicago matching a
    /// search.
    ArtInstitute { search: String },
    /// Open Access artworks of The Met matching a search.
    Met { search: String },
    /// An Unsplash collection, by id or URL.
    Unsplash { collection: String },
    /// Pexels photos matching a search; the curated ones without one.
    Pexels { search: String },
    /// An album on an Immich server.
    Immich { server: String, album: String },
    /// The pictures of a web page.
    WebPage { url: String },
}

impl SourceKind {
    /// The online provider behind the source; `None` for a folder.
    #[must_use]
    pub const fn provider(&self) -> Option<Provider> {
        match self {
            Self::Folder { .. } => None,
            Self::Bing => Some(Provider::Bing),
            Self::Nasa => Some(Provider::Nasa),
            Self::Wikimedia => Some(Provider::Wikimedia),
            Self::ArtInstitute { .. } => Some(Provider::ArtInstitute),
            Self::Met { .. } => Some(Provider::Met),
            Self::Unsplash { .. } => Some(Provider::Unsplash),
            Self::Pexels { .. } => Some(Provider::Pexels),
            Self::Immich { .. } => Some(Provider::Immich),
            Self::WebPage { .. } => Some(Provider::WebPage),
        }
    }

    /// How often the source is read again; for a collection, how often
    /// it is checked for changes once listed.
    #[must_use]
    pub const fn refresh_every(&self) -> Duration {
        match self {
            // A new picture, or another sample of a museum's works, a day;
            // an Unsplash collection rarely changes.
            Self::Bing
            | Self::Nasa
            | Self::Wikimedia
            | Self::ArtInstitute { .. }
            | Self::Met { .. }
            | Self::Unsplash { .. } => Duration::from_hours(24),
            Self::Folder { .. }
            | Self::Pexels { .. }
            | Self::Immich { .. }
            | Self::WebPage { .. } => Duration::from_hours(1),
        }
    }
}

/// A photo or a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Photo,
    Video,
}

/// One picture the screen can show: a local file (online pictures are
/// downloaded first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub kind: MediaKind,
    /// What the picture shows, for the credit line; may be empty.
    pub title: String,
}

/// Where a source stands, for its row in Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Not read yet, or being read for the first time.
    #[default]
    Loading,
    /// Read: how many photos and videos it gave (for a collection, how
    /// many photos it holds).
    Ready { photos: usize, videos: usize },
    /// A collection still being listed a page at a time: how many photos
    /// it holds and how many are listed so far.
    Listing { total: usize, listed: usize },
    /// The provider's request limit is spent; reading resumes at `until`
    /// and the pictures it gave before stay.
    Limited { until: SystemTime },
    /// The last read failed; the pictures it gave before stay.
    Failed(String),
}

/// The gallery as the screen and Settings see it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GalleryState {
    /// The pictures of every enabled source, by source.
    pub items: Vec<(Uuid, Vec<Item>)>,
    /// Each source's status, by id.
    pub status: Vec<(Uuid, Status)>,
}

impl GalleryState {
    #[must_use]
    pub fn status_of(&self, id: Uuid) -> Status {
        self.status
            .iter()
            .find_map(|(s, status)| (*s == id).then(|| status.clone()))
            .unwrap_or_default()
    }

    /// Pictures of source `id`.
    #[must_use]
    pub fn items_of(&self, id: Uuid) -> &[Item] {
        self.items
            .iter()
            .find_map(|(s, items)| (*s == id).then_some(items.as_slice()))
            .unwrap_or_default()
    }

    /// Every picture to show, with the name of the source it came from,
    /// in source order.
    #[must_use]
    pub fn playlist<'a>(&'a self, sources: &'a [Source]) -> Vec<(&'a Item, &'a str)> {
        sources
            .iter()
            .filter(|s| s.enabled)
            .flat_map(|s| {
                self.items_of(s.id)
                    .iter()
                    .map(|item| (item, s.name.as_str()))
            })
            .collect()
    }

    pub(crate) fn set_status(&mut self, id: Uuid, status: Status) {
        match self.status.iter_mut().find(|(s, _)| *s == id) {
            Some((_, slot)) => *slot = status,
            None => self.status.push((id, status)),
        }
    }

    pub(crate) fn set_items(&mut self, id: Uuid, items: Vec<Item>) {
        match self.items.iter_mut().find(|(s, _)| *s == id) {
            Some((_, slot)) => *slot = items,
            None => self.items.push((id, items)),
        }
    }

    pub(crate) fn forget(&mut self, id: Uuid) {
        self.items.retain(|(s, _)| *s != id);
        self.status.retain(|(s, _)| *s != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_store_as_json_without_secrets() {
        let sources = vec![
            Source::new(
                "Wallpapers",
                SourceKind::Folder {
                    path: PathBuf::from("/pictures/walls"),
                    subfolders: true,
                    videos: true,
                },
            ),
            Source::new("Bing image of the day", SourceKind::Bing),
            Source::new(
                "Mountains",
                SourceKind::Unsplash {
                    collection: "1319040".to_owned(),
                },
            ),
            Source::new(
                "Trips 2025",
                SourceKind::Immich {
                    server: "https://photos.example".to_owned(),
                    album: "2b0a6b8e-8c1a-4d55-9d7e-6a0b0f6c1e22".to_owned(),
                },
            ),
        ];
        let json = serde_json::to_string(&sources).expect("sources serialise");
        for secret_word in ["key", "token", "password", "secret"] {
            assert!(!json.to_lowercase().contains(secret_word), "{json}");
        }
        assert!(json.contains(r#""kind":"folder""#), "{json}");
        assert!(
            json.contains(r#""kind":"unsplash","collection":"1319040""#),
            "{json}"
        );
        let back: Vec<Source> = serde_json::from_str(&json).expect("sources parse");
        assert_eq!(back, sources);
    }

    #[test]
    fn the_playlist_skips_disabled_sources() {
        let mut on = Source::new("on", SourceKind::Bing);
        let mut off = Source::new("off", SourceKind::Nasa);
        off.enabled = false;
        on.enabled = true;
        let photo = |name: &str| Item {
            path: PathBuf::from(name),
            kind: MediaKind::Photo,
            title: String::new(),
        };
        let mut state = GalleryState::default();
        state.set_items(on.id, vec![photo("a"), photo("b")]);
        state.set_items(off.id, vec![photo("c")]);
        let sources = [on, off];
        let names: Vec<_> = state
            .playlist(&sources)
            .into_iter()
            .map(|(item, source)| (item.path.to_string_lossy().into_owned(), source))
            .collect();
        assert_eq!(names, [("a".to_owned(), "on"), ("b".to_owned(), "on")]);
    }
}
