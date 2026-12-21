// SPDX-License-Identifier: GPL-3.0-or-later
//! The one process-creation module of mbench-ui (SECUI-3), allowlisted in
//! `gates.rs` `s5_14b`. It starts `mbench.exe` with an argument vector from
//! [`crate::args`], two helper programs from the system folder (the clipboard
//! and the folder window), and nothing else.
//!
//! The benchmark run is never killed: no kill-on-close job, no terminate call.
//! Its job object exists only so the game window can be recognised by job
//! membership (SECUI-6). Closing the launcher drops the handles and leaves the
//! run going. Short helper children (setup steps, wizard checks, online
//! helpers, recover, stop request) run through `run_helper_raw` with a timeout
//! and a job object that terminates the helper tree on timeout (kill-on-close
//! for the short helpers; recovery keeps running if the launcher exits, but a
//! timeout still ends the job, so a stuck helper cannot leak an orphan).

use crate::args::{self, Pack};
use crate::host::Host;
use crate::parse::{self, Sensitive};
use crate::session::Shared;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// A job handle used only for membership queries. No limits are set on it.
pub struct Job(pub HANDLE);

// SAFETY: a kernel handle value; the Win32 calls made with it are thread-safe.
unsafe impl Send for Job {}
// SAFETY: as above.
unsafe impl Sync for Job {}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle this module created; closing it ends no process
        // (no kill-on-close limit is ever set).
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A started run.
pub struct Run {
    child: Child,
    pub job: Option<Arc<Job>>,
    pub pid: u32,
    pub shared: Arc<Mutex<Shared>>,
    pub started: std::time::Instant,
    pub started_ms: u64,
    pub pack: Pack,
}

impl Run {
    /// `Some(exit code)` once the child has ended.
    pub fn poll_exit(&mut self) -> Option<u32> {
        self.child.try_wait().ok().flatten().map(|s| s.code().map_or(u32::MAX, |c| c as u32))
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `<GetSystemDirectoryW()>`: the one place helper programs come from.
fn system_dir() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = [0u16; 260];
    // SAFETY: sized buffer.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
}

/// The child environment: the launcher's variables except the PresentMon
/// variable (set only when the box is ticked) and PSModulePath (a PowerShell
/// 7 value breaks Windows PowerShell 5.1's Get-Acl in the tool script).
/// Names match case-insensitively; every other variable is passed unchanged.
fn child_env<I>(vars: I) -> impl Iterator<Item = (OsString, OsString)>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    vars.into_iter().filter(|(k, _)| {
        let name = k.to_string_lossy();
        !name.eq_ignore_ascii_case(args::PRESENTMON_ENV) && !name.eq_ignore_ascii_case("PSModulePath")
    })
}

/// Start `exe` with `argv`: no shell, no console window, its own process
/// group, stdin from NUL, stdout and stderr piped to two reader threads.
fn spawn_exe(exe: &Path, argv: &[OsString], pm_env: Option<&str>, pack: Pack) -> io::Result<Run> {
    let mut cmd = Command::new(exe);
    cmd.args(argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    // The child gets the filtered launcher environment; PresentMon is set
    // only when the box is ticked.
    cmd.env_clear().envs(child_env(std::env::vars_os()));
    if let Some(p) = pm_env {
        cmd.env(args::PRESENTMON_ENV, p);
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    // SAFETY: plain job creation; membership only, no limits are set.
    let job = unsafe { CreateJobObjectW(None, windows::core::PCWSTR::null()) }.ok().map(Job).map(Arc::new);
    if let Some(j) = &job {
        // SAFETY: both handles are valid; the child handle is owned by `child`.
        let _ = unsafe { AssignProcessToJobObject(j.0, HANDLE(child.as_raw_handle())) };
    }
    let shared = Arc::new(Mutex::new(Shared::new(Sensitive::from_env())));
    if let Some(out) = child.stdout.take() {
        let sh = Arc::clone(&shared);
        std::thread::spawn(move || {
            parse::read_lines(out, parse::MAX_LINE, |l| {
                if let Ok(mut s) = sh.lock() {
                    s.on_stdout_line(l);
                }
            });
            if let Ok(mut s) = sh.lock() {
                s.readers_done += 1;
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let sh = Arc::clone(&shared);
        std::thread::spawn(move || {
            parse::read_lines(err, parse::MAX_LINE, |l| {
                if let Ok(mut s) = sh.lock() {
                    s.on_stderr_line(l);
                }
            });
            if let Ok(mut s) = sh.lock() {
                s.readers_done += 1;
            }
        });
    }
    Ok(Run { child, job, pid, shared, started: std::time::Instant::now(), started_ms: now_ms(), pack })
}

/// Test seam: start a stub child exactly like a run (tests only).
#[cfg(test)]
pub fn test_spawn(exe: &Path, args: &[&str], pack: Pack) -> io::Result<Run> {
    let a: Vec<OsString> = args.iter().map(OsString::from).collect();
    spawn_exe(exe, &a, None, pack)
}

/// The exact command line and PresentMon environment of one launch (no process started).
#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub argv: Vec<OsString>,
    pub pm_env: Option<String>,
}

/// Build the launch command line for one entry (or one OL1 session). S2b: frame-time
/// recording is wired for runner runtimes too, so `--runtime` and `--presentmon`
/// travel together when PresentMon is ticked.
#[allow(clippy::too_many_arguments)]
pub fn launch_plan(host: &Host, pack: Pack, parts: &[Pack], presentmon: bool, fx_opt_in: bool, setup: crate::profile::Setup, overlay: bool, quick: bool, runtime: Option<&Path>, bench: Option<&args::Bench>) -> io::Result<LaunchPlan> {
    let mut argv = if parts.is_empty() {
        args::argv_setup(pack, &host.repo_root, presentmon, fx_opt_in, setup).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "args"))?
    } else {
        match args::argv_session(parts, &host.repo_root, presentmon, fx_opt_in, setup) {
            Some(Ok(v)) => v,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "args")),
        }
    };
    // A-22: the run record keeps whether the progress overlay was shown (it is part of the comparability key).
    argv.extend(args::overlay_args(overlay));
    // Quick mode (the Full benchmark's parts only).
    argv.extend(args::quick_args(quick, if parts.is_empty() { pack } else { parts[0] }));
    // T3: the "Run with" pick.
    argv.extend(args::runtime_args(runtime));
    // 0.1.4: the benchmark this launch belongs to (never the unmeasured warm-up).
    argv.extend(args::bench_args(bench));
    let pm_env = args::presentmon_env(&host.config, presentmon);
    Ok(LaunchPlan { argv, pm_env })
}

/// Start `mbench pack run` for an entry of the closed table. The caller has
/// already passed the pre-checks.
#[allow(clippy::too_many_arguments)]
pub fn launch(host: &Host, pack: Pack, presentmon: bool, fx_opt_in: bool, setup: crate::profile::Setup, overlay: bool, quick: bool, runtime: Option<&Path>, bench: Option<&args::Bench>) -> io::Result<Run> {
    let exe = host.mbench_exe.clone().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "mbench.exe"))?;
    let plan = launch_plan(host, pack, &[], presentmon, fx_opt_in, setup, overlay, quick, runtime, bench)?;
    spawn_exe(&exe, &plan.argv, plan.pm_env.as_deref(), pack)
}

/// OL1: start the Full benchmark's parts as ONE launch (`pack run --session ...
/// --probe vs-full`). The run is tagged with the first part; the caller has
/// already passed the pre-checks and [`args::one_launch`].
#[allow(clippy::too_many_arguments)]
pub fn launch_session(host: &Host, parts: &[Pack], presentmon: bool, fx_opt_in: bool, setup: crate::profile::Setup, overlay: bool, quick: bool, runtime: Option<&Path>, bench: Option<&args::Bench>) -> io::Result<Run> {
    let exe = host.mbench_exe.clone().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "mbench.exe"))?;
    let first = *parts.first().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "args"))?;
    let plan = launch_plan(host, first, parts, presentmon, fx_opt_in, setup, overlay, quick, runtime, bench)?;
    spawn_exe(&exe, &plan.argv, plan.pm_env.as_deref(), first)
}

// ---------------------------------------------------------------- helpers
//
// Bounds for helper children (documented so a long copy is not killed early
// while a stuck helper cannot stay alive forever):
// * setup steps (`make-copy`, `install`, `uninstall`, `detect`): 30 minutes;
//   a multi-GB copy or install on a slow disk finishes well inside this.
// * wizard checks (`adopt`, `verdict`, `presentmon`, `ready`): 10 minutes;
//   deleting the copy (`uninstall-copy` with confirm) and discard-partial: 30
//   minutes (many files removed one at a time).
// * online helper (`mbench-fetch` presentmon/update check/download): 10 minutes.
// * diagnostics bundle: 5 minutes.
// * recovery (`mbench recover` waits up to 30 s for the game and up to 120 s
//   for the ViceHook recovery): 180 s.
// * stop request (`mbench pack stop`): 15 s.

pub const SETUP_STEP_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const WIZARD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const BUGGLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const RECOVER_TIMEOUT: Duration = Duration::from_secs(180);
pub const STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// Plain sentence for a helper that ran past its bound and was stopped.
pub const HELPER_TIMEOUT_TEXT: &str = "The step took too long and was stopped. Nothing was left running; try again.";

const HELPER_OUT_CAP: usize = 64 * 1024;

/// One finished helper invocation.
struct HelperOut {
    code: Option<u32>,
    timed_out: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Child pid (read by the timeout-kill tests).
    #[allow(dead_code)]
    pid: u32,
}

fn read_pipe_capped<R: Read + Send + 'static>(mut r: R, cap: usize) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() < cap {
                        let take = (cap - out.len()).min(n);
                        out.extend_from_slice(&buf[..take]);
                    }
                }
            }
        }
        out
    })
}

/// One helper child in its job, right after spawn (smallfix item 9: shared by
/// [`run_helper_raw`] and [`first_start`], so the job, timeout and kill path is
/// written once). With `kill_on_close` the job ends the helper tree when it is
/// dropped; without it only [`HelperChild::stop`] ends the tree.
struct HelperChild {
    child: Child,
    pid: u32,
    job: Option<mbench_sweep::spawn::HelperJob>,
    assigned: bool,
}

impl HelperChild {
    fn spawn(cmd: &mut Command, kill_on_close: bool) -> io::Result<HelperChild> {
        let child = cmd.spawn()?;
        let pid = child.id();
        let job = mbench_sweep::spawn::HelperJob::new(kill_on_close);
        let assigned = job.as_ref().is_some_and(|j| j.assign(HANDLE(child.as_raw_handle())));
        Ok(HelperChild { child, pid, job, assigned })
    }

    /// End the helper tree (the job, or the pid when the job assignment failed),
    /// then wait a short grace for the child; its status when it exited.
    fn stop(&mut self) -> Option<std::process::ExitStatus> {
        match self.job.as_ref() {
            Some(j) if self.assigned => j.terminate(),
            _ => {
                mbench_sweep::spawn::terminate_helper_pid(self.pid);
            }
        }
        let grace = Instant::now() + Duration::from_secs(5);
        loop {
            match self.child.try_wait() {
                Ok(Some(s)) => return Some(s),
                Ok(None) if Instant::now() < grace => std::thread::sleep(Duration::from_millis(15)),
                _ => return None,
            }
        }
    }

    /// Wait for the child until `deadline`, polling every `poll`; past it the
    /// tree is stopped. `(status, timed_out)`.
    fn wait_until(&mut self, deadline: Instant, poll: Duration) -> (Option<std::process::ExitStatus>, bool) {
        loop {
            match self.child.try_wait() {
                Ok(Some(s)) => return (Some(s), false),
                Ok(None) if Instant::now() >= deadline => return (self.stop(), true),
                Ok(None) => std::thread::sleep(poll),
                Err(_) => return (None, false),
            }
        }
    }
}

/// Run one helper child to completion or until `timeout`. The child is put in
/// a kill-on-close job right after spawn (so its descendants cannot outlive
/// it); on timeout the job is terminated, and if the job assignment failed the
/// child's pid is terminated as a fallback. Output pipes are drained on reader
/// threads so a chatty helper never blocks on a full pipe.
fn run_helper_raw(exe: &Path, argv: &[OsString], timeout: Duration, want_out: bool, want_err: bool, kill_on_close: bool) -> io::Result<HelperOut> {
    let mut cmd = Command::new(exe);
    cmd.args(argv).stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    cmd.stdout(if want_out { Stdio::piped() } else { Stdio::null() });
    cmd.stderr(if want_err { Stdio::piped() } else { Stdio::null() });
    let mut h = HelperChild::spawn(&mut cmd, kill_on_close)?;
    let pid = h.pid;
    let out_t = if want_out { h.child.stdout.take().map(|p| read_pipe_capped(p, HELPER_OUT_CAP)) } else { None };
    let err_t = if want_err { h.child.stderr.take().map(|p| read_pipe_capped(p, HELPER_OUT_CAP)) } else { None };
    // On a timeout the tree is stopped; if the child still does not exit within
    // the grace, the readers are not joined.
    let (status, timed_out) = h.wait_until(Instant::now() + timeout, Duration::from_millis(15));
    // Closing the job kills any helper descendant still in it (no orphan).
    drop(h.job.take());
    let finished = status.is_some();
    let stdout = if finished || !want_out { out_t.and_then(|t| t.join().ok()).unwrap_or_default() } else { Vec::new() };
    let stderr = if finished || !want_err { err_t.and_then(|t| t.join().ok()).unwrap_or_default() } else { Vec::new() };
    Ok(HelperOut { code: status.and_then(|s| s.code()).map(|c| c as u32), timed_out, stdout, stderr, pid })
}

/// sgv2d A3: the launcher passes no `--max-minutes`; this is the longest wait the verb
/// then uses by itself (`GENERIC_DEFAULT_MINUTES` = 45 for a generic copy;
/// `DEFAULT_MINUTES` = 30 for larp.exe), the base of the launcher's bound.
pub const FIRST_START_MINUTES: u32 = 45;
/// The verb's own extra wall time beyond that wait (`TOOL_MARGIN` in the mbench first-start module).
const FIRST_START_TOOL_MARGIN: Duration = Duration::from_secs(10 * 60);
/// smallfix item 9: the launcher's bound for the first start, derived from what
/// the verb may take: its wait, its tool margin, its clean-up (as long as a
/// recover, [`RECOVER_TIMEOUT`]) and 7 minutes for its preflight (the saves
/// snapshot) and the restore, so the launcher never ends a verb that is still
/// inside its own bounds (the old fixed 45 minutes left under 3 minutes).
pub const FIRST_START_TIMEOUT: Duration = Duration::from_secs(FIRST_START_MINUTES as u64 * 60 + FIRST_START_TOOL_MARGIN.as_secs() + RECOVER_TIMEOUT.as_secs() + 7 * 60);

/// First start: run `mbench setup first-start` and pass each output line
/// (printable text only) to `on_line` while it runs. The helper is not ended
/// when the launcher closes (the tool ends the game itself); a timeout ends
/// the helper tree. The answer comes from the last `OK:` / `REFUSED` line.
pub fn first_start(host: &Host, on_line: &(dyn Fn(&str) + Sync)) -> WizAnswer {
    let fail = |code: &str, s: &str| WizAnswer { ok: false, code: code.into(), text: s.to_string(), lines: Vec::new() };
    let Some(exe) = host.mbench_exe.clone() else { return fail("NO_MBENCH", "The benchmark tool (mbench.exe) was not found next to this program.") };
    let mut cmd = Command::new(&exe);
    cmd.args(args::first_start_argv()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    let Ok(mut h) = HelperChild::spawn(&mut cmd, false) else { return fail("", "The first start could not be started.") };
    let last: Mutex<Option<String>> = Mutex::new(None);
    let clean = |s: &str| -> String { s.chars().filter(|c| (' '..='~').contains(c)).take(220).collect() };
    let out = h.child.stdout.take();
    let deadline = Instant::now() + FIRST_START_TIMEOUT;
    let timed_out = std::thread::scope(|sc| {
        if let Some(out) = out {
            sc.spawn(|| {
                parse::read_lines(out, parse::MAX_LINE, |l| {
                    let l = clean(l);
                    if l.starts_with("OK: ") || l.starts_with("REFUSED ") {
                        if let Ok(mut s) = last.lock() {
                            *s = Some(l.clone());
                        }
                    }
                    on_line(&l);
                });
            });
        }
        h.wait_until(deadline, Duration::from_millis(100)).1
    });
    drop(h);
    if timed_out {
        return fail("TOOL_TIMEOUT", HELPER_TIMEOUT_TEXT);
    }
    let last = last.into_inner().ok().flatten();
    let (ok, text) = parse_setup_line(last.as_deref());
    let code = last.as_deref().and_then(|l| l.strip_prefix("REFUSED ")).and_then(|r| r.split_once(": ")).map_or("", |(c, _)| c).chars().filter(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit()).take(40).collect();
    WizAnswer { ok, code, text, lines: Vec::new() }
}

/// Defense in depth before starting a benchmark copy: the copy folder may
/// never be, contain or lie inside the dev main install or the configured play
/// install (component-wise, normalized; unnormalisable paths fail closed).
pub fn bench_copy_root_refusal(root: &Path, play_install: Option<&Path>) -> Option<&'static str> {
    let rs = root.to_string_lossy();
    if mbench_sweep::paths::is_main_overlap(&rs) {
        return Some("The benchmark copy cannot be the main game install. Make or use a separate benchmark copy in the setup steps.");
    }
    if let Some(pi) = play_install {
        let ps = pi.to_string_lossy();
        if mbench_sweep::paths::norm(&rs).is_none()
            || mbench_sweep::paths::norm(&ps).is_none()
            || mbench_sweep::paths::is_under_or_eq(&rs, &ps)
            || mbench_sweep::paths::is_under_or_eq(&ps, &rs)
        {
            return Some("The benchmark copy must be a separate folder from your own game install. Make or use a separate benchmark copy in the setup steps.");
        }
    }
    None
}

/// The checks a benchmark copy start must pass (main and play install refused,
/// marked copy, its own exe); `run` is a fake runner in tests. The launcher's
/// first start goes through `mbench setup first-start` ([`first_start`]) only.
pub fn start_bench_copy_with(host: &Host, run: &dyn Fn(&Path, &Path) -> io::Result<()>) -> Result<(), String> {
    let root = host.bench_root();
    if let Some(why) = bench_copy_root_refusal(root, host.config.play_install.as_deref()) {
        return Err(why.to_string());
    }
    let marked = mbench_detect::config::read_marker(root).is_some();
    if !marked || !mbench_detect::fsread::is_plain_dir(root) {
        return Err("Make or use a benchmark copy first in the setup steps.".into());
    }
    // S-GENERIC (G4): a copy recorded with a renamed engine exe (v2 record) starts that exe.
    let name = mbench_vicehook::record::recorded_engine_exe(root, host.env.local_appdata.as_deref()).unwrap_or_else(mbench_runtime::pins::larp_exe_folded);
    let exe = root.join("bin").join(name);
    if mbench_vicehook::verify::check_path(&exe).is_err() || !mbench_detect::fsread::is_plain_file(&exe) {
        return Err("The game program was not found in the benchmark copy. Make the benchmark copy again.".into());
    }
    run(&exe, root).map_err(|_| "The game could not be started from the benchmark copy.".to_string())
}

/// The one-click recovery: runs `mbench recover` (the tool's own recovery
/// from its verified backups: saves snapshot, then sweep marker) and waits for
/// it at most [`RECOVER_TIMEOUT`] (180 s: the tool can wait 30 s for the game
/// plus up to 120 s for the ViceHook recovery). On a timeout the helper child
/// is terminated, never left as an orphan. Returns the refusal code if there
/// was one; no output text is kept.
pub fn recover(host: &Host) -> Result<(), String> {
    recover_with(host, RECOVER_TIMEOUT)
}

/// [`recover`] with an explicit timeout (test seam for short bounds).
pub fn recover_with(host: &Host, timeout: Duration) -> Result<(), String> {
    let exe = host.mbench_exe.clone().ok_or_else(|| "NO_MBENCH".to_string())?;
    recover_cmd(&exe, &args::recover_argv(), timeout)
}

pub(crate) fn recover_cmd(exe: &Path, argv: &[OsString], timeout: Duration) -> Result<(), String> {
    // Recovery keeps running if the launcher window exits (no kill-on-close),
    // but a timeout still terminates its whole job tree (no orphan).
    let out = run_helper_raw(exe, argv, timeout, false, true, false).map_err(|_| "NO_MBENCH".to_string())?;
    if out.timed_out {
        return Err("TOOL_TIMEOUT".into());
    }
    let err = String::from_utf8_lossy(&out.stderr).lines().filter_map(parse::error_code).next_back();
    match (out.code, err) {
        (Some(0), None) => Ok(()),
        (_, Some(c)) => Err(c),
        _ => Err("TOOL_EXIT".into()),
    }
}

/// L2: ask the running pack run to stop after its current scene (`mbench pack
/// stop`, a one-second verb that writes the request file). True on success.
pub fn request_stop(host: &Host) -> bool {
    let Some(exe) = host.mbench_exe.clone() else { return false };
    match run_helper_raw(&exe, &args::stop_argv(), STOP_TIMEOUT, false, false, true) {
        Ok(o) => !o.timed_out && o.code == Some(0),
        Err(_) => false,
    }
}

/// Run one first-time setup step (`mbench setup ...`, a closed table) and wait
/// for it. The copy and install steps can take minutes, so they get a generous
/// [`SETUP_STEP_TIMEOUT`] (30 minutes) in a kill-on-close job. Returns
/// `(ok, sentence)` from the tool's last line (`OK: ...` or `REFUSED CODE: ...`),
/// reduced to plain printable text. No path ever appears in those sentences.
pub fn setup_step(host: &Host, step: args::SetupStep, from: Option<&Path>) -> (bool, String) {
    let fail = |s: &str| (false, s.to_string());
    let Some(exe) = host.mbench_exe.clone() else { return fail("The benchmark tool (mbench.exe) was not found next to this program.") };
    let out = match run_helper_raw(&exe, &step.argv_from(from), SETUP_STEP_TIMEOUT, true, false, true) {
        Ok(o) => o,
        Err(_) => return fail("The setup step could not be started."),
    };
    if out.timed_out {
        return fail(HELPER_TIMEOUT_TEXT);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_setup_line(text.lines().rev().find(|l| l.starts_with("OK: ") || l.starts_with("REFUSED ")))
}

/// Like [`setup_step`], but keeps the refusal code for the online PresentMon fallback.
pub fn setup_step_answer(host: &Host, step: args::SetupStep, from: Option<&Path>) -> WizAnswer {
    let fail = |s: &str| WizAnswer { ok: false, text: s.to_string(), ..WizAnswer::default() };
    let Some(exe) = host.mbench_exe.clone() else { return fail("The benchmark tool (mbench.exe) was not found next to this program.") };
    let out = match run_helper_raw(&exe, &step.argv_from(from), SETUP_STEP_TIMEOUT, true, false, true) {
        Ok(o) => o,
        Err(_) => return fail("The setup step could not be started."),
    };
    if out.timed_out {
        return WizAnswer { ok: false, code: "TOOL_TIMEOUT".into(), text: HELPER_TIMEOUT_TEXT.into(), lines: Vec::new() };
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let last = text.lines().rev().find(|l| l.starts_with("OK: ") || l.starts_with("REFUSED "));
    let (ok, plain) = parse_setup_line(last);
    let code = last.and_then(|l| l.strip_prefix("REFUSED ")).and_then(|r| r.split_once(": ")).map_or("", |(c, _)| c).chars().filter(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit()).take(40).collect();
    WizAnswer { ok, code, text: plain, lines: Vec::new() }
}

/// Remove the unfinished copy folder left by an interrupted make-copy (the
/// clickable cleanup action's helper verb). Nothing is removed when the folder
/// is absent, linked or not plain.
pub fn discard_partial(host: &Host) -> WizAnswer {
    let fail = |s: &str| WizAnswer { ok: false, text: s.to_string(), ..WizAnswer::default() };
    let Some(exe) = host.mbench_exe.clone() else { return fail("The benchmark tool (mbench.exe) was not found next to this program.") };
    let argv: Vec<OsString> = ["setup", "discard-partial"].iter().map(OsString::from).collect();
    let out = match run_helper_raw(&exe, &argv, SETUP_STEP_TIMEOUT, true, false, true) {
        Ok(o) => o,
        Err(_) => return fail("The cleanup step could not be started."),
    };
    if out.timed_out {
        return WizAnswer { ok: false, code: "TOOL_TIMEOUT".into(), text: HELPER_TIMEOUT_TEXT.into(), lines: Vec::new() };
    }
    parse_wizard(&String::from_utf8_lossy(&out.stdout))
}

/// Save import: copy the play install's save into the benchmark copy
/// (`mbench setup import-save`; the install is only read, a save already in
/// the copy is never replaced).
pub fn import_save(host: &Host) -> WizAnswer {
    let fail = |s: &str| WizAnswer { ok: false, text: s.to_string(), ..WizAnswer::default() };
    let Some(exe) = host.mbench_exe.clone() else { return fail("The benchmark tool (mbench.exe) was not found next to this program.") };
    let out = match run_helper_raw(&exe, &args::import_save_argv(), SETUP_STEP_TIMEOUT, true, false, true) {
        Ok(o) => o,
        Err(_) => return fail("The save could not be copied (the step did not start)."),
    };
    if out.timed_out {
        return WizAnswer { ok: false, code: "TOOL_TIMEOUT".into(), text: HELPER_TIMEOUT_TEXT.into(), lines: Vec::new() };
    }
    parse_wizard(&String::from_utf8_lossy(&out.stdout))
}

/// The online helper next to the resolved `mbench.exe` (`mbench-fetch.exe`), when present.
pub fn fetch_helper(host: &Host) -> Option<PathBuf> {
    let exe = host.mbench_exe.as_deref()?;
    let helper = exe.parent()?.join("mbench-fetch.exe");
    mbench_detect::fsread::is_plain_file(&helper).then_some(helper)
}

/// Plain sentence shown when the online helper is not beside the benchmark tool.
/// 0.1.5: it gave PresentMon advice for a missing helper; the fix for a missing helper is a reinstall.
pub const FETCH_NO_HELPER: &str = "The online helper (mbench-fetch.exe) is not next to the benchmark tool, so nothing can be downloaded. Reinstall Medusa Bench, then try again.";

/// Runs the online PresentMon fetch through an injected runner (tests pass a fake
/// instead of starting a process). `helper` None means the helper file is absent.
pub fn run_fetch_with(helper: Option<&Path>, run: &dyn Fn(&Path, &[&str]) -> Option<String>) -> WizAnswer {
    let Some(helper) = helper else {
        return WizAnswer { ok: false, code: "FETCH_HELPER_MISSING".into(), text: FETCH_NO_HELPER.into(), lines: Vec::new() };
    };
    match run(helper, &["presentmon"]) {
        Some(out) => parse_wizard(&out),
        None => WizAnswer { ok: false, code: "FETCH_NOT_STARTED".into(), text: "The online helper could not be started. Nothing was changed.".into(), lines: Vec::new() },
    }
}

/// One-click online PresentMon download (`mbench-fetch.exe presentmon`). It only
/// runs when the user clicks the button; the helper verifies the pinned size and
/// SHA-256 before it writes the file into the tool store.
pub fn fetch_presentmon(host: &Host) -> WizAnswer {
    let helper = fetch_helper(host);
    run_fetch_with(helper.as_deref(), &run_helper_output)
}

fn run_helper_output(exe: &Path, argv: &[&str]) -> Option<String> {
    let a: Vec<OsString> = argv.iter().map(OsString::from).collect();
    let out = run_helper_raw(exe, &a, UPDATE_TIMEOUT, true, false, true).ok()?;
    if out.timed_out {
        return Some("REFUSED FETCH_TIMEOUT: The online helper took too long and was stopped. Nothing was changed.\n".into());
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Environment switch that turns off the launcher's automatic startup update check.
pub const NO_UPDATE_CHECK_ENV: &str = "MBENCH_NO_UPDATE_CHECK";

fn update_check_disabled_from(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_some_and(|x| x == std::ffi::OsStr::new("1"))
}

/// Whether the automatic update check is disabled by environment.
pub fn update_check_disabled() -> bool {
    update_check_disabled_from(std::env::var_os(NO_UPDATE_CHECK_ENV).as_deref())
}

/// Plain sentence shown when the online helper is not beside the launcher.
pub const UPDATE_NO_HELPER: &str = "The online helper (mbench-fetch.exe) is not next to the benchmark tool, so updates cannot be checked.";
/// Plain sentence shown when the helper could not be started.
pub const UPDATE_NOT_STARTED: &str = "The update helper could not be started. Nothing was changed.";

/// The parsed answer of `mbench-fetch update check`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateCheck {
    pub ok: bool,
    pub code: String,
    pub text: String,
    pub current: String,
    pub latest: String,
    pub available: bool,
    pub manual: bool,
    /// Why an available update cannot be installed here by itself (a refusal
    /// code such as `UPDATE_NOT_WRITABLE`), empty otherwise.
    pub manual_reason: String,
    pub zip_url: String,
    pub zip_size: u64,
    pub zip_sha256: String,
    pub notes: String,
    pub notes_url: String,
}

/// The parsed answer of `mbench-fetch update download`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateDownload {
    pub ok: bool,
    pub code: String,
    pub text: String,
    pub latest: String,
    pub saved: String,
    pub already: bool,
    pub sha256: String,
}

fn clean_update(s: &str) -> String {
    s.chars().filter(|c| (' '..='~').contains(c)).take(220).collect()
}

fn update_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().rev().find_map(|l| l.strip_prefix(key))
}

/// Parse detail lines followed by the one `OK:`/`REFUSED` line. Only fixed
/// fields are read; everything else is ignored and text is plain ASCII.
pub fn parse_update_check(text: &str) -> UpdateCheck {
    let w = parse_wizard(text);
    let field = |key: &str| update_field(text, key).map(clean_update);
    let val = |key: &str| field(key).filter(|s| s != "-").unwrap_or_default();
    UpdateCheck {
        ok: w.ok,
        code: w.code,
        text: w.text,
        current: val("current: "),
        latest: val("latest: "),
        available: field("available: ").as_deref() == Some("yes"),
        manual: field("manual: ").as_deref() == Some("yes"),
        manual_reason: val("manual_reason: ").chars().filter(|c| c.is_ascii_uppercase() || *c == '_').take(40).collect(),
        zip_url: val("zip_url: "),
        zip_size: field("zip_size: ").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0),
        zip_sha256: val("zip_sha256: "),
        notes: val("notes: "),
        notes_url: val("notes_url: "),
    }
}

/// Parse the `update download` answer: `saved:` or `already in place:` path
/// plus the final `OK:`/`REFUSED` line.
pub fn parse_update_download(text: &str) -> UpdateDownload {
    let w = parse_wizard(text);
    let field = |key: &str| update_field(text, key).map(clean_update);
    let saved_line = field("saved: ").map(|s| (s, false)).or_else(|| field("already in place: ").map(|s| (s, true)));
    let (saved, already) = saved_line.unwrap_or_default();
    UpdateDownload { ok: w.ok, code: w.code, text: w.text, latest: field("latest: ").unwrap_or_default(), saved, already, sha256: field("sha256: ").unwrap_or_default() }
}

/// A plain `https://` host and path (mirrors the helper's URL rules).
fn parse_https_plain(url: &str) -> Option<(&str, &str)> {
    if url.is_empty() || url.len() > 512 || !url.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') || authority.chars().any(|c| c.is_control()) || authority.contains('\\') {
        return None;
    }
    if !path.starts_with('/') || path.chars().any(|c| (c as u32) < 0x20 || c == '\\' || c == ' ') {
        return None;
    }
    if path.split('/').any(|seg| seg == "." || seg == "..") {
        return None;
    }
    Some((authority, path))
}

/// Releases path of the one GitHub repository whose release links the launcher
/// offers (exact case; must match `UPDATE_RELEASES_PATH` in `mbench_fetch.rs`).
const UPDATE_RELEASES_PATH: &str = "/Medusa-Bench/medusa-bench/releases";

/// True when `url` is a release notes / downloads page this launcher may offer
/// to copy (same hosts and paths the update helper accepts for `notes_url`).
pub fn update_notes_url_ok(url: &str) -> bool {
    if url.is_empty() || url.len() > 512 || !url.bytes().all(|b| (0x20..=0x7e).contains(&b)) || url.contains('?') || url.contains('#') {
        return false;
    }
    let Some((host, path)) = parse_https_plain(url) else { return false };
    if host == "github.com" {
        path.strip_prefix(UPDATE_RELEASES_PATH).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    } else if host == "medusabench.com" {
        path == "/downloads" || path.starts_with("/downloads/")
    } else {
        false
    }
}

fn plain_zip_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.ends_with(".zip")
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn build_tag_ok(tag: &str) -> bool {
    tag.len() <= 64
        && tag.starts_with('v')
        && tag.len() > 1
        && tag[1..].bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

/// True when `url` is an update zip link for `build_tag` this launcher may
/// offer to copy: only the GitHub release asset for that tag (the release
/// tools never publish a zip anywhere else).
pub fn update_zip_url_ok(url: &str, build_tag: &str) -> bool {
    if !build_tag_ok(build_tag) {
        return false;
    }
    let Some((host, path)) = parse_https_plain(url) else { return false };
    if host == "github.com" {
        let prefix = format!("{UPDATE_RELEASES_PATH}/download/{build_tag}/");
        path.strip_prefix(&prefix).is_some_and(plain_zip_name)
    } else {
        false
    }
}

/// Run `update check` through an injected runner (tests pass a fake instead of
/// starting a process). `helper` None means the helper file is absent.
pub fn run_update_check_with(helper: Option<&Path>, run: &dyn Fn(&Path, &[&str]) -> Option<String>) -> UpdateCheck {
    let Some(helper) = helper else {
        return UpdateCheck { ok: false, code: "UPDATE_HELPER_MISSING".into(), text: UPDATE_NO_HELPER.into(), ..UpdateCheck::default() };
    };
    match run(helper, &["update", "check"]) {
        Some(out) => parse_update_check(&out),
        None => UpdateCheck { ok: false, code: "UPDATE_NOT_STARTED".into(), text: UPDATE_NOT_STARTED.into(), ..UpdateCheck::default() },
    }
}

/// Ask the helper whether a newer published build exists (one HTTPS request to
/// medusabench.com; no write).
pub fn update_check(host: &Host) -> UpdateCheck {
    let helper = fetch_helper(host);
    run_update_check_with(helper.as_deref(), &run_helper_output)
}

/// Run `update download` through an injected runner (tests pass a fake instead
/// of starting a process).
pub fn run_update_download_with(helper: Option<&Path>, run: &dyn Fn(&Path, &[&str]) -> Option<String>) -> UpdateDownload {
    let Some(helper) = helper else {
        return UpdateDownload { ok: false, code: "UPDATE_HELPER_MISSING".into(), text: UPDATE_NO_HELPER.into(), ..UpdateDownload::default() };
    };
    match run(helper, &["update", "download"]) {
        Some(out) => parse_update_download(&out),
        None => UpdateDownload { ok: false, code: "UPDATE_NOT_STARTED".into(), text: UPDATE_NOT_STARTED.into(), ..UpdateDownload::default() },
    }
}

/// Download the published update zip into the default updates folder (verified
/// size and SHA-256 by the helper; nothing is run or replaced).
pub fn update_download(host: &Host) -> UpdateDownload {
    let helper = fetch_helper(host);
    run_update_download_with(helper.as_deref(), &run_helper_output)
}

/// The parsed answer of `mbench-fetch update prepare` (download, check and
/// stage the signed update inside the release folder).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdatePrepare {
    pub ok: bool,
    pub code: String,
    pub text: String,
    pub version: String,
}

pub fn parse_update_prepare(text: &str) -> UpdatePrepare {
    let w = parse_wizard(text);
    let version = update_field(text, "version: ").map(clean_update).unwrap_or_default();
    UpdatePrepare { ok: w.ok && !version.is_empty(), code: w.code, text: w.text, version }
}

/// Run `update prepare` through an injected runner (tests pass a fake).
pub fn run_update_prepare_with(helper: Option<&Path>, run: &dyn Fn(&Path, &[&str]) -> Option<String>) -> UpdatePrepare {
    let Some(helper) = helper else {
        return UpdatePrepare { ok: false, code: "UPDATE_HELPER_MISSING".into(), text: UPDATE_NO_HELPER.into(), ..UpdatePrepare::default() };
    };
    match run(helper, &["update", "prepare"]) {
        Some(out) => parse_update_prepare(&out),
        None => UpdatePrepare { ok: false, code: "UPDATE_NOT_STARTED".into(), text: UPDATE_NOT_STARTED.into(), ..UpdatePrepare::default() },
    }
}

/// Download, verify and stage the signed update (the helper is the only
/// program that uses the network; nothing in use is replaced).
pub fn update_prepare(host: &Host) -> UpdatePrepare {
    let helper = fetch_helper(host);
    run_update_prepare_with(helper.as_deref(), &run_helper_output)
}

/// What the launcher found about updates when it started.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateStartup {
    /// A plain sentence when an interrupted update was finished or undone.
    pub recovered: Option<String>,
    /// The helper's one-line result of the last switch (`OK <version>` or `REFUSED <CODE>: <text>`).
    pub last_result: Option<String>,
    /// The version of a verified update waiting for "Restart to update".
    pub ready: Option<String>,
    /// F1: `recovered` must be shown as the launcher's main message: the
    /// recovery could not finish (it is tried again at the next start), or
    /// the folder was incomplete (no `app\`) until the recovery ran, so this
    /// launcher has to be started again to find its files.
    pub urgent: bool,
}

/// The release folder this launcher runs from and this account's update
/// record folder (`None` in a developer checkout or without a user folder).
fn update_install(host: &Host) -> Option<(mbench_update::stage::Install, PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let inst = mbench_update::stage::Install::of_launcher(&exe).ok()?;
    let record = mbench_update::state::record_dir(host.env.local_appdata.as_deref()?);
    Some((inst, record, exe))
}

/// At start: remove the private helper copy, finish or undo an interrupted
/// switch, read the helper's last result once, and find a staged update.
pub fn update_startup(host: &Host) -> UpdateStartup {
    let (Ok(exe), Some(la)) = (std::env::current_exe(), host.env.local_appdata.as_deref()) else { return UpdateStartup::default() };
    update_startup_at(&exe, &mbench_update::state::record_dir(la))
}

/// [`update_startup`] for the launcher at `exe` and the record folder
/// `record` (test seam). F1: a folder that is not in the release shape but
/// holds the journal of an interrupted switch (for example no `app\` after a
/// stop between the two moves of that folder) is recovered too.
pub(crate) fn update_startup_at(exe: &Path, record: &Path) -> UpdateStartup {
    use mbench_update::stage::Install;
    use mbench_update::switch::Recovered;
    let Some(root) = Install::launcher_root(exe) else { return UpdateStartup::default() };
    let (inst, incomplete) = match Install::at(root) {
        Ok(i) => (i, false),
        Err(_) => match Install::for_recovery(root) {
            Ok(i) => (i, true),
            Err(_) => return UpdateStartup::default(),
        },
    };
    let _ = mbench_update::stage::drop_private_helper(record);
    let (recovered, urgent) = match mbench_update::switch::recover(&inst) {
        Ok(Recovered::Nothing) => (None, false),
        Ok(Recovered::RolledBack) => (Some("An interrupted update was undone; the previous version is in place.".to_string()), false),
        Ok(Recovered::Completed) => (Some("An interrupted update was finished.".to_string()), false),
        Err(r) => (Some(r.text), true),
    };
    let last_result = mbench_update::state::take_result(record);
    // Only a folder in the release shape is offered a staged update.
    let Ok(inst) = Install::at(root) else { return UpdateStartup { recovered, last_result, ready: None, urgent: true } };
    if incomplete {
        let text = format!("{} Close Medusa Bench and start it again to use it.", recovered.unwrap_or_default()).trim_start().to_string();
        return UpdateStartup { recovered: Some(text), last_result, ready: None, urgent: true };
    }
    let ready = match mbench_update::stage::staged_ready(&inst, &mbench_update::keys::trusted(), env!("CARGO_PKG_VERSION"), record) {
        Ok(Some(s)) => Some(s.manifest.version),
        Ok(None) => None,
        Err(_) => {
            // Older than this version, broken or not signed: never offered.
            let _ = mbench_update::stage::discard_staged(&inst);
            None
        }
    };
    UpdateStartup { recovered, last_result, ready, urgent }
}

/// "Restart to update": start the switch helper (a private, hash-checked
/// copy of the staged `mbench-fetch.exe`) that waits for this launcher to
/// close. `Err` holds the refusal code and plain sentence; nothing changed.
pub fn start_update_switch(host: &Host) -> Result<(), (String, String)> {
    let Some((inst, record, exe)) = update_install(host) else {
        return Err(("UPDATE_NOT_INSTALLED".into(), "This copy of Medusa Bench is not a release folder, so it cannot update itself.".into()));
    };
    mbench_update::stage::start_switch(&inst, &record, &mbench_update::keys::trusted(), env!("CARGO_PKG_VERSION"), &exe).map(|_| ()).map_err(|r| (r.code.to_string(), r.text))
}

/// G8: the answer of one wizard command: ok, the refusal code (empty when ok), the plain sentence and
/// the detail lines (`GPU: ...`, `Driver: ...`, `Preset: ...` of the Ready check).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WizAnswer {
    pub ok: bool,
    pub code: String,
    pub text: String,
    pub lines: Vec<String>,
}

/// Bound for one wizard command: deleting the copy removes files one at a
/// time, so it gets the same 30-minute bound as a copy; the other checks get
/// the 10-minute wizard bound.
fn wizard_timeout(cmd: &args::WizardCmd) -> Duration {
    match cmd {
        args::WizardCmd::RemoveGo(_) => SETUP_STEP_TIMEOUT,
        _ => WIZARD_TIMEOUT,
    }
}

/// Run one wizard command through `mbench.exe`.
pub fn wizard(host: &Host, cmd: &args::WizardCmd) -> WizAnswer {
    let fail = |s: &str| WizAnswer { text: s.to_string(), ..WizAnswer::default() };
    let Some(argv) = cmd.argv() else { return fail("That value is not allowed.") };
    let Some(exe) = host.mbench_exe.clone() else { return fail("The benchmark tool (mbench.exe) was not found next to this program.") };
    let out = match run_helper_raw(&exe, &argv, wizard_timeout(cmd), true, false, true) {
        Ok(o) => o,
        Err(_) => return fail("The step could not be started."),
    };
    if out.timed_out {
        return WizAnswer { ok: false, code: "TOOL_TIMEOUT".into(), text: HELPER_TIMEOUT_TEXT.into(), lines: Vec::new() };
    }
    parse_wizard(&String::from_utf8_lossy(&out.stdout))
}

/// S-TESTER-UI: run one consent-card step (`mbench setup record-copy`, with
/// `--accept <code>` only for the card's click) through the same hardened
/// helper path as the other `mbench setup` verbs (kill-on-close job, bounded
/// time and output). The answer keeps the code and the named differences
/// only; the child's sentences are never shown.
pub fn record_copy(host: &Host, cmd: &args::RecordCmd) -> crate::consent::Answer {
    let Some(exe) = host.mbench_exe.clone() else { return crate::consent::Answer::Failed };
    match run_helper_raw(&exe, &cmd.argv(), WIZARD_TIMEOUT, true, false, true) {
        Ok(o) if !o.timed_out => crate::consent::parse(&String::from_utf8_lossy(&o.stdout)),
        _ => crate::consent::Answer::Failed,
    }
}

/// Run the existing `mbench bugbundle` on `run_dir`, writing a new zip in that folder. Returns the zip path.
pub fn bugbundle(host: &Host, run_dir: &Path) -> Result<PathBuf, String> {
    let Some(exe) = host.mbench_exe.clone() else { return Err("The benchmark tool (mbench.exe) was not found next to this program.".into()) };
    let out = run_dir.join(crate::pages::bundle_name(run_dir));
    let argv: Vec<OsString> = vec!["bugbundle".into(), run_dir.as_os_str().to_owned(), "--out".into(), out.as_os_str().to_owned()];
    match run_helper_raw(&exe, &argv, BUGGLE_TIMEOUT, false, false, true) {
        Ok(o) if !o.timed_out && o.code == Some(0) && out.is_file() => Ok(out),
        Ok(o) if o.timed_out => Err("The diagnostics tool took too long and was stopped. Nothing was written.".into()),
        Ok(_) => Err("The diagnostics bundle was refused (nothing was written). Open the logs folder and attach the log by hand.".into()),
        Err(_) => Err("The diagnostics tool could not be started.".into()),
    }
}

/// The wizard answer from the tool's output: detail lines, then one `OK: ...` or `REFUSED CODE: ...` line.
pub fn parse_wizard(text: &str) -> WizAnswer {
    // 260: the longest setup sentence (save import's same-name refusal with a
    // 48-character program name) is shown whole.
    let clean = |s: &str| -> String { s.chars().filter(|c| (' '..='~').contains(c)).take(260).collect() };
    let last = text.lines().rev().find(|l| l.starts_with("OK: ") || l.starts_with("REFUSED "));
    let lines: Vec<String> = text.lines().filter(|l| ["GPU: ", "Driver: ", "Preset: "].iter().any(|p| l.starts_with(p))).map(clean).collect();
    match last {
        Some(l) if l.starts_with("OK: ") => WizAnswer { ok: true, code: String::new(), text: clean(&l[4..]), lines },
        Some(l) => {
            let (head, t) = l.split_once(": ").unwrap_or((l, "The step was refused."));
            let code: String = head.trim_start_matches("REFUSED ").chars().filter(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit()).take(40).collect();
            WizAnswer { ok: false, code, text: clean(t), lines }
        }
        None => WizAnswer { ok: false, code: String::new(), text: "The step did not finish. Nothing was changed that you need to undo.".to_string(), lines },
    }
}

/// The confirm word in a `CONFIRM_NEEDED` sentence ("... with the confirm word abcd1234 to go ahead.").
pub fn confirm_word_of(text: &str) -> Option<String> {
    let w = text.split_once("confirm word ")?.1.split_whitespace().next()?.trim_end_matches('.');
    args::valid_confirm_word(w).then(|| w.to_string())
}

/// The plain result of a setup step from its last output line.
pub fn parse_setup_line(line: Option<&str>) -> (bool, String) {
    let clean = |s: &str| -> String { s.chars().filter(|c| (' '..='~').contains(c)).take(220).collect() };
    match line {
        Some(l) if l.starts_with("OK: ") => (true, clean(&l[4..])),
        Some(l) => {
            let code = l.strip_prefix("REFUSED ").and_then(|r| r.split_once(": ")).map_or("", |(c, _)| c);
            let en = crate::errors::entry(code);
            if en.known && !code.is_empty() {
                return (false, format!("{}. {}", en.what.trim_end_matches('.'), en.fix));
            }
            (false, clean(l.split_once(": ").map_or("The step was refused.", |(_, t)| t)))
        }
        None => (false, "The step did not finish. Nothing was changed that you need to undo.".to_string()),
    }
}

/// 0.1.2: open the folder of a file the user saved, with that file selected
/// (`explorer.exe /select,"<path>"` from the Windows folder): only an existing
/// plain file on a local drive, never a UNC path.
pub fn select_in_folder(file: &Path) -> bool {
    let Some(s) = file.to_str() else { return false };
    if s.starts_with(r"\\") || s.contains('"') || !file.is_absolute() || !mbench_detect::fsread::is_plain_file(file) {
        return false;
    }
    let Some(sys) = system_dir() else { return false };
    let Some(win) = sys.parent() else { return false };
    Command::new(win.join("explorer.exe")).raw_arg(format!("/select,\"{s}\"")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn().is_ok()
}

/// Open a results folder in Explorer: only a local plain directory on a fixed
/// drive (SECUI-8), through the system folder's `explorer.exe`; never a file,
/// never a UNC path.
pub fn open_folder(dir: &Path) -> bool {
    let Some(s) = dir.to_str() else { return false };
    if s.starts_with(r"\\") || mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return false;
    }
    let Some(arg) = folder_arg(s) else { return false };
    let Some(sys) = system_dir() else { return false };
    // Explorer lives in the Windows folder, the parent of the system folder.
    let Some(win) = sys.parent() else { return false };
    Command::new(win.join("explorer.exe")).raw_arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn().is_ok()
}

/// 0.1.3: Explorer's command line for a folder, always in quotes (as
/// [`select_in_folder`] does): unquoted, Explorer splits a folder name at `,`
/// or `=`. A path holding a quote is refused.
fn folder_arg(s: &str) -> Option<String> {
    (!s.contains('"')).then(|| format!("\"{s}\""))
}

/// Open one of the launcher's own fixed web addresses (`weblink`) in the
/// default browser. Only a compile-time `https://` address on one of the
/// project's hosts is taken (see [`web_url_ok`]).
pub fn open_web(url: &'static str) -> bool {
    open_checked_web(url)
}

/// The longest address the launcher hands to the browser, in bytes.
const WEB_URL_MAX: usize = 512;

/// The hosts the launcher ever opens in the browser.
const WEB_HOSTS: [&str; 4] = ["medusabench.com", "github.com", "fluxer.gg", "ko-fi.com"];

/// An address the launcher may hand to the browser: `https://`, a host from
/// [`WEB_HOSTS`] (exact, lower case), then a path and an optional query made
/// only of letters, digits and `. - _ / ? =`. No spaces, quotes, `&`, `#`,
/// `@`, `%`, `..`, backslashes or control characters, and at most
/// [`WEB_URL_MAX`] bytes.
fn web_url_ok(url: &str) -> bool {
    if url.len() > WEB_URL_MAX {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let (host, tail) = rest.split_once('/').map_or((rest, ""), |(h, t)| (h, t));
    WEB_HOSTS.contains(&host) && !tail.contains("..") && tail.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'/' | b'_' | b'?' | b'='))
}

/// Open the upload approval page for one approval code: the address is built
/// here, `https://medusabench.com/device?code=<code>`, and only from a code
/// that passes [`crate::upload::code_ok`] (8 characters `[a-z2-7]`). No other
/// caller-supplied address is opened.
pub fn open_upload_approval(code: &str) -> bool {
    let Some(url) = crate::upload::device_url(code) else { return false };
    open_checked_web(&url)
}

/// Open one uploaded result: only an address of the exact form the helper
/// prints, `https://medusabench.com/r/<26 characters [a-z2-7]>`.
pub fn open_upload_result(url: &str) -> bool {
    if !crate::upload::result_url_ok(url) {
        return false;
    }
    open_checked_web(url)
}

/// The one way the launcher opens a web page: the shell's "open" verb on a
/// checked address, so Windows starts the default browser with it.
///
/// 0.1.3: this used to start `explorer.exe <url>`. Explorer reads `=` and `,`
/// in its command line as switch separators, so the approval address
/// (`/device?code=...`) reached it in pieces and it opened the Documents
/// folder instead of the browser. The address is never given to cmd or
/// explorer.exe now. Tests never start a browser (the check result is
/// returned).
fn open_checked_web(url: &str) -> bool {
    if !web_url_ok(url) {
        return false;
    }
    if cfg!(test) {
        return true;
    }
    shell_open_web(url)
}

/// Hand a checked address to the default browser (the ignored live probe
/// test calls it directly; everything else goes through the checks above).
fn shell_open_web(url: &str) -> bool {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !web_url_ok(url) {
        return false;
    }
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: COM is initialised on this thread for the call (the shell may
    // use it) and released after; `wide` is NUL-terminated and outlives the
    // call; the other strings are static or null. The result is an
    // HINSTANCE-typed code: above 32 means the shell accepted the address.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if init {
            CoUninitialize();
        }
        r.0 as usize > 32
    }
}

// ---------------------------------------------------------------- upload
//
// The launcher has no network code: an upload is `mbench-fetch.exe upload
// --file <path>` (the helper beside `mbench.exe`), started only after the
// person clicked Upload in the share window's consent. Its stdout is read
// strictly by `upload::read_answer`; stderr is not read. Its stdin is a pipe
// the launcher holds open and never writes to: when the launcher ends (also by
// a crash), the pipe closes and the helper stops by itself unless the upload
// is already approved, in which case it finishes and saves the delete keys
// (L5; the helper also has its own hard deadline).

/// The launcher's bound for an upload that is not approved yet: the longest approval
/// code (900 s) plus the session request, with room to spare. Past it a helper that is
/// still waiting for its approval is stopped. An approved helper is never stopped: it
/// sends up to [`UPLOAD_MAX_FILES`] files under its own hard deadline (35 minutes, see
/// `UPLOAD_HARD_DEADLINE` in `mbench_fetch.rs`); past this bound the window only says
/// it is taking longer (`Progress::overdue`).
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// After Cancel, how long the watcher waits for an `APPROVED` line already
/// written before it ends the helper.
const UPLOAD_CANCEL_GRACE: Duration = Duration::from_millis(200);

/// How long the launcher stays (window hidden) after it was closed while an
/// approved upload is sending, so the helper can finish and save the delete key.
/// One send is bounded by the helper's own network timeouts (about 75 s).
pub const UPLOAD_EXIT_WAIT: Duration = Duration::from_secs(120);

/// Plain sentences for an upload that could not start.
pub const UPLOAD_NO_HELPER: &str = "The online helper (mbench-fetch.exe) is not next to the benchmark tool, so nothing can be uploaded.";
pub const UPLOAD_NOT_STARTED: &str = "The online helper could not be started. Nothing was sent.";
pub const UPLOAD_BAD_FILE: &str = "The share file is not in a folder the online helper can read. Nothing was sent.";

/// The variables the upload helper gets (names match case-insensitively).
/// Its folders (store, runs folder, privacy check) come from these; nothing
/// else of the launcher's environment (proxies, PATH, tool knobs) is passed.
const UPLOAD_ENV_KEEP: [&str; 12] = ["SystemRoot", "SystemDrive", "windir", "LOCALAPPDATA", "APPDATA", "USERPROFILE", "USERNAME", "USERDOMAIN", "COMPUTERNAME", "TEMP", "TMP", "ProgramData"];

fn upload_env<I>(vars: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    vars.into_iter().filter(|(k, _)| UPLOAD_ENV_KEEP.iter().any(|n| k.to_string_lossy().eq_ignore_ascii_case(n))).collect()
}

/// Most share files one upload carries (the helper's limit: one run of up to six parts).
/// 0.1.5: one source: the reader's copy of the helper's cap, which a test ties to the helper.
pub const UPLOAD_MAX_FILES: usize = crate::upload::HELPER_MAX_FILES;

/// The helper's command line for the share files of one run, exactly as it
/// documents: `upload --file <path> [--file <path> ...]` (0.1.2: every part of
/// a one-launch run, 1 to [`UPLOAD_MAX_FILES`] files). Only absolute local
/// paths to distinct `result.lbshare` files are passed (no UNC or device path).
pub fn upload_argv(files: &[PathBuf]) -> Option<Vec<OsString>> {
    if files.is_empty() || files.len() > UPLOAD_MAX_FILES {
        return None;
    }
    let mut argv = vec![OsString::from("upload")];
    for (i, file) in files.iter().enumerate() {
        let s = file.to_str()?;
        if !file.is_absolute() || s.starts_with(r"\\") || file.file_name()?.to_str()? != format!("result.{}", mbench_score::share::EXT) {
            return None;
        }
        if files[..i].iter().any(|f| f.to_string_lossy().eq_ignore_ascii_case(s)) {
            return None;
        }
        argv.push(OsString::from("--file"));
        argv.push(file.as_os_str().to_owned());
    }
    Some(argv)
}

/// One running upload helper. Dropping it asks the supervisor to stop the
/// helper; [`UploadRun::cancel`] does the same at once. Both only work before
/// `APPROVED`: from then on the helper is always left to finish.
pub struct UploadRun {
    pub pid: u32,
    pub progress: Arc<Mutex<crate::upload::Progress>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

impl UploadRun {
    /// Stop this helper (its job: the helper and anything it started, nothing
    /// else) unless it is already approved and sending.
    pub fn cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// A copy of what the helper has said so far.
    pub fn snapshot(&self) -> crate::upload::Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// Approved and still sending: the launcher must not end it.
    pub fn sending(&self) -> bool {
        self.progress.lock().is_ok_and(|p| p.approved && !p.done)
    }
}

impl Drop for UploadRun {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Tests: [`spawn_upload_n`] for one file.
#[cfg(test)]
pub(crate) fn spawn_upload(exe: &Path, argv: &[OsString], timeout: Duration) -> io::Result<UploadRun> {
    spawn_upload_n(exe, argv, timeout, 1)
}

/// Start the upload of one run's share files with the helper beside `mbench.exe`.
pub fn start_upload(host: &Host, files: &[PathBuf]) -> Result<UploadRun, &'static str> {
    let helper = fetch_helper(host).ok_or(UPLOAD_NO_HELPER)?;
    let argv = upload_argv(files).ok_or(UPLOAD_BAD_FILE)?;
    spawn_upload_n(&helper, &argv, UPLOAD_TIMEOUT, files.len()).map_err(|_| UPLOAD_NOT_STARTED)
}

/// Start `exe argv` as an upload helper: no shell, no window, stdin a pipe
/// the supervisor holds open (its end tells the helper the launcher is gone),
/// stdout piped to the strict reader, stderr discarded, the allowlisted
/// environment only, in a job without kill-on-close: an approved helper must
/// outlive a launcher that dies, so it can save the delete keys (L5); before
/// approval the helper ends itself when the stdin pipe closes. A supervisor
/// thread stops the job on Cancel, on a contract break and past `timeout`
/// (all before approval only), then writes the final word into the progress.
/// 0.1.4: `files` is the number of share files sent (the helper prints one `RESULT`
/// line per file; the reader expects exactly that many).
pub(crate) fn spawn_upload_n(exe: &Path, argv: &[OsString], timeout: Duration, files: usize) -> io::Result<UploadRun> {
    use crate::upload::{read_answer, Finish, Progress};
    use std::sync::atomic::{AtomicBool, Ordering};
    let progress = Arc::new(Mutex::new(Progress::expecting(files)));
    let cancel = Arc::new(AtomicBool::new(false));
    let (p, c) = (Arc::clone(&progress), Arc::clone(&cancel));
    let (exe, argv) = (exe.to_path_buf(), argv.to_vec());
    // The job handle stays on the supervisor thread that creates it.
    let (tx, rx) = std::sync::mpsc::channel::<io::Result<u32>>();
    std::thread::spawn(move || {
        let mut cmd = Command::new(&exe);
        cmd.args(&argv).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        cmd.env_clear().envs(upload_env(std::env::vars_os()));
        let mut h = match HelperChild::spawn(&mut cmd, false) {
            Ok(h) => h,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        match h.child.stdout.take() {
            Some(out) => {
                let p2 = Arc::clone(&p);
                std::thread::spawn(move || read_answer(out, &p2));
            }
            None => {
                if let Ok(mut g) = p.lock() {
                    g.reader_done = true;
                }
            }
        }
        // Held (never written) until this supervisor ends or the launcher dies.
        let _launcher_alive = h.child.stdin.take();
        let _ = tx.send(Ok(h.pid));
        let deadline = Instant::now() + timeout;
        // (contract broken, approved): once `APPROVED` has arrived the helper is
        // sending and saving the delete key, so it is never ended from here.
        let state = || p.lock().map_or((true, false), |g| (g.broken(), g.approved));
        let (how, status) = loop {
            match h.child.try_wait() {
                Ok(Some(s)) => break (Finish::Exited, Some(s)),
                Ok(None) => {}
                Err(_) => break (Finish::Exited, None),
            }
            let (broken, approved) = state();
            if !approved && c.load(Ordering::SeqCst) {
                // An APPROVED line already written may still be on its way to the
                // reader: look once more after a short grace.
                std::thread::sleep(UPLOAD_CANCEL_GRACE);
                if !state().1 {
                    break (Finish::Cancelled, h.stop());
                }
            }
            if broken && !approved {
                break (Finish::Exited, h.stop());
            }
            if Instant::now() >= deadline {
                if !approved {
                    break (Finish::TimedOut, h.stop());
                }
                if let Ok(mut g) = p.lock() {
                    g.overdue = true;
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        // The job has no kill-on-close (see above). Once the helper itself has
        // exited, ending the job removes anything it left behind, so the pipe
        // closes; a helper still running is never ended here.
        if let Some(j) = h.job.take() {
            if h.assigned && matches!(h.child.try_wait(), Ok(Some(_))) {
                j.terminate();
            }
        }
        // The last lines may still be in the pipe: give the reader a short bound.
        let wait = Instant::now() + Duration::from_secs(3);
        while !p.lock().map_or(true, |g| g.reader_done) && Instant::now() < wait {
            std::thread::sleep(Duration::from_millis(15));
        }
        if let Ok(mut g) = p.lock() {
            g.finish(how, status.and_then(|s| s.code()));
        }
    });
    let pid = rx.recv().map_err(|_| io::Error::other("upload helper thread"))??;
    Ok(UploadRun { pid, progress, cancel })
}

/// 0.1.6: how long the launcher lets a remove run. The helper sends one request per id
/// it was not yet told about (usually one), each bounded by its network timeouts (about 75 s).
pub const REMOVE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const REMOVE_NOT_STARTED: &str = "The online helper could not be started. Nothing was removed.";
pub const REMOVE_NO_HELPER: &str = "The online helper (mbench-fetch.exe) is not next to the benchmark tool, so nothing can be removed. Reinstall Medusa Bench, then try again.";
pub const REMOVE_NO_IDS: &str = "This benchmark has no upload recorded on this PC, so there is nothing to remove from here.";

/// 0.1.6: the helper's command line to remove results: `delete --id <id> [--id <id> ...]`,
/// 1 to [`crate::online::REMOVE_MAX_IDS`] distinct ids of 26 characters `[a-z2-7]`.
pub fn takedown_argv(ids: &[String]) -> Option<Vec<OsString>> {
    if ids.is_empty() || ids.len() > crate::online::REMOVE_MAX_IDS {
        return None;
    }
    let mut argv = vec![OsString::from("delete")];
    for (i, id) in ids.iter().enumerate() {
        let ok = id.len() == 26 && id.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b));
        if !ok || ids[..i].contains(id) {
            return None;
        }
        argv.push(OsString::from("--id"));
        argv.push(OsString::from(id));
    }
    Some(argv)
}

/// One running delete helper.
pub struct RemoveRun {
    pub pid: u32,
    pub progress: Arc<Mutex<crate::online::RemoveProgress>>,
}

impl RemoveRun {
    pub fn snapshot(&self) -> crate::online::RemoveProgress {
        self.progress.lock().map(|p| p.clone()).unwrap_or_default()
    }
}

/// Start removing `ids` from the site with the helper beside `mbench.exe`.
pub fn start_remove(host: &Host, ids: &[String]) -> Result<RemoveRun, &'static str> {
    let helper = fetch_helper(host).ok_or(REMOVE_NO_HELPER)?;
    let argv = takedown_argv(ids).ok_or(REMOVE_NO_IDS)?;
    spawn_remove(&helper, &argv, REMOVE_TIMEOUT).map_err(|_| REMOVE_NOT_STARTED)
}

/// Start `exe argv` as a delete helper: no shell, no window, stdin closed, stdout piped to
/// the strict reader, stderr discarded, the allowlisted environment only. A supervisor stops
/// it past `timeout`, then writes the final word into the progress.
pub(crate) fn spawn_remove(exe: &Path, argv: &[OsString], timeout: Duration) -> io::Result<RemoveRun> {
    use crate::online::{read_takedown_answer, RemoveProgress};
    let progress = Arc::new(Mutex::new(RemoveProgress::default()));
    let p = Arc::clone(&progress);
    let (exe, argv) = (exe.to_path_buf(), argv.to_vec());
    let (tx, rx) = std::sync::mpsc::channel::<io::Result<u32>>();
    std::thread::spawn(move || {
        let mut cmd = Command::new(&exe);
        cmd.args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        cmd.env_clear().envs(upload_env(std::env::vars_os()));
        let mut h = match HelperChild::spawn(&mut cmd, true) {
            Ok(h) => h,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        match h.child.stdout.take() {
            Some(out) => {
                let p2 = Arc::clone(&p);
                std::thread::spawn(move || read_takedown_answer(out, &p2));
            }
            None => {
                if let Ok(mut g) = p.lock() {
                    g.reader_done = true;
                }
            }
        }
        let _ = tx.send(Ok(h.pid));
        let (status, timed_out) = h.wait_until(Instant::now() + timeout, Duration::from_millis(40));
        let wait = Instant::now() + Duration::from_secs(3);
        while !p.lock().map_or(true, |g| g.reader_done) && Instant::now() < wait {
            std::thread::sleep(Duration::from_millis(15));
        }
        if let Ok(mut g) = p.lock() {
            g.finish(if timed_out { None } else { status.and_then(|s| s.code()) });
        }
    });
    let pid = rx.recv().map_err(|_| io::Error::other("remove helper thread"))??;
    Ok(RemoveRun { pid, progress })
}

/// Put ASCII `text` on the clipboard through the system folder's `clip.exe`.
pub fn copy_text(text: &str) -> bool {
    let Some(sys) = system_dir() else { return false };
    let Ok(mut c) = Command::new(sys.join("clip.exe")).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn() else { return false };
    let wrote = c.stdin.take().is_some_and(|mut i| i.write_all(text.replace('\n', "\r\n").as_bytes()).is_ok());
    c.wait().is_ok_and(|s| s.success()) && wrote
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// smallfix item 9: the launcher's first-start bound covers everything the verb may
    /// take (its wait, its own margin, its clean-up) with room to spare, and the verb
    /// gets the same wait the bound was made from.
    #[test]
    fn first_start_bound_covers_the_verb() {
        let verb = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench/src/first_start.rs")).unwrap();
        assert!(verb.contains("const TOOL_MARGIN: Duration = Duration::from_secs(10 * 60);"), "the verb's margin changed: update FIRST_START_TOOL_MARGIN");
        // sgv2d A3: the verb's own defaults (no --max-minutes is passed); the bound uses the longer.
        assert!(verb.contains("pub const DEFAULT_MINUTES: u32 = 30;") && verb.contains("pub const GENERIC_DEFAULT_MINUTES: u32 = 45;"), "the verb's default waits changed: update FIRST_START_MINUTES");
        assert_eq!(FIRST_START_MINUTES, 45);
        let verb_worst = Duration::from_secs(u64::from(FIRST_START_MINUTES) * 60) + FIRST_START_TOOL_MARGIN + RECOVER_TIMEOUT;
        assert!(FIRST_START_TIMEOUT >= verb_worst + Duration::from_secs(5 * 60), "{FIRST_START_TIMEOUT:?} vs {verb_worst:?}");
        assert_eq!(FIRST_START_TIMEOUT, Duration::from_secs(65 * 60));
        // sgv2d A3 (regression): the launcher passed `--max-minutes 30`, so a generic copy got 30
        // minutes instead of its 45-minute default; now it passes no value at all.
        assert_eq!(args::first_start_argv(), ["setup", "first-start"].map(OsString::from).to_vec());
        assert!(!args::first_start_argv().iter().any(|a| a.to_string_lossy().contains("max-minutes")));
    }
    use std::time::{Duration, Instant};

    #[test]
    fn wizard_answers_carry_the_code_and_detail_lines() {
        let a = parse_wizard("GPU: Radeon - 16384 MB - AMD (tested)\nDriver: 32.0\nPreset: default\nOK: Ready check done.\n");
        assert!(a.ok && a.code.is_empty() && a.lines.len() == 3 && a.text == "Ready check done.");
        let b = parse_wizard("REFUSED UNSUPPORTED_BUILD: This game build is not one Medusa Bench supports yet, so it cannot be benchmarked.\n");
        assert!(!b.ok && b.code == "UNSUPPORTED_BUILD" && b.text.starts_with("This game build"));
        let c = parse_wizard("REFUSED CONFIRM_NEEDED: This deletes the benchmark copy and its saves. Run it again with the confirm word ab12cd34 to go ahead.\n");
        assert_eq!((c.code.as_str(), confirm_word_of(&c.text).as_deref()), ("CONFIRM_NEEDED", Some("ab12cd34")));
        assert!(!parse_wizard("").ok && confirm_word_of("no word here").is_none());
    }

    fn stub() -> (PathBuf, Vec<OsString>) {
        (system_dir().unwrap().join("ping.exe"), ["-n", "3", "127.0.0.1"].map(OsString::from).to_vec())
    }

    pub(crate) fn alive_pid(pid: u32) -> bool {
        alive(pid)
    }

    fn alive(pid: u32) -> bool {
        use windows::Win32::Foundation::WAIT_TIMEOUT;
        use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        // SAFETY: query-only handle, closed below.
        let Ok(h) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return false };
        // SAFETY: valid handle.
        let r = unsafe { WaitForSingleObject(h, 0) };
        // SAFETY: the handle opened above.
        let _ = unsafe { CloseHandle(h) };
        r == WAIT_TIMEOUT
    }

    #[test]
    fn dropping_the_run_does_not_end_the_child() {
        let (exe, a) = stub();
        let run = spawn_exe(&exe, &a, None, Pack::V01Full).unwrap();
        let pid = run.pid;
        drop(run);
        assert!(alive(pid), "the child must outlive the launcher's handles");
        let t = Instant::now();
        while alive(pid) && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!alive(pid), "stub should end by itself");
    }

    #[test]
    fn child_output_reaches_the_parser_and_the_env_rule_holds() {
        let sh = system_dir().unwrap().join("cmd.exe");
        let a: Vec<OsString> = ["/c", "echo hello& echo [0:01] launch 1/1 scene -/2 Loading world 3%>&2"].map(OsString::from).to_vec();
        let mut run = spawn_exe(&sh, &a, None, Pack::V01Full).unwrap();
        let t = Instant::now();
        let code = loop {
            if let Some(c) = run.poll_exit() {
                break c;
            }
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(code, 0);
        while run.shared.lock().unwrap().readers_done < 2 {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        let s = run.shared.lock().unwrap();
        assert_eq!(s.progress.as_ref().map(|p| p.pct), Some(3));
        assert_eq!(s.card().as_deref(), Some("hello\n"));
    }

    #[test]
    fn presentmon_variable_is_set_only_when_given_and_removed_otherwise() {
        let sh = system_dir().unwrap().join("cmd.exe");
        let probe = |pm: Option<&str>| {
            let a: Vec<OsString> = ["/c", "if defined MBENCH_PRESENTMON (echo SET) else (echo UNSET)"].map(OsString::from).to_vec();
            let mut run = spawn_exe(&sh, &a, pm, Pack::V01Full).unwrap();
            let t = Instant::now();
            while run.poll_exit().is_none() || run.shared.lock().unwrap().readers_done < 2 {
                assert!(t.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(20));
            }
            let c = run.shared.lock().unwrap().card();
            c
        };
        assert_eq!(probe(None).as_deref(), Some("UNSET\n"));
        assert_eq!(probe(Some("x")).as_deref(), Some("SET\n"));
    }

    #[test]
    fn child_env_drops_psmodulepath_and_presentmon_in_any_casing() {
        let vars = [
            (OsString::from("PSModulePath"), OsString::from(r"C:\Program Files\PowerShell\7\Modules;C:\Windows\system32\WindowsPowerShell\v1.0\Modules")),
            (OsString::from("psmodulepath"), OsString::from(r"C:\x")),
            (OsString::from("PsModulePath"), OsString::from(r"C:\y")),
            (OsString::from("MBENCH_PRESENTMON"), OsString::from(r"C:\pm.exe")),
            (OsString::from("SystemRoot"), OsString::from(r"C:\Windows")),
            (OsString::from("PATH"), OsString::from(r"C:\Windows\system32")),
        ];
        let kept: Vec<(String, String)> = child_env(vars).map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
        assert_eq!(kept, vec![("SystemRoot".to_string(), r"C:\Windows".to_string()), ("PATH".to_string(), r"C:\Windows\system32".to_string())]);
    }

    #[test]
    fn setup_lines_become_plain_text() {
        assert_eq!(parse_setup_line(Some("OK: Found 1 larp install.")), (true, "Found 1 larp install.".to_string()));
        assert_eq!(parse_setup_line(Some("REFUSED TARGET_NOT_EMPTY: Pick a new folder.")), (false, "Pick a new folder.".to_string()));
        assert_eq!(parse_setup_line(Some("REFUSED X: caf\u{e9}\u{1b}[31m")), (false, "caf[31m".to_string()));
        assert!(!parse_setup_line(None).0);
    }

    /// P1-9: the first-start launch runs the copy's own `bin\<exe>` with the
    /// copy folder as working folder; a missing/unmarked copy is refused.
    #[test]
    fn start_bench_copy_runs_only_the_ready_copys_own_exe() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let host = Host::from_env(fake.host_env(), fake.root().join("repo"), None);
        let seen = std::cell::RefCell::new(Vec::<(std::path::PathBuf, std::path::PathBuf)>::new());
        let r = start_bench_copy_with(&host, &|exe, cwd| {
            seen.borrow_mut().push((exe.to_path_buf(), cwd.to_path_buf()));
            Ok(())
        });
        assert!(r.is_ok(), "{r:?}");
        let got = seen.borrow();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, copy.join("bin").join(mbench_runtime::pins::larp_exe_folded()));
        assert_eq!(got[0].1, copy, "working folder is the copy root");
        drop(got);
        // A copy without its marker is not started.
        mbench_testkit::rmfile(&copy.join(mbench_detect::config::MARKER_NAME));
        let r = start_bench_copy_with(&host, &|_, _| panic!("must not start an unmarked copy"));
        assert!(r.is_err() && r.unwrap_err().contains("benchmark copy"));
        // A marked copy without the game program is refused with plain words.
        let fake2 = mbench_testkit::FakeProfile::new();
        let copy2 = fake2.make_bench_copy();
        mbench_testkit::rmfile(&copy2.join("bin").join(mbench_runtime::pins::larp_exe_folded()));
        let host2 = Host::from_env(fake2.host_env(), fake2.root().join("repo"), None);
        let r = start_bench_copy_with(&host2, &|_, _| panic!("must not start without the exe"));
        assert!(r.is_err() && r.unwrap_err().contains("game program"));
    }

    /// S1 P4 advisory: the first-start launch refuses an unnormalisable root (fail closed)
    /// and the configured play install component-wise (defense in depth) without starting
    /// the game program. The compiled-in main install is a developer build variable
    /// (MBENCH_DEV_MAIN_ROOT) and is empty in normal builds.
    #[test]
    fn start_bench_copy_refuses_main_and_play_install_roots() {
        let why = bench_copy_root_refusal(Path::new(r"\\server\share\main"), None).expect("unnormalisable root refused");
        assert!(why.contains("main game install"), "{why}");
        assert!(bench_copy_root_refusal(Path::new(r"C:\MedusaBenchTest\test-copy"), None).is_none(), "a separate folder is allowed");
        if !mbench_sweep::paths::MAIN_ROOT.is_empty() {
            let main = Path::new(mbench_sweep::paths::MAIN_ROOT);
            let why = bench_copy_root_refusal(main, None).expect("main install refused");
            assert!(why.contains("main game install"), "{why}");
            assert!(bench_copy_root_refusal(&main.join("copy"), None).is_some(), "inside main refused");
            let dev = main.parent().expect("dev root");
            assert!(bench_copy_root_refusal(dev, None).is_some(), "holding main refused");
            let sibling = dev.join("test-copy");
            assert!(bench_copy_root_refusal(&sibling, None).is_none(), "a separate folder is allowed");
        }

        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let mut host = Host::from_env(fake.host_env(), fake.root().join("repo"), None);
        // The configured play install contains the copy: refused, the runner never runs.
        host.config.play_install = Some(fake.root().to_path_buf());
        let r = start_bench_copy_with(&host, &|_, _| panic!("must not start a copy inside the play install"));
        assert!(r.is_err() && r.as_ref().unwrap_err().contains("separate folder"), "{r:?}");
        // The copy inside the play install is refused in the reverse direction too.
        host.config.play_install = Some(copy.join("games"));
        let r = start_bench_copy_with(&host, &|_, _| panic!("must not start when the candidate holds the play install"));
        assert!(r.is_err() && r.as_ref().unwrap_err().contains("separate folder"), "{r:?}");
    }

    #[test]
    fn open_web_takes_only_https_addresses_of_our_hosts() {
        assert!(web_url_ok("https://medusabench.com/upload"));
        assert!(web_url_ok("https://medusabench.com"));
        assert!(web_url_ok("https://fluxer.gg/kppkPHaG"));
        assert!(web_url_ok("https://medusabench.com/device?code=abcd2345"));
        for l in [crate::weblink::Link::Upload, crate::weblink::Link::Site, crate::weblink::Link::Community, crate::weblink::Link::Repo, crate::weblink::Link::Releases] {
            assert!(web_url_ok(crate::weblink::url(l)), "{l:?}");
            assert!(open_web(crate::weblink::url(l)), "{l:?}");
        }
        for bad in ["", "https://", "http://medusabench.com", "https://a.com/x?y", "https://medusabench.com/\"x", "https://medusabench.com/a b", "file:///C:/x", "https://medusabench.com/x&calc", "https://medusabench.com.evil.example/", "https://user@medusabench.com/", "https://MEDUSABENCH.com/", "https://medusabench.com/x#y", "https://medusabench.com/%2e", "https://medusabench.com/x\\y", "https://medusabench.com:444/", "https://medusabench.com/../x"] {
            assert!(!web_url_ok(bad), "{bad}");
            assert!(!open_web(Box::leak(bad.to_string().into_boxed_str())), "{bad}");
            assert!(!shell_open_web(bad), "{bad}");
        }
        // At most 512 bytes.
        let base = "https://medusabench.com/";
        let at_max = format!("{base}{}", "a".repeat(WEB_URL_MAX - base.len()));
        assert!(web_url_ok(&at_max));
        let over = format!("{at_max}a");
        assert!(!web_url_ok(&over) && !shell_open_web(&over));
    }

    /// 0.1.3 live probe (never runs by default; it starts the real default
    /// browser): `cargo test -p mbench-ui --lib --locked -- --ignored
    /// live_probe_opens_the_site_in_the_default_browser`.
    #[test]
    #[ignore = "opens the real default browser"]
    fn live_probe_opens_the_site_in_the_default_browser() {
        assert!(shell_open_web("https://medusabench.com/"), "the shell refused the site address");
    }

    /// 0.1.3 live probe for the faulty address shape (`/device?code=`): same
    /// rules as above; run with `--ignored live_probe_opens_the_approval`.
    #[test]
    #[ignore = "opens the real default browser"]
    fn live_probe_opens_the_approval_address_in_the_default_browser() {
        let url = crate::upload::device_url("abcd2345").unwrap();
        assert!(shell_open_web(&url), "the shell refused {url}");
    }

    /// 0.1.3 fault: "Approve in browser" opened the Documents folder because
    /// the address went to explorer.exe, which splits its command line at
    /// `=`. Browser addresses must go through the shell's open verb, never
    /// through explorer.exe or cmd.
    #[test]
    fn web_pages_open_through_the_shell_never_explorer_or_cmd() {
        let src = include_str!("spawn.rs");
        let start = src.find("pub fn open_web(").unwrap();
        let end = src.find("// ---------------------------------------------------------------- upload").unwrap();
        let code: String = src[start..end].lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for bad in ["explorer.exe", "cmd.exe", "Command::new", "\"start\"", "rundll32"] {
            assert!(!code.contains(bad), "{bad} in the browser-opening code");
        }
        assert!(code.contains("w!(\"open\")"));
        // The approval page address is accepted as a whole.
        assert!(open_upload_approval("abcd2345"));
    }

    #[test]
    fn open_folder_refuses_unc_files_and_missing() {
        assert!(!open_folder(Path::new(r"\\localhost\c$\Windows")));
        assert!(!open_folder(Path::new(r"C:\Windows\notepad.exe")));
        assert!(!open_folder(Path::new(r"C:\definitely\not\here")));
    }

    #[test]
    fn open_folder_quotes_the_folder_for_explorer() {
        // Explorer splits an unquoted name at `=` and `,`; the whole path goes in quotes.
        assert_eq!(folder_arg(r"C:\runs\a=b,c").as_deref(), Some(r#""C:\runs\a=b,c""#));
        assert_eq!(folder_arg(r"C:\runs\with space").as_deref(), Some(r#""C:\runs\with space""#));
        assert_eq!(folder_arg(r#"C:\runs\a"b"#), None);
        let src = include_str!("spawn.rs");
        let start = src.find("pub fn open_folder(").unwrap();
        let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
        assert!(body.contains(".raw_arg(arg)") && !body.contains(".arg(dir)"), "{body}");
    }

    #[test]
    fn update_check_parses_detail_lines_and_closed_result() {
        let out = "current: v0.1.0-rc1\nlatest: v0.2.0\navailable: yes\nmanual: no\nzip_url: https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip\nzip_size: 1234\nzip_sha256: abcdef\nnotes: Fixes\nnotes_url: https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0\nOK: Update v0.2.0 is available.\n";
        let a = parse_update_check(out);
        assert!(a.ok && a.code.is_empty() && a.available && !a.manual);
        assert_eq!(a.current, "v0.1.0-rc1");
        assert_eq!(a.latest, "v0.2.0");
        assert_eq!(a.zip_size, 1234);
        assert_eq!(a.zip_sha256, "abcdef");
        assert_eq!(a.notes, "Fixes");
        assert_eq!(a.text, "Update v0.2.0 is available.");
        assert_eq!(a.zip_url, "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip");
        assert_eq!(a.notes_url, "https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0");

        let up = parse_update_check("current: v0.1.0-rc1\nlatest: v0.1.0-rc1\navailable: no\nmanual: no\nzip_url: -\nzip_size: 0\nzip_sha256: -\nnotes: -\nnotes_url: -\nOK: You are up to date.\n");
        assert!(up.ok && !up.available && up.zip_url.is_empty() && up.zip_size == 0 && up.notes.is_empty());

        let manual = parse_update_check("current: v0.1.0-rc1\nlatest: v0.2.0\navailable: yes\nmanual: yes\nOK: Update v0.2.0 is available.\n");
        assert!(manual.ok && manual.available && manual.manual);

        let bad = parse_update_check("REFUSED UPDATE_MANIFEST_INVALID: The update manifest is not valid (zip url).\n");
        assert!(!bad.ok && bad.code == "UPDATE_MANIFEST_INVALID" && !bad.available);
        assert!(!parse_update_check("").ok);
        // Control/non-ASCII bytes are stripped from parsed text.
        let dirty = parse_update_check("current: v0.1.0-rc1\u{1b}[31m\nlatest: v1\navailable: no\nOK: done.\n");
        assert_eq!(dirty.current, "v0.1.0-rc1[31m");
    }

    #[test]
    fn update_check_and_download_runners_are_seams() {
        // Missing helper and a failed start produce closed refusals.
        let a = run_update_check_with(None, &|_, _| panic!("must not run without a helper"));
        assert!(!a.ok && a.code == "UPDATE_HELPER_MISSING" && !a.text.is_empty());
        let a = run_update_check_with(Some(Path::new("x")), &|_, _| None);
        assert!(!a.ok && a.code == "UPDATE_NOT_STARTED");
        let seen: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let a = run_update_check_with(Some(Path::new("helper.exe")), &|_, argv| {
            *seen.borrow_mut() = argv.iter().map(|s| s.to_string()).collect();
            Some("current: v0.1.0-rc1\nlatest: v0.1.0-rc2\navailable: yes\nmanual: no\nOK: Update v0.1.0-rc2 is available.\n".to_string())
        });
        assert!(a.ok && a.available && a.latest == "v0.1.0-rc2");
        assert_eq!(*seen.borrow(), ["update", "check"]);

        let d = run_update_download_with(None, &|_, _| panic!("must not run without a helper"));
        assert!(!d.ok && d.code == "UPDATE_HELPER_MISSING");
        let d = run_update_download_with(Some(Path::new("x")), &|_, _| None);
        assert!(!d.ok && d.code == "UPDATE_NOT_STARTED");
        let seen2: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let d = run_update_download_with(Some(Path::new("helper.exe")), &|_, argv| {
            *seen2.borrow_mut() = argv.iter().map(|s| s.to_string()).collect();
            Some("current: v0.1.0-rc1\nlatest: v0.1.0-rc2\nsize: 12 bytes\nsha256: abcd\nsaved: C:\\Users\\x\\AppData\\Local\\mbench\\updates\\medusa-bench-v0.1.0-rc2.zip\nOK: Update v0.1.0-rc2 is saved as a zip.\n".to_string())
        });
        assert!(d.ok && d.latest == "v0.1.0-rc2" && !d.already && d.saved.ends_with("medusa-bench-v0.1.0-rc2.zip") && d.sha256 == "abcd");
        assert_eq!(*seen2.borrow(), ["update", "download"]);
    }

    #[test]
    fn update_download_parser_handles_saved_already_and_refused() {
        let saved = parse_update_download("latest: v0.2.0\nsaved: C:\\x\\u.zip\nOK: saved.\n");
        assert!(saved.ok && saved.saved == "C:\\x\\u.zip" && !saved.already);
        let already = parse_update_download("latest: v0.2.0\nalready in place: C:\\x\\u.zip\nOK: saved.\n");
        assert!(already.ok && already.saved == "C:\\x\\u.zip" && already.already);
        let refused = parse_update_download("REFUSED FETCH_HASH_MISMATCH: The downloaded file is not the pinned build (SHA-256 mismatch), so it was not saved.\n");
        assert!(!refused.ok && refused.code == "FETCH_HASH_MISMATCH" && refused.saved.is_empty() && refused.text.contains("SHA-256"));
    }

    /// g10: only release-page and update-zip URLs the helper accepts are offered
    /// to copy (same hosts, paths and plain-name rules).
    #[test]
    fn update_urls_are_validated_to_the_helper_allowlist() {
        assert!(update_notes_url_ok("https://github.com/Medusa-Bench/medusa-bench/releases"));
        assert!(update_notes_url_ok("https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0"));
        assert!(update_notes_url_ok("https://medusabench.com/downloads"));
        assert!(update_notes_url_ok("https://medusabench.com/downloads/notes.html"));
        for bad in [
            "http://github.com/Medusa-Bench/medusa-bench/releases",
            "https://example.com/medusa-bench/releases",
            "https://github.com/other/medusa-bench/releases",
            "https://github.com/Medusa-Bench/medusa-bench/releases?x=1",
            "https://github.com/Medusa-Bench/medusa-bench/releases#top",
            "https://user@github.com/Medusa-Bench/medusa-bench/releases",
            "https://github.com/Medusa-Bench/medusa-bench/releases/../x",
            "https://github.com/medusa-bench/medusa-bench/releases",
            "https://github.com/Medusa-Bench/medusa-bench/releases-x",
            "https://github.com/Medusa-Bench/medusa-bench/releasesx/tag/v1",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!update_notes_url_ok(bad), "{bad} accepted as notes_url");
        }
        let zip = "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip";
        assert!(update_zip_url_ok(zip, "v0.2.0"));
        for bad in [
            "https://medusabench.com/downloads/medusa-bench-v0.2.0.zip",
            "http://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.3.0/medusa-bench-v0.3.0.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/evil.exe",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0/.hidden.zip",
            "https://github.com/someone/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip",
            "https://github.com/medusa-bench/medusa-bench/releases/download/v0.2.0/medusa-bench-v0.2.0.zip",
            "https://example.com/medusa-bench-v0.2.0.zip",
            "https://medusabench.com/downloads/../x.zip",
            "",
        ] {
            assert!(!update_zip_url_ok(bad, "v0.2.0"), "{bad} accepted as zip_url");
        }
        assert!(!update_zip_url_ok(zip, "v0.2.0?x"), "bad build tag refused");
        assert!(!update_zip_url_ok(zip, "0.2.0"), "build tag must start with v");
    }

    #[test]
    fn helper_timeout_kills_the_child_and_returns_quickly() {
        let ping = system_dir().unwrap().join("ping.exe");
        let argv: Vec<OsString> = ["-n", "30", "127.0.0.1"].map(OsString::from).to_vec();
        let t = Instant::now();
        let out = run_helper_raw(&ping, &argv, Duration::from_millis(250), false, false, true).expect("helper start");
        assert!(out.timed_out, "the sleeping helper must hit the timeout");
        assert!(t.elapsed() < Duration::from_secs(5), "timeout took {:?}", t.elapsed());
        assert!(!alive(out.pid), "the timed-out helper child was left running (PID {})", out.pid);
    }

    #[test]
    fn helper_captures_stdout_and_exit_code() {
        let cmd = system_dir().unwrap().join("cmd.exe");
        let argv: Vec<OsString> = ["/c", "echo hello-helper& exit /b 7"].map(OsString::from).to_vec();
        let out = run_helper_raw(&cmd, &argv, Duration::from_secs(20), true, false, true).expect("helper start");
        assert!(!out.timed_out);
        assert_eq!(out.code, Some(7));
        assert!(String::from_utf8_lossy(&out.stdout).contains("hello-helper"), "{:?}", out.stdout);
        assert!(!alive(out.pid));
    }

    /// F1: a release folder whose switch stopped right after the old `app\`
    /// was moved aside (no `app\` left) is recovered by the launcher at its
    /// next start, from a freshly built Install; a held file makes the
    /// recovery say what to do and the next start finishes it.
    #[test]
    fn update_startup_recovers_a_folder_left_without_its_app_folder() {
        use mbench_update::stage::{fixture, prepare, Install};
        use mbench_update::switch::{switch, Point};
        use mbench_testkit as tk;
        use std::time::Duration;
        let t = tk::temp();
        let root = t.path().join("MedusaBench");
        for (p, d) in [("MedusaBench.exe", &b"MZ old launcher"[..]), ("README.txt", b"old readme\r\n"), ("app/mbench.exe", b"MZ old runner"), ("app/mbench-fetch.exe", b"MZ old helper")] {
            tk::put(&root, p, d);
        }
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let key = mbench_update::sig::testkey::TestKey::generate();
        let rel = fixture::release(&key, 1, "0.1.2", fixture::default_files(b"MZ new helper"));
        let m = prepare(&Install::at(&root).unwrap(), &rel.manifest, &rel.sig, &rel.zip, std::slice::from_ref(&key.public), "0.1.1", &record).unwrap().manifest;
        // A rolled-back switch keeps the staged release, so it can stop again.
        let stage_and_stop = |at: Point| {
            assert_eq!(switch(&Install::at(&root).unwrap(), &m, &mut |p| *p != at).unwrap_err().code, "UPDATE_INTERRUPTED");
        };
        let exe = root.join("MedusaBench.exe");
        stage_and_stop(Point::Aside("app".into()));
        assert!(Install::at(&root).is_err() && !root.join("app").exists(), "the folder has no app folder");
        let s = update_startup_at(&exe, &record);
        let text = s.recovered.clone().unwrap_or_default();
        assert!(s.urgent && text.contains("undone") && text.contains("start it again"), "{s:?}");
        assert!(Install::at(&root).is_ok() && !root.join(".update").join("journal.json").exists());
        assert_eq!(std::fs::read(root.join("app").join("mbench.exe")).unwrap(), b"MZ old runner");
        // Held launcher during recovery: plain words, journal kept, next start finishes.
        stage_and_stop(Point::Placed("MedusaBench.exe".into()));
        let hold = tk::hold_no_share_for(&exe, Duration::from_secs(6));
        let s = update_startup_at(&exe, &record);
        hold.join().unwrap();
        let text = s.recovered.clone().unwrap_or_default();
        assert!(s.urgent && text.contains("start Medusa Bench again"), "{s:?}");
        assert!(root.join(".update").join("journal.json").exists(), "tried again at the next start");
        let s = update_startup_at(&exe, &record);
        assert!(!s.urgent && s.recovered.as_deref().is_some_and(|t| t.contains("undone")), "{s:?}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old launcher");
        // A test-signed staging is never offered by the compiled-in keys.
        assert_eq!(s.ready, None);
        // Not a launcher name, or no release folder and no journal: nothing.
        assert_eq!(update_startup_at(&root.join("other.exe"), &record), UpdateStartup::default());
        assert_eq!(update_startup_at(&t.path().join("x").join("MedusaBench.exe"), &record), UpdateStartup::default());
    }

    #[test]
    fn recover_has_a_long_enough_bound_and_a_short_test_seam() {
        assert_eq!(RECOVER_TIMEOUT, Duration::from_secs(180));
        assert!(RECOVER_TIMEOUT >= Duration::from_secs(30 + 120), "shorter than the tool's worst case");
        let ping = system_dir().unwrap().join("ping.exe");
        let argv: Vec<OsString> = ["-n", "30", "127.0.0.1"].map(OsString::from).to_vec();
        let t = Instant::now();
        let r = recover_cmd(&ping, &argv, Duration::from_millis(250));
        assert_eq!(r, Err("TOOL_TIMEOUT".to_string()));
        assert!(t.elapsed() < Duration::from_secs(5), "recover timeout seam took {:?}", t.elapsed());
    }

    #[test]
    fn recover_reads_the_refusal_code_from_stderr() {
        let cmd = system_dir().unwrap().join("cmd.exe");
        let argv: Vec<OsString> = ["/c", "echo error: PLAN_TEMP_LEFTOVER: detail 1>&2& exit /b 2"].map(OsString::from).to_vec();
        assert_eq!(recover_cmd(&cmd, &argv, Duration::from_secs(20)), Err("PLAN_TEMP_LEFTOVER".to_string()));
        let ok: Vec<OsString> = ["/c", "exit /b 0"].map(OsString::from).to_vec();
        assert_eq!(recover_cmd(&cmd, &ok, Duration::from_secs(20)), Ok(()));
        // N2: the line `mbench recover` prints while a run is in progress.
        let busy: Vec<OsString> = ["/c", "echo error: RECOVER_RUN_ACTIVE: A benchmark run or another clean-up is in progress. Wait for it to end, then try again. 1>&2& exit /b 2"].map(OsString::from).to_vec();
        assert_eq!(recover_cmd(&cmd, &busy, Duration::from_secs(20)), Err("RECOVER_RUN_ACTIVE".to_string()));
    }

    #[test]
    fn update_opt_out_env_is_read_as_exact_one() {
        assert!(update_check_disabled_from(Some(std::ffi::OsStr::new("1"))));
        assert!(!update_check_disabled_from(Some(std::ffi::OsStr::new("0"))));
        assert!(!update_check_disabled_from(Some(std::ffi::OsStr::new("true"))));
        assert!(!update_check_disabled_from(None));
    }

    // ------------------------------------------------------------ upload
    //
    // The stand-in helper is the system folder's cmd.exe printing the helper's
    // lines; no network is used and the real helper is never started.

    pub(crate) const UP_ID: &str = "abcdefghijklmnopqrstuvwxyz";

    /// cmd.exe arguments that print `script` (a cmd line) as a stand-in helper.
    pub(crate) fn stand_in(script: &str) -> (PathBuf, Vec<OsString>) {
        (system_dir().unwrap().join("cmd.exe"), vec![OsString::from("/c"), OsString::from(script)])
    }

    pub(crate) fn wait_upload(run: &UploadRun) -> crate::upload::Progress {
        let t = Instant::now();
        loop {
            let p = run.snapshot();
            if p.done {
                return p;
            }
            assert!(t.elapsed() < Duration::from_secs(30), "upload stand-in did not finish: {p:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn up(script: &str) -> (u32, crate::upload::Progress, Duration) {
        let (exe, argv) = stand_in(script);
        let t = Instant::now();
        let run = spawn_upload(&exe, &argv, Duration::from_secs(25)).expect("stand-in start");
        let p = wait_upload(&run);
        (run.pid, p, t.elapsed())
    }

    #[test]
    fn upload_stand_in_happy_path_and_existing_result() {
        use crate::upload::{End, Published};
        for kind in ["new", "existing"] {
            let script = format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 {kind} https://medusabench.com/r/{UP_ID}& echo OK: 1 result is shared on medusabench.com.& exit /b 0");
            let (pid, p, _) = up(&script);
            assert_eq!(p.end, Some(End::Ok), "{p:?}");
            assert_eq!(p.code, Some(("abcd2345".into(), 600)));
            assert_eq!(p.results, vec![Published { url: format!("https://medusabench.com/r/{UP_ID}"), existing: kind == "existing" }]);
            assert!(!alive(pid));
        }
    }

    #[test]
    fn upload_stand_in_refusal_keeps_its_code_and_published_link() {
        use crate::upload::End;
        let (_, p, _) = up(&format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 new https://medusabench.com/r/{UP_ID}& echo REFUSED UPLOAD_TOKEN_NOT_SAVED: The result is on the site.& exit /b 3"));
        assert_eq!(p.end, Some(End::Refused("UPLOAD_TOKEN_NOT_SAVED".into())));
        assert_eq!(p.results.len(), 1);
        let (_, p, _) = up("echo REFUSED UPLOAD_PRIVACY: A result file holds this PC's user or host name, so nothing was sent.& exit /b 3");
        assert_eq!(p.end, Some(End::Refused("UPLOAD_PRIVACY".into())));
        // The right last line with the wrong exit code is not trusted.
        let (_, p, _) = up("echo REFUSED UPLOAD_PRIVACY: x.& exit /b 0");
        assert!(matches!(p.end, Some(End::Broken(_))), "{p:?}");
        let (_, p, _) = up("echo CODE abcd2345 600& exit /b 0");
        assert_eq!(p.end, Some(End::Broken(crate::upload::BROKEN_EXIT_TEXT)));
    }

    #[test]
    fn upload_stand_in_malformed_flooding_and_oversized_output_stop_the_helper() {
        use crate::upload::End;
        let long = "x".repeat(crate::upload::MAX_LINE + 100);
        for script in [
            "echo hello& %SystemRoot%\\System32\\ping.exe -n 30 127.0.0.1 >nul".to_string(),
            "echo CODE abcd2345 600& echo RESULT 1 new https://evil.example/r/abcdefghijklmnopqrstuvwxyz& %SystemRoot%\\System32\\ping.exe -n 30 127.0.0.1 >nul".to_string(),
            format!("echo {long}& %SystemRoot%\\System32\\ping.exe -n 30 127.0.0.1 >nul"),
            "for /l %i in (1,1,200000) do @echo CODE abcd2345 600".to_string(),
        ] {
            let (pid, p, took) = up(&script);
            assert!(matches!(p.end, Some(End::Broken(_))), "{script}: {p:?}");
            assert!(took < Duration::from_secs(15), "{script}: the helper was not stopped ({took:?})");
            assert!(!alive(pid), "{script}: the helper was left running");
        }
    }

    #[test]
    fn upload_cancel_stops_only_the_helper_it_started() {
        use crate::upload::End;
        // A bystander process the launcher did not start for this upload.
        let ping = system_dir().unwrap().join("ping.exe");
        let mut by = Command::new(&ping);
        by.args(["-n", "60", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        let bystander = HelperChild::spawn(&mut by, true).expect("bystander");
        let (exe, argv) = stand_in("echo CODE abcd2345 600& %SystemRoot%\\System32\\ping.exe -n 60 127.0.0.1 >nul");
        let run = spawn_upload(&exe, &argv, Duration::from_secs(60)).unwrap();
        let t = Instant::now();
        while run.snapshot().code.is_none() {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(alive(run.pid));
        run.cancel();
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(End::Cancelled));
        assert!(!alive(run.pid), "cancel must end the helper");
        assert!(alive(bystander.pid), "cancel must not touch any other process");
        drop(bystander);
    }

    /// The stand-in sends for about `secs` seconds after APPROVED, then finishes.
    fn sending_script(secs: u32, extra: &str) -> String {
        format!("echo CODE abcd2345 600& echo APPROVED& {extra}%SystemRoot%\\System32\\ping.exe -n {} 127.0.0.1 >nul& echo RESULT 1 new https://medusabench.com/r/{UP_ID}& echo OK: 1 result is shared on medusabench.com.& exit /b 0", secs + 1)
    }

    fn wait_approved(run: &UploadRun) {
        let t = Instant::now();
        while !run.snapshot().approved {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn upload_after_approval_cancel_and_drop_leave_the_helper_to_finish() {
        use crate::upload::End;
        let (exe, argv) = stand_in(&sending_script(2, ""));
        let run = spawn_upload(&exe, &argv, Duration::from_secs(30)).unwrap();
        wait_approved(&run);
        assert!(run.sending());
        run.cancel();
        std::thread::sleep(Duration::from_millis(600));
        assert!(alive(run.pid), "cancel after APPROVED must not end the helper");
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(End::Ok), "{p:?}");
        assert_eq!(p.results.len(), 1);
        // Dropping the run (the share state going away) does not end it either.
        let run = spawn_upload(&exe, &argv, Duration::from_secs(30)).unwrap();
        wait_approved(&run);
        let (pid, progress) = (run.pid, Arc::clone(&run.progress));
        drop(run);
        std::thread::sleep(Duration::from_millis(600));
        assert!(alive(pid), "dropping the run after APPROVED must not end the helper");
        let t = Instant::now();
        while !progress.lock().unwrap().done {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(progress.lock().unwrap().end, Some(End::Ok));
        // Before APPROVED, Cancel still ends it at once (see the cancel test above).
    }

    #[test]
    fn upload_after_approval_timeout_and_bad_output_do_not_end_the_helper() {
        use crate::upload::End;
        // Past the bound: reported as overdue, the helper finishes by itself.
        let (exe, argv) = stand_in(&sending_script(2, ""));
        let run = spawn_upload(&exe, &argv, Duration::from_millis(300)).unwrap();
        wait_approved(&run);
        let t = Instant::now();
        while !run.snapshot().overdue {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(alive(run.pid), "the timeout after APPROVED must not end the helper");
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(End::Ok), "{p:?}");
        // A bad line after APPROVED ends the attempt in the window, not the helper;
        // its pipe keeps being emptied, so it exits by itself.
        let (exe, argv) = stand_in(&sending_script(2, "echo something odd& "));
        let t = Instant::now();
        let run = spawn_upload(&exe, &argv, Duration::from_secs(30)).unwrap();
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(End::Broken(crate::upload::BROKEN_TEXT)), "{p:?}");
        assert!(t.elapsed() >= Duration::from_millis(1500), "the helper was ended early ({:?})", t.elapsed());
    }

    #[test]
    fn upload_helper_stdin_is_a_pipe_held_open_and_cancel_still_stops_it() {
        use crate::upload::End;
        // `set /p` returns at once on NUL and blocks on an open, silent pipe.
        let (exe, argv) = stand_in("echo CODE abcd2345 600& set /p x=& echo APPROVED& echo OK: 1 result is shared on medusabench.com.& exit /b 0");
        let run = spawn_upload(&exe, &argv, Duration::from_secs(60)).unwrap();
        let t = Instant::now();
        while run.snapshot().code.is_none() {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(1500));
        let p = run.snapshot();
        assert!(!p.approved && !p.done, "the helper's stdin must stay open while the launcher runs: {p:?}");
        assert!(alive(run.pid));
        // Cancel before approval still stops it at once, through the job.
        run.cancel();
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(End::Cancelled));
        assert!(!alive(run.pid), "cancel must end the helper");
    }

    // L5: this test binary runs again as a stand-in launcher that starts a stand-in helper with the
    // real `spawn_upload` and then dies (as a crash would) at a chosen point.

    const LAUNCHER_ROLE_VAR: &str = "MBENCH_UI_TEST_UPLOAD_LAUNCHER";
    const LAUNCHER_ROLE_TEST: &str = "spawn::tests::upload_launcher_role";

    /// Entry point of the stand-in launcher; a no-op in a normal test run.
    #[test]
    fn upload_launcher_role() {
        let Ok(die_at) = std::env::var(LAUNCHER_ROLE_VAR) else { return };
        let script = std::env::var("MBENCH_UI_TEST_UPLOAD_SCRIPT").unwrap();
        let (exe, argv) = stand_in(&script);
        let run = spawn_upload(&exe, &argv, Duration::from_secs(60)).unwrap();
        let t = Instant::now();
        loop {
            let p = run.snapshot();
            if (die_at == "code" && p.code.is_some()) || (die_at == "approved" && p.approved) {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(30) && !p.done, "{p:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        if die_at == "code" {
            // While this launcher lives, the helper's stdin stays open (its marker is not written yet).
            std::thread::sleep(Duration::from_millis(1000));
            if Path::new(&std::env::var_os("MBENCH_UI_TEST_UPLOAD_MARKER").unwrap()).exists() {
                std::process::exit(7);
            }
        }
        // End at once, as a crash would: no destructor runs, so neither the run's Drop nor the
        // supervisor gets to stop the helper; the process's handles are closed by Windows.
        std::process::exit(9);
    }

    /// Run the stand-in launcher until it dies; then wait up to `limit` for `marker`.
    fn launcher_dies(die_at: &str, script: &str, marker: &Path, limit: Duration) -> Option<Duration> {
        let mut l = mbench_testkit::self_test_command(LAUNCHER_ROLE_TEST);
        l.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
        l.env(LAUNCHER_ROLE_VAR, die_at).env("MBENCH_UI_TEST_UPLOAD_SCRIPT", script).env("MBENCH_UI_TEST_UPLOAD_MARKER", marker);
        let status = l.status().unwrap();
        assert_eq!(status.code(), Some(9), "the stand-in launcher did not reach {die_at}");
        let t = Instant::now();
        while !marker.exists() {
            if t.elapsed() > limit {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(t.elapsed())
    }

    #[test]
    fn upload_helper_outlives_a_crashed_launcher_and_sees_its_stdin_close() {
        let t = mbench_testkit::temp();
        // The stand-in is cmd.exe given one argument: no quotes can be passed, so no spaces either.
        assert!(!t.path().to_string_lossy().contains(' '), "the temp folder has a space");
        // Before approval: the launcher's death closes the helper's stdin at once (the real helper
        // then exits by itself; the stand-in writes a marker instead).
        let eof = t.path().join("stdin-closed.txt");
        let script = format!("echo CODE abcd2345 600& set /p x=& echo eof>{}& exit /b 3", eof.display());
        let took = launcher_dies("code", &script, &eof, Duration::from_secs(10));
        assert!(took.is_some_and(|d| d < Duration::from_secs(5)), "the helper's stdin did not close when the launcher died: {took:?}");
        // After approval: the helper is not killed with the launcher (no kill-on-close job); it
        // finishes its work (the marker stands for the saved delete key) about 2 s later.
        let saved = t.path().join("saved.txt");
        let script = format!(
            "echo CODE abcd2345 600& echo APPROVED& %SystemRoot%\\System32\\ping.exe -n 3 127.0.0.1 >nul& echo saved>{}& echo RESULT 1 new https://medusabench.com/r/{UP_ID}& echo OK: 1 result is shared on medusabench.com.& exit /b 0",
            saved.display()
        );
        assert!(launcher_dies("approved", &script, &saved, Duration::from_secs(20)).is_some(), "the approved helper died with the launcher");
    }

    #[test]
    fn upload_timeout_stops_the_helper() {
        let (exe, argv) = stand_in("echo CODE abcd2345 600& %SystemRoot%\\System32\\ping.exe -n 60 127.0.0.1 >nul");
        let run = spawn_upload(&exe, &argv, Duration::from_millis(600)).unwrap();
        let p = wait_upload(&run);
        assert_eq!(p.end, Some(crate::upload::End::TimedOut));
        assert!(!alive(run.pid));
        assert!(UPLOAD_TIMEOUT >= Duration::from_secs(900 + 60), "shorter than the longest code");
    }

    #[test]
    fn upload_command_line_is_exactly_the_documented_form() {
        let f = PathBuf::from(r"C:\Users\x\AppData\Local\mbench\runs\d\r\result.lbshare");
        let a = upload_argv(std::slice::from_ref(&f)).unwrap();
        assert_eq!(a, vec![OsString::from("upload"), OsString::from("--file"), OsString::from(r"C:\Users\x\AppData\Local\mbench\runs\d\r\result.lbshare")]);
        for bad in [r"result.lbshare", r"runs\result.lbshare", r"\\server\share\result.lbshare", r"\\?\C:\r\result.lbshare", r"C:\r\result.json", r"C:\r\other.lbshare", r"C:\r\"] {
            assert!(upload_argv(&[PathBuf::from(bad)]).is_none(), "{bad}");
            assert!(upload_argv(&[f.clone(), PathBuf::from(bad)]).is_none(), "a bad second file: {bad}");
        }
        // 0.1.2: every part of a one-launch run, in order, up to six; never a file twice.
        let parts: Vec<PathBuf> = (1..=6).map(|i| PathBuf::from(format!(r"C:\r\director-1-p{i}\result.lbshare"))).collect();
        let a = upload_argv(&parts[..3]).unwrap();
        assert_eq!(a, vec![OsString::from("upload"), "--file".into(), parts[0].clone().into(), "--file".into(), parts[1].clone().into(), "--file".into(), parts[2].clone().into()]);
        assert_eq!(upload_argv(&parts).unwrap().len(), 13);
        let mut seven = parts.clone();
        seven.push(PathBuf::from(r"C:\r\director-1-p7\result.lbshare"));
        assert!(upload_argv(&seven).is_none() && upload_argv(&[]).is_none());
        assert!(upload_argv(&[parts[0].clone(), PathBuf::from(r"c:\R\DIRECTOR-1-P1\result.lbshare")]).is_none(), "the same file twice");
        // The helper documents exactly this form.
        let doc = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SITE-API.md")).unwrap();
        assert!(doc.contains("`mbench-fetch upload --file <path>"), "the helper's documented command changed");
    }

    #[test]
    fn takedown_argv_is_the_documented_form_with_valid_ids_only() {
        let id = "abcdefghijklmnopqrstuvwxyz".to_string();
        let id2 = "zyxwvutsrqponmlkjihgfedcba".to_string();
        assert_eq!(takedown_argv(&[id.clone(), id2.clone()]).unwrap(), ["delete", "--id", id.as_str(), "--id", id2.as_str()].map(OsString::from).to_vec());
        let seven: Vec<String> = (0..7u8).map(|i| format!("{}{}", "a".repeat(25), (b'a' + i) as char)).collect();
        assert!(takedown_argv(&seven[..6]).is_some());
        for bad in [vec![], vec!["ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_string()], vec![id.clone(), id.clone()], vec!["../../../../../../../../x.json".to_string()], vec![format!("{id} --x")], seven] {
            assert!(takedown_argv(&bad).is_none(), "{bad:?}");
        }
        let doc = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SITE-API.md")).unwrap();
        assert!(doc.contains("`mbench-fetch delete --id <id>"), "the helper's documented command changed");
    }

    #[test]
    fn upload_helper_gets_only_the_allowlisted_environment() {
        let vars = [("SystemRoot", "C:\\Windows"), ("localappdata", "C:\\la"), ("USERNAME", "u"), ("PATH", "C:\\x"), ("HTTPS_PROXY", "http://p"), ("MBENCH_PRESENTMON", "x"), ("PSModulePath", "x"), ("MBENCH_NO_UPLOAD", "")];
        let kept: Vec<String> = upload_env(vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v)))).into_iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        assert_eq!(kept, vec!["SystemRoot", "localappdata", "USERNAME"]);
    }

    #[test]
    fn upload_opens_only_the_two_fixed_address_forms() {
        assert!(open_upload_approval("abcd2345"));
        for bad in ["", "ABCD2345", "abcd234", "abcd2345&calc", "https://evil.example/"] {
            assert!(!open_upload_approval(bad), "{bad}");
        }
        assert!(open_upload_result(&format!("https://medusabench.com/r/{UP_ID}")));
        for bad in ["https://medusabench.com/upload", "https://evil.example/r/abcdefghijklmnopqrstuvwxyz", "file:///C:/x", "https://medusabench.com/device?code=abcd2345"] {
            assert!(!open_upload_result(bad), "{bad}");
        }
    }
}
