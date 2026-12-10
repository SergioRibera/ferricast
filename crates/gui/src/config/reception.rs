//! Settings · Receiver › Reception screen: where the screen opens, what
//! it shows while it waits, its clock and its gallery sources.
//!
//! Every field is one key under `reception.*`; the source list is one
//! JSON key. API keys never go here: they live in the system keyring
//! (`crate::gallery::keys`).

use std::time::Duration;

use chrono::{DateTime, TimeZone};

use super::SettingsStore;
use crate::gallery::Source;

/// What the reception screen shows while no one casts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Waiting {
    /// Photos (and videos) from the gallery sources.
    #[default]
    Gallery,
    /// A big clock on a dark screen.
    Clock,
}

impl Waiting {
    const fn key(self) -> &'static str {
        match self {
            Self::Gallery => "gallery",
            Self::Clock => "clock",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "gallery" => Some(Self::Gallery),
            "clock" => Some(Self::Clock),
            _ => None,
        }
    }
}

/// How long each gallery picture stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interval {
    Seconds10,
    #[default]
    Seconds30,
    Minute1,
    Minutes5,
}

impl Interval {
    pub const ALL: [Self; 4] = [
        Self::Seconds10,
        Self::Seconds30,
        Self::Minute1,
        Self::Minutes5,
    ];

    #[must_use]
    pub const fn duration(self) -> Duration {
        Duration::from_secs(match self {
            Self::Seconds10 => 10,
            Self::Seconds30 => 30,
            Self::Minute1 => 60,
            Self::Minutes5 => 300,
        })
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Seconds10 => "10 seconds",
            Self::Seconds30 => "30 seconds",
            Self::Minute1 => "1 minute",
            Self::Minutes5 => "5 minutes",
        }
    }

    fn from_secs(secs: i64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|i| i64::try_from(i.duration().as_secs()).is_ok_and(|s| s == secs))
    }
}

/// How the clock shows the hour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeFormat {
    /// `21:40`
    #[default]
    Hours24,
    /// `9:40 PM`
    Hours12,
}

impl TimeFormat {
    pub const ALL: [Self; 2] = [Self::Hours24, Self::Hours12];

    const fn key(self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Hours12 => "12h",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "21:40 · 24-hour",
            Self::Hours12 => "9:40 PM · 12-hour",
        }
    }

    /// `at` as the clock reads it.
    #[must_use]
    pub fn format<Tz: TimeZone>(self, at: &DateTime<Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        match self {
            Self::Hours24 => at.format("%H:%M").to_string(),
            Self::Hours12 => at.format("%-I:%M %p").to_string(),
        }
    }
}

/// How the date under the clock reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateFormat {
    /// `Wed 10 Dec`
    #[default]
    Weekday,
    /// `10/12/2026`
    DayMonthYear,
    /// `12/10/2026`
    MonthDayYear,
    /// `2026-12-10`
    Iso,
    /// No date.
    Hidden,
}

impl DateFormat {
    pub const ALL: [Self; 5] = [
        Self::Weekday,
        Self::DayMonthYear,
        Self::MonthDayYear,
        Self::Iso,
        Self::Hidden,
    ];

    const fn key(self) -> &'static str {
        match self {
            Self::Weekday => "weekday",
            Self::DayMonthYear => "dmy",
            Self::MonthDayYear => "mdy",
            Self::Iso => "iso",
            Self::Hidden => "hidden",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    const fn pattern(self) -> Option<&'static str> {
        match self {
            Self::Weekday => Some("%a %-d %b"),
            Self::DayMonthYear => Some("%d/%m/%Y"),
            Self::MonthDayYear => Some("%m/%d/%Y"),
            Self::Iso => Some("%Y-%m-%d"),
            Self::Hidden => None,
        }
    }

    /// The option as Settings lists it: the date it would show, or `Hide`.
    #[must_use]
    pub fn label<Tz: TimeZone>(self, at: &DateTime<Tz>) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        self.format(at).unwrap_or_else(|| "Hide".to_owned())
    }

    /// `at` as the date line reads it; `None` when hidden.
    #[must_use]
    pub fn format<Tz: TimeZone>(self, at: &DateTime<Tz>) -> Option<String>
    where
        Tz::Offset: std::fmt::Display,
    {
        self.pattern().map(|pattern| at.format(pattern).to_string())
    }
}

/// The reception screen's settings.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is one independent switch in Settings · Receiver"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reception {
    /// Monitor the screen opens on, by name; `None` is the primary one.
    pub monitor: Option<String>,
    /// Open the screen full screen when ferricast starts (minimized too).
    pub open_at_start: bool,
    pub waiting: Waiting,
    pub interval: Interval,
    /// The clock and date over the gallery.
    pub show_clock: bool,
    pub shuffle: bool,
    pub video_sound: bool,
    pub time_format: TimeFormat,
    pub date_format: DateFormat,
    pub sources: Vec<Source>,
}

impl Default for Reception {
    fn default() -> Self {
        Self {
            monitor: None,
            open_at_start: true,
            waiting: Waiting::default(),
            interval: Interval::default(),
            show_clock: true,
            shuffle: true,
            video_sound: false,
            time_format: TimeFormat::default(),
            date_format: DateFormat::default(),
            sources: Vec::new(),
        }
    }
}

/// One stored value, as the data-store keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl Reception {
    const MONITOR: &'static str = "reception.monitor";
    const OPEN_AT_START: &'static str = "reception.open_at_start";
    const WAITING: &'static str = "reception.waiting";
    const INTERVAL: &'static str = "reception.interval_secs";
    const SHOW_CLOCK: &'static str = "reception.show_clock";
    const SHUFFLE: &'static str = "reception.shuffle";
    const VIDEO_SOUND: &'static str = "reception.video_sound";
    const TIME_FORMAT: &'static str = "reception.time_format";
    const DATE_FORMAT: &'static str = "reception.date_format";
    const SOURCES: &'static str = "reception.sources";

    /// Every key with the value to store.
    pub(super) fn values(&self) -> Vec<(&'static str, Value)> {
        let interval = i64::try_from(self.interval.duration().as_secs()).unwrap_or(i64::MAX);
        let sources = serde_json::to_string(&self.sources).unwrap_or_else(|e| {
            tracing::warn!("gallery sources not saved: {e}");
            "[]".to_owned()
        });
        vec![
            (
                Self::MONITOR,
                Value::Text(self.monitor.clone().unwrap_or_default()),
            ),
            (Self::OPEN_AT_START, Value::Bool(self.open_at_start)),
            (Self::WAITING, Value::Text(self.waiting.key().to_owned())),
            (Self::INTERVAL, Value::Int(interval)),
            (Self::SHOW_CLOCK, Value::Bool(self.show_clock)),
            (Self::SHUFFLE, Value::Bool(self.shuffle)),
            (Self::VIDEO_SOUND, Value::Bool(self.video_sound)),
            (
                Self::TIME_FORMAT,
                Value::Text(self.time_format.key().to_owned()),
            ),
            (
                Self::DATE_FORMAT,
                Value::Text(self.date_format.key().to_owned()),
            ),
            (Self::SOURCES, Value::Text(sources)),
        ]
    }

    /// Settings from stored values; a key missing or unreadable keeps its
    /// default.
    pub(super) fn from_values(get: impl Fn(&'static str) -> Option<Value>) -> Self {
        let defaults = Self::default();
        let flag = |key, default| match get(key) {
            Some(Value::Bool(on)) => on,
            _ => default,
        };
        let text = |key| match get(key) {
            Some(Value::Text(text)) if !text.is_empty() => Some(text),
            _ => None,
        };
        let sources = text(Self::SOURCES).map_or_else(Vec::new, |json| {
            serde_json::from_str(&json).unwrap_or_else(|e| {
                tracing::warn!("gallery sources unreadable, starting empty: {e}");
                Vec::new()
            })
        });
        Self {
            monitor: text(Self::MONITOR),
            open_at_start: flag(Self::OPEN_AT_START, defaults.open_at_start),
            waiting: text(Self::WAITING)
                .and_then(|k| Waiting::from_key(&k))
                .unwrap_or(defaults.waiting),
            interval: match get(Self::INTERVAL) {
                Some(Value::Int(secs)) => Interval::from_secs(secs).unwrap_or(defaults.interval),
                _ => defaults.interval,
            },
            show_clock: flag(Self::SHOW_CLOCK, defaults.show_clock),
            shuffle: flag(Self::SHUFFLE, defaults.shuffle),
            video_sound: flag(Self::VIDEO_SOUND, defaults.video_sound),
            time_format: text(Self::TIME_FORMAT)
                .and_then(|k| TimeFormat::from_key(&k))
                .unwrap_or(defaults.time_format),
            date_format: text(Self::DATE_FORMAT)
                .and_then(|k| DateFormat::from_key(&k))
                .unwrap_or(defaults.date_format),
            sources,
        }
    }

    /// Which kind of value each key holds.
    fn kind(key: &str) -> ValueKind {
        match key {
            Self::OPEN_AT_START | Self::SHOW_CLOCK | Self::SHUFFLE | Self::VIDEO_SOUND => {
                ValueKind::Bool
            }
            Self::INTERVAL => ValueKind::Int,
            _ => ValueKind::Text,
        }
    }
}

#[derive(Clone, Copy)]
enum ValueKind {
    Bool,
    Int,
    Text,
}

impl SettingsStore {
    pub(super) async fn load_reception(&self) -> Reception {
        let keys = Reception::default().values();
        let mut stored = Vec::with_capacity(keys.len());
        for (key, _) in keys {
            let value = match Reception::kind(key) {
                ValueKind::Bool => self
                    .client
                    .get_bool(key.to_owned())
                    .await
                    .ok()
                    .flatten()
                    .map(Value::Bool),
                ValueKind::Int => self
                    .client
                    .get_i64(key.to_owned())
                    .await
                    .ok()
                    .flatten()
                    .map(Value::Int),
                ValueKind::Text => self.read_optional_string(key).await.map(Value::Text),
            };
            stored.push((key, value));
        }
        Reception::from_values(|key| {
            stored
                .iter()
                .find(|(k, _)| *k == key)
                .and_then(|(_, v)| v.clone())
        })
    }

    pub(super) async fn save_reception(&self, reception: &Reception) {
        for (key, value) in reception.values() {
            match value {
                Value::Bool(on) => self.write_bool(key, on).await,
                Value::Int(n) => {
                    if let Err(err) = self.client.set_i64(key.to_owned(), n).await {
                        tracing::warn!("save setting {key}: {err}");
                    }
                }
                Value::Text(text) => self.write_string(key, text).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use chrono::{FixedOffset, TimeZone};
    use uuid::Uuid;

    use super::*;
    use crate::gallery::{Source, SourceKind};

    fn round_trip(reception: &Reception) -> Reception {
        let stored: HashMap<_, _> = reception.values().into_iter().collect();
        Reception::from_values(|key| stored.get(key).cloned())
    }

    #[test]
    fn every_setting_survives_the_store() {
        let reception = Reception {
            monitor: Some("LG 27UL850".to_owned()),
            open_at_start: false,
            waiting: Waiting::Clock,
            interval: Interval::Minutes5,
            show_clock: false,
            shuffle: false,
            video_sound: true,
            time_format: TimeFormat::Hours12,
            date_format: DateFormat::Iso,
            sources: vec![
                Source::new(
                    "Wallpapers",
                    SourceKind::Folder {
                        path: PathBuf::from("/home/me/Pictures/Wallpapers"),
                        subfolders: true,
                        videos: false,
                    },
                ),
                Source::new(
                    "Trips",
                    SourceKind::Immich {
                        server: "https://photos.example".to_owned(),
                        album: Uuid::nil().to_string(),
                    },
                ),
            ],
        };
        assert_eq!(round_trip(&reception), reception);
        assert_eq!(round_trip(&Reception::default()), Reception::default());
    }

    #[test]
    fn missing_or_foreign_values_keep_the_defaults() {
        let reception = Reception::from_values(|key| match key {
            "reception.interval_secs" => Some(Value::Int(7)),
            "reception.waiting" => Some(Value::Text("aquarium".to_owned())),
            "reception.sources" => Some(Value::Text("{not json".to_owned())),
            _ => None,
        });
        assert_eq!(reception, Reception::default());
    }

    #[test]
    fn the_clock_reads_both_ways() {
        let at = FixedOffset::east_opt(0)
            .and_then(|tz| tz.with_ymd_and_hms(2026, 12, 10, 21, 40, 0).single())
            .expect("valid date");
        assert_eq!(TimeFormat::Hours24.format(&at), "21:40");
        assert_eq!(TimeFormat::Hours12.format(&at), "9:40 PM");
        let morning = FixedOffset::east_opt(0)
            .and_then(|tz| tz.with_ymd_and_hms(2026, 1, 5, 7, 5, 0).single())
            .expect("valid date");
        assert_eq!(TimeFormat::Hours24.format(&morning), "07:05");
        assert_eq!(TimeFormat::Hours12.format(&morning), "7:05 AM");
    }

    #[test]
    fn every_date_format_reads_as_the_design_shows_it() {
        let at = FixedOffset::east_opt(0)
            .and_then(|tz| tz.with_ymd_and_hms(2026, 12, 10, 21, 40, 0).single())
            .expect("valid date");
        let shown: Vec<_> = DateFormat::ALL.iter().map(|f| f.label(&at)).collect();
        assert_eq!(
            shown,
            [
                "Thu 10 Dec",
                "10/12/2026",
                "12/10/2026",
                "2026-12-10",
                "Hide"
            ]
        );
        assert_eq!(DateFormat::Hidden.format(&at), None);
    }
}
