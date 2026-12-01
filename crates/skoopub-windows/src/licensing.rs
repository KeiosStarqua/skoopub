//! Windows activation status for the read-only install check.
//!
//! `Get-WindowsActivationStatus` in `core/setup/windows.ps1` read the
//! `SoftwareLicensingProduct.LicenseStatus` value through CIM; the native form
//! asks the Software Licensing API (`slc.dll`) directly. The status codes are
//! the same 0..6 `SL_LICENSE_STATUS` values the script printed, so the reporting
//! in the flow is unchanged. Nothing here activates or bypasses licensing: it is
//! a read-only query.

/// The `SL_LICENSE_STATUS` code, or `None` when the API could not be queried.
#[cfg(windows)]
pub fn activation_status() -> Option<u32> {
    let mut handle: usize = 0;
    if unsafe { SLCreateHandle(&mut handle) } != 0 || handle == 0 {
        return None;
    }
    let mut count = 0u32;
    let mut statuses: *mut LicensingStatus = std::ptr::null_mut();
    // Every argument but the count is null, so the API enumerates the licenses
    // installed on this machine (all `SoftwareLicensingProduct` rows).
    let hr = unsafe {
        SLGetLicensingStatusInformation(
            handle,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            &mut count,
            &mut statuses,
        )
    };
    let result = if hr == 0 && !statuses.is_null() && count > 0 {
        let all = unsafe { std::slice::from_raw_parts(statuses, count as usize) };
        // The licensed product wins, exactly like the CIM query that filtered on
        // a non-empty PartialProductKey; otherwise report the first row.
        all.iter()
            .find(|status| status.status == 1)
            .or_else(|| all.first())
            .map(|status| status.status)
    } else {
        None
    };
    // The array belongs to the API (LocalAlloc); it stays allocated for the rest
    // of this short-lived process rather than being freed with the wrong allocator.
    unsafe { SLCloseHandle(handle) };
    result
}

#[cfg(not(windows))]
pub fn activation_status() -> Option<u32> {
    None
}

/// The message `flow.ps1` prints for each status code.
pub fn status_note(code: i64) -> &'static str {
    match code {
        1 => "Windows is activated",
        0 => "Windows is not activated - activate via Settings -> Activation with a valid product key.",
        2 => "Windows is in the out-of-box grace period.",
        3 => "Windows is in the out-of-tolerance grace period.",
        4 => "Windows is in the non-genuine grace period.",
        5 => "Windows is in the notification state (not activated).",
        6 => "Windows is in the extended grace period.",
        _ => "Windows reported an unknown activation status.",
    }
}

#[cfg(windows)]
#[allow(dead_code)] // every field is written by the OS, none is read here
#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// `SL_LICENSING_STATUS` from `slpublic.h`.
#[cfg(windows)]
#[allow(dead_code)]
#[repr(C)]
struct LicensingStatus {
    sku_id: Guid,
    status: u32,
    grace_time: u32,
    total_grace_days: u32,
    reason: i32,
    validity_expiration: u64,
}

#[cfg(windows)]
#[link(name = "slc")]
extern "system" {
    fn SLCreateHandle(handle: *mut usize) -> i32;
    fn SLCloseHandle(handle: usize) -> i32;
    fn SLGetLicensingStatusInformation(
        handle: usize,
        app_id: *const Guid,
        sku_id: *const Guid,
        right_name: *const u16,
        count: *mut u32,
        statuses: *mut *mut LicensingStatus,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_license_status_has_the_installers_wording() {
        assert_eq!(status_note(1), "Windows is activated");
        assert!(status_note(0).contains("not activated"));
        assert!(status_note(2).contains("out-of-box grace period"));
        assert!(status_note(3).contains("out-of-tolerance grace period"));
        assert!(status_note(4).contains("non-genuine grace period"));
        assert!(status_note(5).contains("notification state"));
        assert!(status_note(6).contains("extended grace period"));
        assert!(status_note(-1).contains("unknown"));
    }
}
