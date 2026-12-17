// SPDX-License-Identifier: GPL-3.0-or-later
//! The launch list (body §2-§3, SECV11-5/-6/-8): A/B/A order with the
//! round's variant order rotated, one discarded warm-up before every
//! measured launch whose identity differs from the previous launch's, the
//! planned env (a compiled-in copy of the tool's base env) and the budget.
//!
//! V1-2a: an overhead arm's identity adds its `overhead_arm` value; the
//! planned env takes the spec's frame cap and leaves `NO_MODS` out for the
//! hooked arm; [`overhead_tool_args`] is the one place that names the tool's
//! `-FrameCap`, `-OverheadHooked`, `-ViceHook` and `-Director` arguments.
//!
//! V1-2b: the `host_idle` arm (R13 arm B) plans like `hooked_dormant`
//! without the Director: no `NO_MODS`, and the tool switch `-OverheadHostIdle`
//! with `-ViceHook` alone.

use crate::paths::Paths;
use crate::spec::{CheckedArm, Checked, OverheadArm};
use std::path::PathBuf;
use crate::table::{self, BASE_ENV_SUFFIXES};
use crate::{codes, refuse, Res};

/// One planned launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub idx: usize,
    pub arm: usize,
    pub warmup: bool,
    /// 0 for the leading A; then 1..=repeats.
    pub round: u32,
}

/// The identity key of an arm (body §2; SECV11-6 constant scene): sha256
/// over the normalised edits, the runtime profile id, the env and the
/// frame cap. All env names are included (more warm-ups, never fewer).
pub fn identity(arm: &CheckedArm, frame_cap: u32) -> [u8; 32] {
    let mut s = format!("scene=t0-default\nprofile={}\nframe_cap={frame_cap}\noptiscaler=unpinned\n", mbench_runtime::larp().id.value.as_str());
    for e in &arm.ini {
        s.push_str(&format!("ini {} [{}] {}={}\n", e.file, e.section, e.key, e.value));
    }
    for (n, v) in &arm.env {
        s.push_str(&format!("env {n}={v}\n"));
    }
    // V1-2a: only for an overhead arm, so every existing identity is unchanged.
    if let Some(o) = arm.overhead {
        s.push_str(&format!("overhead={}\n", o.as_str()));
    }
    crate::sha256(s.as_bytes())
}

/// The arm sequence: A, then per round each variant followed by A; round
/// `r` starts at variant `r mod n`.
pub fn arm_sequence(n_variants: usize, repeats: u32) -> Vec<(usize, u32)> {
    let mut v = vec![(0usize, 0u32)];
    for r in 0..repeats {
        for k in 0..n_variants {
            v.push(((k + r as usize) % n_variants + 1, r + 1));
            v.push((0, r + 1));
        }
    }
    v
}

/// The full launch list, warm-ups included.
pub fn schedule(c: &Checked) -> Vec<Slot> {
    let ids: Vec<[u8; 32]> = c.arms.iter().map(|a| identity(a, c.spec.frame_cap)).collect();
    let mut out: Vec<Slot> = Vec::new();
    let mut prev: Option<[u8; 32]> = None;
    for (arm, round) in arm_sequence(c.arms.len() - 1, c.spec.repeats) {
        if prev != Some(ids[arm]) {
            out.push(Slot { idx: out.len(), arm, warmup: true, round });
        }
        out.push(Slot { idx: out.len(), arm, warmup: false, round });
        prev = Some(ids[arm]);
    }
    out
}

/// `sweep plan` / `run`: refuse a plan whose launches (warm-ups included)
/// exceed `budget.launches` (SECV11-8).
pub fn check_budget(c: &Checked, slots: &[Slot]) -> Res<()> {
    if slots.len() as u64 > u64::from(c.spec.budget.launches) {
        return refuse(codes::LAUNCH_BUDGET_EXCEEDED, format!("{} planned launches (warm-ups included) exceed budget.launches {}", slots.len(), c.spec.budget.launches));
    }
    Ok(())
}

/// The env the tool gives the game for `arm` (run-test.ps1
/// `Get-VhPlannedEnv` @ cecd159 :183-198): the base env, the arm's extras,
/// then `NO_MODS=1` last. Equal to `planned_env_for(paths, arm, 60)`.
pub fn planned_env(paths: &Paths, arm: &CheckedArm) -> Vec<(String, String)> {
    planned_env_for(paths, arm, 60)
}

/// V1-2a: [`planned_env`] with `FRAME_RATE=<frame_cap>` (the tool's
/// `-FrameCap`), and without the trailing `NO_MODS=1` for an arm that loads
/// the hook (`hooked_dormant`, V1-2b `host_idle`; the tool's `-ViceHook`
/// path sets no `NO_MODS`).
pub fn planned_env_for(paths: &Paths, arm: &CheckedArm, frame_cap: u32) -> Vec<(String, String)> {
    let root = paths.test_root.to_string_lossy().into_owned();
    let input = paths.runs_dir.join("input").join("menu.txt").to_string_lossy().into_owned();
    let vals = [format!("{root}\\cache"), format!("{root}\\data"), frame_cap.to_string(), format!("{root}\\bin\\dlss"), format!("{root}\\bin\\fsr"), "1".into(), "keys".into(), "1".into(), input];
    let mut e: Vec<(String, String)> = BASE_ENV_SUFFIXES[..9].iter().zip(vals).map(|(s, v)| (table::full(s), v)).collect();
    for (n, v) in &arm.env {
        match e.iter_mut().find(|(k, _)| k == n) {
            Some(slot) => slot.1 = v.clone(),
            None => e.push((n.clone(), v.clone())),
        }
    }
    if !arm.overhead.is_some_and(OverheadArm::loads_hook) {
        e.push((table::full("NO_MODS"), "1".into()));
    }
    e
}

/// The tool `-Name` of a launch (SECV11-9): `<sweepid8>-<idx>-<attempt>`.
pub fn launch_name(run: &crate::RunId, idx: usize, attempt: u32) -> String {
    format!("{}-{idx}-{attempt}", run.short())
}

/// The tool arguments of one launch (after the fixed tool args). Every
/// spawn carries `-SweepId <runid>` (SECV11-D1-4).
pub fn tool_args(c: &Checked, run: &crate::RunId, slot: &Slot, attempt: u32) -> Vec<String> {
    let mut a = vec!["-Name".to_string(), launch_name(run, slot.idx, attempt), "-SweepId".into(), run.hex(), "-SoakMinutes".into(), c.spec.window_minutes.to_string(), "-MaxWaitWorldMinutes".into(), c.spec.timeouts.world_minutes.to_string()];
    let env = &c.arms[slot.arm].env;
    if !env.is_empty() {
        a.push("-ExtraEnv".into());
        a.push(env.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(","));
    }
    a
}

/// V1-2a: the two hook files the hooked arm's tool argv names. In
/// production they are the compiled-in `%LOCALAPPDATA%` derivations of
/// `director_run.rs`; outputs show [`HookPaths::labels`] only (SECV12a-9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPaths {
    pub vicehook_dll: PathBuf,
    pub director_asi: PathBuf,
}

impl HookPaths {
    /// The printable labels (`sweep plan`): never a real path.
    pub fn labels() -> HookPaths {
        HookPaths { vicehook_dll: PathBuf::from(r"<vicehook_out>\ViceHook.dll"), director_asi: PathBuf::from(r"<director_out>\lbench-director.asi") }
    }
}

/// V1-2a: the tool arguments of one launch of `c`: [`tool_args`] unchanged,
/// then `-FrameCap <n>` only if the spec's `frame_cap` is not 60, then for a
/// `hooked_dormant` arm exactly `-OverheadHooked -ViceHook <dll> -Director
/// <asi>`. It never emits `-Plan`, `-PlanNonce`, `-PlanSha256`,
/// `-OmitEnvNonce`, `-ConsoleScript` or `-ExtraEnv` beyond `tool_args`'
/// (an overhead spec has no env, O3). For an ordinary spec it equals `tool_args`.
///
/// V1-2b: for a `host_idle` arm exactly `-OverheadHostIdle -ViceHook <dll>`
/// after the same prefix; never `-Director` or `-OverheadHooked`. The
/// `-Director` pair is emitted only inside the `hooked_dormant` branch.
pub fn overhead_tool_args(c: &Checked, run: &crate::RunId, slot: &Slot, attempt: u32, hooks: &HookPaths) -> Vec<String> {
    let mut a = tool_args(c, run, slot, attempt);
    if c.spec.frame_cap != 60 {
        a.push("-FrameCap".into());
        a.push(c.spec.frame_cap.to_string());
    }
    let arm = c.arms[slot.arm].overhead;
    let switch = match arm {
        Some(OverheadArm::HookedDormant) => "-OverheadHooked",
        Some(OverheadArm::HostIdle) => "-OverheadHostIdle",
        Some(OverheadArm::Plain) | None => return a,
    };
    a.push(switch.into());
    a.push("-ViceHook".into());
    a.push(hooks.vicehook_dll.to_string_lossy().into_owned());
    if arm == Some(OverheadArm::HookedDormant) {
        a.push("-Director".into());
        a.push(hooks.director_asi.to_string_lossy().into_owned());
    }
    a
}
