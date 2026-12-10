//! Online gallery sources: list a provider's pictures, then download them.
//!
//! Each provider module turns the provider's answer into [`Remote`]
//! pictures and is tested against a recorded answer; [`Fetcher`] does
//! the HTTP with timeouts and size caps.

mod artic;
mod bing;
mod immich;
mod met;
mod nasa;
mod pexels;
mod unsplash;
mod webpage;
mod wikimedia;

use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use super::SourceKind;

/// Longest wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for a whole request, picture downloads included.
const REQUEST_TIMEOUT: Duration = Duration::from_mins(1);
/// Largest listing (JSON or HTML) read.
const MAX_LISTING: usize = 8 * 1024 * 1024;
/// How ferricast introduces itself: Wikimedia and the Art Institute of
/// Chicago ask clients to name themselves and a way to reach them.
const USER_AGENT: &str = concat!(
    "ferricast/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/SergioRibera/ferricast)"
);

/// The online providers a source can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Bing,
    Nasa,
    Wikimedia,
    ArtInstitute,
    Met,
    Unsplash,
    Pexels,
    Immich,
    WebPage,
}

impl Provider {
    pub const ALL: [Self; 9] = [
        Self::Bing,
        Self::Nasa,
        Self::Wikimedia,
        Self::ArtInstitute,
        Self::Met,
        Self::Unsplash,
        Self::Pexels,
        Self::Immich,
        Self::WebPage,
    ];

    /// The name the menus and errors use.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bing => "Bing image of the day",
            Self::Nasa => "NASA picture of the day",
            Self::Wikimedia => "Wikimedia Commons picture of the day",
            Self::ArtInstitute => "Art Institute of Chicago",
            Self::Met => "The Met collection",
            Self::Unsplash => "Unsplash collection",
            Self::Pexels => "Pexels photos",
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
            Self::Wikimedia => "Wikimedia Commons",
            Self::ArtInstitute => "the Art Institute of Chicago",
            Self::Met => "The Met",
            Self::Unsplash => "Unsplash",
            Self::Pexels => "Pexels",
            Self::Immich => "the Immich server",
            Self::WebPage => "the web page",
        }
    }

    /// Whether the provider takes an API key, and whether it must have one.
    #[must_use]
    pub const fn key(self) -> KeyNeed {
        match self {
            Self::Bing
            | Self::Nasa
            | Self::Wikimedia
            | Self::ArtInstitute
            | Self::Met
            | Self::WebPage => KeyNeed::None,
            Self::Unsplash | Self::Pexels | Self::Immich => KeyNeed::Required,
        }
    }

    /// The kind of a new source of this provider, its fields empty.
    #[must_use]
    pub fn blank(self) -> SourceKind {
        match self {
            Self::Bing => SourceKind::Bing,
            Self::Nasa => SourceKind::Nasa,
            Self::Wikimedia => SourceKind::Wikimedia,
            Self::ArtInstitute => SourceKind::ArtInstitute {
                search: artic::DEFAULT_SEARCH.to_owned(),
            },
            Self::Met => SourceKind::Met {
                search: met::DEFAULT_SEARCH.to_owned(),
            },
            Self::Unsplash => SourceKind::Unsplash {
                collection: String::new(),
            },
            Self::Pexels => SourceKind::Pexels {
                search: String::new(),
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
    Required,
}

/// A picture a provider lists, not downloaded yet.
#[derive(Clone, PartialEq, Eq)]
pub struct Remote {
    pub url: String,
    /// What it shows, for the credit line.
    pub title: String,
    /// Header the download needs (Immich's API key, the Art Institute's
    /// client name).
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
            .user_agent(USER_AGENT)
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
                nasa::parse(&self.listing(self.client.get(nasa::URL).query(&nasa::query())).await?)?
            }
            SourceKind::Wikimedia => {
                let query = wikimedia::query(chrono::Utc::now().date_naive());
                let request = self.client.get(wikimedia::URL).query(&query);
                wikimedia::parse(&self.listing(request).await?)?
            }
            SourceKind::ArtInstitute { search } => self.artic(search).await?,
            SourceKind::Met { search } => self.met(search).await?,
            SourceKind::Pexels { search } => {
                let (url, query) = pexels::request(search);
                let request = self
                    .client
                    .get(url)
                    .query(&query)
                    .header("Authorization", key.unwrap_or_default());
                pexels::parse(&self.listing(request).await?)?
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

    /// A random page of the Art Institute's artworks matching `search`.
    async fn artic(&self, search: &str) -> Result<Vec<Remote>, OnlineError> {
        let page = |page: usize| {
            self.client
                .get(artic::URL)
                .query(&artic::query(search, page))
                .header(artic::AGENT_HEADER, USER_AGENT)
        };
        let first = 1 + random_below(artic::LAST_PAGE);
        let answer = artic::Page::parse(&self.listing(page(first)).await?)?;
        if !answer.pictures.is_empty() || answer.total_pages == 0 || first == 1 {
            return Ok(answer.pictures);
        }
        // A narrow search has fewer pages than the guess: pick among them.
        let again = 1 + random_below(answer.total_pages.min(artic::LAST_PAGE));
        Ok(artic::Page::parse(&self.listing(page(again)).await?)?.pictures)
    }

    /// Open Access pictures of a random sample of The Met's objects
    /// matching `search`: one page of ids, then the objects one by one.
    async fn met(&self, search: &str) -> Result<Vec<Remote>, OnlineError> {
        let ids = |offset: usize| {
            self.client
                .get(met::SEARCH_URL)
                .query(&met::search_query(search, offset))
        };
        let deepest = met::SAMPLED - met::IDS;
        let offset = random_below(deepest + 1);
        let mut found = met::Search::parse(&self.listing(ids(offset)).await?)?;
        if found.ids().is_empty() && found.total > 0 && offset > 0 {
            // Fewer results than the guess: pick an offset among them.
            let last = found.total.min(met::SAMPLED).saturating_sub(met::IDS);
            found = met::Search::parse(&self.listing(ids(random_below(last + 1))).await?)?;
        }
        let mut ids = found.ids().to_vec();
        shuffle(&mut ids);
        let mut pictures = Vec::new();
        let mut first_error = None;
        for id in ids.into_iter().take(met::MAX_LOOKUPS) {
            if pictures.len() >= met::PICTURES {
                break;
            }
            let object = self
                .listing(self.client.get(met::object_url(id)))
                .await
                .and_then(|json| met::parse_object(&json));
            match object {
                Ok(Some(picture)) => pictures.push(picture),
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(id, "The Met object: {e}");
                    first_error.get_or_insert(e);
                }
            }
        }
        match first_error {
            Some(e) if pictures.is_empty() => Err(e),
            _ => Ok(pictures),
        }
    }
}

/// A random number below `n` (0 when `n` is 0): enough to vary which
/// results a refresh shows.
fn random_below(n: usize) -> usize {
    let Some(n) = u64::try_from(n).ok().filter(|n| *n > 0) else {
        return 0;
    };
    let seed = RandomState::new().hash_one(std::time::SystemTime::now());
    usize::try_from(seed % n).unwrap_or(0)
}

/// `items` in a random order.
fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        items.swap(i, random_below(i + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the live providers that need no key:
    /// `cargo test -p ferricast-gui -- --ignored live_providers`.
    #[tokio::test]
    #[ignore = "talks to bing.com, science.nasa.gov, wikipedia.org, wikimedia.org, artic.edu and metmuseum.org"]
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
        let apod = fetcher
            .list(&SourceKind::Nasa, None)
            .await
            .expect("APOD answers");
        assert!(apod.len() >= 5, "{apod:?}");
        let picture = fetcher
            .picture(&apod[0], 40 << 20)
            .await
            .expect("the APOD image downloads");
        assert!(super::super::picture::dimensions(&picture).is_some_and(|(w, h)| w.max(h) >= 1280));
        for (source, at_least) in [
            (SourceKind::Wikimedia, 1280),
            (
                SourceKind::ArtInstitute {
                    search: artic::DEFAULT_SEARCH.to_owned(),
                },
                1000,
            ),
            (
                SourceKind::Met {
                    search: met::DEFAULT_SEARCH.to_owned(),
                },
                1000,
            ),
        ] {
            let listed = fetcher
                .list(&source, None)
                .await
                .unwrap_or_else(|e| panic!("{source:?} answers: {e}"));
            assert!(listed.len() >= 5, "{source:?}: {listed:?}");
            let picture = fetcher
                .picture(&listed[0], 40 << 20)
                .await
                .unwrap_or_else(|e| panic!("{:?} downloads: {e}", listed[0]));
            assert!(
                super::super::picture::dimensions(&picture)
                    .is_some_and(|(w, h)| w.max(h) >= at_least),
                "{:?}",
                listed[0]
            );
        }
    }
}
