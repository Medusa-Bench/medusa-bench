// SPDX-License-Identifier: GPL-3.0-or-later
//! Binary tests for `mbench pm capture` (S5b refusals, S5c ingest wiring):
//! refusals before anything starts, S5-13b against the testkit sleeping
//! helper, and R5-3 against `present-probe`, a frame source the test starts
//! itself, with the real pinned exe (skipped when `MBENCH_PRESENTMON` is
//! unset). The child's `%LOCALAPPDATA%` is a protected stand-in; the only
//! attach targets are the sleeping helper (no window, no frames) and
//! `present-probe` (never the game, never a user app).

use mbench_core::pm::{PmProvenance, PmSummary, PmValidity};
use mbench_presentmon::cmd::PM261_HEADER_MBENCH;
use mbench_presentmon::etw;
use mbench_presentmon::pin::{hex, PM_SHA256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn capture(args: &[&str], local: &Path) -> Command {
    let mut c = Command::new(exe());
    c.args(["pm", "capture"]).args(args).env("LOCALAPPDATA", local).stdin(Stdio::null());
    c
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&o.stdout)))
}

fn entries(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// S5c: `--keep-csv` is no longer required. Without it, and with an exe
/// that does not exist, the capture is refused by the verification (exit 2
/// or 3) before anything is created or started.
#[test]
fn without_keep_csv_runs_to_verification() {
    let t = mbench_testkit::protected_local_temp();
    let s = mbench_testkit::Sleeper::start(60);
    let pid = s.pid().to_string();
    let o = capture(&["--pid", &pid, "--seconds", "3", "--json"], t.path()).env("MBENCH_PRESENTMON", t.path().join("absent.exe")).output().unwrap();
    let j = json(&o);
    assert!(matches!(o.status.code(), Some(2 | 3)), "{j}");
    assert_ne!(j["state"], "PM_INGEST_UNAVAILABLE");
    assert!(j["version"].is_null(), "the exe was not verified");
    assert_eq!(j["written"], serde_json::json!([]));
    assert_eq!(entries(t.path()), Vec::<String>::new());
}

/// S5-13a / §7: `--pid 999999` (not running) → exit 2 `PM_PID_NOT_FOUND`;
/// pid 0 and 4 → `PM_PID_REFUSED`; `--seconds` 0 / 3601 →
/// `PM_SECONDS_OUT_OF_RANGE`. Nothing is created in the stand-in.
#[test]
fn s5_13a_pid_and_seconds_refusals() {
    let t = mbench_testkit::protected_local_temp();
    let s = mbench_testkit::Sleeper::start(60);
    let sp = s.pid().to_string();
    for (pid, secs, code) in [("999999", "3", "PM_PID_NOT_FOUND"), ("0", "3", "PM_PID_REFUSED"), ("4", "3", "PM_PID_REFUSED"), (sp.as_str(), "0", "PM_SECONDS_OUT_OF_RANGE"), (sp.as_str(), "3601", "PM_SECONDS_OUT_OF_RANGE")] {
        let o = capture(&["--pid", pid, "--seconds", secs, "--keep-csv", "--json"], t.path()).output().unwrap();
        let j = json(&o);
        assert_eq!(o.status.code(), Some(2), "{pid}/{secs}: {j}");
        assert_eq!(j["state"], code, "{pid}/{secs}");
        assert_eq!(j["kept_csv"], false);
    }
    assert_eq!(entries(t.path()), Vec::<String>::new());
}

/// S5-13b with the real exe (replaces the S5b S5-13a real-exe form, per the
/// R5-3 clarification): `pm capture --pid <sleeping helper> --seconds 3`,
/// with and without `--keep-csv`: PresentMon runs and exits 0, writes no
/// `capture.csv` (no frames), so exit 5 `PM_CAPTURE_TOO_SHORT`, not 0, no
/// panic, nothing in the pm out dir. No `lbench-<pid>-` session is left.
#[test]
fn s5_13b_capture_sleeping_helper_real() {
    let Some(pm) = std::env::var_os("MBENCH_PRESENTMON") else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let s = mbench_testkit::Sleeper::start(120);
    for keep in [false, true] {
        let t = mbench_testkit::protected_local_temp();
        let mut args = vec!["--pid".to_string(), s.pid().to_string(), "--seconds".into(), "3".into(), "--json".into()];
        if keep {
            args.push("--keep-csv".into());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let child = capture(&args, t.path()).env("MBENCH_PRESENTMON", &pm).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let lb_pid = child.id();
        let o = child.wait_with_output().unwrap();
        let j = json(&o);
        assert_eq!(o.status.code(), Some(5), "{j} / {}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(j["state"], "PM_CAPTURE_TOO_SHORT");
        assert_eq!(j["pm_exit_code"], 0);
        assert_eq!(j["csv"], "absent");
        assert_eq!(j["kept_csv"], false);
        assert_eq!(j["written"], serde_json::json!([]));
        assert_eq!(entries(&t.path().join("mbench").join("pm")), Vec::<String>::new(), "keep {keep}");
        let prefix = format!("lbench-{lb_pid}-");
        let left: Vec<String> = etw::list_mbench().unwrap_or_default().into_iter().filter(|n| n.starts_with(&prefix)).collect();
        assert!(left.is_empty(), "session left: {left:?}");
    }
}

/// The first line of a CSV with one trailing `\r` and a leading UTF-8 BOM
/// removed (PresentMon 2.6.1 writes the file with `ccs=UTF-8`, so it starts
/// with `EF BB BF`; the ingest's header check removes it too). Returns the
/// line and whether a BOM was present.
fn first_line(bytes: &[u8]) -> (&[u8], bool) {
    let first = bytes.split(|&b| b == b'\n').next().unwrap();
    let first = first.strip_suffix(b"\r").unwrap_or(first);
    match first.strip_prefix(b"\xEF\xBB\xBF") {
        Some(f) => (f, true),
        None => (first, false),
    }
}

fn no_session_left(lb_pid: u32) {
    let prefix = format!("lbench-{lb_pid}-");
    let left: Vec<String> = etw::list_mbench().unwrap_or_default().into_iter().filter(|n| n.starts_with(&prefix)).collect();
    assert!(left.is_empty(), "session left: {left:?}");
}

/// Run `pm capture` against the presenter for 15 s into `out`.
fn capture_presenter(pm: &std::ffi::OsStr, local: &Path, out: &Path, pid: u32, keep: bool) -> (Output, serde_json::Value, u32) {
    let mut args = vec!["--pid".to_string(), pid.to_string(), "--seconds".into(), "15".into(), "--json".into()];
    if keep {
        args.push("--keep-csv".into());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let child = capture(&args, local).arg("--out").arg(out).env("MBENCH_PRESENTMON", pm).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let lb_pid = child.id();
    let o = child.wait_with_output().unwrap();
    let j = json(&o);
    (o, j, lb_pid)
}

/// R5-3 steps 1 and 2 (S5c): a real capture of a frame-presenting process the
/// test starts itself (`present-probe`, never the game, never a user app),
/// 15 s, `--out` in a protected `%LOCALAPPDATA%` temp dir.
///
/// Step 2 (without `--keep-csv`): exit 0; `summary.json` and `capture.json`
/// are the only entries in `--out`; the summary has provenance
/// `MbenchCapture { PM_SHA256 }`, `Valid`, `n_application >= 300` and passes
/// `check_invariants`; `PM_CSV_HEADER_DRIFT` appears nowhere in the output;
/// no `lbench-<pid>-` session is left.
///
/// Step 1 and the second step-2 run (`--keep-csv`): `capture.csv` joins
/// them, and its first line (one trailing `\r` and the UTF-8 BOM removed)
/// equals `PM261_HEADER_MBENCH` byte for byte. Any other result fails; the
/// item is never weakened.
#[test]
fn r5_3_real_capture_header_and_ingest() {
    let Some(pm) = std::env::var_os("MBENCH_PRESENTMON") else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let t = mbench_testkit::protected_local_temp();
    let out = mbench_testkit::mkdir(t.path(), "out");
    let out2 = mbench_testkit::mkdir(t.path(), "out2");
    let mut p = mbench_testkit::Presenter::start(60);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(p.running(), "present-probe did not start presenting");

    let (o, j, lb_pid) = capture_presenter(&pm, t.path(), &out, p.pid(), false);
    let (o2, j2, lb_pid2) = capture_presenter(&pm, t.path(), &out2, p.pid(), true);
    p.kill();
    for (o, j) in [(&o, &j), (&o2, &j2)] {
        let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(!text.contains("PM_CSV_HEADER_DRIFT"), "header drift: {j}");
        assert_eq!(o.status.code(), Some(0), "{j} / {}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(j["state"], "OK");
        assert_eq!(j["csv"], "header ok", "{j}");
    }
    no_session_left(lb_pid);
    no_session_left(lb_pid2);

    // Step 2.
    assert_eq!(entries(&out), ["capture.json", "summary.json"]);
    let s: PmSummary = serde_json::from_slice(&std::fs::read(out.join("summary.json")).unwrap()).unwrap();
    assert_eq!(s.provenance, PmProvenance::MbenchCapture { exe_sha256: mbench_core::SafeHex::new(&hex(&PM_SHA256)).unwrap() });
    assert_eq!(s.validity, PmValidity::Valid, "{j}");
    assert!(s.n_application >= 300, "{} application rows", s.n_application);
    assert_eq!(s.check_invariants(), Ok(()));
    assert_eq!(j["summary"], serde_json::to_value(&s).unwrap());

    // Step 1 / second run.
    assert_eq!(entries(&out2), ["capture.csv", "capture.json", "summary.json"]);
    let bytes = std::fs::read(out2.join("capture.csv")).unwrap();
    let (first, bom) = first_line(&bytes);
    assert_eq!(first, PM261_HEADER_MBENCH.as_bytes());
    let s2: PmSummary = serde_json::from_slice(&std::fs::read(out2.join("summary.json")).unwrap()).unwrap();
    assert_eq!(s2.validity, PmValidity::Valid);
    eprintln!(
        "recorded: PresentMon 2.6.1 header confirmed against present-probe (BOM {bom}); run 1: {} rows, {} application, app fps {:?}, displayed fps {:?}; run 2: {} rows, {} application",
        s.n_rows, s.n_application, s.app_fps, s.displayed_fps, s2.n_rows, s2.n_application
    );
}

/// R6-A5: run `pm capture --pid <sleeping helper> --seconds 3` with `extra`
/// arguments and `MBENCH_PRESENTMON` set to an absent file.
fn capture_with(extra: &[std::ffi::OsString], as_json: bool) -> (Output, PathBuf, mbench_testkit::TempDir) {
    let t = mbench_testkit::protected_local_temp();
    let s = mbench_testkit::Sleeper::start(60);
    let pid = s.pid().to_string();
    let mut c = capture(&["--pid", &pid, "--seconds", "3"], t.path());
    c.args(extra).env("MBENCH_PRESENTMON", t.path().join("absent.exe"));
    if as_json {
        c.arg("--json");
    }
    let o = c.output().unwrap();
    let p = t.path().to_path_buf();
    (o, p, t)
}

/// R6-A5 / SEC-R6-1 / SEC-R6-2: an invalid `--launch-id` (`"a b"`, empty,
/// `zq7marker!`, or not UTF-8) → exit 2 `PM_LAUNCH_ID_INVALID` before any exe
/// lookup: the absent `MBENCH_PRESENTMON` would otherwise give a locate
/// refusal. Nothing is created; the value is never printed.
#[test]
fn r6_a5_launch_id_invalid() {
    use std::os::windows::ffi::OsStringExt;
    let bad: Vec<std::ffi::OsString> = vec!["a b".into(), "".into(), "zq7marker!".into(), std::ffi::OsString::from_wide(&[0xD800])];
    for v in bad {
        for as_json in [true, false] {
            let (o, dir, _t) = capture_with(&["--launch-id".into(), v.clone()], as_json);
            let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            assert_eq!(o.status.code(), Some(2), "{v:?} json {as_json}: {text}");
            assert!(!text.contains("zq7marker"), "{v:?} echoed: {text}");
            if as_json {
                let j = json(&o);
                assert_eq!(j["state"], "PM_LAUNCH_ID_INVALID", "{v:?}");
                assert_eq!(j["message"], "the launch id must be 1 to 32 characters from A-Z a-z 0-9 . _ + -; nothing was started");
                assert!(j["version"].is_null() && j["perm"].is_null(), "nothing located: {j}");
                assert_eq!(j["written"], serde_json::json!([]));
            } else {
                assert!(String::from_utf8_lossy(&o.stderr).contains("error: PM_LAUNCH_ID_INVALID: the launch id must be"), "{text}");
                assert!(o.stdout.is_empty(), "{text}");
            }
            assert_eq!(entries(&dir), Vec::<String>::new(), "{v:?}");
        }
    }
}

/// R6-A5 / SEC-S5d-2: `--launch-id -zq7marker` as a separate argument. clap
/// 4.6.10 (no `allow_hyphen_values`) does not take it as the value; observed
/// once on 2026-12-11 and pinned here: clap's own usage error on stderr,
/// `error: unexpected argument '-z' found` (it reads the token as the short
/// flag cluster `-z...` and echoes only `-z`, never the whole token), then the
/// `Usage:` line; nothing on stdout, also with `--json`; exit 2. It never
/// reaches `run_pm_capture`, so nothing is located, started or created.
#[test]
fn r6_a5_launch_id_hyphen_separate_is_clap_error() {
    for as_json in [true, false] {
        let (o, dir, _t) = capture_with(&["--launch-id".into(), "-zq7marker".into()], as_json);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        assert!(o.stdout.is_empty(), "json {as_json}");
        assert!(err.contains("error: unexpected argument '-z' found"), "{err}");
        assert!(err.contains("Usage:"), "{err}");
        assert!(!err.contains("zq7marker"), "{err}");
        assert!(!err.contains("PM_LAUNCH_ID_INVALID"), "{err}");
        assert_eq!(entries(&dir), Vec::<String>::new());
    }
}

/// R6-A5 / SEC-S5d-2: `--launch-id=-m1` passes validation: with `--pid 999999`
/// (not running) the exit code and `state` equal those of the same
/// invocation without `--launch-id`.
#[test]
fn r6_a5_launch_id_equals_form_accepts_leading_hyphen() {
    let t = mbench_testkit::protected_local_temp();
    let run = |extra: &[&str]| {
        let mut args = vec!["--pid", "999999", "--seconds", "3", "--json"];
        args.extend_from_slice(extra);
        let o = capture(&args, t.path()).env("MBENCH_PRESENTMON", t.path().join("absent.exe")).output().unwrap();
        let j = json(&o);
        (o.status.code(), j["state"].clone())
    };
    let with = run(&["--launch-id=-m1"]);
    let without = run(&[]);
    assert_eq!(with, without);
    assert_ne!(with.1, "PM_LAUNCH_ID_INVALID");
    assert_eq!(entries(t.path()), Vec::<String>::new());
}
