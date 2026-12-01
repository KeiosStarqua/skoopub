//! Just enough JSON for `tailscale status --json` and `tailscale debug prefs`,
//! without a dependency. Helpers take the *inside* of an object (no braces).
//! shortcut: a string *value* containing `"key":` would be misread; neither
//! Tailscale response we parse uses that shape.

/// The inside of the first top-level object in `text`.
pub(crate) fn top_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start + 1..end])
}

/// The raw value of `key` in an object body, stopping at a sibling comma or the
/// object's closing brace. String values and nesting are respected.
fn value<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(found) = body[from..].find(&needle) {
        let after = from + found + needle.len();
        if let Some(rest) = body[after..].trim_start().strip_prefix(':') {
            let rest = rest.trim_start();
            let bytes = rest.as_bytes();
            let mut depth = 0i32;
            let mut in_string = false;
            let mut escaped = false;
            for (index, &byte) in bytes.iter().enumerate() {
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == b'"' {
                        in_string = false;
                    }
                    continue;
                }
                match byte {
                    b'"' => in_string = true,
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        if depth == 0 {
                            return Some(rest[..index].trim());
                        }
                        depth -= 1;
                    }
                    b',' if depth == 0 => return Some(rest[..index].trim()),
                    _ => {}
                }
            }
            return Some(rest.trim());
        }
        from = after;
    }
    None
}

pub(crate) fn string_field(body: &str, key: &str) -> Option<String> {
    let raw = value(body, key)?;
    Some(decode(raw.strip_prefix('"')?.strip_suffix('"')?))
}

pub(crate) fn bool_field(body: &str, key: &str) -> Option<bool> {
    match value(body, key)? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn object_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let raw = value(body, key)?;
    Some(raw.strip_prefix('{')?.strip_suffix('}')?)
}

pub(crate) fn array_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let raw = value(body, key)?;
    Some(raw.strip_prefix('[')?.strip_suffix(']')?)
}

/// Every string in an array body, in order.
pub(crate) fn array_strings(array_body: &str) -> Vec<String> {
    let bytes = array_body.as_bytes();
    let mut items = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut cursor = start;
        let mut escaped = false;
        while cursor < bytes.len() {
            if escaped {
                escaped = false;
            } else if bytes[cursor] == b'\\' {
                escaped = true;
            } else if bytes[cursor] == b'"' {
                break;
            }
            cursor += 1;
        }
        if cursor >= bytes.len() {
            break;
        }
        items.push(decode(&array_body[start..cursor]));
        index = cursor + 1;
    }
    items
}

fn decode(inner: &str) -> String {
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if let Some(decoded) = char::from_u32(code) {
                        out.push(decoded);
                    }
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_string_bool_object_and_array_fields() {
        let text = r#"{"BackendState":"Running","Self":{"Online":true},"AdvertiseTags":["tag:a","tag:b"],"note":"a \"quote\""}"#;
        let body = top_object(text).unwrap();
        assert_eq!(
            string_field(body, "BackendState").as_deref(),
            Some("Running")
        );
        assert_eq!(string_field(body, "note").as_deref(), Some("a \"quote\""));
        assert_eq!(
            bool_field(object_field(body, "Self").unwrap(), "Online"),
            Some(true)
        );
        assert_eq!(
            array_strings(array_field(body, "AdvertiseTags").unwrap()),
            vec!["tag:a".to_string(), "tag:b".to_string()]
        );
    }

    #[test]
    fn missing_and_null_values_are_none() {
        let body = top_object(r#"{"AdvertiseTags":null}"#).unwrap();
        assert!(array_field(body, "AdvertiseTags").is_none());
        assert!(string_field(body, "BackendState").is_none());
        assert!(top_object("no json here").is_none());
    }
}
