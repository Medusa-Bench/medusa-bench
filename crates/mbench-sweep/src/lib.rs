// SPDX-License-Identifier: GPL-3.0-or-later
//! PLAN-V1 V1-1: the T0 sweep runner (no hook).
//!
//! `mbench sweep plan|run|resume|recover|report` run a list of variants on
//! the test copy, one launch per measured run, a discarded warm-up after each
//! identity change, A/B/A order, and write one comparison table. The only
//! writer into the test copy besides the launch tool is [`apply`]; marker
//! and journal writes live in [`durable`]; backups and reports go through
//! `mbench_detect::out`. Process creation lives in [`spawn`] only.
//!
//! V1-1G wires the V1-P arm gate for arm `sweep` ([`armgate::arm_gate_check`])
//! into `run`/`resume` preflight and before every spawn, adds the SECV1G-2
//! whole-file pre-edit check and the read-only `sweep pins-capture` verb
//! ([`capture`]). The config-baseline pins (`pins/config-baseline.json`)
//! refuse `CONFIG_BASELINE_UNPINNED` until the main session commits a
//! user-confirmed capture.
//!
//! V1-1F.1 adds [`pmcap`]: with spec `presentmon: true`, one PresentMon
//! capture per measured launch through `mbench_presentmon::capture::run_unpersisted`
//! (verified exe, permission gate, never elevated), its readiness check and
//! the per-launch evidence persisted under `<sweep dir>\pm\<name>`.

pub mod apply;
pub mod armgate;
pub mod awake;
pub mod capture;
pub mod date;
pub mod durable;
pub mod focuskeep;
pub mod gamewin;
pub mod ini;
pub mod measure;
pub mod optipreset;
pub mod paths;
pub mod pins;
pub mod plan;
pub mod pmcap;
pub mod realwatch;
pub mod report;
pub mod runner;
pub mod saveguard;
pub mod screen;
pub mod shot;
pub mod spawn;
pub mod spec;
pub mod table;

#[cfg(test)]
#[path = "../tests/unit/mod.rs"]
mod unit;

/// P1-6: the launcher's read-only frame-capture permission state (token
/// membership of the built-in group Performance Log Users / strict admin).
/// Re-exported so the launcher (which must not depend on mbench-presentmon
/// directly) can show the state without spawning a helper.
pub use mbench_presentmon::perm::PermState;

/// P1-6: the current process token's permission state. Read-only; never
/// elevates and changes no account or group.
pub fn pm_permission() -> PermState {
    mbench_presentmon::perm::check()
}

use std::fmt;

/// A refusal or stop: a fixed code plus a short detail (never a value read
/// from the test copy, a path from input, or an env value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: String,
}

impl Refusal {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Refusal {
        Refusal { code, detail: detail.into() }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{}", self.code)
        } else {
            write!(f, "{}: {}", self.code, self.detail)
        }
    }
}

pub type Res<T> = Result<T, Refusal>;

pub fn refuse<T>(code: &'static str, detail: impl Into<String>) -> Res<T> {
    Err(Refusal::new(code, detail))
}

/// Lower-case hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SHA-256 of bytes.
pub fn sha256(b: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(b).into()
}

/// A typed 32-hex run id (SECV11-4 `-SweepId` form).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunId([u8; 16]);

impl RunId {
    /// A fresh id from the system CSPRNG; an all-zero draw is refused.
    pub fn new() -> Res<RunId> {
        let mut b = [0u8; 16];
        if getrandom::fill(&mut b).is_err() || b == [0; 16] {
            return refuse("SWEEP_RUNID_SOURCE", "the system random source failed");
        }
        Ok(RunId(b))
    }

    /// Parse exactly `^[0-9a-f]{32}$`.
    pub fn parse(s: &str) -> Option<RunId> {
        if s.len() != 32 || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
            return None;
        }
        let mut b = [0u8; 16];
        for (i, out) in b.iter_mut().enumerate() {
            *out = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(RunId(b))
    }

    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    /// The first 8 hex digits (`-Name <sweepid8>-<idx>-<attempt>`, SECV11-9).
    pub fn short(&self) -> String {
        self.hex()[..8].to_string()
    }
}

/// Every code this crate prints (for docs and the needle-free status line).
pub mod codes {
    pub const ARM_GATE_REFUSED: &str = "ARM_GATE_REFUSED";
    pub const SWEEP_CAPTURE_REFUSED: &str = "SWEEP_CAPTURE_REFUSED";
    pub const INI_UNSAFE_BYTES: &str = "INI_UNSAFE_BYTES";
    pub const SWEEP_MASK_VALUE: &str = "SWEEP_MASK_VALUE";
    pub const SWEEP_MASK_UNPINNED: &str = "SWEEP_MASK_UNPINNED";
    /// The launch tool's code (V1-1G SECV1G-3), listed for the docs.
    pub const SWEEP_NOT_ARMED: &str = "SWEEP_NOT_ARMED";
    pub const CONFIG_BASELINE_UNPINNED: &str = "CONFIG_BASELINE_UNPINNED";
    pub const CONFIG_BASELINE_MISMATCH: &str = "CONFIG_BASELINE_MISMATCH";
    pub const SWEEP_BUSY: &str = "SWEEP_BUSY";
    pub const SWEEP_ELEVATED: &str = "SWEEP_ELEVATED";
    pub const SWEEP_RECOVERY_REFUSED: &str = "SWEEP_RECOVERY_REFUSED";
    pub const SWEEP_DRIFT: &str = "SWEEP_DRIFT";
    pub const SWEEP_DRIFT_NO_MARKER: &str = "SWEEP_DRIFT_NO_MARKER";
    pub const SWEEP_BACKUP_UNVERIFIED: &str = "SWEEP_BACKUP_UNVERIFIED";
    pub const SWEEP_JOURNAL_CORRUPT: &str = "SWEEP_JOURNAL_CORRUPT";
    pub const SWEEP_MARKER_INVALID: &str = "SWEEP_MARKER_INVALID";
    pub const SWEEP_SPEC_CHANGED: &str = "SWEEP_SPEC_CHANGED";
    pub const SWEEP_TOOLCHAIN_CHANGED: &str = "SWEEP_TOOLCHAIN_CHANGED";
    pub const SWEEP_OUTPUT_EXISTS: &str = "SWEEP_OUTPUT_EXISTS";
    pub const SWEEP_OUTPUT_AMBIGUOUS: &str = "SWEEP_OUTPUT_AMBIGUOUS";
    pub const SWEEP_PATH_REFUSED: &str = "SWEEP_PATH_REFUSED";
    pub const SWEEP_IO: &str = "SWEEP_IO";
    pub const SWEEP_PRIVACY: &str = "SWEEP_PRIVACY";
    pub const SWEEP_NOT_FOUND: &str = "SWEEP_NOT_FOUND";
    pub const LAUNCH_BUDGET_EXCEEDED: &str = "LAUNCH_BUDGET_EXCEEDED";
    pub const LAUNCH_BUDGET_REACHED: &str = "LAUNCH_BUDGET_REACHED";
    pub const SPEC_INVALID: &str = "SPEC_INVALID";
    pub const VARIANT_KIND_UNKNOWN: &str = "VARIANT_KIND_UNKNOWN";
    pub const KEY_NOT_ALLOWLISTED: &str = "KEY_NOT_ALLOWLISTED";
    pub const KEY_NEVER_ALLOWLISTED: &str = "KEY_NEVER_ALLOWLISTED";
    pub const VALUE_NEVER_ALLOWLISTED: &str = "VALUE_NEVER_ALLOWLISTED";
    pub const VALUE_BAD_CHARS: &str = "VALUE_BAD_CHARS";
    pub const VALUE_OUT_OF_DOMAIN: &str = "VALUE_OUT_OF_DOMAIN";
    pub const ENV_NOT_ALLOWLISTED: &str = "ENV_NOT_ALLOWLISTED";
    pub const ENV_NAME_REFUSED: &str = "ENV_NAME_REFUSED";
    pub const ENV_DENYLISTED: &str = "ENV_DENYLISTED";
    pub const ENV_BASE_OVERRIDE: &str = "ENV_BASE_OVERRIDE";
    pub const ENV_VALUE_REFUSED: &str = "ENV_VALUE_REFUSED";
    pub const SETTING_OVERRIDDEN: &str = "SETTING_OVERRIDDEN";
    pub const PRESET_CONFLICT: &str = "PRESET_CONFLICT";
    pub const PRESET_UNSUPPORTED: &str = "PRESET_UNSUPPORTED";
    pub const FRAME_CAP_UNSUPPORTED: &str = "FRAME_CAP_UNSUPPORTED";
    /// V1-1F.1: the PresentMon readiness check or a machine-wide capture
    /// code refused or stopped the sweep (the PM code is the detail).
    pub const PRESENTMON_UNAVAILABLE: &str = "PRESENTMON_UNAVAILABLE";
    /// V1-1F.1: a measured `presentmon: true` launch without a persisted,
    /// readable, bound capture summary.
    pub const PM_NOT_CAPTURED: &str = "PM_NOT_CAPTURED";
    /// V1-1F.1: no single test-copy game pid to capture (per launch).
    pub const PM_TARGET_AMBIGUOUS: &str = "PM_TARGET_AMBIGUOUS";
    /// Phase 0: the fixed game pid owns no visible game window (it does not present).
    pub const PM_TARGET_NOT_PRESENTING: &str = "PM_TARGET_NOT_PRESENTING";
    /// V1-1F.1: a row flag (never a launch failure): the FG config and the
    /// PresentMon frame types disagree.
    pub const FG_CONFIG_MISMATCH: &str = "FG_CONFIG_MISMATCH";
    pub const INI_AMBIGUOUS: &str = "INI_AMBIGUOUS";
    pub const INI_KEY_MISSING: &str = "INI_KEY_MISSING";
    pub const ENV_MISMATCH: &str = "ENV_MISMATCH";
    pub const VARIANT_NOT_APPLIED: &str = "VARIANT_NOT_APPLIED";
    pub const PARSE_UNKNOWN: &str = "PARSE_UNKNOWN";
    pub const LAUNCH_TIMEOUT: &str = "LAUNCH_TIMEOUT";
    pub const WORLD_NOT_REACHED: &str = "WORLD_NOT_REACHED";
    pub const DEVICE_LOST: &str = "DEVICE_LOST";
    pub const TOOL_FAILED: &str = "TOOL_FAILED";
    pub const SUMMARY_INVALID: &str = "SUMMARY_INVALID";
    pub const DISK_FREE_FLOOR: &str = "DISK_FREE_FLOOR";
    /// V1-2a: an overhead spec breaks one of the rules O1-O8 (`spec.rs`).
    pub const OVERHEAD_SPEC_INVALID: &str = "OVERHEAD_SPEC_INVALID";
    /// V1-2a: a hook file (`ViceHook.dll`, `lbench-director.asi`) is not a
    /// plain file at its compiled-in place (preflight, before any write).
    pub const OVERHEAD_HOOKS_MISSING: &str = "OVERHEAD_HOOKS_MISSING";
    /// V1-2a: a launch's evidence does not show its overhead arm (launch failure).
    pub const OVERHEAD_ARM_NOT_APPLIED: &str = "OVERHEAD_ARM_NOT_APPLIED";
    /// V1-2a: a measured launch of an overhead sweep started with a cold
    /// pipeline warm manifest (launch failure).
    pub const COLD_MANIFEST: &str = "COLD_MANIFEST";
    /// V1-2a (SECV12a-r2-6): the launch tool's ViceHook marker
    /// `runs\vh-armed.json` exists (overhead preflight and each overhead spawn).
    pub const VH_MARKER_PRESENT: &str = "VH_MARKER_PRESENT";
    /// SECST-9 (`saveguard`): the saves target is (or holds) the main install.
    pub const SAVES_MAIN_REFUSED: &str = "SAVES_MAIN_REFUSED";
    /// SECST-9: the saves target is not the pinned test copy, or a folder is missing.
    pub const SAVES_TARGET_REFUSED: &str = "SAVES_TARGET_REFUSED";
    /// First start (kept in `saveguard`, catalogued by the launcher's first-start block).
    pub use crate::saveguard::{COPY_NOT_STARTED, FIRST_START_DONE};
    /// SECST-9: a link or junction on a saves, settings or snapshot path.
    pub const SAVES_REPARSE: &str = "SAVES_REPARSE";
    /// SECST-9: a cloud-sync reparse point or cloud-managed entry (OneDrive or
    /// another Cloud Files provider) on a saves, settings or snapshot path.
    pub const SAVES_CLOUD_SYNC: &str = "SAVES_CLOUD_SYNC";
    pub const SAVES_IO: &str = "SAVES_IO";
    /// SECST-9: the saves tree is too large or deep, or holds a name the restore cannot reproduce.
    pub const SAVES_LIMIT: &str = "SAVES_LIMIT";
    /// SECST-9: a snapshot does not verify; nothing restored.
    pub const SAVES_BACKUP_CORRUPT: &str = "SAVES_BACKUP_CORRUPT";
    /// SECST-9: more than one pending snapshot; nothing restored.
    pub const SAVES_BACKUP_AMBIGUOUS: &str = "SAVES_BACKUP_AMBIGUOUS";
    /// SECST-9: after a restore the hashes still differ; the snapshot stays.
    pub const SAVES_RESTORE_MISMATCH: &str = "SAVES_RESTORE_MISMATCH";
    /// SECST-9: a test-copy game is alive; no snapshot or restore.
    pub const SAVES_GAME_RUNNING: &str = "SAVES_GAME_RUNNING";
    /// SECST-9: another run or recovery holds the saves lock.
    pub const SAVES_BUSY: &str = "SAVES_BUSY";
    /// SECST-9: a pack run ended without a verified restore (the snapshot stays).
    pub const SAVES_NOT_RESTORED: &str = "SAVES_NOT_RESTORED";
    /// Save import: the benchmark copy has no save yet (pack run preflight, setup status).
    pub const COPY_NO_SAVE: &str = "COPY_NO_SAVE";
    /// Save import: the source folder is not a plain larp install, or it is the main install.
    pub const IMPORT_SOURCE_INVALID: &str = "IMPORT_SOURCE_INVALID";
    /// Save import: the source is the benchmark copy itself.
    pub const IMPORT_SOURCE_IS_COPY: &str = "IMPORT_SOURCE_IS_COPY";
    /// Save import: the source holds no save file.
    pub const IMPORT_SOURCE_NO_SAVE: &str = "IMPORT_SOURCE_NO_SAVE";
    /// Save import: the source saves changed while they were copied; nothing copied.
    pub const IMPORT_SOURCE_CHANGED: &str = "IMPORT_SOURCE_CHANGED";
    /// Save import: the benchmark copy already holds a save; nothing overwritten.
    pub const IMPORT_TARGET_HAS_SAVE: &str = "IMPORT_TARGET_HAS_SAVE";
    /// Save import: a run's saves snapshot still waits to be put back.
    pub const IMPORT_RUN_LEFTOVER: &str = "IMPORT_RUN_LEFTOVER";
    /// Save import: the copy failed and was undone.
    pub const IMPORT_FAILED: &str = "IMPORT_FAILED";
    /// F5: a runner (launcher) data folder whose saves folder holds no save (pack run preflight).
    pub const RUNNER_NO_SAVE: &str = "RUNNER_NO_SAVE";
}
