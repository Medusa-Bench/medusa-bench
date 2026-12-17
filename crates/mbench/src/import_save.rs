// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench setup import-save [--from <folder>]`: copy the save files of a game
//! folder into the configured, marked benchmark copy, so a fresh copy can
//! reach the world a pack run needs.
//!
//! This module only resolves the source (default: the play install recorded
//! by setup, the folder make-copy copied from), checks the copy is the marked
//! benchmark copy, and turns the saves guard's codes into plain sentences. The
//! copy itself is [`saveguard::import_saves`]: the saves guard's own target
//! checks, reader and writers (source read only, links refused, caps,
//! fingerprint before and after, staged in the copy's data folder, renamed
//! into place, undone on failure, never overwriting a save).

use mbench_sweep::{codes, paths, saveguard};
use std::path::{Path, PathBuf};

/// A plain refusal: code and one sentence without paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub text: String,
}

fn fail(code: &'static str, text: &str) -> Fail {
    Fail { code, text: text.to_string() }
}

/// Everything the import reads; production from the setup file, tests over temp trees.
pub struct Inputs {
    pub root: PathBuf,
    pub layout: saveguard::Layout,
    pub play_install: Option<PathBuf>,
}

/// The one plain line of a done import.
pub fn done_line(r: &saveguard::ImportReport) -> String {
    if r.save_back {
        return "The benchmark copy has its save: an interrupted save import was tidied up, so nothing was copied. Your own save was not changed.".to_string();
    }
    let files = if r.files == 1 { "1 save file".to_string() } else { format!("{} save files", r.files) };
    format!("Copied {files} into the benchmark copy. Your own save was not changed.")
}

/// The sentence of a running-game refusal: a too-large install (with the
/// folder kind), a same-named program, or a game running from the install.
pub fn game_running_sentence(why: Option<&saveguard::RunningReason>) -> String {
    use saveguard::{Incomplete, RunningReason, ShallowFolder};
    let folder = |k: ShallowFolder| match k {
        ShallowFolder::Root => "the install folder",
        ShallowFolder::Bin => "its bin folder",
        ShallowFolder::BinSub => "a folder inside its bin folder",
    };
    match why {
        Some(RunningReason::ListingIncomplete(k)) => {
            let what = match *k {
                Incomplete::TooManyEntries(f) => format!("{} holds more than 20,000 entries", folder(f)),
                Incomplete::TooManyBinSubfolders => "its bin folder holds more than 2,000 folders".to_string(),
                Incomplete::Unreadable(f) => return format!("The install's program folder could not be checked for a running game ({} could not be read), so nothing was copied. Close the game, then try again.", folder(f)),
            };
            format!("The install's program folder is too large to check for a running game ({what}), so nothing was copied. Close the game, then try again.")
        }
        Some(RunningReason::NameMatch(n)) => {
            let name = if safe_program_name(n) { n.as_str() } else { "a program" };
            let lead = if name == "a program" { "A program".to_string() } else { format!("A program named {name}") };
            format!("{lead} is running and this install holds a program with the same name, so it cannot be told apart from the game. Close it, or move that file out of the install, then try again.")
        }
        Some(RunningReason::Path | RunningReason::NoProcessList) | None => "A game is running. Close it, then try again.".to_string(),
    }
}

/// A bare exe file name that may be printed: letters, digits and `._-`, 1 to 48 characters.
fn safe_program_name(n: &str) -> bool {
    (1..=48).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// The plain sentence for a saves-guard refusal of an import (`why`: the
/// reason the running-game check answered "running", when it did).
fn plain(e: &mbench_sweep::Refusal, why: Option<&saveguard::RunningReason>) -> Fail {
    if e.code == codes::SAVES_GAME_RUNNING {
        return Fail { code: e.code, text: game_running_sentence(why) };
    }
    let text = match e.code {
        codes::IMPORT_SOURCE_INVALID => "That folder is not a game install a save can be copied from. Pick your own larp install.",
        codes::IMPORT_SOURCE_IS_COPY => "That folder is the benchmark copy itself. Pick your own game install.",
        codes::IMPORT_SOURCE_NO_SAVE => "Your game install has no save yet. Play there until the game has saved once, then try again.",
        codes::IMPORT_SOURCE_CHANGED => "Your save changed while it was being copied, so nothing was copied. Close the game, then try again.",
        codes::IMPORT_TARGET_HAS_SAVE => "The benchmark copy already has a save, so nothing was copied or replaced.",
        codes::IMPORT_RUN_LEFTOVER => "An earlier run still has to put the copy's saves back. Press Recover, then try again.",
        codes::SAVES_BUSY | codes::SWEEP_BUSY => "Another mbench run or recovery is busy. Wait for it to finish, then try again.",
        codes::SAVES_REPARSE => "A folder on the way goes through a link or junction, so nothing was copied.",
        codes::SAVES_CLOUD_SYNC => mbench_detect::fsread::CLOUD_SYNC_MESSAGE,
        codes::SAVES_LIMIT => "The save folder is larger or deeper than expected, or holds an unusual name, so nothing was copied.",
        codes::COPY_NOT_STARTED => saveguard::NOT_STARTED_TEXT,
        codes::SAVES_MAIN_REFUSED | codes::SAVES_TARGET_REFUSED => "This is not the configured benchmark copy, or a folder on its path is a link. Make or adopt the benchmark copy in the setup steps.",
        _ => "The save could not be copied, and nothing was changed. Try again.",
    };
    let code = match e.code {
        codes::SWEEP_BUSY => codes::SAVES_BUSY,
        codes::IMPORT_SOURCE_INVALID
        | codes::IMPORT_SOURCE_IS_COPY
        | codes::IMPORT_SOURCE_NO_SAVE
        | codes::IMPORT_SOURCE_CHANGED
        | codes::IMPORT_TARGET_HAS_SAVE
        | codes::IMPORT_RUN_LEFTOVER
        | codes::SAVES_GAME_RUNNING
        | codes::SAVES_BUSY
        | codes::SAVES_REPARSE
        | codes::SAVES_CLOUD_SYNC
        | codes::SAVES_LIMIT
        | codes::COPY_NOT_STARTED
        | codes::SAVES_MAIN_REFUSED
        | codes::SAVES_TARGET_REFUSED => e.code,
        _ => codes::IMPORT_FAILED,
    };
    fail(code, text)
}

/// The source folder: `--from` (a plain path on a local drive, not a cloud
/// folder) or the recorded play install.
fn source_of(i: &Inputs, from: Option<&Path>) -> Result<PathBuf, Fail> {
    let bad = || fail(codes::IMPORT_SOURCE_INVALID, "That game folder is not a plain path on a local drive.");
    let main = || fail(codes::IMPORT_SOURCE_INVALID, "That folder is your main game install; it is never read. Pick your own larp install.");
    let p = match from {
        Some(f) => {
            // F6: the main install is refused by its text before anything under it is touched.
            if f.is_absolute() && saveguard::source_is_main(&i.layout, f) {
                return Err(main());
            }
            let s = f.to_str().ok_or_else(bad)?;
            mbench_detect::config::check_path(s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| bad())?
        }
        None => i.play_install.clone().ok_or_else(|| fail(codes::IMPORT_SOURCE_INVALID, "No game install is recorded to copy the save from. Make the benchmark copy from your install first, or name the folder."))?,
    };
    if saveguard::source_is_main(&i.layout, &p) {
        return Err(main());
    }
    if mbench_detect::fsread::cloud_sync_root(&p).is_some() {
        return Err(fail(codes::SAVES_CLOUD_SYNC, mbench_detect::fsread::CLOUD_SYNC_MESSAGE));
    }
    Ok(p)
}

/// The copy must be the marked benchmark copy; then the source folder.
fn marked_copy_source(i: &Inputs, from: Option<&Path>) -> Result<PathBuf, Fail> {
    let root = &i.root;
    if !mbench_detect::fsread::is_plain_dir(root) || mbench_detect::config::read_marker(root).is_none() || mbench_vicehook::state::check_package(root).is_err() {
        return Err(fail("COPY_MARKER_MISSING", "This folder is not a benchmark copy made by mbench. Make the copy (or adopt it) first."));
    }
    source_of(i, from)
}

/// The import with explicit checks (tests pass their own).
#[cfg(test)]
pub fn run_with(i: &Inputs, from: Option<&Path>, checks: &saveguard::ImportChecks) -> Result<saveguard::ImportReport, Fail> {
    let src = marked_copy_source(i, from)?;
    saveguard::import_saves(&i.layout, &i.root, &src, checks).map_err(|e| plain(&e, None))
}

/// The import with a running-game check that says why (`why`); the first
/// reason it gave picks the refusal sentence. Which cases refuse is the
/// check's own decision (`why(..).is_some()`), unchanged.
pub fn run_why(i: &Inputs, from: Option<&Path>, why: &dyn Fn(&Path) -> Option<saveguard::RunningReason>) -> Result<saveguard::ImportReport, Fail> {
    let first = std::cell::RefCell::new(None);
    let game_running = |p: &Path| {
        let r = why(p);
        let mut f = first.borrow_mut();
        if f.is_none() {
            f.clone_from(&r);
        }
        r.is_some()
    };
    let src = marked_copy_source(i, from)?;
    saveguard::import_saves(&i.layout, &i.root, &src, &saveguard::ImportChecks { game_running: &game_running, after_stage: &|| {}, source_held: &|_| {} }).map_err(|e| plain(&e, first.borrow().as_ref()))
}

/// The production import: the real game check, no test hook.
pub fn run(i: &Inputs, from: Option<&Path>) -> Result<saveguard::ImportReport, Fail> {
    run_why(i, from, &saveguard::game_below_why)
}

/// The production inputs from the setup file (configured, marked copy).
pub fn production() -> Result<Inputs, Fail> {
    let cfg = paths::configured().map_err(|e| if paths::unconfigured(&e) { fail("COPY_NOT_CONFIGURED", "No benchmark copy is set up yet. Make or adopt one in the setup steps first.") } else { Fail { code: e.code, text: "The setup file could not be used. Run the setup again, then try again.".into() } })?;
    Ok(Inputs { root: cfg.bench_root.clone(), layout: saveguard::Layout::production_for(&cfg), play_install: cfg.play_install.clone() })
}

/// make-copy's automatic import: `Ok(None)` when the install has no save to copy.
pub fn after_make_copy() -> Result<Option<String>, mbench_setup::Refusal> {
    let r = production().and_then(|i| run(&i, None));
    match r {
        Ok(rep) => Ok(Some(done_line(&rep))),
        Err(f) if f.code == codes::IMPORT_SOURCE_NO_SAVE => Ok(None),
        Err(f) => Err(mbench_setup::Refusal { code: f.code, text: f.text }),
    }
}

#[cfg(test)]
mod tests;
