// SPDX-License-Identifier: GPL-3.0-or-later
//! `diagnostics.json` (`mbench-diagnostics/1`), V1-7a (PV17a-4): one source
//! per field. Only the DLL entries are present, and they come from the
//! compiled-in test-copy pins (input 3); no DLL file is read, so no version
//! and no StringFileInfo text is ever read. Every other field is `absent`.
//! Pin `source` text is never copied. No field holds a position, coordinate
//! or rotation (gate `v1_7_no_position_fields_in_outputs`).

use mbench_core::run2::{AbsentOnly, Attestation, HwDetail};
use mbench_core::{SafeSchema, SafeVersion, Sha256Hex};
use mbench_runtime::pins::rel_name_ok;
use mbench_runtime::TestCopyPins;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const DIAG_SCHEMA: &str = "mbench-diagnostics/1";

/// What `basis: pinned` means; the preview prints it.
pub const DLL_BASIS_TEXT: &str = "from the tool's compiled-in pins, not a read of your files";

/// A pinned relative `bin\` DLL name: `pins::rel_name_ok`, ASCII
/// `[A-Za-z0-9._-]` parts joined by `\`, at most 128 characters, and no part
/// that case-folds to `users`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SafeDllName(String);

impl SafeDllName {
    pub fn new(s: &str) -> Option<SafeDllName> {
        let ok = s.len() <= 128
            && rel_name_ok(s)
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'\\'))
            && s.split('\\').all(|p| !p.is_empty() && !p.eq_ignore_ascii_case("users"));
        ok.then(|| SafeDllName(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for SafeDllName {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SafeDllName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        SafeDllName::new(&s).ok_or_else(|| D::Error::custom("not a valid SafeDllName"))
    }
}

/// Where a DLL entry comes from: always the compiled-in pins in V1-7a.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DllBasis {
    #[serde(rename = "pinned")]
    Pinned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DllEntry {
    pub name: SafeDllName,
    pub sha256: Sha256Hex,
    /// No DLL file is read in V1-7a.
    pub version: AbsentOnly,
    pub basis: DllBasis,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostics {
    pub schema: SafeSchema,
    pub attestation: Attestation,
    pub tool_version: SafeVersion,
    /// The running mbench executable's SHA-256 (L1; self-reported).
    pub tool_sha256: Sha256Hex,
    pub hardware_detail: HwDetail,
    /// No detect file is in a run folder; the detect-derived fields travel
    /// in the bundle's run.json.
    pub detect_summary: AbsentOnly,
    /// Carried once, by the byte-exact evidence.json.
    pub meter_series: AbsentOnly,
    pub presentmon_frame_types: AbsentOnly,
    pub dll_entries: Vec<DllEntry>,
    /// No directory listing is made; nothing unpinned is ever observed.
    pub unpinned_dll_count: AbsentOnly,
    /// V1-7b (V1-4).
    pub gate_hits: AbsentOnly,
    /// V1-7b (V1-4).
    pub director_self_timing: AbsentOnly,
}

/// A pinned name that fails [`SafeDllName`] (`SUBMIT_DIAG_NAME`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadDllName;

/// PV17a-4: one entry for every manifest entry whose case-folded name ends in
/// `.dll`, sorted by folded name; a pure function of the pins.
pub fn dll_entries(p: &TestCopyPins) -> Result<Vec<DllEntry>, BadDllName> {
    let mut v: Vec<_> = p.manifest.iter().filter(|m| m.folded.ends_with(".dll")).collect();
    v.sort_by(|a, b| a.folded.cmp(&b.folded));
    v.into_iter()
        .map(|m| {
            Ok(DllEntry {
                name: SafeDllName::new(&m.name).ok_or(BadDllName)?,
                sha256: Sha256Hex::new(&m.sha256).ok_or(BadDllName)?,
                version: AbsentOnly::Absent,
                basis: DllBasis::Pinned,
            })
        })
        .collect()
}

pub fn diagnostics(pins: &TestCopyPins, tool_sha256: Sha256Hex, hardware_detail: HwDetail) -> Result<Diagnostics, BadDllName> {
    Ok(Diagnostics {
        schema: SafeSchema::new(DIAG_SCHEMA).expect("schema id"),
        attestation: Attestation::SelfReportedUnverified,
        tool_version: SafeVersion::new(env!("CARGO_PKG_VERSION")).expect("version"),
        tool_sha256,
        hardware_detail,
        detect_summary: AbsentOnly::Absent,
        meter_series: AbsentOnly::Absent,
        presentmon_frame_types: AbsentOnly::Absent,
        dll_entries: dll_entries(pins)?,
        unpinned_dll_count: AbsentOnly::Absent,
        gate_hits: AbsentOnly::Absent,
        director_self_timing: AbsentOnly::Absent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_name_rule() {
        for ok in ["a.dll", "sub\\B.dll", "D3D12_Optiscaler\\x-1_2.dll"] {
            assert!(SafeDllName::new(ok).is_some(), "{ok}");
        }
        for bad in ["Users\\x.dll", "users.dll\\USERS", "a/b.dll", "C:\\x.dll", "..\\x.dll", "a b.dll", "\\x.dll", "x.dll\\", "a\u{202e}.dll", &format!("{}.dll", "a".repeat(125))] {
            assert!(SafeDllName::new(bad).is_none(), "{bad:?}");
        }
    }
}
