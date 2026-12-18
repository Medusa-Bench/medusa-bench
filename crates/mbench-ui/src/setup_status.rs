// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only setup status for the launcher (P2a).
//!
//! Mirrors `mbench_setup::wizard::setup_state` with the libraries this crate is
//! allowed to depend on (`mbench-detect` and `mbench-vicehook`): the setup file,
//! the benchmark copy, the staged tools (manifest plus pins), the PresentMon
//! file, play installs and runtimes. PresentMon's hash is checked by the
//! `mbench setup presentmon` worker and merged with [`apply_presentmon_check`].
//! Nothing here writes, creates or deletes anything.

use mbench_detect::config::{self, Config};
use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_detect::runtimes::{self, DefaultRuntime, RuntimeInfo};
use mbench_detect::scan::{self, Budget, HostEnv, ScanResult};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The state of the configured benchmark copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStatus {
    Missing,
    NotMarked,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyState {
    pub status: CopyStatus,
    pub path: Option<PathBuf>,
    pub reason: String,
}

/// The state of the staged tools (ViceHook and Director).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolsStatus {
    Installed,
    Missing,
    Tampered,
    Foreign,
    /// A11: the files are exactly what setup added (they match the setup
    /// record) but not this version's pins: left over from before an update.
    OutOfDate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsState {
    pub status: ToolsStatus,
    pub verified: bool,
    pub reason: String,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentmonStatus {
    Ok,
    Missing,
    Wrong,
    /// Not checked yet (the worker check has not answered).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentmonState {
    pub status: PresentmonStatus,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayInstallState {
    pub chosen: Option<PathBuf>,
    pub detected: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeState {
    pub runtimes: Vec<RuntimeInfo>,
    pub default: DefaultRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupIssue {
    pub code: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupState {
    pub first_run: bool,
    pub config_present: bool,
    pub config_error: Option<SetupIssue>,
    pub benchmark_copy: CopyState,
    pub tools: ToolsState,
    pub presentmon: PresentmonState,
    pub play_install: PlayInstallState,
    pub runtime: RuntimeState,
}

const VH_REL: &str = r"vicehook\out\ViceHook.dll";
const DIRECTOR_REL: &str = r"director\out\lbench-director.asi";
const PM_REL: &str = r"presentmon\PresentMon-2.6.1-x64.exe";
const TOOL_DIRS: [&str; 5] = ["vicehook", r"vicehook\out", "director", r"director\out", "presentmon"];
const MANIFEST_CAP: u64 = 64 * 1024;
const BACKUP_SUFFIX: &str = ".pre-mbench.bak";
const LEGACY_BACKUP_SUFFIX: &str = ".pre-lbench.bak";

fn chain_plain(p: &Path) -> bool {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match fsread::meta(&cur) {
            Some(m) if m.file_attributes() & ATTR_SKIP == 0 => {}
            _ => return false,
        }
    }
    true
}

/// The folders a scan looks in: the usual places plus validated custom roots.
pub fn detect_local(env: &HostEnv, custom_roots: &[PathBuf]) -> ScanResult {
    let roots = scan::roots_with_custom(env, custom_roots, &mut mbench_detect::sys::drive_is_fixed);
    scan::scan(&roots, Budget::default())
}

/// Validate a folder the user picked as an extra scan root; returns a plain
/// sentence on refusal.
pub fn validate_scan_root(root: &Path) -> Result<PathBuf, String> {
    let bad = || "That folder is not a plain path on a local drive.".to_string();
    let s = root.to_str().ok_or_else(bad)?;
    let p = config::check_path(s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| bad())?;
    if fsread::cloud_sync_root(&p).is_some() {
        return Err(fsread::CLOUD_SYNC_MESSAGE.to_string());
    }
    if p.file_name().is_none() || !chain_plain(&p) || !fsread::is_plain_dir(&p) {
        return Err(bad());
    }
    Ok(p)
}

fn copy_state(cfg: &Config) -> CopyState {
    let path = cfg.bench_root.clone();
    if path.as_os_str().is_empty() || !fsread::exists_nofollow(&path) {
        return CopyState { status: CopyStatus::Missing, path: (!path.as_os_str().is_empty()).then_some(path), reason: "No benchmark copy has been made yet.".into() };
    }
    if fsread::cloud_sync_root(&path).is_some() {
        return CopyState { status: CopyStatus::Missing, path: Some(path), reason: fsread::CLOUD_SYNC_MESSAGE.into() };
    }
    if !chain_plain(&path) || !fsread::is_plain_dir(&path) {
        return CopyState { status: CopyStatus::Missing, path: Some(path), reason: "The benchmark copy folder is missing or goes through a link.".into() };
    }
    if config::read_marker(&path).is_some() {
        if scan::is_package(&path) {
            return CopyState { status: CopyStatus::Ready, path: Some(path), reason: "The benchmark copy is ready.".into() };
        }
        return CopyState { status: CopyStatus::NotMarked, path: Some(path), reason: "The benchmark copy folder is not a larp package any more.".into() };
    }
    CopyState { status: CopyStatus::NotMarked, path: Some(path), reason: "That folder is not marked as a benchmark copy; make or adopt one first.".into() }
}

/// P1-9: true when the benchmark copy holds a data folder with both a `saves`
/// folder and `settings.ini`: the files the game writes into the copy on its
/// first start. Plain folders/files only (no reparse points).
pub fn copy_saves_ready(root: &Path) -> bool {
    let data = root.join("data");
    if !fsread::is_plain_dir(&data) {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(&data) else { return false };
    rd.flatten().any(|e| {
        let d = e.path();
        fsread::is_plain_dir(&d) && fsread::is_plain_dir(&d.join("saves")) && fsread::is_plain_file(&d.join("settings.ini"))
    })
}

/// The basic PresentMon state from the file alone (before the hash check worker).
fn basic_presentmon_state(cfg: &Config) -> PresentmonState {
    let path = cfg.presentmon.clone();
    if path.as_os_str().is_empty() || !chain_plain(&path) || !fsread::is_plain_file(&path) {
        return PresentmonState { status: PresentmonStatus::Missing, path, reason: "PresentMon (the frame-time recorder) is not in place.".into() };
    }
    PresentmonState { status: PresentmonStatus::Unknown, path, reason: "Checking the PresentMon file...".into() }
}

/// Merge the answer of the PresentMon check worker (`mbench setup presentmon`).
pub fn apply_presentmon_check(st: &mut SetupState, ok: bool, code: &str, text: &str) {
    let clean = text.trim();
    if ok {
        st.presentmon.status = PresentmonStatus::Ok;
        st.presentmon.reason = if clean.is_empty() { "PresentMon is in place and matches the pinned build.".into() } else { clean.to_string() };
    } else if code == "PRESENTMON_WRONG" {
        st.presentmon.status = PresentmonStatus::Wrong;
        st.presentmon.reason = if clean.is_empty() { "The PresentMon file is not the pinned version, so it will not be used.".into() } else { clean.to_string() };
    } else {
        st.presentmon.status = PresentmonStatus::Missing;
        st.presentmon.reason = if clean.is_empty() { "PresentMon (the frame-time recorder) is not in place.".into() } else { clean.to_string() };
    }
}

// ------------------------------------------------------------- manifest parser

struct ManifestFile {
    rel: String,
    sha256: String,
    size: u64,
}

struct Manifest {
    schema: String,
    files: Vec<ManifestFile>,
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Parses a JSON string starting at `b[i] == b'"'`; returns the decoded string
/// and the index just past the closing quote.
fn parse_str(b: &[u8], i: usize) -> Option<(String, usize)> {
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'"' => return Some((String::from_utf8(out).ok()?, j + 1)),
            b'\\' => {
                j += 1;
                let c = *b.get(j)?;
                match c {
                    b'"' | b'\\' | b'/' => out.push(c),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(b.get(j + 1..j + 5)?).ok()?;
                        let v = u16::from_str_radix(hex, 16).ok()?;
                        let ch = char::from_u32(u32::from(v))?;
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        j += 4;
                    }
                    _ => return None,
                }
                j += 1;
            }
            c if c < 0x20 => return None,
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    None
}

/// Finds `"key"` followed by `:` in `b[start..]` and returns the index of the
/// value's first byte.
fn value_start(b: &[u8], start: usize, key: &str) -> Option<usize> {
    let needle: Vec<u8> = format!("\"{key}\"").into_bytes();
    let mut i = start;
    while i + needle.len() <= b.len() {
        if &b[i..i + needle.len()] == needle.as_slice() {
            let j = skip_ws(b, i + needle.len());
            if b.get(j) == Some(&b':') {
                return Some(skip_ws(b, j + 1));
            }
        }
        i += 1;
    }
    None
}

fn field_str(obj: &[u8], key: &str) -> Option<String> {
    let i = value_start(obj, 0, key)?;
    parse_str(obj, i).map(|(s, _)| s)
}

fn field_num(obj: &[u8], key: &str) -> Option<u64> {
    let i = value_start(obj, 0, key)?;
    let mut j = i;
    while j < obj.len() && obj[j].is_ascii_digit() {
        j += 1;
    }
    if j == i {
        return None;
    }
    std::str::from_utf8(&obj[i..j]).ok()?.parse().ok()
}

/// Top-level `{ ... }` objects inside the array that starts at `b[i] == b'['`.
fn array_objects(b: &[u8], i: usize) -> Option<Vec<&[u8]>> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut out = Vec::new();
    let mut j = skip_ws(b, i + 1);
    loop {
        match *b.get(j)? {
            b']' => return Some(out),
            b',' => {
                j = skip_ws(b, j + 1);
                continue;
            }
            b'{' => {}
            _ => return None,
        }
        let start = j;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        while j < b.len() {
            let c = b[j];
            if in_str {
                if esc {
                    esc = false;
                } else if c == b'\\' {
                    esc = true;
                } else if c == b'"' {
                    in_str = false;
                }
            } else {
                match c {
                    b'"' => in_str = true,
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            out.push(&b[start..=j]);
                            j = skip_ws(b, j + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            j += 1;
        }
        if j >= b.len() && depth != 0 {
            return None;
        }
    }
}

/// Top-level string array `["a", "b"]` starting at `b[i] == b'['`.
fn array_strings(b: &[u8], i: usize) -> Option<Vec<String>> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut out = Vec::new();
    let mut j = skip_ws(b, i + 1);
    if b.get(j) == Some(&b']') {
        return Some(out);
    }
    loop {
        let (s, next) = parse_str(b, j)?;
        out.push(s);
        j = skip_ws(b, next);
        match *b.get(j)? {
            b',' => j = skip_ws(b, j + 1),
            b']' => return Some(out),
            _ => return None,
        }
    }
}

/// A backup name the setup manifest may hold: its file's rel plus the suffix and an optional `-N`.
fn backup_ok(rel: &str, b: &str) -> bool {
    b.strip_prefix(rel).and_then(|r| r.strip_prefix(BACKUP_SUFFIX).or_else(|| r.strip_prefix(LEGACY_BACKUP_SUFFIX))).is_some_and(|n| n.is_empty() || n.strip_prefix('-').is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())))
}

fn parse_manifest(bytes: &[u8]) -> Option<Manifest> {
    let schema = field_str(bytes, "schema")?;
    if schema != "mbench-setup-manifest/1" && schema != "lbench-setup-manifest/1" {
        return None;
    }
    let fi = value_start(bytes, 0, "files")?;
    let objs = array_objects(bytes, fi)?;
    let mut files = Vec::new();
    for o in objs {
        let rel = field_str(o, "rel")?;
        if ![VH_REL, DIRECTOR_REL, PM_REL].contains(&rel.as_str()) {
            return None;
        }
        let sha256 = field_str(o, "sha256")?;
        let size = field_num(o, "size")?;
        if let Some(bi) = value_start(o, 0, "backup") {
            if !o[bi..].starts_with(b"null") {
                let (backup, _) = parse_str(o, bi)?;
                if !backup_ok(&rel, &backup) {
                    return None;
                }
            }
        }
        files.push(ManifestFile { rel, sha256, size });
    }
    let di = value_start(bytes, 0, "dirs")?;
    let dirs = array_strings(bytes, di)?;
    if dirs.iter().any(|d| !TOOL_DIRS.contains(&d.as_str())) {
        return None;
    }
    Some(Manifest { schema, files })
}

// ------------------------------------------------------------------- tools

/// Tool verification with injectable pin checks (tests use stubs).
fn tools_state_checked(store: &Path, vh_ok: &dyn Fn(&Path, &str) -> bool, director_ok: &dyn Fn(&str) -> bool) -> ToolsState {
    let tool_rels = [VH_REL, DIRECTOR_REL];
    let mp = store.join(config::MANIFEST_NAME);
    if !fsread::exists_nofollow(&mp) {
        let present = tool_rels.iter().any(|r| fsread::exists_nofollow(&store.join(r)));
        return if present {
            ToolsState { status: ToolsStatus::Foreign, verified: false, reason: "Tool files are present that setup did not add.".into(), problems: Vec::new() }
        } else {
            ToolsState { status: ToolsStatus::Missing, verified: false, reason: "The benchmark tools have not been added yet.".into(), problems: Vec::new() }
        };
    }
    let bad = |s: &str| ToolsState { status: ToolsStatus::Foreign, verified: false, reason: s.into(), problems: Vec::new() };
    let Ok(bytes) = fsread::read_capped(&mp, MANIFEST_CAP) else {
        return bad("The setup record could not be read.");
    };
    let Some(m) = parse_manifest(&bytes) else {
        return bad("The setup record is damaged, so the tools could not be verified.");
    };
    if m.schema != "mbench-setup-manifest/1" && m.schema != "lbench-setup-manifest/1" {
        return bad("The setup record is damaged, so the tools could not be verified.");
    }
    let (mut foreign, mut tampered, mut missing, mut old): (Vec<String>, Vec<String>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for rel in tool_rels {
        let Some(entry) = m.files.iter().find(|f| f.rel == rel) else {
            missing.push(rel.to_string());
            continue;
        };
        let dest = store.join(rel);
        if !fsread::exists_nofollow(&dest) {
            missing.push(rel.to_string());
            continue;
        }
        if !chain_plain(&dest) || !fsread::is_plain_file(&dest) {
            foreign.push(rel.to_string());
            continue;
        }
        let Ok((actual, n)) = fsread::sha256_file(&dest, Some(entry.size)) else {
            tampered.push(rel.to_string());
            continue;
        };
        if n != entry.size || !actual.eq_ignore_ascii_case(&entry.sha256) {
            tampered.push(rel.to_string());
            continue;
        }
        let pin_ok = if rel == VH_REL { vh_ok(&dest, &actual) } else { director_ok(&actual) };
        if !pin_ok {
            // A11: the bytes are what setup wrote, so only the pins moved on (an update).
            old.push(rel.to_string());
        }
    }
    if !foreign.is_empty() {
        ToolsState { status: ToolsStatus::Foreign, verified: false, reason: "Something that is not a plain file is where a benchmark tool belongs.".into(), problems: foreign }
    } else if !tampered.is_empty() {
        ToolsState { status: ToolsStatus::Tampered, verified: false, reason: TOOLS_CHANGED_REASON.into(), problems: tampered }
    } else if !old.is_empty() {
        ToolsState { status: ToolsStatus::OutOfDate, verified: false, reason: TOOLS_OUT_OF_DATE_REASON.into(), problems: old }
    } else if !missing.is_empty() {
        ToolsState { status: ToolsStatus::Missing, verified: false, reason: "A benchmark tool file is missing; add the tools again.".into(), problems: missing }
    } else {
        ToolsState { status: ToolsStatus::Installed, verified: true, reason: "The benchmark tools are installed and match their pins.".into(), problems: Vec::new() }
    }
}

/// A11: the plain reason of [`ToolsStatus::OutOfDate`] (no "tampered" wording).
pub const TOOLS_OUT_OF_DATE_REASON: &str = "These tools are not the version this build uses. Reinstall them.";
/// A11: the plain reason of [`ToolsStatus::Tampered`]: changed by something else.
pub const TOOLS_CHANGED_REASON: &str = "A benchmark tool file was changed by something else after setup added it. Reinstall the tools, then start again.";

/// The staged tools of the tool store (`<store>`), checked against the manifest and the pins.
pub fn tools_state(store: &Path) -> ToolsState {
    tools_state_checked(
        store,
        &|dest, actual| mbench_vicehook::verify::verify(dest).is_ok_and(|v| v.sha256.eq_ignore_ascii_case(actual)),
        &|actual| mbench_vicehook::pin::DIRECTOR_ASI_SHA256.is_some_and(|w| actual.eq_ignore_ascii_case(&fsread::hex(&w))),
    )
}

/// Build the state from a finished scan (tests pass a fixture scan).
pub fn state_with(env: &HostEnv, found: &ScanResult) -> SetupState {
    // b6: the persisted custom scan roots are always part of the state, even when the
    // caller's scan result did not include them.
    let stored = scan::stored_custom_roots(env);
    let mut merged = found.clone();
    if !stored.is_empty() {
        let extra = detect_local(env, &stored);
        for p in extra.packages {
            if !merged.packages.contains(&p) {
                merged.packages.push(p);
            }
        }
        for p in extra.portables {
            if !merged.portables.contains(&p) {
                merged.portables.push(p);
            }
        }
    }
    let found = &merged;
    let mut drive_ok = mbench_detect::sys::drive_is_fixed;
    let la = env.local_appdata.as_deref();
    let config_present = la.is_some_and(|l| fsread::exists_nofollow(&config::config_path(l)));
    let (cfg, config_error) = match config::load_from(la, &mut drive_ok) {
        Ok(c) => (c, None),
        Err(e) => {
            let fallback = match la {
                Some(l) => config::defaults_for(l),
                None => Config { play_install: None, bench_root: PathBuf::new(), runs_root: PathBuf::new(), presentmon: PathBuf::new() },
            };
            (fallback, Some(SetupIssue { code: e.code(), text: e.plain().to_string() }))
        }
    };
    let store = la.map(config::store_dir).unwrap_or_default();
    let benchmark_copy = copy_state(&cfg);
    let tools = tools_state(&store);
    let presentmon = basic_presentmon_state(&cfg);
    let detected = found.packages.iter().filter(|p| config::disjoint(p, &cfg.bench_root) && config::read_marker(p).is_none()).cloned().collect();
    let runtimes = runtimes::list_scan(env, found);
    let default = match la {
        Some(l) => runtimes::read_default_validated(&config::store_dir(l), &runtimes),
        None => DefaultRuntime::Missing,
    };
    let first_run = !config_present && benchmark_copy.status != CopyStatus::Ready;
    SetupState {
        first_run,
        config_present,
        config_error,
        benchmark_copy,
        tools,
        presentmon,
        play_install: PlayInstallState { chosen: cfg.play_install.clone(), detected },
        runtime: RuntimeState { runtimes, default },
    }
}

/// Whether the launcher opens on Setup: setup is not complete. That is a first run, a
/// setup-file error, tools not installed and verified, the frame-time recorder Missing or
/// Wrong (Unknown is still being checked and does not count), or neither a ready
/// benchmark copy nor a chosen default runtime (`default_chosen`).
pub fn opens_on_setup(st: &SetupState, default_chosen: bool) -> bool {
    st.first_run
        || st.config_error.is_some()
        || !(st.tools.status == ToolsStatus::Installed && st.tools.verified)
        || matches!(st.presentmon.status, PresentmonStatus::Missing | PresentmonStatus::Wrong)
        || (st.benchmark_copy.status != CopyStatus::Ready && !default_chosen)
}

/// The custom scan roots saved in the host's store folder (validated on read).
pub fn stored_custom_roots(env: &HostEnv) -> Vec<PathBuf> {
    scan::stored_custom_roots(env)
}

/// Scan (usual roots plus `custom_roots`) and build the state of this PC.
pub fn collect_with(env: &HostEnv, custom_roots: &[PathBuf]) -> SetupState {
    let found = detect_local(env, custom_roots);
    state_with(env, &found)
}

/// Scan and build the state of this PC, including the persisted custom scan roots.
pub fn collect(env: &HostEnv) -> SetupState {
    let roots = stored_custom_roots(env);
    collect_with(env, &roots)
}

// ------------------------------------------------------------ tool error tail

/// One plain line for the tail of `last-tool-error.txt`: printable ASCII,
/// whitespace collapsed, path tokens replaced, capped.
pub fn sanitize_tool_error(raw: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    for tok in raw.split_whitespace() {
        let clean: String = tok.chars().filter(|c| (' '..='~').contains(c)).collect();
        if clean.is_empty() {
            continue;
        }
        if clean.contains(":\\") || clean.starts_with("\\\\") || clean.starts_with("//") {
            words.push("<path>".into());
        } else {
            words.push(clean);
        }
    }
    let joined = words.join(" ");
    let joined = joined.trim();
    if joined.is_empty() {
        return None;
    }
    let chars: Vec<char> = joined.chars().collect();
    let out = if chars.len() > 280 {
        let mut s = String::from("...");
        s.extend(chars[chars.len() - 280..].iter());
        s
    } else {
        joined.to_string()
    };
    Some(out)
}

/// The tail of `<store>/last-tool-error.txt` (the tool's top-level error text),
/// read safely: plain file only, last 600 bytes, capped and sanitized.
pub fn read_tool_error_tail(store: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let p = store.join("last-tool-error.txt");
    if !fsread::is_plain_file(&p) {
        return None;
    }
    let mut f = std::fs::File::open(&p).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(600);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return None;
    }
    let mut b = Vec::new();
    let _ = f.take(600).read_to_end(&mut b);
    sanitize_tool_error(&String::from_utf8_lossy(&b))
}

/// The tool error tail for a host env (`<store>/last-tool-error.txt`).
pub fn tool_error_tail(env: &HostEnv) -> Option<String> {
    let la = env.local_appdata.as_deref()?;
    read_tool_error_tail(&config::store_dir(la))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn host(t: &Path, tag: &str) -> HostEnv {
        HostEnv { local_appdata: Some(tk::mkdir(t, &format!("{tag}/la"))), appdata: Some(tk::mkdir(t, &format!("{tag}/ad"))), desktop: Some(tk::mkdir(t, &format!("{tag}/desk"))), fixed_drives: vec![], ..Default::default() }
    }

    fn larp(t: &Path, rel: &str, ver: &str) -> PathBuf {
        tk::put(t, &format!("{rel}\\bin\\larp.exe"), b"MZ");
        tk::put(t, &format!("{rel}\\BUILD.txt"), format!("LarpCity v{ver} - Windows AMD\n"));
        t.join(rel)
    }

    fn marker(t: &Path, root: &Path) {
        let id = "a".repeat(32);
        tk::put(t, &format!("{}\\{}", root.strip_prefix(t).unwrap().display(), config::MARKER_NAME), format!("{{\"schema\":\"mbench-benchcopy/1\",\"created_by\":\"mbench\",\"copy_id\":\"{id}\",\"created\":1,\"files\":0}}"));
    }

    #[test]
    fn empty_pc_is_first_run_with_missing_copy_and_tools() {
        let t = tk::temp();
        let env = host(t.path(), "pc");
        let found = detect_local(&env, &[]);
        let st = state_with(&env, &found);
        assert!(st.first_run && !st.config_present && st.config_error.is_none());
        assert_eq!(st.benchmark_copy.status, CopyStatus::Missing);
        assert_eq!(st.tools.status, ToolsStatus::Missing);
        assert_eq!(st.presentmon.status, PresentmonStatus::Missing);
    }

    /// P1-10: the default benchmark copy under the fake `%LOCALAPPDATA%` store
    /// (not reached by the usual scan roots) is found, listed as a runtime with
    /// `Source::BenchCopy`, and its executable is under the store.
    #[test]
    fn default_store_copy_is_found_and_listed_as_a_bench_copy_runtime() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let env = fake.host_env();
        let found = detect_local(&env, &[]);
        assert!(found.packages.iter().any(|p| p == &copy), "{:?}", found.packages);
        let st = state_with(&env, &found);
        assert_eq!(st.benchmark_copy.status, CopyStatus::Ready);
        assert_eq!(st.benchmark_copy.path.as_deref(), Some(copy.as_path()));
        let rt = st.runtime.runtimes.iter().find(|r| r.exe.starts_with(&copy)).expect("bench copy runtime");
        assert_eq!(crate::runtime_pick::source_of(rt, &copy), crate::runtime_pick::Source::BenchCopy);
        assert_ne!(rt.launch, "run");
        // Even a caller with an empty scan result sees it in the runtime list.
        let st_empty = state_with(&env, &ScanResult::default());
        assert!(st_empty.runtime.runtimes.iter().any(|r| r.exe.starts_with(&copy)));
        fake.assert_under(&found.packages[0]);
    }

    /// P1-9: saves/settings presence in a copy (data/<id>/saves + settings.ini).
    #[test]
    fn copy_saves_ready_checks_for_saves_and_settings_in_a_data_folder() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        assert!(copy_saves_ready(&copy), "the fake copy has data/1/saves and settings.ini");
        mbench_testkit::rmfile(&copy.join(r"data\1\settings.ini"));
        assert!(!copy_saves_ready(&copy));
        mbench_testkit::put(&copy, r"data\7952987A\settings.ini", "[Graphics]\r\n");
        assert!(!copy_saves_ready(&copy), "no saves folder beside it");
        mbench_testkit::mkdir(&copy, r"data\7952987A\saves");
        assert!(copy_saves_ready(&copy));
        assert!(!copy_saves_ready(&fake.root().join("not-a-copy")));
    }

    /// f5: a damaged setup file is reported as config_error with its plain text.
    #[test]
    fn damaged_config_is_reported_with_its_code_and_plain_text() {
        let fake = mbench_testkit::FakeProfile::new();
        let env = fake.host_env();
        mbench_testkit::put(&fake.local_appdata(), r"mbench\config.toml", "bench_root = 'D:\\Bench'\nmystery = 'x'\n");
        let st = state_with(&env, &ScanResult::default());
        let issue = st.config_error.expect("config error");
        assert_eq!(issue.code, "CONFIG_UNKNOWN_KEY");
        assert_eq!(issue.text, mbench_detect::config::ConfigErr::UnknownKey.plain());
        assert!(st.config_present && !st.first_run);
    }

    #[test]
    fn ready_copy_is_found_and_not_first_run() {
        let t = tk::temp();
        let env = host(t.path(), "pc");
        let copy = larp(t.path(), "pc/desk/copy/Larp", "1.3.1-amd-rc.3");
        marker(t.path(), &copy);
        let la = env.local_appdata.clone().unwrap();
        let cfg = config::Config {
            play_install: None,
            bench_root: copy.clone(),
            runs_root: config::store_dir(&la).join("runs"),
            presentmon: config::store_dir(&la).join("presentmon").join("PresentMon-2.6.1-x64.exe"),
        };
        tk::put(t.path(), &format!("{}\\{}", config::store_dir(&la).strip_prefix(t.path()).unwrap().display(), config::FILE_NAME), config::render(&cfg));
        let found = detect_local(&env, &[]);
        let st = state_with(&env, &found);
        assert!(!st.first_run && st.config_present);
        assert_eq!(st.benchmark_copy.status, CopyStatus::Ready);
        assert_eq!(st.benchmark_copy.path.as_deref(), Some(copy.as_path()));
        // The copy is not offered as a play install.
        assert!(!st.play_install.detected.contains(&copy));
        // The copy is listed as a runtime and is not a runner.
        let rt = st.runtime.runtimes.iter().find(|r| crate::runtime_pick::source_of(r, &copy) == crate::runtime_pick::Source::BenchCopy).expect("bench copy runtime");
        assert_ne!(rt.launch, "run");
        // A plain install next to it is offered as a play install and a runtime.
        let inst = larp(t.path(), "pc/desk/old/Larp", "1.1.8-amd");
        let found = detect_local(&env, &[]);
        let st2 = state_with(&env, &found);
        assert!(st2.play_install.detected.contains(&inst));
        assert!(!st2.first_run);
    }

    #[test]
    fn runner_folder_is_listed_as_a_runner_and_never_preselected_default() {
        let t = tk::temp();
        let env = host(t.path(), "pc");
        let copy = larp(t.path(), "pc/desk/Larp", "1.3.1-amd-rc.1");
        marker(t.path(), &copy);
        tk::put(t.path(), r"pc/desk/vodka-test/vodka.exe", b"MZ");
        tk::put(t.path(), r"pc/desk/vodka-test/vodka-portable.txt", b"");
        // A stale default pointing at a missing runner is reported stale.
        let la = env.local_appdata.clone().unwrap();
        let sd = config::store_dir(&la);
        tk::put(t.path(), &format!("{}\\default-runtime.txt", sd.strip_prefix(t.path()).unwrap().display()), "D:\\gone\\vodka.exe\n");
        let found = detect_local(&env, &[]);
        let st = state_with(&env, &found);
        assert!(st.runtime.default.is_stale());
        let vodka = st.runtime.runtimes.iter().find(|r| r.id == "vodka").expect("vodka");
        assert_eq!(vodka.launch, "run");
        assert_eq!(crate::runtime_pick::source_of(vodka, &st.benchmark_copy.path.clone().unwrap()), crate::runtime_pick::Source::Runner);
    }

    #[test]
    fn tools_states_cover_missing_installed_tampered_and_foreign() {
        let t = tk::temp();
        let store = tk::mkdir(t.path(), "store");
        // Missing: nothing there.
        assert_eq!(tools_state_checked(&store, &|_, _| true, &|_| true).status, ToolsStatus::Missing);
        // Foreign: a tool file without a manifest.
        let vh = tk::put(t.path(), r"store/vicehook/out/ViceHook.dll", b"vh-bytes");
        let f = tools_state_checked(&store, &|_, _| true, &|_| true);
        assert_eq!(f.status, ToolsStatus::Foreign);
        // Installed: manifest matches both files and both pin checks pass.
        let dir = tk::put(t.path(), r"store/director/out/lbench-director.asi", b"dir-bytes");
        let hash = |p: &Path| fsread::sha256_file(p, None).unwrap();
        let (vh_sha, vh_size) = hash(&vh);
        let (dir_sha, dir_size) = hash(&dir);
        let man = format!(
            "{{\n  \"schema\": \"mbench-setup-manifest/1\",\n  \"created\": 1,\n  \"files\": [\n    {{ \"rel\": \"vicehook\\\\out\\\\ViceHook.dll\", \"sha256\": \"{vh_sha}\", \"size\": {vh_size}, \"created\": true }},\n    {{ \"rel\": \"director\\\\out\\\\lbench-director.asi\", \"sha256\": \"{dir_sha}\", \"size\": {dir_size}, \"created\": true }}\n  ],\n  \"dirs\": []\n}}"
        );
        tk::put(t.path(), r"store/setup-manifest.json", &man);
        let ok = tools_state_checked(&store, &|_, a| a == vh_sha, &|a| a == dir_sha);
        assert_eq!(ok.status, ToolsStatus::Installed);
        assert!(ok.verified && ok.problems.is_empty());
        // A11 out of date: the bytes match the setup record but not this version's pin (an update).
        let bad_pin = tools_state_checked(&store, &|_, _| false, &|_| true);
        assert_eq!(bad_pin.status, ToolsStatus::OutOfDate);
        assert_eq!(bad_pin.problems, vec!["vicehook\\out\\ViceHook.dll".to_string()]);
        let new_director = tools_state_checked(&store, &|_, a| a == vh_sha, &|_| false);
        assert_eq!((new_director.status, new_director.verified), (ToolsStatus::OutOfDate, false));
        assert_eq!(new_director.reason, TOOLS_OUT_OF_DATE_REASON);
        assert!(!new_director.reason.to_lowercase().contains("tamper"));
        // Changed by something else: bytes changed after setup (wins over out of date).
        tk::overwrite(&dir, b"changed-bytes");
        let changed = tools_state_checked(&store, &|_, a| a == vh_sha, &|a| a == dir_sha);
        assert_eq!(changed.status, ToolsStatus::Tampered);
        assert_eq!(changed.reason, TOOLS_CHANGED_REASON);
        assert_eq!(tools_state_checked(&store, &|_, _| false, &|_| false).status, ToolsStatus::Tampered);
        // Missing one file.
        tk::overwrite(&dir, b"dir-bytes");
        tk::rmfile(&vh);
        let missing = tools_state_checked(&store, &|_, _| true, &|_| true);
        assert_eq!(missing.status, ToolsStatus::Missing);
        // Damaged manifest.
        tk::put(t.path(), r"store/setup-manifest.json", b"not json");
        assert_eq!(tools_state_checked(&store, &|_, _| true, &|_| true).status, ToolsStatus::Foreign);
    }

    #[test]
    fn manifest_validation_matches_setup_rules() {
        let t = tk::temp();
        let store = tk::mkdir(t.path(), "store");
        let vh = tk::put(t.path(), r"store/vicehook/out/ViceHook.dll", b"vh-bytes");
        let dir = tk::put(t.path(), r"store/director/out/lbench-director.asi", b"dir-bytes");
        let hash = |p: &Path| fsread::sha256_file(p, None).unwrap();
        let (vh_sha, vh_size) = hash(&vh);
        let (dir_sha, dir_size) = hash(&dir);
        let man = |schema: &str, backup: &str, dirs: &str| {
            format!(
                "{{\n  \"schema\": \"{schema}\",\n  \"created\": 1,\n  \"files\": [\n    {{ \"rel\": \"vicehook\\\\out\\\\ViceHook.dll\", \"sha256\": \"{vh_sha}\", \"size\": {vh_size}, \"created\": true{backup} }},\n    {{ \"rel\": \"director\\\\out\\\\lbench-director.asi\", \"sha256\": \"{dir_sha}\", \"size\": {dir_size}, \"created\": true }}\n  ],\n  {dirs}\n}}"
            )
        };
        let state = || tools_state_checked(&store, &|_, a| a == vh_sha, &|a| a == dir_sha);
        let write = |text: &str| tk::put(t.path(), r"store/setup-manifest.json", text);
        write(&man("mbench-setup-manifest/1", "", r#""dirs": []"#));
        assert_eq!(state().status, ToolsStatus::Installed);
        // The legacy schema and backup suffix still read.
        write(&man("lbench-setup-manifest/1", r#", "backup": "vicehook\\out\\ViceHook.dll.pre-lbench.bak-2""#, r#""dirs": ["vicehook", "vicehook\\out", "director", "director\\out", "presentmon"]"#));
        assert_eq!(state().status, ToolsStatus::Installed);
        // Unknown schema, rel, dir, missing dirs and an invalid backup are Foreign.
        write(&man("other/1", "", r#""dirs": []"#));
        assert_eq!(state().status, ToolsStatus::Foreign, "unknown schema");
        let unknown_rel = format!(
            "{{\n  \"schema\": \"mbench-setup-manifest/1\",\n  \"created\": 1,\n  \"files\": [\n    {{ \"rel\": \"vicehook\\\\out\\\\ViceHook.dll\", \"sha256\": \"{vh_sha}\", \"size\": {vh_size}, \"created\": true }},\n    {{ \"rel\": \"director\\\\out\\\\lbench-director.asi\", \"sha256\": \"{dir_sha}\", \"size\": {dir_size}, \"created\": true }},\n    {{ \"rel\": \"vicehook\\\\out\\\\Other.dll\", \"sha256\": \"x\", \"size\": 1, \"created\": true }}\n  ],\n  \"dirs\": []\n}}"
        );
        write(&unknown_rel);
        assert_eq!(state().status, ToolsStatus::Foreign, "unknown rel");
        write(&man("mbench-setup-manifest/1", r#", "backup": "somewhere\\else.dll""#, r#""dirs": []"#));
        assert_eq!(state().status, ToolsStatus::Foreign, "bad backup path");
        write(&man("mbench-setup-manifest/1", r#", "backup": "vicehook\\out\\ViceHook.dll.pre-mbench.bak-""#, r#""dirs": []"#));
        assert_eq!(state().status, ToolsStatus::Foreign, "bad backup number");
        write(&man("mbench-setup-manifest/1", "", r#""dirs": ["..\\.."]"#));
        assert_eq!(state().status, ToolsStatus::Foreign, "unknown dir");
        write(&man("mbench-setup-manifest/1", "", ""));
        assert_eq!(state().status, ToolsStatus::Foreign, "missing dirs");
    }

    #[test]
    fn presentmon_worker_answer_merges_plainly() {
        let mut st = SetupState {
            first_run: false,
            config_present: true,
            config_error: None,
            benchmark_copy: CopyState { status: CopyStatus::Missing, path: None, reason: String::new() },
            tools: ToolsState { status: ToolsStatus::Missing, verified: false, reason: String::new(), problems: vec![] },
            presentmon: PresentmonState { status: PresentmonStatus::Unknown, path: PathBuf::from(r"C:\x\pm.exe"), reason: String::new() },
            play_install: PlayInstallState { chosen: None, detected: vec![] },
            runtime: RuntimeState { runtimes: vec![], default: DefaultRuntime::Missing },
        };
        apply_presentmon_check(&mut st, true, "", "PresentMon is in place.");
        assert_eq!(st.presentmon.status, PresentmonStatus::Ok);
        apply_presentmon_check(&mut st, false, "PRESENTMON_WRONG", "The PresentMon file is not the pinned version, so it will not be used.");
        assert_eq!(st.presentmon.status, PresentmonStatus::Wrong);
        apply_presentmon_check(&mut st, false, "PRESENTMON_MISSING", "PresentMon (the frame-time recorder) is not in place.");
        assert_eq!(st.presentmon.status, PresentmonStatus::Missing);
    }

    #[test]
    fn custom_root_validation_and_detection() {
        let t = tk::temp();
        let env = host(t.path(), "pc");
        let custom = larp(t.path(), "custom/Larp", "1.2.4-amd");
        let v = validate_scan_root(&custom).unwrap();
        assert_eq!(v, custom);
        assert!(validate_scan_root(&custom.join("missing")).is_err());
        let found = detect_local(&env, std::slice::from_ref(&custom));
        let st = state_with(&env, &found);
        assert!(st.runtime.runtimes.iter().any(|r| r.exe.starts_with(&custom)));
    }

    /// a6 (S5): a folder in a cloud-managed (offline) tree gets the explicit
    /// plain message instead of the generic "not a plain path" one, and the
    /// benchmark-copy state says why the copy is unusable.
    #[test]
    fn cloud_sync_root_gets_the_plain_message_and_copy_state_reason() {
        let t = tk::temp();
        let cloud = tk::mkdir(t.path(), "OneDrive");
        if !tk::try_set_offline(&cloud) {
            eprintln!("skipped cloud-sync fixture: this OS refused to set the offline attribute");
            return;
        }
        assert_eq!(validate_scan_root(&cloud).unwrap_err(), fsread::CLOUD_SYNC_MESSAGE);
        tk::mkdir(&cloud, "bench");
        let cfg = Config { play_install: None, bench_root: cloud.join("bench"), runs_root: t.path().join("runs"), presentmon: t.path().join("pm.exe") };
        let st = copy_state(&cfg);
        assert_eq!(st.status, CopyStatus::Missing);
        assert_eq!(st.reason, fsread::CLOUD_SYNC_MESSAGE);
    }

    /// f9: the tool error tail is read from the active store folder: the old
    /// `lbench` while only that exists, then `mbench` (matching config::store_dir).
    #[test]
    fn tool_error_tail_reads_the_active_store_folder() {
        let t = tk::temp();
        tk::mkdir(t.path(), "lbench");
        tk::put(t.path(), r"lbench\last-tool-error.txt", "Error: tail from the old store\n");
        let env = HostEnv { local_appdata: Some(t.path().to_path_buf()), ..Default::default() };
        assert_eq!(tool_error_tail(&env).as_deref(), Some("Error: tail from the old store"));
        tk::mkdir(t.path(), "mbench");
        assert!(tool_error_tail(&env).is_none(), "once mbench exists the old store is not read");
        tk::put(t.path(), r"mbench\last-tool-error.txt", "Error: tail from the new store\n");
        assert_eq!(tool_error_tail(&env).as_deref(), Some("Error: tail from the new store"));
    }

    #[test]
    fn b6_custom_root_runner_survives_refresh_and_restart() {
        use mbench_testkit as tk;
        let fake = mbench_testkit::FakeProfile::new();
        let custom = fake.root().join("Outside").join("Vodka Custom");
        tk::put(&custom, "vodka.exe", b"MZ-vodka");
        tk::put(&custom, "vodka-portable.txt", b"");
        tk::mkdir(&custom, "data");
        assert!(collect(&fake.host_env()).runtime.runtimes.iter().all(|r| !r.exe.starts_with(&custom)), "not visible before it is picked");
        // Picking the folder persists the validated root in state.
        mbench_detect::scan::write_custom_roots(&fake.store_dir(), std::slice::from_ref(&custom)).unwrap();
        let env = fake.host_env();
        let st = collect(&env);
        assert!(st.runtime.runtimes.iter().any(|r| r.id == "vodka" && r.exe == custom.join("vodka.exe")), "{:?}", st.runtime.runtimes.iter().map(|r| &r.exe).collect::<Vec<_>>());
        // Restart: a fresh host env on the same profile reads the stored roots back.
        let env2 = fake.host_env();
        assert_eq!(stored_custom_roots(&env2), vec![custom.clone()]);
        let found = detect_local(&env2, &stored_custom_roots(&env2));
        let st2 = state_with(&env2, &found);
        assert!(st2.runtime.runtimes.iter().any(|r| r.exe == custom.join("vodka.exe")));
        // state_with also includes the persisted roots when the caller scanned only the defaults.
        let st3 = state_with(&env2, &detect_local(&env2, &[]));
        assert!(st3.runtime.runtimes.iter().any(|r| r.exe == custom.join("vodka.exe")));
    }

    #[test]
    fn tool_error_tail_is_read_safely_and_sanitized() {
        let t = tk::temp();
        let store = tk::mkdir(t.path(), "store");
        assert!(read_tool_error_tail(&store).is_none());
        let line = "Error: failed at C:\\Users\\alice\\secret\\run.ps1\r\n  second line\twith  spaces ";
        tk::put(t.path(), r"store/last-tool-error.txt", line);
        let tail = read_tool_error_tail(&store).expect("tail");
        assert!(tail.starts_with("Error: failed at <path> second line with spaces"), "{tail}");
        assert!(!tail.contains("alice") && !tail.contains("secret"), "{tail}");
        // A big file only shows the capped tail, and the result stays short.
        tk::put(t.path(), r"store/last-tool-error.txt", format!("{}\nFINAL ERROR", "x".repeat(4000)));
        let tail = read_tool_error_tail(&store).unwrap();
        assert!(tail.contains("FINAL ERROR") && tail.chars().count() <= 283, "{}", tail.chars().count());
        // Long single-line tail keeps its end, capped with a leading ellipsis.
        tk::put(t.path(), r"store/last-tool-error.txt", "word ".repeat(500));
        let tail = read_tool_error_tail(&store).unwrap();
        assert!(tail.starts_with("...") && tail.chars().count() <= 283, "{tail}");
    }
}
