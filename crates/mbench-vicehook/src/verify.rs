// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench vh verify --dll F` (PLAN-S6 §4): is `F` exactly the pinned
//! ViceHook build? Read-only, bytes only: the file is never loaded, mapped or
//! passed to the loader in any form (constraint 8, T11).
//!
//! Order (any failure refuses):
//! 1. S1 path validator (drive-letter path on a fixed volume; no `.`,
//!    trailing-dot or trailing-space component);
//! 2. no reparse / offline / recall entry on any component of the path;
//! 3. a regular file of the pinned size (metadata, before a byte is hashed);
//! 4. opened with the deny-write handle (`fsread::open_read_deny_write`),
//!    read into one buffer (at most size + 1 bytes), size re-checked;
//! 5. SHA-256 of that buffer equals the pin (`VH_HASH_MISMATCH`, exit 3);
//! 6. the same buffer parsed (SR9) under `catch_unwind` (SR7): PE32+, AMD64,
//!    `IMAGE_FILE_DLL`; required exports present; static imports within the
//!    pin, delay imports within the pin, no network client DLL
//!    (`VH_PE_UNEXPECTED`, exit 3). The PE checks are a second line behind
//!    the hash, so a future re-pin cannot silently add a network import.

use crate::pin::{hex, Pin, VH_COMMIT, VH_VERSION, NET_DLLS};
use mbench_detect::fsread::{self, ReadErr, ATTR_SKIP};
use mbench_detect::paths::validate_fixed_path;
use mbench_detect::pe::{self, IMAGE_FILE_DLL, MACHINE_AMD64, MAGIC_PE32_PLUS};
use mbench_detect::sys;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};

pub const VERIFY_SCHEMA: &str = "lbench-vh-verify/1";

/// Why a PE image failed the second-line checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", tag = "why", content = "name")]
pub enum PeWhy {
    Unparsable,
    NotPe32Plus,
    NotAmd64,
    NotDll,
    MissingExport(String),
    ImportNotPinned(String),
    DelayImportNotPinned(String),
    NetworkImport(String),
}

/// Why `verify` refused. Messages never contain the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VhRefuse {
    PathRejected,
    NotFound,
    /// A directory, reparse point (anywhere on the path), offline or recall entry.
    NotRegular,
    OpenFailed,
    /// Size or SHA-256 differs from the pin (`found` = the file's SHA-256 when it was hashed).
    HashMismatch { size_differs: bool, found: Option<String> },
    PeUnexpected(PeWhy),
}

impl VhRefuse {
    pub fn code(&self) -> &'static str {
        match self {
            VhRefuse::PathRejected => "VH_PATH_REJECTED",
            VhRefuse::NotFound => "VH_DLL_NOT_FOUND",
            VhRefuse::NotRegular => "VH_NOT_REGULAR",
            VhRefuse::OpenFailed => "VH_OPEN_FAILED",
            VhRefuse::HashMismatch { .. } => "VH_HASH_MISMATCH",
            VhRefuse::PeUnexpected(_) => "VH_PE_UNEXPECTED",
        }
    }

    /// 2 = bad input (path form, missing file); 3 = every verification refusal.
    pub fn exit(&self) -> u8 {
        match self {
            VhRefuse::PathRejected | VhRefuse::NotFound => 2,
            _ => 3,
        }
    }

    /// Plain-English sentence (no path, no user name).
    pub fn message(&self) -> String {
        match self {
            VhRefuse::PathRejected => "the DLL path must be an absolute path on a fixed local drive (no network, device, `.` or trailing-dot / trailing-space names)".into(),
            VhRefuse::NotFound => "the DLL does not exist".into(),
            VhRefuse::NotRegular => "the DLL is not a regular file, or its path goes through a junction, symbolic link or cloud placeholder".into(),
            VhRefuse::OpenFailed => "the DLL could not be opened read-only with writers denied (is another program writing it?)".into(),
            VhRefuse::HashMismatch { size_differs: true, .. } => "the file's size differs from the pinned ViceHook build".into(),
            VhRefuse::HashMismatch { found, .. } => format!("SHA-256 mismatch: expected {}, found {}", hex(&crate::pin::VH_DLL_SHA256), found.as_deref().unwrap_or("?")),
            VhRefuse::PeUnexpected(w) => format!("unexpected PE image: {}", why_text(w)),
        }
    }
}

fn why_text(w: &PeWhy) -> String {
    match w {
        PeWhy::Unparsable => "the PE headers or tables could not be parsed".into(),
        PeWhy::NotPe32Plus => "not a PE32+ image".into(),
        PeWhy::NotAmd64 => "not an AMD64 image".into(),
        PeWhy::NotDll => "not a DLL".into(),
        PeWhy::MissingExport(n) => format!("required export {n} is missing"),
        PeWhy::ImportNotPinned(n) => format!("import {n} is not in the pinned import set"),
        PeWhy::DelayImportNotPinned(n) => format!("delay-load import {n} is not in the pinned set"),
        PeWhy::NetworkImport(n) => format!("network client import {n}"),
    }
}

/// A file that matched the pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verified {
    pub version: &'static str,
    pub commit: &'static str,
    pub sha256: String,
    pub size: u64,
    /// Static imports, lowercase and sorted.
    pub imports: Vec<String>,
    pub delay_imports: Vec<String>,
}

/// DLL names are shown with anything but `[a-z0-9._-]` replaced by `?`
/// (at most 64 characters).
fn show(name: &str) -> String {
    name.chars().take(64).map(|c| c.to_ascii_lowercase()).map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '?' }).collect()
}

/// A network client DLL (R1-18 list), including any `api-ms-win-*` set
/// whose name holds `http`, `net` or `sock`.
pub fn is_network_dll(lower: &str) -> bool {
    NET_DLLS.contains(&lower) || (lower.starts_with("api-ms-win-") && ["http", "net", "sock"].iter().any(|k| lower.contains(k)))
}

/// Second-line PE checks over an image already held in memory (§4).
pub fn check_pe(b: &[u8], pin: &Pin) -> Result<(Vec<String>, Vec<String>), PeWhy> {
    let facts = pe::image_facts(b).map_err(|_| PeWhy::Unparsable)?;
    if facts.magic != MAGIC_PE32_PLUS {
        return Err(PeWhy::NotPe32Plus);
    }
    if facts.machine != MACHINE_AMD64 {
        return Err(PeWhy::NotAmd64);
    }
    if facts.characteristics & IMAGE_FILE_DLL == 0 {
        return Err(PeWhy::NotDll);
    }
    let lower = |v: Vec<String>| -> Vec<String> {
        let mut v: Vec<String> = v.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        v.sort();
        v.dedup();
        v
    };
    let imports = lower(pe::static_import_dlls(b).map_err(|_| PeWhy::Unparsable)?);
    let delay = lower(pe::delay_import_dlls(b).map_err(|_| PeWhy::Unparsable)?);
    for d in imports.iter().chain(&delay) {
        if is_network_dll(d) {
            return Err(PeWhy::NetworkImport(show(d)));
        }
    }
    if let Some(d) = imports.iter().find(|d| !pin.imports.contains(&d.as_str())) {
        return Err(PeWhy::ImportNotPinned(show(d)));
    }
    if let Some(d) = delay.iter().find(|d| !pin.delay_imports.contains(&d.as_str())) {
        return Err(PeWhy::DelayImportNotPinned(show(d)));
    }
    let exports = pe::export_names(b).map_err(|_| PeWhy::Unparsable)?;
    if let Some(e) = pin.exports.iter().find(|e| !exports.iter().any(|x| x == *e)) {
        return Err(PeWhy::MissingExport((*e).to_string()));
    }
    Ok((imports, delay))
}

/// Steps 1-2: path form and no reparse / offline / recall component.
pub fn check_path(path: &Path) -> Result<(), VhRefuse> {
    let s = path.to_str().ok_or(VhRefuse::PathRejected)?;
    validate_fixed_path(s, &mut sys::drive_is_fixed).map_err(|_| VhRefuse::PathRejected)?;
    if s.trim() != s {
        return Err(VhRefuse::PathRejected);
    }
    for c in s[3..].split(['\\', '/']) {
        if c.is_empty() || c == "." || c.ends_with('.') || c.ends_with(' ') {
            return Err(VhRefuse::PathRejected);
        }
    }
    let mut cur = PathBuf::new();
    for c in path.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match fsread::meta(&cur) {
            Some(m) if m.file_attributes() & ATTR_SKIP != 0 => return Err(VhRefuse::NotRegular),
            Some(_) => {}
            None => return Err(VhRefuse::NotFound),
        }
    }
    Ok(())
}

/// §4 against the real pin.
pub fn verify(path: &Path) -> Result<Verified, VhRefuse> {
    verify_with(path, &Pin::VICEHOOK)
}

/// §4 with an injected pin (tests).
pub fn verify_with(path: &Path, pin: &Pin) -> Result<Verified, VhRefuse> {
    check_path(path)?;
    // 3. regular file of the pinned size, before hashing.
    let m = fsread::meta(path).ok_or(VhRefuse::NotFound)?;
    if !m.is_file() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(VhRefuse::NotRegular);
    }
    if m.len() != pin.size {
        return Err(VhRefuse::HashMismatch { size_differs: true, found: None });
    }
    // 4. one deny-write handle, one buffer.
    let f = fsread::open_read_deny_write(path).map_err(|e| match e {
        ReadErr::Missing => VhRefuse::NotFound,
        ReadErr::NotRegular => VhRefuse::NotRegular,
        _ => VhRefuse::OpenFailed,
    })?;
    let mut buf = Vec::with_capacity(pin.size as usize);
    (&f).take(pin.size + 1).read_to_end(&mut buf).map_err(|_| VhRefuse::OpenFailed)?;
    if buf.len() as u64 != pin.size {
        return Err(VhRefuse::HashMismatch { size_differs: true, found: None });
    }
    // 5. hash of that buffer.
    let digest: [u8; 32] = Sha256::digest(&buf).into();
    if digest != pin.sha256 {
        return Err(VhRefuse::HashMismatch { size_differs: false, found: Some(hex(&digest)) });
    }
    // 6. PE checks on the same buffer, panic-contained.
    let (imports, delay_imports) = match catch_unwind(AssertUnwindSafe(|| check_pe(&buf, pin))) {
        Ok(r) => r.map_err(VhRefuse::PeUnexpected)?,
        Err(_) => return Err(VhRefuse::PeUnexpected(PeWhy::Unparsable)),
    };
    drop(f);
    Ok(Verified { version: VH_VERSION, commit: VH_COMMIT, sha256: hex(&digest), size: pin.size, imports, delay_imports })
}

/// SR3 privacy needle scan over binary bytes (R1-18): the mbench self-test
/// run over three text views of `b`: the bytes as UTF-8 (lossy) and as
/// UTF-16LE at both byte alignments. Hits carry the needle kind only.
pub fn privacy_scan(b: &[u8], needles: &mbench_core::privacy::Needles) -> Vec<mbench_core::privacy::PrivacyHit> {
    let mut views = vec![String::from_utf8_lossy(b).into_owned()];
    for start in [0usize, 1] {
        let units: Vec<u16> = b.get(start..).unwrap_or_default().as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        views.push(String::from_utf16_lossy(&units));
    }
    let mut hits = Vec::new();
    for v in views {
        for h in needles.self_test(v.as_bytes()) {
            if !hits.contains(&h) {
                hits.push(h);
            }
        }
    }
    hits
}

/// The shareable `--json` document (no path).
pub fn json(r: &Result<Verified, VhRefuse>) -> serde_json::Value {
    match r {
        Ok(v) => serde_json::json!({
            "schema": VERIFY_SCHEMA,
            "ok": true,
            "version": v.version,
            "commit": v.commit,
            "sha256": v.sha256,
            "size": v.size,
            "hash_ok": true,
            "imports_ok": true,
            "imports": v.imports,
            "delay_imports": v.delay_imports,
        }),
        Err(e) => {
            let mut d = serde_json::json!({ "schema": VERIFY_SCHEMA, "ok": false, "code": e.code(), "message": e.message() });
            if let VhRefuse::PeUnexpected(w) = e {
                d["pe"] = serde_json::json!(w);
            }
            d
        }
    }
}

/// The human line: "ViceHook 0.6.0, commit 61ea9b7, hash OK, imports OK".
pub fn human(v: &Verified) -> String {
    format!("ViceHook {}, commit {}, hash OK, imports OK\nsha256 {}\n", v.version, &v.commit[..7], v.sha256)
}
