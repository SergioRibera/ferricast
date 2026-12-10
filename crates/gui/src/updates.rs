//! Update checks: one request to the GitHub releases API, when the user
//! asks in Settings · About, and once a day while automatic checks are on.

use std::time::{Duration, Instant};

use freya::prelude::{spawn, use_hook};

use crate::services::Services;
use crate::state::{AppChannel, NoticeAction, NoticeLevel, Release};

/// The latest published release.
const LATEST_RELEASE: &str = "https://api.github.com/repos/SergioRibera/ferricast/releases/latest";
const TIMEOUT: Duration = Duration::from_secs(10);
/// How often automatic checks run.
const EVERY: Duration = Duration::from_hours(24);
/// How often the automatic loop looks at the setting again.
const POLL: Duration = Duration::from_hours(1);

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
struct GithubRelease {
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
    let release: GithubRelease = serde_json::from_slice(&response.bytes().await?)?;
    Ok(compare(current, release))
}

/// Check on start and then once a day while automatic checks are on.
pub fn use_automatic_check() {
    use_hook(|| {
        spawn(async {
            let mut last = None::<Instant>;
            loop {
                let automatic = Services::get()
                    .station
                    .peek()
                    .settings
                    .as_ref()
                    .is_none_or(|s| s.updates.automatic);
                if automatic && last.is_none_or(|at| at.elapsed() >= EVERY) {
                    last = Some(Instant::now());
                    check_and_announce().await;
                }
                tokio::time::sleep(POLL).await;
            }
        });
    });
}

/// Check now; a newer release is kept for Settings · About and, unless
/// the user skipped that version, announced with a toast.
pub async fn check_and_announce() {
    match tokio::spawn(check()).await {
        Ok(Ok(UpdateStatus::Available { version, url })) => announce(Release { version, url }),
        Ok(Ok(UpdateStatus::UpToDate { .. } | UpdateStatus::NoRelease)) => {}
        Ok(Err(e)) => tracing::debug!("automatic update check: {e}"),
        Err(e) => tracing::warn!("automatic update check task: {e}"),
    }
}

/// Keep `release` and tell the user about it unless they skipped it.
pub fn announce(release: Release) {
    let mut station = Services::get().station;
    let skipped = station
        .peek()
        .settings
        .as_ref()
        .and_then(|s| s.updates.skipped_version.clone());
    let fresh = station.peek().update.as_ref() != Some(&release);
    if fresh {
        station.write_channel(AppChannel::Settings).update = Some(release.clone());
    }
    if fresh && skipped.as_deref() != Some(release.version.as_str()) {
        station.write_channel(AppChannel::Notices).notify_with(
            NoticeLevel::Info,
            format!("ferricast {} is out", release.version),
            NoticeAction {
                label: "View",
                open: vec![release.url],
            },
        );
    }
}

fn compare(current: &str, release: GithubRelease) -> UpdateStatus {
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

    fn release(tag: &str) -> GithubRelease {
        GithubRelease {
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
