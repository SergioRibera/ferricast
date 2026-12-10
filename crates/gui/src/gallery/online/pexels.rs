//! Pexels photos, with the user's API key (`Authorization: <key>`): the
//! curated selection, or a search when the source has one. Pexels asks
//! that each photo credit its photographer ("Photo by … on Pexels").

use serde::Deserialize;

use super::{OnlineError, Remote};

const API: &str = "https://api.pexels.com/v1";
/// Photos read per refresh (the API's page maximum is 80).
const PER_PAGE: &str = "40";
/// Size asked of the image CDN: wide enough for a 1440p screen.
const SIZE: &str = "auto=compress&cs=tinysrgb&w=2560";

/// The request for `search`: the curated photos when it is empty, else
/// the landscape photos it finds.
#[must_use]
pub fn request(search: &str) -> (String, Vec<(&'static str, String)>) {
    let search = search.trim();
    if search.is_empty() {
        (
            format!("{API}/curated"),
            vec![("per_page", PER_PAGE.to_owned())],
        )
    } else {
        (
            format!("{API}/search"),
            vec![
                ("query", search.to_owned()),
                ("orientation", "landscape".to_owned()),
                ("per_page", PER_PAGE.to_owned()),
            ],
        )
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    photos: Vec<Photo>,
}

#[derive(Deserialize)]
struct Photo {
    #[serde(default)]
    photographer: String,
    src: Src,
}

#[derive(Deserialize)]
struct Src {
    original: String,
}

/// The photos of the answer, credited to their photographers.
///
/// # Errors
/// The answer is not a page of photos.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let answer: Answer =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(answer
        .photos
        .into_iter()
        .map(|photo| {
            let joiner = if photo.src.original.contains('?') {
                '&'
            } else {
                '?'
            };
            let photographer = photo.photographer.trim();
            let credit = if photographer.is_empty() {
                "Photo on Pexels".to_owned()
            } else {
                format!("Photo by {photographer} on Pexels")
            };
            Remote::new(format!("{}{joiner}{SIZE}", photo.src.original), credit)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like the documented photo object, trimmed.
    const FIXTURE: &str = r##"{"page":1,"per_page":1,"photos":[{
      "id":2014422,"width":3024,"height":3024,"url":"https://www.pexels.com/photo/brown-rocks-during-golden-hour-2014422/",
      "photographer":"Joey Farina","photographer_url":"https://www.pexels.com/@joey","photographer_id":680589,
      "avg_color":"#978E82",
      "src":{"original":"https://images.pexels.com/photos/2014422/pexels-photo-2014422.jpeg",
        "large2x":"https://images.pexels.com/photos/2014422/pexels-photo-2014422.jpeg?auto=compress&cs=tinysrgb&dpr=2&h=650&w=940",
        "large":"https://images.pexels.com/photos/2014422/pexels-photo-2014422.jpeg?auto=compress&cs=tinysrgb&h=650&w=940",
        "tiny":"https://images.pexels.com/photos/2014422/pexels-photo-2014422.jpeg?auto=compress&cs=tinysrgb&dpr=1&fit=crop&h=200&w=280"},
      "liked":false,"alt":"Brown Rocks During Golden Hour"}],
      "next_page":"https://api.pexels.com/v1/curated/?page=2&per_page=1"}"##;

    #[test]
    fn reads_photos_with_credit() {
        let photos = parse(FIXTURE.as_bytes()).expect("fixture parses");
        assert_eq!(
            photos[0].url,
            "https://images.pexels.com/photos/2014422/pexels-photo-2014422.jpeg?auto=compress&cs=tinysrgb&w=2560"
        );
        assert_eq!(photos[0].title, "Photo by Joey Farina on Pexels");
        assert_eq!(parse(br#"{"page":1,"photos":[]}"#), Ok(Vec::new()));
    }

    #[test]
    fn curated_without_a_search() {
        assert_eq!(request(" ").0, "https://api.pexels.com/v1/curated");
        let (url, query) = request("mountains");
        assert_eq!(url, "https://api.pexels.com/v1/search");
        assert!(query.contains(&("query", "mountains".to_owned())));
        assert!(query.contains(&("orientation", "landscape".to_owned())));
    }
}
