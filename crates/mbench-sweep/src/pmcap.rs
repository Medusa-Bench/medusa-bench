// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1F.1: PresentMon in sweeps (spec `presentmon: true`).
//!
//! - [`capture_plan`]: one capture plan for every measured launch of every
//!   arm (Z8): from world + 30 s for `min(900, window*60 - 60)` s.
//! - [`pm_readiness`] (preflight of `run`/`resume`, and the `sweep plan`
//!   decision line): read-only, starts no process: `locate`, `verify`,
//!   `perm::check`, `etw::list_mbench` (no leftover mbench session), then
//!   [`pm_dir_ready`] (no `.staging-*` leftover, the pm out dir ACL rule).
//! - [`Watch`]: the pure watcher state machine, and [`watch`], its driver on
//!   a scoped thread beside the launch tool. It follows the candidate pids
//!   ([`spawn::GameTarget::pids`]: the run's target root and exe names, or an
//!   exact child-title image; the test copy's `larp.exe` for a normal run,
//!   the runner's own exe for `--runtime`), reads the live logs (capped,
//!   shared open, never after world) until the world is reached, re-reads
//!   the candidates at world + settle, then (Phase 0 PM target, LF2-1)
//!   captures the single candidate that owns exactly one visible top-level
//!   game window ([`gamewin`]: the process that presents). It writes nothing.
//! - [`capture_production`]: fresh `locate` + `verify` + `perm::check`, then
//!   `mbench_presentmon::capture::run_unpersisted` with the target image rule
//!   (the held-handle check, SR-1F-1). PresentMon is started only there.
//! - [`persist`] (runner thread): needle scan, then `durable::create_pm_dir`,
//!   `durable::check_pm_dir` and `summary.json` through `mbench_detect::out`
//!   (this file names no write API; SR11).
//! - [`per_launch`] / [`machine_wide`]: the closed capture-code split
//!   (SR-1F-10); an unknown code is machine-wide (fail closed).

use crate::durable;
use crate::gamewin::{self, Pick, WinFacts};
use crate::measure::LOG_CAP;
use crate::paths::Paths;
use crate::spawn;
use crate::{codes, refuse, Refusal, Res};
use mbench_core::pm::{PmSeries, PmSummary, PmValidity};
use mbench_core::privacy::Needles;
use mbench_core::SafeToken;
use mbench_detect::scan::HostEnv;
use mbench_presentmon::acl::{self, OutDirFail, OutDirKind};
use mbench_presentmon::capture::{self, ImageRule, Input, DEFAULT_SLACK};
use mbench_presentmon::etw::{self, OsNonce};
use mbench_presentmon::selftest::RealRunner;
use mbench_presentmon::{perm, PmEnv};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The watcher's poll interval (E6: the host polls no faster than 1 Hz).
pub const PM_POLL: Duration = Duration::from_secs(5);
/// Seconds after world before the capture starts.
pub const SETTLE_S: u32 = 30;
/// The longest capture (`pm capture`'s own limit, 3600 s since FIX2): a
/// Director pack run captures for its worst case up to this.
pub const MAX_SECONDS: u32 = mbench_presentmon::cmd::MAX_SECONDS;
/// The longest sweep capture (unchanged by FIX2: a sweep window still
/// captures at most 900 s).
pub const SWEEP_MAX_SECONDS: u32 = 900;
/// The persisted file name in `pm\<name>`.
pub const SUMMARY_NAME: &str = "summary.json";

/// Scope 1.3: `(settle_s, seconds)` for a sweep window of `window_minutes`
/// (the spec guarantees ≥ 2 with `presentmon`).
pub fn capture_plan(window_minutes: u32) -> (u32, u32) {
    (SETTLE_S, SWEEP_MAX_SECONDS.min(window_minutes.saturating_mul(60).saturating_sub(60)))
}

/// The test-only timing seam (PV round 5): `settle` and `poll` replace
/// `capture_plan`'s `settle_s` and [`PM_POLL`]; `seconds` is never replaced.
#[cfg(any(test, feature = "testkit"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PmTiming {
    pub settle: Duration,
    pub poll: Duration,
}

// ---------------------------------------------------------------- readiness

/// SR-1F-3 / SR-1F-10 (PV round 5): the pm out dir part of readiness.
/// Read-only: starts no process, creates and deletes nothing, opens query
/// handles only. Codes only (never a path, SID or account).
pub fn pm_dir_ready(host: &HostEnv) -> Result<(), &'static str> {
    let Some(dir) = host.local_appdata.as_ref().map(|la| mbench_detect::config::store_dir(la).join("pm")) else {
        return Err("PM_OUT_DIR_MISSING");
    };
    // P1-6 / d4: PresentMon only reads plain ASCII paths; refuse up front
    // (before any launch) when the default out folder cannot be passed.
    if !mbench_presentmon::cmd::ascii_ok(dir.as_os_str()) {
        return Err("PM_PATH_NOT_ASCII");
    }
    use std::os::windows::fs::MetadataExt;
    match std::fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("PM_OUT_DIR_WEAK_ACL"),
        Ok(m) if !m.is_dir() || m.file_attributes() & 0x400 != 0 => return Err("PM_OUT_DIR_WEAK_ACL"),
        Ok(_) => {}
    }
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Err("PM_OUT_DIR_WEAK_ACL");
    };
    for e in rd {
        let Ok(e) = e else { return Err("PM_OUT_DIR_WEAK_ACL") };
        if e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(".staging-") {
            return Err("PM_STAGING_LEFTOVER");
        }
    }
    match acl::check_pm_out_dir(&dir, OutDirKind::Default) {
        Ok(()) => Ok(()),
        Err(OutDirFail::NotOwned) => Err("PM_OUT_DIR_NOT_OWNED"),
        Err(OutDirFail::WeakAcl { .. }) => Err("PM_OUT_DIR_WEAK_ACL"),
    }
}

/// Scope 1.4: the production readiness check, in this order: `locate` +
/// `verify` (S5a rules; the `VerifiedExe` is dropped when this returns),
/// `perm::check`, `etw::list_mbench` (no leftover mbench session), then
/// [`pm_dir_ready`]. Returns the first failing step's PM code. Read-only.
pub fn pm_readiness(pm: &PmEnv, host: &HostEnv) -> Result<(), &'static str> {
    let exe = mbench_presentmon::locate(None, pm).map_err(|e| e.code())?;
    // P1-6 / a4: refuse a non-ASCII PresentMon exe path up front, not after a
    // full launch. The capture stage keeps its own check as the last line.
    if !mbench_presentmon::cmd::ascii_ok(exe.as_os_str()) {
        return Err("PM_PATH_NOT_ASCII");
    }
    let verified = mbench_presentmon::verify(&exe, pm).map_err(|e| e.code())?;
    drop(verified);
    let p = perm::check();
    if !p.permitted() {
        return Err(p.code());
    }
    // F6: a session of another living process (a test, a second tool) is not
    // a leftover and never blocks this run; own or orphaned ones do.
    match etw::list_mbench().map(|v| etw::leftovers(v, Some(std::process::id()), &etw::owner_alive)) {
        Ok(v) if v.is_empty() => {}
        Ok(_) => return Err("PM_SESSION_LEAKED"),
        Err(_) => return Err("PM_SESSION_QUERY_FAILED"),
    }
    pm_dir_ready(host)
}

// ---------------------------------------------------------------- codes

/// SR-1F-10: capture codes that fail one launch (retried under V1-1's
/// rules). Every `PM_CSV_*` code is per-launch too.
pub const PER_LAUNCH: &[&str] = &[
    "PM_TARGET_AMBIGUOUS",
    "PM_TARGET_IMAGE_REFUSED",
    // Phase 0: the fixed game pid owns no visible game window (it does not
    // present) by world + settle + [`WINDOW_GRACE`].
    "PM_TARGET_NOT_PRESENTING",
    "PM_PID_NOT_FOUND",
    "PM_PID_EXITED",
    "PM_CAPTURE_TOO_SHORT",
    "PM_CAPTURE_INVALID",
    "PM_TIMEOUT",
    "PM_FAILED",
    "PM_QPC_FREQ_INVALID",
    "PM_SUMMARY_INCONSISTENT",
    "PM_PARSE_PANIC",
    // A watcher give-up, a join panic, an evaluate read or parse failure.
    "PM_NOT_CAPTURED",
];

/// Is `code` a per-launch capture failure?
pub fn per_launch(code: &str) -> bool {
    PER_LAUNCH.contains(&code) || code.starts_with("PM_CSV_")
}

/// Does `code` stop the sweep (`PRESENTMON_UNAVAILABLE`)? Every code that
/// is neither `OK` nor per-launch, an unknown one included (fail closed).
pub fn machine_wide(code: &str) -> bool {
    code != "OK" && !per_launch(code)
}

// ---------------------------------------------------------------- watcher

/// What the watcher saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obs {
    /// `spawn::game_pids`: `None` = the process snapshot failed.
    Pids(Option<Vec<u32>>),
    /// The live logs were read: is the world reached in them?
    Logs { world: bool },
    /// A poll interval passed.
    Tick,
    /// The launch tool returned.
    ToolExited,
    /// Phase 0: the window decision for the fixed pid ([`gamewin::pick`]).
    Window(Pick),
}

/// What the driver does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ListPids,
    ReadLogs,
    /// Phase 0: query the fixed pid's top-level windows.
    CheckWindow { pid: u32 },
    Sleep,
    Capture { pid: u32, seconds: u32 },
    Done(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    WaitPid,
    WaitWorld,
    Settle { at: Duration },
    Finished,
}

/// Phase 0: how long after world + settle the candidates may still be
/// without a single presenting window before the watch gives up
/// (`PM_TARGET_NOT_PRESENTING`, or `PM_TARGET_AMBIGUOUS` when more than one
/// candidate presents or a window query failed).
pub const WINDOW_GRACE: Duration = Duration::from_secs(60);

/// The pure watcher state machine (scope 1.5 (a)-(d)).
///
/// LF2-1: the candidate pids are the latest snapshot. More than one
/// candidate (a runner exe plus its game exe) is not a failure: the watch
/// keeps waiting until world + settle, then asks each candidate for its
/// window and captures the single one whose window [`gamewin::pick`] returns
/// `One`. Only when that is still not decided after [`WINDOW_GRACE`] does it
/// end (`PM_TARGET_AMBIGUOUS` with the candidates kept for the diagnostics).
#[derive(Debug, Clone)]
pub struct Watch {
    settle: Duration,
    seconds: u32,
    state: State,
    cands: Vec<u32>,
    /// The window round at or after world + settle: pids still to ask, and the answers.
    pending: Vec<u32>,
    asking: Option<u32>,
    wins: Vec<(u32, Pick)>,
    most: usize,
    /// The diagnostics: when the world was seen, the last window round, and
    /// why the watch ended (a `WATCH_*` reason, see `capture::reason_text`).
    world_at: Option<Duration>,
    last_round: Vec<(u32, Pick)>,
    why: &'static str,
}

impl Watch {
    pub fn new(settle: Duration, seconds: u32) -> Watch {
        Watch { settle, seconds, state: State::WaitPid, cands: Vec::new(), pending: Vec::new(), asking: None, wins: Vec::new(), most: 0, world_at: None, last_round: Vec::new(), why: "" }
    }

    /// The first action of a launch.
    pub fn start(&self) -> Action {
        Action::ListPids
    }

    /// The candidate pids of the latest snapshot.
    pub fn candidates(&self) -> &[u32] {
        &self.cands
    }

    /// The most candidates seen in one snapshot.
    pub fn most_candidates(&self) -> usize {
        self.most
    }

    /// Why the watch ended (empty while it runs or after a capture started).
    pub fn reason(&self) -> &'static str {
        self.why
    }

    /// When the world was seen in the live log (time since the watcher started).
    pub fn world_seen(&self) -> Option<Duration> {
        self.world_at
    }

    /// The last window round: pid and `one` / `none` / `many` / `failed`.
    pub fn window_round(&self) -> Vec<(u32, String)> {
        let src = if self.wins.is_empty() { &self.last_round } else { &self.wins };
        src.iter()
            .map(|(pid, p)| {
                let r = match p {
                    Pick::One(_) => "one",
                    Pick::None => "none",
                    Pick::Many => "many",
                    Pick::Failed => "failed",
                };
                (*pid, r.to_string())
            })
            .collect()
    }

    fn done(&mut self, code: &'static str) -> Action {
        self.state = State::Finished;
        Action::Done(code)
    }

    fn take(&mut self, v: Vec<u32>) {
        self.most = self.most.max(v.len());
        self.cands = v;
    }

    /// Ask the next pending candidate for its window, or end the round.
    fn next_window(&mut self, now: Duration, at: Duration) -> Action {
        if self.pending.is_empty() {
            self.asking = None;
            return self.decide(now, at);
        }
        let pid = self.pending.remove(0);
        self.asking = Some(pid);
        Action::CheckWindow { pid }
    }

    /// The end of one window round at `now`.
    fn decide(&mut self, now: Duration, at: Duration) -> Action {
        let ones: Vec<u32> = self.wins.iter().filter(|(_, p)| matches!(p, Pick::One(_))).map(|(pid, _)| *pid).collect();
        let unsure = self.wins.iter().any(|(_, p)| matches!(p, Pick::Many | Pick::Failed));
        if let ([pid], false) = (ones.as_slice(), unsure) {
            self.state = State::Finished;
            return Action::Capture { pid: *pid, seconds: self.seconds };
        }
        if now < at + WINDOW_GRACE {
            self.last_round = std::mem::take(&mut self.wins);
            return Action::Sleep;
        }
        self.why = "WATCH_NO_SINGLE_WINDOW";
        if ones.len() > 1 || unsure {
            self.done(codes::PM_TARGET_AMBIGUOUS)
        } else {
            self.done(codes::PM_TARGET_NOT_PRESENTING)
        }
    }

    /// One observation at `now` (time since the watcher started).
    pub fn step(&mut self, now: Duration, obs: Obs) -> Action {
        if self.state == State::Finished {
            return Action::Done(codes::PM_NOT_CAPTURED);
        }
        if obs == Obs::ToolExited {
            // (d): the tool exited before the capture.
            self.why = match self.state {
                State::WaitPid => "WATCH_TOOL_EXITED_NO_PROCESS",
                State::WaitWorld => "WATCH_TOOL_EXITED_BEFORE_WORLD",
                State::Settle { at } if now < at => "WATCH_TOOL_EXITED_SETTLING",
                State::Settle { .. } | State::Finished => "WATCH_TOOL_EXITED_NO_WINDOW",
            };
            return self.done(codes::PM_NOT_CAPTURED);
        }
        match (self.state, obs) {
            // (a) Target: a failed snapshot is never "0 pids".
            (_, Obs::Pids(None)) => {
                self.why = "WATCH_SNAPSHOT_FAILED";
                self.done(codes::PM_TARGET_AMBIGUOUS)
            }
            (State::WaitPid, Obs::Pids(Some(v))) => {
                if v.is_empty() {
                    return Action::Sleep;
                }
                self.take(v);
                self.state = State::WaitWorld;
                Action::ReadLogs
            }
            // Log bytes before a pid is seen are never used.
            (State::WaitPid, Obs::Logs { .. }) => Action::Sleep,
            (State::WaitPid | State::WaitWorld, Obs::Tick) => Action::ListPids,
            // One or more candidates: keep waiting for the world.
            (State::WaitWorld, Obs::Pids(Some(v))) => {
                let none = v.is_empty();
                self.take(v);
                if none {
                    Action::Sleep
                } else {
                    Action::ReadLogs
                }
            }
            // (b) World: fixed once; no log read after it.
            (State::WaitWorld, Obs::Logs { world: true }) => {
                self.world_at = Some(now);
                self.state = State::Settle { at: now + self.settle };
                Action::Sleep
            }
            (State::WaitWorld, Obs::Logs { world: false }) => Action::Sleep,
            // (c) At or after world + settle: one window round over the
            // latest candidates (Phase 0: the capture targets only a pid that
            // owns exactly one visible top-level game window).
            (State::Settle { at }, Obs::Pids(Some(v))) => {
                self.take(v);
                if now < at {
                    return Action::Sleep;
                }
                self.wins.clear();
                self.pending = self.cands.clone();
                self.next_window(now, at)
            }
            (State::Settle { at }, Obs::Window(p)) => {
                let Some(pid) = self.asking.take() else { return Action::Sleep };
                self.wins.push((pid, p));
                self.next_window(now, at)
            }
            (State::WaitPid | State::WaitWorld, Obs::Window(_)) => Action::Sleep,
            (State::Settle { .. }, Obs::Logs { .. }) => Action::Sleep,
            (State::Settle { .. }, Obs::Tick) => Action::ListPids,
            (State::Finished, _) | (_, Obs::ToolExited) => Action::Done(codes::PM_NOT_CAPTURED),
        }
    }
}

/// Is the world reached in the live logs (the `meter_fps` rule: a window
/// with `draws ≥ in_world_draws`)? Read through `fsread::read_capped` only
/// (std's shared open, never blocks the tool's writer; SR-1F-6).
pub fn live_world(test_root: &Path) -> bool {
    let logs = test_root.join("logs");
    ["play.log", "play.log.err"].iter().any(|n| {
        let Ok(b) = mbench_detect::fsread::read_capped(&logs.join(n), LOG_CAP) else { return false };
        if b.is_empty() {
            return false;
        }
        let p = mbench_logs::parse_reader(&b[..]);
        let min = p.doc.in_world_draws;
        p.doc.windows.iter().any(|w| w.draws.is_some_and(|d| d >= min))
    })
}

/// One capture request (owned by the watcher thread).
#[derive(Debug, Clone, Copy)]
pub struct CaptureReq<'a> {
    pub pid: u32,
    pub seconds: u32,
    pub launch_id: &'a str,
    pub pm: &'a PmEnv,
    pub roots: &'a [PathBuf],
    /// S2b: the process/image target directory (the test copy, or a runner exe's folder).
    pub target_root: &'a Path,
    pub exe_names: &'a [&'a str],
    /// S2b: exact image paths allowed beside the root/name rule (never a directory).
    pub exact_images: &'a [PathBuf],
    /// FIX4: the watcher's stop flag when [`WatchInput::stop_at_tool_exit`]
    /// (the capture then ends as soon as the launch tool returned).
    pub cancel: Option<&'a AtomicBool>,
}

/// A capture's result: its code (`OK` or a PM code) and, only on `OK`, the
/// `Valid` summary.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureOut {
    pub code: &'static str,
    pub summary: Option<PmSummary>,
    /// V1-8 MO-2: the private series of a valid capture (the sweep ignores it).
    pub series: Option<PmSeries>,
    /// FIX4: why a failed capture failed, counts only (printed by `pack run`).
    pub diag: Option<capture::CaptureDiag>,
}

impl CaptureOut {
    pub fn not_captured() -> CaptureOut {
        CaptureOut { code: codes::PM_NOT_CAPTURED, summary: None, series: None, diag: None }
    }
}

/// The capture call the watcher makes (production: [`capture_production`]).
pub type CaptureFn<'f> = dyn Fn(&CaptureReq<'_>) -> CaptureOut + Send + Sync + 'f;

/// The test seam's boxed capture (`Send + Sync`, shared with the watcher thread).
#[cfg(any(test, feature = "testkit"))]
pub type PmCaptureSeam<'a> = Box<dyn Fn(&CaptureReq<'_>) -> CaptureOut + Send + Sync + 'a>;

/// The test seam's readiness (a PM code on failure).
#[cfg(any(test, feature = "testkit"))]
pub type PmReadySeam<'a> = Box<dyn Fn() -> Result<(), &'static str> + 'a>;

/// What the watcher thread owns (SR-1F-11: owned `Send` values only).
#[derive(Debug, Clone)]
pub struct WatchInput {
    /// The copy whose `logs\play.log` says whether the world is reached (the test copy).
    pub test_root: PathBuf,
    /// S2b: the target process/image directory (the test copy, or a runner exe's folder).
    pub target_root: PathBuf,
    /// S2b: exe names matched under `target_root` (the profile's names, or the runner exe's).
    pub exe_names: Vec<String>,
    /// S2b: exact image paths allowed in addition to `target_root`/`exe_names`
    /// (the runner's child title exe, if any; exact file only).
    pub exact_images: Vec<PathBuf>,
    pub settle: Duration,
    pub poll: Duration,
    pub seconds: u32,
    pub launch: String,
    pub pm: PmEnv,
    pub roots: Vec<PathBuf>,
    /// FIX4: a running capture ends when `stop` is set (the launch tool
    /// returned) instead of after its full `seconds`; the frames up to then
    /// are kept and ingested. A Director pack run sets it (its capture length
    /// is the plan's worst case, up to 60 min); a sweep does not (its capture
    /// fits inside the measured window).
    pub stop_at_tool_exit: bool,
    /// Phase 0: the window query of the fixed pid (production:
    /// [`gamewin::facts_of`]).
    pub windows: WindowQuery,
}

/// Phase 0: the read-only window query (a seam for fixture processes).
pub type WindowQuery = fn(u32) -> Option<Vec<WinFacts>>;

/// Test seam: one candidate game window for any pid (fixture sleepers own no
/// window).
#[cfg(any(test, feature = "testkit"))]
pub fn one_window_fixture(_: u32) -> Option<Vec<WinFacts>> {
    Some(vec![WinFacts { visible: true, auxiliary: false, client_w: 2560, client_h: 1440, mode: gamewin::WinMode::Borderless, foreground: true, minimized: false, same_monitor: true }])
}

/// Sleep up to `d`, waking early when `stop` is set.
fn nap(d: Duration, stop: &AtomicBool) {
    let end = Instant::now() + d;
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= end {
            return;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

/// The watcher driver (scoped thread). Writes nothing; returns the capture
/// result or the code that ended the watch.
pub fn watch(w: &WatchInput, stop: &AtomicBool, capture: &CaptureFn<'_>) -> CaptureOut {
    let t0 = Instant::now();
    let mut m = Watch::new(w.settle, w.seconds);
    let mut act = m.start();
    let mut told = 0usize;
    loop {
        if stop.load(Ordering::SeqCst) && !matches!(act, Action::Done(_) | Action::Capture { .. }) {
            act = m.step(t0.elapsed(), Obs::ToolExited);
        }
        let target = spawn::GameTarget { root: w.target_root.clone(), exe_names: w.exe_names.clone(), exact_images: w.exact_images.clone() };
        let names: Vec<&str> = w.exe_names.iter().map(String::as_str).collect();
        act = match act {
            Action::ListPids => {
                let a = m.step(t0.elapsed(), Obs::Pids(target.pids()));
                // LF2-1: say once (and again when it grows) that several candidates are being watched.
                if m.most_candidates() > 1 && m.most_candidates() > told {
                    told = m.most_candidates();
                    eprintln!("presentmon: {told} candidate processes; waiting for the one that shows the game window");
                }
                a
            }
            Action::ReadLogs => m.step(t0.elapsed(), Obs::Logs { world: live_world(&w.test_root) }),
            Action::CheckWindow { pid } => m.step(t0.elapsed(), Obs::Window(gamewin::pick((w.windows)(pid).as_deref()))),
            Action::Sleep => {
                nap(w.poll, stop);
                m.step(t0.elapsed(), Obs::Tick)
            }
            Action::Capture { pid, seconds } => {
                let cancel = w.stop_at_tool_exit.then_some(stop);
                let asked = t0.elapsed();
                let mut out = capture(&CaptureReq { pid, seconds, launch_id: &w.launch, pm: &w.pm, roots: &w.roots, target_root: &w.target_root, exe_names: &names, exact_images: &w.exact_images, cancel });
                // No silent failure: a failed capture always carries the watch facts.
                if out.code != "OK" {
                    let d = out.diag.get_or_insert_with(capture::CaptureDiag::default);
                    fill_diag(d, &m, t0.elapsed(), "CAPTURE_FAILED");
                }
                // A valid capture keeps its timings too, for a cut that leaves a window without statistics.
                if let Some(d) = out.diag.as_mut() {
                    if out.code == "OK" {
                        d.world_seen_ms = m.world_seen().map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX));
                        d.ended_ms = Some(u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX));
                    }
                    d.capture_started_ms = Some(u64::try_from(asked.as_millis()).unwrap_or(u64::MAX));
                }
                return out;
            }
            Action::Done(code) => {
                // LF2-1: the candidates are kept (pid and image file name), with the reason and timings.
                let mut d = capture::CaptureDiag::default();
                fill_diag(&mut d, &m, t0.elapsed(), if m.reason().is_empty() { "WATCH_ENDED" } else { m.reason() });
                return CaptureOut { code, summary: None, series: None, diag: Some(d) };
            }
        }
    }
}

/// The watch facts of a run without frames: reason, candidates (pid and image
/// file name only), the last window round and the timings.
fn fill_diag(d: &mut capture::CaptureDiag, m: &Watch, elapsed: Duration, reason: &str) {
    if d.reason.is_empty() {
        d.reason = reason.to_string();
    }
    if d.candidates.is_empty() {
        d.candidates = m.candidates().iter().map(|&p| (p, image_file_name(p))).collect();
    }
    d.windows = m.window_round();
    d.world_seen_ms = m.world_seen().map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX));
    d.ended_ms = Some(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
}

/// LF2-1: the image file name of `pid` (never its folder), or `?` when it
/// cannot be read. Query-only access.
pub fn image_file_name(pid: u32) -> String {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: query-only access; the handle is closed below.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return "?".into() };
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: valid handle; sized buffer; `len` in/out.
    let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.is_ok();
    // SAFETY: the handle was opened above and is closed once.
    let _ = unsafe { CloseHandle(h) };
    if !ok {
        return "?".into();
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit(['\\', '/']).next().unwrap_or("?").to_string()
}

/// The production capture (SR-1F-1, SR-1F-4): fresh `locate` + `verify`
/// with the sweep's `PmEnv` (`MBENCH_PRESENTMON` is not re-read) and a
/// fresh `perm::check`, immediately before `run_unpersisted` with the
/// target image rule (`target_root`/`exe_names` plus any exact images). No out
/// dir is written; the summary is returned.
pub fn capture_production(r: &CaptureReq<'_>) -> CaptureOut {
    let Some(launch_id) = SafeToken::new(r.launch_id) else {
        return CaptureOut { code: "PM_LAUNCH_ID_INVALID", summary: None, series: None, diag: None };
    };
    let exe = mbench_presentmon::locate(None, r.pm).and_then(|p| mbench_presentmon::verify(&p, r.pm));
    let perm = perm::check();
    let input = Input { perm, exe, host: &r.pm.host, roots: r.roots, own_pid: std::process::id(), pid: r.pid, seconds: r.seconds, out: None, keep_csv: false, slack: DEFAULT_SLACK, launch_id: Some(launch_id), cancel: r.cancel };
    let res = capture::run_unpersisted(input, ImageRule { root: r.target_root, exe_names: r.exe_names, exact_images: r.exact_images }, &mut OsNonce, &mut RealRunner);
    // A valid capture keeps its counts and run facts (read only when its cut leaves a window without statistics).
    let diag = match (res.diag, &res.summary) {
        (None, Some(s)) if res.report.state == "OK" => Some(capture::CaptureDiag::of_valid(s, res.facts)),
        (d, _) => d,
    };
    CaptureOut { code: res.report.state, summary: res.summary, series: res.series, diag }
}

// ---------------------------------------------------------------- persist

/// SR-1F-9 (runner thread): a `Valid` summary is needle-scanned
/// (`SWEEP_PRIVACY` before any `pm\` write), then `pm\<name>` is created by
/// `durable::create_pm_dir`, re-checked by `durable::check_pm_dir`, and
/// `summary.json` is staged and promoted there through `mbench_detect::out`
/// (an existing file is never replaced).
pub fn persist(paths: &Paths, roots: &[PathBuf], needles: &Needles, sweep_dir: &Path, name: &str, s: &PmSummary) -> Res<()> {
    if !matches!(s.validity, PmValidity::Valid) {
        return refuse(codes::SWEEP_IO, "only a valid capture summary is kept");
    }
    let mut bytes = serde_json::to_vec_pretty(s).map_err(|_| Refusal::new(codes::SWEEP_IO, "serialize"))?;
    bytes.push(b'\n');
    if !needles.self_test(&bytes).is_empty() {
        return refuse(codes::SWEEP_PRIVACY, "the privacy needle scan hit a capture summary; nothing written");
    }
    let dir = durable::create_pm_dir(paths, sweep_dir, name)?;
    durable::check_pm_dir(paths, &dir)?;
    let mut st = mbench_detect::out::create_staging(&dir, roots).map_err(|_| Refusal::new(codes::SWEEP_IO, "pm staging"))?;
    if st.write(SUMMARY_NAME, &bytes).is_err() {
        st.discard();
        return refuse(codes::SWEEP_IO, "pm write");
    }
    st.promote().map(|_| ()).map_err(|_| Refusal::new(codes::SWEEP_IO, "pm promote"))
}
