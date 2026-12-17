// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared builders for the V1-7a tests: synthetic windows, a run folder made
//! by the real `report` verb, fixture pins, a recording file system, needles
//! and the plant values. Temp files go through mbench-testkit only (SR11).
#![allow(dead_code)]

use mbench_core::{MeterWindow, NeedleKind, Needles, SafeSchema, Sha256Hex, UnparsedCounts, Variant, WindowsDoc, IN_WORLD_DRAWS, WINDOWS_SCHEMA};
use mbench_detect::fsread::ReadErr;
use mbench_report::cli::{report, Ctx as ReportCtx};
use mbench_report::evaluate::EvalOpts;
use mbench_report::runinput::{InputFs, RealFs};
use mbench_runtime::TestCopyPins;
use mbench_submit::{prepare, Ctx, Prepared, SubmitErr};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

/// `k` contiguous 5 s windows at `fps`, ending at 5, 10, … s.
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

pub fn doc_k(k: u32, fps: f64) -> WindowsDoc {
    WindowsDoc {
        schema: SafeSchema::new(WINDOWS_SCHEMA).unwrap(),
        variant: Variant::LarpCanonical,
        session_date: mbench_core::SafeDate::new("2026-12-09"),
        in_world_draws: IN_WORLD_DRAWS,
        windows: windows(k, fps),
        events: vec![],
        segments: vec![],
        unparsed: UnparsedCounts::default(),
        flags: vec![],
    }
}

pub fn doc(fps: f64) -> WindowsDoc {
    doc_k(12, fps)
}

pub fn launch_json(id: &str, arm: &str, block: u32, d: &WindowsDoc, fg: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "arm": arm, "block": block, "role": "measured", "windows": {"kind": "embedded", "doc": d}, "fg_configured": fg, "presentmon": false})
}

/// A detect document shaped like `mbench detect --json` (shareable part).
pub fn detect_json() -> serde_json::Value {
    serde_json::json!({
        "schema": "mbench-detect/1",
        "shareable": {
            "package": {"found_by": "argument", "product": "LarpCity", "version": "v1.3.1-amd-rc.1", "channel": "AMD", "kind": "FULL",
                        "branch": "release/amd-v1.3.1", "commit": "cd23ba3f00000000000000000000000000000000", "larp_exe": "matches_build_txt",
                        "larp_exe_sha256": "aa".repeat(32), "launch_ps1": "known", "titleid": "7952987A"},
            "game": {"dir_ok": true, "identity_ok": true, "version": "1.0.2.1", "executable": "game_scarlett_master.exe", "exe": "known1021", "exe_sha256_prefix": "e95020b2"},
            "optiscaler": {"present": true, "proxy": "dxgi.dll", "version": "0.9.5-final (90d9568)", "ini_present": true,
                           "ini": [{"section": "FrameGen", "key": "Enabled", "value": "true"}]},
            "proxies": [{"name": "dxgi.dll", "product": "optiscaler", "version": "0.9.5-final (90d9568)"}],
            "options": {"frame_rate": "60", "stream_budget": "default", "fsr_fg_version": "default", "valid": true},
            "settings": [{"key": "frame_generation", "value": "true"}],
            "env": [{"name": "LARP_PROMPTS", "value": "keys", "source": "user_ps1"}],
            "env_notes": [],
            "stream_budget_effective": "default",
            "log": {"present": true, "larp_gpu_vendor_id": "0x10de", "frame_rate": 60, "amd_gpu_detected": false, "lines": 1000, "long_lines_skipped": 0},
            "hardware": {"gpu": {"name": "AMD Radeon RX 9070", "vendor_id": "0x1002", "device_id": "0x7550", "dedicated_vram_mb": 16304, "umd_driver_version": "32.0.21025.1024"},
                         "cpu": "AMD Ryzen 7 9800X3D", "ram_mb": 32684, "os_build": "10.0.26200"},
            "launchers": [{"launcher": "victory", "present": false}],
            "flags": [{"code": "SPOOFED_VENDOR", "file": "play_log"}]
        }
    })
}

pub const USER: &str = "SomeTestUser";
pub const COMPUTER: &str = "TESTPC-7731";
pub const PROFILE: &str = "C:\\Users\\SomeTestUser";
pub const SID: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
pub const SHORT: &str = "C:\\Users\\SOMETE~1";

/// Needles of a made-up user (every kind the plants use).
pub fn needles() -> Needles {
    let mut n = Needles::base();
    n.add(NeedleKind::Username, USER);
    n.add(NeedleKind::ComputerName, COMPUTER);
    n.add(NeedleKind::UserProfile, PROFILE);
    n.add(NeedleKind::UserSid, SID);
    n.add(NeedleKind::ShortPath, SHORT);
    n
}

/// The SECV17-7 plant: a StringFileInfo string with a builder name and path.
pub const SFI_PLANT: &str = "CompanyName=Bob Builder; FileDescription=C:\\Users\\BobBuilder\\src\\larp\\dxgi.dll";

/// SECV17-7 / body A3 plants with the substring that must never appear in an output.
pub fn plants() -> Vec<(&'static str, String, String)> {
    vec![
        ("user name", USER.into(), "sometestuser".into()),
        ("computer name", COMPUTER.into(), "testpc-7731".into()),
        ("profile path", PROFILE.into(), "sometestuser".into()),
        ("users/name", "Users/SomeTestUser".into(), "sometestuser".into()),
        ("sid", SID.into(), "3333333333".into()),
        ("short path", SHORT.into(), "somete~1".into()),
        ("guid", "{3F2504E0-4F89-11D3-9A0C-0305E82C3301}".into(), "3f2504e0".into()),
        ("mac", "00-1A-2B-3C-4D-5E".into(), "2b-3c-4d".into()),
        ("disk serial", "      WD-WCC4N1234567".into(), "wcc4n1234567".into()),
        ("gpu serial", "GPU-8f3a2b1c-4d5e-6f70-8192-a3b4c5d6e7f8".into(), "8f3a2b1c".into()),
        ("luid", "0x00000000:0x0000D3A2".into(), "0000d3a2".into()),
        ("pci subsystem id", "SUBSYS_E4111DA2".into(), "e4111da2".into()),
        ("string file info", SFI_PLANT.into(), "bobbuilder".into()),
    ]
}

/// Lower-case `text` contains `needle`.
pub fn contains_ci(text: &[u8], needle: &str) -> bool {
    String::from_utf8_lossy(text).to_lowercase().contains(needle)
}

/// Every probe and read, with each read's path.
#[derive(Default)]
pub struct RecordingFs {
    pub probes: u32,
    pub plain_checks: u32,
    pub reads: Vec<PathBuf>,
}

impl InputFs for RecordingFs {
    fn drive_is_fixed(&mut self, d: char) -> bool {
        self.probes += 1;
        RealFs.drive_is_fixed(d)
    }
    fn is_plain_file(&mut self, p: &Path) -> bool {
        self.plain_checks += 1;
        RealFs.is_plain_file(p)
    }
    fn read(&mut self, p: &Path, cap: u64) -> Result<Vec<u8>, ReadErr> {
        self.reads.push(p.to_path_buf());
        RealFs.read(p, cap)
    }
}

/// A run folder written by the real `report` verb (`run.json`,
/// `evidence.json`, `report.html`, `share.txt`).
pub fn make_run(t: &Path, name: &str, with_setup: bool) -> PathBuf {
    let ls: Vec<_> = (0..4).map(|i| launch_json(&format!("l{i}"), "A", 1, &doc(50.0 + i as f64), "off")).collect();
    make_run_with(t, name, with_setup, serde_json::Value::Array(ls))
}

pub fn make_run_with(t: &Path, name: &str, with_setup: bool, launches: serde_json::Value) -> PathBuf {
    let mut v = serde_json::json!({"schema": "mbench-runinput/1", "launches": launches});
    if with_setup {
        let s = tk::put(t, &format!("{name}.setup.json"), serde_json::to_vec(&detect_json()).unwrap());
        v["setup"] = serde_json::json!(s.to_str().unwrap());
    }
    let inp = tk::put(t, &format!("{name}.in.json"), serde_json::to_vec(&v).unwrap());
    let out = tk::mkdir(t, name);
    let n = needles();
    let roots: Vec<PathBuf> = vec![];
    let mut fs = RealFs;
    report(&inp, &out, None, &mut ReportCtx { roots: &roots, needles: &n, fs: &mut fs, opts: EvalOpts::default(), view_hook: None }).unwrap_or_else(|e| panic!("report: {}", e.message()));
    out
}

pub fn hex(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

/// A complete, valid, non-empty pins document (PV17a-6 shape) whose manifest
/// is `larp.exe` plus `names`; every `source` holds [`SFI_PLANT`].
pub fn fixture_pins_json(names: &[(&str, char)]) -> String {
    let exe = mbench_runtime::pins::larp_exe_folded();
    let pin = |c: char| serde_json::json!({"sha256": hex(c), "source": SFI_PLANT});
    let mut manifest = vec![serde_json::json!({"name": exe, "sha256": hex('1'), "source": SFI_PLANT})];
    manifest.extend(names.iter().map(|(n, c)| serde_json::json!({"name": n, "sha256": hex(*c), "source": SFI_PLANT})));
    serde_json::to_string(&serde_json::json!({
        "schema": "lbench-testcopy-pins/1",
        "source": SFI_PLANT,
        "larp_exe": pin('1'),
        "title_exe": pin('2'),
        "optiscaler_ini": pin('3'),
        "fakenvapi_ini": pin('4'),
        "manifest": manifest,
        "mutable": [],
    }))
    .unwrap()
}

/// [`fixture_pins_json`] parsed with `TestCopyPins::parse`, asserted `Ok`
/// first so no test can pass on a `PINS_*` refusal.
pub fn fixture_pins(names: &[(&str, char)]) -> TestCopyPins {
    let p = TestCopyPins::parse(&fixture_pins_json(names));
    assert!(p.is_ok(), "fixture pins must parse: {p:?}");
    let p = p.unwrap();
    assert!(!p.is_empty());
    p
}

pub fn stub_tool() -> Option<Sha256Hex> {
    Sha256Hex::new(&hex('7'))
}

pub fn no_tool() -> Option<Sha256Hex> {
    None
}

/// Run `prepare` with the given pieces.
pub fn prep(run: &Path, out: &Path, fine: bool, pins: &TestCopyPins, needles: &Needles, roots: &[PathBuf], fs: &mut dyn InputFs) -> Result<Prepared, SubmitErr> {
    prepare(run, out, fine, &mut Ctx { roots, needles, fs, pins, tool_sha256: stub_tool })
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// The bytes of section `name` in a preview (length-prefixed).
pub fn preview_section<'a>(preview: &'a str, name: &str) -> &'a [u8] {
    let head = preview.find(&format!("=== {name} (")).unwrap_or_else(|| panic!("no section {name}"));
    let rest = &preview[head + 4 + name.len() + 2..];
    let n: usize = rest[..rest.find(' ').unwrap()].parse().unwrap();
    let start = head + preview[head..].find(" ===\n").unwrap() + 5;
    let body = &preview.as_bytes()[start..start + n];
    assert!(preview[start + n..].starts_with(&format!("\n=== end {name} ===\n")));
    body
}

/// A committed golden of mbench-report (`tests/golden/<name>`).
pub fn report_golden(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("mbench-report").join("tests").join("golden").join(name)).unwrap()
}
