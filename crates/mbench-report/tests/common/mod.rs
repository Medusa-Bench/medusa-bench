// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared builders for the mbench-report tests: synthetic windows documents,
//! a synthetic `mbench detect --json` document, a counting file system and a
//! test context. Temp files go through mbench-testkit only (SR11).
#![allow(dead_code)]

use mbench_core::{LogEvent, LogEventKind, MeterWindow, NeedleKind, Needles, SafeSchema, UnparsedCounts, Variant, WindowsDoc, IN_WORLD_DRAWS, WINDOWS_SCHEMA};
use mbench_detect::fsread::ReadErr;
use mbench_report::evaluate::{evaluate, EvalOpts, Evaluated};
use mbench_report::run::{Arm, FgConf, Role};
use mbench_report::runinput::{InputFs, Launch, RealFs, RunInput, SceneIn};
use mbench_report::setup_in::SetupIn;
use std::path::{Path, PathBuf};

/// `k` contiguous 5 s windows at `fps` (n = 5·fps frames), ending at 5, 10, … s.
pub fn windows(k: u32, fps: f64) -> Vec<MeterWindow> {
    (0..k)
        .map(|i| MeterWindow {
            seq: i,
            t_end_ms: i64::from(i + 1) * 5000,
            n_frames: Some((fps * 5.0).round() as u32),
            fps,
            ms_per_frame: 1000.0 / fps,
            draws: Some(1000),
            busy_pct: Some(50),
            dropped: Some(0),
            being_made: Some(0),
            indirect: Some(0),
            iv: None,
            vram: None,
            segment: 0,
            in_world: true,
            in_break: false,
        })
        .collect()
}

pub fn doc_with(ws: Vec<MeterWindow>, events: Vec<LogEvent>, flags: Vec<mbench_core::Flag>) -> WindowsDoc {
    WindowsDoc {
        schema: SafeSchema::new(WINDOWS_SCHEMA).unwrap(),
        variant: Variant::LarpCanonical,
        session_date: mbench_core::SafeDate::new("2026-12-09"),
        in_world_draws: IN_WORLD_DRAWS,
        windows: ws,
        events,
        segments: vec![],
        unparsed: UnparsedCounts::default(),
        flags,
    }
}

/// 12 windows (60 s) at `fps`.
pub fn doc(fps: f64) -> WindowsDoc {
    doc_with(windows(12, fps), vec![], vec![])
}

pub fn ev(kind: LogEventKind, t_ms: i64) -> LogEvent {
    LogEvent { kind, after_seq: None, t_ms }
}

pub fn launch(id: &str, arm: Arm, block: u32, doc: WindowsDoc, fg: FgConf, presentmon: bool) -> Launch {
    Launch { id: mbench_core::SafeToken::new(id).unwrap(), arm, block, role: Role::Measured, fg_configured: fg, presentmon, pm_reason: None, pm_fps: None, doc }
}

pub fn input(launches: Vec<Launch>) -> RunInput {
    RunInput { launches, scenes: None, setup: None }
}

pub fn scene(sid: &str, s_ms: i64, e_ms: i64) -> SceneIn {
    serde_json::from_value(serde_json::json!({"sid": sid, "class": "controlled", "t_start_ms": s_ms, "t_end_ms": e_ms})).unwrap()
}

pub fn eval(inp: &RunInput) -> Evaluated {
    evaluate(inp, None, EvalOpts::default())
}

/// A detect document shaped exactly like `mbench detect --json` (lib.rs
/// `Report`/`Shareable`), including fields `SetupIn` does not read.
pub fn detect_json() -> serde_json::Value {
    serde_json::json!({
        "schema": "mbench-detect/1",
        "shareable": {
            "package": {"found_by": "argument", "product": "LarpCity", "version": "v1.3.1-amd-rc.1", "channel": "AMD", "kind": "FULL",
                        "branch": "release/amd-v1.3.1", "commit": "cd23ba3f00000000000000000000000000000000", "larp_exe": "matches_build_txt",
                        "larp_exe_sha256": "aa".repeat(32), "launch_ps1": "known", "titleid": "7952987A"},
            "game": {"dir_ok": true, "identity_ok": true, "version": "1.0.2.1", "executable": "game_scarlett_master.exe", "exe": "known1021", "exe_sha256_prefix": "e95020b2"},
            "optiscaler": {"present": true, "proxy": "dxgi.dll", "version": "0.9.5-final (90d9568)", "ini_present": true,
                           "ini": [{"section": "FrameGen", "key": "Enabled", "value": "true"}, {"section": "FrameGen", "key": "FGOutput", "value": "xefg"},
                                   {"section": "Spoofing", "key": "Dxgi", "value": "auto"}, {"section": "Libraries", "key": "XeFGPath", "value": "elsewhere"}]},
            "proxies": [{"name": "dxgi.dll", "product": "optiscaler", "version": "0.9.5-final (90d9568)"}],
            "options": {"frame_rate": "60", "stream_budget": "default", "fsr_fg_version": "default", "valid": true},
            "settings": [{"key": "frame_generation", "value": "true"}],
            "env": [{"name": "LARP_PROMPTS", "value": "keys", "source": "user_ps1"}],
            "env_notes": [],
            "stream_budget_effective": "default",
            "log": {"present": true, "larp_gpu_vendor_id": "0x10de", "frame_rate": 60, "amd_gpu_detected": false, "lines": 1000, "long_lines_skipped": 0},
            "hardware": {"gpu": {"name": "AMD Radeon RX 9070", "vendor_id": "0x1002", "device_id": "0x7550", "dedicated_vram_mb": 16304, "umd_driver_version": "32.0.21025.1024"},
                         "cpu": "Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz", "ram_mb": 32684, "os_build": "10.0.26200"},
            "launchers": [{"launcher": "victory", "present": false}],
            "flags": [{"code": "SPOOFED_VENDOR", "file": "play_log"}, {"code": "AMD_WORKAROUNDS_OFF", "file": "play_log"},
                      {"code": "ENV_NOT_REPRODUCED", "file": "user_ps1", "line": 3}, {"code": "PACKAGE_PATH_MISMATCH", "file": "play_log"}]
        }
    })
}

pub fn setup() -> SetupIn {
    SetupIn::parse(&serde_json::to_vec(&detect_json()).unwrap()).unwrap()
}

/// Needles for tests: the base `C:\Users\` plus a made-up user name.
pub fn needles() -> Needles {
    let mut n = Needles::base();
    n.add(NeedleKind::Username, "SomeTestUser");
    n
}

/// Wraps the real (read-only) file system and counts every probe and read.
#[derive(Default)]
pub struct CountingFs {
    pub probes: u32,
    pub plain_checks: u32,
    pub reads: u32,
}

impl InputFs for CountingFs {
    fn drive_is_fixed(&mut self, d: char) -> bool {
        self.probes += 1;
        RealFs.drive_is_fixed(d)
    }
    fn is_plain_file(&mut self, p: &Path) -> bool {
        self.plain_checks += 1;
        RealFs.is_plain_file(p)
    }
    fn read(&mut self, p: &Path, cap: u64) -> Result<Vec<u8>, ReadErr> {
        self.reads += 1;
        RealFs.read(p, cap)
    }
}

/// A run-input JSON file in `dir` with the given launches (JSON values).
pub fn write_input(dir: &Path, name: &str, launches: serde_json::Value, extra: serde_json::Value) -> PathBuf {
    let mut v = serde_json::json!({"schema": "mbench-runinput/1", "launches": launches});
    if let serde_json::Value::Object(m) = extra {
        for (k, x) in m {
            v[k] = x;
        }
    }
    mbench_testkit::put(dir, name, serde_json::to_vec(&v).unwrap())
}

/// An embedded-windows launch JSON value.
pub fn launch_json(id: &str, arm: &str, block: u32, d: &WindowsDoc, fg: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "arm": arm, "block": block, "role": "measured", "windows": {"kind": "embedded", "doc": d}, "fg_configured": fg, "presentmon": false})
}

// ---------------------------------------------------------------- V1-7a helpers

/// A committed golden file (`tests/golden/<name>`).
pub fn golden(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join(name)).unwrap()
}

/// The v0 goldens captured at the V1-7a base (`54f117c`).
pub const V1_GOLDENS: [&str; 4] = ["single4", "ab8-setup", "dup", "range"];

/// Every number rendered in a report body before the share section (the A1
/// "report numbers"), one per line. The legacy label carries a digit, so it
/// is removed first.
pub fn report_numbers(html: &str) -> String {
    let html = html.replace(mbench_report::view::LEGACY_V1_LABEL, "");
    let s = html.find("<body>").unwrap();
    let e = html.find("<h2>Share code</h2>").unwrap();
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in html[s..e].chars() {
        if c.is_ascii_digit() || c == '.' || c == '-' {
            cur.push(c);
        } else {
            if cur.chars().any(|c| c.is_ascii_digit()) {
                out.push(cur.clone());
            }
            cur.clear();
        }
    }
    out.join("\n") + "\n"
}

/// The v2 document a new local run writes, with a made-up evidence hash.
pub fn local2(doc: &mbench_report::run::RunDoc) -> mbench_report::run::RunDoc2 {
    mbench_report::run::RunDoc2::local(doc.clone(), Some(mbench_core::Sha256Hex::new(&"e".repeat(64)).unwrap()))
}
