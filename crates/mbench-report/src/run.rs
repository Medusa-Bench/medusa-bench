// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench-run/1` (v0 subset of design-synthesis §10): typed fields only,
//! `deny_unknown_fields` everywhere, no `flatten`, no `untagged`. The same
//! types are used to write `run.json` and to read an imported one, so an
//! import is re-validated by its newtypes plus [`RunDoc::validate`] (SEC-F7).
//! Optional values are omitted when absent, so `run.json` never holds `null`.
//!
//! V1-7a: [`RunDoc`] is now the internal run body and the `mbench-run/1`
//! reader only. New runs are written as [`RunDoc2`] (`mbench-run/2`), which
//! adds the V1-7 header blocks (`mbench_core::run2`). A v1 document becomes
//! a v2 one only through [`RunDoc2::from_legacy_v1`] (SECV17-1): origin
//! `legacy-v1`, profile state `legacy_unverified`, every unrecorded block the
//! explicit `absent` value.

use crate::runinput::MAX_WINDOWS_PER_LAUNCH;
use crate::setup_in::GameExe;
use mbench_core::run2::{AbsentOnly, Attestation, EvidenceRef, Gpu, Hook, HookBackendV2, HwDetail, LaunchMode, Launcher, Lineage, Opt, Origin, ProfileState, Runtime, Vendor};
use mbench_core::{SafeBranch, SafeDate, SafeDriver, SafeHex, SafeImportModel, SafeKey, SafeProfileId, SafeSchema, SafeToken, SafeVersion, Sha256Hex, RUN2_SCHEMA, RUN_SCHEMA};
use mbench_stats::{ladder, Claim, Code, Finite, Reason, Verdict, MAX_COVERAGE};
use serde::{Deserialize, Serialize};

pub const MAX_SCENES: usize = 64;
pub const MAX_LAUNCHES: usize = 256;
pub const MAX_RFPS: f64 = 10_000.0;
pub const MIN_PCT: f64 = -100.0;
pub const MAX_PCT: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Arm {
    A,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Warmup,
    Measured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FgConf {
    Off,
    On,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneClass {
    Controlled,
    Traversal,
}

impl SceneClass {
    /// CERTIFIED needs at least this many measured launches per arm.
    pub fn min_launches(self) -> usize {
        match self {
            SceneClass::Controlled => 4,
            SceneClass::Traversal => 8,
        }
    }
}

/// Scene id `^[a-z0-9-]{1,32}$`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct SceneId(String);

impl SceneId {
    pub fn new(s: &str) -> Option<SceneId> {
        let ok = (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        ok.then(|| SceneId(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SceneId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        SceneId::new(&s).ok_or_else(|| serde::de::Error::custom("scene id must match ^[a-z0-9-]{1,32}$"))
    }
}

/// The scene window rule, stated in every run (PV3-S3-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneWindows {
    #[serde(rename = "in-world windows outside reported scene breaks")]
    InWorldOutsideBreaks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatsDef {
    #[serde(rename = "lbench-stats/1", alias = "mbench-stats/1")]
    V1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Basis {
    #[serde(rename = "R-WIN")]
    RWin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[serde(rename = "larp-meter")]
    LarpMeter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntervalLabel {
    #[serde(rename = "provisional")]
    Provisional,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatsDefinitions {
    pub def: StatsDef,
    pub basis: Basis,
    pub source: Source,
    /// Every interval is provisional (no per-machine A/A).
    pub intervals: IntervalLabel,
    pub scene_windows: SceneWindows,
    /// Draws per frame at or above which a window is in the world (Q1).
    pub in_world_draws: u32,
}

/// The internal tier (V1-0 scope 6). No code path emits T1 before V1-4/V1-5.
/// V1-7a: ordered and hashable so it can be part of the comparability key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    T0,
    T1,
    T1Partial,
}

/// The `mbench-run/1` wire tier (SECV1-0-4): `T0` is its only variant, so a
/// document with any other tier fails the typed parse (`IMPORT_JSON`, exit 3)
/// exactly as before V1-0. It converts into the internal [`Tier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunTier {
    T0,
}

impl From<RunTier> for Tier {
    fn from(t: RunTier) -> Tier {
        match t {
            RunTier::T0 => Tier::T0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub version: SafeVersion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<SafeHex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineGpu {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<SafeImportModel>,
    pub vendor_id: u16,
    pub dedicated_vram_mb: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub umd_driver_version: Option<SafeVersion>,
}

/// Hardware, copied from detect's shareable part. Model strings use the
/// import kind (no `@`): see [`import_model`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<MachineGpu>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<SafeImportModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_build: Option<SafeVersion>,
}

/// A detect model string (which may hold `@`, up to 96 chars) in the import
/// kind: `@` becomes `at`; `None` when the result still does not validate.
pub fn import_model(s: &str) -> Option<SafeImportModel> {
    SafeImportModel::new(&s.replace('@', "at"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupPackage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SafeVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<SafeToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<SafeBranch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<SafeHex>,
    /// The runtime exe hash. Wire key unchanged until V1-7.
    #[serde(default, rename = "larp_exe_sha256", skip_serializing_if = "Option::is_none")]
    pub exe_sha256: Option<SafeHex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupGame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SafeVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<GameExe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_sha256_prefix: Option<SafeHex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupIni {
    pub section: SafeKey,
    pub key: SafeKey,
    pub value: SafeToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupOpti {
    pub present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SafeVersion>,
    pub ini_present: bool,
    pub ini: Vec<SetupIni>,
}

/// The setup as run (detect's shareable part, as read by `SetupIn`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupEffective {
    pub package: SetupPackage,
    pub game: SetupGame,
    pub optiscaler: SetupOpti,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_frame_rate: Option<SafeToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_frame_rate: Option<u32>,
    /// Distinct detect flag codes, sorted.
    pub flags: Vec<SafeKey>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmInfo {
    pub arm: Arm,
    pub measured: u32,
    pub warmup: u32,
    pub fg_configured: FgConf,
    pub presentmon: bool,
    /// Mean PresentMon displayed fps over the arm's measured launches (whole capture).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displayed_fps: Option<Finite>,
    /// Mean PresentMon rendered (application) fps over the same captures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pm_rendered_fps: Option<Finite>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOut {
    pub id: SafeToken,
    pub arm: Arm,
    pub block: u32,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<SafeDate>,
    pub gates: Vec<Reason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRange {
    pub t_start_ms: i64,
    pub t_end_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerLaunch {
    pub launch: SafeToken,
    pub arm: Arm,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rfps: Option<Finite>,
    pub coverage: Finite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_window_fps: Option<Finite>,
    pub windows: u32,
    pub excluded_in_break: u32,
}

/// One arm's rendered-fps statistic over one scene (the plan's `rfps{...}`,
/// one per arm so A/B runs are unambiguous).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmRfps {
    pub arm: Arm,
    pub gm: Finite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci95: Option<[Finite; 2]>,
    pub n: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub df: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cv_pct: Option<Finite>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Displayed {
    /// v0 has no PresentMon (S5): displayed fps is not measured.
    NotMeasured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FgMeasured {
    Unmeasured,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArmFg {
    pub arm: Arm,
    pub configured: FgConf,
    pub measured: FgMeasured,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SceneVram {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_budget_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_used_mb: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneOut {
    pub sid: SceneId,
    pub class: SceneClass,
    /// Absent for the default scene `whole` (first to last in-world window).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<SceneRange>,
    pub per_launch: Vec<PerLaunch>,
    pub rfps: Vec<ArmRfps>,
    pub displayed: Displayed,
    pub fg: Vec<ArmFg>,
    pub vram: SceneVram,
    /// In-world windows left out because they are in a reported scene break.
    pub excluded_in_break: u32,
    pub gates: Vec<Reason>,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonOut {
    pub scene: SceneId,
    pub a: Arm,
    pub b: Arm,
    pub n: u32,
    pub blocks: u32,
    pub df: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_pct: Option<Finite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci95_pct: Option<[Finite; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mde_pct: Option<Finite>,
    pub claim: Claim,
}

/// Fixed limitation codes; the HTML maps each to fixed text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Limitation {
    /// Rendered fps comes from larp's ~5 s meter windows (Tier 0), not per frame.
    MeterWindowsOnly,
    /// Displayed fps is not measured until PresentMon (S5).
    DisplayedNotMeasured,
    /// Every interval is provisional: no per-machine A/A run yet.
    IntervalsProvisional,
    /// report-0.1 export: not available until per-frame data (S5).
    #[serde(rename = "REPORT_0_1_UNAVAILABLE")]
    Report01Unavailable,
    /// No file hashes were checked in this run.
    FilesNotChecked,
    /// No `mbench detect` output was given: setup unknown.
    SetupNotGiven,
    /// The share code would exceed 4096 characters; none was made.
    ShareTooLarge,
    /// Displayed fps is PresentMon's whole-capture mean, not per scene.
    DisplayedWholeCapture,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesUnchanged {
    pub n: u32,
    pub of: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDoc {
    pub schema: SafeSchema,
    pub stats_definitions: StatsDefinitions,
    pub tool: Tool,
    pub tier: RunTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Machine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_effective: Option<SetupEffective>,
    pub arms: Vec<ArmInfo>,
    pub launches: Vec<LaunchOut>,
    pub scenes: Vec<SceneOut>,
    pub comparisons: Vec<ComparisonOut>,
    pub limitations: Vec<Limitation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_verified_unchanged: Option<FilesUnchanged>,
    pub verdict: Verdict,
    pub reasons: Vec<Reason>,
}

/// Why an imported (or produced) run document is not acceptable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

fn check(ok: bool, what: &'static str) -> Result<(), Invalid> {
    if ok {
        Ok(())
    } else {
        Err(Invalid(what))
    }
}

/// SEC-F7 fps range (0, 10000].
pub fn fps_ok(v: Finite) -> bool {
    v.get() > 0.0 && v.get() <= MAX_RFPS
}

/// SEC-F7 percentage range [−100, 10000].
pub fn pct_ok(v: Finite) -> bool {
    (MIN_PCT..=MAX_PCT).contains(&v.get())
}

/// Reasons must be sorted, unique and each severity allowed for its code;
/// the verdict must equal the ladder recomputed from them.
pub fn check_reasons(reasons: &[Reason], verdict: Verdict) -> Result<(), Invalid> {
    check(reasons.iter().all(Reason::is_consistent), "reason severity")?;
    check(reasons.windows(2).all(|p| p[0] < p[1]), "reasons order")?;
    check(ladder(reasons) == verdict, "verdict differs from the ladder")
}

impl RunDoc {
    /// SEC-F7 semantic validation (on top of the typed parse).
    pub fn validate(&self) -> Result<(), Invalid> {
        check(mbench_core::schema::is(self.schema.as_str(), RUN_SCHEMA), "schema")?;
        check(self.scenes.len() <= MAX_SCENES, "too many scenes")?;
        check(self.launches.len() <= MAX_LAUNCHES && !self.launches.is_empty(), "launch count")?;
        check(self.arms.len() <= 2, "arms")?;
        for a in &self.arms {
            check(a.displayed_fps.is_none_or(fps_ok) && a.pm_rendered_fps.is_none_or(fps_ok), "arm fps range")?;
        }
        check_reasons(&self.reasons, self.verdict)?;
        for l in &self.launches {
            check(l.gates.iter().all(Reason::is_consistent), "launch gate severity")?;
        }
        for s in &self.scenes {
            check(s.per_launch.len() <= MAX_LAUNCHES, "per-launch count")?;
            check_reasons(&s.gates, s.verdict)?;
            if let Some(r) = &s.range {
                check(r.t_end_ms > r.t_start_ms, "scene range")?;
            }
            for p in &s.per_launch {
                check(p.rfps.is_none_or(fps_ok), "rfps range")?;
                check(p.median_window_fps.is_none_or(fps_ok), "median range")?;
                // Above MAX_COVERAGE the windows overlap in time, which evaluate
                // always reports as WINDOWS_OVERLAP (H) on the scene.
                let cov = p.coverage.get();
                let overlap = s.gates.iter().any(|g| g.code == Code::WindowsOverlap);
                check(cov >= 0.0 && (cov <= MAX_COVERAGE || (overlap && cov <= MAX_WINDOWS_PER_LAUNCH as f64)), "coverage range")?;
            }
            for r in &s.rfps {
                check(fps_ok(r.gm), "gm range")?;
                check((1..=MAX_LAUNCHES as u32).contains(&r.n), "n range")?;
                check(r.df.is_none_or(|d| d + 1 == r.n), "df inconsistent with n")?;
                check(r.cv_pct.is_none_or(|c| (0.0..=MAX_PCT).contains(&c.get())), "cv range")?;
                if let Some([lo, hi]) = r.ci95 {
                    check(fps_ok(lo) && fps_ok(hi) && lo.get() <= r.gm.get() && r.gm.get() <= hi.get(), "ci95 order")?;
                    check(r.n >= 2 && r.df.is_some(), "ci95 needs n >= 2")?;
                }
            }
        }
        for c in &self.comparisons {
            check(self.scenes.iter().any(|s| s.sid == c.scene), "comparison scene")?;
            // A degenerate design (one launch, or arm confounded with block) is a
            // valid document: it carries DESIGN_SINGULAR or DF_TOO_SMALL and no numbers.
            check((1..=MAX_LAUNCHES as u32).contains(&c.n) && c.blocks >= 1 && c.blocks <= c.n, "comparison n/blocks")?;
            check(c.df == i64::from(c.n) - i64::from(c.blocks) - 1, "df inconsistent with n and blocks")?;
            check(c.effect_pct.is_none() || c.df >= 0, "effect without a solvable design")?;
            check(c.effect_pct.is_none_or(pct_ok) && c.mde_pct.is_none_or(|m| pct_ok(m) && m.get() >= 0.0), "percent range")?;
            if let Some([lo, hi]) = c.ci95_pct {
                let e = c.effect_pct.ok_or(Invalid("ci95 without effect"))?;
                check(pct_ok(lo) && pct_ok(hi) && lo.get() <= e.get() && e.get() <= hi.get(), "ci95_pct order")?;
                check(c.df >= 1, "ci95 with df < 1")?;
            }
            if matches!(c.claim, Claim::BFaster | Claim::BSlower) {
                check(c.ci95_pct.is_some() && c.mde_pct.is_some(), "claim without CI")?;
            }
            // Any claim other than NOT_COMPARED rests on all three numbers (evaluate.rs).
            check(c.claim == Claim::NotCompared || (c.effect_pct.is_some() && c.ci95_pct.is_some() && c.mde_pct.is_some()), "claim without numbers")?;
        }
        if let Some(f) = &self.files_verified_unchanged {
            check(f.n <= f.of, "files n > of")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- V1-7a: mbench-run/2

/// Coarse GB buckets (SECV17-10, R13 §3.1-3), shared by the LB2 share code
/// and the submission bundle: a size is rounded to whole GB, then reported as
/// the largest bucket edge at or below it.
pub const GB_BUCKETS: [u32; 22] = [0, 2, 4, 6, 8, 12, 16, 20, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048];

/// MB → whole GB (nearest), saturating.
pub fn fine_gb(mb: u64) -> u32 {
    u32::try_from(mb.saturating_add(512) / 1024).unwrap_or(u32::MAX)
}

/// MB → the coarse bucket edge in GB.
pub fn coarse_gb(mb: u64) -> u32 {
    let g = fine_gb(mb);
    GB_BUCKETS.iter().copied().filter(|&b| b <= g).max().unwrap_or(0)
}

/// The v2 `setup_effective.package`: the v1 block without `larp_exe_sha256`
/// (the exe hash moved to `runtime.exe_sha256`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupPackage2 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SafeVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<SafeToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<SafeBranch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<SafeHex>,
}

/// The v2 `setup_effective` (the v1 block with [`SetupPackage2`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SetupEffective2 {
    pub package: SetupPackage2,
    pub game: SetupGame,
    pub optiscaler: SetupOpti,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_frame_rate: Option<SafeToken>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_frame_rate: Option<u32>,
    pub flags: Vec<SafeKey>,
}

/// A v2 scene: the v1 scene plus the pack's per-scene labels (V1-7b; always
/// `absent` in V1-7a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneOut2 {
    pub sid: SceneId,
    pub class: SceneClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<SceneRange>,
    pub per_launch: Vec<PerLaunch>,
    pub rfps: Vec<ArmRfps>,
    pub displayed: Displayed,
    pub fg: Vec<ArmFg>,
    pub vram: SceneVram,
    pub excluded_in_break: u32,
    pub gates: Vec<Reason>,
    pub verdict: Verdict,
    pub pack_class: AbsentOnly,
    pub report_class: AbsentOnly,
}

impl SceneOut2 {
    fn from_v1(s: SceneOut) -> SceneOut2 {
        SceneOut2 {
            sid: s.sid,
            class: s.class,
            range: s.range,
            per_launch: s.per_launch,
            rfps: s.rfps,
            displayed: s.displayed,
            fg: s.fg,
            vram: s.vram,
            excluded_in_break: s.excluded_in_break,
            gates: s.gates,
            verdict: s.verdict,
            pack_class: AbsentOnly::Absent,
            report_class: AbsentOnly::Absent,
        }
    }
    fn to_v1(&self) -> SceneOut {
        SceneOut {
            sid: self.sid.clone(),
            class: self.class,
            range: self.range.clone(),
            per_launch: self.per_launch.clone(),
            rfps: self.rfps.clone(),
            displayed: self.displayed,
            fg: self.fg.clone(),
            vram: self.vram.clone(),
            excluded_in_break: self.excluded_in_break,
            gates: self.gates.clone(),
            verdict: self.verdict,
        }
    }
}

/// `mbench-run/2` (V1-7a). Field order is the wire order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDoc2 {
    pub schema: SafeSchema,
    pub origin: Origin,
    pub attestation: Attestation,
    pub stats_definitions: StatsDefinitions,
    pub tool: Tool,
    /// The wire tier; `T0` only in V1-7a.
    pub tier: RunTier,
    pub runtime: Runtime,
    pub launcher: Opt<Launcher>,
    pub hook: Opt<Hook>,
    pub pack: AbsentOnly,
    pub gpu: Gpu,
    pub overhead: AbsentOnly,
    pub evidence_ref: Opt<EvidenceRef>,
    pub hardware_detail: HwDetail,
    pub machine: Opt<Machine>,
    pub setup_effective: Opt<SetupEffective2>,
    pub arms: Vec<ArmInfo>,
    pub launches: Vec<LaunchOut>,
    pub scenes: Vec<SceneOut2>,
    pub comparisons: Vec<ComparisonOut>,
    pub limitations: Vec<Limitation>,
    pub files_verified_unchanged: Opt<FilesUnchanged>,
    pub verdict: Verdict,
    pub reasons: Vec<Reason>,
}

/// A `larp_exe_sha256` value as a full hash (anything shorter is dropped).
fn full_hash(h: Option<&SafeHex>) -> Option<Sha256Hex> {
    h.and_then(|h| Sha256Hex::new(h.as_str()))
}

/// The GPU labels the merged detect/setup data record (V1-7a): the adapter
/// vendor, the driver and the `SPOOFED_VENDOR` flag. `seen_vendor`, FG and
/// the latency path are not recorded by any V1-7a source.
fn gpu_labels(m: Option<&Machine>, flags: Option<&[SafeKey]>) -> Gpu {
    let g = m.and_then(|m| m.gpu.as_ref());
    Gpu {
        real_vendor: Opt::from_option(g.map(|g| Vendor::from_pci(g.vendor_id))),
        seen_vendor: Opt::Absent,
        spoofed: Opt::from_option(flags.map(|f| f.iter().any(|k| k.as_str() == "SPOOFED_VENDOR"))),
        driver: Opt::from_option(g.and_then(|g| g.umd_driver_version.as_ref()).and_then(|v| SafeDriver::new(v.as_str()))),
        fg: AbsentOnly::Absent,
        latency_path: AbsentOnly::Absent,
    }
}

fn setup2(s: SetupEffective) -> SetupEffective2 {
    SetupEffective2 {
        package: SetupPackage2 { version: s.package.version, channel: s.package.channel, branch: s.package.branch, commit: s.package.commit },
        game: s.game,
        optiscaler: s.optiscaler,
        options_frame_rate: s.options_frame_rate,
        log_frame_rate: s.log_frame_rate,
        flags: s.flags,
    }
}

impl RunDoc2 {
    fn assemble(body: RunDoc, origin: Origin, runtime: Runtime, launcher: Opt<Launcher>, hook: Opt<Hook>, evidence_ref: Opt<EvidenceRef>) -> RunDoc2 {
        let gpu = gpu_labels(body.machine.as_ref(), body.setup_effective.as_ref().map(|s| s.flags.as_slice()));
        RunDoc2 {
            schema: SafeSchema::new(RUN2_SCHEMA).expect("schema id"),
            origin,
            attestation: Attestation::SelfReportedUnverified,
            stats_definitions: body.stats_definitions,
            tool: body.tool,
            tier: body.tier,
            runtime,
            launcher,
            hook,
            pack: AbsentOnly::Absent,
            gpu,
            overhead: AbsentOnly::Absent,
            evidence_ref,
            hardware_detail: HwDetail::Exact,
            machine: Opt::from_option(body.machine),
            setup_effective: Opt::from_option(body.setup_effective.map(setup2)),
            arms: body.arms,
            launches: body.launches,
            scenes: body.scenes.into_iter().map(SceneOut2::from_v1).collect(),
            comparisons: body.comparisons,
            limitations: body.limitations,
            files_verified_unchanged: Opt::from_option(body.files_verified_unchanged),
            verdict: body.verdict,
            reasons: body.reasons,
        }
    }

    /// A new local run: the evaluated body plus the runtime block from the
    /// compiled-in profile and the exe hash detect recorded, launch mode
    /// `lab`, no hook, and the evidence file's hash.
    pub fn local(body: RunDoc, evidence_file_sha256: Option<Sha256Hex>) -> RunDoc2 {
        let p = mbench_runtime::larp();
        let pkg = body.setup_effective.as_ref().map(|s| &s.package);
        let exe = full_hash(pkg.and_then(|p| p.exe_sha256.as_ref()));
        let profile_state = match &exe {
            None => ProfileState::NoExeHash,
            Some(h) if p.exe_sha256_known.iter().any(|k| k.as_str() == h.as_str()) => ProfileState::KnownHash,
            Some(_) => ProfileState::UnknownHash,
        };
        let runtime = Runtime {
            id: SafeProfileId::new(p.id.as_str()).expect("the profile id is a valid SafeProfileId"),
            lineage: Opt::from_option(Lineage::from_label(p.lineage.as_str())),
            version: Opt::from_option(pkg.and_then(|p| p.version.clone())),
            exe_sha256: Opt::from_option(exe),
            profile_id: Opt::Present(SafeProfileId::new(p.id.as_str()).expect("the profile id is a valid SafeProfileId")),
            profile_version: Opt::Present(p.profile_version.value),
            profile_state,
        };
        let launcher = Opt::Present(Launcher { mode: LaunchMode::Lab, env_variant_hash: AbsentOnly::Absent });
        let hook = Opt::Present(Hook { backend: HookBackendV2::NoHook });
        let ev = Opt::from_option(evidence_file_sha256.map(|h| EvidenceRef { file_sha256: h, nonce_chain_digest: AbsentOnly::Absent }));
        RunDoc2::assemble(body, Origin::Local, runtime, launcher, hook, ev)
    }

    /// SECV17-1: the v1 reader. Labels the document `legacy-v1` /
    /// `legacy_unverified` and fills nothing in: profile id and version,
    /// launcher, hook, overhead, evidence and the GPU FG/latency labels are
    /// `absent`; the exe hash is kept only when it is a full SHA-256. The
    /// runtime id is the only lineage a v1 document can have.
    pub fn from_legacy_v1(v1: RunDoc) -> RunDoc2 {
        let p = mbench_runtime::larp();
        let exe = full_hash(v1.setup_effective.as_ref().and_then(|s| s.package.exe_sha256.as_ref()));
        let runtime = Runtime {
            id: SafeProfileId::new(p.id.as_str()).expect("the profile id is a valid SafeProfileId"),
            lineage: Opt::Absent,
            version: Opt::Absent,
            exe_sha256: Opt::from_option(exe),
            profile_id: Opt::Absent,
            profile_version: Opt::Absent,
            profile_state: ProfileState::LegacyUnverified,
        };
        RunDoc2::assemble(v1, Origin::LegacyV1, runtime, Opt::Absent, Opt::Absent, Opt::Absent)
    }

    /// The v1-shaped body (schema `mbench-run/1`, no exe hash in the setup)
    /// that the shared validation, the views and the share code are built from.
    pub fn body(&self) -> RunDoc {
        RunDoc {
            schema: SafeSchema::new(RUN_SCHEMA).expect("schema id"),
            stats_definitions: self.stats_definitions.clone(),
            tool: self.tool.clone(),
            tier: self.tier,
            machine: self.machine.as_option().cloned(),
            setup_effective: self.setup_effective.as_option().map(|s| SetupEffective {
                package: SetupPackage { version: s.package.version.clone(), channel: s.package.channel.clone(), branch: s.package.branch.clone(), commit: s.package.commit.clone(), exe_sha256: None },
                game: s.game.clone(),
                optiscaler: s.optiscaler.clone(),
                options_frame_rate: s.options_frame_rate.clone(),
                log_frame_rate: s.log_frame_rate,
                flags: s.flags.clone(),
            }),
            arms: self.arms.clone(),
            launches: self.launches.clone(),
            scenes: self.scenes.iter().map(SceneOut2::to_v1).collect(),
            comparisons: self.comparisons.clone(),
            limitations: self.limitations.clone(),
            files_verified_unchanged: self.files_verified_unchanged.as_option().cloned(),
            verdict: self.verdict,
            reasons: self.reasons.clone(),
        }
    }

    /// The internal tier (V1-7a wire tier is `T0` only).
    pub fn internal_tier(&self) -> Tier {
        Tier::from(self.tier)
    }

    /// SEC-F7 for v2: everything [`RunDoc::validate`] checks on the body, plus
    /// unique scene ids, and the header's internal consistency (a legacy
    /// document carries exactly the legacy shape, a local one the local shape).
    pub fn validate(&self) -> Result<(), Invalid> {
        check(mbench_core::schema::is(self.schema.as_str(), RUN2_SCHEMA), "schema")?;
        self.body().validate()?;
        let mut sids: Vec<&str> = self.scenes.iter().map(|s| s.sid.as_str()).collect();
        sids.sort_unstable();
        check(sids.windows(2).all(|p| p[0] != p[1]), "duplicate scene id")?;
        let rt = &self.runtime;
        match self.origin {
            Origin::LegacyV1 => {
                check(rt.profile_state == ProfileState::LegacyUnverified, "legacy profile state")?;
                check(!rt.profile_id.is_present() && !rt.profile_version.is_present() && !rt.lineage.is_present() && !rt.version.is_present(), "legacy runtime fields")?;
                check(!self.launcher.is_present() && !self.hook.is_present() && !self.evidence_ref.is_present(), "legacy blocks")?;
            }
            Origin::Local => {
                check(rt.profile_state != ProfileState::LegacyUnverified, "local profile state")?;
                check(rt.profile_id.is_present() && rt.profile_version.is_present(), "local profile id")?;
                check((rt.profile_state == ProfileState::NoExeHash) == !rt.exe_sha256.is_present(), "exe hash and profile state")?;
                check(self.launcher.is_present() && self.hook.is_present(), "local blocks")?;
            }
        }
        // Hardware sizes match the stated rounding.
        let sizes: Vec<u64> = [self.machine.as_option().and_then(|m| m.ram_mb), self.machine.as_option().and_then(|m| m.gpu.as_ref()).map(|g| g.dedicated_vram_mb)].into_iter().flatten().collect();
        match self.hardware_detail {
            HwDetail::Exact => {}
            HwDetail::FineGb => check(sizes.iter().all(|mb| mb % 1024 == 0), "fine hardware sizes")?,
            HwDetail::CoarseGb => check(sizes.iter().all(|mb| mb % 1024 == 0 && u32::try_from(mb / 1024).is_ok_and(|g| GB_BUCKETS.contains(&g))), "coarse hardware sizes")?,
        }
        Ok(())
    }
}
