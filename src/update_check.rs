use std::time::Duration;

use serde::Deserialize;

/// GitHub API endpoint returning the latest published release metadata.
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/BolzaW/greenup-flash/releases/latest";

/// Fallback releases page URL used when `html_url` is missing from the API response.
pub const RELEASES_PAGE_URL: &str = "https://github.com/BolzaW/greenup-flash/releases/latest";

const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const READ_TIMEOUT: Duration = Duration::from_millis(2500);

/// Result of checking GitHub for a newer `greenup-flash` release.
///
/// Network errors, timeouts, rate limits, and malformed responses all map to
/// [`UpdateCheckStatus::Unavailable`] so offline startup stays completely silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckStatus {
    UpdateAvailable { latest: String, url: String },
    UpToDate,
    Unavailable,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GithubAsset {
    pub(crate) name: String,
    pub(crate) browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GithubRelease {
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) html_url: Option<String>,
    #[serde(default)]
    pub(crate) assets: Vec<GithubAsset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    is_prerelease: bool,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let (core, is_prerelease) = match without_prefix.split_once('-') {
        Some((c, pre)) => (c, !pre.is_empty()),
        None => (without_prefix, false),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    Some(ParsedVersion {
        major,
        minor,
        patch,
        is_prerelease,
    })
}

/// Returns `true` when `latest` is strictly newer than `current` using SemVer core rules.
///
/// Pre-release versions (e.g. `1.3.0-dev`) are considered older than their matching stable
/// release (`1.3.0`), and newer than earlier stable releases (`1.2.1`).
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let (Some(cur), Some(lat)) = (parse_version(current), parse_version(latest)) else {
        return false;
    };

    match (lat.major, lat.minor, lat.patch).cmp(&(cur.major, cur.minor, cur.patch)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => cur.is_prerelease && !lat.is_prerelease,
    }
}

/// Checks GitHub for a newer release compared to the compiled crate version.
pub fn check_for_update() -> UpdateCheckStatus {
    check_for_update_at(LATEST_RELEASE_API_URL, env!("CARGO_PKG_VERSION"))
}

/// Fetches the latest GitHub release metadata from `api_url`.
pub(crate) fn fetch_latest_release_at(
    api_url: &str,
    current_version: &str,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> std::result::Result<GithubRelease, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(connect_timeout)
        .timeout_read(read_timeout)
        .timeout_write(connect_timeout)
        .build();

    let user_agent = format!("greenup-flash/{current_version}");
    let resp = agent
        .get(api_url)
        .set("User-Agent", &user_agent)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;

    resp.into_json::<GithubRelease>().map_err(|e| e.to_string())
}

/// Checks `api_url` for a newer release compared to `current_version`.
pub fn check_for_update_at(api_url: &str, current_version: &str) -> UpdateCheckStatus {
    let release =
        match fetch_latest_release_at(api_url, current_version, CONNECT_TIMEOUT, READ_TIMEOUT) {
            Ok(r) => r,
            Err(_) => return UpdateCheckStatus::Unavailable,
        };

    let latest_tag = release.tag_name.trim();
    let latest_display = strip_version_prefix(latest_tag);

    if is_newer_version(current_version, latest_display) {
        let url = release
            .html_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());
        UpdateCheckStatus::UpdateAvailable {
            latest: latest_display.to_string(),
            url,
        }
    } else if parse_version(current_version).is_some() && parse_version(latest_display).is_some() {
        UpdateCheckStatus::UpToDate
    } else {
        UpdateCheckStatus::Unavailable
    }
}

/// Strips a leading `v` or `V` prefix from a release tag string.
pub fn strip_version_prefix(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn spawn_mock_http_server(status_line: &str, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/releases/latest")
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("1.2.0", "1.2.1"));
        assert!(is_newer_version("1.2.1", "v1.3.0"));
        assert!(is_newer_version("1.3.0-dev", "1.3.0"));
        assert!(is_newer_version("1.3.0-dev", "v2.0.0"));

        assert!(!is_newer_version("1.2.1", "1.2.1"));
        assert!(!is_newer_version("1.2.1", "v1.2.0"));
        assert!(!is_newer_version("1.3.0-dev", "1.2.1"));
        assert!(!is_newer_version("1.3.0-dev", "1.3.0-rc1"));
        assert!(!is_newer_version("1.2.1", "not-a-version"));
        assert!(!is_newer_version("bad", "1.2.1"));
    }

    #[test]
    fn check_reports_update_available_with_html_url_and_fallback() {
        let url_with_html = spawn_mock_http_server(
            "200 OK",
            r#"{"tag_name":"v1.4.0","html_url":"https://github.com/BolzaW/greenup-flash/releases/tag/v1.4.0"}"#,
        );
        assert_eq!(
            check_for_update_at(&url_with_html, "1.3.0-dev"),
            UpdateCheckStatus::UpdateAvailable {
                latest: "1.4.0".to_string(),
                url: "https://github.com/BolzaW/greenup-flash/releases/tag/v1.4.0".to_string(),
            }
        );

        let url_without_html = spawn_mock_http_server("200 OK", r#"{"tag_name":"v1.3.0"}"#);
        assert_eq!(
            check_for_update_at(&url_without_html, "1.3.0-dev"),
            UpdateCheckStatus::UpdateAvailable {
                latest: "1.3.0".to_string(),
                url: RELEASES_PAGE_URL.to_string(),
            }
        );
    }

    #[test]
    fn check_reports_up_to_date_and_unavailable_silently() {
        let same_url = spawn_mock_http_server("200 OK", r#"{"tag_name":"v1.2.1"}"#);
        assert_eq!(
            check_for_update_at(&same_url, "1.3.0-dev"),
            UpdateCheckStatus::UpToDate
        );

        let err_403 = spawn_mock_http_server("403 Forbidden", r#"{"message":"rate limit"}"#);
        assert_eq!(
            check_for_update_at(&err_403, "1.2.1"),
            UpdateCheckStatus::Unavailable
        );

        let err_500 = spawn_mock_http_server("500 Internal Server Error", "");
        assert_eq!(
            check_for_update_at(&err_500, "1.2.1"),
            UpdateCheckStatus::Unavailable
        );

        let bad_json = spawn_mock_http_server("200 OK", "not json");
        assert_eq!(
            check_for_update_at(&bad_json, "1.2.1"),
            UpdateCheckStatus::Unavailable
        );

        // Bind and immediately drop to guarantee a closed local port
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap();
        drop(listener);
        assert_eq!(
            check_for_update_at(&format!("http://{closed_port}/releases/latest"), "1.2.1"),
            UpdateCheckStatus::Unavailable
        );
    }
}
