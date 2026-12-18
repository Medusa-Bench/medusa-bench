// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.1: the game timer check (`COUNTER_DISAGREE`) with the Director's
//! `clamp_ms`. The game timer advances by at most about 1/15 s per frame, so a
//! window with long frames falls behind QPC by their excess; that is stutter,
//! not a clock fault, and must not drop the scene (dropping the slowest scene
//! raised the combined result). Numbers only: the window figures below are the
//! 2026-12-18 run's (game timer 2210 ms behind over 60018 ms, six frames of
//! about 435 ms, 2103 Director steps = 2103 frames).

use mbench_score::window::{self, counter_disagree, RunWindows, WindowFps, CLAMP_MAX_MS};
use mbench_score::{build_card, RunInput, RunMeta};
use std::path::PathBuf;

fn fx(name: &str, file: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name).join(file)).unwrap()
}

/// A real two-scene run (2026-12-12; meter, election and Director log only).
const RUN: &str = "director-1797091714343";
const W1: &str = "372173 WINDOW 1 game_ms=60013 qpc_ms=60013";
/// The long-frame window's figures (an older Director wrote no `clamp_ms`).
const REAL: &str = "game_ms=57808 qpc_ms=60018 qpc0_ms=30660039";

/// The run with window 1's line replaced by `tail` and, when given, one
/// `DENSITY 1` line after it; analysed.
fn analyze_w1(tail: &str, density: Option<(u64, u64)>) -> Result<RunWindows, &'static str> {
    let d = fx(RUN, "director.txt");
    assert!(d.contains(W1));
    let mut line = format!("372173 WINDOW 1 {tail}");
    if let Some((t, f)) = density {
        line.push_str(&format!("\n372173 DENSITY 1 ticks={t} frames={f} missed={}", f.saturating_sub(t)));
    }
    window::analyze(&d.replace(W1, &line), &fx(RUN, "vicehook.txt"), &fx(RUN, "meter.txt"), None, None)
}

fn w1(tail: &str, density: Option<(u64, u64)>) -> (bool, Vec<String>) {
    let w = analyze_w1(tail, density).expect("analysed");
    assert!(w.windows[0].included, "window 0 is never touched: {w:?}");
    (w.windows[1].included, w.windows[1].exclusions.clone())
}

#[test]
fn clamp_explains_long_frames_and_keeps_the_window() {
    let exact = Some((2103, 2103));
    assert_eq!(w1(&format!("{REAL} clamp_ms=2209"), exact), (true, vec![]));
    // Explained iff |clamp - 2210| <= 1200 (the 2% limit of 60018 ms).
    assert_eq!(w1(&format!("{REAL} clamp_ms=1010"), exact), (true, vec![]));
    assert_eq!(w1(&format!("{REAL} clamp_ms=3410"), exact), (true, vec![]));
    assert!(!w1(&format!("{REAL} clamp_ms=1009"), exact).0);
    assert!(!w1(&format!("{REAL} clamp_ms=3411"), exact).0);
}

#[test]
fn old_logs_keep_the_old_rule() {
    let flagged = (false, vec!["COUNTER_DISAGREE".to_string()]);
    // No clamp_ms (an older Director), with and without qpc0_ms or a DENSITY line.
    assert_eq!(w1(REAL, Some((2103, 2103))), flagged);
    assert_eq!(w1("game_ms=57808 qpc_ms=60018", None), flagged);
    // The unchanged fixture window and agreeing timers are kept.
    assert_eq!(w1("game_ms=60013 qpc_ms=60013", None), (true, vec![]));
}

#[test]
fn clamp_does_not_hide_a_wrong_timer() {
    let exact = Some((2103, 2103));
    let flagged = (false, vec!["COUNTER_DISAGREE".to_string()]);
    // The clamp explains only part of the gap.
    assert_eq!(w1(&format!("{REAL} clamp_ms=500"), exact), flagged);
    // A timer slow on short frames (no long frame).
    assert_eq!(w1(&format!("{REAL} clamp_ms=0"), exact), flagged);
    // A timer fast on short frames, with or without long frames.
    assert_eq!(w1("game_ms=61300 qpc_ms=60018 qpc0_ms=1 clamp_ms=0", exact), flagged);
    assert_eq!(w1("game_ms=61300 qpc_ms=60018 qpc0_ms=1 clamp_ms=2209", exact), flagged);
    // Not exact: a step spans several frames (the sum is only an upper bound) or no
    // MOTION/DENSITY line tells; the clamp is not used.
    assert_eq!(w1(&format!("{REAL} clamp_ms=2209"), Some((2000, 2103))), flagged);
    assert_eq!(w1(&format!("{REAL} clamp_ms=2209"), Some((0, 0))), flagged);
    assert_eq!(w1(&format!("{REAL} clamp_ms=2209"), None), flagged);
    // Within the limit of QPC itself the window stays kept, as before (no new flag).
    assert_eq!(w1("game_ms=59100 qpc_ms=60018 qpc0_ms=1 clamp_ms=2209", exact), (true, vec![]));
}

#[test]
fn malformed_clamp_is_a_log_fault() {
    let exact = Some((2103, 2103));
    for c in ["-1", "+5", "1e3", "01", "inf", "nan", "NaN", "", "2209.0", "12345678901", "60019"] {
        assert_eq!(analyze_w1(&format!("{REAL} clamp_ms={c}"), exact).unwrap_err(), "DIRECTOR_LINE", "clamp_ms={c}");
    }
    assert_eq!(analyze_w1(&format!("{REAL} clamp_ms=1 clamp_ms=1"), exact).unwrap_err(), "DIRECTOR_LINE", "twice");
    // The caps: at most the window's QPC span and at most CLAMP_MAX_MS.
    assert!(analyze_w1(&format!("{REAL} clamp_ms=60018"), exact).is_ok());
    assert!(analyze_w1("game_ms=700000 qpc_ms=700000 qpc0_ms=1 clamp_ms=600000", exact).is_ok());
    assert_eq!(analyze_w1("game_ms=700000 qpc_ms=700000 qpc0_ms=1 clamp_ms=600001", exact).unwrap_err(), "DIRECTOR_LINE");
    assert_eq!(CLAMP_MAX_MS, 600_000);
}

#[test]
fn counter_rule_limits() {
    assert!(!counter_disagree(58818, 60018, None) && counter_disagree(58817, 60018, None));
    assert!(!counter_disagree(58817, 60018, Some(1)));
    assert!(!counter_disagree(61218, 60018, None) && counter_disagree(61219, 60018, Some(0)));
    assert!(counter_disagree(61219, 60018, Some(60018)), "a timer ahead of QPC is never explained");
    assert!(!counter_disagree(4800, 5000, Some(100)) && counter_disagree(4799, 5000, None), "the 100 ms floor");
}

fn win(scene: u32, fps: f64, ex: &[&str]) -> WindowFps {
    WindowFps { scene, lines: 10, crowd: None, fps_mean: Some(fps), fps_min: Some(fps), ms_per_frame_mean: Some(1000.0 / fps), exclusions: ex.iter().map(|s| s.to_string()).collect(), included: ex.is_empty(), vram_drop: false, vram_headroom: None }
}

fn card_score(ws: Vec<WindowFps>, armed: u32) -> (Option<f64>, bool) {
    let c = build_card(&[RunInput { label: "r".into(), result: Ok(RunWindows { windows: ws, run_exclusions: vec![], armed_scenes: Some(armed), game_build: None, skipped: Vec::new() }), meta: RunMeta::default() }], None);
    (c.score, c.partial)
}

/// The real run's five windows (game timer ms, QPC ms, clamp ms, rendered fps):
/// with the old rule the slowest-but-one scene is dropped and the combined
/// result rises; with the clamp it is kept and the result is the lower, honest one.
#[test]
fn real_run_numbers_keep_the_stutter_scene_and_lower_the_result() {
    // Window 2 (547 ms behind) was within the limit either way; its clamp is not known, 0 here.
    let real: [(i64, i64, i64, f64); 5] = [(60018, 60017, 0, 41.60), (57808, 60018, 2209, 35.19), (59457, 60004, 0, 33.01), (60019, 60017, 0, 48.80), (60019, 60015, 0, 42.39)];
    let cut = |with_clamp: bool| -> Vec<WindowFps> {
        real.iter()
            .enumerate()
            .map(|(s, &(g, q, c, fps))| {
                let dis = counter_disagree(g, q, with_clamp.then_some(c));
                win(s as u32, fps, if dis { &["COUNTER_DISAGREE"] } else { &[] })
            })
            .collect()
    };
    let (old, old_partial) = card_score(cut(false), 5);
    let (new, new_partial) = card_score(cut(true), 5);
    let (old, new) = (old.unwrap(), new.unwrap());
    // 100 = 60 fps: geometric mean 41.05 fps without scene 1, 39.80 fps with it.
    assert!(old_partial && !new_partial);
    assert!((old - 68.42).abs() < 0.06 && (new - 66.34).abs() < 0.06 && new < old, "old {old}, new {new}");
    // The same through the analyzer on a real run's logs: the long-frame window (now with clamp_ms)
    // is kept, and the run's result falls to include it.
    let old_w = analyze_w1(REAL, Some((2103, 2103))).unwrap();
    let new_w = analyze_w1(&format!("{REAL} clamp_ms=2209"), Some((2103, 2103))).unwrap();
    let score = |w: RunWindows| build_card(&[RunInput { label: "r".into(), result: Ok(w), meta: RunMeta::default() }], None);
    let (a, b) = (score(old_w), score(new_w));
    assert!(a.partial && !b.partial, "{:?} / {:?}", a.missing_scenes, b.missing_scenes);
    assert!(b.score.unwrap() < a.score.unwrap(), "{:?} -> {:?}", a.score, b.score);
}
