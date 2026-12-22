//! Settings · Receiver › Gallery: one row per source (thumbnail, name,
//! what it holds or why it failed, a switch and Edit) and `+ Add source`.

use std::path::PathBuf;

use freya::elements::image::ImageHandle;
use freya::prelude::*;
use freya::radio::use_radio;

use super::source_dialog::Editing;
use crate::gallery::{GalleryState, MediaKind, Provider, Source, SourceKind, Status, picture};
use crate::state::{AppChannel, AppState};
use crate::theme::{Palette, radius, size};
use crate::ui::{Button, Icon, Menu, MenuEntry, Toggle, card, text, use_palette};

/// Thumbnail box of a source row.
const THUMB: (f32, f32) = (64., 44.);

/// The line under a source's name.
fn detail(source: &Source, status: &Status) -> (String, bool) {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let counted = |what: &str| match status {
        Status::Loading => format!("{what} · Reading…"),
        Status::Ready { photos, videos } => {
            let videos = if *videos > 0 {
                format!(" · {videos} video{}", plural(*videos))
            } else {
                String::new()
            };
            format!("{what} · {photos} photo{}{videos}", plural(*photos))
        }
        Status::Listing { total, listed } => {
            format!(
                "{what} · {total} photo{} · loading {listed}",
                plural(*total)
            )
        }
        Status::Limited { until } => {
            let at = chrono::DateTime::<chrono::Local>::from(*until).format("%H:%M");
            format!("{what} · limit reached · resumes {at}")
        }
        Status::Failed(_) => String::new(),
    };
    if let Status::Failed(why) = status {
        return (why.clone(), true);
    }
    let line = match &source.kind {
        SourceKind::Folder { path, .. } => counted(&format!("Folder · {}", path.display())),
        SourceKind::Bing | SourceKind::Nasa | SourceKind::Wikimedia => {
            "Online · a new photo every day".to_owned()
        }
        SourceKind::ArtInstitute { search } => {
            counted(&searched("Art Institute of Chicago", search))
        }
        SourceKind::Met { search } => counted(&searched("The Met", search)),
        SourceKind::Pexels { search } if search.trim().is_empty() => counted("Pexels · curated"),
        SourceKind::Pexels { search } => counted(&searched("Pexels", search)),
        SourceKind::Unsplash { .. } => counted("Unsplash collection"),
        SourceKind::Immich { .. } => counted("Immich album"),
        SourceKind::WebPage { url } => counted(&format!("Web page · {url}")),
    };
    (line, false)
}

/// `The Met · “sunflowers”`, or the provider alone without a search.
fn searched(provider: &str, search: &str) -> String {
    match search.trim() {
        "" => provider.to_owned(),
        search => format!("{provider} · “{search}”"),
    }
}

/// The Gallery section's source list and its `+ Add source` menu.
#[derive(Clone, PartialEq)]
pub struct Sources {
    pub sources: Vec<Source>,
    pub editing: State<Option<Editing>>,
}

impl Component for Sources {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let gallery = use_radio::<AppState, AppChannel>(AppChannel::Gallery);
        let mut menu = use_state(|| false);
        let mut editing = self.editing;
        let state: GalleryState = gallery.read().gallery.clone();

        let add = |kind: SourceKind, label: &'static str| {
            MenuEntry::new(label, move |()| {
                menu.set(false);
                editing.set(Some(Editing::new(kind.clone())));
            })
        };
        let mut entries = vec![add(
            SourceKind::Folder {
                path: PathBuf::new(),
                subfolders: true,
                videos: true,
            },
            "Folder on this computer",
        )];
        entries.extend(
            Provider::ALL
                .into_iter()
                .map(|provider| add(provider.blank(), provider.label())),
        );

        rect()
            .width(Size::fill())
            .spacing(8.)
            .children(self.sources.iter().map(|source| {
                let thumb = state
                    .items_of(source.id)
                    .iter()
                    .find(|i| i.kind == MediaKind::Photo)
                    .map(|i| i.path.clone());
                SourceRow {
                    source: source.clone(),
                    status: state.status_of(source.id),
                    thumb,
                    editing,
                }
                .into_element()
            }))
            .maybe_child(self.sources.is_empty().then(|| {
                text(
                    "No sources yet: the screen shows the clock until you add one.",
                    size::BODY,
                    p.fg_muted,
                )
            }))
            .child(
                rect()
                    .child(
                        Button::new("Add source")
                            .icon(Icon::Plus)
                            .size(Size::px(140.), 32.)
                            .on_press(move |()| menu.toggle()),
                    )
                    .maybe_child(menu.read().then(|| {
                        rect()
                            .position(Position::new_absolute().top(0.).left(152.))
                            .layer(Layer::Overlay)
                            .child(Menu::new(entries, move |()| menu.set(false)).width(300.))
                    })),
            )
    }
}

/// One source: thumbnail, name and detail, its switch and Edit.
#[derive(Clone, PartialEq)]
struct SourceRow {
    source: Source,
    status: Status,
    thumb: Option<PathBuf>,
    editing: State<Option<Editing>>,
}

impl Component for SourceRow {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let id = self.source.id;
        let mut editing = self.editing;
        let source = self.source.clone();
        let (line, failed) = detail(&self.source, &self.status);
        card(&p)
            .height(Size::px(64.))
            .padding(Gaps::new(10., 16., 10., 12.))
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(16.)
            .child(rect().key(self.thumb.clone()).child(Thumbnail {
                path: self.thumb.clone(),
            }))
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(4.)
                    .child(text(self.source.name.clone(), 14., p.fg_default))
                    .child(text(
                        line,
                        size::LABEL,
                        if failed { p.signal_error } else { p.fg_muted },
                    )),
            )
            .child(Toggle::new(self.source.enabled).on_change(move |on| {
                super::update_source(id, |s| s.enabled = on);
            }))
            .child(
                Button::new("Edit")
                    .size(Size::px(84.), 32.)
                    .on_press(move |()| {
                        editing.set(Some(Editing {
                            source: source.clone(),
                            is_new: false,
                        }));
                    }),
            )
    }
}

/// The 64 × 44 thumbnail of a source's first photo, scaled down off the
/// UI thread; a plain tile until it is ready.
#[derive(Clone, PartialEq)]
struct Thumbnail {
    path: Option<PathBuf>,
}

impl Component for Thumbnail {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let mut loaded = use_state(|| None::<ImageHandle>);
        let path = self.path.clone();
        use_hook(move || {
            if let Some(path) = path {
                spawn(async move {
                    let image = tokio::task::spawn_blocking(move || {
                        picture::load(&path, (THUMB.0 * 2., THUMB.1 * 2.))
                    })
                    .await
                    .ok()
                    .flatten();
                    loaded.set(image);
                });
            }
        });
        tile(&p).map(loaded.read().clone(), |el, image| {
            el.child(
                freya::prelude::image(image)
                    .width(Size::fill())
                    .height(Size::fill())
                    .aspect_ratio(AspectRatio::Max)
                    .image_cover(ImageCover::Center),
            )
        })
    }
}

fn tile(p: &Palette) -> Rect {
    rect()
        .width(Size::px(THUMB.0))
        .height(Size::px(THUMB.1))
        .corner_radius(radius::THUMB)
        .overflow(Overflow::Clip)
        .background(Color::from(p.bg_surface_alt))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn rows_say_what_a_source_holds_or_why_it_failed() {
        let folder = Source::new(
            "Wallpapers",
            SourceKind::Folder {
                path: PathBuf::from("/pictures/walls"),
                subfolders: true,
                videos: false,
            },
        );
        assert_eq!(
            detail(
                &folder,
                &Status::Ready {
                    photos: 128,
                    videos: 0
                }
            ),
            ("Folder · /pictures/walls · 128 photos".to_owned(), false)
        );
        assert_eq!(
            detail(
                &folder,
                &Status::Ready {
                    photos: 1,
                    videos: 6
                }
            )
            .0,
            "Folder · /pictures/walls · 1 photo · 6 videos"
        );
        let bing = Source::new("Bing", SourceKind::Bing);
        assert_eq!(
            detail(&bing, &Status::Loading).0,
            "Online · a new photo every day"
        );
        let collection = Source::new(
            "Mountains",
            SourceKind::Unsplash {
                collection: "1319040".to_owned(),
            },
        );
        assert_eq!(
            detail(
                &collection,
                &Status::Listing {
                    total: 312,
                    listed: 90
                }
            ),
            (
                "Unsplash collection · 312 photos · loading 90".to_owned(),
                false
            )
        );
        let until = chrono::Local
            .with_ymd_and_hms(2026, 12, 11, 14, 0, 0)
            .single()
            .expect("a local time");
        assert_eq!(
            detail(
                &collection,
                &Status::Limited {
                    until: until.into()
                }
            ),
            (
                "Unsplash collection · limit reached · resumes 14:00".to_owned(),
                false
            )
        );
        let failed = Status::Failed("Couldn't reach Unsplash: the key was refused".to_owned());
        assert_eq!(
            detail(&bing, &failed),
            (
                "Couldn't reach Unsplash: the key was refused".to_owned(),
                true
            )
        );
    }
}
