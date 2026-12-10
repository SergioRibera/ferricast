//! The cards the receiver screens raise: incoming confirm (J), the PIN a
//! sender asks for (I), peer silent, receiver offline.

use std::time::Duration;

use ferricast::IncomingDecision;
use freya::prelude::*;
use uuid::Uuid;

use super::tv::{self, Tv, label};
use crate::services::Services;
use crate::state::{AppChannel, IncomingRequest, PinRequest};
use crate::theme::{Palette, radius, size};
use crate::ui::{Button, mono, stroke, text, use_palette};

/// The peer-silent card's size, centred on the screen.
const SILENT: (f32, f32) = (400., 140.);
/// The offline card's size.
pub const OFFLINE: (f32, f32) = (328., 120.);
/// Card padding at the sides.
const PAD: f32 = 24.;
/// How long a PIN stays up when the sender never connects.
pub const PIN_FOR: Duration = Duration::from_secs(30);
/// Countdown tick of the confirm card.
const TICK: Duration = Duration::from_millis(50);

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

/// A 10-foot card: dark surface, radius 20, 40 px padding, design size
/// `width × height` on the 720 frame.
fn tv_card(tv: Tv, width: f32, height: f32) -> Rect {
    rect()
        .width(Size::px(tv.px(width)))
        .height(Size::px(tv.px(height)))
        .corner_radius(tv.px(20.))
        .background(Color::from(tv::CARD))
        .padding(tv.px(40.))
        .a11y_role(AccessibilityRole::Dialog)
}

/// How the confirm card names what the sender casts.
fn casting(protocol: &str) -> String {
    let name = match protocol {
        "airplay" => "AirPlay",
        "chromecast" => "Chromecast",
        "miracast" => "Miracast",
        _ => "Cast",
    };
    format!("{name} · screen and sound")
}

/// Which confirm button the remote's Enter presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Accept,
    Reject,
}

impl Choice {
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Accept => Self::Reject,
            Self::Reject => Self::Accept,
        }
    }

    const fn decision(self) -> IncomingDecision {
        match self {
            Self::Accept => IncomingDecision::Accept,
            Self::Reject => IncomingDecision::Reject,
        }
    }
}

/// Answer the sender of session `id`.
pub fn answer(id: Uuid, choice: Choice) {
    Services::get().answer_incoming(id, choice.decision());
}

/// J: "<sender> wants to cast", Accept (focused, with the countdown as
/// its bottom bar) and Reject. Silence rejects when the countdown ends.
#[derive(Clone, PartialEq)]
pub struct IncomingCard {
    pub tv: Tv,
    pub request: IncomingRequest,
    /// The button Enter presses; the arrows move it.
    pub focus: Choice,
    pub reduced_motion: bool,
}

impl Component for IncomingCard {
    fn render(&self) -> impl IntoElement {
        let tv = self.tv;
        let id = self.request.receiver_id;
        let total = self.request.confirm_within.max(TICK);
        let mut elapsed = use_state(|| Duration::ZERO);
        use_hook(move || {
            spawn(async move {
                loop {
                    tokio::time::sleep(TICK).await;
                    let next = *elapsed.read() + TICK;
                    elapsed.set(next.min(total));
                    if next >= total {
                        answer(id, Choice::Reject);
                        break;
                    }
                }
            });
        });
        let mut remaining = 1. - elapsed.read().as_secs_f32() / total.as_secs_f32();
        if self.reduced_motion {
            // Three steps instead of a sliding bar.
            remaining = (remaining * 2.).ceil() / 2.;
        }
        let seconds = self.request.confirm_within.as_secs();
        let button = |choice: Choice, caption: &'static str| {
            let focused = self.focus == choice;
            let (fill, fg) = if focused {
                (tv::ACCENT, tv::WHITE)
            } else {
                (tv::SECONDARY, tv::TEXT)
            };
            rect()
                .width(Size::px(tv.px(210.)))
                .height(Size::px(tv.px(64.)))
                .corner_radius(tv.px(12.))
                .overflow(Overflow::Clip)
                .background(Color::from(fill))
                .a11y_role(AccessibilityRole::Button)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| answer(id, choice))
                .center()
                .child(label(tv, caption, 20., fg))
                .maybe(choice == Choice::Accept, |el| {
                    el.child(
                        rect()
                            .position(Position::new_absolute().left(0.).bottom(0.))
                            .width(Size::px(tv.px(210.) * remaining))
                            .height(Size::px(tv.px(4.)))
                            .background(Color::from(tv::TIMER)),
                    )
                })
        };
        tv_card(tv, 520., 300.)
            .child(label(
                tv,
                format!("{} wants to cast", self.request.sender),
                22.,
                tv::TEXT,
            ))
            .child(
                rect()
                    .margin(Gaps::new(tv.px(13.), 0., 0., 0.))
                    .child(label(tv, casting(self.request.protocol), 18., tv::MUTED)),
            )
            .child(
                rect()
                    .margin(Gaps::new(tv.px(58.), 0., 0., 0.))
                    .horizontal()
                    .spacing(tv.px(20.))
                    .child(button(Choice::Accept, "Accept"))
                    .child(button(Choice::Reject, "Reject")),
            )
            .child(
                rect()
                    .margin(Gaps::new(tv.px(22.), 0., 0., 0.))
                    .child(label(
                        tv,
                        format!("Rejected on its own in {seconds} s."),
                        15.,
                        tv::MUTED,
                    )),
            )
    }
}

/// I: the code a sender asks its user to type, as large as the card
/// allows. It goes when the sender connects, or after [`PIN_FOR`].
#[derive(Clone, PartialEq)]
pub struct PinCard {
    pub tv: Tv,
    pub request: PinRequest,
}

impl Component for PinCard {
    fn render(&self) -> impl IntoElement {
        let tv = self.tv;
        let request = self.request.clone();
        use_hook(move || {
            spawn(async move {
                tokio::time::sleep(PIN_FOR).await;
                let mut station = Services::get().station;
                let stale = station.peek().receiver.pin.as_ref() == Some(&request);
                if stale {
                    station.write_channel(AppChannel::Receiver).receiver.pin = None;
                }
            });
        });
        let who = self
            .request
            .sender
            .clone()
            .unwrap_or_else(|| "A device".to_owned());
        tv_card(tv, 520., 340.)
            .child(label(tv, format!("{who} wants to cast"), 22., tv::TEXT))
            .child(
                rect()
                    .margin(Gaps::new(tv.px(13.), 0., 0., 0.))
                    .child(label(tv, "Type this code on it", 18., tv::MUTED)),
            )
            .child(rect().margin(Gaps::new(tv.px(24.), 0., 0., 0.)).child(mono(
                self.request.pin.clone(),
                tv.text(96.),
                tv::CODE,
            )))
            .child(
                rect()
                    .margin(Gaps::new(tv.px(24.), 0., 0., 0.))
                    .child(label(
                        tv,
                        format!("Goes away when it connects, or in {} s.", PIN_FOR.as_secs()),
                        15.,
                        tv::MUTED,
                    )),
            )
    }
}

/// "Peer silent · 0:04" over the waiting screen while a sender is quiet.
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
                text(
                    format!("Peer silent · {}", self.silent_for),
                    size::H2,
                    p.fg_default,
                ),
            ))
            .child(at(
                PAD,
                48.,
                text(
                    format!("Holding the session {} s before dropping.", self.hold_secs),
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
            text(
                format!("{host} receiver · offline"),
                size::BODY_LG,
                p.fg_default,
            )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_names_the_protocol() {
        assert_eq!(casting("airplay"), "AirPlay · screen and sound");
        assert_eq!(Choice::Accept.other(), Choice::Reject);
    }
}
