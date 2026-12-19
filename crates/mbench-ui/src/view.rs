// SPDX-License-Identifier: GPL-3.0-or-later
//! What the window shows, derived from the newest parsed line and wall times.

use crate::args::{scene_name, Pack};
use crate::parse::{Progress, Stage};

/// The ETA is only shown after this much overall progress exists: below it a
/// linear estimate swings wildly (a few early percent can read as tens of
/// minutes), so `--` is shown until the estimate means something.
pub const ETA_MIN_PCT: u32 = 10;
/// Upper bound of any ETA string (90 minutes), so a bad early estimate can
/// never read as hours.
pub const ETA_MAX_S: u64 = 90 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub overall_pct: u32,
    /// `None`: the stage has no known duration (indeterminate bar).
    pub stage_pct: Option<u32>,
    pub stage_text: String,
    /// Progress through the current scene, 0..=99 while it runs (100 only when
    /// the run is done), from the overall bar; `None` before the first scene.
    pub scene_pct: Option<u32>,
    pub scene_text: String,
    pub elapsed: String,
    pub eta: String,
    pub last_event: String,
}

/// One plain sentence on what the tool is doing in each stage (no jargon).
pub fn stage_help(s: Stage) -> &'static str {
    match s {
        Stage::StartingGame => "The game is starting. This can take a minute or two.",
        Stage::LoadingWorld => "The game is loading the world. Please wait.",
        Stage::WaitingForWorld => "Waiting for the world to finish loading before the test starts.",
        Stage::LoadingScene => "Getting the next scene ready.",
        Stage::MovingToScene => "Moving to the spot where this scene is measured.",
        Stage::Settling => "Letting the scene settle so the numbers are steady.",
        Stage::Measuring => "Recording frame rate now. Do not touch the game.",
        Stage::CleaningUp => "Putting everything back the way it was.",
        Stage::Done => "Finished.",
        Stage::Refused => "The run did not start.",
        Stage::Working => "Working.",
    }
}

/// Short stage word for the overlay strip (the long plain text does not fit).
pub fn stage_short(s: Stage) -> &'static str {
    match s {
        Stage::StartingGame => "Starting game",
        Stage::LoadingWorld => "Loading world",
        Stage::WaitingForWorld => "Waiting for world",
        Stage::LoadingScene => "Loading scene",
        Stage::MovingToScene => "Moving",
        Stage::Settling => "Settling",
        Stage::Measuring => "Measuring",
        Stage::CleaningUp => "Cleaning up",
        Stage::Done => "Done",
        Stage::Refused => "Refused",
        Stage::Working => "Working",
    }
}

pub fn mmss(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// Stage % = time in the stage against its known duration, capped at 99 until
/// the stage changes; `None` for stages without a known duration.
pub fn stage_pct(stage: Stage, in_stage_ms: u64) -> Option<u32> {
    stage.known_ms().map(|k| ((in_stage_ms * 100 / k).min(99)) as u32)
}

/// "Scene 3/6 Pan", "Scene -/6" or "" when the line has no scene. 0.1.3: the
/// scene's plain label, never its table key ("Scene 1/1 combat" before).
pub fn scene_text(p: &Progress, pack: Pack) -> String {
    match p.scene {
        (Some(j), Some(m)) => {
            let n = scene_name(pack, j);
            if n.is_empty() {
                format!("Scene {j}/{m}")
            } else {
                format!("Scene {j}/{m} {}", crate::args::scene_plain(n, j - 1))
            }
        }
        (None, Some(m)) => format!("Scene -/{m}"),
        _ => String::new(),
    }
}

/// The running line of a one-launch session: "Part 5/5: Explosions   Scene 1/1
/// Close explosions" for `part` = (part index, scene in part, scenes in part),
/// else the list of parts. Scene names are plain labels (0.1.3).
pub fn session_scene_text(one: &[Pack], part: Option<(usize, u32, u32)>) -> String {
    match part {
        Some((i, j, m)) => {
            let n = scene_name(one[i], j);
            let label = if n.is_empty() { String::new() } else { format!(" {}", crate::args::scene_plain(n, j - 1)) };
            format!("Part {}/{}: {}   Scene {j}/{m}{label}", i + 1, one.len(), one[i].short())
        }
        None => format!("One launch: {}", one.iter().map(|p| p.short()).collect::<Vec<_>>().join(", ")),
    }
}

/// Approximate progress through scene `j` of `m` from the overall percent:
/// the overall bar is spread over the scenes, so scene j covers
/// `(j-1)/m ..= j/m` of it. While the scene runs the value is capped at 99 so
/// a scene never reads 100 % before it is actually done (only `Done` shows
/// 100 %). Clamped; start-up time inside the first scene makes it run a little
/// early, never past 99.
pub fn scene_pct(overall_pct: u32, scene: (Option<u32>, Option<u32>), stage: Stage) -> Option<u32> {
    let (Some(j), Some(m)) = scene else { return None };
    if j == 0 || m == 0 || j > m {
        return None;
    }
    let (o, j, m) = (u64::from(overall_pct.min(100)), u64::from(j), u64::from(m));
    let lo = (j - 1) * 100;
    let raw = (o * m).saturating_sub(lo).min(100) as u32;
    Some(if stage == Stage::Done { raw } else { raw.min(99) })
}

/// Remaining seconds from elapsed time and overall percent, only once enough
/// progress exists and clamped to [`ETA_MAX_S`].
pub fn eta_secs(overall_pct: u32, elapsed_s: u64) -> Option<u64> {
    if overall_pct >= 100 {
        return Some(0);
    }
    if overall_pct < ETA_MIN_PCT || elapsed_s == 0 {
        return None;
    }
    let rem = elapsed_s.saturating_mul(u64::from(100 - overall_pct)) / u64::from(overall_pct);
    Some(rem.min(ETA_MAX_S))
}

pub fn eta(overall_pct: u32, elapsed_s: u64) -> String {
    if overall_pct >= 100 {
        return "0:00".into();
    }
    match eta_secs(overall_pct, elapsed_s) {
        Some(s) => format!("~{}", mmss(s)),
        None => "--".into(),
    }
}

/// `elapsed_s`: wall time since the launch; `in_stage_ms`: wall time since the
/// launcher saw the stage change.
pub fn derive(p: Option<&Progress>, pack: Pack, elapsed_s: u64, in_stage_ms: u64) -> View {
    match p {
        // 0.1.3: the same words as the child's first stage ("Starting the game"); a
        // run whose first progress line came later read "Starting:" in the heading.
        None => View { overall_pct: 0, stage_pct: None, stage_text: Stage::StartingGame.plain().into(), scene_pct: None, scene_text: String::new(), elapsed: mmss(elapsed_s), eta: "--".into(), last_event: "-".into() },
        Some(p) => View {
            overall_pct: p.pct,
            stage_pct: if p.stage == Stage::Done { Some(100) } else { stage_pct(p.stage, in_stage_ms) },
            stage_text: p.stage.plain().to_string(),
            scene_pct: scene_pct(p.pct, p.scene, p.stage),
            scene_text: scene_text(p, pack),
            elapsed: mmss(elapsed_s),
            eta: eta(p.pct, elapsed_s),
            last_event: p.event.clone().unwrap_or_else(|| "-".into()),
        },
    }
}

/// The state of the current part's child process, for [`Smooth::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartState {
    /// The part is still running (or has not printed a progress line yet).
    Running,
    /// This part's log ended with Done (100 % of this part).
    Done,
    /// This part's log ended with Refused (the run did not start).
    Refused,
}

impl PartState {
    /// Maps a parsed stage to the part state (`None` before the first line).
    pub fn of(stage: Option<Stage>) -> PartState {
        match stage {
            Some(Stage::Done) => PartState::Done,
            Some(Stage::Refused) => PartState::Refused,
            _ => PartState::Running,
        }
    }
}

/// Makes the displayed overall and scene percent monotonic and smooths the
/// ETA from the rate of progress. Feed it once per frame (reset it when a new
/// launch or part starts). Overall progress never goes backwards; a scene's
/// percent never goes backwards inside that scene; only the last part's Done
/// reaches 100 % and "0:00"; Refused keeps the progress so far with no ETA
/// (never 100 % / 0:00); until enough progress exists and a rate is known the
/// ETA comes from the planned run length ([`Smooth::set_plan`]; `--` without
/// one), then eases between updates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Smooth {
    overall: u32,
    scene: Option<(u32, u32)>,
    scene_pct: Option<u32>,
    /// Last sample where the (clamped) overall percent changed: (elapsed s, pct).
    last: Option<(u64, u32)>,
    /// Smoothed progress rate in percent per second.
    rate: Option<f64>,
    eta_s: Option<u64>,
    eta_at: u64,
    /// 0.1.3: the planned length of the whole run (seconds), for an ETA from the
    /// start; `None` when no plan is known (the ETA then waits for progress).
    plan_s: Option<u64>,
}

/// 0.1.3: the ETA from the planned run length before progress gives a rate:
/// "~m:ss" of what is left of the plan, never under one minute; "--" without a plan.
pub fn planned_eta(plan_s: Option<u64>, elapsed_s: u64) -> String {
    planned_left(plan_s, elapsed_s).map_or_else(|| "--".into(), |s| format!("~{}", mmss(s)))
}

fn planned_left(plan_s: Option<u64>, elapsed_s: u64) -> Option<u64> {
    plan_s.map(|p| p.saturating_sub(elapsed_s).clamp(60, ETA_MAX_S))
}

impl Smooth {
    pub fn new() -> Smooth {
        Smooth::default()
    }

    pub fn reset(&mut self) {
        *self = Smooth::default();
    }

    /// The planned length of the whole run in seconds (kept until changed, also
    /// across [`Smooth::reset`] callers that set it again each frame).
    pub fn set_plan(&mut self, plan_s: Option<u64>) {
        self.plan_s = plan_s;
    }

    /// `pos` is the `(part index, part count)` of this part in the launch chain
    /// (0-based index, count >= 1); a single launch is `(0, 1)`. Only a `Done`
    /// on the last part is the whole run finishing.
    pub fn update(&mut self, overall_pct: u32, scene: (Option<u32>, Option<u32>), scene_pct: Option<u32>, elapsed_s: u64, state: PartState, pos: (usize, usize)) -> (u32, Option<u32>, String) {
        let final_part = pos.1 <= 1 || pos.0 + 1 >= pos.1;
        let whole_done = state == PartState::Done && final_part;
        let refused = state == PartState::Refused;
        let raw = overall_pct.min(100);
        let cap = if whole_done { 100 } else { 99 };
        let overall = if whole_done { 100 } else { raw.max(self.overall).min(cap) };
        self.overall = overall;
        let key = match scene {
            (Some(j), Some(m)) if j > 0 && m > 0 && j <= m => Some((j, m)),
            _ => None,
        };
        let scene_out = match (key, scene_pct) {
            (Some(k), Some(sp)) => {
                let sp = sp.min(cap);
                let same = self.scene == Some(k);
                let val = if same { self.scene_pct.unwrap_or(0).max(sp) } else { sp }.min(cap);
                self.scene = Some(k);
                self.scene_pct = Some(val);
                Some(val)
            }
            (Some(k), None) => {
                self.scene = Some(k);
                self.scene_pct = None;
                None
            }
            _ => {
                self.scene = None;
                self.scene_pct = None;
                None
            }
        };
        if whole_done {
            self.eta_s = Some(0);
            self.eta_at = elapsed_s;
            self.last = Some((elapsed_s, 100));
            return (100, scene_out, "0:00".into());
        }
        if refused {
            self.eta_s = None;
            return (overall, scene_out, "--".into());
        }
        match self.last {
            None => self.last = Some((elapsed_s, overall)),
            Some((t0, _)) if elapsed_s < t0 => {
                self.last = Some((elapsed_s, overall));
                self.rate = None;
                self.eta_s = None;
            }
            Some((t0, p0)) if overall > p0 => {
                let dt = elapsed_s.saturating_sub(t0);
                if dt > 0 {
                    let inst = f64::from(overall - p0) / dt as f64;
                    self.rate = Some(match self.rate {
                        Some(r) => r * 0.7 + inst * 0.3,
                        None => inst,
                    });
                }
                self.last = Some((elapsed_s, overall));
            }
            Some(_) => {}
        }
        let text = if overall < ETA_MIN_PCT {
            // 0.1.3: from the plan until progress gives a rate (it was "--" for the
            // whole first scene); the rate-based estimate then eases from it.
            self.eta_s = planned_left(self.plan_s, elapsed_s);
            self.eta_at = elapsed_s;
            planned_eta(self.plan_s, elapsed_s)
        } else if let Some(rate) = self.rate.filter(|r| *r > 0.0) {
            let raw_rem = ((100 - overall) as f64 / rate).clamp(0.0, ETA_MAX_S as f64);
            let est = match self.eta_s {
                Some(prev) => {
                    let dt = elapsed_s.saturating_sub(self.eta_at);
                    let decayed = prev.saturating_sub(dt) as f64;
                    (decayed * 2.0 + raw_rem) / 3.0
                }
                None => raw_rem,
            };
            let secs = est.round().clamp(1.0, ETA_MAX_S as f64) as u64;
            self.eta_s = Some(secs);
            self.eta_at = elapsed_s;
            format!("~{}", mmss(secs))
        } else {
            planned_eta(self.plan_s, elapsed_s)
        };
        (overall, scene_out, text)
    }
}

/// The overlay strip text: "Scene 3/6   Measuring   42%   ETA ~4:30   elapsed 7:12".
/// Before the first scene the scene number stands in as `-/N` and the stage is
/// always named.
pub fn overlay_line(p: &Progress, elapsed_s: u64) -> String {
    overlay_line_fmt(p, scene_pct(p.pct, p.scene, p.stage), &eta(p.pct, elapsed_s), elapsed_s)
}

/// The overlay line from already-smoothed values (the launcher's tick uses it).
pub fn overlay_line_fmt(p: &Progress, scene_pct: Option<u32>, eta: &str, elapsed_s: u64) -> String {
    let head = match (p.scene, scene_pct) {
        ((Some(j), Some(m)), Some(sp)) => format!("Scene {j}/{m}   {}   {sp}%", stage_short(p.stage)),
        ((None, Some(m)), _) => format!("Scene -/{m}   {}", stage_short(p.stage)),
        _ => stage_short(p.stage).to_string(),
    };
    format!("{head}   ETA {eta}   elapsed {}", mmss(elapsed_s))
}

/// Spreads a part's percent over a chained session: the parts before it count
/// in full, the part itself by its weight. `weights` are the parts' weights.
pub fn chain_pct(weights: &[u32], part: usize, pct: u32) -> u32 {
    let total: u64 = weights.iter().map(|w| u64::from(*w)).sum();
    if total == 0 {
        return pct.min(100);
    }
    let done: u64 = weights.iter().take(part).map(|w| u64::from(*w)).sum();
    let cur = u64::from(weights.get(part).copied().unwrap_or(0));
    ((done * 100 + cur * u64::from(pct.min(100))) / total).min(100) as u32
}

/// [`overlay_line`] with the ETA taken from `overall_pct` (the whole session)
/// and `elapsed_s` the whole session's wall time.
pub fn overlay_line_chain(p: &Progress, overall_pct: u32, elapsed_s: u64) -> String {
    overlay_line_fmt(p, scene_pct(p.pct, p.scene, p.stage), &eta(overall_pct, elapsed_s), elapsed_s)
}

/// The strip's fill percent from a raw progress line: the running scene's
/// percent once a scene is running (capped at 99), else overall.
pub fn overlay_pct(p: &Progress) -> u32 {
    scene_pct(p.pct, p.scene, p.stage).unwrap_or(p.pct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{progress_line, Sensitive};

    fn pr(l: &str) -> Progress {
        progress_line(l, &Sensitive::default()).unwrap()
    }

    fn eta_seconds(t: &str) -> u64 {
        let rest = t.strip_prefix('~').unwrap_or(t);
        let (m, s) = rest.split_once(':').unwrap();
        m.parse::<u64>().unwrap() * 60 + s.parse::<u64>().unwrap()
    }

    #[test]
    fn stage_percent_uses_known_durations() {
        assert_eq!(stage_pct(Stage::Settling, 30_000), Some(50));
        assert_eq!(stage_pct(Stage::Measuring, 90_000), Some(99));
        assert_eq!(stage_pct(Stage::LoadingScene, 1_000), Some(50));
        assert_eq!(stage_pct(Stage::MovingToScene, 60_000), Some(50));
        assert_eq!(stage_pct(Stage::StartingGame, 5_000), None);
        assert_eq!(stage_pct(Stage::CleaningUp, 5_000), None);
    }

    #[test]
    fn every_stage_has_plain_help() {
        use Stage::*;
        for st in [StartingGame, LoadingWorld, WaitingForWorld, LoadingScene, MovingToScene, Settling, Measuring, CleaningUp, Done, Refused, Working] {
            let t = stage_help(st);
            assert!(t.is_ascii() && t.ends_with('.') && !t.contains('\\') && !t.contains('/'), "{t}");
            let s = stage_short(st);
            assert!(s.is_ascii() && !s.contains('\\') && !s.contains('/'), "{s}");
        }
    }

    #[test]
    fn scene_percent_spreads_the_overall_bar_and_never_hits_100_while_running() {
        use Stage::*;
        assert_eq!(scene_pct(0, (Some(1), Some(4)), Measuring), Some(0));
        assert_eq!(scene_pct(10, (Some(1), Some(4)), Measuring), Some(40));
        // 25 % of 4 scenes used to read 100 % inside scene 1; now capped at 99 until Done.
        assert_eq!(scene_pct(25, (Some(1), Some(4)), Measuring), Some(99));
        assert_eq!(scene_pct(30, (Some(2), Some(4)), Measuring), Some(20));
        assert_eq!(scene_pct(10, (Some(2), Some(4)), Measuring), Some(0), "never negative");
        assert_eq!(scene_pct(100, (Some(4), Some(4)), MovingToScene), Some(99));
        assert_eq!(scene_pct(100, (Some(4), Some(4)), Done), Some(100));
        assert_eq!(scene_pct(50, (None, Some(4)), Measuring), None);
        assert_eq!(scene_pct(50, (Some(5), Some(4)), Measuring), None);
    }

    #[test]
    fn eta_waits_for_enough_progress_and_is_clamped() {
        assert_eq!(eta(0, 60), "--");
        assert_eq!(eta(2, 90), "--", "2 percent never reads as ~37 minutes");
        assert_eq!(eta(9, 600), "--");
        assert_eq!(eta(10, 0), "--");
        assert_eq!(eta(50, 60), "~1:00");
        assert_eq!(eta(20, 120), "~8:00");
        assert_eq!(eta(100, 30), "0:00");
        // A huge elapsed time cannot produce an hours-long ETA.
        let huge = eta(10, 3600);
        assert_eq!(huge, format!("~{}", mmss(ETA_MAX_S)), "{huge}");
        assert!(eta_seconds(&huge) <= ETA_MAX_S);
    }

    #[test]
    fn chain_percent_spreads_over_the_parts() {
        let w = [12, 9, 9];
        assert_eq!(chain_pct(&w, 0, 0), 0);
        assert_eq!(chain_pct(&w, 0, 100), 40);
        assert_eq!(chain_pct(&w, 1, 0), 40);
        assert_eq!(chain_pct(&w, 2, 100), 100);
        assert_eq!(chain_pct(&w, 1, 50), 55);
        assert_eq!(chain_pct(&[], 0, 30), 30);
        assert_eq!(chain_pct(&[1], 0, 30), 30);
    }

    #[test]
    fn overlay_line_before_a_scene_uses_the_stage_and_gated_eta() {
        let p = pr("[0:30] launch 1/1 scene -/3 Loading world 5%");
        let line = overlay_line(&p, 30);
        assert_eq!(line, "Scene -/3   Loading world   ETA --   elapsed 0:30");
        assert!(!line.contains("~9:30"), "early linear ETA is hidden");
    }

    #[test]
    fn scene_never_reads_100_percent_mid_flight() {
        // A flight scene whose computed spread is already past 100 % while still moving.
        let p = pr("[5:00] launch 1/1 scene 2/5 Moving to scene 45%");
        let v = derive(Some(&p), Pack::V02, 300, 12_000);
        assert_eq!(v.scene_pct, Some(99), "capped before the scene is done");
        let line = overlay_line(&p, 300);
        assert!(line.contains("Scene 2/5   Moving   99%"), "{line}");
        assert!(line.contains("ETA"), "{line}");
        assert!(!line.contains("100%"), "no 100 % while still in the scene: {line}");
        // Only the Done stage shows 100 %.
        let done = pr("[8:00] launch 1/1 scene 5/5 Done 100%");
        let vd = derive(Some(&done), Pack::V02, 480, 0);
        assert_eq!(vd.scene_pct, Some(100));
        assert!(overlay_line(&done, 480).contains("Scene 5/5   Done   100%"));
    }

    #[test]
    fn view_and_overlay_text() {
        let p = pr("[3:00] launch 1/1 scene 1/3 Moving to scene 40% | stall 5 ms (scene 1)");
        let v = derive(Some(&p), Pack::MotionPan, 180, 12_000);
        assert_eq!(v.overall_pct, 40);
        assert_eq!(v.stage_pct, Some(10));
        assert_eq!(v.scene_text, "Scene 1/3 Pan");
        assert_eq!(v.eta, "~4:30");
        assert_eq!(v.last_event, "stall 5 ms (scene 1)");
        assert_eq!(v.scene_pct, Some(99));
        assert_eq!(overlay_line(&p, 180), "Scene 1/3   Moving   99%   ETA ~4:30   elapsed 3:00");
        assert_eq!(overlay_pct(&p), 99);
        assert_eq!(derive(None, Pack::V01Full, 3, 0).stage_text, "Starting the game");
    }

    /// 0.1.3 fault: the running heading read "Starting the game:" for Extended and
    /// Night but "Starting:" for City skyline (no progress line yet). One wording.
    #[test]
    fn the_start_reads_the_same_before_and_after_the_first_progress_line() {
        let first = pr("[0:01] launch 1/1 scene -/4 Starting game 0%");
        assert_eq!(derive(None, Pack::V02SkyDay, 1, 0).stage_text, derive(Some(&first), Pack::V02SkyDay, 1, 0).stage_text);
        assert_eq!(derive(None, Pack::V02, 1, 0).stage_text, "Starting the game");
    }

    /// 0.1.3 fault: the Explosions part showed "Scene 1/1 combat" on the running
    /// screen. Scene names are plain labels everywhere.
    #[test]
    fn running_scene_names_are_plain_labels() {
        let one = [Pack::V02, Pack::V02Drive, Pack::V02Fx];
        let t = session_scene_text(&one, Some((2, 1, 1)));
        assert_eq!(t, "Part 3/3: Explosions   Scene 1/1 Close explosions");
        assert_eq!(session_scene_text(&one, Some((0, 1, 4))), "Part 1/3: Flights   Scene 1/4 Check");
        let p = pr("[9:00] launch 1/1 scene 1/1 Measuring 50%");
        assert_eq!(scene_text(&p, Pack::V02Fx), "Scene 1/1 Close explosions");
        for pack in [Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02DriveCity, Pack::V02Fx, Pack::V02NightFlight, Pack::V02NightFx, Pack::V02SkyDay, Pack::V02SkyNight] {
            for (k, raw) in pack.scene_names().iter().enumerate() {
                let plain = crate::args::scene_plain(raw, k as u32);
                assert!(!plain.contains('-') && plain != *raw, "{pack:?} {raw} -> {plain}");
            }
        }
    }

    /// 0.1.3 fault: the overlay showed "ETA --" for the whole first scene. With a
    /// planned run length the ETA is shown from the start and then follows progress.
    #[test]
    fn eta_comes_from_the_plan_until_progress_gives_a_rate() {
        assert_eq!(planned_eta(None, 30), "--");
        assert_eq!(planned_eta(Some(15 * 60), 0), "~15:00");
        assert_eq!(planned_eta(Some(15 * 60), 14 * 60 + 30), "~1:00", "never under a minute");
        let mut s = Smooth::new();
        s.set_plan(Some(12 * 60));
        let (_, _, eta) = s.update(0, (None, Some(4)), None, 5, PartState::Running, (0, 1));
        assert_eq!(eta, "~11:55");
        let (_, _, eta) = s.update(3, (Some(1), Some(4)), Some(12), 60, PartState::Running, (0, 1));
        assert_eq!(eta, "~11:00");
        // Past 10 % the rate takes over, easing from the planned value.
        let (_, _, eta) = s.update(20, (Some(2), Some(4)), Some(10), 150, PartState::Running, (0, 1));
        assert!(eta.starts_with('~') && eta_seconds(&eta) > 0, "{eta}");
        // Refused: no ETA, plan or not.
        let (_, _, eta) = s.update(20, (Some(2), Some(4)), Some(10), 160, PartState::Refused, (0, 1));
        assert_eq!(eta, "--");
        // Without a plan nothing changes: "--" until enough progress.
        let mut n = Smooth::new();
        assert_eq!(n.update(3, (Some(1), Some(4)), Some(12), 60, PartState::Running, (0, 1)).2, "--");
    }

    #[test]
    fn smooth_keeps_progress_monotonic_and_never_shows_100_early() {
        let mut s = Smooth::new();
        // Early progress: no ETA at all.
        let (o1, sp1, e1) = s.update(5, (Some(1), Some(5)), Some(20), 40, PartState::Running, (0, 1));
        assert_eq!((o1, sp1), (5, Some(20)));
        assert_eq!(e1, "--");
        // Enough progress and a rate: ETA appears and is sane (minutes, not tens of minutes).
        let (o2, sp2, e2) = s.update(12, (Some(1), Some(5)), Some(60), 60, PartState::Running, (0, 1));
        assert_eq!((o2, sp2), (12, Some(60)));
        assert!(e2.starts_with('~'), "eta appears once progress exists: {e2}");
        assert!(eta_seconds(&e2) < 10 * 60, "early ETA stays reasonable: {e2}");
        // The child percent dips after a scene boundary: displayed progress stays put.
        let (o3, sp3, e3) = s.update(9, (Some(1), Some(5)), Some(40), 75, PartState::Running, (0, 1));
        assert_eq!((o3, sp3), (12, Some(60)), "overall and scene percent never go backwards in a scene");
        assert!(eta_seconds(&e3) < 10 * 60, "smoothed ETA stays reasonable: {e3}");
        // A scene percent at 100 while still running is clamped to 99.
        let (_, sp4, _) = s.update(40, (Some(2), Some(5)), Some(100), 120, PartState::Running, (0, 1));
        assert_eq!(sp4, Some(99));
        // A new scene resets the scene percent (and still caps at 99).
        let (_, sp5, _) = s.update(42, (Some(3), Some(5)), Some(10), 130, PartState::Running, (0, 1));
        assert_eq!(sp5, Some(10));
        // Done reaches 100 and zero ETA.
        let (o6, sp6, e6) = s.update(100, (Some(5), Some(5)), Some(100), 600, PartState::Done, (0, 1));
        assert_eq!((o6, sp6, e6.as_str()), (100, Some(100), "0:00"));
        s.reset();
        assert_eq!(s, Smooth::new());
    }

    #[test]
    fn smooth_eta_is_gated_until_progress_and_a_rate_exist() {
        let mut s = Smooth::new();
        let (_, _, e) = s.update(2, (Some(1), Some(5)), Some(10), 90, PartState::Running, (0, 1));
        assert_eq!(e, "--", "2 percent does not extrapolate to ~37 minutes");
        let (_, _, e) = s.update(4, (Some(1), Some(5)), Some(20), 110, PartState::Running, (0, 1));
        assert_eq!(e, "--");
        let (_, _, e) = s.update(11, (Some(1), Some(5)), Some(55), 150, PartState::Running, (0, 1));
        assert!(e.starts_with('~'), "{e}");
        assert!(eta_seconds(&e) < 15 * 60, "{e}");
        // Elapsed time going backwards (a new launch without reset) clears the estimate.
        let (_, _, e) = s.update(12, (Some(1), Some(5)), Some(60), 20, PartState::Running, (0, 1));
        assert_eq!(e, "--");
    }

    #[test]
    fn smooth_multi_part_done_keeps_the_chain_overall() {
        let w = [9, 4, 4, 4];
        let mut s = Smooth::new();
        // Part 0 at 80 % of its time: chain overall is 34.
        let (o1, sp1, _) = s.update(view_chain(&w, 0, 80), (Some(3), Some(3)), Some(50), 240, PartState::Running, (0, 4));
        assert_eq!((o1, sp1), (34, Some(50)));
        let (o2, sp2, e2) = s.update(view_chain(&w, 0, 80), (Some(3), Some(3)), Some(50), 300, PartState::Running, (0, 4));
        assert_eq!((o2, sp2), (34, Some(50)));
        assert_ne!(e2, "0:00");
        // Part 0's log ends Done 100 %: chain input is 42, not 100.
        let (o3, sp3, e3) = s.update(view_chain(&w, 0, 100), (Some(3), Some(3)), Some(100), 310, PartState::Done, (0, 4));
        assert_eq!(o3, 42, "non-final Done keeps the chain overall");
        assert!(sp3.unwrap() <= 99, "non-final Done does not show 100 percent");
        assert_ne!(e3, "0:00", "non-final Done has no zero ETA");
        assert!(o3 >= o2 && eta_seconds(&e3) > 0);
        // Next part after reset starts at the same chain position: no jump, no 100.
        s.reset();
        let (o4, sp4, e4) = s.update(view_chain(&w, 1, 0), (Some(1), Some(1)), Some(0), 315, PartState::Running, (1, 4));
        assert_eq!((o4, sp4, e4.as_str()), (42, Some(0), "--"));
        // Part 1 runs to 50 % and finishes Done: still monotonic, never 100.
        let (o5, _, _) = s.update(view_chain(&w, 1, 50), (Some(1), Some(1)), Some(50), 400, PartState::Running, (1, 4));
        assert!(o5 >= o4 && o5 < 100);
        let (o6, _, e6) = s.update(view_chain(&w, 1, 100), (Some(1), Some(1)), Some(100), 450, PartState::Done, (1, 4));
        assert!(o6 >= o5 && o6 < 100 && e6 != "0:00");
        // Only the last part's Done is the whole run done.
        s.reset();
        let (o7, sp7, e7) = s.update(view_chain(&w, 3, 100), (Some(1), Some(1)), Some(100), 1200, PartState::Done, (3, 4));
        assert_eq!((o7, sp7, e7.as_str()), (100, Some(100), "0:00"));
    }

    #[test]
    fn smooth_refused_keeps_progress_and_never_shows_100() {
        // Refused at 4 %: stays low, no zero ETA.
        let mut s = Smooth::new();
        let (o, sp, e) = s.update(4, (Some(1), Some(4)), Some(8), 50, PartState::Refused, (0, 1));
        assert_eq!((o, sp, e.as_str()), (4, Some(8), "--"));
        // Refused after higher progress: keeps the prior overall and scene, ETA clears.
        let mut s = Smooth::new();
        let (o1, sp1, _) = s.update(42, (Some(2), Some(4)), Some(66), 300, PartState::Running, (0, 2));
        assert_eq!((o1, sp1), (42, Some(66)));
        let (o2, sp2, e2) = s.update(30, (Some(2), Some(4)), Some(40), 310, PartState::Refused, (0, 2));
        assert_eq!((o2, sp2), (42, Some(66)), "Refused keeps the progress shown so far");
        assert_eq!(e2, "--");
        assert!(!(o2 == 100 || e2 == "0:00"), "Refused never reports a finished run");
        // Even a refused last part never reports 100 / 0:00.
        let (o3, _, e3) = s.update(100, (Some(4), Some(4)), Some(100), 320, PartState::Refused, (1, 2));
        assert_eq!(o3, 99, "only a Done part reaches 100");
        assert_eq!(e3, "--");
    }

    #[test]
    fn smooth_window_and_taskbar_progress_do_not_jump_to_100_and_back() {
        let w = [9, 4, 4, 4];
        let mut s = Smooth::new();
        let mut last_overall = 0;
        let mut last_taskbar = 0;
        for part in 0..w.len() {
            // A fresh Smooth per part, exactly like the launcher resets it.
            if part > 0 {
                s.reset();
            }
            let samples = [(0u32, 0u32), (40, 30), (80, 60), (100, 100)];
            for (raw, scene_raw) in samples {
                let done = raw == 100;
                let state = if done { PartState::Done } else { PartState::Running };
                let (overall, scene, eta) = s.update(view_chain(&w, part, raw), (Some(1), Some(1)), Some(scene_raw), (part as u64) * 300 + u64::from(raw) * 2, state, (part, w.len()));
                assert!(overall >= last_overall, "window progress went backwards at part {part} {raw}%");
                assert!(overall <= 100);
                let taskbar = scene.unwrap_or(overall);
                // The taskbar mirrors the strip's scene percent; neither may hit 100
                // before the last part is done, so there is no 100 -> low jump.
                if part + 1 < w.len() {
                    assert!(overall < 100, "window progress jumped to 100 at part {part}");
                    assert!(taskbar < 100, "taskbar progress jumped to 100 at part {part}");
                    assert_ne!(eta, "0:00");
                }
                if !done {
                    assert!(taskbar <= 99);
                }
                last_overall = overall;
                last_taskbar = taskbar;
            }
        }
        assert_eq!((last_overall, last_taskbar), (100, 100));
    }

    fn view_chain(weights: &[u32], part: usize, pct: u32) -> u32 {
        chain_pct(weights, part, pct)
    }
}
