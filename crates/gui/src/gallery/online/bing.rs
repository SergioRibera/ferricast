//! Bing's image of the day: the homepage archive lists the last eight,
//! no key needed.

use serde::Deserialize;

use super::{OnlineError, Remote};

/// The last eight images, newest first, as JSON.
pub const URL: &str = "https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=8";
const HOST: &str = "https://www.bing.com";

#[derive(Deserialize)]
struct Archive {
    images: Vec<Image>,
}

#[derive(Deserialize)]
struct Image {
    /// `/th?id=OHR.…_1920x1080.jpg&rf=…&pid=hp`, relative to Bing.
    url: String,
    /// `Fallow deer at dawn, Cheshire, England (© Ben Hall/…)`.
    #[serde(default)]
    copyright: String,
}

/// The archive's images.
///
/// # Errors
/// The answer is not the archive's JSON.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let archive: Archive =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(archive
        .images
        .into_iter()
        .filter(|image| !image.url.is_empty())
        .map(|image| {
            let url = if image.url.starts_with("http") {
                image.url
            } else {
                format!("{HOST}{}", image.url)
            };
            // The subject, without the photographer's credit.
            let title = image
                .copyright
                .split(" (©")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned();
            Remote::new(url, title)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from the live archive (2026-12-10).
    const FIXTURE: &str = r#"{"images":[{"startdate":"20261210","fullstartdate":"202612100800","enddate":"20261211","url":"/th?id=OHR.CheshireDeer_ROW9157355390_1920x1080.jpg&rf=LaDigue_1920x1080.jpg&pid=hp","urlbase":"/th?id=OHR.CheshireDeer_ROW9157355390","copyright":"Fallow deer at dawn, Cheshire, England (© Ben Hall/Nature Picture Library)","copyrightlink":"https://www.bing.com/search?q=fallow+deer&form=hpcapt","title":"Info","quiz":"/search?q=Bing+homepage+quiz","wp":true,"hsh":"a686db7c69be0908ae103a71d8ed34ee","drk":1,"top":1,"bot":1,"hs":[]}],"tooltips":{"loading":"Loading..."}}"#;

    #[test]
    fn reads_the_archive() {
        let images = parse(FIXTURE.as_bytes()).expect("fixture parses");
        assert_eq!(images.len(), 1);
        assert_eq!(
            images[0].url,
            "https://www.bing.com/th?id=OHR.CheshireDeer_ROW9157355390_1920x1080.jpg&rf=LaDigue_1920x1080.jpg&pid=hp"
        );
        assert_eq!(images[0].title, "Fallow deer at dawn, Cheshire, England");
    }

    #[test]
    fn rejects_other_answers() {
        assert!(parse(b"<html>").is_err());
    }
}
