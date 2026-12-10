//! The diagnostics bundle: a zip of the settings, build facts and the
//! last log lines. No video, no audio, no keys.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Settings;
use crate::log_file;

/// Log lines the bundle keeps.
const LOG_LINES: usize = 500;

/// Why the bundle could not be written.
#[derive(Debug, thiserror::Error)]
pub enum DiagnosticsError {
    #[error("cannot write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{name} is too large for a zip entry")]
    TooLarge { name: &'static str },
}

/// Write the bundle into the downloads folder (else the temp folder) and
/// return its path.
///
/// # Errors
/// The folder is not writable, or an entry exceeds the 4 GiB zip limit.
pub fn write_bundle(settings: Option<&Settings>, facts: &str) -> Result<PathBuf, DiagnosticsError> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = output_dir().join(format!("ferricast-diagnostics-{stamp}.zip"));
    let settings = settings.map_or_else(
        || "settings store unavailable: defaults in use\n".to_owned(),
        |s| format!("{s:#?}\n"),
    );
    let log = log_tail(LOG_LINES);
    let zip = Zip::default()
        .entry("about.txt", facts.as_bytes(), stamp)?
        .entry("settings.txt", settings.as_bytes(), stamp)?
        .entry("ferricast.log", log.as_bytes(), stamp)?
        .finish()?;
    fs::write(&path, zip).map_err(|source| DiagnosticsError::Write {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

/// The user's downloads folder when it exists, else the temp folder.
fn output_dir() -> PathBuf {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let xdg = std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from);
    xdg.into_iter()
        .chain(home.map(|h| h.join("Downloads")))
        .find(|dir| dir.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// The last `lines` lines of this session's log, reaching into the
/// rotated-out file when the current one is shorter.
fn log_tail(lines: usize) -> String {
    let Some(path) = log_file::active() else {
        return "file logging is off for this process (FERRICAST_TRACE_LOG is empty)\n".to_owned();
    };
    let read = |p: &Path| fs::read_to_string(p).unwrap_or_default();
    let current = read(path);
    let previous = read(&log_file::backup_of(path));
    let all: Vec<&str> = previous.lines().chain(current.lines()).collect();
    let start = all.len().saturating_sub(lines);
    all.get(start..)
        .unwrap_or_default()
        .iter()
        .fold(String::new(), |mut out, line| {
            out.push_str(line);
            out.push('\n');
            out
        })
}

/// A zip archive of stored (uncompressed) entries: diagnostics are a few
/// hundred kilobytes, so no compressor is worth a dependency.
#[derive(Default)]
struct Zip {
    body: Vec<u8>,
    directory: Vec<u8>,
    entries: u16,
}

impl Zip {
    fn entry(
        mut self,
        name: &'static str,
        contents: &[u8],
        unix_secs: u64,
    ) -> Result<Self, DiagnosticsError> {
        let too_large = || DiagnosticsError::TooLarge { name };
        let size = u32::try_from(contents.len()).map_err(|_| too_large())?;
        let offset = u32::try_from(self.body.len()).map_err(|_| too_large())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_large())?;
        let crc = crc32fast::hash(contents);
        let (time, date) = dos_time(unix_secs);

        // Local file header.
        self.body.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        self.body.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        self.body.extend_from_slice(&0_u16.to_le_bytes()); // flags
        self.body.extend_from_slice(&0_u16.to_le_bytes()); // method: stored
        self.body.extend_from_slice(&time.to_le_bytes());
        self.body.extend_from_slice(&date.to_le_bytes());
        self.body.extend_from_slice(&crc.to_le_bytes());
        self.body.extend_from_slice(&size.to_le_bytes());
        self.body.extend_from_slice(&size.to_le_bytes());
        self.body.extend_from_slice(&name_len.to_le_bytes());
        self.body.extend_from_slice(&0_u16.to_le_bytes()); // extra length
        self.body.extend_from_slice(name.as_bytes());
        self.body.extend_from_slice(contents);

        // Central directory record.
        self.directory
            .extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        self.directory.extend_from_slice(&20_u16.to_le_bytes()); // made by
        self.directory.extend_from_slice(&20_u16.to_le_bytes()); // needed
        self.directory.extend_from_slice(&0_u16.to_le_bytes());
        self.directory.extend_from_slice(&0_u16.to_le_bytes());
        self.directory.extend_from_slice(&time.to_le_bytes());
        self.directory.extend_from_slice(&date.to_le_bytes());
        self.directory.extend_from_slice(&crc.to_le_bytes());
        self.directory.extend_from_slice(&size.to_le_bytes());
        self.directory.extend_from_slice(&size.to_le_bytes());
        self.directory.extend_from_slice(&name_len.to_le_bytes());
        // Extra, comment, disk, internal and external attributes.
        self.directory.extend_from_slice(&[0; 2 + 2 + 2 + 2 + 4]);
        self.directory.extend_from_slice(&offset.to_le_bytes());
        self.directory.extend_from_slice(name.as_bytes());
        self.entries = self.entries.checked_add(1).ok_or_else(too_large)?;
        Ok(self)
    }

    fn finish(mut self) -> Result<Vec<u8>, DiagnosticsError> {
        let too_large = || DiagnosticsError::TooLarge { name: "archive" };
        let directory_offset = u32::try_from(self.body.len()).map_err(|_| too_large())?;
        let directory_size = u32::try_from(self.directory.len()).map_err(|_| too_large())?;
        self.body.append(&mut self.directory);
        self.body.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        self.body.extend_from_slice(&[0; 4]); // this disk, directory disk
        self.body.extend_from_slice(&self.entries.to_le_bytes());
        self.body.extend_from_slice(&self.entries.to_le_bytes());
        self.body.extend_from_slice(&directory_size.to_le_bytes());
        self.body.extend_from_slice(&directory_offset.to_le_bytes());
        self.body.extend_from_slice(&0_u16.to_le_bytes()); // comment length
        Ok(self.body)
    }
}

/// UTC `unix_secs` as MS-DOS (time, date); dates before 1980 clamp to
/// 1980-01-01, the format's epoch.
fn dos_time(unix_secs: u64) -> (u16, u16) {
    let days = unix_secs / 86_400;
    let secs = unix_secs % 86_400;
    // Days to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    if year < 1980 {
        return (0, (1 << 5) | 1);
    }
    let field = |value: u64| u16::try_from(value).unwrap_or(u16::MAX);
    let time = field(((secs / 3600) << 11) | (((secs % 3600) / 60) << 5) | ((secs % 60) / 2));
    let date = field(((year - 1980).min(127) << 9) | (month << 5) | day);
    (time, date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_time_encodes_a_known_instant() {
        // 2026-12-09 21:36:10 UTC.
        let (time, date) = dos_time(1_796_852_170);
        assert_eq!(date >> 9, 2026 - 1980);
        assert_eq!((date >> 5) & 0xf, 12);
        assert_eq!(date & 0x1f, 9);
        assert_eq!(time >> 11, 21);
        assert_eq!((time >> 5) & 0x3f, 36);
        assert_eq!(dos_time(0), (0, 0x21));
    }

    #[test]
    fn zip_has_every_entry_and_its_crc() {
        let zip = Zip::default()
            .entry("a.txt", b"hello", 0)
            .unwrap()
            .entry("b.txt", b"", 0)
            .unwrap()
            .finish()
            .unwrap();
        let eocd = zip.len() - 22;
        assert_eq!(zip[eocd..eocd + 4], 0x0605_4b50_u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([zip[eocd + 10], zip[eocd + 11]]), 2);
        assert_eq!(zip[14..18], crc32fast::hash(b"hello").to_le_bytes());
        assert_eq!(&zip[30..35], b"a.txt");
        assert_eq!(&zip[35..40], b"hello");
    }
}
