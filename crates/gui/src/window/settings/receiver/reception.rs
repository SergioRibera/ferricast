//! Settings · Receiver › Reception screen, Gallery options, Clock and
//! When someone casts. What the screen shows is edited on the screen.

use std::borrow::Cow;

use freya::prelude::*;

use super::gallery::Sources;
use super::source_dialog::Editing;
use super::{section_title, toggle_row, update, update_reception};
use crate::config::{self, CacheKeep, CacheSize, Interval, Waiting};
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

/// `Using 430 MB`: how much the gallery's downloads take.
fn usage_line(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    const GB: u64 = 1_000 * MB;
    if bytes >= GB {
        // One decimal: 1.2 GB.
        let tenths = bytes.saturating_add(GB / 20) / (GB / 10);
        format!("Using {}.{} GB", tenths / 10, tenths % 10)
    } else {
        format!("Using {} MB", bytes.saturating_add(MB / 2) / MB)
    }
}

/// A settings row: label and hint on the left, `control` on the right.
fn control_row(
    p: &Palette,
    label: &'static str,
    hint: Option<Cow<'static, str>>,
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
                Some("Where the reception screen opens.".into()),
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
                rect()
                    .margin(Gaps::new(14., 0., 0., 0.))
                    .horizontal()
                    .cross_align(Alignment::Center)
                    .spacing(16.)
                    .child(
                        Button::new("Edit the reception screen")
                            .kind(ButtonKind::Primary)
                            .size(Size::px(230.), 36.)
                            .on_press(|()| Services::get().edit_reception_screen()),
                    )
                    .child(text(
                        "Move, restyle, remove or add what it shows, on the screen itself. Also E on the screen.",
                        size::LABEL,
                        p.fg_muted,
                    )),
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
                "Shuffle",
                "Photos in a new order each time.",
                Toggle::new(r.shuffle).on_change(|on| update_reception(|r| r.shuffle = on)),
            ))
            .child(toggle_row(
                &p,
                "Play video sound",
                "Gallery videos play muted when off.",
                Toggle::new(r.video_sound).on_change(|on| update_reception(|r| r.video_sound = on)),
            ))
            .child(Downloads {
                size: r.cache_size,
                keep: r.cache_keep,
            });

        let clock = rect()
            .width(Size::fill())
            .child(section_title(&p, "Clock"))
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

/// Where online pictures are kept: how much space, for how long, what
/// they take now, and a way to free it.
#[derive(Clone, PartialEq)]
struct Downloads {
    size: CacheSize,
    keep: CacheKeep,
}

impl Component for Downloads {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut usage = use_state(|| None::<u64>);
        use_hook(move || {
            spawn(async move { usage.set(Some(crate::gallery::cache_usage().await)) });
        });
        let hint: Cow<'static, str> = match *usage.read() {
            Some(bytes) => usage_line(bytes).into(),
            None => "Online pictures kept on this computer.".into(),
        };
        rect()
            .width(Size::fill())
            .child(control_row(
                &p,
                "Downloads up to",
                Some(hint),
                Select::new(
                    CacheSize::ALL
                        .iter()
                        .map(|s| (*s, s.label().into()))
                        .collect(),
                    self.size,
                    |size| update_reception(|r| r.cache_size = size),
                )
                .width(200.),
            ))
            .child(control_row(
                &p,
                "Remove unused after",
                None,
                Select::new(
                    CacheKeep::ALL
                        .iter()
                        .map(|k| (*k, k.label().into()))
                        .collect(),
                    self.keep,
                    |keep| update_reception(|r| r.cache_keep = keep),
                )
                .width(200.),
            ))
            .child(
                rect().margin(Gaps::new(8., 0., 0., 0.)).child(
                    Button::new("Clear downloads")
                        .size(Size::px(160.), 32.)
                        .on_press(move |()| {
                            spawn(async move {
                                usage.set(Some(crate::gallery::clear_cache().await));
                            });
                        }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_reads_in_megabytes_then_gigabytes() {
        assert_eq!(usage_line(0), "Using 0 MB");
        assert_eq!(usage_line(430_400_000), "Using 430 MB");
        assert_eq!(usage_line(1_240_000_000), "Using 1.2 GB");
        assert_eq!(usage_line(5_000_000_000), "Using 5.0 GB");
    }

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
