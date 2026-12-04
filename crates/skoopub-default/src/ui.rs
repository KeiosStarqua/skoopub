//! The one writable path on UCPD builds: drive the Settings UI.
//!
//! Recipe proven on Windows 10 22H2 (19045):
//! a fresh SystemSettings process, `ms-settings:defaultapps`, raise the frame
//! (Windows only hands foreground after a synthetic ALT), focus the UWP core
//! window, click the "Web browser" row, then click the browser in the
//! "Choose an app" flyout. `InvokePattern` on the flyout item returns success
//! and changes nothing - the click is what works - so every step is followed by
//! a poll and the caller verifies the stored ProgIds afterwards.

use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use uiautomation::patterns::UIScrollItemPattern;
use uiautomation::types::{ControlType, Handle};
use uiautomation::{UIAutomation, UIElement, UITreeWalker};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FALSE, HWND, LPARAM, TRUE};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowThreadProcessId, SetForegroundWindow,
    ShowWindow, SW_RESTORE,
};

const POLL: Duration = Duration::from_millis(250);
/// A malformed or cyclic UI Automation tree must not spin this walk forever.
const MAX_SIBLINGS: usize = 4096;

pub fn set_default(app_names: &[&str], row_id: &str) -> Result<(), String> {
    restart_settings()?;
    let automation = UIAutomation::new().map_err(|err| format!("UI Automation: {err}"))?;
    let walker = automation
        .get_control_view_walker()
        .map_err(|err| format!("control view walker: {err}"))?;
    let frame = poll(Duration::from_secs(15), find_system_settings).ok_or(
        "the Settings window never appeared (ApplicationFrameWindow + SystemSettings.exe)",
    )?;
    raise(frame)?;
    focus_content(&automation)?;
    let row = poll(Duration::from_secs(15), || {
        by_automation_id(&automation, &walker, frame, row_id)
    })
    .ok_or_else(|| format!("no element with automation id {row_id} (unknown Settings layout?)"))?;
    println!("clicking {:?}", row.get_name().unwrap_or_default());
    row.click().map_err(|err| format!("row click: {err}"))?;
    let entry = poll(Duration::from_secs(10), || {
        picker_entry(&automation, &walker, app_names)
    })
    .ok_or_else(|| format!("the app picker never listed {app_names:?}"))?;
    println!(
        "clicking {:?} in the picker",
        entry.get_name().unwrap_or_default()
    );
    if let Ok(scroller) = entry.get_pattern::<UIScrollItemPattern>() {
        let _ = scroller.scroll_into_view();
    }
    entry
        .click()
        .map_err(|err| format!("picker click: {err}"))?;
    sleep(Duration::from_millis(500));
    Ok(())
}

/// A stale Settings window keeps a dead flyout around, so the run starts clean.
fn restart_settings() -> Result<(), String> {
    let _ = Command::new("taskkill")
        .args(["/IM", "SystemSettings.exe", "/F"])
        .output();
    sleep(Duration::from_millis(600));
    Command::new("explorer.exe")
        .arg("ms-settings:defaultapps")
        .spawn()
        .map_err(|err| format!("could not open ms-settings:defaultapps: {err}"))?;
    Ok(())
}

/// The flyout entry in the visible picker (a hidden instance may linger).
fn picker_entry(
    automation: &UIAutomation,
    walker: &UITreeWalker,
    names: &[&str],
) -> Option<UIElement> {
    let root = automation.get_root_element().ok()?;
    let popups = automation
        .create_matcher()
        .from(root)
        .timeout(1000)
        .control_type(ControlType::Window)
        .name("Choose an app")
        .find_all()
        .ok()?;
    let mut fallback = None;
    for popup in &popups {
        let Some(entry) = find_matching(walker, popup, names, 0) else {
            continue;
        };
        if !entry.is_offscreen().unwrap_or(true) {
            return Some(entry);
        }
        fallback.get_or_insert(entry);
    }
    fallback
}

/// Foreground activation is what makes the UWP flyout open, and Windows hands
/// it out only after a real input: a synthetic ALT press is the documented unlock.
fn raise(frame: HWND) -> Result<(), String> {
    unsafe {
        keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        let _ = ShowWindow(frame, SW_RESTORE);
        if !SetForegroundWindow(frame).as_bool() {
            return Err("Windows refused to give Settings the foreground".to_string());
        }
    }
    sleep(Duration::from_millis(500));
    Ok(())
}

/// The content is a separate SystemSettings process; the flyout only opens once
/// that core window holds focus.
fn focus_content(automation: &UIAutomation) -> Result<(), String> {
    let root = automation
        .get_root_element()
        .map_err(|err| err.to_string())?;
    let windows = automation
        .create_matcher()
        .from(root)
        .timeout(3000)
        .control_type(ControlType::Window)
        .find_all()
        .map_err(|err| err.to_string())?;
    for window in &windows {
        let class = window.get_classname().unwrap_or_default();
        let name = window.get_name().unwrap_or_default();
        if class == "Windows.UI.Core.CoreWindow" && name.eq_ignore_ascii_case("settings") {
            let _ = window.set_focus();
            sleep(Duration::from_millis(400));
            return Ok(());
        }
    }
    Err("no Settings core window to focus".to_string())
}

fn by_automation_id(
    automation: &UIAutomation,
    walker: &UITreeWalker,
    frame: HWND,
    automation_id: &str,
) -> Option<UIElement> {
    let window = automation.element_from_handle(Handle::from(frame)).ok()?;
    find_by_id(walker, &window, automation_id, 0)
}

fn find_by_id(
    walker: &UITreeWalker,
    element: &UIElement,
    automation_id: &str,
    depth: usize,
) -> Option<UIElement> {
    if element.get_automation_id().unwrap_or_default() == automation_id {
        return Some(element.clone());
    }
    if depth >= 40 {
        return None;
    }
    let child = walker.get_first_child(element).ok()?;
    if let Some(found) = find_by_id(walker, &child, automation_id, depth + 1) {
        return Some(found);
    }
    let mut next = child;
    let mut siblings = 0;
    while let Ok(sibling) = walker.get_next_sibling(&next) {
        if siblings >= MAX_SIBLINGS {
            break;
        }
        siblings += 1;
        if let Some(found) = find_by_id(walker, &sibling, automation_id, depth + 1) {
            return Some(found);
        }
        next = sibling;
    }
    None
}

/// The picker shows the app's short name ("Firefox"), the registry can call it
/// "Mozilla Firefox", so match in either direction.
fn find_matching(
    walker: &UITreeWalker,
    element: &UIElement,
    names: &[&str],
    depth: usize,
) -> Option<UIElement> {
    let name = element.get_name().unwrap_or_default().to_lowercase();
    if !name.is_empty()
        && names.iter().any(|wanted| {
            let wanted = wanted.to_lowercase();
            !wanted.is_empty()
                && (name == wanted || name.contains(&wanted) || wanted.contains(&name))
        })
    {
        return Some(element.clone());
    }
    if depth >= 40 {
        return None;
    }
    let child = walker.get_first_child(element).ok()?;
    if let Some(found) = find_matching(walker, &child, names, depth + 1) {
        return Some(found);
    }
    let mut next = child;
    let mut siblings = 0;
    while let Ok(sibling) = walker.get_next_sibling(&next) {
        if siblings >= MAX_SIBLINGS {
            break;
        }
        siblings += 1;
        if let Some(found) = find_matching(walker, &sibling, names, depth + 1) {
            return Some(found);
        }
        next = sibling;
    }
    None
}
fn poll<T>(budget: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + budget;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(POLL);
    }
}

#[derive(Default)]
struct FrameSearch {
    has_child: bool,
    found: HWND,
}

unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut FrameSearch) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if process_is_system_settings(pid) {
        state.has_child = true;
        return FALSE;
    }
    TRUE
}

unsafe extern "system" fn window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut FrameSearch) };
    let mut class = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut class) };
    if len <= 0 || String::from_utf16_lossy(&class[..len as usize]) != "ApplicationFrameWindow" {
        return TRUE;
    }
    let mut child = FrameSearch::default();
    let _ = unsafe {
        EnumChildWindows(
            Some(hwnd),
            Some(child_proc),
            LPARAM(&mut child as *mut FrameSearch as isize),
        )
    };
    if child.has_child {
        state.found = hwnd;
        return FALSE;
    }
    TRUE
}

/// Settings is hosted inside ApplicationFrameHost, so the frame is only the
/// right one when a SystemSettings.exe window is its child.
fn find_system_settings() -> Option<HWND> {
    let mut state = FrameSearch::default();
    unsafe {
        EnumWindows(
            Some(window_proc),
            LPARAM(&mut state as *mut FrameSearch as isize),
        )
    }
    .ok();
    (!state.found.0.is_null()).then_some(state.found)
}

fn process_is_system_settings(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buffer = [0u16; 260];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok {
            return false;
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        path.rsplit('\\')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("SystemSettings.exe"))
    }
}
