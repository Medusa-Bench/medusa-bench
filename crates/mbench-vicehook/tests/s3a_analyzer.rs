// SPDX-License-Identifier: GPL-3.0-or-later
//! R20 S3a: the analyzer accepts the C Director's spawn line order (SPAWN
//! after STAGE, no DRIVE line, an optional STALL line for the blocking
//! spawn, the SPAWN_GATE marker in ViceHook.log) and keeps the S2 rules for
//! SPAWN_UNRESOLVED and VEHICLE_LEFTOVER; `SPAWN_SCENE` is a known code.

use mbench_vicehook::director_log::{analyze, parse, Analysis, HostFacts, CODES};

const OK: &str = include_str!("../fixtures/director/stress-spawn-ok-director.txt");
const UNRESOLVED: &str = include_str!("../fixtures/director/stress-unresolved-director.txt");
const LEFTOVER: &str = include_str!("../fixtures/director/stress-leftover-director.txt");
const HOOK_CLEAN: &str = include_str!("../fixtures/vh/logs/hook-clean.txt");

const HOST: HostFacts = HostFacts { marker_held: true };

fn run(log: &str, hook: &str) -> Analysis {
    analyze(Ok(log.as_bytes().to_vec()), Ok(hook.lines().map(String::from).collect()), HOST)
}

/// The C Director's order: `SCENE 2 STAGE`, then `SCENE 2 SPAWN` (and a STALL
/// for a long block), then `SCENE 2 CAMERA`; no DRIVE line in S3a.
fn c_order(t: &str, stall: bool) -> String {
    let spawn = "376951 SCENE 2 SPAWN\n";
    let stage = "376951 SCENE 2 STAGE\n";
    assert!(t.contains(spawn));
    let after = if stall { format!("{stage}{spawn}376951 STALL 2 5000\n") } else { format!("{stage}{spawn}") };
    t.replacen(stage, "", 1).replacen(spawn, &after, 1).replacen("496991 DRIVE 2 0\n", "", 1)
}

fn hook_with_gate() -> String {
    format!("{HOOK_CLEAN}[12:06:16.951] lbench-director: SPAWN_GATE 2\n")
}

#[test]
fn s3a_c_order_spawn_run_is_valid() {
    for stall in [false, true] {
        let log = c_order(OK, stall);
        assert!(parse(log.as_bytes()).is_ok(), "stall={stall}");
        let a = run(&log, &hook_with_gate());
        assert!(a.valid(), "stall={stall}: {a:?}");
        assert_eq!(a.director.as_ref().unwrap().spawn_scene, Some(2));
        assert!(a.director.as_ref().unwrap().drive.is_empty());
    }
}

#[test]
fn s3a_c_order_unresolved_and_leftover_keep_their_rules() {
    let a = run(&c_order(UNRESOLVED, false), &hook_with_gate());
    assert!(a.codes.contains(&"SPAWN_UNRESOLVED"), "{a:?}");
    let a = run(&c_order(LEFTOVER, false), &hook_with_gate());
    assert!(a.invalid.contains(&"VEHICLE_LEFTOVER"), "{a:?}");
    // A gate for another scene is foreign.
    let a = run(&c_order(OK, false), &format!("{HOOK_CLEAN}[12:06:16.951] lbench-director: SPAWN_GATE 1\n"));
    assert!(a.invalid.contains(&"SPAWN_FOREIGN"), "{a:?}");
}

#[test]
fn s3a_spawn_scene_is_a_known_dormant_code() {
    assert!(CODES.contains(&"SPAWN_SCENE") && CODES.contains(&"SPAWN_DISABLED"));
    let head: String = OK.lines().take(2).map(|l| format!("{l}\n")).collect();
    let log = format!("{head}12 DORMANT SPAWN_SCENE\n");
    assert!(parse(log.as_bytes()).is_ok(), "{log}");
}
