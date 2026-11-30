//! Machine facts. Nothing here identifies a person: no user names, no files.

use crate::json::quote;
use crate::sys;

const CV_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
const DISKLESS_MARKER: &str = r"C:\Windows\System32\drivers\vDiskBus.sys";

pub struct Hardware {
    pub computer_name: String,
    pub mac: String,
    pub os_caption: String,
    pub os_version: String,
    pub os_build: String,
    pub cpu_count: usize,
    pub cpu_brand: String,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    /// (letter, total GB, free GB)
    pub disks: Vec<(String, f64, f64)>,
    pub uptime_seconds: u64,
    pub diskless: bool,
}

pub fn collect() -> Hardware {
    let mut caption = sys::reg_string(CV_KEY, "ProductName").unwrap_or_default();
    let mut build = sys::reg_string(CV_KEY, "CurrentBuildNumber").unwrap_or_default();
    if let Some(ubr) = sys::reg_dword(CV_KEY, "UBR") {
        build = format!("{build}.{ubr}");
    }
    // ProductName still says "Windows 10" on Windows 11.
    let build_number = build.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(0);
    if build_number >= 22000 {
        caption = caption.replace("Windows 10", "Windows 11");
    }
    let version = sys::reg_string(CV_KEY, "DisplayVersion")
        .or_else(|| sys::reg_string(CV_KEY, "CurrentVersion"))
        .unwrap_or_default();
    let (total_mb, available_mb) = sys::memory_mb();
    let disks = sys::fixed_disks()
        .into_iter()
        .map(|(letter, total, free)| {
            let gb = |b: u64| (b as f64 / 1024.0 / 1024.0 / 1024.0 * 10.0).round() / 10.0;
            (letter, gb(total), gb(free))
        })
        .collect();

    Hardware {
        computer_name: sys::computer_name(),
        mac: primary_mac(),
        os_caption: caption,
        os_version: version,
        os_build: build,
        cpu_count: std::thread::available_parallelism().map_or(0, |n| n.get()),
        cpu_brand: sys::reg_string(CPU_KEY, "ProcessorNameString")
            .unwrap_or_default()
            .trim()
            .to_string(),
        ram_total_mb: total_mb,
        ram_available_mb: available_mb,
        disks,
        uptime_seconds: sys::uptime_seconds(),
        diskless: std::path::Path::new(DISKLESS_MARKER).exists(),
    }
}

/// First real adapter from `getmac`; the Win32 call needs a large struct.
fn primary_mac() -> String {
    let Ok(out) = std::process::Command::new("getmac")
        .args(["/fo", "csv", "/nh"])
        .output()
    else {
        return String::new();
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let first = line.split("\",\"").next().unwrap_or("").trim_matches('"').trim();
        // getmac prints dashes: AA-BB-CC-DD-EE-FF.
        if first.len() == 17 && first.chars().filter(|c| *c == '-').count() == 5 {
            let mac = first.replace('-', ":").to_lowercase();
            if mac != "00:00:00:00:00:00" {
                return mac;
            }
        }
    }
    String::new()
}

impl Hardware {
    pub fn to_json(&self) -> String {
        let disks: Vec<String> = self
            .disks
            .iter()
            .map(|(letter, total, free)| {
                format!(
                    "{{\"letter\":{},\"total_gb\":{:.1},\"free_gb\":{:.1}}}",
                    quote(letter),
                    total,
                    free
                )
            })
            .collect();
        format!(
            concat!(
                "{{\"computer_name\":{},\"mac\":{},",
                "\"os\":{{\"caption\":{},\"version\":{},\"build\":{}}},",
                "\"cpu\":{{\"count\":{},\"brand\":{}}},",
                "\"memory_mb\":{{\"total\":{},\"available\":{}}},",
                "\"disks\":[{}],\"uptime_seconds\":{},\"diskless\":{}}}"
            ),
            quote(&self.computer_name),
            quote(&self.mac),
            quote(&self.os_caption),
            quote(&self.os_version),
            quote(&self.os_build),
            self.cpu_count,
            quote(&self.cpu_brand),
            self.ram_total_mb,
            self.ram_available_mb,
            disks.join(","),
            self.uptime_seconds,
            self.diskless
        )
    }

    pub fn summary(&self) -> String {
        format!(
            "hardware: {} | {} {} ({}) | {} cores {} | {} / {} MB RAM | {} fixed disk(s) | diskless={} | up {}s",
            self.computer_name,
            self.os_caption,
            self.os_version,
            self.os_build,
            self.cpu_count,
            self.cpu_brand,
            self.ram_available_mb,
            self.ram_total_mb,
            self.disks.len(),
            self.diskless,
            self.uptime_seconds
        )
    }
}
