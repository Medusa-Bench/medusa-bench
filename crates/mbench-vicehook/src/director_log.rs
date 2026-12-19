// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench analyze-director` (V1-4 §8, SECV14-1, -7, -11): the Director's
//! event log `lbench-director.log`, merged with the ViceHook log facts.
//!
//! The log is untrusted input. It is read through the capped reader
//! ([`LOG_CAP`]), must be strict ASCII, every line must end in LF (a last
//! line without LF is truncation) and match the fixed grammar below
//! exactly; any other line refuses the whole log (fail closed). The grammar
//! carries counts, codes and timings only: no nonce, env value, path or
//! position (SECV14-11). `director/README.md` is the C writer's side.
//!
//! ```text
//! LBDIRECTOR 1
//! <t> START hook=<6 hex> build=<u32>
//! <t> DORMANT <CODE>
//! <t> ARMED records=<u> scenes=<u> probe=<0|1>
//! <t> SCENE <scene> <STEP>          (OL1: RESET right after GATE, after a clean seated scene or first in a sliced part)
//! <t> READBACK <scene> <clock|coords|weather> <0|1>
//! <t> WINDOW <scene> game_ms=<u> qpc_ms=<u> [qpc0_ms=<u15> [clamp_ms=<u>]]
//! <t> SELF <scene> steps=<u> total_us=<u> max_us=<u> hist=<u>,<u>,<u>,<u>,<u>,<u>,<u>,<u>
//! <t> MOTION <scene> ticks=<u> frames=<u> readbacks=<u> dev_max_dm=<u> off_ms=<u> exhausted=<0|1>
//! <t> DENSITY <scene> ticks=<u> frames=<u> missed=<u>
//! <t> HEARTBEAT
//! <t> GAP <u>
//! <t> STALL <scene> <u>
//! <t> REFUSE <CODE>
//! <t> TEARDOWN <scene> <0|1>
//! <t> GO
//! <t> SKIP <scene> <ANCHOR_UNREACHED|CAMERA_NOT_RENDERING|SPAWN_UNRESOLVED|ROUTE_BLOCKED|VEHICLE_LEFTOVER|SEAT_FAILED|UNSEAT_FAILED>
//! <t> DRIVE <scene> <u>
//! <t> ROUTE <scene> <candidate> <code>
//! <t> PLAYER <scene> <u> [z0=<dm> zmin=<dm> drop=<dm>]
//! <t> END
//! LOG_CAP
//! ```
//!
//! `<t>` is milliseconds since the Director started (QPC), `<u>` a decimal
//! of at most 10 digits, `<scene>` < 64, `<CODE>` one of [`CODES`], `<STEP>`
//! one of [`STEPS`]. `LOG_CAP` is the final line when the Director hit its
//! size cap (the run is then invalid).
//!
//! FIX-8: `STALL <scene> <u>` is a script-thread stall the Director tolerated
//! (`<u>` ms, [`GAP_MS`] < `<u>` <= [`LOST_MS`]; inside a measure window
//! <= [`LOST_WINDOW_MS`]); a longer one is `GAP` (`THREAD_LOST`). The parser
//! tracks the window from `SCENE <s> MEASURE_OPEN` to the same scene's
//! `MEASURE_CLOSE` and refuses the whole log if a `STALL` is out of those
//! bounds, comes before `ARMED` or after `END`, or if any other `SCENE` line
//! appears while a window is open (SECFIX8-6).
//!
//! V1-5b.VS (SECVS-12): `GO` (the Director saw the host's go event) has no
//! arguments, comes at most once, after `ARMED` and before any `SCENE`; a
//! log with `ARMED` and no `GO` still parses. `SKIP <scene> ANCHOR_UNREACHED`
//! comes at most once per scene, after that scene's `SCENE <s> TELEPORT` and
//! before its `TEARDOWN`, never inside or after a measure window of that
//! scene; a skipped scene has no later `MEASURE_OPEN` or `WINDOW`. SECVS-2:
//! the analyzer requires every `ARMED` scene to end in exactly one `WINDOW`
//! or one `SKIP` (`SCENE_UNACCOUNTED`) and at least one `WINDOW`
//! (`NO_WINDOW`) once the log has `GO` or any `SCENE` line. R31 save policy:
//! the anchor scene (scene 0) that is `ANCHOR_UNREACHED` stays invalid
//! (`ANCHOR_UNREACHED` plus its `READBACK coords 0` as `READBACK_MISMATCH`);
//! a non-anchor scene's `ANCHOR_UNREACHED` is a per-scene skip and run code
//! (`ANCHOR_UNREACHED` in `codes`, never invalid), and its own
//! `READBACK coords 0` no longer adds `READBACK_MISMATCH`; a `coords 0`
//! without a matching non-anchor skip stays invalid.
//!
//! V1-8 MO-1b: the `SKIP` reason is the closed set {`ANCHOR_UNREACHED`,
//! `CAMERA_NOT_RENDERING`} (SECMO-7). `CAMERA_NOT_RENDERING` comes at most
//! once per scene (one `SKIP` of either reason), after that scene's
//! `SCENE <s> CAMERA`, before its `SCENE <s> SETTLE` and its teardown; a
//! skipped scene has no later `SETTLE`. Either skip invalidates the run
//! (`ANCHOR_UNREACHED` / `CAMERA_NOT_RENDERING`; plan V1-8 revision 2).
//! `WINDOW` may carry `qpc0_ms` (the absolute QPC ms of `MEASURE_OPEN`,
//! SECMO-13, at most 15 digits); it stays in the raw log and is never
//! serialised. `MOTION <s> ...` (SECMO-16, -21, -10) comes once per window
//! of a path scene: after that scene's `WINDOW`, before its teardown, never
//! inside a window; integers only, `dev_max_dm` <= [`DEV_CAP_DM`]. Per window
//! the analyzer excludes `CAMERA_DEVIATION` (`off_ms` >= [`DEVIATION_OFF_MS`]),
//! `TICK_COVERAGE` (`ticks / frames` < 0.4, or no frames) and
//! `PATH_EXHAUSTED`, and warns `TICK_COVERAGE_WARN` (0.4 <= coverage < 0.6;
//! also per window in `window_warnings`, MO-1c). Director ticks are ViceHook
//! script-fiber ticks, which run only on frames where a game script calls
//! `PLAYER_PED_ID` (one tick spans 1+ frames; R19-02), so `ticks / frames` is
//! a game-scheduler property, not a 1:1 ratio: overnight live windows with a
//! healthy Director measured 0.64-0.87 (2026-12-16, Chapter 1 save) and 1.00
//! (2026-12-15, 12 % save). The floors only catch a stalled or degraded
//! fiber. The readiness phase
//! (`PH_READY`) has no line of its own and `IDLE_CAMERA` is deferred (no
//! line, field or reason; plan V1-8 revision 2): both are foreign here.
//!
//! MO-3 (SECMO3-8, -13, -16): `READBACK <s> clock|weather <0|1>` comes after
//! that scene's `SCENE <s> PIN`, before its teardown, never inside a window.
//! A run of clock/weather readbacks directly followed by `SCENE <s>
//! MEASURE_OPEN` (only other clock/weather readbacks between) is that window's open
//! readback (at most one per kind); any other is the PIN readback. A `0` at
//! window open excludes the window (`CLOCK_DRIFT`); a clock `0` at PIN is a
//! warning (`CLOCK_PIN_MISMATCH`). FIX2: a weather `0` (open or PIN) is the
//! warning `WEATHER_UNVERIFIED` only (the readback native is unproven for
//! the pinned weather; residual until an in-game probe). The
//! clock verdict covers hours and minutes (the Director's drift tolerance).
//! FIX2: a `SELF` line over the per-window budget ([`self_over_budget`])
//! excludes its own window (`DIRECTOR_BUDGET`), never another.
//! `DENSITY <s> ...` comes once per window of a scene with every-frame
//! records, after its `WINDOW`, before its teardown, never inside a window;
//! `missed` = `frames - ticks` (0 when not positive), else the line is
//! refused. Coverage `ticks / frames` below 4/10 (or no frames) excludes the
//! window (`DENSITY_TICK_MISSED`), below 6/10 warns (`DENSITY_TICK_WARN`);
//! the same ViceHook script-tick floors as `TICK_COVERAGE` (sterile density
//! is best-effort per SECMO3-13 because a tick can span several frames).
//! Population counts are not measured (SECMO3-2): no line carries one.
//! MO-4: `FIRES <s> stops=<u> left=<u>` comes once per scene in its teardown
//! (after an explosion or fire was issued; after `SCENE <s> TEARDOWN` or a
//! `REFUSE`, before the `TEARDOWN <s> <ok>` result line); `left` > 0
//! warns the scene's window (`FIRE_LEFTOVER`). No position is ever logged.
//!
//! R20 S2 (SECST-2, -3, -7, -8, -11). `SCENE <s> SPAWN` (the one vehicle
//! spawn of a plan) comes at most once per log, after that scene's
//! `TELEPORT`, before its `SETTLE`, `MEASURE_OPEN` and teardown and not after
//! a skip; after it no `SCENE` line names another scene (the spawn scene is
//! the last scene and a failed spawn ends the launch). New `SKIP` reasons
//! (closed): `SPAWN_UNRESOLVED` after the scene's `SPAWN`, under the usual
//! skip rules (a run code, not invalid: the scene is SKIP, not FAIL);
//! `ROUTE_BLOCKED` after the scene's `TELEPORT` and never after its `SPAWN`
//! (a run code: route not available on this save); `VEHICLE_LEFTOVER` only
//! in the spawn scene's teardown (after `SCENE <s> TEARDOWN` or a `REFUSE`,
//! before the `TEARDOWN <s> <ok>` result line, which must then be 0), at
//! most once; it is not the scene's outcome (a window may precede it) and it
//! invalidates the run. `DRIVE <s> <u>` comes once per window of the spawn
//! scene, after its `WINDOW`, before its teardown, never inside a window;
//! `<u>` is a bit set of the Director's own drive checks ([`DRIVE_CODES`],
//! at most 6 bits, integers only); each set bit excludes the window with its
//! code. Entity counts have no source: the analysis says `entity_counts =
//! "unmeasured"`, never a band (SECST-8). ViceHook spawn lines (SECST-11):
//! the Director writes `lbench-director: SPAWN_GATE <s>` to ViceHook.log just
//! before the spawn call; `spawnVehicle:` messages after it map to
//! [`crate::log::SPAWN_HOOK_LINES`] codes (`not done after` = `SPAWN_LEAK`);
//! a spawn message without the single gate before it, a gate for another
//! scene, or any `spawnPed:`/`spawnObject:`/`giveWeapon:` message is
//! `SPAWN_FOREIGN` (invalid). SPAWN_CRASH partial state (SECMO4-3 rules):
//! only when (a) the log has `SCENE <s> SPAWN` and `s` is the last armed
//! scene; (b) every earlier scene had its single `WINDOW`/`SKIP` and
//! `TEARDOWN <e> 1` before that line; (c) the only run-invalid codes are
//! `DIRECTOR_NO_END`, `SCENE_UNACCOUNTED` for the spawn scene alone, and
//! `VICEHOOK_FAULT` with no fault line before the single `SPAWN_GATE <s>`
//! marker; (d) every other code stays invalid. Then `partial =
//! "SPAWN_CRASH"`, `invalid` is empty and `valid()` stays false.
//!
//! R21 S4a (SECDR-3, -6, -11). `SCENE <s> SEAT` comes at most once, in the
//! spawn scene after its `SPAWN`, before its `SETTLE`, window, teardown and
//! any skip. `SKIP <s> SEAT_FAILED` comes after that scene's `SEAT` under the
//! usual skip rules (a run code: the seat did not take, the launch ended).
//! `SKIP <s> UNSEAT_FAILED` comes only in the spawn scene's teardown, before
//! its `VEHICLE_LEFTOVER` (which must follow) and the result line (then 0),
//! at most once; it invalidates the run (`UNSEAT_FAILED`). The `DRIVE` line
//! is the C Director's from S4a on (bits `DRIVE_SEAT`, `DRIVE_VEHICLE`,
//! `DRIVE_WANTED`, `DRIVE_DEATH`).
//!
//! 0.1.1 (`COUNTER_DISAGREE`): `WINDOW` may end in `clamp_ms` (only after
//! `qpc0_ms`): the window's long-frame excess, the sum over its fiber-step
//! gaps of the part beyond [`FRAME_CAP_US`] (`director/director.h`). A value
//! over [`CLAMP_MAX_MS`] or over the window's `qpc_ms` refuses the log. The
//! timer check ([`counter_check`]) uses it only when the window's `MOTION` /
//! `DENSITY` lines show one step per frame (ticks == frames > 0): then the
//! sum is the time the capped game timer could not count. A log without
//! `clamp_ms` keeps the old check.
//!
//! R21 S4b/S6 (SECST-7). `ROUTE <s> <k> <code>` is the result of route
//! candidate `k` (0..=7) of the seated spawn scene: after its `SEAT`, before
//! its `TEARDOWN` result, at most once per candidate, inside or outside a
//! window; `code` indexes [`ROUTE_CODES`]. `SKIP <s> ROUTE_BLOCKED` also comes
//! after a `SEAT` (every candidate blocked before the window); then the scene
//! tears down. A blocked candidate (codes 1..=5) is the run code
//! `ROUTE_BLOCKED` (the fallback ran); no coordinates are ever logged.

use crate::log::{decode, FileStatus};
use serde::Serialize;
use std::path::Path;

pub const ANALYZE_SCHEMA: &str = "lbench-director-analyze/1";
pub const DIRECTOR_LOG: &str = "lbench-director.log";
/// The input cap of `analyze-director` (the Director's own write cap is
/// [`WRITE_CAP`], below this).
pub const LOG_CAP: u64 = 256 * 1024;
/// The Director stops writing at this size (one final `LOG_CAP` line).
pub const WRITE_CAP: u64 = 128 * 1024;
pub const LINE_MAX: usize = 200;
pub const HEADER: &str = "LBDIRECTOR 1";

/// Every code the Director logs in `DORMANT` / `REFUSE` lines.
pub const CODES: [&str; 47] = [
    "PLAN_SIZE", "PLAN_MAGIC", "PLAN_VERSION", "PLAN_HEADER", "PLAN_FLAG", "PLAN_COUNT", "PLAN_LENGTH", "PLAN_CRC", "PLAN_TIME", "PLAN_NONCE_ZERO", "PLAN_INDEX", "PLAN_RECORD", "PLAN_PAD", "PLAN_INDEX_ID",
    "ARG_DOMAIN", "PATH_SHAPE", "PLAN_DIGEST", "NONCE_MISMATCH", "HOST_LOST", "PLAN_EXPIRED", "PLAN_NOT_YET", "WRONG_BUILD", "WRONG_MANIFEST", "PROOF_TOO_LOW", "OFFLINE_UNASSERTED", "EFFECT_BUDGET", "NO_PLAN", "PLAN_READ",
    "ALREADY_ARMED", "BUFFER_DISABLED", "SPAWN_DISABLED", "NATIVE_MISSING", "ZERO_HANDLE", "HANDLE_ORDER", "CAM_COUNT", "WRONG_HOOK", "EFFECT_BUDGET_RT", "IMAGE_PARSE", "IMAGE_PATH", "FOREIGN_DETOUR", "THREAD_LOST",
    "ENV_READ", "INTERNAL", "PROOF_DISPUTED", "TIMEOUT", "SPAWN_SCENE", "FX_NEAR",
];

/// V1-8 MO-1b: the `SKIP` reasons (SECMO-7).
pub const SKIP_REASONS: [&str; 7] = ["ANCHOR_UNREACHED", "CAMERA_NOT_RENDERING", "SPAWN_UNRESOLVED", "ROUTE_BLOCKED", "VEHICLE_LEFTOVER", "SEAT_FAILED", "UNSEAT_FAILED"];

/// R32 metric warning codes (M3-M5: still luma, day/night still delta, crowd
/// band). Warning-only: they never exclude a window and never invalidate a run.
/// The score/report layer emits them; the list lives here with the analyzer
/// codes (the score crate carries the same literals as it does not depend on
/// mbench-vicehook).
pub const METRIC_WARNINGS: [&str; 7] = ["NIGHT_BLIND", "NIGHT_CLIPPED", "DAY_TOO_DARK", "LIGHT_DELTA_LOW", "CROWD_IN_BAND", "CROWD_LOW", "CROWD_HIGH"];

/// True for one of the R32 metric warning codes.
pub fn is_metric_warning(code: &str) -> bool {
    METRIC_WARNINGS.contains(&code)
}

/// R20 S2 (SECST-7): the `DRIVE <s> <u>` bits, low bit first, each a window
/// exclusion code. A value with a bit above these is refused.
pub const DRIVE_CODES: [&str; 6] = ["DRIVE_DEATH", "DRIVE_STUCK", "DRIVE_ROUTE", "DRIVE_SEAT", "DRIVE_WANTED", "DRIVE_VEHICLE"];

/// R21 player guard: the `PLAYER <s> <u>` bits, low bit first, each a window
/// exclusion code (dead or respawned, health 0, in water, a fall over 20 m).
pub const PLAYER_CODES: [&str; 4] = ["PLAYER_DEAD", "PLAYER_HEALTH0", "PLAYER_WATER", "PLAYER_FALL"];

/// R21 S4b/S6: the `ROUTE <s> <k> <code>` codes (the C `LB_ROUTE_*`): OK
/// (driven or, in the probe, reached the end), five block kinds, then
/// attempted but not finished, and never tried.
pub const ROUTE_CODES: [&str; 8] = ["OK", "STUCK", "JUMP", "WANTED", "DEVIATION", "LOST", "UNFINISHED", "UNTRIED"];
/// R21 S4b: route candidates per scene.
pub const ROUTE_CANDIDATES: u64 = 8;

/// R20 S2 (SECST-8): entity counts have no source.
pub const ENTITY_COUNTS: &str = "unmeasured";
/// V1-8 MO-1b: the `MOTION` deviation cap (decimetres, `LB_DEV_CAP_DM`).
pub const DEV_CAP_DM: u64 = 10_000;
/// V1-8 MO-1b (MO-1 "off-path > 1 s"): a window whose longest run of
/// consecutive off-path 1 Hz readbacks spans at least this long is excluded
/// (`CAMERA_DEVIATION`): two consecutive off readbacks are >= 1 s apart.
pub const DEVIATION_OFF_MS: u64 = 1000;
/// V1-8 MO-1b (SECMO-21, plan V1-8 revision 2; recalibrated 2026-12-16):
/// tick coverage (Director ticks / `GET_FRAME_COUNT` delta) below 4/10
/// excludes the window (`TICK_COVERAGE`), below 6/10 warns
/// (`TICK_COVERAGE_WARN`). A Director tick is a ViceHook script-fiber tick:
/// ViceHook only runs the fiber on frames where a game script calls
/// `PLAYER_PED_ID`, so one tick can span several frames (R19-02, R19-00).
/// `ticks / frames` is therefore not 1:1 and varies with the game's script
/// scheduler: healthy overnight windows measured 0.64-0.87 (vista-pan 0.64,
/// telephoto 0.70-0.73, flight-low-square 0.77, city pans 0.82-0.86, coast
/// 0.85-0.87, sanity-spin 0.83-0.84), with `SELF` max <= 212 us, zero camera
/// deviation and a valid PresentMon window; 2026-12-15 12 %-save runs
/// measured 1.00. The old 0.8 / 0.9 floors assumed 1:1 and excluded valid
/// windows. 0 frames or 0 ticks still fail closed.
pub const COVERAGE_EXCLUDE: (u64, u64) = (4, 10);
pub const COVERAGE_WARN: (u64, u64) = (6, 10);

/// Scene steps (R12 scene steps, V1-4 §2).
pub const STEPS: [&str; 15] = ["GATE", "RESET", "PIN", "WANTED", "TELEPORT", "STREAM", "STAGE", "SPAWN", "SEAT", "CAMERA", "SETTLE", "MEASURE_OPEN", "MEASURE_CLOSE", "TEARDOWN", "DONE"];

/// FIX-8 (`director/director.h`): a stall above this many ms is logged (`STALL`).
pub const GAP_MS: u64 = 2000;
/// FIX-8: the longest `STALL` outside a measure window (`LB_LOST_MS`).
pub const LOST_MS: u64 = 600_000;
/// FIX-8: the longest `STALL` inside a measure window (`LB_LOST_WINDOW_MS`).
pub const LOST_WINDOW_MS: u64 = 10_000;

/// 0.1.1 (`director/director.h` `LB_FRAME_CAP_US`): the game timer advances
/// at most about 1/15 s per frame; a step gap beyond this many us adds its
/// excess to the window's `clamp_ms`.
pub const FRAME_CAP_US: u64 = 66_667;
/// 0.1.1 (`LB_CLAMP_MAX_MS`): `clamp_ms` saturates here; a larger value is
/// refused (log fault).
pub const CLAMP_MAX_MS: u64 = 600_000;

/// 0.1.1: the window timer check, `(counter_disagree, long_frames)`. The old
/// rule: the game timer and QPC differ by more than `max(100 ms, 2%)` of the
/// window's QPC time. `clamp_ms` (`Some` only when exact: one fiber step per
/// frame) is the time the capped game timer could not count; when the old
/// rule fires and the game timer is within the same limit of `qpc_ms -
/// clamp_ms`, the long frames explain the gap: kept, `long_frames`. A timer
/// ahead of QPC is never explained (the clamp only lowers the reference).
pub fn counter_check(game_ms: u64, qpc_ms: u64, clamp_ms: Option<u64>) -> (bool, bool) {
    let tol = (qpc_ms / 50).max(100);
    let old = game_ms.abs_diff(qpc_ms) > tol;
    match clamp_ms {
        Some(c) if old => {
            let explained = game_ms.abs_diff(qpc_ms.saturating_sub(c)) <= tol;
            (!explained, explained)
        }
        _ => (old, false),
    }
}

/// 0.1.1: the scene's `MOTION`/`DENSITY` lines all show one fiber step per
/// frame (ticks == frames > 0), and there is at least one.
fn one_step_per_frame(f: &DirectorFacts, scene: u32) -> bool {
    let lines: Vec<(u64, u64)> = f.motion.iter().filter(|m| m.scene == scene).map(|m| (m.ticks, m.frames)).chain(f.density.iter().filter(|d| d.scene == scene).map(|d| (d.ticks, d.frames))).collect();
    !lines.is_empty() && lines.iter().all(|&(t, fr)| fr > 0 && t == fr)
}

/// Self-timing histogram bucket upper bounds in µs (the last is open).
pub const HIST_BOUNDS_US: [u64; 7] = [10, 20, 50, 100, 200, 500, 1000];

/// E6 (R13 §2.5): per-window in-process timing canaries. These are run
/// codes only (`DIRECTOR_DRIFT`, `DIRECTOR_SPIKE`); they exclude nothing.
pub const BUDGET_P99_US: u64 = 100;
pub const BUDGET_MAX_US: u64 = 1000;
/// FIX2 (v0.1 run 2026-12-13): the per-window Director budget. A window is
/// excluded (`DIRECTOR_BUDGET`, that window only) when its own `SELF`
/// total exceeds this share of the window's QPC time, in parts per million
/// (10,000 = 1%), ...
pub const BUDGET_WINDOW_PPM: u64 = 10_000;
/// ... or when more than this many of its steps took over
/// [`BUDGET_SLOW_STEP_US`]. The histogram's open bucket (> 1 ms) is the
/// finest slow-step count the log carries, so it stands in for "over 2 ms"
/// conservatively (a superset). A single spike, or any number of
/// sub-millisecond steps, never excludes a window.
pub const BUDGET_SLOW_STEPS: u64 = 10;

/// OL2: the most seated scenes (`SCENE <s> SEAT`) one log may hold (several
/// drives in one launch); equals the plan's seat-record cap (`mbench_pack::plan::MAX_SEATS`,
/// the Director's `LB_PLAN_MAX_SEATS`; the parity is tested in the `mbench` crate).
pub const SEATS_MAX: u32 = 4;

/// OL1: scene `x` seated the player (`SCENE <x> SEAT`) and closed clean
/// (`TEARDOWN <x> 1`, no leftover): the scenes after it may follow.
fn closed_seat(f: &DirectorFacts, x: u32) -> bool {
    let Some(bit) = 1u64.checked_shl(x) else { return false };
    f.seat_step & bit != 0 && f.td_ok & bit != 0 && f.leftover & bit == 0
}
/// The lower bound of the histogram's open bucket (µs).
pub const BUDGET_SLOW_STEP_US: u64 = HIST_BOUNDS_US[HIST_BOUNDS_US.len() - 1];

/// FIX2: `true` when a window's own `SELF` line is over the Director budget
/// ([`BUDGET_WINDOW_PPM`] of `window_qpc_ms`, or more than
/// [`BUDGET_SLOW_STEPS`] steps in the open bucket). A window of 0 ms has
/// no budget (fail closed).
pub fn self_over_budget(total_us: u64, slow_steps: u64, window_qpc_ms: u64) -> bool {
    window_qpc_ms == 0 || u128::from(total_us) * 1_000_000 > u128::from(BUDGET_WINDOW_PPM) * u128::from(window_qpc_ms) * 1000 || slow_steps > BUDGET_SLOW_STEPS
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Window {
    pub scene: u32,
    pub game_ms: u64,
    pub qpc_ms: u64,
    /// `COUNTER_DISAGREE`: the game timer and QPC differ by more than
    /// `max(100 ms, 2%)` over the window, not explained by its long frames
    /// ([`counter_check`]).
    pub counter_disagree: bool,
    /// V1-8 (SECMO-13): the absolute QPC ms of `MEASURE_OPEN` (raw log only:
    /// uptime is a weak fingerprint, so it is never serialised).
    #[serde(skip)]
    pub qpc0_ms: Option<u64>,
    /// 0.1.1: the window's long-frame excess (`None`: an older Director).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clamp_ms: Option<u64>,
    /// 0.1.1: the old timer rule fired but the long frames explain the gap
    /// (the window counts; run code `LONG_FRAMES`, a note).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub long_frames: bool,
}

/// V1-8 MO-1b: one `MOTION` line (counts only, no pose).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Motion {
    pub scene: u32,
    pub ticks: u64,
    pub frames: u64,
    pub readbacks: u64,
    pub dev_max_dm: u64,
    pub off_ms: u64,
    pub exhausted: bool,
}

/// MO-4 (SECMO4-1): one `FIRES` line (teardown: fire stops issued, fires
/// counted after them; counts only, never a position).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Drive {
    pub scene: u32,
    pub flags: u64,
}

/// R21 S4b/S6: one route candidate's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteResult {
    pub scene: u32,
    pub candidate: u32,
    pub code: &'static str,
}

impl RouteResult {
    /// Blocked (codes 1..=5): the route is not reachable on this save.
    pub fn blocked(&self) -> bool {
        ROUTE_CODES[1..=5].contains(&self.code)
    }
}

/// G1-G3: one `COMBAT <s> shots= shot_skips= blasts= blast_skips= cars=
/// cars_alive=` line (counts only): the combat scene's entity-count readback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Combat {
    pub scene: u32,
    pub shots: u64,
    pub shot_skips: u64,
    pub blasts: u64,
    pub blast_skips: u64,
    pub cars: u64,
    pub cars_alive: u64,
}

/// R26 S8: one `CROWD <s> peds=min/med/max vehicles=min/med/max [samples=n
/// bad=k]` line (counts only): the peds and vehicles within 50 m of the
/// player over the window's 1 Hz samples (min, lower median, max).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Crowd {
    pub scene: u32,
    pub peds: [u64; 3],
    pub vehicles: [u64; 3],
    /// Valid samples (`None`: the short form without `samples=`/`bad=`).
    pub samples: Option<u64>,
    pub bad: Option<u64>,
}

impl Crowd {
    /// True when the line carries at least one sample (the short form counts as one).
    pub fn has_data(&self) -> bool {
        self.samples != Some(0)
    }
}

/// R26 S8: the Director's per-count cap (`LB_CROWD_MAX`) and per-window sample cap (`LB_CROWD_SAMPLES`).
pub const CROWD_MAX: u64 = 1024;
pub const CROWD_SAMPLES_MAX: u64 = 512;

/// `min/med/max`, each at most [`CROWD_MAX`], in order.
fn triple(s: &str) -> Option<[u64; 3]> {
    let mut it = s.split('/');
    let v = [num(it.next()?)?, num(it.next()?)?, num(it.next()?)?];
    (it.next().is_none() && v[0] <= v[1] && v[1] <= v[2] && v[2] <= CROWD_MAX).then_some(v)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fires {
    pub scene: u32,
    pub stops: u64,
    pub left: u64,
}

/// MO-3 (SECMO3-8): one `DENSITY` line (counts of ticks and frames only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Density {
    pub scene: u32,
    pub ticks: u64,
    pub frames: u64,
    pub missed: u64,
}

/// MO-3 (SECMO3-8): one clock or weather readback and where it was taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorldReadback {
    pub scene: u32,
    /// `clock` or `weather`.
    pub kind: &'static str,
    /// True for the window-open readback (right before `MEASURE_OPEN`).
    pub at_open: bool,
    pub ok: bool,
}

/// V1-8 MO-1b: the exclusion codes of one window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowExclusion {
    pub scene: u32,
    pub codes: Vec<&'static str>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SelfTime {
    pub scene: u32,
    pub steps: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub hist: [u64; 8],
    /// The p99 bucket's upper bound (µs; `None` for the open bucket).
    pub p99_le_us: Option<u64>,
}

/// Parsed facts of one Director log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DirectorFacts {
    pub lines: u32,
    pub hook_version: Option<String>,
    pub game_build: Option<u64>,
    pub armed: u32,
    pub dormant: Vec<String>,
    pub refusals: Vec<String>,
    pub scenes_done: u32,
    pub readbacks: u32,
    pub readbacks_ok: u32,
    pub windows: Vec<Window>,
    pub self_time: Vec<SelfTime>,
    pub heartbeats: u32,
    pub gaps: u32,
    pub teardowns: u32,
    pub teardowns_incomplete: u32,
    pub ended: bool,
    pub log_cap: bool,
    /// FIX-8: `STALL` lines, the longest one (ms), and those inside a window.
    pub stalls: u32,
    pub stall_max_ms: u64,
    pub window_stalls: u32,
    /// FIX-8 (SECFIX8-4c): `READBACK <s> coords 0` lines (run invalid unless
    /// the scene is a non-anchor `ANCHOR_UNREACHED` skip; R31).
    pub coords_readbacks_failed: u32,
    /// R31: bit mask of the scenes with a `READBACK <s> coords 0` line
    /// (scene < 64; not serialised).
    #[serde(skip)]
    coords_failed: u64,
    /// V1-5b.VS (SECVS-12): the Director saw the host's go event (`GO`).
    pub go: bool,
    /// A `SCENE` line has been seen (a later `GO` is foreign).
    #[serde(skip)]
    scene_seen: bool,
    /// V1-5b.VS (SECVS-2): `scenes=` of the first `ARMED` line.
    pub armed_scenes: u64,
    /// V1-5b.VS (SECVS-12): the scenes of the `SKIP` lines, in log order.
    pub skips: Vec<u32>,
    /// V1-8 MO-1b (SECMO-7): the scenes of the `SKIP <s> CAMERA_NOT_RENDERING`
    /// lines (also in `skips`).
    pub camera_skips: Vec<u32>,
    /// R20 S2: the skip lists by reason (`skips` keeps every outcome skip).
    pub anchor_skips: Vec<u32>,
    pub spawn_skips: Vec<u32>,
    pub route_skips: Vec<u32>,
    /// R20 S2 (SECST-3): `SKIP <s> VEHICLE_LEFTOVER` (not an outcome).
    pub leftovers: Vec<u32>,
    /// R21 S4a (SECDR-6): `SKIP <s> SEAT_FAILED` (an outcome).
    pub seat_skips: Vec<u32>,
    /// R21 S4a (SECDR-3): `SKIP <s> UNSEAT_FAILED` (not an outcome).
    pub unseat_failed: Vec<u32>,
    #[serde(skip)]
    seat_step: u64,
    /// R20 S2: the scene of the `SCENE <s> SPAWN` line, if any.
    pub spawn_scene: Option<u32>,
    /// R20 S2: SECMO4-3 (b) at the SPAWN line: every earlier scene had its
    /// single WINDOW/SKIP and `TEARDOWN <e> 1`.
    pub spawn_prior_ok: bool,
    pub drive: Vec<Drive>,
    /// R21 S4b/S6: `ROUTE <s> <k> <code>` lines in log order.
    pub routes: Vec<RouteResult>,
    /// R21 player guard: `PLAYER <s> <u>` (scene, bits) per window.
    pub player: Vec<Drive>,
    /// Optional z diagnostics of the `PLAYER` lines (decimetres; `z0`/`zmin`
    /// carry +10000): (scene, z0, zmin, max single-step drop). Diagnostic only.
    pub player_z: Vec<(u32, u64, u64, u64)>,
    #[serde(skip)]
    playered: u64,
    /// G1-G3: `COMBAT` lines (one per window of the combat scene).
    pub combat: Vec<Combat>,
    #[serde(skip)]
    combated: u64,
    /// R26 S8: `CROWD` lines (one per window of a crowd scene; optional).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub crowd: Vec<Crowd>,
    #[serde(skip)]
    crowded: u64,
    #[serde(skip)]
    spawned: u64,
    #[serde(skip)]
    drived: u64,
    #[serde(skip)]
    leftover: u64,
    #[serde(skip)]
    td_ok: u64,
    /// OL1/OL2: the seated scenes whose spawn came before the current
    /// `spawn_scene` (drives before combat or before the next drive in one
    /// launch), in log order, each closed with `TEARDOWN <s> 1`.
    #[serde(skip)]
    seat_spawn_scenes: Vec<u32>,
    /// OL1: the scenes of the `SCENE <s> RESET` lines.
    #[serde(skip)]
    reset: u64,
    /// V1-8 MO-1b: the `MOTION` lines.
    pub motion: Vec<Motion>,
    /// MO-3: the `DENSITY` lines.
    pub density: Vec<Density>,
    /// MO-4: the `FIRES` lines.
    pub fires: Vec<Fires>,
    #[serde(skip)]
    fired: u64,
    /// MO-3: the clock and weather readbacks, classified by position.
    pub world_readbacks: Vec<WorldReadback>,
    /// MO-3: clock/weather readbacks not yet classified (the next line decides).
    #[serde(skip)]
    pending: Vec<(u32, &'static str, bool)>,
    /// MO-3: `SCENE <s> PIN` seen; a `DENSITY` seen; an open clock / weather readback seen.
    #[serde(skip)]
    pinned: u64,
    #[serde(skip)]
    densitied: u64,
    #[serde(skip)]
    open_clock: u64,
    #[serde(skip)]
    open_weather: u64,
    /// Per-scene bit masks (scene < 64): `SCENE <s> TELEPORT` seen, a
    /// teardown (`SCENE <s> TEARDOWN` or `TEARDOWN <s>`) seen, a window
    /// opened, a `SKIP` seen.
    #[serde(skip)]
    teleported: u64,
    #[serde(skip)]
    torn_down: u64,
    /// FIX4: the teardown result line `TEARDOWN <s> <ok>` seen (a `FIRES`
    /// line of that scene must come before it).
    #[serde(skip)]
    td_result: u64,
    #[serde(skip)]
    opened: u64,
    #[serde(skip)]
    skipped: u64,
    /// V1-8 MO-1b: `SCENE <s> CAMERA` / `SETTLE` seen, a `WINDOW` seen, a
    /// `MOTION` seen.
    #[serde(skip)]
    cameraed: u64,
    #[serde(skip)]
    settled: u64,
    #[serde(skip)]
    windowed: u64,
    #[serde(skip)]
    motioned: u64,
}

/// Why a log was refused as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LogStatus {
    Ok,
    Missing,
    TooLarge,
    Encoding,
    Unreadable,
    /// The last line has no LF.
    Truncated,
    /// A line that does not match the grammar (or a missing header).
    ForeignLine,
}

fn num(s: &str) -> Option<u64> {
    (!s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()) && !(s.len() > 1 && s.starts_with('0'))).then(|| s.parse().ok()).flatten()
}

/// V1-8 (SECMO-13): a decimal of at most 15 digits (an absolute QPC ms).
fn num15(s: &str) -> Option<u64> {
    (!s.is_empty() && s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit()) && !(s.len() > 1 && s.starts_with('0'))).then(|| s.parse().ok()).flatten()
}

fn kv<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.strip_prefix(key)?.strip_prefix('=')
}

fn scene(s: &str) -> Option<u32> {
    num(s).filter(|&n| n < 64).map(|n| n as u32)
}

fn flag(s: &str) -> Option<bool> {
    match s {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// p99 bucket of a histogram (upper bound in µs; `None` = open bucket).
fn p99(h: &[u64; 8]) -> Option<u64> {
    let total: u64 = h.iter().sum();
    if total == 0 {
        return Some(0);
    }
    let need = total - total / 100;
    let mut acc = 0;
    for (i, c) in h.iter().enumerate() {
        acc += c;
        if acc >= need {
            return HIST_BOUNDS_US.get(i).copied();
        }
    }
    None
}

/// MO-3 (SECMO3-8): classify the pending clock/weather readbacks: those of
/// `open` (the scene whose `MEASURE_OPEN` follows) are its window-open
/// readbacks (one per kind, else `None`), every other is a PIN readback.
fn flush(f: &mut DirectorFacts, open: Option<u32>) -> Option<()> {
    for (scene, kind, ok) in std::mem::take(&mut f.pending) {
        let at_open = open == Some(scene);
        if at_open {
            let bit = 1u64 << scene;
            let mask = if kind == "clock" { &mut f.open_clock } else { &mut f.open_weather };
            if *mask & bit != 0 {
                return None;
            }
            *mask |= bit;
        }
        f.world_readbacks.push(WorldReadback { scene, kind, at_open, ok });
    }
    Some(())
}

/// Parse one event line into `f`; `None` = not in the grammar. `win` is the
/// scene of the open measure window (FIX-8).
fn line(f: &mut DirectorFacts, win: &mut Option<u32>, l: &str) -> Option<()> {
    let mut it = l.split(' ');
    num(it.next()?)?;
    let ev = it.next()?;
    let a: Vec<&str> = it.collect();
    // A coords readback (ARRIVE) also ends a run of clock/weather readbacks.
    if ev != "READBACK" || a.get(1) == Some(&"coords") {
        let open = match (ev, a.as_slice()) {
            ("SCENE", [s, "MEASURE_OPEN"]) => scene(s),
            _ => None,
        };
        flush(f, open)?;
    }
    match (ev, a.as_slice()) {
        ("START", [h, b]) => {
            let h = kv(h, "hook")?;
            if h.len() != 6 || !h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
                return None;
            }
            f.hook_version = Some(h.to_string());
            f.game_build = Some(num(kv(b, "build")?)?);
        }
        ("DORMANT", [c]) => f.dormant.push(CODES.iter().find(|x| *x == c)?.to_string()),
        ("REFUSE", [c]) => f.refusals.push(CODES.iter().find(|x| *x == c)?.to_string()),
        ("ARMED", [r, s, p]) => {
            num(kv(r, "records")?)?;
            let n = num(kv(s, "scenes")?)?;
            flag(kv(p, "probe")?)?;
            if f.armed == 0 {
                f.armed_scenes = n;
            }
            f.armed += 1;
        }
        // V1-5b.VS (SECVS-12): no args, at most once, after ARMED, before any SCENE.
        ("GO", []) => {
            if f.armed == 0 || f.go || f.scene_seen || f.ended {
                return None;
            }
            f.go = true;
        }
        ("SCENE", [s, st]) => {
            let sc = scene(s)?;
            f.scene_seen = true;
            STEPS.iter().find(|x| *x == st)?;
            let bit = 1u64 << sc;
            // R20 S2: after the spawn step only the spawn scene's lines. OL1: unless
            // the spawn scene was a seated scene that closed clean (TEARDOWN <x> 1):
            // then later scenes go on (the drive before combat in one launch).
            if f.spawn_scene.is_some_and(|x| x != sc && !(sc > x && closed_seat(f, x))) {
                return None;
            }
            match *st {
                // OL1: once per scene, right after its GATE (nothing else of the
                // scene yet), after an earlier seated scene that closed clean, or
                // as the first scene of the log (a session part's slice).
                "RESET" => {
                    let any = f.reset | f.pinned | f.teleported | f.spawned | f.seat_step | f.cameraed | f.settled | f.opened | f.torn_down | f.skipped;
                    let first = any == 0 && f.scenes_done == 0;
                    if any & bit != 0 || win.is_some() || !(first || (0..sc).any(|x| closed_seat(f, x))) {
                        return None;
                    }
                    f.reset |= bit;
                }
                // R20 S2 (SECST-10): once per log, after the scene's TELEPORT,
                // before its SETTLE, window and teardown; not after a skip.
                "SPAWN" => {
                    // OL1/OL2: a later spawn scene only after a seated spawn scene that
                    // closed clean; at most SEATS_MAX seated spawn scenes before the last.
                    let again = (f.seat_spawn_scenes.len() as u32) < SEATS_MAX && f.spawn_scene.is_some_and(|x| sc > x && closed_seat(f, x));
                    if (f.spawn_scene.is_some() && !again) || f.teleported & bit == 0 || (f.settled | f.opened | f.torn_down | f.skipped) & bit != 0 || win.is_some() {
                        return None;
                    }
                    if again {
                        f.seat_spawn_scenes.extend(f.spawn_scene);
                    }
                    f.spawn_scene = Some(sc);
                    f.spawned |= bit;
                    f.spawn_prior_ok = (0..sc).all(|e| {
                        let outcomes = f.windows.iter().filter(|w| w.scene == e).count() + f.skips.iter().filter(|&&k| k == e).count();
                        outcomes == 1 && f.td_ok & (1u64 << e) != 0
                    });
                }
                // R21 S4a (SECDR-6): once, after the scene's SPAWN, before its
                // SETTLE, window, teardown and any skip.
                "SEAT" => {
                    // OL2: up to SEATS_MAX seated scenes per log, each after every
                    // earlier seated scene closed clean.
                    let open_seat = (0..64u32).any(|x| f.seat_step & (1u64 << x) != 0 && !closed_seat(f, x));
                    if f.spawned & bit == 0 || open_seat || f.seat_step.count_ones() >= SEATS_MAX || (f.settled | f.opened | f.torn_down | f.skipped) & bit != 0 || win.is_some() {
                        return None;
                    }
                    f.seat_step |= bit;
                }
                "PIN" => f.pinned |= bit,
                "TELEPORT" => f.teleported |= bit,
                "TEARDOWN" => f.torn_down |= bit,
                "CAMERA" => f.cameraed |= bit,
                // SECMO-7: no settle for a skipped scene.
                "SETTLE" if f.skipped & bit != 0 => return None,
                "SETTLE" => f.settled |= bit,
                // SECVS-2: no window for a skipped scene.
                "MEASURE_OPEN" if f.skipped & bit != 0 => return None,
                "MEASURE_OPEN" => f.opened |= bit,
                _ => {}
            }
            match *win {
                // FIX-8: inside a window only the same scene's MEASURE_CLOSE.
                Some(w) if sc == w && *st == "MEASURE_CLOSE" => *win = None,
                Some(_) => return None,
                None if *st == "MEASURE_OPEN" => *win = Some(sc),
                None => {}
            }
            if *st == "DONE" {
                f.scenes_done += 1;
            }
        }
        ("READBACK", [s, k, ok]) => {
            let sc = scene(s)?;
            let ok = flag(ok)?;
            match *k {
                "coords" => {
                    if !ok {
                        f.coords_readbacks_failed += 1;
                        f.coords_failed |= 1u64 << sc;
                    }
                }
                // MO-3 (SECMO3-8): after the scene's PIN, before its teardown, never in a window.
                "clock" | "weather" => {
                    let bit = 1u64 << sc;
                    if f.armed == 0 || f.ended || win.is_some() || f.pinned & bit == 0 || f.torn_down & bit != 0 {
                        return None;
                    }
                    f.pending.push((sc, if *k == "clock" { "clock" } else { "weather" }, ok));
                }
                _ => return None,
            }
            f.readbacks += 1;
            f.readbacks_ok += u32::from(ok);
        }
        ("WINDOW", [s, g, q, rest @ ..]) if rest.len() <= 2 => {
            let scene = scene(s)?;
            if f.skipped & (1u64 << scene) != 0 {
                return None;
            }
            let (game_ms, qpc_ms) = (num(kv(g, "game_ms")?)?, num(kv(q, "qpc_ms")?)?);
            // V1-8 (SECMO-13): the optional absolute QPC ms (<= 15 digits);
            // 0.1.1: then the optional clamp_ms, never over its caps.
            let (qpc0_ms, clamp_ms) = match rest {
                [z] => (Some(num15(kv(z, "qpc0_ms")?)?), None),
                [z, c] => (Some(num15(kv(z, "qpc0_ms")?)?), Some(num(kv(c, "clamp_ms")?)?)),
                _ => (None, None),
            };
            if clamp_ms.is_some_and(|c| c > CLAMP_MAX_MS || c > qpc_ms) {
                return None;
            }
            f.windowed |= 1u64 << scene;
            // The timer check runs after the whole log (its MOTION/DENSITY lines follow).
            f.windows.push(Window { scene, game_ms, qpc_ms, counter_disagree: false, qpc0_ms, clamp_ms, long_frames: false });
        }
        // V1-8 MO-1b: once per window of a path scene, after its WINDOW,
        // before its teardown, never inside a window; fields in this order.
        ("MOTION", [s, t, fr, rb, dv, of, ex]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || (f.motioned | f.torn_down) & bit != 0 {
                return None;
            }
            let dev_max_dm = num(kv(dv, "dev_max_dm")?)?;
            if dev_max_dm > DEV_CAP_DM {
                return None;
            }
            let m = Motion {
                scene: sc,
                ticks: num(kv(t, "ticks")?)?,
                frames: num(kv(fr, "frames")?)?,
                readbacks: num(kv(rb, "readbacks")?)?,
                dev_max_dm,
                off_ms: num(kv(of, "off_ms")?)?,
                exhausted: flag(kv(ex, "exhausted")?)?,
            };
            f.motioned |= bit;
            f.motion.push(m);
        }
        // MO-3 (SECMO3-8): once per window of an every-frame scene, after its
        // WINDOW, before its teardown, never inside a window; fields in order.
        ("DENSITY", [s, t, fr, mi]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || (f.densitied | f.torn_down) & bit != 0 {
                return None;
            }
            let d = Density { scene: sc, ticks: num(kv(t, "ticks")?)?, frames: num(kv(fr, "frames")?)?, missed: num(kv(mi, "missed")?)? };
            if d.missed != d.frames.saturating_sub(d.ticks) {
                return None;
            }
            f.densitied |= bit;
            f.density.push(d);
        }
        // R20 S2 (SECST-7): once per window of the spawn scene, after its
        // WINDOW, before its teardown, never inside a window; known bits only.
        ("DRIVE", [s, u]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || f.spawned & bit == 0 || (f.drived | f.torn_down) & bit != 0 {
                return None;
            }
            let flags = num(u)?;
            if flags >> DRIVE_CODES.len() != 0 {
                return None;
            }
            f.drived |= bit;
            f.drive.push(Drive { scene: sc, flags });
        }
        // R21 player guard: once per window of a scene, after its WINDOW,
        // before its teardown, never inside a window; known bits only.
        ("PLAYER", [s, u, rest @ ..]) if rest.is_empty() || rest.len() == 3 => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || (f.playered | f.torn_down) & bit != 0 {
                return None;
            }
            let flags = num(u)?;
            if flags >> PLAYER_CODES.len() != 0 {
                return None;
            }
            if let [a, b, c] = rest {
                let (z0, zmin, drop) = (num(kv(a, "z0")?)?, num(kv(b, "zmin")?)?, num(kv(c, "drop")?)?);
                if z0 > 99999 || zmin > 99999 || drop > 99999 {
                    return None;
                }
                f.player_z.push((sc, z0, zmin, drop));
            }
            f.playered |= bit;
            f.player.push(Drive { scene: sc, flags });
        }
        // G1-G3: once per window of the combat scene, after its WINDOW, before
        // its teardown, never inside a window; counts only (cars <= 3).
        ("COMBAT", [s, a, b, c, d, e, g]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || (f.combated | f.torn_down) & bit != 0 {
                return None;
            }
            let x = Combat { scene: sc, shots: num(kv(a, "shots")?)?, shot_skips: num(kv(b, "shot_skips")?)?, blasts: num(kv(c, "blasts")?)?, blast_skips: num(kv(d, "blast_skips")?)?, cars: num(kv(e, "cars")?)?, cars_alive: num(kv(g, "cars_alive")?)? };
            if x.cars > 3 || x.cars_alive > x.cars {
                return None;
            }
            f.combated |= bit;
            f.combat.push(x);
        }
        // R26 S8: once per window of a crowd scene, after its WINDOW, before its
        // teardown, never inside a window; ordered triples, all zero without a sample.
        ("CROWD", [s, p, v, rest @ ..]) if rest.is_empty() || rest.len() == 2 => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || f.windowed & bit == 0 || (f.crowded | f.torn_down) & bit != 0 {
                return None;
            }
            let x = Crowd {
                scene: sc,
                peds: triple(kv(p, "peds")?)?,
                vehicles: triple(kv(v, "vehicles")?)?,
                samples: match rest {
                    [n, _] => Some(num(kv(n, "samples")?)?),
                    _ => None,
                },
                bad: match rest {
                    [_, b] => Some(num(kv(b, "bad")?)?),
                    _ => None,
                },
            };
            if x.samples.is_some_and(|n| n > CROWD_SAMPLES_MAX || (n == 0 && (x.peds != [0; 3] || x.vehicles != [0; 3]))) {
                return None;
            }
            f.crowded |= bit;
            f.crowd.push(x);
        }
        // R21 S4b/S6: once per candidate of the seated spawn scene, before its
        // teardown result; inside or outside a window.
        ("ROUTE", [s, k, c]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            let k = num(k)?;
            let c = num(c)?;
            if f.armed == 0 || f.ended || f.seat_step & bit == 0 || f.td_result & bit != 0 || k >= ROUTE_CANDIDATES || c >= ROUTE_CODES.len() as u64 {
                return None;
            }
            if f.routes.iter().any(|r| r.scene == sc && u64::from(r.candidate) == k) {
                return None;
            }
            f.routes.push(RouteResult { scene: sc, candidate: k as u32, code: ROUTE_CODES[c as usize] });
        }
        // MO-4 (SECMO4-1): once per scene, in its teardown, at least one stop.
        // FIX4: the C Director writes it inside teardown(), i.e. after the
        // `SCENE <s> TEARDOWN` step (or after a `REFUSE`, which tears down
        // without that step) and before the `TEARDOWN <s> <ok>` result line:
        // `SCENE 2 TEARDOWN` / `FIRES 2 stops=4 left=0` / `TEARDOWN 2 1`.
        ("FIRES", [s, st, l]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || (f.fired | f.td_result) & bit != 0 {
                return None;
            }
            let x = Fires { scene: sc, stops: num(kv(st, "stops")?)?, left: num(kv(l, "left")?)? };
            if x.stops == 0 {
                return None;
            }
            f.fired |= bit;
            f.fires.push(x);
        }
        ("SELF", [s, n, t, m, h]) => {
            let scene = scene(s)?;
            let hs: Vec<u64> = kv(h, "hist")?.split(',').map(num).collect::<Option<Vec<_>>>()?;
            let hist: [u64; 8] = hs.try_into().ok()?;
            let steps = num(kv(n, "steps")?)?;
            if hist.iter().sum::<u64>() != steps {
                return None;
            }
            f.self_time.push(SelfTime { scene, steps, total_us: num(kv(t, "total_us")?)?, max_us: num(kv(m, "max_us")?)?, p99_le_us: p99(&hist), hist });
        }
        ("HEARTBEAT", []) => f.heartbeats += 1,
        ("GAP", [ms]) => {
            num(ms)?;
            f.gaps += 1;
        }
        ("STALL", [s, ms]) => {
            scene(s)?;
            let ms = num(ms)?;
            let cap = if win.is_some() { LOST_WINDOW_MS } else { LOST_MS };
            if f.armed == 0 || f.ended || ms <= GAP_MS || ms > cap {
                return None;
            }
            f.stalls += 1;
            f.stall_max_ms = f.stall_max_ms.max(ms);
            f.window_stalls += u32::from(win.is_some());
        }
        ("TEARDOWN", [s, ok]) => {
            let bit = 1u64 << scene(s)?;
            // R20 S2 (SECST-3): a vehicle leftover forces the result 0.
            if f.leftover & bit != 0 && flag(ok)? {
                return None;
            }
            // R21 S4a (SECDR-3): an unconfirmed unseat leaves the vehicle.
            if f.unseat_failed.contains(&scene(s)?) && f.leftover & bit == 0 {
                return None;
            }
            if flag(ok)? {
                f.td_ok |= bit;
            }
            f.torn_down |= 1u64 << scene(s)?;
            f.td_result |= 1u64 << scene(s)?;
            f.teardowns += 1;
            f.teardowns_incomplete += u32::from(!flag(ok)?);
        }
        // V1-5b.VS (SECVS-12): literal code, once per scene, after its
        // TELEPORT, before its teardown, never with a window of that scene.
        // V1-8 MO-1b (SECMO-7): CAMERA_NOT_RENDERING after its CAMERA,
        // before its SETTLE and teardown; one SKIP per scene of either reason.
        // R20 S2 (SECST-3): in the spawn scene's teardown, before the result line.
        ("SKIP", [s, "VEHICLE_LEFTOVER"]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            let tearing = f.torn_down & bit != 0 || !f.refusals.is_empty();
            if f.armed == 0 || f.ended || win.is_some() || f.spawned & bit == 0 || !tearing || (f.td_result | f.leftover) & bit != 0 {
                return None;
            }
            f.leftover |= bit;
            f.leftovers.push(sc);
        }
        // R21 S4a (SECDR-3): in the seated spawn scene's teardown, before its
        // VEHICLE_LEFTOVER and the result line; at most once.
        ("SKIP", [s, "UNSEAT_FAILED"]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            let tearing = f.torn_down & bit != 0 || !f.refusals.is_empty();
            if f.armed == 0 || f.ended || win.is_some() || f.seat_step & bit == 0 || !tearing || (f.td_result | f.leftover) & bit != 0 || f.unseat_failed.contains(&sc) {
                return None;
            }
            f.unseat_failed.push(sc);
        }
        ("SKIP", [s, reason]) => {
            let sc = scene(s)?;
            let bit = 1u64 << sc;
            if f.armed == 0 || f.ended || win.is_some() || (f.torn_down | f.opened | f.skipped) & bit != 0 {
                return None;
            }
            match *reason {
                "ANCHOR_UNREACHED" if f.teleported & bit != 0 => f.anchor_skips.push(sc),
                "CAMERA_NOT_RENDERING" if f.cameraed & bit != 0 && f.settled & bit == 0 => f.camera_skips.push(sc),
                // R20 S2 (SECST-2): after the scene's SPAWN step.
                "SPAWN_UNRESOLVED" if f.spawned & bit != 0 => f.spawn_skips.push(sc),
                // R20 S2: the route gate runs before the spawn; R21 S4b: or
                // after the seat, every route candidate blocked.
                "ROUTE_BLOCKED" if f.teleported & bit != 0 && (f.spawned & bit == 0 || f.seat_step & bit != 0) => f.route_skips.push(sc),
                // R21 S4a (SECDR-6): after the scene's SEAT step.
                "SEAT_FAILED" if f.seat_step & bit != 0 => f.seat_skips.push(sc),
                _ => return None,
            }
            f.skipped |= bit;
            f.skips.push(sc);
        }
        ("END", []) => f.ended = true,
        _ => return None,
    }
    Some(())
}

/// Parse the raw bytes of a Director log (fail closed on anything outside
/// the grammar).
pub fn parse(b: &[u8]) -> Result<DirectorFacts, LogStatus> {
    if b.len() as u64 > LOG_CAP {
        return Err(LogStatus::TooLarge);
    }
    if !b.iter().all(|&c| c == b'\n' || (b' '..=b'~').contains(&c)) {
        return Err(LogStatus::Encoding);
    }
    if !b.ends_with(b"\n") {
        return Err(LogStatus::Truncated);
    }
    let s = std::str::from_utf8(b).map_err(|_| LogStatus::Encoding)?;
    let lines: Vec<&str> = s[..s.len() - 1].split('\n').collect();
    if lines.first() != Some(&HEADER) {
        return Err(LogStatus::ForeignLine);
    }
    let mut f = DirectorFacts { lines: lines.len() as u32, ..DirectorFacts::default() };
    let mut win = None;
    for (i, l) in lines.iter().enumerate().skip(1) {
        if l.len() > LINE_MAX || f.log_cap {
            return Err(LogStatus::ForeignLine);
        }
        if *l == "LOG_CAP" && i == lines.len() - 1 {
            f.log_cap = true;
            continue;
        }
        line(&mut f, &mut win, l).ok_or(LogStatus::ForeignLine)?;
    }
    flush(&mut f, None).ok_or(LogStatus::ForeignLine)?;
    // 0.1.1: the timer check of every window, with its clamp only when exact.
    let verdicts: Vec<(bool, bool)> = f.windows.iter().map(|w| counter_check(w.game_ms, w.qpc_ms, w.clamp_ms.filter(|_| one_step_per_frame(&f, w.scene)))).collect();
    for (w, (dis, long)) in f.windows.iter_mut().zip(verdicts) {
        (w.counter_disagree, w.long_frames) = (dis, long);
    }
    Ok(f)
}

/// The host-side facts the log cannot carry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct HostFacts {
    /// The run verb opened and held the consumed-arm marker.
    pub marker_held: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Analysis {
    pub schema: &'static str,
    pub director_log: LogStatus,
    pub director: Option<DirectorFacts>,
    pub hook_log: FileStatus,
    pub hook_faults: u32,
    pub plugins_unloaded: u32,
    pub host: HostFacts,
    /// Run-invalid codes (empty = valid).
    pub invalid: Vec<&'static str>,
    /// E6 budget and canary codes (V1-8: and the motion window codes).
    pub codes: Vec<&'static str>,
    /// V1-8 MO-1b: per-window exclusions from the `MOTION` lines (a scene
    /// listed here is not a result).
    pub window_exclusions: Vec<WindowExclusion>,
    /// V1-8 MO-1c (SECMO-11): per-window warnings from the `MOTION` lines
    /// (`TICK_COVERAGE_WARN`; the window stays a result), so the Python
    /// window cut takes every motion code from this output.
    pub window_warnings: Vec<WindowExclusion>,
    /// R20 S2 (SECST-8): always [`ENTITY_COUNTS`] ("unmeasured").
    pub entity_counts: &'static str,
    /// R20 S2 (SECST-11, SECMO4-3): `Some("SPAWN_CRASH")` when a crash after
    /// the spawn gate is the only problem; never valid.
    pub partial: Option<&'static str>,
}

impl Analysis {
    /// Valid = no invalid code and no partial state (a partial run is not valid).
    pub fn valid(&self) -> bool {
        self.invalid.is_empty() && self.partial.is_none()
    }
    /// 0 valid, 3 invalid (fail closed).
    pub fn exit(&self) -> u8 {
        if self.valid() {
            0
        } else {
            3
        }
    }
}

/// Count `plugins unloaded` and `faulted` ViceHook log lines (message part).
pub fn hook_lines(lines: &[String]) -> (u32, u32) {
    let msg = |l: &str| if l.len() > 15 && l.as_bytes()[0] == b'[' { l[15..].to_string() } else { l.to_string() };
    let unloaded = lines.iter().filter(|l| msg(l).starts_with("plugins unloaded")).count() as u32;
    let faulted = lines.iter().filter(|l| msg(l).contains("faulted")).count() as u32;
    (unloaded, faulted)
}

/// Analyse a Director log (raw bytes or its read status) and the ViceHook
/// log lines, applying SECV14-1 (a)-(c), SECV14-7 and E6 again, fail closed.
/// SECVS-2: each scene `0..armed_scenes` has exactly one `WINDOW` or one
/// `SKIP` (not both), and no `WINDOW`/`SKIP` names a scene outside that range.
fn scenes_accounted(f: &DirectorFacts) -> bool {
    if f.armed_scenes > 64 {
        return false;
    }
    let n = f.armed_scenes as u32;
    if f.windows.iter().any(|w| w.scene >= n) || f.skips.iter().any(|&s| s >= n) {
        return false;
    }
    (0..n).all(|s| f.windows.iter().filter(|w| w.scene == s).count() + f.skips.iter().filter(|&&k| k == s).count() == 1)
}

pub fn analyze(director: Result<Vec<u8>, LogStatus>, hook: Result<Vec<String>, FileStatus>, host: HostFacts) -> Analysis {
    let (ds, d) = match director.and_then(|b| parse(&b)) {
        Ok(f) => (LogStatus::Ok, Some(f)),
        Err(s) => (s, None),
    };
    let (hs, unloaded, faults) = match &hook {
        Ok(l) => {
            let (u, f) = hook_lines(l);
            (FileStatus::Ok, u, f)
        }
        Err(s) => (*s, 0, 0),
    };
    let mut invalid = Vec::new();
    let mut codes = Vec::new();
    let mut window_exclusions = Vec::new();
    let mut window_warnings = Vec::new();
    if ds != LogStatus::Ok {
        invalid.push("DIRECTOR_LOG_REFUSED");
    }
    if hs.refused() {
        invalid.push("VH_LOG_REFUSED");
    }
    if unloaded > 0 {
        invalid.push("PLUGINS_UNLOADED");
    }
    if faults > 0 {
        invalid.push("VICEHOOK_FAULT");
    }
    if let Some(f) = &d {
        if f.armed > 1 {
            invalid.push("ARMED_TWICE");
        }
        if f.armed >= 1 && !host.marker_held {
            invalid.push("ARM_MARKER_MISSED");
        }
        if f.armed >= 1 && !f.ended {
            invalid.push("DIRECTOR_NO_END");
        }
        if f.log_cap {
            invalid.push("LOG_CAP");
        }
        if !f.refusals.is_empty() {
            invalid.push("DIRECTOR_REFUSED");
        }
        if f.gaps > 0 {
            invalid.push("THREAD_LOST");
        }
        if f.teardowns_incomplete > 0 {
            invalid.push("TEARDOWN_INCOMPLETE");
        }
        // FIX-8 (SECFIX8-4c): a scene measured away from its anchor. R31: a
        // `coords 0` of a non-anchor scene that is skipped ANCHOR_UNREACHED
        // is that skip's own readback, not a mismatch; any other stays invalid.
        let paired_skip: u64 = f.anchor_skips.iter().filter(|&&s| s != 0).fold(0u64, |m, &s| m | (1u64 << s));
        if f.coords_readbacks_failed > 0 && f.coords_failed & !paired_skip != 0 {
            invalid.push("READBACK_MISMATCH");
        }
        // V1-5b.VS (SECVS-2): every ARMED scene ends in exactly one WINDOW or
        // one SKIP; at least one WINDOW; a skip is never a result.
        // BUILD-DECISION-10: applies once the log saw GO or any SCENE line
        // (an ARMED log with neither, e.g. the testkit stub Director, keeps
        // its V1-5b.1 verdict; the VS Director logs GO before any SCENE).
        if f.armed >= 1 && (f.go || f.scene_seen) {
            if !scenes_accounted(f) {
                invalid.push("SCENE_UNACCOUNTED");
            }
            if f.windows.is_empty() {
                invalid.push("NO_WINDOW");
            }
            // R31: the anchor scene (scene 0) unreachable stays invalid; a
            // non-anchor scene's unreachable anchor is a per-scene skip and a
            // run code only (the score card marks the run partial).
            if f.anchor_skips.contains(&0) {
                invalid.push("ANCHOR_UNREACHED");
            }
            if f.anchor_skips.iter().any(|&s| s != 0) {
                codes.push("ANCHOR_UNREACHED");
            }
            // V1-8 (SECMO-7, plan V1-8 revision 2): a camera skip invalidates the run.
            if !f.camera_skips.is_empty() {
                invalid.push("CAMERA_NOT_RENDERING");
            }
        }
        // V1-8 MO-1b: the motion window exclusions and the coverage warning.
        for m in &f.motion {
            if m.off_ms >= DEVIATION_OFF_MS {
                add_code(&mut window_exclusions, &mut codes, m.scene, "CAMERA_DEVIATION");
            }
            if m.frames == 0 || m.ticks * COVERAGE_EXCLUDE.1 < m.frames * COVERAGE_EXCLUDE.0 {
                add_code(&mut window_exclusions, &mut codes, m.scene, "TICK_COVERAGE");
            } else if m.ticks * COVERAGE_WARN.1 < m.frames * COVERAGE_WARN.0 {
                add_code(&mut window_warnings, &mut codes, m.scene, "TICK_COVERAGE_WARN");
            }
            if m.exhausted {
                add_code(&mut window_exclusions, &mut codes, m.scene, "PATH_EXHAUSTED");
            }
        }
        // MO-3 (SECMO3-8, -13): the DENSITY tick coverage (the same script-tick floors).
        for d in &f.density {
            if d.frames == 0 || d.ticks * COVERAGE_EXCLUDE.1 < d.frames * COVERAGE_EXCLUDE.0 {
                add_code(&mut window_exclusions, &mut codes, d.scene, "DENSITY_TICK_MISSED");
            } else if d.ticks * COVERAGE_WARN.1 < d.frames * COVERAGE_WARN.0 {
                add_code(&mut window_warnings, &mut codes, d.scene, "DENSITY_TICK_WARN");
            }
        }
        // R20 S2: spawn and route skips are run codes (SKIP, not FAIL); a
        // vehicle left in the world invalidates; drive bits exclude windows.
        if !f.spawn_skips.is_empty() {
            codes.push("SPAWN_UNRESOLVED");
        }
        if !f.route_skips.is_empty() || f.routes.iter().any(RouteResult::blocked) {
            codes.push("ROUTE_BLOCKED");
        }
        if !f.leftovers.is_empty() {
            invalid.push("VEHICLE_LEFTOVER");
        }
        // R21 S4a: a seat that did not take is a run code; an unseat that was
        // not confirmed (the vehicle left in place) invalidates.
        if !f.seat_skips.is_empty() {
            codes.push("SEAT_FAILED");
        }
        if !f.unseat_failed.is_empty() {
            invalid.push("UNSEAT_FAILED");
        }
        for x in &f.drive {
            for (i, c) in DRIVE_CODES.iter().enumerate() {
                if x.flags & (1 << i) != 0 {
                    add_code(&mut window_exclusions, &mut codes, x.scene, c);
                }
            }
        }
        // R21 player guard: a dead, drowned or fallen player excludes the window.
        for x in &f.player {
            for (i, c) in PLAYER_CODES.iter().enumerate() {
                if x.flags & (1 << i) != 0 {
                    add_code(&mut window_exclusions, &mut codes, x.scene, c);
                }
            }
        }
        // MO-4 (SECMO4-1): fires left after the stops warn on the scene's window.
        for x in &f.fires {
            if x.left > 0 && f.windowed & (1u64 << x.scene) != 0 {
                add_code(&mut window_warnings, &mut codes, x.scene, "FIRE_LEFTOVER");
            }
        }
        // MO-3 (SECMO3-8): a window-open mismatch excludes that window; a PIN
        // mismatch warns (on the scene's window, when it has one).
        for r in &f.world_readbacks {
            if r.ok {
                continue;
            }
            let has_window = f.windows.iter().any(|w| w.scene == r.scene);
            // FIX2: the weather readback (GET_NEXT_WEATHER_TYPE_HASH_NAME)
            // is not proven to report the pinned weather in this build (v0.1
            // run: every weather readback 0, every clock readback 1), so any
            // weather mismatch is the warning WEATHER_UNVERIFIED and never
            // excludes; residual until an in-game probe proves a readback.
            let c = match (r.at_open, r.kind) {
                (true, "clock") => {
                    add_code(&mut window_exclusions, &mut codes, r.scene, "CLOCK_DRIFT");
                    continue;
                }
                (false, "clock") => "CLOCK_PIN_MISMATCH",
                _ => "WEATHER_UNVERIFIED",
            };
            if has_window {
                add_code(&mut window_warnings, &mut codes, r.scene, c);
            } else if !codes.contains(&c) {
                codes.push(c);
            }
        }
        // FIX-8: tolerated stalls are not invalidating; a window stall makes
        // that scene inconclusive for cards and verdicts (V1-5b, SECFIX8-4b).
        if f.stalls > 0 {
            codes.push("DIRECTOR_STALL");
        }
        if f.window_stalls > 0 {
            codes.push("WINDOW_STALL");
        }
        if f.windows.iter().any(|w| w.counter_disagree) {
            codes.push("COUNTER_DISAGREE");
        }
        // 0.1.1: a window kept because its long frames explain the timer gap (a note).
        if f.windows.iter().any(|w| w.long_frames) {
            codes.push("LONG_FRAMES");
        }
        // FIX2: the budget is per window; an over-budget SELF excludes its
        // own window only (a SELF of a scene without a window is a run code).
        for s in &f.self_time {
            let w = f.windows.iter().find(|w| w.scene == s.scene);
            if self_over_budget(s.total_us, s.hist[7], w.map_or(0, |w| w.qpc_ms)) {
                if w.is_some() {
                    add_code(&mut window_exclusions, &mut codes, s.scene, "DIRECTOR_BUDGET");
                } else {
                    codes.push("DIRECTOR_BUDGET");
                }
            }
            if s.max_us > BUDGET_MAX_US {
                codes.push("DIRECTOR_SPIKE");
            }
            if s.p99_le_us.is_none_or(|p| p > BUDGET_P99_US) {
                codes.push("DIRECTOR_DRIFT");
            }
        }
    }
    // R20 S2 (SECST-11): ViceHook spawn lines and the SPAWN_CRASH partial state.
    let mut partial = None;
    if let Ok(lines) = &hook {
        let sp = spawn_hook(lines, d.as_ref().and_then(|f| f.spawn_scene), d.as_ref().map_or(&[][..], |f| &f.seat_spawn_scenes[..]));
        codes.extend(sp.codes.iter().copied());
        if sp.foreign {
            invalid.push("SPAWN_FOREIGN");
        }
        if let Some(f) = d.as_ref().filter(|f| f.spawn_scene.is_some_and(|s| u64::from(s) + 1 == f.armed_scenes) && f.spawn_prior_ok) {
            let s = f.spawn_scene.expect("spawn scene");
            let only_spawn_unaccounted = (0..s).all(|e| f.windows.iter().filter(|w| w.scene == e).count() + f.skips.iter().filter(|&&k| k == e).count() == 1);
            let convertible = |c: &str| match c {
                "DIRECTOR_NO_END" => true,
                "SCENE_UNACCOUNTED" => only_spawn_unaccounted,
                "VICEHOOK_FAULT" => sp.gate.is_some() && sp.faults_before_gate == 0,
                _ => false,
            };
            if sp.gate.is_some() && !sp.foreign && !invalid.is_empty() && invalid.iter().all(|c| convertible(c)) {
                partial = Some("SPAWN_CRASH");
                codes.push("SPAWN_CRASH");
                invalid.clear();
            }
        }
    }
    codes.sort_unstable();
    codes.dedup();
    Analysis { schema: ANALYZE_SCHEMA, director_log: ds, director: d, hook_log: hs, hook_faults: faults, plugins_unloaded: unloaded, host, invalid, codes, window_exclusions, window_warnings, entity_counts: ENTITY_COUNTS, partial }
}

/// R20 S2: what the ViceHook log says about the spawn.
struct SpawnHook {
    /// Index of the single `lbench-director: SPAWN_GATE <s>` line (for the
    /// logged spawn scene); `None` when absent, repeated or for another scene.
    gate: Option<usize>,
    faults_before_gate: u32,
    foreign: bool,
    codes: Vec<&'static str>,
}

fn spawn_hook(lines: &[String], spawn_scene: Option<u32>, seat_spawn_scenes: &[u32]) -> SpawnHook {
    let msg = |l: &str| if l.len() > 15 && l.as_bytes()[0] == b'[' { l[15..].to_string() } else { l.to_string() };
    let msgs: Vec<String> = lines.iter().map(|l| msg(l)).collect();
    let all: Vec<usize> = msgs.iter().enumerate().filter(|(_, m)| m.starts_with("lbench-director: SPAWN_GATE ")).map(|(i, _)| i).collect();
    let want = spawn_scene.map(|s| format!("lbench-director: SPAWN_GATE {s}"));
    // OL1/OL2: every earlier seated spawn scene (each drive before combat or
    // before the next drive) has exactly one gate, in log order, before every
    // gate of the last spawn scene.
    let early: Vec<String> = seat_spawn_scenes.iter().map(|s| format!("lbench-director: SPAWN_GATE {s}")).collect();
    let k = early.len();
    let early_ok = all.len() >= k && all[..k].iter().zip(&early).all(|(i, e)| msgs[*i] == *e) && all[k..].iter().all(|i| !early.contains(&msgs[*i]));
    let gates: Vec<usize> = if early_ok { all[k..].to_vec() } else { all.clone() };
    // G2: one gate per spawn call; the combat scene makes up to 3, all for the spawn scene.
    let gate = match gates.as_slice() {
        [g, ..] if early_ok && gates.len() <= 3 && gates.iter().all(|i| want.as_deref() == Some(msgs[*i].as_str())) => Some(*g),
        _ => None,
    };
    // The hook's spawn lines follow the first gate (OL1: the seated scene's, if any).
    let first = gate.and(all.first().copied());
    let mut out = SpawnHook { gate, faults_before_gate: 0, foreign: !all.is_empty() && gate.is_none(), codes: Vec::new() };
    for (i, m) in msgs.iter().enumerate() {
        if m.contains("faulted") && gate.is_none_or(|g| i < g) {
            out.faults_before_gate += 1;
        }
        if ["spawnPed:", "spawnObject:", "giveWeapon:"].iter().any(|p| m.starts_with(p)) {
            out.foreign = true;
        } else if m.starts_with("spawnVehicle:") {
            match (gate, crate::log::SPAWN_HOOK_LINES.iter().find(|(l, _)| l == m)) {
                (Some(_), Some((_, c))) if first.is_some_and(|f0| i > f0) => out.codes.push(c),
                _ => out.foreign = true,
            }
        }
    }
    out
}

/// One window code into the per-scene list (one entry per scene, codes in
/// first-seen order) and the run's code list.
fn add_code(list: &mut Vec<WindowExclusion>, codes: &mut Vec<&'static str>, scene: u32, code: &'static str) {
    codes.push(code);
    match list.iter_mut().find(|w| w.scene == scene) {
        Some(w) if !w.codes.contains(&code) => w.codes.push(code),
        Some(_) => {}
        None => list.push(WindowExclusion { scene, codes: vec![code] }),
    }
}

/// Read `D\lbench-director.log` through the capped reader.
pub fn read_director_log(dir: &Path) -> Result<Vec<u8>, LogStatus> {
    use mbench_detect::fsread::{self, ReadErr};
    let p = dir.join(DIRECTOR_LOG);
    if !fsread::exists_nofollow(&p) {
        return Err(LogStatus::Missing);
    }
    match fsread::read_capped(&p, LOG_CAP) {
        Ok(b) => Ok(b),
        Err(ReadErr::TooLarge) => Err(LogStatus::TooLarge),
        Err(ReadErr::Missing) => Err(LogStatus::Missing),
        Err(_) => Err(LogStatus::Unreadable),
    }
}

/// `analyze-director --dir D`: the copied Director log and `ViceHook.log`.
pub fn analyze_dir(dir: &Path, host: HostFacts) -> Analysis {
    analyze(read_director_log(dir), crate::log::read_log(dir, crate::log::HOOK_LOG), host)
}

/// Decode in-memory ViceHook log bytes (the run verb's live tail).
pub fn hook_from_bytes(b: &[u8]) -> Result<Vec<String>, FileStatus> {
    decode(b)
}

/// V1-4 (V4-6, BUILD-DECISION): the compiled-in runtime profile for the
/// run verb's offline-config call site. The `mbench` binary crate has no
/// normal `mbench-runtime` dependency and its `[dependencies]` stay
/// unchanged (PV14-9), so the profile reaches it through this module. No
/// input path: the profile is embedded (E3-8).
pub fn launch_profile() -> &'static mbench_runtime::RuntimeProfile {
    mbench_runtime::larp()
}

/// The launch tool's base env names (`Get-VhPlannedEnv` in
/// `tools/run-test.ps1`): the profile's always-on launch defaults and its
/// timed input-script variable.
pub fn tool_base_env() -> Vec<String> {
    let p = launch_profile();
    let mut v: Vec<String> = p.env.launch_defaults.iter().filter(|d| d.when == mbench_runtime::LaunchWhen::Always).map(|d| d.name.as_str().to_string()).collect();
    v.push(p.input.timed_script_var.as_str().to_string());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_log() -> String {
        [
            HEADER,
            "5 START hook=000600 build=1794606036",
            "40 ARMED records=8 scenes=1 probe=1",
            "41 SCENE 0 GATE",
            "45 SCENE 0 PIN",
            "50 READBACK 0 clock 1",
            "51 READBACK 0 coords 1",
            "60 SCENE 0 MEASURE_OPEN",
            "40060 SCENE 0 MEASURE_CLOSE",
            "40061 WINDOW 0 game_ms=40000 qpc_ms=40001",
            "40062 SELF 0 steps=2400 total_us=12000 max_us=80 hist=2000,300,100,0,0,0,0,0",
            "40063 TEARDOWN 0 1",
            "40064 SCENE 0 DONE",
            "40100 HEARTBEAT",
            "40200 END",
        ]
        .join("\n")
            + "\n"
    }

    #[test]
    fn vs_go_line_grammar() {
        let l = ok_log();
        let go = l.replace("41 SCENE 0 GATE", "40 GO\n41 SCENE 0 GATE");
        let d = parse(go.as_bytes()).expect("GO after ARMED, before SCENE");
        assert!(d.go);
        assert!(!parse(l.as_bytes()).unwrap().go, "ARMED without GO still parses");
        let twice = l.replace("41 SCENE 0 GATE", "40 GO\n40 GO\n41 SCENE 0 GATE");
        assert_eq!(parse(twice.as_bytes()), Err(LogStatus::ForeignLine), "GO twice");
        let before = l.replace("40 ARMED", "39 GO\n40 ARMED");
        assert_eq!(parse(before.as_bytes()), Err(LogStatus::ForeignLine), "GO before ARMED");
        let after = l.replace("50 READBACK 0 clock 1", "49 GO\n50 READBACK 0 clock 1");
        assert_eq!(parse(after.as_bytes()), Err(LogStatus::ForeignLine), "GO after a SCENE");
        let args = l.replace("41 SCENE 0 GATE", "40 GO 1\n41 SCENE 0 GATE");
        assert_eq!(parse(args.as_bytes()), Err(LogStatus::ForeignLine), "GO with an argument");
        // A SKIP without its scene's TELEPORT is foreign (SECVS-12).
        let skip = go.replace("51 READBACK 0 coords 1", "51 READBACK 0 coords 1\n52 SKIP 0 ANCHOR_UNREACHED");
        assert_eq!(parse(skip.as_bytes()), Err(LogStatus::ForeignLine), "SKIP without TELEPORT");
    }

    /// V1-5b.VS: a two-scene GO log; scene 0 is skipped when `skip0`.
    fn vs_log(skip0: bool) -> String {
        let s0: &[&str] = if skip0 {
            &["122043 READBACK 0 coords 0", "122044 SKIP 0 ANCHOR_UNREACHED", "122045 SCENE 0 TEARDOWN", "122046 TEARDOWN 0 1", "122047 SCENE 0 DONE"]
        } else {
            &["2100 READBACK 0 coords 1", "62100 SCENE 0 MEASURE_OPEN", "122100 SCENE 0 MEASURE_CLOSE", "122101 WINDOW 0 game_ms=60000 qpc_ms=60001", "122102 SCENE 0 TEARDOWN", "122103 TEARDOWN 0 1", "122104 SCENE 0 DONE"]
        };
        let mut v = vec![HEADER, "5 START hook=000600 build=1794606036", "40 ARMED records=8 scenes=2 probe=1", "41 GO", "42 SCENE 0 GATE", "43 SCENE 0 PIN", "44 SCENE 0 STREAM", "2044 SCENE 0 TELEPORT"];
        v.extend_from_slice(s0);
        v.extend_from_slice(&[
            "200000 SCENE 1 GATE",
            "200001 SCENE 1 STREAM",
            "202001 SCENE 1 TELEPORT",
            "205000 READBACK 1 coords 1",
            "265000 SCENE 1 MEASURE_OPEN",
            "325000 SCENE 1 MEASURE_CLOSE",
            "325001 WINDOW 1 game_ms=60000 qpc_ms=60001",
            "325002 SELF 1 steps=3600 total_us=18000 max_us=80 hist=3000,400,200,0,0,0,0,0",
            "325003 SCENE 1 TEARDOWN",
            "325004 TEARDOWN 1 1",
            "325005 SCENE 1 DONE",
            "325100 END",
        ]);
        v.join("\n") + "\n"
    }

    /// SECVS-12: the SKIP line grammar; one refusal test per rule.
    #[test]
    fn vs_skip_line_grammar() {
        let ok = vs_log(true);
        let d = parse(ok.as_bytes()).expect("SKIP after TELEPORT, before TEARDOWN");
        assert_eq!((d.skips.clone(), d.go, d.armed_scenes, d.windows.len()), (vec![0], true, 2, 1));
        let foreign = |l: &str, why: &str| assert_eq!(parse(l.as_bytes()), Err(LogStatus::ForeignLine), "{why}");
        let sk = "122044 SKIP 0 ANCHOR_UNREACHED\n";
        foreign(&ok.replace(sk, "122044 SKIP 0 ANCHOR_UNREACHED\n122044 SKIP 0 ANCHOR_UNREACHED\n"), "twice for a scene");
        foreign(&ok.replace(sk, "122044 SKIP 0 TIMEOUT\n"), "another code");
        foreign(&ok.replace(sk, "122044 SKIP 0\n"), "no code");
        foreign(&ok.replace(sk, "122044 SKIP 0 ANCHOR_UNREACHED 1\n"), "an extra argument");
        foreign(&ok.replace(sk, "122044 SKIP 64 ANCHOR_UNREACHED\n"), "scene 64");
        foreign(&ok.replace(sk, "122044 SKIP 1 ANCHOR_UNREACHED\n"), "before that scene's TELEPORT");
        foreign(&ok.replace("2044 SCENE 0 TELEPORT\n", ""), "no TELEPORT at all");
        foreign(&ok.replace(sk, "").replace("122046 TEARDOWN 0 1\n", "122046 TEARDOWN 0 1\n122046 SKIP 0 ANCHOR_UNREACHED\n"), "after TEARDOWN <s>");
        foreign(&ok.replace(sk, "").replace("122045 SCENE 0 TEARDOWN\n", "122045 SCENE 0 TEARDOWN\n122045 SKIP 0 ANCHOR_UNREACHED\n"), "after SCENE <s> TEARDOWN");
        foreign(&ok.replace("40 ARMED records=8 scenes=2 probe=1\n41 GO\n", ""), "before ARMED");
        foreign(&ok.replace(sk, "").replace("325100 END\n", "325100 END\n325101 SKIP 1 ANCHOR_UNREACHED\n"), "after END");
        let measured = vs_log(false);
        foreign(&measured.replace("62100 SCENE 0 MEASURE_OPEN\n", "62100 SCENE 0 MEASURE_OPEN\n62101 SKIP 0 ANCHOR_UNREACHED\n"), "inside a window");
        foreign(&measured.replace("122101 WINDOW 0", "122100 SKIP 0 ANCHOR_UNREACHED\n122101 WINDOW 0"), "after a window of that scene");
        foreign(&ok.replace(sk, &format!("{sk}122044 SCENE 0 MEASURE_OPEN\n122044 SCENE 0 MEASURE_CLOSE\n")), "MEASURE_OPEN after SKIP");
        foreign(&ok.replace(sk, &format!("{sk}122044 WINDOW 0 game_ms=60000 qpc_ms=60001\n")), "WINDOW after SKIP");
        // Neither GO nor SKIP carries a nonce or a coordinate.
        foreign(&ok.replace("41 GO\n", "41 GO 0123456789abcdef\n"), "GO with a nonce");
        foreign(&ok.replace(sk, "122044 SKIP 0 ANCHOR_UNREACHED 12.5\n"), "SKIP with a coordinate");
    }

    fn vs_invalid(l: &str) -> Vec<&'static str> {
        analyze(Ok(l.as_bytes().to_vec()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true }).invalid
    }

    /// SECVS-2: every ARMED scene ends in exactly one WINDOW or one SKIP, at
    /// least one WINDOW, coords 0 stays invalid, a skip is ANCHOR_UNREACHED.
    #[test]
    fn vs_analyzer_scene_rules() {
        assert_eq!(vs_invalid(&vs_log(false)), Vec::<&str>::new());
        let skip = vs_invalid(&vs_log(true));
        assert!(skip.contains(&"ANCHOR_UNREACHED") && skip.contains(&"READBACK_MISMATCH") && !skip.contains(&"SCENE_UNACCOUNTED"), "{skip:?}");
        // Skip-only.
        let only = vs_log(true).replace("scenes=2", "scenes=1");
        let only = only[..only.find("200000 SCENE 1 GATE").unwrap()].to_string() + "325100 END\n";
        let inv = vs_invalid(&only);
        assert!(inv.contains(&"NO_WINDOW") && inv.contains(&"ANCHOR_UNREACHED") && !inv.contains(&"SCENE_UNACCOUNTED"), "{inv:?}");
        // END with 0 windows and no skip.
        let none = only.replace("122044 SKIP 0 ANCHOR_UNREACHED\n", "");
        let inv = vs_invalid(&none);
        assert!(inv.contains(&"NO_WINDOW") && inv.contains(&"SCENE_UNACCOUNTED"), "{inv:?}");
        // Windows < scenes (the window-count rule).
        let short = vs_log(false).replace("scenes=2", "scenes=3");
        assert_eq!(vs_invalid(&short), vec!["SCENE_UNACCOUNTED"]);
        // A window for a scene outside the ARMED count.
        let over = vs_log(false).replace("scenes=2", "scenes=1");
        assert_eq!(vs_invalid(&over), vec!["SCENE_UNACCOUNTED"]);
        // Two windows for one scene.
        let twice = vs_log(false).replace("325001 WINDOW 1 game_ms=60000 qpc_ms=60001\n", "325001 WINDOW 1 game_ms=60000 qpc_ms=60001\n325001 WINDOW 1 game_ms=60000 qpc_ms=60001\n");
        assert_eq!(vs_invalid(&twice), vec!["SCENE_UNACCOUNTED"]);
        // More than 64 armed scenes can never be accounted for.
        assert!(vs_invalid(&vs_log(false).replace("scenes=2", "scenes=65")).contains(&"SCENE_UNACCOUNTED"));
        // ARMED without GO: the scene rules still apply; the log still parses.
        assert_eq!(vs_invalid(&vs_log(false).replace("41 GO\n", "")), Vec::<&str>::new());
        // ARMED then END with neither GO nor a SCENE line keeps the V1-5b.1
        // verdict (BUILD-DECISION-10); GO alone brings the rules in.
        let bare = format!("{HEADER}\n5 START hook=000600 build=1794606036\n40 ARMED records=8 scenes=2 probe=1\n41 END\n");
        assert_eq!(vs_invalid(&bare), Vec::<&str>::new());
        let go_only = bare.replace("41 END", "41 GO\n42 END");
        assert!(vs_invalid(&go_only).contains(&"SCENE_UNACCOUNTED") && vs_invalid(&go_only).contains(&"NO_WINDOW"));
        // A log that never armed carries none of the scene codes.
        let dormant = format!("{HEADER}\n5 START hook=000600 build=1794606036\n6 DORMANT NO_PLAN\n");
        assert!(vs_invalid(&dormant).iter().all(|c| !["SCENE_UNACCOUNTED", "NO_WINDOW", "ANCHOR_UNREACHED"].contains(c)));
    }

    /// R31: a non-anchor scene's `ANCHOR_UNREACHED` is a per-scene skip and a
    /// run code, never a launch invalidator; scene 0 (the anchor) failing
    /// arrival keeps the same invalid codes as before.
    fn vs_log_skip1() -> String {
        let base = vs_log(false);
        let from = "205000 READBACK 1 coords 1\n";
        let to = "325005 SCENE 1 DONE\n";
        let (i, j) = (base.find(from).expect("scene 1 readback"), base.find(to).expect("scene 1 done") + to.len());
        format!("{}325000 READBACK 1 coords 0\n325001 SKIP 1 ANCHOR_UNREACHED\n325002 SCENE 1 TEARDOWN\n325003 TEARDOWN 1 1\n325004 SCENE 1 DONE\n{}", &base[..i], &base[j..])
    }

    #[test]
    fn r31_non_anchor_anchor_unreachable_is_a_skip_not_invalid() {
        let host = HostFacts { marker_held: true };
        let ok_hook = || Ok(vec!["ViceHook 0.6.0 loaded".into()]);
        let log = vs_log_skip1();
        let a = analyze(Ok(log.as_bytes().to_vec()), ok_hook(), host);
        assert_eq!(a.director_log, LogStatus::Ok, "{a:?}");
        assert!(a.invalid.is_empty(), "{a:?}");
        assert_eq!(a.codes, ["ANCHOR_UNREACHED"]);
        assert!(a.valid(), "a non-anchor skip is a run code, not invalid");
        assert_eq!(a.partial, None);
        let d = a.director.as_ref().unwrap();
        assert_eq!((d.anchor_skips.clone(), d.skips.clone(), d.windows.len()), (vec![1], vec![1], 1));
        // The anchor scene (scene 0) failing arrival stays invalid; its codes are unchanged.
        let anchor = analyze(Ok(vs_log(true).into_bytes()), ok_hook(), host);
        assert_eq!(anchor.invalid, ["READBACK_MISMATCH", "ANCHOR_UNREACHED"], "{anchor:?}");
        assert!(!anchor.valid());
        // Every scene skipped stays invalid (no valid empty launch).
        let s0_measured = "2100 READBACK 0 coords 1\n62100 SCENE 0 MEASURE_OPEN\n122100 SCENE 0 MEASURE_CLOSE\n122101 WINDOW 0 game_ms=60000 qpc_ms=60001\n122102 SCENE 0 TEARDOWN\n122103 TEARDOWN 0 1\n122104 SCENE 0 DONE\n";
        let both = log.replace(s0_measured, "2100 READBACK 0 coords 0\n2101 SKIP 0 ANCHOR_UNREACHED\n2102 SCENE 0 TEARDOWN\n2103 TEARDOWN 0 1\n2104 SCENE 0 DONE\n");
        assert_ne!(both, log);
        let all = analyze(Ok(both.into_bytes()), ok_hook(), host);
        for c in ["ANCHOR_UNREACHED", "READBACK_MISMATCH", "NO_WINDOW"] {
            assert!(all.invalid.contains(&c), "{c}: {all:?}");
        }
        assert!(!all.valid() && all.exit() == 3);
        // A coords 0 on a measured scene (no skip of its own) still invalidates.
        let unpaired = log.replace("2100 READBACK 0 coords 1", "2100 READBACK 0 coords 0");
        assert_ne!(unpaired, log);
        let a = analyze(Ok(unpaired.into_bytes()), ok_hook(), host);
        assert!(a.invalid == ["READBACK_MISMATCH"] && !a.valid(), "{a:?}");
    }

    #[test]
    fn grammar_accepts_the_reference_log() {
        let a = analyze(Ok(ok_log().into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.valid(), "{a:?}");
        let d = a.director.unwrap();
        assert_eq!((d.armed, d.scenes_done, d.readbacks_ok, d.teardowns), (1, 1, 2, 1));
        assert!(a.codes.is_empty(), "{:?}", a.codes);
    }

    #[test]
    fn fail_closed_cases() {
        let l = ok_log();
        assert_eq!(parse(l.trim_end().as_bytes()), Err(LogStatus::Truncated));
        assert_eq!(parse(l.replace("HEARTBEAT", "HEARTBEAT x").as_bytes()), Err(LogStatus::ForeignLine));
        assert_eq!(parse(l.replace(HEADER, "LBDIRECTOR 2").as_bytes()), Err(LogStatus::ForeignLine));
        assert_eq!(parse(format!("{l}12 hello world\n").as_bytes()), Err(LogStatus::ForeignLine));
        assert_eq!(parse(format!("{l}12 DORMANT NOT_A_CODE\n").as_bytes()), Err(LogStatus::ForeignLine));
        assert_eq!(parse(l.replace("END", "END\u{e9}").as_bytes()), Err(LogStatus::Encoding));
        assert_eq!(parse(&vec![b'a'; LOG_CAP as usize + 1]), Err(LogStatus::TooLarge));
        assert_eq!(parse(format!("{l}{}\n", "9".repeat(LINE_MAX + 1)).as_bytes()), Err(LogStatus::ForeignLine));
        // A nonce-shaped token or a coordinate never fits the grammar.
        assert_eq!(parse(format!("{l}1 READBACK 0 coords 1234.5\n").as_bytes()), Err(LogStatus::ForeignLine));
        // LOG_CAP only as the last line.
        assert_eq!(parse(format!("{l}LOG_CAP\n1 END\n").as_bytes()), Err(LogStatus::ForeignLine));
        let a = analyze(Ok(format!("{l}LOG_CAP\n").into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.invalid.contains(&"LOG_CAP"));
        let a = analyze(Err(LogStatus::Truncated), Ok(vec![]), HostFacts::default());
        assert_eq!(a.exit(), 3);
    }

    /// SECV14-11: a log cut at a line boundary after ARMED (no END) is invalid.
    #[test]
    fn armed_log_without_end_is_invalid() {
        let l = ok_log();
        let cut = l.split("40200 END").next().unwrap().to_string();
        let a = analyze(Ok(cut.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.invalid.contains(&"DIRECTOR_NO_END") && !a.valid(), "{a:?}");
        assert!(analyze(Ok(l.into_bytes()), Ok(vec![]), HostFacts { marker_held: true }).valid());
    }

    /// SECV14-1 (e): ARMED_TWICE, ARM_MARKER_MISSED, `plugins unloaded`.
    #[test]
    fn secv14_1_e_run_invalid_rules() {
        let twice = ok_log().replace("40 ARMED records=8 scenes=1 probe=1\n", "40 ARMED records=8 scenes=1 probe=1\n41 ARMED records=8 scenes=1 probe=1\n");
        let a = analyze(Ok(twice.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.invalid.contains(&"ARMED_TWICE"));
        let a = analyze(Ok(ok_log().into_bytes()), Ok(vec![]), HostFacts { marker_held: false });
        assert!(a.invalid.contains(&"ARM_MARKER_MISSED"));
        let hook = vec!["[12:00:00.000] plugins unloaded (1), loading them again".to_string()];
        let a = analyze(Ok(ok_log().into_bytes()), Ok(hook), HostFacts { marker_held: true });
        assert!(a.invalid.contains(&"PLUGINS_UNLOADED"));
        let hook = vec!["[12:00:00.000] native 0x0000000000000001: faulted (0xC0000005)".to_string()];
        assert!(analyze(Ok(ok_log().into_bytes()), Ok(hook), HostFacts { marker_held: true }).invalid.contains(&"VICEHOOK_FAULT"));
    }

    #[test]
    fn e6_budget_and_counter_canary() {
        let spike = ok_log().replace("max_us=80 hist=2000,300,100,0,0,0,0,0", "max_us=1500 hist=2000,300,99,0,0,0,0,1");
        let a = analyze(Ok(spike.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.codes.contains(&"DIRECTOR_SPIKE"));
        let drift = ok_log().replace("total_us=12000 max_us=80 hist=2000,300,100,0,0,0,0,0", "total_us=12000 max_us=800 hist=2000,100,100,0,0,200,0,0");
        assert!(analyze(Ok(drift.into_bytes()), Ok(vec![]), HostFacts { marker_held: true }).codes.contains(&"DIRECTOR_DRIFT"));
        // FIX2: a 25 µs mean step (0.15% of the window) is under the per-window budget.
        let mean = ok_log().replace("total_us=12000", "total_us=60000");
        let a = analyze(Ok(mean.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(!a.codes.contains(&"DIRECTOR_BUDGET") && a.window_exclusions.is_empty(), "{a:?}");
        // 1% of 40001 ms is 400010 µs: at the line included, one µs over excluded (that window).
        let at = ok_log().replace("total_us=12000", "total_us=400010");
        assert!(analyze(Ok(at.into_bytes()), Ok(vec![]), HostFacts { marker_held: true }).window_exclusions.is_empty());
        let over = ok_log().replace("total_us=12000", "total_us=400011");
        let a = analyze(Ok(over.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.window_exclusions == [WindowExclusion { scene: 0, codes: vec!["DIRECTOR_BUDGET"] }] && a.codes.contains(&"DIRECTOR_BUDGET") && a.valid(), "{a:?}");
        // Slow steps: 10 over 1 ms are tolerated, 11 exclude; one 2.5 ms spike only warns DIRECTOR_SPIKE.
        let slow = |n: u64| ok_log().replace("max_us=80 hist=2000,300,100,0,0,0,0,0", &format!("max_us=2500 hist=2000,300,{},0,0,0,0,{n}", 100 - n));
        for (n, excluded) in [(1, false), (10, false), (11, true)] {
            let a = analyze(Ok(slow(n).into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
            assert_eq!(a.window_exclusions.iter().any(|w| w.codes.contains(&"DIRECTOR_BUDGET")), excluded, "{n}: {a:?}");
            assert!(a.codes.contains(&"DIRECTOR_SPIKE"), "{a:?}");
        }
        let dis = ok_log().replace("game_ms=40000 qpc_ms=40001", "game_ms=30000 qpc_ms=40001");
        assert!(analyze(Ok(dis.into_bytes()), Ok(vec![]), HostFacts { marker_held: true }).codes.contains(&"COUNTER_DISAGREE"));
    }

    /// FIX2: the first real v0.1 run's Director log (2026-12-13, 7 scenes,
    /// counts only). Before FIX2 every window was excluded (run-wide
    /// DIRECTOR_BUDGET from a 20 µs mean-step rule, WEATHER_DRIFT from the
    /// weather readback); now all 7 windows stay, each with the warning
    /// WEATHER_UNVERIFIED, and the clock readbacks (all 1) stay enforced.
    #[test]
    fn fix2_real_v01_run_windows_kept() {
        const REAL: &str = include_str!("../fixtures/director/v01-a-director.txt");
        let a = analyze(Ok(REAL.as_bytes().to_vec()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.valid() && a.window_exclusions.is_empty(), "{a:?}");
        assert!(!a.codes.contains(&"DIRECTOR_BUDGET") && !a.codes.contains(&"WEATHER_DRIFT") && !a.codes.contains(&"CLOCK_DRIFT"), "{a:?}");
        assert_eq!(a.window_warnings, (0..7).map(|scene| WindowExclusion { scene, codes: vec!["WEATHER_UNVERIFIED"] }).collect::<Vec<_>>());
        let d = a.director.unwrap();
        assert_eq!((d.windows.len(), d.self_time.len()), (7, 7));
        // The real SELF lines: 37-75 ms per ~60 s window (<= 0.13%), no step over 1 ms.
        for s in &d.self_time {
            let w = d.windows.iter().find(|w| w.scene == s.scene).unwrap();
            assert!(!self_over_budget(s.total_us, s.hist[7], w.qpc_ms) && s.total_us * 700 < w.qpc_ms * 1000, "{s:?}");
        }
        // A real clock 0 at window open still excludes that window only.
        let drift = REAL.replace("530312 READBACK 3 clock 1", "530312 READBACK 3 clock 0");
        assert_ne!(drift, REAL);
        let a = analyze(Ok(drift.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.window_exclusions == [WindowExclusion { scene: 3, codes: vec!["CLOCK_DRIFT"] }], "{a:?}");
        // Scene 3 over the per-window budget excludes scene 3 only.
        let over = REAL.replace("SELF 3 steps=3035 total_us=74635", "SELF 3 steps=3035 total_us=600051");
        assert_ne!(over, REAL);
        let a = analyze(Ok(over.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(a.valid() && a.window_exclusions == [WindowExclusion { scene: 3, codes: vec!["DIRECTOR_BUDGET"] }], "{a:?}");
    }

    /// FIX4: the real v0.1 fx run's Director log (2026-12-13, 3 scenes,
    /// counts only). The C Director writes `FIRES` inside teardown(), after
    /// `SCENE 2 TEARDOWN` and before `TEARDOWN 2 1`; before FIX4 the analyzer
    /// refused that line (FOREIGN_LINE -> DIRECTOR_LOG_REFUSED for the run).
    #[test]
    fn fix4_real_fx_run_fires_line_accepted() {
        const REAL: &str = include_str!("../fixtures/director/v01fx-a-director.txt");
        assert!(REAL.contains("\n496991 SCENE 2 TEARDOWN\n497007 FIRES 2 stops=4 left=0\n497007 TEARDOWN 2 1\n"));
        let host = HostFacts { marker_held: true };
        let a = analyze(Ok(REAL.as_bytes().to_vec()), Ok(vec![]), host);
        assert_eq!(a.director_log, LogStatus::Ok, "{a:?}");
        assert!(a.valid() && a.window_exclusions.is_empty(), "{a:?}");
        let d = a.director.as_ref().unwrap();
        assert_eq!(d.windows.len(), 3);
        assert_eq!(d.fires, [Fires { scene: 2, stops: 4, left: 0 }]);
        assert!(!a.codes.contains(&"FIRE_LEFTOVER"));
        // Fires left after the stops warn on that scene's window only.
        let left = REAL.replace("FIRES 2 stops=4 left=0", "FIRES 2 stops=4 left=1");
        let a = analyze(Ok(left.into_bytes()), Ok(vec![]), host);
        assert!(a.valid() && a.window_warnings.iter().any(|w| w.scene == 2 && w.codes.contains(&"FIRE_LEFTOVER")), "{a:?}");
        // The order rules that stay: never after the scene's TEARDOWN result
        // line, at most once per scene, at least one stop.
        let refused = |log: String| {
            let a = analyze(Ok(log.into_bytes()), Ok(vec![]), host);
            a.director_log != LogStatus::Ok && !a.valid()
        };
        let fires = "497007 FIRES 2 stops=4 left=0\n";
        let after = REAL.replace(fires, "").replace("497007 TEARDOWN 2 1\n", &format!("497007 TEARDOWN 2 1\n{fires}"));
        assert_ne!(after, REAL);
        assert!(refused(after));
        assert!(refused(REAL.replace(fires, &format!("{fires}{fires}"))));
        assert!(refused(REAL.replace("FIRES 2 stops=4", "FIRES 2 stops=0")));
        assert!(refused(REAL.replace("FIRES 2 stops=4 left=0", "FIRES 2 left=0 stops=4")));
        // A refused run tears down without the SCENE step: FIRES then TEARDOWN is accepted.
        let refuse_log = REAL.replace("496991 SCENE 2 TEARDOWN\n", "496991 REFUSE HOST_LOST\n").replace("497007 SCENE 2 DONE\n", "");
        assert!(refuse_log.contains("REFUSE HOST_LOST\n497007 FIRES 2 stops=4 left=0\n497007 TEARDOWN 2 1\n"));
        let a = analyze(Ok(refuse_log.into_bytes()), Ok(vec![]), host);
        assert_eq!(a.director_log, LogStatus::Ok, "{a:?}");
        assert_eq!(a.director.unwrap().fires.len(), 1);
    }

    /// FIX-8: `ok_log` with a stall before the window and one inside it.
    fn stall_log() -> String {
        ok_log().replace("51 READBACK 0 coords 1
", "51 READBACK 0 coords 1
55 STALL 0 600000
").replace("40060 SCENE 0 MEASURE_CLOSE
", "5000 STALL 0 10000
40060 SCENE 0 MEASURE_CLOSE
")
    }

    fn analyze_ok(l: &str) -> Analysis {
        analyze(Ok(l.as_bytes().to_vec()), Ok(vec![]), HostFacts { marker_held: true })
    }

    #[test]
    fn fix8_stall_parses_and_counts() {
        let d = parse(stall_log().as_bytes()).unwrap();
        assert_eq!((d.stalls, d.stall_max_ms, d.window_stalls, d.gaps), (2, 600_000, 1, 0), "{d:?}");
        let d = parse(ok_log().replace("51 READBACK 0 coords 1
", "51 READBACK 0 coords 1
55 STALL 63 2001
").as_bytes()).unwrap();
        assert_eq!((d.stalls, d.stall_max_ms, d.window_stalls), (1, 2001, 0));
        assert_eq!(parse(ok_log().as_bytes()).unwrap().stalls, 0);
    }

    #[test]
    fn fix8_stall_refusals() {
        let before = |s: &str| ok_log().replace("51 READBACK 0 coords 1
", &format!("51 READBACK 0 coords 1
{s}
"));
        let inside = |s: &str| ok_log().replace("40060 SCENE 0 MEASURE_CLOSE
", &format!("{s}
40060 SCENE 0 MEASURE_CLOSE
"));
        assert!(parse(before("55 STALL 0 2001").as_bytes()).is_ok());
        assert_eq!(parse(before("55 STALL 0 2000").as_bytes()), Err(LogStatus::ForeignLine), "<u> = 2000");
        assert_eq!(parse(before("55 STALL 0 600001").as_bytes()), Err(LogStatus::ForeignLine), "<u> = 600001");
        assert_eq!(parse(inside("5000 STALL 0 10001").as_bytes()), Err(LogStatus::ForeignLine), "in-window <u> = 10001");
        assert_eq!(parse(before("55 STALL 0").as_bytes()), Err(LogStatus::ForeignLine), "missing field");
        assert_eq!(parse(before("55 STALL 64 3000").as_bytes()), Err(LogStatus::ForeignLine), "scene 64");
        assert_eq!(parse(before("55 STALL 0 10000000000").as_bytes()), Err(LogStatus::ForeignLine), "11 digits");
        let pre = ok_log().replace("40 ARMED records=8 scenes=1 probe=1
", "39 STALL 0 3000
40 ARMED records=8 scenes=1 probe=1
");
        assert_eq!(parse(pre.as_bytes()), Err(LogStatus::ForeignLine), "STALL before ARMED");
        assert_eq!(parse(format!("{}40201 STALL 0 3000
", ok_log()).as_bytes()), Err(LogStatus::ForeignLine), "STALL after END");
        assert_eq!(parse(inside("5000 SCENE 0 DONE").as_bytes()), Err(LogStatus::ForeignLine), "a foreign SCENE line inside a window");
        assert_eq!(parse(inside("5000 SCENE 1 MEASURE_CLOSE").as_bytes()), Err(LogStatus::ForeignLine), "another scene's MEASURE_CLOSE inside a window");
        assert_eq!(parse(inside("5000 SCENE 0 MEASURE_OPEN").as_bytes()), Err(LogStatus::ForeignLine), "MEASURE_OPEN inside a window");
    }

    #[test]
    fn fix8_window_stalls_counted_only_in_window() {
        let after = ok_log().replace("40063 TEARDOWN 0 1
", "40063 TEARDOWN 0 1
40070 STALL 0 50000
");
        let d = parse(after.as_bytes()).unwrap();
        assert_eq!((d.stalls, d.window_stalls), (1, 0), "after MEASURE_CLOSE");
        let d = parse(stall_log().as_bytes()).unwrap();
        assert_eq!((d.stalls, d.window_stalls), (2, 1));
        // A 10,001 ms stall is fine outside a window and refused inside it.
        assert!(parse(ok_log().replace("51 READBACK 0 coords 1
", "51 READBACK 0 coords 1
55 STALL 0 10001
").as_bytes()).is_ok());
    }

    #[test]
    fn fix8_stall_codes_not_invalid() {
        let a = analyze_ok(&stall_log());
        assert!(a.valid(), "{a:?}");
        assert!(a.codes.contains(&"DIRECTOR_STALL") && a.codes.contains(&"WINDOW_STALL"), "{:?}", a.codes);
        assert!(!a.invalid.contains(&"THREAD_LOST"));
        let outside = ok_log().replace("51 READBACK 0 coords 1
", "51 READBACK 0 coords 1
55 STALL 0 3000
");
        let a = analyze_ok(&outside);
        assert!(a.valid() && a.codes.contains(&"DIRECTOR_STALL") && !a.codes.contains(&"WINDOW_STALL"), "{a:?}");
        assert!(analyze_ok(&ok_log()).codes.is_empty());
    }

    #[test]
    fn fix8_readback_mismatch_invalid() {
        let a = analyze_ok(&ok_log().replace("51 READBACK 0 coords 1", "51 READBACK 0 coords 0"));
        assert!(a.invalid.contains(&"READBACK_MISMATCH") && !a.valid(), "{a:?}");
        assert_eq!(a.director.unwrap().coords_readbacks_failed, 1);
        let a = analyze_ok(&ok_log());
        assert!(!a.invalid.contains(&"READBACK_MISMATCH") && a.valid(), "{a:?}");
        // A clock mismatch is not a coords readback. MO-3 (SECMO3-8, updated
        // deliberately): it is no longer silent either; at PIN (here: not
        // directly before MEASURE_OPEN) it warns CLOCK_PIN_MISMATCH.
        let a = analyze_ok(&ok_log().replace("50 READBACK 0 clock 1", "50 READBACK 0 clock 0"));
        assert!(!a.invalid.contains(&"READBACK_MISMATCH"), "{a:?}");
        assert!(a.codes.contains(&"CLOCK_PIN_MISMATCH") && a.window_warnings.iter().any(|w| w.scene == 0 && w.codes == ["CLOCK_PIN_MISMATCH"]), "{a:?}");
    }

    // ------------------------------------------------------------ V1-8 MO-1b

    /// A one-scene motion log (path scene with a camera, readiness, window,
    /// MOTION); `motion` is the MOTION line's fields.
    fn mo_log(motion: &str) -> String {
        [
            HEADER,
            "5 START hook=000600 build=1794606036",
            "40 ARMED records=20 scenes=1 probe=1",
            "41 GO",
            "42 SCENE 0 GATE",
            "43 SCENE 0 PIN",
            "44 SCENE 0 STREAM",
            "2044 SCENE 0 TELEPORT",
            "5000 READBACK 0 coords 1",
            "5000 SCENE 0 STAGE",
            "5001 SCENE 0 CAMERA",
            "8001 SCENE 0 SETTLE",
            "68001 SCENE 0 MEASURE_OPEN",
            "128001 SCENE 0 MEASURE_CLOSE",
            "128001 WINDOW 0 game_ms=60000 qpc_ms=60001 qpc0_ms=123456789012",
            "128002 SELF 0 steps=3600 total_us=18000 max_us=80 hist=3000,400,200,0,0,0,0,0",
            &format!("128002 MOTION 0 {motion}"),
            "128003 SCENE 0 TEARDOWN",
            "128004 TEARDOWN 0 1",
            "128005 SCENE 0 DONE",
            "128100 END",
        ]
        .join("\n")
            + "\n"
    }

    const MO_OK: &str = "ticks=28800 frames=28800 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0";

    fn mo_analyze(l: &str) -> Analysis {
        analyze(Ok(l.as_bytes().to_vec()), Ok(vec!["ViceHook 0.6.0 loaded".into()]), HostFacts { marker_held: true })
    }

    /// SECMO-16/-21/-13: the MOTION and WINDOW qpc0_ms grammar; one refusal per rule.
    #[test]
    fn mo1b_motion_line_grammar() {
        let ok = mo_log(MO_OK);
        let d = parse(ok.as_bytes()).expect("motion log");
        assert_eq!(d.motion, vec![Motion { scene: 0, ticks: 28800, frames: 28800, readbacks: 59, dev_max_dm: 3, off_ms: 0, exhausted: false }]);
        assert_eq!(d.windows[0].qpc0_ms, Some(123_456_789_012));
        let a = mo_analyze(&ok);
        assert!(a.valid() && a.codes.is_empty() && a.window_exclusions.is_empty(), "{a:?}");
        // qpc0_ms is raw-log only: never serialised.
        let j = serde_json::to_string(&a).unwrap();
        assert!(!j.contains("qpc0") && !j.contains("123456789012"), "{j}");
        // The old three-field WINDOW still parses (logs of earlier Directors).
        assert!(parse(ok.replace(" qpc0_ms=123456789012", "").as_bytes()).is_ok());
        let foreign = |l: &str, why: &str| assert_eq!(parse(l.as_bytes()), Err(LogStatus::ForeignLine), "{why}");
        foreign(&ok.replace("qpc0_ms=123456789012", "qpc0_ms=1234567890123456"), "qpc0_ms over 15 digits");
        foreign(&ok.replace("qpc0_ms=123456789012", "qpc0_ms=12.5"), "qpc0_ms a float");
        foreign(&ok.replace("qpc0_ms=123456789012", "qpc0_ms=1 x=2"), "WINDOW with a fifth field");
        foreign(&ok.replace("qpc0_ms=123456789012", "qpc1_ms=1"), "WINDOW with another key");
        let ml = format!("128002 MOTION 0 {MO_OK}\n");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {}\n", MO_OK.replace("dev_max_dm=3", "dev_max_dm=0.3"))), "a float");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {} x=1\n", MO_OK)), "an extra field");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {}\n", MO_OK.replace(" exhausted=0", ""))), "a missing field");
        foreign(&ok.replace(&ml, "128002 MOTION 0 frames=28800 ticks=28800 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0\n"), "fields out of order");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {}\n", MO_OK.replace("dev_max_dm=3", "dev_max_dm=10001"))), "deviation over the cap");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {}\n", MO_OK.replace("exhausted=0", "exhausted=2"))), "exhausted not a flag");
        foreign(&ok.replace(&ml, &format!("{ml}{ml}")), "twice for a scene");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 1 {MO_OK}\n")), "for a scene without a window");
        foreign(&ok.replace(&ml, "").replace("128001 WINDOW 0", &format!("128001 MOTION 0 {MO_OK}\n128001 WINDOW 0")), "before its WINDOW");
        foreign(&ok.replace(&ml, "").replace("68001 SCENE 0 MEASURE_OPEN\n", &format!("68001 SCENE 0 MEASURE_OPEN\n68002 MOTION 0 {MO_OK}\n")), "inside a window");
        foreign(&ok.replace(&ml, "").replace("128004 TEARDOWN 0 1\n", &format!("128004 TEARDOWN 0 1\n128004 MOTION 0 {MO_OK}\n")), "after the teardown");
        foreign(&ok.replace(&ml, "").replace("128100 END\n", &format!("128100 END\n128101 MOTION 0 {MO_OK}\n")), "after END");
        foreign(&ok.replace(&ml, &format!("128002 MOTION 0 {}\n", MO_OK.replace("ticks=28800", "ticks=12345678901"))), "11 digits");
        // A C-style dev cap value parses.
        assert!(parse(ok.replace("dev_max_dm=3", "dev_max_dm=10000").as_bytes()).is_ok());
    }

    /// SECMO-7: the SKIP CAMERA_NOT_RENDERING grammar and its verdict.
    #[test]
    fn mo1b_camera_skip_grammar_and_verdict() {
        let skip = mo_log(MO_OK);
        let head = &skip[..skip.find("8001 SCENE 0 SETTLE").unwrap()];
        let ok = format!("{head}15001 SKIP 0 CAMERA_NOT_RENDERING\n15001 SCENE 0 TEARDOWN\n15002 TEARDOWN 0 1\n15003 SCENE 0 DONE\n15100 END\n");
        let d = parse(ok.as_bytes()).expect("camera skip after CAMERA, before SETTLE");
        assert_eq!((d.skips.clone(), d.camera_skips.clone()), (vec![0], vec![0]));
        let a = mo_analyze(&ok);
        assert!(a.invalid.contains(&"CAMERA_NOT_RENDERING") && !a.invalid.contains(&"ANCHOR_UNREACHED") && !a.invalid.contains(&"SCENE_UNACCOUNTED"), "{:?}", a.invalid);
        let sk = "15001 SKIP 0 CAMERA_NOT_RENDERING\n";
        let foreign = |l: &str, why: &str| assert_eq!(parse(l.as_bytes()), Err(LogStatus::ForeignLine), "{why}");
        foreign(&ok.replace(sk, &format!("{sk}{sk}")), "twice");
        foreign(&ok.replace(sk, "15001 SKIP 0 ANCHOR_UNREACHED\n15001 SKIP 0 CAMERA_NOT_RENDERING\n"), "after an anchor skip of that scene");
        foreign(&ok.replace(sk, "15001 SKIP 0 CAMERA_NOT_RENDERING 1\n"), "an extra argument");
        foreign(&ok.replace(sk, "15001 SKIP 0 CAMERA_IDLE\n"), "an unknown reason");
        foreign(&ok.replace(sk, "15001 SKIP 0 camera_not_rendering\n"), "a lower-case reason");
        foreign(&ok.replace("5001 SCENE 0 CAMERA\n", ""), "before the scene's CAMERA");
        foreign(&ok.replace(sk, "15001 SCENE 0 SETTLE\n15001 SKIP 0 CAMERA_NOT_RENDERING\n"), "after the scene's SETTLE");
        foreign(&ok.replace(sk, "").replace("15002 TEARDOWN 0 1\n", "15002 TEARDOWN 0 1\n15002 SKIP 0 CAMERA_NOT_RENDERING\n"), "after the teardown");
        foreign(&ok.replace(sk, &format!("{sk}15001 SCENE 0 SETTLE\n")), "SETTLE after the skip");
        foreign(&ok.replace("15100 END\n", "15100 END\n15101 SKIP 0 CAMERA_NOT_RENDERING\n").replace(sk, ""), "after END");
        // An anchor skip stays ANCHOR_UNREACHED (not a camera skip).
        let anchor = format!("{}5000 READBACK 0 coords 0\n5000 SKIP 0 ANCHOR_UNREACHED\n5001 SCENE 0 TEARDOWN\n5002 TEARDOWN 0 1\n5003 SCENE 0 DONE\n5100 END\n", &skip[..skip.find("5000 READBACK").unwrap()]);
        let a = mo_analyze(&anchor);
        assert!(a.invalid.contains(&"ANCHOR_UNREACHED") && !a.invalid.contains(&"CAMERA_NOT_RENDERING"), "{:?}", a.invalid);
    }

    /// SECMO-21 / revision 2 thresholds, CAMERA_DEVIATION and PATH_EXHAUSTED.
    #[test]
    fn mo1b_motion_window_exclusions() {
        let ex = |m: &str| {
            let a = mo_analyze(&mo_log(m));
            assert!(a.valid(), "a motion exclusion never invalidates the run: {a:?}");
            (a.window_exclusions.first().map(|w| w.codes.clone()).unwrap_or_default(), a.codes)
        };
        let cov = |t: u64, f: u64| ex(&format!("ticks={t} frames={f} readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0"));
        assert_eq!(cov(39, 100), (vec!["TICK_COVERAGE"], vec!["TICK_COVERAGE"]), "0.39 excluded");
        assert_eq!(cov(40, 100), (vec![], vec!["TICK_COVERAGE_WARN"]), "0.40 warns");
        assert_eq!(cov(59, 100), (vec![], vec!["TICK_COVERAGE_WARN"]), "0.59 warns");
        assert_eq!(cov(60, 100), (vec![], vec![]), "0.60 clean");
        assert_eq!(cov(87, 100), (vec![], vec![]), "0.87 clean (coast overnight)");
        assert_eq!(cov(120, 100), (vec![], vec![]), "more ticks than frames is clean");
        assert_eq!(cov(0, 100), (vec!["TICK_COVERAGE"], vec!["TICK_COVERAGE"]), "no ticks: fail closed");
        assert_eq!(cov(100, 0), (vec!["TICK_COVERAGE"], vec!["TICK_COVERAGE"]), "no frames: fail closed");
        // Overnight 2026-12-16 vista-pan window 1: 1608 script ticks / 2518 frames.
        assert_eq!(cov(1608, 2518), (vec![], vec![]), "healthy 0.639 scene stays a result");
        let off = |ms: u64| ex(&format!("ticks=100 frames=100 readbacks=59 dev_max_dm=30 off_ms={ms} exhausted=0")).0;
        assert_eq!(off(999), Vec::<&str>::new());
        assert_eq!(off(1000), vec!["CAMERA_DEVIATION"]);
        assert_eq!(ex("ticks=100 frames=100 readbacks=59 dev_max_dm=0 off_ms=0 exhausted=1").0, vec!["PATH_EXHAUSTED"]);
        let all = ex("ticks=10 frames=100 readbacks=59 dev_max_dm=10000 off_ms=50000 exhausted=1");
        assert_eq!(all.0, vec!["CAMERA_DEVIATION", "TICK_COVERAGE", "PATH_EXHAUSTED"]);
        assert_eq!(all.1, vec!["CAMERA_DEVIATION", "PATH_EXHAUSTED", "TICK_COVERAGE"]);
        let j = serde_json::to_string(&mo_analyze(&mo_log("ticks=10 frames=100 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0"))).unwrap();
        assert!(j.contains(r#""window_exclusions":[{"scene":0,"codes":["TICK_COVERAGE"]}]"#), "{j}");
        assert!(j.contains(r#""window_warnings":[]"#), "{j}");
    }

    // ------------------------------------------------------------ V1-8 MO-1c

    /// SECMO-11 (MO-1c): the coverage warning is also per window
    /// (`window_warnings`), never with an exclusion of the same window.
    #[test]
    fn mo1c_window_warnings() {
        let w = |t: u64, f: u64| {
            let a = mo_analyze(&mo_log(&format!("ticks={t} frames={f} readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0")));
            (a.window_warnings.first().map(|w| (w.scene, w.codes.clone())), a.window_exclusions.len())
        };
        assert_eq!(w(59, 100), (Some((0, vec!["TICK_COVERAGE_WARN"])), 0));
        assert_eq!(w(40, 100), (Some((0, vec!["TICK_COVERAGE_WARN"])), 0));
        assert_eq!(w(39, 100), (None, 1));
        assert_eq!(w(60, 100), (None, 0));
        let j = serde_json::to_string(&mo_analyze(&mo_log("ticks=59 frames=100 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0"))).unwrap();
        assert!(j.contains(r#""window_warnings":[{"scene":0,"codes":["TICK_COVERAGE_WARN"]}]"#), "{j}");
    }

    /// MO-1c (BD-MO1b-1 kept): the readiness phase has no log line of its
    /// own; a `SCENE <s> READY` step or a `READY` event is foreign (closed
    /// grammar), and so is an `IDLE_CAMERA` reason or a MOTION `idle=` field
    /// (IDLE_CAMERA is deferred, plan V1-8 revision 2).
    #[test]
    fn mo1c_ready_and_idle_lines_are_foreign() {
        let ok = mo_log(MO_OK);
        assert!(parse(ok.as_bytes()).is_ok());
        for (bad, why) in [
            (ok.replace("5001 SCENE 0 CAMERA\n", "5001 SCENE 0 CAMERA\n6001 SCENE 0 READY\n"), "SCENE READY"),
            (ok.replace("5001 SCENE 0 CAMERA\n", "5001 SCENE 0 CAMERA\n6001 READY 0\n"), "READY event"),
            (ok.replace(MO_OK, &format!("{MO_OK} idle=0")), "MOTION idle field"),
            (ok.replace("128100 END\n", "128099 SKIP 0 IDLE_CAMERA\n128100 END\n"), "IDLE_CAMERA skip"),
        ] {
            assert!(ok != bad, "{why}: fixture did not change");
            assert!(parse(bad.as_bytes()).is_err(), "{why} must be foreign");
        }
    }

    // ------------------------------------------------------------ MO-3

    /// MO-3: a one-scene log with a PIN readback pair, a window-open readback
    /// pair, a window and a DENSITY line (`open_*`: the window-open verdicts;
    /// `density`: the DENSITY line's fields).
    fn w3_log(open_clock: &str, open_weather: &str, density: &str) -> String {
        [
            HEADER,
            "5 START hook=000600 build=1794606036",
            "40 ARMED records=12 scenes=1 probe=1",
            "41 GO",
            "42 SCENE 0 GATE",
            "43 SCENE 0 PIN",
            "44 SCENE 0 STREAM",
            "1043 READBACK 0 clock 1",
            "1043 READBACK 0 weather 1",
            "2044 SCENE 0 TELEPORT",
            "5000 READBACK 0 coords 1",
            "5000 SCENE 0 STAGE",
            "5001 SCENE 0 CAMERA",
            "5001 SCENE 0 SETTLE",
            &format!("65001 READBACK 0 clock {open_clock}"),
            &format!("65001 READBACK 0 weather {open_weather}"),
            "65001 SCENE 0 MEASURE_OPEN",
            "125001 SCENE 0 MEASURE_CLOSE",
            "125001 WINDOW 0 game_ms=60000 qpc_ms=60000 qpc0_ms=100500",
            "125002 SELF 0 steps=3000 total_us=6000 max_us=40 hist=3000,0,0,0,0,0,0,0",
            &format!("125003 DENSITY 0 {density}"),
            "125004 SCENE 0 TEARDOWN",
            "125005 TEARDOWN 0 1",
            "125006 SCENE 0 DONE",
            "125100 END",
        ]
        .join("\n")
            + "\n"
    }

    const W3_OK: &str = "ticks=3000 frames=3000 missed=0";

    /// SECMO3-8: the open readback is classified by position; PIN mismatches warn.
    #[test]
    fn mo3_readback_positions_and_verdicts() {
        let a = analyze_ok(&w3_log("1", "1", W3_OK));
        assert!(a.valid() && a.window_exclusions.is_empty() && a.window_warnings.is_empty() && a.codes.is_empty(), "{a:?}");
        let d = a.director.unwrap();
        assert_eq!(d.world_readbacks.iter().map(|r| (r.kind, r.at_open, r.ok)).collect::<Vec<_>>(), [("clock", false, true), ("weather", false, true), ("clock", true, true), ("weather", true, true)]);
        // Fixtures: clock 0 / weather 0 at window open -> the window is excluded.
        let a = analyze_ok(&w3_log("0", "1", W3_OK));
        assert!(a.valid() && a.window_exclusions == [WindowExclusion { scene: 0, codes: vec!["CLOCK_DRIFT"] }] && a.codes.contains(&"CLOCK_DRIFT"), "{a:?}");
        // FIX2: weather 0 at window open is the warning WEATHER_UNVERIFIED; the window stays.
        let a = analyze_ok(&w3_log("1", "0", W3_OK));
        assert!(a.window_exclusions.is_empty() && a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["WEATHER_UNVERIFIED"] }], "{a:?}");
        assert!(!a.codes.contains(&"WEATHER_DRIFT") && a.codes.contains(&"WEATHER_UNVERIFIED"), "{a:?}");
        let a = analyze_ok(&w3_log("0", "0", W3_OK));
        assert!(a.window_exclusions == [WindowExclusion { scene: 0, codes: vec!["CLOCK_DRIFT"] }], "{a:?}");
        assert!(a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["WEATHER_UNVERIFIED"] }], "{a:?}");
        // A PIN mismatch with a good window-open readback is a warning only.
        let a = analyze_ok(&w3_log("1", "1", W3_OK).replace("1043 READBACK 0 clock 1", "1043 READBACK 0 clock 0"));
        assert!(a.window_exclusions.is_empty() && a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["CLOCK_PIN_MISMATCH"] }], "{a:?}");
        let a = analyze_ok(&w3_log("1", "1", W3_OK).replace("1043 READBACK 0 weather 1", "1043 READBACK 0 weather 0"));
        assert!(a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["WEATHER_UNVERIFIED"] }], "{a:?}");
        // FIX2: weather 0 at both PIN and open is one warning, no exclusion.
        let a = analyze_ok(&w3_log("1", "0", W3_OK).replace("1043 READBACK 0 weather 1", "1043 READBACK 0 weather 0"));
        assert!(a.window_exclusions.is_empty() && a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["WEATHER_UNVERIFIED"] }], "{a:?}");
        // A readback separated from MEASURE_OPEN by any other line is a PIN readback.
        let gap = w3_log("0", "1", W3_OK).replace("65001 SCENE 0 MEASURE_OPEN", "65001 HEARTBEAT\n65001 SCENE 0 MEASURE_OPEN");
        let a = analyze_ok(&gap);
        assert!(a.window_exclusions.is_empty() && a.window_warnings == [WindowExclusion { scene: 0, codes: vec!["CLOCK_PIN_MISMATCH"] }], "{a:?}");
    }

    /// SECMO3-8 / -16: parser refusals (unknown kind, float, extra field, wrong position).
    #[test]
    fn mo3_readback_and_density_refusals() {
        let ok = w3_log("1", "1", W3_OK);
        assert!(parse(ok.as_bytes()).is_ok());
        for (bad, why) in [
            (ok.replace("65001 READBACK 0 weather 1", "65001 READBACK 0 wind 1"), "unknown kind"),
            (ok.replace("65001 READBACK 0 clock 1", "65001 READBACK 0 clock_min 1"), "clock_min is not a kind (folded into clock)"),
            (ok.replace("65001 READBACK 0 clock 1", "65001 READBACK 0 clock 1.0"), "float verdict"),
            (ok.replace("65001 READBACK 0 clock 1", "65001 READBACK 0 clock 1 12"), "extra field"),
            (ok.replace("65001 READBACK 0 weather 1", "65001 READBACK 0 weather 1\n65001 READBACK 0 weather 1"), "two open weather readbacks"),
            (ok.replace("43 SCENE 0 PIN\n", "40 READBACK 0 clock 1\n43 SCENE 0 PIN\n"), "before ARMED"),
            (ok.replace("43 SCENE 0 PIN\n", "42 READBACK 0 clock 1\n43 SCENE 0 PIN\n"), "before PIN"),
            (ok.replace("125001 SCENE 0 MEASURE_CLOSE", "90000 READBACK 0 clock 1\n125001 SCENE 0 MEASURE_CLOSE"), "inside the window"),
            (ok.replace("125006 SCENE 0 DONE", "125006 SCENE 0 DONE\n125007 READBACK 0 weather 1"), "after teardown"),
            (ok.replace(W3_OK, "ticks=3000 frames=3000 missed=0 peds=12"), "DENSITY count field"),
            (ok.replace(W3_OK, "ticks=3000 frames=3000.5 missed=0"), "DENSITY float"),
            (ok.replace(W3_OK, "ticks=3000 frames=3100 missed=0"), "DENSITY missed disagrees"),
            (ok.replace(W3_OK, "ticks=-1 frames=3000 missed=3001"), "DENSITY negative"),
            (ok.replace(W3_OK, "frames=3000 ticks=3000 missed=0"), "DENSITY field order"),
            (ok.replace("125003 DENSITY 0 ticks=3000 frames=3000 missed=0\n", "").replace("125001 SCENE 0 MEASURE_CLOSE\n", "100000 DENSITY 0 ticks=3000 frames=3000 missed=0\n125001 SCENE 0 MEASURE_CLOSE\n"), "DENSITY inside the window"),
            (ok.replace("125003 DENSITY 0 ticks=3000 frames=3000 missed=0", "125003 DENSITY 0 ticks=3000 frames=3000 missed=0\n125003 DENSITY 0 ticks=3000 frames=3000 missed=0"), "two DENSITY lines"),
        ] {
            assert!(ok != bad, "{why}: fixture did not change");
            assert!(parse(bad.as_bytes()).is_err(), "{why} must be foreign");
        }
        // DENSITY before its WINDOW.
        let early = ok.replace("125003 DENSITY 0 ticks=3000 frames=3000 missed=0\n", "").replace("125001 SCENE 0 MEASURE_CLOSE\n", "125001 SCENE 0 MEASURE_CLOSE\n125001 DENSITY 0 ticks=3000 frames=3000 missed=0\n");
        assert!(parse(early.as_bytes()).is_err(), "DENSITY before WINDOW");
    }

    /// SECMO3-13: DENSITY coverage floors (exclude < 0.4, warn < 0.6; the
    /// script-tick floors shared with `TICK_COVERAGE`).
    #[test]
    fn mo3_density_coverage_floors() {
        let w = |t: u64, f: u64| {
            let a = analyze_ok(&w3_log("1", "1", &format!("ticks={t} frames={f} missed={}", f.saturating_sub(t))));
            (a.window_exclusions.first().map(|w| w.codes.clone()), a.window_warnings.first().map(|w| w.codes.clone()))
        };
        assert_eq!(w(39, 100), (Some(vec!["DENSITY_TICK_MISSED"]), None));
        assert_eq!(w(59, 100), (None, Some(vec!["DENSITY_TICK_WARN"])));
        assert_eq!(w(40, 100), (None, Some(vec!["DENSITY_TICK_WARN"])));
        assert_eq!(w(60, 100), (None, None));
        assert_eq!(w(0, 100), (Some(vec!["DENSITY_TICK_MISSED"]), None));
        assert_eq!(w(0, 0), (Some(vec!["DENSITY_TICK_MISSED"]), None));
        assert_eq!(w(3100, 3000), (None, None));
        // Overnight 2026-12-16 vista-pan window 1: 1608 ticks / 2518 frames, 910 missed.
        assert_eq!(w(1608, 2518), (None, None));
        // SECMO3-16: the analysis JSON carries no f32 text.
        let j = serde_json::to_string(&analyze_ok(&w3_log("1", "1", W3_OK))).unwrap();
        assert!(!j.chars().zip(j.chars().skip(1)).any(|(a, b)| a.is_ascii_digit() && b == '.'), "{j}");
    }

    /// R32: the metric warning vocabulary is closed and warning-only.
    #[test]
    fn r32_metric_warning_codes() {
        assert_eq!(METRIC_WARNINGS.len(), 7);
        for c in ["NIGHT_BLIND", "NIGHT_CLIPPED", "DAY_TOO_DARK", "LIGHT_DELTA_LOW", "CROWD_IN_BAND", "CROWD_LOW", "CROWD_HIGH"] {
            assert!(is_metric_warning(c) && METRIC_WARNINGS.contains(&c), "{c}");
        }
        assert!(!is_metric_warning("CLOCK_DRIFT") && !is_metric_warning("CROWD_HIGH "));
    }

    /// 0.1.1: `ok_log` with its WINDOW line replaced by `window` (the part
    /// after `WINDOW 0 `) and, when given, one `DENSITY 0` line after it.
    fn clamp_log(window: &str, density: Option<(u64, u64)>) -> String {
        let mut w = format!("40061 WINDOW 0 {window}");
        if let Some((t, f)) = density {
            w.push_str(&format!("\n40062 DENSITY 0 ticks={t} frames={f} missed={}", f.saturating_sub(t)));
        }
        ok_log().replace("40061 WINDOW 0 game_ms=40000 qpc_ms=40001", &w)
    }

    /// 0.1.1: the real run's long-frame window (game timer 2210 ms behind over
    /// 60018 ms, six frames of about 435 ms, 2103 steps = 2103 frames).
    const REAL: &str = "game_ms=57808 qpc_ms=60018 qpc0_ms=30660039";

    #[test]
    fn clamp_explains_long_frames_and_keeps_the_window() {
        let a = analyze_ok(&clamp_log(&format!("{REAL} clamp_ms=2209"), Some((2103, 2103))));
        let w = &a.director.as_ref().unwrap().windows[0];
        assert!(a.valid() && !a.codes.contains(&"COUNTER_DISAGREE") && a.codes.contains(&"LONG_FRAMES") && a.window_exclusions.is_empty(), "{a:?}");
        assert!(!w.counter_disagree && w.long_frames && w.clamp_ms == Some(2209), "{w:?}");
        let j = serde_json::to_string(&a).unwrap();
        assert!(j.contains("\"clamp_ms\":2209") && j.contains("\"long_frames\":true") && !j.contains("qpc0"), "{j}");
        // The same window from an older Director (no clamp_ms): the old rule, unchanged.
        for old in [REAL.to_string(), "game_ms=57808 qpc_ms=60018".to_string()] {
            let a = analyze_ok(&clamp_log(&old, Some((2103, 2103))));
            let w = &a.director.as_ref().unwrap().windows[0];
            assert!(a.codes.contains(&"COUNTER_DISAGREE") && !a.codes.contains(&"LONG_FRAMES") && w.counter_disagree && w.clamp_ms.is_none(), "{a:?}");
            let j = serde_json::to_string(&a).unwrap();
            assert!(!j.contains("clamp_ms") && !j.contains("long_frames"), "an old log serialises as before: {j}");
        }
    }

    #[test]
    fn clamp_does_not_hide_a_wrong_timer() {
        let dis = |window: &str, d: Option<(u64, u64)>| {
            let a = analyze_ok(&clamp_log(window, d));
            (a.codes.contains(&"COUNTER_DISAGREE"), a.codes.contains(&"LONG_FRAMES"))
        };
        // Not explained: the clamp covers 500 of the 2210 ms.
        assert_eq!(dis(&format!("{REAL} clamp_ms=500"), Some((2103, 2103))), (true, false));
        // A timer slow on short frames (no long frame): still flagged.
        assert_eq!(dis(&format!("{REAL} clamp_ms=0"), Some((2103, 2103))), (true, false));
        // A timer fast on short frames: flagged with or without long frames (the clamp never raises the reference).
        assert_eq!(dis("game_ms=61300 qpc_ms=60018 qpc0_ms=1 clamp_ms=0", Some((2103, 2103))), (true, false));
        assert_eq!(dis("game_ms=61300 qpc_ms=60018 qpc0_ms=1 clamp_ms=2209", Some((2103, 2103))), (true, false));
        // Within the limit of QPC itself the window is kept as before: the clamp only explains a
        // gap the old rule flags, it never adds a flag (a runtime whose timer is not capped stays as it was).
        assert_eq!(dis("game_ms=59100 qpc_ms=60018 qpc0_ms=1 clamp_ms=2209", Some((2103, 2103))), (false, false));
        // A clamp larger than the gap: the game timer then runs ahead of qpc - clamp by over the limit.
        assert_eq!(dis(&format!("{REAL} clamp_ms=3500"), Some((2103, 2103))), (true, false));
        // Agreeing timers stay quiet with any honest clamp.
        assert_eq!(dis("game_ms=60018 qpc_ms=60018 qpc0_ms=1 clamp_ms=900", Some((2103, 2103))), (false, false));
        // Not exact (a step spans several frames, or no MOTION/DENSITY line): the clamp is not used.
        assert_eq!(dis(&format!("{REAL} clamp_ms=2209"), Some((2000, 2103))), (true, false));
        assert_eq!(dis(&format!("{REAL} clamp_ms=2209"), Some((0, 0))), (true, false));
        assert_eq!(dis(&format!("{REAL} clamp_ms=2209"), None), (true, false));
    }

    #[test]
    fn clamp_counter_check_limits() {
        // 60018 ms: the limit is 1200 ms (2%), at the line not flagged.
        assert_eq!(counter_check(58818, 60018, None), (false, false));
        assert_eq!(counter_check(58817, 60018, None), (true, false));
        assert_eq!(counter_check(58817, 60018, Some(1)), (false, true));
        // Explained iff |clamp - 2210| <= 1200.
        assert_eq!(counter_check(57808, 60018, Some(3410)), (false, true));
        assert_eq!(counter_check(57808, 60018, Some(3411)), (true, false));
        assert_eq!(counter_check(57808, 60018, Some(1010)), (false, true));
        assert_eq!(counter_check(57808, 60018, Some(1009)), (true, false));
        assert_eq!(counter_check(61219, 60018, Some(60018)), (true, false), "ahead of QPC is never explained");
        // Short windows keep the 100 ms floor; a clamp over the QPC span (refused by the parser) cannot wrap.
        assert_eq!(counter_check(4800, 5000, Some(100)), (false, true));
        assert_eq!(counter_check(0, 5000, Some(u64::MAX)), (false, true));
    }

    #[test]
    fn clamp_malformed_values_refuse_the_log() {
        let bad = |window: &str| parse(clamp_log(window, Some((2103, 2103))).as_bytes());
        for c in ["-1", "+5", "1e3", "01", "inf", "nan", "NaN", "", "2209.0", "12345678901", "60019"] {
            assert_eq!(bad(&format!("{REAL} clamp_ms={c}")), Err(LogStatus::ForeignLine), "clamp_ms={c}");
        }
        assert_eq!(bad("game_ms=57808 qpc_ms=60018 clamp_ms=2209"), Err(LogStatus::ForeignLine), "clamp_ms without qpc0_ms");
        assert_eq!(bad("game_ms=57808 qpc_ms=60018 clamp_ms=2209 qpc0_ms=1"), Err(LogStatus::ForeignLine), "out of order");
        assert_eq!(bad(&format!("{REAL} clamp_ms=1 clamp_ms=1")), Err(LogStatus::ForeignLine), "twice");
        assert_eq!(bad(&format!("{REAL} clamp=1")), Err(LogStatus::ForeignLine), "another key");
        // The caps: at most the window's QPC span and at most CLAMP_MAX_MS.
        assert!(bad(&format!("{REAL} clamp_ms=60018")).is_ok());
        assert!(bad("game_ms=700000 qpc_ms=700000 qpc0_ms=1 clamp_ms=600000").is_ok());
        assert_eq!(bad("game_ms=700000 qpc_ms=700000 qpc0_ms=1 clamp_ms=600001"), Err(LogStatus::ForeignLine), "over CLAMP_MAX_MS");
        let a = analyze(Ok(clamp_log(&format!("{REAL} clamp_ms=60019"), Some((2103, 2103))).into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        assert!(!a.valid() && a.invalid.contains(&"DIRECTOR_LOG_REFUSED"), "{a:?}");
    }
}
