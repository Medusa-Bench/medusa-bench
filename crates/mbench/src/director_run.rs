// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench pack run` (PLAN-V1 V1-4, SECV14-15 consolidated contract, PV14-1,
//! PV14-2, PV14-8, PV14-9): the host run verb of the in-game Director.
//!
//! One shared, non-test [`core`] holds the whole verb; [`pack_run`] (the only
//! production caller) builds [`CoreInputs::production`] and calls it. Order:
//! `--probe` through `probe_step_from_cli` → refuse elevated → launch budget
//! → `vh state --arm director` gate (V1-P, embedded pins, wants CLEAN) →
//! compile with the step's probe mode → Director policy checks → nonce from
//! the OS CSPRNG → offline-config check → create and hold the arm event →
//! encode → stage the temp plan through `mbench_detect::out` protected
//! staging in `%LOCALAPPDATA%\mbench\director\plan` (never under the package
//! root) → one tool run through `mbench_sweep::spawn::run_tool` on a worker
//! thread, while the main thread holds the consumed-arm marker and tails
//! `ViceHook.log` and the Director log → end in a fixed order (join, final
//! tail, drop event and marker, discard the temp plan, analyse, decide).
//!
//! The raw nonce leaves this process only as the tool's `-PlanNonce`
//! argument and inside the event and marker names (V4-7); nothing here
//! prints or stores it. This file names no file-write or process-creation
//! API: every write goes through `out.rs`, the one spawn through `run_tool`.

use mbench_core::pm::PmSeries;
use mbench_core::pmwin;
use mbench_detect::out::{self, OutErr};
use mbench_detect::sys;
use mbench_logs::adapter;
use mbench_logs::runlog::{self, Level, RunLog};
use serde_json::{json, Value};
use mbench_pack::arm::{self, ArmEvent, ArmedMarker};
use mbench_pack::manifest::{self, ArgShape, Manifest, Proof};
use mbench_pack::pack::{compile_modes, probe_step_from_cli, FxMode, ProbeMode, ProbeStep, SpawnMode};
use mbench_pack::plan::{self, EncodeParams, Record};
use mbench_pack::profile::Profile;
use mbench_pack::{fsio, nonce, offline, vocab};
use mbench_sweep::pmcap;
use mbench_sweep::saveguard;
use mbench_sweep::spawn::{self, Exit, ProcessToken};
use mbench_vicehook::director_log::{self, Analysis, HostFacts, LogStatus};
use mbench_vicehook::pin::Pin;
use mbench_vicehook::state::{self, Arm, GateResult, VhEnv};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// A refusal of the run verb (exit 2 before the spawn).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunErr {
    pub code: &'static str,
    pub detail: String,
}

impl RunErr {
    fn new(code: &'static str, detail: impl Into<String>) -> RunErr {
        RunErr::capped(code, detail, 200)
    }

    /// S-GENERIC (P1): a detail that names a folder the user must find (the
    /// saves copy), so a full path fits; same printable-ASCII filter, larger cap.
    fn naming_a_folder(code: &'static str, detail: impl Into<String>) -> RunErr {
        RunErr::capped(code, detail, 640)
    }

    fn capped(code: &'static str, detail: impl Into<String>, cap: usize) -> RunErr {
        let d: String = detail.into();
        RunErr { code, detail: d.chars().take(cap).map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect() }
    }
}

impl std::fmt::Display for RunErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

pub type Res<T> = Result<T, RunErr>;

fn refuse<T>(code: &'static str, detail: impl Into<String>) -> Res<T> {
    Err(RunErr::new(code, detail))
}

/// Codes this verb adds (SECV14, PV14-1).
pub mod codes {
    pub const PLAN_TEMP_LEFTOVER: &str = "PLAN_TEMP_LEFTOVER";
    /// V1-8 MO-2 (SECMO-12): `--presentmon` readiness failed (the PM code is the detail).
    pub const PRESENTMON_UNAVAILABLE: &str = "PRESENTMON_UNAVAILABLE";
    /// V1-8 MO-2 (SECMO-12): an mbench ETW session was left after the capture (run invalid).
    pub const PM_SESSION_LEFT: &str = "PM_SESSION_LEFT";
    pub const LAUNCH_BUDGET_REACHED: &str = "LAUNCH_BUDGET_REACHED";
    pub const BUFFER_DISABLED: &str = "BUFFER_DISABLED";
    pub const SPAWN_DISABLED: &str = "SPAWN_DISABLED";
    pub const FX_SCENE: &str = "FX_SCENE";
    /// R20 S3a (SECST-10): a vehicle spawn outside the last scene, or more than one.
    pub const SPAWN_SCENE: &str = "SPAWN_SCENE";
    pub const HANDLE_ORDER: &str = "HANDLE_ORDER";
    pub const CAM_COUNT: &str = "CAM_COUNT";
    pub const PROOF_TOO_LOW: &str = "PROOF_TOO_LOW";
    pub const ARM_GATE_REFUSED: &str = "ARM_GATE_REFUSED";
    pub const PINS_EMPTY: &str = "PINS_EMPTY";
    pub const TOOL_FAILED: &str = "TOOL_FAILED";
    pub const TOOL_EXIT: &str = "TOOL_EXIT";
    /// L2: the run was ended on request after a scene (a partial run, not a failure).
    pub const RUN_STOPPED: &str = "RUN_STOPPED";
    pub const FAULT_SEEN: &str = "VICEHOOK_FAULT";
    pub const PLUGINS_UNLOADED: &str = "PLUGINS_UNLOADED";
    pub const BAD_ARGS: &str = "PACK_RUN_ARGS";
    /// v0.2: the PC could not be asked to stay awake (informational; the run goes on).
    pub const KEEP_AWAKE_FAILED: &str = "KEEP_AWAKE_FAILED";
    /// The screen is off: refused before the launch, or the leading reason of a capture
    /// that ended with no frames while the screen was off (frames never shown are not counted).
    pub const DISPLAY_OFF: &str = "DISPLAY_OFF";
    /// The run was started from a Windows Remote Desktop (RDP) session: refused before the
    /// launch (the game would draw for the remote connection, not this PC's graphics card).
    pub const REMOTE_DESKTOP: &str = "REMOTE_DESKTOP";
    pub const PACKAGE: &str = "PACK_RUN_PACKAGE";
    /// T3: `--runtime` names no detected runtime.
    pub const RUN_EXE_NOT_FOUND: &str = "RUN_EXE_NOT_FOUND";
    /// T3: the runtime exe is not pinned and `--allow-unpinned` was not given (or it cannot be read).
    pub const RUN_EXE_NOT_ALLOWED: &str = "RUN_EXE_NOT_ALLOWED";
    /// T3: the runtime cannot be used for a run (main install, no data folder, detected only, no game folder).
    pub const RUN_EXE_UNUSABLE: &str = "RUN_EXE_UNUSABLE";
    /// a8: the app's own `packs` and `tools` files are missing beside the program.
    pub const APP_FILES_MISSING: &str = "APP_FILES_MISSING";
    pub const OUT: &str = "PACK_RUN_OUT";
    /// Pre-run session check: Windows is locked, disconnected, or its state could not be read.
    pub const SESSION_LOCKED: &str = "SESSION_LOCKED";
    /// N2: `mbench recover` found a benchmark run in progress and touched nothing.
    pub const RECOVER_RUN_ACTIVE: &str = "RECOVER_RUN_ACTIVE";
    /// sgv2d A2: the staged Director (`<store>\director\out\lbench-director.asi`) is not
    /// the build this mbench pins; refused before anything is written (the launch tool
    /// would refuse it only after copying it, as an unreadable bin-baseline refusal).
    pub const TOOLS_OUT_OF_DATE: &str = "TOOLS_OUT_OF_DATE";
    // --- S-TESTER (PLAN-TRUST rule 7) begin ---
    pub const COPY_RECORD_MISSING: &str = "COPY_RECORD_MISSING";
    pub const COPY_RECORD_CHANGED: &str = "COPY_RECORD_CHANGED";
    pub const COPY_CONSENT_MISSING: &str = "COPY_CONSENT_MISSING";
    /// S-GENERIC (G1/G6): the generic copy is blocked (record again).
    pub const GENERIC_BLOCKED: &str = "GENERIC_BLOCKED";
    /// S-GENERIC (G6): the consented record's generic block does not build.
    pub const GENERIC_BLOCK_INVALID: &str = "GENERIC_BLOCK_INVALID";
    /// S-GENERIC (G4/G6): the launch block is not the inferred copy's own (or --runtime was given).
    pub const GENERIC_BLOCK_MISMATCH: &str = "GENERIC_BLOCK_MISMATCH";
    /// S-GENERIC (G5): the watched real folders hold more than 50,000 entries (before launch).
    pub const GENERIC_WATCH_TOO_BIG: &str = "GENERIC_WATCH_TOO_BIG";
    /// S-OPTI (O2): a preset edit of the copy's OptiScaler.ini an earlier run left could not be
    /// restored before this run (the backup stays; `mbench recover`).
    pub const OPTI_PRESET_PENDING: &str = "OPTI_PRESET_PENDING";
    pub const COPY_RECORD_UNTRUSTED: &str = "COPY_RECORD_UNTRUSTED";
    pub const GAME_BUILD_DIFFERS: &str = "GAME_BUILD_DIFFERS";
    // --- S-TESTER end ---
    // --- uiwire item 3 begin: codes the launcher could not see before ---
    /// The tool's go event waited 60 s for the game window to be in front (summary.json stop_reason).
    pub const GO_FOCUS_TIMEOUT: &str = "GO_FOCUS_TIMEOUT";
    /// G1: the game never reached the playable world within `-MaxWaitWorldMinutes`
    /// (summary.json stop_reason); the run ended early instead of waiting out the wall limit.
    pub const WORLD_NOT_REACHED: &str = mbench_sweep::codes::WORLD_NOT_REACHED;
    /// The tool could not set up its game-window check and refused before launch.
    pub const GO_FOCUS_PROBE: &str = "GO_FOCUS_PROBE";
    /// The tool's runner cache refusals (S-RUN rule 5).
    pub const RUNNER_CACHE_PATH: &str = "RUNNER_CACHE_PATH";
    pub const RUNNER_CACHE_NOT_PLAIN: &str = "RUNNER_CACHE_NOT_PLAIN";
    pub const RUNNER_CACHE_OVERLAP: &str = "RUNNER_CACHE_OVERLAP";
    /// Advisory: an administrator window kept the game from the front (counted in display.json).
    pub const FOCUS_BLOCKED_ELEVATED: &str = mbench_sweep::focuskeep::FOCUS_BLOCKED_ELEVATED;
    // --- uiwire item 3 end ---
}

/// FIX (pre-run lock/disconnect): the Windows session state before a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Active session with the interactive Default input desktop: a run may start.
    Active,
    /// The WTS connect state is not active (disconnected, idle, ...).
    Disconnected,
    /// The session lock flag is set or the input desktop is not Default.
    Locked,
    /// The session state could not be read (fails closed with `SESSION_LOCKED`).
    Unreadable,
}

/// The plain refusal message for a locked or disconnected session.
pub const SESSION_LOCKED_MESSAGE: &str = "Windows is locked or disconnected: unlock the PC and keep it unlocked during the run";

/// The plain refusal message for a screen that is off (`DISPLAY_OFF`).
pub const DISPLAY_OFF_MESSAGE: &str = "The screen is off, so no frames can be measured. Turn the screen on and start again.";

/// The plain refusal message for a Windows Remote Desktop session (`REMOTE_DESKTOP`).
pub const REMOTE_DESKTOP_MESSAGE: &str = "Remote Desktop is connected, so the game cannot be measured on this PC's graphics card. Use a remote tool that shows the real screen, or run it at the PC.";

/// `wtsapi32.dll` is not a KnownDLL: load it at run time from System32 only (never a static
/// import, like winhttp/tdh) and take its two exports with GetProcAddress.
type WtsQueryFn = unsafe extern "system" fn(
    windows::Win32::Foundation::HANDLE,
    u32,
    windows::Win32::System::RemoteDesktop::WTS_INFO_CLASS,
    *mut windows::core::PWSTR,
    *mut u32,
) -> i32;
type WtsFreeFn = unsafe extern "system" fn(*mut core::ffi::c_void);

#[derive(Clone, Copy)]
struct WtsApi {
    query: WtsQueryFn,
    free: WtsFreeFn,
}

impl WtsApi {
    fn load() -> Option<WtsApi> {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        use windows::core::{PCSTR, PCWSTR};
        type RawFn = unsafe extern "system" fn() -> isize;
        let name: Vec<u16> = "wtsapi32.dll\0".encode_utf16().collect();
        // SAFETY: System32-only search; the module stays loaded for the process.
        let m = unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        let q = unsafe { GetProcAddress(m, PCSTR(concat!("WTSQuerySessionInformationW", "\0").as_ptr())) }?;
        let f = unsafe { GetProcAddress(m, PCSTR(concat!("WTSFreeMemory", "\0").as_ptr())) }?;
        // SAFETY: each export has the documented signature.
        let query: WtsQueryFn = unsafe { std::mem::transmute::<RawFn, WtsQueryFn>(q) };
        let free: WtsFreeFn = unsafe { std::mem::transmute::<RawFn, WtsFreeFn>(f) };
        Some(WtsApi { query, free })
    }
}

/// Read the interactive session state: WTS connect state/lock flag for the current
/// session, then the input desktop name. Anything unreadable is `Unreadable`.
pub fn session_state() -> SessionState {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSINFOEXW, WTSSessionInfoEx,
    };
    use windows::core::PWSTR;
    let Some(wts) = WtsApi::load() else { return SessionState::Unreadable };
    let mut buf = PWSTR(std::ptr::null_mut());
    let mut bytes = 0u32;
    // SAFETY: a valid out buffer pair; freed with WTSFreeMemory below when non-null.
    let q = unsafe { (wts.query)(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buf, &mut bytes) };
    if q == 0 || buf.is_null() || (bytes as usize) < std::mem::size_of::<WTSINFOEXW>() {
        if !buf.is_null() {
            // SAFETY: buffer returned by WTSQuerySessionInformationW.
            unsafe { (wts.free)(buf.0 as *mut core::ffi::c_void) };
        }
        return SessionState::Unreadable;
    }
    // SAFETY: `bytes` covers a WTSINFOEXW at the returned aligned-for-WTS buffer; read unaligned.
    let info = unsafe { std::ptr::read_unaligned(buf.0 as *const WTSINFOEXW) };
    // SAFETY: released once.
    unsafe { (wts.free)(buf.0 as *mut core::ffi::c_void) };
    // SAFETY: level 1 carries WTSInfoExLevel1; other levels are refused below.
    let level1 = unsafe { info.Data.WTSInfoExLevel1 };
    if info.Level != 1 {
        return SessionState::Unreadable;
    }
    if level1.SessionState != WTSActive {
        return SessionState::Disconnected;
    }
    match level1.SessionFlags as u32 {
        WTS_SESSIONSTATE_LOCK => return SessionState::Locked,
        WTS_SESSIONSTATE_UNLOCK => {}
        _ => return SessionState::Unreadable,
    }
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, UOI_NAME};
    // SAFETY: plain query handle; closed below.
    let desk = match unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) } {
        Ok(d) => d,
        Err(_) => return SessionState::Locked,
    };
    let mut name = [0u16; 64];
    let mut needed = 0u32;
    // SAFETY: buffer and length are valid for the call; `desk` is open.
    let r = unsafe { GetUserObjectInformationW(HANDLE(desk.0), UOI_NAME, Some(name.as_mut_ptr() as *mut core::ffi::c_void), (name.len() * 2) as u32, Some(&mut needed)) };
    // SAFETY: closed once.
    let _ = unsafe { CloseDesktop(desk) };
    if r.is_err() {
        return SessionState::Unreadable;
    }
    let n = ((needed as usize) / 2).min(name.len());
    let s = String::from_utf16_lossy(&name[..n]);
    let s = s.trim_end_matches('\0');
    if s.eq_ignore_ascii_case("Default") {
        SessionState::Active
    } else {
        SessionState::Locked
    }
}

/// SECV14-13: L-D2 knobs. Each only removes one arming condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DormantKnob {
    /// Do not create the arm event.
    OmitEvent,
    /// Ask the tool to leave `LBENCH_PLAN_NONCE` unset.
    OmitEnvNonce,
    /// Encode with an issue time whose expiry is in the past.
    PastExpiry,
}

/// The verb's arguments.
#[derive(Debug, Clone)]
pub struct PackRunArgs {
    pub pack: PathBuf,
    /// T5: more packs chained after `pack` into one launch (`--session`); empty = a plain run.
    /// `--fx` and `--spawn` then apply to the last pack only (the plan's last scene).
    pub session: Vec<PathBuf>,
    pub probe: Option<String>,
    /// SECV1-15: launches this approval allows (one `core` call is one).
    pub max_launches: u32,
    /// SECV1-15: wall time of the tool run, in [`CoreInputs::minute`] units.
    pub max_wall_minutes: u32,
    pub knob: Option<DormantKnob>,
    /// V1-8 MO-2: capture the game's frame times with the pinned PresentMon
    /// (in-process, the V1-1F.1 path) and cut them to every measured window.
    pub presentmon: bool,
    /// MO-4 (SECMO4-4): the host fx mode (`--fx`); an fx pack is refused
    /// without it, a plain pack with it, before any plan write or spawn.
    pub fx: bool,
    /// R20 S3a (SECST-10): the host spawn mode (`--spawn`); a pack with a
    /// vehicle spawn is refused without it, a plain pack with it, before any
    /// plan write or spawn.
    pub spawn: bool,
    /// v0.2: the run profile (console, resolution, upscaler); the default is Series X at 2560x1440.
    pub profile: ProfileOpts,
    /// T3: the runtime to run with (`--runtime`); `None` = the current LarpCity test copy.
    pub runtime: Option<RuntimeSel>,
    /// 0.1.4: the benchmark this launch belongs to (`--bench ...`); `None` = a plain run
    /// (a `--session` launch then is a `custom` benchmark of its own).
    pub bench: Option<BenchArg>,
}

/// 0.1.4: `--bench <test> [--bench-explosions] [--bench-id <hex>] [--bench-part <n>
/// --bench-of <m>]` as typed (checked by [`bench_tag`] before anything else).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchArg {
    /// One of [`mbench_score::share::SESSION_TESTS`].
    pub test: String,
    /// The benchmark includes its explosions part.
    pub explosions: bool,
    /// The benchmark's id (the launcher's, so the launches of one benchmark share it); `None` = a new one.
    pub id: Option<String>,
    /// `(part, of)` of one launch of a benchmark run one launch per part; `None` = 1 of 1,
    /// or the parts of a `--session` launch (numbered by the launch itself).
    pub part: Option<(u8, u8)>,
}

/// 0.1.4: the benchmark tag and the place of a plain launch, from `--bench` (checked:
/// a known test word, a 32-lowercase-hex id, `1 <= part <= of <= 8`, no `--bench-part`
/// with `--session`). A `--session` launch without `--bench` is a `custom` benchmark;
/// a plain launch without it has none.
pub fn bench_tag(args: &PackRunArgs) -> Res<Option<(mbench_score::session::Tag, u8, u8)>> {
    use mbench_score::session::Tag;
    use mbench_score::share::{session_id_ok, session_test_ok, SESSION_MAX_PARTS};
    let Some(b) = &args.bench else {
        return Ok((!args.session.is_empty()).then(|| (Tag::new("custom", args.fx), 1, 1)));
    };
    if !session_test_ok(&b.test) {
        return refuse(codes::BAD_ARGS, "--bench must be standard, extended, night, skyline, explosions or custom");
    }
    let id = match &b.id {
        Some(i) if session_id_ok(i) => i.clone(),
        Some(_) => return refuse(codes::BAD_ARGS, "--bench-id must be 32 lowercase hex characters"),
        None => mbench_score::share::new_submission_id(),
    };
    if b.part.is_some() && !args.session.is_empty() {
        return refuse(codes::BAD_ARGS, "--bench-part is for a launch of one part; a --session launch numbers its own parts");
    }
    let (part, of) = b.part.unwrap_or((1, 1));
    if !(1..=SESSION_MAX_PARTS).contains(&of) || !(1..=of).contains(&part) {
        return refuse(codes::BAD_ARGS, "--bench-part must be 1 to --bench-of, and --bench-of at most 8");
    }
    Ok(Some((Tag { id, test: b.test.clone(), explosions: b.explosions }, part, of)))
}

/// T3: `--runtime <exe>` and `--allow-unpinned` as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSel {
    pub exe: PathBuf,
    pub allow_unpinned: bool,
}

/// T3: a checked runtime other than the test copy's own `bin\larp.exe`.
#[derive(Debug, Clone)]
pub struct RuntimeUse {
    pub info: mbench_detect::runtimes::RuntimeInfo,
    pub sha256: String,
    pub pin: mbench_runtime::exe_pins::ExeVerdict,
    pub allow_unpinned: bool,
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// F5: the plain sentence of `RUNNER_NO_SAVE`.
pub const RUNNER_NO_SAVE_TEXT: &str = "This launcher's game folder has no save yet. Start that launcher once and play until you are in the game, then try again; mbench does not copy saves into a launcher's own folder.";

/// T3: check the selected runtime against the detected ones and the exe allow-list.
/// `Ok(None)` = the test copy's own runtime (existing behaviour, nothing extra is passed to the tool).
/// Reads only. Refuses a runtime detection does not list, one inside the main install or the
/// configured play install, one whose exe cannot be hashed, and an unpinned one without `--allow-unpinned`.
pub fn resolve_runtime(sel: &RuntimeSel, root: &Path, host: &mbench_detect::scan::HostEnv, pins: &[mbench_runtime::exe_pins::ExePin], play_install: Option<&Path>) -> Res<Option<RuntimeUse>> {
    let mut found = mbench_detect::scan::scan(&mbench_detect::scan::roots_with_persisted(host), mbench_detect::scan::Budget::default());
    found.packages.push(root.to_path_buf());
    let list = mbench_detect::runtimes::list(host, &found.runner_roots());
    let Some(info) = list.into_iter().find(|r| same_path(&r.exe, &sel.exe)) else {
        return refuse(codes::RUN_EXE_NOT_FOUND, "the runtime is not one detection lists (see `mbench runtimes`)");
    };
    let exe_s = info.exe.to_string_lossy().into_owned();
    let data_s = info.data_root.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let under = |p: &str, q: &str| mbench_sweep::paths::is_under_or_eq(p, q) || mbench_sweep::paths::is_under_or_eq(q, p);
    if mbench_sweep::paths::is_main_overlap(&exe_s) || (!data_s.is_empty() && mbench_sweep::paths::is_main_overlap(&data_s)) {
        return refuse(codes::RUN_EXE_UNUSABLE, "the runtime is inside the main install; runs never use it");
    }
    if let Some(pi) = play_install {
        let ps = pi.to_string_lossy();
        if under(&exe_s, &ps) || (!data_s.is_empty() && under(&data_s, &ps)) {
            return refuse(codes::RUN_EXE_UNUSABLE, "the runtime is inside your game install; runs never use it");
        }
    }
    // R31: detect-only profiles (and unknown family exes) have no verified launch path yet;
    // a run template the script harness does not execute yet is refused too.
    let profiles = mbench_runtime::compat::launcher_profiles();
    let Some(prof) = profiles.iter().find(|p| p.id == info.id) else {
        return refuse(codes::RUN_EXE_UNUSABLE, "this runtime is detected only; no verified launch path yet (see `mbench runtimes`)");
    };
    if prof.launch == "detect" || !mbench_runtime::compat::launch_supported(prof) {
        let detail = if prof.launch == "detect" {
            "this runtime is detected only; no verified launch path yet (see `mbench runtimes`)"
        } else {
            "this runtime's launch template is not wired into the harness yet"
        };
        return refuse(codes::RUN_EXE_UNUSABLE, detail);
    }
    // The test copy's own runtime needs no extra tool arguments, but only when its profile
    // is launch-supported too: a copy sitting at a detect-only fork's folder is still refused.
    let test_copy = match mbench_runtime::runtime_profile_for("larpcity") {
        Some(rp) => mbench_runtime::test_copy_exe_with(root, rp),
        None => mbench_runtime::test_copy_exe(root),
    };
    if same_path(&sel.exe, &test_copy) {
        return Ok(None);
    }
    // Shared launchability predicate (same rules the launcher screens use): only a runner
    // (launch "run") with a portable data folder and a pinned exe is forwarded.
    match mbench_detect::runtimes::runner_block_with(&info, pins, sel.allow_unpinned) {
        Ok(()) => {}
        Err(mbench_detect::runtimes::LaunchBlock::DetectOnly) => return refuse(codes::RUN_EXE_UNUSABLE, "this runtime is detected only; no verified launch path yet (see `mbench runtimes`)"),
        Err(mbench_detect::runtimes::LaunchBlock::TemplateUnsupported) => return refuse(codes::RUN_EXE_UNUSABLE, "this runtime's launch template is not wired into the harness yet"),
        Err(mbench_detect::runtimes::LaunchBlock::NotRunner) => return refuse(codes::RUN_EXE_UNUSABLE, "only a runner runtime (launch 'run') runs with --runtime; a direct install runs through the benchmark copy"),
        Err(mbench_detect::runtimes::LaunchBlock::NotPortable) => return refuse(codes::RUN_EXE_UNUSABLE, "only a runtime with its data folder beside the exe (portable) runs yet; start it once by hand"),
        Err(mbench_detect::runtimes::LaunchBlock::Unreadable) => return refuse(codes::RUN_EXE_NOT_ALLOWED, "the runtime exe cannot be read, so it cannot be checked"),
        Err(mbench_detect::runtimes::LaunchBlock::Unpinned) => {
            let sha = mbench_detect::fsread::sha256_file(&info.exe, None).map(|(h, _)| h).unwrap_or_default();
            return refuse(codes::RUN_EXE_NOT_ALLOWED, format!("the runtime exe ({}) is not pinned; pass --allow-unpinned to run with it anyway (recorded in the run record)", sha.get(..12).unwrap_or("")));
        }
    }
    let sha = match mbench_detect::fsread::sha256_file(&info.exe, None) {
        Ok((h, _)) => h,
        Err(_) => return refuse(codes::RUN_EXE_NOT_ALLOWED, "the runtime exe cannot be read, so it cannot be checked"),
    };
    let pin = mbench_runtime::exe_pins::decide(pins, &sha, sel.allow_unpinned);
    Ok(Some(RuntimeUse { info, sha256: sha, pin, allow_unpinned: sel.allow_unpinned }))
}

/// v0.2: the profile options of `pack run` as typed (words, not yet checked).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileOpts {
    /// `series-x` (default) or `series-s`.
    pub console: Option<String>,
    /// `1080p`, `1440p` (`2k`) or `4k`.
    pub resolution: Option<String>,
    /// `native`, `quality`, `balanced` or `performance`.
    pub upscaler: Option<String>,
    /// The title's own frame generation on.
    pub frame_gen: bool,
    /// One id of the closed preset table (replaces resolution, upscaler, frame generation).
    pub preset: Option<String>,
    /// M2 "My settings": use the player's own in-game settings (no preset apply);
    /// the run is tagged personal. Cannot be combined with the preset parts.
    pub my_settings: bool,
    /// A-22: the progress overlay was shown over the game (`--overlay`); `None` = not said.
    pub overlay: Option<bool>,
    /// Quick mode (`--quick`): the pack is shortened before it is compiled (see `mbench_pack::quick`);
    /// the record carries the flag and the comparability key separates quick runs.
    pub quick: bool,
}

/// W3: the PortWatch Lab test rule as a preset name: 1440p upscaled to 4K, no frame generation.
pub const PORTWATCH_PRESET: &str = "portwatch";
/// The closed-table id it stands for (4K output, quality upscaler = 1440p internal, frame generation off).
pub const PORTWATCH_PRESET_ID: &str = "4k-quality-fg-off";

/// v0.2: the effective profile. Precedence: `--preset`, else the pack's own
/// preset with the given parts overriding it, else the default (Series X,
/// 2560x1440). The console is always its own word.
pub fn resolve_profile(o: &ProfileOpts, pack_preset: Option<&str>) -> Res<Profile> {
    use mbench_pack::profile::{Console, Resolution, Upscaler};
    let console = match o.console.as_deref() {
        None => Console::SeriesX,
        Some(s) => Console::parse(s).ok_or_else(|| RunErr::new(codes::BAD_ARGS, "--profile must be series-x or series-s"))?,
    };
    if o.my_settings {
        if o.preset.is_some() || o.resolution.is_some() || o.upscaler.is_some() || o.frame_gen {
            return refuse(codes::BAD_ARGS, "--my-settings replaces --preset, --resolution, --upscaler and --frame-gen");
        }
        // The pack's own preset is not applied either; only the console word stays.
        return Ok(Profile { console, ..Profile::default() });
    }
    if let Some(id) = &o.preset {
        if o.resolution.is_some() || o.upscaler.is_some() || o.frame_gen {
            return refuse(codes::BAD_ARGS, "--preset replaces --resolution, --upscaler and --frame-gen");
        }
        // W3: `portwatch` = 1440p internal (the quality upscaler at 4K output), frame generation off.
        let id = if id == PORTWATCH_PRESET { PORTWATCH_PRESET_ID } else { id.as_str() };
        return Profile::from_preset(console, id).ok_or_else(|| RunErr::new(codes::BAD_ARGS, "--preset is not in the closed preset table"));
    }
    let mut p = match pack_preset {
        Some(id) => Profile::from_preset(console, id).ok_or_else(|| RunErr::new(codes::BAD_ARGS, "the pack's preset is not in the closed preset table"))?,
        None => Profile { console, ..Profile::default() },
    };
    if let Some(r) = &o.resolution {
        p.resolution = Resolution::parse(r).ok_or_else(|| RunErr::new(codes::BAD_ARGS, "--resolution must be 1080p, 1440p (2k) or 4k"))?;
    }
    if let Some(u) = &o.upscaler {
        p.upscaler = Upscaler::parse(u).ok_or_else(|| RunErr::new(codes::BAD_ARGS, "--upscaler must be native, quality, balanced or performance"))?;
    }
    if o.frame_gen {
        p.frame_gen = true;
    }
    Ok(p)
}

/// Side-effect counters (A2 asserts them; production keeps them too).
#[derive(Debug, Default)]
pub struct Counters {
    pub spawns: AtomicU32,
    pub nonces: AtomicU32,
    pub events: AtomicU32,
}

/// PV14-2 (b): the test-only pins injection (pins and digest only).
#[cfg(test)]
#[derive(Clone)]
pub struct RunSeam {
    pub pins: mbench_runtime::TestCopyPins,
    pub digest: String,
}

/// V1-8 MO-2 test seam: replaces PresentMon readiness, the watcher/capture
/// thread body (it gets the watcher input and stop flag and runs beside the
/// tool) and the post-join leftover-session query.
#[cfg(test)]
pub type PmWatchFn = Box<dyn Fn(&pmcap::WatchInput, &AtomicBool) -> pmcap::CaptureOut + Send + Sync>;

#[cfg(test)]
pub struct PmSeam {
    pub ready: Result<(), &'static str>,
    pub watch: PmWatchFn,
    pub sessions_left: bool,
}

/// Everything `core` reads from the machine. Production: fixed places;
/// tests: `CoreInputs::for_test` (`#[cfg(test)]` only, PV14-2).
pub struct CoreInputs {
    /// (1) the package root (the test copy).
    pub root: PathBuf,
    /// (3) the canonical app root the launch tool script is resolved from
    /// (`repo_root` in production; P1-5 anchors the script-identity check here).
    pub app_root: PathBuf,
    /// (3) the launch tool script (`<app_root>\tools\run-test.ps1`).
    pub tool_script: PathBuf,
    /// (4) host facts (`%LOCALAPPDATA%`) and the temp folder ViceHook uses.
    pub env: VhEnv,
    /// (4b) where run folders appear (the launch tool fixes it).
    pub runs_root: PathBuf,
    /// (5) the unit of `max_wall_minutes`, and the poll interval (<= 1 s).
    pub minute: Duration,
    pub poll: Duration,
    /// (6) counters.
    pub counters: Counters,
    /// (7) show live progress on stderr (UI-1); tests leave it off.
    pub progress: bool,
    /// DM-1: the game-window sampler (production: the verified game pid's
    /// window, read-only).
    pub display: crate::display_watch::Sampler,
    /// D3: the screenshot taker (production: the game window's foreground picture).
    pub shooter: crate::display_watch::Shooter,
    /// L2: the folder holding the stop-request file (`%LOCALAPPDATA%\lbench`).
    pub state_dir: Option<PathBuf>,
    /// (8) SECST-9: where the saves guard works (production: the configured
    /// benchmark copy and runs folder from the setup file, the main install
    /// and the lock name; developer constants are only the fallback of
    /// `production_with_runners` when the setup file cannot be read).
    pub saves: saveguard::Layout,
    /// (2) the pins: `None` = the embedded pins (the production gate).
    #[cfg(test)]
    pub seam: Option<RunSeam>,
    #[cfg(test)]
    pub pm_seam: Option<PmSeam>,
    /// (2b) the token elevation fact: `None` = read this process's token
    /// (production), `Some(v)` = a fixed test principal.
    #[cfg(test)]
    pub elevated: Option<bool>,
    /// Pre-run session check: `None` = read the real Windows session (production),
    /// `Some(v)` = a fixed test state (so tests never depend on the host session).
    #[cfg(test)]
    pub session: Option<SessionState>,
    /// Screen check: `None` = read the console display state (production),
    /// `Some(v)` = a fixed test state.
    #[cfg(test)]
    pub screen: Option<mbench_sweep::screen::DisplayPower>,
    /// Remote Desktop check: `None` = read the real session (production),
    /// `Some(v)` = a fixed test answer.
    #[cfg(test)]
    pub remote: Option<bool>,
    /// 0.1.5: this PC's hardware for the run record: `None` = read this PC
    /// (production), `Some(v)` = a fixed test PC (records never carry the host's values).
    #[cfg(test)]
    pub hardware: Option<mbench_score::hw::Hardware>,
    /// sgv2d A2: the staged-Director check: `None` = hash the real store file
    /// (production), `Some(v)` = a fixed answer.
    #[cfg(test)]
    pub director_pinned: Option<bool>,
}

/// A fixed token-elevation fact for tests (the production principal is
/// [`ProcessToken`]).
#[cfg(test)]
struct FixedPrincipal(bool);

#[cfg(test)]
impl spawn::Principal for FixedPrincipal {
    fn elevated(&self) -> Option<bool> {
        Some(self.0)
    }
}

/// Local minus UTC in minutes right now (DST included); `None` when the OS refuses.
fn local_offset_min() -> Option<i32> {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut z = TIME_ZONE_INFORMATION::default();
    // SAFETY: `z` is a valid out-parameter for the whole call.
    let r = unsafe { GetTimeZoneInformation(&mut z) };
    let extra = match r {
        0 | 1 => z.StandardBias,
        2 => z.DaylightBias,
        _ => return None,
    };
    Some(-(z.Bias + extra))
}

/// M2: a "My settings" run records the player's detected settings and the tag; its requested
/// resolution is the one the settings file holds (none when unknown). `None` leaves a fixed-preset record as is.
fn personal_record(rec: mbench_score::record::PackRunRecord, my_settings: Option<std::collections::BTreeMap<String, String>>) -> mbench_score::record::PackRunRecord {
    let Some(m) = my_settings else { return rec };
    let res = m.get("resolution").filter(|v| v.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|n| (3..=5).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit())))).cloned();
    let mut r = rec.with_my_settings(m);
    r.resolution = res;
    r
}

/// The largest staged Director this check hashes (the setup verb's own cap).
const STAGED_DIRECTOR_CAP: u64 = 16 * 1024 * 1024;

/// sgv2d A2: whether `<store>\director\out\lbench-director.asi` under `la` is
/// exactly the pinned Director build ([`mbench_vicehook::pin::DIRECTOR_ASI_SHA256`]).
/// Read-only: a plain file only (no link or junction is followed), at most
/// [`STAGED_DIRECTOR_CAP`] bytes; a missing, unreadable, larger or other file and
/// an unpinned build are `false` (fail closed).
pub(crate) fn staged_director_pinned(la: &Path) -> bool {
    let Some(pin) = mbench_vicehook::pin::DIRECTOR_ASI_SHA256 else { return false };
    let p = mbench_detect::config::store_dir(la).join("director").join("out").join(state::DIRECTOR_ASI);
    if !mbench_detect::fsread::is_plain_file(&p) || !mbench_detect::fsread::meta(&p).is_some_and(|m| m.len() <= STAGED_DIRECTOR_CAP) {
        return false;
    }
    mbench_detect::fsread::sha256_file(&p, None).is_ok_and(|(h, n)| n <= STAGED_DIRECTOR_CAP && h.eq_ignore_ascii_case(&manifest::hex(&pin)))
}

/// S-TESTER rule 7: the refusal code for path B's first record code (`None`
/// = the record matched and the arm verdict or a loader refused: the plain
/// arm-gate refusal).
pub(crate) fn record_refusal_code(c: &str) -> Option<&'static str> {
    Some(match c {
        "GAME_BUILD_DIFFERS" => codes::GAME_BUILD_DIFFERS,
        "COPY_RECORD_CHANGED" => codes::COPY_RECORD_CHANGED,
        // S-OPTI (F4): a preset edit not restored yet: Recover, never record again.
        "OPTI_PRESET_PENDING" => codes::OPTI_PRESET_PENDING,
        "COPY_CONSENT_MISSING" => codes::COPY_CONSENT_MISSING,
        // A root that is not the configured, marked copy (COPY_MARKER_MISSING,
        // COPY_NOT_CONFIGURED, COPY_RECORD_NO_STORE) cannot use path B: it keeps
        // the plain arm-gate refusal.
        "COPY_RECORD_MISSING" => codes::COPY_RECORD_MISSING,
        "GENERIC_BLOCKED" => codes::GENERIC_BLOCKED,
        "GENERIC_BLOCK_INVALID" => codes::GENERIC_BLOCK_INVALID,
        "COPY_RECORD_REPARSE" | "COPY_RECORD_WEAK_ACL" | "COPY_RECORD_INVALID" | "COPY_RECORD_NOT_THIS_COPY" => codes::COPY_RECORD_UNTRUSTED,
        _ => return None,
    })
}

/// Write `pack-run.json` into the run folder `<runs_root>\<date>\director-<launch_ms>`
/// (found by name; the date folder is the tool's local date). Best effort: the
/// run has already happened, so a missing folder or a write error is not a run
/// error. Returns the folder when the record was written.
pub fn record_run(runs_root: &Path, launch_ms: u64, rec: &mbench_score::record::PackRunRecord) -> Option<PathBuf> {
    let dir = find_run_dir(runs_root, launch_ms)?;
    out::write_new_file_in(&dir, mbench_score::record::FILE, rec.to_json().as_bytes()).is_ok().then_some(dir)
}

/// The tool's run folder of a launch (`<runs_root>\<date>\director-<launch_ms>`), when it exists.
fn find_run_dir(runs_root: &Path, launch_ms: u64) -> Option<PathBuf> {
    let name = format!("director-{launch_ms}");
    for e in std::fs::read_dir(runs_root).ok()?.flatten() {
        let dir = e.path().join(&name);
        if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Some(dir);
        }
    }
    None
}

impl CoreInputs {
    /// The production inputs: the test copy, the repo's launch tool, the
    /// real environment, minutes and a 1 s poll. With `runtime` (a selected
    /// `--runtime` runner) the benchmark copy/marker is not required before
    /// runtime resolution; the runner exe and data folder are checked instead.
    /// A damaged setup file keeps its own CONFIG_* / setup code instead of PACK_RUN_ARGS.
    pub fn production_for(runtime: bool) -> Res<CoreInputs> {
        let cfg = if runtime { mbench_sweep::paths::configured_runtime() } else { mbench_sweep::paths::configured() }.map_err(|e| RunErr::new(e.code, e.detail))?;
        let app_root = mbench_sweep::paths::try_repo_root().ok_or_else(|| RunErr::new(codes::APP_FILES_MISSING, "the benchmark packs and tools are missing beside this program"))?;
        let saves = saveguard::Layout::production_with_runners_for(&cfg);
        Ok(CoreInputs {
            root: cfg.bench_root,
            app_root: app_root.clone(),
            tool_script: app_root.join(mbench_sweep::paths::TOOL_REL),
            env: VhEnv::from_process(),
            runs_root: cfg.runs_root,
            minute: Duration::from_secs(60),
            poll: Duration::from_secs(1),
            counters: Counters::default(),
            progress: true,
            display: crate::display_watch::sample_game_window,
            shooter: crate::display_watch::shoot_game_window,
            state_dir: mbench_detect::out::state_dir(),
            saves,
            #[cfg(test)]
            seam: None,
            #[cfg(test)]
            pm_seam: None,
            #[cfg(test)]
            elevated: None,
            #[cfg(test)]
            session: None,
            #[cfg(test)]
            screen: None,
            #[cfg(test)]
            remote: None,
            #[cfg(test)]
            hardware: None,
            #[cfg(test)]
            director_pinned: None,
        })
    }

}

#[cfg(test)]
impl CoreInputs {
    /// The saves guard is pinned to `root`; snapshots go to `<root>\..\runs`
    /// (the fixture makes it); the "main install" is a sibling that does not exist.
    pub fn for_test(root: &Path, app_root: &Path, tool_script: &Path, env: VhEnv, minute: Duration, poll: Duration, seam: Option<RunSeam>) -> CoreInputs {
        let base = root.parent().unwrap_or(root);
        let saves = saveguard::Layout { pinned_root: root.to_path_buf(), extra_roots: Vec::new(), main_root: base.join("main-install"), play_install: None, runs_dir: base.join("runs"), lock_name: format!(r"Local\lbench-saves-test-{}", std::process::id()), game_wait: Duration::from_secs(2) };
        CoreInputs { root: root.to_path_buf(), app_root: app_root.to_path_buf(), tool_script: tool_script.to_path_buf(), env, runs_root: root.join("no-runs"), minute, poll, counters: Counters::default(), progress: false, display: crate::display_watch::fixture_foreground, saves, shooter: crate::display_watch::fixture_no_shot, state_dir: Some(root.parent().unwrap_or(root).join("state")), seam, pm_seam: None, elevated: Some(false), session: Some(SessionState::Active), screen: Some(mbench_sweep::screen::DisplayPower::On), remote: Some(false), hardware: Some(test_pc_hardware()), director_pinned: Some(true) }
    }
}

/// The fixed "different PC" of every test record (never this host's CPU, RAM or Windows build).
#[cfg(test)]
pub(crate) fn test_pc_hardware() -> mbench_score::hw::Hardware {
    mbench_score::hw::Hardware::from_detected(Some("Test CPU 6-Core Processor"), Some(12), Some(16_000), Some("10.0.22631.1"))
}

/// The record's build id: the Director hand-off, the launcher named by `MBENCH_LAUNCHER`, and
/// (T3) a selected runtime with its pin state; `runtime_unpinned` is set only when `--allow-unpinned` let it run.
fn build_id(rt: Option<&RuntimeUse>, copy: Option<(&Path, &mbench_detect::scan::HostEnv)>) -> mbench_score::build::BuildId {
    let launcher = mbench_detect::sys::env_knob("MBENCH_LAUNCHER").and_then(|v| v.into_string().ok()).filter(|l| l.len() <= 40);
    let mut b = mbench_score::build::BuildId { backend: Some("vicehook".into()), launcher, ..Default::default() };
    if let Some(r) = rt {
        b.runtime_family = Some(r.info.id.clone());
        b.runtime_version = r.info.version.clone();
        b.runtime_unpinned = (r.pin == mbench_runtime::exe_pins::ExeVerdict::UnpinnedAllowed).then_some(true);
    } else if let Some((root, host)) = copy {
        (b.copy_runtime_name, b.copy_runtime_version, b.copy_runtime_tested) = copy_runtime(root, host);
    }
    b.sanitized()
}

/// G2: the benchmark copy's runtime for the record: the product name and
/// version from the first line of its `BUILD.txt` (strict allow-list and
/// length caps; a name that fails falls back to the engine exe's stem under
/// `bin\`, else `larp`), and whether detection calls it known-tested
/// ("supported"). Read-only (capped reads).
fn copy_runtime(root: &Path, host: &mbench_detect::scan::HostEnv) -> (Option<String>, Option<String>, Option<bool>) {
    use mbench_score::build::{copy_name_ok, copy_version_ok};
    let line = mbench_detect::fsread::read_capped(&root.join("BUILD.txt"), 64 * 1024).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| t.lines().next().map(|l| l.trim_start_matches('\u{feff}').trim().to_string())).unwrap_or_default();
    let mut words = line.split_whitespace();
    let exe = spawn::game_exe_names().into_iter().map(|n| root.join("bin").join(n)).find(|p| mbench_detect::fsread::is_plain_file(p));
    let stem = exe.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).filter(|s| copy_name_ok(s)).unwrap_or_else(|| "larp".into());
    let name = words.next().filter(|w| copy_name_ok(w)).map(str::to_string).unwrap_or(stem);
    let version = line.split_whitespace().find(|t| t.starts_with('v') && copy_version_ok(t)).map(str::to_string);
    let tested = exe.and_then(|e| mbench_detect::runtimes::list(host, &[root.to_path_buf()]).into_iter().find(|r| r.exe.to_string_lossy().eq_ignore_ascii_case(&e.to_string_lossy())).map(|r| r.status == "supported"));
    (Some(name), version, tested)
}

/// How one run ended (the run happened: the tool was spawned).
#[derive(Debug)]
pub struct RunOutcome {
    pub valid: bool,
    /// g9c: one plain sentence that says what ended the run (`GAME_CRASHED_BEFORE_START`), printed
    /// before everything else; no path, no module name.
    pub headline: Option<String>,
    /// S-TESTER / S-GENERIC (G7): the results label of a non-pinned runtime
    /// (`None` for the developer's pinned copy and runner runs).
    pub runtime_label: Option<&'static str>,
    /// Run-invalid and canary codes, in order of detection.
    pub codes: Vec<&'static str>,
    pub tool_exit: Option<u32>,
    pub marker_held: bool,
    pub analysis: Analysis,
    /// Plan facts (no nonce).
    pub records: usize,
    pub positions: usize,
    pub plan_sha256: String,
    /// The run folder the tool made, when `pack-run.json` was written into it
    /// (the caller scores it; never printed).
    pub run_dir: Option<PathBuf>,
    /// T5: the run folders of a session launch, one per pack in order (`run_dir` is `None` then).
    pub part_dirs: Vec<PathBuf>,
    /// V1-8 MO-2: the frame-time cut, when `--presentmon` was given.
    pub pm: Option<PmRun>,
    /// SECST-9: the saves folder and settings.ini were restored and re-verified.
    pub saves_restored: bool,
    /// SECST-9: what the saves guard did (counts and codes only).
    pub saves_notes: Vec<String>,
}

/// V1-8 MO-2: what the PresentMon capture of one run gave.
#[derive(Debug)]
pub struct PmRun {
    /// `OK` or the capture / cut code.
    pub code: &'static str,
    /// Per-window statistics (numbers only); `None` when nothing was captured.
    pub report: Option<pmwin::Report>,
    /// FIX4: why the capture failed, counts only.
    pub diag: Option<mbench_presentmon::capture::CaptureDiag>,
    /// The coverage facts of every cut (logged as `PM_COVERAGE`), with or without a failure.
    pub facts: Option<mbench_presentmon::capture::CaptureDiag>,
}

impl RunOutcome {
    /// Codes, counts and hashes only (no nonce, no path, no coordinate).
    pub fn human(&self) -> String {
        let mut o = self.headline.as_ref().map_or_else(String::new, |h| format!("{h}\n"));
        o += &format!(
            "pack run: {}; tool exit {}; marker held {}; plan {} records, {} positions, sha256 {}\n",
            if self.valid { "VALID" } else { "INVALID" },
            self.tool_exit.map_or("-".to_string(), |c| c.to_string()),
            self.marker_held,
            self.records,
            self.positions,
            self.plan_sha256
        );
        if let Some(l) = self.runtime_label {
            o.push_str(&format!("runtime: {l}\n"));
        }
        if !self.codes.is_empty() {
            o.push_str(&format!("codes: {}\n", self.codes.join(", ")));
        }
        if let Some(d) = &self.analysis.director {
            o.push_str(&format!("director: armed {}, scenes done {}, readbacks {}/{}, dormant [{}], refusals [{}]\n", d.armed, d.scenes_done, d.readbacks_ok, d.readbacks, d.dormant.join(", "), d.refusals.join(", ")));
        }
        o.push_str(&format!("saves restored: {}\n", if self.saves_restored { "yes (byte for byte, re-verified)" } else { "NO" }));
        for n in &self.saves_notes {
            o.push_str(n);
            o.push('\n');
        }
        if let Some(pm) = &self.pm {
            match &pm.diag {
                Some(d) => {
                    o.push_str(&format!("presentmon: {} ({})\n", pm.code, d.human()));
                    // LF2-2: how PresentMon ran, when the capture yielded no frames.
                    let f = d.facts_line();
                    if !f.is_empty() {
                        o.push_str(&format!("presentmon run: {f}\n"));
                    }
                }
                None => o.push_str(&format!("presentmon: {}\n", pm.code)),
            }
            if let Some(r) = &pm.report {
                o.push_str(&format!("frame-time basis: {}\n", r.low_method));
                o.push_str(&r.human());
            }
        }
        o
    }
}

/// The temp plan's RAII owner (PV14-1): drop discards, never promotes.
struct TempPlan {
    staging: Option<out::Staging>,
    gone: bool,
}

impl TempPlan {
    fn finish(&mut self) -> bool {
        if let Some(s) = self.staging.take() {
            self.gone = s.discard();
        }
        self.gone
    }
}

impl Drop for TempPlan {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The held arm event and consumed-arm marker (SECV14-1): one RAII owner.
#[derive(Default)]
struct Held {
    event: Option<ArmEvent>,
    marker: Option<ArmedMarker>,
}

/// OL2: a session that cannot share one launch (refused before anything is written).
fn session_refusal(detail: &str) -> RunErr {
    RunErr::new(mbench_pack::Code::SessionChain.as_str(), format!("{detail}; run these packs one launch each"))
}

/// SECV14-6 / SECV14-7 / V1-4 spawn scope: the Director's plan policy,
/// checked by the host before any plan is written (the Director checks the
/// same before any native call).
pub fn director_policy(m: &Manifest, records: &[Record]) -> Res<()> {
    let action = |r: &Record| m.exec(r.index as usize).map(|e| e.action.as_str()).unwrap_or("");
    for r in records {
        let Some(e) = m.exec(r.index as usize) else { return refuse(codes::BUFFER_DISABLED, "unknown index") };
        if e.args.iter().any(|a| matches!(a, ArgShape::Buffer(_))) {
            return refuse(codes::BUFFER_DISABLED, format!("a {} record uses a Director buffer (V1-5)", e.action));
        }
        // R20 S3a (SECST-1, -10): only the vehicle spawn exists (through the
        // pinned ViceHook export); every other spawn stays disabled.
        if e.budget == manifest::Budget::Spawn && e.action != "spawn_vehicle" {
            return refuse(codes::SPAWN_DISABLED, "only the vehicle spawn exists (R20 S3a)");
        }
    }
    // R20 S3a (SECST-10): the vehicle spawns in the highest scene, up to
    // FX_COMBAT_SPAWNS_MAX (G2); R21 S4a (SECDR-4): a seat record has exactly
    // one spawn in its scene. OL1: a seat scene may lie below the highest scene
    // (a drive before the combat scene); its one spawn is then a spawn outside
    // the highest scene. OL2: at most plan::MAX_SEATS seat records, each in its
    // own scene (several drives in one launch). (The C lb_plan_policy SPAWN_SCENE.)
    let top = records.iter().map(|r| r.scene).max().unwrap_or(0);
    let seats: Vec<u16> = records.iter().filter(|r| r.kind == plan::KIND_ACTION && action(r) == "seat_vehicle").map(|r| r.scene).collect();
    if seats.len() > plan::MAX_SEATS {
        return refuse(codes::SPAWN_SCENE, format!("more than {} seat records", plan::MAX_SEATS));
    }
    if seats.iter().enumerate().any(|(i, s)| seats[..i].contains(s)) {
        return refuse(codes::SPAWN_SCENE, "two seat records in one scene");
    }
    let mut in_seat = vec![0usize; seats.len()];
    let mut in_top = 0usize;
    for r in records.iter().filter(|r| r.kind == plan::KIND_ACTION && action(r) == "spawn_vehicle") {
        if let Some(k) = seats.iter().position(|s| *s == r.scene) {
            in_seat[k] += 1;
        } else if r.scene == top {
            in_top += 1;
        } else {
            return refuse(codes::SPAWN_SCENE, "a vehicle spawn outside the last scene and the seat scenes");
        }
    }
    if in_seat.iter().any(|n| *n != 1) || in_top > mbench_pack::pack::FX_COMBAT_SPAWNS_MAX {
        return refuse(codes::SPAWN_SCENE, "a seat record without exactly one vehicle spawn in its scene, or more spawns than allowed");
    }
    // R21 S4b (SECDR-8): route points only in a seat scene, at most
    // DRIVE_POINTS_MAX per seat scene.
    for s in records.iter().filter(|r| r.kind == plan::KIND_ACTION && action(r) == "drive_point").map(|r| r.scene) {
        if !seats.contains(&s) {
            return refuse(codes::SPAWN_SCENE, "a route point without the seat record in its scene");
        }
    }
    for s in &seats {
        if records.iter().filter(|r| r.kind == plan::KIND_ACTION && action(r) == "drive_point" && r.scene == *s).count() > mbench_pack::pack::DRIVE_POINTS_MAX {
            return refuse(codes::SPAWN_SCENE, format!("scene {s}: more than {} route points", mbench_pack::pack::DRIVE_POINTS_MAX));
        }
    }
    // MO-4 (SECMO4-4): explosion and fire records only in the highest scene
    // (the C lb_plan_policy FX_SCENE).
    if records.iter().any(|r| plan::fx_budget(r.budget) && r.scene != top) {
        return refuse(codes::FX_SCENE, "an explosion or fire record outside the last scene");
    }
    let camera = m.handle_index("camera");
    let mut scenes: Vec<u16> = records.iter().map(|r| r.scene).collect();
    scenes.sort_unstable();
    scenes.dedup();
    for s in scenes {
        let mut made = false;
        let mut creates = 0;
        for r in records.iter().filter(|r| r.scene == s) {
            // V1-8: a path header names cam_create but creates nothing.
            if r.kind == plan::KIND_PATH_HEADER {
                continue;
            }
            if action(r) == "cam_create" {
                creates += 1;
                made = true;
                continue;
            }
            let consumes = m.exec(r.index as usize).is_some_and(|e| e.args.iter().any(|a| matches!(a, ArgShape::Handle(k) if Some(*k) == camera)));
            if consumes && !made {
                return refuse(codes::HANDLE_ORDER, format!("scene {s}: a camera consumer before cam_create"));
            }
        }
        if creates > 1 {
            return refuse(codes::CAM_COUNT, format!("scene {s}: more than one cam_create"));
        }
    }
    // V1-5b.VS (SECVS-13, BUILD-DECISION-1): mirror of the C Director's
    // pre-arm check: at most one teleport per scene (else DORMANT INTERNAL).
    for s in records.iter().map(|r| r.scene) {
        // v0.3: a settle record (kind 3) names teleport but is never one.
        if records.iter().filter(|r| r.scene == s && r.kind == plan::KIND_ACTION && action(r) == "teleport").count() > 1 {
            return refuse("INTERNAL", format!("scene {s}: more than one teleport"));
        }
    }
    // R26 S8: mirror of the C pre-arm check: a crowd carrier is a one-shot
    // kind-0 record at 0/0, at most one per scene (else DORMANT INTERNAL).
    let crowds: Vec<&Record> = records.iter().filter(|r| action(r) == "crowd").collect();
    for (i, r) in crowds.iter().enumerate() {
        if r.kind != plan::KIND_ACTION || r.every_frames != 0 || r.at_frame != 0 || r.at_ms != 0 || crowds[..i].iter().any(|q| q.scene == r.scene) {
            return refuse("INTERNAL", format!("scene {}: a crowd record must be one per scene, one-shot at 0/0", r.scene));
        }
    }
    Ok(())
}

/// SECV14-2 / SECV14-5: the plan's Director-internal call set must be in
/// the probe step's set; without a probe step every one must be `in_game`.
/// A disputed one never arms.
pub fn director_call_set_ok(m: &Manifest, records: &[Record], step: Option<ProbeStep>) -> Res<()> {
    for i in m.director_call_set(records) {
        let d = &m.director[i as usize];
        if d.proof == Proof::Disputed {
            return refuse(codes::PROOF_TOO_LOW, format!("Director native {} is disputed", d.action));
        }
        match step {
            Some(s) if !s.director_set(m).contains(&i) => return refuse("PROBE_STEP_SET", format!("Director native {} is outside the probe step's set", d.action)),
            None if d.proof != Proof::InGame => return refuse(codes::PROOF_TOO_LOW, format!("Director native {} is not in_game", d.action)),
            _ => {}
        }
    }
    Ok(())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Read-only shared tail of one file from `pos`; appends complete bytes to
/// `out` (capped at `cap`; `over` is set past it).
fn tail(path: &Path, pos: &mut u64, out: &mut Vec<u8>, cap: usize, over: &mut bool) {
    let Ok(mut f) = std::fs::File::open(path) else { return };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return };
    if len < *pos || f.seek(SeekFrom::Start(*pos)).is_err() {
        return;
    }
    let want = (len - *pos).min(1 << 20) as usize;
    let mut buf = vec![0u8; want];
    let Ok(n) = f.read(&mut buf) else { return };
    *pos += n as u64;
    if out.len() + n > cap {
        *over = true;
        let room = cap.saturating_sub(out.len());
        out.extend_from_slice(&buf[..room]);
    } else {
        out.extend_from_slice(&buf[..n]);
    }
}

/// The relevant ViceHook log lines (faults and plugin reloads) of `bytes`.
fn hook_events(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes).lines().filter(|l| l.contains("faulted") || l.contains("plugins unloaded")).map(|l| l.to_string()).collect()
}

/// SECVS-8: the soak covers the worst-case run length (plan expiry uses it
/// too), never the expected one; capped at 600 min.
fn soak_minutes(c: &mbench_pack::pack::Compiled) -> u64 {
    (c.worst_run_ms / 60_000 + 2).min(600)
}

/// The verb, shared by `pack_run` and every test fixture (PV14-2a).
/// The run log's stage watcher: one `STAGE` event each time the Director
/// log's stage or scene changes (parsed only when the log grew).
struct StageWatch {
    len: usize,
    last: Option<(crate::progress::Stage, Option<u32>)>,
}

impl StageWatch {
    fn update(&mut self, dir_log: &[u8], log: &RunLog) {
        if dir_log.len() == self.len {
            return;
        }
        self.len = dir_log.len();
        let snap = crate::progress::Snap::parse(&String::from_utf8_lossy(dir_log));
        let now = (snap.stage, snap.scene_index());
        if self.last != Some(now) {
            self.last = Some(now);
            log.event(Level::Info, "director", now.0.id(), now.1, "STAGE", runlog::attrs([("stage", json!(now.0.id())), ("scene_index", json!(now.1)), ("director_ms", json!(snap.last_ts))]));
        }
    }
}

fn adapter_attrs(g: Option<&sys::Gpu>) -> runlog::Attrs {
    match g {
        Some(g) => runlog::attrs([("adapter", json!({"name": g.name, "vendor_id": g.vendor_id, "device_id": g.device_id, "vram_mb": g.dedicated_vram_mb, "umd_version": g.umd_version}))]),
        None => runlog::attrs([("adapter", Value::Null)]),
    }
}

/// The run note when the runtime names another card for the real adapter.
pub(crate) const ADAPTER_NAME_DIFFERS_NOTE: &str = "The runtime reports a different card name; the real adapter is used for the result.";

/// R25 §2.1 item 2: the real DXGI adapters against the launcher banner's GPU.
/// Matching ANY enumerated adapter is not a mismatch (hybrid laptops); the
/// recorded adapter prefers the game monitor's adapter, then the banner's.
/// A banner whose name and ids differ but whose driver version and video memory
/// are a real adapter's is that adapter under another name: an informational
/// note (returned, and in the `ADAPTER_CHECK` event), not a mismatch.
#[cfg(test)]
fn adapter_check(adapters: &[sys::Adapter], play_log: Option<&str>, monitor: Option<isize>, log: &RunLog) -> Option<&'static str> {
    adapter_check_with(adapters, play_log, monitor, log, true)
}

/// [`adapter_check`] with the profile's `gpu_banner` switch (P0).
fn adapter_check_with(adapters: &[sys::Adapter], play_log: Option<&str>, monitor: Option<isize>, log: &RunLog, gpu_banner: bool) -> Option<&'static str> {
    let banner = play_log.and_then(|t| adapter::banner_gpu_with(t, gpu_banner));
    // e3: a known game-monitor HMONITOR wins over the banner naming the GPU.
    let chosen = sys::preferred_adapter(adapters, banner.as_ref().map(|b| (b.vendor_id, b.device_id)), monitor).map(|a| a.gpu.clone());
    let pairs: Vec<(u16, u16)> = adapters.iter().map(|a| (a.gpu.vendor_id, a.gpu.device_id)).collect();
    let ids_differ = match (&banner, chosen.as_ref()) {
        (Some(b), _) if !pairs.is_empty() => adapter::adapter_mismatch_any(&pairs, b),
        (Some(b), Some(g)) => adapter::adapter_mismatch(g.vendor_id, g.device_id, b),
        _ => false,
    };
    let name_differs = ids_differ
        && banner.as_ref().is_some_and(|b| adapters.iter().any(|a| adapter::same_adapter_other_name(a.gpu.umd_version.as_deref(), a.gpu.dedicated_vram_mb, b)));
    let mismatch = ids_differ && !name_differs;
    let mut a = adapter_attrs(chosen.as_ref());
    a.insert("banner".into(), banner.as_ref().map_or(Value::Null, |b| json!({"name": b.name, "vendor_id": b.vendor_id, "device_id": b.device_id})));
    a.insert("adapter_mismatch".into(), json!(mismatch));
    if name_differs {
        a.insert("name_differs".into(), json!(true));
        a.insert("note".into(), json!(ADAPTER_NAME_DIFFERS_NOTE));
    }
    log.event(if mismatch { Level::Warn } else { Level::Info }, "lbench", "analysis", None, if mismatch { "ADAPTER_MISMATCH" } else { "ADAPTER_CHECK" }, a);
    name_differs.then_some(ADAPTER_NAME_DIFFERS_NOTE)
}

/// The run log of one `core` call (R25 §2.1): `RUN_START` first, and on every
/// exit path (`?` refusals included) `RUN_END` last when it drops. The bytes
/// are written into the run folder once `core` has set it; a refusal before
/// the tool is spawned has no run folder, so that log goes to
/// `<runs_root>\<date>\refusals\<stamp>-<code>\lbench.log.jsonl` (L4).
struct LogGuard {
    log: Option<RunLog>,
    runs_root: PathBuf,
    refusal: std::cell::Cell<Option<&'static str>>,
    run_dir: std::cell::RefCell<Option<PathBuf>>,
    end: std::cell::RefCell<Option<(&'static str, runlog::Attrs)>>,
}

impl std::ops::Deref for LogGuard {
    type Target = RunLog;
    fn deref(&self) -> &RunLog {
        self.log.as_ref().expect("log is open until drop")
    }
}

impl LogGuard {
    fn start(header: runlog::Attrs, runs_root: &Path) -> LogGuard {
        LogGuard { log: Some(RunLog::start(RunLog::level_from_env(), header)), runs_root: runs_root.to_path_buf(), refusal: Default::default(), run_dir: Default::default(), end: Default::default() }
    }

    /// The outcome the footer reports (otherwise the run is "refused").
    fn set_end(&self, status: &'static str, attrs: runlog::Attrs, run_dir: Option<&PathBuf>) {
        *self.end.borrow_mut() = Some((status, attrs));
        *self.run_dir.borrow_mut() = run_dir.cloned();
    }
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        let Some(log) = self.log.take() else { return };
        let (status, attrs) = self.end.borrow_mut().take().unwrap_or(("refused", runlog::Attrs::new()));
        let dir = self.run_dir.borrow_mut().take();
        let run_id = dir.as_ref().and_then(|d| d.file_name()).map_or_else(|| "unknown".to_string(), |n| n.to_string_lossy().into_owned());
        let bytes = log.finish(&run_id, status, attrs);
        if let Some(d) = dir {
            let _ = out::write_new_file_in(&d, runlog::FILE, &bytes);
        } else {
            let (date, leaf) = refusal_names(now_ms(), local_offset_min().unwrap_or(0), self.refusal.get().unwrap_or("norundir"));
            let _ = out::write_refusal_log(&self.runs_root, &date, &leaf, runlog::FILE, &bytes);
        }
    }
}

/// `(date, "<yyyymmdd-hhmmssmmm>-<code>")` of a refusal log folder: the local
/// time of `ms` (UTC epoch ms, `offset_min` east of UTC) and the lower-cased code.
fn refusal_names(ms: u64, offset_min: i32, code: &str) -> (String, String) {
    let local = ms.saturating_add_signed(i64::from(offset_min) * 60_000);
    let iso = mbench_detect::osevents::iso_utc(local);
    let compact: String = iso.chars().filter(char::is_ascii_digit).collect();
    let code: String = code.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' }).collect();
    (iso[..10].to_string(), format!("{}-{}-{code}", &compact[..8], &compact[8..]))
}

/// The tool's last error text (run-test.ps1 top-level trap): `<store>\last-tool-error.txt`
/// in the active store folder (`config::store_dir`: mbench, or the old lbench while only that exists).
fn tool_error_path(local_appdata: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    local_appdata.map(|la| mbench_detect::config::store_dir(la).join("last-tool-error.txt"))
}

fn tool_error_file(inputs: &CoreInputs) -> Option<std::path::PathBuf> {
    tool_error_path(inputs.env.host.local_appdata.as_deref())
}

/// S-GENERIC v2 (R1-R3, R5): an engine family stem allowed for the recorded exe:
/// the stem rule, and for a family other than `larp` the exe is `<stem>.exe`.
pub fn family_matches(stem: &str, exe: &str) -> bool {
    mbench_runtime::compat::engine_stem_ok(stem) && (stem == mbench_runtime::compat::GENERIC_STEM || exe.strip_suffix(".exe") == Some(stem))
}

/// Defect A (g9): the launch tool's exit code when it stopped before the game
/// process was ever created (run-test.ps1 top-level trap, flag set just before
/// the one game `Start-Process`). Only this exact code, not timed out and not
/// cancelled, counts as "refused before launch"; every other ending is treated
/// as a run that may have started the game (fail closed).
pub const TOOL_REFUSED_PRE_LAUNCH_EXIT: u32 = 7;
/// The code shown when a pre-launch refusal names no code of its own.
pub const TOOL_REFUSED: &str = "TOOL_REFUSED";

/// Whether the tool ended with the pre-launch refusal exit (see
/// [`TOOL_REFUSED_PRE_LAUNCH_EXIT`]).
pub fn refused_before_launch(e: &Exit) -> bool {
    e.code == Some(TOOL_REFUSED_PRE_LAUNCH_EXIT) && !e.timed_out && !e.cancelled
}

/// The launch tool's marker in the runs folder; it gains `game_pid` right after the game's `Start-Process`.
pub const TOOL_MARKER_NAME: &str = "vh-armed.json";

/// A1: the `game_pid` of the tool's marker (`<runs>\vh-armed.json`), read the
/// way run-test.ps1's `Read-VhMarkerPid` reads it (one read, at most 16384
/// bytes, the key exactly once, value `[1-9][0-9]{0,9}` up to `u32::MAX`).
/// `Ok(None)`: no marker, or a marker without the key. `Err(())`: anything
/// else (unreadable, a link or folder, oversize, the key twice, a bad value);
/// callers treat that as "the game may have been started" (fail closed).
pub fn tool_marker_game_pid(runs_root: &Path) -> Result<Option<u32>, ()> {
    let p = runs_root.join(TOOL_MARKER_NAME);
    let bytes = match mbench_detect::fsread::read_capped(&p, 16384) {
        Ok(b) => b,
        Err(mbench_detect::fsread::ReadErr::Missing) => return Ok(None),
        Err(_) if !mbench_detect::fsread::exists_nofollow(&p) => return Ok(None),
        Err(_) => return Err(()),
    };
    parse_marker_game_pid(&String::from_utf8_lossy(&bytes))
}

fn parse_marker_game_pid(text: &str) -> Result<Option<u32>, ()> {
    const KEY: &str = "\"game_pid\"";
    let Some(i) = text.find(KEY) else { return Ok(None) };
    if text[i + KEY.len()..].contains(KEY) {
        return Err(());
    }
    let rest = text[i + KEY.len()..].trim_start_matches([' ', '\t', '\r', '\n']);
    let rest = rest.strip_prefix(':').ok_or(())?.trim_start_matches([' ', '\t', '\r', '\n']);
    let digits: &str = &rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())];
    let after = rest[digits.len()..].chars().next();
    if digits.is_empty() || digits.len() > 10 || digits.starts_with('0') || after.is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return Err(());
    }
    digits.parse::<u64>().ok().and_then(|v| u32::try_from(v).ok()).map(Some).ok_or(())
}

/// A1: what the poll saw of the game while the launch tool ran: a game process
/// (the `live_game_count` poll of the first start; a failed snapshot counts),
/// or a marker `game_pid` that was not there before the spawn (or a marker that
/// could no longer be read). Either one means exit 7 is NOT "refused before launch".
#[derive(Debug)]
pub struct ToolGameSeen {
    before: Result<Option<u32>, ()>,
    pub seen: bool,
}

impl ToolGameSeen {
    pub fn start(runs_root: &Path) -> ToolGameSeen {
        ToolGameSeen { before: tool_marker_game_pid(runs_root), seen: false }
    }

    /// One poll: the process snapshot of `names` under `root` and the marker.
    pub fn poll(&mut self, root: &Path, names: &[&str], runs_root: &Path) {
        if self.seen {
            return;
        }
        self.seen = spawn::live_game_count(root, names) > 0;
        self.marker(runs_root);
    }

    /// The marker only (also once after the tool has returned).
    pub fn marker(&mut self, runs_root: &Path) {
        let now = tool_marker_game_pid(runs_root);
        if now != self.before && now != Ok(None) {
            self.seen = true;
        }
    }
}

/// The refusal code and plain sentence of a pre-launch refusal, from the
/// tool's error file (`refused: CODE: sentence | position`) written after
/// `since`. Display only: the decision is the exit code. The code must be
/// `[A-Z][A-Z0-9_]{2,47}`; the sentence is cut at 300 characters, printable
/// ASCII only, with the user's folders as placeholders. No usable text gives
/// [`TOOL_REFUSED`] and a fixed sentence.
pub fn pre_launch_refusal(local_appdata: Option<&Path>, since: std::time::SystemTime, host: &mbench_detect::scan::HostEnv) -> (&'static str, String) {
    const FIXED: &str = "The launch tool refused before it started the game.";
    let text = tool_error_path(local_appdata)
        .filter(|f| std::fs::metadata(f).and_then(|m| m.modified()).is_ok_and(|t| t >= since))
        .and_then(|f| mbench_detect::fsread::read_capped(&f, 4096).ok())
        .map(|b| String::from_utf8_lossy(&b).replace(['\r', '\n'], " "))
        .unwrap_or_default();
    parse_pre_launch_refusal(&text, host).unwrap_or((TOOL_REFUSED, FIXED.to_string()))
}

fn parse_pre_launch_refusal(text: &str, host: &mbench_detect::scan::HostEnv) -> Option<(&'static str, String)> {
    let msg = text.split(" | ").next()?.trim();
    let rest = msg.strip_prefix("refused: ")?;
    let (code, sentence) = rest.split_once(':')?;
    let ok = (3..=48).contains(&code.len()) && code.as_bytes()[0].is_ascii_uppercase() && code.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_');
    if !ok {
        return None;
    }
    let sentence: String = sentence.trim().chars().take(300).map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' }).collect();
    let shown = mbench_sweep::realwatch::shown_text(&sentence, host);
    let code: &'static str = [TOOL_REFUSED, codes::GO_FOCUS_PROBE, codes::RUNNER_CACHE_PATH, codes::RUNNER_CACHE_NOT_PLAIN, codes::RUNNER_CACHE_OVERLAP]
        .into_iter()
        .find(|k| *k == code)
        .unwrap_or_else(|| Box::leak(code.to_string().into_boxed_str()));
    Some((code, shown))
}

/// uiwire item 3a: the run code of a tool refusal (`refused: CODE: ...`) in the
/// tool's error text, from a closed list (any other text gives `None`).
pub fn tool_refusal_code(tail: &str) -> Option<&'static str> {
    const KNOWN: [&str; 4] = [codes::GO_FOCUS_PROBE, codes::RUNNER_CACHE_PATH, codes::RUNNER_CACHE_NOT_PLAIN, codes::RUNNER_CACHE_OVERLAP];
    let at = tail.rfind("refused: ")? + "refused: ".len();
    let code = tail[at..].split(':').next()?.trim();
    KNOWN.into_iter().find(|k| *k == code)
}

/// uiwire item 3a: `GO_FOCUS_TIMEOUT` when the tool's summary.json in `run_dir`
/// gives it as the stop reason (read capped; anything else gives `None`).
pub fn summary_stop_code(run_dir: &Path) -> Option<&'static str> {
    summary_stop_code_of(&mbench_detect::fsread::read_capped(&run_dir.join("summary.json"), 1024 * 1024).ok()?)
}

/// g9c: from the tool's summary.json in `run_dir`: whether the Director's go event was never
/// created (the scene never armed) and the game's own exit code. `None` without a readable file.
/// small item 5: when the tool closed the still-running game (`ended_by_tool`), the exit code
/// (1 from the forced close) is the tool's, not the game's, and is not reported.
pub fn summary_go_facts(run_dir: &Path) -> Option<(bool, Option<i64>)> {
    summary_go_facts_of(&mbench_detect::fsread::read_capped(&run_dir.join("summary.json"), 1024 * 1024).ok()?)
}

fn summary_go_facts_of(b: &[u8]) -> Option<(bool, Option<i64>)> {
    let v: Value = serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(b)).ok()?;
    let not_created = v.get("director").and_then(|d| d.get("go_event")).and_then(Value::as_str) == Some("not_created");
    let ended_by_tool = v.get("ended_by_tool").and_then(Value::as_bool) == Some(true);
    Some((not_created, v.get("exit_code").and_then(Value::as_i64).filter(|_| !ended_by_tool)))
}

/// [`summary_stop_code`] over the file's bytes.
fn summary_stop_code_of(b: &[u8]) -> Option<&'static str> {
    let v: Value = serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(b)).ok()?;
    if let Some(c) = mbench_score::crash::loading_exit_code(&v) {
        return Some(c);
    }
    let reason = v.get("stop_reason")?.as_str()?;
    [codes::GO_FOCUS_TIMEOUT, codes::WORLD_NOT_REACHED].into_iter().find(|c| reason == *c || reason.strip_prefix(*c).is_some_and(|r| r.starts_with(':')))
}

/// G1: how long the launch tool waits for the playable world (`-MaxWaitWorldMinutes`):
/// [`WORLD_WAIT_MINUTES`], never more than the wall limit minus 2 (at least 1).
/// F: 20 minutes, so a first world load that still compiles shaders on a slow
/// PC is not cut short.
pub const WORLD_WAIT_MINUTES: u32 = 20;

pub fn world_wait_minutes(max_wall_minutes: u32) -> u32 {
    WORLD_WAIT_MINUTES.min(max_wall_minutes.saturating_sub(2)).max(1)
}

#[cfg(test)]
mod uiwire_tests {
    use super::*;

    #[test]
    fn tool_refusals_become_their_codes_and_nothing_else() {
        assert_eq!(tool_refusal_code("x refused: GO_FOCUS_PROBE: the game-window check could not be set up"), Some(codes::GO_FOCUS_PROBE));
        for c in [codes::RUNNER_CACHE_PATH, codes::RUNNER_CACHE_NOT_PLAIN, codes::RUNNER_CACHE_OVERLAP] {
            assert_eq!(tool_refusal_code(&format!("at line 9 refused: {c}: the runner cache overlaps the main install")), Some(c));
        }
        for t in ["refused: SOMETHING_ELSE: x", "GO_FOCUS_PROBE", "", "refused: GO_FOCUS_PROBEX: y"] {
            assert_eq!(tool_refusal_code(t), None, "{t}");
        }
    }

    #[test]
    fn summary_go_focus_timeout_is_a_code() {
        let sum = b"\xEF\xBB\xBF{\"name\":\"x\",\"stop_reason\":\"GO_FOCUS_TIMEOUT: the game window was not in front within 60 s, so no scene was measured\"}";
        assert_eq!(summary_stop_code_of(sum), Some(codes::GO_FOCUS_TIMEOUT));
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"GO_FOCUS_TIMEOUT"}"#), Some(codes::GO_FOCUS_TIMEOUT));
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"director end"}"#), None);
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"exited code 1 GO_FOCUS_TIMEOUT:"}"#), None);
    }

    /// g9c: the go event's state and the game's exit code from summary.json.
    #[test]
    fn summary_go_facts_read_the_go_event_and_exit_code() {
        let sum = b"\xEF\xBB\xBF{\"stop_reason\":\"exited code -1073741819\",\"exit_code\":-1073741819,\"director\":{\"go_event\":\"not_created\",\"go_event_s\":null}}";
        assert_eq!(summary_go_facts_of(sum), Some((true, Some(-1073741819))));
        assert_eq!(summary_go_facts_of(br#"{"exit_code":0,"director":{"go_event":"set"}}"#), Some((false, Some(0))));
        assert_eq!(summary_go_facts_of(br#"{"exit_code":null}"#), Some((false, None)), "no director block: not said to be before the start");
        // small item 5: a valid run's game closed by the tool at the end (taskkill /F: exit code 1).
        assert_eq!(summary_go_facts_of(br#"{"stop_reason":"director end","exit_code":1,"ended_by_tool":true}"#), Some((false, None)));
        assert_eq!(summary_go_facts_of(br#"{"exit_code":1,"ended_by_tool":false}"#), Some((false, Some(1))));
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"director end","exit_code":1,"ended_by_tool":true,"world_reached_s":100}"#), None, "a tool-ended valid run is not a failure");
        assert_eq!(summary_go_facts_of(b"not json"), None);
        assert_eq!(summary_stop_code_of(b"not json"), None);
        // G1: the world wait ran out.
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"WORLD_NOT_REACHED: the game did not reach the playable world after 20 minutes, so no scene was measured"}"#), Some(codes::WORLD_NOT_REACHED));
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"WORLD_NOT_REACHEDX: y"}"#), None);
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"world not reached in time"}"#), None);
        assert_eq!(summary_stop_code_of(br#"{"stop_reason":"exited code -2005270523","exit_code":-2005270523,"world_reached_s":null}"#), Some(mbench_score::crash::DEVICE_REMOVED_LOADING));
        assert_eq!(summary_stop_code(Path::new(r"Z:\no\such\run")), None, "no summary");
    }
}

/// The last ~600 bytes of the tool's error file (written during this run), one line, or None.
fn tool_error_tail(inputs: &CoreInputs, since: std::time::SystemTime) -> Option<String> {
    let f = tool_error_file(inputs)?;
    // A file older than this run's tool start is a stale one from an earlier run.
    if std::fs::metadata(&f).and_then(|m| m.modified()).ok()? < since {
        return None;
    }
    let bytes = std::fs::read(f).ok()?;
    let from = bytes.len().saturating_sub(600);
    let t = String::from_utf8_lossy(&bytes[from..]).replace(['\r', '\n'], " ");
    let t = t.trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

/// Clean profile: the game's input script is `<runs_root>\input\menu.txt` (`LARP_INPUT_SCRIPT`).
/// Create it with the canonical default ([`mbench_lab::plan::MENU_TXT`]) when it is missing; an
/// existing plain file (a user-edited one) is never overwritten or touched. Returns the script path.
pub fn ensure_input_script(runs_root: &Path) -> Res<PathBuf> {
    let dir = runs_root.join("input");
    let path = dir.join("menu.txt");
    if mbench_detect::fsread::meta(&path).is_some() {
        if mbench_detect::fsread::is_plain_file(&path) {
            return Ok(path);
        }
        return refuse(codes::OUT, "the input script path is not a plain file");
    }
    mbench_setup::ensure_runs_dir(&dir).map_err(|_| RunErr::new(codes::OUT, "the input script folder could not be created"))?;
    if mbench_detect::fsread::meta(&path).is_none() {
        let r = mbench_detect::out::write_new_loose_in(&dir, "menu.txt", mbench_lab::plan::MENU_TXT.as_bytes());
        if r.is_err() && mbench_detect::fsread::meta(&path).is_none() {
            return refuse(codes::OUT, "the default input script could not be created");
        }
    }
    Ok(path)
}

fn core(args: &PackRunArgs, inputs: &CoreInputs) -> Res<RunOutcome> {
    let adapters = sys::all_adapters().unwrap_or_default();
    // Before the launch no game window or banner exists yet, so this header
    // adapter uses the discrete/VRAM fallback; the end-of-run ADAPTER_CHECK
    // event records the monitor/banner-preferred adapter (e3).
    let gpu_owned = sys::preferred_adapter(&adapters, None, None).map(|a| a.gpu.clone()).or_else(|| sys::real_gpu().ok());
    let gpu = gpu_owned.as_ref();
    let guard = LogGuard::start(adapter_attrs(gpu), &inputs.runs_root);
    let log: &RunLog = &guard;
    let result = (|| -> Res<RunOutcome> {
    // 0.1.4: the benchmark tag is checked (and its id fixed) before anything else.
    let bench = bench_tag(args)?;
    // Pre-run session check: a locked or disconnected Windows session (or an unreadable
    // session state) refuses with SESSION_LOCKED before anything else is touched.
    #[cfg(test)]
    let session = inputs.session.unwrap_or_else(session_state);
    #[cfg(not(test))]
    let session = session_state();
    if session != SessionState::Active {
        return refuse(codes::SESSION_LOCKED, SESSION_LOCKED_MESSAGE);
    }
    // A Remote Desktop (RDP) session: the game would draw for the remote connection,
    // not this PC's own screen and graphics card. Refused with its own sentence
    // (under RDP the console screen also reads off; this names the real cause).
    if remote_now(inputs) {
        return refuse(codes::REMOTE_DESKTOP, REMOTE_DESKTOP_MESSAGE);
    }
    // A screen that is off shows no frames, so PresentMon would see none: refused
    // before anything is launched (an unreadable state goes on).
    if screen_now(inputs).is_off() {
        return refuse(codes::DISPLAY_OFF, DISPLAY_OFF_MESSAGE);
    }
    // 0. SECST-9: the target must be the pinned test copy, never the main
    //    install: refused before any process, nonce, plan or write.
    //    T3: a selected runtime is checked first (detected, not main, exe allow-list);
    //    its own data folder is then the saves target, still through the same guard.
    let rt = match &args.runtime {
        Some(sel) => resolve_runtime(sel, &inputs.root, &inputs.env.host, &mbench_runtime::exe_pins::pins(), inputs.saves.play_install.as_deref())?,
        None => None,
    };
    // P1-3: a runner-only setup (no marked benchmark copy) skips the copy/package gate; the
    // runner must then name the game exe itself (its own config / game-dir.txt).
    let runner_only = rt.is_some() && (state::check_package(&inputs.root).is_err() || mbench_detect::config::read_marker(&inputs.root).is_none());
    let runner_game = rt.as_ref().and_then(|r| mbench_detect::runtimes::runner_game_exe(&r.info.exe, &inputs.env.host));
    if runner_only && runner_game.is_none() {
        return refuse(codes::RUN_EXE_UNUSABLE, "the runner does not say where the game is; start it once by hand or set the game folder in the runner");
    }
    let saves_root = rt.as_ref().and_then(|r| r.info.data_root.clone()).unwrap_or_else(|| inputs.root.clone());
    // T3: a selected runtime's own data folder is the saves target; allow exactly that folder
    // in addition to the discovered runner roots (the main install is still refused first).
    let mut saves_layout = inputs.saves.clone();
    if rt.is_some() && !saves_layout.extra_roots.iter().any(|r| same_path(r, &saves_root)) {
        saves_layout.extra_roots.push(saves_root.clone());
    }
    // A clean profile has no runs folder yet (the launch tool makes its date
    // subfolders later), but the saves guard requires it to exist: create a
    // missing one after the same path checks, before check_target.
    if std::fs::symlink_metadata(&saves_layout.runs_dir).is_err() {
        saveguard::runs_dir_creatable(&saves_layout, &saves_root).map_err(sv)?;
        mbench_setup::ensure_runs_dir(&saves_layout.runs_dir).map_err(|_| RunErr::new(mbench_sweep::codes::SAVES_TARGET_REFUSED, "the runs folder does not exist and could not be created"))?;
    }
    // F3 / N4: an interrupted save import is tidied silently first (set-aside saves put
    //     back, stages and empty set-aside folders removed; never a folder with files).
    //     What is still left with no save is a missing save, not a never-started copy:
    //     the action is the import, not the first start.
    //     A game running from the copy is the answer even when the copy has its save
    //     (nothing may start beside it); any other tidy refusal with a save in place
    //     stays a note on the run.
    let mut tidy_note: Option<String> = None;
    if same_path(&saves_root, &saves_layout.pinned_root) && !mbench_detect::savepaths::import_leftovers(&saves_root).is_empty() {
        let tidy = saveguard::recover_import(&saves_layout, &saves_root);
        if let Err(e) = &tidy {
            if e.code == mbench_sweep::codes::SAVES_GAME_RUNNING {
                return Err(sv(e.clone()));
            }
        }
        if !mbench_detect::savepaths::import_leftovers(&saves_root).is_empty() && mbench_detect::savepaths::package_has_save(&saves_root) != Some(true) {
            // B / D: a tidy refusal (a link or junction) is the answer, not a plain COPY_NO_SAVE.
            tidy.map_err(sv)?;
            return refuse(mbench_sweep::codes::COPY_NO_SAVE, mbench_detect::savepaths::COPY_NO_SAVE_TEXT);
        }
        if let Err(e) = tidy {
            tidy_note = Some(format!("saves: an interrupted save import's folders were left as they are ({}): {}", e.code, e.detail));
        }
    }
    let saves_target = saveguard::check_target(&saves_layout, &saves_root).map_err(sv)?;
    // 0b. Save import: a benchmark copy whose saves folder holds no save never reaches the
    //     world (every pack-run arm plays a scene in it), so refuse before any launch.
    //     Runner data folders keep their own behaviour.
    if saveguard::saves_file_count(&saves_target).map_err(sv)? == 0 {
        if same_path(&saves_root, &saves_layout.pinned_root) {
            return refuse(mbench_sweep::codes::COPY_NO_SAVE, mbench_detect::savepaths::COPY_NO_SAVE_TEXT);
        }
        // F5: a runner's own data folder: mbench never imports into it, so the user starts that launcher once.
        return refuse(mbench_sweep::codes::RUNNER_NO_SAVE, RUNNER_NO_SAVE_TEXT);
    }
    // 1. --probe through the one CLI map (PV14-5).
    let probe = match &args.probe {
        Some(s) => ProbeMode::On { step: probe_step_from_cli(s).map_err(|e| RunErr::new(e.code.as_str(), e.detail))? },
        None => ProbeMode::Off,
    };
    // 2. E3-1 / PV14-9: refuse elevated (the sweep's check, unchanged).
    #[cfg(test)]
    let fixed_principal = inputs.elevated.map(FixedPrincipal);
    #[cfg(test)]
    let principal: &dyn spawn::Principal = match &fixed_principal {
        Some(p) => p,
        None => &ProcessToken,
    };
    #[cfg(not(test))]
    let principal: &dyn spawn::Principal = &ProcessToken;
    spawn::elevation_check(principal).map_err(|e| RunErr::new(e.code, e.detail.clone()))?;
    // 2b. SECST-9: the saves lock; a snapshot an interrupted run left is
    //     restored now, before anything else touches the test copy.
    let mut saves = saveguard::Session::open(saves_target, &saves_layout).map_err(sv)?;
    let mut saves_notes: Vec<String> = saves.recovered.iter().map(|r| format!("saves: leftover from an interrupted run: {}", r.human())).collect();
    if saves.stage_leftovers > 0 {
        saves_notes.push(format!("saves: {} unfinished snapshot folder(s) reported, never used", saves.stage_leftovers));
    }
    saves_notes.extend(tidy_note);
    // 2c. S-OPTI (O2): a preset edit of the copy's OptiScaler.ini an interrupted run left is
    //     restored now, before the arm gate (which judges the user's bytes); when it cannot be,
    //     the run refuses (never a run or an edit on top of it). A runtime run without the
    //     benchmark copy has no copy to look at.
    if !runner_only {
        if let Some(la) = inputs.env.host.local_appdata.as_deref() {
            match mbench_sweep::optipreset::restore_for(&inputs.root, la) {
                Ok(mbench_sweep::optipreset::Restored::Done { .. }) => saves_notes.push("OptiScaler.ini: a preset edit an interrupted run left was restored".to_string()),
                Ok(mbench_sweep::optipreset::Restored::Nothing) => {}
                Err(e) => return refuse(codes::OPTI_PRESET_PENDING, e.detail),
            }
            // F3: an earlier run's restore found the game had changed the file (that run did not take the note).
            if mbench_sweep::optipreset::take_game_changed_for(&inputs.root, la) {
                saves_notes.push(format!("OptiScaler.ini: an earlier run: {}", mbench_sweep::optipreset::GAME_CHANGED_TEXT));
            }
        }
    }
    // 3. SECV1-15: the launch-count and wall-time budget.
    if args.max_launches == 0 {
        return refuse(codes::LAUNCH_BUDGET_REACHED, "the launch budget is 0");
    }
    if !(1..=600).contains(&args.max_wall_minutes) {
        return refuse(codes::BAD_ARGS, "--max-wall-minutes must be 1..=600");
    }
    // 3b. v0.2: hold the system and the display awake for the whole run (the first live
    //     run died when the screen went to sleep), and read window sizes per-monitor DPI aware.
    let awake = mbench_sweep::awake::KeepAwake::hold();
    let dpi_aware = mbench_sweep::gamewin::make_dpi_aware();
    // 4. The arm gate for arm `director` (PV14-8: wants CLEAN; no Director
    //    file is copied yet). Runner-only (no benchmark copy) skips the test-copy
    //    package gate: its pin/hash, mods and elevation checks stay (Rust + tool).
    let mut report: Option<state::Report> = None;
    let mut trust_tier: Option<&'static str> = None;
    let mut launch_facts: Option<&'static str> = None;
    // S-GENERIC (G4): the recorded engine exe (file name) and the compiled
    // generic block of a consented v2 record; `None` on every other path.
    let mut generic: Option<(String, String)> = None;
    // S-GENERIC v2 (R5): the engine family stem of the consented record (`larp` on every other path).
    let mut generic_stem: String = mbench_runtime::compat::GENERIC_STEM.to_string();
    let root = if runner_only {
        inputs.root.clone()
    } else {
        let root = state::check_package(&inputs.root).map_err(|e| RunErr::new(codes::PACKAGE, e.code()))?;
        #[cfg(test)]
        let seam_report = inputs.seam.as_ref().map(|s| state::state_with_gate(&root, &inputs.env, &Pin::VICEHOOK, None, Arm::Director, &s.pins, &s.digest));
        #[cfg(not(test))]
        let seam_report: Option<state::Report> = None;
        let r = match seam_report {
            Some(r) => r,
            None => state::state_with_embedded_gate(&root, &inputs.env, &Pin::VICEHOOK, None, Arm::Director),
        };
        if r.arm_gate.result != GateResult::Proceed {
            let clause = r.arm_gate.failed_clause.unwrap_or("?");
            if clause == "pins" {
                return refuse(codes::PINS_EMPTY, "the compiled-in pins are empty");
            }
            // S-TESTER rule 7: path B's own codes (record missing, changed,
            // consent missing, build differs, untrusted record).
            if let Some(code) = r.arm_gate.record_codes.first().and_then(|c| record_refusal_code(c)) {
                let n = r.arm_gate.record_diff.len();
                return refuse(code, if n > 0 { format!("{n} differences from the recorded runtime") } else { code.to_string() });
            }
            return refuse(codes::ARM_GATE_REFUSED, format!("failed clause {clause}"));
        }
        // S-GENERIC: a PROCEED always carries launch facts; anything else fails closed.
        if !matches!(r.arm_gate.launch_facts, Some("profiled") | Some("inferred")) {
            return refuse(codes::GENERIC_BLOCK_INVALID, "the arm gate reported no launch facts");
        }
        // S-TESTER rule 9: the tier comes from the gate output only.
        trust_tier = match r.arm_gate.trust_tier {
            Some(mbench_vicehook::record::TrustTier::Recorded) => Some("recorded"),
            Some(mbench_vicehook::record::TrustTier::Pinned) => Some("pinned"),
            _ => None,
        };
        launch_facts = r.arm_gate.launch_facts;
        if launch_facts == Some("inferred") {
            // Rule 1: never with a selected runtime (--runtime / runner mode).
            if rt.is_some() {
                return refuse(codes::GENERIC_BLOCK_MISMATCH, "a runtime with inferred launch settings never runs with --runtime");
            }
            match (r.arm_gate.engine_exe.clone(), r.arm_gate.generic_block_json.clone(), r.arm_gate.engine_stem.clone()) {
                (Some(exe), Some(block), Some(stem)) if mbench_runtime::compat::generic_exe_name_ok(&exe) && family_matches(&stem, &exe) => {
                    generic = Some((exe, block));
                    generic_stem = stem;
                }
                _ => return refuse(codes::GENERIC_BLOCK_INVALID, "the inferred launch settings are not usable"),
            }
        }
        report = Some(r);
        root
    };
    // 4b. sgv2d A2: the staged Director must be the build this mbench pins. Read-only and
    //     before anything is written: another build would only be refused by the launch tool
    //     after it was copied (its post-copy gate then reports a bin-baseline reason).
    #[cfg(test)]
    let director_ok = inputs.director_pinned.unwrap_or_else(|| inputs.env.host.local_appdata.as_deref().is_some_and(staged_director_pinned));
    #[cfg(not(test))]
    let director_ok = inputs.env.host.local_appdata.as_deref().is_some_and(staged_director_pinned);
    if !director_ok {
        return refuse(codes::TOOLS_OUT_OF_DATE, "lbench-director.asi in your mbench data folder is not the build this mbench version uses; add the tools again (mbench setup install), then start again");
    }
    // 5. Compile with the step's probe mode, then the Director policy.
    let m = manifest::builtin();
    let files = fsio::load_dir(&args.pack).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?;
    let quick_files = |f: fsio::PackFiles| -> Res<fsio::PackFiles> { if args.profile.quick { mbench_pack::quick::apply(&f).map_err(|e| RunErr::new(e.code.as_str(), e.detail)) } else { Ok(f) } };
    let files = quick_files(files)?;
    let fx = if args.fx { FxMode::On } else { FxMode::Off };
    let spawn_mode = if args.spawn { SpawnMode::On } else { SpawnMode::Off };
    let (c, session_parts) = if args.session.is_empty() {
        (compile_modes(&files, m, vocab::builtin(), &probe, fx, spawn_mode).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?, Vec::new())
    } else {
        // T5: every pack under the same probe step; the host fx mode belongs to the last pack.
        // OL1: `--spawn` also reaches an earlier pack that has a vehicle spawn (the drive
        // before combat); every other earlier pack compiles without it. The chain then
        // decides what may share the launch.
        let dirs: Vec<&PathBuf> = std::iter::once(&args.pack).chain(args.session.iter()).collect();
        let mut compiled = Vec::new();
        for (i, d) in dirs.iter().enumerate() {
            let last = i + 1 == dirs.len();
            let f = if i == 0 { files.clone() } else { quick_files(fsio::load_dir(d).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?)? };
            let one = |sm: SpawnMode| compile_modes(&f, m, vocab::builtin(), &probe, if last { fx } else { FxMode::Off }, sm);
            let c = if last {
                one(spawn_mode)
            } else {
                match one(SpawnMode::Off) {
                    Err(e) if e.code == mbench_pack::Code::SpawnNotEnabled && args.spawn => one(SpawnMode::On),
                    r => r,
                }
            };
            // OL2: a part that does not compile for the shared launch is a chain refusal
            // (SESSION_CHAIN, before anything is written), so the launcher falls back to
            // one launch per part, where each part compiles under its own step. A missing
            // `--fx` / `--spawn` stays its own code (the command line asked for too little).
            compiled.push(c.map_err(|e| match e.code {
                mbench_pack::Code::FxNotEnabled | mbench_pack::Code::SpawnNotEnabled => RunErr::new(e.code.as_str(), e.detail),
                _ => session_refusal(&format!("{} does not compile for one launch: {}: {}", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e.code.as_str(), e.detail)),
            })?);
        }
        let ch = mbench_pack::session::chain(compiled, m).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?;
        (ch.compiled, ch.parts)
    };
    let profile = resolve_profile(&args.profile, c.preset.as_deref())?;
    let preset_id = profile.preset_id();
    // OL2: the Director policy and call set of a chained plan; a refusal there is a chain
    // refusal too (SESSION_CHAIN, still before any nonce, event, plan write or spawn).
    let chained = !session_parts.is_empty();
    director_policy(m, &c.records).map_err(|e| if chained { session_refusal(&format!("the chained plan breaks the plugin's rules: {}: {}", e.code, e.detail)) } else { e })?;
    director_call_set_ok(m, &c.records, c.probe_step).map_err(|e| if chained { session_refusal(&format!("the chained plan needs a plugin call outside its step: {}: {}", e.code, e.detail)) } else { e })?;
    log.info("preflight", "PACK_COMPILED", runlog::attrs([("pack_id", json!(c.pack_id)), ("scenes", json!(c.scenes.len())), ("records", json!(c.records.len())), ("console", json!(profile.console.as_str())), ("preset", json!(preset_id)), ("presentmon", json!(args.presentmon)), ("fx", json!(args.fx))]));
    // 5b. V1-8 MO-2 (SECMO-12): PresentMon readiness in preflight, before the
    //     arm event, the plan or any spawn; a code only on failure.
    let pm_env = if args.presentmon { Some(pm_preflight(inputs)?) } else { None };
    // 5c. SECST-9: hash and snapshot the saves folder and settings.ini. From
    //     here every exit path restores them (explicitly below, else on drop).
    saves.snapshot().map_err(sv)?;
    log.info("preflight", "SAVES_SNAPSHOT", runlog::Attrs::new());
    // 5d. S-GENERIC (G5): the real-data watch of an inferred run (before launch).
    let mut watch = match &generic {
        Some((exe, block)) => Some(RealWatch::open(&inputs.env.host, &saves_layout, &root, exe, &generic_stem, block, !args.profile.my_settings)?),
        None => None,
    };
    if let Some(w) = &watch {
        log.info("preflight", "GENERIC_WATCH", runlog::attrs([("roots", json!(w.roots.len())), ("entries", json!(w.before.entries.len())), ("copy_entries", json!(w.copy_before.entries.len())), ("run_id", json!(w.run_id))]));
    }
    // 6. The nonce (OS CSPRNG).
    inputs.counters.nonces.fetch_add(1, Ordering::SeqCst);
    let n = nonce::new_nonce().map_err(|e| RunErr::new(e.code.as_str(), e.detail))?;
    // 7. V4-6: the offline-config check over the launch's env names.
    let base = director_log::tool_base_env();
    let mut names = base.clone();
    names.extend(offline::DIRECTOR_ENV.iter().map(|s| s.to_string()));
    // S-GENERIC (G4): an inferred copy is checked against its own runtime profile id (`generic-larp`,
    // the larp profile's facts); a missing profile refuses (never the default).
    let off_profile = match &generic {
        Some(_) => mbench_runtime::runtime_profile_for(mbench_runtime::compat::GENERIC_PROFILE_ID).ok_or_else(|| RunErr::new(codes::GENERIC_BLOCK_INVALID, "the generic runtime profile is missing"))?,
        None => director_log::launch_profile(),
    };
    let off = offline::offline_config_check(&offline::OfflineInputs { env_names: &names, v11_allowlist: &[], tool_base_env: &base, profile: off_profile, package_root: &root })
        .map_err(|e| RunErr::new(e.code.as_str(), e.detail))?;
    // 8. The arm event, held for the whole launch (SECV1-5, V4-2).
    let mut held = Held::default();
    if args.knob != Some(DormantKnob::OmitEvent) {
        inputs.counters.events.fetch_add(1, Ordering::SeqCst);
        held.event = Some(arm::create_arm_event(&n).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?);
    }
    // 9. Encode (PastExpiry changes only the issue time).
    let mut issued = now_ms();
    if args.knob == Some(DormantKnob::PastExpiry) {
        issued = issued.saturating_sub(c.worst_run_ms + plan::EXPIRY_MARGIN_MS + 60_000);
    }
    // S-GENERIC v2: a renamed engine family's plan carries its stem (the Director's image prefix); larp plans are unchanged.
    let plan_stem = generic.as_ref().map(|_| generic_stem.as_str());
    let enc = plan::encode_for(&c, m, &EncodeParams { nonce: n, issued_at_ms: issued, offline_asserted: off.offline_asserted == 1 }, plan_stem).map_err(|e| RunErr::new(e.code.as_str(), e.detail))?;
    // 10. The temp plan (PV14-1): protected staging, never under the root.
    let la = inputs.env.host.local_appdata.clone().ok_or_else(|| RunErr::new(codes::OUT, "LOCALAPPDATA is unknown"))?;
    let roots = mbench_detect::guard::protected_roots(&inputs.env.host, Some(&root));
    let plan_dir = mbench_detect::config::store_dir(&la).join("director").join("plan");
    let plan_dir = out::ensure_director_plan_dir(&plan_dir, &roots, &inputs.env.host).map_err(|e| RunErr::new(codes::OUT, format!("{e:?}")))?;
    let mut st = match out::create_staging_protected(&plan_dir, &roots) {
        Ok(s) => s,
        Err(OutErr::StagingLeftover(name)) => return refuse(codes::PLAN_TEMP_LEFTOVER, format!("a leftover {name} in %LOCALAPPDATA%\\mbench\\director\\plan; remove it by hand")),
        Err(e) => return refuse(codes::OUT, format!("{e:?}")),
    };
    if let Err(e) = st.write("plan.lbplan", &enc.bytes) {
        let _ = st.discard();
        return refuse(codes::OUT, format!("{e:?}"));
    }
    let plan_path = st.staging_dir().join("plan.lbplan");
    let mut temp_plan = TempPlan { staging: Some(st), gone: false };
    let sha = manifest::hex(&enc.sha256);
    log.info("plan", "PLAN_STAGED", runlog::attrs([("plan_sha12", json!(sha.get(..12)))]));
    // 10b. Clean profile: provide the default game input script when `<runs_root>\input\menu.txt`
    //      is missing (never overwrites an existing, possibly user-edited, file).
    let _ = ensure_input_script(&inputs.runs_root)?;
    // 11. The tool command (PV14-9: the sweep's resolver and spawner; P1-5:
    // one builder, -ExecutionPolicy Bypass only for the app's own tool script).
    let tool = mbench_sweep::paths::tool_cmd(&inputs.app_root, &inputs.tool_script).map_err(|e| RunErr::new(e.code, e.detail))?;
    let soak = soak_minutes(&c);
    let launch_ms = now_ms();
    let tz_offset_min = local_offset_min();
    let mut targs: Vec<String> = vec![
        "-Name".into(),
        format!("director-{launch_ms}"),
        "-SoakMinutes".into(),
        soak.to_string(),
        "-MaxWaitWorldMinutes".into(),
        world_wait_minutes(args.max_wall_minutes).to_string(),
        "-ViceHook".into(),
        mbench_detect::config::store_dir(&la).join("vicehook").join("out").join("ViceHook.dll").to_string_lossy().into_owned(),
        "-Director".into(),
        mbench_detect::config::store_dir(&la).join("director").join("out").join(state::DIRECTOR_ASI).to_string_lossy().into_owned(),
        "-Plan".into(),
        plan_path.to_string_lossy().into_owned(),
        "-PlanNonce".into(),
        nonce::nonce_hex(&n),
        "-PlanSha256".into(),
        sha.clone(),
    ];
    if args.knob == Some(DormantKnob::OmitEnvNonce) {
        targs.push("-OmitEnvNonce".into());
    }
    // P0: the validated launch block of the selected profile (default: larpcity direct block).
    let launch_json = {
        let profiles = mbench_runtime::compat::launcher_profiles();
        let prof = match &rt {
            Some(r) => profiles.iter().find(|p| p.id == r.info.id),
            None => profiles.iter().find(|p| p.id == "larpcity"),
        };
        // S-GENERIC (G4): an inferred copy passes the block built from its consented record, the
        // same way a profiled runtime's block is passed; never a fallback block.
        match &generic {
            Some((_, block)) => Some(block.clone()),
            None => prof.and_then(mbench_runtime::compat::launch_profile_json),
        }
    };
    if let Some(j) = launch_json {
        targs.push("-LaunchProfileJson".into());
        targs.push(j);
    }
    // T3: the selected runtime; run-test.ps1 checks the exe hash again against the same pin list.
    if let Some(r) = &rt {
        targs.push("-Runtime".into());
        targs.push(r.info.exe.to_string_lossy().into_owned());
        if r.allow_unpinned {
            targs.push("-AllowUnpinned".into());
        }
        // The runtime's staged files are checked by hash in the tool: the Director must be this pinned build.
        if let Some(d) = mbench_vicehook::pin::DIRECTOR_ASI_SHA256 {
            targs.push("-DirectorPin".into());
            targs.push(manifest::hex(&d));
        }
        log.info("preflight", "RUNTIME_SELECTED", runlog::attrs([("runtime", json!(r.info.id)), ("exe_sha12", json!(r.sha256.get(..12))), ("pinned", json!(matches!(r.pin, mbench_runtime::exe_pins::ExeVerdict::Pinned { .. }))), ("allow_unpinned", json!(r.allow_unpinned))]));
    }
    // a2: the configured play install is also refused inside the launch tool for --runtime.
    if let Some(p) = &inputs.saves.play_install {
        targs.push("-PlayInstall".into());
        targs.push(p.to_string_lossy().into_owned());
    }
    // Phase 1: the pack's preset (a closed id; run-test.ps1 applies it to the
    // test copy's settings.ini and restores it on every exit path).
    // v0.2: the profile always applies (default Series X at 2560x1440), never the tool's own console default.
    targs.push("-ConsoleProfile".into());
    targs.push(profile.console.as_str().into());
    // M2: "My settings" never passes -Preset, so run-test.ps1 applies nothing (and
    // makes no preset backup); the save and settings.ini snapshot (SECST-9) stays.
    if !args.profile.my_settings {
        targs.push("-Preset".into());
        targs.push(preset_id.clone());
    }
    let wall = inputs.minute * args.max_wall_minutes;
    let poll = inputs.poll.min(Duration::from_secs(1));
    let title_for_plan = report.as_ref().and_then(|r| r.title_path.clone()).or_else(|| runner_game.clone());
    let rt_plan = rt.as_ref().map(|r| mbench_detect::runtimes::launch_plan(&r.info, title_for_plan.as_deref().unwrap_or(Path::new("")), profile.console.as_str()));
    // S2b: the process / image target for PresentMon and the display sampler. A
    // normal run targets the test copy's `larp.exe` under the copy root (as
    // before); a runner targets its own exe under its own folder, and the
    // title exe path (a child title exe, if any) may be allowed as one exact
    // image path, never its folder.
    let (target_root, target_names): (PathBuf, Vec<String>) = match &rt {
        Some(r) => (
            r.info.exe.parent().map(Path::to_path_buf).unwrap_or_else(|| root.clone()),
            r.info.exe.file_name().map(|n| vec![n.to_string_lossy().into_owned()]).unwrap_or_default(),
        ),
        None => (root.clone(), game_names(generic.as_ref().map(|g| g.0.as_str()))),
    };
    let exact_images: Vec<PathBuf> = if rt.is_some() { title_for_plan.clone().into_iter().collect() } else { Vec::new() };
    let display_target = spawn::GameTarget { root: target_root.clone(), exe_names: target_names.clone(), exact_images: exact_images.clone() };
    let mods = rt_plan.as_ref().map(|p| p.mods_dir.clone()).unwrap_or_else(|| root.join("mods"));
    let (vh_log, dir_log) = (mods.join("ViceHook.log"), mods.join(state::DIRECTOR_LOG));
    let (mut vh_pos, mut dir_pos) = (0u64, 0u64);
    let (mut vh_bytes, mut dir_bytes) = (Vec::new(), Vec::new());
    let (mut vh_over, mut dir_over) = (false, false);
    let mut codes_seen: Vec<&'static str> = Vec::new();
    // 12. One tool run on a worker thread (PV14-9); the main thread polls.
    log.info("launch", "TOOL_SPAWN", runlog::attrs([("soak_min", json!(soak)), ("wall_min", json!(args.max_wall_minutes)), ("scenes", json!(c.scenes.len()))]));
    let mut stages = StageWatch { len: 0, last: None };
    inputs.counters.spawns.fetch_add(1, Ordering::SeqCst);
    // F5: a console run (no `--overlay` from the launcher) writes the overlay timeline log itself.
    let mut live = inputs.progress.then(|| {
        let l = crate::progress::Live::new((1, 1), Some(c.scenes.len() as u32), crate::progress::stderr_is_tty(), true);
        match (&inputs.state_dir, args.profile.overlay) {
            (Some(d), None) => l.with_timeline(d),
            _ => l,
        }
    });
    // MO-2: capture from world + 30 s (= go) for the worst case remaining,
    // at most pmcap::MAX_SECONDS (FIX2: 3600 s, a pack run of up to 60 min).
    // HUD feed: only when the launcher's HUD is on (`--overlay true`); the pm
    // out dir is where this process's capture writes its CSV.
    let hud_pm_out = pm_env.as_ref().and_then(|pm| mbench_presentmon::cmd::default_out_dir(&pm.host));
    // With the HUD on, the feed registers the overlay queue a stdout-mode capture copies its rows into.
    let mut hud = crate::hudfeed::wanted(inputs.progress, args.profile.overlay, crate::hudfeed::stderr_is_pipe()).then(|| crate::hudfeed::Feed::new(None, None).with_tap());
    let mut hud_find_at = 0u64;
    let pm_watch = pm_env.map(|pm| pmcap::WatchInput {
        test_root: root.clone(),
        target_root: target_root.clone(),
        exe_names: target_names.clone(),
        exact_images: exact_images.clone(),
        settle: Duration::from_secs(u64::from(pmcap::SETTLE_S)),
        poll: pmcap::PM_POLL,
        seconds: pm_seconds(c.worst_run_ms),
        launch: format!("director-{}", now_ms()),
        pm,
        roots: roots.clone(),
        // FIX4: end the capture when the launch tool returns (was: the full worst case).
        stop_at_tool_exit: true,
        windows: mbench_sweep::gamewin::facts_of,
    });
    // Phase 1: fingerprints read before the launch (the run may autosave).
    let fp_exe = match &generic {
        Some((exe, _)) => crate::fingerprint::exe_sha12_named(&root, exe),
        None => crate::fingerprint::exe_sha12(&root),
    };
    let fp_save = crate::fingerprint::save_state(&root);
    let fp_bucket = fp_save.bucket;
    // M2: the player's own settings, read-only, before the launch.
    let my_settings = args.profile.my_settings.then(|| crate::fingerprint::my_settings(&root));
    // W2: tutorial prerequisite: a plain warning, never a block (the launcher
    // refuses a NotDone save before a run starts; R31).
    if let Some(msg) = crate::fingerprint::tutorial_message(fp_save.tutorial) {
        eprintln!("mbench: {msg}");
        log.info("preflight", "TUTORIAL_WARN", runlog::attrs([("message", json!(msg))]));
    }
    let stop = AtomicBool::new(false);
    // L2: the graceful stop. A stale request is dropped first; the loop below
    // polls the file and ends the tool after the running scene.
    let cancel = AtomicBool::new(false);
    let mut stopper = crate::stop::Stop::new();
    if let Some(d) = &inputs.state_dir {
        mbench_detect::out::drop_state_file(d, mbench_detect::out::STOP_FILE);
    }
    // R24 S5: the 1 Hz PDH sampler (host side) records only while a benchmark window is open.
    let pdh = mbench_presentmon::pdh::Sampler::start();
    // DM-1: game window mode/size/focus at GO and at each window open.
    let mut disp = crate::display_watch::DisplayWatch::new().with_shots(inputs.shooter, c.scenes.iter().map(|s| s.window_s).collect()).with_keeper(crate::display_watch::Keeper::production());
    // e3/e6: the game window's monitor and display device, sampled while the
    // window exists (after the run it is gone).
    let mut game_monitor: Option<isize> = None;
    let mut game_device: Option<String> = None;
    let tool_started = std::time::SystemTime::now();
    // A1: a game process or a new marker game_pid seen while the tool ran: exit 7 is then no pre-launch refusal.
    let game_name_refs: Vec<&str> = target_names.iter().map(String::as_str).collect();
    let mut tool_game = ToolGameSeen::start(&inputs.runs_root);
    let (result, pm_out): (std::thread::Result<Res<Exit>>, Option<pmcap::CaptureOut>) = std::thread::scope(|sc| {
        let h = sc.spawn(|| spawn::run_tool(&tool, &targs, spawn::Limit::cancelled_by(wall, &cancel)).map_err(|e| RunErr::new(e.code, e.detail.clone())));
        let watcher = pm_watch.as_ref().map(|w| sc.spawn(|| pm_watch_body(inputs, w, &stop)));
        loop {
            tool_game.poll(&target_root, &game_name_refs, &inputs.runs_root);
            if held.marker.is_none() {
                held.marker = arm::hold_armed_marker(&n);
                // S-GENERIC (G5): once, when the Director reports armed; a difference stops
                // the game through the existing stop path.
                if held.marker.is_some() {
                    if let Some(w) = watch.as_mut() {
                        if !w.armed_check() && !cancel.load(Ordering::SeqCst) {
                            log.event(Level::Error, "lbench", "measure", None, mbench_sweep::realwatch::GENERIC_DATA_ESCAPED, runlog::Attrs::new());
                            cancel.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
            tail(&vh_log, &mut vh_pos, &mut vh_bytes, director_log::LOG_CAP as usize * 4, &mut vh_over);
            tail(&dir_log, &mut dir_pos, &mut dir_bytes, director_log::LOG_CAP as usize, &mut dir_over);
            if let Some(l) = live.as_mut() {
                l.update(&dir_bytes);
            }
            stages.update(&dir_bytes, log);
            disp.update(&dir_bytes, &display_target, inputs.display);
            if game_monitor.is_none() {
                if let Some(pid) = disp.game_pid() {
                    if let Some((m, dev)) = mbench_sweep::gamewin::game_monitor_facts(pid) {
                        game_monitor = Some(m);
                        game_device = dev;
                    }
                }
            }
            pdh.set_measuring(measuring_now(&dir_bytes));
            if let Some(f) = hud.as_mut() {
                let now = now_ms();
                // Find the capture file and the game log (both appear after the launch), every 2 s.
                if (!f.has_csv() || !f.has_log()) && now >= hud_find_at {
                    hud_find_at = now + 2_000;
                    if let Some(p) = hud_pm_out.as_deref().and_then(|d| mbench_presentmon::live::staging_csv(d, std::process::id())) {
                        f.set_csv(&p);
                    }
                    if let Some(d) = find_run_dir(&inputs.runs_root, launch_ms) {
                        f.set_log(&d.join("logs").join("play.log"));
                    }
                }
                crate::hudfeed::pump(Some(f), now);
            }
            if let Some(d) = &inputs.state_dir {
                let requested = mbench_detect::fsread::exists_nofollow(&d.join(mbench_detect::out::STOP_FILE));
                if (requested || stopper.requested()) && !cancel.load(Ordering::SeqCst) {
                    let snap = crate::progress::Snap::parse(&String::from_utf8_lossy(&dir_bytes));
                    let seen = crate::stop::Seen { scene_running: snap.scene_running(), scenes_done: snap.scenes_done(), finished: snap.stage.finished() };
                    let was = stopper.requested();
                    let end_now = stopper.observe(requested, seen);
                    if !was && stopper.requested() {
                        log.info("stop", "STOP_REQUESTED", runlog::Attrs::new());
                    }
                    if end_now {
                        log.info("stop", "STOP_TEARDOWN", runlog::attrs([("scenes_done", json!(seen.scenes_done))]));
                        cancel.store(true, Ordering::SeqCst);
                    }
                }
            }
            let ev = hook_events(&vh_bytes);
            if ev.iter().any(|l| l.contains("faulted")) {
                // SECV14-7: close the arm event at once (the marker stays).
                held.event = None;
                if !codes_seen.contains(&codes::FAULT_SEEN) {
                    log.event(Level::Error, "vicehook", "measure", None, codes::FAULT_SEEN, runlog::Attrs::new());
                    codes_seen.push(codes::FAULT_SEEN);
                }
            }
            if ev.iter().any(|l| l.contains("plugins unloaded")) && !codes_seen.contains(&codes::PLUGINS_UNLOADED) {
                log.event(Level::Error, "vicehook", "measure", None, codes::PLUGINS_UNLOADED, runlog::Attrs::new());
                codes_seen.push(codes::PLUGINS_UNLOADED);
            }
            if h.is_finished() {
                break;
            }
            std::thread::sleep(poll);
        }
        // SECMO-12 ending order: run_tool returns, then the stop flag, then the join
        // (the capture is bounded by its own seconds + slack). FIX4: the stop
        // flag also ends a running capture: the watcher stops its own ETW
        // session, PresentMon closes the CSV and exits; the process is never
        // terminated for this.
        let r = h.join();
        stop.store(true, Ordering::SeqCst);
        let out = watcher.map(|w| {
            w.join().unwrap_or_else(|_| {
                let mut o = pmcap::CaptureOut::not_captured();
                o.diag = Some(mbench_presentmon::capture::CaptureDiag { reason: "WATCHER_PANIC".into(), ..Default::default() });
                o
            })
        });
        (r, out)
    });
    let pdh_doc = pdh.finish();
    log.info("ending", "TOOL_RETURNED", runlog::Attrs::new());
    if cancel.load(Ordering::SeqCst) {
        stopper.torn_down();
    }
    if let Some(d) = &inputs.state_dir {
        mbench_detect::out::drop_state_file(d, mbench_detect::out::STOP_FILE);
    }
    let pm_left = pm_out.is_some() && pm_sessions_left(inputs);
    // S-GENERIC (G5, P2): the after-exit fingerprint (before any restore) and the copy proof.
    // Defect A (g9): the tool refused before the game process was ever created (its own exit code):
    // only the unchanged-roots check applies; no copy proof is asked and the copy is not blocked.
    // A1: only when no game process and no new marker game_pid was ever seen during the tool's life.
    tool_game.marker(&inputs.runs_root);
    let refused_pre = matches!(&result, Ok(Ok(e)) if refused_before_launch(e)) && !tool_game.seen;
    if tool_game.seen && matches!(&result, Ok(Ok(e)) if refused_before_launch(e)) {
        log.info("ending", "EXIT7_GAME_SEEN", runlog::attrs([("refused_before_launch", json!(false))]));
    }
    let generic_codes: Vec<&'static str> = match watch.as_mut() {
        Some(w) if refused_pre => w.finish_not_launched(),
        Some(w) => w.finish(),
        None => Vec::new(),
    };
    // HUD round 1: the benchmark copy's settings.ini as the run left it (read before the restore).
    let settings_after = mbench_detect::gamesettings::read_raw(&saves_root);
    // 12b. SECST-9: the saves and settings.ini back byte for byte once the
    //      tool (and its game) are gone, re-verified, before pack-run.json.
    let saves_restored = match saves.restore() {
        Ok(r) => {
            saves_notes.push(r.human());
            log.info("ending", "SAVES_RESTORED", runlog::Attrs::new());
            true
        }
        Err(e) => {
            log.event(Level::Error, "lbench", "ending", None, "SAVES_NOT_RESTORED", runlog::attrs([("code", json!(e.code))]));
            // Item 3: the detail may name a folder; placeholders keep the whole output printable.
            saves_notes.push(saves_not_restored_note(e.code, &e.detail, &inputs.env.host));
            false
        }
    };
    // 12c. S-OPTI (O2): the copy's OptiScaler.ini back from a preset backup the tool left (the
    //      tool restores after its game is gone; this covers a tool that was ended first). When it
    //      cannot be restored now, the backup stays for `mbench recover` and the next run.
    let mut opti_game_changed = false;
    if !runner_only {
        if let Some(la) = inputs.env.host.local_appdata.as_deref() {
            match mbench_sweep::optipreset::restore_for(&inputs.root, la) {
                Ok(mbench_sweep::optipreset::Restored::Done { .. }) => saves_notes.push("OptiScaler.ini: the preset edit was restored after the run".to_string()),
                Ok(mbench_sweep::optipreset::Restored::Nothing) => {}
                Err(e) => {
                    log.event(Level::Error, "lbench", "ending", None, "OPTI_PRESET_NOT_RESTORED", runlog::attrs([("code", json!(e.code))]));
                    saves_notes.push(format!("OptiScaler.ini: the preset edit is not restored yet ({}); press Recover", e.code));
                }
            }
            // F3: this run's restore (the tool's or the one above) found the game had changed the file.
            if mbench_sweep::optipreset::take_game_changed_for(&inputs.root, la) {
                opti_game_changed = true;
                saves_notes.push(format!("OptiScaler.ini: {}", mbench_sweep::optipreset::GAME_CHANGED_TEXT));
            }
        }
    }
    // 13. Ending, in the fixed order (PV14-9).
    tail(&vh_log, &mut vh_pos, &mut vh_bytes, director_log::LOG_CAP as usize * 4, &mut vh_over);
    tail(&dir_log, &mut dir_pos, &mut dir_bytes, director_log::LOG_CAP as usize, &mut dir_over);
    stages.update(&dir_bytes, log);
    if let Some(l) = live.as_mut() {
        l.finish(&dir_bytes);
    }
    let marker_held = held.marker.is_some();
    drop(held);
    let plan_gone = temp_plan.finish();
    drop(temp_plan);
    let mut codes_out: Vec<&'static str> = Vec::new();
    let tool_exit = match result {
        Ok(Ok(Exit { timed_out: true, .. })) => {
            log.event(Level::Error, "lbench", "ending", None, codes::LAUNCH_BUDGET_REACHED, runlog::Attrs::new());
            codes_out.push(codes::LAUNCH_BUDGET_REACHED);
            None
        }
        Ok(Ok(Exit { cancelled: true, .. })) => {
            log.info("ending", "RUN_STOPPED", runlog::Attrs::new());
            codes_out.push(codes::RUN_STOPPED);
            None
        }
        Ok(Ok(Exit { code: Some(0), .. })) => Some(0),
        Ok(Ok(Exit { code, .. })) => {
            let tail = tool_error_tail(inputs, tool_started);
            log.event(Level::Error, "lbench", "ending", None, codes::TOOL_EXIT, runlog::attrs([("exit_code", json!(code)), ("tool_error", json!(tail))]));
            codes_out.push(codes::TOOL_EXIT);
            code
        }
        Ok(Err(_)) | Err(_) => {
            log.event(Level::Fatal, "lbench", "ending", None, codes::TOOL_FAILED, runlog::Attrs::new());
            codes_out.push(codes::TOOL_FAILED);
            None
        }
    };
    if !plan_gone {
        codes_out.push(codes::PLAN_TEMP_LEFTOVER);
    }
    // uiwire item 3a: a tool refusal the tool's error file names, and the go-focus
    // stop the tool's summary.json gives as its stop reason, become run codes.
    if refused_pre {
        let (c, sentence) = pre_launch_refusal(inputs.env.host.local_appdata.as_deref(), tool_started, &inputs.env.host);
        log.event(Level::Error, "lbench", "ending", None, c, runlog::attrs([("refused_before_launch", json!(true))]));
        saves_notes.push(format!("The launch tool refused before the game started: {c}: {sentence} Nothing was started; the copy is not blocked."));
        codes_out.push(c);
    } else if tool_exit.is_some_and(|c| c != 0) {
        if let Some(c) = tool_error_tail(inputs, tool_started).as_deref().and_then(tool_refusal_code) {
            codes_out.push(c);
        }
    }
    if let Some(c) = find_run_dir(&inputs.runs_root, launch_ms).and_then(|d| summary_stop_code(&d)) {
        codes_out.push(c);
    }
    codes_out.extend(codes_seen);
    // S-GENERIC (G5): escaped data or no proof: INVALID, and the copy is blocked (create-new file
    // in the protected record folder; record.json is never written).
    if let Some(reason) = generic_codes.first() {
        codes_out.extend(generic_codes.iter().copied());
        let blocked = write_blocked(&root, inputs.env.host.local_appdata.as_deref(), reason, &launch_ms.to_string(), &format!("director-{launch_ms}"));
        log.event(Level::Error, "lbench", "ending", None, codes::GENERIC_BLOCKED, runlog::attrs([("reason", json!(reason)), ("blocked_file_written", json!(blocked))]));
        if let Some(w) = watch.as_mut() {
            w.settle(&generic_codes, blocked, &mut saves_notes);
        }
    } else if let Some(w) = watch.as_mut() {
        w.settle(&generic_codes, false, &mut saves_notes);
    }
    let dir_input = if dir_over {
        Err(LogStatus::TooLarge)
    } else if dir_bytes.is_empty() {
        Err(LogStatus::Missing)
    } else {
        Ok(dir_bytes)
    };
    // HUD round 1: render config from the settings.ini read after the run plus play.log fragments.
    let render_play = find_run_dir(&inputs.runs_root, launch_ms).and_then(|d| mbench_detect::fsread::read_capped(&d.join("logs").join("play.log"), 64 * 1024 * 1024).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
    let render_cfg = mbench_score::render::detect(settings_after.as_deref(), render_play.as_deref());
    // Phase 1: preset id, game exe hash (first 12) and save completion bucket (read-only, test copy).
    let rec = mbench_score::record::PackRunRecord::new(&c.pack_id, &manifest::hex(&c.pack_sha256), launch_ms, tz_offset_min).with_fingerprint((!args.profile.my_settings).then_some(preset_id.as_str()), fp_exe.as_deref(), fp_bucket).with_profile(c.scenes.iter().filter(|s| s.unscored).map(|s| s.position as u32).collect(), profile.console.as_str(), &format!("{}x{}", profile.resolution.size().0, profile.resolution.size().1)).with_stress(
        c.scenes.iter().filter(|s| s.class == "stress").map(|s| s.position as u32).collect(),
        c.scenes.iter().filter_map(|s| s.route_sha256.as_ref().map(|h| manifest::hex(h))).collect(),
    );
    // HUD card: OptiScaler's own FPS counter (the game log first, the OptiScaler.ini of the runtime that ran as fallback). Warn only.
    let optiscaler_fps = optiscaler_fps_of(&root, rt.as_ref().map(|r| r.info.exe.as_path()), render_play.as_deref());
    let rec = personal_record(rec, my_settings).with_overlay(args.profile.overlay).with_quick(args.profile.quick).with_render_config(render_cfg).with_optiscaler_fps(optiscaler_fps).with_hardware(hardware_now(inputs));
    let mut analysis = director_log::analyze(dir_input, Ok(hook_events(&vh_bytes)), HostFacts { marker_held });
    // A-3: a crash entry of the game's own crashes.log inside the run window (read-only, capped; no dump files).
    let crash_facts = mbench_score::crashlog::scan_test_copy_facts_for(&root, launch_ms, now_ms(), &generic_stem);
    if crash_facts.is_some() {
        codes_out.push(mbench_score::crashlog::GAME_CRASHED);
    }
    // g9c: a game that died in a graphics driver before the scene armed, with no plugin frame on
    // the crash stack, gets one headline code (first) and sentence; every other code is kept.
    let before_start = crash_facts.as_ref().and_then(|f| {
        let (not_started, exit_code) = find_run_dir(&inputs.runs_root, launch_ms).and_then(|d| summary_go_facts(&d))?;
        let armed = !not_started || analysis.director.as_ref().is_some_and(|d| d.armed > 0 || d.scenes_done > 0);
        let line = mbench_score::crashlog::before_start_headline(f, armed, exit_code)?;
        Some((line, mbench_score::record::CrashBeforeStart { class: f.class?.to_string(), exit_code }))
    });
    if before_start.is_some() {
        codes_out.insert(0, mbench_score::crashlog::GAME_CRASHED_BEFORE_START);
    }
    // g9c + smallfix item 5: GAME_CRASHED_BEFORE_START leads (first code, headline) when its
    // conditions hold; DEVICE_REMOVED_LOADING stays in the codes but is then never the headline.
    let rec = rec.with_game_crash(crash_facts.map(|f| f.code)).with_crash_before_start(before_start.as_ref().map(|b| b.1.clone()));
    let rec = rec.with_saves_restored(saves_restored).with_stopped_early(stopper.stopped_early()).with_build(build_id(rt.as_ref(), Some((&inputs.root, &inputs.env.host)))).with_scene_meta(record_scene_meta(&c.scenes)).with_trust_tier(trust_tier).with_launch_facts(launch_facts);
    // S-GENERIC v2: a renamed family is named in the record (and so in the key); larp records are unchanged.
    let rec = rec.with_engine_family(generic.as_ref().map(|_| generic_stem.as_str()));
    // smallfix item 6: the program the game ran as (a runtime's engine exe, else the recorded
    // engine exe of a generic copy, else larp.exe); allow-listed in `with_engine_exe`.
    let rec = rec.with_engine_exe(exact_images.first().and_then(|p| p.file_name()).and_then(|n| n.to_str()).or(target_names.first().map(String::as_str)));
    // smallfix item 13: `pack-run.json` is written once the final codes are known (below).
    let run_dir = find_run_dir(&inputs.runs_root, launch_ms);
    // DM-1: a window during which the game lost foreground is excluded
    // (FOCUS_LOST); the record (mode, client size, focus; no position) is
    // kept as display.json next to pack-run.json.
    let shots = disp.take_shots();
    let mut display = disp.finish();
    display.dpi_aware = Some(dpi_aware);
    // e6: the refresh rate of the monitor holding the game window (primary fallback).
    display.refresh_hz = mbench_sweep::gamewin::active_refresh_hz_on(game_device.as_deref());
    if !awake.held() {
        codes_out.push(codes::KEEP_AWAKE_FAILED);
    }
    // uiwire item 3b: an administrator window in front of the game is its own advisory code.
    if display.focus_thieves.get(crate::display_watch::ELEVATED_KEY).is_some_and(|n| *n > 0) {
        codes_out.push(codes::FOCUS_BLOCKED_ELEVATED);
    }
    for scene in display.focus_lost_scenes() {
        match analysis.window_exclusions.iter_mut().find(|w| w.scene == scene) {
            Some(w) if !w.codes.contains(&mbench_score::display::FOCUS_LOST) => w.codes.push(mbench_score::display::FOCUS_LOST),
            Some(_) => {}
            None => analysis.window_exclusions.push(director_log::WindowExclusion { scene, codes: vec![mbench_score::display::FOCUS_LOST] }),
        }
        if !codes_out.contains(&mbench_score::display::FOCUS_LOST) {
            codes_out.push(mbench_score::display::FOCUS_LOST);
        }
    }
    // D3: scene-<n>.png into the run folder; the record keeps the count only.
    if let Some(d) = &run_dir {
        let written = shots.iter().filter(|(scene, png)| out::write_new_file_in(d, &format!("scene-{scene}.png"), png).is_ok()).count();
        display.screenshots = (written > 0).then_some(written as u32);
    }
    if let Some(d) = &run_dir {
        let _ = out::write_new_file_in(d, mbench_score::display::FILE, display.to_json().as_bytes());
        if let Some(doc) = &pdh_doc {
            let _ = out::write_new_file_in(d, mbench_presentmon::pdh::FILE, doc.to_json().as_bytes());
        }
    }
    // v0.2: crash classification from the game's merged log, when the tool collected it.
    let play_log = run_dir.as_ref().and_then(|d| mbench_detect::fsread::read_capped(&d.join("logs").join("play.log"), 64 * 1024 * 1024).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
    if let Some(cr) = play_log.as_deref().and_then(|t| mbench_score::crash::classify_for(t, &generic_stem)) {
        codes_out.push(cr.code);
    }
    // R25 §2.1: the real adapters against the launcher banner's GPU (profile-driven gpu_banner switch).
    let gpu_banner = match rt.as_ref().and_then(|r| mbench_runtime::compat::launcher_profiles().into_iter().find(|p| p.id == r.info.id)) {
        Some(p) => mbench_runtime::compat::effective_launch_block(&p).is_none_or(|b| b.log.gpu_banner),
        None => true,
    };
    if let Some(n) = adapter_check_with(&adapters, play_log.as_deref(), game_monitor, log, gpu_banner) {
        saves_notes.push(n.to_string());
    }
    // R25 §2.1: read-only Windows event evidence for the run window.
    if let Some(d) = &run_dir {
        let ev_names = game_names(generic.as_ref().map(|g| g.0.as_str()));
        let ev = mbench_detect::osevents::collect(launch_ms, now_ms(), &ev_names.iter().map(String::as_str).collect::<Vec<_>>());
        log.event(if ev.display_tdr_4101 + ev.app_error_1000 > 0 { Level::Warn } else { Level::Info }, "oslog", "analysis", None, "OS_EVENTS", runlog::attrs([("display_tdr_4101", json!(ev.display_tdr_4101)), ("app_error_1000", json!(ev.app_error_1000)), ("wer_1001", json!(ev.wer_1001)), ("queried", json!(ev.queried))]));
        let _ = out::write_new_file_in(d, mbench_detect::osevents::FILE, ev.to_json().as_bytes());
    }
    // R21 S6: the route results (codes and hashes only) next to pack-run.json.
    if let (Some(d), Some(f)) = (&run_dir, analysis.director.as_ref()) {
        if !f.routes.is_empty() {
            let _ = out::write_new_file_in(d, ROUTES_FILE, route_probe_json(fp_bucket, &c.scenes, &f.routes).as_bytes());
        }
    }
    // MO-2: the cut over the Director's own WINDOW lines (QPC aligned).
    let mut pm = pm_out.map(|o| pm_cut(o, &analysis, &mut codes_out));
    lead_screen_reason(pm.as_ref().map(|p| p.code), || screen_now(inputs), || session_now(inputs), &mut codes_out);
    // F5: a session left after the join keeps its reason and the capture counts
    // (pm-diag.json + the presentmon line) when the capture had no other reason.
    if let Some(p) = pm.as_mut().filter(|p| pm_left && p.diag.is_none()) {
        let mut d = p.facts.clone().unwrap_or_default();
        d.reason = codes::PM_SESSION_LEFT.to_string();
        p.diag = Some(d);
    }
    if let Some(f) = pm.as_ref().and_then(|p| p.facts.as_ref()) {
        log.info("analysis", "PM_COVERAGE", runlog::attrs([("cut", json!(f.cut)), ("chains", json!(f.chains)), ("capture_started_ms", json!(f.capture_started_ms)), ("world_seen_ms", json!(f.world_seen_ms)), ("ended_ms", json!(f.ended_ms)), ("pm_exit_code", json!(f.facts.pm_exit_code)), ("start_unix_ms", json!(f.facts.start_unix_ms)), ("stop_unix_ms", json!(f.facts.stop_unix_ms))]));
    }
    // MO-2 -> SC-1: keep the per-window numbers next to pack-run.json so `mbench score` can read them later.
    if let (Some(d), Some(r)) = (&run_dir, pm.as_ref().and_then(|p| p.report.as_ref())) {
        write_pm_windows(d, r);
    }
    // LF2-2: a capture without frames keeps its diagnostics next to pack-run.json.
    if let (Some(d), Some(diag)) = (&run_dir, pm.as_ref().and_then(|p| p.diag.as_ref())) {
        let _ = out::write_new_file_in(d, PM_DIAG_FILE, diag.to_json().as_bytes());
    }
    if pm_left {
        codes_out.push(codes::PM_SESSION_LEFT);
    }
    if !saves_restored {
        codes_out.push(mbench_sweep::codes::SAVES_NOT_RESTORED);
    }
    if opti_game_changed {
        codes_out.push(mbench_sweep::optipreset::codes::OPTI_PRESET_GAME_CHANGED);
    }
    codes_out.extend(analysis.invalid.iter().copied());
    codes_out.extend(analysis.codes.iter().copied());
    let mut dedup = Vec::new();
    for c in codes_out {
        if !dedup.contains(&c) {
            dedup.push(c);
        }
    }
    for c in &dedup {
        log.event(Level::Warn, "lbench", "analysis", None, "RUN_CODE", runlog::attrs([("run_code", json!(c))]));
    }
    // sgv2c F3: a generic copy that never reached the world may still have been preparing shaders.
    if let Some(n) = world_not_reached_hint(&dedup, launch_facts) {
        saves_notes.push(n.to_string());
    }
    // smallfix item 13: the record carries the final codes. T5: a chained launch has no
    // `pack-run.json` of its own; its part folders get one each.
    let rec = rec.with_codes(&dedup);
    let run_dir = if session_parts.is_empty() { run_dir.and_then(|_| record_run(&inputs.runs_root, launch_ms, &rec)) } else { run_dir };
    // 0.1.4: a plain launch that is (a part of) a launcher benchmark records its place and tag.
    if let (Some(d), true, Some((tag, part, of))) = (&run_dir, session_parts.is_empty(), &bench) {
        let _ = crate::session_run::write_single(d, tag, *part, *of);
    }
    let invalid_codes = [
        codes::LAUNCH_BUDGET_REACHED,
        codes::TOOL_EXIT,
        codes::TOOL_FAILED,
        codes::PLAN_TEMP_LEFTOVER,
        codes::FAULT_SEEN,
        codes::PLUGINS_UNLOADED,
        codes::PM_SESSION_LEFT,
        mbench_sweep::codes::SAVES_NOT_RESTORED,
        mbench_sweep::realwatch::GENERIC_DATA_ESCAPED,
        mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF,
        // sgv2c F1: the after-exit fingerprint of the copy's data folder could not be taken.
        mbench_sweep::realwatch::GENERIC_WATCH_TOO_BIG,
    ];
    let valid = analysis.valid() && !dedup.iter().any(|c| invalid_codes.contains(c));
    // N2: the watch ends while the saves lock is still held (recover waits on it).
    drop(watch);
    drop(saves);
    guard.set_end(
        if valid { "ok" } else { "invalid" },
        runlog::attrs([("valid", json!(valid)), ("codes", json!(dedup.join(","))), ("tool_exit", json!(tool_exit)), ("saves_restored", json!(saves_restored)), ("run_dir_known", json!(run_dir.is_some()))]),
        run_dir.as_ref(),
    );
    let part_dirs = match (&run_dir, session_parts.is_empty()) {
        (Some(d), false) => {
            let tag = bench.as_ref().map_or_else(|| mbench_score::session::Tag::new("custom", args.fx), |b| b.0.clone());
            let made = crate::session_run::split(d, &rec, &session_parts, &tag);
            saves_notes.extend(made.notes);
            made.dirs
        }
        _ => Vec::new(),
    };
    Ok(RunOutcome { valid, headline: before_start.map(|b| b.0), runtime_label: runtime_label(trust_tier, launch_facts), codes: dedup, tool_exit, marker_held, analysis, records: c.records.len(), positions: c.scenes.len(), plan_sha256: sha, run_dir: if part_dirs.is_empty() { run_dir } else { None }, part_dirs, pm, saves_restored, saves_notes })
    })();
    if let Err(e) = &result {
        guard.refusal.set(Some(e.code));
    }
    result
}

/// sgv2c F3: the sentence added to WORLD_NOT_REACHED on a generic copy (launch facts inferred).
pub(crate) const WORLD_NOT_REACHED_GENERIC_HINT: &str = "This build may still have been preparing its shaders. Run the first start again, then run the benchmark again.";

/// sgv2c F3: the hint line for `codes` of a run with `facts`; only a generic copy's WORLD_NOT_REACHED.
fn world_not_reached_hint(codes: &[&str], facts: Option<&str>) -> Option<&'static str> {
    (facts == Some("inferred") && codes.contains(&mbench_sweep::codes::WORLD_NOT_REACHED)).then_some(WORLD_NOT_REACHED_GENERIC_HINT)
}

/// S-GENERIC (G7): the results text for the tier and launch facts from the gate.
fn runtime_label(tier: Option<&str>, facts: Option<&str>) -> Option<&'static str> {
    match (tier, facts) {
        (Some("recorded"), Some("inferred")) => Some("untested runtime, launch settings inferred"),
        (Some("recorded"), _) => Some("untested runtime"),
        _ => None,
    }
}

/// S-GENERIC (G4): the game's process names: the runtime profile's names,
/// plus the recorded engine exe of an inferred copy (first).
fn game_names(engine: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = engine.map(str::to_string).into_iter().collect();
    for n in spawn::game_exe_names() {
        if !v.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            v.push(n.to_string());
        }
    }
    v
}

/// Item 3: the "saves: NOT restored" note with its detail made printable
/// (the user's own folders as placeholders; otherwise only its sentence).
pub(crate) fn saves_not_restored_note(code: &str, detail: &str, host: &mbench_detect::scan::HostEnv) -> String {
    let d = mbench_sweep::realwatch::shown_text(detail, host);
    let d = if d.is_empty() { "a detail naming one of your folders was left out".to_string() } else { d };
    format!("saves: NOT restored ({code}: {d}); the snapshot stays and `mbench recover` or the next run restores it")
}

/// S-GENERIC (G1): mark the copy blocked (create-new file in the protected
/// record folder; record.json is never written). `true` when written.
pub(crate) fn write_blocked(root: &Path, local_appdata: Option<&Path>, reason: &str, time: &str, run_id: &str) -> bool {
    mbench_vicehook::record::context(root, local_appdata).map(|ctx| out::write_new_file_in(&ctx.dir, mbench_vicehook::record::BLOCKED_NAME, &mbench_vicehook::record::blocked_bytes(reason, time, run_id)).is_ok()).unwrap_or(false)
}

// --- S-GENERIC RealWatch begin (P1: the tool never writes into a watched root) ---

/// S-GENERIC (G5, P1-P3): the real-data watch of one inferred run. Watched
/// roots are only read (fingerprints, and the one-way copy of their saves);
/// the only writes are the run marker in the protected record store and the
/// saves copy under the runs folder.
pub(crate) struct RealWatch {
    roots: Vec<PathBuf>,
    before: mbench_sweep::realwatch::Fingerprint,
    escaped: bool,
    /// P2: the copy's own data folder (sgv2c F1: `data` only), its pre-launch
    /// fingerprint and the keys the launch tool writes there itself.
    copy_roots: Vec<PathBuf>,
    copy_before: mbench_sweep::realwatch::Fingerprint,
    tool_written: Vec<String>,
    /// P1: the protected record store (the marker) and the saves copy.
    records_dir: PathBuf,
    gs: PathBuf,
    run_id: String,
    /// N1: the saves copy folder as it may be printed ([`rw::shown_folder`]).
    shown_backup: String,
    /// N1: the host folders the printed lines replace by placeholders.
    host: mbench_detect::scan::HostEnv,
    /// The end was settled ([`RealWatch::settle`]); `Drop` does nothing then.
    settled: bool,
}

/// P3: the watched bases. Production: the known folders, refused when
/// LOCALAPPDATA / APPDATA name others. Test builds only: the fixture's
/// stand-in folders, unless a test sets [`KNOWN_FOLDERS_SEAM`].
#[cfg(not(test))]
fn watch_bases(host: &mbench_detect::scan::HostEnv) -> Res<(Option<PathBuf>, Option<PathBuf>)> {
    use mbench_sweep::realwatch as rw;
    rw::bases_check(host.local_appdata.as_deref(), host.appdata.as_deref(), rw::known_folders())
        .map(|(l, r)| (Some(l), Some(r)))
        .map_err(|c| RunErr::new(c, "LOCALAPPDATA or APPDATA do not name your own AppData folders, so the watch could miss where the game writes"))
}

#[cfg(test)]
thread_local! {
    /// Test seam: the known folders a test pretends the OS gave.
    static KNOWN_FOLDERS_SEAM: std::cell::RefCell<Option<(PathBuf, PathBuf)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn watch_bases(host: &mbench_detect::scan::HostEnv) -> Res<(Option<PathBuf>, Option<PathBuf>)> {
    use mbench_sweep::realwatch as rw;
    match KNOWN_FOLDERS_SEAM.with(|s| s.borrow().clone()) {
        Some(k) => rw::bases_check(host.local_appdata.as_deref(), host.appdata.as_deref(), Ok(k)).map(|(l, r)| (Some(l), Some(r))).map_err(|c| RunErr::new(c, "redirected")),
        None => Ok((host.local_appdata.clone(), host.appdata.clone())),
    }
}

/// sgv2c F1: the entry cap of the copy's data folder (`realwatch::WATCH_CAP`; tests may lower it).
#[cfg(not(test))]
fn copy_cap() -> usize {
    mbench_sweep::realwatch::WATCH_CAP
}

#[cfg(test)]
thread_local! {
    /// Test seam: a lower cap for the copy's data folder.
    static COPY_CAP_SEAM: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn copy_cap() -> usize {
    COPY_CAP_SEAM.with(|c| c.get()).unwrap_or(mbench_sweep::realwatch::WATCH_CAP)
}

impl RealWatch {
    /// Before launch, in this order: an earlier run's marker refuses
    /// GENERIC_RUN_UNFINISHED; a redirected environment refuses
    /// GENERIC_ENV_REDIRECTED; the fingerprint of every watched root (over
    /// the cap GENERIC_WATCH_TOO_BIG, a link GENERIC_WATCH_LINK); the copy's
    /// own data fingerprint; the one-way saves copy; the create-new marker.
    /// Any failure refuses before launch (fail closed).
    pub(crate) fn open(host: &mbench_detect::scan::HostEnv, layout: &saveguard::Layout, root: &Path, exe: &str, stem: &str, block_json: &str, preset_applied: bool) -> Res<RealWatch> {
        use mbench_sweep::durable::generic_backup as gb;
        use mbench_sweep::realwatch as rw;
        let block = serde_json::from_str::<mbench_runtime::compat::LaunchBlock>(block_json).map_err(|_| RunErr::new(codes::GENERIC_BLOCK_INVALID, "the inferred launch settings are not usable"))?;
        if !family_matches(stem, exe) {
            return Err(RunErr::new(codes::GENERIC_BLOCK_INVALID, "the engine family does not fit the recorded exe"));
        }
        let ctx = mbench_vicehook::record::context(root, host.local_appdata.as_deref()).map_err(|c| RunErr::new(codes::GENERIC_BLOCK_INVALID, format!("the copy's record store: {c}")))?;
        let records_dir = ctx.records_dir.clone();
        if !matches!(rw::read_running(&records_dir), rw::MarkerRead::Absent) {
            return Err(RunErr::new(rw::GENERIC_RUN_UNFINISHED, rw::RUN_UNFINISHED_TEXT));
        }
        let (la, ad) = watch_bases(host)?;
        let roots = rw::watched_roots_for(la.as_deref(), ad.as_deref(), stem, exe);
        // S-GENERIC v2 (R4): a family root that may be another program's folder refuses before its
        // listing is taken (larp roots are not judged here).
        rw::stem_roots_check(&roots, stem).map_err(|c| RunErr::new(c, rw::ROOT_NOT_GAME_TEXT))?;
        let before = rw::fingerprint(&roots).map_err(|c| RunErr::new(codes::GENERIC_WATCH_TOO_BIG, format!("{c}: more than {} entries in the watched folders", rw::WATCH_CAP)))?;
        if before.has_link() {
            return Err(RunErr::new(rw::GENERIC_WATCH_LINK, "a link or junction in your game data folders: a write through it would not be seen"));
        }
        // N5: an entry that cannot be listed or read hides any change below it.
        if before.has_unreadable() {
            return Err(RunErr::new(rw::GENERIC_WATCH_UNREADABLE, rw::WATCH_UNREADABLE_TEXT));
        }
        // Item 2: a folder beyond the depth limit hides any change below it.
        if before.has_too_deep() {
            return Err(RunErr::new(rw::GENERIC_WATCH_TOO_DEEP, rw::WATCH_TOO_DEEP_TEXT));
        }
        // sgv2c F1: the copy proof watches the copy's data folder only (never its cache folder);
        // the cap applies to that folder alone.
        let copy_roots = rw::copy_data_roots(root);
        let copy_before = rw::fingerprint_capped(&copy_roots, copy_cap()).map_err(|c| RunErr::new(codes::GENERIC_WATCH_TOO_BIG, format!("{c}: {} Nothing was started.", rw::COPY_DATA_TOO_BIG_TEXT)))?;
        let tool_written = rw::tool_written_keys(&block.settings_ini, rw::settings_tool_written(&block.settings_ini, preset_applied, &copy_before));
        if !rw::outside_roots(&layout.runs_dir, &roots) || !rw::outside_roots(&records_dir, &roots) {
            return Err(RunErr::new(mbench_sweep::codes::SAVES_TARGET_REFUSED, "the runs folder or the record store is inside a watched folder"));
        }
        let gs = out::ensure_dir_in(&layout.runs_dir, gb::DIR).map_err(|_| RunErr::new(mbench_sweep::codes::SAVES_TARGET_REFUSED, "the saves copy folder could not be made"))?;
        let run_id = format!("generic-{}", now_ms());
        let (backup, backups) = match gb::copy_saves(&roots, &gs, &run_id, rw::WATCH_CAP) {
            Ok(v) => v,
            Err(e) => {
                let _ = gb::discard(&gs, &run_id, &roots);
                return Err(RunErr::new(e.code, rw::shown_text(&e.detail, host)));
            }
        };
        let m = rw::Running {
            schema: rw::RUNNING_SCHEMA.into(),
            copy_id: ctx.copy_id.clone(),
            run_id: run_id.clone(),
            engine_exe: exe.to_string(),
            stem: stem.to_string(),
            roots: roots.iter().map(|r| r.display().to_string()).collect(),
            backup: backup.display().to_string(),
            backups: backups.iter().map(|r| r.display().to_string()).collect(),
            fingerprint: before.clone(),
        };
        if !rw::write_running(&records_dir, &m, &roots) {
            let _ = gb::discard(&gs, &run_id, &roots);
            return Err(RunErr::new(mbench_sweep::codes::SAVES_TARGET_REFUSED, "the run marker could not be written to the protected record store"));
        }
        let shown_backup = rw::shown_folder(&backup, host, &rw::saves_copy_fallback(&run_id));
        Ok(RealWatch { roots, before, escaped: false, copy_roots, copy_before, tool_written, records_dir, gs, run_id, shown_backup, host: host.clone(), settled: false })
    }

    /// Once when the Director reports armed: `false` when anything differs.
    fn armed_check(&mut self) -> bool {
        let same = mbench_sweep::realwatch::fingerprint(&self.roots).is_ok_and(|f| f == self.before);
        self.escaped |= !same;
        same
    }

    /// First start (S-GENERIC order): after exit, the codes that block the
    /// copy. The copy proof is `made`: the engine created the copy's saves
    /// folder and settings, which did not exist before the launch.
    pub(crate) fn finish_first_start(&mut self, made: bool) -> Vec<&'static str> {
        use mbench_sweep::realwatch as rw;
        self.escaped |= !rw::fingerprint(&self.roots).is_ok_and(|f| f == self.before);
        let mut v = Vec::new();
        if self.escaped {
            v.push(rw::GENERIC_DATA_ESCAPED);
        }
        if !made {
            v.push(rw::GENERIC_NO_COPY_PROOF);
        }
        v
    }

    /// Defect A (g9): the tool refused before the game process was ever
    /// created. Only the unchanged-roots check: escaped data still blocks;
    /// no copy proof is asked (nothing ran to make one).
    pub(crate) fn finish_not_launched(&mut self) -> Vec<&'static str> {
        use mbench_sweep::realwatch as rw;
        self.escaped |= !rw::fingerprint(&self.roots).is_ok_and(|f| f == self.before);
        if self.escaped {
            vec![rw::GENERIC_DATA_ESCAPED]
        } else {
            Vec::new()
        }
    }

    /// The run id (the blocked file names it).
    pub(crate) fn run_id(&self) -> &str {
        &self.run_id
    }

    /// After exit: the codes that make the run INVALID.
    fn finish(&mut self) -> Vec<&'static str> {
        use mbench_sweep::realwatch as rw;
        let after_same = rw::fingerprint(&self.roots).is_ok_and(|f| f == self.before);
        self.escaped |= !after_same;
        let mut v = Vec::new();
        if self.escaped {
            v.push(rw::GENERIC_DATA_ESCAPED);
        }
        // sgv2c F1: an after-exit fingerprint that cannot be taken blocks under its own code
        // (never collapsed into GENERIC_NO_COPY_PROOF).
        match rw::fingerprint_capped(&self.copy_roots, copy_cap()) {
            Ok(after) if rw::engine_wrote(&self.copy_before, &after, &self.tool_written) => {}
            Ok(_) => v.push(rw::GENERIC_NO_COPY_PROOF),
            Err(c) => v.push(c),
        }
        v
    }

    /// The end, after the blocked file (if any) was attempted. Nothing
    /// changed (every fingerprint equal, checked once more here): the marker
    /// and the saves copy go. A difference: the copy stays and one plain line
    /// names it. The marker goes only once the outcome is durable (no codes,
    /// or the blocked file written); otherwise it stays and the next run
    /// refuses until Recover (fail closed).
    pub(crate) fn settle(&mut self, codes: &[&str], blocked_written: bool, notes: &mut Vec<String>) {
        use mbench_sweep::durable::generic_backup as gb;
        use mbench_sweep::realwatch as rw;
        self.settled = true;
        self.escaped |= !rw::fingerprint(&self.roots).is_ok_and(|f| f == self.before);
        if self.escaped {
            notes.push(rw::escaped_line(&self.shown_backup));
        } else if let Err(e) = gb::discard(&self.gs, &self.run_id, &self.roots) {
            notes.push(format!("generic watch: the saves copy {} stays ({})", self.shown_backup, rw::shown_text(&e.detail, &self.host)));
        }
        let durable = (codes.is_empty() && !self.escaped) || blocked_written;
        if durable && !rw::clear_running(&self.records_dir) {
            notes.push("generic watch: the run marker could not be removed; press Recover".to_string());
        }
    }
}

impl Drop for RealWatch {
    /// An early return or panic after `open`: settle only when nothing
    /// changed; otherwise the marker stays for Recover.
    fn drop(&mut self) {
        use mbench_sweep::durable::generic_backup as gb;
        use mbench_sweep::realwatch as rw;
        if self.settled || self.escaped || !rw::fingerprint(&self.roots).is_ok_and(|f| f == self.before) {
            return;
        }
        if gb::discard(&self.gs, &self.run_id, &self.roots).is_ok() {
            let _ = rw::clear_running(&self.records_dir);
        }
    }
}

/// `mbench recover` (S-GENERIC P1 d): an unfinished inferred run's marker.
/// The watched roots are fingerprinted again (read only): equal to the
/// pre-launch values, the marker and the saves copy go; different, the copy
/// is blocked, the saves copy stays, the plain line is given, the marker
/// goes, and the answer is GENERIC_DATA_ESCAPED. Never writes into a
/// watched root.
pub fn recover_generic() -> Res<Vec<String>> {
    let host = mbench_detect::sys::host_env();
    let host = &host;
    let Some(la) = host.local_appdata.clone() else { return Ok(Vec::new()) };
    let cfg = match mbench_sweep::paths::configured() {
        Ok(c) => c,
        Err(_) => return Ok(Vec::new()),
    };
    let runs_dir = saveguard::Layout::production_with_runners_for(&cfg).runs_dir;
    recover_generic_with(&la, &runs_dir, host, || mbench_sweep::realwatch::known_folders().map(|(l, r)| (Some(l), Some(r))).map_err(|c| RunErr::new(c, "the AppData known folders could not be read")))
}

/// `known` is asked only when a marker is there (the known folders' paths, never their content).
pub(crate) fn recover_generic_with(la: &Path, runs_dir: &Path, host: &mbench_detect::scan::HostEnv, known: impl FnOnce() -> Res<(Option<PathBuf>, Option<PathBuf>)>) -> Res<Vec<String>> {
    use mbench_sweep::durable::generic_backup as gb;
    use mbench_sweep::realwatch as rw;
    let records_dir = mbench_detect::config::store_dir(la).join(mbench_vicehook::record::RECORDS_DIR);
    let m = match rw::read_running(&records_dir) {
        rw::MarkerRead::Absent => return Ok(vec!["generic: nothing to recover".to_string()]),
        rw::MarkerRead::Untrusted(c) => return Err(RunErr::new(rw::GENERIC_RUN_UNFINISHED, format!("the unfinished-run marker cannot be trusted ({c}); it stays"))),
        rw::MarkerRead::Present(m) => m,
    };
    let (la_k, ad_k) = known()?;
    let roots = rw::watched_roots_for(la_k.as_deref(), ad_k.as_deref(), &m.stem, &m.engine_exe);
    let same_roots = roots.len() == m.roots.len() && roots.iter().zip(&m.roots).all(|(a, b)| a.to_string_lossy().eq_ignore_ascii_case(b));
    let same = same_roots && rw::fingerprint(&roots).is_ok_and(|f| f == m.fingerprint);
    let gs = runs_dir.join(gb::DIR);
    let backup = rw::shown_folder(&gs.join(&m.run_id), host, &rw::saves_copy_fallback(&m.run_id));
    if same {
        let mut lines = vec!["generic: your real game folders are unchanged since the unfinished run".to_string()];
        match gb::discard(&gs, &m.run_id, &roots) {
            Ok(()) => lines.push("generic: the saves copy of that run was removed".to_string()),
            Err(e) => lines.push(format!("generic: the saves copy {backup} stays ({})", rw::shown_text(&e.detail, host))),
        }
        if !rw::clear_running(&records_dir) {
            return Err(RunErr::new(rw::GENERIC_RUN_UNFINISHED, "the unfinished-run marker could not be removed"));
        }
        return Ok(lines);
    }
    let blocked_dir = records_dir.join(&m.copy_id);
    let bytes = mbench_vicehook::record::blocked_bytes(rw::GENERIC_DATA_ESCAPED, &now_ms().to_string(), &m.run_id);
    let already = mbench_detect::fsread::meta(&blocked_dir.join(mbench_vicehook::record::BLOCKED_NAME)).is_some();
    let written = already || (mbench_vicehook::record::protected_dir_ok(&blocked_dir) && out::write_new_file_in(&blocked_dir, mbench_vicehook::record::BLOCKED_NAME, &bytes).is_ok());
    if !written {
        return Err(RunErr::naming_a_folder(rw::GENERIC_DATA_ESCAPED, format!("{} The copy could not be marked blocked, so the unfinished-run marker stays.", rw::escaped_line(&backup))));
    }
    let _ = rw::clear_running(&records_dir);
    Err(RunErr::naming_a_folder(rw::GENERIC_DATA_ESCAPED, rw::escaped_line(&backup)))
}

// --- S-GENERIC RealWatch end ---

/// HUD card / A3: was OptiScaler's FPS counter on? The game log first, then
/// the `OptiScaler.ini` of the runtime that actually ran (read only up to 256
/// KiB: larger is unknown): beside the selected runtime's exe (`--runtime`, a
/// launcher runtime such as VODKA), else the benchmark copy's `bin`. A runtime
/// without OptiScaler has no such file: unknown, so no warning (the benchmark
/// copy's ini says nothing about a run of another runtime).
fn optiscaler_fps_of(root: &Path, runtime_exe: Option<&Path>, play_log: Option<&str>) -> Option<bool> {
    let ini = match runtime_exe {
        Some(exe) => exe.parent().map(|d| d.join("OptiScaler.ini")),
        None => Some(root.join("bin").join("OptiScaler.ini")),
    };
    let text = ini.and_then(|p| mbench_detect::fsread::read_capped(&p, 256 * 1024).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
    mbench_score::forkoverlay::detect(play_log, text.as_deref())
}

/// A saves-guard refusal as a run refusal (code and detail unchanged).
fn sv(e: mbench_sweep::Refusal) -> RunErr {
    RunErr::new(e.code, e.detail)
}

/// N2: the one plain line of [`codes::RECOVER_RUN_ACTIVE`].
/// The locks are held by a benchmark run or by another `mbench recover` (a
/// double click, or the clean-up after a first start), so the line names both.
pub const RECOVER_RUN_ACTIVE_TEXT: &str = "A benchmark run or another clean-up is in progress. Wait for it to end, then try again.";

/// N1: how long `mbench recover` waits for the run locks before it refuses, so
/// a second recover started together with a first one (or right after a first
/// start's clean-up) waits for it instead of refusing.
pub const RECOVER_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// N2: the named locks a benchmark run holds for its whole length: the saves
/// lock (every pack run takes it before anything touches the copy and holds it
/// past the end of the real-data watch, so it covers the generic part too) and
/// the sweep lock (every sweep).
pub fn run_lock_names() -> [&'static str; 2] {
    [saveguard::LOCK_NAME, mbench_sweep::paths::MUTEX_NAME]
}

/// N2: `mbench recover` runs `parts` (every part of it) only when no
/// benchmark run holds one of `locks`, and keeps them held while `parts` runs
/// so no run starts midway. A run in progress: nothing at all is done and the
/// answer is [`codes::RECOVER_RUN_ACTIVE`]. Liveness: the locks are Windows
/// named mutexes; the kernel abandons the mutex of a killed mbench, and
/// [`spawn::acquire`] counts `WAIT_ABANDONED` as acquired, so a stale lock
/// never blocks recover. A lock that cannot even be created counts as held
/// (fail closed). N1: a held lock is polled for up to `wait` (every lock
/// taken together, none kept while waiting) before the refusal.
pub fn recover_when_idle<T>(locks: &[&str], wait: std::time::Duration, parts: impl FnOnce() -> T) -> Res<T> {
    let deadline = std::time::Instant::now() + wait;
    let held = loop {
        match locks.iter().map(|n| spawn::acquire(n)).collect::<Result<Vec<_>, _>>() {
            Ok(h) => break h,
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => return Err(RunErr::new(codes::RECOVER_RUN_ACTIVE, RECOVER_RUN_ACTIVE_TEXT)),
        }
    };
    let r = parts();
    drop(held);
    Ok(r)
}

/// `mbench recover` (saves part, SECST-9): the production layout and test
/// copy only; refuses elevated; ensures the runs folder the same way `pack
/// run` does; restores a leftover snapshot through the saves guard (never
/// deletes by hand, never launches). With no marked benchmark copy yet (a
/// clean profile before setup) it is a calm no-op.
pub fn recover_saves() -> Res<Vec<String>> {
    spawn::elevation_check(&ProcessToken).map_err(|e| RunErr::new(e.code, e.detail.clone()))?;
    let cfg = match mbench_sweep::paths::configured() {
        Ok(c) => c,
        Err(e) if mbench_sweep::paths::unconfigured(&e) => return Ok(vec!["saves: nothing to recover (no benchmark copy is set up yet)".to_string()]),
        Err(e) => return Err(RunErr::new(e.code, e.detail)),
    };
    let saves = saveguard::Layout::production_with_runners_for(&cfg);
    // A clean configured profile has no runs folder until the first launch; creating it
    // after the same path checks as core() keeps check_target's guard intact.
    if std::fs::symlink_metadata(&saves.runs_dir).is_err() {
        saveguard::runs_dir_creatable(&saves, &cfg.bench_root).map_err(sv)?;
        mbench_setup::ensure_runs_dir(&saves.runs_dir).map_err(|_| RunErr::new(mbench_sweep::codes::SAVES_TARGET_REFUSED, "the runs folder does not exist and could not be created"))?;
    }
    saveguard::recover(&saves, &cfg.bench_root).map_err(sv)
}

/// R32 M4/M5/M6: the compiled scene metadata as it lands in `pack-run.json`
/// (numbers, closed band tokens and the opaque anchor+path pair hash only).
fn record_scene_meta(scenes: &[mbench_pack::pack::SceneSummary]) -> Vec<mbench_score::record::SceneMeta> {
    scenes
        .iter()
        .map(|s| mbench_score::record::SceneMeta {
            scene: s.position as u32,
            time_min: s.meta.time_min,
            population: s.meta.population.and_then(|p| mbench_score::metrics::CrowdBand::from_token(p.token())),
            pair: Some(s.meta.pair_sha12.clone()),
            motion: s.meta.motion.as_ref().map(|m| mbench_score::metrics::MotionMeta {
                yaw_span_deg: m.yaw_span_deg,
                angular_rate_mean_deg_s: m.angular_rate_mean_deg_s,
                angular_rate_max_deg_s: m.angular_rate_max_deg_s,
                translation_mean_mps: m.translation_mean_mps,
                translation_max_mps: m.translation_max_mps,
                fov_min_deg: m.fov_min_deg,
                fov_max_deg: m.fov_max_deg,
                path_s: m.path_s,
                window_s: m.window_s,
            }),
        })
        .collect()
}

/// Best effort, like `pack-run.json`: numbers only, no path.
/// R21 S6: the route results file next to `pack-run.json`.
pub const ROUTES_FILE: &str = "routes.json";

/// R21 S6: the route results of one launch (`mbench-route-probe/1`): the save
/// completion bucket (or null), then one entry per `ROUTE` line: the scene
/// position, the candidate, its code (`OK`, a block kind, `UNFINISHED`,
/// `UNTRIED`), whether it counts as reachable / blocked, and the candidate's
/// route hash. Codes and hashes only: never a coordinate.
pub fn route_probe_json(bucket: Option<&str>, scenes: &[mbench_pack::pack::SceneSummary], routes: &[director_log::RouteResult]) -> String {
    let rows: Vec<serde_json::Value> = routes
        .iter()
        .map(|r| {
            let sha = scenes.iter().find(|s| s.position as u32 == r.scene).and_then(|s| s.candidates_sha256.get(r.candidate as usize)).map(|h| manifest::hex(h));
            serde_json::json!({
                "scene": r.scene,
                "candidate": r.candidate,
                "code": r.code,
                "reachable": r.code == "OK",
                "blocked": r.blocked(),
                "route_sha256": sha,
            })
        })
        .collect();
    let doc = serde_json::json!({ "schema": "mbench-route-probe/1", "save_bucket": bucket, "routes": rows });
    serde_json::to_string_pretty(&doc).expect("serialize") + "\n"
}

/// A benchmark window is open: more `MEASURE_OPEN` than `MEASURE_CLOSE` lines in the Director log so far.
fn measuring_now(log: &[u8]) -> bool {
    let count = |needle: &[u8]| log.windows(needle.len()).filter(|w| *w == needle).count();
    count(b" MEASURE_OPEN") > count(b" MEASURE_CLOSE")
}

/// LF2-2: the PresentMon diagnostics of a capture that yielded no frames.
pub const PM_DIAG_FILE: &str = "pm-diag.json";

fn write_pm_windows(dir: &Path, r: &pmwin::Report) -> bool {
    out::write_new_file_in(dir, mbench_score::pm::FILE, (serde_json::to_string_pretty(r).expect("serialize") + "\n").as_bytes()).is_ok()
}

/// V1-8 MO-2 (SECMO-12): readiness of the pinned PresentMon (locate, verify,
/// permission, no leftover mbench session, pm out dir). Read-only, starts no
/// process; refuses `PRESENTMON_UNAVAILABLE` with the PM code only.
fn pm_preflight(inputs: &CoreInputs) -> Res<mbench_presentmon::PmEnv> {
    let pm = mbench_presentmon::capture::sweep_pm_env();
    #[cfg(test)]
    if let Some(s) = &inputs.pm_seam {
        return s.ready.map(|()| pm).map_err(|c| RunErr::new(codes::PRESENTMON_UNAVAILABLE, c));
    }
    let _ = inputs;
    pmcap::pm_readiness(&pm, &pm.host).map_err(|c| RunErr::new(codes::PRESENTMON_UNAVAILABLE, c))?;
    Ok(pm)
}

/// The watcher thread body: the sweep's `pmcap::watch` with the production
/// capture (fresh locate + verify + perm, the target image rule).
fn pm_watch_body(inputs: &CoreInputs, w: &pmcap::WatchInput, stop: &AtomicBool) -> pmcap::CaptureOut {
    #[cfg(test)]
    if let Some(s) = &inputs.pm_seam {
        return (s.watch)(w, stop);
    }
    let _ = inputs;
    pmcap::watch(w, stop, &pmcap::capture_production)
}

/// After the join: does an mbench ETW session remain? A failed query counts
/// (fail closed).
fn pm_sessions_left(inputs: &CoreInputs) -> bool {
    #[cfg(test)]
    if let Some(s) = &inputs.pm_seam {
        return s.sessions_left;
    }
    let _ = inputs;
    // F6: only this run's own sessions or those of a gone owner count; a
    // session of another living process (a test, a second tool) is its own.
    !matches!(mbench_presentmon::etw::list_mbench().map(|v| mbench_presentmon::etw::leftovers(v, Some(std::process::id()), &mbench_presentmon::etw::owner_alive)), Ok(v) if v.is_empty())
}

/// FIX2: the capture length for a pack whose worst case is `worst_run_ms`:
/// the whole worst case, 1..=[`pmcap::MAX_SECONDS`] (3600 s = 60 min).
fn pm_seconds(worst_run_ms: u64) -> u32 {
    u32::try_from((worst_run_ms / 1000).clamp(1, u64::from(pmcap::MAX_SECONDS))).unwrap_or(pmcap::MAX_SECONDS)
}

/// PresentMon's code for a capture in which the game presented no frames at all.
const PM_NO_FRAMES_CODE: &str = "PM_CAPTURE_TOO_SHORT";

/// The console display state (tests: the fixed seam state).
fn screen_now(inputs: &CoreInputs) -> mbench_sweep::screen::DisplayPower {
    #[cfg(test)]
    if let Some(p) = inputs.screen {
        return p;
    }
    let _ = inputs;
    mbench_sweep::screen::console_display()
}

/// 0.1.5: this PC as the tool reads it itself, for the run record (tests: the fixed test PC).
/// A runtime whose play.log has no hardware banner (VODKA) still gets its CPU, RAM and Windows
/// build in the share file (the banner wins where it has them; the same filters and RAM bucket).
fn hardware_now(inputs: &CoreInputs) -> mbench_score::hw::Hardware {
    #[cfg(test)]
    if let Some(h) = &inputs.hardware {
        return h.clone();
    }
    let _ = inputs;
    use mbench_detect::sys;
    mbench_score::hw::Hardware::from_detected(sys::cpu_name().as_deref(), sys::cpu_threads(), sys::ram_mb(), sys::os_build().as_deref())
}

/// Whether the run comes from a Remote Desktop session (tests: the fixed seam answer).
fn remote_now(inputs: &CoreInputs) -> bool {
    #[cfg(test)]
    if let Some(r) = inputs.remote {
        return r;
    }
    let _ = inputs;
    mbench_sweep::screen::remote_session()
}

/// The Windows session state (tests: the fixed seam state).
fn session_now(inputs: &CoreInputs) -> SessionState {
    #[cfg(test)]
    if let Some(s) = inputs.session {
        return s;
    }
    let _ = inputs;
    session_state()
}

/// A capture with no frames at all (`PM_CAPTURE_TOO_SHORT`): the screen and the
/// session are read again (as attach does); a screen that is off now makes
/// `DISPLAY_OFF` the leading code, else a session that is not active (screen on
/// but Windows locked) makes it `SESSION_LOCKED` (the capture's own code stays
/// after it). Any other capture result reads nothing.
fn lead_screen_reason(pm_code: Option<&str>, screen: impl FnOnce() -> mbench_sweep::screen::DisplayPower, session: impl FnOnce() -> SessionState, codes_out: &mut Vec<&'static str>) {
    if pm_code != Some(PM_NO_FRAMES_CODE) {
        return;
    }
    if screen().is_off() {
        codes_out.insert(0, codes::DISPLAY_OFF);
    } else if session() != SessionState::Active {
        codes_out.insert(0, codes::SESSION_LOCKED);
    }
}

/// Cut one capture to the run's windows. Capture / cut failures are listed as
/// codes; they do not by themselves invalidate the meter result of the run.
fn pm_cut(o: pmcap::CaptureOut, analysis: &Analysis, codes_out: &mut Vec<&'static str>) -> PmRun {
    // No silent failure: every run without a PresentMon cut keeps a reason.
    let why = |reason: &str, diag: Option<mbench_presentmon::capture::CaptureDiag>| {
        let mut d = diag.unwrap_or_default();
        if d.reason.is_empty() {
            d.reason = reason.to_string();
        }
        Some(d)
    };
    let Some(series): Option<PmSeries> = o.series.filter(|_| o.code == "OK") else {
        let (code, reason) = if o.code == "OK" { (mbench_sweep::codes::PM_NOT_CAPTURED, "CAPTURE_NO_SERIES") } else { (o.code, "CAPTURE_FAILED") };
        codes_out.push(code);
        return PmRun { code, report: None, diag: why(reason, o.diag), facts: None };
    };
    let specs: Vec<pmwin::WindowSpec> = analysis.director.iter().flat_map(|d| d.windows.iter()).map(|w| pmwin::WindowSpec { scene: w.scene, qpc0_ms: w.qpc0_ms, qpc_ms: w.qpc_ms }).collect();
    match pmwin::cut(&series, &specs) {
        Err(code) => {
            codes_out.push(code);
            // F5: a cut failure (e.g. NO_QPC) keeps the capture counts with its reason.
            let mut d = o.diag.unwrap_or_default();
            d.reason = "CUT_FAILED".to_string();
            d.chains = series.chains.clone();
            PmRun { code, report: None, diag: Some(d), facts: None }
        }
        Ok(r) => {
            let bad: Vec<&'static str> = [pmwin::UNCOVERED, pmwin::NO_QPC, pmwin::NO_FRAMES].into_iter().filter(|s| r.windows.iter().any(|w| w.status == *s)).collect();
            codes_out.extend(&bad);
            // Every cut keeps its coverage facts; a window without statistics also
            // keeps them as its reason (pm-diag.json + one line).
            let mut facts = o.diag.unwrap_or_default();
            facts.cut = pmwin::coverage(&series, &specs, &r);
            facts.chains = series.chains.clone();
            let diag = bad.first().map(|s| {
                let mut d = facts.clone();
                d.reason = (*s).to_string();
                d
            });
            PmRun { code: "OK", report: Some(r), diag, facts: Some(facts) }
        }
    }
}

/// `mbench pack run` (production): the only non-test caller of `core`.
pub fn pack_run(args: PackRunArgs) -> Res<RunOutcome> {
    let inputs = CoreInputs::production_for(args.runtime.is_some())?;
    core(&args, &inputs)
}

#[cfg(test)]
mod tests {
    /// F4 / N2: `mbench recover` while a run holds the saves lock (or the sweep
    /// lock) does nothing at all: no part runs (no ETW session is stopped, no
    /// plan staging moved) and the answer is RECOVER_RUN_ACTIVE with the one
    /// plain line; the locks stay held while the parts run; once the run ends,
    /// or its mbench was killed (abandoned mutex), recover runs.
    #[test]
    fn f4_recover_when_idle_does_nothing_while_a_run_is_in_progress() {
        let lock = format!(r"Local\mbench-f4-test-{}", std::process::id());
        let sweep = format!(r"Local\mbench-f4-sweep-{}", std::process::id());
        let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let l2 = lock.clone();
        let run = std::thread::spawn(move || {
            let held = spawn::acquire(&l2).expect("the run takes the saves lock");
            ready_tx.send(()).unwrap();
            let _ = hold_rx.recv();
            drop(held);
        });
        ready_rx.recv().unwrap();
        let ran = std::cell::Cell::new(false);
        let t0 = std::time::Instant::now();
        let e = recover_when_idle(&[lock.as_str(), sweep.as_str()], std::time::Duration::from_millis(400), || ran.set(true)).unwrap_err();
        assert!(t0.elapsed() >= std::time::Duration::from_millis(400), "N1: recover waits before it refuses");
        assert_eq!(format!("error: {e}"), "error: RECOVER_RUN_ACTIVE: A benchmark run or another clean-up is in progress. Wait for it to end, then try again.");
        assert!(!ran.get(), "a recover part ran while a run was in progress");
        // N1: a lock released within the wait (a second recover started together with
        // a first one) is taken and the parts run; no refusal.
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            hold_tx.send(()).unwrap();
        });
        recover_when_idle(&[lock.as_str(), sweep.as_str()], RECOVER_LOCK_WAIT, || ran.set(true)).expect("a lock released within the wait does not refuse");
        assert!(ran.get());
        ran.set(false);
        releaser.join().unwrap();
        run.join().unwrap();
        // While the parts run, the locks are held: a run starting midway cannot take them.
        let (l3, s3) = (lock.clone(), sweep.clone());
        let blocked = recover_when_idle(&[lock.as_str(), sweep.as_str()], Duration::ZERO, || std::thread::spawn(move || (spawn::acquire(&l3).is_err(), spawn::acquire(&s3).is_err())).join().unwrap()).unwrap();
        assert_eq!(blocked, (true, true));
        // A killed mbench: its thread ends without releasing; the mutex is abandoned.
        let l4 = lock.clone();
        std::thread::spawn(move || std::mem::forget(spawn::acquire(&l4).unwrap())).join().unwrap();
        recover_when_idle(&[lock.as_str(), sweep.as_str()], Duration::ZERO, || ran.set(true)).expect("an abandoned lock does not block recover");
        assert!(ran.get());
    }

    use super::*;
    use mbench_detect::scan::HostEnv;
    use mbench_testkit as tk;
    use mbench_testkit::director::{director_tree, pid_alive, DirectorTree};
    use std::sync::Mutex;

    /// FIX2: the v0.1 run (~19 min) is captured whole; 60 min is the cap.
    #[test]
    fn fix2_pm_seconds_cover_an_hour() {
        assert_eq!(pmcap::MAX_SECONDS, 3600);
        assert_eq!(pmcap::MAX_SECONDS, mbench_presentmon::cmd::MAX_SECONDS);
        assert_eq!(pm_seconds(0), 1);
        assert_eq!(pm_seconds(19 * 60_000 + 500), 1140);
        assert_eq!(pm_seconds(60 * 60_000), 3600);
        assert_eq!(pm_seconds(61 * 60_000), 3600);
        assert_eq!(pm_seconds(u64::MAX), 3600);
        assert!(mbench_presentmon::cmd::validate_capture(5, pm_seconds(60 * 60_000), 1).is_ok());
        assert!(mbench_presentmon::cmd::validate_capture(5, 3601, 1).is_err());
        // Sweeps keep their 900 s capture.
        assert_eq!(pmcap::capture_plan(120), (pmcap::SETTLE_S, 900));
    }

    /// The run-verb fixtures start real (stub) processes; one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn smoke_pack() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("packs").join("test").join("ld3-smoke")
    }

    /// Fixture pins captured from the fake tree (read-only), with its digest.
    fn seam_for(d: &DirectorTree) -> RunSeam {
        let text = mbench_vicehook::manifest::capture(&d.pkg, Some(&d.title)).expect("capture");
        RunSeam { pins: mbench_runtime::TestCopyPins::parse(&text).expect("pins"), digest: state::pins_digest(&text) }
    }

    fn inputs(d: &DirectorTree, seam: Option<RunSeam>) -> CoreInputs {
        let env = VhEnv { host: HostEnv { local_appdata: Some(d.la.clone()), ..HostEnv::default() }, temp: Some(d.temp.clone()) };
        CoreInputs::for_test(&d.pkg, &d.app, &d.stub, env, Duration::from_secs(1), Duration::from_millis(200), seam)
    }

    fn args(knob: Option<DormantKnob>) -> PackRunArgs {
        PackRunArgs { pack: smoke_pack(), session: Vec::new(), probe: Some("ld3-smoke".into()), max_launches: 1, max_wall_minutes: 40, knob, presentmon: false, fx: false, spawn: false, profile: ProfileOpts::default(), runtime: None, bench: None }
    }

    /// MO-4 (SECMO4-4): an fx pack without `--fx` is FX_NOT_ENABLED, a plain
    /// pack with `--fx` FX_RULE, an fx pack under another step PROBE_STEP_SET;
    /// each before any nonce, event, plan write or spawn.
    #[test]
    fn fx_mode_refusals_before_anything() {
        let _g = serial();
        let d = director_tree();
        let fx_pack = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packs/test/fx-a");
        for (pack, probe, fx, want) in [
            (fx_pack.clone(), "vs-fx", false, "FX_NOT_ENABLED"),
            (smoke_pack(), "ld3-smoke", true, "FX_RULE"),
            (fx_pack.clone(), "vs-base", true, "PROBE_STEP_SET"),
            (fx_pack.clone(), "v01", true, "PROBE_STEP_SET"),
        ] {
            let i = inputs(&d, Some(seam_for(&d)));
            let a = PackRunArgs { pack, probe: Some(probe.into()), fx, ..args(None) };
            assert_eq!(core(&a, &i).unwrap_err().code, want, "{probe} fx={fx}");
            assert_eq!(counts(&i), (0, 0, 0));
        }
        assert!(plan_dir_clean(&d));
        // SECMO4-4: the Rust policy mirrors the C FX_SCENE refusal.
        let m = manifest::builtin();
        let p = mbench_pack::corpus::fx_base(m);
        assert!(director_policy(m, &p.records).is_ok());
        let mut r = p.records.clone();
        let e = r.iter().position(|x| m.exec(x.index as usize).unwrap().action == "explosion").unwrap();
        r[e].scene = 0;
        assert_eq!(director_policy(m, &r).unwrap_err().code, codes::FX_SCENE);
    }

    /// OL1: the flights + drive + combat chain under vs-full passes the host
    /// policy and the step's Director call set; the Rust mirror of the C
    /// SPAWN_SCENE rule still refuses a second seat, a spawn outside the seat
    /// and last scenes, two spawns in the seat scene and a route point outside it.
    #[test]
    fn ol1_full_chain_policy() {
        let m = manifest::builtin();
        let step = mbench_pack::pack::probe_step_from_cli("vs-full").unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packs");
        let c = |d: &str, fx: bool, sp: bool| {
            let f = fsio::load_dir(&root.join(d)).unwrap();
            compile_modes(&f, m, vocab::builtin(), &ProbeMode::On { step }, if fx { FxMode::On } else { FxMode::Off }, if sp { SpawnMode::On } else { SpawnMode::Off }).unwrap()
        };
        let ch = mbench_pack::session::chain(vec![c("v02", false, false), c("v02-drive", false, true), c("v02-combat", true, true)], m).unwrap();
        let r = ch.compiled.records.clone();
        director_policy(m, &r).unwrap();
        director_call_set_ok(m, &r, Some(step)).unwrap();
        // The vs-full call set is not allowed under any one of the three steps alone.
        for one in ["v01", "vs-drive", "vs-combat"] {
            let s = mbench_pack::pack::probe_step_from_cli(one).unwrap();
            assert!(s.check_records(m, &r).is_err() || director_call_set_ok(m, &r, Some(s)).is_err(), "{one}");
        }
        let act = |x: &Record| m.exec(x.index as usize).unwrap().action.clone();
        let seat = r.iter().position(|x| act(x) == "seat_vehicle").unwrap();
        let seat_scene = r[seat].scene;
        let top = r.iter().map(|x| x.scene).max().unwrap();
        assert!(seat_scene < top);
        // A second seat record (in the combat scene).
        let mut two = r.clone();
        two.push(Record { scene: top, ..r[seat].clone() });
        assert_eq!(director_policy(m, &two).unwrap_err().code, codes::SPAWN_SCENE);
        // A spawn in a flight scene.
        let sp = r.iter().position(|x| act(x) == "spawn_vehicle").unwrap();
        let mut mid = r.clone();
        mid[sp].scene = 0;
        assert_eq!(director_policy(m, &mid).unwrap_err().code, codes::SPAWN_SCENE);
        // A second spawn in the seat scene.
        let mut dup = r.clone();
        dup.insert(sp + 1, r[sp].clone());
        assert_eq!(director_policy(m, &dup).unwrap_err().code, codes::SPAWN_SCENE);
        // A route point in the combat scene.
        let pt = r.iter().position(|x| act(x) == "drive_point").unwrap();
        let mut far = r.clone();
        far[pt].scene = top;
        assert_eq!(director_policy(m, &far).unwrap_err().code, codes::SPAWN_SCENE);
        // An explosion outside the last scene stays FX_SCENE.
        let ex = r.iter().position(|x| plan::fx_budget(x.budget)).unwrap();
        let mut fx = r.clone();
        fx[ex].scene = seat_scene;
        assert_eq!(director_policy(m, &fx).unwrap_err().code, codes::FX_SCENE);
    }

    /// OL2: every launcher test's chain (Extended, Night with the explosions part, City
    /// skyline under its own v01 step) passes the host policy and its step's Director call
    /// set; the Rust mirror of the C SPAWN_SCENE rule allows four seat scenes and refuses a
    /// fifth, two seats in one scene, and a 97th route point in one seat scene.
    #[test]
    fn ol2_launcher_chains_policy() {
        let m = manifest::builtin();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packs");
        let chained = |dirs: &[(&str, bool, bool)], probe: &str| {
            let step = mbench_pack::pack::probe_step_from_cli(probe).unwrap();
            let parts = dirs
                .iter()
                .map(|(d, fx, sp)| {
                    let f = fsio::load_dir(&root.join(d)).unwrap();
                    compile_modes(&f, m, vocab::builtin(), &ProbeMode::On { step }, if *fx { FxMode::On } else { FxMode::Off }, if *sp { SpawnMode::On } else { SpawnMode::Off }).unwrap()
                })
                .collect();
            let ch = mbench_pack::session::chain(parts, m).unwrap();
            director_policy(m, &ch.compiled.records).unwrap();
            director_call_set_ok(m, &ch.compiled.records, Some(step)).unwrap();
            ch.compiled.records
        };
        let ext = chained(&[("v02", false, false), ("v02-drive", false, true), ("v02-drive-fast", false, true), ("v02-drive-city", false, true), ("v02-explosions", true, true)], "vs-full");
        chained(&[("v02-night-flight", false, false), ("v02-night-highway-drive", false, true), ("v02-night-city-drive", false, true), ("v02-fx-combat-cam", true, true)], "vs-full");
        chained(&[("v02-sky-day-core", false, false), ("v02-sky-night-core", false, false)], "v01");
        let act = |x: &Record| m.exec(x.index as usize).unwrap().action.clone();
        let seats: Vec<u16> = ext.iter().filter(|x| act(x) == "seat_vehicle").map(|x| x.scene).collect();
        assert_eq!(seats, [4, 5, 6]);
        let top = ext.iter().map(|x| x.scene).max().unwrap();
        assert_eq!(top, 7);
        // A fourth drive (a copy of scene 4 as scene 7, the fx scene moved to 8): allowed.
        let grow = |r: &[Record], extra: u16| -> Vec<Record> {
            let mut out: Vec<Record> = r.iter().filter(|x| x.scene < 7).cloned().collect();
            for k in 0..extra {
                out.extend(r.iter().filter(|x| x.scene == 4).map(|x| Record { scene: 7 + k, ..x.clone() }));
            }
            out.extend(r.iter().filter(|x| x.scene == 7).map(|x| Record { scene: 7 + extra, ..x.clone() }));
            out
        };
        director_policy(m, &grow(&ext, 1)).unwrap();
        let e = director_policy(m, &grow(&ext, 2)).unwrap_err();
        assert_eq!(e.code, codes::SPAWN_SCENE);
        assert!(e.detail.contains("more than 4 seat records"), "{}", e.detail);
        // Two seat records in one scene.
        let mut twice = ext.clone();
        let st = twice.iter().position(|x| act(x) == "seat_vehicle").unwrap();
        twice.insert(st + 1, twice[st].clone());
        assert_eq!(director_policy(m, &twice).unwrap_err().code, codes::SPAWN_SCENE);
        // Route points count per seat scene: 96 in scene 4 pass (the plan then holds more
        // than 96), 97 do not.
        let points = |n: usize| {
            let mut r = ext.clone();
            let last = r.iter().rposition(|x| x.scene == 4 && act(x) == "drive_point").unwrap();
            let have = r.iter().filter(|x| x.scene == 4 && act(x) == "drive_point").count();
            let copy = r[last].clone();
            for _ in have..n {
                r.insert(last + 1, copy.clone());
            }
            r
        };
        let p96 = points(mbench_pack::pack::DRIVE_POINTS_MAX);
        assert!(p96.iter().filter(|x| act(x) == "drive_point").count() > mbench_pack::pack::DRIVE_POINTS_MAX);
        director_policy(m, &p96).unwrap();
        assert_eq!(director_policy(m, &points(mbench_pack::pack::DRIVE_POINTS_MAX + 1)).unwrap_err().code, codes::SPAWN_SCENE);
        // The analyzer's seat cap equals the plan's.
        assert_eq!(director_log::SEATS_MAX as usize, plan::MAX_SEATS);
    }

    /// OL1: in a session `--spawn` reaches the middle drive pack too; without it the drive is
    /// SPAWN_NOT_ENABLED, and (OL2) five drives are SESSION_CHAIN; each before any nonce,
    /// event, plan write or spawn.
    #[test]
    fn ol1_session_spawn_and_refusals_before_anything() {
        let _g = serial();
        let d = director_tree();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packs");
        let full = |names: &[&str], spawn: bool| PackRunArgs {
            pack: root.join(names[0]),
            session: names[1..].iter().map(|n| root.join(n)).collect(),
            probe: Some("vs-full".into()),
            fx: true,
            spawn,
            ..args(None)
        };
        for (names, spawn, want) in [
            (&["v02", "v02-drive", "v02-combat"][..], false, "SPAWN_NOT_ENABLED"),
            // OL2: five drives exceed the plan's four seated-vehicle scenes.
            (&["v02", "v02-drive", "v02-drive-fast", "v02-drive-city", "v02-night-highway-drive", "v02-night-city-drive", "v02-combat"][..], true, "SESSION_CHAIN"),
            // `--fx` reaches only the last pack: combat before the drive is refused at compile.
            (&["v02", "v02-combat", "v02-drive"][..], true, "FX_NOT_ENABLED"),
        ] {
            let i = inputs(&d, Some(seam_for(&d)));
            assert_eq!(core(&full(names, spawn), &i).unwrap_err().code, want, "{names:?}");
            assert_eq!(counts(&i), (0, 0, 0));
        }
        assert!(plan_dir_clean(&d));
    }

    /// 0.1.4: a bad `--bench` value is refused before any nonce, event, plan write or spawn;
    /// a good one keeps the launcher's id and place.
    #[test]
    fn bench_args_are_checked_before_anything() {
        let _g = serial();
        let d = director_tree();
        let b = |test: &str, id: Option<String>, part: Option<(u8, u8)>| Some(BenchArg { test: test.into(), explosions: false, id, part });
        let id = "0123456789abcdef0123456789abcdef".to_string();
        let bad = [
            PackRunArgs { bench: b("full", None, None), ..args(None) },
            PackRunArgs { bench: b("Standard", None, None), ..args(None) },
            PackRunArgs { bench: b("standard", Some("abc".into()), None), ..args(None) },
            PackRunArgs { bench: b("standard", Some(id.to_uppercase()), None), ..args(None) },
            PackRunArgs { bench: b("standard", None, Some((2, 1))), ..args(None) },
            PackRunArgs { bench: b("standard", None, Some((0, 1))), ..args(None) },
            PackRunArgs { bench: b("standard", None, Some((1, 9))), ..args(None) },
            PackRunArgs { session: vec![smoke_pack()], bench: b("standard", None, Some((1, 2))), ..args(None) },
        ];
        for a in bad {
            let i = inputs(&d, Some(seam_for(&d)));
            assert_eq!(core(&a, &i).unwrap_err().code, codes::BAD_ARGS, "{:?}", a.bench);
            assert_eq!(counts(&i), (0, 0, 0));
        }
        assert!(plan_dir_clean(&d));
        let t = bench_tag(&PackRunArgs { bench: Some(BenchArg { test: "explosions".into(), explosions: true, id: Some(id.clone()), part: Some((2, 3)) }), ..args(None) }).unwrap().unwrap();
        assert_eq!((t.0.id.as_str(), t.0.test.as_str(), t.0.explosions, t.1, t.2), (id.as_str(), "explosions", true, 2, 3));
        let fresh = bench_tag(&PackRunArgs { bench: b("night", None, None), ..args(None) }).unwrap().unwrap();
        assert!(mbench_score::share::session_id_ok(&fresh.0.id) && (fresh.1, fresh.2) == (1, 1));
        // A plain run has no benchmark; a chained launch by hand is a custom one.
        assert!(bench_tag(&args(None)).unwrap().is_none());
        let c = bench_tag(&PackRunArgs { session: vec![smoke_pack()], fx: true, ..args(None) }).unwrap().unwrap();
        assert_eq!((c.0.test.as_str(), c.0.explosions), ("custom", true));
    }

    /// T5: a session that cannot chain is refused before any nonce, event, plan write or spawn.
    #[test]
    fn session_that_cannot_chain_is_refused_before_anything() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let a = PackRunArgs { session: vec![smoke_pack()], ..args(None) };
        let e = core(&a, &i).unwrap_err();
        assert_eq!(e.code, "SESSION_CHAIN");
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
    }

    /// R20 S3a (SECST-10): a spawn pack without `--spawn` is SPAWN_NOT_ENABLED,
    /// a plain pack with `--spawn` SPAWN_RULE, a spawn pack under another step
    /// PROBE_STEP_SET; each before any nonce, event, plan write or spawn. The
    /// Rust policy mirrors the C SPAWN_SCENE refusal.
    #[test]
    fn spawn_mode_refusals_before_anything() {
        let _g = serial();
        let d = director_tree();
        let sp_pack = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packs/test/spawn-a");
        for (pack, probe, spawn, want) in [
            (sp_pack.clone(), "vs-spawn", false, "SPAWN_NOT_ENABLED"),
            (smoke_pack(), "ld3-smoke", true, "SPAWN_RULE"),
            (sp_pack.clone(), "vs-world", true, "PROBE_STEP_SET"),
            (sp_pack.clone(), "vs-fx", true, "PROBE_STEP_SET"),
        ] {
            let i = inputs(&d, Some(seam_for(&d)));
            let a = PackRunArgs { pack, probe: Some(probe.into()), spawn, ..args(None) };
            assert_eq!(core(&a, &i).unwrap_err().code, want, "{probe} spawn={spawn}");
            assert_eq!(counts(&i), (0, 0, 0));
        }
        assert!(plan_dir_clean(&d));
        let m = manifest::builtin();
        let p = mbench_pack::corpus::spawn_base(m);
        assert!(director_policy(m, &p.records).is_ok());
        assert!(director_call_set_ok(m, &p.records, p.records.first().and(Some(mbench_pack::pack::probe_step_from_cli("vs-spawn").unwrap()))).is_ok());
        let i = p.records.iter().position(|x| m.exec(x.index as usize).unwrap().action == "spawn_vehicle").unwrap();
        let mut r = p.records.clone();
        r[i].scene = 0;
        assert_eq!(director_policy(m, &r).unwrap_err().code, codes::SPAWN_SCENE);
        // G2: up to 3 spawns without a seat record (the combat scene); a fourth is SPAWN_SCENE.
        let mut r = p.records.clone();
        for k in (1..3u32).rev() {
            r.insert(i + 1, plan::Record { at_frame: 720 * k, ..r[i].clone() });
        }
        assert!(director_policy(m, &r).is_ok());
        r.insert(i + 3, plan::Record { at_frame: 2160, ..r[i].clone() });
        assert_eq!(director_policy(m, &r).unwrap_err().code, codes::SPAWN_SCENE);
        assert!(director_call_set_ok(m, &p.records, None).is_err(), "probe off: the vehicle natives are not in_game");
    }

    // --- S-GENERIC (G4/G5) begin ---
    #[test]
    fn g7_results_label() {
        assert_eq!(runtime_label(Some("recorded"), Some("inferred")), Some("untested runtime, launch settings inferred"));
        assert_eq!(runtime_label(Some("recorded"), Some("profiled")), Some("untested runtime"));
        assert_eq!(runtime_label(Some("pinned"), Some("profiled")), None);
        assert_eq!(runtime_label(None, None), None);
    }

    const GID: &str = "0123456789abcdef0123456789abcdef";

    /// A director tree turned into a recorded, consented renamed-engine copy
    /// (`bin\vespera.exe`, no BUILD.txt); the seam pins are the larp tree's,
    /// so path A refuses and path B (the v2 record) runs. Gives the record bytes.
    fn generic_tree() -> (DirectorTree, RunSeam, Vec<u8>) {
        generic_tree_family("larp")
    }

    /// S-GENERIC v2: [`generic_tree`] for an engine family (`larp`: the vespera.exe tree).
    fn generic_tree_family(stem: &str) -> (DirectorTree, RunSeam, Vec<u8>) {
        let d = director_tree();
        let seam = seam_for(&d);
        if stem == "larp" {
            tk::vh::make_generic(&d.pkg, "vespera.exe");
        } else {
            tk::vh::make_generic_family(&d.pkg, stem);
        }
        tk::put(&d.pkg, mbench_detect::config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{GID}","created":1,"files":1}}"#));
        let cfg = mbench_detect::config::Config { bench_root: d.pkg.clone(), ..mbench_detect::config::defaults_for(&d.la) };
        // CI fix: the store folder is made user-owned, like production does. A plain create_dir_all
        // under an elevated test token leaves it owned by Administrators, and the plan-folder
        // ownership check (ensure_director_plan_dir) then refuses with OutDirNotOwned.
        tk::mkdir_user_owned(&d.la, &mbench_detect::config::store_dir_name(&d.la));
        tk::put(&d.la, &mbench_detect::config::config_path(&d.la).strip_prefix(&d.la).unwrap().to_string_lossy(), mbench_detect::config::render(&cfg));
        let env = VhEnv { host: HostEnv { local_appdata: Some(d.la.clone()), ..HostEnv::default() }, temp: Some(d.temp.clone()) };
        let root = state::check_package(&d.pkg).unwrap();
        let ctx = mbench_vicehook::record::context(&root, Some(&d.la)).unwrap();
        let rec = mbench_vicehook::record::capture(&root, &env, &Pin::VICEHOOK, &ctx, mbench_vicehook::record::Leftovers::default()).expect("validator");
        let bytes = rec.to_bytes();
        let user = out::current_user_sid().unwrap();
        for p in [&ctx.records_dir, &ctx.dir] {
            if !p.exists() {
                out::create_protected_dir(p, &user).unwrap();
            }
        }
        out::write_new_file_in(&ctx.dir, mbench_vicehook::record::RECORD_NAME, &bytes).unwrap();
        let dg = mbench_vicehook::record::digest(&bytes);
        out::write_new_file_in(&ctx.dir, mbench_vicehook::record::CONSENT_NAME, &mbench_vicehook::record::consent_bytes(GID, &dg)).unwrap();
        (d, seam, bytes)
    }

    /// cardfix item 3 against the real gate: a configured copy that passes the
    /// arm gate on the pinned path (fixture pins of this tree) reads "not
    /// needed (pinned build)" in `setup status`; once a pinned bin file
    /// changes, the gate refuses and the line is the old "not recorded yet".
    #[test]
    fn cardfix_setup_status_pinned_copy_needs_no_record() {
        let d = director_tree();
        let seam = seam_for(&d);
        tk::put(&d.pkg, mbench_detect::config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{GID}","created":1,"files":1}}"#));
        let cfg = mbench_detect::config::Config { bench_root: d.pkg.clone(), ..mbench_detect::config::defaults_for(&d.la) };
        tk::mkdir_user_owned(&d.la, &mbench_detect::config::store_dir_name(&d.la));
        tk::put(&d.la, &mbench_detect::config::config_path(&d.la).strip_prefix(&d.la).unwrap().to_string_lossy(), mbench_detect::config::render(&cfg));
        let host = HostEnv { local_appdata: Some(d.la.clone()), ..HostEnv::default() };
        let gate = |root: &Path, venv: &VhEnv| state::state_with_gate(root, venv, &Pin::VICEHOOK, None, Arm::Director, &seam.pins, &seam.digest);
        let (st, generic) = mbench_setup::record::record_state_with(&host, Some(d.temp.clone()), &d.pkg, &gate);
        assert_eq!((st.clone(), generic), (mbench_setup::record::RecState::NotNeeded, false));
        assert_eq!(mbench_setup::record::record_state_line(&st, false, true), "not needed (pinned build)");
        tk::put(&d.pkg, "bin\\dxgi.dll", "changed");
        let (st, _) = mbench_setup::record::record_state_with(&host, Some(d.temp.clone()), &d.pkg, &gate);
        assert_eq!(st, mbench_setup::record::RecState::Missing);
        assert!(mbench_setup::record::record_state_line(&st, false, true).starts_with("not recorded yet"));
    }

    fn record_dir(d: &DirectorTree) -> PathBuf {
        d.la.join("mbench").join(mbench_vicehook::record::RECORDS_DIR).join(GID)
    }

    fn snap(r: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        tk::walk(r).into_iter().filter(|p| p.is_file()).map(|p| (p.clone(), std::fs::read(&p).unwrap())).collect()
    }

    fn records(d: &DirectorTree) -> PathBuf {
        d.la.join("mbench").join(mbench_vicehook::record::RECORDS_DIR)
    }

    fn running(d: &DirectorTree) -> bool {
        records(d).join(mbench_sweep::realwatch::RUNNING_NAME).exists()
    }

    fn gs_dir(d: &DirectorTree) -> PathBuf {
        d.t.path().join("runs").join(mbench_sweep::durable::generic_backup::DIR)
    }

    /// The saves copies of every run (`generic-saves\<run id>`).
    fn saves_copies(d: &DirectorTree) -> Vec<PathBuf> {
        std::fs::read_dir(gs_dir(d)).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default()
    }

    /// A user's real saves in the watched `%LOCALAPPDATA%\larp` stand-in.
    fn user_saves(d: &DirectorTree) -> PathBuf {
        let w = d.la.join("larp");
        tk::put(&w, r"data\7952987A\saves\0001\s.sav", b"real save v1");
        tk::put(&w, r"data\7952987A\settings.ini", b"resolution = default\r\n");
        tk::put(&w, "other.txt", b"other");
        w
    }

    /// G4/G5/P1/P2: an inferred copy runs with the consented record's generic
    /// block; the engine wrote its settings into the copy (the copy proof); the
    /// watched root is byte-identical; record.json never changes; nothing is
    /// blocked; the clean end removes the run marker and the saves copy.
    #[test]
    fn generic_run_passes_its_block_and_leaves_watched_roots_and_the_record_alone() {
        let _g = serial();
        let (d, seam, rec_bytes) = generic_tree();
        let watched = user_saves(&d);
        let before = snap(&watched);
        d.mode("generic-ok");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i).expect("generic run");
        assert_eq!(o.runtime_label, Some("untested runtime, launch settings inferred"));
        assert!(o.human().contains("runtime: untested runtime, launch settings inferred"));
        let lp = d.result("launch_profile").expect("the tool got a launch block");
        assert!(lp.contains(r#""exe":"bin\\vespera.exe""#) && lp.contains(r#""runtime_profile":"generic-larp""#), "{lp}");
        assert!(!o.codes.contains(&mbench_sweep::realwatch::GENERIC_DATA_ESCAPED) && !o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{:?}", o.codes);
        assert_eq!(snap(&watched), before, "a watched real root changed");
        assert_eq!(std::fs::read(record_dir(&d).join(mbench_vicehook::record::RECORD_NAME)).unwrap(), rec_bytes, "record.json changed");
        assert!(!record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists());
        assert!(!running(&d), "the run marker stayed after a clean end");
        assert!(saves_copies(&d).is_empty(), "the saves copy stayed after a clean end: {:?}", saves_copies(&d));
    }

    /// P2: the launch tool's own log is no proof. An engine that writes nothing
    /// into the copy, or only settings.ini while the tool applied a preset to
    /// it, is INVALID GENERIC_NO_COPY_PROOF and blocked; the next run refuses
    /// GENERIC_BLOCKED before anything starts. Without a preset the engine's
    /// own settings.ini write is the proof.
    #[test]
    fn generic_run_without_copy_proof_is_invalid_and_blocks_the_copy() {
        let _g = serial();
        for mode in ["generic-quiet", "generic-settings"] {
            let (d, seam, rec_bytes) = generic_tree();
            d.mode(mode);
            let i = inputs(&d, Some(seam.clone()));
            let o = core(&args(None), &i).expect("run");
            assert!(d.t.path().join(r"Larp\logs\play.log").is_file(), "{mode}: the stub wrote no log");
            assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{mode}: {:?}", o.codes);
            let blocked = std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap();
            assert!(blocked.contains("GENERIC_NO_COPY_PROOF"), "{blocked}");
            assert_eq!(std::fs::read(record_dir(&d).join(mbench_vicehook::record::RECORD_NAME)).unwrap(), rec_bytes);
            assert!(!running(&d), "{mode}: the marker stays although the blocked file was written");
            let i = inputs(&d, Some(seam));
            assert_eq!(core(&args(None), &i).unwrap_err().code, codes::GENERIC_BLOCKED);
            assert_eq!(counts(&i), (0, 0, 0));
        }
        let (d, seam, _) = generic_tree();
        d.mode("generic-settings");
        let i = inputs(&d, Some(seam));
        let a = PackRunArgs { profile: ProfileOpts { my_settings: true, ..Default::default() }, ..args(None) };
        let o = core(&a, &i).expect("run");
        assert!(!o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{:?}", o.codes);
        // A preset run whose engine rewrites settings.ini and writes a save in the
        // copy's saves folder: the save is the proof; the run is valid and not blocked.
        let (d, seam, _) = generic_tree();
        d.mode("generic-save");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i).expect("run");
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);
        assert!(!record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists() && !running(&d));
    }

    /// Defect A (g9): the tool refused before it created the game process
    /// (exit 7): INVALID with the tool's own code and sentence, NOT blocked,
    /// marker and saves copy gone, the next run is not refused GENERIC_BLOCKED.
    /// Fail closed: the old exit 1 with the same text still blocks
    /// GENERIC_NO_COPY_PROOF; exit 7 with escaped data blocks GENERIC_DATA_ESCAPED.
    #[test]
    fn generic_run_refused_before_launch_is_not_blocked() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let watched = user_saves(&d);
        let before = snap(&watched);
        d.mode("refuse");
        let i = inputs(&d, Some(seam.clone()));
        let o = core(&args(None), &i).expect("run");
        assert!(!o.valid && o.codes.contains(&"BIN_BASELINE_STALE"), "{:?}", o.codes);
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);
        let h = o.human();
        assert!(h.contains("refused before the game started: BIN_BASELINE_STALE") && h.contains("not blocked") && !h.contains("run-test.ps1"), "{h}");
        assert!(!record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists() && !running(&d));
        assert!(saves_copies(&d).is_empty(), "{:?}", saves_copies(&d));
        assert_eq!(snap(&watched), before);
        d.mode("generic-ok");
        let o = core(&args(None), &inputs(&d, Some(seam))).expect("the next run is not refused");
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);

        let (d, seam, _) = generic_tree();
        d.mode("refuse-ran");
        let o = core(&args(None), &inputs(&d, Some(seam))).expect("run");
        assert!(o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF) && !o.codes.contains(&"BIN_BASELINE_STALE"), "{:?}", o.codes);
        assert!(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists());

        let (d, seam, _) = generic_tree();
        d.mode("refuse-escape");
        let o = core(&args(None), &inputs(&d, Some(seam))).expect("run");
        assert!(o.codes.contains(&mbench_sweep::realwatch::GENERIC_DATA_ESCAPED), "{:?}", o.codes);
        assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_DATA_ESCAPED"));
    }

    /// A1: exit 7 from a tool whose game process was seen (a stub game started and
    /// ended by the tool), or whose marker gained a game_pid, is no pre-launch
    /// refusal: the copy proof is demanded and the copy is blocked.
    #[test]
    fn exit_7_after_the_game_was_seen_still_demands_the_copy_proof() {
        let _g = serial();
        for mode in ["refuse-game", "refuse-pid"] {
            let (d, seam, _) = generic_tree();
            let game = tk::mkdir(&d.pkg, "stubgame").join("vespera.exe");
            tk::copy(&tk::helper_exe("mbench-sleeper"), &game);
            d.mode(mode);
            let o = core(&args(None), &inputs(&d, Some(seam))).expect("run");
            assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{mode}: {:?}", o.codes);
            assert!(!o.human().contains("not blocked"), "{mode}: {}", o.human());
            assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_NO_COPY_PROOF"), "{mode}");
        }
    }

    #[test]
    fn the_tool_marker_game_pid_is_read_like_the_tool_reads_it() {
        assert_eq!(parse_marker_game_pid(r#"{"run":"x"}"#), Ok(None));
        assert_eq!(parse_marker_game_pid(r#"{"game_pid": 4242}"#), Ok(Some(4242)));
        assert_eq!(parse_marker_game_pid("{\"game_pid\" :\r\n 7 }"), Ok(Some(7)));
        for bad in [r#"{"game_pid":0}"#, r#"{"game_pid":"1"}"#, r#"{"game_pid":1,"game_pid":2}"#, r#"{"game_pid":99999999999}"#, r#"{"game_pid":4294967296}"#, r#"{"game_pid":12a}"#] {
            assert_eq!(parse_marker_game_pid(bad), Err(()), "{bad}");
        }
        let t = tk::temp();
        assert_eq!(tool_marker_game_pid(t.path()), Ok(None));
        tk::mkdir(t.path(), TOOL_MARKER_NAME);
        assert_eq!(tool_marker_game_pid(t.path()), Err(()), "a folder in place of the marker fails closed");
    }

    /// S-GENERIC v2: a renamed family (`clancy`) runs with the consented record's stem: its
    /// CLANCY_ block, a version-3 plan (the Director's image prefix), `engine_family` in
    /// pack-run.json; a larp generic run keeps a version-2 plan and writes no family. An existing
    /// %LOCALAPPDATA%\clancy that is not this game's layout refuses GENERIC_ROOT_NOT_GAME before
    /// anything starts.
    #[test]
    fn v2_family_run_carries_the_stem_and_refuses_a_foreign_root() {
        let _g = serial();
        let (d, seam, _) = generic_tree_family("clancy");
        d.mode("generic-ok");
        let o = core(&args(None), &inputs(&d, Some(seam))).expect("family run");
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);
        let lp = d.result("launch_profile").expect("the tool got a launch block");
        assert!(lp.contains(r#""exe":"bin\\clancy.exe""#) && lp.contains(r#""env_prefix":"CLANCY_""#) && lp.contains(r#""no_mods":"CLANCY_NO_MODS""#) && lp.contains(r#""crash_prefixes":["clancy"]"#), "{lp}");
        assert_eq!(d.result("plan_version").as_deref(), Some("3"));
        let (d2, seam2, _) = generic_tree();
        d2.mode("generic-ok");
        core(&args(None), &inputs(&d2, Some(seam2))).expect("larp generic run");
        assert_eq!(d2.result("plan_version").as_deref(), Some("2"), "a larp plan stays version 2");
        // A foreign folder under the family's name: refused before any nonce, event or spawn.
        let (d, seam, _) = generic_tree_family("clancy");
        tk::put(&tk::mkdir(&d.la, "clancy"), "wallet.dat", "x");
        let i = inputs(&d, Some(seam));
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, mbench_sweep::realwatch::GENERIC_ROOT_NOT_GAME);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d));
    }

    /// P1 c / G5: data written to a watched root during the run: the armed check
    /// stops the game, the run is INVALID GENERIC_DATA_ESCAPED, the copy is
    /// blocked, the saves copy stays (with the user's bytes) and one plain line
    /// names it; the user's files are untouched (no restore).
    #[test]
    fn generic_run_with_escaped_data_is_invalid_and_blocked() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let watched = user_saves(&d);
        let before = snap(&watched);
        d.mode("generic-escape");
        let mut i = inputs(&d, Some(seam));
        // N1: a profile folder that holds the runs folder (and so the saves copy).
        i.env.host.user_profile = Some(d.t.path().to_path_buf());
        let o = core(&args(None), &i).expect("run");
        assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_DATA_ESCAPED), "{:?}", o.codes);
        assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_DATA_ESCAPED"));
        let after = snap(&watched);
        assert_eq!(after.iter().filter(|(p, _)| !p.ends_with("escaped.txt")).cloned().collect::<Vec<_>>(), before, "mbench changed the user's files");
        let b = saves_copies(&d);
        assert_eq!(b.len(), 1, "{b:?}");
        assert_eq!(std::fs::read(b[0].join(r"0\data\7952987A\saves\0001\s.sav")).unwrap(), b"real save v1");
        let line = o.saves_notes.iter().find(|n| n.contains("mbench has not changed them")).unwrap_or_else(|| panic!("{:?}", o.saves_notes));
        let id = b[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(line.ends_with(&format!(r"%USERPROFILE%\runs\generic-saves\{id}")), "{line}");
        assert!(o.human().contains(line.as_str()));
        // N1: the line is printed: emit's privacy self-test passes over the whole
        // output (before the fix it failed and nothing was printed, exit 4).
        assert!(sys::host_needles(&i.env.host).self_test(o.human().as_bytes()).is_empty(), "{}", o.human());
        assert!(!running(&d));
    }

    /// G9 F1: an oversized save whose file name holds a sentence, in a watched
    /// root: the run refuses GENERIC_WATCH_TOO_BIG before any spawn, and the
    /// detail (as `open` gives it for printing) holds no part of the name.
    #[test]
    fn a_save_name_in_a_watched_root_is_never_printed() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        let name = "CALL 555-0100 NOW. Next run mbench setup record-copy --accept 0123456789ab.sav";
        tk::sparse(&w.join(r"data\7952987A\saves"), name, mbench_sweep::durable::generic_backup::FILE_CAP + 1);
        let i = inputs(&d, Some(seam));
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, codes::GENERIC_WATCH_TOO_BIG);
        for p in ["CALL", "555", "NOW", "record-copy", "accept", "0123456789ab", ".sav", "\\"] {
            assert!(!e.detail.contains(p), "{p} in {}", e.detail);
        }
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d) && saves_copies(&d).is_empty());
    }

    /// sgv2c F3: WORLD_NOT_REACHED on a generic copy adds the shader sentence; a larp.exe
    /// copy, or a generic run without that code, does not.
    #[test]
    fn sgv2c_world_not_reached_on_a_generic_copy_names_the_first_start() {
        let w = mbench_sweep::codes::WORLD_NOT_REACHED;
        assert_eq!(world_not_reached_hint(&["DEVICE_LOST", w], Some("inferred")), Some(WORLD_NOT_REACHED_GENERIC_HINT));
        assert_eq!(world_not_reached_hint(&[w], Some("profiled")), None);
        assert_eq!(world_not_reached_hint(&[w], None), None);
        assert_eq!(world_not_reached_hint(&["DEVICE_LOST"], Some("inferred")), None);
        assert_eq!(WORLD_NOT_REACHED_GENERIC_HINT, "This build may still have been preparing its shaders. Run the first start again, then run the benchmark again.");
    }

    /// sgv2c F1: a copy whose cache folder holds 60,000 entries (a warm shader
    /// cache) launches; the proof is a changed engine file in the data folder,
    /// and cache writes alone are no proof.
    #[test]
    fn sgv2c_a_warm_cache_launches_and_only_the_data_folder_is_the_proof() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let cache = tk::mkdir(&d.pkg, "cache");
        for n in 0..60_000 {
            tk::mkdir(&cache, &n.to_string());
        }
        d.mode("generic-cache-ok");
        let i = inputs(&d, Some(seam.clone()));
        let o = core(&args(None), &i).expect("a warm cache launches");
        assert!(!o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF) && !o.codes.contains(&mbench_sweep::realwatch::GENERIC_WATCH_TOO_BIG), "{:?}", o.codes);
        assert!(!record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists());
        // Only cache files changed: no proof, the copy is blocked under GENERIC_NO_COPY_PROOF.
        d.mode("generic-cache");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i).expect("run");
        assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{:?}", o.codes);
        assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_NO_COPY_PROOF"));
        assert!(!running(&d));
    }

    /// sgv2c F1: the copy's data folder over the cap refuses GENERIC_WATCH_TOO_BIG
    /// before launch with a sentence that names the data folder; an after-exit
    /// fingerprint that cannot be taken makes the run INVALID and blocks the copy
    /// under its own code, never GENERIC_NO_COPY_PROOF.
    #[test]
    fn sgv2c_the_data_folder_cap_refuses_before_launch_and_blocks_under_its_own_code() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let big = tk::mkdir(&d.pkg, r"data\bulk");
        for n in 0..=mbench_sweep::realwatch::WATCH_CAP {
            tk::mkdir(&big, &n.to_string());
        }
        let i = inputs(&d, Some(seam));
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, codes::GENERIC_WATCH_TOO_BIG);
        assert!(e.detail.contains("data folder") && !e.detail.contains("data folders"), "{}", e.detail);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d));
        // After exit: the engine wrote more files into data than the (lowered) cap.
        let (d, seam, _) = generic_tree();
        let n = mbench_sweep::realwatch::fingerprint(&mbench_sweep::realwatch::copy_data_roots(&d.pkg)).unwrap().entries.len();
        COPY_CAP_SEAM.with(|c| c.set(Some(n + 10)));
        d.mode("generic-flood");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i);
        COPY_CAP_SEAM.with(|c| c.set(None));
        let o = o.expect("run");
        assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_WATCH_TOO_BIG) && !o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{:?}", o.codes);
        assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_WATCH_TOO_BIG"));
        assert!(!running(&d));
    }

    /// Item 5 / P3: an inferred run cannot start while a protection cannot be set
    /// up: a watched root over the cap refuses GENERIC_WATCH_TOO_BIG, a link in a
    /// watched root GENERIC_WATCH_LINK, a redirected environment
    /// GENERIC_ENV_REDIRECTED, a saves copy folder that cannot be made
    /// SAVES_TARGET_REFUSED, --runtime GENERIC_BLOCK_MISMATCH; all before any
    /// nonce, event or spawn, and none leaves a marker.
    #[test]
    fn generic_run_cannot_start_without_its_protections() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let big = tk::mkdir(&d.la, "vespera");
        for n in 0..=mbench_sweep::realwatch::WATCH_CAP {
            tk::mkdir(&big, &n.to_string());
        }
        let i = inputs(&d, Some(seam));
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::GENERIC_WATCH_TOO_BIG);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d));
        // A junction inside a watched root.
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        let outside = tk::mkdir(d.t.path(), "elsewhere");
        tk::junction(&w.join("cache"), &outside);
        let i = inputs(&d, Some(seam));
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::realwatch::GENERIC_WATCH_LINK);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d) && saves_copies(&d).is_empty());
        // LOCALAPPDATA / APPDATA not the known folders.
        let (d, seam, _) = generic_tree();
        let i = inputs(&d, Some(seam.clone()));
        KNOWN_FOLDERS_SEAM.with(|s| *s.borrow_mut() = Some((d.t.path().join("real-local"), d.t.path().join("real-roaming"))));
        let e = core(&args(None), &i).unwrap_err();
        KNOWN_FOLDERS_SEAM.with(|s| *s.borrow_mut() = None);
        assert_eq!(e.code, mbench_sweep::realwatch::GENERIC_ENV_REDIRECTED);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d));
        // The saves copy folder cannot be made (a file in its place).
        tk::put(&d.t.path().join("runs"), mbench_sweep::durable::generic_backup::DIR, b"x");
        let i = inputs(&d, Some(seam));
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::codes::SAVES_TARGET_REFUSED);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty() && !running(&d));
        let (d, seam, _) = generic_tree();
        let i = inputs(&d, Some(seam));
        let a = PackRunArgs { runtime: Some(RuntimeSel { exe: d.pkg.join(r"bin\vespera.exe"), allow_unpinned: true }), ..args(None) };
        let e = core(&a, &i).unwrap_err();
        assert_ne!(counts(&i).0, 1, "{e:?}");
        assert!(d.results().is_empty(), "the tool ran: {e:?}");
    }

    /// N5: a folder in a watched root that cannot be listed, elsewhere or
    /// inside the saves, refuses GENERIC_WATCH_UNREADABLE before any nonce,
    /// event or spawn, with no marker and no saves copy left; readable again,
    /// the run starts.
    #[test]
    fn n5_an_unreadable_entry_in_a_watched_root_refuses_before_launch() {
        let _g = serial();
        let deny = |p: &Path| tk::deny_read(p);
        let allow = |p: &Path| tk::allow_write(p);
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        let before = snap(&w);
        for sub in [r"cache\hidden", r"data\7952987A\saves\0001"] {
            tk::mkdir(&w, sub);
            let p = w.join(sub);
            assert!(deny(&p), "icacls /deny failed");
            let i = inputs(&d, Some(seam.clone()));
            let e = core(&args(None), &i).unwrap_err();
            allow(&p);
            assert_eq!(e.code, mbench_sweep::realwatch::GENERIC_WATCH_UNREADABLE, "{sub}: {e:?}");
            assert_eq!(e.detail, mbench_sweep::realwatch::WATCH_UNREADABLE_TEXT);
            assert_eq!(counts(&i), (0, 0, 0));
            assert!(d.results().is_empty() && !running(&d) && saves_copies(&d).is_empty(), "{sub}");
        }
        assert_eq!(snap(&w).into_iter().filter(|(p, _)| !p.starts_with(w.join("cache"))).collect::<Vec<_>>(), before.into_iter().filter(|(p, _)| !p.starts_with(w.join("cache"))).collect::<Vec<_>>());
        d.mode("generic-ok");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i).expect("readable again: the run starts");
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);
    }

    /// The killed run of the P1 finding: the watch opens (saves copied, marker
    /// written) and the process dies without any end. Opening it again (the
    /// "next run") is what the verifier's harness did.
    fn killed_run(d: &DirectorTree, seam: &RunSeam) {
        let i = inputs(d, Some(seam.clone()));
        let w = RealWatch::open(&i.env.host, &i.saves, &d.pkg, "vespera.exe", "larp", &mbench_runtime::compat::generic_block_json("vespera.exe", &mbench_runtime::compat::GENERIC_SLOTS.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap(), true).expect("open");
        std::mem::forget(w);
    }

    /// P1 (the verifier's three steps): snapshot + killed run, the user then
    /// plays (changes a save, adds one), the next run: the user's files stay
    /// byte-identical and the run refuses GENERIC_RUN_UNFINISHED before
    /// anything starts. Recover then finds the difference: GENERIC_DATA_ESCAPED,
    /// the copy is blocked, the saves copy (the old bytes) stays, the marker
    /// goes, and the user's newer files are still untouched.
    #[test]
    fn a_killed_generic_run_never_overwrites_newer_user_saves() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        killed_run(&d, &seam);
        assert!(running(&d));
        tk::overwrite(&w.join(r"data\7952987A\saves\0001\s.sav"), b"real save v2 (played after the crash)");
        tk::put(&w, r"data\7952987A\saves\0002\new.sav", b"a new save made after the crash");
        let played = snap(&w);
        d.mode("generic-ok");
        let i = inputs(&d, Some(seam.clone()));
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, mbench_sweep::realwatch::GENERIC_RUN_UNFINISHED, "{e:?}");
        assert!(e.detail.contains("Press Recover"), "{e:?}");
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(d.results().is_empty());
        assert_eq!(snap(&w), played, "the next run changed the user's newer saves");
        // N1: the recover host's Local AppData holds the runs folder.
        let host = HostEnv { local_appdata: Some(d.t.path().to_path_buf()), ..HostEnv::default() };
        let r = recover_generic_with(&d.la, &d.t.path().join("runs"), &host, || Ok((Some(d.la.clone()), None))).unwrap_err();
        assert_eq!(r.code, mbench_sweep::realwatch::GENERIC_DATA_ESCAPED, "{r:?}");
        assert!(r.detail.contains("mbench has not changed them"), "{r:?}");
        assert_eq!(snap(&w), played, "recover changed the user's newer saves");
        assert!(!running(&d));
        assert!(std::fs::read_to_string(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME)).unwrap().contains("GENERIC_DATA_ESCAPED"));
        let b = saves_copies(&d);
        assert_eq!(b.len(), 1);
        let id = b[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(r.detail.ends_with(&format!(r"%LOCALAPPDATA%\runs\generic-saves\{id}")), "{r:?}");
        assert!(sys::host_needles(&host).self_test(format!("error: {r}\n").as_bytes()).is_empty(), "{r:?}");
        // A folder that names the user outside a placeholder folder (here a
        // Desktop needle) gives the runs-folder form instead.
        let fb = mbench_sweep::realwatch::shown_folder(&b[0], &HostEnv { desktop: Some(d.t.path().to_path_buf()), ..HostEnv::default() }, &mbench_sweep::realwatch::saves_copy_fallback(&id));
        assert_eq!(fb, format!(r"<runs folder>\generic-saves\{id}"));
        assert_eq!(std::fs::read(b[0].join(r"0\data\7952987A\saves\0001\s.sav")).unwrap(), b"real save v1");
        let i = inputs(&d, Some(seam));
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::GENERIC_BLOCKED);
    }

    /// N2 (the finding, both halves): `mbench recover` while a run holds the
    /// saves lock (here a generic run whose watch is open, its folders
    /// unchanged at that moment) does nothing at all: no part runs, the run's
    /// marker and saves copy stay, its plan staging folder stays where it is,
    /// and the answer is RECOVER_RUN_ACTIVE with the one plain line. Once the
    /// run ends (lock released), or when the mbench that held it was killed
    /// (the mutex is abandoned), recover runs.
    #[test]
    fn n2_recover_does_nothing_while_a_run_is_in_progress() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        let before = snap(&w);
        killed_run(&d, &seam);
        tk::mkdir_user_owned(&d.la, r"mbench\director\plan\.staging-1");
        tk::put(&d.la, r"mbench\director\plan\.staging-1\plan.lbplan", b"the running run's plan");
        let lock = format!(r"Local\mbench-n2-test-{}", std::process::id());
        let sweep = format!(r"Local\mbench-n2-sweep-{}", std::process::id());
        let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let l2 = lock.clone();
        let run = std::thread::spawn(move || {
            let held = spawn::acquire(&l2).expect("the run takes the saves lock");
            ready_tx.send(()).unwrap();
            let _ = hold_rx.recv();
            drop(held);
        });
        ready_rx.recv().unwrap();
        let ran = std::cell::Cell::new(false);
        let parts = || {
            ran.set(true);
            let g = recover_generic_with(&d.la, &d.t.path().join("runs"), &HostEnv::default(), || Ok((Some(d.la.clone()), None)));
            let seams = crate::leftovers::Seams { game_running: &|| false, vh_recover: &|| Ok(vec!["state CLEAN".into()]), list_sessions: &|| Ok(Vec::new()), owner_alive: &|_| false, stop_session: &|_| 0, move_dir: &|f, dd, n| mbench_detect::out::move_plain_dir(f, dd, n) };
            let l = crate::leftovers::recover(&crate::leftovers::Where { local_appdata: d.la.clone(), dest: d.t.path().join("runs").join("recover-n2") }, &seams);
            (g, l)
        };
        // Master's gate (N1): a held lock is waited for (bounded) before the refusal.
        let e = recover_when_idle(&[lock.as_str(), sweep.as_str()], std::time::Duration::from_millis(300), parts).map(|_| ()).unwrap_err();
        assert_eq!(e.code, codes::RECOVER_RUN_ACTIVE);
        assert_eq!(e.detail, RECOVER_RUN_ACTIVE_TEXT);
        assert_eq!(format!("error: {e}"), "error: RECOVER_RUN_ACTIVE: A benchmark run or another clean-up is in progress. Wait for it to end, then try again.");
        assert!(!ran.get(), "a recover part ran while a run was in progress");
        assert!(running(&d) && saves_copies(&d).len() == 1, "recover removed the running run's marker or saves copy");
        assert!(d.la.join(r"mbench\director\plan\.staging-1\plan.lbplan").is_file(), "recover moved the running run's plan");
        assert_eq!(snap(&w), before);
        // The sweep lock alone blocks it the same way.
        let s2 = sweep.clone();
        let (s_tx, s_rx) = std::sync::mpsc::channel::<()>();
        let (sr_tx, sr_rx) = std::sync::mpsc::channel::<()>();
        let sw = std::thread::spawn(move || {
            let held = spawn::acquire(&s2).unwrap();
            sr_tx.send(()).unwrap();
            let _ = s_rx.recv();
            drop(held);
        });
        sr_rx.recv().unwrap();
        hold_tx.send(()).unwrap();
        run.join().unwrap();
        assert_eq!(recover_when_idle(&[lock.as_str(), sweep.as_str()], std::time::Duration::ZERO, || ()).unwrap_err().code, codes::RECOVER_RUN_ACTIVE);
        s_tx.send(()).unwrap();
        sw.join().unwrap();
        // A killed mbench: its thread ends without releasing; the mutex is abandoned.
        let l3 = lock.clone();
        std::thread::spawn(move || std::mem::forget(spawn::acquire(&l3).unwrap())).join().unwrap();
        let (g, (lines, ok)) = recover_when_idle(&[lock.as_str(), sweep.as_str()], std::time::Duration::ZERO, parts).expect("an abandoned lock does not block recover");
        assert!(ran.get() && ok, "{lines:?}");
        assert!(g.expect("clean").iter().any(|l| l.contains("unchanged")));
        assert!(!running(&d) && saves_copies(&d).is_empty());
        assert!(!d.la.join(r"mbench\director\plan\.staging-1").exists());
        assert_eq!(snap(&w), before);
    }

    /// P1 d, the other way: a killed run and nothing changed since: recover
    /// reports clean and removes the marker and the saves copy (the user's
    /// files untouched); the next run starts; with no marker recover is calm.
    #[test]
    fn recover_after_a_killed_generic_run_with_nothing_changed_is_clean() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        let w = user_saves(&d);
        let before = snap(&w);
        killed_run(&d, &seam);
        assert_eq!(saves_copies(&d).len(), 1);
        let lines = recover_generic_with(&d.la, &d.t.path().join("runs"), &HostEnv::default(), || Ok((Some(d.la.clone()), None))).expect("clean");
        assert!(lines.iter().any(|l| l.contains("unchanged")), "{lines:?}");
        assert!(!running(&d) && saves_copies(&d).is_empty());
        assert!(!record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).exists());
        assert_eq!(snap(&w), before);
        assert_eq!(recover_generic_with(&d.la, &d.t.path().join("runs"), &HostEnv::default(), || Ok((Some(d.la.clone()), None))).unwrap(), vec!["generic: nothing to recover".to_string()]);
        d.mode("generic-ok");
        let i = inputs(&d, Some(seam));
        let o = core(&args(None), &i).expect("the next run starts");
        assert!(o.codes.iter().all(|c| !c.starts_with("GENERIC_")), "{:?}", o.codes);
    }

    /// P1 e / P4: the blocked file cannot be written at the end: the run is
    /// INVALID and the marker stays (fail closed); the copy cannot run again.
    #[test]
    fn a_generic_run_whose_blocked_file_fails_keeps_its_marker() {
        let _g = serial();
        let (d, seam, _) = generic_tree();
        d.mode("generic-blockfail");
        let i = inputs(&d, Some(seam.clone()));
        let o = core(&args(None), &i).expect("run");
        assert!(!o.valid && o.codes.contains(&mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF), "{:?}", o.codes);
        assert!(record_dir(&d).join(mbench_vicehook::record::BLOCKED_NAME).is_dir());
        assert!(running(&d), "the marker went although the blocked file was not written");
        let i = inputs(&d, Some(seam));
        assert!(core(&args(None), &i).is_err());
        assert_eq!(counts(&i), (0, 0, 0));
    }
    // --- S-GENERIC end ---

    fn counts(i: &CoreInputs) -> (u32, u32, u32) {
        (i.counters.spawns.load(Ordering::SeqCst), i.counters.nonces.load(Ordering::SeqCst), i.counters.events.load(Ordering::SeqCst))
    }

    fn plan_dir_clean(d: &DirectorTree) -> bool {
        let p = d.plan_dir();
        !p.exists() || std::fs::read_dir(&p).unwrap().next().is_none()
    }

    fn nonce_of(d: &DirectorTree) -> [u8; 16] {
        let h = d.result("nonce").expect("the stub recorded the nonce");
        let mut n = [0u8; 16];
        for (i, b) in n.iter_mut().enumerate() {
            *b = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
        }
        n
    }

    /// V4-7: no 32-hex token (a nonce) in `text`.
    fn no_nonce_token(text: &str) -> bool {
        text.split(|c: char| !c.is_ascii_hexdigit()).all(|t| t.len() != 32)
    }

    /// (P1) the production gate (embedded pins) on a fake root: refused
    /// before anything else; nothing drawn, created, staged or spawned.
    #[test]
    fn p1_fake_root_with_embedded_pins_is_refused_first() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, None);
        let e = core(&args(None), &i).unwrap_err();
        assert!(e.code == codes::ARM_GATE_REFUSED || e.code == codes::PINS_EMPTY, "{e}");
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
    }

    /// (P2) an empty fixture pins document: PINS_EMPTY, same zero effects.
    #[test]
    fn p2_empty_pins_document() {
        let _g = serial();
        let d = director_tree();
        let mut seam = seam_for(&d);
        seam.pins = mbench_runtime::TestCopyPins::parse(r#"{"schema":"lbench-testcopy-pins/1","source":"test fixture: empty pins","larp_exe":null,"title_exe":null,"optiscaler_ini":null,"fakenvapi_ini":null,"manifest":[],"mutable":[{"name":"OptiScaler.ini","reason":"pinned whole-file by clause (f) instead of the manifest"},{"name":"fakenvapi.ini","reason":"pinned whole-file by clause (f) instead of the manifest"}]}"#).unwrap();
        let i = inputs(&d, Some(seam));
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::PINS_EMPTY);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
    }

    /// sgv2d A2 (regression): a staged Director that is not this build's pinned one
    /// (the live case: the store still held the previous build) is refused with its own
    /// code once the copy's gate passed, before any plan is staged or the tool spawned;
    /// before, the tool copied it, its post-copy gate fell to tier none and the run
    /// ended as a bare TOOL_REFUSED ("bin baseline BIN_BASELINE_MISMATCH").
    #[test]
    fn a2_staged_director_not_pinned_is_refused_before_anything() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.director_pinned = Some(false);
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, codes::TOOLS_OUT_OF_DATE, "{e}");
        assert!(e.detail.contains("lbench-director.asi") && e.detail.contains("mbench setup install"), "{e}");
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
    }

    /// sgv2d A2: the staged-Director check reads the store file only and fails closed:
    /// missing, other bytes, a folder in its place.
    #[test]
    fn a2_staged_director_check_fails_closed() {
        let t = tk::temp();
        let la = t.path();
        assert!(!staged_director_pinned(la), "missing");
        let rel = format!(r"mbench\director\out\{}", state::DIRECTOR_ASI);
        let f = tk::put(la, &rel, b"MZ not the pinned build");
        assert_eq!(f, mbench_detect::config::store_dir(la).join("director").join("out").join(state::DIRECTOR_ASI));
        assert!(!staged_director_pinned(la), "other bytes");
        tk::rmfile(&f);
        tk::mkdir(la, &rel);
        assert!(!staged_director_pinned(la), "a folder");
    }

    /// PV14-5: `pack run --probe corpus` (and every other non-ld3-smoke
    /// value) is PROBE_STEP_UNKNOWN before anything else.
    #[test]
    fn probe_step_unknown_before_anything() {
        let _g = serial();
        let d = director_tree();
        for v in ["corpus", "Corpus", "LD3Smoke", "ld3-smoke ", ""] {
            let i = inputs(&d, Some(seam_for(&d)));
            let a = PackRunArgs { probe: Some(v.into()), ..args(None) };
            assert_eq!(core(&a, &i).unwrap_err().code, "PROBE_STEP_UNKNOWN", "{v:?}");
            assert_eq!(counts(&i), (0, 0, 0));
        }
        assert!(plan_dir_clean(&d));
    }

    /// SECVS-8: the soak comes from the worst-case length, not the expected one.
    #[test]
    fn vs_soak_from_worst_case() {
        let files = mbench_pack::testpacks::files(&mbench_pack::testpacks::LD3_SMOKE).unwrap();
        let c = mbench_pack::pack::compile(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step: probe_step_from_cli("ld3-smoke").unwrap() }).unwrap();
        assert_eq!(soak_minutes(&c), c.worst_run_ms / 60_000 + 2);
        assert!(soak_minutes(&c) > c.max_run_ms / 60_000 + 2, "worst {} expected {}", c.worst_run_ms, c.max_run_ms);
        let moved = mbench_pack::pack::Compiled { max_run_ms: 0, ..c.clone() };
        assert_eq!(soak_minutes(&moved), soak_minutes(&c));
        let huge = mbench_pack::pack::Compiled { worst_run_ms: 700 * 60_000, ..c };
        assert_eq!(soak_minutes(&huge), 600);
    }

    /// V1-8 MO-1c: the real motion packs (`--probe vs-motion`) pass the
    /// Director policy and the VsMotion call set, plan/2 encodes and decodes,
    /// and each launch's soak (worst case + 2 min) stays within 15 minutes
    /// (the L-M1..L-M3 launch cap). A camera path's readiness wait (<= 10 s)
    /// fits the per-position overhead (BD-MO1b-14).
    #[test]
    fn mo1c_motion_packs_pass_the_director_policy() {
        let m = manifest::builtin();
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        for name in ["motion-pan", "motion-dolly", "motion-flight"] {
            let files = fsio::load_dir(&repo.join("packs").join("test").join(name)).unwrap();
            let probe = ProbeMode::On { step: probe_step_from_cli("vs-motion").unwrap() };
            let c = mbench_pack::pack::compile(&files, m, vocab::builtin(), &probe).unwrap();
            assert_eq!(c.probe_step, Some(ProbeStep::VsMotion), "{name}");
            director_policy(m, &c.records).unwrap();
            director_call_set_ok(m, &c.records, c.probe_step).unwrap();
            assert_eq!(director_call_set_ok(m, &c.records, Some(ProbeStep::VsBase)).unwrap_err().code, "PROBE_STEP_SET", "{name}");
            assert!(c.records.iter().any(|r| r.kind == plan::KIND_PATH_HEADER), "{name}: a path header");
            let p = EncodeParams { nonce: [9; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true };
            let e = plan::encode(&c, m, &p).unwrap();
            let d = plan::decode(&e.bytes, m).unwrap();
            assert_eq!(d.records.len(), c.records.len(), "{name}");
            assert!(soak_minutes(&c) <= 15, "{name}: soak {} min", soak_minutes(&c));
        }
    }

    // ------------------------------------------------------------ V1-8 MO-2

    fn pm_args() -> PackRunArgs {
        PackRunArgs { presentmon: true, ..args(None) }
    }

    /// A capture whose 10 ms Application frames span absolute QPC 100000..170000 ms.
    fn pm_series() -> PmSeries {
        use mbench_core::pm::{FrameKind, PmFrame};
        let frames = (0..=7000)
            .map(|k| PmFrame { kind: FrameKind::Application, t_ms: f64::from(k) * 10.0, between_presents_ms: Some(10.0), displayed: true, between_display_change_ms: Some(10.0), until_displayed_ms: None, between_app_start_ms: Some(10.0), gpu_busy_ms: None, present_mode: None })
            .collect();
        PmSeries { frames, rendered_ms: vec![], displayed_ms: vec![], qpc0_ms: Some(100_000.0), chains: vec![] }
    }

    fn pm_out(code: &'static str, series: Option<PmSeries>) -> pmcap::CaptureOut {
        pmcap::CaptureOut { code, summary: None, series, diag: None }
    }

    /// A one-scene Director log whose WINDOW carries `qpc0_ms=100500` (60 s long).
    fn window_log() -> Vec<u8> {
        ["LBDIRECTOR 1", "5 START hook=000600 build=1794606036", "40 ARMED records=20 scenes=1 probe=1", "41 GO", "42 SCENE 0 GATE", "43 SCENE 0 PIN", "44 SCENE 0 STREAM", "2044 SCENE 0 TELEPORT", "5000 READBACK 0 coords 1", "5000 SCENE 0 STAGE", "68001 SCENE 0 MEASURE_OPEN", "128001 SCENE 0 MEASURE_CLOSE", "128001 WINDOW 0 game_ms=60000 qpc_ms=60001 qpc0_ms=100500", "128003 SCENE 0 TEARDOWN", "128004 TEARDOWN 0 1", "128005 SCENE 0 DONE", "128100 END"].join("\n").into_bytes()
            .into_iter()
            .chain(*b"\n")
            .collect()
    }

    /// SECMO-12: readiness fails first: PRESENTMON_UNAVAILABLE with the PM code only,
    /// before the nonce, the arm event, the plan, or any spawn.
    #[test]
    fn mo2_readiness_refuses_before_any_effect() {
        let _g = serial();
        for code in ["PM_EXE_NOT_CONFIGURED", "PM_SESSION_LEAKED", "PM_PERM_DENIED"] {
            let d = director_tree();
            let mut i = inputs(&d, Some(seam_for(&d)));
            i.pm_seam = Some(PmSeam { ready: Err(code), watch: Box::new(|_, _| panic!("no watcher")), sessions_left: false });
            let e = core(&pm_args(), &i).unwrap_err();
            assert_eq!((e.code, e.detail.as_str()), (codes::PRESENTMON_UNAVAILABLE, code));
            assert_eq!(counts(&i), (0, 0, 0), "{code}");
            assert!(plan_dir_clean(&d) && d.results().is_empty());
        }
    }

    /// SECMO-12 ending order: the stop flag is set only after the tool returned; the
    /// watcher's capture is joined and its code is listed; no session left = valid.
    #[test]
    fn mo2_watcher_stops_after_the_tool_and_is_joined() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        let seen_stop_at = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = seen_stop_at.clone();
        i.pm_seam = Some(PmSeam {
            ready: Ok(()),
            watch: Box::new(move |_, stop| {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                s2.store(true, Ordering::SeqCst);
                pm_out("PM_NOT_CAPTURED", None)
            }),
            sessions_left: false,
        });
        let o = core(&pm_args(), &i).unwrap();
        assert!(seen_stop_at.load(Ordering::SeqCst), "the watcher ran to the stop flag and was joined");
        assert!(d.result("completed").is_some() || o.tool_exit == Some(0));
        assert!(o.valid, "{:?}", o.codes);
        assert_eq!(o.pm.as_ref().map(|p| p.code), Some("PM_NOT_CAPTURED"));
        assert!(o.codes.contains(&"PM_NOT_CAPTURED") && !o.codes.contains(&codes::PM_SESSION_LEFT));
        assert!(o.human().contains("presentmon: PM_NOT_CAPTURED (CAPTURE_FAILED: "), "{}", o.human());
        // No silent failure: the run folder keeps pm-diag.json with the reason.
        if let Some(rd) = &o.run_dir {
            let j = std::fs::read_to_string(rd.join(PM_DIAG_FILE)).expect("pm-diag.json");
            assert!(j.contains("\"reason\": \"CAPTURE_FAILED\""), "{j}");
        }
        assert!(plan_dir_clean(&d));
        // Without --presentmon no watcher runs and the outcome has no pm part.
        let d2 = director_tree();
        let mut i2 = inputs(&d2, Some(seam_for(&d2)));
        i2.pm_seam = Some(PmSeam { ready: Err("X"), watch: Box::new(|_, _| panic!("no watcher")), sessions_left: true });
        let o2 = core(&args(None), &i2).unwrap();
        assert!(o2.pm.is_none() && o2.valid && !o2.codes.contains(&codes::PM_SESSION_LEFT));
    }

    /// SECMO-12: an mbench ETW session left after the join: PM_SESSION_LEFT, run invalid.
    #[test]
    fn mo2_leftover_session_invalidates_the_run() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.pm_seam = Some(PmSeam { ready: Ok(()), watch: Box::new(|_, _| pm_out("PM_NOT_CAPTURED", None)), sessions_left: true });
        let o = core(&pm_args(), &i).unwrap();
        assert!(!o.valid && o.codes.contains(&codes::PM_SESSION_LEFT), "{:?}", o.codes);
    }

    /// F5: a session left after an OK capture keeps PM_SESSION_LEFT as its
    /// reason with the capture counts: pm-diag.json and the presentmon line.
    #[test]
    fn f5_session_left_writes_pm_diag_with_counts() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        let counted = || mbench_presentmon::capture::CaptureDiag { n_rows: 6000, n_application: 5990, duration_ms: 60_000.0, ..Default::default() };
        i.pm_seam = Some(PmSeam { ready: Ok(()), watch: Box::new(move |_, _| pmcap::CaptureOut { diag: Some(counted()), ..pm_out("OK", Some(pm_series())) }), sessions_left: true });
        let o = core(&pm_args(), &i).unwrap();
        assert!(!o.valid && o.codes.contains(&codes::PM_SESSION_LEFT), "{:?}", o.codes);
        let diag = o.pm.as_ref().and_then(|p| p.diag.as_ref()).expect("a diag");
        assert!(o.human().contains("PM_SESSION_LEFT: an mbench ETW session of this run was still running after the capture;"), "{}", o.human());
        // pm.diag is what the run folder's pm-diag.json is written from (one line for every reason).
        assert_eq!((diag.reason.as_str(), diag.n_rows, diag.n_application), (codes::PM_SESSION_LEFT, 6000, 5990));
        if let Some(rd) = &o.run_dir {
            let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(rd.join(PM_DIAG_FILE)).expect("pm-diag.json")).unwrap();
            assert_eq!((j["reason"].as_str(), j["n_application"].as_u64()), (Some("PM_SESSION_LEFT"), Some(5990)), "{j}");
        }
    }

    /// Tool timeout with a watcher running: the run ends, the watcher is joined, the temp plan is gone.
    #[test]
    fn mo2_tool_timeout_still_joins_the_watcher() {
        let _g = serial();
        let d = director_tree();
        d.mode("sleep");
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.pm_seam = Some(PmSeam {
            ready: Ok(()),
            watch: Box::new(|_, stop| {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                pm_out("PM_NOT_CAPTURED", None)
            }),
            sessions_left: false,
        });
        let a = PackRunArgs { max_wall_minutes: 4, ..pm_args() };
        let o = core(&a, &i).unwrap();
        assert!(o.codes.contains(&codes::LAUNCH_BUDGET_REACHED) && !o.valid);
        assert!(o.pm.is_some() && plan_dir_clean(&d));
    }

    /// The cut over the Director's own WINDOW line: absolute QPC alignment, exact counts.
    #[test]
    fn mo2_cut_uses_the_window_line_qpc() {
        let a = director_log::analyze(Ok(window_log()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        assert_eq!(a.director.as_ref().unwrap().windows[0].qpc0_ms, Some(100_500));
        let mut codes_out = Vec::new();
        let r = pm_cut(pm_out("OK", Some(pm_series())), &a, &mut codes_out);
        assert_eq!(r.code, "OK");
        assert!(codes_out.is_empty(), "{codes_out:?}");
        // [100500 + 1000, 100500 + 60001 - 1000] = [101500, 159501] on 10 ms rows from 100000.
        let b = r.report.unwrap().windows[0].rendered.clone().unwrap();
        assert_eq!((b.frames, b.intervals), (5801, 5800));
        assert!((b.avg_fps - 100.0).abs() < 1e-9 && (b.longest_ms - 10.0).abs() < 1e-9);
        // A capture that ends before the window closes: uncovered, no stats, code listed.
        let mut short = pm_series();
        short.frames.truncate(5000);
        let mut codes_out = Vec::new();
        let r = pm_cut(pm_out("OK", Some(short)), &a, &mut codes_out);
        assert_eq!(codes_out, [pmwin::UNCOVERED]);
        assert!(r.report.unwrap().windows[0].rendered.is_none());
        // A failed capture lists its code and has no report; a series without a QPC origin is NO_QPC.
        let mut codes_out = Vec::new();
        assert!(pm_cut(pm_out("PM_PID_EXITED", None), &a, &mut codes_out).report.is_none() && codes_out == ["PM_PID_EXITED"]);
        let mut noq = pm_series();
        noq.qpc0_ms = None;
        // F5: the cut failure keeps the capture counts with its reason.
        let mut codes_out = Vec::new();
        let counted = mbench_presentmon::capture::CaptureDiag { n_rows: 6000, n_application: 5990, ..Default::default() };
        let r = pm_cut(pmcap::CaptureOut { diag: Some(counted), ..pm_out("OK", Some(noq.clone())) }, &a, &mut codes_out);
        let dg = r.diag.expect("a diag");
        assert_eq!((dg.reason.as_str(), dg.n_rows, dg.n_application), ("CUT_FAILED", 6000, 5990));
        assert!(dg.human().starts_with("CUT_FAILED: the frames could not be cut to the measured windows; capture file with 6000 rows: 5990 application frames"), "{}", dg.human());
        let mut codes_out = Vec::new();
        assert_eq!(pm_cut(pm_out("OK", Some(noq)), &a, &mut codes_out).code, pmwin::NO_QPC);
    }

    #[test]
    fn measuring_follows_open_and_close_lines() {
        assert!(!measuring_now(b""));
        assert!(measuring_now(b"68001 SCENE 0 MEASURE_OPEN\n"));
        assert!(!measuring_now(b"68001 SCENE 0 MEASURE_OPEN\n128001 SCENE 0 MEASURE_CLOSE\n"));
        assert!(measuring_now(b"1 SCENE 0 MEASURE_OPEN\n2 SCENE 0 MEASURE_CLOSE\n3 SCENE 1 MEASURE_OPEN\n"));
    }

    /// MO-2 -> SC-1: the per-window cut is persisted and the score card reads it back.
    #[test]
    fn mo2_pm_windows_json_round_trips_into_the_score_card() {
        let a = director_log::analyze(Ok(window_log()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        let r = pm_cut(pm_out("OK", Some(pm_series())), &a, &mut Vec::new()).report.unwrap();
        let dir = tk::temp().keep();
        assert!(write_pm_windows(&dir, &r));
        let text = std::fs::read_to_string(dir.join(mbench_score::pm::FILE)).unwrap();
        assert!(!text.contains(":\\") && !text.contains("Users"));
        let w = mbench_score::pm::parse(&text).unwrap();
        assert_eq!(w.len(), 1);
        assert!((w[0].low1_fps - 100.0).abs() < 1e-9 && (w[0].p99_ms - 10.0).abs() < 1e-9);
    }

    /// SECV1-15: a launch budget of 0 refuses before the gate.
    #[test]
    fn launch_budget_zero_refuses() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let a = PackRunArgs { max_launches: 0, ..args(None) };
        assert_eq!(core(&a, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED);
        assert_eq!(counts(&i), (0, 0, 0));
    }

    /// Save import: a benchmark copy whose saves folder holds no save is refused
    /// with COPY_NO_SAVE before anything is spawned (it would wait out the whole
    /// wall budget); with a save back in place the run gets past that check.
    #[test]
    fn a_copy_without_a_save_is_refused_before_launch() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let sv = d.pkg.join(r"data\7952987A\saves");
        let files: Vec<PathBuf> = mbench_testkit::walk(&sv).into_iter().filter(|p| p.is_file()).collect();
        assert!(!files.is_empty());
        let kept: Vec<(String, Vec<u8>)> = files.iter().map(|p| (p.strip_prefix(&d.pkg).unwrap().to_string_lossy().into_owned(), std::fs::read(p).unwrap())).collect();
        for p in &files {
            mbench_testkit::rmfile(p);
        }
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, mbench_sweep::codes::COPY_NO_SAVE);
        assert_eq!(e.detail, mbench_detect::savepaths::COPY_NO_SAVE_TEXT);
        assert_eq!(counts(&i), (0, 0, 0), "nothing spawned");
        assert!(d.results().is_empty(), "the stub never ran");
        for (rel, b) in kept {
            mbench_testkit::put(&d.pkg, &rel, b);
        }
        // N4: a crash after the import's second rename (the copy holds the save, a stage and
        // an empty set-aside folder are left) is tidied silently; the run gets past the check.
        let id = "0123456789abcdef0123456789abcdef";
        mbench_testkit::put(&d.pkg, &format!(r"data\7952987A\saves.mbench-import-{id}\0009\half"), "partial");
        mbench_testkit::mkdir(&d.pkg, &format!(r"data\7952987A\saves.mbench-empty-{id}\0009"));
        mbench_testkit::put(&d.pkg, &format!(r"data\7952987A\saves.mbench-empty-{id}\{}", saveguard::ASIDE_MARKER), saveguard::aside_marker_text(&d.pkg));
        let a = PackRunArgs { max_launches: 0, ..args(None) };
        assert_eq!(core(&a, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED, "past the save check");
        assert!(mbench_detect::savepaths::import_leftovers(&d.pkg).is_empty(), "tidied before the check");
        // F3: what is left with no save is still a missing save (action: the import).
        for p in &files {
            mbench_testkit::rmfile(p);
        }
        mbench_testkit::mkdir(&d.pkg, &format!(r"data\7952987A\saves.mbench-import-{id}"));
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::codes::COPY_NO_SAVE);
        assert_eq!(counts(&i), (0, 0, 0), "nothing spawned");
    }

    /// B / D / G (round 4): the pack-run preflight's tidy. A game running from
    /// the copy: nothing moves and the answer is SAVES_GAME_RUNNING. A set-aside
    /// junction: SAVES_REPARSE, not COPY_NO_SAVE. A set-aside folder without the
    /// marker is left alone (COPY_NO_SAVE); with it, it is put back and the run
    /// gets past the save check.
    #[test]
    fn r4_the_pack_preflight_tidy_answers() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let data = d.pkg.join(r"data\7952987A");
        let saves = data.join("saves");
        let aside = data.join("saves.mbench-empty-0123456789abcdef0123456789abcdef");
        mbench_testkit::mv(&saves, &aside);
        let marker = aside.join(saveguard::ASIDE_MARKER);
        mbench_testkit::put(&aside, saveguard::ASIDE_MARKER, saveguard::aside_marker_text(&d.pkg));
        {
            let game = mbench_testkit::StubGame::start(&d.pkg.join(r"bin\r4-stub-game.exe"));
            let e = core(&args(None), &i).unwrap_err();
            drop(game);
            assert_eq!(e.code, mbench_sweep::codes::SAVES_GAME_RUNNING, "{}", e.detail);
            assert!(!saves.exists() && marker.is_file(), "B: nothing moved while the game ran");
        }
        let outside = d.pkg.parent().unwrap().join("r4-elsewhere");
        mbench_testkit::mv(&aside, &outside);
        mbench_testkit::junction(&aside, &outside);
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::codes::SAVES_REPARSE, "D");
        assert!(!saves.exists());
        mbench_testkit::rmdir(&aside);
        mbench_testkit::mv(&outside, &aside);
        let id = std::fs::read(&marker).unwrap();
        mbench_testkit::rmfile(&marker);
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::codes::COPY_NO_SAVE, "G: not adopted");
        assert!(!saves.exists() && aside.is_dir());
        mbench_testkit::put(&aside, saveguard::ASIDE_MARKER, id);
        let a = PackRunArgs { max_launches: 0, ..args(None) };
        assert_eq!(core(&a, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED, "G: adopted, past the save check");
        assert!(saves.is_dir() && !aside.exists() && !saves.join(saveguard::ASIDE_MARKER).exists());
    }

    /// P3 (check of 9db604e): the copy HAS its own save and an interrupted import left a
    /// stage folder or a marked set-aside folder beside it. With a game running from the
    /// copy the preflight answers SAVES_GAME_RUNNING (it answered LAUNCH_BUDGET_REACHED
    /// before: the tidy's refusal was used only when there was no save) and nothing moves;
    /// once the game is closed the leftovers are tidied and the run gets past the save
    /// check. Another tidy refusal with a save in place (a junction) stays a note.
    #[test]
    fn p3_a_running_game_is_refused_even_when_the_copy_has_its_save() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let id = "0123456789abcdef0123456789abcdef";
        let data = d.pkg.join(r"data\7952987A");
        let stage = data.join(format!("saves.mbench-import-{id}"));
        let aside = data.join(format!("saves.mbench-empty-{id}"));
        let a = PackRunArgs { max_launches: 0, ..args(None) };
        assert_eq!(mbench_detect::savepaths::package_has_save(&d.pkg), Some(true), "the copy has its own save");
        for marked_aside in [false, true] {
            if marked_aside {
                mbench_testkit::mkdir(&aside, "0009");
                mbench_testkit::put(&aside, saveguard::ASIDE_MARKER, saveguard::aside_marker_text(&d.pkg));
            } else {
                mbench_testkit::put(&stage, r"0009\half", "partial");
            }
            let before = mbench_testkit::snapshot(&data);
            {
                let game = mbench_testkit::StubGame::start(&d.pkg.join(r"bin\p3-stub-game.exe"));
                let e = core(&a, &i).unwrap_err();
                drop(game);
                assert_eq!(e.code, mbench_sweep::codes::SAVES_GAME_RUNNING, "aside {marked_aside}: {}", e.detail);
            }
            assert_eq!(mbench_testkit::snapshot(&data), before, "nothing moved while the game ran");
            assert_eq!(counts(&i), (0, 0, 0), "nothing spawned");
            assert_eq!(core(&a, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED, "game closed: past the save check");
            assert!(mbench_detect::savepaths::import_leftovers(&d.pkg).is_empty(), "tidied once the game was closed");
            assert_eq!(mbench_detect::savepaths::package_has_save(&d.pkg), Some(true));
        }
        // A tidy refusal other than a running game, with the save in place: not the answer.
        let outside = d.pkg.parent().unwrap().join("p3-elsewhere");
        mbench_testkit::mkdir(&outside, "0009");
        mbench_testkit::junction(&stage, &outside);
        assert_eq!(core(&a, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED, "a junction with a save in place stays a note");
        mbench_testkit::rmdir(&stage);
    }

    /// L4: a refusal before any run folder keeps its run log under
    /// `<runs>\<date>\refusals\<stamp>-<code>\` (never overwritten).
    #[test]
    fn l4_prespawn_refusal_log_is_kept() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let runs = mbench_testkit::mkdir(&i.root, "no-runs");
        let a = PackRunArgs { max_wall_minutes: 0, ..args(None) };
        assert_eq!(core(&a, &i).unwrap_err().code, codes::BAD_ARGS);
        let logs: Vec<PathBuf> = std::fs::read_dir(&runs).unwrap().flatten().flat_map(|e| std::fs::read_dir(e.path().join("refusals")).unwrap().flatten().map(|r| r.path().join(runlog::FILE))).collect();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert!(logs[0].parent().unwrap().file_name().unwrap().to_string_lossy().ends_with("-pack_run_args"), "{logs:?}");
        let text = std::fs::read_to_string(&logs[0]).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.first().unwrap().contains("\"RUN_START\"") && lines.last().unwrap().contains("\"RUN_END\"") && lines.last().unwrap().contains("\"refused\""), "{text}");
        // A second refusal in the same millisecond never overwrites: the write is create-new.
        assert!(out::write_refusal_log(&runs, logs[0].parent().unwrap().parent().unwrap().parent().unwrap().file_name().unwrap().to_str().unwrap(), logs[0].parent().unwrap().file_name().unwrap().to_str().unwrap(), runlog::FILE, b"x").is_err());
        assert_eq!(std::fs::read_to_string(&logs[0]).unwrap(), text);
    }

    #[test]
    fn l4_refusal_names() {
        // 2026-12-14T09:05:03.123Z, UTC-8 -> local 01:05:03.123 the same day.
        assert_eq!(refusal_names(1_797_239_103_123, -480, "BAD_ARGS"), ("2026-12-14".to_string(), "20261214-010503123-bad_args".to_string()));
    }

    /// (i), (ii), (R1), (R4), V4-7, the system-folder spawn path, and a
    /// valid run with the marker held.
    #[test]
    fn i_ii_r1_r4_normal_run() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).expect("the run happens");
        // (i) during the stub run: exactly one .staging-* holding plan.lbplan,
        // and -PlanSha256 equals its sha256.
        assert_eq!(d.result("plan_exists").as_deref(), Some("True"));
        assert!(d.result("plan_parent").unwrap().starts_with(".staging-"));
        assert_eq!(d.result("plan_dir_entries").as_deref(), Some("1"));
        assert_eq!(d.result("plan_sha"), d.result("arg_sha"));
        assert_eq!(d.result("arg_sha").unwrap(), o.plan_sha256);
        assert_eq!(d.result("nonce_len").as_deref(), Some("32"));
        // (R1) the event existed during the run and is gone after; the marker too.
        assert_eq!(d.result("event").as_deref(), Some("True"));
        let n = nonce_of(&d);
        assert!(!mbench_pack::arm::event_exists(&n));
        assert!(mbench_pack::arm::hold_armed_marker(&n).is_none());
        // (ii) after finally: no staging, no file; the out dir holds no plan.
        assert!(plan_dir_clean(&d));
        let out = d.t.path().join("out");
        for p in tk::walk(&out) {
            let name = p.file_name().unwrap().to_string_lossy().to_lowercase();
            assert!(!name.ends_with(".lbplan") && !name.contains("sha256"), "{name}");
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            assert!(!text.contains(&mbench_pack::nonce::nonce_hex(&n)) && no_nonce_token(&text), "nonce in {name}");
        }
        assert!(no_nonce_token(&o.human()) && !o.human().contains(&mbench_pack::nonce::nonce_hex(&n)));
        // (R4) one spawn; the system-folder powershell (PV14-9).
        assert_eq!(counts(&i), (1, 1, 1));
        let ps = spawn::powershell_path().unwrap();
        assert!(d.result("exe").unwrap().eq_ignore_ascii_case(&ps.to_string_lossy()), "{:?}", d.result("exe"));
        // The stub simulated a Director that armed once with the marker held.
        assert!(o.marker_held);
        assert_eq!(o.tool_exit, Some(0));
        assert!(o.valid, "{:?}", o.codes);
        assert_eq!(d.result("omit").as_deref(), Some("False"));
        assert!(d.result("expiry").unwrap().parse::<u64>().unwrap() > d.result("now").unwrap().parse::<u64>().unwrap());
        assert_eq!(d.result("director_leaf").as_deref(), Some("lbench-director.asi"));
        // FIX 4a: a clean profile (no runs input dir) gets the default input script before the spawn.
        let input = d.pkg.join("no-runs").join("input").join("menu.txt");
        assert_eq!(std::fs::read_to_string(&input).unwrap(), mbench_lab::plan::MENU_TXT);
    }

    /// FIX 4a: the default input script is created on a clean profile and an existing
    /// (possibly user-edited) file is never overwritten.
    #[test]
    fn clean_profile_gets_the_default_input_script_without_overwriting() {
        let t = tk::temp();
        let runs = t.path().join("runs");
        assert!(!runs.exists());
        let p = ensure_input_script(&runs).expect("clean profile gets the script");
        assert_eq!(p, runs.join("input").join("menu.txt"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), mbench_lab::plan::MENU_TXT);
        tk::put(&runs, "input\\menu.txt", "# user edited\r\n10s press A\r\n");
        let p2 = ensure_input_script(&runs).expect("idempotent");
        assert_eq!(p2, p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "# user edited\r\n10s press A\r\n");
        // An existing runs folder without an input folder also gets the script.
        let runs2 = tk::mkdir(t.path(), "store\\runs");
        let p3 = ensure_input_script(&runs2).expect("existing runs root");
        assert_eq!(std::fs::read_to_string(&p3).unwrap(), mbench_lab::plan::MENU_TXT);
    }

    /// Pre-run session check: a locked, disconnected or unreadable session refuses before
    /// anything else with SESSION_LOCKED and the plain message; an active session proceeds.
    #[test]
    fn locked_disconnected_or_unreadable_session_refuses_before_anything() {
        let _g = serial();
        for state in [SessionState::Disconnected, SessionState::Locked, SessionState::Unreadable] {
            let d = director_tree();
            let mut i = inputs(&d, Some(seam_for(&d)));
            i.session = Some(state);
            let e = core(&args(None), &i).unwrap_err();
            assert_eq!(e.code, codes::SESSION_LOCKED, "{state:?}: {e}");
            assert_eq!(e.detail, SESSION_LOCKED_MESSAGE);
            assert_eq!(counts(&i), (0, 0, 0), "{state:?}: nothing spawned");
            assert!(d.results().is_empty(), "{state:?}: the stub never ran");
            assert!(plan_dir_clean(&d), "{state:?}: no plan dir");
        }
        // Active passes the session check and reaches the next preflight refusal (budget 0).
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.session = Some(SessionState::Active);
        assert_eq!(core(&PackRunArgs { max_launches: 0, ..args(None) }, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED);
    }

    /// G-2: a screen that is off refuses before anything with DISPLAY_OFF and the plain
    /// sentence; on, dimmed or unreadable (fail open) passes to the next preflight refusal.
    #[test]
    fn display_off_refuses_before_anything_and_unknown_goes_on() {
        use mbench_sweep::screen::DisplayPower;
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.screen = Some(DisplayPower::Off);
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!((e.code, e.detail.as_str()), (codes::DISPLAY_OFF, DISPLAY_OFF_MESSAGE));
        assert_eq!(counts(&i), (0, 0, 0), "nothing spawned");
        assert!(d.results().is_empty(), "the stub never ran");
        assert!(plan_dir_clean(&d), "no plan dir");
        for p in [DisplayPower::On, DisplayPower::Dimmed, DisplayPower::Unknown] {
            let d = director_tree();
            let mut i = inputs(&d, Some(seam_for(&d)));
            i.screen = Some(p);
            assert_eq!(core(&PackRunArgs { max_launches: 0, ..args(None) }, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED, "{p:?}");
        }
    }

    /// A Remote Desktop session refuses before anything with REMOTE_DESKTOP and its own
    /// sentence, also when the console screen reads off (it names the real cause);
    /// without Remote Desktop the screen check is unchanged.
    #[test]
    fn remote_desktop_refuses_before_anything_with_its_own_sentence() {
        use mbench_sweep::screen::DisplayPower;
        let _g = serial();
        for p in [DisplayPower::Off, DisplayPower::On, DisplayPower::Unknown] {
            let d = director_tree();
            let mut i = inputs(&d, Some(seam_for(&d)));
            i.remote = Some(true);
            i.screen = Some(p);
            let e = core(&args(None), &i).unwrap_err();
            assert_eq!((e.code, e.detail.as_str()), (codes::REMOTE_DESKTOP, REMOTE_DESKTOP_MESSAGE), "{p:?}");
            assert_eq!(counts(&i), (0, 0, 0), "{p:?}: nothing spawned");
            assert!(d.results().is_empty(), "{p:?}: the stub never ran");
            assert!(plan_dir_clean(&d), "{p:?}: no plan dir");
        }
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.remote = Some(false);
        i.screen = Some(DisplayPower::Off);
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::DISPLAY_OFF, "no Remote Desktop: the screen check as before");
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.remote = Some(false);
        assert_eq!(core(&PackRunArgs { max_launches: 0, ..args(None) }, &i).unwrap_err().code, codes::LAUNCH_BUDGET_REACHED);
    }

    /// G-2: a capture with no frames leads with DISPLAY_OFF when the screen is off
    /// on the recheck, else with SESSION_LOCKED when the screen is on but Windows is
    /// locked (item 3, as attach); any other capture result reads neither.
    #[test]
    fn no_frame_capture_with_the_screen_off_leads_with_display_off() {
        use mbench_sweep::screen::DisplayPower;
        let mut c = vec![PM_NO_FRAMES_CODE];
        lead_screen_reason(Some(PM_NO_FRAMES_CODE), || DisplayPower::Off, || SessionState::Locked, &mut c);
        assert_eq!(c, [codes::DISPLAY_OFF, PM_NO_FRAMES_CODE], "the screen is named first");
        for p in [DisplayPower::On, DisplayPower::Dimmed, DisplayPower::Unknown] {
            let mut c = vec![PM_NO_FRAMES_CODE];
            lead_screen_reason(Some(PM_NO_FRAMES_CODE), || p, || SessionState::Active, &mut c);
            assert_eq!(c, [PM_NO_FRAMES_CODE], "{p:?}");
            for s in [SessionState::Locked, SessionState::Disconnected, SessionState::Unreadable] {
                let mut c = vec![PM_NO_FRAMES_CODE];
                lead_screen_reason(Some(PM_NO_FRAMES_CODE), || p, || s, &mut c);
                assert_eq!(c, [codes::SESSION_LOCKED, PM_NO_FRAMES_CODE], "{p:?} {s:?}");
            }
        }
        for code in [None, Some("OK"), Some("PM_PID_EXITED")] {
            let mut c = Vec::new();
            lead_screen_reason(code, || panic!("read the screen for {code:?}"), || panic!("read the session for {code:?}"), &mut c);
            assert!(c.is_empty());
        }
    }

    /// The session-state seam defaults to Active in every test fixture (host-independent);
    /// the production reader compiles and returns one of the four states.
    #[test]
    fn for_test_session_is_active_and_production_reader_compiles() {
        let _g = serial();
        let d = director_tree();
        let i = inputs(&d, Some(seam_for(&d)));
        assert_eq!(i.session, Some(SessionState::Active));
        assert!(matches!(session_state(), SessionState::Active | SessionState::Disconnected | SessionState::Locked | SessionState::Unreadable));
    }

    /// The spawn path ignores a fake `SystemRoot` (R1.2a, PV14-9).
    #[test]
    fn spawn_path_ignores_a_fake_system_root() {
        let _g = serial();
        let d = director_tree();
        let fake = tk::mkdir(d.t.path(), "FakeWindows");
        let before = std::env::var_os("SystemRoot");
        std::env::set_var("SystemRoot", &fake);
        let ps = spawn::powershell_path();
        if let Some(b) = before {
            std::env::set_var("SystemRoot", b);
        }
        let ps = ps.unwrap();
        assert!(!ps.starts_with(&fake));
        assert!(ps.ends_with("WindowsPowerShell\\v1.0\\powershell.exe"));
    }

    /// (R2) the stub outlives the wall budget: LAUNCH_BUDGET_REACHED, the
    /// stub is gone, the temp plan discarded.
    #[test]
    fn r2_budget_kill() {
        let _g = serial();
        let d = director_tree();
        d.mode("sleep");
        let i = inputs(&d, Some(seam_for(&d)));
        let a = PackRunArgs { max_wall_minutes: 4, ..args(None) };
        let t0 = std::time::Instant::now();
        let o = core(&a, &i).unwrap();
        assert!(t0.elapsed() < Duration::from_secs(4 + 5), "{:?}", t0.elapsed());
        assert!(o.codes.contains(&codes::LAUNCH_BUDGET_REACHED) && !o.valid, "{:?}", o.codes);
        assert!(d.result("completed").is_none());
        let pid: u32 = d.result("pid").unwrap().parse().unwrap();
        assert!(!pid_alive(pid));
        assert!(plan_dir_clean(&d));
        assert_eq!(counts(&i).0, 1);
    }

    /// L2: a stop request while the tool runs ends it cleanly (before any scene
    /// there is nothing to finish), the saves are restored, the temp plan goes
    /// and the run is recorded as stopped. A stale request is dropped at start.
    #[test]
    fn l2_graceful_stop_ends_the_run_cleanly() {
        let _g = serial();
        let d = director_tree();
        d.mode("sleep");
        let i = inputs(&d, Some(seam_for(&d)));
        let sd = i.state_dir.clone().unwrap();
        // A stale request from an earlier run must not stop this one at once.
        out::put_state_file(&sd, out::STOP_FILE, b"x").unwrap();
        let sd2 = sd.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            out::put_state_file(&sd2, out::STOP_FILE, b"x").unwrap();
        });
        let t0 = std::time::Instant::now();
        let o = core(&PackRunArgs { max_wall_minutes: 30, ..args(None) }, &i).unwrap();
        t.join().unwrap();
        assert!(t0.elapsed() >= Duration::from_secs(4) && t0.elapsed() < Duration::from_secs(15), "{:?}", t0.elapsed());
        assert!(o.codes.contains(&codes::RUN_STOPPED) && !o.codes.contains(&codes::LAUNCH_BUDGET_REACHED), "{:?}", o.codes);
        assert!(o.saves_restored && !o.valid);
        let pid: u32 = d.result("pid").unwrap().parse().unwrap();
        assert!(!pid_alive(pid));
        assert!(plan_dir_clean(&d));
        assert!(!mbench_detect::fsread::exists_nofollow(&sd.join(out::STOP_FILE)), "the request is consumed");
    }

    /// M6: the wait-for-scene path against a realistic live Director log (scene 0
    /// opens its window, closes it, finishes; scene 1 would start later). A stop
    /// requested mid-window ends the run after scene 0's window closed: not at
    /// once, not after scene 1 began; the saves are restored, the tool is gone.
    #[test]
    fn m6_stop_mid_scene_waits_for_the_window_then_ends() {
        let _g = serial();
        let d = director_tree();
        d.mode("stream");
        let i = inputs(&d, Some(seam_for(&d)));
        let sd = i.state_dir.clone().unwrap();
        let res = d.t.path().join("result.txt");
        let asked = std::sync::Arc::new(std::sync::Mutex::new(None));
        let asked2 = asked.clone();
        let t = std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            while !std::fs::read_to_string(&res).unwrap_or_default().contains("s0_open") {
                assert!(t0.elapsed() < Duration::from_secs(60), "the stub never opened its window");
                std::thread::sleep(Duration::from_millis(50));
            }
            out::put_state_file(&sd, out::STOP_FILE, b"x").unwrap();
            *asked2.lock().unwrap() = Some(std::time::Instant::now());
        });
        let o = core(&PackRunArgs { max_wall_minutes: 30, ..args(None) }, &i).unwrap();
        let ended = std::time::Instant::now();
        t.join().unwrap();
        let waited = ended.duration_since(asked.lock().unwrap().unwrap());
        assert!(waited >= Duration::from_secs(4), "ended before the window closed: {waited:?}");
        assert!(d.result("s0_closed").is_some(), "{:?}", d.results());
        assert!(d.result("s1_gate").is_none(), "ran into the next scene: {:?}", d.results());
        assert!(o.codes.contains(&codes::RUN_STOPPED) && !o.codes.contains(&codes::LAUNCH_BUDGET_REACHED), "{:?}", o.codes);
        assert!(o.saves_restored && !o.valid);
        let pid: u32 = d.result("pid").unwrap().parse().unwrap();
        assert!(!pid_alive(pid));
        assert!(plan_dir_clean(&d));
        let log = std::fs::read_to_string(d.pkg.join("mods").join(state::DIRECTOR_LOG)).unwrap();
        assert!(log.contains("WINDOW 0 ") && !log.contains("SCENE 1 GATE"), "{log}");
        assert!(!mbench_detect::fsread::exists_nofollow(&i.state_dir.clone().unwrap().join(out::STOP_FILE)), "the request is consumed");
    }

    /// (R3) a `faulted` ViceHook line closes the arm event within 2 s.
    #[test]
    fn r3_fault_closes_the_event() {
        let _g = serial();
        let d = director_tree();
        d.mode("fault");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).unwrap();
        let gap: i64 = d.result("fault_gap_ms").unwrap().parse().unwrap();
        assert!((0..=2000).contains(&gap), "gap {gap}");
        assert!(!o.valid && o.codes.contains(&codes::FAULT_SEEN), "{:?}", o.codes);
    }

    /// (iii) a leftover `.staging-*`: PLAN_TEMP_LEFTOVER, nothing spawned,
    /// the leftover untouched (the arm event is dropped by its owner).
    #[test]
    fn iii_leftover_staging_refuses() {
        let _g = serial();
        let d = director_tree();
        // The plan folder must be user-owned protected (the production ownership check):
        // on an elevated CI runner a plain mkdir would be owned by Administrators.
        let plan = tk::mkdir_user_owned(&d.la, "mbench\\director\\plan");
        let left = tk::mkdir(&plan, ".staging-x");
        tk::put(&left, "keep.txt", "x");
        let i = inputs(&d, Some(seam_for(&d)));
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::PLAN_TEMP_LEFTOVER);
        assert_eq!(counts(&i).0, 0);
        assert!(left.join("keep.txt").is_file());
        assert!(d.results().is_empty(), "the stub never ran");
    }

    /// (iv) the staging folder swapped for a junction: discard refuses,
    /// the run is invalid, nothing is deleted through the junction.
    #[test]
    fn iv_junction_swap_refuses_discard() {
        let _g = serial();
        let d = director_tree();
        d.mode("junction");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).unwrap();
        assert_eq!(d.result("swapped").as_deref(), Some("True"));
        assert!(!o.valid && o.codes.contains(&codes::PLAN_TEMP_LEFTOVER), "{:?}", o.codes);
        assert!(d.t.path().join("moved-staging").join("plan.lbplan").is_file(), "nothing deleted through the junction");
    }

    /// A tool exit code other than 0 makes the run invalid.
    #[test]
    fn tool_exit_code_is_invalid() {
        let _g = serial();
        let d = director_tree();
        d.mode("fail");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).unwrap();
        assert_eq!(o.tool_exit, Some(7));
        assert!(!o.valid && o.codes.contains(&codes::TOOL_EXIT));
        assert!(plan_dir_clean(&d));
    }

    /// G1 / F: the tool gets `-MaxWaitWorldMinutes` (20, never more than the wall
    /// limit minus 2), and a tool run whose world wait ran out (its summary
    /// stop_reason) ends with its own code WORLD_NOT_REACHED, not invalid
    /// without a reason or LAUNCH_BUDGET_REACHED.
    #[test]
    fn g1_world_not_reached_is_its_own_code() {
        assert_eq!((world_wait_minutes(40), world_wait_minutes(22), world_wait_minutes(21), world_wait_minutes(12), world_wait_minutes(5), world_wait_minutes(2), world_wait_minutes(1)), (20, 20, 19, 10, 3, 1, 1));
        let _g = serial();
        let d = director_tree();
        d.mode("noworld");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&PackRunArgs { max_wall_minutes: 6, ..args(None) }, &i).unwrap();
        assert_eq!(d.result("noworld").as_deref(), Some("True"), "the stub ran");
        assert_eq!(d.result("max_wait_world").as_deref(), Some("4"), "wall 6 -> world wait 4");
        assert!(!o.valid && o.codes.contains(&codes::WORLD_NOT_REACHED), "{:?}", o.codes);
        assert!(!o.codes.contains(&codes::LAUNCH_BUDGET_REACHED), "{:?}", o.codes);
        assert!(plan_dir_clean(&d));
    }

    /// SECV14-13: each knob changes only its one condition.
    #[test]
    fn dormant_knobs_change_one_condition_each() {
        let _g = serial();
        for knob in [DormantKnob::OmitEvent, DormantKnob::OmitEnvNonce, DormantKnob::PastExpiry] {
            let d = director_tree();
            let i = inputs(&d, Some(seam_for(&d)));
            let _ = core(&args(Some(knob)), &i).unwrap();
            let event = d.result("event").unwrap() == "True";
            let omit = d.result("omit").unwrap() == "True";
            let past = d.result("expiry").unwrap().parse::<u64>().unwrap() < d.result("now").unwrap().parse::<u64>().unwrap();
            let want = match knob {
                DormantKnob::OmitEvent => (false, false, false),
                DormantKnob::OmitEnvNonce => (true, true, false),
                DormantKnob::PastExpiry => (true, false, true),
            };
            assert_eq!((event, omit, past), want, "{knob:?}");
            assert_eq!(counts(&i).2, u32::from(knob != DormantKnob::OmitEvent), "{knob:?}");
            assert!(plan_dir_clean(&d));
        }
        // Exactly three variants.
        let all = |k: DormantKnob| match k {
            DormantKnob::OmitEvent | DormantKnob::OmitEnvNonce | DormantKnob::PastExpiry => (),
        };
        all(DormantKnob::OmitEvent);
    }

    /// SECV14-6 / SECV14-7 / spawn scope: the host-side Director policy.
    #[test]
    fn director_policy_refusals() {
        let m = manifest::builtin();
        let full = plan::decode(&mbench_pack::corpus::base_plans(m)[0], m).unwrap();
        let idx = |a: &str| full.records.iter().find(|r| m.exec(r.index as usize).unwrap().action == a).unwrap().clone();
        assert_eq!(director_policy(m, &[idx("nearby_peds")]).unwrap_err().code, codes::BUFFER_DISABLED);
        assert_eq!(director_policy(m, &[idx("spawn_ped")]).unwrap_err().code, codes::SPAWN_DISABLED);
        let (cc, coord) = (idx("cam_create"), idx("cam_coord"));
        assert_eq!(director_policy(m, &[Record { scene: 0, ..coord.clone() }, Record { scene: 0, ..cc.clone() }]).unwrap_err().code, codes::HANDLE_ORDER);
        assert_eq!(director_policy(m, &[Record { scene: 0, ..cc.clone() }, Record { scene: 0, ..cc.clone() }]).unwrap_err().code, codes::CAM_COUNT);
        // V1-5b.1 (SECV15B1-7): cam_active is a camera consumer.
        let active = idx("cam_active");
        assert_eq!(director_policy(m, &[Record { scene: 0, ..active.clone() }, Record { scene: 0, ..cc.clone() }]).unwrap_err().code, codes::HANDLE_ORDER);
        assert!(director_policy(m, &[Record { scene: 0, ..cc.clone() }, Record { scene: 0, ..active }]).is_ok());
        assert!(director_policy(m, &[Record { scene: 0, ..cc.clone() }, Record { scene: 0, ..coord.clone() }]).is_ok());
        // The Director call set: a camera plan needs cam_* teardown natives
        // outside LD3Smoke; MO-4 (SECMO4-1): a fire plan needs fire_stop and
        // fire_count (table_only now), outside every step but VsFx.
        assert_eq!(director_call_set_ok(m, std::slice::from_ref(&cc), Some(ProbeStep::LD3Smoke)).unwrap_err().code, "PROBE_STEP_SET");
        assert_eq!(director_call_set_ok(m, &[idx("fire")], Some(ProbeStep::LD3Smoke)).unwrap_err().code, "PROBE_STEP_SET");
        assert_eq!(director_call_set_ok(m, &[idx("fire")], None).unwrap_err().code, codes::PROOF_TOO_LOW);
        assert!(director_call_set_ok(m, &[idx("fire")], Some(ProbeStep::VsFx)).is_ok());
        assert_eq!(director_call_set_ok(m, &[idx("teleport")], None).unwrap_err().code, codes::PROOF_TOO_LOW);
        assert!(director_call_set_ok(m, &[idx("teleport"), idx("clock")], Some(ProbeStep::LD3Smoke)).is_ok());
    }

    /// V1-5b.1 (D6): the host policy mirror agrees with the C Director
    /// (`lb_plan_policy`) on every committed Director fixture, entity and
    /// cam_active cases included.
    #[test]
    fn v15b1_policy_mirror_entity() {
        let m = manifest::builtin();
        let fixtures = include_str!("../../../director/tests/fixtures.txt");
        let unhex = |s: &str| (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let mut n = 0;
        for l in fixtures.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = l.split('\t').collect();
            // S-GENERIC v2: the version-3 header refusals are decoder codes; a family plan passes the
            // policy and its IMAGE_PATH comes from the image step (not mirrored here).
            let p = match plan::decode(&unhex(f[2]), m) {
                Ok(p) => p,
                Err(c) => {
                    assert_eq!(c.as_str(), f[1], "{}", f[0]);
                    n += 1;
                    continue;
                }
            };
            let want = if f[1] == "IMAGE_PATH" && p.engine_stem.is_some() { "ARMED" } else { f[1] };
            let host = match director_policy(m, &p.records) {
                Err(e) => e.code.to_string(),
                Ok(()) => {
                    let low = m.director_call_set(&p.records).iter().any(|&i| {
                        let d = &m.director[i as usize];
                        d.proof == Proof::Disputed || (p.probe_enabled == 0 && d.proof != Proof::InGame)
                    });
                    if low {
                        codes::PROOF_TOO_LOW.to_string()
                    } else {
                        "ARMED".to_string()
                    }
                }
            };
            assert_eq!(host, want, "{}", f[0]);
            n += 1;
        }
        assert!(n >= 11 && fixtures.contains("\ncam-active-order\tHANDLE_ORDER\t") && fixtures.contains("\nclear-area\tARMED\t"));
    }

    // ---------------------------------------------------------------- SECST-9

    /// The fixture package's saves folder and settings.ini: (relative path, bytes or folder).
    fn saves_state(d: &DirectorTree) -> Vec<(String, Option<Vec<u8>>)> {
        let base = d.pkg.join("data").join("7952987A");
        let mut v: Vec<(String, Option<Vec<u8>>)> = tk::walk(&base).into_iter().map(|p| (p.strip_prefix(&base).unwrap().to_string_lossy().into_owned(), p.is_file().then(|| std::fs::read(&p).unwrap()))).collect();
        v.sort();
        v
    }

    /// `(pending, restored, stage)` snapshot folders in the fixture's saves-backup.
    fn backups(d: &DirectorTree) -> (usize, usize, usize) {
        let dir = d.t.path().join("runs").join(saveguard::BACKUP_DIR);
        let names: Vec<String> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        let n = |p: &str| names.iter().filter(|x| x.starts_with(p)).count();
        (n("pending-"), n("restored-"), n("stage-"))
    }

    /// SECST-9: the main install (and a root that is not the pinned test copy)
    /// is refused first: no nonce, event, plan, spawn, snapshot or write.
    #[test]
    fn secst9_main_path_refused_before_any_process() {
        let _g = serial();
        let d = director_tree();
        let before = saves_state(&d);
        for (what, want) in [("main is the root", mbench_sweep::codes::SAVES_MAIN_REFUSED), ("main holds the root", mbench_sweep::codes::SAVES_MAIN_REFUSED), ("not pinned", mbench_sweep::codes::SAVES_TARGET_REFUSED)] {
            let mut i = inputs(&d, Some(seam_for(&d)));
            match what {
                "main is the root" => i.saves.main_root = d.pkg.clone(),
                "main holds the root" => i.saves.main_root = d.t.path().to_path_buf(),
                _ => i.saves.pinned_root = d.t.path().join("other-copy"),
            }
            assert_eq!(core(&args(None), &i).unwrap_err().code, want, "{what}");
            assert_eq!(counts(&i), (0, 0, 0), "{what}");
        }
        // A main install set on the layout is refused whatever the pinned root says (the
        // developer main install of a build is empty in normal builds).
        let mut i = inputs(&d, Some(seam_for(&d)));
        let dev_main = d.t.path().join("DevMain");
        i.root = dev_main.clone();
        i.saves.main_root = dev_main.clone();
        i.saves.pinned_root = i.root.clone();
        assert_eq!(core(&args(None), &i).unwrap_err().code, mbench_sweep::codes::SAVES_MAIN_REFUSED);
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
        assert!(d.results().is_empty(), "the stub never ran");
        assert_eq!(backups(&d), (0, 0, 0), "no snapshot");
        assert!(!d.t.path().join("runs").join(saveguard::BACKUP_DIR).exists());
        assert_eq!(saves_state(&d), before);
    }

    /// SECST-9: changes the run plants in the saves (a changed, a removed and
    /// an added file, a removed and an added folder) and in settings.ini are
    /// put back byte for byte; the snapshot is marked restored.
    #[test]
    fn secst9_planted_change_restored() {
        let _g = serial();
        let d = director_tree();
        let before = saves_state(&d);
        d.mode("saves");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).expect("the run happens");
        assert_eq!(d.result("saves_changed").as_deref(), Some("True"), "the stub changed the saves");
        assert!(o.saves_restored, "{:?}", o.saves_notes);
        assert!(!o.codes.contains(&mbench_sweep::codes::SAVES_NOT_RESTORED));
        assert!(o.human().contains("restored and verified"), "{}", o.human());
        assert_eq!(saves_state(&d), before);
        assert_eq!(backups(&d), (0, 1, 0));
    }

    /// SECST-9: the crash path (the tool exits non-zero) and the killed-tool
    /// path (the wall budget kills it mid-run) restore the same way.
    #[test]
    fn secst9_crash_and_killed_tool_paths_restored() {
        let _g = serial();
        let d = director_tree();
        let before = saves_state(&d);
        d.mode("savescrash");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&args(None), &i).expect("the run happens");
        assert_eq!(o.tool_exit, Some(7));
        assert!(!o.valid && o.codes.contains(&codes::TOOL_EXIT));
        assert!(o.saves_restored, "{:?}", o.saves_notes);
        assert_eq!(saves_state(&d), before);
        let d = director_tree();
        let before = saves_state(&d);
        d.mode("saveskill");
        let i = inputs(&d, Some(seam_for(&d)));
        let o = core(&PackRunArgs { max_wall_minutes: 6, ..args(None) }, &i).expect("the run happens");
        assert!(o.codes.contains(&codes::LAUNCH_BUDGET_REACHED), "{:?}", o.codes);
        assert_eq!(d.result("saves_changed").as_deref(), Some("True"));
        assert!(o.saves_restored, "{:?}", o.saves_notes);
        assert_eq!(saves_state(&d), before);
        assert_eq!(backups(&d), (0, 1, 0));
    }

    /// SECST-9: an mbench killed mid-run leaves `pending-<id>`; the next run
    /// restores it before anything else (then takes its own snapshot). A
    /// refusal after the snapshot restores on drop.
    #[test]
    fn secst9_leftover_restored_first_and_refusal_after_snapshot_restores() {
        let _g = serial();
        let d = director_tree();
        let before = saves_state(&d);
        let i = inputs(&d, Some(seam_for(&d)));
        // The "killed" process: its own lock name, its session never dropped.
        let mut killed = saveguard::Layout { lock_name: format!("{}-killed", i.saves.lock_name), ..i.saves.clone() };
        killed.game_wait = Duration::from_secs(1);
        let mut s = saveguard::Session::open(saveguard::check_target(&killed, &d.pkg).unwrap(), &killed).unwrap();
        s.snapshot().unwrap();
        std::mem::forget(s);
        tk::put(&d.pkg, r"data\7952987A\saves\0009\slot~a\v15\0", "changed after the kill");
        tk::put(&d.pkg, r"data\7952987A\saves\0009\slot~a\v99\0", "added after the kill");
        tk::put(&d.pkg, r"data\7952987A\settings.ini", "changed after the kill");
        assert_eq!(backups(&d), (1, 0, 0));
        // A refusal after the snapshot (a leftover temp plan): the leftover is
        // restored first, the run's own snapshot is restored on the way out.
        // The plan folder is user-owned protected (the production ownership check).
        let plan = tk::mkdir_user_owned(&d.la, "mbench\\director\\plan");
        let left = tk::mkdir(&plan, ".staging-x");
        assert_eq!(core(&args(None), &i).unwrap_err().code, codes::PLAN_TEMP_LEFTOVER);
        assert!(d.results().is_empty(), "the stub never ran");
        assert_eq!(saves_state(&d), before);
        assert_eq!(backups(&d), (0, 2, 0));
        tk::rmdir(&left);
        // The next normal run has nothing left over.
        let o = core(&args(None), &i).expect("the run happens");
        assert!(o.saves_restored && !o.saves_notes.iter().any(|n| n.contains("leftover")), "{:?}", o.saves_notes);
        assert_eq!(saves_state(&d), before);
        assert_eq!(backups(&d), (0, 3, 0));
    }

    fn log_lines(b: &[u8]) -> Vec<Value> {
        String::from_utf8(b.to_vec()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// R25 §2.1: STAGE events follow the Director log, once per change.
    #[test]
    fn run_log_stage_watch_logs_changes_once() {
        let log = RunLog::start(Level::Info, runlog::Attrs::new());
        let mut w = StageWatch { len: 0, last: None };
        let base = "LBDIRECTOR 1\n0 START hook=000600 build=1\n1 ARMED records=4 scenes=3 probe=1\n2 GO\n";
        w.update(base.as_bytes(), &log);
        w.update(base.as_bytes(), &log);
        let more = format!("{base}3 SCENE 0 GATE\n");
        w.update(more.as_bytes(), &log);
        w.update(more.as_bytes(), &log);
        let l = log_lines(&log.finish("director-1", "ok", runlog::Attrs::new()));
        let stages: Vec<&Value> = l.iter().filter(|x| x["code"] == "STAGE").collect();
        assert_eq!(stages.len(), 2, "{l:?}");
        assert_eq!(stages[1]["scene"], 0);
        assert_eq!((l[0]["code"].as_str(), l.last().unwrap()["code"].as_str()), (Some("RUN_START"), Some("RUN_END")));
    }

    /// R25 §2.1: the banner's GPU against the real adapter flags `adapter_mismatch`.
    #[test]
    fn run_log_adapter_check_flags_mismatch() {
        let amd = sys::Gpu { name: "AMD Radeon RX 9070".into(), vendor_id: 0x1002, device_id: 0x7550, dedicated_vram_mb: 16304, shared_system_memory_mb: 8192, umd_version: Some("32.0.1.2".into()) };
        let banner = "gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 1\n";
        let one = [sys::Adapter { gpu: amd.clone(), monitors: vec![] }];
        for (adapters, text, want, code) in [
            (&one[..], Some(banner), true, "ADAPTER_MISMATCH"),
            (&one[..], Some("gpu   AMD Radeon RX 9070 (vendor 0x1002, device 0x7550), driver 2\n"), false, "ADAPTER_CHECK"),
            (&one[..], None, false, "ADAPTER_CHECK"),
            (&[][..], Some(banner), false, "ADAPTER_CHECK"),
        ] {
            let log = RunLog::start(Level::Info, adapter_attrs(adapters.first().map(|a| &a.gpu)));
            adapter_check(adapters, text, None, &log);
            let l = log_lines(&log.finish("r", "ok", runlog::Attrs::new()));
            assert_eq!(l[1]["code"], code);
            assert_eq!(l[1]["attrs"]["adapter_mismatch"], want);
            assert_eq!(l[1]["level"], if want { "WARN" } else { "INFO" });
        }
        // Hybrid laptop: Intel iGPU (128 MB) + NVIDIA (8192 MB), banner names Intel -> no mismatch and Intel recorded.
        let intel = sys::Gpu { name: "Intel UHD".into(), vendor_id: 0x8086, device_id: 0x9a49, dedicated_vram_mb: 128, shared_system_memory_mb: 8192, umd_version: None };
        let nv = sys::Gpu { name: "NVIDIA RTX".into(), vendor_id: 0x10de, device_id: 0x28e0, dedicated_vram_mb: 8192, shared_system_memory_mb: 16384, umd_version: None };
        let hybrid = [sys::Adapter { gpu: intel.clone(), monitors: vec![1] }, sys::Adapter { gpu: nv.clone(), monitors: vec![2] }];
        for (text, want, code, vendor) in [
            ("gpu            Intel(R) Graphics (vendor 0x8086, device 0x9a49), driver 1\n", false, "ADAPTER_CHECK", Some(0x8086u16)),
            ("gpu            Other (vendor 0x1002, device 0x7550), driver 1\n", true, "ADAPTER_MISMATCH", None),
        ] {
            let log = RunLog::start(Level::Info, adapter_attrs(Some(&nv)));
            adapter_check(&hybrid, Some(text), None, &log);
            let l = log_lines(&log.finish("r", "ok", runlog::Attrs::new()));
            assert_eq!(l[1]["code"], code, "{text}");
            assert_eq!(l[1]["attrs"]["adapter_mismatch"], want, "{text}");
            assert_eq!(l[1]["attrs"]["adapter"]["vendor_id"], json!(vendor.unwrap_or(0x10de)));
        }
        // A runtime that names another vendor's card while its driver and memory are the real
        // adapter's: an informational note, not a mismatch. Other memory or driver: still a mismatch.
        let amd = sys::Gpu { name: "AMD Radeon RX 9070".into(), vendor_id: 0x1002, device_id: 0x7550, dedicated_vram_mb: 16191, shared_system_memory_mb: 8192, umd_version: Some("32.0.32029.2010".into()) };
        let real = [sys::Adapter { gpu: amd.clone(), monitors: vec![1] }];
        let spoof = |driver: &str, mb: u32| format!("gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver {driver} (NVIDIA 920.10), {mb} MB of its own memory, the system's budget for this process 15419 MB\n");
        for (adapters, text, mismatch, note) in [
            (&real[..], spoof("32.0.32029.2010", 16191), false, true),
            (&[][..], spoof("32.0.32029.2010", 16191), false, false),
            (&real[..], spoof("32.0.32029.2010", 8192), true, false),
            (&real[..], spoof("32.0.32031.5009", 16191), true, false),
        ] {
            let log = RunLog::start(Level::Info, adapter_attrs(Some(&amd)));
            let got = adapter_check(adapters, Some(&text), Some(1), &log);
            let l = log_lines(&log.finish("r", "ok", runlog::Attrs::new()));
            assert_eq!(l[1]["code"], if mismatch { "ADAPTER_MISMATCH" } else { "ADAPTER_CHECK" }, "{text}");
            assert_eq!(l[1]["attrs"]["adapter_mismatch"], mismatch, "{text}");
            assert_eq!(l[1]["level"], if mismatch { "WARN" } else { "INFO" });
            assert_eq!(got, note.then_some(ADAPTER_NAME_DIFFERS_NOTE), "{text}");
            assert_eq!(l[1]["attrs"]["name_differs"].as_bool(), note.then_some(true));
            if note {
                assert_eq!(l[1]["attrs"]["adapter"]["name"], "AMD Radeon RX 9070", "the real adapter is recorded");
            }
        }
        // e3: game on the iGPU's monitor (1) with no banner vendor records Intel.
        let log = RunLog::start(Level::Info, adapter_attrs(Some(&nv)));
        adapter_check(&hybrid, None, Some(1), &log);
        let l = log_lines(&log.finish("r", "ok", runlog::Attrs::new()));
        assert_eq!(l[1]["attrs"]["adapter"]["vendor_id"], json!(0x8086));
        // The monitor preference beats a banner naming the other adapter too.
        let log = RunLog::start(Level::Info, adapter_attrs(Some(&nv)));
        adapter_check(&hybrid, Some("gpu            NVIDIA RTX (vendor 0x10de, device 0x28e0), driver 1\n"), Some(1), &log);
        let l = log_lines(&log.finish("r", "ok", runlog::Attrs::new()));
        assert_eq!(l[1]["attrs"]["adapter"]["vendor_id"], json!(0x8086));
    }

    /// SC-1: `pack run` records the pack id + hash and the launch time/offset in
    /// the run folder, and the card of that folder shows them.
    #[test]
    fn record_run_writes_pack_run_json_that_score_reads() {
        let t = tk::temp();
        let runs = t.path().join("runs");
        tk::mkdir(&runs, "2026-12-12/director-1797091714343");
        let sha = "ab".repeat(32);
        let rec = mbench_score::record::PackRunRecord::new("ld3-smoke", &sha, 1797091714343, Some(-300)).with_saves_restored(true);
        assert!(rec.to_json().contains("\"saves_restored\": true"));
        assert!(record_run(&runs, 1797091714344, &rec).is_none(), "no folder of that id");
        let d = record_run(&runs, 1797091714343, &rec).expect("written");
        assert!(record_run(&runs, 1797091714343, &rec).is_none(), "never overwritten");
        let back = mbench_score::record::PackRunRecord::parse(&std::fs::read_to_string(d.join("pack-run.json")).unwrap()).unwrap();
        assert_eq!(back, rec);
        let r = mbench_score::load::load_run(&d, None);
        assert_eq!((r.meta.pack_id.as_deref(), r.meta.pack_sha256.as_deref()), (Some("ld3-smoke"), Some(sha.as_str())));
        let off = local_offset_min().unwrap();
        assert!((-14 * 60..=14 * 60).contains(&off));
    }

    /// 0.1.5: test inputs carry the fixed test PC, so a record `core` builds never holds this
    /// host's CPU, RAM or Windows build; the value survives the record's own filters.
    #[test]
    fn test_inputs_use_the_fixed_test_pc_hardware() {
        let t = tk::temp();
        let i = CoreInputs::for_test(t.path(), t.path(), &t.path().join("run-test.ps1"), VhEnv::from_process(), Duration::from_millis(10), Duration::from_millis(10), None);
        let h = hardware_now(&i);
        assert_eq!(h, mbench_score::hw::Hardware { cpu_model: Some("Test CPU 6-Core Processor".into()), cpu_threads: Some(12), ram_gb: Some(16), os_build: Some(22631) });
        let rec = mbench_score::record::PackRunRecord::new("ld3-smoke", &"ab".repeat(32), 1797091714343, Some(0)).with_hardware(h.clone());
        assert_eq!(rec.hardware, Some(h));
    }

    // ---- T3: the selected runtime (fixture layouts, temp dirs only; nothing is started) ----

    fn rt_host(t: &Path, tag: &str) -> mbench_detect::scan::HostEnv {
        mbench_detect::scan::HostEnv { local_appdata: Some(mbench_testkit::mkdir(t, &format!("{tag}/la"))), appdata: Some(mbench_testkit::mkdir(t, &format!("{tag}/ad"))), ..Default::default() }
    }

    fn pin_of(bytes: &[u8], id: &str) -> mbench_runtime::exe_pins::ExePin {
        mbench_runtime::exe_pins::ExePin { id: id.into(), label: format!("{id} fixture"), sha256: mbench_detect::fsread::sha256_bytes(bytes) }
    }

    #[test]
    fn t3_larpcity_test_copy_is_the_default_runtime() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "a");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let sel = RuntimeSel { exe: root.join(r"bin\larp.exe"), allow_unpinned: false };
        // Own larp.exe: no extra tool arguments, even with an empty pin list.
        assert!(resolve_runtime(&sel, &root, &host, &[], None).unwrap().is_none());
    }

    #[test]
    fn t3_detect_only_fork_test_copy_is_refused() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "f");
        let la = host.local_appdata.clone().unwrap();
        // A benchmark folder at a detect-only fork's folder with the test copy's exe path.
        let root = mbench_testkit::mkdir(&la, "CNF-Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let sel = RuntimeSel { exe: root.join(r"bin\larp.exe"), allow_unpinned: false };
        let e = resolve_runtime(&sel, &root, &host, &[], None).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_UNUSABLE);
        assert!(e.detail.contains("detected only"), "{}", e.detail);
    }

    #[test]
    fn t3_vodka_portable_pinned_runs_with_its_own_mods_and_data() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "b");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let la = host.local_appdata.clone().unwrap();
        mbench_testkit::put(&la, r"VODKA\vodka.exe", b"MZ-vodka");
        mbench_testkit::put(&la, r"VODKA\vodka-portable.txt", b"");
        mbench_testkit::mkdir(&la, r"VODKA\data");
        let sel = RuntimeSel { exe: la.join(r"VODKA\vodka.exe"), allow_unpinned: false };
        let ru = resolve_runtime(&sel, &root, &host, &[pin_of(b"MZ-vodka", "vodka")], None).unwrap().expect("a vodka runtime");
        assert!(matches!(ru.pin, mbench_runtime::exe_pins::ExeVerdict::Pinned { .. }));
        assert_eq!(ru.info.id, "vodka");
        let plan = mbench_detect::runtimes::launch_plan(&ru.info, Path::new(r"G:\game\game_scarlett_master.exe"), "series-s");
        assert_eq!(plan.args, ["run", r"G:\game\game_scarlett_master.exe", "--execute", "--console", "series-s"]);
        assert_eq!(plan.mods_dir, la.join(r"VODKA\mods"));
        assert_eq!(plan.data_root, Some(la.join("VODKA")));
        let b = build_id(Some(&ru), None);
        assert_eq!((b.runtime_family.as_deref(), b.runtime_unpinned), (Some("vodka"), None));
    }

    #[test]
    fn t3_vodka_portable_under_a_scan_root_is_listed_and_resolved() {
        let t = mbench_testkit::temp();
        let mut host = rt_host(t.path(), "c");
        let downloads = mbench_testkit::mkdir(t.path(), "Downloads");
        host.downloads = Some(downloads.clone());
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        mbench_testkit::put(&downloads, r"vodka-test\vodka.exe", b"MZ-vodka");
        mbench_testkit::put(&downloads, r"vodka-test\vodka-portable.txt", b"");
        mbench_testkit::mkdir(&downloads, r"vodka-test\data");
        let sel = RuntimeSel { exe: downloads.join(r"vodka-test\vodka.exe"), allow_unpinned: false };
        let ru = resolve_runtime(&sel, &root, &host, &[pin_of(b"MZ-vodka", "vodka")], None).unwrap().expect("a vodka runtime");
        assert_eq!(ru.info.id, "vodka");
        assert_eq!(ru.info.data_root, Some(downloads.join("vodka-test")));
    }

    #[test]
    fn t3_unpinned_is_refused_unless_allowed_and_then_recorded() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "c");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let la = host.local_appdata.clone().unwrap();
        mbench_testkit::put(&la, r"VODKA\vodka.exe", b"MZ-other-build");
        mbench_testkit::mkdir(&la, r"VODKA\data");
        let pins = [pin_of(b"MZ-vodka", "vodka")];
        let exe = la.join(r"VODKA\vodka.exe");
        let e = resolve_runtime(&RuntimeSel { exe: exe.clone(), allow_unpinned: false }, &root, &host, &pins, None).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_NOT_ALLOWED);
        let ru = resolve_runtime(&RuntimeSel { exe, allow_unpinned: true }, &root, &host, &pins, None).unwrap().unwrap();
        assert_eq!(ru.pin, mbench_runtime::exe_pins::ExeVerdict::UnpinnedAllowed);
        assert_eq!(build_id(Some(&ru), None).runtime_unpinned, Some(true));
    }

    /// G2: a copy run records its BUILD.txt runtime in the copy fields (never
    /// runtime_family); a name outside the allow-list falls back to the engine
    /// exe stem; a launcher runtime run records none.
    #[test]
    fn g2_copy_run_records_its_build_txt_runtime() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "b");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        mbench_testkit::put(&root, "BUILD.txt", "\u{feff}LarpCity v1.3.1-amd-rc.3 - Windows AMD [Test] (FULL)\r\nCommit: d61fde2856d0\r\n");
        let b = build_id(None, Some((&root, &host)));
        assert_eq!((b.copy_runtime_name.as_deref(), b.copy_runtime_version.as_deref()), (Some("LarpCity"), Some("v1.3.1-amd-rc.3")));
        assert!(b.runtime_family.is_none() && b.runtime_version.is_none());
        assert!(b.copy_runtime_label().unwrap().starts_with("LarpCity v1.3.1-amd-rc.3"));
        mbench_testkit::put(&root, "BUILD.txt", "Larp<script> v1.0$(x) - Windows\r\n");
        let b = build_id(None, Some((&root, &host)));
        assert_eq!((b.copy_runtime_name.as_deref(), b.copy_runtime_version.as_deref()), (Some("larp"), None));
        assert_eq!(b.copy_runtime_label().as_deref(), Some("larp (version unknown) (untested runtime)"));
        assert!(build_id(None, None).copy_runtime_name.is_none());
    }

    #[test]
    fn t3_detect_only_profiles_and_unknown_family_are_refused() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "e");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let la = host.local_appdata.clone().unwrap();
        // A known fork with a portable-style data folder: detected, but no verified launch path yet.
        mbench_testkit::put(&la, r"Leila\leila.exe", b"MZ-leila");
        mbench_testkit::mkdir(&la, r"Leila\data");
        let pins = [pin_of(b"MZ-leila", "leila")];
        let e = resolve_runtime(&RuntimeSel { exe: la.join(r"Leila\leila.exe"), allow_unpinned: false }, &root, &host, &pins, None).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_UNUSABLE);
        assert!(e.detail.contains("detected only"), "{}", e.detail);
        // An unknown family runner is not launchable either, even with --allow-unpinned.
        mbench_testkit::put(&la, r"Ignition\aura.exe", b"MZ-aura");
        mbench_testkit::mkdir(&la, r"Ignition\data");
        let e = resolve_runtime(&RuntimeSel { exe: la.join(r"Ignition\aura.exe"), allow_unpinned: true }, &root, &host, &[], None).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_UNUSABLE);
        assert!(e.detail.contains("detected only"), "{}", e.detail);
    }

    #[test]
    fn t3_unknown_exe_and_main_install_are_refused() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "d");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        // Not detected at all.
        let e = resolve_runtime(&RuntimeSel { exe: t.path().join("nowhere").join("vodka.exe"), allow_unpinned: true }, &root, &host, &[], None).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_NOT_FOUND);
        // A detected runtime under a `main` folder is never used, even with --allow-unpinned.
        let la = host.local_appdata.clone().unwrap();
        mbench_testkit::put(&la, r"main\VODKA\vodka.exe", b"MZ");
        mbench_testkit::mkdir(&la, r"main\VODKA\data");
        let e = resolve_runtime(&RuntimeSel { exe: la.join(r"main\VODKA\vodka.exe"), allow_unpinned: true }, &root, &host, &[], None);
        assert!(matches!(e, Err(RunErr { code: codes::RUN_EXE_UNUSABLE | codes::RUN_EXE_NOT_FOUND, .. })));
    }

    /// S2b: `--presentmon` with a runner runtime is not refused, and the watcher
    /// gets the runner's target root, exe name and exact title image; a normal
    /// run keeps the test-copy target unchanged.
    #[test]
    fn s2b_presentmon_runner_target_wiring() {
        let _g = serial();
        let d = director_tree();
        let rt_dir = d.la.join("VODKA");
        tk::put(&rt_dir, "vodka.exe", b"MZ-vodka-fixture");
        tk::put(&rt_dir, "vodka-portable.txt", b"");
        tk::mkdir(&rt_dir, "data/7952987A/saves");
        tk::put(&rt_dir, "data/7952987A/settings.ini", b"[picture]\r\nresolution = 2560x1440\r\n");
        // The runner names the game folder (runner-only profile: no benchmark marker in the fixture).
        tk::put(&rt_dir, "game-dir.txt", format!("{}\r\n", d.title.parent().unwrap().display()));
        // F5: an empty runner saves folder is refused before launch (RUNNER_NO_SAVE), nothing spawned.
        let i0 = inputs(&d, Some(seam_for(&d)));
        let a0 = PackRunArgs { runtime: Some(RuntimeSel { exe: rt_dir.join("vodka.exe"), allow_unpinned: true }), ..args(None) };
        let e = core(&a0, &i0).unwrap_err();
        assert_eq!((e.code, e.detail.as_str()), (mbench_sweep::codes::RUNNER_NO_SAVE, RUNNER_NO_SAVE_TEXT));
        assert_eq!(counts(&i0), (0, 0, 0), "nothing spawned");
        tk::put(&rt_dir, "data/7952987A/saves/0009/slot", b"a save");
        // Runner run: no refusal, the watcher input targets the runtime folder/exe.
        let seen: std::sync::Arc<Mutex<Option<pmcap::WatchInput>>> = std::sync::Arc::new(Mutex::new(None));
        let s = seen.clone();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.pm_seam = Some(PmSeam { ready: Ok(()), watch: Box::new(move |w, _stop| { *s.lock().unwrap() = Some(w.clone()); pm_out("PM_NOT_CAPTURED", None) }), sessions_left: false });
        let a = PackRunArgs { presentmon: true, runtime: Some(RuntimeSel { exe: rt_dir.join("vodka.exe"), allow_unpinned: true }), ..args(None) };
        let o = core(&a, &i).expect("a runner run with --presentmon is not refused");
        assert!(o.pm.as_ref().is_some_and(|p| p.code == "PM_NOT_CAPTURED"), "{:?}", o.pm);
        let w = seen.lock().unwrap().take().expect("the watcher ran");
        assert_eq!(w.test_root, d.pkg, "logs root stays the test copy");
        assert_eq!(w.target_root, rt_dir, "runtime exe's directory");
        assert_eq!(w.exe_names, ["vodka.exe"], "runtime exe file name");
        assert_eq!(w.exact_images, vec![d.title.clone()], "exact child-title image path");
        assert!(plan_dir_clean(&d));
        // Normal run: unchanged test-copy target (root + profile exe names, no exact image).
        let seen2: std::sync::Arc<Mutex<Option<pmcap::WatchInput>>> = std::sync::Arc::new(Mutex::new(None));
        let s2 = seen2.clone();
        let mut i2 = inputs(&d, Some(seam_for(&d)));
        i2.pm_seam = Some(PmSeam { ready: Ok(()), watch: Box::new(move |w, _stop| { *s2.lock().unwrap() = Some(w.clone()); pm_out("PM_NOT_CAPTURED", None) }), sessions_left: false });
        let o2 = core(&pm_args(), &i2).expect("normal --presentmon run");
        assert!(o2.pm.is_some());
        let w2 = seen2.lock().unwrap().take().expect("the watcher ran");
        assert_eq!((w2.test_root.clone(), w2.target_root.clone()), (d.pkg.clone(), d.pkg.clone()));
        assert_eq!(w2.exe_names, spawn::game_exe_names().into_iter().map(str::to_string).collect::<Vec<_>>());
        assert!(w2.exact_images.is_empty());
        assert!(plan_dir_clean(&d));
    }

    /// P1-3 (b2/c2): a runner-only clean profile (no config.toml, no bench copy) reaches
    /// runtime resolution instead of refusing NO_MARKER, and the runner supplies the game exe.
    #[test]
    fn p1_3_runner_only_clean_profile_reaches_runtime_resolution() {
        let fake = mbench_testkit::FakeProfile::new();
        let la = fake.local_appdata();
        let mut drive_ok = |_| true;
        let marker_err = mbench_sweep::paths::configured_from(Some(&la), &mut drive_ok, true).unwrap_err();
        assert!(marker_err.detail.contains("NO_MARKER"), "{marker_err}");
        let cfg = mbench_sweep::paths::configured_from(Some(&la), &mut drive_ok, false).unwrap();
        assert!(!cfg.bench_root.exists(), "no bench copy in the clean profile");
        // A fake portable pinned VODKA under a persisted custom scan root.
        let custom = fake.root().join("Outside").join("Vodka Portable");
        let exe = tk::put(&custom, "vodka.exe", b"MZ-vodka-fixture");
        tk::put(&custom, "vodka-portable.txt", b"");
        tk::mkdir(&custom, "data");
        let game = tk::mkdir(fake.root(), "Game Install");
        let game_exe = tk::put(&game, mbench_detect::GAME_EXE_NAME, b"MZ-game");
        tk::put(&custom, "launcher-config.json", format!(r#"{{"paths":{{"gameDir":{}}}}}"#, serde_json::to_string(&game.to_string_lossy()).unwrap()));
        mbench_detect::scan::write_custom_roots(&fake.store_dir(), std::slice::from_ref(&custom)).unwrap();
        let env = fake.host_env();
        let pins = [pin_of(b"MZ-vodka-fixture", "vodka")];
        let sel = RuntimeSel { exe: exe.clone(), allow_unpinned: false };
        let ru = resolve_runtime(&sel, &cfg.bench_root, &env, &pins, cfg.play_install.as_deref()).unwrap().expect("runtime resolved without a copy or config");
        assert_eq!(ru.info.id, "vodka");
        assert_eq!(mbench_detect::runtimes::runner_game_exe(&exe, &env), Some(mbench_detect::guard::resolve(&game_exe)));
    }

    /// E3-1 / PV14-9: the fixed test principal still refuses an elevated
    /// token before any write or process.
    #[test]
    fn elevated_principal_is_still_refused() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.elevated = Some(true);
        let e = core(&args(None), &i).unwrap_err();
        assert_eq!(e.code, "SWEEP_ELEVATED", "{e}");
        assert_eq!(counts(&i), (0, 0, 0));
        assert!(plan_dir_clean(&d));
    }

    /// a3/b10: a runtime in a folder merely named "main" elsewhere is allowed (only the dev
    /// MAIN_ROOT and the play install are refused).
    #[test]
    fn a3_runtime_in_a_folder_named_main_elsewhere_is_allowed() {
        let fake = mbench_testkit::FakeProfile::new();
        let custom = fake.root().join("main").join("Games");
        let exe = tk::put(&custom, "vodka.exe", b"MZ-vodka-main-elsewhere");
        tk::put(&custom, "vodka-portable.txt", b"");
        tk::mkdir(&custom, "data");
        mbench_detect::scan::write_custom_roots(&fake.store_dir(), std::slice::from_ref(&custom)).unwrap();
        let env = fake.host_env();
        let pins = [pin_of(b"MZ-vodka-main-elsewhere", "vodka")];
        let sel = RuntimeSel { exe, allow_unpinned: false };
        let root = fake.root().join("bench");
        assert!(resolve_runtime(&sel, &root, &env, &pins, None).unwrap().is_some());
    }

    /// a2: a runtime exe/data root inside the configured play install is refused before any run.
    #[test]
    fn a2_runtime_under_play_install_is_refused() {
        let fake = mbench_testkit::FakeProfile::new();
        let la = fake.local_appdata();
        let exe = tk::put(&la, r"VODKA\vodka.exe", b"MZ-vodka");
        tk::put(&la, r"VODKA\vodka-portable.txt", b"");
        tk::mkdir(&la, r"VODKA\data");
        let env = fake.host_env();
        let pins = [pin_of(b"MZ-vodka", "vodka")];
        let sel = RuntimeSel { exe, allow_unpinned: false };
        let root = fake.root().join("bench");
        let e = resolve_runtime(&sel, &root, &env, &pins, Some(la.as_path())).unwrap_err();
        assert_eq!(e.code, codes::RUN_EXE_UNUSABLE);
        assert!(e.detail.contains("game install"), "{}", e.detail);
        // The same fixture outside the play install resolves.
        let play = fake.root().join("play");
        assert!(resolve_runtime(&sel, &root, &env, &pins, Some(&play)).unwrap().is_some());
    }

    /// W3: `--preset portwatch` is 4K output, quality upscaler (1440p internal), frame generation off.
    #[test]
    fn portwatch_preset_is_1440p_to_4k_fg_off() {
        let o = ProfileOpts { preset: Some("portwatch".into()), ..Default::default() };
        let p = resolve_profile(&o, None).unwrap();
        assert_eq!(p.resolution.size(), (3840, 2160));
        assert!(!p.frame_gen);
        assert_eq!(p.preset_id(), PORTWATCH_PRESET_ID);
        assert!(mbench_pack::pack::PRESETS.contains(&PORTWATCH_PRESET_ID));
        let bad = ProfileOpts { preset: Some("portwatch".into()), frame_gen: true, ..Default::default() };
        assert!(resolve_profile(&bad, None).is_err());
    }

    /// M2: `--my-settings` replaces the preset parts (mixing them is refused) and keeps only the console.
    #[test]
    fn m2_my_settings_profile_rules() {
        let my = ProfileOpts { my_settings: true, console: Some("series-s".into()), ..ProfileOpts::default() };
        let p = resolve_profile(&my, Some("4k-native-fg-off")).unwrap();
        assert_eq!(p.console.as_str(), "series-s");
        for bad in [ProfileOpts { preset: Some("1080p-native-fg-off".into()), ..my.clone() }, ProfileOpts { resolution: Some("4k".into()), ..my.clone() }, ProfileOpts { upscaler: Some("native".into()), ..my.clone() }, ProfileOpts { frame_gen: true, ..my.clone() }] {
            assert_eq!(resolve_profile(&bad, None).unwrap_err().code, codes::BAD_ARGS);
        }
        assert!(!ProfileOpts::default().my_settings);
    }

    /// M2: a My settings run applies no preset and leaves the test copy's settings.ini byte for
    /// byte (no preset backup either); its record is tagged personal with the settings read from
    /// the file, and the card, share file and repeat grouping treat it as not comparable.
    #[test]
    fn m2_my_settings_run_records_personal_settings() {
        let _g = serial();
        let d = director_tree();
        let ini = "[video]\r\nresolution=1920x1080\r\nupscaler_mode=quality\r\nframe_generation=off\r\n";
        tk::put(&d.pkg, r"data\7952987A\settings.ini", ini);
        let i = inputs(&d, Some(seam_for(&d)));
        let a = PackRunArgs { profile: ProfileOpts { my_settings: true, ..ProfileOpts::default() }, ..args(None) };
        core(&a, &i).unwrap();
        let base = d.pkg.join("data").join("7952987A");
        assert_eq!(std::fs::read_to_string(base.join("settings.ini")).unwrap(), ini, "settings.ini unchanged");
        assert!(!base.join("settings.ini.mbench-preset.bak").exists(), "no preset backup");
        // The record, as `core` builds it from the file it just read.
        let found = crate::fingerprint::my_settings(&d.pkg);
        let base_rec = mbench_score::record::PackRunRecord::new("ld3-smoke", &"ab".repeat(32), 1797091714343, Some(0)).with_fingerprint(None, None, None).with_profile(vec![], "series-x", "2560x1440");
        assert_eq!(personal_record(base_rec.clone(), None), base_rec, "a fixed-preset record is untouched");
        let rec = personal_record(base_rec, Some(found));
        assert_eq!((rec.personal, rec.preset.as_deref(), rec.resolution.as_deref()), (Some(true), None, Some("1920x1080")));
        assert_eq!(rec.my_settings.get("upscaler_mode").map(String::as_str), Some("quality"));
        let runs = tk::temp();
        tk::mkdir(runs.path(), "2026-12-12/director-1797091714343");
        let dir = record_run(runs.path(), 1797091714343, &rec).expect("written");
        let r = mbench_score::load::load_run(&dir, None);
        assert!(r.meta.personal && mbench_score::comparability_key(&r).is_none());
        assert!(crate::repeat::point_from(&r).is_err());
        let card = mbench_score::build_card(&[r], None);
        assert!(card.personal && card.comparability.is_empty());
        assert!(mbench_score::render_text(&card).contains("My settings (personal, not comparable)"));
    }

    /// FIX4 (bug 2): the Director's watcher ends a running capture when the
    /// launch tool returns (the stop flag reaches the capture as its cancel
    /// flag); the sweep's watcher keeps its full-length capture. A failed
    /// capture's counts-only reason is printed after its code.
    /// No silent failure: every pm_cut path without a cut carries a diagnostic
    /// with a reason (written as pm-diag.json, printed as one line).
    #[test]
    fn pm_cut_always_has_a_reason_without_frames() {
        let a = director_log::analyze(Ok(window_log()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        let r = pm_cut(pm_out("PM_NOT_CAPTURED", None), &a, &mut Vec::new());
        assert_eq!(r.diag.as_ref().map(|d| d.reason.as_str()), Some("CAPTURE_FAILED"));
        let r = pm_cut(pm_out("OK", None), &a, &mut Vec::new());
        assert_eq!((r.code, r.diag.as_ref().map(|d| d.reason.as_str())), ("PM_NOT_CAPTURED", Some("CAPTURE_NO_SERIES")));
        // A watcher reason is kept as it is.
        let mut o = pm_out("PM_NOT_CAPTURED", None);
        o.diag = Some(mbench_presentmon::capture::CaptureDiag { reason: "WATCH_TOOL_EXITED_BEFORE_WORLD".into(), candidates: vec![(7, "vodka.exe".into())], world_seen_ms: None, ended_ms: Some(200_000), ..Default::default() });
        let r = pm_cut(o, &a, &mut Vec::new());
        let d = r.diag.as_ref().unwrap();
        assert_eq!(d.reason, "WATCH_TOOL_EXITED_BEFORE_WORLD");
        let line = d.human();
        assert!(line.contains("the live log showed the world") && line.contains("candidates [7 vodka.exe]") && line.contains("ended 200 s"), "{line}");
        // A cut failure (here: no windows to cut) keeps CUT_FAILED.
        let none = director_log::analyze(Ok(Vec::new()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        let mut codes_out = Vec::new();
        let r = pm_cut(pm_out("OK", Some(pm_series())), &none, &mut codes_out);
        if r.code != "OK" {
            assert_eq!(r.diag.as_ref().map(|d| d.reason.as_str()), Some("CUT_FAILED"));
        }
        // The watcher-panic diagnostic is built at the join.
        let src = include_str!("director_run.rs");
        assert!(src.contains("reason: \"WATCHER_PANIC\".into()"));
    }

    /// A window the capture does not cover (the capture began 10 s after the
    /// window opened) keeps PM_WINDOW_UNCOVERED with its reason, the coverage
    /// facts relative to the window open, and one plain line; a covered window
    /// carries no diagnostic.
    #[test]
    fn pm_window_uncovered_keeps_reason_and_facts() {
        let a = director_log::analyze(Ok(window_log()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        let mut late = pm_series();
        late.qpc0_ms = Some(110_500.0);
        let mut o = pm_out("OK", Some(late));
        o.diag = Some(mbench_presentmon::capture::CaptureDiag { n_application: 7001, duration_ms: 70_000.0, capture_started_ms: Some(150_000), ended_ms: Some(230_000), ..Default::default() });
        let mut codes_out = Vec::new();
        let r = pm_cut(o, &a, &mut codes_out);
        assert_eq!((r.code, codes_out.as_slice()), ("OK", &[pmwin::UNCOVERED][..]));
        assert_eq!(r.report.as_ref().unwrap().windows[0].status, pmwin::UNCOVERED);
        let d = r.diag.as_ref().expect("a diagnostic");
        assert_eq!(d.reason, "PM_WINDOW_UNCOVERED");
        assert_eq!(d.cut.len(), 1);
        let c = &d.cut[0];
        assert_eq!((c.scene, c.status, c.window_ms), (0, pmwin::UNCOVERED, 60_001));
        assert_eq!((c.capture_first_ms, c.capture_last_ms), (Some(10_000.0), Some(80_000.0)));
        let line = d.human();
        assert!(!line.contains('\n'), "{line}");
        assert!(line.starts_with("PM_WINDOW_UNCOVERED: the capture did not cover a whole measured window; scene 0 PM_WINDOW_UNCOVERED: capture +10.0 s .. +80.0 s of a 60.0 s window"), "{line}");
        assert!(line.contains("capture asked at 150 s, ended 230 s") && line.contains("7001 application frames over 70.0 s"), "{line}");
        let j = d.to_json();
        assert!(j.contains("\"reason\": \"PM_WINDOW_UNCOVERED\"") && j.contains("\"capture_first_ms\": 10000.0") && j.contains("\"window_ms\": 60001"), "{j}");
        // A covered window: OK, no diagnostic.
        let mut codes_out = Vec::new();
        let r = pm_cut(pm_out("OK", Some(pm_series())), &a, &mut codes_out);
        assert!(codes_out.is_empty() && r.diag.is_none());
        assert_eq!(r.report.as_ref().unwrap().windows[0].status, pmwin::OK);
    }

    /// A3 (live run 1 on VODKA warned OPTISCALER_FPS_ON): the OptiScaler check
    /// reads the ini of the runtime that ran. A VODKA-style runtime (no
    /// OptiScaler beside its exe) next to a benchmark copy whose OptiScaler.ini
    /// has the counter on: unknown, no warning. The benchmark copy itself (no
    /// runtime selected) and a launcher runtime with its own ini still count.
    #[test]
    fn a3_optiscaler_check_reads_the_runtime_that_ran() {
        let t = tk::temp();
        let bench = tk::mkdir(t.path(), "bench");
        tk::put(&bench, r"bin\OptiScaler.ini", "[Menu]\r\nShowFps = true\r\n");
        tk::put(&bench, r"bin\larp.exe", b"MZ");
        let vodka = tk::mkdir(t.path(), "VODKA");
        tk::put(&vodka, "vodka.exe", b"MZ");
        let vodka_log = "2026-12-17T10:00:00Z  INFO vodka::render: upscaler fsr3\n";
        assert_eq!(optiscaler_fps_of(&bench, Some(&vodka.join("vodka.exe")), Some(vodka_log)), None);
        assert_eq!(optiscaler_fps_of(&bench, Some(&vodka.join("vodka.exe")), None), None);
        // No runtime selected: the benchmark copy ran, its ini counts.
        assert_eq!(optiscaler_fps_of(&bench, None, Some(vodka_log)), Some(true));
        // A LarpCity-style launcher runtime with its own OptiScaler.ini (counter off).
        let larp = tk::mkdir(t.path(), r"LarpCity\bin");
        tk::put(&larp, "OptiScaler.ini", "[Menu]\r\nShowFps = false\r\n");
        assert_eq!(optiscaler_fps_of(&bench, Some(&larp.join("larp.exe")), None), Some(false));
        // The game log still wins over any ini.
        let on = "[2026-12-15 10:28:05.299] [info] Config parameters:\n[2026-12-15 10:28:05.299] [info] Menu.ShowFps: true\n";
        assert_eq!(optiscaler_fps_of(&bench, Some(&larp.join("larp.exe")), Some(on)), Some(true));
    }

    /// A2b: every reason code `pack run`, `attach` and the capture watch write
    /// into a pm-diag has its own sentence in `capture::reason_text`, never the
    /// fallback (the watch's `WATCH_*` codes read from its source).
    #[test]
    fn a2b_every_written_reason_has_its_own_text() {
        use mbench_presentmon::capture::{reason_text, REASON_FALLBACK};
        let pm = include_str!("../../mbench-sweep/src/pmcap.rs");
        let watch: Vec<&str> = pm.split('"').filter(|t| t.starts_with("WATCH_") && t.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')).collect();
        assert!(watch.len() >= 7, "{watch:?}");
        let src = format!("{}{}", include_str!("director_run.rs"), include_str!("attach.rs"));
        for c in ["CAPTURE_FAILED", "CAPTURE_NO_SERIES", "CUT_FAILED", "WATCHER_PANIC"] {
            assert!(src.contains(&format!("\"{c}\"")), "{c} is no longer written");
        }
        let written = [codes::PM_SESSION_LEFT, pmwin::UNCOVERED, pmwin::NO_QPC, pmwin::NO_FRAMES, "CAPTURE_FAILED", "CAPTURE_NO_SERIES", "CUT_FAILED", "WATCHER_PANIC"];
        for c in watch.iter().copied().chain(written) {
            assert_ne!(reason_text(c), REASON_FALLBACK, "{c} has no sentence of its own");
        }
    }

    #[test]
    fn fix4_director_capture_stops_at_tool_exit() {
        let src = include_str!("director_run.rs");
        assert!(src.contains("stop_at_tool_exit: true,"));
        let pm = include_str!("../../mbench-sweep/src/pmcap.rs");
        assert!(pm.contains("let cancel = w.stop_at_tool_exit.then_some(stop);") && pm.contains("cancel: r.cancel };"));
        let sw = include_str!("../../mbench-sweep/src/runner.rs");
        assert!(sw.contains("stop_at_tool_exit: false, windows: ctx.pm_window_query() })"));
        let a = director_log::analyze(Ok(window_log()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true });
        let mut o = pm_out("PM_CAPTURE_TOO_SHORT", None);
        let facts = mbench_presentmon::capture::RunFacts { target_pids: vec![4242], pm_exit_code: Some(0), start_unix_ms: Some(1_000), stop_unix_ms: Some(61_000), session_seen: true, pm_args: vec!["--process_id".into(), "4242".into()] };
        o.diag = Some(mbench_presentmon::capture::CaptureDiag { csv_absent: true, facts, ..Default::default() });
        let r = pm_cut(o, &a, &mut Vec::new());
        assert_eq!(r.code, "PM_CAPTURE_TOO_SHORT");
        assert!(r.diag.as_ref().is_some_and(|d| d.csv_absent));
        // LF2-2: `pack run` prints the run facts of a capture without frames.
        let line = r.diag.as_ref().unwrap().facts_line();
        assert!(line.contains("target pid 4242") && line.contains("PresentMon exit 0") && line.contains("session seen yes") && line.contains("--process_id 4242"), "{line}");
        let json = r.diag.as_ref().unwrap().to_json();
        assert!(json.contains("\"pm_exit_code\": 0") && json.contains("\"start_unix_ms\": 1000"), "{json}");
    }

    /// (UI-1) `progress: true` makes the pack-run loop feed the live
    /// display: frames with the stage and launch appear, and the final
    /// frame is the finished one.
    #[test]
    fn ui1_progress_frames_are_shown_during_a_run() {
        let _g = serial();
        let d = director_tree();
        let mut i = inputs(&d, Some(seam_for(&d)));
        i.progress = true;
        crate::progress::CAPTURE.with(|c| c.borrow_mut().clear());
        core(&args(None), &i).unwrap();
        let frames: Vec<String> = crate::progress::CAPTURE.with(|c| c.borrow().iter().filter(|f| !f.is_empty()).cloned().collect());
        assert!(frames.len() >= 2, "need a loop frame and the finish frame: {frames:?}");
        assert!(frames[0].contains("Starting game"), "{frames:?}");
        assert!(frames.iter().all(|f| f.contains("launch 1/1")), "{frames:?}");
        let last = frames.last().unwrap();
        assert!(last.contains(crate::progress::Stage::Done.name()), "{last}");
    }

    /// R21 S6: the route results file: bucket, codes, reachability and the
    /// candidate hashes; never a coordinate (the probe pack's numbers stay out).
    #[test]
    fn r21_route_probe_json() {
        let m = manifest::builtin();
        let files = mbench_pack::testpacks::files(&mbench_pack::testpacks::PROBE_SYN).unwrap();
        let c = mbench_pack::pack::compile_modes(&files, m, mbench_pack::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsDrive }, mbench_pack::pack::FxMode::Off, mbench_pack::pack::SpawnMode::On).unwrap();
        assert_eq!(c.scenes[2].candidates_sha256.len(), 2);
        let routes = vec![
            director_log::RouteResult { scene: 2, candidate: 0, code: "JUMP" },
            director_log::RouteResult { scene: 2, candidate: 1, code: "OK" },
        ];
        let j = route_probe_json(Some("<30"), &c.scenes, &routes);
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["schema"], "mbench-route-probe/1");
        assert_eq!(v["save_bucket"], "<30");
        assert_eq!((v["routes"][0]["blocked"].as_bool(), v["routes"][0]["reachable"].as_bool()), (Some(true), Some(false)));
        assert_eq!((v["routes"][1]["blocked"].as_bool(), v["routes"][1]["reachable"].as_bool()), (Some(false), Some(true)));
        assert_eq!(v["routes"][1]["route_sha256"], manifest::hex(&c.scenes[2].candidates_sha256[1]));
        for n in ["1035.0", "1080", "2020.75", "45.25"] {
            assert!(!j.contains(n), "no coordinate in the file");
        }
        let none = route_probe_json(None, &c.scenes, &[]);
        assert!(none.contains("\"save_bucket\": null"));
    }

    /// f9: the tool error tail is read from the active store folder (`config::store_dir`):
    /// the old `lbench` folder while only that exists, then `mbench`.
    #[test]
    fn f9_tool_error_file_follows_the_active_store_dir() {
        let t = tk::temp();
        tk::mkdir(t.path(), "lbench");
        assert_eq!(tool_error_path(Some(t.path())), Some(t.path().join("lbench").join("last-tool-error.txt")));
        tk::mkdir(t.path(), "mbench");
        assert_eq!(tool_error_path(Some(t.path())), Some(t.path().join("mbench").join("last-tool-error.txt")));
        assert_eq!(tool_error_path(None), None);
    }
    #[test]
    fn t3_p1_p3_rows_stay_detect_only_with_or_without_allow_unpinned() {
        let t = mbench_testkit::temp();
        let host = rt_host(t.path(), "p13");
        let root = mbench_testkit::mkdir(t.path(), "test/Larp");
        mbench_testkit::put(&root, r"bin\larp.exe", b"MZ-larp");
        let la = host.local_appdata.clone().unwrap();
        for (folder, rel) in [
            ("Clancy", r"Clancy\clancy.exe"),
            ("victory", r"victory\victory.exe"),
            ("jaxe", r"jaxe\jaxe.exe"),
            ("CNF-Larp", r"CNF-Larp\bin\larp.exe"),
        ] {
            let exe = mbench_testkit::put(&la, rel, b"MZ-fork");
            mbench_testkit::mkdir(exe.parent().unwrap(), "data");
            for allow_unpinned in [false, true] {
                let e = resolve_runtime(&RuntimeSel { exe: exe.clone(), allow_unpinned }, &root, &host, &[], None).unwrap_err();
                assert_eq!(e.code, codes::RUN_EXE_UNUSABLE, "{folder}");
                assert!(e.detail.contains("detected only"), "{folder}: {}", e.detail);
                assert!(!e.detail.contains("--allow-unpinned"), "{folder}: no unpinned path offered: {}", e.detail);
            }
        }
    }

}
