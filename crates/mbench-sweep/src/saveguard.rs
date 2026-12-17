// SPDX-License-Identifier: GPL-3.0-or-later
//! SECST-9 (BUILD-LOOP D1): the test copy's saves folder and `settings.ini`
//! are snapshotted before every `mbench pack run` and put back byte for byte
//! after it, on every exit path of the run (normal end, a refusal after the
//! snapshot, a crashed game, a killed launch tool, a panic). A snapshot that
//! an interrupted `mbench` left behind (`pending-<id>`) is restored at the
//! next start, before anything else, or by `mbench recover`.
//!
//! - The target is the pinned test copy only: the root must equal the pinned
//!   root, and neither it nor any written path may be in the main install
//!   (the layout's own, and a developer main install when the build set
//!   [`paths::MAIN_ROOT`]; the configured play install is refused next to them).
//!   No path component of a target may be a reparse point, and the saves
//!   folder's final path must be the root's final path plus the saves path.
//! - The snapshot lives in `<runs>\saves-backup\`: built as `stage-<id>`,
//!   every copy re-read and re-hashed, then renamed to `pending-<id>`; after
//!   a verified restore it is renamed to `restored-<id>` (kept, never
//!   deleted). The manifest names no path: the restore target comes from
//!   the layout only, and every manifest name is checked before use.
//! - Restore: every backup copy is verified first; then files the run added
//!   are removed one by one (plain files only), folders it added are removed
//!   only when empty (no recursive delete anywhere), changed or missing
//!   files are written through a same-folder stage and
//!   `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`, and the whole tree and
//!   `settings.ini` are re-hashed against the manifest. Any failure keeps
//!   `pending-<id>` for the next start.
//! - A snapshot manifest records the copy identity (`copy_id`: the benchmark
//!   copy's marker id, or a hash of the root path when it has no marker). A
//!   restore into a copy with a different identity is refused with
//!   `SAVES_TARGET_REFUSED` and the snapshot stays. Older manifests without
//!   `copy_id` still restore only when the target copy carries mbench's own
//!   marker (new or legacy name).
//! - Nothing is read for a snapshot or written for a restore while a
//!   test-copy game process is alive.
//! - This file names no write API (the SR11 gate covers it unchanged). The
//!   raw primitives live in `durable::saves_io` and are called only from
//!   the writer functions `make_dir`, `write_new`, `replace_file`,
//!   `drop_file`, `drop_empty_dir` and `move_dir`, each of which checks its
//!   path with `guard` first (gate in `crates/mbench/tests/gates.rs`).

use crate::paths::{self, is_under_or_eq, norm};
use crate::spawn::{self, Lock};
use crate::{codes, hex, refuse, sha256, Refusal, Res, RunId};
use serde::{Deserialize, Serialize};
use crate::durable::saves_io;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::Duration;

/// The saves folder, relative to the test root.
pub const SAVES_REL: &str = r"data\7952987A\saves";
/// `settings.ini`, relative to the test root (the sweep's allowlist index 1).
pub const SETTINGS_REL: &str = paths::ALLOWLIST[1];
/// The snapshot folder's name under the runs folder.
pub const BACKUP_DIR: &str = "saves-backup";
/// The saves lock: one pack run or recovery at a time.
pub const LOCK_NAME: &str = r"Local\lbench-saves-v1";
pub const SCHEMA: &str = "lbench-saves-backup/1";
/// The same-folder stage-name infix of a restore write.
pub const STAGE_INFIX: &str = ".lbench-saves-stage-";
pub const MANIFEST: &str = "manifest.json";
/// Caps (the real saves folder is about 1 MiB).
pub const FILE_CAP: u64 = 64 << 20;
pub const TOTAL_CAP: u64 = 512 << 20;
pub const MANIFEST_CAP: u64 = 16 << 20;
pub const MAX_ENTRIES: usize = 20_000;
pub const MAX_DEPTH: usize = 16;

const ATTR_REPARSE_POINT: u32 = 0x400;

/// Where the guard works. Production: the configured layout
/// ([`Layout::production_for`] / [`Layout::production_with_runners_for`] from the
/// setup file); there is no developer-path fallback. Tests build their own over
/// temp dirs.
#[derive(Debug, Clone)]
pub struct Layout {
    /// The only root a snapshot or restore may target.
    pub pinned_root: PathBuf,
    /// G7: other runner copies' save roots (folders holding `data\7952987A\saves`)
    /// that may also be snapshotted. The main install is still refused first.
    pub extra_roots: Vec<PathBuf>,
    /// Never a target (checked in addition to the compiled-in main root).
    pub main_root: PathBuf,
    /// The configured play install (a2): never a snapshot/restore target and never
    /// overlapping the runs folder.
    pub play_install: Option<PathBuf>,
    /// The runs folder; snapshots go to `<runs>\saves-backup`.
    pub runs_dir: PathBuf,
    pub lock_name: String,
    /// How long a restore waits for no test-copy game.
    pub game_wait: Duration,
}

impl Layout {
    /// Production layout for a loaded setup file: the pinned root is the
    /// configured benchmark copy and snapshots go to its configured runs
    /// folder.
    pub fn production_for(cfg: &mbench_detect::config::Config) -> Layout {
        Layout { pinned_root: cfg.bench_root.clone(), extra_roots: Vec::new(), main_root: PathBuf::from(paths::MAIN_ROOT), play_install: cfg.play_install.clone(), runs_dir: cfg.runs_root.clone(), lock_name: LOCK_NAME.to_string(), game_wait: paths::POST_EXIT_WAIT }
    }

    /// Production layout plus every save root the runner discovery finds (G7),
    /// pinned to the configured benchmark copy (requires a valid setup file;
    /// there is no developer-path fallback).
    pub fn production_with_runners() -> crate::Res<Layout> {
        let cfg = crate::paths::configured()?;
        Ok(Layout::production_with_runners_for(&cfg))
    }

    /// [`production_with_runners`] for an already loaded setup file.
    pub fn production_with_runners_for(cfg: &mbench_detect::config::Config) -> Layout {
        Layout::with_runners(Layout::production_for(cfg))
    }

    fn with_runners(mut l: Layout) -> Layout {
        let env = mbench_detect::sys::host_env();
        let runners = mbench_detect::runners::discover(&env, &[]);
        l.extra_roots = mbench_detect::savepaths::all_save_roots(&env, &runners);
        l
    }

    fn is_allowed_root(&self, rs: &str) -> bool {
        let n = norm(rs);
        n.is_some() && std::iter::once(&self.pinned_root).chain(self.extra_roots.iter()).any(|r| norm(&r.to_string_lossy()) == n)
    }

    fn allowed_canon(&self, r: &str) -> bool {
        std::iter::once(&self.pinned_root).chain(self.extra_roots.iter()).any(|x| canon(x).as_deref() == Some(r))
    }

}

/// A checked target (see [`check_target`]).
#[derive(Debug, Clone)]
pub struct Target {
    root: PathBuf,
    saves: PathBuf,
    settings: PathBuf,
    backup: PathBuf,
    main: PathBuf,
}

impl Target {
    /// `<runs>\saves-backup`.
    pub fn backup_dir(&self) -> &Path {
        &self.backup
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    Saves,
    Settings,
    Backup,
    /// Save import: inside one `saves.mbench-import-<id>` / `saves.mbench-empty-<id>`
    /// folder beside the saves folder (in `data\7952987A`).
    Import,
    /// Save import: exactly the saves folder itself (a rename end only).
    SavesFolder,
}

fn io(what: &str) -> Refusal {
    Refusal::new(codes::SAVES_IO, what.to_string())
}

/// Absolute drive path made of plain names only (no `.`, `..`, UNC or device form).
fn absolute_plain(p: &Path) -> bool {
    let mut it = p.components();
    matches!(it.next(), Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_))) && matches!(it.next(), Some(Component::RootDir)) && it.all(|c| matches!(c, Component::Normal(_)))
}

/// In the main install: the developer one (when the build set it; fail closed on an
/// unnormalisable path) or the layout's (empty = none).
fn in_main(p: &str, main: &Path) -> bool {
    paths::is_main(p) || (!main.as_os_str().is_empty() && is_under_or_eq(p, &main.to_string_lossy()))
}

/// `a` and `b` equal, inside one another or overlapping (component-wise, normalized).
fn path_overlaps(a: &str, b: &str) -> bool {
    match (norm(a), norm(b)) {
        (Some(x), Some(y)) => {
            let (xs, ys) = (x.trim_end_matches('\\'), y.trim_end_matches('\\'));
            x == y || x.starts_with(&format!("{ys}\\")) || y.starts_with(&format!("{xs}\\"))
        }
        _ => false,
    }
}

/// True when `p` equals, lies inside or around the layout's play install.
fn in_play(p: &str, play: Option<&Path>) -> bool {
    play.is_some_and(|pi| path_overlaps(p, &pi.to_string_lossy()))
}

/// The developer main install, when the build set one (the layout's own is checked next
/// to it): equal, inside it or holding it. Empty in normal builds.
fn in_dev_main(p: &str) -> bool {
    paths::is_main_overlap(p)
}

/// No existing component of `p` (below the drive root) is a reparse point.
/// A cloud-sync entry (OneDrive or another Cloud Files provider) still fails
/// closed but gets its own plain code so the message is not the generic
/// "link or junction" one.
fn reparse_free(p: &Path) -> Res<()> {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if let Ok(m) = fs::symlink_metadata(&cur) {
            if m.file_attributes() & mbench_detect::fsread::ATTR_SKIP != 0 {
                if mbench_detect::fsread::is_cloud_sync_entry(&cur) {
                    return refuse(codes::SAVES_CLOUD_SYNC, "a cloud-sync folder (OneDrive or similar) on the path; nothing touched");
                }
                return refuse(codes::SAVES_REPARSE, "a reparse point (link or junction) on the path; nothing touched");
            }
        }
    }
    Ok(())
}

fn canon(p: &Path) -> Option<String> {
    fs::canonicalize(p).ok().and_then(|c| norm(&c.to_string_lossy()))
}

/// SECST-9: refuse unless `root` is the pinned test copy (never the main
/// install, never a root holding it) with a plain saves folder and
/// `settings.ini`, and the runs folder is outside both. Read-only.
pub fn check_target(l: &Layout, root: &Path) -> Res<Target> {
    target_checks(l, root, Mode::Run)
}

/// Which caller the target checks serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A pack run or recovery: the game-made saves folder and settings must exist.
    Run,
    /// `setup first-start`: the copy must not have been started yet.
    FirstStart,
    /// `setup first-start` once again after a first start that was not confirmed:
    /// the copy must hold both game-made files.
    FirstStartAgain,
    /// `setup import-save`: the pinned copy; its saves folder may be missing.
    Import,
}

/// First start: the pinned benchmark copy has no game-made saves folder or
/// `settings.ini` yet (never started); `mbench setup first-start` does it.
pub const COPY_NOT_STARTED: &str = "COPY_NOT_STARTED";
/// First start: the benchmark copy already holds its saves and settings.
pub const FIRST_START_DONE: &str = "FIRST_START_DONE";

/// The plain sentence of [`codes::COPY_NOT_STARTED`].
pub const NOT_STARTED_TEXT: &str = "This copy has not been started yet. Start it once from here.";

/// The reason of [`codes::COPY_NOT_STARTED`] when the copy's first start was not confirmed
/// (the "not confirmed" note names this copy): the game made its files but closed or crashed by
/// itself before mbench closed it.
pub const NOT_CONFIRMED_TEXT: &str = "The first start of this copy was not confirmed: the game closed or crashed by itself before mbench closed it. Start it once again from here.";

/// W1: `mbench recover`'s one line when its only finding is a first start that was not confirmed.
pub const FIRST_START_AGAIN_NOTE: &str = "saves: nothing to recover; the first start of this copy was not confirmed, so run the first start again (mbench setup first-start)";

/// Whether `root` normalises to the layout's pinned benchmark copy (not a runner root).
fn is_pinned(l: &Layout, rs: &str) -> bool {
    let n = norm(rs);
    n.is_some() && n == norm(&l.pinned_root.to_string_lossy())
}

/// True when `root` holds the game-made saves folder and `settings.ini` at the
/// paths a run snapshots (plain entries only). Read-only.
pub fn copy_started(root: &Path) -> bool {
    fs::symlink_metadata(root.join(SAVES_REL)).is_ok_and(|m| m.is_dir() && m.file_attributes() & ATTR_REPARSE_POINT == 0)
        && fs::symlink_metadata(root.join(SETTINGS_REL)).is_ok_and(|m| m.is_file() && m.file_attributes() & ATTR_REPARSE_POINT == 0)
}

/// First start: every [`check_target`] check that does not need the game-made
/// files (main install, play install, pinned benchmark copy only, never a
/// runner root, no reparse point, final paths, runs folder outside both),
/// for a copy that has NOT been started yet. A started copy is refused with
/// `FIRST_START_DONE`. Read-only.
pub fn check_first_start_target(l: &Layout, root: &Path) -> Res<()> {
    target_checks(l, root, Mode::FirstStart).map(|_| ())
}

/// First start once again: an earlier first start of the configured copy made the
/// saves folder and `settings.ini` but was not confirmed (the game closed by
/// itself). Every [`check_first_start_target`] check, except that the copy must
/// hold both files, and the final path of its existing saves folder is checked as
/// a run checks it. Read-only.
pub fn check_first_start_again_target(l: &Layout, root: &Path) -> Res<()> {
    target_checks(l, root, Mode::FirstStartAgain).map(|_| ())
}

fn target_checks(l: &Layout, root: &Path, mode: Mode) -> Res<Target> {
    let first_start = matches!(mode, Mode::FirstStart | Mode::FirstStartAgain);
    let rs = root.to_string_lossy().into_owned();
    let main_s = l.main_root.to_string_lossy().into_owned();
    if in_dev_main(&rs) || in_main(&rs, &l.main_root) || is_under_or_eq(&main_s, &rs) {
        return refuse(codes::SAVES_MAIN_REFUSED, "the target is the main install or holds it; only the pinned test copy is ever snapshotted or restored");
    }
    if in_play(&rs, l.play_install.as_deref()) {
        return refuse(codes::SAVES_MAIN_REFUSED, "the target is inside your game install; only a separate benchmark copy or runner data folder is ever snapshotted or restored");
    }
    if !absolute_plain(root) || !l.is_allowed_root(&rs) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the target is not the pinned test copy");
    }
    let saves = root.join(SAVES_REL);
    let settings = root.join(SETTINGS_REL);
    reparse_free(&saves)?;
    reparse_free(&settings)?;
    let pinned = is_pinned(l, &rs);
    if first_start {
        if !pinned {
            return refuse(codes::SAVES_TARGET_REFUSED, "only the configured benchmark copy is started from here");
        }
        if mode == Mode::FirstStart && copy_started(root) {
            return refuse(codes::FIRST_START_DONE, "the first start is already done");
        }
        if mode == Mode::FirstStartAgain && !copy_started(root) {
            return refuse(codes::COPY_NOT_STARTED, NOT_STARTED_TEXT);
        }
    } else if mode == Mode::Import {
        if !pinned {
            return refuse(codes::SAVES_TARGET_REFUSED, "only the configured benchmark copy takes an imported save");
        }
        match fs::symlink_metadata(&saves) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return refuse(codes::SAVES_TARGET_REFUSED, "the saves path is not a folder"),
            // No saves folder yet: the data folder must exist (the copy brought it from the install).
            Err(_) if fs::symlink_metadata(saves.parent().unwrap_or(&saves)).is_ok_and(|m| m.is_dir()) => {}
            Err(_) => return refuse(codes::COPY_NOT_STARTED, NOT_STARTED_TEXT),
        }
    } else {
        // A never-started benchmark copy gets its own code; a runner root keeps the old one.
        if !fs::symlink_metadata(&saves).is_ok_and(|m| m.is_dir()) {
            if pinned {
                return refuse(codes::COPY_NOT_STARTED, NOT_STARTED_TEXT);
            }
            return refuse(codes::SAVES_TARGET_REFUSED, "the target has no saves folder (start the runner once by hand)");
        }
        if !fs::symlink_metadata(&settings).is_ok_and(|m| m.is_file()) {
            if pinned {
                return refuse(codes::COPY_NOT_STARTED, NOT_STARTED_TEXT);
            }
            return refuse(codes::SAVES_TARGET_REFUSED, "the target has no settings.ini (start the runner once by hand)");
        }
        // g10: a first start that made the files but was not confirmed is not a started copy.
        if pinned && mbench_detect::config::first_start_unconfirmed(&l.runs_dir, root) {
            return refuse(codes::COPY_NOT_STARTED, NOT_CONFIRMED_TEXT);
        }
    }
    // The final paths: the saves folder is the root's own, and neither is in main.
    // First start: the saves folder does not exist yet, so the root's own final path stands for it.
    let croot = canon(root);
    let want = croot.as_ref().and_then(|r| norm(&Path::new(r).join(SAVES_REL).to_string_lossy()));
    let saves_missing = mode == Mode::Import && fs::symlink_metadata(&saves).is_err();
    let csaves = if mode == Mode::FirstStart || saves_missing { want.clone() } else { canon(&saves) };
    match (&croot, &csaves) {
        (Some(r), Some(s)) if Some(s) == want.as_ref() => {
            if in_dev_main(r) || in_main(r, &l.main_root) || canon(&l.main_root).is_some_and(|m| is_under_or_eq(r, &m) || is_under_or_eq(&m, r)) {
                return refuse(codes::SAVES_MAIN_REFUSED, "the test copy's final path is in the main install");
            }
            if l.play_install.as_ref().and_then(|p| canon(p)).is_some_and(|p| is_under_or_eq(r, &p) || is_under_or_eq(&p, r)) {
                return refuse(codes::SAVES_MAIN_REFUSED, "the test copy's final path is inside your game install");
            }
            if !l.allowed_canon(r) {
                return refuse(codes::SAVES_TARGET_REFUSED, "the target is not the pinned test copy (final path)");
            }
        }
        _ => return refuse(codes::SAVES_TARGET_REFUSED, "the saves folder's final path is not inside the test copy"),
    }
    if mode == Mode::Import {
        // An import writes nothing in the runs folder (a clean profile may not have one yet).
        let backup = l.runs_dir.join(BACKUP_DIR);
        return Ok(Target { root: root.to_path_buf(), saves, settings, backup, main: l.main_root.clone() });
    }
    let runs = &l.runs_dir;
    let runs_s = runs.to_string_lossy().into_owned();
    if !absolute_plain(runs) || in_dev_main(&runs_s) || in_main(&runs_s, &l.main_root) || is_under_or_eq(&runs_s, &rs) || is_under_or_eq(&rs, &runs_s) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the runs folder must be outside the test copy and the main install");
    }
    if in_play(&runs_s, l.play_install.as_deref()) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the runs folder must be outside your game install");
    }
    reparse_free(runs)?;
    if !fs::symlink_metadata(runs).is_ok_and(|m| m.is_dir()) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the runs folder does not exist");
    }
    let backup = runs.join(BACKUP_DIR);
    reparse_free(&backup)?;
    Ok(Target { root: root.to_path_buf(), saves, settings, backup, main: l.main_root.clone() })
}

/// SECST-9: the runs-folder half of [`check_target`] without requiring the
/// folder to exist yet. A clean profile has no runs folder until the first
/// launch; the caller may create a missing one only after this passes. The
/// folder must still be plain, outside the main install and the test copy,
/// and link-free on its whole path.
pub fn runs_dir_creatable(l: &Layout, root: &Path) -> Res<()> {
    let rs = root.to_string_lossy().into_owned();
    let runs = &l.runs_dir;
    let runs_s = runs.to_string_lossy().into_owned();
    if in_dev_main(&rs) || in_play(&rs, l.play_install.as_deref()) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the target is inside the main install or your game install");
    }
    if !absolute_plain(runs) || in_dev_main(&runs_s) || in_main(&runs_s, &l.main_root) || is_under_or_eq(&runs_s, &rs) || is_under_or_eq(&rs, &runs_s) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the runs folder must be outside the test copy and the main install");
    }
    if in_play(&runs_s, l.play_install.as_deref()) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the runs folder must be outside your game install");
    }
    reparse_free(runs)?;
    Ok(())
}

/// Every write checks its path here first: never main, inside its zone,
/// no reparse point on the way.
fn guard(t: &Target, p: &Path, zone: Zone) -> Res<()> {
    let s = p.to_string_lossy();
    if !absolute_plain(p) || in_main(&s, &t.main) {
        return refuse(codes::SAVES_MAIN_REFUSED, "a write outside the test copy (main install or not a plain path); nothing written");
    }
    let ok = match zone {
        Zone::Saves => is_under_or_eq(&s, &t.saves.to_string_lossy()) && norm(&s) != norm(&t.saves.to_string_lossy()),
        Zone::Settings => {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let stage = name.strip_prefix(&format!("settings.ini{STAGE_INFIX}")).is_some_and(|h| RunId::parse(h).is_some());
            norm(&s) == norm(&t.settings.to_string_lossy()) || (stage && p.parent() == t.settings.parent())
        }
        Zone::Backup => is_under_or_eq(&s, &t.backup.to_string_lossy()),
        Zone::Import => t.saves.parent().is_some_and(|d| in_import_folder(p, d)),
        Zone::SavesFolder => norm(&s).is_some() && norm(&s) == norm(&t.saves.to_string_lossy()),
    };
    if !ok {
        return refuse(codes::SAVES_TARGET_REFUSED, "a write outside the saves folder, settings.ini or the saves-backup folder; nothing written");
    }
    reparse_free(p)
}

// ------------------------------------------------------------ the writers

fn make_dir(t: &Target, p: &Path, zone: Zone) -> Res<()> {
    guard(t, p, zone)?;
    saves_io::mkdir_one(p).map_err(|_| io("a folder could not be made"))
}

/// A new file (`CREATE_NEW`, never replaces), written and flushed.
fn write_new(t: &Target, p: &Path, zone: Zone, bytes: &[u8]) -> Res<()> {
    guard(t, p, zone)?;
    saves_io::put_new(p, bytes).map_err(|_| io("a new file could not be made (CREATE_NEW) or written"))
}

/// Replace (or create) `p` with `bytes`: a same-folder stage, then an atomic replace.
fn replace_file(t: &Target, p: &Path, zone: Zone, bytes: &[u8], id: &str) -> Res<()> {
    guard(t, p, zone)?;
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| io("a name is not text"))?;
    let stage = p.with_file_name(format!("{name}{STAGE_INFIX}{id}"));
    write_new(t, &stage, zone, bytes)?;
    if saves_io::swap_in(&stage, p).is_err() {
        let _ = drop_file(t, &stage, zone);
        return refuse(codes::SAVES_IO, "a file could not be replaced");
    }
    Ok(())
}

/// Remove one plain file (never a folder, never a reparse point).
fn drop_file(t: &Target, p: &Path, zone: Zone) -> Res<()> {
    guard(t, p, zone)?;
    saves_io::unlink_plain(p).map_err(|_| Refusal::new(codes::SAVES_IO, "a file could not be removed (or it is not a plain file)"))
}

/// Remove one empty folder (non-recursive: a folder with content fails).
fn drop_empty_dir(t: &Target, p: &Path, zone: Zone) -> Res<()> {
    guard(t, p, zone)?;
    saves_io::rmdir_empty(p).map_err(|_| Refusal::new(codes::SAVES_IO, "a folder the run added could not be removed (not empty or not plain)"))
}

/// Rename a folder inside its zone (never replaces): a snapshot folder inside
/// the backup folder, or (save import) a stage folder and the saves folder.
fn move_dir(t: &Target, from: &Path, to: &Path, zones: (Zone, Zone)) -> Res<()> {
    guard(t, from, zones.0)?;
    guard(t, to, zones.1)?;
    saves_io::move_dir_no_replace(from, to).map_err(|_| io("a snapshot folder could not be renamed"))
}

// ------------------------------------------------------------ reading

/// Read one plain file (reparse points refused, other writers denied while open).
fn read_file(p: &Path, cap: u64) -> Res<Vec<u8>> {
    reparse_free(p)?;
    let f = mbench_detect::fsread::open_read_deny_write(p).map_err(|_| io("a file could not be opened as a plain file"))?;
    let mut v = Vec::new();
    (&f).take(cap + 1).read_to_end(&mut v).map_err(|_| io("a file could not be read"))?;
    if v.len() as u64 > cap {
        return refuse(codes::SAVES_LIMIT, "a file is larger than the cap");
    }
    Ok(v)
}

/// A name the restore can reproduce exactly.
fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.chars().count() <= 255 && n != "." && n != ".." && !n.ends_with('.') && !n.ends_with(' ') && !n.chars().any(|c| (c as u32) < 0x20 || r#"\/:*?"<>|"#.contains(c))
}

/// A manifest-relative path: `/`-separated reproducible names, bounded depth.
fn rel_ok(r: &str) -> bool {
    let parts: Vec<&str> = r.split('/').collect();
    parts.len() <= MAX_DEPTH + 1 && parts.iter().all(|p| name_ok(p))
}

fn at(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, c| p.join(c))
}

fn depth(rel: &str) -> usize {
    rel.matches('/').count()
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Listing {
    dirs: BTreeSet<String>,
    files: BTreeSet<String>,
}

/// The tree under `base` (never following a reparse point: one refuses).
fn list(base: &Path) -> Res<Listing> {
    reparse_free(base)?;
    let mut out = Listing::default();
    let mut stack = vec![(base.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, rel, d)) = stack.pop() {
        for e in fs::read_dir(&dir).map_err(|_| io("a folder could not be listed"))? {
            let e = e.map_err(|_| io("a folder could not be listed"))?;
            let name = e.file_name().into_string().map_err(|_| Refusal::new(codes::SAVES_LIMIT, "a name is not text"))?;
            if !name_ok(&name) {
                return refuse(codes::SAVES_LIMIT, "a name the restore could not reproduce");
            }
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let m = fs::symlink_metadata(e.path()).map_err(|_| io("an entry could not be read"))?;
            if m.file_attributes() & mbench_detect::fsread::ATTR_SKIP != 0 {
                if mbench_detect::fsread::is_cloud_sync_entry(&e.path()) {
                    return refuse(codes::SAVES_CLOUD_SYNC, "a cloud-sync entry inside a saves tree; nothing touched");
                }
                return refuse(codes::SAVES_REPARSE, "a link or junction inside a saves tree; nothing touched");
            }
            if m.is_dir() {
                if d + 1 > MAX_DEPTH {
                    return refuse(codes::SAVES_LIMIT, "the saves tree is too deep");
                }
                out.dirs.insert(r.clone());
                stack.push((e.path(), r, d + 1));
            } else if m.is_file() {
                out.files.insert(r);
            } else {
                return refuse(codes::SAVES_REPARSE, "neither a plain file nor a folder");
            }
            if out.dirs.len() + out.files.len() > MAX_ENTRIES {
                return refuse(codes::SAVES_LIMIT, "too many entries in a saves tree");
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ the manifest

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub rel: String,
    pub len: u64,
    pub sha256: String,
}

/// `manifest.json` of one snapshot. No path: names relative to the saves folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: String,
    pub id: String,
    /// f7: the benchmark copy this snapshot belongs to: its marker id, or a
    /// hash of the root path when the copy has no marker. Absent only in
    /// manifests written before this field (they restore only onto a copy
    /// that carries mbench's marker).
    #[serde(default)]
    pub copy_id: Option<String>,
    pub created_utc_ms: u64,
    pub settings_len: u64,
    pub settings_sha256: String,
    pub dirs: Vec<String>,
    pub files: Vec<FileEntry>,
}

fn sha_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Manifest {
    /// Every rule a restore relies on; `id` is the folder's own id.
    fn check(&self, id: &str) -> Res<()> {
        let bad = |w: &str| refuse(codes::SAVES_BACKUP_CORRUPT, format!("the snapshot manifest is invalid ({w}); nothing restored"));
        if self.schema != SCHEMA || self.id != id || RunId::parse(id).is_none() {
            return bad("schema or id");
        }
        if !sha_ok(&self.settings_sha256) || self.settings_len > FILE_CAP || self.dirs.len() + self.files.len() > MAX_ENTRIES {
            return bad("settings or size");
        }
        let mut dirs = BTreeSet::new();
        for d in &self.dirs {
            let parent_ok = d.rsplit_once('/').is_none_or(|(p, _)| dirs.contains(p));
            if !rel_ok(d) || !parent_ok || !dirs.insert(d.as_str()) {
                return bad("a folder name");
            }
        }
        let mut files = BTreeSet::new();
        let mut total = 0u64;
        for f in &self.files {
            let parent_ok = f.rel.rsplit_once('/').is_none_or(|(p, _)| dirs.contains(p));
            if !rel_ok(&f.rel) || !parent_ok || dirs.contains(f.rel.as_str()) || !files.insert(f.rel.as_str()) || !sha_ok(&f.sha256) || f.len > FILE_CAP {
                return bad("a file entry");
            }
            total += f.len;
        }
        if total > TOTAL_CAP {
            return bad("total size");
        }
        Ok(())
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The live tree and `settings.ini` equal the manifest exactly (names, bytes).
fn matches_live(t: &Target, m: &Manifest) -> Res<bool> {
    let l = list(&t.saves)?;
    let want_dirs: BTreeSet<String> = m.dirs.iter().cloned().collect();
    let want_files: BTreeSet<String> = m.files.iter().map(|f| f.rel.clone()).collect();
    if l.dirs != want_dirs || l.files != want_files {
        return Ok(false);
    }
    for f in &m.files {
        let b = read_file(&at(&t.saves, &f.rel), FILE_CAP)?;
        if b.len() as u64 != f.len || hex(&sha256(&b)) != f.sha256 {
            return Ok(false);
        }
    }
    let s = read_file(&t.settings, FILE_CAP)?;
    Ok(s.len() as u64 == m.settings_len && hex(&sha256(&s)) == m.settings_sha256)
}

/// The snapshot's copies, each verified against the manifest.
struct Copies {
    settings: Vec<u8>,
    files: BTreeMap<String, Vec<u8>>,
}

fn load(snap: &Path, id: &str) -> Res<(Manifest, Copies)> {
    let corrupt = |w: &str| Refusal::new(codes::SAVES_BACKUP_CORRUPT, format!("the snapshot is not readable or does not verify ({w}); nothing restored"));
    let text = read_file(&snap.join(MANIFEST), MANIFEST_CAP).map_err(|_| corrupt("manifest"))?;
    let m: Manifest = serde_json::from_slice(&text).map_err(|_| corrupt("manifest"))?;
    m.check(id)?;
    let settings = read_file(&snap.join("settings.ini"), FILE_CAP).map_err(|_| corrupt("settings.ini"))?;
    if settings.len() as u64 != m.settings_len || hex(&sha256(&settings)) != m.settings_sha256 {
        return Err(corrupt("settings.ini"));
    }
    let mut files = BTreeMap::new();
    let base = snap.join("saves");
    for f in &m.files {
        let b = read_file(&at(&base, &f.rel), FILE_CAP).map_err(|_| corrupt("a save file"))?;
        if b.len() as u64 != f.len || hex(&sha256(&b)) != f.sha256 {
            return Err(corrupt("a save file"));
        }
        files.insert(f.rel.clone(), b);
    }
    Ok((m, Copies { settings, files }))
}

// ------------------------------------------------------------ snapshot / restore

/// What one verified restore did (counts only).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub id: String,
    pub written_files: usize,
    pub removed_files: usize,
    pub removed_dirs: usize,
    pub made_dirs: usize,
    pub settings_written: bool,
}

impl RestoreReport {
    pub fn human(&self) -> String {
        format!(
            "saves snapshot {} restored and verified: {} files written, {} added files removed, {} added folders removed, {} folders made, settings.ini {}",
            &self.id[..8.min(self.id.len())],
            self.written_files,
            self.removed_files,
            self.removed_dirs,
            self.made_dirs,
            if self.settings_written { "written" } else { "unchanged" }
        )
    }
}

fn pending_id(snap: &Path) -> Option<String> {
    let n = snap.file_name()?.to_str()?;
    let id = n.strip_prefix("pending-")?;
    RunId::parse(id).map(|_| id.to_string())
}

/// f7: the identity of one benchmark copy: its marker copy_id when it carries
/// one (new or legacy marker), else a hash of the normalised root path.
fn copy_identity(root: &Path) -> String {
    match mbench_detect::config::read_marker(root) {
        Some(id) => id,
        None => hex(&sha256(norm(&root.to_string_lossy()).unwrap_or_default().as_bytes())),
    }
}

/// Refuse to restore a snapshot taken from another benchmark copy.
fn check_copy_identity(t: &Target, m: &Manifest) -> Res<()> {
    match &m.copy_id {
        Some(want) if *want == copy_identity(&t.root) => Ok(()),
        Some(_) => refuse(codes::SAVES_TARGET_REFUSED, "the snapshot belongs to a different benchmark copy; nothing restored, the snapshot stays"),
        None => {
            // Backward compatibility: an old manifest has no identity; it restores only
            // when the target carries mbench's own marker (mbench or legacy lbench).
            if mbench_detect::config::read_marker(&t.root).is_some() {
                Ok(())
            } else {
                refuse(codes::SAVES_TARGET_REFUSED, "the snapshot is from an older version and the target copy has no marker; nothing restored, the snapshot stays")
            }
        }
    }
}

/// Restore `pending-<id>` into the test copy, verify, then mark it restored.
fn restore_dir(t: &Target, l: &Layout, snap: &Path) -> Res<RestoreReport> {
    let id = pending_id(snap).ok_or_else(|| Refusal::new(codes::SAVES_BACKUP_CORRUPT, "not a pending snapshot folder"))?;
    if !is_under_or_eq(&snap.to_string_lossy(), &t.backup.to_string_lossy()) {
        return refuse(codes::SAVES_TARGET_REFUSED, "the snapshot is outside the saves-backup folder");
    }
    // Every copy verifies before anything is written; the snapshot must belong
    // to the copy the layout names now.
    let (m, copies) = load(snap, &id)?;
    check_copy_identity(t, &m)?;
    let live = spawn::wait_no_game(&t.root, l.game_wait);
    if live > 0 {
        return refuse(codes::SAVES_GAME_RUNNING, "a test-copy game is still running; nothing restored, the snapshot stays for the next start or `mbench recover`");
    }
    let mut rep = RestoreReport { id: id.clone(), ..RestoreReport::default() };
    let want_dirs: BTreeSet<&str> = m.dirs.iter().map(String::as_str).collect();
    let want_files: BTreeMap<&str, &FileEntry> = m.files.iter().map(|f| (f.rel.as_str(), f)).collect();
    let cur = list(&t.saves)?;
    // 1. Files the run added (or that sit where a folder belongs).
    for f in cur.files.iter().filter(|f| !want_files.contains_key(f.as_str())) {
        drop_file(t, &at(&t.saves, f), Zone::Saves)?;
        rep.removed_files += 1;
    }
    // 2. Folders the run added, deepest first, each only when empty.
    let mut extra: Vec<&String> = cur.dirs.iter().filter(|d| !want_dirs.contains(d.as_str())).collect();
    extra.sort_by(|a, b| depth(b).cmp(&depth(a)).then(b.cmp(a)));
    for d in extra {
        drop_empty_dir(t, &at(&t.saves, d), Zone::Saves)?;
        rep.removed_dirs += 1;
    }
    // 3. Missing folders, parents first.
    let mut dirs: Vec<&str> = want_dirs.iter().copied().collect();
    dirs.sort_by_key(|d| depth(d));
    for d in dirs {
        let p = at(&t.saves, d);
        if fs::symlink_metadata(&p).is_err() {
            make_dir(t, &p, Zone::Saves)?;
            rep.made_dirs += 1;
        }
    }
    // 4. Changed or missing files.
    for (rel, f) in &want_files {
        let p = at(&t.saves, rel);
        let same = fs::symlink_metadata(&p).is_ok_and(|x| x.is_file() && x.len() == f.len) && read_file(&p, FILE_CAP).is_ok_and(|b| hex(&sha256(&b)) == f.sha256);
        if !same {
            replace_file(t, &p, Zone::Saves, &copies.files[*rel], &id)?;
            rep.written_files += 1;
        }
    }
    // 5. settings.ini (an exact-name stage leftover of this snapshot, from a
    //    restore that was killed, is removed first).
    let s_stage = t.settings.with_file_name(format!("settings.ini{STAGE_INFIX}{id}"));
    if fs::symlink_metadata(&s_stage).is_ok() {
        drop_file(t, &s_stage, Zone::Settings)?;
    }
    let s_same = read_file(&t.settings, FILE_CAP).is_ok_and(|b| hex(&sha256(&b)) == m.settings_sha256);
    if !s_same {
        replace_file(t, &t.settings, Zone::Settings, &copies.settings, &id)?;
        rep.settings_written = true;
    }
    // 6. Re-verify every hash; only then mark the snapshot restored.
    if !matches_live(t, &m)? {
        return refuse(codes::SAVES_RESTORE_MISMATCH, "after the restore the saves or settings.ini still differ from the snapshot; the snapshot stays");
    }
    move_dir(t, snap, &t.backup.join(format!("restored-{id}")), (Zone::Backup, Zone::Backup))?;
    Ok(rep)
}

/// The `pending-<id>` folders and the count of `stage-*` leftovers (an
/// interrupted snapshot: never used, reported, never deleted).
fn pending(t: &Target) -> Res<(Vec<PathBuf>, usize)> {
    let Ok(rd) = fs::read_dir(&t.backup) else {
        return if fs::symlink_metadata(&t.backup).is_err() { Ok((Vec::new(), 0)) } else { Err(io("the saves-backup folder could not be listed")) };
    };
    let (mut p, mut stages) = (Vec::new(), 0);
    for e in rd {
        let e = e.map_err(|_| io("the saves-backup folder could not be listed"))?;
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("stage-") {
            stages += 1;
        } else if n.starts_with("pending-") {
            let m = fs::symlink_metadata(e.path()).map_err(|_| io("a snapshot could not be read"))?;
            if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 || pending_id(&e.path()).is_none() {
                return refuse(codes::SAVES_BACKUP_CORRUPT, "a pending snapshot entry is not a plain snapshot folder; check the saves-backup folder by hand");
            }
            p.push(e.path());
        }
    }
    Ok((p, stages))
}

/// One pack run's (or one recovery's) hold on the saves: the lock, the
/// leftover recovery, at most one snapshot. Dropping it with a snapshot
/// still held restores it (refusals after the snapshot, panics).
pub struct Session {
    t: Target,
    l: Layout,
    snap: Option<PathBuf>,
    /// The leftover snapshot restored when the session opened.
    pub recovered: Option<RestoreReport>,
    /// `stage-*` leftovers seen (reported, never used or deleted).
    pub stage_leftovers: usize,
    _lock: Lock,
}

impl Session {
    /// Take the saves lock, then restore a snapshot an interrupted run left
    /// (exactly one; more than one is refused for a human to look at).
    pub fn open(t: Target, l: &Layout) -> Res<Session> {
        let lock = spawn::acquire(&l.lock_name).map_err(|_| Refusal::new(codes::SAVES_BUSY, "another mbench run or recovery holds the saves lock"))?;
        let (p, stage_leftovers) = pending(&t)?;
        let recovered = match p.as_slice() {
            [] => None,
            [one] => Some(restore_dir(&t, l, one)?),
            _ => return refuse(codes::SAVES_BACKUP_AMBIGUOUS, "more than one pending saves snapshot; nothing restored, check the saves-backup folder by hand"),
        };
        Ok(Session { t, l: l.clone(), snap: None, recovered, stage_leftovers, _lock: lock })
    }

    /// Hash and copy the saves folder and `settings.ini` into a new
    /// `pending-<id>` snapshot (verified before it counts).
    pub fn snapshot(&mut self) -> Res<String> {
        if self.snap.is_some() {
            return refuse(codes::SAVES_IO, "a snapshot is already held");
        }
        let t = &self.t;
        if spawn::live_game_count(&t.root, &spawn::game_exe_names()) > 0 {
            return refuse(codes::SAVES_GAME_RUNNING, "a test-copy game is running; no snapshot");
        }
        let id = RunId::new().map_err(|e| Refusal::new(codes::SAVES_IO, e.detail))?.hex();
        if fs::symlink_metadata(&t.backup).is_err() {
            make_dir(t, &t.backup, Zone::Backup)?;
        }
        let stage = t.backup.join(format!("stage-{id}"));
        let sv = stage.join("saves");
        make_dir(t, &stage, Zone::Backup)?;
        make_dir(t, &sv, Zone::Backup)?;
        let sb = read_file(&t.settings, FILE_CAP)?;
        write_new(t, &stage.join("settings.ini"), Zone::Backup, &sb)?;
        let cur = list(&t.saves)?;
        let mut dirs: Vec<&String> = cur.dirs.iter().collect();
        dirs.sort_by_key(|d| depth(d));
        for d in &dirs {
            make_dir(t, &at(&sv, d), Zone::Backup)?;
        }
        let mut files = Vec::new();
        let mut total = 0u64;
        for f in &cur.files {
            let b = read_file(&at(&t.saves, f), FILE_CAP)?;
            total += b.len() as u64;
            if total > TOTAL_CAP {
                return refuse(codes::SAVES_LIMIT, "the saves folder is larger than the cap");
            }
            write_new(t, &at(&sv, f), Zone::Backup, &b)?;
            files.push(FileEntry { rel: f.clone(), len: b.len() as u64, sha256: hex(&sha256(&b)) });
        }
        let m = Manifest { schema: SCHEMA.into(), id: id.clone(), copy_id: Some(copy_identity(&t.root)), created_utc_ms: now_ms(), settings_len: sb.len() as u64, settings_sha256: hex(&sha256(&sb)), dirs: dirs.iter().map(|d| d.to_string()).collect(), files };
        let json = serde_json::to_vec_pretty(&m).map_err(|_| io("the manifest could not be made"))?;
        write_new(t, &stage.join(MANIFEST), Zone::Backup, &json)?;
        // Every copy re-read and re-hashed; the live tree did not move meanwhile.
        load(&stage, &id)?;
        if !matches_live(t, &m)? {
            return refuse(codes::SAVES_IO, "the saves changed while the snapshot was taken; no run");
        }
        let pending = t.backup.join(format!("pending-{id}"));
        move_dir(t, &stage, &pending, (Zone::Backup, Zone::Backup))?;
        self.snap = Some(pending);
        Ok(id)
    }

    /// Restore the held snapshot now (once). A failure keeps `pending-<id>`
    /// for the next start or `mbench recover`.
    pub fn restore(&mut self) -> Res<RestoreReport> {
        let Some(s) = self.snap.take() else {
            return refuse(codes::SAVES_IO, "no snapshot is held");
        };
        restore_dir(&self.t, &self.l, &s)
    }

    /// Whether a snapshot is held (taken and not yet restored).
    pub fn holds_snapshot(&self) -> bool {
        self.snap.is_some()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(s) = self.snap.take() {
            let _ = restore_dir(&self.t, &self.l, &s);
        }
    }
}

/// True when the saves-backup folder exists as a plain folder and holds no
/// entries (or is absent): no snapshot was ever left, so recovery has nothing
/// to restore even on a fresh copy that has no saves folder yet.
fn backup_is_empty(l: &Layout) -> bool {
    let backup = l.runs_dir.join(BACKUP_DIR);
    let Ok(m) = fs::symlink_metadata(&backup) else { return true };
    if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 {
        return false;
    }
    fs::read_dir(&backup).map(|mut rd| rd.next().is_none()).unwrap_or(false)
}

/// True unless the saves-backup folder is a plain folder whose entries are
/// all kept `restored-*` folders (a `pending-*` or `stage-*` entry, anything
/// else, or an unreadable folder counts as pending: fail closed).
pub fn has_pending(l: &Layout) -> bool {
    let backup = l.runs_dir.join(BACKUP_DIR);
    let Ok(m) = fs::symlink_metadata(&backup) else { return false };
    if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 {
        return true;
    }
    let Ok(rd) = fs::read_dir(&backup) else { return true };
    for e in rd {
        let Ok(e) = e else { return true };
        if !e.file_name().to_string_lossy().starts_with("restored-") {
            return true;
        }
    }
    false
}

/// `mbench recover` (saves part): check the target, take the lock, restore a
/// leftover snapshot. Lines are codes and counts only. A fresh benchmark copy
/// with no saves/settings yet and no backup folder is a calm no-op.
pub fn recover(l: &Layout, root: &Path) -> Res<Vec<String>> {
    let mut first = recover_import(l, root).unwrap_or_else(|e| vec![format!("saves: an interrupted save import's folders were left as they are ({}): {}", e.code, e.detail)]);
    let mut rest = recover_runs(l, root)?;
    first.append(&mut rest);
    Ok(first)
}

fn recover_runs(l: &Layout, root: &Path) -> Res<Vec<String>> {
    if backup_is_empty(l) {
        return Ok(vec!["saves: no pending snapshot; nothing to restore".to_string()]);
    }
    // First start: kept `restored-*` folders from runs on another copy are no
    // leftover; a never-started benchmark copy with no pending snapshot is a calm no-op.
    if !has_pending(l) && is_pinned(l, &root.to_string_lossy()) && !copy_started(root) {
        return Ok(vec!["saves: nothing to recover; this copy has not been started yet".to_string()]);
    }
    // W1: a first start that made its files but was not confirmed is no leftover either: nothing
    // to restore, and the next step is the first start again (a note, not a refusal).
    if !has_pending(l) && is_pinned(l, &root.to_string_lossy()) && mbench_detect::config::first_start_unconfirmed(&l.runs_dir, root) {
        return Ok(vec![FIRST_START_AGAIN_NOTE.to_string()]);
    }
    let t = check_target(l, root)?;
    let s = Session::open(t, l)?;
    let mut lines = vec![match &s.recovered {
        Some(r) => r.human(),
        None => "saves: no pending snapshot; nothing to restore".to_string(),
    }];
    if s.stage_leftovers > 0 {
        lines.push(format!("saves: {} unfinished snapshot folder(s) (stage-*) reported, never used, never deleted", s.stage_leftovers));
    }
    Ok(lines)
}

// ------------------------------------------------------------ save import

/// Save import: the stage folder beside the saves folder (`data\7952987A`).
pub const IMPORT_STAGE_PREFIX: &str = mbench_detect::savepaths::IMPORT_STAGE_PREFIX;
/// Save import: where an empty saves folder is set aside while the stage takes its name.
pub const IMPORT_ASIDE_PREFIX: &str = mbench_detect::savepaths::IMPORT_ASIDE_PREFIX;

/// `p` is one import stage / set-aside folder directly in `data` (named with a
/// run id), or lies inside one.
pub(crate) fn in_import_folder(p: &Path, data: &Path) -> bool {
    let (ps, ds) = (p.to_string_lossy(), data.to_string_lossy());
    if !is_under_or_eq(&ps, &ds) || norm(&ps) == norm(&ds) {
        return false;
    }
    let Ok(rest) = p.strip_prefix(data) else { return false };
    match rest.components().next() {
        Some(Component::Normal(n)) => n.to_str().and_then(|n| n.strip_prefix(IMPORT_STAGE_PREFIX).or_else(|| n.strip_prefix(IMPORT_ASIDE_PREFIX))).is_some_and(|h| RunId::parse(h).is_some()),
        _ => false,
    }
}

/// F1: how long the save import waits for the saves lock before `SAVES_BUSY`.
pub const IMPORT_LOCK_WAIT: Duration = Duration::from_secs(6);

/// What the save import may ask the host (tests replace both).
pub struct ImportChecks<'a> {
    /// `true` = a game runs from this folder, or that cannot be ruled out.
    pub game_running: &'a dyn Fn(&Path) -> bool,
    /// Called once after the stage is written and verified, before the source
    /// is fingerprinted again (tests change the source here).
    pub after_stage: &'a dyn Fn(),
    /// N1: called while the copy step holds one source save open (tests act
    /// as the user's game here).
    pub source_held: &'a dyn Fn(&Path),
}

/// What one save import did (counts only).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub files: usize,
    pub bytes: u64,
    pub dirs: usize,
    /// Unfinished import folders of an earlier, interrupted import that were removed first.
    pub leftovers_removed: usize,
    /// The set-aside empty saves folder could not be removed (it is empty and harmless).
    pub aside_left: bool,
    /// N3 / N4: nothing was copied: tidying an interrupted import left the
    /// copy holding its save (set-aside saves put back, or the import's own
    /// result kept).
    pub save_back: bool,
}

/// The production game check (F2), used by every caller of the running-game
/// check: the save import (copy and source, before and after the copy), the
/// tidy of an interrupted import, `mbench recover`, and (through
/// [`recover_import`]) the pack-run and sweep preflights. A failed process
/// snapshot counts (fail closed). The rule itself is [`game_running_in`].
pub fn game_below(root: &Path) -> bool {
    game_below_why(root).is_some()
}

/// [`game_below`] with the reason it answered "running" (`None`: nothing runs).
pub fn game_below_why(root: &Path) -> Option<RunningReason> {
    match spawn::process_list() {
        None => Some(RunningReason::NoProcessList),
        Some(procs) => running_reason_in(root, &procs),
    }
}

/// A folder of the shallow listing (see [`shallow_exe_names`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShallowFolder {
    /// The install folder itself.
    Root,
    /// The install's `bin` folder.
    Bin,
    /// A direct subfolder of `bin`.
    BinSub,
}

/// Why the shallow listing is incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incomplete {
    /// The folder holds more than [`SHALLOW_FOLDER_ENTRIES`] entries.
    TooManyEntries(ShallowFolder),
    /// `bin` holds more than [`SHALLOW_BIN_SUBFOLDERS`] subfolders.
    TooManyBinSubfolders,
    /// The folder (or one of its entries) could not be read.
    Unreadable(ShallowFolder),
}

/// Which rule of [`game_running_in`] answered "running".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunningReason {
    /// A program whose image path lies in the install runs (rule 1).
    Path,
    /// A program whose details cannot be read has the same bare exe name as a
    /// program of the install (rule 2); the name as the process snapshot gives it.
    NameMatch(String),
    /// The shallow listing hit a cap or an I/O error (rule 2's fail-closed case).
    ListingIncomplete(Incomplete),
    /// The process snapshot failed ([`game_below`] fails closed).
    NoProcessList,
}

/// The running-game rule (F2 / E, final form), for one process snapshot:
///
/// 1. A process whose image path can be read is a game from this install
///    exactly when that path, or its final (canonical) path, lies under
///    `root` (as given or as its final path; case-insensitive, [`norm`]).
///    No folder walk is involved in this decision.
/// 2. A process whose image path cannot be read counts when its bare exe name
///    (from the snapshot) is one of: the runtime exe names, the `.exe` files
///    of the SHALLOW, COMPLETE listing [`shallow_exe_names`] (the install
///    root, `bin` and the direct subfolders of `bin`, links not followed),
///    and any name the capped deep walk [`exe_names_below`] found. Only when
///    that shallow listing hits a cap or fails with an I/O error does the
///    check answer "running" (the refusal then says the install is too large
///    to check, [`shallow_listing_incomplete`]).
/// 3. A capped deep walk alone never makes unreadable processes count and
///    never refuses: real installs have hundreds of thousands of entries and
///    every Windows PC runs processes whose image a normal user cannot read.
///
/// Accepted residual: a program that lives deeper than the shallow listing
/// (for example two or more folders below `bin`, or in any folder of the root
/// other than `bin`), that the capped deep walk did not reach, AND that runs
/// under an account whose image path cannot be read is not seen. Nothing can
/// be lost by that: the source saves are only read under an oplock (a game
/// that writes breaks it and the import answers `IMPORT_SOURCE_CHANGED`), and
/// a set-aside move fails on open files.
pub fn game_running_in(root: &Path, procs: &[spawn::ProcEntry]) -> bool {
    running_reason_in(root, procs).is_some()
}

/// [`game_running_in`] with the rule that answered "running" (`None`: nothing
/// runs). The same decision in the same order: a readable path, then an
/// incomplete shallow listing, then a name match.
pub fn running_reason_in(root: &Path, procs: &[spawn::ProcEntry]) -> Option<RunningReason> {
    let mut roots = vec![root.to_string_lossy().into_owned()];
    roots.extend(canon(root));
    let under = |img: &str| roots.iter().any(|r| is_under_or_eq(img, r));
    // 1. Readable image: its path decides, nothing else.
    if procs.iter().filter_map(|p| p.image.as_deref()).any(|img| under(img) || canon(Path::new(img)).is_some_and(|c| under(&c))) {
        return Some(RunningReason::Path);
    }
    // 2. Unreadable image: its name against the install's exe names.
    let shallow = match shallow_scan(root) {
        Ok(v) => v,
        Err(k) => return Some(RunningReason::ListingIncomplete(k)),
    };
    let mut names: Vec<String> = spawn::game_exe_names().into_iter().map(str::to_string).collect();
    names.extend(shallow);
    // 3. The deep walk only adds names; its cap is ignored.
    names.extend(exe_names_below(root).0);
    procs.iter().filter(|p| p.image.is_none()).find(|p| names.iter().any(|n| n.eq_ignore_ascii_case(&p.name))).map(|p| RunningReason::NameMatch(p.name.clone()))
}

/// E: the shallow listing of `root` (see [`shallow_exe_names`]) hit a cap or
/// failed: the install is too large to check for a running game.
pub fn shallow_listing_incomplete(root: &Path) -> bool {
    shallow_scan(root).is_err()
}

/// E: the shallow listing reads at most this many entries per folder...
pub const SHALLOW_FOLDER_ENTRIES: usize = 20_000;
/// ... and at most this many direct subfolders of `bin`.
pub const SHALLOW_BIN_SUBFOLDERS: usize = 2_000;

/// E: the names of the `.exe` files directly in `root`, in `root\bin` and in
/// the direct subfolders of `bin` (where an engine or launcher program
/// lives). Complete or nothing: `None` when a folder holds more than
/// [`SHALLOW_FOLDER_ENTRIES`] entries, `bin` more than
/// [`SHALLOW_BIN_SUBFOLDERS`] subfolders, or a listing fails with an I/O
/// error. A missing root or `bin` is an empty listing. Links, junctions and
/// other reparse points among those folders (`bin` included) are never
/// entered. Metadata of the listing only (no file is opened).
pub fn shallow_exe_names(root: &Path) -> Option<Vec<String>> {
    shallow_scan(root).ok()
}

/// [`shallow_exe_names`] with the reason an incomplete listing gave up.
pub fn shallow_scan(root: &Path) -> Result<Vec<String>, Incomplete> {
    let mut names = Vec::new();
    let top = shallow_list(root, &mut names, ShallowFolder::Root)?;
    let Some(bin) = top.into_iter().find(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin"))) else { return Ok(names) };
    let subs = shallow_list(&bin, &mut names, ShallowFolder::Bin)?;
    if subs.len() > SHALLOW_BIN_SUBFOLDERS {
        return Err(Incomplete::TooManyBinSubfolders);
    }
    for d in &subs {
        shallow_list(d, &mut names, ShallowFolder::BinSub)?;
    }
    Ok(names)
}

/// One folder of [`shallow_exe_names`]: adds its `.exe` names, gives its plain
/// (non-reparse) subfolders. `Err` = over the cap or an I/O error.
fn shallow_list(dir: &Path, names: &mut Vec<String>, kind: ShallowFolder) -> Result<Vec<PathBuf>, Incomplete> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Incomplete::Unreadable(kind)),
    };
    let mut subs = Vec::new();
    for (i, e) in rd.enumerate() {
        if i >= SHALLOW_FOLDER_ENTRIES {
            return Err(Incomplete::TooManyEntries(kind));
        }
        let e = e.map_err(|_| Incomplete::Unreadable(kind))?;
        // From the directory listing itself: no link is followed.
        let m = e.metadata().map_err(|_| Incomplete::Unreadable(kind))?;
        let reparse = m.file_attributes() & mbench_detect::fsread::ATTR_REPARSE_POINT != 0;
        let n = e.file_name().to_string_lossy().into_owned();
        if m.is_dir() {
            if !reparse {
                subs.push(e.path());
            }
        } else if n.to_ascii_lowercase().ends_with(".exe") && !names.contains(&n) {
            names.push(n);
        }
    }
    Ok(subs)
}

/// N2: the deep exe walk stops at this folder depth below the root, after
/// this many entries, and after this much time (links and other reparse
/// points are never entered). It only adds names (rule 3 of [`game_running_in`]).
pub const EXE_WALK_DEPTH: usize = 6;
pub const EXE_WALK_ENTRIES: usize = 50_000;
pub const EXE_WALK_TIME: Duration = Duration::from_secs(2);

/// N2: the names of the `.exe` files in `root` and its folders, from a bounded
/// walk (depth [`EXE_WALK_DEPTH`], at most [`EXE_WALK_ENTRIES`] entries, at
/// most [`EXE_WALK_TIME`]); no link or other reparse point is followed.
/// Metadata of the listing only. The flag is true when a cap was hit (the
/// list may be incomplete; the running-game check ignores it).
pub fn exe_names_below(root: &Path) -> (Vec<String>, bool) {
    let end = std::time::Instant::now() + EXE_WALK_TIME;
    let (mut names, mut seen, mut todo, mut capped) = (Vec::new(), 0usize, vec![(root.to_path_buf(), 0usize)], false);
    while let Some((d, depth)) = todo.pop() {
        if std::time::Instant::now() > end {
            return (names, true);
        }
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            seen += 1;
            if seen > EXE_WALK_ENTRIES {
                return (names, true);
            }
            let Ok(m) = e.metadata() else { continue };
            if m.file_attributes() & mbench_detect::fsread::ATTR_REPARSE_POINT != 0 {
                continue;
            }
            let n = e.file_name().to_string_lossy().into_owned();
            if m.is_dir() {
                if depth < EXE_WALK_DEPTH {
                    todo.push((e.path(), depth + 1));
                } else {
                    capped = true;
                }
            } else if n.to_ascii_lowercase().ends_with(".exe") && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    (names, capped)
}

/// Save import (F2, N1): open one SOURCE save file for reading only, sharing
/// read, write and delete, with a read + handle oplock
/// (`mbench_detect::srcread`): a game that writes, deletes, renames or
/// renames a new file over its save breaks the oplock, the handle is closed
/// at once and the read answers `IMPORT_SOURCE_CHANGED`, so the user's own
/// game is never blocked by this tool. A file system without oplocks gets the
/// plain shared read; a file another program has open for writing is not
/// read (`IMPORT_SOURCE_CHANGED`). Reparse points refused. Consistency also
/// comes from the fingerprint before and after.
pub(crate) fn open_source(p: &Path) -> Res<mbench_detect::srcread::SourceRead> {
    reparse_free(p)?;
    match mbench_detect::srcread::open(p) {
        Ok(f) => Ok(f),
        Err(mbench_detect::srcread::OpenErr::Busy) => refuse(codes::IMPORT_SOURCE_CHANGED, "another program has a source save open for writing; nothing copied"),
        Err(mbench_detect::srcread::OpenErr::Open(_)) => Err(io("a source save file could not be opened as a plain file")),
    }
}

/// N1: the refusal for a source whose oplock broke while it was read.
fn source_changed() -> Refusal {
    Refusal::new(codes::IMPORT_SOURCE_CHANGED, "a source save changed or was replaced while it was read; nothing copied")
}

/// F6: stream `r` (at most `cap` bytes, else `SAVES_LIMIT`) through SHA-256,
/// handing every chunk to `sink`; bounded memory (one 64 KiB buffer).
fn hash_stream(mut r: impl Read, cap: u64, sink: &mut dyn FnMut(&[u8]) -> Res<()>) -> Res<(u64, String)> {
    use sha2::Digest;
    let (mut h, mut n, mut buf) = (sha2::Sha256::new(), 0u64, vec![0u8; 64 << 10]);
    loop {
        let k = r.read(&mut buf).map_err(|e| if mbench_detect::srcread::is_source_changed(&e) { source_changed() } else { io("a save file could not be read") })?;
        if k == 0 {
            break;
        }
        n += k as u64;
        if n > cap {
            return refuse(codes::SAVES_LIMIT, "a file is larger than the cap");
        }
        h.update(&buf[..k]);
        sink(&buf[..k])?;
    }
    Ok((n, hex(&h.finalize())))
}

/// Length and SHA-256 of one source save file, streamed through [`open_source`].
fn sum_source(p: &Path) -> Res<(u64, String)> {
    let mut src = open_source(p)?;
    let sum = hash_stream(&mut src, FILE_CAP, &mut |_| Ok(()))?;
    if src.finish() {
        return Err(source_changed());
    }
    Ok(sum)
}

/// Length and SHA-256 of one file the import wrote (deny-write reader), streamed.
fn sum_written(p: &Path) -> Res<(u64, String)> {
    reparse_free(p)?;
    let f = mbench_detect::fsread::open_read_deny_write(p).map_err(|_| io("a file could not be opened as a plain file"))?;
    hash_stream(&f, FILE_CAP, &mut |_| Ok(()))
}

/// F6: copy one source save into a new stage file (CREATE_NEW) in chunks;
/// gives the length and SHA-256 of what was read and written. The source is
/// closed before the stage file is flushed (N1: held no longer than needed).
/// `held` runs once while the source is open (a test seam: the "game" acts there).
fn copy_new(t: &Target, from: &Path, to: &Path, zone: Zone, held: &dyn Fn(&Path)) -> Res<(u64, String)> {
    guard(t, to, zone)?;
    let mut src = open_source(from)?;
    let mut out = saves_io::create_new(to).map_err(|_| io("a new file could not be made (CREATE_NEW)"))?;
    held(from);
    let sum = hash_stream(&mut src, FILE_CAP, &mut |b| std::io::Write::write_all(&mut out, b).map_err(|_| io("a new file could not be written")))?;
    if src.finish() {
        return Err(source_changed());
    }
    out.sync_all().map_err(|_| io("a new file could not be flushed"))?;
    Ok(sum)
}

/// Number of files in the checked target's saves tree (read-only; links refused).
pub fn saves_file_count(t: &Target) -> Res<usize> {
    list(&t.saves).map(|l| l.files.len())
}

/// The source's saves tree: every name, length and SHA-256 (read through the
/// sharing reader [`open_source`] only, streamed: bounded memory).
type Fingerprint = (Listing, BTreeMap<String, (u64, String)>);

fn fingerprint(saves: &Path) -> Res<Fingerprint> {
    let l = list(saves)?;
    let (mut sums, mut total) = (BTreeMap::new(), 0u64);
    for f in &l.files {
        let sum = sum_source(&at(saves, f))?;
        total += sum.0;
        if total > TOTAL_CAP {
            return refuse(codes::SAVES_LIMIT, "the source saves folder is larger than the cap");
        }
        sums.insert(f.clone(), sum);
    }
    Ok((l, sums))
}

/// F6: `p` is (in) the main install, by its text alone (nothing on disk is
/// touched): the dev main path or the configured main root. Callers check
/// this before any metadata of `p` is read.
pub fn source_is_main(l: &Layout, p: &Path) -> bool {
    let s = p.to_string_lossy();
    in_dev_main(&s) || in_main(&s, &l.main_root)
}

/// The source folder: a plain larp package that is neither the copy nor the
/// main install; gives its saves folder. Read-only.
fn import_source(l: &Layout, t: &Target, source: &Path) -> Res<PathBuf> {
    let ss = source.to_string_lossy().into_owned();
    if !absolute_plain(source) {
        return refuse(codes::IMPORT_SOURCE_INVALID, "the save source is not a plain path on a local drive");
    }
    if in_dev_main(&ss) || in_main(&ss, &l.main_root) {
        return refuse(codes::IMPORT_SOURCE_INVALID, "the save source is the main install; it is never read");
    }
    let rs = t.root.to_string_lossy();
    // The plain form first, then the resolved paths: the same folder can be named through an 8.3
    // short path or another spelling (the GitHub runner's temp folder is a short path).
    if path_overlaps(&ss, &rs) || canon(source).zip(canon(&t.root)).is_some_and(|(a, b)| path_overlaps(&a, &b)) {
        return refuse(codes::IMPORT_SOURCE_IS_COPY, "the save source is the benchmark copy itself");
    }
    let saves = source.join(SAVES_REL);
    reparse_free(&saves)?;
    if !mbench_detect::scan::is_package(source) {
        return refuse(codes::IMPORT_SOURCE_INVALID, "the save source is not a larp install");
    }
    // Merge with S-GENERIC: only a real play install (a plain bin\larp.exe) is ever a save
    // source; a package whose engine is another exe (a generic or launcher runtime) is not.
    if !mbench_detect::fsread::is_plain_file(&source.join("bin").join(mbench_runtime::pins::larp_exe_folded())) {
        return refuse(codes::IMPORT_SOURCE_INVALID, "the save source is not a play install with bin\\larp.exe");
    }
    if !fs::symlink_metadata(&saves).is_ok_and(|m| m.is_dir()) {
        return refuse(codes::IMPORT_SOURCE_NO_SAVE, "the save source has no saves folder");
    }
    // Final paths: the saves folder is the source's own, and the source is not the copy.
    let (csrc, csaves, croot) = (canon(source), canon(&saves), canon(&t.root));
    let want = csrc.as_ref().and_then(|r| norm(&Path::new(r).join(SAVES_REL).to_string_lossy()));
    match (&csrc, &csaves, &croot) {
        (Some(s), Some(v), Some(r)) if Some(v) == want.as_ref() => {
            if path_overlaps(s, r) {
                return refuse(codes::IMPORT_SOURCE_IS_COPY, "the save source is the benchmark copy itself (final path)");
            }
            if in_dev_main(s) || in_main(s, &l.main_root) {
                return refuse(codes::IMPORT_SOURCE_INVALID, "the save source's final path is in the main install");
            }
        }
        _ => return refuse(codes::IMPORT_SOURCE_INVALID, "the source saves folder's final path is not inside the source"),
    }
    Ok(saves)
}

/// Remove one import folder (stage or set-aside) file by file, then its
/// folders deepest first. Only plain entries; no recursive delete.
fn drop_import_tree(t: &Target, dir: &Path) -> Res<()> {
    let l = list(dir)?;
    for f in &l.files {
        drop_file(t, &at(dir, f), Zone::Import)?;
    }
    let mut dirs: Vec<&String> = l.dirs.iter().collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(depth(d)));
    for d in dirs {
        drop_empty_dir(t, &at(dir, d), Zone::Import)?;
    }
    drop_empty_dir(t, dir, Zone::Import)
}

/// G: the note mbench writes inside a folder it sets aside (holds the copy's id).
pub const ASIDE_MARKER: &str = mbench_detect::savepaths::ASIDE_MARKER;

/// G: the text of the marker in a folder set aside from the copy at `root`
/// (the copy's identity: its marker id, else a hash of its path).
pub fn aside_marker_text(root: &Path) -> String {
    copy_identity(root)
}

#[cfg(test)]
#[test]
fn the_status_reads_the_same_copy_identity() {
    for p in [r"C:\Bench\Copy", r"c:/bench/copy/", r"\\?\C:\Bench\Copy", r"D:\", r"E:\a b\Ünï"] {
        assert_eq!(copy_identity(Path::new(p)), mbench_detect::savepaths::copy_identity(Path::new(p)), "{p}");
    }
}

/// G: mark a folder the import just set aside as this copy's own (CREATE_NEW).
fn mark_aside(t: &Target, dir: &Path) -> Res<()> {
    write_new(t, &dir.join(ASIDE_MARKER), Zone::Import, copy_identity(&t.root).as_bytes())
}

/// G: `dir` carries a valid marker for this copy (a plain file holding its id).
fn aside_is_mine(t: &Target, dir: &Path) -> bool {
    let p = dir.join(ASIDE_MARKER);
    fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && m.file_attributes() & ATTR_REPARSE_POINT == 0) && read_file(&p, 256).is_ok_and(|b| b == copy_identity(&t.root).as_bytes())
}

/// The save files in a set-aside folder (its marker is not one).
fn aside_files(dir: &Path) -> Res<usize> {
    Ok(list(dir)?.files.iter().filter(|f| f.as_str() != ASIDE_MARKER).count())
}

/// G: a marked set-aside folder takes the saves folder's name again: its marker
/// is removed first (it never lands in the saves folder) and written back when
/// the rename fails.
fn put_back(t: &Target, a: &Path) -> Res<()> {
    drop_file(t, &a.join(ASIDE_MARKER), Zone::Import)?;
    if let Err(e) = move_dir(t, a, &t.saves, (Zone::Import, Zone::SavesFolder)) {
        let _ = mark_aside(t, a);
        return Err(e);
    }
    Ok(())
}

/// The sentence of a game-running refusal: B / E, a too-large install is named.
fn game_running_text(roots: &[&Path], what: &str) -> String {
    if roots.iter().any(|r| shallow_listing_incomplete(r)) {
        format!("{what}: the install is too large to check for a running game, so close the game first, then try again")
    } else {
        format!("{what}: a game is running from the benchmark copy or the save source")
    }
}

/// F3: tidy up what an interrupted import left beside the saves folder (lock
/// held by the caller). B: while a game runs from the copy nothing is moved,
/// renamed or removed (`SAVES_GAME_RUNNING`). D: a leftover that is a link
/// or junction refuses (`SAVES_REPARSE`), nothing touched. G: only a
/// set-aside folder carrying this copy's marker is ever adopted or removed;
/// one without it is left alone and reported. A marked set-aside folder is
/// put back when the saves folder is missing, or (N3) when the saves folder
/// holds no file: the empty saves folder is set aside (and marked) in its
/// turn, then removed, being empty, so nothing is overwritten. Stage folders
/// (only copies of the source's save) are removed; another marked set-aside
/// folder is removed only when it holds no file (one with files is kept and
/// reported: never delete the only copy of a save). Plain lines, one per action.
fn tidy_import_leftovers(t: &Target, data: &Path, game_running: &dyn Fn(&Path) -> bool) -> Res<Vec<String>> {
    let found = import_leftovers(data);
    if found.is_empty() {
        return Ok(Vec::new());
    }
    if game_running(&t.root) {
        return Err(Refusal::new(codes::SAVES_GAME_RUNNING, game_running_text(&[t.root.as_path()], "an interrupted save import's folders are left as they are")));
    }
    for p in &found {
        reparse_free(p)?;
        if !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
            return refuse(codes::SAVES_REPARSE, "a save import folder is not a plain folder; nothing touched");
        }
    }
    let is_aside = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(IMPORT_ASIDE_PREFIX));
    let (all_asides, stages): (Vec<PathBuf>, Vec<PathBuf>) = found.into_iter().partition(is_aside);
    let mut lines = Vec::new();
    let (mut asides, foreign): (Vec<PathBuf>, Vec<PathBuf>) = all_asides.into_iter().partition(|a| aside_is_mine(t, a));
    let with_files = asides.iter().position(|a| aside_files(a).is_ok_and(|n| n > 0));
    if !asides.is_empty() && fs::symlink_metadata(&t.saves).is_err() {
        let a = asides.remove(with_files.unwrap_or(0));
        put_back(t, &a)?;
        lines.push("saves: an interrupted save import had set the copy's saves folder aside; it is back in place".to_string());
    } else if let Some(i) = with_files {
        let empty = fs::symlink_metadata(&t.saves).is_ok_and(|m| m.is_dir()) && list(&t.saves)?.files.is_empty();
        if empty {
            let a = asides.remove(i);
            let id = RunId::new().map_err(|e| Refusal::new(codes::SAVES_IO, e.detail))?.hex();
            let spare = data.join(format!("{IMPORT_ASIDE_PREFIX}{id}"));
            move_dir(t, &t.saves, &spare, (Zone::SavesFolder, Zone::Import))?;
            if let Err(e) = mark_aside(t, &spare) {
                let _ = move_dir(t, &spare, &t.saves, (Zone::Import, Zone::SavesFolder));
                return Err(e);
            }
            if let Err(e) = put_back(t, &a) {
                let _ = drop_file(t, &spare.join(ASIDE_MARKER), Zone::Import);
                let _ = move_dir(t, &spare, &t.saves, (Zone::Import, Zone::SavesFolder));
                return Err(e);
            }
            asides.push(spare);
            lines.push("saves: the copy's own saves folder, set aside by an interrupted save import, is back in place (the empty saves folder it replaces is removed)".to_string());
        }
    }
    for s in &stages {
        drop_import_tree(t, s)?;
        lines.push("saves: an unfinished save import folder was removed (it held only a copy of your own save)".to_string());
    }
    for a in &asides {
        if aside_files(a)? == 0 {
            drop_import_tree(t, a)?;
            lines.push("saves: an empty saves folder an interrupted save import had set aside was removed".to_string());
        } else {
            lines.push("saves: a saves folder an interrupted save import had set aside holds files, so it is kept beside the saves folder (never deleted)".to_string());
        }
    }
    for _ in &foreign {
        lines.push("saves: a folder named like a save import's set-aside folder carries no mbench note, so it is left as it is (move out any file you want to keep, then delete or rename it)".to_string());
    }
    Ok(lines)
}

/// F3, `mbench recover` and (N4) the pack-run and sweep preflights: tidy
/// import leftovers of the configured copy (under the saves lock). Nothing
/// to do = no line.
pub fn recover_import(l: &Layout, root: &Path) -> Res<Vec<String>> {
    recover_import_with(l, root, &game_below)
}

/// [`recover_import`] with the game check given (tests).
pub(crate) fn recover_import_with(l: &Layout, root: &Path, game_running: &dyn Fn(&Path) -> bool) -> Res<Vec<String>> {
    let data = root.join(SAVES_REL);
    let data = data.parent().unwrap_or(root);
    if !is_pinned(l, &root.to_string_lossy()) || import_leftovers(data).is_empty() {
        return Ok(Vec::new());
    }
    let t = target_checks(l, root, Mode::Import)?;
    let _lock = spawn::acquire_within(&l.lock_name, IMPORT_LOCK_WAIT).map_err(|_| Refusal::new(codes::SAVES_BUSY, "another mbench run or recovery holds the saves lock"))?;
    tidy_import_leftovers(&t, data, game_running)
}

/// C: the layout the sweep preflight tidies an interrupted import with: the
/// configured copy's production layout when the sweep's root is that copy,
/// else that root pinned on its own (main install still refused).
pub fn layout_for_root(root: &Path, runs: &Path) -> Layout {
    // Unit tests never read the real setup file.
    let cfg = if cfg!(test) { Err(()) } else { paths::configured().map_err(|_| ()) };
    match cfg {
        Ok(cfg) if norm(&cfg.bench_root.to_string_lossy()).is_some() && norm(&cfg.bench_root.to_string_lossy()) == norm(&root.to_string_lossy()) => Layout::production_for(&cfg),
        _ => Layout::production_for(&mbench_detect::config::Config { play_install: None, bench_root: root.to_path_buf(), runs_root: runs.to_path_buf(), presentmon: PathBuf::new() }),
    }
}

/// Unfinished import folders an interrupted import left beside the saves folder.
fn import_leftovers(data: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(data) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| in_import_folder(p, data)).collect();
    v.sort();
    v
}

/// `mbench setup import-save`: copy the save files of `source`'s saves folder
/// into the configured, marked benchmark copy `root`, which must hold no save
/// yet. The source is only read (sharing reader, links refused, caps) and
/// fingerprinted before and after; everything is staged in
/// `data\7952987A\saves.mbench-import-<id>`, verified, and only then renamed
/// into place. Any failure removes the stage again; nothing is overwritten.
pub fn import_saves(l: &Layout, root: &Path, source: &Path, c: &ImportChecks) -> Res<ImportReport> {
    let t = target_checks(l, root, Mode::Import)?;
    let src = import_source(l, &t, source)?;
    if (c.game_running)(&t.root) || (c.game_running)(source) {
        return Err(Refusal::new(codes::SAVES_GAME_RUNNING, game_running_text(&[t.root.as_path(), source], "nothing copied")));
    }
    // F1: a recovery or a second import may hold the lock for a moment; wait a little before giving up.
    let _lock = spawn::acquire_within(&l.lock_name, IMPORT_LOCK_WAIT).map_err(|_| Refusal::new(codes::SAVES_BUSY, "another mbench run or recovery holds the saves lock"))?;
    if has_pending(l) {
        return refuse(codes::IMPORT_RUN_LEFTOVER, "a run's saves snapshot is still waiting to be put back; nothing copied");
    }
    let data = t.saves.parent().map(Path::to_path_buf).ok_or_else(|| io("no data folder"))?;
    let had_leftovers = !import_leftovers(&data).is_empty();
    let mut rep = ImportReport { leftovers_removed: tidy_import_leftovers(&t, &data, c.game_running)?.len(), ..ImportReport::default() };
    let saves_there = fs::symlink_metadata(&t.saves).is_ok_and(|m| m.is_dir());
    if saves_there && !list(&t.saves)?.files.is_empty() {
        // N3 / N4: tidying an interrupted import gave the copy its save back (or
        // finished it), and nothing is left beside the saves folder: done.
        if had_leftovers && import_leftovers(&data).is_empty() {
            rep.save_back = true;
            return Ok(rep);
        }
        return refuse(codes::IMPORT_TARGET_HAS_SAVE, "the benchmark copy already holds a save; nothing copied");
    }
    let (before, sums) = fingerprint(&src)?;
    if before.files.is_empty() {
        return refuse(codes::IMPORT_SOURCE_NO_SAVE, "the save source holds no save file");
    }
    let id = RunId::new().map_err(|e| Refusal::new(codes::SAVES_IO, e.detail))?.hex();
    let stage = data.join(format!("{IMPORT_STAGE_PREFIX}{id}"));
    let failed = |t: &Target, e: Refusal| -> Refusal {
        if fs::symlink_metadata(&stage).is_ok() {
            let _ = drop_import_tree(t, &stage);
        }
        e
    };
    // 1. The stage: every folder, then every file (CREATE_NEW), each re-read and compared.
    let staged = (|| -> Res<()> {
        make_dir(&t, &stage, Zone::Import)?;
        let mut dirs: Vec<&String> = before.dirs.iter().collect();
        dirs.sort_by_key(|d| depth(d));
        for d in dirs {
            make_dir(&t, &at(&stage, d), Zone::Import)?;
        }
        for (rel, sum) in &sums {
            let p = at(&stage, rel);
            if &copy_new(&t, &at(&src, rel), &p, Zone::Import, c.source_held)? != sum {
                return refuse(codes::IMPORT_SOURCE_CHANGED, "a source save changed while it was copied; nothing copied");
            }
            if &sum_written(&p)? != sum {
                return refuse(codes::IMPORT_FAILED, "a copied save file did not match its original");
            }
        }
        Ok(())
    })();
    if let Err(e) = staged {
        return Err(failed(&t, e));
    }
    (c.after_stage)();
    // 2. The source must be exactly what was copied (nothing changed it meanwhile).
    match fingerprint(&src) {
        Ok((after, s2)) if after == before && s2 == sums => {}
        _ => return Err(failed(&t, Refusal::new(codes::IMPORT_SOURCE_CHANGED, "the source saves changed while they were copied; nothing copied"))),
    }
    if (c.game_running)(&t.root) || (c.game_running)(source) {
        return Err(failed(&t, Refusal::new(codes::SAVES_GAME_RUNNING, game_running_text(&[t.root.as_path(), source], "a game started during the copy; nothing copied"))));
    }
    // 3. Into place: an empty saves folder is set aside, the stage takes its name.
    if saves_there {
        match list(&t.saves) {
            Ok(cur) if cur.files.is_empty() => {}
            Ok(_) => return Err(failed(&t, Refusal::new(codes::IMPORT_TARGET_HAS_SAVE, "the benchmark copy got a save during the copy; nothing copied"))),
            Err(e) => return Err(failed(&t, e)),
        }
        let aside = data.join(format!("{IMPORT_ASIDE_PREFIX}{id}"));
        if let Err(e) = move_dir(&t, &t.saves, &aside, (Zone::SavesFolder, Zone::Import)) {
            return Err(failed(&t, e));
        }
        // G: the set-aside folder carries this copy's marker (only a marked one is ever adopted).
        if let Err(e) = mark_aside(&t, &aside) {
            let _ = move_dir(&t, &aside, &t.saves, (Zone::Import, Zone::SavesFolder));
            return Err(failed(&t, e));
        }
        if let Err(e) = move_dir(&t, &stage, &t.saves, (Zone::Import, Zone::SavesFolder)) {
            let _ = put_back(&t, &aside);
            return Err(failed(&t, e));
        }
        rep.aside_left = drop_import_tree(&t, &aside).is_err();
    } else if let Err(e) = move_dir(&t, &stage, &t.saves, (Zone::Import, Zone::SavesFolder)) {
        return Err(failed(&t, e));
    }
    rep.files = before.files.len();
    rep.dirs = before.dirs.len();
    rep.bytes = sums.values().map(|(n, _)| n).sum();
    Ok(rep)
}
