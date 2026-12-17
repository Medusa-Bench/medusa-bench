// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench vh state --package <root>` (PLAN-S6 §6.1, R1-2, R1-3, R1-13):
//! read-only report of whether a larp package and all three mods search
//! folders are clean, hold exactly the pinned ViceHook files, or hold
//! anything foreign. Metadata and reads only; nothing is opened for write.
//! The only write is the optional `--write-bin-baseline`, through
//! `mbench_detect::out` (SR11).
//!
//! Folders (larp's scan order), from the runtime profile (V1-0): the
//! profile's `mods.package_dirs` (`<root>\mods`, `<root>\bin\mods`) then its
//! `mods.per_user_load_dirs` (`%LOCALAPPDATA%\larp\mods`). Each is `ABSENT`,
//! `EMPTY`, `PINNED` (only the first package folder, `<root>\mods`: the pinned
//! `ViceHook.dll`, optionally `ViceConsole.run` and the ViceHook output files)
//! or `FOREIGN`.
//!
//! Verdict: `CLEAN` (all three absent or empty, no `%TEMP%\ViceHook`),
//! `INSTALLED` (`<root>\mods` pinned, the other two absent or empty, no
//! `%TEMP%\ViceHook`), else `FOREIGN` (exit 3).
//!
//! Shareable output holds labels, codes, counts and hashes only; paths and
//! foreign entry names are private (`--include-private`).
//!
//! V1-P (SECV1-2, SECV1-7, SECV1P): the **arm gate**. `vh state --arm
//! <none|vicehook>` evaluates, after the empty-pins check, clauses (a)-(f)
//! in that fixed order against the compiled-in test-copy pins
//! (`mbench_runtime::pins`); every clause is evaluated, `failed_clause` is
//! the first failure and `failed_clauses` all of them. Without `--arm` the
//! gate is `NOT_EVALUATED`, `bin_manifest` is `null` and nothing is hashed.
//! The gate never reads `%LOCALAPPDATA%` baseline files and takes no mask.
//! S-TESTER amends this for the per-copy record only (`record.rs`, path B):
//! when path A does not PROCEED, the gate reads the protected record of the
//! configured copy; path A itself still reads nothing per-user.
//!
//! V1-1G (G-A1, SECV1G-1/-6): arm `sweep` = arm `none` (verdict `CLEAN`,
//! (b)-(e) unchanged) except that clause (f) checks `bin\OptiScaler.ini` in
//! the masked form: read once by handle into one buffer; no NUL or bare CR
//! (`INI_UNSAFE_BYTES`); unambiguous (`INI_AMBIGUOUS`); every key of the
//! compiled `OPTISCALER_SWEEP_MASK` present once (`INI_KEY_MISSING`) with a
//! safe in-domain value (`SWEEP_MASK_VALUE`); then the masked SHA-256 equals
//! the embedded `optiscaler_ini_sweep_masked` pin (absent:
//! `SWEEP_MASK_UNPINNED`). `fakenvapi.ini` stays whole-file. The mask is
//! compiled in; the gate still takes no mask input.

use crate::manifest;
use crate::pin::{Pin, VH_KNOWN_BUILD};
use crate::verify::{self, VhRefuse};
use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_detect::paths::validate_fixed_path;
use mbench_detect::scan::{self, HostEnv};
use mbench_detect::{guard, out, pe, sys, GAME_EXE_NAME};
use mbench_runtime::{larp, DirBase, LabeledDir, TestCopyPins};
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

// The proxy denylist is the runtime profile's `proxy_slots` role (V1-0,
// SECV1-0-3): names in `bin\` that load into larp even with mods off. The lab
// plan reads the same accessor; there is no second copy.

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
    /// V1-4 (PV14-8): every `INSTALLED` condition, plus the Director `.asi`
    /// whose sha256 equals the pin, at most one plan, and no
    /// `ViceConsole.run`.
    PinnedDirector,
    Foreign,
}

impl Verdict {
    pub fn exit(self) -> u8 {
        match self {
            Verdict::Clean | Verdict::Installed | Verdict::PinnedDirector => 0,
            Verdict::Foreign => 3,
        }
    }
}

/// V1-4 (PV14-8, SECV14-11): the three Director names in `<root>\mods`.
pub const DIRECTOR_ASI: &str = "lbench-director.asi";
pub const DIRECTOR_PLAN: &str = "lbench-director.lbplan";
pub const DIRECTOR_LOG: &str = "lbench-director.log";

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
    /// V1-P: the arm gate (`NOT_EVALUATED` without `--arm`).
    pub arm_gate: ArmGate,
    /// V1-P clause (d): counts and codes only (`null` without `--arm`).
    pub bin_manifest: Option<BinManifest>,
    /// V1-P (SECV1P-11): the title exe path `build_of` validated (private).
    #[serde(skip)]
    pub title_path: Option<PathBuf>,
}

/// The arm a gate is evaluated for (closed enum; V1-4 adds `director`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arm {
    /// An unarmed launch: the verdict must be `CLEAN`.
    None,
    /// The S6c ViceHook arm: the verdict must be `INSTALLED`.
    Vicehook,
    /// V1-1G: a sweep launch: the verdict must be `CLEAN`; clause (f) checks
    /// `OptiScaler.ini` in the compiled masked form.
    Sweep,
    /// V1-4 (PV14-8): a Director launch before any Director file is
    /// copied: the verdict must be `CLEAN`.
    Director,
    /// V1-4 (PV14-8): the tool's post-copy re-check only: the verdict must
    /// be `PINNED_DIRECTOR`.
    #[serde(rename = "director-installed")]
    DirectorInstalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GateResult {
    Proceed,
    ArmGateRefused,
    NotEvaluated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArmGate {
    pub arm: Option<Arm>,
    pub result: GateResult,
    /// The first failed clause (`pins`, `a`..`f`).
    pub failed_clause: Option<&'static str>,
    /// Every failed clause, in evaluation order.
    pub failed_clauses: Vec<&'static str>,
    /// V1-1G: the arm `sweep` clause (f) code (`SWEEP_MASK_UNPINNED`,
    /// `INI_UNSAFE_BYTES`, `INI_AMBIGUOUS`, `INI_KEY_MISSING`,
    /// `SWEEP_MASK_VALUE`, `SWEEP_MASK_MISMATCH`). Always empty for arms
    /// `none`/`vicehook`, and then not serialised (V1-P output unchanged).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<&'static str>,
    /// S-TESTER (R3): `pinned` (path A), `recorded` (path B) or `none`.
    /// Set by [`state_with_gate`]; absent without `--arm`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_tier: Option<crate::record::TrustTier>,
    /// S-TESTER (R3): the copy record state (`NOT_APPLICABLE` for path A).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_record: Option<crate::record::RecordState>,
    /// S-TESTER: why path B did not proceed (`COPY_RECORD_MISSING`, …).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub record_codes: Vec<&'static str>,
    /// S-TESTER (rule 9): the first 12 hex digits of the record digest, for a
    /// `recorded` copy only (shareable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_digest12: Option<String>,
    /// S-TESTER: the named difference from the record (private).
    #[serde(skip)]
    pub record_diff: Vec<String>,
    /// S-GENERIC (G4): `profiled` (pinned, or a v1 record) or `inferred` (a
    /// v2 record); set only when the gate PROCEEDs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_facts: Option<&'static str>,
    /// S-GENERIC (G4): the engine exe file name the gate accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_exe: Option<String>,
    /// S-GENERIC v2 (R5): the engine family stem, from the CONSENTED record
    /// (`larp` for a pinned copy and a v1 record); set with `launch_facts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_stem: Option<String>,
    /// S-GENERIC (G4): the generic launch block (v2 record only), built from
    /// the consented record by the compiled `generic_block` (private).
    #[serde(skip)]
    pub generic_block_json: Option<String>,
}

impl ArmGate {
    pub fn not_evaluated() -> ArmGate {
        ArmGate::new(None, GateResult::NotEvaluated, Vec::new(), Vec::new())
    }

    /// A gate result without the S-TESTER fields (filled by [`state_with_gate`]).
    pub fn new(arm: Option<Arm>, result: GateResult, failed_clauses: Vec<&'static str>, codes: Vec<&'static str>) -> ArmGate {
        ArmGate { arm, result, failed_clause: failed_clauses.first().copied(), failed_clauses, codes, trust_tier: None, copy_record: None, record_codes: Vec::new(), record_digest12: None, record_diff: Vec::new(), launch_facts: None, engine_exe: None, engine_stem: None, generic_block_json: None }
    }
}

/// Clause (d)'s shareable summary: counts, codes and the pins digest. The
/// names behind `extra`, `missing` and `changed` are private (SECV1P-10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BinManifest {
    pub pins_digest: String,
    pub pinned: usize,
    pub matched: usize,
    pub extra: usize,
    pub missing: usize,
    pub changed: usize,
    pub mutable_skipped: usize,
    pub codes: Vec<&'static str>,
    #[serde(skip)]
    pub extra_names: Vec<String>,
    #[serde(skip)]
    pub missing_names: Vec<String>,
    #[serde(skip)]
    pub changed_names: Vec<String>,
    #[serde(skip)]
    pub bad_names: Vec<String>,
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
    if !fsread::is_plain_dir(p) || !(scan::is_package(p) || generic_package(p)) {
        return Err(StateRefuse::PackageInvalid);
    }
    Ok(p.to_path_buf())
}

/// S-GENERIC (rule 12): a marked benchmark copy in the bin layout whose
/// engine exe is not `larp.exe`: `bin\` a plain folder, `game-dir.txt` a
/// plain file (BUILD.txt may be absent), the copy marker present, and at
/// least one plain top-level `bin\*.exe` with a generic engine name. This
/// only lets the copy be looked at; the gate then needs a consented v2
/// record that names the exact exe and its hash.
fn generic_package(p: &Path) -> bool {
    let bin = p.join("bin");
    fsread::is_plain_dir(&bin)
        && fsread::is_plain_file(&p.join("game-dir.txt"))
        && mbench_detect::config::read_marker(p).is_some()
        && std::fs::read_dir(&bin).is_ok_and(|rd| {
            rd.take(4096).flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                mbench_runtime::compat::generic_exe_shape_ok(&n) && fsread::is_plain_file(&e.path())
            })
        })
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
    /// V1-4: the pinned Director `.asi` is present (hash matched) and no
    /// `ViceConsole.run` is.
    director: bool,
}

/// `<root>\mods` (the profile's first `package_dirs` entry): absent, empty,
/// pinned, or foreign.
fn root_mods(root: &Path, d: &'static LabeledDir, pin: &Pin, rm: &mut RootMods) -> Folder {
    let dir = under(root, d.path.as_str());
    let mut f = folder(d.label.as_str(), Some(dir.clone()));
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
            let (mut has_asi, mut asi_ok, mut has_plan, mut has_log, mut has_run) = (false, false, false, false, false);
            for (name, p, kind) in &list {
                let lower = name.to_lowercase();
                let known = matches!(lower.as_str(), "vicehook.dll" | "viceconsole.run" | "vicehook.log" | "viceconsole.log" | "vicetrace.log" | "viceoverlay.png" | DIRECTOR_ASI | DIRECTOR_PLAN | DIRECTOR_LOG);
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
                    DIRECTOR_ASI => {
                        has_asi = true;
                        match pin.director_sha256 {
                            None => push(&mut f.reasons, "DIRECTOR_UNPINNED"),
                            Some(want) => match fsread::sha256_file(p, None) {
                                Ok((h, _)) if h == crate::pin::hex(&want) => asi_ok = true,
                                Ok(_) => push(&mut f.reasons, "DIRECTOR_HASH_MISMATCH"),
                                Err(_) => push(&mut f.reasons, "DIRECTOR_UNREADABLE"),
                            },
                        }
                    }
                    DIRECTOR_PLAN => has_plan = true,
                    DIRECTOR_LOG => {
                        has_log = true;
                        push(&mut f.flags, "LOGS_PRESENT");
                    }
                    "viceconsole.run" => {
                        has_run = true;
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
            // V1-4 (PV14-8): a Director name never stands alone or beside
            // a console script.
            if has_asi || has_plan || has_log {
                if has_run {
                    push(&mut f.reasons, "DIRECTOR_WITH_SCRIPT");
                }
                if !has_asi {
                    push(&mut f.reasons, "DIRECTOR_MISSING");
                }
            }
            rm.director = has_asi && asi_ok && !has_run;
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

/// `base` joined with a validated profile role path, one component at a time.
fn under(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for c in rel.split('\\') {
        p.push(c);
    }
    p
}

/// R1-3: the MFG unlocker folders larp consults when `mfg_asked()`: the
/// profile's `mods.mfg_dirs` role (exact names, never globs), in its order.
/// `%LOCALAPPDATA%` entries are skipped when that folder is unknown.
fn mfg_folders(root: &Path, la: Option<&Path>) -> Vec<(&'static str, PathBuf, PathBuf)> {
    let mut v = Vec::new();
    for d in larp().mods.mfg_dirs.iter() {
        let base = match d.base {
            DirBase::Package => root,
            DirBase::LocalAppData => match la {
                Some(la) => la,
                None => continue,
            },
        };
        v.push((d.label.as_str(), base.to_path_buf(), under(base, d.path.as_str())));
    }
    v
}

/// The `bin\` DLLs on the proxy denylist (profile `proxy_slots`), with
/// their hashes (R1-13).
pub fn bin_dlls(root: &Path) -> Vec<BinEntry> {
    let bin = root.join("bin");
    let mut out = Vec::new();
    for name in larp().proxy_slots.iter() {
        let name = name.as_str();
        let p = bin.join(name);
        if !fsread::exists_nofollow(&p) {
            continue;
        }
        let sha256 = if fsread::is_plain_file(&p) { fsread::sha256_file(&p, None).ok().map(|(h, _)| h) } else { None };
        out.push(BinEntry { name: name.to_string(), sha256 });
    }
    out
}

fn build_of(root: &Path) -> (Build, Option<&'static str>, Option<u32>, Option<PathBuf>) {
    let unknown = |r| (Build::BuildUnknown, Some(r), None, None);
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
        Ok(f) if f.time_date_stamp == VH_KNOWN_BUILD => (Build::BuildKnown, None, Some(f.time_date_stamp), Some(exe)),
        Ok(f) => (Build::BuildUnknown, Some("TIMESTAMP_DIFFERS"), Some(f.time_date_stamp), Some(exe)),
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
        && bl.files.len() <= larp().proxy_slots.len()
        && bl.files.iter().all(|e| larp().proxy_slots.has(&e.name) && e.sha256.as_deref().is_none_or(hex64))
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
    // Profile roles (V1-0): the first package folder is the hook-install
    // folder; every other package folder and every per-user folder must be
    // absent or empty.
    let mods = &larp().mods;
    let f_root = root_mods(root, &mods.package_dirs[0], pin, &mut rm);
    let la_ok = la.filter(|l| no_reparse_components(l));
    let mut others: Vec<Folder> = mods.package_dirs[1..].iter().map(|d| other_folder(d.label.as_str(), Some(root), Some(under(root, d.path.as_str())))).collect();
    others.extend(mods.per_user_load_dirs.iter().map(|d| other_folder(d.label.as_str(), la_ok, la_ok.map(|l| under(l, d.path.as_str())))));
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
    let verdict = if temp != TempState::Absent || !others.iter().all(quiet) {
        Verdict::Foreign
    } else if quiet(&f_root) {
        Verdict::Clean
    } else if f_root.state == FolderState::Pinned {
        if rm.director {
            Verdict::PinnedDirector
        } else {
            Verdict::Installed
        }
    } else {
        Verdict::Foreign
    };
    let (build, build_reason, ts, title_path) = build_of(root);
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
        folders: std::iter::once(f_root).chain(others).collect(),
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
        arm_gate: ArmGate::not_evaluated(),
        bin_manifest: None,
        title_path,
    }
}

/// E2-5: the title exe PE timestamp the gate requires.
pub const TITLE_TIME_DATE_STAMP: u32 = 0x6AF7_83D4;
const _: () = assert!(TITLE_TIME_DATE_STAMP == VH_KNOWN_BUILD);

/// The SHA-256 of the embedded pins document (the `pins_digest`).
pub fn pins_digest(json: &str) -> String {
    fsread::sha256_bytes(json.as_bytes())
}

/// `state` plus the arm gate for `arm` against `pins` (the library form of
/// `vh state --arm`; the binary passes the embedded pins).
pub fn state_with_gate(root: &Path, env: &VhEnv, pin: &Pin, baseline: Option<&Path>, arm: Arm, pins: &TestCopyPins, digest: &str) -> Report {
    let mut r = state(root, env, pin, baseline);
    let (mut g, m) = evaluate_gate(&r, root, arm, pins, digest);
    recorded_path(&mut g, &r, root, env, arm);
    r.arm_gate = g;
    r.bin_manifest = Some(m);
    r
}

/// S-TESTER rule 1: path A first (unchanged). Only when it does not PROCEED,
/// the pins are not empty and the arm is not `sweep` (R2), path B: the game
/// build (rule 3, no record and no consent can pass another build), then the
/// per-copy record, its consent, and the record clauses. The two paths are
/// never mixed per clause; nothing selects a path but this order.
fn recorded_path(g: &mut ArmGate, r: &Report, root: &Path, env: &VhEnv, arm: Arm) {
    use crate::record::{self, ReadErr, RecordState, TrustTier};
    if g.result == GateResult::Proceed {
        g.trust_tier = Some(TrustTier::Pinned);
        g.copy_record = Some(RecordState::NotApplicable);
        // S-GENERIC (G4): the launch facts for the run arms; the sweep arm
        // stays compiled-only and its output unchanged.
        if arm != Arm::Sweep {
            g.launch_facts = Some("profiled");
            g.engine_exe = Some(mbench_runtime::pins::larp_exe_folded());
            g.engine_stem = Some(mbench_runtime::compat::GENERIC_STEM.to_string());
        }
        return;
    }
    g.trust_tier = Some(TrustTier::None);
    g.copy_record = Some(RecordState::NotApplicable);
    if g.failed_clause == Some("pins") || arm == Arm::Sweep {
        return;
    }
    if r.game_time_date_stamp.is_some_and(|t| t != VH_KNOWN_BUILD) {
        g.record_codes.push("GAME_BUILD_DIFFERS");
        return;
    }
    let ctx = match record::context(root, env.host.local_appdata.as_deref()) {
        Ok(c) => c,
        Err(code) => {
            g.copy_record = Some(RecordState::Missing);
            g.record_codes.push(code);
            return;
        }
    };
    let (rec, dg) = match record::read_record(&ctx, r.title_path.as_deref()) {
        Ok(x) => x,
        Err(ReadErr::Missing) => {
            g.copy_record = Some(RecordState::Missing);
            g.record_codes.push("COPY_RECORD_MISSING");
            return;
        }
        Err(ReadErr::Untrusted(code)) => {
            g.copy_record = Some(RecordState::Missing);
            g.record_codes.push(code);
            return;
        }
    };
    // S-OPTI (F4): a run's preset edit of bin\OptiScaler.ini not restored yet is
    // reported before any record clause (Recover restores it); the record is compared only once it
    // is gone, so a difference that remains then is still COPY_RECORD_CHANGED.
    if record::opti_preset_pending(&ctx) {
        g.record_codes.push("OPTI_PRESET_PENDING");
        g.record_diff = vec!["pending: OptiScaler.ini (a run's preset edit; press Recover)".to_string()];
        return;
    }
    // S-GENERIC (G1): a blocked generic copy refuses every run until
    // `setup record-copy --accept` clears it.
    if rec.launch.is_some() {
        if let Some(reason) = record::generic_blocked(&ctx) {
            g.copy_record = Some(RecordState::Equal);
            g.record_codes.push("GENERIC_BLOCKED");
            g.record_diff = vec![reason];
            return;
        }
    }
    let (failed, diff) = record::evaluate_recorded(r, root, arm, &rec);
    let changed = failed.iter().any(|c| matches!(*c, "b" | "d" | "e" | "f"));
    g.record_diff = diff.lines();
    if changed {
        g.copy_record = Some(RecordState::Changed);
        g.record_codes.push("COPY_RECORD_CHANGED");
        return;
    }
    if !record::consented(&ctx, &dg) {
        g.copy_record = Some(RecordState::NoConsent);
        g.record_codes.push("COPY_CONSENT_MISSING");
        return;
    }
    g.copy_record = Some(RecordState::Equal);
    if !failed.is_empty() {
        // (a) or (c): the record matches, but the arm's verdict or a loader
        // refuses; the path A clauses stay as reported.
        g.record_codes.push("COPY_RECORD_CLAUSE");
        g.failed_clauses = failed;
        g.failed_clause = g.failed_clauses.first().copied();
        return;
    }
    g.result = GateResult::Proceed;
    g.failed_clause = None;
    g.failed_clauses = Vec::new();
    g.codes = Vec::new();
    g.trust_tier = Some(TrustTier::Recorded);
    g.record_digest12 = Some(dg[..crate::record::PREFIX_LEN].to_string());
    g.launch_facts = Some(rec.launch_facts());
    g.engine_exe = Some(rec.engine_exe_folded());
    g.engine_stem = Some(rec.launch.as_ref().map_or(mbench_runtime::compat::GENERIC_STEM, |l| l.stem.as_str()).to_string());
    if let Some(l) = &rec.launch {
        // The block is a pure function of the consented record; a record
        // whose block does not build refuses (never a fallback block).
        // S-GENERIC v2 (R5): the stem is the consented record's, never the block's or a re-scan's.
        match mbench_runtime::compat::generic_block_json_for(&l.stem, l.name(), &l.slots_present) {
            Some(j) => g.generic_block_json = Some(j),
            None => {
                g.result = GateResult::ArmGateRefused;
                g.trust_tier = Some(TrustTier::None);
                g.launch_facts = None;
                g.engine_exe = None;
                g.engine_stem = None;
                g.record_digest12 = None;
                g.record_codes.push("GENERIC_BLOCK_INVALID");
                g.failed_clauses = vec!["e"];
                g.failed_clause = Some("e");
            }
        }
    }
}

/// `vh state --arm`: the gate against the embedded, compiled-in pins (the
/// only pins the binary ever uses; no file, flag or env selects others).
pub fn state_with_embedded_gate(root: &Path, env: &VhEnv, pin: &Pin, baseline: Option<&Path>, arm: Arm) -> Report {
    let digest = pins_digest(mbench_runtime::pins::LARP_TESTCOPY_PINS_JSON);
    state_with_gate(root, env, pin, baseline, arm, &mbench_runtime::larp_testcopy_pins(), &digest)
}

/// The arm gate over a report of `root` (SECV1P consolidated contract).
/// Evaluation order: empty pins, then (a) to (f); every clause is evaluated.
pub fn evaluate_gate(r: &Report, root: &Path, arm: Arm, pins: &TestCopyPins, digest: &str) -> (ArmGate, BinManifest) {
    let mut m = BinManifest {
        pins_digest: digest.to_string(),
        pinned: pins.manifest.len(),
        matched: 0,
        extra: 0,
        missing: 0,
        changed: 0,
        mutable_skipped: 0,
        codes: Vec::new(),
        extra_names: Vec::new(),
        missing_names: Vec::new(),
        changed_names: Vec::new(),
        bad_names: Vec::new(),
    };
    let mut f_codes: Vec<&'static str> = Vec::new();
    let refuse = |failed: Vec<&'static str>, codes: Vec<&'static str>| ArmGate::new(Some(arm), if failed.is_empty() { GateResult::Proceed } else { GateResult::ArmGateRefused }, failed, codes);
    if pins.is_empty() {
        m.codes.push("PINS_EMPTY");
        return (refuse(vec!["pins"], Vec::new()), m);
    }
    // (d) first, as data: (b), (c) and (e) read its hashes.
    let w = manifest::walk_bin(root);
    m.codes.extend(w.codes.iter().copied());
    m.bad_names = w.bad_names.clone();
    let mut hashes: Vec<(String, Option<String>)> = Vec::new();
    let mut matched: Vec<String> = Vec::new();
    for f in &w.files {
        if pins.mutable.contains(&f.folded) {
            m.mutable_skipped += 1;
            continue;
        }
        let h = manifest::sha256_handle(&f.path);
        match pins.get(&f.folded) {
            Some(p) if h.as_deref() == Some(p.sha256.as_str()) => {
                m.matched += 1;
                matched.push(f.folded.clone());
            }
            Some(_) => {
                m.changed += 1;
                m.changed_names.push(f.name.clone());
            }
            None => {
                m.extra += 1;
                m.extra_names.push(f.name.clone());
            }
        }
        hashes.push((f.folded.clone(), h));
    }
    for p in &pins.manifest {
        if !w.files.iter().any(|f| f.folded == p.folded) {
            m.missing += 1;
            m.missing_names.push(p.name.clone());
        }
    }
    for (n, c) in [(m.extra, "MANIFEST_EXTRA"), (m.missing, "MANIFEST_MISSING"), (m.changed, "MANIFEST_CHANGED")] {
        if n > 0 {
            m.codes.push(c);
        }
    }

    let mut failed = Vec::new();
    // (a) the verdict for the arm.
    let want = match arm {
        Arm::None | Arm::Sweep | Arm::Director => Verdict::Clean,
        Arm::Vicehook => Verdict::Installed,
        Arm::DirectorInstalled => Verdict::PinnedDirector,
    };
    if r.verdict != want {
        failed.push("a");
    }
    // (b) proxy-slot DLLs in bin\ == the pinned proxy-slot entries.
    let pinned_proxies: Vec<&mbench_runtime::pins::PinnedFile> = pins.manifest.iter().filter(|p| !p.folded.contains('\\') && larp().proxy_slots.has(&p.folded)).collect();
    let b_ok = r.bin_dlls.len() == pinned_proxies.len()
        && r.bin_dlls.iter().all(|e| pinned_proxies.iter().any(|p| p.folded == mbench_runtime::pins::fold(&e.name) && e.sha256.as_deref() == Some(p.sha256.as_str())));
    if !b_ok {
        failed.push("b");
    }
    // (c) no MFG loader, no unknown loader kind, every bin_proxy a matched pin.
    let c_ok = r.foreign_loaders.iter().all(|l| l.what == "bin_proxy" && matched.contains(&mbench_runtime::pins::fold(&l.name)));
    if !c_ok {
        failed.push("c");
    }
    // (d) the whole-bin\ manifest and the root top level.
    if !m.codes.is_empty() {
        failed.push("d");
    }
    // (e) larp.exe, the title timestamp and the title hash.
    let exe = mbench_runtime::pins::larp_exe_folded();
    let larp_ok = hashes.iter().any(|(n, h)| *n == exe && h.is_some() && h.as_deref() == pins.larp_exe.as_deref());
    let title_ok = r.game_time_date_stamp == Some(TITLE_TIME_DATE_STAMP) && r.title_path.as_deref().and_then(manifest::sha256_handle).is_some_and(|h| Some(h.as_str()) == pins.title_exe.as_deref());
    if !(larp_ok && title_ok) {
        failed.push("e");
    }
    // (f) the two INI files: whole-file for arms none/vicehook (V1-P); for
    // arm sweep, fakenvapi.ini whole-file and OptiScaler.ini masked (V1-1G).
    let bin = root.join("bin");
    let whole = |n: &str, pin: &Option<String>| pin.is_some() && manifest::sha256_handle(&bin.join(n)).as_deref() == pin.as_deref();
    let f_ok = match arm {
        Arm::None | Arm::Vicehook | Arm::Director | Arm::DirectorInstalled => whole(mbench_runtime::pins::FAKENVAPI_INI, &pins.fakenvapi_ini) && whole(mbench_runtime::pins::OPTISCALER_INI, &pins.optiscaler_ini),
        Arm::Sweep => {
            let fake_ok = whole(mbench_runtime::pins::FAKENVAPI_INI, &pins.fakenvapi_ini);
            match sweep_masked_f(&bin.join(mbench_runtime::pins::OPTISCALER_INI), pins) {
                Ok(()) => fake_ok,
                Err(c) => {
                    f_codes.push(c);
                    false
                }
            }
        }
    };
    if !f_ok {
        failed.push("f");
    }
    (refuse(failed, f_codes), m)
}

/// The largest `OptiScaler.ini` the masked (f) form reads (the sweep's
/// allowlisted-file cap); a larger file fails (f).
pub const OPTISCALER_INI_CAP: u64 = 4 * 1024 * 1024;

/// The arm `sweep` masked form of `OptiScaler.ini` (SECV1G-1): the masked
/// bytes of `buf` under the compiled mask and domain, or the failing code.
/// Pure; shared by the gate and `vh pins-capture`.
pub fn sweep_masked_bytes(buf: &[u8]) -> Result<Vec<u8>, &'static str> {
    mbench_runtime::ini::checked_masked(buf, mbench_runtime::pins::OPTISCALER_SWEEP_MASK, mbench_runtime::pins::OPTISCALER_SWEEP_MASK_DOMAIN).map_err(|e| e.code())
}

/// Clause (f), arm `sweep`, `OptiScaler.ini` (SECV1G-1, SECV1G-6): the pin
/// first (fail closed), then one handle read into one buffer, then the
/// checks and the masked hash over that same buffer.
fn sweep_masked_f(p: &Path, pins: &TestCopyPins) -> Result<(), &'static str> {
    let Some(pin) = pins.optiscaler_ini_sweep_masked.as_deref() else {
        return Err("SWEEP_MASK_UNPINNED");
    };
    let buf = manifest::read_handle(p, OPTISCALER_INI_CAP).ok_or("INI_UNREADABLE")?;
    let masked = sweep_masked_bytes(&buf)?;
    if fsread::sha256_bytes(&masked) != pin {
        return Err("SWEEP_MASK_MISMATCH");
    }
    Ok(())
}

/// The private part (`--include-private`): paths and foreign entry names.
pub fn private_json(root: &Path, r: &Report) -> serde_json::Value {
    let mut v = serde_json::json!({
        "package": root.to_string_lossy(),
        "folders": r.folders.iter().map(|f| serde_json::json!({
            "label": f.label,
            "path": f.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "foreign_names": f.foreign_names,
        })).collect::<Vec<_>>(),
        "title_path": r.title_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
    });
    if let Some(m) = &r.bin_manifest {
        v["bin_manifest_names"] = serde_json::json!({ "extra": m.extra_names, "missing": m.missing_names, "changed": m.changed_names, "walk": m.bad_names });
    }
    if !r.arm_gate.record_diff.is_empty() {
        v["copy_record_diff"] = serde_json::json!(r.arm_gate.record_diff);
    }
    v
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
        Verdict::PinnedDirector => "PINNED_DIRECTOR",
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
    use mbench_presentmon::acl::{check_pm_out_dir, OutDirKind};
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
