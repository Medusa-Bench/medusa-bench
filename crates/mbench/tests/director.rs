// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-4 CLI tests (PV14-2: the run verb's fixtures are unit tests of the
//! bin target in `director_run.rs`; this file keeps the CLI-level ones):
//! `vh state --arm director|director-installed` (PV14-8) and
//! `analyze-director` (SECV14-1, -11) fail-closed input handling. Every
//! tree is a test-kit temp dir; the child gets `LOCALAPPDATA`/`TMP`/`TEMP`
//! through `Command::env`.

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn run(args: &[&std::ffi::OsStr], env: &[(&str, &Path)]) -> (i32, String, String) {
    let mut c = Command::new(exe());
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let o: Output = c.output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("warning: mbench's own folder")).map(|l| format!("{l}\n")).collect())
}

/// PV14-8: `--arm director` and `--arm director-installed` are accepted and
/// evaluated (the fake tree is refused by the embedded pins, never PROCEED);
/// a Director `.asi` in `mods` with no pin is not PINNED_DIRECTOR.
#[test]
fn v1_4_vh_state_accepts_the_director_arms() {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(t.path(), Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    let la = tk::mkdir(t.path(), "la");
    let tmp = tk::mkdir(t.path(), "tmp");
    let env = [("LOCALAPPDATA", la.as_path()), ("TMP", tmp.as_path()), ("TEMP", tmp.as_path())];
    for arm in ["director", "director-installed"] {
        let (code, out, err) = run(&["vh".as_ref(), "state".as_ref(), "--package".as_ref(), pkg.as_os_str(), "--json".as_ref(), "--arm".as_ref(), arm.as_ref()], &env);
        assert_eq!(code, 0, "{arm}: {err}");
        let j: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(j["arm_gate"]["arm"], arm);
        assert_eq!(j["arm_gate"]["result"], "ARM_GATE_REFUSED", "{arm}");
    }
    // An unpinned Director .asi: never PINNED_DIRECTOR (DIRECTOR_ASI_SHA256 is
    // compared; with no pin the file is DIRECTOR_UNPINNED).
    tk::vh::mods_file(&pkg.join("mods"), "lbench-director.asi", b"MZ not pinned");
    let (_, out, _) = run(&["vh".as_ref(), "state".as_ref(), "--package".as_ref(), pkg.as_os_str(), "--json".as_ref()], &env);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_ne!(j["verdict"], "PINNED_DIRECTOR", "{j}");
}

// V1-5b.VS (SECVS-2): a valid log accounts for its one ARMED scene with a WINDOW.
const OK_LOG: &str = "LBDIRECTOR 1\n0 START hook=000600 build=1794606036\n0 ARMED records=4 scenes=1 probe=1\n1 SCENE 0 GATE\n2 SCENE 0 MEASURE_OPEN\n40002 SCENE 0 MEASURE_CLOSE\n40003 WINDOW 0 game_ms=40000 qpc_ms=40001\n40050 TEARDOWN 0 1\n40051 END\n";

fn analyze(dir: &Path, marker: bool) -> (i32, String, String) {
    let mut a: Vec<&std::ffi::OsStr> = vec!["analyze-director".as_ref(), "--dir".as_ref(), dir.as_os_str(), "--json".as_ref()];
    if marker {
        a.push("--marker-held".as_ref());
    }
    run(&a, &[])
}

fn case(log: &[u8], hook: &str) -> tk::TempDir {
    let t = tk::temp();
    tk::put(t.path(), "lbench-director.log", log);
    tk::put(t.path(), "ViceHook.log", hook);
    t
}

/// SECV14-11: analyze-director fails closed on an oversize, a truncated and
/// a foreign-line log; a well-formed log with the marker held is valid.
#[test]
fn v1_4_analyze_director_fail_closed() {
    let hook = "ViceHook 0.6.0 loaded\r\n";
    let t = case(OK_LOG.as_bytes(), hook);
    let (code, out, err) = analyze(t.path(), true);
    assert_eq!(code, 0, "{err}");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((j["director_log"].as_str(), j["invalid"].as_array().map(Vec::len)), (Some("OK"), Some(0)), "{j}");
    // Oversize (above the 256 KiB input cap).
    let mut big = OK_LOG.as_bytes().to_vec();
    while big.len() <= 256 * 1024 {
        big.extend_from_slice(b"99 HEARTBEAT\n");
    }
    // Truncated (no final LF), and a foreign line.
    let truncated = &OK_LOG.as_bytes()[..OK_LOG.len() - 1];
    let foreign = OK_LOG.replace("51 END\n", "51 END\nnonce=00112233\n");
    for (name, log) in [("oversize", big.clone()), ("truncated", truncated.to_vec()), ("foreign", foreign.into_bytes())] {
        let t = case(&log, hook);
        let (code, out, _) = analyze(t.path(), true);
        assert_ne!(code, 0, "{name}");
        let j: serde_json::Value = serde_json::from_str(&out).unwrap_or(serde_json::Value::Null);
        assert!(j["director_log"] != "OK" && j["invalid"].as_array().is_some_and(|v| !v.is_empty()), "{name}: {out}");
    }
    // SECV14-1: armed while the host never held the marker; a second ARMED; plugins unloaded.
    let t = case(OK_LOG.as_bytes(), hook);
    let (code, out, _) = analyze(t.path(), false);
    assert_ne!(code, 0);
    assert!(out.contains("ARM_MARKER_MISSED"), "{out}");
    let t = case(OK_LOG.replace("1 SCENE 0 GATE\n", "1 SCENE 0 GATE\n2 ARMED records=4 scenes=1 probe=1\n").as_bytes(), hook);
    let (_, out, _) = analyze(t.path(), true);
    assert!(out.contains("ARMED_TWICE"), "{out}");
    let t = case(OK_LOG.as_bytes(), "ViceHook 0.6.0 loaded\r\nplugins unloaded (1), loading them again\r\n");
    let (_, out, _) = analyze(t.path(), true);
    assert!(out.contains("PLUGINS_UNLOADED"), "{out}");
    // No path, nonce or env value in the output.
    assert!(!out.to_lowercase().contains("\\users\\") && !out.contains("MBENCH_"), "{out}");
}

/// `#define <name> <n>u` from director.h text.
fn h_define(text: &str, name: &str) -> Option<u64> {
    let pre = format!("#define {name} ");
    text.lines().find_map(|l| l.strip_prefix(pre.as_str()).and_then(|v| v.trim_end().strip_suffix('u')).and_then(|v| v.parse().ok()))
}

/// FIX-8 guard retargeted by V1-5b.VS (SECVS-7; was the removed
/// `LB_STREAM_TIMEOUT_MS` + 10 s <= `POSITION_OVERHEAD_S`): the worst-case
/// per-position overhead covers the expected 30 s (prestream + 10 s slack
/// inside it), the Director's ARRIVE cap and its fixed settle, so neither can
/// outlast the soak and plan expiry derived from it.
fn vs_overhead_guard(h: &str, overhead_s: u64) -> Result<(), String> {
    let get = |n: &str| h_define(h, n).ok_or_else(|| format!("director.h has no `#define {n} <n>u` line"));
    let (pre, cap, settle) = (get("LB_PRESTREAM_MS")?, get("LB_ARRIVE_CAP_MS")?, get("LB_SETTLE_MS")?);
    let base = mbench_pack::pack::POSITION_EXPECTED_OVERHEAD_S * 1000;
    if base < pre + 10_000 {
        return Err(format!("LB_PRESTREAM_MS {pre} + 10000 exceeds the expected overhead {base} ms"));
    }
    if overhead_s * 1000 < base + cap + settle {
        return Err(format!("{base} + LB_ARRIVE_CAP_MS {cap} + LB_SETTLE_MS {settle} exceeds POSITION_OVERHEAD_S {overhead_s} s"));
    }
    Ok(())
}

fn director_h() -> String {
    let h = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../director/director.h");
    std::fs::read_to_string(&h).unwrap_or_else(|e| panic!("{}: {e}", h.display())).replace("\r\n", "\n")
}

#[test]
fn fix8_stream_timeout_fits_position_overhead() {
    let h = director_h();
    vs_overhead_guard(&h, mbench_pack::pack::POSITION_OVERHEAD_S).unwrap();
    // SECVS-7 acceptance: ARRIVE 121000 ms or an overhead of 209 s fails.
    let arrive = h.replace("#define LB_ARRIVE_CAP_MS 120000u", "#define LB_ARRIVE_CAP_MS 121000u");
    assert_ne!(arrive, h);
    assert!(vs_overhead_guard(&arrive, mbench_pack::pack::POSITION_OVERHEAD_S).is_err());
    assert!(vs_overhead_guard(&h, 209).is_err());
    let settle = h.replace("#define LB_SETTLE_MS 60000u", "#define LB_SETTLE_MS 61000u");
    assert!(settle != h && vs_overhead_guard(&settle, mbench_pack::pack::POSITION_OVERHEAD_S).is_err());
    let pre = h.replace("#define LB_PRESTREAM_MS 2000u", "#define LB_PRESTREAM_MS 20001u");
    assert!(pre != h && vs_overhead_guard(&pre, mbench_pack::pack::POSITION_OVERHEAD_S).is_err());
    assert!(vs_overhead_guard(&h.replace("#define LB_ARRIVE_CAP_MS", "#define LB_ARRIVE_CAP"), 210).is_err(), "a missing define fails closed");
}

/// SECVS-7: the compiler's Director constants mirror director.h exactly.
#[test]
fn vs_director_constants_mirror_header() {
    use mbench_pack::pack as p;
    let h = director_h();
    for (n, v) in [("LB_SETTLE_MS", p::DIRECTOR_SETTLE_MS), ("LB_WINDOW_MS", p::DIRECTOR_WINDOW_MS), ("LB_PRESTREAM_MS", p::DIRECTOR_PRESTREAM_MS), ("LB_ARRIVE_CAP_MS", p::DIRECTOR_ARRIVE_CAP_MS)] {
        assert_eq!(h_define(&h, n), Some(v), "{n}");
    }
    assert!(h.lines().any(|l| l == format!("#define LB_ARRIVE_RADIUS_M {:.1}f", p::DIRECTOR_ARRIVE_RADIUS_M)), "LB_ARRIVE_RADIUS_M");
}

/// 0.1.1: the clamp_ms constants of the log mirror and the score crate mirror
/// director.h exactly (the per-frame cap and the saturation the analyzers refuse above).
#[test]
fn clamp_constants_mirror_header() {
    use mbench_vicehook::director_log as dl;
    let h = director_h();
    assert_eq!(h_define(&h, "LB_FRAME_CAP_US"), Some(dl::FRAME_CAP_US));
    assert_eq!(h_define(&h, "LB_CLAMP_MAX_MS"), Some(dl::CLAMP_MAX_MS));
    assert_eq!(mbench_score::window::CLAMP_MAX_MS, dl::CLAMP_MAX_MS as i64);
    // 1/15 s rounded up: the Director never counts more than a frame's real excess over the cap.
    assert_eq!(dl::FRAME_CAP_US, 1_000_000u64.div_ceil(15));
}
