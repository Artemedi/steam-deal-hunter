//! Background GitHub Releases update checker for Steam Deal Hunter.
//!
//! Polls the latest GitHub release once at startup and hourly thereafter,
//! caching the result in memory so `/api/bootstrap` and `/api/update-status`
//! respond instantaneously without extra external requests.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use url::Url;

use crate::logging::{log_msg, LogLevel};

/// GitHub repository slug (`owner/repo`).
pub const GITHUB_REPO: &str = "Artemedi/steam-deal-hunter";
/// GitHub REST API endpoint for the latest published release.
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Artemedi/steam-deal-hunter/releases/latest";
/// Fallback HTML URL for the repository releases page.
pub const GITHUB_RELEASES_URL: &str = "https://github.com/Artemedi/steam-deal-hunter/releases";
/// Interval between background update checks (1 hour).
pub const CHECK_INTERVAL_SECS: u64 = 3600;
/// Timeout for the GitHub API HTTP request.
const REQUEST_TIMEOUT_SECS: u64 = 5;
/// Maximum response body size read from GitHub API (256 KB).
const MAX_RELEASE_BODY_BYTES: usize = 256 * 1024;

/// Public update status returned by `/api/bootstrap` and `/api/update-status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub release_name: Option<String>,
    pub checked_at: Option<String>,
}

impl UpdateStatus {
    /// Create an initial "no update known yet" status for `current_version`.
    pub fn initial(current_version: impl Into<String>) -> Self {
        Self {
            current_version: current_version.into(),
            latest_version: None,
            update_available: false,
            release_url: None,
            release_name: None,
            checked_at: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GithubReleasePayload {
    tag_name: Option<String>,
    html_url: Option<String>,
    name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Parse a `major.minor[.patch]` version string (ignoring optional leading `v`/`V` and `+build`).
/// Returns `None` for prerelease tags (containing `-`) or malformed strings.
pub fn parse_stable_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let no_build = stripped.split('+').next().unwrap_or(stripped);
    if no_build.contains('-') {
        return None;
    }
    let mut parts = no_build.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Return `true` when `latest` is a valid stable semver strictly greater than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some(cur) = parse_stable_semver(current) else {
        return false;
    };
    let Some(lat) = parse_stable_semver(latest) else {
        return false;
    };
    lat > cur
}

/// Normalize a release version tag by removing a leading `v`/`V`.
pub fn normalize_version_label(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

/// Ensure a release URL points strictly to HTTPS `github.com/Artemedi/steam-deal-hunter/...`.
pub fn sanitize_release_url(raw: Option<&str>) -> String {
    if let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = Url::parse(candidate) {
            let scheme_ok = parsed.scheme() == "https";
            let host_ok = parsed
                .host_str()
                .map(|h| h.eq_ignore_ascii_case("github.com"))
                .unwrap_or(false);
            let path_l = parsed.path().to_ascii_lowercase();
            let prefix = format!("/{}/", GITHUB_REPO.to_ascii_lowercase());
            if scheme_ok && host_ok && path_l.starts_with(&prefix) {
                return parsed.to_string();
            }
        }
    }
    GITHUB_RELEASES_URL.to_string()
}

/// Evaluate a parsed GitHub release JSON string against `current_version`.
pub fn evaluate_github_release_json(current_version: &str, body: &str) -> Option<UpdateStatus> {
    let payload: GithubReleasePayload = serde_json::from_str(body).ok()?;
    let checked_at = Some(Utc::now().to_rfc3339());
    if payload.draft || payload.prerelease {
        return Some(UpdateStatus {
            current_version: current_version.to_string(),
            latest_version: None,
            update_available: false,
            release_url: None,
            release_name: None,
            checked_at,
        });
    }
    let tag = payload.tag_name.as_deref()?.trim();
    if tag.is_empty() {
        return None;
    }
    let latest_clean = normalize_version_label(tag);
    let update_available = is_newer_version(current_version, tag);
    let release_url = if update_available {
        Some(sanitize_release_url(payload.html_url.as_deref()))
    } else {
        None
    };
    let release_name = payload
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    Some(UpdateStatus {
        current_version: current_version.to_string(),
        latest_version: Some(latest_clean),
        update_available,
        release_url,
        release_name,
        checked_at,
    })
}

/// Thread-safe, cloneable GitHub release checker with in-memory cached status.
#[derive(Clone)]
pub struct UpdateChecker {
    current_version: String,
    api_url: String,
    client: reqwest::Client,
    state: Arc<RwLock<UpdateStatus>>,
}

impl UpdateChecker {
    /// Create a new checker targeting the default GitHub Releases API.
    pub fn new(current_version: impl Into<String>) -> Self {
        let ver = current_version.into();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .user_agent(format!("steam-deal-hunter/{ver}"))
            .build()
            .unwrap_or_default();
        Self {
            state: Arc::new(RwLock::new(UpdateStatus::initial(ver.clone()))),
            current_version: ver,
            api_url: GITHUB_LATEST_RELEASE_API.to_string(),
            client,
        }
    }

    /// Return the latest cached [`UpdateStatus`] without performing any network I/O.
    pub async fn status(&self) -> UpdateStatus {
        self.state.read().await.clone()
    }

    /// Perform a single GitHub Releases check and update the cached status on success.
    pub async fn check_now(&self) -> UpdateStatus {
        let mut resp = match self
            .client
            .get(&self.api_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                log_msg(
                    LogLevel::Debug,
                    "deal_hunter.updater",
                    &format!("Update check failed (network): {e}"),
                );
                return self.status().await;
            }
        };

        if !resp.status().is_success() {
            log_msg(
                LogLevel::Debug,
                "deal_hunter.updater",
                &format!("Update check returned HTTP {}", resp.status().as_u16()),
            );
            return self.status().await;
        }

        let mut buf: Vec<u8> = Vec::with_capacity(4096);
        while let Ok(Some(chunk)) = resp.chunk().await {
            let rem = MAX_RELEASE_BODY_BYTES.saturating_sub(buf.len());
            if rem == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..chunk.len().min(rem)]);
            if buf.len() >= MAX_RELEASE_BODY_BYTES {
                break;
            }
        }
        let body = String::from_utf8_lossy(&buf);

        if let Some(next_status) = evaluate_github_release_json(&self.current_version, &body) {
            if next_status.update_available {
                log_msg(
                    LogLevel::Info,
                    "deal_hunter.updater",
                    &format!(
                        "New release available: v{} (current v{}) -> {}",
                        next_status.latest_version.as_deref().unwrap_or("?"),
                        next_status.current_version,
                        next_status
                            .release_url
                            .as_deref()
                            .unwrap_or(GITHUB_RELEASES_URL)
                    ),
                );
            } else {
                log_msg(
                    LogLevel::Debug,
                    "deal_hunter.updater",
                    &format!(
                        "Application is up to date (current v{}, latest v{})",
                        next_status.current_version,
                        next_status.latest_version.as_deref().unwrap_or("unknown")
                    ),
                );
            }
            let mut guard = self.state.write().await;
            *guard = next_status.clone();
            return next_status;
        }

        self.status().await
    }

    /// Spawn a background Tokio task that checks immediately on startup and every hour.
    pub fn spawn_background_loop(&self) {
        let checker = self.clone();
        tokio::spawn(async move {
            loop {
                checker.check_now().await;
                tokio::time::sleep(Duration::from_secs(CHECK_INTERVAL_SECS)).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prereleases() {
        assert!(is_newer_version("0.4.2", "v0.4.3"));
        assert!(is_newer_version("0.4.2", "0.5.0"));
        assert!(is_newer_version("0.4.2", "1.0.0"));
        assert!(is_newer_version("0.4.2", "v0.5"));
        assert!(!is_newer_version("0.4.2", "v0.4.2"));
        assert!(!is_newer_version("0.4.2", "v0.4.1"));
        assert!(!is_newer_version("0.4.2", "v0.4.3-rc1"));
        assert!(!is_newer_version("0.4.2", "invalid"));
    }

    #[test]
    fn sanitize_release_url_enforces_repo_origin() {
        assert_eq!(
            sanitize_release_url(Some(
                "https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.4.3"
            )),
            "https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.4.3"
        );
        assert_eq!(
            sanitize_release_url(Some("https://evil.example.com/release")),
            GITHUB_RELEASES_URL
        );
        assert_eq!(
            sanitize_release_url(Some("javascript:alert(1)")),
            GITHUB_RELEASES_URL
        );
        assert_eq!(sanitize_release_url(None), GITHUB_RELEASES_URL);
    }

    #[test]
    fn evaluate_github_release_json_detects_newer_and_ignores_prerelease() {
        let newer = r#"{
            "tag_name": "v0.4.3",
            "html_url": "https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.4.3",
            "name": "v0.4.3 — Update Notification",
            "draft": false,
            "prerelease": false
        }"#;
        let st = evaluate_github_release_json("0.4.2", newer).unwrap();
        assert!(st.update_available);
        assert_eq!(st.latest_version.as_deref(), Some("0.4.3"));
        assert_eq!(
            st.release_url.as_deref(),
            Some("https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.4.3")
        );

        let same = r#"{
            "tag_name": "v0.4.2",
            "html_url": "https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.4.2",
            "draft": false,
            "prerelease": false
        }"#;
        let st_same = evaluate_github_release_json("0.4.2", same).unwrap();
        assert!(!st_same.update_available);
        assert_eq!(st_same.release_url, None);

        let pre = r#"{
            "tag_name": "v0.5.0-beta.1",
            "html_url": "https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.5.0-beta.1",
            "draft": false,
            "prerelease": true
        }"#;
        let st_pre = evaluate_github_release_json("0.4.2", pre).unwrap();
        assert!(!st_pre.update_available);
    }
}
