//! `skoopub theme dark|wallpaper`: the OS dark-mode and desktop-wallpaper
//! steps.
//!
//! The state transitions, policy operations and image choice are pure and
//! tested here. Registry, WM_SETTINGCHANGE and SystemParametersInfo calls are
//! thin `cfg(windows)` wrappers in `skoopub-windows`; no `unsafe` lives here.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use skoopub_windows::registry::HKEY;
use skoopub_windows::{RegKey, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

const THEME_HELP: &str = "\
skoopub theme - Windows dark mode and desktop wallpaper

Usage:
  skoopub theme dark                          enable Dark Mode for apps + system
  skoopub theme wallpaper [--path <file>] [--no-wallpaper]
  skoopub theme --help

dark reads AppsUseLightTheme/SystemUsesLightTheme under
HKCU\\...\\Themes\\Personalize and writes both as 0 only when either is light
(idempotent), then broadcasts ImmersiveColorSet on a best-effort basis.
wallpaper clears the NoChangingWallPaper/NoDispBackgroundPage policies (HKLM
too when elevated), picks a random image from
%LOCALAPPDATA%\\skoop\\wallpapers\\aesthetic-wallpapers\\images unless --path is
given, applies it with SPI_SETDESKWALLPAPER and persists the Fill style.
--no-wallpaper skips the whole step.";

const PERSONALIZE: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const POLICIES_HKCU: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies";
const POLICIES_HKLM: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies";
const DESKTOP: &str = r"HKCU\Control Panel\Desktop";
const IMAGES_SUFFIX: &str = "skoop/wallpapers/aesthetic-wallpapers/images";

/// The two registry values are both 0 in the dark state; a missing value counts
/// as "not dark" so a fresh machine is still configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DarkAction {
    AlreadyDark,
    Enable,
}

pub fn dark_mode_action(apps: Option<u32>, system: Option<u32>) -> DarkAction {
    if apps == Some(0) && system == Some(0) {
        DarkAction::AlreadyDark
    } else {
        DarkAction::Enable
    }
}

/// One policy write or removal, in the order the PowerShell script applies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WallpaperOp {
    SetDword {
        path: String,
        name: &'static str,
        value: u32,
    },
    RemoveValue {
        path: String,
        name: &'static str,
    },
}

pub fn wallpaper_policy_ops(elevated: bool) -> Vec<WallpaperOp> {
    let mut roots = vec![POLICIES_HKCU.to_string()];
    if elevated {
        roots.push(POLICIES_HKLM.to_string());
    }
    let mut ops = Vec::new();
    for root in roots {
        let active_desktop = format!("{root}\\ActiveDesktop");
        let system = format!("{root}\\System");
        ops.push(WallpaperOp::SetDword {
            path: active_desktop,
            name: "NoChangingWallPaper",
            value: 0,
        });
        ops.push(WallpaperOp::SetDword {
            path: system.clone(),
            name: "NoDispBackgroundPage",
            value: 0,
        });
        for name in ["Wallpaper", "WallpaperStyle", "TileWallpaper"] {
            ops.push(WallpaperOp::RemoveValue {
                path: system.clone(),
                name,
            });
        }
    }
    ops
}

pub fn is_image(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase()),
        Some(ext) if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp")
    )
}

/// Sorted for a stable choice; `Get-Random` in PowerShell has no fixed order.
pub fn wallpaper_images(dir: &Path) -> Vec<PathBuf> {
    let mut images: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_image(&path.to_string_lossy()))
        .collect();
    images.sort();
    images
}

pub fn pick_wallpaper(seed: u64, images: &[PathBuf]) -> Option<&Path> {
    if images.is_empty() {
        return None;
    }
    images
        .get((seed % images.len() as u64) as usize)
        .map(PathBuf::as_path)
}

fn images_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("HOME"))
        .unwrap_or_default();
    PathBuf::from(base).join(IMAGES_SUFFIX)
}

fn random_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(1)
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9)
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("dark") if args.len() == 1 => dark(),
        Some("wallpaper") => wallpaper(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{THEME_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub theme` command `{other}` (try `skoopub theme --help`)"
        )),
    }
}

fn dark() -> Result<ExitCode, String> {
    let apps = reg_get_dword(PERSONALIZE, "AppsUseLightTheme");
    let system = reg_get_dword(PERSONALIZE, "SystemUsesLightTheme");
    if dark_mode_action(apps, system) == DarkAction::AlreadyDark {
        println!("Dark Mode is already on (apps + system) - nothing to change");
        return Ok(ExitCode::SUCCESS);
    }
    reg_ensure_key(PERSONALIZE)?;
    reg_set_dword(PERSONALIZE, "AppsUseLightTheme", 0)?;
    reg_set_dword(PERSONALIZE, "SystemUsesLightTheme", 0)?;
    println!("Dark Mode enabled (apps + system)");
    // Cosmetic: a failed notification must never fail the setup.
    match broadcast_setting_change("ImmersiveColorSet") {
        Ok(()) => println!("notified running apps of the theme change"),
        Err(err) => println!("    Theme-change notification skipped (non-fatal): {err}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn wallpaper(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{THEME_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut no_wallpaper = false;
    let mut path: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--no-wallpaper" => no_wallpaper = true,
            "--path" => {
                index += 1;
                path = Some(args.get(index).ok_or("`--path` needs a value")?);
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub theme wallpaper` (try `skoopub theme --help`)"
                ))
            }
        }
        index += 1;
    }
    if no_wallpaper {
        println!("skipping desktop wallpaper (--no-wallpaper)");
        return Ok(ExitCode::SUCCESS);
    }

    // Public/locked-down PCs can block wallpaper changes; best effort only.
    for op in wallpaper_policy_ops(is_elevated()) {
        let result = match op {
            WallpaperOp::SetDword { path, name, value } => reg_set_dword(&path, name, value),
            WallpaperOp::RemoveValue { path, name } => reg_remove_value(&path, name),
        };
        if let Err(err) = result {
            println!("    Could not clear the wallpaper policy ({err})");
        }
    }

    let chosen = match path {
        Some(explicit) => {
            let candidate = PathBuf::from(explicit);
            if !candidate.is_file() {
                return Err(format!(
                    "wallpaper image not found: {}",
                    candidate.display()
                ));
            }
            Some(candidate)
        }
        None => pick_wallpaper(random_seed(), &wallpaper_images(&images_dir())).map(PathBuf::from),
    };
    let Some(chosen) = chosen.filter(|candidate| candidate.is_file()) else {
        println!("no wallpaper image available - skipping desktop wallpaper");
        return Ok(ExitCode::SUCCESS);
    };
    let chosen = chosen.to_string_lossy().into_owned();
    if let Err(err) = set_desktop_wallpaper(&chosen) {
        println!("    Could not set wallpaper '{chosen}' ({err})");
        return Ok(ExitCode::SUCCESS);
    }
    // Persist the path and Fill style so Explorer keeps it after sign-out.
    for (name, value) in [
        ("Wallpaper", chosen.as_str()),
        ("WallpaperStyle", "10"),
        ("TileWallpaper", "0"),
    ] {
        if let Err(err) = reg_set_string(DESKTOP, name, value) {
            println!("    Wallpaper set, but could not persist {name} ({err})");
        }
    }
    println!("Desktop wallpaper set: {chosen}");
    Ok(ExitCode::SUCCESS)
}

// `RegKey` is the safe string-based registry API in skoopub-windows; on a
// non-Windows host it already returns "registry access is Windows only".
fn split_hive(path: &str) -> Result<(HKEY, &str), String> {
    if let Some(sub) = path.strip_prefix(r"HKCU\") {
        Ok((HKEY_CURRENT_USER, sub))
    } else if let Some(sub) = path.strip_prefix(r"HKLM\") {
        Ok((HKEY_LOCAL_MACHINE, sub))
    } else {
        Err(format!("unsupported registry path `{path}`"))
    }
}

fn reg_get_dword(path: &str, name: &str) -> Option<u32> {
    let (hive, sub) = split_hive(path).ok()?;
    RegKey::open(hive, sub, false).ok()?.dword(name).ok()?
}

fn reg_ensure_key(path: &str) -> Result<(), String> {
    let (hive, sub) = split_hive(path)?;
    RegKey::open(hive, sub, true).map(|_| ())
}

fn reg_set_dword(path: &str, name: &str, value: u32) -> Result<(), String> {
    let (hive, sub) = split_hive(path)?;
    RegKey::open(hive, sub, true)?.set_dword(name, value)
}

fn reg_set_string(path: &str, name: &str, value: &str) -> Result<(), String> {
    let (hive, sub) = split_hive(path)?;
    RegKey::open(hive, sub, true)?.set_string(name, value)
}

fn reg_remove_value(path: &str, name: &str) -> Result<(), String> {
    let (hive, sub) = split_hive(path)?;
    RegKey::open(hive, sub, true)?.delete_value(name)
}

#[cfg(windows)]
fn is_elevated() -> bool {
    skoopub_windows::system::is_elevated()
}
#[cfg(not(windows))]
fn is_elevated() -> bool {
    false
}

#[cfg(windows)]
fn broadcast_setting_change(setting: &str) -> Result<(), String> {
    skoopub_windows::system::broadcast_setting_change(setting)
}
#[cfg(not(windows))]
fn broadcast_setting_change(_setting: &str) -> Result<(), String> {
    Err("WM_SETTINGCHANGE requires Windows".into())
}

#[cfg(windows)]
fn set_desktop_wallpaper(path: &str) -> Result<(), String> {
    skoopub_windows::system::set_desktop_wallpaper(path)
}
#[cfg(not(windows))]
fn set_desktop_wallpaper(_path: &str) -> Result<(), String> {
    Err("SPI_SETDESKWALLPAPER requires Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_paths_split_into_a_hive_and_subkey() {
        assert_eq!(
            split_hive(PERSONALIZE).unwrap().1,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
        );
        assert!(split_hive(POLICIES_HKLM).is_ok());
        assert!(split_hive("HKCR\\nope").is_err());
    }

    #[test]
    fn dark_mode_only_enables_when_a_value_is_light_or_missing() {
        assert_eq!(dark_mode_action(Some(0), Some(0)), DarkAction::AlreadyDark);
        assert_eq!(dark_mode_action(Some(1), Some(0)), DarkAction::Enable);
        assert_eq!(dark_mode_action(Some(0), None), DarkAction::Enable);
        assert_eq!(dark_mode_action(None, None), DarkAction::Enable);
    }

    #[test]
    fn wallpaper_policy_ops_cover_hkcu_and_hklm_only_when_elevated() {
        let user = wallpaper_policy_ops(false);
        assert_eq!(user.len(), 5);
        assert!(user.iter().all(|op| path_of(op).starts_with(POLICIES_HKCU)));
        assert_eq!(
            user[0],
            WallpaperOp::SetDword {
                path: format!("{POLICIES_HKCU}\\ActiveDesktop"),
                name: "NoChangingWallPaper",
                value: 0,
            }
        );
        assert_eq!(
            user[1].name(),
            ("NoDispBackgroundPage", format!("{POLICIES_HKCU}\\System"))
        );
        assert_eq!(
            user[2..].iter().map(|op| op.name().0).collect::<Vec<_>>(),
            ["Wallpaper", "WallpaperStyle", "TileWallpaper"]
        );

        let elevated = wallpaper_policy_ops(true);
        assert_eq!(elevated.len(), 10);
        assert_eq!(elevated[..5], user[..]);
        assert!(elevated[5..]
            .iter()
            .all(|op| path_of(op).starts_with(POLICIES_HKLM)));
        assert_eq!(elevated[5].name().0, "NoChangingWallPaper");
    }

    impl WallpaperOp {
        fn name(&self) -> (&'static str, String) {
            match self {
                WallpaperOp::SetDword { path, name, .. }
                | WallpaperOp::RemoveValue { path, name } => (*name, path.clone()),
            }
        }
    }

    fn path_of(op: &WallpaperOp) -> &str {
        match op {
            WallpaperOp::SetDword { path, .. } | WallpaperOp::RemoveValue { path, .. } => path,
        }
    }

    #[test]
    fn image_filter_accepts_the_expected_extensions_case_insensitively() {
        for name in ["a.jpg", "b.JPEG", "c.png", "d.webp", "e.bmp"] {
            assert!(is_image(name), "{name}");
        }
        for name in ["a.txt", "a.jpg.tmp", "noext"] {
            assert!(!is_image(name), "{name}");
        }
    }

    #[test]
    fn pick_wallpaper_is_bounded_and_handles_an_empty_directory() {
        let images: Vec<PathBuf> = ["a.jpg", "b.png", "c.webp"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(pick_wallpaper(0, &images), Some(Path::new("a.jpg")));
        assert_eq!(pick_wallpaper(4, &images), Some(Path::new("b.png")));
        assert_eq!(pick_wallpaper(100, &[]), None);
    }

    #[test]
    fn an_explicit_missing_wallpaper_is_reported_not_skipped() {
        let args = ["--path".to_string(), "C:\\nope\\missing.jpg".to_string()];
        let err = wallpaper(&args).unwrap_err();
        assert!(err.contains("wallpaper image not found"), "{err}");
    }
}
