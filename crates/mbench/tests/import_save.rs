// SPDX-License-Identifier: GPL-3.0-or-later
//! Save import at the CLI boundary: `mbench setup make-copy` copies the play
//! install's save into the new copy (or not, with `--no-save`), `setup status`
//! shows the COPY_NO_SAVE to-do, and `mbench setup import-save` does the
//! import once and then refuses. Every child runs against a `FakeProfile`
//! environment; no game is launched and no real game folder is read.

use mbench_testkit::{self as tk, FakeProfile};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard};

/// F1: every child takes the machine-wide saves lock, so these tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

const SV: &str = r"data\7952987A\saves";

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

/// The GitHub runner runs with an elevated token, and `mbench recover` refuses to run elevated
/// (SWEEP_ELEVATED) by design. Tests whose point is what a recover does skip there; the ones that
/// check other commands keep those checks and expect the SWEEP_ELEVATED refusal from recover.
fn elevated_host() -> bool {
    use mbench_sweep::spawn::{Principal, ProcessToken};
    ProcessToken.elevated() != Some(false)
}

fn run(fake: &FakeProfile, args: &[&str]) -> (Option<i32>, String) {
    let env = fake.host_env();
    let out: Output = Command::new(exe())
        .args(args)
        .env("LOCALAPPDATA", env.local_appdata.expect("local appdata"))
        .env("APPDATA", env.appdata.expect("appdata"))
        .env("USERPROFILE", fake.user_profile())
        .env("TEMP", fake.temp_dir())
        .env("TMP", fake.temp_dir())
        .env("MBENCH_NO_MIGRATE", "1")
        .env_remove("PSModulePath")
        .output()
        .expect("run mbench");
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A LarpCity-style play install (in a folder with a space) with two save files.
fn install(fake: &FakeProfile) -> PathBuf {
    let p = fake.root().join(r"Games\My Larp");
    tk::put(&p, r"bin\larp.exe", b"MZ-larp");
    tk::put(&p, "BUILD.txt", b"b");
    tk::put(&p, r"data\7952987A\settings.ini", b"resolution = default\r\n");
    tk::put(&p, &format!(r"{SV}\0009\slot~a\v1\0"), b"SAVE-ONE");
    tk::put(&p, &format!(r"{SV}\0009\slot~a\v1\manifest"), b"MANIFEST");
    p
}

/// G: the marker mbench writes into a folder it sets aside from the copy `to`.
fn mark(to: &Path, aside: &Path) {
    tk::put(aside, mbench_sweep::saveguard::ASIDE_MARKER, mbench_sweep::saveguard::aside_marker_text(to));
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn make_copy_brings_the_save_and_leaves_the_install_alone() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let before = tk::snapshot(&src);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Copied 2 save files into the benchmark copy. Your own save was not changed."), "{text}");
    assert!(text.lines().last().is_some_and(|l| l.starts_with("OK: ")), "{text}");
    assert_eq!(std::fs::read(to.join(SV).join(r"0009\slot~a\v1\0")).unwrap(), b"SAVE-ONE");
    assert_eq!(tk::snapshot(&src), before, "the install is only read");
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("save: done"), "{st}");
    assert!(text.lines().filter(|l| l.starts_with("OK:") || l.starts_with("Copied")).all(|l| !l.contains(":\\")), "no path in the result lines: {text}");
}

#[test]
fn no_save_then_import_save_once() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(!text.contains("Copied"), "{text}");
    assert!(!to.join(SV).exists());
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("save: to do (COPY_NO_SAVE): This benchmark copy has no save yet. Copy your save into it from here. Action: mbench setup import-save"), "{st}");
    // The copy itself is not a source.
    let (code, text) = run(&fake, &["setup", "import-save", "--from", s(&to)]);
    assert_eq!(code, Some(3), "{text}");
    assert!(text.contains("REFUSED IMPORT_SOURCE_IS_COPY: "), "{text}");
    // The same copy named through its 8.3 short path is the copy too (final-path check; the
    // GitHub runner's temp folder is a short path, so the string comparison alone can miss it).
    if let Some(short) = tk::short_path(&to) {
        let (code, text) = run(&fake, &["setup", "import-save", "--from", s(&short)]);
        assert_eq!(code, Some(3), "{text}");
        assert!(text.contains("REFUSED IMPORT_SOURCE_IS_COPY: "), "{text}");
    }
    // Default source: the recorded play install.
    let (code, text) = run(&fake, &["setup", "import-save"]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.trim(), "OK: Copied 2 save files into the benchmark copy. Your own save was not changed.");
    let (code, text) = run(&fake, &["setup", "import-save"]);
    assert_eq!(code, Some(3), "{text}");
    assert!(text.contains("REFUSED IMPORT_TARGET_HAS_SAVE: "), "{text}");
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("save: done"), "{st}");
}

#[test]
fn an_install_without_a_save_is_a_plain_note() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    tk::rmfile(&src.join(SV).join(r"0009\slot~a\v1\0"));
    tk::rmfile(&src.join(SV).join(r"0009\slot~a\v1\manifest"));
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("note: your game install has no save yet, so none was copied"), "{text}");
}

/// F1: make-copy waits a few seconds for the saves lock; a lock let go in
/// time is no miss. A lock held past the wait leaves a plain note and
/// `setup status` then shows the COPY_NO_SAVE to-do (never a silent miss).
#[test]
fn make_copy_waits_for_the_saves_lock_and_a_lost_race_shows_the_to_do() {
    let _s = serial();
    let hold = |ms: u64| {
        let (tx, rx) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            let lock = mbench_sweep::spawn::acquire(mbench_sweep::saveguard::LOCK_NAME).expect("saves lock free");
            tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(ms));
            drop(lock);
        });
        rx.recv().unwrap();
        h
    };
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let h = hold(2000);
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to)]);
    h.join().unwrap();
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("Copied 2 save files into the benchmark copy."), "the import waited for the lock: {text}");
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let h = hold(10_000);
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to)]);
    let (_, st) = run(&fake, &["setup", "status"]);
    h.join().unwrap();
    assert_eq!(code, Some(0), "the copy itself is made: {text}");
    assert!(text.contains("SAVES_BUSY"), "{text}");
    assert!(!text.contains("Copied 2"), "{text}");
    assert!(st.contains("save: to do (COPY_NO_SAVE)"), "{st}");
}

/// F3: after a crash between the two renames (the copy's saves folder set
/// aside, a stage left), `setup status` lists the leftover in plain words and
/// the to-do is the import (not the first start); `mbench recover` puts the
/// saves folder back and removes the stage; then the import works.
#[test]
fn an_interrupted_import_is_listed_and_recovered() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let data = to.join(r"data\7952987A");
    tk::mkdir(&to, &format!(r"{SV}\0009"));
    tk::put(&to, r"data\7952987A\settings.ini", b"[picture]\r\n");
    let id = "0123456789abcdef0123456789abcdef";
    tk::mv(&to.join(SV), &data.join(format!("saves.mbench-empty-{id}")));
    mark(&to, &data.join(format!("saves.mbench-empty-{id}")));
    tk::put(&data, &format!(r"saves.mbench-import-{id}\0009\slot~a\v1\0"), b"SAVE-ONE");
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("first start: done"), "{st}");
    assert!(st.contains("save import: an earlier save import was interrupted (2 unfinished folders"), "{st}");
    assert!(st.contains("save: to do (COPY_NO_SAVE)"), "{st}");
    let (code, text) = run(&fake, &["recover"]);
    assert!(text.contains("it is back in place") && text.contains("unfinished save import folder was removed"), "{code:?} {text}");
    assert!(to.join(SV).join("0009").is_dir());
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(!st.contains("save import:"), "{st}");
    let (code, text) = run(&fake, &["setup", "import-save"]);
    assert_eq!(code, Some(0), "{text}");
}

/// F6: the import streams (bounded memory). A 240 MiB save tree is copied by
/// a child whose peak private memory stays far below the tree's size (the old
/// fingerprint kept every byte, twice).
#[test]
fn a_large_save_is_copied_with_bounded_memory() {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    for n in 0..4 {
        tk::sparse(&src.join(SV), &format!(r"0009\big{n}.sav"), 60 << 20);
    }
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let env = fake.host_env();
    let mut child = Command::new(exe())
        .args(["setup", "import-save"])
        .env("LOCALAPPDATA", env.local_appdata.expect("local appdata"))
        .env("APPDATA", env.appdata.expect("appdata"))
        .env("USERPROFILE", fake.user_profile())
        .env("TEMP", fake.temp_dir())
        .env("TMP", fake.temp_dir())
        .env("MBENCH_NO_MIGRATE", "1")
        .env_remove("PSModulePath")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let status = child.wait().unwrap();
    let mut pmc = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: the child's process handle stays valid until `child` is dropped; sized struct.
    unsafe { GetProcessMemoryInfo(windows::Win32::Foundation::HANDLE(child.as_raw_handle()), &mut pmc, pmc.cb) }.unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut().unwrap(), &mut out).unwrap();
    assert!(status.success(), "{out}");
    assert!(out.contains("Copied 6 save files"), "{out}");
    assert_eq!(std::fs::metadata(to.join(SV).join(r"0009\big3.sav")).unwrap().len(), 60 << 20);
    assert!(pmc.PeakPagefileUsage < 64 << 20, "peak private memory {} MiB", pmc.PeakPagefileUsage >> 20);
}

/// N3 (case S4) end to end: the copy's saves folder is present but holds no
/// file, and a folder an interrupted import set aside holds the save. Status
/// gives a true line naming the folder (placeholder path) and the action;
/// `import-save` puts the set-aside save back (exit 0, plain line, nothing
/// deleted or overwritten); status is then done. N4: a crash after the second
/// rename (save in place, empty set-aside folder left) is not "no save" in
/// status, and `import-save` tidies it with exit 0.
#[test]
fn n3_n4_set_aside_saves_are_put_back_by_import_save() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let data = to.join(r"data\7952987A");
    tk::put(&to, r"data\7952987A\settings.ini", b"[picture]\r\n");
    tk::mkdir(&to, &format!(r"{SV}\0009"));
    let aside = format!("saves.mbench-empty-{}", "a".repeat(32));
    tk::put(&data, &format!(r"{aside}\0009\only.sav"), b"only copy");
    mark(&to, &data.join(&aside));
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains(&format!(r"save import: an interrupted save import set the copy's own saves folder aside, and it holds files. Copying the save (mbench setup import-save) puts it back in place; nothing is deleted. The folder is <benchmark copy>\data\7952987A\{aside}.")), "{st}");
    assert!(st.contains("save: to do (COPY_NO_SAVE)"), "{st}");
    let (code, text) = run(&fake, &["setup", "import-save"]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.trim(), "OK: The benchmark copy has its save: an interrupted save import was tidied up, so nothing was copied. Your own save was not changed.");
    assert_eq!(std::fs::read(to.join(format!(r"{SV}\0009\only.sav"))).unwrap(), b"only copy");
    assert!(!data.join(&aside).exists());
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("save: done") && !st.contains("save import:"), "{st}");
    // N4: a crash after the second rename.
    tk::mkdir(&data, &format!(r"saves.mbench-empty-{}\0009", "b".repeat(32)));
    mark(&to, &data.join(format!("saves.mbench-empty-{}", "b".repeat(32))));
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("save: done") && st.contains("save import: an earlier save import was interrupted"), "{st}");
    let (code, text) = run(&fake, &["setup", "import-save"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.trim().starts_with("OK: The benchmark copy has its save"), "{text}");
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(!st.contains("save import:"), "{st}");
    assert_eq!(std::fs::read(src.join(format!(r"{SV}\0009\slot~a\v1\0"))).unwrap(), b"SAVE-ONE", "the install is untouched");
}

/// B (round 4, the checker's case S8-missing): the copy's saves folder is
/// missing, its own saves folder set aside (marked, holding files), and a game
/// runs from the copy. `recover` and the import move nothing and answer
/// SAVES_GAME_RUNNING; once the game is gone `recover` puts the folder back.
#[test]
fn b_s8_missing_nothing_moves_while_a_game_runs_from_the_copy() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let data = to.join(r"data\7952987A");
    tk::put(&to, r"data\7952987A\settings.ini", b"[picture]\r\n");
    if to.join(SV).exists() {
        tk::mv(&to.join(SV), &fake.root().join("saves-moved-out"));
    }
    let aside = data.join(format!("saves.mbench-empty-{}", "c".repeat(32)));
    tk::put(&aside, r"0009\mark-aside.txt", b"aside");
    mark(&to, &aside);
    {
        let _game = tk::StubGame::start(&to.join(r"bin\larp.exe"));
        for args in [&["recover"][..], &["setup", "import-save"][..]] {
            let (_, text) = run(&fake, args);
            if elevated_host() && args[0] == "recover" {
                assert!(text.contains("SWEEP_ELEVATED"), "{args:?}: {text}");
            } else {
                assert!(text.contains("SAVES_GAME_RUNNING"), "{args:?}: {text}");
            }
            assert!(!to.join(SV).exists(), "{args:?}: nothing put back while the game runs: {text}");
            assert_eq!(std::fs::read(aside.join(r"0009\mark-aside.txt")).unwrap(), b"aside");
            assert!(aside.join(mbench_sweep::saveguard::ASIDE_MARKER).is_file());
        }
    }
    if elevated_host() {
        eprintln!("skipped the recover part: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let (_, text) = run(&fake, &["recover"]);
    assert!(text.contains("it is back in place"), "{text}");
    assert_eq!(std::fs::read(to.join(format!(r"{SV}\0009\mark-aside.txt"))).unwrap(), b"aside");
    assert!(!to.join(SV).join(mbench_sweep::saveguard::ASIDE_MARKER).exists());
}

/// D / G (round 4): a set-aside folder that is a junction is never offered
/// the import: `setup status` names the manual step. A look-alike folder
/// without mbench's marker is left alone by `recover` and named in status.
#[test]
fn d_g_status_names_the_manual_step() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let data = to.join(r"data\7952987A");
    tk::put(&to, r"data\7952987A\settings.ini", b"[picture]\r\n");
    if to.join(SV).exists() {
        tk::mv(&to.join(SV), &fake.root().join("saves-moved-out"));
    }
    let outside = tk::mkdir(fake.root(), "elsewhere");
    tk::put(&outside, "theirs.sav", b"theirs");
    let aside = data.join(format!("saves.mbench-empty-{}", "d".repeat(32)));
    tk::junction(&aside, &outside);
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("is a link or junction") && st.contains("remove that link by hand"), "{st}");
    assert!(st.contains("save: to do (SAVES_REPARSE)") && !st.contains("Action: mbench setup import-save"), "{st}");
    let (_, text) = run(&fake, &["recover"]);
    if elevated_host() {
        assert!(text.contains("SWEEP_ELEVATED"), "{text}");
    } else {
        assert!(text.contains("SAVES_REPARSE"), "{text}");
    }
    assert_eq!(std::fs::read(outside.join("theirs.sav")).unwrap(), b"theirs");
    tk::rmdir(&aside);
    // G: a look-alike folder the user made (no marker) next to a copy with its save.
    tk::put(&to, &format!(r"{SV}\0009\own.sav"), b"own");
    let fake_aside = data.join(format!("saves.mbench-empty-{}", "e".repeat(32)));
    tk::put(&fake_aside, "user.sav", b"user");
    let (_, st) = run(&fake, &["setup", "status"]);
    assert!(st.contains("carries no mbench note") && st.contains("save: done"), "{st}");
    let (_, text) = run(&fake, &["recover"]);
    if elevated_host() {
        assert!(text.contains("SWEEP_ELEVATED"), "{text}");
    } else {
        assert!(text.contains("carries no mbench note"), "{text}");
    }
    assert_eq!(std::fs::read(fake_aside.join("user.sav")).unwrap(), b"user");
    assert_eq!(std::fs::read(to.join(format!(r"{SV}\0009\own.sav"))).unwrap(), b"own");
}

/// E (final rule): `count` plain entries under `root\content` (folders of
/// 1,000 empty files) plus a folder chain 8 deep: past the deep exe walk's
/// entry and depth caps, as a real played install is.
fn big_tree(root: &Path, count: usize) {
    for c in 0..count.div_ceil(1000) {
        let d = tk::mkdir(root, &format!(r"content\c{c}"));
        for i in 0..1000 {
            tk::put(&d, &format!("f{i}.dat"), b"");
        }
    }
    tk::put(root, r"deep\a1\a2\a3\a4\a5\a6\a7\a8\x.dat", b"x");
}

/// E (final rule, found live): a real install has far more entries than the
/// deep exe walk reads, and every PC runs processes whose image a normal user
/// cannot read. Neither makes `import-save` answer SAVES_GAME_RUNNING; a stub
/// game running from the install's `bin` still does, and nothing is copied.
#[test]
fn e_a_large_install_is_imported_and_a_game_in_its_bin_is_still_found() {
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    let big = fake.root().join(r"Games\Big Larp");
    tk::put(&big, r"bin\larp.exe", b"MZ-larp");
    tk::put(&big, "BUILD.txt", b"b");
    tk::put(&big, r"data\7952987A\settings.ini", b"resolution = default\r\n");
    tk::put(&big, &format!(r"{SV}\0009\slot~a\v1\0"), b"BIG-ONE");
    tk::put(&big, &format!(r"{SV}\0009\slot~a\v1\manifest"), b"BIG-MANIFEST");
    big_tree(&big, 60_000);
    let saves_before = tk::snapshot(&big.join(SV));
    {
        let _game = tk::StubGame::start(&big.join(r"bin\larp.exe"));
        let (code, text) = run(&fake, &["setup", "import-save", "--from", s(&big)]);
        assert_eq!(code, Some(3), "{text}");
        assert!(text.contains("REFUSED SAVES_GAME_RUNNING: "), "{text}");
        assert!(!to.join(SV).exists() || tk::snapshot(&to.join(SV)).iter().all(|(_, d, _)| d.is_none()), "nothing copied");
    }
    let t0 = std::time::Instant::now();
    let (code, text) = run(&fake, &["setup", "import-save", "--from", s(&big)]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.trim(), "OK: Copied 2 save files into the benchmark copy. Your own save was not changed.");
    assert!(t0.elapsed() < std::time::Duration::from_secs(30), "{:?}", t0.elapsed());
    assert_eq!(std::fs::read(to.join(SV).join(r"0009\slot~a\v1\0")).unwrap(), b"BIG-ONE");
    assert_eq!(tk::snapshot(&big.join(SV)), saves_before, "the source saves are only read");
}

/// E (final rule): `mbench recover` tidies a marked set-aside folder next to a
/// copy of more than 50,000 entries (exit 0); the capped deep walk no longer
/// makes it answer SAVES_GAME_RUNNING.
#[test]
fn e_recover_tidies_beside_a_large_copy() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _s = serial();
    let fake = FakeProfile::new();
    let src = install(&fake);
    let to = fake.root().join(r"Bench\copy");
    let (code, text) = run(&fake, &["setup", "make-copy", "--from", s(&src), "--to", s(&to), "--no-save"]);
    assert_eq!(code, Some(0), "{text}");
    big_tree(&to, 51_000);
    let data = to.join(r"data\7952987A");
    tk::put(&to, r"data\7952987A\settings.ini", b"[picture]\r\n");
    // run-test.ps1 -RecoverOnly reads game-dir.txt and checks the title exe exists.
    tk::put(&data, "game_scarlett_master.exe", b"MZ");
    tk::put(&to, "game-dir.txt", format!("{}\r\n", data.display()));
    if to.join(SV).exists() {
        tk::mv(&to.join(SV), &fake.root().join("saves-moved-out"));
    }
    let aside = data.join(format!("saves.mbench-empty-{}", "f".repeat(32)));
    tk::put(&aside, r"0009\only.sav", b"only copy");
    mark(&to, &aside);
    let (code, text) = run(&fake, &["recover"]);
    let tool_err = std::fs::read_to_string(fake.host_env().local_appdata.unwrap().join(r"mbench\last-tool-error.txt")).unwrap_or_default();
    assert_eq!(code, Some(0), "{text}\n{tool_err}");
    assert!(text.contains("it is back in place") && !text.contains("SAVES_GAME_RUNNING"), "{text}");
    assert_eq!(std::fs::read(to.join(format!(r"{SV}\0009\only.sav"))).unwrap(), b"only copy");
    assert!(!aside.exists());
}
