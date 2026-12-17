// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench report` through the real binary: acceptance 11a/11b (the out tree
//! and the share code), S3-15 (a) and (e) (the read contract against real
//! `detect --json` output), I-1 (the private real log) and an end-to-end
//! privacy hit with the host's own user name. Numbers only, no snapshots.
//!
//! V1-7a: the out tree gains `evidence.json`; run.json is `mbench-run/2`
//! (optional blocks are `"absent"` or `{"present": …}`); the share code is
//! `LB2.`.

use mbench_core::{MeterWindow, SafeSchema, UnparsedCounts, Variant, WindowsDoc, IN_WORLD_DRAWS, WINDOWS_SCHEMA};
use mbench_report::setup_in::{SetupIn, FIELD_PATHS};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(exe()).args(args).output().unwrap()
}

fn os(s: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(s)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn doc(fps: f64) -> WindowsDoc {
    let windows = (0..12u32)
        .map(|i| MeterWindow {
            seq: i,
            t_end_ms: i64::from(i + 1) * 5000,
            n_frames: Some((fps * 5.0).round() as u32),
            fps,
            ms_per_frame: 1000.0 / fps,
            draws: Some(1000),
            busy_pct: None,
            dropped: None,
            being_made: None,
            indirect: None,
            iv: None,
            vram: None,
            segment: 0,
            in_world: true,
            in_break: false,
        })
        .collect();
    WindowsDoc {
        schema: SafeSchema::new(WINDOWS_SCHEMA).unwrap(),
        variant: Variant::LarpCanonical,
        session_date: mbench_core::SafeDate::new("2026-12-09"),
        in_world_draws: IN_WORLD_DRAWS,
        windows,
        events: vec![],
        segments: vec![],
        unparsed: UnparsedCounts::default(),
        flags: vec![],
    }
}

fn input(dir: &Path, ids: &[&str], setup: Option<&Path>) -> PathBuf {
    let ls: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| serde_json::json!({"id": id, "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": doc(50.0 + i as f64)}, "fg_configured": "off", "presentmon": false}))
        .collect();
    let mut v = serde_json::json!({"schema": "mbench-runinput/1", "launches": ls});
    if let Some(s) = setup {
        v["setup"] = serde_json::json!(s.to_str().unwrap());
    }
    tk::put(dir, "in.json", serde_json::to_vec(&v).unwrap())
}

fn fake_pkg(root: &Path) -> PathBuf {
    let pkg = root.join("Larp");
    tk::put(&pkg, "bin\\larp.exe", "x");
    tk::put(&pkg, "BUILD.txt", "LarpCity v9.9.9 - Windows AMD (FULL)\n");
    tk::put(&pkg, "user.ps1", "$env:LARP_PROMPTS = 'keys'\n");
    pkg
}

const FILES: [&str; 4] = ["evidence.json", "report.html", "run.json", "share.txt"];

/// Code text between `<code>` and `</code>` in the page.
fn code_in_html(html: &str) -> &str {
    let s = html.find("<code>").unwrap() + 6;
    &html[s..s + html[s..].find("</code>").unwrap()]
}

/// Acceptance 11a and 11b.
#[test]
fn out_tree_and_share_code() {
    let t = tk::temp();
    let inp = input(t.path(), &["a1", "a2", "a3", "a4"], None);
    let out = tk::mkdir(t.path(), "out");
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(names(&out), FILES, "11a: exactly these four files");
    let code = std::fs::read_to_string(out.join("share.txt")).unwrap();
    let html = std::fs::read_to_string(out.join("report.html")).unwrap();
    assert_eq!(code_in_html(&html), code, "11b");
    assert!(html.contains(&format!("href=\"#{code}\"")));
    let Ok(mbench_report::share::Decoded::V2(d, _)) = mbench_report::share::decode(&code) else { panic!("an LB2 code") };
    assert_eq!(serde_json::to_value(d.verdict).unwrap(), "PARTIAL");
    // Running again into the same folder is refused (nothing is replaced).
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(6));
    assert_eq!(names(&out), FILES);
    // --import of run.json with its evidence checks and renders.
    let imp2 = tk::mkdir(t.path(), "imp2");
    let o = run(&[os("report"), os("--import"), out.join("run.json").as_os_str(), os("--evidence"), out.join("evidence.json").as_os_str(), os("--out"), imp2.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(names(&imp2), ["report.html"]);
    // --evidence without --import is a usage error.
    assert_eq!(run(&[os("report"), inp.as_os_str(), os("--evidence"), out.join("evidence.json").as_os_str(), os("--out"), imp2.as_os_str()]).status.code(), Some(2));
    // --import of the share code renders into a fresh folder.
    let imp = tk::mkdir(t.path(), "imp");
    let o = run(&[os("report"), os("--import"), out.join("share.txt").as_os_str(), os("--out"), imp.as_os_str()]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(names(&imp), ["report.html"]);
    // Usage errors.
    assert_eq!(run(&[os("report"), os("--out"), out.as_os_str()]).status.code(), Some(2));
    assert_eq!(run(&[os("report"), inp.as_os_str(), os("--out"), imp.as_os_str(), os("--range"), os("9..3")]).status.code(), Some(2));
}

/// End to end: the host's own user name as a launch id passes SafeToken but is
/// caught by the self-test: exit 4, --out unchanged.
#[test]
fn host_user_name_as_launch_id_is_caught() {
    let user = std::env::var("USERNAME").unwrap();
    if mbench_core::SafeToken::new(&user).is_none() {
        eprintln!("skipped: this user name is not a valid launch id");
        return;
    }
    let t = tk::temp();
    let inp = input(t.path(), &[&user], None);
    let out = tk::mkdir(t.path(), "out");
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(4), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(names(&out).is_empty());
    assert!(!String::from_utf8_lossy(&o.stderr).contains(&user) && !String::from_utf8_lossy(&o.stdout).contains(&user));
}

fn check_detect_doc(v: &serde_json::Value, require_gpu: bool) {
    for (_, path) in FIELD_PATHS {
        if !require_gpu && path.starts_with("shareable.hardware.gpu.") {
            continue;
        }
        let mut cur = v;
        for p in path.split('.') {
            cur = cur.get(p).unwrap_or_else(|| panic!("{path}: no `{p}` in detect output"));
        }
    }
    SetupIn::parse(&serde_json::to_vec(v).unwrap()).expect("detect --json parses as SetupIn");
}

/// S3-15 (e): a fake package's `detect --json` output contains every mapped
/// path and is accepted, also through `report`.
#[test]
fn s3_15_e_fake_package_detect_output() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let o = run(&[os("detect"), os("--json"), os("--package"), pkg.as_os_str()]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let has_gpu = mbench_detect::sys::real_gpu().is_ok();
    if !has_gpu {
        eprintln!("note: this host reports no real GPU adapter; the gpu fields are skipped");
    }
    check_detect_doc(&v, has_gpu);
    let setup = tk::put(t.path(), "setup.json", &o.stdout);
    let inp = input(t.path(), &["a1", "a2", "a3", "a4"], Some(&setup));
    let out = tk::mkdir(t.path(), "out");
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let r: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    assert!(r["setup_effective"]["present"].is_object() && r["machine"]["present"].is_object());
    assert_eq!(r["schema"], "mbench-run/2");
    assert_eq!(r["origin"], "local");
    // --include-private output is refused as a setup.
    let o = run(&[os("detect"), os("--json"), os("--include-private"), os("--package"), pkg.as_os_str()]);
    let private = tk::put(t.path(), "private.json", &o.stdout);
    let inp2 = tk::put(t.path(), "in2.json", std::fs::read_to_string(&inp).unwrap().replace("setup.json", "private.json"));
    let out2 = tk::mkdir(t.path(), "out2");
    let o = run(&[os("report"), inp2.as_os_str(), os("--out"), out2.as_os_str()]);
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stderr).contains("SETUP_HAS_PRIVATE"));
    assert!(names(&out2).is_empty());
    drop(private);
}

/// S3-15 (a) as restated in R3-6: the real package's `detect --json` output
/// parses and carries channel `AMD`, the pinned commit prefix, the pinned
/// flags and `log.frame_rate` 60. The pins default to the overnight test
/// install (rc.3 `d61fde2` with OptiScaler copied in: SPOOFED_VENDOR,
/// AMD_WORKAROUNDS_OFF; R3-7). Another pinned install sets
/// MBENCH_REAL_PACKAGE_COMMIT and MBENCH_REAL_PACKAGE_FLAGS (comma-separated
/// codes that must all be PRESENT; extra or repeated codes are allowed).
/// Runs only when MBENCH_REAL_PACKAGE names a package (read only).
#[test]
fn s3_15_a_real_package_detect_output() {
    let Some(pkg) = std::env::var_os("MBENCH_REAL_PACKAGE") else {
        eprintln!("skipped: MBENCH_REAL_PACKAGE is not set");
        return;
    };
    let commit = std::env::var("MBENCH_REAL_PACKAGE_COMMIT").unwrap_or_else(|_| "d61fde2".into());
    let flags: Vec<String> = std::env::var("MBENCH_REAL_PACKAGE_FLAGS")
        .unwrap_or_else(|_| "SPOOFED_VENDOR,AMD_WORKAROUNDS_OFF".into())
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let o = run(&[os("detect"), os("--json"), os("--package"), &pkg]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    check_detect_doc(&v, mbench_detect::sys::real_gpu().is_ok());
    let sh = &v["shareable"];
    assert_eq!(sh["package"]["channel"].as_str(), Some("AMD"), "package.channel");
    let got_commit = sh["package"]["commit"].as_str().unwrap_or("");
    assert!(got_commit.starts_with(&commit), "package.commit {got_commit:?} does not start with {commit:?}");
    let got_flags: std::collections::BTreeSet<String> = sh["flags"].as_array().expect("shareable.flags").iter().filter_map(|f| f["code"].as_str().map(String::from)).collect();
    for f in &flags {
        assert!(got_flags.contains(f), "shareable.flags[].code {got_flags:?} lacks {f:?}");
    }
    assert_eq!(sh["log"]["frame_rate"].as_u64(), Some(60), "log.frame_rate");
}

/// I-1: the private 12-09 log through analyze-log and report (scene `whole`,
/// FG on, no PresentMon). Numbers only. Skipped when MBENCH_PRIVATE_FIXTURES is unset.
#[test]
fn i1_private_real_log_report() {
    let Some(dir) = std::env::var_os("MBENCH_PRIVATE_FIXTURES") else {
        eprintln!("skipped: MBENCH_PRIVATE_FIXTURES is not set");
        return;
    };
    let log = PathBuf::from(dir).join("play.log");
    let t = tk::temp();
    let o = run(&[os("analyze-log"), log.as_os_str(), os("--json")]);
    assert_eq!(o.status.code(), Some(0));
    let w = tk::put(t.path(), "w.json", &o.stdout);
    let v = serde_json::json!({"schema": "mbench-runinput/1", "launches": [{"id": "d1209", "arm": "A", "block": 1, "role": "measured",
        "windows": {"kind": "path", "path": w.to_str().unwrap()}, "fg_configured": "on", "presentmon": false}]});
    let inp = tk::put(t.path(), "in.json", serde_json::to_vec(&v).unwrap());
    let out = tk::mkdir(t.path(), "out");
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let r: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    let sc = &r["scenes"][0];
    assert_eq!(sc["sid"], "whole");
    let pl = &sc["per_launch"][0];
    let rfps = pl["rfps"].as_f64().unwrap();
    assert!((rfps - 34.68).abs() <= 0.05, "rfps {rfps}");
    assert_eq!(pl["excluded_in_break"], 9);
    assert_eq!(sc["excluded_in_break"], 9);
    let cov = pl["coverage"].as_f64().unwrap();
    assert!((cov - 0.966).abs() <= 0.005, "coverage {cov}");
    assert_eq!(r["verdict"], "INCONCLUSIVE");
    let reasons: Vec<(String, String)> = r["reasons"].as_array().unwrap().iter().map(|x| (x["code"].as_str().unwrap().into(), x["sev"].as_str().unwrap().into())).collect();
    let has = |c: &str, s: &str| reasons.contains(&(c.to_string(), s.to_string()));
    for (c, s) in [("VRAM_BUDGET_DROPPED", "S"), ("SHADER_COMPILE", "S"), ("SINGLE_LAUNCH", "P"), ("T0", "P"), ("FG_UNMEASURED", "S")] {
        assert!(has(c, s), "{c} {s} missing from {reasons:?}");
    }
    for c in ["TIME_COVERAGE", "NO_FRAME_COUNT", "WINDOWS_OVERLAP", "FRAME_10S", "FRAMES_300"] {
        assert!(!reasons.iter().any(|(x, _)| x == c), "{c} present");
    }
    assert_eq!(names(&out), FILES);
}

/// Carry-over 1: `report --import` exits 3 for a NO_DIFFERENCE claim without
/// effect, CI and MDE (run.json and share code); NOT_COMPARED is accepted.
#[test]
fn import_rejects_no_difference_without_numbers() {
    use mbench_report::share::{encode, from_run2, ShareDoc2};
    let t = tk::temp();
    let ls: Vec<_> = [(50.0, "A", 1), (51.5, "B", 1), (52.0, "B", 1), (50.5, "A", 1), (49.5, "A", 2), (51.0, "B", 2), (51.5, "B", 2), (50.0, "A", 2)]
        .iter()
        .enumerate()
        .map(|(i, (f, a, b))| serde_json::json!({"id": format!("l{i}"), "arm": a, "block": b, "role": "measured", "windows": {"kind": "embedded", "doc": doc(*f)}, "fg_configured": "off", "presentmon": false}))
        .collect();
    let inp = tk::put(t.path(), "in.json", serde_json::to_vec(&serde_json::json!({"schema": "mbench-runinput/1", "launches": ls})).unwrap());
    let out = tk::mkdir(t.path(), "out");
    assert_eq!(run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]).status.code(), Some(0));
    let base: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    let run_doc: mbench_report::run::RunDoc2 = serde_json::from_value(base.clone()).unwrap();
    let share_base = serde_json::to_value(from_run2(&run_doc, false)).unwrap();
    let forged = [(1, 1, -1, None, None), (2, 2, -1, None, None), (3, 2, 0, Some(1.0), Some(2.0))];
    for (i, (n, blocks, df, effect, mde)) in forged.into_iter().enumerate() {
        for claim in ["NO_DIFFERENCE", "NOT_COMPARED"] {
            let forge = |v: &serde_json::Value| {
                let mut v = v.clone();
                let c = &mut v["comparisons"][0];
                c["n"] = n.into();
                c["blocks"] = blocks.into();
                c["df"] = df.into();
                c["effect_pct"] = effect.map_or(serde_json::Value::Null, |e: f64| e.into());
                c["mde_pct"] = mde.map_or(serde_json::Value::Null, |e: f64| e.into());
                c["ci95_pct"] = serde_json::Value::Null;
                c["claim"] = claim.into();
                v
            };
            let rp = tk::put(t.path(), &format!("r{i}{claim}.json"), serde_json::to_vec(&forge(&base)).unwrap());
            let sd: ShareDoc2 = serde_json::from_value(forge(&share_base)).unwrap();
            let sp = tk::put(t.path(), &format!("s{i}{claim}.txt"), encode(&sd).unwrap().as_str());
            for p in [rp, sp] {
                let o = tk::mkdir(t.path(), &format!("o{i}{claim}{}", p.file_name().unwrap().to_string_lossy()));
                let r = run(&[os("report"), os("--import"), p.as_os_str(), os("--out"), o.as_os_str()]);
                let want = if claim == "NO_DIFFERENCE" { 3 } else { 0 };
                assert_eq!(r.status.code(), Some(want), "{p:?}: {}", String::from_utf8_lossy(&r.stderr));
            }
        }
    }
}
