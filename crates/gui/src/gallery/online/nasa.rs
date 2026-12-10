//! NASA's Astronomy Picture of the Day, as science.nasa.gov publishes it.
//!
//! APOD moved to science.nasa.gov, where each day is an `image-article`
//! post of the site's REST API; the featured media is the picture.
//! No key. (api.nasa.gov `planetary/apod` only answers 503 since: its
//! gateway can no longer reach the service behind it.)

use serde::Deserialize;

use super::{OnlineError, Remote};

pub const URL: &str = "https://science.nasa.gov/wp-json/wp/v2/image-article";
/// Pictures read per refresh: about a week of days.
const DAYS: u8 = 8;
/// The picture's `dynamicimage` size: large enough to cover 1440p.
const SIZE: &str = "w=2560&h=2560&fit=clip";

/// The newest APOD posts with their featured media.
#[must_use]
pub fn query() -> [(&'static str, String); 4] {
    [
        ("search", "APOD".to_owned()),
        ("per_page", DAYS.to_string()),
        ("_embed", "wp:featuredmedia".to_owned()),
        ("_fields", "title,_links,_embedded".to_owned()),
    ]
}

#[derive(Deserialize)]
struct Post {
    title: Rendered,
    #[serde(default, rename = "_embedded")]
    embedded: Option<Embedded>,
}

#[derive(Deserialize)]
struct Rendered {
    #[serde(default)]
    rendered: String,
}

#[derive(Deserialize)]
struct Embedded {
    #[serde(default, rename = "wp:featuredmedia")]
    media: Vec<Media>,
}

#[derive(Deserialize)]
struct Media {
    #[serde(default)]
    media_type: String,
    #[serde(default)]
    source_url: Option<String>,
}

/// The pictures of the answer, newest first: each APOD post's featured
/// image. Posts of the site's other series and posts without an image
/// are left out.
///
/// # Errors
/// The answer is not the REST API's list of posts.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let posts: Vec<Post> =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(posts
        .into_iter()
        .filter_map(|post| {
            let title = apod_title(&post.title.rendered)?;
            let media = post.embedded?.media.into_iter().next()?;
            let url = media.source_url.filter(|_| media.media_type == "image")?;
            Some(Remote::new(sized(&url), title))
        })
        .collect())
}

/// `APOD: 2026 December 10 &#8211; Toward the Galactic Center` →
/// `Toward the Galactic Center`; `None` for a post that is not an APOD.
fn apod_title(rendered: &str) -> Option<String> {
    let text = decode_entities(rendered);
    let rest = text.strip_prefix("APOD:")?;
    let title = rest.split_once(" – ").map_or(rest, |(_, title)| title);
    Some(title.trim().to_owned())
}

/// The picture at a size that covers the screen, through the site's
/// resizing service; other hosts are left as they are.
fn sized(url: &str) -> String {
    if url.contains("/dynamicimage/") && !url.contains('?') {
        format!("{url}?{SIZE}")
    } else {
        url.to_owned()
    }
}

/// The entities the site writes in rendered titles.
fn decode_entities(text: &str) -> String {
    text.replace("&#8211;", "–")
        .replace("&#8212;", "—")
        .replace("&#8216;", "‘")
        .replace("&#8217;", "’")
        .replace("&#8220;", "“")
        .replace("&#8221;", "”")
        .replace("&#038;", "&")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a science.nasa.gov answer (2026-12-10).
    const FIXTURE: &str = r#"[
      {"title":{"rendered":"APOD: 2026 December 10 &#8211; Toward the Galactic Center Roman"},
       "_embedded":{"wp:featuredmedia":[{"id":1535592,"media_type":"image","mime_type":"image/jpeg",
         "source_url":"https://assets.science.nasa.gov/dynamicimage/assets/science/cds/apod/apod/2026/december/STScI-01M91239P2E7R443PXVB8R7Y3H.jpg"}]}},
      {"title":{"rendered":"APOD: 2026 December 9 &#8211; Gaia Discovers Thousands of Potential Exoplanets"},
       "_embedded":{"wp:featuredmedia":[{"id":1533814,"media_type":"image","mime_type":"image/jpeg",
         "source_url":"https://assets.science.nasa.gov/dynamicimage/assets/science/cds/apod/apod/2026/december/aurora_variable_planetary_transits_offset_4K.jpg"}]}},
      {"title":{"rendered":"Hubble Spots a Spiral"},
       "_embedded":{"wp:featuredmedia":[{"media_type":"image","source_url":"https://assets.science.nasa.gov/dynamicimage/x.jpg"}]}},
      {"title":{"rendered":"APOD: 2026 December 7 &#8211; No picture"}}
    ]"#;

    #[test]
    fn reads_the_apod_posts_newest_first() {
        let pictures = parse(FIXTURE.as_bytes()).expect("fixture parses");
        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].title, "Toward the Galactic Center Roman");
        assert_eq!(
            pictures[0].url,
            "https://assets.science.nasa.gov/dynamicimage/assets/science/cds/apod/apod/2026/december/STScI-01M91239P2E7R443PXVB8R7Y3H.jpg?w=2560&h=2560&fit=clip"
        );
        assert_eq!(
            pictures[1].title,
            "Gaia Discovers Thousands of Potential Exoplanets"
        );
    }

    #[test]
    fn titles_lose_the_date_and_their_entities() {
        assert_eq!(
            apod_title("APOD: 2026 December 1 &#8211; M31&#8217;s Halo").as_deref(),
            Some("M31’s Halo")
        );
        assert_eq!(apod_title("Not an APOD"), None);
    }

    #[test]
    fn asks_for_a_week_with_the_pictures() {
        let query = query();
        assert!(query.contains(&("search", "APOD".to_owned())));
        assert!(query.contains(&("_embed", "wp:featuredmedia".to_owned())));
    }
}
