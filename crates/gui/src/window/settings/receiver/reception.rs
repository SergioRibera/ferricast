//! Settings · Receiver › Reception screen, Gallery options, Clock and
//! When someone casts.

use std::borrow::Cow;

use freya::prelude::*;

use super::gallery::Sources;
use super::source_dialog::Editing;
use super::{section_title, toggle_row, update, update_reception};
use crate::config::{self, DateFormat, Interval, TimeFormat, Waiting};
use crate::services::Services;
use crate::theme::{Palette, size};
use crate::ui::{Button, ButtonKind, Segmented, Select, Toggle, text, use_palette};

/// The monitor options: the primary one, every connected one, and the
/// chosen one when it is not connected now.
fn monitor_options(
    names: &[String],
    chosen: Option<&str>,
) -> Vec<(Option<String>, Cow<'static, str>)> {
    let mut options: Vec<(Option<String>, Cow<'static, str>)> =
        vec![(None, "Primary monitor".into())];
    options.extend(names.iter().enumerate().map(|(i, name)| {
        (
            Some(name.clone()),
            format!("Monitor {} · {name}", i + 1).into(),
        )
    }));
    if let Some(chosen) = chosen
        && !names.iter().any(|n| n == chosen)
    {
        options.push((
            Some(chosen.to_owned()),
            format!("{chosen} · not connected").into(),
        ));
    }
    options
}

/// A settings row: label and hint on the left, `control` on the right.
fn control_row(
    p: &Palette,
    label: &'static str,
    hint: Option<&'static str>,
    control: impl IntoElement,
) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(52.))
        .padding(Gaps::new(8., 14., 0., 0.))
        .horizontal()
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(4.)
                .child(text(label, size::BODY, p.fg_default))
                .maybe_child(hint.map(|hint| text(hint, size::CAPTION, p.fg_muted))),
        )
        .child(control)
}

/// Every section after Receive from.
#[derive(Clone, PartialEq)]
pub struct ReceptionSections {
    pub receiver: config::Receiver,
    pub reception: config::Reception,
    pub editing: State<Option<Editing>>,
}

impl Component for ReceptionSections {
    #[expect(
        clippy::too_many_lines,
        reason = "four settings sections read top to bottom like the page"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let monitors = use_future(|| async { crate::receiver::monitor_names().await });
        let names = monitors.read().ok().cloned().unwrap_or_default();
        let r = &self.reception;
        let now = chrono::Local::now();
        let clock_only = r.waiting == Waiting::Clock;

        let reception = rect()
            .width(Size::fill())
            .child(section_title(&p, "Reception screen"))
            .child(rect().margin(Gaps::new(0., 0., 8., 0.)).child(text(
                "A screen that waits for casts, like a TV at rest.",
                size::CAPTION,
                p.fg_muted,
            )))
            .child(control_row(
                &p,
                "Show on",
                Some("Where the reception screen opens."),
                Select::new(
                    monitor_options(&names, r.monitor.as_deref()),
                    r.monitor.clone(),
                    |monitor| {
                        crate::receiver::move_screen(&Services::get().station, monitor.clone());
                    update_reception(|r| r.monitor = monitor);
                    },
                )
                .width(260.),
            ))
            .child(toggle_row(
                &p,
                "Open when ferricast starts",
                "Also when it starts minimized to the tray.",
                Toggle::new(r.open_at_start)
                    .on_change(|on| update_reception(|r| r.open_at_start = on)),
            ))
            .child(control_row(
                &p,
                "While waiting",
                None,
                Segmented::new(
                    vec![
                        (Waiting::Gallery, "Gallery".into()),
                        (Waiting::Clock, "Clock".into()),
                    ],
                    r.waiting,
                    |waiting| update_reception(|r| r.waiting = waiting),
                )
                .stretch()
                .width(Size::px(220.))
                .height(32.)
                .font_size(size::BODY),
            ))
            .child(
                rect().margin(Gaps::new(8., 0., 0., 0.)).child(
                    Button::new("Open the reception screen")
                        .kind(ButtonKind::Quiet)
                        .size(Size::px(220.), 32.)
                        .on_press(|()| Services::get().open_receiver_screen()),
                ),
            );

        let gallery = rect()
            .width(Size::fill())
            .child(section_title(&p, "Gallery"))
            .child(Sources {
                sources: r.sources.clone(),
                editing: self.editing,
            })
            .child(rect().height(Size::px(12.)))
            .child(control_row(
                &p,
                "Change every",
                None,
                Select::new(
                    Interval::ALL
                        .iter()
                        .map(|i| (*i, i.label().into()))
                        .collect(),
                    r.interval,
                    |interval| update_reception(|r| r.interval = interval),
                )
                .width(200.),
            ))
            .child(toggle_row(
                &p,
                "Show the clock",
                "The time and date over the photos.",
                Toggle::new(r.show_clock).on_change(|on| update_reception(|r| r.show_clock = on)),
            ))
            .child(toggle_row(
                &p,
                "Shuffle",
                "Photos in a new order each time.",
                Toggle::new(r.shuffle).on_change(|on| update_reception(|r| r.shuffle = on)),
            ))
            .child(toggle_row(
                &p,
                "Play video sound",
                "Videos are not supported yet.",
                Toggle::new(false).enabled(false),
            ));

        let clock = rect()
            .width(Size::fill())
            .child(section_title(&p, "Clock"))
            .child(control_row(
                &p,
                "Time",
                Some("How the clock shows the hour."),
                Select::new(
                    TimeFormat::ALL
                        .iter()
                        .map(|f| (*f, f.label().into()))
                        .collect(),
                    r.time_format,
                    |format| update_reception(|r| r.time_format = format),
                )
                .width(260.),
            ))
            .child(control_row(
                &p,
                "Date",
                None,
                Select::new(
                    DateFormat::ALL
                        .iter()
                        .map(|f| (*f, f.label(&now).into()))
                        .collect(),
                    r.date_format,
                    |format| update_reception(|r| r.date_format = format),
                )
                .width(260.),
            ))
            .child(toggle_row(
                &p,
                "True black",
                "For OLED screens · only with While waiting: Clock.",
                Toggle::new(self.receiver.amoled && clock_only)
                    .enabled(clock_only)
                    .on_change(|on| update(|r| r.amoled = on)),
            ));

        let casting = rect()
            .width(Size::fill())
            .child(section_title(&p, "When someone casts"))
            .child(toggle_row(
                &p,
                "Accept automatically",
                "Off asks first on the reception screen and rejects after 15 s.",
                // The stored setting asks the opposite question.
                Toggle::new(!self.receiver.confirm_incoming).on_change(|on| {
                    update(|r| r.confirm_incoming = !on);
                    Services::get().set_confirm_incoming(!on);
                }),
            ));

        rect()
            .width(Size::fill())
            .child(reception)
            .child(gallery)
            .child(clock)
            .child(casting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_monitor_stays_selectable() {
        let names = vec!["DELL U2720Q".to_owned(), "LG 27UL850".to_owned()];
        let labels: Vec<_> = monitor_options(&names, Some("Old TV"))
            .into_iter()
            .map(|(_, label)| label.into_owned())
            .collect();
        assert_eq!(
            labels,
            [
                "Primary monitor",
                "Monitor 1 · DELL U2720Q",
                "Monitor 2 · LG 27UL850",
                "Old TV · not connected"
            ]
        );
        assert_eq!(monitor_options(&names, Some("LG 27UL850")).len(), 3);
    }
}
