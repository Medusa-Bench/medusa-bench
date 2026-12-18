// SPDX-License-Identifier: GPL-3.0-or-later
//! §7 `mbench pm capture --pid <N> --seconds <1..=3600> [--out DIR] [--keep-csv]`
//! (S5c: wired to the ingest). Order:
//!
//! 1. [`cmd::validate_capture`]: pid 0, 4 or mbench's own pid →
//!    `PM_PID_REFUSED`; `--seconds` outside `1..=3600` →
//!    `PM_SECONDS_OUT_OF_RANGE` (exit 2); then (R6-2) a launch id that holds
//!    this PC's user or host name → `PRIVACY_HIT` (exit 4), so a long
//!    capture is not thrown away at step 8 (the CLI has already refused an
//!    invalid or empty id with `PM_LAUNCH_ID_INVALID`);
//! 2. SEC5-11: the target is opened with `PROCESS_QUERY_LIMITED_INFORMATION |
//!    SYNCHRONIZE` (failure: `PM_PID_NOT_FOUND`, exit 2); the handle is held
//!    until PresentMon has exited;
//! 3. exe verification result, then the permission gate (exit 6, nothing
//!    started), exactly as the self-test;
//! 4. `cmd::prepare_out` (R4-1: pm out dir rule before any staging folder),
//!    a free session name, the capture vector;
//! 5. SEC5-11: immediately before the spawn, `WaitForSingleObject(target, 0)`
//!    signalled → `PM_PID_EXITED` (exit 2), nothing started;
//! 6. spawn and wait (`seconds + 15` s), result mapping as the self-test
//!    (§4.4); on overrun our own session is stopped. Stdout mode
//!    ([`cmd::stdout_mode`]: the pinned recorder and a printable-ASCII target
//!    name, else file mode as before): the recorder writes its CSV to stdout
//!    and mbench writes `<staging>\capture.csv` from it (`crate::stream`),
//!    copying it to the overlay's queue (`live::current_tap`); a writer that
//!    failed, did not finish, or passed the size cap refuses the capture
//!    (`PM_CSV_WRITE_FAILED` exit 7, `PM_CSV_TOO_LARGE` exit 5);
//! 7. on `OK`: `seal_check` (`PM_STAGING_UNEXPECTED`, exit 3); no
//!    `capture.csv` (2.6.1 writes none for a process without frames) →
//!    `PM_CAPTURE_TOO_SHORT` (R5-3, S5-13b, exit 5); else the §5 ingest with
//!    provenance `MbenchCapture { exe_sha256 }`, the launch id (R6-2, copied
//!    into the summary; it reaches no argument, session name or path), the
//!    pinned header (a UTF-8
//!    BOM is not a difference; drift → `PM_CSV_HEADER_DRIFT` with the R5-3
//!    integer diagnostic), the target PID and this machine's QPC frequency.
//!    An ingest refusal or an `Invalid` summary → its code, exit 5;
//! 8. on a `Valid` summary: SR3 privacy self-test on the shareable summary
//!    (exit 4), `summary.json` + `capture.json` staged, then promoted
//!    together with `capture.csv` only under `--keep-csv` (SEC5-1b).
//!
//! Any failure discards the staging folder: nothing reaches the out dir. It
//! never launches anything but the verified PresentMon, and never attaches
//! to a process it started. The CSV is private (exe name, PID, swap chain);
//! nothing of it, of the child's output or of any path is printed.

use crate::cmd::{self, Mode, OutChoice, Req, CSV_NAME, PM261_HEADER_MBENCH};
use crate::csv::CsvErr;
use crate::etw::{self, NonceSource, SessionState};
use crate::ingest::{self, IngestErr, QpcFreq, Req as IngestReq, CAPTURE_JSON_NAME, SUMMARY_NAME};
use crate::locate::{PmRefuse, VerifiedExe};
use crate::perm::PermState;
use crate::selftest::{map_outcome, report, CsvFinding, Report, Runner, WAIT_SLACK_SECONDS};
use mbench_core::pm::{PmCapture, PmProvenance, PmSummary, PmValidity};
use mbench_core::{SafeHex, SafeToken};
use mbench_detect::scan::HostEnv;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::core::PWSTR;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

/// The success sentence.
pub const INGESTED_SENTENCE: &str = "capture ingested";
/// Default wait slack over `--seconds` (§4.4).
pub const DEFAULT_SLACK: Duration = Duration::from_secs(WAIT_SLACK_SECONDS as u64);

/// Inputs fixed by the caller.
pub struct Input<'a> {
    pub perm: PermState,
    pub exe: Result<VerifiedExe, PmRefuse>,
    pub host: &'a HostEnv,
    pub roots: &'a [PathBuf],
    pub own_pid: u32,
    pub pid: u32,
    pub seconds: u32,
    /// `--out DIR` (must exist); `None` = `%LOCALAPPDATA%\mbench\pm\`.
    pub out: Option<&'a Path>,
    /// Also keep the raw, private `capture.csv`.
    pub keep_csv: bool,
    /// Wait budget over `seconds`; the CLI passes [`DEFAULT_SLACK`].
    pub slack: Duration,
    /// R6-2: `--launch-id`, already validated (non-empty `SafeToken`) by the
    /// CLI; copied into the summary only.
    pub launch_id: Option<SafeToken>,
    /// FIX4: set by the caller when the capture should end early (a Director
    /// pack run: the launch tool returned, the game is gone). While it is
    /// set, every wait tick stops this capture's own ETW session (the
    /// `lbench-<pid>-<nonce>` name drawn here, never another session);
    /// PresentMon 2.6.1 then ends its trace, closes `capture.csv` and exits
    /// 0, so the capture is ingested as usual. `None` = run the full
    /// `--seconds` (the CLI and the sweep).
    pub cancel: Option<&'a AtomicBool>,
}

/// What `pm capture` produced.
#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub report: Report,
    /// The ingested shareable summary, also when it was `Invalid` (then
    /// printed only, never written).
    pub summary: Option<PmSummary>,
    /// R5-3 diagnostic on `PM_CSV_HEADER_DRIFT`: the file's header column
    /// count and the 0-based index of the first differing column. Integers only.
    pub header_drift: Option<(usize, usize)>,
    /// The files that reached the out dir.
    pub written: Vec<&'static str>,
    /// V1-8 MO-2: the private frame series (numbers only), returned only by
    /// [`run_unpersisted`] on `OK`; never written, never printed.
    pub series: Option<mbench_core::pm::PmSeries>,
    /// FIX4: [`run_unpersisted`] only, on a failed ingest: why, in counts.
    pub diag: Option<CaptureDiag>,
    /// LF2-2: how PresentMon was run (set once the target was opened).
    pub facts: RunFacts,
}

/// LF2-2: how one PresentMon run went, for a capture that yields no frames.
/// The pid, exit code, wall-clock start/stop (Unix ms), whether our ETW
/// session was seen running, and the arguments with the capture file path
/// replaced by [`CSV_ARG_PLACEHOLDER`] (no user folder leaves this struct).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct RunFacts {
    pub target_pids: Vec<u32>,
    pub pm_exit_code: Option<u32>,
    pub start_unix_ms: Option<u64>,
    pub stop_unix_ms: Option<u64>,
    pub session_seen: bool,
    pub pm_args: Vec<String>,
}

/// LF2-2: what the capture file argument is recorded as.
pub const CSV_ARG_PLACEHOLDER: &str = "<staging>\\capture.csv";

/// LF2-2: the arguments as recorded: the capture file path (the one argument
/// that holds a user folder) replaced by [`CSV_ARG_PLACEHOLDER`].
pub fn redacted_args(args: &[std::ffi::OsString], csv: &Path) -> Vec<String> {
    args.iter().map(|a| if a.as_os_str() == csv.as_os_str() { CSV_ARG_PLACEHOLDER.to_string() } else { a.to_string_lossy().into_owned() }).collect()
}

fn unix_ms() -> Option<u64> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| u64::try_from(d.as_millis()).ok())
}

/// FIX4: why a capture was not usable: no `capture.csv` at all (PresentMon
/// saw no frame of the target), or the summary counts of the CSV it wrote.
/// LF2-1/LF2-2: plus the run facts and, for a watch that never captured, the
/// candidate pids with their image file names (never a folder).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct CaptureDiag {
    pub csv_absent: bool,
    pub n_rows: u64,
    pub n_application: u64,
    pub n_other_pid: u64,
    pub n_other_swapchain: u64,
    pub duration_ms: f64,
    pub facts: RunFacts,
    pub candidates: Vec<(u32, String)>,
    /// Why the run has no frames: a plain reason code (`WATCH_*` from the
    /// watcher, `CAPTURE_FAILED`, `CUT_FAILED`, ...); empty only on old records.
    pub reason: String,
    /// The last window round: candidate pid and the window check result
    /// (`one`, `none`, `many`, `failed`).
    pub windows: Vec<(u32, String)>,
    /// Watcher timings in ms since it started: world seen in the live log, and the end of the watch.
    pub world_seen_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    /// Watcher time (ms since it started) when PresentMon was asked to start.
    pub capture_started_ms: Option<u64>,
    /// A capture that left a measured window without statistics: every
    /// window's coverage (ms relative to its open, QPC on both sides).
    pub cut: Vec<mbench_core::pmwin::Coverage>,
    /// Every swap chain of the captured process (ms relative to the first kept row).
    pub chains: Vec<mbench_core::pm::ChainSpan>,
}

impl CaptureDiag {
    fn absent() -> CaptureDiag {
        CaptureDiag { csv_absent: true, ..CaptureDiag::default() }
    }

    fn of(s: &PmSummary) -> CaptureDiag {
        CaptureDiag { csv_absent: false, n_rows: s.n_rows, n_application: s.n_application, n_other_pid: s.n_other_pid, n_other_swapchain: s.n_other_swapchain, duration_ms: s.duration_ms, ..CaptureDiag::default() }
    }

    /// A valid capture's counts and run facts (kept in case its cut leaves a
    /// window without statistics).
    pub fn of_valid(s: &PmSummary, facts: RunFacts) -> CaptureDiag {
        CaptureDiag { facts, ..CaptureDiag::of(s) }
    }

    /// LF2-1: a watch that ended before any capture, with its candidates.
    pub fn of_candidates(candidates: Vec<(u32, String)>) -> CaptureDiag {
        CaptureDiag { candidates, ..CaptureDiag::default() }
    }

    /// The record kept in the run folder (pretty JSON, one trailing newline).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// LF2-2: the run facts as one plain line (empty before PresentMon ran).
    pub fn facts_line(&self) -> String {
        let f = &self.facts;
        if f.target_pids.is_empty() && f.pm_args.is_empty() {
            return String::new();
        }
        let pids: Vec<String> = f.target_pids.iter().map(u32::to_string).collect();
        let opt = |v: Option<u64>| v.map_or("-".to_string(), |x| x.to_string());
        format!(
            "target pid {}; PresentMon exit {}; start {} stop {} (unix ms); session seen {}; args {}",
            pids.join(","),
            f.pm_exit_code.map_or("-".to_string(), |c| c.to_string()),
            opt(f.start_unix_ms),
            opt(f.stop_unix_ms),
            if f.session_seen { "yes" } else { "no" },
            f.pm_args.join(" ")
        )
    }

    /// One plain line, numbers only.
    pub fn human(&self) -> String {
        if !self.cut.is_empty() {
            let s = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{:+.1} s", x / 1000.0));
            let ms = |v: Option<u64>| v.map_or("-".to_string(), |x| format!("{:.0} s", x as f64 / 1000.0));
            let w: Vec<String> = self
                .cut
                .iter()
                .map(|c| format!("scene {} {}: capture {} .. {} of a {:.1} s window (needs <= +1.0 s .. >= {:+.1} s)", c.scene, c.status, s(c.capture_first_ms), s(c.capture_last_ms), c.window_ms as f64 / 1000.0, (c.window_ms as f64 - 1000.0) / 1000.0))
                .collect();
            return format!(
                "{}: {}; {}; capture asked at {}, ended {} after the watch began; {} application frames over {:.1} s, {} rows of other swap chains, {} rows of other processes",
                self.reason,
                reason_text(&self.reason),
                w.join("; "),
                ms(self.capture_started_ms),
                ms(self.ended_ms),
                self.n_application,
                self.duration_ms / 1000.0,
                self.n_other_swapchain,
                self.n_other_pid
            );
        }
        if !self.reason.is_empty() && self.facts.pm_args.is_empty() && !self.csv_absent && self.n_rows == 0 {
            let c: Vec<String> = self.candidates.iter().map(|(pid, name)| format!("{pid} {name}")).collect();
            let w: Vec<String> = self.windows.iter().map(|(pid, r)| format!("{pid} {r}")).collect();
            let ms = |v: Option<u64>| v.map_or("-".to_string(), |x| format!("{:.0} s", x as f64 / 1000.0));
            return format!(
                "{}: {}; candidates [{}]; windows [{}]; world seen {}; ended {}",
                self.reason,
                reason_text(&self.reason),
                c.join(", "),
                w.join(", "),
                ms(self.world_seen_ms),
                ms(self.ended_ms)
            );
        }
        // F1: "none chosen" only when no target was chosen; once PresentMon ran
        // the line gives the capture counts, after the reason when there is one.
        let counts = if self.facts.target_pids.is_empty() && !self.candidates.is_empty() {
            let c: Vec<String> = self.candidates.iter().map(|(pid, name)| format!("{pid} {name}")).collect();
            format!("{} candidate processes, none chosen: {}", self.candidates.len(), c.join(", "))
        } else if self.csv_absent {
            "no capture file: PresentMon saw no frame of the target process".into()
        } else {
            format!(
                "capture file with {} rows: {} application frames over {:.1} s on the kept swap chain, {} rows of other swap chains, {} rows of other processes",
                self.n_rows,
                self.n_application,
                self.duration_ms / 1000.0,
                self.n_other_swapchain,
                self.n_other_pid
            )
        };
        match (self.reason.as_str(), reason_text(&self.reason)) {
            ("", _) => counts,
            (r, "") => format!("{r}; {counts}"),
            (r, t) => format!("{r}: {t}; {counts}"),
        }
    }
}

/// A2b: every [`CaptureDiag::reason`] code a run can write (the watch's
/// `WATCH_*` reasons, the capture and cut failures of `pack run` and `attach`,
/// the cut's window statuses, the leftover ETW session) with its own plain
/// sentence. None of them claims a frame count, so the counts that follow in
/// [`CaptureDiag::human`] are never contradicted.
pub const REASONS: &[(&str, &str)] = &[
    ("WATCH_TOOL_EXITED_NO_PROCESS", "the run ended before a game process was seen"),
    ("WATCH_TOOL_EXITED_BEFORE_WORLD", "the run ended before the live log showed the world"),
    ("WATCH_TOOL_EXITED_SETTLING", "the run ended while waiting the settle time after the world"),
    ("WATCH_TOOL_EXITED_NO_WINDOW", "the run ended before one candidate showed the game window"),
    ("WATCH_SNAPSHOT_FAILED", "the process list could not be read"),
    ("WATCH_NO_SINGLE_WINDOW", "no single candidate showed the game window within the grace time"),
    ("WATCH_ENDED", "the capture watcher ended before a capture was started"),
    ("WATCHER_PANIC", "the capture watcher stopped unexpectedly"),
    ("CAPTURE_FAILED", "PresentMon was started or refused but gave no usable frames"),
    ("CAPTURE_NO_SERIES", "the capture reported OK but returned no frames"),
    ("PM_CAPTURE_TOO_SHORT", "the capture was too short to use"),
    ("CUT_FAILED", "the frames could not be cut to the measured windows"),
    (mbench_core::pmwin::UNCOVERED, "the capture did not cover a whole measured window"),
    (mbench_core::pmwin::NO_QPC, "a measured window has no QPC time to align the capture with"),
    (mbench_core::pmwin::NO_FRAMES, "the capture had no frames inside a measured window"),
    ("PM_SESSION_LEFT", "an mbench ETW session of this run was still running after the capture"),
];

/// A2b: the text of a code [`REASONS`] does not list; neutral, so it can never
/// contradict the frame counts that follow it.
pub const REASON_FALLBACK: &str = "the capture could not be used";

/// The plain text of a [`CaptureDiag::reason`] code.
pub fn reason_text(code: &str) -> &'static str {
    REASONS.iter().find(|(c, _)| *c == code).map_or(REASON_FALLBACK, |(_, t)| t)
}

/// SEC5-11: the opened target, held until PresentMon has exited.
struct Target(OwnedHandle);

impl Target {
    fn open(pid: u32) -> Option<Target> {
        // SAFETY: plain call; the returned handle is owned below.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
        // SAFETY: a fresh process handle owned by nobody else.
        Some(Target(unsafe { OwnedHandle::from_raw_handle(h.0) }))
    }

    fn exited(&self) -> bool {
        // SAFETY: valid process handle with SYNCHRONIZE; zero timeout.
        let w = unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) };
        w == WAIT_OBJECT_0
    }

    /// SR-1F-1: the image path of the **held** handle (`PROCESS_NAME_WIN32`,
    /// a 1024-unit buffer). `None` on a failed read or a truncated path (the
    /// returned length, with its NUL, fills the buffer).
    fn image(&self) -> Option<String> {
        #[cfg(test)]
        if let Some(f) = hooks::IMAGE_FAULT.with(|c| c.take()) {
            return match f {
                hooks::ImageFault::ReadFails => None,
                hooks::ImageFault::Truncated => image_from(&[b'x' as u16; IMAGE_BUF], IMAGE_BUF as u32),
            };
        }
        let mut buf = vec![0u16; IMAGE_BUF];
        let mut len = buf.len() as u32;
        // SAFETY: valid held process handle with PROCESS_QUERY_LIMITED_INFORMATION;
        // sized buffer; `len` in/out.
        unsafe { QueryFullProcessImageNameW(HANDLE(self.0.as_raw_handle()), PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
        image_from(&buf, len)
    }
}

/// UTF-16 buffer units for the held-handle image read (SR-1F-1: at least 1024).
const IMAGE_BUF: usize = 1024;

/// The read image path, or `None` when the length is 0 or fills the buffer.
fn image_from(buf: &[u16], len: u32) -> Option<String> {
    let n = len as usize;
    if n == 0 || n + 1 >= buf.len() {
        return None;
    }
    String::from_utf16(&buf[..n]).ok()
}

/// SR-1F-1 (V1-1F.1): which process image a capture may target: a file
/// directly or indirectly below `root` whose file name is one of
/// `exe_names` (ASCII case-insensitive), or a process whose image equals
/// exactly one of `exact_images` (a single file path, never a directory; a
/// runner child title exe). The caller supplies the target root, exe names
/// and optional exact paths; this crate has no profile.
#[derive(Debug, Clone, Copy)]
pub struct ImageRule<'a> {
    pub root: &'a Path,
    pub exe_names: &'a [&'a str],
    pub exact_images: &'a [PathBuf],
}

/// V1-1F.1: the `pm` env for a sweep, built once at sweep start:
/// `MBENCH_PRESENTMON` read here, once, exactly as `mbench`'s `pm_env` reads
/// it (an empty value is unset; never PATH), plus the S1 host env. The
/// sweep crate never reads the process env itself (its compiled-in places
/// gate); it calls this.
pub fn sweep_pm_env() -> crate::locate::PmEnv {
    crate::locate::PmEnv { presentmon: mbench_detect::sys::env_knob("MBENCH_PRESENTMON").filter(|v| !v.is_empty()).map(PathBuf::from), host: mbench_detect::sys::host_env() }
}

/// The fixed `PM_TARGET_IMAGE_REFUSED` text (never the path, image or root).
pub const IMAGE_REFUSED_MESSAGE: &str = "the target process is not the game for this run";

/// The comparison form of a final path, written exactly as
/// `mbench_sweep::paths::norm` (this crate cannot import it): `/` as `\`,
/// a `\\?\` prefix stripped only before a drive letter and `:`, any other
/// `\\?\` or a leading `\\` (UNC, device) refused, trailing `\` trimmed,
/// ASCII lower case; shorter than 2 or no `:` at index 1 refused; a bare
/// drive `x:` becomes `x:\`.
fn norm(p: &str) -> Option<String> {
    let s = p.replace('/', "\\");
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => rest.to_string(),
        Some(_) => return None,
        None if s.starts_with(r"\\") => return None,
        None => s,
    };
    let s = s.trim_end_matches('\\').to_ascii_lowercase();
    if s.len() < 2 || s.as_bytes()[1] != b':' {
        return None;
    }
    Some(if s.len() == 2 { format!("{s}\\") } else { s })
}

/// SR-1F-1, pure: `image` equals `rule.root` or lies below it
/// (equal-or-separator prefix on the normalised forms, never a substring or
/// bare prefix test), and its final component equals one of
/// `rule.exe_names` (ASCII case-insensitive); or `image` equals exactly one
/// of `rule.exact_images` on the normalised forms. An unnormalisable path or
/// an empty name list (with no exact image) is not allowed.
pub fn image_allowed(image: &str, rule: &ImageRule) -> bool {
    let Some(img) = norm(image) else { return false };
    let by_rule = norm(&rule.root.to_string_lossy()).is_some_and(|root| {
        let under = img == root || img.starts_with(&format!("{}\\", root.trim_end_matches('\\')));
        let name = img.rsplit('\\').next().unwrap_or("");
        under && rule.exe_names.iter().any(|n| n.eq_ignore_ascii_case(name))
    });
    let by_exact = rule.exact_images.iter().any(|p| norm(&p.to_string_lossy()).is_some_and(|e| e == img));
    by_rule || by_exact
}

/// `cfg(test)` fault hooks for the shared body (F-A3).
#[cfg(test)]
pub(crate) mod hooks {
    use mbench_core::SafeToken;
    use std::cell::{Cell, RefCell};

    #[derive(Debug, Clone, Copy)]
    pub enum ImageFault {
        ReadFails,
        Truncated,
    }

    thread_local! {
        /// The next held-handle image read fails or returns a truncated path.
        pub static IMAGE_FAULT: Cell<Option<ImageFault>> = const { Cell::new(None) };
        /// Replaces the launch id after the step-1 needle check (SR-1F-7 probe).
        pub static LAUNCH_ID_AFTER_STEP1: RefCell<Option<SafeToken>> = const { RefCell::new(None) };
        /// FIX4: wait ticks that saw the cancel flag set (the session is stopped on each while it runs).
        pub static CANCEL_STOPS: Cell<u32> = const { Cell::new(0) };
        /// Overrides the output mode choice (`Some(true)` = stdout mode with a fake recorder).
        pub static FORCE_STDOUT: Cell<Option<bool>> = const { Cell::new(None) };
    }
}

fn refusal(perm: PermState, code: &'static str, message: &str) -> Report {
    report(perm, code, 2, message.into())
}

fn done(report: Report) -> CaptureResult {
    CaptureResult { report, summary: None, header_drift: None, written: Vec::new(), series: None, diag: None, facts: RunFacts::default() }
}

/// Step 7: ingest `<staging>\capture.csv`. Sets the report's state on any
/// refusal; returns the capture only when its summary is `Valid`.
fn ingest_step(c: &mut CaptureResult, csv: &Path, exe: &VerifiedExe, pid: u32, launch_id: Option<SafeToken>) -> Option<PmCapture> {
    let r = &mut c.report;
    let fail = |r: &mut Report, state: &'static str, exit: u8, message: String| {
        r.state = state;
        r.exit = exit;
        r.message = message;
    };
    if !mbench_detect::fsread::exists_nofollow(csv) {
        r.csv = CsvFinding::Absent;
        fail(r, "PM_CAPTURE_TOO_SHORT", 5, "PresentMon wrote no capture file: the process presented no frames while it was traced; nothing was kept".into());
        return None;
    }
    let Some(hz) = ingest::qpc_frequency() else {
        fail(r, IngestErr::QpcFreq.code(), 5, "this machine's QPC frequency could not be read; nothing was kept".into());
        return None;
    };
    // `sha256_hex` is 64 lowercase hex digits; should it ever not be, the
    // capture is marked External, which can never clear FG_UNMEASURED.
    let provenance = SafeHex::new(&exe.sha256_hex()).map_or(PmProvenance::External, |h| PmProvenance::MbenchCapture { exe_sha256: h });
    let req = IngestReq { provenance, pinned_header: Some(PM261_HEADER_MBENCH), pid: Some(pid), qpc: QpcFreq { hz, assumed: false }, launch_id };
    match ingest::ingest_file(csv, &req) {
        Err(e) => {
            if let IngestErr::Csv(CsvErr::HeaderDrift { cols, first_diff }) = e {
                r.csv = CsvFinding::HeaderDrift;
                c.header_drift = Some((cols, first_diff));
            }
            fail(r, e.code(), 5, format!("{}; nothing was kept", e.message()));
            None
        }
        Ok(cap) => {
            r.csv = CsvFinding::HeaderOk { rows: cap.summary.n_rows };
            c.summary = Some(cap.summary.clone());
            match &cap.summary.validity {
                PmValidity::Valid => Some(cap),
                PmValidity::Invalid { codes } => {
                    let first = codes.first().map_or("PM_CAPTURE_INVALID", |c| c.as_str());
                    let all: Vec<&str> = codes.iter().map(|c| c.as_str()).collect();
                    fail(r, first, 5, format!("the capture is not valid ({}); nothing was kept", all.join(", ")));
                    None
                }
            }
        }
    }
}

/// §7; see the module docs for the order. Persists into the out dir; no
/// image rule (V1-1F.1: the shared body with `None`, behaviour unchanged).
pub fn run(input: Input, nonce: &mut dyn NonceSource, runner: &mut dyn Runner) -> CaptureResult {
    shared(input, None, true, nonce, runner)
}

/// V1-1F.1 (SR-1F-1, SR-1F-7): the capture for a sweep launch. The same
/// steps 1-7 as [`run`], plus the held-handle image check against `image`
/// straight after the target is opened (`PM_TARGET_IMAGE_REFUSED`, exit 2,
/// nothing staged or started). At step 8 the SR3 self-test still runs
/// (`PRIVACY_HIT`, no summary), then the staging folder is discarded instead
/// of promoted: `written` stays empty and the `Valid` summary is returned
/// in `summary`. Any other result returns no summary. The staging folder is
/// left only where [`run`] leaves it (`PM_STAGING_UNEXPECTED`).
pub fn run_unpersisted(input: Input, image: ImageRule<'_>, nonce: &mut dyn NonceSource, runner: &mut dyn Runner) -> CaptureResult {
    let mut c = shared(input, Some(image), false, nonce, runner);
    if c.report.state != "OK" {
        // FIX4: keep the counts of a failed ingest (or the absent file) as a diagnostic.
        c.diag = match (&c.summary, c.report.csv) {
            (Some(s), _) => Some(CaptureDiag::of(s)),
            (None, CsvFinding::Absent) => Some(CaptureDiag::absent()),
            _ => None,
        };
        // LF2-2: every failed capture that got as far as PresentMon keeps the run facts.
        if !c.facts.pm_args.is_empty() {
            c.diag.get_or_insert_with(CaptureDiag::default).facts = c.facts.clone();
        }
        c.summary = None;
    }
    c
}

/// The one body of [`run`] (`image: None`, `persist: true`) and
/// [`run_unpersisted`] (`image: Some`, `persist: false`).
fn shared(input: Input, image: Option<ImageRule<'_>>, persist: bool, nonce: &mut dyn NonceSource, runner: &mut dyn Runner) -> CaptureResult {
    let perm = input.perm;
    if let Err(e) = cmd::validate_capture(input.pid, input.seconds, input.own_pid) {
        return done(report(perm, e.code(), e.exit(), e.message()));
    }
    if let Some(id) = &input.launch_id {
        if !mbench_detect::sys::host_needles(input.host).self_test(id.as_str().as_bytes()).is_empty() {
            return done(report(perm, "PRIVACY_HIT", 4, "the launch id contains this PC's user or host name; choose another id; nothing was started".into()));
        }
    }
    #[allow(unused_mut)]
    let mut launch_id = input.launch_id.clone();
    #[cfg(test)]
    if let Some(id) = hooks::LAUNCH_ID_AFTER_STEP1.with(|c| c.borrow_mut().take()) {
        launch_id = Some(id);
    }
    let Some(target) = Target::open(input.pid) else {
        return done(refusal(perm, "PM_PID_NOT_FOUND", "no running process with that id could be opened"));
    };
    // One read of the held handle's image: the image rule and the output mode.
    let target_image = target.image();
    if let Some(rule) = &image {
        if !target_image.clone().is_some_and(|img| image_allowed(&img, rule)) {
            return done(refusal(perm, "PM_TARGET_IMAGE_REFUSED", IMAGE_REFUSED_MESSAGE));
        }
    }
    let exe = match input.exe {
        Ok(e) => e,
        Err(e) => return done(report(perm, e.code(), e.exit(), e.message())),
    };
    let verified = Some((exe.version(), exe.sha256_hex(), exe.signer_o().to_string()));
    let with_verified = |mut r: Report| -> Report {
        r.verified = verified.clone();
        r
    };
    if !perm.permitted() {
        return done(with_verified(report(perm, perm.code(), 6, perm.message().unwrap_or_default().to_string())));
    }
    let choice = match input.out {
        Some(p) => OutChoice::Explicit(p),
        None => OutChoice::Default,
    };
    let prep = match cmd::prepare_out(choice, input.roots, input.host) {
        Ok(p) => p,
        Err(e) => return done(with_verified(report(perm, e.code(), e.exit(), e.message()))),
    };
    let discard = |mut c: CaptureResult, prep: cmd::PreparedOut| -> CaptureResult {
        c.report.staging_removed = Some(prep.staging.discard());
        c.report = with_verified(c.report);
        c
    };
    let session = match etw::draw_free(input.own_pid, nonce, &etw::query) {
        Ok(s) => s,
        Err(e) => return discard(done(report(perm, e.code(), 7, "no free mbench ETW session name could be drawn".into())), prep),
    };
    #[allow(unused_mut)]
    let mut stdout_mode = cmd::stdout_mode(&exe.sha256_hex(), target_image.as_deref());
    #[cfg(test)]
    if let Some(f) = hooks::FORCE_STDOUT.with(|c| c.get()) {
        stdout_mode = f;
    }
    let req = Req { mode: Mode::Capture { pid: input.pid, seconds: input.seconds }, own_pid: input.own_pid, csv: &prep.csv, session: &session };
    let args = match if stdout_mode { cmd::build_stdout(&req) } else { cmd::build(&req) } {
        Ok(a) => a,
        Err(e) => return discard(done(report(perm, e.code(), e.exit(), e.message())), prep),
    };
    #[cfg(any(test, feature = "testkit"))]
    runner.before_spawn();
    if target.exited() {
        return discard(done(refusal(perm, "PM_PID_EXITED", "the target process exited before PresentMon was started")), prep);
    }
    let staging_dir = prep.staging.staging_dir().to_path_buf();
    let mut seen = false;
    let budget = Duration::from_secs(u64::from(input.seconds)) + input.slack;
    let start_unix_ms = unix_ms();
    let cancel = input.cancel;
    let mut tick = || {
        let running = etw::query(&session) == SessionState::Running;
        if !seen && running {
            seen = true;
        }
        // FIX4: end early on request by stopping our own session only (a
        // session not yet started is stopped on a later tick).
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            if running {
                etw::stop(&session);
            }
            #[cfg(test)]
            hooks::CANCEL_STOPS.with(|n| n.set(n.get() + 1));
        }
    };
    let res = if stdout_mode {
        let sink = crate::stream::Sink::new(staging_dir.clone(), crate::csv::MAX_FILE_BYTES, crate::live::current_tap());
        runner.run_streaming(&exe, &args, &staging_dir, &session, budget, &mut tick, sink)
    } else {
        runner.run(&exe, &args, &staging_dir, &session, budget, &mut tick)
    };
    let mut r = match res {
        Err(e) => report(perm, e.code(), e.exit(), e.message()),
        Ok(o) => {
            let mut r = map_outcome(perm, &o);
            r.pm_exit_code = o.exit_code;
            if o.timed_out() {
                // §4.4: our own session only (absent before PresentMon started).
                etw::stop(&session);
            }
            // Stdout mode: the file is only as good as its writer. A stand-in
            // runner without a sink report is refused too.
            if stdout_mode && r.state == "OK" {
                let sink = o.sink.unwrap_or(crate::stream::SinkOut { write_failed: true, finished: true, ..Default::default() });
                if let Some((state, exit, message)) = sink.refusal() {
                    r.state = state;
                    r.exit = exit;
                    r.message = message;
                }
            }
            r
        }
    };
    r.session_seen = seen;
    let facts = RunFacts { target_pids: vec![input.pid], pm_exit_code: r.pm_exit_code, start_unix_ms, stop_unix_ms: unix_ms(), session_seen: seen, pm_args: redacted_args(&args, &prep.csv) };
    let mut c = done(r);
    c.facts = facts;
    let mut cap = None;
    if c.report.state == "OK" {
        if let Err(e) = prep.staging.seal_check() {
            c.report.state = e.pm_code().unwrap_or("PM_STAGING_UNEXPECTED");
            c.report.exit = 3;
            c.report.message = "the staging folder held files other than PresentMon's capture file; they were left in place for you to look at".into();
        } else {
            cap = ingest_step(&mut c, &staging_dir.join(CSV_NAME), &exe, input.pid, launch_id);
        }
    }
    let r = &mut c.report;
    if (seen || r.pm_exit_code.is_some() || r.state == "PM_TIMEOUT") && etw::query(&session) == SessionState::Running {
        etw::stop(&session);
        r.flags.push("PM_SESSION_LEAKED");
    }
    drop(target);
    let cap = match cap {
        Some(cap) if c.report.state == "OK" => cap,
        _ => return discard(c, prep),
    };
    // Step 8 (SEC5-1b).
    let mut staging = prep.staging;
    let needles = mbench_detect::sys::host_needles(input.host);
    if !persist {
        // V1-1F.1 (SR-1F-7): the SR3 self-test, then the staging folder is
        // discarded; nothing reaches the out dir.
        if let Err(e) = ingest::out_files(&cap, &needles) {
            c.report.state = e.code();
            c.report.exit = e.exit();
            c.report.message = e.message();
            c.summary = None;
        } else {
            c.report.message = INGESTED_SENTENCE.into();
            c.series = Some(cap.private.series);
        }
        c.report.staging_removed = Some(staging.discard());
        c.report = with_verified(c.report);
        return c;
    }
    let staged = ingest::out_files(&cap, &needles).and_then(|f| ingest::stage_files(&mut staging, &f));
    if let Err(e) = staged {
        c.report.state = e.code();
        c.report.exit = e.exit();
        c.report.message = e.message();
        c.report.staging_removed = Some(staging.discard());
        c.report = with_verified(c.report);
        return c;
    }
    let keep: &[&str] = if input.keep_csv { &[CSV_NAME] } else { &[] };
    match ingest::promote(staging, keep) {
        Ok(removed) => {
            c.report.message = INGESTED_SENTENCE.into();
            c.report.kept_csv = input.keep_csv;
            c.report.staging_removed = Some(removed);
            c.written = [SUMMARY_NAME, CAPTURE_JSON_NAME].into_iter().chain(keep.iter().copied()).collect();
        }
        Err(e) => {
            c.report.state = e.code();
            c.report.exit = e.exit();
            c.report.message = e.message();
            // promote_with discards the staging folder on every failure before a move.
            c.report.staging_removed = None;
        }
    }
    c.report = with_verified(c.report);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::etw::{OsNonce, SessionName};
    use crate::selftest::RealRunner;
    use crate::spawn::{Captured, Outcome, SpawnErr};
    use mbench_core::pm::PmCode;
    use mbench_testkit::{self as tk, fake_presentmon, AuRight, FakePmMode, Sleeper};
    use std::ffi::OsString;

    /// Counts runs; optionally kills the sleeper in the SEC5-11 hook.
    struct Counting<'a> {
        n: usize,
        kill: Option<&'a mut Sleeper>,
    }
    impl Runner for Counting<'_> {
        fn run(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
            self.n += 1;
            RealRunner.run(exe, args, staging, session, budget, poll)
        }
        fn before_spawn(&mut self) {
            if let Some(s) = self.kill.as_mut() {
                s.kill();
            }
        }
    }
    fn counting<'a>() -> Counting<'a> {
        Counting { n: 0, kill: None }
    }

    /// The fake PresentMon ran to completion (exit 0) and wrote nothing: what 2.6.1
    /// does for a process without frames. Nothing is spawned.
    struct NoCsv;
    impl Runner for NoCsv {
        fn run(&mut self, _: &VerifiedExe, _: &[OsString], _: &Path, _: &SessionName, _: Duration, _: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
            Ok(Outcome { exit_code: Some(0), stdout: Captured::default(), stderr: Captured::default(), reader_timeout: false, sink: None })
        }
    }

    /// Only the shared report.
    fn run_r(i: Input, n: &mut dyn NonceSource, r: &mut dyn Runner) -> Report {
        run(i, n, r).report
    }

    struct Env {
        t: tk::TempDir,
        host: HostEnv,
        roots: Vec<PathBuf>,
    }
    impl Env {
        fn new() -> Env {
            let t = tk::protected_local_temp();
            let la = tk::mkdir(t.path(), "la");
            let host = HostEnv { local_appdata: Some(la), ..mbench_detect::sys::host_env() };
            let roots = mbench_detect::guard::protected_roots(&host, None);
            Env { t, host, roots }
        }
        fn pm_dir(&self) -> PathBuf {
            self.host.local_appdata.as_ref().unwrap().join("mbench").join("pm")
        }
        fn fake(&self, mode: FakePmMode, csv: Option<&[u8]>) -> VerifiedExe {
            let d = tk::mkdir(self.t.path(), "exe");
            VerifiedExe::for_test(&fake_presentmon(&d, mode, csv), None).unwrap()
        }
        fn input<'a>(&'a self, exe: VerifiedExe, pid: u32, out: Option<&'a Path>) -> Input<'a> {
            Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(exe), host: &self.host, roots: &self.roots, own_pid: std::process::id(), pid, seconds: 1, out, keep_csv: true, slack: DEFAULT_SLACK, launch_id: None, cancel: None }
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    fn header_csv() -> Vec<u8> {
        format!("{PM261_HEADER_MBENCH}\r\n").into_bytes()
    }

    /// A valid 2.6.1-shaped capture of `pid` (UTF-8 BOM and CRLF like the real
    /// file): 721 rows at 60 Hz on this machine's QPC clock, alternating
    /// `Intel XeSS-FG` / `Application`, so ~12 s, 360 application rows.
    fn valid_csv(pid: u32) -> Vec<u8> {
        let hz = ingest::qpc_frequency().unwrap();
        let step = hz / 60;
        let mut s = format!("\u{FEFF}{PM261_HEADER_MBENCH}\r\n");
        for i in 0..721u64 {
            let kind = if i % 2 == 0 { "Intel XeSS-FG" } else { "Application" };
            let app = kind == "Application";
            let (bp, bdc) = if i == 0 { ("NA", "NA") } else { ("16.666666667", "16.666666667") };
            let bas = if app { "33.333333333" } else { "0.0000" };
            let cpu = if app { "1.5000" } else { "0.0000" };
            let q = 1_000_000_000 + step * i;
            s.push_str(&format!("x.exe,{pid},0x1A2B3C,DXGI,1,0,0,Composed: Flip,{kind},{q},NA,{bp},{bdc},0.1,0.2,5.0,{},{bas},{cpu},{cpu},0.3000,4.0000,3.0000,1.0000,NA,NA,NA,NA\r\n", q - 10));
        }
        s.into_bytes()
    }

    /// True when `pid` appears in `v` as a whole digit run inside a string or
    /// key, or as the value of a number whose key mentions `pid`.
    fn holds_pid(v: &serde_json::Value, key: Option<&str>, pid: u32) -> bool {
        use serde_json::Value;
        let tok = pid.to_string();
        let whole = |t: &str| t.split(|c: char| !c.is_ascii_digit()).any(|d| d == tok);
        match v {
            Value::String(t) => whole(t),
            Value::Number(n) => key.is_some_and(|k| k.to_lowercase().contains("pid")) && n.as_u64() == Some(u64::from(pid)),
            Value::Array(a) => a.iter().any(|x| holds_pid(x, key, pid)),
            Value::Object(m) => m.iter().any(|(k, x)| whole(k) || holds_pid(x, Some(k), pid)),
            _ => false,
        }
    }

    fn read_summary(dir: &Path) -> PmSummary {
        serde_json::from_slice(&std::fs::read(dir.join(SUMMARY_NAME)).unwrap()).unwrap()
    }

    /// S5-13b / R5-3: PresentMon exits 0 and writes no `capture.csv` →
    /// `PM_CAPTURE_TOO_SHORT` (exit 5), with and without `--keep-csv`;
    /// nothing in the out dir, the staging folder removed.
    #[test]
    fn s5_13b_no_csv_is_too_short() {
        for keep in [false, true] {
            let e = Env::new();
            let s = Sleeper::start(60);
            let mut i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
            i.keep_csv = keep;
            let c = run(i, &mut OsNonce, &mut NoCsv);
            assert_eq!((c.report.state, c.report.exit, c.report.csv), ("PM_CAPTURE_TOO_SHORT", 5, CsvFinding::Absent), "keep {keep}");
            assert_eq!(c.report.staging_removed, Some(true));
            assert!(c.written.is_empty() && !c.report.kept_csv);
            assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
        }
    }

    /// §7 / S5-8 / S5-13a: pid 0, 4, own, a nonexistent pid, and `--seconds`
    /// 0 / 3601 are refused before any folder or process exists.
    #[test]
    fn pid_and_seconds_refusals() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let own = std::process::id();
        for (pid, secs, code) in [
            (0, 1, "PM_PID_REFUSED"),
            (4, 1, "PM_PID_REFUSED"),
            (own, 1, "PM_PID_REFUSED"),
            (0x3FFF_FFFC, 1, "PM_PID_NOT_FOUND"),
            (s.pid(), 0, "PM_SECONDS_OUT_OF_RANGE"),
            (s.pid(), 3601, "PM_SECONDS_OUT_OF_RANGE"),
        ] {
            let mut r = counting();
            let mut i = e.input(e.fake(FakePmMode::Normal, None), pid, None);
            i.seconds = secs;
            let rep = run_r(i, &mut OsNonce, &mut r);
            assert_eq!((rep.state, rep.exit, r.n), (code, 2, 0), "pid {pid} seconds {secs}");
            assert!(!e.pm_dir().exists(), "nothing created for {code}");
        }
    }

    /// SEC5-11: the target exits between the open and the spawn (the hook
    /// kills the sleeping helper) → `PM_PID_EXITED`, spawn counter 0, the
    /// staging folder removed again, nothing in the out dir.
    #[test]
    fn sec5_11_pid_exited_before_spawn() {
        let e = Env::new();
        let mut s = Sleeper::start(60);
        let pid = s.pid();
        let mut r = Counting { n: 0, kill: Some(&mut s) };
        let rep = run_r(e.input(e.fake(FakePmMode::Normal, Some(&header_csv())), pid, None), &mut OsNonce, &mut r);
        assert_eq!((rep.state, rep.exit, r.n), ("PM_PID_EXITED", 2, 0));
        assert_eq!(rep.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
    }

    /// FIX4: a PresentMon stand-in that runs until its ETW session is stopped
    /// (then it has written its CSV and exits 0, as 2.6.1 does), or until
    /// `limit` (= its full `--timed`; it then reports the overrun). After
    /// `set_after` ticks it sets `tool_exited`, as the Director host does when
    /// the launch tool returns.
    struct UntilStopped<'f> {
        csv: Vec<u8>,
        limit: Duration,
        set_after: u32,
        tool_exited: &'f AtomicBool,
    }
    impl Runner for UntilStopped<'_> {
        fn run(&mut self, _: &VerifiedExe, _: &[OsString], staging: &Path, _: &SessionName, _: Duration, poll: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
            let t0 = std::time::Instant::now();
            let mut ticks = 0u32;
            while t0.elapsed() < self.limit {
                std::thread::sleep(Duration::from_millis(10));
                poll();
                ticks += 1;
                if ticks == self.set_after {
                    self.tool_exited.store(true, Ordering::SeqCst);
                }
                if hooks::CANCEL_STOPS.with(|n| n.get()) > 0 {
                    tk::put(staging, CSV_NAME, &self.csv);
                    return Ok(Outcome { exit_code: Some(0), stdout: Captured::default(), stderr: Captured::default(), reader_timeout: false, sink: None });
                }
            }
            Ok(Outcome { exit_code: None, stdout: Captured::default(), stderr: Captured::default(), reader_timeout: false, sink: None })
        }
    }

    /// FIX4 (bug 2): the capture of a Director run ends when the launch tool
    /// returns: the cancel flag stops the session on the next wait tick, the
    /// CSV written up to then is ingested (`OK`, all 721 rows), long before
    /// the capture's full length. Without a cancel flag (CLI, sweep) the
    /// capture still runs its full length.
    #[test]
    fn fix4_cancel_ends_capture_and_keeps_csv() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let flag = AtomicBool::new(false);
        hooks::CANCEL_STOPS.with(|n| n.set(0));
        let mut i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
        i.keep_csv = false;
        i.cancel = Some(&flag);
        let mut r = UntilStopped { csv: valid_csv(s.pid()), limit: Duration::from_secs(20), set_after: 3, tool_exited: &flag };
        // The stand-in would run 20 s and report PM_TIMEOUT; OK proves the early end.
        let c = run(i, &mut OsNonce, &mut r);
        assert_eq!((c.report.state, c.report.exit, c.report.pm_exit_code), ("OK", 0, Some(0)), "{:?}", c.report);
        assert_eq!(c.report.csv, CsvFinding::HeaderOk { rows: 721 });
        assert!(c.summary.as_ref().is_some_and(|s| s.validity == PmValidity::Valid && s.n_application == 360));
        assert!(hooks::CANCEL_STOPS.with(|n| n.get()) >= 1);
        // No cancel flag: the stand-in runs to its limit (the full `--timed`).
        hooks::CANCEL_STOPS.with(|n| n.set(0));
        let other = AtomicBool::new(false);
        let i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
        let mut r = UntilStopped { csv: valid_csv(s.pid()), limit: Duration::from_millis(600), set_after: 3, tool_exited: &other };
        let c = run(i, &mut OsNonce, &mut r);
        assert_eq!(c.report.state, "PM_TIMEOUT", "{:?}", c.report);
        assert_eq!(hooks::CANCEL_STOPS.with(|n| n.get()), 0);
    }

    /// Stdout mode stand-in: records the arguments and whether the streaming
    /// path was taken; feeds `csv` to the sink in small chunks (as the pipe
    /// delivers it), optionally after planting a file where the sink writes,
    /// or reports `forced` instead of the sink's own result.
    struct Streamer {
        csv: Vec<u8>,
        plant: bool,
        forced: Option<crate::stream::SinkOut>,
        no_report: bool,
        args: Vec<OsString>,
        streamed: Option<bool>,
    }
    impl Streamer {
        fn new(csv: Vec<u8>) -> Streamer {
            Streamer { csv, plant: false, forced: None, no_report: false, args: Vec::new(), streamed: None }
        }
    }
    impl Runner for Streamer {
        fn run(&mut self, _: &VerifiedExe, args: &[OsString], staging: &Path, _: &SessionName, _: Duration, _: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
            self.args = args.to_vec();
            self.streamed = Some(false);
            tk::put(staging, CSV_NAME, &self.csv);
            Ok(Outcome { exit_code: Some(0), stdout: Captured::default(), stderr: Captured::default(), reader_timeout: false, sink: None })
        }
        fn run_streaming(&mut self, _: &VerifiedExe, args: &[OsString], staging: &Path, _: &SessionName, _: Duration, poll: &mut dyn FnMut(), mut sink: crate::stream::Sink) -> Result<Outcome, SpawnErr> {
            self.args = args.to_vec();
            self.streamed = Some(true);
            if self.plant {
                tk::put(staging, CSV_NAME, b"planted");
            }
            for c in self.csv.chunks(333) {
                sink.feed(c);
                poll();
            }
            let out = sink.finish();
            let sink = if self.no_report { None } else { Some(self.forced.unwrap_or(out)) };
            Ok(Outcome { exit_code: Some(0), stdout: Captured::default(), stderr: Captured::default(), reader_timeout: false, sink })
        }
    }

    fn without_bom(b: Vec<u8>) -> Vec<u8> {
        b.strip_prefix(b"\xEF\xBB\xBF").map(<[u8]>::to_vec).unwrap_or(b)
    }

    /// Stdout mode end to end through the capture body (stand-in recorder):
    /// `cmd::OUTPUT_STDOUT` instead of `--output_file <csv>`, mbench writes the
    /// file, the ingest accepts it (no BOM, as 2.6.1 writes stdout) with the
    /// same frame count as the file-mode capture of the same rows, and
    /// `--keep-csv` keeps exactly the bytes the recorder printed.
    #[test]
    fn stdout_mode_capture_is_written_by_mbench_and_ingested() {
        let s = Sleeper::start(60);
        let body = without_bom(valid_csv(s.pid()));
        // File mode (the fake's hash is not the pin): the file-writing path.
        let e = Env::new();
        let mut r = Streamer::new(valid_csv(s.pid()));
        let c = run(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut r);
        assert_eq!((c.report.state, r.streamed), ("OK", Some(false)), "{:?}", c.report);
        assert!(r.args.iter().any(|a| a == "--output_file") && !r.args.iter().any(|a| a == cmd::OUTPUT_STDOUT));
        let file_mode = c.summary.clone().expect("summary");
        // Stdout mode, forced (only the pinned exe gets it for real).
        let e = Env::new();
        let mut r = Streamer::new(body.clone());
        hooks::FORCE_STDOUT.with(|f| f.set(Some(true)));
        let c = run(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut r);
        hooks::FORCE_STDOUT.with(|f| f.set(None));
        assert_eq!((c.report.state, c.report.exit, r.streamed), ("OK", 0, Some(true)), "{:?}", c.report);
        assert!(r.args.iter().any(|a| a == cmd::OUTPUT_STDOUT) && !r.args.iter().any(|a| a == "--output_file"));
        assert!(!r.args.iter().any(|a| a.to_string_lossy().contains("capture.csv")), "no file path reaches the recorder");
        assert_eq!(c.report.csv, CsvFinding::HeaderOk { rows: 721 });
        let sum = c.summary.expect("summary");
        assert_eq!(sum.validity, PmValidity::Valid);
        assert_eq!((sum.n_rows, sum.n_application, sum.n_intel_xefg), (file_mode.n_rows, file_mode.n_application, file_mode.n_intel_xefg));
        assert_eq!((sum.app_fps, sum.displayed_fps, sum.duration_ms), (file_mode.app_fps, file_mode.displayed_fps, file_mode.duration_ms));
        assert_eq!(c.written, [SUMMARY_NAME, CAPTURE_JSON_NAME, CSV_NAME]);
        assert_eq!(std::fs::read(e.pm_dir().join(CSV_NAME)).unwrap(), body, "the kept file is exactly the recorder's stdout");
        assert_eq!(c.facts.pm_args.iter().filter(|a| a.as_str() == CSV_ARG_PLACEHOLDER).count(), 0);
    }

    /// Stdout mode: a failing writer (here: create-new refused because a file
    /// is already there), a writer that did not finish, a stand-in without a
    /// writer report, and a capture past the size cap are each refused and
    /// keep nothing; the staging folder is removed.
    #[test]
    fn stdout_mode_refuses_failed_unfinished_or_oversized_writes() {
        use crate::stream::{SinkOut, WRITE_FAILED};
        let s = Sleeper::start(60);
        let body = without_bom(valid_csv(s.pid()));
        type Case = (&'static str, Box<dyn Fn(&mut Streamer)>, &'static str, u8);
        let cases: [Case; 4] = [
            ("planted file", Box::new(|r: &mut Streamer| r.plant = true), WRITE_FAILED, 7),
            ("unfinished", Box::new(|r: &mut Streamer| r.forced = Some(SinkOut { finished: false, ..SinkOut::default() })), WRITE_FAILED, 7),
            ("no report", Box::new(|r: &mut Streamer| r.no_report = true), WRITE_FAILED, 7),
            ("too large", Box::new(|r: &mut Streamer| r.forced = Some(SinkOut { overflow: true, finished: true, ..SinkOut::default() })), "PM_CSV_TOO_LARGE", 5),
        ];
        for (what, set, code, exit) in cases {
            let e = Env::new();
            let mut r = Streamer::new(body.clone());
            set(&mut r);
            hooks::FORCE_STDOUT.with(|f| f.set(Some(true)));
            let c = run(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut r);
            hooks::FORCE_STDOUT.with(|f| f.set(None));
            assert_eq!((c.report.state, c.report.exit, r.streamed), (code, exit, Some(true)), "{what}: {:?}", c.report);
            assert!(c.report.message.ends_with("nothing was kept"), "{what}: {}", c.report.message);
            assert!(c.summary.is_none() && c.written.is_empty() && !c.report.kept_csv, "{what}");
            assert_eq!(c.report.staging_removed, Some(true), "{what}");
            assert_eq!(names(&e.pm_dir()), Vec::<String>::new(), "{what}");
        }
    }

    /// SEC5-1b: a valid capture without `--keep-csv` → exactly `summary.json`
    /// and `capture.json` in the out dir; the summary is the shareable part,
    /// valid, consistent, with the verified exe's hash as provenance.
    #[test]
    fn sec5_1b_valid_capture_writes_two_files() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let exe = e.fake(FakePmMode::Normal, Some(&valid_csv(s.pid())));
        let hash = exe.sha256_hex();
        let mut i = e.input(exe, s.pid(), None);
        i.keep_csv = false;
        let mut r = counting();
        let c = run(i, &mut OsNonce, &mut r);
        assert_eq!((c.report.state, c.report.exit, r.n), ("OK", 0, 1), "{:?}", c.report);
        assert_eq!(c.report.message, INGESTED_SENTENCE);
        assert_eq!(c.report.csv, CsvFinding::HeaderOk { rows: 721 });
        assert_eq!(c.written, [SUMMARY_NAME, CAPTURE_JSON_NAME]);
        assert!(!c.report.kept_csv);
        assert_eq!(c.report.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), ["capture.json", "summary.json"]);
        let sum = read_summary(&e.pm_dir());
        assert_eq!(Some(&sum), c.summary.as_ref());
        assert_eq!(sum.validity, PmValidity::Valid);
        assert_eq!(sum.check_invariants(), Ok(()));
        assert_eq!((sum.n_application, sum.n_intel_xefg, sum.n_other_pid), (360, 361, 0));
        assert_eq!(sum.provenance, PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&hash).unwrap() });
        let cap: PmCapture = serde_json::from_slice(&std::fs::read(e.pm_dir().join(CAPTURE_JSON_NAME)).unwrap()).unwrap();
        assert_eq!(cap.summary, sum);
        assert_eq!(cap.private.series.frames.len(), 721);
        let text = std::fs::read_to_string(e.pm_dir().join(SUMMARY_NAME)).unwrap();
        for secret in ["x.exe", "1A2B3C", "1a2b3c"] {
            assert!(!text.contains(secret), "summary.json holds {secret}");
        }
        // The pid is a real, run-dependent number: a substring test would trip
        // on counts and timings (360, 16.66..). Look for it only as a whole
        // token in strings/keys, or as the value of a pid-named number.
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(!holds_pid(&v, None, s.pid()), "summary.json holds the pid {}", s.pid());
    }

    /// R6-A5: `launch_id: Some("m1")` → the staged `summary.json` carries
    /// `"launch_id": "m1"` with the pinned provenance and passes
    /// `check_invariants`; `None` → no `launch_id` in the bytes.
    #[test]
    fn r6_a5_launch_id_reaches_summary() {
        let s = Sleeper::start(60);
        for id in [Some("m1"), None] {
            let e = Env::new();
            let exe = e.fake(FakePmMode::Normal, Some(&valid_csv(s.pid())));
            let hash = exe.sha256_hex();
            let mut i = e.input(exe, s.pid(), None);
            i.keep_csv = false;
            i.launch_id = id.map(|v| SafeToken::new(v).unwrap());
            let c = run(i, &mut OsNonce, &mut counting());
            assert_eq!((c.report.state, c.report.exit), ("OK", 0), "{:?}", c.report);
            let text = std::fs::read_to_string(e.pm_dir().join(SUMMARY_NAME)).unwrap();
            let sum = read_summary(&e.pm_dir());
            assert_eq!(sum.provenance, PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&hash).unwrap() });
            assert_eq!(sum.check_invariants(), Ok(()));
            match id {
                Some(v) => {
                    assert!(text.contains(&format!("\"launch_id\": \"{v}\"")), "{text}");
                    assert_eq!(sum.launch_id.as_ref().map(SafeToken::as_str), Some(v));
                }
                None => {
                    assert!(!text.contains("launch_id"), "{text}");
                    assert_eq!(sum.launch_id, None);
                }
            }
        }
    }

    /// R6-A5 / SEC-R6-4: a launch id equal to this host's user-name needle →
    /// `PRIVACY_HIT` (exit 4), spawn counter 0, nothing created. The name is
    /// read at runtime and never written into a committed file or a message.
    #[test]
    fn r6_a5_launch_id_privacy_hit() {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let Some(id) = SafeToken::new(&user).filter(|_| user.chars().count() >= mbench_core::privacy::MIN_NEEDLE_LEN) else {
            eprintln!("skipped: this user name is not a valid launch id or is too short to be a needle");
            return;
        };
        let e = Env::new();
        let s = Sleeper::start(60);
        let mut r = counting();
        let mut i = e.input(e.fake(FakePmMode::Normal, Some(&valid_csv(s.pid()))), s.pid(), None);
        i.launch_id = Some(id);
        let rep = run_r(i, &mut OsNonce, &mut r);
        assert_eq!((rep.state, rep.exit, r.n), ("PRIVACY_HIT", 4, 0));
        assert!(!rep.message.to_lowercase().contains(&user.to_lowercase()), "the message holds the name");
        assert!(!e.pm_dir().exists(), "nothing created");
    }

    /// SEC5-1b: with `--keep-csv` the raw CSV (byte-identical) joins the two
    /// files; a second capture replaces nothing and leaves no staging folder.
    #[test]
    fn sec5_1b_keep_csv_adds_capture_csv() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let csv = valid_csv(s.pid());
        let c = run(e.input(e.fake(FakePmMode::Normal, Some(&csv)), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!((c.report.state, c.report.exit), ("OK", 0), "{:?}", c.report);
        assert!(c.report.kept_csv);
        assert_eq!(c.written, [SUMMARY_NAME, CAPTURE_JSON_NAME, CSV_NAME]);
        assert_eq!(names(&e.pm_dir()), ["capture.csv", "capture.json", "summary.json"]);
        assert_eq!(std::fs::read(e.pm_dir().join("capture.csv")).unwrap(), csv);
        let before = std::fs::read(e.pm_dir().join(SUMMARY_NAME)).unwrap();
        let rep = run_r(e.input(e.fake(FakePmMode::Normal, Some(&csv)), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!((rep.state, rep.exit, rep.kept_csv), ("PM_KEEP_FAILED", 3, false));
        assert_eq!(names(&e.pm_dir()), ["capture.csv", "capture.json", "summary.json"], "no staging folder left");
        assert_eq!(std::fs::read(e.pm_dir().join(SUMMARY_NAME)).unwrap(), before, "existing file untouched");
    }

    /// SEC5-1b: an ingest result that is not `Valid` leaves nothing in the out
    /// dir (exit 5, the first validity code): a header-only file, a file of
    /// another PID only, a file with a QPC step back. The summary is still
    /// reported.
    #[test]
    fn sec5_1b_invalid_capture_keeps_nothing() {
        let s = Sleeper::start(60);
        let mut back = String::from_utf8(valid_csv(s.pid())).unwrap();
        let rows: Vec<&str> = back.split("\r\n").collect();
        let (r5, r6) = (rows[5].to_string(), rows[6].to_string());
        back = back.replacen(&r5, "@@", 1).replacen(&r6, &r5, 1).replacen("@@", &r6, 1);
        let other = valid_csv(s.pid() + 4);
        for (csv, code) in [(header_csv(), PmCode::PmCaptureTooShort), (other, PmCode::PmCaptureTooShort), (back.into_bytes(), PmCode::PmTimeNonmonotonic)] {
            let e = Env::new();
            let c = run(e.input(e.fake(FakePmMode::Normal, Some(&csv)), s.pid(), None), &mut OsNonce, &mut counting());
            assert_eq!((c.report.state, c.report.exit, c.report.kept_csv), (code.as_str(), 5, false), "{:?}", c.report);
            assert!(matches!(c.summary.as_ref().map(|s| &s.validity), Some(PmValidity::Invalid { .. })));
            assert_eq!(c.report.staging_removed, Some(true));
            assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
        }
    }

    /// SEC5-1b: an explicit `--out` (existing, protected) receives the three
    /// files (`--keep-csv`); no default folder is created.
    #[test]
    fn sec5_1a_explicit_out() {
        let e = Env::new();
        let out = tk::mkdir(e.t.path(), "out");
        let s = Sleeper::start(60);
        let rep = run_r(e.input(e.fake(FakePmMode::Normal, Some(&valid_csv(s.pid()))), s.pid(), Some(&out)), &mut OsNonce, &mut counting());
        assert_eq!((rep.state, rep.exit), ("OK", 0), "{rep:?}");
        assert_eq!(names(&out), ["capture.csv", "capture.json", "summary.json"]);
        assert!(!e.pm_dir().exists());
    }

    /// SEC5-1a: a runner that writes `capture.csv` then exits non-zero leaves
    /// nothing in the out dir.
    #[test]
    fn sec5_1a_csv_then_fail_keeps_nothing() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let rep = run_r(e.input(e.fake(FakePmMode::CsvThenFail, Some(&header_csv())), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!((rep.state, rep.exit, rep.pm_exit_code), ("PM_FAILED", 7, Some(3)));
        assert_eq!(rep.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
    }

    /// SEC5-1a: a runner that also writes `extra.bin` → `PM_STAGING_UNEXPECTED`
    /// (exit 3); `capture.csv` is not kept; the planted file is not deleted.
    #[test]
    fn sec5_1a_extra_file_is_unexpected() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let rep = run_r(e.input(e.fake(FakePmMode::Extra, Some(&header_csv())), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!((rep.state, rep.exit, rep.kept_csv), ("PM_STAGING_UNEXPECTED", 3, false));
        assert_eq!(rep.staging_removed, Some(false), "the staging folder keeps extra.bin");
        let left = names(&e.pm_dir());
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with(".staging-"));
        assert_eq!(names(&e.pm_dir().join(&left[0])), ["extra.bin"], "capture.csv deleted, extra.bin left");
    }

    /// Step 7: a CSV whose header is not the pinned 2.6.1 header is not kept;
    /// the R5-3 diagnostic carries integers only.
    #[test]
    fn header_drift_keeps_nothing() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let c = run(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!((c.report.state, c.report.exit, c.report.kept_csv, c.report.csv), ("PM_CSV_HEADER_DRIFT", 5, false, CsvFinding::HeaderDrift));
        assert!(c.header_drift.is_some());
        assert!(c.summary.is_none());
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
        // One renamed column: 28 columns, first difference at that index.
        let e = Env::new();
        let drift = String::from_utf8(valid_csv(s.pid())).unwrap().replacen("MsFlipDelay", "MsFlipDelay2", 1);
        let c = run(e.input(e.fake(FakePmMode::Normal, Some(drift.as_bytes())), s.pid(), None), &mut OsNonce, &mut counting());
        assert_eq!(c.report.state, "PM_CSV_HEADER_DRIFT");
        assert_eq!(c.header_drift, Some((28, 26)));
        assert!(!c.report.message.contains("MsFlipDelay"));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
    }

    /// S5-12 for capture: a runner that never exits is terminated at
    /// `seconds + slack`; `PM_TIMEOUT` (exit 7), nothing kept.
    #[test]
    fn timeout_keeps_nothing() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let mut i = e.input(e.fake(FakePmMode::NeverExits, None), s.pid(), None);
        i.slack = Duration::from_millis(500);
        let start = std::time::Instant::now();
        let rep = run_r(i, &mut OsNonce, &mut counting());
        assert_eq!((rep.state, rep.exit), ("PM_TIMEOUT", 7));
        assert!(start.elapsed() < Duration::from_secs(15));
        assert_eq!(rep.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
    }

    /// S5-11 for capture: no permission → exit 6, nothing created or started.
    #[test]
    fn needs_permission_starts_nothing() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let mut r = counting();
        let mut i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
        i.perm = PermState::NeedsPermission;
        let rep = run_r(i, &mut OsNonce, &mut r);
        assert_eq!((rep.state, rep.exit, r.n), ("NEEDS_PERMISSION", 6, 0));
        assert!(!e.pm_dir().exists());
    }

    /// R4-A2 for `pm capture` against the sleeping helper: a weak
    /// pre-existing `lbench\pm` (AU add-subdirectory, AU delete) → exit 3
    /// `PM_OUT_DIR_WEAK_ACL`, spawn counter 0, no `.staging-*`.
    #[test]
    fn r4_a2_weak_out_dir_capture() {
        for right in [AuRight::AddSubdirectory, AuRight::Delete] {
            let e = Env::new();
            let pm = tk::mkdir_user_owned(e.host.local_appdata.as_ref().unwrap(), "mbench\\pm");
            tk::grant_authenticated_users(&pm, right);
            let s = Sleeper::start(60);
            let mut r = counting();
            let rep = run_r(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut r);
            assert_eq!((rep.state, rep.exit, r.n), ("PM_OUT_DIR_WEAK_ACL", 3, 0), "{right:?}");
            assert_eq!(names(&pm), Vec::<String>::new(), "{right:?}");
        }
    }

    /// R4-A3 for capture: the parent of an explicit `--out` grants AU delete.
    #[test]
    fn r4_a3_weak_ancestor_capture() {
        let e = Env::new();
        let parent = tk::mkdir(e.t.path(), "parent");
        let out = tk::mkdir(e.t.path(), "parent\\out");
        tk::grant_authenticated_users(&parent, AuRight::Delete);
        let s = Sleeper::start(60);
        let mut r = counting();
        let rep = run_r(e.input(e.fake(FakePmMode::Normal, None), s.pid(), Some(&out)), &mut OsNonce, &mut r);
        assert_eq!((rep.state, rep.exit, r.n), ("PM_OUT_DIR_WEAK_ACL", 3, 0));
        assert_eq!(names(&out), Vec::<String>::new());
    }

    /// SEC5-7: an out folder holding U+FF02 or `é` → `PM_PATH_NOT_ASCII`
    /// (exit 2) before any staging folder or process exists.
    #[test]
    fn sec5_7_non_ascii_out_refused_before_spawn() {
        for name in ["q\u{FF02}x", "caf\u{e9}"] {
            let e = Env::new();
            let out = tk::mkdir(e.t.path(), name);
            let s = Sleeper::start(60);
            let mut r = counting();
            let rep = run_r(e.input(e.fake(FakePmMode::Normal, None), s.pid(), Some(&out)), &mut OsNonce, &mut r);
            assert_eq!((rep.state, rep.exit, r.n), ("PM_PATH_NOT_ASCII", 2, 0), "{name}");
            assert_eq!(names(&out), Vec::<String>::new());
        }
    }

    /// R4-A6 for capture: a planted `.staging-x` in the pm out dir refuses.
    #[test]
    fn planted_leftover_refuses_capture() {
        let e = Env::new();
        mbench_detect::out::ensure_out_dir(&e.pm_dir(), &e.roots, &e.host).unwrap();
        tk::mkdir(&e.pm_dir(), ".staging-x");
        let s = Sleeper::start(60);
        let mut r = counting();
        let rep = run_r(e.input(e.fake(FakePmMode::Normal, None), s.pid(), None), &mut OsNonce, &mut r);
        assert_eq!((rep.state, rep.exit, r.n), ("PM_STAGING_LEFTOVER", 3, 0));
        assert!(e.pm_dir().join(".staging-x").is_dir(), "never deleted");
    }

    // ---- V1-1F.1 (F-A3) ----

    fn sleeper_rule_parts(s: &Sleeper) -> (PathBuf, String) {
        let _ = s;
        // The helper path holds `..` components; the image read gives the final path.
        let exe = std::fs::canonicalize(tk::helper_exe("mbench-sleeper")).unwrap();
        (exe.parent().unwrap().to_path_buf(), exe.file_name().unwrap().to_string_lossy().into_owned())
    }

    fn unpersisted(e: &Env, s: &Sleeper, rule: ImageRule<'_>, r: &mut Counting) -> CaptureResult {
        let mut i = e.input(e.fake(FakePmMode::Normal, Some(&valid_csv(s.pid()))), s.pid(), None);
        i.keep_csv = false;
        i.launch_id = Some(SafeToken::new("abcd1234-3-0").unwrap());
        run_unpersisted(i, rule, &mut OsNonce, r)
    }

    /// F-A3: a valid capture through `run_unpersisted` returns the `Valid`
    /// summary, writes nothing to the out dir and removes its staging folder.
    /// FIX4 (bug 1 diagnosis): a failed unpersisted capture says why, in
    /// counts only: no capture file at all, or the counts of a file whose
    /// kept swap chain holds too few application frames.
    #[test]
    fn fix4_failed_capture_diag_counts_only() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let (root, name) = sleeper_rule_parts(&s);
        let names_ = [name.as_str()];
        let rule = || ImageRule { root: &root, exe_names: &names_, exact_images: &[] };
        let i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
        let c = run_unpersisted(i, rule(), &mut OsNonce, &mut NoCsv);
        assert_eq!((c.report.state, c.summary.is_none()), ("PM_CAPTURE_TOO_SHORT", true), "{:?}", c.report);
        let d = c.diag.expect("diag");
        assert!(d.csv_absent && d.human().starts_with("no capture file"), "{d:?}");
        // A file of 40 rows (20 application frames): counts, never a name or PID.
        let short: Vec<u8> = {
            let full = String::from_utf8(valid_csv(s.pid())).unwrap();
            full.lines().take(41).map(|l| format!("{l}\r\n")).collect::<String>().into_bytes()
        };
        let mut r = counting();
        let i = e.input(e.fake(FakePmMode::Normal, Some(&short)), s.pid(), None);
        let c = run_unpersisted(i, rule(), &mut OsNonce, &mut r);
        assert_eq!((c.report.state, c.summary.is_none()), ("PM_CAPTURE_TOO_SHORT", true), "{:?}", c.report);
        let d = c.diag.expect("diag");
        assert_eq!((d.csv_absent, d.n_rows, d.n_application, d.n_other_pid, d.n_other_swapchain), (false, 40, 20, 0, 0), "{d:?}");
        let h = d.human();
        assert!(h.contains("40 rows") && h.contains("20 application frames") && !h.contains("x.exe") && !h.contains(&s.pid().to_string()), "{h}");
        // A valid capture carries no diag.
        let c = unpersisted(&e, &s, rule(), &mut counting());
        assert_eq!((c.report.state, c.diag), ("OK", None));
    }

    /// F1: once PresentMon ran (pm_args set, a target chosen) the line gives the
    /// reason first and then the capture counts, never "none chosen"; "none
    /// chosen" only when no target was chosen.
    #[test]
    fn f1_human_reason_then_counts_once_presentmon_ran() {
        let facts = RunFacts { target_pids: vec![4242], pm_args: vec!["--process_id".into(), "4242".into()], ..Default::default() };
        let cands = vec![(4242, "vodka.exe".to_string())];
        let d = CaptureDiag { reason: "CAPTURE_FAILED".into(), candidates: cands.clone(), facts: facts.clone(), n_rows: 40, n_application: 20, duration_ms: 300.0, ..Default::default() };
        assert_eq!(d.human(), "CAPTURE_FAILED: PresentMon was started or refused but gave no usable frames; capture file with 40 rows: 20 application frames over 0.3 s on the kept swap chain, 0 rows of other swap chains, 0 rows of other processes");
        // A missing capture file.
        let d = CaptureDiag { reason: "CAPTURE_FAILED".into(), candidates: cands.clone(), facts, csv_absent: true, ..Default::default() };
        assert_eq!(d.human(), "CAPTURE_FAILED: PresentMon was started or refused but gave no usable frames; no capture file: PresentMon saw no frame of the target process");
        // No target chosen (PresentMon never ran): "none chosen" stays.
        let d = CaptureDiag::of_candidates(cands);
        assert_eq!(d.human(), "1 candidate processes, none chosen: 4242 vodka.exe");
    }

    /// A2b: every reason code has its own sentence (none is the fallback, no two
    /// alike); an unlisted code gets the neutral fallback, which never says
    /// "no frames" next to frame counts.
    #[test]
    fn a2b_every_reason_code_has_its_own_text() {
        let mut seen = std::collections::HashSet::new();
        for (c, t) in REASONS {
            assert_eq!(reason_text(c), *t, "{c}");
            assert!(!t.is_empty() && *t != REASON_FALLBACK && seen.insert(*t), "{c}: {t}");
        }
        for c in [mbench_core::pmwin::UNCOVERED, mbench_core::pmwin::NO_QPC, mbench_core::pmwin::NO_FRAMES, "PM_CAPTURE_TOO_SHORT", "WATCH_ENDED"] {
            assert_ne!(reason_text(c), REASON_FALLBACK, "{c}");
        }
        assert_eq!(reason_text("SOMETHING_NEW"), REASON_FALLBACK);
        let facts = RunFacts { target_pids: vec![4242], pm_args: vec!["--process_id".into(), "4242".into()], ..Default::default() };
        let d = CaptureDiag { reason: "SOMETHING_NEW".into(), facts, n_rows: 40, n_application: 20, duration_ms: 300.0, ..Default::default() };
        assert_eq!(d.human(), "SOMETHING_NEW: the capture could not be used; capture file with 40 rows: 20 application frames over 0.3 s on the kept swap chain, 0 rows of other swap chains, 0 rows of other processes");
    }

    /// LF2-2 (live 2026-12-16: PM_CAPTURE_TOO_SHORT without a capture file):
    /// a CSV-absent result carries the run facts: the target pid, PresentMon's
    /// exit code, start and stop times, whether the session was seen, and the
    /// arguments with the capture file path replaced (no user folder).
    #[test]
    fn lf2_2_csv_absent_carries_run_facts() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let (root, name) = sleeper_rule_parts(&s);
        let names_ = [name.as_str()];
        let i = e.input(e.fake(FakePmMode::Normal, None), s.pid(), None);
        let c = run_unpersisted(i, ImageRule { root: &root, exe_names: &names_, exact_images: &[] }, &mut OsNonce, &mut NoCsv);
        assert_eq!(c.report.state, "PM_CAPTURE_TOO_SHORT");
        let d = c.diag.expect("diag");
        assert!(d.csv_absent);
        let f = &d.facts;
        assert_eq!(f.target_pids, vec![s.pid()]);
        assert_eq!(f.pm_exit_code, Some(0));
        let (a, b) = (f.start_unix_ms.expect("start"), f.stop_unix_ms.expect("stop"));
        assert!(a > 1_700_000_000_000 && b >= a, "{a} {b}");
        assert!(!f.session_seen, "the stub runner starts no session");
        let pid_s = s.pid().to_string();
        assert!(f.pm_args.contains(&pid_s), "{:?}", f.pm_args);
        assert!(f.pm_args.iter().any(|x| x.as_str() == CSV_ARG_PLACEHOLDER), "{:?}", f.pm_args);
        let la = e.host.local_appdata.as_ref().unwrap().to_string_lossy().to_ascii_lowercase();
        assert!(!f.pm_args.iter().any(|x| x.to_ascii_lowercase().contains(&la)), "no user folder in the args: {:?}", f.pm_args);
        let line = d.facts_line();
        assert!(line.contains(&format!("target pid {pid_s}")) && line.contains("PresentMon exit 0") && line.contains("session seen no"), "{line}");
        let json = d.to_json();
        for k in ["target_pids", "pm_exit_code", "start_unix_ms", "stop_unix_ms", "session_seen", "pm_args"] {
            assert!(json.contains(k), "{k}: {json}");
        }
    }

    #[test]
    fn f3_run_unpersisted() {
        let e = Env::new();
        let s = Sleeper::start(60);
        let (root, name) = sleeper_rule_parts(&s);
        let names_ = [name.as_str()];
        let mut r = counting();
        let c = unpersisted(&e, &s, ImageRule { root: &root, exe_names: &names_, exact_images: &[] }, &mut r);
        assert_eq!((c.report.state, c.report.exit, r.n), ("OK", 0, 1), "{:?}", c.report);
        assert_eq!(c.report.message, INGESTED_SENTENCE);
        let sum = c.summary.expect("summary returned");
        assert_eq!(sum.validity, PmValidity::Valid);
        assert_eq!(sum.check_invariants(), Ok(()));
        assert_eq!(sum.launch_id.as_ref().map(SafeToken::as_str), Some("abcd1234-3-0"));
        assert!(c.written.is_empty());
        assert!(!c.report.kept_csv);
        assert_eq!(c.report.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new(), "no summary.json / capture.json / staging");
        // V1-8 MO-2: the private series comes back in memory only.
        assert!(c.series.as_ref().is_some_and(|s| !s.frames.is_empty()));
    }

    /// F-A3 / SR-1F-1 / SR-1F-2 on the real held handle of a sleeping helper:
    /// a root not holding its image, a name not allowed, no names, a failed
    /// and a truncated image read each refuse `PM_TARGET_IMAGE_REFUSED`
    /// (exit 2) before anything is staged or started, with the fixed text.
    #[test]
    fn f3_image_refused() {
        let s = Sleeper::start(60);
        let (root, name) = sleeper_rule_parts(&s);
        let other = tk::temp();
        let upper = name.to_ascii_uppercase();
        let refused = |rule: ImageRule<'_>, fault: Option<hooks::ImageFault>, what: &str| {
            let e = Env::new();
            let mut r = counting();
            hooks::IMAGE_FAULT.with(|c| c.set(fault));
            let c = unpersisted(&e, &s, rule, &mut r);
            hooks::IMAGE_FAULT.with(|c| c.set(None));
            assert_eq!((c.report.state, c.report.exit, r.n), ("PM_TARGET_IMAGE_REFUSED", 2, 0), "{what}: {:?}", c.report);
            assert_eq!(c.report.message, IMAGE_REFUSED_MESSAGE, "{what}");
            let low = c.report.message.to_lowercase();
            assert!(!low.contains(&root.to_string_lossy().to_lowercase()) && !low.contains(&name.to_lowercase()) && !low.contains("\\"), "{what}: the message holds a path");
            assert!(c.summary.is_none() && c.written.is_empty(), "{what}");
            assert!(!e.pm_dir().exists(), "{what}: nothing staged");
        };
        let n1 = [name.as_str()];
        refused(ImageRule { root: other.path(), exe_names: &n1, exact_images: &[] }, None, "root without the image");
        refused(ImageRule { root: &root, exe_names: &["larp.exe"], exact_images: &[] }, None, "name not allowed");
        refused(ImageRule { root: &root, exe_names: &[], exact_images: &[] }, None, "empty names");
        refused(ImageRule { root: &root, exe_names: &n1, exact_images: &[] }, Some(hooks::ImageFault::ReadFails), "read fails");
        refused(ImageRule { root: &root, exe_names: &n1, exact_images: &[] }, Some(hooks::ImageFault::Truncated), "truncated read");
        // Allowed: the root that holds the image and its name (any ASCII case).
        for nm in [name.as_str(), upper.as_str()] {
            let e = Env::new();
            let mut r = counting();
            let c = unpersisted(&e, &s, ImageRule { root: &root, exe_names: &[nm], exact_images: &[] }, &mut r);
            assert_eq!((c.report.state, r.n), ("OK", 1), "{nm}: {:?}", c.report);
        }
        // Source check: `run` passes `None` to the shared body; `run_unpersisted` `Some`.
        let src = include_str!("capture.rs");
        let body = |f: &str| {
            let at = src.find(f).unwrap();
            let rest = &src[at..];
            rest[..rest.find("\n}\n").unwrap()].to_string()
        };
        assert!(body("pub fn run(input: Input,").contains("shared(input, None, true, nonce, runner)"));
        assert!(body("pub fn run_unpersisted(").contains("shared(input, Some(image), false, nonce, runner)"));
        let sh = body("fn shared(");
        let open = sh.find("Target::open(input.pid)").unwrap();
        let check = sh.find("image_allowed(&img, rule)").unwrap();
        let exe = sh.find("let exe = match input.exe").unwrap();
        assert!(open < check && check < exe, "the image check comes straight after the open, before the exe and any staging");
    }

    /// F-A3 / SR-1F-1: the pure image rule over string vectors.
    #[test]
    fn f3_image_rule_vectors() {
        let ok = |img: &str, root: &str, names: &[&str]| image_allowed(img, &ImageRule { root: Path::new(root), exe_names: names, exact_images: &[] });
        let l = ["larp.exe"];
        assert!(ok(r"C:\g\t\bin\larp.exe", r"C:\g\t", &l), "(1)");
        assert!(!ok(r"C:\g\t\bin\other.exe", r"C:\g\t", &l), "(2)");
        assert!(!ok(r"C:\g\t2\larp.exe", r"C:\g\t", &l), "(3) sibling prefix");
        assert!(ok(r"C:\g\t\bin\LARP.EXE", r"C:\g\t", &l), "(4) case");
        assert!(ok(r"C:\g\t\larp.exe", r"\\?\C:\g\t", &l), "(5) \\\\?\\ root");
        assert!(ok(r"\\?\C:\g\t\larp.exe", r"C:\g\t", &l), "(5) reverse");
        assert!(!ok(r"\\srv\share\t\larp.exe", r"\\srv\share\t", &l), "(6) UNC");
        assert!(!ok(r"\\?\UNC\srv\share\t\larp.exe", r"\\?\UNC\srv\share\t", &l), "(6) \\\\?\\UNC");
        assert!(!ok(r"C:\g\t\larp.exe", r"\\srv\share\t", &l), "(6) UNC root");
        assert_eq!(ok("C:/g/t/bin/larp.exe", "C:/g/t", &l), ok(r"C:\g\t\bin\larp.exe", r"C:\g\t", &l), "(7) slashes");
        assert_eq!(ok("C:/g/t2/larp.exe", "C:/g/t", &l), ok(r"C:\g\t2\larp.exe", r"C:\g\t", &l), "(7) slashes, sibling");
        assert!(ok(r"C:\g\t\larp.exe", r"C:\g\t\", &l), "(8) trailing separator");
        assert!(!ok(r"C:\g\t2\larp.exe", r"C:\g\t\", &l), "(8) trailing separator, sibling");
        assert!(!ok(r"C:\g\t\bin\larp.exe", r"C:\g\t", &[]), "(9) no names");
        assert!(!ok(r"C:\g", r"C:\g\t", &["g"]), "(10) the root's parent");
        assert!(!ok(r"C:\g\larp.exe", r"C:\g\t", &l), "(10) beside the root");
        assert!(!ok("", r"C:\g\t", &l) && !ok("larp.exe", r"C:\g\t", &l) && !ok(r"C:\g\t\larp.exe", "", &l), "unnormalisable");
        // S2b: a runner runtime layout (runtime dir + runtime exe name): its own exe is
        // accepted; the test-copy layout, a sibling folder and another exe under the same
        // folder are refused. An exact child-title path is accepted only as that exact path.
        let v = ["vodka.exe"];
        let rt = r"C:\r\VODKA";
        assert!(ok(r"C:\r\VODKA\vodka.exe", rt, &v), "(11) runtime exe");
        assert!(ok(r"C:\r\vodka\VODKA.EXE", rt, &v), "(11) case");
        assert!(!ok(r"C:\g\t\bin\larp.exe", rt, &v), "(12) test-copy exe not under runtime root");
        assert!(!ok(r"C:\r\VODKA2\vodka.exe", rt, &v), "(12) sibling folder");
        assert!(!ok(r"C:\r\VODKA\game_scarlett_master.exe", rt, &v), "(12) other exe in runtime dir");
        assert!(!ok(r"C:\g\t\bin\larp.exe", rt, &v), "(12) larp.exe not allowed for a runner");
        let exact = [std::path::PathBuf::from(r"C:\g\Game\game_scarlett_master.exe")];
        let okx = |img: &str| image_allowed(img, &ImageRule { root: Path::new(rt), exe_names: &v, exact_images: &exact });
        assert!(okx(r"C:\g\Game\game_scarlett_master.exe"), "(13) exact child title");
        assert!(okx(r"\\?\C:\g\Game\GAME_SCARLETT_MASTER.EXE"), "(13) exact, case/prefix");
        assert!(okx(r"C:/g/Game/game_scarlett_master.exe"), "(13) exact, slashes");
        assert!(!okx(r"C:\g\Game2\game_scarlett_master.exe"), "(14) not a directory prefix");
        assert!(!okx(r"C:\g\Game\game_scarlett_master.exe.bak"), "(14) not a name prefix");
        assert!(!okx(r"C:\g\Game\other.exe"), "(14) other exe in the title folder");
        assert!(!okx(r"C:\g\Game"), "(14) a folder is not an image");
        assert!(!image_allowed(r"\g\Game\game_scarlett_master.exe", &ImageRule { root: Path::new(rt), exe_names: &[], exact_images: &exact }), "(14) relative image");
        assert!(!image_allowed(r"C:\g\Game\game_scarlett_master.exe", &ImageRule { root: Path::new(rt), exe_names: &[], exact_images: &[std::path::PathBuf::from(r"\\srv\share\game_scarlett_master.exe")] }), "(14) UNC exact");
        // Empty names with no exact path still refuse everything.
        assert!(!image_allowed(r"C:\r\VODKA\vodka.exe", &ImageRule { root: Path::new(rt), exe_names: &[], exact_images: &[] }), "(14) no names");
    }

    /// F-A3 / SR-1F-7: a valid capture whose launch id holds a host needle
    /// (set after step 1 through the hook) → `PRIVACY_HIT`, no summary, the
    /// staging folder removed, nothing in the out dir.
    #[test]
    fn f3_privacy_hit() {
        let needle = ["USERNAME", "COMPUTERNAME"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| SafeToken::new(v).is_some() && v.chars().count() >= mbench_core::privacy::MIN_NEEDLE_LEN);
        let Some(needle) = needle else {
            eprintln!("skipped: no host name is a valid launch id long enough to be a needle");
            return;
        };
        let e = Env::new();
        let s = Sleeper::start(60);
        let (root, name) = sleeper_rule_parts(&s);
        let n1 = [name.as_str()];
        hooks::LAUNCH_ID_AFTER_STEP1.with(|c| *c.borrow_mut() = SafeToken::new(&needle));
        let mut r = counting();
        let c = unpersisted(&e, &s, ImageRule { root: &root, exe_names: &n1, exact_images: &[] }, &mut r);
        hooks::LAUNCH_ID_AFTER_STEP1.with(|c| *c.borrow_mut() = None);
        assert_eq!((c.report.state, c.report.exit, r.n), ("PRIVACY_HIT", 4, 1), "{:?}", c.report);
        assert!(c.summary.is_none());
        assert!(c.written.is_empty());
        assert_eq!(c.report.staging_removed, Some(true));
        assert_eq!(names(&e.pm_dir()), Vec::<String>::new());
        assert!(!c.report.message.to_lowercase().contains(&needle.to_lowercase()));
    }
}
