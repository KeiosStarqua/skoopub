//! Read-only device-manager queries for the mouse driver inspection
//! (`skoopub mouse-setup driver`): present PnP devices and their driver keys,
//! the class filter values, the kernel driver services, Authenticode status and
//! file versions. This replaces the script's `Get-PnpDevice`,
//! `Get-PnpDeviceProperty`, `Get-CimInstance Win32_SystemDriver` and
//! `Get-AuthenticodeSignature` calls; nothing here writes anything.
//!
//! Every Win32 call is `cfg(windows)` with a portable twin that reports
//! "Windows only", so the workspace tests off Windows.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub instance_id: String,
    pub name: String,
    pub class: String,
    /// `OK`, `Error` or `Unknown`, like `Get-PnpDevice`'s `Status`.
    pub status: String,
    pub problem: u32,
    pub service: Option<String>,
    pub inf_path: Option<String>,
    pub driver_version: Option<String>,
    pub driver_provider: Option<String>,
    pub driver_date: Option<String>,
    pub bus_reported: Option<String>,
    pub parent: Option<String>,
}

/// `UpperFilters` / `LowerFilters` of one device setup class.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassFilters {
    pub upper: Vec<String>,
    pub lower: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverService {
    pub name: String,
    pub image_path: Option<String>,
}

/// `@input.inf,%hid.mouse;HID-compliant mouse` -> `HID-compliant mouse`.
/// Windows stores indirect strings; the readable half is the fallback text.
pub fn indirect_tail(text: &str) -> String {
    if text.starts_with('@') {
        if let Some((_, tail)) = text.rsplit_once(';') {
            return tail.trim().to_string();
        }
    }
    text.to_string()
}

/// Decode a `REG_MULTI_SZ` blob (UTF-16LE, NUL-separated, NUL-terminated).
pub fn multi_string_values(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    split_utf16(&units)
}

fn split_utf16(units: &[u16]) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = Vec::new();
    for &unit in units {
        if unit == 0 {
            if !current.is_empty() {
                values.push(String::from_utf16_lossy(&current));
                current.clear();
            }
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        values.push(String::from_utf16_lossy(&current));
    }
    values
}

/// Every present device instance, like `Get-PnpDevice -PresentOnly`.
#[cfg(windows)]
pub fn present_devices() -> Result<Vec<Device>, String> {
    use std::ffi::c_void;

    unsafe {
        let set = SetupDiGetClassDevsW(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut::<c_void>(),
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        );
        if set as isize == INVALID {
            return Err(last_error("SetupDiGetClassDevsW"));
        }
        let mut devices = Vec::new();
        let mut index = 0u32;
        loop {
            let mut info = SpDevinfoData::new();
            if SetupDiEnumDeviceInfo(set, index, &mut info) == 0 {
                break;
            }
            devices.push(read_device(set, &mut info));
            index += 1;
        }
        SetupDiDestroyDeviceInfoList(set);
        Ok(devices)
    }
}

#[cfg(not(windows))]
pub fn present_devices() -> Result<Vec<Device>, String> {
    Err("PnP device inspection requires Windows".to_string())
}

/// One device by instance id, present or not (the parent chain of an unplugged
/// node is still named), or `None` when the id does not resolve.
#[cfg(windows)]
pub fn device(instance_id: &str) -> Option<Device> {
    unsafe {
        let set = SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut());
        if set as isize == INVALID {
            return None;
        }
        let mut info = SpDevinfoData::new();
        let id = wide(instance_id);
        let opened =
            SetupDiOpenDeviceInfoW(set, id.as_ptr(), std::ptr::null_mut(), 0, &mut info) != 0;
        let found = opened.then(|| read_device(set, &mut info));
        SetupDiDestroyDeviceInfoList(set);
        found
    }
}

#[cfg(not(windows))]
pub fn device(_instance_id: &str) -> Option<Device> {
    None
}

/// `UpperFilters` / `LowerFilters` of a class GUID under
/// `HKLM\SYSTEM\CurrentControlSet\Control\Class`; `None` when the class key is
/// absent.
#[cfg(windows)]
pub fn class_filters(guid: &str) -> Option<ClassFilters> {
    let sub = format!("SYSTEM\\CurrentControlSet\\Control\\Class\\{guid}");
    let key = reg_open(&sub)?;
    let upper = reg_multi_string(key, "UpperFilters");
    let lower = reg_multi_string(key, "LowerFilters");
    reg_close(key);
    Some(ClassFilters { upper, lower })
}

#[cfg(not(windows))]
pub fn class_filters(_guid: &str) -> Option<ClassFilters> {
    None
}

/// Every kernel / file-system driver service, with its raw `ImagePath`.
#[cfg(windows)]
pub fn driver_services() -> Vec<DriverService> {
    let Some(root) = reg_open("SYSTEM\\CurrentControlSet\\Services") else {
        return Vec::new();
    };
    let mut services = Vec::new();
    for name in reg_subkeys(root) {
        let Some(key) = reg_open_under(root, &name) else {
            continue;
        };
        let kind = reg_dword(key, "Type").unwrap_or(0);
        if kind & SERVICE_DRIVER != 0 {
            services.push(DriverService {
                image_path: reg_string(key, "ImagePath"),
                name,
            });
        }
        reg_close(key);
    }
    reg_close(root);
    services
}

#[cfg(not(windows))]
pub fn driver_services() -> Vec<DriverService> {
    Vec::new()
}

/// `Valid`, `NotSigned`, `HashMismatch`, `NotTrusted` or `UnknownError (0x..)`,
/// the names `Get-AuthenticodeSignature` reports. `WinVerifyTrust` checks the
/// embedded signature chain; it never installs or changes a certificate.
#[cfg(windows)]
pub fn image_signature(path: &str) -> String {
    use std::ffi::c_void;

    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_NONE: u32 = 0;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_IGNORE: u32 = 0;
    const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100u32 as i32;
    const TRUST_E_BAD_DIGEST: i32 = 0x8009_6010u32 as i32;
    const TRUST_E_EXPLICIT_DISTRUST: i32 = 0x800B_0111u32 as i32;
    const CERT_E_UNTRUSTEDROOT: i32 = 0x800B_0109u32 as i32;
    const CERT_E_EXPIRED: i32 = 0x800B_0101u32 as i32;
    const CERT_E_CHAINING: i32 = 0x800B_010Au32 as i32;

    let file = wide(path);
    let mut file_info = WinTrustFileInfo {
        cb_struct: std::mem::size_of::<WinTrustFileInfo>() as u32,
        path: file.as_ptr(),
        file: std::ptr::null_mut::<c_void>(),
        known_subject: std::ptr::null(),
    };
    let mut data = WinTrustData {
        cb_struct: std::mem::size_of::<WinTrustData>() as u32,
        policy_callback: std::ptr::null_mut(),
        sip_client: std::ptr::null_mut(),
        ui_choice: WTD_UI_NONE,
        revocation_checks: WTD_REVOKE_NONE,
        union_choice: WTD_CHOICE_FILE,
        file: &mut file_info,
        state_action: WTD_STATEACTION_IGNORE,
        state_data: std::ptr::null_mut(),
        url_reference: std::ptr::null(),
        prov_flags: 0,
        ui_context: 0,
        signature_settings: std::ptr::null_mut(),
    };
    let action = Guid {
        d1: 0x00AA_C56B,
        d2: 0xCD44,
        d3: 0x11D0,
        d4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
    };
    let status = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut::<c_void>(),
            &action,
            &mut data as *mut WinTrustData as *mut c_void,
        )
    };
    match status {
        0 => "Valid".to_string(),
        TRUST_E_NOSIGNATURE => "NotSigned".to_string(),
        TRUST_E_BAD_DIGEST => "HashMismatch".to_string(),
        TRUST_E_EXPLICIT_DISTRUST | CERT_E_UNTRUSTEDROOT | CERT_E_CHAINING | CERT_E_EXPIRED => {
            "NotTrusted".to_string()
        }
        other => format!("UnknownError (0x{:08X})", other as u32),
    }
}

#[cfg(not(windows))]
pub fn image_signature(_path: &str) -> String {
    "error: signature verification requires Windows".to_string()
}

/// The image's `a.b.c.d` file version, like `VersionInfo.FileVersion`.
#[cfg(windows)]
pub fn image_version(path: &str) -> Option<String> {
    let path_w = wide(path);
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(path_w.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    let read = unsafe {
        GetFileVersionInfoW(
            path_w.as_ptr(),
            0,
            size,
            buffer.as_mut_ptr() as *mut std::ffi::c_void,
        )
    };
    if read == 0 {
        return None;
    }
    let mut block: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut length = 0u32;
    let info = unsafe {
        VerQueryValueW(
            buffer.as_ptr() as *const std::ffi::c_void,
            wide("\\").as_ptr(),
            &mut block,
            &mut length,
        )
    };
    if info == 0 || block.is_null() || length < 16 {
        return None;
    }
    // VS_FIXEDFILEINFO: signature (4), strucVersion (4), then the file version.
    let ms = unsafe { std::ptr::read_unaligned((block as *const u32).add(2)) };
    let ls = unsafe { std::ptr::read_unaligned((block as *const u32).add(3)) };
    Some(format!(
        "{}.{}.{}.{}",
        ms >> 16,
        ms & 0xffff,
        ls >> 16,
        ls & 0xffff
    ))
}

#[cfg(not(windows))]
pub fn image_version(_path: &str) -> Option<String> {
    None
}

/// `true` when the file exists; kept here so callers need one module for every
/// driver-file question.
pub fn image_exists(path: &str) -> bool {
    Path::new(path).is_file()
}

#[cfg(windows)]
use std::ffi::c_void;

#[cfg(windows)]
type Handle = *mut c_void;

#[cfg(windows)]
const INVALID: isize = -1;
#[cfg(windows)]
const DIGCF_PRESENT: u32 = 0x02;
#[cfg(windows)]
const DIGCF_ALLCLASSES: u32 = 0x04;
#[cfg(windows)]
const SPDRP_DEVICEDESC: u32 = 0x00;
#[cfg(windows)]
const SPDRP_SERVICE: u32 = 0x04;
#[cfg(windows)]
const SPDRP_CLASS: u32 = 0x07;
#[cfg(windows)]
const SPDRP_DRIVER: u32 = 0x09;
#[cfg(windows)]
const SPDRP_FRIENDLYNAME: u32 = 0x0C;
#[cfg(windows)]
const DICS_FLAG_GLOBAL: u32 = 0x01;
#[cfg(windows)]
const DIREG_DEV: u32 = 0x01;
#[cfg(windows)]
const DIREG_DRV: u32 = 0x02;
#[cfg(windows)]
const DN_HAS_PROBLEM: u32 = 0x0000_0400;
#[cfg(windows)]
const SERVICE_DRIVER: u32 = 0x0B;
#[cfg(windows)]
const KEY_READ: u32 = 0x0002_0019;
#[cfg(windows)]
const REG_SZ: u32 = 1;
#[cfg(windows)]
const REG_EXPAND_SZ: u32 = 2;
#[cfg(windows)]
const REG_MULTI_SZ: u32 = 7;
#[cfg(windows)]
const MAX_VALUE: u32 = 4096;

#[cfg(windows)]
#[repr(C)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[cfg(windows)]
#[repr(C)]
struct SpDevinfoData {
    cb_size: u32,
    class_guid: Guid,
    dev_inst: u32,
    reserved: usize,
}

#[cfg(windows)]
impl SpDevinfoData {
    fn new() -> Self {
        SpDevinfoData {
            cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
            class_guid: Guid {
                d1: 0,
                d2: 0,
                d3: 0,
                d4: [0; 8],
            },
            dev_inst: 0,
            reserved: 0,
        }
    }
}

#[cfg(windows)]
#[repr(C)]
struct WinTrustFileInfo {
    cb_struct: u32,
    path: *const u16,
    file: *mut c_void,
    known_subject: *const Guid,
}

#[cfg(windows)]
#[repr(C)]
struct WinTrustData {
    cb_struct: u32,
    policy_callback: *mut c_void,
    sip_client: *mut c_void,
    ui_choice: u32,
    revocation_checks: u32,
    union_choice: u32,
    file: *mut WinTrustFileInfo,
    state_action: u32,
    state_data: *mut c_void,
    url_reference: *const u16,
    prov_flags: u32,
    ui_context: u32,
    signature_settings: *mut c_void,
}

#[cfg(windows)]
#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const Guid,
        enumerator: *const u16,
        parent: *mut c_void,
        flags: u32,
    ) -> Handle;
    fn SetupDiEnumDeviceInfo(set: Handle, index: u32, info: *mut SpDevinfoData) -> i32;
    fn SetupDiGetDeviceInstanceIdW(
        set: Handle,
        info: *mut SpDevinfoData,
        buffer: *mut u16,
        size: u32,
        required: *mut u32,
    ) -> i32;
    fn SetupDiGetDeviceRegistryPropertyW(
        set: Handle,
        info: *mut SpDevinfoData,
        property: u32,
        kind: *mut u32,
        buffer: *mut u8,
        size: u32,
        required: *mut u32,
    ) -> i32;
    fn SetupDiOpenDevRegKey(
        set: Handle,
        info: *mut SpDevinfoData,
        scope: u32,
        profile: u32,
        key_type: u32,
        access: u32,
    ) -> Handle;
    fn SetupDiOpenDeviceInfoW(
        set: Handle,
        instance: *const u16,
        parent: *mut c_void,
        flags: u32,
        info: *mut SpDevinfoData,
    ) -> i32;
    fn SetupDiCreateDeviceInfoList(class_guid: *const Guid, parent: Handle) -> Handle;
    fn SetupDiDestroyDeviceInfoList(set: Handle) -> i32;
}

#[cfg(windows)]
#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Get_DevNode_Status(status: *mut u32, problem: *mut u32, dev_inst: u32, flags: u32)
        -> u32;
    fn CM_Get_Parent(parent: *mut u32, dev_inst: u32, flags: u32) -> u32;
    fn CM_Get_Device_IDW(dev_inst: u32, buffer: *mut u16, size: u32, flags: u32) -> u32;
}

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        key: Handle,
        sub: *const u16,
        options: u32,
        access: u32,
        result: *mut Handle,
    ) -> i32;
    fn RegQueryValueExW(
        key: Handle,
        value: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegEnumKeyExW(
        key: Handle,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        written: *mut i64,
    ) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
}

#[cfg(windows)]
#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(
        data: *const c_void,
        sub: *const u16,
        out: *mut *mut c_void,
        len: *mut u32,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "wintrust")]
extern "system" {
    fn WinVerifyTrust(window: Handle, action: *const Guid, data: *mut c_void) -> i32;
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn utf16_to_string(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(windows)]
fn last_error(context: &str) -> String {
    format!(
        "{context}: Windows error {}",
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    )
}

#[cfg(windows)]
unsafe fn read_device(set: Handle, info: &mut SpDevinfoData) -> Device {
    let mut id_buffer = [0u16; MAX_VALUE as usize];
    let mut needed = 0u32;
    let instance_id =
        if SetupDiGetDeviceInstanceIdW(set, info, id_buffer.as_mut_ptr(), MAX_VALUE, &mut needed)
            != 0
        {
            utf16_to_string(&id_buffer)
        } else {
            String::new()
        };

    let name = property(set, info, SPDRP_FRIENDLYNAME)
        .map(|text| indirect_tail(&text))
        .filter(|text| !text.is_empty())
        .or_else(|| property(set, info, SPDRP_DEVICEDESC).map(|text| indirect_tail(&text)))
        .unwrap_or_default();
    let class = property(set, info, SPDRP_CLASS).unwrap_or_default();
    let service = property(set, info, SPDRP_SERVICE).filter(|text| !text.is_empty());
    let inf_path = property(set, info, SPDRP_DRIVER).filter(|text| !text.is_empty());

    let (status, problem) = devnode_status(info.dev_inst);

    let driver = {
        let key = SetupDiOpenDevRegKey(set, info, DICS_FLAG_GLOBAL, 0, DIREG_DRV, KEY_READ);
        if key as isize == INVALID {
            None
        } else {
            let values = (
                reg_string(key, "DriverVersion"),
                reg_string(key, "ProviderName"),
                reg_string(key, "DriverDate"),
            );
            reg_close(key);
            Some(values)
        }
    };
    let device_key = {
        let key = SetupDiOpenDevRegKey(set, info, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ);
        if key as isize == INVALID {
            None
        } else {
            let value = reg_string(key, "BusReportedDeviceDesc");
            reg_close(key);
            value
        }
    };

    let (driver_version, driver_provider, driver_date) = driver.unwrap_or((None, None, None));
    Device {
        instance_id,
        name,
        class,
        status,
        problem,
        service,
        inf_path,
        driver_version,
        driver_provider,
        driver_date,
        bus_reported: device_key,
        parent: parent_of(info.dev_inst),
    }
}

#[cfg(windows)]
unsafe fn property(set: Handle, info: &mut SpDevinfoData, id: u32) -> Option<String> {
    let mut buffer = [0u16; MAX_VALUE as usize];
    let mut kind = 0u32;
    let mut needed = 0u32;
    let ok = SetupDiGetDeviceRegistryPropertyW(
        set,
        info,
        id,
        &mut kind,
        buffer.as_mut_ptr() as *mut u8,
        MAX_VALUE,
        &mut needed,
    );
    (ok != 0).then(|| utf16_to_string(&buffer))
}

#[cfg(windows)]
unsafe fn devnode_status(dev_inst: u32) -> (String, u32) {
    let mut status = 0u32;
    let mut problem = 0u32;
    if CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) != 0 {
        return ("Unknown".to_string(), 0);
    }
    if status & DN_HAS_PROBLEM != 0 {
        ("Error".to_string(), problem)
    } else {
        ("OK".to_string(), 0)
    }
}

#[cfg(windows)]
unsafe fn parent_of(dev_inst: u32) -> Option<String> {
    let mut parent = 0u32;
    if CM_Get_Parent(&mut parent, dev_inst, 0) != 0 || parent == 0 {
        return None;
    }
    let mut buffer = [0u16; MAX_VALUE as usize];
    if CM_Get_Device_IDW(parent, buffer.as_mut_ptr(), MAX_VALUE, 0) != 0 {
        return None;
    }
    Some(utf16_to_string(&buffer))
}

#[cfg(windows)]
fn reg_open(sub: &str) -> Option<Handle> {
    let sub_w = wide(sub);
    let mut key: Handle = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            0x8000_0002usize as Handle,
            sub_w.as_ptr(),
            0,
            KEY_READ,
            &mut key,
        )
    };
    (status == 0 && !key.is_null()).then_some(key)
}

#[cfg(windows)]
fn reg_open_under(parent: Handle, name: &str) -> Option<Handle> {
    let name_w = wide(name);
    let mut key: Handle = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(parent, name_w.as_ptr(), 0, KEY_READ, &mut key) };
    (status == 0 && !key.is_null()).then_some(key)
}

#[cfg(windows)]
fn reg_close(key: Handle) {
    unsafe {
        RegCloseKey(key);
    }
}

#[cfg(windows)]
fn reg_value(key: Handle, name: &str) -> Option<(u32, Vec<u8>)> {
    let name_w = wide(name);
    let mut kind = 0u32;
    let mut len = 0u32;
    unsafe {
        let status = RegQueryValueExW(
            key,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut len,
        );
        if status != 0 {
            return None;
        }
        let mut data = vec![0u8; len as usize + 2];
        let status = RegQueryValueExW(
            key,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            data.as_mut_ptr(),
            &mut len,
        );
        if status != 0 {
            return None;
        }
        data.truncate(len as usize);
        Some((kind, data))
    }
}

#[cfg(windows)]
fn reg_string(key: Handle, name: &str) -> Option<String> {
    let (kind, data) = reg_value(key, name)?;
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return None;
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = utf16_to_string(&units);
    (!text.is_empty()).then_some(text)
}

#[cfg(windows)]
fn reg_multi_string(key: Handle, name: &str) -> Vec<String> {
    let Some((kind, data)) = reg_value(key, name) else {
        return Vec::new();
    };
    if kind == REG_MULTI_SZ {
        multi_string_values(&data)
    } else if kind == REG_SZ || kind == REG_EXPAND_SZ {
        reg_string(key, name).into_iter().collect()
    } else {
        Vec::new()
    }
}

#[cfg(windows)]
fn reg_dword(key: Handle, name: &str) -> Option<u32> {
    let (kind, data) = reg_value(key, name)?;
    if kind != 4 || data.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
}

#[cfg(windows)]
fn reg_subkeys(key: Handle) -> Vec<String> {
    let mut names = Vec::new();
    let mut index = 0u32;
    loop {
        let mut buffer = [0u16; 512];
        let mut len = buffer.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                buffer.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            break;
        }
        names.push(utf16_to_string(&buffer));
        index += 1;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indirect_strings_fall_back_to_their_readable_half() {
        assert_eq!(
            indirect_tail("@input.inf,%hid.mouse;HID-compliant mouse"),
            "HID-compliant mouse"
        );
        assert_eq!(indirect_tail("HID-compliant mouse"), "HID-compliant mouse");
        assert_eq!(indirect_tail("@no.semicolon"), "@no.semicolon");
    }

    #[test]
    fn multi_strings_decode_utf16_pairs() {
        let mut bytes = Vec::new();
        for text in ["mouclass", "LogiLDA"] {
            for unit in text.encode_utf16() {
                bytes.extend(unit.to_le_bytes());
            }
            bytes.extend(0u16.to_le_bytes());
        }
        bytes.extend(0u16.to_le_bytes());
        assert_eq!(multi_string_values(&bytes), vec!["mouclass", "LogiLDA"]);
        assert!(multi_string_values(&[]).is_empty());
    }
}
