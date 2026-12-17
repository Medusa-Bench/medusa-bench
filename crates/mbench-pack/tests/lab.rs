// SPDX-License-Identifier: GPL-3.0-or-later
//! Experiment pack-lab scenes (`v02-exp-*`): each new pack compiles under its
//! probe step with its fx/spawn flags, pins the expected clock/clear/wanted 0,
//! emits the cloned scene records, and accepts the camera-path-only scenes
//! (telephoto FOV keys, slow vista semi-pan, coast yaw-dolly).

use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile_modes, path_cover_ms, Compiled, FxMode, ProbeMode, ProbeStep, SpawnMode};
use mbench_pack::plan::{self, Record};
use mbench_pack::{fsio, vocab};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
struct Spec {
    name: &'static str,
    step: ProbeStep,
    fx: FxMode,
    spawn: SpawnMode,
    scenes: usize,
    hh: i64,
    mm: i64,
    /// Key count of the target camera path (c2lite); None for gameplay/static scenes.
    keys: Option<usize>,
}

const LAB: [Spec; 12] = [
    Spec { name: "v02-exp-night-city-pan-1", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(3) },
    Spec { name: "v02-exp-night-city-pan-3", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(3) },
    Spec { name: "v02-exp-day-coast", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 12, mm: 0, keys: Some(5) },
    Spec { name: "v02-exp-night-flight-low-square", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(25) },
    Spec { name: "v02-exp-night-fast-drive", step: ProbeStep::VsDrive, fx: FxMode::Off, spawn: SpawnMode::On, scenes: 1, hh: 22, mm: 0, keys: None },
    Spec { name: "v02-exp-night-fx-close", step: ProbeStep::VsFx, fx: FxMode::On, spawn: SpawnMode::Off, scenes: 1, hh: 22, mm: 0, keys: None },
    Spec { name: "v02-exp-day-vista-telephoto", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 12, mm: 0, keys: Some(3) },
    Spec { name: "v02-exp-night-vista-telephoto", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(3) },
    Spec { name: "v02-exp-day-vista-pan", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 12, mm: 0, keys: Some(4) },
    Spec { name: "v02-exp-night-vista-pan", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(4) },
    Spec { name: "v02-exp-night-highway-3", step: ProbeStep::VsDrive, fx: FxMode::Off, spawn: SpawnMode::On, scenes: 1, hh: 22, mm: 0, keys: None },
    Spec { name: "v02-exp-night-coast-yaw-dolly", step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 2, hh: 22, mm: 0, keys: Some(5) },
];

fn packs_dir() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs"].iter().collect()
}

fn pack_dir(name: &str) -> PathBuf {
    packs_dir().join(name)
}

fn files(name: &str) -> fsio::PackFiles {
    fsio::load_dir(&pack_dir(name)).unwrap()
}

fn build_with(name: &str, probe: ProbeMode, fx: FxMode, spawn: SpawnMode) -> Result<Compiled, mbench_pack::PackErr> {
    compile_modes(&files(name), manifest::builtin(), vocab::builtin(), &probe, fx, spawn)
}

fn build(name: &str, step: ProbeStep, fx: FxMode, spawn: SpawnMode) -> Result<Compiled, mbench_pack::PackErr> {
    build_with(name, ProbeMode::On { step }, fx, spawn)
}

fn ok(name: &str, step: ProbeStep, fx: FxMode, spawn: SpawnMode) -> Compiled {
    build(name, step, fx, spawn).unwrap_or_else(|e| panic!("{name}: {:?} {}", e.code, e.detail))
}

fn pack_text(name: &str) -> String {
    std::fs::read_to_string(pack_dir(name).join("pack.toml")).unwrap()
}

fn pack_doc(name: &str) -> toml::Table {
    toml::from_str(&pack_text(name)).unwrap()
}

fn scene_pos(c: &Compiled, id: &str) -> u16 {
    c.scenes.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("scene {id} not found")).position as u16
}

fn scene_recs(c: &Compiled, pos: u16) -> Vec<&Record> {
    c.records.iter().filter(|r| r.scene == pos).collect()
}

fn act<'a>(m: &'a Manifest, r: &Record) -> &'a str {
    m.exec(r.index as usize).unwrap().action.as_str()
}

fn f32_of(cell: u64) -> f32 {
    f32::from_bits(cell as u32)
}

fn scene_doc<'a>(doc: &'a toml::Table, id: &str) -> &'a toml::Table {
    doc["scene"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("scene {id} missing from pack.toml"))
        .as_table()
        .unwrap()
}

fn key_count(pack: &str, rel: &str) -> usize {
    std::fs::read_to_string(pack_dir(pack).join(rel)).unwrap().lines().filter(|l| l.trim() == "[[key]]").count()
}

fn enum_name(m: &Manifest, list: &str, index: u64) -> String {
    let l = m.lists.iter().find(|l| l.name == list).expect("manifest list");
    l.values.get(index as usize).cloned().expect("list index")
}

/// The scene block of `id` must pin its clock, clear weather, wanted 0 and night tags
/// (night packs) or no night tags (day packs).
#[test]
fn lab_packs_compile_pins_and_tags() {
    let m = manifest::builtin();
    // The experimental folders on disk are exactly the table.
    let mut dirs: Vec<String> = std::fs::read_dir(packs_dir())
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("v02-exp-").then_some(n)
        })
        .collect();
    dirs.sort();
    let mut names: Vec<&str> = LAB.iter().map(|s| s.name).collect();
    names.sort();
    assert_eq!(dirs, names, "v02-exp-* folders");

    let mut hashes: Vec<[u8; 32]> = Vec::new();
    for s in LAB {
        let c = ok(s.name, s.step, s.fx, s.spawn);
        assert_eq!(c.pack_id, s.name);
        assert_eq!(c.version, "0.1.0");
        assert_eq!(c.scenes.len(), s.scenes, "{}: scenes", s.name);
        hashes.push(c.pack_sha256);

        let doc = pack_doc(s.name);
        let hdr = doc["pack"].as_table().unwrap();
        assert_eq!(hdr["id"].as_str(), Some(s.name), "{}: id", s.name);
        assert_eq!(hdr["version"].as_str(), Some("0.1.0"), "{}: version", s.name);
        assert_eq!(hdr["license"].as_str(), Some("CC-BY-4.0"), "{}: license", s.name);
        assert_eq!(doc["scene"].as_array().unwrap().len(), s.scenes, "{}: scene blocks", s.name);

        let night = s.hh == 22;
        let time = format!("{:02}:{:02}", s.hh, s.mm);
        for pos in 0..c.scenes.len() {
            let id = &c.scenes[pos].id;
            let sc = scene_doc(&doc, id);
            let setup = sc["setup"].as_table().unwrap();
            assert_eq!(setup["time"].as_str(), Some(time.as_str()), "{} {id}: clock pin", s.name);
            assert_eq!(setup["weather"].as_str(), Some("clear"), "{} {id}: clear", s.name);
            assert_eq!(setup["wanted_max"].as_integer(), Some(0), "{} {id}: wanted 0", s.name);
            let tags: Vec<&str> = sc["tags"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            assert_eq!(tags.contains(&"night"), night, "{} {id}: night tag", s.name);

            // Emitted pin records of this scene.
            let rs = scene_recs(&c, pos as u16);
            let clocks: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "clock").collect();
            assert_eq!(clocks.len(), 1, "{} {id}: one clock record", s.name);
            let clock = clocks[0];
            assert_eq!((clock.cells[0] as i64, clock.cells[1] as i64, clock.cells[2] as i64), (s.hh, s.mm, 0), "{} {id}: clock cells", s.name);

            let weathers: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "weather").collect();
            assert_eq!(weathers.len(), 1, "{} {id}: one weather record", s.name);
            let w = weathers[0];
            assert_eq!(enum_name(m, "weather", w.cells[0]), "clear", "{} {id}: weather enum", s.name);
            assert_eq!(w.cells[1] & 0xff, 1, "{} {id}: weather now", s.name);
            assert_eq!(w.cells[2] & 0xff, 1, "{} {id}: weather persist", s.name);

            let wanteds: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "wanted_max").collect();
            assert_eq!(wanteds.len(), 1, "{} {id}: one wanted_max record", s.name);
            assert_eq!(wanteds[0].cells[0], 0, "{} {id}: wanted max cell", s.name);
        }
    }
    hashes.sort_unstable();
    hashes.dedup();
    assert_eq!(hashes.len(), LAB.len(), "distinct pack hashes");
}

/// Population records, clear-area, fx explosions, drive carriers and the emitted
/// camera-path records (header + 3 keys per key) are present as packed.
#[test]
fn lab_packs_emit_expected_records() {
    let m = manifest::builtin();
    for s in LAB {
        let c = ok(s.name, s.step, s.fx, s.spawn);
        let doc = pack_doc(s.name);
        let target = (c.scenes.len() - 1) as u16;
        let target_id = c.scenes[target as usize].id.clone();
        let tset = scene_doc(&doc, &target_id)["setup"].as_table().unwrap();
        let pop = tset["population"].as_str().unwrap();

        // Every scene's population/clear-area records match its class.
        for pos in 0..c.scenes.len() {
            let id = &c.scenes[pos].id;
            let set = scene_doc(&doc, id)["setup"].as_table().unwrap();
            let rs = scene_recs(&c, pos as u16);
            let dens: Vec<&Record> = rs.iter().copied().filter(|r| act(m, r).starts_with("density_")).collect();
            let clear_area = rs.iter().filter(|r| act(m, r) == "clear_area").count();
            match set["population"].as_str().unwrap() {
                "sterile" => {
                    assert_eq!(clear_area, 1, "{} {id}: clear_area", s.name);
                    assert_eq!(dens.len(), 6, "{} {id}: six sterile density natives", s.name);
                    for r in &dens {
                        assert_eq!(r.every_frames, 1, "{} {id}: every frame", s.name);
                        assert_eq!(f32_of(r.cells[0]).to_bits(), 0.0f32.to_bits(), "{} {id}: zero density", s.name);
                    }
                }
                "populated" => {
                    let level = set["population_level"].as_float().unwrap() as f32;
                    assert!(level == 1.0 || level == 3.0, "{} {id}: level", s.name);
                    assert_eq!(clear_area, 0, "{} {id}: populated has no clear_area", s.name);
                    for name in ["density_peds", "density_vehicles"] {
                        let r: Vec<&Record> = dens.iter().copied().filter(|r| act(m, r) == name).collect();
                        assert_eq!(r.len(), 1, "{} {id}: {name}", s.name);
                        assert_eq!(r[0].every_frames, 1, "{} {id}: {name} every frame", s.name);
                        assert_eq!(f32_of(r[0].cells[0]), level, "{} {id}: {name} level", s.name);
                    }
                    let caps: Vec<&Record> = dens.iter().copied().filter(|r| act(m, r) == "density_cap").collect();
                    if level > 1.0 {
                        assert_eq!(caps.len(), 1, "{} {id}: density_cap at 3.0", s.name);
                        assert_eq!(f32_of(caps[0].cells[0]), level, "{} {id}: density_cap level", s.name);
                        assert_eq!(caps[0].every_frames, 0, "{} {id}: density_cap once", s.name);
                    } else {
                        assert!(caps.is_empty(), "{} {id}: no density_cap at 1.0", s.name);
                    }
                }
                other => panic!("{} {id}: unexpected population {other}", s.name),
            }
        }
        let _ = pop;

        match s.keys {
            Some(keys) => {
                // c2lite camera packs: the target and the unscored sanity spin emit one
                // path header and 3 key records (cam_coord, cam_rot, cam_fov) per key.
                assert_eq!(c.scenes.len(), 2, "{}: camera pack positions", s.name);
                for (pos, id, want_keys) in [(0u16, c.scenes[0].id.clone(), None), (target, target_id.clone(), Some(keys))] {
                    let sc = scene_doc(&doc, &id);
                    assert_eq!(sc["camera"]["type"].as_str(), Some("c2lite"), "{} {id}: c2lite", s.name);
                    let rel = sc["camera"]["path"].as_str().unwrap();
                    let nkeys = key_count(s.name, rel);
                    if let Some(k) = want_keys {
                        assert_eq!(nkeys, k, "{} {id}: target path keys", s.name);
                    }
                    let rs = scene_recs(&c, pos);
                    let headers = rs.iter().filter(|r| r.kind == plan::KIND_PATH_HEADER).count();
                    let pk: Vec<&&Record> = rs.iter().filter(|r| r.kind == plan::KIND_PATH_KEY).collect();
                    assert_eq!(headers, 1, "{} {id}: one path header", s.name);
                    assert_eq!(pk.len(), 3 * nkeys, "{} {id}: three path key records per key", s.name);
                    assert_eq!(act(m, pk.first().unwrap()), "cam_coord", "{} {id}: path record order", s.name);
                    assert!(pk.iter().any(|r| act(m, r) == "cam_coord"), "{} {id}: path coord record", s.name);
                    // The target path covers settle_max + window; the timeline is inside the path.
                    let tl = sc["timeline"].as_table().unwrap();
                    let settle_max = tl["settle_max_s"].as_integer().unwrap() as u32;
                    let window = tl["window_s"].as_integer().unwrap() as u32;
                    let last_ms = pk.iter().filter(|r| act(m, r) == "cam_coord").map(|r| r.at_ms).max().unwrap();
                    assert!(u64::from(last_ms) >= path_cover_ms(settle_max, window), "{} {id}: path covers settle + window", s.name);
                    assert_eq!(c.scenes[pos as usize].window_s, window, "{} {id}: window summary", s.name);
                }
            }
            None => {
                let rs = scene_recs(&c, target);
                if s.fx == FxMode::On {
                    // Night close explosions: the same eight-explosion fx block as v02-fx-close.
                    assert_eq!(c.fx_scene, Some(0), "{}: fx scene", s.name);
                    assert_eq!(c.spawn_scene, None, "{}: no spawn", s.name);
                    assert_eq!(doc["pack"]["fx_opt_in"].as_bool(), Some(true), "{}: fx_opt_in", s.name);
                    let ex: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "explosion").collect();
                    let times: Vec<u32> = ex.iter().map(|r| r.at_ms).collect();
                    assert_eq!(times, vec![3000, 8000, 13000, 18000, 23000, 28000, 33000, 38000], "{}: explosion times", s.name);
                    let tags: Vec<String> = ex.iter().map(|r| enum_name(m, "explosion_tag", r.cells[2])).collect();
                    assert_eq!(tags, vec!["grenade", "car", "bullet", "grenade", "car", "bullet", "grenade", "car"], "{}: explosion tags", s.name);
                    for r in &ex {
                        assert_eq!((r.kind, r.at_frame, r.budget), (plan::KIND_ACTION, 0, 1), "{}: explosion record", s.name);
                    }
                    assert!(!rs.iter().any(|r| act(m, r) == "fire"), "{}: no fire records", s.name);
                    // Static camera action records (not path keys).
                    for name in ["cam_coord", "cam_rot", "cam_fov"] {
                        assert_eq!(rs.iter().filter(|r| r.kind == plan::KIND_ACTION && act(m, r) == name).count(), 1, "{}: static camera {name}", s.name);
                    }
                } else {
                    // Seated drives: spawn carrier and drive carriers, two route candidates.
                    assert_eq!(c.spawn_scene, Some(0), "{}: spawn scene", s.name);
                    assert_eq!(c.fx_scene, None, "{}: no fx", s.name);
                    assert_eq!(rs.iter().filter(|r| act(m, r) == "spawn_vehicle").count(), 1, "{}: spawn_vehicle", s.name);
                    assert_eq!(rs.iter().filter(|r| act(m, r) == "seat_vehicle").count(), 1, "{}: seat_vehicle", s.name);
                    assert!(rs.iter().filter(|r| act(m, r) == "drive_point").count() > 0, "{}: drive_point records", s.name);
                    assert_eq!(c.scenes[0].candidates_sha256.len(), 2, "{}: main + fallback route", s.name);
                    assert!(!rs.iter().any(|r| r.kind == plan::KIND_PATH_KEY), "{}: gameplay camera has no path keys", s.name);
                }
            }
        }
    }
}

/// Decode one camera key record's position or rotation (degrees) from the plan cells.
fn cam_pos(r: &Record) -> (f32, f32, f32) {
    let xy = r.cells[1];
    (f32::from_bits(xy as u32), f32::from_bits((xy >> 32) as u32), f32::from_bits(r.cells[2] as u32))
}

fn cam_rot_deg(r: &Record) -> (f64, f64, f64) {
    let xy = r.cells[1];
    (
        f64::from(f32::from_bits(xy as u32).to_degrees()),
        f64::from(f32::from_bits((xy >> 32) as u32).to_degrees()),
        f64::from(f32::from_bits(r.cells[2] as u32).to_degrees()),
    )
}

fn path_keys_of<'a>(m: &Manifest, c: &'a Compiled, pos: u16, action: &str) -> Vec<&'a Record> {
    let mut v: Vec<&Record> = c.records.iter().filter(|r| r.scene == pos && r.kind == plan::KIND_PATH_KEY && act(m, r) == action).collect();
    v.sort_by_key(|r| r.at_ms);
    v
}

fn max_ang_rate(rot: &[&Record]) -> f64 {
    rot.windows(2)
        .map(|w| {
            let (a, b) = (cam_rot_deg(w[0]), cam_rot_deg(w[1]));
            let dt = f64::from(w[1].at_ms - w[0].at_ms) / 1000.0;
            [b.0 - a.0, b.1 - a.1, b.2 - a.2].iter().map(|d| d.abs() / dt).fold(0.0, f64::max)
        })
        .fold(0.0, f64::max)
}

/// The new camera paths: telephoto FOV keys, slow vista semi-pan sweep, coast yaw drift.
#[test]
fn lab_camera_path_records() {
    let m = manifest::builtin();

    // Telephoto FOV sweep: fixed camera, FOV 60 -> 20 -> 60 at 0/60/120 s, same in the day and night twin.
    let day_t = ok("v02-exp-day-vista-telephoto", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let night_t = ok("v02-exp-night-vista-telephoto", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    for c in [&day_t, &night_t] {
        let pos = scene_pos(c, "vista-telephoto");
        let fovs: Vec<(u32, f32)> = path_keys_of(m, c, pos, "cam_fov").iter().map(|r| (r.at_ms, f32_of(r.cells[1]))).collect();
        assert_eq!(fovs.len(), 3, "telephoto FOV keys");
        assert_eq!(fovs[0], (0, 60.0), "telephoto FOV start");
        assert_eq!(fovs[1], (60000, 20.0), "telephoto FOV mid");
        assert_eq!(fovs[2], (120000, 60.0), "telephoto FOV end");
        let coords = path_keys_of(m, c, pos, "cam_coord");
        let rots = path_keys_of(m, c, pos, "cam_rot");
        assert_eq!((coords.len(), rots.len()), (3, 3));
        let p0 = cam_pos(coords[0]);
        for r in &coords {
            assert_eq!(cam_pos(r), p0, "telephoto camera stays fixed");
            assert_eq!(r.cells[4], 0, "linear path knot cell is zero");
        }
        let r0 = cam_rot_deg(rots[0]);
        for r in &rots {
            let d = cam_rot_deg(r);
            assert!((d.0 - r0.0).abs() < 0.001 && (d.1 - r0.1).abs() < 0.001 && (d.2 - r0.2).abs() < 0.001, "telephoto rotation constant");
        }
        assert!((r0.0 + 6.0).abs() < 0.01, "telephoto pitch -6 deg");
        assert_eq!(c.scenes[pos as usize].window_s, 60, "telephoto window");
    }

    // Slow vista semi-pan: fixed camera, yaw holds through the settle, sweeps 120 deg over the
    // 60 s window at 2 deg/s (<= 3 deg/s cap), then holds; same in the day and night twin.
    let day_p = ok("v02-exp-day-vista-pan", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let night_p = ok("v02-exp-night-vista-pan", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    for c in [&day_p, &night_p] {
        let pos = scene_pos(c, "vista-pan");
        let coords = path_keys_of(m, c, pos, "cam_coord");
        let rots = path_keys_of(m, c, pos, "cam_rot");
        let fovs = path_keys_of(m, c, pos, "cam_fov");
        assert_eq!((coords.len(), rots.len(), fovs.len()), (4, 4, 4));
        let p0 = cam_pos(coords[0]);
        for r in &coords {
            assert_eq!(cam_pos(r), p0, "semi-pan camera stays fixed");
        }
        let times: Vec<u32> = rots.iter().map(|r| r.at_ms).collect();
        assert_eq!(times, vec![0, 60000, 120000, 125000], "semi-pan key times");
        let yaw: Vec<f64> = rots.iter().map(|r| cam_rot_deg(r).2).collect();
        assert!((yaw[0] - yaw[1]).abs() < 0.001, "holds before the window");
        assert!((yaw[2] - yaw[3]).abs() < 0.001, "holds after the window");
        let sweep = yaw[2] - yaw[1];
        assert!((sweep - 120.0).abs() < 0.01, "semi-pan sweeps 120 deg across the window");
        let rate = sweep / 60.0;
        assert!(rate > 0.0 && rate <= 3.0 + 1e-9, "semi-pan rate within the 3 deg/s cap");
        assert!(max_ang_rate(&rots) <= 3.0 + 1e-9, "semi-pan max angular rate");
        for r in &fovs {
            assert_eq!(f32_of(r.cells[1]), 60.0, "semi-pan FOV constant");
        }
        assert!((cam_rot_deg(rots[0]).0 + 6.0).abs() < 0.01, "semi-pan pitch -6 deg");
        assert_eq!(c.scenes[pos as usize].window_s, 60, "semi-pan window");
    }

    // Coast yaw-dolly: positions and times match packs/v02-night-coast town-dolly;
    // yaw drifts +/-25 deg around the dolly heading at 0.8 deg/s (<= 3 deg/s cap).
    let c = ok("v02-exp-night-coast-yaw-dolly", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let src = ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let pos = scene_pos(&c, "coast-yaw-dolly");
    let spos = scene_pos(&src, "town-dolly");
    let coords = path_keys_of(m, &c, pos, "cam_coord");
    let sc = path_keys_of(m, &src, spos, "cam_coord");
    assert_eq!(coords.len(), 5);
    assert_eq!(coords.len(), sc.len(), "yaw-dolly key count");
    for (a, b) in coords.iter().zip(&sc) {
        assert_eq!(a.at_ms, b.at_ms, "yaw-dolly key time");
        assert_eq!(a.cells, b.cells, "yaw-dolly position and knot match dolly-town");
    }
    let rots = path_keys_of(m, &c, pos, "cam_rot");
    let srots = path_keys_of(m, &src, spos, "cam_rot");
    assert_eq!(rots.len(), 5);
    let yaw: Vec<f64> = rots.iter().map(|r| cam_rot_deg(r).2).collect();
    let center = (yaw.iter().copied().fold(f64::MIN, f64::max) + yaw.iter().copied().fold(f64::MAX, f64::min)) / 2.0;
    let lo = yaw.iter().copied().fold(f64::MAX, f64::min);
    let hi = yaw.iter().copied().fold(f64::MIN, f64::max);
    assert!((hi - lo - 50.0).abs() < 0.01, "yaw drift spans +/-25 deg");
    assert!((yaw[0] - lo).abs() < 0.01 && (yaw[2] - hi).abs() < 0.01 && (yaw[4] - lo).abs() < 0.01, "yaw drift endpoints");
    assert!((yaw[1] - center).abs() < 0.01 && (yaw[3] - center).abs() < 0.01, "yaw drift returns through the heading");
    for (a, b) in rots.iter().zip(&srots) {
        let (da, db) = (cam_rot_deg(a), cam_rot_deg(b));
        assert!((da.0 - db.0).abs() < 0.001 && (da.1 - db.1).abs() < 0.001, "yaw-dolly pitch and roll match dolly-town");
    }
    assert!(max_ang_rate(&rots) <= 3.0 + 1e-9, "yaw-dolly rate within cap");
    assert_eq!(f32_of(path_keys_of(m, &c, pos, "cam_fov")[0].cells[1]), 50.0, "yaw-dolly FOV matches dolly-town");
    assert!(!c.records.is_empty());
}

fn anchors_map(path: &Path) -> BTreeMap<String, (Vec<f64>, f64, String)> {
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    t["anchor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let pos = a["pos"].as_array().unwrap().iter().map(|v| v.as_float().unwrap()).collect::<Vec<f64>>();
            (a["id"].as_str().unwrap().to_string(), (pos, a["heading_deg"].as_float().unwrap(), a["region_class"].as_str().unwrap().to_string()))
        })
        .collect()
}

/// The copied path files are byte-identical to their source pack files and every
/// new anchor has the exact source values (the new camera paths are the only new files).
#[test]
fn lab_copied_assets_are_verbatim() {
    let copied: [(&str, &str, &str); 16] = [
        ("v02-exp-night-city-pan-1", "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        ("v02-exp-night-city-pan-1", "paths/pan-city.toml", "v01/paths/pan-city.toml"),
        ("v02-exp-night-city-pan-3", "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        ("v02-exp-night-city-pan-3", "paths/pan-city-r1.toml", "v01/paths/pan-city-r1.toml"),
        ("v02-exp-day-coast", "paths/pan-vista.toml", "v02/paths/pan-vista.toml"),
        ("v02-exp-day-coast", "paths/dolly-town.toml", "v01/paths/dolly-town.toml"),
        ("v02-exp-night-flight-low-square", "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        ("v02-exp-night-flight-low-square", "paths/flight-low-square.toml", "v02/paths/flight-low-square.toml"),
        ("v02-exp-night-fast-drive", "paths/road-north-fast.toml", "v02-drive-fast/paths/road-north-fast.toml"),
        ("v02-exp-night-fast-drive", "paths/road-near.toml", "v02-drive-fast/paths/road-near.toml"),
        ("v02-exp-night-fx-close", "paths/cam-fx-close.toml", "v02-fx-close/paths/cam-fx-close.toml"),
        ("v02-exp-day-vista-telephoto", "paths/pan-vista.toml", "v02/paths/pan-vista.toml"),
        ("v02-exp-night-vista-telephoto", "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        ("v02-exp-day-vista-pan", "paths/pan-vista.toml", "v02/paths/pan-vista.toml"),
        ("v02-exp-night-vista-pan", "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        ("v02-exp-night-highway-3", "paths/road-north.toml", "v02-night-highway-drive/paths/road-north.toml"),
    ];
    for (new_pack, rel, src_rel) in copied {
        let a = std::fs::read(pack_dir(new_pack).join(rel)).unwrap();
        let b = std::fs::read(packs_dir().join(src_rel)).unwrap();
        assert_eq!(a, b, "{new_pack}/{rel} differs from {src_rel}");
    }
    // Remaining copied route and camera path.
    assert_eq!(
        std::fs::read(pack_dir("v02-exp-night-highway-3").join("paths/road-near.toml")).unwrap(),
        std::fs::read(packs_dir().join("v02-night-highway-drive/paths/road-near.toml")).unwrap()
    );
    assert_eq!(
        std::fs::read(pack_dir("v02-exp-night-coast-yaw-dolly").join("paths/pan-vista.toml")).unwrap(),
        std::fs::read(packs_dir().join("v02-night-coast/paths/pan-vista.toml")).unwrap()
    );

    for s in LAB {
        let src = match s.name {
            "v02-exp-night-flight-low-square" => "v02",
            "v02-exp-night-fast-drive" => "v02-drive-fast",
            "v02-exp-night-fx-close" => "v02-fx-close",
            "v02-exp-night-highway-3" => "v02-night-highway-drive",
            _ => "v01",
        };
        let new_a = anchors_map(&pack_dir(s.name).join("anchors.toml"));
        let src_a = anchors_map(&packs_dir().join(src).join("anchors.toml"));
        assert!(!new_a.is_empty(), "{}: anchors", s.name);
        for (id, val) in &new_a {
            assert_eq!(src_a.get(id), Some(val), "{}: anchor {id} not verbatim from {src}", s.name);
        }
    }
}

/// Exact record comparison ignoring the scene index and the clock cells (only the clock pin changed).
fn eq_except_clock(m: &Manifest, a: &Record, b: &Record) -> bool {
    let (aa, ab) = (act(m, a), act(m, b));
    if aa != ab || a.index != b.index || a.budget != b.budget || a.kind != b.kind || a.every_frames != b.every_frames || a.native_id != b.native_id || a.at_frame != b.at_frame || a.at_ms != b.at_ms {
        return false;
    }
    if aa == "clock" {
        a.cells.len() == b.cells.len() && a.cells[2..] == b.cells[2..]
    } else {
        a.cells == b.cells
    }
}

fn eq_exact(m: &Manifest, a: &Record, b: &Record) -> bool {
    let (aa, ab) = (act(m, a), act(m, b));
    aa == ab && a.index == b.index && a.budget == b.budget && a.kind == b.kind && a.every_frames == b.every_frames && a.native_id == b.native_id && a.at_frame == b.at_frame && a.at_ms == b.at_ms && a.cells == b.cells
}

fn scene_clone_matches(m: &Manifest, a: &Compiled, aid: &str, b: &Compiled, bid: &str, except_clock: bool) -> bool {
    let ra = scene_recs(a, scene_pos(a, aid));
    let rb = scene_recs(b, scene_pos(b, bid));
    ra.len() == rb.len() && ra.iter().zip(&rb).all(|(x, y)| if except_clock { eq_except_clock(m, x, y) } else { eq_exact(m, x, y) })
}

/// Clone records match their source scenes (only clock cells/tags differ; the day/night
/// twins differ only in the clock pin); the 3.0 highway twin only changes density records.
#[test]
fn lab_clone_shapes_match_sources() {
    let m = manifest::builtin();
    let v01 = ok("v01", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v02 = ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let coast = ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let fast_src = ok("v02-drive-fast", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    let fx_src = ok("v02-fx-close", ProbeStep::VsFx, FxMode::On, SpawnMode::Off);
    let hwy_src = ok("v02-night-highway-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);

    // Night city corner pans (1.0 and 3.0) from packs/v01 city-traffic and city-heavy.
    let city1 = ok("v02-exp-night-city-pan-1", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &city1, "city-pan", &v01, "city-traffic", true), "night city pan 1.0 vs v01 city-traffic");
    assert!(scene_clone_matches(m, &city1, "sanity-spin", &coast, "sanity-spin", false), "night city pan 1.0 sanity spin");
    let city3 = ok("v02-exp-night-city-pan-3", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &city3, "city-pan-heavy", &v01, "city-heavy", true), "night city pan 3.0 vs v01 city-heavy");

    // Day coast twin of v02-night-coast (clock only).
    let day_coast = ok("v02-exp-day-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &day_coast, "town-dolly", &coast, "town-dolly", true), "day coast twin");
    assert!(scene_clone_matches(m, &day_coast, "sanity-spin", &coast, "sanity-spin", true), "day coast sanity spin");

    // Night low-square flight from packs/v02 flight-low-square (clock only).
    let low = ok("v02-exp-night-flight-low-square", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &low, "flight-low-square", &v02, "flight-low-square", true), "night low-square flight");
    assert!(scene_clone_matches(m, &low, "sanity-spin", &coast, "sanity-spin", false), "night low-square sanity spin");

    // Night fast highway drive from v02-drive-fast (clock only).
    let fast = ok("v02-exp-night-fast-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert!(scene_clone_matches(m, &fast, "drive-highway-fast", &fast_src, "drive-highway-fast", true), "night fast drive");
    assert_eq!(fast.scenes[0].route_sha256, fast_src.scenes[0].route_sha256, "night fast drive route hash");
    assert_eq!(fast.scenes[0].candidates_sha256, fast_src.scenes[0].candidates_sha256, "night fast drive candidate hashes");

    // Night close explosions from v02-fx-close (clock only; fx block unchanged).
    let fx = ok("v02-exp-night-fx-close", ProbeStep::VsFx, FxMode::On, SpawnMode::Off);
    assert!(scene_clone_matches(m, &fx, "fx-close", &fx_src, "fx-close", true), "night fx-close");
    assert_eq!(fx.records.len(), fx_src.records.len(), "night fx-close record count");

    // Day/night vista telephoto and semi-pan twins differ only in the clock pin.
    let dt = ok("v02-exp-day-vista-telephoto", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let nt = ok("v02-exp-night-vista-telephoto", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    for (a, b, name) in [(&dt, &nt, "telephoto"), (&nt, &dt, "telephoto reverse")] {
        assert!(scene_clone_matches(m, a, "vista-telephoto", b, "vista-telephoto", true), "{name} target twin");
        assert!(scene_clone_matches(m, a, "sanity-spin", b, "sanity-spin", true), "{name} sanity twin");
    }
    assert_ne!(dt.pack_sha256, nt.pack_sha256, "telephoto twin hashes differ");
    let dp = ok("v02-exp-day-vista-pan", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let np = ok("v02-exp-night-vista-pan", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &dp, "vista-pan", &np, "vista-pan", true), "vista pan twin");
    assert!(scene_clone_matches(m, &dp, "sanity-spin", &np, "sanity-spin", true), "vista pan sanity twin");
    assert_ne!(dp.pack_sha256, np.pack_sha256, "vista pan twin hashes differ");

    // Night highway 3.0 density-slope twin: same records as v02-night-highway-drive except the
    // density cells (1.0 -> 3.0) and the one density_cap record.
    let hwy3 = ok("v02-exp-night-highway-3", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert_eq!(hwy3.scenes[0].route_sha256, hwy_src.scenes[0].route_sha256, "highway 3.0 route hash");
    assert_eq!(hwy3.scenes[0].candidates_sha256, hwy_src.scenes[0].candidates_sha256, "highway 3.0 candidate hashes");
    let strip = |c: &Compiled| -> Vec<Record> {
        c.records
            .iter()
            .filter(|r| !act(m, r).starts_with("density_"))
            .cloned()
            .collect()
    };
    assert_eq!(hwy3.records.len(), hwy_src.records.len() + 1, "highway 3.0 adds one density_cap record");
    assert_eq!(strip(&hwy3), strip(&hwy_src), "highway 3.0 non-density records match the 1.0 source");

    // Night coast yaw-dolly: the sanity spin matches v02-night-coast and the target differs
    // only in the cam_rot yaw cells (positions, times, FOV, pitch/roll unchanged).
    let yaw = ok("v02-exp-night-coast-yaw-dolly", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert!(scene_clone_matches(m, &yaw, "sanity-spin", &coast, "sanity-spin", false), "coast yaw sanity spin");
    let ra = scene_recs(&yaw, scene_pos(&yaw, "coast-yaw-dolly"));
    let rb = scene_recs(&coast, scene_pos(&coast, "town-dolly"));
    assert_eq!(ra.len(), rb.len(), "coast yaw record count");
    let mut yaw_diffs = 0;
    for (x, y) in ra.iter().zip(&rb) {
        assert_eq!((act(m, x), x.kind, x.at_ms, x.at_frame), (act(m, y), y.kind, y.at_ms, y.at_frame));
        if act(m, x) == "cam_rot" {
            assert_eq!((x.cells[0], x.cells[1], x.cells[3], x.cells[4]), (y.cells[0], y.cells[1], y.cells[3], y.cells[4]), "yaw-dolly pitch/roll cells");
            if x.cells[2] != y.cells[2] {
                yaw_diffs += 1;
            }
        } else if act(m, x) == "clock" {
            assert_eq!(x.cells[2..], y.cells[2..]);
        } else {
            assert_eq!(x.cells, y.cells, "yaw-dolly non-rotation cells match town-dolly");
        }
    }
    assert_eq!(yaw_diffs, 3, "yaw-dolly changes the yaw of three of its five keys");
}

/// fx needs --fx, drives need --spawn, and camera packs need a probe step.
#[test]
fn lab_pack_modes_are_required() {
    assert!(build("v02-exp-night-fx-close", ProbeStep::VsFx, FxMode::Off, SpawnMode::Off).is_err(), "night fx-close needs --fx");
    for name in ["v02-exp-night-fast-drive", "v02-exp-night-highway-3"] {
        assert!(build(name, ProbeStep::VsDrive, FxMode::Off, SpawnMode::Off).is_err(), "{name}: needs --spawn");
    }
    for s in LAB.iter().filter(|s| s.keys.is_some()) {
        assert!(build_with(s.name, ProbeMode::Off, FxMode::Off, SpawnMode::Off).is_err(), "{}: needs a probe step", s.name);
    }
}
