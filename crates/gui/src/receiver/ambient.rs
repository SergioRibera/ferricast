//! What the reception screen shows while it waits: the gallery (G), a
//! photo after another, or the clock (H), each with the elements of its
//! layout over it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use freya::animation::{AnimNum, Ease, use_animation};
use freya::elements::image::ImageHandle;
use freya::prelude::*;
use freya::radio::use_radio;

use super::editor::EditorState;
use super::tv::{self, Tv};
use super::veil;
use crate::config::Waiting;
use crate::config::layout::{self, Edge, Layout, Values};
use crate::gallery::luma::{Bounds, LumaMap};
use crate::gallery::{MediaKind, picture};
use crate::state::{AppChannel, AppState};

/// Size pictures are decoded at: covers a 1440p screen, sharp on 1080p.
const DECODE: (f32, f32) = (2560., 1440.);
/// The cross-fade between two pictures.
const FADE_MS: u64 = 1200;
/// Layers between an element's place and the pictures under it: more
/// than the pictures nest, so its veil never shares a layer with them.
const OVER_PHOTOS: i16 = 4;

/// One picture of the slideshow.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slide {
    path: PathBuf,
    /// `Salar de Uyuni · Wallpapers`.
    credit: String,
}

/// The reception screen's editor and where its elements were laid out.
#[derive(Clone, Copy, PartialEq)]
pub struct Stage {
    pub editor: State<Option<EditorState>>,
    pub bounds: State<HashMap<u32, Bounds>>,
}

/// The waiting screen the settings ask for (or the editor shows),
/// filling its parent.
#[derive(Clone, Copy, PartialEq)]
pub struct Ambient {
    pub tv: Tv,
    pub stage: Option<Stage>,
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
        let editing = self.stage.and_then(|stage| {
            stage
                .editor
                .read()
                .as_ref()
                .map(|e| (e.mode, e.draft.clone()))
        });
        let (mode, gallery_layout, clock_layout) = match &editing {
            Some((mode, draft)) => (*mode, draft.gallery.clone(), draft.clock.clone()),
            None => (
                reception.waiting,
                reception.gallery_layout.clone(),
                reception.clock_layout.clone(),
            ),
        };
        let slides: Vec<Slide> = if mode == Waiting::Gallery {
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
        let scene = Scene {
            tv: self.tv,
            host,
            editing: editing.is_some(),
            bounds: self.stage.map(|s| s.bounds),
        };
        if slides.is_empty() {
            // Without photos the gallery waits as the clock does, unless
            // its own layout is being edited.
            let layout = if editing.is_some() && mode == Waiting::Gallery {
                gallery_layout
            } else {
                clock_layout
            };
            // True black belongs to the clock alone.
            let true_black = amoled && mode == Waiting::Clock;
            Still {
                scene,
                layout,
                background: if true_black {
                    tv::TRUE_BLACK
                } else {
                    tv::CANVAS
                },
            }
            .into_element()
        } else {
            let order = slide_order(slides.len(), reception.shuffle);
            let show = Slideshow {
                scene,
                slides,
                order,
                interval: reception.interval.duration(),
                layout: gallery_layout,
            };
            // A new list or new timing starts the show over.
            rect()
                .expanded()
                .key(show.signature(reception.shuffle))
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
        rect()
            .expanded()
            .on_sized(on_sized)
            .child(Ambient { tv, stage: None })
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

/// The time now, re-read whenever the minute changes.
fn use_now() -> chrono::DateTime<chrono::Local> {
    let minute = || chrono::Local::now().format("%Y%m%d%H%M").to_string();
    let mut shown = use_state(minute);
    use_hook(move || {
        spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                shown.set_if_modified(minute());
            }
        });
    });
    // Subscribed to the minute.
    let _ = shown.read();
    chrono::Local::now()
}

/// What every element of a screen needs besides itself.
#[derive(Clone, PartialEq)]
struct Scene {
    tv: Tv,
    host: String,
    /// Empty elements show their content instead, dimmed.
    editing: bool,
    /// Where to report each element's box.
    bounds: Option<State<HashMap<u32, Bounds>>>,
}

impl Scene {
    /// The elements of `layout`, over `photo` when there is one.
    fn elements(
        &self,
        layout: &Layout,
        credit: &str,
        photo: Option<&Photo>,
    ) -> impl Iterator<Item = Element> {
        let now = chrono::Local::now();
        let values = Values {
            name: &self.host,
            credit,
            now: &now,
        };
        let items: Vec<Element> = layout
            .elements
            .iter()
            .map(|element| {
                let shown = element.render(&values);
                let placeholder = shown.trim().is_empty() && self.editing;
                ElementView {
                    tv: self.tv,
                    text: if placeholder {
                        element.content.clone()
                    } else {
                        shown
                    },
                    placeholder,
                    element: element.clone(),
                    photo: photo.cloned(),
                    report: self.bounds,
                }
                .into_element()
            })
            .collect();
        items.into_iter()
    }
}

/// H, or the gallery with nothing to show: the elements on a dark screen.
#[derive(Clone, PartialEq)]
struct Still {
    scene: Scene,
    layout: Layout,
    background: crate::theme::Rgb,
}

impl Component for Still {
    fn render(&self) -> impl IntoElement {
        let _ = use_now();
        rect()
            .expanded()
            .background(Color::from(self.background))
            .children(self.scene.elements(&self.layout, "", None))
    }
}

/// G: photos full screen, cross-fading, the elements over them.
#[derive(Clone, PartialEq)]
struct Slideshow {
    scene: Scene,
    slides: Vec<Slide>,
    order: Vec<usize>,
    interval: Duration,
    layout: Layout,
}

impl Slideshow {
    /// What restarts the show: the slides and the timing.
    fn signature(&self, shuffle: bool) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.slides.hash(&mut hasher);
        self.interval.hash(&mut hasher);
        shuffle.hash(&mut hasher);
        hasher.finish()
    }
}

/// A decoded picture and how bright each part of it is.
#[derive(Clone, PartialEq)]
struct Picture {
    image: ImageHandle,
    luma: Rc<LumaMap>,
}

/// The picture on screen and the one fading out under it.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    front: Option<(Picture, String)>,
    back: Option<Picture>,
}

/// How bright the pictures under the elements are, for their veils.
#[derive(Clone, PartialEq)]
struct Photo {
    front: Option<Rc<LumaMap>>,
    back: Option<Rc<LumaMap>>,
    /// How far the front picture has faded in.
    opacity: f32,
}

impl Component for Slideshow {
    fn render(&self) -> impl IntoElement {
        let reduced = use_radio::<AppState, AppChannel>(AppChannel::Theme)
            .read()
            .reduced_motion;
        let mut shown = use_state(Shown::default);
        let mut fade = use_animation(move |_| AnimNum::new(0., 1.).time(FADE_MS).ease(Ease::InOut));
        let _ = use_now();

        let slides = self.slides.clone();
        let order = self.order.clone();
        let interval = self.interval;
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
                                luma: Rc::new(luma),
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

        let opacity = fade.read().value();
        let current = shown.read().clone();
        let credit = current
            .front
            .as_ref()
            .map(|(_, c)| c.clone())
            .unwrap_or_default();
        let photo = Photo {
            front: current.front.as_ref().map(|(p, _)| p.luma.clone()),
            back: current.back.as_ref().map(|p| p.luma.clone()),
            opacity,
        };
        let picture = |handle: ImageHandle| {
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
        rect()
            .expanded()
            .background(Color::from(tv::TRUE_BLACK))
            .overflow(Overflow::Clip)
            // Both layers always exist, so the text over them keeps its place
            // in the tree while pictures come and go. The incoming picture
            // paints over the outgoing one, the text over both.
            .child(layer().maybe_child(current.back.as_ref().map(|p| picture(p.image.clone()))))
            .child(
                layer().layer(1).opacity(opacity).maybe_child(
                    current
                        .front
                        .as_ref()
                        .map(|(p, _)| picture(p.image.clone())),
                ),
            )
            .children(self.scene.elements(&self.layout, &credit, Some(&photo)))
    }
}

/// The padding before and after a pinned point at `at` along a
/// `length`, for a child aligned to `edge`.
fn pin(edge: Edge, at: f32, length: f32) -> (f32, f32) {
    match edge {
        Edge::Start => (at.max(0.), 0.),
        Edge::End => (0., (length - at).max(0.)),
        Edge::Middle => {
            let shift = at - length / 2.;
            if shift > 0. {
                (2. * shift, 0.)
            } else {
                (0., -2. * shift)
            }
        }
    }
}

const fn alignment(edge: Edge) -> Alignment {
    match edge {
        Edge::Start => Alignment::Start,
        Edge::Middle => Alignment::Center,
        Edge::End => Alignment::End,
    }
}

/// One element of a layout, placed on the screen: it measures itself
/// and, over a photo, gets the veil the pictures under it need.
#[derive(Clone, PartialEq)]
struct ElementView {
    tv: Tv,
    element: layout::Element,
    text: String,
    placeholder: bool,
    photo: Option<Photo>,
    report: Option<State<HashMap<u32, Bounds>>>,
}

impl Component for ElementView {
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.element.id)
    }

    fn render(&self) -> impl IntoElement {
        let mut own = use_state(|| None::<Bounds>);
        let tv = self.tv;
        let element = &self.element;
        let screen = tv.size();
        let (px, py) = element.placement.point(screen);
        let across = element.align.edge();
        let (_, down) = element.placement.anchor.edges();
        let (left, right) = pin(across, px, screen.0);
        let (top, bottom) = pin(down, py, screen.1);
        let opacity = if self.placeholder {
            element.opacity * 0.45
        } else {
            element.opacity
        };
        let veil = self
            .photo
            .as_ref()
            .filter(|_| element.keep_readable)
            .and_then(|photo| {
                let bounds = (*own.read())?;
                let alpha = veil::needed(
                    bounds,
                    screen,
                    element.colour.rgb(),
                    photo.front.as_deref(),
                    photo.back.as_deref(),
                    photo.opacity,
                ) * opacity.min(1.);
                Some(veil::veil(bounds.width, bounds.height, alpha))
            });
        let id = element.id;
        let report = self.report;
        let block = rect()
            .on_sized(move |e: Event<SizedEventData>| {
                let area = e.area;
                let bounds = Bounds {
                    x: area.min_x(),
                    y: area.min_y(),
                    width: area.width(),
                    height: area.height(),
                };
                own.set_if_modified(Some(bounds));
                if let Some(mut report) = report
                    && report.peek().get(&id) != Some(&bounds)
                {
                    report.write().insert(id, bounds);
                }
            })
            .maybe(self.photo.is_some(), |r| {
                r.text_shadow(TextShadow {
                    color: Color::BLACK.with_a(90),
                    offset: (0., 1.),
                    blur_sigma: 2.,
                })
            })
            .maybe_child(veil)
            // One line: the block's own place does the aligning. The text
            // sits a level over its veil.
            .child(
                crate::ui::styled_text(
                    self.text.clone(),
                    &element.font,
                    tv.text(element.size),
                    element.weight,
                    element.colour.faded(opacity),
                )
                .layer(1),
            );
        rect()
            .position(Position::new_absolute().top(0.).left(0.))
            .layer(OVER_PHOTOS)
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(top, right, bottom, left))
            .main_align(alignment(down))
            .cross_align(alignment(across))
            .child(block)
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

    #[test]
    fn a_pinned_point_becomes_padding_on_the_right_side() {
        assert_eq!(pin(Edge::Start, 60., 1200.), (60., 0.));
        assert_eq!(pin(Edge::End, 1140., 1200.), (0., 60.));
        // A middle pin 100 px right of centre: 200 px before, so the
        // centre of what is left is 100 px right.
        assert_eq!(pin(Edge::Middle, 700., 1200.), (200., 0.));
        assert_eq!(pin(Edge::Middle, 550., 1200.), (0., 100.));
    }
}
