// SPDX-License-Identifier: GPL-3.0-or-later
//! N5: the shipped v0.1 packs (`packs/v01`, `packs/v01-quick`, `packs/v01-fx`)
//! compile under their probe step, fit a 60 minute wall budget in the worst
//! case, and the anchor scene opens and closes the run.

use mbench_pack::manifest;
use mbench_pack::pack::{compile_fx, FxMode, ProbeMode, ProbeStep};
use mbench_pack::{fsio, vocab};
use std::path::PathBuf;

fn build(name: &str, step: ProbeStep, fx: FxMode) -> mbench_pack::pack::Compiled {
    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs", name].iter().collect();
    let files = fsio::load_dir(&dir).unwrap();
    compile_fx(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step }, fx).unwrap()
}

fn check(name: &str, step: ProbeStep, fx: FxMode, positions: usize, records: usize) {
    let c = build(name, step, fx);
    assert_eq!(c.pack_id, name);
    assert_eq!(c.scenes.len(), positions, "{name} positions");
    assert_eq!(c.records.len(), records, "{name} records");
    assert!(c.worst_run_ms <= 60 * 60_000, "{name} worst case {} ms over 60 min", c.worst_run_ms);
    assert!(c.max_run_ms <= c.worst_run_ms);
    println!("{name}: positions {} records {} expected {} min worst {} min", c.scenes.len(), c.records.len(), c.max_run_ms.div_ceil(60_000), c.worst_run_ms.div_ceil(60_000));
}

#[test]
fn v01_full() {
    // R26 S8: one crowd carrier per scene.
    check("v01", ProbeStep::V01, FxMode::Off, 7, 202);
}

#[test]
fn v01_quick() {
    check("v01-quick", ProbeStep::V01, FxMode::Off, 4, 130);
}

#[test]
fn v01_fx() {
    let c = build("v01-fx", ProbeStep::VsFx, FxMode::On);
    assert_eq!(c.scenes.len(), 3);
    assert!(c.worst_run_ms <= 60 * 60_000);
    println!("v01-fx: positions {} records {} expected {} min worst {} min", c.scenes.len(), c.records.len(), c.max_run_ms.div_ceil(60_000), c.worst_run_ms.div_ceil(60_000));
}

/// v0.2: the flights pack compiles under the v01 probe step; the unscored sanity spin opens the run
/// and exactly the one sanity position is unscored.
#[test]
fn v02_flights() {
    let c = build("v02", ProbeStep::V01, FxMode::Off);
    assert_eq!(c.scenes.len(), 4);
    assert!(c.worst_run_ms <= 60 * 60_000);
    let unscored: Vec<usize> = c.scenes.iter().filter(|s| s.unscored).map(|s| s.position).collect();
    assert_eq!(unscored, [0]);
}

/// D2: every scored scene of the v0.2 pack has its own anchor and path, flights are populated, and the
/// compile refuses two scenes with the same anchor and path (the old "city heavy" copy).
#[test]
fn v02_scenes_are_distinct_and_populated() {
    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs", "v02"].iter().collect();
    let pack = std::fs::read_to_string(dir.join("pack.toml")).unwrap();
    let flights: Vec<&str> = pack.split("[[scene]]").skip(1).filter(|s| s.contains("fast-traversal") && !s.contains("\"unscored\"")).collect();
    assert_eq!(flights.len(), 3);
    for f in &flights {
        assert!(f.contains("population = \"populated\""), "flight without a population fill");
    }
    // v0.1 had city-heavy sharing city-traffic's anchor and path; now compiled packs are checked.
    let files = fsio::load_dir(&dir).unwrap();
    let mut dup = files.clone();
    let text = String::from_utf8(dup.files["pack.toml"].clone()).unwrap();
    let text = text.replace("anchor = \"fly-city-r1\"", "anchor = \"fly-hwy-r1\"").replace("paths/flight-city-entry.toml", "paths/flight-hwy.toml");
    dup.files.insert("pack.toml".into(), text.into_bytes());
    let e = compile_fx(&dup, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::V01 }, FxMode::Off).unwrap_err();
    assert!(e.detail.contains("share the same anchor and path"), "{e:?}");
}

/// D2: all shipped scored packs compile (so none has two scenes on one anchor and path).
#[test]
fn shipped_packs_have_no_duplicate_scenes() {
    for (name, step, fx) in [("v01", ProbeStep::V01, FxMode::Off), ("v01-quick", ProbeStep::V01, FxMode::Off), ("v02", ProbeStep::V01, FxMode::Off), ("v01-fx", ProbeStep::VsFx, FxMode::On)] {
        build(name, step, fx);
    }
}

/// Path key positions of a shipped pack file (coordinates stay in the test; never printed).
fn path_keys(rel: &str, table: &str) -> Vec<[f64; 3]> {
    let p: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "packs"].iter().collect::<PathBuf>().join(rel);
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    t[table]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            let v = k["pos"].as_array().unwrap();
            [v[0].as_float().unwrap(), v[1].as_float().unwrap(), v[2].as_float().unwrap()]
        })
        .collect()
}

fn dist_2d_to_polyline(p: [f64; 3], poly: &[[f64; 3]]) -> f64 {
    poly.windows(2)
        .map(|w| {
            let (s, e) = (w[0], w[1]);
            let (vx, vy) = (e[0] - s[0], e[1] - s[1]);
            let l2 = (vx * vx + vy * vy).max(1e-9);
            let t = (((p[0] - s[0]) * vx + (p[1] - s[1]) * vy) / l2).clamp(0.0, 1.0);
            (p[0] - s[0] - t * vx).hypot(p[1] - s[1] - t * vy)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Loop 7 T4 (run-6 review: flight 4 flew through two buildings; the v0.4 fix climbed to a 105 m
/// cruise over them): every v0.2 flight stays in the low street band, and flight 4's keys sit on the
/// recorded road line that flight-city-entry flies (the flight the user called "completely fine").
#[test]
fn v02_flights_stay_at_street_level() {
    // The flown area is near sea level; 40 m is above the recorded road's own overpasses (about 38 m
    // camera height) and far below a cruise over the blocks.
    for f in ["v02/paths/flight-hwy.toml", "v02/paths/flight-city-entry.toml", "v02/paths/flight-low-square.toml"] {
        let keys = path_keys(f, "key");
        let top = keys.iter().map(|k| k[2]).fold(f64::MIN, f64::max);
        assert!(top <= 40.0, "{f}: a key {top:.1} m up leaves the street band");
    }
    let road = path_keys("v02/paths/flight-city-entry.toml", "key");
    for (i, k) in path_keys("v02/paths/flight-low-square.toml", "key").iter().enumerate() {
        let d = dist_2d_to_polyline(*k, &road);
        assert!(d <= 8.0, "flight-low-square key {i} is {d:.1} m off the recorded road line");
    }
}

/// Loop 7 T4 (run-6 review: "drive 3 looks like exactly the same route as drive 1"): the fast
/// highway drive (main route and fallback) shares no stretch with the first drive's routes, and the
/// city drive is on a third road.
#[test]
fn v02_drives_use_their_own_routes() {
    let pts = |rels: &[&str]| rels.iter().flat_map(|r| path_keys(r, "point")).collect::<Vec<_>>();
    let d1 = pts(&["v02-drive/paths/road-north.toml", "v02-drive/paths/road-near.toml"]);
    let d2 = pts(&["v02-drive-city/paths/city-downtown.toml"]);
    let d3 = pts(&["v02-drive-fast/paths/road-north-fast.toml", "v02-drive-fast/paths/road-near.toml"]);
    let min = |a: &[[f64; 3]], b: &[[f64; 3]]| a.iter().flat_map(|p| b.iter().map(move |q| (p[0] - q[0]).hypot(p[1] - q[1]))).fold(f64::INFINITY, f64::min);
    // Points are about 50 m apart along each route: a shared stretch would put two within 25 m.
    assert!(min(&d1, &d3) >= 25.0, "drive 3 reuses a stretch of drive 1");
    assert!(min(&d1, &d2) >= 25.0, "drive 2 reuses a stretch of drive 1");
    assert!(min(&d2, &d3) >= 25.0, "drive 3 reuses a stretch of drive 2");
}
