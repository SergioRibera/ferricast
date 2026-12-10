//! The overlay cards the receiver screens raise: incoming confirm,
//! peer silent, receiver offline.

use ferricast::IncomingDecision;
use freya::prelude::*;

use crate::services::Services;
use crate::state::{IncomingRequest, protocol_label};
use crate::theme::{Palette, radius, size};
use crate::ui::{Button, CountdownButton, mono, stroke, text, use_palette};

/// The confirm card's size, centred on the screen.
const INCOMING: (f32, f32) = (400., 240.);
/// The peer-silent card's size, centred on the screen.
const SILENT: (f32, f32) = (400., 140.);
/// The offline card's size.
pub const OFFLINE: (f32, f32) = (328., 120.);
/// Card padding at the sides.
const PAD: f32 = 24.;

/// An element pinned at `x, y` inside its card.
fn at(x: f32, y: f32, child: impl IntoElement) -> Rect {
    rect()
        .position(Position::new_absolute().left(x).top(y))
        .child(child)
}

/// A card with nothing but its surface: fill, radius 16, no stroke.
fn surface(p: &Palette, (width, height): (f32, f32)) -> Rect {
    rect()
        .width(Size::px(width))
        .height(Size::px(height))
        .corner_radius(radius::LG)
        .background(Color::from(p.bg_surface))
}

/// "<sender> wants to cast" with Accept (the countdown) and Reject.
#[derive(Clone, PartialEq)]
pub struct IncomingCard {
    pub request: IncomingRequest,
    pub code: String,
    pub reduced_motion: bool,
}

impl IncomingCard {
    fn answer(receiver_id: uuid::Uuid, decision: IncomingDecision) {
        Services::get().answer_incoming(receiver_id, decision);
    }
}

impl Component for IncomingCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let id = self.request.receiver_id;
        let seconds = u32::try_from(self.request.confirm_within.as_secs()).unwrap_or(u32::MAX);
        let inner = INCOMING.0 - 2. * PAD;
        surface(&p, INCOMING)
            .child(at(
                PAD,
                20.,
                text(
                    format!("{} wants to cast", self.request.sender),
                    size::H2,
                    p.fg_default,
                )
                .width(Size::px(inner)),
            ))
            .child(at(
                PAD,
                48.,
                text(protocol_label(self.request.protocol), size::BODY, p.fg_muted)
                    .width(Size::px(inner)),
            ))
            .child(at(PAD, 86., mono(format!("code {}", self.code), size::CODE, p.accent)))
            .child(at(
                PAD,
                160.,
                CountdownButton::new(
                    "Accept",
                    seconds,
                    move |()| Self::answer(id, IncomingDecision::Accept),
                    move |()| Self::answer(id, IncomingDecision::Reject),
                )
                .size(160., 56.)
                .reduced_motion(self.reduced_motion),
            ))
            .child(at(
                200.,
                160.,
                Button::new("Reject")
                    .size(Size::px(160.), 56.)
                    .radius(radius::ROW)
                    .font_size(size::BODY_LG)
                    .on_press(move |()| Self::answer(id, IncomingDecision::Reject)),
            ))
            .child(at(
                PAD,
                220.,
                text(
                    "auto-rejects while you decide — press Esc to skip",
                    size::CAPTION,
                    p.fg_muted,
                ),
            ))
    }
}

/// "Peer silent · 0:04" over the lifted hero while a sender is quiet.
#[derive(Clone, PartialEq)]
pub struct SilentCard {
    pub silent_for: String,
    pub hold_secs: u64,
    pub on_stop: EventHandler<()>,
}

impl Component for SilentCard {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let on_stop = self.on_stop.clone();
        surface(&p, SILENT)
            .child(at(
                PAD,
                20.,
                text(format!("Peer silent · {}", self.silent_for), size::H2, p.fg_default),
            ))
            .child(at(
                PAD,
                48.,
                text(
                    format!(
                        "Holding the session {} s before dropping.",
                        self.hold_secs
                    ),
                    size::LABEL,
                    p.fg_muted,
                ),
            ))
            .child(at(
                PAD,
                86.,
                Button::new("Stop now")
                    .size(Size::px(140.), 40.)
                    .on_press(move |()| on_stop.call(())),
            ))
    }
}

/// "<name> receiver · offline": advertising paused with the interface.
pub fn offline_card(p: &Palette, host: &str, interface: &str) -> Rect {
    let inner = OFFLINE.0 - 32.;
    rect()
        .width(Size::px(OFFLINE.0))
        .height(Size::px(OFFLINE.1))
        .corner_radius(radius::ROW)
        .background(Color::from(p.bg_surface))
        .border(stroke(p.signal_warn, 2.))
        .child(at(
            16.,
            12.,
            text(format!("{host} receiver · offline"), size::BODY_LG, p.fg_default)
                .width(Size::px(inner)),
        ))
        .child(at(
            16.,
            36.,
            text(
                format!("Advertisement paused because {interface} lost DHCP."),
                size::CAPTION,
                p.fg_muted,
            )
            .width(Size::px(inner)),
        ))
        .child(at(
            16.,
            52.,
            text("Will come back automatically.", size::CAPTION, p.fg_muted),
        ))
}
