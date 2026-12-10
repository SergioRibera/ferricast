//! The 360×300 permission card: state badge, what the permission is,
//! where it stands and the one action that changes it. Settings ·
//! Permissions opens one under each row; first-run onboarding shows them
//! as they are.

use std::borrow::Cow;

use freya::clipboard::Clipboard;
use freya::prelude::*;
use freya::radio::use_radio;

use crate::state::{AppChannel, AppState, Page, SettingsTab};
use crate::theme::{Palette, Rgb, radius, size};
use crate::ui::{Button, ButtonKind, text};

/// Screen Recording in System Settings.
pub const MACOS_SCREEN_RECORDING: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
/// The Windows Defender Firewall rules console.
pub const WINDOWS_FIREWALL_RULES: &str = "wf.msc";
/// The portal project, for installing a backend.
pub const LINUX_PORTAL_INSTALL: &str = "https://flatpak.github.io/xdg-desktop-portal/";
/// Which compositor ships which portal backend.
pub const LINUX_PORTAL_COMPAT: &str =
    "https://wiki.archlinux.org/title/XDG_Desktop_Portal#List_of_backends_and_interfaces";

/// Where a permission stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    Granted,
    Needs,
    Denied,
}

impl Grant {
    /// The badge text.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Granted => "GRANTED",
            Self::Needs => "NEEDS",
            Self::Denied => "DENIED",
        }
    }

    /// The signal colour: badge fill and status dot.
    #[must_use]
    pub const fn color(self, p: &Palette) -> Rgb {
        match self {
            Self::Granted => p.signal_ready,
            Self::Needs => p.signal_warn,
            Self::Denied => p.signal_error,
        }
    }

    const fn badge_label(self, p: &Palette) -> Rgb {
        match self {
            Self::Granted | Self::Denied => p.fg_on_accent,
            Self::Needs => p.fg_default,
        }
    }
}

/// The desktops the matrix covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    /// The platform this binary runs on; other Unixes count as Linux
    /// (same portal and firewall story).
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows => "Windows",
            Self::Linux => "Linux",
        }
    }
}

/// What a card's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open a URL, settings page or console with the desktop's handler.
    Open(Cow<'static, str>),
    /// Put text (commands to run) on the clipboard.
    Copy(String),
    /// Go to a Settings tab.
    Settings(SettingsTab),
}

/// A card's call to action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cta {
    pub label: Cow<'static, str>,
    pub action: Action,
}

/// Everything a card says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardCopy {
    pub grant: Grant,
    pub os: Cow<'static, str>,
    pub title: Cow<'static, str>,
    pub sub: Cow<'static, str>,
    pub status: Cow<'static, str>,
    pub detail: Option<Cow<'static, str>>,
    /// `None` when there is nothing to do.
    pub cta: Option<Cta>,
}

impl CardCopy {
    /// The capture (macOS, Linux) or firewall (Windows) card of
    /// `platform` in state `grant`, worded for first run.
    #[must_use]
    pub fn matrix(platform: Platform, grant: Grant) -> Self {
        let open = |label: &'static str, target: &'static str| {
            Some(Cta {
                label: label.into(),
                action: Action::Open(target.into()),
            })
        };
        let (title, sub) = match platform {
            Platform::MacOs => ("Screen Recording", "Capture what you see on screen."),
            Platform::Windows => ("Firewall rules", "Accept inbound on Private + Public."),
            Platform::Linux => ("Portal / direct", "xdg-desktop-portal or wlr-screencopy."),
        };
        let (status, detail, cta): (&str, Option<&str>, _) = match (platform, grant) {
            (Platform::MacOs, Grant::Granted) => {
                ("Granted in Privacy → Screen Recording.", None, None)
            }
            (Platform::MacOs, Grant::Needs) => (
                "Not set yet. Open System Settings → Privacy.",
                Some("Tap once, pick ferricast, confirm."),
                open("Open System Settings…", MACOS_SCREEN_RECORDING),
            ),
            (Platform::MacOs, Grant::Denied) => (
                "Denied. The sender path cannot start.",
                Some("Toggle the switch in Privacy → Screen Recording."),
                open("Open System Settings…", MACOS_SCREEN_RECORDING),
            ),
            (Platform::Windows, Grant::Granted) => ("Both profiles accept ferricast.", None, None),
            (Platform::Windows, Grant::Needs) => (
                "Private is open. Public still blocks AirPlay / Miracast.",
                Some("Admin not needed if the rule exists."),
                open("Open firewall rules…", WINDOWS_FIREWALL_RULES),
            ),
            (Platform::Windows, Grant::Denied) => (
                "Blocked by both profiles.",
                Some("Receivers can't reach you. Needs admin on a managed box."),
                open("Open firewall rules…", WINDOWS_FIREWALL_RULES),
            ),
            (Platform::Linux, Grant::Granted) => {
                ("Portal reachable. wlroots direct also ready.", None, None)
            }
            (Platform::Linux, Grant::Needs) => (
                "Portal missing. Fallback picker will do the job.",
                Some("Install xdg-desktop-portal-* for full fidelity."),
                open("Install portal…", LINUX_PORTAL_INSTALL),
            ),
            (Platform::Linux, Grant::Denied) => (
                "Portal + wlroots both refuse.",
                Some("Run under Sway, Niri, Plasma 6 or GNOME 46+."),
                open("Read compat list…", LINUX_PORTAL_COMPAT),
            ),
        };
        Self {
            grant,
            os: platform.label().into(),
            title: title.into(),
            sub: sub.into(),
            status: status.into(),
            detail: detail.map(Into::into),
            cta,
        }
    }
}

/// One permission card. `on_act` runs after the card's action, so the
/// caller can re-check the state.
#[derive(Clone, PartialEq)]
pub struct MatrixCard {
    copy: CardCopy,
    on_act: Option<EventHandler<()>>,
}

impl MatrixCard {
    #[must_use]
    pub const fn new(copy: CardCopy) -> Self {
        Self { copy, on_act: None }
    }

    #[must_use]
    pub fn on_act(mut self, handler: impl FnMut(()) + 'static) -> Self {
        self.on_act = Some(EventHandler::new(handler));
        self
    }
}

impl Component for MatrixCard {
    fn render(&self) -> impl IntoElement {
        let p = crate::ui::use_palette();
        let mut nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let mut failure = use_state(|| None::<String>);
        let copy = &self.copy;
        let grant = copy.grant;
        let button = match copy.cta.clone() {
            None => Button::new("Nothing to do")
                .kind(ButtonKind::Quiet)
                .label_color(p.fg_muted)
                .size(Size::px(312.), 40.)
                .align_start(),
            Some(Cta { label, action }) => {
                let on_act = self.on_act.clone();
                Button::new(label)
                    .primary()
                    .size(Size::px(312.), 40.)
                    .align_start()
                    .on_press(move |()| {
                        let result = match &action {
                            Action::Open(target) => open::that_detached(target.as_ref())
                                .map_err(|e| format!("Cannot open {target}: {e}")),
                            Action::Copy(commands) => {
                                Clipboard::set_text_deferred(commands.clone());
                                Ok(())
                            }
                            Action::Settings(tab) => {
                                let mut nav = nav.write();
                                nav.page = Page::Settings;
                                nav.settings_tab = *tab;
                                Ok(())
                            }
                        };
                        failure.set(result.err());
                        if let Some(handler) = &on_act {
                            handler.call(());
                        }
                    })
            }
        };
        rect()
            .width(Size::px(360.))
            .height(Size::px(300.))
            .corner_radius(radius::LG)
            .background(Color::from(p.bg_surface))
            .border(
                Border::new()
                    .fill(Color::from(p.border))
                    .width(p.card_stroke)
                    .alignment(BorderAlignment::Outer),
            )
            .padding(Gaps::new(24., 24., 0., 24.))
            .child(
                rect()
                    .width(Size::px(140.))
                    .height(Size::px(28.))
                    .corner_radius(radius::PILL)
                    .background(Color::from(grant.color(&p)))
                    .padding(Gaps::new(0., 14., 0., 14.))
                    .main_align(Alignment::Center)
                    .child(text(grant.badge(), size::CAPTION, grant.badge_label(&p))),
            )
            .child(
                rect()
                    .margin(Gaps::new(12., 0., 0., 0.))
                    .child(text(copy.os.clone(), size::CAPTION, p.fg_muted)),
            )
            .child(
                rect()
                    .margin(Gaps::new(8., 0., 0., 0.))
                    .child(text(copy.title.clone(), size::H2, p.fg_default)),
            )
            .child(
                rect()
                    .margin(Gaps::new(10., 0., 0., 0.))
                    .child(text(copy.sub.clone(), size::LABEL, p.fg_muted)),
            )
            .child(
                rect()
                    .margin(Gaps::new(35., 0., 0., 0.))
                    .width(Size::px(312.))
                    .height(Size::px(72.))
                    .corner_radius(radius::ROW)
                    .background(Color::from(p.bg_surface_alt))
                    .overflow(Overflow::Clip)
                    .padding(Gaps::new(12., 16., 0., 16.))
                    .child(text(copy.status.clone(), size::LABEL, p.fg_default))
                    .maybe_child(second_line(&p, failure.read().clone(), copy.detail.clone())),
            )
            .child(rect().margin(Gaps::new(12., 0., 0., 0.)).child(button))
    }
}

/// The status box's second line: the action's failure, else the hint.
fn second_line(
    p: &Palette,
    failure: Option<String>,
    detail: Option<Cow<'static, str>>,
) -> Option<Rect> {
    let (line, color) = match (failure, detail) {
        (Some(failure), _) => (Cow::Owned(failure), p.signal_error),
        (None, Some(detail)) => (detail, p.fg_muted),
        (None, None) => return None,
    };
    Some(
        rect()
            .margin(Gaps::new(13., 0., 0., 0.))
            .child(text(line, size::CAPTION, color)),
    )
}
