// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-4 build step 1 (the named V1-3 edits): SECV14-2 manifest entries and
//! keys, SECV14-5 probe steps (PV14-5), SECV14-9 budgets (PV14-4),
//! SECV14-14 env cases.

use mbench_pack::corpus;
use mbench_pack::manifest::{self, Budget, Manifest, Proof};
use mbench_pack::pack::{compile, probe_step_from_cli, Compiled, ProbeMode, ProbeStep, LD3_SMOKE_ACTIONS};
use mbench_pack::plan::{self, budget_ok, check_cell, decode, encode, EncodeParams, PlanCode};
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

#[test]
fn secv14_2_director_natives_and_keys_are_in_the_hashed_table() {
    let canon = String::from_utf8(m().canon.clone()).unwrap();
    for d in &m().director {
        assert!(canon.contains(&format!("\t{:016x}\t{}\t{}\t", d.native_id, d.action, d.proof.as_str())), "{} in the canon", d.action);
    }
    for l in &m().lists {
        assert_eq!(l.keys.len(), l.values.len());
        for (v, k) in l.values.iter().zip(&l.keys) {
            assert!(canon.contains(&format!("key\t{}\t{v}\t{:016x}\t{}\n", l.name, k.key, k.proof.as_str())));
        }
    }
    // A changed key or director native changes the manifest hash.
    let t = manifest::MANIFEST_TOML.replacen("key = \"0x30FDAF5C\"", "key = \"0x30FDAF5D\"", 1);
    assert_ne!(Manifest::parse(&t).unwrap().sha256, m().sha256);
    let t = manifest::MANIFEST_TOML.replacen("id = \"0x582C0998B0981713\"", "id = \"0x582C0998B0981714\"", 1);
    assert_ne!(Manifest::parse(&t).unwrap().sha256, m().sha256);
    // A director native may not take a buffer or a list value.
    let t = manifest::MANIFEST_TOML.replacen("args = [\"handle camera\", \"bool\"]\nreturns = \"none\"", "args = [\"buffer nearby_peds\", \"bool\"]\nreturns = \"none\"", 1);
    assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
    // A zero key is only the disputed placeholder.
    let t = manifest::MANIFEST_TOML.replacen("key = \"0x30FDAF5C\"", "key = \"0x0\"", 1);
    assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
    // The Director call set rule.
    let full = decode(&corpus::base_plans(m())[0], m()).unwrap();
    let names = |v: Vec<u16>| v.into_iter().map(|i| m().director[i as usize].action.clone()).collect::<Vec<_>>();
    let set = names(m().director_call_set(&full.records));
    for a in ["player_ped_id", "game_timer", "entity_coords", "clock_hours", "cam_render_off", "cam_destroy", "fire_stop"] {
        assert!(set.contains(&a.to_string()), "{a}");
    }
    // MO-4 (SECMO4-1): table_only with a Director call site.
    assert_eq!(m().director_native("fire_stop").unwrap().1.proof, Proof::TableOnly);
}

#[test]
fn secv14_5_probe_step_sets() {
    let ld3 = ProbeStep::LD3Smoke.plan_set(m());
    let mut actions: Vec<&str> = ld3.iter().map(|&i| m().exec(i as usize).unwrap().action.as_str()).collect();
    actions.sort_unstable();
    let mut want = LD3_SMOKE_ACTIONS.to_vec();
    want.sort_unstable();
    assert_eq!(actions, want, "LD3Smoke resolves to exactly the five actions (V1-5b.1: heading added)");
    for banned in ["explosion", "fire", "spawn_ped", "spawn_vehicle", "nearby_peds", "cam_create", "cam_active", "cam_coord", "cam_rot", "cam_fov", "render_cams", "clear_area", "density_peds", "density_vehicles", "hud_hide", "wanted_clear", "load_scene_stop", "ocean_scale"] {
        assert!(ld3.iter().all(|&i| m().exec(i as usize).unwrap().action != banned), "{banned}");
    }
    assert!(ld3.iter().all(|&i| m().exec(i as usize).unwrap().budget == Budget::None));
    assert!(ld3.iter().all(|&i| m().exec(i as usize).unwrap().args.iter().all(|a| !matches!(a, manifest::ArgShape::Buffer(_)))));
    let ld3_dn: Vec<&str> = ProbeStep::LD3Smoke.director_set(m()).iter().map(|&i| m().director[i as usize].action.as_str()).collect();
    // V1-5b.VS (SECVS-6): the teleport implies freeze and the two collision natives.
    // MO-3 (SECMO3-1): clock adds clock_minutes; weather adds its readback and release.
    // R21: the player guard's readbacks (every step but the corpus).
    assert_eq!(ld3_dn, ["player_ped_id", "game_timer", "entity_coords", "clock_hours", "freeze", "request_collision", "has_collision", "clock_minutes", "weather_next", "weather_clear_persist", "player_dead", "player_health", "player_water", "weather_override_clear", "weather_unfreeze", "wind_reset", "time_scale_reset", "clock_unpause"]);
    assert_eq!(ProbeStep::Corpus.plan_set(m()), (0..m().table.len() as u16).collect::<Vec<_>>());
    assert!(ProbeStep::Corpus.director_set(m()).is_empty());
}

#[test]
fn secv14_5_compile_and_encode_refuse_outside_the_set() {
    // The L-D3 smoke pack: accepted, exactly the four actions.
    let c = compile_set(&testpacks::LD3_SMOKE, ProbeStep::LD3Smoke).unwrap();
    assert_eq!(c.probe_step, Some(ProbeStep::LD3Smoke));
    assert!(c.probe_enabled);
    let mut acts: Vec<&str> = c.records.iter().map(|r| m().exec(r.index as usize).unwrap().action.as_str()).collect();
    acts.sort_unstable();
    acts.dedup();
    let mut want = LD3_SMOKE_ACTIONS.to_vec();
    want.sort_unstable();
    assert_eq!(acts, want);
    let dn = m().director_call_set(&c.records);
    assert!(dn.iter().all(|i| ProbeStep::LD3Smoke.director_set(m()).contains(i)), "the smoke pack's Director call set is inside LD3Smoke");
    assert!(encode(&c, m(), &params()).is_ok());
    // probe-a under LD3Smoke: refused by compile.
    assert_eq!(compile_set(&testpacks::PROBE_A, ProbeStep::LD3Smoke).unwrap_err().code, Code::ProbeStepSet);
    // A hand-added explosion or GET_PED_NEARBY_PEDS record: encode refuses.
    let full = compile_set(&testpacks::PROBE_A, ProbeStep::Corpus).unwrap();
    for action in ["explosion", "nearby_peds"] {
        let rec = full.records.iter().find(|r| m().exec(r.index as usize).unwrap().action == action).unwrap().clone();
        let mut bad = c.clone();
        bad.records.push(rec);
        let e = encode(&bad, m(), &params()).unwrap_err();
        assert_eq!(e.code, Code::ProbeStepSet, "{action}");
    }
    // The same plan bytes with or without a step: the step is never encoded.
    let same = Compiled { probe_step: None, ..c.clone() };
    assert_eq!(encode(&same, m(), &params()).unwrap().bytes, encode(&c, m(), &params()).unwrap().bytes);
}

#[test]
fn secv14_5_probe_step_from_cli_is_exact() {
    assert_eq!(probe_step_from_cli("ld3-smoke").unwrap(), ProbeStep::LD3Smoke);
    for s in ["corpus", "Corpus", "test-step", "a6-step", "LD3Smoke", "ld3-smoke ", " ld3-smoke", "LD3-SMOKE", ""] {
        assert_eq!(probe_step_from_cli(s).unwrap_err().code, Code::ProbeStepUnknown, "{s:?}");
    }
}

#[test]
fn secv14_9_budget_boundaries() {
    for (name, recs) in corpus::budget_fixtures(m()) {
        assert_eq!(budget_ok(&recs), name.ends_with("-pass"), "{name}");
    }
    // max_children is ARG_DOMAIN, not a budget matter (V1-5b.1: arg 1, the f32
    // cell after the v3); MO-4 (SECMO4-5) pins it to 0.
    let fire = m().entry("fire").unwrap();
    assert_eq!(check_cell(m(), manifest::CellShape::One(fire.args[1]), u64::from(1.0f32.to_bits())), Err(PlanCode::ArgDomain));
    assert_eq!(check_cell(m(), manifest::CellShape::One(fire.args[1]), u64::from(0.0f32.to_bits())), Ok(()));
}

#[test]
fn secv14_9_header_budget_constants_equal_rust() {
    let h = include_str!("../../../director/gen/manifest_1_0_2_1.h");
    for (n, v) in [
        ("LB_BUDGET_MAX_FIRES_PER_SCENE", plan::MAX_FIRES_PER_SCENE as u64),
        ("LB_BUDGET_MAX_FIRES_PER_PLAN", plan::MAX_FIRES_PER_PLAN as u64),
        ("LB_BUDGET_MAX_LIVE_SPAWNS", plan::MAX_LIVE_SPAWNS as u64),
        ("LB_BUDGET_EXPLOSION_LIFETIME_MS", plan::EXPLOSION_LIFETIME_MS as u64),
        ("LB_BUDGET_SPAWN_GAP_MS", plan::SPAWN_GAP_MS as u64),
        ("LB_BUDGET_EXPLOSION_LIFETIME_FRAMES", plan::EXPLOSION_LIFETIME_FRAMES as u64),
        ("LB_BUDGET_MAX_LIVE_EXPLOSIONS", plan::MAX_LIVE_EXPLOSIONS as u64),
        ("LB_BUDGET_MAX_EXPLOSIONS_PER_FRAME", plan::MAX_EXPLOSIONS_PER_FRAME as u64),
        ("LB_BUDGET_SPAWN_GAP_FRAMES", plan::SPAWN_GAP_FRAMES as u64),
        ("LB_BUDGET_MAX_SPAWNS", plan::MAX_SPAWNS as u64),
    ] {
        assert!(h.contains(&format!("#define {n} {v}u\n")), "{n}");
    }
}

// ------------------------------------------------------------------ C fixtures

/// The Director mock-test plans (`director/tests/fixtures.txt`): one plan per
/// line, `name \t expected \t plan hex`, all with the corpus nonce and issue
/// time. `expected` is the Director's outcome: `ARMED` or the refusal code
/// (the host-side reference is `director_run::director_policy`, unit-tested
/// on the same record cuts in the mbench binary).
fn director_fixtures() -> String {
    use mbench_pack::plan::{encode_raw, Plan, Record};
    let m = m();
    let base = decode(&corpus::base_plans(m)[0], m).unwrap();
    let act = |r: &Record| m.exec(r.index as usize).unwrap().action.clone();
    let pick = |a: &str| base.records.iter().find(|r| act(r) == a).unwrap().clone();
    let smoke_c = compile_set(&testpacks::LD3_SMOKE, ProbeStep::LD3Smoke).unwrap();
    let smoke = Plan { records: smoke_c.records.clone(), pack_sha256: smoke_c.pack_sha256, ..base.clone() };
    let with = |recs: Vec<Record>| Plan { records: recs, ..base.clone() };
    let motion = corpus::motion_base(m);
    let world = corpus::world_base(m);
    let fx = corpus::fx_base(m);
    let sp = corpus::spawn_base(m);
    let is_spawn = |r: &Record| act(r) == "spawn_vehicle";
    let st = corpus::seat_base(m);
    let dr = corpus::drive_base(m);
    let pr = corpus::probe_base(m);
    let is_point = |r: &Record| act(r) == "drive_point";
    let is_seat = |r: &Record| act(r) == "seat_vehicle";
    let sp_scene: Vec<Record> = sp.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
    // One world-a scene alone, renumbered to scene 0.
    let world_scene = |s: u16| -> Vec<Record> { world.records.iter().filter(|r| r.scene == s).map(|r| Record { scene: 0, ..r.clone() }).collect() };
    // MO-4 (SECMO4-2): explosion and fire records are timed by at_ms (frames at
    // 240 fps rounded up, at least 1 ms), at_frame 0.
    let at = |r: &Record, scene: u16, frame: u32| {
        if plan::fx_budget(r.budget) {
            Record { scene, at_frame: 0, at_ms: ((u64::from(frame) * 1000).div_ceil(240).max(1)) as u32, ..r.clone() }
        } else {
            Record { scene, at_frame: frame, ..r.clone() }
        }
    };
    // R26 S8: a never-issued crowd carrier in `scene` (no cells).
    let crowd = |scene: u16| {
        let i = (0..m.table.len()).find(|&i| m.exec(i).is_some_and(|e| e.action == "crowd")).unwrap();
        Record { index: i as u16, budget: 0, kind: plan::KIND_ACTION, scene, every_frames: 0, native_id: m.exec(i).unwrap().native_id, at_frame: 0, at_ms: 0, cells: vec![0; m.k] }
    };
    let scene0: Vec<Record> = base.records.iter().filter(|r| r.scene == 0).cloned().collect();
    let no_spawn: Vec<Record> = base.records.iter().filter(|r| r.budget != mbench_pack::manifest::Budget::Spawn as u8).cloned().collect();
    // Explosions that pass the static 240 fps check but exceed the 10 s
    // run-time cap at 480 fps (2,400 frames = 5 s): 4 at frame 1, 4 at 2,
    // 4 at 2,401 (static: frame 1's have expired at 2,401; 8 live).
    let ex = pick("explosion");
    let mut rt: Vec<Record> = vec![Record { scene: 0, ..pick("teleport") }];
    rt.extend((0..4).map(|_| at(&ex, 0, 1)).chain((0..4).map(|_| at(&ex, 0, 2))).chain((0..4).map(|_| at(&ex, 0, 2401))));
    let cases: Vec<(&str, &str, Plan)> = vec![
        ("smoke", "ARMED", smoke.clone()),
        ("smoke-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..smoke.clone() }),
        ("camera", "ARMED", with(scene0)),
        ("nearby16", "BUFFER_DISABLED", with(no_spawn)),
        ("spawn", "SPAWN_DISABLED", with(vec![Record { scene: 0, ..pick("teleport") }, at(&pick("spawn_ped"), 0, 0)])),
        ("handle-order", "HANDLE_ORDER", with(vec![at(&pick("cam_coord"), 0, 0), at(&pick("cam_create"), 0, 0)])),
        ("cam-count", "CAM_COUNT", with(vec![at(&pick("cam_create"), 0, 0), at(&pick("cam_create"), 0, 0)])),
        // MO-4 (SECMO4-1): fire_stop is table_only with a Director call site: a fire plan arms.
        ("fire", "ARMED", with(vec![Record { scene: 0, ..pick("teleport") }, at(&pick("fire"), 0, 10)])),
        ("rt-explosions", "ARMED", with(rt)),
        // V1-5b.1 (SECV15B1-7): a smoke plan with a clear_area record (issued at STAGE),
        // and cam_active before cam_create (a camera consumer) -> HANDLE_ORDER.
        ("clear-area", "ARMED", Plan { records: [smoke.records.clone(), vec![at(&pick("clear_area"), 0, 0)]].concat(), ..smoke.clone() }),
        ("cam-active-order", "HANDLE_ORDER", with(vec![at(&pick("cam_active"), 0, 0), at(&pick("cam_create"), 0, 0)])),
        // V1-5b.VS: a smoke plan without teleport/heading (no load sequence natives in
        // its call set), and one with a second scene-0 teleport (SECVS-13, BUILD-DECISION-1).
        ("no-teleport", "ARMED", Plan { records: smoke.records.iter().filter(|r| !matches!(act(r).as_str(), "teleport" | "heading")).cloned().collect(), ..smoke.clone() }),
        ("two-teleports", "INTERNAL", {
            let mut r = smoke.records.clone();
            let t = r.iter().position(|x| act(x) == "teleport" && x.scene == 0).unwrap();
            r.insert(t + 1, r[t].clone());
            Plan { records: r, ..smoke.clone() }
        }),
        // V1-8 (MO-1a/MO-1b): the motion-a plan (a linear pan, a centripetal dolly
        // with focus) arms (the MO-1b runtime); probe 0 -> PROOF_TOO_LOW; the pan
        // alone has no focus pair in its call set.
        ("motion", "ARMED", motion.clone()),
        ("motion-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..motion.clone() }),
        ("motion-pan", "ARMED", Plan { records: motion.records.iter().filter(|r| r.scene == 1).cloned().collect(), ..motion.clone() }),
        // V1-8 MO-1b (SECMO-4): the dolly scene (focus) with the rt-explosions
        // pattern in its window (frames 1, 2 and 2,401): EFFECT_BUDGET_RT after
        // the first SET_FOCUS_POS_AND_VEL (test code only; outside VsMotion).
        ("motion-budget", "ARMED", {
            let mut r: Vec<Record> = motion.records.iter().filter(|r| r.scene == 2).cloned().collect();
            // MO-4: one explosion early, two at frame 2,401 (the 2nd is refused in that step).
            r.extend(std::iter::once(at(&ex, 2, 1)).chain((0..2).map(|_| at(&ex, 2, 2401))));
            Plan { records: r, ..motion.clone() }
        }),
        // MO-3 (SECMO3-1..-8): the world-a plan (anchor, sterile, populated 3.0) arms
        // under the probe; probe 0 -> PROOF_TOO_LOW (a sterile plan without the probe);
        // the sterile scene alone; the populated scene alone (the cap and its restore);
        // the sterile scene with one density record made one-shot (every 0, at 0/0:
        // no phase issues it, so the first window step stops the run with INTERNAL).
        // MO-4 (SECMO4-1, -4): the fx-a plan arms under the probe; probe 0 ->
        // PROOF_TOO_LOW; an explosion outside the highest scene -> FX_SCENE; the
        // fx scene alone (renumbered 0) for the run-time tests.
        ("fx", "ARMED", fx.clone()),
        ("fx-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..fx.clone() }),
        ("fx-not-last", "FX_SCENE", {
            let mut r = fx.records.clone();
            let e = r.iter().position(|x| act(x) == "explosion").unwrap();
            r[e].scene = 0;
            Plan { records: r, ..fx.clone() }
        }),
        ("fx-scene", "ARMED", Plan { records: fx.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect(), ..fx.clone() }),
        // G1/G3: the fx scene plus one ownerless bullet at 1.5 s (from 20 m east of
        // the teleport target, 1.4 m up, to 10 m east on the ground) and one walk
        // leg at 1 s (12 m north): FAKE positions relative to the fx-a carrier.
        ("combat-scene", "ARMED", {
            let mut r: Vec<Record> = fx.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
            let tp = r.iter().find(|x| act(x) == "teleport").unwrap().clone();
            let (x, y, z) = (f32::from_bits(tp.cells[2] as u32), f32::from_bits((tp.cells[2] >> 32) as u32), f32::from_bits(tp.cells[3] as u32));
            let f = |v: f32| u64::from(v.to_bits());
            let xy = |a: f32, b: f32| f(a) | (f(b) << 32);
            let idx = |a: &str| (0..m.table.len()).find(|&i| m.exec(i).is_some_and(|e| e.action == a)).unwrap() as u16;
            let mk = |a: &str, ms: u32, cells: Vec<u64>| {
                let mut c = cells;
                c.resize(m.k, 0);
                Record { index: idx(a), budget: 0, kind: plan::KIND_ACTION, scene: 0, every_frames: 0, native_id: m.exec(idx(a) as usize).unwrap().native_id, at_frame: 0, at_ms: ms, cells: c }
            };
            r.push(mk("walk", 1000, vec![0, 0, f(x), f(y + 12.0), f(z), f(1.0), 30_000, 0, 0, f(0.5), f(0.0), 0]));
            r.push(mk("gunfire", 1500, vec![xy(x + 20.0, y), f(z + 1.4), xy(x + 10.0, y), f(z), 0, 1, 0, 0, 0, 1, f(-1.0), 0]));
            Plan { records: r, ..fx.clone() }
        }),
        // N13: the combat scene plus the shoulder camera (attach at 0.8 right, 3.5
        // behind, 1.2 up, relative; look at 20 m north) at STAGE after the scene's
        // cam_create, and the pistol at 1 s; then the same with the attach before
        // cam_create (HANDLE_ORDER). (An offset outside camoff never decodes:
        // tests/plan.rs n13_camoff_cell_rules and the C decoder test.)
        ("combat-cam", "ARMED", combat_cam(m, &fx, false)),
        ("combat-cam-order", "HANDLE_ORDER", combat_cam(m, &fx, true)),
        // R20 S3a (SECST-1, -3, -10): the spawn-a plan arms under the probe; probe 0
        // -> PROOF_TOO_LOW; the spawn record outside the highest scene, or a second
        // one, -> SPAWN_SCENE; the spawn scene alone (renumbered 0) for the
        // stop-path tests; the spawn scene with the rt-explosions pattern in its
        // window (EFFECT_BUDGET_RT after the spawn; test code only, outside
        // VsSpawn); the motion pan scene with a spawn record 12 m east of its
        // teleport target (CAMERA_NOT_RENDERING after the spawn; test code only).
        ("spawn-veh", "ARMED", sp.clone()),
        ("spawn-veh-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..sp.clone() }),
        ("spawn-veh-not-last", "SPAWN_SCENE", {
            let mut r = sp.records.clone();
            let i = r.iter().position(&is_spawn).unwrap();
            r[i].scene = 0;
            Plan { records: r, ..sp.clone() }
        }),
        // G2: up to 3 spawns per plan without a seat record (3 s apart); a fourth is SPAWN_SCENE.
        ("spawn-veh-three", "ARMED", {
            let mut r = sp.records.clone();
            let i = r.iter().position(&is_spawn).unwrap();
            for k in (1..3u32).rev() {
                r.insert(i + 1, Record { at_frame: 720 * k, ..r[i].clone() });
            }
            Plan { records: r, ..sp.clone() }
        }),
        ("spawn-veh-four", "SPAWN_SCENE", {
            let mut r = sp.records.clone();
            let i = r.iter().position(&is_spawn).unwrap();
            for k in (1..4u32).rev() {
                r.insert(i + 1, Record { at_frame: 720 * k, ..r[i].clone() });
            }
            Plan { records: r, ..sp.clone() }
        }),
        ("spawn-veh-scene", "ARMED", Plan { records: sp_scene.clone(), ..sp.clone() }),
        ("spawn-veh-budget", "ARMED", {
            let mut r = sp_scene.clone();
            r.extend(std::iter::once(at(&ex, 0, 1)).chain((0..2).map(|_| at(&ex, 0, 2401))));
            Plan { records: r, ..sp.clone() }
        }),
        ("spawn-veh-path", "ARMED", {
            let mut r: Vec<Record> = motion.records.iter().filter(|r| r.scene == 1).map(|r| Record { scene: 0, ..r.clone() }).collect();
            let tp = r.iter().find(|x| act(x) == "teleport").unwrap().clone();
            let mut s = sp.records.iter().find(|x| is_spawn(x)).unwrap().clone();
            let x = f32::from_bits(tp.cells[2] as u32) + 12.0;
            s.cells[2] = u64::from(x.to_bits()) | (tp.cells[2] & 0xFFFF_FFFF_0000_0000);
            s.cells[3] = tp.cells[3];
            s.scene = 0;
            let after = r.iter().position(|x| act(x) == "heading").unwrap() + 1;
            r.insert(after, s);
            Plan { records: r, ..motion.clone() }
        }),
        // R21 S4a (SECDR-3..-6, -9, -10): the seat-a plan arms under the probe;
        // probe 0 -> PROOF_TOO_LOW; the seat record outside the spawn scene, a
        // second one, or one without the spawn -> SPAWN_SCENE; the seat scene
        // alone (renumbered 0) for the seat and stop-path tests.
        ("seat-veh", "ARMED", st.clone()),
        ("seat-veh-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..st.clone() }),
        ("seat-veh-not-spawn-scene", "SPAWN_SCENE", {
            let mut r = st.records.clone();
            let i = r.iter().position(&is_seat).unwrap();
            r[i].scene = 0;
            Plan { records: r, ..st.clone() }
        }),
        ("seat-veh-two", "SPAWN_SCENE", {
            let mut r = st.records.clone();
            let i = r.iter().position(&is_seat).unwrap();
            r.insert(i + 1, r[i].clone());
            Plan { records: r, ..st.clone() }
        }),
        ("seat-veh-no-spawn", "SPAWN_SCENE", Plan { records: st.records.iter().filter(|r| !is_spawn(r)).cloned().collect(), ..st.clone() }),
        ("seat-veh-scene", "ARMED", Plan { records: st.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect(), ..st.clone() }),
        // R21 S4b/S6: the drive-syn and probe-syn plans arm under the probe;
        // route points without the seat or outside its scene -> SPAWN_SCENE;
        // the drive scene alone (renumbered 0) for the controller tests.
        ("drive-veh", "ARMED", dr.clone()),
        ("drive-veh-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..dr.clone() }),
        ("drive-veh-no-seat", "SPAWN_SCENE", Plan { records: dr.records.iter().filter(|r| !is_seat(r)).cloned().collect(), ..dr.clone() }),
        ("drive-veh-point-scene", "SPAWN_SCENE", {
            let mut r = dr.records.clone();
            let i = r.iter().position(&is_point).unwrap();
            r[i].scene = 0;
            Plan { records: r, ..dr.clone() }
        }),
        ("drive-veh-scene", "ARMED", Plan { records: dr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect(), ..dr.clone() }),
        ("probe-veh-scene", "ARMED", Plan { records: pr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect(), ..pr.clone() }),
        // OL1 (ONE LAUNCH): the drive scene (seated, scene 0) before a combat-like
        // spawn scene (two spawns, scene 1, the highest) arms; a spawn outside the
        // seat and highest scenes, two spawns in the seat scene, or a route point
        // outside the seat scene -> SPAWN_SCENE. OL2: a second seat scene (the
        // drive, then a seat-only scene as the highest) now arms.
        ("chain-drive-combat", "ARMED", ol1_chain(&dr, &sp, |_, _| {})),
        ("chain-seat-two", "ARMED", {
            let mut r: Vec<Record> = dr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
            r.extend(st.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 1, ..r.clone() }));
            Plan { records: r, ..dr.clone() }
        }),
        ("chain-spawn-mid", "SPAWN_SCENE", {
            let mut r: Vec<Record> = sp.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
            r.extend(dr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 1, ..r.clone() }));
            r.extend(sp.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 2, ..r.clone() }));
            Plan { records: r, ..dr.clone() }
        }),
        ("chain-seat-two-spawns", "SPAWN_SCENE", ol1_chain(&dr, &sp, |r, _| {
            let i = r.iter().position(|x| x.scene == 0 && x.budget == mbench_pack::manifest::Budget::Spawn as u8).unwrap();
            let extra = Record { at_frame: 720, ..r[i].clone() };
            r.insert(i + 1, extra);
        })),
        ("chain-point-combat", "SPAWN_SCENE", ol1_chain(&dr, &sp, |r, point| {
            let i = r.iter().rposition(|x| x.index == point).unwrap();
            r[i].scene = 1;
        })),
        // OL2 (every launcher test in one launch): k drive scenes (scenes 0..k-1, each
        // seated with its one spawn and its route) before the combat-like spawn scene
        // (two spawns, scene k): 2 and 4 drives arm; 5 (over LB_PLAN_MAX_SEATS) ->
        // SPAWN_SCENE; a second spawn in the second drive scene, two seat records in one
        // drive scene, or a route point in a scene without a seat -> SPAWN_SCENE; route
        // points count per seat scene (96 in one scene and the drive's own in the next
        // arm; 97 in one scene -> SPAWN_SCENE).
        ("chain-drive-drive-combat", "ARMED", ol2_chain(&dr, &sp, 2, |_, _| {})),
        ("chain-seat-four", "ARMED", ol2_chain(&dr, &sp, 4, |_, _| {})),
        ("chain-seat-five", "SPAWN_SCENE", ol2_chain(&dr, &sp, 5, |_, _| {})),
        ("chain-drives-two-spawns", "SPAWN_SCENE", ol2_chain(&dr, &sp, 2, |r, _| {
            let i = r.iter().position(|x| x.scene == 1 && x.budget == mbench_pack::manifest::Budget::Spawn as u8).unwrap();
            let extra = Record { at_frame: r[i].at_frame + 720, ..r[i].clone() };
            r.insert(i + 1, extra);
        })),
        ("chain-drives-seat-twice", "SPAWN_SCENE", ol2_chain(&dr, &sp, 2, |r, _| {
            let i = r.iter().position(|x| x.scene == 1 && act(x) == "seat_vehicle").unwrap();
            let again = r[i].clone();
            r.insert(i + 1, again);
        })),
        ("chain-drives-point-top", "SPAWN_SCENE", ol2_chain(&dr, &sp, 2, |r, point| {
            let i = r.iter().rposition(|x| x.index == point).unwrap();
            r[i].scene = 2;
        })),
        ("chain-drives-points-per-scene", "ARMED", ol2_chain(&dr, &sp, 2, |r, point| ol2_points(r, point, 96))),
        ("chain-drives-points-over", "SPAWN_SCENE", ol2_chain(&dr, &sp, 2, |r, point| ol2_points(r, point, 97))),
        ("world", "ARMED", world.clone()),
        ("world-noprobe", "PROOF_TOO_LOW", Plan { probe_enabled: 0, ..world.clone() }),
        ("world-sterile", "ARMED", Plan { records: world_scene(1), ..world.clone() }),
        ("world-crowd", "ARMED", Plan { records: world_scene(2), ..world.clone() }),
        ("world-oneshot", "ARMED", {
            let mut r: Vec<Record> = world_scene(1);
            let d = r.iter().position(|x| act(x) == "density_parked").unwrap();
            r[d].every_frames = 0;
            Plan { records: r, ..world.clone() }
        }),
        // R26 S8: the populated world scene with the crowd carrier (counted at 1 Hz in
        // its window); two carriers in one scene, or a timed one, -> INTERNAL (pre-arm).
        ("crowd-count", "ARMED", Plan { records: [world_scene(2), vec![crowd(0)]].concat(), ..world.clone() }),
        ("crowd-two", "INTERNAL", Plan { records: [world_scene(2), vec![crowd(0), crowd(0)]].concat(), ..world.clone() }),
        ("crowd-timed", "INTERNAL", Plan { records: [world_scene(2), vec![Record { at_ms: 1000, ..crowd(0) }]].concat(), ..world.clone() }),
        // S-GENERIC v2: a version-3 plan of the `clancy` family. The mock loads only larp-image-*
        // modules, so it is IMAGE_PATH here; test_family_stem renames them and expects ARMED.
        ("family-clancy", "IMAGE_PATH", Plan { engine_stem: Some("clancy".into()), ..smoke.clone() }),
    ];
    let mut s = String::from("# lbench director-fixtures/1: name\\texpected\\tplan hex (nonce 5a*16, issued 1800000000000)\n");
    for (name, want, p) in &cases {
        let b = encode_raw(p, m);
        assert!(decode(&b, m).is_ok(), "{name} decodes");
        assert!(budget_ok(&p.records), "{name} is within the static budget");
        s.push_str(&format!("{name}\t{want}\t{}\n", manifest::hex(&b)));
    }
    // S-GENERIC v2: version-3 header refusals, the same code from the Rust decoder (asserted here)
    // and the C decoder (the fixture's expected DORMANT code).
    let fam = encode_raw(&Plan { engine_stem: Some("clancy".into()), ..smoke.clone() }, m);
    let edit = |f: &dyn Fn(&mut Vec<u8>)| -> Vec<u8> {
        let mut b = fam.clone();
        f(&mut b);
        plan::fix_crc(&mut b);
        b
    };
    let stem = |st: &[u8]| edit(&|b: &mut Vec<u8>| {
        b[128..144].fill(0);
        b[128..128 + st.len()].copy_from_slice(st);
    });
    let raw: Vec<(&str, PlanCode, Vec<u8>)> = vec![
        ("family-stem-larp", PlanCode::PlanHeader, stem(b"larp")),
        ("family-stem-upper", PlanCode::PlanHeader, stem(b"Clancy")),
        ("family-stem-short", PlanCode::PlanHeader, stem(b"abc")),
        ("family-stem-digit-first", PlanCode::PlanHeader, stem(b"1abc")),
        ("family-stem-empty", PlanCode::PlanHeader, stem(b"")),
        ("family-stem-separator", PlanCode::PlanHeader, stem(b"clan-cy")),
        ("family-stem-junk-after-nul", PlanCode::PlanHeader, stem(b"clancy\0x")),
        ("family-version-2-header-144", PlanCode::PlanHeader, edit(&|b: &mut Vec<u8>| b[8] = 2)),
        ("family-version-3-header-128", PlanCode::PlanHeader, edit(&|b: &mut Vec<u8>| b[10] = 128)),
        ("family-version-4", PlanCode::PlanVersion, edit(&|b: &mut Vec<u8>| b[8] = 4)),
    ];
    for (name, code, b) in &raw {
        assert_eq!(decode(b, m).unwrap_err(), *code, "{name}");
        s.push_str(&format!("{name}\t{}\t{}\n", code.as_str(), manifest::hex(b)));
    }
    assert_eq!(decode(&stem(b"abcdefghijklmnop"), m).unwrap().engine_stem.as_deref(), Some("abcdefghijklmnop"), "16 characters fill the field");
    assert_eq!(decode(&fam, m).unwrap().engine_stem.as_deref(), Some("clancy"));
    // V1-5b.VS (SECVS-1): the Rust call set of every fixture, for the C parity check.
    for (name, _, p) in &cases {
        let mask = m.director_call_set(&p.records).iter().fold(0u64, |a, &i| a | (1u64 << i));
        s.push_str(&format!("# callset\t{name}\t{mask:016x}\n"));
    }
    s
}

#[test]
fn director_fixtures_are_committed() {
    let committed = include_str!("../../../director/tests/fixtures.txt");
    assert_eq!(director_fixtures(), committed.replace("\r\n", "\n"), "regenerate director/tests/fixtures.txt (cargo test -p mbench-pack --test v1_4 -- --ignored print_director_fixtures --nocapture)");
}

#[test]
#[ignore]
fn print_director_fixtures() {
    print!("{}", director_fixtures());
}

/// N13: the `combat-scene` fixture (the fx scene alone plus a walk leg and a
/// bullet) with the shoulder camera's attach and look-at and the weapon equip;
/// `attach_first` moves the attach before every record (before cam_create).
fn combat_cam(m: &Manifest, fx: &mbench_pack::plan::Plan, attach_first: bool) -> mbench_pack::plan::Plan {
    use mbench_pack::plan::{Plan, Record};
    let act = |r: &Record| m.exec(r.index as usize).unwrap().action.clone();
    let mut r: Vec<Record> = fx.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
    let tp = r.iter().find(|x| act(x) == "teleport").unwrap().clone();
    let (x, y, z) = (f32::from_bits(tp.cells[2] as u32), f32::from_bits((tp.cells[2] >> 32) as u32), f32::from_bits(tp.cells[3] as u32));
    let f = |v: f32| u64::from(v.to_bits());
    let xy = |a: f32, b: f32| f(a) | (f(b) << 32);
    let idx = |a: &str| (0..m.table.len()).find(|&i| m.exec(i).is_some_and(|e| e.action == a)).unwrap() as u16;
    let mk = |a: &str, ms: u32, cells: Vec<u64>| {
        let mut c = cells;
        c.resize(m.k, 0);
        Record { index: idx(a), budget: 0, kind: plan::KIND_ACTION, scene: 0, every_frames: 0, native_id: m.exec(idx(a) as usize).unwrap().native_id, at_frame: 0, at_ms: ms, cells: c }
    };
    r.push(mk("walk", 1000, vec![0, 0, f(x), f(y + 12.0), f(z), f(1.0), 30_000, 0, 0, f(0.5), f(0.0), 0]));
    r.push(mk("gunfire", 1500, vec![xy(x + 20.0, y), f(z + 1.4), xy(x + 10.0, y), f(z), 0, 1, 0, 0, 0, 1, f(-1.0), 0]));
    let attach = mk("cam_attach", 0, vec![0, 0, 0, xy(0.8, -3.5), f(1.2), 1]);
    if attach_first {
        r.insert(0, attach);
    } else {
        r.push(attach);
    }
    r.push(mk("cam_point", 0, vec![0, xy(x, y + 20.0), f(z + 1.0)]));
    r.push(mk("weapon", 1000, vec![0, 0, 0, 1, 0, 0, 0, 0]));
    Plan { records: r, ..fx.clone() }
}

/// OL2: `k` copies of the drive-syn drive scene as scenes 0..k-1 (each seated, with
/// its one spawn and its route), then the spawn-a spawn scene as scene k with a
/// second spawn 3 s after the first (a combat-like scene); `edit` changes the
/// records (it gets the `drive_point` index).
fn ol2_chain(dr: &mbench_pack::plan::Plan, sp: &mbench_pack::plan::Plan, k: u16, edit: impl Fn(&mut Vec<mbench_pack::plan::Record>, u16)) -> mbench_pack::plan::Plan {
    use mbench_pack::plan::{Plan, Record};
    let m = m();
    let idx = |a: &str| (0..m.table.len()).find(|&i| m.exec(i).is_some_and(|e| e.action == a)).unwrap() as u16;
    let mut r: Vec<Record> = Vec::new();
    for s in 0..k {
        r.extend(dr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: s, ..r.clone() }));
    }
    let mut c: Vec<Record> = sp.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: k, ..r.clone() }).collect();
    let i = c.iter().position(|x| x.index == idx("spawn_vehicle")).unwrap();
    let second = Record { at_frame: 720, ..c[i].clone() };
    c.insert(i + 1, second);
    r.extend(c);
    edit(&mut r, idx("drive_point"));
    Plan { records: r, ..dr.clone() }
}

/// OL2: scene 0's route grown to `n` points (copies of its last point, so the candidate
/// stays contiguous); scene 1 keeps its own route (the plan holds more than 96 in all).
fn ol2_points(r: &mut Vec<mbench_pack::plan::Record>, point: u16, n: usize) {
    let last = r.iter().rposition(|x| x.scene == 0 && x.index == point).unwrap();
    let have = r.iter().filter(|x| x.scene == 0 && x.index == point).count();
    let copy = r[last].clone();
    for _ in have..n {
        r.insert(last + 1, copy.clone());
    }
    assert_eq!(r.iter().filter(|x| x.scene == 0 && x.index == point).count(), n);
    assert!(r.iter().filter(|x| x.index == point).count() > 96, "more than 96 route points in the plan");
}

/// OL1: the drive-syn drive scene as scene 0, then the spawn-a spawn scene as
/// scene 1 with a second spawn 3 s after the first (a combat-like scene);
/// `edit` changes the records (it gets the `drive_point` index).
fn ol1_chain(dr: &mbench_pack::plan::Plan, sp: &mbench_pack::plan::Plan, edit: impl Fn(&mut Vec<mbench_pack::plan::Record>, u16)) -> mbench_pack::plan::Plan {
    use mbench_pack::plan::{Plan, Record};
    let m = m();
    let idx = |a: &str| (0..m.table.len()).find(|&i| m.exec(i).is_some_and(|e| e.action == a)).unwrap() as u16;
    let mut r: Vec<Record> = dr.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 0, ..r.clone() }).collect();
    let mut c: Vec<Record> = sp.records.iter().filter(|r| r.scene == 2).map(|r| Record { scene: 1, ..r.clone() }).collect();
    let i = c.iter().position(|x| x.index == idx("spawn_vehicle")).unwrap();
    let second = Record { at_frame: 720, ..c[i].clone() };
    c.insert(i + 1, second);
    r.extend(c);
    edit(&mut r, idx("drive_point"));
    Plan { records: r, ..dr.clone() }
}
