// SPDX-License-Identifier: GPL-3.0-or-later
//! `lbench vh state --package <root>` (PLAN-S6 §6.1, R1-2, R1-3, R1-13):
//! read-only report of whether a larp package and all three mods search
//! folders are clean, hold exactly the pinned ViceHook files, or hold
//! anything foreign. Metadata and reads only; nothing is opened for write.
//! The only write is the optional `--write-bin-baseline`, through
//! `lbench_detect::out` (SR11).
//!
//! Folders (larp's scan order): `<root>\mods`, `<root>\bin\mods`,
//! `%LOCALAPPDATA%\larp\mods`. Each is `ABSENT`, `EMPTY`, `PINNED` (only
//! `<root>\mods`: the pinned `ViceHook.dll`, optionally `ViceConsole.run`
//! and the ViceHook output files) or `FOREIGN`.
//!
//! Verdict: `CLEAN` (all three absent or empty, no `%TEMP%\ViceHook`),
//! `INSTALLED` (`<root>\mods` pinned, the other two absent or empty, no
//! `%TEMP%\ViceHook`), else `FOREIGN` (exit 3).
//!
//! Shareable output holds labels, codes, counts and hashes only; paths and
//! foreign entry names are private (`--include-private`).

use crate::pin::{Pin, VH_KNOWN_BUILD};
use crate::verify::{self, VhRefuse};
use lbench_detect::fsread::{self, ATTR_SKIP};
use lbench_detect::paths::validate_fixed_path;
use lbench_detect::scan::{self, HostEnv};
use lbench_detect::{guard, out, pe, sys, GAME_EXE_NAME};
use serde::{Deserialize, Serialize};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

pub const STATE_SCHEMA: &str = "lbench-vh-state/1";
pub const BASELINE_SCHEMA: &str = "lbench-vh-binbaseline/1";
pub const BASELINE_NAME: &str = "bin-baseline.json";
/// SR6: entries listed per folder before the folder counts as foreign.
pub const MAX_ENTRIES: usize = 256;
/// A baseline file larger than this is refused.
pub const BASELINE_CAP: u64 = 64 * 1024;

/// The S4 proxy denylist (`lbench_lab::plan::PROXY_DENYLIST`, equality is a
/// test): names in `bin\` that load into larp even with `LARP_NO_MODS=1`.
/// It already holds `xinput1_4.dll` and `winmm.dll` (R1-13).
pub const PROXY_DENYLIST: [&str; 14] = [
    "dxgi.dll",
    "d3d11.dll",
    "d3d12.dll",
    "dinput8.dll",
    "version.dll",
    "winmm.dll",
    "wininet.dll",
    "winhttp.dll",
    "dbghelp.dll",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "nvngx.dll",
    "opengl32.dll",
    "d3d9.dll",
];

/// Host facts for `vh state`, read once in `main` (tests inject the struct;
/// nothing calls `set_var`).
#[derive(Debug, Clone, Default)]
pub struct VhEnv {
    pub host: HostEnv,
    /// The temp folder ViceHook's `GetTempPathW` would use (TMP, then TEMP).
    pub temp: Option<PathBuf>,
}

impl VhEnv {
    /// The real environment. `GetTempPathW` reads TMP, then TEMP; so does this.
    pub fn from_process() -> VhEnv {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        VhEnv { host: sys::host_env(), temp: var("TMP").or_else(|| var("TEMP")) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FolderState {
    Absent,
    Empty,
    Pinned,
    Foreign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Verdict {
    Clean,
    Installed,
    Foreign,
}

impl Verdict {
    pub fn exit(self) -> u8 {
        match self {
            Verdict::Clean | Verdict::Installed => 0,
            Verdict::Foreign => 3,
        }
    }
}

/// `%TEMP%\ViceHook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TempState {
    Absent,
    /// A plain, empty folder.
    Empty,
    /// Anything else: entries inside, a file, a reparse point.
    Present,
    /// No temp folder is known (fail closed: not clean).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Folder {
    /// `root_mods`, `root_bin_mods` or `localappdata_larp_mods`.
    pub label: &'static str,
    pub state: FolderState,
    pub entries: usize,
    /// Why it is foreign (codes only).
    pub reasons: Vec<&'static str>,
    /// `<root>\mods` only: `SCRIPT_ARMED`, `LOGS_PRESENT`, `VH_EXTRA_OUTPUT`.
    pub flags: Vec<&'static str>,
    #[serde(skip)]
    pub path: Option<PathBuf>,
    /// Names of foreign entries (private: may be anything).
    #[serde(skip)]
    pub foreign_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForeignLoader {
    /// `bin_proxy` or `mfg_folder`.
    pub what: &'static str,
    /// The proxy DLL name, or the fixed label of the MFG folder.
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Build {
    BuildKnown,
    BuildUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BaselineStatus {
    NotChecked,
    BinBaselineMatch,
    BinBaselineMismatch,
    BinBaselineMissing,
    BinBaselineInvalid,
}

/// One `bin\` DLL on the denylist: lowercase name and SHA-256 (`None` when
/// the entry is not a plain regular file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BinEntry {
    pub name: String,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BinBaseline {
    pub schema: String,
    pub files: Vec<BinEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub verdict: Verdict,
    pub folders: Vec<Folder>,
    pub script_armed: bool,
    pub script_sha256: Option<String>,
    /// Verdict-independent findings: `FOREIGN_LOADER`, `TEMP_VICEHOOK_PRESENT`, …
    pub flags: Vec<&'static str>,
    pub foreign_loaders: Vec<ForeignLoader>,
    pub temp_vicehook: TempState,
    pub build: Build,
    /// Why the build is unknown (`GAME_DIR_MISSING`, `GAME_EXE_MISSING`,
    /// `GAME_EXE_UNREADABLE`, `TIMESTAMP_DIFFERS`).
    pub build_reason: Option<&'static str>,
    pub game_time_date_stamp: Option<u32>,
    pub bin_baseline: BaselineStatus,
    /// The `bin\` denylist DLLs found now (names and hashes, shareable).
    pub bin_dlls: Vec<BinEntry>,
}

/// Why `vh state` could not run at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateRefuse {
    /// `--package` failed the path rules or is not a larp package (exit 2).
    PackageInvalid,
    /// The package path goes through a reparse point (exit 3).
    PackageReparse,
}

impl StateRefuse {
    pub fn code(&self) -> &'static str {
        match self {
            StateRefuse::PackageInvalid => "VH_PACKAGE_INVALID",
            StateRefuse::PackageReparse => "VH_PACKAGE_REPARSE",
        }
    }
    pub fn exit(&self) -> u8 {
        match self {
            StateRefuse::PackageInvalid => 2,
            StateRefuse::PackageReparse => 3,
        }
    }
    pub fn message(&self) -> &'static str {
        match self {
            StateRefuse::PackageInvalid => "--package must be an absolute path on a fixed drive to a larp package (a folder holding bin\\larp.exe and BUILD.txt or game-dir.txt)",
            StateRefuse::PackageReparse => "the package path goes through a junction, symbolic link or cloud placeholder",
        }
    }
}

/// Path form rules shared by `--package` and `--bin-baseline`.
fn path_form_ok(p: &Path) -> bool {
    let Some(s) = p.to_str() else { return false };
    if validate_fixed_path(s, &mut sys::drive_is_fixed).is_err() || s.trim() != s {
        return false;
    }
    s[3..].split(['\\', '/']).all(|c| !(c.is_empty() || c == "." || c.ends_with('.') || c.ends_with(' ')))
}

/// No reparse / offline / recall entry on any existing component of `p`.
fn no_reparse_components(p: &Path) -> bool {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if let Some(m) = fsread::meta(&cur) {
            if m.file_attributes() & ATTR_SKIP != 0 {
                return false;
            }
        }
    }
    true
}

/// `--package` like S1: path rules, no reparse on the way, a package shape.
pub fn check_package(p: &Path) -> Result<PathBuf, StateRefuse> {
    if !path_form_ok(p) {
        return Err(StateRefuse::PackageInvalid);
    }
    if !no_reparse_components(p) {
        return Err(StateRefuse::PackageReparse);
    }
    if !fsread::is_plain_dir(p) || !scan::is_package(p) {
        return Err(StateRefuse::PackageInvalid);
    }
    Ok(p.to_path_buf())
}

enum Listing {
    Absent,
    /// Not a plain folder (a file, reparse point, offline entry).
    NotPlain,
    Unreadable,
    Entries { list: Vec<(String, PathBuf, EntryKind)>, truncated: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Dir,
    /// Reparse, offline, recall, or unreadable metadata.
    Other,
}

/// List `dir` (metadata only, never following a reparse point). `base` is a
/// folder already checked; every component between `base` and `dir` must be a
/// plain folder (a reparse component makes the listing `NotPlain`).
fn list(base: &Path, dir: &Path) -> Listing {
    let Ok(rel) = dir.strip_prefix(base) else { return Listing::NotPlain };
    let mut cur = base.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match fsread::meta(&cur) {
            None => return Listing::Absent,
            Some(m) if !m.is_dir() || m.file_attributes() & ATTR_SKIP != 0 => return Listing::NotPlain,
            Some(_) => {}
        }
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return Listing::Unreadable };
    let mut list = Vec::new();
    let mut truncated = false;
    for e in rd {
        if list.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(e) = e else {
            list.push(("?".into(), dir.to_path_buf(), EntryKind::Other));
            continue;
        };
        let p = e.path();
        let kind = match fsread::meta(&p) {
            Some(m) if m.file_attributes() & ATTR_SKIP != 0 => EntryKind::Other,
            Some(m) if m.is_file() => EntryKind::File,
            Some(m) if m.is_dir() => EntryKind::Dir,
            _ => EntryKind::Other,
        };
        list.push((e.file_name().to_string_lossy().into_owned(), p, kind));
    }
    Listing::Entries { list, truncated }
}

fn folder(label: &'static str, path: Option<PathBuf>) -> Folder {
    Folder { label, state: FolderState::Absent, entries: 0, reasons: Vec::new(), flags: Vec::new(), path, foreign_names: Vec::new() }
}

fn push(v: &mut Vec<&'static str>, c: &'static str) {
    if !v.contains(&c) {
        v.push(c);
    }
}

/// `<root>\bin\mods` or `%LOCALAPPDATA%\larp\mods`: absent, empty, or foreign.
fn other_folder(label: &'static str, base: Option<&Path>, dir: Option<PathBuf>) -> Folder {
    let mut f = folder(label, dir.clone());
    let (Some(base), Some(dir)) = (base, dir) else {
        f.state = FolderState::Foreign;
        push(&mut f.reasons, "LOCATION_UNKNOWN");
        return f;
    };
    match list(base, &dir) {
        Listing::Absent => f.state = FolderState::Absent,
        Listing::NotPlain => {
            f.state = FolderState::Foreign;
            push(&mut f.reasons, "NOT_A_PLAIN_FOLDER");
        }
        Listing::Unreadable => {
            f.state = FolderState::Foreign;
            push(&mut f.reasons, "UNREADABLE");
        }
        Listing::Entries { list, truncated } => {
            f.entries = list.len();
            if truncated {
                push(&mut f.reasons, "SCAN_TRUNCATED");
            }
            for (name, _, kind) in &list {
                let lower = name.to_lowercase();
                push(
                    &mut f.reasons,
                    match kind {
                        EntryKind::Other => "REPARSE_ENTRY",
                        EntryKind::Dir => "SUBFOLDER",
                        EntryKind::File if lower.ends_with(".dll") || lower.ends_with(".asi") => "LOADABLE_FILE",
                        EntryKind::File => "FOREIGN_FILE",
                    },
                );
                f.foreign_names.push(name.clone());
            }
            f.state = if list.is_empty() && !truncated { FolderState::Empty } else { FolderState::Foreign };
        }
    }
    f
}

/// What `<root>\mods` held besides foreign entries.
#[derive(Default)]
struct RootMods {
    script_sha256: Option<String>,
}

/// `<root>\mods`: absent, empty, pinned, or foreign.
fn root_mods(root: &Path, pin: &Pin, rm: &mut RootMods) -> Folder {
    let dir = root.join("mods");
    let mut f = folder("root_mods", Some(dir.clone()));
    match list(root, &dir) {
        Listing::Absent => f.state = FolderState::Absent,
        Listing::NotPlain => {
            f.state = FolderState::Foreign;
            push(&mut f.reasons, "NOT_A_PLAIN_FOLDER");
        }
        Listing::Unreadable => {
            f.state = FolderState::Foreign;
            push(&mut f.reasons, "UNREADABLE");
        }
        Listing::Entries { list, truncated } => {
            f.entries = list.len();
            if truncated {
                push(&mut f.reasons, "SCAN_TRUNCATED");
            }
            let mut dll_ok = false;
            for (name, p, kind) in &list {
                let lower = name.to_lowercase();
                let known = matches!(lower.as_str(), "vicehook.dll" | "viceconsole.run" | "vicehook.log" | "viceconsole.log" | "vicetrace.log" | "viceoverlay.png");
                if !known || *kind != EntryKind::File {
                    push(
                        &mut f.reasons,
                        match kind {
                            EntryKind::Other => "REPARSE_ENTRY",
                            EntryKind::Dir => "SUBFOLDER",
                            EntryKind::File if lower.ends_with(".dll") || lower.ends_with(".asi") => "LOADABLE_FILE",
                            EntryKind::File => "FOREIGN_FILE",
                        },
                    );
                    f.foreign_names.push(name.clone());
                    continue;
                }
                match lower.as_str() {
                    "vicehook.dll" => match verify::verify_with(p, pin) {
                        Ok(_) => dll_ok = true,
                        Err(e) => {
                            push(
                                &mut f.reasons,
                                match e {
                                    VhRefuse::HashMismatch { .. } => "DLL_HASH_MISMATCH",
                                    VhRefuse::PeUnexpected(_) => "DLL_PE_UNEXPECTED",
                                    _ => "DLL_UNREADABLE",
                                },
                            );
                            f.foreign_names.push(name.clone());
                        }
                    },
                    "viceconsole.run" => {
                        push(&mut f.flags, "SCRIPT_ARMED");
                        match fsread::sha256_file(p, None) {
                            Ok((h, _)) => rm.script_sha256 = Some(h),
                            Err(_) => push(&mut f.reasons, "SCRIPT_UNREADABLE"),
                        }
                    }
                    "vicehook.log" | "viceconsole.log" => push(&mut f.flags, "LOGS_PRESENT"),
                    _ => push(&mut f.flags, "VH_EXTRA_OUTPUT"),
                }
            }
            if list.is_empty() && !truncated {
                f.state = FolderState::Empty;
            } else if dll_ok && f.reasons.is_empty() {
                f.state = FolderState::Pinned;
            } else {
                if !dll_ok && f.reasons.is_empty() {
                    push(&mut f.reasons, "NO_PINNED_DLL");
                }
                f.state = FolderState::Foreign;
            }
        }
    }
    f
}

fn temp_state(env: &VhEnv) -> TempState {
    let Some(t) = &env.temp else { return TempState::Unknown };
    if !no_reparse_components(t) {
        return TempState::Unknown;
    }
    let d = t.join("ViceHook");
    match fsread::meta(&d) {
        None => TempState::Absent,
        Some(m) if !m.is_dir() || m.file_attributes() & ATTR_SKIP != 0 => TempState::Present,
        Some(_) => match std::fs::read_dir(&d) {
            Ok(mut rd) => {
                if rd.next().is_none() {
                    TempState::Empty
                } else {
                    TempState::Present
                }
            }
            Err(_) => TempState::Present,
        },
    }
}

/// R1-3: the MFG unlocker folders larp consults when `mfg_asked()`.
fn mfg_folders(root: &Path, la: Option<&Path>) -> Vec<(&'static str, PathBuf, PathBuf)> {
    let mut v = vec![("root_bin_mfg", root.to_path_buf(), root.join("bin").join("mfg")), ("root_mfg", root.to_path_buf(), root.join("mfg"))];
    if let Some(la) = la {
        for (label, a, b) in [
            ("localappdata_larp_mfg", "larp", "mfg"),
            ("localappdata_larp_mfg_unlocker", "larp", "mfg-unlocker"),
            ("localappdata_darner_mfg", "darner", "mfg"),
            ("localappdata_darner_mfg_unlocker", "darner", "mfg-unlocker"),
        ] {
            v.push((label, la.to_path_buf(), la.join(a).join(b)));
        }
    }
    v
}

/// The `bin\` DLLs on the proxy denylist, with their hashes (R1-13).
pub fn bin_dlls(root: &Path) -> Vec<BinEntry> {
    let bin = root.join("bin");
    let mut out = Vec::new();
    for name in PROXY_DENYLIST {
        let p = bin.join(name);
        if !fsread::exists_nofollow(&p) {
            continue;
        }
        let sha256 = if fsread::is_plain_file(&p) { fsread::sha256_file(&p, None).ok().map(|(h, _)| h) } else { None };
        out.push(BinEntry { name: name.to_string(), sha256 });
    }
    out
}

fn build_of(root: &Path) -> (Build, Option<&'static str>, Option<u32>) {
    let unknown = |r| (Build::BuildUnknown, Some(r), None);
    let Ok(b) = fsread::read_capped(&root.join("game-dir.txt"), fsread::TEXT_CAP) else { return unknown("GAME_DIR_MISSING") };
    let Some(t) = fsread::decode_text(&b) else { return unknown("GAME_DIR_MISSING") };
    let line = t.lines().next().unwrap_or("").trim().to_string();
    let Ok(gd) = validate_fixed_path(&line, &mut sys::drive_is_fixed) else { return unknown("GAME_DIR_MISSING") };
    // As S1: the game folder must be a plain folder, with no reparse point
    // on the way (the exe itself is opened only if it is a plain file).
    let gd = PathBuf::from(gd);
    if !fsread::is_plain_dir(&gd) || !no_reparse_components(&gd) {
        return unknown("GAME_DIR_MISSING");
    }
    let exe = gd.join(GAME_EXE_NAME);
    if !fsread::exists_nofollow(&exe) {
        return unknown("GAME_EXE_MISSING");
    }
    match pe::image_facts_file(&exe) {
        Ok(f) if f.time_date_stamp == VH_KNOWN_BUILD => (Build::BuildKnown, None, Some(f.time_date_stamp)),
        Ok(f) => (Build::BuildUnknown, Some("TIMESTAMP_DIFFERS"), Some(f.time_date_stamp)),
        Err(_) => unknown("GAME_EXE_UNREADABLE"),
    }
}

/// Read and check a baseline file (R1-13).
pub fn read_baseline(p: &Path) -> Result<BinBaseline, BaselineStatus> {
    if !path_form_ok(p) || !no_reparse_components(p) {
        return Err(BaselineStatus::BinBaselineInvalid);
    }
    let b = match fsread::read_capped(p, BASELINE_CAP) {
        Ok(b) => b,
        Err(fsread::ReadErr::Missing) => return Err(BaselineStatus::BinBaselineMissing),
        Err(_) => return Err(BaselineStatus::BinBaselineInvalid),
    };
    let bl: BinBaseline = serde_json::from_slice(&b).map_err(|_| BaselineStatus::BinBaselineInvalid)?;
    let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    let ok = bl.schema == BASELINE_SCHEMA
        && bl.files.len() <= PROXY_DENYLIST.len()
        && bl.files.iter().all(|e| PROXY_DENYLIST.contains(&e.name.as_str()) && e.sha256.as_deref().is_none_or(hex64))
        && bl.files.iter().enumerate().all(|(i, e)| bl.files[..i].iter().all(|x| x.name != e.name));
    if ok {
        Ok(bl)
    } else {
        Err(BaselineStatus::BinBaselineInvalid)
    }
}

/// Set equality of the baseline and the current `bin\` denylist DLLs. An
/// entry without a hash (not a plain regular file, e.g. a junction or a
/// folder named like a DLL) on either side never matches: its content
/// cannot be compared, so it is reported as a mismatch (fail closed).
pub fn compare_baseline(bl: &BinBaseline, now: &[BinEntry]) -> BaselineStatus {
    if bl.files.iter().chain(now).any(|e| e.sha256.is_none()) {
        return BaselineStatus::BinBaselineMismatch;
    }
    let mut a = bl.files.clone();
    let mut b = now.to_vec();
    a.sort_by(|x, y| x.name.cmp(&y.name));
    b.sort_by(|x, y| x.name.cmp(&y.name));
    if a == b {
        BaselineStatus::BinBaselineMatch
    } else {
        BaselineStatus::BinBaselineMismatch
    }
}

/// The state of `root` (already checked with [`check_package`]).
pub fn state(root: &Path, env: &VhEnv, pin: &Pin, baseline: Option<&Path>) -> Report {
    let la = env.host.local_appdata.as_deref();
    let mut rm = RootMods::default();
    let f_root = root_mods(root, pin, &mut rm);
    let f_bin = other_folder("root_bin_mods", Some(root), Some(root.join("bin").join("mods")));
    let la_ok = la.filter(|l| no_reparse_components(l));
    let f_la = other_folder("localappdata_larp_mods", la_ok, la_ok.map(|l| l.join("larp").join("mods")));
    let temp = temp_state(env);

    let mut flags = Vec::new();
    let mut loaders = Vec::new();
    let bin = bin_dlls(root);
    for e in &bin {
        loaders.push(ForeignLoader { what: "bin_proxy", name: e.name.clone() });
    }
    for (label, base, dir) in mfg_folders(root, la_ok) {
        let hit = match list(&base, &dir) {
            Listing::Absent => false,
            Listing::Entries { list, truncated } => !list.is_empty() || truncated,
            Listing::NotPlain | Listing::Unreadable => true,
        };
        if hit {
            loaders.push(ForeignLoader { what: "mfg_folder", name: label.to_string() });
        }
    }
    if !loaders.is_empty() {
        push(&mut flags, "FOREIGN_LOADER");
    }
    match temp {
        TempState::Absent => {}
        TempState::Empty => push(&mut flags, "TEMP_VICEHOOK_EMPTY"),
        TempState::Present => push(&mut flags, "TEMP_VICEHOOK_PRESENT"),
        TempState::Unknown => push(&mut flags, "TEMP_UNKNOWN"),
    }

    let quiet = |f: &Folder| matches!(f.state, FolderState::Absent | FolderState::Empty);
    let verdict = if temp != TempState::Absent || !quiet(&f_bin) || !quiet(&f_la) {
        Verdict::Foreign
    } else if quiet(&f_root) {
        Verdict::Clean
    } else if f_root.state == FolderState::Pinned {
        Verdict::Installed
    } else {
        Verdict::Foreign
    };
    let (build, build_reason, ts) = build_of(root);
    let bin_baseline = match baseline {
        None => BaselineStatus::NotChecked,
        Some(p) => match read_baseline(p) {
            Ok(bl) => compare_baseline(&bl, &bin),
            Err(s) => s,
        },
    };
    let script_armed = f_root.flags.contains(&"SCRIPT_ARMED");
    Report {
        schema: STATE_SCHEMA,
        verdict,
        folders: vec![f_root, f_bin, f_la],
        script_armed,
        script_sha256: rm.script_sha256,
        flags,
        foreign_loaders: loaders,
        temp_vicehook: temp,
        build,
        build_reason,
        game_time_date_stamp: ts,
        bin_baseline,
        bin_dlls: bin,
    }
}

/// The private part (`--include-private`): paths and foreign entry names.
pub fn private_json(root: &Path, r: &Report) -> serde_json::Value {
    serde_json::json!({
        "package": root.to_string_lossy(),
        "folders": r.folders.iter().map(|f| serde_json::json!({
            "label": f.label,
            "path": f.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "foreign_names": f.foreign_names,
        })).collect::<Vec<_>>(),
    })
}

/// Human report (labels, codes, counts; no path).
pub fn human(r: &Report) -> String {
    let word = |s: FolderState| match s {
        FolderState::Absent => "ABSENT",
        FolderState::Empty => "EMPTY",
        FolderState::Pinned => "PINNED",
        FolderState::Foreign => "FOREIGN",
    };
    let v = match r.verdict {
        Verdict::Clean => "CLEAN",
        Verdict::Installed => "INSTALLED",
        Verdict::Foreign => "FOREIGN",
    };
    let mut o = format!("ViceHook state: {v}\n");
    for f in &r.folders {
        o.push_str(&format!("  {}: {} ({} entries)", f.label, word(f.state), f.entries));
        let extra: Vec<&str> = f.flags.iter().chain(&f.reasons).copied().collect();
        if !extra.is_empty() {
            o.push_str(&format!(" [{}]", extra.join(", ")));
        }
        o.push('\n');
    }
    if let Some(h) = &r.script_sha256 {
        o.push_str(&format!("  ViceConsole.run sha256 {h}\n"));
    }
    o.push_str(&format!("  %TEMP%\\ViceHook: {}\n", serde_json::to_value(r.temp_vicehook).ok().and_then(|x| x.as_str().map(String::from)).unwrap_or_default()));
    let b = match r.build {
        Build::BuildKnown => "BUILD_KNOWN".to_string(),
        Build::BuildUnknown => format!("BUILD_UNKNOWN ({})", r.build_reason.unwrap_or("?")),
    };
    o.push_str(&format!("  game build: {b}\n"));
    for l in &r.foreign_loaders {
        o.push_str(&format!("  FOREIGN_LOADER {}: {} (loads even with LARP_NO_MODS=1)\n", l.what, l.name));
    }
    if r.bin_baseline != BaselineStatus::NotChecked {
        o.push_str(&format!("  bin baseline: {}\n", serde_json::to_value(r.bin_baseline).ok().and_then(|x| x.as_str().map(String::from)).unwrap_or_default()));
    }
    o
}

/// Why `--write-bin-baseline` did not write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteErr {
    /// `--out` is missing, not a plain folder, or fails the guard (exit 2 / 3).
    OutDir(&'static str),
    /// The out folder or an ancestor fails the R4-1 ACL rule (exit 3).
    WeakAcl,
    /// `bin-baseline.json` is already there (exit 3); nothing replaced.
    Exists,
    /// The privacy self-test hit (exit 4); nothing written.
    Privacy,
    /// A denylist entry in `bin\` is not a plain file, so it has no hash
    /// and the baseline could never match (exit 3); nothing written.
    Unhashable,
    /// Staging or promotion failed (exit 3).
    Io,
}

impl WriteErr {
    pub fn code(&self) -> &'static str {
        match *self {
            WriteErr::OutDir(c) => c,
            WriteErr::WeakAcl => "VH_OUT_DIR_WEAK_ACL",
            WriteErr::Exists => "VH_BASELINE_EXISTS",
            WriteErr::Privacy => "PRIVACY_SELF_TEST",
            WriteErr::Unhashable => "VH_BASELINE_UNHASHABLE",
            WriteErr::Io => "VH_BASELINE_WRITE_FAILED",
        }
    }
    pub fn exit(&self) -> u8 {
        match *self {
            WriteErr::OutDir("VH_OUT_DIR_MISSING") => 2,
            WriteErr::Privacy => 4,
            _ => 3,
        }
    }
}

/// The baseline document for the current `bin\` (R1-13).
pub fn baseline_bytes(now: &[BinEntry]) -> Vec<u8> {
    let mut files = now.to_vec();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let bl = BinBaseline { schema: BASELINE_SCHEMA.into(), files };
    let mut v = serde_json::to_vec_pretty(&bl).expect("serialize");
    v.push(b'\n');
    v
}

/// R1-13 `--write-bin-baseline --out DIR`: write `bin-baseline.json` through
/// `out.rs` (guard, R4-1 ACL rule on `DIR` and its ancestors, protected
/// staging, `create_new`, promote without replacing).
pub fn write_baseline(out_dir: &Path, root: &Path, env: &VhEnv, bytes: &[u8]) -> Result<(), WriteErr> {
    use lbench_presentmon::acl::{check_pm_out_dir, OutDirKind};
    match serde_json::from_slice::<BinBaseline>(bytes) {
        Ok(bl) if bl.files.iter().all(|e| e.sha256.is_some()) => {}
        Ok(_) => return Err(WriteErr::Unhashable),
        Err(_) => return Err(WriteErr::Io),
    }
    let needles = sys::host_needles(&env.host);
    if !needles.self_test(bytes).is_empty() {
        return Err(WriteErr::Privacy);
    }
    let roots = guard::protected_roots(&env.host, Some(root));
    let r = guard::check_target(out_dir, &roots).map_err(|_| WriteErr::OutDir("VH_OUT_DIR_REFUSED"))?;
    let d = r.as_path().to_path_buf();
    if !fsread::is_plain_dir(&d) {
        return Err(WriteErr::OutDir("VH_OUT_DIR_MISSING"));
    }
    check_pm_out_dir(&d, OutDirKind::Explicit).map_err(|_| WriteErr::WeakAcl)?;
    if fsread::exists_nofollow(&d.join(BASELINE_NAME)) {
        return Err(WriteErr::Exists);
    }
    let mut st = out::create_staging_protected(&d, &roots).map_err(|_| WriteErr::Io)?;
    if st.write(BASELINE_NAME, bytes).is_err() {
        st.discard();
        return Err(WriteErr::Io);
    }
    match st.promote() {
        Ok(_) => Ok(()),
        Err(out::OutErr::DestinationExists(_)) => Err(WriteErr::Exists),
        Err(_) => Err(WriteErr::Io),
    }
}
