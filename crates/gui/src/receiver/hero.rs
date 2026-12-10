//! The idle hero every receiver surface sits on: host name, wordmark,
//! breathing dot, pairing code and hint, placed by screen fractions so
//! it reads the same on any display.

use freya::animation::{AnimNum, Ease, OnCreation, OnFinish, use_animation};
use freya::prelude::*;
use freya::radio::use_radio;

use crate::state::{AppChannel, AppState};
use crate::theme::{ReceiverPalette, motion, size};
use crate::ui::{mono, text, use_theme};

/// The pairing code's size; the type scale stops at 40.
const CODE_SIZE: f32 = 56.;
/// The breathing dot's diameter.
const DOT: f32 = 24.;
/// Host name inset from the top-left corner.
const HOST_INSET: f32 = 32.;

pub const HINT: &str = "Say the code to your sender, or pick this device by name.";

/// Where the hero's rows start, as fractions of the screen height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeroLayout {
    /// The idle screen with its breathing dot.
    Idle,
    /// Reduced motion: no dot, a tighter stack.
    Still,
    /// Behind the reconnecting card, lifted so the card covers the dot.
    Lifted,
}

impl HeroLayout {
    /// Tops of brand, dot (`None` without one), label, code and hint.
    const fn rows(self) -> [Option<f32>; 5] {
        match self {
            Self::Idle => [Some(0.3472), Some(0.4667), Some(0.5389), Some(0.5667), Some(0.6889)],
            Self::Still => [Some(0.3824), None, Some(0.4647), Some(0.4941), Some(0.6765)],
            Self::Lifted => [Some(0.3103), Some(0.4586), Some(0.5483), Some(0.5828), Some(0.7345)],
        }
    }
}

/// The receiver palette of the user's theme with the AMOLED override.
pub fn use_receiver_palette() -> ReceiverPalette {
    let theme = use_theme();
    let settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
    let amoled = settings
        .read()
        .settings
        .as_ref()
        .is_some_and(|s| s.receiver.amoled);
    ReceiverPalette::for_theme(theme, amoled)
}

/// Whether the user asked for reduced motion.
pub fn use_reduced_motion() -> bool {
    use_radio::<AppState, AppChannel>(AppChannel::Theme)
        .read()
        .reduced_motion
}

/// The hero, filling its parent. Reduced motion picks [`HeroLayout::Still`]
/// over [`HeroLayout::Idle`] on its own.
#[derive(Clone, PartialEq)]
pub struct Hero {
    pub layout: HeroLayout,
}

impl Component for Hero {
    fn render(&self) -> impl IntoElement {
        let p = use_receiver_palette();
        let radio = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let reduced = use_reduced_motion();
        let (host, code) = {
            let state = radio.read();
            (state.receiver.host.clone(), state.receiver.code.clone())
        };
        let layout = if reduced && self.layout == HeroLayout::Idle {
            HeroLayout::Still
        } else {
            self.layout
        };
        let rows = layout.rows();
        let tops: Vec<f32> = rows.iter().flatten().copied().collect();
        let mut items: Vec<Element> = Vec::with_capacity(5);
        items.push(text("ferricast", size::DISPLAY, p.wordmark).into_element());
        if rows[1].is_some() {
            items.push(BreathingDot { color: p.accent }.into_element());
        }
        items.push(text("code", size::LABEL, p.caption).into_element());
        items.push(mono(code, CODE_SIZE, p.accent).into_element());
        items.push(text(HINT, size::BODY, p.hint).into_element());

        let first = tops.first().copied().unwrap_or_default();
        rect()
            .expanded()
            .child(
                rect()
                    .position(Position::new_absolute().top(HOST_INSET).left(HOST_INSET))
                    .child(text(host, size::BODY_LG, p.host)),
            )
            .child(
                rect()
                    .expanded()
                    .vertical()
                    .cross_align(Alignment::Center)
                    .child(rect().height(Size::percent(first * 100.)))
                    .children(items.into_iter().enumerate().map(|(i, item)| {
                        let height = tops
                            .get(i + 1)
                            .zip(tops.get(i))
                            .map_or(Size::auto(), |(next, top)| Size::percent((next - top) * 100.));
                        rect()
                            .width(Size::fill())
                            .height(height)
                            .cross_align(Alignment::Center)
                            .child(item)
                            .into_element()
                    })),
            )
    }
}

/// The accent dot that breathes on a 1.6 s loop, the screen's one motion.
#[derive(Clone, PartialEq)]
struct BreathingDot {
    color: crate::theme::Rgb,
}

impl Component for BreathingDot {
    fn render(&self) -> impl IntoElement {
        let breath = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(1., 0.35)
                .time(motion::BREATHING_MS / 2)
                .ease(Ease::InOut)
        });
        let opacity = breath.read().value();
        rect()
            .width(Size::px(DOT))
            .height(Size::px(DOT))
            .corner_radius(DOT / 2.)
            .background(Color::from(self.color))
            .opacity(opacity)
    }
}
