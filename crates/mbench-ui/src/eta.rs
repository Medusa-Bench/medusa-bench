// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.5: one estimate of the time left in a benchmark, for the launcher's "Left", the footer ETA,
//! the HUD strip and the overall and scene percent.
//!
//! Every launch of a benchmark is a known sequence: the game start up to the Director's GO, then
//! each scene's load, settle, measuring window and teardown. Their lengths are steady across
//! runtimes and PCs (logged 0.1.2 to 0.1.5 runs: every flight 113 s, every drive 81-82 s, every
//! explosions scene 78 s), so the time left is the rest of the current stage plus every stage still
//! to come. The overall percent is the time spent against the time spent plus the time left, so it
//! follows the clock. Before this the percent spread each scene over the same share, timed by the
//! average of the scenes so far: the short first scene (73 s) made every later one look 73 s long,
//! and the ETA came from the rate of that percent, so it jumped (1:53, 3:12, 6:39, 4:38 ...).

use crate::args::Pack;
use crate::parse::Stage;

/// GATE to SETTLE: teleport, streaming and staging (8.0-8.3 s in every logged scene).
const LOAD_MS: u64 = 8_000;
/// The Director's measuring window (`LB_WINDOW_MS`; no shipped path stretches it).
pub const MEASURE_MS: u64 = 60_000;
/// Launch start to the Director's GO: game start, world load and the go wait (logged 125-180 s,
/// most near 130 s; the two halves vary more than their sum).
const GO_AT_MS: u64 = 130_000;
/// After ARMED the go wait is never shorter than this (logged 38-82 s).
const ARMED_TO_GO_MIN_MS: u64 = 35_000;
/// While the game starts the time to GO is never shown below this.
const BOOT_MIN_MS: u64 = 30_000;
/// The Director's END to the launch's exit (game closed, analysis; logged 15-26 s). Counted only
/// before a later launch of the same benchmark.
const TAIL_MS: u64 = 22_000;

/// The expected lengths of one scene that differ by scene kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneTime {
    pub settle_ms: u64,
    /// Measuring window close to the next scene (a drive puts its car away: 3.3-3.5 s).
    pub teardown_ms: u64,
}

/// The unscored first scene: 5 s settle (73 s in all).
pub const CHECK: SceneTime = SceneTime { settle_ms: 5_000, teardown_ms: 0 };
/// A camera flight: it settles to its 45 s cap (113 s).
pub const FLIGHT: SceneTime = SceneTime { settle_ms: 45_000, teardown_ms: 0 };
/// A drive: 10 s settle and the car put away (82 s).
pub const DRIVE: SceneTime = SceneTime { settle_ms: 10_000, teardown_ms: 4_000 };
/// The explosions scene: 10 s settle (78 s).
pub const FX: SceneTime = SceneTime { settle_ms: 10_000, teardown_ms: 0 };
/// A City skyline pan: a fixed 60 s settle (128 s).
pub const PAN: SceneTime = SceneTime { settle_ms: 60_000, teardown_ms: 0 };
/// The City skyline telephoto: it settles at its 30 s minimum (98 s).
pub const TELE: SceneTime = SceneTime { settle_ms: 30_000, teardown_ms: 0 };

impl SceneTime {
    pub fn total_ms(self) -> u64 {
        LOAD_MS + self.settle_ms + MEASURE_MS + self.teardown_ms
    }
}

/// The scenes of one pack, in order ([`FLIGHT`] for each scene of a pack without its own row).
pub fn scene_times(pack: Pack) -> Vec<SceneTime> {
    match pack {
        Pack::V02 => vec![CHECK, FLIGHT, FLIGHT, FLIGHT],
        Pack::V02NightFlight => vec![CHECK, FLIGHT, FLIGHT],
        Pack::V02SkyDay | Pack::V02SkyNight => vec![CHECK, PAN, PAN, TELE],
        Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx => vec![FX],
        p if p.is_drive() => vec![DRIVE],
        p => vec![FLIGHT; p.scene_names().len()],
    }
}

/// The scenes of one launch: its parts' scenes in order. `quick` (the warm-up launch) keeps the
/// first `mbench_pack::quick::KEEP_SCENES` (3).
pub fn launch_plan(parts: &[Pack], quick: bool) -> Vec<SceneTime> {
    let mut v: Vec<SceneTime> = parts.iter().flat_map(|p| scene_times(*p)).collect();
    if quick {
        v.truncate(3);
    }
    v
}

/// Where the run is, from the newest progress line and the launch's wall clock.
#[derive(Debug, Clone, Copy)]
pub struct At {
    /// The launch of the benchmark (0-based, as in the plan).
    pub launch: usize,
    /// (scene j, of m) as the progress line says, 1-based.
    pub scene: (Option<u32>, Option<u32>),
    /// `None` before the first progress line.
    pub stage: Option<Stage>,
    /// Wall time since this launch started.
    pub launch_ms: u64,
}

/// The estimate: time left in the whole benchmark and progress through the running scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Est {
    /// `None` when there is no plan or the run was refused.
    pub left_ms: Option<u64>,
    /// 0..=99 while a scene runs; `None` outside a scene.
    pub scene_pct: Option<u32>,
}

// The phases of a launch, in order; a scene's phase never goes back.
const BOOT: u8 = 0;
const WORLD: u8 = 1;
const LOAD: u8 = 2;
const SETTLE: u8 = 3;
const MEASURE: u8 = 4;
const CLEAN: u8 = 5;

/// The phase a stage means, given the phase reached so far in the scene. A teardown that comes
/// before the scene settled is the gap before it; any step after the window closed is teardown.
fn phase_of(stage: Stage, cur: u8) -> u8 {
    match stage {
        Stage::StartingGame => BOOT,
        Stage::LoadingWorld | Stage::WaitingForWorld => WORLD,
        Stage::LoadingScene | Stage::MovingToScene => LOAD,
        Stage::Settling => SETTLE,
        Stage::Measuring => MEASURE,
        Stage::CleaningUp if cur >= SETTLE => CLEAN,
        Stage::CleaningUp => LOAD,
        Stage::Working if cur == MEASURE => CLEAN,
        _ => cur,
    }
}

/// Follows the phases of the running scene (feed it every frame; it resets itself on a new
/// launch or scene). Phase times come from the launch's wall clock, so an unknown step
/// ("working...") inside a phase does not restart it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Eta {
    key: Option<(usize, u32)>,
    phase: u8,
    scene_at: u64,
    phase_at: u64,
}

impl Eta {
    pub fn new() -> Eta {
        Eta::default()
    }

    pub fn update(&mut self, plan: &[Vec<SceneTime>], at: &At) -> Est {
        let none = Est { left_ms: None, scene_pct: None };
        let Some(cur) = plan.get(at.launch) else { return none };
        let later: u64 = plan.iter().skip(at.launch + 1).map(|l| TAIL_MS + GO_AT_MS + l.iter().map(|s| s.total_ms()).sum::<u64>()).sum();
        let stage = at.stage.unwrap_or(Stage::StartingGame);
        match stage {
            Stage::Refused => return none,
            Stage::Done => return Est { left_ms: Some(later), scene_pct: None },
            _ => {}
        }
        let now = at.launch_ms;
        let in_scene = matches!(stage, Stage::LoadingScene | Stage::MovingToScene | Stage::Settling | Stage::Measuring | Stage::CleaningUp) || (stage == Stage::Working && self.phase >= LOAD);
        let j = if in_scene { at.scene.0.unwrap_or(1).max(1) } else { 0 };
        if self.key != Some((at.launch, j)) {
            self.key = Some((at.launch, j));
            self.phase = if in_scene { LOAD } else { BOOT };
            self.scene_at = now;
            self.phase_at = now;
        }
        let p = phase_of(stage, self.phase).max(self.phase);
        if p != self.phase {
            self.phase = p;
            self.phase_at = now;
        }
        let in_phase = now.saturating_sub(self.phase_at);
        let m = at.scene.1.map_or(cur.len(), |m| m as usize);
        let scene = |k: usize| cur.get(k).copied().unwrap_or(FLIGHT);
        let scenes_from = |k: usize| (k..m).map(|k| scene(k).total_ms()).sum::<u64>();
        if !in_scene {
            let go = GO_AT_MS.saturating_sub(now);
            let floor = if self.phase == BOOT { BOOT_MIN_MS } else { ARMED_TO_GO_MIN_MS.saturating_sub(in_phase).max(3_000) };
            return Est { left_ms: Some(go.max(floor) + scenes_from(0) + later), scene_pct: None };
        }
        let s = scene(j as usize - 1);
        let left_scene = match self.phase {
            LOAD => LOAD_MS.saturating_sub(now.saturating_sub(self.scene_at)).max(1_000) + s.settle_ms + MEASURE_MS + s.teardown_ms,
            SETTLE => s.settle_ms.saturating_sub(in_phase) + MEASURE_MS + s.teardown_ms,
            MEASURE => MEASURE_MS.saturating_sub(in_phase) + s.teardown_ms,
            _ => s.teardown_ms.saturating_sub(in_phase),
        };
        let spent = now.saturating_sub(self.scene_at);
        let scene_pct = (spent * 100 / (spent + left_scene).max(1)).min(99) as u32;
        Est { left_ms: Some(left_scene + scenes_from(j as usize) + later), scene_pct: Some(scene_pct) }
    }
}

/// The overall percent: time spent against time spent plus time left, 0..=99 (only Done is 100).
pub fn overall_pct(spent_ms: u64, left_ms: u64) -> u32 {
    (spent_ms * 100 / (spent_ms + left_ms).max(1)).min(99) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(stage: Stage, j: u32, m: u32, s: u64) -> At {
        At { launch: 0, scene: (Some(j), Some(m)), stage: Some(stage), launch_ms: s * 1000 }
    }

    #[test]
    fn scene_lengths_match_the_logged_runs() {
        assert_eq!([CHECK, FLIGHT, DRIVE, FX, PAN, TELE].map(|s| s.total_ms() / 1000), [73, 113, 82, 78, 128, 98]);
        let std: u64 = launch_plan(&[Pack::V02, Pack::V02Drive, Pack::V02Fx], false).iter().map(|s| s.total_ms()).sum();
        assert_eq!(std / 1000, 572, "GO to END of a Standard with explosions run: logged 572-573");
        let ext: u64 = launch_plan(&[Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02DriveCity, Pack::V02Fx], false).iter().map(|s| s.total_ms()).sum();
        assert_eq!(ext / 1000, 736, "logged 738");
        let sky: u64 = launch_plan(&[Pack::V02SkyDay, Pack::V02SkyNight], false).iter().map(|s| s.total_ms()).sum();
        assert_eq!(sky / 1000, 854, "logged 856");
        assert_eq!(launch_plan(&[Pack::V02], true).len(), 3, "the warm-up keeps three scenes");
        assert_eq!(scene_times(Pack::V01Quick).len(), Pack::V01Quick.scene_names().len());
    }

    #[test]
    fn before_the_first_scene_the_time_left_counts_down_to_go() {
        let plan = vec![launch_plan(&[Pack::V02Fx], false)];
        let mut e = Eta::new();
        let first = At { launch: 0, scene: (None, None), stage: None, launch_ms: 0 };
        assert_eq!(e.update(&plan, &first).left_ms, Some(130_000 + 78_000));
        assert_eq!(e.update(&plan, &At { launch_ms: 120_000, stage: Some(Stage::StartingGame), ..first }).left_ms, Some(30_000 + 78_000), "the boot floor");
        // Armed late: at least the shortest go wait is left.
        assert_eq!(e.update(&plan, &at(Stage::LoadingWorld, 1, 1, 140)).left_ms, Some(35_000 + 78_000));
        assert_eq!(e.update(&plan, &at(Stage::LoadingWorld, 1, 1, 170)).left_ms, Some(5_000 + 78_000));
        assert_eq!(e.update(&plan, &at(Stage::LoadingWorld, 1, 1, 200)).left_ms, Some(3_000 + 78_000));
        assert_eq!(e.update(&plan, &at(Stage::LoadingWorld, 1, 1, 200)).scene_pct, None);
    }

    #[test]
    fn a_scene_counts_down_through_its_stages() {
        let plan = vec![launch_plan(&[Pack::V02Drive, Pack::V02Fx], false)];
        let mut e = Eta::new();
        let l = |e: &mut Eta, st, s| e.update(&plan, &at(st, 1, 2, s)).left_ms.unwrap() / 1000;
        assert_eq!(l(&mut e, Stage::LoadingScene, 100), 82 + 78);
        assert_eq!(l(&mut e, Stage::MovingToScene, 103), 79 + 78, "the load counts from the scene's start");
        // The drive's spawn and seat steps are unknown words: they do not restart the load.
        assert_eq!(l(&mut e, Stage::Working, 106), 76 + 78);
        assert_eq!(l(&mut e, Stage::Settling, 108), 74 + 78);
        assert_eq!(l(&mut e, Stage::Settling, 113), 69 + 78);
        assert_eq!(l(&mut e, Stage::Settling, 130), 64 + 78, "an overlong settle leaves the window and teardown");
        assert_eq!(l(&mut e, Stage::Measuring, 131), 64 + 78);
        assert_eq!(e.update(&plan, &at(Stage::Measuring, 1, 2, 161)).scene_pct, Some(64), "61 s spent, 34 s left");
        // A step after the window closed is teardown, never a new window.
        assert_eq!(l(&mut e, Stage::Working, 191), 4 + 78);
        assert_eq!(l(&mut e, Stage::Measuring, 192), 3 + 78, "the phase never goes back");
        // The gap before the next scene (the log says scene 2 already) is that scene's load.
        assert_eq!(l2(&mut e, &plan, Stage::CleaningUp, 195), 78);
        assert_eq!(e.update(&plan, &at(Stage::Done, 2, 2, 280)), Est { left_ms: Some(0), scene_pct: None });
        assert_eq!(e.update(&plan, &at(Stage::Refused, 2, 2, 280)).left_ms, None);
        assert_eq!(Eta::new().update(&[], &at(Stage::Measuring, 1, 2, 10)).left_ms, None, "no plan, no estimate");
    }

    fn l2(e: &mut Eta, plan: &[Vec<SceneTime>], st: Stage, s: u64) -> u64 {
        e.update(plan, &at(st, 2, 2, s)).left_ms.unwrap() / 1000
    }

    #[test]
    fn measuring_reaches_99_only_at_the_end_of_the_window() {
        let plan = vec![launch_plan(&[Pack::V02], false)];
        let mut e = Eta::new();
        e.update(&plan, &at(Stage::LoadingScene, 2, 4, 200));
        e.update(&plan, &at(Stage::Settling, 2, 4, 208));
        e.update(&plan, &at(Stage::Measuring, 2, 4, 253));
        let pct = |e: &mut Eta, s| e.update(&plan, &at(Stage::Measuring, 2, 4, s)).scene_pct.unwrap();
        assert_eq!(pct(&mut e, 253), 46);
        assert_eq!(pct(&mut e, 283), 73);
        assert!(pct(&mut e, 310) < 99);
        assert_eq!(pct(&mut e, 313), 99);
    }

    #[test]
    fn later_launches_add_their_start_and_the_gap_before_them() {
        let plan = vec![launch_plan(&[Pack::V02], true), launch_plan(&[Pack::V02, Pack::V02Drive], false)];
        let mut e = Eta::new();
        let warm_end = e.update(&plan, &at(Stage::Done, 3, 3, 400)).left_ms.unwrap();
        assert_eq!(warm_end, 22_000 + 130_000 + (73 + 3 * 113 + 82) * 1000);
        let next = At { launch: 1, scene: (None, None), stage: None, launch_ms: 0 };
        assert_eq!(e.update(&plan, &next).left_ms, Some(130_000 + 494_000));
    }

    #[test]
    fn overall_follows_spent_and_left() {
        assert_eq!(overall_pct(0, 700_000), 0);
        assert_eq!(overall_pct(350_000, 350_000), 50);
        assert_eq!(overall_pct(700_000, 0), 99, "only Done is 100");
        assert_eq!(overall_pct(0, 0), 0);
    }
}
