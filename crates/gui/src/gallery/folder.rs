//! Folder sources: the photos (and videos) in a folder on this computer.

use std::path::{Path, PathBuf};

use super::{Item, MediaKind};

/// Photo formats the screen's image stack (Skia, as Freya builds it:
/// JPEG, PNG, WebP, GIF, BMP) decodes. AVIF and HEIC are not among them.
const PHOTOS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp"];
/// Video containers the local player demuxes.
const VIDEOS: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm"];
/// Most files one folder source lists; a whole disk is not a gallery.
const MAX_FILES: usize = 5000;
/// Deepest subfolder level read.
const MAX_DEPTH: usize = 8;

/// What a folder holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub items: Vec<Item>,
}

impl Scan {
    #[must_use]
    pub fn photos(&self) -> usize {
        self.count(MediaKind::Photo)
    }

    #[must_use]
    pub fn videos(&self) -> usize {
        self.count(MediaKind::Video)
    }

    fn count(&self, kind: MediaKind) -> usize {
        self.items.iter().filter(|i| i.kind == kind).count()
    }
}

/// The kind of media `path` is, by its extension.
#[must_use]
pub fn media_kind(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if PHOTOS.contains(&ext.as_str()) {
        Some(MediaKind::Photo)
    } else if VIDEOS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// List the pictures under `root`, sorted by path. Hidden files and
/// folders are skipped; unreadable ones are left out.
///
/// # Errors
/// `root` itself cannot be read.
pub fn scan(root: &Path, subfolders: bool, videos: bool) -> std::io::Result<Scan> {
    let mut items = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    // The root must be readable; below it, failures only skip a folder.
    std::fs::read_dir(root)?;
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if hidden {
                continue;
            }
            if file_type.is_dir() {
                if subfolders && depth < MAX_DEPTH {
                    pending.push((path, depth + 1));
                }
                continue;
            }
            match media_kind(&path) {
                Some(MediaKind::Video) if !videos => {}
                Some(kind) => items.push(Item {
                    title: title_of(&path),
                    path,
                    kind,
                }),
                None => {}
            }
            if items.len() >= MAX_FILES {
                break;
            }
        }
        if items.len() >= MAX_FILES {
            break;
        }
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Scan { items })
}

/// A file's name without its extension, underscores and dashes read as
/// spaces: `salar_de-uyuni.jpg` → `salar de uyuni`.
fn title_of(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().replace(['_', '-'], " "))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("folder is creatable");
        }
        std::fs::write(path, b"x").expect("file is writable");
    }

    #[test]
    fn scans_photos_and_videos_by_extension() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        touch(&root.join("a.JPG"));
        touch(&root.join("b.webp"));
        touch(&root.join("clip.mp4"));
        touch(&root.join("notes.txt"));
        touch(&root.join("photo.avif"));
        touch(&root.join(".hidden.png"));
        touch(&root.join("trip/c.png"));
        touch(&root.join(".cache/d.png"));

        let flat = scan(root, false, false).expect("root is readable");
        assert_eq!((flat.photos(), flat.videos()), (2, 0));

        let deep = scan(root, true, true).expect("root is readable");
        assert_eq!((deep.photos(), deep.videos()), (3, 1));
        let names: Vec<_> = deep
            .items
            .iter()
            .map(|i| i.path.strip_prefix(root).expect("under root").to_path_buf())
            .collect();
        assert_eq!(
            names,
            [
                PathBuf::from("a.JPG"),
                PathBuf::from("b.webp"),
                PathBuf::from("clip.mp4"),
                PathBuf::from("trip/c.png"),
            ]
        );
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        assert!(scan(Path::new("/nonexistent/ferricast/gallery"), true, true).is_err());
    }

    #[test]
    fn titles_read_like_words() {
        assert_eq!(
            title_of(Path::new("/p/salar_de-uyuni.jpg")),
            "salar de uyuni"
        );
    }
}
