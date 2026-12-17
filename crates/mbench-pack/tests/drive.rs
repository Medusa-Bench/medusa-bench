// SPDX-License-Identifier: GPL-3.0-or-later
//! R21 S4a/S4b/S5/S6 (SECDR-4, -8; SECST-4, -5, -7): the seated drive and the
//! route probe, compiler side. `drive-syn` and `probe-syn` compile only under
//! `VsDrive` with `SpawnMode::On`; the vehicle block emits one `seat_vehicle`
//! carrier (the mode) and one never-issued `drive_point` carrier per route
//! point (candidate 0 = the scene's route, then the fallbacks); every
//! `vehicle_rules` refusal fires on its own; the call set adds the drive set.

use mbench_pack::manifest::{self, Manifest, DIRECTOR_DRIVE, DIRECTOR_SEAT};
use mbench_pack::pack::{compile_modes, probe_step_from_cli, Compiled, FxMode, ProbeMode, ProbeStep, SpawnMode, DRIVE_CANDIDATES_MAX, DRIVE_POINTS_MAX};
use mbench_pack::{testpacks, vocab, Code, PackErr};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn files_with(set: &[(&str, &str)], file: &str, from: &str, to: &str) -> Vec<(String, String)> {
    set.iter()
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

fn compile_set(set: &[(String, String)], step: ProbeStep, spawn: SpawnMode) -> Result<Compiled, PackErr> {
    let v: Vec<(&str, &[u8])> = set.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    compile_modes(&mbench_pack::fsio::PackFiles::from_memory(&v).unwrap(), m(), vocab::builtin(), &ProbeMode::On { step }, FxMode::Off, spawn)
}

fn drive(set: &[(String, String)]) -> Result<Compiled, PackErr> {
    compile_set(set, ProbeStep::VsDrive, SpawnMode::On)
}

fn act(r: &mbench_pack::plan::Record) -> &'static str {
    &m().exec(r.index as usize).unwrap().action
}

#[test]
fn s4b_drive_syn_compiles_with_carriers() {
    let c = drive(&files_with(&testpacks::DRIVE_SYN, "pack.toml", "", "")).unwrap();
    let seat: Vec<_> = c.records.iter().filter(|r| act(r) == "seat_vehicle").collect();
    assert_eq!(seat.len(), 1);
    assert_eq!((seat[0].scene, seat[0].cells[0]), (2, 1), "mode drive = 1, in the spawn scene");
    let pts: Vec<_> = c.records.iter().filter(|r| act(r) == "drive_point").collect();
    assert_eq!(pts.len(), 5 + 3, "route-main 5 points, then route-back 3");
    let cands: Vec<u64> = pts.iter().map(|r| r.cells[3]).collect();
    assert_eq!(cands, [0, 0, 0, 0, 0, 1, 1, 1], "candidate 0 then the fallback, contiguous");
    assert!(pts.iter().all(|r| r.scene == 2 && r.at_frame == 0 && r.at_ms == 0 && r.every_frames == 0));
    let set = m().director_call_set(&c.records);
    for n in DIRECTOR_SEAT.iter().chain(DIRECTOR_DRIVE.iter()) {
        assert!(set.iter().any(|i| m().director[*i as usize].action == *n), "{n} in the call set");
    }
    assert!(c.scenes[2].route_sha256.is_some());
    let p = drive(&files_with(&testpacks::PROBE_SYN, "pack.toml", "", "")).unwrap();
    assert_eq!(p.records.iter().find(|r| act(r) == "seat_vehicle").unwrap().cells[0], 2, "mode probe = 2");
    assert_eq!(probe_step_from_cli("vs-drive").unwrap(), ProbeStep::VsDrive);
}

#[test]
fn s4b_steps_and_modes() {
    let base = files_with(&testpacks::DRIVE_SYN, "pack.toml", "", "");
    assert_eq!(compile_set(&base, ProbeStep::VsSeat, SpawnMode::On).unwrap_err().code, Code::DriveRule, "vs-seat needs mode seat");
    assert_eq!(compile_set(&base, ProbeStep::VsSpawn, SpawnMode::On).unwrap_err().code, Code::ProbeStepSet);
    assert_eq!(compile_set(&base, ProbeStep::VsDrive, SpawnMode::Off).unwrap_err().code, Code::SpawnNotEnabled);
    assert_eq!(compile_set(&base, ProbeStep::V01, SpawnMode::On).unwrap_err().code, Code::ProbeStepSet);
    let seat = files_with(&testpacks::SEAT_A, "pack.toml", "", "");
    assert_eq!(compile_set(&seat, ProbeStep::VsDrive, SpawnMode::On).unwrap_err().code, Code::DriveRule, "vs-drive needs mode drive or probe");
}

#[test]
fn s4b_vehicle_rules_refuse() {
    let set = &testpacks::DRIVE_SYN;
    let code = |file: &str, from: &str, to: &str| drive(&files_with(set, file, from, to)).unwrap_err().code;
    // Mode seat with a route is refused by the route rule first (a route only with drive or probe).
    assert_eq!(code("pack.toml", "mode = \"drive\", fallback", "mode = \"seat\", fallback"), Code::ClassRule, "a route with mode seat");
    let seat_fb = files_with(&testpacks::SEAT_A, "pack.toml", "vehicle = { mode = \"seat\" }", "vehicle = { mode = \"seat\", fallback = [\"paths/cam-a.toml\"] }");
    assert_eq!(compile_set(&seat_fb, ProbeStep::VsSeat, SpawnMode::On).unwrap_err().code, Code::DriveRule, "fallback with mode seat");
    assert_eq!(code("pack.toml", "fallback = [\"paths/route-back.toml\"]", "fallback = [\"paths/route-main.toml\"]"), Code::DriveRule, "a repeated candidate");
    assert_eq!(code("pack.toml", "fallback = [\"paths/route-back.toml\"]", "fallback = [\"paths/nope.toml\"]"), Code::PackMissing, "a missing candidate");
    assert_eq!(code("pack.toml", "fallback = [\"paths/route-back.toml\"]", "fallback = [\"route-back.toml\"]"), Code::PackPath);
    assert_eq!(code("paths/route-back.toml", "pos = [1012.0, -2020.75, 45.25]", "pos = [1083.0, -2020.75, 45.25]"), Code::DriveRule, "a candidate starting 60.5 m from the spawn point");
    assert_eq!(code("pack.toml", "route = \"paths/route-main.toml\"\n", ""), Code::ClassRule, "a drive scene names a route");
    let many: Vec<String> = (0..DRIVE_CANDIDATES_MAX).map(|_| "\"paths/route-back.toml\"".to_string()).collect();
    assert_eq!(code("pack.toml", "fallback = [\"paths/route-back.toml\"]", &format!("fallback = [{}]", many.join(", "))), Code::DriveRule, "over 8 candidates");
    // Too many points over all candidates (DRIVE_POINTS_MAX).
    let mut extra = String::new();
    for i in 0..DRIVE_POINTS_MAX {
        extra.push_str(&format!("\n[[point]]\npos = [{:.1}, -2020.75, 45.25]\nspeed_mps = 10.0\n", 900.0 - (i % 2) as f64 * 50.0));
    }
    let mut f = files_with(set, "paths/route-back.toml", "", "");
    for (n, t) in f.iter_mut() {
        if n == "paths/route-back.toml" {
            t.push_str(&extra);
        }
    }
    assert!(matches!(drive(&f).unwrap_err().code, Code::DriveRule | Code::PathBounds), "over {DRIVE_POINTS_MAX} points refused");
}

/// R21: the real drive packs (UNSCOUTED coordinates, never printed) compile
/// under `--probe vs-drive --spawn` and nothing else.
fn real(dir: &str) -> Result<Compiled, PackErr> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(dir);
    let files = mbench_pack::fsio::load_dir(&root)?;
    compile_modes(&files, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsDrive }, FxMode::Off, SpawnMode::On)
}

#[test]
fn r21_real_drive_packs_compile() {
    // v0.3: packs/v02-drive is the drive scene alone (position 0).
    for (dir, mode, cands, pos) in [("packs/v02-drive", 1u64, 2u64, 0u16), ("packs/v02-drive-city", 1, 1, 0), ("packs/v02-drive-fast", 1, 2, 0), ("packs/test/drive-a", 1, 1, 2), ("packs/test/city-probe", 2, 2, 2)] {
        let c = real(dir).unwrap_or_else(|e| panic!("{dir}: {:?} {}", e.code, e.detail));
        assert_eq!(c.spawn_scene, Some(pos), "{dir}");
        assert_eq!(c.records.iter().find(|r| act(r) == "seat_vehicle").unwrap().cells[0], mode, "{dir}");
        let max = c.records.iter().filter(|r| act(r) == "drive_point").map(|r| r.cells[3]).max().unwrap();
        assert_eq!(max + 1, cands, "{dir}: candidates");
        assert!(c.records.iter().filter(|r| act(r) == "drive_point").count() <= DRIVE_POINTS_MAX, "{dir}");
        // The host's call-set gate (director_call_set_ok): every Director native in the step's set.
        let allowed = ProbeStep::VsDrive.director_set(m());
        for i in m().director_call_set(&c.records) {
            assert!(allowed.contains(&i), "{dir}: {} outside vs-drive", m().director[i as usize].action);
        }
        ProbeStep::VsDrive.check_records(m(), &c.records).unwrap();
    }
}
