//! `skoopub doctor`: the read-only system check.

use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use skoopub_core::{field, find_program, path_dirs, VERSION};

const TOOLS: [&str; 3] = ["scoop", "git", "tailscale"];

pub fn run() -> ExitCode {
    println!("skoopub {VERSION}");
    println!();

    println!("system");
    field(
        "os",
        &format!("{} ({})", env::consts::OS, env::consts::ARCH),
    );
    field(
        "exe",
        &env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "?".into()),
    );

    println!();
    println!("tools");
    let dirs = path_dirs();
    for tool in TOOLS {
        match find_program(tool, &dirs) {
            Some(found) => field(tool, &found.display().to_string()),
            None => field(tool, "missing"),
        }
    }

    println!();
    println!("storage");
    let temp = env::temp_dir();
    field("temp", &temp.display().to_string());
    let writable = probe_write(&temp);
    let status = match &writable {
        Ok(()) => "ok".to_string(),
        Err(err) => format!("failed: {err}"),
    };
    field("write", &status);

    println!();
    if writable.is_err() {
        println!("result: TEMP is not writable - an installer cannot run here");
        return ExitCode::from(1);
    }
    println!("result: ok");
    ExitCode::SUCCESS
}

/// Real write + read-back probe: the public-PC failures skoop targets are
/// unwritable or silently short-writing volumes.
fn probe_write(dir: &Path) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file = dir.join(format!("skoopub-write-{}-{stamp}.tmp", std::process::id()));
    let written = b"skoopub";
    fs::write(&file, written)?;
    let len = fs::metadata(&file)?.len();
    let _ = fs::remove_file(&file);
    if len == written.len() as u64 {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::Other, "short write"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_probe_leaves_nothing_behind() {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-probe", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        probe_write(&dir).expect("temp dir must be writable");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}
