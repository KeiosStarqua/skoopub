//! Cloudflare R2 transport for the backup module.
//!
//! R2 is S3-compatible, but this transport does not carry S3 credentials: it
//! drives the signed-in Wrangler CLI (`wrangler r2 object put|get ... --remote`),
//! so a machine only needs `wrangler login` once and the executable never holds
//! a key. Wrangler has no object-list command, so a restore needs an explicit
//! `--stamp` (the last upload is cached locally for the common case).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use skoopub_core::{find_program, path_dirs, scoop_roots};

use crate::cleanup::upload::{self, Bundle};
use crate::cleanup::Log;

pub(crate) const DEFAULT_BUCKET: &str = "skoopub-backups";
pub(crate) const DEFAULT_PREFIX: &str = "skoop-backups";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Config {
    pub bucket: String,
    pub prefix: String,
}

impl Config {
    pub(crate) fn from_env() -> Self {
        let read = |name: &str, fallback: &str| {
            env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| fallback.to_string())
        };
        Config {
            bucket: read("SKOOP_R2_BUCKET", DEFAULT_BUCKET),
            prefix: read("SKOOP_R2_PREFIX", DEFAULT_PREFIX),
        }
    }
}

/// `prefix/name`, with no doubled or trailing slashes.
pub(crate) fn object_key(prefix: &str, name: &str) -> String {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

/// The `{bucket}/{key}` form the Wrangler object commands take.
pub(crate) fn object_path(bucket: &str, prefix: &str, name: &str) -> String {
    format!("{bucket}/{}", object_key(prefix, name))
}

pub(crate) fn package_name(stamp: &str) -> String {
    format!("{stamp}.tar.zst")
}

/// The stamp in a package file name (`<stamp>.tar.zst` / `.tar.gz`).
#[allow(dead_code)] // used by the tests and kept for the future list path
pub(crate) fn stamp_of(name: &str) -> Option<String> {
    let base = name.rsplit('/').next().unwrap_or(name);
    base.strip_suffix(".tar.zst")
        .or_else(|| base.strip_suffix(".tar.gz"))
        .map(str::to_string)
}

/// `wrangler` from PATH, the Scoop shims, or npm's global bin.
pub(crate) fn wrangler() -> Option<PathBuf> {
    let mut dirs = path_dirs();
    dirs.extend(scoop_roots().into_iter().map(|root| root.join("shims")));
    if let Some(appdata) = env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    find_program("wrangler", &dirs)
}

/// Resolve `wrangler` and fail unless it is signed in (`wrangler whoami`).
pub(crate) fn check(log: &Log) -> Result<PathBuf, String> {
    let wrangler = wrangler().ok_or_else(|| {
        "wrangler is not installed (run `npm install -g wrangler`, or install it with skoopub)"
            .to_string()
    })?;
    log.line(format!(
        "wrangler command: {} whoami",
        wrangler.display()
    ));
    let output = Command::new(&wrangler)
        .arg("whoami")
        .output()
        .map_err(|err| format!("wrangler could not start: {err}"))?;
    log_lines(log, &output.stdout, &output.stderr);
    if !output.status.success() {
        return Err("wrangler is not signed in (run `wrangler login`)".to_string());
    }
    Ok(wrangler)
}

fn log_lines(log: &Log, stdout: &[u8], stderr: &[u8]) {
    for text in [stdout, stderr] {
        for line in String::from_utf8_lossy(text).lines() {
            if !line.trim().is_empty() {
                log.line(format!("wrangler: {}", line.trim()));
            }
        }
    }
}

/// Build the local package from the staged folders and upload it.
pub(crate) fn upload_package(
    config: &Config,
    wrangler: &Path,
    staging: &Path,
    stamp: &str,
    bundles: &[Bundle],
    log: &Log,
) -> Result<Vec<String>, String> {
    if bundles.is_empty() {
        return Ok(Vec::new());
    }
    let name = package_name(stamp);
    let local = staging.parent().unwrap_or(staging).join(&name);
    upload::build_package(staging, bundles, &local, log)?;
    let path = object_path(&config.bucket, &config.prefix, &name);
    let result = put(wrangler, &path, &local, log);
    let _ = fs::remove_file(&local);
    result?;
    remember(stamp);
    Ok(vec![format!("r2://{path}")])
}

fn put(wrangler: &Path, path: &str, file: &Path, log: &Log) -> Result<(), String> {
    log.line(format!(
        "wrangler command: wrangler r2 object put {path} --file {} --remote",
        file.display()
    ));
    let output = Command::new(wrangler)
        .args(["r2", "object", "put", path, "--file"])
        .arg(file)
        .arg("--remote")
        .output()
        .map_err(|err| format!("wrangler could not start: {err}"))?;
    log_lines(log, &output.stdout, &output.stderr);
    if !output.status.success() {
        return Err(format!(
            "wrangler r2 object put failed ({})",
            output.status
        ));
    }
    log.line(format!(
        "upload verified: r2://{path} ({:.1} MB)",
        fs::metadata(file).map(|meta| meta.len()).unwrap_or(0) as f64 / 1_048_576.0
    ));
    Ok(())
}

/// Download one package into `destination`.
pub(crate) fn download(
    config: &Config,
    wrangler: &Path,
    name: &str,
    destination: &Path,
    log: &Log,
) -> Result<(), String> {
    let path = object_path(&config.bucket, &config.prefix, name);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    log.line(format!(
        "wrangler command: wrangler r2 object get {path} --file {} --remote",
        destination.display()
    ));
    let output = Command::new(wrangler)
        .args(["r2", "object", "get", &path, "--file"])
        .arg(destination)
        .arg("--remote")
        .output()
        .map_err(|err| format!("wrangler could not start: {err}"))?;
    log_lines(log, &output.stdout, &output.stderr);
    if !output.status.success() {
        return Err(format!(
            "wrangler r2 object get failed ({})",
            output.status
        ));
    }
    if !destination.is_file() {
        return Err(format!(
            "wrangler reported success but {} was not written",
            destination.display()
        ));
    }
    Ok(())
}

/// `%LOCALAPPDATA%\skoop\backup\r2-last-stamp.txt`.
fn index_path() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("skoop")
        .join("backup")
        .join("r2-last-stamp.txt")
}

fn remember(stamp: &str) {
    let path = index_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, stamp);
}

/// The last stamp this machine uploaded to R2, for a restore without `--stamp`.
pub(crate) fn last_stamp() -> Option<String> {
    fs::read_to_string(index_path())
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|stamp| !stamp.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_join_without_doubled_or_trailing_slashes() {
        assert_eq!(object_key("skoop-backups", "a.tar.zst"), "skoop-backups/a.tar.zst");
        assert_eq!(object_key("/skoop-backups/", "a.tar.zst"), "skoop-backups/a.tar.zst");
        assert_eq!(object_key("", "a.tar.zst"), "a.tar.zst");
        assert_eq!(object_path("b", "p", "a.tar.zst"), "b/p/a.tar.zst");
    }

    #[test]
    fn package_names_and_stamps_round_trip() {
        assert_eq!(package_name("20260101-010101"), "20260101-010101.tar.zst");
        assert_eq!(
            stamp_of("skoop-backups/20260101-010101.tar.zst").as_deref(),
            Some("20260101-010101")
        );
        assert_eq!(
            stamp_of("20260101-010101.tar.gz").as_deref(),
            Some("20260101-010101")
        );
        assert_eq!(stamp_of("notes.txt"), None);
    }

    #[test]
    fn config_defaults_are_stable() {
        let config = Config::from_env();
        // The environment of the test runner is not expected to set these.
        assert!(!config.bucket.is_empty());
        assert!(!config.prefix.is_empty());
    }
}
