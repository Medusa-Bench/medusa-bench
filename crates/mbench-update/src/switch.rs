// SPDX-License-Identifier: GPL-3.0-or-later
//! Requirement 7: the journaled switch and its recovery.
//!
//! State machine (journal `<install>\.update\journal.json`, written
//! atomically; its absence means "no switch in progress"):
//!
//! ```text
//!   (no journal) --write journal step=begin--> BEGIN
//!   BEGIN: for the folder app:
//!            <install>\app -> .update\aside\app       (when the old one exists)
//!            .update\staged\app -> <install>\app
//!          for each file (README.txt, MedusaBench.exe):
//!            copy <install>\file -> .update\aside\file (when the old one exists;
//!                 via a temp name, so aside\file only exists complete)
//!            .update\staged\file replaces <install>\file in one rename
//!   BEGIN --write journal step=committed--> COMMITTED
//!   COMMITTED: drop .update\previous (the older generation),
//!              .update\aside -> .update\previous,
//!              drop staged.json, staged.json.sig, .update\staged,
//!              drop the journal (last)  --> (no journal)
//! ```
//!
//! Recovery (next start, or a failed move): a BEGIN journal is rolled back
//! (each new item that is in place goes back to `staged\`, each old item in
//! `aside\` comes back), a COMMITTED journal is completed. Every step decides
//! from what is on disk, so recovery can itself be interrupted and re-run.
//!
//! F1: files are switched keep-then-replace, so the name `MedusaBench.exe`
//! names the old launcher or the new one at every moment of the switch and of
//! its rollback (a crash or power cut never leaves a folder without a launcher
//! to start, which is what runs the recovery). A file rollback copies the new
//! file back to `staged\` first (for a retry), then the old copy in `aside\`
//! replaces it in one rename. A folder cannot be replaced in one rename, so a
//! stop between the two moves of `app` leaves no `app\`; recovery then runs
//! from [`Install::for_recovery`].

use crate::manifest::{Manifest, TOP_LEVEL};
use crate::stage::Install;
use crate::{refuse, write, Refusal};
use mbench_detect::fsread;
use std::path::Path;

pub const SCHEMA: &str = "mbench-update-journal/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Begin,
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    pub step: Step,
    /// Top-level items being switched, in order.
    pub items: Vec<String>,
    /// Which of them existed in the old release.
    pub old_present: Vec<String>,
    pub to_version: String,
    pub sequence: u64,
}

/// A point inside the switch, for the interruption tests (a hook returning
/// `false` stops the switch right there, as a crash or power cut would).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Point {
    JournalBegun,
    Aside(String),
    Placed(String),
    Committed,
    PreviousDropped,
    PreviousKept,
    StagedDropped,
}

/// The result of a recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovered {
    Nothing,
    RolledBack,
    Completed,
}

fn journal_bytes(j: &Journal) -> Vec<u8> {
    let v = serde_json::json!({
        "schema": SCHEMA,
        "step": match j.step { Step::Begin => "begin", Step::Committed => "committed" },
        "items": j.items,
        "old_present": j.old_present,
        "to_version": j.to_version,
        "sequence": j.sequence,
    });
    let mut b = serde_json::to_vec(&v).unwrap_or_default();
    b.push(b'\n');
    b
}

fn journal_bad<T>() -> Result<T, Refusal> {
    refuse("UPDATE_JOURNAL_INVALID", "An interrupted update left a record that cannot be read, so nothing was changed. Download the new version from the releases page and extract it into a new folder.")
}

pub fn parse_journal(b: &[u8]) -> Result<Journal, Refusal> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(b) else { return journal_bad() };
    let Some(o) = v.as_object() else { return journal_bad() };
    if o.get("schema").and_then(|s| s.as_str()) != Some(SCHEMA) || o.len() != 6 {
        return journal_bad();
    }
    let step = match o.get("step").and_then(|s| s.as_str()) {
        Some("begin") => Step::Begin,
        Some("committed") => Step::Committed,
        _ => return journal_bad(),
    };
    let names = |k: &str| -> Option<Vec<String>> {
        let a = o.get(k)?.as_array()?;
        let mut out = Vec::new();
        for x in a {
            let s = x.as_str()?;
            if !TOP_LEVEL.contains(&s) || out.iter().any(|y: &String| y == s) {
                return None;
            }
            out.push(s.to_string());
        }
        Some(out)
    };
    let (Some(items), Some(old_present)) = (names("items"), names("old_present")) else { return journal_bad() };
    if items.is_empty() || !old_present.iter().all(|x| items.contains(x)) {
        return journal_bad();
    }
    let to_version = o.get("to_version").and_then(|s| s.as_str()).filter(|s| crate::version::parse(s).is_some()).map(str::to_string);
    let sequence = o.get("sequence").and_then(|s| s.as_u64());
    let (Some(to_version), Some(sequence)) = (to_version, sequence) else { return journal_bad() };
    Ok(Journal { step, items, old_present, to_version, sequence })
}

fn read_journal(inst: &Install) -> Result<Option<Journal>, Refusal> {
    let p = inst.journal();
    if !fsread::exists_nofollow(&p) {
        return Ok(None);
    }
    let Ok(b) = fsread::read_capped(&p, 16 * 1024) else { return journal_bad() };
    parse_journal(&b).map(Some)
}

fn put_journal(inst: &Install, j: &Journal) -> std::io::Result<()> {
    write::put_atomic(&inst.journal(), &journal_bytes(j))
}

fn there(p: &Path) -> bool {
    fsread::exists_nofollow(p)
}

/// F1: recovery could not finish (a file is held, often by a virus scanner
/// that checks the new files). The journal stays, so the next start tries again.
fn stuck() -> Refusal {
    Refusal::new(
        "UPDATE_ROLLBACK_FAILED",
        "An interrupted update could not be undone yet because a file is in use (often a virus scanner checking the new files). Close every Medusa Bench window, wait a minute and start Medusa Bench again: it tries again at every start. If this keeps happening, download Medusa Bench again from the releases page and extract it into a new folder.",
    )
}

fn switch_failed() -> Refusal {
    Refusal::new("UPDATE_SWITCH_FAILED", "The update could not replace the program files (a file may be in use), so the previous version was put back. Close every Medusa Bench window and try again.")
}

fn interrupted() -> Refusal {
    Refusal::new("UPDATE_INTERRUPTED", "The update was interrupted.")
}

/// The switch. The caller holds the install's lock, checked that no program
/// of the install and no game runs, verified every staged file against `m`
/// (hash included) and checked the folder is writable.
pub fn switch(inst: &Install, m: &Manifest, hook: &mut dyn FnMut(&Point) -> bool) -> Result<(), Refusal> {
    if read_journal(inst)?.is_some() {
        return refuse("UPDATE_BUSY", "An earlier update has not finished. Start Medusa Bench again to finish or undo it, then try again.");
    }
    let staged = inst.staged_dir();
    let items: Vec<String> = m.top_items().into_iter().map(str::to_string).collect();
    if items.is_empty() || !items.iter().all(|i| there(&staged.join(i))) {
        return refuse("UPDATE_NOT_STAGED", "The downloaded update is incomplete. Press Update now to download it again.");
    }
    let old_present: Vec<String> = items.iter().filter(|i| there(&inst.root.join(i))).cloned().collect();
    let aside = inst.aside_dir();
    write::drop_tree(&aside).map_err(|_| switch_failed())?;
    write::make_dir(&aside).map_err(|_| switch_failed())?;
    let mut j = Journal { step: Step::Begin, items: items.clone(), old_present: old_present.clone(), to_version: m.version.clone(), sequence: m.sequence };
    put_journal(inst, &j).map_err(|_| switch_failed())?;
    if !hook(&Point::JournalBegun) {
        return Err(interrupted());
    }
    for item in &items {
        let live = inst.root.join(item);
        if item != crate::APP_DIR {
            // A file: keep a copy of the old one, then replace in one rename.
            if old_present.contains(item) {
                if write::copy_new_file(&live, &aside.join(item), crate::manifest::FILE_MAX).is_err() {
                    return Err(rollback(inst, &j).err().unwrap_or_else(switch_failed));
                }
                if !hook(&Point::Aside(item.clone())) {
                    return Err(interrupted());
                }
            }
            let placed = if old_present.contains(item) { write::replace_file(&staged.join(item), &live) } else { write::move_entry(&staged.join(item), &live) };
            if placed.is_err() {
                return Err(rollback(inst, &j).err().unwrap_or_else(switch_failed));
            }
            if !hook(&Point::Placed(item.clone())) {
                return Err(interrupted());
            }
            continue;
        }
        if old_present.contains(item) {
            if write::move_entry(&live, &aside.join(item)).is_err() {
                return Err(rollback(inst, &j).err().unwrap_or_else(switch_failed));
            }
            if !hook(&Point::Aside(item.clone())) {
                return Err(interrupted());
            }
        }
        if write::move_entry(&staged.join(item), &live).is_err() {
            return Err(rollback(inst, &j).err().unwrap_or_else(switch_failed));
        }
        if !hook(&Point::Placed(item.clone())) {
            return Err(interrupted());
        }
    }
    j.step = Step::Committed;
    if put_journal(inst, &j).is_err() {
        return Err(rollback(inst, &j).err().unwrap_or_else(switch_failed));
    }
    if !hook(&Point::Committed) {
        return Err(interrupted());
    }
    complete(inst, hook)
}

/// Undo a BEGIN switch from what is on disk; the journal goes last.
fn rollback(inst: &Install, j: &Journal) -> Result<(), Refusal> {
    let staged = inst.staged_dir();
    let aside = inst.aside_dir();
    for item in j.items.iter().rev() {
        let live = inst.root.join(item);
        let was_old = j.old_present.contains(item);
        if was_old && item != crate::APP_DIR {
            // A file with a complete old copy in aside\: keep the new one in
            // staged\ for a retry (when it is in place and not there yet), then
            // the old copy replaces it in one rename (the name never goes away).
            // Without that copy the old file never left its place.
            let (kept, st) = (aside.join(item), staged.join(item));
            if there(&kept) {
                if there(&live) && !there(&st) {
                    write::ensure_dir(&staged).map_err(|_| stuck())?;
                    write::copy_new_file(&live, &st, crate::manifest::FILE_MAX).map_err(|_| stuck())?;
                }
                write::replace_file(&kept, &live).map_err(|_| stuck())?;
            }
            continue;
        }
        let new_in_place = there(&live) && !there(&staged.join(item)) && (there(&aside.join(item)) || !was_old);
        if new_in_place {
            write::ensure_dir(&staged).map_err(|_| stuck())?;
            write::move_entry(&live, &staged.join(item)).map_err(|_| stuck())?;
        }
        if was_old && there(&aside.join(item)) && !there(&live) {
            write::move_entry(&aside.join(item), &live).map_err(|_| stuck())?;
        }
    }
    // Every old item must be back (and none left in aside\) before the journal goes.
    if j.old_present.iter().any(|i| !there(&inst.root.join(i)) || there(&aside.join(i))) {
        return Err(stuck());
    }
    write::drop_tree(&aside).map_err(|_| stuck())?;
    write::drop_file(&inst.journal()).map_err(|_| stuck())
}

/// Finish a COMMITTED switch: keep one previous version, drop the staged
/// record, drop the journal last. Idempotent.
fn complete(inst: &Install, hook: &mut dyn FnMut(&Point) -> bool) -> Result<(), Refusal> {
    let fail = || Refusal::new("UPDATE_CLEANUP_FAILED", "The update is installed, but its leftover files could not be tidied up yet. This is finished the next time Medusa Bench starts.");
    let aside = inst.aside_dir();
    let previous = inst.previous_dir();
    if there(&aside) {
        write::drop_tree(&previous).map_err(|_| fail())?;
        if !hook(&Point::PreviousDropped) {
            return Err(interrupted());
        }
        write::move_entry(&aside, &previous).map_err(|_| fail())?;
        if !hook(&Point::PreviousKept) {
            return Err(interrupted());
        }
    }
    write::drop_file(&inst.staged_manifest()).map_err(|_| fail())?;
    write::drop_file(&inst.staged_sig()).map_err(|_| fail())?;
    write::drop_tree(&inst.staged_dir()).map_err(|_| fail())?;
    if !hook(&Point::StagedDropped) {
        return Err(interrupted());
    }
    write::drop_file(&inst.journal()).map_err(|_| fail())
}

/// Recovery with the lock already held.
pub fn recover_locked(inst: &Install) -> Result<Recovered, Refusal> {
    match read_journal(inst)? {
        None => Ok(Recovered::Nothing),
        Some(j) if j.step == Step::Begin => rollback(inst, &j).map(|_| Recovered::RolledBack),
        Some(_) => complete(inst, &mut |_| true).map(|_| Recovered::Completed),
    }
}

/// Recovery at start: take the lock (skip when a step is running), then
/// finish or undo an interrupted switch.
pub fn recover(inst: &Install) -> Result<Recovered, Refusal> {
    if !there(&inst.journal()) {
        return Ok(Recovered::Nothing);
    }
    let _lock = inst.lock()?;
    recover_locked(inst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sig::testkey::TestKey;
    use crate::stage::fixture::*;
    use crate::stage::{prepare, Install};
    use mbench_testkit as tk;

    struct Setup {
        /// The temp folder, kept alive for the test.
        _t: Box<dyn std::any::Any>,
        root: std::path::PathBuf,
        inst: Install,
        m: Manifest,
        new: Vec<(String, Vec<u8>)>,
    }

    fn setup() -> Setup {
        let t = tk::temp();
        let root = install(t.path());
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let key = TestKey::generate();
        let rel = release(&key, 1, "0.1.2", default_files(b"MZ new helper"));
        let inst = Install::at(&root).unwrap();
        let s = prepare(&inst, &rel.manifest, &rel.sig, &rel.zip, std::slice::from_ref(&key.public), "0.1.1", &record).unwrap();
        Setup { _t: Box::new(t), root, inst, m: s.manifest, new: sorted(rel.files) }
    }

    fn all_points(m: &Manifest) -> Vec<Point> {
        let mut v = vec![Point::JournalBegun];
        for i in m.top_items() {
            v.push(Point::Aside(i.to_string()));
            v.push(Point::Placed(i.to_string()));
        }
        v.extend([Point::Committed, Point::PreviousDropped, Point::PreviousKept, Point::StagedDropped]);
        v
    }

    #[test]
    fn a_full_switch_installs_the_new_release_and_keeps_the_old_one() {
        let s = setup();
        switch(&s.inst, &s.m, &mut |_| true).unwrap();
        assert_eq!(live(&s.root), s.new);
        assert_eq!(snapshot(&s.inst.previous_dir()), old_files(), "the old release is kept one step back, files only in it included");
        for p in [s.inst.journal(), s.inst.aside_dir(), s.inst.staged_dir(), s.inst.staged_manifest(), s.inst.staged_sig()] {
            assert!(!p.exists(), "{}", p.display());
        }
        assert_eq!(recover(&s.inst).unwrap(), Recovered::Nothing);
    }

    #[test]
    fn an_interruption_at_every_step_is_rolled_back_or_completed() {
        let probe = setup();
        let points = all_points(&probe.m);
        drop(probe);
        assert!(points.contains(&Point::Aside("app".into())) && points.contains(&Point::Aside("MedusaBench.exe".into())));
        for stop_at in points {
            let s = setup();
            let e = switch(&s.inst, &s.m, &mut |p| *p != stop_at).unwrap_err();
            assert_eq!(e.code, "UPDATE_INTERRUPTED", "{stop_at:?}");
            assert!(s.inst.journal().exists(), "{stop_at:?}: the journal is removed last");
            // F1 (b): the launcher's name is never missing.
            assert!(fsread::is_plain_file(&s.root.join("MedusaBench.exe")), "{stop_at:?}: no launcher left to start");
            // F1 (a): recovery runs from an Install built AFTER the stop, as
            // the next start does; without app\ only the recovery shape fits.
            if stop_at == Point::Aside("app".into()) {
                assert_eq!(Install::at(&s.root).unwrap_err().code, "UPDATE_NOT_INSTALLED", "no app folder at this point");
            }
            let fresh = Install::at_or_for_recovery(&s.root).unwrap();
            let committed = matches!(stop_at, Point::Committed | Point::PreviousDropped | Point::PreviousKept | Point::StagedDropped);
            let r = recover(&fresh).unwrap();
            assert!(Install::at(&s.root).is_ok(), "{stop_at:?}: the release shape is back");
            assert!(!s.inst.journal().exists(), "{stop_at:?}");
            if committed {
                assert_eq!(r, Recovered::Completed, "{stop_at:?}");
                assert_eq!(live(&s.root), s.new, "{stop_at:?}");
                assert_eq!(snapshot(&s.inst.previous_dir()), old_files(), "{stop_at:?}");
                assert!(!s.inst.staged_dir().exists() && !s.inst.aside_dir().exists(), "{stop_at:?}");
            } else {
                assert_eq!(r, Recovered::RolledBack, "{stop_at:?}");
                assert_eq!(live(&s.root), old_files(), "{stop_at:?}: the old release is back");
                assert_eq!(snapshot(&s.inst.staged_dir()), s.new, "{stop_at:?}: the staged release is intact for a retry");
                // ... and the retry works.
                switch(&s.inst, &s.m, &mut |_| true).unwrap();
                assert_eq!(live(&s.root), s.new, "{stop_at:?}");
            }
        }
    }

    #[test]
    fn recovery_can_itself_be_interrupted_and_rerun() {
        let s = setup();
        let _ = switch(&s.inst, &s.m, &mut |p| *p != Point::Placed("README.txt".into()));
        // Simulate a rollback stopped half way: put the app folder back by hand.
        tk::mv(&s.root.join("app"), &s.inst.staged_dir().join("app"));
        tk::mv(&s.inst.aside_dir().join("app"), &s.root.join("app"));
        assert_eq!(recover(&s.inst).unwrap(), Recovered::RolledBack);
        assert_eq!(live(&s.root), old_files());
    }

    /// F1: a launcher rollback stopped after the new launcher was copied back
    /// to staged\ but before the old one replaced it is finished on the next run.
    #[test]
    fn a_launcher_rollback_stopped_half_way_is_finished() {
        let s = setup();
        let _ = switch(&s.inst, &s.m, &mut |p| *p != Point::Placed("MedusaBench.exe".into()));
        assert_eq!(std::fs::read(s.root.join("MedusaBench.exe")).unwrap(), b"MZ new launcher");
        tk::put(&s.inst.staged_dir(), "MedusaBench.exe", std::fs::read(s.root.join("MedusaBench.exe")).unwrap());
        let fresh = Install::at_or_for_recovery(&s.root).unwrap();
        assert_eq!(recover(&fresh).unwrap(), Recovered::RolledBack);
        assert_eq!(live(&s.root), old_files());
        assert_eq!(snapshot(&s.inst.staged_dir()), s.new);
    }

    /// F1: when recovery cannot finish (a scanner holds the launcher), it says
    /// what to do, keeps the journal and the old copy, and the next start
    /// finishes it.
    #[test]
    fn a_held_file_during_recovery_keeps_the_journal_for_the_next_start() {
        let s = setup();
        let _ = switch(&s.inst, &s.m, &mut |p| *p != Point::Placed("MedusaBench.exe".into()));
        let hold = tk::hold_no_share_for(&s.root.join("MedusaBench.exe"), std::time::Duration::from_secs(6));
        let e = recover(&Install::at_or_for_recovery(&s.root).unwrap()).unwrap_err();
        hold.join().unwrap();
        assert_eq!(e.code, "UPDATE_ROLLBACK_FAILED");
        assert!(e.text.contains("start Medusa Bench again") && e.text.contains("every start"), "{}", e.text);
        assert!(s.inst.journal().exists() && s.inst.aside_dir().join("MedusaBench.exe").exists(), "nothing lost");
        assert_eq!(recover(&Install::at_or_for_recovery(&s.root).unwrap()).unwrap(), Recovered::RolledBack);
        assert_eq!(live(&s.root), old_files());
        assert_eq!(snapshot(&s.inst.staged_dir()), s.new);
    }

    /// F1: an interrupted switch left by the earlier two-step launcher move
    /// (old launcher in aside\, no launcher in place) is still rolled back.
    #[test]
    fn a_journal_from_the_two_step_launcher_move_is_rolled_back() {
        let s = setup();
        let _ = switch(&s.inst, &s.m, &mut |p| *p != Point::Placed("README.txt".into()));
        tk::mv(&s.root.join("MedusaBench.exe"), &s.inst.aside_dir().join("MedusaBench.exe"));
        let fresh = Install::for_recovery(&s.root).unwrap();
        assert_eq!(recover(&fresh).unwrap(), Recovered::RolledBack);
        assert_eq!(live(&s.root), old_files());
        assert_eq!(snapshot(&s.inst.staged_dir()), s.new);
    }

    #[test]
    fn a_locked_file_makes_the_switch_roll_back_on_its_own() {
        let s = setup();
        // Hold the old launcher open without sharing: it cannot be moved aside.
        let hold = tk::hold_no_share_for(&s.root.join("MedusaBench.exe"), std::time::Duration::from_secs(6));
        let e = switch(&s.inst, &s.m, &mut |_| true).unwrap_err();
        hold.join().unwrap();
        assert_eq!(e.code, "UPDATE_SWITCH_FAILED");
        assert_eq!(live(&s.root), old_files());
        assert!(!s.inst.journal().exists());
        assert_eq!(snapshot(&s.inst.staged_dir()), s.new);
    }

    #[test]
    fn only_one_previous_version_is_kept() {
        let s = setup();
        switch(&s.inst, &s.m, &mut |_| true).unwrap();
        // A second update on top: the first previous version is removed.
        let key = TestKey::generate();
        let record = s.root.parent().unwrap().join("la2");
        let mut files = default_files(b"MZ third helper");
        files[0].1 = b"MZ third launcher".to_vec();
        let rel = release(&key, 2, "0.1.3", files);
        let st = prepare(&s.inst, &rel.manifest, &rel.sig, &rel.zip, std::slice::from_ref(&key.public), "0.1.2", &record).unwrap();
        switch(&s.inst, &st.manifest, &mut |_| true).unwrap();
        assert_eq!(live(&s.root), sorted(rel.files));
        assert_eq!(snapshot(&s.inst.previous_dir()), s.new);
        let entries: Vec<_> = std::fs::read_dir(s.inst.update_dir()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(entries, ["previous"], "nothing else is left in .update");
    }

    #[test]
    fn journal_parser_is_strict() {
        let ok = br#"{"schema":"mbench-update-journal/1","step":"begin","items":["app","MedusaBench.exe"],"old_present":["app"],"to_version":"0.1.2","sequence":1}"#;
        assert_eq!(parse_journal(ok).unwrap().step, Step::Begin);
        for bad in [
            r#"{"schema":"mbench-update-journal/1","step":"begin","items":["..\\x"],"old_present":[],"to_version":"0.1.2","sequence":1}"#,
            r#"{"schema":"mbench-update-journal/1","step":"begin","items":["app"],"old_present":["README.txt"],"to_version":"0.1.2","sequence":1}"#,
            r#"{"schema":"mbench-update-journal/1","step":"later","items":["app"],"old_present":[],"to_version":"0.1.2","sequence":1}"#,
            r#"{"schema":"mbench-update-journal/1","step":"begin","items":["app","app"],"old_present":[],"to_version":"0.1.2","sequence":1}"#,
            r#"{"schema":"mbench-update-journal/1","step":"begin","items":[],"old_present":[],"to_version":"0.1.2","sequence":1}"#,
            r#"{"schema":"x","step":"begin","items":["app"],"old_present":[],"to_version":"0.1.2","sequence":1}"#,
            "not json",
        ] {
            assert!(parse_journal(bad.as_bytes()).is_err(), "{bad}");
        }
        // A broken journal on disk stops recovery without changing anything.
        let s = setup();
        tk::put(&s.inst.update_dir(), "journal.json", "{broken");
        assert_eq!(recover(&s.inst).unwrap_err().code, "UPDATE_JOURNAL_INVALID");
        assert_eq!(live(&s.root), old_files());
    }
}
