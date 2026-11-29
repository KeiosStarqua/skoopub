//! The OS operation that belongs in `skoopub-windows`.

use std::path::Path;

#[cfg(windows)]
pub(crate) fn unblock_file(path: &Path) -> Result<(), String> {
    skoopub_windows::unblock_file(path)
}

#[cfg(not(windows))]
pub(crate) fn unblock_file(_path: &Path) -> Result<(), String> {
    Err("unblocking downloaded files requires Windows".to_string())
}
