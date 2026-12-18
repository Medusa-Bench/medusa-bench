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
    // Drives each own the plan's one vehicle scene.
    let d1 = real("v02-drive", "vs-drive", false, true).unwrap();
    let d2 = real("v02-drive-fast", "vs-drive", false, true).unwrap();
    assert_eq!(chain(vec![d1.clone(), d2], m()).unwrap_err().code, Code::SessionChain);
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
    // Two drives: each owns the plan's one seated-vehicle scene.
    let e = chain(vec![v02.clone(), d1.clone(), d2.clone(), combat.clone()], m()).unwrap_err();
    assert_eq!(e.code, Code::SessionChain);
    assert!(e.detail.contains("seated-vehicle"), "{}", e.detail);
    assert_eq!(chain(vec![d1.clone(), d2], m()).unwrap_err().code, Code::SessionChain);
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
