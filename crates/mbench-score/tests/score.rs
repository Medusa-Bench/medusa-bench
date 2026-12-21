// SPDX-License-Identifier: GPL-3.0-or-later
//! SC-1 tests: real Director run folders from 2026-12-12 (trimmed to the meter
//! lines, the election line and the Director log; no paths, no coordinates)
//! plus synthetic edge cases.

use mbench_score::load::load_run;
use mbench_score::window::{self, RunWindows, WindowFps};
use mbench_score::{build_card, render_json, render_text, RunInput, RunMeta};
use std::path::PathBuf;

fn fx_src(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

/// The fixtures are stored under neutral names (the repo gate bans committed
/// `*.log`); rebuild the real run-folder layout in a temp dir.
fn fx(name: &str) -> PathBuf {
    fx_as(name, name)
}

/// The fixture `name` laid out as run folder `dest`.
fn fx_as(name: &str, dest: &str) -> PathBuf {
    let root = mbench_testkit::temp().keep();
    let src = fx_src(name);
    for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
        if let Ok(b) = std::fs::read(src.join(from)) {
            mbench_testkit::put(&root, &format!("{dest}/{to}"), b);
        }
    }
    root.join(dest)
}

const RUNS: [&str; 3] = ["director-1797090671112", "director-1797091714343", "director-1797092210777"];

fn read(name: &str, rel: &str) -> String {
    let f = match rel {
        "vh/lbench-director.log" => "director.txt",
        "vh/ViceHook.log" => "vicehook.txt",
        _ => "meter.txt",
    };
    std::fs::read_to_string(fx_src(name).join(f)).unwrap()
}

#[test]
fn real_runs_score() {
    let runs: Vec<RunInput> = RUNS.iter().map(|n| load_run(&fx(n), None)).collect();
    for r in &runs {
        assert!(r.result.is_ok(), "{}: {:?}", r.label, r.result);
    }
    let c = build_card(&runs, None);
    assert!(!c.partial);
    assert_eq!(c.scenes.len(), 2);
    assert!(c.scenes.iter().all(|s| s.windows == 3));
    // Real numbers, cross-checked against tools/vs-window-fps.py for one run (48.21 / 47.936).
    let s = c.score.unwrap();
    assert!((75.0..85.0).contains(&s), "score {s}");
    assert!(c.frame_gen_on);
    assert_eq!(c.runtime_builds, vec!["1794606036"]);
    assert_eq!(c.director_sha.len(), 1);
    assert_eq!(c.plan_sha.len(), 3);
    assert!(c.launches.iter().all(|l| l.windows_used == 2 && l.excluded.is_empty()));
}

#[test]
fn window_values_match_python_reference() {
    let n = RUNS[1];
    let w = window::analyze(&read(n, "vh/lbench-director.log"), &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), Some(0), None).unwrap();
    assert_eq!(w.windows.len(), 2);
    assert_eq!(w.windows[0].fps_mean, Some(48.21));
    assert_eq!(w.windows[0].fps_min, Some(47.9));
    assert_eq!(w.windows[0].lines, 10);
    assert_eq!(w.windows[1].fps_mean, Some(47.936));
    assert_eq!(w.armed_scenes, Some(2));
    assert_eq!(w.game_build, Some(1794606036));
    // Inferred offset equals the explicit one.
    let w2 = window::analyze(&read(n, "vh/lbench-director.log"), &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), None, None).unwrap();
    assert_eq!(w, w2);
}

#[test]
fn card_text_is_clean_and_private() {
    let runs: Vec<RunInput> = RUNS.iter().map(|n| load_run(&fx(n), None)).collect();
    let c = build_card(&runs, None);
    let t = render_text(&c);
    let j = render_json(&c);
    assert!(t.starts_with("MBENCH SCORE "));
    assert!(t.lines().all(|l| !l.starts_with('#')));
    for s in [&t, &j] {
        assert!(!s.contains(":\\") && !s.contains(":/") && !s.contains(&std::env::var("USERNAME").unwrap_or_else(|_| "no-user".into())) && !s.contains("Users"));
    }
    let v: serde_json::Value = serde_json::from_str(&j).unwrap();
    assert_eq!(v["schema"], "mbench-score/2");
    assert!(v["low1_fps"].is_null());
}

/// R26 S8: the optional CROWD line lands on its window, never changes the fps or the
/// exclusions, and a malformed one is ignored; the card carries the scene crowd.
#[test]
fn crowd_line_reaches_window_and_card() {
    let n = RUNS[1];
    let dlog = read(n, "vh/lbench-director.log");
    let base = window::analyze(&dlog, &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), Some(0), None).unwrap();
    let at = dlog.lines().find(|l| l.contains(" WINDOW 0 ")).unwrap().to_string();
    let t = at.split(' ').next().unwrap();
    let with = |line: &str| dlog.replacen(&at, &format!("{at}\n{t} {line}"), 1);
    let w = window::analyze(&with("CROWD 0 peds=2/5/9 vehicles=1/2/4 samples=10 bad=0"), &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), Some(0), None).unwrap();
    assert_eq!(w.windows[0].crowd, Some(window::WindowCrowd { peds: [2, 5, 9], vehicles: [1, 2, 4], samples: Some(10) }));
    assert_eq!(w.windows[1].crowd, None);
    assert_eq!((w.windows[0].fps_mean, &w.windows[0].exclusions, w.windows[0].included), (base.windows[0].fps_mean, &base.windows[0].exclusions, base.windows[0].included));
    for bad in ["CROWD 0 peds=9/5/2 vehicles=1/2/4 samples=10 bad=0", "CROWD 0 peds=0/0/0 vehicles=0/0/0 samples=0 bad=4", "CROWD 0 peds=2/5 vehicles=1/2/4"] {
        let w = window::analyze(&with(bad), &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), Some(0), None).unwrap();
        assert_eq!(w, base, "{bad}");
    }
    // The card: median of the window medians, the largest maximum; absent without data.
    let mut a = win(0, 60.0, &[]);
    a.crowd = Some(window::WindowCrowd { peds: [2, 5, 9], vehicles: [1, 2, 4], samples: Some(10) });
    let mut b = win(0, 61.0, &[]);
    b.crowd = Some(window::WindowCrowd { peds: [3, 7, 12], vehicles: [0, 1, 3], samples: Some(10) });
    let mut x = win(0, 20.0, &["WINDOW_STALL"]);
    x.crowd = Some(window::WindowCrowd { peds: [90, 90, 90], vehicles: [90, 90, 90], samples: Some(10) });
    let c = build_card(&[run("a", Some(2), vec![a, x, win(1, 50.0, &[])]), run("b", Some(2), vec![b])], None);
    assert_eq!(c.scenes[0].crowd, Some(mbench_score::SceneCrowd { peds: 5, vehicles: 1, peds_max: 12, vehicles_max: 4, windows: 2 }));
    assert_eq!(c.scenes[1].crowd, None);
    let j = render_json(&c);
    assert!(j.contains("\"crowd\"") && j.matches("\"crowd\"").count() == 1, "{j}");
}

fn win(scene: u32, fps: f64, ex: &[&str]) -> WindowFps {
    WindowFps { scene, lines: 10, crowd: None, fps_mean: Some(fps), fps_min: Some(fps), ms_per_frame_mean: Some(1000.0 / fps), exclusions: ex.iter().map(|s| s.to_string()).collect(), included: ex.is_empty(), vram_drop: false, vram_headroom: None }
}

fn run(label: &str, armed: Option<u32>, ws: Vec<WindowFps>) -> RunInput {
    RunInput { label: label.into(), result: Ok(RunWindows { windows: ws, run_exclusions: vec![], armed_scenes: armed, game_build: None, skipped: Vec::new() }), meta: RunMeta::default() }
}

#[test]
fn missing_scene_is_partial() {
    let c = build_card(&[run("a", Some(3), vec![win(0, 60.0, &[]), win(1, 30.0, &["WINDOW_STALL"])])], None);
    assert!(c.partial);
    assert_eq!(c.missing_scenes, vec![1, 2]);
    assert_eq!(c.score, Some(100.0));
    assert!(render_text(&c).contains("(PARTIAL)"));
}

/// R31: a scene skipped by the Director (ANCHOR_UNREACHED) has no window; the
/// remaining scenes still score, the card is partial and flags the skipped scene.
#[test]
fn skipped_scene_is_flagged_partial_and_other_scenes_score() {
    let n = RUNS[1];
    let d = read(n, "vh/lbench-director.log");
    let start = d.find("252131 READBACK 1 coords 1\n").unwrap();
    let skipped = format!(
        "{}325000 READBACK 1 coords 0\n325001 SKIP 1 ANCHOR_UNREACHED\n325002 SCENE 1 TEARDOWN\n325003 TEARDOWN 1 1\n325004 SCENE 1 DONE\n372194 END\n",
        &d[..start]
    );
    let dir = fx(n);
    mbench_testkit::put(&dir, "vh/lbench-director.log", skipped.as_bytes());
    let r = load_run(&dir, Some(0));
    let rw = r.result.as_ref().expect("parsed");
    assert_eq!((rw.windows.len(), rw.skipped.len(), rw.armed_scenes), (1, 1, Some(2)));
    assert_eq!((rw.skipped[0].scene, rw.skipped[0].reason.as_str()), (1, "ANCHOR_UNREACHED"));
    let c = build_card(&[r], None);
    assert!(c.partial, "the card is partial");
    assert_eq!(c.missing_scenes, vec![1]);
    assert_eq!(c.expected_scenes, 2);
    assert_eq!(c.scenes.len(), 1);
    assert_eq!(c.scenes[0].scene, 0);
    assert!(c.score.is_some(), "the remaining scene scores");
    assert!(c.launches[0].excluded.iter().any(|e| e == "scene 1: ANCHOR_UNREACHED"), "{:?}", c.launches[0].excluded);
    let t = render_text(&c);
    assert!(t.contains("(PARTIAL)") && t.contains("PARTIAL: no valid window for scene 1 of 2"), "{t}");
    assert!(t.contains("excluded scene 1: ANCHOR_UNREACHED"), "{t}");
    // The anchor scene (scene 0) unreachable stays invalid: the remaining
    // measured scene is excluded at run level and the launch gets no score.
    let start0 = d.find("126992 READBACK 0 coords 1\n").unwrap();
    let next_scene = d.find("247082 SCENE 1 GATE\n").unwrap();
    let scene0_skip = format!(
        "{}126992 READBACK 0 coords 0\n126993 SKIP 0 ANCHOR_UNREACHED\n126994 SCENE 0 TEARDOWN\n126995 TEARDOWN 0 1\n126996 SCENE 0 DONE\n{}",
        &d[..start0],
        &d[next_scene..]
    );
    let dir_a = fx(n);
    mbench_testkit::put(&dir_a, "vh/lbench-director.log", scene0_skip.as_bytes());
    let r = load_run(&dir_a, Some(0));
    let rw = r.result.as_ref().expect("parsed");
    assert_eq!((rw.windows.len(), rw.skipped.len()), (1, 1), "{rw:?}");
    assert!(rw.run_exclusions.iter().any(|e| e == "ANCHOR_UNREACHED"), "{:?}", rw.run_exclusions);
    assert!(rw.windows.iter().all(|w| !w.included && w.exclusions.contains(&"ANCHOR_UNREACHED".to_string())));
    let c = build_card(&[r], None);
    assert_eq!(c.score, None, "anchor unreachable stays invalid");
    assert_eq!(c.missing_scenes, vec![0, 1], "no scene has a valid measurement");
    assert_eq!(c.no_score_reason, Some("NO_VALID_WINDOWS"));
    assert!(!c.partial);
    assert!(c.scenes.is_empty());
    // Every scene skipped: no window, no score (never a bogus score).
    let start0 = d.find("126992 READBACK 0 coords 1\n").unwrap();
    let all_skip = format!(
        "{}126992 READBACK 0 coords 0\n126993 SKIP 0 ANCHOR_UNREACHED\n126994 SCENE 0 TEARDOWN\n126995 TEARDOWN 0 1\n126996 SCENE 0 DONE\n200000 SCENE 1 GATE\n200001 SCENE 1 TELEPORT\n200002 READBACK 1 coords 0\n200003 SKIP 1 ANCHOR_UNREACHED\n200004 SCENE 1 TEARDOWN\n200005 TEARDOWN 1 1\n200006 SCENE 1 DONE\n372194 END\n",
        &d[..start0]
    );
    assert_ne!(all_skip, skipped);
    let dir2 = fx(n);
    mbench_testkit::put(&dir2, "vh/lbench-director.log", all_skip);
    let r = load_run(&dir2, Some(0));
    let rw = r.result.as_ref().expect("parsed");
    assert!(rw.windows.is_empty() && rw.skipped.len() == 2);
    let c = build_card(&[r], None);
    assert_eq!(c.score, None, "all scenes skipped gives no score");
    assert!(!c.partial);
    assert_eq!(c.no_score_reason, Some("NO_VALID_WINDOWS"));
    assert!(c.missing_scenes == vec![0, 1]);
    assert!(c.launches[0].excluded.iter().any(|e| e == "run: NO_WINDOWS"));
    assert!(render_text(&c).starts_with("MBENCH SCORE none"));
}

#[test]
fn all_invalid_gives_no_score() {
    let c = build_card(&[run("a", Some(2), vec![win(0, 60.0, &["METER_SHORT"]), win(1, 60.0, &["NOT_WORLD"])]), RunInput { label: "b".into(), result: Err("ALIGN_NO_ELECTION".into()), meta: RunMeta::default() }], None);
    assert_eq!(c.score, None);
    assert!(!c.partial);
    assert_eq!(c.no_score_reason, Some("NO_VALID_WINDOWS"));
    let t = render_text(&c);
    assert!(t.starts_with("MBENCH SCORE none"));
    assert!(t.contains("excluded run: ALIGN_NO_ELECTION"));
}

#[test]
fn one_launch_noise_is_na_and_tags() {
    let c = build_card(&[run("a", None, vec![win(0, 60.0, &[])])], None);
    assert_eq!(c.scenes[0].noise, "n/a");
    let mk = |v: [f64; 3]| build_card(&v.map(|f| run("x", None, vec![win(0, f, &[])])), None).scenes[0].noise;
    assert_eq!(mk([60.0, 60.2, 59.9]), "tight");
    assert_eq!(mk([60.0, 61.2, 58.9]), "ok");
    assert_eq!(mk([60.0, 65.0, 55.0]), "noisy");
}

#[test]
fn score_is_geomean_over_reference() {
    let c = build_card(&[run("a", None, vec![win(0, 30.0, &[]), win(1, 120.0, &[])])], None);
    assert_eq!(c.score, Some(100.0)); // sqrt(30*120) = 60
}

#[test]
fn director_faults_exclude_windows() {
    let n = RUNS[1];
    let (d, v, p) = (read(n, "vh/lbench-director.log"), read(n, "vh/ViceHook.log"), read(n, "logs/play.log"));
    // No END: every window excluded, fail closed.
    let no_end = d.replace("\n372194 END", "");
    let w = window::analyze(&no_end, &v, &p, None, None).unwrap();
    assert!(w.windows.iter().all(|x| !x.included && x.exclusions.contains(&"DIRECTOR_INCOMPLETE".to_string())));
    // A stall inside scene 0's window excludes that window only.
    let stall = d.replace("190310 HEARTBEAT", "190310 STALL 0 900");
    let w = window::analyze(&stall, &v, &p, None, None).unwrap();
    assert!(!w.windows[0].included && w.windows[0].exclusions == ["WINDOW_STALL"]);
    assert!(w.windows[1].included);
    // Bad header and bad lines refuse the run.
    assert!(window::analyze("nope\n", &v, &p, None, None).is_err());
    assert_eq!(window::analyze(&d.replace("HEARTBEAT", "heartbeat"), &v, &p, None, None).unwrap_err(), "DIRECTOR_LINE");
    // Missing election line.
    assert_eq!(window::analyze(&d, "", &p, None, None).unwrap_err(), "ALIGN_NO_ELECTION");
}

/// FIX2: the Director budget is per window and proportionate. The v0.1 run's
/// real SELF figures (a 24.6 µs mean step, 0.13% of the window) keep the
/// window; over 1% of the window, or more than 10 steps over 1 ms, excludes
/// that window only; one slow step or a missing histogram (fail closed) too.
#[test]
fn director_budget_is_per_window() {
    let n = RUNS[1];
    let (d, v, p) = (read(n, "vh/lbench-director.log"), read(n, "vh/ViceHook.log"), read(n, "logs/play.log"));
    let s0 = "SELF 0 steps=2894 total_us=10353 max_us=56 hist=2838,54,1,1,0,0,0,0";
    assert!(d.contains(s0));
    let with = |line: &str| window::analyze(&d.replace(s0, line), &v, &p, None, None).unwrap();
    let excl = |w: &RunWindows| (w.windows[0].exclusions.contains(&"DIRECTOR_BUDGET".to_string()), w.windows[1].included, w.run_exclusions.clone());
    // Real v0.1 scene 3 SELF (steps, total, max, hist) on this 60019 ms window.
    let w = with("SELF 0 steps=3035 total_us=74635 max_us=121 hist=0,1077,1834,121,3,0,0,0");
    assert!(w.windows[0].included && w.windows[1].included && w.run_exclusions.is_empty(), "{w:?}");
    assert!(!excl(&with("SELF 0 steps=2894 total_us=600190 max_us=56 hist=2838,54,1,1,0,0,0,0")).0);
    assert_eq!(excl(&with("SELF 0 steps=2894 total_us=600191 max_us=56 hist=2838,54,1,1,0,0,0,0")), (true, true, vec![]));
    assert!(!excl(&with("SELF 0 steps=2894 total_us=10353 max_us=900 hist=2838,54,1,0,0,0,1,0")).0);
    assert!(!excl(&with("SELF 0 steps=2894 total_us=40353 max_us=2500 hist=2838,44,1,1,0,0,0,10")).0);
    assert_eq!(excl(&with("SELF 0 steps=2894 total_us=40353 max_us=2500 hist=2838,43,1,1,0,0,0,11")), (true, true, vec![]));
    assert_eq!(excl(&with("SELF 0 steps=2894 total_us=10353 max_us=56")), (true, true, vec![]));
}

#[test]
fn missing_folder_is_a_run_error_not_a_panic() {
    let r = load_run(&fx("nope"), None);
    assert!(r.result.is_err());
    assert_eq!(build_card(&[r], None).score, None);
}

// ---- SC-1 verifier fixes (F2, F3)

/// Append meter lines `mins` minutes after the last one (a long soak tail).
fn extend_meter(dir: &std::path::Path, mins: &[i64]) {
    let p = dir.join("logs").join("play.log");
    let mut t = std::fs::read_to_string(&p).unwrap();
    let last = t.lines().rev().find(|l| l.contains("larp_gpu::host")).unwrap().to_string();
    // Last line is 2026-12-12T16:16:36 UTC; add minutes within the same day.
    for m in mins {
        let ts = format!("2026-12-12T{:02}:{:02}:36.051788Z", 16 + (16 + m) / 60, (16 + m) % 60);
        let i = last.find("2026-").unwrap();
        t.push_str(&format!("{}{}{}\n", &last[..i], ts, &last[i + 27..]));
    }
    mbench_testkit::put(dir, "logs/play.log", t);
}

fn record_json(tz: Option<i32>, sha: &str) -> String {
    mbench_score::record::PackRunRecord::new("ld3-smoke", sha, 1797091714343, tz).to_json()
}

const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn long_run_scores_without_a_guessed_zone() {
    let n = RUNS[1];
    let short = window::analyze(&read(n, "vh/lbench-director.log"), &read(n, "vh/ViceHook.log"), &read(n, "logs/play.log"), Some(0), None).unwrap();
    // 33 minute meter span: several 15-minute offsets put the election inside it.
    let tails = [10, 20, 25];
    // (a) the run recorded its offset: no option, no guess.
    let d = fx(n);
    extend_meter(&d, &tails);
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), record_json(Some(0), SHA_A).into_bytes());
    let r = load_run(&d, None);
    assert_eq!(r.result.as_ref().unwrap().windows, short.windows, "{:?}", r.result);
    // (b) an older run without the record: anchored on the absolute launch time in the folder id.
    let d = fx(n);
    extend_meter(&d, &tails);
    assert_eq!(load_run(&d, None).result.unwrap().windows, short.windows);
    // (c) a recorded offset is used as written (wrong offset: no silent fallback to inference).
    let d = fx(n);
    extend_meter(&d, &tails);
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), record_json(Some(300), SHA_A).into_bytes());
    assert_ne!(load_run(&d, None).result.map(|w| w.windows), Ok(short.windows.clone()));
    // (d) no record and no timestamp in the folder name: refused, never guessed.
    let d = fx_as(n, "manual-copy");
    extend_meter(&d, &tails);
    assert_eq!(load_run(&d, None).result.unwrap_err(), "ALIGN_OUT_OF_RANGE");
    // (e) the explicit option still wins.
    assert_eq!(load_run(&d, Some(0)).result.unwrap().windows, short.windows);
}

#[test]
fn card_shows_pack_id_and_stable_content_hash() {
    // Two launches of the same pack (different plan sha256 each launch) and one of another pack.
    let launch = |n: &str, sha: &str| {
        let d = fx(n);
        mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), record_json(Some(0), sha).into_bytes());
        load_run(&d, None)
    };
    let a = [launch(RUNS[0], SHA_A), launch(RUNS[1], SHA_A)];
    let c = build_card(&a, None);
    assert_eq!(c.pack_id, vec!["ld3-smoke"]);
    assert_eq!(c.pack_sha256, vec![SHA_A]);
    assert_eq!(c.plan_sha.len(), 2, "the plan hash differs per launch, the pack hash must not");
    let t = render_text(&c);
    assert!(t.contains("Pack: ld3-smoke\n") && t.contains(&format!("Pack sha256: {SHA_A}\n")) && !t.contains("WARNING"));
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["pack_sha256"][0], SHA_A);
    // Different content: both hashes listed with a warning.
    let b = launch(RUNS[2], &SHA_A.replace('a', "b"));
    let c = build_card(&[a[0].clone(), b], None);
    assert_eq!(c.pack_sha256.len(), 2);
    assert!(render_text(&c).contains("WARNING"));
    // No record: said so, no invented values.
    let c = build_card(&[load_run(&fx(RUNS[0]), None)], None);
    assert!(c.pack_id.is_empty() && render_text(&c).contains("Pack: not recorded"));
}

#[test]
fn record_parse_is_strict() {
    use mbench_score::record::PackRunRecord;
    assert!(PackRunRecord::parse(&record_json(Some(60), SHA_A)).is_some());
    assert!(PackRunRecord::parse(&record_json(Some(60), "xyz")).is_none());
    assert!(PackRunRecord::parse(&record_json(Some(9999), SHA_A)).is_none());
    assert!(PackRunRecord::parse(&record_json(Some(0), SHA_A).replace("mbench-pack-run/2", "other")).is_none());
    // R3: a record written before the rename (`lbench-pack-run/2`) still reads; a look-alike does not.
    assert!(PackRunRecord::parse(&record_json(Some(60), SHA_A).replace("mbench-pack-run/2", "lbench-pack-run/2")).is_some());
    assert!(PackRunRecord::parse(&record_json(Some(60), SHA_A).replace("mbench-pack-run/2", "xlbench-pack-run/2")).is_none());
}

fn run_with_pm(label: &str, pm_json: Option<&str>) -> RunInput {
    let mut r = run(label, Some(2), vec![win(0, 60.0, &[]), win(1, 30.0, &[])]);
    r.meta.pm_windows = pm_json.and_then(mbench_score::pm::parse).unwrap_or_default();
    r
}

#[test]
fn pm_windows_give_base_low1_and_p99() {
    let json = std::fs::read_to_string(fx_src("pm").join("pm-windows.json")).unwrap();
    let c = build_card(&[run_with_pm("a", Some(&json))], None);
    assert_eq!(c.scenes[0].low1_fps, Some(50.0));
    assert_eq!(c.scenes[0].p99_ms, Some(20.0));
    assert_eq!(c.scenes[1].low1_fps, Some(20.0));
    assert_eq!(c.scenes[1].p99_ms, Some(50.0));
    // geometric mean of 50 and 20
    assert_eq!(c.low1_fps, Some(31.6));
    let t = render_text(&c);
    assert!(t.contains("1% low: 31.6 fps"), "{t}");
    assert!(t.contains("20.00") && t.contains("50.00"), "{t}");
    assert!(!t.contains("n/a (no frame-time data yet)"));
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["low1_fps"], 31.6);
}

#[test]
fn without_pm_windows_the_low_stays_na() {
    let c = build_card(&[run_with_pm("a", None)], None);
    assert!(c.low1_fps.is_none() && c.scenes.iter().all(|s| s.low1_fps.is_none() && s.p99_ms.is_none()));
    let t = render_text(&c);
    assert!(t.contains("1% low: n/a"), "{t}");
}

#[test]
fn a_scene_without_pm_data_keeps_the_card_na() {
    let json = r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0}}]}"#;
    let c = build_card(&[run_with_pm("a", Some(json))], None);
    assert_eq!(c.scenes[0].low1_fps, Some(50.0));
    assert!(c.scenes[1].low1_fps.is_none() && c.low1_fps.is_none());
}

#[test]
fn pm_parse_is_strict() {
    assert!(mbench_score::pm::parse("{").is_none());
    assert!(mbench_score::pm::parse(r#"{"schema":"other/1","windows":[]}"#).is_none());
    let bad = r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"OK","rendered":{"low1_fps":0.0,"p99_ms":20.0}}]}"#;
    assert_eq!(mbench_score::pm::parse(bad).unwrap().len(), 0);
}

#[test]
fn load_run_reads_pm_windows_json() {
    let d = fx("director-1797090671112");
    mbench_testkit::put(d.parent().unwrap(), "director-1797090671112/pm-windows.json", std::fs::read(fx_src("pm").join("pm-windows.json")).unwrap());
    let r = load_run(&d, None);
    assert_eq!(r.meta.pm_windows.len(), 2);
}

/// R20 S1 (SECST-12): stress positions never enter the main score, the
/// partial check or the 1 % low; they get their own sub-score, and the
/// route hash from `pack-run.json` shows in the result.
#[test]
fn stress_scenes_are_a_sub_score_only() {
    let h = "ab".repeat(32);
    let mut r = run("a", Some(4), vec![win(0, 60.0, &[]), win(1, 120.0, &[]), win(2, 15.0, &[]), win(3, 60.0, &[])]);
    r.meta.stress_positions = vec![2];
    r.meta.route_sha256 = vec![h.clone()];
    let c = build_card(&[r], None);
    // Main: scenes 0, 1, 3 only (geomean 60, 120, 60 = 75.6 fps -> 126.0).
    assert_eq!(c.scenes.iter().map(|s| s.scene).collect::<Vec<_>>(), vec![0, 1, 3]);
    assert_eq!(c.score, Some(126.0));
    assert_eq!(c.stress_scenes.iter().map(|s| s.scene).collect::<Vec<_>>(), vec![2]);
    assert_eq!(c.stress_score, Some(25.0));
    assert_eq!(c.route_sha256, vec![h.clone()]);
    let t = render_text(&c);
    assert!(t.contains("STRESS SUB-SCORE 25.0"), "{t}");
    assert!(t.contains(&format!("route_sha256 {h}")), "{t}");
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["route_sha256"][0], h.as_str());
    // A stress scene with no valid window does not make the main score PARTIAL.
    let mut r = run("b", Some(4), vec![win(0, 60.0, &[]), win(1, 60.0, &[]), win(2, 15.0, &["WINDOW_STALL"]), win(3, 60.0, &[])]);
    r.meta.stress_positions = vec![2];
    let c = build_card(&[r], None);
    assert!(!c.partial);
    assert!(c.missing_scenes.is_empty());
    assert_eq!(c.stress_score, None);
    // Without stress positions nothing changes (scene 2 scores in the main card).
    let c = build_card(&[run("c", Some(3), vec![win(0, 60.0, &[]), win(1, 60.0, &[]), win(2, 60.0, &[])])], None);
    assert_eq!(c.scenes.len(), 3);
    assert_eq!(c.stress_score, None);
}

#[test]
fn pack_run_record_stress_fields_round_trip_and_validate() {
    use mbench_score::record::PackRunRecord;
    let sha = "0".repeat(64);
    let r = PackRunRecord::new("stress-a", &sha, 1, Some(0)).with_stress(vec![2], vec!["cd".repeat(32)]);
    let back = PackRunRecord::parse(&r.to_json()).unwrap();
    assert_eq!(back, r);
    // Older records (no stress fields) still parse; bad values are refused.
    assert!(!PackRunRecord::new("stress-a", &sha, 1, None).to_json().contains("stress_positions"));
    let bad = r.clone().with_stress(vec![64], vec![]);
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
    let bad = r.clone().with_stress(vec![2], vec!["XY".repeat(32)]);
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
}

/// M2: a "My settings" record is personal: the card says so, carries the detected settings, has no
/// comparability key, and the share file shows the `my-settings` preset with a null key.
#[test]
fn my_settings_run_is_personal_and_not_comparable() {
    use mbench_score::record::PackRunRecord;
    let settings: std::collections::BTreeMap<String, String> = [("resolution", "2560x1440"), ("upscaler_mode", "quality")].map(|(k, v)| (k.to_string(), v.to_string())).into();
    let n = RUNS[0];
    let d = fx(n);
    let fixed = PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_fingerprint(Some("1440p-quality-fg-off"), Some("0123456789ab"), Some("30-70"));
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), fixed.to_json().into_bytes());
    let c = build_card(&[load_run(&d, None)], None);
    assert!(!c.personal && c.my_settings.is_empty() && !render_json(&c).contains("personal"));
    let mine = PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_fingerprint(None, Some("0123456789ab"), Some("30-70")).with_my_settings(settings.clone());
    let json = mine.to_json();
    assert_eq!(PackRunRecord::parse(&json), Some(mine.clone()));
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), json.into_bytes());
    let r = load_run(&d, None);
    assert!(r.meta.personal && mbench_score::comparability_key(&r).is_none());
    let c = build_card(&[r], None);
    assert!(c.personal && c.comparability.is_empty());
    assert_eq!(c.my_settings, vec![("resolution".to_string(), "2560x1440".to_string()), ("upscaler_mode".to_string(), "quality".to_string())]);
    let t = render_text(&c);
    assert!(t.contains("Settings mode: My settings (personal, not comparable)") && t.contains("My settings: resolution 2560x1440, upscaler_mode quality") && t.contains("My settings run: personal"));
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["personal"], true);
    let doc = mbench_score::share::from_card(&c, "0123456789abcdef0123456789abcdef");
    assert_eq!(doc.settings.preset.as_deref(), Some("my-settings"));
    assert!(doc.validity.comparability_key.is_none());
    // The record is strict: a personal run with a preset, or a fixed run with settings, is refused.
    let mut bad = mine.clone();
    bad.preset = Some("1440p-quality-fg-off".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
    let mut bad = fixed.clone();
    bad.my_settings = settings;
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
    let mut bad = mine;
    bad.my_settings.insert("path".into(), "C:\\Users".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
}

fn keyed(overlay: Option<bool>) -> RunInput {
    let mut r = run("r", Some(1), vec![win(0, 60.0, &[])]);
    if let Ok(w) = r.result.as_mut() {
        w.game_build = Some(3407);
    }
    r.meta.preset = Some("1440p-quality-fg-off".into());
    r.meta.game_exe_sha12 = Some("0123456789ab".into());
    r.meta.save_bucket = Some("30-70".into());
    r.meta.overlay = overlay;
    r
}

/// A-22: overlay on and off never share a comparability key; an old record without the field keeps its key.
#[test]
fn overlay_is_part_of_the_comparability_key_and_round_trips() {
    use mbench_score::record::PackRunRecord;
    let (on, off, none) = (mbench_score::comparability_key(&keyed(Some(true))), mbench_score::comparability_key(&keyed(Some(false))), mbench_score::comparability_key(&keyed(None)));
    assert!(on.is_some() && off.is_some() && none.is_some());
    assert!(on != off && on != none && off != none);
    assert!(on.unwrap().ends_with("|ov1") && off.unwrap().ends_with("|ov0") && !none.unwrap().contains("|ov"));
    let rec = PackRunRecord::new("ld3-smoke", SHA_A, 1, Some(0)).with_overlay(Some(false));
    assert!(rec.to_json().contains("\"overlay\": false"));
    assert_eq!(PackRunRecord::parse(&rec.to_json()), Some(rec));
    assert!(!PackRunRecord::new("ld3-smoke", SHA_A, 1, Some(0)).to_json().contains("overlay"));
    let c = build_card(&[keyed(Some(true)), keyed(Some(false))], None);
    assert_eq!(c.overlay, vec![true, false]);
}

fn render_cfg() -> mbench_score::render::RenderConfig {
    mbench_score::render::RenderConfig {
        rt: Some("on".into()),
        upscaler: Some("fsr31".into()),
        upscaler_version: Some("4.1.2".into()),
        optiscaler_version: Some("0.9.5-final".into()),
        mode: Some("balanced".into()),
        ratio: Some("0.58".into()),
        internal: Some("1488x832".into()),
        output: Some("2560x1440".into()),
        frame_gen_on: Some(true),
        frame_gen_factor: Some("2x".into()),
        frame_gen_generator: Some("xefg".into()),
        anti_lag: Some("off".into()),
    }
}

fn with_render(mut r: RunInput, rc: mbench_score::render::RenderConfig) -> RunInput {
    r.meta.render_config = Some(rc);
    r
}

/// A Fixed preset whose expectations match `render_cfg()` (1440p, balanced, frame generation on).
fn fixed_match(overlay: Option<bool>) -> RunInput {
    let mut r = keyed(overlay);
    r.meta.preset = Some("1440p-balanced-fg-on".into());
    r
}

/// cardfix: one source of truth for "frame generation was on": the render config (the
/// `Frame generation:` line and the k3 `fg=` token). The layer's FGOutput label (`xefg`,
/// logged also with frame generation off) never decides when a render config exists. Card
/// `frame_gen_on`, the "with frame generation" fps line, the share doc's `frame_gen_on` and
/// the share key's last field agree with the k3 token for off, on and unknown.
#[test]
fn cardfix_frame_gen_state_comes_from_the_render_config_everywhere() {
    for (fg, preset, k3, share_last, on) in [
        (Some(false), "1440p-balanced-fg-off", "|fg=off|", "nofg", false),
        (Some(true), "1440p-balanced-fg-on", "|fg=on|", "fg", true),
        (None, "1440p-balanced-fg-off", "|fg=|", "", false),
    ] {
        let mut r = with_render(fixed_match(Some(true)), mbench_score::render::RenderConfig { frame_gen_on: fg, ..render_cfg() });
        r.meta.preset = Some(preset.into());
        r.meta.frame_gen_output = Some("xefg".into());
        let mut c = build_card(&[r], None);
        assert_eq!((c.frame_gen_on, c.frame_gen_state()), (on, fg), "{fg:?}");
        let key = c.comparability.first().cloned().unwrap_or_else(|| panic!("{fg:?}: no key"));
        assert!(key.starts_with("k3|") && key.contains(k3), "{key}");
        let doc = mbench_score::share::from_card(&c, "0123456789abcdef0123456789abcdef");
        let sk = doc.validity.comparability_key.clone().unwrap();
        assert!(sk.starts_with(&format!("c3|{key}|")), "{sk}");
        assert_eq!(sk.rsplit('|').next(), Some(share_last), "share key last field agrees with {k3}: {sk}");
        assert_eq!(doc.settings.frame_gen_on, on);
        assert_eq!(mbench_score::share::doc_frame_gen_state(&doc), fg);
        let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
        assert_eq!(v["frame_gen_on"], on);
        // The fps line: "with frame generation" only when on (unknown keeps the old test).
        c.rendered_fps = Some(47.0);
        c.frame_gen_fps = Some(47.0);
        let t = render_text(&c);
        assert_eq!(t.contains("| with frame generation 47.0 fps"), on, "{t}");
        assert!(on || t.contains("Rendered fps 47.0 (the score's basis)\n"), "{t}");
        c.frame_gen_fps = Some(60.0);
        let t = render_text(&c);
        assert_eq!(t.contains("| with frame generation 60.0 fps"), fg != Some(false), "{fg:?}: {t}");
    }
    // No render config (an older run): the FGOutput fallback and the old key field are unchanged.
    let mut old = keyed(Some(true));
    old.meta.frame_gen_output = Some("xefg".into());
    let c = build_card(&[old.clone()], None);
    assert!(c.frame_gen_on && c.frame_gen_state() == Some(true));
    assert!(mbench_score::share::from_card(&c, "0123456789abcdef0123456789abcdef").validity.comparability_key.unwrap().ends_with("|fg"));
    old.meta.frame_gen_output = None;
    let c = build_card(&[old], None);
    assert!(!c.frame_gen_on && c.frame_gen_state().is_none());
    assert!(mbench_score::share::from_card(&c, "0123456789abcdef0123456789abcdef").validity.comparability_key.unwrap().ends_with("|nofg"));
}

/// HUD round 1: old records parse with no render config and stay unchanged everywhere.
#[test]
fn old_run_has_no_render_config_and_new_record_round_trips() {
    use mbench_score::record::PackRunRecord;
    let n = RUNS[0];
    let base = PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_fingerprint(Some("1440p-quality-fg-off"), Some("0123456789ab"), Some("30-70"));
    assert!(!base.to_json().contains("render_config"));
    assert!(PackRunRecord::parse(&base.to_json()).unwrap().render_config.is_none());
    let d = fx(n);
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), base.to_json().into_bytes());
    let old = load_run(&d, None);
    assert!(old.meta.render_config.is_none());
    let c = build_card(&[old], None);
    assert!(c.render_config.is_none());
    assert!(!render_json(&c).contains("render_config"));
    assert!(!render_text(&c).contains("Render config"));

    let rc = render_cfg();
    let rec = PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_fingerprint(Some("1440p-quality-fg-off"), Some("0123456789ab"), Some("30-70")).with_render_config(rc.clone());
    assert_eq!(PackRunRecord::parse(&rec.to_json()), Some(rec.clone()));
    let d = fx(n);
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), rec.to_json().into_bytes());
    let new = load_run(&d, None);
    assert_eq!(new.meta.render_config.as_ref(), Some(&rc));
    let c = build_card(&[new], None);
    assert_eq!(c.render_config.as_ref(), Some(&rc));
    let t = render_text(&c);
    assert!(t.contains("Render config: ") && t.contains("Upscaler fsr31 4.1.2 (OptiScaler 0.9.5-final)"), "{t}");
    assert!(t.contains("Ray tracing on") && t.contains("Render resolution 1488x832 > 2560x1440") && t.contains("Frame generation on, 2x, xefg") && t.contains("Anti-Lag 2 off"), "{t}");
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["render_config"]["rt"], "on");
    assert_eq!(v["render_config"]["frame_gen_on"], true);
    // A bad render config is refused by the record parse.
    let mut bad = rec.clone();
    bad.render_config.as_mut().unwrap().output = Some("C:\\Users\\x".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
    let mut bad = rec.clone();
    bad.render_config.as_mut().unwrap().rt = Some("on|evil".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
}

/// HUD round 1: the versioned key separates every render-config field, absent and present
/// differ, overlay/preset/quick still matter, and old runs keep their exact old key.
#[test]
fn render_config_is_part_of_the_comparability_key_fail_closed() {
    let old_key = mbench_score::comparability_key(&keyed(Some(true))).unwrap();
    assert_eq!(old_key, "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1", "old runs keep the legacy key");
    let base = with_render(fixed_match(Some(true)), render_cfg());
    let k = mbench_score::comparability_key(&base).unwrap();
    assert!(k.starts_with("k3|1440p-balanced-fg-on|"), "{k}");
    assert!(k.contains("rt=on|up=fsr31|upv=4.1.2|osv=0.9.5-final|mode=balanced|ratio=0.58|res=1488x832>2560x1440|fg=on|fgx=2x|fgg=xefg|al=off"), "{k}");
    assert_ne!(k, old_key);

    let mut changes: Vec<(&str, mbench_score::render::RenderConfig)> = Vec::new();
    type RenderMut = fn(&mut mbench_score::render::RenderConfig);
    let cases: [(&str, RenderMut); 12] = [
        ("rt", |c| c.rt = Some("off".into())),
        ("upscaler", |c| c.upscaler = Some("dlss".into())),
        ("upscaler_version", |c| c.upscaler_version = Some("3.1.6".into())),
        ("optiscaler_version", |c| c.optiscaler_version = Some("0.9.4".into())),
        ("mode", |c| c.mode = Some("quality".into())),
        ("ratio", |c| c.ratio = Some("0.667".into())),
        ("internal", |c| c.internal = Some("1920x1080".into())),
        ("output", |c| c.output = Some("3840x2160".into())),
        ("frame_gen_on", |c| c.frame_gen_on = Some(false)),
        ("frame_gen_factor", |c| c.frame_gen_factor = Some("4x".into())),
        ("frame_gen_generator", |c| c.frame_gen_generator = Some("fsr".into())),
        ("anti_lag", |c| c.anti_lag = Some("on".into())),
    ];
    for (name, change) in cases {
        let mut rc = render_cfg();
        change(&mut rc);
        changes.push((name, rc));
    }
    for (name, rc) in &changes {
        let other = mbench_score::comparability_key(&with_render(fixed_match(Some(true)), rc.clone()));
        if matches!(*name, "mode" | "output" | "frame_gen_on") {
            assert!(other.is_none(), "{name}: a Fixed-preset mismatch must not be keyed");
            continue;
        }
        let other = other.unwrap();
        assert_ne!(k, other, "{name} changed but the key did not");
        assert!(other.starts_with("k3|"), "{name}: {other}");
    }
    // Absent vs present: every None token is distinct from a present value, and a new run
    // with no observed field still differs from an old run without the versioned key.
    let mut absent = render_cfg();
    absent.rt = None;
    absent.anti_lag = None;
    let absent_key = mbench_score::comparability_key(&with_render(fixed_match(Some(true)), absent.clone())).unwrap();
    assert_ne!(absent_key, k);
    assert!(absent_key.contains("|rt=|") && absent_key.contains("|al="), "{absent_key}");
    // A new run with no observed upscaler or resolution compares with nothing (never the old key).
    assert!(mbench_score::comparability_key(&with_render(keyed(Some(true)), mbench_score::render::RenderConfig::default())).is_none());
    assert!(mbench_score::comparability_key(&with_render(keyed(Some(true)), mbench_score::render::RenderConfig { rt: Some("on".into()), ..Default::default() })).is_none());
    let up_only = mbench_score::comparability_key(&with_render(keyed(Some(true)), mbench_score::render::RenderConfig { upscaler: Some("fsr31".into()), ..Default::default() })).unwrap();
    assert_ne!(up_only, old_key, "a new run never joins the old key version");
    assert!(up_only.contains("|rt=|up=fsr31|") && up_only.contains("|mode=|") && up_only.contains("|res=>|") && up_only.contains("|fg=|") && up_only.contains("|al="), "{up_only}");

    // Overlay, quick, console and preset still separate runs with the same render config.
    let mut ov = with_render(fixed_match(Some(false)), render_cfg());
    assert_ne!(k, mbench_score::comparability_key(&ov).unwrap());
    ov = with_render(fixed_match(Some(true)), render_cfg());
    ov.meta.quick = true;
    assert_ne!(k, mbench_score::comparability_key(&ov).unwrap());
    let mut pr = with_render(fixed_match(Some(true)), render_cfg());
    pr.meta.preset = Some("1440p-performance-fg-off".into());
    assert!(mbench_score::comparability_key(&pr).is_none(), "a preset that contradicts the measured config is not keyed");
    let mut cs = with_render(fixed_match(Some(true)), render_cfg());
    cs.meta.console = Some("series-s".into());
    assert_ne!(k, mbench_score::comparability_key(&cs).unwrap());
}

/// A render-config run with no observed render config prints "Comparability
/// key: n/a" with the reason (the VODKA case: `k3|...|rt=|up=|...|res=>|...`
/// before); F3: a run without a PresentMon cut keeps its exact key, as does a
/// complete run; an old record keeps its legacy key without a cut.
#[test]
fn k3_run_without_render_fields_has_no_key_and_without_pm_cut_keeps_it() {
    let complete = with_render(fixed_match(Some(true)), render_cfg());
    let k = mbench_score::comparability_key(&complete).unwrap();
    assert_eq!(k, "k3|1440p-balanced-fg-on|3407|0123456789ab|30-70|ov1|rt=on|up=fsr31|upv=4.1.2|osv=0.9.5-final|mode=balanced|ratio=0.58|res=1488x832>2560x1440|fg=on|fgx=2x|fgg=xefg|al=off");
    assert!(mbench_score::key_unavailable(&complete).is_none());
    let t = mbench_score::render_text(&build_card(&[complete], None));
    assert!(t.contains(&format!("Comparability key: {k}\n")), "{t}");

    // F3: no PresentMon cut (pm-windows.json absent, or no OK window): the key stays, byte-identical.
    let mut no_pm = with_render(fixed_match(Some(true)), render_cfg());
    no_pm.meta.pm_windows.clear();
    assert_eq!(mbench_score::comparability_key(&no_pm).as_deref(), Some(k.as_str()));
    assert!(mbench_score::key_unavailable(&no_pm).is_none());
    let card = build_card(&[no_pm], None);
    assert!(mbench_score::render_text(&card).contains(&format!("Comparability key: {k}\n")));
    assert!(mbench_score::share::from_card(&card, "0123456789abcdef0123456789abcdef").validity.comparability_key.is_some());
    let uncovered = r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"PM_WINDOW_UNCOVERED","rendered":null,"displayed":null}]}"#;
    let mut unc = with_render(fixed_match(Some(true)), render_cfg());
    unc.meta.pm_windows = mbench_score::pm::parse(uncovered).unwrap();
    assert_eq!(mbench_score::comparability_key(&unc).as_deref(), Some(k.as_str()));

    // Empty render fields: the VODKA record (mode, frame generation off, generator only).
    let vodka = mbench_score::render::RenderConfig { mode: Some("balanced".into()), frame_gen_on: Some(false), frame_gen_generator: Some("xess".into()), ..Default::default() };
    let mut v = with_render(keyed(Some(true)), vodka);
    v.meta.preset = Some("1440p-balanced-fg-off".into());
    assert!(mbench_score::comparability_key(&v).is_none());
    assert_eq!(mbench_score::key_unavailable(&v), Some(mbench_score::KEY_NA_NO_RENDER));
    let t = mbench_score::render_text(&build_card(&[v], None));
    assert!(t.contains("Comparability key: n/a (render config not observed (upscaler and resolutions empty): compare with nothing)\n"), "{t}");
    assert!(!t.contains("k3|"), "{t}");

    // F2: a run already missing preset, build, exe hash or save bucket keeps the original reason.
    for strip in 0..4 {
        let mut m = with_render(fixed_match(Some(true)), mbench_score::render::RenderConfig::default());
        m.meta.pm_windows.clear();
        match strip {
            0 => m.meta.preset = None,
            1 => m.meta.game_exe_sha12 = None,
            2 => m.meta.save_bucket = None,
            _ => m.result.as_mut().unwrap().game_build = None,
        }
        assert_eq!(mbench_score::key_unavailable(&m), None, "{strip}");
        let t = mbench_score::render_text(&build_card(&[m], None));
        assert!(t.contains("Comparability key: n/a (preset, build, exe hash or save bucket missing: compare with nothing)\n"), "{strip}: {t}");
    }

    // An old record without a render config keeps its legacy key with no cut.
    let old = keyed(Some(true));
    assert!(old.meta.pm_windows.is_empty());
    assert_eq!(mbench_score::comparability_key(&old).unwrap(), "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1");
    // A personal run keeps its own n/a reason.
    let mut p = with_render(fixed_match(Some(true)), render_cfg());
    p.meta.personal = true;
    p.meta.pm_windows.clear();
    assert!(mbench_score::render_text(&build_card(&[p], None)).contains("n/a (My settings run"));
}

/// S-OPTI: a run's frame generation is stated once, from its render config, in one wording:
/// the `Frame generation:` line repeats the Render config row's phrase (a VODKA record used to
/// print "Frame generation off, xess" there and "Frame generation: unknown" here). A run
/// without a render config keeps the layer-log line. Keys are unchanged.
#[test]
fn frame_generation_has_one_source_and_one_wording() {
    let vodka = mbench_score::render::RenderConfig { mode: Some("balanced".into()), frame_gen_on: Some(false), frame_gen_generator: Some("xess".into()), ..Default::default() };
    let mut v = with_render(keyed(Some(true)), vodka.clone());
    v.meta.preset = Some("1440p-balanced-fg-off".into());
    let t = mbench_score::render_text(&build_card(&[v], None));
    assert!(t.contains("Frame generation off, xess") && t.contains("Frame generation: off, xess\n"), "{t}");
    assert!(!t.contains("Frame generation: unknown"), "{t}");
    assert_eq!(vodka.frame_gen_text().as_deref(), Some("off, xess"));
    // On: the same phrase plus the fps note.
    let on = with_render(fixed_match(Some(true)), render_cfg());
    let k = mbench_score::comparability_key(&on);
    let t = mbench_score::render_text(&build_card(&[on], None));
    assert!(t.contains("Frame generation on, 2x, xefg") && t.contains("Frame generation: on, 2x, xefg; meter fps may be output fps"), "{t}");
    assert!(k.is_some_and(|k| t.contains(&format!("Comparability key: {k}\n"))));
    // Not observed in a render config: "unknown" in both forms ("-" in the row).
    let none = with_render(keyed(Some(true)), mbench_score::render::RenderConfig { mode: Some("balanced".into()), ..Default::default() });
    let t = mbench_score::render_text(&build_card(&[none], None));
    assert!(t.contains("Frame generation -") && t.contains("Frame generation: unknown\n"), "{t}");
    // An old record without a render config keeps the layer-log line.
    let t = mbench_score::render_text(&build_card(&[keyed(Some(true))], None));
    assert!(t.contains("Frame generation: "), "{t}");
}

/// HUD round 1: share keys bump to c3 for render-config cards, old cards stay c2, and the
/// mbench-share/4 document shape is unchanged (round-trips and validates).
#[test]
fn share_key_version_bumps_with_render_config_and_old_keys_stay_c2() {
    use mbench_score::share;
    let rc = render_cfg();
    let card = build_card(&[with_render(fixed_match(Some(true)), rc.clone())], None);
    let doc = share::from_card(&card, "0123456789abcdef0123456789abcdef");
    let key = doc.validity.comparability_key.clone().unwrap();
    assert!(key.starts_with("c3|k3|"), "{key}");
    assert!(key.contains("rt=on") && key.contains("up=fsr31"), "{key}");
    let json = share::to_json(&doc);
    assert_eq!(share::parse(&json).as_ref(), Some(&doc));

    let mut rc2 = rc.clone();
    rc2.rt = Some("off".into());
    let doc2 = share::from_card(&build_card(&[with_render(fixed_match(Some(true)), rc2)], None), "0123456789abcdef0123456789abcdef");
    assert_ne!(doc.validity.comparability_key, doc2.validity.comparability_key);

    let old = build_card(&[keyed(Some(true))], None);
    let odoc = share::from_card(&old, "0123456789abcdef0123456789abcdef");
    let okey = odoc.validity.comparability_key.clone().unwrap();
    assert!(okey.starts_with("c2|1440p-quality-fg-off|"), "{okey}");
    assert_eq!(share::parse(&share::to_json(&odoc)).as_ref(), Some(&odoc));
    // Only the exact "k3|" version prefix bumps the share key, not a legacy preset that starts with "k3".
    let mut legacy = old;
    legacy.comparability = vec!["k3legacy|3407|0123456789ab|30-70".into()];
    let ldoc = share::from_card(&legacy, "0123456789abcdef0123456789abcdef");
    assert!(ldoc.validity.comparability_key.unwrap().starts_with("c2|k3legacy|"));
}

/// FIX C: a Fixed-preset run whose observed render config contradicts the preset gets a
/// clear warning and is not in the Fixed comparability class; matching runs stay k3; runs
/// without a render config keep their legacy key.
#[test]
fn fixed_preset_vs_measured_render_config_mismatch_warns_and_unkeys() {
    let base = with_render(fixed_match(Some(true)), render_cfg());
    let k = mbench_score::comparability_key(&base).expect("matching run stays keyed");
    assert!(k.starts_with("k3|1440p-balanced-fg-on|"));

    // Frame generation on while the preset says off (the HUD round-1 live case).
    let mut off = with_render(keyed(Some(true)), render_cfg());
    off.meta.preset = Some("1440p-balanced-fg-off".into());
    assert!(mbench_score::comparability_key(&off).is_none());
    let d = mbench_score::render::preset_mismatch("1440p-balanced-fg-off", &render_cfg());
    assert!(d.iter().any(|x| x.contains("frame generation on") && x.contains("preset says off")), "{d:?}");

    // Mode mismatch.
    let mut mode = render_cfg();
    mode.mode = Some("quality".into());
    assert!(mbench_score::comparability_key(&with_render(fixed_match(Some(true)), mode.clone())).is_none());
    assert_eq!(mbench_score::render::preset_mismatch("1440p-balanced-fg-on", &mode), vec!["upscaler mode quality (preset says balanced)".to_string()]);

    // Resolution mismatch.
    let mut res = render_cfg();
    res.output = Some("1920x1080".into());
    assert!(mbench_score::comparability_key(&with_render(fixed_match(Some(true)), res.clone())).is_none());
    assert!(mbench_score::render::preset_mismatch("1440p-balanced-fg-on", &res)[0].contains("output resolution 1920x1080 (preset says 2560x1440)"));

    // An absent observed field does not mismatch.
    let mut partial = render_cfg();
    partial.output = None;
    assert!(mbench_score::comparability_key(&with_render(fixed_match(Some(true)), partial)).is_some());

    // Absent render_config: the old run keeps its legacy key unchanged.
    let old = keyed(Some(true));
    assert_eq!(mbench_score::comparability_key(&old).unwrap(), "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1");

    // Card copy text contains the code and the warning; the key is reported as n/a.
    let card = build_card(&[off], None);
    let t = mbench_score::render_text(&card);
    assert!(t.contains("PRESET_RENDER_MISMATCH"), "{t}");
    assert!(t.contains("preset 1440p-balanced-fg-off") && t.contains("measured frame generation on (preset says off)"), "{t}");
    assert!(t.contains("not counted in the Fixed comparability class"), "{t}");
    let v: serde_json::Value = serde_json::from_str(&mbench_score::render_json(&card)).unwrap();
    assert_eq!(v["comparability"].as_array().unwrap().len(), 0);
    // Share: no comparability key (never in a leaderboard group), still a valid measurement.
    let doc = mbench_score::share::from_card(&card, "0123456789abcdef0123456789abcdef");
    assert!(doc.validity.comparability_key.is_none());
    assert!(doc.validity.valid);
    assert_eq!(mbench_score::share::parse(&mbench_score::share::to_json(&doc)).as_ref(), Some(&doc));
}

/// A-3: the record carries the code word only, and the card and text show it.
#[test]
fn game_crashed_flag_reaches_record_and_card() {
    use mbench_score::record::PackRunRecord;
    let rec = PackRunRecord::new("ld3-smoke", SHA_A, 1, Some(0)).with_game_crash(Some("0xc0000005".into()));
    assert_eq!(PackRunRecord::parse(&rec.to_json()), Some(rec.clone()));
    let mut bad = rec.clone();
    bad.game_crashed = Some("larp-image.dll+0x1 at C:\\Users\\x".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none(), "only a code word is accepted");
    let mut r = keyed(Some(true));
    r.meta.game_crashed = rec.game_crashed.clone();
    let c = build_card(&[r], None);
    assert_eq!(c.game_crashed, vec!["0xc0000005".to_string()]);
    assert!(render_text(&c).contains("GAME_CRASHED") && render_json(&c).contains("game_crashed"));
    assert!(!render_json(&build_card(&[keyed(None)], None)).contains("game_crashed"));
}

/// g9c: a run that died in a graphics driver before the scene armed gets one plain headline in
/// the card text; the crash codes stay in the JSON.
#[test]
fn crash_before_start_is_one_headline_and_keeps_the_codes() {
    use mbench_score::record::{CrashBeforeStart, PackRunRecord};
    let b = CrashBeforeStart { class: "graphics driver".into(), exit_code: Some(-1073741819) };
    let rec = PackRunRecord::new("v02-drive", SHA_A, 1, Some(0)).with_game_crash(Some("0xc0000005".into())).with_crash_before_start(Some(b.clone()));
    assert_eq!(PackRunRecord::parse(&rec.to_json()), Some(rec.clone()));
    assert!(rec.to_json().contains("\"crash_before_start\""));
    let mut bad = rec.clone();
    bad.crash_before_start = Some(CrashBeforeStart { class: "amdxc64.dll".into(), exit_code: None });
    assert!(PackRunRecord::parse(&bad.to_json()).is_none(), "only the closed class is accepted");
    assert_eq!(PackRunRecord::new("v02-drive", SHA_A, 1, Some(0)).with_crash_before_start(bad.crash_before_start.clone()).crash_before_start, None);
    let mut r = run("r", Some(1), vec![]);
    r.meta.game_crashed = Some("0xc0000005".into());
    r.meta.crash = Some(mbench_score::crash::Crash { code: mbench_score::crash::GAME_CRASH, stall_s: None, stall_at: None, crash_at: None, exception: Some("0xc0000005".into()) });
    r.meta.crash_before_start = Some(b);
    let c = build_card(&[r.clone()], None);
    let t = render_text(&c);
    assert!(t.contains("GAME_CRASHED_BEFORE_START: the game build crashed before the benchmark started; this is inside the game build, not the benchmark (crash in the graphics driver, exit code -1073741819)\n"), "{t}");
    assert!(!t.contains("RUN ENDED EARLY") && !t.contains("GAME_CRASHED: the game logged"), "one headline, not the pile: {t}");
    let j = render_json(&c);
    assert!(j.contains("\"game_crashed\"") && j.contains("GAME_CRASH") && j.contains("\"crash_before_start\""), "{j}");
    // Without the facts the old lines stay.
    r.meta.crash_before_start = None;
    let t = render_text(&build_card(&[r], None));
    assert!(t.contains("RUN ENDED EARLY: GAME_CRASH") && t.contains("GAME_CRASHED: the game logged") && !t.contains("BEFORE_START"));
}

/// g9c + merge (b): one exe-name field (`engine_exe`). The exe hash label names the recorded
/// engine of a generic (inferred) run, `larp.exe` otherwise (a launcher runtime hashes the
/// copy's larp.exe); the "Game program" row names `engine_exe` for every run that has it.
/// Allow-listed on write and on read; a record with the earlier `game_exe_name` reads as a fallback.
#[test]
fn exe_label_names_the_recorded_engine() {
    use mbench_score::record::PackRunRecord;
    let t = render_text(&build_card(&[keyed(None)], None));
    assert!(t.contains("Game exe (larp.exe) sha256, first 12: 0123456789ab"), "{t}");
    let mut r = keyed(None);
    r.meta.engine_exe = Some("vespera.exe".into());
    r.meta.launch_inferred = true;
    let t = render_text(&build_card(&[r.clone()], None));
    assert!(t.contains("Game exe (vespera.exe) sha256, first 12: 0123456789ab") && t.contains("Game program: vespera.exe") && !t.contains("larp.exe"), "{t}");
    // A launcher runtime's run: the hash is of larp.exe, the program row names the engine.
    let mut rt = keyed(None);
    rt.meta.engine_exe = Some("vodka.exe".into());
    let t = render_text(&build_card(&[rt], None));
    assert!(t.contains("Game exe (larp.exe) sha256") && t.contains("Game program: vodka.exe"), "{t}");
    r.meta.engine_exe = Some("C:\\x\\vespera.exe".into());
    assert!(render_text(&build_card(&[r], None)).contains("Game exe (larp.exe)"), "a path is never printed");
    let rec = PackRunRecord::new("v02-drive", SHA_A, 1, Some(0)).with_engine_exe(Some("vespera.exe"));
    assert_eq!(PackRunRecord::parse(&rec.to_json()), Some(rec.clone()));
    let j: serde_json::Value = serde_json::from_str(&rec.to_json()).unwrap();
    assert!(j["engine_exe"] == "vespera.exe" && !rec.to_json().contains("game_exe_name"), "one field, named engine_exe");
    assert_eq!(PackRunRecord::new("v02-drive", SHA_A, 1, Some(0)).with_engine_exe(Some("..\\Users\\x.exe")).engine_exe, None);
    assert_eq!(PackRunRecord::new("v02-drive", SHA_A, 1, Some(0)).with_engine_exe(Some("Vespera.EXE")).engine_exe.as_deref(), Some("vespera.exe"), "folded to lower case");
    for odd in ["..\\x.exe", "C:/x/vespera.exe", "vespera.exe:ads", "v\u{e9}spera.exe", "x.ex"] {
        for field in ["engine_exe", "game_exe_name"] {
            let mut v: serde_json::Value = serde_json::from_str(&rec.to_json()).unwrap();
            v.as_object_mut().unwrap().remove("engine_exe");
            v[field] = serde_json::json!(odd);
            assert!(PackRunRecord::parse(&v.to_string()).is_none(), "{field}={odd} refused on read");
        }
    }
    // The earlier field name (this branch's test runs before the merge) reads as a fallback.
    let mut v: serde_json::Value = serde_json::from_str(&rec.to_json()).unwrap();
    v.as_object_mut().unwrap().remove("engine_exe");
    v["game_exe_name"] = serde_json::json!("vespera.exe");
    let old = PackRunRecord::parse(&v.to_string()).expect("an older record reads");
    assert_eq!((old.engine_exe.as_deref(), old.engine_exe_name()), (None, Some("vespera.exe")));
    assert!(!old.to_json().contains("game_exe_name"), "never written again");
    let n = "director-1797091714343";
    let d = fx(n);
    v["launch_facts"] = serde_json::json!("inferred");
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), v.to_string().into_bytes());
    let c = build_card(&[load_run(&d, None)], None);
    assert_eq!((c.engine_exe.clone(), c.game_exe_name.clone()), (vec!["vespera.exe".to_string()], vec!["vespera.exe".to_string()]));
}

/// A-4: the per-window budget fall comes from the play.log memory lines and reaches the scene row.
#[test]
fn vram_drop_per_window_from_budget_lines() {
    use mbench_score::window::{budget_dropped, parse_budgets};
    let mem = |t: &str, b: u32| format!("2026-12-13T19:00:{t}Z  INFO larp_gpu::host:   card memory, the system's count: the card's own in use 9000 MB of a budget of {b} MB, the PC's shared with the card in use 100 MB of 8000 MB\n");
    let log = [mem("10.000000", 12000), mem("15.000000", 11900), mem("20.000000", 11000), mem("25.000000", 11000), "2026-12-13T19:00:26.000000Z  INFO other: nothing\n".to_string()].concat();
    let b = parse_budgets(&log);
    assert_eq!(b.iter().map(|x| x.1).collect::<Vec<_>>(), vec![12000, 11900, 11000, 11000]);
    let t0 = b[0].0;
    assert!(budget_dropped(&b, t0, t0 + 20_000), "12000 -> 11000 is more than 5 %");
    assert!(!budget_dropped(&b, t0, t0 + 6_000), "12000 -> 11900 is not");
    assert!(!budget_dropped(&b, t0 + 100_000, t0 + 200_000), "no samples inside");
    let mut w = win(1, 60.0, &[]);
    w.vram_drop = true;
    let c = build_card(&[run("r", Some(2), vec![win(0, 60.0, &[]), w])], None);
    assert!(!c.scenes[0].vram_drop && c.scenes[1].vram_drop);
    assert!(render_text(&c).contains("VRAM_DROP: scene 1") && render_json(&c).contains("vram_drop"));
}

// ---------------------------------------------------------------- R32 M1-M8

use mbench_score::metrics::{CrowdBand, LightDelta, MotionMeta, VramHeadroom};
use mbench_score::record::SceneMeta;
use mbench_score::still::StillStats;

fn meta_run(label: &str, armed: Option<u32>, ws: Vec<WindowFps>, meta: RunMeta) -> RunInput {
    RunInput { label: label.into(), result: Ok(RunWindows { windows: ws, run_exclusions: vec![], armed_scenes: armed, game_build: None, skipped: Vec::new() }), meta }
}

fn motion_sample() -> MotionMeta {
    MotionMeta {
        yaw_span_deg: 120.0,
        angular_rate_mean_deg_s: 1.5,
        angular_rate_max_deg_s: 1.5,
        translation_mean_mps: 0.0,
        translation_max_mps: 0.0,
        fov_min_deg: 50.0,
        fov_max_deg: 50.0,
        path_s: 120.0,
        window_s: 60,
    }
}

#[test]
fn r32_m1_m2_pm_fields_parse_and_reach_the_scene() {
    let old = r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"p50_ms":16.6}}]}"#;
    let w = mbench_score::pm::parse(old).unwrap();
    assert_eq!((w[0].p50_ms, w[0].p90_ms, w[0].low_1s_fps), (Some(16.6), None, None));
    let new = r#"{"schema":"mbench-pmwindows/1","windows":[
      {"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"p50_ms":16.0,"p90_ms":28.0,"p95_ms":30.0,"p999_ms":40.0,"min_frame_fps":25.0,"pct_gt_33ms":2.5,"pct_gt_50ms":1.0,"low_1s_fps":44.0}},
      {"scene":0,"status":"OK","rendered":{"low1_fps":52.0,"p99_ms":19.0,"p50_ms":18.0,"p90_ms":26.0,"p95_ms":29.0,"p999_ms":38.0,"min_frame_fps":26.0,"pct_gt_33ms":1.5,"pct_gt_50ms":0.5,"low_1s_fps":42.0}},
      {"scene":1,"status":"OK","rendered":{"low1_fps":30.0,"p99_ms":33.3,"p50_ms":33.0,"p90_ms":34.0,"p95_ms":35.0,"p999_ms":36.0,"min_frame_fps":27.0,"pct_gt_33ms":101.0,"pct_gt_50ms":-1.0,"low_1s_fps":0.0}}]}"#;
    let w = mbench_score::pm::parse(new).unwrap();
    assert_eq!(w.len(), 3);
    assert_eq!((w[2].pct_gt_33ms, w[2].pct_gt_50ms, w[2].low_1s_fps), (None, None, None), "out-of-range values are dropped");
    let mut r = run("a", Some(2), vec![win(0, 60.0, &[]), win(1, 30.0, &[])]);
    r.meta.pm_windows = w;
    let c = build_card(&[r], None);
    let s = &c.scenes[0];
    assert_eq!((s.p50_ms, s.p90_ms, s.p95_ms, s.p999_ms), (Some(17.0), Some(27.0), Some(29.5), Some(39.0)));
    assert_eq!((s.min_frame_fps, s.pct_gt_33ms, s.pct_gt_50ms, s.low_1s_fps), (Some(25.5), Some(2.0), Some(0.8), Some(43.0)));
    assert!(c.scenes[1].pct_gt_33ms.is_none() && c.scenes[1].pct_gt_50ms.is_none() && c.scenes[1].low_1s_fps.is_none());
    let t = render_text(&c);
    assert!(t.contains("scene 0 frame times:") && t.contains("p99.9 39.00 ms") && t.contains("1 s low 43.0 fps"), "{t}");
    let j = render_json(&c);
    assert!(j.contains("\"p90_ms\": 27.0") && j.contains("\"low_1s_fps\": 43.0") && j.contains("\"pct_gt_33ms\": 2.0"), "{j}");
}

#[test]
fn r32_m3_still_stats_and_warnings() {
    let still = |mean, lt8, gt250| StillStats { mean_luma: mean, frac_lt8: lt8, frac_gt250: gt250, frac_saturated_bright: 0.0, frame_gen_on: None };
    let meta = RunMeta {
        scene_meta: vec![
            SceneMeta { scene: 0, time_min: Some(22 * 60), population: None, pair: None, motion: None },
            SceneMeta { scene: 1, time_min: Some(22 * 60), population: None, pair: None, motion: None },
            SceneMeta { scene: 2, time_min: Some(12 * 60), population: None, pair: None, motion: None },
        ],
        stills: [(0, still(5.0, 0.99, 0.0)), (1, still(80.0, 0.1, 0.30)), (2, still(20.0, 0.2, 0.0))].into_iter().collect(),
        frame_gen_output: Some("nofg".into()),
        ..RunMeta::default()
    };
    let r = meta_run("a", Some(4), vec![win(0, 60.0, &[]), win(1, 60.0, &[]), win(2, 60.0, &[]), win(3, 60.0, &[])], meta);
    let c = build_card(&[r], None);
    assert!(c.scenes[0].warnings.contains(&"NIGHT_BLIND"));
    assert!(c.scenes[1].warnings.contains(&"NIGHT_CLIPPED"));
    assert!(c.scenes[2].warnings.contains(&"DAY_TOO_DARK"));
    assert!(c.scenes[3].still.is_none() && c.scenes[3].warnings.is_empty(), "missing still is graceful");
    let st = c.scenes[0].still.as_ref().unwrap();
    assert_eq!((st.mean_luma, st.frac_lt8, st.frame_gen_on), (5.0, 0.99, Some(false)));
    let j = render_json(&c);
    assert!(j.contains("\"warnings\": [\n      \"NIGHT_BLIND\"") || j.contains("\"NIGHT_BLIND\""), "{j}");
    assert!(j.contains("\"frame_gen_on\": false") && !j.contains("\"still\": null"), "{j}");
    let t = render_text(&c);
    assert!(t.contains("WARNINGS: scene 0: NIGHT_BLIND") && t.contains("scene 1 still:"), "{t}");
}

/// cardfix item 1: the still line's FG tag uses the same state as the card's
/// `Frame generation:` line (the render config), never the layer's `FGOutput`
/// (which names the generator, `fsr`, also with frame generation off). Text,
/// JSON card and share document agree; FG off, FG on and unknown; a run
/// without a render config keeps the old layer fallback.
#[test]
fn cardfix_still_fg_tag_follows_the_frame_generation_line() {
    let still = |tag| StillStats { mean_luma: 133.5, frac_lt8: 0.0, frac_gt250: 0.0, frac_saturated_bright: 0.002, frame_gen_on: tag };
    let card_for = |rc: Option<Option<bool>>, stored: Option<bool>| {
        let meta = RunMeta {
            stills: [(0, still(stored))].into_iter().collect(),
            frame_gen_output: Some("fsr".into()),
            render_config: rc.map(|fg| mbench_score::render::RenderConfig { frame_gen_on: fg, frame_gen_generator: Some("fsr".into()), ..Default::default() }),
            ..RunMeta::default()
        };
        build_card(&[meta_run("a", Some(1), vec![win(0, 47.0, &[])], meta)], None)
    };
    for (rc, stored, want, word, line) in [
        (Some(Some(false)), None, Some(false), "FG off", "Frame generation: off, fsr\n"),
        // A stored tag (an older card's run input) never overrides the render config.
        (Some(Some(false)), Some(true), Some(false), "FG off", "Frame generation: off, fsr\n"),
        (Some(Some(true)), None, Some(true), "FG on", "Frame generation: on, fsr;"),
        (Some(Some(true)), Some(false), Some(true), "FG on", "Frame generation: on, fsr;"),
        (Some(None), None, None, "FG unknown", "Frame generation: unknown\n"),
        (Some(None), Some(true), None, "FG unknown", "Frame generation: unknown\n"),
    ] {
        let c = card_for(rc, stored);
        let st = c.scenes[0].still.as_ref().unwrap();
        assert_eq!(st.frame_gen_on, want, "{rc:?} {stored:?}");
        let t = render_text(&c);
        assert!(t.contains(&format!("scene 0 still: mean luma 133.5, dark 0.000, bright 0.000, saturated-bright 0.002, {word}\n")), "{t}");
        assert!(t.contains(line), "{t}");
        let j: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
        assert_eq!(j["scenes"][0]["still"]["frame_gen_on"], want.map_or(serde_json::Value::Null, serde_json::Value::Bool), "{rc:?}");
        let share: serde_json::Value = serde_json::from_str(&mbench_score::share::to_json(&mbench_score::share::from_card(&c, "00000000000000000000000000000000"))).unwrap();
        let sh = share["result"]["scenes"][0]["still"]["frame_gen_on"].clone();
        assert_eq!(sh, want.map_or(serde_json::Value::Null, serde_json::Value::Bool), "share twin {rc:?}: {share}");
    }
    // No render config (an older run): the layer fallback is unchanged.
    let c = card_for(None, None);
    assert_eq!(c.scenes[0].still.as_ref().unwrap().frame_gen_on, Some(true));
    assert!(render_text(&c).contains(", FG on\n"));
}

fn still_fixture(mean: f64, gt250: f64) -> StillStats {
    StillStats { mean_luma: mean, frac_lt8: 0.0, frac_gt250: gt250, frac_saturated_bright: 0.0, frame_gen_on: None }
}

const PAIR_A: &str = "0123456789ab";
const PAIR_B: &str = "ba9876543210";

fn pair_run(label: &str, scene: u32, time_min: u16, pair: &str, still: Option<StillStats>) -> RunInput {
    let meta = RunMeta {
        scene_meta: vec![SceneMeta { scene, time_min: Some(time_min), population: None, pair: Some(pair.into()), motion: None }],
        stills: still.map(|s| (scene, s)).into_iter().collect(),
        ..RunMeta::default()
    };
    meta_run(label, Some(scene + 1), vec![win(scene, 60.0, &[])], meta)
}

#[test]
fn r32_m4_day_night_pairing_and_light_delta_low() {
    let day = pair_run("day", 0, 12 * 60, PAIR_A, Some(still_fixture(40.0, 0.05)));
    let night = pair_run("night", 1, 22 * 60, PAIR_A, Some(still_fixture(20.0, 0.15)));
    let c = build_card(&[day.clone(), night.clone()], None);
    assert_eq!(c.light_deltas.len(), 1);
    let d = &c.light_deltas[0];
    assert_eq!((d.pair.as_str(), d.day_scene, d.night_scene), (PAIR_A, 0, 1));
    assert!((d.mean_luma_ratio - 0.5).abs() < 1e-9 && (d.bright_pixel_delta - 0.10).abs() < 1e-9, "{d:?}");
    assert!(c.scenes.iter().find(|s| s.scene == 1).unwrap().warnings.contains(&"LIGHT_DELTA_LOW"));
    assert!(!c.scenes.iter().find(|s| s.scene == 0).unwrap().warnings.contains(&"LIGHT_DELTA_LOW"));
    assert!(render_text(&c).contains("LIGHT_DELTA_LOW"));
    assert!(render_text(&c).contains("night scene 2 / day scene 1"), "1-based scene numbers like the launcher: {}", render_text(&c));
    // P4: the warning compares the raw ratio (114.96 / 100 = 1.1496 < 1.15), even though the stored ratio rounds to 1.15.
    let edge_night = pair_run("night", 1, 22 * 60, PAIR_A, Some(still_fixture(114.96, 0.0)));
    let edge_day = pair_run("day", 0, 12 * 60, PAIR_A, Some(still_fixture(100.0, 0.0)));
    let c = build_card(&[edge_day, edge_night], None);
    assert_eq!(c.light_deltas[0].mean_luma_ratio, 1.15);
    assert!(c.scenes.iter().find(|s| s.scene == 1).unwrap().warnings.contains(&"LIGHT_DELTA_LOW"));
    // Ratio 1.2 is not low.
    let ok_night = pair_run("night", 1, 22 * 60, PAIR_A, Some(still_fixture(48.0, 0.05)));
    let c = build_card(&[day.clone(), ok_night], None);
    assert_eq!(c.light_deltas.len(), 1);
    assert!(!c.scenes.iter().find(|s| s.scene == 1).unwrap().warnings.contains(&"LIGHT_DELTA_LOW"));
    // Unpaired pair hashes or one missing still: silently skipped.
    let unpaired = pair_run("night", 1, 22 * 60, PAIR_B, Some(still_fixture(20.0, 0.15)));
    let c = build_card(&[day.clone(), unpaired], None);
    assert!(c.light_deltas.is_empty() && c.scenes.iter().all(|s| !s.warnings.contains(&"LIGHT_DELTA_LOW")));
    let missing = pair_run("night", 1, 22 * 60, PAIR_A, None);
    let c = build_card(&[day.clone(), missing], None);
    assert!(c.light_deltas.is_empty());
    // A day-day pair is not paired either.
    let day2 = pair_run("day2", 1, 14 * 60, PAIR_A, Some(still_fixture(30.0, 0.0)));
    assert!(build_card(&[day, day2], None).light_deltas.is_empty());
}

fn crowd_run(population: &str, peds: u32, vehicles: u32) -> RunInput {
    let meta = RunMeta {
        scene_meta: vec![SceneMeta { scene: 0, time_min: Some(12 * 60), population: Some(CrowdBand::from_token(population).unwrap()), pair: None, motion: None }],
        ..RunMeta::default()
    };
    let mut w = win(0, 60.0, &[]);
    w.crowd = Some(window::WindowCrowd { peds: [0, peds, peds], vehicles: [0, vehicles, vehicles], samples: Some(10) });
    meta_run("r", Some(1), vec![w], meta)
}

#[test]
fn r32_m5_crowd_bands() {
    let warn = |pop: &str, peds: u32, vehicles: u32| build_card(&[crowd_run(pop, peds, vehicles)], None).scenes[0].warnings.clone();
    assert!(warn("sterile", 0, 0).contains(&"CROWD_IN_BAND"));
    assert!(warn("sterile", 3, 2).contains(&"CROWD_HIGH"));
    assert!(warn("populated-1", 0, 2).contains(&"CROWD_LOW"));
    assert!(warn("populated-1", 10, 7).contains(&"CROWD_IN_BAND"));
    assert!(warn("populated-1", 16, 20).contains(&"CROWD_IN_BAND"), "overnight day city-pan-1 (36)");
    assert!(warn("populated-1", 30, 31).contains(&"CROWD_HIGH"));
    assert!(warn("populated-3", 4, 15).contains(&"CROWD_IN_BAND"), "overnight day city-pan-3 (19)");
    assert!(warn("populated-3", 6, 5).contains(&"CROWD_LOW"));
    assert!(warn("populated-3", 18, 22).contains(&"CROWD_IN_BAND"));
    assert!(warn("populated-3", 100, 51).contains(&"CROWD_HIGH"));
    // No expected band: no crowd warning.
    let mut r = run("a", Some(1), vec![win(0, 60.0, &[])]);
    r.result.as_mut().unwrap().windows[0].crowd = Some(window::WindowCrowd { peds: [0, 0, 0], vehicles: [0, 0, 0], samples: Some(5) });
    assert!(build_card(&[r], None).scenes[0].warnings.is_empty());
}

#[test]
fn r32_m6_motion_metadata_reaches_the_scene() {
    let meta = RunMeta {
        scene_meta: vec![SceneMeta { scene: 0, time_min: Some(12 * 60), population: Some(CrowdBand::Sterile), pair: Some(PAIR_A.into()), motion: Some(motion_sample()) }],
        ..RunMeta::default()
    };
    let c = build_card(&[meta_run("a", Some(1), vec![win(0, 60.0, &[])], meta)], None);
    assert_eq!(c.scenes[0].motion.as_ref(), Some(&motion_sample()));
    let j = render_json(&c);
    assert!(j.contains("\"yaw_span_deg\": 120.0") && j.contains("\"path_s\": 120.0") && j.contains("\"window_s\": 60"), "{j}");
    let t = render_text(&c);
    assert!(t.contains("scene 0 motion: yaw span 120.0 deg") && t.contains("path 120.0 s / window 60 s"), "{t}");
    let c = build_card(&[run("a", Some(1), vec![win(0, 60.0, &[])])], None);
    assert!(c.scenes[0].motion.is_none() && !render_json(&c).contains("\"motion\""));
}

#[test]
fn r32_m7_vram_headroom_parse_compute_and_card() {
    use mbench_score::window::{parse_memory, vram_headroom};
    let line = |t: &str, used: u32, budget: u32| format!("2026-12-15T08:00:{t}.000000Z  INFO larp_gpu::host:   card memory, the system's count: the card's own in use {used} MB of a budget of {budget} MB, the PC's shared with the card in use 235 MB of 15132 MB\n");
    let text = [line("00", 900, 1000), line("05", 950, 1000), line("10", 920, 1000), line("15", 800, 1000), "garbage\n".to_string()].concat();
    let mem = parse_memory(&text);
    assert_eq!(mem.len(), 4);
    assert_eq!((mem[0].1, mem[0].2), (900, 1000));
    let t0 = mem[0].0;
    let h = vram_headroom(&mem, t0, t0 + 15_000).unwrap();
    assert_eq!((h.peak_used_mb, h.min_budget_mb, h.samples), (950, 1000, 4));
    assert_eq!(h.peak_pct, 95.0);
    // Samples at +0 (+900), +5 (+950), +10 (+920), +15 (+800): above 90% from 0 to 15 s -> 100%.
    assert_eq!(h.over_90_pct, 100.0);
    assert_eq!((h.above_90_s, h.total_s, h.drops), (15.0, 15.0, 0));
    // Now a 20 % budget drop between samples 2 and 3 and an under-90 sample.
    let drop = [line("00", 500, 1000), line("05", 920, 1000), line("10", 900, 800), line("15", 910, 800)].concat();
    let mem = parse_memory(&drop);
    let t0 = mem[0].0;
    let h = vram_headroom(&mem, t0, t0 + 15_000).unwrap();
    assert_eq!(h.drops, 1);
    // Above 90%: 0-5 (500<900 no), 5-10 (920>=900 yes 5 s), 10-15 (900>=720 yes 5 s); total 15 s -> 66.7%.
    assert!((h.over_90_pct - 66.7).abs() < 0.05 && (h.above_90_s - 10.0).abs() < 1e-9, "{h:?}");
    assert_eq!(vram_headroom(&mem, t0 - 100_000, t0 - 50_000), None);
    // Card plumbing: two windows of one scene merge, card merges across scenes.
    let mut a = win(0, 60.0, &[]);
    a.vram_headroom = Some(VramHeadroom { peak_used_mb: 900, min_budget_mb: 1000, peak_pct: 90.0, over_90_pct: 50.0, above_90_s: 5.0, total_s: 10.0, drops: 1, samples: 2 });
    let mut b = win(1, 60.0, &[]);
    b.vram_headroom = Some(VramHeadroom { peak_used_mb: 950, min_budget_mb: 1000, peak_pct: 95.0, over_90_pct: 0.0, above_90_s: 0.0, total_s: 30.0, drops: 0, samples: 4 });
    let c = build_card(&[run("r", Some(2), vec![a, b])], None);
    assert_eq!(c.scenes[0].vram_headroom.as_ref().unwrap().peak_pct, 90.0);
    assert_eq!(c.vram_headroom.as_ref().unwrap().peak_pct, 95.0);
    assert_eq!(c.vram_headroom.as_ref().unwrap().samples, 6);
    assert!((c.vram_headroom.as_ref().unwrap().over_90_pct - 12.5).abs() < 1e-9);
    let t = render_text(&c);
    assert!(t.contains("VRAM headroom: peak 95.0% of budget") && t.contains("scene 0 VRAM headroom:"), "{t}");
    let j = render_json(&c);
    assert!(j.contains("\"vram_headroom\"") && j.contains("\"peak_pct\": 95.0"), "{j}");
}

#[test]
fn r32_m8_fg_ratio_and_still_tag() {
    let json = r#"{"schema":"mbench-pmwindows/1","windows":[
      {"scene":0,"status":"OK","rendered":{"low1_fps":25.0,"p99_ms":40.0,"avg_fps":30.0},"displayed":{"avg_fps":60.0}},
      {"scene":0,"status":"OK","rendered":{"low1_fps":28.0,"p99_ms":36.0,"avg_fps":40.0},"displayed":{"avg_fps":80.0}},
      {"scene":1,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"avg_fps":60.0}}]}"#;
    let mut r = run("a", Some(2), vec![win(0, 60.0, &[]), win(1, 60.0, &[])]);
    r.meta.pm_windows = mbench_score::pm::parse(json).unwrap();
    r.meta.frame_gen_output = Some("xefg".into());
    r.meta.stills.insert(0, StillStats { mean_luma: 100.0, frac_lt8: 0.0, frac_gt250: 0.0, frac_saturated_bright: 0.0, frame_gen_on: None });
    let c = build_card(&[r], None);
    assert_eq!(c.scenes[0].frame_gen_ratio, Some(2.0));
    assert_eq!(c.scenes[1].frame_gen_ratio, None);
    // Geometric mean displayed / rendered: both scenes have rendered (30, 60) -> 42.4; displayed only scene 0 -> none.
    assert!(c.frame_gen_on);
    assert_eq!(c.scenes[0].still.as_ref().unwrap().frame_gen_on, Some(true), "still is tagged with the run FG state");
    // Both scenes displayed: card ratio = displayed / rendered.
    let json2 = r#"{"schema":"mbench-pmwindows/1","windows":[
      {"scene":0,"status":"OK","rendered":{"low1_fps":25.0,"p99_ms":40.0,"avg_fps":30.0},"displayed":{"avg_fps":60.0}},
      {"scene":1,"status":"OK","rendered":{"low1_fps":25.0,"p99_ms":40.0,"avg_fps":30.0},"displayed":{"avg_fps":45.0}}]}"#;
    let mut r = run("a", Some(2), vec![win(0, 60.0, &[]), win(1, 30.0, &[])]);
    r.meta.pm_windows = mbench_score::pm::parse(json2).unwrap();
    let c = build_card(&[r], None);
    assert_eq!(c.rendered_fps, Some(30.0));
    assert_eq!(c.frame_gen_ratio, Some(1.73), "geomean(60,45)=51.96 / 30 = 1.732");
    let t = render_text(&c);
    assert!(t.contains("Frame generation ratio (displayed/rendered): 1.73x"), "{t}");
    let j = render_json(&c);
    assert!(j.contains("\"frame_gen_ratio\": 1.73"), "{j}");
}

#[test]
fn r32_record_scene_meta_round_trip_old_and_bad() {
    use mbench_score::record::{PackRunRecord, SceneMeta as RecSceneMeta};
    let a = RecSceneMeta { scene: 0, time_min: Some(1320), population: Some(CrowdBand::Populated3), pair: Some(PAIR_A.into()), motion: Some(motion_sample()) };
    let b = RecSceneMeta { scene: 1, time_min: None, population: Some(CrowdBand::Sterile), pair: None, motion: None };
    let rec = PackRunRecord::new("v02-night-city-drive", SHA_A, 1, Some(0)).with_scene_meta(vec![a.clone(), b.clone()]);
    let parsed = PackRunRecord::parse(&rec.to_json()).expect("round trip");
    assert_eq!(parsed.scenes, vec![a.clone(), b]);
    assert_eq!((parsed.scenes[0].population, parsed.scenes[0].time_min), (Some(CrowdBand::Populated3), Some(1320)));
    assert!(rec.to_json().contains("\"population\": \"populated-3\""));
    // Old records without `scenes` still parse.
    let old = PackRunRecord::new("ld3-smoke", SHA_A, 1, Some(0));
    assert!(!old.to_json().contains("\"scenes\""));
    assert!(PackRunRecord::parse(&old.to_json()).unwrap().scenes.is_empty());
    // Bad metadata is refused.
    let bad = |f: &dyn Fn(&mut PackRunRecord)| {
        let mut r = rec.clone();
        f(&mut r);
        PackRunRecord::parse(&r.to_json())
    };
    assert!(bad(&|r| r.scenes[0].pair = Some("ABCDEF012345".into())).is_none());
    assert!(bad(&|r| r.scenes[0].pair = Some("short".into())).is_none());
    assert!(bad(&|r| r.scenes[0].time_min = Some(1440)).is_none());
    assert!(bad(&|r| r.scenes[1].scene = 0).is_none(), "duplicate scene");
    assert!(bad(&|r| r.scenes[0].motion.as_mut().unwrap().yaw_span_deg = -1.0).is_none());
    assert!(bad(&|r| r.scenes[0].motion.as_mut().unwrap().fov_min_deg = 60.0).is_none(), "fov_min > fov_max");
    assert!(bad(&|r| r.scenes[0].motion.as_mut().unwrap().window_s = 0).is_none());
}

#[test]
fn r32_share_round_trips_new_metrics_and_validates() {
    let meta = RunMeta {
        scene_meta: vec![SceneMeta { scene: 0, time_min: Some(22 * 60), population: Some(CrowdBand::Sterile), pair: Some(PAIR_A.into()), motion: Some(motion_sample()) }],
        stills: [(0, StillStats { mean_luma: 5.0, frac_lt8: 0.99, frac_gt250: 0.0, frac_saturated_bright: 0.0, frame_gen_on: Some(false) })].into_iter().collect(),
        pack_id: Some("v02".into()),
        pack_sha256: Some(SHA_A.into()),
        pm_windows: mbench_score::pm::parse(r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"avg_fps":60.0,"p50_ms":16.0,"p90_ms":18.0,"p95_ms":19.0,"p999_ms":25.0,"min_frame_fps":25.0,"pct_gt_33ms":2.5,"pct_gt_50ms":1.0,"low_1s_fps":44.0},"displayed":{"avg_fps":120.0}}]}"#).unwrap(),
        ..RunMeta::default()
    };
    let mut w = win(0, 60.0, &[]);
    w.vram_headroom = Some(VramHeadroom { peak_used_mb: 900, min_budget_mb: 1000, peak_pct: 90.0, over_90_pct: 50.0, above_90_s: 5.0, total_s: 10.0, drops: 1, samples: 2 });
    w.crowd = Some(window::WindowCrowd { peds: [0, 0, 0], vehicles: [0, 0, 0], samples: Some(10) });
    let r = meta_run("a", Some(1), vec![w], meta);
    let card = build_card(std::slice::from_ref(&r), None);
    let doc = mbench_score::share::from_card(&card, "0123456789abcdef0123456789abcdef");
    let json = mbench_score::share::to_json(&doc);
    let back = mbench_score::share::parse(&json).expect("share parses");
    assert_eq!(back, doc);
    let f = mbench_score::validate::validate(&back);
    assert!(mbench_score::validate::is_ok(&f), "{f:?}");
    let s = &back.result.scenes[0];
    assert_eq!((s.p90_ms, s.low_1s_fps), (Some(18.0), Some(44.0)));
    assert_eq!(s.warnings, vec!["CROWD_IN_BAND", "NIGHT_BLIND"]);
    assert!(s.still.is_some() && s.motion.is_some() && s.vram_headroom.is_some());
    assert_eq!(back.result.frame_gen_ratio, Some(2.0));
    // Strict /1 and /2 reject the new fields.
    let v1 = json.replace("mbench-share/4", "mbench-share/1");
    assert!(mbench_score::share::parse(&v1).is_none());
    let v2 = json.replace("mbench-share/4", "mbench-share/2");
    assert!(mbench_score::share::parse(&v2).is_none());
    // Tampering is caught.
    let codes = |d: &mbench_score::share::ShareDoc| mbench_score::validate::validate(d).iter().map(|x| x.code).collect::<Vec<_>>();
    let mut t = back.clone();
    t.result.scenes[0].p90_ms = Some(-1.0);
    assert!(codes(&t).contains(&"SCENE_FRAME_BAND_RANGE"));
    let mut t = back.clone();
    t.result.scenes[0].warnings = vec!["BOGUS".into()];
    assert!(codes(&t).contains(&"SCENE_WARNING_UNKNOWN"));
    let mut t = back.clone();
    t.result.scenes[0].still.as_mut().unwrap().frac_lt8 = 1.5;
    assert!(codes(&t).contains(&"SCENE_STILL_RANGE"));
    let mut t = back.clone();
    t.result.vram_headroom.as_mut().unwrap().over_90_pct = 101.0;
    assert!(codes(&t).contains(&"RESULT_VRAM_RANGE"));
    let mut t = back;
    t.result.light_deltas.push(LightDelta { pair: "0123456789ab".into(), night_scene: 1, day_scene: 0, night_mean_luma: 20.0, day_mean_luma: 40.0, mean_luma_ratio: 0.5, bright_pixel_delta: 0.1 });
    t.result.light_deltas[0].bright_pixel_delta = 2.0;
    assert!(codes(&t).contains(&"RESULT_LIGHT_DELTA_RANGE"));
}

fn stored_png(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
    let crc = |data: &[u8]| {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    };
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut c = Vec::from(*kind);
        c.extend_from_slice(body);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    };
    let row = w as usize * 3;
    let mut raw = Vec::new();
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&px[y * row..(y + 1) * row]);
    }
    let mut z = vec![0x78, 0x01];
    for b in raw.chunks(65535) {
        z.push(1);
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut s) = (1u32, 0u32);
    for &b in &raw {
        a = (a + u32::from(b)) % 65521;
        s = (s + a) % 65521;
    }
    z.extend_from_slice(&((s << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn r32_load_run_reads_still_and_scene_metadata() {
    let root = mbench_testkit::temp().keep();
    let src = fx_src("director-1797090671112");
    for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
        mbench_testkit::put(&root, &format!("run/{to}"), std::fs::read(src.join(from)).unwrap());
    }
    let rec = mbench_score::record::PackRunRecord::new("v02-night-coast", SHA_A, 1797090671112, Some(0)).with_scene_meta(vec![SceneMeta {
        scene: 0,
        time_min: Some(22 * 60),
        population: Some(CrowdBand::Sterile),
        pair: Some(PAIR_A.into()),
        motion: Some(motion_sample()),
    }]);
    mbench_testkit::put(&root, "run/pack-run.json", rec.to_json().into_bytes());
    // Dark 2x2 still (all zero pixels): mean luma 0.
    mbench_testkit::put(&root, "run/scene-0.png", stored_png(2, 2, &[0u8; 12]));
    let r = load_run(&root.join("run"), None);
    assert_eq!(r.meta.scene_meta.len(), 1);
    assert_eq!(r.meta.scene_meta[0].time_min, Some(1320));
    let st = r.meta.stills.get(&0).expect("still decoded");
    assert_eq!(st.mean_luma, 0.0);
    assert_eq!(st.frame_gen_on, Some(true), "fixture play.log has FrameGen.FGOutput: xefg");
    assert!(!r.meta.stills.contains_key(&1), "missing screenshot is simply absent");
    // A corrupt still is skipped, never an error.
    mbench_testkit::put(&root, "run/scene-1.png", b"not a png");
    let r = load_run(&root.join("run"), None);
    assert!(!r.meta.stills.contains_key(&1) && r.meta.stills.contains_key(&0));
}


#[test]
fn r32_m7_analyze_sets_vram_headroom_from_play_log() {
    let mut play = String::new();
    for i in 0..17 {
        let sec = i * 5;
        play.push_str(&format!("2026-12-15T12:{:02}:{:02}.000000Z  INFO larp_gpu::host: 60.0 fps, 16.7 ms/frame 0.0 ms preparing, 1000 draws/frame;\n", sec / 60, sec % 60));
    }
    for (sec, used) in [(10, 900), (20, 950), (30, 900), (40, 920), (50, 900), (60, 800)] {
        play.push_str(&format!(
            "2026-12-15T12:{:02}:{:02}.000000Z  INFO larp_gpu::host:   card memory, the system's count: the card's own in use {used} MB of a budget of 1000 MB, the PC's shared with the card in use 235 MB of 15132 MB\n",
            sec / 60,
            sec % 60
        ));
    }
    let director = "LBDIRECTOR 1\n1000 START hook=000600 build=1794606036\n1001 ARMED records=2 scenes=1 probe=0\n1002 GO\n2000 SCENE 0 GATE\n3000 SCENE 0 TELEPORT\n4000 SCENE 0 SETTLE\n5000 SCENE 0 MEASURE_OPEN\n65000 SCENE 0 MEASURE_CLOSE\n65001 WINDOW 0 game_ms=60000 qpc_ms=60000\n65002 SELF 0 steps=300 total_us=600 max_us=40 hist=300,0,0,0,0,0,0,0\n65003 TEARDOWN 0 1\n65004 SCENE 0 DONE\n65005 END\n";
    let vicehook = "[12:00:00.000] plugin scripts run in game script thread 7 (calls on 37 of 60 frames, 1 threads seen)\n";
    let w = window::analyze(director, vicehook, &play, Some(0), None).expect("analyze");
    assert_eq!(w.windows.len(), 1);
    let win = &w.windows[0];
    assert!(win.included, "{win:?}");
    let h = win.vram_headroom.as_ref().expect("vram headroom from memory lines");
    assert_eq!((h.peak_used_mb, h.min_budget_mb, h.samples), (950, 1000, 6), "{h:?}");
    assert_eq!((h.peak_pct, h.drops), (95.0, 0));
    assert!(h.over_90_pct > 90.0 && h.over_90_pct < 95.0, "{h:?}");
    // Window without card-memory lines: no headroom.
    let no_mem: String = play.lines().filter(|l| !l.contains("card memory")).collect::<Vec<_>>().join("\n");
    let w = window::analyze(director, vicehook, &no_mem, Some(0), None).unwrap();
    assert!(w.windows[0].vram_headroom.is_none());
}

/// e6: a run's recorded display refresh rate is the real cap for CAP_LIMITED
/// (134 fps on a 133 Hz panel); without the record the broadened fallback list
/// does not include 133, so the same number is not flagged.
#[test]
fn cap_limited_uses_the_refresh_rate_recorded_in_display_json() {
    let mut d = mbench_score::display::DisplayRecord::new();
    d.refresh_hz = Some(133.0);
    let meta = RunMeta { display: Some(d), ..RunMeta::default() };
    let c = build_card(&[meta_run("a", Some(1), vec![win(0, 134.0, &[])], meta)], None);
    assert!(c.scenes[0].cap_limited, "134 fps is within 5% of the recorded 133 Hz refresh");
    let c = build_card(&[run("b", Some(1), vec![win(0, 134.0, &[])])], None);
    assert!(!c.scenes[0].cap_limited, "without the record 134 fps is not near a fallback cap");
}

// ---------- HUD card: 0.1 % low, longest frame, worst second, pipelines, OptiScaler counter ----------

#[test]
fn hud_numbers_reach_the_card() {
    let json = std::fs::read_to_string(fx_src("pm").join("pm-windows.json")).unwrap();
    let c = build_card(&[run_with_pm("a", Some(&json))], None);
    assert_eq!((c.scenes[0].low01_fps, c.scenes[0].longest_ms), (Some(40.0), Some(30.0)));
    assert_eq!((c.scenes[1].low01_fps, c.scenes[1].longest_ms), (Some(15.0), Some(80.0)));
    // Geometric mean of 40 and 15; the longest frame is the worst window's.
    assert_eq!(c.low01_fps, Some(24.5));
    assert_eq!(c.longest_ms, Some(80.0));
    // The fixture has no 1 s low: no value is made up.
    assert_eq!(c.worst_1s_fps, None);
    let t = render_text(&c);
    assert!(t.contains("0.1% low: 24.5 fps") && t.contains("Longest frame: 80.00 ms") && !t.contains("Worst 1 s"), "{t}");
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(v["low01_fps"], 24.5);
    assert_eq!(v["longest_ms"], 80.0);
}

#[test]
fn worst_second_is_the_lowest_window_and_longest_frame_the_highest() {
    let json = r#"{"schema":"mbench-pmwindows/1","windows":[
        {"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"low01_fps":40.0,"longest_ms":31.0,"low_1s_fps":55.0}},
        {"scene":0,"status":"OK","rendered":{"low1_fps":48.0,"p99_ms":21.0,"low01_fps":38.0,"longest_ms":44.5,"low_1s_fps":52.5}},
        {"scene":1,"status":"OK","rendered":{"low1_fps":30.0,"p99_ms":33.0,"low01_fps":25.0,"longest_ms":60.0,"low_1s_fps":33.0}}]}"#;
    let c = build_card(&[run_with_pm("a", Some(json))], None);
    assert_eq!(c.scenes[0].low01_fps, Some(39.0), "median of the scene's windows");
    assert_eq!(c.scenes[0].longest_ms, Some(44.5), "the longest frame of the scene's windows");
    assert_eq!(c.longest_ms, Some(60.0));
    assert_eq!(c.worst_1s_fps, Some(33.0));
    assert!(render_text(&c).contains("Worst 1 s: 33.0 fps"));
}

#[test]
fn old_format_pm_windows_load_without_the_new_numbers() {
    let json = r#"{"schema":"mbench-pmwindows/1","windows":[{"scene":0,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0}},{"scene":1,"status":"OK","rendered":{"low1_fps":20.0,"p99_ms":50.0}}]}"#;
    let w = mbench_score::pm::parse(json).unwrap();
    assert!(w.iter().all(|w| w.low01_fps.is_none() && w.longest_ms.is_none()));
    let c = build_card(&[run_with_pm("a", Some(json))], None);
    assert_eq!(c.low1_fps, Some(31.6));
    assert!(c.low01_fps.is_none() && c.longest_ms.is_none() && c.worst_1s_fps.is_none() && c.pipelines.is_none() && !c.optiscaler_fps);
    let t = render_text(&c);
    assert!(!t.contains("0.1% low") && !t.contains("Longest frame") && !t.contains("Shader pipelines") && !t.contains("OPTISCALER_FPS_ON"), "{t}");
    let v: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    for k in ["low01_fps", "longest_ms", "worst_1s_fps", "pipelines", "optiscaler_fps"] {
        assert!(v.get(k).is_none(), "{k} must stay out of an old card's JSON");
    }
}

const PIPE_LOG: &str = "\
2026-12-15T10:28:09.112842Z  INFO larp_gpu::pipeline::make: pipelines: graphics pipelines draws asked for in earlier runs are kept resident count=3387
2026-12-15T10:28:17.618220Z  INFO larp_gpu::pipeline::make: pipelines: every queued one is made, the title gets its input made=84069 resident_graphics=3387 loaded_with_blob=6069
\x1b[2m2026-12-15T02:17:24.251250Z\x1b[0m \x1b[32m INFO\x1b[0m larp_gpu::pipeline::make: pipeline: a draw or dispatch waited for its pipeline in play ms=1012 made_by_this_thread=false nth=2 frame=10687 pso=2e90633eff64b4768a6a9c24fc020f36 quad=false
2026-12-15T02:17:24.251249Z  INFO larp_gpu::pipeline::make: pipeline: a draw or dispatch waited for its pipeline in play ms=1012 made_by_this_thread=false nth=1 frame=10687 pso=2e90633eff64b4768a6a9c24fc020f36 quad=false
2026-12-15T02:19:00.000000Z  INFO larp_gpu::pipeline::make: pipeline: a draw or dispatch waited for its pipeline in play ms=99 frame=1
";

#[test]
fn pipelines_come_from_the_play_log() {
    let p = window::parse_pipelines(PIPE_LOG).unwrap();
    assert_eq!(p.made, Some(84069));
    assert_eq!(p.waits, Some(2), "one pipeline logged by two threads counts once");
    assert_eq!(p.longest_wait_ms, Some(1012));
    // Runtime logs pipeline making but nothing waited: zero waits, no longest wait.
    let calm = window::parse_pipelines(PIPE_LOG.lines().take(2).collect::<Vec<_>>().join("\n").as_str()).unwrap();
    assert_eq!((calm.made, calm.waits, calm.longest_wait_ms), (Some(84069), Some(0), None));
    // No pipeline lines at all (another runtime): no source, nothing invented.
    assert_eq!(window::parse_pipelines("2026-12-15T10:28:15Z  INFO larp_gpu::host: 57.1 fps\n"), None);
}

#[test]
fn absurd_pipeline_counts_are_no_value() {
    let line = |n: &str| format!("2026-12-15T10:28:17.618220Z  INFO larp_gpu::pipeline::make: pipelines: every queued one is made, the title gets its input made={n} resident_graphics=3387\n");
    assert_eq!(window::parse_pipelines(&line("10000000")).unwrap().made, Some(10_000_000), "the limit itself is kept");
    assert_eq!(window::parse_pipelines(&line("10000001")).unwrap().made, None);
    assert_eq!(window::parse_pipelines(&line("18446744073709551615")).unwrap().made, None);
    assert_eq!(window::parse_pipelines(&line("99999999999999999999999")).unwrap().made, None, "beyond u64");
    // An absurd later line does not wipe an earlier believable count.
    assert_eq!(window::parse_pipelines(&format!("{}{}", line("84069"), line("123456789"))).unwrap().made, Some(84069));
}

#[test]
fn pipeline_merge_saturates() {
    use mbench_score::metrics::PipelineStats;
    let mut a = PipelineStats { made: Some(u64::MAX - 1), waits: Some(u32::MAX - 1), longest_wait_ms: Some(5) };
    a.merge(&PipelineStats { made: Some(10), waits: Some(10), longest_wait_ms: Some(9) });
    assert_eq!((a.made, a.waits, a.longest_wait_ms), (Some(u64::MAX), Some(u32::MAX), Some(9)));
    let mut b = PipelineStats { made: Some(2), waits: None, longest_wait_ms: None };
    b.merge(&PipelineStats { made: Some(3), waits: Some(1), longest_wait_ms: None });
    assert_eq!((b.made, b.waits, b.longest_wait_ms), (Some(5), Some(1), None));
}

const OPTI_ON: &str = "[2026-12-15 10:28:05.299] [info] Config parameters:\n[2026-12-15 10:28:05.299] [info] Menu.ShowFps: true\n[2026-12-15 10:28:05.299] [info] Menu.FpsOverlayType: 1\n";

fn with_play_head(dir: &std::path::Path, head: &str) {
    let p = dir.join("logs").join("play.log");
    let t = std::fs::read_to_string(&p).unwrap();
    mbench_testkit::put(dir, "logs/play.log", format!("{head}{t}"));
}

#[test]
fn load_run_reads_the_counter_and_pipelines_from_the_log() {
    let n = "director-1797091714343";
    let d = fx(n);
    with_play_head(&d, &format!("{OPTI_ON}{PIPE_LOG}"));
    let r = load_run(&d, None);
    assert_eq!(r.meta.optiscaler_fps, Some(true), "an old record without the field still reads the log");
    assert_eq!(r.meta.pipelines.and_then(|p| p.made), Some(84069));
    let c = build_card(&[r], None);
    assert!(c.optiscaler_fps);
    let t = render_text(&c);
    assert!(t.contains("OPTISCALER_FPS_ON: OptiScaler's FPS counter was on during this run."), "{t}");
    assert!(t.contains("Shader pipelines: 84069 made at load, 2 made the game wait, longest wait 1012 ms"), "{t}");
    // The counter is warn only: the comparability key does not change.
    let plain = build_card(&[load_run(&fx(n), None)], None);
    assert_eq!(c.comparability, plain.comparability);
    assert_eq!(c.score, plain.score);
    assert!(!plain.optiscaler_fps && plain.pipelines.is_none(), "the fixture log has neither");
}

#[test]
fn the_record_field_wins_and_old_records_still_parse() {
    let n = "director-1797091714343";
    let d = fx(n);
    with_play_head(&d, OPTI_ON);
    let rec = mbench_score::record::PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_optiscaler_fps(Some(false));
    let json = rec.to_json();
    assert!(json.contains("\"optiscaler_fps\": false"), "{json}");
    assert_eq!(mbench_score::record::PackRunRecord::parse(&json).unwrap().optiscaler_fps, Some(false));
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), json.into_bytes());
    assert_eq!(load_run(&d, None).meta.optiscaler_fps, Some(false));
    // A record written before the field: parses, unknown, nothing written back.
    let old = record_json(Some(0), SHA_A);
    assert!(!old.contains("optiscaler_fps"));
    assert_eq!(mbench_score::record::PackRunRecord::parse(&old).unwrap().optiscaler_fps, None);
}
// --- S-TESTER (PLAN-TRUST R4) begin ---
/// R4: a pinned run's key is unchanged byte for byte; a recorded run's key is
/// the same key with `|rt=rec` appended, so it never compares with a pinned
/// run, and the share prefix (c2 / c3) is the same mapping for both.
#[test]
fn s_tester_recorded_runtime_key_token() {
    let legacy = keyed(Some(true));
    assert_eq!(mbench_score::comparability_key(&legacy).unwrap(), "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1");
    let mut rec_legacy = keyed(Some(true));
    rec_legacy.meta.recorded_runtime = true;
    assert_eq!(mbench_score::comparability_key(&rec_legacy).unwrap(), "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1|rt=rec");
    let k3 = with_render(fixed_match(Some(true)), render_cfg());
    let pinned = mbench_score::comparability_key(&k3).unwrap();
    let mut r = with_render(fixed_match(Some(true)), render_cfg());
    r.meta.recorded_runtime = true;
    let recorded = mbench_score::comparability_key(&r).unwrap();
    assert_eq!(recorded, format!("{pinned}{}", mbench_score::RECORDED_KEY_TOKEN));
    assert_ne!(recorded, pinned);
    assert!(recorded.starts_with("k3|") && pinned.starts_with("k3|"), "share prefix c3 for both");
    assert!(!mbench_score::comparability_key(&rec_legacy).unwrap().starts_with("k3|"), "share prefix c2 for a legacy key");
    // pack-run.json: only `pinned` and `recorded` are written; absent stays absent.
    let rec = mbench_score::record::PackRunRecord::new("p", &"a".repeat(64), 1, None);
    assert!(!rec.to_json().contains("trust_tier"));
    assert!(rec.clone().with_trust_tier(Some("recorded")).to_json().contains("\"trust_tier\": \"recorded\""));
    assert!(rec.clone().with_trust_tier(Some("other")).trust_tier.is_none());
}
// --- S-TESTER end ---

/// S-GENERIC (G7): an inferred run's key is the recorded key plus `|lf=inf`;
/// pinned and plain recorded keys are unchanged.
#[test]
fn s_generic_inferred_key_token() {
    let pinned = mbench_score::comparability_key(&keyed(Some(true))).unwrap();
    assert_eq!(pinned, "1440p-quality-fg-off|3407|0123456789ab|30-70|ov1");
    let mut rec = keyed(Some(true));
    rec.meta.recorded_runtime = true;
    assert_eq!(mbench_score::comparability_key(&rec).unwrap(), format!("{pinned}|rt=rec"));
    let mut inf = keyed(Some(true));
    inf.meta.recorded_runtime = true;
    inf.meta.launch_inferred = true;
    assert_eq!(mbench_score::comparability_key(&inf).unwrap(), format!("{pinned}|rt=rec|lf=inf"));
    let mut only_inf = keyed(Some(true));
    only_inf.meta.launch_inferred = true;
    assert_eq!(mbench_score::comparability_key(&only_inf).unwrap(), format!("{pinned}|rt=rec|lf=inf"), "inferred is never pinned");
    // S-GENERIC v2: a renamed family adds `|fam=<stem>`; larp (or an odd value) adds nothing.
    let mut fam = inf.clone();
    fam.meta.engine_family = Some("clancy".into());
    assert_eq!(mbench_score::comparability_key(&fam).unwrap(), format!("{pinned}|rt=rec|lf=inf|fam=clancy"));
    for odd in ["larp", "Clancy", "a|b", ""] {
        fam.meta.engine_family = Some(odd.into());
        assert_eq!(mbench_score::comparability_key(&fam).unwrap(), format!("{pinned}|rt=rec|lf=inf"), "{odd}");
    }
    let mut not_inf = rec.clone();
    not_inf.meta.engine_family = Some("clancy".into());
    assert_eq!(mbench_score::comparability_key(&not_inf).unwrap(), format!("{pinned}|rt=rec"), "only an inferred run names a family");
    // pack-run.json: written only for another family of an inferred run; refused otherwise on read.
    use mbench_score::record::PackRunRecord;
    let base = PackRunRecord::new("ld3-smoke", SHA_A, 1, Some(0));
    assert!(base.clone().with_engine_family(Some("larp")).engine_family.is_none());
    assert!(!base.clone().with_engine_family(Some("larp")).to_json().contains("engine_family"), "larp records are byte-identical");
    let r = base.clone().with_launch_facts(Some("inferred")).with_engine_family(Some("clancy"));
    assert_eq!(PackRunRecord::parse(&r.to_json()).unwrap().engine_family.as_deref(), Some("clancy"));
    let mut bad = r.clone();
    bad.launch_facts = Some("profiled".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
    let mut bad = r;
    bad.engine_family = Some("Clancy".into());
    assert!(PackRunRecord::parse(&bad.to_json()).is_none());
}

// --- smallfix (items 4, 6, 7, 13) ---
/// Item 13: `pack-run.json` carries the run's codes (additive); item 6: the program
/// the game ran as. Odd entries are dropped when written and refused when read.
#[test]
fn smallfix_record_codes_and_engine_exe() {
    use mbench_score::record::PackRunRecord;
    let rec = PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_codes(&["DIRECTOR_DRIFT", "WEATHER_UNVERIFIED", "DIRECTOR_DRIFT", "bad code"]).with_engine_exe(Some("vodka.exe"));
    let json = rec.to_json();
    let back = PackRunRecord::parse(&json).unwrap();
    assert_eq!(back.codes, ["DIRECTOR_DRIFT", "WEATHER_UNVERIFIED"]);
    assert_eq!(back.engine_exe.as_deref(), Some("vodka.exe"));
    assert!(PackRunRecord::new("x", SHA_A, 1, None).with_engine_exe(Some(r"C:\x\larp.exe")).engine_exe.is_none(), "a path is never kept");
    let plain = PackRunRecord::new("ld3-smoke", SHA_A, 1, None).to_json();
    assert!(!plain.contains("\"codes\"") && !plain.contains("engine_exe"), "absent when empty: {plain}");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["codes"], serde_json::json!(["DIRECTOR_DRIFT", "WEATHER_UNVERIFIED"]));
    assert_eq!(v["schema"], "mbench-pack-run/2", "additive: same schema");
    let mut bad = v.clone();
    bad["codes"] = serde_json::json!(["fine_but_lower"]);
    assert!(PackRunRecord::parse(&bad.to_string()).is_none());
    let mut bad = v;
    bad["engine_exe"] = serde_json::json!("..\\x.exe");
    assert!(PackRunRecord::parse(&bad.to_string()).is_none());
}

/// W2: a launcher runtime's run, read back from its `pack-run.json` (no `launch_facts`, engine
/// `vodka.exe`, the hash of the copy's larp.exe): the sha256 label names the hashed file
/// (larp.exe) and "Game program" the engine that ran; an inferred run names its engine in both.
#[test]
fn w2_runtime_run_labels_the_hashed_file_and_the_engine_truthfully() {
    for (engine, inferred, label) in [("vodka.exe", false, "Game exe (larp.exe) sha256, first 12: 0123456789ab\n"), ("clancy.exe", true, "Game exe (clancy.exe) sha256, first 12: 0123456789ab\n")] {
        let n = "director-1797091714343";
        let d = fx(n);
        let mut rec = mbench_score::record::PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_fingerprint(Some("1440p-quality-fg-off"), Some("0123456789ab"), Some("30-70")).with_engine_exe(Some(engine));
        if inferred {
            rec.launch_facts = Some("inferred".into());
        }
        mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), rec.to_json().into_bytes());
        let t = render_text(&build_card(&[load_run(&d, None)], None));
        assert!(t.contains(label), "{engine}: {t}");
        assert!(t.contains(&format!("Game program: {engine}\n")), "{engine}: {t}");
        assert_eq!(t.matches("sha256, first 12").count(), 1, "{t}");
    }
}

/// Items 6 and 7: the card names the program the game ran as, surfaces a recorded
/// `ADAPTER_MISMATCH` and gives the reason for a missing comparability key.
#[test]
fn smallfix_card_engine_exe_adapter_mismatch_and_key_reason() {
    let n = "director-1797091714343";
    let d = fx(n);
    let rec = mbench_score::record::PackRunRecord::new("ld3-smoke", SHA_A, 1797091714343, Some(0)).with_engine_exe(Some("vodka.exe"));
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/pack-run.json"), rec.to_json().into_bytes());
    mbench_testkit::put(d.parent().unwrap(), &format!("{n}/lbench.log.jsonl"), "{\"code\":\"RUN_START\",\"level\":\"INFO\"}\n{\"attrs\":{\"adapter_mismatch\":true},\"code\":\"ADAPTER_MISMATCH\",\"level\":\"WARN\"}\n");
    let c = build_card(&[load_run(&d, None)], None);
    assert_eq!(c.engine_exe, ["vodka.exe"]);
    assert!(c.adapter_mismatch);
    let t = render_text(&c);
    assert!(t.contains("Game program: vodka.exe"), "{t}");
    assert!(t.contains(&format!("ADAPTER_MISMATCH: {}", mbench_score::ADAPTER_MISMATCH_TEXT)), "{t}");
    let why = mbench_score::key_na_reason(&c).expect("no key without preset, build and bucket");
    assert!(t.contains(&format!("Comparability key: n/a ({why})")), "the CLI prints the same reason: {t}");
    // A check event alone is no mismatch; a session part reads its launch folder's log.
    let parent = d.parent().unwrap().to_path_buf();
    mbench_testkit::put(&parent, &format!("{n}/lbench.log.jsonl"), "{\"code\":\"ADAPTER_CHECK\",\"attrs\":{\"adapter_mismatch\":false}}\n");
    assert!(!build_card(&[load_run(&d, None)], None).adapter_mismatch);
    let part = fx_as(n, "director-1797091714343-p1");
    mbench_testkit::put(part.parent().unwrap(), "director-1797091714343/lbench.log.jsonl", "{\"code\":\"ADAPTER_MISMATCH\"}\n");
    mbench_testkit::put(&part, "session-part.json", "{\"launch_folder\":\"director-1797091714343\"}");
    assert!(build_card(&[load_run(&part, None)], None).adapter_mismatch, "the part follows its launch folder");
    // Older runs: nothing recorded, nothing printed.
    let old = build_card(&[load_run(&fx("director-1797092210777"), None)], None);
    assert!(old.engine_exe.is_empty() && !old.adapter_mismatch);
    let ot = render_text(&old);
    assert!(!ot.contains("Game program:") && !ot.contains("ADAPTER_MISMATCH"), "{ot}");
    let j = render_json(&old);
    assert!(!j.contains("engine_exe") && !j.contains("adapter_mismatch"), "the card JSON is unchanged for old runs");
}

/// Item 4: a session launch prints each part labelled with its number and pack,
/// then one labelled combined block; a single card prints as before.
#[test]
fn smallfix_session_text_labels_parts_and_combined() {
    let a = build_card(&[load_run(&fx(RUNS[0]), None)], None);
    let b = build_card(&[load_run(&fx(RUNS[1]), None)], None);
    assert_eq!(mbench_score::render_session_text(&[&a]), render_text(&a), "one card: unchanged");
    let mut a2 = a.clone();
    a2.pack_id = vec!["v02".into()];
    let mut b2 = b.clone();
    b2.pack_id = vec!["v02-drive".into()];
    let t = mbench_score::render_session_text(&[&a2, &b2]);
    let p1 = t.find("=== PART 1 of 2: v02 (this part only) ===").expect("part 1 label");
    let p2 = t.find("=== PART 2 of 2: v02-drive (this part only) ===").expect("part 2 label");
    let comb = t.find("=== COMBINED: all 2 parts (v02, v02-drive) ===").expect("combined label");
    assert!(p1 < p2 && p2 < comb, "{t}");
    assert_eq!(t.matches("MBENCH SCORE ").count(), 3, "two parts and the combined line: {t}");
    let c = mbench_score::combine(&[&a2, &b2]).unwrap();
    assert_eq!(c.scenes, a.scenes.len() + b.scenes.len());
    assert!(t.contains(&format!("MBENCH SCORE (combined) {:.1}", c.score.unwrap())), "{t}");
    // Parts that cannot be pooled say so instead of a number.
    let mut q = b2.clone();
    q.quick = !a2.quick;
    let t = mbench_score::render_session_text(&[&a2, &q]);
    assert!(t.contains("COMBINED: not shown (the parts are not directly comparable: shortened and full-length parts were mixed)"), "{t}");
}

/// Review fix 4: the CLI combined block uses the launcher's comparability rule
/// (`parts_key_mismatch`): equal keys pool, different keys or a part without a
/// key withhold, and parts that all lack a key for the same reason pool.
#[test]
fn smallfix_combine_withholds_parts_with_different_or_missing_keys() {
    let mut a = build_card(&[load_run(&fx(RUNS[0]), None)], None);
    a.comparability = vec!["key-one".into()];
    let mut b = a.clone();
    assert!(mbench_score::combine(&[&a, &b]).is_ok(), "equal keys: combined");
    b.comparability = vec!["key-two".into()];
    assert_eq!(mbench_score::combine(&[&a, &b]).unwrap_err(), "different comparability keys");
    let t = mbench_score::render_session_text(&[&a, &b]);
    assert!(t.contains("COMBINED: not shown (the parts are not directly comparable: different comparability keys)") && !t.contains("(combined)"), "{t}");
    b.comparability = vec![];
    b.comparability_na = vec!["no render config".into()];
    assert_eq!(mbench_score::combine(&[&a, &b]).unwrap_err(), "a part has no comparability key");
    assert_eq!(mbench_score::combine(&[&b, &a]).unwrap_err(), "a part has no comparability key");
    let mut a2 = b.clone();
    a2.pack_id = vec!["other".into()];
    assert!(mbench_score::combine(&[&a2, &b]).is_ok(), "no key on any part, same reason: combined as the launcher does");
    a2.comparability_na = vec!["another reason".into()];
    assert_eq!(mbench_score::combine(&[&a2, &b]).unwrap_err(), "the parts have no comparability key for different reasons");
    // The shared rule itself, as the launcher calls it.
    assert_eq!(mbench_score::parts_key_mismatch(&[(Some("k"), None), (Some("k"), None)]), None);
    assert_eq!(mbench_score::parts_key_mismatch(&[(None, Some("r")), (None, Some("r"))]), None);
    assert_eq!(mbench_score::parts_key_mismatch(&[(Some("k"), None), (Some("j"), None)]), Some("different comparability keys"));
    assert_eq!(mbench_score::parts_key_mismatch(&[(Some("k"), None), (None, Some("r"))]), Some("a part has no comparability key"));
}

/// Item 4/12: the combined numbers are the per-scene geometric means and the longest frame of all parts.
#[test]
fn smallfix_combine_pools_scenes() {
    let mut a = build_card(&[load_run(&fx(RUNS[0]), None)], None);
    let mut b = a.clone();
    for (c, base) in [(&mut a, 40.0), (&mut b, 90.0)] {
        c.score_basis = "rendered";
        for s in c.scenes.iter_mut() {
            s.rendered_fps = Some(base);
            s.low1_fps = Some(base / 2.0);
            s.low01_fps = Some(base / 4.0);
        }
        c.longest_ms = Some(1000.0 / base);
    }
    let n = a.scenes.len() as f64;
    let c = mbench_score::combine(&[&a, &b]).unwrap();
    let geo = |x: f64, y: f64| ((x.ln() * n + y.ln() * n) / (2.0 * n)).exp();
    assert!((c.rendered_fps.unwrap() - geo(40.0, 90.0)).abs() < 0.06, "{c:?}");
    assert!((c.low01_fps.unwrap() - geo(10.0, 22.5)).abs() < 0.06, "{c:?}");
    assert_eq!(c.longest_ms, Some(25.0));
    assert!((c.score.unwrap() - geo(40.0, 90.0) * 100.0 / mbench_score::REFERENCE_FPS).abs() < 0.1);
    b.scenes[0].low01_fps = None;
    assert_eq!(mbench_score::combine(&[&a, &b]).unwrap().low01_fps, None, "every scene needs one");
}

/// scorefix item 1: a `pack-run.json` that exists but cannot be read or parsed is not an
/// old run: frame generation is unknown everywhere (text card, card JSON, still tag, share),
/// the card names `RUN_RECORD_UNREADABLE`, and no comparability key is built. Only a run
/// with no `pack-run.json` at all keeps the layer label's fallback (`xefg` -> on).
#[test]
fn scorefix_unreadable_run_record_makes_frame_generation_unknown() {
    use mbench_score::record::PackRunRecord;
    let root = mbench_testkit::temp().keep();
    let src = fx_src(RUNS[0]);
    for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
        mbench_testkit::put(&root, &format!("run/{to}"), std::fs::read(src.join(from)).unwrap());
    }
    mbench_testkit::put(&root, "run/scene-0.png", stored_png(2, 2, &[0u8; 12]));
    let dir = root.join("run");
    let rec = PackRunRecord::new("ld3-smoke", SHA_A, 1797090671112, Some(0))
        .with_fingerprint(Some("1440p-balanced-fg-off"), Some("0123456789ab"), Some("30-70"))
        .with_render_config(mbench_score::render::RenderConfig { frame_gen_on: Some(false), ..render_cfg() })
        .to_json();
    // The intact record: frame generation off from the render config.
    mbench_testkit::put(&root, "run/pack-run.json", rec.clone().into_bytes());
    let r = load_run(&dir, None);
    assert!(!r.meta.record_unreadable && r.meta.render_config.is_some());
    let c = build_card(&[r], None);
    assert_eq!((c.frame_gen_state(), c.scenes.first().and_then(|s| s.still.as_ref()).map(|s| s.frame_gen_on)), (Some(false), Some(Some(false))));
    assert!(!render_json(&c).contains("record_unreadable"));
    let cut = &rec[..rec.find("\"render_config\"").unwrap() + 60];
    for bad in [cut, "{}", "not json"] {
        mbench_testkit::put(&root, "run/pack-run.json", bad);
        let r = load_run(&dir, None);
        assert!(r.meta.record_unreadable && r.meta.frame_gen_output.as_deref() == Some("xefg"), "{bad}");
        assert_eq!(r.meta.still_frame_gen_on(), None);
        assert_eq!(mbench_score::comparability_key(&r), None);
        let c = build_card(&[r], None);
        assert!(c.record_unreadable && c.frame_gen_state().is_none() && !c.frame_gen_on && c.frame_gen.is_none(), "{bad}");
        assert!(c.comparability.is_empty());
        assert_eq!(mbench_score::key_na_reason(&c).as_deref(), Some("run record (pack-run.json) unreadable: compare with nothing"));
        if let Some(s) = c.scenes.first().and_then(|s| s.still.as_ref()) {
            assert_eq!(s.frame_gen_on, None);
        }
        let t = render_text(&c);
        assert!(t.contains("Frame generation: unknown (run record unreadable)\n") && !t.contains("Frame generation: ON"), "{t}");
        assert!(t.contains(&format!("RUN_RECORD_UNREADABLE: {}\n", mbench_score::RUN_RECORD_UNREADABLE_TEXT)), "{t}");
        let j: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
        assert_eq!((&j["record_unreadable"], &j["frame_gen_on"], &j["frame_gen"]), (&serde_json::Value::Bool(true), &serde_json::Value::Bool(false), &serde_json::Value::Null));
        let doc = mbench_score::share::from_card(&c, "0123456789abcdef0123456789abcdef");
        assert!(doc.validity.comparability_key.is_none() && doc.settings.frame_gen.is_none());
    }
    // No pack-run.json at all (a really old run): the layer label still decides.
    for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
        mbench_testkit::put(&root, &format!("old/{to}"), std::fs::read(src.join(from)).unwrap());
    }
    let r = load_run(&root.join("old"), None);
    assert!(!r.meta.record_unreadable);
    let c = build_card(&[r], None);
    assert_eq!((c.frame_gen_state(), c.frame_gen.as_deref()), (Some(true), Some("xefg")));
    assert!(render_text(&c).contains("Frame generation: ON (xefg)"));
}

/// scorefix item 2: run folders scored together as one card must agree on frame generation
/// (on, off and unknown all differ) and, once a `k3` key is involved, on the comparability key;
/// otherwise the card's first-folder fields would make the result depend on the folder order.
#[test]
fn scorefix_mixed_runs_are_refused_and_same_key_runs_pool() {
    use mbench_score::{runs_not_poolable, SCORE_FG_MIXED, SCORE_RUNS_MIXED};
    let k3 = |fg: Option<bool>, preset: &str, bucket: &str| {
        let mut r = with_render(keyed(Some(true)), mbench_score::render::RenderConfig { frame_gen_on: fg, ..render_cfg() });
        r.meta.preset = Some(preset.into());
        r.meta.save_bucket = Some(bucket.into());
        r.meta.frame_gen_output = Some("xefg".into());
        r
    };
    let on = k3(Some(true), "1440p-balanced-fg-on", "30-70");
    let off = k3(Some(false), "1440p-balanced-fg-off", "30-70");
    let unknown = k3(None, "1440p-balanced-fg-off", "30-70");
    for (a, b) in [(&on, &off), (&off, &unknown), (&on, &unknown)] {
        assert_eq!(runs_not_poolable(&[a.clone(), b.clone()]).map(|x| x.0), Some(SCORE_FG_MIXED));
        assert_eq!(runs_not_poolable(&[b.clone(), a.clone()]).map(|x| x.0), Some(SCORE_FG_MIXED));
    }
    // An unreadable run record is unknown, never the layer label's "on".
    let mut unreadable = keyed(Some(true));
    unreadable.meta.frame_gen_output = Some("xefg".into());
    let mut labelled = unreadable.clone();
    unreadable.meta.record_unreadable = true;
    assert_eq!(runs_not_poolable(&[labelled.clone(), unreadable.clone()]).map(|x| x.0), Some(SCORE_FG_MIXED));
    // Same frame generation, different k3 keys (save bucket): one general refusal.
    let other = k3(Some(false), "1440p-balanced-fg-off", "<30");
    let (code, text) = runs_not_poolable(&[off.clone(), other.clone()]).unwrap();
    assert_eq!(code, SCORE_RUNS_MIXED);
    assert!(text.ends_with("score them separately"));
    assert_eq!(runs_not_poolable(&[other.clone(), off.clone()]).map(|x| x.0), Some(SCORE_RUNS_MIXED));
    // A k3 run with a key and one without (preset contradicts the render config).
    let mismatch = k3(Some(false), "1440p-balanced-fg-on", "30-70");
    assert!(mbench_score::comparability_key(&mismatch).is_none());
    assert_eq!(runs_not_poolable(&[off.clone(), mismatch]).map(|x| x.0), Some(SCORE_RUNS_MIXED));
    // A failed run (no windows) adds no key and is not refused for it.
    let mut failed = off.clone();
    failed.result = Err("NO_WINDOWS".into());
    assert_eq!(runs_not_poolable(&[off.clone(), failed]), None);
    // Same key: pooled exactly as before, in either order; one folder is never refused.
    let mut off2 = off.clone();
    off2.label = "r2".into();
    assert_eq!(runs_not_poolable(&[off.clone(), off2.clone()]), None);
    assert_eq!(render_json(&build_card(&[off.clone(), off2.clone()], None)).len(), render_json(&build_card(&[off2.clone(), off.clone()], None)).len());
    assert_eq!(runs_not_poolable(std::slice::from_ref(&on)), None);
    assert_eq!(runs_not_poolable(&[]), None);
    // Old keys (no render config) and keyless old runs keep today's behaviour.
    labelled.meta.save_bucket = Some("<30".into());
    let mut old = keyed(Some(true));
    old.meta.frame_gen_output = Some("xefg".into());
    assert_eq!(runs_not_poolable(&[old, labelled]), None);
}

// --- sgv2e: a renamed engine family's run (real Clancy 1.9.3 run, 2026-12-17) ---

const CLANCY: &str = "clancy-1797509522856";

/// The Clancy fixture as a run folder, with its `pack-run.json` edited by `rec`
/// (`None`: no record at all).
fn clancy_run(rec: Option<&dyn Fn(&mut serde_json::Value)>) -> PathBuf {
    let dir = fx_as(CLANCY, "director-1797509522856");
    if let Some(edit) = rec {
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(fx_src(CLANCY).join("pack-run.json")).unwrap()).unwrap();
        edit(&mut v);
        mbench_testkit::overwrite(&dir.join("pack-run.json"), v.to_string());
    }
    dir
}

/// sgv2e item 1: the meter, pipeline and crash lines are matched under the
/// run's own family (`pack-run.json` `engine_family`), exactly: the Clancy run
/// scores; the same log read as larp (no family, or another family) has no meter.
#[test]
fn sgv2e_family_meter_lines_are_read_under_the_runs_family() {
    let r = load_run(&clancy_run(Some(&|_| {})), None);
    let w = r.result.as_ref().expect("the clancy run reads its clancy_gpu meter");
    assert_eq!(w.game_build, Some(1794606036));
    // The real run's one window is read (10 meter lines, 48.47 fps); its game timer ran 1534 ms
    // behind QPC over 60008 ms, over the 2 % check, so that window alone stays out (unchanged rule).
    assert_eq!((w.windows.len(), w.windows[0].lines, w.windows[0].fps_mean), (1, 10, Some(48.47)));
    assert_eq!(w.windows[0].exclusions, ["COUNTER_DISAGREE"]);
    assert!(w.run_exclusions.is_empty(), "the launch itself is not excluded: {:?}", w.run_exclusions);
    // With the timers agreeing, the same run scores from its clancy meter lines.
    let agree = clancy_run(Some(&|_| {}));
    let d = std::fs::read_to_string(agree.join("vh/lbench-director.log")).unwrap().replace("game_ms=58474", "game_ms=60008");
    mbench_testkit::overwrite(&agree.join("vh/lbench-director.log"), d);
    let c = build_card(&[load_run(&agree, None)], None);
    assert!(c.score.is_some() && c.no_score_reason.is_none(), "{:?}", c.no_score_reason);
    assert!(c.launches.iter().all(|l| l.windows_used == 1 && l.excluded.is_empty()), "{:?}", c.launches);
    // No wildcard: the default family and another stem never read clancy lines.
    assert_eq!(load_run(&clancy_run(None), None).result.unwrap_err(), "NO_METER");
    assert_eq!(load_run(&clancy_run(Some(&|v| v["engine_family"] = "vespera".into())), None).result.unwrap_err(), "NO_METER");
    assert_eq!(load_run(&clancy_run(Some(&|v| v["engine_family"] = "clanc".into())), None).result.unwrap_err(), "NO_METER");
    // A denied stem (shape-valid) is never used as a family: read as larp.
    assert_eq!(load_run(&clancy_run(Some(&|v| v["engine_family"] = "director".into())), None).result.unwrap_err(), "NO_METER");
    // The family helpers: exact prefix only.
    let meter = std::fs::read_to_string(fx_src(CLANCY).join("meter.txt")).unwrap();
    assert!(window::parse_meter_for(&meter, "clancy").unwrap().len() >= 40);
    assert_eq!(window::parse_meter(&meter).unwrap_err(), "NO_METER");
    assert_eq!(window::parse_meter_for(&meter, "clanc").unwrap_err(), "NO_METER");
    let pipe = "2026-12-17T12:12:05Z  INFO clancy_gpu::pipeline::make: pipelines: graphics pipeline residency\n";
    assert!(window::parse_pipelines_for(pipe, "clancy").is_some() && window::parse_pipelines(pipe).is_none());
    let crash = "2026-12-17T12:12:05Z  INFO a: b\nclancy: unhandled exception 0xc0000005 at x\n";
    assert_eq!(mbench_score::crash::classify_for(crash, "clancy").unwrap().exception.as_deref(), Some("0xc0000005"));
    assert!(mbench_score::crash::classify(crash).is_none());
}

/// sgv2e item 2: a renamed family's card names the family (`Engine family`, text
/// and JSON) and a Runtime from the family's own banner line, never `larp`; with
/// no banner line it says `<stem> (version unknown)`. Larp cards are unchanged.
#[test]
fn sgv2e_family_card_labels() {
    let c = build_card(&[load_run(&clancy_run(Some(&|_| {})), None)], None);
    assert_eq!(c.runtime, ["clancy v1.9.3 b1d47523482b"]);
    assert_eq!(c.engine_family, ["clancy"]);
    let t = render_text(&c);
    assert!(t.contains("\nRuntime: clancy v1.9.3 b1d47523482b\nEngine family: clancy\n"), "{t}");
    assert!(!t.contains("Runtime: larp"), "{t}");
    let j: serde_json::Value = serde_json::from_str(&render_json(&c)).unwrap();
    assert_eq!(j["engine_family"], serde_json::json!(["clancy"]));
    assert_eq!(j["runtime"], serde_json::json!(["clancy v1.9.3 b1d47523482b"]));
    // No banner line under the family's name (and a copy record naming larp): version unknown.
    let bare = clancy_run(Some(&|v| v["build"]["copy_runtime_name"] = "larp".into()));
    let play = std::fs::read_to_string(bare.join("logs/play.log")).unwrap().replace("clancy         build", "other          build");
    mbench_testkit::overwrite(&bare.join("logs/play.log"), play);
    let c = build_card(&[load_run(&bare, None)], None);
    assert_eq!(c.runtime, ["clancy (version unknown)"]);
    assert!(render_text(&c).contains("\nRuntime: clancy (version unknown)\nEngine family: clancy\n"));
    // Larp: no engine family in the text or the JSON.
    let l = build_card(&[load_run(&fx(RUNS[0]), None)], None);
    assert!(l.engine_family.is_empty() && !render_text(&l).contains("Engine family") && !render_json(&l).contains("engine_family"));
}

/// sgv2e item 3: the Clancy run had no key because the title build id comes
/// from the Director's `START build=` line through the window analysis, which
/// failed (NO_METER, item 1). Its four inputs are now all known: a full `k3`
/// key ending with the run's `|fam=clancy`.
#[test]
fn sgv2e_family_run_gets_a_full_k3_key() {
    let r = load_run(&clancy_run(Some(&|_| {})), None);
    let key = mbench_score::comparability_key(&r).expect("a full key");
    assert_eq!(key, "k3|series-x|1440p-balanced-fg-off|1794606036|cd47e79036cf|<30|rt=|up=|upv=|osv=|mode=balanced|ratio=|res=>2560x1440|fg=off|fgx=|fgg=|al=|rt=rec|lf=inf|fam=clancy");
    let t = render_text(&build_card(&[r], None));
    assert!(t.contains("\nTitle build: 1794606036\n") && t.contains(&format!("\nComparability key: {key}\n")), "{t}");
    // Read as larp (no family) the same run still has no key: the build input is missing.
    assert!(mbench_score::comparability_key(&load_run(&clancy_run(None), None)).is_none());
}
