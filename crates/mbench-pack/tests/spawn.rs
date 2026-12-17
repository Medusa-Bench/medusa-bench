// SPDX-License-Identifier: GPL-3.0-or-later
//! R20 S3a (SECST-1, -3, -10, -13): the vehicle spawn probe, compiler side.
//! `spawn-a` compiles only under `VsSpawn` with `SpawnMode::On`; every rule of
//! `spawn_pack_rules` refuses on its own; the record carries the model index,
//! a pinned false and the Director-owned pose; the call set adds the vehicle
//! teardown natives; the manifest refuses a raw VI_CREATE_* id and a buffer on
//! any Director native but the two deletes.

use mbench_pack::manifest::{self, Manifest, Proof, DENIED_IDS, DIRECTOR_VEHICLE};
use mbench_pack::pack::{compile_modes, probe_step_from_cli, FxMode, ProbeMode, ProbeStep, SpawnMode, SPAWN_MAX_M, SPAWN_MIN_M};
use mbench_pack::plan::{self, decode, encode, EncodeParams};
use mbench_pack::{corpus, testpacks, vocab, Code, PackErr};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn files_with(file: &str, from: &str, to: &str) -> Vec<(String, String)> {
    testpacks::SPAWN_A
        .iter()
        .map(|(n, t)| {
            let t = if *n == file {
                assert!(t.contains(from), "{file}: {from}");
                t.replacen(from, to, 1)
            } else {
                t.to_string()
            };
            (n.to_string(), t)
        })
        .collect()
}

fn compile_set(set: &[(String, String)], probe: ProbeMode, spawn: SpawnMode) -> Result<mbench_pack::pack::Compiled, PackErr> {
    let v: Vec<(&str, &[u8])> = set.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    compile_modes(&mbench_pack::fsio::PackFiles::from_memory(&v).unwrap(), m(), vocab::builtin(), &probe, FxMode::Off, spawn)
}

fn vs_spawn() -> ProbeMode {
    ProbeMode::On { step: ProbeStep::VsSpawn }
}

fn code_of(set: &[(String, String)]) -> Code {
    compile_set(set, vs_spawn(), SpawnMode::On).unwrap_err().code
}

fn base() -> Vec<(String, String)> {
    files_with("pack.toml", "", "")
}

#[test]
fn s3a_spawn_a_compiles_under_vs_spawn_with_spawn_mode() {
    let c = compile_set(&base(), vs_spawn(), SpawnMode::On).unwrap();
    assert_eq!(c.spawn_scene, Some(2));
    assert_eq!(c.fx_scene, None);
    let sp: Vec<&plan::Record> = c.records.iter().filter(|r| m().exec(r.index as usize).unwrap().action == "spawn_vehicle").collect();
    assert_eq!(sp.len(), 1, "one spawn record");
    let r = sp[0];
    assert_eq!((r.scene, r.at_frame, r.at_ms, r.every_frames, r.kind), (2, 0, 0, 0, plan::KIND_ACTION));
    let list = m().lists.iter().find(|l| l.name == "vehicles").unwrap();
    let idx = list.values.iter().position(|v| v == "sedan-a").unwrap();
    assert_eq!(r.cells[0], idx as u64, "model index");
    assert_eq!(list.keys[idx].key, 0xDA58_F0E6_EFC4_0711, "the proven model key");
    assert_eq!(list.keys[idx].proof, Proof::InGame);
    assert_eq!(r.cells[1], 0, "the pinned false");
    // The pose: the event anchor car-p1 (FAKE) and its heading in radians.
    assert_eq!(r.cells[2], u64::from(1022.5f32.to_bits()) | (u64::from((-2020.75f32).to_bits()) << 32));
    assert_eq!(r.cells[3], u64::from(45.25f32.to_bits()));
    assert_eq!(r.cells[4], u64::from((270.0f64.to_radians() as f32).to_bits()));
    assert!(r.cells[5..].iter().all(|&x| x == 0));
    // Encodes and decodes; the call set has the four vehicle natives.
    let e = encode(&c, m(), &EncodeParams { nonce: [7; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true }).unwrap();
    let p = decode(&e.bytes, m()).unwrap();
    let set: Vec<String> = m().director_call_set(&p.records).into_iter().map(|i| m().director[i as usize].action.clone()).collect();
    for a in DIRECTOR_VEHICLE {
        assert!(set.contains(&a.to_string()), "{a}");
    }
    let step = ProbeStep::VsSpawn.director_set(m());
    assert!(m().director_call_set(&p.records).iter().all(|i| step.contains(i)), "the call set is inside VsSpawn's");
    assert_eq!(corpus::spawn_base(m()).records, p.records);
    assert_eq!(probe_step_from_cli("vs-spawn").unwrap(), ProbeStep::VsSpawn);
    assert_eq!(probe_step_from_cli("vs-spawn ").unwrap_err().code, Code::ProbeStepUnknown);
}

#[test]
fn s3a_spawn_mode_and_step_are_required() {
    // Without --spawn: SPAWN_NOT_ENABLED; another step: PROBE_STEP_SET; probe off too.
    assert_eq!(compile_set(&base(), vs_spawn(), SpawnMode::Off).unwrap_err().code, Code::SpawnNotEnabled);
    for step in [ProbeStep::VsWorld, ProbeStep::VsFx, ProbeStep::V01, ProbeStep::VsBase] {
        assert_eq!(compile_set(&base(), ProbeMode::On { step }, SpawnMode::On).unwrap_err().code, Code::ProbeStepSet, "{step:?}");
    }
    assert_eq!(compile_set(&base(), ProbeMode::Off, SpawnMode::On).unwrap_err().code, Code::ProbeStepSet);
    // --spawn on a pack without a spawn: SPAWN_RULE.
    let plain: Vec<(String, String)> = files_with("pack.toml", "events = [\n  { at_frame = 0, action = \"spawn-vehicle\", at = \"car-p1\", model = \"sedan-a\" },\n]\n", "")
        .into_iter()
        .map(|(n, t)| (n, t.replacen("order = [\"base-01\", \"base-01\", \"car-01\"]", "order = [\"base-01\", \"car-01\", \"base-01\"]", 1)))
        .collect();
    assert_eq!(compile_set(&plain, vs_spawn(), SpawnMode::On).unwrap_err().code, Code::SpawnRule);
    assert!(compile_set(&plain, vs_spawn(), SpawnMode::Off).is_ok(), "the same pack without --spawn compiles (no spawn)");
    // The corpus step compiles it without the mode (test code only).
    assert!(compile_set(&base(), ProbeMode::On { step: ProbeStep::Corpus }, SpawnMode::Off).is_ok());
}

#[test]
fn s3a_spawn_rules_refuse() {
    // Spawn outside the last scene (order): the anchor scene last.
    assert_eq!(code_of(&files_with("pack.toml", "order = [\"base-01\", \"base-01\", \"car-01\"]", "order = [\"base-01\", \"car-01\", \"base-01\"]")), Code::AnchorOrder);
    assert_eq!(code_of(&files_with("pack.toml", "order = [\"base-01\", \"base-01\", \"car-01\"]", "order = [\"base-01\", \"car-01\", \"base-01\", \"car-01\"]")), Code::SpawnRule);
    // Two spawns in the scene; a spawn in the anchor scene too.
    let two = "  { at_frame = 0, action = \"spawn-vehicle\", at = \"car-p1\", model = \"sedan-a\" },\n";
    assert_eq!(code_of(&files_with("pack.toml", two, &format!("{two}{}", two.replace("at_frame = 0", "at_frame = 2000")))), Code::SpawnRule);
    let anchor_spawn = files_with("pack.toml", "measure = { primary = \"rendered_fps\" }\n\n[[scene]]\nid = \"car-01\"", "measure = { primary = \"rendered_fps\" }\nevents = [\n  { at_frame = 0, action = \"spawn-vehicle\", at = \"car-p1\", model = \"sedan-a\" },\n]\n\n[[scene]]\nid = \"car-01\"");
    assert_eq!(code_of(&anchor_spawn), Code::SpawnRule);
    // A spawn not at frame 0.
    assert_eq!(code_of(&files_with("pack.toml", "{ at_frame = 0, action = \"spawn-vehicle\"", "{ at_frame = 240, action = \"spawn-vehicle\"")), Code::SpawnRule);
    // An unproven model key (the disputed placeholders), an unknown model.
    assert_eq!(code_of(&files_with("pack.toml", "model = \"sedan-a\"", "model = \"veh-a\"")), Code::SpawnRule);
    assert_eq!(code_of(&files_with("pack.toml", "model = \"sedan-a\"", "model = \"nope\"")), Code::SpawnRule);
    // The distance band 6..=30 m (inclusive), NaN-safe.
    assert_eq!((SPAWN_MIN_M, SPAWN_MAX_M), (6, 30));
    for (x, ok) in [("1016.5", true), ("1016.4", false), ("1040.5", true), ("1040.6", false), ("1010.5", false), ("1110.5", false)] {
        let f = files_with("anchors.toml", "pos = [1022.5, -2020.75, 45.25]", &format!("pos = [{x}, -2020.75, 45.25]"));
        let r = compile_set(&f, vs_spawn(), SpawnMode::On);
        assert_eq!(r.is_ok(), ok, "{x}: {:?}", r.err().map(|e| e.code));
        if !ok {
            assert_eq!(r.unwrap_err().code, Code::SpawnRule);
        }
    }
    // An unknown spawn anchor.
    assert_eq!(code_of(&files_with("pack.toml", "at = \"car-p1\"", "at = \"nope\"")), Code::AnchorUnknown);
    // A spawn-ped event is outside VsSpawn's set.
    let ped = files_with("pack.toml", "model = \"sedan-a\" },\n", "model = \"sedan-a\" },\n  { at_frame = 2000, action = \"spawn-ped\", at = \"car-p1\", model = \"ped-a\" },\n");
    assert_ne!(compile_set(&ped, vs_spawn(), SpawnMode::On).err().map(|e| e.code), None);
    // A refusal names no number.
    let e = compile_set(&files_with("anchors.toml", "pos = [1022.5, -2020.75, 45.25]", "pos = [1090.5, -2020.75, 45.25]"), vs_spawn(), SpawnMode::On).unwrap_err();
    assert!(!e.detail.contains("1090") && !e.detail.contains("2020"), "{}", e.detail);
}

#[test]
fn s3a_manifest_denies_raw_create_ids_and_stray_buffers() {
    // SECST-1: no row may carry a raw VI_CREATE_* id (plan or Director native).
    assert_eq!(DENIED_IDS.len(), 4);
    for id in DENIED_IDS {
        let t = manifest::MANIFEST_TOML.replacen("id = \"0x9DB903CF05D701C5\"", &format!("id = \"0x{id:016X}\""), 1);
        assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest, "plan row {id:016x}");
        let t = manifest::MANIFEST_TOML.replacen("id = \"0x42E65B68B32C7387\"", &format!("id = \"0x{id:016X}\""), 1);
        assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest, "director row {id:016x}");
        assert!(!manifest::MANIFEST_TOML.to_uppercase().contains(&format!("{id:016X}")), "{id:016x} in the manifest");
    }
    // The generated header carries none of them.
    let h = mbench_pack::cheader::generate(m()).to_lowercase();
    for id in DENIED_IDS {
        assert!(!h.contains(&format!("{id:016x}")), "{id:016x} in the C header");
    }
    // K stays below the 14-cell VI_CREATE shape.
    assert!(m().k < 14);
    // The vehicle buffer only as the sole arg of a delete native.
    let t = manifest::MANIFEST_TOML.replacen("args = [\"entity vehicle\", \"bool\", \"bool\"]", "args = [\"buffer vehicle_ref\", \"bool\", \"bool\"]", 1);
    assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
    let t = manifest::MANIFEST_TOML.replacen("args = [\"handle camera\", \"bool\"]\nreturns = \"none\"", "args = [\"buffer vehicle_ref\"]\nreturns = \"none\"", 1);
    assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
    let t = manifest::MANIFEST_TOML.replacen("args = [\"buffer vehicle_ref\"]\nreturns = \"none\"", "args = [\"buffer nearby_peds\"]\nreturns = \"none\"", 1);
    assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
    // A plan record with a buffer stays BUFFER_DISABLED territory (no plan row takes vehicle_ref).
    assert!(m().natives.iter().all(|e| !m().shape_text(e).contains("vehicle_ref")));
}
