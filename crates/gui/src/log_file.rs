//! The trace log file, capped in size: once it grows past the limit it
//! is moved to `<name>.1` (replacing the previous one) and a new file
//! is started, so a long session or a noisy network cannot fill the
//! disk.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

/// The desktop app's trace log, in the state folder.
pub const DESKTOP_LOG: &str = "ferricast.log";

/// Size at which the log file is rotated.
pub const MAX_LOG_BYTES: u64 = 20 * 1024 * 1024;

/// The log file this process writes, once tracing opened it.
static ACTIVE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Record the file tracing writes to (Settings · About opens its folder
/// and bundles its tail).
pub fn set_active(path: &Path) {
    if ACTIVE.set(path.to_path_buf()).is_err() {
        tracing::debug!("trace log path already recorded");
    }
}

/// The log file of this process; `None` when file logging is off.
#[must_use]
pub fn active() -> Option<&'static Path> {
    ACTIVE.get().map(PathBuf::as_path)
}

/// The rotated-out previous file next to `path`.
#[must_use]
pub fn backup_of(path: &Path) -> PathBuf {
    backup_path(path)
}

pub struct RotatingFile {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
}

impl RotatingFile {
    /// Opens `path` for appending; a file already over `max_bytes` is
    /// rotated first.
    ///
    /// # Errors
    /// When the file cannot be opened or rotated.
    pub fn open(path: &Path, max_bytes: u64) -> io::Result<Self> {
        let existing = std::fs::metadata(path).map_or(0, |m| m.len());
        if existing >= max_bytes {
            std::fs::rename(path, backup_path(path))?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            file,
            written,
            max_bytes,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        std::fs::rename(&self.path, backup_path(&self.path))?;
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(len) > self.max_bytes {
            // On failure keep appending to the current file: losing the
            // cap beats losing the log.
            let _ = self.rotate();
        }
        let n = self.file.write(buf)?;
        self.written = self
            .written
            .saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Install the daemon's subscriber: the console, the trace log file
/// `file_name` in the state folder, and sismo.
pub fn init_daemon_tracing(file_name: &str) {
    // Shared filter: `RUST_LOG` drives BOTH console and file layers.
    // Without `RUST_LOG` we fall back to a quiet default suitable for
    // interactive use.
    let default_filter = "warn,freya=off,freya_core=off,freya_winit=off,\
                          ragnarok=off,ferricast=info,ferricast_chromecast=info,\
                          ferricast_encoder=info,ferricast_gui=info,\
                          ferricast_hls=info,ferricast_muxer=info,\
                          ferricast_capture=info,ferricast_airplay=info,\
                          ferricast_decoder=info,ferricast_demuxer=info";
    let make_filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));

    let console_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(make_filter());

    // File path resolution:
    //   * `FERRICAST_TRACE_LOG=` (empty)     → disable file output
    //   * `FERRICAST_TRACE_LOG=/path/file`  → explicit path
    //   * otherwise                          → the app's state folder
    let file_path: Option<std::path::PathBuf> = match std::env::var("FERRICAST_TRACE_LOG") {
        Ok(p) if p.is_empty() => None,
        Ok(p) => Some(std::path::PathBuf::from(p)),
        Err(_) => Some(istmo_core::path::state_dir().join(file_name)),
    };

    let file_layer = file_path.as_ref().and_then(|path| {
        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!(
                "ferricast: cannot create trace log dir {}: {e}",
                parent.display()
            );
            return None;
        }
        let appender = match RotatingFile::open(path, MAX_LOG_BYTES) {
            Ok(file) => file,
            Err(e) => {
                eprintln!("ferricast: cannot open trace log {}: {e}", path.display());
                return None;
            }
        };
        set_active(path);
        let (writer, guard) = tracing_appender::non_blocking(appender);
        // Leak the guard so the worker thread lives for the whole
        // process; otherwise it drops at function exit and flushes
        // stop firing.
        Box::leak(Box::new(guard));
        Some(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_target(true)
                .with_thread_ids(true)
                .with_filter(make_filter()),
        )
    });

    // The in-app recorder keeps its own copy, by its own filter, while
    // Settings · About › Diagnostics has it on.
    let registry = tracing_subscriber::registry()
        .with(console_layer)
        .with(sismo::SismoLayer);
    if let Some(file) = file_layer {
        registry.with(file).init();
    } else {
        registry.init();
    }

    if let Some(p) = file_path {
        tracing::info!(trace_log = %p.display(), "trace log file enabled");
    }
}

/// Where the desktop app's trace log goes: the app's state folder istmo
/// resolves (`$XDG_STATE_HOME/<app id>` on Linux, Application Support on
/// macOS, `%LOCALAPPDATA%` on Windows).
#[must_use]
pub fn default_path() -> PathBuf {
    istmo_core::path::state_dir().join(DESKTOP_LOG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_past_the_cap_and_keeps_one_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ferricast.log");
        let mut log = RotatingFile::open(&path, 100).unwrap();
        for _ in 0..50 {
            log.write_all(b"0123456789\n").unwrap();
        }
        log.flush().unwrap();
        let current = std::fs::metadata(&path).unwrap().len();
        let backup = std::fs::metadata(backup_path(&path)).unwrap().len();
        assert!(current <= 100, "{current}");
        assert!(backup <= 100, "{backup}");
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 2);
    }

    #[test]
    fn oversized_file_is_rotated_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ferricast.log");
        std::fs::write(&path, vec![b'x'; 500]).unwrap();
        let log = RotatingFile::open(&path, 100).unwrap();
        assert_eq!(log.written, 0);
        assert_eq!(std::fs::metadata(backup_path(&path)).unwrap().len(), 500);
    }
}
