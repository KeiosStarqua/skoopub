//! The handful of registry reads and writes the migrated app configs need.
//! All `unsafe` is here; callers get a safe, string-based API. On non-Windows
//! hosts the same API reports "Windows only" so the workspace stays testable.

use std::ffi::c_void;

pub type HKEY = *mut c_void;
pub const HKEY_CURRENT_USER: HKEY = 0x8000_0001usize as HKEY;
pub const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002usize as HKEY;

const KEY_READ: u32 = 0x0002_0019;
const KEY_WRITE: u32 = 0x0002_0006;
const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;
const REG_BINARY: u32 = 3;
const REG_DWORD: u32 = 4;
const ERROR_SUCCESS: i32 = 0;
const ERROR_FILE_NOT_FOUND: i32 = 2;

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        key: HKEY,
        sub: *const u16,
        options: u32,
        access: u32,
        result: *mut HKEY,
    ) -> i32;
    fn RegCreateKeyExW(
        key: HKEY,
        sub: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        access: u32,
        security: *const c_void,
        result: *mut HKEY,
        disposition: *mut u32,
    ) -> i32;
    fn RegQueryValueExW(
        key: HKEY,
        value: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: HKEY,
        value: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        len: u32,
    ) -> i32;
    fn RegDeleteValueW(key: HKEY, value: *const u16) -> i32;
    fn RegDeleteTreeW(key: HKEY, sub: *const u16) -> i32;
    fn RegEnumValueW(
        key: HKEY,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        data_len: *mut u32,
    ) -> i32;
    fn RegEnumKeyExW(
        key: HKEY,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        written: *mut i64,
    ) -> i32;
    fn RegCloseKey(key: HKEY) -> i32;
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// An owned registry key handle. `write` opens for writing, creating the key
/// when it does not exist yet.
pub struct RegKey(HKEY);

#[cfg(windows)]
impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl RegKey {
    pub fn open(hive: HKEY, sub: &str, write: bool) -> Result<Self, String> {
        #[cfg(windows)]
        {
            let sub_w = wide(sub);
            let access = if write {
                KEY_READ | KEY_WRITE
            } else {
                KEY_READ
            };
            let mut handle: HKEY = std::ptr::null_mut();
            let status = unsafe { RegOpenKeyExW(hive, sub_w.as_ptr(), 0, access, &mut handle) };
            if status == ERROR_SUCCESS {
                return Ok(Self(handle));
            }
            if !write {
                return Err(format!("cannot open HKCU\\{sub}: Windows error {status}"));
            }
            let mut disposition = 0u32;
            let status = unsafe {
                RegCreateKeyExW(
                    hive,
                    sub_w.as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    access,
                    std::ptr::null(),
                    &mut handle,
                    &mut disposition,
                )
            };
            if status == ERROR_SUCCESS {
                Ok(Self(handle))
            } else {
                Err(format!("cannot create HKCU\\{sub}: Windows error {status}"))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, sub, write);
            Err("registry access is Windows only".to_string())
        }
    }

    /// `None` when the value is absent, `Some("")` when it is present but empty.
    pub fn string(&self, name: &str) -> Result<Option<String>, String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let mut kind = 0u32;
            let mut len = 0u32;
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    std::ptr::null_mut(),
                    &mut len,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if status != ERROR_SUCCESS || (kind != REG_SZ && kind != 2) {
                return Err(format!("cannot read {name}: Windows error {status}"));
            }
            let mut bytes = vec![0u8; len as usize];
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    bytes.as_mut_ptr(),
                    &mut len,
                )
            };
            if status != ERROR_SUCCESS {
                return Err(format!("cannot read {name}: Windows error {status}"));
            }
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            Ok(Some(String::from_utf16_lossy(&units)))
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err("registry access is Windows only".to_string())
        }
    }

    pub fn set_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.set_text(name, value, REG_SZ)
    }

    /// `REG_EXPAND_SZ`, for a value that may hold `%USERPROFILE%`-style entries
    /// (the user PATH): writing it as `REG_SZ` would leave those unexpanded.
    pub fn set_expand_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.set_text(name, value, REG_EXPAND_SZ)
    }

    fn set_text(&self, name: &str, value: &str, kind: u32) -> Result<(), String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let data: Vec<u8> = value
                .encode_utf16()
                .chain(Some(0))
                .flat_map(|unit| unit.to_le_bytes())
                .collect();
            let status = unsafe {
                RegSetValueExW(
                    self.0,
                    name_w.as_ptr(),
                    0,
                    kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("cannot write {name}: Windows error {status}"))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (name, value, kind);
            Err("registry access is Windows only".to_string())
        }
    }

    pub fn dword(&self, name: &str) -> Result<Option<u32>, String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let mut kind = 0u32;
            let mut len = 4u32;
            let mut bytes = [0u8; 4];
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    bytes.as_mut_ptr(),
                    &mut len,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if status != ERROR_SUCCESS || kind != REG_DWORD {
                return Err(format!("cannot read {name}: Windows error {status}"));
            }
            Ok(Some(u32::from_le_bytes(bytes)))
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err("registry access is Windows only".to_string())
        }
    }

    pub fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let bytes = value.to_le_bytes();
            let status = unsafe {
                RegSetValueExW(
                    self.0,
                    name_w.as_ptr(),
                    0,
                    REG_DWORD,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("cannot write {name}: Windows error {status}"))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (name, value);
            Err("registry access is Windows only".to_string())
        }
    }

    /// A `REG_BINARY` value, e.g. the Explorer taskbar's `StuckRects3\Settings`.
    pub fn binary(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let mut kind = 0u32;
            let mut len = 0u32;
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    std::ptr::null_mut(),
                    &mut len,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if status != ERROR_SUCCESS || kind != REG_BINARY {
                return Err(format!("cannot read {name}: Windows error {status}"));
            }
            let mut bytes = vec![0u8; len as usize];
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    bytes.as_mut_ptr(),
                    &mut len,
                )
            };
            if status != ERROR_SUCCESS {
                return Err(format!("cannot read {name}: Windows error {status}"));
            }
            bytes.truncate(len as usize);
            Ok(Some(bytes))
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err("registry access is Windows only".to_string())
        }
    }

    pub fn set_binary(&self, name: &str, value: &[u8]) -> Result<(), String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let status = unsafe {
                RegSetValueExW(
                    self.0,
                    name_w.as_ptr(),
                    0,
                    REG_BINARY,
                    value.as_ptr(),
                    value.len() as u32,
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("cannot write {name}: Windows error {status}"))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (name, value);
            Err("registry access is Windows only".to_string())
        }
    }

    pub fn delete_value(&self, name: &str) -> Result<(), String> {
        #[cfg(windows)]
        {
            let name_w = wide(name);
            let status = unsafe { RegDeleteValueW(self.0, name_w.as_ptr()) };
            if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("cannot delete {name}: Windows error {status}"))
            }
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Err("registry access is Windows only".to_string())
        }
    }
}

/// HKCU `Software\Microsoft\Command Processor` -> `AutoRun`, used by both the
/// Nushell `n` alias and Clink's loader.
pub const COMMAND_PROCESSOR: &str = "Software\\Microsoft\\Command Processor";

pub fn command_processor_autorun() -> Result<Option<String>, String> {
    RegKey::open(HKEY_CURRENT_USER, COMMAND_PROCESSOR, false)?.string("AutoRun")
}

pub fn set_command_processor_autorun(value: &str) -> Result<(), String> {
    RegKey::open(HKEY_CURRENT_USER, COMMAND_PROCESSOR, true)?.set_string("AutoRun", value)
}

pub fn delete_command_processor_autorun() -> Result<(), String> {
    RegKey::open(HKEY_CURRENT_USER, COMMAND_PROCESSOR, true)?.delete_value("AutoRun")
}

/// `HKEY_CURRENT_USER\SOFTWARE\PkLong\UniKey` (or the `HKCU`/`HKLM` short
/// forms) → the hive and subkey the safe wrappers below operate on.
#[cfg(windows)]
fn parse_reg_path(path: &str) -> Option<(HKEY, &str)> {
    let (hive, rest) = if let Some(rest) = path.strip_prefix("HKEY_CURRENT_USER\\") {
        (HKEY_CURRENT_USER, rest)
    } else if let Some(rest) = path.strip_prefix("HKCU\\") {
        (HKEY_CURRENT_USER, rest)
    } else if let Some(rest) = path.strip_prefix("HKEY_LOCAL_MACHINE\\") {
        (HKEY_LOCAL_MACHINE, rest)
    } else if let Some(rest) = path.strip_prefix("HKLM\\") {
        (HKEY_LOCAL_MACHINE, rest)
    } else {
        return None;
    };
    Some((hive, rest))
}

#[cfg(windows)]
fn units_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub fn reg_key_exists(path: &str) -> bool {
    #[cfg(windows)]
    {
        parse_reg_path(path)
            .and_then(|(hive, sub)| RegKey::open(hive, sub, false).ok())
            .is_some()
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub fn reg_get_string(path: &str, name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        let (hive, sub) = parse_reg_path(path)?;
        RegKey::open(hive, sub, false)
            .ok()?
            .string(name)
            .ok()
            .flatten()
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        None
    }
}

pub fn reg_delete_value(path: &str, name: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, true)?.delete_value(name)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        Err("registry access is Windows only".to_string())
    }
}

/// Delete a key and everything under it; a missing key is not an error. Used
/// for the Explorer blocklists, whose entries are the value names themselves.
pub fn reg_delete_tree(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        let sub_w = wide(sub);
        let status = unsafe { RegDeleteTreeW(hive, sub_w.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("cannot delete {path}: Windows error {status}"))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_set_dword(path: &str, name: &str, value: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, true)?.set_dword(name, value)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name, value);
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_set_string(path: &str, name: &str, value: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, true)?.set_string(name, value)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name, value);
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_get_binary(path: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, false)?.binary(name)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_set_expand_string(path: &str, name: &str, value: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, true)?.set_expand_string(name, value)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name, value);
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_set_binary(path: &str, name: &str, value: &[u8]) -> Result<(), String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        RegKey::open(hive, sub, true)?.set_binary(name, value)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name, value);
        Err("registry access is Windows only".to_string())
    }
}

pub fn reg_dword_values(path: &str) -> Result<Vec<(String, u32)>, String> {
    #[cfg(windows)]
    {
        let (hive, sub) =
            parse_reg_path(path).ok_or_else(|| format!("bad registry path: {path}"))?;
        let key = RegKey::open(hive, sub, false)?;
        let mut values = Vec::new();
        let mut index = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut name_len = name.len() as u32;
            let mut kind = 0u32;
            let mut data = [0u8; 8];
            let mut data_len = data.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            if kind == REG_DWORD && data_len >= 4 {
                let bytes = [data[0], data[1], data[2], data[3]];
                values.push((units_to_string(&name[..]), u32::from_le_bytes(bytes)));
            }
            index += 1;
        }
        Ok(values)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("registry access is Windows only".to_string())
    }
}

/// Every value name under `path` (e.g. the installed font families, whose
/// value names are `Family (TrueType)`). Order is registry order.
pub fn reg_value_names(path: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        let Some((hive, sub)) = parse_reg_path(path) else {
            return Vec::new();
        };
        let Ok(key) = RegKey::open(hive, sub, false) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut name_len = name.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            if name_len > 0 {
                names.push(units_to_string(&name[..name_len as usize]));
            }
            index += 1;
        }
        names
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Vec::new()
    }
}

/// Concrete executables registered under Uninstall whose display name matches,
/// e.g. UniKeyNT.exe. Directories are never returned.
#[cfg(windows)]
fn uninstall_exe_paths(name_contains: &str) -> Vec<String> {
    const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    let needle = name_contains.to_ascii_lowercase();
    let mut found = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(key) = RegKey::open(hive, UNINSTALL, false) else {
            continue;
        };
        let mut index = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut name_len = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            index += 1;
            let sub = format!("{UNINSTALL}\\{}", units_to_string(&name[..]));
            let Ok(entry) = RegKey::open(hive, &sub, false) else {
                continue;
            };
            let display = entry
                .string("DisplayName")
                .ok()
                .flatten()
                .unwrap_or_default();
            if !display.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            let icon = entry
                .string("DisplayIcon")
                .ok()
                .flatten()
                .unwrap_or_default();
            if let Some(at) = icon.to_ascii_lowercase().find(".exe") {
                found.push(icon[..at + 4].to_string());
                continue;
            }
            let install = entry
                .string("InstallLocation")
                .ok()
                .flatten()
                .unwrap_or_default();
            if !install.is_empty() {
                let exe = format!("{name_contains}.exe");
                found.push(
                    std::path::Path::new(&install)
                        .join(exe)
                        .to_string_lossy()
                        .to_string(),
                );
            }
        }
    }
    found
}

pub fn reg_uninstall_exe_paths(name_contains: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        uninstall_exe_paths(name_contains)
    }
    #[cfg(not(windows))]
    {
        let _ = name_contains;
        Vec::new()
    }
}
