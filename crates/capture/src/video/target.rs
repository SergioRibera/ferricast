//! Which source and backend a ferricast capture asks the plugin for.

use ferricast_core::{CaptureSource, FerricastError, Result, WindowIdentifier};
use istmo_screen_capture::{
    AutoPreference, AutoSelect, BackendId, BackendSelection, PickerOptions, Source, SourceCapture,
    SourceKind, SourceSelector,
};
use tracing::warn;

/// The environment variable that pins the capture backend
/// (`wlr-screencopy`, `ext-image-copy`, `x11`, `portal`, `wgc`, `dxgi`,
/// `gdi`, `sck`; `wayland-direct`
/// and `pipewire` are the older names of the Wayland and portal paths).
pub const BACKEND_ENV_VAR: &str = "FERRICAST_CAPTURE";

/// The kind of desktop session capture runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Session {
    Wayland,
    /// X11, or no desktop session ferricast can tell.
    Other,
}

impl Session {
    /// The session of this process: Wayland when `WAYLAND_DISPLAY` is set
    /// or `XDG_SESSION_TYPE` says so.
    pub(crate) fn current() -> Self {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"));
        if wayland { Self::Wayland } else { Self::Other }
    }
}

/// What to open: a source on a backend, or a picker of one backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// Captured without asking the user.
    Direct {
        source: SourceSelector,
        backend: BackendSelection,
    },
    /// The user picks a source of `kind` in `backend`'s dialog.
    Picker {
        kind: SourceKind,
        backend: BackendId,
    },
}

impl Target {
    /// The target for `source`, resolved against `listed` (the sources of
    /// its kind the plugin lists here), with the backend `pinned` by
    /// [`BACKEND_ENV_VAR`] when set.
    ///
    /// No monitor named means the user picks one in the portal dialog on
    /// Wayland (where the compositor, not ferricast, knows which screen
    /// the user means), and the primary monitor elsewhere or with a
    /// pinned backend.
    ///
    /// # Errors
    /// A monitor id that names no listed monitor.
    pub(crate) fn resolve(
        source: &CaptureSource,
        listed: &[Source],
        pinned: Option<BackendSelection>,
        session: Session,
    ) -> Result<Self> {
        let ask = pinned.is_none() && session == Session::Wayland;
        let backend = pinned.unwrap_or_else(default_backend);
        if backend == BackendSelection::Fixed(BackendId::LinuxPortal) {
            let kind = match source {
                CaptureSource::FullScreen { .. } => SourceKind::Monitor,
                CaptureSource::Window { .. } => SourceKind::Window,
            };
            return Ok(Self::portal(kind));
        }
        match source {
            CaptureSource::FullScreen { monitor: None } if ask => {
                Ok(Self::portal(SourceKind::Monitor))
            }
            CaptureSource::FullScreen { monitor: None } => Ok(Self::Direct {
                source: SourceSelector::PrimaryMonitor,
                backend,
            }),
            CaptureSource::FullScreen { monitor: Some(id) } => {
                let monitor = listed
                    .iter()
                    .filter(|s| s.kind == SourceKind::Monitor)
                    .find(|s| names(s, id))
                    .ok_or_else(|| {
                        let known: Vec<&str> = listed
                            .iter()
                            .filter(|s| s.kind == SourceKind::Monitor)
                            .map(|s| s.connector.as_deref().unwrap_or(&s.id.value))
                            .collect();
                        FerricastError::Capture(format!(
                            "capture: no monitor {id:?} (monitors here: {known:?})"
                        ))
                    })?;
                Ok(Self::Direct {
                    source: SourceSelector::Id(monitor.id.clone()),
                    backend,
                })
            }
            CaptureSource::Window { identifier: None } if cfg!(target_os = "linux") => {
                Ok(Self::portal(SourceKind::Window))
            }
            CaptureSource::Window { identifier: None } => Err(FerricastError::Capture(
                "capture: name the window to capture (there is no window picker here)".into(),
            )),
            CaptureSource::Window {
                identifier: Some(identifier),
            } => {
                let window = listed
                    .iter()
                    .filter(|s| s.kind == SourceKind::Window)
                    .find(|s| identifies(identifier, s))
                    .ok_or_else(|| {
                        FerricastError::Capture(format!("capture: no window {identifier:?} here"))
                    })?;
                Ok(match &window.capture {
                    SourceCapture::ById => Self::Direct {
                        source: SourceSelector::Id(window.id.clone()),
                        backend,
                    },
                    // Listed from the compositor's window list only: the
                    // picker of a backend that can capture it.
                    SourceCapture::PickerOnly(backends) => Self::Picker {
                        kind: SourceKind::Window,
                        backend: backends.first().copied().unwrap_or(BackendId::LinuxPortal),
                    },
                })
            }
        }
    }

    /// The xdg-desktop-portal dialog for a `kind`.
    pub(crate) const fn portal(kind: SourceKind) -> Self {
        Self::Picker {
            kind,
            backend: BackendId::LinuxPortal,
        }
    }

    /// The selector and backend this target opens with.
    pub(crate) fn selection(&self) -> (SourceSelector, BackendSelection) {
        match self {
            Self::Direct { source, backend } => (source.clone(), backend.clone()),
            Self::Picker { kind, backend } => (
                SourceSelector::Picker(PickerOptions {
                    kinds: vec![*kind],
                    multiple: false,
                }),
                BackendSelection::Fixed(*backend),
            ),
        }
    }

    pub(crate) const fn is_picker(&self) -> bool {
        matches!(self, Self::Picker { .. })
    }

    /// Whether a failure to open this target goes on to the portal
    /// dialog: only for a direct capture the user did not pin to a
    /// backend (a pinned backend's failure is the answer).
    pub(crate) const fn falls_back_to_portal(&self, pinned: bool) -> bool {
        cfg!(target_os = "linux") && !pinned && !self.is_picker()
    }
}

/// The backends tried when none is pinned. The Windows and macOS backends
/// stay out of the plugin's `Auto` until they have passed on real
/// hardware, so they are named: on Windows WGC (zero-copy textures, every
/// source), then DXGI (monitors, one copy), then GDI (CPU); on macOS
/// `ScreenCaptureKit`.
pub(crate) fn default_backend() -> BackendSelection {
    if cfg!(target_os = "windows") {
        BackendSelection::Ordered(vec![
            BackendId::WindowsWgc,
            BackendId::WindowsDxgi,
            BackendId::WindowsGdi,
        ])
    } else if cfg!(target_os = "macos") {
        BackendSelection::Fixed(BackendId::MacosSck)
    } else {
        BackendSelection::Auto(AutoSelect {
            prefer: AutoPreference::ZeroCopy,
            exclude: Vec::new(),
        })
    }
}

/// Whether `identifier` names the window `source`. A source id names it
/// exactly; a title names the first window with that title.
fn identifies(identifier: &WindowIdentifier, source: &Source) -> bool {
    match identifier {
        WindowIdentifier::Source(id) => source.id.value == *id,
        // X11 lists windows as `window:0x…`.
        WindowIdentifier::Id(xid) => {
            source.id.value == xid.to_string() || source.id.value == format!("window:{xid:#x}")
        }
        WindowIdentifier::Title(title) => source.name == *title,
    }
}

/// Whether `id` (a ferricast monitor id: the connector, the plugin's id
/// or the name) names `source`.
fn names(source: &Source, id: &str) -> bool {
    source.id.value == id || source.connector.as_deref() == Some(id) || source.name == id
}

/// The backend [`BACKEND_ENV_VAR`] pins, if any.
pub(crate) fn pinned_backend() -> Option<BackendSelection> {
    let value = std::env::var(BACKEND_ENV_VAR).ok()?;
    let fixed = |id| Some(BackendSelection::Fixed(id));
    match value.as_str() {
        "" => None,
        "wayland-direct" | "wayland" => Some(BackendSelection::Ordered(vec![
            BackendId::LinuxExtImageCopy,
            BackendId::LinuxWlrScreencopy,
        ])),
        "wlr-screencopy" => fixed(BackendId::LinuxWlrScreencopy),
        "ext-image-copy" => fixed(BackendId::LinuxExtImageCopy),
        "x11" => fixed(BackendId::LinuxX11),
        "pipewire" | "portal" => fixed(BackendId::LinuxPortal),
        "wgc" => fixed(BackendId::WindowsWgc),
        "dxgi" => fixed(BackendId::WindowsDxgi),
        "gdi" => fixed(BackendId::WindowsGdi),
        "sck" | "screencapturekit" => fixed(BackendId::MacosSck),
        other => {
            warn!(
                "{BACKEND_ENV_VAR}={other:?} names no capture backend \
                 (wlr-screencopy, ext-image-copy, x11, portal, wgc, dxgi, gdi, sck); choosing automatically"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use istmo_screen_capture::SourceId;

    use super::*;

    fn monitor(value: &str, connector: &str) -> Source {
        let mut source = Source::new(
            SourceId::new(BackendId::LinuxWlrScreencopy, value),
            SourceKind::Monitor,
            "Some Panel",
        );
        source.connector = Some(connector.into());
        source
    }

    fn window(value: &str, title: &str, capture: SourceCapture) -> Source {
        let mut source = Source::new(
            SourceId::new(BackendId::LinuxWlrScreencopy, value),
            SourceKind::Window,
            title,
        );
        source.capture = capture;
        source
    }

    fn auto() -> BackendSelection {
        default_backend()
    }

    #[test]
    fn a_monitor_is_found_by_connector_or_id() {
        let listed = [monitor("17", "DP-3"), monitor("18", "HDMI-A-1")];
        for id in ["HDMI-A-1", "18"] {
            let target = Target::resolve(
                &CaptureSource::FullScreen {
                    monitor: Some(id.into()),
                },
                &listed,
                None,
                Session::Other,
            )
            .unwrap();
            assert_eq!(
                target,
                Target::Direct {
                    source: SourceSelector::Id(listed[1].id.clone()),
                    backend: auto(),
                }
            );
        }
    }

    #[test]
    fn an_unknown_monitor_is_an_error_naming_the_known_ones() {
        let error = Target::resolve(
            &CaptureSource::FullScreen {
                monitor: Some("DP-9".into()),
            },
            &[monitor("17", "DP-3")],
            None,
            Session::Other,
        )
        .unwrap_err();
        assert!(error.to_string().contains("DP-3"), "{error}");
    }

    #[test]
    fn no_monitor_is_the_primary_one_off_wayland() {
        let screen = CaptureSource::FullScreen { monitor: None };
        let target = Target::resolve(&screen, &[], None, Session::Other).unwrap();
        assert!(!target.is_picker());
        assert_eq!(target.selection().0, SourceSelector::PrimaryMonitor);
    }

    #[test]
    fn no_monitor_on_wayland_asks_through_the_portal() {
        let screen = CaptureSource::FullScreen { monitor: None };
        let target = Target::resolve(&screen, &[], None, Session::Wayland).unwrap();
        assert_eq!(target, Target::portal(SourceKind::Monitor));
        // A pinned backend never opens a dialog it was not asked for.
        let pinned = Some(BackendSelection::Fixed(BackendId::LinuxWlrScreencopy));
        let target = Target::resolve(&screen, &[], pinned, Session::Wayland).unwrap();
        assert_eq!(target.selection().0, SourceSelector::PrimaryMonitor);
    }

    // The portal and the toplevel-list pickers exist on Linux only.
    #[cfg(target_os = "linux")]
    #[test]
    fn windows_listed_only_go_through_their_picker() {
        let listed = [
            window(
                "a",
                "Editor",
                SourceCapture::PickerOnly(vec![BackendId::LinuxPortal]),
            ),
            window("42", "Term", SourceCapture::ById),
        ];
        let by_title = Target::resolve(
            &CaptureSource::Window {
                identifier: Some(WindowIdentifier::Title("Editor".into())),
            },
            &listed,
            None,
            Session::Other,
        )
        .unwrap();
        assert_eq!(by_title, Target::portal(SourceKind::Window));
        let by_id = Target::resolve(
            &CaptureSource::Window {
                identifier: Some(WindowIdentifier::Id(42)),
            },
            &listed,
            None,
            Session::Other,
        )
        .unwrap();
        assert_eq!(
            by_id.selection().0,
            SourceSelector::Id(listed[1].id.clone())
        );
        let unnamed = Target::resolve(
            &CaptureSource::Window { identifier: None },
            &listed,
            None,
            Session::Other,
        )
        .unwrap();
        assert_eq!(unnamed, Target::portal(SourceKind::Window));
    }

    fn by_identifier(identifier: WindowIdentifier, listed: &[Source]) -> Result<Target> {
        Target::resolve(
            &CaptureSource::Window {
                identifier: Some(identifier),
            },
            listed,
            None,
            Session::Other,
        )
    }

    #[test]
    fn a_window_is_found_by_its_listed_id_among_same_title_windows() {
        let listed = [
            window("toplevel:1", "Terminal", SourceCapture::ById),
            window("toplevel:2", "Terminal", SourceCapture::ById),
        ];
        let target = by_identifier(WindowIdentifier::Source("toplevel:2".into()), &listed).unwrap();
        assert_eq!(
            target.selection().0,
            SourceSelector::Id(listed[1].id.clone())
        );
        // A title alone is the explicit fallback: the first match.
        let target = by_identifier(WindowIdentifier::Title("Terminal".into()), &listed).unwrap();
        assert_eq!(
            target.selection().0,
            SourceSelector::Id(listed[0].id.clone())
        );
    }

    #[test]
    fn an_xid_names_an_x11_window() {
        let listed = [window("window:0x2a00007", "xterm", SourceCapture::ById)];
        let target = by_identifier(WindowIdentifier::Id(0x2a0_0007), &listed).unwrap();
        assert_eq!(
            target.selection().0,
            SourceSelector::Id(listed[0].id.clone())
        );
    }

    #[test]
    fn an_unknown_window_is_an_error_not_a_dialog() {
        let listed = [window("toplevel:1", "Terminal", SourceCapture::ById)];
        assert!(by_identifier(WindowIdentifier::Source("toplevel:9".into()), &listed).is_err());
        assert!(by_identifier(WindowIdentifier::Title("Gone".into()), &listed).is_err());
    }

    // The portal and the toplevel-list pickers exist on Linux only.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_an_unpinned_direct_capture_falls_back_to_the_portal() {
        let direct = Target::Direct {
            source: SourceSelector::PrimaryMonitor,
            backend: auto(),
        };
        assert!(direct.falls_back_to_portal(false));
        assert!(!direct.falls_back_to_portal(true));
        assert!(!Target::portal(SourceKind::Window).falls_back_to_portal(false));
    }

    #[test]
    fn a_pinned_portal_always_asks() {
        let target = Target::resolve(
            &CaptureSource::FullScreen {
                monitor: Some("DP-3".into()),
            },
            &[monitor("17", "DP-3")],
            Some(BackendSelection::Fixed(BackendId::LinuxPortal)),
            Session::Other,
        )
        .unwrap();
        assert_eq!(target, Target::portal(SourceKind::Monitor));
    }
}
