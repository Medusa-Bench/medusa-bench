// SPDX-License-Identifier: GPL-3.0-or-later
//! MO-3 (SECMO3-1, -9, -10, -12): the world pin and population compile
//! rules, the closed `VsWorld` and `V01` probe steps and their call sets.
//! Synthetic (FAKE) coordinates only (`packs/test/world-a`).

use mbench_pack::fsio::PackFiles;
use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile, probe_step_from_cli, Compiled, ProbeMode, ProbeStep, DENSITY_ACTIONS};
use mbench_pack::plan::{self, encode, EncodeParams};
use mbench_pack::{testpacks, vocab, Code, PackErr};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn files_with(name: &str, f: impl Fn(&str) -> String) -> PackFiles {
    let owned: Vec<(String, String)> = testpacks::WORLD_A.iter().map(|(n, t)| (n.to_string(), if *n == name { f(t) } else { t.to_string() })).collect();
    let v: Vec<(&str, &[u8])> = owned.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    PackFiles::from_memory(&v).unwrap()
}

fn world() -> PackFiles {
    testpacks::files(&testpacks::WORLD_A).unwrap()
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

fn act(r: &plan::Record) -> &'static str {
    m().exec(r.index as usize).unwrap().action.as_str()
}

fn f32_of(cell: u64) -> f32 {
    f32::from_bits(cell as u32)
}

fn names(recs: &[plan::Record]) -> Vec<&'static str> {
    m().director_call_set(recs).iter().map(|&i| m().director[i as usize].action.as_str()).collect()
}

/// The `crowd-01` setup line of world-a, replaced by `to`.
fn crowd(to: &str) -> PackFiles {
    files_with("pack.toml", |t| t.replacen("setup = { time = \"14:30\", weather = \"clear\", wanted_max = 0, population = \"populated\", population_level = 3.0 }", to, 1))
}

/// The `sterile-01` setup line of world-a, replaced by `to`.
fn sterile(to: &str) -> PackFiles {
    files_with("pack.toml", |t| t.replacen("setup = { weather = \"clouds\", wanted_max = 0, clear_area_m = 120.0, population = \"sterile\" }", to, 1))
}

/// SECMO3-1 / -9: the sterile scene carries exactly the six density natives,
/// every frame, all at 0 (no cap); the populated 3.0 scene carries peds and
/// vehicles at 3.0 every frame and the cap at 3.0 once; populated 1.0 has no
/// cap. Mutation proof "density not zero in sterile": the value check fails.
#[test]
fn mo3_class_records() {
    let c = run(&world(), ProbeStep::VsWorld).unwrap();
    let scene = |s: u16| -> Vec<plan::Record> { c.records.iter().filter(|r| r.scene == s).cloned().collect() };
    let st = scene(1);
    let dens: Vec<&plan::Record> = st.iter().filter(|r| act(r).starts_with("density_")).collect();
    let mut got: Vec<&str> = dens.iter().map(|r| act(r)).collect();
    got.sort_unstable();
    let mut want = DENSITY_ACTIONS.to_vec();
    want.sort_unstable();
    assert_eq!(got, want, "sterile: the six density natives, no cap");
    for r in &dens {
        assert_eq!((r.every_frames, r.at_frame, r.at_ms, r.kind), (1, 0, 0, plan::KIND_ACTION), "{}", act(r));
        assert_eq!(f32_of(r.cells[0]).to_bits(), 0.0f32.to_bits(), "sterile {} must be +0.0", act(r));
    }
    // SECMO3-12: no setup.time -> the default clock 12:00 is a record.
    let clock = st.iter().find(|r| act(r) == "clock").expect("default clock record");
    assert_eq!((clock.cells[0], clock.cells[1], clock.cells[2]), (12, 0, 0));
    assert!(st.iter().any(|r| act(r) == "clear_area"), "sterile keeps CLEAR_AREA");
    let cr = scene(2);
    let d: Vec<(&str, f32, u16)> = cr.iter().filter(|r| act(r).starts_with("density_")).map(|r| (act(r), f32_of(r.cells[0]), r.every_frames)).collect();
    assert_eq!(d, [("density_peds", 3.0, 1), ("density_vehicles", 3.0, 1), ("density_cap", 3.0, 0)]);
    // populated 1.0: no cap.
    let one = run(&crowd("setup = { weather = \"clear\", wanted_max = 0, population = \"populated\", population_level = 1.0 }"), ProbeStep::VsWorld).unwrap();
    let d1: Vec<(&str, f32)> = one.records.iter().filter(|r| r.scene == 2 && act(r).starts_with("density_")).map(|r| (act(r), f32_of(r.cells[0]))).collect();
    assert_eq!(d1, [("density_peds", 1.0), ("density_vehicles", 1.0)]);
    // The unclassed anchor scene has no density record.
    assert!(!scene(0).iter().any(|r| act(r).starts_with("density_")));
}

/// SECMO3-9 / -10 / -12: compile refusals.
#[test]
fn mo3_compile_refusals() {
    let s = ProbeStep::VsWorld;
    assert_eq!(code(run(&crowd("setup = { weather = \"clear\", population = \"populated\", population_level = 2.0 }"), s)), Code::ArgDomain, "level outside {{1, 3}}");
    assert_eq!(code(run(&crowd("setup = { weather = \"clear\", population = \"populated\", population_level = 3.5 }"), s)), Code::ArgDomain);
    assert_eq!(code(run(&crowd("setup = { weather = \"clear\", population = \"populated\" }"), s)), Code::Schema, "populated without level");
    assert_eq!(code(run(&crowd("setup = { weather = \"clear\", population = \"crowded\" }"), s)), Code::Schema, "unknown class");
    assert_eq!(code(run(&crowd("setup = { weather = \"clear\", population_level = 3.0 }"), s)), Code::Schema, "level without class");
    assert_eq!(code(run(&crowd("setup = { population = \"populated\", population_level = 3.0 }"), s)), Code::Schema, "classed scene without weather");
    assert_eq!(code(run(&sterile("setup = { weather = \"clouds\", clear_area_m = 120.0, population = \"sterile\", population_level = 1.0 }"), s)), Code::Schema, "sterile with level");
    assert_eq!(code(run(&sterile("setup = { weather = \"clouds\", population = \"sterile\" }"), s)), Code::ClassRule, "sterile without clear_area_m");
    assert_eq!(code(run(&sterile("setup = { weather = \"clouds\", clear_area_m = 120.0, population = \"sterile\", density = { peds = 0.0, vehicles = 0.0 } }"), ProbeStep::Corpus)), Code::ClassRule, "setup.density in a classed scene");
    for ev in [
        "events = [ { at_frame = 100, action = \"time-step\", time = \"13:00\" } ]",
        "events = [ { at_frame = 100, action = \"weather-set\", weather = \"rain\" } ]",
        "events = [ { at_frame = 0, action = \"density\", value = 0.5 } ]",
    ] {
        let f = files_with("pack.toml", |t| t.replacen("id = \"sterile-01\"", &format!("id = \"sterile-01\"\n{ev}"), 1));
        assert_eq!(code(run(&f, ProbeStep::Corpus)), Code::ClassRule, "{ev}");
    }
    // SECMO3-10: a density event never carries a frame (any scene).
    let f = files_with("pack.toml", |t| t.replacen("id = \"base-01\"", "id = \"base-01\"\nevents = [ { at_frame = 1, action = \"density\", value = 0.5 } ]", 1));
    assert_eq!(code(run(&f, ProbeStep::Corpus)), Code::Timing);
    // Under VsWorld / V01 density comes only from the class.
    let f = files_with("pack.toml", |t| t.replacen("setup = { time = \"12:00\", weather = \"clear\", wanted_max = 0, clear_area_m = 150.0 }", "setup = { time = \"12:00\", weather = \"clear\", wanted_max = 0, clear_area_m = 150.0, density = { peds = 0.5, vehicles = 0.5 } }", 1));
    assert_eq!(code(run(&f, ProbeStep::VsWorld)), Code::ProbeStepSet);
    assert_eq!(code(run(&f, ProbeStep::V01)), Code::ProbeStepSet);
    assert!(run(&f, ProbeStep::Corpus).is_ok(), "a legacy density stays outside the class-only steps");
    // Probe off: the density natives are table_only -> a non-probe scene is refused.
    let f = files_with("pack.toml", |t| t.replacen("id = \"crowd-01\"\ntitle = \"Populated street, heavy traffic and crowds\"\nclass = \"probe\"", "id = \"crowd-01\"\ntitle = \"Populated street, heavy traffic and crowds\"\nclass = \"detector\"", 1));
    assert_eq!(code(run(&f, ProbeStep::VsWorld)), Code::ProofTooLow);
}

/// SECMO3-1: the closed steps. VsBase / VsMotion / LD3Smoke refuse a sterile
/// scene (PROBE_STEP_SET); VsWorld and V01 accept world-a; an explosion
/// record under VsWorld or V01 is refused at encode (PROBE_STEP_SET).
#[test]
fn mo3_probe_steps() {
    for s in [ProbeStep::VsBase, ProbeStep::VsMotion, ProbeStep::LD3Smoke] {
        assert_eq!(code(run(&world(), s)), Code::ProbeStepSet, "{s:?}");
    }
    let c = run(&world(), ProbeStep::VsWorld).unwrap();
    assert_eq!(c.probe_step, Some(ProbeStep::VsWorld));
    assert!(run(&world(), ProbeStep::V01).is_ok());
    let probe = compile(&testpacks::files(&testpacks::PROBE_A).unwrap(), m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).unwrap();
    for action in ["explosion", "fire", "spawn_ped"] {
        let rec = probe.records.iter().find(|r| act(r) == action).unwrap().clone();
        for s in [ProbeStep::VsWorld, ProbeStep::V01] {
            let mut bad = run(&world(), s).unwrap();
            bad.records.push(rec.clone());
            assert_eq!(encode(&bad, m(), &EncodeParams { nonce: [7; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true }).unwrap_err().code, Code::ProbeStepSet, "{action} {s:?}");
        }
    }
    // Exact sets.
    let set = |s: ProbeStep| -> Vec<&'static str> {
        let mut v: Vec<&str> = s.plan_set(m()).iter().map(|&i| m().exec(i as usize).unwrap().action.as_str()).collect();
        v.sort_unstable();
        v
    };
    let mut want = vec![
        "teleport", "heading", "clock", "weather", "wanted_max", "clear_area", "cam_create", "cam_active", "cam_coord", "cam_rot", "cam_fov", "render_cams", "density_peds", "density_vehicles", "density_random_vehicles", "density_parked", "density_scenario",
        "density_ambient_peds", "density_cap",
    ];
    want.sort_unstable();
    assert_eq!(set(ProbeStep::VsWorld), want);
    // R26 S8: V01 adds the never-issued crowd carrier.
    let mut want01 = want.clone();
    want01.push("crowd");
    want01.sort_unstable();
    assert_eq!(set(ProbeStep::V01), want01);
    let dn = |s: ProbeStep| -> Vec<&'static str> {
        let mut v: Vec<&str> = s.director_set(m()).iter().map(|&i| m().director[i as usize].action.as_str()).collect();
        v.sort_unstable();
        v
    };
    // R21: plus the player guard's readbacks.
    let mut want_w = vec!["player_ped_id", "game_timer", "entity_coords", "clock_hours", "cam_render_off", "cam_destroy", "freeze", "request_collision", "has_collision", "clock_minutes", "weather_next", "weather_clear_persist", "frame_count", "density_cap_restore", "player_dead", "player_health", "player_water", "weather_override_clear", "weather_unfreeze", "wind_reset", "time_scale_reset", "clock_unpause"];
    want_w.sort_unstable();
    assert_eq!(dn(ProbeStep::VsWorld), want_w);
    let mut want_v = want_w.clone();
    want_v.extend(["cam_rendering", "final_cam_coord", "focus_set", "focus_clear"]);
    // R26 S8: the crowd count.
    want_v.extend(mbench_pack::manifest::DIRECTOR_CROWD);
    want_v.sort_unstable();
    assert_eq!(dn(ProbeStep::V01), want_v);
    for s in [ProbeStep::VsWorld, ProbeStep::V01] {
        assert!(!dn(s).contains(&"fire_stop"), "{s:?}");
        assert!(ProbeStep::VsBase.plan_set(m()).iter().all(|i| s.plan_set(m()).contains(i)));
    }
    assert!(!ProbeStep::VsWorld.allows_paths() && ProbeStep::V01.allows_paths());
    assert!(ProbeStep::V01.c2lite_exempt() && !ProbeStep::VsWorld.c2lite_exempt());
    assert_eq!(probe_step_from_cli("vs-world").unwrap(), ProbeStep::VsWorld);
    assert_eq!(probe_step_from_cli("v01").unwrap(), ProbeStep::V01);
    for s in ["VsWorld", "vs-world ", " vs-world", "VS-WORLD", "vs_world", "world", "V01", "v1", "v01 ", "v01-fx", "v0.1"] {
        assert_eq!(probe_step_from_cli(s).unwrap_err().code, Code::ProbeStepUnknown, "{s:?}");
    }
}

/// SECMO3-1 / -7: the C/Rust call-set rules for MO-3 (the C side replays the
/// `# callset` lines of director/tests/fixtures.txt).
#[test]
fn mo3_call_set_rules() {
    let c = run(&world(), ProbeStep::VsWorld).unwrap();
    let scene = |s: u16| -> Vec<plan::Record> { c.records.iter().filter(|r| r.scene == s).cloned().collect() };
    let all = names(&c.records);
    for n in ["clock_hours", "clock_minutes", "weather_next", "weather_clear_persist", "frame_count", "density_cap_restore"] {
        assert!(all.contains(&n), "{n}");
    }
    assert!(m().director_call_set(&c.records).iter().all(|i| ProbeStep::VsWorld.director_set(m()).contains(i)));
    let st = names(&scene(1));
    assert!(st.contains(&"frame_count") && !st.contains(&"density_cap_restore"), "sterile: tick coverage, no cap");
    let base = names(&scene(0));
    assert!(!base.contains(&"frame_count") && !base.contains(&"density_cap_restore"), "unclassed static scene: neither");
    assert!(base.contains(&"clock_minutes") && base.contains(&"weather_next") && base.contains(&"weather_clear_persist"));
    let cr = names(&scene(2));
    assert!(cr.contains(&"density_cap_restore") && cr.contains(&"frame_count"));
}

/// SECMO3-9: the manifest domains; the canonical hash of an unclassed pack
/// does not depend on the new optional fields.
#[test]
fn mo3_domains_and_hash() {
    let shape = |a: &str| m().shape_text(m().entry(a).unwrap());
    assert_eq!(shape("density_peds"), "f32 0 3");
    assert_eq!(shape("density_vehicles"), "f32 0 3");
    for a in ["density_random_vehicles", "density_parked", "density_scenario", "density_ambient_peds"] {
        assert_eq!(shape(a), "f32 0 1", "{a}");
    }
    assert_eq!(shape("density_cap"), "f32 1 3");
    let (_, restore) = m().director_native("density_cap_restore").unwrap();
    assert_eq!(restore.native_id, m().entry("density_cap").unwrap().native_id);
    assert_eq!(m().shape_text(&manifest::Entry { args: restore.args.clone(), ..m().entry("density_cap").unwrap().clone() }), "f32 1 1");
    let a = run(&world(), ProbeStep::VsWorld).unwrap();
    let b = run(&files_with("pack.toml", |t| t.replacen("# Synthetic MO-3", "# Synthetic  MO-3", 1)), ProbeStep::VsWorld).unwrap();
    assert_eq!(a.pack_sha256, b.pack_sha256, "comments are not hashed");
    let c = run(&crowd("setup = { time = \"14:30\", weather = \"clear\", wanted_max = 0, population = \"populated\", population_level = 1.0 }"), ProbeStep::VsWorld).unwrap();
    assert_ne!(a.pack_sha256, c.pack_sha256, "the level is hashed");
}
