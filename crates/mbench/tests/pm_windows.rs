// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-8 MO-2 (SECMO-13/14/15): `mbench pm windows` end to end on the synthetic
//! `xefg2x.csv` fixture and a Director log whose WINDOW carries `qpc0_ms`.
//! The verb reads only `capture.json`, the Director log and the meter JSON.

use mbench_core::pm::{PmCapture, PmProvenance};
use mbench_presentmon::{ingest_reader, IngestReq, QpcFreq};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

/// One WINDOW 8 s long at absolute QPC 102000 ms: cut [103000, 109000].
const LOG: &str = "LBDIRECTOR 1\n0 START hook=000600 build=1794606036\n0 ARMED records=4 scenes=1 probe=1\n1 SCENE 0 GATE\n2 SCENE 0 MEASURE_OPEN\n8002 SCENE 0 MEASURE_CLOSE\n8003 WINDOW 0 game_ms=8000 qpc_ms=8000 qpc0_ms=102000\n8050 TEARDOWN 0 1\n8051 END\n";

fn capture(hz: u64) -> PmCapture {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("mbench-presentmon").join("fixtures").join("pm").join("xefg2x.csv");
    let b = std::fs::read(p).unwrap();
    ingest_reader(&b[..], &IngestReq { provenance: PmProvenance::External, pinned_header: None, pid: None, qpc: QpcFreq { hz, assumed: false }, launch_id: None }).unwrap()
}

fn run(t: &Path, extra: &[&str]) -> (i32, serde_json::Value, String) {
    let o = Command::new(exe())
        .args(["pm", "windows", "--capture"])
        .arg(t.join("capture.json"))
        .arg("--director-dir")
        .arg(t)
        .args(extra)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    (o.status.code().unwrap_or(-1), serde_json::from_str(&out).unwrap_or(serde_json::Value::Null), String::from_utf8_lossy(&o.stderr).into_owned() + &out)
}

fn tree(cap: &PmCapture, log: &str) -> tk::TempDir {
    let t = tk::temp();
    tk::put(t.path(), "capture.json", serde_json::to_vec(cap).unwrap());
    tk::put(t.path(), "lbench-director.log", log);
    t
}

#[test]
fn windows_verb_cuts_on_qpc_and_flags_the_meter() {
    let t = tree(&capture(6_000_000), LOG);
    tk::put(t.path(), "meter.json", r#"{"windows":[{"scene":0,"fps_mean":30.6,"included":true}]}"#);
    let m = t.path().join("meter.json");
    let (code, j, err) = run(t.path(), &["--json", "--meter", m.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(j["schema"], "mbench-pmwindows/1");
    let w = &j["windows"][0];
    assert_eq!(w["status"], "OK");
    assert_eq!((w["rendered"]["frames"].as_u64(), w["rendered"]["intervals"].as_u64()), (Some(180), Some(179)));
    assert!((w["rendered"]["avg_fps"].as_f64().unwrap() - 30.0).abs() < 1e-6);
    assert!((w["displayed"]["avg_fps"].as_f64().unwrap() - 60.0).abs() < 1e-6);
    // 30.6 vs 30.0 = 2 %: flagged.
    assert_eq!(w["meter_disagree"], true, "{w}");
    // SECMO-13: absolute QPC never reaches the output.
    assert!(!err.contains("qpc") && !err.contains("102000") && !err.contains("100000"), "{err}");
    let (code, _, human) = run(t.path(), &[]);
    assert_eq!(code, 0);
    assert!(human.contains("frame-time basis: low1 = 1000/p99") && human.contains("pm window 0: OK"), "{human}");
}

#[test]
fn windows_verb_refuses_unusable_input_and_marks_uncovered() {
    // A window after the capture ended: PM_WINDOW_UNCOVERED, no statistics (exit 0, the run is still reported).
    let late = LOG.replace("qpc0_ms=102000", "qpc0_ms=106000");
    let t = tree(&capture(6_000_000), &late);
    let (code, j, err) = run(t.path(), &["--json"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(j["windows"][0]["status"], "PM_WINDOW_UNCOVERED");
    assert!(j["windows"][0]["rendered"].is_null());
    // An old Director log (no qpc0_ms): PM_WINDOW_NO_QPC.
    let t = tree(&capture(6_000_000), &LOG.replace(" qpc0_ms=102000", ""));
    assert_eq!(run(t.path(), &["--json"]).1["windows"][0]["status"], "PM_WINDOW_NO_QPC");
    // A capture file that is not a capture, a missing director log, a bad meter file.
    let t = tk::temp();
    tk::put(t.path(), "capture.json", "{}");
    tk::put(t.path(), "lbench-director.log", LOG);
    assert_eq!(run(t.path(), &[]).0, 2);
    let t = tk::temp();
    tk::put(t.path(), "capture.json", serde_json::to_vec(&capture(6_000_000)).unwrap());
    assert_eq!(run(t.path(), &[]).0, 2);
    let t = tree(&capture(6_000_000), LOG);
    assert_eq!(run(t.path(), &["--meter", t.path().join("nope.json").to_str().unwrap()]).0, 2);
}
