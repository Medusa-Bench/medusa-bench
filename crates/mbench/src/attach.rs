// SPDX-License-Identifier: GPL-3.0-or-later
//! Universal mode, slice U1: `mbench attach --pid <n>`.
//!
//! Measures a game process the user started themselves, with no plugin and no
//! runtime profile:
//!
//! 1. Target: the pid is opened once (query + synchronize access) and that
//!    handle is held for the whole run; the image path and creation time are
//!    read from it. The image is the exact (and only) image of the capture and
//!    the [`GameTarget`]. Exactly one process runs that image, and
//!    [`gamewin::pick`] finds one game window. Windows itself, Medusa Bench's
//!    own programs, PresentMon and other Windows sessions are refused.
//! 2. Ready: a countdown (`--ready-after`) or Enter in this console
//!    (`--ready-enter`; end of input is a refusal, never "ready"), then a
//!    fixed settle.
//! 3. Capture: the pinned PresentMon through the sweep's production capture
//!    ([`pmcap::capture_production`], no CSV kept), on a timeline the host
//!    stamps with its own QueryPerformanceCounter: K windows of L seconds back
//!    to back, cut with [`pmwin::cut`] (1 s edges trimmed). Before each window
//!    the held handle must not be signalled and the verified pid must still be
//!    the original; otherwise that window is excluded and the run ends.
//! 4. Result: `attach.json` (schema [`SCHEMA`]) plus `pm-windows.json`,
//!    `display.json`, `os-events.json` and `pdh.json` in a new run folder
//!    `<runs>\<date>\attach-<ms>` under the standard runs root, after the
//!    host-needle privacy self-test; and a printed summary.
//!
//! What this mode never does: start a process, take the foreground, send
//! input, take a screenshot, or write into any game folder. Window and focus
//! facts come only from `sample_game_window`, `foreground_owner` and the
//! read-only `gamewin::pick(facts_of)` target check. A window measured while
//! the game was not the foreground window is excluded (`FOCUS_LOST`). Content
//! is not controlled (the user chose where to stand), so an attach result
//! never has a full-mode comparability key and says so in plain words.
//!
//! Seams: [`Clock`] (host QPC, wall time, sleep) and [`Host`] (process,
//! window, focus and capture queries) are traits, so the timeline, the
//! per-window statistics and the record are tested with a fake clock and a
//! recorded PresentMon series, without PresentMon or a game.

use mbench_core::pmwin::{self, WindowSpec};
use mbench_core::privacy::Needles;
use mbench_score::display::{DisplayRecord, Sample, WindowDisplay};
use mbench_sweep::gamewin::{self, Pick, WinFacts};
use mbench_sweep::pmcap::{self, CaptureOut};
use mbench_sweep::spawn::GameTarget;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Schema id of `attach.json`.
pub const SCHEMA: &str = "mbench-attach/1";
/// The record file in the run folder.
pub const FILE: &str = "attach.json";
/// The run mode word.
pub const MODE: &str = "attach";
/// The run folder name prefix (`attach-<launch ms>`).
pub const DIR_PREFIX: &str = "attach-";
/// The content word: nothing about what was on screen is controlled.
pub const CONTENT: &str = "uncontrolled";
/// The plain notice printed and recorded with every attach result.
pub const NOTICE: &str = "Universal mode: content is not controlled (you chose where to stand and what was on screen). These results are not comparable with standard runs.";

pub const DEFAULT_READY_S: u32 = 10;
pub const DEFAULT_SETTLE_S: u32 = 5;
pub const DEFAULT_WINDOWS: u32 = 3;
pub const DEFAULT_WINDOW_S: u32 = 20;
pub const MIN_WINDOW_S: u32 = 5;
pub const MAX_WINDOW_S: u32 = 600;
pub const MAX_WINDOWS: u32 = 20;
pub const MAX_READY_S: u32 = 600;
pub const MAX_SETTLE_S: u32 = 120;
/// Capture seconds past the last window's close (PresentMon start-up latency
/// is absorbed by the settle; this covers the close edge).
pub const TAIL_S: u32 = 3;
/// The longest exe name kept in the record (characters).
pub const MAX_EXE_NAME: usize = 64;
/// The exe hash: files larger than this are not hashed.
pub const HASH_MAX_BYTES: u64 = 8 << 30;
/// The exe hash: give up after this long (the field is then null).
pub const HASH_MAX_S: u64 = 60;
/// How often the foreground owner is checked while a window is open (E6: the
/// host polls no faster than 1 Hz).
const FOCUS_POLL_MS: f64 = 1000.0;
/// Our own programs: never a target (lower case). The release ships the launcher as
/// `MedusaBench.exe` (0.1.1 one-program layout); a build folder has `mbench-launcher.exe`.
const OWN_EXES: [&str; 5] = ["mbench.exe", "mbench-launcher.exe", "medusabench.exe", "mbench-sleeper.exe", "mbench-fetch.exe"];

/// Stable codes: refusals (nothing measured, nothing written), run results,
/// and per-window exclusions. Each has one plain sentence in [`sentence`].
pub mod codes {
    pub const ARGS: &str = "ATTACH_ARGS";
    pub const PID_REFUSED: &str = "ATTACH_PID_REFUSED";
    pub const OTHER_SESSION: &str = "ATTACH_OTHER_SESSION";
    pub const NO_PROCESS: &str = "ATTACH_NO_PROCESS";
    pub const TARGET_AMBIGUOUS: &str = "ATTACH_TARGET_AMBIGUOUS";
    pub const NO_WINDOW: &str = "ATTACH_NO_WINDOW";
    pub const WINDOW_AMBIGUOUS: &str = "ATTACH_WINDOW_AMBIGUOUS";
    pub const WINDOW_QUERY_FAILED: &str = "ATTACH_WINDOW_QUERY_FAILED";
    /// The existing pre-run session code (same meaning, same launcher text).
    pub const SESSION_LOCKED: &str = crate::director_run::codes::SESSION_LOCKED;
    /// A benchmark run or a clean-up holds the run lock: nothing to capture with.
    pub const RUN_ACTIVE: &str = "ATTACH_RUN_ACTIVE";
    /// The existing PresentMon readiness code; the PM code is the detail.
    pub const PRESENTMON_UNAVAILABLE: &str = "PRESENTMON_UNAVAILABLE";
    pub const RESULTS_FOLDER: &str = "ATTACH_RESULTS_FOLDER";
    pub const READY_INPUT_UNAVAILABLE: &str = "ATTACH_READY_INPUT_UNAVAILABLE";
    pub const GAME_EXITED: &str = "ATTACH_GAME_EXITED";
    pub const PRIVACY_HIT: &str = "ATTACH_PRIVACY_HIT";
    pub const WRITE_FAILED: &str = "ATTACH_WRITE_FAILED";
    /// Run result: every window was excluded.
    pub const NO_VALID_WINDOW: &str = "ATTACH_NO_VALID_WINDOW";
    /// Run result and window exclusion: the game closed, or its pid no longer
    /// verifies, before a window; the run ended there.
    pub const TARGET_LOST: &str = "ATTACH_TARGET_LOST";
    /// Window exclusion: the same code and meaning as a full run's.
    pub const FOCUS_LOST: &str = mbench_score::display::FOCUS_LOST;
    pub const CAPTURE_SHORT: &str = "ATTACH_CAPTURE_SHORT";
    pub const CAPTURE_FAILED: &str = "ATTACH_CAPTURE_FAILED";
    /// A2: a no-frame capture (PM_CAPTURE_TOO_SHORT) with the screen on: the
    /// window lines use the capture line's too-few-frames wording.
    pub const FEW_FRAMES: &str = "ATTACH_TOO_FEW_FRAMES";
    pub const NO_FRAMES: &str = "ATTACH_NO_FRAMES";
    /// The screen is off: refused before the countdown, or the run result (and the
    /// window exclusion) when the capture saw no frames while the screen was off.
    pub const DISPLAY_OFF: &str = crate::director_run::codes::DISPLAY_OFF;
    /// 0.1.5: a Windows Remote Desktop session (the pack run's code and sentence): refused
    /// before the countdown, and named first when a capture saw no frames.
    pub const REMOTE_DESKTOP: &str = crate::director_run::codes::REMOTE_DESKTOP;
}

/// PresentMon's code for a capture in which the game presented no frames at all.
const PM_NO_FRAMES_CODE: &str = "PM_CAPTURE_TOO_SHORT";

/// The capture line for [`PM_NO_FRAMES_CODE`] while the screen is on.
pub const TOO_FEW_FRAMES: &str = "The game showed too few frames in the window. The usual reasons: the game window is minimised or covered, or the game is paused in a state that draws nothing.";

/// Every code, for the catalogue check.
#[cfg(test)]
pub const ALL_CODES: [&str; 26] = [
    codes::ARGS,
    codes::PID_REFUSED,
    codes::OTHER_SESSION,
    codes::NO_PROCESS,
    codes::TARGET_AMBIGUOUS,
    codes::NO_WINDOW,
    codes::WINDOW_AMBIGUOUS,
    codes::WINDOW_QUERY_FAILED,
    codes::SESSION_LOCKED,
    codes::RUN_ACTIVE,
    codes::PRESENTMON_UNAVAILABLE,
    codes::RESULTS_FOLDER,
    codes::READY_INPUT_UNAVAILABLE,
    codes::GAME_EXITED,
    codes::PRIVACY_HIT,
    codes::WRITE_FAILED,
    codes::NO_VALID_WINDOW,
    codes::TARGET_LOST,
    codes::FOCUS_LOST,
    codes::CAPTURE_SHORT,
    codes::CAPTURE_FAILED,
    codes::FEW_FRAMES,
    codes::NO_FRAMES,
    codes::DISPLAY_OFF,
    codes::REMOTE_DESKTOP,
    "OK",
];

/// One plain sentence per code.
pub fn sentence(code: &str) -> &'static str {
    match code {
        "OK" => "At least one window is valid.",
        codes::ARGS => "The options are out of range: windows 1 to 20 of 5 to 600 s, ready 0 to 600 s, settle 0 to 120 s, at most one hour in all.",
        codes::PID_REFUSED => "This process cannot be measured: it is part of Windows, Medusa Bench or PresentMon.",
        codes::OTHER_SESSION => "This process runs in another Windows session; only games in your own session can be measured.",
        codes::NO_PROCESS => "No running process with this id could be read. Start the game, then check the id in Task Manager.",
        codes::TARGET_AMBIGUOUS => "More than one process runs this same program, so mbench cannot tell which one to measure. Close the others and try again.",
        codes::NO_WINDOW => "This process shows no game window. Pick the process that shows the game.",
        codes::WINDOW_AMBIGUOUS => "This process has two game-sized windows of the same size, so mbench cannot tell which one is the game.",
        codes::WINDOW_QUERY_FAILED => "The windows of this process could not be read.",
        codes::SESSION_LOCKED => crate::director_run::SESSION_LOCKED_MESSAGE,
        codes::RUN_ACTIVE => "A benchmark run or a clean-up is in progress, so nothing was measured. Wait for it to end, then try again.",
        codes::PRESENTMON_UNAVAILABLE => "PresentMon is not ready on this PC; run `mbench pm check` to see why.",
        codes::RESULTS_FOLDER => "The results folder cannot be used (check the setup file); nothing was measured.",
        codes::READY_INPUT_UNAVAILABLE => "There is no console input to wait for (it is closed or unreadable); use --ready-after instead.",
        codes::GAME_EXITED => "The game closed or changed before measuring started.",
        codes::PRIVACY_HIT => "The result holds this PC's user or host name, so nothing was written.",
        codes::WRITE_FAILED => "The run folder could not be written; the numbers are printed only.",
        codes::NO_VALID_WINDOW => "No window was valid, so there is no result.",
        codes::TARGET_LOST => "The game closed, or another copy of it started, during measuring; the run ended early.",
        codes::FOCUS_LOST => "The game was not the foreground window during this window.",
        codes::CAPTURE_SHORT => "The capture does not cover this whole window.",
        codes::CAPTURE_FAILED => "The PresentMon capture failed, so this window has no frames.",
        // A2: word for word TOO_FEW_FRAMES (a test pins it; the catalogue reads this literal).
        codes::FEW_FRAMES => "The game showed too few frames in the window. The usual reasons: the game window is minimised or covered, or the game is paused in a state that draws nothing.",
        codes::NO_FRAMES => "No frames were seen in this window.",
        codes::DISPLAY_OFF => crate::director_run::DISPLAY_OFF_MESSAGE,
        codes::REMOTE_DESKTOP => crate::director_run::REMOTE_DESKTOP_MESSAGE,
        _ => "Unknown code.",
    }
}

/// A refusal: a code and, for PresentMon or setup, a short detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: Option<String>,
}

impl Refusal {
    fn new(code: &'static str) -> Refusal {
        Refusal { code, detail: None }
    }

    fn with(code: &'static str, detail: impl Into<String>) -> Refusal {
        Refusal { code, detail: Some(detail.into()) }
    }

    /// `CODE: sentence (detail)`.
    pub fn line(&self) -> String {
        match &self.detail {
            Some(d) => format!("{}: {} ({d})", self.code, sentence(self.code)),
            None => format!("{}: {}", self.code, sentence(self.code)),
        }
    }
}

/// How ready was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Countdown(u32),
    Enter,
}

impl Ready {
    pub fn kind(self) -> &'static str {
        match self {
            Ready::Countdown(_) => "countdown",
            Ready::Enter => "enter",
        }
    }
}

/// The verb's options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    pub pid: u32,
    pub ready: Ready,
    pub settle_s: u32,
    pub windows: u32,
    pub window_s: u32,
}

impl Args {
    /// The capture length: settle + K windows + tail.
    pub fn capture_seconds(&self) -> u32 {
        self.settle_s + self.windows * self.window_s + TAIL_S
    }

    pub fn check(&self) -> Result<(), Refusal> {
        let ready_ok = match self.ready {
            Ready::Countdown(s) => s <= MAX_READY_S,
            Ready::Enter => true,
        };
        let ok = ready_ok
            && self.settle_s <= MAX_SETTLE_S
            && (1..=MAX_WINDOWS).contains(&self.windows)
            && (MIN_WINDOW_S..=MAX_WINDOW_S).contains(&self.window_s)
            && self.capture_seconds() <= pmcap::MAX_SECONDS;
        if ok {
            Ok(())
        } else {
            Err(Refusal::new(codes::ARGS))
        }
    }
}

/// The time seam: host QPC in ms (the same clock PresentMon's `--qpc_time`
/// stamps use), wall time and sleep.
pub trait Clock {
    fn qpc_ms(&self) -> f64;
    fn wall_ms(&self) -> u64;
    fn sleep_ms(&self, ms: f64);
}

/// A running capture: `stop` ends it early (frames so far are kept); `join`
/// returns its result.
pub struct Running {
    pub stop: Arc<AtomicBool>,
    pub join: Box<dyn FnOnce() -> CaptureOut + Send>,
}

/// The process, window, focus and capture seam. Every method only reads or
/// observes, except `start_capture` (PresentMon through the pinned path) and
/// `say` (one progress line on stderr).
pub trait Host {
    fn session_ok(&self) -> bool;
    /// The console display is reported off (`Unknown` is not off: fail open).
    fn display_off(&self) -> bool;
    /// 0.1.5: a Windows Remote Desktop session (the console screen then also reads off).
    fn remote_session(&self) -> bool;
    fn own_pid(&self) -> u32;
    /// Folders of our own install (the program's folder and its app root).
    fn own_install(&self) -> Vec<PathBuf>;
    /// The Windows folder: programs under it are part of Windows, never a game.
    fn windows_dir(&self) -> Option<PathBuf>;
    /// A benchmark run or a clean-up holds a run lock (read-only probe).
    fn run_active(&self) -> bool;
    /// The Windows session of `pid`, `None` when it cannot be read.
    fn session_of(&self, pid: u32) -> Option<u32>;
    /// Open `pid` once with query + synchronize access and hold the handle for
    /// the run; `(image path, creation time)` read from that handle.
    fn bind(&self, pid: u32) -> Option<(String, u64)>;
    /// The held handle is not signalled (the process still runs).
    fn bound_alive(&self) -> bool;
    /// The pids running the target's exact image (`None` when the snapshot failed).
    fn pids_of(&self, target: &GameTarget) -> Option<Vec<u32>>;
    /// Exactly one pid runs the target's exact image (fail closed).
    fn verified_pid(&self, target: &GameTarget) -> Option<u32>;
    /// The target check only: the pid's top-level window facts (read-only).
    fn windows_of(&self, pid: u32) -> Option<Vec<WinFacts>>;
    /// A window sample (production: `display_watch::sample_game_window`).
    fn sample(&self, target: &GameTarget, pid: u32) -> Sample;
    /// The foreground window's owner `(pid, image name)`, `None` with no foreground window.
    fn foreground(&self) -> Option<(u32, String)>;
    /// PresentMon readiness (read-only); a PM code on failure.
    fn pm_ready(&self) -> Result<(), &'static str>;
    /// SHA-256 hex and size of the exe file on disk (read-only, capped).
    fn hash_exe(&self, image: &Path) -> Option<(String, u64)>;
    /// Wait for Enter in the console: `true` only for a line read; end of
    /// input or a read error is `false`.
    fn wait_enter(&self) -> bool;
    fn start_capture(&self, pid: u32, target: &GameTarget, seconds: u32, launch_id: &str) -> Running;
    /// A measuring window opened (`true`) or closed (`false`).
    fn measuring(&self, on: bool);
    fn say(&self, line: &str);
}

/// The checked target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub pid: u32,
    pub image: PathBuf,
    /// The sanitised, length-capped exe file name (the only target fact recorded).
    pub exe_name: String,
    /// The process creation time read from the held handle (private; not recorded).
    pub created: u64,
}

impl Target {
    /// The run's process target: exactly this image, nothing else (no exe
    /// names, and an empty root that matches no path).
    pub fn game_target(&self) -> GameTarget {
        GameTarget { root: PathBuf::new(), exe_names: Vec::new(), exact_images: vec![self.image.clone()] }
    }
}

/// The exe file name as recorded: ASCII letters, digits and `._-+() `, any
/// other character `_`, at most [`MAX_EXE_NAME`] characters.
pub fn sanitize_exe_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-+() ".contains(c) { c } else { '_' }).take(MAX_EXE_NAME).collect()
}

fn is_under(p: &Path, root: &Path) -> bool {
    mbench_sweep::paths::is_under_or_eq(&p.to_string_lossy(), &root.to_string_lossy())
}

/// Arguments, session, process and window checks. Opens (and holds) the
/// pid's handle; otherwise reads only.
pub fn check_target(args: &Args, host: &dyn Host) -> Result<Target, Refusal> {
    args.check()?;
    if args.pid == 0 || args.pid == 4 || args.pid == host.own_pid() {
        return Err(Refusal::with(codes::PID_REFUSED, "system or self"));
    }
    if !host.session_ok() {
        return Err(Refusal::new(codes::SESSION_LOCKED));
    }
    // The capture takes the saves lock; when a run holds it there is nothing to
    // measure with, so refuse now instead of after the ready time and windows.
    if host.run_active() {
        return Err(Refusal::new(codes::RUN_ACTIVE));
    }
    let (image, created) = host.bind(args.pid).ok_or(Refusal::new(codes::NO_PROCESS))?;
    let image = PathBuf::from(image);
    let name = image.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).ok_or(Refusal::new(codes::NO_PROCESS))?;
    let lower = name.to_ascii_lowercase();
    if OWN_EXES.contains(&lower.as_str()) || lower.starts_with("presentmon") || host.own_install().iter().any(|d| is_under(&image, d)) {
        return Err(Refusal::with(codes::PID_REFUSED, "a Medusa Bench or PresentMon program"));
    }
    if host.windows_dir().is_some_and(|d| is_under(&image, &d)) {
        return Err(Refusal::with(codes::PID_REFUSED, "a Windows program"));
    }
    match (host.session_of(args.pid), host.session_of(host.own_pid())) {
        (Some(a), Some(b)) if a == b => {}
        _ => return Err(Refusal::new(codes::OTHER_SESSION)),
    }
    let t = Target { pid: args.pid, image, exe_name: sanitize_exe_name(&name), created };
    match host.pids_of(&t.game_target()) {
        Some(v) if v == [args.pid] => {}
        Some(v) if v.len() > 1 && v.contains(&args.pid) => return Err(Refusal::new(codes::TARGET_AMBIGUOUS)),
        _ => return Err(Refusal::new(codes::NO_PROCESS)),
    }
    match gamewin::pick(host.windows_of(args.pid).as_deref()) {
        Pick::One(_) => {}
        Pick::None => return Err(Refusal::new(codes::NO_WINDOW)),
        Pick::Many => return Err(Refusal::new(codes::WINDOW_AMBIGUOUS)),
        Pick::Failed => return Err(Refusal::new(codes::WINDOW_QUERY_FAILED)),
    }
    Ok(t)
}

/// The run folder's parent: the standard runs root (from the setup file),
/// which must pass the existing write-target guard (`guard::check_target`
/// against the protected roots) and must not be at or inside the game's
/// folder. Nothing is derived from the target's path.
pub fn runs_root_for(cfg: Result<PathBuf, String>, roots: &[PathBuf], target: &Target) -> Result<PathBuf, Refusal> {
    let runs = cfg.map_err(|d| Refusal::with(codes::RESULTS_FOLDER, d))?;
    if mbench_detect::guard::check_target(&runs, roots).is_err() {
        return Err(Refusal::with(codes::RESULTS_FOLDER, "the results folder is in a protected place"));
    }
    if target.image.parent().is_some_and(|g| is_under(&runs, g)) {
        return Err(Refusal::with(codes::RESULTS_FOLDER, "the results folder is inside the game folder"));
    }
    Ok(runs)
}

/// The frame-time numbers of one valid window (rendered basis: base frames,
/// no generated frames).
#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub frames: u64,
    pub fps_avg: f64,
    pub fps_median: f64,
    pub low1_fps: f64,
    pub low01_fps: f64,
    pub longest_ms: f64,
    pub hitch_50: u64,
    /// Displayed average fps (with generated frames), when PresentMon saw displayed frames.
    pub displayed_fps_avg: Option<f64>,
}

/// One measured window.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowOut {
    /// 1-based.
    pub index: u32,
    /// Host QPC ms at open and close (private: never written; uptime).
    pub qpc_open_ms: f64,
    pub qpc_close_ms: f64,
    /// Open, seconds after ready.
    pub start_s: f64,
    pub length_s: f64,
    pub at_open: Sample,
    pub focus_lost: bool,
    /// Set when the target was lost before or during this window (excluded; the run ended).
    pub target_lost: bool,
    /// `Ok` with numbers, or the exclusion code.
    pub result: Result<Stats, &'static str>,
}

/// Everything one attach run measured.
#[derive(Debug, Clone)]
pub struct Measured {
    pub target: Target,
    pub ready: Ready,
    pub args: Args,
    pub launch_ms: u64,
    pub end_ms: u64,
    /// SHA-256 and size of the exe file on disk at attach time.
    pub exe_file_hash: Option<(String, u64)>,
    pub capture_code: &'static str,
    pub capture_flags: Value,
    pub pm_version: Option<String>,
    pub windows: Vec<WindowOut>,
    /// The raw PresentMon cut of every measured window (numbers only), when the capture was valid.
    pub pm: Option<pmwin::Report>,
    /// F7: why the capture gave no statistics for a window (or none at all),
    /// with the capture counts and coverage, as `pack run` keeps it (pm-diag.json).
    pub pm_diag: Option<mbench_presentmon::capture::CaptureDiag>,
    pub display: DisplayRecord,
    /// The capture saw no frames while the game ran, and on the recheck the screen
    /// was off ([`codes::DISPLAY_OFF`]) or Windows was locked ([`codes::SESSION_LOCKED`]).
    pub screen_reason: Option<&'static str>,
}

impl Measured {
    pub fn valid(&self) -> usize {
        self.windows.iter().filter(|w| w.result.is_ok()).count()
    }

    /// The run's result code: the screen reason, `OK`, [`codes::TARGET_LOST`],
    /// [`codes::FOCUS_LOST`] (no valid window, but frames were captured in a
    /// window excluded for lost focus) or [`codes::NO_VALID_WINDOW`].
    pub fn result_code(&self) -> &'static str {
        if let Some(c) = self.screen_reason {
            c
        } else if self.windows.iter().any(|w| w.target_lost) {
            codes::TARGET_LOST
        } else if self.valid() > 0 {
            "OK"
        } else if self.focus_lost_with_frames() {
            codes::FOCUS_LOST
        } else {
            codes::NO_VALID_WINDOW
        }
    }

    /// The frames the capture holds for window `index` when it was excluded for
    /// lost focus (`None`: another result, or no frames in the cut).
    pub fn focus_lost_frames(&self, index: u32) -> Option<u64> {
        let w = self.windows.iter().find(|w| w.index == index)?;
        if w.result != Err(codes::FOCUS_LOST) {
            return None;
        }
        let r = self.pm.as_ref()?.windows.iter().find(|x| x.scene == index)?;
        r.rendered.as_ref().map(|b| b.frames).filter(|&n| n > 0)
    }

    /// At least one window was excluded for lost focus although frames were captured in it.
    pub fn focus_lost_with_frames(&self) -> bool {
        self.windows.iter().any(|w| self.focus_lost_frames(w.index).is_some())
    }

    /// The plain sentence of [`Measured::result_code`].
    pub fn result_message(&self) -> &'static str {
        match self.result_code() {
            codes::FOCUS_LOST => FOCUS_LOST_CAPTURED,
            c => sentence(c),
        }
    }
}

/// One focus check: `true` when the game owns the foreground window. Only
/// the yes/no is kept (nothing about the other program).
fn focused(host: &dyn Host, pid: u32) -> bool {
    matches!(host.foreground(), Some((p, _)) if p == pid)
}

fn stats_of(w: &pmwin::WindowResult) -> Result<Stats, &'static str> {
    match w.status {
        pmwin::OK => {}
        pmwin::NO_FRAMES => return Err(codes::NO_FRAMES),
        _ => return Err(codes::CAPTURE_SHORT),
    }
    let b = w.rendered.as_ref().ok_or(codes::NO_FRAMES)?;
    Ok(Stats {
        frames: b.frames,
        fps_avg: b.avg_fps,
        fps_median: 1000.0 / b.p50_ms,
        low1_fps: b.low1_fps,
        low01_fps: b.low01_fps,
        longest_ms: b.longest_ms,
        hitch_50: b.hitch_50,
        displayed_fps_avg: w.displayed.as_ref().map(|d| d.avg_fps),
    })
}

/// Cut `cap` to the stamped windows and decide each window: target lost,
/// then focus lost, then the capture, then the cut's own status.
pub fn decide_windows(stamped: &mut [WindowOut], cap: &CaptureOut) -> Option<pmwin::Report> {
    let specs = specs_of(stamped);
    let report = match (&cap.series, cap.code) {
        (Some(s), "OK") if !specs.is_empty() => pmwin::cut(s, &specs).ok(),
        _ => None,
    };
    for w in stamped.iter_mut() {
        w.result = if w.target_lost {
            Err(codes::TARGET_LOST)
        } else if w.focus_lost {
            Err(codes::FOCUS_LOST)
        } else {
            match &report {
                None if cap.code != "OK" || cap.series.is_none() => Err(codes::CAPTURE_FAILED),
                None => Err(codes::CAPTURE_SHORT),
                Some(r) => r.windows.iter().find(|x| x.scene == w.index).map_or(Err(codes::CAPTURE_SHORT), stats_of),
            }
        };
    }
    report
}

/// The cut windows of the stamped ones (a lost target's window is not cut).
fn specs_of(stamped: &[WindowOut]) -> Vec<WindowSpec> {
    stamped.iter().filter(|w| !w.target_lost).map(|w| WindowSpec { scene: w.index, qpc0_ms: Some(w.qpc_open_ms.floor() as u64), qpc_ms: (w.qpc_close_ms - w.qpc_open_ms.floor()).max(0.0) as u64 }).collect()
}

/// F7: the pm-diag of an attach capture, by the same rules as `pack run`: a
/// failed capture (CAPTURE_FAILED / CAPTURE_NO_SERIES), a failed cut
/// (CUT_FAILED), or the first window without statistics (uncovered, no QPC,
/// no frames), each with the capture counts and, after a cut, its coverage.
pub fn pm_diag_of(stamped: &[WindowOut], cap: &CaptureOut, report: Option<&pmwin::Report>) -> Option<mbench_presentmon::capture::CaptureDiag> {
    let mut d = cap.diag.clone().unwrap_or_default();
    let Some(series) = cap.series.as_ref().filter(|_| cap.code == "OK") else {
        if d.reason.is_empty() {
            d.reason = if cap.code == "OK" { "CAPTURE_NO_SERIES" } else { "CAPTURE_FAILED" }.to_string();
        }
        return Some(d);
    };
    d.chains = series.chains.clone();
    let specs = specs_of(stamped);
    let Some(r) = report else {
        d.reason = "CUT_FAILED".to_string();
        return (!specs.is_empty()).then_some(d);
    };
    let bad = [pmwin::UNCOVERED, pmwin::NO_QPC, pmwin::NO_FRAMES].into_iter().find(|s| r.windows.iter().any(|w| w.status == *s))?;
    d.cut = pmwin::coverage(series, &specs, r);
    d.reason = bad.to_string();
    Some(d)
}

/// Wait for ready: a countdown on the clock, or Enter in the console.
fn wait_ready(args: &Args, host: &dyn Host, clock: &dyn Clock) -> Result<(), Refusal> {
    match args.ready {
        Ready::Countdown(s) => {
            host.say(&format!("Switch to the game and stand where you want to measure. Measuring starts in {s} s."));
            for left in (1..=s).rev() {
                if left != s && (left % 5 == 0 || left <= 3) {
                    host.say(&format!("{left} ..."));
                }
                clock.sleep_ms(1000.0);
            }
            Ok(())
        }
        Ready::Enter => {
            host.say(&format!("Stand where you want to measure, then press Enter here and switch back to the game within {} s.", args.settle_s));
            if host.wait_enter() {
                Ok(())
            } else {
                Err(Refusal::new(codes::READY_INPUT_UNAVAILABLE))
            }
        }
    }
}

/// The held process still runs and is still the one verified pid of its image.
fn still_bound(host: &dyn Host, target: &Target, gt: &GameTarget) -> bool {
    host.bound_alive() && host.verified_pid(gt) == Some(target.pid)
}

/// Ready, settle, K stamped windows, cut. Refuses (and measures nothing)
/// when PresentMon is not ready, the console has no input, or the game
/// changed before the capture.
pub fn measure(args: &Args, target: &Target, host: &dyn Host, clock: &dyn Clock) -> Result<Measured, Refusal> {
    host.pm_ready().map_err(|c| Refusal::with(codes::PRESENTMON_UNAVAILABLE, c))?;
    // 0.1.5: Remote Desktop first, with its own sentence (as the pack run does): under RDP
    // the console screen also reads off, which said "The screen is off".
    if host.remote_session() {
        return Err(Refusal::new(codes::REMOTE_DESKTOP));
    }
    // A screen that is off shows no frames, so PresentMon would see none.
    if host.display_off() {
        return Err(Refusal::new(codes::DISPLAY_OFF));
    }
    let exe_file_hash = host.hash_exe(&target.image);
    wait_ready(args, host, clock)?;
    let gt = target.game_target();
    if !still_bound(host, target, &gt) {
        return Err(Refusal::new(codes::GAME_EXITED));
    }
    let launch_ms = clock.wall_ms();
    let t_ready = clock.qpc_ms();
    let mut display = DisplayRecord::new();
    display.at_go = Some(host.sample(&gt, target.pid));
    let running = host.start_capture(target.pid, &gt, args.capture_seconds(), &format!("{DIR_PREFIX}{launch_ms}"));
    let plural = if args.windows == 1 { "window" } else { "windows" };
    host.say(&format!("Settling {} s, then {} {plural} of {} s. Keep the game in front.", args.settle_s, args.windows, args.window_s));
    clock.sleep_ms(f64::from(args.settle_s) * 1000.0);
    let mut stamped = Vec::new();
    for index in 1..=args.windows {
        let open = clock.qpc_ms();
        if !still_bound(host, target, &gt) {
            stamped.push(WindowOut { index, qpc_open_ms: open, qpc_close_ms: open, start_s: (open - t_ready) / 1000.0, length_s: 0.0, at_open: Sample::unknown(), focus_lost: false, target_lost: true, result: Err(codes::TARGET_LOST) });
            running.stop.store(true, Ordering::SeqCst);
            host.say(&format!("{}: {}", codes::TARGET_LOST, sentence(codes::TARGET_LOST)));
            break;
        }
        let end = open + f64::from(args.window_s) * 1000.0;
        host.measuring(true);
        host.say(&format!("Window {index} of {} ({} s).", args.windows, args.window_s));
        let at_open = host.sample(&gt, target.pid);
        let mut focus_lost = !focused(host, target.pid);
        loop {
            let now = clock.qpc_ms();
            if now >= end {
                break;
            }
            clock.sleep_ms((end - now).min(FOCUS_POLL_MS));
            focus_lost |= !focused(host, target.pid);
        }
        let close = clock.qpc_ms();
        host.measuring(false);
        // The target must still be bound at close too: a window during which
        // the game exited or a second copy appeared is excluded and ends the run.
        let lost = !still_bound(host, target, &gt);
        stamped.push(WindowOut { index, qpc_open_ms: open, qpc_close_ms: close, start_s: (open - t_ready) / 1000.0, length_s: (close - open) / 1000.0, at_open, focus_lost, target_lost: lost, result: Err(codes::CAPTURE_SHORT) });
        if lost {
            running.stop.store(true, Ordering::SeqCst);
            host.say(&format!("{}: {}", codes::TARGET_LOST, sentence(codes::TARGET_LOST)));
            break;
        }
    }
    host.say("Measuring done; reading the capture.");
    let cap = (running.join)();
    let pm = decide_windows(&mut stamped, &cap);
    // No frames at all while the game still ran: read the screen and the session
    // again; a screen that is off or a locked Windows is the reason (instead of the
    // generic capture failure).
    let screen_reason = if cap.code == PM_NO_FRAMES_CODE && host.bound_alive() {
        if host.remote_session() {
            Some(codes::REMOTE_DESKTOP)
        } else if host.display_off() {
            Some(codes::DISPLAY_OFF)
        } else if !host.session_ok() {
            Some(codes::SESSION_LOCKED)
        } else {
            None
        }
    } else {
        None
    };
    // A2: with the screen on, a no-frame capture's windows say too few frames (as the capture line does).
    let window_reason = screen_reason.or((cap.code == PM_NO_FRAMES_CODE).then_some(codes::FEW_FRAMES));
    if let Some(c) = window_reason {
        for w in stamped.iter_mut().filter(|w| w.result == Err(codes::CAPTURE_FAILED)) {
            w.result = Err(c);
        }
    }
    let pm_diag = pm_diag_of(&stamped, &cap, pm.as_ref());
    display.windows = stamped.iter().filter(|w| !w.target_lost).map(|w| WindowDisplay { scene: w.index, at_open: w.at_open.clone(), focus_lost: w.focus_lost }).collect();
    let capture_flags = cap.summary.as_ref().and_then(|s| serde_json::to_value(&s.flags).ok()).unwrap_or(Value::Array(Vec::new()));
    let pm_version = cap.summary.as_ref().map(|s| s.pm_version.as_str().to_string());
    Ok(Measured { target: target.clone(), ready: args.ready, args: *args, launch_ms, end_ms: clock.wall_ms(), exe_file_hash, capture_code: cap.code, capture_flags, pm_version, windows: stamped, pm, pm_diag, display, screen_reason })
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.retain(|x| x.is_finite());
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// The combined line: medians of the valid windows' numbers, the longest frame of all.
pub fn combined(windows: &[WindowOut]) -> Option<Stats> {
    let ok: Vec<&Stats> = windows.iter().filter_map(|w| w.result.as_ref().ok()).collect();
    if ok.is_empty() {
        return None;
    }
    let m = |f: fn(&Stats) -> f64| median(ok.iter().map(|s| f(s)).collect()).unwrap_or(f64::NAN);
    Some(Stats {
        frames: ok.iter().map(|s| s.frames).sum(),
        fps_avg: m(|s| s.fps_avg),
        fps_median: m(|s| s.fps_median),
        low1_fps: m(|s| s.low1_fps),
        low01_fps: m(|s| s.low01_fps),
        longest_ms: ok.iter().map(|s| s.longest_ms).fold(0.0, f64::max),
        hitch_50: ok.iter().map(|s| s.hitch_50).sum(),
        displayed_fps_avg: median(ok.iter().filter_map(|s| s.displayed_fps_avg).collect()),
    })
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn stats_json(s: &Stats) -> Value {
    json!({
        "frames": s.frames,
        "fps_avg": r2(s.fps_avg),
        "fps_median": r2(s.fps_median),
        "low1_fps": r2(s.low1_fps),
        "low01_fps": r2(s.low01_fps),
        "longest_ms": r2(s.longest_ms),
        "hitch_50": s.hitch_50,
        "displayed_fps_avg": s.displayed_fps_avg.map(r2),
    })
}

/// The plain line when windows were excluded for lost focus although the
/// capture has frames in them (the summary, `focus_note` and, with no valid
/// window, the result message of [`codes::FOCUS_LOST`]).
pub const FOCUS_LOST_CAPTURED: &str = "Frames were captured, but the game window was not in front during the measurement. Click the game window, do not touch other windows, and attach again.";

/// The top-level keys `attach.json` may hold (security review allowlist,
/// plus the result and comparability fields the plan requires).
pub const RECORD_KEYS: [&str; 19] = [
    "schema",
    "mode",
    "content",
    "comparable_with_standard_runs",
    "comparability_key",
    "notice",
    "result",
    "result_message",
    "target",
    "ready",
    "settle_s",
    "window_s",
    "windows_planned",
    "windows_valid",
    "windows",
    "exclusions",
    "focus_note",
    "combined",
    "tools",
];

/// `attach.json`. Holds only [`RECORD_KEYS`]: no path, window title,
/// command line, user or host name, other process, or absolute QPC time;
/// `comparability_key` is always null. The capture's own code is in `tools`.
pub fn record(m: &Measured) -> Value {
    let ready = match m.ready {
        Ready::Countdown(s) => json!({ "kind": m.ready.kind(), "seconds": s }),
        Ready::Enter => json!({ "kind": m.ready.kind() }),
    };
    let windows: Vec<Value> = m
        .windows
        .iter()
        .map(|w| {
            let mut v = json!({
                "index": w.index,
                "start_s": r2(w.start_s),
                "length_s": r2(w.length_s),
                "status": if w.result.is_ok() { "valid" } else { "excluded" },
                "excluded": w.result.as_ref().err(),
                "at_open": w.at_open.label(),
            });
            if let Ok(s) = &w.result {
                v["stats"] = stats_json(s);
            }
            // Excluded for lost focus: the frames the capture still holds (a count only).
            if let Some(n) = m.focus_lost_frames(w.index) {
                v["frames"] = json!(n);
            }
            v
        })
        .collect();
    let exclusions: Vec<Value> = m.windows.iter().filter_map(|w| w.result.as_ref().err().map(|c| json!({ "window": w.index, "code": c, "message": sentence(c) }))).collect();
    let result = m.result_code();
    json!({
        "schema": SCHEMA,
        "mode": MODE,
        "content": CONTENT,
        "comparable_with_standard_runs": false,
        "comparability_key": null,
        "notice": NOTICE,
        "result": result,
        "result_message": m.result_message(),
        "target": {
            "exe_name": m.target.exe_name,
            "exe_file_on_disk_at_attach": m.exe_file_hash.as_ref().map(|(sha, size)| json!({ "sha256": sha, "size": size })),
        },
        "ready": ready,
        "settle_s": m.args.settle_s,
        "window_s": m.args.window_s,
        "windows_planned": m.args.windows,
        "windows_valid": m.valid(),
        "windows": windows,
        "exclusions": exclusions,
        "focus_note": m.focus_lost_with_frames().then_some(FOCUS_LOST_CAPTURED),
        "combined": combined(&m.windows).map(|s| stats_json(&s)),
        "tools": {
            "mbench": env!("CARGO_PKG_VERSION"),
            "presentmon": m.pm_version.clone().unwrap_or_else(|| mbench_presentmon::pin::PM_VERSION.to_string()),
            "capture_code": m.capture_code,
            "capture_flags": m.capture_flags,
            "low_method": pmwin::LOW_METHOD,
            "frame_basis": "rendered",
        },
    })
}

fn fps(v: f64) -> String {
    format!("{v:.1} fps")
}

/// The printed summary: the notice, one line per window, one combined line.
pub fn summary_text(m: &Measured) -> String {
    let mut o = format!("{NOTICE}\n");
    o.push_str(&format!("target: {} (ready: {})\n", m.target.exe_name, m.ready.kind()));
    if let Some(c) = m.screen_reason {
        o.push_str(&format!("capture: {} ({c}: {})\n", m.capture_code, sentence(c)));
    } else if m.capture_code == PM_NO_FRAMES_CODE {
        o.push_str(&format!("capture: {} ({TOO_FEW_FRAMES})\n", m.capture_code));
    } else if m.capture_code != "OK" {
        o.push_str(&format!("capture: {} ({})\n", m.capture_code, sentence(codes::CAPTURE_FAILED)));
    }
    for w in &m.windows {
        match &w.result {
            Ok(s) => o.push_str(&format!(
                "window {}: {} frames, median {}, 1% low {}, 0.1% low {}, longest frame {:.1} ms\n",
                w.index,
                s.frames,
                fps(s.fps_median),
                fps(s.low1_fps),
                fps(s.low01_fps),
                s.longest_ms
            )),
            Err(c) => match m.focus_lost_frames(w.index) {
                Some(n) => o.push_str(&format!("window {}: excluded, {c}: {} ({n} frames captured)\n", w.index, sentence(c))),
                None => o.push_str(&format!("window {}: excluded, {c}: {}\n", w.index, sentence(c))),
            },
        }
    }
    match combined(&m.windows) {
        Some(s) => o.push_str(&format!(
            "combined ({} of {} windows): median {}, 1% low {}, 0.1% low {}, longest frame {:.1} ms\n",
            m.valid(),
            m.args.windows,
            fps(s.fps_median),
            fps(s.low1_fps),
            fps(s.low01_fps),
            s.longest_ms
        )),
        None => o.push_str(&format!("combined: none. {}: {}\n", codes::NO_VALID_WINDOW, sentence(codes::NO_VALID_WINDOW))),
    }
    if [codes::TARGET_LOST, codes::DISPLAY_OFF, codes::REMOTE_DESKTOP, codes::SESSION_LOCKED, codes::FOCUS_LOST].contains(&m.result_code()) {
        o.push_str(&format!("result: {}: {}\n", m.result_code(), m.result_message()));
    } else if m.focus_lost_with_frames() {
        o.push_str(&format!("note: {FOCUS_LOST_CAPTURED}\n"));
    }
    o
}

/// The run folder's date name: the local date of `ms` (`offset_min` east of UTC).
pub fn date_name(ms: u64, offset_min: i32) -> String {
    let local = ms.saturating_add_signed(i64::from(offset_min) * 60_000);
    mbench_detect::osevents::iso_utc(local)[..10].to_string()
}

/// Extra records written beside `attach.json` (each optional).
#[derive(Debug, Default)]
pub struct Extras {
    pub os_events: Option<String>,
    pub pdh: Option<String>,
}

/// Write the run folder `<runs_root>\<date>\attach-<launch ms>` (new; a
/// folder that already exists is refused) through `mbench_detect::out`.
/// Every file is privacy-checked against `needles` first; one hit writes
/// nothing. Returns the folder and the file names written.
pub fn write_run(runs_root: &Path, date: &str, m: &Measured, extras: &Extras, needles: &Needles) -> Result<(PathBuf, Vec<&'static str>), Refusal> {
    use mbench_detect::out;
    let rec = record(m);
    if rec.as_object().is_none_or(|o| o.keys().any(|k| !RECORD_KEYS.contains(&k.as_str()))) {
        return Err(Refusal::with(codes::PRIVACY_HIT, "a field outside the allowlist"));
    }
    let mut files: Vec<(&'static str, String)> = vec![(FILE, serde_json::to_string_pretty(&rec).expect("serialize") + "\n")];
    if let Some(r) = &m.pm {
        files.push((mbench_score::pm::FILE, serde_json::to_string_pretty(r).expect("serialize") + "\n"));
    }
    // F7: a window without statistics (or no capture) keeps its reason, as `pack run` does.
    if let Some(d) = &m.pm_diag {
        files.push((crate::director_run::PM_DIAG_FILE, d.to_json()));
    }
    files.push((mbench_score::display::FILE, m.display.to_json()));
    if let Some(t) = &extras.os_events {
        files.push((mbench_detect::osevents::FILE, t.clone()));
    }
    if let Some(t) = &extras.pdh {
        files.push((mbench_presentmon::pdh::FILE, t.clone()));
    }
    if files.iter().any(|(_, t)| !needles.self_test(t.as_bytes()).is_empty()) {
        return Err(Refusal::new(codes::PRIVACY_HIT));
    }
    let fail = |d: &str| Refusal::with(codes::WRITE_FAILED, d);
    if !mbench_detect::fsread::is_plain_dir(runs_root) {
        mbench_setup::ensure_runs_dir(runs_root).map_err(|_| fail("the runs folder could not be made"))?;
    }
    let day = out::ensure_dir_in(runs_root, date).map_err(|_| fail("the date folder could not be made"))?;
    let name = format!("{DIR_PREFIX}{}", m.launch_ms);
    if mbench_detect::fsread::meta(&day.join(&name)).is_some() {
        return Err(fail("the run folder already exists"));
    }
    let dir = out::ensure_dir_in(&day, &name).map_err(|_| fail("the run folder could not be made"))?;
    let mut written = Vec::new();
    for (n, t) in &files {
        match out::write_new_file_in(&dir, n, t.as_bytes()) {
            Ok(()) => written.push(*n),
            Err(_) if *n == FILE => return Err(fail("attach.json")),
            Err(_) => {}
        }
    }
    Ok((dir, written))
}

// ---------------------------------------------------------------- production

/// The host's QueryPerformanceCounter in ms, at this machine's frequency (the
/// same frequency the ingest uses for PresentMon's QPC column).
pub struct OsClock {
    hz: f64,
}

impl OsClock {
    pub fn new() -> Option<OsClock> {
        mbench_presentmon::ingest::qpc_frequency().map(|hz| OsClock { hz: hz as f64 })
    }
}

impl Clock for OsClock {
    fn qpc_ms(&self) -> f64 {
        let mut t = 0i64;
        // SAFETY: plain call with a valid out pointer.
        let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut t) };
        t as f64 * 1000.0 / self.hz
    }

    fn wall_ms(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }

    fn sleep_ms(&self, ms: f64) {
        if ms > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(ms / 1000.0));
        }
    }
}

/// The held process handle (query + synchronize), closed on drop.
struct Held(windows::Win32::Foundation::HANDLE);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: a handle this module opened and owns.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// The production host: query-only Win32 calls, the pinned PresentMon
/// through `pmcap`, and the 1 Hz PDH sampler.
pub struct OsHost {
    pm: mbench_presentmon::PmEnv,
    roots: Vec<PathBuf>,
    held: std::cell::RefCell<Option<Held>>,
    pdh: Option<mbench_presentmon::pdh::Sampler>,
}

impl OsHost {
    pub fn new() -> OsHost {
        let pm = mbench_presentmon::capture::sweep_pm_env();
        let roots = mbench_detect::guard::protected_roots(&pm.host, None);
        OsHost { pm, roots, held: std::cell::RefCell::new(None), pdh: None }
    }

    fn start_pdh(&mut self) {
        self.pdh = Some(mbench_presentmon::pdh::Sampler::start());
    }

    fn finish_pdh(&mut self) -> Option<String> {
        self.pdh.take()?.finish().map(|d| d.to_json())
    }
}

/// SHA-256 of a file on a fixed local drive (UNC and device paths refused
/// before opening), opened read-only with full sharing (std's default share
/// mode), at most [`HASH_MAX_BYTES`] and [`HASH_MAX_S`]; `None` otherwise.
fn os_hash_exe(image: &Path) -> Option<(String, u64)> {
    let s = image.to_str()?;
    mbench_detect::paths::validate_fixed_path(s, &mut mbench_detect::sys::drive_is_fixed).ok()?;
    let len = mbench_detect::fsread::meta(image).filter(|m| m.is_file()).map(|m| m.len())?;
    if len > HASH_MAX_BYTES {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let p = image.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(mbench_detect::fsread::sha256_file(&p, Some(len)).ok());
    });
    rx.recv_timeout(std::time::Duration::from_secs(HASH_MAX_S)).ok().flatten()
}

impl Host for OsHost {
    fn session_ok(&self) -> bool {
        crate::director_run::session_state() == crate::director_run::SessionState::Active
    }

    fn display_off(&self) -> bool {
        mbench_sweep::screen::console_display().is_off()
    }

    fn remote_session(&self) -> bool {
        mbench_sweep::screen::remote_session()
    }

    fn own_pid(&self) -> u32 {
        std::process::id()
    }

    fn own_install(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).into_iter().collect();
        v.extend(mbench_sweep::paths::try_repo_root());
        v
    }

    fn windows_dir(&self) -> Option<PathBuf> {
        use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
        let mut buf = [0u16; 512];
        // SAFETY: a valid out buffer of the given length.
        let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
    }

    fn run_active(&self) -> bool {
        // Taken and released at once: a held lock means a run or a clean-up is on.
        crate::director_run::run_lock_names().iter().any(|n| mbench_sweep::spawn::acquire(n).is_err())
    }

    fn session_of(&self, pid: u32) -> Option<u32> {
        let mut s = 0u32;
        // SAFETY: plain call with a valid out pointer.
        unsafe { windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(pid, &mut s) }.ok()?;
        Some(s)
    }

    fn bind(&self, pid: u32) -> Option<(String, u64)> {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        // SAFETY: query + synchronize access only; the handle is owned by `Held`.
        let h = Held(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }.ok()?);
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        // SAFETY: sized buffer; `n` in/out; the handle is valid.
        unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) }.ok()?;
        let image = String::from_utf16_lossy(&buf[..n as usize]);
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: valid out pointers; the handle is valid.
        unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) }.ok()?;
        let created = (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime);
        *self.held.borrow_mut() = Some(h);
        (!image.is_empty()).then_some((image, created))
    }

    fn bound_alive(&self) -> bool {
        use windows::Win32::Foundation::WAIT_TIMEOUT;
        use windows::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: a zero-timeout wait on the held handle.
        self.held.borrow().as_ref().is_some_and(|h| unsafe { WaitForSingleObject(h.0, 0) } == WAIT_TIMEOUT)
    }

    fn pids_of(&self, target: &GameTarget) -> Option<Vec<u32>> {
        target.pids()
    }

    fn verified_pid(&self, target: &GameTarget) -> Option<u32> {
        target.verified_pid()
    }

    fn windows_of(&self, pid: u32) -> Option<Vec<WinFacts>> {
        gamewin::facts_of(pid)
    }

    fn sample(&self, target: &GameTarget, pid: u32) -> Sample {
        crate::display_watch::sample_game_window(target, &mut Some(pid))
    }

    fn foreground(&self) -> Option<(u32, String)> {
        mbench_sweep::focuskeep::foreground_owner()
    }

    fn pm_ready(&self) -> Result<(), &'static str> {
        pmcap::pm_readiness(&self.pm, &self.pm.host)
    }

    fn hash_exe(&self, image: &Path) -> Option<(String, u64)> {
        os_hash_exe(image)
    }

    fn wait_enter(&self) -> bool {
        let mut line = String::new();
        matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0)
    }

    fn start_capture(&self, pid: u32, target: &GameTarget, seconds: u32, launch_id: &str) -> Running {
        let (pm, roots, gt, launch) = (self.pm.clone(), self.roots.clone(), target.clone(), launch_id.to_string());
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        // F4: the capture holds the saves lock (as a pack run does), so `mbench
        // recover` waits instead of stopping it; a run in progress means no capture.
        // A named mutex belongs to the thread that took it: taken in the capture thread.
        let h = std::thread::spawn(move || {
            let Ok(_lock) = mbench_sweep::spawn::acquire(mbench_sweep::saveguard::LOCK_NAME) else {
                eprintln!("presentmon: not captured: {}", crate::director_run::RECOVER_RUN_ACTIVE_TEXT);
                return CaptureOut::not_captured();
            };
            pmcap::capture_production(&pmcap::CaptureReq { pid, seconds, launch_id: &launch, pm: &pm, roots: &roots, target_root: &gt.root, exe_names: &[], exact_images: &gt.exact_images, cancel: Some(&flag) })
        });
        Running { stop, join: Box::new(move || h.join().unwrap_or_else(|_| CaptureOut::not_captured())) }
    }

    fn measuring(&self, on: bool) {
        if let Some(p) = &self.pdh {
            p.set_measuring(on);
        }
    }

    fn say(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// Local minus UTC in minutes right now (DST included); 0 when the OS refuses.
fn local_offset_min() -> i32 {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut z = TIME_ZONE_INFORMATION::default();
    // SAFETY: `z` is a valid out-parameter for the whole call.
    let r = unsafe { GetTimeZoneInformation(&mut z) };
    let extra = match r {
        0 | 1 => z.StandardBias,
        2 => z.DaylightBias,
        _ => return 0,
    };
    -(z.Bias + extra)
}

/// `mbench attach`: returns `(exit, stdout, stderr)` for main's privacy-checked
/// print. Exit 0 at least one valid window, 2 bad options, 3 refused before
/// measuring (nothing written), 5 measured but no result (no valid window, or
/// the target was lost), 6 measured but the run folder was not written.
pub fn run_cli(args: Args, json_out: bool) -> (u8, String, String) {
    let refuse = |code: u8, r: Refusal| (code, String::new(), format!("error: {}\n", r.line()));
    if let Err(r) = args.check() {
        return refuse(2, r);
    }
    let Some(clock) = OsClock::new() else { return refuse(3, Refusal::with(codes::PRESENTMON_UNAVAILABLE, "PM_QPC_FREQ_INVALID")) };
    let mut host = OsHost::new();
    let dpi_aware = gamewin::make_dpi_aware();
    let target = match check_target(&args, &host) {
        Ok(t) => t,
        Err(r) => return refuse(3, r),
    };
    let cfg = mbench_sweep::paths::configured_runtime().map(|c| c.runs_root).map_err(|e| e.detail);
    let runs_root = match runs_root_for(cfg, &host.roots, &target) {
        Ok(p) => p,
        Err(r) => return refuse(3, r),
    };
    let _awake = mbench_sweep::awake::KeepAwake::hold();
    host.start_pdh();
    let measured = measure(&args, &target, &host, &clock);
    let pdh = host.finish_pdh();
    let mut m = match measured {
        Ok(m) => m,
        Err(r) => return refuse(3, r),
    };
    m.display.dpi_aware = Some(dpi_aware);
    m.display.refresh_hz = gamewin::active_refresh_hz();
    let ev = mbench_detect::osevents::collect(m.launch_ms, m.end_ms, &[m.target.exe_name.as_str()]);
    let extras = Extras { os_events: Some(ev.to_json()), pdh };
    let needles = mbench_detect::sys::host_needles(&host.pm.host);
    let written = write_run(&runs_root, &date_name(m.launch_ms, local_offset_min()), &m, &extras, &needles);
    let mut out = if json_out { serde_json::to_string_pretty(&record(&m)).expect("serialize") + "\n" } else { summary_text(&m) };
    let result = m.result_code();
    match written {
        Ok((_, files)) => {
            if !json_out {
                out.push_str(&format!("saved: {} in the runs folder, {DIR_PREFIX}{}\n", files.join(", "), m.launch_ms));
            }
            if result == "OK" {
                (0, out, String::new())
            } else {
                (5, out, format!("error: {result}: {}\n", m.result_message()))
            }
        }
        Err(r) => (6, out, format!("error: {}\n", r.line())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_core::pm::PmProvenance;
    use mbench_core::privacy::NeedleKind;
    use mbench_presentmon::{ingest_reader, IngestReq, QpcFreq};
    use mbench_sweep::gamewin::WinMode;
    use mbench_testkit as tk;
    use std::cell::{Cell, RefCell};

    /// The recorded series: 25 fps (40 ms frames) of one process from QPC
    /// 110500 ms to 132000 ms at 10 MHz, one 120 ms frame at 122500 ms.
    const CSV: &[u8] = include_bytes!("../tests/fixtures/attach/pm-25fps.csv");
    const HZ: u64 = 10_000_000;
    const PID: u32 = 4242;
    const OWN: u32 = 9999;
    const IMAGE: &str = r"D:\Some Games\Fork One\bin\game-x64.exe";

    fn recorded() -> CaptureOut {
        let cap = ingest_reader(CSV, &IngestReq { provenance: PmProvenance::External, pinned_header: None, pid: Some(PID), qpc: QpcFreq { hz: HZ, assumed: false }, launch_id: None }).expect("fixture ingests");
        CaptureOut { code: "OK", summary: Some(cap.summary), series: Some(cap.private.series), diag: None }
    }

    /// A fake clock: QPC starts at 100000 ms; sleep advances it.
    struct FakeClock {
        now: Cell<f64>,
    }

    impl FakeClock {
        fn new() -> FakeClock {
            FakeClock { now: Cell::new(100_000.0) }
        }
    }

    impl Clock for FakeClock {
        fn qpc_ms(&self) -> f64 {
            self.now.get()
        }
        fn wall_ms(&self) -> u64 {
            1_765_000_000_000 + (self.now.get() - 100_000.0) as u64
        }
        fn sleep_ms(&self, ms: f64) {
            self.now.set(self.now.get() + ms.max(0.0));
        }
    }

    fn win(w: u32, h: u32) -> WinFacts {
        WinFacts { visible: true, auxiliary: false, client_w: w, client_h: h, mode: WinMode::Borderless, foreground: true, minimized: false, same_monitor: true }
    }

    struct FakeHost<'c> {
        clock: &'c FakeClock,
        session: bool,
        run_active: bool,
        image: Option<String>,
        sessions: (u32, u32),
        pids: Option<Vec<u32>>,
        windows: Option<Vec<WinFacts>>,
        /// QPC ms ranges in which another program owns the foreground.
        away: Vec<(f64, f64)>,
        /// The process exits at this QPC ms.
        exits_at: Option<f64>,
        enter: bool,
        capture: Box<dyn Fn() -> CaptureOut>,
        asked_seconds: Cell<Option<u32>>,
        stop: RefCell<Option<Arc<AtomicBool>>>,
        measuring: RefCell<Vec<bool>>,
        lines: RefCell<Vec<String>>,
        /// The answers of successive screen reads (empty: on); the reads made.
        screen_off: RefCell<Vec<bool>>,
        screen_reads: Cell<u32>,
        /// 0.1.5: a Remote Desktop session.
        remote: Cell<bool>,
    }

    impl<'c> FakeHost<'c> {
        fn new(clock: &'c FakeClock) -> FakeHost<'c> {
            FakeHost {
                clock,
                session: true,
                run_active: false,
                image: Some(IMAGE.into()),
                sessions: (1, 1),
                pids: Some(vec![PID]),
                windows: Some(vec![win(2560, 1440), win(800, 600)]),
                away: Vec::new(),
                exits_at: None,
                enter: true,
                capture: Box::new(recorded),
                asked_seconds: Cell::new(None),
                stop: RefCell::new(None),
                measuring: RefCell::new(Vec::new()),
                lines: RefCell::new(Vec::new()),
                screen_off: RefCell::new(Vec::new()),
                screen_reads: Cell::new(0),
                remote: Cell::new(false),
            }
        }
    }

    impl Host for FakeHost<'_> {
        fn session_ok(&self) -> bool {
            self.session
        }
        fn remote_session(&self) -> bool {
            self.remote.get()
        }
        fn display_off(&self) -> bool {
            self.screen_reads.set(self.screen_reads.get() + 1);
            let mut v = self.screen_off.borrow_mut();
            !v.is_empty() && v.remove(0)
        }
        fn own_pid(&self) -> u32 {
            OWN
        }
        fn own_install(&self) -> Vec<PathBuf> {
            vec![PathBuf::from(r"E:\Tools\Medusa Bench")]
        }
        fn windows_dir(&self) -> Option<PathBuf> {
            Some(PathBuf::from(r"C:\WINDOWS"))
        }
        fn run_active(&self) -> bool {
            self.run_active
        }
        fn session_of(&self, pid: u32) -> Option<u32> {
            Some(if pid == OWN { self.sessions.1 } else { self.sessions.0 })
        }
        fn bind(&self, pid: u32) -> Option<(String, u64)> {
            (pid == PID).then(|| self.image.clone().map(|i| (i, 133_000_000_000_000_000))).flatten()
        }
        fn bound_alive(&self) -> bool {
            self.exits_at.is_none_or(|t| self.clock.qpc_ms() < t)
        }
        fn pids_of(&self, t: &GameTarget) -> Option<Vec<u32>> {
            assert!(t.exe_names.is_empty() && t.root.as_os_str().is_empty() && t.exact_images.len() == 1);
            self.pids.clone()
        }
        fn verified_pid(&self, t: &GameTarget) -> Option<u32> {
            match (self.bound_alive(), self.pids_of(t)) {
                (true, Some(v)) if v.len() == 1 => Some(v[0]),
                _ => None,
            }
        }
        fn windows_of(&self, _: u32) -> Option<Vec<WinFacts>> {
            self.windows.clone()
        }
        fn sample(&self, _: &GameTarget, _: u32) -> Sample {
            match gamewin::pick(self.windows.as_deref()) {
                Pick::One(f) => Sample { found: true, mode: f.mode.as_str().into(), client_w: f.client_w, client_h: f.client_h, foreground: f.foreground },
                _ => Sample::unknown(),
            }
        }
        fn foreground(&self) -> Option<(u32, String)> {
            let t = self.clock.qpc_ms();
            if self.away.iter().any(|(a, b)| (*a..=*b).contains(&t)) {
                Some((77, "Discord.exe".into()))
            } else {
                Some((PID, "game-x64.exe".into()))
            }
        }
        fn pm_ready(&self) -> Result<(), &'static str> {
            Ok(())
        }
        fn hash_exe(&self, _: &Path) -> Option<(String, u64)> {
            Some(("ab".repeat(32), 1234))
        }
        fn wait_enter(&self) -> bool {
            self.enter
        }
        fn start_capture(&self, pid: u32, t: &GameTarget, seconds: u32, launch_id: &str) -> Running {
            assert!(pid == PID && t.exact_images.len() == 1 && t.exe_names.is_empty());
            assert!(launch_id.starts_with(DIR_PREFIX) && mbench_core::SafeToken::new(launch_id).is_some());
            self.asked_seconds.set(Some(seconds));
            let out = (self.capture)();
            let stop = Arc::new(AtomicBool::new(false));
            *self.stop.borrow_mut() = Some(Arc::clone(&stop));
            Running { stop, join: Box::new(move || out) }
        }
        fn measuring(&self, on: bool) {
            self.measuring.borrow_mut().push(on);
        }
        fn say(&self, line: &str) {
            self.lines.borrow_mut().push(line.into());
        }
    }

    fn args(windows: u32, window_s: u32) -> Args {
        Args { pid: PID, ready: Ready::Countdown(10), settle_s: 5, windows, window_s }
    }

    fn run(a: &Args, h: &FakeHost<'_>, c: &FakeClock) -> Result<Measured, Refusal> {
        let t = check_target(a, h)?;
        measure(a, &t, h, c)
    }

    fn excl(m: &Measured) -> Vec<Option<&'static str>> {
        m.windows.iter().map(|w| w.result.as_ref().err().copied()).collect()
    }

    #[test]
    fn timeline_k_windows_on_host_qpc_with_trimmed_cut() {
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        let m = run(&args(3, 5), &h, &c).unwrap();
        // Ready at 100000 + 10 s, settle 5 s: windows at 115000, 120000, 125000 (5 s each).
        let bounds: Vec<(f64, f64)> = m.windows.iter().map(|w| (w.qpc_open_ms, w.qpc_close_ms)).collect();
        assert_eq!(bounds, [(115_000.0, 120_000.0), (120_000.0, 125_000.0), (125_000.0, 130_000.0)]);
        assert_eq!(m.windows.iter().map(|w| (w.start_s, w.length_s)).collect::<Vec<_>>(), [(5.0, 5.0), (10.0, 5.0), (15.0, 5.0)]);
        assert_eq!(h.asked_seconds.get(), Some(5 + 3 * 5 + TAIL_S));
        assert_eq!(*h.measuring.borrow(), [true, false, true, false, true, false]);
        // Trim: 1 s edges, so [116000, 119000]: frames at 116020 .. 118980 (40 ms apart) = 75.
        for w in &m.windows {
            let s = w.result.as_ref().unwrap();
            assert!((s.fps_median - 25.0).abs() < 1e-9, "{s:?}");
        }
        let s1 = m.windows[0].result.as_ref().unwrap();
        assert_eq!(s1.frames, 75);
        assert!((s1.longest_ms - 40.0).abs() < 1e-9);
        // The hitch lies in window 2 only.
        let s2 = m.windows[1].result.as_ref().unwrap();
        assert!((s2.longest_ms - 120.0).abs() < 1e-9 && s2.hitch_50 == 1, "{s2:?}");
        assert!(s2.low01_fps < 9.0);
        assert_eq!((m.valid(), m.result_code()), (3, "OK"));
        let comb = combined(&m.windows).unwrap();
        assert!((comb.fps_median - 25.0).abs() < 1e-9 && (comb.longest_ms - 120.0).abs() < 1e-9);
        assert_eq!(m.pm.as_ref().unwrap().windows.len(), 3);
        assert!(!h.stop.borrow().as_ref().unwrap().load(Ordering::SeqCst));
    }

    #[test]
    fn focus_loss_excludes_only_that_window() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.away = vec![(121_500.0, 122_500.0)];
        let m = run(&args(3, 5), &h, &c).unwrap();
        assert_eq!(excl(&m), [None, Some(codes::FOCUS_LOST), None]);
        assert_eq!(m.display.focus_lost_scenes(), [2]);
        assert!(m.display.focus_thieves.is_empty(), "nothing about other programs is kept");
        assert_eq!(m.valid(), 2);
        let rec = record(&m);
        assert_eq!(rec["exclusions"][0]["code"], codes::FOCUS_LOST);
        assert_eq!(rec["windows"][1]["status"], "excluded");
        assert!(rec["windows"][1].get("stats").is_none());
        // Item 2: the excluded window still had frames: said plainly, with its count.
        assert_eq!(m.result_code(), "OK");
        assert_eq!(rec["focus_note"], FOCUS_LOST_CAPTURED);
        assert!(rec["windows"][1]["frames"].as_u64().is_some_and(|n| n > 0), "{}", rec["windows"][1]);
        assert!(rec["windows"][0].get("frames").is_none(), "a valid window keeps its stats only");
        let s = summary_text(&m);
        assert!(s.contains(&format!("note: {FOCUS_LOST_CAPTURED}")) && s.contains("frames captured)"), "{s}");
    }

    /// Item 2: every window excluded for lost focus while the capture has frames:
    /// the result is FOCUS_LOST with the plain sentence (summary, JSON, error
    /// line), and every window keeps its frame count in the JSON.
    #[test]
    fn focus_lost_with_frames_says_so_plainly() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.away = vec![(100_000.0, 140_000.0)];
        let m = run(&args(3, 5), &h, &c).unwrap();
        assert_eq!(excl(&m), [Some(codes::FOCUS_LOST); 3]);
        assert_eq!((m.valid(), m.result_code(), m.result_message()), (0, codes::FOCUS_LOST, FOCUS_LOST_CAPTURED));
        let rec = record(&m);
        assert_eq!((rec["result"].as_str(), rec["result_message"].as_str(), rec["focus_note"].as_str()), (Some(codes::FOCUS_LOST), Some(FOCUS_LOST_CAPTURED), Some(FOCUS_LOST_CAPTURED)));
        for i in 0..3 {
            assert!(rec["windows"][i]["frames"].as_u64().is_some_and(|n| n > 0), "{}", rec["windows"][i]);
            assert_eq!(rec["windows"][i]["excluded"], codes::FOCUS_LOST);
        }
        let s = summary_text(&m);
        assert!(s.contains(&format!("result: {}: {FOCUS_LOST_CAPTURED}", codes::FOCUS_LOST)), "{s}");
        assert_eq!(s.matches("frames captured)").count(), 3, "{s}");
        // A window that lost focus with no frames in the cut keeps the old result.
        let mut none = m;
        none.pm = None;
        assert_eq!(none.result_code(), codes::NO_VALID_WINDOW);
        assert!(record(&none)["focus_note"].is_null());
        assert!(!summary_text(&none).contains(FOCUS_LOST_CAPTURED));
    }

    #[test]
    fn short_capture_excludes_the_uncovered_window() {
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        // 3 x 7 s: the third window [129000, 136000] trims to [130000, 135000]; the series ends at 132000.
        let m = run(&args(3, 7), &h, &c).unwrap();
        assert_eq!(excl(&m), [None, None, Some(codes::CAPTURE_SHORT)]);
        // F7: the uncovered window keeps its reason and coverage, written as pm-diag.json.
        let d = m.pm_diag.as_ref().expect("a pm diag");
        assert_eq!((d.reason.as_str(), d.cut.len()), (pmwin::UNCOVERED, 3), "{d:?}");
        let t = tk::temp();
        let (dir, files) = write_run(t.path(), "2026-12-17", &m, &Extras { os_events: None, pdh: None }, &Needles::default()).unwrap();
        assert!(files.contains(&crate::director_run::PM_DIAG_FILE), "{files:?}");
        let j: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(crate::director_run::PM_DIAG_FILE)).unwrap()).unwrap();
        assert_eq!(j["reason"], pmwin::UNCOVERED);
        assert_eq!(m.result_code(), "OK");
    }

    /// G-2: a screen that is off refuses before the countdown (nothing captured);
    /// a no-frame capture leads with DISPLAY_OFF only when the recheck says off.
    /// 0.1.5: under Remote Desktop the screen also reads off; attach names Remote Desktop with
    /// the pack run's sentence before the countdown (nothing captured), and before the screen.
    #[test]
    fn remote_desktop_is_named_before_the_screen() {
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        h.remote.set(true);
        h.screen_off.borrow_mut().push(true);
        assert_eq!(run(&args(2, 5), &h, &c).unwrap_err(), Refusal::new(codes::REMOTE_DESKTOP));
        assert_eq!(h.asked_seconds.get(), None, "no capture started");
        assert_eq!(h.screen_reads.get(), 0, "Remote Desktop is checked first");
        assert_eq!(sentence(codes::REMOTE_DESKTOP), crate::director_run::REMOTE_DESKTOP_MESSAGE);
    }

    #[test]
    fn display_off_refuses_first_and_explains_a_no_frame_capture() {
        let too_short = || CaptureOut { code: "PM_CAPTURE_TOO_SHORT", summary: None, series: None, diag: None };
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        h.screen_off.borrow_mut().push(true);
        assert_eq!(run(&args(2, 5), &h, &c).unwrap_err(), Refusal::new(codes::DISPLAY_OFF));
        assert_eq!(h.asked_seconds.get(), None, "no capture started");
        assert!(h.measuring.borrow().is_empty(), "no window opened");
        assert!(!h.lines.borrow().iter().any(|l| l.contains("Settling")), "no countdown");
        // On before, off after a capture with no frames: DISPLAY_OFF leads.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.capture = Box::new(too_short);
        h.screen_off.borrow_mut().extend([false, true]);
        let m = run(&args(2, 5), &h, &c).unwrap();
        assert_eq!(m.screen_reason, Some(codes::DISPLAY_OFF));
        assert_eq!(m.result_code(), codes::DISPLAY_OFF);
        assert!(m.windows.iter().all(|w| w.result == Err(codes::DISPLAY_OFF)));
        let t = summary_text(&m);
        assert!(t.contains("capture: PM_CAPTURE_TOO_SHORT (DISPLAY_OFF: The screen is off"), "{t}");
        assert!(t.contains("result: DISPLAY_OFF: The screen is off, so no frames can be measured. Turn the screen on and start again."), "{t}");
        assert!(!t.contains("PresentMon capture failed"), "{t}");
        assert_eq!(record(&m)["result_message"], crate::director_run::DISPLAY_OFF_MESSAGE);
        // Item 3: the screen stays on: too few frames, with the two usual reasons.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.capture = Box::new(too_short);
        let m = run(&args(2, 5), &h, &c).unwrap();
        assert_eq!((m.screen_reason, m.result_code(), h.screen_reads.get()), (None, codes::NO_VALID_WINDOW, 2));
        let t = summary_text(&m);
        assert!(t.contains(&format!("capture: PM_CAPTURE_TOO_SHORT ({TOO_FEW_FRAMES})")), "{t}");
        assert!(TOO_FEW_FRAMES.contains("minimised or covered") && TOO_FEW_FRAMES.contains("paused"));
        // A2: each excluded window says the same, in the text and in the JSON reason.
        assert_eq!(sentence(codes::FEW_FRAMES), TOO_FEW_FRAMES);
        assert!(m.windows.iter().all(|w| w.result == Err(codes::FEW_FRAMES)));
        assert!(!t.contains("PresentMon capture failed"), "{t}");
        assert!(!t.contains("ATTACH_CAPTURE_FAILED"), "{t}");
        for w in &m.windows {
            assert!(t.contains(&format!("window {}: excluded, ATTACH_TOO_FEW_FRAMES: {TOO_FEW_FRAMES}\n", w.index)), "{t}");
        }
        let rec = record(&m);
        for i in 0..m.windows.len() {
            assert_eq!(rec["windows"][i]["excluded"], codes::FEW_FRAMES);
        }
        // Another capture failure, or the game gone, never reads the screen again.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.capture = Box::new(|| CaptureOut { code: "PM_PID_EXITED", summary: None, series: None, diag: None });
        h.screen_off.borrow_mut().extend([false, true]);
        let m = run(&args(2, 5), &h, &c).unwrap();
        assert_eq!((m.screen_reason, h.screen_reads.get()), (None, 1));
        assert!(summary_text(&m).contains("The PresentMon capture failed"));
        // Win+L during the run: the screen is on but Windows is locked at the end.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.capture = Box::new(too_short);
        let t = check_target(&args(2, 5), &h).unwrap();
        h.session = false;
        let m = measure(&args(2, 5), &t, &h, &c).unwrap();
        assert_eq!((m.screen_reason, m.result_code()), (Some(codes::SESSION_LOCKED), codes::SESSION_LOCKED));
        assert!(summary_text(&m).contains("result: SESSION_LOCKED: Windows is locked"), "{}", summary_text(&m));
    }

    #[test]
    fn failed_capture_excludes_every_window_and_has_no_result() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.capture = Box::new(|| CaptureOut { code: "PM_PID_EXITED", summary: None, series: None, diag: None });
        let m = run(&args(2, 5), &h, &c).unwrap();
        assert!(m.windows.iter().all(|w| w.result == Err(codes::CAPTURE_FAILED)));
        assert_eq!(m.result_code(), codes::NO_VALID_WINDOW);
        assert!(m.pm.is_none());
        // F7: no capture keeps its reason too.
        assert_eq!(m.pm_diag.as_ref().map(|d| d.reason.as_str()), Some("CAPTURE_FAILED"));
        let rec = record(&m);
        assert_eq!(rec["result"], codes::NO_VALID_WINDOW);
        assert!(rec["combined"].is_null());
        assert!(summary_text(&m).contains("combined: none"));
    }

    /// Item 3: a target that exits mid-run ends the run before the next window.
    #[test]
    fn a_target_that_exits_ends_the_run_before_the_next_window() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        // Exits during window 2 (120000..125000): that window is excluded at its close and the run ends.
        h.exits_at = Some(121_000.0);
        let m = run(&args(3, 5), &h, &c).unwrap();
        assert_eq!(excl(&m), [None, Some(codes::TARGET_LOST)]);
        assert_eq!(m.result_code(), codes::TARGET_LOST);
        assert!(h.stop.borrow().as_ref().unwrap().load(Ordering::SeqCst));
        assert_eq!(m.display.windows.len(), 1);
        assert_eq!(m.valid(), 1);
        // Exits before the first window: only that window, nothing valid.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.exits_at = Some(112_000.0);
        let m = run(&args(3, 5), &h, &c).unwrap();
        assert_eq!(excl(&m), [Some(codes::TARGET_LOST)]);
        assert_eq!(record(&m)["result"], codes::TARGET_LOST);
        assert!(summary_text(&m).contains(codes::TARGET_LOST));
        // A second copy of the image appears: the verified pid fails, same ending.
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        let a = args(3, 5);
        let t = check_target(&a, &h).unwrap();
        let h2 = FakeHost { pids: Some(vec![PID, 5150]), ..FakeHost::new(&c) };
        assert_eq!(measure(&a, &t, &h2, &c).unwrap_err().code, codes::GAME_EXITED);
        // Exits during the ready wait: refused before any capture.
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.exits_at = Some(105_000.0);
        assert_eq!(run(&args(3, 5), &h, &c).unwrap_err().code, codes::GAME_EXITED);
        assert!(h.asked_seconds.get().is_none());
    }

    /// Item 2: end of input or a read error on stdin is never "ready".
    #[test]
    fn ready_enter_without_console_input_is_refused() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.enter = false;
        let a = Args { ready: Ready::Enter, ..args(3, 5) };
        assert_eq!(run(&a, &h, &c).unwrap_err().code, codes::READY_INPUT_UNAVAILABLE);
        assert!(h.asked_seconds.get().is_none(), "nothing captured");
        h.enter = true;
        let m = run(&Args { ready: Ready::Enter, ..args(1, 5) }, &h, &c).unwrap();
        assert_eq!(record(&m)["ready"], json!({ "kind": "enter" }));
    }

    /// Item 5 and the U1 refusals: each with its own code; nothing captured.
    #[test]
    fn refusals_have_codes_and_sentences() {
        let c = FakeClock::new();
        type Set = Box<dyn Fn(&mut FakeHost<'_>)>;
        let img = |s: &'static str| -> Set { Box::new(move |h: &mut FakeHost<'_>| h.image = Some(s.into())) };
        let cases: Vec<(&str, Set, Args, &str)> = vec![
            ("system idle pid", Box::new(|_| {}), Args { pid: 0, ..args(3, 20) }, codes::PID_REFUSED),
            ("system pid", Box::new(|_| {}), Args { pid: 4, ..args(3, 20) }, codes::PID_REFUSED),
            ("own pid", Box::new(|_| {}), Args { pid: OWN, ..args(3, 20) }, codes::PID_REFUSED),
            ("launcher", img(r"D:\Apps\mbench-launcher.exe"), args(3, 20), codes::PID_REFUSED),
            ("release launcher", img(r"D:\Apps\MedusaBench\MedusaBench.exe"), args(3, 20), codes::PID_REFUSED),
            ("sleeper", img(r"D:\Apps\MBENCH-SLEEPER.EXE"), args(3, 20), codes::PID_REFUSED),
            ("presentmon", img(r"D:\Apps\PresentMon-2.6.1-x64.exe"), args(3, 20), codes::PID_REFUSED),
            ("inside our install", img(r"E:\Tools\Medusa Bench\tools\helper.exe"), args(3, 20), codes::PID_REFUSED),
            ("windows shell", img(r"C:\Windows\explorer.exe"), args(3, 20), codes::PID_REFUSED),
            ("windows system program", img(r"c:\windows\System32\notepad.exe"), args(3, 20), codes::PID_REFUSED),
            ("run lock held", Box::new(|h| h.run_active = true), args(3, 20), codes::RUN_ACTIVE),
            ("other session", Box::new(|h| h.sessions = (0, 1)), args(3, 20), codes::OTHER_SESSION),
            ("no process", Box::new(|h| h.image = None), args(3, 20), codes::NO_PROCESS),
            ("gone from the snapshot", Box::new(|h| h.pids = Some(vec![])), args(3, 20), codes::NO_PROCESS),
            ("two processes", Box::new(|h| h.pids = Some(vec![PID, 5150])), args(3, 20), codes::TARGET_AMBIGUOUS),
            ("no window", Box::new(|h| h.windows = Some(vec![])), args(3, 20), codes::NO_WINDOW),
            ("tied windows", Box::new(|h| h.windows = Some(vec![win(1920, 1080), win(1920, 1080)])), args(3, 20), codes::WINDOW_AMBIGUOUS),
            ("window query failed", Box::new(|h| h.windows = None), args(3, 20), codes::WINDOW_QUERY_FAILED),
            ("locked desktop", Box::new(|h| h.session = false), args(3, 20), codes::SESSION_LOCKED),
            ("window too short", Box::new(|_| {}), args(3, 4), codes::ARGS),
            ("too many windows", Box::new(|_| {}), args(21, 5), codes::ARGS),
            ("over an hour", Box::new(|_| {}), args(10, 600), codes::ARGS),
        ];
        for (what, set, a, want) in cases {
            let mut h = FakeHost::new(&c);
            set(&mut h);
            let r = check_target(&a, &h).expect_err(what);
            assert_eq!(r.code, want, "{what}");
            assert!(h.asked_seconds.get().is_none(), "{what}: nothing captured");
        }
        // Different sizes are fine: the largest wins. A same-named exe elsewhere is fine.
        assert!(check_target(&args(3, 20), &FakeHost::new(&c)).is_ok());
        // Every code has its own sentence.
        let sentences: std::collections::BTreeSet<&str> = ALL_CODES.iter().map(|c| sentence(c)).collect();
        assert_eq!(sentences.len(), ALL_CODES.len());
        assert!(!sentences.contains("Unknown code."));
    }

    #[test]
    fn exe_name_is_sanitised_and_capped() {
        assert_eq!(sanitize_exe_name("Game (x64).exe"), "Game (x64).exe");
        assert_eq!(sanitize_exe_name("g\u{e4}me;rm.exe"), "g_me_rm.exe");
        assert_eq!(sanitize_exe_name(&"a".repeat(300)).len(), MAX_EXE_NAME);
    }

    /// Item 7: attach.json holds only the allowlisted keys and no path,
    /// title, user or host name, other process or absolute QPC.
    #[test]
    fn record_keys_are_the_allowlist_and_say_uncontrolled() {
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.away = vec![(121_900.0, 122_100.0)];
        let m = run(&args(3, 5), &h, &c).unwrap();
        let rec = record(&m);
        let keys: Vec<&str> = rec.as_object().unwrap().keys().map(String::as_str).collect();
        let mut want = RECORD_KEYS.to_vec();
        want.sort_unstable();
        assert_eq!(keys, want);
        assert_eq!(rec["target"].as_object().unwrap().keys().collect::<Vec<_>>(), ["exe_file_on_disk_at_attach", "exe_name"]);
        assert_eq!((rec["schema"].as_str(), rec["mode"].as_str(), rec["content"].as_str()), (Some(SCHEMA), Some("attach"), Some("uncontrolled")));
        assert_eq!(rec["comparable_with_standard_runs"], false);
        assert!(rec["comparability_key"].is_null());
        assert_eq!(rec["ready"]["kind"], "countdown");
        assert_eq!(rec["target"]["exe_name"], "game-x64.exe");
        assert_eq!(rec["target"]["exe_file_on_disk_at_attach"]["sha256"], "ab".repeat(32));
        let text = serde_json::to_string(&rec).unwrap();
        assert!(!text.contains("Some Games") && !text.contains('\\') && !text.contains("115000") && !text.to_lowercase().contains("discord"), "{text}");
        let s = summary_text(&m);
        assert!(s.starts_with(NOTICE) && s.contains("not comparable with standard runs"));
        assert_eq!(s.lines().filter(|l| l.starts_with("window ")).count(), 3);
        assert!(s.lines().any(|l| l.starts_with("combined (2 of 3 windows): median 25.0 fps")), "{s}");
    }

    /// Item 7: a needle hit in any file writes nothing.
    #[test]
    fn a_privacy_hit_writes_nothing() {
        let p = tk::profile::FakeProfile::new();
        let runs = p.local_appdata().join("mbench").join("runs");
        let c = FakeClock::new();
        let mut h = FakeHost::new(&c);
        h.image = Some(r"D:\G\zedsmith-game.exe".into());
        let m = run(&args(1, 5), &h, &c).unwrap();
        let mut needles = Needles::base();
        needles.add(NeedleKind::Username, "zedsmith");
        assert_eq!(write_run(&runs, "2026-12-16", &m, &Extras::default(), &needles).unwrap_err().code, codes::PRIVACY_HIT);
        assert!(!runs.exists(), "nothing created");
        // The same run with no hit is written.
        assert!(write_run(&runs, "2026-12-16", &m, &Extras::default(), &Needles::base()).is_ok());
    }

    /// Writes an attach run folder under a "not the dev PC" profile and
    /// returns the profile, the folder and the measured run.
    fn written(prefix: &str) -> (tk::profile::FakeProfile, PathBuf, Measured) {
        let p = tk::profile::FakeProfile::with_prefix(prefix);
        let cfg = mbench_sweep::paths::configured_from(Some(&p.local_appdata()), &mut |_| true, false).map(|c| c.runs_root).map_err(|e| e.detail);
        let roots = mbench_detect::guard::protected_roots(&p.host_env(), None);
        let c = FakeClock::new();
        let h = FakeHost::new(&c);
        let a = args(3, 5);
        let t = check_target(&a, &h).unwrap();
        let runs = runs_root_for(cfg, &roots, &t).unwrap();
        let m = measure(&a, &t, &h, &c).unwrap();
        let needles = mbench_detect::sys::host_needles(&p.host_env());
        let (dir, files) = write_run(&runs, &date_name(m.launch_ms, 0), &m, &Extras { os_events: Some("{}\n".into()), pdh: None }, &needles).unwrap();
        assert_eq!(files, [FILE, mbench_score::pm::FILE, mbench_score::display::FILE, mbench_detect::osevents::FILE]);
        (p, dir, m)
    }

    #[test]
    fn run_folder_on_a_fresh_profile_has_no_dev_path() {
        for prefix in ["mbench attach-", "mbench-\u{e9}t\u{e9}-", "o'brien-"] {
            let (p, dir, m) = written(prefix);
            assert!(dir.starts_with(p.root()), "{}", dir.display());
            let rel = dir.strip_prefix(p.root()).unwrap().to_string_lossy().to_ascii_lowercase();
            assert!(rel.ends_with(&format!("{DIR_PREFIX}{}", m.launch_ms)), "{rel}");
            let full = dir.to_string_lossy().to_ascii_lowercase();
            assert!(!full.contains(&["games\\", "larp"].concat()) && !full.contains("\\target\\"), "{full}");
            let doc: Value = serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
            assert_eq!(doc["schema"], SCHEMA);
            assert!(!dir.join("capture.csv").exists() && !dir.join("capture.json").exists(), "no capture file kept");
            // A second write of the same run is refused (a run folder is never reused).
            let runs = dir.parent().unwrap().parent().unwrap();
            assert_eq!(write_run(runs, &date_name(m.launch_ms, 0), &m, &Extras::default(), &Needles::base()).unwrap_err().code, codes::WRITE_FAILED);
        }
    }

    #[test]
    fn runs_root_must_pass_the_guard_and_stay_out_of_the_game_folder() {
        let t = Target { pid: PID, image: PathBuf::from(IMAGE), exe_name: "game-x64.exe".into(), created: 0 };
        let p = tk::profile::FakeProfile::new();
        let ok = p.local_appdata().join("mbench").join("runs");
        assert!(runs_root_for(Ok(ok.clone()), &[], &t).is_ok());
        // A protected root above it, the game folder, a bad setup file.
        assert_eq!(runs_root_for(Ok(ok.clone()), &[p.local_appdata()], &t).unwrap_err().code, codes::RESULTS_FOLDER);
        assert_eq!(runs_root_for(Ok(PathBuf::from(r"D:\Some Games\Fork One\bin\runs")), &[], &t).unwrap_err().code, codes::RESULTS_FOLDER);
        assert_eq!(runs_root_for(Err("bad setup file".into()), &[], &t).unwrap_err().code, codes::RESULTS_FOLDER);
    }

    #[test]
    fn an_attach_run_never_yields_a_comparability_key() {
        let (_p, dir, _m) = written("mbench-key-");
        let r = mbench_score::load::load_run(&dir, Some(0));
        assert_eq!(mbench_score::comparability_key(&r), None);
        let card = mbench_score::build_card(&[r], None);
        assert!(card.comparability.is_empty(), "{:?}", card.comparability);
        let doc: Value = serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert!(doc["comparability_key"].is_null() && doc["comparable_with_standard_runs"] == false);
        // The folder holds no full-mode record a key could be built from.
        assert!(!dir.join(mbench_score::record::FILE).exists() && !dir.join("summary.json").exists());
    }

    /// Item 1 / Revision 2: the attach path never takes the foreground, sends
    /// input, takes a screenshot or starts a process.
    /// Everything in `src` outside the `mod tests` block (cut at the
    /// `#[cfg(test)]` line directly followed by `mod tests {`).
    fn production_part(src: &str) -> &str {
        let marker = ["#[cfg(", "test)]\nmod tests {"].concat();
        let end = src.find(&marker).or_else(|| src.find(&marker.replace('\n', "\r\n"))).expect("tests module marker");
        &src[..end]
    }

    fn banned_hits(code: &str) -> Vec<String> {
        let banned = [
            ["bring_game", "_forward"],
            ["send", "_escape"],
            ["Send", "Input"],
            ["keybd", "_event"],
            ["Kee", "per"],
            ["with", "_keeper"],
            ["with", "_shots"],
            ["shoot_game", "_window"],
            ["capture", "_game"],
            ["SetForeground", "Window"],
            ["AttachThread", "Input"],
            ["Create", "Process"],
            ["process::", "Command"],
        ];
        banned.iter().map(|b| b.concat()).filter(|b| code.contains(b.as_str())).collect()
    }

    #[test]
    fn attach_path_has_no_foreground_input_or_screenshot_calls() {
        let src = include_str!("attach.rs");
        let code = production_part(src);
        // The scanned range reaches deep into the production code and stops at the tests.
        for deep in ["pub fn run_cli(", "impl Host for OsHost", "fn os_hash_exe(", "fn local_offset_min("] {
            assert!(code.contains(deep), "scan range misses {deep}");
        }
        assert!(!code.contains(&["mod ", "tests {"].concat()));
        assert_eq!(banned_hits(code), Vec::<String>::new());
        // The scan fires on the same text with a banned call appended.
        for probe in [["mbench_sweep::focuskeep::bring_game", "_forward(1);"].concat(), ["let _ = Send", "Input(&[]);"].concat(), ["k.with", "_keeper(x);"].concat()] {
            assert!(!banned_hits(&format!("{code}\n{probe}\n")).is_empty(), "{probe}");
        }
    }

    #[test]
    fn date_name_is_the_local_date() {
        let t = 1_797_465_600_000u64; // 2026-12-17T00:00:00Z
        assert_eq!(date_name(t - 30 * 60_000, 0), "2026-12-16");
        assert_eq!(date_name(t - 30 * 60_000, 60), "2026-12-17");
    }
}
