// SPDX-License-Identifier: GPL-3.0-or-later
//! The report pipeline in-process: acceptance 7 (run.json round trip, dates
//! only), 11 (privacy self-test over every export), 12 (write discipline),
//! S3-14 (path fields: typed rejection before any open), carry-over 4
//! (WindowsDoc schema and by_target cap), S2-11 (private analyze-log output
//! rejected), imports (data only), and hostile run-input strings.
//!
//! V1-7a (PV17a-2): `report` writes `run.json` (`mbench-run/2`),
//! `evidence.json`, `report.html` and an `LB2.` code; the import tests are
//! kept for committed v1 documents and LB1 codes (legacy paths) and have
//! v2/LB2 copies. SECV17-1/-4/-12: exact-schema dispatch, depth pre-checks,
//! and `--evidence` (hash and recomputed summaries, `EVIDENCE_MISMATCH`).

mod common;
use common::*;
use mbench_detect::guard::{protected_roots, GuardErr};
use mbench_detect::out::OutErr;
use mbench_detect::paths::PathReject;
use mbench_detect::scan::HostEnv;
use mbench_report::cli::{import, import_with_evidence, parse_range, report, Ctx, Fail};
use mbench_report::evaluate::EvalOpts;
use mbench_report::run::{Arm, RunDoc, RunDoc2};
use mbench_report::runinput::{load, read_input_path, InputErr};
use mbench_report::view::View;
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

fn ctx<'a>(roots: &'a [PathBuf], needles: &'a mbench_core::Needles, fs: &'a mut CountingFs) -> Ctx<'a> {
    Ctx { roots, needles, fs, opts: EvalOpts::default(), view_hook: None }
}

/// A temp dir with `out\` and a run input of 4 FG-off launches (embedded).
fn setup_run(t: &Path) -> (PathBuf, PathBuf) {
    let out = tk::mkdir(t, "out");
    let ls: Vec<_> = (0..4).map(|i| launch_json(&format!("l{i}"), "A", 1, &doc(50.0 + i as f64), "off")).collect();
    let inp = write_input(t, "in.json", serde_json::Value::Array(ls), serde_json::json!({}));
    (inp, out)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

const FILES: [&str; 4] = ["evidence.json", "report.html", "run.json", "share.txt"];

/// Acceptance 7 + 11: run.json round-trips (as `mbench-run/2`), run.json and
/// evidence.json hold no time of day, and the self-test covered exactly the
/// written files plus the decoded share JSON.
#[test]
fn report_writes_three_files_all_self_tested() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = needles();
    let mut fs = CountingFs::default();
    let o = report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    assert_eq!(names(&out), FILES);
    let mut w = o.written.clone();
    w.sort();
    assert_eq!(w, FILES);
    let mut tested = o.tested.clone();
    tested.sort();
    assert_eq!(tested, ["evidence.json", "report.html", "run.json", "share.decoded.json", "share.txt"], "every export and the decoded share JSON");
    let j = std::fs::read_to_string(out.join("run.json")).unwrap();
    let d: RunDoc2 = serde_json::from_str(&j).unwrap();
    d.validate().unwrap();
    assert_eq!(serde_json::to_string_pretty(&d).unwrap(), j, "round trip is exact");
    assert!(serde_json::from_str::<RunDoc>(&j).is_err(), "run.json is not a v1 document");
    // The evidence hash in run.json is the hash of the written evidence.json.
    let e = std::fs::read(out.join("evidence.json")).unwrap();
    assert_eq!(d.evidence_ref.as_option().unwrap().file_sha256, mbench_report::evidence::sha256_hex(&e));
    // Dates only: no hh:mm or a T-separated time, in run.json and evidence.json.
    for (name, text) in [("run.json", j.clone()), ("evidence.json", String::from_utf8(e).unwrap())] {
        let b = text.as_bytes();
        for w in b.windows(3) {
            assert!(!(w[0].is_ascii_digit() && w[1] == b':' && w[2].is_ascii_digit()), "time of day in {name}");
        }
    }
    assert!(j.contains("\"date\": \"2026-12-09\""));
    assert!(std::fs::read_to_string(out.join("share.txt")).unwrap().starts_with("LB2."));
}

/// Acceptance 11: personal data injected past SafeStr (test hook) → exit 4,
/// nothing reaches --out, no staging left.
#[test]
fn privacy_hit_writes_nothing() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    tk::put(&out, "keep.txt", b"keep");
    let before = tk::snapshot(&out);
    let n = needles();
    let mut fs = CountingFs::default();
    let hook = |v: &mut View| v.scenes[0].sid = "C:\\Users\\SomeName\\x".into();
    let mut c = ctx(&[], &n, &mut fs);
    c.view_hook = Some(&hook);
    let err = report(&inp, &out, None, &mut c).unwrap_err();
    assert_eq!(err, Fail::Privacy(vec!["report.html".into()]));
    assert_eq!(err.exit_code(), 4);
    assert_eq!(tk::snapshot(&out), before, "--out unchanged, staging discarded");
    // The made-up user name also trips it (needle kind Username).
    let hook2 = |v: &mut View| v.limitations.push("SomeTestUser".into());
    let mut fs = CountingFs::default();
    let mut c = ctx(&[], &n, &mut fs);
    c.view_hook = Some(&hook2);
    assert!(matches!(report(&inp, &out, None, &mut c), Err(Fail::Privacy(_))));
    assert_eq!(tk::snapshot(&out), before);
}

/// Needles that cannot identify the user: fail closed (exit 4) before anything.
#[test]
fn incomplete_needles_fail_closed() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = mbench_core::Needles::base();
    let mut fs = CountingFs::default();
    let err = report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err.exit_code(), 4);
    assert_eq!(err, Fail::NeedlesIncomplete);
    assert_eq!(fs.reads, 0);
    assert!(names(&out).is_empty());
}

/// cardfix item 2: `report <Director pack-run folder>` refuses with its own
/// plain code before any read (reading Director runs into `report` is V1-7b,
/// deferred); nothing is written. A plain folder without pack-run.json keeps
/// the old INPUT_NOT_PLAIN_FILE.
#[test]
fn cardfix_director_run_folder_is_refused_in_plain_words() {
    let t = tk::temp();
    let out = tk::mkdir(t.path(), "out");
    let run = tk::mkdir(t.path(), "director-1797506389347");
    tk::put(&run, "pack-run.json", r#"{"schema":"x","trust_tier":"recorded"}"#);
    tk::put(&run, "summary.json", "{}");
    let n = needles();
    let mut fs = CountingFs::default();
    let err = report(&run, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err, Fail::DirectorRun);
    assert_eq!(err.exit_code(), 3);
    let m = err.message();
    assert!(m.starts_with("input rejected: REPORT_DIRECTOR_RUN_NOT_YET; nothing was written.") && m.contains("mbench score") && m.contains("does not read those yet"), "{m}");
    assert_eq!(mbench_core::sanitize_display(&m), m, "one printable line");
    assert_eq!((fs.reads, fs.plain_checks), (0, 0), "nothing inside the folder is read");
    assert!(names(&out).is_empty());
    let plain = tk::mkdir(t.path(), "plain");
    let err = report(&plain, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err, Fail::Input(InputErr::NotPlainFile));
    assert!(names(&out).is_empty());
}

/// Acceptance 12: --out under a protected root, or holding report.html, is refused.
#[test]
fn write_discipline() {
    let t = tk::temp();
    let (inp, _out) = setup_run(t.path());
    let local = tk::mkdir(t.path(), "Local");
    let larp = tk::mkdir(&local, "LarpLauncher");
    let prot_out = tk::mkdir(&larp, "out");
    let roots = protected_roots(&HostEnv { local_appdata: Some(local), ..HostEnv::default() }, None);
    let n = needles();
    let mut fs = CountingFs::default();
    let err = report(&inp, &prot_out, None, &mut ctx(&roots, &n, &mut fs)).unwrap_err();
    assert_eq!(err, Fail::Output(OutErr::Guard(GuardErr::Protected)));
    assert_eq!(err.exit_code(), 6);
    assert!(names(&prot_out).is_empty());
    // A fake package above --out is refused with no package known.
    let pkg = tk::mkdir(t.path(), "Pkg");
    tk::put(&pkg, "bin\\larp.exe", b"MZ");
    let under_pkg = tk::mkdir(&pkg, "reports");
    let mut fs = CountingFs::default();
    assert_eq!(report(&inp, &under_pkg, None, &mut ctx(&[], &n, &mut fs)).unwrap_err(), Fail::Output(OutErr::Guard(GuardErr::HoldsPackage)));
    // --out already holding report.html: refused, file unchanged, nothing else written, no staging.
    let out2 = tk::mkdir(t.path(), "out2");
    tk::put(&out2, "report.html", b"mine");
    let mut fs = CountingFs::default();
    let err = report(&inp, &out2, None, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err, Fail::Output(OutErr::DestinationExists("report.html".into())));
    assert_eq!(names(&out2), ["report.html"]);
    assert_eq!(std::fs::read(out2.join("report.html")).unwrap(), b"mine");
    // A missing --out.
    let mut fs = CountingFs::default();
    assert_eq!(report(&inp, &t.path().join("nope"), None, &mut ctx(&[], &n, &mut fs)).unwrap_err(), Fail::Output(OutErr::OutDirMissing));
}

/// S3-14 / SEC-F4: bad windows paths get a typed rejection with zero probes
/// and zero reads; a junction gets one with zero reads.
#[test]
fn s3_14_path_fields_rejected_before_open() {
    for (p, want) in [
        ("\\\\server\\share\\w.json", InputErr::PathRejected(PathReject::Unc)),
        ("\\\\.\\C:\\w.json", InputErr::PathRejected(PathReject::DevicePrefix)),
        ("CON", InputErr::PathRejected(PathReject::NotAbsoluteDrive)),
        ("C:\\x\\CON", InputErr::PathRejected(PathReject::ReservedName)),
        ("w.json", InputErr::PathRejected(PathReject::NotAbsoluteDrive)),
        ("..\\w.json", InputErr::PathRejected(PathReject::NotAbsoluteDrive)),
    ] {
        let mut fs = CountingFs::default();
        assert_eq!(read_input_path(&mut fs, p, 1024).unwrap_err(), want, "{p}");
        assert_eq!((fs.probes, fs.plain_checks, fs.reads), (0, 0, 0), "{p}: probed or opened");
    }
    let t = tk::temp();
    let real = tk::put(t.path(), "real\\w.json", serde_json::to_vec(&doc(50.0)).unwrap());
    let link = t.path().join("link");
    tk::junction(&link, real.parent().unwrap());
    let mut fs = CountingFs::default();
    assert_eq!(read_input_path(&mut fs, link.to_str().unwrap(), 1024).unwrap_err(), InputErr::NotPlainFile);
    assert_eq!(fs.reads, 0, "a junction is never opened");
    // The same through a whole run input: typed rejection, exit code 2.
    let inp = write_input(t.path(), "in.json", serde_json::json!([{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "path", "path": "\\\\server\\share\\w.json"}, "fg_configured": "off", "presentmon": false}]), serde_json::json!({}));
    let mut fs = CountingFs::default();
    let err = load(&std::fs::read(inp).unwrap(), &mut fs).unwrap_err();
    assert_eq!((err.exit_code(), fs.reads), (2, 0));
    // A plain file by path loads.
    let mut fs = CountingFs::default();
    assert!(read_input_path(&mut fs, real.to_str().unwrap(), 1 << 20).is_ok());
    assert_eq!(fs.reads, 1);
}

/// Carry-over 4: schema must be exactly mbench-windows/1; > 64 by_target keys rejected.
#[test]
fn windows_doc_schema_and_by_target_cap() {
    let t = tk::temp();
    let mut v = serde_json::to_value(doc(50.0)).unwrap();
    v["schema"] = serde_json::json!("mbench-windows/2");
    let p = write_input(t.path(), "a.json", serde_json::json!([{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": v}, "fg_configured": "off", "presentmon": false}]), serde_json::json!({}));
    assert_eq!(load(&std::fs::read(p).unwrap(), &mut CountingFs::default()).unwrap_err(), InputErr::WindowsSchema);
    let mut v = serde_json::to_value(doc(50.0)).unwrap();
    let keys: serde_json::Map<String, serde_json::Value> = (0..65).map(|i| (format!("t{i}"), serde_json::json!(1))).collect();
    v["unparsed"]["by_target"] = serde_json::Value::Object(keys.clone());
    let p = write_input(t.path(), "b.json", serde_json::json!([{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": v.clone()}, "fg_configured": "off", "presentmon": false}]), serde_json::json!({}));
    assert_eq!(load(&std::fs::read(p).unwrap(), &mut CountingFs::default()).unwrap_err(), InputErr::ByTargetTooMany);
    // 64 keys are fine.
    v["unparsed"]["by_target"] = serde_json::Value::Object(keys.into_iter().take(64).collect());
    let p = write_input(t.path(), "c.json", serde_json::json!([{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": v}, "fg_configured": "off", "presentmon": false}]), serde_json::json!({}));
    assert!(load(&std::fs::read(p).unwrap(), &mut CountingFs::default()).is_ok());
}

/// S2-11: `analyze-log --json --include-private` output (a {doc, private}
/// wrapper) is rejected as windows_json.
#[test]
fn s2_11_private_wrapper_rejected() {
    let t = tk::temp();
    let w = tk::put(t.path(), "w.json", serde_json::to_vec(&serde_json::json!({"doc": doc(50.0), "private": {"dstorage_dir": "C:\\x"}})).unwrap());
    let inp = write_input(t.path(), "in.json", serde_json::json!([{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "path", "path": w.to_str().unwrap()}, "fg_configured": "off", "presentmon": false}]), serde_json::json!({}));
    assert_eq!(load(&std::fs::read(inp).unwrap(), &mut CountingFs::default()).unwrap_err(), InputErr::Json);
}

/// Hostile strings in any string field of the run input are rejected.
#[test]
fn hostile_run_input_strings_rejected() {
    let base = serde_json::json!({"schema": "mbench-runinput/1",
        "launches": [{"id": "x", "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": doc(50.0)}, "fg_configured": "off", "presentmon": false, "setup_ref": "s1"}],
        "scenes": [{"sid": "s1", "class": "controlled", "t_start_ms": 0, "t_end_ms": 60000}]});
    assert!(load(&serde_json::to_vec(&base).unwrap(), &mut CountingFs::default()).is_ok());
    let mut paths = Vec::new();
    collect(&base, &mut vec![], &mut paths);
    assert!(paths.len() >= 10);
    for p in &paths {
        for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)", "C:\\Users\\a"] {
            let mut x = base.clone();
            *p.iter().fold(&mut x, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] }) = serde_json::json!(bad);
            assert!(load(&serde_json::to_vec(&x).unwrap(), &mut CountingFs::default()).is_err(), "{p:?} accepted {bad:?}");
        }
    }
    // Unknown fields and an unknown windows kind are rejected too.
    let mut x = base.clone();
    x["extra"] = serde_json::json!(1);
    assert_eq!(load(&serde_json::to_vec(&x).unwrap(), &mut CountingFs::default()).unwrap_err(), InputErr::Json);
    let mut x = base.clone();
    x["launches"][0]["windows"]["kind"] = serde_json::json!("url");
    assert_eq!(load(&serde_json::to_vec(&x).unwrap(), &mut CountingFs::default()).unwrap_err(), InputErr::Json);
}

fn collect(v: &serde_json::Value, cur: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        serde_json::Value::String(_) => out.push(cur.clone()),
        serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| {
            cur.push(i.to_string());
            collect(x, cur, out);
            cur.pop();
        }),
        serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| {
            cur.push(k.clone());
            collect(x, cur, out);
            cur.pop();
        }),
        _ => {}
    }
}

/// Imports: run.json and share code render as data only, into report.html.
/// Kept for committed v1 documents and LB1 codes through the legacy paths.
#[test]
fn imports_render_data_only() {
    let t = tk::temp();
    let n = needles();
    for g in V1_GOLDENS {
        let run = tk::put(t.path(), &format!("{g}.json"), golden(&format!("v1-run-{g}.json")));
        let code = tk::put(t.path(), &format!("{g}.txt"), golden(&format!("v1-run-{g}.lb1.txt")));
        for (src, label) in [(run, mbench_report::view::LEGACY_V1_LABEL), (code, mbench_report::view::LEGACY_SHARE_LABEL)] {
            let o2 = tk::mkdir(t.path(), &format!("imp-{}", src.file_name().unwrap().to_string_lossy()));
            let mut fs = CountingFs::default();
            let r = import(&src, &o2, &mut ctx(&[], &n, &mut fs)).unwrap();
            assert_eq!(r.written, ["report.html"]);
            let html = std::fs::read_to_string(o2.join("report.html")).unwrap();
            assert!(html.contains("Imported: not measured on this PC; values unverified"));
            assert!(html.contains(label), "{g}: {label}");
            assert!(html.contains("Claimed verdict") && !html.to_lowercase().contains("your files"));
        }
    }
    // A tampered import (verdict not the ladder of its reasons) is rejected.
    let mut v: serde_json::Value = serde_json::from_slice(&golden("v1-run-single4.json")).unwrap();
    v["verdict"] = serde_json::json!("CERTIFIED");
    let bad = tk::put(t.path(), "bad.json", serde_json::to_vec(&v).unwrap());
    let o3 = tk::mkdir(t.path(), "imp-bad");
    let mut fs = CountingFs::default();
    let err = import(&bad, &o3, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    assert!(names(&o3).is_empty());
    // A share-code file over 4 KiB is refused.
    let big = tk::put(t.path(), "big.txt", format!("LB1.{}", "A".repeat(5000)));
    let mut fs = CountingFs::default();
    assert!(matches!(import(&big, &o3, &mut ctx(&[], &n, &mut fs)), Err(Fail::Import(_))));
}

/// v2/LB2 copy: report output imports; tampering and an over-cap `LB2.` code
/// are refused.
#[test]
fn imports_render_data_only_v2() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    for src in ["run.json", "share.txt"] {
        let o2 = tk::mkdir(t.path(), &format!("imp-{src}"));
        let mut fs = CountingFs::default();
        let r = import(&out.join(src), &o2, &mut ctx(&[], &n, &mut fs)).unwrap();
        assert_eq!(r.written, ["report.html"]);
        let html = std::fs::read_to_string(o2.join("report.html")).unwrap();
        assert!(html.contains("Imported: not measured on this PC; values unverified"));
        assert!(html.contains("Claimed verdict") && !html.to_lowercase().contains("your files"));
        assert!(html.contains("self-reported, unverified") && !html.contains(mbench_report::view::LEGACY_V1_LABEL));
    }
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    v["verdict"] = serde_json::json!("CERTIFIED");
    let bad = tk::put(t.path(), "bad.json", serde_json::to_vec(&v).unwrap());
    let o3 = tk::mkdir(t.path(), "imp-bad");
    let mut fs = CountingFs::default();
    let err = import(&bad, &o3, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    assert!(names(&o3).is_empty());
    let big = tk::put(t.path(), "big2.txt", format!("LB2.{}", "A".repeat(5000)));
    let mut fs = CountingFs::default();
    assert!(matches!(import(&big, &o3, &mut ctx(&[], &n, &mut fs)), Err(Fail::Import(c)) if c == "SHARE_TOO_LONG"));
    assert!(names(&o3).is_empty());
}

/// SECV17-1/-12: the parser is chosen by the exact schema string; an
/// unknown schema, an over-deep document of either version and a v2 body
/// labelled v1 (or the reverse) are refused before or by the one typed
/// parser, with nothing written.
#[test]
fn exact_schema_dispatch_and_depth() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    let v2: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    let v1: serde_json::Value = serde_json::from_slice(&golden("v1-run-single4.json")).unwrap();
    let deep = |v: &serde_json::Value| {
        let mut x = v.clone();
        x["scenes"][0]["gates"] = serde_json::json!([[[[[[[[1]]]]]]]]);
        x
    };
    let mut relabel_v2 = v2.clone();
    relabel_v2["schema"] = serde_json::json!("mbench-run/1");
    let mut relabel_v1 = v1.clone();
    relabel_v1["schema"] = serde_json::json!("mbench-run/2");
    let mut other = v2.clone();
    other["schema"] = serde_json::json!("mbench-run/3");
    for (name, v, want) in [
        ("deep v2", deep(&v2), "IMPORT_TOO_DEEP"),
        ("deep v1", deep(&v1), "IMPORT_TOO_DEEP"),
        ("v2 body labelled v1", relabel_v2, "IMPORT_JSON"),
        ("v1 body labelled v2", relabel_v1, "IMPORT_JSON"),
        ("unknown schema", other, "IMPORT_JSON"),
    ] {
        let f = tk::put(t.path(), &format!("{name}.json"), serde_json::to_vec(&v).unwrap());
        let o = tk::mkdir(t.path(), &format!("o-{name}"));
        let mut fs = CountingFs::default();
        let err = import(&f, &o, &mut ctx(&[], &n, &mut fs)).unwrap_err();
        assert_eq!(err, Fail::Import(want.into()), "{name}");
        assert_eq!(err.exit_code(), 3);
        assert!(names(&o).is_empty(), "{name}");
    }
}

/// SECV17-4 A4: `--evidence` accepts the run's own evidence, and refuses an
/// edited evidence file, a run whose summary differs from the series, a
/// legacy document and an LB code (`EVIDENCE_MISMATCH`, exit 3, nothing
/// written). The evidence path goes through the input path rules.
#[test]
fn import_with_evidence_checks_hash_and_recompute() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    let run = out.join("run.json");
    let ev = out.join("evidence.json");
    let ok = tk::mkdir(t.path(), "ok");
    let mut fs = CountingFs::default();
    import_with_evidence(&run, Some(&ev), &ok, &mut ctx(&[], &n, &mut fs)).unwrap();
    assert_eq!(names(&ok), ["report.html"]);
    let mismatch = |run: &Path, ev: &Path, name: &str| {
        let o = tk::mkdir(t.path(), name);
        let mut fs = CountingFs::default();
        let err = import_with_evidence(run, Some(ev), &o, &mut ctx(&[], &n, &mut fs)).unwrap_err();
        assert_eq!(err, Fail::Import("EVIDENCE_MISMATCH".into()), "{name}");
        assert_eq!(err.exit_code(), 3);
        assert!(names(&o).is_empty(), "{name}");
    };
    // An edited evidence file (one window's fps).
    let text = std::fs::read_to_string(&ev).unwrap();
    let edited = tk::put(t.path(), "edited.json", text.replacen("\"fps\":50.0", "\"fps\":50.5", 1));
    assert_ne!(std::fs::read(&edited).unwrap(), text.as_bytes());
    mismatch(&run, &edited, "o-edited");
    // A run.json whose summary differs from the series (hash re-pointed so
    // only the recompute can catch it).
    let mut d: RunDoc2 = serde_json::from_slice(&std::fs::read(&run).unwrap()).unwrap();
    let edited_doc = {
        let mut e: mbench_core::run2::EvidenceDoc = serde_json::from_str(&text).unwrap();
        e.launches[0].windows[0].fps = 60.0;
        serde_json::to_vec(&e).unwrap()
    };
    let e2 = tk::put(t.path(), "e2.json", &edited_doc);
    d.evidence_ref = mbench_core::run2::Opt::Present(mbench_core::run2::EvidenceRef { file_sha256: mbench_report::evidence::sha256_hex(&edited_doc), nonce_chain_digest: mbench_core::run2::AbsentOnly::Absent });
    let r2 = tk::put(t.path(), "r2.json", serde_json::to_vec_pretty(&d).unwrap());
    mismatch(&r2, &e2, "o-summary");
    // Legacy documents and share codes have no evidence to check.
    let legacy = tk::put(t.path(), "legacy.json", golden("v1-run-single4.json"));
    mismatch(&legacy, &ev, "o-legacy");
    mismatch(&out.join("share.txt"), &ev, "o-code");
    // A relative evidence path is rejected by the path rules before any open.
    let o = tk::mkdir(t.path(), "o-rel");
    let mut fs = CountingFs::default();
    let err = import_with_evidence(&run, Some(Path::new("evidence.json")), &o, &mut ctx(&[], &n, &mut fs)).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert!(names(&o).is_empty());
}

/// V1-7a repair (verifier F1, SECV17-4): a partial edit to run.json's
/// comparison, gates, verdict or arm statistics (evidence and its hash
/// unchanged) is `EVIDENCE_MISMATCH`, nothing written. The run is 2+2 A/B
/// launches in one block, so it has a comparison and LAUNCHES_BELOW_MIN.
#[test]
fn import_with_evidence_recomputes_comparison_gates_and_verdict() {
    use mbench_stats::{Claim, Code, Finite, Reason, Verdict};
    let t = tk::temp();
    let out = tk::mkdir(t.path(), "out");
    let ls: Vec<_> = (0..4).map(|i| launch_json(&format!("a{i}"), if i < 2 { "A" } else { "B" }, 1, &doc(50.0 + i as f64), "off")).collect();
    let inp = write_input(t.path(), "in.json", serde_json::Value::Array(ls), serde_json::json!({}));
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    let ev = out.join("evidence.json");
    let base: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    assert_eq!(base.comparisons.len(), 1);
    assert!(base.reasons.iter().any(|r| r.code == Code::LaunchesBelowMin));
    let f = |v: f64| Finite::new(v).unwrap();
    let run_check = |name: &str, d: &RunDoc2, want_ok: bool| {
        d.validate().unwrap_or_else(|e| panic!("{name}: the edit must stay a valid document ({})", e.0));
        let r = tk::put(t.path(), &format!("{name}.json"), serde_json::to_vec_pretty(d).unwrap());
        let o = tk::mkdir(t.path(), &format!("o-{name}"));
        let mut fs = CountingFs::default();
        let res = import_with_evidence(&r, Some(&ev), &o, &mut ctx(&[], &n, &mut fs));
        if want_ok {
            res.unwrap_or_else(|e| panic!("{name}: {}", e.message()));
        } else {
            let err = res.unwrap_err();
            assert_eq!(err, Fail::Import("EVIDENCE_MISMATCH".into()), "{name}");
            assert_eq!(err.exit_code(), 3);
            assert!(names(&o).is_empty(), "{name}");
        }
    };
    run_check("control", &base, true);
    // The verifier's claim forgery: effect 25 %, CI [20, 30], MDE 1, B_FASTER.
    let mut d = base.clone();
    let c = &mut d.comparisons[0];
    (c.effect_pct, c.ci95_pct, c.mde_pct, c.claim) = (Some(f(25.0)), Some([f(20.0), f(30.0)]), Some(f(1.0)), Claim::BFaster);
    run_check("claim-forge", &d, false);
    // The claim alone (numbers kept).
    let mut d = base.clone();
    d.comparisons[0].claim = if d.comparisons[0].claim == Claim::NoDifference { Claim::BFaster } else { Claim::NoDifference };
    run_check("claim-only", &d, false);
    // The effect alone.
    let mut d = base.clone();
    d.comparisons[0].effect_pct = d.comparisons[0].effect_pct.map(|e| f(e.get() + 0.001));
    run_check("effect-only", &d, false);
    // The comparison removed.
    let mut d = base.clone();
    d.comparisons.clear();
    run_check("cmp-removed", &d, false);
    // The verifier's gate drop: LAUNCHES_BELOW_MIN out of the reasons and every scene's gates.
    let mut d = base.clone();
    d.reasons.retain(|r| r.code != Code::LaunchesBelowMin);
    for s in &mut d.scenes {
        s.gates.retain(|r| r.code != Code::LaunchesBelowMin);
    }
    run_check("gate-drop", &d, false);
    // Every P reason dropped, verdicts relabelled CERTIFIED (ladder-consistent).
    let mut d = base.clone();
    d.reasons.retain(|r| r.sev != mbench_stats::Sev::P);
    d.verdict = Verdict::Certified;
    for s in &mut d.scenes {
        s.gates.retain(|r| r.sev != mbench_stats::Sev::P);
        s.verdict = Verdict::Certified;
    }
    for l in &mut d.launches {
        l.gates.retain(|r| r.sev != mbench_stats::Sev::P);
    }
    run_check("certified", &d, false);
    // An arm's CI and CV.
    let mut d = base.clone();
    d.scenes[0].rfps[0].ci95 = None;
    run_check("arm-ci", &d, false);
    let mut d = base.clone();
    d.scenes[0].rfps[0].cv_pct = Some(f(0.0));
    run_check("arm-cv", &d, false);
    // Arm counts, a per-launch arm swap and a launch moved to the other block.
    let mut d = base.clone();
    d.arms[0].measured += 4;
    d.arms[0].warmup = 0;
    run_check("arm-count", &d, false);
    let mut d = base.clone();
    d.launches[3].block = 2;
    run_check("block", &d, false);
    // A launch WINDOWS_OVERLAP gate the series does not show.
    let mut d = base.clone();
    let wo = Reason { code: Code::WindowsOverlap, sev: mbench_stats::Sev::H };
    d.launches[0].gates.push(wo);
    d.launches[0].gates.sort();
    run_check("overlap-added", &d, false);
    // A code the evidence cannot reproduce (CAPPED) added to the gates while
    // the claim stays: CAPPED suppresses the claim, so this is inconsistent.
    let capped = Reason { code: Code::Capped, sev: mbench_stats::Sev::I };
    let add_capped = |d: &mut RunDoc2| {
        for s in &mut d.scenes {
            s.gates.push(capped);
            s.gates.sort();
        }
        d.reasons.push(capped);
        d.reasons.sort();
    };
    let mut d = base.clone();
    add_capped(&mut d);
    if d.comparisons[0].claim != Claim::NotCompared {
        run_check("capped-claim-kept", &d, false);
    }
    // The documented limit: the same code stated consistently (claim NOT_COMPARED) passes.
    d.comparisons[0].claim = Claim::NotCompared;
    run_check("capped-consistent", &d, true);
}

#[test]
fn range_parsing() {
    assert_eq!(parse_range("600..900"), Some((600_000, 900_000)));
    assert_eq!(parse_range("0.5..1.25"), Some((500, 1250)));
    for bad in ["900..600", "5..5", "-1..3", "a..b", "1-2", "0..172801", "NaN..3"] {
        assert_eq!(parse_range(bad), None, "{bad}");
    }
}

/// `--range` replaces the scene list with one controlled scene `range`.
#[test]
fn range_scene() {
    let t = tk::temp();
    let (inp, out) = setup_run(t.path());
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, parse_range("10..50"), &mut ctx(&[], &n, &mut fs)).unwrap();
    let d: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    assert_eq!(d.scenes.len(), 1);
    assert_eq!(d.scenes[0].sid.as_str(), "range");
    let r = d.scenes[0].range.as_ref().unwrap();
    assert_eq!((r.t_start_ms, r.t_end_ms), (10_000, 50_000));
}

/// S3 repair (verifier finding 1), end to end: valid inputs whose model is
/// degenerate (arm confounded with block) or whose windows are duplicated
/// (coverage 2.0) write a report with the typed gate, and both run.json and
/// the share code import back.
#[test]
fn degenerate_inputs_write_a_report_with_the_gate() {
    let n = needles();
    let mut dup = doc(50.0);
    dup.windows = dup.windows.iter().flat_map(|w| [w.clone(), mbench_core::MeterWindow { seq: w.seq + 1000, ..w.clone() }]).collect();
    let cases = [
        ("confounded", serde_json::json!([launch_json("a1", "A", 1, &doc(50.0), "off"), launch_json("b1", "B", 2, &doc(52.0), "off")]), "DESIGN_SINGULAR"),
        ("dup", serde_json::json!([launch_json("a1", "A", 1, &dup, "off")]), "WINDOWS_OVERLAP"),
    ];
    for (name, launches, gate) in cases {
        let t = tk::temp();
        let out = tk::mkdir(t.path(), "out");
        let inp = write_input(t.path(), "in.json", launches, serde_json::json!({}));
        let mut fs = CountingFs::default();
        let o = report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap_or_else(|e| panic!("{name}: {}", e.message()));
        assert!(o.reasons.iter().any(|r| r == gate), "{name}: {:?}", o.reasons);
        assert_eq!(o.verdict, mbench_stats::Verdict::Invalid, "{name}");
        assert_eq!(names(&out), FILES, "{name}");
        for f in ["run.json", "share.txt"] {
            let out2 = tk::mkdir(t.path(), &format!("imp-{f}"));
            let mut fs = CountingFs::default();
            let o = import(&out.join(f), &out2, &mut ctx(&[], &n, &mut fs)).unwrap_or_else(|e| panic!("{name} {f}: {}", e.message()));
            assert_eq!(o.verdict, mbench_stats::Verdict::Invalid);
        }
    }
}

/// Carry-over 1 (P4): a NO_DIFFERENCE claim without effect, CI and MDE is
/// rejected on run.json import and on share-code import (exit 3); the same
/// documents with NOT_COMPARED are accepted. Kept for a v1 document and an
/// LB1 code (legacy paths); the v2/LB2 copy runs the same table.
#[test]
fn no_difference_without_numbers_is_rejected() {
    use mbench_report::share::{encode, encode_v1, from_run2, from_run_v1, ShareDoc, ShareDoc2};
    let t = tk::temp();
    let n = needles();
    let rows = [(50.0, Arm::A, 1), (51.5, Arm::B, 1), (52.0, Arm::B, 1), (50.5, Arm::A, 1), (49.5, Arm::A, 2), (51.0, Arm::B, 2), (51.5, Arm::B, 2), (50.0, Arm::A, 2)];
    let ls = rows.iter().enumerate().map(|(i, (f, a, b))| launch(&format!("l{i}"), *a, *b, doc(*f), mbench_report::run::FgConf::Off, false)).collect();
    let run_doc = eval(&input(ls)).doc;
    let run2 = local2(&run_doc);
    let base_run = serde_json::to_value(&run_doc).unwrap();
    let base_share = serde_json::to_value(from_run_v1(&run_doc)).unwrap();
    let base_run2 = serde_json::to_value(&run2).unwrap();
    let base_share2 = serde_json::to_value(from_run2(&run2, false)).unwrap();
    assert!(!base_run["comparisons"].as_array().unwrap().is_empty());
    let forged = [(1, 1, -1, None, None), (2, 2, -1, None, None), (3, 2, 0, Some(1.0), Some(2.0))];
    for (i, (cn, blocks, df, effect, mde)) in forged.into_iter().enumerate() {
        for claim in ["NO_DIFFERENCE", "NOT_COMPARED"] {
            let forge = |v: &serde_json::Value| {
                let mut v = v.clone();
                let c = &mut v["comparisons"][0];
                c["n"] = cn.into();
                c["blocks"] = blocks.into();
                c["df"] = df.into();
                c["effect_pct"] = effect.map_or(serde_json::Value::Null, Into::into);
                c["mde_pct"] = mde.map_or(serde_json::Value::Null, Into::into);
                c["ci95_pct"] = serde_json::Value::Null;
                c["claim"] = claim.into();
                v
            };
            let bad = claim == "NO_DIFFERENCE";
            let rd: RunDoc = serde_json::from_value(forge(&base_run)).unwrap();
            let sd: ShareDoc = serde_json::from_value(forge(&base_share)).unwrap();
            let rd2: RunDoc2 = serde_json::from_value(forge(&base_run2)).unwrap();
            let sd2: ShareDoc2 = serde_json::from_value(forge(&base_share2)).unwrap();
            assert_eq!(rd.validate().is_err(), bad, "run case {i} {claim}");
            assert_eq!(sd.validate().is_err(), bad, "share case {i} {claim}");
            assert_eq!(rd2.validate().is_err(), bad, "run2 case {i} {claim}");
            assert_eq!(sd2.validate().is_err(), bad, "share2 case {i} {claim}");
            let rp = tk::put(t.path(), &format!("r{i}{claim}.json"), serde_json::to_vec(&rd).unwrap());
            let sp = tk::put(t.path(), &format!("s{i}{claim}.txt"), encode_v1(&sd).unwrap().as_str());
            let rp2 = tk::put(t.path(), &format!("r2{i}{claim}.json"), serde_json::to_vec(&rd2).unwrap());
            let sp2 = tk::put(t.path(), &format!("s2{i}{claim}.txt"), encode(&sd2).unwrap().as_str());
            for p in [rp, sp, rp2, sp2] {
                let o = tk::mkdir(t.path(), &format!("o{i}{claim}{}", p.file_name().unwrap().to_string_lossy()));
                let mut fs = CountingFs::default();
                let r = import(&p, &o, &mut ctx(&[], &n, &mut fs));
                if bad {
                    assert_eq!(r.unwrap_err().exit_code(), 3, "case {i} {p:?}");
                    assert!(names(&o).is_empty());
                } else {
                    r.unwrap_or_else(|e| panic!("control {i} {p:?}: {}", e.message()));
                }
            }
        }
    }
}

/// V1-7 A3 (report side): a user name, computer name, profile path, SID and
/// short path planted in every string field of the run input and of the
/// detect setup it names are refused, or absent from every output (run.json,
/// evidence.json, report.html, the LB2 code and its decoded JSON).
#[test]
fn a3_needle_plants_in_run_input_and_setup() {
    let t = tk::temp();
    let mut n = needles();
    n.add(mbench_core::NeedleKind::ComputerName, "TESTPC-7731");
    n.add(mbench_core::NeedleKind::UserProfile, "C:\\Users\\SomeTestUser");
    n.add(mbench_core::NeedleKind::UserSid, "S-1-5-21-1111111111-2222222222-3333333333-1001");
    n.add(mbench_core::NeedleKind::ShortPath, "C:\\Users\\SOMETE~1");
    let plants = [
        ("SomeTestUser", "sometestuser"),
        ("TESTPC-7731", "testpc-7731"),
        ("C:\\Users\\SomeTestUser", "sometestuser"),
        ("S-1-5-21-1111111111-2222222222-3333333333-1001", "3333333333"),
        ("C:\\Users\\SOMETE~1", "somete~1"),
    ];
    let ls: Vec<_> = (0..2).map(|i| launch_json(&format!("l{i}"), "A", 1, &doc(50.0 + i as f64), "off")).collect();
    let base_in = serde_json::json!({"schema": "mbench-runinput/1", "launches": ls});
    let base_setup = detect_json();
    let mut in_paths = Vec::new();
    collect(&base_in, &mut vec![], &mut in_paths);
    let mut setup_paths = Vec::new();
    collect(&base_setup, &mut vec![], &mut setup_paths);
    assert!(in_paths.len() > 10 && setup_paths.len() > 40);
    let set = |v: &mut serde_json::Value, p: &[String], x: &str| *p.iter().fold(v, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] }) = serde_json::json!(x);
    let mut runs = 0;
    for (which, paths) in [("in", &in_paths), ("setup", &setup_paths)] {
        for (i, p) in paths.iter().enumerate() {
            for (j, (plant, needle)) in plants.iter().enumerate() {
                let tag = format!("{which}{i}-{j}");
                let mut setup = base_setup.clone();
                let mut inp = base_in.clone();
                if which == "in" {
                    set(&mut inp, p, plant);
                } else {
                    set(&mut setup, p, plant);
                }
                let sp = tk::put(t.path(), &format!("{tag}.setup.json"), serde_json::to_vec(&setup).unwrap());
                inp["setup"] = serde_json::json!(sp.to_str().unwrap());
                let ip = tk::put(t.path(), &format!("{tag}.in.json"), serde_json::to_vec(&inp).unwrap());
                let out = tk::mkdir(t.path(), &format!("o{tag}"));
                let mut fs = CountingFs::default();
                runs += 1;
                match report(&ip, &out, None, &mut ctx(&[], &n, &mut fs)) {
                    Err(_) => assert!(names(&out).is_empty(), "{tag}: refused but wrote"),
                    Ok(_) => {
                        for f in names(&out) {
                            let b = std::fs::read(out.join(&f)).unwrap();
                            assert!(!String::from_utf8_lossy(&b).to_lowercase().contains(needle), "{tag}: {needle} in {f}");
                        }
                        let code = std::fs::read_to_string(out.join("share.txt")).unwrap();
                        let Ok(mbench_report::share::Decoded::V2(d, _)) = mbench_report::share::decode(&code) else { panic!("{tag}: LB2") };
                        assert!(!serde_json::to_string(&d).unwrap().to_lowercase().contains(needle), "{tag}: in the decoded share JSON");
                    }
                }
            }
        }
    }
    assert!(runs > 250);
}
