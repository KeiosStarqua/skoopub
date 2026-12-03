//! `skoopub mouse-setup driver`: read-only PnP / INF / filter / Authenticode /
//! Kernel-PnP inspection. The read-only PnP/driver report,
//! stays as the no-exe fallback. Nothing here changes a driver, service,
//! registry value or cafe-management setting.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use skoopub_windows::wmi;

const DEFAULT_VID_PID: &str = "VID_046D&PID_C08F";
const DEFAULT_DAYS: i64 = 7;
const EVENT_LIMIT: u32 = 1000;
const RECENT_LIMIT: usize = 25;

const ACTIONS: [&str; 6] = [
    "inspect",
    "stack",
    "filters",
    "integrity",
    "events",
    "report",
];

/// Setup classes whose filter lists matter for a wheel problem, with the one
/// filter each class legitimately carries.
const CLASSES: [(&str, &str, &[&str]); 3] = [
    (
        "Mouse",
        "{4D36E96F-E325-11CE-BFC1-08002BE10318}",
        &["mouclass"],
    ),
    ("HIDClass", "{745A17A0-74D3-11D0-B6FE-00A0C90F57DA}", &[]),
    (
        "USB",
        "{36FC9E60-C465-11CF-8056-444553540000}",
        &["usbccgp"],
    ),
];

const NOTES: [&str; 3] = [
    "Read-only: this command does not change drivers, services, registry values or cafe software.",
    "A third-party UpperFilters/LowerFilters entry sits in the HID/Mouse/USB stack even when its app is closed.",
    "Use --deep to also run sfc /verifyonly (slow, needs an elevated shell).",
];

pub(crate) const DRIVER_HELP: &str = "\
skoopub mouse-setup driver - read-only PnP, INF, filter and event inspection

Usage:
  skoopub mouse-setup driver [inspect|stack|filters|integrity|events|report] [options]

  (no action)     same as `report`
  inspect         the selected mouse devices: class, status, service, INF, driver
  stack           the parent chain (HID -> USB) of each selected device
  filters         Mouse/HIDClass/USB UpperFilters/LowerFilters, third party flagged
  integrity       driver image Authenticode status and file version
  events          recent Kernel-PnP/USB/HID errors and warnings
  report          every section, written as JSON

  --vid-pid <id>  instance-id filter (default VID_046D&PID_C08F)
  --days <n>      event window in days, minimum 1 (default 7)
  --deep          integrity: also run `sfc /verifyonly` (slow, needs elevation)
  --json          print JSON instead of a table
  --out <file>    report destination
                  (default %LOCALAPPDATA%\\skoop\\mouse\\driver-report.json)

Read-only: no driver, service or registry value is written.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Options {
    pub action: String,
    pub vid_pid: String,
    pub days: i64,
    pub deep: bool,
    pub json: bool,
    pub out: Option<String>,
}

pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{DRIVER_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse_args(args)?;
    if options.action == "report" {
        return report(&options);
    }
    let section = match options.action.as_str() {
        "inspect" | "stack" | "integrity" => {
            let devices = match devices(&options.vid_pid) {
                Ok(devices) => devices,
                Err(err) => return super::fail(&err),
            };
            match options.action.as_str() {
                "inspect" => Section::Inspect(inspect_rows(&devices)),
                "stack" => Section::Stack(stack_rows(&devices)),
                _ => match integrity_rows(&devices, options.deep) {
                    Ok(rows) => Section::Integrity(rows),
                    Err(err) => return super::fail(&err),
                },
            }
        }
        "filters" => match filter_rows() {
            Ok(rows) => Section::Filters(rows),
            Err(err) => return super::fail(&err),
        },
        "events" => match event_rows(options.days) {
            Ok(events) => Section::Events(events),
            Err(err) => return super::fail(&err),
        },
        other => unreachable!("`{other}` is not a driver action"),
    };
    if options.json {
        println!("{}", section.json());
    } else {
        print!("{}", section.text());
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        action: "report".to_string(),
        vid_pid: DEFAULT_VID_PID.to_string(),
        days: DEFAULT_DAYS,
        deep: false,
        json: false,
        out: None,
    };
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--vid-pid" => {
                index += 1;
                options.vid_pid = args
                    .get(index)
                    .ok_or("`--vid-pid` needs a value (try `skoopub mouse-setup driver --help`)")?
                    .clone();
            }
            "--days" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or("`--days` needs a value (try `skoopub mouse-setup driver --help`)")?;
                options.days = value
                    .parse()
                    .map_err(|_| format!("`--days` needs a number, got `{value}`"))?;
            }
            "--out" => {
                index += 1;
                options.out = Some(
                    args.get(index)
                        .ok_or("`--out` needs a value (try `skoopub mouse-setup driver --help`)")?
                        .clone(),
                );
            }
            "--deep" => options.deep = true,
            "--json" => options.json = true,
            other if !other.starts_with('-') && ACTIONS.contains(&other) => {
                options.action = other.to_string();
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub mouse-setup driver` (try `skoopub mouse-setup driver --help`)"
                ));
            }
        }
        index += 1;
    }
    options.days = options.days.max(1);
    Ok(options)
}

fn devices(vid_pid: &str) -> Result<Vec<wmi::Device>, String> {
    let all = wmi::present_devices()?;
    Ok(select(&all, vid_pid))
}

/// The script's `Get-MouseDevices`: the id match first, then any mouse, then
/// every device of the Mouse class.
pub(crate) fn select(all: &[wmi::Device], vid_pid: &str) -> Vec<wmi::Device> {
    let needle = vid_pid.to_lowercase();
    let mut selected: Vec<wmi::Device> = all
        .iter()
        .filter(|device| {
            device.instance_id.to_lowercase().contains(&needle)
                || (device.class.eq_ignore_ascii_case("Mouse")
                    && device.name.to_lowercase().contains("mouse"))
        })
        .cloned()
        .collect();
    if selected.is_empty() {
        selected = all
            .iter()
            .filter(|device| device.class.eq_ignore_ascii_case("Mouse"))
            .cloned()
            .collect();
    }
    selected
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InspectRow {
    pub device: wmi::Device,
}

fn inspect_rows(devices: &[wmi::Device]) -> Vec<InspectRow> {
    devices
        .iter()
        .map(|device| InspectRow {
            device: device.clone(),
        })
        .collect()
}

impl InspectRow {
    fn json(&self) -> String {
        let device = &self.device;
        object(&[
            ("Name", quote(&device.name)),
            ("Class", quote(&device.class)),
            ("Status", quote(&device.status)),
            ("Problem", device.problem.to_string()),
            ("InstanceId", quote(&device.instance_id)),
            ("Parent", opt(device.parent.as_deref())),
            ("Service", opt(device.service.as_deref())),
            ("InfPath", opt(device.inf_path.as_deref())),
            ("DriverVersion", opt(device.driver_version.as_deref())),
            ("DriverProvider", opt(device.driver_provider.as_deref())),
            ("DriverDate", opt(device.driver_date.as_deref())),
            ("BusReported", opt(device.bus_reported.as_deref())),
        ])
    }

    fn cells(&self) -> Vec<String> {
        let device = &self.device;
        vec![
            device.name.clone(),
            device.class.clone(),
            device.status.clone(),
            device.service.clone().unwrap_or_default(),
            device.inf_path.clone().unwrap_or_default(),
            device.driver_version.clone().unwrap_or_default(),
            device.driver_provider.clone().unwrap_or_default(),
        ]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StackRow {
    pub depth: usize,
    pub name: String,
    pub class: String,
    pub status: String,
    pub service: String,
    pub instance_id: String,
}

impl StackRow {
    fn json(&self) -> String {
        object(&[
            ("Depth", self.depth.to_string()),
            ("Name", quote(&self.name)),
            ("Class", quote(&self.class)),
            ("Status", quote(&self.status)),
            ("Service", opt(Some(self.service.as_str()))),
            ("InstanceId", quote(&self.instance_id)),
        ])
    }

    fn cells(&self) -> Vec<String> {
        vec![
            self.depth.to_string(),
            self.name.clone(),
            self.class.clone(),
            self.status.clone(),
            self.service.clone(),
        ]
    }
}

fn stack_rows(devices: &[wmi::Device]) -> Vec<StackRow> {
    let mut rows = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for device in devices {
        let mut current = Some(device.instance_id.clone());
        let mut depth = 0;
        while let Some(id) = current {
            if depth >= 12 || !seen.insert(id.clone()) {
                break;
            }
            let node = wmi::device(&id);
            rows.push(StackRow {
                depth,
                name: node
                    .as_ref()
                    .map(|node| node.name.clone())
                    .unwrap_or_default(),
                class: node
                    .as_ref()
                    .map(|node| node.class.clone())
                    .unwrap_or_default(),
                status: node
                    .as_ref()
                    .map(|node| node.status.clone())
                    .unwrap_or_default(),
                service: node
                    .as_ref()
                    .and_then(|node| node.service.clone())
                    .unwrap_or_default(),
                instance_id: id,
            });
            current = node.and_then(|node| node.parent);
            depth += 1;
        }
    }
    rows
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilterRow {
    pub class: &'static str,
    pub kind: &'static str,
    pub filter: String,
    pub third_party: bool,
}

impl FilterRow {
    fn json(&self) -> String {
        object(&[
            ("Class", quote(self.class)),
            ("Kind", quote(self.kind)),
            ("Filter", quote(&self.filter)),
            ("ThirdParty", self.third_party.to_string()),
        ])
    }

    fn cells(&self) -> Vec<String> {
        vec![
            self.class.to_string(),
            self.kind.to_string(),
            self.filter.clone(),
            self.third_party.to_string(),
        ]
    }
}

pub(crate) fn filter_rows() -> Result<Vec<FilterRow>, String> {
    let mut rows = Vec::new();
    let mut read = 0;
    for (class, guid, allowed) in CLASSES {
        let Some(values) = wmi::class_filters(guid) else {
            continue;
        };
        read += 1;
        for (kind, filters) in [("Upper", &values.upper), ("Lower", &values.lower)] {
            if filters.is_empty() {
                rows.push(FilterRow {
                    class,
                    kind,
                    filter: "(none)".to_string(),
                    third_party: false,
                });
                continue;
            }
            for filter in filters {
                rows.push(FilterRow {
                    class,
                    kind,
                    filter: filter.clone(),
                    third_party: third_party(allowed, filter),
                });
            }
        }
    }
    if read == 0 {
        // An empty table here reads as "no third-party filter", which is the
        // one answer this command must never invent when the registry failed.
        return Err(
            "could not read the Mouse, HIDClass and USB class filters from the registry".to_string(),
        );
    }
    Ok(rows)
}

/// A filter the class does not ship itself sits in the stack for any app that
/// installs it, installed or not.
pub(crate) fn third_party(allowed: &[&str], filter: &str) -> bool {
    !allowed
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(filter))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IntegrityRow {
    pub service: String,
    pub image_path: String,
    pub signature: String,
    pub signer: String,
    pub version: String,
}

impl IntegrityRow {
    fn json(&self) -> String {
        object(&[
            ("Service", quote(&self.service)),
            ("ImagePath", quote(&self.image_path)),
            ("Signature", quote(&self.signature)),
            ("Signer", quote(&self.signer)),
            ("Version", quote(&self.version)),
        ])
    }

    fn cells(&self) -> Vec<String> {
        vec![
            self.service.clone(),
            self.signature.clone(),
            self.version.clone(),
            self.image_path.clone(),
        ]
    }
}

fn integrity_rows(devices: &[wmi::Device], deep: bool) -> Result<Vec<IntegrityRow>, String> {
    let system_root = env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let services = wmi::driver_services();
    if services.is_empty() {
        // Every Windows machine has driver services; an empty list is the
        // registry read failing, and an empty table would read as "nothing to
        // check".
        return Err("could not read the driver services from the registry".to_string());
    }
    let mut images: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for service in &services {
        let Some(raw) = service.image_path.as_deref() else {
            continue;
        };
        if service_matches(&service.name, Some(raw)) {
            push_image(&mut images, &mut seen, &service.name, raw, &system_root);
        }
    }
    for device in devices {
        let Some(name) = device.service.as_deref() else {
            continue;
        };
        let found = services
            .iter()
            .find(|service| service.name.eq_ignore_ascii_case(name));
        if let Some(raw) = found.and_then(|service| service.image_path.as_deref()) {
            push_image(&mut images, &mut seen, name, raw, &system_root);
        }
    }

    let mut rows: Vec<IntegrityRow> = images
        .into_iter()
        .map(|(service, image_path)| {
            let (signature, version) = if wmi::image_exists(&image_path) {
                (
                    wmi::image_signature(&image_path),
                    wmi::image_version(&image_path).unwrap_or_default(),
                )
            } else {
                ("missing".to_string(), String::new())
            };
            IntegrityRow {
                service,
                image_path,
                signature,
                signer: String::new(),
                version,
            }
        })
        .collect();
    if deep {
        rows.push(sfc_row());
    }
    Ok(rows)
}

fn push_image(
    images: &mut Vec<(String, String)>,
    seen: &mut HashSet<String>,
    service: &str,
    raw: &str,
    system_root: &str,
) {
    let path = expand_driver_path(raw, system_root);
    if !path.is_empty() && seen.insert(path.to_lowercase()) {
        images.push((service.to_string(), path));
    }
}

/// `Win32_SystemDriver` reduced to the drivers a wheel fault can involve: a
/// HID/pointer/USB/Logitech/Razer name, or an image path that names one.
pub(crate) fn service_matches(name: &str, image_path: Option<&str>) -> bool {
    const PREFIXES: [&str; 6] = ["hid", "mou", "usb", "logi", "rz", "kbd"];
    const WORDS: [&str; 4] = ["hid", "mou", "logi", "razer"];
    let name = name.to_lowercase();
    if PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
        return true;
    }
    let Some(path) = image_path else {
        return false;
    };
    let path = path.to_lowercase();
    WORDS.iter().any(|word| path.contains(word))
}

/// `\SystemRoot\System32\drivers\x.sys`, `system32\drivers\x.sys` and
/// `\??\C:\...` are the shapes `ImagePath` is stored in.
pub(crate) fn expand_driver_path(raw: &str, system_root: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed);
    let mut path = unquoted.trim();
    if let Some(rest) = strip_prefix_ci(path, "\\??\\") {
        path = rest;
    }
    if let Some(rest) = strip_prefix_ci(path, "\\SystemRoot\\") {
        return format!("{system_root}\\{rest}");
    }
    if let Some(rest) = strip_prefix_ci(path, "%SystemRoot%\\") {
        return format!("{system_root}\\{rest}");
    }
    for prefix in ["System32\\", "\\System32\\"] {
        if let Some(rest) = strip_prefix_ci(path, prefix) {
            return format!("{system_root}\\System32\\{rest}");
        }
    }
    path.to_string()
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn sfc_row() -> IntegrityRow {
    let log = env::temp_dir().join("skoop-sfc-verify.log");
    let signature = match fs::File::create(&log) {
        Ok(stdout) => match Command::new("cmd")
            .args(["/c", "sfc /verifyonly"])
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                let status = skoopub_core::progress::wait(&mut child, "sfc /verifyonly");
                let text = fs::read(&log).unwrap_or_default();
                let text = String::from_utf8_lossy(&text);
                let tail = last_lines(&text, 5);
                match status {
                    Ok(_) if !tail.is_empty() => tail,
                    Ok(status) => format!("exit {status}"),
                    Err(err) => format!("error: {err}"),
                }
            }
            Err(err) => format!("error: {err}"),
        },
        Err(err) => format!("error: {err}"),
    };
    IntegrityRow {
        service: "sfc /verifyonly".to_string(),
        image_path: "(system scan)".to_string(),
        signature,
        signer: String::new(),
        version: String::new(),
    }
}

fn last_lines(text: &str, count: usize) -> String {
    let mut lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > count {
        lines = lines.split_off(lines.len() - count);
    }
    lines.join(" | ")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Events {
    pub summary: Vec<SummaryRow>,
    pub recent: Vec<EventRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryRow {
    pub count: usize,
    pub provider: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EventRow {
    pub time: String,
    pub id: String,
    pub provider: String,
    pub level: String,
    pub message: String,
}

impl Events {
    pub(crate) fn build(events: Vec<EventRow>) -> Events {
        let mut matching: Vec<EventRow> = events
            .into_iter()
            .filter(|event| event_matches(&event.provider, &event.message))
            .collect();
        matching.sort_by(|left, right| right.time.cmp(&left.time));

        let mut counts: Vec<SummaryRow> = Vec::new();
        for event in &matching {
            let key = format!("{}, {}", event.provider, event.id);
            match counts.iter_mut().find(|row| row.provider == key) {
                Some(row) => row.count += 1,
                None => counts.push(SummaryRow {
                    count: 1,
                    provider: key,
                }),
            }
        }
        counts.sort_by(|left, right| right.count.cmp(&left.count));

        Events {
            summary: counts,
            recent: matching.into_iter().take(RECENT_LIMIT).collect(),
        }
    }

    fn json(&self) -> String {
        object(&[
            (
                "Summary",
                array(
                    &self
                        .summary
                        .iter()
                        .map(|row| row.json())
                        .collect::<Vec<_>>(),
                ),
            ),
            (
                "Recent",
                array(&self.recent.iter().map(|row| row.json()).collect::<Vec<_>>()),
            ),
        ])
    }

    fn text(&self) -> String {
        let summary = table(
            &["Count", "Provider"],
            &self
                .summary
                .iter()
                .map(|row| vec![row.count.to_string(), row.provider.clone()])
                .collect::<Vec<_>>(),
        );
        let recent = table(
            &["Time", "Id", "Provider", "Level", "Message"],
            &self.recent.iter().map(EventRow::cells).collect::<Vec<_>>(),
        );
        format!("Summary:\n{summary}Recent:\n{recent}")
    }
}

impl SummaryRow {
    fn json(&self) -> String {
        object(&[
            ("Count", self.count.to_string()),
            ("Provider", quote(&self.provider)),
        ])
    }
}

impl EventRow {
    fn json(&self) -> String {
        object(&[
            ("Time", quote(&self.time)),
            ("Id", quote(&self.id)),
            ("Provider", quote(&self.provider)),
            ("Level", quote(&self.level)),
            ("Message", quote(&self.message)),
        ])
    }

    fn cells(&self) -> Vec<String> {
        vec![
            self.time.clone(),
            self.id.clone(),
            self.provider.clone(),
            self.level.clone(),
            self.message.clone(),
        ]
    }
}

/// The script's `ProviderName -match 'HID|USB|Kernel-PnP|mou|disk|volmgr|WHEA'`
/// or message match.
pub(crate) fn event_matches(provider: &str, message: &str) -> bool {
    const PROVIDERS: [&str; 7] = ["hid", "usb", "kernel-pnp", "mou", "disk", "volmgr", "whea"];
    const WORDS: [&str; 6] = ["hid", "usb", "mouse", "hidusb", "mouhid", "mouclass"];
    let provider = provider.to_lowercase();
    let message = message.to_lowercase();
    PROVIDERS.iter().any(|needle| provider.contains(needle))
        || WORDS.iter().any(|word| message.contains(word))
}

fn event_rows(days: i64) -> Result<Events, String> {
    let cutoff = iso_from_unix(now_unix() - days * 86_400);
    let xpath = format!("*[System[(Level<=3) and TimeCreated[@SystemTime>='{cutoff}']]]");
    let output = Command::new(wevtutil())
        .args([
            "qe",
            "System",
            &format!("/q:{xpath}"),
            "/rd:true",
            &format!("/c:{EVENT_LIMIT}"),
            "/f:xml",
            "/e:Events",
        ])
        .output()
        .map_err(|err| format!("could not start wevtutil: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "wevtutil qe System failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let xml = String::from_utf8_lossy(&output.stdout);
    Ok(Events::build(parse_events(&xml)))
}

fn wevtutil() -> String {
    let system_root = env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let candidate = std::path::Path::new(&system_root)
        .join("System32")
        .join("wevtutil.exe");
    if candidate.is_file() {
        candidate.to_string_lossy().into_owned()
    } else {
        "wevtutil".to_string()
    }
}

/// The `<Event>` records of wevtutil's `/f:xml` output, oldest handling left
/// to the caller. Only the fields the tables show are read.
pub(crate) fn parse_events(xml: &str) -> Vec<EventRow> {
    let mut rows = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Event") {
        let after = &rest[start + "<Event".len()..];
        if !(after.starts_with(' ') || after.starts_with('>')) {
            rest = after;
            continue;
        }
        let Some(end) = rest[start..].find("</Event>") else {
            break;
        };
        let record = &rest[start..start + end];
        rest = &rest[start + end + "</Event>".len()..];
        let system = inner(record, "System").unwrap_or(record);
        let Some(provider) = system
            .find("<Provider")
            .and_then(|at| attr(&system[at..], "Name"))
        else {
            continue;
        };
        let Some(time) = system
            .find("<TimeCreated")
            .and_then(|at| attr(&system[at..], "SystemTime"))
        else {
            continue;
        };
        let level = tag_text(system, "Level").and_then(|text| text.trim().parse::<u32>().ok());
        let message = tag_text(record, "Message")
            .map(xml_unescape)
            .map(|text| first_line(&text))
            .unwrap_or_default();
        rows.push(EventRow {
            time: time.to_string(),
            id: tag_text(system, "EventID")
                .map(|text| text.trim().to_string())
                .unwrap_or_default(),
            provider: provider.to_string(),
            level: level_name(level),
            message,
        });
    }
    rows
}

fn inner<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    let close = text[open..].find(&format!("</{tag}>"))? + open;
    Some(&text[open..close])
}

fn tag_text<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = text.find(&format!("<{tag}"))?;
    let start = text[open..].find('>')? + open + 1;
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(&text[start..end])
}

fn attr<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['"', '\''] {
        let needle = format!("{name}={quote}");
        let mut from = 0;
        while let Some(found) = text[from..].find(&needle) {
            let at = from + found;
            // `EventSourceName="x"` must not answer a `Name` lookup.
            let boundary = text[..at]
                .chars()
                .next_back()
                .map(|ch| ch.is_whitespace() || ch == '<')
                .unwrap_or(true);
            if boundary {
                let start = at + needle.len();
                let end = text[start..].find(quote)? + start;
                return Some(&text[start..end]);
            }
            from = at + needle.len();
        }
    }
    None
}

fn level_name(level: Option<u32>) -> String {
    match level {
        Some(1) => "Critical".to_string(),
        Some(2) => "Error".to_string(),
        Some(3) => "Warning".to_string(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

pub(crate) fn xml_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(semi) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let code = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(decimal) = entity.strip_prefix('#') {
                    decimal.parse::<u32>().ok()
                } else {
                    None
                };
                match code.and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        out.push('&');
                        out.push_str(entity);
                        out.push(';');
                    }
                }
            }
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

enum Section {
    Inspect(Vec<InspectRow>),
    Stack(Vec<StackRow>),
    Filters(Vec<FilterRow>),
    Integrity(Vec<IntegrityRow>),
    Events(Events),
}

impl Section {
    fn json(&self) -> String {
        match self {
            Section::Inspect(rows) => section_json(
                "inspect",
                array(&rows.iter().map(InspectRow::json).collect::<Vec<_>>()),
            ),
            Section::Stack(rows) => section_json(
                "stack",
                array(&rows.iter().map(StackRow::json).collect::<Vec<_>>()),
            ),
            Section::Filters(rows) => section_json(
                "filters",
                array(&rows.iter().map(FilterRow::json).collect::<Vec<_>>()),
            ),
            Section::Integrity(rows) => section_json(
                "integrity",
                array(&rows.iter().map(IntegrityRow::json).collect::<Vec<_>>()),
            ),
            Section::Events(events) => section_json("events", events.json()),
        }
    }

    fn text(&self) -> String {
        match self {
            Section::Inspect(rows) => table(
                &[
                    "Name",
                    "Class",
                    "Status",
                    "Service",
                    "InfPath",
                    "DriverVersion",
                    "DriverProvider",
                ],
                &rows.iter().map(InspectRow::cells).collect::<Vec<_>>(),
            ),
            Section::Stack(rows) => table(
                &["Depth", "Name", "Class", "Status", "Service"],
                &rows.iter().map(StackRow::cells).collect::<Vec<_>>(),
            ),
            Section::Filters(rows) => {
                let mut text = table(
                    &["Class", "Kind", "Filter", "ThirdParty"],
                    &rows.iter().map(FilterRow::cells).collect::<Vec<_>>(),
                );
                let bad: Vec<&str> = rows
                    .iter()
                    .filter(|row| row.third_party)
                    .map(|row| row.filter.as_str())
                    .collect();
                if !bad.is_empty() {
                    text.push_str(&format!(
                        "    third-party filter(s) detected: {}\n",
                        bad.join(", ")
                    ));
                }
                text
            }
            Section::Integrity(rows) => table(
                &["Service", "Signature", "Version", "ImagePath"],
                &rows.iter().map(IntegrityRow::cells).collect::<Vec<_>>(),
            ),
            Section::Events(events) => events.text(),
        }
    }
}

fn report(options: &Options) -> Result<ExitCode, String> {
    let devices = match devices(&options.vid_pid) {
        Ok(devices) => devices,
        Err(err) => return super::fail(&err),
    };
    let inspect = inspect_rows(&devices);
    let stack = stack_rows(&devices);
    let filters = match filter_rows() {
        Ok(filters) => filters,
        Err(err) => return super::fail(&err),
    };
    let integrity = match integrity_rows(&devices, options.deep) {
        Ok(integrity) => integrity,
        Err(err) => return super::fail(&err),
    };
    let events = match event_rows(options.days) {
        Ok(events) => events,
        Err(err) => return super::fail(&err),
    };

    let json = object(&[
        ("generated_at", quote(&iso_from_unix(now_unix()))),
        ("computer", quote(&computer_name())),
        ("mouse_vid_pid", quote(&options.vid_pid)),
        (
            "inspect",
            array(&inspect.iter().map(InspectRow::json).collect::<Vec<_>>()),
        ),
        (
            "stack",
            array(&stack.iter().map(StackRow::json).collect::<Vec<_>>()),
        ),
        (
            "filters",
            array(&filters.iter().map(FilterRow::json).collect::<Vec<_>>()),
        ),
        (
            "integrity",
            array(&integrity.iter().map(IntegrityRow::json).collect::<Vec<_>>()),
        ),
        ("events", events.json()),
        (
            "notes",
            array(&NOTES.iter().map(|note| quote(note)).collect::<Vec<_>>()),
        ),
    ]);

    let path = options
        .out
        .clone()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            crate::logic::install_dir(
                env::var("LOCALAPPDATA").ok().as_deref(),
                env::var("USERPROFILE").ok().as_deref(),
            )
            .join("driver-report.json")
        });
    if let Some(parent) = path.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return super::fail(&format!("{}: {err}", parent.display()));
        }
    }
    if let Err(err) = fs::write(&path, format!("{json}\n")) {
        return super::fail(&format!("{}: {err}", path.display()));
    }
    println!("driver report written to {}", path.display());
    println!("{json}");
    Ok(ExitCode::SUCCESS)
}

fn computer_name() -> String {
    env::var("COMPUTERNAME").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn device(instance_id: &str, class: &str, name: &str) -> wmi::Device {
        wmi::Device {
            instance_id: instance_id.to_string(),
            class: class.to_string(),
            name: name.to_string(),
            status: "OK".to_string(),
            ..wmi::Device::default()
        }
    }

    #[test]
    fn parsing_takes_the_action_and_the_script_defaults() {
        let defaults = parse_args(&[]).unwrap();
        assert_eq!(defaults.action, "report");
        assert_eq!(defaults.vid_pid, "VID_046D&PID_C08F");
        assert_eq!(defaults.days, 7);
        assert!(!defaults.deep && !defaults.json);

        let options = parse_args(&[
            "filters".to_string(),
            "--vid-pid".to_string(),
            "VID_1234".to_string(),
            "--days".to_string(),
            "0".to_string(),
            "--deep".to_string(),
            "--json".to_string(),
            "--out".to_string(),
            "r.json".to_string(),
        ])
        .unwrap();
        assert_eq!(options.action, "filters");
        assert_eq!(options.vid_pid, "VID_1234");
        assert_eq!(options.days, 1, "the script clamps the window to one day");
        assert!(options.deep && options.json);
        assert_eq!(options.out.as_deref(), Some("r.json"));
    }

    #[test]
    fn unknown_actions_and_missing_values_are_usage_errors() {
        assert!(parse_args(&["nonsense".to_string()]).is_err());
        assert!(parse_args(&["--wat".to_string()]).is_err());
        assert!(parse_args(&["--days".to_string()]).is_err());
        assert!(parse_args(&["--days".to_string(), "x".to_string()]).is_err());
        assert!(parse_args(&["--out".to_string()]).is_err());
    }

    #[test]
    fn device_selection_follows_the_script_fallbacks() {
        let all = vec![
            device(
                "HID\\VID_046D&PID_C08F&MI_01\\a",
                "HIDClass",
                "HID-compliant mouse",
            ),
            device("HID\\VID_1234&PID_5678\\b", "Mouse", "Optical sensor"),
            device("USB\\ROOT_HUB\\c", "USB", "USB Root Hub"),
        ];
        let matched = select(&all, "VID_046D&PID_C08F");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].instance_id, "HID\\VID_046D&PID_C08F&MI_01\\a");

        // The class fallback: any Mouse-class device when the id is not there.
        let by_class = select(&all, "VID_FFFF");
        assert_eq!(by_class.len(), 1);
        assert_eq!(by_class[0].name, "Optical sensor");

        // A class Mouse device whose name says mouse wins before the fallback.
        let named = vec![
            device("HID\\VID_1234&PID_5678\\b", "Mouse", "USB Optical Mouse"),
            device(
                "HID\\VID_046D&PID_C08F\\a",
                "HIDClass",
                "HID-compliant mouse",
            ),
        ];
        let both = select(&named, "VID_FFFF");
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].name, "USB Optical Mouse");
    }

    #[test]
    fn third_party_filters_are_the_ones_outside_the_class_list() {
        let allowed: &[&str] = CLASSES[0].2;
        assert!(!third_party(allowed, "MOUCLASS"));
        assert!(third_party(allowed, "LogiLDA"));
        assert!(!third_party(CLASSES[2].2, "usbccgp"));
        assert!(third_party(CLASSES[1].2, "anything"));
    }

    /// The Windows-only readers yield nothing off Windows, which is exactly the
    /// "registry unreadable" case: it must fail, not print an empty table.
    #[cfg(not(windows))]
    #[test]
    fn an_unreadable_registry_is_an_error_not_an_empty_table() {
        assert!(filter_rows().is_err());
        assert!(integrity_rows(&[], false).is_err());
    }

    #[test]
    fn driver_paths_expand_like_the_script() {
        assert_eq!(
            expand_driver_path("\\SystemRoot\\System32\\drivers\\mouhid.sys", "C:\\Windows"),
            "C:\\Windows\\System32\\drivers\\mouhid.sys"
        );
        assert_eq!(
            expand_driver_path("System32\\DRIVERS\\usbccgp.sys", "C:\\Windows"),
            "C:\\Windows\\System32\\DRIVERS\\usbccgp.sys"
        );
        assert_eq!(
            expand_driver_path("%SystemRoot%\\System32\\drivers\\x.sys", "C:\\Windows"),
            "C:\\Windows\\System32\\drivers\\x.sys"
        );
        assert_eq!(
            expand_driver_path("\"\\??\\C:\\drv\\x.sys\"", "C:\\Windows"),
            "C:\\drv\\x.sys"
        );
        assert_eq!(
            expand_driver_path("C:\\drv\\already.sys", "C:\\Windows"),
            "C:\\drv\\already.sys"
        );
        assert_eq!(expand_driver_path("", "C:\\Windows"), "");
    }

    #[test]
    fn service_names_and_image_paths_are_filtered_like_the_cim_query() {
        assert!(service_matches("mouhid", None));
        assert!(service_matches("HidUsb", None));
        assert!(service_matches("USBSTOR", None));
        assert!(service_matches("LogiLDA", None));
        assert!(service_matches("rzpnk", None));
        assert!(service_matches("kbdclass", None));
        assert!(service_matches(
            "foo",
            Some("\\SystemRoot\\System32\\drivers\\razer.sys")
        ));
        assert!(!service_matches("foo", None));
        assert!(!service_matches(
            "tcpip",
            Some("\\SystemRoot\\System32\\drivers\\tcpip.sys")
        ));
    }

    #[test]
    fn events_are_filtered_summarised_and_capped_like_the_script() {
        let provider = "Microsoft-Windows-Kernel-PnP";
        let mut events = Vec::new();
        for index in 0..30 {
            events.push(EventRow {
                time: format!("2026-12-01T10:{:02}:00.0000000Z", index % 60),
                id: "411".to_string(),
                provider: provider.to_string(),
                level: "Error".to_string(),
                message: "The device USB\\VID_046D was not migrated".to_string(),
            });
        }
        events.push(EventRow {
            time: "2026-12-01T11:00:00.0000000Z".to_string(),
            id: "1".to_string(),
            provider: "tcpip".to_string(),
            level: "Error".to_string(),
            message: "nothing about pointers".to_string(),
        });
        let built = Events::build(events);
        assert_eq!(built.summary.len(), 1);
        assert_eq!(built.summary[0].count, 30);
        assert_eq!(
            built.summary[0].provider,
            "Microsoft-Windows-Kernel-PnP, 411"
        );
        assert_eq!(built.recent.len(), RECENT_LIMIT);
        assert_eq!(built.recent[0].time, "2026-12-01T10:29:00.0000000Z");
    }

    #[test]
    fn wevtutil_xml_yields_the_table_fields() {
        let xml = r#"<Events><Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Microsoft-Windows-Kernel-PnP' Guid='{9cb385a7-...}'/><EventID Qualifiers='32768'>411</EventID><Level>2</Level><TimeCreated SystemTime='2026-11-30T08:09:10.1234567Z'/><EventRecordID>42</EventRecordID></System><RenderingInfo Culture='en-US'><Message>Device HID\VID_046D&amp;PID_C08F not migrated&#13;&#10;second line</Message><Level>Error</Level></RenderingInfo></Event><Event><System><Provider Name='tcpip'/><EventID>1</EventID><Level>4</Level><TimeCreated SystemTime='2026-11-30T07:00:00.0000000Z'/></System></Event></Events>"#;
        let rows = parse_events(xml);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "411");
        assert_eq!(rows[0].provider, "Microsoft-Windows-Kernel-PnP");
        assert_eq!(rows[0].level, "Error");
        assert_eq!(rows[0].time, "2026-11-30T08:09:10.1234567Z");
        assert_eq!(
            rows[0].message,
            "Device HID\\VID_046D&PID_C08F not migrated"
        );
        assert_eq!(
            rows[1].level, "4",
            "a rendering level never overrides the System level"
        );
        assert!(rows[1].message.is_empty());
    }

    #[test]
    fn xml_entities_decode_to_text() {
        assert_eq!(
            xml_unescape("a &amp; b &lt;c&gt; &#13;&#10;d"),
            "a & b <c> \r\nd"
        );
        assert_eq!(xml_unescape("&unknown; &"), "&unknown; &");
    }

    #[test]
    fn attribute_reads_skip_lookalike_names() {
        let tag = "<Provider EventSourceName='forwarded' Name='HIDClass' Guid='{x}'/>";
        assert_eq!(attr(tag, "Name"), Some("HIDClass"));
        assert_eq!(attr("<Provider Name=\"A\"/>", "Name"), Some("A"));
        assert_eq!(attr("<Provider Guid='{x}'/>", "Name"), None);
    }

    #[test]
    fn last_lines_join_the_sfc_tail() {
        assert_eq!(last_lines("a\n\nb\nc\nd\ne\nf\n", 5), "b | c | d | e | f");
    }

    #[test]
    fn the_report_json_is_parseable_with_the_crate_reader() {
        let inspect = InspectRow {
            device: wmi::Device {
                name: "HID-compliant mouse".to_string(),
                class: "HIDClass".to_string(),
                parent: Some("USB\\VID_046D&PID_C08F\\5&1".to_string()),
                ..wmi::Device::default()
            },
        };
        let json = inspect.json();
        let body = json::top_object(&json).unwrap();
        assert_eq!(
            json::string_field(body, "Parent").as_deref(),
            Some("USB\\VID_046D&PID_C08F\\5&1")
        );
        let missing = InspectRow::default();
        let text = missing.json();
        let body = json::top_object(&text).unwrap();
        assert_eq!(json::string_field(body, "Parent"), None, "null stays null");
    }

    #[test]
    fn json_strings_escape_quotes_backslashes_and_controls() {
        assert_eq!(quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(
            quote("HID\\VID_046D&PID_C08F"),
            "\"HID\\\\VID_046D&PID_C08F\""
        );
        assert_eq!(quote("\u{1}"), "\"\\u0001\"");
    }

    #[test]
    fn a_section_keeps_the_script_action_and_data_shape() {
        let row = InspectRow {
            device: device("HID\\x", "Mouse", "Wheel"),
        };
        let text = section_json("inspect", array(&[row.json()]));
        let body = json::top_object(&text).unwrap();
        assert_eq!(
            json::string_field(body, "action").as_deref(),
            Some("inspect")
        );
        let data = json::array_field(body, "data").unwrap();
        let item = json::object_items(data);
        assert_eq!(item.len(), 1);
        assert_eq!(
            json::string_field(item[0], "Name").as_deref(),
            Some("Wheel")
        );
    }

    #[test]
    fn tables_pad_columns_and_say_when_there_is_nothing() {
        let text = table(
            &["Class", "Filter"],
            &[vec!["Mouse".to_string(), "mouclass".to_string()]],
        );
        assert!(text.starts_with("Class  Filter\n"));
        assert!(text.contains("Mouse  mouclass"));
        assert_eq!(table(&["A"], &[]), "    (no data)\n");
    }

    #[test]
    fn iso_timestamps_are_utc() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso_from_unix(1_764_547_200), "2025-12-01T00:00:00Z");
    }
}

/// JSON and time helpers kept in one place; `quote`/`object`/`array` build the
/// report without a serializer dependency.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn opt(value: Option<&str>) -> String {
    value.map(quote).unwrap_or_else(|| "null".to_string())
}

fn object(fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{}: {value}", quote(key)))
        .collect();
    format!("{{{}}}", body.join(", "))
}

/// `-Json` output keeps the script's `{ action, data }` shape.
fn section_json(action: &str, data: String) -> String {
    object(&[("action", quote(action)), ("data", data)])
}

fn array(items: &[String]) -> String {
    if items.is_empty() {
        "[]".to_string()
    } else {
        format!("[\n    {}\n  ]", items.join(",\n    "))
    }
}

fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return "    (no data)\n".to_string();
    }
    let mut widths: Vec<usize> = headers.iter().map(|header| header.len()).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            if index < widths.len() {
                widths[index] = widths[index].max(cell.chars().count());
            }
        }
    }
    let mut out = String::new();
    let line = |cells: Vec<String>| -> String {
        let mut text = String::new();
        for (index, cell) in cells.iter().enumerate() {
            if index > 0 {
                text.push_str("  ");
                text.push_str(
                    &" ".repeat(widths[index - 1].saturating_sub(cells[index - 1].chars().count())),
                );
            }
            text.push_str(cell);
        }
        text.trim_end().to_string()
    };
    out.push_str(&line(
        headers.iter().map(|header| header.to_string()).collect(),
    ));
    out.push('\n');
    for row in rows {
        out.push_str(&line(row.clone()));
        out.push('\n');
    }
    out
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's civil-from-days, so the report needs no date crate.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_position + 2) / 5 + 1) as u32;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}
