//! The Windows truth the installer cannot get portably: who runs `tailscaled`,
//! whether the Tailscale service owns one of them, HTTPS fetches (WinHTTP),
//! detached background jobs and a local timestamp for backups.
//!
//! Every `unsafe` block in the workspace lives in this crate. The Win32 calls
//! are `cfg(windows)`; on other hosts the same API returns empty/`None`/`Err`
//! so the workspace stays testable on a dev machine that is not Windows.

#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::c_void;

pub mod archive;
pub mod licensing;
pub mod registry;
pub mod shell;
pub mod shortcut;
pub mod system;
pub mod tray;
pub mod volumes;
pub mod wmi;
pub use archive::{extract_zip, sha256_hex};
pub use registry::{
    command_processor_autorun, delete_command_processor_autorun, reg_delete_value,
    reg_dword_values, reg_get_binary, reg_get_string, reg_key_exists, reg_set_binary,
    reg_set_dword, reg_set_string, reg_uninstall_exe_paths, reg_value_names,
    set_command_processor_autorun, RegKey, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
};
pub use shortcut::{create_shortcut, create_startup_shortcut, shortcut_target, unblock_file};
pub use tray::{
    close_running, confirm, detach_console, instance_running, run_icon, single_instance,
    spawn_console, Instance,
};
pub use volumes::{logical_volumes, VolumeInfo};

type Handle = *mut c_void;

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const INVALID_HANDLE_VALUE: isize = -1;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_TERMINATE: u32 = 0x0001;
const SC_MANAGER_CONNECT: u32 = 0x0001;
const SERVICE_QUERY_STATUS: u32 = 0x0004;
const SERVICE_QUERY_CONFIG: u32 = 0x0001;
const SC_STATUS_PROCESS_INFO: u32 = 0;
const SERVICE_RUNNING: u32 = 0x0000_0004;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
/// A theme file is ~15 KB; anything this large is not a theme.
const HTTP_BODY_LIMIT: usize = 4 * 1024 * 1024;

#[cfg(windows)]
#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    pid: u32,
    default_heap_id: usize,
    module_id: u32,
    cnt_threads: u32,
    parent_pid: u32,
    pri_class_base: i32,
    flags: u32,
    exe_file: [u16; 260],
}

#[cfg(windows)]
#[repr(C)]
struct ServiceStatusProcess {
    service_type: u32,
    current_state: u32,
    controls_accepted: u32,
    win32_exit_code: u32,
    service_specific_exit_code: u32,
    checkpoint: u32,
    wait_hint: u32,
    process_id: u32,
    service_flags: u32,
}

#[cfg(windows)]
#[repr(C)]
struct QueryServiceConfigW {
    service_type: u32,
    start_type: u32,
    error_control: u32,
    binary_path: *mut u16,
    load_order_group: *mut u16,
    tag_id: u32,
    dependencies: *mut u16,
    service_start_name: *mut u16,
    display_name: *mut u16,
}

#[cfg(windows)]
#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[cfg(windows)]
#[repr(C)]
struct StartupInfoW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_chars: u32,
    y_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    reserved2: u16,
    reserved2_ptr: *mut u8,
    stdin: Handle,
    stdout: Handle,
    stderr: Handle,
}

#[cfg(windows)]
#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    process_id: u32,
    thread_id: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(time: *mut SystemTime);
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn QueryFullProcessImageNameW(
        process: Handle,
        flags: u32,
        buf: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *mut c_void,
        thread_attributes: *mut c_void,
        inherit_handles: i32,
        creation_flags: u32,
        environment: *mut c_void,
        current_directory: *const u16,
        startup_info: *mut StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {
    fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> Handle;
    fn OpenServiceW(scm: Handle, name: *const u16, access: u32) -> Handle;
    fn QueryServiceStatusEx(
        service: Handle,
        info: u32,
        buf: *mut u8,
        len: u32,
        needed: *mut u32,
    ) -> i32;
    fn QueryServiceConfigW(service: Handle, buf: *mut u8, len: u32, needed: *mut u32) -> i32;
    fn CloseServiceHandle(handle: Handle) -> i32;
    fn CredReadW(
        target: *const u16,
        kind: u32,
        flags: u32,
        credential: *mut *mut Credential,
    ) -> i32;
    fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
    fn CredFree(buffer: *mut c_void);
}

/// A generic credential from Windows Credential Manager (advapi32 layout).
#[cfg(windows)]
#[allow(dead_code)] // every field is written for the OS, not read here
#[repr(C)]
struct Credential {
    flags: u32,
    kind: u32,
    target_name: *const u16,
    comment: *const u16,
    last_written_low: u32,
    last_written_high: u32,
    blob_size: u32,
    blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut c_void,
    target_alias: *const u16,
    user_name: *const u16,
}

#[cfg(windows)]
#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access: u32,
        proxy: *const u16,
        bypass: *const u16,
        flags: u32,
    ) -> Handle;
    fn WinHttpConnect(session: Handle, host: *const u16, port: u16, reserved: u32) -> Handle;
    fn WinHttpOpenRequest(
        connect: Handle,
        verb: *const u16,
        path: *const u16,
        version: *const u16,
        referrer: *const u16,
        types: *const *const u16,
        flags: u32,
    ) -> Handle;
    fn WinHttpSendRequest(
        request: Handle,
        headers: *const u16,
        headers_len: u32,
        optional: *mut c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: Handle,
        info: u32,
        name: *const u16,
        buffer: *mut c_void,
        len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpReadData(request: Handle, buffer: *mut c_void, len: u32, read: *mut u32) -> i32;
    fn WinHttpSetTimeouts(
        session: Handle,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: Handle) -> i32;
}

/// A WinHTTP handle that closes itself, so every early return below still frees it.
#[cfg(windows)]
struct Owned(Handle);

#[cfg(windows)]
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub struct Process {
    pub pid: u32,
    pub parent_pid: u32,
    pub path: String,
}

pub struct Service {
    pub running: bool,
    pub pid: u32,
    pub binary: String,
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn wide_at(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

#[cfg(windows)]
fn image_path(pid: u32) -> String {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } != 0;
    unsafe { CloseHandle(handle) };
    if ok {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

/// Every live process whose image is `tailscaled.exe`.
#[cfg(windows)]
pub fn tailscaled_processes() -> Vec<Process> {
    processes_named("tailscaled.exe")
}

#[cfg(not(windows))]
pub fn tailscaled_processes() -> Vec<Process> {
    Vec::new()
}

/// Every live process whose image file name matches `image`, case-insensitively.
#[cfg(windows)]
pub fn processes_named(image: &str) -> Vec<Process> {
    let mut found = Vec::new();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot as isize == INVALID_HANDLE_VALUE {
        return found;
    }
    let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
    entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let len = entry
            .exe_file
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.exe_file.len());
        if String::from_utf16_lossy(&entry.exe_file[..len]).eq_ignore_ascii_case(image) {
            found.push(Process {
                pid: entry.pid,
                parent_pid: entry.parent_pid,
                path: image_path(entry.pid),
            });
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    found
}

#[cfg(not(windows))]
pub fn processes_named(_image: &str) -> Vec<Process> {
    Vec::new()
}

/// Whether `pid` is still running. A detached clone job records its pid so
/// `skoopub repos clone --report` can tell a slow clone from a failed one.
#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    unsafe { CloseHandle(handle) };
    ok && code == STILL_ACTIVE
}

#[cfg(not(windows))]
pub fn process_alive(_pid: u32) -> bool {
    false
}

/// `yyyyMMdd-HHmmss` in local time, for the `.bak.<stamp>` files the installer
/// has always written next to a replaced config.
#[cfg(windows)]
pub fn local_stamp() -> String {
    let mut now: SystemTime = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut now) };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

#[cfg(not(windows))]
pub fn local_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let total = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (total / 86_400) as i64;
    let secs = total % 86_400;
    // civil_from_days (Howard Hinnant), UTC on non-Windows hosts.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// A console child started from this process would otherwise get a window of
/// its own when this process has no console (a detached watcher), which shows up
/// as a window flashing open on every run.
#[cfg(windows)]
pub fn hide_console(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Portable stub: nothing to hide.
#[cfg(not(windows))]
pub fn hide_console(_command: &mut std::process::Command) {}

/// Start a child that outlives this process and owns no console, so a long
/// download can finish after the installer window is gone.
#[cfg(windows)]
pub fn spawn_detached(command: &mut std::process::Command) -> Result<u32, String> {
    use std::os::windows::process::CommandExt;
    command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    command
        .spawn()
        .map(|child| child.id())
        .map_err(|err| err.to_string())
}

/// `spawn_detached` for a daemon: the child inherits none of our handles, so a
/// caller that captures this process's output is not held open until the
/// daemon exits (`Command::spawn` always passes the caller's handles on).
#[cfg(windows)]
pub fn spawn_detached_silent(exe: &std::path::Path, args: &[String]) -> Result<u32, String> {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let application = wide(&exe.to_string_lossy());
    let mut line = quote_arg(&exe.to_string_lossy());
    for arg in args {
        line.push(' ');
        line.push_str(&quote_arg(arg));
    }
    let mut line = wide(&line);
    let mut startup: StartupInfoW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<StartupInfoW>() as u32;
    let mut process: ProcessInformation = unsafe { std::mem::zeroed() };
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            DETACHED_PROCESS | CREATE_NO_WINDOW,
            std::ptr::null_mut(),
            std::ptr::null(),
            &mut startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let pid = process.process_id;
    unsafe {
        CloseHandle(process.thread);
        CloseHandle(process.process);
    }
    Ok(pid)
}

/// A `CreateProcessW` command line quotes an argument only when it needs it,
/// doubling backslashes that precede the closing quote.
#[cfg(windows)]
fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => {
                backslashes += 1;
                quoted.push(c);
            }
            '"' => {
                quoted.extend(std::iter::repeat('\\').take(backslashes + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                quoted.push(c);
            }
        }
    }
    quoted.extend(std::iter::repeat('\\').take(backslashes));
    quoted.push('"');
    quoted
}

#[cfg(not(windows))]
pub fn spawn_detached_silent(exe: &std::path::Path, args: &[String]) -> Result<u32, String> {
    std::process::Command::new(exe)
        .args(args)
        .spawn()
        .map(|child| child.id())
        .map_err(|err| err.to_string())
}

#[cfg(not(windows))]
pub fn spawn_detached(command: &mut std::process::Command) -> Result<u32, String> {
    command
        .spawn()
        .map(|child| child.id())
        .map_err(|err| err.to_string())
}

/// `host` and `path` of an `https://` URL; only port 443 is fetched.
#[cfg(windows)]
fn split_https(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    match rest.find('/') {
        Some(index) => {
            let host = &rest[..index];
            if host.contains(':') {
                return None;
            }
            Some((host, &rest[index..]))
        }
        None => Some((rest, "/")),
    }
}

/// GET an `https://` URL. WinHTTP is the platform client; the binary takes no
/// dependencies, so there is no HTTP crate to call instead.
#[cfg(windows)]
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let (status, body) = send(url, "GET", &[], &[])?;
    if status != 200 {
        return Err(format!("{url}: HTTP {status}"));
    }
    Ok(body)
}

/// POST `body` to an `https://` URL with `headers` (`Name: value`), returning
/// the status code and the response body. WinHTTP is the platform client, as in
/// `http_get`; a non-2xx answer is returned, not treated as a transport error.
#[cfg(windows)]
pub fn http_post(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    send(url, "POST", headers, body)
}

#[cfg(windows)]
fn send(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let (host, path) =
        split_https(url).ok_or_else(|| format!("only https:// URLs are fetched: {url}"))?;
    let agent = wide("skoopub");
    let host_w = wide(host);
    let verb = wide(method);
    let path_w = wide(path);
    let headers_text = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let headers_w = wide(&headers_text);

    unsafe {
        let session = Owned(WinHttpOpen(
            agent.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
        ));
        if session.0.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);

        let connect = Owned(WinHttpConnect(session.0, host_w.as_ptr(), 443, 0));
        if connect.0.is_null() {
            return Err(format!("cannot connect to {host}"));
        }
        let request = Owned(WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(format!("cannot request {url}"));
        }
        let headers_ptr = if headers.is_empty() {
            std::ptr::null()
        } else {
            headers_w.as_ptr()
        };
        let headers_len = if headers.is_empty() {
            0
        } else {
            (headers_w.len() - 1) as u32
        };
        let sent = WinHttpSendRequest(
            request.0,
            headers_ptr,
            headers_len,
            body.as_ptr() as *mut c_void,
            body.len() as u32,
            body.len() as u32,
            0,
        ) != 0
            && WinHttpReceiveResponse(request.0, std::ptr::null_mut()) != 0;
        if !sent {
            return Err(format!("{url}: request failed"));
        }
        read_response(request.0, url)
    }
}

/// The status code and body of a request that has already been answered.
#[cfg(windows)]
fn read_response(request: Handle, url: &str) -> Result<(u16, Vec<u8>), String> {
    unsafe {
        let mut status = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        let queried = WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        ) != 0;
        if !queried {
            return Err(format!("{url}: no HTTP status"));
        }

        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read = 0u32;
            if WinHttpReadData(
                request,
                chunk.as_mut_ptr() as *mut c_void,
                chunk.len() as u32,
                &mut read,
            ) == 0
            {
                return Err(format!("{url}: read failed"));
            }
            if read == 0 {
                return Ok((status as u16, body));
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > HTTP_BODY_LIMIT {
                return Err(format!("{url}: body over {HTTP_BODY_LIMIT} bytes"));
            }
        }
    }
}

#[cfg(not(windows))]
pub fn http_get(_url: &str) -> Result<Vec<u8>, String> {
    Err("http_get is only available on Windows".to_string())
}

#[cfg(not(windows))]
pub fn http_post(
    _url: &str,
    _headers: &[(&str, &str)],
    _body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    Err("http_post is only available on Windows".to_string())
}

#[cfg(windows)]
pub fn query_service(name: &str) -> Option<Service> {
    let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if scm.is_null() {
        return None;
    }
    let name = wide(name);
    let service = unsafe {
        OpenServiceW(
            scm,
            name.as_ptr(),
            SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
        )
    };
    unsafe { CloseServiceHandle(scm) };
    if service.is_null() {
        return None;
    }

    let mut status: ServiceStatusProcess = unsafe { std::mem::zeroed() };
    let mut needed = 0u32;
    let ok = unsafe {
        QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            &mut status as *mut ServiceStatusProcess as *mut u8,
            std::mem::size_of::<ServiceStatusProcess>() as u32,
            &mut needed,
        )
    } != 0;

    // The binary path is a pointer into this buffer, so keep it alive.
    let mut config = [0u64; 512];
    let config_ok = unsafe {
        QueryServiceConfigW(
            service,
            config.as_mut_ptr() as *mut u8,
            (config.len() * 8) as u32,
            &mut needed,
        )
    } != 0;
    let binary = if config_ok {
        let config = unsafe { &*(config.as_ptr() as *const QueryServiceConfigW) };
        wide_at(config.binary_path)
    } else {
        String::new()
    };
    unsafe { CloseServiceHandle(service) };

    if !ok {
        return None;
    }
    Some(Service {
        running: status.current_state == SERVICE_RUNNING,
        pid: status.process_id,
        binary,
    })
}

#[cfg(not(windows))]
pub fn query_service(_name: &str) -> Option<Service> {
    None
}

#[cfg(windows)]
pub fn terminate(pid: u32) -> bool {
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let ok = unsafe { TerminateProcess(handle, 1) } != 0;
    unsafe { CloseHandle(handle) };
    ok
}

#[cfg(not(windows))]
pub fn terminate(_pid: u32) -> bool {
    false
}

/// Body of a Windows generic credential (`Credential Manager`), if it exists.
#[cfg(windows)]
pub fn credential_read(target: &str) -> Option<Vec<u8>> {
    let name = wide(target);
    let mut pointer: *mut Credential = std::ptr::null_mut();
    if unsafe { CredReadW(name.as_ptr(), 1, 0, &mut pointer) } == 0 || pointer.is_null() {
        return None;
    }
    let credential = unsafe { &*pointer };
    let body = if credential.blob.is_null() || credential.blob_size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(credential.blob, credential.blob_size as usize) }
            .to_vec()
    };
    unsafe { CredFree(pointer as *mut c_void) };
    Some(body)
}

#[cfg(not(windows))]
pub fn credential_read(_target: &str) -> Option<Vec<u8>> {
    None
}

/// Create or replace a Windows generic credential with `data` as its body.
#[cfg(windows)]
pub fn credential_write(target: &str, data: &[u8]) -> Result<(), String> {
    let name = wide(target);
    let mut body = data.to_vec();
    let credential = Credential {
        flags: 0,
        kind: 1,
        target_name: name.as_ptr(),
        comment: std::ptr::null(),
        last_written_low: 0,
        last_written_high: 0,
        blob_size: body.len() as u32,
        blob: body.as_mut_ptr(),
        persist: 3,
        attribute_count: 0,
        attributes: std::ptr::null_mut(),
        target_alias: std::ptr::null(),
        user_name: std::ptr::null(),
    };
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(format!(
            "CredWriteW({target}) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn credential_write(_target: &str, _data: &[u8]) -> Result<(), String> {
    Err("Windows Credential Manager requires Windows".to_string())
}
