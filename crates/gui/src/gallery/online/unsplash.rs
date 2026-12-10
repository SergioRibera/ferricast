//! An Unsplash collection (`GET /collections/:id/photos`), with the
//! user's Access Key (`Authorization: Client-ID …`).

use serde::Deserialize;

use super::{OnlineError, Remote};

pub const API: &str = "https://api.unsplash.com";
/// The newest 30 landscape photos (30 is the page maximum).
pub const QUERY: [(&str, &str); 2] = [("per_page", "30"), ("orientation", "landscape")];
/// Size asked of the image CDN: wide enough for a 1440p screen, and the
/// `ixid` the API put in `urls.raw` stays, as its guidelines ask.
const SIZE: &str = "&w=2560&fit=max&fm=jpg&q=85";

#[derive(Deserialize)]
struct Photo {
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

/// The collection's photos, credited to their photographers.
///
/// # Errors
/// The answer is not a list of photos.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let photos: Vec<Photo> =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(photos
        .into_iter()
        .map(|photo| {
            let joiner = if photo.urls.raw.contains('?') {
                ""
            } else {
                "?"
            };
            Remote::new(
                format!("{}{joiner}{SIZE}", photo.urls.raw),
                format!("Photo by {} on Unsplash", photo.user.name),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like the documented photo object, trimmed.
    const FIXTURE: &str = r#"[{
      "id":"LBI7cgq3pbM","width":5245,"height":3497,"description":"A man drinking a coffee.","alt_description":null,
      "urls":{"raw":"https://images.unsplash.com/photo-1?ixid=abc","full":"https://images.unsplash.com/photo-1?ixid=abc&q=85","regular":"https://images.unsplash.com/photo-1?ixid=abc&w=1080","small":"…","thumb":"…"},
      "links":{"self":"…","html":"https://unsplash.com/photos/LBI7cgq3pbM","download":"…","download_location":"https://api.unsplash.com/photos/LBI7cgq3pbM/download"},
      "user":{"id":"x","username":"gilleslambert","name":"Gilles Lambert"}
    }]"#;

    #[test]
    fn reads_photos_with_credit() {
        let photos = parse(FIXTURE.as_bytes()).expect("fixture parses");
        assert_eq!(
            photos[0].url,
            "https://images.unsplash.com/photo-1?ixid=abc&w=2560&fit=max&fm=jpg&q=85"
        );
        assert_eq!(photos[0].title, "Photo by Gilles Lambert on Unsplash");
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
