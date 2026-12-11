//! An Unsplash collection (`GET /collections/:id/photos`), with the
//! user's Access Key (`Authorization: Client-ID …`), read a page at a
//! time into the source's manifest.

use reqwest::header::HeaderMap;
use serde::Deserialize;

use super::OnlineError;
use crate::gallery::manifest::{Entry, Page};

pub const API: &str = "https://api.unsplash.com";
/// Photos per page: the API's maximum.
pub const PER_PAGE: usize = 30;
/// Size asked of the image CDN: a 1440p screen covered whichever way the
/// photo is turned, and the `ixid` the API put in `urls.raw` stays, as
/// its guidelines ask.
const SIZE: &str = "&w=2560&h=2560&fit=max&fm=jpg&q=85";
/// Requests left in the key's hour.
const LEFT_HEADER: &str = "x-ratelimit-remaining";
/// Photos the whole listing holds.
const TOTAL_HEADER: &str = "x-total";

/// The query for page `page` (from 1) of a collection's photos, every
/// orientation.
#[must_use]
pub fn page_query(page: u32) -> [(&'static str, String); 2] {
    [
        ("per_page", PER_PAGE.to_string()),
        ("page", page.to_string()),
    ]
}

#[derive(Deserialize)]
struct Photo {
    id: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    urls: Urls,
    user: User,
}

#[derive(Deserialize)]
struct Urls {
    raw: String,
}

#[derive(Deserialize)]
struct User {
    name: String,
}

/// What `GET /collections/:id` says of a collection.
#[derive(Deserialize)]
struct Collection {
    total_photos: usize,
    #[serde(default)]
    updated_at: Option<String>,
}

/// The collection id in `input`: an id, or a collection URL
/// (`unsplash.com/collections/1319040/mountains`).
///
/// # Errors
/// Neither an id nor a collection URL.
pub fn collection_id(input: &str) -> Result<String, OnlineError> {
    let input = input.trim();
    let id = match input.split_once("collections/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or_default(),
        None => input,
    };
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(OnlineError::Input(
            "that is not an Unsplash collection link or id".to_owned(),
        ));
    }
    Ok(id.to_owned())
}

/// Page `page` of a collection's photos, credited to their
/// photographers; `headers` carry the collection's size.
///
/// # Errors
/// The answer is not a list of photos.
pub fn parse_page(json: &[u8], headers: &HeaderMap, page: u32) -> Result<Page, OnlineError> {
    let photos: Vec<Photo> =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    let total = header_number(headers, TOTAL_HEADER);
    let read = usize::try_from(page)
        .unwrap_or(usize::MAX)
        .saturating_mul(PER_PAGE);
    let last = photos.len() < PER_PAGE || total.is_some_and(|total| read >= total);
    let entries = photos
        .into_iter()
        .map(|photo| {
            let joiner = if photo.urls.raw.contains('?') {
                ""
            } else {
                "?"
            };
            Entry {
                id: photo.id,
                url: format!("{}{joiner}{SIZE}", photo.urls.raw),
                title: format!("Photo by {} on Unsplash", photo.user.name),
                width: photo.width,
                height: photo.height,
            }
        })
        .collect();
    Ok(Page {
        entries,
        total,
        last,
    })
}

/// How many photos a collection holds and the mark of its last change.
///
/// # Errors
/// The answer is not a collection.
pub fn parse_collection(json: &[u8]) -> Result<(usize, Option<String>), OnlineError> {
    let collection: Collection =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok((collection.total_photos, collection.updated_at))
}

/// Requests the key has left this hour, when the answer says.
#[must_use]
pub fn left(headers: &HeaderMap) -> Option<u32> {
    header_number(headers, LEFT_HEADER)
}

fn header_number<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like the documented photo object, trimmed.
    const LANDSCAPE: &str = r#"{
      "id":"LBI7cgq3pbM","width":5245,"height":3497,"description":"A man drinking a coffee.","alt_description":null,
      "urls":{"raw":"https://images.unsplash.com/photo-1?ixid=abc","full":"https://images.unsplash.com/photo-1?ixid=abc&q=85","regular":"https://images.unsplash.com/photo-1?ixid=abc&w=1080","small":"…","thumb":"…"},
      "links":{"self":"…","html":"https://unsplash.com/photos/LBI7cgq3pbM","download":"…","download_location":"https://api.unsplash.com/photos/LBI7cgq3pbM/download"},
      "user":{"id":"x","username":"gilleslambert","name":"Gilles Lambert"}
    }"#;
    /// A phone wallpaper.
    const PORTRAIT: &str = r#"{
      "id":"tall1","width":2000,"height":3000,
      "urls":{"raw":"https://images.unsplash.com/photo-2"},
      "user":{"name":"Ana"}
    }"#;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().expect("header value"));
        }
        map
    }

    #[test]
    fn reads_photos_of_every_orientation_with_credit() {
        let json = format!("[{LANDSCAPE},{PORTRAIT}]");
        let page = parse_page(json.as_bytes(), &headers(&[("x-total", "312")]), 1)
            .expect("fixture parses");
        let [landscape, portrait] = page.entries.as_slice() else {
            panic!("two photos: {page:?}");
        };
        assert_eq!(
            landscape.url,
            "https://images.unsplash.com/photo-1?ixid=abc&w=2560&h=2560&fit=max&fm=jpg&q=85"
        );
        assert_eq!(landscape.title, "Photo by Gilles Lambert on Unsplash");
        assert_eq!(
            (landscape.id.as_str(), landscape.width, landscape.height),
            ("LBI7cgq3pbM", 5245, 3497)
        );
        assert_eq!(
            portrait.url,
            "https://images.unsplash.com/photo-2?&w=2560&h=2560&fit=max&fm=jpg&q=85"
        );
        assert_eq!((portrait.width, portrait.height), (2000, 3000));
        assert_eq!(page.total, Some(312));
        // Shorter than a full page: the last one.
        assert!(page.last);
        assert!(!page_query(2).iter().any(|(name, _)| *name == "orientation"));
    }

    #[test]
    fn a_full_page_is_last_only_at_the_total() {
        let full = format!("[{}]", vec![PORTRAIT; PER_PAGE].join(","));
        let total = headers(&[("x-total", "90")]);
        assert!(!parse_page(full.as_bytes(), &total, 2).expect("parses").last);
        assert!(parse_page(full.as_bytes(), &total, 3).expect("parses").last);
        assert!(
            !parse_page(full.as_bytes(), &HeaderMap::new(), 3)
                .expect("parses")
                .last
        );
        assert_eq!(left(&headers(&[("x-ratelimit-remaining", "12")])), Some(12));
        assert_eq!(left(&HeaderMap::new()), None);
    }

    #[test]
    fn reads_a_collections_size_and_version() {
        let json = br#"{"id":"1319040","title":"Mountains","total_photos":312,"updated_at":"2026-11-02T10:00:00Z"}"#;
        assert_eq!(
            parse_collection(json).expect("parses"),
            (312, Some("2026-11-02T10:00:00Z".to_owned()))
        );
    }

    #[test]
    fn takes_ids_and_links() {
        for input in [
            "1319040",
            " https://unsplash.com/collections/1319040/mountains ",
            "unsplash.com/collections/1319040?utm=x",
        ] {
            assert_eq!(collection_id(input).as_deref(), Ok("1319040"), "{input}");
        }
        assert!(collection_id("https://unsplash.com/").is_err());
        assert!(collection_id("").is_err());
    }
}
