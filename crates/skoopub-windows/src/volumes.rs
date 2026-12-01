//! Fixed-volume discovery for the native storage manager. Win32 only; the
//! shape mirrors `skoopub_storage::Volume` without depending on that crate,
//! so the dependency direction stays `storage -> windows`.

use std::path::PathBuf;

/// One logical volume, as reported by Win32.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub path: PathBuf,
    pub label: String,
    pub free_bytes: u64,
    pub fixed: bool,
    pub ntfs: bool,
    pub healthy: bool,
    pub online: bool,
    pub is_system: bool,
    pub is_userdisk: bool,
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn GetDiskFreeSpaceExW(
        root: *const u16,
        free_available: *mut u64,
        total: *mut u64,
        total_free: *mut u64,
    ) -> i32;
}

/// Every fixed drive letter with a usable NTFS volume, with the free bytes
/// available to the current caller (what `select.ps1` ranks on).
#[cfg(windows)]
pub fn logical_volumes() -> Vec<VolumeInfo> {
    use std::env;
    use std::ptr;

    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let system = env::var("SystemDrive")
        .unwrap_or_default()
        .trim_end_matches(['\\', '/'])
        .to_ascii_uppercase();
    let mut found = Vec::new();

    for bit in 0..26 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root = format!("{letter}:\\");
        let root_w = wide(&root);
        if unsafe { GetDriveTypeW(root_w.as_ptr()) } != DRIVE_FIXED {
            continue;
        }
        let mut label = [0u16; 256];
        let mut fs = [0u16; 256];
        let info_ok = unsafe {
            GetVolumeInformationW(
                root_w.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        } != 0;
        if !info_ok {
            continue;
        }
        let mut free_bytes = 0u64;
        if unsafe {
            GetDiskFreeSpaceExW(
                root_w.as_ptr(),
                &mut free_bytes,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            continue;
        }
        let label = wide_to_string(&label);
        let fs = wide_to_string(&fs);
        // PowerShell excludes unhealthy/offline volumes by reading Get-Volume;
        // here a readable label plus a free-space query is the availability
        // signal, so both are reported true once the volume answers.
        found.push(VolumeInfo {
            path: PathBuf::from(&root),
            is_system: system == format!("{letter}:"),
            is_userdisk: label.to_ascii_lowercase().contains("userdisk"),
            healthy: true,
            online: true,
            label,
            free_bytes,
            fixed: true,
            ntfs: fs.eq_ignore_ascii_case("NTFS"),
        });
    }
    found
}

#[cfg(not(windows))]
pub fn logical_volumes() -> Vec<VolumeInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_fixed_volumes_off_windows() {
        #[cfg(not(windows))]
        assert!(logical_volumes().is_empty());
    }
}
