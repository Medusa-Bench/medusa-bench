// SPDX-License-Identifier: GPL-3.0-or-later
//! Reason codes and the verdict ladder (deep-dive §6.7). Severities: H =
//! INVALID, S = INCONCLUSIVE, P = PARTIAL, I = info. The verdict is the worst
//! severity present; with no H/S/P reason it is CERTIFIED (the launch minimum
//! is itself a P reason, `LAUNCHES_BELOW_MIN`).

use serde::{Deserialize, Serialize};

/// Severity, worst first (the derived order is H < S < P < I).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Sev {
    H,
    S,
    P,
    I,
}

/// The v0 reason codes, in gate-table order (the derived order is that order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    DeviceRemoved,
    #[serde(rename = "FRAMES_300")]
    Frames300,
    #[serde(rename = "FRAME_10S")]
    Frame10s,
    DesignSingular,
    /// SEC-F8: windows out of order or overlapping beyond reconstruction error.
    WindowsOverlap,
    ColdManifest,
    VramBudgetDropped,
    ShaderCompile,
    TimeCoverage,
    ShortWindow,
    NoFrameCount,
    DfTooSmall,
    /// SEC-F8: s or SE ≤ 1e-12: no CI and no claim.
    ZeroVariance,
    /// S when FG is configured on or unknown, P when configured off.
    FgUnmeasured,
    SingleLaunch,
    LaunchesBelowMin,
    T0,
    ParityUnknown,
    Capped,
    SpoofedVendor,
    AmdWorkaroundsOff,
    // S5c (R5-2): why a launch's PresentMon capture did not clear
    // FG_UNMEASURED. Always I: FG_UNMEASURED alone sets the worst severity.
    /// The capture summary is `Invalid`.
    PmCaptureInvalid,
    /// The capture has no `FrameType` column.
    PmNoFrametype,
    /// The capture holds `Unknown` frame types.
    PmFrametypeUnknown,
    /// The summary is not an mbench capture by the pinned exe (SEC5-4).
    PmExternalCapture,
    /// The launch's whole-scene rendered fps is unavailable.
    PmLaunchFpsUnavailable,
    /// The capture has no application rate.
    PmCaptureTooShort,
    /// The capture's application fps differs from the launch's by more than 15 %.
    PmLaunchMismatch,
    /// FG configured off, but the capture holds generated frames.
    PmFgConfigMismatch,
    /// FG configured on or unknown, but the capture holds no generated frames.
    PmFgNotTyped,
}

impl Code {
    pub const ALL: [Code; 30] = [
        Code::DeviceRemoved,
        Code::Frames300,
        Code::Frame10s,
        Code::DesignSingular,
        Code::WindowsOverlap,
        Code::ColdManifest,
        Code::VramBudgetDropped,
        Code::ShaderCompile,
        Code::TimeCoverage,
        Code::ShortWindow,
        Code::NoFrameCount,
        Code::DfTooSmall,
        Code::ZeroVariance,
        Code::FgUnmeasured,
        Code::SingleLaunch,
        Code::LaunchesBelowMin,
        Code::T0,
        Code::ParityUnknown,
        Code::Capped,
        Code::SpoofedVendor,
        Code::AmdWorkaroundsOff,
        Code::PmCaptureInvalid,
        Code::PmNoFrametype,
        Code::PmFrametypeUnknown,
        Code::PmExternalCapture,
        Code::PmLaunchFpsUnavailable,
        Code::PmCaptureTooShort,
        Code::PmLaunchMismatch,
        Code::PmFgConfigMismatch,
        Code::PmFgNotTyped,
    ];

    /// The severities this code may carry.
    pub fn allowed(self) -> &'static [Sev] {
        use Code::*;
        match self {
            DeviceRemoved | Frames300 | Frame10s | DesignSingular | WindowsOverlap => &[Sev::H],
            ColdManifest | VramBudgetDropped | ShaderCompile | TimeCoverage | ShortWindow | NoFrameCount | DfTooSmall | ZeroVariance => &[Sev::S],
            FgUnmeasured => &[Sev::S, Sev::P],
            SingleLaunch | LaunchesBelowMin | T0 | ParityUnknown => &[Sev::P],
            Capped | SpoofedVendor | AmdWorkaroundsOff => &[Sev::I],
            PmCaptureInvalid | PmNoFrametype | PmFrametypeUnknown | PmExternalCapture | PmLaunchFpsUnavailable | PmCaptureTooShort | PmLaunchMismatch | PmFgConfigMismatch | PmFgNotTyped => &[Sev::I],
        }
    }

    /// A reason with this code's only severity. Panics for `FgUnmeasured`,
    /// whose severity depends on the FG configuration (use [`Reason::fg_unmeasured`]).
    pub fn reason(self) -> Reason {
        let a = self.allowed();
        assert_eq!(a.len(), 1, "{self:?} needs an explicit severity");
        Reason { code: self, sev: a[0] }
    }

    pub fn as_str(self) -> &'static str {
        use Code::*;
        match self {
            DeviceRemoved => "DEVICE_REMOVED",
            Frames300 => "FRAMES_300",
            Frame10s => "FRAME_10S",
            DesignSingular => "DESIGN_SINGULAR",
            WindowsOverlap => "WINDOWS_OVERLAP",
            ColdManifest => "COLD_MANIFEST",
            VramBudgetDropped => "VRAM_BUDGET_DROPPED",
            ShaderCompile => "SHADER_COMPILE",
            TimeCoverage => "TIME_COVERAGE",
            ShortWindow => "SHORT_WINDOW",
            NoFrameCount => "NO_FRAME_COUNT",
            DfTooSmall => "DF_TOO_SMALL",
            ZeroVariance => "ZERO_VARIANCE",
            FgUnmeasured => "FG_UNMEASURED",
            SingleLaunch => "SINGLE_LAUNCH",
            LaunchesBelowMin => "LAUNCHES_BELOW_MIN",
            T0 => "T0",
            ParityUnknown => "PARITY_UNKNOWN",
            Capped => "CAPPED",
            SpoofedVendor => "SPOOFED_VENDOR",
            AmdWorkaroundsOff => "AMD_WORKAROUNDS_OFF",
            PmCaptureInvalid => "PM_CAPTURE_INVALID",
            PmNoFrametype => "PM_NO_FRAMETYPE",
            PmFrametypeUnknown => "PM_FRAMETYPE_UNKNOWN",
            PmExternalCapture => "PM_EXTERNAL_CAPTURE",
            PmLaunchFpsUnavailable => "PM_LAUNCH_FPS_UNAVAILABLE",
            PmCaptureTooShort => "PM_CAPTURE_TOO_SHORT",
            PmLaunchMismatch => "PM_LAUNCH_MISMATCH",
            PmFgConfigMismatch => "PM_FG_CONFIG_MISMATCH",
            PmFgNotTyped => "PM_FG_NOT_TYPED",
        }
    }
}

/// A raised reason. Ordered by severity, then gate-table order (banner order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub sev: Sev,
    pub code: Code,
}

impl Reason {
    /// FG_UNMEASURED: S when FG is configured on or unknown, P when off.
    pub fn fg_unmeasured(fg_off: bool) -> Reason {
        Reason { code: Code::FgUnmeasured, sev: if fg_off { Sev::P } else { Sev::S } }
    }
    /// True when this code may carry this severity.
    pub fn is_consistent(&self) -> bool {
        self.code.allowed().contains(&self.sev)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Verdict {
    Invalid,
    Inconclusive,
    Partial,
    Certified,
}

/// The verdict ladder: worst severity present.
pub fn ladder(reasons: &[Reason]) -> Verdict {
    match reasons.iter().map(|r| r.sev).min() {
        Some(Sev::H) => Verdict::Invalid,
        Some(Sev::S) => Verdict::Inconclusive,
        Some(Sev::P) => Verdict::Partial,
        _ => Verdict::Certified,
    }
}

/// Sort and de-duplicate reasons into banner order.
pub fn normalize(v: &mut Vec<Reason>) {
    v.sort();
    v.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_serde() {
        for c in Code::ALL {
            assert_eq!(serde_json::to_string(&c).unwrap(), format!("\"{}\"", c.as_str()));
        }
    }

    #[test]
    fn banner_order_is_severity_then_table() {
        let mut v = vec![Code::Capped.reason(), Code::T0.reason(), Code::DeviceRemoved.reason(), Reason::fg_unmeasured(false), Code::VramBudgetDropped.reason()];
        normalize(&mut v);
        let codes: Vec<Code> = v.iter().map(|r| r.code).collect();
        assert_eq!(codes, [Code::DeviceRemoved, Code::VramBudgetDropped, Code::FgUnmeasured, Code::T0, Code::Capped]);
    }
}
