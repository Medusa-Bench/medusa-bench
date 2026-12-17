// SPDX-License-Identifier: GPL-3.0-or-later
//! R20 S2 (SECST-2, -3, -7, -8, -11): the stress/spawn additions to the
//! Director log analyzer, on fixtures derived from the real v0.1 fx run.

use mbench_vicehook::director_log::{analyze, parse, Analysis, HostFacts, LogStatus, DRIVE_CODES, ENTITY_COUNTS, SKIP_REASONS};

const OK: &str = include_str!("../fixtures/director/stress-spawn-ok-director.txt");
const UNRESOLVED: &str = include_str!("../fixtures/director/stress-unresolved-director.txt");
const LEFTOVER: &str = include_str!("../fixtures/director/stress-leftover-director.txt");
const CRASH: &str = include_str!("../fixtures/director/stress-crash-director.txt");
const HOOK_CLEAN: &str = include_str!("../fixtures/vh/logs/hook-clean.txt");
const HOOK_LEAK: &str = include_str!("../fixtures/vh/logs/hook-spawn-leak.txt");
const HOOK_CRASH: &str = include_str!("../fixtures/vh/logs/hook-spawn-crash.txt");
const HOOK_FAULT_BEFORE: &str = include_str!("../fixtures/vh/logs/hook-fault-before-gate.txt");

const HOST: HostFacts = HostFacts { marker_held: true };

fn lines(t: &str) -> Vec<String> {
    t.lines().map(String::from).collect()
}

fn run(log: &str, hook: &str) -> Analysis {
    analyze(Ok(log.as_bytes().to_vec()), Ok(lines(hook)), HOST)
}

fn foreign(log: &str, why: &str) {
    assert_eq!(parse(log.as_bytes()).unwrap_err(), LogStatus::ForeignLine, "{why}");
}

#[test]
fn closed_sets() {
    assert_eq!(SKIP_REASONS, ["ANCHOR_UNREACHED", "CAMERA_NOT_RENDERING", "SPAWN_UNRESOLVED", "ROUTE_BLOCKED", "VEHICLE_LEFTOVER", "SEAT_FAILED", "UNSEAT_FAILED"]);
    assert_eq!(DRIVE_CODES.len(), 6);
    assert_eq!(ENTITY_COUNTS, "unmeasured");
}

#[test]
fn spawn_scene_ok_is_valid_and_entity_counts_unmeasured() {
    let a = run(OK, HOOK_CLEAN);
    assert!(a.valid(), "{a:?}");
    assert_eq!(a.partial, None);
    assert_eq!(a.entity_counts, "unmeasured");
    let d = a.director.as_ref().unwrap();
    assert_eq!(d.spawn_scene, Some(2));
    assert!(d.spawn_prior_ok);
    assert_eq!(d.drive.len(), 1);
    // SECST-8: the serialised analysis never says "in band" for entities.
    let j = serde_json::to_string(&a).unwrap();
    assert!(j.contains("\"entity_counts\":\"unmeasured\""), "{j}");
    assert!(!j.to_lowercase().contains("in_band") && !j.to_lowercase().contains("in band"));
}

#[test]
fn drive_line_grammar_and_codes() {
    // Each bit excludes the window with its code.
    for (i, c) in DRIVE_CODES.iter().enumerate() {
        let a = run(&OK.replace("DRIVE 2 0", &format!("DRIVE 2 {}", 1u32 << i)), HOOK_CLEAN);
        assert!(a.window_exclusions.iter().any(|w| w.scene == 2 && w.codes == [*c]), "{c}: {a:?}");
    }
    let a = run(&OK.replace("DRIVE 2 0", "DRIVE 2 63"), HOOK_CLEAN);
    assert_eq!(a.window_exclusions[0].codes.len(), 6);
    // Closed grammar: integers only, known bits only, once, position rules.
    foreign(&OK.replace("DRIVE 2 0", "DRIVE 2 64"), "unknown bit");
    foreign(&OK.replace("DRIVE 2 0", "DRIVE 2 1.5"), "a float");
    foreign(&OK.replace("DRIVE 2 0", "DRIVE 2 -1"), "negative");
    foreign(&OK.replace("DRIVE 2 0", "DRIVE 2"), "no value");
    foreign(&OK.replace("DRIVE 2 0", "DRIVE 2 0 12"), "an extra argument");
    foreign(&OK.replace("496991 DRIVE 2 0\n", "496991 DRIVE 2 0\n496991 DRIVE 2 0\n"), "twice");
    foreign(&OK.replace("496991 DRIVE 2 0\n", "").replace("496991 SCENE 2 MEASURE_CLOSE\n", "496991 DRIVE 2 0\n496991 SCENE 2 MEASURE_CLOSE\n"), "inside the window");
    foreign(&OK.replace("496991 DRIVE 2 0\n", "").replace("497007 TEARDOWN 2 1\n", "497007 TEARDOWN 2 1\n497007 DRIVE 2 0\n"), "after teardown");
    // Only the spawn scene drives.
    foreign(&OK.replace("376951 SCENE 2 SPAWN\n", ""), "DRIVE without a SPAWN step");
}

#[test]
fn spawn_step_position_rules() {
    foreign(&OK.replace("376951 SCENE 2 SPAWN\n", "376951 SCENE 2 SPAWN\n376951 SCENE 2 SPAWN\n"), "twice");
    foreign(&OK.replace("376951 SCENE 2 SPAWN\n", "").replace("376968 SCENE 2 SETTLE\n", "376968 SCENE 2 SETTLE\n376968 SCENE 2 SPAWN\n"), "after SETTLE");
    foreign(&OK.replace("376951 SCENE 2 SPAWN\n", "").replace("373927 SCENE 2 TELEPORT\n", "373926 SCENE 2 SPAWN\n373927 SCENE 2 TELEPORT\n"), "before TELEPORT");
    // After the spawn step no other scene appears (the spawn scene is last).
    let i = OK.find("376951 SCENE 2 SPAWN\n").unwrap() + "376951 SCENE 2 SPAWN\n".len();
    foreign(&format!("{}376952 SCENE 1 STAGE\n{}", &OK[..i], &OK[i..]), "another scene after SPAWN");
}

#[test]
fn spawn_unresolved_is_a_skip_not_a_failure() {
    let a = run(UNRESOLVED, HOOK_LEAK);
    assert!(a.valid(), "{a:?}");
    assert!(a.codes.contains(&"SPAWN_UNRESOLVED"));
    // SECST-11: "not done after" maps to SPAWN_LEAK.
    assert!(a.codes.contains(&"SPAWN_LEAK"), "{a:?}");
    assert!(!a.invalid.contains(&"ANCHOR_UNREACHED"));
    // Position: only after the scene's SPAWN step, never with a window.
    foreign(&UNRESOLVED.replace("376951 SCENE 2 SPAWN\n", ""), "without SPAWN");
    foreign(&OK.replace("496991 DRIVE 2 0\n", "496991 SKIP 2 SPAWN_UNRESOLVED\n"), "after a window");
}

#[test]
fn route_blocked_rules() {
    // Before the spawn, after the teleport: a run code, the run stays valid.
    let i = UNRESOLVED.find("376951 SCENE 2 SPAWN\n").unwrap();
    let blocked = format!("{}376951 SKIP 2 ROUTE_BLOCKED\n376951 SCENE 2 TEARDOWN\n376968 TEARDOWN 2 1\n376968 SCENE 2 DONE\n376968 END\n", &UNRESOLVED[..i]);
    let a = run(&blocked, HOOK_CLEAN);
    assert!(a.valid(), "{a:?}");
    assert!(a.codes.contains(&"ROUTE_BLOCKED"));
    // Never after the spawn step.
    foreign(&UNRESOLVED.replace("SKIP 2 SPAWN_UNRESOLVED", "SKIP 2 ROUTE_BLOCKED"), "after SPAWN");
    // Never before the scene's teleport.
    foreign(&blocked.replace("373927 SCENE 2 TELEPORT\n", ""), "before TELEPORT");
}

#[test]
fn vehicle_leftover_invalidates_and_forces_teardown_zero() {
    let a = run(LEFTOVER, HOOK_CLEAN);
    assert!(a.invalid.contains(&"VEHICLE_LEFTOVER"), "{a:?}");
    assert!(a.invalid.contains(&"TEARDOWN_INCOMPLETE"));
    assert!(!a.valid());
    foreign(&LEFTOVER.replace("497007 TEARDOWN 2 0\n", "497007 TEARDOWN 2 1\n"), "leftover with a clean result");
    foreign(&LEFTOVER.replace("497007 SKIP 2 VEHICLE_LEFTOVER\n", "497007 SKIP 2 VEHICLE_LEFTOVER\n497007 SKIP 2 VEHICLE_LEFTOVER\n"), "twice");
    foreign(&LEFTOVER.replace("496991 SCENE 2 TEARDOWN\n497007 SKIP 2 VEHICLE_LEFTOVER\n", "497007 SKIP 2 VEHICLE_LEFTOVER\n496991 SCENE 2 TEARDOWN\n"), "before teardown");
    foreign(&LEFTOVER.replace("376951 SCENE 2 SPAWN\n", "").replace("496991 DRIVE 2 0\n", ""), "no spawn in the scene");
}

#[test]
fn spawn_crash_partial_follows_secmo4_3() {
    // (a)-(c): crash after the gate in the last scene, earlier scenes clean: partial.
    let a = run(CRASH, HOOK_CRASH);
    assert_eq!(a.partial, Some("SPAWN_CRASH"), "{a:?}");
    assert!(a.invalid.is_empty());
    assert!(!a.valid(), "a partial run is never valid");
    assert_eq!(a.exit(), 3);
    // No fault, only the missing END: still partial.
    assert_eq!(run(CRASH, HOOK_LEAK).partial, Some("SPAWN_CRASH"));
    // A fault before the gate stays invalid.
    let a = run(CRASH, HOOK_FAULT_BEFORE);
    assert_eq!(a.partial, None);
    assert!(a.invalid.contains(&"VICEHOOK_FAULT"));
    // No gate marker: no conversion.
    let a = run(CRASH, HOOK_CLEAN);
    assert_eq!(a.partial, None);
    assert!(a.invalid.contains(&"DIRECTOR_NO_END"));
    // (d): other codes stay invalid (LOG_CAP, marker missed, plugins unloaded).
    let a = run(&format!("{CRASH}LOG_CAP\n"), HOOK_CRASH);
    assert_eq!(a.partial, None);
    let a = analyze(Ok(CRASH.as_bytes().to_vec()), Ok(lines(HOOK_CRASH)), HostFacts { marker_held: false });
    assert_eq!(a.partial, None);
    let a = run(CRASH, &format!("{HOOK_CRASH}[12:06:18.000] plugins unloaded\n"));
    assert_eq!(a.partial, None);
    // (b): an earlier scene with a failed teardown blocks the conversion.
    let a = run(&CRASH.replace("TEARDOWN 1 1", "TEARDOWN 1 0"), HOOK_CRASH);
    assert_eq!(a.partial, None, "{a:?}");
    // (a): the spawn scene must be the last armed scene.
    let a = run(&CRASH.replace("scenes=3", "scenes=4"), HOOK_CRASH);
    assert_eq!(a.partial, None);
    // The gate must name the spawn scene, once.
    assert_eq!(run(CRASH, &HOOK_CRASH.replace("SPAWN_GATE 2", "SPAWN_GATE 1")).partial, None);
    // G2: up to 3 gates for the spawn scene (one per spawn call of the combat scene); a fourth is foreign.
    let g = "[12:06:16.951] lbench-director: SPAWN_GATE 2\n";
    let twice = HOOK_CRASH.replace(g, &g.repeat(2));
    assert_eq!(run(CRASH, &twice).partial, Some("SPAWN_CRASH"));
    let four = HOOK_CRASH.replace(g, &g.repeat(4));
    assert_eq!(run(CRASH, &four).partial, None);
    let mixed = HOOK_CRASH.replace(g, &format!("{g}[12:06:16.952] lbench-director: SPAWN_GATE 1\n"));
    assert_eq!(run(CRASH, &mixed).partial, None);
}

#[test]
fn hook_spawn_lines_map_or_are_foreign() {
    // A spawn message without the gate, or a ped/object/give message: SPAWN_FOREIGN.
    let no_gate = HOOK_LEAK.replace("[12:06:16.951] lbench-director: SPAWN_GATE 2\n", "");
    assert!(run(OK, &no_gate).invalid.contains(&"SPAWN_FOREIGN"));
    assert!(run(OK, &format!("{HOOK_CLEAN}[12:06:30.000] spawnPed: no ped task type in this script program\n")).invalid.contains(&"SPAWN_FOREIGN"));
    assert!(run(OK, &format!("{HOOK_LEAK}[12:06:30.000] spawnVehicle: something new\n")).invalid.contains(&"SPAWN_FOREIGN"));
    // Each pinned message maps to its code.
    for (l, c) in mbench_vicehook::log::SPAWN_HOOK_LINES {
        let h = HOOK_LEAK.replace("spawnVehicle: not done after 300 frames", l);
        let a = run(UNRESOLVED, &h);
        assert!(a.codes.contains(&c) && a.valid(), "{c}: {a:?}");
    }
    // The ViceHook log analyzer knows these lines (no VH_UNPARSED).
    for m in ["lbench-director: SPAWN_GATE 2", "the game's TLS slot is 16", "spawnVehicle: not done after 300 frames"] {
        assert!(mbench_vicehook::log::is_spawn_line(m), "{m}");
    }
    assert!(!mbench_vicehook::log::is_spawn_line("lbench-director: SPAWN_GATE x"));
    assert!(!mbench_vicehook::log::is_spawn_line("spawnVehicle: not done after 299 frames"));
}

// ---- R21 S4a/S4b/S6: SEAT, ROUTE and ROUTE_BLOCKED after the seat.

fn with_seat(extra_after_drive: &str) -> String {
    let mut out = String::new();
    for l in OK.lines() {
        out.push_str(l);
        out.push('\n');
        if l.ends_with(" SCENE 2 STAGE") {
            out.push_str("376960 SCENE 2 SEAT\n");
        }
        if l.ends_with(" DRIVE 2 0") {
            out.push_str(extra_after_drive);
        }
    }
    out
}

#[test]
fn s4b_route_lines_parse_and_codes() {
    use mbench_vicehook::director_log::ROUTE_CODES;
    assert_eq!(ROUTE_CODES, ["OK", "STUCK", "JUMP", "WANTED", "DEVIATION", "LOST", "UNFINISHED", "UNTRIED"]);
    let a = run(&with_seat("496991 ROUTE 2 0 0\n496991 ROUTE 2 1 7\n"), HOOK_CLEAN);
    assert!(a.valid(), "{a:?}");
    let f = a.director.as_ref().unwrap();
    assert_eq!(f.routes.len(), 2);
    assert_eq!((f.routes[0].candidate, f.routes[0].code, f.routes[1].code), (0, "OK", "UNTRIED"));
    assert!(!a.codes.contains(&"ROUTE_BLOCKED"));
    let b = run(&with_seat("496991 ROUTE 2 0 1\n496991 ROUTE 2 1 0\n"), HOOK_CLEAN);
    assert!(b.valid() && b.codes.contains(&"ROUTE_BLOCKED"), "a blocked candidate is a run code, the fallback ran: {b:?}");
}

#[test]
fn s4b_route_lines_closed_grammar() {
    foreign(&OK.replace("496991 DRIVE 2 0\n", "496991 DRIVE 2 0\n496991 ROUTE 2 0 0\n"), "ROUTE without a SEAT");
    foreign(&with_seat("496991 ROUTE 2 0 0\n496991 ROUTE 2 0 0\n"), "a candidate twice");
    foreign(&with_seat("496991 ROUTE 2 8 0\n"), "candidate 8");
    foreign(&with_seat("496991 ROUTE 2 0 8\n"), "code 8");
    foreign(&with_seat("496991 ROUTE 2 0\n"), "short line");
    foreign(&with_seat("496991 ROUTE 2 0 0 1\n"), "long line");
    foreign(&with_seat("496991 ROUTE 2 -1 0\n"), "a sign");
    foreign(&with_seat("").replace("497007 TEARDOWN 2 1\n", "497007 TEARDOWN 2 1\n497007 ROUTE 2 0 0\n"), "ROUTE after the teardown result");
    foreign(&with_seat("").replace("376960 SCENE 2 SEAT\n", "376960 SCENE 2 SEAT\n376960 SCENE 2 SEAT\n"), "SEAT twice");
}

#[test]
fn s4b_route_blocked_skip_after_seat() {
    let mut log = String::new();
    for l in with_seat("").lines() {
        if l.ends_with(" SCENE 2 SETTLE") {
            log.push_str(l);
            log.push('\n');
            log.push_str("400000 ROUTE 2 0 1\n400000 ROUTE 2 1 1\n400000 SKIP 2 ROUTE_BLOCKED\n400000 SCENE 2 TEARDOWN\n400016 TEARDOWN 2 1\n400016 SCENE 2 DONE\n400016 END\n");
            break;
        }
        log.push_str(l);
        log.push('\n');
    }
    let a = run(&log, HOOK_CLEAN);
    assert!(a.codes.contains(&"ROUTE_BLOCKED"), "{a:?}");
    assert_eq!(a.director.as_ref().unwrap().route_skips, vec![2]);
}

// ---- G1-G3: the COMBAT <s> counts line (once per window, after WINDOW, counts only).

#[test]
fn combat_line() {
    let at = "496991 DRIVE 2 0\n";
    let line = "496991 COMBAT 2 shots=90 shot_skips=2 blasts=22 blast_skips=2 cars=3 cars_alive=3\n";
    let a = run(&OK.replace(at, &format!("{line}{at}")), HOOK_CLEAN);
    assert!(a.valid() && a.window_exclusions.is_empty(), "{a:?}");
    let c = &a.director.as_ref().unwrap().combat;
    assert_eq!((c.len(), c[0].scene, c[0].shots, c[0].blast_skips, c[0].cars_alive), (1, 2, 90, 2, 3));
    foreign(&OK.replace(at, &format!("{line}{line}{at}")), "twice");
    foreign(&OK.replace(at, &format!("{}{at}", line.replace("cars=3 cars_alive=3", "cars=4 cars_alive=3"))), "four cars");
    foreign(&OK.replace(at, &format!("{}{at}", line.replace("cars=3 cars_alive=3", "cars=2 cars_alive=3"))), "more alive than spawned");
    foreign(&OK.replace("436975 SCENE 2 MEASURE_OPEN\n", &format!("436975 SCENE 2 MEASURE_OPEN\n{line}")), "inside the window");
}

// ---- R26 S8: the CROWD <s> line (once per window, after WINDOW, counts only, optional).

#[test]
fn crowd_line() {
    let at = "496991 DRIVE 2 0\n";
    let line = "496991 CROWD 2 peds=4/9/17 vehicles=1/3/6 samples=58 bad=1\n";
    let a = run(&OK.replace(at, &format!("{line}{at}")), HOOK_CLEAN);
    assert!(a.valid() && a.window_exclusions.is_empty(), "{a:?}");
    let c = &a.director.as_ref().unwrap().crowd;
    assert_eq!((c.len(), c[0].scene, c[0].peds, c[0].vehicles, c[0].samples, c[0].bad), (1, 2, [4, 9, 17], [1, 3, 6], Some(58), Some(1)));
    assert!(c[0].has_data());
    // The short form (no samples/bad) and the empty window (samples=0, all zero).
    let s = run(&OK.replace(at, &format!("496991 CROWD 2 peds=4/9/17 vehicles=1/3/6\n{at}")), HOOK_CLEAN);
    assert!(s.valid() && s.director.as_ref().unwrap().crowd[0].samples.is_none(), "{s:?}");
    let z = run(&OK.replace(at, &format!("496991 CROWD 2 peds=0/0/0 vehicles=0/0/0 samples=0 bad=12\n{at}")), HOOK_CLEAN);
    assert!(z.valid() && !z.director.as_ref().unwrap().crowd[0].has_data(), "{z:?}");
    // Backward compatible: a log without CROWD parses and serialises without the field.
    let none = run(OK, HOOK_CLEAN);
    assert!(none.director.as_ref().unwrap().crowd.is_empty());
    assert!(!serde_json::to_string(&none).unwrap().contains("\"crowd\""));
    foreign(&OK.replace(at, &format!("{line}{line}{at}")), "twice");
    foreign(&OK.replace(at, &format!("{}{at}", line.replace("peds=4/9/17", "peds=9/4/17"))), "unordered");
    foreign(&OK.replace(at, &format!("{}{at}", line.replace("vehicles=1/3/6", "vehicles=1/3/1025"))), "over the count cap");
    foreign(&OK.replace(at, &format!("{}{at}", line.replace("samples=58", "samples=513"))), "over the sample cap");
    foreign(&OK.replace(at, &format!("496991 CROWD 2 peds=1/1/1 vehicles=0/0/0 samples=0 bad=0\n{at}")), "counts without a sample");
    foreign(&OK.replace(at, &format!("496991 CROWD 2 peds=4/9 vehicles=1/3/6\n{at}")), "a short triple");
    foreign(&OK.replace(at, &format!("496991 CROWD 2 peds=4/9/17 vehicles=1/3/6 samples=58\n{at}")), "samples without bad");
    foreign(&OK.replace("436975 SCENE 2 MEASURE_OPEN\n", &format!("436975 SCENE 2 MEASURE_OPEN\n{line}")), "inside the window");
}

// ---- R21 player guard: PLAYER <s> <u> excludes the window.

#[test]
fn guard_player_line() {
    use mbench_vicehook::director_log::PLAYER_CODES;
    assert_eq!(PLAYER_CODES, ["PLAYER_DEAD", "PLAYER_HEALTH0", "PLAYER_WATER", "PLAYER_FALL"]);
    let at = "496991 DRIVE 2 0\n";
    let clean = run(&OK.replace(at, &format!("496991 PLAYER 2 0\n{at}")), HOOK_CLEAN);
    assert!(clean.valid() && clean.window_exclusions.is_empty(), "{clean:?}");
    let a = run(&OK.replace(at, &format!("496991 PLAYER 2 12\n{at}")), HOOK_CLEAN);
    let w = a.window_exclusions.iter().find(|w| w.scene == 2).expect("excluded");
    assert!(w.codes.contains(&"PLAYER_WATER") && w.codes.contains(&"PLAYER_FALL") && !w.codes.contains(&"PLAYER_DEAD"), "{a:?}");
    foreign(&OK.replace(at, &format!("496991 PLAYER 2 16\n{at}")), "an unknown bit");
    // Optional z diagnostics (decimetres): parsed, backward-compatible, never change the verdict.
    let z = run(&OK.replace(at, &format!("496991 PLAYER 2 0 z0=10038 zmin=10038 drop=0\n{at}")), HOOK_CLEAN);
    assert!(z.valid() && z.window_exclusions.is_empty(), "{z:?}");
    assert_eq!(z.director.as_ref().unwrap().player_z, vec![(2, 10038, 10038, 0)]);
    let zf = run(&OK.replace(at, &format!("496991 PLAYER 2 8 z0=10038 zmin=9500 drop=538\n{at}")), HOOK_CLEAN);
    assert!(zf.window_exclusions.iter().any(|w| w.scene == 2 && w.codes.contains(&"PLAYER_FALL")), "{zf:?}");
    foreign(&OK.replace(at, &format!("496991 PLAYER 2 0 z0=10038\n{at}")), "a partial z set");
    foreign(&OK.replace(at, &format!("496991 PLAYER 2 0 z0=x zmin=1 drop=1\n{at}")), "a non-numeric z");
    foreign(&OK.replace(at, &format!("496991 PLAYER 2 0\n496991 PLAYER 2 0\n{at}")), "twice");
    foreign(&OK.replace("436975 SCENE 2 MEASURE_OPEN\n", "436975 SCENE 2 MEASURE_OPEN\n436975 PLAYER 2 0\n"), "inside the window");
}
