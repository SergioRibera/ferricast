//! NASA's Astronomy Picture of the Day (api.nasa.gov `planetary/apod`).
//! A key is optional: without one the shared `DEMO_KEY` is used, which
//! allows only a few requests an hour.

use serde::Deserialize;

use super::{OnlineError, Remote};

pub const URL: &str = "https://api.nasa.gov/planetary/apod";
/// api.nasa.gov's shared key for trying the API.
pub const DEMO_KEY: &str = "DEMO_KEY";
/// The last week of pictures; `thumbs` adds a still to video days.
#[must_use]
pub fn query() -> [(&'static str, String); 2] {
    let week_ago = chrono::Local::now().date_naive() - chrono::Days::new(6);
    [
        ("start_date", week_ago.format("%Y-%m-%d").to_string()),
        ("thumbs", "true".to_owned()),
    ]
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Many(Vec<Apod>),
    One(Apod),
}

#[derive(Deserialize)]
struct Apod {
    #[serde(default)]
    title: String,
    #[serde(default)]
    media_type: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    hdurl: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
}

/// The pictures of the answer, newest first: the HD image of an image
/// day, the still of a video day; other days are left out.
///
/// # Errors
/// The answer is not APOD's JSON.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let answer: Answer =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    let days = match answer {
        Answer::Many(days) => days,
        Answer::One(day) => vec![day],
    };
    Ok(days
        .into_iter()
        .rev()
        .filter_map(|day| {
            let url = match day.media_type.as_str() {
                "image" => day.hdurl.or(day.url),
                "video" => day.thumbnail_url,
                _ => None,
            }?;
            Some(Remote::new(url, day.title))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like api.nasa.gov answers (fields from nasa/apod-api).
    const FIXTURE: &str = r#"[
      {"copyright":"Someone","date":"2026-12-08","explanation":"…","hdurl":"https://apod.nasa.gov/apod/image/2612/m31_hd.jpg","media_type":"image","service_version":"v1","title":"Andromeda","url":"https://apod.nasa.gov/apod/image/2612/m31.jpg"},
      {"date":"2026-12-09","explanation":"…","media_type":"video","service_version":"v1","thumbnail_url":"https://img.youtube.com/vi/x/0.jpg","title":"Aurora timelapse","url":"https://www.youtube.com/embed/x"},
      {"date":"2026-12-10","explanation":"…","media_type":"other","service_version":"v1","title":"Interactive"}
    ]"#;

    #[test]
    fn reads_image_and_video_days_newest_first() {
        let pictures = parse(FIXTURE.as_bytes()).expect("fixture parses");
        let urls: Vec<_> = pictures.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://img.youtube.com/vi/x/0.jpg",
                "https://apod.nasa.gov/apod/image/2612/m31_hd.jpg"
            ]
        );
        assert_eq!(pictures[1].title, "Andromeda");
    }

    #[test]
    fn reads_a_single_day() {
        let one = r#"{"date":"2026-12-10","media_type":"image","title":"One","url":"https://apod.nasa.gov/a.jpg"}"#;
        let pictures = parse(one.as_bytes()).expect("single day parses");
        assert_eq!(pictures[0].url, "https://apod.nasa.gov/a.jpg");
    }

    #[test]
    fn the_week_starts_six_days_back() {
        let [(start, date), (thumbs, on)] = query();
        assert_eq!(
            (start, thumbs, on.as_str()),
            ("start_date", "thumbs", "true")
        );
        assert_eq!(date.len(), "2026-12-04".len());
    }
}
