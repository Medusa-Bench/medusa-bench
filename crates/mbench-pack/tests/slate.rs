// SPDX-License-Identifier: GPL-3.0-or-later
//! Skyline core and flat/visible explosion packs (`v02-sky-*`, `v02-fx-*`):
//! every new pack compiles under its probe step with its fx/spawn flags, pins
//! its clock/clear/wanted 0, matches the cloned source record shape, covers
//! every camera path across settle + window, keeps fx opt-in/last/separate,
//! and keeps the combat/nowalk and flat camera geometry inside the pack rules.
//! Distances are checked without printing coordinates.

use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile_modes, path_cover_ms, Compiled, FxMode, ProbeMode, ProbeStep, SpawnMode};
use mbench_pack::plan::{self, Record};
use mbench_pack::{fsio, vocab};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SKY_DAY: &str = "v02-sky-day-core";
const SKY_NIGHT: &str = "v02-sky-night-core";
const FX_NIGHT_NOWALK: &str = "v02-fx-night-combat-nowalk";
const FX_DAY_NOWALK: &str = "v02-fx-combat-nowalk";
const FX_COMBAT_CAM: &str = "v02-fx-combat-cam";
const FX_NIGHT_FLAT: &str = "v02-fx-night-flat";

#[derive(Clone, Copy)]
struct Spec {
    name: &'static str,
    step: ProbeStep,
    fx: FxMode,
    spawn: SpawnMode,
    scenes: usize,
    fx_pack: bool,
}

const PACKS: [Spec; 6] = [
    Spec { name: SKY_DAY, step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 4, fx_pack: false },
    Spec { name: SKY_NIGHT, step: ProbeStep::V01, fx: FxMode::Off, spawn: SpawnMode::Off, scenes: 4, fx_pack: false },
    Spec { name: FX_NIGHT_NOWALK, step: ProbeStep::VsCombat, fx: FxMode::On, spawn: SpawnMode::On, scenes: 1, fx_pack: true },
    Spec { name: FX_DAY_NOWALK, step: ProbeStep::VsCombat, fx: FxMode::On, spawn: SpawnMode::On, scenes: 1, fx_pack: true },
    Spec { name: FX_COMBAT_CAM, step: ProbeStep::VsCombat, fx: FxMode::On, spawn: SpawnMode::On, scenes: 1, fx_pack: true },
    Spec { name: FX_NIGHT_FLAT, step: ProbeStep::VsFx, fx: FxMode::On, spawn: SpawnMode::Off, scenes: 1, fx_pack: true },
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

fn pack_doc(name: &str) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(pack_dir(name).join("pack.toml")).unwrap()).unwrap()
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

fn enum_name(m: &Manifest, list: &str, index: u64) -> String {
    let l = m.lists.iter().find(|l| l.name == list).expect("manifest list");
    l.values.get(index as usize).cloned().expect("list index")
}

fn count_act(m: &Manifest, c: &Compiled, pos: u16, action: &str) -> usize {
    scene_recs(c, pos).iter().filter(|r| act(m, r) == action).count()
}

fn anchors_map(path: &Path) -> BTreeMap<String, ([f64; 3], f64, String)> {
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    t["anchor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let pos = a["pos"].as_array().unwrap().iter().map(|v| v.as_float().unwrap()).collect::<Vec<f64>>();
            let arr = [pos[0], pos[1], pos[2]];
            (a["id"].as_str().unwrap().to_string(), (arr, a["heading_deg"].as_float().unwrap(), a["region_class"].as_str().unwrap().to_string()))
        })
        .collect()
}

fn anchors_pos(name: &str) -> BTreeMap<String, [f64; 3]> {
    anchors_map(&pack_dir(name).join("anchors.toml")).into_iter().map(|(k, (p, _, _))| (k, p)).collect()
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// One scene's pins: the clock cells, clear weather enum/now/persist and wanted 0.
fn check_scene_pins(m: &Manifest, c: &Compiled, name: &str, id: &str, hh: i64, mm: i64) {
    let pos = scene_pos(c, id);
    let rs = scene_recs(c, pos);
    let clocks: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "clock").collect();
    assert_eq!(clocks.len(), 1, "{name} {id}: one clock record");
    let clock = clocks[0];
    assert_eq!((clock.cells[0] as i64, clock.cells[1] as i64, clock.cells[2] as i64), (hh, mm, 0), "{name} {id}: clock cells");
    let weathers: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "weather").collect();
    assert_eq!(weathers.len(), 1, "{name} {id}: one weather record");
    let w = weathers[0];
    assert_eq!(enum_name(m, "weather", w.cells[0]), "clear", "{name} {id}: clear weather");
    assert_eq!(w.cells[1] & 0xff, 1, "{name} {id}: weather now");
    assert_eq!(w.cells[2] & 0xff, 1, "{name} {id}: weather persist");
    let wanteds: Vec<&&Record> = rs.iter().filter(|r| act(m, r) == "wanted_max").collect();
    assert_eq!(wanteds.len(), 1, "{name} {id}: one wanted_max record");
    assert_eq!(wanteds[0].cells[0], 0, "{name} {id}: wanted max 0");
}

/// The scene's population/clear-area records match its setup.
fn check_scene_population(m: &Manifest, c: &Compiled, name: &str, id: &str, set: &toml::Table) {
    let pos = scene_pos(c, id);
    let rs = scene_recs(c, pos);
    let dens: Vec<&Record> = rs.iter().copied().filter(|r| act(m, r).starts_with("density_")).collect();
    let clear_area = rs.iter().filter(|r| act(m, r) == "clear_area").count();
    match set["population"].as_str().unwrap() {
        "sterile" => {
            assert_eq!(clear_area, 1, "{name} {id}: clear_area");
            assert_eq!(dens.len(), 6, "{name} {id}: six sterile density natives");
            for r in &dens {
                assert_eq!(r.every_frames, 1, "{name} {id}: every frame");
                assert_eq!(f32_of(r.cells[0]).to_bits(), 0.0f32.to_bits(), "{name} {id}: zero density");
            }
        }
        "populated" => {
            let level = set["population_level"].as_float().unwrap() as f32;
            assert!(level == 1.0 || level == 3.0, "{name} {id}: level");
            assert_eq!(clear_area, 0, "{name} {id}: populated has no clear_area");
            for action in ["density_peds", "density_vehicles"] {
                let r: Vec<&Record> = dens.iter().copied().filter(|r| act(m, r) == action).collect();
                assert_eq!(r.len(), 1, "{name} {id}: {action}");
                assert_eq!(r[0].every_frames, 1, "{name} {id}: {action} every frame");
                assert_eq!(f32_of(r[0].cells[0]), level, "{name} {id}: {action} level");
            }
            let caps: Vec<&Record> = dens.iter().copied().filter(|r| act(m, r) == "density_cap").collect();
            if level > 1.0 {
                assert_eq!(caps.len(), 1, "{name} {id}: density_cap at 3.0");
                assert_eq!(f32_of(caps[0].cells[0]), level, "{name} {id}: density_cap level");
                assert_eq!(caps[0].every_frames, 0, "{name} {id}: density_cap once");
            } else {
                assert!(caps.is_empty(), "{name} {id}: no density_cap at 1.0");
            }
        }
        other => panic!("{name} {id}: unexpected population {other}"),
    }
}

#[test]
fn slate_pack_ids_licenses_hashes_and_pins() {
    let m = manifest::builtin();
    let mut hashes: Vec<[u8; 32]> = Vec::new();
    for s in PACKS {
        assert!(pack_dir(s.name).is_dir(), "{}: pack folder", s.name);
        let c = ok(s.name, s.step, s.fx, s.spawn);
        assert_eq!(c.pack_id, s.name, "{}: compiled id", s.name);
        assert_eq!(c.version, "0.1.0", "{}: version", s.name);
        assert_eq!(c.scenes.len(), s.scenes, "{}: scenes", s.name);
        hashes.push(c.pack_sha256);

        let doc = pack_doc(s.name);
        let hdr = doc["pack"].as_table().unwrap();
        assert_eq!(hdr["id"].as_str(), Some(s.name), "{}: id", s.name);
        assert_eq!(hdr["version"].as_str(), Some("0.1.0"), "{}: version", s.name);
        assert_eq!(hdr["license"].as_str(), Some("CC-BY-4.0"), "{}: license", s.name);
        assert_eq!(doc["scene"].as_array().unwrap().len(), s.scenes, "{}: scene blocks", s.name);
        let order: Vec<&str> = hdr["order"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(order.len(), s.scenes, "{}: order positions", s.name);
        let lic = std::fs::read_to_string(pack_dir(s.name).join("license")).expect("license file");
        assert!(lic.contains("CC BY 4.0"), "{}: CC-BY-4.0 license file", s.name);

        let night_pack = s.name != SKY_DAY && s.name != FX_DAY_NOWALK;
        let mut any_night_tag = false;
        let mut any_day_tag = false;
        for pos in 0..c.scenes.len() {
            let id = c.scenes[pos].id.clone();
            let sc = scene_doc(&doc, &id);
            let setup = sc["setup"].as_table().unwrap();
            let time = setup["time"].as_str().unwrap();
            assert_eq!(setup["weather"].as_str(), Some("clear"), "{} {id}: clear", s.name);
            assert_eq!(setup["wanted_max"].as_integer(), Some(0), "{} {id}: wanted 0", s.name);
            let (hh, mm) = if s.name == SKY_DAY {
                if id == "sanity-spin" { (12, 0) } else { (14, 30) }
            } else if s.name == FX_DAY_NOWALK {
                (14, 0)
            } else {
                (22, 0)
            };
            assert_eq!(time, format!("{hh:02}:{mm:02}"), "{} {id}: clock pin", s.name);
            check_scene_pins(m, &c, s.name, &id, hh, mm);
            check_scene_population(m, &c, s.name, &id, setup);
            let tags: Vec<&str> = sc["tags"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            if tags.contains(&"night") {
                any_night_tag = true;
            } else {
                any_day_tag = true;
            }
        }
        if night_pack {
            assert!(any_night_tag && !any_day_tag, "{}: night tags on every scene", s.name);
        } else {
            assert!(!any_night_tag && any_day_tag, "{}: no night tags", s.name);
        }
        if s.fx_pack {
            assert_eq!(hdr["fx_opt_in"].as_bool(), Some(true), "{}: fx_opt_in", s.name);
        } else {
            assert!(hdr.get("fx_opt_in").is_none(), "{}: not an fx pack", s.name);
        }
    }
    hashes.sort_unstable();
    hashes.dedup();
    assert_eq!(hashes.len(), PACKS.len(), "distinct new pack hashes");

    // The new packs never hash equal to a source pack they clone or derive from.
    let mut src_hashes: Vec<[u8; 32]> = Vec::new();
    src_hashes.push(ok("v01", ProbeStep::V01, FxMode::Off, SpawnMode::Off).pack_sha256);
    src_hashes.push(ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off).pack_sha256);
    src_hashes.push(ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off).pack_sha256);
    src_hashes.push(ok("v02-exp-night-city-pan-1", ProbeStep::V01, FxMode::Off, SpawnMode::Off).pack_sha256);
    src_hashes.push(ok("v02-exp-night-city-pan-3", ProbeStep::V01, FxMode::Off, SpawnMode::Off).pack_sha256);
    src_hashes.push(ok("v02-combat", ProbeStep::VsCombat, FxMode::On, SpawnMode::On).pack_sha256);
    src_hashes.push(ok("v02-night-fx", ProbeStep::VsCombat, FxMode::On, SpawnMode::On).pack_sha256);
    src_hashes.push(ok("v01-fx", ProbeStep::VsFx, FxMode::On, SpawnMode::Off).pack_sha256);
    for s in PACKS {
        let h = ok(s.name, s.step, s.fx, s.spawn).pack_sha256;
        assert!(!src_hashes.contains(&h), "{}: hash distinct from source packs", s.name);
    }
}

fn cam_pos(r: &Record) -> [f32; 3] {
    let xy = r.cells[1];
    [f32::from_bits(xy as u32), f32::from_bits((xy >> 32) as u32), f32::from_bits(r.cells[2] as u32)]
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

/// Every c2lite scene has one path header, 3 key records per path key, and a
/// last key at or after max(settle_max + window, settle_max + 60 s).
fn check_path_coverage(m: &Manifest, c: &Compiled, name: &str) {
    let doc = pack_doc(name);
    for (pos, sc) in c.scenes.iter().enumerate() {
        let d = scene_doc(&doc, &sc.id);
        assert_eq!(d["camera"]["type"].as_str(), Some("c2lite"), "{name} {}: c2lite", sc.id);
        let rs = scene_recs(c, pos as u16);
        let headers = rs.iter().filter(|r| r.kind == plan::KIND_PATH_HEADER).count();
        assert_eq!(headers, 1, "{name} {}: one path header", sc.id);
        let coords = path_keys_of(m, c, pos as u16, "cam_coord");
        let rots = path_keys_of(m, c, pos as u16, "cam_rot");
        let fovs = path_keys_of(m, c, pos as u16, "cam_fov");
        let n = coords.len();
        assert!((2..=48).contains(&n), "{name} {}: key count {n}", sc.id);
        assert_eq!((rots.len(), fovs.len()), (n, n), "{name} {}: three key records per key", sc.id);
        let tl = d["timeline"].as_table().unwrap();
        let settle_max = tl["settle_max_s"].as_integer().unwrap() as u32;
        let window = tl["window_s"].as_integer().unwrap() as u32;
        let last_ms = coords.last().unwrap().at_ms;
        assert!(u64::from(last_ms) >= path_cover_ms(settle_max, window), "{name} {}: path covers settle + window", sc.id);
        assert_eq!(c.scenes[pos].window_s, window, "{name} {}: window summary", sc.id);
    }
}

/// Exact record comparison ignoring the scene index and optionally the clock cells.
fn eq_rec(m: &Manifest, a: &Record, b: &Record, ignore_clock: bool) -> bool {
    let (aa, ab) = (act(m, a), act(m, b));
    if aa != ab || a.index != b.index || a.budget != b.budget || a.kind != b.kind || a.every_frames != b.every_frames || a.native_id != b.native_id || a.at_frame != b.at_frame || a.at_ms != b.at_ms {
        return false;
    }
    if ignore_clock && aa == "clock" {
        a.cells.len() == b.cells.len() && a.cells[2..] == b.cells[2..]
    } else {
        a.cells == b.cells
    }
}

fn scene_clone_matches(m: &Manifest, a: &Compiled, aid: &str, b: &Compiled, bid: &str, ignore_clock: bool) -> bool {
    let ra = scene_recs(a, scene_pos(a, aid));
    let rb = scene_recs(b, scene_pos(b, bid));
    ra.len() == rb.len() && ra.iter().zip(&rb).all(|(x, y)| eq_rec(m, x, y, ignore_clock))
}

#[test]
fn slate_sky_packs_scenes_clones_and_telephoto() {
    let m = manifest::builtin();
    let v01 = ok("v01", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v02 = ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let coast = ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let exp1 = ok("v02-exp-night-city-pan-1", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let exp3 = ok("v02-exp-night-city-pan-3", ProbeStep::V01, FxMode::Off, SpawnMode::Off);

    let day = ok(SKY_DAY, ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let night = ok(SKY_NIGHT, ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    assert_eq!(day.scenes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["sanity-spin", "city-pan-1", "city-pan-3", "city-telephoto"]);
    assert_eq!(night.scenes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["sanity-spin", "night-pan-1", "night-pan-3", "night-city-telephoto"]);
    for c in [&day, &night] {
        assert_eq!(c.scenes.iter().filter(|s| s.unscored).map(|s| s.position).collect::<Vec<_>>(), [0], "only the sanity-spin is unscored");
        assert_eq!((c.fx_scene, c.spawn_scene), (None, None), "probe pack has no fx/spawn scene");
        check_path_coverage(m, c, if c.pack_id == SKY_DAY { SKY_DAY } else { SKY_NIGHT });
    }

    // Cloned pan scenes match their sources (day from v01; night from the pack-lab night clones).
    assert!(scene_clone_matches(m, &day, "city-pan-1", &v01, "city-traffic", false), "day city-pan-1 vs v01 city-traffic");
    assert!(scene_clone_matches(m, &day, "city-pan-3", &v01, "city-heavy", false), "day city-pan-3 vs v01 city-heavy");
    assert!(scene_clone_matches(m, &night, "night-pan-1", &exp1, "city-pan", false), "night night-pan-1 vs exp night city pan 1");
    assert!(scene_clone_matches(m, &night, "night-pan-3", &exp3, "city-pan-heavy", false), "night night-pan-3 vs exp night city pan 3");
    assert!(scene_clone_matches(m, &day, "sanity-spin", &v02, "sanity-spin", false), "day sanity-spin vs v02");
    assert!(scene_clone_matches(m, &night, "sanity-spin", &coast, "sanity-spin", false), "night sanity-spin vs v02-night-coast");

    // Day and night twins differ only in the clock pin.
    for (a, b) in [("sanity-spin", "sanity-spin"), ("city-pan-1", "night-pan-1"), ("city-pan-3", "night-pan-3"), ("city-telephoto", "night-city-telephoto")] {
        assert!(scene_clone_matches(m, &day, a, &night, b, true), "sky day/night twin {a}");
        assert!(scene_clone_matches(m, &night, b, &day, a, true), "sky night/day twin {b}");
    }
    assert_ne!(day.pack_sha256, night.pack_sha256, "sky twins have distinct hashes");

    // D2: no two scored scenes share both anchor and camera path.
    for name in [SKY_DAY, SKY_NIGHT] {
        let doc = pack_doc(name);
        let mut seen: Vec<(String, String)> = Vec::new();
        for sc in doc["scene"].as_array().unwrap() {
            let tags: Vec<&str> = sc["tags"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            if tags.contains(&"unscored") {
                continue;
            }
            let pair = (sc["anchor"].as_str().unwrap().to_string(), sc["camera"]["path"].as_str().unwrap().to_string());
            assert!(!seen.contains(&pair), "{name}: duplicate scored anchor+path");
            seen.push(pair);
        }
        assert_eq!(seen.len(), 3, "{name}: three scored scenes");
    }

    // Telephoto FOV sweep path: fixed pose matching pan-city, pitch -6, yaw centred, FOV 60 -> 20 -> 60 over 120 s.
    for (c, scene, pan_scene) in [(&day, "city-telephoto", "city-pan-1"), (&night, "night-city-telephoto", "night-pan-1")] {
        let name = c.pack_id.as_str();
        let pos = scene_pos(c, scene);
        let ppos = scene_pos(c, pan_scene);
        let fovs: Vec<(u32, f32)> = path_keys_of(m, c, pos, "cam_fov").iter().map(|r| (r.at_ms, f32_of(r.cells[1]))).collect();
        assert_eq!(fovs, vec![(0, 60.0), (60000, 20.0), (120000, 60.0)], "{name}: telephoto FOV keys");
        let coords = path_keys_of(m, c, pos, "cam_coord");
        let rots = path_keys_of(m, c, pos, "cam_rot");
        assert_eq!((coords.len(), rots.len()), (3, 3), "{name}: telephoto keys");
        let pcoords = path_keys_of(m, c, ppos, "cam_coord");
        let prots = path_keys_of(m, c, ppos, "cam_rot");
        let pan_pos = cam_pos(pcoords[0]);
        for r in &coords {
            assert_eq!(cam_pos(r), pan_pos, "{name}: telephoto camera pose matches pan-city");
            assert_eq!(r.cells[4], 0, "{name}: linear knot cell zero");
        }
        let pan_pitch = cam_rot_deg(prots[0]).0;
        let pan_yaws: Vec<f64> = prots.iter().map(|r| cam_rot_deg(r).2).collect();
        let yaw_center = (pan_yaws.iter().copied().fold(f64::MIN, f64::max) + pan_yaws.iter().copied().fold(f64::MAX, f64::min)) / 2.0;
        let rot = cam_rot_deg(rots[0]);
        for r in &rots {
            let d = cam_rot_deg(r);
            assert!((d.0 - pan_pitch).abs() < 0.001 && d.1.abs() < 0.001 && (d.2 - yaw_center).abs() < 0.001, "{name}: telephoto rotation matches pan pose");
        }
        assert!((rot.0 + 6.0).abs() < 0.01, "{name}: telephoto pitch -6 deg");
        assert_eq!(c.scenes[pos as usize].window_s, 60, "{name}: telephoto window");
        let tdoc = pack_doc(name);
        let timeline = scene_doc(&tdoc, scene)["timeline"].as_table().unwrap();
        assert_eq!((timeline["settle_min_s"].as_integer().unwrap(), timeline["settle_max_s"].as_integer().unwrap()), (30, 45), "{name}: telephoto settle");
    }
}

/// The copied path files are byte-identical to their sources and every anchor
/// matches its source values.
#[test]
fn slate_copied_assets_are_verbatim() {
    let copied: [(&str, &str, &str); 10] = [
        (SKY_DAY, "paths/pan-city.toml", "v01/paths/pan-city.toml"),
        (SKY_DAY, "paths/pan-city-r1.toml", "v01/paths/pan-city-r1.toml"),
        (SKY_DAY, "paths/pan-vista.toml", "v02/paths/pan-vista.toml"),
        (SKY_NIGHT, "paths/pan-city.toml", "v01/paths/pan-city.toml"),
        (SKY_NIGHT, "paths/pan-city-r1.toml", "v01/paths/pan-city-r1.toml"),
        (SKY_NIGHT, "paths/pan-vista.toml", "v02-night-coast/paths/pan-vista.toml"),
        (FX_NIGHT_NOWALK, "anchors.toml", "v02-combat/anchors.toml"),
        (FX_DAY_NOWALK, "anchors.toml", "v02-combat/anchors.toml"),
        (FX_COMBAT_CAM, "anchors.toml", "v02-combat/anchors.toml"),
        (FX_NIGHT_FLAT, "anchors.toml", "v01-fx/anchors.toml"),
    ];
    for (new_pack, rel, src_rel) in copied {
        let a = std::fs::read(pack_dir(new_pack).join(rel)).unwrap();
        let b = std::fs::read(packs_dir().join(src_rel)).unwrap();
        assert_eq!(a, b, "{new_pack}/{rel} differs from {src_rel}");
    }
    assert_eq!(
        std::fs::read(pack_dir(FX_NIGHT_FLAT).join("paths/cam-fx.toml")).unwrap(),
        std::fs::read(packs_dir().join("v01-fx/paths/cam-fx.toml")).unwrap(),
        "night flat camera path is the v01-fx wide camera verbatim"
    );

    // Anchors in the sky packs are a subset of v01's anchors with identical values; flat is v01-fx verbatim.
    let v01a = anchors_map(&packs_dir().join("v01/anchors.toml"));
    let v01fxa = anchors_map(&packs_dir().join("v01-fx/anchors.toml"));
    for pack in [SKY_DAY, SKY_NIGHT] {
        let new_a = anchors_map(&pack_dir(pack).join("anchors.toml"));
        assert_eq!(new_a.len(), 3, "{pack}: three anchors");
        for (id, val) in &new_a {
            assert_eq!(v01a.get(id), Some(val), "{pack}: anchor {id} not verbatim from v01");
        }
    }
    let flat_a = anchors_map(&pack_dir(FX_NIGHT_FLAT).join("anchors.toml"));
    assert_eq!(flat_a, v01fxa, "flat anchors match v01-fx");
}

fn fx_actions_of_interest(m: &Manifest, c: &Compiled, pos: u16) -> Vec<String> {
    scene_recs(c, pos)
        .iter()
        .filter_map(|r| {
            let a = act(m, r);
            matches!(a, "explosion" | "fire" | "gunfire" | "spawn_vehicle").then(|| a.to_string())
        })
        .collect()
}

#[test]
fn slate_fx_packs_opt_in_modes_and_source_shapes() {
    let m = manifest::builtin();
    let night_src = ok("v02-night-fx", ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    let day_src = ok("v02-combat", ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    let flat_src = ok("v01-fx", ProbeStep::VsFx, FxMode::On, SpawnMode::Off);

    // Mode enforcement: fx packs need --fx; combat packs need vs-combat + --spawn; flat needs vs-fx.
    for s in PACKS.iter().filter(|s| s.fx_pack) {
        let files = files(s.name);
        assert!(compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step: s.step }, FxMode::Off, s.spawn).is_err(), "{}: needs --fx", s.name);
        assert!(compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::Off, FxMode::On, s.spawn).is_err(), "{}: needs a probe step", s.name);
    }
    for name in [FX_NIGHT_NOWALK, FX_DAY_NOWALK, FX_COMBAT_CAM] {
        assert!(build(name, ProbeStep::VsCombat, FxMode::On, SpawnMode::Off).is_err(), "{name}: needs --spawn");
        assert!(build(name, ProbeStep::VsFx, FxMode::On, SpawnMode::On).is_err(), "{name}: vs-combat only");
        assert!(build(name, ProbeStep::V01, FxMode::On, SpawnMode::On).is_err(), "{name}: vs-combat only");
    }
    assert!(build(FX_NIGHT_FLAT, ProbeStep::VsFx, FxMode::On, SpawnMode::On).is_err(), "flat: no spawn");
    assert!(build(FX_NIGHT_FLAT, ProbeStep::VsCombat, FxMode::On, SpawnMode::Off).is_err(), "flat: vs-fx only");
    assert!(build(FX_NIGHT_FLAT, ProbeStep::V01, FxMode::On, SpawnMode::Off).is_err(), "flat: vs-fx only");

    // The nowalk combat packs are the source combat records minus the walk records.
    let night = ok(FX_NIGHT_NOWALK, ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    let day = ok(FX_DAY_NOWALK, ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    for (c, src, name) in [(&night, &night_src, FX_NIGHT_NOWALK), (&day, &day_src, FX_DAY_NOWALK)] {
        assert_eq!((c.fx_scene, c.spawn_scene), (Some(0), Some(0)), "{name}: fx + spawn scene");
        assert_eq!(count_act(m, src, 0, "walk"), 4, "{name}: source has four walk legs");
        assert_eq!(count_act(m, c, 0, "walk"), 0, "{name}: no walk records");
        let want: Vec<Record> = scene_recs(src, 0).into_iter().filter(|r| act(m, r) != "walk").cloned().collect();
        let got: Vec<Record> = scene_recs(c, 0).into_iter().cloned().collect();
        assert_eq!(got, want, "{name}: source combat records minus walk");
        assert_eq!(count_act(m, c, 0, "explosion"), 12, "{name}: 12 explosions");
        assert_eq!(count_act(m, c, 0, "fire"), 2, "{name}: 2 fires");
        assert_eq!(count_act(m, c, 0, "gunfire"), 30, "{name}: 30 shots");
        assert_eq!(count_act(m, c, 0, "spawn_vehicle"), 3, "{name}: 3 spawned cars");
        let times: Vec<u32> = scene_recs(c, 0).iter().filter(|r| act(m, r) == "explosion").map(|r| r.at_ms).collect();
        assert_eq!(times, vec![2000, 5000, 8000, 11000, 14000, 17000, 20000, 23000, 26000, 29000, 32000, 35000], "{name}: explosion times");
    }

    // Elevated-camera combat pack: same combat effects as night no-walk, plus a fixed 2-key c2lite path.
    let cam = ok(FX_COMBAT_CAM, ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    assert_eq!((cam.fx_scene, cam.spawn_scene), (Some(0), Some(0)), "combat-cam: fx + spawn scene");
    assert_eq!(count_act(m, &cam, 0, "walk"), 0, "combat-cam: no walk records");
    assert_eq!(fx_actions_of_interest(m, &cam, 0), fx_actions_of_interest(m, &night, 0), "combat-cam: same explosion/fire/gunfire/spawn records as night nowalk");
    let fx_times = |c: &Compiled| -> Vec<(String, u32, Option<u64>)> {
        scene_recs(c, 0)
            .iter()
            .filter(|r| matches!(act(m, r), "explosion" | "fire" | "gunfire" | "spawn_vehicle"))
            .map(|r| (act(m, r).to_string(), r.at_ms, r.cells.get(5).copied()))
            .collect()
    };
    assert_eq!(fx_times(&cam), fx_times(&night), "combat-cam: fx timing/tag cells match night nowalk");
    let pos = scene_pos(&cam, "combat");
    let coords = path_keys_of(m, &cam, pos, "cam_coord");
    let rots = path_keys_of(m, &cam, pos, "cam_rot");
    let fovs = path_keys_of(m, &cam, pos, "cam_fov");
    assert_eq!((coords.len(), rots.len(), fovs.len()), (2, 2, 2), "combat-cam: two fixed keys");
    assert_eq!(cam_pos(coords[0]), cam_pos(coords[1]), "combat-cam: fixed pose");
    assert_eq!(cam_rot_deg(rots[0]), cam_rot_deg(rots[1]), "combat-cam: fixed rotation");
    assert!(u64::from(coords[1].at_ms) >= path_cover_ms(30, 45), "combat-cam: path covers settle + Director window");
    let fov = f32_of(fovs[0].cells[1]);
    assert!((55.0..=60.0).contains(&fov), "combat-cam: FOV 55..60, got {fov}");

    // Flat night pack: wide static camera, fire + 8 explosions matching the v01-fx fx-port block at 22:00.
    let flat = ok(FX_NIGHT_FLAT, ProbeStep::VsFx, FxMode::On, SpawnMode::Off);
    assert_eq!((flat.fx_scene, flat.spawn_scene), (Some(0), None), "flat: fx scene only");
    assert_eq!(count_act(m, &flat, 0, "walk"), 0, "flat: no walk");
    assert_eq!(count_act(m, &flat, 0, "gunfire"), 0, "flat: no gunfire");
    assert_eq!(count_act(m, &flat, 0, "fire"), 1, "flat: one fire");
    assert_eq!(count_act(m, &flat, 0, "spawn_vehicle"), 0, "flat: no spawns");
    let src_pos = scene_pos(&flat_src, "fx-port");
    let rs = scene_recs(&flat, 0);
    let flat_ex: Vec<&Record> = scene_recs(&flat, 0).into_iter().filter(|r| matches!(act(m, r), "explosion" | "fire")).collect();
    let src_ex: Vec<&Record> = scene_recs(&flat_src, src_pos).into_iter().filter(|r| matches!(act(m, r), "explosion" | "fire")).collect();
    assert_eq!(flat_ex.len(), src_ex.len(), "flat: explosion/fire record count matches v01-fx fx-port");
    for (a, b) in flat_ex.iter().zip(&src_ex) {
        assert!(eq_rec(m, a, b, false), "flat: explosion/fire record matches v01-fx fx-port");
    }
    let times: Vec<u32> = rs.iter().filter(|r| act(m, r) == "explosion").map(|r| r.at_ms).collect();
    assert_eq!(times, vec![3000, 8000, 13000, 18000, 23000, 28000, 33000, 38000], "flat: explosion times");
    let fire_times: Vec<u32> = rs.iter().filter(|r| act(m, r) == "fire").map(|r| r.at_ms).collect();
    assert_eq!(fire_times, vec![3000], "flat: fire at start_s");
    // Static camera: one action pose, no path records.
    assert_eq!(rs.iter().filter(|r| r.kind == plan::KIND_PATH_KEY || r.kind == plan::KIND_PATH_HEADER).count(), 0, "flat: static camera has no path records");
    for action in ["cam_coord", "cam_rot", "cam_fov"] {
        assert_eq!(rs.iter().filter(|r| r.kind == plan::KIND_ACTION && act(m, r) == action).count(), 1, "flat: static camera {action}");
    }
    let doc = pack_doc(FX_NIGHT_FLAT);
    let fx = scene_doc(&doc, "fx-port")["fx"].as_table().unwrap();
    assert!(fx.get("close").is_none() && fx.get("combat").is_none(), "flat: non-close, non-combat fx block");
    assert_eq!(enum_name(m, "explosion_tag", rs.iter().find(|r| act(m, r) == "explosion").unwrap().cells[2]), "grenade", "flat: first explosion tag");
    assert_eq!(rs.iter().find(|r| act(m, r) == "explosion").unwrap().cells[2], 0, "flat: explosion tag index 0");
}

/// Combat and flat geometry derived from anchors and the emitted camera path:
/// every fx point inside the combat ring, camera keys clear of the fight, the
/// elevated camera behind/above the carrier pointed at the look anchor, and the
/// wide flat camera seeing every point from far outside the blast radius.
#[test]
fn slate_fx_geometry_without_coordinates() {
    let m = manifest::builtin();
    let doc_anchors = |name: &str| anchors_pos(name);
    let c = ok(FX_COMBAT_CAM, ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    let pos = scene_pos(&c, "combat");
    let coords = path_keys_of(m, &c, pos, "cam_coord");
    let rots = path_keys_of(m, &c, pos, "cam_rot");
    let fovs = path_keys_of(m, &c, pos, "cam_fov");
    assert_eq!(f32_of(fovs[0].cells[1]), f32_of(fovs[1].cells[1]), "combat-cam: fixed FOV");
    let cam_key = |i: usize| -> [f64; 3] {
        let p = cam_pos(coords[i]);
        [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
    };
    let rot = cam_rot_deg(rots[0]);
    let (pitch, yaw) = (rot.0, rot.2);

    for (pack, mode) in [(FX_NIGHT_NOWALK, "shoulder"), (FX_DAY_NOWALK, "shoulder"), (FX_COMBAT_CAM, "c2lite")] {
        let cur = ok(pack, ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
        let anchors = doc_anchors(pack);
        let doc = pack_doc(pack);
        let sc = scene_doc(&doc, "combat");
        let carrier = anchors["fx-near-c"];
        let look = anchors["look"];
        let fx = sc["fx"].as_table().unwrap();
        let names = |key: &str| -> Vec<String> { fx.get(key).and_then(|v| v.as_array()).map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default() };
        let points = names("points");
        let fires = names("fire_points");
        let froms = names("shot_from");
        let tos = names("shot_to");
        let vehicles: Vec<String> = sc["events"].as_array().unwrap().iter().map(|e| e["at"].as_str().unwrap().to_string()).collect();
        assert_eq!(points.len(), 11, "{pack}: 11 explosion points");
        assert_eq!(fires.len(), 2, "{pack}: 2 fire points");
        assert_eq!(vehicles.len(), 3, "{pack}: 3 vehicles");
        for name in points.iter().chain(&fires).chain(&vehicles) {
            let p = anchors[name];
            let d = dist(p, carrier);
            assert!((8.0..=25.0).contains(&d), "{pack}: combat point {name} is {d:.2} m from the carrier (8..=25)");
        }
        for name in &froms {
            let d = dist(anchors[name], carrier);
            assert!((8.0..=40.0).contains(&d), "{pack}: shot origin {name} is {d:.2} m from the carrier (8..=40)");
        }
        for name in &tos {
            let d = dist(anchors[name], carrier);
            assert!((4.0..=40.0).contains(&d), "{pack}: shot target {name} is {d:.2} m from the walk (4..=40)");
        }
        // Shoulder look anchor 8..=40 m from the carrier; no c2lite keys.
        let look_d = dist(look, carrier);
        assert!((8.0..=40.0).contains(&look_d), "{pack}: shoulder look anchor is {look_d:.2} m from the carrier");
        assert_eq!(sc["camera"]["type"].as_str(), Some(mode), "{pack}: camera type");
        if mode == "shoulder" {
            assert_eq!(sc["camera"]["rig"].as_str(), Some("close-left"), "{pack}: shoulder rig");
            assert_eq!(sc["camera"]["look_at"].as_str(), Some("look"), "{pack}: shoulder look_at");
            assert!(!cur.records.iter().any(|r| r.kind == plan::KIND_PATH_KEY), "{pack}: no c2lite keys");
        } else {
            assert!(cur.records.iter().any(|r| r.kind == plan::KIND_PATH_HEADER), "{pack}: c2lite path header");
        }
    }

    // Elevated c2lite combat camera geometry against the night nowalk anchors.
    let anchors = doc_anchors(FX_NIGHT_NOWALK);
    let carrier = anchors["fx-near-c"];
    let look = anchors["look"];
    let doc = pack_doc(FX_COMBAT_CAM);
    let sc = scene_doc(&doc, "combat");
    let fx = sc["fx"].as_table().unwrap();
    let arr = |key: &str| -> Vec<String> { fx[key].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() };
    let mut all_pts: Vec<[f64; 3]> = Vec::new();
    for key in ["points", "fire_points", "shot_from", "shot_to"] {
        for n in arr(key) {
            all_pts.push(anchors[&n]);
        }
    }
    for e in sc["events"].as_array().unwrap() {
        all_pts.push(anchors[e["at"].as_str().unwrap()]);
    }
    let fight_pts = all_pts.len();
    all_pts.push(carrier);
    let ck = cam_key(0);
    let hd = ((ck[0] - carrier[0]).powi(2) + (ck[1] - carrier[1]).powi(2)).sqrt();
    assert!((hd - 6.0).abs() < 0.05, "combat-cam: camera horizontal offset from carrier is {hd:.2} m (6)");
    assert!(((ck[2] - carrier[2]) - 7.0).abs() < 0.01, "combat-cam: camera height above carrier ground is {:.2} m (7)", ck[2] - carrier[2]);
    assert!((pitch + 13.0).abs() < 0.2, "combat-cam: pitch is {pitch:.2} deg (-13)");
    // Behind the carrier along the look direction.
    let (vx, vy) = (look[0] - carrier[0], look[1] - carrier[1]);
    let vl = (vx * vx + vy * vy).sqrt();
    let behind = ((ck[0] - carrier[0]) * vx + (ck[1] - carrier[1]) * vy) / vl;
    assert!((behind + 6.0).abs() < 0.05, "combat-cam: camera is {behind:.2} m along the look axis (behind: -6)");
    // Direction and pitch to the look anchor match the key rotation (yaw convention: forward = (-sin yaw, cos yaw)).
    let (lx, ly, lz) = (look[0] - ck[0], look[1] - ck[1], look[2] - ck[2]);
    let lh = (lx * lx + ly * ly).sqrt();
    let fx_dir = -yaw.to_radians().sin();
    let fy_dir = yaw.to_radians().cos();
    let dot = (lx * fx_dir + ly * fy_dir) / lh;
    assert!(dot > 0.9995, "combat-cam: yaw points at the look anchor (dot {dot:.4})");
    let aim_pitch = lz.atan2(lh).to_degrees();
    assert!((pitch - aim_pitch).abs() < 0.2, "combat-cam: pitch aims at the look anchor ({pitch:.2} vs {aim_pitch:.2})");
    // Every camera key stays far off every fx/fire/shot/vehicle point and the carrier (2.5 m combat minimum).
    for i in 0..coords.len() {
        let key = cam_key(i);
        let min = all_pts.iter().map(|p| dist(key, *p)).fold(f64::INFINITY, f64::min);
        let min_fight = all_pts[..fight_pts].iter().map(|p| dist(key, *p)).fold(f64::INFINITY, f64::min);
        assert!(min >= 2.5, "combat-cam: key {i} nearest point is {min:.2} m (>= 2.5)");
        assert!(min_fight > 20.0, "combat-cam: key {i} sees the fight from over 20 m (nearest {min_fight:.2} m)");
    }

    // Flat pack: wide static camera far outside the ring, all event points in front of it.
    let flat = ok(FX_NIGHT_FLAT, ProbeStep::VsFx, FxMode::On, SpawnMode::Off);
    let fparse = doc_anchors(FX_NIGHT_FLAT);
    let fdoc = pack_doc(FX_NIGHT_FLAT);
    let fsc = scene_doc(&fdoc, "fx-port");
    let fcarrier = fparse[fsc["anchor"].as_str().unwrap()];
    let ffx = fsc["fx"].as_table().unwrap();
    let mut fpts: Vec<([f64; 3], &str)> = Vec::new();
    for key in ["points", "fire_points"] {
        for v in ffx[key].as_array().unwrap() {
            let n = v.as_str().unwrap();
            fpts.push((fparse[n], n));
        }
    }
    let frs = scene_recs(&flat, 0);
    let cre = frs.iter().find(|r| r.kind == plan::KIND_ACTION && act(m, r) == "cam_coord").unwrap();
    let rre = frs.iter().find(|r| r.kind == plan::KIND_ACTION && act(m, r) == "cam_rot").unwrap();
    let fre = frs.iter().find(|r| r.kind == plan::KIND_ACTION && act(m, r) == "cam_fov").unwrap();
    let p = cam_pos(cre);
    let fcam = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
    let frot = cam_rot_deg(rre);
    assert!((frot.0 + 12.0).abs() < 0.01, "flat: pitch -12 deg");
    assert_eq!(f32_of(fre.cells[1]), 60.0, "flat: FOV 60");
    assert!(fcam[2] - fcarrier[2] >= 13.0, "flat: camera is raised ({:.2} m above carrier ground)", fcam[2] - fcarrier[2]);
    let (fdir_x, fdir_y) = (-frot.2.to_radians().sin(), frot.2.to_radians().cos());
    for (pt, name) in &fpts {
        let d_cam = dist(*pt, fcam);
        let d_car = dist(*pt, fcarrier);
        assert!(d_car >= 30.0, "flat: point {name} is {d_car:.2} m from the carrier (>= 30)");
        assert!(d_cam >= 40.0, "flat: point {name} is {d_cam:.2} m from the camera (>= 40)");
        assert!(d_car > 60.0, "flat: point {name} is {d_car:.2} m from the player (no pushback)");
        // In front of the camera and within a 30 deg half-angle horizontally / vertically.
        let (dx, dy, dz) = (pt[0] - fcam[0], pt[1] - fcam[1], pt[2] - fcam[2]);
        let fwd = dx * fdir_x + dy * fdir_y;
        assert!(fwd > 0.0, "flat: point {name} is in front of the camera");
        let right = dx * fdir_y - dy * fdir_x;
        let hor = right.atan2(fwd).to_degrees().abs();
        let elev = dz.atan2((dx * dx + dy * dy).sqrt()).to_degrees();
        let rel_pitch = (elev - frot.0).abs();
        assert!(hor < 30.0, "flat: point {name} horizontal angle {hor:.1} deg inside FOV 60");
        assert!(rel_pitch < 30.0, "flat: point {name} vertical angle {rel_pitch:.1} deg inside FOV 60");
    }
    // Path coverage for every sky/c2lite scene is checked again on the elevated combat camera.
    assert!(coords[0].at_ms == 0 && u64::from(coords[1].at_ms) >= path_cover_ms(30, 45), "combat-cam: key times");
}
