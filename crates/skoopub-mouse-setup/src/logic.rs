//! Pure parts of the mouse wrapper: release selection, version checks and the
//! argument lists passed to the separate `skoopub-mouse.exe`.

use std::path::PathBuf;

use crate::json;

const ASSET: &str = "skoopub-mouse.exe";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub seconds: i32,
    pub expect: Option<String>,
    pub out: Option<String>,
    pub debug_raw: bool,
    pub cues: bool,
    pub adaptive: bool,
    pub dry_run: bool,
    pub force: bool,
    pub from: Option<String>,
    pub dpi: i32,
    pub interactive: bool,
}

pub(crate) fn normalize_tag(version: &str) -> String {
    if let Some(rest) = version.strip_prefix("mouse-v") {
        format!("mouse-v{rest}")
    } else if let Some(rest) = version.strip_prefix('v') {
        format!("mouse-v{rest}")
    } else {
        format!("mouse-v{version}")
    }
}

pub(crate) fn release_url(repo: &str, tag: Option<&str>) -> String {
    match tag {
        Some(tag) => format!("https://api.github.com/repos/{repo}/releases/tags/{tag}"),
        None => format!("https://api.github.com/repos/{repo}/releases?per_page=100"),
    }
}

fn asset_url(item: &str) -> Option<String> {
    json::array_field(item, "assets").and_then(|assets| {
        json::object_items(assets).into_iter().find_map(|asset| {
            (json::string_field(asset, "name").as_deref() == Some(ASSET))
                .then(|| json::string_field(asset, "browser_download_url"))
                .flatten()
        })
    })
}

/// A tagged release: its `skoopub-mouse.exe` asset, or a clear error.
pub(crate) fn tagged_asset(text: &str) -> Result<String, String> {
    let body = json::top_object(text).ok_or("could not parse the GitHub release response")?;
    let tag = json::string_field(body, "tag_name").unwrap_or_default();
    asset_url(body).ok_or_else(|| format!("release {tag} has no {ASSET} asset"))
}

/// The newest non-draft `mouse-v*` release that carries the exe asset.
pub(crate) fn latest_asset(text: &str) -> Result<(String, String), String> {
    let mut best: Option<(String, String, String)> = None; // published, tag, url
    for item in json::top_array(text)
        .map(json::object_items)
        .unwrap_or_default()
    {
        let tag = json::string_field(item, "tag_name").unwrap_or_default();
        if !tag.starts_with("mouse-v") || json::bool_field(item, "draft").unwrap_or(false) {
            continue;
        }
        let Some(url) = asset_url(item) else {
            continue;
        };
        let published = json::string_field(item, "published_at").unwrap_or_default();
        if best
            .as_ref()
            .map_or(true, |(current, _, _)| published > *current)
        {
            best = Some((published, tag, url));
        }
    }
    best.map(|(_, tag, url)| (tag, url)).ok_or_else(|| {
        "no mouse-v* release found; run the GitHub workflow or use --build".to_string()
    })
}

pub(crate) fn already_installed(installed: &str, tag: &str, force: bool, exe_exists: bool) -> bool {
    !force && installed == tag && exe_exists
}

/// GitHub release assets redirect to a CDN; curl.exe ships with Windows.
pub(crate) fn download_args(url: &str) -> [&str; 5] {
    ["-L", "--fail", "--silent", "--show-error", url]
}

pub(crate) fn install_dir(local_app_data: Option<&str>, user_profile: Option<&str>) -> PathBuf {
    let base = local_app_data
        .map(PathBuf::from)
        .or_else(|| user_profile.map(|home| PathBuf::from(home).join("AppData/Local")))
        .unwrap_or_default();
    base.join("skoop/mouse")
}

/// The published exe can predate `dpi`; check its help before running it.
pub(crate) fn supports_dpi(help: &str) -> bool {
    help.contains("skoopub-mouse dpi")
}

/// Build the argument list for the separate exe, matching `mouse.ps1`.
pub(crate) fn mouse_args(command: &str, options: &Options) -> Vec<String> {
    let mut args = vec![command.to_string()];
    match command {
        "diagnose" => {
            args.extend(["--seconds".to_string(), options.seconds.to_string()]);
            if options.debug_raw {
                args.push("--debug-raw".to_string());
            }
            if options.cues {
                args.push("--cues".to_string());
            }
            if let Some(expect) = &options.expect {
                args.extend(["--expect".to_string(), expect.clone()]);
            }
            if let Some(out) = &options.out {
                args.extend(["--out".to_string(), out.clone()]);
            }
        }
        "monitor" => {
            args.extend(["--seconds".to_string(), options.seconds.to_string()]);
            if let Some(expect) = &options.expect {
                args.extend(["--expect".to_string(), expect.clone()]);
            }
        }
        "fix" => {
            if options.adaptive {
                args.push("--adaptive".to_string());
            }
            if options.dry_run {
                args.push("--dry-run".to_string());
            }
            if options.force {
                args.push("--force".to_string());
            }
            if let Some(from) = &options.from {
                args.extend(["--from".to_string(), from.clone()]);
            }
        }
        "dpi" => {
            args.extend(["--value".to_string(), options.dpi.to_string()]);
            if options.dry_run {
                args.push("--dry-run".to_string());
            }
        }
        _ => {}
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_becomes_a_mouse_tag() {
        assert_eq!(normalize_tag("0.2.0"), "mouse-v0.2.0");
        assert_eq!(normalize_tag("v0.2.0"), "mouse-v0.2.0");
        assert_eq!(normalize_tag("mouse-v0.2.0"), "mouse-v0.2.0");
    }

    #[test]
    fn release_urls_have_the_expected_shape() {
        assert_eq!(
            release_url("KeiosStarqua/skoopub", Some("mouse-v0.2.0")),
            "https://api.github.com/repos/KeiosStarqua/skoopub/releases/tags/mouse-v0.2.0"
        );
        assert_eq!(
            release_url("KeiosStarqua/skoopub", None),
            "https://api.github.com/repos/KeiosStarqua/skoopub/releases?per_page=100"
        );
    }

    #[test]
    fn newest_non_draft_release_with_an_exe_wins() {
        let text = r#"[
          {"tag_name":"mouse-v0.9.0","draft":true,"published_at":"2026-10-01T00:00:00Z","assets":[{"name":"skoopub-mouse.exe","browser_download_url":"https://x/draft.exe"}]},
          {"tag_name":"v1.0.0","draft":false,"published_at":"2026-11-01T00:00:00Z","assets":[{"name":"skoopub-mouse.exe","browser_download_url":"https://x/wrong.exe"}]},
          {"tag_name":"mouse-v0.8.0","draft":false,"published_at":"2026-09-01T00:00:00Z","assets":[{"name":"skoopub-mouse.exe","browser_download_url":"https://x/old.exe"}]},
          {"tag_name":"mouse-v0.8.5","draft":false,"published_at":"2026-10-15T00:00:00Z","assets":[{"name":"skoopub-mouse.exe","browser_download_url":"https://x/new.exe"}]}
        ]"#;
        assert_eq!(
            latest_asset(text).unwrap(),
            ("mouse-v0.8.5".to_string(), "https://x/new.exe".to_string())
        );
    }

    #[test]
    fn tagged_release_reports_a_missing_exe() {
        let good = r#"{"tag_name":"mouse-v0.2.0","assets":[{"name":"skoopub-mouse.exe","browser_download_url":"https://x/exe"}]}"#;
        assert_eq!(tagged_asset(good).unwrap(), "https://x/exe");
        let bad = r#"{"tag_name":"mouse-v0.2.0","assets":[{"name":"source.zip"}]}"#;
        assert!(tagged_asset(bad)
            .unwrap_err()
            .contains("no skoopub-mouse.exe asset"));
    }

    #[test]
    fn arguments_follow_the_wrapper_contract() {
        let options = Options {
            seconds: 45,
            expect: Some("down@0-25".to_string()),
            debug_raw: true,
            cues: true,
            adaptive: true,
            dry_run: true,
            force: true,
            from: Some("f.json".to_string()),
            dpi: 1600,
            ..Options::default()
        };
        assert_eq!(
            mouse_args("diagnose", &options),
            vec![
                "diagnose",
                "--seconds",
                "45",
                "--debug-raw",
                "--cues",
                "--expect",
                "down@0-25"
            ]
        );
        assert_eq!(
            mouse_args("fix", &options),
            vec![
                "fix",
                "--adaptive",
                "--dry-run",
                "--force",
                "--from",
                "f.json"
            ]
        );
        assert_eq!(
            mouse_args("dpi", &options),
            vec!["dpi", "--value", "1600", "--dry-run"]
        );
        assert_eq!(mouse_args("restore", &options), vec!["restore"]);
    }

    #[test]
    fn asset_downloads_follow_redirects() {
        assert_eq!(
            download_args("https://github.com/x/skoopub-mouse.exe"),
            [
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "https://github.com/x/skoopub-mouse.exe"
            ]
        );
    }

    #[test]
    fn dpi_support_and_install_state() {
        assert!(supports_dpi("Usage:\n  skoopub-mouse dpi [--value n]\n"));
        assert!(!supports_dpi("Usage:\n  skoopub-mouse diagnose\n"));
        assert!(already_installed(
            "mouse-v0.2.0",
            "mouse-v0.2.0",
            false,
            true
        ));
        assert!(!already_installed(
            "mouse-v0.1.0",
            "mouse-v0.2.0",
            false,
            true
        ));
        assert!(!already_installed(
            "mouse-v0.2.0",
            "mouse-v0.2.0",
            true,
            true
        ));
        assert_eq!(
            install_dir(Some("C:/Users/me/AppData/Local"), None),
            PathBuf::from("C:/Users/me/AppData/Local/skoop/mouse")
        );
    }
}
