//! "Check for update": one request to the GitHub releases API, only when
//! the user asks.

use std::time::Duration;

/// The latest published release.
const LATEST_RELEASE: &str = "https://api.github.com/repos/SergioRibera/ferricast/releases/latest";
const TIMEOUT: Duration = Duration::from_secs(10);

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate { latest: String },
    Available { version: String, url: String },
    NoRelease,
}

/// Why a check failed.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("cannot reach GitHub: {0}")]
    Request(#[from] reqwest::Error),
    #[error("GitHub answered {0}")]
    Status(reqwest::StatusCode),
    #[error("unexpected answer from GitHub: {0}")]
    Body(#[from] serde_json::Error),
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
}

/// Ask GitHub for the latest release and compare it with this build.
///
/// # Errors
/// The network, an HTTP error status, or a body that is not a release.
pub async fn check() -> Result<UpdateStatus, UpdateError> {
    let current = env!("CARGO_PKG_VERSION");
    let response = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("ferricast/", env!("CARGO_PKG_VERSION")))
        .build()?
        .get(LATEST_RELEASE)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateStatus::NoRelease);
    }
    if !response.status().is_success() {
        return Err(UpdateError::Status(response.status()));
    }
    let release: Release = serde_json::from_slice(&response.bytes().await?)?;
    Ok(compare(current, release))
}

fn compare(current: &str, release: Release) -> UpdateStatus {
    let latest = release.tag_name.trim_start_matches('v').to_owned();
    if version_key(&latest) > version_key(current) {
        UpdateStatus::Available {
            version: latest,
            url: release.html_url,
        }
    } else {
        UpdateStatus::UpToDate { latest }
    }
}

/// `major.minor.patch` as numbers; a pre-release sorts before its release.
fn version_key(version: &str) -> (Vec<u64>, bool) {
    let (core, pre) = version
        .split_once('-')
        .map_or((version, None), |(core, pre)| (core, Some(pre)));
    let numbers = core
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    (numbers, pre.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.to_owned(),
            html_url: format!("https://example.invalid/{tag}"),
        }
    }

    #[test]
    fn a_newer_tag_is_an_update() {
        assert!(matches!(
            compare("0.1.0", release("v0.2.0")),
            UpdateStatus::Available { version, .. } if version == "0.2.0"
        ));
        assert!(matches!(
            compare("0.1.0", release("v0.1.0")),
            UpdateStatus::UpToDate { .. }
        ));
        assert!(matches!(
            compare("0.2.0", release("0.1.9")),
            UpdateStatus::UpToDate { .. }
        ));
    }

    #[test]
    fn a_release_beats_its_pre_release() {
        assert!(version_key("0.2.0") > version_key("0.2.0-alpha.1"));
        assert!(version_key("0.10.0") > version_key("0.9.9"));
    }
}
