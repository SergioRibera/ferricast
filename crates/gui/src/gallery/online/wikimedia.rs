//! Wikimedia Commons' Picture of the day, read from the Commons Action
//! API: each day's `Template:Potd/YYYY-MM-DD` page embeds that day's file,
//! and one `generator=images` query returns the files of a whole week with
//! a screen-sized rendition and their description and author. No key;
//! Wikimedia asks for a User-Agent naming the client and a contact, which
//! the shared client sends.

use chrono::{Days, NaiveDate};
use serde::Deserialize;

use super::{OnlineError, Remote};

pub const URL: &str = "https://commons.wikimedia.org/w/api.php";
/// Days read per refresh: about a week.
const DAYS: u64 = 8;
/// Width asked of the thumbnail service: it answers with the nearest
/// standard rendition at least this wide (3840), or the original file when
/// that is smaller, never the multi-hundred-megabyte original of a large one.
const WIDTH: &str = "2560";
/// Longest description kept for the credit line.
const MAX_DESCRIPTION: usize = 120;
/// Longest author kept: longer ones are license notices, not names.
const MAX_ARTIST: usize = 40;

/// The query for the pictures of the `DAYS` days up to `today`.
#[must_use]
pub fn query(today: NaiveDate) -> [(&'static str, String); 10] {
    let titles = (0..DAYS)
        .filter_map(|back| today.checked_sub_days(Days::new(back)))
        .map(|day| format!("Template:Potd/{}", day.format("%Y-%m-%d")))
        .collect::<Vec<_>>()
        .join("|");
    [
        ("action", "query".to_owned()),
        ("format", "json".to_owned()),
        ("formatversion", "2".to_owned()),
        ("titles", titles),
        ("generator", "images".to_owned()),
        ("gimlimit", "50".to_owned()),
        ("prop", "imageinfo".to_owned()),
        ("iiprop", "url|mime|extmetadata".to_owned()),
        ("iiextmetadatafilter", "ImageDescription|Artist".to_owned()),
        ("iiurlwidth", WIDTH.to_owned()),
    ]
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    query: Option<Query>,
}

#[derive(Deserialize)]
struct Query {
    #[serde(default)]
    pages: Vec<Page>,
}

#[derive(Deserialize)]
struct Page {
    title: String,
    #[serde(default)]
    imageinfo: Vec<ImageInfo>,
}

#[derive(Deserialize)]
struct ImageInfo {
    #[serde(default)]
    thumburl: Option<String>,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    extmetadata: Metadata,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Metadata {
    #[serde(default)]
    image_description: Option<Value>,
    #[serde(default)]
    artist: Option<Value>,
}

#[derive(Deserialize)]
struct Value {
    value: String,
}

/// The week's pictures, each titled "description · author".
///
/// # Errors
/// The answer is not the Action API's query result.
pub fn parse(json: &[u8]) -> Result<Vec<Remote>, OnlineError> {
    let answer: Answer =
        serde_json::from_slice(json).map_err(|e| OnlineError::Parse(e.to_string()))?;
    Ok(answer
        .query
        .map(|q| q.pages)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|page| {
            let info = page.imageinfo.into_iter().next()?;
            if !info.mime.starts_with("image/") {
                return None;
            }
            let url = info.thumburl?;
            let description = info
                .extmetadata
                .image_description
                .map(|d| description(&d.value))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| file_name(&page.title));
            let title = match info.extmetadata.artist.and_then(|a| artist(&a.value)) {
                Some(artist) => format!("{description} · {artist}"),
                None => description,
            };
            Some(Remote::new(url, title))
        })
        .collect())
}

/// The first sentence of the first line of a description, as text.
fn description(html: &str) -> String {
    let first_line = html
        .lines()
        .next()
        .unwrap_or_default()
        .split("<br")
        .next()
        .unwrap_or_default();
    let text = plain(first_line);
    let sentence = text.split(". ").next().unwrap_or_default();
    shorten(sentence.trim().trim_end_matches('.'), MAX_DESCRIPTION)
}

/// The author's name, unless the field holds a license notice instead.
fn artist(html: &str) -> Option<String> {
    let name = plain(html);
    let name = name.trim().trim_end_matches('.');
    (!name.is_empty() && name.chars().count() <= MAX_ARTIST).then(|| name.to_owned())
}

/// `File:Chimney Rock Trail 009.jpg` → `Chimney Rock Trail 009`.
fn file_name(title: &str) -> String {
    let name = title.strip_prefix("File:").unwrap_or(title);
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_owned()
}

/// `text` cut at a word to at most `max` characters, with an ellipsis.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ']))
}

/// The text of an HTML fragment: tags dropped, common entities decoded,
/// whitespace collapsed.
fn plain(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a commons.wikimedia.org answer (2026-12-10).
    const FIXTURE: &str = r#"{"batchcomplete":true,"query":{"pages":[
      {"pageid":35086910,"ns":6,"title":"File:2014 Kłodzko, kościół Matki Bożej Różańcowej 32.JPG","imagerepository":"local",
       "imageinfo":[{"thumburl":"https://upload.wikimedia.org/wikipedia/commons/c/c9/2014_K%C5%82odzko%2C_ko%C5%9Bci%C3%B3%C5%82_Matki_Bo%C5%BCej_R%C3%B3%C5%BCa%C5%84cowej_32.JPG?utm_source=commons.wikimedia.org&utm_campaign=imageinfo&utm_content=thumbnail_unscaled","thumbwidth":2560,"thumbheight":4429,
         "url":"https://upload.wikimedia.org/wikipedia/commons/c/c9/2014_K%C5%82odzko%2C_ko%C5%9Bci%C3%B3%C5%82_Matki_Bo%C5%BCej_R%C3%B3%C5%BCa%C5%84cowej_32.JPG?utm_source=commons.wikimedia.org&utm_campaign=imageinfo&utm_content=original",
         "extmetadata":{"ImageDescription":{"value":"Our Lady of the Rosary church in Kłodzko","source":"commons-desc-page"},
           "Artist":{"value":"<a href=\"//commons.wikimedia.org/wiki/User:Jacek_Halicki\" title=\"User:Jacek Halicki\">Jacek Halicki</a>","source":"commons-desc-page"}},
         "mime":"image/jpeg"}]},
      {"pageid":0,"ns":6,"title":"File:A member of the ATS (Auxiliary Territorial Service) serving with a 3.7-inch anti-aircraft gun battery, December 1942. TR452.jpg","imagerepository":"local",
       "imageinfo":[{"thumburl":"https://upload.wikimedia.org/wikipedia/commons/0/08/TR452.jpg","mime":"image/jpeg",
         "extmetadata":{"Artist":{"value":"<div class=\"fn value\">\nMalindine E G (Lt), Tanner (Lt), War Office official photographer</div>"},
           "ImageDescription":{"value":"<i>A member of the ATS (Auxiliary Territorial Service) serving with a 3.7-inch anti-aircraft gun battery, December 1942.</i><br>\nAn ATS spotter with binoculars at the anti-aircraft command post."}}}]},
      {"pageid":181641872,"ns":6,"title":"File:Vegetables Tea Fields Nilgiris Nov25 A7CR 09820-4 HDR1.jpg","imagerepository":"local",
       "imageinfo":[{"size":70986021,"width":9429,"height":6286,
         "thumburl":"https://thumb.wikimedia.org/wikipedia/commons/thumb/c/c5/Vegetables_Tea_Fields_Nilgiris_Nov25_A7CR_09820-4_HDR1.jpg/3840px-Vegetables_Tea_Fields_Nilgiris_Nov25_A7CR_09820-4_HDR1.jpg?utm_source=commons.wikimedia.org&utm_campaign=imageinfo&utm_content=thumbnail","thumbwidth":2560,"thumbheight":1707,
         "url":"https://upload.wikimedia.org/wikipedia/commons/c/c5/Vegetables_Tea_Fields_Nilgiris_Nov25_A7CR_09820-4_HDR1.jpg",
         "extmetadata":{"ImageDescription":{"value":"Vegetable fields in foreground and tea plantations above Yellanalli, Ketti Valley. Light green tea - fresh leaves ready for plucking; dark green - old leaves"},
           "Artist":{"value":"<table class=\"toccolours\"><tbody><tr class=\"plainlinks\"><td><a href=\"https://upload.wikimedia.org/x.jpg\">This Photo</a> was taken by <i><b><span class=\"licensetpl_attr\"><a href=\"//commons.wikimedia.org/wiki/User:Tagooty\">Timothy A. Gonsalves</a></span></b></i>.  Feel free to use my photos, but please mention me as the author.</td></tr></tbody></table>"}},
         "mime":"image/jpeg"}]},
      {"pageid":1,"ns":6,"title":"File:Painted Francolin in Bhigwan August 2025.jpg","imagerepository":"local",
       "imageinfo":[{"thumburl":"https://thumb.wikimedia.org/wikipedia/commons/thumb/5/55/Painted_Francolin.jpg/3840px-Painted_Francolin.jpg","mime":"image/jpeg",
         "extmetadata":{"ImageDescription":{"value":"Painted Francolin (<i><a href=\"https://en.wikipedia.org/wiki/Francolinus_pictus\" class=\"extiw\" title=\"w:Francolinus pictus\">Francolinus pictus</a></i>) in Bhigwan"},
           "Artist":{"value":"<bdi><a href=\"https://www.wikidata.org/wiki/Q34788025\" class=\"extiw\" title=\"d:Q34788025\"><span title=\"German photographer and mathematician\">Dietmar Rabich</span></a></bdi>"}}}]},
      {"pageid":2,"ns":6,"title":"File:Some clip.webm","imageinfo":[{"thumburl":"https://upload.wikimedia.org/x.webm.jpg","mime":"video/webm"}]}
    ]}}"#;

    #[test]
    fn reads_the_week_with_descriptions_and_authors() {
        let pictures = parse(FIXTURE.as_bytes()).expect("fixture parses");
        let titles: Vec<_> = pictures.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Our Lady of the Rosary church in Kłodzko · Jacek Halicki",
                "A member of the ATS (Auxiliary Territorial Service) serving with a 3.7-inch anti-aircraft gun battery, December 1942",
                "Vegetable fields in foreground and tea plantations above Yellanalli, Ketti Valley",
                "Painted Francolin (Francolinus pictus) in Bhigwan · Dietmar Rabich",
            ]
        );
        assert!(
            pictures[2].url.contains("/3840px-"),
            "a rendition, not the 70 MB original: {}",
            pictures[2].url
        );
    }

    #[test]
    fn an_answer_without_pages_is_empty() {
        assert_eq!(parse(br#"{"batchcomplete":true}"#), Ok(Vec::new()));
        assert!(parse(b"<html>").is_err());
    }

    #[test]
    fn asks_for_the_last_eight_days() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).expect("valid date");
        let query = query(today);
        let titles = &query
            .iter()
            .find(|(k, _)| *k == "titles")
            .expect("titles")
            .1;
        assert_eq!(
            titles,
            "Template:Potd/2026-12-03|Template:Potd/2026-12-02|Template:Potd/2026-12-01|Template:Potd/2026-11-30|Template:Potd/2026-11-29|Template:Potd/2026-11-28|Template:Potd/2026-11-27|Template:Potd/2026-11-26"
        );
    }

    #[test]
    fn long_texts_are_cut_at_a_word() {
        assert_eq!(shorten("one two three", 9), "one two…");
        assert_eq!(shorten("short", 9), "short");
        assert_eq!(file_name("File:Chimney Rock 009.jpg"), "Chimney Rock 009");
    }
}
