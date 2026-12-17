// SPDX-License-Identifier: GPL-3.0-or-later
//! The lab plan (S4): a complete, ordered list of the operations a later
//! `lab build` would perform for Mode A. Everything here reads metadata (and
//! streams SHA-256 of `bin\` and pinned files); nothing is opened for writing.

use crate::disk;
use crate::rules::{affects_blobs, rule_for_commit};
use mbench_core::sanitize_display;
use mbench_detect::fsread::{exists_nofollow, meta, open_stream, sha256_bytes, sha256_file, ATTR_REPARSE_POINT, ATTR_SKIP};
use mbench_detect::guard::{check_target, protected_roots, GuardErr};
use mbench_detect::ini::{safe_value, SafeValue};
use mbench_detect::scan::{self, Budget, HostEnv};
use mbench_detect::{detect, EnvShareValue, FoundBy, HostFacts, Input};
use mbench_runtime::larp;
use serde::Serialize;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const PLAN_SCHEMA: &str = "mbench-labplan/1";

// V1-0: the proxy names never loaded in the lab unless they are the
// OptiScaler S1 reported (profile `proxy_slots`), the hashed root files
// (`lab.pinned_files`), the top-level slot exclusions (`lab.slot_exclusions`),
// the refused lab-root substring (`lab.root_refused_segment`) and the lab env
// redirects (`lab.env_redirects`) all come from the runtime profile.

/// The content of `R\input\menu.txt` (fixed `LARP_INPUT_SCRIPT`). A constant, shown in full.
pub const MENU_TXT: &str = "# lbench lab input script (v0 placeholder: no scripted input)\r\n";

/// Disk margin, in percent.
pub const MARGIN_PCT: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DstorageMode {
    Snapshot,
    Cold,
}

/// A refusal: an exit code and a reason code, nothing planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refuse {
    pub exit: u8,
    pub code: &'static str,
}

fn refuse(code: &'static str) -> Refuse {
    Refuse { exit: 3, code }
}

/// The host, injected (SR11: tests never set env vars).
pub struct Host<'a> {
    pub env: HostEnv,
    /// `%SystemRoot%\System32`.
    pub system32: PathBuf,
    pub gpu: Option<mbench_detect::sys::Gpu>,
    pub drive_is_fixed: &'a mut dyn FnMut(char) -> bool,
    /// Free bytes on the volume of a path (None: unknown).
    pub free_bytes: &'a mut dyn FnMut(&Path) -> Option<u64>,
    pub budget: Budget,
}

pub struct Options {
    pub package: Option<PathBuf>,
    pub lab_root: Option<PathBuf>,
    pub dstorage: DstorageMode,
}

#[derive(Debug, Clone, Serialize)]
pub struct Op {
    pub n: u32,
    pub op: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dst: Option<String>,
    /// Bytes (a folder: the sum of its files).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// File count, for folder ops.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Excluded {
    pub path: String,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabFlag {
    pub code: &'static str,
    pub sev: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct D3d12Cand {
    pub name: &'static str,
    pub path_class: &'static str,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Identity {
    /// BUILD.txt `Commit:` (shown for the rule choice; not part of the key).
    pub package_commit: Option<String>,
    /// The runtime exe hash. Wire key unchanged until V1-7.
    #[serde(rename = "larp_exe_sha256")]
    pub exe_sha256: Option<String>,
    pub rule_version: &'static str,
    /// Sorted lab `affects_blobs` pairs; lab paths are placeholders.
    pub affects_blobs: Vec<(String, String)>,
    pub optiscaler_version: Option<String>,
    pub optiscaler_ini_sha256: Option<String>,
    pub dxgi_spoof: Option<String>,
    pub umd_driver_version: Option<String>,
    pub d3d12: Vec<D3d12Cand>,
    pub identity_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diff {
    pub key: String,
    pub player: Option<String>,
    pub lab: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preflight {
    pub player_vs_lab: Vec<Diff>,
    pub stable_across_launches: bool,
    pub parity_unknown: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskVerdict {
    pub required_bytes: u64,
    pub free_bytes: Option<u64>,
    pub verdict: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrivatePlan {
    pub package_dir: String,
    pub lab_root: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub schema: &'static str,
    pub rule_version: &'static str,
    pub identity: Identity,
    pub preflight: Preflight,
    pub dstorage_policy: &'static str,
    /// `DstorageStore.entries` of the package's play.log, when it has one.
    pub dstorage_baseline: Option<u64>,
    pub per_launch: Vec<String>,
    pub ops: Vec<Op>,
    pub excluded: Vec<Excluded>,
    pub disk: DiskVerdict,
    pub flags: Vec<LabFlag>,
    /// Only with `--include-private`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<PrivatePlan>,
}

// ---------------------------------------------------------------- walking

struct Walk {
    /// The package root: every planned source is checked component by component below it.
    root: PathBuf,
    budget: Budget,
    start: Instant,
    entries: u64,
}

/// Refuse (`PACKAGE_REPARSE`) when any component of `p` below the package root `root` is a reparse /
/// offline / recall entry. `symlink_metadata` follows junctions in intermediate components, so each
/// prefix is checked on its own. A missing component ends the walk (nothing there to follow).
fn guard_path(root: &Path, p: &Path) -> Result<(), Refuse> {
    let Ok(rel) = p.strip_prefix(root) else { return Err(refuse("PACKAGE_REPARSE")) };
    let mut cur = root.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_attributes() & ATTR_SKIP != 0 => return Err(refuse("PACKAGE_REPARSE")),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(refuse("SCAN_UNREADABLE")),
        }
    }
    Ok(())
}

impl Walk {
    fn guard(&self, p: &Path) -> Result<(), Refuse> {
        guard_path(&self.root, p)
    }

    /// Guarded `is_plain_dir`.
    fn plain_dir(&self, p: &Path) -> Result<bool, Refuse> {
        self.guard(p)?;
        Ok(mbench_detect::fsread::is_plain_dir(p))
    }

    fn tick(&mut self) -> Result<(), Refuse> {
        self.entries += 1;
        if self.entries > self.budget.entries || self.start.elapsed() > self.budget.time {
            return Err(refuse("SCAN_TRUNCATED"));
        }
        Ok(())
    }
}

struct Ent {
    name: String,
    path: PathBuf,
    is_dir: bool,
    is_file: bool,
    skip: bool,
    len: u64,
}

/// Directory entries, metadata only (no reparse point is followed), sorted by lower-case name.
fn list_dir(w: &mut Walk, dir: &Path) -> Result<Vec<Ent>, Refuse> {
    let mut v = Vec::new();
    w.guard(dir)?;
    // Never enter a reparse/offline folder (a junction in the middle of a path included); fail closed
    // on anything unreadable instead of planning a silently partial tree.
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && m.file_attributes() & ATTR_SKIP == 0 => {}
        Ok(m) if m.file_attributes() & ATTR_SKIP != 0 => return Err(refuse("PACKAGE_REPARSE")),
        Ok(_) => return Ok(v),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(v),
        Err(_) => return Err(refuse("SCAN_UNREADABLE")),
    }
    let rd = std::fs::read_dir(dir).map_err(|_| refuse("SCAN_UNREADABLE"))?;
    for e in rd {
        let e = e.map_err(|_| refuse("SCAN_UNREADABLE"))?;
        w.tick()?;
        let m = e.metadata().map_err(|_| refuse("SCAN_UNREADABLE"))?;
        v.push(Ent {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path(),
            is_dir: m.is_dir(),
            is_file: m.is_file(),
            skip: m.file_attributes() & ATTR_SKIP != 0,
            len: m.len(),
        });
    }
    v.sort_by_key(|e| e.name.to_lowercase());
    Ok(v)
}

/// (bytes, files) of a folder tree; reparse and offline entries are not entered or counted.
fn tree_size(w: &mut Walk, dir: &Path) -> Result<(u64, u64), Refuse> {
    let (mut bytes, mut files) = (0u64, 0u64);
    for e in list_dir(w, dir)? {
        if e.skip {
            continue;
        }
        if e.is_dir {
            let (b, f) = tree_size(w, &e.path)?;
            bytes += b;
            files += f;
        } else if e.is_file {
            bytes += e.len;
            files += 1;
        }
    }
    Ok((bytes, files))
}

fn mtime_secs(p: &Path) -> Option<u64> {
    let t = meta(p)?.modified().ok()?;
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn clean(s: &str) -> String {
    sanitize_display(s)
}

// ---------------------------------------------------------------- the plan

struct Builder {
    ops: Vec<Op>,
    excluded: Vec<Excluded>,
    flags: Vec<LabFlag>,
    /// Source bytes of slot, seed, identity-cache, snapshot and working-copy ops.
    required: u64,
}

impl Builder {
    fn flag(&mut self, code: &'static str, sev: &'static str) {
        if !self.flags.iter().any(|f| f.code == code) {
            self.flags.push(LabFlag { code, sev });
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn op(&mut self, op: &'static str, src: Option<String>, dst: Option<String>, size: Option<u64>, files: Option<u64>, sha256: Option<String>) {
        self.ops.push(Op { n: 0, op, src, dst, size, files, sha256, reason: None, content: None });
    }
    fn exclude(&mut self, rel: &str, reason: &'static str) {
        let path = format!("package:{rel}");
        self.ops.push(Op { n: 0, op: "EXCLUDE", src: Some(path.clone()), dst: None, size: None, files: None, sha256: None, reason: Some(reason), content: None });
        self.excluded.push(Excluded { path, reason });
    }
}

/// FNV-1a-64 (offset `0xcbf29ce484222325`, prime `0x100000001b3`).
pub fn fnv1a64(b: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in b {
        h ^= u64::from(*x);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Container folder `<file_name(name)>~<fnv16>`: the decoded name when the suffix is the FNV of it.
pub fn container_name(folder: &str) -> Option<String> {
    let (enc, hex) = folder.rsplit_once('~')?;
    if enc.is_empty() || enc.chars().count() > 100 || hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut raw = Vec::new();
    let b = enc.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            raw.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            raw.push(b[i]);
            i += 1;
        }
    }
    (format!("{:016x}", fnv1a64(&raw)) == hex).then(|| String::from_utf8_lossy(&raw).into_owned())
}

/// Highest `v<N>` subfolder of a container: (N, path, mtime).
fn highest_version(w: &mut Walk, container: &Path) -> Result<Option<(u64, PathBuf, SystemTime)>, Refuse> {
    let mut best: Option<(u64, PathBuf, SystemTime)> = None;
    for e in list_dir(w, container)? {
        if e.skip {
            return Err(refuse("PACKAGE_REPARSE"));
        }
        if !e.is_dir {
            continue;
        }
        let Some(n) = e.name.strip_prefix('v').filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())).and_then(|d| d.parse::<u64>().ok()) else { continue };
        let Some(t) = meta(&e.path).and_then(|m| m.modified().ok()) else { continue };
        if best.as_ref().is_none_or(|b| n > b.0) {
            best = Some((n, e.path, t));
        }
    }
    Ok(best)
}

struct SeedSrc {
    /// Path relative to `<package>\data`.
    rel: String,
    is_dir: bool,
    size: u64,
    files: u64,
}

fn plan_seeds(w: &mut Walk, data: &Path, titleid: &str, b: &mut Builder) -> Result<Vec<SeedSrc>, Refuse> {
    let tid_dir = data.join(titleid);
    let saves = tid_dir.join("saves").join("0009000000000001");
    let scids: Vec<Ent> = list_dir(w, &saves)?.into_iter().filter(|e| e.is_dir || e.skip).collect();
    if scids.iter().any(|e| e.skip) {
        return Err(refuse("PACKAGE_REPARSE"));
    }
    if scids.len() != 1 {
        return Err(refuse("SEED_LAYOUT_UNKNOWN"));
    }
    let scid = &scids[0];
    let mut profile: [Option<PathBuf>; 2] = [None, None];
    let mut stories: Vec<(PathBuf, SystemTime)> = Vec::new();
    for c in list_dir(w, &scid.path)? {
        if c.skip {
            return Err(refuse("PACKAGE_REPARSE"));
        }
        if !c.is_dir {
            continue;
        }
        let Some(name) = container_name(&c.name) else {
            b.flag("SEED_CONTAINER_UNKNOWN", "P");
            continue;
        };
        let Some((_, vpath, t)) = highest_version(w, &c.path)? else { continue };
        match name.as_str() {
            "Player" => profile[0] = Some(vpath),
            "SettingsProfileSettings" => profile[1] = Some(vpath),
            _ => stories.push((vpath, t)),
        }
    }
    if stories.is_empty() {
        return Err(refuse("SEED_NONE"));
    }
    stories.sort_by_key(|s| std::cmp::Reverse(s.1));
    if stories.len() > 1 && stories[0].1 == stories[1].1 {
        return Err(refuse("SEED_AMBIGUOUS"));
    }
    if stories.len() > 1 {
        b.flag("SEED_SELECTED_NEWEST", "I");
    }
    b.flag("SEED_FREEROAM_UNCHECKED", "P");
    let rel_of = |p: &Path| p.strip_prefix(data).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = Vec::new();
    let mut dir_seed = |w: &mut Walk, p: &Path| -> Result<(), Refuse> {
        let (size, files) = tree_size(w, p)?;
        out.push(SeedSrc { rel: rel_of(p), is_dir: true, size, files });
        Ok(())
    };
    dir_seed(w, &stories[0].0)?;
    for p in &profile {
        match p {
            Some(p) => dir_seed(w, p)?,
            None => b.flag("SEED_FILE_MISSING", "P"),
        }
    }
    for rel in [PathBuf::from("settings.ini"), PathBuf::from("storage").join("settings").join("settings.xml")] {
        let p = tid_dir.join(&rel);
        w.guard(&p)?;
        match meta(&p).filter(|m| m.is_file() && m.file_attributes() & ATTR_SKIP == 0) {
            Some(m) => out.push(SeedSrc { rel: rel_of(&p), is_dir: false, size: m.len(), files: 1 }),
            None => b.flag("SEED_FILE_MISSING", "P"),
        }
    }
    Ok(out)
}

/// Slot walk: the package root copied, minus the exclusions.
fn plan_slot(w: &mut Walk, dir: &Path, rel: &[String], optiscaler_proxy: Option<&str>, b: &mut Builder) -> Result<(), Refuse> {
    for e in list_dir(w, dir)? {
        let name = clean(&e.name);
        let lower = name.to_lowercase();
        let relpath = if rel.is_empty() { name.clone() } else { format!("{}\\{name}", rel.join("\\")) };
        let top = rel.is_empty();
        if e.skip {
            b.exclude(&relpath, "REPARSE_OR_OFFLINE");
        } else if e.is_dir {
            let reason = if top { larp().lab.slot_exclusions.iter().find(|x| x.dir.as_str() == lower).map(|x| x.reason.as_str()) } else { None };
            match reason {
                Some(r) => b.exclude(&relpath, r),
                None => {
                    let mut next = rel.to_vec();
                    next.push(name);
                    plan_slot(w, &e.path, &next, optiscaler_proxy, b)?;
                }
            }
        } else if e.is_file {
            let in_bin = rel.len() == 1 && rel[0].eq_ignore_ascii_case("bin");
            if lower.ends_with(".log") {
                b.exclude(&relpath, "LOG");
            } else if larp().proxy_slots.has(&lower) && (top || in_bin) && !(in_bin && optiscaler_proxy == Some(lower.as_str())) {
                b.exclude(&relpath, "FOREIGN_PROXY");
            } else {
                let hashed = rel.first().is_some_and(|r| r.eq_ignore_ascii_case("bin")) || (top && larp().lab.pinned_files.has(&lower));
                let sha = if hashed {
                    match sha256_file(&e.path, Some(e.len)) {
                        Ok((h, _)) => Some(h),
                        Err(_) => {
                            b.flag("SOURCE_UNREADABLE", "H");
                            None
                        }
                    }
                } else {
                    None
                };
                b.required += e.len;
                b.op("COPY", Some(format!("package:{relpath}")), Some(format!("R:slot\\{relpath}")), Some(e.len), None, sha);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- env

/// One env entry as (name, value). Placeholders (`<R>`, `<SLOT>`, `<IDENTITY>`, `<LARP_DIR>`) stand for paths.
type EnvList = Vec<(String, String)>;

fn set(env: &mut EnvList, name: &str, value: &str) {
    match env.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        Some(e) => e.1 = value.to_string(),
        None => env.push((name.to_string(), value.to_string())),
    }
}

/// The lab's env for launch `n` (1-based). Every path is fixed: it never depends on `n`.
fn lab_env(player: &EnvList, _n: u32) -> EnvList {
    let mut env: EnvList = player.iter().map(|(k, v)| (k.clone(), v.replace("<LARP_DIR>", "<SLOT>"))).collect();
    for r in larp().lab.env_redirects.iter() {
        set(&mut env, r.name.as_str(), &r.value);
    }
    env
}

/// A share-safe form of a value: a placeholder as is, a path-keyed value as its class, else a token.
fn show(name: &str, value: &str, pkg: &str) -> String {
    if value.starts_with('<') {
        return value.to_string();
    }
    match safe_value(name, value, pkg) {
        SafeValue::Token(t) => t.as_str().to_string(),
        SafeValue::Path(c) => serde_json::to_value(c).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(),
        SafeValue::Invalid(_) => "withheld".to_string(),
    }
}

/// Everything the identity key is computed from; lab paths are placeholders, so the key
/// never depends on `--lab-root` and never takes its own output as input.
#[derive(Serialize)]
struct KeyTuple<'a> {
    larp_exe_sha256: &'a Option<String>,
    rule_version: &'static str,
    affects_blobs: &'a [(String, String)],
    optiscaler_version: &'a Option<String>,
    optiscaler_ini_sha256: &'a Option<String>,
    dxgi_spoof: &'a Option<String>,
    umd_driver_version: &'a Option<String>,
    d3d12: &'a [D3d12Cand],
}

/// The identity key: the first 16 hex characters of SHA-256 over the tuple's canonical JSON.
fn key_of(t: &KeyTuple<'_>) -> String {
    sha256_bytes(&serde_json::to_vec(t).expect("serialize")).chars().take(16).collect()
}

// ---------------------------------------------------------------- build

fn check_lab_root(r: &Path, pkg: &Path, host: &mut Host<'_>) -> Result<(), Refuse> {
    let s = r.to_str().ok_or(refuse("LAB_ROOT_INVALID"))?;
    mbench_detect::paths::validate_fixed_path(s, &mut *host.drive_is_fixed).map_err(|_| refuse("LAB_ROOT_INVALID"))?;
    // (1) no segment of R may look like a larp package: a case-insensitive
    // substring match of the profile's `lab.root_refused_segment` on any
    // Normal component (not segment equality).
    let refused = |n: &std::ffi::OsStr| larp().lab.root_refused_segment.iter().any(|s| n.to_string_lossy().to_lowercase().contains(s.as_str()));
    if r.components().any(|c| matches!(c, std::path::Component::Normal(n) if refused(n))) {
        return Err(refuse("LAB_ROOT_HAS_LARP"));
    }
    // (2) no existing ancestor of R as given may be a reparse point. This runs
    // before `check_target`, which tests Protected before its own reparse step.
    let mut cur = PathBuf::new();
    for c in r.components() {
        cur.push(c);
        if matches!(c, std::path::Component::Prefix(_) | std::path::Component::RootDir) {
            continue;
        }
        if meta(&cur).is_some_and(|m| m.file_attributes() & ATTR_REPARSE_POINT != 0) {
            return Err(refuse("LAB_ROOT_REPARSE"));
        }
    }
    // (3) protected roots, an ancestor holding a package, reparse again.
    let roots = protected_roots(&host.env, Some(pkg));
    match check_target(r, &roots) {
        Ok(_) => Ok(()),
        Err(GuardErr::Protected | GuardErr::HoldsPackage) => Err(refuse("LAB_ROOT_PROTECTED")),
        Err(GuardErr::Reparse | GuardErr::CloudSync) => Err(refuse("LAB_ROOT_REPARSE")),
        Err(_) => Err(refuse("LAB_ROOT_INVALID")),
    }
}

fn resolve_package(opts: &Options, host: &mut Host<'_>) -> Result<PathBuf, Refuse> {
    match &opts.package {
        Some(p) => {
            if scan::is_package(p) {
                Ok(p.clone())
            } else {
                Err(Refuse { exit: 2, code: "PACKAGE_NOT_FOUND" })
            }
        }
        None => {
            let roots = scan::roots(&host.env);
            let res = scan::scan(&roots, host.budget);
            match res.packages.len() {
                0 => Err(Refuse { exit: 2, code: "PACKAGE_NOT_FOUND" }),
                1 => Ok(res.packages[0].clone()),
                _ => Err(refuse("PACKAGE_AMBIGUOUS")),
            }
        }
    }
}

/// S4 carry-over (§11): read an identity source only when `guard_path` passed for it. On
/// `PACKAGE_REPARSE` or `SCAN_UNREADABLE` the source is not read at all, the value is `None` and flag
/// `IDENTITY_SOURCE_REPARSE` is raised; the plan itself is not refused.
fn guarded<T>(g: Result<(), Refuse>, b: &mut Builder, read: impl FnOnce() -> Option<T>) -> Option<T> {
    match g {
        Ok(()) => read(),
        Err(_) => {
            b.flag("IDENTITY_SOURCE_REPARSE", "I");
            None
        }
    }
}

/// The dstorage baseline: `DstorageStore.entries` of the package's play.log, via S2.
fn dstorage_baseline(pkg: &Path) -> Option<u64> {
    let (f, _) = open_stream(&pkg.join("logs").join("play.log")).ok()?;
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mbench_logs::parse_reader(f))).ok()?;
    parsed.doc.events.iter().find_map(|e| match e.kind {
        mbench_core::LogEventKind::DstorageStore { entries, .. } => Some(entries),
        _ => None,
    })
}

pub fn build(opts: &Options, host: &mut Host<'_>, include_private: bool) -> Result<Plan, Refuse> {
    let pkg = resolve_package(opts, host)?;
    let r = match &opts.lab_root {
        Some(r) => r.clone(),
        None => host.env.local_appdata.as_ref().map(|la| mbench_detect::config::store_dir(la)).ok_or(refuse("LAB_ROOT_UNKNOWN"))?,
    };
    check_lab_root(&r, &pkg, host)?;

    // S1 detect: identity facts and the player's rebuilt env.
    let report = {
        let hf = HostFacts { gpu: host.gpu.clone(), gpus: Vec::new(), adapters: Vec::new(), monitor: None, gpu_failed: false, cpu: None, ram_mb: None, os_build: None };
        detect(Input { package: pkg.clone(), found_by: FoundBy::Argument, env: &host.env, host: hf, drive_is_fixed: &mut *host.drive_is_fixed })
    };
    let sh = &report.shareable;
    let pv = report.private.as_ref();
    let pkg_str = pkg.to_string_lossy().into_owned();
    let mut b = Builder { ops: Vec::new(), excluded: Vec::new(), flags: Vec::new(), required: 0 };

    let (rule, assumed) = rule_for_commit(sh.package.commit.as_ref().map(|c| c.as_str()));
    if assumed {
        b.flag("MANIFEST_RULE_ASSUMED", "P");
    }

    // The player's env: package paths stay `<LARP_DIR>` tokens, literals are the raw values.
    let mut player: EnvList = Vec::new();
    for (i, e) in sh.env.iter().enumerate() {
        let val = match &e.value {
            EnvShareValue::Package(s) => (*s).to_string(),
            EnvShareValue::Value(_) => pv.and_then(|p| p.env.get(i)).map(|x| x.1.clone()).unwrap_or_default(),
        };
        player.push((e.name.as_str().to_string(), val));
    }
    let parity_unknown = sh.flags.iter().any(|f| f.code == mbench_detect::Code::EnvNotReproduced);
    if parity_unknown {
        b.flag("PARITY_UNKNOWN", "P");
    }

    // Lab env, per launch, and the fixed-path invariant.
    let lab1 = lab_env(&player, 1);
    let stable = (2..=3).all(|n| lab_env(&player, n) == lab1);

    let mut blobs: Vec<(String, String)> = lab1.iter().filter(|(k, _)| affects_blobs(rule, k)).map(|(k, v)| (k.to_ascii_uppercase(), v.clone())).collect();
    blobs.sort();
    let mut diffs = Vec::new();
    let mut keys: Vec<String> = player.iter().chain(&lab1).map(|(k, _)| k.to_ascii_uppercase()).filter(|k| affects_blobs(rule, k)).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        let get = |l: &EnvList| l.iter().find(|(n, _)| n.eq_ignore_ascii_case(&k)).map(|x| x.1.clone());
        let (p, l) = (get(&player), get(&lab1));
        if p != l {
            diffs.push(Diff { player: p.map(|v| show(&k, &v, &pkg_str)), lab: l.map(|v| show(&k, &v, &pkg_str)).unwrap_or_default(), key: k });
        }
    }
    if !diffs.is_empty() {
        b.flag("IDENTITY_DIFFERS_FROM_PLAYER", "I");
    }

    // d3d12 candidates: metadata only. S4 carry-over (§11): an in-package source behind a reparse
    // point (or unreadable) is never read; it is reported as `not-in-slot` without size / mtime.
    let mut d3d12: Vec<D3d12Cand> = Vec::new();
    for name in ["d3d12.dll", "D3D12Core.dll"] {
        let local = pkg.join("bin").join("D3D12").join(name);
        let cand = guarded(guard_path(&pkg, &local), &mut b, || {
            let (path, class) = if exists_nofollow(&local) { (local.clone(), "in-slot") } else { (host.system32.join(name), "system32") };
            let m = meta(&path);
            Some(D3d12Cand { name, path_class: class, size: m.as_ref().map(|m| m.len()), mtime: mtime_secs(&path) })
        });
        d3d12.push(cand.unwrap_or(D3d12Cand { name, path_class: "not-in-slot", size: None, mtime: None }));
    }

    let ini_path = pkg.join("bin").join("OptiScaler.ini");
    let ini_sha = guarded(guard_path(&pkg, &ini_path), &mut b, || sha256_file(&ini_path, None).ok().map(|x| x.0));
    let play_log = pkg.join("logs").join("play.log");
    let dstorage = guarded(guard_path(&pkg, &play_log), &mut b, || dstorage_baseline(&pkg));
    let dxgi_spoof = sh.optiscaler.ini.iter().find(|k| k.key == "Dxgi").and_then(|k| serde_json::to_value(&k.value).ok()).map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()));
    let runtime = mbench_runtime::RuntimeIdentity::new(larp(), sh.package.exe_sha256.as_ref().map(|s| s.as_str().to_string()));
    let larp_sha = runtime.exe_sha256;
    let opti_ver = sh.optiscaler.version.as_ref().map(|s| s.as_str().to_string());
    let umd = sh.hardware.gpu.as_ref().and_then(|g| g.umd_driver_version.as_ref()).map(|s| s.as_str().to_string());
    let tuple = KeyTuple {
        larp_exe_sha256: &larp_sha,
        rule_version: rule.name(),
        affects_blobs: &blobs,
        optiscaler_version: &opti_ver,
        optiscaler_ini_sha256: &ini_sha,
        dxgi_spoof: &dxgi_spoof,
        umd_driver_version: &umd,
        d3d12: &d3d12,
    };
    let key = key_of(&tuple);
    let shown_blobs: Vec<(String, String)> = blobs.iter().map(|(k, v)| (k.clone(), show(k, v, &pkg_str))).collect();

    // ---- the ops, in order ----
    let mut w = Walk { root: pkg.clone(), budget: host.budget, start: Instant::now(), entries: 0 };
    let proxy = sh.optiscaler.proxy;
    b.op("MKDIR", None, Some("R:slot".into()), None, None, None);
    plan_slot(&mut w, &pkg, &[], proxy, &mut b)?;

    // seeds: the one-time copies, then the per-run wipe and seed of the one fixed data folder
    let data = pkg.join("data");
    // `symlink_metadata` follows junctions in the middle of a path, so the two roots are checked here.
    for top in ["data", "cache"] {
        if meta(&pkg.join(top)).is_some_and(|m| m.file_attributes() & ATTR_SKIP != 0) {
            return Err(refuse("PACKAGE_REPARSE"));
        }
    }
    // The title id: the first 8-hex-digit folder of `data\` that has a `saves` folder.
    let mut titleid = None;
    for e in list_dir(&mut w, &data)? {
        if e.skip && e.name.len() == 8 && e.name.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(refuse("PACKAGE_REPARSE"));
        }
        if e.is_dir && !e.skip && e.name.len() == 8 && e.name.bytes().all(|c| c.is_ascii_hexdigit()) && w.plain_dir(&e.path.join("saves"))? {
            titleid = Some(e.name);
            break;
        }
    }
    let seeds = match titleid {
        Some(t) => plan_seeds(&mut w, &data, &t, &mut b)?,
        None => return Err(refuse("SEED_LAYOUT_UNKNOWN")),
    };
    for s in &seeds {
        let rel = clean(&s.rel);
        b.required += s.size;
        b.op("SEED_COPY", Some(format!("package:data\\{rel}")), Some(format!("R:seeds\\{rel}")), Some(s.size), s.is_dir.then_some(s.files), None);
    }
    b.op("WIPE_IF_EXISTS", None, Some("R:lab\\data".into()), None, None, None);
    for s in &seeds {
        let rel = clean(&s.rel);
        b.op("SEED", Some(format!("R:seeds\\{rel}")), Some(format!("R:lab\\data\\{rel}")), Some(s.size), s.is_dir.then_some(s.files), None);
    }

    // shared cache: the dstorage snapshot (unless cold)
    b.op("MKDIR", None, Some("R:caches\\shared".into()), None, None, None);
    let cache = pkg.join("cache");
    let cold = opts.dstorage == DstorageMode::Cold;
    let mut per_launch = Vec::new();
    if !cold {
        let ds = cache.join("dstorage");
        if !w.plain_dir(&ds)? {
            b.flag("DSTORAGE_SOURCE_MISSING", "P");
        }
        let mut snap = 0u64;
        for e in list_dir(&mut w, &ds)? {
            if e.is_file && !e.skip {
                let n = clean(&e.name);
                snap += e.len;
                b.op("SNAPSHOT_SEED", Some(format!("package:cache\\dstorage\\{n}")), Some(format!("R:caches\\shared.snapshot\\dstorage\\{n}")), Some(e.len), None, None);
            }
        }
        let images = cache.join("images");
        if w.plain_dir(&images)? {
            let (sz, n) = tree_size(&mut w, &images)?;
            snap += sz;
            b.op("SNAPSHOT_SEED", Some("package:cache\\images".into()), Some("R:caches\\shared.snapshot\\images".into()), Some(sz), Some(n), None);
        }
        // the snapshot, then the working copy of the same bytes in shared\
        b.required += snap * 2;
        per_launch.push("RESTORE R:caches\\shared.snapshot\\dstorage -> R:caches\\shared\\dstorage".to_string());
        per_launch.push("RESTORE R:caches\\shared.snapshot\\images -> R:caches\\shared\\images".to_string());
    }
    per_launch.push("WIPE+SEED R:lab\\data".to_string());

    // identity cache: pipelines and shaders
    b.op("MKDIR", None, Some(format!("R:caches\\{key}")), None, None, None);
    for sub in ["pipelines", "shaders"] {
        let p = cache.join(sub);
        if w.plain_dir(&p)? {
            let (sz, n) = tree_size(&mut w, &p)?;
            b.required += sz;
            b.op("COPY", Some(format!("package:cache\\{sub}")), Some(format!("R:caches\\{key}\\{sub}")), Some(sz), Some(n), None);
        }
    }
    b.ops.push(Op { n: 0, op: "WRITE_FIXED", src: None, dst: Some("R:input\\menu.txt".into()), size: Some(MENU_TXT.len() as u64), files: None, sha256: None, reason: None, content: Some(MENU_TXT) });
    b.op("MKDIR", None, Some("R:runs".into()), None, None, None);
    for (i, o) in b.ops.iter_mut().enumerate() {
        o.n = i as u32 + 1;
    }

    // ---- disk ----
    let required_bytes = b.required + b.required * MARGIN_PCT / 100;
    let free = disk::nearest_existing(&r).and_then(|a| (host.free_bytes)(a));
    let verdict = match free {
        Some(f) if f < required_bytes => "DISK_SPACE_LOW",
        Some(_) => "DISK_OK",
        None => "DISK_UNKNOWN",
    };

    let identity = Identity {
        package_commit: sh.package.commit.as_ref().map(|c| c.as_str().to_string()),
        exe_sha256: larp_sha.clone(),
        rule_version: rule.name(),
        affects_blobs: shown_blobs,
        optiscaler_version: opti_ver.clone(),
        optiscaler_ini_sha256: ini_sha.clone(),
        dxgi_spoof: dxgi_spoof.clone(),
        umd_driver_version: umd.clone(),
        d3d12,
        identity_key: key,
    };
    Ok(Plan {
        schema: PLAN_SCHEMA,
        rule_version: rule.name(),
        identity,
        preflight: Preflight { player_vs_lab: diffs, stable_across_launches: stable, parity_unknown },
        dstorage_policy: if cold { "cold" } else { "snapshot" },
        dstorage_baseline: dstorage,
        per_launch,
        ops: b.ops,
        excluded: b.excluded,
        disk: DiskVerdict { required_bytes, free_bytes: free, verdict },
        flags: b.flags,
        private: include_private.then(|| PrivatePlan { package_dir: pkg_str, lab_root: r.to_string_lossy().into_owned() }),
    })
}

/// Flag codes for tests and callers.
pub fn has_flag(p: &Plan, code: &str) -> bool {
    p.flags.iter().any(|f| f.code == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builder() -> Builder {
        Builder { ops: Vec::new(), excluded: Vec::new(), flags: Vec::new(), required: 0 }
    }

    /// §11 (c): with an injected `guard_path` failure (a file-level symlink needs privilege, so
    /// the helper is tested directly) the source is not read, the value is `None` and the flag is set.
    #[test]
    fn s4_carry_over_guarded_source() {
        for code in ["PACKAGE_REPARSE", "SCAN_UNREADABLE"] {
            let mut b = builder();
            let mut read = false;
            let v: Option<String> = guarded(Err(refuse(code)), &mut b, || {
                read = true;
                Some("outside data".into())
            });
            assert_eq!((v, read), (None, false), "{code}");
            assert!(b.flags.iter().any(|f| f.code == "IDENTITY_SOURCE_REPARSE"));
        }
        let mut b = builder();
        assert_eq!(guarded(Ok(()), &mut b, || Some(7u64)), Some(7));
        assert!(b.flags.is_empty());
    }
}
