//! Settings · Codecs: every codec backend of this build per job, ranked
//! in the order selection tries them, with whether it can run here. The
//! order of a job can be changed; it is persisted and applied as the
//! job's `FERRICAST_*_BACKEND` selection on the next start.

use std::collections::BTreeSet;
use std::sync::Arc;

use ferricast::codec::{Availability, BackendReport};
use ferricast::{Acceleration, AudioCodec, BackendId, Codec, CodecTarget};
use freya::prelude::*;
use freya::radio::use_radio;

use super::{current, edit_settings, notify_restart};
use crate::config::{Codecs, codec_orders};
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, Rgb, size};
use crate::ui::{Button, ButtonKind, Toggle, caption, card, dot, mono, text, use_palette};

/// One codec job and the standing of each of its backends.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    target: CodecTarget,
    codec: &'static str,
    reports: Vec<BackendReport>,
}

/// Every job Settings · Codecs lists. The first six follow
/// [`codec_orders`]; the last has no persisted order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inventory {
    jobs: Vec<Job>,
}

impl Inventory {
    /// Probe every backend; loads drivers, so run it off the UI thread.
    fn scan() -> Self {
        use ferricast::decoder::{AacDecoder, AlacDecoder, H264Decoder, H265Decoder};
        use ferricast::encoder::{h264::H264Encoder, h265::H265Encoder, opus::OpusEncoder};
        let job = |target, codec, reports| Job {
            target,
            codec,
            reports,
        };
        Self {
            jobs: vec![
                job(CodecTarget::encode(Codec::H264), "H.264", H264Encoder::backends()),
                job(CodecTarget::decode(Codec::H264), "H.264", H264Decoder::backends()),
                job(CodecTarget::encode(Codec::H265), "HEVC", H265Encoder::backends()),
                job(CodecTarget::decode(Codec::H265), "HEVC", H265Decoder::backends()),
                job(CodecTarget::decode(AudioCodec::Aac), "AAC", AacDecoder::backends()),
                job(CodecTarget::encode(AudioCodec::Opus), "Opus", OpusEncoder::backends()),
                job(CodecTarget::decode(AudioCodec::Alac), "ALAC", AlacDecoder::backends()),
            ],
        }
    }

    /// The tab's subtitle: what is compiled and what runs here.
    #[must_use]
    pub fn summary(&self) -> String {
        let reports = || self.jobs.iter().flat_map(|j| j.reports.iter());
        let compiled: BTreeSet<BackendId> = reports()
            .filter(|r| r.acceleration.is_some())
            .map(|r| r.backend)
            .collect();
        let ready: BTreeSet<BackendId> = reports()
            .filter(|r| status(r).1 != Tone::Muted)
            .map(|r| r.backend)
            .collect();
        let hardware: BTreeSet<&str> = reports()
            .filter(|r| {
                r.acceleration == Some(Acceleration::Hardware)
                    && r.availability == Availability::Available
            })
            .map(|r| r.backend.name())
            .collect();
        let hardware = if hardware.is_empty() {
            "no hardware codec here".to_owned()
        } else {
            format!("hardware: {}", hardware.into_iter().collect::<Vec<_>>().join(", "))
        };
        format!(
            "Codecs · {} backends compiled · {} ready here · {hardware}",
            compiled.len(),
            ready.len()
        )
    }
}

static INVENTORY: tokio::sync::OnceCell<Arc<Inventory>> = tokio::sync::OnceCell::const_new();

/// The backend inventory, scanned once per process.
pub async fn inventory() -> Arc<Inventory> {
    INVENTORY
        .get_or_init(|| async {
            let scanned = tokio::task::spawn_blocking(Inventory::scan)
                .await
                .inspect_err(|e| tracing::warn!(%e, "codec scan"))
                .unwrap_or_default();
            Arc::new(scanned)
        })
        .await
        .clone()
}

/// Backends that only exist on one OS; listed apart for H.264 encode.
const fn is_platform(backend: BackendId) -> bool {
    matches!(
        backend,
        BackendId::MediaFoundation
            | BackendId::VideoToolbox
            | BackendId::AudioToolbox
            | BackendId::MediaCodec
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Platform,
    Portable,
}

impl Filter {
    const fn keeps(self, backend: BackendId) -> bool {
        match self {
            Self::All => true,
            Self::Platform => is_platform(backend),
            Self::Portable => !is_platform(backend),
        }
    }
}

/// A block of rows: a caption, the job, which of its backends, and
/// whether the order of the job can be changed here.
struct Section {
    caption: &'static str,
    job: usize,
    filter: Filter,
    reorder: bool,
}

const SECTIONS: [Section; 8] = [
    Section { caption: "VIDEO · ENCODE (sender)", job: 0, filter: Filter::Portable, reorder: true },
    Section { caption: "VIDEO · ENCODE · platform codecs (target-gated)", job: 0, filter: Filter::Platform, reorder: false },
    Section { caption: "VIDEO · DECODE (receiver) · H.264", job: 1, filter: Filter::All, reorder: true },
    Section { caption: "HEVC · ENCODE", job: 2, filter: Filter::All, reorder: true },
    Section { caption: "HEVC · DECODE", job: 3, filter: Filter::All, reorder: true },
    Section { caption: "AUDIO · AAC · DECODE", job: 4, filter: Filter::All, reorder: true },
    Section { caption: "AUDIO · OPUS · ENCODE", job: 5, filter: Filter::All, reorder: true },
    Section { caption: "AUDIO · ALAC · DECODE", job: 6, filter: Filter::All, reorder: false },
];

/// The compiled backends of `job` in the order selection tries them:
/// the persisted order first (names this build lacks are dropped), then
/// the rest in automatic order.
fn effective_order(job: &Job, persisted: Option<&str>) -> Vec<BackendId> {
    let compiled: Vec<BackendId> = job
        .reports
        .iter()
        .filter(|r| r.acceleration.is_some())
        .map(|r| r.backend)
        .collect();
    let mut order: Vec<BackendId> = persisted
        .unwrap_or_default()
        .split(',')
        .filter_map(|name| name.parse::<BackendId>().ok())
        .filter(|b| compiled.contains(b))
        .collect();
    order.dedup();
    order.extend(compiled.iter().filter(|b| !order.contains(b)).copied().collect::<Vec<_>>());
    order
}

/// `order` with `backend` swapped with its neighbour `delta` steps away
/// among the backends `filter` keeps. `None` when it cannot move.
fn moved(order: &[BackendId], filter: Filter, backend: BackendId, delta: isize) -> Option<Vec<BackendId>> {
    let slots: Vec<usize> = (0..order.len()).filter(|&i| filter.keeps(order[i])).collect();
    let at = slots.iter().position(|&i| order[i] == backend)?;
    let to = at.checked_add_signed(delta).filter(|&to| to < slots.len())?;
    let mut next = order.to_vec();
    next.swap(slots[at], slots[to]);
    Some(next)
}

/// What to persist for `order`: nothing when it is the automatic one.
fn persisted_order(job: &Job, order: &[BackendId]) -> Option<String> {
    let automatic = effective_order(job, None);
    (order != automatic.as_slice())
        .then(|| order.iter().map(|b| b.name()).collect::<Vec<_>>().join(","))
}

fn set_order(codecs: &mut Codecs, job: usize, order: Option<String>) {
    let field = match job {
        0 => &mut codecs.video_encode_order,
        1 => &mut codecs.h264_decode_backend,
        2 => &mut codecs.h265_encode_order,
        3 => &mut codecs.h265_decode_order,
        4 => &mut codecs.aac_decoder,
        5 => &mut codecs.opus_encode_order,
        _ => return,
    };
    *field = order;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Ready,
    Warn,
    Muted,
}

impl Tone {
    const fn color(self, p: &Palette) -> Rgb {
        match self {
            Self::Ready => p.signal_ready,
            Self::Warn => p.signal_warn,
            Self::Muted => p.fg_subtle,
        }
    }
}

/// Status text and tone of a backend on this machine.
fn status(report: &BackendReport) -> (String, Tone) {
    let place = match report.acceleration {
        Some(Acceleration::Hardware) => "GPU",
        _ => "CPU",
    };
    match &report.availability {
        Availability::NotCompiled {
            platform: Some(platform),
            ..
        } => (platform.clone(), Tone::Muted),
        Availability::NotCompiled { .. } => ("not in this build".to_owned(), Tone::Muted),
        Availability::Unavailable { .. } => ("unavailable".to_owned(), Tone::Muted),
        _ if report.backend == BackendId::OpusRs => ("capped 96 kbps".to_owned(), Tone::Warn),
        _ if !report.automatic => ("opt-in".to_owned(), Tone::Warn),
        Availability::Unprobed if report.acceleration == Some(Acceleration::Hardware) => {
            ("untested · GPU".to_owned(), Tone::Warn)
        }
        _ => (format!("ready · {place}"), Tone::Ready),
    }
}

/// The second line of a row: why it stands where it does.
fn detail(report: &BackendReport, target: CodecTarget) -> String {
    match &report.availability {
        Availability::Unavailable { reason } => reason.clone(),
        Availability::NotCompiled { feature, .. } => format!("feature: {feature}"),
        Availability::Available | Availability::Unprobed => {
            let kind = match report.acceleration {
                Some(Acceleration::Hardware) => "hardware",
                _ => "software",
            };
            if report.automatic {
                format!("{kind} · picked automatically")
            } else {
                format!("{kind} · {}={} to use it", target.env_var(), report.backend.name())
            }
        }
    }
}

/// How a backend is called in the list.
fn backend_label(backend: BackendId) -> &'static str {
    match backend {
        BackendId::X264 => "x264 (software)",
        BackendId::OpenH264 => "openh264 (software)",
        BackendId::Vaapi => "VA-API",
        BackendId::Nvenc => "ferricast-nvcodec (NVENC)",
        BackendId::Nvdec => "ferricast-nvcodec (NVDEC)",
        BackendId::RustHevc => "rust_h265 (software)",
        BackendId::RustVp8 => "vp8-decoder (software)",
        BackendId::RustVp9 => "rusty_vp9 (software)",
        BackendId::Rav1d => "rav1d (software)",
        BackendId::FdkAac => "libfdk-aac",
        BackendId::Symphonia => "symphonia",
        BackendId::Libopus => "libopus",
        BackendId::OpusRs => "opus-rs",
        BackendId::Pcm => "PCM",
        BackendId::MediaFoundation => "Media Foundation",
        BackendId::VideoToolbox => "VideoToolbox",
        BackendId::AudioToolbox => "AudioToolbox",
        BackendId::MediaCodec => "MediaCodec",
        _ => backend.name(),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct CodecsTab;

impl Component for CodecsTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let settings_radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let scan = use_future(|| async { inventory().await });
        let codecs = current(&settings_radio.read()).codecs;
        let inventory = scan.read().ok().cloned();

        let Some(inventory) = inventory else {
            return rect()
                .width(Size::fill())
                .child(caption("VIDEO · ENCODE (sender)", &p))
                .child(
                    rect()
                        .margin(Gaps::new(18., 0., 0., 0.))
                        .child(text("Probing codec backends…", size::BODY, p.fg_muted)),
                );
        };
        if inventory.jobs.is_empty() {
            return rect().width(Size::fill()).child(text(
                "The codec backends could not be listed; see the log for why.",
                size::BODY,
                p.fg_muted,
            ));
        }

        let orders = codec_orders(&codecs);
        let sections = SECTIONS.iter().enumerate().filter_map(|(index, section)| {
            let job = inventory.jobs.get(section.job)?;
            let persisted = orders.get(section.job).and_then(|(_, o)| *o);
            let order = effective_order(job, persisted);
            let rows: Vec<Element> = rows(job, section, &order);
            (!rows.is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(if index == 0 { 0. } else { 14. }, 0., 0., 0.))
                    .child(caption(section.caption, &p))
                    .child(
                        rect()
                            .width(Size::fill())
                            .margin(Gaps::new(if index == 0 { 4. } else { 6. }, 0., 0., 0.))
                            .spacing(10.)
                            .children(rows),
                    )
                    .into_element()
            })
        });

        rect()
            .width(Size::fill())
            .children(sections)
            .child(
                rect()
                    .margin(Gaps::new(14., 0., 0., 0.))
                    .child(text(
                        "FERRICAST_<CODEC>_<ENCODE|DECODE>_BACKEND in the environment overrides these orders.",
                        size::CAPTION,
                        p.fg_subtle,
                    )),
            )
            .child(
                rect()
                    .margin(Gaps::new(24., 0., 0., 0.))
                    .child(IstmoCard {
                        cache: codecs.selection_cache,
                        publish: codecs.publish_plugin,
                    }),
            )
    }
}

fn rows(job: &Job, section: &Section, order: &[BackendId]) -> Vec<Element> {
    let ranked = order.iter().filter(|b| section.filter.keeps(**b));
    let ranked_count = ranked.clone().count();
    let compiled = ranked.enumerate().filter_map(|(rank, backend)| {
        let report = job.reports.iter().find(|r| r.backend == *backend)?;
        let on_move = section.reorder.then(|| {
            let job = job.clone();
            let order = order.to_vec();
            let filter = section.filter;
            let backend = *backend;
            let job_index = section.job;
            EventHandler::new(move |delta: isize| {
                let Some(next) = moved(&order, filter, backend, delta) else {
                    return;
                };
                let value = persisted_order(&job, &next);
                edit_settings(|s| set_order(&mut s.codecs, job_index, value));
                notify_restart("The new codec order");
            })
        });
        Some(row(job, report, Some(rank + 1), rank > 0, rank + 1 < ranked_count, on_move))
    });
    let absent = job
        .reports
        .iter()
        .filter(|r| r.acceleration.is_none() && section.filter.keeps(r.backend))
        .map(|report| row(job, report, None, false, false, None));
    compiled.chain(absent).collect()
}

fn row(
    job: &Job,
    report: &BackendReport,
    rank: Option<usize>,
    can_up: bool,
    can_down: bool,
    on_move: Option<EventHandler<isize>>,
) -> Element {
    let (status, tone) = status(report);
    CodecRow {
        rank,
        key: report.backend.name(),
        title: format!("{} · {}", job.codec, backend_label(report.backend)),
        sub: detail(report, job.target),
        status,
        tone,
        can_up,
        can_down,
        on_move,
    }
    .into_element()
}

#[derive(Clone, PartialEq)]
struct CodecRow {
    rank: Option<usize>,
    key: &'static str,
    title: String,
    sub: String,
    status: String,
    tone: Tone,
    can_up: bool,
    can_down: bool,
    on_move: Option<EventHandler<isize>>,
}

impl Component for CodecRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mover = |label: &'static str, enabled: bool, delta: isize| {
            let handler = self.on_move.clone().filter(|_| enabled);
            let button = Button::new(label)
                .size(Size::px(28.), 24.)
                .radius(crate::theme::radius::THUMB)
                .font_size(size::LABEL);
            match handler {
                Some(handler) => button.on_press(move |()| handler.call(delta)),
                None => button.kind(ButtonKind::Disabled),
            }
        };
        card(&p)
            .height(Size::px(56.))
            .child(
                rect()
                    .position(Position::new_absolute().top(8.).left(16.))
                    .child(mono(
                        self.rank.map_or_else(|| "—".to_owned(), |r| format!("#{r}")),
                        size::BODY,
                        p.fg_muted,
                    )),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(8.).left(56.))
                    .width(Size::fill())
                    .padding(Gaps::new(0., 300., 0., 0.))
                    .child(text(self.key, size::CAPTION, p.fg_muted))
                    .child(
                        rect()
                            .margin(Gaps::new(0., 0., 0., 0.))
                            .child(text(self.title.clone(), size::BODY_LG, p.fg_default)),
                    )
                    .child(text(self.sub.clone(), size::CAPTION, p.fg_muted)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(16.).right(16.))
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(8.)
                    .maybe(self.on_move.is_some(), |el| {
                        el.child(mover("↑", self.can_up, -1))
                            .child(mover("↓", self.can_down, 1))
                    })
                    .child(
                        rect()
                            .width(Size::px(106.))
                            .child(text(self.status.clone(), size::LABEL, p.fg_default)),
                    )
                    .child(dot(self.tone.color(&p), 8.)),
            )
    }
}

/// Whether this build has the istmo codec plugin.
const PLUGIN: bool = cfg!(feature = "istmo");

/// The istmo codec plugin card and the selection-cache switch.
#[derive(Clone, Copy, PartialEq)]
struct IstmoCard {
    cache: bool,
    publish: bool,
}

impl Component for IstmoCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let cache = Toggle::new(self.cache).on_change(|on| {
            edit_settings(|s| s.codecs.selection_cache = on);
            notify_restart("The backend-selection cache");
        });
        let publish = Toggle::new(PLUGIN && self.publish)
            .enabled(PLUGIN)
            .on_change(|on| {
                edit_settings(|s| s.codecs.publish_plugin = on);
                #[cfg(feature = "istmo")]
                crate::codec_plugin::set_published(on);
            });
        let line = |content: &'static str, color: Rgb| text(content, size::LABEL, color);
        card(&p)
            .height(Size::px(160.))
            .padding(Gaps::new(14., 36., 0., 24.))
            .child(text("istmo codec plugin · ferricast.codec", size::BODY_LG, p.fg_default))
            .child(
                rect()
                    .margin(Gaps::new(4., 0., 0., 0.))
                    .child(line(
                        if PLUGIN {
                            "feature: istmo · crate: ferricast-codec · on the app's istmo runtime"
                        } else {
                            "feature: istmo · crate: ferricast-codec · not in this build"
                        },
                        p.fg_muted,
                    )),
            )
            .child(
                rect().margin(Gaps::new(9., 0., 0., 0.)).child(line(
                    "Exposes capabilities / gpus / resolve / open / close to Rust, Kotlin + Swift clients.",
                    p.fg_muted,
                )),
            )
            .child(
                rect().margin(Gaps::new(5., 0., 0., 0.)).child(line(
                    "Frames stay on the Rust side — session handle opens a direct data plane (no copy over istmo wire).",
                    p.fg_muted,
                )),
            )
            .child(switch_line(
                &p,
                if PLUGIN {
                    "Publish the plugin · answers calls to ferricast.codec"
                } else {
                    "Publish the plugin · needs a build with the istmo feature"
                },
                publish,
                9.,
            ))
            .child(switch_line(&p, "Backend-selection cache (per-GPU)", cache, 0.))
    }
}

fn switch_line(p: &Palette, label: &'static str, toggle: Toggle, top: f32) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(20.))
        .margin(Gaps::new(top, 0., 0., 0.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .child(
            rect()
                .width(Size::flex(1.))
                .child(text(label, size::LABEL, p.fg_default)),
        )
        .child(toggle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(backend: BackendId, compiled: bool) -> BackendReport {
        BackendReport {
            backend,
            target: CodecTarget::encode(Codec::H264),
            acceleration: compiled.then_some(Acceleration::Software),
            automatic: true,
            availability: if compiled {
                Availability::Unprobed
            } else {
                Availability::NotCompiled {
                    feature: "x".into(),
                    platform: None,
                }
            },
        }
    }

    fn job() -> Job {
        Job {
            target: CodecTarget::encode(Codec::H264),
            codec: "H.264",
            reports: vec![
                report(BackendId::Nvenc, true),
                report(BackendId::MediaFoundation, true),
                report(BackendId::Vaapi, true),
                report(BackendId::X264, true),
                report(BackendId::VideoToolbox, false),
            ],
        }
    }

    #[test]
    fn persisted_orders_lead_and_unknown_names_drop() {
        let order = effective_order(&job(), Some("x264,ffmpeg,vaapi"));
        assert_eq!(
            order,
            [BackendId::X264, BackendId::Vaapi, BackendId::Nvenc, BackendId::MediaFoundation]
        );
    }

    #[test]
    fn moving_skips_backends_outside_the_section() {
        let order = effective_order(&job(), None);
        let next = moved(&order, Filter::Portable, BackendId::Vaapi, -1).unwrap();
        assert_eq!(
            next,
            [BackendId::Vaapi, BackendId::MediaFoundation, BackendId::Nvenc, BackendId::X264]
        );
        assert!(moved(&order, Filter::Portable, BackendId::Nvenc, -1).is_none());
    }

    #[test]
    fn the_automatic_order_is_not_persisted() {
        let job = job();
        let automatic = effective_order(&job, None);
        assert_eq!(persisted_order(&job, &automatic), None);
        let next = moved(&automatic, Filter::All, BackendId::X264, -1).unwrap();
        assert_eq!(
            persisted_order(&job, &next).as_deref(),
            Some("nvenc,media-foundation,x264,vaapi")
        );
    }
}
