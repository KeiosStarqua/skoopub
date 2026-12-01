//! Per-user Start Menu / Startup `.lnk` files. `IShellLinkW` and
//! `IPersistFile` are called through their vtables; no dependency on the
//! `windows` crate. All unsafe is confined here.

use std::path::Path;

#[cfg(windows)]
use std::ffi::c_void;

#[cfg(windows)]
#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[cfg(windows)]
const CLSID_SHELL_LINK: Guid = Guid {
    data1: 0x0002_1401,
    data2: 0,
    data3: 0,
    data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};

#[cfg(windows)]
const IID_ISHELLLINKW: Guid = Guid {
    data1: 0x0002_14F9,
    data2: 0,
    data3: 0,
    data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};

#[cfg(windows)]
const IID_IPERSISTFILE: Guid = Guid {
    data1: 0x0000_010B,
    data2: 0,
    data3: 0,
    data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
};

/// `IPersistFile` slots after the ten `IPersist`/`IUnknown` entries:
/// Save is 6; calling 5 (Load) on a fresh link returns ERROR_FILE_NOT_FOUND.
const IPERSISTFILE_LOAD: usize = 5;
const IPERSISTFILE_SAVE: usize = 6;

#[cfg(windows)]
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        id: *const Guid,
        out: *mut *mut c_void,
    ) -> i32;
}

#[cfg(windows)]
struct ComGuard {
    ptr: *mut c_void,
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            let vtable = *(self.ptr as *const *const usize);
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtable.add(2));
            release(self.ptr);
        }
    }
}

#[cfg(windows)]
unsafe fn slot(ptr: *mut c_void, index: usize) -> usize {
    let vtable = *(ptr as *const *const usize);
    *vtable.add(index)
}

#[cfg(windows)]
unsafe fn set_wide(ptr: *mut c_void, index: usize, value: *const u16) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 =
        std::mem::transmute(slot(ptr, index));
    f(ptr, value)
}

#[cfg(windows)]
unsafe fn set_int(ptr: *mut c_void, index: usize, value: i32) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, i32) -> i32 =
        std::mem::transmute(slot(ptr, index));
    f(ptr, value)
}

#[cfg(windows)]
unsafe fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn init_com() -> bool {
    // S_OK (0) and S_FALSE (1) both mean this thread is initialised; S_FALSE
    // means it already was, in which case we must not uninitialise it.
    unsafe { CoInitializeEx(std::ptr::null_mut(), 2) == 0 }
}

/// Write a `.lnk` at `path` pointing at `target`.
#[cfg(windows)]
pub fn create_shortcut(
    path: &Path,
    target: &Path,
    args: &str,
    working_dir: &Path,
    description: &str,
    window_style: i32,
) -> Result<(), String> {
    let own_com = init_com();
    let result = (|| {
        let mut raw = std::ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_SHELL_LINK,
                std::ptr::null_mut(),
                1,
                &IID_ISHELLLINKW,
                &mut raw,
            )
        };
        if hr != 0 || raw.is_null() {
            return Err(format!("CoCreateInstance(IShellLinkW): HRESULT {hr:#x}"));
        }
        let link = ComGuard { ptr: raw };
        unsafe {
            set_wide(raw, 20, wide(&target.to_string_lossy()).as_ptr()); // SetPath
            set_wide(raw, 7, wide(description).as_ptr()); // SetDescription
            set_wide(raw, 9, wide(&working_dir.to_string_lossy()).as_ptr()); // SetWorkingDirectory
            set_wide(raw, 11, wide(args).as_ptr()); // SetArguments
            set_int(raw, 15, window_style); // SetShowCmd
        }

        let mut persist = std::ptr::null_mut();
        unsafe {
            let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
                std::mem::transmute(slot(raw, 0));
            let hr = qi(raw, &IID_IPERSISTFILE, &mut persist);
            if hr != 0 || persist.is_null() {
                return Err(format!("QueryInterface(IPersistFile): HRESULT {hr:#x}"));
            }
        }
        let file = ComGuard { ptr: persist };
        unsafe {
            let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
                std::mem::transmute(slot(persist, IPERSISTFILE_SAVE));
            let hr = save(persist, wide(&path.to_string_lossy()).as_ptr(), 1);
            if hr != 0 {
                return Err(format!("IPersistFile::Save: HRESULT {hr:#x}"));
            }
        }
        drop(file);
        drop(link);
        Ok(())
    })();
    if own_com {
        unsafe { CoUninitialize() };
    }
    result
}

/// The target path stored in a `.lnk`, if it can be loaded.
#[cfg(windows)]
pub fn shortcut_target(path: &Path) -> Option<String> {
    if !init_com() {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            1,
            &IID_ISHELLLINKW,
            &mut raw,
        )
    };
    if hr != 0 || raw.is_null() {
        return None;
    }
    let link = ComGuard { ptr: raw };
    let mut persist = std::ptr::null_mut();
    unsafe {
        let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
            std::mem::transmute(slot(raw, 0));
        if qi(raw, &IID_IPERSISTFILE, &mut persist) != 0 || persist.is_null() {
            return None;
        }
    }
    let file = ComGuard { ptr: persist };
    unsafe {
        let load: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            std::mem::transmute(slot(persist, IPERSISTFILE_LOAD));
        if load(persist, wide(&path.to_string_lossy()).as_ptr(), 0) != 0 {
            return None;
        }
        let mut buf = [0u16; 1024];
        let get_path: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            i32,
            *mut c_void,
            u32,
        ) -> i32 = std::mem::transmute(slot(raw, 3));
        if get_path(
            raw,
            buf.as_mut_ptr(),
            buf.len() as i32,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(not(windows))]
pub fn create_shortcut(
    _path: &Path,
    _target: &Path,
    _args: &str,
    _working_dir: &Path,
    _description: &str,
    _window_style: i32,
) -> Result<(), String> {
    Err("creating .lnk files is Windows only".to_string())
}

#[cfg(not(windows))]
pub fn shortcut_target(_path: &Path) -> Option<String> {
    None
}

/// Create `<Startup>\<name>.lnk`. This is the form both portable-app installers
/// use; they do not need to choose a window style.
#[cfg(windows)]
pub fn create_startup_shortcut(
    name: &str,
    target: &Path,
    args: &str,
    working_dir: &Path,
    description: &str,
) -> Result<std::path::PathBuf, String> {
    let appdata =
        std::env::var_os("APPDATA").ok_or("APPDATA is not set - no per-user Startup folder")?;
    let folder = std::path::PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup");
    std::fs::create_dir_all(&folder).map_err(|err| err.to_string())?;
    let path = folder.join(format!("{name}.lnk"));
    create_shortcut(&path, target, args, working_dir, description, 7)?;
    Ok(path)
}

#[cfg(not(windows))]
pub fn create_startup_shortcut(
    _name: &str,
    _target: &Path,
    _args: &str,
    _working_dir: &Path,
    _description: &str,
) -> Result<std::path::PathBuf, String> {
    Err("creating .lnk files is Windows only".to_string())
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn DeleteFileW(path: *const u16) -> i32;
}

/// Drop the Mark-of-the-Web stream a downloaded portable exe arrives with.
#[cfg(windows)]
pub fn unblock_file(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let mut stream: Vec<u16> = path.as_os_str().encode_wide().collect();
    stream.extend(":Zone.Identifier".encode_utf16());
    stream.push(0);
    let ok = unsafe { DeleteFileW(stream.as_ptr()) } != 0;
    if ok {
        Ok(())
    } else {
        Err(format!(
            "could not unblock {}: Windows error {}",
            path.display(),
            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
        ))
    }
}

#[cfg(not(windows))]
pub fn unblock_file(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn create_then_read_a_shortcut() {
        let dir = std::env::temp_dir().join(format!("skoopub-lnk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.exe");
        std::fs::write(&target, b"x").unwrap();
        let link = dir.join("probe.lnk");

        create_shortcut(&link, &target, "args", &dir, "probe", 7).unwrap();
        // temp_dir may hand back an 8.3 short name; COM stores the long one.
        let stored = shortcut_target(&link).unwrap();
        assert_eq!(
            std::fs::canonicalize(stored).unwrap(),
            std::fs::canonicalize(&target).unwrap()
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
