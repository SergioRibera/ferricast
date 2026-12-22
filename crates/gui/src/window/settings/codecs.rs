//! Settings · Codecs: per codec, the encoders or decoders this computer
//! has, in the order ferricast tries them. Moving one up makes it the
//! preferred one; the order applies to the next cast.

use std::collections::BTreeSet;
use std::sync::Arc;

use ferricast::codec::{Availability, BackendReport};
use ferricast::{Acceleration, AudioCodec, BackendId, Codec, CodecTarget};
use freya::prelude::*;
use freya::radio::use_radio;

use super::{Control, current, edit_settings, section, setting_row};
use crate::config::{Codecs, codec_orders};
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, Rgb, size};
use crate::ui::{Button, ButtonKind, Toggle, card, dot, mono, paragraph_text, text, use_palette};

/// One codec job and the standing of each of its backends.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    target: CodecTarget,
    /// "H.264 video", "AAC audio".
    title: &'static str,
    reports: Vec<BackendReport>,
}

impl Job {
    /// The backends this build has for the job. Backends of other
    /// systems are never compiled, so they are not listed.
    fn compiled(&self) -> impl Iterator<Item = &BackendReport> {
        self.reports.iter().filter(|r| r.acceleration.is_some())
    }
}

/// Every job Settings · Codecs lists. The first six follow
/// [`codec_orders`]; the last has no stored order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inventory {
    jobs: Vec<Job>,
}

impl Inventory {
    /// Probe every backend; loads drivers, so run it off the UI thread.
    fn scan() -> Self {
        use ferricast::decoder::{AacDecoder, AlacDecoder, H264Decoder, H265Decoder};
        use ferricast::encoder::{h264::H264Encoder, h265::H265Encoder, opus::OpusEncoder};
        let job = |target, title, reports| Job {
            target,
            title,
            reports,
        };
        let scanned = Self {
            jobs: vec![
                job(
                    CodecTarget::encode(Codec::H264),
                    "H.264 video",
                    H264Encoder::backends(),
                ),
                job(
                    CodecTarget::decode(Codec::H264),
                    "H.264 video",
                    H264Decoder::backends(),
                ),
                job(
                    CodecTarget::encode(Codec::H265),
                    "HEVC video",
                    H265Encoder::backends(),
                ),
                job(
                    CodecTarget::decode(Codec::H265),
                    "HEVC video",
                    H265Decoder::backends(),
                ),
                job(
                    CodecTarget::decode(AudioCodec::Aac),
                    "AAC audio",
                    AacDecoder::backends(),
                ),
                job(
                    CodecTarget::encode(AudioCodec::Opus),
                    "Opus audio",
                    OpusEncoder::backends(),
                ),
                job(
                    CodecTarget::decode(AudioCodec::Alac),
                    "ALAC audio",
                    AlacDecoder::backends(),
                ),
            ],
        };
        for report in scanned.jobs.iter().flat_map(Job::compiled) {
            if let Availability::Unavailable { reason } = &report.availability {
                tracing::info!(backend = report.backend.name(), job = %report.target.env_var(), "codec unavailable: {reason}");
            }
        }
        scanned
    }

    /// The tab's subtitle: which hardware codecs run here.
    #[must_use]
    pub fn summary(&self) -> String {
        let hardware: BTreeSet<&str> = self
            .jobs
            .iter()
            .flat_map(Job::compiled)
            .filter(|r| {
                r.acceleration == Some(Acceleration::Hardware)
                    && r.availability == Availability::Available
            })
            .map(|r| backend_label(r.backend))
            .collect();
        if hardware.is_empty() {
            "No hardware codec works on this computer; casts use the processor.".to_owned()
        } else {
            format!(
                "Hardware on this computer: {}.",
                hardware.into_iter().collect::<Vec<_>>().join(", ")
            )
        }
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

/// Which side of a cast a job serves, and its jobs by index.
const GROUPS: [(&str, &[usize]); 2] = [("Sending", &[0, 2, 5]), ("Receiving", &[1, 3, 4, 6])];

/// Jobs without a stored order: shown, not reordered.
const FIXED: [usize; 1] = [6];

/// The compiled backends of `job` in the order selection tries them:
/// the stored order first (names this build lacks are dropped), then the
/// rest in automatic order.
fn effective_order(job: &Job, stored: Option<&str>) -> Vec<BackendId> {
    let compiled: Vec<BackendId> = job.compiled().map(|r| r.backend).collect();
    let mut order: Vec<BackendId> = stored
        .unwrap_or_default()
        .split(',')
        .filter_map(|name| name.parse::<BackendId>().ok())
        .filter(|b| compiled.contains(b))
        .collect();
    order.dedup();
    order.extend(
        compiled
            .iter()
            .filter(|b| !order.contains(b))
            .copied()
            .collect::<Vec<_>>(),
    );
    order
}

/// `order` with `backend` swapped with its neighbour `delta` steps away.
/// `None` when it cannot move.
fn moved(order: &[BackendId], backend: BackendId, delta: isize) -> Option<Vec<BackendId>> {
    let at = order.iter().position(|b| *b == backend)?;
    let to = at
        .checked_add_signed(delta)
        .filter(|&to| to < order.len())?;
    let mut next = order.to_vec();
    next.swap(at, to);
    Some(next)
}

/// What to store for `order`: nothing when it is the automatic one.
fn stored_order(job: &Job, order: &[BackendId]) -> Option<String> {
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

/// Short status and tone of a backend on this computer.
fn status(report: &BackendReport) -> (&'static str, Tone) {
    match &report.availability {
        Availability::NotCompiled { .. } | Availability::Unavailable { .. } => {
            ("Unavailable", Tone::Muted)
        }
        Availability::Unprobed if report.acceleration == Some(Acceleration::Hardware) => {
            ("Untested", Tone::Warn)
        }
        _ => ("Ready", Tone::Ready),
    }
}

/// The second line of a row: hardware or software, and what to know.
fn detail(report: &BackendReport) -> String {
    let kind = match report.acceleration {
        Some(Acceleration::Hardware) => "Hardware",
        _ => "Software",
    };
    match &report.availability {
        // The probe's own words are in the log; the row says what it means.
        Availability::Unavailable { .. } => {
            format!("{kind} · this computer's driver or GPU cannot run it")
        }
        _ if report.backend == BackendId::OpusRs => format!("{kind} · up to 96 kbps"),
        _ if !report.automatic => format!("{kind} · used only when moved above the others"),
        _ => kind.to_owned(),
    }
}

/// How a backend is called in the list.
fn backend_label(backend: BackendId) -> &'static str {
    match backend {
        BackendId::X264 => "x264",
        BackendId::OpenH264 => "OpenH264",
        BackendId::Vaapi => "VA-API",
        BackendId::Nvenc => "NVIDIA NVENC",
        BackendId::Nvdec => "NVIDIA NVDEC",
        BackendId::RustHevc => "rust_h265",
        BackendId::RustVp8 => "vp8-decoder",
        BackendId::RustVp9 => "rusty_vp9",
        BackendId::Rav1d => "rav1d",
        BackendId::FdkAac => "Fraunhofer FDK AAC",
        BackendId::Symphonia => "Symphonia",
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
            return rect().width(Size::fill()).child(text(
                "Checking this computer's codecs…",
                size::BODY,
                p.fg_muted,
            ));
        };
        if inventory.jobs.is_empty() {
            return rect().width(Size::fill()).child(text(
                "The codecs could not be listed; see the log for why.",
                size::BODY,
                p.fg_muted,
            ));
        }

        let orders = codec_orders(&codecs);
        let groups = GROUPS.iter().map(|(title, jobs)| {
            let lists = jobs.iter().filter_map(|&index| {
                let job = inventory.jobs.get(index)?;
                let stored = orders.get(index).and_then(|(_, o)| *o);
                let order = effective_order(job, stored);
                let rows = rows(index, job, &order);
                (!rows.is_empty()).then(|| {
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(16., 0., 0., 0.))
                        .spacing(6.)
                        .child(text(job.title, size::BODY, p.fg_muted))
                        .children(rows)
                        .into_element()
                })
            });
            rect()
                .width(Size::fill())
                .margin(Gaps::new(24., 0., 0., 0.))
                .child(section(&p, title))
                .children(lists)
                .into_element()
        });

        let cache = Toggle::new(codecs.selection_cache)
            .on_change(|on| edit_settings(|s| s.codecs.selection_cache = on));

        rect()
            .width(Size::fill())
            .child(paragraph_text(
                "Ferricast tries these from the top and uses the first that works. Move one up to prefer it.",
                size::BODY,
                p.fg_muted,
            ))
            .children(groups)
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(28., 0., 0., 0.))
                    .child(setting_row(
                        &p,
                        "Remember what worked",
                        "Start with the codec that opened last time instead of trying them all again.",
                        (Control::Toggle, cache.into_element()),
                        52.,
                    )),
            )
    }
}

fn rows(index: usize, job: &Job, order: &[BackendId]) -> Vec<Element> {
    let reorder = !FIXED.contains(&index) && order.len() > 1;
    order
        .iter()
        .enumerate()
        .filter_map(|(rank, backend)| {
            let report = job.compiled().find(|r| r.backend == *backend)?;
            let on_move = reorder.then(|| {
                let job = job.clone();
                let order = order.to_vec();
                let backend = *backend;
                EventHandler::new(move |delta: isize| {
                    let Some(next) = moved(&order, backend, delta) else {
                        return;
                    };
                    let value = stored_order(&job, &next);
                    edit_settings(|s| set_order(&mut s.codecs, index, value));
                })
            });
            let (status, tone) = status(report);
            Some(
                CodecRow {
                    rank: rank + 1,
                    name: backend_label(report.backend),
                    detail: detail(report),
                    status,
                    tone,
                    can_up: rank > 0,
                    can_down: rank + 1 < order.len(),
                    on_move,
                }
                .into_element(),
            )
        })
        .collect()
}

#[derive(Clone, PartialEq)]
struct CodecRow {
    rank: usize,
    name: &'static str,
    detail: String,
    status: &'static str,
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
            .height(Size::px(52.))
            .padding(Gaps::new(0., 16., 0., 16.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(16.)
            .child(rect().width(Size::px(20.)).child(mono(
                self.rank.to_string(),
                size::BODY,
                p.fg_subtle,
            )))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(2.)
                    .child(text(self.name, size::BODY, p.fg_default))
                    .child(text(self.detail.clone(), size::CAPTION, p.fg_muted)),
            )
            .child(
                rect()
                    .width(Size::px(110.))
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(8.)
                    .child(dot(self.tone.color(&p), 8.))
                    .child(text(self.status, size::LABEL, p.fg_default)),
            )
            .maybe(self.on_move.is_some(), |el| {
                el.child(mover("↑", self.can_up, -1))
                    .child(mover("↓", self.can_down, 1))
            })
    }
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
            title: "H.264 video",
            reports: vec![
                report(BackendId::Nvenc, true),
                report(BackendId::Vaapi, true),
                report(BackendId::X264, true),
                report(BackendId::VideoToolbox, false),
            ],
        }
    }

    #[test]
    fn other_systems_backends_are_not_listed() {
        let order = effective_order(&job(), None);
        assert!(!order.contains(&BackendId::VideoToolbox));
    }

    #[test]
    fn stored_orders_lead_and_unknown_names_drop() {
        let order = effective_order(&job(), Some("x264,ffmpeg,vaapi"));
        assert_eq!(order, [BackendId::X264, BackendId::Vaapi, BackendId::Nvenc]);
    }

    #[test]
    fn the_automatic_order_is_not_stored() {
        let job = job();
        let automatic = effective_order(&job, None);
        assert_eq!(stored_order(&job, &automatic), None);
        let next = moved(&automatic, BackendId::X264, -1).unwrap();
        assert_eq!(
            stored_order(&job, &next).as_deref(),
            Some("nvenc,x264,vaapi")
        );
        assert!(moved(&automatic, BackendId::Nvenc, -1).is_none());
    }
}
