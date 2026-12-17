// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks on the parsed TOML tree, before any typed deserialisation
//! (SECV13-8 depth, SECV13-10 raw ids, R1 coordinates, float precision).

use crate::error::{err, Code, PackErr};
use toml::{Table, Value};

/// Deepest allowed nesting: the root table counts as 1 (SECV13-8).
pub const MAX_DEPTH: usize = 16;

/// Keys whose value names a manifest list entry (never a number).
const NAME_KEYS: [&str; 3] = ["action", "model", "weather"];
/// Keys that hold coordinates; allowed only in `anchors.toml` and `paths/*.toml`.
const COORD_KEYS: [&str; 8] = ["pos", "position", "coords", "xyz", "rot_deg", "from", "to", "offset"];

/// Parse one pack file: UTF-8, then the `toml` crate (built-in recursion
/// limit; `unbounded` is never enabled), then the depth walk.
pub fn parse(rel: &str, bytes: &[u8]) -> Result<Table, PackErr> {
    let text = std::str::from_utf8(bytes).map_err(|_| PackErr::new(Code::TomlParse, format!("{rel}: not UTF-8")))?;
    let t: Table = toml::from_str(text).map_err(|e| PackErr::new(Code::TomlParse, format!("{rel}: {}", e.message())))?;
    for (k, v) in &t {
        if depth_over(v, 2) {
            return err(Code::TomlDepth, format!("{rel}: {k}: nesting deeper than {MAX_DEPTH}"));
        }
    }
    raw_ids(rel, &t)?;
    floats(rel, &t)?;
    Ok(t)
}

/// True when `v` (at depth `d`) or anything below it is deeper than `MAX_DEPTH`.
fn depth_over(v: &Value, d: usize) -> bool {
    // Iterative, so a deep tree cannot overflow our own stack.
    let mut stack = vec![(v, d)];
    while let Some((v, d)) = stack.pop() {
        match v {
            Value::Table(t) => {
                if d > MAX_DEPTH {
                    return true;
                }
                stack.extend(t.values().map(|x| (x, d + 1)));
            }
            Value::Array(a) => {
                if d > MAX_DEPTH {
                    return true;
                }
                stack.extend(a.iter().map(|x| (x, d + 1)));
            }
            _ => {}
        }
    }
    false
}

fn each<'a>(t: &'a Table, f: &mut dyn FnMut(&str, &'a Value) -> Result<(), PackErr>) -> Result<(), PackErr> {
    let mut stack: Vec<(&str, &Value)> = t.iter().map(|(k, v)| (k.as_str(), v)).collect();
    while let Some((k, v)) = stack.pop() {
        f(k, v)?;
        match v {
            Value::Table(t) => stack.extend(t.iter().map(|(k, v)| (k.as_str(), v))),
            Value::Array(a) => stack.extend(a.iter().map(|x| (k, x))),
            _ => {}
        }
    }
    Ok(())
}

fn numeric_text(s: &str) -> bool {
    let s = s.trim();
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"));
    match hex {
        Some(h) => !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()),
        None => !s.is_empty() && s.trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) && s != "-",
    }
}

/// `0x` followed by 8 or more hex digits anywhere in a string.
fn has_hex_id(s: &str) -> bool {
    let b = s.as_bytes();
    (0..b.len().saturating_sub(1)).any(|i| b[i] == b'0' && (b[i + 1] == b'x' || b[i + 1] == b'X') && b[i + 2..].iter().take_while(|c| c.is_ascii_hexdigit()).count() >= 8)
}

/// SECV13-10: no native id, model hash or enum value given as a number.
fn raw_ids(rel: &str, t: &Table) -> Result<(), PackErr> {
    each(t, &mut |k, v| {
        let named = NAME_KEYS.contains(&k);
        match v {
            Value::Integer(_) | Value::Float(_) if named => err(Code::RawId, format!("{rel}: {k}: a number where a name is expected")),
            Value::String(s) if named && numeric_text(s) => err(Code::RawId, format!("{rel}: {k}: a numeric id where a name is expected")),
            Value::String(s) if has_hex_id(s) => err(Code::RawId, format!("{rel}: {k}: hex id in a string")),
            _ => Ok(()),
        }
    })
}

/// Floats are finite and have at most 3 decimals (canonical JSON, R12 §7.1).
fn floats(rel: &str, t: &Table) -> Result<(), PackErr> {
    each(t, &mut |k, v| match v {
        Value::Float(f) if !f.is_finite() => err(Code::Schema, format!("{rel}: {k}: not a finite number")),
        Value::Float(f) if (f * 1000.0).round() / 1000.0 != *f => err(Code::Schema, format!("{rel}: {k}: more than 3 decimals")),
        _ => Ok(()),
    })
}

/// R1 / E5: `pack.toml` carries no coordinates: no coordinate key and no
/// array of 2 or more numbers.
pub fn no_coords(rel: &str, t: &Table) -> Result<(), PackErr> {
    each(t, &mut |k, v| {
        if COORD_KEYS.contains(&k) {
            return err(Code::PackCoords, format!("{rel}: {k}: coordinates belong in anchors.toml or paths/*.toml"));
        }
        if let Value::Array(a) = v {
            if a.len() >= 2 && a.iter().all(|x| matches!(x, Value::Integer(_) | Value::Float(_))) {
                return err(Code::PackCoords, format!("{rel}: {k}: numeric tuple outside anchors.toml or paths/*.toml"));
            }
        }
        Ok(())
    })
}

/// Typed deserialisation of a checked tree, with `deny_unknown_fields`
/// errors named `UNKNOWN_KEY`.
pub fn typed<T: serde::de::DeserializeOwned>(rel: &str, t: Table) -> Result<T, PackErr> {
    Value::Table(t).try_into::<T>().map_err(|e| {
        let m = e.message().to_string();
        let code = if m.contains("unknown field") { Code::UnknownKey } else { Code::Schema };
        PackErr::new(code, format!("{rel}: {m}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_numeric() {
        assert!(has_hex_id("x 0x6256DACF8290A709"));
        assert!(!has_hex_id("0x12"));
        assert!(numeric_text("123") && numeric_text("0x1F") && numeric_text("-5"));
        assert!(!numeric_text("explosion") && !numeric_text("-"));
    }
}
