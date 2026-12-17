// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-P (SECV1-2, SECV1-7, SECV1P): the compiled-in test-copy launch-trust
//! pins. The file `profiles/larp-testcopy-pins.json` is repo data, embedded
//! with `include_str!` and never read or written at run time. Re-pinning is
//! a user action: the main session commits a new capture (`mbench vh
//! pins-capture`, stdout only) as a reviewed change. There is no writable
//! trust file anywhere.
//!
//! The loader is typed (`deny_unknown_fields`) and validates: hex64 hashes,
//! relative `bin\` names (no `..`, `.`, empty, root, drive or ADS part),
//! unique case-folded names, a mutable list that holds only `OptiScaler.ini`,
//! `fakenvapi.ini` and exact `.log` names, and the cross-field rules (the
//! `larp_exe` pin equals the manifest's `larp.exe` entry; for the embedded
//! pins, the title pin starts with E2-5's `e95020b2`). There is no default and no fallback: a
//! malformed embedded file panics the one accessor and fails the tests.
//!
//! Until the user-confirmed capture is committed the file ships **empty**
//! (no manifest entry, no hash); the arm gate refuses empty pins first
//! (`PINS_EMPTY`), so every armed path fails closed (PV11-3 style).

use serde::Deserialize;

pub const PINS_SCHEMA: &str = "lbench-testcopy-pins/1";

/// The pins as embedded in the binary.
pub const LARP_TESTCOPY_PINS_JSON: &str = include_str!("../profiles/larp-testcopy-pins.json");

/// E2-5: the first 8 hex digits of the pinned title exe's SHA-256.
pub const TITLE_SHA256_PREFIX: &str = "e95020b2";

/// The two INI files clause (f) pins whole-file (and that (d) skips).
pub const OPTISCALER_INI: &str = "OptiScaler.ini";
pub const FAKENVAPI_INI: &str = "fakenvapi.ini";

/// PLAN-V1 V1-1G (G-A1, SECV1G-5): the (section, key) lines of
/// `OptiScaler.ini` whose value bytes the arm `sweep` clause (f) masks.
/// Compiled in, never read from the pins file. Source: PV11-2 entry 0.0
/// (`[Upscalers] Dx12Upscaler`, the only OptiScaler allowlist entry). A test
/// in `mbench-sweep` asserts set equality with the allowlist table's file-0
/// entries; adding a key is a plan change back to the security reviewer.
pub const OPTISCALER_SWEEP_MASK: &[(&str, &str)] = &[("Upscalers", "Dx12Upscaler")];

/// SECV1G-1: per [`OPTISCALER_SWEEP_MASK`] entry, its closed value domain
/// (PV11-2 entry 0.0; equal to the allowlist table's domain, tested).
pub const OPTISCALER_SWEEP_MASK_DOMAIN: &[&[&str]] = &[&["fsr31", "xess", "fsr22"]];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HashPin {
    sha256: String,
    source: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestPin {
    name: String,
    sha256: String,
    source: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MutablePin {
    name: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinsFile {
    schema: String,
    source: String,
    larp_exe: Option<HashPin>,
    title_exe: Option<HashPin>,
    optiscaler_ini: Option<HashPin>,
    fakenvapi_ini: Option<HashPin>,
    /// V1-1G: the arm `sweep` masked `OptiScaler.ini` pin (optional; absent
    /// means arm `sweep` fails (f) `SWEEP_MASK_UNPINNED`).
    optiscaler_ini_sweep_masked: Option<HashPin>,
    manifest: Vec<ManifestPin>,
    mutable: Vec<MutablePin>,
}

/// One pinned `bin\` file: its relative name as captured, the case-folded
/// key, and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedFile {
    pub name: String,
    pub folded: String,
    pub sha256: String,
}

/// The validated pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCopyPins {
    /// Every pinned regular file under `bin\` (relative to `bin\`).
    pub manifest: Vec<PinnedFile>,
    /// Case-folded exact relative names (under `bin\`) that (d) skips.
    pub mutable: Vec<String>,
    pub larp_exe: Option<String>,
    pub title_exe: Option<String>,
    pub optiscaler_ini: Option<String>,
    pub fakenvapi_ini: Option<String>,
    /// V1-1G: SHA-256 of the masked `OptiScaler.ini` (compared for arm
    /// `sweep` only).
    pub optiscaler_ini_sweep_masked: Option<String>,
}

/// Why a pins document was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinsError {
    /// Not JSON of the schema (unknown field, wrong type, …).
    Parse(String),
    /// A field is malformed (bad hex, bad name, duplicate, …).
    Invalid(String),
    /// The cross-field rules do not hold.
    Inconsistent(String),
}

impl PinsError {
    pub fn code(&self) -> &'static str {
        match self {
            PinsError::Parse(_) => "PINS_PARSE",
            PinsError::Invalid(_) => "PINS_INVALID",
            PinsError::Inconsistent(_) => "PINS_INCONSISTENT",
        }
    }
}

/// Fold a name for comparison (ordinal case-insensitive).
pub fn fold(name: &str) -> String {
    name.to_lowercase()
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A relative name under `bin\`: `\`-separated, every part non-empty, not
/// `.`/`..`, no trailing dot or space, no `/`, `:` (drive or ADS) or other
/// reserved character, no control character.
pub fn rel_name_ok(s: &str) -> bool {
    if s.is_empty() || s.len() > 512 {
        return false;
    }
    if s.chars().any(|c| c.is_control() || matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return false;
    }
    s.split('\\').all(|p| !(p.is_empty() || p == "." || p == ".." || p.ends_with('.') || p.ends_with(' ')))
}

fn hash(at: &str, h: &Option<HashPin>) -> Result<Option<String>, PinsError> {
    match h {
        None => Ok(None),
        Some(p) if hex64(&p.sha256) && !p.source.trim().is_empty() => Ok(Some(p.sha256.clone())),
        Some(_) => Err(PinsError::Invalid(format!("{at}: sha256 must be 64 lower-case hex digits with a source"))),
    }
}

impl TestCopyPins {
    /// Parse and validate a pins document.
    pub fn parse(json: &str) -> Result<TestCopyPins, PinsError> {
        let f: PinsFile = serde_json::from_str(json).map_err(|e| PinsError::Parse(e.to_string()))?;
        if f.schema != PINS_SCHEMA || f.source.trim().is_empty() {
            return Err(PinsError::Invalid("schema or source".into()));
        }
        let mut manifest = Vec::new();
        for m in &f.manifest {
            if !rel_name_ok(&m.name) || !hex64(&m.sha256) || m.source.trim().is_empty() {
                return Err(PinsError::Invalid(format!("manifest entry {:?}", m.name)));
            }
            let folded = fold(&m.name);
            if manifest.iter().any(|x: &PinnedFile| x.folded == folded) {
                return Err(PinsError::Invalid(format!("duplicate manifest name {:?}", m.name)));
            }
            manifest.push(PinnedFile { name: m.name.clone(), folded, sha256: m.sha256.clone() });
        }
        let mut mutable: Vec<String> = Vec::new();
        for m in &f.mutable {
            let folded = fold(&m.name);
            let allowed = folded == fold(OPTISCALER_INI) || folded == fold(FAKENVAPI_INI) || folded.ends_with(".log");
            if !rel_name_ok(&m.name) || !allowed || m.reason.trim().is_empty() {
                return Err(PinsError::Invalid(format!("mutable entry {:?}: only OptiScaler.ini, fakenvapi.ini and exact .log names, each with a reason", m.name)));
            }
            if mutable.contains(&folded) || manifest.iter().any(|x| x.folded == folded) {
                return Err(PinsError::Invalid(format!("duplicate mutable name {:?}", m.name)));
            }
            mutable.push(folded);
        }
        let pins = TestCopyPins {
            manifest,
            mutable,
            larp_exe: hash("larp_exe", &f.larp_exe)?,
            title_exe: hash("title_exe", &f.title_exe)?,
            optiscaler_ini: hash("optiscaler_ini", &f.optiscaler_ini)?,
            fakenvapi_ini: hash("fakenvapi_ini", &f.fakenvapi_ini)?,
            optiscaler_ini_sweep_masked: hash("optiscaler_ini_sweep_masked", &f.optiscaler_ini_sweep_masked)?,
        };
        if pins.is_empty() {
            return Ok(pins);
        }
        // Non-empty: every pin present, larp_exe == the manifest's larp.exe,
        // the title pin carries the E2-5 prefix.
        let (Some(le), Some(_), Some(_), Some(_)) = (&pins.larp_exe, &pins.title_exe, &pins.optiscaler_ini, &pins.fakenvapi_ini) else {
            return Err(PinsError::Inconsistent("non-empty pins need larp_exe, title_exe, optiscaler_ini and fakenvapi_ini".into()));
        };
        let exe = larp_exe_folded();
        match pins.manifest.iter().find(|m| m.folded == exe) {
            Some(m) if &m.sha256 == le => {}
            Some(_) => return Err(PinsError::Inconsistent("larp_exe differs from the manifest's larp.exe entry".into())),
            None => return Err(PinsError::Inconsistent("no larp.exe manifest entry".into())),
        }
        Ok(pins)
    }

    /// [`parse`](Self::parse) plus the E2-5 rule for the **embedded** pins:
    /// once non-empty, the title pin starts with [`TITLE_SHA256_PREFIX`].
    /// (Fixture pins in tests use `parse`, since a fixture title exe cannot
    /// carry the real title's hash.)
    pub fn parse_embedded(json: &str) -> Result<TestCopyPins, PinsError> {
        let pins = Self::parse(json)?;
        if !pins.is_empty() && !pins.title_exe.as_deref().is_some_and(|t| t.starts_with(TITLE_SHA256_PREFIX)) {
            return Err(PinsError::Inconsistent(format!("the title pin does not start with {TITLE_SHA256_PREFIX} (E2-5)")));
        }
        Ok(pins)
    }

    /// No manifest entry and no hash: the shipped state before the capture.
    pub fn is_empty(&self) -> bool {
        self.manifest.is_empty() && self.larp_exe.is_none() && self.title_exe.is_none() && self.optiscaler_ini.is_none() && self.fakenvapi_ini.is_none() && self.optiscaler_ini_sweep_masked.is_none()
    }

    /// The pinned entry for a case-folded relative name.
    pub fn get(&self, folded: &str) -> Option<&PinnedFile> {
        self.manifest.iter().find(|m| m.folded == folded)
    }
}

/// The runtime exe's manifest key (`bin\` relative, folded), from the
/// profile's `exe_names` role.
pub fn larp_exe_folded() -> String {
    fold(crate::larp().exe_names[0].as_str())
}

/// The one accessor of the embedded test-copy pins. It parses and validates
/// the embedded document on each call (small; no cache, so the profile's
/// `LazyLock` stays the crate's only one) and panics if it is malformed:
/// there is no default and no fallback.
pub fn larp_testcopy_pins() -> TestCopyPins {
    TestCopyPins::parse_embedded(LARP_TESTCOPY_PINS_JSON).expect("the embedded test-copy pins must parse and validate")
}
