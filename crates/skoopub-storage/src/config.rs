//! The persisted choice: `%LOCALAPPDATA%\skoop\storage.json`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The root, whether this was a fresh install, and the exact env-var map that
/// `Set-SkoopStorageHere` applies to the process and the user environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageConfig {
    pub root: PathBuf,
    pub migrate: bool,
    pub paths: Vec<(String, PathBuf)>,
}

/// `%LOCALAPPDATA%\skoop\storage.json`, with a portable fallback for hosts
/// without `LOCALAPPDATA` (tests and Linux dev machines).
pub fn config_path() -> PathBuf {
    match env::var_os("LOCALAPPDATA") {
        Some(value) if !value.is_empty() => PathBuf::from(value).join("skoop").join("storage.json"),
        _ => env::temp_dir().join("skoop").join("storage.json"),
    }
}

/// The ten variables `Set-SkoopStorageHere` writes, in its order.
pub fn path_map(root: &Path) -> Vec<(String, PathBuf)> {
    vec![
        ("SCOOP".into(), root.join("scoop")),
        ("SCOOP_GLOBAL".into(), root.join("scoop-global")),
        ("SCOOP_CACHE".into(), root.join("cache").join("scoop")),
        ("TEMP".into(), root.join("temp")),
        ("TMP".into(), root.join("temp")),
        ("RUSTUP_HOME".into(), root.join("rustup")),
        ("CARGO_HOME".into(), root.join("cargo")),
        ("UV_CACHE_DIR".into(), root.join("cache").join("uv")),
        (
            "BUN_INSTALL_CACHE_DIR".into(),
            root.join("cache").join("bun"),
        ),
        ("npm_config_cache".into(), root.join("cache").join("npm")),
    ]
}

impl StorageConfig {
    pub fn new(root: PathBuf, migrate: bool) -> Self {
        let paths = path_map(&root);
        Self {
            root,
            migrate,
            paths,
        }
    }

    pub fn load() -> Result<Option<Self>, String> {
        Self::load_from(&config_path())
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&config_path())
    }

    fn load_from(file: &Path) -> Result<Option<Self>, String> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("could not read {}: {err}", file.display())),
        };
        let value = parse(text.trim_start_matches('\u{feff}'))
            .map_err(|err| format!("corrupt storage config {}: {err}", file.display()))?;
        let root = PathBuf::from(
            value
                .get("root")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("storage config {} has no root", file.display()))?,
        );
        let migrate = value
            .get("migrate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let paths = match value.get("paths").and_then(Value::as_object) {
            Some(fields) => fields
                .iter()
                .filter_map(|(name, path)| path.as_str().map(|p| (name.clone(), PathBuf::from(p))))
                .collect(),
            None => path_map(&root),
        };
        Ok(Some(Self {
            root,
            migrate,
            paths,
        }))
    }

    fn save_to(&self, file: &Path) -> io::Result<()> {
        let text = self.to_json();
        if fs::read_to_string(file)
            .map(|old| old == text)
            .unwrap_or(false)
        {
            return Ok(());
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        // fs::write never adds a BOM - PowerShell needed UTF8Encoding($false).
        fs::write(file, text.as_bytes())
    }

    fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"root\": ");
        out.push_str(&quote(&self.root.to_string_lossy()));
        out.push_str(",\n  \"migrate\": ");
        out.push_str(if self.migrate { "true" } else { "false" });
        out.push_str(",\n  \"paths\": {");
        for (index, (name, path)) in self.paths.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("\n    ");
            out.push_str(&quote(name));
            out.push_str(": ");
            out.push_str(&quote(&path.to_string_lossy()));
        }
        out.push_str("\n  }\n}\n");
        out
    }
}

/// A JSON writer's string escaping, also used by `ConvertTo-Json`.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// Dependency-free JSON reader: storage.json is one small object with string,
// bool and object values, so a full serde stack would buy nothing here.
#[derive(Debug)]
enum Value {
    Str(String),
    Bool(bool),
    Object(Vec<(String, Value)>),
    Other,
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }

    fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Object(fields) => Some(fields),
            _ => None,
        }
    }
}

fn parse(text: &str) -> Result<Value, String> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let value = parse_value(bytes, &mut at)?;
    skip_space(bytes, &mut at);
    if at != bytes.len() {
        return Err(format!("trailing data at byte {at}"));
    }
    Ok(value)
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while *at < bytes.len() && matches!(bytes[*at], b' ' | b'\t' | b'\n' | b'\r') {
        *at += 1;
    }
}

fn parse_value(bytes: &[u8], at: &mut usize) -> Result<Value, String> {
    skip_space(bytes, at);
    match bytes.get(*at).copied() {
        Some(b'{') => {
            *at += 1;
            let mut fields = Vec::new();
            loop {
                skip_space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b'}') => {
                        *at += 1;
                        return Ok(Value::Object(fields));
                    }
                    Some(b',') => *at += 1,
                    Some(_) => {
                        let key = parse_string(bytes, at)?;
                        skip_space(bytes, at);
                        if bytes.get(*at) != Some(&b':') {
                            return Err(format!("expected ':' at byte {at}"));
                        }
                        *at += 1;
                        fields.push((key, parse_value(bytes, at)?));
                    }
                    None => return Err("unterminated object".into()),
                }
            }
        }
        Some(b'[') => {
            *at += 1;
            loop {
                skip_space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b']') => {
                        *at += 1;
                        return Ok(Value::Other);
                    }
                    Some(b',') => *at += 1,
                    Some(_) => {
                        parse_value(bytes, at)?;
                    }
                    None => return Err("unterminated array".into()),
                }
            }
        }
        Some(b'"') => Ok(Value::Str(parse_string(bytes, at)?)),
        Some(b't') => {
            expect(bytes, at, b"true")?;
            Ok(Value::Bool(true))
        }
        Some(b'f') => {
            expect(bytes, at, b"false")?;
            Ok(Value::Bool(false))
        }
        Some(b'n') => {
            expect(bytes, at, b"null")?;
            Ok(Value::Other)
        }
        Some(_) => {
            let start = *at;
            while *at < bytes.len()
                && matches!(bytes[*at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
            {
                *at += 1;
            }
            if *at == start {
                Err(format!("unexpected byte at {at}"))
            } else {
                Ok(Value::Other)
            }
        }
        None => Err("unexpected end of input".into()),
    }
}

fn expect(bytes: &[u8], at: &mut usize, word: &[u8]) -> Result<(), String> {
    if bytes.len() >= *at + word.len() && &bytes[*at..*at + word.len()] == word {
        *at += word.len();
        Ok(())
    } else {
        Err(format!(
            "expected `{}` at byte {at}",
            String::from_utf8_lossy(word)
        ))
    }
}

fn parse_string(bytes: &[u8], at: &mut usize) -> Result<String, String> {
    if bytes.get(*at) != Some(&b'"') {
        return Err(format!("expected '\"' at byte {at}"));
    }
    *at += 1;
    // Collect bytes so raw UTF-8 (non-ASCII paths) survives; escapes are
    // encoded back into UTF-8 before being pushed.
    let mut text: Vec<u8> = Vec::new();
    let push_char = |ch: char, text: &mut Vec<u8>| {
        let mut buf = [0u8; 4];
        text.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    };
    loop {
        let byte = *bytes.get(*at).ok_or("unterminated string")?;
        *at += 1;
        match byte {
            b'"' => {
                return String::from_utf8(text).map_err(|_| "bad UTF-8 in string".into());
            }
            b'\\' => {
                let escape = *bytes.get(*at).ok_or("truncated escape")?;
                *at += 1;
                match escape {
                    b'"' => push_char('"', &mut text),
                    b'\\' => push_char('\\', &mut text),
                    b'/' => push_char('/', &mut text),
                    b'b' => push_char('\u{8}', &mut text),
                    b'f' => push_char('\u{c}', &mut text),
                    b'n' => push_char('\n', &mut text),
                    b'r' => push_char('\r', &mut text),
                    b't' => push_char('\t', &mut text),
                    b'u' => {
                        let slice = bytes.get(*at..*at + 4).ok_or("truncated \\u escape")?;
                        let hex = std::str::from_utf8(slice).map_err(|_| "bad \\u escape")?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| format!("bad \\u escape `{hex}`"))?;
                        *at += 4;
                        push_char(char::from_u32(code).unwrap_or('\u{FFFD}'), &mut text);
                    }
                    _ => return Err(format!("bad escape `\\{}`", escape as char)),
                }
            }
            _ => text.push(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("storage.json")
    }

    #[test]
    fn path_map_is_exactly_the_ten_installer_variables() {
        let root = Path::new("R");
        let expected = vec![
            ("SCOOP", root.join("scoop")),
            ("SCOOP_GLOBAL", root.join("scoop-global")),
            ("SCOOP_CACHE", root.join("cache").join("scoop")),
            ("TEMP", root.join("temp")),
            ("TMP", root.join("temp")),
            ("RUSTUP_HOME", root.join("rustup")),
            ("CARGO_HOME", root.join("cargo")),
            ("UV_CACHE_DIR", root.join("cache").join("uv")),
            ("BUN_INSTALL_CACHE_DIR", root.join("cache").join("bun")),
            ("npm_config_cache", root.join("cache").join("npm")),
        ];
        let map = path_map(root);
        assert_eq!(map.len(), 10);
        for ((name, path), (want_name, want_path)) in map.iter().zip(expected.iter()) {
            assert_eq!(name, want_name);
            assert_eq!(path, want_path);
        }
    }

    #[test]
    fn config_round_trips_without_a_bom_and_is_idempotent() {
        let file = scratch("config");
        let config = StorageConfig::new(PathBuf::from("D:\\skoopub"), true);
        config.save_to(&file).unwrap();

        let bytes = fs::read(&file).unwrap();
        assert!(bytes.starts_with(b"{"));
        assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(
            StorageConfig::load_from(&file).unwrap(),
            Some(config.clone())
        );

        config.save_to(&file).unwrap();
        assert_eq!(fs::read(&file).unwrap(), bytes);
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_or_incomplete_config_is_an_error_and_missing_is_none() {
        let file = scratch("corrupt");
        assert_eq!(StorageConfig::load_from(&file).unwrap(), None);

        fs::write(&file, b"{ not json").unwrap();
        assert!(StorageConfig::load_from(&file)
            .unwrap_err()
            .contains("corrupt"));

        fs::write(&file, b"{\"root\": 5, \"migrate\": true}").unwrap();
        assert!(StorageConfig::load_from(&file).is_err());

        fs::write(&file, b"{\"migrate\": true}").unwrap();
        assert!(StorageConfig::load_from(&file).is_err());

        fs::write(
            &file,
            b"\xEF\xBB\xBF{\"root\": \"D:\\\\skoopub\", \"migrate\": false}",
        )
        .unwrap();
        let loaded = StorageConfig::load_from(&file).unwrap().unwrap();
        assert_eq!(loaded.root, PathBuf::from("D:\\skoopub"));
        assert!(!loaded.migrate);
        assert_eq!(loaded.paths, path_map(&loaded.root));
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
