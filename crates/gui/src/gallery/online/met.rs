//! Open Access artworks of The Metropolitan Museum of Art that match a
//! search: `GET /public/collection/v1.1/search` lists object ids, then
//! `GET /public/collection/v1/objects/{id}` gives each one's picture. No
//! key. (The v1 search, which returned every id at once, was retired on
//! 2026-10-01.)

use serde::Deserialize;

use super::{OnlineError, Remote};

pub const SEARCH_URL: &str = "https://collectionapi.metmuseum.org/public/collection/v1.1/search";
const OBJECT_URL: &str = "https://collectionapi.metmuseum.org/public/collection/v1/objects";
/// The search a new source starts with.
pub const DEFAULT_SEARCH: &str = "landscape";
/// Ids read per search (the API's page maximum).
pub const IDS: usize = 500;
/// How deep into the results a refresh samples: deeper ones match the
/// search ever more loosely (the API itself stops at 10 000).
pub const SAMPLED: usize = 1000;
/// Pictures kept per refresh.
pub const PICTURES: usize = 12;
/// Most objects looked up per refresh, public domain or not: with the
/// search this stays far below the API's 80 requests a second.
pub const MAX_LOOKUPS: usize = 24;

/// `IDS` ids of the objects with images matching `search`, from `offset`.
#[must_use]
pub fn search_query(search: &str, offset: usize) -> [(&'static str, String); 4] {
    [
        ("hasImages", "true".to_owned()),
        ("q", search.trim().to_owned()),
        ("limit", IDS.to_string()),
        ("offset", offset.to_string()),
    ]
}

/// Where object `id` is described.
#[must_use]
pub fn object_url(id: u64) -> String {
    format!("{OBJECT_URL}/{id}")
}

/// One page of a search.
#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct Search {
    /// Results of the whole search.
    #[serde(default)]
    pub total: usize,
    #[serde(default, rename = "objectIDs")]
    ids: Option<Vec<u64>>,
}

impl Search {
    /// # Errors
    /// The answer is not a search result.
    pub fn parse(json: &[u8]) -> Result<Self, OnlineError> {
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))
    }

    /// The ids of this page; none past the last one.
    #[must_use]
    pub fn ids(&self) -> &[u64] {
        self.ids.as_deref().unwrap_or_default()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Object {
    #[serde(default)]
    is_public_domain: bool,
    #[serde(default)]
    primary_image: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist_display_name: String,
}

/// The object's picture, titled "Title · Artist"; `None` unless it is
/// Open Access (public domain) with an image.
///
/// # Errors
/// The answer is not an object.
pub fn parse_object(json: &[u8]) -> Result<Option<Remote>, OnlineError> {
    let object: Object =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    if !object.is_public_domain || object.primary_image.trim().is_empty() {
        return Ok(None);
    }
    let title = [object.title.trim(), object.artist_display_name.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    Ok(Some(Remote::new(object.primary_image.trim(), title)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from collectionapi.metmuseum.org answers (2026-12-10).
    const SEARCH: &str = r#"{"total":34722,"objectIDs":[340468,10181,892740,359362,335112,11181]}"#;
    const PAST_THE_END: &str = r#"{"total":34722,"objectIDs":null}"#;
    const PUBLIC: &str = r#"{"objectID":10181,"isHighlight":false,"accessionNumber":"29.35","isPublicDomain":true,
      "primaryImage":"https://images.metmuseum.org/CRDImages/ad/original/ap29.35.jpg",
      "primaryImageSmall":"https://images.metmuseum.org/CRDImages/ad/web-large/ap29.35.jpg","additionalImages":[],
      "department":"The American Wing","objectName":"Painting","title":"Landscape","culture":"American",
      "artistRole":"Artist","artistDisplayName":"Ralph Albert Blakelock","artistDisplayBio":"1847–1919","objectDate":"1885–95",
      "objectURL":"https://www.metmuseum.org/art/collection/search/10181"}"#;
    const RESTRICTED: &str = r#"{"objectID":892740,"isPublicDomain":false,"primaryImage":"","primaryImageSmall":"",
      "title":"Landscape","artistDisplayName":"I-han Chiang"}"#;

    #[test]
    fn reads_the_ids_of_a_search() {
        let search = Search::parse(SEARCH.as_bytes()).expect("search parses");
        assert_eq!(search.total, 34722);
        assert_eq!(search.ids().len(), 6);
        let past = Search::parse(PAST_THE_END.as_bytes()).expect("search parses");
        assert!(past.ids().is_empty());
        assert_eq!(past.total, 34722);
    }

    #[test]
    fn keeps_open_access_objects_only() {
        let public = parse_object(PUBLIC.as_bytes())
            .expect("object parses")
            .expect("public domain");
        assert_eq!(
            public.url,
            "https://images.metmuseum.org/CRDImages/ad/original/ap29.35.jpg"
        );
        assert_eq!(public.title, "Landscape · Ralph Albert Blakelock");
        assert_eq!(parse_object(RESTRICTED.as_bytes()), Ok(None));
        assert!(parse_object(br#"{"message":"ObjectID not found"}"#).is_ok_and(|o| o.is_none()));
    }

    #[test]
    fn asks_for_a_page_of_ids_with_images() {
        let query = search_query(" sunflowers ", 500);
        assert!(query.contains(&("q", "sunflowers".to_owned())));
        assert!(query.contains(&("hasImages", "true".to_owned())));
        assert!(query.contains(&("offset", "500".to_owned())));
        assert_eq!(object_url(10181), format!("{OBJECT_URL}/10181"));
    }
}
