// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-8 MO-1a: `lbench-plan/2` camera paths (SECMO-3), the motion natives
//! and the `VsMotion` probe step (SECMO-2), the `c2lite` exemption under
//! `VsMotion` (SECMO-18 as resolved by the plan-verifier REVISE), the
//! compiler's path rules (SECMO-8, -9, -10, -19), the `vel` / `rotkey`
//! domains (SECMO-1, -9) and the reference evaluator. Synthetic (FAKE)
//! coordinates only (SECMO-16).

use mbench_pack::corpus;
use mbench_pack::fsio::PackFiles;
use mbench_pack::manifest::{self, Manifest, V3_DOMAINS};
use mbench_pack::pack::{self as p, compile, probe_step_from_cli, Compiled, ProbeMode, ProbeStep};
use mbench_pack::path::{self, Path};
use mbench_pack::plan::{self, decode, encode, EncodeParams, PlanCode};
use mbench_pack::{testpacks, vocab, Code, PackErr};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn files_with(name: &str, f: impl Fn(&str) -> String) -> PackFiles {
    let owned: Vec<(String, String)> = testpacks::MOTION_A.iter().map(|(n, t)| (n.to_string(), if *n == name { f(t) } else { t.to_string() })).collect();
    let v: Vec<(&str, &[u8])> = owned.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    PackFiles::from_memory(&v).unwrap()
}

fn motion() -> PackFiles {
    testpacks::files(&testpacks::MOTION_A).unwrap()
}

fn run(f: &PackFiles, step: ProbeStep) -> Result<Compiled, PackErr> {
    compile(f, m(), vocab::builtin(), &ProbeMode::On { step })
}

fn code(r: Result<Compiled, PackErr>) -> Code {
    match r {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e.code,
    }
}

fn params() -> EncodeParams {
    EncodeParams { nonce: [7; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true }
}

/// A two-scene pack where `pan-01` uses this path text (scene class `class`).
fn pan_path(path: &str, class: &str) -> PackFiles {
    let owned: Vec<(String, String)> = testpacks::MOTION_A
        .iter()
        .map(|(n, t)| {
            let t = match *n {
                "paths/pan-a.toml" => path.to_string(),
                "pack.toml" => t.replacen("id = \"pan-01\"\ntitle = \"Slow yaw pan, linear\"\nclass = \"probe\"", &format!("id = \"pan-01\"\ntitle = \"Slow yaw pan, linear\"\nclass = \"{class}\""), 1),
                _ => t.to_string(),
            };
            (n.to_string(), t)
        })
        .collect();
    let v: Vec<(&str, &[u8])> = owned.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    PackFiles::from_memory(&v).unwrap()
}

/// A path text from `(t_s, [x, y, z], yaw_deg)` keys (pitch -5, roll 0, fov 55).
fn keys(interp: &str, ks: &[(f64, [f64; 3], f64)]) -> String {
    let mut s = format!("interp = \"{interp}\"\n");
    for (t, p, yaw) in ks {
        s.push_str(&format!("\n[[key]]\nt_s = {t:?}\npos = [{:?}, {:?}, {:?}]\nrot_deg = [-5.0, 0.0, {yaw:?}]\nfov = 55.0\n", p[0], p[1], p[2]));
    }
    s
}

const P0: [f64; 3] = [1000.0, -2000.0, 50.0];

/// The builtin manifest with every plan native promoted to `in_game`
/// (tests only), so a non-probe class (`flight`) compiles.
fn promoted() -> Manifest {
    let t = manifest::MANIFEST_TOML;
    let cut = t.find("[[buffer]]").unwrap();
    let (natives, rest) = t.split_at(cut);
    let promoted = natives.replace("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"synthetic test promotion (tests only)\"");
    Manifest::parse(&format!("{promoted}{rest}")).unwrap()
}

fn pan_code(path: &str, class: &str) -> Result<(), Code> {
    compile(&pan_path(path, class), &promoted(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsMotion }).map(|_| ()).map_err(|e| e.code)
}

// ------------------------------------------------------------------ SECMO-2

/// SECMO-2 (as revised): each new Director native is paired by NAME with
/// its research cross-check hash, and the manifest id (copied from the
/// pinned table) equals it. GET_RENDERING_CAM has no research hash and no
/// pinned-table row: it is not in the manifest (IDLE_CAMERA is deferred).
#[test]
fn mo1a_secmo2_ids_match_research_by_name() {
    let pairs = [
        ("SET_CAM_ACTIVE", 0x9EC7_FF37_78D6_A435u64),
        ("DOES_CAM_EXIST", 0x89B0_28FB_EAC5_2BA8),
        ("IS_CAM_RENDERING", 0x3AC9_2C60_BBEA_0759),
        ("GET_FINAL_RENDERED_CAM_COORD", 0x13D4_BE90_ACAD_1FDA),
        ("GET_FRAME_COUNT", 0x030E_FF3E_8820_56A7),
        ("SET_FOCUS_POS_AND_VEL", 0x99BA_BF1D_DA09_1077),
        ("CLEAR_FOCUS", 0x1B6C_1041_7933_5083),
    ];
    for (name, id) in pairs {
        let d = m().director.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(d.native_id, id, "{name}");
        assert_eq!(d.proof, manifest::Proof::TableOnly, "{name}");
    }
    assert!(m().director.iter().all(|d| d.name != "GET_RENDERING_CAM"), "GET_RENDERING_CAM is not in the pinned table");
    assert!(m().director.len() <= 64, "LB_DNATIVE_COUNT fits the call-set bitmask");
    // The focus velocity is in the named vel domain; rotkey is key-only.
    let fs = m().director_native("focus_set").unwrap().1;
    assert_eq!(fs.args, vec![manifest::ArgShape::V3(manifest::V3_WORLD), manifest::ArgShape::V3(manifest::V3_VEL)]);
    assert_eq!(V3_DOMAINS[manifest::V3_VEL as usize].name, "vel");
    assert_eq!(f32::from_bits(manifest::VEL_BOUND_BITS), 100.0);
    assert_eq!(f32::from_bits(manifest::ROTKEY_YAW_BOUND_BITS), 4.0 * f32::from_bits(manifest::RAD_BOUND_BITS));
    let canon = String::from_utf8(m().canon.clone()).unwrap();
    assert!(canon.contains("v3\t2\tvel\tc2c80000\t42c80000\tc2c80000\t42c80000\tc2c80000\t42c80000\n"));
    assert!(canon.contains("v3\t3\trotkey\tc0c90fdb\t40c90fdb\tc0c90fdb\t40c90fdb\tc1c90fdb\t41c90fdb\n"));
    // A plan native taking rotkey or vel is refused by the manifest parser.
    for d in ["rotkey", "vel"] {
        let t = manifest::MANIFEST_TOML.replacen("args = [\"handle camera\", \"v3 world\", \"bool\"]", &format!("args = [\"handle camera\", \"v3 {d}\", \"bool\"]"), 1);
        assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest, "{d}");
    }
}

/// SECMO-2: the closed `VsMotion` step: exact plan and Director sets, the
/// exact CLI name.
#[test]
fn mo1a_vs_motion_golden_sets_and_cli() {
    assert_eq!(ProbeStep::VsMotion.plan_set(m()), ProbeStep::VsBase.plan_set(m()));
    let mut dn: Vec<&str> = ProbeStep::VsMotion.director_set(m()).iter().map(|&i| m().director[i as usize].action.as_str()).collect();
    dn.sort_unstable();
    // MO-3 (SECMO3-1): a clock record adds clock_minutes, a weather record weather_next
    // and weather_clear_persist, in every step that carries clock and weather.
    let mut want = vec![
        "player_ped_id",
        "game_timer",
        "entity_coords",
        "clock_hours",
        "cam_render_off",
        "cam_destroy",
        "freeze",
        "request_collision",
        "has_collision",
        "cam_rendering",
        "final_cam_coord",
        "frame_count",
        "focus_set",
        "focus_clear",
        "clock_minutes",
        "weather_next",
        "weather_clear_persist",
        // R21: the player guard's readbacks (every step but the corpus).
        "player_dead",
        "player_health",
        "player_water",
        "weather_override_clear",
        "weather_unfreeze",
        "wind_reset",
        "time_scale_reset",
        "clock_unpause",
    ];
    want.sort_unstable();
    assert_eq!(dn, want);
    for s in [ProbeStep::LD3Smoke, ProbeStep::VsBase] {
        for n in ["cam_rendering", "final_cam_coord", "frame_count", "focus_set", "focus_clear", "cam_set_active", "cam_exists"] {
            let (i, _) = m().director_native(n).unwrap();
            assert!(!s.director_set(m()).contains(&i), "{s:?} {n}");
        }
    }
    assert_eq!(probe_step_from_cli("vs-motion").unwrap(), ProbeStep::VsMotion);
    for s in ["VsMotion", "vs-motion ", " vs-motion", "VS-MOTION", "vs_motion", "vsmotion", "vs-motion-2", "motion"] {
        assert_eq!(probe_step_from_cli(s).unwrap_err().code, Code::ProbeStepUnknown, "{s:?}");
    }
}

/// SECMO-2: the call-set rules: a path header adds the readiness/readback
/// natives, `focus = camera` the focus pair; a static camera adds neither.
#[test]
fn mo1a_call_set_rules() {
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    let names = |recs: &[plan::Record]| -> Vec<String> { m().director_call_set(recs).iter().map(|&i| m().director[i as usize].action.clone()).collect() };
    let all = names(&c.records);
    for n in ["cam_rendering", "final_cam_coord", "frame_count", "focus_set", "focus_clear"] {
        assert!(all.iter().any(|x| x == n), "{n}");
    }
    assert!(m().director_call_set(&c.records).iter().all(|i| ProbeStep::VsMotion.director_set(m()).contains(i)));
    let scene = |s: u16| -> Vec<plan::Record> { c.records.iter().filter(|r| r.scene == s).cloned().collect() };
    let pan = names(&scene(1));
    assert!(pan.iter().any(|x| x == "cam_rendering") && !pan.iter().any(|x| x == "focus_set" || x == "focus_clear"), "linear pan, no focus");
    let stat = names(&scene(0));
    assert!(!stat.iter().any(|x| ["cam_rendering", "final_cam_coord", "frame_count", "focus_set", "focus_clear", "cam_set_active", "cam_exists"].contains(&x.as_str())), "static camera");
}

/// SECMO-2 / SECMO-18: a path under `VsBase` (or any step but `VsMotion`)
/// is refused: compile CAP_MISSING (the exemption is VsMotion's only),
/// `check_records` and `encode` PROBE_STEP_SET.
#[test]
fn mo1a_path_outside_vs_motion_is_refused() {
    for s in [ProbeStep::VsBase, ProbeStep::LD3Smoke] {
        assert_eq!(code(run(&motion(), s)), Code::CapMissing, "{s:?}");
    }
    assert_eq!(code(compile(&motion(), m(), vocab::builtin(), &ProbeMode::Off)), Code::CapMissing);
    let mut c = run(&motion(), ProbeStep::VsMotion).unwrap();
    assert_eq!(ProbeStep::VsBase.check_records(m(), &c.records).unwrap_err().code, Code::ProbeStepSet);
    assert_eq!(ProbeStep::LD3Smoke.check_records(m(), &c.records).unwrap_err().code, Code::ProbeStepSet);
    c.probe_step = Some(ProbeStep::VsBase);
    assert_eq!(encode(&c, m(), &params()).unwrap_err().code, Code::ProbeStepSet);
    // The static scene alone is still a valid VsBase plan.
    let only_static: Vec<plan::Record> = run(&motion(), ProbeStep::VsMotion).unwrap().records.into_iter().filter(|r| r.scene == 0).collect();
    assert!(ProbeStep::VsBase.check_records(m(), &only_static).is_ok());
}

/// SECMO-18 (exemption chosen by the plan-verifier REVISE): `c2lite` under
/// `VsMotion` compiles while `per_frame_tick` is `static`; without
/// `VsMotion` and without `in_game` it is CAP_MISSING; with the cap
/// promoted it compiles without the step (Quick/Standard behaviour is
/// unchanged: tests/v1_5a.rs).
#[test]
fn mo1a_secmo18_c2lite_exemption_only_under_vs_motion() {
    assert_eq!(vocab::builtin().cap("per_frame_tick"), Some(vocab::CapStatus::Static));
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    assert_eq!(c.probe_step, Some(ProbeStep::VsMotion));
    assert!(c.records.iter().any(|r| r.kind == plan::KIND_PATH_HEADER));
    assert_eq!(code(run(&motion(), ProbeStep::VsBase)), Code::CapMissing);
    let caps = vocab::CAPS_TOML.replace("name = \"per_frame_tick\"\nstatus = \"static\"", "name = \"per_frame_tick\"\nstatus = \"in_game\"");
    let v = vocab::Vocab::parse(vocab::TAGS_TOML, &caps, vocab::DENYLIST_TXT).unwrap();
    // With the cap in game the scene rules pass; VsBase then refuses the path records.
    assert_eq!(compile(&motion(), m(), &v, &ProbeMode::On { step: ProbeStep::VsBase }).unwrap_err().code, Code::ProbeStepSet);
}

// ------------------------------------------------------------------ SECMO-3

/// The compiled layout: header right after render_cams, then 3 n keys;
/// knots only on centripetal cam_coord keys; the plan round-trips.
#[test]
fn mo1a_plan2_layout_and_round_trip() {
    assert_eq!(plan::VERSION, 2);
    assert_eq!(plan::knot_cell(m()), Some(plan::PATH_KNOT_CELL_OF_COORD));
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    let e = encode(&c, m(), &params()).unwrap();
    let d = decode(&e.bytes, m()).unwrap();
    assert_eq!(d.records, c.records);
    for (s, interp, focus, n) in [(1u16, plan::INTERP_LINEAR, false, 4u16), (2, plan::INTERP_CENTRIPETAL, true, 5)] {
        let h = c.records.iter().position(|r| r.scene == s && r.kind == plan::KIND_PATH_HEADER).unwrap();
        let act = |i: usize| m().exec(c.records[i].index as usize).unwrap().action.as_str();
        assert_eq!(act(h - 1), "render_cams");
        assert_eq!(act(h), "cam_create");
        assert_eq!(plan::header_fields(c.records[h].cells[0]), Some(plan::PathHeader { interp, focus, count: n }));
        for i in 0..n as usize {
            for (j, a) in plan::KEY_ACTIONS.iter().enumerate() {
                let r = &c.records[h + 1 + 3 * i + j];
                assert_eq!((act(h + 1 + 3 * i + j), r.kind, r.every_frames, r.at_frame), (*a, plan::KIND_PATH_KEY, 0, 0));
            }
        }
        let p = path::from_records(m(), &c.records, s).unwrap();
        assert_eq!(p.keys.len(), n as usize);
        assert_eq!(p.keys[0].t_ms, 0);
        assert!(p.keys.last().unwrap().t_ms as u64 >= p::path_cover_ms(60, 60));
        if interp == plan::INTERP_LINEAR {
            assert!(p.keys.iter().all(|k| k.knot == 0.0));
        } else {
            assert!(p.keys.windows(2).all(|w| w[1].knot - w[0].knot >= 0.01));
        }
    }
    // No path record carries a coordinate-free action: every kind 1 is a camera key.
    assert!(c.records.iter().filter(|r| r.kind == plan::KIND_PATH_KEY).all(|r| plan::KEY_ACTIONS.contains(&m().exec(r.index as usize).unwrap().action.as_str())));
}

/// SECMO-3 acceptance: one vector per listed malformation, with its exact
/// code, and the committed `motion-cases` file is current.
#[test]
fn mo1a_motion_cases_exact_codes() {
    use PlanCode::*;
    let list = corpus::motion_case_list(m());
    let got = |n: &str| list.iter().find(|(x, _, _)| x == n).unwrap_or_else(|| panic!("{n}")).2;
    let want: &[(&str, PlanCode)] = &[
        ("base-ok", Ok),
        ("kind-3-on-key", PlanRecord),
        ("kind-4-on-action", PlanRecord),
        ("kind-127-on-key", PlanRecord),
        ("kind-255-on-action", PlanRecord),
        ("kind-1-on-action", PlanRecord),
        ("kind-2-on-action", PlanRecord),
        ("key-every-frames-1", PlanRecord),
        ("key-at-frame-1", PlanRecord),
        ("key-non-camera-index", PlanRecord),
        ("key-cam-active-index", PlanRecord),
        ("header-not-cam-create", PlanRecord),
        ("header-at-ms-1", PlanRecord),
        ("keys-unsorted", PathShape),
        ("keys-duplicate-time", PathShape),
        ("key-first-not-zero", PathShape),
        ("key-time-mismatch-rot", PathShape),
        ("key-time-mismatch-fov", PathShape),
        ("key-order-swapped", PathShape),
        ("header-without-camera", PathShape),
        ("header-before-camera", PathShape),
        ("two-headers", PathShape),
        ("header-count-0", ArgDomain),
        ("header-count-1", ArgDomain),
        ("header-count-max-plus-1", ArgDomain),
        ("header-count-short", PathShape),
        ("header-count-long", PathShape),
        ("header-interp-2", ArgDomain),
        ("header-focus-2", ArgDomain),
        ("header-high-bytes", PlanPad),
        ("header-cell1-nonzero", PlanPad),
        ("key-outside-block", PathShape),
        ("block-open-at-end", PathShape),
        ("block-cut-by-action", PathShape),
        ("key-in-other-scene", PathShape),
        ("oneshot-fov-after-header", PathShape),
        ("cam-create-after-header", PathShape),
        ("oneshot-coord-before-header", PathShape),
        ("knot-equal", PathShape),
        ("knot-decreasing", PathShape),
        ("knot-min-delta-edge-plus-1ulp", Ok),
        ("knot-nan", ArgDomain),
        ("knot-pinf", ArgDomain),
        ("knot-negative", ArgDomain),
        ("knot-subnormal", ArgDomain),
        ("knot-over-max", ArgDomain),
        ("knot-max-last", Ok),
        ("knot-first-nonzero", PathShape),
        ("knot-first-neg-zero", PathShape),
        ("knot-high-bytes", PlanPad),
        ("linear-knot-nonzero", PathShape),
        ("knot-on-oneshot-coord", PlanPad),
        ("rotkey-yaw-hi", Ok),
        ("rotkey-yaw-lo", Ok),
        ("rotkey-yaw-3pi", Ok),
        ("rotkey-yaw-hi-out-1ulp", ArgDomain),
        ("rotkey-yaw-lo-out-1ulp", ArgDomain),
        ("rotkey-yaw-nan", ArgDomain),
        ("rotkey-pitch-out-1ulp", ArgDomain),
        ("rotkey-roll-out-1ulp", ArgDomain),
        ("action-rot-yaw-3pi", ArgDomain),
        ("key-coord-world-out", ArgDomain),
        ("key-fov-out", ArgDomain),
        ("key-fov-cell2-pad", PlanPad),
        ("key-rot-cell5-pad", PlanPad),
        ("key-coord-cell5-pad", PlanPad),
        ("key-handle-nonzero", ArgDomain),
        ("version-1", PlanVersion),
    ];
    for (n, c) in want {
        assert_eq!(got(n), *c, "{n}");
    }
    assert!(list.len() >= 70, "{} vectors", list.len());
    let committed = include_str!("corpus/motion-cases");
    assert_eq!(corpus::motion_cases(m()), committed.replace("\r\n", "\n"), "regenerate tests/corpus/motion-cases (cargo test -p mbench-pack --test motion -- --ignored print_motion_cases --nocapture)");
}

#[test]
#[ignore]
fn print_motion_cases() {
    print!("{}", corpus::motion_cases(m()));
}

// ------------------------------------------------------------------ SECMO-8/-9/-10/-19

/// SECMO-19 speed caps at the edge (linear chord speed is exact): 5 m/s for
/// non-flight classes, 65 m/s for flight.
#[test]
fn mo1a_speed_caps_edges() {
    let two = |dx: f64| keys("linear", &[(0.0, P0, 10.0), (120.0, [P0[0] + dx, P0[1], P0[2]], 10.0)]);
    assert_eq!(pan_code(&two(600.0), "probe"), Ok(()));
    assert_eq!(pan_code(&two(600.001), "probe"), Err(Code::PathBounds));
    assert_eq!(pan_code(&two(7800.0), "flight"), Ok(()));
    assert_eq!(pan_code(&two(7800.25), "flight"), Err(Code::PathBounds));
    assert_eq!(pan_code(&two(600.001), "flight"), Ok(()));
    assert_eq!(p::PATH_SPEED_CAP_MPS, 5.0);
    assert_eq!(p::PATH_FLIGHT_SPEED_CAP_MPS, 65.0);
}

/// SECMO-19 / SECMO-9: the angular-rate cap (3 deg/s outside flight), the
/// yaw step (< 180 degrees between keys) and a 400-degree pan that compiles.
#[test]
fn mo1a_angular_rate_and_yaw_step() {
    let pan = |y: [f64; 4]| keys("linear", &[(0.0, P0, y[0]), (50.0, P0, y[1]), (100.0, P0, y[2]), (125.0, P0, y[3])]);
    assert_eq!(pan_code(&pan([0.0, 150.0, 300.0, 375.0]), "probe"), Ok(()));
    assert_eq!(pan_code(&pan([0.0, 150.0, 300.0, 375.001]), "probe"), Err(Code::PathBounds));
    let step = |d: f64| keys("linear", &[(0.0, P0, 0.0), (60.0, P0, d), (125.0, P0, d)]);
    assert_eq!(pan_code(&step(179.999), "flight"), Ok(()));
    assert_eq!(pan_code(&step(180.0), "flight"), Err(Code::PathBounds));
    // SECMO-9: a 400-degree unwrapped pan (rotkey, under 8 pi).
    assert_eq!(pan_code(&keys("linear", &[(0.0, P0, 10.0), (45.0, P0, 143.333), (90.0, P0, 276.667), (135.0, P0, 410.0)]), "probe"), Ok(()));
    // Beyond 8 pi (1440 degrees) the key is outside rotkey: ARG_DOMAIN.
    let ks: Vec<(f64, [f64; 3], f64)> = (0..12).map(|i| (i as f64 * 9.0 + if i == 11 { 30.0 } else { 0.0 }, P0, i as f64 * 145.0)).collect();
    assert_eq!(pan_code(&keys("linear", &ks), "flight"), Err(Code::ArgDomain));
}

/// SECMO-10: the path covers settle + window (120 s with the Director's
/// fixed timings); keys start at 0 and are >= 100 ms apart; at most 600 s.
#[test]
fn mo1a_path_coverage_and_key_times() {
    assert_eq!(p::path_cover_ms(60, 60), 120_000);
    assert_eq!(p::path_cover_ms(10, 30), 70_000);
    let cover = |t: f64| keys("linear", &[(0.0, P0, 10.0), (t, P0, 10.0)]);
    assert_eq!(pan_code(&cover(120.0), "probe"), Ok(()));
    assert_eq!(pan_code(&cover(119.999), "probe"), Err(Code::Timing));
    assert_eq!(pan_code(&cover(600.0), "probe"), Ok(()));
    assert_eq!(pan_code(&cover(600.001), "probe"), Err(Code::Timing));
    let gap = keys("linear", &[(0.0, P0, 10.0), (0.05, P0, 10.0), (125.0, P0, 10.0)]);
    assert_eq!(pan_code(&gap, "probe"), Err(Code::Timing));
    let late = keys("linear", &[(1.0, P0, 10.0), (125.0, P0, 10.0)]);
    assert_eq!(pan_code(&late, "probe"), Err(Code::Timing));
    let many: Vec<(f64, [f64; 3], f64)> = (0..=plan::PATH_MAX_KEYS as usize).map(|i| (i as f64 * 3.0, P0, 10.0)).collect();
    assert_eq!(pan_code(&keys("linear", &many), "probe"), Err(Code::PathBounds));
    let max: Vec<(f64, [f64; 3], f64)> = (0..plan::PATH_MAX_KEYS as usize).map(|i| (i as f64 * 3.0, P0, 10.0)).collect();
    assert_eq!(pan_code(&keys("linear", &max), "probe"), Ok(()));
}

/// SECMO-8: centripetal keys closer than 0.1 m are refused; a linear pan
/// with coincident positions compiles.
#[test]
fn mo1a_centripetal_min_spacing() {
    let near = |d: f64| keys("catmull-rom", &[(0.0, P0, 10.0), (30.0, [P0[0] + d, P0[1], P0[2]], 10.0), (125.0, [P0[0] + 200.0, P0[1], P0[2]], 10.0)]);
    assert_eq!(pan_code(&near(0.05), "probe"), Err(Code::PathBounds));
    assert_eq!(pan_code(&near(0.125), "probe"), Ok(()));
    assert_eq!(pan_code(&keys("linear", &[(0.0, P0, 10.0), (30.0, P0, 20.0), (125.0, P0, 30.0)]), "probe"), Ok(()));
}

/// SECMO-19: the sampled centripetal curve must stay in the world domain
/// (overshoot above the z bound is refused although every key is inside).
#[test]
fn mo1a_sampled_overshoot_is_refused() {
    let arc = |z: f64| keys("catmull-rom", &[(0.0, [0.0, 0.0, z - 100.0], 10.0), (30.0, [300.0, 0.0, z], 10.0), (60.0, [600.0, 0.0, z], 10.0), (125.0, [900.0, 0.0, z - 100.0], 10.0)]);
    let top = 4999.5;
    // Check the premise: the reference curve rises above every key.
    let pk = {
        let pos: Vec<[f32; 3]> = [[0.0f32, 0.0, (top - 100.0) as f32], [300.0, 0.0, top as f32], [600.0, 0.0, top as f32], [900.0, 0.0, (top - 100.0) as f32]].to_vec();
        let k = path::centripetal_knots(&pos);
        let t = [0u32, 30_000, 60_000, 125_000];
        Path { interp: plan::INTERP_CENTRIPETAL, focus: false, keys: (0..4).map(|i| path::Key { t_ms: t[i], pos: pos[i], rot: [0.0; 3], fov: 55.0, knot: k[i] }).collect() }
    };
    let peak = (0..=1000u64).map(|j| path::eval(&pk, 30_000_000 + 30_000 * j).unwrap().pos[2]).fold(f32::MIN, f32::max);
    assert!(peak > 5000.0, "premise: the curve overshoots the z bound ({peak})");
    assert_eq!(pan_code(&arc(top), "flight"), Err(Code::PathBounds));
    assert_eq!(pan_code(&arc(top - 100.0), "flight"), Ok(()));
}

/// SECMO-19: `focus` needs a c2lite camera; a one-shot FOV event conflicts
/// with a camera path.
#[test]
fn mo1a_focus_and_fov_set_rules() {
    let f = files_with("paths/cam-a.toml", |t| t.replacen("interp = \"linear\"", "interp = \"linear\"\nfocus = \"camera\"", 1));
    assert_eq!(code(run(&f, ProbeStep::VsMotion)), Code::PathBounds);
    let f = files_with("pack.toml", |t| t.replacen("camera = { type = \"c2lite\", path = \"paths/pan-a.toml\" }", "camera = { type = \"c2lite\", path = \"paths/pan-a.toml\" }\nevents = [{ at_frame = 10, action = \"fov-set\", value = 50.0 }]", 1));
    assert_eq!(code(run(&f, ProbeStep::VsMotion)), Code::ClassRule);
    // focus = "camera" is the only value.
    let f = files_with("paths/dolly-a.toml", |t| t.replacen("focus = \"camera\"", "focus = \"player\"", 1));
    assert!(run(&f, ProbeStep::VsMotion).is_err());
}

/// The pack hash of packs without `focus` is unchanged by the new optional
/// field (it is skipped in the canonical JSON when absent).
#[test]
fn mo1a_focus_absent_keeps_canonical_json() {
    let a = run(&motion(), ProbeStep::VsMotion).unwrap();
    let f = files_with("paths/dolly-a.toml", |t| t.replacen("focus = \"camera\"\n", "", 1));
    let b = run(&f, ProbeStep::VsMotion).unwrap();
    assert_ne!(a.pack_sha256, b.pack_sha256);
    let h = b.records.iter().find(|r| r.scene == 2 && r.kind == plan::KIND_PATH_HEADER).unwrap();
    assert!(!plan::header_fields(h.cells[0]).unwrap().focus);
}

// ------------------------------------------------------------------ evaluator

/// An independent f64 centripetal Catmull-Rom (Barry-Goldman with the same
/// phantom end points), for the reference evaluator check.
fn cr64(p: &Path, t_ms: f64) -> [f64; 3] {
    let n = p.keys.len();
    let i = (0..n - 1).rev().find(|&i| f64::from(p.keys[i].t_ms) <= t_ms).unwrap();
    let (a, b) = (&p.keys[i], &p.keys[i + 1]);
    let s = (t_ms - f64::from(a.t_ms)) / f64::from(b.t_ms - a.t_ms);
    let pos = |k: &path::Key| k.pos.map(f64::from);
    let (p1, p2) = (pos(a), pos(b));
    let (k1, k2) = (f64::from(a.knot), f64::from(b.knot));
    let (p0, k0) = if i == 0 { ([0, 1, 2].map(|c| 2.0 * p1[c] - p2[c]), 2.0 * k1 - k2) } else { (pos(&p.keys[i - 1]), f64::from(p.keys[i - 1].knot)) };
    let (p3, k3) = if i + 2 == n { ([0, 1, 2].map(|c| 2.0 * p2[c] - p1[c]), 2.0 * k2 - k1) } else { (pos(&p.keys[i + 2]), f64::from(p.keys[i + 2].knot)) };
    let u = k1 + s * (k2 - k1);
    [0, 1, 2].map(|c| {
        let a1 = (p0[c] * (k1 - u) + p1[c] * (u - k0)) / (k1 - k0);
        let a2 = (p1[c] * (k2 - u) + p2[c] * (u - k1)) / (k2 - k1);
        let a3 = (p2[c] * (k3 - u) + p3[c] * (u - k2)) / (k3 - k2);
        let b1 = (a1 * (k2 - u) + a2 * (u - k0)) / (k2 - k0);
        let b2 = (a2 * (k3 - u) + a3 * (u - k1)) / (k3 - k1);
        (b1 * (k2 - u) + b2 * (u - k1)) / (k2 - k1)
    })
}

/// SECMO-8: the f32 reference evaluator is within 1 mm of an f64
/// Barry-Goldman over >= 1,000 sampled times per path, exact at keys within
/// 1 mm, and the linear rotation/FOV are within 0.01 degree; the pushed yaw
/// is in (-pi, pi] and continuous modulo 2 pi.
#[test]
fn mo1a_reference_evaluator_matches_f64() {
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    for s in [1u16, 2] {
        let p = path::from_records(m(), &c.records, s).unwrap();
        let end = p.keys.last().unwrap().t_ms;
        let mut prev_yaw: Option<f32> = None;
        for j in 0..=1200u64 {
            let t_us = u64::from(end) * 1000 * j / 1200;
            let e = path::eval(&p, t_us).unwrap();
            let t_ms = t_us as f64 / 1000.0;
            let want = if p.interp == plan::INTERP_CENTRIPETAL {
                cr64(&p, t_ms.min(f64::from(end) - 1e-9))
            } else {
                let i = (0..p.keys.len() - 1).rev().find(|&i| f64::from(p.keys[i].t_ms) <= t_ms).unwrap();
                let (a, b) = (&p.keys[i], &p.keys[i + 1]);
                let u = ((t_ms - f64::from(a.t_ms)) / f64::from(b.t_ms - a.t_ms)).min(1.0);
                [0, 1, 2].map(|c| f64::from(a.pos[c]) + u * (f64::from(b.pos[c]) - f64::from(a.pos[c])))
            };
            for (c, (got, w)) in e.pos.iter().zip(&want).enumerate() {
                assert!((f64::from(*got) - w).abs() < 1e-3, "scene {s} t {t_us} c {c}");
            }
            let pi = std::f32::consts::PI;
            assert!(e.rot[2] > -pi - 1e-6 && e.rot[2] <= pi + 1e-6);
            if let Some(py) = prev_yaw {
                let mut d = f64::from(e.rot[2] - py);
                while d > std::f64::consts::PI {
                    d -= std::f64::consts::TAU;
                }
                while d < -std::f64::consts::PI {
                    d += std::f64::consts::TAU;
                }
                assert!(d.abs().to_degrees() < 1.0, "yaw continuous mod 2 pi");
            }
            prev_yaw = Some(e.rot[2]);
        }
        for k in &p.keys {
            let e = path::eval(&p, u64::from(k.t_ms) * 1000).unwrap();
            assert!(e.pos.iter().zip(&k.pos).all(|(a, b)| (a - b).abs() < 1e-3));
            assert!((e.fov - k.fov).abs() < 0.01);
        }
    }
}

/// SECMO-1 support: every pushed pose of the motion paths is inside the
/// native cell domains (world / rot / FOV), as the Director's one
/// encode+check path will require.
#[test]
fn mo1a_evaluated_poses_are_in_cell_domains() {
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    let (w, r) = (&V3_DOMAINS[manifest::V3_WORLD as usize], &V3_DOMAINS[manifest::V3_ROT as usize]);
    for s in [1u16, 2] {
        let p = path::from_records(m(), &c.records, s).unwrap();
        let end = u64::from(p.keys.last().unwrap().t_ms) * 1000;
        for j in 0..=2000u64 {
            let e = path::eval(&p, end * j / 1900).unwrap();
            assert!((0..3).all(|i| plan::f32_bits_in(e.pos[i].to_bits(), w.lo[i], w.hi[i]) && plan::f32_bits_in(e.rot[i].to_bits(), r.lo[i], r.hi[i])));
            assert!((5.0..=130.0).contains(&e.fov));
            assert_eq!(e.exhausted, end * j / 1900 >= end);
        }
    }
}


// ------------------------------------------------------------------ MO-1b

/// V1-8 MO-1b (SECMO-8 acceptance): the reference poses the C Director's
/// evaluator is compared against (`director/tests` reads
/// `tests/corpus/motion-poses`, < 1 mm / 0.01 degree, >= 1,000 times per
/// path). One LF line per sample of the synthetic `motion-a` paths (FAKE
/// coordinates, SECMO-16): `scene \t t_us \t px py pz rx ry rz fov (f32 bits,
/// hex) \t exhausted`. Times: 1,201 evenly spaced over [0, last key + 2 s],
/// every key time and 1 us before it.
fn motion_poses() -> String {
    let c = run(&motion(), ProbeStep::VsMotion).unwrap();
    let mut s = String::new();
    for sc in [1u16, 2] {
        let p = path::from_records(m(), &c.records, sc).unwrap();
        let end = u64::from(p.keys.last().unwrap().t_ms) * 1000 + 2_000_000;
        let mut ts: Vec<u64> = (0..=1200u64).map(|j| end * j / 1200).collect();
        for k in &p.keys {
            let t = u64::from(k.t_ms) * 1000;
            ts.push(t);
            if t > 0 {
                ts.push(t - 1);
            }
        }
        ts.sort_unstable();
        ts.dedup();
        for t in ts {
            let e = path::eval(&p, t).unwrap();
            let b: Vec<String> = e.pos.iter().chain(e.rot.iter()).chain(std::iter::once(&e.fov)).map(|x| format!("{:08x}", x.to_bits())).collect();
            s.push_str(&format!("{sc}\t{t}\t{}\t{}\n", b.join(" "), u8::from(e.exhausted)));
        }
    }
    s
}

#[test]
fn mo1b_motion_poses_are_committed() {
    let committed = include_str!("corpus/motion-poses");
    let got = motion_poses();
    assert!(got.lines().count() >= 2 * 1201);
    assert_eq!(got, committed.replace("\r\n", "\n"), "regenerate tests/corpus/motion-poses (cargo test -p mbench-pack --test motion -- --ignored print_motion_poses --nocapture)");
}

#[test]
#[ignore]
fn print_motion_poses() {
    print!("{}", motion_poses());
}

// ------------------------------------------------------------------ MO-1c

/// `pan_path` with the `pan-01` tags replaced (`far-detail` -> `tags`).
fn pan_tagged(path: &str, class: &str, tags: &str) -> PackFiles {
    let owned: Vec<(String, String)> = testpacks::MOTION_A
        .iter()
        .map(|(n, t)| {
            let t = match *n {
                "paths/pan-a.toml" => path.to_string(),
                "pack.toml" => {
                    let old = "id = \"pan-01\"\ntitle = \"Slow yaw pan, linear\"\nclass = \"probe\"\ntags = [\"far-detail\"]";
                    assert!(t.contains(old), "motion-a pan-01 header changed");
                    t.replacen(old, &format!("id = \"pan-01\"\ntitle = \"Slow yaw pan, linear\"\nclass = \"{class}\"\ntags = {tags}"), 1)
                }
                _ => t.to_string(),
            };
            (n.to_string(), t)
        })
        .collect();
    let v: Vec<(&str, &[u8])> = owned.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    PackFiles::from_memory(&v).unwrap()
}

/// MO-1c BD-MO1c-2: a probe-class scene tagged `fast-traversal` gets the
/// flight caps (65 m/s, 20 deg/s) with the real manifest under `VsMotion`;
/// without the tag, or in any other non-flight class, the 5 m/s / 3 deg/s
/// caps stay. Edges as in `mo1a_speed_caps_edges`.
#[test]
fn mo1c_probe_flight_caps_need_the_fast_traversal_tag() {
    let real = |path: &str, class: &str, tags: &str| run(&pan_tagged(path, class, tags), ProbeStep::VsMotion).map(|_| ()).map_err(|e| e.code);
    let prom = |path: &str, class: &str, tags: &str| compile(&pan_tagged(path, class, tags), &promoted(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsMotion }).map(|_| ()).map_err(|e| e.code);
    let two = |dx: f64| keys("linear", &[(0.0, P0, 10.0), (120.0, [P0[0] + dx, P0[1], P0[2]], 10.0)]);
    let ft = "[\"fast-traversal\", \"streaming\"]";
    assert_eq!(real(&two(7800.0), "probe", ft), Ok(()));
    assert_eq!(real(&two(7800.25), "probe", ft), Err(Code::PathBounds));
    assert_eq!(real(&two(600.001), "probe", "[\"streaming\"]"), Err(Code::PathBounds));
    assert_eq!(real(&two(600.0), "probe", "[\"streaming\"]"), Ok(()));
    // Another class with the tag keeps the 5 m/s cap (promoted manifest so the class compiles).
    assert_eq!(prom(&two(600.001), "controlled", ft), Err(Code::PathBounds));
    assert_eq!(prom(&two(600.0), "controlled", ft), Ok(()));
    // Angular rate: 20 deg/s with the tag, 3 deg/s without.
    let turn = |d: f64| keys("linear", &[(0.0, P0, 0.0), (8.0, P0, d), (125.0, P0, d)]);
    assert_eq!(real(&turn(160.0), "probe", ft), Ok(()));
    assert_eq!(real(&turn(160.01), "probe", ft), Err(Code::PathBounds));
    assert_eq!(real(&turn(24.0), "probe", "[\"streaming\"]"), Ok(()));
    assert_eq!(real(&turn(24.01), "probe", "[\"streaming\"]"), Err(Code::PathBounds));
    assert!(p::flight_caps(p::Class::Flight, &[]));
    assert!(p::flight_caps(p::Class::Probe, &["fast-traversal".to_string()]));
    assert!(!p::flight_caps(p::Class::Probe, &["streaming".to_string()]));
    assert!(!p::flight_caps(p::Class::Controlled, &["fast-traversal".to_string()]));
}
