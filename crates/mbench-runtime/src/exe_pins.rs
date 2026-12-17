// SPDX-License-Identifier: GPL-3.0-or-later
//! T3: the allow-list of runtime exes a run may start. A runtime is allowed
//! when its exe SHA-256 is pinned in `profiles/runtime-exe-pins.json`, or when
//! the user passes `--allow-unpinned` (recorded in the run record).
//! `tools/run-test.ps1` reads the same file and decides again on its own.

use serde::Deserialize;

/// The pins document as embedded in the binary.
pub const RUNTIME_EXE_PINS_JSON: &str = include_str!("../profiles/runtime-exe-pins.json");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExePin {
    pub id: String,
    pub label: String,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct Doc {
    schema: String,
    pins: Vec<ExePin>,
}

/// The embedded pins (empty when the document is damaged: nothing is pinned, fail closed).
pub fn pins() -> Vec<ExePin> {
    parse(RUNTIME_EXE_PINS_JSON)
}

pub fn parse(json: &str) -> Vec<ExePin> {
    match serde_json::from_str::<Doc>(json) {
        Ok(d) if d.schema == "mbench-runtime-exe-pins/1" => d.pins.into_iter().filter(|p| p.sha256.len() == 64 && p.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).collect(),
        _ => Vec::new(),
    }
}

/// What the allow-list says about one runtime exe hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExeVerdict {
    /// The hash is pinned (the pin's id and label).
    Pinned { id: String, label: String },
    /// Not pinned, allowed because the user passed `--allow-unpinned`.
    UnpinnedAllowed,
    /// Not pinned and not allowed.
    Refused,
}

pub fn decide(pins: &[ExePin], sha256: &str, allow_unpinned: bool) -> ExeVerdict {
    let s = sha256.to_ascii_lowercase();
    match pins.iter().find(|p| p.sha256 == s) {
        Some(p) => ExeVerdict::Pinned { id: p.id.clone(), label: p.label.clone() },
        None if allow_unpinned => ExeVerdict::UnpinnedAllowed,
        None => ExeVerdict::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_pins_hold_larpcity_and_vodka() {
        let p = pins();
        assert!(p.iter().any(|x| x.id == "larpcity" && x.sha256 == "3a8cd33b357541fffb2439e2cd5fe3ba1356b9516d1e7be224f5bebe9f257a1f"));
        assert!(p.iter().any(|x| x.id == "vodka" && x.sha256.starts_with("b5d150e3")));
    }

    #[test]
    fn decide_pinned_unpinned_refused() {
        let p = pins();
        let v = &p.iter().find(|x| x.id == "vodka").unwrap().sha256;
        assert!(matches!(decide(&p, v, false), ExeVerdict::Pinned { .. }));
        assert!(matches!(decide(&p, &v.to_ascii_uppercase(), false), ExeVerdict::Pinned { .. }));
        assert_eq!(decide(&p, &"0".repeat(64), false), ExeVerdict::Refused);
        assert_eq!(decide(&p, &"0".repeat(64), true), ExeVerdict::UnpinnedAllowed);
        assert_eq!(decide(&[], v, false), ExeVerdict::Refused);
    }

    /// S-RUN rule 7 parity: tools/run-test.ps1 reads this same file in one read capped at 64 KiB and
    /// calls the whole list DAMAGED on any malformed entry (where `parse` here only drops it), so the
    /// shipped file must be within the cap, keep its schema and have every entry well-formed.
    #[test]
    fn shipped_document_passes_the_tool_side_strict_read() {
        assert!(RUNTIME_EXE_PINS_JSON.len() <= 65536);
        let raw: serde_json::Value = serde_json::from_str(RUNTIME_EXE_PINS_JSON).unwrap();
        assert_eq!(raw["schema"], "mbench-runtime-exe-pins/1");
        let rows = raw["pins"].as_array().expect("pins is an array");
        assert!(!rows.is_empty());
        for r in rows {
            assert!(r["id"].is_string() && r["label"].is_string(), "{r}");
            let s = r["sha256"].as_str().expect("sha256 is a string");
            assert!(s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{s}");
        }
        assert_eq!(parse(RUNTIME_EXE_PINS_JSON).len(), rows.len(), "no entry is dropped");
    }

    #[test]
    fn damaged_document_pins_nothing() {
        assert!(parse("{").is_empty());
        assert!(parse(r#"{"schema":"x","pins":[]}"#).is_empty());
        assert!(parse(r#"{"schema":"mbench-runtime-exe-pins/1","pins":[{"id":"a","label":"b","sha256":"zz"}]}"#).is_empty());
    }
}
