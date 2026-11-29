//! A JSON reader small enough to justify itself.

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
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

    pub(crate) fn as_text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_number(&self) -> Option<f64> {
        match self {
            Json::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// Firefox writes ids both as strings (tab-group ids) and numbers.
    pub(crate) fn as_id(&self) -> Option<String> {
        match self {
            Json::Text(text) => Some(text.clone()),
            Json::Number(number) => Some(format!("{}", *number as i64)),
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
                    Some(_) => {
                        let key = json_string(bytes, at)?;
                        skip_space(bytes, at);
                        if bytes.get(*at) != Some(&b':') {
                            return Err(format!("expected ':' at byte {at}"));
                        }
                        *at += 1;
                        fields.push((key, json_value(bytes, at)?));
                    }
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
                    Some(_) => items.push(json_value(bytes, at)?),
                    None => return Err("unterminated array".into()),
                }
            }
        }
        Some(b'"') => Ok(Json::Text(json_string(bytes, at)?)),
        Some(b't') => {
            expect(bytes, at, b"true")?;
            Ok(Json::Bool(true))
        }
        Some(b'f') => {
            expect(bytes, at, b"false")?;
            Ok(Json::Bool(false))
        }
        Some(b'n') => {
            expect(bytes, at, b"null")?;
            Ok(Json::Null)
        }
        Some(_) => json_number(bytes, at),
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

fn json_number(bytes: &[u8], at: &mut usize) -> Result<Json, String> {
    let start = *at;
    while *at < bytes.len() && matches!(bytes[*at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
    {
        *at += 1;
    }
    let text = std::str::from_utf8(&bytes[start..*at]).map_err(|_| "bad number")?;
    text.parse::<f64>()
        .map(Json::Number)
        .map_err(|_| format!("bad number `{text}`"))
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
                        let code = json_hex4(bytes, at)?;
                        // Surrogate pairs arrive as two \u escapes.
                        let ch = if (0xD800..0xDC00).contains(&code) {
                            if bytes.get(*at) == Some(&b'\\') && bytes.get(*at + 1) == Some(&b'u') {
                                *at += 2;
                                let low = json_hex4(bytes, at)?;
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00))
                            } else {
                                0xFFFD
                            }
                        } else {
                            code as u32
                        };
                        text.push(char::from_u32(ch).unwrap_or('\u{FFFD}'));
                    }
                    _ => return Err(format!("bad escape `\\{}`", escape as char)),
                }
            }
            _ => text.push(byte as char),
        }
    }
}

fn json_hex4(bytes: &[u8], at: &mut usize) -> Result<u16, String> {
    let slice = bytes.get(*at..*at + 4).ok_or("truncated \\u escape")?;
    let text = std::str::from_utf8(slice).map_err(|_| "bad \\u escape")?;
    let code = u16::from_str_radix(text, 16).map_err(|_| format!("bad \\u escape `{text}`"))?;
    *at += 4;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_reader_parses_escapes_numbers_and_nesting() {
        let value = parse_json(r#"{"a":[1,2],"b":"x\u0041","c":true,"d":null}"#).unwrap();
        assert_eq!(value.get("a").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(value.get("b").unwrap().as_text(), Some("xA"));
        assert_eq!(value.get("c"), Some(&Json::Bool(true)));
        assert_eq!(value.get("d"), Some(&Json::Null));
    }
}
