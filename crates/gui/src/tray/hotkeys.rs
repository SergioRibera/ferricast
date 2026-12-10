//! System-wide cast and stop shortcuts.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tokio::sync::mpsc::UnboundedSender;

use super::TrayInput;

/// Which shortcut fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    Cast,
    Stop,
}

/// Why a shortcut is not active.
#[derive(Debug, thiserror::Error)]
pub enum HotkeyError {
    #[error("shortcut `{text}` is not valid: {source}")]
    Parse {
        text: String,
        #[source]
        source: global_hotkey::hotkey::HotKeyParseError,
    },
    #[error("shortcut `{text}` could not be registered: {source}")]
    Register {
        text: String,
        #[source]
        source: global_hotkey::Error,
    },
}

/// The registered shortcuts. Lives on the UI thread: Windows and macOS
/// deliver the presses through that thread's event loop.
pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    /// Registered key and what it does.
    active: Vec<(HotKey, Hotkey)>,
    /// The texts `active` was built from.
    texts: (String, String),
}

impl Hotkeys {
    /// Start the shortcut service and forward presses to `events`.
    /// `None` where the platform has no global shortcuts for apps
    /// (Wayland) or the service failed.
    #[must_use]
    pub fn start(events: UnboundedSender<TrayInput>) -> Option<Self> {
        if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            tracing::info!(
                "Wayland session: global shortcuts are not available to apps; \
                 bind `ferricast-gui` D-Bus calls to a compositor shortcut instead"
            );
            return None;
        }
        let manager = GlobalHotKeyManager::new()
            .inspect_err(|e| tracing::warn!(%e, "global shortcuts unavailable"))
            .ok()?;
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = events.send(TrayInput::Hotkey(event.id));
            }
        }));
        Some(Self {
            manager,
            active: Vec::new(),
            texts: (String::new(), String::new()),
        })
    }

    /// What the key with `id` does.
    #[must_use]
    pub fn action(&self, id: u32) -> Option<Hotkey> {
        self.active
            .iter()
            .find(|(key, _)| key.id() == id)
            .map(|(_, action)| *action)
    }

    /// Register `cast` and `stop`, replacing what was registered. Returns
    /// the shortcuts that could not be registered.
    pub fn apply(&mut self, cast: &str, stop: &str) -> Vec<HotkeyError> {
        if self.texts.0 == cast && self.texts.1 == stop {
            return Vec::new();
        }
        self.texts = (cast.to_owned(), stop.to_owned());
        let old: Vec<HotKey> = self.active.drain(..).map(|(key, _)| key).collect();
        if let Err(e) = self.manager.unregister_all(&old) {
            tracing::warn!(%e, "unregister shortcuts");
        }
        [(cast, Hotkey::Cast), (stop, Hotkey::Stop)]
            .into_iter()
            .filter(|(text, _)| !text.trim().is_empty())
            .filter_map(|(text, action)| match self.register(text) {
                Ok(key) => {
                    self.active.push((key, action));
                    None
                }
                Err(e) => Some(e),
            })
            .collect()
    }

    fn register(&self, text: &str) -> Result<HotKey, HotkeyError> {
        let key: HotKey = text.parse().map_err(|source| HotkeyError::Parse {
            text: text.to_owned(),
            source,
        })?;
        self.manager
            .register(key)
            .map_err(|source| HotkeyError::Register {
                text: text.to_owned(),
                source,
            })?;
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcuts_parse() {
        for text in [
            crate::config::DEFAULT_HOTKEY_CAST,
            crate::config::DEFAULT_HOTKEY_STOP,
        ] {
            assert!(text.parse::<HotKey>().is_ok(), "{text}");
        }
    }
}
