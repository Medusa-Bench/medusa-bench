// SPDX-License-Identifier: GPL-3.0-or-later
//! S5c binary tests for `mbench pm ingest`: the committed synthetic fixtures
//! through the CLI, `--out` (SEC5-1b, R4-1 out-dir rule), S5-25c (no write
//! without `--out`), SEC5-13 (no column-name echo), S5-22 (`--include-private`
//! output is refused by `report --import`). Starts no process but mbench.

use mbench_core::pm::{PmProvenance, PmSummary, PmValidity};
use mbench_testkit::{self as tk, AuRight};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("mbench-presentmon").join("fixtures").join("pm").join(name)
}

fn ingest(args: &[&str], local: &Path) -> Output {
    Command::new(exe()).args(["pm", "ingest"]).args(args).env("LOCALAPPDATA", local).stdin(Stdio::null()).output().unwrap()
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {} / {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn entries(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// S5-15 through the CLI: exit 0, the R1-4 numbers, provenance `External`,
/// nothing written. Human output carries the numbers, no path or name.
#[test]
fn ingest_golden_fixture() {
    let t = tk::protected_local_temp();
    let f = fixture("xefg2x.csv");
    let o = ingest(&[s(&f), "--qpc-freq", "6000000", "--json"], t.path());
    let j = json(&o);
    assert_eq!(o.status.code(), Some(0), "{j}");
    assert_eq!(j["state"], "OK");
    assert_eq!(j["written"], serde_json::json!([]));
    assert!(j.get("private").is_none());
    let sum: PmSummary = serde_json::from_value(j["summary"].clone()).unwrap();
    assert_eq!(sum.provenance, PmProvenance::External);
    assert_eq!(sum.validity, PmValidity::Valid);
    assert_eq!((sum.n_application, sum.n_intel_xefg, sum.n_displayed), (360, 361, 720));
    assert_eq!((sum.duration_ms, sum.app_fps, sum.displayed_fps), (12000.0, Some(30.0), Some(60.0)));
    assert!(sum.flags.is_empty());
    let o = ingest(&[s(&f), "--qpc-freq", "6000000"], t.path());
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0));
    assert!(out.contains("application fps 30.00, displayed fps 60.00"), "{out}");
    assert!(out.contains("never clears FG_UNMEASURED"), "{out}");
    assert!(!out.to_lowercase().contains("c:\\"), "{out}");
}

/// R1-1: without `--qpc-freq`, a `TimeInQPC` file uses this machine's
/// frequency and is flagged `PM_QPC_FREQ_ASSUMED`; `--qpc-freq 0` → exit 2.
#[test]
fn qpc_freq_assumed_and_refused() {
    let t = tk::protected_local_temp();
    let f = fixture("xefg2x.csv");
    let j = json(&ingest(&[s(&f), "--json"], t.path()));
    assert_eq!(j["summary"]["flags"], serde_json::json!(["PM_QPC_FREQ_ASSUMED"]));
    let o = ingest(&[s(&f), "--qpc-freq", "0", "--json"], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(2), Some("PM_QPC_FREQ_INVALID")));
}

/// S5-19 through the CLI: two PIDs without `--pid` → exit 5
/// `PM_CSV_MULTI_PID`; a header-only file → exit 5 `PM_CAPTURE_TOO_SHORT`
/// (summary still printed); a missing file → exit 2.
#[test]
fn ingest_refusals() {
    let t = tk::protected_local_temp();
    let o = ingest(&[s(&fixture("multi.csv")), "--qpc-freq", "6000000", "--json"], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(5), Some("PM_CSV_MULTI_PID")));
    let first = std::fs::read_to_string(fixture("xefg2x.csv")).unwrap();
    let header = first.lines().next().unwrap();
    let h = tk::put(t.path(), "h.csv", format!("{header}\r\n"));
    let o = ingest(&[s(&h), "--qpc-freq", "6000000", "--json"], t.path());
    let j = json(&o);
    assert_eq!((o.status.code(), j["state"].as_str()), (Some(5), Some("PM_CAPTURE_TOO_SHORT")));
    assert_eq!(j["summary"]["validity"]["Invalid"]["codes"], serde_json::json!(["PM_CAPTURE_TOO_SHORT"]));
    let o = ingest(&[s(&t.path().join("absent.csv")), "--json"], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(2), Some("PM_CSV_NOT_FOUND")));
}

/// SEC5-1b for `pm ingest --out`: a valid capture → exactly `summary.json` +
/// `capture.json` (no staging folder left); a second run replaces nothing
/// (exit 3 `PM_KEEP_FAILED`); an invalid capture with `--out` leaves
/// nothing; a missing `--out` is refused (exit 2) and not created.
#[test]
fn sec5_1b_ingest_out() {
    let t = tk::protected_local_temp();
    let out = tk::mkdir(t.path(), "out");
    let f = fixture("xefg2x.csv");
    let o = ingest(&[s(&f), "--qpc-freq", "6000000", "--json", "--out", s(&out)], t.path());
    let j = json(&o);
    assert_eq!(o.status.code(), Some(0), "{j}");
    assert_eq!(j["written"], serde_json::json!(["summary.json", "capture.json"]));
    assert_eq!(entries(&out), ["capture.json", "summary.json"]);
    let sum: PmSummary = serde_json::from_slice(&std::fs::read(out.join("summary.json")).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&sum).unwrap(), j["summary"]);
    let cap: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("capture.json")).unwrap()).unwrap();
    assert_eq!(cap["summary"], j["summary"]);
    assert_eq!(cap["private"]["series"]["frames"].as_array().unwrap().len(), 721);
    let before = std::fs::read(out.join("summary.json")).unwrap();
    let o = ingest(&[s(&f), "--qpc-freq", "6000000", "--json", "--out", s(&out)], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(3), Some("PM_KEEP_FAILED")));
    assert_eq!(entries(&out), ["capture.json", "summary.json"], "no staging folder left");
    assert_eq!(std::fs::read(out.join("summary.json")).unwrap(), before);

    let out2 = tk::mkdir(t.path(), "out2");
    let header = std::fs::read_to_string(&f).unwrap().lines().next().unwrap().to_string();
    let h = tk::put(t.path(), "h.csv", format!("{header}\r\n"));
    let o = ingest(&[s(&h), "--qpc-freq", "6000000", "--json", "--out", s(&out2)], t.path());
    assert_eq!(o.status.code(), Some(5));
    assert_eq!(entries(&out2), Vec::<String>::new());

    let missing = t.path().join("missing");
    let o = ingest(&[s(&f), "--qpc-freq", "6000000", "--json", "--out", s(&missing)], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(2), Some("PM_OUT_DIR_MISSING")));
    assert!(!missing.exists());
}

/// R4-1 (inherited by `pm ingest --out`): an `--out` whose parent grants
/// Authenticated Users `DELETE` → exit 3 `PM_OUT_DIR_WEAK_ACL`, nothing
/// written, no staging folder.
#[test]
fn r4_1_ingest_out_weak_ancestor() {
    let t = tk::protected_local_temp();
    let parent = tk::mkdir(t.path(), "parent");
    let out = tk::mkdir(t.path(), "parent\\out");
    tk::grant_authenticated_users(&parent, AuRight::Delete);
    let o = ingest(&[s(&fixture("xefg2x.csv")), "--qpc-freq", "6000000", "--json", "--out", s(&out)], t.path());
    assert_eq!((o.status.code(), json(&o)["state"].as_str()), (Some(3), Some("PM_OUT_DIR_WEAK_ACL")));
    assert_eq!(entries(&out), Vec::<String>::new());
}

/// S5-25c: `pm ingest` without `--out` writes nothing: the folder holding
/// the CSV, the `%LOCALAPPDATA%` stand-in and the fixtures folder are
/// identical (names, bytes) before and after, for a valid, an invalid and a
/// refused file.
#[test]
fn s5_25c_ingest_without_out_writes_nothing() {
    let t = tk::protected_local_temp();
    let local = tk::mkdir(t.path(), "local");
    let csv = tk::put(t.path(), "in\\capture.csv", std::fs::read(fixture("xefg2x.csv")).unwrap());
    let bad = tk::put(t.path(), "in\\bad.csv", b"Foo,Bar\r\n1,2\r\n");
    let fixtures = fixture("xefg2x.csv").parent().unwrap().to_path_buf();
    let before = (tk::snapshot(t.path()), tk::snapshot(&fixtures));
    for (f, code) in [(&csv, 0), (&bad, 5), (&fixture("multi.csv"), 5)] {
        let o = Command::new(exe()).args(["pm", "ingest", s(f), "--qpc-freq", "6000000", "--json"]).env("LOCALAPPDATA", &local).stdin(Stdio::null()).output().unwrap();
        assert_eq!(o.status.code(), Some(code), "{}", String::from_utf8_lossy(&o.stdout));
    }
    assert_eq!((tk::snapshot(t.path()), tk::snapshot(&fixtures)), before);
    assert_eq!(entries(&local), Vec::<String>::new());
}

/// SEC5-13: a header column equal to the user-name needle is refused
/// (`PM_CSV_UNKNOWN_COLUMN`, exit 5, by index) and the name appears in
/// neither stdout, stderr nor the JSON.
#[test]
fn sec5_13_no_column_name_echo_cli() {
    let Some(user) = std::env::var("USERNAME").ok().filter(|u| u.len() >= 3 && u.chars().all(|c| c.is_ascii_alphanumeric())) else {
        return eprintln!("skipped: no plain ASCII USERNAME to use as the needle");
    };
    let t = tk::protected_local_temp();
    let text = std::fs::read_to_string(fixture("xefg2x.csv")).unwrap();
    let f = tk::put(t.path(), "u.csv", text.replacen("MsFlipDelay", &user, 1));
    for json_flag in [true, false] {
        let mut args = vec![s(&f), "--qpc-freq", "6000000"];
        if json_flag {
            args.push("--json");
        }
        let o = ingest(&args, t.path());
        assert_eq!(o.status.code(), Some(5), "{}", String::from_utf8_lossy(&o.stderr));
        let all = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).to_lowercase();
        assert!(all.contains("pm_csv_unknown_column"), "{all}");
        assert!(all.contains("26"), "column index printed: {all}");
        assert!(!all.contains(&user.to_lowercase()), "user name echoed");
    }
}

/// S5-22: `--include-private` adds the private series to the output, and
/// that output is refused by `mbench report --import` (it is no run.json or
/// share code); nothing reaches the report out folder.
#[test]
fn s5_22_include_private_refused_by_import() {
    let t = tk::protected_local_temp();
    let o = ingest(&[s(&fixture("xefg2x.csv")), "--qpc-freq", "6000000", "--json", "--include-private"], t.path());
    let j = json(&o);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(j["private"]["series"]["frames"].as_array().unwrap().len(), 721);
    let f = tk::put(t.path(), "private.json", &o.stdout);
    let out = tk::mkdir(t.path(), "report");
    let r = Command::new(exe()).args(["report", "--import", s(&f), "--out", s(&out)]).env("LOCALAPPDATA", t.path()).stdin(Stdio::null()).output().unwrap();
    assert_ne!(r.status.code(), Some(0), "{}", String::from_utf8_lossy(&r.stdout));
    assert!(String::from_utf8_lossy(&r.stderr).contains("IMPORT_JSON"), "{}", String::from_utf8_lossy(&r.stderr));
    assert_eq!(entries(&out), Vec::<String>::new());
}
