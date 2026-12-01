//! The OS operations that belong in `skoopub-windows`. The Windows branch is
//! the contract; the other branch exists so `cargo test` runs on any host.

use std::path::{Path, PathBuf};

#[cfg(windows)]
pub(crate) fn sha256_hex(bytes: &[u8]) -> Result<String, String> {
    skoopub_windows::sha256_hex(bytes)
}

#[cfg(not(windows))]
pub(crate) fn sha256_hex(_bytes: &[u8]) -> Result<String, String> {
    Err("SHA-256 hashing requires Windows".to_string())
}

#[cfg(windows)]
pub(crate) fn extract_zip(bytes: &[u8], destination: &Path) -> Result<(), String> {
    skoopub_windows::extract_zip(bytes, destination)
}

#[cfg(not(windows))]
pub(crate) fn extract_zip(_bytes: &[u8], _destination: &Path) -> Result<(), String> {
    Err("zip extraction requires Windows".to_string())
}

#[cfg(windows)]
pub(crate) fn create_startup_shortcut(
    name: &str,
    target: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<PathBuf, String> {
    skoopub_windows::create_startup_shortcut(name, target, "", working_dir, description)
}

#[cfg(not(windows))]
pub(crate) fn create_startup_shortcut(
    _name: &str,
    _target: &Path,
    _working_dir: &Path,
    _description: &str,
) -> Result<PathBuf, String> {
    Err("Startup shortcuts require Windows".to_string())
}

#[cfg(windows)]
pub(crate) fn unblock_file(path: &Path) -> Result<(), String> {
    skoopub_windows::unblock_file(path)
}

#[cfg(not(windows))]
pub(crate) fn unblock_file(_path: &Path) -> Result<(), String> {
    Err("unblocking downloaded files requires Windows".to_string())
}
