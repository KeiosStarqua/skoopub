//! The user's Documents folder, resolved exactly like the PowerShell installer
//! does with `[Environment]::GetFolderPath('MyDocuments')` so OneDrive
//! redirection is respected.

use std::path::PathBuf;

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHGetFolderPathW(
        owner: *mut std::ffi::c_void,
        folder: i32,
        token: *mut std::ffi::c_void,
        flags: u32,
        path: *mut u16,
    ) -> i32;
}

/// `CSIDL_MYDOCUMENTS`, with the current-user path rather than the default.
#[cfg(windows)]
pub fn my_documents_dir() -> Option<PathBuf> {
    const CSIDL_MYDOCUMENTS: i32 = 0x0005;
    const SHGFP_TYPE_CURRENT: u32 = 0;
    let mut buf = [0u16; 260];
    let hr = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_MYDOCUMENTS,
            std::ptr::null_mut(),
            SHGFP_TYPE_CURRENT,
            buf.as_mut_ptr(),
        )
    };
    if hr != 0 {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    if len == 0 {
        None
    } else {
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }
}

#[cfg(not(windows))]
pub fn my_documents_dir() -> Option<PathBuf> {
    None
}
