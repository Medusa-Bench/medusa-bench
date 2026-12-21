// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.5: replays the stage timings of real runs (`testdata/eta`: the launch time of each stage
//! line the launcher saw, stage and scene numbers only) through the launcher's estimate
//! ([`mbench_ui::eta`]) and display smoothing ([`mbench_ui::view::Smooth`]) every half second,
//! and checks what the user sees against the real time left to Done.
//!
//! Live 0.1.5 fault (Standard with explosions, 12.2 min to Done): at 4:25 the launcher said
//! "Left ~2:47" with 8 min left, the ETA jumped 1:53 -> 3:12 -> 6:39 -> 4:38, and the HUD read
//! "Measuring 99%" for whole measuring windows.

use mbench_ui::args::{Pack, EVERY};
use mbench_ui::eta::{self, At, Eta};
use mbench_ui::parse::{Progress, Stage};
use mbench_ui::view::{self, PartState, Smooth};

const RUNS: [(&str, &str); 6] = [
    ("2026-12-21 Standard with explosions", include_str!("../testdata/eta/2026-12-21-standard-fx.txt")),
    ("2026-12-20 Standard with explosions", include_str!("../testdata/eta/2026-12-20-standard-fx.txt")),
    ("2026-12-20 Explosions only", include_str!("../testdata/eta/2026-12-20-explosions-only.txt")),
    ("2026-12-20 Night with explosions", include_str!("../testdata/eta/2026-12-20-night-fx.txt")),
    ("2026-12-19 Extended with explosions", include_str!("../testdata/eta/2026-12-19-extended-fx.txt")),
    ("2026-12-19 City skyline", include_str!("../testdata/eta/2026-12-19-skyline.txt")),
];

struct Run {
    parts: Vec<Pack>,
    scenes: u32,
    /// (launch ms, stage, scene index)
    events: Vec<(u64, Stage, Option<u32>)>,
}

fn stage(id: &str) -> Stage {
    match id {
        "loading_world" => Stage::LoadingWorld,
        "waiting_for_world" => Stage::WaitingForWorld,
        "loading_scene" => Stage::LoadingScene,
        "moving_to_scene" => Stage::MovingToScene,
        "settling" => Stage::Settling,
        "measuring" => Stage::Measuring,
        "cleaning_up" => Stage::CleaningUp,
        "done" => Stage::Done,
        "working" => Stage::Working,
        other => panic!("unknown stage {other}"),
    }
}

fn load(text: &str) -> Run {
    let mut run = Run { parts: Vec::new(), scenes: 0, events: Vec::new() };
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w[0] {
            "parts" => run.parts = w[1..].iter().map(|id| *EVERY.iter().find(|p| p.pack_id() == *id).unwrap()).collect(),
            "scenes" => run.scenes = w[1].parse().unwrap(),
            t => run.events.push((t.parse().unwrap(), stage(w[1]), w[2].parse().ok())),
        }
    }
    run
}

fn secs(eta: &str) -> u64 {
    let (m, s) = eta.trim_start_matches('~').split_once(':').unwrap();
    m.parse::<u64>().unwrap() * 60 + s.parse::<u64>().unwrap()
}

#[derive(Debug, Default)]
struct Worst {
    /// Overall percent against the real elapsed share, after the first 2 minutes (points).
    gap: u64,
    /// Shown time left against the real time left (s), in the first scene and after it.
    first_err: u64,
    err: u64,
    /// The longest stretch a measuring scene showed 99 % (s).
    hold99: f64,
    /// The biggest step of the shown time left between two half-second samples (s).
    jump: u64,
}

fn replay(name: &str, run: &Run) -> Worst {
    let plan = vec![eta::launch_plan(&run.parts, false)];
    let done = run.events.iter().find(|e| e.1 == Stage::Done).expect("the run reached Done").0;
    let (mut e, mut s, mut w) = (Eta::new(), Smooth::new(), Worst::default());
    let mut hold_from: Option<u64> = None;
    let mut prev_left: Option<u64> = None;
    let mut t = 0;
    loop {
        // The newest stage line, and the scene number the child prints with it: the scene's own,
        // else the next one (between scenes) or the first (before any).
        let seen: Vec<&(u64, Stage, Option<u32>)> = run.events.iter().filter(|ev| ev.0 <= t).collect();
        let (st, idx) = seen.last().map_or((Stage::StartingGame, None), |ev| (ev.1, ev.2));
        let last_idx = seen.iter().rev().find_map(|ev| ev.2);
        let j = match (st, idx) {
            (Stage::StartingGame, _) => None,
            (_, Some(i)) => Some(i + 1),
            (_, None) => Some(last_idx.map_or(1, |i| i + 2).min(run.scenes)),
        };
        let scene = (j, Some(run.scenes));
        let est = e.update(&plan, &At { launch: 0, scene, stage: Some(st), launch_ms: t });
        let left = est.left_ms.unwrap();
        let state = PartState::of(Some(st));
        let (o, sp, text) = s.update(eta::overall_pct(t, left), scene, est.scene_pct, Some(left.div_ceil(1000)), state, (0, 1));
        // The HUD strip and the launcher show the very same estimate.
        let p = Progress { elapsed_s: (t / 1000) as u32, launch: (1, 1), scene, stage: st, pct: 0, event: None };
        assert!(view::overlay_line_fmt(&p, sp, &text, t / 1000).contains(&format!("ETA {text}")), "{name}");
        if st == Stage::Done {
            assert_eq!((o, text.as_str()), (100, "0:00"), "{name}");
            return w;
        }
        let real_left = (done - t) / 1000;
        assert!(o < 100 && text != "0:00", "{name} at {t} ms: {o}% {text}");
        let shown = secs(&text);
        assert!(shown >= 60 || real_left <= 180, "{name} at {t} ms: {text} with {real_left} s left");
        let err = shown.abs_diff(real_left);
        if last_idx.is_none_or(|i| i == 0) && !(st == Stage::CleaningUp && idx.is_none()) {
            w.first_err = w.first_err.max(err);
        } else {
            w.err = w.err.max(err);
        }
        if t >= 120_000 {
            w.gap = w.gap.max(u64::from(o).abs_diff(t * 100 / done));
        }
        if let Some(pl) = prev_left {
            w.jump = w.jump.max(pl.abs_diff(shown));
        }
        prev_left = Some(shown);
        if st == Stage::Measuring && sp == Some(99) {
            let from = *hold_from.get_or_insert(t);
            w.hold99 = w.hold99.max((t - from) as f64 / 1000.0 + 0.5);
        } else {
            hold_from = None;
        }
        t += 500;
    }
}

/// Acceptance (0.1.5 brief items 1-3): after the first 2 minutes the overall percent stays within
/// 10 points of the real elapsed share; the time left is within 2 minutes of the real time left
/// (3 minutes in the first scene); never 0:00 or 100 % before Done; never under a minute left
/// while more than 3 minutes are; no measuring scene sits at 99 % for more than 15 s.
#[test]
fn real_runs_replay_within_the_acceptance_bounds() {
    for (name, text) in RUNS {
        let run = load(text);
        let w = replay(name, &run);
        eprintln!("{name}: worst gap {} pts, worst left error {} s (first scene {} s), longest 99% {:.1} s, biggest step {} s", w.gap, w.err, w.first_err, w.hold99, w.jump);
        assert!(w.gap <= 10, "{name}: {w:?}");
        assert!(w.err <= 120 && w.first_err <= 180, "{name}: {w:?}");
        assert!(w.hold99 <= 15.0, "{name}: {w:?}");
    }
}

/// The scene counts of the plan match the runs (the fixtures were cut with these packs).
#[test]
fn the_plan_has_the_scenes_of_every_replayed_run() {
    for (name, text) in RUNS {
        let run = load(text);
        assert_eq!(eta::launch_plan(&run.parts, false).len() as u32, run.scenes, "{name}");
    }
}
