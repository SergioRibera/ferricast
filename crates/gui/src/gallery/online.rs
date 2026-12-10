//! Online gallery sources: list a provider's pictures, then download them.
//!
//! Each provider module turns the provider's answer into [`Remote`]
//! pictures and is tested against a recorded answer; [`Fetcher`] does
//! the HTTP with timeouts and size caps.

mod bing;
mod immich;
mod nasa;
mod unsplash;
mod webpage;

use std::fmt;
use std::time::Duration;

use super::SourceKind;

/// Longest wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for a whole request, picture downloads included.
const REQUEST_TIMEOUT: Duration = Duration::from_mins(1);
/// Largest listing (JSON or HTML) read.
const MAX_LISTING: usize = 8 * 1024 * 1024;

/// The online providers a source can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Bing,
    Nasa,
    Unsplash,
    Immich,
    WebPage,
}

impl Provider {
    pub const ALL: [Self; 5] = [
        Self::Bing,
        Self::Nasa,
        Self::Unsplash,
        Self::Immich,
        Self::WebPage,
    ];

    /// The name the menus and errors use.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bing => "Bing image of the day",
            Self::Nasa => "NASA picture of the day",
            Self::Unsplash => "Unsplash collection",
            Self::Immich => "Immich album",
            Self::WebPage => "Web page of images",
        }
    }

    /// Short name for "Couldn't reach …".
    #[must_use]
    pub const fn service(self) -> &'static str {
        match self {
            Self::Bing => "Bing",
            Self::Nasa => "NASA",
            Self::Unsplash => "Unsplash",
            Self::Immich => "the Immich server",
            Self::WebPage => "the web page",
        }
    }

    /// Whether the provider takes an API key, and whether it must have one.
    #[must_use]
    pub const fn key(self) -> KeyNeed {
        match self {
            Self::Bing | Self::WebPage => KeyNeed::None,
            Self::Nasa => KeyNeed::Optional,
            Self::Unsplash | Self::Immich => KeyNeed::Required,
        }
    }

    /// The kind of a new source of this provider, its fields empty.
    #[must_use]
    pub fn blank(self) -> SourceKind {
        match self {
            Self::Bing => SourceKind::Bing,
            Self::Nasa => SourceKind::Nasa,
            Self::Unsplash => SourceKind::Unsplash {
                collection: String::new(),
            },
            Self::Immich => SourceKind::Immich {
                server: String::new(),
                album: String::new(),
            },
            Self::WebPage => SourceKind::WebPage { url: String::new() },
        }
    }
}

/// Whether a provider takes an API key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyNeed {
    None,
    Optional,
    Required,
}

/// A picture a provider lists, not downloaded yet.
#[derive(Clone, PartialEq, Eq)]
pub struct Remote {
    pub url: String,
    /// What it shows, for the credit line.
    pub title: String,
    /// Header the download needs (Immich's API key).
    auth: Option<(&'static str, String)>,
}

impl Remote {
    fn new(url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: title.into(),
            auth: None,
        }
    }
}

impl fmt::Debug for Remote {
    /// Leaves the header out: it carries an API key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote")
            .field("url", &self.url)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// Why an online source could not be read. The text follows
/// "Couldn't reach <provider>: ".
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OnlineError {
    #[error("it needs an API key")]
    MissingKey,
    #[error("the key was refused")]
    KeyRefused,
    #[error("too many requests, it will try again later")]
    RateLimited,
    #[error("it answered {0}")]
    Status(u16),
    #[error("{0}")]
    Network(String),
    #[error("its answer could not be read ({0})")]
    Parse(String),
    #[error("{0}")]
    Input(String),
    #[error("no pictures found")]
    Empty,
    #[error("that is not a picture")]
    NotPicture,
    #[error("the picture is too large")]
    TooLarge,
    #[error("the picture could not be saved ({0})")]
    Cache(String),
}

impl From<reqwest::Error> for OnlineError {
    fn from(e: reqwest::Error) -> Self {
        // The URL can carry a key; the message never shows it.
        let e = e.without_url();
        if e.is_timeout() {
            Self::Network("it did not answer in time".to_owned())
        } else if e.is_connect() {
            Self::Network("no connection".to_owned())
        } else {
            Self::Network(e.to_string())
        }
    }
}

/// The HTTP client gallery sources share.
#[derive(Clone, Debug)]
pub struct Fetcher {
    client: reqwest::Client,
}

impl Fetcher {
    /// # Errors
    /// The TLS backend could not start.
    pub fn new() -> Result<Self, OnlineError> {
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("ferricast/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(OnlineError::from)?;
        Ok(Self { client })
    }

    /// The body of `request`, at most `max` bytes, after checking the status.
    async fn body(
        &self,
        request: reqwest::RequestBuilder,
        max: usize,
    ) -> Result<(Vec<u8>, Option<String>), OnlineError> {
        let mut response = request.send().await?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(OnlineError::KeyRefused);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(OnlineError::RateLimited);
        }
        if !status.is_success() {
            return Err(OnlineError::Status(status.as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|len| usize::try_from(len).map_or(true, |len| len > max))
        {
            return Err(OnlineError::TooLarge);
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_ascii_lowercase);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > max {
                return Err(OnlineError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok((body, content_type))
    }

    async fn listing(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>, OnlineError> {
        self.body(request, MAX_LISTING).await.map(|(body, _)| body)
    }

    /// Download `remote`'s bytes.
    ///
    /// # Errors
    /// The request failed, the answer is not a picture or is over `max`.
    pub async fn picture(&self, remote: &Remote, max: usize) -> Result<Vec<u8>, OnlineError> {
        let mut request = self.client.get(&remote.url);
        if let Some((name, value)) = &remote.auth {
            request = request.header(*name, value);
        }
        let (body, content_type) = self.body(request, max).await?;
        if content_type
            .is_some_and(|t| !t.starts_with("image/") && !t.starts_with("application/octet-stream"))
        {
            return Err(OnlineError::NotPicture);
        }
        Ok(body)
    }

    /// The pictures `source` lists now. `key` is its API key, if any.
    ///
    /// # Errors
    /// The provider could not be reached or its answer read, or a key it
    /// needs is missing.
    pub async fn list(
        &self,
        source: &SourceKind,
        key: Option<&str>,
    ) -> Result<Vec<Remote>, OnlineError> {
        let need = source.provider().map_or(KeyNeed::None, Provider::key);
        if need == KeyNeed::Required && key.is_none_or(str::is_empty) {
            return Err(OnlineError::MissingKey);
        }
        let remotes = match source {
            SourceKind::Folder { .. } => Vec::new(),
            SourceKind::Bing => bing::parse(&self.listing(self.client.get(bing::URL)).await?)?,
            SourceKind::Nasa => {
                let request = self
                    .client
                    .get(nasa::URL)
                    .query(&nasa::query())
                    // api.data.gov takes the key as a header, which keeps it
                    // out of URLs (and of any error that quotes one).
                    .header(
                        "X-Api-Key",
                        key.filter(|k| !k.is_empty()).unwrap_or(nasa::DEMO_KEY),
                    );
                nasa::parse(&self.listing(request).await?)?
            }
            SourceKind::Unsplash { collection } => {
                let id = unsplash::collection_id(collection)?;
                let request = self
                    .client
                    .get(format!("{}/collections/{id}/photos", unsplash::API))
                    .query(&unsplash::QUERY)
                    .header("Accept-Version", "v1")
                    .header(
                        "Authorization",
                        format!("Client-ID {}", key.unwrap_or_default()),
                    );
                unsplash::parse(&self.listing(request).await?)?
            }
            SourceKind::Immich { server, album } => {
                let server = immich::Server::parse(server)?;
                let album = immich::album_id(album)?;
                let key = key.unwrap_or_default();
                let request = self
                    .client
                    .post(server.search_url())
                    .header(immich::KEY_HEADER, key)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(immich::search_body(&album));
                immich::parse(&self.listing(request).await?, &server, key)?
            }
            SourceKind::WebPage { url } => {
                let base = webpage::page_url(url)?;
                let html = self.listing(self.client.get(base.clone())).await?;
                webpage::parse(&String::from_utf8_lossy(&html), &base)
            }
        };
        if remotes.is_empty() {
            return Err(OnlineError::Empty);
        }
        Ok(remotes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the live providers that need no key:
    /// `cargo test -p ferricast-gui -- --ignored live_providers`.
    #[tokio::test]
    #[ignore = "talks to bing.com, api.nasa.gov and wikipedia.org"]
    async fn live_providers() {
        let fetcher = Fetcher::new().expect("client builds");
        let bing = fetcher
            .list(&SourceKind::Bing, None)
            .await
            .expect("Bing answers");
        let picture = fetcher
            .picture(&bing[0], 40 << 20)
            .await
            .expect("Bing image downloads");
        assert!(super::super::picture::dimensions(&picture).is_some_and(|(w, _)| w >= 1280));
        let page = SourceKind::WebPage {
            url: "en.wikipedia.org/wiki/Salar_de_Uyuni".to_owned(),
        };
        assert!(
            !fetcher
                .list(&page, None)
                .await
                .expect("the page answers")
                .is_empty()
        );
        // APOD is often down; this one only reports.
        match fetcher.list(&SourceKind::Nasa, None).await {
            Ok(days) => assert!(!days.is_empty()),
            Err(e) => tracing::warn!("APOD: {e}"),
        }
    }
}
