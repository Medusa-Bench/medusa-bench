// SPDX-License-Identifier: GPL-3.0-or-later
//! The sweep spec `mbench-sweep/1` (JSON, `deny_unknown_fields`, ≤64 KiB).
//! Body §1 as amended: no `scene` (SECV11-6); sweep-level `frame_cap`
//! (domain `{60}`, SECV11-5/PV11-2) and `budget` (SECV11-8). Every check
//! here is pure and runs before any write.
//!
//! V1-2a (overhead gate): the edit kind `overhead_arm` and the optional
//! sweep field `overhead` (rules O1-O8 in [`check_overhead`]). An overhead
//! spec may use `frame_cap` 60, 120 or 240; every other spec keeps `{60}`.
//! A spec without either checks to the same `Checked` as before.
//!
//! V1-2b: the `overhead_arm` value `host_idle` (R13 arm B), admitted by O2
//! only as the one variant against a `plain` baseline.

use crate::codes;
use crate::table::{self, Table};
use crate::{refuse, Refusal, Res};
use serde::Deserialize;

pub const SCHEMA: &str = "mbench-sweep/1";
pub const MAX_BYTES: usize = 64 * 1024;
const KINDS: [&str; 6] = ["optiscaler_ini", "larp_settings_ini", "env", "preset", "game_preset", "overhead_arm"];
/// V1-2a O8 (SECV12a-r2-2): the slack K in
/// `launch_minutes >= world_minutes + window_minutes + K` for overhead
/// specs (provisional until launch acceptance P4 checks it against the
/// measured hooked-arm tool overhead).
pub const OVERHEAD_LAUNCH_SLACK_MINUTES: u32 = 15;
/// V1-2a O5: the `frame_cap` domain of an overhead spec (F-8).
pub const OVERHEAD_FRAME_CAPS: [u32; 3] = [60, 120, 240];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub schema: String,
    pub baseline: Arm,
    pub variants: Vec<Arm>,
    pub repeats: u32,
    pub window_minutes: u32,
    pub presentmon: bool,
    pub frame_cap: u32,
    pub budget: Budget,
    pub stop: Stop,
    pub timeouts: Timeouts,
    /// V1-2a: present if and only if some arm has an `overhead_arm` edit (O1).
    pub overhead: Option<Overhead>,
}

/// V1-2a: the overhead gate's setting (`bound`) and grade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overhead {
    pub bound: Bound,
    pub grade: Grade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Gpu,
    Cpu,
}

impl Bound {
    pub fn as_str(self) -> &'static str {
        match self {
            Bound::Gpu => "gpu",
            Bound::Cpu => "cpu",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    Smoke,
    Certificate,
}

impl Grade {
    pub fn as_str(self) -> &'static str {
        match self {
            Grade::Smoke => "smoke",
            Grade::Certificate => "certificate",
        }
    }
    /// O4 and the verdict's N: the minimum launches per arm.
    pub fn min_launches(self) -> u32 {
        match self {
            Grade::Smoke => 4,
            Grade::Certificate => 8,
        }
    }
    /// The TOST margin m as a fraction (±2% smoke, ±1% certificate).
    pub fn margin(self) -> f64 {
        match self {
            Grade::Smoke => 0.02,
            Grade::Certificate => 0.01,
        }
    }
}

/// V1-2a: the value of an `overhead_arm` edit (a closed enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverheadArm {
    /// A plain sweep launch (mods loader off).
    Plain,
    /// The pinned ViceHook and the pinned Director installed, the Director
    /// dormant (no plan); the mods loader on.
    HookedDormant,
    /// V1-2b (R13 arm B): the pinned ViceHook alone installed (no Director,
    /// no `.asi`, no console script); the mods loader on.
    HostIdle,
}

impl OverheadArm {
    pub fn as_str(self) -> &'static str {
        match self {
            OverheadArm::Plain => "plain",
            OverheadArm::HookedDormant => "hooked_dormant",
            OverheadArm::HostIdle => "host_idle",
        }
    }

    /// V1-2b: the arm installs the pinned ViceHook (the mods loader on):
    /// `hooked_dormant` and `host_idle`.
    pub fn loads_hook(self) -> bool {
        matches!(self, OverheadArm::HookedDormant | OverheadArm::HostIdle)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arm {
    pub id: String,
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    OptiscalerIni { section: String, key: String, value: String },
    LarpSettingsIni { section: String, key: String, value: String },
    Env { name: String, value: String },
    Preset { name: String, edits: Vec<Edit> },
    GamePreset { name: String },
    OverheadArm { value: OverheadArm },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub launches: u32,
    pub wall_minutes: u32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub variant_consecutive_failures: u32,
    pub total_failures: u32,
    pub disk_free_floor_mb: u64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeouts {
    pub launch_minutes: u32,
    pub world_minutes: u32,
}

/// One checked ini edit (canonical section/key names from the table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniEdit {
    pub file: usize,
    pub section: &'static str,
    pub key: &'static str,
    pub value: String,
}

/// One arm after checking and preset expansion.
#[derive(Debug, Clone)]
pub struct CheckedArm {
    pub id: String,
    pub ini: Vec<IniEdit>,
    pub env: Vec<(String, String)>,
    /// V1-2a: the arm's `overhead_arm` value (`None` in an ordinary spec).
    pub overhead: Option<OverheadArm>,
}

#[derive(Debug, Clone)]
pub struct Checked {
    pub spec: Spec,
    pub sha256: [u8; 32],
    /// Index 0 = baseline A, then the variants in spec order.
    pub arms: Vec<CheckedArm>,
}

impl Checked {
    /// The allowlist indices any arm edits.
    pub fn touched(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.arms.iter().flat_map(|a| a.ini.iter().map(|e| e.file)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

fn id_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len()) && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Named code for an unknown or missing `kind` before typed parsing.
fn check_kinds(v: &serde_json::Value) -> Res<()> {
    fn edits(v: &serde_json::Value, depth: u32) -> Res<()> {
        let Some(list) = v.get("edits").and_then(|e| e.as_array()) else { return Ok(()) };
        for e in list {
            match e.get("kind").and_then(|k| k.as_str()) {
                Some(k) if KINDS.contains(&k) => {
                    if k == "preset" {
                        if depth > 0 {
                            return refuse(codes::SPEC_INVALID, "a preset inside a preset");
                        }
                        edits(e, depth + 1)?;
                    }
                    if k == "overhead_arm" && depth > 0 {
                        return refuse(codes::OVERHEAD_SPEC_INVALID, "an overhead_arm edit inside a preset");
                    }
                }
                _ => return refuse(codes::VARIANT_KIND_UNKNOWN, "an edit kind must be one of optiscaler_ini, larp_settings_ini, env, preset, overhead_arm"),
            }
        }
        Ok(())
    }
    if let Some(b) = v.get("baseline") {
        edits(b, 0)?;
    }
    if let Some(vs) = v.get("variants").and_then(|x| x.as_array()) {
        for a in vs {
            edits(a, 0)?;
        }
    }
    Ok(())
}

fn flatten<'e>(edits: &'e [Edit], out: &mut Vec<&'e Edit>) -> Res<()> {
    for e in edits {
        match e {
            Edit::Preset { name, edits } => {
                if !id_ok(name) {
                    return refuse(codes::SPEC_INVALID, "a preset name must be 1-32 of a-z 0-9 -");
                }
                for x in edits {
                    if matches!(x, Edit::Preset { .. }) {
                        return refuse(codes::SPEC_INVALID, "a preset inside a preset");
                    }
                    if matches!(x, Edit::OverheadArm { .. }) {
                        return refuse(codes::OVERHEAD_SPEC_INVALID, "an overhead_arm edit inside a preset");
                    }
                }
                flatten(edits, out)?;
            }
            Edit::GamePreset { .. } => return refuse(codes::PRESET_UNSUPPORTED, "no file-editable game preset exists on this build (PV11-2)"),
            other => out.push(other),
        }
    }
    Ok(())
}

fn check_arm(table: &Table, arm: &Arm) -> Res<CheckedArm> {
    if !id_ok(&arm.id) {
        return refuse(codes::SPEC_INVALID, "an arm id must be 1-32 of a-z 0-9 -");
    }
    let mut flat = Vec::new();
    flatten(&arm.edits, &mut flat)?;
    let mut out = CheckedArm { id: arm.id.clone(), ini: Vec::new(), env: Vec::new(), overhead: None };
    for e in flat {
        match e {
            Edit::OptiscalerIni { section, key, value } | Edit::LarpSettingsIni { section, key, value } => {
                let file = if matches!(e, Edit::OptiscalerIni { .. }) { table::OPTISCALER } else { table::SETTINGS };
                let ent = table::check_ini(table, file, section, key, value)?;
                let edit = IniEdit { file, section: ent.section, key: ent.key, value: value.clone() };
                match out.ini.iter().find(|x| x.file == file && x.section == ent.section && x.key == ent.key) {
                    Some(x) if x.value != edit.value => return refuse(codes::PRESET_CONFLICT, format!("two values for [{}] {}", ent.section, ent.key)),
                    Some(_) => {}
                    None => out.ini.push(edit),
                }
            }
            Edit::Env { name, value } => {
                table::check_env(table, name, value)?;
                match out.env.iter().find(|(n, _)| n == name) {
                    Some((_, v)) if v != value => return refuse(codes::PRESET_CONFLICT, format!("two values for {name}")),
                    Some(_) => {}
                    None => out.env.push((name.clone(), value.clone())),
                }
            }
            Edit::OverheadArm { value } => {
                if out.overhead.is_some() {
                    return refuse(codes::OVERHEAD_SPEC_INVALID, "an arm has more than one overhead_arm edit");
                }
                out.overhead = Some(*value);
            }
            Edit::Preset { .. } | Edit::GamePreset { .. } => unreachable!("flattened"),
        }
    }
    // An env name and a settings key that set the same knob (SECV11-11).
    for e in &out.ini {
        if let Some(sfx) = table.find(e.file, e.section, e.key).and_then(|t| t.override_suffix) {
            if out.env.iter().any(|(n, _)| *n == table::full(sfx)) {
                return refuse(codes::PRESET_CONFLICT, format!("[{}] {} and its env override in one arm", e.section, e.key));
            }
        }
    }
    out.ini.sort_by(|a, b| (a.file, a.section, a.key).cmp(&(b.file, b.section, b.key)));
    out.env.sort();
    Ok(out)
}

/// Parse and check a spec against `table`. Pure: reads nothing else.
pub fn check(bytes: &[u8], table: &Table) -> Res<Checked> {
    if bytes.len() > MAX_BYTES {
        return refuse(codes::SPEC_INVALID, "the spec is larger than 64 KiB");
    }
    let bad = |e: serde_json::Error| Refusal::new(codes::SPEC_INVALID, format!("the spec does not parse as mbench-sweep/1 (line {})", e.line()));
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(bad)?;
    check_kinds(&v)?;
    let spec: Spec = serde_json::from_value(v).map_err(|_| Refusal::new(codes::SPEC_INVALID, "the spec does not match mbench-sweep/1 (unknown or missing field)"))?;
    if !mbench_core::schema::is(&spec.schema, SCHEMA) {
        return refuse(codes::SPEC_INVALID, "schema must be mbench-sweep/1");
    }
    if spec.variants.is_empty() || spec.variants.len() > 8 {
        return refuse(codes::SPEC_INVALID, "1 to 8 variants");
    }
    let rng = |v: u32, lo: u32, hi: u32, what: &str| if (lo..=hi).contains(&v) { Ok(()) } else { refuse(codes::SPEC_INVALID, format!("{what} must be {lo}..={hi}")) };
    rng(spec.repeats, 1, 20, "repeats")?;
    rng(spec.window_minutes, 1, 120, "window_minutes")?;
    rng(spec.budget.launches, 1, 1000, "budget.launches")?;
    rng(spec.budget.wall_minutes, 1, 2880, "budget.wall_minutes")?;
    rng(spec.stop.variant_consecutive_failures, 1, 2, "stop.variant_consecutive_failures")?;
    rng(spec.stop.total_failures, 1, 3, "stop.total_failures")?;
    rng(spec.timeouts.launch_minutes, 1, 600, "timeouts.launch_minutes")?;
    rng(spec.timeouts.world_minutes, 1, 120, "timeouts.world_minutes")?;
    if spec.stop.disk_free_floor_mb < 1024 {
        return refuse(codes::SPEC_INVALID, "stop.disk_free_floor_mb must be at least 1024");
    }
    // V1-2a O1: `overhead` is present if and only if some arm (at any depth)
    // has an `overhead_arm` edit; O5: the frame-cap domain of an overhead spec.
    let any_ov_edit = std::iter::once(&spec.baseline).chain(spec.variants.iter()).any(|a| has_overhead_edit(&a.edits));
    if spec.overhead.is_some() != any_ov_edit {
        return refuse(codes::OVERHEAD_SPEC_INVALID, "O1: `overhead` must be present exactly when an arm has an overhead_arm edit");
    }
    if spec.overhead.is_some() {
        if !OVERHEAD_FRAME_CAPS.contains(&spec.frame_cap) {
            return refuse(codes::FRAME_CAP_UNSUPPORTED, "an overhead spec's frame_cap must be 60, 120 or 240");
        }
    } else if spec.frame_cap != 60 {
        return refuse(codes::FRAME_CAP_UNSUPPORTED, "frame_cap must be 60 (no cap above 60 is proven on this test copy; PV11-2 F7)");
    }
    // V1-1F.1: `presentmon` is sweep-level, so on or off identically in
    // every arm (Z8); a capture needs a window of at least two minutes.
    if spec.presentmon && spec.window_minutes < 2 {
        return refuse(codes::SPEC_INVALID, "presentmon needs window_minutes >= 2");
    }
    let mut arms = vec![check_arm(table, &spec.baseline)?];
    for a in &spec.variants {
        arms.push(check_arm(table, a)?);
    }
    for (i, a) in arms.iter().enumerate() {
        if arms[..i].iter().any(|b| b.id == a.id) {
            return refuse(codes::SPEC_INVALID, "arm ids must be unique");
        }
    }
    // SECV11-5: a settings key whose env override is set by the tool's base
    // env or by the spec's own env is refused.
    let spec_env: Vec<&String> = arms.iter().flat_map(|a| a.env.iter().map(|(n, _)| n)).collect();
    for a in &arms {
        for e in &a.ini {
            if let Some(sfx) = table.find(e.file, e.section, e.key).and_then(|t| t.override_suffix) {
                let name = table::full(sfx);
                if table::BASE_ENV_SUFFIXES.contains(&sfx) || spec_env.iter().any(|n| **n == name) {
                    return refuse(codes::SETTING_OVERRIDDEN, format!("[{}] {} is overridden by {name}", e.section, e.key));
                }
            }
        }
    }
    if let Some(ov) = spec.overhead {
        check_overhead(&spec, ov, &arms)?;
    }
    Ok(Checked { sha256: crate::sha256(bytes), spec, arms })
}

/// An `overhead_arm` edit anywhere in `edits` (presets included).
fn has_overhead_edit(edits: &[Edit]) -> bool {
    edits.iter().any(|e| match e {
        Edit::OverheadArm { .. } => true,
        Edit::Preset { edits, .. } => has_overhead_edit(edits),
        _ => false,
    })
}

/// V1-2a rules O2-O4, O6 and O8 of an overhead spec (O1 and O5 run before
/// the arms are checked). Pure; every refusal is `OVERHEAD_SPEC_INVALID`.
fn check_overhead(spec: &Spec, ov: Overhead, arms: &[CheckedArm]) -> Res<()> {
    let bad = |what: &str| refuse(codes::OVERHEAD_SPEC_INVALID, what.to_string());
    // O2 (V1-2b): one variant; baseline plain, variant hooked_dormant or
    // host_idle; one top-level overhead_arm edit per arm (more than one, or
    // one inside a preset, was refused while the arms were checked).
    if arms.len() != 2 {
        return bad("O2: an overhead spec has exactly one variant");
    }
    if arms[0].overhead != Some(OverheadArm::Plain) || !matches!(arms[1].overhead, Some(OverheadArm::HookedDormant | OverheadArm::HostIdle)) {
        return bad("O2: the baseline is overhead_arm plain and the variant overhead_arm hooked_dormant or host_idle");
    }
    // O3: no env and no OptiScaler.ini edit (presets included); the two
    // arms' checked ini lists are equal.
    if arms.iter().any(|a| !a.env.is_empty() || a.ini.iter().any(|e| e.file == table::OPTISCALER)) {
        return bad("O3: an overhead spec has no env and no optiscaler_ini edit");
    }
    if arms[0].ini != arms[1].ini {
        return bad("O3: the two arms' settings edits must be equal");
    }
    // O4.
    if spec.repeats < ov.grade.min_launches() {
        return bad("O4: repeats must be at least 4 (smoke) or 8 (certificate)");
    }
    // O6.
    if spec.window_minutes < 2 {
        return bad("O6: an overhead spec needs window_minutes >= 2");
    }
    // O8 (SECV12a-r2-2): room for the hooked arm's tool overhead before the
    // runner's timeout kills the tool (and its `finally`).
    if u64::from(spec.timeouts.launch_minutes) < u64::from(spec.timeouts.world_minutes) + u64::from(spec.window_minutes) + u64::from(OVERHEAD_LAUNCH_SLACK_MINUTES) {
        return bad("O8: timeouts.launch_minutes must be at least world_minutes + window_minutes + 15");
    }
    Ok(())
}
