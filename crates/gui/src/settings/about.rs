//! About tab — version, build identity, D-Bus service name, direct links
//! for diagnostics and updates.
//!
//! The "Check for updates" action opens the repository's releases page
//! in the system browser; it does not pull or install a new version
//! itself (that lives behind the per-OS packager).

use freya::prelude::*;

use super::{Loaded, NoticeLevel, WindowState, notify, palette_rgb};
use crate::theme::Palette;

#[derive(Clone, PartialEq)]
pub(crate) struct Tab {
    pub state: State<WindowState>,
    pub palette: Palette,
    pub loaded: Loaded,
}

impl Component for Tab {
    fn render(&self) -> impl IntoElement {
        render(&self.palette, self.state, &self.loaded)
    }
}

const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_URL: &str = "https://github.com/SergioRibera/ferricast/releases";
const ISSUES_URL: &str = "https://github.com/SergioRibera/ferricast/issues/new/choose";
const DBUS_SERVICE: &str = "rs.sergioribera.ferricast";

pub(crate) fn render(p: &Palette, state: State<WindowState>, _loaded: &Loaded) -> Rect {
    rect()
        .vertical()
        .spacing(24.)
        .child(version_group(p))
        .child(actions_group(p, state))
}

fn version_group(p: &Palette) -> Rect {
    super::general::card(
        p,
        "ferricast",
        "The binary that runs this window.",
        rect()
            .vertical()
            .spacing(6.)
            .child(
                label()
                    .text(format!("Version {VERSION}"))
                    .font_size(14.)
                    .color(palette_rgb(p.fg_default)),
            )
            .child(
                label()
                    .text(format!("D-Bus service (Linux): {DBUS_SERVICE}"))
                    .font_size(12.)
                    .color(palette_rgb(p.fg_muted)),
            )
            .child(
                label()
                    .text(format!(
                        "Target: {}-{}",
                        std::env::consts::ARCH,
                        std::env::consts::OS
                    ))
                    .font_size(12.)
                    .color(palette_rgb(p.fg_muted)),
            ),
    )
}

fn actions_group(p: &Palette, state: State<WindowState>) -> Rect {
    super::general::card(
        p,
        "Actions",
        "Open the project page, report a problem, check for a new release.",
        rect()
            .vertical()
            .spacing(10.)
            .child(action_row(
                p,
                state,
                "Check for updates",
                "Opens the release page in your browser — the installer picks the matching file.",
                RELEASES_URL,
            ))
            .child(action_row(
                p,
                state,
                "Report an issue",
                "Opens the issue form on GitHub.",
                ISSUES_URL,
            )),
    )
}

fn action_row(p: &Palette, state: State<WindowState>, title: &str, blurb: &str, url: &'static str) -> Rect {
    let title = title.to_owned();
    let blurb = blurb.to_owned();
    rect()
        .width(Size::fill())
        .horizontal()
        .cross_align(Alignment::center())
        .content(Content::Flex)
        .child(
            rect()
                .vertical()
                .spacing(4.)
                .child(
                    label()
                        .text(title.clone())
                        .font_size(13.)
                        .color(palette_rgb(p.fg_default)),
                )
                .child(
                    label()
                        .text(blurb)
                        .font_size(11.)
                        .color(palette_rgb(p.fg_muted)),
                ),
        )
        .child(rect().width(Size::flex(1.)))
        .child(
            rect()
                .padding(Gaps::new(8., 14., 8., 14.))
                .corner_radius(6.)
                .background(palette_rgb(p.accent))
                .on_press(move |_| open_url(state, url, &title))
                .child(
                    label()
                        .text("Open")
                        .font_size(12.)
                        .color(palette_rgb(p.fg_on_accent)),
                ),
        )
}

fn open_url(state: State<WindowState>, url: &str, label: &str) {
    match launch_browser(url) {
        Ok(()) => tracing::debug!(url, "opened in browser"),
        Err(err) => {
            tracing::warn!(url, %err, "could not open url");
            notify(
                state,
                NoticeLevel::Error,
                format!("Could not open {label}: {err}"),
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn launch_browser(url: &str) -> Result<(), std::io::Error> {
    std::process::Command::new("xdg-open").arg(url).status()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_browser(url: &str) -> Result<(), std::io::Error> {
    std::process::Command::new("open").arg(url).status()?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn launch_browser(url: &str) -> Result<(), std::io::Error> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .status()?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn launch_browser(_url: &str) -> Result<(), std::io::Error> {
    Err(std::io::Error::other("no browser launcher for this platform"))
}
