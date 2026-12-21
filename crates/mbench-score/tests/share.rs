// SPDX-License-Identifier: GPL-3.0-or-later
//! S7/S8 tests: export and validate real run folders (read-only) plus tampering.

use mbench_score::load::load_run;
use mbench_score::share::{self, ShareDoc};
use mbench_score::validate::{self, is_ok};
use mbench_score::{build_card, RunInput};
use std::path::PathBuf;

fn real_runs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let runs = mbench_detect::config::load_or_default().runs_root;
    for day in std::fs::read_dir(runs).into_iter().flatten().flatten() {
        for r in std::fs::read_dir(day.path()).into_iter().flatten().flatten() {
            if r.path().join("pack-run.json").is_file() && r.path().join("vh").is_dir() {
                v.push(r.path());
            }
        }
    }
    v.sort();
    v
}

fn doc_of(dir: &std::path::Path) -> ShareDoc {
    let runs: Vec<RunInput> = vec![load_run(dir, None)];
    share::from_card(&build_card(&runs, None), &share::new_submission_id())
}

const R32_RESULT_KEYS: [&str; 3] = ["frame_gen_ratio", "vram_headroom", "light_deltas"];
const R32_SCENE_KEYS: [&str; 13] = [
    "p50_ms", "p90_ms", "p95_ms", "p999_ms", "min_frame_fps", "pct_gt_33ms", "pct_gt_50ms", "low_1s_fps", "still", "motion", "warnings", "vram_headroom", "frame_gen_ratio",
];

/// Strip the /4 addition and relabel as `/3`: what a `mbench-share/3` writer produced.
fn as_v3(json: &str) -> String {
    let mut v: serde_json::Value = serde_json::from_str(json).unwrap();
    v["schema"] = "mbench-share/3".into();
    v.as_object_mut().unwrap().remove("session");
    serde_json::to_string_pretty(&v).unwrap()
}

/// Strip the /3 and /4 additions and relabel as `/2`: what a `mbench-share/2` writer produced.
fn as_v2(json: &str, id: &str) -> String {
    let mut v: serde_json::Value = serde_json::from_str(&as_v3(json)).unwrap();
    v["schema"] = id.into();
    for k in R32_RESULT_KEYS {
        v["result"].as_object_mut().unwrap().remove(k);
    }
    for s in v["result"]["scenes"].as_array_mut().unwrap() {
        let o = s.as_object_mut().unwrap();
        for k in R32_SCENE_KEYS {
            o.remove(k);
        }
    }
    serde_json::to_string_pretty(&v).unwrap()
}

/// Strip the /2 and /3 additions and relabel: what a /1 (or old `lbench-share/1`) writer produced.
fn as_v1(json: &str, id: &str) -> String {
    let mut v: serde_json::Value = serde_json::from_str(&as_v2(json, id)).unwrap();
    v.as_object_mut().unwrap().remove("personal");
    for s in v["result"]["scenes"].as_array_mut().unwrap() {
        let o = s.as_object_mut().unwrap();
        o.remove("gpu_bound_pct");
        o.remove("crowd");
    }
    serde_json::to_string_pretty(&v).unwrap()
}

/// Old exact shapes (`mbench-share/3`, `/2`, `/1`, `lbench-share/1`) still parse and validate;
/// /4 is what is written. Strict per version: newer fields on an older id are refused.
#[test]
fn old_share_documents_still_parse_and_validate() {
    let doc = synthetic();
    assert_eq!(share::SCHEMA, "mbench-share/4");
    let old3 = as_v3(&share::to_json(&doc));
    let parsed3 = share::parse(&old3).expect("old /3 parses");
    assert!(parsed3.session.is_none() && parsed3.schema == "mbench-share/3");
    assert!(is_ok(&validate::validate(&parsed3)), "{:?}", validate::validate(&parsed3));
    // A parsed /3 document writes back as the same /3 shape (no session key).
    assert_eq!(share::parse(&share::to_json(&parsed3)).as_ref(), Some(&parsed3));
    assert!(!share::to_json(&parsed3).contains("\"session\""));
    for id in ["mbench-share/1", "lbench-share/1"] {
        let old = as_v1(&share::to_json(&doc), id);
        let parsed = share::parse(&old).expect("old /1 id parses");
        assert!(!parsed.personal && parsed.result.scenes[0].crowd.is_none());
        assert!(is_ok(&validate::validate(&parsed)), "{:?}", validate::validate(&parsed));
    }
    let old2 = as_v2(&share::to_json(&doc), "mbench-share/2");
    let parsed2 = share::parse(&old2).expect("old /2 parses");
    assert!(!parsed2.personal);
    assert!(is_ok(&validate::validate(&parsed2)), "{:?}", validate::validate(&parsed2));
    assert_eq!(parsed2.result.scenes[0].p50_ms, None, "old /2 has no R32 fields");
    // /4 accepted with its new key set.
    let json = share::to_json(&doc);
    assert!(share::parse(&json).is_some());
    // Strict per version: /1 with /2 fields, /2 with /3 fields, /3 with the session, unknown ids.
    let v1_with_new = json.replace("mbench-share/4", "mbench-share/1");
    assert!(share::parse(&v1_with_new).is_none(), "/1 with /2+/3 fields");
    let v2_with_new = json.replace("mbench-share/4", "mbench-share/2");
    assert!(share::parse(&v2_with_new).is_none(), "/2 with /3 fields");
    let v3_with_new = json.replace("mbench-share/4", "mbench-share/3");
    assert!(share::parse(&v3_with_new).is_none(), "/3 with the session key");
    let mut v1_one_v2_field: serde_json::Value = serde_json::from_str(&as_v1(&json, "mbench-share/1")).unwrap();
    v1_one_v2_field["result"]["scenes"][0]["gpu_bound_pct"] = serde_json::json!(null);
    assert!(share::parse(&serde_json::to_string(&v1_one_v2_field).unwrap()).is_none(), "/1 with gpu_bound_pct");
    let mut v2_one_v3_field: serde_json::Value = serde_json::from_str(&as_v2(&json, "mbench-share/2")).unwrap();
    v2_one_v3_field["result"]["scenes"][0]["p50_ms"] = serde_json::json!(null);
    assert!(share::parse(&serde_json::to_string(&v2_one_v3_field).unwrap()).is_none(), "/2 with p50_ms");
    let mut v3_extra: serde_json::Value = serde_json::from_str(&json).unwrap();
    v3_extra["result"]["extra"] = serde_json::json!(1);
    assert!(share::parse(&serde_json::to_string(&v3_extra).unwrap()).is_none(), "/3 with unknown result key");
    let mut v3_missing: serde_json::Value = serde_json::from_str(&json).unwrap();
    v3_missing["result"]["scenes"][0].as_object_mut().unwrap().remove("warnings");
    assert!(share::parse(&serde_json::to_string(&v3_missing).unwrap()).is_none(), "/3 missing scene key");
    for bad in ["xbench-share/1", "lbench-share/2", "mbench-share/5"] {
        assert!(share::parse(&json.replace("mbench-share/4", bad)).is_none(), "{bad}");
    }
}

#[test]
fn v2_fields_roundtrip_and_are_validated() {
    let mut d = synthetic();
    d.personal = true;
    d.result.scenes[0].gpu_bound_pct = Some(87.5);
    d.result.scenes[0].crowd = Some(share::ShareCrowd { peds_median: 10, peds_max: 20, vehicles_median: 4, vehicles_max: 9 });
    assert_eq!(share::parse(&share::to_json(&d)).as_ref(), Some(&d));
    assert!(is_ok(&validate::validate(&d)));
    let codes = |d: &ShareDoc| validate::validate(d).iter().map(|f| f.code).collect::<Vec<_>>();
    d.result.scenes[0].gpu_bound_pct = Some(140.0);
    assert!(codes(&d).contains(&"SCENE_GPU_BOUND_RANGE"));
    d.result.scenes[0].gpu_bound_pct = None;
    d.result.scenes[0].crowd = Some(share::ShareCrowd { peds_median: 30, peds_max: 20, vehicles_median: 4, vehicles_max: 9 });
    assert!(codes(&d).contains(&"SCENE_CROWD_INVALID"));
}

#[test]
fn real_runs_export_and_validate() {
    let dirs = real_runs();
    let mut scored = 0;
    for d in &dirs {
        let doc = doc_of(d);
        let json = share::to_json(&doc);
        assert_eq!(share::parse(&json).as_ref(), Some(&doc));
        // Privacy: no run folder name, launch time or path-like text.
        let name = d.file_name().unwrap().to_str().unwrap();
        assert!(!json.contains(name) && !json.contains("launch_utc") && !json.contains("tz_offset") && !json.contains(":\\") && !json.contains("C:/"));
        if doc.result.score.is_some() {
            scored += 1;
            let f = validate::validate(&doc);
            assert!(is_ok(&f), "{name}: {f:?}");
        }
    }
    if !dirs.is_empty() {
        assert!(scored > 0);
    }
}

fn synthetic() -> ShareDoc {
    let s = |n, fps: f64| share::ShareScene { scene: n, windows: 3, fps_median: fps, fps_min: fps - 1.0, cv_pct: Some(1.0), low1_fps: Some(fps * 0.8), p99_ms: Some(1000.0 / (fps * 0.8)), rendered_fps: Some(fps), hitches_per_min: None, gpu_bound_pct: None, crowd: None, p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, still: None, motion: None, warnings: vec![], vram_headroom: None, frame_gen_ratio: None };
    let scenes = vec![s(1, 60.0), s(2, 90.0), s(3, 45.0)];
    let score = ((60.0f64 * 90.0 * 45.0).powf(1.0 / 3.0) * 100.0 / 60.0 * 10.0).round() / 10.0;
    ShareDoc {
        schema: share::SCHEMA.into(),
        client: share::Client { tool_version: "0".into() },
        submission_id: share::new_submission_id(),
        pack: share::Pack { pack_id: Some("v02".into()), pack_sha256: Some("a".repeat(64)), route_sha256: vec![] },
        game: share::Game { title_build: None, game_exe_sha12: None, save_bucket: None },
        runtime: share::Runtime { family: None, version: None, commit: None, gpu_line: None, backend: None, launcher: None },
        hw: share::Hw { gpu_name: None, gpu_vendor_id: None, driver: None, cpu_model: None, cpu_threads: None, ram_gb: None, os_build: None },
        settings: share::Settings { preset: None, console: None, resolution: None, frame_gen: None, frame_gen_on: false },
        result: share::ShareResult { score: Some(score), score_basis: "rendered".into(), reference_fps: 60.0, rendered_fps: Some(58.0), frame_gen_fps: None, low1_fps: None, partial: false, scenes, frame_gen_ratio: None, vram_headroom: None, light_deltas: vec![] },
        validity: share::Validity { valid: true, codes: vec![], comparability_key: None, attestation: share::ATTESTATION.into() },
        date: Some("2026-12-14".into()),
        personal: false,
        session: None,
    }
}

fn session() -> share::ShareSession {
    share::ShareSession { id: "0123456789abcdef0123456789abcdef".into(), test: "extended".into(), explosions: true, part: 2, of: 5 }
}

/// 0.1.4: /4 carries the benchmark a part belongs to (or null). It round-trips; a
/// session that is not exactly the fixed object is refused by the strict parse.
#[test]
fn v4_session_roundtrips_and_bad_sessions_are_refused() {
    let mut d = synthetic();
    let null_json = share::to_json(&d);
    let v: serde_json::Value = serde_json::from_str(&null_json).unwrap();
    assert!(v.get("session").is_some_and(serde_json::Value::is_null), "/4 always writes the key");
    assert_eq!(share::parse(&null_json).as_ref(), Some(&d));
    d.session = Some(session());
    let json = share::to_json(&d);
    assert_eq!(share::parse(&json).as_ref(), Some(&d));
    assert!(is_ok(&validate::validate(&d)), "{:?}", validate::validate(&d));
    for test in share::SESSION_TESTS {
        let mut e = d.clone();
        e.session = Some(share::ShareSession { test: test.into(), ..session() });
        assert_eq!(share::parse(&share::to_json(&e)).as_ref(), Some(&e), "{test}");
    }
    let base: serde_json::Value = serde_json::from_str(&json).unwrap();
    let bad = |k: &str, x: serde_json::Value| {
        let mut b = base.clone();
        if x.is_null() {
            b["session"].as_object_mut().unwrap().remove(k);
        } else {
            b["session"][k] = x;
        }
        serde_json::to_string(&b).unwrap()
    };
    use serde_json::json;
    let cases = [
        ("id", json!("0123456789ABCDEF0123456789ABCDEF")),
        ("id", json!("0123456789abcdef0123456789abcde")),
        ("id", json!("0123456789abcdef0123456789abcdeg")),
        ("id", json!(12)),
        ("test", json!("full")),
        ("test", json!("Standard")),
        ("test", json!(1)),
        ("explosions", json!("true")),
        ("explosions", json!(1)),
        ("part", json!(6)),
        ("part", json!(0)),
        ("part", json!(-1)),
        ("part", json!("2")),
        ("part", json!(2.5)),
        ("of", json!(9)),
        ("of", json!(0)),
        ("of", json!(300)),
        ("extra", json!(1)),
        ("of", serde_json::Value::Null),
    ];
    for (k, x) in cases {
        assert!(share::parse(&bad(k, x.clone())).is_none(), "{k}: {x}");
    }
    let mut b = base.clone();
    b["session"] = json!([]);
    assert!(share::parse(&serde_json::to_string(&b).unwrap()).is_none(), "an array");
    let mut b = base.clone();
    b["session"] = json!("x");
    assert!(share::parse(&serde_json::to_string(&b).unwrap()).is_none(), "a string");
    let mut b = base;
    b.as_object_mut().unwrap().remove("session");
    assert!(share::parse(&serde_json::to_string(&b).unwrap()).is_none(), "/4 without the key");
    // A session object that is not valid never reaches a file: the writer's own check.
    assert!(!share::ShareSession { part: 6, ..session() }.valid());
    // A /3 document never writes the key, so a session there is dropped, never sent.
    let mut t = d;
    t.schema = "mbench-share/3".into();
    assert!(!share::to_json(&t).contains("\"session\""));
}

#[test]
fn synthetic_is_ok_and_tampering_is_caught() {
    let d = synthetic();
    assert!(is_ok(&validate::validate(&d)), "{:?}", validate::validate(&d));
    let codes = |d: &ShareDoc| validate::validate(d).iter().map(|f| f.code).collect::<Vec<_>>();
    let mut t = d.clone();
    t.result.score = Some(120.0);
    assert!(codes(&t).contains(&"SCORE_MISMATCH"));
    let mut t = d.clone();
    t.result.scenes[0].fps_min = 70.0;
    assert!(codes(&t).contains(&"SCENE_MIN_ABOVE_MEDIAN"));
    let mut t = d.clone();
    t.result.scenes[1].low1_fps = Some(200.0);
    assert!(codes(&t).contains(&"SCENE_LOW1_ABOVE_AVERAGE"));
    let mut t = d.clone();
    t.result.scenes[2].fps_median = 5000.0;
    assert!(codes(&t).contains(&"SCENE_FPS_OUT_OF_BOUNDS"));
    let mut t = d.clone();
    t.result.rendered_fps = Some(50.0);
    t.result.frame_gen_fps = Some(200.0);
    assert!(codes(&t).contains(&"FRAME_GEN_RATIO"));
    let mut t = d;
    t.schema = "x".into();
    assert!(codes(&t).contains(&"SCHEMA"));
    assert!(share::parse(&share::to_json(&t)).is_none());
}

#[test]
fn v3_metric_fields_roundtrip_and_validate() {
    use mbench_score::metrics::{LightDelta, MotionMeta, VramHeadroom};
    use mbench_score::still::StillStats;
    let mut d = synthetic();
    let vram = VramHeadroom { peak_used_mb: 900, min_budget_mb: 1000, peak_pct: 90.0, over_90_pct: 50.0, above_90_s: 5.0, total_s: 10.0, drops: 1, samples: 2 };
    let motion = MotionMeta {
        yaw_span_deg: 120.0,
        angular_rate_mean_deg_s: 1.0,
        angular_rate_max_deg_s: 1.5,
        translation_mean_mps: 0.0,
        translation_max_mps: 0.0,
        fov_min_deg: 50.0,
        fov_max_deg: 50.0,
        path_s: 120.0,
        window_s: 60,
    };
    d.result.scenes[0].p50_ms = Some(16.0);
    d.result.scenes[0].p90_ms = Some(18.0);
    d.result.scenes[0].p95_ms = Some(19.0);
    d.result.scenes[0].p999_ms = Some(25.0);
    d.result.scenes[0].min_frame_fps = Some(30.0);
    d.result.scenes[0].pct_gt_33ms = Some(1.5);
    d.result.scenes[0].pct_gt_50ms = Some(0.5);
    d.result.scenes[0].low_1s_fps = Some(55.0);
    d.result.scenes[0].still = Some(StillStats { mean_luma: 40.0, frac_lt8: 0.1, frac_gt250: 0.02, frac_saturated_bright: 0.01, frame_gen_on: Some(false) });
    d.result.scenes[0].motion = Some(motion);
    d.result.scenes[0].warnings = vec!["CROWD_IN_BAND".into(), "NIGHT_CLIPPED".into()];
    d.result.scenes[0].vram_headroom = Some(vram.clone());
    d.result.scenes[0].frame_gen_ratio = Some(1.2);
    d.result.frame_gen_ratio = Some(1.1);
    d.result.vram_headroom = Some(vram);
    d.result.light_deltas = vec![LightDelta {
        pair: "0123456789ab".into(),
        night_scene: 0,
        day_scene: 1,
        night_mean_luma: 20.0,
        day_mean_luma: 40.0,
        mean_luma_ratio: 0.5,
        bright_pixel_delta: 0.1,
    }];
    let json = share::to_json(&d);
    assert_eq!(share::parse(&json).as_ref(), Some(&d));
    assert!(is_ok(&validate::validate(&d)), "{:?}", validate::validate(&d));
    // The /3 serialization always carries every new key (null/[] when empty).
    let empty = synthetic();
    let ej: serde_json::Value = serde_json::from_str(&share::to_json(&empty)).unwrap();
    for k in R32_RESULT_KEYS {
        assert!(ej["result"].get(k).is_some(), "result.{k}");
    }
    for k in R32_SCENE_KEYS {
        assert!(ej["result"]["scenes"][0].get(k).is_some(), "scene.{k}");
    }
    let codes = |d: &ShareDoc| validate::validate(d).iter().map(|f| f.code).collect::<Vec<_>>();
    let mut t = d.clone();
    t.result.scenes[0].p50_ms = Some(0.0);
    assert!(codes(&t).contains(&"SCENE_FRAME_BAND_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].pct_gt_33ms = Some(101.0);
    assert!(codes(&t).contains(&"SCENE_FRAME_BAND_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].p50_ms = Some(30.0);
    assert!(codes(&t).contains(&"SCENE_PERCENTILE_ORDER"));
    let mut t = d.clone();
    t.result.scenes[0].still.as_mut().unwrap().mean_luma = 300.0;
    assert!(codes(&t).contains(&"SCENE_STILL_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].motion.as_mut().unwrap().fov_min_deg = 60.0;
    assert!(codes(&t).contains(&"SCENE_MOTION_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].vram_headroom.as_mut().unwrap().min_budget_mb = 0;
    assert!(codes(&t).contains(&"SCENE_VRAM_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].frame_gen_ratio = Some(9.0);
    assert!(codes(&t).contains(&"SCENE_FG_RATIO_RANGE"));
    let mut t = d.clone();
    t.result.scenes[0].warnings = vec!["BOGUS".into()];
    assert!(codes(&t).contains(&"SCENE_WARNING_UNKNOWN"));
    let mut t = d.clone();
    t.result.frame_gen_ratio = Some(9.0);
    assert!(codes(&t).contains(&"RESULT_FG_RATIO_RANGE"));
    let mut t = d.clone();
    t.result.vram_headroom.as_mut().unwrap().samples = 0;
    assert!(codes(&t).contains(&"RESULT_VRAM_RANGE"));
    let mut t = d.clone();
    t.result.light_deltas[0].bright_pixel_delta = 2.0;
    assert!(codes(&t).contains(&"RESULT_LIGHT_DELTA_RANGE"));
}

#[test]
fn mad_outliers() {
    let reference = [50.0, 52.0, 51.0, 49.0, 50.5, 51.5, 48.0];
    assert!(!validate::is_outlier_high(54.0, &reference));
    assert!(validate::is_outlier_high(120.0, &reference));
    assert!(!validate::is_outlier_high(120.0, &[50.0, 51.0]), "too few references to judge");
    let d = synthetic();
    let f = validate::validate_with_reference(&d, &[40.0, 41.0, 42.0, 40.5, 41.5]);
    assert!(f.iter().any(|x| x.code == "SCORE_MAD_OUTLIER" && !x.error) && is_ok(&f));
}

/// The launcher did not name itself (`MBENCH_LAUNCHER` unset): the share file's
/// `runtime.launcher` is the profile id the website derives from the family and
/// version; an unknown family stays null; a named launcher is kept as given.
#[test]
fn launcher_id_from_family_and_version() {
    let doc = |family: &str, version: &str, launcher: Option<&str>| {
        let b = mbench_score::build::BuildId { runtime_family: Some(family.into()), runtime_version: Some(version.into()), launcher: launcher.map(str::to_string), ..Default::default() };
        let meta = mbench_score::RunMeta { build: Some(b), ..Default::default() };
        let r = RunInput { label: "r".into(), result: Err("no windows".into()), meta };
        share::from_card(&build_card(&[r], None), "0123456789abcdef0123456789abcdef")
    };
    assert_eq!(doc("larp", "v1.3.1-amd-rc.3", None).runtime.launcher.as_deref(), Some("larp-amd"));
    assert_eq!(doc("no-such-runtime", "v1.3.1-amd-rc.3", None).runtime.launcher, None);
    assert_eq!(doc("larp", "v1.3.1-amd-rc.3", Some("vodka")).runtime.launcher.as_deref(), Some("vodka"));
    // The field list is unchanged.
    let v: serde_json::Value = serde_json::from_str(&share::to_json(&doc("larp", "v1.3.1-amd-rc.3", None))).unwrap();
    let mut keys: Vec<&str> = v["runtime"].as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["backend", "commit", "family", "gpu_line", "launcher", "version"]);
}

/// 0.1.2 regression (owner report, synthetic data): a one-launch part whose
/// unscored check scene 0 lost its window to `DIRECTOR_BUDGET` while the scored
/// scenes 1-3 are fine. The card is valid, and the share file says the same
/// (it used to say `valid: false, codes: [DIRECTOR_BUDGET]`).
fn budget_case(excluded_scene: u32, code: &str) -> mbench_score::Card {
    use mbench_score::window::{RunWindows, WindowFps};
    let win = |scene: u32, fps: f64, ex: Vec<String>| WindowFps { scene, lines: 40, fps_mean: Some(fps), fps_min: Some(fps - 5.0), ms_per_frame_mean: Some(1000.0 / fps), included: ex.is_empty(), exclusions: ex, crowd: None, vram_drop: false, vram_headroom: None };
    let windows = (0..4).map(|s| win(s, 40.0 + f64::from(s), if s == excluded_scene { vec![code.to_string()] } else { Vec::new() })).collect();
    let rw = RunWindows { windows, run_exclusions: Vec::new(), armed_scenes: Some(4), game_build: Some(1), skipped: Vec::new() };
    let meta = mbench_score::RunMeta { unscored_positions: vec![0], pack_sha256: Some("a".repeat(64)), ..Default::default() };
    build_card(&[RunInput { label: "director-1-p1".into(), result: Ok(rw), meta }], None)
}

#[test]
fn an_unscored_scene_exclusion_never_makes_the_share_invalid() {
    for code in ["DIRECTOR_BUDGET", "COUNTER_DISAGREE"] {
        let card = budget_case(0, code);
        let v = card.verdict();
        assert!(v.valid && !v.partial && v.codes.is_empty() && v.why.is_none(), "{code}: {v:?}");
        let doc = share::from_card(&card, "0123456789abcdef0123456789abcdef");
        assert!(doc.validity.valid && doc.validity.codes.is_empty(), "{code}: {:?}", doc.validity);
        assert_eq!(doc.validity.valid, v.valid, "one verdict");
        assert!(!doc.result.partial);
    }
}

#[test]
fn a_scored_scene_exclusion_still_makes_the_part_partial_and_not_valid() {
    for code in ["DIRECTOR_BUDGET", "COUNTER_DISAGREE"] {
        let card = budget_case(2, code);
        let v = card.verdict();
        assert!(!v.valid && v.partial && v.why == Some(mbench_score::NotValid::Partial(vec![2])), "{code}: {v:?}");
        assert_eq!(v.codes, vec![code.to_string()]);
        let doc = share::from_card(&card, "0123456789abcdef0123456789abcdef");
        assert!(!doc.validity.valid && doc.result.partial && doc.validity.codes == vec![code.to_string()], "{code}: {:?}", doc.validity);
    }
}

/// I5 (update security verification): an exclusion entry of a scored scene or
/// of the whole run that is not an upper-case code makes the result not valid
/// (fail closed); the same entry on the unscored scene still never counts.
#[test]
fn an_unreadable_exclusion_on_a_scored_scene_or_the_run_fails_closed() {
    assert!(budget_case(0, "DIRECTOR_BUDGET").verdict().valid, "the base case is valid");
    for (entry, valid) in [("scene 2: budget hit", false), ("run: lower_case", false), ("scene 3: OK_CODE, ???", false), ("scene 0: budget hit", true), ("scene 2: ", true)] {
        let mut card = budget_case(0, "DIRECTOR_BUDGET");
        card.launches[0].excluded.push(entry.to_string());
        let v = card.verdict();
        assert_eq!(v.valid, valid, "{entry}: {v:?}");
        if !valid {
            assert!(v.codes.iter().any(|c| c == mbench_score::EXCLUSION_UNREADABLE), "{entry}: {v:?}");
            assert!(!share::from_card(&card, "0123456789abcdef0123456789abcdef").validity.valid, "{entry}: one verdict");
        }
    }
}
