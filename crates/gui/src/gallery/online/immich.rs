//! An album on an Immich server, read with the user's API key
//! (`x-api-key`). The album's assets come from `POST /api/search/metadata`
//! with `albumIds`, which every Immich release from v1 to v4 answers;
//! each photo is downloaded as its `preview` rendition.

use serde::Deserialize;
use uuid::Uuid;

use super::{OnlineError, Remote};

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

/// The search for the album's assets.
#[must_use]
pub fn search_body(album: &Uuid) -> String {
    serde_json::json!({ "albumIds": [album], "size": PAGE }).to_string()
}

#[derive(Deserialize)]
struct Answer {
    assets: Assets,
}

#[derive(Deserialize)]
struct Assets {
    items: Vec<Asset>,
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
}

/// The album's photos; downloading one sends `key` again.
///
/// # Errors
/// The answer is not a search result.
pub fn parse(json: &[u8], server: &Server, key: &str) -> Result<Vec<Remote>, OnlineError> {
    let answer: Answer =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(answer
        .assets
        .items
        .into_iter()
        .filter(|asset| asset.kind == "IMAGE" && !asset.is_trashed)
        .map(|asset| {
            let title = std::path::Path::new(&asset.original_file_name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut remote = Remote::new(server.preview_url(&asset.id), title);
            remote.auth = Some((KEY_HEADER, key.to_owned()));
            remote
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like `SearchResponseDto` in Immich's API document.
    const FIXTURE: &str = r#"{"albums":{"total":0,"count":0,"items":[],"facets":[]},
      "assets":{"total":3,"count":3,"nextPage":null,"items":[
        {"id":"0f1e2d3c-0000-4000-8000-000000000001","type":"IMAGE","originalFileName":"IMG_0001.HEIC","originalMimeType":"image/heic","isTrashed":false},
        {"id":"0f1e2d3c-0000-4000-8000-000000000002","type":"VIDEO","originalFileName":"clip.mov","isTrashed":false},
        {"id":"0f1e2d3c-0000-4000-8000-000000000003","type":"IMAGE","originalFileName":"gone.jpg","isTrashed":true}
      ]}}"#;

    #[test]
    fn reads_the_album_photos_as_previews() {
        let server = Server::parse("https://photos.example/api/").expect("valid server");
        let photos = parse(FIXTURE.as_bytes(), &server, "secret").expect("fixture parses");
        assert_eq!(photos.len(), 1);
        assert_eq!(
            photos[0].url,
            "https://photos.example/api/assets/0f1e2d3c-0000-4000-8000-000000000001/thumbnail?size=preview"
        );
        assert_eq!(photos[0].title, "IMG_0001");
        assert_eq!(photos[0].auth, Some((KEY_HEADER, "secret".to_owned())));
        // The key never shows in debug output.
        assert!(!format!("{:?}", photos[0]).contains("secret"));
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
            search_body(&Uuid::nil()),
            r#"{"albumIds":["00000000-0000-0000-0000-000000000000"],"size":1000}"#
        );
    }
}
