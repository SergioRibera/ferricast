//! Settings · General: start-up, appearance and the global hotkeys.

use std::borrow::Cow;

use freya::prelude::*;
use freya::radio::use_radio;

use super::{Control, current, edit_settings, section, setting_row};
use crate::autostart;
use crate::services::Services;
use crate::state::{AppChannel, AppState, NoticeLevel};
use crate::theme::ThemeMode;
use crate::ui::{Select, Toggle, use_palette};

/// Row pitch of the General column.
const ROW: f32 = 60.;

#[derive(Clone, Copy, PartialEq)]
pub struct GeneralTab;

impl Component for GeneralTab {
    #[expect(
        clippy::too_many_lines,
        reason = "the column reads top to bottom, one row per setting"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let settings_radio = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let mut theme_radio = use_radio::<AppState, AppChannel>(AppChannel::Theme);
        let settings = current(&settings_radio.read());
        let general = settings.general;
        let mut login = use_state(|| None::<autostart::Status>);
        use_hook(move || {
            spawn(async move {
                let Some(runtime) = crate::runtime::current() else {
                    return;
                };
                match autostart::status(&runtime).await {
                    Ok(status) => login.set(Some(status)),
                    Err(err) => tracing::warn!("autostart status: {err}"),
                }
            });
        });

        let login_status = *login.read();
        let login_on = login_status.map_or(general.launch_at_login, |s| s.enabled);
        let login_supported = login_status.is_none_or(|s| s.supported);

        let launch = Toggle::new(login_on)
            .enabled(login_supported)
            .on_change(move |on| set_launch_at_login(on, login));
        let start_receiver = Toggle::new(general.start_receiver).on_change(set_start_receiver);
        let start_minimized = Toggle::new(general.start_minimized)
            .on_change(|on| edit_settings(|s| s.general.start_minimized = on));
        let keep_running = Toggle::new(general.keep_running)
            .on_change(|on| edit_settings(|s| s.general.keep_running = on));
        let minimize_on_close = Toggle::new(general.minimize_on_close)
            .on_change(|on| edit_settings(|s| s.general.minimize_on_close = on));
        let notifications = Toggle::new(general.notifications)
            .on_change(|on| edit_settings(|s| s.general.notifications = on));

        let theme = Select::new(
            ThemeMode::ALL
                .into_iter()
                .map(|mode| (mode, Cow::Borrowed(mode.label())))
                .collect(),
            theme_radio.read().theme,
            move |mode| {
                theme_radio.write().theme = mode;
                edit_settings(|s| s.general.theme = mode);
            },
        );
        let reduced = Toggle::new(theme_radio.read().reduced_motion).on_change(move |on| {
            theme_radio.write().reduced_motion = on;
            edit_settings(|s| s.general.reduced_motion = on);
        });

        let cast_key = hotkey_select(
            &general.hotkey_cast,
            &general.hotkey_stop,
            CAST_CHOICES,
            |key| {
                edit_settings(|s| s.general.hotkey_cast = key);
            },
        );
        let stop_key = hotkey_select(
            &general.hotkey_stop,
            &general.hotkey_cast,
            STOP_CHOICES,
            |key| {
                edit_settings(|s| s.general.hotkey_stop = key);
            },
        );

        rect()
            .width(Size::fill())
            .child(section(&p, "Startup"))
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(14., 0., 8., 0.))
                    .child(setting_row(
                        &p,
                        "Launch at login",
                        if login_supported {
                            "Starts hidden in tray"
                        } else {
                            "This system has no login items ferricast can set"
                        },
                        (Control::Toggle, launch.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Start minimized",
                        "Open to the tray, without the window",
                        (Control::Toggle, start_minimized.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Minimize when closed",
                        "The close button minimizes the window, or sends it to the tray on Wayland",
                        (Control::Toggle, minimize_on_close.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Keep running in the tray",
                        "Closing the window leaves casts and the receiver running",
                        (Control::Toggle, keep_running.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Start receiver too",
                        "Advertise this host under the chosen name",
                        (Control::Toggle, start_receiver.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Notifications",
                        "Incoming and failed casts while the window is hidden",
                        (Control::Toggle, notifications.into_element()),
                        ROW,
                    )),
            )
            .child(section(&p, "Appearance"))
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(14., 0., 8., 0.))
                    .child(setting_row(
                        &p,
                        "Theme",
                        "Light, Dark, HC — or follow system",
                        (Control::Select, theme.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Reduced motion",
                        "Disable the breathing accent + overlay animations",
                        (Control::Toggle, reduced.into_element()),
                        ROW,
                    )),
            )
            .child(section(&p, "Hotkeys"))
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(14., 0., 0., 0.))
                    .child(setting_row(
                        &p,
                        "Cast default device",
                        "Set which device is default in the Devices tab",
                        (Control::Select, cast_key.into_element()),
                        ROW,
                    ))
                    .child(setting_row(
                        &p,
                        "Stop casting",
                        "Also stops D-Bus / CLI sessions",
                        (Control::Select, stop_key.into_element()),
                        ROW,
                    )),
            )
    }
}

/// Turn "Open at login" on or off in the OS, then remember the choice.
fn set_launch_at_login(on: bool, mut login: State<Option<autostart::Status>>) {
    edit_settings(|s| s.general.launch_at_login = on);
    let Some(runtime) = crate::runtime::current() else {
        return;
    };
    spawn(async move {
        let result = if on {
            autostart::enable(&runtime).await
        } else {
            autostart::disable(&runtime).await
        };
        match result {
            Ok(status) => {
                login.set(Some(status));
                edit_settings(|s| s.general.launch_at_login = status.enabled);
            }
            Err(err) => {
                tracing::warn!("autostart: {err}");
                let mut station = Services::get().station;
                station.write_channel(AppChannel::Notices).notify(
                    NoticeLevel::Error,
                    format!("Could not change launch at login: {err}"),
                    None,
                );
            }
        }
    });
}

/// Remember whether receivers start with ferricast, and start or stop
/// them now.
fn set_start_receiver(on: bool) {
    edit_settings(|s| s.general.start_receiver = on);
    #[cfg(target_os = "linux")]
    {
        crate::handover::set_wanted(on);
        // The ferricast service runs reception; this only takes effect
        // once it is gone.
        if crate::handover::handed_over() {
            return;
        }
    }
    let manager = Services::get().manager;
    tokio::spawn(async move {
        let mut manager = manager.write().await;
        let result = if on {
            manager.start_receivers().await
        } else {
            manager.stop_receivers().await
        };
        if let Err(e) = result {
            tracing::warn!(%e, on, "toggle receivers");
        }
    });
}

/// Shortcuts offered for "Cast default device".
const CAST_CHOICES: &[&str] = &[
    "Ctrl+Shift+C",
    "Ctrl+Shift+K",
    "Ctrl+Alt+C",
    "Ctrl+Shift+F9",
];
/// Shortcuts offered for "Stop casting".
const STOP_CHOICES: &[&str] = &[
    "Ctrl+Shift+X",
    "Ctrl+Shift+Q",
    "Ctrl+Alt+X",
    "Ctrl+Shift+F10",
];

/// A select over `choices` (plus the current value when it is not one
/// of them), leaving out the shortcut the other action already uses.
fn hotkey_select(
    current: &str,
    taken: &str,
    choices: &[&str],
    on_change: impl FnMut(String) + 'static,
) -> Select<String> {
    let mut keys: Vec<String> = choices
        .iter()
        .map(|c| (*c).to_owned())
        .filter(|c| c != taken)
        .collect();
    if !keys.iter().any(|k| k == current) {
        keys.insert(0, current.to_owned());
    }
    Select::new(
        keys.into_iter()
            .map(|key| {
                let label = Cow::Owned(display_hotkey(&key));
                (key, label)
            })
            .collect(),
        current.to_owned(),
        on_change,
    )
}

/// How a stored shortcut reads on this OS: `⌘⇧C` on macOS, where `Ctrl`
/// stands for Command, the stored text elsewhere.
#[must_use]
pub fn display_hotkey(key: &str) -> String {
    if cfg!(target_os = "macos") {
        key.split('+')
            .map(|part| match part {
                "Ctrl" | "Cmd" => "⌘",
                "Shift" => "⇧",
                "Alt" | "Option" => "⌥",
                "Control" => "⌃",
                other => other,
            })
            .collect()
    } else {
        key.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_read_natively() {
        let shown = display_hotkey("Ctrl+Shift+C");
        if cfg!(target_os = "macos") {
            assert_eq!(shown, "⌘⇧C");
        } else {
            assert_eq!(shown, "Ctrl+Shift+C");
        }
    }
}
