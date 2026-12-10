//! First-run hero: what ferricast is, its three roles, and the two ways
//! in (cast now, or become a receiver). Shown until the user picks one.

use freya::prelude::*;
use freya::radio::use_radio;

use crate::config::Settings;
use crate::services::Services;
use crate::state::{AppChannel, AppState, DevicesTab, NoticeLevel, Page};
use crate::theme::{Palette, radius, size};
use crate::ui::{Button, ButtonKind, paragraph_text, text, use_palette};

/// The card's size when the window has room for it.
const CARD_WIDTH: f32 = 1120.;
const CARD_HEIGHT: f32 = 700.;
/// Space kept around the card once the window is smaller than it.
const GUTTER: f32 = 24.;
/// Below this card width the two buttons stack.
const STACK_BELOW: f32 = 560.;

#[cfg(target_os = "linux")]
const TRAY_HINT: &str =
    "Left-click the tray icon for the quick popup when you want it. The app lives up there.";
#[cfg(target_os = "windows")]
const TRAY_HINT: &str =
    "Press the tray icon when you want it. The app lives down there, by the clock.";
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
const TRAY_HINT: &str = "Press the tray icon when you want it. The app lives up there.";

const ROLES: [(&str, &str); 3] = [
    (
        "Sender",
        "Pick anything on your LAN. Native portal first, fallback picker if the portal refuses.",
    ),
    (
        "Receiver",
        "Fullscreen target. Shows a 4-digit code for pairing.",
    ),
    ("Headless", "D-Bus (Linux) and CLI. The GUI is optional."),
];

#[derive(Clone, Copy, PartialEq)]
pub struct Onboarding;

impl Component for Onboarding {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut library = use_radio::<AppState, AppChannel>(AppChannel::Library);
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let mut settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let services = use_consume::<Services>();
        let mut viewport = use_state(|| (CARD_WIDTH + 2. * GUTTER, CARD_HEIGHT + 2. * GUTTER));
        // Once Tab moved focus, Enter belongs to the focused button.
        let mut tabbed = use_state(|| false);

        let mut finish = {
            let services = services.clone();
            move || {
                library.write().library.onboarded = true;
                services.persist_library();
                let mut nav = nav.write();
                nav.page = Page::Devices;
                nav.devices_tab = DevicesTab::Nearby;
            }
        };
        let cast_now = {
            let mut finish = finish.clone();
            move |()| finish()
        };
        let start_receiver = move |()| {
            settings
                .write()
                .settings
                .get_or_insert_with(Settings::default)
                .general
                .start_receiver = true;
            services.persist_settings();
            start_receivers_live(&services);
            finish();
        };
        let on_key = {
            let mut cast_now = cast_now.clone();
            move |e: Event<KeyboardEventData>| match &e.key {
                Key::Named(NamedKey::Tab) => tabbed.set_if_modified(true),
                Key::Named(NamedKey::Escape) => cast_now(()),
                Key::Named(NamedKey::Enter) if !*tabbed.read() => cast_now(()),
                _ => {}
            }
        };

        let (width, height) = *viewport.read();
        let card_width = (width - 2. * GUTTER).min(CARD_WIDTH);
        let roomy = card_width >= CARD_WIDTH && height >= CARD_HEIGHT + 2. * GUTTER;
        let stacked = card_width < STACK_BELOW;
        let card = hero_card(&p, card_width, roomy, stacked, cast_now, start_receiver);

        rect()
            .expanded()
            .background(Color::from(p.bg_canvas))
            .on_sized(move |e: Event<SizedEventData>| {
                let area = e.area;
                viewport.set_if_modified((area.width(), area.height()));
            })
            .on_global_key_down(on_key)
            .child(if roomy {
                rect().expanded().center().child(card).into_element()
            } else {
                ScrollView::new()
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(GUTTER, 0., GUTTER, 0.))
                            .cross_align(Alignment::Center)
                            .child(card),
                    )
                    .into_element()
            })
    }
}

/// The 1120×700 card, or a narrower one with wrapping copy.
fn hero_card(
    p: &Palette,
    width: f32,
    roomy: bool,
    stacked: bool,
    cast_now: impl FnMut(()) + 'static,
    start_receiver: impl FnMut(()) + 'static,
) -> Rect {
    let pad = if width >= CARD_WIDTH { 48. } else { 32. };
    let term_width = if width < STACK_BELOW { 96. } else { 120. };
    let primary = Button::new("Cast something now")
        .primary()
        .size(Size::px(240.), 56.)
        .radius(radius::MD)
        .font_size(size::BODY_LG)
        .on_press(cast_now);
    let secondary = Button::new("Start as receiver")
        .kind(ButtonKind::Quiet)
        .size(Size::px(180.), 56.)
        .radius(radius::MD)
        .font_size(size::BODY_LG)
        .on_press(start_receiver);

    rect()
        .width(Size::px(width))
        .map(roomy.then_some(CARD_HEIGHT), |el, h| el.height(Size::px(h)))
        .background(Color::from(p.bg_canvas))
        .border(
            Border::new()
                .fill(Color::from(p.border))
                .width(p.card_stroke)
                .alignment(BorderAlignment::Outer),
        )
        .corner_radius(radius::LG)
        .padding(Gaps::new(pad, pad, 24., pad))
        .child(text("ferricast", size::BODY_LG, p.fg_muted))
        .child(
            paragraph_text(
                "Cast your screen to anything on this network.",
                size::DISPLAY,
                p.fg_default,
            )
            .margin(Gaps::new(30., 0., 0., 0.)),
        )
        .child(
            paragraph_text(
                "AirPlay · Miracast · Chromecast — in one place. No cloud, no account.",
                size::BODY_LG,
                p.fg_muted,
            )
            .margin(Gaps::new(52., 0., 0., 0.)),
        )
        .child(paragraph_text(TRAY_HINT, size::BODY, p.fg_muted).margin(Gaps::new(18., 0., 0., 0.)))
        .child(
            rect()
                .width(Size::fill())
                .margin(Gaps::new(52., 0., 0., 0.))
                .spacing(82.)
                .children(ROLES.into_iter().map(|(term, description)| {
                    rect()
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::Flex)
                        .child(rect().width(Size::px(term_width)).child(text(
                            term,
                            size::BODY_LG,
                            p.fg_default,
                        )))
                        .child(rect().width(Size::flex(1.)).child(paragraph_text(
                            description,
                            size::BODY,
                            p.fg_muted,
                        )))
                        .into_element()
                })),
        )
        .child(
            rect()
                .margin(Gaps::new(102., 0., 0., 0.))
                .spacing(16.)
                .maybe(!stacked, Rect::horizontal)
                .child(primary)
                .child(secondary),
        )
}

/// Start advertising now and show the receiver screen. The manager skips
/// receivers already running; if the start fails, the saved setting
/// still applies next launch.
fn start_receivers_live(services: &Services) {
    let manager = services.manager.clone();
    let mut station = services.station;
    let screen = services.clone();
    let start = tokio::spawn(async move { manager.write().await.start_receivers().await });
    spawn_in_window(async move {
        let failure = match start.await {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(join) => Some(join.to_string()),
        };
        if failure.is_none() {
            screen.open_receiver_screen();
        }
        let (level, message) = match failure {
            None => (
                NoticeLevel::Info,
                "Receiver on. This host is advertising on your network.".to_owned(),
            ),
            Some(e) => {
                tracing::warn!(%e, "start receivers from onboarding");
                (
                    NoticeLevel::Warning,
                    format!(
                        "Receiver could not start now ({e}). It starts with ferricast next time."
                    ),
                )
            }
        };
        station
            .write_channel(AppChannel::Notices)
            .notify(level, message, None);
    });
}
