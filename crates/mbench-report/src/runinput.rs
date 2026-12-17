// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench-runinput/1`: the untrusted run input (v0 has no Director).
//!
//! - `deny_unknown_fields`; every string is a validated newtype.
//! - Windows come embedded (`{"kind":"embedded","doc":...}`) or by path
//!   (`{"kind":"path","path":"..."}`); the tag is explicit (SEC-F4).
//! - Path fields (`windows.path`, `setup`) pass S1's `validate_fixed_path`, then
//!   a no-follow plain-file check, before any open (SEC-F4). All file access
//!   goes through [`InputFs`] so tests can count probes and opens.
//! - Each `WindowsDoc` must say `mbench-windows/1` exactly, hold ≤ 64
//!   `by_target` keys, and pass the named ranges (R3-3, carry-over 4).
//! - S5 §8 / SEC5-4: `presentmon` is optional and never trusted. A launch's
//!   in-memory `presentmon` is computed from its `pm_capture` (a hash-bound,
//!   self-attested `summary.json` read through the same path rules, ≤ 64 KiB
//!   each and ≤ 4 MiB over all launches), its SEC5-4 invariants, and
//!   `mbench_presentmon::fg_evidence` against the launch's id (R6-2: the
//!   summary's `launch_id` must equal it, so one summary clears at most one
//!   launch) and whole-scene rendered fps (R1-2). `presentmon: true` without
//!   a capture and `presentmon: false` with one are refused. Launches may
//!   share one summary file; each reference is read, hashed and counted.

use crate::run::{fps_ok, Arm, FgConf, Role, SceneClass, SceneId};
use crate::setup_in::{SetupErr, SetupIn};
use mbench_core::pm::PmSummary;
use mbench_core::{SafeHex, SafeSchema, SafeToken, WindowsDoc, BY_TARGET_MAX, WINDOWS_SCHEMA};
use mbench_detect::fsread::{self, ReadErr};
use mbench_detect::paths::{validate_fixed_path, PathReject};
use mbench_presentmon::fg::{fg_evidence, FgEvidence, PmFgCode, PmFgConf};
use mbench_stats::{Code, Finite};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const RUNINPUT_SCHEMA: &str = "mbench-runinput/1";
pub const RUN_INPUT_CAP: u64 = 1024 * 1024;
pub const WINDOWS_FILE_CAP: u64 = 64 * 1024 * 1024;
pub const WINDOWS_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const SETUP_CAP: u64 = 1024 * 1024;
pub const MAX_WINDOWS_PER_LAUNCH: usize = 100_000;
pub const MAX_WINDOWS_TOTAL: usize = 1_000_000;
pub const MAX_T_MS: i64 = 172_800_000;
pub const MAX_N_FRAMES: u32 = 100_000;
pub const MAX_FPS: f64 = 10_000.0;
pub const MAX_SCENES: usize = 64;
pub const MAX_LAUNCHES: usize = 256;
/// SEC5-4: one `pm_capture` summary file.
pub const PM_SUMMARY_CAP: u64 = 64 * 1024;
/// SEC5-4: all `pm_capture` summary files of one run input together.
pub const PM_SUMMARY_TOTAL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum WindowsSrc {
    Embedded { doc: Box<WindowsDoc> },
    Path { path: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchIn {
    pub id: SafeToken,
    pub arm: Arm,
    pub block: u32,
    pub role: Role,
    pub windows: WindowsSrc,
    pub fg_configured: FgConf,
    /// Kept for compatibility (SEC5-4): never copied into [`Launch`].
    #[serde(default)]
    pub presentmon: Option<bool>,
    /// S5 §8: the launch's PresentMon capture summary.
    #[serde(default)]
    pub pm_capture: Option<PmCaptureRef>,
    #[serde(default)]
    pub setup_ref: Option<SafeToken>,
}

/// S5 §8: a `summary.json` written by `mbench pm capture` and its SHA-256.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmCaptureRef {
    pub path: String,
    pub sha256: SafeHex,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneIn {
    pub sid: SceneId,
    pub class: SceneClass,
    pub t_start_ms: i64,
    pub t_end_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunInputRaw {
    pub schema: SafeSchema,
    pub launches: Vec<LaunchIn>,
    #[serde(default)]
    pub scenes: Option<Vec<SceneIn>>,
    /// Path to `mbench detect --json` output (shareable part only).
    #[serde(default)]
    pub setup: Option<String>,
}

/// PresentMon rendered (`app`) and displayed fps of one launch's counting capture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PmFps {
    pub app: f64,
    pub displayed: f64,
}

/// A launch with its windows loaded and validated.
#[derive(Debug)]
pub struct Launch {
    pub id: SafeToken,
    pub arm: Arm,
    pub block: u32,
    pub role: Role,
    pub fg_configured: FgConf,
    /// Computed (S5 §8): a capture showed this launch's FG state.
    pub presentmon: bool,
    /// R5-2: why the launch's capture did not count (`Some` ⇒ `!presentmon`).
    pub pm_reason: Option<Code>,
    /// The counting capture's fps (V1-1F.0): only when both are finite and in range.
    pub pm_fps: Option<PmFps>,
    pub doc: WindowsDoc,
}

/// The validated run input.
#[derive(Debug)]
pub struct RunInput {
    pub launches: Vec<Launch>,
    /// `None`: the default scene `whole`.
    pub scenes: Option<Vec<SceneIn>>,
    pub setup: Option<SetupIn>,
}

/// Typed input rejections. `code()` is what the CLI prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputErr {
    NotFound,
    NotPlainFile,
    TooLarge,
    ReadFailed,
    Json,
    Schema,
    PathRejected(PathReject),
    /// No measured launch, or more than 256 launches.
    LaunchCount,
    DuplicateLaunch,
    SceneCount,
    DuplicateScene,
    SceneEmpty,
    SceneRange,
    WindowsSchema,
    ByTargetTooMany,
    TooManyWindows,
    WindowsBytes,
    WindowRange(&'static str),
    Setup(SetupErr),
    /// `presentmon: true` without `pm_capture`.
    PmUnbacked,
    /// `presentmon: false` with `pm_capture`.
    PmConflict,
    /// The capture file's SHA-256 is not the one in the run input.
    PmHash,
    /// The capture summary fails `PmSummary::check_invariants`.
    PmInconsistent,
    /// A capture summary over 64 KiB, or all of them over 4 MiB.
    PmTooLarge,
}

impl InputErr {
    pub fn code(&self) -> String {
        match self {
            InputErr::NotFound => "INPUT_NOT_FOUND".into(),
            InputErr::NotPlainFile => "INPUT_NOT_PLAIN_FILE".into(),
            InputErr::TooLarge => "INPUT_TOO_LARGE".into(),
            InputErr::ReadFailed => "INPUT_READ_FAILED".into(),
            InputErr::Json => "INPUT_JSON".into(),
            InputErr::Schema => "INPUT_SCHEMA".into(),
            InputErr::PathRejected(r) => format!("PATH_REJECTED_{}", format!("{r:?}").to_uppercase()),
            InputErr::LaunchCount => "LAUNCH_COUNT".into(),
            InputErr::DuplicateLaunch => "DUPLICATE_LAUNCH".into(),
            InputErr::SceneCount => "SCENE_COUNT".into(),
            InputErr::DuplicateScene => "DUPLICATE_SCENE".into(),
            InputErr::SceneEmpty => "SCENE_EMPTY".into(),
            InputErr::SceneRange => "SCENE_RANGE".into(),
            InputErr::WindowsSchema => "WINDOWS_SCHEMA".into(),
            InputErr::ByTargetTooMany => "BY_TARGET_TOO_MANY".into(),
            InputErr::TooManyWindows => "TOO_MANY_WINDOWS".into(),
            InputErr::WindowsBytes => "WINDOWS_BYTES".into(),
            InputErr::WindowRange(f) => format!("WINDOW_RANGE_{}", f.to_uppercase()),
            InputErr::Setup(s) => s.code().into(),
            InputErr::PmUnbacked => "RUNINPUT_PM_UNBACKED".into(),
            InputErr::PmConflict => "RUNINPUT_PM_CONFLICT".into(),
            InputErr::PmHash => "RUNINPUT_PM_HASH".into(),
            InputErr::PmInconsistent => "RUNINPUT_PM_INCONSISTENT".into(),
            InputErr::PmTooLarge => "RUNINPUT_PM_TOO_LARGE".into(),
        }
    }

    /// 2 = the file itself could not be used, 3 = its content is invalid.
    pub fn exit_code(&self) -> u8 {
        match self {
            InputErr::NotFound | InputErr::NotPlainFile | InputErr::ReadFailed | InputErr::PathRejected(_) => 2,
            _ => 3,
        }
    }
}

impl From<ReadErr> for InputErr {
    fn from(e: ReadErr) -> Self {
        match e {
            ReadErr::Missing => InputErr::NotFound,
            ReadErr::NotRegular => InputErr::NotPlainFile,
            ReadErr::TooLarge => InputErr::TooLarge,
            ReadErr::Io => InputErr::ReadFailed,
        }
    }
}

/// Every file access of the input reader. Read-only.
pub trait InputFs {
    /// `GetDriveTypeW == DRIVE_FIXED`, asked only after the string checks pass.
    fn drive_is_fixed(&mut self, d: char) -> bool;
    /// No-follow metadata: a regular file that is no reparse/offline entry.
    fn is_plain_file(&mut self, p: &Path) -> bool;
    /// Read at most `cap` bytes (a plain file only).
    fn read(&mut self, p: &Path, cap: u64) -> Result<Vec<u8>, ReadErr>;
}

/// The real file system (read-only, via `mbench_detect::fsread`).
pub struct RealFs;

impl InputFs for RealFs {
    fn drive_is_fixed(&mut self, d: char) -> bool {
        mbench_detect::sys::drive_is_fixed(d)
    }
    fn is_plain_file(&mut self, p: &Path) -> bool {
        fsread::is_plain_file(p)
    }
    fn read(&mut self, p: &Path, cap: u64) -> Result<Vec<u8>, ReadErr> {
        fsread::read_capped(p, cap)
    }
}

/// SEC-F4: validate a path read from the input, check it is a plain file
/// (no reparse), and only then read it.
pub fn read_input_path(fs: &mut dyn InputFs, s: &str, cap: u64) -> Result<Vec<u8>, InputErr> {
    let p = validate_fixed_path(s, &mut |d| fs.drive_is_fixed(d)).map_err(InputErr::PathRejected)?;
    let p = PathBuf::from(p);
    if !fs.is_plain_file(&p) {
        return Err(InputErr::NotPlainFile);
    }
    Ok(fs.read(&p, cap)?)
}

/// Named ranges of a windows document (R3-3, SEC-F7) and carry-over 4.
pub fn check_windows_doc(d: &WindowsDoc) -> Result<(), InputErr> {
    if !mbench_core::schema::is(d.schema.as_str(), WINDOWS_SCHEMA) {
        return Err(InputErr::WindowsSchema);
    }
    if d.unparsed.by_target.len() > BY_TARGET_MAX {
        return Err(InputErr::ByTargetTooMany);
    }
    if d.windows.len() > MAX_WINDOWS_PER_LAUNCH {
        return Err(InputErr::TooManyWindows);
    }
    for w in &d.windows {
        if w.n_frames.is_some_and(|n| !(1..=MAX_N_FRAMES).contains(&n)) {
            return Err(InputErr::WindowRange("n_frames"));
        }
        if !(w.fps > 0.0 && w.fps <= MAX_FPS) {
            return Err(InputErr::WindowRange("fps"));
        }
        if !(0..=MAX_T_MS).contains(&w.t_end_ms) {
            return Err(InputErr::WindowRange("t_end_ms"));
        }
        if !(w.ms_per_frame.is_finite() && w.ms_per_frame >= 0.0) {
            return Err(InputErr::WindowRange("ms_per_frame"));
        }
        if let Some(iv) = &w.iv {
            let all = [iv.shortest, iv.p50, iv.p95, iv.p99, iv.longest, iv.step_p50, iv.step_p95, iv.step_max];
            if !all.iter().all(|v| v.is_finite() && *v >= 0.0) {
                return Err(InputErr::WindowRange("iv"));
            }
        }
    }
    Ok(())
}

fn parse_windows(bytes: &[u8]) -> Result<WindowsDoc, InputErr> {
    serde_json::from_slice(bytes).map_err(|_| InputErr::Json)
}

/// SEC5-4: read one `pm_capture` summary (path rules, 64 KiB cap, shared
/// 4 MiB budget), check its SHA-256 against the run input, parse it as a
/// `PmSummary` (`deny_unknown_fields`; the private series of a
/// `capture.json` is never read) and check its invariants.
fn load_pm_summary(fs: &mut dyn InputFs, r: &PmCaptureRef, total: &mut u64) -> Result<PmSummary, InputErr> {
    let b = read_input_path(fs, &r.path, PM_SUMMARY_CAP).map_err(|e| if e == InputErr::TooLarge { InputErr::PmTooLarge } else { e })?;
    *total += b.len() as u64;
    if *total > PM_SUMMARY_TOTAL_BYTES {
        return Err(InputErr::PmTooLarge);
    }
    let digest = Sha256::digest(&b);
    let hex: String = digest.iter().map(|x| format!("{x:02x}")).collect();
    if hex != r.sha256.as_str() {
        return Err(InputErr::PmHash);
    }
    let s: PmSummary = serde_json::from_slice(&b).map_err(|_| InputErr::Json)?;
    s.check_invariants().map_err(|_| InputErr::PmInconsistent)?;
    Ok(s)
}

/// R1-2: the launch's Tier-0 rendered fps over the default `whole` scene.
fn launch_rendered_fps(doc: &WindowsDoc) -> Option<f64> {
    let (s, e) = crate::evaluate::whole_range(&doc.windows)?;
    mbench_stats::measure(&doc.windows, s, e, None).rfps
}

/// R1-3: the report's FG configuration as the predicate's own enum.
fn pm_fg_conf(f: FgConf) -> PmFgConf {
    match f {
        FgConf::Off => PmFgConf::Off,
        FgConf::On => PmFgConf::On,
        FgConf::Unknown => PmFgConf::Unknown,
    }
}

/// R5-2: each predicate code is one report reason code.
fn pm_code(c: PmFgCode) -> Code {
    match c {
        PmFgCode::PmCaptureInvalid => Code::PmCaptureInvalid,
        PmFgCode::PmNoFrametype => Code::PmNoFrametype,
        PmFgCode::PmFrametypeUnknown => Code::PmFrametypeUnknown,
        PmFgCode::PmExternalCapture => Code::PmExternalCapture,
        PmFgCode::PmLaunchFpsUnavailable => Code::PmLaunchFpsUnavailable,
        PmFgCode::PmCaptureTooShort => Code::PmCaptureTooShort,
        PmFgCode::PmLaunchMismatch => Code::PmLaunchMismatch,
        PmFgCode::PmFgConfigMismatch => Code::PmFgConfigMismatch,
        PmFgCode::PmFgNotTyped => Code::PmFgNotTyped,
    }
}

/// S5 §8: `(presentmon, pm_reason, pm_fps)` of one launch, computed, never copied.
fn pm_binding(fs: &mut dyn InputFs, launch_id: &str, declared: Option<bool>, cap: Option<&PmCaptureRef>, fg: FgConf, doc: &WindowsDoc, total: &mut u64) -> Result<(bool, Option<Code>, Option<PmFps>), InputErr> {
    let Some(cap) = cap else {
        return match declared {
            Some(true) => Err(InputErr::PmUnbacked),
            _ => Ok((false, None, None)),
        };
    };
    if declared == Some(false) {
        return Err(InputErr::PmConflict);
    }
    let s = load_pm_summary(fs, cap, total)?;
    Ok(match fg_evidence(&s, launch_id, pm_fg_conf(fg), launch_rendered_fps(doc)) {
        FgEvidence::Measured => {
            let ok = |v: Option<f64>| v.filter(|x| Finite::new(*x).is_some_and(fps_ok));
            (true, None, ok(s.app_fps).zip(ok(s.displayed_fps)).map(|(app, displayed)| PmFps { app, displayed }))
        }
        FgEvidence::NotMeasured(c) => (false, Some(pm_code(c)), None),
    })
}

/// Parse and validate run-input bytes, loading every referenced file through `fs`.
pub fn load(bytes: &[u8], fs: &mut dyn InputFs) -> Result<RunInput, InputErr> {
    if bytes.len() as u64 > RUN_INPUT_CAP {
        return Err(InputErr::TooLarge);
    }
    let raw: RunInputRaw = serde_json::from_slice(bytes).map_err(|_| InputErr::Json)?;
    if !mbench_core::schema::is(raw.schema.as_str(), RUNINPUT_SCHEMA) {
        return Err(InputErr::Schema);
    }
    if raw.launches.len() > MAX_LAUNCHES || !raw.launches.iter().any(|l| l.role == Role::Measured) {
        return Err(InputErr::LaunchCount);
    }
    let mut ids = BTreeSet::new();
    if !raw.launches.iter().all(|l| ids.insert(l.id.as_str().to_string())) {
        return Err(InputErr::DuplicateLaunch);
    }
    if let Some(sc) = &raw.scenes {
        if sc.is_empty() || sc.len() > MAX_SCENES {
            return Err(InputErr::SceneCount);
        }
        let mut sids = BTreeSet::new();
        for s in sc {
            if !sids.insert(s.sid.as_str().to_string()) {
                return Err(InputErr::DuplicateScene);
            }
            if s.t_end_ms <= s.t_start_ms {
                return Err(InputErr::SceneEmpty);
            }
            if s.t_start_ms < 0 || s.t_end_ms > MAX_T_MS {
                return Err(InputErr::SceneRange);
            }
        }
    }
    let setup = match &raw.setup {
        Some(p) => Some(SetupIn::parse(&read_input_path(fs, p, SETUP_CAP)?).map_err(InputErr::Setup)?),
        None => None,
    };
    let (mut total_bytes, mut total_windows, mut pm_bytes) = (0u64, 0usize, 0u64);
    let mut launches = Vec::with_capacity(raw.launches.len());
    for l in raw.launches {
        let doc = match l.windows {
            WindowsSrc::Embedded { doc } => *doc,
            WindowsSrc::Path { path } => {
                let b = read_input_path(fs, &path, WINDOWS_FILE_CAP)?;
                total_bytes += b.len() as u64;
                if total_bytes > WINDOWS_TOTAL_BYTES {
                    return Err(InputErr::WindowsBytes);
                }
                parse_windows(&b)?
            }
        };
        check_windows_doc(&doc)?;
        total_windows += doc.windows.len();
        if total_windows > MAX_WINDOWS_TOTAL {
            return Err(InputErr::TooManyWindows);
        }
        let (presentmon, pm_reason, pm_fps) = pm_binding(fs, l.id.as_str(), l.presentmon, l.pm_capture.as_ref(), l.fg_configured, &doc, &mut pm_bytes)?;
        launches.push(Launch { id: l.id, arm: l.arm, block: l.block, role: l.role, fg_configured: l.fg_configured, presentmon, pm_reason, pm_fps, doc });
    }
    Ok(RunInput { launches, scenes: raw.scenes, setup })
}
