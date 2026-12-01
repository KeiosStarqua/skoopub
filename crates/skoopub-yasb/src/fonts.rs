//! Theme font resolution for `skoopub yasb fonts`: the port of
//! `Ensure-ThemeFonts` in `apps/yasb/configure.ps1`.
//!
//! A theme's `styles.css` names fonts by their Windows family
//! (`"JetBrainsMono NFP"`), not by the Scoop package. The CSS parsing, the
//! alias/package maps and the install plan are pure and tested; the actual
//! `scoop install`, per-user TTF download and Segoe Fluent Icons install run
//! through the standard library and `skoopub-windows`.

use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

use skoopub_core::{find_program, path_dirs};
use skoopub_windows::{extract_zip, http_get, reg_set_string, reg_value_names};

use crate::local_app_data;

/// Windows family name -> Scoop package that supplies it.
pub const FONT_PACKAGES: &[(&str, &str)] = &[
    ("JetBrainsMono NFP", "JetBrainsMono-NF-Propo"),
    ("JetBrainsMono Nerd Font Propo", "JetBrainsMono-NF-Propo"),
    ("JetBrainsMono NF", "JetBrainsMono-NF"),
    ("JetBrainsMono Nerd Font", "JetBrainsMono-NF"),
    ("CaskaydiaCove NFP", "CascadiaCode-NF-Propo"),
    ("CaskaydiaCove NF", "CascadiaCode-NF"),
    ("CascadiaCode NFP", "CascadiaCode-NF-Propo"),
    ("CascadiaCode NF", "CascadiaCode-NF"),
    ("Symbols Nerd Font", "NerdFontsSymbolsOnly"),
    ("Symbols Nerd Font Mono", "NerdFontsSymbolsOnly"),
    ("Font Awesome", "Font-Awesome"),
    ("Font Awesome 6 Free", "Font-Awesome"),
];

/// Google Fonts families with no Scoop package, installed per-user from the
/// upstream `google/fonts` repo (OFL).
pub const GOOGLE_FONTS: &[(&str, &str)] = &[(
    "Rubik Light",
    "https://raw.githubusercontent.com/google/fonts/main/ofl/rubik/Rubik%5Bwght%5D.ttf",
)];

/// Alternate spellings of the same Windows family.
pub const FONT_ALIASES: &[(&str, &str)] = &[
    ("JetBrainsMono Nerd Font Propo", "JetBrainsMono NFP"),
    ("JetBrainsMono Nerd Font", "JetBrainsMono NF"),
    ("CaskaydiaCove NFP", "CascadiaCode NFP"),
    ("CaskaydiaCove NF", "CascadiaCode NF"),
    ("Font Awesome 6 Free", "Font Awesome"),
];

const FONTS_HELP: &str = "\
skoopub yasb fonts - install the fonts a deployed theme names

Usage:
  skoopub yasb fonts [--dir <config>] [--list]
  skoopub yasb --help

Reads <config>/styles.css (~/.config/yasb by default), finds every quoted font
family the theme declares and, for the ones this machine does not have, installs
the known Nerd Font Scoop package, the Rubik Light TTF from google/fonts, or
Segoe Fluent Icons from aka.ms/SegoeFluentIcons (Windows 10). --list only prints
the plan.";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontPlan {
    pub scoop: Vec<String>,
    pub google: Vec<String>,
    pub segoe: bool,
    pub unknown: Vec<String>,
}

impl FontPlan {
    pub fn is_empty(&self) -> bool {
        self.scoop.is_empty() && self.google.is_empty() && !self.segoe
    }
}

/// Quoted families declared by `--*-font*:` / `font-family:` lines.
pub fn declared_families(css: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in css.replace("\r\n", "\n").lines() {
        let trimmed = line.trim_start();
        let Some(colon) = trimmed.find(':') else {
            continue;
        };
        let property = trimmed[..colon].trim();
        let is_font =
            property == "font-family" || (property.starts_with("--") && property.contains("font"));
        if !is_font {
            continue;
        }
        let rest = &trimmed[colon + 1..];
        let value = rest.split(';').next().unwrap_or(rest);
        for part in value.split('"').skip(1).step_by(2) {
            let name = part.trim();
            if !name.is_empty() {
                found.push(name.to_string());
            }
        }
    }
    found
}

/// Turn registry value names like `JetBrainsMono NF (TrueType)` into families.
pub fn installed_from_value_names(names: &[String]) -> Vec<String> {
    let mut families: Vec<String> = names
        .iter()
        .map(|name| name.split(" (").next().unwrap_or(name).trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    families.sort();
    families.dedup();
    families
}

/// Declared families this machine lacks, honoring the alias map and skipping the
/// families handled specially (Windows 11's Segoe UI Variable, Segoe Fluent Icons).
pub fn missing_families(declared: &[String], installed: &[String]) -> Vec<String> {
    let mut missing: Vec<String> = declared
        .iter()
        .filter(|name| {
            name.as_str() != "Segoe UI Variable" && name.as_str() != "Segoe Fluent Icons"
        })
        .filter(|name| {
            if installed.iter().any(|font| font == *name) {
                return false;
            }
            !FONT_ALIASES.iter().any(|(alias, family)| {
                (alias == name && installed.iter().any(|font| font == family))
                    || (family == name && installed.iter().any(|font| font == alias))
            })
        })
        .cloned()
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// The install plan for a set of missing families.
pub fn plan(missing: &[String]) -> FontPlan {
    let mut plan = FontPlan::default();
    for name in missing {
        if let Some((_, package)) = FONT_PACKAGES.iter().find(|(family, _)| family == name) {
            if !plan.scoop.iter().any(|existing| existing == package) {
                plan.scoop.push(package.to_string());
            }
        } else if GOOGLE_FONTS.iter().any(|(family, _)| family == name) {
            plan.google.push(name.clone());
        } else {
            plan.unknown.push(name.clone());
        }
    }
    plan
}

/// The plan including the special families, so the runner can act on them.
pub fn plan_with_specials(missing: &[String], declared: &[String]) -> FontPlan {
    let mut plan = plan(missing);
    plan.segoe = declared.iter().any(|name| name == "Segoe Fluent Icons");
    plan.scoop.sort();
    plan
}

/// `Rubik Light.ttf` -> `Rubik-Light.ttf` next to the other per-user fonts.
pub fn google_file_name(family: &str) -> String {
    format!(
        "{}.ttf",
        family.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    )
}

fn installed_families() -> Vec<String> {
    const KEY: &str = "Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    let mut names = reg_value_names(&format!("HKLM\\{KEY}"));
    names.extend(reg_value_names(&format!("HKCU\\{KEY}")));
    installed_from_value_names(&names)
}

/// Install every missing family the theme names. Non-fatal at every level.
pub fn ensure(config_dir: &Path) -> ExitCode {
    let styles = config_dir.join("styles.css");
    let Ok(css) = fs::read_to_string(&styles) else {
        println!("  fonts: {} not found - nothing to check", styles.display());
        return ExitCode::SUCCESS;
    };
    let declared = declared_families(&css);
    let installed = installed_families();
    let missing = missing_families(&declared, &installed);
    let plan = plan_with_specials(&missing, &declared);
    report(&plan);
    apply(&plan);
    ExitCode::SUCCESS
}

fn report(plan: &FontPlan) {
    if plan.is_empty() && plan.unknown.is_empty() {
        println!("  fonts: all theme fonts present");
        return;
    }
    for package in &plan.scoop {
        println!("  fonts: scoop install {package}");
    }
    for family in &plan.google {
        println!("  fonts: download {family} from google/fonts");
    }
    if plan.segoe {
        println!("  fonts: install Segoe Fluent Icons (aka.ms/SegoeFluentIcons)");
    }
    for family in &plan.unknown {
        println!("  fonts: '{family}' is missing and has no known source");
    }
}

fn apply(plan: &FontPlan) {
    for package in &plan.scoop {
        install_scoop(package);
    }
    if plan.segoe {
        install_segoe();
    }
    for family in &plan.google {
        let Some((_, url)) = GOOGLE_FONTS.iter().find(|(name, _)| name == family) else {
            continue;
        };
        install_google(family, url);
    }
}

fn install_scoop(package: &str) {
    let Some(scoop) = find_program("scoop", &path_dirs()) else {
        println!("  fonts: scoop not on PATH - install {package} by hand");
        return;
    };
    println!("  fonts: scoop install {package}");
    let ok = Command::new(&scoop).args(["install", package]).status();
    if !matches!(ok, Ok(status) if status.success()) {
        println!("  fonts: scoop install {package} failed (non-fatal)");
    }
}

fn font_dir() -> std::path::PathBuf {
    local_app_data()
        .join("Microsoft")
        .join("Windows")
        .join("Fonts")
}

fn register_font(family: &str, path: &Path) {
    let key = "HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    if let Err(err) = reg_set_string(
        key,
        &format!("{family} (TrueType)"),
        &path.to_string_lossy(),
    ) {
        println!("  fonts: could not register {family} (non-fatal): {err}");
    }
}

fn install_google(family: &str, url: &str) {
    println!("  fonts: downloading {family}");
    let bytes = match http_get(url) {
        Ok(bytes) => bytes,
        Err(err) => {
            println!("  fonts: could not download {family} (non-fatal): {err}");
            return;
        }
    };
    let dir = font_dir();
    if let Err(err) = fs::create_dir_all(&dir) {
        println!(
            "  fonts: could not create {} (non-fatal): {err}",
            dir.display()
        );
        return;
    }
    let destination = dir.join(google_file_name(family));
    if let Err(err) = fs::write(&destination, &bytes) {
        println!("  fonts: could not write {family} (non-fatal): {err}");
        return;
    }
    register_font(family, &destination);
    println!("  fonts: installed {family} at {}", destination.display());
}

fn install_segoe() {
    let url = "https://aka.ms/SegoeFluentIcons";
    println!("  fonts: downloading Segoe Fluent Icons");
    let bytes = match http_get(url) {
        Ok(bytes) => bytes,
        Err(err) => {
            println!("  fonts: could not download Segoe Fluent Icons (non-fatal): {err}");
            return;
        }
    };
    let dir = font_dir();
    let staging = std::env::temp_dir().join(format!("skoop-segoe-{}", std::process::id()));
    if let Err(err) = extract_zip(&bytes, &staging) {
        println!("  fonts: could not extract Segoe Fluent Icons (non-fatal): {err}");
        return;
    }
    let Some(ttf) = find_ttf(&staging) else {
        println!("  fonts: no TTF in the Segoe Fluent Icons archive (non-fatal)");
        return;
    };
    if let Err(err) = fs::create_dir_all(&dir) {
        println!(
            "  fonts: could not create {} (non-fatal): {err}",
            dir.display()
        );
        return;
    }
    let destination = dir.join("Segoe Fluent Icons.ttf");
    if let Err(err) = fs::copy(&ttf, &destination) {
        println!("  fonts: could not copy Segoe Fluent Icons (non-fatal): {err}");
        return;
    }
    register_font("Segoe Fluent Icons", &destination);
    fs::remove_dir_all(&staging).ok();
    println!(
        "  fonts: installed Segoe Fluent Icons at {}",
        destination.display()
    );
}

fn find_ttf(dir: &Path) -> Option<std::path::PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_ttf(&path) {
                return Some(found);
            }
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf"))
        {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = r#"
.rules {
  --icons-font: "JetBrainsMono NFP", "Segoe Fluent Icons";
  --icons-font-fallback: "JetBrainsMono Nerd Font";
  font-family: "Rubik Light", "Segoe UI Variable";
  color: red;
}
#not-a-font { font-size: 12px; }
"#;

    #[test]
    fn declared_families_reads_only_font_properties() {
        assert_eq!(
            declared_families(CSS),
            vec![
                "JetBrainsMono NFP",
                "Segoe Fluent Icons",
                "JetBrainsMono Nerd Font",
                "Rubik Light",
                "Segoe UI Variable",
            ]
        );
    }

    #[test]
    fn installed_names_lose_their_type_suffix_and_dedup() {
        assert_eq!(
            installed_from_value_names(&[
                "JetBrainsMono NFP (TrueType)".into(),
                "Rubik Light (TrueType)".into(),
                "JetBrainsMono NFP (TrueType)".into(),
            ]),
            vec!["JetBrainsMono NFP".to_string(), "Rubik Light".to_string()]
        );
    }

    #[test]
    fn missing_respects_aliases_and_the_special_families() {
        let declared = vec![
            "JetBrainsMono NFP".to_string(),
            "JetBrainsMono Nerd Font".to_string(),
            "Rubik Light".to_string(),
            "Segoe UI Variable".to_string(),
            "Segoe Fluent Icons".to_string(),
        ];
        let installed = vec!["JetBrainsMono Nerd Font Propo".to_string()];
        assert_eq!(
            missing_families(&declared, &installed),
            vec![
                "JetBrainsMono Nerd Font".to_string(),
                "Rubik Light".to_string()
            ]
        );
    }

    #[test]
    fn plan_maps_packages_google_and_unknown() {
        let plan = plan_with_specials(
            &[
                "CaskaydiaCove NFP".to_string(),
                "Rubik Light".to_string(),
                "Mystery Font".to_string(),
            ],
            &["Segoe Fluent Icons".to_string()],
        );
        assert_eq!(plan.scoop, vec!["CascadiaCode-NF-Propo".to_string()]);
        assert_eq!(plan.google, vec!["Rubik Light".to_string()]);
        assert_eq!(plan.unknown, vec!["Mystery Font".to_string()]);
        assert!(plan.segoe);
    }

    #[test]
    fn plan_dedups_shared_packages_and_handles_an_empty_plan() {
        let built = plan(&[
            "Symbols Nerd Font".to_string(),
            "Symbols Nerd Font Mono".to_string(),
        ]);
        assert_eq!(built.scoop, vec!["NerdFontsSymbolsOnly".to_string()]);
        assert!(plan(&[]).is_empty());
    }

    #[test]
    fn google_file_name_is_sanitized() {
        assert_eq!(google_file_name("Rubik Light"), "Rubik-Light.ttf");
        assert_eq!(google_file_name("Noto Sans/VN"), "Noto-Sans-VN.ttf");
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{FONTS_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dir = crate::config_dir();
    let mut list = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dir" => {
                index += 1;
                dir = std::path::PathBuf::from(
                    args.get(index)
                        .cloned()
                        .ok_or("`--dir` needs a value (try `skoopub yasb --help`)")?,
                );
            }
            "--list" => list = true,
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub yasb fonts` (try `skoopub yasb --help`)"
            )),
        }
        index += 1;
    }
    if list {
        let Ok(css) = fs::read_to_string(dir.join("styles.css")) else {
            println!("{} not found", dir.join("styles.css").display());
            return Ok(ExitCode::SUCCESS);
        };
        let declared = declared_families(&css);
        let missing = missing_families(&declared, &installed_families());
        report(&plan_with_specials(&missing, &declared));
        return Ok(ExitCode::SUCCESS);
    }
    Ok(ensure(&dir))
}
