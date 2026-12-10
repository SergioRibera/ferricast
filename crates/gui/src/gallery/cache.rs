//! Online pictures downloaded into the istmo cache folder
//! (`<cache>/gallery/<hash>.<ext>`), each once.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::online::{Fetcher, OnlineError, Remote};

/// Largest picture downloaded.
const MAX_BYTES: usize = 40 * 1024 * 1024;
/// Downloads untouched for this long are removed.
const KEEP_FOR: Duration = Duration::from_hours(24 * 30);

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
    dir.join(format!("{:016x}.img", hash(url)))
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
        let _ = tokio::task::spawn_blocking(move || {
            std::fs::File::options()
                .append(true)
                .open(&file)
                .and_then(|f| f.set_modified(SystemTime::now()))
        })
        .await;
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

/// Remove downloads nothing listed for a month.
pub fn prune() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FOR);
        if stale && let Err(e) = std::fs::remove_file(entry.path()) {
            tracing::debug!("gallery cache: {e}");
        }
    }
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
}
