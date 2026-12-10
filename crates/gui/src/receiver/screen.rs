//! The fullscreen receiver screen: the idle hero while this host waits
//! for a sender, the confirm card when one asks to cast, and the offline
//! card while advertising is paused.

use std::time::Duration;

use ferricast::IncomingDecision;
use freya::prelude::*;
use freya::radio::use_radio;

use super::cards::{IncomingCard, OFFLINE, offline_card};
use super::hero::{Hero, HeroLayout, use_receiver_palette, use_reduced_motion};
use crate::services::Services;
use crate::state::{AppChannel, AppState};
use crate::ui::use_palette;

/// How often the screen checks that an interface still has an address.
const NETWORK_POLL: Duration = Duration::from_secs(3);
/// Black dim under the confirm card (0.65 opacity).
const DIM_ALPHA: u8 = 166;
/// Offline card's top, as a fraction of the screen height (under the hint).
const OFFLINE_TOP: f32 = 0.76;

pub struct ReceiverScreen;

impl App for ReceiverScreen {
    fn render(&self) -> impl IntoElement {
        let rp = use_receiver_palette();
        let p = use_palette();
        let reduced = use_reduced_motion();
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let offline = use_offline_interface();

        let (incoming, code, host) = {
            let state = radio.read();
            (
                state.receiver.incoming.first().cloned(),
                state.receiver.code.clone(),
                state.receiver.host.clone(),
            )
        };
        let waiting = incoming.as_ref().map(|r| r.receiver_id);

        let on_key = move |e: Event<KeyboardEventData>| {
            let services = Services::get();
            let mut station = services.station;
            match &e.key {
                Key::Named(NamedKey::Escape) => match waiting {
                    Some(id) => services.answer_incoming(id, IncomingDecision::Reject),
                    None => leave(&mut station),
                },
                Key::Character(c)
                    if c.eq_ignore_ascii_case("w") && (e.modifiers.ctrl() || e.modifiers.meta()) =>
                {
                    super::close_screen(&mut station);
                }
                Key::Character(c) if c.eq_ignore_ascii_case("f") => super::toggle_fullscreen(),
                _ => {}
            }
        };

        rect()
            .expanded()
            .background(Color::from(rp.canvas))
            .on_global_key_down(on_key)
            .child(Hero {
                layout: HeroLayout::Idle,
            })
            .map(offline, |el, interface| {
                el.child(
                    rect()
                        .position(Position::new_global().top(0.).left(0.))
                        .layer(Layer::Overlay)
                        .width(Size::window_percent(100.))
                        .height(Size::window_percent(100.))
                        .vertical()
                        .cross_align(Alignment::Center)
                        .child(rect().height(Size::percent(OFFLINE_TOP * 100.)))
                        .child(
                            offline_card(&p, &host, &interface)
                                .height(Size::px(OFFLINE.1)),
                        ),
                )
            })
            .map(incoming, |el, request| {
                el.child(
                    rect()
                        .position(Position::new_global().top(0.).left(0.))
                        .layer(Layer::Overlay)
                        .width(Size::window_percent(100.))
                        .height(Size::window_percent(100.))
                        .background(crate::theme::Rgb(0, 0, 0).alpha(DIM_ALPHA))
                        .center()
                        .child(
                            rect().key(request.receiver_id).child(IncomingCard {
                                request,
                                code,
                                reduced_motion: reduced,
                            }),
                        ),
                )
            })
    }
}

/// Esc without a pending cast: out of fullscreen first, then away.
fn leave(station: &mut freya::radio::RadioStation<AppState, AppChannel>) {
    // `with_window` runs later, on the renderer, so the choice is made there.
    let mut station = *station;
    Platform::get().with_window(Platform::window_id(), move |window| {
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        } else {
            super::close_screen(&mut station);
        }
    });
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
