//! Just enough JSON to read `komorebic state`: the pin watcher only needs
//! objects, arrays and strings, so numbers are validated but not kept.

#[derive(Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number,
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// Komorebi wraps every list in `{"elements": [...]}`.
    pub fn elements(&self) -> &[Json] {
        match self.get("elements") {
            Some(Json::Array(items)) => items,
            _ => &[],
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(text) => Some(text),
            _ => None,
        }
    }
}

pub fn parse(text: &str) -> Option<Json> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let value = read_value(bytes, &mut at)?;
    skip_space(bytes, &mut at);
    (at == bytes.len()).then_some(value)
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while matches!(
        bytes.get(*at),
        Some(b' ' | b'\t' | b'\n' | b'\r')
    ) {
        *at += 1;
    }
}

fn read_value(bytes: &[u8], at: &mut usize) -> Option<Json> {
    match *bytes.get(*at)? {
        b'{' => read_object(bytes, at),
        b'[' => read_array(bytes, at),
        b'"' => read_string(bytes, at).map(Json::Str),
        b't' => read_literal(bytes, at, "true").map(|()| Json::Bool(true)),
        b'f' => read_literal(bytes, at, "false").map(|()| Json::Bool(false)),
        b'n' => read_literal(bytes, at, "null").map(|()| Json::Null),
        _ => read_number(bytes, at).map(|()| Json::Number),
    }
}

fn read_object(bytes: &[u8], at: &mut usize) -> Option<Json> {
    *at += 1;
    skip_space(bytes, at);
    let mut fields = Vec::new();
    if bytes.get(*at) == Some(&b'}') {
        *at += 1;
        return Some(Json::Object(fields));
    }
    loop {
        skip_space(bytes, at);
        let key = read_string(bytes, at)?;
        skip_space(bytes, at);
        if bytes.get(*at) != Some(&b':') {
            return None;
        }
        *at += 1;
        skip_space(bytes, at);
        fields.push((key, read_value(bytes, at)?));
        skip_space(bytes, at);
        match *bytes.get(*at)? {
            b',' => *at += 1,
            b'}' => {
                *at += 1;
                return Some(Json::Object(fields));
            }
            _ => return None,
        }
    }
}

fn read_array(bytes: &[u8], at: &mut usize) -> Option<Json> {
    *at += 1;
    skip_space(bytes, at);
    let mut items = Vec::new();
    if bytes.get(*at) == Some(&b']') {
        *at += 1;
        return Some(Json::Array(items));
    }
    loop {
        skip_space(bytes, at);
        items.push(read_value(bytes, at)?);
        skip_space(bytes, at);
        match *bytes.get(*at)? {
            b',' => *at += 1,
            b']' => {
                *at += 1;
                return Some(Json::Array(items));
            }
            _ => return None,
        }
    }
}

fn read_string(bytes: &[u8], at: &mut usize) -> Option<String> {
    if bytes.get(*at) != Some(&b'"') {
        return None;
    }
    *at += 1;
    let mut text = String::new();
    loop {
        match *bytes.get(*at)? {
            b'"' => {
                *at += 1;
                return Some(text);
            }
            b'\\' => {
                *at += 1;
                let escaped = *bytes.get(*at)?;
                *at += 1;
                text.push(match escaped {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'u' => read_escape(bytes, at)?,
                    _ => return None,
                });
            }
            _ => {
                let start = *at;
                let width = match bytes[start] {
                    byte if byte < 0x80 => 1,
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF7 => 4,
                    _ => return None,
                };
                text.push_str(std::str::from_utf8(bytes.get(start..start + width)?).ok()?);
                *at += width;
            }
        }
    }
}

/// `\uXXXX`, joining a surrogate pair the way JSON requires.
fn read_escape(bytes: &[u8], at: &mut usize) -> Option<char> {
    let mut code = 0u32;
    for _ in 0..4 {
        let digit = (*bytes.get(*at)? as char).to_digit(16)?;
        code = code * 16 + digit;
        *at += 1;
    }
    if (0xD800..0xDC00).contains(&code) {
        if bytes.get(*at) != Some(&b'\\') || bytes.get(*at + 1) != Some(&b'u') {
            return None;
        }
        *at += 2;
        let mut low = 0u32;
        for _ in 0..4 {
            let digit = (*bytes.get(*at)? as char).to_digit(16)?;
            low = low * 16 + digit;
            *at += 1;
        }
        if !(0xDC00..0xE000).contains(&low) {
            return None;
        }
        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
    }
    char::from_u32(code)
}

fn read_number(bytes: &[u8], at: &mut usize) -> Option<()> {
    if bytes.get(*at) == Some(&b'-') {
        *at += 1;
    }
    let start = *at;
    while matches!(bytes.get(*at), Some(b'0'..=b'9')) {
        *at += 1;
    }
    if *at == start {
        return None;
    }
    if bytes[start] == b'0' && *at - start > 1 {
        return None; // JSON has no leading zeros
    }
    if bytes.get(*at) == Some(&b'.') {
        *at += 1;
        let start = *at;
        while matches!(bytes.get(*at), Some(b'0'..=b'9')) {
            *at += 1;
        }
        if *at == start {
            return None;
        }
    }
    if matches!(bytes.get(*at), Some(b'e' | b'E')) {
        *at += 1;
        if matches!(bytes.get(*at), Some(b'+' | b'-')) {
            *at += 1;
        }
        let start = *at;
        while matches!(bytes.get(*at), Some(b'0'..=b'9')) {
            *at += 1;
        }
        if *at == start {
            return None;
        }
    }
    Some(())
}

fn read_literal(bytes: &[u8], at: &mut usize, word: &str) -> Option<()> {
    if bytes.get(*at..*at + word.len())? == word.as_bytes() {
        *at += word.len();
        Some(())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_objects_arrays_and_escapes() {
        let value = parse(
            r#"{"name":"Terminal","windows":{"elements":[{"exe":"rio.exe","title":"a \"quoted\" \u00e9"},{"exe":"firefox.exe"}]},"n":-1.5e3,"ok":true,"nothing":null}"#,
        )
        .unwrap();

        let windows = value.get("windows").unwrap().elements();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].get("exe").unwrap().as_str(), Some("rio.exe"));
        assert_eq!(
            windows[0].get("title").unwrap().as_str(),
            Some("a \"quoted\" é")
        );
        assert_eq!(windows[1].get("exe").unwrap().as_str(), Some("firefox.exe"));
        assert_eq!(value.get("ok"), Some(&Json::Bool(true)));
        assert_eq!(value.get("nothing"), Some(&Json::Null));
        assert_eq!(value.get("n"), Some(&Json::Number));
        assert_eq!(value.get("missing"), None);
        assert_eq!(value.get("name").unwrap().elements(), &[] as &[Json]);
    }

    #[test]
    fn joins_surrogate_pairs() {
        let value = parse(r#""\ud83d\ude00""#).unwrap();
        assert_eq!(value.as_str(), Some("😀"));
    }

    #[test]
    fn rejects_broken_input() {
        for broken in [
            "",
            "{",
            "{\"a\":}",
            "[1,]",
            "{\"a\" 1}",
            "\"unterminated",
            "{} trailing",
            "01",
        ] {
            assert!(parse(broken).is_none(), "{broken:?} should not parse");
        }
    }
}
