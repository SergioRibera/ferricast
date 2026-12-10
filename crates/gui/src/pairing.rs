//! PIN or password prompt shown when a receiver asks to pair (`AirPlay`
//! displays a one-time PIN on the TV, or wants its access password).
//!
//! Opens in its own top-level window, like the source picker, so it
//! also appears when the main window is hidden (`--background`), drawn
//! as an overlay card on the theme's surface.
//! Closing the window or pressing Esc counts as cancelling; Enter in
//! the field answers once the input is complete. The device name sits
//! on its own line, cut with an ellipsis when long, so the prompt under
//! it wraps within the window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ferricast::PairingResponse;
use freya::prelude::*;
use freya::winit::window::WindowLevel;
use tokio::sync::oneshot;

use crate::services::Services;
use crate::theme::size;
use crate::ui::{Button, ButtonKind, TextField, mono, paragraph_text, text, use_palette};

/// The prompt card's window size.
const CARD: (f32, f32) = (420., 240.);
/// The PIN card's window size.
const PIN_CARD: (f32, f32) = (400., 180.);
/// Card padding at the sides.
const PAD: f32 = 24.;
/// The shown PIN's size, as large as the receiver screen's code.
const PIN_SIZE: f32 = 56.;

/// The manager's one-shot answer slot from `ManagerEvent::PairingRequired`.
pub type PairingResponder = Arc<tokio::sync::Mutex<Option<oneshot::Sender<PairingResponse>>>>;

/// Answer `respond` without asking the user.
pub fn answer(respond: &PairingResponder, response: PairingResponse) {
    if let Ok(mut slot) = respond.try_lock() {
        if let Some(tx) = slot.take() {
            let _ = tx.send(response);
        }
    } else {
        tracing::warn!("pairing answer slot busy; prompt left unanswered");
    }
}

/// The 4-digit code the receiver's idle screen shows and incoming
/// requests repeat, so the person at the sender can tell this machine
/// from another one with the same name. Stable per host.
#[must_use]
pub fn idle_code() -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    gethostname::gethostname().hash(&mut hasher);
    format!("{:04}", hasher.finish() % 10_000)
}

/// What the pairing dialog asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    /// A PIN of `digits` digits shown on the receiver.
    Pin { digits: u8 },
    /// The receiver's access password; `rejected` when the previous
    /// answer was refused.
    Password { rejected: bool },
}

impl Secret {
    /// Whether `text` can still become a valid answer while typing.
    fn accepts_partial(self, text: &str) -> bool {
        match self {
            Self::Pin { digits } => is_partial_pin(text, usize::from(digits)),
            Self::Password { .. } => true,
        }
    }

    /// Whether `text` is a complete answer.
    fn is_complete(self, text: &str) -> bool {
        match self {
            Self::Pin { digits } => {
                text.len() == usize::from(digits) && is_partial_pin(text, usize::from(digits))
            }
            Self::Password { .. } => !text.is_empty(),
        }
    }

    fn response(self, text: String) -> PairingResponse {
        match self {
            Self::Pin { .. } => PairingResponse::Pin(text),
            Self::Password { .. } => PairingResponse::Password(text),
        }
    }

    /// What to type, under the device name.
    fn prompt(self) -> String {
        match self {
            Self::Pin { digits } => format!("Enter the {digits}-digit PIN shown on the receiver."),
            Self::Password { rejected: false } => "Enter its AirPlay password.".into(),
            Self::Password { rejected: true } => {
                "Wrong password. Enter its AirPlay password again.".into()
            }
        }
    }
}

/// Ask for `secret` for `device_name` and hand the answer (or
/// `Cancelled`) to the manager.
pub fn open_pairing_dialog(
    platform: Platform,
    device_name: String,
    secret: Secret,
    respond: PairingResponder,
) {
    spawn(async move {
        let (tx, rx) = oneshot::channel::<PairingResponse>();
        let app = PairingDialog {
            device_name: device_name.clone(),
            secret,
            done: Rc::new(RefCell::new(Some(tx))),
        };
        let config = crate::services::app_window(WindowConfig::new_app(app))
            .with_size(f64::from(CARD.0), f64::from(CARD.1))
            .with_resizable(false)
            .with_background(Color::from(Services::get().palette().bg_surface))
            .with_app_id("rs.sergioribera.ferricast.Pairing")
            .with_window_attributes(move |attrs, _| {
                attrs
                    .with_title(format!("Pair with {device_name}"))
                    .with_window_level(WindowLevel::AlwaysOnTop)
            });
        let wid = platform.launch_window(config).await;
        platform.focus_window(wid);
        // A dropped sender means the window was closed.
        let response = rx.await.unwrap_or(PairingResponse::Cancelled);
        platform.close_window(wid);
        if let Some(tx) = respond.lock().await.take() {
            let _ = tx.send(response);
        }
    });
}

/// Show `pin`, the code a sender asks its user to type, in its
/// own always-on-top window. The caller closes it.
pub async fn open_pin_window(platform: &Platform, pin: String) -> freya::winit::window::WindowId {
    let config = crate::services::app_window(WindowConfig::new_app(PinDisplay { pin }))
        .with_size(f64::from(PIN_CARD.0), f64::from(PIN_CARD.1))
        .with_resizable(false)
        .with_background(Color::from(Services::get().palette().bg_surface))
        .with_app_id("rs.sergioribera.ferricast.Pin")
        .with_window_attributes(|attrs, _| {
            attrs
                .with_title("Pairing PIN")
                .with_window_level(WindowLevel::AlwaysOnTop)
        });
    platform.launch_window(config).await
}

struct PinDisplay {
    pin: String,
}

impl App for PinDisplay {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .expanded()
            .background(Color::from(p.bg_surface))
            .padding(Gaps::new(20., PAD, 0., PAD))
            .vertical()
            .child(text("Enter this PIN on your device", size::H2, p.fg_default))
            .child(
                text("The sender asked to pair with this receiver.", size::BODY, p.fg_muted)
                    .margin(Gaps::new(6., 0., 0., 0.)),
            )
            .child(
                mono(self.pin.clone(), PIN_SIZE, p.accent).margin(Gaps::new(16., 0., 0., 0.)),
            )
    }
}

/// Whether `text` can still become a valid PIN of `digits` digits.
fn is_partial_pin(text: &str, digits: usize) -> bool {
    text.len() <= digits && text.chars().all(|c| c.is_ascii_digit())
}

struct PairingDialog {
    device_name: String,
    secret: Secret,
    done: Rc<RefCell<Option<oneshot::Sender<PairingResponse>>>>,
}

impl PairingDialog {
    fn reply(done: &Rc<RefCell<Option<oneshot::Sender<PairingResponse>>>>, r: PairingResponse) {
        if let Some(tx) = done.borrow_mut().take() {
            let _ = tx.send(r);
        }
    }
}

impl App for PairingDialog {
    fn render(&self) -> impl IntoElement {
        let text_value = use_state(String::new);
        let secret = self.secret;
        let ready = secret.is_complete(&text_value.read());

        let on_submit = {
            let done = self.done.clone();
            move |value: String| {
                if secret.is_complete(&value) {
                    Self::reply(&done, secret.response(value));
                }
            }
        };
        let on_pair = {
            let done = self.done.clone();
            move |()| Self::reply(&done, secret.response(text_value.read().clone()))
        };
        let on_cancel = {
            let done = self.done.clone();
            move |()| Self::reply(&done, PairingResponse::Cancelled)
        };
        let on_global_key_down = {
            let done = self.done.clone();
            move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Escape) {
                    Self::reply(&done, PairingResponse::Cancelled);
                }
            }
        };
        let p = use_palette();
        let (placeholder, width) = match secret {
            Secret::Pin { .. } => ("PIN", 160.),
            Secret::Password { .. } => ("Password", CARD.0 - 2. * PAD),
        };
        let field = TextField::new(text_value, placeholder)
            .size(Size::px(width), 40.)
            .auto_focus()
            .on_validate(move |v: InputValidator| {
                let valid = secret.accepts_partial(&v.text());
                v.set_valid(valid);
            })
            .on_submit(on_submit);
        let field = match secret {
            Secret::Pin { .. } => field.monospace(),
            Secret::Password { .. } => field.password(),
        };

        rect()
            .expanded()
            .background(Color::from(p.bg_surface))
            .padding(Gaps::new(20., PAD, 0., PAD))
            .vertical()
            .on_global_key_down(on_global_key_down)
            .child(text(self.device_name.clone(), size::H2, p.fg_default).width(Size::fill()))
            .child(
                paragraph_text(secret.prompt(), size::BODY, p.fg_muted)
                    .margin(Gaps::new(8., 0., 16., 0.)),
            )
            .child(field)
            .child(
                rect()
                    .margin(Gaps::new(24., 0., 0., 0.))
                    .horizontal()
                    .spacing(12.)
                    .child(
                        Button::new("Pair")
                            .kind(if ready {
                                ButtonKind::Primary
                            } else {
                                ButtonKind::Disabled
                            })
                            .on_press(on_pair),
                    )
                    .child(Button::new("Cancel").on_press(on_cancel)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_pins_are_digits_up_to_the_length() {
        assert!(is_partial_pin("", 4));
        assert!(is_partial_pin("12", 4));
        assert!(is_partial_pin("1234", 4));
        assert!(!is_partial_pin("12345", 4));
        assert!(!is_partial_pin("12a", 4));
    }

    #[test]
    fn secrets_validate_and_answer_by_kind() {
        let pin = Secret::Pin { digits: 4 };
        assert!(pin.accepts_partial("12"));
        assert!(!pin.accepts_partial("12a"));
        assert!(!pin.is_complete("123"));
        assert!(pin.is_complete("1234"));
        assert!(matches!(pin.response("1234".into()), PairingResponse::Pin(p) if p == "1234"));

        let password = Secret::Password { rejected: false };
        assert!(password.accepts_partial("any text 12!"));
        assert!(!password.is_complete(""));
        assert!(password.is_complete("s"));
        assert!(matches!(
            password.response("secret".into()),
            PairingResponse::Password(p) if p == "secret"
        ));
        assert!(!password.prompt().contains("Wrong"));
        assert!(
            Secret::Password { rejected: true }
                .prompt()
                .starts_with("Wrong password")
        );
    }

    #[tokio::test]
    async fn answer_sends_once() {
        let (tx, rx) = oneshot::channel();
        let respond: PairingResponder = Arc::new(tokio::sync::Mutex::new(Some(tx)));
        answer(&respond, PairingResponse::Confirmed);
        answer(&respond, PairingResponse::Cancelled);
        assert!(matches!(rx.await, Ok(PairingResponse::Confirmed)));
    }
}
