//! Registry access for the PrtSc fix. This crate only depends on
//! `skoopub-core`, so the read/write goes through the Windows `reg` tool;
//! the parsing is pure and tested. See the handoff note for the equivalent
//! `skoopub-windows` FFI signatures.

use std::process::Command;

pub(crate) fn registry_dword(path: &str, name: &str) -> Option<u32> {
    let output = Command::new("reg")
        .args(["query", path, "/v", name])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_reg_dword(&String::from_utf8_lossy(&output.stdout), name)
}

pub(crate) fn set_registry_dword(path: &str, name: &str, value: u32) -> Result<(), String> {
    let value = value.to_string();
    let output = Command::new("reg")
        .args([
            "add",
            path,
            "/v",
            name,
            "/t",
            "REG_DWORD",
            "/d",
            &value,
            "/f",
        ])
        .output()
        .map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// `reg query` prints `name REG_DWORD 0x0`; anything else needs a write.
pub(crate) fn parse_reg_dword(output: &str, name: &str) -> Option<u32> {
    let line = output.lines().find(|line| {
        line.split_whitespace()
            .any(|part| part.eq_ignore_ascii_case(name))
    })?;
    let fields: Vec<&str> = line.split_whitespace().collect();
    let at = fields
        .iter()
        .position(|part| part.eq_ignore_ascii_case(name))?;
    if !fields
        .get(at + 1)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("REG_DWORD"))
    {
        return None;
    }
    let raw = fields.get(at + 2)?;
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"))?;
    u32::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_a_dword_zero() {
        let output = "HKEY_CURRENT_USER\\Control Panel\\Keyboard\r\n    PrintScreenKeyForSnippingEnabled    REG_DWORD    0x0\r\n";
        assert_eq!(
            parse_reg_dword(output, "PrintScreenKeyForSnippingEnabled"),
            Some(0)
        );
    }

    #[test]
    fn a_missing_or_wrongly_typed_value_needs_a_write() {
        let output = "HKEY_CURRENT_USER\\Control Panel\\Keyboard\n    PrintScreenKeyForSnippingEnabled    REG_SZ    0\n";
        assert_eq!(
            parse_reg_dword(output, "PrintScreenKeyForSnippingEnabled"),
            None
        );
        assert_eq!(
            parse_reg_dword("no matching key here", "PrintScreenKeyForSnippingEnabled"),
            None
        );
        let one = "    PrintScreenKeyForSnippingEnabled    REG_DWORD    0x1\n";
        assert_eq!(
            parse_reg_dword(one, "PrintScreenKeyForSnippingEnabled"),
            Some(1)
        );
    }
}
