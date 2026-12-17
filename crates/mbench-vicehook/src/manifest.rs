// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-P clause (d) (SECV1P-3, -7, -12): the whole-`bin\` manifest walk, the
//! test-root top-level check, by-handle hashing, and the read-only pins
//! capture (`mbench vh pins-capture`, stdout only, SECV1P-13).
//!
//! Walk rules: every entry under `bin\`, recursively. Caps
//! [`MANIFEST_MAX_FILES`] and [`MANIFEST_MAX_DEPTH`] (separate from
//! `state::MAX_ENTRIES`); hitting either is `MANIFEST_TRUNCATED`. A reparse
//! point, an offline or recall entry, a non-regular entry, or a folder named
//! like a loadable file (`x.dll`) is `MANIFEST_NOT_PLAIN` and is refused,
//! never skipped or followed. Names are compared ordinal case-insensitively;
//! two entries equal under case folding are `MANIFEST_CASE_DUP`. Nothing is
//! opened for write; files are hashed through a read-only, deny-write
//! handle opened without following a reparse point.

use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_runtime::pins::{fold, larp_exe_folded, FAKENVAPI_INI, OPTISCALER_INI, PINS_SCHEMA};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const MANIFEST_MAX_FILES: usize = 4096;
pub const MANIFEST_MAX_DEPTH: usize = 8;

/// The walk caps (tests may lower them; the gate uses the constants).
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub max_files: usize,
    pub max_depth: usize,
}

pub const CAPS: Caps = Caps { max_files: MANIFEST_MAX_FILES, max_depth: MANIFEST_MAX_DEPTH };

/// One regular file found under `bin\`.
#[derive(Debug, Clone)]
pub struct WalkFile {
    /// Relative to `bin\`, `\`-separated, as found on disk.
    pub name: String,
    pub folded: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Walk {
    pub files: Vec<WalkFile>,
    /// `MANIFEST_TRUNCATED`, `MANIFEST_NOT_PLAIN`, `MANIFEST_CASE_DUP`,
    /// `MANIFEST_UNREADABLE`, `ROOT_LOADABLE`, `ROOT_REPARSE` (each once).
    pub codes: Vec<&'static str>,
    /// Relative names behind the codes (private).
    pub bad_names: Vec<String>,
}

impl Walk {
    fn code(&mut self, c: &'static str, name: String) {
        if !self.codes.contains(&c) {
            self.codes.push(c);
        }
        self.bad_names.push(name);
    }
}

fn loadable_name(lower: &str) -> bool {
    lower.ends_with(".dll") || lower.ends_with(".asi") || lower.ends_with(".exe")
}

/// Case-duplicate check over relative names (folded): the names that
/// collide with an earlier one.
pub fn case_dups<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut dups = Vec::new();
    for n in names {
        let f = fold(n);
        if seen.contains(&f) {
            dups.push(n.to_string());
        } else {
            seen.push(f);
        }
    }
    dups
}

/// Walk `<root>\bin` with the gate's caps.
pub fn walk_bin(root: &Path) -> Walk {
    walk_bin_with(root, CAPS)
}

/// Walk `<root>\bin` with explicit caps, then check `<root>`'s top level.
pub fn walk_bin_with(root: &Path, caps: Caps) -> Walk {
    let mut w = Walk::default();
    let bin = root.join("bin");
    match fsread::meta(&bin) {
        Some(m) if m.is_dir() && m.file_attributes() & ATTR_SKIP == 0 => walk_dir(&bin, "", 0, caps, &mut w),
        _ => w.code("MANIFEST_NOT_PLAIN", "bin".into()),
    }
    let all: Vec<String> = w.files.iter().map(|f| f.name.clone()).collect();
    for d in case_dups(all.iter().map(String::as_str)) {
        w.code("MANIFEST_CASE_DUP", d);
    }
    root_top_level(root, &mut w);
    w
}

fn walk_dir(dir: &Path, rel: &str, depth: usize, caps: Caps, w: &mut Walk) {
    if w.codes.contains(&"MANIFEST_TRUNCATED") {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        w.code("MANIFEST_UNREADABLE", rel.to_string());
        return;
    };
    let mut names_here: Vec<String> = Vec::new();
    for e in rd {
        let Ok(e) = e else {
            w.code("MANIFEST_UNREADABLE", rel.to_string());
            continue;
        };
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}\\{name}") };
        names_here.push(name.clone());
        let p = e.path();
        match fsread::meta(&p) {
            Some(m) if m.file_attributes() & ATTR_SKIP != 0 => w.code("MANIFEST_NOT_PLAIN", r),
            Some(m) if m.is_dir() => {
                if loadable_name(&fold(&name)) {
                    w.code("MANIFEST_NOT_PLAIN", r);
                } else if depth + 1 > caps.max_depth {
                    w.code("MANIFEST_TRUNCATED", r);
                    return;
                } else {
                    walk_dir(&p, &r, depth + 1, caps, w);
                }
            }
            Some(m) if m.is_file() => {
                if w.files.len() >= caps.max_files {
                    w.code("MANIFEST_TRUNCATED", r);
                    return;
                }
                w.files.push(WalkFile { folded: fold(&r), name: r, path: p });
            }
            _ => w.code("MANIFEST_NOT_PLAIN", r),
        }
        if w.codes.contains(&"MANIFEST_TRUNCATED") {
            return;
        }
    }
    // Folders count too: `fsr` and `FSR` side by side are a case duplicate.
    for d in case_dups(names_here.iter().map(String::as_str)) {
        let r = if rel.is_empty() { d } else { format!("{rel}\\{d}") };
        w.code("MANIFEST_CASE_DUP", r);
    }
}

/// SECV1P-12: `<root>\` holds no regular `*.dll`/`*.asi`/`*.exe` file and no
/// reparse entry.
fn root_top_level(root: &Path, w: &mut Walk) {
    let Ok(rd) = std::fs::read_dir(root) else {
        w.code("MANIFEST_UNREADABLE", String::new());
        return;
    };
    for (i, e) in rd.enumerate() {
        if i >= MANIFEST_MAX_FILES {
            w.code("MANIFEST_TRUNCATED", String::new());
            return;
        }
        let Ok(e) = e else {
            w.code("MANIFEST_UNREADABLE", String::new());
            continue;
        };
        let name = e.file_name().to_string_lossy().into_owned();
        match fsread::meta(&e.path()) {
            Some(m) if m.file_attributes() & ATTR_SKIP != 0 => w.code("ROOT_REPARSE", format!("<root>\\{name}")),
            Some(m) if m.is_file() && loadable_name(&fold(&name)) => w.code("ROOT_LOADABLE", format!("<root>\\{name}")),
            Some(_) => {}
            None => w.code("MANIFEST_UNREADABLE", format!("<root>\\{name}")),
        }
    }
}

/// SHA-256 of a plain file through a read-only, deny-write handle opened
/// without following a reparse point (`None` when it cannot be opened as a
/// plain regular file or read).
pub fn sha256_handle(p: &Path) -> Option<String> {
    let mut f = fsread::open_read_deny_write(p).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(fsread::hex(&h.finalize()))
}

/// The bytes of a plain file through the same read-only, deny-write,
/// no-reparse handle as [`sha256_handle`] (`None` when it cannot be opened
/// or read, or is larger than `cap`). V1-1G (SECV1G-6): one read, one
/// buffer; callers hash and parse that buffer.
pub fn read_handle(p: &Path, cap: u64) -> Option<Vec<u8>> {
    let f = fsread::open_read_deny_write(p).ok()?;
    let mut v = Vec::new();
    f.take(cap + 1).read_to_end(&mut v).ok()?;
    if v.len() as u64 > cap {
        return None;
    }
    Some(v)
}

/// Why `pins-capture` printed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureErr {
    /// The walk or the root check found something (codes).
    Walk(Vec<&'static str>),
    /// A file could not be hashed, or a required file is missing.
    Unhashable(&'static str),
    /// The candidate does not pass the pins loader.
    Invalid(String),
    /// V1-1G (SECV1G-1): `OptiScaler.ini` fails the masked-form checks (the
    /// code: `INI_UNSAFE_BYTES`, `INI_AMBIGUOUS`, `INI_KEY_MISSING`,
    /// `SWEEP_MASK_VALUE`).
    Ini(&'static str),
}

impl CaptureErr {
    pub fn code(&self) -> &'static str {
        match self {
            CaptureErr::Walk(_) => "VH_CAPTURE_WALK",
            CaptureErr::Unhashable(_) => "VH_CAPTURE_UNHASHABLE",
            CaptureErr::Invalid(_) => "VH_CAPTURE_INVALID",
            CaptureErr::Ini(c) => c,
        }
    }
}

/// The candidate pins document for `root` (SECV1P-13). Read-only: returns
/// the JSON text; the caller prints it. `title` is the title exe path the
/// state check validated. The mutable list is the two INI files plus every
/// `.log` file found (exact relative names, each with a reason); the main
/// session reviews it before committing.
pub fn capture(root: &Path, title: Option<&Path>) -> Result<String, CaptureErr> {
    let w = walk_bin(root);
    if !w.codes.is_empty() {
        return Err(CaptureErr::Walk(w.codes));
    }
    let ini = [fold(OPTISCALER_INI), fold(FAKENVAPI_INI)];
    let mut mutable = vec![
        serde_json::json!({ "name": OPTISCALER_INI, "reason": "pinned whole-file by clause (f) instead of the manifest" }),
        serde_json::json!({ "name": FAKENVAPI_INI, "reason": "pinned whole-file by clause (f) instead of the manifest" }),
    ];
    let mut files = w.files.clone();
    files.sort_by(|a, b| a.folded.cmp(&b.folded));
    let mut manifest = Vec::new();
    let mut larp_exe = None;
    let exe = larp_exe_folded();
    let src = "lbench vh pins-capture (user-confirmed capture, SECV1P-13)";
    for f in &files {
        if ini.contains(&f.folded) {
            continue;
        }
        if f.folded.ends_with(".log") {
            mutable.push(serde_json::json!({ "name": f.name, "reason": "log file found at capture; rewritten by the runtime" }));
            continue;
        }
        let h = sha256_handle(&f.path).ok_or(CaptureErr::Unhashable("bin"))?;
        if f.folded == exe {
            larp_exe = Some(h.clone());
        }
        manifest.push(serde_json::json!({ "name": f.name, "sha256": h, "source": src }));
    }
    let hash_of = |p: &Path, what: &'static str| sha256_handle(p).ok_or(CaptureErr::Unhashable(what));
    let bin = root.join("bin");
    let title = title.ok_or(CaptureErr::Unhashable("title"))?;
    let pin = |h: String| serde_json::json!({ "sha256": h, "source": src });
    // V1-1G (SECV1G-6): OptiScaler.ini read once; the whole-file and the
    // masked hash come from that one buffer.
    let opti = read_handle(&bin.join(OPTISCALER_INI), crate::state::OPTISCALER_INI_CAP).ok_or(CaptureErr::Unhashable("OptiScaler.ini"))?;
    let masked = crate::state::sweep_masked_bytes(&opti).map_err(CaptureErr::Ini)?;
    let masked_src = "lbench vh pins-capture (user-confirmed capture, V1-1G masked form)";
    let doc = serde_json::json!({
        "schema": PINS_SCHEMA,
        "source": src,
        "larp_exe": pin(larp_exe.ok_or(CaptureErr::Unhashable("runtime exe"))?),
        "title_exe": pin(hash_of(title, "title")?),
        "optiscaler_ini": pin(fsread::sha256_bytes(&opti)),
        "optiscaler_ini_sweep_masked": serde_json::json!({ "sha256": fsread::sha256_bytes(&masked), "source": masked_src }),
        "fakenvapi_ini": pin(hash_of(&bin.join(FAKENVAPI_INI), "fakenvapi.ini")?),
        "manifest": manifest,
        "mutable": mutable,
    });
    let text = serde_json::to_string_pretty(&doc).expect("serialize") + "\n";
    // The candidate must load as committed pins would.
    mbench_runtime::TestCopyPins::parse(&text).map_err(|e| CaptureErr::Invalid(e.code().to_string()))?;
    Ok(text)
}
