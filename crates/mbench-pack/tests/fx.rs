// SPDX-License-Identifier: GPL-3.0-or-later
//! MO-4 (SECMO4-2, -4, -5, -6, -7): the fx block compiler rules on the
//! synthetic `fx-a` pack (FAKE anchors): the host fx mode, the opt-in, the
//! closed `VsFx` step, the order [anchor, ..., anchor, fx], sterile and
//! wanted 0, R15 4.2 limits, distances and the pinned cells. Refusals never
//! carry a number.

use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile, compile_fx, probe_step_from_cli, FxMode, ProbeMode, ProbeStep};
use mbench_pack::manifest::Budget;
use mbench_pack::plan;
use mbench_pack::{testpacks, vocab, Code};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn fx_files(pack: &str, anchors: &str) -> mbench_pack::fsio::PackFiles {
    let set = [("pack.toml", pack), ("anchors.toml", anchors), testpacks::FX_A[2], testpacks::FX_A[3]];
    testpacks::files(&set).unwrap()
}

fn run(pack: &str, anchors: &str, step: ProbeStep, fx: FxMode) -> Result<mbench_pack::pack::Compiled, mbench_pack::PackErr> {
    compile_fx(&fx_files(pack, anchors), m(), vocab::builtin(), &ProbeMode::On { step }, fx)
}

fn ok(pack: &str) -> mbench_pack::pack::Compiled {
    run(pack, testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).unwrap()
}

fn code_of(pack: &str) -> Code {
    run(pack, testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).unwrap_err().code
}

fn pack() -> &'static str {
    testpacks::FX_A[0].1
}

fn with(from: &str, to: &str) -> String {
    assert!(pack().contains(from), "fixture text not found: {from}");
    pack().replacen(from, to, 1)
}

fn act(r: &plan::Record) -> &'static str {
    m().exec(r.index as usize).unwrap().action.as_str()
}

#[test]
fn mo4_fx_a_compiles_to_pinned_records() {
    let c = ok(pack());
    assert_eq!(c.fx_scene, Some(2));
    let ex: Vec<&plan::Record> = c.records.iter().filter(|r| act(r) == "explosion").collect();
    let fi: Vec<&plan::Record> = c.records.iter().filter(|r| act(r) == "fire").collect();
    assert_eq!((ex.len(), fi.len()), (8, 1));
    for (i, r) in ex.iter().enumerate() {
        assert_eq!((r.scene, r.at_frame, r.at_ms, r.every_frames, r.budget), (2, 0, 3000 + 5000 * i as u32, 0, Budget::Explosion as u8));
        // tag index cycles grenade, car, bullet; damage 1.0; audible/invisible false; shake 0.
        assert_eq!(r.cells[2..7], [(i % 3) as u64, u64::from(1.0f32.to_bits()), 0, 0, 0]);
    }
    assert_eq!((fi[0].at_ms, fi[0].cells[2..6].to_vec()), (3000, vec![0, 0, u64::from(1.0f32.to_bits()), 0]));
    assert!(plan::budget_ok(&c.records));
    // VsFx set, Director natives: fire stop and count.
    let names: Vec<&str> = m().director_call_set(&c.records).iter().map(|&i| m().director[i as usize].action.as_str()).collect();
    assert!(names.contains(&"fire_stop") && names.contains(&"fire_count"), "{names:?}");
    assert_eq!(probe_step_from_cli("vs-fx").unwrap(), ProbeStep::VsFx);
}

#[test]
fn mo4_host_mode_opt_in_and_step() {
    // SECMO4-4: no --fx -> FX_NOT_ENABLED; no opt-in; opt-in without an fx scene.
    assert_eq!(run(pack(), testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::Off).unwrap_err().code, Code::FxNotEnabled);
    assert_eq!(code_of(&with("fx_opt_in = true\n", "")), Code::FxRule);
    assert_eq!(code_of(&with("fx_opt_in = true\n", "fx_opt_in = false\n")), Code::FxRule);
    let no_fx: String = pack().lines().filter(|l| !l.starts_with("fx = ")).map(|l| format!("{l}\n")).collect::<String>().replacen("order = [\"base-01\", \"base-01\", \"fx-01\"]", "order = [\"base-01\", \"fx-01\", \"base-01\"]", 1);
    assert_eq!(code_of(&no_fx), Code::FxRule);
    // --fx without an fx scene.
    let plain = no_fx.replacen("fx_opt_in = true\n", "", 1);
    assert_eq!(code_of(&plain), Code::FxRule);
    // Every other step: PROBE_STEP_SET (SECMO4-4, SECMO3-1 stays fx-free).
    for s in [ProbeStep::VsBase, ProbeStep::VsMotion, ProbeStep::VsWorld, ProbeStep::V01, ProbeStep::LD3Smoke] {
        assert_eq!(run(pack(), testpacks::FX_A[1].1, s, FxMode::On).unwrap_err().code, Code::ProbeStepSet, "{s:?}");
    }
    // Probe off with --fx: still compiles only as the fx step demands (plain compile = fx off).
    assert_eq!(compile(&fx_files(pack(), testpacks::FX_A[1].1), m(), vocab::builtin(), &ProbeMode::Off).unwrap_err().code, Code::FxNotEnabled);
}

#[test]
fn mo4_order_and_scene_class() {
    // fx scene not last (mutation proof: fx in a non-last scene accepted).
    assert_eq!(code_of(&with("order = [\"base-01\", \"base-01\", \"fx-01\"]", "order = [\"base-01\", \"fx-01\", \"base-01\"]")), Code::AnchorOrder);
    assert_eq!(code_of(&with("order = [\"base-01\", \"base-01\", \"fx-01\"]", "order = [\"base-01\", \"fx-01\", \"base-01\", \"fx-01\"]")), Code::FxRule);
    // populated or wanted level > 0 or a moving camera.
    assert_eq!(code_of(&with("population = \"sterile\" }\ncamera = { type = \"static\", path = \"paths/cam-fx.toml\" }", "population = \"populated\", population_level = 1.0 }\ncamera = { type = \"static\", path = \"paths/cam-fx.toml\" }")), Code::FxRule);
    assert_eq!(code_of(&with("time = \"14:00\", weather = \"clear\", wanted_max = 0", "time = \"14:00\", weather = \"clear\", wanted_max = 1")), Code::FxRule);
    // legacy fx events in the fx pack: outside the step.
    let ev = with("measure = { primary = \"rendered_fps\" }\nfx = ", "measure = { primary = \"rendered_fps\" }\nevents = [{ at_frame = 10, action = \"explosion\", at = \"fx-p1\", tag = 0, size = 1.0 }]\nfx = ");
    assert!(matches!(code_of(&ev), Code::FxRule | Code::ProbeStepSet));
}

#[test]
fn mo4_limits() {
    let fxl = |s: &str| with("fx = { kind = \"both\", start_s = 3, rate_s = 5, max_events = 8,", s);
    // spacing < 5 s (mutation proof), > 24 (mutation proof), tail, start 0.
    assert_eq!(code_of(&fxl("fx = { kind = \"both\", start_s = 3, rate_s = 4, max_events = 8,")), Code::FxRule);
    // spacing alone (two explosions 4 s apart pass every other rule).
    assert_eq!(code_of(&fxl("fx = { kind = \"both\", start_s = 3, rate_s = 4, max_events = 2,")), Code::FxRule);
    assert_eq!(code_of(&fxl("fx = { kind = \"both\", start_s = 3, rate_s = 5, max_events = 25,")), Code::FxRule);
    assert_eq!(code_of(&fxl("fx = { kind = \"both\", start_s = 3, rate_s = 5, max_events = 11,")), Code::FxRule);
    assert!(run(&fxl("fx = { kind = \"both\", start_s = 3, rate_s = 5, max_events = 10,"), testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).is_ok());
    assert_eq!(code_of(&fxl("fx = { kind = \"both\", start_s = 0, rate_s = 5, max_events = 8,")), Code::FxRule);
    assert!(run(&fxl("fx = { kind = \"both\", start_s = 5, rate_s = 5, max_events = 8,"), testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).is_ok());
    // tags: names only, closed set.
    assert_eq!(code_of(&with("tags = [\"grenade\", \"car\", \"bullet\"]", "tags = [\"gas\"]")), Code::FxRule);
    // fires <= 2.
    assert_eq!(code_of(&with("fire_points = [\"fx-f1\"]", "fire_points = [\"fx-f1\", \"fx-p1\", \"fx-p2\"]")), Code::FxRule);
    // explosions-only must not name fire points.
    assert_eq!(code_of(&with("kind = \"both\"", "kind = \"explosions\"")), Code::FxRule);
    let e = with("kind = \"both\"", "kind = \"explosions\"").replacen(", fire_points = [\"fx-f1\"]", "", 1);
    let c = ok(&e);
    assert!(c.records.iter().all(|r| act(r) != "fire"));
}

#[test]
fn mo4_points_are_named_and_far() {
    // SECMO4-6: a planted triple in pack.toml is PACK_COORDS.
    assert_eq!(code_of(&with("points = [\"fx-p1\", \"fx-p2\", \"fx-p3\"]", "points = [\"fx-p1\"], pos = [1.0, 2.0, 3.0]")), Code::PackCoords);
    assert_eq!(code_of(&with("points = [\"fx-p1\", \"fx-p2\", \"fx-p3\"]", "points = [1.5, 2.5, 3.5]")), Code::PackCoords);
    assert_eq!(code_of(&with("points = [\"fx-p1\", \"fx-p2\", \"fx-p3\"]", "points = [\"nowhere\"]")), Code::AnchorUnknown);
    // Too close to the carrier (a02) and to the camera: refusals carry no number.
    let e = run(&with("points = [\"fx-p1\", \"fx-p2\", \"fx-p3\"]", "points = [\"fx-p1\", \"a02\"]"), testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).unwrap_err();
    assert_eq!(e.code, Code::FxRule);
    assert!(e.detail.contains("point 1") && e.detail.contains("carrier"), "{}", e.detail);
    assert!(!e.detail.contains("1010") && !e.detail.contains("2020") && !e.detail.contains(".5"), "{}", e.detail);
    let near_cam = testpacks::FX_A[1].1.replacen("pos = [1070.5, -2020.75, 47.25]", "pos = [1040.5, -2020.75, 47.25]", 1);
    let e = run(pack(), &near_cam, ProbeStep::VsFx, FxMode::On).unwrap_err();
    assert_eq!(e.code, Code::FxRule);
    assert!(e.detail.contains("point 0") && e.detail.contains("camera"), "{}", e.detail);
}

// ---- R21 S7: the close variant (`close = true`): points 25..=60 m from every
// camera key and 30..=60 m from the carrier; the other limits unchanged.

const CLOSE_FX: &str = "fx = { kind = \"explosions\", start_s = 3, rate_s = 5, max_events = 8, points = [\"fx-p1\", \"fx-p2\", \"fx-p3\"], tags = [\"grenade\", \"car\", \"bullet\"], close = true }";

fn close_case(cam_x: &str, close: bool) -> Result<mbench_pack::pack::Compiled, mbench_pack::PackErr> {
    let fx_line = testpacks::FX_A[0].1.lines().find(|l| l.starts_with("fx = ")).unwrap();
    let block = if close { CLOSE_FX.to_string() } else { CLOSE_FX.replace(", close = true", "") };
    let pack = testpacks::FX_A[0].1.replacen(fx_line, &block, 1);
    // The three points 40 m east of the carrier a02 (x 1050.5).
    let anchors = testpacks::FX_A[1].1.replace("pos = [1070.5, -2020.75, 47.25]", "pos = [1050.5, -2020.75, 47.25]").replace("pos = [1070.5, -2030.75, 47.25]", "pos = [1050.5, -2030.75, 47.25]").replace("pos = [1070.5, -2010.75, 47.25]", "pos = [1050.5, -2010.75, 47.25]");
    let cam = testpacks::FX_A[3].1.replacen("pos = [1012.5, -2020.75, 60.25]", &format!("pos = [{cam_x}, -2020.75, 50.25]"), 1);
    let set = [("pack.toml", pack.as_str()), ("anchors.toml", anchors.as_str()), testpacks::FX_A[2], ("paths/cam-fx.toml", cam.as_str())];
    compile_fx(&testpacks::files(&set).unwrap(), m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsFx }, FxMode::On)
}

#[test]
fn r21_s7_close_variant_distances() {
    // Camera 24.2 m ahead of the carrier: 26.3 m from the nearest point.
    assert!(close_case("1024.5", true).is_ok(), "close: 26 m from the camera is allowed");
    let e = close_case("1024.5", false).unwrap_err();
    assert_eq!(e.code, Code::FxRule, "default: under 40 m from the camera is refused");
    assert!(!e.detail.contains("1024"));
    // 23.2 m: under the close minimum.
    assert_eq!(close_case("1027.5", true).unwrap_err().code, Code::FxRule, "close: under 25 m refused");
    // Camera 38 m behind the carrier: 78 m from the points, over the close maximum (default allows it).
    assert_eq!(close_case("972.5", true).unwrap_err().code, Code::FxRule, "close: over 60 m refused");
    assert!(close_case("972.5", false).is_ok());
    // The unchanged limits: fx-a with close = true has points over 60 m away.
    let fx_line = testpacks::FX_A[0].1.lines().find(|l| l.starts_with("fx = ")).unwrap();
    let far = testpacks::FX_A[0].1.replacen(fx_line, CLOSE_FX, 1);
    assert_eq!(run(&far, testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On).unwrap_err().code, Code::FxRule);
}

#[test]
fn r21_s7_v02_fx_close_compiles() {
    let dir: std::path::PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs", "v02-fx-close"].iter().collect();
    let files = mbench_pack::fsio::load_dir(&dir).unwrap();
    let c = compile_fx(&files, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsFx }, FxMode::On).unwrap_or_else(|e| panic!("{:?} {}", e.code, e.detail));
    // v0.3: the fx scene alone (no static vista).
    assert_eq!(c.fx_scene, Some(0));
    assert_eq!(c.scenes.len(), 1);
    assert_eq!(c.records.iter().filter(|r| r.budget == Budget::Explosion as u8).count(), 8);
    assert!(compile_fx(&files, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsFx }, FxMode::Off).is_err(), "--fx stays required");
}

/// G1-G3 (BUILD-LOOP-2): packs/v02-combat compiles only under vs-combat with
/// --fx and --spawn: three spawned sedans (frames 0, 720, 1440), 12 explosions
/// (2..35 s), 2 fires, 30 ownerless shots (damage 0, owner cells zero), four
/// walk legs, a sterile class (clear_area_m) and (N13) the shoulder camera (attach at the
/// offset, look-at, the pistol at 1 s); the combat rules refuse a shot at the
/// walk, a walk into a blast, a fourth car and gunfire outside vs-combat; the
/// shoulder rules refuse an unknown rig, numbers in pack.toml, a near look-at and the
/// camera outside vs-combat.
#[test]
fn g_v02_combat_compiles_and_rules() {
    use mbench_pack::pack::{compile_modes, SpawnMode};
    let dir: std::path::PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs", "v02-combat"].iter().collect();
    let files = mbench_pack::fsio::load_dir(&dir).unwrap();
    let probe = ProbeMode::On { step: ProbeStep::VsCombat };
    let run = |f: &mbench_pack::fsio::PackFiles, step: ProbeStep, fx: FxMode, sp: SpawnMode| compile_modes(f, m(), vocab::builtin(), &ProbeMode::On { step }, fx, sp);
    let c = run(&files, ProbeStep::VsCombat, FxMode::On, SpawnMode::On).unwrap_or_else(|e| panic!("{:?} {}", e.code, e.detail));
    assert_eq!((c.fx_scene, c.spawn_scene), (Some(0), Some(0)));
    let count = |a: &str| c.records.iter().filter(|r| r.kind == plan::KIND_ACTION && act(r) == a).count();
    assert_eq!(c.records.iter().filter(|r| r.budget == Budget::Explosion as u8).count(), 12);
    assert_eq!(c.records.iter().filter(|r| r.budget == Budget::Explosion as u8).map(|r| r.at_ms).max(), Some(35_000));
    assert_eq!(c.records.iter().filter(|r| r.budget == Budget::Fire as u8).count(), 2);
    assert_eq!((count("spawn_vehicle"), count("gunfire"), count("walk")), (3, 30, 4));
    assert_eq!(c.scenes[0].window_s, 45);
    // N13: the shoulder camera: one attach (camera, player cells zero, the offset in
    // camoff, relative), one look-at, the FOV, then the pistol 1 s into the window;
    // no camera path.
    assert_eq!((count("cam_create"), count("cam_attach"), count("cam_point"), count("weapon"), count("cam_fov")), (1, 1, 1, 1, 1));
    assert!(c.records.iter().all(|r| r.kind == plan::KIND_ACTION || r.kind == plan::KIND_SETTLE));
    let fb = |v: f32| u64::from(v.to_bits());
    let att = c.records.iter().find(|r| act(r) == "cam_attach").unwrap();
    assert_eq!((att.cells[0], att.cells[1], att.cells[2], att.cells[3], att.cells[4], att.at_ms), (0, 0, 0, fb(-0.8) | (fb(-3.5) << 32), fb(1.2), 0));
    assert_eq!(att.cells[5], 1);
    let wp = c.records.iter().find(|r| act(r) == "weapon").unwrap();
    assert_eq!((wp.cells[0], wp.cells[1], wp.cells[3], wp.at_ms), (0, 0, 1, 1000));
    let pos_of = |a: &str| c.records.iter().position(|r| act(r) == a).unwrap();
    assert!(pos_of("cam_create") < pos_of("cam_attach") && pos_of("cam_create") < pos_of("cam_point"));
    let frames: Vec<u32> = c.records.iter().filter(|r| act(r) == "spawn_vehicle").map(|r| r.at_frame).collect();
    assert_eq!(frames, [0, 720, 1440]);
    for r in c.records.iter().filter(|r| act(r) == "gunfire") {
        // damage 0 (cell 4), owner none (cells 7-8 zero), speed -1.0 (cell 10).
        assert_eq!((r.cells[4], r.cells[7], r.cells[8], r.cells[10]), (0, 0, 0, u64::from((-1.0f32).to_bits())));
        assert!(r.at_ms >= 2000 && r.every_frames == 0);
    }
    mbench_pack::pack::ProbeStep::VsCombat.check_records(m(), &c.records).unwrap();
    assert_eq!(probe_step_from_cli("vs-combat").unwrap(), ProbeStep::VsCombat);
    assert!(run(&files, ProbeStep::VsCombat, FxMode::Off, SpawnMode::On).is_err(), "--fx stays required");
    assert!(run(&files, ProbeStep::VsCombat, FxMode::On, SpawnMode::Off).is_err(), "--spawn stays required");
    assert!(run(&files, ProbeStep::VsFx, FxMode::On, SpawnMode::On).is_err(), "vs-combat only");
    let edit = |file: &str, from: &str, to: &str| {
        let mut f = mbench_pack::fsio::PackFiles { files: files.files.clone() };
        let t = String::from_utf8(f.files[file].clone()).unwrap();
        assert!(t.contains(from), "{from}");
        f.files.insert(file.into(), t.replacen(from, to, 1).into_bytes());
        run(&f, ProbeStep::VsCombat, FxMode::On, SpawnMode::On).map(|_| ()).map_err(|e| e.code)
    };
    let with = |from: &str, to: &str| edit("pack.toml", from, to);
    assert_eq!(with(", combat = true,", ",").unwrap_err(), Code::FxRule, "vs-combat needs combat");
    assert_eq!(with("rate_s = 3", "rate_s = 1").unwrap_err(), Code::FxRule);
    assert_eq!(with("max_events = 12", "max_events = 13").unwrap_err(), Code::FxRule, "an explosion past 35 s");
    assert_eq!(with("\"c-p1\", \"c-p2\"", "\"fx-near-c\", \"c-p2\"").unwrap_err(), Code::FxRule, "a point at the carrier (0 m)");
    assert_eq!(with("shot_to = [\"s-t1\"", "shot_to = [\"w-1\"").unwrap_err(), Code::FxRule, "a shot at the walk");
    assert_eq!(with("shot_to = [\"s-t1\"", "shot_to = [\"fx-near-c\"").unwrap_err(), Code::FxRule, "a shot at the carrier");
    assert_eq!(with("walk_to = [\"w-1\"", "walk_to = [\"c-p5\"").unwrap_err(), Code::FxRule, "a walk into a blast point");
    assert_eq!(with("shots = 30", "shots = 31").unwrap_err(), Code::FxRule);
    assert_eq!(with("shot_every_ms = 1130", "shot_every_ms = 200").unwrap_err(), Code::FxRule);
    assert_eq!(with("shot_every_ms = 1130", "shot_every_ms = 1160").unwrap_err(), Code::FxRule, "the last shot past 35 s");
    assert_eq!(with("walk_every_s = 10", "walk_every_s = 4").unwrap_err(), Code::FxRule);
    assert_eq!(with("walk_every_s = 10", "walk_every_s = 13").unwrap_err(), Code::FxRule, "the last leg past 35 s");
    assert_eq!(with("at_frame = 720", "at_frame = 0").unwrap_err(), Code::SpawnRule, "spawns 3 s apart");
    assert_eq!(with("  { at_frame = 1440, action = \"spawn-vehicle\", at = \"car-3\", model = \"sedan-a\" },\n", "  { at_frame = 1440, action = \"spawn-vehicle\", at = \"car-3\", model = \"sedan-a\" },\n  { at_frame = 2160, action = \"spawn-vehicle\", at = \"c-p3\", model = \"sedan-a\" },\n").unwrap_err(), Code::SpawnRule, "a fourth car");
    assert_eq!(with("wanted_max = 0", "wanted_max = 1").unwrap_err(), Code::FxRule);
    // N13: the shoulder camera's rules (closed rigs inside the bounds, look-at distance, no path, vs-combat only).
    // F7: the real pack rides the close-left rig.
    let cam = "rig = \"close-left\"";
    assert_eq!(with(cam, "rig = \"far\"").unwrap_err(), Code::UnknownName, "an unknown rig");
    assert_eq!(with(cam, "offset = [0.8, -3.5, 1.2]").unwrap_err(), Code::PackCoords, "no numbers in pack.toml");
    for (name, _) in mbench_pack::pack::SHOULDER_RIGS {
        assert!(with(cam, &format!("rig = \"{name}\"")).is_ok(), "{name}");
        assert!(mbench_pack::pack::shoulder_offset(name).is_some());
    }
    assert_eq!(with("look_at = \"look\"", "look_at = \"w-1\"").unwrap_err(), Code::FxRule, "a look-at at the walk (3 m)");
    assert_eq!(with("look_at = \"look\"", "look_at = \"nowhere\"").unwrap_err(), Code::AnchorUnknown);
    assert_eq!(with(", look_at = \"look\"", "").unwrap_err(), Code::Schema, "look_at is required");
    assert_eq!(with(&format!(", {cam}"), "").unwrap_err(), Code::Schema, "rig is required");
    assert_eq!(with("type = \"shoulder\"", "type = \"gameplay\"").unwrap_err(), Code::Schema, "look_at/rig need the shoulder camera");
    assert_eq!(with("type = \"shoulder\",", "type = \"shoulder\", path = \"paths/x.toml\",").unwrap_err(), Code::Schema, "no path");
    assert!(with("camera = { type = \"shoulder\", look_at = \"look\", rig = \"close-left\" }", "camera = { type = \"gameplay\" }").is_ok(), "the gameplay camera still compiles");
    // Gunfire and the walk are vs-combat only (the vs-fx step refuses them first by step).
    let _ = probe;
}

/// v0.3: an fx pack is the fx scene alone, one unscored staging anchor scene
/// (gameplay camera, no motion, window 1 s, settle <= 5 s) then the fx
/// scene, or the scored anchor first and just before the fx scene.
#[test]
fn v03_fx_pack_shapes() {
    let fx = |p: &str| run(p, testpacks::FX_A[1].1, ProbeStep::VsFx, FxMode::On);
    let base = "camera = { type = \"static\", path = \"paths/cam-a.toml\" }\ntimeline = { settle_min_s = 60, settle_max_s = 60, window_s = 60, warm = true }";
    let staging = "camera = { type = \"gameplay\" }\ntimeline = { settle_min_s = 5, settle_max_s = 5, window_s = 1, warm = true }";
    let order = "order = [\"base-01\", \"base-01\", \"fx-01\"]";
    let unscored = |p: String| p.replacen("tags = [\"overhead-check\"]", "tags = [\"unscored\", \"overhead-check\"]", 1);
    // The fx scene alone: no anchor scene, no other scene.
    let i = pack().find("[[scene]]\nid = \"base-01\"").unwrap();
    let j = pack().find("[[scene]]\nid = \"fx-01\"").unwrap();
    let alone = format!("{}{}", &pack()[..i], &pack()[j..]).replacen(&format!("{order}\nanchor_scene = \"base-01\""), "order = [\"fx-01\"]", 1);
    assert_eq!(fx(&alone).map(|c| c.fx_scene).map_err(|e| e.code), Ok(Some(0)));
    // The fx scene alone but an anchor scene named: refused.
    assert_eq!(fx(&alone.replacen("order = [\"fx-01\"]", "order = [\"fx-01\"]\nanchor_scene = \"fx-01\"", 1)).map(|_| ()).unwrap_err().code, Code::AnchorOrder);
    // A staging anchor then the fx scene compiles; a scored anchor in the same shape too (legacy).
    let st = unscored(with(base, staging)).replacen(order, "order = [\"base-01\", \"fx-01\"]", 1);
    assert_eq!(fx(&st).map(|c| c.fx_scene).map_err(|e| e.code), Ok(Some(1)));
    assert!(fx(&with(order, "order = [\"base-01\", \"fx-01\"]")).is_ok());
    // An unscored anchor that moves the camera, measures longer or settles longer is refused, as is a repeat.
    assert_eq!(code_of(&unscored(with(order, "order = [\"base-01\", \"fx-01\"]"))), Code::AnchorOrder);
    assert_eq!(code_of(&st.replacen("window_s = 1,", "window_s = 2,", 1)), Code::AnchorOrder);
    assert_eq!(code_of(&st.replacen("settle_min_s = 5, settle_max_s = 5, window_s = 1", "settle_min_s = 5, settle_max_s = 6, window_s = 1", 1)), Code::AnchorOrder);
    assert_eq!(code_of(&st.replacen("order = [\"base-01\", \"fx-01\"]", "order = [\"base-01\", \"base-01\", \"fx-01\"]", 1)), Code::AnchorOrder);
    // A plain pack still needs its anchor scene.
    let plain = alone.replacen("fx = {", "#fx = {", 1).replacen("fx_opt_in = true\n", "", 1);
    assert!(fx(&plain).is_err());
}
