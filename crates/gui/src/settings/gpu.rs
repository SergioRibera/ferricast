//! GPU tab — preference chips (matching the CLI `--gpu` grammar) + a
//! custom override field + the detected-GPU table `--list-gpus` prints.

use std::sync::Arc;

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb, save_in_background};
use crate::config::Gpu;
use crate::theme::Palette;

/// The preset values the CLI `--gpu` accepts verbatim.
const PRESETS: &[&str] = &["auto", "same-as-capture", "integrated", "discrete"];

#[derive(Clone, PartialEq)]
pub(crate) struct Tab {
    pub state: State<WindowState>,
    pub palette: Palette,
    pub loaded: Loaded,
}

impl Component for Tab {
    fn render(&self) -> impl IntoElement {
        render(&self.palette, self.state, &self.loaded)
    }
}

pub(crate) fn render(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    rect()
        .vertical()
        .spacing(24.)
        .child(preference_group(p, state, loaded))
        .child(detected_group(p))
}

fn preference_group(p: &Palette, state: State<WindowState>, loaded: &Loaded) -> Rect {
    let current = loaded.settings.gpu.preference.clone().unwrap_or_default();
    let custom_initial = if PRESETS.contains(&current.as_str()) || current.is_empty() {
        String::new()
    } else {
        current.clone()
    };
    let custom_field = use_state::<String>(move || custom_initial.clone());

    let selected = selected_preset(&current);

    let mut chips: Vec<Rect> = PRESETS
        .iter()
        .map(|&preset| chip(p, state, loaded, preset, selected == PresetChoice::Named(preset)))
        .collect();
    chips.push(chip_custom(
        p,
        selected == PresetChoice::Custom,
    ));

    let loaded_for_custom = loaded.clone();
    let on_custom: EventHandler<String> = EventHandler::new(move |value: String| {
        let trimmed = value.trim();
        update(state, &loaded_for_custom, |g| {
            g.preference = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        });
        notify(state, NoticeLevel::Info, "GPU preference saved. The next cast uses it.");
    });

    super::general::card(
        p,
        "Preference",
        "What the encoder / decoder facade picks when a session starts. Matches CLI --gpu and the FERRICAST_GPU env variable.",
        rect()
            .vertical()
            .spacing(16.)
            .child(rect().horizontal().spacing(8.).children(chips))
            .child(
                rect()
                    .vertical()
                    .spacing(6.)
                    .child(
                        label()
                            .text("Custom override")
                            .font_size(12.)
                            .color(palette_rgb(p.fg_muted)),
                    )
                    .child(
                        Input::new(custom_field)
                            .placeholder("/dev/dri/renderD129  ·  0000:01:00.0  ·  luid:000000000000d2f1")
                            .width(Size::fill())
                            .on_submit(on_custom),
                    )
                    .child(
                        label()
                            .text("DRM render node (Linux), PCI address, or Windows adapter LUID. Overrides the chip above.")
                            .font_size(11.)
                            .color(palette_rgb(p.fg_subtle)),
                    ),
            ),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetChoice {
    Named(&'static str),
    Custom,
}

fn selected_preset(current: &str) -> PresetChoice {
    if current.is_empty() {
        PresetChoice::Named("auto")
    } else if let Some(&name) = PRESETS.iter().find(|&&n| n == current) {
        PresetChoice::Named(name)
    } else {
        PresetChoice::Custom
    }
}

fn chip(p: &Palette, state: State<WindowState>, loaded: &Loaded, preset: &'static str, active: bool) -> Rect {
    let border = if active { p.accent } else { p.border };
    let loaded = loaded.clone();
    rect()
        .padding(Gaps::new(8., 14., 8., 14.))
        .corner_radius(6.)
        .background(palette_rgb(p.bg_surface))
        .border(Border::new().fill(palette_rgb(border)).width(2.))
        .on_press(move |_| {
            update(state, &loaded, |g| {
                g.preference = Some(preset.to_owned());
            });
        })
        .child(
            label()
                .text(preset.to_owned())
                .font_size(12.)
                .color(palette_rgb(p.fg_default)),
        )
}

fn chip_custom(p: &Palette, active: bool) -> Rect {
    let border = if active { p.accent } else { p.border };
    rect()
        .padding(Gaps::new(8., 14., 8., 14.))
        .corner_radius(6.)
        .background(palette_rgb(p.bg_surface))
        .border(Border::new().fill(palette_rgb(border)).width(2.))
        .child(
            label()
                .text("custom")
                .font_size(12.)
                .color(palette_rgb(p.fg_default)),
        )
}

// ── Detected GPUs ──────────────────────────────────────────────────

fn detected_group(p: &Palette) -> Rect {
    let reports = Arc::new(ferricast::StreamManager::gpus());
    let body = if reports.is_empty() {
        rect().vertical().spacing(4.).child(
            label()
                .text("No GPU found (DRM render nodes on Linux, DXGI adapters on Windows).")
                .font_size(13.)
                .color(palette_rgb(p.fg_muted)),
        )
    } else {
        rect()
            .vertical()
            .spacing(0.)
            .children(
                std::iter::once(table_header(p))
                    .chain(reports.iter().enumerate().map(|(i, r)| table_row(p, i, r))),
            )
    };

    super::general::card(
        p,
        "Detected GPUs",
        "What ferricast --list-gpus prints. The preference above resolves against this list at cast time.",
        body,
    )
}

fn table_header(p: &Palette) -> Rect {
    let cols = ["NODE", "PCI", "GPU", "KIND", "ENCODE", "DECODE"];
    rect()
        .horizontal()
        .spacing(16.)
        .padding(Gaps::new(8., 0., 8., 0.))
        .children(
            cols.iter()
                .map(|c| col_label(p, (*c).to_owned(), p.fg_muted, true)),
        )
}

fn table_row(p: &Palette, index: usize, report: &ferricast::codec::GpuReport) -> Rect {
    let bg = if index.is_multiple_of(2) {
        p.bg_surface
    } else {
        p.bg_surface_alt
    };
    let gpu = &report.gpu;
    let pci = gpu
        .pci
        .map_or_else(|| "-".to_owned(), |pci| pci.to_string());
    let encoders = backend_names(&report.encoders);
    let decoders = backend_names(&report.decoders);
    let cells = [
        gpu.render_node.clone(),
        pci,
        gpu.label(),
        gpu.kind.to_string(),
        encoders,
        decoders,
    ];
    rect()
        .horizontal()
        .spacing(16.)
        .background(palette_rgb(bg))
        .corner_radius(4.)
        .padding(Gaps::new(8., 0., 8., 0.))
        .children(
            cells
                .iter()
                .enumerate()
                .map(|(i, c)| col_label(p, c.clone(), if i == 2 { p.fg_default } else { p.fg_muted }, i == 2)),
        )
}

fn col_label(p: &Palette, text: String, color: crate::theme::Rgb, strong: bool) -> Rect {
    let _ = p;
    let font_size = if strong { 13. } else { 12. };
    rect().width(Size::px(160.)).child(
        label()
            .text(text)
            .font_size(font_size)
            .color(palette_rgb(color)),
    )
}

fn backend_names(backends: &[ferricast::BackendId]) -> String {
    if backends.is_empty() {
        "-".to_owned()
    } else {
        backends
            .iter()
            .map(|b| b.name().to_owned())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn update(state: State<WindowState>, loaded: &Loaded, mutate: impl FnOnce(&mut Gpu)) {
    let mut settings = loaded.settings.clone();
    mutate(&mut settings.gpu);
    save_in_background(loaded, settings, state);
}
