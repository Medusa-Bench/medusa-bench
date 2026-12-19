// SPDX-License-Identifier: GPL-3.0-or-later
//! T5 session mode: which real packs chain into one plan, that the chained plan
//! encodes and decodes, and that a part's slice of the launch logs keeps its own
//! scene numbers and pack hash.

use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile_modes, probe_step_from_cli, Compiled, FxMode, ProbeMode, SpawnMode};
use mbench_pack::plan::{self, decode, encode, EncodeParams};
use mbench_pack::session::{chain, slice_director_log, slice_windows_json};
use mbench_pack::{vocab, Code};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn real(dir: &str, step: &str, fx: bool, spawn: bool) -> Result<Compiled, mbench_pack::PackErr> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join("packs").join(dir);
    let files = mbench_pack::fsio::load_dir(&root)?;
    compile_modes(&files, m(), vocab::builtin(), &ProbeMode::On { step: probe_step_from_cli(step).unwrap() }, if fx { FxMode::On } else { FxMode::Off }, if spawn { SpawnMode::On } else { SpawnMode::Off })
}

#[test]
fn camera_packs_then_combat_chain_and_encode() {
    // Under vs-combat: a camera-path pack, then the combat pack (fx + spawn scene, always last).
    let a = real("test/motion-pan", "vs-combat", false, false).unwrap();
    let b = real("v02-combat", "vs-combat", true, true).unwrap();
    let (na, nb) = (a.scenes.len() as u16, b.scenes.len() as u16);
    let c = chain(vec![a.clone(), b.clone()], m()).unwrap();
    assert_eq!(c.compiled.scenes.len() as u16, na + nb);
    assert_eq!(c.compiled.records.len(), a.records.len() + b.records.len());
    assert_eq!(c.compiled.fx_scene, Some(na + b.fx_scene.unwrap()));
    assert_eq!(c.compiled.spawn_scene, Some(na + b.spawn_scene.unwrap()));
    // The per-pack facts (hash, position span) survive: the comparability key stays per pack.
    assert_eq!((c.parts[0].pack_sha256, c.parts[0].first_scene, c.parts[0].scenes), (a.pack_sha256, 0, na));
    assert_eq!((c.parts[1].pack_sha256, c.parts[1].first_scene, c.parts[1].scenes), (b.pack_sha256, na, nb));
    assert_ne!(c.compiled.pack_sha256, a.pack_sha256);
    assert_eq!(c.compiled.pack_id, "motion-pan+v02-combat");
    // The merged plan passes the encoder's own checks and decodes.
    let p = EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: false };
    let e = encode(&c.compiled, m(), &p).unwrap();
    assert_eq!(decode(&e.bytes, m()).unwrap().records, c.compiled.records);
    assert_eq!(c.compiled.records.iter().filter(|r| r.scene >= na).count(), b.records.len(), "second part is shifted, first untouched");
    // Three camera packs chain too (same step, no fx/spawn).
    let d = real("test/motion-dolly", "vs-combat", false, false).unwrap();
    let f = real("test/motion-flight", "vs-combat", false, false).unwrap();
    let t = chain(vec![a, d, f], m()).unwrap();
    assert_eq!(t.parts.iter().map(|p| p.first_scene).collect::<Vec<_>>(), [0, 1, 2].map(|i| t.parts[..i].iter().map(|p| p.scenes).sum::<u16>()));
}

#[test]
fn flights_then_combat_chain_in_one_plan() {
    // The 128 KiB plan file (1091 records; was 64 KiB = 545): the full v02 flights (544) now
    // chain with v02-combat (`pack run --session v02 v02-combat --probe vs-combat --fx --spawn`).
    let flights = real("v02", "vs-combat", false, false).unwrap();
    let combat = real("v02-combat", "vs-combat", true, true).unwrap();
    let n = flights.records.len() + combat.records.len();
    eprintln!("v02 {} + v02-combat {} = {n} records, {} + {} scenes", flights.records.len(), combat.records.len(), flights.scenes.len(), combat.scenes.len());
    assert!(n > 545, "the chain needs the raised cap");
    assert!(n <= plan::max_records(m()));
    let nf = flights.scenes.len() as u16;
    let c = chain(vec![flights.clone(), combat.clone()], m()).unwrap();
    assert_eq!(c.compiled.records.len(), n);
    assert_eq!(c.compiled.pack_id, "v02+v02-combat");
    assert_eq!(c.compiled.fx_scene, Some(nf + combat.fx_scene.unwrap()));
    assert_eq!(c.compiled.spawn_scene, Some(nf + combat.spawn_scene.unwrap()));
    assert_eq!((c.parts[1].pack_sha256, c.parts[1].first_scene), (combat.pack_sha256, nf));
    // The merged plan is over the old 64 KiB cap, within the new one, and decodes.
    let p = EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: false };
    let e = encode(&c.compiled, m(), &p).unwrap();
    assert!(e.bytes.len() > 65_536 && e.bytes.len() <= plan::MAX_FILE, "{} bytes", e.bytes.len());
    assert_eq!(decode(&e.bytes, m()).unwrap().records, c.compiled.records);
}

#[test]
fn a_chain_cannot_exceed_the_plan_file() {
    // Still refused past the cap: the flights' records three times over (three renamed
    // one-scene copies, so the scene limit does not fire first) exceed 1091.
    let flights = real("v02", "vs-combat", false, false).unwrap();
    let copy = |id: &str| {
        let mut c = flights.clone();
        c.pack_id = id.into();
        c.scenes.truncate(1);
        c
    };
    let parts = vec![copy("a"), copy("b"), copy("c")];
    assert!(parts.iter().map(|p| p.records.len()).sum::<usize>() > plan::max_records(m()));
    let e = chain(parts, m()).unwrap_err();
    assert_eq!(e.code, Code::SessionChain);
    assert!(e.detail.contains("separate launches") && e.detail.contains("128 KiB"), "{}", e.detail);
}

#[test]
fn what_cannot_chain_is_refused() {
    let pan = real("test/motion-pan", "vs-combat", false, false).unwrap();
    let combat = real("v02-combat", "vs-combat", true, true).unwrap();
    // An fx / spawn scene must be last.
    assert_eq!(chain(vec![combat.clone(), pan.clone()], m()).unwrap_err().code, Code::SessionChain);
    // OL2: two drives now share a launch; five (one over the seat cap) do not.
    let d1 = real("v02-drive", "vs-drive", false, true).unwrap();
    let d2 = real("v02-drive-fast", "vs-drive", false, true).unwrap();
    assert_eq!(chain(vec![d1.clone(), d2], m()).unwrap().resets, vec![1]);
    let five: Vec<Compiled> = ["v02-drive", "v02-drive-fast", "v02-drive-city", "v02-night-highway-drive", "v02-night-city-drive"].iter().map(|d| real(d, "vs-drive", false, true).unwrap()).collect();
    let e = chain(five, m()).unwrap_err();
    assert_eq!(e.code, Code::SessionChain);
    assert!(e.detail.contains("seated-vehicle scenes a launch allows"), "{}", e.detail);
    // Different probe steps: camera pack under vs-motion against a drive.
    let pan_motion = real("test/motion-pan", "vs-motion", false, false).unwrap();
    let e = chain(vec![pan_motion, d1], m()).unwrap_err();
    assert_eq!(e.code, Code::SessionChain);
    assert!(e.detail.contains("probe step"), "{}", e.detail);
    // Too few, and duplicates.
    assert_eq!(chain(vec![pan.clone()], m()).unwrap_err().code, Code::SessionChain);
    assert_eq!(chain(vec![pan.clone(), pan], m()).unwrap_err().code, Code::SessionChain);
}

const LOG: &str = "LBDIRECTOR 1\n5 START hook=000600 build=1\n40 ARMED records=20 scenes=3 probe=1\n41 GO\n42 SCENE 0 GATE\n100 SCENE 0 MEASURE_OPEN\n200 SCENE 0 MEASURE_CLOSE\n200 WINDOW 0 game_ms=60000 qpc_ms=60001 qpc0_ms=1\n300 SCENE 0 DONE\n310 SCENE 1 GATE\n400 SCENE 1 MEASURE_OPEN\n500 SCENE 1 MEASURE_CLOSE\n500 WINDOW 1 game_ms=60000 qpc_ms=60001 qpc0_ms=2\n510 STALL 1 12\n600 SCENE 1 DONE\n610 SCENE 2 GATE\n700 SCENE 2 MEASURE_OPEN\n800 SCENE 2 MEASURE_CLOSE\n800 WINDOW 2 game_ms=60000 qpc_ms=60001 qpc0_ms=3\n900 SCENE 2 DONE\n950 END\n";

#[test]
fn log_slice_keeps_its_scenes_renumbered() {
    let s = slice_director_log(LOG, 1, 2);
    assert!(s.starts_with("LBDIRECTOR 1\n"));
    assert!(s.contains("ARMED records=20 scenes=2 probe=1"));
    assert!(s.contains("310 SCENE 0 GATE") && s.contains("500 WINDOW 0 game_ms=60000") && s.contains("510 STALL 0 12") && s.contains("900 SCENE 1 DONE"));
    assert!(!s.contains("SCENE 2") && !s.contains("qpc0_ms=1\n"), "no line of another part");
    assert!(s.ends_with("950 END\n"));
    let first = slice_director_log(LOG, 0, 1);
    assert!(first.contains("300 SCENE 0 DONE") && !first.contains("310"));
}

#[test]
fn a_launch_that_stopped_early_still_completes_the_finished_part() {
    let cut = LOG.split("610 SCENE 2 GATE").next().unwrap();
    let s = slice_director_log(cut, 0, 2);
    assert!(s.ends_with("600 END\n"), "{s}");
    // A part that never finished stays without END (so it is reported incomplete).
    let t = slice_director_log(cut, 2, 1);
    assert!(!t.contains("END"));
}

#[test]
fn windows_json_slice_renumbers() {
    let doc = r#"{"schema":"x","windows":[{"scene":0,"a":1},{"scene":1,"a":2},{"scene":2,"a":3}]}"#;
    let s = slice_windows_json(doc, 1, 2).unwrap();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    let w = v["windows"].as_array().unwrap();
    assert_eq!((w.len(), w[0]["scene"].as_u64(), w[0]["a"].as_u64(), w[1]["scene"].as_u64()), (2, Some(0), Some(2), Some(1)));
    assert!(slice_windows_json("not json", 0, 1).is_none());
}

// ---- OL1 (ONE LAUNCH): flights, then the drive, then combat under vs-full.

fn quick(dir: &str, step: &str, fx: bool, spawn: bool) -> Compiled {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join("packs").join(dir);
    let files = mbench_pack::quick::apply(&mbench_pack::fsio::load_dir(&root).unwrap()).unwrap();
    compile_modes(&files, m(), vocab::builtin(), &ProbeMode::On { step: probe_step_from_cli(step).unwrap() }, if fx { FxMode::On } else { FxMode::Off }, if spawn { SpawnMode::On } else { SpawnMode::Off }).unwrap()
}

#[test]
fn vs_full_is_the_union_of_the_three_steps() {
    use mbench_pack::pack::ProbeStep;
    let full = probe_step_from_cli("vs-full").unwrap();
    let mut want: Vec<u16> = [ProbeStep::V01, ProbeStep::VsDrive, ProbeStep::VsCombat].iter().flat_map(|s| s.plan_set(m())).collect();
    want.sort_unstable();
    want.dedup();
    assert_eq!(full.plan_set(m()), want);
    let mut dwant: Vec<u16> = [ProbeStep::V01, ProbeStep::VsDrive, ProbeStep::VsCombat].iter().flat_map(|s| s.director_set(m())).collect();
    dwant.sort_unstable();
    dwant.dedup();
    assert_eq!(full.director_set(m()), dwant);
    // Nothing outside the three: no other spawn kind, no buffer native.
    let act = |i: &u16| m().exec(*i as usize).unwrap().action.clone();
    assert!(!full.plan_set(m()).iter().any(|i| act(i) == "spawn_ped"));
    assert!(full.allows_paths() && full.crowd() && full.combat() && full.c2lite_exempt() && full.class_density_only());
    assert!(probe_step_from_cli("vs-full ").is_err() && probe_step_from_cli("VS-FULL").is_err() && probe_step_from_cli("full").is_err());
}

#[test]
fn each_pack_compiles_under_vs_full_exactly_as_under_its_own_step() {
    // Same records and pack hash: every per-action guard of the own step stays (bounds,
    // budgets, entity = player only are checked on the same records), and the comparability
    // key (the pack's own hash) is unchanged.
    for (dir, step, fx, spawn) in [("v02", "v01", false, false), ("v02-drive", "vs-drive", false, true), ("v02-combat", "vs-combat", true, true), ("v02-explosions", "vs-combat", true, true)] {
        let own = real(dir, step, fx, spawn).unwrap();
        let full = real(dir, "vs-full", fx, spawn).unwrap();
        assert_eq!(own.records, full.records, "{dir}");
        assert_eq!(own.pack_sha256, full.pack_sha256, "{dir}");
        assert_eq!((own.fx_scene, own.spawn_scene), (full.fx_scene, full.spawn_scene), "{dir}");
    }
    // The drive's own rule: under vs-full a vehicle block needs mode drive or probe, one spawn.
    assert_eq!(real("v02-drive", "vs-full", false, false).unwrap_err().code, Code::SpawnNotEnabled);
}

fn full_chain(q: bool) -> (Vec<Compiled>, mbench_pack::session::Chained) {
    let c = |d: &str, fx: bool, sp: bool| if q { quick(d, "vs-full", fx, sp) } else { real(d, "vs-full", fx, sp).unwrap() };
    let parts = vec![c("v02", false, false), c("v02-drive", false, true), c("v02-combat", true, true)];
    let ch = chain(parts.clone(), m()).unwrap();
    (parts, ch)
}

#[test]
fn flights_drive_combat_chain_in_order_with_one_reset() {
    for q in [false, true] {
        let (parts, ch) = full_chain(q);
        let (nf, nd, nc) = (parts[0].scenes.len() as u16, parts[1].scenes.len() as u16, parts[2].scenes.len() as u16);
        eprintln!("quick={q}: {} + {} + {} = {} records", parts[0].records.len(), parts[1].records.len(), parts[2].records.len(), ch.compiled.records.len());
        assert_eq!(ch.compiled.pack_id, "v02+v02-drive+v02-combat");
        assert_eq!(ch.parts.iter().map(|p| (p.pack_id.as_str(), p.first_scene, p.scenes)).collect::<Vec<_>>(), [("v02", 0, nf), ("v02-drive", nf, nd), ("v02-combat", nf + nd, nc)]);
        assert_eq!(ch.parts.iter().map(|p| p.pack_sha256).collect::<Vec<_>>(), parts.iter().map(|p| p.pack_sha256).collect::<Vec<_>>());
        // The reset is the combat part's first scene, right after the drive's seated scene.
        let seat = parts[1].spawn_scene.unwrap();
        assert_eq!(ch.resets, vec![nf + seat + 1]);
        assert_eq!(ch.resets, vec![nf + nd]);
        assert_eq!(ch.compiled.fx_scene, Some(nf + nd + parts[2].fx_scene.unwrap()));
        // Chain order of the records: flights, then the drive, then combat.
        let scenes: Vec<u16> = ch.compiled.records.iter().map(|r| r.scene).collect();
        assert!(scenes.windows(2).all(|w| w[0] <= w[1]));
        // It encodes inside the 128 KiB cap and decodes.
        let p = EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: false };
        let e = encode(&ch.compiled, m(), &p).unwrap();
        assert!(e.bytes.len() <= plan::MAX_FILE);
        assert_eq!(decode(&e.bytes, m()).unwrap().records, ch.compiled.records);
    }
}

#[test]
fn what_cannot_share_one_launch_is_still_refused() {
    let f = |d: &str, fx: bool, sp: bool| real(d, "vs-full", fx, sp).unwrap();
    let (v02, d1, d2, combat) = (f("v02", false, false), f("v02-drive", false, true), f("v02-drive-fast", false, true), f("v02-combat", true, true));
    // OL2: two drives chain (a reset after each that is not last).
    let two = chain(vec![v02.clone(), d1.clone(), d2.clone(), combat.clone()], m()).unwrap();
    assert_eq!(two.resets, vec![5, 6]);
    assert_eq!(chain(vec![d1.clone(), d2.clone()], m()).unwrap().resets, vec![1]);
    // A drive after combat: the fx scene must be last.
    assert_eq!(chain(vec![v02.clone(), d1.clone(), combat.clone(), d2], m()).unwrap_err().code, Code::SessionChain);
    // Combat (fx + spawns) before the drive: the fx scene must be last.
    assert_eq!(chain(vec![v02.clone(), combat.clone(), d1.clone()], m()).unwrap_err().code, Code::SessionChain);
    // A drive under its own step next to flights under v01: different steps.
    let e = chain(vec![real("v02", "v01", false, false).unwrap(), real("v02-drive", "vs-drive", false, true).unwrap()], m()).unwrap_err();
    assert!(e.detail.contains("probe step"), "{}", e.detail);
    // A drive part last still chains (no reset then).
    let ch = chain(vec![v02, d1], m()).unwrap();
    assert!(ch.resets.is_empty());
}

/// 0.1.1 Standard: the launcher's one launch is the FULL flights pack (no `--quick`), the drive
/// and `v02-explosions` under vs-full. It chains in that order with one reset after the drive,
/// keeps every part's own hash and fits the plan file cap.
#[test]
fn standard_0_1_1_full_flights_drive_and_explosions_chain_in_one_launch() {
    let f = |d: &str, fx: bool, sp: bool| real(d, "vs-full", fx, sp).unwrap();
    let parts = vec![f("v02", false, false), f("v02-drive", false, true), f("v02-explosions", true, true)];
    let ch = chain(parts.clone(), m()).unwrap();
    let (nf, nd) = (parts[0].scenes.len() as u16, parts[1].scenes.len() as u16);
    eprintln!("0.1.1 Standard: {} + {} + {} = {} records", parts[0].records.len(), parts[1].records.len(), parts[2].records.len(), ch.compiled.records.len());
    assert_eq!(nf, 4, "all four flights positions");
    assert_eq!(ch.compiled.pack_id, "v02+v02-drive+v02-explosions");
    assert_eq!(ch.parts.iter().map(|p| p.pack_sha256).collect::<Vec<_>>(), parts.iter().map(|p| p.pack_sha256).collect::<Vec<_>>());
    assert_eq!(ch.resets, vec![nf + nd]);
    assert_eq!(ch.compiled.fx_scene, Some(nf + nd + parts[2].fx_scene.unwrap()));
    let p = EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: false };
    let e = encode(&ch.compiled, m(), &p).unwrap();
    assert!(e.bytes.len() <= plan::MAX_FILE);
    assert_eq!(decode(&e.bytes, m()).unwrap().records, ch.compiled.records);
    // Without the explosions part: flights and the drive.
    assert!(chain(parts[..2].to_vec(), m()).unwrap().resets.is_empty());
}

// ---- OL2: every launcher test in one launch (several drives, each with its own reset).

/// The launcher's packs: (folder, own probe step, fx, spawn).
const LAUNCHABLE: [(&str, &str, bool, bool); 11] = [
    ("v02", "v01", false, false),
    ("v02-drive", "vs-drive", false, true),
    ("v02-drive-fast", "vs-drive", false, true),
    ("v02-drive-city", "vs-drive", false, true),
    ("v02-explosions", "vs-combat", true, true),
    ("v02-night-flight", "v01", false, false),
    ("v02-night-highway-drive", "vs-drive", false, true),
    ("v02-night-city-drive", "vs-drive", false, true),
    ("v02-fx-combat-cam", "vs-combat", true, true),
    ("v02-sky-day-core", "v01", false, false),
    ("v02-sky-night-core", "v01", false, false),
];

fn own(dir: &str) -> (&'static str, bool, bool) {
    LAUNCHABLE.iter().find(|(d, ..)| *d == dir).map(|(_, s, f, sp)| (*s, *f, *sp)).expect("a launchable pack")
}

/// Every launchable pack compiles under `vs-full` to exactly the records, pack hash and
/// fx/spawn scenes of its own step (so a part's comparability key never depends on the
/// session it ran in); prints each pack hash (the report's before/after table).
#[test]
fn ol2_every_launchable_pack_compiles_under_vs_full_as_under_its_own_step() {
    for (dir, step, fx, spawn) in LAUNCHABLE {
        let o = real(dir, step, fx, spawn).unwrap();
        let f = real(dir, "vs-full", fx, spawn).unwrap();
        assert_eq!(o.records, f.records, "{dir}");
        assert_eq!(o.pack_sha256, f.pack_sha256, "{dir}");
        assert_eq!((o.fx_scene, o.spawn_scene, o.preset.clone()), (f.fx_scene, f.spawn_scene, f.preset.clone()), "{dir}");
        eprintln!("pack {dir} {} records={} scenes={}", manifest::hex(&o.pack_sha256), o.records.len(), o.scenes.len());
    }
}

/// One launcher test's chain under `probe`, checked against every cap: parts keep their own
/// hash and scene span, a reset follows every drive that is not last, the fx scene is the
/// plan's last, and the plan encodes inside 128 KiB and decodes back.
fn ol2_chain(name: &str, dirs: &[&str], probe: &str) -> mbench_pack::session::Chained {
    let parts: Vec<Compiled> = dirs
        .iter()
        .map(|d| {
            let (_, fx, sp) = own(d);
            real(d, probe, fx, sp).unwrap()
        })
        .collect();
    let ch = chain(parts.clone(), m()).unwrap_or_else(|e| panic!("{name}: {}", e.detail));
    let n: usize = parts.iter().map(|p| p.records.len()).sum();
    let p = EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: false };
    let e = encode(&ch.compiled, m(), &p).unwrap();
    eprintln!(
        "{name}: {} = {n} of {} records, {} of {} scenes, {} of {} bytes, worst {} min, resets {:?}",
        parts.iter().map(|p| format!("{} {}", p.pack_id, p.records.len())).collect::<Vec<_>>().join(" + "),
        plan::max_records(m()),
        ch.compiled.scenes.len(),
        plan::MAX_SCENE,
        e.bytes.len(),
        plan::MAX_FILE,
        ch.compiled.worst_run_ms / 60_000,
        ch.resets
    );
    assert_eq!(ch.compiled.records.len(), n);
    assert!(n <= plan::max_records(m()) && e.bytes.len() <= plan::MAX_FILE && ch.compiled.scenes.len() <= plan::MAX_SCENE as usize, "{name}");
    assert_eq!(decode(&e.bytes, m()).unwrap().records, ch.compiled.records);
    let mut off = 0u16;
    let mut resets = Vec::new();
    for (i, (part, span)) in parts.iter().zip(&ch.parts).enumerate() {
        assert_eq!((span.pack_id.as_str(), span.pack_sha256, span.first_scene, span.scenes), (part.pack_id.as_str(), part.pack_sha256, off, part.scenes.len() as u16), "{name}");
        if i + 1 < parts.len() {
            if let Some(s) = part.spawn_scene {
                resets.push(off + s + 1);
            }
        }
        off += part.scenes.len() as u16;
    }
    assert_eq!(ch.resets, resets, "{name}: a reset after every drive that is not last");
    if let Some(fx) = parts.last().unwrap().fx_scene {
        assert_eq!(ch.compiled.fx_scene, Some(off - parts.last().unwrap().scenes.len() as u16 + fx));
        assert_eq!(ch.compiled.fx_scene.map(|s| s + 1), Some(ch.compiled.scenes.len() as u16), "{name}: the fx scene is the plan's last");
    }
    ch
}

#[test]
fn ol2_every_launcher_test_chains_in_one_launch_within_the_caps() {
    let std_fx = ol2_chain("Standard+fx", &["v02", "v02-drive", "v02-explosions"], "vs-full");
    assert_eq!(std_fx.resets, vec![5]);
    ol2_chain("Standard", &["v02", "v02-drive"], "vs-full");
    let ext = ol2_chain("Extended+fx", &["v02", "v02-drive", "v02-drive-fast", "v02-drive-city", "v02-explosions"], "vs-full");
    assert_eq!(ext.resets, vec![5, 6, 7], "after each of the three drives");
    let ext0 = ol2_chain("Extended", &["v02", "v02-drive", "v02-drive-fast", "v02-drive-city"], "vs-full");
    assert_eq!(ext0.resets, vec![5, 6], "the last drive is the plan's last scene: no reset after it");
    let night = ol2_chain("Night+fx", &["v02-night-flight", "v02-night-highway-drive", "v02-night-city-drive", "v02-fx-combat-cam"], "vs-full");
    assert_eq!(night.resets, vec![4, 5]);
    ol2_chain("Night", &["v02-night-flight", "v02-night-highway-drive", "v02-night-city-drive"], "vs-full");
    // City skyline: no drive, no fx; both parts share the v01 step (the launcher's probe) and
    // chain under vs-full too, with the same records.
    let sky = ol2_chain("City skyline", &["v02-sky-day-core", "v02-sky-night-core"], "v01");
    assert!(sky.resets.is_empty() && sky.compiled.fx_scene.is_none() && sky.compiled.spawn_scene.is_none());
    assert_eq!(ol2_chain("City skyline (vs-full)", &["v02-sky-day-core", "v02-sky-night-core"], "vs-full").compiled.records, sky.compiled.records);
}

/// 2, 3 and 4 seated parts chain (each followed by a reset unless last); a fifth is refused
/// by the seat cap; the order rules (fx last, a drive never after the fx part) still hold.
#[test]
fn ol2_seated_part_counts_and_order_rules() {
    let d = |dir: &str| real(dir, "vs-full", false, true).unwrap();
    let drives = ["v02-drive", "v02-drive-fast", "v02-drive-city", "v02-night-highway-drive", "v02-night-city-drive"].map(d);
    let fx = real("v02-explosions", "vs-full", true, true).unwrap();
    let flights = real("v02", "vs-full", false, false).unwrap();
    assert_eq!(mbench_pack::session::MAX_SEATED, 4);
    assert_eq!(mbench_pack::session::MAX_SEATED, plan::MAX_SEATS);
    for k in 2..=4usize {
        let mut parts = vec![flights.clone()];
        parts.extend(drives[..k].iter().cloned());
        parts.push(fx.clone());
        let ch = chain(parts, m()).unwrap();
        assert_eq!(ch.resets, (0..k as u16).map(|i| 5 + i).collect::<Vec<_>>(), "{k} drives");
        // The same drives without the fx part: no reset after the last drive (the plan's last scene).
        let mut parts = vec![flights.clone()];
        parts.extend(drives[..k].iter().cloned());
        assert_eq!(chain(parts, m()).unwrap().resets.len(), k - 1, "{k} drives, no fx");
    }
    let mut five = vec![flights.clone()];
    five.extend(drives.iter().cloned());
    let e = chain(five.clone(), m()).unwrap_err();
    assert_eq!(e.code, Code::SessionChain);
    assert!(e.detail.contains("5 drive parts exceed the 4 seated-vehicle scenes"), "{}", e.detail);
    five.push(fx.clone());
    assert_eq!(chain(five, m()).unwrap_err().code, Code::SessionChain);
    // The fx part before a drive, or in the middle: refused.
    assert_eq!(chain(vec![flights.clone(), fx.clone(), drives[0].clone()], m()).unwrap_err().code, Code::SessionChain);
    assert_eq!(chain(vec![flights.clone(), drives[0].clone(), fx.clone(), drives[1].clone()], m()).unwrap_err().code, Code::SessionChain);
    // A non-last drive part with a second spawn (or a seat without its spawn) is refused.
    let mut two_spawns = drives[0].clone();
    let sp = two_spawns.records.iter().position(|r| m().exec(r.index as usize).is_some_and(|e| e.action == "spawn_vehicle")).unwrap();
    let extra = mbench_pack::plan::Record { at_frame: two_spawns.records[sp].at_frame + 720, ..two_spawns.records[sp].clone() };
    two_spawns.records.insert(sp + 1, extra);
    assert_eq!(chain(vec![flights.clone(), two_spawns, drives[1].clone()], m()).unwrap_err().code, Code::SessionChain);
    let mut no_spawn = drives[0].clone();
    no_spawn.records.retain(|r| m().exec(r.index as usize).is_none_or(|e| e.action != "spawn_vehicle"));
    no_spawn.spawn_scene = None;
    assert_eq!(chain(vec![flights.clone(), no_spawn, drives[1].clone()], m()).unwrap_err().code, Code::SessionChain);
    // A part with two seat records is refused anywhere.
    let mut two_seats = drives[1].clone();
    let st = two_seats.records.iter().position(|r| m().exec(r.index as usize).is_some_and(|e| e.action == "seat_vehicle")).unwrap();
    let again = two_seats.records[st].clone();
    two_seats.records.insert(st + 1, again);
    assert_eq!(chain(vec![flights, drives[0].clone(), two_seats], m()).unwrap_err().code, Code::SessionChain);
}
