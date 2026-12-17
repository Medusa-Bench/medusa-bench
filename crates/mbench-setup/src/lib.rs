// SPDX-License-Identifier: GPL-3.0-or-later
//! The install wizard's host side (plan R21, first cut): find larp installs
//! (read-only), make a separate benchmark copy of the larp package, stage the
//! pinned ViceHook and Director, and undo exactly that.
//!
//! Rules that hold in every function here:
//! * The play install is only ever read. It is never a write target, and a
//!   benchmark copy that is, lies inside or contains it is refused.
//! * The main game install folder (`...\Games\Larp\main` and anything inside
//!   it) is never a write target either.
//! * Game data (the folder `game-dir.txt` points at) is never copied.
//! * The copy is built in `<target>.partial`; the marker is written last and
//!   the folder is renamed into place after it, so a crash leaves no marker.
//! * Nothing is deleted recursively. Uninstall removes only the files its own
//!   manifest lists (and only when they still match) and folders that are empty.
//! * Every refusal has a fixed code and a plain sentence without a path.

pub mod cli;
pub mod record;
pub mod wizard;
mod store;

pub use wizard::setup_state;

/// RB12: create missing plain folders from `root` down to `dir` (no links).
pub fn ensure_plain_dirs_under(root: &Path, dir: &Path) -> std::io::Result<()> {
    store::ensure_plain_dirs_under(root, dir)
}

/// SECST-9: create the configured runs folder on a clean profile (it does not
/// exist until the first launch). Walks up to the nearest existing plain
/// folder and creates the missing folders below it one at a time; refuses an
/// existing file, link or junction on the path. The caller checks the path is
/// outside the main install and the benchmark copy first.
pub fn ensure_runs_dir(dir: &Path) -> std::io::Result<()> {
    let mut root = dir.to_path_buf();
    loop {
        if fsread::is_plain_dir(&root) {
            return store::ensure_plain_dirs_under(&root, dir);
        }
        if fsread::meta(&root).is_some() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "not a plain folder"));
        }
        root = root.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no existing folder on the path"))?.to_path_buf();
    }
}

/// RB12: place already-verified bytes at a new file `dest` without replacing
/// an existing file (fresh temp file beside it, flushed, then renamed).
pub fn place_new_file(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    store::place_new_file(dest, bytes)
}

use mbench_detect::config::{self, Config};
use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_detect::guard::{self, GuardErr};
use mbench_detect::scan::{self, HostEnv};
use serde::{Deserialize, Serialize};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// A refusal: a fixed code and one plain sentence (no paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub text: String,
}

pub type Res<T> = Result<T, Refusal>;

fn refuse<T>(code: &'static str, text: &str) -> Res<T> {
    Err(Refusal { code, text: text.to_string() })
}

/// The folders a copy never takes from the package: caches and logs are
/// rebuilt by the game; `mods` would carry other people's hooks into the copy.
const SKIP_TOP: [&str; 3] = ["mods", "cache", "logs"];
/// Caps for the walk of the source package.
const MAX_ENTRIES: u64 = 500_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
/// The disk margin (as `mbench lab plan`): free space must exceed bytes + 10 %.
const MARGIN_PCT: u64 = 10;

pub const VICEHOOK_FILE: &str = "ViceHook.dll";
pub const DIRECTOR_FILE: &str = "lbench-director.asi";
/// Where the staged tools live, relative to `%LOCALAPPDATA%\lbench` (the
/// places `run-test.ps1` already reads them from).
const VH_REL: &str = r"vicehook\out\ViceHook.dll";
const DIRECTOR_REL: &str = r"director\out\lbench-director.asi";
/// Where the pinned PresentMon is staged under the tool store.
pub const PM_REL: &str = r"presentmon\PresentMon-2.6.1-x64.exe";
const TOOL_DIRS: [&str; 5] = ["vicehook", r"vicehook\out", "director", r"director\out", "presentmon"];
const MANIFEST_CAP: u64 = 64 * 1024;
const DIRECTOR_CAP: u64 = 16 * 1024 * 1024;

fn local_appdata(env: &HostEnv) -> Res<&Path> {
    env.local_appdata.as_deref().ok_or(Refusal { code: "NO_LOCALAPPDATA", text: "Windows did not say where your user data folder is.".into() })
}

/// Every folder from the drive root down to `p` exists and is a plain folder
/// or file (no junction, link, offline or cloud entry).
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

/// d8: probe the nearest existing plain folder on `dir`'s path (or `dir`
/// itself) by creating and deleting a tiny probe file. Refuses an existing
/// non-folder on the path and any folder that refuses the probe.
pub(crate) fn probe_target_writable(dir: &Path) -> bool {
    let mut cur = dir.to_path_buf();
    loop {
        if fsread::is_plain_dir(&cur) {
            return store::probe_writable(&cur).is_ok();
        }
        if fsread::meta(&cur).is_some() {
            return false;
        }
        if !cur.pop() {
            return false;
        }
    }
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------
// detect
// ---------------------------------------------------------------------------

/// What `setup detect` found: the scanner's result. `packages` holds every larp
/// package (play installs and benchmark copies alike); `portables` holds
/// portable runner folders (VODKA); `runner_roots()` gives both for
/// `mbench_detect::runtimes::list_scan` / runner discovery.
pub type Found = scan::ScanResult;

/// Look for larp packages and portable runner folders in the usual places
/// (Desktop, Documents, Downloads, ~\Games, each fixed drive's \Games and
/// \XboxGames) plus any explicit `custom_roots` (a folder the user picked).
/// When `custom_roots` is empty the persisted `scan-roots.txt` roots are used,
/// exactly like the launcher and `pack run`. Custom roots are validated with the
/// same plain-path rules as a setup path and invalid ones are skipped. Reads
/// folder listings only.
pub fn detect(env: &HostEnv, custom_roots: &[PathBuf]) -> Found {
    let stored;
    let custom: &[PathBuf] = if custom_roots.is_empty() {
        stored = scan::stored_custom_roots(env);
        &stored
    } else {
        custom_roots
    };
    let roots = scan::roots_with_custom(env, custom, &mut mbench_detect::sys::drive_is_fixed);
    scan::scan(&roots, scan::Budget::default())
}

/// Validate a folder the user picked as an extra scan root (fixed drive, plain
/// path, no link on the chain, existing folder). Returns the path or a refusal.
pub fn validate_scan_root(root: &Path) -> Res<PathBuf> {
    let bad = || Refusal { code: "PATH_INVALID", text: "That folder is not a plain path on a local drive.".into() };
    let s = root.to_str().ok_or_else(bad)?;
    let p = config::check_path(s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| bad())?;
    if fsread::cloud_sync_root(&p).is_some() {
        return Err(Refusal { code: "CLOUD_SYNC_PATH", text: fsread::CLOUD_SYNC_MESSAGE.into() });
    }
    if p.file_name().is_none() || !chain_plain(&p) || !fsread::is_plain_dir(&p) {
        return Err(bad());
    }
    Ok(p)
}

/// The packages that may be a play install: not the configured benchmark copy
/// and not the developer's own copy.
pub fn play_candidates(found: &Found, cfg: &Config) -> Vec<PathBuf> {
    // A folder that carries the benchmark-copy marker is never a play install
    // (another benchmark copy than the configured one included). Defect E (g9):
    // nor is a package whose engine is not bin\larp.exe (a fork runtime package
    // such as a make-copy source); it stays listed as a runtime.
    found.packages.iter().filter(|p| config::disjoint(p, &cfg.bench_root) && config::read_marker(p).is_none() && record::engine_is_larp_exe(p)).cloned().collect()
}

// ---------------------------------------------------------------------------
// make-copy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    rel: PathBuf,
    is_dir: bool,
    size: u64,
}

#[derive(Debug, Default)]
struct CopyPlan {
    items: Vec<Item>,
    bytes: u64,
    skipped_links: u64,
    /// S-GENERIC (G2): `bin\mfg` existed and was left out.
    mfg_left_out: bool,
    /// G9: program files (`.exe`, `.dll`, `.asi`) directly in the package
    /// root that were left out.
    root_loadables_left_out: u64,
}

fn excluded(rel: &[String], is_dir: bool) -> bool {
    is_dir && ((rel.len() == 1 && SKIP_TOP.contains(&rel[0].as_str())) || (rel.len() == 3 && rel[0] == "data" && rel[2] == "saves") || is_bin_mfg(rel))
}

/// S-GENERIC (G2): `bin\mfg` (lower-cased components) is never copied, on
/// every make-copy path; the record validator still refuses
/// `RECORD_MFG_FOLDER` if the folder exists in a copy.
fn root_loadable(lower: &str) -> bool {
    lower.ends_with(".exe") || lower.ends_with(".dll") || lower.ends_with(".asi")
}

fn is_bin_mfg(rel: &[String]) -> bool {
    rel.len() == 2 && rel[0] == "bin" && rel[1] == "mfg"
}

/// Walk the source without following anything. Reparse, offline and cloud
/// entries are skipped (counted); excluded folders are not entered.
fn plan_copy(src: &Path) -> Res<CopyPlan> {
    let mut plan = CopyPlan::default();
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(src.to_path_buf(), Vec::new())];
    let mut seen = 0u64;
    while let Some((dir, rel)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { return refuse("SOURCE_UNREADABLE", "The game install could not be read.") };
        let mut kids: Vec<_> = rd.flatten().collect();
        kids.sort_by_key(|e| e.file_name());
        for e in kids {
            seen += 1;
            if seen > MAX_ENTRIES {
                return refuse("COPY_TOO_BIG", "The game install has far more files than expected, so nothing was copied.");
            }
            let Ok(m) = e.metadata() else { return refuse("SOURCE_UNREADABLE", "The game install could not be read.") };
            let name = e.file_name().to_string_lossy().into_owned();
            let mut r = rel.clone();
            r.push(name);
            let lower: Vec<String> = r.iter().map(|c| c.to_lowercase()).collect();
            if m.file_attributes() & ATTR_SKIP != 0 {
                plan.skipped_links += 1;
                continue;
            }
            if is_bin_mfg(&lower) {
                // Left out whatever it is (folder, file or link); never entered.
                plan.mfg_left_out = true;
                continue;
            }
            // G9: a program file directly in the package root (a release's own
            // launcher) is never copied: the game starts from bin, and the
            // record refuses ROOT_LOADABLE for any that is there.
            if lower.len() == 1 && m.is_file() && root_loadable(&lower[0]) {
                plan.root_loadables_left_out += 1;
                continue;
            }
            if m.is_dir() {
                if excluded(&lower, true) {
                    continue;
                }
                plan.items.push(Item { rel: r.iter().collect(), is_dir: true, size: 0 });
                stack.push((e.path(), r));
            } else if m.is_file() {
                plan.bytes += m.len();
                if plan.bytes > MAX_BYTES {
                    return refuse("COPY_TOO_BIG", "The game install is much larger than expected, so nothing was copied.");
                }
                plan.items.push(Item { rel: r.iter().collect(), is_dir: false, size: m.len() });
            } else {
                plan.skipped_links += 1;
            }
        }
    }
    // Parents before children.
    plan.items.sort_by_key(|i| i.rel.components().count());
    Ok(plan)
}

fn guard_refusal(e: GuardErr) -> Refusal {
    let (code, text) = match e {
        GuardErr::Protected => ("TARGET_INSIDE_OR_ABOVE_PROTECTED", "The copy cannot go inside, around or on top of your game install or its data. Pick a separate empty folder."),
        GuardErr::HoldsPackage => ("TARGET_INSIDE_OR_ABOVE_PROTECTED", "That folder is inside a game install. Pick a separate empty folder."),
        GuardErr::Reparse => ("REPARSE_IN_PATH", "That folder path goes through a link or junction. Pick a plain folder on a local drive."),
        GuardErr::CloudSync => ("CLOUD_SYNC_PATH", fsread::CLOUD_SYNC_MESSAGE),
        GuardErr::NotUtf8 | GuardErr::Invalid(_) | GuardErr::DotComponent | GuardErr::TrailingDotOrSpace => ("PATH_INVALID", "That folder is not a plain path on a local drive."),
    };
    Refusal { code, text: text.into() }
}

/// What `make_copy` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyDone {
    pub files: u64,
    pub bytes: u64,
    pub skipped_links: u64,
    pub copy_id: String,
    /// S-GENERIC (G2): the source's `bin\mfg` folder was left out.
    pub mfg_left_out: bool,
    /// G9: program files left out of the package root (counted, never named).
    pub root_loadables_left_out: u64,
}

#[derive(Serialize, Deserialize)]
struct Marker {
    schema: String,
    created_by: String,
    copy_id: String,
    created: u64,
    files: u64,
}

pub(crate) fn new_copy_id() -> Res<String> {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() || b == [0u8; 16] {
        return refuse("RANDOM_FAILED", "Windows could not make a random number, so nothing was copied.");
    }
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

pub(crate) fn partial_of(to: &Path) -> PathBuf {
    let mut s = to.as_os_str().to_os_string();
    s.push(".partial");
    PathBuf::from(s)
}

/// Make the benchmark copy: the larp package at `from` copied to `to`, and the
/// setup file updated to name both. `from` is only read.
pub fn make_copy(env: &HostEnv, from: &Path, to: &Path) -> Res<CopyDone> {
    let la = local_appdata(env)?.to_path_buf();
    let existing = config::load_from(Some(&la), &mut mbench_detect::sys::drive_is_fixed).map_err(|e| Refusal { code: e.code(), text: e.plain().into() })?;
    let cfg_present = fsread::exists_nofollow(&config::config_path(&la));

    // The source: a plain larp package, and not a benchmark copy.
    let from_s = from.to_str().ok_or(Refusal { code: "PATH_INVALID", text: "That game folder is not a plain path on a local drive.".into() })?;
    let from = config::check_path(from_s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| Refusal { code: "PATH_INVALID", text: "That game folder is not a plain path on a local drive.".into() })?;
    if fsread::cloud_sync_root(&from).is_some() {
        return refuse("CLOUD_SYNC_PATH", fsread::CLOUD_SYNC_MESSAGE);
    }
    if !chain_plain(&from) || !(scan::is_package(&from) || scan::is_generic_package(&from)) {
        return refuse("NOT_A_PACKAGE", "That folder is not a larp install (it needs bin\\larp.exe and game-dir.txt or BUILD.txt).");
    }
    if config::read_marker(&from).is_some() || (cfg_present && !config::disjoint(&from, &existing.bench_root)) {
        return refuse("SOURCE_IS_BENCH_COPY", "That folder is already a benchmark copy. Pick your own game install.");
    }

    // The target: the same guard every mbench write uses, plus the plan's rules.
    let mut roots = guard::protected_roots(env, Some(&from));
    if let Some(p) = &existing.play_install {
        roots.push(p.clone());
    }
    if !config::disjoint(to, &from) {
        return refuse("TARGET_IS_PLAY_INSTALL", "The benchmark copy must be a separate folder from your own game install.");
    }
    let resolved = guard::check_target(to, &roots).map_err(guard_refusal)?;
    let to = resolved.as_path().to_path_buf();
    let partial = partial_of(&to);
    if fsread::exists_nofollow(&partial) {
        return refuse("COPY_PARTIAL_LEFTOVER", "An earlier copy did not finish. Use the cleanup action in the launcher (or run mbench setup discard-partial), then try again.");
    }
    if fsread::exists_nofollow(&to) {
        let empty = fsread::is_plain_dir(&to) && std::fs::read_dir(&to).is_ok_and(|mut r| r.next().is_none());
        if !empty {
            return refuse("TARGET_NOT_EMPTY", "The target folder already has something in it. Pick a new or empty folder.");
        }
    }
    // d8: probe the target's parent folder before planning or copying any byte.
    if !probe_target_writable(to.parent().unwrap_or(&to)) || (to.exists() && !probe_target_writable(&to)) {
        return refuse("TARGET_NOT_WRITABLE", "That folder is not writable. Pick a folder you can write to, or check its permissions, then try again.");
    }

    // What would be copied, and does it fit.
    let plan = plan_copy(&from)?;
    let need = plan.bytes + plan.bytes / 100 * MARGIN_PCT;
    let probe = mbench_lab::disk::nearest_existing(&to).unwrap_or(&to);
    if mbench_lab::disk::free_bytes(probe).is_none_or(|f| f < need) {
        return refuse("DISK_SPACE", "There is not enough free space on that drive for the copy.");
    }

    // Copy into <to>.partial: real byte copies, each one checked against its source.
    if let Some(parent) = to.parent() {
        store::make_dirs(parent).map_err(|_| Refusal { code: "COPY_FAILED", text: "The target folder could not be created.".into() })?;
    }
    store::make_dir_new(&partial).map_err(|_| Refusal { code: "COPY_FAILED", text: "The target folder could not be created.".into() })?;
    let failed = || Refusal { code: "COPY_FAILED", text: "Copying stopped part-way. Use the cleanup action in the launcher (or run mbench setup discard-partial), then try again.".into() };
    let mut files = 0u64;
    for it in &plan.items {
        let (s, d) = (from.join(&it.rel), partial.join(&it.rel));
        if it.is_dir {
            store::make_dir_new(&d).map_err(|_| failed())?;
            continue;
        }
        store::copy_new(&s, &d).map_err(|_| failed())?;
        let (a, b) = (fsread::sha256_file(&s, Some(it.size)), fsread::sha256_file(&d, Some(it.size)));
        match (a, b) {
            (Ok(a), Ok(b)) if a == b => {}
            _ => return refuse("COPY_VERIFY_FAILED", "A copied file did not match its original. Use the cleanup action in the launcher (or run mbench setup discard-partial), then try again."),
        }
        files += 1;
    }

    // Marker last, then the folder takes its real name.
    let copy_id = new_copy_id()?;
    let marker = Marker { schema: "mbench-benchcopy/1".into(), created_by: config::MARKER_CREATED_BY.into(), copy_id: copy_id.clone(), created: unix_secs(), files };
    let text = serde_json::to_string_pretty(&marker).map_err(|_| failed())?;
    store::write_atomic(&partial.join(config::MARKER_NAME), text.as_bytes()).map_err(|_| failed())?;
    if fsread::exists_nofollow(&to) {
        store::delete_empty_dir(&to).map_err(|_| failed())?;
    }
    store::move_into_place(&partial, &to).map_err(|_| failed())?;

    // Remember the two roles.
    let store_dir = config::store_dir(&la);
    // A2: only a larp.exe package becomes the play install (and so the next make-copy's
    // default source); a copy made from a generic package keeps the existing play install.
    let play_install = if record::engine_is_larp_exe(&from) { Some(from.clone()) } else { existing.play_install.clone() };
    let cfg = Config {
        play_install,
        bench_root: to.clone(),
        runs_root: if cfg_present { existing.runs_root } else { store_dir.join("runs") },
        presentmon: if cfg_present { existing.presentmon } else { store_dir.join("presentmon").join("PresentMon-2.6.1-x64.exe") },
    };
    let text = config::render(&cfg);
    if config::parse(&text, Some(&la), &mut mbench_detect::sys::drive_is_fixed).is_err() {
        return refuse("CONFIG_NOT_SAVED", "The copy was made but the setup file could not be saved (a path was not accepted).");
    }
    let saved = store::make_dirs(&store_dir).and_then(|()| store::write_atomic(&config::config_path(&la), text.as_bytes()));
    if saved.is_err() {
        return refuse("CONFIG_NOT_SAVED", "The copy was made but the setup file could not be saved.");
    }
    Ok(CopyDone { files, bytes: plan.bytes, skipped_links: plan.skipped_links, copy_id, mfg_left_out: plan.mfg_left_out, root_loadables_left_out: plan.root_loadables_left_out })
}

// ---------------------------------------------------------------------------
// install / uninstall
// ---------------------------------------------------------------------------

/// What a file must be to be staged.
pub struct InstallPins {
    /// The ViceHook check (the full pinned verification: hash, size, PE rules);
    /// gives the SHA-256 it verified.
    pub verify_vicehook: fn(&Path) -> Result<String, String>,
    /// The Director's pinned SHA-256; `None` = unpinned (refused).
    pub director_sha256: Option<[u8; 32]>,
    /// The PresentMon pinned size; `presentmon_sha256` `None` = unpinned (refused).
    pub presentmon_size: u64,
    /// The PresentMon pinned SHA-256.
    pub presentmon_sha256: Option<[u8; 32]>,
}

impl InstallPins {
    /// The compiled-in pins.
    pub fn real() -> InstallPins {
        InstallPins {
            verify_vicehook: |p| mbench_vicehook::verify::verify(p).map(|v| v.sha256).map_err(|e| e.code().to_string()),
            director_sha256: mbench_vicehook::pin::DIRECTOR_ASI_SHA256,
            presentmon_size: mbench_presentmon::pin::PM_SIZE,
            presentmon_sha256: Some(mbench_presentmon::pin::PM_SHA256),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct ManifestFile {
    rel: String,
    sha256: String,
    size: u64,
    /// True when setup wrote this file (false: it was already there, identical).
    created: bool,
    /// The file that was in the way, moved aside as `<rel>.pre-mbench.bak[-N]` (older installs: `.pre-lbench.bak[-N]`, still understood).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
}

const BACKUP_SUFFIX: &str = ".pre-mbench.bak";
/// The suffix before the 2026-12 rename: a manifest may still name such a backup.
const LEGACY_BACKUP_SUFFIX: &str = ".pre-lbench.bak";

/// `<dest>.pre-mbench.bak`, or `-2`, `-3`, ... : the first name not in use. Never reuses a name.
fn backup_path(dest: &Path) -> Option<PathBuf> {
    let base = dest.as_os_str().to_string_lossy().into_owned();
    (1..1000).map(|n| PathBuf::from(if n == 1 { format!("{base}{BACKUP_SUFFIX}") } else { format!("{base}{BACKUP_SUFFIX}-{n}") })).find(|p| !fsread::exists_nofollow(p))
}

/// A backup name a manifest may hold: its file's rel path plus the suffix and an optional `-N`.
fn backup_ok(rel: &str, b: &str) -> bool {
    b.strip_prefix(rel).and_then(|r| r.strip_prefix(BACKUP_SUFFIX).or_else(|| r.strip_prefix(LEGACY_BACKUP_SUFFIX))).is_some_and(|n| n.is_empty() || n.strip_prefix('-').is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())))
}

/// One step of an install, kept so a failure can undo it in reverse order.
enum Undo {
    Created(PathBuf),
    BackedUp { dest: PathBuf, backup: PathBuf },
    Dir(PathBuf),
}

/// Undo every step, newest first. Best effort: it keeps going past a step that fails.
fn roll_back(steps: Vec<Undo>) {
    for u in steps.into_iter().rev() {
        let _ = match u {
            Undo::Created(p) => store::delete_file(&p),
            Undo::BackedUp { dest, backup } => store::rename_new(&backup, &dest),
            Undo::Dir(p) => store::delete_empty_dir(&p),
        };
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct Manifest {
    schema: String,
    created: u64,
    files: Vec<ManifestFile>,
    /// Folders setup created, parents first.
    dirs: Vec<String>,
}

const MANIFEST_SCHEMA: &str = "mbench-setup-manifest/1";
/// Written before the rename; still read.
const LEGACY_MANIFEST_SCHEMA: &str = "lbench-setup-manifest/1";

fn read_manifest(store: &Path) -> Res<Option<Manifest>> {
    let p = store.join(config::MANIFEST_NAME);
    if !fsread::exists_nofollow(&p) {
        return Ok(None);
    }
    let bad = || Refusal { code: "MANIFEST_INVALID", text: "The setup record is damaged, so nothing was removed. Delete it by hand only if you are sure.".into() };
    let b = fsread::read_capped(&p, MANIFEST_CAP).map_err(|_| bad())?;
    let m: Manifest = serde_json::from_slice(&b).map_err(|_| bad())?;
    if (m.schema != MANIFEST_SCHEMA && m.schema != LEGACY_MANIFEST_SCHEMA) || m.files.iter().any(|f| ![VH_REL, DIRECTOR_REL, PM_REL].contains(&f.rel.as_str()) || f.backup.as_deref().is_some_and(|b| !backup_ok(&f.rel, b))) || m.dirs.iter().any(|d| !TOOL_DIRS.contains(&d.as_str())) {
        return Err(bad());
    }
    Ok(Some(m))
}

/// What `install` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallDone {
    pub written: u64,
    pub already_there: u64,
}

/// Stage the pinned ViceHook, Director and PresentMon from `bundle` into the
/// tool store. All are verified (hash and size) before anything is written.
/// The benchmark copy itself is not touched: `run-test.ps1` places the tools
/// for one session and removes them again, and refuses a copy that still holds
/// them.
pub fn install(env: &HostEnv, _cfg: &Config, bundle: &Path, pins: &InstallPins) -> Res<InstallDone> {
    let la = local_appdata(env)?;
    let store_dir = config::store_dir(la);
    let (vh_src, dir_src) = (bundle.join(VICEHOOK_FILE), bundle.join(DIRECTOR_FILE));
    if !chain_plain(&vh_src) || !chain_plain(&dir_src) {
        return refuse("BUNDLE_MISSING", "The tools folder is missing ViceHook.dll or lbench-director.asi.");
    }
    let vh_bad = || Refusal { code: "TOOL_HASH_MISMATCH", text: "ViceHook.dll is not the exact pinned build, so it was not used.".into() };
    let vh_sha = (pins.verify_vicehook)(&vh_src).map_err(|_| vh_bad())?;
    let mismatch = || Refusal { code: "TOOL_HASH_MISMATCH", text: "lbench-director.asi is not the exact pinned build, so it was not used.".into() };
    let dir_bytes = fsread::read_capped(&dir_src, DIRECTOR_CAP).map_err(|_| mismatch())?;
    let want = pins.director_sha256.ok_or_else(mismatch)?;
    let dir_hash = fsread::sha256_bytes(&dir_bytes);
    if dir_hash != fsread::hex(&want) {
        return Err(mismatch());
    }
    let pm_bad = || Refusal { code: "PRESENTMON_HASH_MISMATCH", text: "PresentMon-2.6.1-x64.exe is not the exact pinned build, so it was not used.".into() };
    let want_pm = pins.presentmon_sha256.ok_or_else(pm_bad)?;
    if pins.presentmon_size == 0 {
        return Err(pm_bad());
    }
    let verify_pm = |p: &Path| -> Res<Vec<u8>> {
        let bytes = fsread::read_capped(p, pins.presentmon_size).map_err(|_| pm_bad())?;
        let hash = fsread::sha256_bytes(&bytes);
        if bytes.len() as u64 != pins.presentmon_size || hash != fsread::hex(&want_pm) {
            return Err(pm_bad());
        }
        Ok(bytes)
    };
    let pm_src = bundle.join(mbench_presentmon::pin::PM_ASSET);
    let pm_bytes = if chain_plain(&pm_src) && fsread::is_plain_file(&pm_src) {
        verify_pm(&pm_src)?
    } else {
        // No plain PresentMon in the bundle: accept a pinned copy already at
        // the store destination (the default output of `mbench-fetch
        // presentmon`). A different file there is refused, never overwritten.
        let dest = store_dir.join(PM_REL);
        if !fsread::exists_nofollow(&dest) {
            return refuse("BUNDLE_PRESENTMON_MISSING", "The tools folder is missing PresentMon-2.6.1-x64.exe.");
        }
        if !chain_plain(&dest) || !fsread::is_plain_file(&dest) {
            return Err(pm_bad());
        }
        verify_pm(&dest)?
    };
    let pm_hash = fsread::sha256_bytes(&pm_bytes);
    // The bytes that get written are the bytes that were hashed, not a second read of the file.
    let vh_bytes = fsread::read_capped(&vh_src, 64 * 1024 * 1024).map_err(|_| vh_bad())?;
    if fsread::sha256_bytes(&vh_bytes) != vh_sha {
        return Err(vh_bad());
    }
    // d8: probe the tool store folder before the first write.
    if !probe_target_writable(&store_dir) {
        return refuse("TOOLS_NOT_WRITABLE", "The tools folder is not writable. Check its permissions, then install the tools again.");
    }
    let prior = read_manifest(&store_dir)?;
    let was_created = |rel: &str| prior.as_ref().is_some_and(|m| m.files.iter().any(|f| f.rel == rel && f.created));

    // Decide every destination before the first write. A different file already
    // there is moved aside to a numbered backup, never overwritten or lost.
    let jobs = [(VH_REL, vh_bytes, vh_sha), (DIRECTOR_REL, dir_bytes, dir_hash), (PM_REL, pm_bytes, pm_hash)];
    let mut files = Vec::new();
    for (rel, bytes, sha) in &jobs {
        let dest = store_dir.join(rel);
        let exists = fsread::exists_nofollow(&dest);
        let same = exists && fsread::is_plain_file(&dest) && fsread::sha256_file(&dest, None).map(|(h, _)| h).ok().as_deref() == Some(sha.as_str());
        if exists && !same && !fsread::is_plain_file(&dest) {
            return refuse("TOOL_DEST_FOREIGN", "Something that is not a plain file is where the tool would go, so nothing was changed.");
        }
        files.push((rel.to_string(), bytes.len() as u64, sha.clone(), exists, same));
    }
    let mut steps: Vec<Undo> = Vec::new();
    let mut dirs_made: Vec<String> = prior.as_ref().map(|m| m.dirs.clone()).unwrap_or_default();
    let mut backups: Vec<Option<String>> = Vec::new();
    let (mut written, mut already) = (0u64, 0u64);
    let fail = |steps: Vec<Undo>, text: &str| -> Res<InstallDone> {
        roll_back(steps);
        refuse("INSTALL_FAILED", text)
    };
    for ((rel, bytes, sha), (_, _, _, exists, same)) in jobs.iter().zip(&files) {
        let dest = store_dir.join(rel);
        if *same {
            already += 1;
            backups.push(prior.as_ref().and_then(|m| m.files.iter().find(|f| &f.rel == rel).and_then(|f| f.backup.clone())));
            continue;
        }
        // Folders: create the missing ones (the manifest remembers them), each
        // with the protected DACL (F7: as the legacy-store migration does; the
        // Director install and run-test.ps1 refuse an unprotected tool folder).
        for d in TOOL_DIRS {
            let p = store_dir.join(d);
            if rel.starts_with(d) && !fsread::exists_nofollow(&p) {
                if store::make_dirs(&store_dir).and_then(|()| store::make_dir_protected(&p)).is_err() {
                    return fail(steps, "The tools folder could not be created, so everything was put back as it was.");
                }
                steps.push(Undo::Dir(p));
                if !dirs_made.iter().any(|x| x == d) {
                    dirs_made.push(d.to_string());
                }
            }
        }
        let mut backup_rel = None;
        if *exists {
            let Some(bp) = backup_path(&dest) else { return fail(steps, "No free backup name was left, so everything was put back as it was.") };
            if store::rename_new(&dest, &bp).is_err() {
                return fail(steps, "A tool file could not be backed up, so everything was put back as it was.");
            }
            backup_rel = bp.strip_prefix(&store_dir).ok().map(|r| r.to_string_lossy().into_owned());
            steps.push(Undo::BackedUp { dest: dest.clone(), backup: bp });
        }
        if store::write_atomic(&dest, bytes).is_err() {
            return fail(steps, "A tool file could not be written, so everything was put back as it was.");
        }
        steps.push(Undo::Created(dest.clone()));
        if fsread::sha256_file(&dest, None).map(|(h, _)| h).ok().as_deref() != Some(sha.as_str()) {
            return fail(steps, "A tool file did not match after it was written, so everything was put back as it was.");
        }
        backups.push(backup_rel);
        written += 1;
    }
    let m = Manifest {
        schema: MANIFEST_SCHEMA.into(),
        created: unix_secs(),
        files: files.into_iter().zip(backups).map(|((rel, size, sha256, existed, same), backup)| ManifestFile { created: was_created(&rel) || !existed || !same, rel, sha256, size, backup }).collect(),
        dirs: dirs_made,
    };
    let Ok(text) = serde_json::to_string_pretty(&m) else { return fail(steps, "The setup record could not be made, so everything was put back as it was.") };
    if store::write_atomic(&store_dir.join(config::MANIFEST_NAME), text.as_bytes()).is_err() {
        return fail(steps, "The setup record could not be written, so everything was put back as it was.");
    }
    Ok(InstallDone { written, already_there: already })
}

/// What `uninstall` did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UninstallDone {
    pub removed: u64,
    /// Files left alone because they no longer match what setup wrote.
    pub kept_changed: u64,
    /// Which files were kept (their names inside the tool store).
    pub kept: Vec<String>,
    /// Earlier files that were put back from their `.pre-mbench.bak` (or old `.pre-lbench.bak`) backup.
    pub restored: u64,
    /// True when there was no setup record at all.
    pub nothing_installed: bool,
}

/// Remove what `install` put in the tool store, and nothing else: the files its
/// manifest lists as created by setup, only while they still match, then folders
/// setup created, only when empty. The benchmark copy, the setup file and every
/// result are left alone.
pub fn uninstall(env: &HostEnv) -> Res<UninstallDone> {
    let store_dir = config::store_dir(local_appdata(env)?);
    let Some(m) = read_manifest(&store_dir)? else { return Ok(UninstallDone { nothing_installed: true, ..Default::default() }) };
    if !chain_plain(&store_dir) {
        return refuse("REPARSE_IN_PATH", "The tools folder goes through a link or junction, so nothing was removed.");
    }
    let mut done = UninstallDone::default();
    for f in m.files.iter().filter(|f| f.created) {
        let p = store_dir.join(&f.rel);
        if fsread::exists_nofollow(&p) {
            if !chain_plain(&p) || fsread::sha256_file(&p, Some(f.size)).map(|(h, _)| h).ok().as_deref() != Some(f.sha256.as_str()) {
                // Changed since setup: keep it, and keep the backup too.
                done.kept_changed += 1;
                done.kept.push(f.rel.clone());
                continue;
            }
            store::delete_file(&p).map_err(|_| Refusal { code: "UNINSTALL_FAILED", text: "A tool file could not be removed.".into() })?;
            done.removed += 1;
        }
        if let Some(b) = &f.backup {
            let bp = store_dir.join(b);
            if fsread::is_plain_file(&bp) && !fsread::exists_nofollow(&p) && chain_plain(&bp) {
                store::rename_new(&bp, &p).map_err(|_| Refusal { code: "UNINSTALL_FAILED", text: "An earlier tool file could not be put back.".into() })?;
                done.restored += 1;
            }
        }
    }
    for d in m.dirs.iter().rev() {
        let _ = store::delete_empty_dir(&store_dir.join(d));
    }
    store::delete_file(&store_dir.join(config::MANIFEST_NAME)).map_err(|_| Refusal { code: "UNINSTALL_FAILED", text: "The setup record could not be removed.".into() })?;
    Ok(done)
}

#[cfg(test)]
mod tests;
