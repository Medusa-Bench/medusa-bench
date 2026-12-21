// SPDX-License-Identifier: GPL-3.0-or-later
//! UI-1: live console progress for a Director run, read-only from the run's
//! `lbench-director.log` (`pack run` feeds it the bytes it already tails;
//! `mbench watch <run dir>` re-reads the file). It never touches the game.
//!
//! [`Snap::parse`] folds the log into the current stage through a closed table
//! of Director words; an unknown line becomes the stage "working..." and never
//! fails. [`render`] turns a snapshot into plain-ASCII lines. [`Sink`] prints
//! them: rewritten in place on a TTY (ANSI cursor-up, no colour), one line per
//! change otherwise. Nothing printed holds a path, a coordinate or an
//! environment value: only stage words, counts, times and log codes.

use std::io::Write;

/// Director timings, mirrored from `director/director.h` (the plan carries no
/// scene durations). Only used for bars and the ETA, never for decisions.
const PRESTREAM_MS: u64 = 2_000;
const ARRIVE_CAP_MS: u64 = 120_000;
const SETTLE_MS: u64 = 60_000;
const WINDOW_MS: u64 = 60_000;
/// Boot cap of the launch tool, world-load and go-wait expectations (observed
/// real runs: GO about 120 s after the Director started).
const BOOT_CAP_MS: u64 = 180_000;
const WORLD_LOAD_MS: u64 = 60_000;
const GO_WAIT_MS: u64 = 120_000;
/// One scene end to end in a real run (GATE to DONE: 125 s).
const SCENE_EXPECT_MS: u64 = 125_000;
/// The log only grows on a 10 s heartbeat; extrapolate at most this far.
const EXTRAPOLATE_MS: u64 = 9_900;

/// 0.1.5: the Director time "now" for the bars and the ETA. The log grows on a 10 s heartbeat,
/// so a quiet log is extrapolated by at most [`EXTRAPOLATE_MS`]. Inside a measuring window the
/// Director holds every log line until the window closes (no disk writes while it measures,
/// `lb_dlog_hold`), so the log is silent for the whole 60 s window by design: there the
/// extrapolation runs on to the window's end. Before this the overall percent froze for every
/// measuring window (an Explosions only run, one scene, sat at 44 % until the game closed).
fn now_of(s: &Snap, c: &Ctx) -> u64 {
    let cap = if s.stage == Stage::Measuring { (s.stage_ts + WINDOW_MS).saturating_sub(s.last_ts).max(EXTRAPOLATE_MS) } else { EXTRAPOLATE_MS };
    s.last_ts + c.since_growth_ms.min(cap)
}
const WIDTH: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    StartingGame,
    LoadingWorld,
    WaitingForWorld,
    LoadingScene,
    MovingToScene,
    Settling,
    Measuring,
    CleaningUp,
    Done,
    Refused,
    Working,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::StartingGame => "Starting game",
            Stage::LoadingWorld => "Loading world",
            Stage::WaitingForWorld => "Waiting for world to settle",
            Stage::LoadingScene => "Loading scene",
            Stage::MovingToScene => "Moving to scene",
            Stage::Settling => "Settling",
            Stage::Measuring => "Measuring",
            Stage::CleaningUp => "Cleaning up",
            Stage::Done => "Done",
            Stage::Refused => "Refused",
            Stage::Working => "working...",
        }
    }

    /// A stable machine id for the run log.
    pub fn id(self) -> &'static str {
        match self {
            Stage::StartingGame => "starting_game",
            Stage::LoadingWorld => "loading_world",
            Stage::WaitingForWorld => "waiting_for_world",
            Stage::LoadingScene => "loading_scene",
            Stage::MovingToScene => "moving_to_scene",
            Stage::Settling => "settling",
            Stage::Measuring => "measuring",
            Stage::CleaningUp => "cleaning_up",
            Stage::Done => "done",
            Stage::Refused => "refused",
            Stage::Working => "working",
        }
    }

    /// The known duration or cap of the stage, when it has one.
    fn cap_ms(self) -> Option<u64> {
        match self {
            Stage::StartingGame => Some(BOOT_CAP_MS),
            Stage::LoadingWorld => Some(WORLD_LOAD_MS),
            Stage::WaitingForWorld => Some(GO_WAIT_MS - WORLD_LOAD_MS),
            Stage::LoadingScene => Some(PRESTREAM_MS),
            Stage::MovingToScene => Some(ARRIVE_CAP_MS),
            Stage::Settling => Some(SETTLE_MS),
            Stage::Measuring => Some(WINDOW_MS),
            _ => None,
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Stage::Done | Stage::Refused)
    }
}

/// What the log says so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    /// Scenes announced by `ARMED`.
    pub scenes: Option<u32>,
    armed_ts: Option<u64>,
    go_ts: Option<u64>,
    pub stage: Stage,
    /// Director time at which the stage began.
    stage_ts: u64,
    /// The scene being run (0-based) and when its GATE came.
    scene: Option<u32>,
    scene_ts: u64,
    /// Scenes finished or skipped, and the time each took.
    scenes_done: u32,
    scene_took: Vec<u64>,
    /// The newest Director timestamp.
    pub last_ts: u64,
    pub last_event: Option<String>,
}

fn code(s: &str) -> Option<&str> {
    (!s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')).then_some(s)
}

fn num(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 12 {
        return None;
    }
    s.parse().ok()
}

fn scene_label(s: &str) -> u64 {
    num(s).map_or(0, |n| n + 1)
}

impl Snap {
    /// Before any log line: the game is starting.
    pub fn new() -> Snap {
        Snap { scenes: None, armed_ts: None, go_ts: None, stage: Stage::StartingGame, stage_ts: 0, scene: None, scene_ts: 0, scenes_done: 0, scene_took: Vec::new(), last_ts: 0, last_event: None }
    }

    /// Scenes finished or skipped so far.
    pub fn scenes_done(&self) -> u32 {
        self.scenes_done
    }

    /// A scene has started (GATE seen) and not yet ended.
    pub fn scene_running(&self) -> bool {
        self.scene.is_some() && !self.stage.finished()
    }

    /// The scene being run (0-based), when a GATE has been seen.
    pub fn scene_index(&self) -> Option<u32> {
        self.scene
    }

    pub fn parse(log: &str) -> Snap {
        let mut s = Snap::new();
        for l in log.lines() {
            s.line(l);
        }
        s
    }

    fn enter(&mut self, st: Stage, ts: u64) {
        if self.stage != st {
            self.stage = st;
            self.stage_ts = ts;
        }
    }

    fn scene_end(&mut self, ts: u64) {
        if self.scene.take().is_some() {
            self.scenes_done += 1;
            self.scene_took.push(ts.saturating_sub(self.scene_ts));
        }
    }

    fn line(&mut self, l: &str) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let Some(ts) = w.first().and_then(|t| num(t)) else {
            // The header, `LOG_CAP` and anything unreadable.
            if w == ["LOG_CAP"] {
                self.last_event = Some("log capped".into());
            } else if !w.is_empty() && l.trim() != mbench_vicehook::director_log::HEADER && !self.stage.finished() {
                self.enter(Stage::Working, self.last_ts);
            }
            return;
        };
        self.last_ts = self.last_ts.max(ts);
        self.settle_stage();
        if self.stage.finished() {
            // Teardown lines after a refusal or END change nothing.
            return;
        }
        match w[1..] {
            ["START", ..] => self.enter(Stage::LoadingWorld, ts),
            ["ARMED", _, sc, _] => {
                self.scenes = sc.strip_prefix("scenes=").and_then(num).map(|n| n as u32);
                self.armed_ts = Some(ts);
                self.enter(Stage::LoadingWorld, ts);
            }
            ["GO"] => {
                self.go_ts = Some(ts);
                self.enter(Stage::WaitingForWorld, ts);
            }
            ["SCENE", sc, step] => {
                let Some(n) = num(sc) else { return self.enter(Stage::Working, ts) };
                if step == "GATE" && self.scene != Some(n as u32) {
                    self.scene_end(ts);
                    self.scene = Some(n as u32);
                    self.scene_ts = ts;
                }
                match step {
                    "GATE" | "RESET" | "PIN" | "WANTED" | "STREAM" | "STAGE" | "CAMERA" => self.enter(Stage::LoadingScene, ts),
                    "TELEPORT" => self.enter(Stage::MovingToScene, ts),
                    "SETTLE" => self.enter(Stage::Settling, ts),
                    "MEASURE_OPEN" => self.enter(Stage::Measuring, ts),
                    "MEASURE_CLOSE" | "TEARDOWN" => self.enter(Stage::CleaningUp, ts),
                    "DONE" => {
                        self.enter(Stage::CleaningUp, ts);
                        self.scene_end(ts);
                    }
                    _ => self.enter(Stage::Working, ts),
                }
            }
            ["READBACK", sc, kind, ok] => {
                // Only an unconfirmed position matters (the Director then skips the scene,
                // ANCHOR_UNREACHED); a `weather 0` readback is the normal state without a weather record.
                if ok == "0" && kind == "coords" {
                    self.last_event = Some(format!("readback mismatch (scene {})", scene_label(sc)));
                }
            }
            // 0.1.5: plain words ("window 1 measured" before).
            ["WINDOW", sc, ..] => self.last_event = Some(format!("scene {} measured", scene_label(sc))),
            ["SELF", ..] | ["HEARTBEAT"] | ["TEARDOWN", _, _] => {}
            ["GAP", ms] => self.last_event = Some(format!("gap {} ms", num(ms).unwrap_or(0))),
            ["STALL", sc, ms] => {
                self.last_event = Some(format!("stall {} ms (scene {})", num(ms).unwrap_or(0), scene_label(sc)));
                if self.stage == Stage::Settling {
                    // The Director restarts the settle time after a stall.
                    self.stage_ts = ts;
                }
            }
            ["SKIP", sc, c] => {
                self.last_event = Some(format!("scene {} skipped: {}", scene_label(sc), code(c).unwrap_or("?")));
                self.enter(Stage::CleaningUp, ts);
                self.scene_end(ts);
            }
            ["REFUSE", c] => {
                self.last_event = Some(format!("refused: {}", code(c).unwrap_or("?")));
                self.enter(Stage::Refused, ts);
            }
            ["DORMANT", c, ..] => {
                self.last_event = Some(format!("dormant: {}", code(c).unwrap_or("?")));
                self.enter(Stage::Refused, ts);
            }
            ["END"] => self.enter(Stage::Done, ts),
            _ => self.enter(Stage::Working, ts),
        }
    }

    /// Armed, no go yet and the world-load time is up: the go wait begins.
    fn settle_stage(&mut self) {
        if let (Stage::LoadingWorld, None, Some(a)) = (self.stage, self.go_ts, self.armed_ts) {
            if self.last_ts.saturating_sub(a) >= WORLD_LOAD_MS {
                self.stage = Stage::WaitingForWorld;
                self.stage_ts = a + WORLD_LOAD_MS;
            }
        }
    }

    /// Mark the run over without an END line (the tool exited).
    pub fn force_done(&mut self) {
        if !self.stage.finished() {
            self.stage = Stage::Done;
            self.stage_ts = self.last_ts;
        }
    }
}

impl Default for Snap {
    fn default() -> Self {
        Snap::new()
    }
}

/// Per-frame facts the log does not hold.
#[derive(Debug, Clone, Copy)]
pub struct Ctx {
    /// (launch i, of N), 1-based.
    pub launch: (u32, u32),
    /// Scenes of the plan, when the log has not said yet.
    pub scenes_hint: Option<u32>,
    /// Wall time since the run began; `None` shows Director time.
    pub elapsed_ms: Option<u64>,
    /// Wall time since the log last grew (capped by [`EXTRAPOLATE_MS`]).
    pub since_growth_ms: u64,
}

impl Ctx {
    pub fn new() -> Ctx {
        Ctx { launch: (1, 1), scenes_hint: None, elapsed_ms: None, since_growth_ms: 0 }
    }
}

impl Default for Ctx {
    fn default() -> Self {
        Ctx::new()
    }
}

/// The overall estimate: (percent, ETA ms) in Director time.
fn overall(s: &Snap, now: u64, scenes: u32) -> (u32, Option<u64>) {
    if s.stage == Stage::Done {
        return (100, Some(0));
    }
    let Some(armed) = s.armed_ts else { return (0, None) };
    let avg = if s.scene_took.is_empty() { SCENE_EXPECT_MS } else { s.scene_took.iter().sum::<u64>() / s.scene_took.len() as u64 };
    let go_left = if s.go_ts.is_none() && s.scene.is_none() && s.scenes_done == 0 { GO_WAIT_MS.saturating_sub(now.saturating_sub(armed)) } else { 0 };
    let cur_left = if s.scene.is_some() { avg.saturating_sub(now.saturating_sub(s.scene_ts)) } else { 0 };
    let later = u64::from(scenes.saturating_sub(s.scenes_done + u32::from(s.scene.is_some()))) * avg;
    let eta = go_left + cur_left + later;
    let spent = now.saturating_sub(armed);
    ((spent * 100 / (spent + eta).max(1)).min(99) as u32, Some(eta))
}

fn mmss(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn bar(pct: u32) -> String {
    let n = (pct.min(100) as usize * WIDTH) / 100;
    format!("[{}{}] {:>3}%", "#".repeat(n), "-".repeat(WIDTH - n), pct.min(100))
}

fn scene_text(s: &Snap, c: &Ctx) -> String {
    let scenes = s.scenes.or(c.scenes_hint);
    let no = s.scene.map_or(s.scenes_done + 1, |n| n + 1).min(scenes.unwrap_or(u32::MAX));
    match scenes {
        Some(m) if s.armed_ts.is_some() => format!("{no}/{m}"),
        Some(m) => format!("-/{m}"),
        None => "-/-".into(),
    }
}

/// Five plain ASCII lines (each under 80 columns).
pub fn render(s: &Snap, c: &Ctx) -> Vec<String> {
    let now = now_of(s, c);
    let (pct, eta) = overall(s, now, s.scenes.or(c.scenes_hint).unwrap_or(0));
    let eta_txt = eta.map_or("--".to_string(), |e| format!("~{}", mmss(e)));
    let spent = now.saturating_sub(s.stage_ts);
    let (spct, stage_txt) = match (s.stage, s.stage.cap_ms()) {
        (Stage::Done, _) => (100, s.stage.name().to_string()),
        (st, Some(cap)) => ((spent * 100 / cap).min(100) as u32, format!("{}  ({} s / {} s)", st.name(), spent / 1000, cap / 1000)),
        (st, None) => (0, st.name().to_string()),
    };
    vec![
        format!("mbench  launch {}/{}  scene {}  elapsed {}  ETA {}", c.launch.0, c.launch.1, scene_text(s, c), mmss(c.elapsed_ms.unwrap_or(now)), eta_txt),
        format!("overall {}", bar(pct)),
        format!("stage   {stage_txt}"),
        format!("        {}", bar(spct)),
        format!("last    {}", s.last_event.as_deref().unwrap_or("-")),
    ]
}

/// The strip text and overall percent of this state (what the overlay timeline log records).
pub fn overlay_text(s: &Snap, c: &Ctx) -> (String, u32) {
    let now = now_of(s, c);
    let (pct, eta) = overall(s, now, s.scenes.or(c.scenes_hint).unwrap_or(0));
    let eta_txt = eta.map_or("--".to_string(), |e| format!("~{}", mmss(e)));
    (format!("Scene {}   {}   ETA {}   elapsed {}", scene_text(s, c), s.stage.name(), eta_txt, mmss(c.elapsed_ms.unwrap_or(now))), pct)
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// One plain line for non-TTY output (the launcher reads it). 0.1.5: inside a measuring
/// window the percent moves on with the wall clock ([`now_of`]); elsewhere it follows the log.
pub fn plain_line(s: &Snap, c: &Ctx) -> String {
    let now = if s.stage == Stage::Measuring { now_of(s, c) } else { s.last_ts };
    let (pct, _) = overall(s, now, s.scenes.or(c.scenes_hint).unwrap_or(0));
    let ev = s.last_event.as_deref().map(|e| format!(" | {e}")).unwrap_or_default();
    format!("[{}] launch {}/{} scene {} {} {}%{}", mmss(c.elapsed_ms.unwrap_or(s.last_ts)), c.launch.0, c.launch.1, scene_text(s, c), s.stage.name(), pct, ev)
}

// Test seam: every frame `Sink::show` writes is also kept here (per thread).
#[cfg(test)]
thread_local! {
    pub(crate) static CAPTURE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where frames go.
pub struct Sink {
    tty: bool,
    drawn: usize,
    last_plain: String,
}

impl Sink {
    /// `tty`: rewrite in place with ANSI cursor-up; otherwise plain lines.
    pub fn new(tty: bool) -> Sink {
        Sink { tty, drawn: 0, last_plain: String::new() }
    }

    pub fn show(&mut self, s: &Snap, c: &Ctx) {
        let f = self.frame(s, c);
        #[cfg(test)]
        CAPTURE.with(|c| c.borrow_mut().push(f.clone()));
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(f.as_bytes());
        let _ = err.flush();
    }

    /// The bytes [`Sink::show`] writes (separate so tests can snapshot them).
    pub fn frame(&mut self, s: &Snap, c: &Ctx) -> String {
        if self.tty {
            let lines = render(s, c);
            let mut o = String::new();
            if self.drawn > 0 {
                o.push_str(&format!("\x1b[{}A", self.drawn));
            }
            for l in &lines {
                o.push_str(&format!("\r\x1b[2K{l}\n"));
            }
            self.drawn = lines.len();
            o
        } else {
            let l = plain_line(s, c);
            // The time prefix moves every second; compare without it.
            let key = l.split_once("] ").map_or(l.clone(), |(_, r)| r.to_string());
            if key == self.last_plain {
                return String::new();
            }
            self.last_plain = key;
            l + "\n"
        }
    }
}

/// A running display: feed it the whole log bytes as often as you like.
pub struct Live {
    sink: Sink,
    ctx: Ctx,
    t0: std::time::Instant,
    grew: std::time::Instant,
    len: usize,
    wall: bool,
    snap: Snap,
    /// F5: the overlay timeline log, so `mbench overlay-burn` works on a console run too.
    timeline: Option<mbench_score::timelinelog::TimelineLog>,
}

impl Live {
    /// `wall`: show wall time since now as "elapsed" (else Director time).
    pub fn new(launch: (u32, u32), scenes_hint: Option<u32>, tty: bool, wall: bool) -> Live {
        let now = std::time::Instant::now();
        Live { sink: Sink::new(tty), ctx: Ctx { launch, scenes_hint, ..Ctx::new() }, t0: now, grew: now, len: 0, wall, snap: Snap::new(), timeline: None }
    }

    /// Also write the strip text and percent to `<state dir>\overlay` (as the launcher does).
    pub fn with_timeline(mut self, state_dir: &std::path::Path) -> Live {
        self.timeline = Some(mbench_score::timelinelog::TimelineLog::new(Some(state_dir)));
        self
    }

    pub fn update(&mut self, log: &[u8]) {
        if log.len() != self.len {
            self.len = log.len();
            self.grew = std::time::Instant::now();
            self.snap = Snap::parse(&String::from_utf8_lossy(log));
        }
        self.ctx.since_growth_ms = self.grew.elapsed().as_millis() as u64;
        self.ctx.elapsed_ms = self.wall.then(|| self.t0.elapsed().as_millis() as u64);
        self.sink.show(&self.snap, &self.ctx);
        if let Some(t) = self.timeline.as_mut() {
            let (line, pct) = overlay_text(&self.snap, &self.ctx);
            t.shown(epoch_ms(), &line, pct);
        }
    }

    /// The log was final (the tool ended or the run folder is complete).
    pub fn finish(&mut self, log: &[u8]) {
        self.update(log);
        if !self.snap.stage.finished() {
            self.snap.force_done();
            self.snap.last_event = Some("run ended before END".into());
        }
        self.ctx.since_growth_ms = 0;
        self.sink.show(&self.snap, &self.ctx);
        if let Some(t) = self.timeline.as_mut() {
            let (line, pct) = overlay_text(&self.snap, &self.ctx);
            t.shown(epoch_ms(), &line, pct);
            t.hidden(epoch_ms());
            t.end();
        }
    }

    pub fn stage(&self) -> Stage {
        self.snap.stage
    }
}

/// Turn on ANSI processing for the stderr console (Windows 10+). `false`
/// means the console cannot do it: use plain lines.
#[cfg(windows)]
pub fn enable_ansi() -> bool {
    use windows::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_ERROR_HANDLE};
    // SAFETY: plain Win32 calls on the process's own stderr handle.
    unsafe {
        let Ok(h) = GetStdHandle(STD_ERROR_HANDLE) else { return false };
        let mut m = Default::default();
        if GetConsoleMode(h, &mut m).is_err() {
            return false;
        }
        m.0 & ENABLE_VIRTUAL_TERMINAL_PROCESSING.0 != 0 || SetConsoleMode(h, m | ENABLE_VIRTUAL_TERMINAL_PROCESSING).is_ok()
    }
}

#[cfg(not(windows))]
pub fn enable_ansi() -> bool {
    true
}

/// `true` when stderr is a console that takes ANSI.
pub fn stderr_is_tty() -> bool {
    use std::io::IsTerminal;
    std::io::stderr().is_terminal() && enable_ansi()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = include_str!("../tests/fixtures/progress/done/lbench-director.log.txt");
    const REFUSED: &str = include_str!("../tests/fixtures/progress/refused/lbench-director.log.txt");

    fn prefix(log: &str, n: usize) -> String {
        log.lines().take(n).collect::<Vec<_>>().join("\n")
    }

    /// 0.1.5 fault: an Explosions only run (one scene) sat at 44 % for its whole measuring
    /// window: the Director holds its log lines while it measures, so nothing grew and the
    /// percent never moved. Inside the window it now follows the wall clock to the window's end.
    #[test]
    fn the_percent_moves_on_through_a_silent_measuring_window() {
        let log = "LBDIRECTOR 1\n2 START hook=000600 build=1794606036\n220 ARMED records=71 scenes=1 probe=1\n60277 HEARTBEAT\n68033 GO\n68049 SCENE 0 GATE\n70057 SCENE 0 TELEPORT\n76342 SCENE 0 SETTLE\n80295 HEARTBEAT\n86351 SCENE 0 MEASURE_OPEN\n";
        let s = Snap::parse(log);
        assert_eq!(s.stage, Stage::Measuring);
        let at = |ms: u64| Ctx { since_growth_ms: ms, ..Ctx::new() };
        let pct = |l: String| l.split_whitespace().find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<u32>().ok())).unwrap();
        let start = pct(plain_line(&s, &at(0)));
        let mid = pct(plain_line(&s, &at(30_000)));
        let end = pct(plain_line(&s, &at(60_000)));
        let past = pct(plain_line(&s, &at(600_000)));
        assert_eq!(start, 44, "the frozen value of the live run");
        assert!(start < mid && mid < end, "{start} {mid} {end}");
        assert_eq!(end, past, "never past the window's end");
        assert!(end < 100, "only Done is 100");
        assert_eq!(overlay_text(&s, &at(30_000)).1, mid, "the HUD strip says the same");
        // Outside a measuring window the extrapolation stays at most one heartbeat.
        let settle = Snap::parse(&log.replace("86351 SCENE 0 MEASURE_OPEN\n", ""));
        assert_eq!(pct(plain_line(&settle, &at(0))), pct(plain_line(&settle, &at(60_000))), "the plain line follows the log");
        assert_eq!(now_of(&settle, &at(60_000)), settle.last_ts + EXTRAPOLATE_MS);
    }

    fn overall_pct(f: &[String]) -> u32 {
        f[1].trim_end_matches('%').rsplit(' ').next().unwrap().parse().unwrap()
    }

    #[test]
    fn replay_real_run_walks_the_stages_in_order() {
        let mut seen: Vec<Stage> = Vec::new();
        let mut last_pct = 0;
        for n in 0..=OK.lines().count() {
            let s = Snap::parse(&prefix(OK, n));
            if seen.last() != Some(&s.stage) {
                seen.push(s.stage);
            }
            let f = render(&s, &Ctx::new());
            for l in &f {
                assert!(l.is_ascii() && l.len() < 80, "{l:?}");
            }
            assert!(overall_pct(&f) >= last_pct, "overall bar went back at line {n}");
            last_pct = overall_pct(&f);
        }
        use Stage::*;
        assert_eq!(seen, [StartingGame, LoadingWorld, WaitingForWorld, LoadingScene, MovingToScene, LoadingScene, Settling, Measuring, CleaningUp, LoadingScene, MovingToScene, LoadingScene, Settling, Measuring, CleaningUp, Done]);
    }

    #[test]
    fn frames_mid_run() {
        let at = OK.lines().position(|l| l.contains("SCENE 0 MEASURE_OPEN")).unwrap();
        let s = Snap::parse(&prefix(OK, at + 2)); // through the 190310 heartbeat
        let f = render(&s, &Ctx::new());
        assert_eq!(f[0], "mbench  launch 1/1  scene 1/2  elapsed 3:10  ETA ~3:01");
        assert_eq!(f[1], format!("overall [{}{}]  51%", "#".repeat(20), "-".repeat(20)));
        assert_eq!(f[2], "stage   Measuring  (3 s / 60 s)");
        assert_eq!(f[3], format!("        [##{}]   5%", "-".repeat(38)));
        assert_eq!(f[4], "last    stall 2166 ms (scene 1)");
    }

    #[test]
    fn last_frame_is_done() {
        let s = Snap::parse(OK);
        assert_eq!(s.stage, Stage::Done);
        let f = render(&s, &Ctx { elapsed_ms: Some(481_000), ..Ctx::new() });
        assert_eq!(f[0], "mbench  launch 1/1  scene 2/2  elapsed 8:01  ETA ~0:00");
        assert!(f[1].ends_with("100%"));
        assert_eq!(f[2], "stage   Done");
    }

    #[test]
    fn refusal_is_sticky_and_named() {
        let s = Snap::parse(REFUSED);
        assert_eq!(s.stage, Stage::Refused);
        let f = render(&s, &Ctx::new());
        assert_eq!(f[2], "stage   Refused");
        assert_eq!(f[4], "last    refused: THREAD_LOST");
    }

    #[test]
    fn unknown_lines_never_crash() {
        let junk = "LBDIRECTOR 1\n0 START hook=000600 build=1\n5 NEWWORD 1 2 3\nnot a line\n\u{1b}[31m 7 SCENE x y\n99999999999999999999 GO\n6 SCENE 0 GATE\n7 SCENE 0 FUTURE_STEP\n";
        let s = Snap::parse(junk);
        assert_eq!(s.stage, Stage::Working);
        assert_eq!(render(&s, &Ctx::new())[2], "stage   working...");
        for l in ["", "\n\n", "0", "1 SCENE", "1 STALL a b", "1 SKIP 0 lowercase", "1 ARMED"] {
            let _ = render(&Snap::parse(l), &Ctx::new());
        }
        // A bad code is shown as "?", never echoed.
        assert_eq!(Snap::parse("1 SKIP 0 bad<code>").last_event.as_deref(), Some("scene 1 skipped: ?"));
    }

    #[test]
    fn skip_and_stall_in_settle() {
        let log = "LBDIRECTOR 1\n0 START hook=000600 build=1\n1 ARMED records=4 scenes=3 probe=1\n2 GO\n3 SCENE 0 GATE\n4 SCENE 0 SETTLE\n9000 STALL 0 5000\n";
        let s = Snap::parse(log);
        assert_eq!(s.stage_ts, 9000, "settle restarts on a stall");
        let s = Snap::parse(&format!("{log}9001 SKIP 0 ANCHOR_UNREACHED\n9002 SCENE 1 GATE\n"));
        assert_eq!(s.last_event.as_deref(), Some("scene 1 skipped: ANCHOR_UNREACHED"));
        assert_eq!((s.scenes_done, s.scene), (1, Some(1)));
    }

    #[test]
    fn go_wait_follows_world_load() {
        let log = "LBDIRECTOR 1\n0 START hook=000600 build=1\n83 ARMED records=24 scenes=2 probe=1\n70000 HEARTBEAT\n";
        let s = Snap::parse(log);
        assert_eq!(s.stage, Stage::WaitingForWorld);
        assert_eq!(render(&s, &Ctx::new())[2], "stage   Waiting for world to settle  (9 s / 60 s)");
    }

    #[test]
    fn plain_mode_prints_changes_only() {
        let mut sink = Sink::new(false);
        let mut out = Vec::new();
        for n in 0..=OK.lines().count() {
            let f = sink.frame(&Snap::parse(&prefix(OK, n)), &Ctx::new());
            if !f.is_empty() {
                out.push(f);
            }
        }
        assert!(out.len() < 80 && out.len() > 10, "{}", out.len());
        assert!(out.iter().all(|l| l.ends_with('\n') && l.is_ascii() && !l.contains('\x1b')));
        assert!(out.last().unwrap().contains("Done 100%"), "{:?}", out.last());
    }

    #[test]
    fn tty_mode_rewrites_in_place() {
        let mut sink = Sink::new(true);
        let s = Snap::parse(&prefix(OK, 10));
        let first = sink.frame(&s, &Ctx::new());
        assert!(!first.contains("\x1b[5A") && first.matches('\n').count() == 5);
        let second = sink.frame(&s, &Ctx::new());
        assert!(second.starts_with("\x1b[5A\r\x1b[2K") && second.is_ascii());
    }

    #[test]
    fn extrapolation_is_capped() {
        let s = Snap::parse(&prefix(OK, 30));
        let a = render(&s, &Ctx { since_growth_ms: 3_000, ..Ctx::new() });
        let b = render(&s, &Ctx { since_growth_ms: 3_600_000, ..Ctx::new() });
        assert_ne!(a, b);
        assert_eq!(b, render(&s, &Ctx { since_growth_ms: EXTRAPOLATE_MS, ..Ctx::new() }));
    }

    /// F5: a console run records the strip text for `mbench overlay-burn`.
    #[test]
    fn live_writes_the_overlay_timeline_log() {
        let td = mbench_testkit::temp();
        let mut live = Live::new((1, 1), Some(4), false, false).with_timeline(td.path());
        live.update(prefix(OK, 8).as_bytes());
        live.finish(OK.as_bytes());
        let dir = td.path().join("overlay");
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let e = mbench_score::timeline::parse(&std::fs::read_to_string(files[0].path()).unwrap());
        assert!(e.len() >= 2 && e.first().is_some_and(|x| x.line.starts_with("Scene ")), "{e:?}");
        assert!(e.last().unwrap().line.is_empty(), "hidden at the end");
    }
}
