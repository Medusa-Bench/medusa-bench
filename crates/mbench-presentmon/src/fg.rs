// SPDX-License-Identifier: GPL-3.0-or-later
//! §8 / R1-2 / R1-3 / SEC5-4 / R5-2 / R6-1 / R6-2: the pure predicate that
//! decides whether a capture summary may clear a launch's `FG_UNMEASURED`.
//!
//! [`fg_evidence`] checks, first match wins:
//! 1. `validity` is `Invalid` → `PM_CAPTURE_INVALID`; no `FrameType` column →
//!    `PM_NO_FRAMETYPE`; any `Unknown` row → `PM_FRAMETYPE_UNKNOWN`;
//!
//! 1b. provenance other than `MbenchCapture { exe_sha256 == PM_SHA256 }` →
//!    `PM_EXTERNAL_CAPTURE` (a user-supplied CSV can never clear it);
//!
//! 1c. (R6-2) the asked launch id is empty, or the summary's `launch_id` is
//!    not exactly that id (another id, or none) → `PM_LAUNCH_MISMATCH`, so
//!    one summary clears at most one launch of a run input;
//! 2. the launch's whole-scene rendered fps is `None`, non-finite or ≤ 0 →
//!    `PM_LAUNCH_FPS_UNAVAILABLE`;
//! 3. `app_fps` is `None` → `PM_CAPTURE_TOO_SHORT`;
//! 4. `|app_fps − launch| / launch` not ≤ 0.15 → `PM_LAUNCH_MISMATCH`;
//! 5. FG off: generated rows > 0 (or an overflowing count) →
//!    `PM_FG_CONFIG_MISMATCH`, else `Measured`; FG on / unknown (R6-1): fewer
//!    than [`MIN_FG_ROWS`] generated rows (0 included, an overflowing count
//!    too) → `PM_FG_NOT_TYPED`, else `Measured`.
//!
//! Every threshold comparison is written so that a NaN fails. The capture is
//! hash-bound and self-attested, not validated: a run-input author can still
//! forge a consistent summary (SEC5-4 wording).
//!
//! This crate must not depend on `mbench-report` (R1-3), so the FG
//! configuration is its own enum, [`PmFgConf`].

use crate::pin::{hex, PM_SHA256};
use mbench_core::pm::{PmProvenance, PmSummary, PmValidity};
use mbench_core::SafeToken;

/// R1-2 step 4: the largest accepted relative difference.
pub const LAUNCH_TOLERANCE: f64 = 0.15;

/// R6-1 step 5: the fewest generated rows (`PmSummary::n_generated`, any mix
/// of XeFG, AFMF and FSR-FG) that clear an FG-on / unknown launch. An
/// absolute count, not a share of frames (SEC-S5d-4).
pub const MIN_FG_ROWS: u64 = 120;

/// The launch's configured frame generation (mirrors `mbench-report`'s `FgConf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmFgConf {
    Off,
    On,
    Unknown,
}

/// R5-2: the closed set of reasons a capture does not count. Each maps 1:1
/// to an `mbench_stats::Code` variant of the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmFgCode {
    PmCaptureInvalid,
    PmNoFrametype,
    PmFrametypeUnknown,
    PmExternalCapture,
    PmLaunchFpsUnavailable,
    PmCaptureTooShort,
    PmLaunchMismatch,
    PmFgConfigMismatch,
    PmFgNotTyped,
}

impl PmFgCode {
    pub const ALL: [PmFgCode; 9] = [
        PmFgCode::PmCaptureInvalid,
        PmFgCode::PmNoFrametype,
        PmFgCode::PmFrametypeUnknown,
        PmFgCode::PmExternalCapture,
        PmFgCode::PmLaunchFpsUnavailable,
        PmFgCode::PmCaptureTooShort,
        PmFgCode::PmLaunchMismatch,
        PmFgCode::PmFgConfigMismatch,
        PmFgCode::PmFgNotTyped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PmFgCode::PmCaptureInvalid => "PM_CAPTURE_INVALID",
            PmFgCode::PmNoFrametype => "PM_NO_FRAMETYPE",
            PmFgCode::PmFrametypeUnknown => "PM_FRAMETYPE_UNKNOWN",
            PmFgCode::PmExternalCapture => "PM_EXTERNAL_CAPTURE",
            PmFgCode::PmLaunchFpsUnavailable => "PM_LAUNCH_FPS_UNAVAILABLE",
            PmFgCode::PmCaptureTooShort => "PM_CAPTURE_TOO_SHORT",
            PmFgCode::PmLaunchMismatch => "PM_LAUNCH_MISMATCH",
            PmFgCode::PmFgConfigMismatch => "PM_FG_CONFIG_MISMATCH",
            PmFgCode::PmFgNotTyped => "PM_FG_NOT_TYPED",
        }
    }
}

/// The predicate's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FgEvidence {
    /// The capture shows the frame-generation state the launch claims.
    Measured,
    NotMeasured(PmFgCode),
}

/// `x <= max`, false for a NaN on either side.
fn at_most(x: f64, max: f64) -> bool {
    matches!(x.partial_cmp(&max), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal))
}

/// SEC5-4: only a capture by the pinned exe counts.
fn pinned_capture(p: &PmProvenance) -> bool {
    match p {
        PmProvenance::MbenchCapture { exe_sha256 } => exe_sha256.as_str() == hex(&PM_SHA256),
        PmProvenance::External => false,
    }
}

/// V1-1F.1: what a capture shows about frame generation, without a launch
/// fps (the sweep does not assume larp's meter counts rendered frames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmFgObs {
    /// A counting capture: the generated-row count (`PmSummary::n_generated`).
    Generated(u64),
    /// The capture does not count frames for this launch.
    NotCounted(PmFgCode),
}

/// V1-1F.1: [`fg_evidence`]'s steps 1, 1b and 1c (valid, `FrameType`
/// tracked, no `Unknown` row, pinned provenance, non-empty equal launch id),
/// then the generated-row count. An overflowing count is
/// `NotCounted(PmFgNotTyped)`. Pure.
pub fn observed_fg(s: &PmSummary, launch_id: &str) -> PmFgObs {
    use PmFgCode::*;
    use PmFgObs::NotCounted;
    if !matches!(s.validity, PmValidity::Valid) {
        return NotCounted(PmCaptureInvalid);
    }
    if !s.frame_type_tracked {
        return NotCounted(PmNoFrametype);
    }
    if s.n_unknown > 0 {
        return NotCounted(PmFrametypeUnknown);
    }
    if !pinned_capture(&s.provenance) {
        return NotCounted(PmExternalCapture);
    }
    // Step 1c (SEC-S5d-3): an empty id never matches, so a summary bound to
    // `""` cannot clear a launch whose id is `""`.
    if launch_id.is_empty() || s.launch_id.as_ref().map(SafeToken::as_str) != Some(launch_id) {
        return NotCounted(PmLaunchMismatch);
    }
    match s.n_generated() {
        Some(n) => PmFgObs::Generated(n),
        None => NotCounted(PmFgNotTyped),
    }
}

/// R1-2 / SEC5-4 / R6-2: may this capture clear `FG_UNMEASURED` for the
/// run-input launch `launch_id` with FG configuration `fg` and whole-scene
/// rendered fps `launch_rendered_fps`? Pure; see the module docs for the order.
/// Steps 1-1c are [`observed_fg`] (V1-1F.1 refactor, results unchanged).
pub fn fg_evidence(s: &PmSummary, launch_id: &str, fg: PmFgConf, launch_rendered_fps: Option<f64>) -> FgEvidence {
    use FgEvidence::NotMeasured;
    use PmFgCode::*;
    // An overflowing generated count is not a step-1 result: it fails closed
    // at step 5 in both branches, after steps 2-4.
    let generated = match observed_fg(s, launch_id) {
        PmFgObs::Generated(n) => Some(n),
        PmFgObs::NotCounted(PmFgNotTyped) => None,
        PmFgObs::NotCounted(c) => return NotMeasured(c),
    };
    let Some(launch) = launch_rendered_fps.filter(|v| v.is_finite() && *v > 0.0) else {
        return NotMeasured(PmLaunchFpsUnavailable);
    };
    let Some(app) = s.app_fps else {
        return NotMeasured(PmCaptureTooShort);
    };
    if !at_most((app - launch).abs() / launch, LAUNCH_TOLERANCE) {
        return NotMeasured(PmLaunchMismatch);
    }
    match fg {
        PmFgConf::Off if generated == Some(0) => FgEvidence::Measured,
        PmFgConf::Off => NotMeasured(PmFgConfigMismatch),
        PmFgConf::On | PmFgConf::Unknown if generated.is_some_and(|n| n >= MIN_FG_ROWS) => FgEvidence::Measured,
        PmFgConf::On | PmFgConf::Unknown => NotMeasured(PmFgNotTyped),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_core::pm::{PmCode, PmTimeUnit, PMCAPTURE_SCHEMA, PM_VERSION};
    use mbench_core::{SafeHex, SafeSchema, SafeVersion};

    /// The R1-4 golden summary (`app_fps = 30`, 361 XeFG rows), as a pinned capture.
    fn xefg() -> PmSummary {
        PmSummary {
            schema: SafeSchema::new(PMCAPTURE_SCHEMA).unwrap(),
            pm_version: SafeVersion::new(PM_VERSION).unwrap(),
            provenance: PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&hex(&PM_SHA256)).unwrap() },
            time_unit: PmTimeUnit::Qpc,
            frame_type_tracked: true,
            duration_ms: 12000.0,
            n_rows: 721,
            n_unparsed: 0,
            n_other_pid: 0,
            n_other_swapchain: 0,
            n_application: 360,
            n_intel_xefg: 361,
            n_amd_afmf: 0,
            n_amd_fsr_fg: 0,
            n_unknown: 0,
            n_displayed: 720,
            n_dropped: 0,
            n_app_intervals: 360,
            n_disp_intervals: 720,
            app_fps: Some(30.0),
            displayed_fps: Some(60.0),
            csv_sha256: SafeHex::new(&"a".repeat(64)).unwrap(),
            launch_id: Some(SafeToken::new("m1").unwrap()),
            validity: PmValidity::Valid,
            flags: vec![],
        }
    }

    fn fg_off() -> PmSummary {
        let mut s = xefg();
        s.n_application = 721;
        s.n_intel_xefg = 0;
        s
    }

    use FgEvidence::{Measured, NotMeasured};
    use PmFgCode::*;

    #[test]
    fn measured_cases() {
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, Some(30.0)), Measured);
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::Unknown, Some(30.0)), Measured);
        assert_eq!(fg_evidence(&fg_off(), "m1", PmFgConf::Off, Some(30.0)), Measured);
    }

    /// S5-17: FG off capture: `Measured` for an FG-off launch, `PM_FG_NOT_TYPED`
    /// for an FG-on one. An XeFG capture on an FG-off launch: config mismatch.
    #[test]
    fn s5_17_fg_rules() {
        assert_eq!(fg_evidence(&fg_off(), "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmFgNotTyped));
        assert_eq!(fg_evidence(&fg_off(), "m1", PmFgConf::Unknown, Some(30.0)), NotMeasured(PmFgNotTyped));
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::Off, Some(30.0)), NotMeasured(PmFgConfigMismatch));
    }

    /// S5-18: AFMF and FSR-FG rows count as generated; one `Unknown` row →
    /// `NotMeasured`.
    #[test]
    fn s5_18_amd_and_unknown() {
        for (afmf, fsr) in [(361, 0), (0, 361), (200, 161)] {
            let mut s = xefg();
            s.n_intel_xefg = 0;
            s.n_amd_afmf = afmf;
            s.n_amd_fsr_fg = fsr;
            assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), Measured, "{afmf}/{fsr}");
        }
        let mut s = xefg();
        s.n_intel_xefg = 360;
        s.n_unknown = 1;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmFrametypeUnknown));
    }

    /// R1-2 step 1 order: invalid before no-frametype before unknown.
    #[test]
    fn step_1_order() {
        let mut s = xefg();
        s.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
        s.frame_type_tracked = false;
        s.n_unknown = 3;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmCaptureInvalid));
        s.validity = PmValidity::Valid;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmNoFrametype));
        s.frame_type_tracked = true;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmFrametypeUnknown));
        // Step 1 wins over step 2.
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, None), NotMeasured(PmFrametypeUnknown));
    }

    /// SEC5-4 step 1b: `External`, or a hash other than `PM_SHA256`.
    #[test]
    fn sec5_4_external_or_other_hash() {
        let mut s = xefg();
        s.provenance = PmProvenance::External;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmExternalCapture));
        s.provenance = PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&"0".repeat(64)).unwrap() };
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmExternalCapture));
        // 1b comes before step 2.
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, None), NotMeasured(PmExternalCapture));
    }

    /// R1-5: `Some(0)`, `Some(-1)`, `Some(NaN)`, infinity and `None` →
    /// `PM_LAUNCH_FPS_UNAVAILABLE`.
    #[test]
    fn r1_5_launch_fps_unavailable() {
        for v in [Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), None] {
            assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, v), NotMeasured(PmLaunchFpsUnavailable), "{v:?}");
        }
    }

    /// R1-2 step 3: a `Valid` summary without `app_fps` (defensive).
    #[test]
    fn step_3_no_app_fps() {
        let mut s = xefg();
        s.app_fps = None;
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmCaptureTooShort));
        s.app_fps = Some(f64::NAN);
        assert_eq!(fg_evidence(&s, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmLaunchMismatch), "NaN fails closed");
    }

    /// R1-5 boundary pair: the error is relative to the launch value, so the
    /// band is asymmetric: `30/1.15 + ε` passes, `30/0.85 + ε` does not.
    #[test]
    fn r1_5_boundary_pair() {
        let eps = 1e-9;
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, Some(30.0 / 1.15 + eps)), Measured);
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, Some(30.0 / 0.85 + eps)), NotMeasured(PmLaunchMismatch));
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, Some(50.0)), NotMeasured(PmLaunchMismatch));
    }

    /// `xefg()` with `n` generated rows split as given; the rest stays
    /// consistent enough for the predicate (it does not run `check_invariants`).
    fn generated(x: u64, a: u64, f: u64) -> PmSummary {
        let mut s = xefg();
        s.n_intel_xefg = x;
        s.n_amd_afmf = a;
        s.n_amd_fsr_fg = f;
        s
    }

    /// R6-A1: the `MIN_FG_ROWS` threshold on FG on / unknown; FG off unchanged;
    /// an overflowing count fails closed in both branches.
    #[test]
    fn r6_a1_threshold() {
        assert_eq!(MIN_FG_ROWS, 120);
        for fg in [PmFgConf::On, PmFgConf::Unknown] {
            assert_eq!(fg_evidence(&generated(119, 0, 0), "m1", fg, Some(30.0)), NotMeasured(PmFgNotTyped), "{fg:?}");
            assert_eq!(fg_evidence(&generated(120, 0, 0), "m1", fg, Some(30.0)), Measured, "{fg:?}");
            assert_eq!(fg_evidence(&generated(40, 40, 40), "m1", fg, Some(30.0)), Measured, "{fg:?}");
            assert_eq!(fg_evidence(&generated(40, 40, 39), "m1", fg, Some(30.0)), NotMeasured(PmFgNotTyped), "{fg:?}");
            assert_eq!(fg_evidence(&generated(0, 0, 0), "m1", fg, Some(30.0)), NotMeasured(PmFgNotTyped), "{fg:?}");
        }
        let over = generated(u64::MAX, 1, 0);
        assert_eq!(over.n_generated(), None);
        assert_eq!(fg_evidence(&over, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmFgNotTyped));
        assert_eq!(fg_evidence(&over, "m1", PmFgConf::Off, Some(30.0)), NotMeasured(PmFgConfigMismatch));
        assert_eq!(fg_evidence(&generated(0, 0, 0), "m1", PmFgConf::Off, Some(30.0)), Measured);
        assert_eq!(fg_evidence(&generated(1, 0, 0), "m1", PmFgConf::Off, Some(30.0)), NotMeasured(PmFgConfigMismatch));
        assert_eq!(PmFgCode::ALL.len(), 9);
    }

    /// R6-A1b: step 1c (launch identity) comes after 1 and 1b, before 2; an
    /// empty id never matches (SEC-S5d-3).
    #[test]
    fn r6_a1b_binding_order() {
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, Some(30.0)), Measured);
        assert_eq!(fg_evidence(&xefg(), "m2", PmFgConf::On, Some(30.0)), NotMeasured(PmLaunchMismatch));
        let mut none = xefg();
        none.launch_id = None;
        assert_eq!(fg_evidence(&none, "m1", PmFgConf::On, Some(30.0)), NotMeasured(PmLaunchMismatch));
        let mut ext = xefg();
        ext.provenance = PmProvenance::External;
        assert_eq!(fg_evidence(&ext, "m2", PmFgConf::On, Some(30.0)), NotMeasured(PmExternalCapture));
        let mut inv = xefg();
        inv.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
        assert_eq!(fg_evidence(&inv, "m2", PmFgConf::On, Some(30.0)), NotMeasured(PmCaptureInvalid));
        assert_eq!(fg_evidence(&xefg(), "m2", PmFgConf::On, None), NotMeasured(PmLaunchMismatch));
        assert_eq!(fg_evidence(&xefg(), "m1", PmFgConf::On, None), NotMeasured(PmLaunchFpsUnavailable));
        let mut empty = xefg();
        empty.launch_id = Some(SafeToken::new("").unwrap());
        assert_eq!(fg_evidence(&empty, "", PmFgConf::On, Some(30.0)), NotMeasured(PmLaunchMismatch));
        assert_eq!(fg_evidence(&xefg(), "", PmFgConf::On, Some(30.0)), NotMeasured(PmLaunchMismatch));
    }

    #[test]
    fn code_strings() {
        let s: Vec<&str> = PmFgCode::ALL.iter().map(|c| c.as_str()).collect();
        assert_eq!(s, ["PM_CAPTURE_INVALID", "PM_NO_FRAMETYPE", "PM_FRAMETYPE_UNKNOWN", "PM_EXTERNAL_CAPTURE", "PM_LAUNCH_FPS_UNAVAILABLE", "PM_CAPTURE_TOO_SHORT", "PM_LAUNCH_MISMATCH", "PM_FG_CONFIG_MISMATCH", "PM_FG_NOT_TYPED"]);
    }

    // ---- V1-1F.1 (F-A2) ----

    /// F-A2: `observed_fg` gives `Generated(n)` for a counting capture and each
    /// `NotCounted` code in `fg_evidence`'s step order, without a launch fps.
    #[test]
    fn f2_observed_fg_cases() {
        use PmFgObs::{Generated, NotCounted};
        assert_eq!(observed_fg(&generated(0, 0, 0), "m1"), Generated(0));
        assert_eq!(observed_fg(&generated(120, 0, 0), "m1"), Generated(120));
        assert_eq!(observed_fg(&generated(119, 0, 0), "m1"), Generated(119));
        assert_eq!(observed_fg(&generated(40, 40, 40), "m1"), Generated(120));
        let mut inv = xefg();
        inv.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
        assert_eq!(observed_fg(&inv, "m1"), NotCounted(PmCaptureInvalid));
        let mut nft = xefg();
        nft.frame_type_tracked = false;
        assert_eq!(observed_fg(&nft, "m1"), NotCounted(PmNoFrametype));
        let mut unk = xefg();
        unk.n_unknown = 1;
        assert_eq!(observed_fg(&unk, "m1"), NotCounted(PmFrametypeUnknown));
        let mut ext = xefg();
        ext.provenance = PmProvenance::External;
        assert_eq!(observed_fg(&ext, "m1"), NotCounted(PmExternalCapture));
        let mut other = xefg();
        other.provenance = PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&"0".repeat(64)).unwrap() };
        assert_eq!(observed_fg(&other, "m1"), NotCounted(PmExternalCapture));
        assert_eq!(observed_fg(&xefg(), ""), NotCounted(PmLaunchMismatch), "empty id");
        let mut empty = xefg();
        empty.launch_id = Some(SafeToken::new("").unwrap());
        assert_eq!(observed_fg(&empty, ""), NotCounted(PmLaunchMismatch), "empty id on both sides");
        assert_eq!(observed_fg(&xefg(), "m2"), NotCounted(PmLaunchMismatch), "other id");
        let mut none = xefg();
        none.launch_id = None;
        assert_eq!(observed_fg(&none, "m1"), NotCounted(PmLaunchMismatch), "no id");
        assert_eq!(observed_fg(&generated(u64::MAX, 1, 0), "m1"), NotCounted(PmFgNotTyped), "overflow");
        // Step order: invalid before every later step.
        let mut all = xefg();
        all.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
        all.frame_type_tracked = false;
        all.n_unknown = 2;
        all.provenance = PmProvenance::External;
        assert_eq!(observed_fg(&all, "zz"), NotCounted(PmCaptureInvalid));
        // No launch fps is needed: a capture whose app fps is absent still counts.
        let mut noapp = xefg();
        noapp.app_fps = None;
        assert_eq!(observed_fg(&noapp, "m1"), Generated(361));
    }

    /// The `BASE` text of `fg_evidence` (master `86503428`, before the
    /// V1-1F.1 refactor), copied verbatim as the differential reference.
    mod base_ref {
        use super::super::{at_most, pinned_capture, FgEvidence, PmFgCode, PmFgConf, LAUNCH_TOLERANCE, MIN_FG_ROWS};
        use mbench_core::pm::{PmSummary, PmValidity};
        use mbench_core::SafeToken;

        pub fn fg_evidence(s: &PmSummary, launch_id: &str, fg: PmFgConf, launch_rendered_fps: Option<f64>) -> FgEvidence {
            use FgEvidence::NotMeasured;
            use PmFgCode::*;
            if !matches!(s.validity, PmValidity::Valid) {
                return NotMeasured(PmCaptureInvalid);
            }
            if !s.frame_type_tracked {
                return NotMeasured(PmNoFrametype);
            }
            if s.n_unknown > 0 {
                return NotMeasured(PmFrametypeUnknown);
            }
            if !pinned_capture(&s.provenance) {
                return NotMeasured(PmExternalCapture);
            }
            // Step 1c (SEC-S5d-3): an empty id never matches, so a summary bound to
            // `""` cannot clear a launch whose id is `""`.
            if launch_id.is_empty() || s.launch_id.as_ref().map(SafeToken::as_str) != Some(launch_id) {
                return NotMeasured(PmLaunchMismatch);
            }
            let Some(launch) = launch_rendered_fps.filter(|v| v.is_finite() && *v > 0.0) else {
                return NotMeasured(PmLaunchFpsUnavailable);
            };
            let Some(app) = s.app_fps else {
                return NotMeasured(PmCaptureTooShort);
            };
            if !at_most((app - launch).abs() / launch, LAUNCH_TOLERANCE) {
                return NotMeasured(PmLaunchMismatch);
            }
            // An overflowing generated count fails closed in both branches.
            let generated = s.n_generated();
            match fg {
                PmFgConf::Off if generated == Some(0) => FgEvidence::Measured,
                PmFgConf::Off => NotMeasured(PmFgConfigMismatch),
                PmFgConf::On | PmFgConf::Unknown if generated.is_some_and(|n| n >= MIN_FG_ROWS) => FgEvidence::Measured,
                PmFgConf::On | PmFgConf::Unknown => NotMeasured(PmFgNotTyped),
            }
        }
    }

    /// F-A2: over every summary shape the pre-existing tests use (and their
    /// cross product with ids, configs and launch fps values), the refactored
    /// `fg_evidence` equals the `BASE` function.
    #[test]
    fn f2_fg_evidence_unchanged() {
        let mut shapes: Vec<PmSummary> = vec![xefg(), fg_off()];
        for (x, a, f) in [(0, 0, 0), (1, 0, 0), (119, 0, 0), (120, 0, 0), (40, 40, 40), (40, 40, 39), (0, 361, 0), (0, 0, 361), (200, 0, 161), (u64::MAX, 1, 0)] {
            shapes.push(generated(x, a, f));
        }
        let base_shapes = shapes.clone();
        for s in &base_shapes {
            let mut v = s.clone();
            v.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
            shapes.push(v);
            let mut v = s.clone();
            v.frame_type_tracked = false;
            shapes.push(v);
            let mut v = s.clone();
            v.n_unknown = 1;
            shapes.push(v);
            let mut v = s.clone();
            v.provenance = PmProvenance::External;
            shapes.push(v);
            let mut v = s.clone();
            v.provenance = PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&"0".repeat(64)).unwrap() };
            shapes.push(v);
            let mut v = s.clone();
            v.launch_id = None;
            shapes.push(v);
            let mut v = s.clone();
            v.launch_id = Some(SafeToken::new("").unwrap());
            shapes.push(v);
            for app in [None, Some(f64::NAN), Some(0.0), Some(25.0), Some(45.0)] {
                let mut v = s.clone();
                v.app_fps = app;
                shapes.push(v);
            }
        }
        let eps = 1e-9;
        let fps = [None, Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), Some(30.0), Some(30.0 / 1.15 + eps), Some(30.0 / 0.85 + eps), Some(50.0), Some(26.0), Some(35.0)];
        let mut n = 0;
        for s in &shapes {
            for id in ["m1", "m2", ""] {
                for fg in [PmFgConf::Off, PmFgConf::On, PmFgConf::Unknown] {
                    for v in fps {
                        assert_eq!(fg_evidence(s, id, fg, v), base_ref::fg_evidence(s, id, fg, v), "{s:?} {id} {fg:?} {v:?}");
                        n += 1;
                    }
                }
            }
        }
        assert!(n > 10_000, "{n} cases");
    }
}
