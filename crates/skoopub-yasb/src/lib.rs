//! `skoopub yasb`: deploy the status bar theme, and keep the 645 MB wallpaper
//! collection out of the install's critical path.
//!
//! `deploy` is the part that must finish while the user waits (theme files plus
//! YASB start). The wallpaper clone runs as a detached copy of this exe
//! (`skoopub yasb wallpapers`), so closing the installer no longer kills it.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_root_with};
use skoopub_windows::{http_get, local_stamp, processes_named, spawn_detached};

mod fonts;

/// The repo's `.env` template, so a piped install needs no checkout on disk.
const ENV_TEMPLATE: &str = include_str!("../../../apps/yasb/.env.example");

/// dots windows: the default theme.
const DEFAULT_THEME: &str = "d513044f-9218-46e1-ab62-c15705b80341";
const THEME_BASE: &str = "https://raw.githubusercontent.com/amnweb/yasb-themes/main/themes";
const WALLPAPERS_URL: &str = "https://github.com/D3Ext/aesthetic-wallpapers";

const STYLE_MARKER: &str = "/* skoop: render Nerd Font glyphs inside widget labels/icons */";

const YASB_HELP: &str = "\
skoopub yasb - deploy the YASB status bar theme

Usage:
  skoopub yasb deploy [--theme <id>] [--dir <config>] [--no-backup]
                      [--no-wallpapers] [--restart]
  skoopub yasb wallpapers [--env <file>] [--target <dir>] [--log <file>]
  skoopub yasb fonts [--dir <config>] [--list]
  skoopub yasb --help

deploy writes ~/.config/yasb/.env from apps/yasb/.env.example when it is
missing, downloads the catalog theme's config.yaml + styles.css, patches the
machine-specific paths out of them (wallpaper folder, weather location, icon
fonts), installs the fonts the theme names, adds the wallpapers widget, then
starts YASB.

The wallpaper clone (~645 MB) is started as a detached background job, so the
bar is up long before the download ends and the install never waits for it.
`skoopub yasb wallpapers` is that job: it shallow-clones
D3Ext/aesthetic-wallpapers and points YASB_WALLPAPER_DIR at its images folder.

Env: SKOOP_YASB_THEME_ID picks the theme id (default: dots windows).\nThe theme's missing fonts are installed by `skoopub yasb fonts`.";

/// Many catalog themes have no wallpapers widget; without it there is no
/// gallery and no Ctrl+Alt+W / Alt+E hotkey to open one.
const WIDGET: &str = r#"  wallpapers:
    type: "yasb.wallpapers.WallpapersWidget"
    options:
      label: "Wallpaper"
      image_path: "$env:YASB_WALLPAPER_DIR" # Set in ~/.config/yasb/.env (see .env.example)
      change_automatically: false
      gallery:
        type: "magnified"
        image_width: 220
        image_corner_radius: 8
      keybindings:
        - keys: "ctrl+alt+w"
          action: "toggle_gallery"
          screen: "cursor"
        - keys: "alt+e"
          action: "toggle_gallery"
          screen: "cursor"
      callbacks:
        on_left: "toggle_gallery"
        on_middle: "do_nothing"
        on_right: "change_wallpaper""#;

/// Themes only style icon colour/size per widget, so Nerd Font glyphs fall back
/// to Segoe UI boxes without this.
const STYLE_APPEND: &str = "

/* skoop: render Nerd Font glyphs inside widget labels/icons */
.widget .icon,
.widget .label span {
    font-family: \"JetBrainsMono NFP\", \"Segoe Fluent Icons\";
}
";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("deploy") => deploy(&args[1..]),
        Some("wallpapers") => wallpapers(&args[1..]),
        Some("fonts") => fonts::run(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{YASB_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub yasb` command `{other}` (try `skoopub yasb --help`)"
        )),
    }
}

fn deploy(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{YASB_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut theme = env::var("SKOOP_YASB_THEME_ID").unwrap_or_else(|_| DEFAULT_THEME.to_string());
    let mut dir = config_dir();
    let mut no_backup = false;
    let mut no_wallpapers = false;
    let mut restart = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--theme" => theme = value(args, &mut index, "--theme")?,
            "--dir" => dir = PathBuf::from(value(args, &mut index, "--dir")?),
            "--no-backup" => no_backup = true,
            "--no-wallpapers" => no_wallpapers = true,
            "--restart" => restart = true,
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub yasb deploy` (try `skoopub yasb --help`)"
            )),
        }
        index += 1;
    }
    if !theme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "invalid YASB theme id `{theme}` (letters, digits, - and _ only)"
        ));
    }

    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let env_file = dir.join(".env");
    if !env_file.exists() {
        write_text(&env_file, ENV_TEMPLATE)?;
        println!("created {}", env_file.display());
    }
    let weather = env_value(&env_file, "YASB_WEATHER_LOCATION");

    let mut fetched = 0;
    for name in ["config.yaml", "styles.css"] {
        let url = format!("{THEME_BASE}/{theme}/{name}");
        let raw = match http_get(&url) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
            Err(err) => {
                println!("  {name}: {err} - existing file left untouched");
                continue;
            }
        };
        let content = if name == "config.yaml" {
            patch_config(&raw, &weather)
        } else {
            patch_styles(&raw)
        };
        deploy_file(&dir.join(name), &content, no_backup)?;
        fetched += 1;
    }

    if fetched > 0 {
        fonts::ensure(&dir);
    }

    let mut env_changed = false;
    if no_wallpapers {
        println!("  wallpapers: skipped (--no-wallpapers)");
    } else {
        env_changed = wallpapers_step(&env_file)?;
    }

    start_or_reload(restart, env_changed, &dir);

    if fetched == 0 {
        println!("  no theme file could be fetched - check the network or the theme id");
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// Point YASB at an existing collection, or start the background clone.
/// Returns whether a running YASB has to reload to see a new folder.
fn wallpapers_step(env_file: &Path) -> Result<bool, String> {
    let target = wallpapers_dir();
    let images = target.join("images");
    let count = image_count(&images);
    if count > 0 {
        let changed = set_env_value(env_file, "YASB_WALLPAPER_DIR", &forward_slashes(&images))?;
        println!("  wallpapers: {count} images in {}", images.display());
        return Ok(changed);
    }
    if target.join(".git").is_dir() {
        println!(
            "  wallpapers: clone in progress in {} - the gallery appears when it ends",
            target.display()
        );
        return Ok(false);
    }
    if target.exists() {
        println!(
            "  wallpapers: {} exists and is not a git clone - left alone",
            target.display()
        );
        return Ok(false);
    }

    let log = local_app_data()
        .join("skoop")
        .join("wallpapers")
        .join("clone.log");
    let exe = env::current_exe().map_err(|err| format!("current exe: {err}"))?;
    let mut command = Command::new(&exe);
    command
        .args(["yasb", "wallpapers", "--env"])
        .arg(env_file)
        .args(["--log"])
        .arg(&log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_detached(&mut command)?;
    println!(
        "  wallpapers: cloning ~645 MB in the background (log {})",
        log.display()
    );
    println!("  wallpapers: YASB reloads itself when the gallery is ready");
    Ok(false)
}

fn wallpapers(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{YASB_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut env_file = config_dir().join(".env");
    let mut target = wallpapers_dir();
    let mut log_path: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--env" => env_file = PathBuf::from(value(args, &mut index, "--env")?),
            "--target" => target = PathBuf::from(value(args, &mut index, "--target")?),
            "--log" => log_path = Some(PathBuf::from(value(args, &mut index, "--log")?)),
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub yasb wallpapers` (try `skoopub yasb --help`)"
                ))
            }
        }
        index += 1;
    }

    let mut log = Log::open(log_path.as_deref())?;
    log.say(&format!("wallpapers: {}", target.display()));
    let images = target.join("images");
    if target.join(".git").is_dir() {
        log.say("already cloned - nothing to download");
    } else if target.exists() {
        log.say("target exists and is not a git clone - left alone");
    } else {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        log.say("cloning ~645 MB (this keeps running after the installer exits)");
        if !clone_repo(&target, &mut log) {
            log.say("clone failed - YASB_WALLPAPER_DIR left unchanged");
            return Ok(ExitCode::from(1));
        }
    }

    let count = image_count(&images);
    if count == 0 {
        log.say(&format!(
            "no images in {} - YASB_WALLPAPER_DIR left unchanged",
            images.display()
        ));
        return Ok(ExitCode::from(1));
    }
    let changed = set_env_value(&env_file, "YASB_WALLPAPER_DIR", &forward_slashes(&images))?;
    log.say(&format!(
        "{count} wallpapers ready; {} in {}",
        if changed { "set" } else { "already set" },
        env_file.display()
    ));
    log.say("press Alt+E in YASB to open the gallery");
    if changed && is_running() {
        if let Some(yasbc) = yasbc_path() {
            if !run_tool(&yasbc, "reload") {
                log.say("yasbc reload failed - restart YASB to see the gallery");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn clone_repo(target: &Path, log: &mut Log) -> bool {
    let mut command = Command::new("git");
    command
        .args(["clone", "--depth", "1", WALLPAPERS_URL])
        .arg(target);
    // The detached job has no console, so git's progress goes to the log file.
    if let Some(file) = log.0.as_ref() {
        if let Ok(out) = file.try_clone() {
            command.stdout(Stdio::from(out));
        }
        if let Ok(err) = file.try_clone() {
            command.stderr(Stdio::from(err));
        }
    } else {
        command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    }
    let waited = command
        .spawn()
        .map_err(|err| err.to_string())
        .and_then(|mut child| {
            skoopub_core::progress::wait(&mut child, "wallpapers").map_err(|err| err.to_string())
        });
    match waited {
        Ok(status) if status.success() => true,
        Ok(status) => {
            log.say(&format!("git clone failed ({status})"));
            false
        }
        Err(err) => {
            log.say(&format!("cannot run git: {err}"));
            false
        }
    }
}

fn start_or_reload(restart: bool, reload: bool, dir: &Path) {
    let Some(yasbc) = yasbc_path() else {
        println!("  yasbc not found - config deployed, YASB not started");
        return;
    };
    let colors = dir.join("yasb_colors.css");
    let colors_existed = colors.exists();
    if restart && is_running() {
        println!("  restarting YASB");
        run_tool(&yasbc, "stop");
        sleep(Duration::from_millis(700));
    }
    if restart || !is_running() {
        println!("  starting YASB");
        let started = run_tool(&yasbc, "start");
        sleep(Duration::from_secs(2));
        if !started {
            println!("  yasbc start failed - YASB is not running");
        }
        // A theme that @imports yasb_colors.css can log a missing-file error on
        // the first run; reload once it exists so the import resolves.
        if !colors_existed && colors.exists() && is_running() {
            println!("  reloading YASB so the generated yasb_colors.css is picked up");
            if !run_tool(&yasbc, "reload") {
                println!("  yasbc reload failed - restart YASB to load the colours");
            }
        }
    } else if reload {
        println!("  reloading YASB");
        if !run_tool(&yasbc, "reload") {
            println!("  yasbc reload failed - restart YASB to load the theme");
        }
    } else {
        println!("  YASB is already running");
    }
}

fn is_running() -> bool {
    !processes_named("yasb.exe").is_empty()
}

fn yasbc_path() -> Option<PathBuf> {
    let shim = scoop_root_with("yasb").map(|root| root.join("shims").join("yasbc.exe"));
    shim.filter(|path| path.is_file())
        .or_else(|| find_program("yasbc", &path_dirs()))
}

fn run_tool(exe: &Path, arg: &str) -> bool {
    let mut command = match exe.extension().and_then(|ext| ext.to_str()) {
        // A .cmd shim is only runnable through cmd.exe.
        Some(ext) if ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat") => {
            let mut command = Command::new("cmd");
            command.arg("/c").arg(exe);
            command
        }
        _ => Command::new(exe),
    };
    command
        .arg(arg)
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// `[--flag <value>]` at `index`, advancing past the value.
fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub yasb --help`)"))
}

/// Replaces whatever the theme hardcodes with the value from `~/.config/yasb/.env`,
/// adds the wallpapers widget and idles the built-in updater (Scoop owns the version).
fn patch_config(text: &str, weather_location: &str) -> String {
    let normalized = text.replace("\r\n", "\n");
    let has_wallpapers = normalized
        .lines()
        .any(|line| line.trim_start().starts_with("wallpapers:"));
    let mut out: Vec<String> = Vec::new();
    let mut added_widget = false;

    for line in normalized.trim_end().split('\n') {
        let indent = &line[..line.len() - line.trim_start().len()];
        if split_key(line, "image_path:").is_some() {
            out.push(format!(
                "{indent}image_path: \"$env:YASB_WALLPAPER_DIR\" # Set in ~/.config/yasb/.env (see .env.example)"
            ));
            continue;
        }
        if let Some((_, value)) = split_key(line, "path:") {
            if looks_like_wallpaper_path(value) {
                out.push(format!("{indent}path: \"$env:YASB_WALLPAPER_DIR\""));
                continue;
            }
        }
        if split_key(line, "update_check:").is_some() {
            out.push(format!("{indent}update_check: false"));
            continue;
        }
        if !weather_location.is_empty() && split_key(line, "location:").is_some() {
            out.push(format!("{indent}location: \"env\""));
            continue;
        }
        if let Some(key) = icons_font_key(line.trim_start()) {
            out.push(format!(
                "{indent}{key} \"JetBrainsMono NFP\", \"Segoe Fluent Icons\";"
            ));
            continue;
        }
        if let Some((_, value)) = split_key(line, "font-family:") {
            if value.starts_with("\"Segoe Fluent Icons\"") {
                out.push(format!(
                    "{indent}font-family: \"Segoe Fluent Icons\", \"JetBrainsMono NFP\";"
                ));
                continue;
            }
        }
        out.push(line.to_string());
        // The widget block is 2-space indented, so it belongs after the
        // top-level `widgets:` key and nowhere else.
        if !has_wallpapers && (line == "widgets:" || line.starts_with("widgets:")) {
            added_widget = true;
            out.push(WIDGET.to_string());
        }
    }
    if !added_widget && !has_wallpapers {
        out.push("widgets:".to_string());
        out.push(WIDGET.to_string());
    }

    let mut text = out.join("\n");
    if !text.lines().any(|line| line.starts_with("update_check:")) {
        text = format!("update_check: false\n{text}");
    }
    add_to_bar(&text)
}

fn patch_styles(text: &str) -> String {
    let body = text.replace("\r\n", "\n");
    let body = body.trim_end();
    if body.contains(STYLE_MARKER) {
        return format!("{body}\n");
    }
    format!("{body}{STYLE_APPEND}")
}

/// Only a widget placed in a bar registers its keybindings.
fn add_to_bar(text: &str) -> String {
    const MARKER: &str = "right: [";
    if text.contains("\"wallpapers\"") {
        return text.to_string();
    }
    match text.find(MARKER) {
        Some(index) => {
            let mut out = text.to_string();
            out.insert_str(index + MARKER.len(), "\n        \"wallpapers\",");
            out
        }
        None => text.to_string(),
    }
}

fn icons_font_key(rest: &str) -> Option<&'static str> {
    ["--icons-font-fallback:", "--icons-font:"]
        .into_iter()
        .find(|key| rest.starts_with(key))
}

fn looks_like_wallpaper_path(value: &str) -> bool {
    let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
    let bytes = value.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
        && value.to_ascii_lowercase().contains("wallpaper")
}

/// The `indent` and trimmed `value` of an indented `key: value` line.
fn split_key<'a>(line: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let indent = line.len() - line.trim_start().len();
    let value = line[indent..].strip_prefix(key)?;
    Some((&line[..indent], value.trim_start()))
}

/// Writes `content` unless the deployed file already matches, and keeps one
/// timestamped `.bak` of the file it replaces.
fn deploy_file(path: &Path, content: &str, no_backup: bool) -> Result<bool, String> {
    let desired = content.replace("\r\n", "\n").trim_end().to_string();
    if path.exists() {
        let existing =
            fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        if existing.replace("\r\n", "\n").trim_end() == desired {
            println!("  {}: up to date", path.display());
            return Ok(false);
        }
        if !no_backup {
            let backup = PathBuf::from(format!("{}.bak.{}", path.display(), local_stamp()));
            fs::copy(path, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
            println!("  backed up {}", backup.display());
        }
    }
    write_text(path, &desired)?;
    println!("  installed {}", path.display());
    Ok(true)
}

/// YASB (and the Python that reads these files) rejects a BOM, so every write
/// is UTF-8 without one, CRLF, with a final newline.
fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let mut body = text.replace("\r\n", "\n").trim_end().to_string();
    body.push_str("\r\n");
    fs::write(path, body).map_err(|err| format!("{}: {err}", path.display()))
}

fn forward_slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn env_value(file: &Path, name: &str) -> String {
    let Ok(text) = fs::read_to_string(file) else {
        return String::new();
    };
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix(name) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        return value
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_string();
    }
    String::new()
}

/// Rewrites the one `NAME=value` line, keeping every other line (API keys stay
/// untouched). Returns whether the file changed.
fn set_env_value(file: &Path, name: &str, value: &str) -> Result<bool, String> {
    // A missing .env is created; an unreadable one must not be replaced by a
    // file holding only the new value (the weather key would be lost).
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{}: {err}", file.display())),
    };
    let mut lines: Vec<String> = text
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_string)
        .collect();
    while lines
        .last()
        .map(|line| line.trim().is_empty())
        .unwrap_or(false)
    {
        lines.pop();
    }

    let entry = format!("{name}={value}");
    let mut found = false;
    let mut changed = false;
    for line in lines.iter_mut() {
        let trimmed = line.trim_start();
        let hit = trimmed
            .strip_prefix(name)
            .map(|rest| rest.trim_start().starts_with('='))
            .unwrap_or(false);
        if hit {
            if *line != entry {
                changed = true;
            }
            *line = entry.clone();
            found = true;
        }
    }
    if !found {
        lines.push(entry);
        changed = true;
    }
    if !changed {
        return Ok(false);
    }
    write_text(file, &lines.join("\n"))?;
    Ok(true)
}

fn image_count(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| is_image(&entry.path()))
                .count()
        })
        .unwrap_or(0)
}

fn is_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif")
    )
}

fn config_dir() -> PathBuf {
    match env::var_os("USERPROFILE") {
        Some(home) => PathBuf::from(home).join(".config").join("yasb"),
        None => env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("yasb"),
    }
}

fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Local"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

fn wallpapers_dir() -> PathBuf {
    local_app_data()
        .join("skoop")
        .join("wallpapers")
        .join("aesthetic-wallpapers")
}

/// Everything the detached job says, on the console and in its log file.
struct Log(Option<fs::File>);

impl Log {
    fn open(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Log(None));
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        let file = fs::File::create(path).map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(Log(Some(file)))
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
        if let Some(file) = self.0.as_mut() {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = "\
bars:
  bar-0:
    widgets:
      left: [\"clock\"]
      right: [
        \"notifications\"
      ]
  --icons-font: \"Segoe UI\";
widgets:
  clock:
    type: \"yasb.clock.ClockWidget\"
    options:
      image_path: \"C:\\\\themes\\\\dots\\\\bg.png\"
      update_check: true
      location: \"Hanoi\"
      font-family: \"Segoe Fluent Icons\";
";

    fn patched() -> String {
        patch_config(THEME, "Hanoi")
    }

    #[test]
    fn patch_takes_machine_paths_and_settings_from_the_env() {
        let text = patched();
        assert!(text.contains("image_path: \"$env:YASB_WALLPAPER_DIR\""));
        assert!(text.contains("location: \"env\""));
        assert!(text.contains("update_check: false"));
        assert!(text.contains("--icons-font: \"JetBrainsMono NFP\", \"Segoe Fluent Icons\";"));
        assert!(text.contains("font-family: \"Segoe Fluent Icons\", \"JetBrainsMono NFP\";"));
        assert!(!text.contains("Hanoi"));
        assert!(!text.contains("Segoe UI"));
    }

    #[test]
    fn patch_adds_the_widget_and_its_bar_entry() {
        let text = patched();
        assert_eq!(
            text.matches("type: \"yasb.wallpapers.WallpapersWidget\"")
                .count(),
            1
        );
        assert!(text.contains("  wallpapers:\n    type: \"yasb.wallpapers.WallpapersWidget\""));
        assert!(text.contains("right: [\n        \"wallpapers\",\n        \"notifications\""));
        // The block is a child of the top-level `widgets:`, never of `bars:`.
        assert!(
            text.contains("widgets:\n  wallpapers:") || text.contains("widgets:\n  wallpapers")
        );
    }

    #[test]
    fn patch_is_idempotent() {
        assert_eq!(patch_config(&patched(), "Hanoi"), patched());
    }

    #[test]
    fn patch_leaves_the_location_alone_without_a_weather_setting() {
        let text = patch_config(THEME, "");
        assert!(text.contains("location: \"Hanoi\""));
        assert!(!text.contains("location: \"env\""));
    }

    #[test]
    fn styles_get_the_glyph_font_once() {
        let once = patch_styles("body { color: red; }\n");
        assert!(once.contains("font-family: \"JetBrainsMono NFP\", \"Segoe Fluent Icons\";"));
        assert!(once.starts_with("body { color: red; }"));
        assert_eq!(patch_styles(&once), once);
        assert_eq!(patch_styles(&once).matches(STYLE_MARKER).count(), 1);
    }

    #[test]
    fn env_values_round_trip_without_touching_other_lines() {
        let dir = env::temp_dir().join(format!("skoopub-yasb-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(".env");
        fs::write(
            &file,
            "YASB_WEATHER_API_KEY=secret\r\nYASB_WALLPAPER_DIR=old\r\n",
        )
        .unwrap();

        assert_eq!(env_value(&file, "YASB_WEATHER_LOCATION"), "");
        assert!(set_env_value(&file, "YASB_WALLPAPER_DIR", "C:/images").unwrap());
        assert!(!set_env_value(&file, "YASB_WALLPAPER_DIR", "C:/images").unwrap());
        assert_eq!(env_value(&file, "YASB_WALLPAPER_DIR"), "C:/images");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("YASB_WEATHER_API_KEY=secret"));
        assert!(!text.contains("YASB_WALLPAPER_DIR=old"));

        assert!(set_env_value(&file, "YASB_WEATHER_LOCATION", "Hanoi").unwrap());
        assert_eq!(env_value(&file, "YASB_WEATHER_LOCATION"), "Hanoi");

        // A missing .env is created rather than treated as an empty file.
        let fresh = dir.join("fresh.env");
        assert!(set_env_value(&fresh, "YASB_WALLPAPER_DIR", "C:/images").unwrap());
        assert_eq!(env_value(&fresh, "YASB_WALLPAPER_DIR"), "C:/images");
        fs::remove_dir_all(&dir).unwrap();
    }
}
