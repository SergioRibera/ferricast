//! Rename and Add-device dialogs: an overlay card over a dimmed window.

use freya::prelude::*;
use freya::radio::use_radio;
use uuid::Uuid;

use super::actions;
use super::manual::{Entry, default_port};
use super::model::RowModel;
use crate::library::{ManualDevice, ManualProtocol, now_secs};
use crate::state::{AppChannel, AppState, DevicesTab};
use crate::theme::{Palette, radius, size};
use crate::ui::{Button, Select, TextField, paragraph_text, text, use_palette};

/// Opacity of the dim behind a dialog (`alpha.focus`).
const SCRIM_ALPHA: u8 = 153;
const CARD_WIDTH: f32 = 488.;

/// The dimmed full-window layer with `card` centred on it. Escape calls
/// `on_cancel`.
fn overlay(p: &Palette, card: Rect, on_cancel: EventHandler<()>) -> Rect {
    rect()
        .position(Position::new_global().top(0.).left(0.))
        .width(Size::window_percent(100.))
        .height(Size::window_percent(100.))
        .layer(Layer::Overlay)
        .background(p.thumb.alpha(SCRIM_ALPHA))
        .center()
        .on_global_key_down(move |e: Event<KeyboardEventData>| {
            if e.key == Key::Named(NamedKey::Escape) {
                on_cancel.call(());
            }
        })
        .child(card)
}

fn card(p: &Palette) -> Rect {
    rect()
        .width(Size::px(CARD_WIDTH))
        .corner_radius(radius::LG)
        .background(Color::from(p.bg_surface))
        .padding(Gaps::new(20., 24., 24., 24.))
        .a11y_role(AccessibilityRole::Dialog)
}

fn buttons(confirm: Button, cancel: Button) -> Rect {
    rect()
        .horizontal()
        .spacing(12.)
        .margin(Gaps::new(24., 0., 0., 0.))
        .child(confirm)
        .child(cancel)
}

/// `Rename…`: the alias shown instead of the advertised name.
#[derive(Clone, PartialEq)]
pub struct RenameDialog {
    pub row: RowModel,
    pub open: State<Option<RowModel>>,
}

impl Component for RenameDialog {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let initial = self.row.title.clone();
        let value = use_state(move || initial);
        let mut open = self.open;
        let row = self.row.clone();
        let submit_row = row.clone();
        let save = move || {
            actions::rename(&submit_row, &value.read());
            open.set(None);
        };
        let mut save_click = save.clone();
        let mut save_enter = save;
        let cancel = EventHandler::new(move |()| open.set(None));
        let cancel_click = cancel.clone();
        overlay(
            &p,
            card(&p)
                .child(text("Rename device", size::H2, p.fg_default))
                .child(rect().margin(Gaps::new(6., 0., 16., 0.)).child(text(
                    format!("Advertised as “{}”", row.name),
                    size::BODY,
                    p.fg_muted,
                )))
                .child(
                    TextField::new(value, row.name.clone())
                        .auto_focus()
                        .on_submit(move |_| save_enter()),
                )
                .child(
                    rect()
                        .margin(Gaps::new(8., 0., 0., 0.))
                        .child(paragraph_text(
                            "Leave it empty to use the advertised name again.",
                            size::CAPTION,
                            p.fg_subtle,
                        )),
                )
                .child(buttons(
                    Button::new("Save")
                        .primary()
                        .on_press(move |()| save_click()),
                    Button::new("Cancel").on_press(move |()| cancel_click.call(())),
                )),
            cancel,
        )
    }
}

/// `+ Add device` / `Enter one by IP`: host, protocol and optional port.
#[derive(Clone, Copy, PartialEq)]
pub struct AddDeviceDialog {
    pub open: State<bool>,
}

impl Component for AddDeviceDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "one form: fields, validation and the submit path"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let host = use_state(String::new);
        let port = use_state(String::new);
        let mut protocol = use_state(ManualProtocol::default);
        let mut error = use_state(|| None::<String>);
        let mut open = self.open;

        let submit = move || {
            let entry = match Entry::parse(&host.read(), &port.read()) {
                Ok(entry) => entry,
                Err(e) => {
                    error.set(Some(e.to_string()));
                    return;
                }
            };
            let duplicate = library.read().library.manual.iter().any(|m| {
                m.host.eq_ignore_ascii_case(&entry.host)
                    && m.port == entry.port
                    && m.protocol == *protocol.read()
            });
            if duplicate {
                error.set(Some(format!("{} is already in the list.", entry.host)));
                return;
            }
            actions::add_manual(ManualDevice {
                id: Uuid::new_v4(),
                host: entry.host,
                protocol: *protocol.read(),
                port: entry.port,
                added: now_secs(),
            });
            nav.write().devices_tab = DevicesTab::Manual;
            open.set(false);
        };
        let mut submit_click = submit;
        let mut submit_host = submit;
        let mut submit_port = submit;
        let cancel = EventHandler::new(move |()| open.set(false));
        let cancel_click = cancel.clone();

        let port_hint = default_port(*protocol.read())
            .map_or_else(|| "Port (optional)".to_owned(), |d| format!("Port ({d})"));
        let options = ManualProtocol::ALL
            .into_iter()
            .map(|p| (p, p.label().into()))
            .collect();

        overlay(
            &p,
            card(&p)
                .child(text("Add device", size::H2, p.fg_default))
                .child(rect().margin(Gaps::new(6., 0., 16., 0.)).child(text(
                    "Reach a receiver by host name or IP when discovery can't see it.",
                    size::BODY,
                    p.fg_muted,
                )))
                .child(
                    rect()
                        .width(Size::fill())
                        .spacing(6.)
                        .child(field_label(&p, "Host or IP"))
                        .child(
                            TextField::new(host, "work-projector.lan or 10.0.0.44")
                                .auto_focus()
                                .on_submit(move |_| submit_host()),
                        ),
                )
                .child(
                    rect()
                        .horizontal()
                        .spacing(12.)
                        .margin(Gaps::new(12., 0., 0., 0.))
                        .child(
                            rect().spacing(6.).child(field_label(&p, "Protocol")).child(
                                Select::new(options, *protocol.read(), move |value| {
                                    protocol.set(value);
                                })
                                .width(200.),
                            ),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.))
                                .spacing(6.)
                                .child(field_label(&p, "Port"))
                                .child(
                                    TextField::new(port, port_hint)
                                        .size(Size::fill(), 32.)
                                        .monospace()
                                        .on_submit(move |_| submit_port()),
                                ),
                        ),
                )
                .maybe_child(error.read().clone().map(|message| {
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(10., 0., 0., 0.))
                        .child(paragraph_text(message, size::LABEL, p.signal_error))
                }))
                .child(buttons(
                    Button::new("Add")
                        .primary()
                        .on_press(move |()| submit_click()),
                    Button::new("Cancel").on_press(move |()| cancel_click.call(())),
                )),
            cancel,
        )
    }
}

fn field_label(p: &Palette, label: &'static str) -> Label {
    text(label, size::LABEL, p.fg_muted)
}
