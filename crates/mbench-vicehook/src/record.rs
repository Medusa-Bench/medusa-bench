// SPDX-License-Identifier: GPL-3.0-or-later
//! S-TESTER (PLAN-TRUST, contract + revision 2): the per-copy record a
//! tester's own benchmark copy runs under (path B of the arm gate).
//!
//! Path A (the compiled capture, tier `pinned`) is unchanged and never reads
//! anything here. Path B is taken only when path A does not PROCEED, the pins
//! are not empty, the arm is not `sweep`, the title build equals
//! `VH_KNOWN_BUILD`, and a valid record with a consent bound to its digest
//! exists. This module is read-only: it builds, reads and compares records;
//! the only writer is `mbench-setup` (through `mbench_detect::out`).
//!
//! Storage (rule 5): `<store>\copy-records\<copy id>\record.json` and
//! `consent.json`, where `<store>` is the mbench data folder under
//! `%LOCALAPPDATA%` and `<copy id>` comes from the copy's marker. Both folders
//! carry the protected DACL (owner and full control for the current user and
//! SYSTEM only, no inheritance); a record behind a reparse point, under a
//! weaker ACL, over the size cap, with an unknown field or failing the
//! pins-style validation is refused. A record is bound to the copy id, the
//! configured bench root, the runtime profile id, the title path and the
//! `game-dir.txt` bytes, so a copied folder with a cloned marker does not
//! inherit it. Hashes come from the gate's own walk and hash functions.

use crate::manifest;
use crate::pin::{Pin, VH_KNOWN_BUILD};
use crate::state::{self, Arm, Report, Verdict, VhEnv};
use mbench_detect::config;
use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_detect::out::{current_user_sid, read_dir_acl, read_handle_acl, DirAcl};
use mbench_detect::sys;
use mbench_runtime::pins::{fold, larp_exe_folded, rel_name_ok, FAKENVAPI_INI, OPTISCALER_INI};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

pub const RECORD_SCHEMA: &str = "mbench-copy-record/1";
/// S-GENERIC (G1): a record whose engine exe is not `bin\larp.exe` and
/// whose launch facts were inferred at record time.
pub const RECORD_SCHEMA_V2: &str = "mbench-copy-record/2";
/// S-GENERIC (G1): the blocked state of a generic copy (create-new, same
/// protected folder). While it exists every run refuses `GENERIC_BLOCKED`.
pub const BLOCKED_NAME: &str = "generic-blocked.json";
pub const BLOCKED_SCHEMA: &str = "mbench-generic-blocked/1";
pub const BLOCKED_CAP: u64 = 4096;
pub const CONSENT_SCHEMA: &str = "mbench-copy-consent/1";
/// The protected folder under the mbench data folder.
pub const RECORDS_DIR: &str = "copy-records";
pub const RECORD_NAME: &str = "record.json";
pub const CONSENT_NAME: &str = "consent.json";
pub const RECORD_CAP: u64 = 2 * 1024 * 1024;
pub const CONSENT_CAP: u64 = 4096;
/// The digest prefix a person types to consent, and that shared output carries.
pub const PREFIX_LEN: usize = 12;
/// Rule 2 (c): the proxy-slot names a recorded copy may hold in `bin\`.
pub const ALLOWED_PROXY_SLOTS: &[&str] = &["dxgi.dll"];
/// SYSTEM, the only other SID a protected record folder may grant.
const SYSTEM_SID: &str = "S-1-5-18";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecFile {
    pub name: String,
    pub sha256: String,
}

/// The record document (no time field: the same copy gives the same bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRecord {
    pub schema: String,
    pub copy_id: String,
    pub bench_root: String,
    pub profile_id: String,
    pub title_path: String,
    pub game_dir_sha256: String,
    pub title_time_date_stamp: u32,
    pub title_exe: String,
    pub larp_exe: String,
    pub optiscaler_ini: Option<String>,
    pub fakenvapi_ini: Option<String>,
    pub proxies: Vec<RecFile>,
    pub manifest: Vec<RecFile>,
    pub mutable: Vec<String>,
    /// S-GENERIC (G1): v2 only (absent, and refused, in v1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchFacts>,
}

/// S-GENERIC (G1): the inferred launch facts, inside the consent digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchFacts {
    /// Always `inferred`.
    pub facts: String,
    /// The engine family stem (S-GENERIC v2: taken from the build at record
    /// time under R1-R3; `larp` when absent, as every earlier record has it).
    #[serde(default = "larp_stem")]
    pub stem: String,
    /// `bin\<name>.exe`, name lower case `[a-z0-9._-]`, never `larp.exe`.
    pub engine_exe: String,
    pub engine_sha256: String,
    pub engine_size: u64,
    /// Sorted subset of the closed slot list.
    pub slots_present: Vec<String>,
    /// The launchers.json row that detected this exe (a label only).
    pub detected_as: Option<String>,
}

fn larp_stem() -> String {
    mbench_runtime::compat::GENERIC_STEM.to_string()
}

impl LaunchFacts {
    /// The engine exe file name (`vespera.exe`).
    pub fn name(&self) -> &str {
        self.engine_exe.strip_prefix("bin\\").unwrap_or("")
    }

    fn valid(&self) -> bool {
        let n = self.name();
        let mut sorted = self.slots_present.clone();
        sorted.sort();
        sorted.dedup();
        self.facts == "inferred"
            && mbench_runtime::compat::engine_stem_ok(&self.stem)
            && mbench_runtime::compat::generic_exe_name_ok(n)
            && hex64(&self.engine_sha256)
            && self.engine_size > 0
            && self.engine_size <= crate::generic::EXE_CAP
            && sorted == self.slots_present
            && mbench_runtime::compat::generic_block_for(&self.stem, n, &self.slots_present).is_some()
            && self.detected_as.as_deref().is_none_or(|d| (1..=64).contains(&d.len()) && d.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_'))
    }
}

/// S-GENERIC (G1): the blocked-state document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blocked {
    pub schema: String,
    pub reason: String,
    pub time: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub schema: String,
    pub copy_id: String,
    pub record_sha256: String,
}

/// R3: the closed trust tier the arm-gated `vh state` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustTier {
    Pinned,
    Recorded,
    None,
}

/// R3: the closed record state the arm-gated `vh state` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RecordState {
    /// The copy equals its record (wire name `MATCH`).
    #[serde(rename = "MATCH")]
    Equal,
    Missing,
    Changed,
    NoConsent,
    NotApplicable,
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn hex32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A typed consent prefix: exactly [`PREFIX_LEN`] lower-case hex digits.
pub fn prefix_ok(s: &str) -> bool {
    s.len() == PREFIX_LEN && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn path_key(p: &Path) -> String {
    fold(p.to_string_lossy().trim_end_matches('\\'))
}

impl CopyRecord {
    /// The pins-style validation (rule 5): hex, relative names, unique folded
    /// names, the mutable list = the two inis plus exact `.log` names, the
    /// allowed proxy slots, the runtime exe in the manifest, the known build.
    pub fn valid(&self) -> bool {
        let mut seen: Vec<String> = Vec::new();
        let mut uniq = |n: &str| {
            let f = fold(n);
            if seen.contains(&f) {
                return false;
            }
            seen.push(f);
            true
        };
        let files_ok = self.manifest.len() <= manifest::MANIFEST_MAX_FILES && self.manifest.iter().all(|f| rel_name_ok(&f.name) && hex64(&f.sha256) && uniq(&f.name));
        let mutable_ok = self.mutable.len() <= manifest::MANIFEST_MAX_FILES
            && self.mutable.iter().all(|n| {
                let f = fold(n);
                rel_name_ok(n) && (f == fold(OPTISCALER_INI) || f == fold(FAKENVAPI_INI) || f.ends_with(".log")) && uniq(n)
            });
        let mut pseen: Vec<String> = Vec::new();
        let proxies_ok = self.proxies.iter().all(|p| {
            let f = fold(&p.name);
            let ok = ALLOWED_PROXY_SLOTS.contains(&f.as_str()) && hex64(&p.sha256) && !pseen.contains(&f);
            pseen.push(f);
            ok
        });
        let exe = self.engine_exe_folded();
        let exe_ok = hex64(&self.larp_exe) && self.manifest.iter().any(|f| fold(&f.name) == exe && f.sha256 == self.larp_exe);
        // v1 exactly as before (and no launch block); v2 (S-GENERIC G1): the
        // launch facts valid, bound to the engine hash, profile generic-larp.
        let schema_ok = match &self.launch {
            None => self.schema == RECORD_SCHEMA && self.profile_id == mbench_runtime::larp().id.as_str(),
            Some(l) => self.schema == RECORD_SCHEMA_V2 && self.profile_id == mbench_runtime::compat::GENERIC_PROFILE_ID && l.valid() && l.engine_sha256 == self.larp_exe,
        };
        schema_ok
            && hex32(&self.copy_id)
            && !self.bench_root.is_empty()
            && !self.title_path.is_empty()
            && hex64(&self.game_dir_sha256)
            && hex64(&self.title_exe)
            && self.title_time_date_stamp == VH_KNOWN_BUILD
            && self.optiscaler_ini.as_deref().is_none_or(hex64)
            && self.fakenvapi_ini.as_deref().is_none_or(hex64)
            && files_ok
            && mutable_ok
            && proxies_ok
            && exe_ok
    }

    /// The runtime exe's manifest key (`bin\` relative, folded): `larp.exe`
    /// for v1, the recorded engine exe for v2.
    pub fn engine_exe_folded(&self) -> String {
        match &self.launch {
            None => larp_exe_folded(),
            Some(l) => fold(l.name()),
        }
    }

    /// `inferred` for a v2 record, else `profiled`.
    pub fn launch_facts(&self) -> &'static str {
        if self.launch.is_some() {
            "inferred"
        } else {
            "profiled"
        }
    }

    /// The canonical bytes (the record file is exactly these bytes).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec_pretty(self).expect("serialize");
        v.push(b'\n');
        v
    }
}

/// The SHA-256 of a record's bytes (what consent binds to).
pub fn digest(bytes: &[u8]) -> String {
    fsread::sha256_bytes(bytes)
}

/// The consent document for a record digest.
pub fn consent_bytes(copy_id: &str, record_sha256: &str) -> Vec<u8> {
    let c = Consent { schema: CONSENT_SCHEMA.into(), copy_id: copy_id.into(), record_sha256: record_sha256.into() };
    let mut v = serde_json::to_vec_pretty(&c).expect("serialize");
    v.push(b'\n');
    v
}

/// Where a copy's record lives, and what it is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyContext {
    pub copy_id: String,
    pub bench_root: PathBuf,
    /// `<store>\copy-records`.
    pub records_dir: PathBuf,
    /// `<store>\copy-records\<copy id>`.
    pub dir: PathBuf,
}

/// No reparse / offline / recall entry on any existing component of `p`.
pub fn no_reparse(p: &Path) -> bool {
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

/// The record context of `root`: the marker's copy id, and `root` must be
/// the configured benchmark copy. The path is derived here only (no flag,
/// env var or argument names it).
pub fn context(root: &Path, local_appdata: Option<&Path>) -> Result<CopyContext, &'static str> {
    let la = local_appdata.filter(|l| no_reparse(l)).ok_or("COPY_RECORD_NO_STORE")?;
    let copy_id = config::read_marker(root).ok_or("COPY_MARKER_MISSING")?;
    let cfg = config::load_from(Some(la), &mut sys::drive_is_fixed).map_err(|_| "COPY_NOT_CONFIGURED")?;
    if path_key(&cfg.bench_root) != path_key(root) {
        return Err("COPY_NOT_CONFIGURED");
    }
    let records_dir = config::store_dir(la).join(RECORDS_DIR);
    let dir = records_dir.join(&copy_id);
    Ok(CopyContext { copy_id, bench_root: root.to_path_buf(), records_dir, dir })
}

/// The protected shape of a record folder: owned by the current user, DACL
/// protected, no inherited or other ACE, access only for the user and SYSTEM.
pub fn protected_dir_ok(p: &Path) -> bool {
    if !fsread::is_plain_dir(p) {
        return false;
    }
    let Some(user) = current_user_sid() else { return false };
    let Some(a) = read_dir_acl(p) else { return false };
    a.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&user))
        && a.dacl_protected
        && !a.null_dacl
        && a.inherited_aces == 0
        && a.other_aces == 0
        && !a.allow_sids.is_empty()
        && a.allow_sids.iter().all(|s| s == SYSTEM_SID || s.eq_ignore_ascii_case(&user))
}

/// `BUILTIN\Administrators`: the default owner of files made by an elevated
/// process of an administrator (our own writer, run elevated).
const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

/// The protected shape of a file in a record folder, read through the open
/// read handle: owned by the current user (or by the Administrators group,
/// which is what our own writer leaves when it runs elevated), a DACL that
/// grants access only to the user and SYSTEM (inherited from the protected
/// folder or explicit), and no other kind of ACE. Deny ACEs only take access
/// away and are allowed. Our writer creates the file new inside the
/// protected folder, so it carries the folder's two inherited ACEs.
pub fn protected_file_acl_ok(a: &DirAcl, user: &str) -> bool {
    a.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(user) || o == ADMINISTRATORS_SID)
        && !a.null_dacl
        && a.other_aces == 0
        && !a.allow_sids.is_empty()
        && a.allow_sids.iter().all(|s| s == SYSTEM_SID || s.eq_ignore_ascii_case(user))
}

/// Why a stored record cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadErr {
    /// No record file (and nothing wrong around it).
    Missing,
    /// A reparse point, a weak ACL, too large, unknown field, invalid, or
    /// bound to another copy (the code says which).
    Untrusted(&'static str),
}

fn read_doc(ctx: &CopyContext, name: &str, cap: u64) -> Result<Vec<u8>, ReadErr> {
    let p = ctx.dir.join(name);
    if !fsread::exists_nofollow(&ctx.records_dir) || !fsread::exists_nofollow(&ctx.dir) || !fsread::exists_nofollow(&p) {
        if !no_reparse(&p) {
            return Err(ReadErr::Untrusted("COPY_RECORD_REPARSE"));
        }
        return Err(ReadErr::Missing);
    }
    if !no_reparse(&p) {
        return Err(ReadErr::Untrusted("COPY_RECORD_REPARSE"));
    }
    if !protected_dir_ok(&ctx.records_dir) || !protected_dir_ok(&ctx.dir) {
        return Err(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"));
    }
    if !fsread::is_plain_file(&p) {
        return Err(ReadErr::Untrusted("COPY_RECORD_REPARSE"));
    }
    // One handle (no reparse follow, write sharing denied) for the file's own
    // owner / DACL check and the read, so the checked file is the read file.
    let f = fsread::open_read_deny_write(&p).map_err(|_| ReadErr::Untrusted("COPY_RECORD_INVALID"))?;
    let user = current_user_sid().ok_or(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"))?;
    if !read_handle_acl(&f).is_some_and(|a| protected_file_acl_ok(&a, &user)) {
        return Err(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"));
    }
    let mut v = Vec::new();
    f.take(cap + 1).read_to_end(&mut v).map_err(|_| ReadErr::Untrusted("COPY_RECORD_INVALID"))?;
    if v.len() as u64 > cap {
        return Err(ReadErr::Untrusted("COPY_RECORD_INVALID"));
    }
    Ok(v)
}

fn game_dir_sha256(root: &Path) -> Option<String> {
    fsread::read_capped(&root.join("game-dir.txt"), fsread::TEXT_CAP).ok().map(|b| fsread::sha256_bytes(&b))
}

/// Read the record of `ctx` and check it is bound to this copy (`title` is
/// the title exe path the state check validated). Gives the record and the
/// digest of its bytes.
pub fn read_record(ctx: &CopyContext, title: Option<&Path>) -> Result<(CopyRecord, String), ReadErr> {
    let b = read_doc(ctx, RECORD_NAME, RECORD_CAP)?;
    let rec: CopyRecord = serde_json::from_slice(&b).map_err(|_| ReadErr::Untrusted("COPY_RECORD_INVALID"))?;
    if !rec.valid() {
        return Err(ReadErr::Untrusted("COPY_RECORD_INVALID"));
    }
    let bound = rec.copy_id == ctx.copy_id
        && fold(&rec.bench_root) == path_key(&ctx.bench_root)
        && title.is_some_and(|t| fold(&rec.title_path) == path_key(t))
        && game_dir_sha256(&ctx.bench_root).as_deref() == Some(rec.game_dir_sha256.as_str());
    if !bound {
        return Err(ReadErr::Untrusted("COPY_RECORD_NOT_THIS_COPY"));
    }
    Ok((rec, digest(&b)))
}

/// S-GENERIC (G4): the recorded engine exe file name of a v2 record of the
/// copy at `root` (read through the same protected read as the gate: ACL,
/// reparse, size cap, schema, copy id and bench root). Only names a file to
/// look at or start by hand; it is never a trust decision (a run goes through
/// the gate and its consent). `None` for a v1 record or anything unreadable.
pub fn recorded_engine_exe(root: &Path, local_appdata: Option<&Path>) -> Option<String> {
    let ctx = context(root, local_appdata).ok()?;
    let b = read_doc(&ctx, RECORD_NAME, RECORD_CAP).ok()?;
    let rec: CopyRecord = serde_json::from_slice(&b).ok()?;
    if !rec.valid() || rec.copy_id != ctx.copy_id || fold(&rec.bench_root) != path_key(&ctx.bench_root) {
        return None;
    }
    rec.launch.as_ref().map(|l| l.name().to_string())
}

/// S-GENERIC order: whether the copy's engine is `bin\larp.exe` (any entry
/// of that name counts, so such a copy keeps the larp.exe rules).
pub fn engine_is_larp_exe(root: &Path) -> bool {
    fsread::exists_nofollow(&root.join("bin").join(larp_exe_folded()))
}

/// S-GENERIC (G1): whether this copy is blocked. A blocked file that is
/// present but cannot be read or trusted also counts as blocked (fail
/// closed); only an absent file is "not blocked".
pub fn generic_blocked(ctx: &CopyContext) -> Option<String> {
    match read_doc(ctx, BLOCKED_NAME, BLOCKED_CAP) {
        Err(ReadErr::Missing) => None,
        Err(ReadErr::Untrusted(c)) => Some(c.to_string()),
        Ok(b) => Some(serde_json::from_slice::<Blocked>(&b).ok().filter(|d| d.schema == BLOCKED_SCHEMA && d.reason.len() <= 48 && d.reason.bytes().all(|c| c.is_ascii_uppercase() || c == b'_')).map_or_else(|| "GENERIC_BLOCKED".to_string(), |d| d.reason)),
    }
}

/// S-GENERIC (G1): the blocked-state bytes.
pub fn blocked_bytes(reason: &str, time: &str, run_id: &str) -> Vec<u8> {
    let d = Blocked { schema: BLOCKED_SCHEMA.into(), reason: reason.into(), time: time.into(), run_id: run_id.into() };
    let mut v = serde_json::to_vec_pretty(&d).expect("serialize");
    v.push(b'\n');
    v
}

// ---------------------------------------------------------------------------
// S-OPTI (O2): the pending preset edit of `bin\OptiScaler.ini`.
// ---------------------------------------------------------------------------

/// S-OPTI (O2): the marker of a preset edit not yet restored (in the copy's
/// protected record folder, never inside the walked `bin`). The writer is
/// `mbench-sweep` `optipreset`; this module only reads.
pub const OPTI_PRESET_MARKER: &str = "opti-preset.json";
/// S-OPTI (O2): the user's `bin\OptiScaler.ini` bytes before the preset edit.
pub const OPTI_PRESET_BACKUP: &str = "opti-preset.bak";
/// S-OPTI (F1): the stage names the writer fills, flushes and renames to the
/// two names above (never read; a leftover only proves an unfinished write).
pub const OPTI_PRESET_MARKER_STAGE: &str = "opti-preset.json.stage";
pub const OPTI_PRESET_BACKUP_STAGE: &str = "opti-preset.bak.stage";
/// S-OPTI (F3): left by a restore that found the game had changed the file
/// during the run; the run that owns the edit takes it (never pending).
pub const OPTI_PRESET_GAME_CHANGED_NOTE: &str = "opti-preset-game-changed.txt";
pub const OPTI_PRESET_MARKER_CAP: u64 = 4096;
/// The same cap as the masked (f) read and the sweep's allowlisted file cap.
pub const OPTI_PRESET_BACKUP_CAP: u64 = 4 * 1024 * 1024;

/// S-OPTI (O2): whether a preset edit of this copy is pending (its marker or
/// its backup exists in the protected record folder, whatever its state).
/// While it is, the copy's OptiScaler.ini may hold the preset's bytes, so
/// `setup record-copy` refuses and every run restores first.
pub fn opti_preset_pending(ctx: &CopyContext) -> bool {
    [OPTI_PRESET_MARKER, OPTI_PRESET_BACKUP].iter().any(|n| fsread::exists_nofollow(&ctx.dir.join(n)) || !no_reparse(&ctx.dir.join(n)))
}

/// S-OPTI (O2): read the marker or the backup through the same protected read
/// as the record (no reparse point, protected DACL on both folders, plain
/// file, handle read with a cap). Any other name is refused.
pub fn read_opti_preset(ctx: &CopyContext, name: &str) -> Result<Vec<u8>, ReadErr> {
    let cap = match name {
        OPTI_PRESET_MARKER => OPTI_PRESET_MARKER_CAP,
        OPTI_PRESET_BACKUP => OPTI_PRESET_BACKUP_CAP,
        _ => return Err(ReadErr::Untrusted("OPTI_PRESET_NAME")),
    };
    read_doc(ctx, name, cap)
}

/// Whether a valid consent for `record_sha256` of this copy is stored.
pub fn consented(ctx: &CopyContext, record_sha256: &str) -> bool {
    let Ok(b) = read_doc(ctx, CONSENT_NAME, CONSENT_CAP) else { return false };
    let Ok(c) = serde_json::from_slice::<Consent>(&b) else { return false };
    c.schema == CONSENT_SCHEMA && c.copy_id == ctx.copy_id && c.record_sha256 == record_sha256
}

// ---------------------------------------------------------------------------
// R1: the OptiScaler code-loading policy at record time.
// ---------------------------------------------------------------------------

fn is_auto(v: &str) -> bool {
    v.eq_ignore_ascii_case("auto")
}
fn is_bool(v: &str) -> bool {
    v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false")
}
fn is_digits(v: &str) -> bool {
    !v.is_empty() && v.len() <= 10 && v.bytes().all(|c| c.is_ascii_digit())
}
/// A number: decimal (optional sign and one point), or `0x` + 1 to 8 hex digits.
fn is_number(v: &str) -> bool {
    if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        return (1..=8).contains(&h.len()) && h.bytes().all(|c| c.is_ascii_hexdigit());
    }
    let d = v.strip_prefix('-').unwrap_or(v);
    let mut parts = d.splitn(2, '.');
    let a = parts.next().unwrap_or("");
    let b = parts.next();
    !a.is_empty() && a.len() <= 12 && a.bytes().all(|c| c.is_ascii_digit()) && b.is_none_or(|b| !b.is_empty() && b.len() <= 12 && b.bytes().all(|c| c.is_ascii_digit()))
}
fn general(v: &str) -> bool {
    is_auto(v) || is_bool(v) || is_number(v)
}

/// The R1 table: is `value` allowed for `key` in `section` (both lower-case)?
/// `None` = the section is not policed here.
fn opti_allowed(section: &str, key: &str, v: &str) -> Option<bool> {
    Some(match section {
        "libraries" | "processfilter" => is_auto(v),
        "plugins" => match key {
            "path" => is_auto(v),
            "loadasiplugins" | "loadspecialk" | "loadreshade" => is_auto(v) || v.eq_ignore_ascii_case("false"),
            "lateasipluginsdelay" => is_auto(v) || is_digits(v),
            _ => is_auto(v),
        },
        "log" => match key {
            "logfilename" => is_auto(v),
            _ => is_auto(v) || is_bool(v) || is_digits(v),
        },
        "hotfix" => match key {
            "checkforupdate" => is_auto(v) || v.eq_ignore_ascii_case("false"),
            _ => general(v),
        },
        "nvapi" | "hooks" | "inputs" => general(v),
        "spoofing" => general(v) || (key == "spoofedgpuname" && (1..=64).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'(' | b')' | b'_' | b'-'))),
        // The overlay font is read from any path: absent, empty or `auto` only.
        "menu" if key == "ttffontpath" => v.is_empty() || is_auto(v),
        _ => return None,
    })
}

/// R1: check `OptiScaler.ini` bytes against the closed policy. `Err` names
/// the first refused `section.key` (or `INI_UNSAFE_BYTES` / `INI_AMBIGUOUS`).
pub fn optiscaler_policy(bytes: &[u8]) -> Result<(), String> {
    if mbench_runtime::ini::unsafe_bytes(bytes) {
        return Err("INI_UNSAFE_BYTES".into());
    }
    if mbench_runtime::ini::parse(bytes).is_err() {
        return Err("INI_AMBIGUOUS".into());
    }
    // OptiScaler reads the file with SimpleIni, which ends a section name at
    // the first `]` and ignores the rest of that line, so `[Menu] x` would be
    // read as `[Menu]` by SimpleIni but not by a looser reader (or the other
    // way round): only exact `[name]` header lines pass (the one strict rule).
    if !mbench_runtime::ini::headers_clean(bytes) {
        return Err("INI_AMBIGUOUS".into());
    }
    // The same line rules as `mbench_runtime::ini::parse` (which refused
    // duplicates above): `;`/`#` comment lines. SimpleIni has no inline
    // comments (`auto#x` is the whole value there), so a `;` or `#` inside a
    // value of a policed key is refused rather than cut.
    let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let text = String::from_utf8_lossy(&bytes[start..]);
    let mut section = String::new();
    for raw in text.split('\n') {
        let line = raw.trim_matches(|c| c == ' ' || c == '\t' || c == '\r');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim_matches(|c| c == ' ' || c == '\t').to_ascii_lowercase();
        let v = line[eq + 1..].trim_matches(|c| c == ' ' || c == '\t' || c == '\r');
        match opti_allowed(&section, &key, v) {
            Some(false) => return Err(format!("{section}.{key}")),
            Some(true) if v.contains([';', '#']) => return Err(format!("{section}.{key}")),
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Rule 4: the one validator (make-copy, adopt, record-copy).
// ---------------------------------------------------------------------------

/// Facts the validator cannot read itself (the caller checks them).
#[derive(Debug, Clone, Copy, Default)]
pub struct Leftovers {
    pub game_running: bool,
    /// `vh-armed.json` or `sweep-armed.json` in the runs folder.
    pub armed_marker: bool,
    /// A saves snapshot not yet restored (`saves-backup` with entries).
    pub saves_snapshot: bool,
}

/// Why the validator refused to record. `names` are labels or
/// `section.key` / relative names (shown to the person, never shared).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub names: Vec<String>,
}

fn no(code: &'static str, names: Vec<String>) -> Refused {
    Refused { code, names }
}

/// Rule 4: validate `root` (already checked with `state::check_package`) and
/// build its record. `ctx` is from [`context`].
pub fn capture(root: &Path, env: &VhEnv, pin: &Pin, ctx: &CopyContext, left: Leftovers) -> Result<CopyRecord, Refused> {
    if left.game_running {
        return Err(no("RECORD_GAME_RUNNING", Vec::new()));
    }
    if left.armed_marker || left.saves_snapshot {
        return Err(no("RECORD_RUN_LEFTOVER", Vec::new()));
    }
    let r = state::state(root, env, pin, None);
    if r.game_time_date_stamp.is_some() && r.game_time_date_stamp != Some(VH_KNOWN_BUILD) {
        return Err(no("GAME_BUILD_DIFFERS", Vec::new()));
    }
    let title = match (&r.title_path, r.game_time_date_stamp) {
        (Some(t), Some(ts)) if ts == VH_KNOWN_BUILD => t.clone(),
        _ => return Err(no("RECORD_GAME_DIR_MISSING", Vec::new())),
    };
    if r.verdict != Verdict::Clean {
        let mut names: Vec<String> = r.folders.iter().filter(|f| f.state != state::FolderState::Absent && f.state != state::FolderState::Empty).map(|f| f.label.to_string()).collect();
        if r.temp_vicehook != state::TempState::Absent {
            names.push("temp_vicehook".into());
        }
        return Err(no("RECORD_NOT_CLEAN", names));
    }
    if r.foreign_loaders.iter().any(|l| l.what != "bin_proxy") {
        return Err(no("RECORD_MFG_FOLDER", r.foreign_loaders.iter().filter(|l| l.what != "bin_proxy").map(|l| l.name.clone()).collect()));
    }
    let bad_proxy: Vec<String> = r.bin_dlls.iter().filter(|e| !ALLOWED_PROXY_SLOTS.contains(&fold(&e.name).as_str()) || e.sha256.is_none()).map(|e| e.name.clone()).collect();
    if !bad_proxy.is_empty() {
        return Err(no("RECORD_PROXY_SLOT", bad_proxy));
    }
    let w = manifest::walk_bin(root);
    if !w.codes.is_empty() {
        let mut names: Vec<String> = w.codes.iter().map(|c| c.to_string()).collect();
        names.extend(w.bad_names.iter().cloned());
        return Err(no("RECORD_WALK", names));
    }
    let asi: Vec<String> = w.files.iter().filter(|f| f.folded.ends_with(".asi")).map(|f| f.name.clone()).collect();
    if !asi.is_empty() {
        return Err(no("RECORD_ASI_IN_BIN", asi));
    }
    let bin = root.join("bin");
    let opti = bin.join(OPTISCALER_INI);
    let opti_hash = if fsread::exists_nofollow(&opti) {
        let buf = manifest::read_handle(&opti, state::OPTISCALER_INI_CAP).ok_or_else(|| no("RECORD_UNHASHABLE", vec![OPTISCALER_INI.into()]))?;
        optiscaler_policy(&buf).map_err(|k| no("RECORD_OPTI_POLICY", vec![k]))?;
        Some(fsread::sha256_bytes(&buf))
    } else {
        None
    };
    let fake = bin.join(FAKENVAPI_INI);
    let fake_hash = if fsread::exists_nofollow(&fake) { Some(manifest::sha256_handle(&fake).ok_or_else(|| no("RECORD_UNHASHABLE", vec![FAKENVAPI_INI.into()]))?) } else { None };
    let ini = [fold(OPTISCALER_INI), fold(FAKENVAPI_INI)];
    let mut files = w.files.clone();
    files.sort_by(|a, b| a.folded.cmp(&b.folded));
    let (mut man, mut mutable) = (Vec::new(), vec![OPTISCALER_INI.to_string(), FAKENVAPI_INI.to_string()]);
    // S-GENERIC (G1/G2/G3): a copy with `bin\larp.exe` is recorded exactly as
    // before (v1). Otherwise the engine is inferred here, once, read-only; a
    // launchers.json row with its own launch block for that exe wins and the
    // generic path refuses.
    let larp = larp_exe_folded();
    let launch = if w.files.iter().any(|f| f.folded == larp) {
        None
    } else {
        let inf = crate::generic::infer(root).map_err(|c| no(c, Vec::new()))?;
        let rows = mbench_runtime::compat::launcher_profiles();
        if rows.iter().any(|p| (p.launch == "direct" || p.launch == "run") && p.launch_block.as_ref().is_some_and(|b| b.exe_names.iter().any(|n| n.eq_ignore_ascii_case(&inf.name)))) {
            return Err(no("GENERIC_PROFILED_ROW", vec![inf.name]));
        }
        let stem = inf.name.trim_end_matches(".exe");
        let detected_as = rows.iter().find(|p| p.exe_stems.iter().any(|s| s.eq_ignore_ascii_case(stem))).map(|p| p.id.clone());
        Some(LaunchFacts {
            facts: "inferred".into(),
            stem: inf.stem,
            engine_exe: format!("bin\\{}", inf.name),
            engine_sha256: inf.sha256,
            engine_size: inf.size,
            slots_present: inf.slots_present,
            detected_as,
        })
    };
    let exe = launch.as_ref().map_or(larp, |l| fold(l.name()));
    let mut larp_exe = None;
    for f in &files {
        if ini.contains(&f.folded) {
            continue;
        }
        if f.folded.ends_with(".log") {
            mutable.push(f.name.clone());
            continue;
        }
        let h = manifest::sha256_handle(&f.path).ok_or_else(|| no("RECORD_UNHASHABLE", vec![f.name.clone()]))?;
        if f.folded == exe {
            larp_exe = Some(h.clone());
        }
        man.push(RecFile { name: f.name.clone(), sha256: h });
    }
    // Run-time-written files: the same class as the compiled path. Path A
    // skips its compiled mutable `.log` names whether or not they exist, so a
    // log the first launch creates (`fakenvapi.log`) never reads as changed;
    // the record carries those exact names too, even when absent now. Only
    // exact `.log` names from the compiled capture: no pattern, nothing else.
    for n in mbench_runtime::larp_testcopy_pins().mutable {
        if n.ends_with(".log") && !mutable.iter().any(|m| fold(m) == n) {
            mutable.push(n);
        }
    }
    let larp_exe = larp_exe.ok_or_else(|| no("RECORD_UNHASHABLE", vec![exe.clone()]))?;
    let title_exe = manifest::sha256_handle(&title).ok_or_else(|| no("RECORD_UNHASHABLE", vec!["title".into()]))?;
    let mut proxies: Vec<RecFile> = r.bin_dlls.iter().map(|e| RecFile { name: e.name.clone(), sha256: e.sha256.clone().unwrap_or_default() }).collect();
    proxies.sort_by(|a, b| a.name.cmp(&b.name));
    // The inferred hash must be the gate's own hash of the same file (the
    // file did not change between the scan and the walk).
    if launch.as_ref().is_some_and(|l| l.engine_sha256 != larp_exe) {
        return Err(no("GENERIC_EXE_UNREADABLE", vec![exe.clone()]));
    }
    let rec = CopyRecord {
        schema: if launch.is_some() { RECORD_SCHEMA_V2.into() } else { RECORD_SCHEMA.into() },
        copy_id: ctx.copy_id.clone(),
        bench_root: root.to_string_lossy().trim_end_matches('\\').to_string(),
        profile_id: if launch.is_some() { mbench_runtime::compat::GENERIC_PROFILE_ID.to_string() } else { mbench_runtime::larp().id.as_str().to_string() },
        title_path: title.to_string_lossy().into_owned(),
        game_dir_sha256: game_dir_sha256(root).ok_or_else(|| no("RECORD_GAME_DIR_MISSING", Vec::new()))?,
        title_time_date_stamp: VH_KNOWN_BUILD,
        title_exe,
        larp_exe,
        optiscaler_ini: opti_hash,
        fakenvapi_ini: fake_hash,
        proxies,
        manifest: man,
        mutable,
        launch,
    };
    if !rec.valid() {
        return Err(no("RECORD_INVALID", Vec::new()));
    }
    Ok(rec)
}

/// The named difference between two records: `extra`, `missing`, `changed`
/// (relative names, plus `title`, `runtime build`, `OptiScaler.ini`,
/// `fakenvapi.ini`, `game folder` for the non-manifest parts).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub extra: Vec<String>,
    pub missing: Vec<String>,
    pub changed: Vec<String>,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        self.extra.is_empty() && self.missing.is_empty() && self.changed.is_empty()
    }
    pub fn lines(&self) -> Vec<String> {
        let mut v = Vec::new();
        v.extend(self.extra.iter().map(|n| format!("extra: {n}")));
        v.extend(self.missing.iter().map(|n| format!("missing: {n}")));
        v.extend(self.changed.iter().map(|n| format!("changed: {n}")));
        v
    }
}

/// `new` compared with `old`.
pub fn diff(old: &CopyRecord, new: &CopyRecord) -> Diff {
    let mut d = Diff::default();
    // A proxy-slot DLL is in both the manifest and the proxy list; name it once.
    let set = |r: &CopyRecord| -> Vec<(String, String, String)> {
        let mut v: Vec<(String, String, String)> = Vec::new();
        for f in r.manifest.iter().chain(&r.proxies) {
            let k = fold(&f.name);
            if !v.iter().any(|x| x.0 == k) {
                v.push((k, f.name.clone(), f.sha256.clone()));
            }
        }
        v
    };
    let (a, b) = (set(old), set(new));
    for (k, n, h) in &b {
        match a.iter().find(|x| &x.0 == k) {
            None => d.extra.push(n.clone()),
            Some(x) if &x.2 != h => d.changed.push(n.clone()),
            Some(_) => {}
        }
    }
    for (k, n, _) in &a {
        if !b.iter().any(|x| &x.0 == k) {
            d.missing.push(n.clone());
        }
    }
    let mut part = |c: bool, n: &str| {
        if c {
            d.changed.push(n.to_string());
        }
    };
    part(old.title_exe != new.title_exe || fold(&old.title_path) != fold(&new.title_path), "title");
    part(old.optiscaler_ini != new.optiscaler_ini, OPTISCALER_INI);
    part(old.fakenvapi_ini != new.fakenvapi_ini, FAKENVAPI_INI);
    part(old.game_dir_sha256 != new.game_dir_sha256, "game-dir.txt");
    part(fold(&old.bench_root) != fold(&new.bench_root) || old.copy_id != new.copy_id, "copy folder");
    d
}

// ---------------------------------------------------------------------------
// Path B of the arm gate.
// ---------------------------------------------------------------------------

/// The path B clauses against a record: the failed clauses (same letters as
/// path A) and the named difference from the record.
pub fn evaluate_recorded(r: &Report, root: &Path, arm: Arm, rec: &CopyRecord) -> (Vec<&'static str>, Diff) {
    let mut failed = Vec::new();
    let mut d = Diff::default();
    // (a) R2: the verdict the arm requires, same table as path A.
    let want = match arm {
        Arm::None | Arm::Sweep | Arm::Director => Verdict::Clean,
        Arm::Vicehook => Verdict::Installed,
        Arm::DirectorInstalled => Verdict::PinnedDirector,
    };
    if r.verdict != want {
        failed.push("a");
    }
    // (b) proxy-slot DLLs == the record's.
    let b_ok = r.bin_dlls.len() == rec.proxies.len() && r.bin_dlls.iter().all(|e| rec.proxies.iter().any(|p| fold(&p.name) == fold(&e.name) && e.sha256.as_deref() == Some(p.sha256.as_str())));
    if !b_ok {
        failed.push("b");
        for e in &r.bin_dlls {
            if !rec.proxies.iter().any(|p| fold(&p.name) == fold(&e.name)) {
                d.extra.push(e.name.clone());
            } else if !rec.proxies.iter().any(|p| fold(&p.name) == fold(&e.name) && e.sha256.as_deref() == Some(p.sha256.as_str())) {
                d.changed.push(e.name.clone());
            }
        }
        for p in &rec.proxies {
            if !r.bin_dlls.iter().any(|e| fold(&e.name) == fold(&p.name)) {
                d.missing.push(p.name.clone());
            }
        }
    }
    // (c) no MFG folder, no loader kind but bin proxy, every proxy name allowed.
    let c_ok = r.foreign_loaders.iter().all(|l| l.what == "bin_proxy" && ALLOWED_PROXY_SLOTS.contains(&fold(&l.name).as_str()));
    if !c_ok {
        failed.push("c");
    }
    // (d) every walk code; the whole bin\ against the record.
    let w = manifest::walk_bin(root);
    let mut d_ok = w.codes.is_empty();
    let mutable: Vec<String> = rec.mutable.iter().map(|n| fold(n)).collect();
    let mut exe_hash = None;
    let exe = rec.engine_exe_folded();
    for f in &w.files {
        if mutable.contains(&f.folded) {
            continue;
        }
        let h = manifest::sha256_handle(&f.path);
        if f.folded == exe {
            exe_hash = h.clone();
        }
        match rec.manifest.iter().find(|m| fold(&m.name) == f.folded) {
            Some(m) if h.as_deref() == Some(m.sha256.as_str()) => {}
            Some(_) => {
                d_ok = false;
                d.changed.push(f.name.clone());
            }
            None => {
                d_ok = false;
                d.extra.push(f.name.clone());
            }
        }
    }
    for m in &rec.manifest {
        if !w.files.iter().any(|f| f.folded == fold(&m.name)) {
            d_ok = false;
            d.missing.push(m.name.clone());
        }
    }
    if !d_ok {
        failed.push("d");
    }
    // (e) the runtime exe and the title hash equal the record; the title
    // timestamp equals VH_KNOWN_BUILD.
    let title_ok = r.game_time_date_stamp == Some(VH_KNOWN_BUILD) && r.title_path.as_deref().and_then(manifest::sha256_handle).as_deref() == Some(rec.title_exe.as_str());
    let e_ok = exe_hash.as_deref() == Some(rec.larp_exe.as_str()) && title_ok;
    if !e_ok {
        failed.push("e");
        if !title_ok {
            d.changed.push("title".into());
        }
    }
    // (f) both inis whole-file equal to the record (absent on both sides is equal).
    let bin = root.join("bin");
    let same = |n: &str, want: &Option<String>| {
        let p = bin.join(n);
        match want {
            None => !fsread::exists_nofollow(&p),
            Some(h) => manifest::sha256_handle(&p).as_deref() == Some(h.as_str()),
        }
    };
    let mut f_ok = true;
    for (n, want) in [(OPTISCALER_INI, &rec.optiscaler_ini), (FAKENVAPI_INI, &rec.fakenvapi_ini)] {
        if !same(n, want) {
            f_ok = false;
            d.changed.push(n.to_string());
        }
    }
    if !f_ok {
        failed.push("f");
    }
    // A proxy-slot DLL is checked by (b) and by (d); name it once.
    for l in [&mut d.extra, &mut d.missing, &mut d.changed] {
        let mut seen: Vec<String> = Vec::new();
        l.retain(|n| {
            let k = fold(n);
            let new = !seen.contains(&k);
            seen.push(k);
            new
        });
    }
    (failed, d)
}

#[cfg(test)]
mod generic_record_tests {
    //! S-GENERIC (G1): record v2 validity; v1 unchanged.
    use super::*;

    const H: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn slots() -> Vec<String> {
        let mut v: Vec<String> = mbench_runtime::compat::GENERIC_SLOTS.iter().map(|s| s.to_string()).collect();
        v.sort();
        v
    }

    fn v1() -> CopyRecord {
        CopyRecord {
            schema: RECORD_SCHEMA.into(),
            copy_id: "00112233445566778899aabbccddeeff".into(),
            bench_root: "C:\\B".into(),
            profile_id: mbench_runtime::larp().id.as_str().into(),
            title_path: "C:\\G\\t.exe".into(),
            game_dir_sha256: H.into(),
            title_time_date_stamp: VH_KNOWN_BUILD,
            title_exe: H.into(),
            larp_exe: H.into(),
            optiscaler_ini: None,
            fakenvapi_ini: None,
            proxies: Vec::new(),
            manifest: vec![RecFile { name: "larp.exe".into(), sha256: H.into() }],
            mutable: Vec::new(),
            launch: None,
        }
    }

    fn v2() -> CopyRecord {
        CopyRecord {
            schema: RECORD_SCHEMA_V2.into(),
            profile_id: "generic-larp".into(),
            manifest: vec![RecFile { name: "vespera.exe".into(), sha256: H.into() }],
            launch: Some(LaunchFacts {
                facts: "inferred".into(),
                stem: "larp".into(),
                engine_exe: "bin\\vespera.exe".into(),
                engine_sha256: H.into(),
                engine_size: 19_275_264,
                slots_present: slots(),
                detected_as: Some("vespera".into()),
            }),
            ..v1()
        }
    }

    #[test]
    fn v1_unchanged_and_v2_valid() {
        assert!(v1().valid());
        assert!(!String::from_utf8(v1().to_bytes()).unwrap().contains("launch"), "v1 bytes carry no launch field");
        assert!(v2().valid());
        assert_eq!(v2().engine_exe_folded(), "vespera.exe");
        assert_eq!(v2().launch_facts(), "inferred");
        assert_eq!(v1().launch_facts(), "profiled");
        let back: CopyRecord = serde_json::from_slice(&v2().to_bytes()).unwrap();
        assert_eq!(back, v2());
    }

    #[test]
    fn v2_refusals() {
        let mut bad = vec![
            CopyRecord { schema: RECORD_SCHEMA.into(), ..v2() },
            CopyRecord { profile_id: "larp".into(), ..v2() },
            CopyRecord { schema: RECORD_SCHEMA_V2.into(), ..v1() },
            CopyRecord { launch: v2().launch, ..v1() },
        ];
        let with = |f: &dyn Fn(&mut LaunchFacts)| {
            let mut r = v2();
            f(r.launch.as_mut().unwrap());
            r
        };
        bad.push(with(&|l| l.engine_exe = "bin\\larp.exe".into()));
        bad.push(with(&|l| l.engine_exe = "vespera.exe".into()));
        bad.push(with(&|l| l.engine_exe = "bin\\Vespera.exe".into()));
        bad.push(with(&|l| l.facts = "profiled".into()));
        bad.push(with(&|l| l.stem = "victory".into()));
        bad.push(with(&|l| l.engine_sha256 = "b".repeat(64)));
        bad.push(with(&|l| l.engine_size = 0));
        bad.push(with(&|l| l.engine_size = crate::generic::EXE_CAP + 1));
        bad.push(with(&|l| l.slots_present.reverse()));
        bad.push(with(&|l| l.slots_present.retain(|s| s != "NO_MODS")));
        bad.push(with(&|l| l.slots_present.push("ZZZ".into())));
        bad.push(with(&|l| l.detected_as = Some("Bad Id".into())));
        for (i, r) in bad.iter().enumerate() {
            assert!(!r.valid(), "case {i}");
        }
        let mut m = v2();
        m.manifest = vec![RecFile { name: "larp.exe".into(), sha256: H.into() }];
        assert!(!m.valid(), "the engine exe must be in the manifest");
        let unknown = String::from_utf8(v2().to_bytes()).unwrap().replace("\"facts\"", "\"extra\": 1, \"facts\"");
        assert!(serde_json::from_str::<CopyRecord>(&unknown).is_err(), "unknown launch field");
    }

    /// S-GENERIC v2: a renamed family is valid only with its own exe name and an allowed stem; a
    /// record without the stem line reads as `larp` (the earlier records keep working).
    #[test]
    fn v2_family_stem_rules() {
        let fam = |stem: &str, exe: &str| {
            let mut r = v2();
            r.manifest = vec![RecFile { name: exe.into(), sha256: H.into() }];
            let l = r.launch.as_mut().unwrap();
            l.stem = stem.into();
            l.engine_exe = format!("bin\\{exe}");
            r
        };
        assert!(fam("clancy", "clancy.exe").valid());
        for (st, exe) in [("clancy", "vespera.exe"), ("processor", "processor.exe"), ("dotnet", "dotnet.exe"), ("steam", "steam.exe"), ("Clancy", "clancy.exe"), ("abc", "abc.exe"), ("con", "con.exe"), ("larpcity", "larpcity.exe")] {
            assert!(!fam(st, exe).valid(), "{st} {exe}");
        }
        let no_stem = String::from_utf8(v2().to_bytes()).unwrap().replace("\"stem\": \"larp\",", "");
        assert!(!no_stem.contains("\"stem\""), "{no_stem}");
        let back: CopyRecord = serde_json::from_str(&no_stem).unwrap();
        assert_eq!(back.launch.as_ref().unwrap().stem, "larp");
        assert!(back.valid());
    }

    #[test]
    fn blocked_bytes_round_trip() {
        let b: Blocked = serde_json::from_slice(&blocked_bytes("GENERIC_DATA_ESCAPED", "2026-12-16T00:00:00Z", "r1")).unwrap();
        assert_eq!(b.schema, BLOCKED_SCHEMA);
        assert_eq!(b.reason, "GENERIC_DATA_ESCAPED");
    }
}
