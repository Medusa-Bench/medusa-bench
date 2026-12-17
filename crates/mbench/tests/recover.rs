// SPDX-License-Identifier: GPL-3.0-or-later
//! S1 clean-profile checks at the CLI boundary: `mbench recover` on a clean
//! profile and on a marked copy with no runs folder yet, a damaged setup file
//! keeping its CONFIG_* code, and `mbench runtimes` listing the default
//! benchmark copy under the per-user store. Every child runs against a
//! `FakeProfile` environment; no game is launched.

use mbench_detect::config::{self, Config};
use mbench_testkit::{self as tk, FakeProfile};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// N1: every test that spawns `mbench recover` takes this first. Recover holds
/// the machine-wide run locks while it works, so two of these tests running at
/// once would make each other wait (or refuse).
static RECOVER_SERIAL: Mutex<()> = Mutex::new(());

fn recover_serial() -> MutexGuard<'static, ()> {
    RECOVER_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn elevated_host() -> bool {
    use mbench_sweep::spawn::{Principal, ProcessToken};
    ProcessToken.elevated() != Some(false)
}

fn command_with_profile(fake: &FakeProfile, args: &[&str]) -> Command {
    let env = fake.host_env();
    let mut c = Command::new(exe());
    c.args(args)
        .env("LOCALAPPDATA", env.local_appdata.expect("local appdata"))
        .env("APPDATA", env.appdata.expect("appdata"))
        .env("USERPROFILE", fake.user_profile())
        .env("TEMP", fake.temp_dir())
        .env("TMP", fake.temp_dir())
        .env("MBENCH_NO_MIGRATE", "1")
        .env_remove("PSModulePath");
    c
}

fn run_with_profile(fake: &FakeProfile, args: &[&str]) -> Output {
    command_with_profile(fake, args).output().expect("run mbench")
}

/// An adopted marked copy with saves/settings and no runs folder yet.
fn marked_copy_profile() -> FakeProfile {
    let fake = FakeProfile::new();
    let copy = fake.make_bench_copy();
    let data = copy.join(r"data\7952987A");
    tk::put(&copy, r"data\7952987A\saves\0009\slot", b"save");
    tk::put(&copy, r"data\7952987A\settings.ini", "[Graphics]\r\n");
    // run-test.ps1 -RecoverOnly reads game-dir.txt and checks the title exe exists.
    tk::put(&data, "game_scarlett_master.exe", b"MZ");
    tk::put(&copy, "game-dir.txt", format!("{}\r\n", data.display()));
    let cfg = Config { play_install: None, bench_root: copy.clone(), runs_root: fake.runs_root(), presentmon: fake.store_dir().join("PresentMon-2.6.1-x64.exe") };
    fake.write_config(&cfg);
    fake
}

/// P1-1: no setup file and no marked copy: `mbench recover` exits 0 with a
/// calm "nothing to recover" line and writes nothing.
#[test]
fn recover_on_a_clean_profile_is_a_calm_noop() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _serial = recover_serial();
    let fake = FakeProfile::new();
    let out = run_with_profile(&fake, &["recover"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stdout: {text}\nstderr: {err}");
    assert!(text.contains("nothing to recover"), "{text}");
    assert!(err.trim().is_empty(), "{err}");
    assert!(!fake.runs_root().exists(), "no runs folder is created without a copy");
    assert!(!fake.store_dir().join("recover").exists(), "no recover folder is created");
}

/// P1-1: an adopted marked copy with saves/settings and no runs folder yet:
/// recover creates the runs folder after the guard checks and exits 0.
#[test]
fn recover_creates_the_missing_runs_folder_on_a_marked_copy() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _serial = recover_serial();
    let fake = marked_copy_profile();
    assert!(!fake.runs_root().exists(), "the runs folder starts missing");
    let out = run_with_profile(&fake, &["recover"]);
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("no pending snapshot"), "{text}");
    assert!(fake.runs_root().is_dir(), "the runs folder was created");
}

/// f5 / g4: a damaged setup file is refused with its CONFIG_* code for recover
/// and pack run, never SWEEP_PATH_REFUSED or PACK_RUN_ARGS.
#[test]
fn damaged_config_keeps_its_config_code_for_recover_and_pack_run() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _serial = recover_serial();
    let fake = FakeProfile::new();
    tk::put(&fake.local_appdata(), r"mbench\config.toml", "bench_root = 'D:\\Bench'\nmystery = 'x'\n");
    let out = run_with_profile(&fake, &["recover"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("CONFIG_UNKNOWN_KEY"), "{err}");
    assert!(!err.contains("SWEEP_PATH_REFUSED") && !err.contains("PACK_RUN_ARGS"), "{err}");
    let root = fake.root().to_string_lossy().into_owned();
    let out = run_with_profile(&fake, &["pack", "run", "--pack", &root, "--probe", "vs-drive", "--max-launches", "1", "--max-wall-minutes", "30"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("CONFIG_UNKNOWN_KEY"), "{err}");
    assert!(!err.contains("PACK_RUN_ARGS"), "{err}");
}

/// N1: two `mbench recover` started 150 ms apart (a double click, or a recover
/// right after first start's clean-up): the second waits for the first's run
/// locks instead of refusing with RECOVER_RUN_ACTIVE; both exit 0.
#[test]
fn two_recovers_started_together_both_finish() {
    if elevated_host() {
        eprintln!("skipped: the host token is elevated; mbench recover refuses to run elevated");
        return;
    }
    let _serial = recover_serial();
    let (a, b) = (marked_copy_profile(), marked_copy_profile());
    let start = |f: &FakeProfile| -> Child { command_with_profile(f, &["recover"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("start mbench recover") };
    let first = start(&a);
    std::thread::sleep(Duration::from_millis(150));
    let second = start(&b);
    for (n, c) in [("first", first), ("second", second)] {
        let out = c.wait_with_output().expect("wait for mbench recover");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{n}: {text}");
        assert!(!text.contains("RECOVER_RUN_ACTIVE"), "{n}: {text}");
    }
}

/// P1-10: `mbench runtimes --json` lists the default benchmark copy under the
/// per-user store (never reached by the usual scan roots).
#[test]
fn runtimes_cli_lists_the_default_store_bench_copy() {
    let fake = FakeProfile::new();
    let copy = fake.make_bench_copy();
    let empty = tk::mkdir(fake.root(), "empty-scan");
    let empty_s = empty.to_string_lossy().into_owned();
    let out = run_with_profile(&fake, &["runtimes", "--json", "--scan-root", &empty_s]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("runtimes json");
    let exes: Vec<String> = v["runtimes"].as_array().into_iter().flatten().filter_map(|r| r["exe"].as_str().map(str::to_string)).collect();
    let want = copy.join(r"bin").join(mbench_runtime::pins::larp_exe_folded());
    assert!(exes.iter().any(|e| e.eq_ignore_ascii_case(&want.to_string_lossy())), "missing {} in {exes:?}", want.display());
    // Source classification (runtime_pick) also treats it as a benchmark copy.
    let cfg = config::defaults_for(&fake.local_appdata());
    assert_eq!(cfg.bench_root, copy);
}
