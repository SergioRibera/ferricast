//! Add or edit one gallery source: a name, then what its kind needs (a
//! folder, or the provider's collection, server, album or page, and its
//! key). An in-window dialog over the dimmed Settings page.

use std::path::{Path, PathBuf};

use freya::prelude::*;
use uuid::Uuid;

use crate::gallery::keys::{Kept, Keys};
use crate::gallery::online::KeyNeed;
use crate::gallery::{Provider, Source, SourceKind, folder};
use crate::theme::{Palette, radius, size};
use crate::ui::{
    Button, Segmented, Select, TextField, Toggle, divider, paragraph_text, text, use_palette,
};

/// Opacity of the dim behind the dialog.
const SCRIM_ALPHA: u8 = 89;
const WIDTH: f32 = 560.;
const INNER: f32 = WIDTH - 56.;
/// Width of a field with a button beside it.
const FIELD_WITH_BUTTON: f32 = 384.;
const KEPT_HINT: &str = "Kept in the system keyring, never in the settings file.";

/// The source being edited, and whether it is a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editing {
    pub source: Source,
    pub is_new: bool,
}

impl Editing {
    /// A new source of `kind`.
    #[must_use]
    pub fn new(kind: SourceKind) -> Self {
        Self {
            source: Source::new("", kind),
            is_new: true,
        }
    }
}

/// Folder or online.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    Online,
}

/// What the dialog's fields hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Fields {
    name: String,
    online: Option<Provider>,
    path: Option<PathBuf>,
    subfolders: bool,
    collection: String,
    server: String,
    album: String,
    page: String,
    search: String,
}

impl Fields {
    fn of(source: &Source) -> Self {
        let mut fields = Self {
            name: source.name.clone(),
            online: source.kind.provider(),
            subfolders: true,
            ..Self::default()
        };
        match &source.kind {
            SourceKind::Folder {
                path, subfolders, ..
            } => {
                fields.path = (!path.as_os_str().is_empty()).then(|| path.clone());
                fields.subfolders = *subfolders;
            }
            SourceKind::Unsplash { collection } => fields.collection.clone_from(collection),
            SourceKind::ArtInstitute { search }
            | SourceKind::Met { search }
            | SourceKind::Pexels { search } => fields.search.clone_from(search),
            SourceKind::Immich { server, album } => {
                fields.server.clone_from(server);
                fields.album.clone_from(album);
            }
            SourceKind::WebPage { url } => fields.page.clone_from(url),
            SourceKind::Bing | SourceKind::Nasa | SourceKind::Wikimedia => {}
        }
        fields
    }

    /// The source the fields describe, or what is missing.
    fn build(&self, id: Uuid, enabled: bool) -> Result<Source, &'static str> {
        let required = |value: &str, missing: &'static str| {
            let value = value.trim();
            if value.is_empty() {
                Err(missing)
            } else {
                Ok(value.to_owned())
            }
        };
        let kind = match self.online {
            None => SourceKind::Folder {
                path: self.path.clone().ok_or("Choose a folder.")?,
                subfolders: self.subfolders,
                // Gallery videos need playback the screen does not have yet.
                videos: false,
            },
            Some(Provider::Bing) => SourceKind::Bing,
            Some(Provider::Nasa) => SourceKind::Nasa,
            Some(Provider::Wikimedia) => SourceKind::Wikimedia,
            Some(Provider::ArtInstitute) => SourceKind::ArtInstitute {
                search: self.search.trim().to_owned(),
            },
            Some(Provider::Met) => SourceKind::Met {
                search: self.search.trim().to_owned(),
            },
            Some(Provider::Unsplash) => SourceKind::Unsplash {
                collection: required(&self.collection, "Enter the collection link or id.")?,
            },
            Some(Provider::Pexels) => SourceKind::Pexels {
                search: self.search.trim().to_owned(),
            },
            Some(Provider::Immich) => SourceKind::Immich {
                server: required(&self.server, "Enter the server address.")?,
                album: required(&self.album, "Enter the album link or id.")?,
            },
            Some(Provider::WebPage) => SourceKind::WebPage {
                url: required(&self.page, "Enter the page address.")?,
            },
        };
        let name = match self.name.trim() {
            "" => default_name(&kind),
            name => name.to_owned(),
        };
        Ok(Source {
            id,
            name,
            enabled,
            kind,
        })
    }
}

/// The name a source gets when the user leaves it empty.
fn default_name(kind: &SourceKind) -> String {
    match kind {
        SourceKind::Folder { path, .. } => path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
        other => other.provider().map_or("", Provider::label).to_owned(),
    }
}

/// "128 photos and 6 videos found".
fn found_text(photos: usize, videos: usize) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if videos == 0 {
        format!("{} found", plural(photos, "photo", "photos"))
    } else {
        format!(
            "{} and {} found",
            plural(photos, "photo", "photos"),
            plural(videos, "video", "videos")
        )
    }
}

/// Ask the user for a folder, starting at `start`.
async fn pick_folder(start: Option<PathBuf>) -> Option<PathBuf> {
    let start = start.unwrap_or_else(|| istmo_core::path::documents_dir().to_path_buf());
    rfd::AsyncFileDialog::new()
        .set_title("Choose a folder of photos")
        .set_directory(start)
        .pick_folder()
        .await
        .map(|folder| folder.path().to_path_buf())
}

/// What a folder holds, read off the UI thread.
async fn count(path: PathBuf, subfolders: bool) -> Result<(usize, usize), String> {
    tokio::task::spawn_blocking(move || folder::scan(&path, subfolders, false))
        .await
        .map_err(|e| e.to_string())?
        .map(|scan| (scan.photos(), scan.videos()))
        .map_err(|e| format!("Couldn't read the folder: {e}"))
}

/// What the dialog says under the key field.
fn key_hint(provider: Provider) -> String {
    match provider {
        Provider::Unsplash => format!(
            "One key for all your Unsplash sources. {KEPT_HINT} Get one at unsplash.com/developers."
        ),
        Provider::Pexels => {
            format!("One key for all your Pexels sources. {KEPT_HINT} Get one at pexels.com/api.")
        }
        Provider::Immich => format!(
            "One key per server. {KEPT_HINT} Create one in Immich under Account settings › API keys."
        ),
        Provider::Bing
        | Provider::Nasa
        | Provider::Wikimedia
        | Provider::ArtInstitute
        | Provider::Met
        | Provider::WebPage => KEPT_HINT.to_owned(),
    }
}

/// What the dialog says about a provider under its fields.
const fn provider_note(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Bing => Some("A new photo every day from Bing's home page."),
        Provider::Wikimedia => {
            Some("A new photo every day, chosen by the Wikimedia Commons community.")
        }
        Provider::ArtInstitute | Provider::Met => {
            Some("Public-domain artworks only, a new selection every day.")
        }
        Provider::Nasa
        | Provider::Unsplash
        | Provider::Pexels
        | Provider::Immich
        | Provider::WebPage => None,
    }
}

/// The dialog. Closing it clears `open`.
#[derive(Clone, PartialEq)]
pub struct SourceDialog {
    pub editing: Editing,
    pub open: State<Option<Editing>>,
}

impl Component for SourceDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "the dialog reads top to bottom like the form it draws"
    )]
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let source = self.editing.source.clone();
        let id = source.id;
        let is_new = self.editing.is_new;
        let initial = Fields::of(&source);
        let name = use_state(|| initial.name.clone());
        let mut kind = use_state(|| {
            if initial.online.is_some() {
                Kind::Online
            } else {
                Kind::Folder
            }
        });
        let mut provider = use_state(|| initial.online.unwrap_or(Provider::Bing));
        let mut path = use_state(|| initial.path.clone());
        let mut subfolders = use_state(|| initial.subfolders);
        let collection = use_state(|| initial.collection.clone());
        let server = use_state(|| initial.server.clone());
        let album = use_state(|| initial.album.clone());
        let page = use_state(|| initial.page.clone());
        let search = use_state(|| initial.search.clone());
        let key = use_state(String::new);
        let mut has_key = use_state(|| None::<bool>);
        let mut replacing = use_state(|| false);
        let mut found = use_state(|| None::<Result<(usize, usize), String>>);
        let mut error = use_state(|| None::<&'static str>);
        let mut open = self.open;

        // The key belongs to the provider or server, which change as the
        // user fills the dialog: look it up for whatever is typed now.
        let mut checked = use_state(|| None::<Option<String>>);
        use_hook(move || {
            if let Some(start) = path.read().clone() {
                let deep = *subfolders.read();
                spawn(async move { found.set(Some(count(start, deep).await)) });
            }
        });
        let recount = move |folder: PathBuf, deep: bool| {
            let mut found = found;
            found.set(None);
            spawn(async move { found.set(Some(count(folder, deep).await)) });
        };

        let fields = move || Fields {
            name: name.read().clone(),
            online: (*kind.read() == Kind::Online).then(|| *provider.read()),
            path: path.read().clone(),
            subfolders: *subfolders.read(),
            collection: collection.read().clone(),
            server: server.read().clone(),
            album: album.read().clone(),
            page: page.read().clone(),
            search: search.read().clone(),
        };
        let enabled = source.enabled;
        let scope = fields()
            .build(id, enabled)
            .ok()
            .and_then(|built| crate::gallery::keys::scope(&built.kind));
        if checked.read().as_ref() != Some(&scope) {
            checked.set(Some(scope.clone()));
            has_key.set(None);
            if let Some(scope) = scope.clone() {
                let source = source.clone();
                spawn(async move {
                    let found = match Keys::get().load(&scope).await {
                        Some(_) => true,
                        // A key saved before keys were shared moves on read.
                        None => Keys::get().load_for(&source).await.is_some()
                            && crate::gallery::keys::scope(&source.kind).as_ref() == Some(&scope),
                    };
                    has_key.set(Some(found));
                });
            }
        }
        let save = move |()| {
            let built = match fields().build(id, enabled) {
                Ok(source) => source,
                Err(missing) => {
                    error.set(Some(missing));
                    return;
                }
            };
            let typed = key.read().trim().to_owned();
            let takes_key = built
                .kind
                .provider()
                .is_some_and(|p| p.key() != KeyNeed::None);
            let scope = crate::gallery::keys::scope(&built.kind);
            super::save_source(built);
            if let Some(scope) = scope.filter(|_| takes_key && !typed.is_empty()) {
                spawn(async move {
                    if Keys::get().save(&scope, &typed).await == Kept::Session {
                        super::key_not_remembered();
                    }
                    crate::gallery::refresh(id);
                });
            }
            open.set(None);
        };
        let cancel = EventHandler::new(move |()| open.set(None));

        let current_kind = *kind.read();
        let current_provider = *provider.read();
        let folder_path = path.read().clone();
        let deep = *subfolders.read();
        let key_need = current_provider.key();
        let current_error = *error.read();

        let form = match current_kind {
            Kind::Folder => rect()
                .width(Size::fill())
                .spacing(4.)
                .child(field_label(&p, "Folder"))
                .child(
                    rect()
                        .width(Size::fill())
                        .horizontal()
                        .content(Content::Flex)
                        .cross_align(Alignment::Center)
                        .spacing(12.)
                        .child(path_box(&p, folder_path.as_deref()))
                        .child(Button::new("Choose…").size(Size::flex(1.), 32.).on_press(
                            move |()| {
                                let start = path.read().clone();
                                spawn(async move {
                                    if let Some(chosen) = pick_folder(start).await {
                                        path.set(Some(chosen.clone()));
                                        recount(chosen, *subfolders.read());
                                    }
                                });
                            },
                        )),
                )
                .child(switch_row(
                    &p,
                    "Include subfolders",
                    Toggle::new(deep).on_change(move |on| {
                        subfolders.set(on);
                        if let Some(folder) = path.read().clone() {
                            recount(folder, on);
                        }
                    }),
                ))
                .child(switch_row(
                    &p,
                    "Include videos",
                    Toggle::new(false).enabled(false),
                ))
                .child(text(
                    match &*found.read() {
                        _ if folder_path.is_none() => "Videos are not supported yet.".to_owned(),
                        None => "Looking…".to_owned(),
                        Some(Ok((photos, videos))) => {
                            format!(
                                "{} · Videos are not supported yet.",
                                found_text(*photos, *videos)
                            )
                        }
                        Some(Err(e)) => e.clone(),
                    },
                    size::LABEL,
                    if matches!(&*found.read(), Some(Err(_))) {
                        p.signal_error
                    } else {
                        p.fg_muted
                    },
                ))
                .into_element(),
            Kind::Online => {
                let options: Vec<_> = Provider::ALL
                    .iter()
                    .map(|p| (*p, p.label().into()))
                    .collect();
                let provider_fields = match current_provider {
                    Provider::Bing | Provider::Nasa | Provider::Wikimedia => None,
                    Provider::ArtInstitute | Provider::Met => Some(labelled(
                        &p,
                        "Search",
                        TextField::new(search, "landscape, Monet, sunflowers…")
                            .size(Size::fill(), 40.),
                    )),
                    Provider::Pexels => Some(labelled(
                        &p,
                        "Search",
                        TextField::new(search, "Leave empty for Pexels' curated photos")
                            .size(Size::fill(), 40.),
                    )),
                    Provider::Unsplash => Some(labelled(
                        &p,
                        "Collection",
                        TextField::new(collection, "unsplash.com/collections/…")
                            .size(Size::fill(), 40.),
                    )),
                    Provider::Immich => Some(
                        rect()
                            .width(Size::fill())
                            .spacing(20.)
                            .child(labelled(
                                &p,
                                "Server",
                                TextField::new(server, "https://photos.example.com")
                                    .size(Size::fill(), 40.),
                            ))
                            .child(labelled(
                                &p,
                                "Album",
                                TextField::new(album, "Album link or id").size(Size::fill(), 40.),
                            )),
                    ),
                    Provider::WebPage => Some(labelled(
                        &p,
                        "Page",
                        TextField::new(page, "https://example.com/photos").size(Size::fill(), 40.),
                    )),
                };
                let stored = *has_key.read() == Some(true);
                let key_field = (key_need != KeyNeed::None).then(|| {
                    let caption = match current_provider {
                        Provider::Unsplash => "Access key",
                        _ => "API key",
                    };
                    let field = if stored && !*replacing.read() {
                        rect()
                            .width(Size::fill())
                            .horizontal()
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .spacing(12.)
                            .child(path_box(&p, Some(Path::new("••••••••••••••••"))))
                            .child(
                                Button::new("Replace")
                                    .size(Size::flex(1.), 32.)
                                    .on_press(move |()| replacing.set(true)),
                            )
                            .into_element()
                    } else {
                        TextField::new(key, "Paste the key")
                            .password()
                            .size(Size::fill(), 40.)
                            .into_element()
                    };
                    rect()
                        .width(Size::fill())
                        .child(field_label(&p, caption))
                        .child(field)
                        .child(
                            rect()
                                .margin(Gaps::new(8., 0., 0., 0.))
                                .child(paragraph_text(
                                    key_hint(current_provider),
                                    size::LABEL,
                                    p.fg_muted,
                                )),
                        )
                });
                rect()
                    .width(Size::fill())
                    .spacing(20.)
                    .child(labelled(
                        &p,
                        "Provider",
                        Select::new(options, current_provider, move |next| {
                            provider.set(next);
                            error.set(None);
                        })
                        .width(INNER),
                    ))
                    .maybe_child(provider_fields)
                    .maybe_child(key_field)
                    .maybe_child(
                        provider_note(current_provider)
                            .map(|note| text(note, size::LABEL, p.fg_muted)),
                    )
                    .into_element()
            }
        };

        let footer = rect()
            .width(Size::fill())
            .horizontal()
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(12.)
            .child(rect().width(Size::flex(1.)).maybe_child((!is_new).then(|| {
                Button::new("Remove source")
                    .kind(crate::ui::ButtonKind::Plain)
                    .label_color(p.signal_error)
                    .align_start()
                    .size(Size::px(140.), 32.)
                    .on_press(move |()| {
                        super::remove_source(id);
                        open.set(None);
                    })
            })))
            .child(Button::new("Cancel").size(Size::px(100.), 32.).on_press({
                let cancel = cancel.clone();
                move |()| cancel.call(())
            }))
            .child(
                Button::new(if is_new { "Add" } else { "Save" })
                    .primary()
                    .size(Size::px(108.), 32.)
                    .on_press(save),
            );

        rect()
            .position(Position::new_global().top(0.).left(0.))
            .width(Size::window_percent(100.))
            .height(Size::window_percent(100.))
            .layer(Layer::Overlay)
            .background(p.fg_default.alpha(SCRIM_ALPHA))
            .center()
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Escape) {
                    cancel.call(());
                }
            })
            .child(
                rect()
                    .width(Size::px(WIDTH))
                    .corner_radius(radius::LG)
                    .background(Color::from(p.bg_surface))
                    .border(crate::ui::stroke(p.border, p.card_stroke))
                    .a11y_role(AccessibilityRole::Dialog)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(28., 28., 28., 28.))
                            .spacing(20.)
                            .child(text(
                                if is_new { "Add source" } else { "Edit source" },
                                size::H2,
                                p.fg_default,
                            ))
                            .child(labelled(
                                &p,
                                "Name",
                                TextField::new(name, "Name shown in the list")
                                    .size(Size::fill(), 40.),
                            ))
                            .child(labelled(
                                &p,
                                "Kind",
                                Segmented::new(
                                    vec![
                                        (Kind::Folder, "Folder".into()),
                                        (Kind::Online, "Online".into()),
                                    ],
                                    current_kind,
                                    move |next| {
                                        kind.set(next);
                                        error.set(None);
                                    },
                                )
                                .stretch()
                                .width(Size::fill())
                                .height(36.),
                            ))
                            .child(form)
                            .maybe_child(
                                current_error.map(|e| text(e, size::BODY, p.signal_error)),
                            ),
                    )
                    .child(divider(&p))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(16., 28., 20., 28.))
                            .child(footer),
                    ),
            )
    }
}

/// A field caption: 13 px, muted, 4 px over its field.
fn field_label(p: &Palette, caption: &'static str) -> Rect {
    rect()
        .margin(Gaps::new(0., 0., 4., 0.))
        .child(text(caption, size::BODY, p.fg_muted))
}

/// A caption over its control.
fn labelled(p: &Palette, caption: &'static str, control: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .child(field_label(p, caption))
        .child(control)
}

/// A read-only value in a field's frame (the chosen folder, a stored key).
fn path_box(p: &Palette, value: Option<&Path>) -> Rect {
    let (shown, color) = value.map_or_else(
        || ("No folder chosen".to_owned(), p.fg_subtle),
        |v| (v.display().to_string(), p.fg_default),
    );
    rect()
        .width(Size::px(FIELD_WITH_BUTTON))
        .height(Size::px(40.))
        .corner_radius(radius::SM)
        .background(Color::from(p.bg_surface))
        .border(crate::ui::stroke(p.border, p.card_stroke))
        .padding(Gaps::new(0., 14., 0., 14.))
        .main_align(Alignment::Center)
        .child(text(shown, 14., color))
}

/// A label with a switch at the right.
fn switch_row(p: &Palette, caption: &'static str, toggle: Toggle) -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(40.))
        .horizontal()
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .child(
            rect()
                .width(Size::flex(1.))
                .child(text(caption, 14., p.fg_default)),
        )
        .child(toggle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_needs_a_path_and_names_itself() {
        let mut fields = Fields {
            subfolders: true,
            ..Fields::default()
        };
        assert_eq!(fields.build(Uuid::nil(), true), Err("Choose a folder."));
        fields.path = Some(PathBuf::from("/home/me/Pictures/Wallpapers"));
        let source = fields.build(Uuid::nil(), true).expect("folder source");
        assert_eq!(source.name, "Wallpapers");
        assert_eq!(
            source.kind,
            SourceKind::Folder {
                path: PathBuf::from("/home/me/Pictures/Wallpapers"),
                subfolders: true,
                videos: false,
            }
        );
        assert_eq!(Fields::of(&source).build(source.id, true), Ok(source));
    }

    #[test]
    fn online_sources_need_their_fields() {
        let fields = Fields {
            online: Some(Provider::Immich),
            server: " https://photos.example ".to_owned(),
            ..Fields::default()
        };
        assert_eq!(
            fields.build(Uuid::nil(), true),
            Err("Enter the album link or id.")
        );
        let bing = Fields {
            online: Some(Provider::Bing),
            ..Fields::default()
        }
        .build(Uuid::nil(), false)
        .expect("bing needs nothing");
        assert_eq!(bing.name, "Bing image of the day");
        assert!(!bing.enabled);
    }

    #[test]
    fn searches_are_optional_and_kept() {
        let fields = Fields {
            online: Some(Provider::Met),
            search: " sunflowers ".to_owned(),
            ..Fields::default()
        };
        let met = fields.build(Uuid::nil(), true).expect("met source");
        assert_eq!(
            met.kind,
            SourceKind::Met {
                search: "sunflowers".to_owned()
            }
        );
        assert_eq!(met.name, "The Met collection");
        assert_eq!(Fields::of(&met).search, "sunflowers");
        let curated = Fields {
            online: Some(Provider::Pexels),
            ..Fields::default()
        }
        .build(Uuid::nil(), true)
        .expect("an empty search is the curated photos");
        assert_eq!(
            curated.kind,
            SourceKind::Pexels {
                search: String::new()
            }
        );
    }

    #[test]
    fn counts_read_like_the_design() {
        assert_eq!(found_text(128, 6), "128 photos and 6 videos found");
        assert_eq!(found_text(1, 0), "1 photo found");
    }
}
