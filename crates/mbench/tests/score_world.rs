// SPDX-License-Identifier: GPL-3.0-or-later
//! MO-3 (SECMO3-8): `mbench score` applies the Rust analyzer's per-window
//! verdicts (SECMO-11: one source): a window whose open clock readback is 0
//! is excluded (`CLOCK_DRIFT`); a log the analyzer refuses is unusable.
//! Built from the real-run fixtures of the score crate (no coordinates).

use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn src(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("mbench-score").join("tests").join("fixtures").join(name)
}

/// The fixture laid out as a run folder, the Director log edited by `edit`.
fn run_dir(root: &Path, name: &str, edit: impl Fn(&str) -> String) -> PathBuf {
    let s = src(name);
    for (from, to) in [("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
        if let Ok(b) = std::fs::read(s.join(from)) {
            mbench_testkit::put(root, &format!("{name}/{to}"), b);
        }
    }
    let d = std::fs::read_to_string(s.join("director.txt")).unwrap();
    mbench_testkit::put(root, &format!("{name}/vh/lbench-director.log"), edit(&d).into_bytes());
    root.join(name)
}

fn score(dir: &Path) -> serde_json::Value {
    let o = Command::new(exe()).args(["score", "--json"]).arg(dir).output().unwrap();
    serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr)))
}

fn used(card: &serde_json::Value) -> u64 {
    card["launches"][0]["windows_used"].as_u64().unwrap()
}

#[test]
fn mo3_score_card_takes_the_analyzer_window_verdicts() {
    let t = mbench_testkit::temp();
    let name = "director-1797090671112";
    let clean = score(&run_dir(t.path(), name, |d| d.to_string()));
    assert_eq!(used(&clean), 2, "{clean}");
    let t2 = mbench_testkit::temp();
    let drift = score(&run_dir(t2.path(), name, |d| d.replacen("145382 SCENE 0 MEASURE_OPEN", "145382 READBACK 0 clock 0\n145382 SCENE 0 MEASURE_OPEN", 1)));
    assert_eq!(used(&drift), 1, "{drift}");
    assert!(drift.to_string().contains("CLOCK_DRIFT"), "{drift}");
    let t3 = mbench_testkit::temp();
    let refused = score(&run_dir(t3.path(), name, |d| d.replacen("145382 SCENE 0 MEASURE_OPEN", "145382 READBACK 0 wind 1\n145382 SCENE 0 MEASURE_OPEN", 1)));
    assert_eq!(used(&refused), 0, "{refused}");
    assert!(refused.to_string().contains("DIRECTOR_LOG_REFUSED") || refused.to_string().contains("DIRECTOR_LINE"), "{refused}");
}

/// R32: score CLI reads pack-run scene metadata, stills and new pm-windows
/// fields, computes day/night still delta and writes the new JSON metrics.
#[test]
fn r32_score_cli_reports_new_metrics() {
    let t = mbench_testkit::temp();
    let d = run_dir(t.path(), "director-1797090671112", |x| x.to_string());
    let png = |rgb: [u8; 3]| {
        let px: Vec<u8> = (0..8 * 8).flat_map(|_| rgb).collect();
        mbench_sweep::shot::encode_png(&mbench_sweep::shot::Rgb { w: 8, h: 8, px })
    };
    mbench_testkit::put(&d, "scene-0.png", png([0, 0, 0]));
    mbench_testkit::put(&d, "scene-1.png", png([128, 128, 128]));
    let meta = mbench_score::record::PackRunRecord::new("v02-night-coast", &"a".repeat(64), 1797090671112, Some(0)).with_scene_meta(vec![
        mbench_score::record::SceneMeta {
            scene: 0,
            time_min: Some(22 * 60),
            population: Some(mbench_score::metrics::CrowdBand::Sterile),
            pair: Some("0123456789ab".into()),
            motion: Some(mbench_score::metrics::MotionMeta {
                yaw_span_deg: 120.0,
                angular_rate_mean_deg_s: 1.0,
                angular_rate_max_deg_s: 1.5,
                translation_mean_mps: 0.0,
                translation_max_mps: 0.0,
                fov_min_deg: 50.0,
                fov_max_deg: 50.0,
                path_s: 120.0,
                window_s: 60,
            }),
        },
        mbench_score::record::SceneMeta { scene: 1, time_min: Some(12 * 60), population: Some(mbench_score::metrics::CrowdBand::Populated1), pair: Some("0123456789ab".into()), motion: None },
    ]);
    mbench_testkit::put(&d, "pack-run.json", meta.to_json().into_bytes());
    let pm = r#"{"schema":"mbench-pmwindows/1","windows":[
      {"scene":0,"status":"OK","rendered":{"low1_fps":45.0,"p99_ms":22.0,"avg_fps":50.0,"p50_ms":19.0,"p90_ms":21.0,"p95_ms":21.5,"p999_ms":25.0,"min_frame_fps":40.0,"pct_gt_33ms":2.0,"pct_gt_50ms":0.5,"low_1s_fps":44.0},"displayed":{"avg_fps":100.0}},
      {"scene":1,"status":"OK","rendered":{"low1_fps":50.0,"p99_ms":20.0,"avg_fps":60.0,"p50_ms":16.0,"p90_ms":18.0,"p95_ms":19.0,"p999_ms":22.0,"min_frame_fps":45.0,"pct_gt_33ms":1.0,"pct_gt_50ms":0.0,"low_1s_fps":55.0},"displayed":{"avg_fps":90.0}}]}"#;
    mbench_testkit::put(&d, "pm-windows.json", pm.as_bytes());
    let card = score(&d);
    let s0 = &card["scenes"][0];
    assert_eq!(s0["p90_ms"], 21.0);
    assert_eq!(s0["p999_ms"], 25.0);
    assert_eq!(s0["min_frame_fps"], 40.0);
    assert_eq!(s0["low_1s_fps"], 44.0);
    assert_eq!(s0["still"]["mean_luma"], 0.0);
    assert_eq!(s0["motion"]["yaw_span_deg"], 120.0);
    let w: Vec<&str> = s0["warnings"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(w.contains(&"NIGHT_BLIND") && w.contains(&"LIGHT_DELTA_LOW"), "{w:?}");
    assert_eq!(card["light_deltas"][0]["pair"], "0123456789ab");
    assert_eq!(card["light_deltas"][0]["day_scene"], 1);
    assert_eq!(card["light_deltas"][0]["night_scene"], 0);
    assert!(card["frame_gen_ratio"].as_f64().is_some());
}

/// scorefix item 2: `score` and `share export` refuse run folders made with different frame
/// generation settings (exit 3, nothing printed or written), in either order; folders with
/// the same k3 key score as one card, the same in either order.
#[test]
fn scorefix_score_refuses_mixed_frame_generation_in_either_order() {
    use mbench_score::record::PackRunRecord;
    let rc = |fg: bool| mbench_score::render::RenderConfig {
        upscaler: Some("fsr31".into()),
        mode: Some("balanced".into()),
        output: Some("2560x1440".into()),
        frame_gen_on: Some(fg),
        frame_gen_generator: Some("xefg".into()),
        ..Default::default()
    };
    let t = mbench_testkit::temp();
    let mk = |sub: &str, name: &str, fg: bool, bucket: &str| {
        let d = run_dir(&t.path().join(sub), name, |d| d.to_string());
        let rec = PackRunRecord::new("ld3-smoke", &"a".repeat(64), 1797090671112, Some(0))
            .with_fingerprint(Some(if fg { "1440p-balanced-fg-on" } else { "1440p-balanced-fg-off" }), Some("0123456789ab"), Some(bucket))
            .with_render_config(rc(fg));
        mbench_testkit::put(&t.path().join(sub), &format!("{name}/pack-run.json"), rec.to_json());
        d
    };
    let on = mk("a", "director-1797090671112", true, "30-70");
    let off = mk("b", "director-1797091714343", false, "30-70");
    let off2 = mk("c", "director-1797092210777", false, "30-70");
    let other = mk("d", "director-1797090671112", false, "<30");
    let run = |args: &[&str], dirs: &[&PathBuf]| Command::new(exe()).args(args).args(dirs).output().unwrap();
    for (dirs, code) in [([&on, &off], "SCORE_FG_MIXED"), ([&off, &on], "SCORE_FG_MIXED"), ([&off, &other], "SCORE_RUNS_MIXED"), ([&other, &off], "SCORE_RUNS_MIXED")] {
        for args in [&["score"][..], &["score", "--json"], &["share", "export"]] {
            let o = run(args, &dirs);
            let err = String::from_utf8_lossy(&o.stderr);
            assert_eq!(o.status.code(), Some(3), "{args:?} {err}");
            assert!(o.stdout.is_empty(), "{args:?}");
            assert!(err.contains(&format!("error: {code}: ")) && err.contains("score them separately"), "{err}");
        }
        assert_eq!(code == "SCORE_FG_MIXED", String::from_utf8_lossy(&run(&["score"], &dirs).stderr).contains("different frame generation settings"));
    }
    // Same key: one card, the same in either order (only the order of the launch rows differs).
    let a = run(&["score", "--json"], &[&off, &off2]);
    let b = run(&["score", "--json"], &[&off2, &off]);
    assert_eq!((a.status.code(), b.status.code()), (Some(0), Some(0)), "{}", String::from_utf8_lossy(&a.stderr));
    let (ja, jb): (serde_json::Value, serde_json::Value) = (serde_json::from_slice(&a.stdout).unwrap(), serde_json::from_slice(&b.stdout).unwrap());
    for f in ["score", "frame_gen_on", "comparability", "render_config", "rendered_fps", "scenes"] {
        assert_eq!(ja[f], jb[f], "{f}");
    }
    assert_eq!(ja["launches"].as_array().unwrap().len(), 2);
    assert!(ja["comparability"][0].as_str().is_some_and(|k| k.starts_with("k3|") && k.contains("|fg=off|")), "{ja}");
}
