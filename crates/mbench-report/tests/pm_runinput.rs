// SPDX-License-Identifier: GPL-3.0-or-later
//! S5c §8 run-input hook: S5-23 (as R1-5), the SEC5-4 checks and R5-A2.
//!
//! Capture summaries are built by ingesting the committed synthetic fixtures
//! (`crates/mbench-presentmon/fixtures/pm/*.csv`) with the R1-4 QPC frequency;
//! the `Measured` cases inject provenance `MbenchCapture { PM_SHA256 }`, as
//! S5-23 allows. Temp files go through mbench-testkit only (SR11).

mod common;
use common::*;
use mbench_core::pm::{PmProvenance, PmSummary};
use mbench_core::{MeterWindow, SafeHex, SafeToken, WindowsDoc};
use mbench_presentmon::pin::{hex, PM_SHA256};
use mbench_presentmon::{ingest_file, IngestReq, QpcFreq};
use mbench_report::cli::{report, Ctx};
use mbench_report::evaluate::{evaluate, EvalOpts};
use mbench_report::run::RunDoc2;
use mbench_report::runinput::{load, InputErr, RunInput, PM_SUMMARY_CAP};
use mbench_stats::{ladder, Code, Reason, Sev};
use mbench_testkit as tk;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("mbench-presentmon").join("fixtures").join("pm").join(name)
}

/// Ingest a fixture; `pinned` injects the mbench provenance with `PM_SHA256`;
/// `launch` binds the summary to that run-input launch id (R6-2).
fn summary(name: &str, pinned: bool, launch: Option<&str>) -> PmSummary {
    let provenance = if pinned { PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&hex(&PM_SHA256)).unwrap() } } else { PmProvenance::External };
    let launch_id = launch.map(|l| SafeToken::new(l).unwrap());
    let req = IngestReq { provenance, pinned_header: None, pid: None, qpc: QpcFreq { hz: 6_000_000, assumed: false }, launch_id };
    ingest_file(&fixture(name), &req).unwrap().summary
}

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Write `bytes` as a summary file; returns `(path, sha256)`.
fn put_summary(dir: &Path, name: &str, bytes: &[u8]) -> (String, String) {
    let p = tk::put(dir, name, bytes);
    (p.to_str().unwrap().to_string(), sha_hex(bytes))
}

fn summary_bytes(s: &PmSummary) -> Vec<u8> {
    serde_json::to_vec_pretty(s).unwrap()
}

/// R1-5: 12 contiguous 5 s windows with no frame count, so `whole_range`
/// gives `None` and the launch's rendered fps is unavailable.
fn doc_no_count() -> WindowsDoc {
    let ws: Vec<MeterWindow> = windows(12, 30.0).into_iter().map(|mut w| {
        w.n_frames = None;
        w
    }).collect();
    doc_with(ws, vec![], vec![])
}

/// A launch JSON value with an optional `presentmon` and `pm_capture`.
fn launch_pm(id: &str, d: &WindowsDoc, fg: &str, presentmon: Option<bool>, cap: Option<(&str, &str)>) -> serde_json::Value {
    let mut v = serde_json::json!({"id": id, "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": d}, "fg_configured": fg});
    if let Some(p) = presentmon {
        v["presentmon"] = serde_json::json!(p);
    }
    if let Some((path, sha)) = cap {
        v["pm_capture"] = serde_json::json!({"path": path, "sha256": sha});
    }
    v
}

fn load_one(t: &Path, launch: serde_json::Value) -> Result<RunInput, InputErr> {
    let p = write_input(t, "in.json", serde_json::json!([launch]), serde_json::json!({}));
    load(&std::fs::read(p).unwrap(), &mut CountingFs::default())
}

fn gates(inp: &RunInput) -> Vec<Reason> {
    eval(inp).doc.launches[0].gates.clone()
}

fn has(g: &[Reason], c: Code) -> bool {
    g.iter().any(|r| r.code == c)
}

/// S5-23 / R1-5: the valid XeFG capture (S5-15 summary, `app_fps = 30`) on an
/// FG-on launch: rendered fps 30 → `Measured`, `FG_UNMEASURED` absent; 50 →
/// `FG_UNMEASURED` + `PM_LAUNCH_MISMATCH`; `None` → `FG_UNMEASURED` +
/// `PM_LAUNCH_FPS_UNAVAILABLE`.
#[test]
fn s5_23_xefg_capture_cases() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "summary.json", &summary_bytes(&summary("xefg2x.csv", true, Some("a"))));
    let cap = Some((p.as_str(), sha.as_str()));

    let inp = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, cap)).unwrap();
    assert!(inp.launches[0].presentmon);
    assert_eq!(inp.launches[0].pm_reason, None);
    let g = gates(&inp);
    assert!(!has(&g, Code::FgUnmeasured), "{g:?}");
    assert!(g.iter().all(|r| !r.code.as_str().starts_with("PM_")), "{g:?}");

    // `presentmon: true` with a capture is allowed; the value is still computed.
    let inp = load_one(t.path(), launch_pm("a", &doc(50.0), "on", Some(true), cap)).unwrap();
    assert!(!inp.launches[0].presentmon, "computed, not copied");
    assert_eq!(inp.launches[0].pm_reason, Some(Code::PmLaunchMismatch));
    let g = gates(&inp);
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmLaunchMismatch), "{g:?}");

    let inp = load_one(t.path(), launch_pm("a", &doc_no_count(), "on", None, cap)).unwrap();
    assert_eq!(inp.launches[0].pm_reason, Some(Code::PmLaunchFpsUnavailable));
    let g = gates(&inp);
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmLaunchFpsUnavailable), "{g:?}");
}

/// S5-23: the FG-off capture (S5-17, `app_fps = 60`) on an FG-on launch whose
/// rendered fps matches → `FG_UNMEASURED` + `PM_FG_NOT_TYPED`; on an FG-off
/// launch → `Measured` (no `FG_UNMEASURED`).
#[test]
fn s5_23_fg_off_capture() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "summary.json", &summary_bytes(&summary("fgoff.csv", true, Some("a"))));
    let cap = Some((p.as_str(), sha.as_str()));
    let g = gates(&load_one(t.path(), launch_pm("a", &doc(60.0), "on", None, cap)).unwrap());
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmFgNotTyped), "{g:?}");
    let inp = load_one(t.path(), launch_pm("a", &doc(60.0), "off", None, cap)).unwrap();
    assert!(inp.launches[0].presentmon);
    assert!(!has(&gates(&inp), Code::FgUnmeasured));
}

/// S5-23 / §8: `presentmon: true` without `pm_capture` → `RUNINPUT_PM_UNBACKED`
/// (exit 3); `presentmon: false` with one → `RUNINPUT_PM_CONFLICT`; a wrong
/// `sha256` → `RUNINPUT_PM_HASH`; `presentmon` omitted parses and gives
/// `FG_UNMEASURED` with no PM reason.
#[test]
fn s5_23_refusals_and_omitted() {
    let t = tk::temp();
    let b = summary_bytes(&summary("xefg2x.csv", true, Some("a")));
    let (p, sha) = put_summary(t.path(), "summary.json", &b);
    let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", Some(true), None)).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("RUNINPUT_PM_UNBACKED", 3));
    let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", Some(false), Some((&p, &sha)))).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("RUNINPUT_PM_CONFLICT", 3));
    let wrong = sha_hex(b"something else");
    let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &wrong)))).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("RUNINPUT_PM_HASH", 3));
    let inp = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, None)).unwrap();
    assert!(!inp.launches[0].presentmon);
    assert_eq!(inp.launches[0].pm_reason, None);
    let g = gates(&inp);
    assert!(has(&g, Code::FgUnmeasured));
    assert!(g.iter().all(|r| !r.code.as_str().starts_with("PM_")));
    // An uppercase digest is not a SafeHex: refused at parse time.
    let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha.to_uppercase())))).unwrap_err();
    assert_eq!(e.code(), "INPUT_JSON");
}

/// SEC5-4: an `External` summary on an FG-on launch with matching rendered
/// fps → `FG_UNMEASURED` + `PM_EXTERNAL_CAPTURE`; a summary whose
/// `exe_sha256` is not `PM_SHA256` gives the same.
#[test]
fn sec5_4_external_capture() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "ext.json", &summary_bytes(&summary("xefg2x.csv", false, Some("a"))));
    let g = gates(&load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap());
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmExternalCapture), "{g:?}");
    let mut s = summary("xefg2x.csv", true, Some("a"));
    s.provenance = PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&"0".repeat(64)).unwrap() };
    let (p, sha) = put_summary(t.path(), "other.json", &summary_bytes(&s));
    let g = gates(&load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap());
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmExternalCapture), "{g:?}");
}

/// SEC5-4: edited summaries (sha256 in the run input updated) fail the
/// invariants → `RUNINPUT_PM_INCONSISTENT` (exit 3), never `Measured`. A NaN
/// cannot be written in JSON: the token is a parse error.
#[test]
fn sec5_4_edited_summaries() {
    let t = tk::temp();
    let base = serde_json::to_value(summary("xefg2x.csv", true, Some("a"))).unwrap();
    let edits: Vec<(&str, serde_json::Value)> = vec![
        ("app_fps", serde_json::json!(30.5)),
        ("app_fps", serde_json::Value::Null),
        ("duration_ms", serde_json::json!(0.0)),
        ("displayed_fps", serde_json::json!(1e308)),
        ("n_intel_xefg", serde_json::json!(0)),
        ("n_unknown", serde_json::json!(u64::MAX)),
        ("pm_version", serde_json::json!("2.6.0")),
    ];
    for (i, (k, v)) in edits.into_iter().enumerate() {
        let mut j = base.clone();
        j[k] = v.clone();
        let (p, sha) = put_summary(t.path(), &format!("e{i}.json"), &serde_json::to_vec(&j).unwrap());
        let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap_err();
        assert_eq!((e.code().as_str(), e.exit_code()), ("RUNINPUT_PM_INCONSISTENT", 3), "{k} = {v}");
    }
    let text = String::from_utf8(summary_bytes(&summary("xefg2x.csv", true, Some("a")))).unwrap();
    let nan = text.replacen("\"duration_ms\": 12000.0", "\"duration_ms\": NaN", 1);
    assert_ne!(nan, text);
    let (p, sha) = put_summary(t.path(), "nan.json", nan.as_bytes());
    assert_eq!(load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap_err().code(), "INPUT_JSON");
    // A capture.json (summary + private series) is not a summary file.
    let cap = serde_json::json!({"summary": base, "private": {"series": {"frames": [], "rendered_ms": [], "displayed_ms": []}}});
    let (p, sha) = put_summary(t.path(), "capture.json", &serde_json::to_vec(&cap).unwrap());
    assert_eq!(load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap_err().code(), "INPUT_JSON");
}

/// Pad a summary bound to `launch` with trailing whitespace (still valid
/// JSON) to `len` bytes.
fn padded(len: usize, launch: &str) -> Vec<u8> {
    let mut b = summary_bytes(&summary("xefg2x.csv", true, Some(launch)));
    assert!(b.len() < len);
    b.resize(len, b' ');
    b
}

/// SEC5-4: a 65 KiB summary → `RUNINPUT_PM_TOO_LARGE`; 64 launches each
/// referencing a 64 KiB summary (exactly 4 MiB) load; 65 (over 4 MiB) →
/// `RUNINPUT_PM_TOO_LARGE`. R6-A2 exception: the shared summary is bound to
/// `l0`, so only `l0` is `presentmon`; every other launch gets
/// `PM_LAUNCH_MISMATCH`.
#[test]
fn sec5_4_size_caps() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "big.json", &padded(65 * 1024, "a"));
    let e = load_one(t.path(), launch_pm("a", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("RUNINPUT_PM_TOO_LARGE", 3));

    let (p, sha) = put_summary(t.path(), "cap.json", &padded(PM_SUMMARY_CAP as usize, "l0"));
    let d = doc(30.0);
    let many = |n: usize| -> serde_json::Value { serde_json::Value::Array((0..n).map(|i| launch_pm(&format!("l{i}"), &d, "on", None, Some((&p, &sha)))).collect()) };
    let f = write_input(t.path(), "in64.json", many(64), serde_json::json!({}));
    let inp = load(&std::fs::read(f).unwrap(), &mut CountingFs::default()).unwrap();
    assert_eq!(inp.launches.len(), 64, "4 MiB exactly is within the budget");
    for l in &inp.launches {
        if l.id.as_str() == "l0" {
            assert!(l.presentmon && l.pm_reason.is_none(), "l0");
        } else {
            assert!(!l.presentmon, "{}", l.id.as_str());
            assert_eq!(l.pm_reason, Some(Code::PmLaunchMismatch), "{}", l.id.as_str());
        }
    }
    let f = write_input(t.path(), "in65.json", many(65), serde_json::json!({}));
    let e = load(&std::fs::read(f).unwrap(), &mut CountingFs::default()).unwrap_err();
    assert_eq!(e.code(), "RUNINPUT_PM_TOO_LARGE");
}

/// R5-A2: with the rendered-fps-50 launch, that launch's gates in `run.json`
/// are exactly `[S FG_UNMEASURED, I PM_LAUNCH_MISMATCH]` in banner order, and
/// the run verdict equals the verdict of the same input with the PM reason
/// removed.
#[test]
fn r5_a2_run_json_gates_and_verdict() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "summary.json", &summary_bytes(&summary("xefg2x.csv", true, Some("a1"))));
    let ls = serde_json::json!([
        launch_pm("a1", &doc(50.0), "on", None, Some((&p, &sha))),
        launch_pm("a2", &doc(51.0), "on", None, None),
        launch_pm("a3", &doc(52.0), "on", None, None),
    ]);
    let inp_path = write_input(t.path(), "in.json", ls, serde_json::json!({}));
    let out = tk::mkdir(t.path(), "out");
    let n = needles();
    let mut fs = CountingFs::default();
    let roots: Vec<PathBuf> = vec![];
    report(&inp_path, &out, None, &mut Ctx { roots: &roots, needles: &n, fs: &mut fs, opts: EvalOpts::default(), view_hook: None }).unwrap();
    // V1-7a (PV17a-2): run.json as written by `report` is `mbench-run/2`.
    let run: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    run.validate().unwrap();
    let a1 = run.launches.iter().find(|l| l.id.as_str() == "a1").unwrap();
    assert_eq!(a1.gates, [Reason { sev: Sev::S, code: Code::FgUnmeasured }, Reason { sev: Sev::I, code: Code::PmLaunchMismatch }]);
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    let g = j["launches"].as_array().unwrap().iter().find(|l| l["id"] == "a1").unwrap()["gates"].clone();
    assert_eq!(g, serde_json::json!([{"sev": "S", "code": "FG_UNMEASURED"}, {"sev": "I", "code": "PM_LAUNCH_MISMATCH"}]));

    let mut inp = load(&std::fs::read(&inp_path).unwrap(), &mut CountingFs::default()).unwrap();
    let with = evaluate(&inp, None, EvalOpts::default()).doc;
    assert_eq!(with.verdict, run.verdict);
    inp.launches[0].pm_reason = None;
    let without = evaluate(&inp, None, EvalOpts::default()).doc;
    assert_eq!(with.verdict, without.verdict, "a PM reason never changes the verdict");
    assert_eq!(ladder(&with.reasons), ladder(&without.reasons));
}

/// The evaluated gates of launch `id`.
fn gates_of(inp: &RunInput, id: &str) -> Vec<Reason> {
    eval(inp).doc.launches.iter().find(|l| l.id.as_str() == id).unwrap().gates.clone()
}

fn mismatch() -> [Reason; 2] {
    [Reason { sev: Sev::S, code: Code::FgUnmeasured }, Reason { sev: Sev::I, code: Code::PmLaunchMismatch }]
}

/// Load a run input of FG-on launches at rendered fps 30, all naming `(p, sha)`.
fn load_ids(t: &Path, name: &str, ids: &[&str], p: &str, sha: &str) -> RunInput {
    let d = doc(30.0);
    let ls = serde_json::Value::Array(ids.iter().map(|id| launch_pm(id, &d, "on", None, Some((p, sha)))).collect());
    let f = write_input(t, name, ls, serde_json::json!({}));
    load(&std::fs::read(f).unwrap(), &mut CountingFs::default()).unwrap()
}

/// `m2`'s outcome in R6-A2: not `presentmon`, `PM_LAUNCH_MISMATCH`, and gates
/// exactly `[S FG_UNMEASURED, I PM_LAUNCH_MISMATCH]`.
fn assert_unbound(inp: &RunInput, id: &str) {
    let l = inp.launches.iter().find(|l| l.id.as_str() == id).unwrap();
    assert!(!l.presentmon, "{id}");
    assert_eq!(l.pm_reason, Some(Code::PmLaunchMismatch), "{id}");
    assert_eq!(gates_of(inp, id), mismatch(), "{id}");
}

/// R6-A2: one pinned XeFG summary bound to `m1`, referenced by FG-on launches
/// `m1` and `m2` (same rendered fps 30): `load` succeeds, `m1` is measured,
/// `m2` is not. The same summary on `m2` alone, and a summary without
/// `launch_id` on `m1`, give `m2`'s result.
#[test]
fn r6_a2_one_summary_clears_one_launch() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "m1.json", &summary_bytes(&summary("xefg2x.csv", true, Some("m1"))));
    let inp = load_ids(t.path(), "both.json", &["m1", "m2"], &p, &sha);
    let m1 = inp.launches.iter().find(|l| l.id.as_str() == "m1").unwrap();
    assert!(m1.presentmon);
    assert_eq!(m1.pm_reason, None);
    assert!(!has(&gates_of(&inp, "m1"), Code::FgUnmeasured), "{:?}", gates_of(&inp, "m1"));
    assert_unbound(&inp, "m2");

    assert_unbound(&load_ids(t.path(), "m2.json", &["m2"], &p, &sha), "m2");

    let (p, sha) = put_summary(t.path(), "unbound.json", &summary_bytes(&summary("xefg2x.csv", true, None)));
    assert_unbound(&load_ids(t.path(), "unbound-in.json", &["m1"], &p, &sha), "m1");
}

/// The S5-15 summary with `n` XeFG rows, every dependent count and rate
/// recomputed so that `check_invariants` holds; bound to `m1`.
fn xefg_with(n: u64) -> PmSummary {
    let mut s = summary("xefg2x.csv", true, Some("m1"));
    let delta = s.n_intel_xefg - n;
    s.n_intel_xefg = n;
    s.n_rows -= delta;
    s.n_displayed -= delta;
    s.n_disp_intervals -= delta;
    s.displayed_fps = Some(1000.0 * s.n_disp_intervals as f64 / s.duration_ms);
    assert_eq!(s.check_invariants(), Ok(()), "{n}");
    s
}

/// R6-A2: `MIN_FG_ROWS` at the run-input level: 120 XeFG rows clear an FG-on
/// launch; 119 give `FG_UNMEASURED` + `PM_FG_NOT_TYPED`.
#[test]
fn r6_a2_threshold_at_run_input() {
    let t = tk::temp();
    let (p, sha) = put_summary(t.path(), "120.json", &summary_bytes(&xefg_with(120)));
    let inp = load_ids(t.path(), "in120.json", &["m1"], &p, &sha);
    assert!(inp.launches[0].presentmon);
    assert!(!has(&gates(&inp), Code::FgUnmeasured), "{:?}", gates(&inp));
    let (p, sha) = put_summary(t.path(), "119.json", &summary_bytes(&xefg_with(119)));
    let inp = load_ids(t.path(), "in119.json", &["m1"], &p, &sha);
    assert!(!inp.launches[0].presentmon);
    assert_eq!(inp.launches[0].pm_reason, Some(Code::PmFgNotTyped));
    let g = gates(&inp);
    assert!(has(&g, Code::FgUnmeasured) && has(&g, Code::PmFgNotTyped), "{g:?}");
}

/// R6-A4 at the run-input level: an unbound xefg2x summary writes the S5c key
/// list (no `launch_id`); `"a b"`, `5` or a repeated `launch_id` key →
/// `INPUT_JSON` (exit 3); `"launch_id": null` on `m1` gives `m2`'s R6-A2 result.
#[test]
fn r6_a4_launch_id_in_run_input() {
    let unbound = String::from_utf8(summary_bytes(&summary("xefg2x.csv", true, None))).unwrap();
    let keys: Vec<&str> = unbound.lines().filter_map(|l| l.strip_prefix("  \"")).filter(|l| !l.starts_with(' ')).map(|l| l.split('"').next().unwrap()).collect();
    assert_eq!(
        keys,
        [
            "schema", "pm_version", "provenance", "time_unit", "frame_type_tracked", "duration_ms", "n_rows", "n_unparsed", "n_other_pid", "n_other_swapchain", "n_application", "n_intel_xefg",
            "n_amd_afmf", "n_amd_fsr_fg", "n_unknown", "n_displayed", "n_dropped", "n_app_intervals", "n_disp_intervals", "app_fps", "displayed_fps", "csv_sha256", "validity", "flags",
        ]
    );
    let bound = String::from_utf8(summary_bytes(&summary("xefg2x.csv", true, Some("m1")))).unwrap();
    let key = "\"launch_id\": \"m1\"";
    assert!(bound.contains(key));
    let t = tk::temp();
    for (i, v) in ["\"launch_id\": \"a b\"", "\"launch_id\": 5", "\"launch_id\": \"m1\",\n  \"launch_id\": \"m2\""].into_iter().enumerate() {
        let (p, sha) = put_summary(t.path(), &format!("bad{i}.json"), bound.replacen(key, v, 1).as_bytes());
        let e = load_one(t.path(), launch_pm("m1", &doc(30.0), "on", None, Some((&p, &sha)))).unwrap_err();
        assert_eq!((e.code().as_str(), e.exit_code()), ("INPUT_JSON", 3), "{v}");
    }
    let (p, sha) = put_summary(t.path(), "null.json", bound.replacen(key, "\"launch_id\": null", 1).as_bytes());
    assert_unbound(&load_ids(t.path(), "null-in.json", &["m1"], &p, &sha), "m1");
}

// ---- V1-1F.0: displayed fps from counting captures ----

/// `xefg_with(n)` bound to launch `id`.
fn xefg_for(n: u64, id: &str) -> PmSummary {
    let mut s = xefg_with(n);
    s.launch_id = Some(SafeToken::new(id).unwrap());
    s
}

/// Run `report` on `launches` and return `(run.json value, report.html)`.
fn run_report(t: &Path, name: &str, launches: serde_json::Value) -> (serde_json::Value, String) {
    let inp_path = write_input(t, &format!("{name}.json"), launches, serde_json::json!({}));
    let out = tk::mkdir(t, &format!("out-{name}"));
    let n = needles();
    let mut fs = CountingFs::default();
    let roots: Vec<PathBuf> = vec![];
    report(&inp_path, &out, None, &mut Ctx { roots: &roots, needles: &n, fs: &mut fs, opts: EvalOpts::default(), view_hook: None }).unwrap();
    let run: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    run.validate().unwrap();
    let j = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    (j, std::fs::read_to_string(out.join("report.html")).unwrap())
}

fn with_arm(mut v: serde_json::Value, arm: &str) -> serde_json::Value {
    v["arm"] = serde_json::json!(arm);
    v
}

fn lims(j: &serde_json::Value) -> Vec<String> {
    j["limitations"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

#[test]
fn f0_displayed_from_capture() {
    let t = tk::temp();
    let (s1, s2) = (xefg_for(120, "m1"), xefg_for(200, "m2"));
    let (p1, h1) = put_summary(t.path(), "m1.json", &summary_bytes(&s1));
    let (p2, h2) = put_summary(t.path(), "m2.json", &summary_bytes(&s2));
    let d = doc(30.0);
    let ls = serde_json::json!([launch_pm("m1", &d, "on", None, Some((&p1, &h1))), launch_pm("m2", &d, "on", None, Some((&p2, &h2)))]);
    let (j, html) = run_report(t.path(), "f0a7", ls);
    let l = lims(&j);
    assert!(l.contains(&"DISPLAYED_WHOLE_CAPTURE".to_string()) && !l.contains(&"DISPLAYED_NOT_MEASURED".to_string()), "{l:?}");
    let disp = (s1.displayed_fps.unwrap() + s2.displayed_fps.unwrap()) / 2.0;
    let rend = (s1.app_fps.unwrap() + s2.app_fps.unwrap()) / 2.0;
    let arm = &j["arms"][0];
    assert!((arm["displayed_fps"].as_f64().unwrap() - disp).abs() < 1e-9, "{arm}");
    assert!((arm["pm_rendered_fps"].as_f64().unwrap() - rend).abs() < 1e-9, "{arm}");
    assert!(html.contains(&format!("{disp:.2} (whole capture)")), "displayed cell");
    assert!(html.contains("Displayed fps comes from PresentMon over each launch") && html.contains("capture window (whole capture), not per scene."));
    assert!(!html.contains("not measured until PresentMon support lands"));
}

#[test]
fn f0_partial_and_bad_values() {
    let t = tk::temp();
    let d = doc(30.0);
    let (p1, h1) = put_summary(t.path(), "m1.json", &summary_bytes(&xefg_for(120, "m1")));
    let (p2, h2) = put_summary(t.path(), "m2.json", &summary_bytes(&xefg_for(200, "m2")));
    // Arm A fully captured; arm B has one capture and one launch without.
    let ls = serde_json::json!([
        launch_pm("m1", &d, "on", None, Some((&p1, &h1))),
        with_arm(launch_pm("m2", &d, "on", None, Some((&p2, &h2))), "B"),
        with_arm(launch_pm("m3", &d, "on", None, None), "B"),
    ]);
    let (j, html) = run_report(t.path(), "f0a8", ls);
    let l = lims(&j);
    assert!(l.contains(&"DISPLAYED_WHOLE_CAPTURE".to_string()) && l.contains(&"DISPLAYED_NOT_MEASURED".to_string()), "{l:?}");
    let arms = j["arms"].as_array().unwrap();
    let a = arms.iter().find(|x| x["arm"] == "A").unwrap();
    let b = arms.iter().find(|x| x["arm"] == "B").unwrap();
    assert!(a.get("displayed_fps").is_some() && a.get("pm_rendered_fps").is_some());
    assert!(b.get("displayed_fps").is_none() && b.get("pm_rendered_fps").is_none(), "{b}");
    assert!(html.contains("is not measured for every arm: it needs a counting PresentMon capture of every measured launch of the arm."));
    assert!(html.contains("not measured"));

    // A NotMeasured capture (rendered fps 50 vs 30) gives neither field.
    let (j, _) = run_report(t.path(), "f0a8b", serde_json::json!([launch_pm("m1", &doc(50.0), "on", None, Some((&p1, &h1)))]));
    assert!(j["arms"][0].get("displayed_fps").is_none());
    assert!(lims(&j).contains(&"DISPLAYED_NOT_MEASURED".to_string()));

    // A valid counting capture whose displayed fps is above MAX_RFPS: loads, pm_fps None.
    let mut s = summary("xefg2x.csv", true, Some("m1"));
    s.duration_ms = 12000.0;
    s.n_application = 360;
    s.n_app_intervals = 360;
    s.app_fps = Some(30.0);
    s.n_intel_xefg = 239641;
    s.n_rows = 240001;
    s.n_displayed = 240000;
    s.n_disp_intervals = 240000;
    s.n_dropped = 0;
    s.displayed_fps = Some(20000.0);
    assert_eq!(s.check_invariants(), Ok(()));
    let (p, h) = put_summary(t.path(), "big.json", &summary_bytes(&s));
    let inp = load_one(t.path(), launch_pm("m1", &d, "on", None, Some((&p, &h)))).unwrap();
    assert!(inp.launches[0].presentmon && inp.launches[0].pm_reason.is_none());
    assert!(inp.launches[0].pm_fps.is_none());
    let (j, _) = run_report(t.path(), "f0a8c", serde_json::json!([launch_pm("m1", &d, "on", None, Some((&p, &h)))]));
    assert!(j["arms"][0].get("displayed_fps").is_none() && j["arms"][0].get("pm_rendered_fps").is_none());

    // null displayed_fps is still refused at load.
    let mut v = serde_json::to_value(summary("xefg2x.csv", true, Some("m1"))).unwrap();
    v["displayed_fps"] = serde_json::Value::Null;
    let (p, h) = put_summary(t.path(), "null.json", &serde_json::to_vec(&v).unwrap());
    let e = load_one(t.path(), launch_pm("m1", &d, "on", None, Some((&p, &h)))).unwrap_err();
    assert_eq!(e.code().as_str(), "RUNINPUT_PM_INCONSISTENT");
}

#[test]
fn f0_no_capture_unchanged() {
    let t = tk::temp();
    let ls = serde_json::json!([launch_pm("a1", &doc(30.0), "on", None, None)]);
    let (j, html) = run_report(t.path(), "f0a9", ls);
    assert!(j["arms"][0].get("displayed_fps").is_none() && j["arms"][0].get("pm_rendered_fps").is_none());
    assert_eq!(lims(&j), ["METER_WINDOWS_ONLY", "DISPLAYED_NOT_MEASURED", "INTERVALS_PROVISIONAL", "REPORT_0_1_UNAVAILABLE", "FILES_NOT_CHECKED", "SETUP_NOT_GIVEN"]);
    assert!(!html.contains("(whole capture)"));
    for bad in [0.0, 20000.0] {
        let mut v = j.clone();
        v["arms"][0]["displayed_fps"] = serde_json::json!(bad);
        let doc: RunDoc2 = serde_json::from_value(v).unwrap();
        assert!(doc.validate().is_err(), "displayed_fps {bad}");
        let mut v = j.clone();
        v["arms"][0]["pm_rendered_fps"] = serde_json::json!(bad);
        let doc: RunDoc2 = serde_json::from_value(v).unwrap();
        assert!(doc.validate().is_err(), "pm_rendered_fps {bad}");
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for c in ["mbench-report", "mbench-sweep"] {
        let mut stack = vec![src.join(c).join("src")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    assert!(!std::fs::read_to_string(&p).unwrap().contains("until PresentMon support lands"), "{}", p.display());
                }
            }
        }
    }
}
