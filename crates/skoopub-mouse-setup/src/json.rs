//! Just enough JSON to read the status/release responses we consume, without a
//! dependency. Helpers take the *inside* of an object (no surrounding braces).
#![allow(dead_code)] // the same small reader is copied into three crates

/// The inside of the first top-level object in `text`.
pub(crate) fn top_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = matching(text, start, b'{', b'}')?;
    Some(&text[start + 1..end])
}

/// The inside of the first top-level array in `text`.
pub(crate) fn top_array(text: &str) -> Option<&str> {
    let start = text.find('[')?;
    let end = matching(text, start, b'[', b']')?;
    Some(&text[start + 1..end])
}

fn matching(text: &str, start: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate().skip(start) {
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
            value if value == open => depth += 1,
            value if value == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The raw value of `key` in an object body, stopping at a sibling comma or the
/// object's closing brace. String values and nesting are respected.
/// shortcut: a string *value* containing `"key":` would be misread; none of the
/// APIs we parse use that shape.
fn value<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(found) = body[from..].find(&needle) {
        let after = from + found + needle.len();
        let colon = body[after..].trim_start();
        if colon.starts_with(':') {
            let start = after + (body[after..].len() - colon.len()) + 1;
            let rest = &body[start..];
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
                            return Some(&rest[..index]);
                        }
                        depth -= 1;
                    }
                    b',' if depth == 0 => return Some(&rest[..index]),
                    _ => {}
                }
            }
            return Some(rest);
        }
        from = after;
    }
    None
}

pub(crate) fn string_field(body: &str, key: &str) -> Option<String> {
    let raw = value(body, key)?.trim();
    Some(decode(raw.strip_prefix('"')?.strip_suffix('"')?))
}

pub(crate) fn bool_field(body: &str, key: &str) -> Option<bool> {
    match value(body, key)?.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn object_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let raw = value(body, key)?.trim();
    Some(raw.strip_prefix('{')?.strip_suffix('}')?)
}

pub(crate) fn array_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let raw = value(body, key)?.trim();
    Some(raw.strip_prefix('[')?.strip_suffix(']')?)
}

/// The inside of every object in an array body, in order.
pub(crate) fn object_items(array_body: &str) -> Vec<&str> {
    let bytes = array_body.as_bytes();
    let mut items = Vec::new();
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        if in_string {
            if escaped {
                escaped = false;
            } else if bytes[index] == b'\\' {
                escaped = true;
            } else if bytes[index] == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if bytes[index] == b'"' {
            in_string = true;
            index += 1;
        } else if bytes[index] == b'{' {
            let Some(end) = matching(array_body, index, b'{', b'}') else {
                break;
            };
            items.push(&array_body[index + 1..end]);
            index = end + 1;
        } else {
            index += 1;
        }
    }
    items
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
    fn reads_nested_objects_arrays_and_escapes() {
        let text = r#"{"BackendState":"Running","Peer":{"node-a":{"DNSName":"box.tail.example.","HostName":"box","TailscaleIPs":["100.1.2.3","fd7a::1"],"Online":true}},"note":"a \"quote\""}"#;
        let body = top_object(text).unwrap();
        assert_eq!(
            string_field(body, "BackendState").as_deref(),
            Some("Running")
        );
        assert_eq!(string_field(body, "note").as_deref(), Some("a \"quote\""));
        let peer_map = object_field(body, "Peer").unwrap();
        let items = object_items(peer_map);
        assert_eq!(items.len(), 1);
        let peer = items[0];
        assert_eq!(
            string_field(peer, "DNSName").as_deref(),
            Some("box.tail.example.")
        );
        assert_eq!(bool_field(peer, "Online"), Some(true));
        assert_eq!(
            array_strings(array_field(peer, "TailscaleIPs").unwrap()),
            vec!["100.1.2.3".to_string(), "fd7a::1".to_string()]
        );
    }

    #[test]
    fn reads_a_top_level_array_of_objects() {
        let text = r#"[{"tag_name":"mouse-v0.2.0","draft":false},{"tag_name":"mouse-v0.3.0","draft":true}]"#;
        let items = object_items(top_array(text).unwrap());
        assert_eq!(items.len(), 2);
        assert_eq!(
            string_field(items[0], "tag_name").as_deref(),
            Some("mouse-v0.2.0")
        );
        assert_eq!(bool_field(items[1], "draft"), Some(true));
    }
}
