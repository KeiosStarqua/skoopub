//! The notification-area icon: `Shell_NotifyIconW`, the right-click menu built
//! with `CreatePopupMenu` / `TrackPopupMenu`, and the message-only window that
//! owns both. `TaskbarCreated` (Explorer restarting) re-adds the icon, so it
//! survives a shell restart without a second process.
//!
//! Nothing here knows what a backup is: the caller passes the menu labels and
//! runs the chosen one.

use std::path::Path;

/// The window class a later `skoopub tray remove` finds the running icon by.
const CLASS: &str = "SkoopubTrayWindow";
/// Callback message the shell sends for a mouse event on the icon.
const WM_TRAY: u32 = 0x8000 + 1; // WM_APP + 1
const TRAY_ID: u32 = 1;
/// Menu ids: the caller's labels are `FIRST_ITEM_ID + index`, `Exit` is a
/// sentinel of its own, so a label list can never collide with it.
const FIRST_ITEM_ID: usize = 100;
const EXIT_ID: usize = 1;

/// Release the console this process was started with. A shortcut launches
/// `skoopub tray start` in its own console: detaching closes that window, while
/// a run from an open terminal leaves the terminal attached to its shell.
pub fn detach_console() {
    #[cfg(windows)]
    imp::detach_console();
}

/// Yes/No question in a modal box; any failure counts as No.
pub fn confirm(title: &str, text: &str) -> bool {
    #[cfg(windows)]
    {
        imp::confirm(title, text)
    }
    #[cfg(not(windows))]
    {
        let _ = (title, text);
        false
    }
}

/// Ask a running icon to close through its window, so `remove` stops it without
/// guessing at a process name (`skoopub.exe` is also the installer).
pub fn close_running() -> bool {
    #[cfg(windows)]
    {
        imp::close_running()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether a named mutex (`Local\...`) is held by a live process.
pub fn instance_running(name: &str) -> bool {
    #[cfg(windows)]
    {
        imp::instance_running(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

/// Claim a named single-instance mutex; `None` means another process holds it.
/// An abandoned mutex (the previous icon was killed) leaves nothing behind, so
/// it does not block a restart.
pub fn single_instance(name: &str) -> Option<Instance> {
    #[cfg(windows)]
    {
        imp::single_instance(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Some(Instance)
    }
}

/// Keeps the mutex alive; dropping it lets the next launch in.
#[cfg(windows)]
pub struct Instance(imp::Handle);

#[cfg(windows)]
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { imp::CloseHandle(self.0) };
    }
}

#[cfg(not(windows))]
pub struct Instance;

/// Start `exe args` in its own console window, so the cleanup's progress and
/// its SSH-user prompt stay visible after the menu closes.
pub fn spawn_console(exe: &Path, args: &[String]) -> Result<u32, String> {
    let mut command = std::process::Command::new(exe);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(imp::CREATE_NEW_CONSOLE);
    }
    command
        .spawn()
        .map(|child| child.id())
        .map_err(|err| format!("could not start {}: {err}", exe.display()))
}

/// Add the icon and block on its message loop. `labels` are the menu entries
/// above the separator; `on_select` gets the index of the one clicked. Returns
/// when `Exit` is chosen, the window closes, or the shell refuses the icon.
pub fn run_icon(
    tooltip: &str,
    labels: &[&str],
    on_select: &mut dyn FnMut(usize),
) -> Result<(), String> {
    #[cfg(windows)]
    {
        imp::run_icon(tooltip, labels, on_select)
    }
    #[cfg(not(windows))]
    {
        let _ = (tooltip, labels, on_select);
        Err("the notification-area icon requires Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(windows))]
    fn run_icon_needs_windows() {
        let mut chosen = |_| {};
        assert!(run_icon("skoop", &["Backup"], &mut chosen).is_err());
    }
}

#[cfg(windows)]
#[allow(dead_code)] // the shell reads these fields; nothing here does
mod imp {
    use std::ffi::c_void;
    use std::ptr;

    pub(super) type Handle = *mut c_void;

    pub(super) const CREATE_NEW_CONSOLE: u32 = 0x0000_0002;

    const WM_NULL: u32 = 0x0000;
    const WM_CLOSE: u32 = 0x0010;
    const WM_DESTROY: u32 = 0x0002;
    const WM_RBUTTONUP: usize = 0x0205;
    const WM_CONTEXTMENU: usize = 0x007B;
    /// Message-only parent window: `HWND_MESSAGE`.
    const HWND_MESSAGE: isize = -3;
    const GWLP_USERDATA: i32 = -21;

    const NIM_ADD: u32 = 0;
    const NIM_DELETE: u32 = 2;
    const NIF_MESSAGE: u32 = 0x01;
    const NIF_ICON: u32 = 0x02;
    const NIF_TIP: u32 = 0x04;

    const MF_STRING: u32 = 0x0;
    const MF_SEPARATOR: u32 = 0x800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_RETURNCMD: u32 = 0x0100;
    const TPM_NONOTIFY: u32 = 0x0080;

    const MB_YESNO: u32 = 0x04;
    const MB_ICONWARNING: u32 = 0x30;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    const IDYES: i32 = 6;

    const IDI_APPLICATION: isize = 32512;
    const IDI_SHIELD: isize = 32518;

    const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Handle,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        point: Point,
        private: u32,
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        wnd_proc: Option<unsafe extern "system" fn(Handle, u32, usize, isize) -> isize>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu_name: *const u16,
        class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        size: u32,
        hwnd: Handle,
        id: u32,
        flags: u32,
        callback_message: u32,
        icon: Handle,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        timeout_or_version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid_item: [u8; 16],
        balloon_icon: Handle,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *mut NotifyIconDataW) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: *mut c_void,
        ) -> Handle;
        fn DefWindowProcW(hwnd: Handle, message: u32, w_param: usize, l_param: isize) -> isize;
        fn DestroyWindow(hwnd: Handle) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: Handle, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostQuitMessage(code: i32);
        fn PostMessageW(hwnd: Handle, message: u32, w_param: usize, l_param: isize) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn CreatePopupMenu() -> Handle;
        fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
        fn DestroyMenu(menu: Handle) -> i32;
        fn TrackPopupMenu(
            menu: Handle,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: Handle,
            rect: *const c_void,
        ) -> i32;
        fn SetForegroundWindow(hwnd: Handle) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn FindWindowW(class: *const u16, name: *const u16) -> Handle;
        fn MessageBoxW(hwnd: Handle, text: *const u16, title: *const u16, kind: u32) -> i32;
        fn LoadIconW(instance: Handle, name: *const u16) -> Handle;
        fn SetWindowLongPtrW(hwnd: Handle, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: Handle, index: i32) -> isize;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn CloseHandle(handle: Handle) -> i32;
        fn GetModuleHandleW(name: *const u16) -> Handle;
        fn GetLastError() -> u32;
        fn CreateMutexW(attributes: *mut c_void, owner: i32, name: *const u16) -> Handle;
        fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn FreeConsole() -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn detach_console() {
        unsafe { FreeConsole() };
    }

    pub(super) fn confirm(title: &str, text: &str) -> bool {
        let answer = unsafe {
            MessageBoxW(
                ptr::null_mut(),
                wide(text).as_ptr(),
                wide(title).as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND,
            )
        };
        answer == IDYES
    }

    pub(super) fn close_running() -> bool {
        let hwnd = unsafe { FindWindowW(wide(super::CLASS).as_ptr(), ptr::null()) };
        if hwnd.is_null() {
            return false;
        }
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 }
    }

    pub(super) fn instance_running(name: &str) -> bool {
        let handle = unsafe { OpenMutexW(SYNCHRONIZE, 0, wide(name).as_ptr()) };
        if handle.is_null() {
            return false;
        }
        unsafe { CloseHandle(handle) };
        true
    }

    pub(super) fn single_instance(name: &str) -> Option<super::Instance> {
        let handle = unsafe { CreateMutexW(ptr::null_mut(), 0, wide(name).as_ptr()) };
        if handle.is_null() {
            // Cannot tell; running the icon beats refusing to start it.
            return Some(super::Instance(handle));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(super::Instance(handle))
    }

    struct Context<'a> {
        hwnd: Handle,
        icon: Handle,
        tooltip: &'a str,
        taskbar_created: u32,
        labels: &'a [&'a str],
        on_select: &'a mut dyn FnMut(usize),
    }

    pub(super) fn run_icon(
        tooltip: &str,
        labels: &[&str],
        on_select: &mut dyn FnMut(usize),
    ) -> Result<(), String> {
        unsafe {
            let class = wide(super::CLASS);
            let instance = GetModuleHandleW(ptr::null());
            let wnd_class = WndClassW {
                style: 0,
                wnd_proc: Some(wnd_proc),
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: ptr::null_mut(),
                cursor: ptr::null_mut(),
                background: ptr::null_mut(),
                menu_name: ptr::null(),
                class_name: class.as_ptr(),
            };
            if RegisterClassW(&wnd_class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!(
                    "RegisterClassW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // A message-only window: no taskbar button and no visible frame.
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE as Handle,
                ptr::null_mut(),
                instance,
                ptr::null_mut(),
            );
            if hwnd.is_null() {
                return Err(format!(
                    "CreateWindowExW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            let mut context = Context {
                hwnd,
                icon: ptr::null_mut(),
                tooltip,
                taskbar_created,
                labels,
                on_select,
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut context as *mut Context as isize);

            let mut icon = LoadIconW(ptr::null_mut(), IDI_SHIELD as *const u16);
            if icon.is_null() {
                icon = LoadIconW(ptr::null_mut(), IDI_APPLICATION as *const u16);
            }
            context.icon = icon;

            let mut data = notify_data(hwnd, context.icon, tooltip);
            if Shell_NotifyIconW(NIM_ADD, &mut data) == 0 {
                DestroyWindow(hwnd);
                return Err("Shell_NotifyIconW(NIM_ADD) failed - no notification area".to_string());
            }

            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            Shell_NotifyIconW(NIM_DELETE, &mut data);
            Ok(())
        }
    }

    fn notify_data(hwnd: Handle, icon: Handle, tooltip: &str) -> NotifyIconDataW {
        let mut data: NotifyIconDataW = unsafe { std::mem::zeroed() };
        data.size = std::mem::size_of::<NotifyIconDataW>() as u32;
        data.hwnd = hwnd;
        data.id = super::TRAY_ID;
        data.flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.callback_message = super::WM_TRAY;
        data.icon = icon;
        // 128 units including the terminator, so 127 characters fit.
        for (slot, unit) in data.tip.iter_mut().zip(tooltip.encode_utf16().take(127)) {
            *slot = unit;
        }
        data
    }

    unsafe extern "system" fn wnd_proc(hwnd: Handle, message: u32, w_param: usize, l_param: isize) -> isize {
        if message == WM_CLOSE {
            DestroyWindow(hwnd);
            return 0;
        }
        if message == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Context;
        if !raw.is_null() {
            let context = &mut *raw;
            if message == super::WM_TRAY && w_param as u32 == super::TRAY_ID {
                let mouse = l_param as usize & 0xFFFF;
                if mouse == WM_RBUTTONUP || mouse == WM_CONTEXTMENU {
                    show_menu(context);
                }
                return 0;
            }
            if message == context.taskbar_created {
                let mut data = notify_data(hwnd, context.icon, context.tooltip);
                Shell_NotifyIconW(NIM_ADD, &mut data);
                return 0;
            }
        }
        DefWindowProcW(hwnd, message, w_param, l_param)
    }

    unsafe fn show_menu(context: &mut Context) {
        let hwnd = context.hwnd;
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for (index, label) in context.labels.iter().enumerate() {
            let text = wide(label);
            AppendMenuW(
                menu,
                MF_STRING,
                super::FIRST_ITEM_ID + index,
                text.as_ptr(),
            );
        }
        AppendMenuW(menu, MF_SEPARATOR, super::EXIT_ID, ptr::null());
        let exit = wide("Exit");
        AppendMenuW(menu, MF_STRING, super::EXIT_ID, exit.as_ptr());

        let mut point = Point { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // The menu dismisses only when its owner holds the foreground.
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            point.x,
            point.y,
            0,
            hwnd,
            ptr::null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);

        if choice <= 0 {
            return;
        }
        let choice = choice as usize;
        if choice == super::EXIT_ID {
            DestroyWindow(hwnd);
            return;
        }
        if let Some(index) = choice.checked_sub(super::FIRST_ITEM_ID) {
            if index < context.labels.len() {
                (context.on_select)(index);
            }
        }
    }
}
