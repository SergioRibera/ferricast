//! What the reception screen shows while it waits: the gallery (G), a
//! photo after another with the clock, or the clock alone (H).

use std::path::PathBuf;
use std::time::Duration;

use freya::animation::{AnimNum, Ease, use_animation};
use freya::elements::image::ImageHandle;
use freya::prelude::*;
use freya::radio::use_radio;

use super::tv::{self, Tv, label};
use super::veil;
use crate::config::{DateFormat, Reception, TimeFormat, Waiting};
use crate::gallery::luma::{Bounds, LumaMap};
use crate::gallery::{MediaKind, picture};
use crate::state::{AppChannel, AppState};

/// Size pictures are decoded at: covers a 1440p screen, sharp on 1080p.
const DECODE: (f32, f32) = (2560., 1440.);
/// The cross-fade between two pictures.
const FADE_MS: u64 = 1200;

/// One picture of the slideshow.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slide {
    path: PathBuf,
    /// `Salar de Uyuni · Wallpapers`.
    credit: String,
}

/// The waiting screen the settings ask for, filling its parent.
#[derive(Clone, Copy, PartialEq)]
pub struct Ambient {
    pub tv: Tv,
}

impl Component for Ambient {
    fn render(&self) -> impl IntoElement {
        let settings = use_radio::<AppState, AppChannel>(AppChannel::Settings);
        let gallery = use_radio::<AppState, AppChannel>(AppChannel::Gallery);
        let receiver = use_radio::<AppState, AppChannel>(AppChannel::Receiver);
        let host = receiver.read().receiver.host.clone();
        let (reception, amoled) = settings
            .read()
            .settings
            .as_ref()
            .map(|s| (s.reception.clone(), s.receiver.amoled))
            .unwrap_or_default();
        let slides: Vec<Slide> = if reception.waiting == Waiting::Gallery {
            gallery
                .read()
                .gallery
                .playlist(&reception.sources)
                .into_iter()
                .filter(|(item, _)| item.kind == MediaKind::Photo)
                .map(|(item, source)| Slide {
                    path: item.path.clone(),
                    credit: if item.title.is_empty() {
                        source.to_owned()
                    } else {
                        format!("{} · {source}", item.title)
                    },
                })
                .collect()
        } else {
            Vec::new()
        };
        if slides.is_empty() {
            // True black belongs to the clock alone.
            ClockView {
                tv: self.tv,
                host,
                time: reception.time_format,
                true_black: amoled && reception.waiting == Waiting::Clock,
            }
            .into_element()
        } else {
            let order = slide_order(slides.len(), reception.shuffle);
            let show = Slideshow {
                tv: self.tv,
                host,
                slides,
                order,
                reception,
            };
            // A new list or new timing starts the show over.
            rect()
                .expanded()
                .key(show.signature())
                .child(show)
                .into_element()
        }
    }
}

/// [`Ambient`] sized by the space it fills, for surfaces without a
/// screen of their own (behind the live window's silent card).
#[derive(Clone, Copy, PartialEq)]
pub struct AmbientFill;

impl Component for AmbientFill {
    fn render(&self) -> impl IntoElement {
        let (tv, on_sized) = super::tv::use_tv();
        rect().expanded().on_sized(on_sized).child(Ambient { tv })
    }
}

/// The order slides play in: as listed, or shuffled.
fn slide_order(len: usize, shuffle: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    if shuffle {
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9_7F4A_7C15, |d| {
                u64::from(d.subsec_nanos()) ^ d.as_secs().rotate_left(32)
            })
            | 1;
        // Fisher-Yates over xorshift64: variety, not cryptography.
        for i in (1..len).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the remainder is below `i + 1`, a usize"
            )]
            let j = (seed % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
    }
    order
}

/// The time (and date) now, re-read every second.
fn use_clock(time: TimeFormat, date: DateFormat) -> (String, Option<String>) {
    let read = move || {
        let now = chrono::Local::now();
        (time.format(&now), date.format(&now))
    };
    let mut shown = use_state(read);
    use_hook(move || {
        spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                shown.set_if_modified(read());
            }
        });
    });
    // Subscribed to the tick; formats changed in Settings show at once.
    let _ = shown.read();
    read()
}

/// H: a big clock on a dark screen, the name and "Ready to cast" under it.
#[derive(Clone, PartialEq)]
struct ClockView {
    tv: Tv,
    host: String,
    time: TimeFormat,
    true_black: bool,
}

impl Component for ClockView {
    fn render(&self) -> impl IntoElement {
        let (time, _) = use_clock(self.time, DateFormat::Hidden);
        let tv = self.tv;
        rect()
            .expanded()
            .background(Color::from(if self.true_black {
                tv::TRUE_BLACK
            } else {
                tv::CANVAS
            }))
            .center()
            .child(
                rect()
                    .cross_align(Alignment::Center)
                    .child(label(tv, time, 120., tv::TEXT))
                    .child(
                        rect()
                            .margin(Gaps::new(tv.px(26.), 0., 0., 0.))
                            .child(label(tv, self.host.clone(), 30., tv::TEXT)),
                    )
                    .child(
                        rect()
                            .margin(Gaps::new(tv.px(10.), 0., 0., 0.))
                            .child(label(tv, "Ready to cast", 18., tv::MUTED)),
                    ),
            )
    }
}

/// G: photos full screen, cross-fading, with the clock and the name.
#[derive(Clone, PartialEq)]
struct Slideshow {
    tv: Tv,
    host: String,
    slides: Vec<Slide>,
    order: Vec<usize>,
    reception: Reception,
}

impl Slideshow {
    /// What restarts the show: the slides and the timing.
    fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.slides.hash(&mut hasher);
        self.reception.interval.duration().hash(&mut hasher);
        self.reception.shuffle.hash(&mut hasher);
        hasher.finish()
    }
}

/// A decoded picture and how bright each part of it is.
#[derive(Clone, PartialEq)]
struct Picture {
    image: ImageHandle,
    luma: std::rc::Rc<LumaMap>,
}

/// The picture on screen and the one fading out under it.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    front: Option<(Picture, String)>,
    back: Option<Picture>,
}

/// A block of text over the photos, wherever the layout puts it: it
/// measures itself and gets the veil the pictures under it need.
struct Block {
    bounds: State<Option<Bounds>>,
}

impl Block {
    fn new() -> Self {
        Self {
            bounds: use_state(|| None),
        }
    }

    /// Wrap `content`, the block's text, whose dimmest colour is `text`.
    fn wrap(
        &self,
        content: Rect,
        text: crate::theme::Rgb,
        tv: Tv,
        shown: &Shown,
        opacity: f32,
    ) -> Rect {
        let mut bounds = self.bounds;
        let measured = *bounds.read();
        let veil = measured.map(|b| {
            let alpha = veil::needed(
                b,
                tv.size(),
                text,
                shown.front.as_ref().map(|(p, _)| &*p.luma),
                shown.back.as_ref().map(|p| &*p.luma),
                opacity,
            );
            veil::veil(b.width, b.height, alpha)
        });
        rect()
            .on_sized(move |e: Event<SizedEventData>| {
                let area = e.area;
                bounds.set_if_modified(Some(Bounds {
                    x: area.min_x(),
                    y: area.min_y(),
                    width: area.width(),
                    height: area.height(),
                }));
            })
            .text_shadow(TextShadow {
                color: Color::BLACK.with_a(90),
                offset: (0., 1.),
                blur_sigma: 2.,
            })
            .maybe_child(veil)
            .child(content)
    }
}

impl Component for Slideshow {
    #[expect(
        clippy::too_many_lines,
        reason = "the show's layers read bottom to top: photos, scrim, clock, name, credit"
    )]
    fn render(&self) -> impl IntoElement {
        let tv = self.tv;
        let reduced = use_radio::<AppState, AppChannel>(AppChannel::Theme)
            .read()
            .reduced_motion;
        let mut shown = use_state(Shown::default);
        let mut fade = use_animation(move |_| AnimNum::new(0., 1.).time(FADE_MS).ease(Ease::InOut));
        let (time, date) = use_clock(self.reception.time_format, self.reception.date_format);

        let slides = self.slides.clone();
        let order = self.order.clone();
        let interval = self.reception.interval.duration();
        use_hook(move || {
            spawn(async move {
                for &index in order.iter().cycle() {
                    let Some(slide) = slides.get(index).cloned() else {
                        break;
                    };
                    let path = slide.path.clone();
                    let loaded =
                        tokio::task::spawn_blocking(move || picture::load_measured(&path, DECODE))
                            .await
                            .ok()
                            .flatten();
                    let Some((image, luma)) = loaded else {
                        // Unreadable: skip it without waiting a turn.
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    };
                    {
                        let mut next = shown.write();
                        next.back = next.front.take().map(|(picture, _)| picture);
                        next.front = Some((
                            Picture {
                                image,
                                luma: std::rc::Rc::new(luma),
                            },
                            slide.credit,
                        ));
                    }
                    if reduced {
                        fade.finish();
                    } else {
                        fade.start();
                    }
                    if slides.len() == 1 {
                        break;
                    }
                    tokio::time::sleep(interval).await;
                }
            });
        });

        let clock_block = Block::new();
        let name_block = Block::new();
        let credit_block = Block::new();
        let opacity = fade.read().value();
        let current = shown.read().clone();
        let credit = current.front.as_ref().map(|(_, c)| c.clone());
        let photo = |handle: ImageHandle| {
            image(handle)
                .width(Size::fill())
                .height(Size::fill())
                .aspect_ratio(AspectRatio::Max)
                .image_cover(ImageCover::Center)
        };
        let layer = || {
            rect()
                .position(Position::new_absolute().top(0.).left(0.))
                .width(Size::fill())
                .height(Size::fill())
        };
        let (mx, my) = (tv.margin_x(), tv.margin_y());
        rect()
            .expanded()
            .background(Color::from(tv::TRUE_BLACK))
            .overflow(Overflow::Clip)
            // Both layers always exist, so the text over them keeps its place
            // in the tree while pictures come and go.
            .child(layer().maybe_child(current.back.as_ref().map(|p| photo(p.image.clone()))))
            .child(
                layer()
                    .opacity(opacity)
                    .maybe_child(current.front.as_ref().map(|(p, _)| photo(p.image.clone()))),
            )
            .maybe_child(self.reception.show_clock.then(|| {
                rect()
                    .position(Position::new_absolute().top(my).right(mx))
                    .child(
                        clock_block.wrap(
                            rect()
                                .cross_align(Alignment::End)
                                .child(rect().child(label(tv, time, 40., tv::TEXT)))
                                .child(
                                    rect().margin(Gaps::new(tv.px(6.), 0., 0., 0.)).child(label(
                                        tv,
                                        date.unwrap_or_default(),
                                        15.,
                                        tv::ON_PHOTO,
                                    )),
                                ),
                            tv::ON_PHOTO,
                            tv,
                            &current,
                            opacity,
                        ),
                    )
            }))
            .child(
                rect()
                    .position(Position::new_absolute().bottom(my).left(mx))
                    .child(
                        name_block.wrap(
                            rect()
                                .child(rect().child(label(tv, self.host.clone(), 36., tv::TEXT)))
                                .child(
                                    rect().margin(Gaps::new(tv.px(6.), 0., 0., 0.)).child(label(
                                        tv,
                                        "Ready to cast",
                                        18.,
                                        tv::ON_PHOTO,
                                    )),
                                ),
                            tv::ON_PHOTO,
                            tv,
                            &current,
                            opacity,
                        ),
                    ),
            )
            .child(
                rect()
                    .position(Position::new_absolute().bottom(my).right(mx))
                    .max_width(Size::percent(45.))
                    .child(credit_block.wrap(
                        rect().child(label(tv, credit.unwrap_or_default(), 13., tv::ON_PHOTO)),
                        tv::ON_PHOTO,
                        tv,
                        &current,
                        opacity,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffled_order_plays_every_slide_once() {
        let mut order = slide_order(50, true);
        order.sort_unstable();
        assert_eq!(order, (0..50).collect::<Vec<_>>());
        assert_eq!(slide_order(3, false), [0, 1, 2]);
        assert!(slide_order(0, true).is_empty());
    }
}
