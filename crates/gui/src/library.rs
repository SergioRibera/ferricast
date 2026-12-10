//! What ferricast remembers between runs besides settings: devices cast
//! to (Paired), devices added by hand (Manual), the per-device choices of
//! the `⋯` menu, the session log (Activity) and the first-run flag.
//!
//! Stored as JSON values in the istmo data-store under
//! `ferricast.library`. Everything stays on this machine.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, NaiveDateTime, TimeZone};
use istmo_core::{IstmoError, Runtime};
use istmo_data_store::{DataStoreClient, DataStoreConfig};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const NAMESPACE: &str = "ferricast.library";

/// Paired devices older than this drop out of the Paired tab.
pub const PAIRED_WINDOW_SECS: u64 = 30 * 24 * 3600;
/// Sessions kept in the log.
const MAX_SESSIONS: usize = 500;

/// Seconds since the Unix epoch.
#[must_use]
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Identity of a device across runs: discovery ids are per run, the
/// protocol and advertised name are not.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceKey(pub String);

impl DeviceKey {
    #[must_use]
    pub fn of(protocol: &str, name: &str) -> Self {
        Self(format!("{protocol}:{name}"))
    }
}

/// A device ferricast has cast to, plus the `⋯` menu choices for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDevice {
    pub key: DeviceKey,
    pub name: String,
    pub protocol: String,
    /// Name set with `Rename…`; shown instead of `name`.
    #[serde(default)]
    pub alias: Option<String>,
    /// Last time discovery saw it, in Unix seconds.
    pub last_seen: u64,
    /// Whether it was ever cast to (Paired lists only those).
    #[serde(default)]
    pub paired: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub audio_only: bool,
}

impl KnownDevice {
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

/// Which protocol a manual entry speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManualProtocol {
    /// Probe the well-known ports and take the first that answers.
    #[default]
    Auto,
    Chromecast,
    AirPlay,
    Miracast,
    Ferricast,
}

impl ManualProtocol {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Chromecast,
        Self::AirPlay,
        Self::Miracast,
        Self::Ferricast,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto-detect",
            Self::Chromecast => "Chromecast",
            Self::AirPlay => "AirPlay 2",
            Self::Miracast => "Miracast",
            Self::Ferricast => "ferricast",
        }
    }
}

/// A device added by host name or IP.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualDevice {
    pub id: Uuid,
    pub host: String,
    pub protocol: ManualProtocol,
    /// Port pinned by the user; `None` uses the protocol default.
    pub port: Option<u16>,
    pub added: u64,
}

/// How a session went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Ok,
    /// It ran, with a warning on the way (codec fallback, lost audio).
    Fallback,
    Failed,
}

/// One cast, for the Activity table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub started: u64,
    pub device: String,
    pub protocol: String,
    pub codec: String,
    pub duration_secs: u64,
    pub quality: Quality,
}

/// Everything in the library, loaded in one piece.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub known: Vec<KnownDevice>,
    pub manual: Vec<ManualDevice>,
    pub sessions: Vec<SessionRecord>,
    pub default_device: Option<DeviceKey>,
    pub onboarded: bool,
}

impl Library {
    #[must_use]
    pub fn known(&self, key: &DeviceKey) -> Option<&KnownDevice> {
        self.known.iter().find(|d| &d.key == key)
    }

    /// The entry for `key`, created from `name`/`protocol` when missing.
    pub fn known_mut(&mut self, key: &DeviceKey, name: &str, protocol: &str) -> &mut KnownDevice {
        let index = self.known.iter().position(|d| &d.key == key).unwrap_or_else(|| {
            self.known.push(KnownDevice {
                key: key.clone(),
                name: name.to_owned(),
                protocol: protocol.to_owned(),
                alias: None,
                last_seen: now_secs(),
                paired: false,
                pinned: false,
                audio_only: false,
            });
            self.known.len() - 1
        });
        &mut self.known[index]
    }

    /// Paired devices seen in the last 30 days, most recent first.
    #[must_use]
    pub fn paired(&self, now: u64) -> Vec<&KnownDevice> {
        let mut list: Vec<_> = self
            .known
            .iter()
            .filter(|d| d.paired && now.saturating_sub(d.last_seen) <= PAIRED_WINDOW_SECS)
            .collect();
        list.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_seen.cmp(&a.last_seen)));
        list
    }

    pub fn forget(&mut self, key: &DeviceKey) {
        self.known.retain(|d| &d.key != key);
        if self.default_device.as_ref() == Some(key) {
            self.default_device = None;
        }
    }

    pub fn record(&mut self, session: SessionRecord) {
        self.sessions.insert(0, session);
        self.sessions.truncate(MAX_SESSIONS);
    }

    /// Drop one logged session. Returns whether it was there.
    pub fn remove_session(&mut self, session: &SessionRecord) -> bool {
        let Some(index) = self.sessions.iter().position(|s| s == session) else {
            return false;
        };
        self.sessions.remove(index);
        true
    }

    /// Sessions of the last seven days and their total duration.
    #[must_use]
    pub fn this_week(&self, now: u64) -> (usize, u64) {
        let week = now.saturating_sub(7 * 24 * 3600);
        self.sessions
            .iter()
            .filter(|s| s.started >= week)
            .fold((0, 0), |(n, total), s| (n + 1, total + s.duration_secs))
    }
}

/// The data-store client the library lives in.
#[derive(Clone)]
pub struct LibraryStore {
    client: Arc<DataStoreClient>,
}

impl std::fmt::Debug for LibraryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryStore").finish_non_exhaustive()
    }
}

impl LibraryStore {
    /// # Errors
    /// The data-store plugin is not available on this runtime.
    pub async fn open(runtime: &Arc<Runtime>) -> Result<Self, IstmoError> {
        let client =
            DataStoreClient::from_runtime_with(runtime, DataStoreConfig::new(NAMESPACE)).await?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    /// Read the library; a missing or unreadable part keeps its default.
    pub async fn load(&self) -> Library {
        Library {
            known: self.read_json("known").await.unwrap_or_default(),
            manual: self.read_json("manual").await.unwrap_or_default(),
            sessions: self.read_json("sessions").await.unwrap_or_default(),
            default_device: self.read_json("default_device").await.flatten(),
            onboarded: self
                .client
                .get_bool("onboarded".to_owned())
                .await
                .ok()
                .flatten()
                .unwrap_or(false),
        }
    }

    /// Write every part; failures are logged.
    pub async fn save(&self, library: &Library) {
        self.write_json("known", &library.known).await;
        self.write_json("manual", &library.manual).await;
        self.write_json("sessions", &library.sessions).await;
        self.write_json("default_device", &library.default_device).await;
        if let Err(err) = self
            .client
            .set_bool("onboarded".to_owned(), library.onboarded)
            .await
        {
            tracing::warn!("save library onboarded: {err}");
        }
    }

    async fn read_json<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
        let raw = self
            .client
            .get_string(key.to_owned())
            .await
            .inspect_err(|err| tracing::warn!("read library {key}: {err}"))
            .ok()
            .flatten()?;
        serde_json::from_str(&raw)
            .inspect_err(|err| tracing::warn!("parse library {key}: {err}"))
            .ok()
    }

    async fn write_json<T: Serialize>(&self, key: &str, value: &T) {
        let raw = match serde_json::to_string(value) {
            Ok(raw) => raw,
            Err(err) => {
                tracing::warn!("encode library {key}: {err}");
                return;
            }
        };
        if let Err(err) = self.client.set_string(key.to_owned(), raw).await {
            tracing::warn!("save library {key}: {err}");
        }
    }
}

/// `2 min ago`, `2 h ago`, `yesterday`, `Mon 09:12` style relative time
/// for the Activity table, and `now`/`2 d ago` for Paired.
#[must_use]
pub fn ago(then: u64, now: u64) -> String {
    let delta = now.saturating_sub(then);
    match delta {
        0..60 => "now".to_owned(),
        60..3600 => format!("{} min ago", delta / 60),
        3600..86_400 => format!("{} h ago", delta / 3600),
        86_400..604_800 => format!("{} d ago", delta / 86_400),
        _ => format!("{} w ago", delta / 604_800),
    }
}

/// When a session started, for the Activity table, in the local time
/// zone: `now`, `2 min ago`, `1 h ago`, `yesterday`, `Mon 09:12` within
/// the week, `3 Nov` this year, `3 Nov 2025` before.
#[must_use]
pub fn when(then: u64, now: u64) -> String {
    match (local_time(then), local_time(now)) {
        (Some(then), Some(now)) => when_local(then, now),
        _ => ago(then, now),
    }
}

fn local_time(secs: u64) -> Option<NaiveDateTime> {
    let secs = i64::try_from(secs).ok()?;
    Local
        .timestamp_opt(secs, 0)
        .earliest()
        .map(|t| t.naive_local())
}

fn when_local(then: NaiveDateTime, now: NaiveDateTime) -> String {
    let delta = (now - then).num_seconds().max(0);
    let days = (now.date() - then.date()).num_days();
    match delta {
        0..60 => "now".to_owned(),
        60..3600 => format!("{} min ago", delta / 60),
        // Late-night sessions read better as hours than as `yesterday`.
        _ if days == 0 || delta < 3 * 3600 => format!("{} h ago", delta / 3600),
        _ if days == 1 => "yesterday".to_owned(),
        _ if days < 7 => then.format("%a %H:%M").to_string(),
        _ if then.year() == now.year() => then.format("%-d %b").to_string(),
        _ => then.format("%-d %b %Y").to_string(),
    }
}

/// `02:14` (minutes:seconds) or `1:02:14` past an hour.
#[must_use]
pub fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// `4 h 22 m`, `12 m`.
#[must_use]
pub fn span(secs: u64) -> String {
    let (h, m) = (secs / 3600, (secs / 60) % 60);
    if h > 0 {
        format!("{h} h {m} m")
    } else {
        format!("{m} m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times_read_like_the_design() {
        assert_eq!(ago(1000, 1000), "now");
        assert_eq!(ago(0, 120), "2 min ago");
        assert_eq!(ago(0, 7200), "2 h ago");
        assert_eq!(ago(0, 2 * 86_400), "2 d ago");
        assert_eq!(ago(0, 604_800), "1 w ago");
    }

    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, day)
            .and_then(|d| d.and_hms_opt(hour, minute, 0))
            .expect("valid test date")
    }

    #[test]
    fn session_times_read_like_the_design() {
        // 2026-12-09 is a Wednesday.
        let now = at(9, 14, 0);
        assert_eq!(when_local(now, now), "now");
        assert_eq!(when_local(at(9, 13, 59), now), "1 min ago");
        assert_eq!(when_local(at(9, 13, 58), now), "2 min ago");
        assert_eq!(when_local(at(9, 13, 0), now), "1 h ago");
        assert_eq!(when_local(at(9, 0, 5), now), "13 h ago");
        assert_eq!(when_local(at(8, 9, 0), now), "yesterday");
        assert_eq!(when_local(at(7, 9, 12), now), "Mon 09:12");
        assert_eq!(when_local(at(1, 8, 0), now), "1 Dec");
        assert_eq!(when_local(at(8, 23, 30), at(9, 0, 40)), "1 h ago");
        let last_year = chrono::NaiveDate::from_ymd_opt(2025, 11, 3)
            .and_then(|d| d.and_hms_opt(10, 0, 0))
            .expect("valid test date");
        assert_eq!(when_local(last_year, now), "3 Nov 2025");
        assert_eq!(when_local(now, at(9, 13, 0)), "now");
    }

    #[test]
    fn removing_a_session_drops_only_that_one() {
        let mut lib = Library::default();
        let record = |started| SessionRecord {
            started,
            device: "TV".into(),
            protocol: "Chromecast".into(),
            codec: "H.264 · AAC".into(),
            duration_secs: 10,
            quality: Quality::Ok,
        };
        lib.record(record(1));
        lib.record(record(2));
        assert!(lib.remove_session(&record(1)));
        assert!(!lib.remove_session(&record(1)));
        assert_eq!(lib.sessions, [record(2)]);
    }

    #[test]
    fn durations_format_as_clock_and_span() {
        assert_eq!(clock(134), "02:14");
        assert_eq!(clock(3723), "1:02:03");
        assert_eq!(span(4 * 3600 + 22 * 60), "4 h 22 m");
    }

    #[test]
    fn paired_keeps_recent_cast_targets_pinned_first() {
        let mut lib = Library::default();
        let a = DeviceKey::of("chromecast", "A");
        let b = DeviceKey::of("airplay", "B");
        lib.known_mut(&a, "A", "chromecast").paired = true;
        lib.known_mut(&b, "B", "airplay").paired = true;
        lib.known_mut(&b, "B", "airplay").pinned = true;
        lib.known_mut(&DeviceKey::of("x", "never"), "never", "x");
        let now = now_secs();
        let names: Vec<_> = lib.paired(now).iter().map(|d| d.name.clone()).collect();
        assert_eq!(names, ["B", "A"]);
        lib.known_mut(&a, "A", "chromecast").last_seen = 0;
        assert_eq!(lib.paired(now).len(), 1);
    }

    #[test]
    fn forgetting_the_default_clears_it() {
        let mut lib = Library::default();
        let a = DeviceKey::of("chromecast", "A");
        lib.known_mut(&a, "A", "chromecast");
        lib.default_device = Some(a.clone());
        lib.forget(&a);
        assert!(lib.known.is_empty());
        assert_eq!(lib.default_device, None);
    }

    #[test]
    fn library_round_trips_through_json() {
        let record = SessionRecord {
            started: 1,
            device: "TV".into(),
            protocol: "Chromecast".into(),
            codec: "H.264 · AAC".into(),
            duration_secs: 134,
            quality: Quality::Fallback,
        };
        let raw = serde_json::to_string(&vec![record.clone()]).expect("encodes");
        let back: Vec<SessionRecord> = serde_json::from_str(&raw).expect("decodes");
        assert_eq!(back, [record]);
    }
}
