//! Settings · GPU: which GPU the hardware encoders and decoders run on
//! (the `--gpu` grammar, persisted) and the GPUs `--list-gpus` reports.

use std::rc::Rc;
use std::time::Duration;

use ferricast::{BackendId, GPU_ENV_VAR, Gpu, GpuId, GpuKind, GpuPreference, StreamManager};
use freya::prelude::*;
use freya::radio::use_radio;

use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, radius, size};
use crate::ui::{
    TextField, caption, divider, fitting_columns, mono, paragraph_text, stroke, text,
    use_interaction, use_palette,
};

/// How long a text field must stay still before its value is saved.
const COMMIT_DELAY: Duration = Duration::from_millis(500);

/// Run `commit` with `value`'s text once it has not changed for
/// [`COMMIT_DELAY`], so typing does not rewrite the store per key.
pub(super) fn use_debounced_commit(value: State<String>, commit: Rc<dyn Fn(String)>) {
    let mut generation = use_state(|| 0_u64);
    use_side_effect(move || {
        let text = value.read().clone();
        let current = generation.peek().wrapping_add(1);
        generation.set(current);
        let commit = commit.clone();
        spawn(async move {
            tokio::time::sleep(COMMIT_DELAY).await;
            if *generation.peek() == current {
                commit(text);
            }
        });
    });
}

/// The five preference cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Auto,
    SameAsCapture,
    Integrated,
    Discrete,
    Custom,
}

impl Choice {
    const ALL: [Self; 5] = [
        Self::Auto,
        Self::SameAsCapture,
        Self::Integrated,
        Self::Discrete,
        Self::Custom,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::SameAsCapture => "same-as-capture",
            Self::Integrated => "integrated",
            Self::Discrete => "discrete",
            Self::Custom => "custom",
        }
    }

    const fn description(self) -> &'static str {
        match self {
            Self::Auto => "screen GPU, else discrete",
            Self::SameAsCapture => "match capture surface",
            Self::Integrated => "prefer iGPU",
            Self::Discrete => "prefer dGPU",
            Self::Custom => "by PCI / node / LUID",
        }
    }

    const fn of(preference: &GpuPreference) -> Self {
        match preference {
            GpuPreference::Auto => Self::Auto,
            GpuPreference::SameAsCapture => Self::SameAsCapture,
            GpuPreference::Integrated => Self::Integrated,
            GpuPreference::Discrete => Self::Discrete,
            GpuPreference::Device(_) => Self::Custom,
        }
    }

    /// The preference a card stands for; `None` for `custom`, which needs
    /// a GPU id first.
    const fn preference(self) -> Option<GpuPreference> {
        match self {
            Self::Auto => Some(GpuPreference::Auto),
            Self::SameAsCapture => Some(GpuPreference::SameAsCapture),
            Self::Integrated => Some(GpuPreference::Integrated),
            Self::Discrete => Some(GpuPreference::Discrete),
            Self::Custom => None,
        }
    }
}

/// The persisted preference; text that no longer parses counts as `auto`
/// (start-up ignores it the same way).
fn persisted_preference(state: &AppState) -> GpuPreference {
    state
        .settings
        .as_ref()
        .and_then(|s| s.gpu.preference.as_deref())
        .and_then(|raw| raw.parse().ok())
        .unwrap_or_default()
}

/// Save `preference` and hand it to the manager for the next casts.
fn commit(mut radio: freya::radio::Radio<AppState, AppChannel>, preference: GpuPreference) {
    if persisted_preference(&radio.read()) == preference
        && radio
            .read()
            .settings
            .as_ref()
            .is_some_and(|s| s.gpu.preference.is_some())
    {
        return;
    }
    radio
        .write()
        .settings
        .get_or_insert_default()
        .gpu
        .preference = Some(preference.to_string());
    let services = Services::get();
    services.persist_settings();
    let manager = services.manager;
    tokio::spawn(async move { manager.write().await.set_gpu(preference) });
}

/// One row of the detected-GPU table.
#[derive(Clone, Debug, PartialEq)]
struct GpuRow {
    node: String,
    pci: String,
    name: String,
    kind: String,
    encode: String,
    decode: String,
    /// The GPU itself; `None` for the software row.
    gpu: Option<Gpu>,
}

fn backend_names(backends: &[BackendId]) -> String {
    if backends.is_empty() {
        "-".to_owned()
    } else {
        backends
            .iter()
            .map(|backend| backend.name())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn gpu_name(gpu: &Gpu) -> String {
    gpu.name.clone().unwrap_or_else(|| {
        format!(
            "{} {:04x}:{:04x} · {}",
            gpu.vendor,
            gpu.vendor.0,
            gpu.device_id,
            gpu.driver.as_deref().unwrap_or("no driver")
        )
    })
}

/// Compiled backends that need no GPU, in registry order.
fn software_backends() -> (Vec<BackendId>, Vec<BackendId>) {
    use ferricast::decoder::{Av1Decoder, H264Decoder, H265Decoder, Vp8Decoder, Vp9Decoder};
    use ferricast::encoder::h264::H264Encoder;
    use ferricast::encoder::h265::H265Encoder;

    fn collect<I: Iterator<Item = (BackendId, bool)>>(candidates: I) -> Vec<BackendId> {
        candidates
            .filter(|(_, on_gpu)| !on_gpu)
            .fold(Vec::new(), |mut out, (backend, _)| {
                if !out.contains(&backend) {
                    out.push(backend);
                }
                out
            })
    }
    let encoders = [H264Encoder::registry(), H265Encoder::registry()];
    let decoders = [
        H264Decoder::registry(),
        H265Decoder::registry(),
        Vp8Decoder::registry(),
        Vp9Decoder::registry(),
        Av1Decoder::registry(),
    ];
    (
        collect(encoders.iter().flat_map(|registry| {
            registry
                .candidates()
                .iter()
                .map(|c| (c.backend(), c.gpu_affinity().is_some()))
        })),
        collect(decoders.iter().flat_map(|registry| {
            registry
                .candidates()
                .iter()
                .map(|c| (c.backend(), c.gpu_affinity().is_some()))
        })),
    )
}

/// The table `--list-gpus` prints, plus the software-only row.
fn scan_rows() -> Vec<GpuRow> {
    let (soft_encode, soft_decode) = software_backends();
    StreamManager::gpus()
        .into_iter()
        .map(|report| GpuRow {
            node: report.gpu.render_node.clone(),
            pci: report
                .gpu
                .pci
                .map_or_else(|| "-".to_owned(), |pci| pci.to_string()),
            name: gpu_name(&report.gpu),
            kind: report.gpu.kind.to_string(),
            encode: backend_names(&report.encoders),
            decode: backend_names(&report.decoders),
            gpu: Some(report.gpu),
        })
        .chain(std::iter::once(GpuRow {
            node: "-".to_owned(),
            pci: "-".to_owned(),
            name: "software only".to_owned(),
            kind: "-".to_owned(),
            encode: backend_names(&soft_encode),
            decode: backend_names(&soft_decode),
            gpu: None,
        }))
        .collect()
}

/// The row the hardware backends open on first under `preference`, as
/// `GpuPlacement` ranks GPUs before the capture's GPU is known.
fn active_row(rows: &[GpuRow], preference: &GpuPreference) -> Option<usize> {
    let gpus = || {
        rows.iter()
            .enumerate()
            .filter_map(|(i, row)| row.gpu.as_ref().map(|gpu| (i, gpu)))
    };
    let first_of = |kinds: [GpuKind; 3]| {
        kinds
            .iter()
            .find_map(|kind| gpus().find(|(_, gpu)| gpu.kind == *kind).map(|(i, _)| i))
    };
    let discrete_first = [GpuKind::Discrete, GpuKind::Unknown, GpuKind::Integrated];
    match preference {
        GpuPreference::Device(id) => gpus().find(|(_, gpu)| gpu.matches(id)).map(|(i, _)| i),
        GpuPreference::Integrated => {
            first_of([GpuKind::Integrated, GpuKind::Unknown, GpuKind::Discrete])
        }
        GpuPreference::Auto | GpuPreference::SameAsCapture | GpuPreference::Discrete => {
            first_of(discrete_first)
        }
    }
    // Without any GPU the software row is what runs.
    .or_else(|| (gpus().next().is_none()).then(|| rows.len().saturating_sub(1)))
}

/// What the custom field holds.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CustomInput {
    Empty,
    Valid(GpuPreference),
    Invalid(String),
}

impl CustomInput {
    fn parse(text: &str) -> Self {
        if text.trim().is_empty() {
            return Self::Empty;
        }
        match text.parse::<GpuPreference>() {
            Ok(preference) => Self::Valid(preference),
            Err(error) => Self::Invalid(error.to_string()),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct GpuTab;

impl Component for GpuTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let preference = persisted_preference(&radio.read());
        let mut custom_open = use_state(|| false);
        let custom_text = use_state(|| match persisted_preference(&radio.read()) {
            GpuPreference::Device(id) => id.to_string(),
            _ => String::new(),
        });
        let mut rows = use_state(|| None::<Result<Vec<GpuRow>, String>>);
        let mut table_width = use_state(|| f32::INFINITY);
        use_hook(move || {
            spawn(async move {
                let scanned = tokio::task::spawn_blocking(scan_rows)
                    .await
                    .map_err(|e| format!("GPU scan failed: {e}"));
                rows.set(Some(scanned));
            });
        });
        use_debounced_commit(
            custom_text,
            Rc::new(move |text: String| {
                if let CustomInput::Valid(preference) = CustomInput::parse(&text) {
                    commit(radio, preference);
                }
            }),
        );

        let selected = if *custom_open.read() {
            Choice::Custom
        } else {
            Choice::of(&preference)
        };
        let custom = CustomInput::parse(&custom_text.read());
        let shown_preference = match (&selected, &custom) {
            (Choice::Custom, CustomInput::Valid(typed)) => typed.clone(),
            _ => preference.clone(),
        };
        // `FERRICAST_GPU` replaces `auto` the way the codecs resolve it.
        let env_value = std::env::var(GPU_ENV_VAR)
            .ok()
            .filter(|value| !value.trim().is_empty());
        let effective = shown_preference.resolve_env().unwrap_or(shown_preference);

        rect()
            .width(Size::fill())
            .child(caption("PREFERENCE", &p))
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(8., 0., 0., 0.))
                    .horizontal()
                    .content(Content::wrap_spacing(12.))
                    .spacing(12.)
                    .children(Choice::ALL.into_iter().map(|choice| {
                        PreferenceCard {
                            choice,
                            selected: choice == selected,
                            on_pick: EventHandler::new(move |()| match choice.preference() {
                                Some(preference) => {
                                    custom_open.set(false);
                                    commit(radio, preference);
                                }
                                None => custom_open.set(true),
                            }),
                        }
                        .into_element()
                    })),
            )
            .maybe_child(
                (selected == Choice::Custom)
                    .then(|| custom_field(&p, custom_text, &custom, rows.read().as_ref(), radio)),
            )
            .child(
                rect()
                    .margin(Gaps::new(16., 0., 0., 0.))
                    .child(caption("DETECTED GPUs · --list-gpus", &p)),
            )
            .child(
                gpu_table(&p, rows.read().as_ref(), &effective, *table_width.read()).on_sized(
                    move |e: Event<SizedEventData>| {
                        table_width.set_if_modified(e.area.width());
                    },
                ),
            )
            .child(override_notes(&p, env_value))
    }
}

/// How to override the choice once, and when it applies.
fn override_notes(p: &Palette, env_value: Option<String>) -> Rect {
    rect()
        .margin(Gaps::new(18., 0., 0., 0.))
        .width(Size::fill())
        .spacing(4.)
        .child(paragraph_text(
            "Override once with FERRICAST_GPU or --gpu — the picker here persists it.",
            size::CAPTION,
            p.fg_subtle,
        ))
        .child(paragraph_text(
            match env_value {
                Some(value) => {
                    format!("{GPU_ENV_VAR}={value} is set in this session: it replaces auto.")
                }
                None => {
                    "Applies to casts started from now on; running casts keep their GPU.".to_owned()
                }
            },
            size::CAPTION,
            p.fg_subtle,
        ))
}

/// The custom id field and its validation line.
fn custom_field(
    p: &Palette,
    value: State<String>,
    parsed: &CustomInput,
    rows: Option<&Result<Vec<GpuRow>, String>>,
    radio: freya::radio::Radio<AppState, AppChannel>,
) -> Rect {
    let found = |id: &GpuId| {
        rows.and_then(|r| r.as_ref().ok()).is_none_or(|rows| {
            rows.iter()
                .filter_map(|row| row.gpu.as_ref())
                .any(|gpu| gpu.matches(id))
        })
    };
    let status = match parsed {
        CustomInput::Invalid(reason) => Some((reason.clone(), p.signal_error)),
        CustomInput::Valid(GpuPreference::Device(id)) if !found(id) => Some((
            format!(
                "No GPU here matches {id}: hardware codecs will not open, software takes over."
            ),
            p.signal_warn,
        )),
        CustomInput::Empty | CustomInput::Valid(_) => None,
    };
    rect()
        .width(Size::fill())
        .margin(Gaps::new(12., 0., 0., 0.))
        .spacing(6.)
        .child(
            TextField::new(
                value,
                "/dev/dri/renderD129  ·  0000:01:00.0  ·  luid:000000000000d2f1",
            )
            .monospace()
            .size(Size::fill(), 40.)
            .on_submit(move |text: String| {
                if let CustomInput::Valid(preference) = CustomInput::parse(&text) {
                    commit(radio, preference);
                }
            }),
        )
        .maybe_child(status.map(|(message, color)| text(message, size::CAPTION, color)))
}

/// The table's columns as `--list-gpus` orders them: heading, the width
/// they share the table by, and the narrowest each reads at.
const COLUMNS: [(&str, f32, f32); 6] = [
    ("NODE", 208., 150.),
    ("PCI", 160., 110.),
    ("GPU", 230., 170.),
    ("KIND", 110., 80.),
    ("ENCODE", 160., 120.),
    ("DECODE", 128., 110.),
];
/// Which columns stay when the table narrows: the name, the node, then
/// what each does.
const BY_PRIORITY: [usize; 6] = [2, 0, 3, 4, 5, 1];

/// The columns a `width` px table shows.
fn shown_columns(width: f32) -> Vec<usize> {
    fitting_columns(&COLUMNS.map(|(_, _, min)| min), &BY_PRIORITY, width)
}

fn gpu_table(
    p: &Palette,
    rows: Option<&Result<Vec<GpuRow>, String>>,
    effective: &GpuPreference,
    width: f32,
) -> Rect {
    let shown = shown_columns(width);
    let header = rect()
        .width(Size::fill())
        .horizontal()
        .content(Content::Flex)
        .children(shown.iter().map(|&i| {
            let (title, weight, _) = COLUMNS[i];
            rect()
                .width(Size::flex(weight))
                .child(text(title, size::CAPTION, p.fg_muted))
                .into_element()
        }));
    let body =
        match rows {
            None => rect()
                .width(Size::fill())
                .height(Size::px(36.))
                .main_align(Alignment::Center)
                .child(text("Scanning GPUs…", size::LABEL, p.fg_muted)),
            Some(Err(message)) => rect()
                .width(Size::fill())
                .height(Size::px(36.))
                .main_align(Alignment::Center)
                .child(text(message.clone(), size::LABEL, p.signal_error)),
            Some(Ok(rows)) => {
                let active = active_row(rows, effective);
                let no_gpu = rows.iter().find_map(|row| row.gpu.as_ref()).is_none();
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .maybe_child(no_gpu.then(|| {
                        text(
                            "No GPU found (DRM render nodes on Linux, DXGI adapters on Windows).",
                            size::LABEL,
                            p.fg_muted,
                        )
                    }))
                    .children(rows.iter().enumerate().map(|(i, row)| {
                        table_row(p, row, i, active == Some(i), &shown).into_element()
                    }))
            }
        };
    rect()
        .width(Size::fill())
        .margin(Gaps::new(8., 0., 0., 0.))
        .child(header)
        .child(rect().margin(Gaps::new(4., 0., 6., 0.)).child(divider(p)))
        .child(body)
}

fn table_row(p: &Palette, row: &GpuRow, index: usize, active: bool, shown: &[usize]) -> Rect {
    let cells = [
        (row.node.clone(), p.fg_muted, false),
        (row.pci.clone(), p.fg_muted, false),
        (row.name.clone(), p.fg_default, false),
        (row.kind.clone(), p.fg_muted, false),
        (row.encode.clone(), p.fg_muted, true),
        (row.decode.clone(), p.fg_muted, true),
    ];
    rect()
        .width(Size::fill())
        .height(Size::px(36.))
        .corner_radius(radius::THUMB)
        .background(Color::from(if index.is_multiple_of(2) {
            p.bg_canvas
        } else {
            p.bg_surface
        }))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .maybe_child(active.then(|| {
            rect()
                .position(Position::new_absolute().left(-8.).top(4.))
                .width(Size::px(4.))
                .height(Size::px(28.))
                .corner_radius(2.)
                .background(Color::from(p.accent))
        }))
        .children(
            cells
                .into_iter()
                .zip(COLUMNS)
                .enumerate()
                .filter(|(i, _)| shown.contains(i))
                .map(|(_, ((value, color, monospace), (_, weight, _)))| {
                    rect()
                        .width(Size::flex(weight))
                        .padding(Gaps::new(0., 8., 0., 0.))
                        .child(if monospace {
                            mono(value, size::LABEL, color)
                        } else {
                            text(value, size::LABEL, color)
                        })
                        .into_element()
                }),
        )
}

/// One 160×72 preference card; the chosen one has a 2 px accent stroke.
#[derive(Clone, PartialEq)]
struct PreferenceCard {
    choice: Choice,
    selected: bool,
    on_pick: EventHandler<()>,
}

impl Component for PreferenceCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let border = if interaction.keyboard_focused() {
            stroke(p.focus_ring, 2.)
        } else if self.selected {
            stroke(p.accent, 2.)
        } else {
            stroke(p.border, p.card_stroke)
        };
        let el = rect()
            .width(Size::px(160.))
            .height(Size::px(72.))
            .corner_radius(radius::ROW)
            .background(Color::from(if interaction.hovered() && !self.selected {
                p.bg_canvas
            } else {
                p.bg_surface
            }))
            .border(border)
            .padding(Gaps::new(12., 14., 0., 14.))
            .spacing(4.)
            .child(text(self.choice.label(), size::BODY, p.fg_default))
            .child(text(self.choice.description(), size::CAPTION, p.fg_muted));
        interaction.attach(
            el,
            true,
            AccessibilityRole::RadioButton,
            Some(self.on_pick.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: GpuKind, node: &str) -> GpuRow {
        GpuRow {
            node: node.to_owned(),
            pci: "-".to_owned(),
            name: node.to_owned(),
            kind: kind.to_string(),
            encode: "-".to_owned(),
            decode: "-".to_owned(),
            gpu: Some(Gpu {
                render_node: node.to_owned(),
                render_dev: None,
                luid: None,
                name: None,
                primary_dev: None,
                pci: None,
                vendor: ferricast::GpuVendor::INTEL,
                device_id: 0,
                driver: None,
                boot_vga: false,
                kind,
            }),
        }
    }

    fn software() -> GpuRow {
        GpuRow {
            gpu: None,
            ..row(GpuKind::Unknown, "-")
        }
    }

    #[test]
    fn every_card_round_trips_through_the_cli_grammar() {
        for choice in Choice::ALL {
            if let Some(preference) = choice.preference() {
                let parsed: GpuPreference = preference.to_string().parse().unwrap();
                assert_eq!(Choice::of(&parsed), choice);
            }
        }
        let custom: GpuPreference = "/dev/dri/renderD129".parse().unwrap();
        assert_eq!(Choice::of(&custom), Choice::Custom);
    }

    #[test]
    fn custom_input_validates_with_the_cli_parser() {
        assert_eq!(CustomInput::parse("  "), CustomInput::Empty);
        assert!(matches!(
            CustomInput::parse("0000:01:00.0"),
            CustomInput::Valid(GpuPreference::Device(GpuId::Pci(_)))
        ));
        assert!(matches!(
            CustomInput::parse("banana"),
            CustomInput::Invalid(_)
        ));
    }

    #[test]
    fn active_row_follows_the_preference_ranking() {
        let rows = vec![
            row(GpuKind::Integrated, "/dev/dri/renderD128"),
            row(GpuKind::Discrete, "/dev/dri/renderD129"),
            software(),
        ];
        assert_eq!(active_row(&rows, &GpuPreference::Auto), Some(1));
        assert_eq!(active_row(&rows, &GpuPreference::Integrated), Some(0));
        let pinned = GpuPreference::Device(GpuId::Node("/dev/dri/renderD128".to_owned()));
        assert_eq!(active_row(&rows, &pinned), Some(0));
        let missing = GpuPreference::Device(GpuId::Node("/dev/dri/renderD200".to_owned()));
        assert_eq!(active_row(&rows, &missing), None);
        assert_eq!(active_row(&[software()], &GpuPreference::Auto), Some(0));
    }
}
