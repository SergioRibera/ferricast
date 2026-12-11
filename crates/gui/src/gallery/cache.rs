//! Online pictures downloaded into the istmo cache folder
//! (`<cache>/gallery/<hash>.<ext>`), each once, kept while used: a month
//! untouched or past 1 GiB in all, the least recently used go first.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::online::{Fetcher, OnlineError, Remote};

/// Largest picture downloaded.
const MAX_BYTES: usize = 40 * 1024 * 1024;
/// Downloads untouched for this long are removed.
const KEEP_FOR: Duration = Duration::from_hours(24 * 30);
/// Most bytes the downloads take together.
const CAP: u64 = 1 << 30;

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

/// Remove downloads unused for a month, then the least recently used
/// until the rest fit in 1 GiB. Blocking.
pub fn prune() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let kept: Vec<Kept> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(Kept {
                path: entry.path(),
                bytes: meta.len(),
                used: meta.modified().ok()?,
            })
        })
        .collect();
    for path in evict(kept, SystemTime::now(), KEEP_FOR, CAP) {
        if let Err(e) = std::fs::remove_file(&path) {
            tracing::debug!(path = %path.display(), "gallery cache: {e}");
        }
    }
}

/// What to remove of `kept` at `now`: what was unused for `keep_for`,
/// then the least recently used until the rest take at most `cap` bytes.
fn evict(mut kept: Vec<Kept>, now: SystemTime, keep_for: Duration, cap: u64) -> Vec<PathBuf> {
    let stale = |k: &Kept| now.duration_since(k.used).is_ok_and(|age| age > keep_for);
    let mut gone: Vec<PathBuf> = kept
        .iter()
        .filter(|k| stale(k))
        .map(|k| k.path.clone())
        .collect();
    kept.retain(|k| !stale(k));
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
        let day = Duration::from_hours(24 * 30);
        let gone = evict(kept.clone(), now, day, 1000);
        // Over a month: gone; the rest (1000 bytes) fit.
        assert_eq!(gone, [PathBuf::from("old")]);
        let gone = evict(kept, now, day, 500);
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
