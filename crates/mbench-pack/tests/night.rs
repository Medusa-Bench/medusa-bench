// SPDX-License-Identifier: GPL-3.0-or-later
//! Night-time packs (`v02-night-*`): each compiles under its own probe step and
//! pins 22:00 clear with wanted 0. Four are clones of their source scenes (only the
//! clock pin changes); `v02-night-city-drive` 0.2.0 is a reworked night variant
//! (same anchors/spawn/timeline, own 96-point route at 17 m/s).

use mbench_pack::manifest;
use mbench_pack::pack::{compile_modes, Compiled, FxMode, ProbeMode, ProbeStep, SpawnMode};
use mbench_pack::{fsio, vocab};
use std::path::PathBuf;

fn pack_dir(name: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs", name].iter().collect()
}

fn build(name: &str, step: ProbeStep, fx: FxMode, spawn: SpawnMode) -> Result<Compiled, mbench_pack::PackErr> {
    let files = fsio::load_dir(&pack_dir(name)).unwrap();
    compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step }, fx, spawn)
}

fn ok(name: &str, step: ProbeStep, fx: FxMode, spawn: SpawnMode) -> Compiled {
    build(name, step, fx, spawn).unwrap_or_else(|e| panic!("{name}: {:?} {}", e.code, e.detail))
}

fn text(name: &str) -> String {
    std::fs::read_to_string(pack_dir(name).join("pack.toml")).unwrap()
}

const NIGHTS: [(&str, ProbeStep, FxMode, SpawnMode, u16, &str); 5] = [
    ("v02-night-city-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On, 1, "0.2.0"),
    ("v02-night-highway-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On, 1, "0.1.0"),
    ("v02-night-flight", ProbeStep::V01, FxMode::Off, SpawnMode::Off, 3, "0.1.0"),
    ("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off, 2, "0.1.0"),
    ("v02-night-fx", ProbeStep::VsCombat, FxMode::On, SpawnMode::On, 1, "0.1.0"),
];

#[test]
fn night_packs_compile_with_2200_clear_pins() {
    for (name, step, fx, spawn, scenes, version) in NIGHTS {
        let c = ok(name, step, fx, spawn);
        assert_eq!(c.pack_id, name);
        assert_eq!(c.version, version, "{name}: version");
        assert_eq!(c.scenes.len(), usize::from(scenes), "{name}: scenes");
        let t = text(name);
        let blocks: Vec<&str> = t.split("[[scene]]").skip(1).collect();
        assert_eq!(blocks.len(), usize::from(scenes), "{name}: scene blocks");
        for (i, b) in blocks.iter().enumerate() {
            assert!(b.contains("time = \"22:00\""), "{name} scene {i}: night pin");
            assert!(b.contains("weather = \"clear\""), "{name} scene {i}: clear");
            assert!(b.contains("wanted_max = 0"), "{name} scene {i}: wanted 0");
            assert!(b.contains("\"night\""), "{name} scene {i}: night tag");
        }
    }
}

#[test]
fn night_packs_match_their_source_shapes() {
    // City drive: one scene with the same spawn position and timeline as v02-drive-city, but its own
    // reworked route (96 points at 20 m, 17 m/s): 3 more drive_point records than the day clone's 93.
    let n = ok("v02-night-city-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    let s = ok("v02-drive-city", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert_eq!((n.spawn_scene, n.scenes.len()), (s.spawn_scene, 1));
    assert_eq!(n.scenes[0].id, s.scenes[0].id);
    assert_eq!((n.scenes[0].duration_s, n.scenes[0].window_s), (s.scenes[0].duration_s, 90));
    assert_eq!(n.scenes[0].records, s.scenes[0].records + 3);
    assert_eq!(n.records.len(), s.records.len() + 3);
    assert!(n.scenes[0].route_sha256.is_some());
    assert_ne!(n.scenes[0].route_sha256, s.scenes[0].route_sha256);
    assert_ne!(n.scenes[0].candidates_sha256, s.scenes[0].candidates_sha256);
    assert_ne!(n.pack_sha256, s.pack_sha256);
    // Anchors, spawn, camera and timeline records are still the day scene's: only
    // the clock pin and the route points differ.
    let varies = |r: &mbench_pack::plan::Record| {
        matches!(manifest::builtin().exec(r.index as usize).unwrap().action.as_str(), "drive_point" | "clock")
    };
    let fixed = |c: &Compiled| c.records.iter().filter(|r| !varies(r)).cloned().collect::<Vec<_>>();
    assert_eq!(fixed(&n), fixed(&s), "night city drive: non-route records must match v02-drive-city");

    // Highway drive: main and fallback routes as v02-drive.
    let n = ok("v02-night-highway-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    let s = ok("v02-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert_eq!(
        (n.records.len(), n.spawn_scene, n.scenes[0].route_sha256, n.scenes[0].candidates_sha256.clone()),
        (s.records.len(), s.spawn_scene, s.scenes[0].route_sha256, s.scenes[0].candidates_sha256.clone())
    );
    assert_eq!(n.scenes[0].window_s, 60);
    assert_ne!(n.pack_sha256, s.pack_sha256);

    // Flights: the first three v02 scenes (sanity-spin, flight-hwy, flight-city-entry) with the same records.
    let n = ok("v02-night-flight", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let s = ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    for i in 0..n.scenes.len() {
        assert_eq!(
            (n.scenes[i].id.as_str(), n.scenes[i].class, n.scenes[i].duration_s, n.scenes[i].window_s, n.scenes[i].records),
            (s.scenes[i].id.as_str(), s.scenes[i].class, s.scenes[i].duration_s, s.scenes[i].window_s, s.scenes[i].records),
            "flight scene {i}"
        );
    }
    assert_eq!(n.scenes.iter().filter(|x| x.unscored).map(|x| x.position).collect::<Vec<_>>(), [0]);
    assert_ne!(n.pack_sha256, s.pack_sha256);

    // Coast: the unscored sanity spin from v02, then town-dolly from v01.
    let n = ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v02 = ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v01 = ok("v01", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let town = v01.scenes.iter().find(|x| x.id == "town-dolly").unwrap();
    assert_eq!(n.scenes[0].id, "sanity-spin");
    assert_eq!(n.scenes[0].records, v02.scenes[0].records);
    assert_eq!(n.scenes[1].id, "town-dolly");
    assert_eq!(
        (n.scenes[1].class, n.scenes[1].duration_s, n.scenes[1].window_s, n.scenes[1].records),
        (town.class, town.duration_s, town.window_s, town.records)
    );
    assert_eq!(n.scenes.iter().filter(|x| x.unscored).map(|x| x.position).collect::<Vec<_>>(), [0]);
    assert_ne!(n.pack_sha256, v01.pack_sha256);
    assert_ne!(n.pack_sha256, v02.pack_sha256);

    // Night fx: the whole v02-combat scene (fx + spawn at position 0) with the same records.
    let n = ok("v02-night-fx", ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    let s = ok("v02-combat", ProbeStep::VsCombat, FxMode::On, SpawnMode::On);
    assert_eq!((n.records.len(), n.fx_scene, n.spawn_scene), (s.records.len(), s.fx_scene, s.spawn_scene));
    assert_eq!((n.fx_scene, n.spawn_scene), (Some(0), Some(0)));
    assert_ne!(n.pack_sha256, s.pack_sha256);

    // Five distinct night pack hashes.
    let mut hashes: Vec<_> = NIGHTS.iter().map(|&(name, step, fx, spawn, _, _)| ok(name, step, fx, spawn).pack_sha256).collect();
    hashes.sort_unstable();
    hashes.dedup();
    assert_eq!(hashes.len(), NIGHTS.len());
}

/// The 0.2.0 night city drive rework: 96 waypoints (20 m apart, 1.9 km, the
/// drive-point cap), 17 m/s, start on the spawn lane, and gentler heading steps.
/// Coordinates stay in this test; never print them.
#[test]
fn night_city_drive_route_rework() {
    let dir = pack_dir("v02-night-city-drive");
    let route: toml::Table = toml::from_str(&std::fs::read_to_string(dir.join("paths/city-downtown.toml")).unwrap()).unwrap();
    assert_eq!(route["kind"].as_str(), Some("route"));
    assert_eq!(route["bucket"].as_str(), Some("all"));
    assert_eq!(route["repeat"].as_integer(), Some(1));
    let pts: Vec<[f64; 3]> = route["point"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let v = p["pos"].as_array().unwrap();
            assert_eq!(p["speed_mps"].as_float(), Some(17.0));
            [v[0].as_float().unwrap(), v[1].as_float().unwrap(), v[2].as_float().unwrap()]
        })
        .collect();
    assert_eq!(pts.len(), 96);
    let mut lap = 0.0;
    let mut last_h: Option<f64> = None;
    let mut max_step: f64 = 0.0;
    for w in pts.windows(2) {
        let d2 = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        assert!((19.8..=20.2).contains(&d2), "waypoint spacing");
        lap += (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]).hypot(w[0][2] - w[1][2]);
        let h = (w[1][1] - w[0][1]).atan2(w[1][0] - w[0][0]);
        if let Some(prev) = last_h {
            let dh = ((h - prev + std::f64::consts::PI).rem_euclid(2.0 * std::f64::consts::PI) - std::f64::consts::PI).abs();
            max_step = max_step.max(dh.to_degrees());
        }
        last_h = Some(h);
    }
    assert!((1880.0..=1920.0).contains(&lap), "lap length");
    assert!(max_step < 2.6, "heading change per waypoint {max_step:.2} deg too sharp");
    // The route starts on the spawn lane, 15 m ahead of car-c1 along its heading.
    let anchors: toml::Table = toml::from_str(&std::fs::read_to_string(dir.join("anchors.toml")).unwrap()).unwrap();
    let car = anchors["anchor"].as_array().unwrap().iter().find(|a| a["id"].as_str() == Some("car-c1")).unwrap();
    let pos = car["pos"].as_array().unwrap();
    let (cx, cy) = (pos[0].as_float().unwrap(), pos[1].as_float().unwrap());
    let heading = car["heading_deg"].as_float().unwrap().to_radians();
    let (dx, dy) = (pts[0][0] - cx, pts[0][1] - cy);
    assert!((dx.hypot(dy) - 15.0).abs() < 0.1, "route start distance from the spawn anchor");
    // Heading 0 faces +y, counter-clockwise (x = -sin h, y = cos h); wrap the difference.
    let mut dh = ((-dx).atan2(dy) - heading).rem_euclid(2.0 * std::f64::consts::PI);
    if dh > std::f64::consts::PI {
        dh -= 2.0 * std::f64::consts::PI;
    }
    assert!(dh.abs() < 0.01, "route start bearing from the spawn anchor");
}

#[test]
fn night_pack_opt_in_and_probe_modes() {
    // Drives need --spawn; night-fx needs --fx and --spawn; camera packs need a probe step.
    for name in ["v02-night-city-drive", "v02-night-highway-drive"] {
        assert!(build(name, ProbeStep::VsDrive, FxMode::Off, SpawnMode::Off).is_err(), "{name}: --spawn");
    }
    assert!(build("v02-night-fx", ProbeStep::VsCombat, FxMode::Off, SpawnMode::On).is_err(), "night-fx: --fx");
    assert!(build("v02-night-fx", ProbeStep::VsCombat, FxMode::On, SpawnMode::Off).is_err(), "night-fx: --spawn");
    assert!(build("v02-night-fx", ProbeStep::VsFx, FxMode::On, SpawnMode::On).is_err(), "night-fx: vs-combat only");
    for name in ["v02-night-flight", "v02-night-coast"] {
        let files = fsio::load_dir(&pack_dir(name)).unwrap();
        assert!(compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::Off, FxMode::Off, SpawnMode::Off).is_err(), "{name}: needs --probe");
        assert!(build(name, ProbeStep::VsDrive, FxMode::Off, SpawnMode::Off).is_err(), "{name}: v01 only");
    }
}

#[test]
fn r32_night_packs_emit_scene_metadata() {
    use mbench_pack::pack::CrowdBand;
    let night_coast = ok("v02-night-coast", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v02 = ok("v02", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let v01 = ok("v01", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    let spin = night_coast.scenes.iter().find(|s| s.id == "sanity-spin").unwrap();
    let day_spin = v02.scenes.iter().find(|s| s.id == "sanity-spin").unwrap();
    assert_eq!(spin.meta.time_min, Some(22 * 60));
    assert_eq!(spin.meta.population, Some(CrowdBand::Sterile));
    assert_eq!(spin.meta.pair_sha12, day_spin.meta.pair_sha12, "same anchor+path pair as the day sanity spin");
    assert_eq!(day_spin.meta.time_min, Some(12 * 60));
    assert_ne!(spin.meta.pair_sha12, "");
    let town = night_coast.scenes.iter().find(|s| s.id == "town-dolly").unwrap();
    let day_town = v01.scenes.iter().find(|s| s.id == "town-dolly").unwrap();
    assert_eq!(town.meta.pair_sha12, day_town.meta.pair_sha12, "day/night coast pair");
    assert_eq!(town.meta.population, Some(CrowdBand::Sterile));
    let m = town.meta.motion.as_ref().expect("town-dolly has a camera path");
    assert_eq!((m.fov_min_deg, m.fov_max_deg), (50.0, 50.0));
    assert!((m.path_s - 125.0).abs() < 1e-6 && m.window_s == 60, "{m:?}");
    assert_eq!(m.yaw_span_deg, 0.0);
    assert!(m.translation_max_mps > 0.0, "{m:?}");

    // Night flights match their day twins' pairs and bands.
    let night_flight = ok("v02-night-flight", ProbeStep::V01, FxMode::Off, SpawnMode::Off);
    for id in ["flight-hwy", "flight-city-entry"] {
        let n = night_flight.scenes.iter().find(|s| s.id == id).unwrap();
        let d = v02.scenes.iter().find(|s| s.id == id).unwrap();
        assert_eq!(n.meta.pair_sha12, d.meta.pair_sha12, "{id}");
        assert_eq!(n.meta.population, d.meta.population, "{id}");
        assert_eq!(n.meta.time_min, Some(22 * 60));
        assert!(n.meta.motion.is_some(), "{id}: flight path motion metadata");
    }
    assert_eq!(night_flight.scenes.iter().find(|s| s.id == "flight-hwy").unwrap().meta.population, Some(CrowdBand::Populated1));
    assert_eq!(night_flight.scenes.iter().find(|s| s.id == "flight-city-entry").unwrap().meta.population, Some(CrowdBand::Populated3));

    // Drives: route pair hashes match the day twins; no camera path -> no motion metadata.
    let nd = ok("v02-night-city-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    let dd = ok("v02-drive-city", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert_eq!(nd.scenes[0].meta.pair_sha12, dd.scenes[0].meta.pair_sha12);
    assert_eq!(nd.scenes[0].meta.population, Some(CrowdBand::Populated3));
    assert!(nd.scenes[0].meta.motion.is_none());
    let nh = ok("v02-night-highway-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    let dh = ok("v02-drive", ProbeStep::VsDrive, FxMode::Off, SpawnMode::On);
    assert_eq!(nh.scenes[0].meta.pair_sha12, dh.scenes[0].meta.pair_sha12);
    assert_eq!(nh.scenes[0].meta.population, Some(CrowdBand::Populated1));
    assert!(nh.scenes[0].meta.motion.is_none());
}
