//! A JSON reader just big enough for manifests: objects, arrays and strings.
//! No dependency; same house style as `skoopub-firefox/src/json.rs`.

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Text(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
    /// Numbers, booleans and null: skipped, never needed by a repo manifest.
    Other,
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn as_text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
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

pub(crate) fn parse_json(text: &str) -> Result<Json, String> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let value = json_value(bytes, &mut at)?;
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

fn json_value(bytes: &[u8], at: &mut usize) -> Result<Json, String> {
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
                        return Ok(Json::Object(fields));
                    }
                    Some(b',') => *at += 1,
                    Some(b'"') => {
                        let key = json_string(bytes, at)?;
                        skip_space(bytes, at);
                        if bytes.get(*at) != Some(&b':') {
                            return Err(format!("expected ':' at byte {at}"));
                        }
                        *at += 1;
                        fields.push((key, json_value(bytes, at)?));
                    }
                    Some(_) => return Err(format!("expected a key at byte {at}")),
                    None => return Err("unterminated object".into()),
                }
            }
        }
        Some(b'[') => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                skip_space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b']') => {
                        *at += 1;
                        return Ok(Json::Array(items));
                    }
                    Some(b',') => *at += 1,
                    None => return Err("unterminated array".into()),
                    _ => items.push(json_value(bytes, at)?),
                }
            }
        }
        Some(b'"') => Ok(Json::Text(json_string(bytes, at)?)),
        Some(_) => {
            // Numbers, true/false, null: consume one token and ignore it.
            while *at < bytes.len()
                && !matches!(
                    bytes[*at],
                    b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}'
                )
            {
                *at += 1;
            }
            Ok(Json::Other)
        }
        None => Err("unexpected end of input".into()),
    }
}

fn json_string(bytes: &[u8], at: &mut usize) -> Result<String, String> {
    if bytes.get(*at) != Some(&b'"') {
        return Err(format!("expected '\"' at byte {at}"));
    }
    *at += 1;
    let mut text = String::new();
    loop {
        let byte = *bytes.get(*at).ok_or("unterminated string")?;
        *at += 1;
        match byte {
            b'"' => return Ok(text),
            b'\\' => {
                let escape = *bytes.get(*at).ok_or("truncated escape")?;
                *at += 1;
                match escape {
                    b'"' => text.push('"'),
                    b'\\' => text.push('\\'),
                    b'/' => text.push('/'),
                    b'b' => text.push('\u{8}'),
                    b'f' => text.push('\u{c}'),
                    b'n' => text.push('\n'),
                    b'r' => text.push('\r'),
                    b't' => text.push('\t'),
                    b'u' => {
                        let slice = bytes.get(*at..*at + 4).ok_or("truncated \\u escape")?;
                        let hex = std::str::from_utf8(slice).map_err(|_| "bad \\u escape")?;
                        let code = u16::from_str_radix(hex, 16).map_err(|_| "bad \\u escape")?;
                        *at += 4;
                        text.push(char::from_u32(code as u32).unwrap_or('\u{FFFD}'));
                    }
                    _ => return Err(format!("bad escape `\\{}`", escape as char)),
                }
            }
            _ => text.push(byte as char),
        }
    }
}

pub(crate) fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_manifest_shape_and_escapes() {
        let value = parse_json(
            r#"{"_comment":"a\\b\n","repos":[{"name":"x","url":"","branch":""}],"n":1,"ok":true}"#,
        )
        .unwrap();
        assert_eq!(value.get("_comment").unwrap().as_text(), Some("a\\b\n"));
        assert_eq!(value.get("repos").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(
            value.get("repos").unwrap().as_array().unwrap()[0]
                .get("name")
                .unwrap()
                .as_text(),
            Some("x")
        );
        assert_eq!(value.get("n"), Some(&Json::Other));
    }

    #[test]
    fn quote_round_trips_backslashes_and_quotes() {
        let original = "C:\\repos\\a \"quoted\"\n";
        let parsed = parse_json(&quote(original)).unwrap();
        assert_eq!(parsed.as_text(), Some(original));
    }
}
