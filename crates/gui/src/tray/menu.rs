//! The native tray menu (the shell-drawn `DBusmenu` on Linux, the context
//! menu on Windows and macOS) and the snapshot of state it is built from.

use freya::tray::menu::{IconMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use uuid::Uuid;

use super::icon::IconState;
use crate::state::{AppState, StreamStatus};

/// Devices listed directly under `NEARBY`; the rest go in `More…`.
const NEARBY_INLINE: usize = 4;

/// What the menu and the icon show. Rebuilt on every state change and
/// applied only when it differs from the last one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayModel {
    /// Devices with a stream, by display name.
    pub live: Vec<(Uuid, String)>,
    /// Idle devices, pinned first, then by name.
    pub nearby: Vec<(Uuid, String)>,
    pub discovery_paused: bool,
    pub icon: IconState,
    /// `general.hotkey_cast` and `general.hotkey_stop`.
    pub hotkeys: (String, String),
}

impl TrayModel {
    #[must_use]
    pub fn from_state(state: &AppState) -> Self {
        let active = |id: &Uuid| state.streams.get(id).is_some_and(|s| s.status.is_active());
        let mut live: Vec<_> = state
            .devices
            .values()
            .filter(|d| active(&d.id))
            .map(|d| (d.id, state.display_name(d)))
            .collect();
        live.sort_by(|a, b| a.1.cmp(&b.1));
        let mut nearby: Vec<_> = state
            .devices
            .values()
            .filter(|d| !active(&d.id) && !state.lost.contains(&d.id))
            .map(|d| {
                let pinned = state
                    .library
                    .known(&AppState::key_of(d))
                    .is_some_and(|k| k.pinned);
                (pinned, d.id, state.display_name(d))
            })
            .collect();
        nearby.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
        let failed = state
            .streams
            .values()
            .any(|s| matches!(s.status, StreamStatus::Failed(_)));
        let icon = if !live.is_empty() {
            IconState::Live
        } else if failed || !state.receiver.incoming.is_empty() {
            IconState::Attention
        } else {
            IconState::Idle
        };
        let general = state.settings.clone().unwrap_or_default().general;
        Self {
            live,
            nearby: nearby.into_iter().map(|(_, id, name)| (id, name)).collect(),
            discovery_paused: state.network.discovery_paused,
            icon,
            hotkeys: (general.hotkey_cast, general.hotkey_stop),
        }
    }

    /// The tooltip: what the icon stands for right now.
    #[must_use]
    pub fn tooltip(&self) -> String {
        match self.live.as_slice() {
            [] => "ferricast".to_owned(),
            [(_, name)] => format!("ferricast · Casting to {name}"),
            many => format!("ferricast · {} live", many.len()),
        }
    }

    /// Build the native menu.
    #[must_use]
    pub fn menu(&self) -> Menu {
        let menu = Menu::new();
        let mut items: Vec<Box<dyn freya::tray::menu::IsMenuItem>> = vec![
            Box::new(label("ferricast")),
            Box::new(PredefinedMenuItem::separator()),
        ];
        if !self.live.is_empty() {
            items.push(Box::new(label("CURRENT")));
            items.extend(self.live.iter().map(|(id, name)| {
                Box::new(IconMenuItem::with_id(
                    MenuAction::Stop(*id).id(),
                    escape(&format!("Stop casting to {name}")),
                    true,
                    super::icon::stop_glyph(),
                    None,
                )) as Box<dyn freya::tray::menu::IsMenuItem>
            }));
            items.push(Box::new(PredefinedMenuItem::separator()));
        }
        items.push(Box::new(label("NEARBY")));
        if self.nearby.is_empty() {
            items.push(Box::new(label(if self.discovery_paused {
                "Discovery paused"
            } else {
                "Searching…"
            })));
        }
        let (inline, rest) = self.nearby.split_at(self.nearby.len().min(NEARBY_INLINE));
        items.extend(inline.iter().map(|(id, name)| {
            Box::new(item(MenuAction::Cast(*id), name)) as Box<dyn freya::tray::menu::IsMenuItem>
        }));
        if !rest.is_empty() {
            let more = Submenu::with_id("more", "More…", true);
            for (id, name) in rest {
                append(&more, &item(MenuAction::Cast(*id), name));
            }
            items.push(Box::new(more));
        }
        items.push(Box::new(PredefinedMenuItem::separator()));
        items.push(Box::new(item(MenuAction::Open, "Open ferricast…")));
        items.push(Box::new(item(
            MenuAction::Discovery,
            if self.discovery_paused {
                "Resume discovery"
            } else {
                "Pause discovery"
            },
        )));
        items.push(Box::new(item(MenuAction::Settings, "Settings…")));
        items.push(Box::new(PredefinedMenuItem::separator()));
        items.push(Box::new(item(MenuAction::Quit, "Quit")));
        for entry in &items {
            if let Err(e) = menu.append(entry.as_ref()) {
                tracing::warn!(%e, "tray menu item");
            }
        }
        menu
    }
}

/// What a menu entry does. Encoded in the item id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Stop(Uuid),
    Cast(Uuid),
    Open,
    Discovery,
    Settings,
    Quit,
}

impl MenuAction {
    fn id(self) -> String {
        match self {
            Self::Stop(id) => format!("stop:{id}"),
            Self::Cast(id) => format!("cast:{id}"),
            Self::Open => "open".to_owned(),
            Self::Discovery => "discovery".to_owned(),
            Self::Settings => "settings".to_owned(),
            Self::Quit => "quit".to_owned(),
        }
    }

    #[must_use]
    pub fn parse(id: &MenuId) -> Option<Self> {
        match id.0.as_str() {
            "open" => Some(Self::Open),
            "discovery" => Some(Self::Discovery),
            "settings" => Some(Self::Settings),
            "quit" => Some(Self::Quit),
            other => {
                let (kind, uuid) = other.split_once(':')?;
                let uuid = uuid.parse().ok()?;
                match kind {
                    "stop" => Some(Self::Stop(uuid)),
                    "cast" => Some(Self::Cast(uuid)),
                    _ => None,
                }
            }
        }
    }
}

/// A disabled entry used as a header.
fn label(text: &str) -> MenuItem {
    MenuItem::new(escape(text), false, None)
}

fn item(action: MenuAction, text: &str) -> MenuItem {
    MenuItem::with_id(action.id(), escape(text), true, None)
}

fn append(submenu: &Submenu, entry: &MenuItem) {
    if let Err(e) = submenu.append(entry) {
        tracing::warn!(%e, "tray submenu item");
    }
}

/// Menus read `&` as a mnemonic marker; device names show it literally.
fn escape(text: &str) -> String {
    text.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_through_menu_ids() {
        let id = Uuid::new_v4();
        for action in [
            MenuAction::Stop(id),
            MenuAction::Cast(id),
            MenuAction::Open,
            MenuAction::Discovery,
            MenuAction::Settings,
            MenuAction::Quit,
        ] {
            assert_eq!(MenuAction::parse(&MenuId(action.id())), Some(action));
        }
        assert_eq!(MenuAction::parse(&MenuId("more".to_owned())), None);
    }

    #[test]
    fn idle_state_has_the_neutral_icon_and_default_hotkeys() {
        let model = TrayModel::from_state(&AppState::default());
        assert_eq!(model.icon, IconState::Idle);
        assert!(model.live.is_empty());
        assert_eq!(model.hotkeys.0, crate::config::DEFAULT_HOTKEY_CAST);
        assert_eq!(model.hotkeys.1, crate::config::DEFAULT_HOTKEY_STOP);
        assert_eq!(model.tooltip(), "ferricast");
    }

    #[test]
    fn ampersands_survive_mnemonic_parsing() {
        assert_eq!(escape("Tom & Jerry"), "Tom && Jerry");
    }
}
