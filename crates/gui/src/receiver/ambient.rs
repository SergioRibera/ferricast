//! What the reception screen shows while it waits: the gallery (G), a
//! photo or a video after another, or the clock (H), each with the
//! elements of its layout over it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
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
use crate::gallery::video::{self, Playback, Turn};
use crate::gallery::{MediaKind, Orientation, picture};
use crate::receiver_window::{Fit, VideoRenderer};
use crate::state::{AppChannel, AppState};

/// The cross-fade between two pictures.
const FADE_MS: u64 = 1200;
/// Layers between an element's place and the pictures under it: more
/// than the pictures nest, so its veil never shares a layer with them.
const OVER_PHOTOS: i16 = 8;
/// The pause before trying the next item when one cannot be shown.
const SKIP: Duration = Duration::from_millis(200);

/// One photo or video of the slideshow.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slide {
    path: PathBuf,
    kind: MediaKind,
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
        let (host, live) = {
            let receiver = receiver.read();
            (
                receiver.receiver.host.clone(),
                !receiver.receiver.live.is_empty(),
            )
        };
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
                // A cast covers the screen and plays its own sound: videos
                // wait until it ends instead of decoding under it.
                .filter(|(item, _)| match item.kind {
                    MediaKind::Photo => true,
                    MediaKind::Video => !live,
                })
                .map(|(item, source)| Slide {
                    path: item.path.clone(),
                    kind: item.kind,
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
        // Collections draw pictures turned like the screen.
        let (width, height) = self.tv.size();
        if width > 0. && height > 0. {
            crate::gallery::turn(Orientation::of(width, height));
        }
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
            let show = Slideshow {
                scene,
                slides,
                shuffle: reception.shuffle,
                interval: reception.interval.duration(),
                sound: reception.video_sound,
                layout: gallery_layout,
            };
            // New timing or a turned screen starts the show over; slides
            // coming and going join it on its next round.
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

/// The slideshow's turns over its slides as they are now.
struct Round {
    slides: Rc<RefCell<Vec<Slide>>>,
    /// What is left of this round, the next slide last.
    left: Vec<Slide>,
}

impl Round {
    const fn new(slides: Rc<RefCell<Vec<Slide>>>) -> Self {
        Self {
            slides,
            left: Vec::new(),
        }
    }

    /// The next slide to show and how many there are now, skipping those
    /// gone since the round began; once it is over, a new round over the
    /// slides as they are now.
    fn next(&mut self, shuffle: bool) -> Option<(Slide, usize)> {
        let slides = self.slides.borrow();
        loop {
            if self.left.is_empty() {
                self.left = slide_order(slides.len(), shuffle)
                    .into_iter()
                    .rev()
                    .filter_map(|index| slides.get(index).cloned())
                    .collect();
            }
            let slide = self.left.pop()?;
            if slides.contains(&slide) {
                return Some((slide, slides.len()));
            }
        }
    }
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

/// G: photos and videos full screen, cross-fading, the elements over
/// them.
#[derive(Clone, PartialEq)]
struct Slideshow {
    scene: Scene,
    slides: Vec<Slide>,
    shuffle: bool,
    interval: Duration,
    /// Videos play with their sound.
    sound: bool,
    layout: Layout,
}

impl Slideshow {
    /// What restarts the show: the timing, the order, the sound and which
    /// way up the screen is (pictures are made for its shape).
    fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.interval.hash(&mut hasher);
        self.sound.hash(&mut hasher);
        self.shuffle.hash(&mut hasher);
        let (width, height) = self.scene.tv.size();
        (height > width).hash(&mut hasher);
        hasher.finish()
    }
}

/// What fills the screen: a decoded photo, or the pictures of a video.
#[derive(Clone)]
enum Visual {
    Still(ImageHandle),
    /// Numbered per playback, so a new video is a new view.
    Moving(u64, Arc<video::Screen>),
}

impl PartialEq for Visual {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Still(a), Self::Still(b)) => a == b,
            (Self::Moving(a, _), Self::Moving(b, _)) => a == b,
            (Self::Still(_), Self::Moving(..)) | (Self::Moving(..), Self::Still(_)) => false,
        }
    }
}

impl Visual {
    /// Whether this shows playback number `serial`.
    const fn is_playback(&self, serial: u64) -> bool {
        matches!(self, Self::Moving(s, _) if *s == serial)
    }

    fn view(&self) -> Element {
        match self {
            Self::Still(handle) => image(handle.clone())
                .width(Size::fill())
                .height(Size::fill())
                .aspect_ratio(AspectRatio::Max)
                .image_cover(ImageCover::Center)
                .into_element(),
            Self::Moving(serial, screen) => rect()
                .width(Size::fill())
                .height(Size::fill())
                .key(*serial)
                .child(VideoView {
                    screen: screen.clone(),
                })
                .into_element(),
        }
    }
}

/// What is on screen and how bright each part of it is (unknown when a
/// video's picture could not be measured).
#[derive(Clone, PartialEq)]
struct Picture {
    visual: Visual,
    luma: Option<Rc<LumaMap>>,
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
    #[expect(clippy::too_many_lines, reason = "the show's loop is one task")]
    fn render(&self) -> impl IntoElement {
        let reduced = use_radio::<AppState, AppChannel>(AppChannel::Theme)
            .read()
            .reduced_motion;
        let mut shown = use_state(Shown::default);
        let mut fade = use_animation(move |_| AnimNum::new(0., 1.).time(FADE_MS).ease(Ease::InOut));
        let _ = use_now();

        // The slides as they are now, read on every turn.
        let live = use_hook(|| Rc::new(RefCell::new(Vec::<Slide>::new())));
        live.borrow_mut().clone_from(&self.slides);
        let screen = use_hook(|| Rc::new(std::cell::Cell::new((0., 0.))));
        screen.set(self.scene.tv.size());
        let shuffle = self.shuffle;
        let interval = self.interval;
        let sound = self.sound;
        use_hook(move || {
            spawn(async move {
                let mut present = move |picture: Picture, credit: String| {
                    {
                        let mut next = shown.write();
                        next.back = next.front.take().map(|(picture, _)| picture);
                        next.front = Some((picture, credit));
                    }
                    if reduced {
                        fade.finish();
                    } else {
                        fade.start();
                    }
                };
                let mut playbacks = 0_u64;
                // Items in a row that could not be shown, or did not suit
                // the screen.
                let mut failed = 0;
                let mut skipped = 0;
                let mut round = Round::new(live.clone());
                // Without slides the screen shows its still instead.
                while let Some((slide, count)) = round.next(shuffle) {
                    let alone = count == 1;
                    if failed >= count {
                        // Nothing plays: try again a turn later, not in a loop.
                        failed = 0;
                        tokio::time::sleep(interval).await;
                    }
                    // A download turned the other way than the screen
                    // (drawn before it turned) gives way to one that fits:
                    // its collection draws another in its place.
                    if slide.kind == MediaKind::Photo
                        && skipped < count
                        && crate::gallery::is_download(&slide.path)
                        && !suits(slide.path.clone(), screen.get()).await
                    {
                        skipped += 1;
                        crate::gallery::shown(slide.path.clone());
                        continue;
                    }
                    skipped = 0;
                    let shown_it = match slide.kind {
                        MediaKind::Photo => {
                            match load_photo(slide.path.clone(), screen.get()).await {
                                Some(photo) => {
                                    present(photo, slide.credit.clone());
                                    true
                                }
                                None => false,
                            }
                        }
                        MediaKind::Video => {
                            playbacks += 1;
                            let turn = Turn { interval, alone };
                            let playback = Playback::start(slide.path.clone(), turn, sound);
                            play_video(playback, playbacks, &slide.credit, shown, &mut present)
                                .await
                        }
                    };
                    if !shown_it {
                        // Unplayable: skip it without waiting a turn.
                        failed += 1;
                        tokio::time::sleep(SKIP).await;
                        continue;
                    }
                    failed = 0;
                    crate::gallery::shown(slide.path.clone());
                    match slide.kind {
                        // The only photo stays until others come.
                        MediaKind::Photo if alone => {
                            while *live.borrow() == std::slice::from_ref(&slide) {
                                tokio::time::sleep(interval).await;
                            }
                        }
                        MediaKind::Photo => tokio::time::sleep(interval).await,
                        // A video's turn is its playing time.
                        MediaKind::Video => {}
                    }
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
            front: current.front.as_ref().and_then(|(p, _)| p.luma.clone()),
            back: current.back.as_ref().and_then(|p| p.luma.clone()),
            opacity,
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
            .child(layer().maybe_child(current.back.as_ref().map(|p| p.visual.view())))
            .child(
                layer()
                    .layer(1)
                    .opacity(opacity)
                    .maybe_child(current.front.as_ref().map(|(p, _)| p.visual.view())),
            )
            .children(self.scene.elements(&self.layout, &credit, Some(&photo)))
    }
}

/// Whether the photo at `path` suits a `screen` without being framed;
/// one that cannot be read suits it (it fails later, as any other).
async fn suits(path: PathBuf, screen: (f32, f32)) -> bool {
    tokio::task::spawn_blocking(move || {
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| picture::dimensions(&bytes))
            .is_none_or(|(w, h)| {
                #[expect(clippy::cast_precision_loss, reason = "picture sizes fit an f32")]
                let natural = (w as f32, h as f32);
                picture::kept(natural, screen) >= picture::MIN_KEPT
            })
    })
    .await
    .unwrap_or(true)
}

/// The photo at `path` made for a `screen`, decoded and measured off the
/// UI thread; `None` when it cannot be read.
async fn load_photo(path: PathBuf, screen: (f32, f32)) -> Option<Picture> {
    let (image, luma) =
        tokio::task::spawn_blocking(move || picture::load_for_screen(&path, screen))
            .await
            .ok()
            .flatten()?;
    Some(Picture {
        visual: Visual::Still(image),
        luma: Some(Rc::new(luma)),
    })
}

/// Shows `playback`, number `serial`, through `present` once its first
/// picture is up and keeps its veils measured until its turn is over.
/// Whether it showed at all.
async fn play_video(
    mut playback: Playback,
    serial: u64,
    credit: &str,
    mut shown: State<Shown>,
    present: &mut impl FnMut(Picture, String),
) -> bool {
    let mut started = false;
    while let Some(event) = playback.next().await {
        match event {
            video::Event::Started(luma) => {
                started = true;
                present(
                    Picture {
                        visual: Visual::Moving(serial, playback.screen()),
                        luma: luma.map(Rc::new),
                    },
                    credit.to_owned(),
                );
            }
            video::Event::Measured(luma) => {
                let mut now = shown.write();
                if let Some((front, _)) = now.front.as_mut()
                    && front.visual.is_playback(serial)
                {
                    front.luma = Some(Rc::new(luma));
                }
            }
            video::Event::Finished => break,
        }
    }
    // Dropping the playback stops its decoder; its last picture stays
    // until the next item covers it.
    started
}

/// A video's pictures, covering the view: drawn again for each new
/// picture its playback leaves, and only then.
#[derive(Clone)]
struct VideoView {
    screen: Arc<video::Screen>,
}

impl PartialEq for VideoView {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.screen, &other.screen)
    }
}

impl Component for VideoView {
    fn render(&self) -> impl IntoElement {
        let mut pictures = use_state(|| 0_u64);
        let renderer =
            use_hook(|| Rc::new(RefCell::new(VideoRenderer::default().with_fit(Fit::Screen))));
        let screen = self.screen.clone();
        use_hook(move || {
            spawn(async move {
                loop {
                    screen.changed().await;
                    *pictures.write() += 1;
                }
            });
        });
        let _ = pictures.read();
        let screen = self.screen.clone();
        // A new callback per picture makes the element differ from the
        // last render, so it is painted again.
        let draw = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &ctx.target else {
                return;
            };
            renderer
                .borrow_mut()
                .draw(canvas, &mut screen.slot(), ctx.size.width, ctx.size.height);
        });
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(draw)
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
        let size = tv.text(element.size);
        let need = self
            .photo
            .as_ref()
            .filter(|_| element.keep_readable)
            .and_then(|photo| {
                let bounds = (*own.read())?;
                let need = veil::needed(
                    bounds,
                    screen,
                    element.colour.rgb(),
                    photo.front.as_deref(),
                    photo.back.as_deref(),
                    photo.opacity,
                ) * opacity.min(1.);
                Some((bounds, need))
            });
        let veil = need
            .map(|(bounds, need)| veil::veil(bounds.width, bounds.height, need * veil::VEIL_SHARE));
        let halo = veil::halo(need.map_or(0., |(_, need)| need), size);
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
            .maybe(self.photo.is_some(), |r| r.text_shadows(halo))
            .maybe_child(veil)
            // One line: the block's own place does the aligning. The text
            // sits a level over its veil.
            .child(
                crate::ui::styled_text(
                    self.text.clone(),
                    &element.font,
                    size,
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
    fn a_round_takes_in_slides_that_come_and_go() {
        let slide = |name: &str| Slide {
            path: PathBuf::from(name),
            kind: MediaKind::Photo,
            credit: String::new(),
        };
        let live = Rc::new(RefCell::new(vec![slide("a"), slide("b"), slide("c")]));
        let mut round = Round::new(live.clone());
        let mut next = || round.next(false).map(|(slide, _)| slide);
        assert_eq!(next(), Some(slide("a")));
        // "b" went away and "d" came: the round skips "b", "d" joins the next.
        *live.borrow_mut() = vec![slide("a"), slide("c"), slide("d")];
        assert_eq!(next(), Some(slide("c")));
        assert_eq!(next(), Some(slide("a")));
        assert_eq!(next(), Some(slide("c")));
        assert_eq!(next(), Some(slide("d")));
        live.borrow_mut().clear();
        assert_eq!(next(), None);
    }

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
