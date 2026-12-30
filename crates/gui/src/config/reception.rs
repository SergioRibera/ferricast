//! Settings · Receiver › Reception screen: where the screen opens, what
//! it shows while it waits, its layouts and its gallery sources.
//!
//! Every field is one key under `reception.*`; the source list, each
//! layout and the recent colours are one JSON key each. API keys never go here: they live in the system keyring
//! (`crate::gallery::keys`).

use std::time::Duration;

use chrono::{DateTime, TimeZone};

use serde::{Deserialize, Serialize};

use super::layout::{Layout, default_recent_colours};
use crate::gallery::{Limits, Source};
use crate::theme::Rgba;

/// What the reception screen shows while no one casts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "i64", into = "i64")]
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

/// Most space downloaded gallery pictures take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "i64", into = "i64")]
pub enum CacheSize {
    Mb512,
    #[default]
    Gb1,
    Gb2,
    Gb5,
    Unlimited,
}

impl CacheSize {
    pub const ALL: [Self; 5] = [
        Self::Mb512,
        Self::Gb1,
        Self::Gb2,
        Self::Gb5,
        Self::Unlimited,
    ];

    /// The cap in mebibytes, as stored; 0 is none.
    const fn mib(self) -> u64 {
        match self {
            Self::Mb512 => 512,
            Self::Gb1 => 1024,
            Self::Gb2 => 2048,
            Self::Gb5 => 5120,
            Self::Unlimited => 0,
        }
    }

    /// The cap in bytes; `None` without one.
    #[must_use]
    pub const fn bytes(self) -> Option<u64> {
        match self.mib() {
            0 => None,
            mib => Some(mib << 20),
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mb512 => "512 MB",
            Self::Gb1 => "1 GB",
            Self::Gb2 => "2 GB",
            Self::Gb5 => "5 GB",
            Self::Unlimited => "Unlimited",
        }
    }

    fn from_mib(mib: i64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|s| i64::try_from(s.mib()).is_ok_and(|m| m == mib))
    }
}

/// How long a downloaded gallery picture stays unused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "i64", into = "i64")]
pub enum CacheKeep {
    Days7,
    #[default]
    Days30,
    Days90,
    Forever,
}

impl CacheKeep {
    pub const ALL: [Self; 4] = [Self::Days7, Self::Days30, Self::Days90, Self::Forever];

    /// Days, as stored; 0 is for ever.
    const fn days(self) -> u64 {
        match self {
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Forever => 0,
        }
    }

    /// How long; `None` is for ever.
    #[must_use]
    pub const fn duration(self) -> Option<Duration> {
        match self.days() {
            0 => None,
            days => Some(Duration::from_hours(24 * days)),
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7 days",
            Self::Days30 => "30 days",
            Self::Days90 => "90 days",
            Self::Forever => "Forever",
        }
    }

    fn from_days(days: i64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| i64::try_from(k.days()).is_ok_and(|d| d == days))
    }
}

// The values the files hold. One a release does not know keeps the
// default instead of failing the whole file.

impl From<String> for Waiting {
    fn from(key: String) -> Self {
        Self::from_key(&key).unwrap_or_default()
    }
}

impl From<Waiting> for &'static str {
    fn from(waiting: Waiting) -> Self {
        waiting.key()
    }
}

impl From<i64> for Interval {
    fn from(secs: i64) -> Self {
        Self::from_secs(secs).unwrap_or_default()
    }
}

impl From<Interval> for i64 {
    fn from(interval: Interval) -> Self {
        i64::try_from(interval.duration().as_secs()).unwrap_or(i64::MAX)
    }
}

impl From<i64> for CacheSize {
    fn from(mib: i64) -> Self {
        Self::from_mib(mib).unwrap_or_default()
    }
}

impl From<CacheSize> for i64 {
    fn from(size: CacheSize) -> Self {
        i64::try_from(size.mib()).unwrap_or(0)
    }
}

impl From<i64> for CacheKeep {
    fn from(days: i64) -> Self {
        Self::from_days(days).unwrap_or_default()
    }
}

impl From<CacheKeep> for i64 {
    fn from(keep: CacheKeep) -> Self {
        i64::try_from(keep.days()).unwrap_or(0)
    }
}

/// How the clock shows the hour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeFormat {
    /// `21:40`
    #[default]
    #[serde(rename = "24h")]
    Hours24,
    /// `9:40 PM`
    #[serde(rename = "12h")]
    Hours12,
}

impl TimeFormat {
    pub const ALL: [Self; 2] = [Self::Hours24, Self::Hours12];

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

/// How a date reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateFormat {
    /// `Wed 10 Dec`
    #[default]
    Weekday,
    /// `10/12/2026`
    #[serde(rename = "dmy")]
    DayMonthYear,
    /// `12/10/2026`
    #[serde(rename = "mdy")]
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reception {
    /// Monitor the screen opens on, by name; `None` is the primary one.
    pub monitor: Option<String>,
    /// Open the screen full screen when ferricast starts (minimized too).
    pub open_at_start: bool,
    pub waiting: Waiting,
    #[serde(rename = "interval_secs")]
    pub interval: Interval,
    pub shuffle: bool,
    pub video_sound: bool,
    pub sources: Vec<Source>,
    /// Most space downloaded gallery pictures take.
    #[serde(rename = "cache_mib")]
    pub cache_size: CacheSize,
    /// How long an unused download stays.
    #[serde(rename = "cache_days")]
    pub cache_keep: CacheKeep,
    /// What the gallery shows over the photos.
    pub gallery_layout: Layout,
    /// What the clock screen shows.
    pub clock_layout: Layout,
    /// The colour picker's recent colours, newest first.
    pub recent_colours: Vec<Rgba>,
}

impl Default for Reception {
    fn default() -> Self {
        Self {
            monitor: None,
            open_at_start: true,
            waiting: Waiting::default(),
            interval: Interval::default(),
            shuffle: true,
            video_sound: false,
            sources: Vec::new(),
            cache_size: CacheSize::default(),
            cache_keep: CacheKeep::default(),
            gallery_layout: Layout::gallery(),
            clock_layout: Layout::clock(),
            recent_colours: default_recent_colours(),
        }
    }
}

impl Reception {
    /// How much the gallery's downloads may take and how long they stay.
    #[must_use]
    pub const fn cache_limits(&self) -> Limits {
        Limits {
            size: self.cache_size.bytes(),
            keep: self.cache_keep.duration(),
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
    const SHUFFLE: &'static str = "reception.shuffle";
    const VIDEO_SOUND: &'static str = "reception.video_sound";
    const SOURCES: &'static str = "reception.sources";
    const CACHE_SIZE: &'static str = "reception.cache_mib";
    const CACHE_KEEP: &'static str = "reception.cache_days";
    const GALLERY_LAYOUT: &'static str = "reception.gallery_layout";
    const CLOCK_LAYOUT: &'static str = "reception.clock_layout";
    const RECENT_COLOURS: &'static str = "reception.recent_colours";

    /// Every key with the value to store.
    pub(super) fn values(&self) -> Vec<(&'static str, Value)> {
        let interval = i64::try_from(self.interval.duration().as_secs()).unwrap_or(i64::MAX);
        let sources = serde_json::to_string(&self.sources).unwrap_or_else(|e| {
            tracing::warn!("gallery sources not saved: {e}");
            "[]".to_owned()
        });
        let recent = serde_json::to_string(&self.recent_colours).unwrap_or_else(|e| {
            tracing::warn!("recent colours not saved: {e}");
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
            (Self::SHUFFLE, Value::Bool(self.shuffle)),
            (Self::VIDEO_SOUND, Value::Bool(self.video_sound)),
            (Self::SOURCES, Value::Text(sources)),
            (
                Self::CACHE_SIZE,
                Value::Int(i64::try_from(self.cache_size.mib()).unwrap_or(0)),
            ),
            (
                Self::CACHE_KEEP,
                Value::Int(i64::try_from(self.cache_keep.days()).unwrap_or(0)),
            ),
            (
                Self::GALLERY_LAYOUT,
                Value::Text(self.gallery_layout.to_json()),
            ),
            (Self::CLOCK_LAYOUT, Value::Text(self.clock_layout.to_json())),
            (Self::RECENT_COLOURS, Value::Text(recent)),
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
            shuffle: flag(Self::SHUFFLE, defaults.shuffle),
            video_sound: flag(Self::VIDEO_SOUND, defaults.video_sound),
            sources,
            cache_size: match get(Self::CACHE_SIZE) {
                Some(Value::Int(mib)) => CacheSize::from_mib(mib).unwrap_or(defaults.cache_size),
                _ => defaults.cache_size,
            },
            cache_keep: match get(Self::CACHE_KEEP) {
                Some(Value::Int(days)) => CacheKeep::from_days(days).unwrap_or(defaults.cache_keep),
                _ => defaults.cache_keep,
            },
            gallery_layout: text(Self::GALLERY_LAYOUT).map_or(defaults.gallery_layout, |json| {
                Layout::from_json(&json, Layout::gallery)
            }),
            clock_layout: text(Self::CLOCK_LAYOUT).map_or(defaults.clock_layout, |json| {
                Layout::from_json(&json, Layout::clock)
            }),
            recent_colours: text(Self::RECENT_COLOURS)
                .and_then(|json| {
                    serde_json::from_str(&json)
                        .inspect_err(|e| tracing::warn!("recent colours unreadable: {e}"))
                        .ok()
                })
                .unwrap_or(defaults.recent_colours),
        }
    }

    /// Which kind of value each key holds.
    fn kind(key: &str) -> ValueKind {
        match key {
            Self::OPEN_AT_START | Self::SHUFFLE | Self::VIDEO_SOUND => ValueKind::Bool,
            Self::INTERVAL | Self::CACHE_SIZE | Self::CACHE_KEEP => ValueKind::Int,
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

impl super::legacy::LegacyStore {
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
            shuffle: false,
            video_sound: true,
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
            cache_size: CacheSize::Unlimited,
            cache_keep: CacheKeep::Days7,
            gallery_layout: Layout::clock(),
            clock_layout: Layout {
                elements: Vec::new(),
            },
            recent_colours: vec![Rgba::new(1, 2, 3, 4)],
        };
        assert_eq!(round_trip(&reception), reception);
        assert_eq!(round_trip(&Reception::default()), Reception::default());
    }

    #[test]
    fn missing_or_foreign_values_keep_the_defaults() {
        let reception = Reception::from_values(|key| match key {
            "reception.interval_secs" => Some(Value::Int(7)),
            "reception.cache_mib" => Some(Value::Int(3)),
            "reception.cache_days" => Some(Value::Int(-1)),
            "reception.waiting" => Some(Value::Text("aquarium".to_owned())),
            "reception.sources" => Some(Value::Text("{not json".to_owned())),
            "reception.gallery_layout" => Some(Value::Text("[1, 2".to_owned())),
            "reception.recent_colours" => Some(Value::Text(r#"["red"]"#.to_owned())),
            _ => None,
        });
        assert_eq!(reception, Reception::default());
    }

    #[test]
    fn cache_limits_read_as_the_gallery_uses_them() {
        assert_eq!(CacheSize::default().bytes(), Some(1 << 30));
        assert_eq!(CacheSize::Unlimited.bytes(), None);
        assert_eq!(
            CacheKeep::default().duration(),
            Some(Duration::from_hours(24 * 30))
        );
        assert_eq!(CacheKeep::Forever.duration(), None);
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
