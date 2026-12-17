// SPDX-License-Identifier: GPL-3.0-or-later
//! Save import (`mbench setup import-save`) through the saves guard, on temp
//! trees only (a fake benchmark copy, a fake play install, a "main install"
//! that does not exist). Nothing here reads or writes a real game folder.

use crate::codes;
use crate::saveguard::{check_target, import_saves, in_import_folder, recover_import_with, saves_file_count, ImportChecks, Layout, Session, ASIDE_MARKER, IMPORT_ASIDE_PREFIX, IMPORT_STAGE_PREFIX};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static N: AtomicUsize = AtomicUsize::new(0);

const SV: &str = r"data\7952987A\saves";

struct Fx {
    t: tk::TempDir,
    copy: PathBuf,
    src: PathBuf,
    layout: Layout,
}

/// A started benchmark copy whose saves folder holds only empty folders (as a
/// fresh copy after its first start), and a play install with three save
/// files. `base` is the folder both live under (LarpCity style by default).
fn fx_in(sub: &str, copy_name: &str, src_name: &str) -> Fx {
    let t = tk::temp();
    let base = tk::mkdir(t.path(), sub);
    let copy = base.join(copy_name);
    tk::put(&copy, r"bin\larp.exe", "x");
    tk::put(&copy, "BUILD.txt", "b");
    tk::mkdir(&copy, r"data\7952987A\saves\0009000000000001\00000000-0000-0000-0000-00007952987a");
    tk::put(&copy, r"data\7952987A\settings.ini", "[picture]\r\n");
    let src = base.join(src_name);
    tk::put(&src, r"bin\larp.exe", "x");
    tk::put(&src, "game-dir.txt", "E:\\game");
    tk::put(&src, &format!(r"{SV}\0009\slot~a\v15\0"), "zero bytes");
    tk::put(&src, &format!(r"{SV}\0009\slot~a\v15\1"), "one bytes");
    tk::put(&src, &format!(r"{SV}\0009\slot~a\v15\manifest"), "manifest bytes");
    tk::mkdir(&src, &format!(r"{SV}\0009\empty"));
    tk::put(&src, r"data\7952987A\settings.ini", "[picture]\r\nsource\r\n");
    tk::mkdir(t.path(), "runs");
    let layout = Layout { pinned_root: copy.clone(), extra_roots: Vec::new(), main_root: t.path().join("main-install"), play_install: Some(src.clone()), runs_dir: t.path().join("runs"), lock_name: format!(r"Local\mbench-saveimport-unit-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)), game_wait: Duration::from_secs(1) };
    Fx { t, copy, src, layout }
}

fn fx() -> Fx {
    fx_in(r"Games\LarpCity", "bench-copy", "larp-1.3.1")
}

const NONE: ImportChecks<'static> = ImportChecks { game_running: &|_| false, after_stage: &|| {}, source_held: &|_| {} };

impl Fx {
    fn data(&self) -> PathBuf {
        self.copy.join(r"data\7952987A")
    }
    fn import(&self) -> crate::Res<crate::saveguard::ImportReport> {
        import_saves(&self.layout, &self.copy, &self.src, &NONE)
    }
    fn import_folders(&self) -> Vec<String> {
        std::fs::read_dir(self.data()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("saves.")).collect()
    }
}

/// The copy's saves tree equals the source's, byte for byte.
fn same_tree(a: &Path, b: &Path) -> bool {
    let strip = |root: &Path| tk::snapshot(root).into_iter().map(|(p, d, l)| (p.strip_prefix(root).unwrap().to_path_buf(), d, l)).collect::<Vec<_>>();
    strip(a) == strip(b)
}

/// N6: a folder of the stage swapped for a junction (to a folder outside the
/// copy) after the guard checked the path and before the file is created:
/// the new file's final path is not the one asked for, so it is deleted
/// through its own handle before any byte is written and the import refuses.
/// Nothing is left in the outside folder; the source is untouched.
#[test]
fn n6_a_folder_swapped_for_a_junction_before_a_create_is_refused() {
    let f = fx();
    let outside = tk::mkdir(f.t.path(), "outside");
    let before = tk::snapshot(&f.src);
    let (out2, fired) = (outside.clone(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let fired2 = fired.clone();
    crate::durable::create_seam::set(Some(Box::new(move |p: &Path| {
        if fired2.replace(true) {
            return;
        }
        let dir = p.parent().unwrap().to_path_buf();
        let moved = dir.with_file_name("moved-away");
        tk::mv(&dir, &moved);
        tk::junction(&dir, &out2);
    })));
    let r = f.import();
    crate::durable::create_seam::set(None);
    assert!(fired.get(), "the seam ran");
    assert!(r.is_err(), "the import refused");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing was created outside the copy");
    assert_eq!(saves_file_count(&check_target(&f.layout, &f.copy).unwrap()).unwrap(), 0, "nothing copied");
    assert_eq!(tk::snapshot(&f.src), before);
}

/// A fresh copy (empty saves folder with empty subfolders) takes the save; the
/// source is unchanged; no stage or set-aside folder stays; counts are right.
#[test]
fn imports_into_an_empty_saves_folder_and_leaves_the_source_alone() {
    let f = fx();
    let src_before = tk::snapshot(&f.src);
    let r = f.import().unwrap();
    assert_eq!((r.files, r.dirs, r.bytes, r.leftovers_removed, r.aside_left), (3, 4, 33, 0, false), "{r:?}");
    assert!(same_tree(&f.copy.join(SV), &f.src.join(SV)));
    assert_eq!(tk::snapshot(&f.src), src_before, "the source is only read");
    assert!(f.import_folders().is_empty(), "{:?}", f.import_folders());
    assert_eq!(saves_file_count(&check_target(&f.layout, &f.copy).unwrap()).unwrap(), 3);
    // settings.ini of the copy is not touched.
    assert_eq!(std::fs::read(f.data().join("settings.ini")).unwrap(), b"[picture]\r\n");
}

/// A copy that has no saves folder yet (never started, data folder present) gets one.
#[test]
fn imports_into_a_copy_without_a_saves_folder() {
    let f = fx();
    tk::rmdir(&f.copy.join(r"data\7952987A\saves\0009000000000001\00000000-0000-0000-0000-00007952987a"));
    tk::rmdir(&f.copy.join(r"data\7952987A\saves\0009000000000001"));
    tk::rmdir(&f.copy.join(SV));
    f.import().unwrap();
    assert!(same_tree(&f.copy.join(SV), &f.src.join(SV)));
    // No data folder at all: not started, nothing written.
    let g = fx();
    let before = tk::snapshot(&g.copy);
    for d in [r"data\7952987A\saves\0009000000000001\00000000-0000-0000-0000-00007952987a", r"data\7952987A\saves\0009000000000001", SV] {
        tk::rmdir(&g.copy.join(d));
    }
    tk::rmfile(&g.copy.join(r"data\7952987A\settings.ini"));
    tk::rmdir(&g.copy.join(r"data\7952987A"));
    assert_eq!(g.import().unwrap_err().code, codes::COPY_NOT_STARTED);
    assert!(before.len() > tk::snapshot(&g.copy).len());
    assert!(!g.copy.join("data").join("7952987A").exists());
}

/// "Different PC" paths: spaces, non-ASCII names, another drive-style depth.
#[test]
fn different_pc_paths_work() {
    let f = fx_in(r"Users\Zoë Müller\Mes Jeux\larp amd", "Copie de banc", "Larp (jeu) 1.3");
    f.import().unwrap();
    assert!(same_tree(&f.copy.join(SV), &f.src.join(SV)));
}

/// A link inside the source saves (or the source saves folder itself as a
/// junction) is refused before anything is written.
#[test]
fn a_link_in_the_source_is_refused() {
    let f = fx();
    let other = tk::mkdir(f.t.path(), "elsewhere");
    tk::put(&other, "secret", "not a save");
    tk::junction(&f.src.join(SV).join(r"0009\link"), &other);
    let before = tk::snapshot(&f.copy);
    assert_eq!(f.import().unwrap_err().code, codes::SAVES_REPARSE);
    assert_eq!(tk::snapshot(&f.copy), before);
    let g = fx();
    let real = tk::mkdir(g.t.path(), "real-saves");
    tk::put(&real, "x", "y");
    for d in [r"0009\slot~a\v15\0", r"0009\slot~a\v15\1", r"0009\slot~a\v15\manifest"] {
        tk::rmfile(&g.src.join(SV).join(d));
    }
    for d in [r"0009\slot~a\v15", r"0009\slot~a", r"0009\empty", "0009", ""] {
        tk::rmdir(&g.src.join(SV).join(d));
    }
    tk::junction(&g.src.join(SV), &real);
    assert_eq!(g.import().unwrap_err().code, codes::SAVES_REPARSE);
}

/// The source changes while the stage is written: refused, the stage is
/// removed, the copy is exactly as before.
#[test]
fn a_source_that_changes_mid_copy_is_refused_and_undone() {
    let f = fx();
    let before = tk::snapshot(&f.copy);
    let p = f.src.join(SV).join(r"0009\slot~a\v15\1");
    let change = move || tk::overwrite(&p, "the game saved meanwhile");
    let checks = ImportChecks { game_running: &|_| false, after_stage: &change, source_held: &|_| {} };
    assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap_err().code, codes::IMPORT_SOURCE_CHANGED);
    assert_eq!(tk::snapshot(&f.copy), before);
    // A file added mid-copy is a change too.
    let g = fx();
    let q = g.src.clone();
    let add = move || {
        tk::put(&q, &format!(r"{SV}\0009\new"), "added");
    };
    let checks = ImportChecks { game_running: &|_| false, after_stage: &add, source_held: &|_| {} };
    assert_eq!(import_saves(&g.layout, &g.copy, &g.src, &checks).unwrap_err().code, codes::IMPORT_SOURCE_CHANGED);
    assert!(g.import_folders().is_empty());
}

/// A destination that already holds a save is never overwritten.
#[test]
fn a_destination_with_a_save_is_refused() {
    let f = fx();
    tk::put(&f.copy, &format!(r"{SV}\0009\slot~b\v1\0"), "my copy's own save");
    let before = tk::snapshot(&f.copy);
    let e = f.import().unwrap_err();
    assert_eq!(e.code, codes::IMPORT_TARGET_HAS_SAVE);
    assert_eq!(tk::snapshot(&f.copy), before);
    // A second import after a good one is refused the same way.
    let g = fx();
    g.import().unwrap();
    assert_eq!(g.import().unwrap_err().code, codes::IMPORT_TARGET_HAS_SAVE);
}

/// A game running from the copy or the source: nothing is read or written.
#[test]
fn a_running_game_is_refused() {
    for which in 0..2 {
        let f = fx();
        let before = tk::snapshot(&f.copy);
        let (copy, src) = (f.copy.clone(), f.src.clone());
        let running = move |p: &Path| if which == 0 { p == copy } else { p == src };
        let checks = ImportChecks { game_running: &running, after_stage: &|| {}, source_held: &|_| {} };
        assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap_err().code, codes::SAVES_GAME_RUNNING);
        assert_eq!(tk::snapshot(&f.copy), before);
    }
    // A game that starts during the copy: undone.
    let f = fx();
    let before = tk::snapshot(&f.copy);
    let started = std::sync::atomic::AtomicBool::new(false);
    let running = |_: &Path| started.load(Ordering::SeqCst);
    let start = || started.store(true, Ordering::SeqCst);
    let checks = ImportChecks { game_running: &running, after_stage: &start, source_held: &|_| {} };
    assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap_err().code, codes::SAVES_GAME_RUNNING);
    assert_eq!(tk::snapshot(&f.copy), before);
}

/// The source may not be the copy, inside it or around it; not the main
/// install; it must be a larp install with saves.
#[test]
fn bad_sources_are_refused() {
    let f = fx();
    let before = tk::snapshot(&f.copy);
    let ck = |src: &Path| import_saves(&f.layout, &f.copy, src, &NONE).unwrap_err().code;
    assert_eq!(ck(&f.copy), codes::IMPORT_SOURCE_IS_COPY);
    assert_eq!(ck(&f.copy.join("data")), codes::IMPORT_SOURCE_IS_COPY);
    assert_eq!(ck(f.copy.parent().unwrap()), codes::IMPORT_SOURCE_IS_COPY);
    let main = tk::mkdir(f.t.path(), "main-install");
    tk::put(&main, r"bin\larp.exe", "x");
    tk::put(&main, "BUILD.txt", "b");
    tk::put(&main, &format!(r"{SV}\s"), "real save");
    assert_eq!(ck(&main), codes::IMPORT_SOURCE_INVALID);
    let dev_main = ["C:\\Games\\", "Larp\\", "main"].concat();
    assert_eq!(ck(Path::new(&dev_main)), codes::IMPORT_SOURCE_INVALID);
    let not_pkg = tk::mkdir(f.t.path(), "not-a-package");
    tk::put(&not_pkg, &format!(r"{SV}\s"), "a save");
    assert_eq!(ck(&not_pkg), codes::IMPORT_SOURCE_INVALID);
    // Merge with S-GENERIC: a package whose engine is not bin\larp.exe (a generic or a
    // launcher runtime package, with saves) is never a save source.
    for (name, exe) in [("generic-pkg", r"bin\vespera.exe"), ("launcher-pkg", r"bin\vodka.exe")] {
        let p = tk::mkdir(f.t.path(), name);
        tk::put(&p, exe, "x");
        tk::put(&p, "BUILD.txt", "b");
        tk::put(&p, &format!(r"{SV}\0009\slot~a\v15\0"), "a save");
        assert_eq!(ck(&p), codes::IMPORT_SOURCE_INVALID, "{name}");
    }
    let linked_exe = tk::mkdir(f.t.path(), "larp-exe-is-a-folder");
    tk::mkdir(&linked_exe, r"bin\larp.exe");
    tk::put(&linked_exe, r"bin\vodka.exe", "x");
    tk::put(&linked_exe, "BUILD.txt", "b");
    tk::put(&linked_exe, &format!(r"{SV}\s"), "a save");
    assert_eq!(ck(&linked_exe), codes::IMPORT_SOURCE_INVALID, "bin\\larp.exe must be a plain file");
    assert_eq!(ck(Path::new(r"relative\path")), codes::IMPORT_SOURCE_INVALID);
    let empty = tk::mkdir(f.t.path(), "never-played");
    tk::put(&empty, r"bin\larp.exe", "x");
    tk::put(&empty, "BUILD.txt", "b");
    assert_eq!(ck(&empty), codes::IMPORT_SOURCE_NO_SAVE);
    tk::mkdir(&empty, &format!(r"{SV}\0009\empty"));
    assert_eq!(ck(&empty), codes::IMPORT_SOURCE_NO_SAVE);
    assert_eq!(tk::snapshot(&f.copy), before);
    // A copy that is not the configured one is refused.
    let mut other = f.layout.clone();
    other.pinned_root = f.t.path().join("another-copy");
    assert_eq!(import_saves(&other, &f.copy, &f.src, &NONE).unwrap_err().code, codes::SAVES_TARGET_REFUSED);
}

/// While a run holds the saves lock, or a run's snapshot is pending: refused.
#[test]
fn a_run_in_progress_or_a_pending_snapshot_is_refused() {
    let f = fx();
    let held = crate::spawn::acquire(&f.layout.lock_name).unwrap();
    // The lock is per thread-owner; take it from another thread so this one cannot re-enter.
    let (layout, copy, src) = (f.layout.clone(), f.copy.clone(), f.src.clone());
    let code = std::thread::spawn(move || import_saves(&layout, &copy, &src, &NONE).unwrap_err().code).join().unwrap();
    assert_eq!(code, codes::SAVES_BUSY);
    // F1: a lock that is let go within the bounded wait is no refusal.
    let (layout, copy, src) = (f.layout.clone(), f.copy.clone(), f.src.clone());
    let waiter = std::thread::spawn(move || import_saves(&layout, &copy, &src, &NONE).map(|r| r.files));
    std::thread::sleep(Duration::from_millis(1500));
    drop(held);
    assert_eq!(waiter.join().unwrap().unwrap(), 3, "the import waited for the lock, then copied");
    let f = fx();
    tk::mkdir(&f.layout.runs_dir, r"saves-backup\pending-0123456789abcdef0123456789abcdef");
    assert_eq!(f.import().unwrap_err().code, codes::IMPORT_RUN_LEFTOVER);
}

/// An interrupted import's stage folder is removed (file by file) before the next one.
#[test]
fn an_interrupted_import_is_cleaned_up_first() {
    let f = fx();
    let stage = format!("{IMPORT_STAGE_PREFIX}0123456789abcdef0123456789abcdef");
    tk::put(&f.data(), &format!(r"{stage}\0009\half"), "half written");
    tk::mkdir(&f.data(), &format!("{IMPORT_ASIDE_PREFIX}0123456789abcdef0123456789abcdee"));
    mark_all(&f);
    // Not an import folder: left alone.
    tk::put(&f.data(), r"saves.other\keep", "keep");
    let r = f.import().unwrap();
    assert_eq!(r.leftovers_removed, 2);
    assert_eq!(f.import_folders(), vec!["saves.other".to_string()]);
    assert!(same_tree(&f.copy.join(SV), &f.src.join(SV)));
}

/// The import zone is exactly the named stage / set-aside folders beside the saves folder.
#[test]
fn the_import_zone_is_narrow() {
    let d = Path::new(r"C:\x\Larp\data\7952987A");
    let id = "0123456789abcdef0123456789abcdef";
    assert!(in_import_folder(&d.join(format!("{IMPORT_STAGE_PREFIX}{id}")), d));
    assert!(in_import_folder(&d.join(format!("{IMPORT_ASIDE_PREFIX}{id}")).join("a").join("b"), d));
    assert!(!in_import_folder(d, d));
    assert!(!in_import_folder(&d.join("saves"), d));
    assert!(!in_import_folder(&d.join("settings.ini"), d));
    assert!(!in_import_folder(&d.join(format!("{IMPORT_STAGE_PREFIX}nothex")), d));
    assert!(!in_import_folder(&d.join(format!("{IMPORT_STAGE_PREFIX}{id}x")), d));
    assert!(!in_import_folder(Path::new(&format!(r"C:\x\Larp\data\{IMPORT_STAGE_PREFIX}{id}")), d));
}

/// Item 4: the imported save goes through a run's snapshot and restore byte for byte.
#[test]
fn the_imported_save_is_restored_byte_for_byte_after_a_run() {
    let f = fx();
    f.import().unwrap();
    let saves = f.copy.join(SV);
    let before = tk::snapshot(&saves);
    let mut s = Session::open(check_target(&f.layout, &f.copy).unwrap(), &f.layout).unwrap();
    s.snapshot().unwrap();
    // What a run does: change, add and remove save files.
    tk::overwrite(&saves.join(r"0009\slot~a\v15\0"), "the run saved");
    tk::put(&saves, r"0009\slot~a\v16\0", "a new save slot");
    tk::rmfile(&saves.join(r"0009\slot~a\v15\manifest"));
    s.restore().unwrap();
    drop(s);
    assert_eq!(tk::snapshot(&saves), before);
}

/// F2: a stub "game" (a copy of PING.EXE) under a temp root, started hidden.
fn stub_game(root: &Path, rel: &str) -> std::process::Child {
    let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\PING.EXE");
    tk::put(root, rel, std::fs::read(ping).unwrap());
    let exe = root.join(rel);
    std::process::Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap()
}

#[test]
fn f2_any_process_under_the_source_or_copy_counts_as_a_running_game() {
    let f = fx();
    let other = tk::mkdir(f.t.path(), "elsewhere");
    assert!(!crate::saveguard::game_below(&f.src) && !crate::saveguard::game_below(&f.copy), "nothing runs yet");
    for (root, rel) in [(&f.src, r"bin\vespera.exe"), (&f.copy, "vodka.exe")] {
        let mut c = stub_game(root, rel);
        std::thread::sleep(Duration::from_millis(300));
        let (hit, miss) = (crate::saveguard::game_below(root), crate::saveguard::game_below(&other));
        let _ = c.kill();
        let _ = c.wait();
        assert!(hit, "{rel} under its root counts as a running game");
        assert!(!miss, "an unrelated folder has no game");
    }
    // The import itself refuses with the production check.
    let mut c = stub_game(&f.src, r"bin\vespera.exe");
    std::thread::sleep(Duration::from_millis(300));
    let checks = ImportChecks { game_running: &crate::saveguard::game_below, after_stage: &|| {}, source_held: &|_| {} };
    let code = import_saves(&f.layout, &f.copy, &f.src, &checks).map_err(|e| e.code);
    let _ = c.kill();
    let _ = c.wait();
    assert_eq!(code.unwrap_err(), codes::SAVES_GAME_RUNNING);
    assert_eq!(saves_file_count(&check_target(&f.layout, &f.copy).unwrap()).unwrap(), 0, "nothing copied");
}

/// N2: a process whose image cannot be read is matched by name against every
/// exe in the install from a bounded walk: `x64\deep\random.exe` is listed;
/// an exe behind a junction is not (links are never entered); the walk stops
/// at its depth cap.
#[test]
fn n2_exe_names_come_from_a_bounded_walk_of_the_install() {
    let f = fx();
    tk::put(&f.src, r"x64\deep\random.exe", "x");
    tk::put(&f.src, r"tools\Helper.EXE", "x");
    let outside = tk::mkdir(f.t.path(), "outside");
    tk::put(&outside, "behind-link.exe", "x");
    tk::junction(&f.src.join("linked"), &outside);
    let mut deep = String::new();
    for i in 0..=crate::saveguard::EXE_WALK_DEPTH {
        deep.push_str(&format!(r"d{i}\"));
    }
    tk::put(&f.src, &format!("{deep}too-deep.exe"), "x");
    let (names, capped) = crate::saveguard::exe_names_below(&f.src);
    assert!(capped, "E: a folder below the depth cap was skipped");
    for n in ["larp.exe", "random.exe", "Helper.EXE"] {
        assert!(names.iter().any(|x| x == n), "{n} missing from {names:?}");
    }
    assert!(!names.iter().any(|x| x == "behind-link.exe" || x == "too-deep.exe"), "{names:?}");
}

/// F2: while the import holds a source save open, ANOTHER process can still
/// open it for writing, overwrite it, delete it and rename a new one into place; the old
/// deny-write reader blocks exactly that (negative control).
#[test]
fn f2_another_process_can_write_and_replace_a_source_save_the_import_has_open() {
    let f = fx();
    let save = f.src.join(format!(r"{SV}\0009\slot~a\v15\1"));
    let child = |p: &Path| {
        let script = "$ErrorActionPreference='Stop'; $p=$env:MB_F2_SAVE; $s=[IO.File]::Open($p,'Open','ReadWrite','ReadWrite,Delete'); $s.WriteByte(65); $s.Dispose(); [IO.File]::WriteAllText($p+'.new','new'); [IO.File]::Delete($p); [IO.File]::Move($p+'.new',$p); exit 0";
        std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", script]).env("MB_F2_SAVE", p).output().unwrap().status.success()
    };
    let h = crate::saveguard::open_source(&save).unwrap();
    let ok = child(&save);
    drop(h);
    assert!(ok, "the game could not write or replace its save while the import read it");
    assert_eq!(std::fs::read_to_string(&save).unwrap(), "new");
    let h = mbench_detect::fsread::open_read_deny_write(&save).unwrap();
    let blocked = !child(&save);
    drop(h);
    assert!(blocked, "negative control: the deny-write reader blocks the writer");

    // N1: the import's reader holds an oplock (NTFS temp folder), and a game
    // that saves by renaming a new file over the save (MoveFileEx with
    // REPLACE_EXISTING, from ANOTHER process) while the import holds that
    // save open succeeds within 2 s; the import answers IMPORT_SOURCE_CHANGED
    // and leaves no stage and no file in the copy.
    assert!(crate::saveguard::open_source(&save).unwrap().oplocked(), "the source reader holds a read+handle oplock on NTFS");
    let g = fx();
    let done: std::cell::RefCell<Option<(PathBuf, bool, u64)>> = std::cell::RefCell::new(None);
    let held = |p: &Path| {
        if done.borrow().is_none() {
            let (ok, ms) = replace_by_move_from_another_process(p);
            *done.borrow_mut() = Some((p.to_path_buf(), ok, ms));
        }
    };
    let checks = ImportChecks { game_running: &|_| false, after_stage: &|| {}, source_held: &held };
    let code = import_saves(&g.layout, &g.copy, &g.src, &checks).map_err(|e| e.code);
    let (p, ok, ms) = done.borrow().clone().expect("the copy step held a source save");
    assert!(ok, "the game's rename-over-the-save failed while the import held it");
    assert!(ms < 2000, "the game's rename-over-the-save took {ms} ms");
    eprintln!("N1: the other process's rename-over-the-save took {ms} ms while the import held the save");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "replaced-by-move");
    assert_eq!(code.unwrap_err(), codes::IMPORT_SOURCE_CHANGED);
    assert!(g.import_folders().is_empty(), "no stage left: {:?}", g.import_folders());
    assert_eq!(saves_file_count(&check_target(&g.layout, &g.copy).unwrap()).unwrap(), 0, "nothing copied");
    assert!(g.import().is_ok(), "the import works once the game is done");
    // Negative control: the plain shared reader (no oplock) makes that same rename fail.
    let save2 = g.src.join(format!(r"{SV}\0009\slot~a\v15\0"));
    let h = mbench_detect::fsread::open_read_shared(&save2).unwrap();
    let (ok, _) = replace_by_move_from_another_process(&save2);
    drop(h);
    assert!(!ok, "negative control: a plain shared handle blocks the rename-over");
}

/// N1: another process renames a new file over `p` with MoveFileEx
/// (REPLACE_EXISTING only); gives (success, milliseconds of that one call).
fn replace_by_move_from_another_process(p: &Path) -> (bool, u64) {
    let api = ["Move", "FileExW"].concat();
    let script = format!(
        "$ErrorActionPreference='Stop'; Add-Type -Namespace MbN1 -Name K -MemberDefinition '[DllImport(\"kernel32.dll\", SetLastError=true, CharSet=CharSet.Unicode)] public static extern bool {api}(string a, string b, int f);'; $p=$env:MB_N1_SAVE; [IO.File]::WriteAllText($p+'.n','replaced-by-move'); $sw=[Diagnostics.Stopwatch]::StartNew(); $ok=[MbN1.K]::{api}($p+'.n',$p,1); $sw.Stop(); Write-Output \"$ok $($sw.ElapsedMilliseconds)\"; exit 0"
    );
    let mut c = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).env("MB_N1_SAVE", p).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let t0 = std::time::Instant::now();
    while c.try_wait().unwrap().is_none() {
        if t0.elapsed() > Duration::from_secs(60) {
            let _ = c.kill();
            let _ = c.wait();
            return (false, u64::MAX);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut c.stdout.take().unwrap(), &mut out).unwrap();
    let mut w = out.split_whitespace();
    (w.next() == Some("True"), w.next().and_then(|m| m.parse().ok()).unwrap_or(u64::MAX))
}

/// N1: every entry of the source package (not only the saves) keeps its
/// bytes, creation time, last-write time and attributes through an import.
/// (Last-access time is the OS's to keep and is not compared.)
#[test]
fn n1_the_import_leaves_source_bytes_times_and_attributes_identical() {
    use std::os::windows::fs::MetadataExt;
    let f = fx();
    type Entry = (PathBuf, Option<Vec<u8>>, u64, u64, u32);
    let snap = |root: &Path| -> Vec<Entry> {
        let mut v = Vec::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let m = std::fs::symlink_metadata(e.path()).unwrap();
                let bytes = if m.is_dir() {
                    todo.push(e.path());
                    None
                } else {
                    Some(std::fs::read(e.path()).unwrap())
                };
                v.push((e.path(), bytes, m.creation_time(), m.last_write_time(), m.file_attributes()));
            }
        }
        v.sort();
        v
    };
    let before = snap(&f.src);
    assert_eq!(f.import().unwrap().files, 3);
    assert_eq!(snap(&f.src), before);
}

const ID: &str = "abcdefabcdefabcdefabcdefabcdef01";

/// G: every set-aside folder in the copy's data folder carries this copy's marker.
fn mark_all(f: &Fx) {
    for e in std::fs::read_dir(f.data()).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(IMPORT_ASIDE_PREFIX) && !e.path().join(ASIDE_MARKER).exists() {
            tk::put(&e.path(), ASIDE_MARKER, crate::saveguard::aside_marker_text(&f.copy));
        }
    }
}

/// Every file and folder below `d` with its bytes (folders: none).
fn tree(d: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut v = Vec::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(x) = todo.pop() {
        for e in std::fs::read_dir(&x).unwrap().flatten() {
            let rel = e.path().strip_prefix(d).unwrap().to_string_lossy().into_owned();
            if e.file_type().unwrap().is_dir() {
                v.push((rel, None));
                todo.push(e.path());
            } else {
                v.push((rel, Some(std::fs::read(e.path()).unwrap())));
            }
        }
    }
    v.sort();
    v
}

fn names_in(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("saves")).collect();
    v.sort();
    v
}

/// F3 crash point 1: killed while the stage was being written (saves folder
/// still in place). `recover` lists it in plain words and removes the stage.
#[test]
fn f3_recover_removes_a_partial_stage() {
    let f = fx();
    tk::put(&f.data(), &format!(r"{IMPORT_STAGE_PREFIX}{ID}\0009\half"), "partial");
    assert_eq!(mbench_detect::savepaths::import_leftovers(&f.copy).len(), 1);
    let lines = crate::saveguard::recover(&f.layout, &f.copy).unwrap();
    assert!(lines.iter().any(|l| l.contains("unfinished save import folder was removed")), "{lines:?}");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
    assert!(f.import().is_ok(), "the import works afterwards");
}

/// F3 crash point 2: killed between the two renames (the saves folder is set
/// aside, the stage did not take its name). `recover` puts the saves folder
/// back and removes the stage; status no longer lists a leftover.
#[test]
fn f3_recover_puts_a_set_aside_saves_folder_back() {
    let f = fx();
    let saves = f.copy.join(SV);
    tk::mv(&saves, &f.data().join(format!("{IMPORT_ASIDE_PREFIX}{ID}")));
    mark_all(&f);
    tk::put(&f.data(), &format!(r"{IMPORT_STAGE_PREFIX}{ID}\0009\slot~a\v15\0"), "zero bytes");
    let lines = crate::saveguard::recover(&f.layout, &f.copy).unwrap();
    assert!(lines.iter().any(|l| l.contains("it is back in place")), "{lines:?}");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
    assert!(saves.join(r"0009000000000001\00000000-0000-0000-0000-00007952987a").is_dir(), "the copy's own saves folder is back");
    assert!(mbench_detect::savepaths::import_leftovers(&f.copy).is_empty());
    // The same state is also tidied by the import itself.
    tk::mv(&saves, &f.data().join(format!("{IMPORT_ASIDE_PREFIX}{ID}")));
    mark_all(&f);
    tk::put(&f.data(), &format!(r"{IMPORT_STAGE_PREFIX}{ID}\x"), "partial");
    assert_eq!(f.import().unwrap().files, 3);
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
}

/// F3 crash point 3: killed after the stage took the saves folder's name (the
/// empty set-aside folder is left): removed. A set-aside folder that holds a
/// file is never deleted: N3, when the copy's saves folder holds no file it
/// is put back in place (the empty saves folder it replaces is removed); when
/// the copy has a save of its own both are kept, by recover and by the import.
#[test]
fn f3_recover_removes_an_empty_set_aside_but_never_one_with_files() {
    let f = fx();
    tk::mkdir(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\empty"));
    mark_all(&f);
    let lines = crate::saveguard::recover(&f.layout, &f.copy).unwrap();
    assert!(lines.iter().any(|l| l.contains("empty saves folder") && l.contains("removed")), "{lines:?}");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
    // N3 (case S4): the saves folder holds only empty folders, the set-aside one holds a file.
    tk::put(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\only.sav"), "only copy");
    mark_all(&f);
    let lines = crate::saveguard::recover(&f.layout, &f.copy).unwrap();
    assert!(lines.iter().any(|l| l.contains("is back in place")), "{lines:?}");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()], "the empty saves folder it replaced is removed");
    assert_eq!(std::fs::read_to_string(f.copy.join(format!(r"{SV}\0009\only.sav"))).unwrap(), "only copy");
    // Both hold files: both kept, nothing moved or deleted, by recover and by the import.
    let other = format!(r"{IMPORT_ASIDE_PREFIX}{}\0009\other.sav", "b".repeat(32));
    tk::put(&f.data(), &other, "other copy");
    mark_all(&f);
    let lines = crate::saveguard::recover(&f.layout, &f.copy).unwrap();
    assert!(lines.iter().any(|l| l.contains("kept")), "{lines:?}");
    assert_eq!(f.import().unwrap_err().code, codes::IMPORT_TARGET_HAS_SAVE);
    assert_eq!(std::fs::read_to_string(f.data().join(&other)).unwrap(), "other copy", "the import keeps it too");
    assert_eq!(std::fs::read_to_string(f.copy.join(format!(r"{SV}\0009\only.sav"))).unwrap(), "only copy");
}

/// N3 (case S4) through the import alone: the saves folder is present and
/// holds no file, a set-aside one holds the copy's save. The import puts it
/// back (never overwriting, never deleting a folder with files) and answers
/// done with nothing copied; a missing saves folder works the same.
#[test]
fn n3_the_import_puts_set_aside_saves_back() {
    for missing in [false, true] {
        let f = fx();
        tk::put(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\only.sav"), "only copy");
        mark_all(&f);
        if missing {
            tk::mv(&f.copy.join(SV), &f.t.path().join("saves-moved-out"));
        }
        let r = f.import().unwrap();
        assert!(r.save_back && r.files == 0, "{r:?}");
        assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
        assert_eq!(std::fs::read_to_string(f.copy.join(format!(r"{SV}\0009\only.sav"))).unwrap(), "only copy");
        assert_eq!(f.import().unwrap_err().code, codes::IMPORT_TARGET_HAS_SAVE, "a second import refuses as usual");
    }
    // A game running from the copy: the empty saves folder is not swapped (import refuses first).
    let f = fx();
    tk::put(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\only.sav"), "only copy");
    mark_all(&f);
    let checks = ImportChecks { game_running: &|_| true, after_stage: &|| {}, source_held: &|_| {} };
    assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap_err().code, codes::SAVES_GAME_RUNNING);
    assert_eq!(std::fs::read_to_string(f.data().join(format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\only.sav"))).unwrap(), "only copy");
}

/// N4: a crash after the second rename (the saves folder holds the imported
/// save, the empty set-aside folder is left): the import tidies it and
/// answers done (nothing copied), not IMPORT_TARGET_HAS_SAVE.
#[test]
fn n4_the_import_finishes_a_crash_after_the_second_move() {
    let f = fx();
    assert_eq!(f.import().unwrap().files, 3);
    tk::mkdir(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\empty"));
    mark_all(&f);
    let r = f.import().unwrap();
    assert!(r.save_back && r.files == 0 && r.leftovers_removed == 1, "{r:?}");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
    assert!(same_tree(&f.copy.join(SV), &f.src.join(SV)));
}

/// B: while a game runs from the copy, no branch of the tidy code moves,
/// renames or removes anything (recover, the pack-run and sweep preflights
/// and the import all use it): every branch's starting state is left byte
/// for byte as it was and the answer is SAVES_GAME_RUNNING.
#[test]
fn b_the_tidy_moves_nothing_while_a_game_runs() {
    let aside = |f: &Fx, file: bool| {
        let rel = format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009");
        if file {
            tk::put(&f.data(), &format!(r"{rel}\only.sav"), "only copy");
        } else {
            tk::mkdir(&f.data(), &rel);
        }
        mark_all(f);
    };
    type Setup<'a> = (&'a str, &'a dyn Fn(&Fx));
    let cases: [Setup; 7] = [
        ("saves missing, set-aside with files", &|f| {
            tk::mv(&f.copy.join(SV), &f.t.path().join("moved-out"));
            aside(f, true);
        }),
        ("saves missing, empty set-aside", &|f| {
            tk::mv(&f.copy.join(SV), &f.t.path().join("moved-out"));
            aside(f, false);
        }),
        ("saves empty, set-aside with files (N3)", &|f| aside(f, true)),
        ("a stage folder", &|f| {
            tk::put(&f.data(), &format!(r"{IMPORT_STAGE_PREFIX}{ID}\0009\half"), "partial");
        }),
        ("own save, empty set-aside", &|f| {
            tk::put(&f.copy, &format!(r"{SV}\0009\own.sav"), "own");
            aside(f, false);
        }),
        ("own save, set-aside with files", &|f| {
            tk::put(&f.copy, &format!(r"{SV}\0009\own.sav"), "own");
            aside(f, true);
        }),
        ("a set-aside folder without a marker", &|f| {
            tk::put(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\user.sav"), "user");
        }),
    ];
    for (name, setup) in cases {
        let f = fx();
        setup(&f);
        let before = tree(&f.data());
        let e = recover_import_with(&f.layout, &f.copy, &|_| true).unwrap_err();
        assert_eq!(e.code, codes::SAVES_GAME_RUNNING, "{name}");
        assert_eq!(tree(&f.data()), before, "{name}: nothing moved, renamed or removed");
        let checks = ImportChecks { game_running: &|_| true, after_stage: &|| {}, source_held: &|_| {} };
        assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap_err().code, codes::SAVES_GAME_RUNNING, "{name}");
        assert_eq!(tree(&f.data()), before, "{name}: the import moved nothing either");
        // With no game the same state is tidied (the check is the only thing that held it).
        assert!(recover_import_with(&f.layout, &f.copy, &|_| false).is_ok(), "{name}");
    }
}

/// G: only a set-aside folder that carries this copy's marker is adopted. A
/// look-alike folder without it (or with another copy's id) is left alone,
/// even when the saves folder is missing; a marked one is put back and its
/// marker never lands in the saves folder. The import's own set-aside folder
/// is marked (and then removed).
#[test]
fn g_only_a_marked_set_aside_folder_is_adopted() {
    for marker in [None, Some("another copy")] {
        let f = fx();
        tk::mv(&f.copy.join(SV), &f.t.path().join("moved-out"));
        let dir = f.data().join(format!("{IMPORT_ASIDE_PREFIX}{ID}"));
        tk::put(&dir, "user.sav", "user");
        if let Some(m) = marker {
            tk::put(&dir, ASIDE_MARKER, m);
        }
        let before = tree(&f.data());
        let lines = recover_import_with(&f.layout, &f.copy, &|_| false).unwrap();
        assert!(lines.iter().any(|l| l.contains("carries no mbench note")), "{lines:?}");
        assert_eq!(tree(&f.data()), before, "left alone");
        assert!(!f.copy.join(SV).exists());
    }
    let f = fx();
    tk::mv(&f.copy.join(SV), &f.t.path().join("moved-out"));
    tk::put(&f.data(), &format!(r"{IMPORT_ASIDE_PREFIX}{ID}\0009\only.sav"), "only copy");
    mark_all(&f);
    let lines = recover_import_with(&f.layout, &f.copy, &|_| false).unwrap();
    assert!(lines.iter().any(|l| l.contains("back in place")), "{lines:?}");
    assert_eq!(std::fs::read_to_string(f.copy.join(format!(r"{SV}\0009\only.sav"))).unwrap(), "only copy");
    assert!(!f.copy.join(SV).join(ASIDE_MARKER).exists(), "the marker stays out of the saves folder");
    assert_eq!(names_in(&f.data()), vec!["saves".to_string()]);
}

/// D: a set-aside folder that is a junction is refused with SAVES_REPARSE;
/// nothing is touched (neither the link nor what it points to).
#[test]
fn d_a_set_aside_junction_is_refused_and_untouched() {
    let f = fx();
    tk::mv(&f.copy.join(SV), &f.t.path().join("moved-out"));
    let outside = tk::mkdir(f.t.path(), "elsewhere");
    tk::put(&outside, "theirs.sav", "theirs");
    tk::put(&outside, ASIDE_MARKER, crate::saveguard::aside_marker_text(&f.copy));
    tk::junction(&f.data().join(format!("{IMPORT_ASIDE_PREFIX}{ID}")), &outside);
    let e = recover_import_with(&f.layout, &f.copy, &|_| false).unwrap_err();
    assert_eq!(e.code, codes::SAVES_REPARSE);
    assert!(!f.copy.join(SV).exists());
    assert_eq!(std::fs::read_to_string(outside.join("theirs.sav")).unwrap(), "theirs");
    assert_eq!(f.import().unwrap_err().code, codes::SAVES_REPARSE);
}

/// E (final rule): a folder tree past the deep walk's depth cap.
fn deep_tree(root: &Path) {
    let mut deep = String::new();
    for i in 0..=crate::saveguard::EXE_WALK_DEPTH + 1 {
        deep.push_str(&format!(r"d{i}\"));
    }
    tk::put(root, &format!("{deep}x.txt"), "x");
}

fn proc_entry(name: &str, image: Option<&Path>) -> crate::spawn::ProcEntry {
    crate::spawn::ProcEntry { pid: 4242, name: name.into(), image: image.map(|p| p.to_string_lossy().into_owned()) }
}

/// E (final rule): a copy past the deep walk's cap with no game is not
/// "running" (the PC's own processes whose image cannot be read do not
/// count) and the import is not refused; a readable stub running from its
/// `bin` is found by its path.
#[test]
fn e_a_capped_deep_walk_alone_never_counts_or_refuses() {
    let f = fx();
    deep_tree(&f.copy);
    deep_tree(&f.src);
    assert!(crate::saveguard::exe_names_below(&f.copy).1, "the deep walk is capped");
    assert!(!crate::saveguard::shallow_listing_incomplete(&f.copy), "the shallow listing is complete");
    assert!(!crate::saveguard::game_below(&f.copy) && !crate::saveguard::game_below(&f.src), "no game runs from either tree");
    let checks = ImportChecks { game_running: &crate::saveguard::game_below, after_stage: &|| {}, source_held: &|_| {} };
    assert_eq!(import_saves(&f.layout, &f.copy, &f.src, &checks).unwrap().files, 3, "imported with the production check");
    let g = fx();
    deep_tree(&g.copy);
    let mut c = stub_game(&g.copy, r"bin\larp.exe");
    std::thread::sleep(Duration::from_millis(300));
    let hit = crate::saveguard::game_below(&g.copy);
    let _ = c.kill();
    let _ = c.wait();
    assert!(hit, "a readable stub in the copy's bin is found by its path");
}

/// E (final rule) with an injected snapshot: an unreadable process named
/// like an exe directly in `bin` or in a direct subfolder of `bin` counts; one
/// with an unrelated name (a system service) does not; a readable image
/// counts by its path only (a renamed engine in `bin` is found, the same name
/// elsewhere is not).
#[test]
fn e_unreadable_processes_are_matched_against_the_shallow_listing() {
    let f = fx();
    deep_tree(&f.copy);
    tk::put(&f.copy, r"bin\Renamed-Engine.exe", "x");
    tk::put(&f.copy, r"bin\x64\helper.exe", "x");
    tk::put(&f.copy, r"d0\d1\d2\d3\d4\d5\d6\d7\deep-only.exe", "x");
    let run = |p: crate::spawn::ProcEntry| crate::saveguard::game_running_in(&f.copy, &[proc_entry("svchost.exe", None), p]);
    assert!(run(proc_entry("renamed-engine.EXE", None)), "unreadable, named like an exe in bin");
    assert!(run(proc_entry("HELPER.exe", None)), "unreadable, named like an exe in a direct subfolder of bin");
    assert!(!run(proc_entry("MsMpEng.exe", None)), "unreadable, unrelated name");
    assert!(!run(proc_entry("deep-only.exe", None)), "past the deep cap and outside the shallow listing: the accepted residual");
    assert!(!crate::saveguard::game_running_in(&f.copy, &[proc_entry("svchost.exe", None), proc_entry("lsass.exe", None)]), "system services only");
    assert!(run(proc_entry("Renamed-Engine.exe", Some(&f.copy.join(r"bin\Renamed-Engine.exe")))), "readable path under the copy");
    let elsewhere = tk::put(f.t.path(), r"elsewhere\bin\Renamed-Engine.exe", "x");
    assert!(!run(proc_entry("Renamed-Engine.exe", Some(&elsewhere))), "readable path elsewhere: the name does not matter");
}

/// E (final rule): only the SHALLOW listing over its cap answers "running",
/// and the refusal says the install is too large to check.
#[test]
fn e_a_shallow_listing_over_its_cap_is_the_too_large_refusal() {
    let f = fx();
    for i in 0..=crate::saveguard::SHALLOW_BIN_SUBFOLDERS {
        tk::mkdir(&f.copy, &format!(r"bin\s{i}"));
    }
    assert!(crate::saveguard::shallow_exe_names(&f.copy).is_none());
    assert!(crate::saveguard::game_running_in(&f.copy, &[]), "an incomplete shallow listing counts");
    let e = import_saves(&f.layout, &f.copy, &f.src, &ImportChecks { game_running: &crate::saveguard::game_below, after_stage: &|| {}, source_held: &|_| {} }).unwrap_err();
    assert_eq!(e.code, codes::SAVES_GAME_RUNNING);
    assert!(e.detail.contains("too large to check") && e.detail.contains("close the game first"), "{}", e.detail);
    assert_eq!(saves_file_count(&check_target(&f.layout, &f.copy).unwrap()).unwrap(), 0, "nothing copied");
    // The per-folder cap: one folder of the listing with too many entries.
    let g = fx();
    let x64 = tk::mkdir(&g.src, r"bin\x64");
    for i in 0..=crate::saveguard::SHALLOW_FOLDER_ENTRIES {
        tk::put(&x64, &format!("f{i}"), b"");
    }
    assert!(crate::saveguard::shallow_listing_incomplete(&g.src));
    assert!(!crate::saveguard::shallow_listing_incomplete(&g.copy));
    // Item 4: the reason names the folder kind (same decision as before).
    use crate::saveguard::{running_reason_in, shallow_scan, Incomplete, RunningReason, ShallowFolder};
    assert_eq!(shallow_scan(&f.copy), Err(Incomplete::TooManyBinSubfolders));
    assert_eq!(shallow_scan(&g.src), Err(Incomplete::TooManyEntries(ShallowFolder::BinSub)));
    assert_eq!(running_reason_in(&g.src, &[]), Some(RunningReason::ListingIncomplete(Incomplete::TooManyEntries(ShallowFolder::BinSub))));
    assert_eq!(running_reason_in(&g.copy, &[]), None);
}

/// Item 4: `running_reason_in` says which rule answered "running" (a readable
/// path, a same-named unreadable program with its snapshot name) and agrees
/// with `game_running_in` on every case.
#[test]
fn running_reason_names_the_rule() {
    use crate::saveguard::{game_running_in, running_reason_in, RunningReason};
    let t = tk::temp();
    let root = tk::mkdir(t.path(), "inst");
    tk::put(&root, r"bin\Engine-x64.exe", "x");
    let inside = root.join(r"bin\Engine-x64.exe");
    let elsewhere = t.path().join(r"other\Engine-x64.exe");
    let cases = [
        (vec![proc_entry("svchost.exe", None)], None),
        (vec![proc_entry("whatever.exe", Some(&inside))], Some(RunningReason::Path)),
        (vec![proc_entry("svchost.exe", None), proc_entry("ENGINE-X64.EXE", None)], Some(RunningReason::NameMatch("ENGINE-X64.EXE".into()))),
        (vec![proc_entry("Engine-x64.exe", Some(&elsewhere))], None),
    ];
    for (procs, want) in cases {
        assert_eq!(running_reason_in(&root, &procs), want, "{procs:?}");
        assert_eq!(game_running_in(&root, &procs), want.is_some());
    }
}

/// E (final rule): a junction as `bin`, or under `bin`, is not followed by the
/// shallow listing (nor by the deep walk): an exe behind it is not a name of
/// the install.
#[test]
fn e_the_shallow_listing_does_not_follow_junctions() {
    let t = tk::temp();
    let outside = tk::mkdir(t.path(), "outside");
    tk::put(&outside, "behind.exe", "x");
    tk::put(&outside, r"sub\behind-sub.exe", "x");
    let a = tk::mkdir(t.path(), "a");
    tk::put(&a, "top.exe", "x");
    tk::junction(&a.join("bin"), &outside);
    let b = tk::mkdir(t.path(), "b");
    tk::put(&b, r"bin\engine.exe", "x");
    tk::junction(&b.join(r"bin\linked"), &outside);
    for root in [&a, &b] {
        let names = crate::saveguard::shallow_exe_names(root).expect("complete");
        assert!(!names.iter().any(|n| n.starts_with("behind")), "{names:?}");
        assert!(!crate::saveguard::game_running_in(root, &[proc_entry("behind.exe", None), proc_entry("behind-sub.exe", None)]));
    }
    assert_eq!(crate::saveguard::shallow_exe_names(&a).unwrap(), vec!["top.exe".to_string()]);
    assert_eq!(crate::saveguard::shallow_exe_names(&b).unwrap(), vec!["engine.exe".to_string()]);
    assert!(crate::saveguard::game_running_in(&b, &[proc_entry("ENGINE.exe", None)]));
}
