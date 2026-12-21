//! Settings · Permissions: what ferricast needs from this OS, where each
//! need stands right now, and the card that fixes it.

use std::time::Duration;

use freya::prelude::*;
use freya::radio::use_radio;

use crate::device_name;
use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::theme::{radius, size};
use crate::ui::{Button, ButtonKind, dot, stroke, text, use_interaction, use_palette};

pub mod matrix;
mod probe;

use matrix::{Grant, MatrixCard, Platform};
use probe::{Kind, Known, Report, SystemFacts};

/// How long after a card's action the states are read again: long
/// enough for a settings page or console to open and be used.
const RECHECK_AFTER: Duration = Duration::from_secs(5);

type Reports = Option<Result<Vec<Report>, String>>;

/// Read every permission again and publish the rows.
fn refresh(mut reports: State<Reports>, known: Known) {
    spawn(async move {
        let manager = Services::get().manager;
        let receivers = manager.read().await.registered_receivers();
        let backends = ferricast::capture::status::backend_statuses().await;
        let audio = ferricast::capture::status::audio_availability().await;
        let access = probe::screen_access().await;
        let wifi_direct = probe::wifi_direct().await;
        let facts = tokio::task::spawn_blocking(SystemFacts::gather).await;
        let known = Known { receivers, ..known };
        reports.set(Some(
            facts
                .map(|facts| {
                    probe::reports(
                        &backends,
                        audio.as_ref(),
                        access,
                        &facts,
                        &known,
                        wifi_direct.as_ref(),
                    )
                })
                .map_err(|e| format!("Could not read the permissions: {e}")),
        ));
    });
}

#[derive(Clone, Copy, PartialEq)]
pub struct PermissionsTab;

impl Component for PermissionsTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let devices = use_radio::<AppState, AppChannel>(AppChannel::Devices);
        let network = use_radio::<AppState, AppChannel>(AppChannel::Network);
        let settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let reports = use_state(|| None::<Result<Vec<Report>, String>>);
        let mut expanded = use_state(|| None::<Kind>);

        let known = move || Known {
            devices_seen: devices.read().devices.len(),
            interfaces: network.read().network.interfaces.clone(),
            receivers: Vec::new(),
            name: device_name::advertised().unwrap_or_else(|| {
                let custom = settings
                    .read()
                    .settings
                    .as_ref()
                    .map(|s| s.receiver.display_name.clone())
                    .unwrap_or_default();
                device_name::effective(&custom)
            }),
        };
        use_hook(move || refresh(reports, known()));
        let recheck = move |()| {
            let known = known();
            spawn(async move {
                tokio::time::sleep(RECHECK_AFTER).await;
                refresh(reports, known);
            });
        };

        let rows = reports.read().clone();
        let body = match rows {
            Some(Err(message)) => {
                rect()
                    .width(Size::fill())
                    .child(text(message, size::LABEL, p.signal_error))
            }
            rows => {
                let rows = rows.and_then(Result::ok);
                rect().width(Size::fill()).spacing(12.).children(
                    Kind::ALL
                        .into_iter()
                        .filter(|kind| kind.applies(Platform::current()))
                        .map(|kind| {
                            let report = rows
                                .as_ref()
                                .and_then(|rows| rows.iter().find(|r| r.kind == kind).cloned());
                            let open = *expanded.read() == Some(kind);
                            rect()
                                .key(format!("{kind:?}"))
                                .width(Size::fill())
                                .child(PermissionRow {
                                    kind,
                                    report: report.clone(),
                                    open,
                                    on_toggle: EventHandler::new(move |()| {
                                        let next = (*expanded.read() != Some(kind)).then_some(kind);
                                        expanded.set(next);
                                    }),
                                })
                                .maybe_child(report.filter(|_| open).map(|report| {
                                    rect()
                                        .margin(Gaps::new(12., 0., 0., 40.))
                                        .child(MatrixCard::new(report.card).on_act(recheck))
                                }))
                                .into_element()
                        }),
                )
            }
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0., 0., 24., 0.))
                    .on_global_key_down(move |e: Event<KeyboardEventData>| {
                        if e.key == Key::Named(NamedKey::Escape) && expanded.read().is_some() {
                            expanded.set(None);
                        }
                    })
                    .child(text(
                        "Per-OS access ferricast needs to work.",
                        size::BODY,
                        p.fg_muted,
                    ))
                    .child(rect().margin(Gaps::new(20., 0., 0., 0.)).child(body)),
            )
    }
}

/// One 72 px permission row.
#[derive(Clone, PartialEq)]
struct PermissionRow {
    kind: Kind,
    report: Option<Report>,
    open: bool,
    on_toggle: EventHandler<()>,
}

impl Component for PermissionRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let grant = self.report.as_ref().map(|r| r.card.grant);
        let sub = self
            .report
            .as_ref()
            .map_or_else(|| "Checking…".to_owned(), |r| r.sub.clone());
        let summary = rect()
            .width(Size::flex(1.))
            .height(Size::fill())
            .horizontal()
            .cross_align(Alignment::Center)
            .padding(Gaps::new(0., 16., 0., 20.))
            .child(dot(grant.map_or(p.border, |g| g.color(&p)), 8.))
            .child(
                rect()
                    .margin(Gaps::new(0., 0., 0., 12.))
                    .spacing(3.)
                    .child(text(self.kind.title(), size::BODY_LG, p.fg_default))
                    .child(text(sub, size::LABEL, p.fg_muted)),
            );
        let summary = interaction.attach(
            summary,
            self.report.is_some(),
            AccessibilityRole::Button,
            Some(self.on_toggle.clone()),
        );
        let right = match (grant, &self.report) {
            (Some(Grant::Granted), _) => Some(
                rect()
                    .width(Size::px(150.))
                    .padding(Gaps::new(0., 0., 0., 90.))
                    .child(text("Granted", size::LABEL, p.signal_ready))
                    .into_element(),
            ),
            (Some(_), Some(report)) => {
                let on_toggle = self.on_toggle.clone();
                Some(
                    Button::new(report.button)
                        .kind(ButtonKind::Quiet)
                        .size(Size::px(150.), 32.)
                        .on_press(move |()| on_toggle.call(()))
                        .into_element(),
                )
            }
            _ => None,
        };
        rect()
            .width(Size::fill())
            .height(Size::px(72.))
            .corner_radius(radius::ROW)
            .background(Color::from(if interaction.hovered() {
                p.bg_canvas
            } else {
                p.bg_surface
            }))
            .border(if interaction.keyboard_focused() {
                stroke(p.focus_ring, 2.)
            } else if self.open {
                stroke(p.border_strong, p.card_stroke)
            } else {
                stroke(p.border, p.card_stroke)
            })
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .padding(Gaps::new(0., 20., 0., 0.))
            .child(summary)
            .maybe_child(right)
    }
}
