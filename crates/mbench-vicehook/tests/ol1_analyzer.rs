// SPDX-License-Identifier: GPL-3.0-or-later
//! OL1 (ONE LAUNCH): the analyzer accepts a seated drive scene followed by a
//! later spawn scene (combat) in one log, with the `SCENE <s> RESET` step, and
//! still refuses every order the Director never writes.

use mbench_vicehook::director_log::{analyze, parse, Analysis, HostFacts, LogStatus, STEPS};

const OK: &str = include_str!("../fixtures/director/stress-spawn-ok-director.txt");
const HOOK_CLEAN: &str = include_str!("../fixtures/vh/logs/hook-clean.txt");
const HOOK_LEAK: &str = include_str!("../fixtures/vh/logs/hook-spawn-leak.txt");

fn lines(t: &str) -> Vec<String> {
    t.lines().map(String::from).collect()
}

fn run(log: &str, hook: &str) -> Analysis {
    analyze(Ok(log.as_bytes().to_vec()), Ok(lines(hook)), HostFacts { marker_held: true })
}

fn foreign(log: &str, why: &str) {
    assert_eq!(parse(log.as_bytes()).unwrap_err(), LogStatus::ForeignLine, "{why}");
}

/// The OK fixture's scene 2 seated (the drive), without its END.
fn drive_part(seat: bool) -> String {
    let mut out = String::new();
    for l in OK.lines() {
        if l.ends_with(" END") {
            continue;
        }
        out.push_str(&l.replace("scenes=3", "scenes=4"));
        out.push('\n');
        if seat && l.ends_with(" SCENE 2 STAGE") {
            out.push_str("376960 SCENE 2 SEAT\n");
        }
    }
    out
}

/// Scene 2's block of the OK fixture renumbered to `to`, 200 s later, with
/// `RESET` right after its GATE when `reset` (the combat scene after the drive).
fn next_scene(to: u32, reset: bool) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in OK.lines() {
        if l.ends_with(" SCENE 2 GATE") {
            on = true;
        }
        if !on || l.ends_with(" END") {
            continue;
        }
        let (t, rest) = l.split_once(' ').unwrap();
        let t: u64 = t.parse().unwrap();
        let rest = rest.replacen(" 2 ", &format!(" {to} "), 1).replace("SCENE 2", &format!("SCENE {to}"));
        let rest = if rest.starts_with("DRIVE 2") || rest.starts_with("SELF 2") || rest.starts_with("DENSITY 2") || rest.starts_with("WINDOW 2") || rest.starts_with("TEARDOWN 2") { rest.replacen(" 2", &format!(" {to}"), 1) } else { rest };
        out.push_str(&format!("{} {rest}\n", t + 200_000));
        if reset && l.ends_with(" SCENE 2 GATE") {
            out.push_str(&format!("{} SCENE {to} RESET\n", t + 200_000));
        }
    }
    out
}

fn chain() -> String {
    format!("{}{}697007 END\n", drive_part(true), next_scene(3, true))
}

#[test]
fn reset_is_a_known_step() {
    assert!(STEPS.contains(&"RESET"));
    let c = chain();
    assert!(c.contains("571910 SCENE 3 GATE\n571910 SCENE 3 RESET\n") && c.contains("576951 SCENE 3 SPAWN\n") && c.contains("697007 TEARDOWN 3 1\n"), "{c}");
}

#[test]
fn drive_then_combat_in_one_log_is_valid() {
    let a = run(&chain(), HOOK_CLEAN);
    assert!(a.valid(), "{a:?}");
    let d = a.director.as_ref().unwrap();
    assert_eq!(d.spawn_scene, Some(3));
    assert!(d.spawn_prior_ok, "the drive scene closed with its window and TEARDOWN 2 1");
    assert_eq!(d.windows.len(), 4);
    // The hook's gates: the drive's one gate first, then the combat scene's (up to 3).
    let g = "[12:06:16.951] lbench-director: SPAWN_GATE 2\n";
    let two = HOOK_LEAK.replace(g, &format!("{g}[12:08:16.951] lbench-director: SPAWN_GATE 3\n[12:08:19.951] lbench-director: SPAWN_GATE 3\n"));
    let a = run(&chain(), &two);
    assert!(!a.invalid.contains(&"SPAWN_FOREIGN"), "{a:?}");
    // Combat's gate before the drive's, or a second drive gate: foreign.
    let swapped = HOOK_LEAK.replace(g, "[12:06:16.951] lbench-director: SPAWN_GATE 3\n[12:06:16.952] lbench-director: SPAWN_GATE 2\n");
    assert!(run(&chain(), &swapped).invalid.contains(&"SPAWN_FOREIGN"));
    let twice = HOOK_LEAK.replace(g, &format!("{g}{g}[12:08:16.951] lbench-director: SPAWN_GATE 3\n"));
    assert!(run(&chain(), &twice).invalid.contains(&"SPAWN_FOREIGN"));
}

#[test]
fn a_later_scene_needs_a_clean_seated_scene_before_it() {
    // No SEAT in scene 2: after its spawn no other scene may appear (as before OL1).
    foreign(&format!("{}{}697007 END\n", drive_part(false), next_scene(3, false)), "a scene after an unseated spawn scene");
    // The seated scene's teardown was not clean.
    foreign(&chain().replace("497007 TEARDOWN 2 1\n", "497007 TEARDOWN 2 0\n"), "a scene after a failed seated teardown");
    // OL2: a second SEAT (two seated scenes) is now a valid chain; a SEAT after a seated
    // scene that did not close clean is still foreign.
    assert!(run(&chain().replace("576951 SCENE 3 STAGE\n", "576951 SCENE 3 STAGE\n576960 SCENE 3 SEAT\n"), HOOK_CLEAN).valid());
    foreign(&chain().replace("497007 TEARDOWN 2 1\n", "497007 TEARDOWN 2 0\n").replace("576951 SCENE 3 STAGE\n", "576951 SCENE 3 STAGE\n576960 SCENE 3 SEAT\n"), "a second seat after an unclean seated teardown");
}

#[test]
fn reset_position_rules() {
    foreign(&chain().replace("571910 SCENE 3 RESET\n", "571910 SCENE 3 RESET\n571910 SCENE 3 RESET\n"), "RESET twice");
    foreign(&chain().replace("571910 SCENE 3 RESET\n", "").replace("571910 SCENE 3 PIN\n", "571910 SCENE 3 PIN\n571910 SCENE 3 RESET\n"), "RESET after PIN");
    // RESET with no seated scene before it (and not the log's first scene).
    let i = OK.find("371910 SCENE 2 GATE\n").unwrap() + "371910 SCENE 2 GATE\n".len();
    foreign(&format!("{}371910 SCENE 2 RESET\n{}", &OK[..i], &OK[i..]), "RESET without a seated scene before it");
    // Without the RESET line the chain still parses (the step is the Director's record, never required).
    assert!(run(&chain().replace("571910 SCENE 3 RESET\n", ""), HOOK_CLEAN).valid());
}

#[test]
fn a_session_part_slice_may_start_with_reset() {
    // The combat part's sliced log: its first scene starts with GATE, RESET.
    let head: String = OK.lines().take_while(|l| !l.contains(" SCENE 0 GATE")).map(|l| format!("{}\n", l.replace("scenes=3", "scenes=1"))).collect();
    let part = format!("{head}{}697007 END\n", next_scene(0, true));
    assert!(part.contains(" SCENE 0 RESET\n"), "{part}");
    let a = run(&part, HOOK_CLEAN);
    assert!(a.valid(), "{a:?}");
}

// ---- OL2: several drives in one launch.

/// Scene 2's block of the OK fixture renumbered to `to`, `dt` ms later, with `RESET`
/// right after its GATE and (when `seat`) `SEAT` right after its STAGE.
fn scene_at(to: u32, dt: u64, seat: bool) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in OK.lines() {
        if l.ends_with(" SCENE 2 GATE") {
            on = true;
        }
        if !on || l.ends_with(" END") {
            continue;
        }
        let (t, rest) = l.split_once(' ').unwrap();
        let t: u64 = t.parse::<u64>().unwrap() + dt;
        let rest = rest.replacen(" 2 ", &format!(" {to} "), 1).replace("SCENE 2", &format!("SCENE {to}"));
        let rest = if rest.starts_with("DRIVE 2") || rest.starts_with("SELF 2") || rest.starts_with("DENSITY 2") || rest.starts_with("WINDOW 2") || rest.starts_with("TEARDOWN 2") { rest.replacen(" 2", &format!(" {to}"), 1) } else { rest };
        out.push_str(&format!("{t} {rest}\n"));
        if l.ends_with(" SCENE 2 GATE") {
            out.push_str(&format!("{t} SCENE {to} RESET\n"));
        }
        if seat && l.ends_with(" SCENE 2 STAGE") {
            out.push_str(&format!("{} SCENE {to} SEAT\n", t + 9));
        }
    }
    out
}

/// `k` seated drive scenes (2..2+k-1; the first is the OK fixture's scene 2) then the
/// last spawn scene (scene 2+k, not seated), each later scene with its RESET.
fn drives(k: u32) -> String {
    let mut log = drive_part(true).replace("scenes=4", &format!("scenes={}", 3 + k));
    for i in 1..k {
        log.push_str(&scene_at(2 + i, 200_000 * u64::from(i), true));
    }
    log.push_str(&scene_at(2 + k, 200_000 * u64::from(k), false));
    log.push_str(&format!("{} END\n", 497_008 + 200_000 * u64::from(k)));
    log
}

#[test]
fn ol2_several_drives_then_combat_in_one_log_are_valid() {
    assert_eq!(mbench_vicehook::director_log::SEATS_MAX, 4);
    for k in 2..=4u32 {
        let log = drives(k);
        assert_eq!(log.matches(" SEAT\n").count(), k as usize, "{log}");
        assert_eq!(log.matches(" RESET\n").count(), k as usize);
        let a = run(&log, HOOK_CLEAN);
        assert!(a.valid(), "{k} drives: {a:?}");
        let d = a.director.as_ref().unwrap();
        assert_eq!(d.spawn_scene, Some(2 + k));
        assert!(d.spawn_prior_ok, "every drive closed with its window and a clean teardown");
        assert_eq!(d.windows.len(), 3 + k as usize);
    }
    // A fifth seated scene is foreign (the plugin's seat cap).
    foreign(&drives(5), "five seated scenes");
    // A later drive after a drive whose teardown was not clean is foreign.
    foreign(&drives(2).replace("697007 TEARDOWN 3 1\n", "697007 TEARDOWN 3 0\n"), "a scene after a failed seated teardown");
}

#[test]
fn ol2_hook_gates_of_several_drives_come_one_each_in_order() {
    // The hook's gates: each drive's one gate in order, then the last spawn scene's (up to 3).
    let g = "[12:06:16.951] lbench-director: SPAWN_GATE 2\n";
    let ok = HOOK_LEAK.replace(g, &format!("{g}[12:08:16.951] lbench-director: SPAWN_GATE 3\n[12:10:16.951] lbench-director: SPAWN_GATE 4\n[12:10:19.951] lbench-director: SPAWN_GATE 4\n"));
    let a = run(&drives(2), &ok);
    assert!(!a.invalid.contains(&"SPAWN_FOREIGN"), "{a:?}");
    // The second drive's gate before the first's, a drive gate twice, or a drive gate after the
    // last scene's: foreign.
    for bad in [
        HOOK_LEAK.replace(g, "[12:06:16.951] lbench-director: SPAWN_GATE 3\n[12:06:16.952] lbench-director: SPAWN_GATE 2\n[12:10:16.951] lbench-director: SPAWN_GATE 4\n"),
        HOOK_LEAK.replace(g, &format!("{g}[12:08:16.951] lbench-director: SPAWN_GATE 3\n[12:08:17.951] lbench-director: SPAWN_GATE 3\n[12:10:16.951] lbench-director: SPAWN_GATE 4\n")),
        HOOK_LEAK.replace(g, &format!("{g}[12:10:16.951] lbench-director: SPAWN_GATE 4\n[12:10:17.951] lbench-director: SPAWN_GATE 3\n")),
    ] {
        assert!(run(&drives(2), &bad).invalid.contains(&"SPAWN_FOREIGN"), "{bad}");
    }
}
