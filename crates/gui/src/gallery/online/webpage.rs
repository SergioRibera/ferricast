//! The pictures of a web page: its share image (`og:image`,
//! `twitter:image`) and its `<img>` elements, as absolute URLs. Images
//! the page itself draws small (icons, avatars, tracking pixels) are
//! left out; the refresh drops downloads smaller than a screen picture.

use reqwest::Url;

use super::{OnlineError, Remote};

/// Narrowest picture a page may declare (`width`/`height` attributes).
const MIN_DECLARED: u32 = 400;
/// Most pictures taken from one page.
const MAX_PICTURES: usize = 100;

/// The page address in `input`, `https://` assumed when it has none.
///
/// # Errors
/// Not a web address.
pub fn page_url(input: &str) -> Result<Url, OnlineError> {
    let input = input.trim();
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    Url::parse(&with_scheme)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
        .ok_or_else(|| OnlineError::Input("that is not a web address".to_owned()))
}

/// The picture URLs of `html`, resolved against `base`, share images first.
#[must_use]
pub fn parse(html: &str, base: &Url) -> Vec<Remote> {
    let mut shared = Vec::new();
    let mut inline = Vec::new();
    for tag in Tags::new(html) {
        match tag.name.as_str() {
            "meta" => {
                let property = tag.attr("property").or_else(|| tag.attr("name"));
                if property.is_some_and(|p| {
                    matches!(
                        p.to_ascii_lowercase().as_str(),
                        "og:image" | "og:image:url" | "og:image:secure_url" | "twitter:image"
                    )
                }) && let Some(content) = tag.attr("content")
                {
                    shared.push(content.to_owned());
                }
            }
            "img" => {
                let too_small = ["width", "height"].iter().any(|dim| {
                    tag.attr(dim)
                        .and_then(|v| v.trim().trim_end_matches("px").parse::<u32>().ok())
                        .is_some_and(|px| px < MIN_DECLARED)
                });
                if too_small {
                    continue;
                }
                let source = tag
                    .attr("srcset")
                    .or_else(|| tag.attr("data-srcset"))
                    .and_then(largest_candidate)
                    .or_else(|| tag.attr("data-src"))
                    .or_else(|| tag.attr("src"));
                if let Some(source) = source {
                    inline.push(source.to_owned());
                }
            }
            _ => {}
        }
    }
    let mut seen = std::collections::HashSet::new();
    shared
        .into_iter()
        .chain(inline)
        .filter_map(|src| resolve(base, &src))
        .filter(|url| seen.insert(url.clone()))
        .take(MAX_PICTURES)
        .map(|url| Remote::new(url, ""))
        .collect()
}

/// `src` as an absolute picture URL; `None` for inline data and vector
/// art.
fn resolve(base: &Url, src: &str) -> Option<String> {
    let src = decode_entities(src.trim());
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }
    let url = base.join(&src).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let vector = std::path::Path::new(url.path())
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("ico"));
    if vector {
        return None;
    }
    Some(url.into())
}

/// The candidate of a `srcset` with the largest width (or density).
fn largest_candidate(srcset: &str) -> Option<&str> {
    srcset
        .split(',')
        .filter_map(|candidate| {
            let mut parts = candidate.split_whitespace();
            let url = parts.next()?;
            let size = parts
                .next()
                .and_then(|d| d.trim_end_matches(['w', 'x']).parse::<f32>().ok())
                .unwrap_or(1.);
            Some((url, size))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(url, _)| url)
}

/// The few entities that show up in attribute URLs.
fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// One start tag: its lower-case name and attributes.
struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find_map(|(k, v)| (k == name).then_some(v.as_str()))
    }
}

/// The start tags of an HTML document, comments and scripts skipped.
struct Tags<'a> {
    rest: &'a str,
}

impl<'a> Tags<'a> {
    const fn new(html: &'a str) -> Self {
        Self { rest: html }
    }

    /// Skip past `end`, or to the end of the document.
    fn skip_past(&mut self, end: &str) {
        self.rest = self
            .rest
            .find(end)
            .map_or("", |i| &self.rest[i + end.len()..]);
    }
}

impl Iterator for Tags<'_> {
    type Item = Tag;

    fn next(&mut self) -> Option<Tag> {
        loop {
            let start = self.rest.find('<')?;
            self.rest = &self.rest[start + 1..];
            if self.rest.starts_with("!--") {
                self.skip_past("-->");
                continue;
            }
            let name_len = self
                .rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .unwrap_or(self.rest.len());
            if name_len == 0 {
                continue;
            }
            let name = self.rest[..name_len].to_ascii_lowercase();
            self.rest = &self.rest[name_len..];
            let (attrs, consumed) = attributes(self.rest);
            self.rest = &self.rest[consumed..];
            if matches!(name.as_str(), "script" | "style") {
                self.skip_past(&format!("</{name}"));
            }
            return Some(Tag { name, attrs });
        }
    }
}

/// The attributes up to the closing `>`, and how many bytes that took.
fn attributes(text: &str) -> (Vec<(String, String)>, usize) {
    let bytes = text.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    let skip_space = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b'/') {
            *i += 1;
        }
    };
    loop {
        skip_space(&mut i);
        if i >= bytes.len() {
            return (attrs, i);
        }
        if bytes[i] == b'>' {
            return (attrs, i + 1);
        }
        let key_start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
            && !bytes[i].is_ascii_whitespace()
        {
            i += 1;
        }
        let key = text[key_start..i].to_ascii_lowercase();
        skip_space(&mut i);
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                let value_start = i + 1;
                let end = bytes[value_start..]
                    .iter()
                    .position(|b| *b == quote)
                    .map_or(bytes.len(), |p| value_start + p);
                text[value_start..end].clone_into(&mut value);
                i = (end + 1).min(bytes.len());
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                text[value_start..i].clone_into(&mut value);
            }
        }
        if !key.is_empty() {
            attrs.push((key, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html>
<html><head>
  <meta property="og:image" content="/share/cover.jpg">
  <meta name="twitter:image" content="https://cdn.example/cover.jpg?x=1&amp;y=2">
  <script>var s = "<img src='/not-a-tag.jpg'>";</script>
  <!-- <img src="/commented.jpg"> -->
</head><body>
  <img src="/icons/logo.svg" alt="logo">
  <img src="avatar.png" width="48" height="48">
  <img src='photos/lake.jpg' width="1600">
  <IMG data-src="//cdn.example/forest.webp" src="placeholder.gif" height=900>
  <img srcset="small.jpg 480w, large.jpg 1920w, medium.jpg 1024w" src="small.jpg">
  <img src="data:image/png;base64,AAAA">
  <img src="/share/cover.jpg">
</body></html>"#;

    #[test]
    fn collects_share_and_page_pictures() {
        let base = Url::parse("https://example.com/gallery/index.html").expect("valid url");
        let urls: Vec<_> = parse(PAGE, &base).into_iter().map(|r| r.url).collect();
        assert_eq!(
            urls,
            [
                "https://example.com/share/cover.jpg",
                "https://cdn.example/cover.jpg?x=1&y=2",
                "https://example.com/gallery/photos/lake.jpg",
                "https://cdn.example/forest.webp",
                "https://example.com/gallery/large.jpg",
            ]
        );
    }

    #[test]
    fn page_addresses_get_a_scheme() {
        assert_eq!(
            page_url(" example.com/photos ").map(String::from),
            Ok("https://example.com/photos".to_owned())
        );
        assert!(page_url("ftp://example.com").is_err());
        assert!(page_url("").is_err());
    }

    #[test]
    fn unterminated_markup_does_not_loop() {
        let base = Url::parse("https://example.com/").expect("valid url");
        assert!(parse("<img src=\"a.jpg", &base).len() <= 1);
        assert!(parse("<!-- never closed <img src=a.jpg>", &base).is_empty());
        assert!(parse("<", &base).is_empty());
    }
}
