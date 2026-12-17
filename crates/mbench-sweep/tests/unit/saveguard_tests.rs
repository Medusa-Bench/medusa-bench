// SPDX-License-Identifier: GPL-3.0-or-later
//! SECST-9 (BUILD-LOOP D1): the saves + settings.ini guard on temp trees
//! only (a fake package, a fake runs folder, a "main install" that does not
//! exist). Nothing here reads or writes the real test copy or main install.

use crate::codes;
use crate::saveguard::{check_first_start_target, check_target, copy_started, has_pending, recover, runs_dir_creatable, Layout, Session, BACKUP_DIR, NOT_CONFIRMED_TEXT, NOT_STARTED_TEXT};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static N: AtomicUsize = AtomicUsize::new(0);

struct Tree {
    t: tk::TempDir,
    root: PathBuf,
    layout: Layout,
}

fn tree() -> Tree {
    let t = tk::temp();
    let root = t.path().join("Larp");
    tk::put(&root, r"data\7952987A\saves\0009\slot~a\v15\0", "zero");
    tk::put(&root, r"data\7952987A\saves\0009\slot~a\v15\1", "one");
    tk::put(&root, r"data\7952987A\saves\0009\slot~a\v15\manifest", "manifest");
    tk::mkdir(&root, r"data\7952987A\saves\0009\empty");
    tk::put(&root, r"data\7952987A\settings.ini", "[picture]\r\nresolution = 2560x1440\r\n");
    tk::put(&root, r"bin\larp.exe", "x");
    tk::mkdir(t.path(), "runs");
    let layout = Layout { pinned_root: root.clone(), extra_roots: Vec::new(), main_root: t.path().join("main-install"), play_install: None, runs_dir: t.path().join("runs"), lock_name: format!(r"Local\lbench-saves-unit-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)), game_wait: Duration::from_secs(1) };
    Tree { t, root, layout }
}

impl Tree {
    fn data(&self) -> PathBuf {
        self.root.join(r"data\7952987A")
    }
    /// Everything under `data\7952987A` (names and bytes).
    fn state(&self) -> Vec<(PathBuf, Option<Vec<u8>>, bool)> {
        tk::snapshot(&self.data())
    }
    fn backups(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.t.path().join("runs").join(BACKUP_DIR)).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }
    fn count(&self, prefix: &str) -> usize {
        self.backups().iter().filter(|n| n.starts_with(prefix)).count()
    }
    fn open(&self) -> Session {
        Session::open(check_target(&self.layout, &self.root).unwrap(), &self.layout).unwrap()
    }
    /// What a run does to the saves: change, remove and add files, remove
    /// the empty folder, add a deep folder, change settings.ini.
    fn plant(&self) {
        let sv = self.data().join(r"saves\0009");
        tk::put(&sv, r"slot~a\v15\0", "changed");
        tk::try_delete(&sv.join(r"slot~a\v15\1")).unwrap();
        tk::rmdir(&sv.join("empty"));
        tk::put(&sv, r"slot~a\v16\deep\0", "new autosave");
        tk::put(&self.data(), "settings.ini", "changed settings");
    }
}

#[test]
fn production_for_pins_the_configured_benchmark_copy() {
    let _s = super::shared();
    let tr = tree();
    let cfg = mbench_detect::config::Config { play_install: None, bench_root: tr.root.clone(), runs_root: tr.t.path().join("runs"), presentmon: tr.t.path().join("pm.exe") };
    let l = Layout::production_for(&cfg);
    assert_eq!(l.pinned_root, tr.root);
    assert_eq!(l.runs_dir, tr.t.path().join("runs"));
    assert!(check_target(&l, &tr.root).is_ok(), "the configured benchmark copy is the pinned root");
    let outside = tr.t.path().join("other");
    tk::put(&outside, r"data\7952987A\saves\x", "x");
    tk::put(&outside, r"data\7952987A\settings.ini", "s");
    assert_eq!(check_target(&l, &outside).unwrap_err().code, codes::SAVES_TARGET_REFUSED, "another copy is still refused");
}

#[test]
fn runs_dir_creatable_accepts_a_missing_folder_outside_and_refuses_inside() {
    let _s = super::shared();
    let tr = tree();
    let mut l = tr.layout.clone();
    l.runs_dir = tr.t.path().join("fresh-runs");
    assert!(runs_dir_creatable(&l, &tr.root).is_ok(), "a missing plain runs folder outside is creatable");
    l.runs_dir = tr.root.join("runs-inside");
    assert_eq!(runs_dir_creatable(&l, &tr.root).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    l.runs_dir = l.main_root.join("runs");
    assert_eq!(runs_dir_creatable(&l, &tr.root).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
}

/// S7: a fresh configured copy with no saves/settings and no backup folder is a calm no-op;
/// once a pending snapshot exists the missing-saves target is still refused.
#[test]
fn recover_on_a_fresh_copy_without_saves_is_a_noop() {
    let _s = super::shared();
    let tr = tree();
    let fresh = tr.t.path().join("fresh-copy");
    tk::put(&fresh, r"bin\larp.exe", "x");
    let mut l = tr.layout.clone();
    l.pinned_root = fresh.clone();
    l.runs_dir = tr.t.path().join("fresh-runs");
    tk::put(&l.runs_dir, "placeholder", "x");
    let lines = recover(&l, &fresh).unwrap();
    assert!(lines.iter().any(|x| x.contains("no pending snapshot")), "{lines:?}");
    // First start: kept `restored-*` snapshots of runs on another copy are no
    // leftover; the never-started copy is a calm no-op that says so.
    tk::put(&l.runs_dir, &format!("{BACKUP_DIR}/restored-00000000000000000000000000000001/marker"), "x");
    assert!(!has_pending(&l));
    let lines = recover(&l, &fresh).unwrap();
    assert_eq!(lines, ["saves: nothing to recover; this copy has not been started yet"]);
    tk::put(&l.runs_dir, &format!("{BACKUP_DIR}/pending-00000000000000000000000000000000/marker"), "x");
    assert!(has_pending(&l));
    let e = recover(&l, &fresh).unwrap_err();
    assert_eq!(e.code, codes::COPY_NOT_STARTED, "a real pending snapshot is never skipped");
}

/// First start: the target check for a never-started copy keeps every path
/// check (pinned copy only, never a runner root, main and play install
/// refused), refuses a started copy with FIRST_START_DONE, and a run on a
/// never-started copy gets COPY_NOT_STARTED while a runner root keeps its code.
#[test]
fn first_start_target_checks_and_not_started_codes() {
    let t = tk::temp();
    let root = t.path().join("Bench Copy").join("Larp");
    tk::put(&root, r"bin\larp.exe", "x");
    tk::put(&root, r"data\7952987A\settings.ini", "x");
    tk::mkdir(t.path(), "runs");
    let l = Layout { pinned_root: root.clone(), extra_roots: Vec::new(), main_root: t.path().join("main"), play_install: None, runs_dir: t.path().join("runs"), lock_name: "unused".into(), game_wait: Duration::from_secs(1) };
    assert!(!copy_started(&root));
    check_first_start_target(&l, &root).unwrap();
    let e = check_target(&l, &root).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), (codes::COPY_NOT_STARTED, NOT_STARTED_TEXT));
    // A runner root (VODKA-style) is never started from here and keeps its old code.
    let runner = tk::mkdir(t.path(), "vodka-test");
    let lr = Layout { extra_roots: vec![runner.clone()], ..l.clone() };
    assert_eq!(check_first_start_target(&lr, &runner).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    assert_eq!(check_target(&lr, &runner).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    // Main install and play install.
    let lm = Layout { main_root: t.path().to_path_buf(), ..l.clone() };
    assert_eq!(check_first_start_target(&lm, &root).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    let lp = Layout { play_install: Some(root.clone()), ..l.clone() };
    assert_eq!(check_first_start_target(&lp, &root).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    // Runs folder inside the copy.
    let li = Layout { runs_dir: root.join("runs"), ..l.clone() };
    tk::mkdir(&root, "runs");
    assert_eq!(check_first_start_target(&li, &root).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    // Started: refused as done, and the run target passes.
    tk::mkdir(&root, r"data\7952987A\saves");
    assert!(copy_started(&root));
    assert_eq!(check_first_start_target(&l, &root).unwrap_err().code, codes::FIRST_START_DONE);
    check_target(&l, &root).unwrap();
}

/// g10 leftover: a first start in which the game closed or crashed by itself leaves the "not
/// confirmed" note; while it names the configured copy, a pack run answers COPY_NOT_STARTED
/// (the never-started code) with that reason. A note for another copy, a folder or a removed
/// note does not count; a runner root is never affected.
#[test]
fn unconfirmed_first_start_is_not_a_started_copy_for_a_run() {
    let t = tk::temp();
    let root = t.path().join("Bench Copy").join("Larp");
    tk::put(&root, r"bin\larp.exe", "x");
    tk::put(&root, r"data\7952987A\settings.ini", "x");
    tk::mkdir(&root, r"data\7952987A\saves");
    let runs = tk::mkdir(t.path(), "runs");
    let l = Layout { pinned_root: root.clone(), extra_roots: Vec::new(), main_root: t.path().join("main"), play_install: None, runs_dir: runs.clone(), lock_name: "unused".into(), game_wait: Duration::from_secs(1) };
    assert!(copy_started(&root));
    check_target(&l, &root).unwrap();
    let note = mbench_detect::config::FIRST_START_UNCONFIRMED_NAME;
    tk::put(&runs, note, mbench_detect::config::first_start_note_form(&root));
    let e = check_target(&l, &root).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), (codes::COPY_NOT_STARTED, NOT_CONFIRMED_TEXT));
    assert!(e.detail.contains("not confirmed") && e.detail.contains("closed or crashed by itself"));
    // The verb's own path (first start again) is not refused by the note.
    assert_eq!(check_first_start_target(&l, &root).unwrap_err().code, codes::FIRST_START_DONE, "mode FirstStart unchanged");
    tk::put(&runs, note, r"c:\somewhere\else");
    check_target(&l, &root).unwrap();
    // W1: `recover` answers the note with one plain line (Ok, not COPY_NOT_STARTED), also with
    // kept `restored-*` folders; a real pending snapshot is still never skipped.
    tk::put(&runs, note, mbench_detect::config::first_start_note_form(&root));
    tk::put(&runs, &format!("{BACKUP_DIR}/restored-00000000000000000000000000000001/marker"), "x");
    assert_eq!(recover(&l, &root).unwrap(), vec![crate::saveguard::FIRST_START_AGAIN_NOTE.to_string()]);
    assert!(crate::saveguard::FIRST_START_AGAIN_NOTE.contains("run the first start again") && !crate::saveguard::FIRST_START_AGAIN_NOTE.contains("Recover"));
    tk::put(&runs, &format!("{BACKUP_DIR}/pending-00000000000000000000000000000002/marker"), "x");
    assert!(recover(&l, &root).is_err(), "a pending snapshot is not answered with the note");
    tk::rmfile(&runs.join(note));
    tk::mkdir(&runs, note);
    check_target(&l, &root).unwrap();
}

#[test]
fn snapshot_then_restore_is_byte_for_byte() {
    let _s = super::shared();
    let tr = tree();
    let before = tr.state();
    let mut s = tr.open();
    assert!(s.recovered.is_none());
    let id = s.snapshot().unwrap();
    assert_eq!(tr.backups(), [format!("pending-{id}")]);
    tr.plant();
    assert_ne!(tr.state(), before);
    let r = s.restore().unwrap();
    assert_eq!((r.written_files, r.removed_files, r.removed_dirs, r.made_dirs, r.settings_written), (2, 1, 2, 1, true), "{r:?}");
    assert_eq!(tr.state(), before);
    assert_eq!(tr.backups(), [format!("restored-{id}")]);
    // The kept snapshot holds the pre-run bytes and a path-free manifest.
    let m = std::fs::read_to_string(tr.t.path().join("runs").join(BACKUP_DIR).join(format!("restored-{id}")).join("manifest.json")).unwrap();
    assert!(!m.contains(":\\") && !m.contains("Larp") && m.contains("slot~a/v15/1"), "{m}");
    drop(s);
    assert_eq!(tr.state(), before);
}

/// A panic after the snapshot (unwinding) restores on drop.
#[test]
fn a_panic_after_the_snapshot_restores_on_drop() {
    let _s = super::shared();
    let tr = tree();
    let before = tr.state();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut s = tr.open();
        s.snapshot().unwrap();
        tr.plant();
        panic!("a crash inside the run");
    }));
    assert!(r.is_err());
    assert_eq!(tr.state(), before);
    assert_eq!((tr.count("pending-"), tr.count("restored-")), (0, 1));
}

/// A killed mbench (the session never dropped) leaves `pending-<id>`; the
/// next session restores it before anything else, and `recover` does too.
#[test]
fn a_leftover_is_restored_at_the_next_start_and_by_recover() {
    let _s = super::shared();
    let tr = tree();
    let before = tr.state();
    for via_recover in [false, true] {
        let killed = Layout { lock_name: format!("{}-killed-{via_recover}", tr.layout.lock_name), ..tr.layout.clone() };
        let mut s = Session::open(check_target(&killed, &tr.root).unwrap(), &killed).unwrap();
        s.snapshot().unwrap();
        std::mem::forget(s);
        tr.plant();
        if via_recover {
            let lines = recover(&tr.layout, &tr.root).unwrap();
            assert!(lines[0].contains("restored and verified"), "{lines:?}");
            assert_eq!(recover(&tr.layout, &tr.root).unwrap()[0], "saves: no pending snapshot; nothing to restore");
        } else {
            let s = tr.open();
            assert!(s.recovered.as_ref().is_some_and(|r| r.settings_written));
        }
        assert_eq!(tr.state(), before, "via_recover={via_recover}");
        assert_eq!(tr.count("pending-"), 0);
    }
}

/// SECST-9: a main install, a root holding it, the layout's main and a root that is not
/// pinned are refused by path alone (the main install is never opened). The developer
/// main install (MBENCH_DEV_MAIN_ROOT) is empty in normal builds; the layout's own is
/// checked here.
#[test]
fn main_and_unpinned_targets_are_refused() {
    let tr = tree();
    let main = tr.t.path().join("dev-main");
    let l = Layout { pinned_root: main.clone(), main_root: main.clone(), ..tr.layout.clone() };
    assert_eq!(check_target(&l, &main).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert_eq!(check_target(&l, &main.join("data")).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    let holder = tr.t.path().to_path_buf();
    assert_eq!(check_target(&Layout { pinned_root: holder.clone(), main_root: main.clone(), ..tr.layout.clone() }, &holder).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert_eq!(check_target(&Layout { main_root: tr.root.clone(), ..tr.layout.clone() }, &tr.root).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert_eq!(check_target(&Layout { pinned_root: tr.t.path().join("other"), ..tr.layout.clone() }, &tr.root).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    assert_eq!(check_target(&tr.layout, &tr.root.join(r"data\..")).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    // The runs folder may not be inside the test copy.
    let inside = Layout { runs_dir: tr.root.join("runs"), ..tr.layout.clone() };
    tk::mkdir(&tr.root, "runs");
    assert_eq!(check_target(&inside, &tr.root).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    assert!(check_target(&tr.layout, &tr.root).is_ok());
    assert!(!tr.t.path().join("runs").join(BACKUP_DIR).exists(), "checks write nothing");
}

/// a2: the configured play install is refused as a target, as a runner data root
/// and as the runs folder (component-wise, other drives included).
#[test]
fn play_install_target_and_runs_are_refused() {
    let tr = tree();
    let play = PathBuf::from(r"D:\Games\Larp");
    let l = Layout { play_install: Some(play.clone()), runs_dir: PathBuf::from(r"E:\Runs"), ..tr.layout.clone() };
    for root in [PathBuf::from(r"D:\Games\Larp"), PathBuf::from(r"D:\Games\Larp\data"), PathBuf::from(r"d:/games/larp/Data\7952987A")] {
        assert_eq!(check_target(&l, &root).unwrap_err().code, codes::SAVES_MAIN_REFUSED, "{}", root.display());
    }
    // A root that holds the play install is refused too.
    let holder = Layout { pinned_root: PathBuf::from(r"D:\Games"), extra_roots: vec![PathBuf::from(r"D:\Games")], play_install: Some(play.clone()), runs_dir: PathBuf::from(r"E:\Runs"), ..tr.layout.clone() };
    assert_eq!(check_target(&holder, Path::new(r"D:\Games")).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    // The runs folder may not be inside (or equal to, or above) the play install.
    for runs in [r"D:\Games\Larp\runs", r"D:\Games\Larp", r"D:\Games"] {
        let lr = Layout { play_install: Some(play.clone()), runs_dir: PathBuf::from(runs), ..tr.layout.clone() };
        let e = check_target(&lr, &tr.root).unwrap_err();
        assert_eq!(e.code, codes::SAVES_TARGET_REFUSED, "{runs}");
        assert!(e.detail.contains("game install"), "{runs}: {}", e.detail);
        let e2 = runs_dir_creatable(&lr, &tr.root).unwrap_err();
        assert_eq!(e2.code, codes::SAVES_TARGET_REFUSED, "{runs}");
        assert!(e2.detail.contains("game install"), "{runs}: {}", e2.detail);
    }
    // A sibling folder with a shared prefix is disjoint from the play install and passes the path checks.
    let ok = Layout { play_install: Some(play), runs_dir: PathBuf::from(r"E:\Runs"), ..tr.layout.clone() };
    assert!(runs_dir_creatable(&ok, Path::new(r"D:\Games\Larp-bench")).is_ok());
}

/// S0 "not the dev PC": the pure path checks accept other drives, spaces,
/// non-ASCII, apostrophes and >260-char paths, and still refuse UNC, `\\?\`,
/// main-install and inside-root shapes (no drive or folder is needed).
#[test]
fn pure_path_checks_cover_other_drives_spaces_unicode_apostrophe_unc_device_and_long_paths() {
    let _s = super::shared();
    let layout = |root: &str, runs: &str, main: &str| Layout {
        pinned_root: PathBuf::from(root),
        extra_roots: Vec::new(),
        main_root: PathBuf::from(main),
        play_install: None,
        runs_dir: PathBuf::from(runs),
        lock_name: format!(r"Local\lbench-saves-shape-{}", N.fetch_add(1, Ordering::SeqCst)),
        game_wait: Duration::from_secs(1),
    };
    let long_seg = "a".repeat(300);
    let long_root = format!(r"D:\{long_seg}\Larp Copy");
    let long_runs = format!(r"E:\{long_seg}\runs");
    assert!(long_root.len() > 260 && long_runs.len() > 260);
    let ok = [
        (r"D:\Larp Copy", r"E:\Users\Jos\u{e9}\runs"),
        (r"E:\Users\O'Brien\Larp Copy", r"D:\Runs\O'Brien"),
        (long_root.as_str(), long_runs.as_str()),
    ];
    for (root, runs) in ok {
        let l = layout(root, runs, r"Z:\Main Install");
        assert!(runs_dir_creatable(&l, std::path::Path::new(root)).is_ok(), "runs for {root}");
        // The target passes the pure path checks, then stops at the missing
        // saves folder (no drive D:/E: is created or needed).
        let e = check_target(&l, std::path::Path::new(root)).unwrap_err();
        assert_eq!(e.code, codes::COPY_NOT_STARTED, "{root}: {e:?}");
        assert_eq!(e.detail, NOT_STARTED_TEXT, "{root}: {e:?}");
    }
    let l = layout(r"D:\Larp", r"D:\Larp\runs", r"Z:\Main Install");
    assert_eq!(runs_dir_creatable(&l, std::path::Path::new(r"D:\Larp")).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    let l = layout(r"D:\Larp", r"D:\", r"Z:\Main Install");
    assert_eq!(runs_dir_creatable(&l, std::path::Path::new(r"D:\Larp")).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    for bad_runs in [r"\\server\share\runs", r"\\?\E:\runs", r"relative\runs", r"Z:\Main Install\runs"] {
        let l = layout(r"D:\Larp", bad_runs, r"Z:\Main Install");
        let e = runs_dir_creatable(&l, std::path::Path::new(r"D:\Larp")).unwrap_err();
        assert_eq!(e.code, codes::SAVES_TARGET_REFUSED, "{bad_runs}");
    }
    // Main install (the layout's own and the compiled-in one) is refused by path alone.
    let l = layout(r"Z:\Main Install\Larp", r"E:\Runs", r"Z:\Main Install");
    assert_eq!(check_target(&l, std::path::Path::new(r"Z:\Main Install\Larp")).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert_eq!(check_target(&l, std::path::Path::new(r"Z:\Main Install")).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert_eq!(check_target(&l, std::path::Path::new(r"Z:\")).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    let main_dev = PathBuf::from(r"C:\MedusaBenchTest\Games\main");
    let l = layout(r"D:\Larp", r"E:\Runs", r"C:\MedusaBenchTest\Games\main");
    assert_eq!(check_target(&l, &main_dev).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    let l = layout(r"D:\Larp", &main_dev.join("runs").to_string_lossy(), r"C:\MedusaBenchTest\Games\main");
    assert_eq!(runs_dir_creatable(&l, std::path::Path::new(r"D:\Larp")).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    // UNC, relative and device forms are refused before any canonicalisation:
    // an unnormalisable path counts as main (fail closed); a `\\?\` drive path
    // is not a plain drive path.
    for bad_root in [r"\\server\share\Larp", r"relative\Larp"] {
        let l = layout(bad_root, r"E:\Runs", r"Z:\Main Install");
        assert_eq!(check_target(&l, std::path::Path::new(bad_root)).unwrap_err().code, codes::SAVES_MAIN_REFUSED, "{bad_root}");
    }
    let l = layout(r"\\?\D:\Larp", r"E:\Runs", r"Z:\Main Install");
    assert_eq!(check_target(&l, std::path::Path::new(r"\\?\D:\Larp")).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
}

/// A junction as the saves folder (to another tree) or inside it: refused,
/// nothing written through it.
#[test]
fn junctions_are_refused() {
    let _s = super::shared();
    let tr = tree();
    let other = tk::mkdir(tr.t.path(), "other");
    tk::put(&other, "keep", "keep");
    tk::junction(&tr.data().join(r"saves\0009\link"), &other);
    let mut s = tr.open();
    assert_eq!(s.snapshot().unwrap_err().code, codes::SAVES_REPARSE);
    drop(s);
    assert_eq!(tr.count("pending-"), 0);
    let tr2 = tree();
    let saves = tr2.data().join("saves");
    tk::mv(&saves, &tr2.t.path().join("real-saves"));
    tk::junction(&saves, &tr2.t.path().join("real-saves"));
    assert_eq!(check_target(&tr2.layout, &tr2.root).unwrap_err().code, codes::SAVES_REPARSE);
    assert_eq!(std::fs::read(other.join("keep")).unwrap(), b"keep");
}

/// a6 (S5): a saves path under a cloud-managed (offline) folder still fails
/// closed with the specific cloud-sync code, not the generic link/junction one.
#[test]
fn cloud_sync_saves_paths_are_refused_with_their_own_code() {
    let _s = super::shared();
    let tr = tree();
    if !tk::try_set_offline(&tr.root) {
        eprintln!("skipped cloud-sync saveguard fixture: this OS refused the offline attribute");
        return;
    }
    let e = check_target(&tr.layout, &tr.root).unwrap_err();
    assert_eq!(e.code, codes::SAVES_CLOUD_SYNC);
    assert!(e.detail.contains("cloud-sync"), "{}", e.detail);
    assert_eq!(tr.count("pending-"), 0);
}

/// A snapshot copy that does not verify: nothing is written, the snapshot stays.
#[test]
fn a_corrupt_snapshot_restores_nothing() {
    let _s = super::shared();
    let tr = tree();
    let mut s = tr.open();
    let id = s.snapshot().unwrap();
    std::mem::forget(s);
    tr.plant();
    let planted = tr.state();
    let snap = tr.t.path().join("runs").join(BACKUP_DIR).join(format!("pending-{id}"));
    tk::put(&snap, r"saves\0009\slot~a\v15\0", "tampered");
    let l2 = Layout { lock_name: format!("{}-2", tr.layout.lock_name), ..tr.layout.clone() };
    let e = Session::open(check_target(&l2, &tr.root).unwrap(), &l2).err().unwrap();
    assert_eq!(e.code, codes::SAVES_BACKUP_CORRUPT);
    assert_eq!(tr.state(), planted, "nothing written");
    assert_eq!(tr.count("pending-"), 1);
}

/// A manifest naming a path outside the saves folder is refused.
#[test]
fn a_manifest_escaping_the_saves_folder_is_refused() {
    let _s = super::shared();
    let tr = tree();
    let mut s = tr.open();
    let id = s.snapshot().unwrap();
    std::mem::forget(s);
    let snap = tr.t.path().join("runs").join(BACKUP_DIR).join(format!("pending-{id}"));
    let m = std::fs::read_to_string(snap.join("manifest.json")).unwrap();
    for bad in ["../../../../bin", "0009/../../../bin", "C:", "a\\\\b"] {
        tk::put(&snap, "manifest.json", m.replacen("\"0009\"", &format!("\"{bad}\""), 1));
        let l2 = Layout { lock_name: format!("{}-{}", tr.layout.lock_name, bad.len()), ..tr.layout.clone() };
        let e = Session::open(check_target(&l2, &tr.root).unwrap(), &l2).err().unwrap();
        assert_eq!(e.code, codes::SAVES_BACKUP_CORRUPT, "{bad}");
    }
    assert_eq!(std::fs::read(tr.root.join(r"bin\larp.exe")).unwrap(), b"x");
}

/// Two pending snapshots are refused for a human to look at; a second
/// session (another thread) sees the lock held.
#[test]
fn ambiguous_leftovers_and_a_held_lock_are_refused() {
    let _s = super::shared();
    let tr = tree();
    // Two killed runs: the first one's leftover is moved aside while the
    // second snapshots (else the second would restore it first), then back.
    let bk = tr.t.path().join("runs").join(BACKUP_DIR);
    let mut first = String::new();
    for k in 0..2 {
        let l = Layout { lock_name: format!("{}-k{k}", tr.layout.lock_name), ..tr.layout.clone() };
        let mut s = Session::open(check_target(&l, &tr.root).unwrap(), &l).unwrap();
        let id = s.snapshot().unwrap();
        std::mem::forget(s);
        if k == 0 {
            tk::mv(&bk.join(format!("pending-{id}")), &tr.t.path().join("aside"));
            first = id;
        }
    }
    tk::mv(&tr.t.path().join("aside"), &bk.join(format!("pending-{first}")));
    let e = Session::open(check_target(&tr.layout, &tr.root).unwrap(), &tr.layout).err().unwrap();
    assert_eq!(e.code, codes::SAVES_BACKUP_AMBIGUOUS);
    assert_eq!(tr.count("pending-"), 2);
    let tr = tree();
    let held = tr.open();
    let (l, root) = (tr.layout.clone(), tr.root.clone());
    let other = std::thread::spawn(move || Session::open(check_target(&l, &root).unwrap(), &l).err().map(|e| e.code)).join().unwrap();
    assert_eq!(other, Some(codes::SAVES_BUSY));
    drop(held);
}

/// No test-copy folder: refused before anything is written.
#[test]
fn a_test_copy_without_saves_is_refused() {
    let t = tk::temp();
    let root = t.path().join("Larp");
    tk::put(&root, r"data\7952987A\settings.ini", "x");
    tk::mkdir(t.path(), "runs");
    let l = Layout { pinned_root: root.clone(), extra_roots: Vec::new(), main_root: t.path().join("main"), play_install: None, runs_dir: t.path().join("runs"), lock_name: "unused".into(), game_wait: Duration::from_secs(1) };
    assert_eq!(check_target(&l, &root).unwrap_err().code, codes::COPY_NOT_STARTED);
}

/// G7: another runner copy's save root works as an extra root (snapshot and
/// restore), is refused when not listed, and the main install stays refused
/// even when listed.
#[test]
fn extra_runner_root_is_allowed_only_when_listed_and_never_main() {
    let tr = tree();
    let other = tr.t.path().join("victory");
    tk::put(&other, r"data\7952987A\saves\0001\a", "keep");
    tk::put(&other, r"data\7952987A\settings.ini", "[x]\r\n");
    assert_eq!(check_target(&tr.layout, &other).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    let l = Layout { extra_roots: vec![other.clone()], ..tr.layout.clone() };
    let mut s = Session::open(check_target(&l, &other).unwrap(), &l).unwrap();
    s.snapshot().unwrap();
    tk::put(&other, r"data\7952987A\saves\0001\a", "changed");
    s.restore().unwrap();
    assert_eq!(std::fs::read(other.join(r"data\7952987A\saves\0001\a")).unwrap(), b"keep");
    let main = tr.t.path().join("dev-main");
    let lm = Layout { extra_roots: vec![main.clone()], main_root: main.clone(), ..tr.layout.clone() };
    assert_eq!(check_target(&lm, &main).unwrap_err().code, codes::SAVES_MAIN_REFUSED);
}

fn copy_marker(root: &std::path::Path, id: &str) {
    tk::put(root, mbench_detect::config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{id}","created":1,"files":0}}"#));
}

/// f7: the snapshot manifest records the copy identity; restoring it into a
/// different marked benchmark copy is refused and the pending snapshot stays.
#[test]
fn snapshot_is_bound_to_the_copy_identity() {
    let _s = super::shared();
    let tr = tree();
    let id_a = "a".repeat(32);
    copy_marker(&tr.root, &id_a);
    let killed = Layout { lock_name: format!("{}-killed", tr.layout.lock_name), ..tr.layout.clone() };
    let mut s = Session::open(check_target(&killed, &tr.root).unwrap(), &killed).unwrap();
    let id = s.snapshot().unwrap();
    std::mem::forget(s);
    let snap = tr.t.path().join("runs").join(BACKUP_DIR).join(format!("pending-{id}"));
    let m = std::fs::read_to_string(snap.join("manifest.json")).unwrap();
    assert!(m.contains(&format!("\"copy_id\": \"{id_a}\"")), "{m}");
    assert!(!m.contains(":\\"), "the manifest still names no path: {m}");
    // A second marked benchmark copy B; the layout is repointed to B with the same runs folder.
    let b_root = tr.t.path().join("LarpB");
    tk::put(&b_root, r"data\7952987A\saves\0009\slot~a\v15\0", "B-zero");
    tk::put(&b_root, r"data\7952987A\settings.ini", "[picture]\r\nresolution = 1920x1080\r\n");
    tk::put(&b_root, r"bin\larp.exe", "x");
    copy_marker(&b_root, &"b".repeat(32));
    let lb = Layout { pinned_root: b_root.clone(), lock_name: format!("{}-b", tr.layout.lock_name), ..tr.layout.clone() };
    let b_before = tk::snapshot(&b_root);
    let e = Session::open(check_target(&lb, &b_root).unwrap(), &lb).err().unwrap();
    assert_eq!(e.code, codes::SAVES_TARGET_REFUSED, "{e:?}");
    assert_eq!(tr.count("pending-"), 1, "the pending snapshot stays intact");
    assert_eq!(tk::snapshot(&b_root), b_before, "copy B is untouched");
    // The same snapshot still restores onto copy A.
    let s2 = Session::open(check_target(&tr.layout, &tr.root).unwrap(), &tr.layout).unwrap();
    assert!(s2.recovered.is_some());
    assert_eq!(tr.count("pending-"), 0);
}

/// f7 backward compatibility: an old manifest without `copy_id` refuses an
/// unmarked target and still restores onto a target with mbench's own marker.
#[test]
fn old_manifest_without_copy_id_restores_only_onto_a_marked_copy() {
    let _s = super::shared();
    let tr = tree();
    let before = tr.state();
    let mut s = tr.open();
    let id = s.snapshot().unwrap();
    std::mem::forget(s);
    let snap = tr.t.path().join("runs").join(BACKUP_DIR).join(format!("pending-{id}"));
    let m = std::fs::read_to_string(snap.join("manifest.json")).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&m).unwrap();
    v.as_object_mut().unwrap().remove("copy_id");
    tk::put(&snap, "manifest.json", serde_json::to_string_pretty(&v).unwrap());
    tr.plant();
    let planted = tr.state();
    let l2 = Layout { lock_name: format!("{}-old1", tr.layout.lock_name), ..tr.layout.clone() };
    let e = Session::open(check_target(&l2, &tr.root).unwrap(), &l2).err().unwrap();
    assert_eq!(e.code, codes::SAVES_TARGET_REFUSED, "{e:?}");
    assert_eq!(tr.state(), planted, "nothing written on the unmarked target");
    assert_eq!(tr.count("pending-"), 1);
    copy_marker(&tr.root, &"c".repeat(32));
    let l3 = Layout { lock_name: format!("{}-old2", tr.layout.lock_name), ..tr.layout.clone() };
    let s2 = Session::open(check_target(&l3, &tr.root).unwrap(), &l3).unwrap();
    assert!(s2.recovered.is_some());
    assert_eq!(tr.state(), before);
    assert_eq!((tr.count("pending-"), tr.count("restored-")), (0, 1));
}
