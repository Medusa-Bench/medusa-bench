// SPDX-License-Identifier: GPL-3.0-or-later
//! S6b binary tests: `mbench vh script check`, `mbench vh script gen` and
//! `mbench analyze-vh` (S6-5, S6-6, S6-8, R1-10, R1-15, R1-23). Each refusal
//! is exit 2 with `error: <CODE>, line <N>` and nothing else (no text from
//! the script, no path). Every input file is written by the test kit under a
//! test temp dir; `gen` writes only into a protected test folder.

#[path = "../../mbench-vicehook/tests/common/cases.rs"]
mod cases;

use cases::*;
use mbench_testkit as tk;
use mbench_vicehook::script::{self, Kind};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

/// (exit, stdout, stderr without mbench's own-folder warning).
fn run<S: AsRef<OsStr>>(args: &[S]) -> (i32, String, String) {
    let o = Command::new(exe()).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("warning: mbench's own folder")).map(|l| format!("{l}\n")).collect();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), err)
}

fn s(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}

fn golden_dir() -> PathBuf {
    // No `..` component: `vh script check` refuses one (path rules of `vh verify`).
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("mbench-vicehook").join("fixtures").join("vh")
}

fn golden(name: &str) -> Vec<u8> {
    std::fs::read(golden_dir().join("scripts").join(name)).unwrap()
}

fn check_args(file: &Path, extra: &[&str]) -> (i32, String, String) {
    let mut a = vec!["vh".to_string(), "script".into(), "check".into(), s(file)];
    a.extend(extra.iter().map(|x| x.to_string()));
    run(&a)
}

/// S6-6 through the binary: every case of the shared negative table exits 2
/// with its code and line number only.
#[test]
fn s6_6_cli_negative_table() {
    let t = tk::temp();
    let table = negative_table();
    assert!(table.len() > 90, "{}", table.len());
    for (i, (name, b, want)) in table.into_iter().enumerate() {
        let f = tk::put(t.path(), &format!("case{i}.run"), &b);
        let (code, out, err) = check_args(&f, &[]);
        assert_eq!((code, out.as_str(), err.clone()), (2, "", format!("error: {}\n", want.render())), "{name}");
    }
    // Byte cap edges through the binary.
    let (exact, plus) = byte_cap_files();
    let lines = exact.iter().filter(|c| **c == b'\n').count();
    let (code, out, _) = check_args(&tk::put(t.path(), "exact.run", &exact), &[]);
    assert_eq!(code, 0);
    assert!(out.starts_with(&format!("OK t, {lines} lines, 0 results (none), total wait 0.0 s")), "{out}");
    let (code, _, err) = check_args(&tk::put(t.path(), "plus.run", &plus), &[]);
    assert_eq!((code, err), (2, format!("error: VH_SCRIPT_TOO_LARGE, line {lines}\n")));
}

/// S6-5 through the binary: each golden test file and each golden restore
/// (with its test file as `--pred`) passes; the output names ids and counts.
#[test]
fn s6_5_cli_goldens_pass() {
    let d = golden_dir().join("scripts");
    let expect = [
        (Kind::X10C1, "OK x10-c1, 173 lines, 125 results ($1..$125), total wait 8.0 s\n", "OK x10-c1.restore, 5 lines, 1 results ($126..$126), pred x10-c1 ($1..$125), total wait 0.0 s\n"),
        (Kind::X10C2Lite, "OK x10-c2lite, 964 lines, 481 results ($1..$481), total wait 0.0 s\n", "OK x10-c2lite.restore, 4 lines, 1 results ($482..$482), pred x10-c2lite ($1..$481), total wait 0.0 s\n"),
        (Kind::X10Expl, "OK x10-expl, 35 lines, 16 results ($1..$16), total wait 32.0 s\n", "OK x10-expl.restore, 4 lines, 1 results ($17..$17), pred x10-expl ($1..$16), total wait 0.0 s\n"),
        (Kind::X10Storm, "OK x10-storm, 22 lines, 6 results ($1..$6), total wait 30.0 s\n", "OK x10-storm.restore, 5 lines, 1 results ($7..$7), pred x10-storm ($1..$6), total wait 0.0 s\n"),
    ];
    for (k, t_ok, r_ok) in expect {
        let (tn, rn) = script::file_names(k);
        let (tp, rp) = (d.join(&tn), d.join(&rn));
        assert_eq!(check_args(&tp, &[]), (0, t_ok.to_string(), String::new()), "{tn}");
        assert_eq!(check_args(&rp, &["--pred", &s(&tp)]), (0, r_ok.to_string(), String::new()), "{rn}");
        // R1-23 B consequence for S6c: both hashes bound, as run-test.ps1 will call it.
        let ht = hex(&script::sha256(&golden(&tn)));
        let hr = hex(&script::sha256(&golden(&rn)));
        assert_eq!(check_args(&rp, &["--expect-sha256", &hr.to_uppercase(), "--pred", &s(&tp), "--pred-expect-sha256", &ht]).0, 0);
        assert_eq!(check_args(&rp, &[]), (2, String::new(), "error: VH_SCRIPT_PRED_MISSING, line 1\n".into()));
    }
}

/// R1-10 / R1-23 B through the binary: hashes, the predecessor options and
/// the read errors.
#[test]
fn r1_23_cli_hash_and_pred() {
    let t = tk::temp();
    let p = tk::put(t.path(), "p.run", hand_pred("p", 5));
    let pb = std::fs::read(&p).unwrap();
    let r = tk::put(t.path(), "p.restore.run", hand_restore("p", "p", 7, &pb, &["DESTROY_CAM $5 false", "GET_GAME_TIMER"]));
    let hp = hex(&script::sha256(&pb));
    let hr = hex(&script::sha256(&std::fs::read(&r).unwrap()));
    assert_eq!(check_args(&r, &["--pred", &s(&p)]).0, 0);
    let bad = "0".repeat(64);
    let refusal = |args: &[&str]| {
        let (code, out, err) = check_args(&r, args);
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}");
        err
    };
    assert_eq!(refusal(&["--expect-sha256", &bad, "--pred", &s(&p)]), "error: VH_SCRIPT_HASH_MISMATCH, line 1\n");
    assert_eq!(refusal(&["--expect-sha256", &hr, "--pred", &s(&p), "--pred-expect-sha256", &bad]), "error: VH_SCRIPT_HASH_MISMATCH, line 1\n");
    assert_eq!(refusal(&["--expect-sha256", "xyz", "--pred", &s(&p)]), "error: VH_ARG_INVALID: --expect-sha256 must be 64 hex digits\n");
    assert_eq!(refusal(&["--pred", &s(&t.path().join("absent.run"))]), "error: VH_SCRIPT_PRED_INVALID, line 1\n");
    let q = tk::put(t.path(), "q.run", hand_pred("q", 5));
    assert_eq!(refusal(&["--pred", &s(&q)]), "error: VH_SCRIPT_PRED_MISMATCH, line 1\n");
    // --pred for a test script.
    let (code, _, err) = check_args(&p, &["--pred", &s(&p)]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_PRED_MISMATCH, line 1\n"));
    // --expect-sha256 on a test script, right and wrong (upper-case accepted:
    // PowerShell's Get-FileHash prints upper case).
    assert_eq!(check_args(&p, &["--expect-sha256", &hp.to_uppercase()]).0, 0);
    assert_eq!(check_args(&p, &["--expect-sha256", &bad]).2, "error: VH_SCRIPT_HASH_MISMATCH, line 1\n");
    // --pred-expect-sha256 needs --pred (clap usage error, exit 2).
    assert_eq!(check_args(&p, &["--pred-expect-sha256", &hp]).0, 2);
    // Read errors: missing file, a folder, a junction on the path, an
    // over-cap file; none names a path.
    let (code, _, err) = check_args(&t.path().join("absent.run"), &[]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_READ_FAILED\n"));
    let (code, _, err) = check_args(&tk::mkdir(t.path(), "dir.run"), &[]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_READ_FAILED\n"));
    let real = tk::mkdir(t.path(), "real");
    tk::put(&real, "x.run", hand_pred("x", 1));
    let link = t.path().join("link");
    tk::junction(&link, &real);
    let (code, _, err) = check_args(&link.join("x.run"), &[]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_READ_FAILED\n"));
    let big = tk::put(t.path(), "big.run", vec![b'a'; 2 * 1024 * 1024]);
    let (code, _, err) = check_args(&big, &[]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_TOO_LARGE\n"));
    // --json.
    let (code, out, _) = check_args(&r, &["--json", "--pred", &s(&p)]);
    assert_eq!(code, 0);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((j["schema"].as_str(), j["ok"].as_bool(), j["id"].as_str(), j["results_from"].as_u64(), j["pred"]["id"].as_str()), (Some("lbench-vh-script-check/1"), Some(true), Some("p.restore"), Some(7), Some("p")));
    assert_eq!(j["sha256"].as_str(), Some(hr.as_str()));
    let (code, out, _) = check_args(&r, &["--json"]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, j["ok"].as_bool(), j["code"].as_str(), j["line"].as_u64()), (2, Some(false), Some("VH_SCRIPT_PRED_MISSING"), Some(1)));
}

/// S6-5: `vh script gen` for all four kinds into a protected test out
/// folder; the files equal the golden copies and pass `check`; nothing is
/// ever replaced; bad inputs write nothing.
#[test]
fn s6_5_cli_gen() {
    let out = tk::protected_local_temp();
    let od = s(out.path());
    for k in Kind::ALL {
        let (code, o, err) = run(&["vh", "script", "gen", "--kind", k.id(), "--out", &od]);
        assert_eq!(code, 0, "{err}");
        let (tn, rn) = script::file_names(k);
        assert!(o.starts_with(&format!("wrote {tn}: ")) && o.contains(&format!("\nwrote {rn}: ")), "{o}");
        assert!(!o.to_lowercase().contains("\\users\\") && !o.contains(&od), "a path in the output");
        assert_eq!(std::fs::read(out.path().join(&tn)).unwrap(), golden(&tn));
        assert_eq!(std::fs::read(out.path().join(&rn)).unwrap(), golden(&rn));
        assert_eq!(check_args(&out.path().join(&rn), &["--pred", &s(&out.path().join(&tn))]).0, 0);
    }
    // Exactly the eight files, no staging folder left.
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 8);
    // Again: refused, nothing replaced.
    let before = std::fs::read(out.path().join("x10-c1.run")).unwrap();
    let (code, _, err) = run(&["vh", "script", "gen", "--kind", "x10-c1", "--out", &od, "--results-from", "3"]);
    assert_eq!((code, err.as_str()), (3, "error: VH_SCRIPT_EXISTS: nothing written\n"));
    assert_eq!(std::fs::read(out.path().join("x10-c1.run")).unwrap(), before);
    // Bad kind, results-from out of range, a missing folder, a weak folder.
    let out2 = tk::protected_local_temp();
    let od2 = s(out2.path());
    assert_eq!(run(&["vh", "script", "gen", "--kind", "x10-flow", "--out", &od2]).0, 2);
    let (code, _, err) = run(&["vh", "script", "gen", "--kind", "x10-c2lite", "--out", &od2, "--results-from", "99999"]);
    assert_eq!((code, err.as_str()), (2, "error: VH_SCRIPT_HEADER: nothing written (VH_SCRIPT_HEADER, line 1)\n"));
    assert_eq!(run(&["vh", "script", "gen", "--kind", "x10-c1", "--out", &od2, "--results-from", "0"]).0, 2);
    assert_eq!(std::fs::read_dir(out2.path()).unwrap().count(), 0);
    assert_eq!(run(&["vh", "script", "gen", "--kind", "x10-c1", "--out", &s(&out2.path().join("absent"))]).0, 2);
    let weak = tk::temp();
    tk::grant_authenticated_users(weak.path(), tk::AuRight::DeleteChild);
    let (code, _, err) = run(&["vh", "script", "gen", "--kind", "x10-c1", "--out", &s(weak.path())]);
    assert_eq!((code, err.as_str()), (3, "error: VH_OUT_DIR_WEAK_ACL: nothing written\n"));
    assert_eq!(std::fs::read_dir(weak.path()).unwrap().count(), 0);
    // R1-22: a short computer name that is a token of a generated file is a
    // stop (exit 4, nothing written). `me` is a token of x10-c1, not of x10-storm.
    let out3 = tk::protected_local_temp();
    let gen_as = |kind: &str, name: &str| {
        let o = Command::new(exe()).args(["vh", "script", "gen", "--kind", kind, "--out", &s(out3.path())]).env("COMPUTERNAME", name).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("warning: mbench's own folder")).collect::<String>())
    };
    assert_eq!(gen_as("x10-c1", "ME"), (Some(4), "error: PRIVACY_SELF_TEST: nothing written".to_string()));
    assert_eq!(std::fs::read_dir(out3.path()).unwrap().count(), 0);
    assert_eq!(gen_as("x10-storm", "ME").0, Some(0));
    // --results-from shifts the indices (the restore follows).
    let (code, o, _) = run(&["vh", "script", "gen", "--kind", "x10-storm", "--out", &od2, "--results-from", "10"]);
    assert_eq!(code, 0);
    assert!(o.contains("wrote x10-storm.run: 22 lines, 6 results"), "{o}");
    let r = std::fs::read_to_string(out2.path().join("x10-storm.restore.run")).unwrap();
    assert!(r.starts_with("# lbench vh-script/1 id=x10-storm.restore pin=61ea9b7 results-from=16 pred=x10-storm "), "{r}");
}

fn log_dir(hook: Option<&str>, console: Option<&str>) -> tk::TempDir {
    let t = tk::temp();
    let logs = golden_dir().join("logs");
    if let Some(h) = hook {
        tk::put(t.path(), "ViceHook.log", std::fs::read(logs.join(h)).unwrap());
    }
    if let Some(c) = console {
        tk::put(t.path(), "ViceConsole.log", std::fs::read(logs.join(c)).unwrap());
    }
    t
}

/// S6-8 / R1-15 through the binary: exit codes, the JSON schema, and no
/// sentinel component (any rounding) in stdout or stderr.
#[test]
fn s6_8_cli_analyze_vh() {
    let t = log_dir(Some("hook-clean.txt"), Some("console-sentinel.txt"));
    let d = s(t.path());
    let (code, out, err) = run(&["analyze-vh", "--dir", &d]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("version 0.6.0, build known") && out.contains("GET_CAM_COORD: 2 readbacks, step distance 5..5 m"), "{out}");
    assert_no_sentinel(&out).unwrap();
    assert_no_sentinel(&err).unwrap();
    let (code, out, err) = run(&["analyze-vh", "--dir", &d, "--json"]);
    assert_eq!(code, 0);
    assert_no_sentinel(&out).unwrap();
    assert_no_sentinel(&err).unwrap();
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((j["schema"].as_str(), j["hook_log"].as_str(), j["console_log"].as_str()), (Some("lbench-vh-analyze/1"), Some("OK"), Some("OK")));
    assert!(!out.contains("fixture"), "a path from the version line leaked");
    // Index shift and faults surface as codes; exit stays 0.
    let t2 = log_dir(None, Some("console-shift.txt"));
    let (code, out, _) = run(&["analyze-vh", "--dir", &s(t2.path()), "--json"]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(j["codes"][0]["code"].as_str(), Some("VH_SCRIPT_INDEX_SHIFT"));
    assert_eq!(j["hook_log"].as_str(), Some("MISSING"));
    // Fail closed: a 10 MB single line, a UTF-16 file → exit 3, no panic.
    let t3 = tk::temp();
    tk::put(t3.path(), "ViceConsole.log", vec![b'x'; 10 * 1024 * 1024]);
    let (code, out, err) = run(&["analyze-vh", "--dir", &s(t3.path())]);
    assert_eq!(code, 3, "{err}");
    assert!(out.contains("ViceConsole.log: VH_LOG_TOO_LARGE"), "{out}");
    let t4 = tk::temp();
    let u16: Vec<u8> = [0xFFu8, 0xFE].into_iter().chain("[12:00:00.000] ready: x\n".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
    tk::put(t4.path(), "ViceHook.log", u16);
    assert_eq!(run(&["analyze-vh", "--dir", &s(t4.path())]).0, 3);
    // No log, a missing folder, a junction: exit 2, no path printed.
    let empty = tk::temp();
    let (code, _, err) = run(&["analyze-vh", "--dir", &s(empty.path())]);
    assert_eq!((code, err.as_str()), (2, "error: VH_LOG_MISSING: neither ViceHook.log nor ViceConsole.log is in --dir\n"));
    assert_eq!(run(&["analyze-vh", "--dir", &s(&empty.path().join("absent"))]).0, 2);
    let link = empty.path().join("link");
    tk::junction(&link, t.path());
    let (code, _, err) = run(&["analyze-vh", "--dir", &s(&link)]);
    assert_eq!(code, 2);
    assert!(err.starts_with("error: VH_LOG_DIR_INVALID"), "{err}");
}
