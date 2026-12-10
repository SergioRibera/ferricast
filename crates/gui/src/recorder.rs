//! The in-app recorder (sismo) behind Settings · About › Diagnostics.
//!
//! Off unless the user turns it on. With crash reports on, the last
//! minutes of logs and spans stay in memory and reach the disk only when
//! ferricast panics or dies on a fatal signal; the next start offers to
//! report it. Remote diagnostics stream the same records to a sismo
//! viewer on the LAN, which pairs with a code shown in Settings.

use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use freya::prelude::{spawn, use_hook};
use sismo::format::{Event, FileReader, ReadOutcome, Record};

use crate::config::Diagnostics;
use crate::services::Services;
use crate::state::{AppChannel, NoticeAction, NoticeLevel};

/// What the recorder keeps: ferricast's own crates at info, the rest
/// only when it warns. Framework and network chatter stay out so
/// streaming to a viewer does not record itself.
const FILTER: &str = "warn,ferricast=info,ferricast_gui=info,ferricast_chromecast=info,\
                      ferricast_airplay=info,ferricast_miracast=info,ferricast_capture=info,\
                      ferricast_encoder=info,ferricast_decoder=info,ferricast_hls=info,\
                      zudp=warn,sismo=warn";
/// Workspace crates the viewer counts as app time.
const APP_CRATES: [&str; 1] = ["ferricast*"];
/// The last few minutes of a busy session.
const HISTORY_BYTES: usize = 16 * 1024 * 1024;
const NEW_ISSUE: &str = "https://github.com/SergioRibera/ferricast/issues/new";
/// Backtrace text kept in the issue; the URL has to stay short.
const BACKTRACE_CHARS: usize = 3000;

/// Fatal signals and exceptions, by the name sismo gives their dumps.
const SIGNALS: [(&str, &str); 9] = [
    ("sigsegv", "SIGSEGV (invalid memory access)"),
    ("sigbus", "SIGBUS (bus error)"),
    ("sigill", "SIGILL (illegal instruction)"),
    ("sigfpe", "SIGFPE (arithmetic error)"),
    ("sigabrt", "SIGABRT (aborted)"),
    ("access-violation", "access violation"),
    ("stack-overflow", "stack overflow"),
    ("illegal-instruction", "illegal instruction"),
    ("divide-by-zero", "division by zero"),
];

/// Folder crash reports and exports are written to, next to the log.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    let log = crate::log_file::active()
        .map(Path::to_path_buf)
        .or_else(crate::default_trace_log_path)?;
    Some(log.parent()?.join("diagnostics"))
}

/// Start, restart or stop the recorder as `wanted` says. Turning crash
/// reports off deletes the saved ones.
pub fn apply(wanted: &Diagnostics) {
    let running = sismo::handle();
    let was_reporting = running.is_some() && REPORTING.load(Ordering::Relaxed);
    let was_remote = running.is_some() && REMOTE.load(Ordering::Relaxed);
    if running.is_some() && was_reporting == wanted.crash_reports && was_remote == wanted.remote {
        return;
    }
    if let Some(handle) = running {
        handle.shutdown();
    }
    if was_reporting && !wanted.crash_reports {
        delete_crash_reports();
    }
    REPORTING.store(false, Ordering::Relaxed);
    REMOTE.store(false, Ordering::Relaxed);
    if !wanted.crash_reports && !wanted.remote {
        return;
    }
    let Some(dir) = data_dir() else {
        tracing::warn!("diagnostics: no folder to keep reports in on this platform");
        return;
    };
    if let Err(err) = std::fs::create_dir_all(&dir) {
        tracing::warn!(dir = %dir.display(), "diagnostics folder: {err}");
        return;
    }
    let mut config = sismo::config!()
        .device(std::env::consts::OS)
        .filter(FILTER)
        .app_crates(APP_CRATES)
        .flight_recorder(HISTORY_BYTES)
        .dump_dir(&dir)
        .capture_panics(wanted.crash_reports)
        .capture_crashes(wanted.crash_reports);
    if wanted.remote {
        config = config.live(sismo::LiveConfig {
            data_dir: Some(dir),
            ..sismo::LiveConfig::default()
        });
    }
    match sismo::install(config) {
        Ok(_) => {
            REPORTING.store(wanted.crash_reports, Ordering::Relaxed);
            REMOTE.store(wanted.remote, Ordering::Relaxed);
        }
        Err(err) => tracing::warn!("diagnostics recorder unavailable: {err}"),
    }
}

/// What the running recorder was started with. sismo keeps one recorder
/// per process and does not say which sinks it has.
static REPORTING: AtomicBool = AtomicBool::new(false);
static REMOTE: AtomicBool = AtomicBool::new(false);

/// Offer to report a crash an earlier run left, once per report.
pub fn use_crash_notice() {
    use_hook(|| {
        spawn(async {
            let services = Services::get();
            let Some(seen) = services
                .station
                .peek()
                .settings
                .as_ref()
                .filter(|s| s.diagnostics.crash_reports)
                .map(|s| s.diagnostics.seen_crash_ns)
            else {
                return;
            };
            let Ok(Some(crash)) =
                tokio::task::spawn_blocking(move || Crash::newest_after(seen)).await
            else {
                return;
            };
            let mut station = services.station;
            if let Some(settings) = station
                .write_channel(AppChannel::Settings)
                .settings
                .as_mut()
            {
                settings.diagnostics.seen_crash_ns = crash.written_ns;
            }
            services.persist_settings();
            station.write_channel(AppChannel::Notices).notify_with(
                NoticeLevel::Warning,
                format!("ferricast closed on {} last time", crash.what),
                NoticeAction {
                    label: "Report",
                    open: vec![
                        crash.issue_url(),
                        crash.folder().to_string_lossy().into_owned(),
                    ],
                },
            );
        });
    });
}

/// Code a viewer types the first time it pairs with this machine.
#[must_use]
pub fn pairing_code() -> Option<String> {
    sismo::handle().and_then(|handle| handle.pairing_code())
}

/// Write what the recorder holds to a `.sismo` file in [`data_dir`].
///
/// # Errors
/// Nothing is recording, or the file cannot be written.
pub fn export() -> std::io::Result<PathBuf> {
    let handle = sismo::handle().ok_or_else(|| std::io::Error::other("nothing is recording"))?;
    handle.dump_flight_recorder("export")
}

fn delete_crash_reports() {
    let Some(dir) = data_dir() else {
        return;
    };
    for report in sismo::crash_reports(&dir) {
        if let Err(err) = sismo::delete_crash_report(&dir, &report.name) {
            tracing::warn!("cannot delete a crash report: {err}");
        }
    }
}

/// How an earlier run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    /// The report sismo wrote.
    pub report: PathBuf,
    /// When, in nanoseconds since the Unix epoch.
    pub written_ns: u64,
    /// "a panic: index out of bounds", "SIGSEGV (invalid memory access)".
    pub what: String,
    panic: Option<Panic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Panic {
    message: String,
    location: String,
    backtrace: String,
}

impl Crash {
    /// The newest report written after `seen_ns`. Blocking: it reads the
    /// report for the panic message.
    #[must_use]
    pub fn newest_after(seen_ns: u64) -> Option<Self> {
        let report = sismo::crash_reports(&data_dir()?)
            .into_iter()
            .find(|report| report.written_unix_ns > seen_ns)?;
        let panic = report
            .name
            .ends_with("-panic.sismo")
            .then(|| read_panic(&report.path));
        let what = match &panic {
            Some(Some(panic)) => format!("a panic: {}", first_line(&panic.message)),
            Some(None) => "a panic".to_owned(),
            None => SIGNALS
                .iter()
                .find(|(name, _)| report.name.ends_with(&format!("-{name}-crash.sismo")))
                .map_or_else(|| "a crash".to_owned(), |(_, what)| (*what).to_owned()),
        };
        Some(Self {
            report: report.path,
            written_ns: report.written_unix_ns,
            what,
            panic: panic.flatten(),
        })
    }

    /// The folder holding the report.
    #[must_use]
    pub fn folder(&self) -> &Path {
        self.report.parent().unwrap_or(&self.report)
    }

    /// A new GitHub issue, filled in: version, OS, what happened and the
    /// panic's backtrace. The report itself is attached by hand.
    #[must_use]
    pub fn issue_url(&self) -> String {
        let title = format!("Crash: {}", truncate(&self.what, 80));
        let mut body = String::new();
        body.push_str("**What were you doing when ferricast closed?**\n\n\n\n");
        body.push_str("**Crash**\n\n");
        let _ = writeln!(body, "- ferricast {}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(
            body,
            "- {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let _ = writeln!(body, "- {}", self.what);
        if let Some(panic) = &self.panic {
            let _ = write!(
                body,
                "\n```\n{}\nat {}\n\n{}\n```\n",
                panic.message,
                panic.location,
                truncate(&panic.backtrace, BACKTRACE_CHARS)
            );
        }
        let name = self
            .report
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let _ = write!(
            body,
            "\n**Crash report**\n\nAttach `{name}` from the folder ferricast opened. It \
             holds the last minutes of what ferricast logged.\n"
        );
        format!(
            "{NEW_ISSUE}?title={}&body={}",
            percent_encode(&title),
            percent_encode(&body)
        )
    }
}

fn read_panic(path: &Path) -> Option<Panic> {
    let reader = FileReader::new(File::open(path).ok()?).ok()?;
    reader
        .flat_map(|outcome| match outcome {
            ReadOutcome::Chunk(records) => records,
            ReadOutcome::Damaged { .. } => Vec::new(),
        })
        .flat_map(|record| match record {
            Record::Batch { events, .. } => events,
            _ => Vec::new(),
        })
        .filter_map(|event| match event {
            Event::Panic {
                message,
                location,
                backtrace,
                ..
            } => Some(Panic {
                message,
                location,
                backtrace,
            }),
            _ => None,
        })
        .last()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn truncate(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// RFC 3986: everything but the unreserved characters is escaped.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_links_are_escaped_and_carry_the_panic() {
        let crash = Crash {
            report: PathBuf::from("/cache/ferricast/diagnostics/ferricast-gui-1-panic.sismo"),
            written_ns: 1,
            what: "a panic: boom & bust".to_owned(),
            panic: Some(Panic {
                message: "boom & bust".to_owned(),
                location: "src/main.rs:1:1".to_owned(),
                backtrace: "0: main".to_owned(),
            }),
        };
        let url = crash.issue_url();
        assert!(url.starts_with(NEW_ISSUE), "{url}");
        assert!(url.contains("boom%20%26%20bust"), "{url}");
        assert!(url.contains("ferricast-gui-1-panic.sismo"), "{url}");
        assert!(!url.contains(' '), "{url}");
        assert_eq!(crash.folder(), Path::new("/cache/ferricast/diagnostics"));
    }

    #[test]
    fn long_text_is_cut_on_a_char_boundary() {
        assert_eq!(truncate("héllo", 2), "hé…");
        assert_eq!(truncate("hi", 5), "hi");
    }
}
