//! Settings · About: version, licence and the support actions.

use std::borrow::Cow;

use freya::clipboard::Clipboard;
use freya::prelude::*;
use freya::radio::use_radio;

use crate::log_file;
use crate::state::{AppChannel, AppState};
use crate::theme::{Rgb, radius, size};
use crate::ui::{mono, stroke, text, use_interaction, use_palette};

mod diagnostics;
mod update;

use update::UpdateStatus;

/// Where issues are filed.
const ISSUES_URL: &str = "https://github.com/SergioRibera/ferricast/issues/new";

/// The licence of what this build contains: the fairplay crate is only
/// linked with the `airplay` feature.
const LICENCE: &str = if cfg!(feature = "airplay") {
    "GPL-3.0-or-later · includes ferricast-fairplay (GPL-3.0-or-later)"
} else {
    "GPL-3.0-or-later"
};

/// The commit this binary was built from (`build.rs`).
const COMMIT: &str = match option_env!("FERRICAST_GIT_COMMIT") {
    Some(commit) => commit,
    None => "unknown",
};

/// Open a URL or folder with the desktop's handler, without waiting for it.
///
/// # Errors
/// No handler could be launched; the message says what failed to open.
pub(super) fn open_external(target: &str) -> Result<(), String> {
    open::that_detached(target).map_err(|e| format!("Cannot open {target}: {e}"))
}

/// Build facts for the diagnostics bundle.
fn build_facts() -> String {
    format!(
        "ferricast {} · commit {}\nos: {} {}\nlicence: {LICENCE}\n",
        env!("CARGO_PKG_VERSION"),
        COMMIT,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// The second line of an action row: its description, or what the last
/// press did.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Idle,
    Busy(String),
    Done(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
pub struct AboutTab;

impl Component for AboutTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let mut log_outcome = use_state(|| Outcome::Idle);
        let diagnostics_outcome = use_state(|| Outcome::Idle);
        let mut issue_outcome = use_state(|| Outcome::Idle);
        let mut update_outcome = use_state(|| Outcome::Idle);
        let release_url = use_state(|| None::<String>);

        let open_logs = move |()| {
            let outcome = match log_file::active().and_then(std::path::Path::parent) {
                None => Outcome::Failed(
                    "File logging is off for this process (FERRICAST_TRACE_LOG is empty)."
                        .to_owned(),
                ),
                Some(dir) => match open_external(&dir.to_string_lossy()) {
                    Ok(()) => Outcome::Done(format!("Opened {}", dir.display())),
                    Err(e) => Outcome::Failed(e),
                },
            };
            log_outcome.set(outcome);
        };
        let copy_diagnostics = move |()| {
            let current = settings.read().settings.clone();
            write_diagnostics(current, diagnostics_outcome);
        };
        let report_issue = move |()| {
            issue_outcome.set(match open_external(ISSUES_URL) {
                Ok(()) => Outcome::Idle,
                Err(e) => Outcome::Failed(e),
            });
        };
        let check_update = move |()| {
            if matches!(*update_outcome.read(), Outcome::Busy(_)) {
                return;
            }
            // A found release: the second press opens its page.
            if let Some(url) = release_url.read().clone() {
                if let Err(e) = open_external(&url) {
                    update_outcome.set(Outcome::Failed(e));
                }
                return;
            }
            check_for_update(update_outcome, release_url);
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(16., 0., 24., 0.))
            .child(text("ferricast", size::DISPLAY, p.fg_default))
            .child(rect().margin(Gaps::new(8., 0., 0., 0.)).child(mono(
                format!("version {} · commit {}", env!("CARGO_PKG_VERSION"), COMMIT),
                size::LABEL,
                p.fg_muted,
            )))
            .child(rect().margin(Gaps::new(9., 0., 0., 0.)).child(text(
                LICENCE,
                size::LABEL,
                p.fg_muted,
            )))
            .child(
                rect()
                    .margin(Gaps::new(33., 0., 0., 0.))
                    .spacing(10.)
                    .child(ActionRow::new(
                        "Open log folder",
                        "Local logs for this session",
                        log_outcome.read().clone(),
                        open_logs,
                    ))
                    .child(ActionRow::new(
                        "Copy diagnostics",
                        "Zips settings + last 500 log lines · no video data",
                        diagnostics_outcome.read().clone(),
                        copy_diagnostics,
                    ))
                    .child(ActionRow::new(
                        "Report an issue",
                        "Opens github.com/SergioRibera/ferricast/issues in your browser",
                        issue_outcome.read().clone(),
                        report_issue,
                    ))
                    .child(ActionRow::new(
                        "Check for update",
                        "Checks once, never phones home otherwise",
                        update_outcome.read().clone(),
                        check_update,
                    )),
            )
    }
}

/// Write the diagnostics zip off the UI thread, copy its path and reveal
/// its folder.
fn write_diagnostics(settings: Option<crate::config::Settings>, mut outcome: State<Outcome>) {
    if matches!(*outcome.read(), Outcome::Busy(_)) {
        return;
    }
    outcome.set(Outcome::Busy("Writing the bundle…".to_owned()));
    spawn(async move {
        let written = tokio::task::spawn_blocking(move || {
            diagnostics::write_bundle(settings.as_ref(), &build_facts()).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        outcome.set(match written {
            Ok(path) => {
                let shown = path.display().to_string();
                Clipboard::set_text_deferred(shown.clone());
                if let Some(dir) = path.parent()
                    && let Err(e) = open_external(&dir.to_string_lossy())
                {
                    tracing::warn!("reveal diagnostics: {e}");
                }
                Outcome::Done(format!("Saved {shown} · path copied"))
            }
            Err(e) => Outcome::Failed(format!("Diagnostics not written: {e}")),
        });
    });
}

/// One request to the releases API; a newer release is kept so the next
/// press opens it.
fn check_for_update(mut outcome: State<Outcome>, mut release_url: State<Option<String>>) {
    outcome.set(Outcome::Busy("Checking GitHub releases…".to_owned()));
    spawn(async move {
        let checked = tokio::spawn(update::check())
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()));
        outcome.set(match checked {
            Ok(UpdateStatus::UpToDate { latest }) => {
                Outcome::Done(format!("Up to date · latest release is {latest}"))
            }
            Ok(UpdateStatus::NoRelease) => Outcome::Done("No release is published yet".to_owned()),
            Ok(UpdateStatus::Available { version, url }) => {
                release_url.set(Some(url));
                Outcome::Done(format!(
                    "{version} is out · press again to open the release"
                ))
            }
            Err(e) => Outcome::Failed(e),
        });
    });
}

/// A 60 px action row: title, description (or outcome) and `↗`.
#[derive(Clone, PartialEq)]
struct ActionRow {
    title: &'static str,
    description: &'static str,
    outcome: Outcome,
    on_press: EventHandler<()>,
}

impl ActionRow {
    fn new(
        title: &'static str,
        description: &'static str,
        outcome: Outcome,
        on_press: impl FnMut(()) + 'static,
    ) -> Self {
        Self {
            title,
            description,
            outcome,
            on_press: EventHandler::new(on_press),
        }
    }
}

impl Component for ActionRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let interaction = use_interaction();
        let (line, color): (Cow<'static, str>, Rgb) = match &self.outcome {
            Outcome::Idle => (self.description.into(), p.fg_muted),
            Outcome::Busy(text) | Outcome::Done(text) => (text.clone().into(), p.fg_muted),
            Outcome::Failed(text) => (text.clone().into(), p.signal_error),
        };
        let el = rect()
            .width(Size::fill())
            .height(Size::px(60.))
            .corner_radius(radius::ROW)
            .background(Color::from(if interaction.hovered() {
                p.bg_canvas
            } else {
                p.bg_surface
            }))
            .border(if interaction.keyboard_focused() {
                stroke(p.focus_ring, 2.)
            } else {
                stroke(p.border, p.card_stroke)
            })
            .padding(Gaps::new(0., 24., 0., 24.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(4.)
                    .child(text(self.title, size::BODY_LG, p.fg_default))
                    .child(text(line, size::CAPTION, color)),
            )
            .child(text("↗", size::BODY_LG, p.fg_muted));
        interaction.attach(
            el,
            true,
            AccessibilityRole::Link,
            Some(self.on_press.clone()),
        )
    }
}
