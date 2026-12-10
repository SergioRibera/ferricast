//! Public-domain artworks of the Art Institute of Chicago that match a
//! search (`GET /api/v1/artworks/search`), shown through the museum's IIIF
//! image server. No key; the museum asks every request to carry an
//! `AIC-User-Agent` naming the client, and its image server refuses
//! requests without one.

use serde::Deserialize;

use super::{OnlineError, Remote, USER_AGENT};

pub const URL: &str = "https://api.artic.edu/api/v1/artworks/search";
pub const AGENT_HEADER: &str = "AIC-User-Agent";
/// The search a new source starts with.
pub const DEFAULT_SEARCH: &str = "landscape";
/// Artworks read per refresh. The museum asks to download images one at a
/// time and sparingly, so a day's worth is a dozen.
const LIMIT: usize = 12;
/// The search answers its first 1000 results only, in pages of `LIMIT`.
pub const LAST_PAGE: usize = 1000 / LIMIT;
/// The largest width the image server documents for public-domain works.
const IIIF_SIZE: &str = "full/1686,/0/default.jpg";
/// Where the images are when the answer does not say.
const IIIF_URL: &str = "https://www.artic.edu/iiif/2";

/// Page `page` of the public-domain artworks matching `search`; every
/// public-domain artwork when it is empty.
#[must_use]
pub fn query(search: &str, page: usize) -> Vec<(&'static str, String)> {
    let mut query = vec![
        ("query[term][is_public_domain]", "true".to_owned()),
        ("fields", "id,title,artist_title,image_id".to_owned()),
        ("limit", LIMIT.to_string()),
        ("page", page.to_string()),
    ];
    let search = search.trim();
    if !search.is_empty() {
        query.push(("q", search.to_owned()));
    }
    query
}

#[derive(Deserialize)]
struct Answer {
    pagination: Pagination,
    #[serde(default)]
    data: Vec<Artwork>,
    #[serde(default)]
    config: Option<Config>,
}

#[derive(Deserialize)]
struct Pagination {
    #[serde(default)]
    total_pages: usize,
}

#[derive(Deserialize)]
struct Artwork {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist_title: Option<String>,
    #[serde(default)]
    image_id: Option<String>,
}

#[derive(Deserialize)]
struct Config {
    iiif_url: String,
}

/// One page of search results.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub pictures: Vec<Remote>,
    /// Pages the whole search has, `LAST_PAGE` or not.
    pub total_pages: usize,
}

impl Page {
    /// The artworks of the answer that have an image, titled
    /// "Title · Artist".
    ///
    /// # Errors
    /// The answer is not a page of search results.
    pub fn parse(json: &[u8]) -> Result<Self, OnlineError> {
        let answer: Answer =
            serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
        let iiif = answer
            .config
            .map_or_else(|| IIIF_URL.to_owned(), |c| c.iiif_url);
        let iiif = iiif.trim_end_matches('/');
        let pictures = answer
            .data
            .into_iter()
            .filter_map(|art| {
                let image = art.image_id.filter(|id| !id.is_empty())?;
                let title = [art.title, art.artist_title]
                    .into_iter()
                    .flatten()
                    .map(|part| part.trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let mut remote = Remote::new(format!("{iiif}/{image}/{IIIF_SIZE}"), title);
                remote.auth = Some((AGENT_HEADER, USER_AGENT.to_owned()));
                Some(remote)
            })
            .collect();
        Ok(Self {
            pictures,
            total_pages: answer.pagination.total_pages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from an api.artic.edu answer (2026-12-10).
    const FIXTURE: &str = r#"{"preference":null,
      "pagination":{"total":62317,"limit":3,"offset":3,"total_pages":20773,"current_page":2},
      "data":[
        {"_score":49.805466,"id":146701,"title":"Mountain Brook","artist_title":"Albert Bierstadt","image_id":"d55b0cfc-0716-d6cd-3b38-5742903ce046"},
        {"_score":48.88568,"id":68792,"title":"A Marine","artist_title":"George Inness","image_id":"3d2d0842-312e-8d48-708b-d6adde0777bf"},
        {"_score":46.849915,"id":138,"title":"Flower Girl in Holland","artist_title":null,"image_id":"e72305c9-1a1c-8a36-7450-582619366338"},
        {"_score":40.1,"id":1,"title":"No picture","artist_title":"Someone","image_id":null}
      ],
      "info":{"license_text":"…","version":"1.16"},
      "config":{"iiif_url":"https://www.artic.edu/iiif/2","website_url":"https://www.artic.edu"}}"#;

    #[test]
    fn reads_artworks_with_an_image() {
        let page = Page::parse(FIXTURE.as_bytes()).expect("fixture parses");
        assert_eq!(page.total_pages, 20773);
        let titles: Vec<_> = page.pictures.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Mountain Brook · Albert Bierstadt",
                "A Marine · George Inness",
                "Flower Girl in Holland"
            ]
        );
        assert_eq!(
            page.pictures[1].url,
            "https://www.artic.edu/iiif/2/3d2d0842-312e-8d48-708b-d6adde0777bf/full/1686,/0/default.jpg"
        );
        assert_eq!(
            page.pictures[1].auth,
            Some((AGENT_HEADER, USER_AGENT.to_owned()))
        );
    }

    #[test]
    fn searches_public_domain_works_only() {
        let query = query(" landscape ", 3);
        assert!(query.contains(&("q", "landscape".to_owned())));
        assert!(query.contains(&("query[term][is_public_domain]", "true".to_owned())));
        assert!(query.contains(&("page", "3".to_owned())));
        assert!(!super::query("", 1).iter().any(|(k, _)| *k == "q"));
    }
}
