//! An album on an Immich server, read with the user's API key
//! (`x-api-key`). The album's assets come from `POST /api/search/metadata`
//! with `albumIds`, which every Immich release from v1 to v4 answers;
//! each photo is downloaded as its `preview` rendition. Pages fill the
//! source's manifest.

use serde::Deserialize;
use uuid::Uuid;

use super::OnlineError;
use crate::gallery::manifest::{Entry, Page};

pub const KEY_HEADER: &str = "x-api-key";
/// Most assets one search returns (the API's maximum).
const PAGE: u32 = 1000;

/// An Immich server's address, without a trailing `/` or `/api`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server(String);

impl Server {
    /// # Errors
    /// Not an `http(s)://` address.
    pub fn parse(input: &str) -> Result<Self, OnlineError> {
        let trimmed = input.trim().trim_end_matches('/');
        let trimmed = trimmed.strip_suffix("/api").unwrap_or(trimmed);
        let url = reqwest::Url::parse(trimmed)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
            .ok_or_else(|| {
                OnlineError::Input(
                    "the server address must start with http:// or https://".to_owned(),
                )
            })?;
        Ok(Self(url.as_str().trim_end_matches('/').to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn search_url(&self) -> String {
        format!("{}/api/search/metadata", self.0)
    }

    fn preview_url(&self, asset: &str) -> String {
        format!("{}/api/assets/{asset}/thumbnail?size=preview", self.0)
    }
}

/// The album id in `input`: an id, or an album link
/// (`https://photos.example/albums/<id>`).
///
/// # Errors
/// No album id in it.
pub fn album_id(input: &str) -> Result<Uuid, OnlineError> {
    let input = input.trim();
    let id = input.split_once("albums/").map_or(input, |(_, rest)| {
        rest.split(['/', '?', '#']).next().unwrap_or_default()
    });
    Uuid::parse_str(id)
        .map_err(|_| OnlineError::Input("that is not an Immich album link or id".to_owned()))
}

/// The search for page `page` (from 1) of the album's assets.
#[must_use]
pub fn search_body(album: &Uuid, page: u32) -> String {
    serde_json::json!({ "albumIds": [album], "size": PAGE, "page": page }).to_string()
}

#[derive(Deserialize)]
struct Answer {
    assets: Assets,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assets {
    items: Vec<Asset>,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asset {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    original_file_name: String,
    #[serde(default)]
    is_trashed: bool,
    /// Newer servers give the size on the asset, older ones in its EXIF.
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    exif_info: Option<Exif>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Exif {
    #[serde(default)]
    exif_image_width: Option<u32>,
    #[serde(default)]
    exif_image_height: Option<u32>,
}

impl Asset {
    fn size(&self) -> (u32, u32) {
        let exif = self.exif_info.as_ref();
        let width = self
            .width
            .or_else(|| exif.and_then(|e| e.exif_image_width))
            .unwrap_or(0);
        let height = self
            .height
            .or_else(|| exif.and_then(|e| e.exif_image_height))
            .unwrap_or(0);
        (width, height)
    }
}

/// One page of the album's photos, as previews; downloading one sends
/// the key ([`KEY_HEADER`]).
///
/// # Errors
/// The answer is not a search result.
pub fn parse(json: &[u8], server: &Server) -> Result<Page, OnlineError> {
    let answer: Answer =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    let last = answer.assets.next_page.is_none();
    let entries = answer
        .assets
        .items
        .into_iter()
        .filter(|asset| asset.kind == "IMAGE" && !asset.is_trashed)
        .map(|asset| {
            let title = std::path::Path::new(&asset.original_file_name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (width, height) = asset.size();
            Entry {
                url: server.preview_url(&asset.id),
                id: asset.id,
                title,
                width,
                height,
            }
        })
        .collect();
    Ok(Page {
        entries,
        // The album's size is known once every page is read.
        total: None,
        last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like `SearchResponseDto` in Immich's API document.
    const FIXTURE: &str = r#"{"albums":{"total":0,"count":0,"items":[],"facets":[]},
      "assets":{"total":3,"count":3,"nextPage":null,"items":[
        {"id":"0f1e2d3c-0000-4000-8000-000000000001","type":"IMAGE","originalFileName":"IMG_0001.HEIC","originalMimeType":"image/heic","isTrashed":false,"exifInfo":{"exifImageWidth":3024,"exifImageHeight":4032}},
        {"id":"0f1e2d3c-0000-4000-8000-000000000002","type":"VIDEO","originalFileName":"clip.mov","isTrashed":false},
        {"id":"0f1e2d3c-0000-4000-8000-000000000003","type":"IMAGE","originalFileName":"gone.jpg","isTrashed":true}
      ]}}"#;

    #[test]
    fn reads_the_album_photos_as_previews() {
        let server = Server::parse("https://photos.example/api/").expect("valid server");
        let page = parse(FIXTURE.as_bytes(), &server).expect("fixture parses");
        assert!(page.last);
        let [photo] = page.entries.as_slice() else {
            panic!("one photo: {page:?}");
        };
        assert_eq!(
            photo.url,
            "https://photos.example/api/assets/0f1e2d3c-0000-4000-8000-000000000001/thumbnail?size=preview"
        );
        assert_eq!(photo.title, "IMG_0001");
        assert_eq!((photo.width, photo.height), (3024, 4032));
    }

    #[test]
    fn a_next_page_means_more() {
        let server = Server::parse("https://photos.example").expect("valid server");
        let json = br#"{"assets":{"total":1,"count":1,"nextPage":"2","items":[
          {"id":"a","type":"IMAGE","originalFileName":"a.jpg","width":4000,"height":3000}]}}"#;
        let page = parse(json, &server).expect("parses");
        assert!(!page.last);
        assert_eq!(
            (page.entries[0].width, page.entries[0].height),
            (4000, 3000)
        );
    }

    #[test]
    fn takes_album_ids_and_links() {
        let id = "2b0a6b8e-8c1a-4d55-9d7e-6a0b0f6c1e22";
        for input in [
            id.to_owned(),
            format!("https://photos.example/albums/{id}?x=1"),
        ] {
            assert_eq!(album_id(&input).map(|u| u.to_string()), Ok(id.to_owned()));
        }
        assert!(album_id("Trips").is_err());
        assert!(Server::parse("photos.example").is_err());
        assert_eq!(
            search_body(&Uuid::nil(), 2),
            r#"{"albumIds":["00000000-0000-0000-0000-000000000000"],"page":2,"size":1000}"#
        );
    }
}
