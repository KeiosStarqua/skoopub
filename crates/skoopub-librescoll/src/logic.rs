//! Pure parts of the LibreScroll installer: GitHub release selection, digest
//! parsing and the idempotence decision. No network or OS calls here.

use std::path::PathBuf;

use crate::json;

const ASSET_PREFIX: &str = "LibreScroll-";
const ASSET_SUFFIX: &str = ".zip";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub digest: Option<String>,
}

/// `Get-Release`: a bare version gets a `v` prefix.
pub(crate) fn normalize_tag(version: &str) -> String {
    if version.starts_with('v') {
        version.to_string()
    } else {
        format!("v{version}")
    }
}

pub(crate) fn release_url(repo: &str, tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("https://api.github.com/repos/{repo}/releases/tags/{tag}"),
        None => format!("https://api.github.com/repos/{repo}/releases/latest"),
    }
}

/// First asset named `LibreScroll-*.zip` in the release response.
pub(crate) fn select_asset(text: &str) -> Result<(String, ReleaseAsset), String> {
    let body = json::top_object(text).ok_or("could not parse the GitHub release response")?;
    let tag = json::string_field(body, "tag_name")
        .ok_or("could not determine a LibreScroll release tag")?;
    let asset = json::array_field(body, "assets")
        .map(json::object_items)
        .unwrap_or_default()
        .into_iter()
        .find_map(|item| {
            let name = json::string_field(item, "name")?;
            if name.starts_with(ASSET_PREFIX)
                && name.ends_with(ASSET_SUFFIX)
                && name.len() > ASSET_PREFIX.len() + ASSET_SUFFIX.len()
            {
                Some(ReleaseAsset {
                    name,
                    url: json::string_field(item, "browser_download_url")?,
                    digest: json::string_field(item, "digest")
                        .and_then(|value| sha256_digest(&value)),
                })
            } else {
                None
            }
        })
        .ok_or_else(|| format!("release {tag} has no LibreScroll zip asset"))?;
    Ok((tag, asset))
}

/// `sha256:<64 hex>` as the GitHub API publishes it, lowercased for comparison.
pub(crate) fn sha256_digest(digest: &str) -> Option<String> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

pub(crate) fn digests_match(expected: &str, actual: &str) -> bool {
    expected.eq_ignore_ascii_case(actual)
}

/// `%LOCALAPPDATA%\skoop\librescoll`, with the PowerShell fallback.
/// Release asset URLs redirect to a CDN; `http_get` does not follow redirects,
/// so the download uses the curl.exe shipped with Windows.
pub(crate) fn download_args(url: &str) -> [&str; 5] {
    ["-L", "--fail", "--silent", "--show-error", url]
}

pub(crate) fn install_root(local_app_data: Option<&str>, user_profile: Option<&str>) -> PathBuf {
    let base = local_app_data
        .map(PathBuf::from)
        .or_else(|| user_profile.map(|home| PathBuf::from(home).join("AppData/Local")))
        .unwrap_or_default();
    base.join("skoop/librescoll")
}

pub(crate) fn already_installed(installed: &str, tag: &str, force: bool, exe_exists: bool) -> bool {
    !force && installed == tag && exe_exists
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_gets_a_v_prefix_once() {
        assert_eq!(normalize_tag("0.9.1"), "v0.9.1");
        assert_eq!(normalize_tag("v0.9.1"), "v0.9.1");
    }

    #[test]
    fn release_urls_select_the_tag_or_latest() {
        assert_eq!(
            release_url("LibreScroll/LibreScroll", Some("v0.9.1")),
            "https://api.github.com/repos/LibreScroll/LibreScroll/releases/tags/v0.9.1"
        );
        assert_eq!(
            release_url("LibreScroll/LibreScroll", None),
            "https://api.github.com/repos/LibreScroll/LibreScroll/releases/latest"
        );
    }

    #[test]
    fn selects_only_a_librescroll_zip_asset() {
        let text = r#"{"tag_name":"v0.9.1","assets":[
          {"name":"source.tar.gz","browser_download_url":"https://x/source.tar.gz","digest":"sha256:aaaa"},
          {"name":"LibreScroll-0.9.1.zip","browser_download_url":"https://x/LibreScroll.zip","digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}
        ]}"#;
        let (tag, asset) = select_asset(text).unwrap();
        assert_eq!(tag, "v0.9.1");
        assert_eq!(asset.name, "LibreScroll-0.9.1.zip");
        assert_eq!(asset.url, "https://x/LibreScroll.zip");
        assert_eq!(
            asset.digest.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(
            select_asset(r#"{"tag_name":"v1","assets":[{"name":"LibreScroll.zip"}]}"#).is_err()
        );
    }

    #[test]
    fn digests_are_validated_and_compared_case_insensitively() {
        let upper = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        assert_eq!(
            sha256_digest(&format!("sha256:{upper}")).as_deref(),
            Some(upper.to_lowercase().as_str())
        );
        assert_eq!(sha256_digest("sha256:too-short"), None);
        assert_eq!(sha256_digest("md5:0123456789abcdef0123456789abcdef"), None);
        assert!(digests_match(&upper.to_lowercase(), upper));
        assert!(!digests_match("00", "11"));
    }

    #[test]
    fn install_state_needs_the_tag_and_the_exe() {
        assert!(already_installed("v0.9.1", "v0.9.1", false, true));
        assert!(!already_installed("v0.9.0", "v0.9.1", false, true));
        assert!(!already_installed("v0.9.1", "v0.9.1", false, false));
        assert!(!already_installed("v0.9.1", "v0.9.1", true, true));
    }

    #[test]
    fn asset_downloads_follow_redirects() {
        assert_eq!(
            download_args("https://github.com/x/y.zip"),
            [
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "https://github.com/x/y.zip"
            ]
        );
    }

    #[test]
    fn install_root_falls_back_to_the_profile() {
        assert_eq!(
            install_root(Some("C:/Users/me/AppData/Local"), None),
            PathBuf::from("C:/Users/me/AppData/Local/skoop/librescoll")
        );
        assert_eq!(
            install_root(None, Some("C:/Users/me")),
            PathBuf::from("C:/Users/me/AppData/Local/skoop/librescoll")
        );
    }
}
