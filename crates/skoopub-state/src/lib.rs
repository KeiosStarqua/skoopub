//! `skoopub state`: persistent checkpoints, failures and `.done` markers for
//! resume. The PowerShell installer records these as separate files under
//! `%LOCALAPPDATA%\skoop` (`ssh-restore.done` and friends); this store keeps
//! the same facts in one atomically-written `state.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The exe that reads and writes the state. A state.json from another version
/// is not reused: its checkpoints describe a step list that exe no longer has.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The marker filenames the installers actually write under `skoop\`.
pub struct Markers;

impl Markers {
    pub const KNOWN: [&'static str; 6] = [
        "ssh-restore.done",
        "firefox-restore.done",
        "atuin-restore.done",
        "opencode-restore.done",
        "vicinae-restore-on-connect.done",
        "pear-restore-on-connect.done",
    ];

    /// True when `name` is one of the repo's known markers.
    pub fn is_known(name: &str) -> bool {
        Self::KNOWN.contains(&name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub completed: BTreeSet<String>,
    pub failed: BTreeMap<String, String>,
    pub markers: BTreeSet<String>,
}

impl State {
    /// A step that succeeded is no longer failed, so a retried step does not
    /// leave a stale error behind in `status`.
    pub fn mark_completed(&mut self, name: impl Into<String>) {
        let name = name.into();
        self.failed.remove(&name);
        self.completed.insert(name);
    }

    pub fn is_completed(&self, name: &str) -> bool {
        self.completed.contains(name)
    }

    pub fn record_failed(&mut self, name: impl Into<String>, reason: impl Into<String>) {
        self.failed.insert(name.into(), reason.into());
    }

    /// Record a `.done` marker (the Rust form of `skoop\<name>.done`).
    pub fn mark(&mut self, name: impl Into<String>) {
        self.markers.insert(name.into());
    }

    pub fn has_marker(&self, name: &str) -> bool {
        self.markers.contains(name)
    }

    /// What survives a version change: a `.done` marker records an app restored
    /// on this machine, not a step some exe claimed to finish.
    fn markers_only(self) -> State {
        State {
            completed: BTreeSet::new(),
            failed: BTreeMap::new(),
            markers: self.markers,
        }
    }

    fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"version\": ");
        push_quoted(&mut out, VERSION);
        out.push_str(",\n  \"completed\": ");
        push_string_array(&mut out, &self.completed);
        out.push_str(",\n  \"failed\": {");
        for (index, (name, reason)) in self.failed.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("\n    ");
            push_quoted(&mut out, name);
            out.push_str(": ");
            push_quoted(&mut out, reason);
        }
        if !self.failed.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("},\n  \"markers\": ");
        push_string_array(&mut out, &self.markers);
        out.push_str("\n}\n");
        out
    }

    fn from_json(fields: &[(String, json::Json)]) -> State {
        let mut state = State::default();
        for (key, value) in fields {
            match (key.as_str(), value) {
                ("completed", json::Json::Array(items)) => {
                    for item in items {
                        if let json::Json::Text(name) = item {
                            state.completed.insert(name.clone());
                        }
                    }
                }
                ("failed", json::Json::Object(entries)) => {
                    for (name, reason) in entries {
                        if let json::Json::Text(reason) = reason {
                            state.failed.insert(name.clone(), reason.clone());
                        }
                    }
                }
                ("markers", json::Json::Array(items)) => {
                    for item in items {
                        if let json::Json::Text(name) = item {
                            state.markers.insert(name.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        state
    }
}

/// The exe version recorded in a state document; a file without the field
/// predates version scoping, so it never matches.
fn document_version(fields: &[(String, json::Json)]) -> String {
    fields
        .iter()
        .find_map(|(key, value)| match (key.as_str(), value) {
            ("version", json::Json::Text(text)) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Steps in the caller's order that have not been completed yet.
pub fn resume_plan(state: &State, step_names: &[String]) -> Vec<String> {
    step_names
        .iter()
        .filter(|step| !state.is_completed(step))
        .cloned()
        .collect()
}

/// Phase names in order from `manifests/phases.json`
/// (`{ "phases": [ { "Name": "...", "Apps": [...] } ] }`). A file without that
/// shape yields no names, so the caller can fail instead of resuming blindly.
pub fn phase_names(text: &str) -> Vec<String> {
    let Some(json::Json::Object(fields)) = json::parse(text) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for (key, value) in &fields {
        if key != "phases" {
            continue;
        }
        let json::Json::Array(phases) = value else {
            continue;
        };
        for phase in phases {
            let json::Json::Object(entries) = phase else {
                continue;
            };
            for (name, value) in entries {
                if name == "Name" {
                    if let json::Json::Text(text) = value {
                        names.push(text.clone());
                    }
                }
            }
        }
    }
    names
}

pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    /// `%LOCALAPPDATA%\skoop\state.json` on Windows; the temp dir elsewhere so
    /// tests and non-Windows hosts still get a real path.
    pub fn default_path() -> PathBuf {
        #[cfg(windows)]
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("skoop").join("state.json");
        }
        env::temp_dir().join("skoop").join("state.json")
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A missing, unreadable or corrupt file is an empty state: recovery must
    /// never be blocked by the very file it is trying to repair. A state from
    /// another version only keeps its `.done` markers, so an upgraded exe runs
    /// its steps again instead of trusting checkpoints it no longer owns.
    pub fn load(&self) -> State {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return State::default();
        };
        match json::parse(&text) {
            Some(json::Json::Object(fields)) if document_version(&fields) == VERSION => {
                State::from_json(&fields)
            }
            Some(json::Json::Object(fields)) => State::from_json(&fields).markers_only(),
            _ => State::default(),
        }
    }

    /// Write the whole state to a temp file beside the target, then rename it
    /// over the old one. A killed writer leaves the previous state intact.
    pub fn save(&self, state: &State) -> io::Result<()> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new(""));
        fs::create_dir_all(parent)?;
        let temp = temp_path(&self.path);
        // fs::write produces UTF-8 without a BOM, and completes before rename.
        fs::write(&temp, state.to_json().as_bytes())?;
        if let Err(err) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        Ok(())
    }
}

impl Default for StateStore {
    fn default() -> Self {
        Self::new(Self::default_path())
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.tmp-{}", std::process::id()))
}

fn push_string_array(out: &mut String, values: &BTreeSet<String>) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_quoted(out, value);
    }
    out.push(']');
}

fn push_quoted(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Just enough JSON to read our own `state.json` (and PowerShell's escaped
/// text), with no dependency added to the workspace for it.
mod json {
    #[derive(Debug, PartialEq)]
    pub(super) enum Json {
        Text(String),
        Array(Vec<Json>),
        Object(Vec<(String, Json)>),
        Other,
    }

    pub(super) fn parse(text: &str) -> Option<Json> {
        let mut reader = Reader {
            bytes: text.as_bytes(),
            at: 0,
        };
        let value = reader.value()?;
        reader.space();
        (reader.at == reader.bytes.len()).then_some(value)
    }

    struct Reader<'a> {
        bytes: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn space(&mut self) {
            while matches!(
                self.bytes.get(self.at).copied(),
                Some(b' ' | b'\n' | b'\r' | b'\t')
            ) {
                self.at += 1;
            }
        }

        fn value(&mut self) -> Option<Json> {
            self.space();
            match self.bytes.get(self.at).copied()? {
                b'"' => self.string().map(Json::Text),
                b'[' => {
                    self.at += 1;
                    let mut items = Vec::new();
                    self.space();
                    if self.bytes.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Some(Json::Array(items));
                    }
                    loop {
                        items.push(self.value()?);
                        self.space();
                        match self.bytes.get(self.at) {
                            Some(b',') => self.at += 1,
                            Some(b']') => {
                                self.at += 1;
                                return Some(Json::Array(items));
                            }
                            _ => return None,
                        }
                    }
                }
                b'{' => {
                    self.at += 1;
                    let mut fields = Vec::new();
                    self.space();
                    if self.bytes.get(self.at) == Some(&b'}') {
                        self.at += 1;
                        return Some(Json::Object(fields));
                    }
                    loop {
                        self.space();
                        let key = self.string()?;
                        self.space();
                        if self.bytes.get(self.at) != Some(&b':') {
                            return None;
                        }
                        self.at += 1;
                        let value = self.value()?;
                        fields.push((key, value));
                        self.space();
                        match self.bytes.get(self.at) {
                            Some(b',') => self.at += 1,
                            Some(b'}') => {
                                self.at += 1;
                                return Some(Json::Object(fields));
                            }
                            _ => return None,
                        }
                    }
                }
                b't' => self.literal(b"true"),
                b'f' => self.literal(b"false"),
                b'n' => self.literal(b"null"),
                b'-' | b'0'..=b'9' => self.number(),
                _ => None,
            }
        }

        fn literal(&mut self, word: &[u8]) -> Option<Json> {
            if self.bytes.get(self.at..self.at + word.len())? != word {
                return None;
            }
            self.at += word.len();
            Some(Json::Other)
        }

        fn number(&mut self) -> Option<Json> {
            if self.bytes.get(self.at) == Some(&b'-') {
                self.at += 1;
            }
            let start = self.at;
            while matches!(self.bytes.get(self.at).copied(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
            if self.at == start {
                return None;
            }
            if self.bytes.get(self.at) == Some(&b'.') {
                self.at += 1;
                let fraction = self.at;
                while matches!(self.bytes.get(self.at).copied(), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
                if self.at == fraction {
                    return None;
                }
            }
            if matches!(self.bytes.get(self.at).copied(), Some(b'e' | b'E')) {
                self.at += 1;
                if matches!(self.bytes.get(self.at).copied(), Some(b'+' | b'-')) {
                    self.at += 1;
                }
                let exponent = self.at;
                while matches!(self.bytes.get(self.at).copied(), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
                if self.at == exponent {
                    return None;
                }
            }
            Some(Json::Other)
        }

        fn string(&mut self) -> Option<String> {
            if self.bytes.get(self.at) != Some(&b'"') {
                return None;
            }
            self.at += 1;
            let mut text = String::new();
            loop {
                let byte = self.bytes.get(self.at).copied()?;
                self.at += 1;
                match byte {
                    b'"' => return Some(text),
                    b'\\' => {
                        let escape = self.bytes.get(self.at).copied()?;
                        self.at += 1;
                        match escape {
                            b'"' => text.push('"'),
                            b'\\' => text.push('\\'),
                            b'/' => text.push('/'),
                            b'b' => text.push('\u{0008}'),
                            b'f' => text.push('\u{000c}'),
                            b'n' => text.push('\n'),
                            b'r' => text.push('\r'),
                            b't' => text.push('\t'),
                            b'u' => {
                                let first = self.hex4()?;
                                let code = if (0xD800..=0xDBFF).contains(&first) {
                                    if self.bytes.get(self.at..self.at + 2) != Some(b"\\u") {
                                        return None;
                                    }
                                    self.at += 2;
                                    let second = self.hex4()?;
                                    if !(0xDC00..=0xDFFF).contains(&second) {
                                        return None;
                                    }
                                    0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                                } else {
                                    first
                                };
                                text.push(char::from_u32(code)?);
                            }
                            _ => return None,
                        }
                    }
                    0..=0x1F => return None,
                    _ => {
                        let start = self.at - 1;
                        while matches!(self.bytes.get(self.at).copied(), Some(b' '..))
                            && !matches!(self.bytes.get(self.at), Some(b'"' | b'\\'))
                        {
                            self.at += 1;
                        }
                        text.push_str(std::str::from_utf8(&self.bytes[start..self.at]).ok()?);
                    }
                }
            }
        }

        fn hex4(&mut self) -> Option<u32> {
            let mut value = 0u32;
            for &byte in self.bytes.get(self.at..self.at + 4)? {
                value = value * 16
                    + match byte {
                        b'0'..=b'9' => (byte - b'0') as u32,
                        b'a'..=b'f' => (byte - b'a' + 10) as u32,
                        b'A'..=b'F' => (byte - b'A' + 10) as u32,
                        _ => return None,
                    };
            }
            self.at += 4;
            Some(value)
        }
    }
}

const STATE_HELP: &str = "\
skoopub state - persistent checkpoints, failures and .done markers for resume

Usage:
  skoopub state status                     show completed steps, failures and markers
  skoopub state mark --step <name>         record a finished step or install phase
  skoopub state resume --phases <file>     print the first phase without a checkpoint
  skoopub state reset                      start a fresh run (keeps .done markers)
  skoopub state clear --step <name>        forget a completed or failed step
  skoopub state clear --marker <name>      forget a .done marker
  skoopub state --help

State lives in %LOCALAPPDATA%\\skoop\\state.json on Windows (the temp dir
elsewhere) and is saved atomically: a killed writer leaves the old state
intact, and a missing or corrupt file starts as an empty state. The file
records the exe version that wrote it: a state.json from another version keeps
its markers but forgets completed and failed steps, so upgrading skoopub re-runs
the steps instead of trusting old checkpoints.

`mark` is idempotent and clears a prior failure for that step. `resume` reads
the phase order from a phases.json, prints the first phase that has no
checkpoint yet (nothing when all are done) and exits 0, so a pwsh handoff or a
re-run after a crash continues at the next phase instead of repeating it.
`reset` clears completed and failed steps but keeps the markers.

`status` exits 1 when any step is recorded as failed, 0 otherwise; bad usage
exits 2. `clear` and `reset` are idempotent - clearing an unknown name is not
an error.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("status") => status(&args[1..]),
        Some("mark") => mark(&args[1..]),
        Some("resume") => resume(&args[1..]),
        Some("reset") => reset(&args[1..]),
        Some("clear") => clear(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{STATE_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub state` command `{other}` (try `skoopub state --help`)"
        )),
    }
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "-h" || arg == "--help")
}

/// The single `--flag <value>` a command accepts; anything else is bad usage.
fn one_flag(args: &[String], flag: &str, command: &str) -> Result<String, String> {
    for (index, arg) in args.iter().enumerate() {
        if arg == flag {
            return args
                .get(index + 1)
                .filter(|value| !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"));
        }
        if !arg.starts_with('-') {
            return Err(format!(
                "unexpected argument `{arg}` for `skoopub state {command}` (try `skoopub state --help`)"
            ));
        }
    }
    Err(format!("skoopub state {command} needs {flag} <value>"))
}

fn save(store: &StateStore, state: &State) -> Result<(), String> {
    store
        .save(state)
        .map_err(|err| format!("could not save {}: {err}", store.path().display()))
}

fn mark(args: &[String]) -> Result<ExitCode, String> {
    if wants_help(args) {
        println!("{STATE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let step = one_flag(args, "--step", "mark")?;
    let store = StateStore::default();
    let mut state = store.load();
    state.mark_completed(step.clone());
    save(&store, &state)?;
    println!("marked step {step}");
    Ok(ExitCode::SUCCESS)
}

fn resume(args: &[String]) -> Result<ExitCode, String> {
    if wants_help(args) {
        println!("{STATE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let path = one_flag(args, "--phases", "resume")?;
    let text = fs::read_to_string(&path).map_err(|err| format!("could not read {path}: {err}"))?;
    let phases = phase_names(&text);
    if phases.is_empty() {
        return Err(format!("no phases found in {path}"));
    }
    let remaining = resume_plan(&StateStore::default().load(), &phases);
    if let Some(next) = remaining.first() {
        println!("{next}");
    }
    Ok(ExitCode::SUCCESS)
}

fn reset(args: &[String]) -> Result<ExitCode, String> {
    if wants_help(args) {
        println!("{STATE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(other) = args.first() {
        return Err(format!(
            "unknown argument `{other}` for `skoopub state reset` (try `skoopub state --help`)"
        ));
    }
    let store = StateStore::default();
    let mut state = store.load();
    state.completed.clear();
    state.failed.clear();
    save(&store, &state)?;
    println!("reset completed steps (markers kept)");
    Ok(ExitCode::SUCCESS)
}

fn status(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STATE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(other) = args.first() {
        return Err(format!(
            "unknown argument `{other}` for `skoopub state status` (try `skoopub state --help`)"
        ));
    }
    let state = StateStore::default().load();
    println!("completed ({}):", state.completed.len());
    for name in &state.completed {
        println!("  {name}");
    }
    println!("failed ({}):", state.failed.len());
    for (name, reason) in &state.failed {
        println!("  {name}: {reason}");
    }
    println!("markers ({}):", state.markers.len());
    for name in &state.markers {
        println!("  {name}");
    }
    if state.failed.is_empty() {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(1))
    }
}

fn clear(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STATE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut target: Option<(&str, String)> = None;
    let mut index = 0;
    while index < args.len() {
        let (kind, flag) = match args[index].as_str() {
            "--step" => ("step", "--step"),
            "--marker" => ("marker", "--marker"),
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub state clear` (try `skoopub state --help`)"
                ));
            }
        };
        let name = args
            .get(index + 1)
            .filter(|value| !value.starts_with('-'))
            .ok_or_else(|| format!("{flag} needs a value"))?
            .clone();
        if target.is_some() {
            return Err("use either --step or --marker, not both".to_string());
        }
        target = Some((kind, name));
        index += 2;
    }
    let (kind, name) = target
        .ok_or_else(|| "skoopub state clear needs --step <name> or --marker <name>".to_string())?;

    let store = StateStore::default();
    let mut state = store.load();
    if kind == "step" {
        state.completed.remove(&name);
        state.failed.remove(&name);
    } else {
        state.markers.remove(&name);
    }
    store
        .save(&state)
        .map_err(|err| format!("could not save {}: {err}", store.path().display()))?;
    println!("cleared {kind} {name}");
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-state-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("state.json")
    }

    #[test]
    fn round_trip_keeps_completed_failed_and_markers() {
        let path = scratch("round-trip");
        let store = StateStore::new(path.clone());
        let mut state = State::default();
        state.mark_completed("core-terminal");
        state.mark_completed("tailscale");
        state.record_failed("apps", "download timed out");
        state.mark(Markers::KNOWN[0]);
        state.mark(Markers::KNOWN[4]);
        store.save(&state).unwrap();

        let loaded = store.load();
        assert_eq!(loaded, state);
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.starts_with('\u{feff}'), "state.json must have no BOM");
        assert!(json.contains(&format!("\"version\": \"{VERSION}\"")));
        assert!(json.contains("core-terminal"));
        assert!(!temp_path(&path).exists(), "temp file must be renamed away");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_incomplete_write_leaves_the_old_state_intact() {
        let path = scratch("atomic");
        let store = StateStore::new(path.clone());
        let mut original = State::default();
        original.mark_completed("core-terminal");
        original.mark("ssh-restore.done");
        store.save(&original).unwrap();
        let before = fs::read_to_string(&path).unwrap();

        // Force fs::write of the temp file to fail: its target is a directory.
        fs::create_dir_all(temp_path(&path)).unwrap();
        let mut replacement = State::default();
        replacement.record_failed("apps", "half-written");
        assert!(store.save(&replacement).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        assert_eq!(store.load(), original);

        fs::remove_dir_all(temp_path(&path)).unwrap();
        store.save(&replacement).unwrap();
        assert_eq!(store.load(), replacement);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn missing_and_corrupt_files_load_as_empty_state() {
        let path = scratch("corrupt");
        let store = StateStore::new(path.clone());
        assert_eq!(store.load(), State::default());

        fs::write(&path, b"{ not json at all").unwrap();
        assert_eq!(store.load(), State::default());
        fs::write(&path, b"[]").unwrap();
        assert_eq!(store.load(), State::default());
        fs::write(&path, b"{\"completed\": [\"a\", }").unwrap();
        assert_eq!(store.load(), State::default());

        // Unknown fields are ignored; the known ones still load.
        let text = format!("{{\"version\": \"{VERSION}\", \"future\": 1, \"completed\": [\"a\"]}}");
        fs::write(&path, text).unwrap();
        let loaded = store.load();
        assert!(loaded.is_completed("a"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn another_versions_state_keeps_markers_and_forgets_steps() {
        let path = scratch("other-version");
        let store = StateStore::new(path.clone());
        fs::write(
            &path,
            b"{\"version\": \"0.0.1\", \"completed\": [\"apps\"], \
              \"failed\": {\"apps\": \"network down\"}, \"markers\": [\"ssh-restore.done\"]}",
        )
        .unwrap();

        let loaded = store.load();
        assert!(!loaded.is_completed("apps"));
        assert!(loaded.failed.is_empty());
        assert!(loaded.has_marker("ssh-restore.done"));

        // A file without a version (written before the field existed) is stale too.
        fs::write(&path, b"{\"completed\": [\"apps\"]}").unwrap();
        assert!(!store.load().is_completed("apps"));

        // Saving again stamps the running version, so the next load keeps the step.
        let mut state = State::default();
        state.mark_completed("apps");
        store.save(&state).unwrap();
        assert!(store.load().is_completed("apps"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn marking_is_idempotent_and_clears_a_prior_failure() {
        let mut state = State::default();
        state.record_failed("apps", "network down");
        state.mark_completed("apps");
        state.mark_completed("apps");
        assert!(state.is_completed("apps"));
        assert!(!state.failed.contains_key("apps"));

        for name in Markers::KNOWN {
            assert!(Markers::is_known(name));
            state.mark(name);
            state.mark(name);
            assert!(state.has_marker(name));
        }
        assert_eq!(state.markers.len(), Markers::KNOWN.len());
        assert!(!Markers::is_known("unknown.done"));

        state.markers.remove(Markers::KNOWN[0]);
        assert!(!state.has_marker(Markers::KNOWN[0]));
    }

    #[test]
    fn resume_plan_keeps_only_uncompleted_steps_in_order() {
        let mut state = State::default();
        state.mark_completed("core-terminal");
        state.mark_completed("tailscale");
        let steps: Vec<String> = ["core-terminal", "tailscale", "apps", "firefox", "apps"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        assert_eq!(resume_plan(&state, &steps), vec!["apps", "firefox", "apps"]);
        state.mark_completed("apps");
        assert_eq!(resume_plan(&state, &steps), vec!["firefox"]);
    }

    #[test]
    fn phase_names_follow_phases_json_order() {
        let text = r#"{
            "phases": [
                { "Name": "core-terminal", "Description": "terminals", "Apps": ["git", "pwsh"] },
                { "Name": "tailscale", "Apps": ["tailscale"] },
                { "Apps": [] }
            ]
        }"#;
        assert_eq!(phase_names(text), vec!["core-terminal", "tailscale"]);
        // Not a phase document: no names, so the caller can refuse to resume.
        assert!(phase_names("{\"apps\": []}").is_empty());
        assert!(phase_names("not json").is_empty());
        assert!(phase_names("[]").is_empty());
    }

    #[test]
    fn resume_starts_at_the_first_phase_without_a_checkpoint() {
        let text = r#"{"phases":[{"Name":"core-terminal"},{"Name":"tailscale"},{"Name":"shell"}]}"#;
        let phases = phase_names(text);
        let mut state = State::default();
        assert_eq!(resume_plan(&state, &phases), phases);

        // The pwsh handoff marks core-terminal, so the child starts at tailscale.
        state.mark_completed("core-terminal");
        assert_eq!(resume_plan(&state, &phases), vec!["tailscale", "shell"]);

        // A checkpoint for a phase that no longer exists is ignored.
        state.mark_completed("gone");
        assert_eq!(resume_plan(&state, &phases), vec!["tailscale", "shell"]);

        state.mark_completed("tailscale");
        state.mark_completed("shell");
        assert!(resume_plan(&state, &phases).is_empty());
    }

    #[test]
    fn mark_resume_and_reset_reject_bad_usage() {
        assert_eq!(run(&["--help".into()]).unwrap(), ExitCode::SUCCESS);
        assert!(run(&["nope".into()]).is_err());
        assert!(run(&["mark".into()]).is_err());
        assert!(run(&["mark".into(), "--step".into()]).is_err());
        assert!(run(&["mark".into(), "--nope".into(), "x".into()]).is_err());
        assert!(run(&["resume".into()]).is_err());
        assert!(run(&[
            "resume".into(),
            "--phases".into(),
            "missing-phases.json".into()
        ])
        .is_err());
        assert!(run(&["reset".into(), "extra".into()]).is_err());
    }

    #[test]
    fn quoted_strings_and_escapes_survive_a_round_trip() {
        let path = scratch("escapes");
        let store = StateStore::new(path.clone());
        let mut state = State::default();
        state.record_failed("step \"quoted\"", "line\nback\\slash\ttab");
        state.mark("weird\u{0001}marker");
        store.save(&state).unwrap();
        assert_eq!(store.load(), state);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
