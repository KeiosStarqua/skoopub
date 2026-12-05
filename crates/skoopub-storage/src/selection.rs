//! Volume eligibility, scoring and the real write probe from `select.ps1`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const GIB: u64 = 1024 * 1024 * 1024;
pub(crate) const PROBE_BYTES: usize = 64 * 1024;

/// One logical volume, as reported by the Windows FFI in `skoopub-windows`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// Mount root, e.g. `C:\`.
    pub path: PathBuf,
    pub label: String,
    pub free_bytes: u64,
    pub fixed: bool,
    pub ntfs: bool,
    pub healthy: bool,
    pub online: bool,
    /// The volume the system drive letter belongs to.
    pub is_system: bool,
    /// The label contains `userdisk` (case-insensitive, as PowerShell `-match`).
    pub is_userdisk: bool,
}

/// An eligible volume with the `select.ps1` score and its `skoopub` root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scored {
    pub volume: Volume,
    pub score: u64,
    pub root: PathBuf,
}

impl Volume {
    fn eligible(&self, min_free_gb: u64, allow_game_drives: bool) -> bool {
        self.fixed
            && self.ntfs
            && self.healthy
            && self.online
            && self.free_bytes >= min_free_gb.saturating_mul(GIB)
            && (allow_game_drives || !self.label.to_ascii_lowercase().contains("game"))
    }
}

/// Pure ranking: no I/O, no probing. Fixed NTFS, healthy, online and above the
/// free-space floor; game-labelled volumes only when allowed. A non-system
/// volume gets the +40 different-disk and +20 different-letter bonuses `select.ps1`
/// grants (the volume has no disk id, so it stands in for both), a `userdisk`
/// gets +50, and free space adds up to +20. Highest score wins, then free space.
///
/// The bonuses only apply while the volume has at least as much free space as
/// the system drive: a smaller `userdisk` used to win outright and put a public
/// PC's whole install on a diskless volume that can vanish between boots.
pub fn score_volumes(
    candidates: &[Volume],
    min_free_gb: u64,
    allow_game_drives: bool,
) -> Vec<Scored> {
    let system_free = candidates
        .iter()
        .find(|volume| volume.is_system)
        .map(|volume| volume.free_bytes);
    let mut ranked: Vec<Scored> = candidates
        .iter()
        .filter(|volume| volume.eligible(min_free_gb, allow_game_drives))
        .map(|volume| {
            let prefer_elsewhere = !volume.is_system
                && system_free.map_or(true, |system| volume.free_bytes >= system);
            let mut score = if prefer_elsewhere { 40 + 20 } else { 0 };
            if prefer_elsewhere && volume.is_userdisk {
                score += 50;
            }
            score += (volume.free_bytes / GIB).min(20);
            Scored {
                volume: volume.clone(),
                score,
                root: volume.path.join("skoopub"),
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.volume.free_bytes.cmp(&a.volume.free_bytes))
            .then_with(|| a.volume.path.cmp(&b.volume.path))
    });
    ranked
}

/// Windows volume enumeration. The Win32 calls live in `skoopub-windows`; this
/// maps them onto the scorer's input shape.
#[cfg(windows)]
pub fn discover() -> Vec<Volume> {
    skoopub_windows::logical_volumes()
        .into_iter()
        .map(|v| Volume {
            path: v.path,
            label: v.label,
            free_bytes: v.free_bytes,
            fixed: v.fixed,
            ntfs: v.ntfs,
            healthy: v.healthy,
            online: v.online,
            is_system: v.is_system,
            is_userdisk: v.is_userdisk,
        })
        .collect()
}

#[cfg(not(windows))]
pub fn discover() -> Vec<Volume> {
    Vec::new()
}

/// The 64 KB `Test-StorageWritable` probe: create, write, flush, read back the
/// exact length, delete. Nothing is left behind on success or failure.
pub fn probe_write(dir: &Path, bytes: usize) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file = dir.join(format!(
        ".skoop-storage-probe-{}-{stamp}",
        std::process::id()
    ));
    let result = (|| {
        let mut sink = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)?;
        sink.write_all(&vec![0u8; bytes])?;
        sink.sync_all()?;
        drop(sink);
        if fs::read(&file)?.len() != bytes {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "short write"));
        }
        Ok(())
    })();
    let _ = fs::remove_file(&file);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(path: &str, label: &str, free_gb: u64) -> Volume {
        Volume {
            path: PathBuf::from(path),
            label: label.into(),
            free_bytes: free_gb * GIB,
            fixed: true,
            ntfs: true,
            healthy: true,
            online: true,
            is_system: false,
            is_userdisk: false,
        }
    }

    #[test]
    fn scoring_prefers_a_bigger_other_disk_and_caps_free_space() {
        let mut system = volume("C:\\", "Windows", 500);
        system.is_system = true;
        let mut userdisk = volume("E:\\", "userdisk", 600);
        userdisk.is_userdisk = true;
        let other = volume("D:\\", "Data", 900);

        let ranked = score_volumes(
            &[system.clone(), other.clone(), userdisk.clone()],
            30,
            false,
        );
        let scores: Vec<(&str, u64)> = ranked
            .iter()
            .map(|s| (s.volume.path.to_str().unwrap(), s.score))
            .collect();
        // userdisk 130, other disk 60 + capped 20, system 0 + capped 20.
        assert_eq!(scores, vec![("E:\\", 130), ("D:\\", 80), ("C:\\", 20)]);
        assert_eq!(ranked[0].root, userdisk.path.join("skoopub"));
    }

    #[test]
    fn a_smaller_other_drive_never_beats_the_roomier_system_drive() {
        // The install-failure report that prompted this: B: is a `userdisk`
        // with 88 GB free, C: is the system drive with 116 GB free, and the
        // install landed on B: (a diskless volume that disappeared later).
        let mut system = volume("C:\\", "Windows", 116);
        system.is_system = true;
        let mut userdisk = volume("B:\\", "userdisk", 88);
        userdisk.is_userdisk = true;

        let ranked = score_volumes(&[system, userdisk], 30, false);
        let scores: Vec<(&str, u64)> = ranked
            .iter()
            .map(|s| (s.volume.path.to_str().unwrap(), s.score))
            .collect();
        assert_eq!(scores, vec![("C:\\", 20), ("B:\\", 20)]);
        assert_eq!(ranked[0].root, PathBuf::from("C:\\").join("skoopub"));
    }

    #[test]
    fn scoring_excludes_unhealthy_offline_removable_fat_game_and_small_volumes() {
        let mut not_fixed = volume("F:\\", "USB", 100);
        not_fixed.fixed = false;
        let mut not_ntfs = volume("G:\\", "Linux", 100);
        not_ntfs.ntfs = false;
        let mut unhealthy = volume("H:\\", "Bad", 100);
        unhealthy.healthy = false;
        let mut offline = volume("I:\\", "Offline", 100);
        offline.online = false;
        let game = volume("J:\\", "GAMES", 100);
        let small = volume("K:\\", "Small", 29);

        let bad = [
            not_fixed,
            not_ntfs,
            unhealthy,
            offline,
            game.clone(),
            small.clone(),
        ];
        assert!(score_volumes(&bad, 30, false).is_empty());
        assert!(score_volumes(&bad, 20, true).len() >= 2);

        let allowed = score_volumes(&[game], 30, true);
        assert_eq!(allowed.len(), 1);
        assert_eq!(score_volumes(&[small.clone()], 30, false).len(), 0);
        assert_eq!(score_volumes(&[small], 20, false).len(), 1);
    }

    #[test]
    fn write_probe_removes_its_file() {
        let dir = std::env::temp_dir().join(format!("skoopub-test-{}-probe", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        probe_write(&dir, PROBE_BYTES).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_probe_fails_on_a_missing_directory() {
        let missing = std::env::temp_dir().join(format!(
            "skoopub-test-{}-missing-{}",
            std::process::id(),
            PROBE_BYTES
        ));
        let _ = fs::remove_dir_all(&missing);
        assert!(probe_write(&missing, PROBE_BYTES).is_err());
        assert!(!missing.exists());
    }
}
