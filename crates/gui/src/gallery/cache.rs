//! Online pictures downloaded into the istmo cache folder
//! (`<cache>/gallery/<hash>.<ext>`), each once, kept while used: past
//! the retention the user chose, or past the size cap, the least
//! recently used go first.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use super::online::{Fetcher, OnlineError, Remote};

/// Largest picture downloaded.
const MAX_BYTES: usize = 40 * 1024 * 1024;
/// How much the downloads may take and how long an unused one stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes they take together; `None` is no cap.
    pub size: Option<u64>,
    /// How long one stays untouched; `None` is for ever.
    pub keep: Option<Duration>,
}

/// A gibibyte, kept a month: the settings' defaults until they are read.
static LIMITS: Mutex<Limits> = Mutex::new(Limits {
    size: Some(1 << 30),
    keep: Some(Duration::from_hours(24 * 30)),
});

/// Use `limits` from now on; whether they changed.
pub fn set_limits(limits: Limits) -> bool {
    let mut current = LIMITS.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *current, limits) != limits
}

fn limits() -> Limits {
    *LIMITS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder online pictures are kept in.
#[must_use]
pub fn dir() -> PathBuf {
    istmo_core::path::cache_dir().join("gallery")
}

/// FNV-1a: a stable name for a URL, the same on every run.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Where the download of `url` is kept.
fn path_for(dir: &Path, url: &str) -> PathBuf {
    dir.join(name(url))
}

/// The file name the download of `url` is kept under.
#[must_use]
pub fn name(url: &str) -> OsString {
    OsString::from(format!("{:016x}.img", hash(url)))
}

/// The names of the downloads on disk. Blocking.
#[must_use]
pub fn downloaded() -> HashSet<OsString> {
    std::fs::read_dir(dir())
        .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default()
}

/// Mark the download at `path` as used now, so the clean-up keeps it.
/// Blocking.
pub fn touch(path: &Path) {
    let touched = std::fs::File::options()
        .append(true)
        .open(path)
        .and_then(|f| f.set_modified(SystemTime::now()));
    if let Err(e) = touched {
        tracing::debug!(path = %path.display(), "gallery cache: {e}");
    }
}

/// The local copy of `remote`, downloaded first when there is none.
///
/// # Errors
/// The download failed, was not a picture or was too large.
pub async fn fetch(fetcher: &Fetcher, remote: &Remote) -> Result<PathBuf, OnlineError> {
    let dir = dir();
    let path = path_for(&dir, &remote.url);
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        // Touch it so the clean-up keeps what is still listed.
        let file = path.clone();
        let _ = tokio::task::spawn_blocking(move || touch(&file)).await;
        return Ok(path);
    }
    let bytes = fetcher.picture(remote, MAX_BYTES).await?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| OnlineError::Cache(e.to_string()))?;
    // Written aside and renamed, so a cut download never looks complete.
    let partial = path.with_extension("part");
    tokio::fs::write(&partial, &bytes)
        .await
        .map_err(|e| OnlineError::Cache(e.to_string()))?;
    tokio::fs::rename(&partial, &path)
        .await
        .map_err(|e| OnlineError::Cache(e.to_string()))?;
    Ok(path)
}

/// A download on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    path: PathBuf,
    bytes: u64,
    used: SystemTime,
}

/// The downloads on disk (manifests live in a folder of their own).
fn kept() -> Vec<Kept> {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(Kept {
                path: entry.path(),
                bytes: meta.len(),
                used: meta.modified().ok()?,
            })
        })
        .collect()
}

/// How many bytes the downloads take. Blocking.
#[must_use]
pub fn usage() -> u64 {
    kept().iter().map(|k| k.bytes).sum()
}

/// Remove every download. Blocking.
pub fn clear() {
    for kept in kept() {
        if let Err(e) = std::fs::remove_file(&kept.path) {
            tracing::debug!(path = %kept.path.display(), "gallery cache: {e}");
        }
    }
}

/// Remove downloads unused for longer than the limits keep them, then
/// the least recently used until the rest fit their cap. Blocking.
pub fn prune() {
    for path in evict(kept(), SystemTime::now(), limits()) {
        if let Err(e) = std::fs::remove_file(&path) {
            tracing::debug!(path = %path.display(), "gallery cache: {e}");
        }
    }
}

/// What to remove of `kept` at `now`: what was unused for longer than
/// `limits` keep it, then the least recently used until the rest take at
/// most their cap.
fn evict(mut kept: Vec<Kept>, now: SystemTime, limits: Limits) -> Vec<PathBuf> {
    let stale = |k: &Kept| {
        limits
            .keep
            .is_some_and(|keep| now.duration_since(k.used).is_ok_and(|age| age > keep))
    };
    let mut gone: Vec<PathBuf> = kept
        .iter()
        .filter(|k| stale(k))
        .map(|k| k.path.clone())
        .collect();
    kept.retain(|k| !stale(k));
    let Some(cap) = limits.size else {
        return gone;
    };
    kept.sort_by_key(|k| k.used);
    let mut total: u64 = kept.iter().map(|k| k.bytes).sum();
    for k in kept {
        if total <= cap {
            break;
        }
        total -= k.bytes;
        gone.push(k.path);
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_stable_and_distinct() {
        let dir = Path::new("/cache");
        let a = path_for(dir, "https://example.com/a.jpg");
        assert_eq!(a, path_for(dir, "https://example.com/a.jpg"));
        assert_ne!(a, path_for(dir, "https://example.com/b.jpg"));
        // FNV-1a of the empty string is its offset basis.
        assert_eq!(hash(""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn evicts_the_stale_then_the_least_recently_used() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_hours(24 * 365);
        let ago = |hours| now - Duration::from_hours(hours);
        let file = |name: &str, bytes, used| Kept {
            path: PathBuf::from(name),
            bytes,
            used,
        };
        let kept = vec![
            file("new", 400, ago(1)),
            file("old", 300, ago(24 * 40)),
            file("older", 300, ago(5)),
            file("oldest", 300, ago(10)),
        ];
        let limits = |size, keep| Limits { size, keep };
        let month = Some(Duration::from_hours(24 * 30));
        let gone = evict(kept.clone(), now, limits(Some(1000), month));
        // Over a month: gone; the rest (1000 bytes) fit.
        assert_eq!(gone, [PathBuf::from("old")]);
        // Unlimited and for ever: nothing goes.
        assert!(evict(kept.clone(), now, limits(None, None)).is_empty());
        assert_eq!(
            evict(kept.clone(), now, limits(Some(700), None)),
            [PathBuf::from("old"), PathBuf::from("oldest")]
        );
        let gone = evict(kept, now, limits(Some(500), month));
        assert_eq!(
            gone,
            [
                PathBuf::from("old"),
                PathBuf::from("oldest"),
                PathBuf::from("older")
            ]
        );
    }
}
