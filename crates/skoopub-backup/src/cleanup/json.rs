//! The workspace has no serde. `opencode auth list --format json` (an array of
//! integrations with a nested `connections` array) and `storage.json` (one
//! object with a string `root`) are the only JSON read here, so this is the
//! smallest parser that returns objects, arrays, strings and booleans.

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number,
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }
}

pub(crate) fn parse(text: &str) -> Result<Json, String> {
    let bytes = text.trim_start_matches('\u{feff}').as_bytes();
    let mut at = 0usize;
    let value = value(bytes, &mut at)?;
    space(bytes, &mut at);
    if at != bytes.len() {
        return Err(format!("trailing data at byte {at}"));
    }
    Ok(value)
}

fn space(bytes: &[u8], at: &mut usize) {
    while *at < bytes.len() && matches!(bytes[*at], b' ' | b'\t' | b'\n' | b'\r') {
        *at += 1;
    }
}

fn value(bytes: &[u8], at: &mut usize) -> Result<Json, String> {
    space(bytes, at);
    match bytes.get(*at).copied() {
        Some(b'{') => {
            *at += 1;
            let mut fields = Vec::new();
            loop {
                space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b'}') => {
                        *at += 1;
                        return Ok(Json::Object(fields));
                    }
                    Some(b',') => *at += 1,
                    Some(_) => {
                        let key = string(bytes, at)?;
                        space(bytes, at);
                        if bytes.get(*at) != Some(&b':') {
                            return Err(format!("expected ':' at byte {at}"));
                        }
                        *at += 1;
                        fields.push((key, value(bytes, at)?));
                    }
                    None => return Err("unterminated object".into()),
                }
            }
        }
        Some(b'[') => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b']') => {
                        *at += 1;
                        return Ok(Json::Array(items));
                    }
                    Some(b',') => *at += 1,
                    Some(_) => items.push(value(bytes, at)?),
                    None => return Err("unterminated array".into()),
                }
            }
        }
        Some(b'"') => Ok(Json::Str(string(bytes, at)?)),
        Some(b't') => {
            word(bytes, at, b"true")?;
            Ok(Json::Bool(true))
        }
        Some(b'f') => {
            word(bytes, at, b"false")?;
            Ok(Json::Bool(false))
        }
        Some(b'n') => {
            word(bytes, at, b"null")?;
            Ok(Json::Null)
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
                Ok(Json::Number)
            }
        }
        None => Err("unexpected end of input".into()),
    }
}

fn word(bytes: &[u8], at: &mut usize, text: &[u8]) -> Result<(), String> {
    if bytes.len() >= *at + text.len() && &bytes[*at..*at + text.len()] == text {
        *at += text.len();
        Ok(())
    } else {
        Err(format!(
            "expected `{}` at byte {at}",
            String::from_utf8_lossy(text)
        ))
    }
}

fn string(bytes: &[u8], at: &mut usize) -> Result<String, String> {
    if bytes.get(*at) != Some(&b'"') {
        return Err(format!("expected '\"' at byte {at}"));
    }
    *at += 1;
    let mut text: Vec<u8> = Vec::new();
    loop {
        let byte = *bytes.get(*at).ok_or("unterminated string")?;
        *at += 1;
        match byte {
            b'"' => return String::from_utf8(text).map_err(|_| "bad UTF-8 in string".into()),
            b'\\' => {
                let escape = *bytes.get(*at).ok_or("truncated escape")?;
                *at += 1;
                let decoded = match escape {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'u' => {
                        let slice = bytes.get(*at..*at + 4).ok_or("truncated \\u escape")?;
                        let hex = std::str::from_utf8(slice).map_err(|_| "bad \\u escape")?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| format!("bad \\u escape `{hex}`"))?;
                        *at += 4;
                        char::from_u32(code).unwrap_or('\u{FFFD}')
                    }
                    other => return Err(format!("bad escape `\\{}`", other as char)),
                };
                let mut buf = [0u8; 4];
                text.extend_from_slice(decoded.encode_utf8(&mut buf).as_bytes());
            }
            _ => text.push(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_auth_list_shape() {
        let text = r#"[{"id":"github","name":"GitHub","connections":[{"id":"work"},{"id":"home"}]},
                        {"id":"openai","connections":[]}]"#;
        let value = parse(text).unwrap();
        let items = value.as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].get("id").and_then(Json::as_str), Some("github"));
        let connections = items[0].get("connections").unwrap().as_array().unwrap();
        assert_eq!(
            connections[1].get("id").and_then(Json::as_str),
            Some("home")
        );
        assert!(items[1]
            .get("connections")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn parses_storage_json_with_windows_paths_and_survives_a_bom() {
        let value = parse("\u{feff}{\"root\": \"D:\\\\skoopub\", \"migrate\": true}").unwrap();
        assert_eq!(
            value.get("root").and_then(Json::as_str),
            Some("D:\\skoopub")
        );
        assert_eq!(value.get("migrate"), Some(&Json::Bool(true)));
    }

    #[test]
    fn rejects_broken_json() {
        assert!(parse("{ not json").is_err());
        assert!(parse("[{\"id\": }]").is_err());
        assert!(parse("").is_err());
        assert!(parse("{} trailing").is_err());
        assert_eq!(parse("  null  ").unwrap(), Json::Null);
    }
}
