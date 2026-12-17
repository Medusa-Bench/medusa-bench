// SPDX-License-Identifier: GPL-3.0-or-later
//! When the overlay strip may be on screen.
//!
//! AMENDMENT to SECUI-4 (2026-12-13, redirect plan D5): the strip is now a
//! small always-visible bar (scene x/N, scene %, ETA, elapsed) shown in every
//! stage of a live run, including Settling and Measuring, because a window
//! that vanishes during the measurement made users think the run had hung. It
//! stays unactivated and click-through (`overlaywin`). The one "HUD over the
//! game" control picks Off, Strip, Advanced or Full ([`HudLevel`]); Off
//! switches it off, and the run summary records whether it was on.
//! The
//! plan's A/B rule (rendered avg/p99 move under 1 %) is the acceptance test
//! for keeping it on by default; it is not run by this code.

use crate::parse::Stage;
use crate::view::{mmss, stage_pct};

/// The HUD level over the game, chosen in Start options. Any level but Off
/// counts as "overlay on" in the run record and the comparability key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudLevel {
    Off,
    /// Logo, fps and ms, 1% low, stage or scene, a thin progress bar.
    #[default]
    Strip,
    /// Adds the frame-time sparkline and six tiles.
    Advanced,
    /// Adds the graph, lows, meters, VRAM and the render config.
    Full,
}

impl HudLevel {
    pub const ALL: [HudLevel; 4] = [HudLevel::Off, HudLevel::Strip, HudLevel::Advanced, HudLevel::Full];

    /// The next level of the one Start-options control (wraps around).
    pub fn next(self) -> HudLevel {
        match self {
            HudLevel::Off => HudLevel::Strip,
            HudLevel::Strip => HudLevel::Advanced,
            HudLevel::Advanced => HudLevel::Full,
            HudLevel::Full => HudLevel::Off,
        }
    }

    pub fn on(self) -> bool {
        self != HudLevel::Off
    }

    /// The word in the preferences file.
    pub fn word(self) -> &'static str {
        match self {
            HudLevel::Off => "off",
            HudLevel::Strip => "strip",
            HudLevel::Advanced => "advanced",
            HudLevel::Full => "full",
        }
    }

    pub fn from_word(w: &str) -> Option<HudLevel> {
        HudLevel::ALL.into_iter().find(|l| l.word() == w)
    }

    /// The name shown in Start options.
    pub fn label(self) -> &'static str {
        match self {
            HudLevel::Off => "Off",
            HudLevel::Strip => "Strip",
            HudLevel::Advanced => "Advanced",
            HudLevel::Full => "Full",
        }
    }
}

/// The stages in which the strip may be shown: every stage of a live run.
pub fn shown_stage(s: Stage) -> bool {
    !matches!(s, Stage::Done | Stage::Refused)
}

#[derive(Debug, Default)]
pub struct Gate;

impl Gate {
    pub fn new() -> Gate {
        Gate
    }

    /// Feed the newest stage; `true` when the overlay may be visible.
    pub fn update(&mut self, s: Stage) -> bool {
        shown_stage(s)
    }
}

/// What the advanced panel shows for per-scene timing, in seconds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SceneTimingView {
    /// Seconds spent in the scene that is running now (wall clock).
    pub current_s: Option<u64>,
    /// How long the previous scene took, once a new scene has started.
    pub last_s: Option<u64>,
    /// Mean time per finished scene so far.
    pub avg_s: Option<u64>,
    /// Finished scenes counted so far.
    pub done: u32,
}

/// Tracks scene boundaries from the progress line's scene number against the
/// launcher's wall clock. Pure logic with tests; the launcher updates it once
/// per tick and resets it when a new launch or chain part starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneTiming {
    key: Option<(u32, u32, u32, u32)>,
    start_s: Option<u64>,
    last_s: Option<u64>,
    total_s: u64,
    done: u32,
}

impl SceneTiming {
    pub fn new() -> SceneTiming {
        SceneTiming::default()
    }

    pub fn reset(&mut self) {
        *self = SceneTiming::default();
    }

    /// Feed the newest progress facts and the wall time `elapsed_s` (seconds
    /// since the launch/session start). A scene-number change closes the old
    /// scene and starts the new one; a scene with no number (before the world
    /// announces it) clears the current time without inventing a duration.
    pub fn update(&mut self, launch: (u32, u32), scene: (Option<u32>, Option<u32>), elapsed_s: u64) -> SceneTimingView {
        let key = match scene {
            (Some(j), Some(m)) if launch.0 > 0 && launch.1 > 0 && j > 0 && m > 0 && j <= m => Some((launch.0, launch.1, j, m)),
            _ => None,
        };
        if key != self.key {
            if let (Some(_), Some(start)) = (self.key, self.start_s) {
                let dur = elapsed_s.saturating_sub(start);
                self.last_s = Some(dur);
                self.total_s = self.total_s.saturating_add(dur);
                self.done = self.done.saturating_add(1);
            }
            self.key = key;
            self.start_s = key.map(|_| elapsed_s);
        }
        let current_s = match (self.key, self.start_s) {
            (Some(_), Some(start)) => Some(elapsed_s.saturating_sub(start)),
            _ => None,
        };
        let avg_s = if self.done > 0 { Some(self.total_s / u64::from(self.done)) } else { None };
        SceneTimingView { current_s, last_s: self.last_s, avg_s, done: self.done }
    }
}

/// The extra lines of the advanced overlay panel (all plain ASCII words built
/// from the parsed progress line and launcher-side timers).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Detail {
    /// The standard strip line, unchanged (scene x/N, stage, %, ETA, elapsed).
    pub line: String,
    /// Bar fill percent (the same value the standard strip uses).
    pub pct: u32,
    /// Full stage name and time in the stage (`Stage: Measuring - 0:12 of 1:00 (20%)`).
    pub stage_line: String,
    /// Current scene number, display name and scene percent (`1/2 Flight 1 - 42%`).
    pub scene: String,
    /// Current part (`Part 1/2: v0.2 Flights`).
    pub part: String,
    /// Whole-run progress (`37% overall`).
    pub overall: String,
    /// Wall time in the current scene (`0:41`).
    pub scene_time: String,
    /// Previous and average scene time (`last 1:05   avg 1:02`).
    pub scene_pace: String,
    /// The newest event text, or `-`.
    pub event: String,
}

/// Inputs for [`detail`]: the standard strip line plus the live facts the
/// launcher already holds (progress line, wall timers, part/scene labels).
pub struct DetailInput<'a> {
    pub line: &'a str,
    pub pct: u32,
    pub stage: Stage,
    pub in_stage_ms: u64,
    pub launch: (u32, u32),
    pub scene: (Option<u32>, Option<u32>),
    pub scene_label: &'a str,
    pub scene_pct: Option<u32>,
    pub overall_pct: u32,
    pub part: &'a str,
    pub event: Option<&'a str>,
    pub timing: SceneTimingView,
}

/// Full stage words and time spent in the stage against its known duration.
pub fn stage_line(stage: Stage, in_stage_ms: u64, launch: (u32, u32)) -> String {
    let mut s = format!("Stage: {} - {}", stage.plain(), mmss(in_stage_ms / 1000));
    if let Some(known) = stage.known_ms() {
        let pct = stage_pct(stage, in_stage_ms).unwrap_or(0);
        s.push_str(&format!(" of {} ({pct}%)", mmss(known / 1000)));
    }
    if launch.1 > 1 || launch.0 > 1 {
        s.push_str(&format!("   Launch {}/{}", launch.0, launch.1));
    }
    s
}

/// Current scene value for the SCENE tile.
pub fn scene_value(scene: (Option<u32>, Option<u32>), label: &str, pct: Option<u32>) -> String {
    let mut s = match scene {
        (Some(j), Some(m)) => format!("{j}/{m}"),
        (None, Some(m)) => format!("-/{m}"),
        _ => String::new(),
    };
    let label = label.trim();
    if !label.is_empty() {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(label);
    }
    if let Some(p) = pct {
        if !s.is_empty() {
            s.push_str(" - ");
        }
        s.push_str(&format!("{p}%"));
    }
    if s.is_empty() { "-".to_string() } else { s }
}

/// Previous and average scene time for the SCENE PACE tile.
pub fn pace_text(t: &SceneTimingView) -> String {
    match (t.last_s, t.avg_s) {
        (Some(l), Some(a)) => format!("last {}   avg {}", mmss(l), mmss(a)),
        (Some(l), None) => format!("last {}", mmss(l)),
        (None, Some(a)) => format!("avg {}", mmss(a)),
        (None, None) => "-".to_string(),
    }
}

/// Builds the advanced panel text from the live facts available when the
/// overlay tick runs (the child's progress line, the launcher's clocks and the
/// current part/scene tables). Frame statistics come separately, from the
/// child's `hud/1` line (`parse::hud_line`, drawn by `hud`).
pub fn detail(i: &DetailInput) -> Detail {
    let event = i.event.map(str::trim).filter(|e| !e.is_empty() && *e != "-").unwrap_or("-").to_string();
    Detail {
        line: i.line.to_string(),
        pct: i.pct.min(100),
        stage_line: stage_line(i.stage, i.in_stage_ms, i.launch),
        scene: scene_value(i.scene, i.scene_label, i.scene_pct),
        part: if i.part.trim().is_empty() { "-".to_string() } else { i.part.trim().to_string() },
        overall: format!("{}% overall", i.overall_pct.min(100)),
        scene_time: i.timing.current_s.map(mmss).unwrap_or_else(|| "-".to_string()),
        scene_pace: pace_text(&i.timing),
        event,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_during_every_live_stage_and_hidden_when_over() {
        use Stage::*;
        for (s, want) in [(StartingGame, true), (LoadingWorld, true), (WaitingForWorld, true), (LoadingScene, true), (MovingToScene, true), (Settling, true), (Measuring, true), (CleaningUp, true), (Working, true), (Done, false), (Refused, false)] {
            assert_eq!(Gate::new().update(s), want, "{s:?}");
        }
    }

    #[test]
    fn hud_level_cycles_through_all_four_and_round_trips_its_word() {
        let mut l = HudLevel::Off;
        let mut seen = Vec::new();
        for _ in 0..4 {
            l = l.next();
            seen.push(l);
        }
        assert_eq!(seen, [HudLevel::Strip, HudLevel::Advanced, HudLevel::Full, HudLevel::Off]);
        for l in HudLevel::ALL {
            assert_eq!(HudLevel::from_word(l.word()), Some(l));
        }
        assert_eq!(HudLevel::from_word("Full"), None);
        assert_eq!(HudLevel::default(), HudLevel::Strip);
        assert!(!HudLevel::Off.on() && HudLevel::Strip.on() && HudLevel::Full.on());
    }

    #[test]
    fn advanced_detail_formats_stage_scene_part_and_timing() {
        let timing = SceneTimingView { current_s: Some(41), last_s: Some(65), avg_s: Some(62), done: 2 };
        let i = DetailInput {
            line: "Part 1/2   Scene 1/2   Measuring   42%   ETA ~4:30   elapsed 7:12",
            pct: 42,
            stage: Stage::Measuring,
            in_stage_ms: 12_000,
            launch: (1, 1),
            scene: (Some(1), Some(2)),
            scene_label: "Flight 1",
            scene_pct: Some(42),
            overall_pct: 37,
            part: "Part 1/2: Flights",
            event: Some("window 1 measured"),
            timing,
        };
        let d = detail(&i);
        assert_eq!(d.line, i.line, "the standard strip line stays first");
        assert_eq!(d.pct, 42);
        assert_eq!(d.stage_line, "Stage: Measuring - 0:12 of 1:00 (20%)");
        assert_eq!(d.scene, "1/2 Flight 1 - 42%");
        assert_eq!(d.part, "Part 1/2: Flights");
        assert_eq!(d.overall, "37% overall");
        assert_eq!(d.scene_time, "0:41");
        assert_eq!(d.scene_pace, "last 1:05   avg 1:02");
        assert_eq!(d.event, "window 1 measured");
        for s in [&d.stage_line, &d.scene, &d.part, &d.overall, &d.scene_time, &d.scene_pace, &d.event] {
            assert!(s.is_ascii() && !s.contains('\\'), "{s}");
        }
    }

    #[test]
    fn advanced_detail_handles_unknown_stage_and_empty_timing() {
        let i = DetailInput {
            line: "Scene -/2   Loading world   ETA --   elapsed 0:05",
            pct: 0,
            stage: Stage::StartingGame,
            in_stage_ms: 5_000,
            launch: (1, 2),
            scene: (None, Some(2)),
            scene_label: "",
            scene_pct: None,
            overall_pct: 0,
            part: "Part 1/1: Explosions",
            event: None,
            timing: SceneTimingView::default(),
        };
        let d = detail(&i);
        assert_eq!(d.stage_line, "Stage: Starting the game - 0:05   Launch 1/2");
        assert_eq!(d.scene, "-/2");
        assert_eq!(d.scene_time, "-");
        assert_eq!(d.scene_pace, "-");
        assert_eq!(d.event, "-");
        assert_eq!(scene_value((Some(3), Some(5)), "", None), "3/5");
        assert_eq!(scene_value((None, None), "Flight 1", None), "Flight 1");
        assert_eq!(pace_text(&SceneTimingView { current_s: None, last_s: Some(65), avg_s: None, done: 0 }), "last 1:05");
    }

    #[test]
    fn scene_timing_tracks_current_last_and_average_then_resets() {
        let mut t = SceneTiming::new();
        // Before the world announces a scene: no invented times.
        let v = t.update((1, 1), (None, None), 5);
        assert_eq!(v, SceneTimingView::default());
        // Scene 1 starts at 10 s, runs to 50 s.
        assert_eq!(t.update((1, 1), (Some(1), Some(2)), 10).current_s, Some(0));
        assert_eq!(t.update((1, 1), (Some(1), Some(2)), 40).current_s, Some(30));
        // Scene 2 starts at 60 s: scene 1 closes at 50 s.
        let v = t.update((1, 1), (Some(2), Some(2)), 60);
        assert_eq!((v.current_s, v.last_s, v.avg_s, v.done), (Some(0), Some(50), Some(50), 1));
        let v = t.update((1, 1), (Some(2), Some(2)), 80);
        assert_eq!((v.current_s, v.last_s, v.avg_s, v.done), (Some(20), Some(50), Some(50), 1));
        // A second full scene updates the average: (50 + 70) / 2 = 60.
        let v = t.update((1, 1), (Some(3), Some(3)), 130);
        assert_eq!((v.last_s, v.avg_s, v.done), (Some(70), Some(60), 2));
        // A scene change with a backwards clock never underflows.
        let v = t.update((1, 1), (Some(4), Some(4)), 100);
        assert_eq!(v.last_s, Some(0));
        // Reset clears everything for a new launch/part.
        t.reset();
        let v = t.update((1, 1), (Some(1), Some(2)), 3);
        assert_eq!(v, SceneTimingView { current_s: Some(0), last_s: None, avg_s: None, done: 0 });
        // A new launch number starts a new key too.
        let v = t.update((2, 2), (Some(1), Some(2)), 4);
        assert_eq!((v.current_s, v.done), (Some(0), 1));
    }
}
