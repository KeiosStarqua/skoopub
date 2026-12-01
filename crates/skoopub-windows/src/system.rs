//! OS-level operations the theme crate needs: elevation, a settings broadcast
//! and the desktop wallpaper call. All Win32 detail stays in this crate.

#[cfg(windows)]
use std::ffi::c_void;

#[cfg(windows)]
#[repr(C)]
struct SidIdentifierAuthority {
    value: [u8; 6],
}

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn AllocateAndInitializeSid(
        authority: *const SidIdentifierAuthority,
        count: u8,
        sub1: u32,
        sub2: u32,
        sub3: u32,
        sub4: u32,
        sub5: u32,
        sub6: u32,
        sub7: u32,
        sub8: u32,
        sid: *mut *mut c_void,
    ) -> i32;
    fn FreeSid(sid: *mut c_void) -> *mut c_void;
    fn CheckTokenMembership(token: *mut c_void, sid: *mut c_void, member: *mut i32) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn SendMessageTimeoutW(
        window: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: *const u16,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> usize;
    fn SystemParametersInfoW(action: u32, param: u32, value: *const u16, flags: u32) -> i32;
    fn GetForegroundWindow() -> *mut c_void;
    fn SetForegroundWindow(window: *mut c_void) -> i32;
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn last_error(context: &str) -> String {
    format!(
        "{context}: Windows error {}",
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    )
}

/// Whether the current process token is in the Administrators alias. The alias
/// is `S-1-5-32-544`, so it needs the BUILTIN domain RID *and* the admin RID;
/// with one sub-authority the SID is `S-1-5-544` and never matches.
#[cfg(windows)]
pub fn is_elevated() -> bool {
    const SECURITY_BUILTIN_DOMAIN_RID: u32 = 0x20;
    const DOMAIN_ALIAS_RID_ADMINS: u32 = 0x220;
    let authority = SidIdentifierAuthority {
        value: [0, 0, 0, 0, 0, 5],
    };
    let mut sid: *mut c_void = std::ptr::null_mut();
    let ok = unsafe {
        AllocateAndInitializeSid(
            &authority,
            2,
            SECURITY_BUILTIN_DOMAIN_RID,
            DOMAIN_ALIAS_RID_ADMINS,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut sid,
        )
    } != 0;
    if !ok || sid.is_null() {
        return false;
    }
    let mut member = 0i32;
    let checked = unsafe { CheckTokenMembership(std::ptr::null_mut(), sid, &mut member) } != 0;
    unsafe { FreeSid(sid) };
    checked && member != 0
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// Best-effort `WM_SETTINGCHANGE` to every top-level window.
#[cfg(windows)]
pub fn broadcast_setting_change(setting: &str) -> Result<(), String> {
    const HWND_BROADCAST: *mut c_void = 0xffffusize as *mut c_void;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    let text = wide(setting);
    let mut result = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            text.as_ptr(),
            SMTO_ABORTIFHUNG,
            2000,
            &mut result,
        )
    } != 0;
    if ok {
        Ok(())
    } else {
        Err(last_error("WM_SETTINGCHANGE failed"))
    }
}

#[cfg(not(windows))]
pub fn broadcast_setting_change(_setting: &str) -> Result<(), String> {
    Ok(())
}

/// Apply a desktop wallpaper permanently (`SPIF_UPDATEINIFILE | SENDCHANGE`).
#[cfg(windows)]
pub fn set_desktop_wallpaper(path: &str) -> Result<(), String> {
    const SPI_SETDESKWALLPAPER: u32 = 0x0014;
    const SPIF_UPDATEINIFILE: u32 = 0x0001;
    const SPIF_SENDCHANGE: u32 = 0x0002;
    let text = wide(path);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            text.as_ptr(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    } != 0;
    if ok {
        Ok(())
    } else {
        Err(last_error("SPI_SETDESKWALLPAPER failed"))
    }
}

#[cfg(not(windows))]
pub fn set_desktop_wallpaper(_path: &str) -> Result<(), String> {
    Ok(())
}

/// The foreground window handle, or 0. Commands that steal focus (the Komorebi
/// column reorder) save it here and give it back afterwards.
#[cfg(windows)]
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow() as isize }
}

#[cfg(not(windows))]
pub fn foreground_window() -> isize {
    0
}

#[cfg(windows)]
pub fn set_foreground_window(window: isize) {
    unsafe { SetForegroundWindow(window as *mut c_void) };
}

#[cfg(not(windows))]
pub fn set_foreground_window(_window: isize) {}
