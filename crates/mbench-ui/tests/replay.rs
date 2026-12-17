// SPDX-License-Identifier: GPL-3.0-or-later
//! Replays the real Director logs of `crates/mbench/tests/fixtures/progress`
//! through mbench's own progress module (the producer of the plain lines),
//! then through the launcher's parser and overlay state machine.

#[allow(dead_code, unused, clippy::all)]
#[path = "../../mbench/src/progress.rs"]
mod progress;

use mbench_ui::overlay::{detail, shown_stage, DetailInput, Gate, SceneTiming};
use mbench_ui::parse::{progress_line, Sensitive, Stage, STAGES};

const DONE: &str = include_str!("../../mbench/tests/fixtures/progress/done/lbench-director.log.txt");
const LIVE: &str = include_str!("../../mbench/tests/fixtures/progress/live/lbench-director.log.txt");
const REFUSED: &str = include_str!("../../mbench/tests/fixtures/progress/refused/lbench-director.log.txt");

fn prefix(log: &str, n: usize) -> String {
    log.lines().take(n).collect::<Vec<_>>().join("\n")
}

/// The plain line mbench prints after the first `n` log lines.
fn plain(log: &str, n: usize) -> String {
    let snap = progress::Snap::parse(&prefix(log, n));
    progress::plain_line(&snap, &progress::Ctx::new())
}

fn word(s: Stage) -> &'static str {
    STAGES.iter().find(|(st, _)| *st == s).unwrap().1
}

#[test]
fn every_prefix_of_every_fixture_parses_with_the_same_stage() {
    let sens = Sensitive::default();
    for (name, log) in [("done", DONE), ("live", LIVE), ("refused", REFUSED)] {
        for n in 1..=log.lines().count() {
            let snap = progress::Snap::parse(&prefix(log, n));
            let line = progress::plain_line(&snap, &progress::Ctx::new());
            let p = progress_line(&line, &sens).unwrap_or_else(|| panic!("{name} prefix {n}: {line:?} did not parse"));
            assert_eq!(word(p.stage), snap.stage.name(), "{name} {n}");
            assert!(p.pct <= 100);
            assert_eq!(p.launch, (1, 1));
        }
    }
}

#[test]
fn done_run_ends_at_100_and_refused_run_shows_its_code() {
    let sens = Sensitive::default();
    let n = DONE.lines().count();
    let p = progress_line(&plain(DONE, n), &sens).unwrap();
    assert_eq!((p.stage, p.pct), (Stage::Done, 100));
    let n = REFUSED.lines().count();
    let p = progress_line(&plain(REFUSED, n), &sens).unwrap();
    assert_eq!(p.stage, Stage::Refused);
    assert!(p.event.as_deref().is_some_and(|e| e.starts_with("refused: ")), "{:?}", p.event);
}

/// SECUI-4 as amended 2026-12-13: the strip is visible in every live stage of
/// the real run, including each scene's settle and measure, and hidden only at Done.
#[test]
fn overlay_is_visible_through_settle_and_measure_in_the_real_run() {
    let sens = Sensitive::default();
    let lines: Vec<&str> = DONE.lines().collect();
    let mut gate = Gate::new();
    let (mut settles, mut visible_in_settle) = (0, 0);
    for n in 1..=lines.len() {
        let p = progress_line(&plain(DONE, n), &sens).unwrap();
        let visible = gate.update(p.stage);
        if lines[n - 1].ends_with(" SETTLE") {
            settles += 1;
            visible_in_settle += usize::from(visible);
        }
        if visible {
            assert!(shown_stage(p.stage), "{:?}", p.stage);
        }
    }
    assert_eq!(settles, 2, "the done fixture has two scenes");
    assert_eq!(visible_in_settle, 2);
    assert!(!gate.update(Stage::Done));
}

#[test]
fn live_run_replays_without_a_failure() {
    let sens = Sensitive::default();
    let mut gate = Gate::new();
    for n in 1..=LIVE.lines().count() {
        let p = progress_line(&plain(LIVE, n), &sens).unwrap();
        let _ = gate.update(p.stage);
    }
}

/// The advanced overlay detail builds from every real progress line of the
/// done fixture: stage/scene/timing fields stay plain ASCII, bounded and
/// consistent with the parsed line, and the standard header is preserved.
#[test]
fn advanced_overlay_detail_replays_every_real_progress_line() {
    let sens = Sensitive::default();
    let mut timing = SceneTiming::new();
    for name in ["done", "live", "refused"] {
        let log = match name {
            "done" => DONE,
            "live" => LIVE,
            _ => REFUSED,
        };
        timing.reset();
        for n in 1..=log.lines().count() {
            let p = progress_line(&plain(log, n), &sens).unwrap();
            let elapsed = u64::from(p.elapsed_s);
            let timing_view = timing.update(p.launch, p.scene, elapsed);
            let line = mbench_ui::view::overlay_line(&p, elapsed);
            let d = detail(&DetailInput {
                line: &line,
                pct: mbench_ui::view::overlay_pct(&p),
                stage: p.stage,
                in_stage_ms: (n as u64) * 1_000,
                launch: p.launch,
                scene: p.scene,
                scene_label: "Scene label",
                scene_pct: mbench_ui::view::scene_pct(p.pct, p.scene, p.stage),
                overall_pct: p.pct,
                part: "Part 1/1: Test",
                event: p.event.as_deref(),
                timing: timing_view,
            });
            assert_eq!(d.line, line, "{name} prefix {n}");
            assert!(d.stage_line.starts_with("Stage: "), "{}", d.stage_line);
            if let (Some(j), Some(m)) = p.scene {
                assert!(d.scene.starts_with(&format!("{j}/{m} ")), "{}", d.scene);
            }
            assert_eq!(d.event, p.event.as_deref().unwrap_or("-"), "{name} {n}");
            for s in [&d.line, &d.stage_line, &d.scene, &d.part, &d.overall, &d.scene_time, &d.scene_pace, &d.event] {
                assert!(s.is_ascii() && !s.contains('\\') && s.len() <= 200, "{name} {n}: {s:?}");
            }
        }
    }
}
