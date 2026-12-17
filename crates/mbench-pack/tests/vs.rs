// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-5b.VS part VS-b: the `VsBase` probe step (SECVS-6) and the split run
//! budget (SECVS-7, SECVS-8).

use mbench_pack::card;
use mbench_pack::manifest::{self, Budget, Manifest};
use mbench_pack::pack::{self as p, compile, probe_step_from_cli, Compiled, ProbeMode, ProbeStep};
use mbench_pack::plan::{self, encode, EncodeParams};
use mbench_pack::{testpacks, vocab, Code};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn compile_set(set: &[(&str, &str)], step: ProbeStep) -> Result<Compiled, mbench_pack::PackErr> {
    compile(&testpacks::files(set).unwrap(), m(), vocab::builtin(), &ProbeMode::On { step })
}

fn params() -> EncodeParams {
    EncodeParams { nonce: [7; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true }
}

/// SECVS-6: golden plan and Director sets of `VsBase`.
#[test]
fn vs_base_golden_sets() {
    let set = ProbeStep::VsBase.plan_set(m());
    let mut actions: Vec<&str> = set.iter().map(|&i| m().exec(i as usize).unwrap().action.as_str()).collect();
    actions.sort_unstable();
    let mut want = vec!["teleport", "heading", "clock", "weather", "wanted_max", "clear_area", "cam_create", "cam_active", "cam_coord", "cam_rot", "cam_fov", "render_cams"];
    want.sort_unstable();
    assert_eq!(actions, want);
    for banned in ["explosion", "fire", "spawn_ped", "spawn_vehicle", "nearby_peds", "density_peds", "density_vehicles", "hud_hide", "wanted_clear", "load_scene_stop", "ocean_scale"] {
        assert!(set.iter().all(|&i| m().exec(i as usize).unwrap().action != banned), "{banned}");
    }
    assert!(set.iter().all(|&i| m().exec(i as usize).unwrap().budget == Budget::None));
    let mut dn: Vec<&str> = ProbeStep::VsBase.director_set(m()).iter().map(|&i| m().director[i as usize].action.as_str()).collect();
    dn.sort_unstable();
    // MO-3 (SECMO3-1): clock adds clock_minutes; weather adds its readback and release.
    // R21: plus the player guard's readbacks.
    let mut want_dn = vec!["player_ped_id", "game_timer", "entity_coords", "clock_hours", "cam_render_off", "cam_destroy", "freeze", "request_collision", "has_collision", "clock_minutes", "weather_next", "weather_clear_persist", "player_dead", "player_health", "player_water", "weather_override_clear", "weather_unfreeze", "wind_reset", "time_scale_reset", "clock_unpause"];
    want_dn.sort_unstable();
    assert_eq!(dn, want_dn);
    assert!(!dn.contains(&"fire_stop"));
    // LD3Smoke stays inside VsBase.
    assert!(ProbeStep::LD3Smoke.plan_set(m()).iter().all(|i| set.contains(i)));
    assert!(ProbeStep::LD3Smoke.director_set(m()).iter().all(|i| ProbeStep::VsBase.director_set(m()).contains(i)));
}

/// SECVS-6: the CLI map is exact.
#[test]
fn vs_base_cli_is_exact() {
    assert_eq!(probe_step_from_cli("vs-base").unwrap(), ProbeStep::VsBase);
    assert_eq!(probe_step_from_cli("ld3-smoke").unwrap(), ProbeStep::LD3Smoke);
    for s in ["VsBase", "vs-base ", " vs-base", "VS-BASE", "vs_base", "vsbase", "vs-base-2", "vs-"] {
        assert_eq!(probe_step_from_cli(s).unwrap_err().code, Code::ProbeStepUnknown, "{s:?}");
    }
}

/// SECVS-6: probe-a and any explosion, fire, spawn or nearby-peds record
/// under `VsBase` are `PROBE_STEP_SET`; a camera plan's Director call set
/// (camera teardown, freeze, collision) is inside the step.
#[test]
fn vs_base_refuses_outside_the_set() {
    assert_eq!(compile_set(&testpacks::PROBE_A, ProbeStep::VsBase).unwrap_err().code, Code::ProbeStepSet);
    let c = compile_set(&testpacks::LD3_SMOKE, ProbeStep::VsBase).unwrap();
    assert_eq!(c.probe_step, Some(ProbeStep::VsBase));
    assert!(encode(&c, m(), &params()).is_ok());
    let full = compile_set(&testpacks::PROBE_A, ProbeStep::Corpus).unwrap();
    for action in ["explosion", "fire", "spawn_ped", "nearby_peds"] {
        let Some(rec) = full.records.iter().find(|r| m().exec(r.index as usize).unwrap().action == action) else { continue };
        let mut bad = c.clone();
        bad.records.push(rec.clone());
        assert_eq!(encode(&bad, m(), &params()).unwrap_err().code, Code::ProbeStepSet, "{action}");
        assert_eq!(ProbeStep::VsBase.check_records(m(), &bad.records).unwrap_err().code, Code::ProbeStepSet, "{action}");
    }
    let plan_set = ProbeStep::VsBase.plan_set(m());
    let cam: Vec<_> = full.records.iter().filter(|r| plan_set.contains(&r.index)).cloned().collect();
    assert!(cam.iter().any(|r| m().exec(r.index as usize).unwrap().action == "cam_create"));
    assert!(ProbeStep::VsBase.check_records(m(), &cam).is_ok());
    let dn = m().director_call_set(&cam);
    let names: Vec<&str> = dn.iter().map(|&i| m().director[i as usize].action.as_str()).collect();
    assert!(names.contains(&"cam_destroy") && names.contains(&"cam_render_off"), "{names:?}");
    assert!(dn.iter().all(|i| ProbeStep::VsBase.director_set(m()).contains(i)), "{names:?}");
}

/// SECVS-7: named constants and the overhead formula.
#[test]
fn vs_budget_constants() {
    assert_eq!((p::DIRECTOR_SETTLE_MS, p::DIRECTOR_WINDOW_MS, p::DIRECTOR_PRESTREAM_MS, p::DIRECTOR_ARRIVE_CAP_MS), (60_000, 60_000, 2_000, 120_000));
    assert_eq!(p::DIRECTOR_ARRIVE_RADIUS_M, 2.0);
    assert_eq!((p::POSITION_EXPECTED_OVERHEAD_S, p::POSITION_OVERHEAD_S, p::SETTLE_MAX_CAP_S), (30, 210, 60));
    // The Director's per-scene worst case for a 30 s window: 2 + 120 + 60 + 60 + 10 s.
    assert_eq!(p::director_scene_ms(60, 30), 252_000);
    // A 60 s window (last key at 60 s needs 61 s in the Director).
    assert_eq!(p::director_scene_ms(60, 60), 253_000);
    assert_eq!(p::director_scene_ms(60, 61), 254_000);
    // The vs-base timing (settle 60, window 60) fits: 330 s >= 253 s.
    assert!((60 + 60 + p::POSITION_OVERHEAD_S) * 1000 >= p::director_scene_ms(60, 60));
}

/// SECVS-8: expected length -> V1-5a caps and the card; worst case ->
/// expiry (the soak is tested in `mbench`'s director_run).
#[test]
fn vs_split_budget_consumers() {
    let c = compile_set(&testpacks::LD3_SMOKE, ProbeStep::LD3Smoke).unwrap();
    let n = c.scenes.len() as u64;
    let tl: u64 = c.scenes.iter().map(|s| u64::from(s.duration_s)).sum();
    assert_eq!(c.max_run_ms, (tl + n * p::POSITION_EXPECTED_OVERHEAD_S) * 1000);
    assert_eq!(c.worst_run_ms, (tl + n * p::POSITION_OVERHEAD_S) * 1000);
    assert_eq!(c.worst_run_ms - c.max_run_ms, n * 180_000);
    // The card shows the expected length.
    assert_eq!(card::card(&c).run_minutes_max, c.max_run_ms.div_ceil(60_000));
    // Expiry from the worst case; the expected length never moves it.
    let e = encode(&c, m(), &params()).unwrap();
    assert_eq!(e.expiry_ms, params().issued_at_ms + c.worst_run_ms + plan::EXPIRY_MARGIN_MS);
    let moved = Compiled { max_run_ms: c.max_run_ms + 3_600_000, ..c.clone() };
    assert_eq!(encode(&moved, m(), &params()).unwrap().expiry_ms, e.expiry_ms);
    // A slow world reach is not budgeted: expiry is the issue time plus the
    // worst case (a late go ends in PLAN_EXPIRED; fail closed).
    let tight = Compiled { worst_run_ms: c.worst_run_ms - 1, ..c.clone() };
    assert_eq!(encode(&tight, m(), &params()).unwrap().expiry_ms, e.expiry_ms - 1);
}
