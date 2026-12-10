//! The reception screen: the gallery or the clock while this host waits
//! for a sender, the PIN card when one asks for a code, the confirm card
//! when one asks to cast, and the offline card while advertising is
//! paused.

use std::time::Duration;

use freya::prelude::*;
use freya::radio::use_radio;

use super::ambient::Ambient;
use super::cards::{Choice, IncomingCard, OFFLINE, PinCard, answer, offline_card};
use super::tv::{self, use_tv};
use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::ui::use_palette;

/// How often the screen checks that an interface still has an address.
const NETWORK_POLL: Duration = Duration::from_secs(3);
/// Offline card's top, as a fraction of the screen height.
const OFFLINE_TOP: f32 = 0.76;

pub struct ReceiverScreen;

impl App for ReceiverScreen {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let (tv, on_sized) = use_tv();
        let reduced = use_radio::<AppState, AppChannel>(AppChannel::Theme)
            .read()
            .reduced_motion;
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let offline = use_offline_interface();
        let mut focus = use_state(|| Choice::Accept);

        let (incoming, pin, host) = {
            let state = radio.read();
            (
                state.receiver.incoming.first().cloned(),
                state.receiver.pin.clone(),
                state.receiver.host.clone(),
            )
        };
        let waiting = incoming.as_ref().map(|r| r.receiver_id);

        let on_key = move |e: Event<KeyboardEventData>| {
            let mut station = Services::get().station;
            match (&e.key, waiting) {
                (Key::Named(NamedKey::Escape), Some(id)) => {
                    focus.set(Choice::Accept);
                    answer(id, Choice::Reject);
                }
                (Key::Named(NamedKey::Enter), Some(id)) => {
                    let choice = *focus.read();
                    focus.set(Choice::Accept);
                    answer(id, choice);
                }
                (Key::Character(c), Some(id)) if c == " " => {
                    let choice = *focus.read();
                    focus.set(Choice::Accept);
                    answer(id, choice);
                }
                (
                    Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Tab),
                    Some(_),
                ) => {
                    let next = focus.read().other();
                    focus.set(next);
                }
                (Key::Named(NamedKey::Escape), None) => super::leave_fullscreen(),
                (Key::Character(c), _)
                    if c.eq_ignore_ascii_case("w")
                        && (e.modifiers.ctrl() || e.modifiers.meta()) =>
                {
                    super::close_screen(&mut station);
                }
                (Key::Character(c), _) if c.eq_ignore_ascii_case("f") => super::toggle_fullscreen(),
                _ => {}
            }
        };

        let overlay = || {
            rect()
                .position(Position::new_global().top(0.).left(0.))
                .layer(Layer::Overlay)
                .width(Size::window_percent(100.))
                .height(Size::window_percent(100.))
        };
        let focus_now = *focus.read();
        rect()
            .expanded()
            .background(Color::from(tv::CANVAS))
            .on_sized(on_sized)
            .on_global_key_down(on_key)
            .child(Ambient { tv })
            .map(offline, |el, interface| {
                el.child(
                    overlay()
                        .vertical()
                        .cross_align(Alignment::Center)
                        .child(rect().height(Size::percent(OFFLINE_TOP * 100.)))
                        .child(offline_card(&p, &host, &interface).height(Size::px(OFFLINE.1))),
                )
            })
            .map(pin.filter(|_| incoming.is_none()), |el, request| {
                el.child(
                    overlay()
                        .background(tv::TRUE_BLACK.alpha(tv::DIM_ALPHA))
                        .center()
                        .child(
                            rect()
                                .key(request.pin.clone())
                                .child(PinCard { tv, request }),
                        ),
                )
            })
            .map(incoming, |el, request| {
                el.child(
                    overlay()
                        .background(tv::TRUE_BLACK.alpha(tv::DIM_ALPHA))
                        .center()
                        .child(rect().key(request.receiver_id).child(IncomingCard {
                            tv,
                            request,
                            focus: focus_now,
                            reduced_motion: reduced,
                        })),
                )
            })
    }
}

/// The interface advertising lost, while no interface has an address.
fn use_offline_interface() -> Option<String> {
    let mut lost = use_state(|| None::<String>);
    use_hook(move || {
        spawn(async move {
            let mut seen = crate::system_sources::listening_interfaces();
            loop {
                tokio::time::sleep(NETWORK_POLL).await;
                let now = crate::system_sources::listening_interfaces();
                if now.is_empty() {
                    let name = seen
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "the network interface".to_owned());
                    lost.set_if_modified(Some(name));
                } else {
                    lost.set_if_modified(None);
                    seen = now;
                }
            }
        });
    });
    lost.read().clone()
}
