// SPDX-License-Identifier: GPL-3.0-or-later
//! S5 §5.3 typed PresentMon capture (`mbench-pmcapture/1`): plain data types
//! and the SEC5-4 invariant check, no parsing logic. The CSV ingest in
//! `mbench-presentmon` produces them; S3 reads the shareable [`PmSummary`].
//!
//! All types are `deny_unknown_fields`, with no `flatten`, no `untagged` and
//! no free `String`: [`PmSummary`] holds only numbers, enums and validated
//! strings, so it is share-safe by construction. [`PmSeries`] (the private
//! part of `capture.json`) holds numbers only as well; the executable name,
//! PID and swap-chain address never leave the ingest.

use crate::safe::{SafeHex, SafeSchema, SafeToken, SafeVersion};
use serde::{Deserialize, Serialize};

/// Schema id of `summary.json` / `capture.json`.
pub const PMCAPTURE_SCHEMA: &str = "mbench-pmcapture/1";
/// The only PresentMon version whose CSV layout mbench accepts.
pub const PM_VERSION: &str = "2.6.1";
/// §5.3 validity minimum: first-to-last present-start span (R1-1).
pub const MIN_DURATION_MS: f64 = 10_000.0;
/// §5.3 validity minimum: raw `Application` row count.
pub const MIN_APPLICATION: u64 = 300;
/// SEC5-4: relative tolerance of the recomputed rates.
pub const RATE_TOLERANCE: f64 = 1e-9;

/// PresentMon 2.6.1 `FrameType` (§0.3, §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameKind {
    Application,
    IntelXefg,
    AmdAfmf,
    AmdFsrFg,
    Unknown,
}

impl FrameKind {
    /// §5.3 token table: exact, case-sensitive. 2.6.1 writes the spaced
    /// spelling (`FrameTypeToString`); the enum-name spelling is accepted too.
    pub fn from_token(t: &str) -> Option<FrameKind> {
        Some(match t {
            "Application" => FrameKind::Application,
            "Intel XeSS-FG" | "Intel_XEFG" => FrameKind::IntelXefg,
            "AMD AFMF" | "AMD_AFMF" => FrameKind::AmdAfmf,
            "AMD FSR-FG" | "AMD_FSR_FG" => FrameKind::AmdFsrFg,
            "Unknown" => FrameKind::Unknown,
            _ => return None,
        })
    }

    /// A generated (frame-generation) frame.
    pub fn generated(self) -> bool {
        matches!(self, FrameKind::IntelXefg | FrameKind::AmdAfmf | FrameKind::AmdFsrFg)
    }
}

/// Closed set of summary-level PM codes (validity reasons and flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PmCode {
    /// Validity: `duration_ms < 10000` or `n_application < 300`.
    PmCaptureTooShort,
    /// Validity: `unparsed > 100` or `unparsed > 0.1 %` of the data rows.
    PmCsvTooManyBadRows,
    /// Validity: present-start time stepped back within a swap chain.
    PmTimeNonmonotonic,
    /// Flag: the file has no `FrameType` column (never clears `FG_UNMEASURED`).
    PmNoFrametype,
    /// Flag: at least one row had a `FrameType` token outside the table.
    PmFrametypeUnrecognised,
    /// Flag: a `TimeInQPC` file was converted with this machine's QPC frequency.
    PmQpcFreqAssumed,
    /// [`PmSummary::check_invariants`] failed.
    PmSummaryInconsistent,
}

impl PmCode {
    pub fn as_str(self) -> &'static str {
        match self {
            PmCode::PmCaptureTooShort => "PM_CAPTURE_TOO_SHORT",
            PmCode::PmCsvTooManyBadRows => "PM_CSV_TOO_MANY_BAD_ROWS",
            PmCode::PmTimeNonmonotonic => "PM_TIME_NONMONOTONIC",
            PmCode::PmNoFrametype => "PM_NO_FRAMETYPE",
            PmCode::PmFrametypeUnrecognised => "PM_FRAMETYPE_UNRECOGNISED",
            PmCode::PmQpcFreqAssumed => "PM_QPC_FREQ_ASSUMED",
            PmCode::PmSummaryInconsistent => "PM_SUMMARY_INCONSISTENT",
        }
    }
}

/// Where the CSV came from (SEC5-4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PmProvenance {
    /// Written by `pm capture` / `pm self-test` with the verified exe.
    MbenchCapture { exe_sha256: SafeHex },
    /// Any other file (`pm ingest`); can never clear `FG_UNMEASURED`.
    External,
}

/// The single time column of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PmTimeUnit {
    Qpc,
    Ms,
    Seconds,
}

/// Capture validity (§5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PmValidity {
    Valid,
    Invalid { codes: Vec<PmCode> },
}

/// A1-22: PresentMon's `PresentMode` column folded to a closed set (the raw
/// text never leaves the ingest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentModeKind {
    /// `Hardware: Independent Flip` and `Hardware Composed: Independent Flip`
    IndependentFlip,
    /// `Hardware: Legacy Flip` (exclusive fullscreen style)
    LegacyFlip,
    /// `Composed: Flip` (the desktop compositor is in the path)
    ComposedFlip,
    /// Any `... Copy ...` mode
    Copy,
    Other,
}

impl PresentModeKind {
    /// Fold a PresentMon `PresentMode` value; `None` for an empty or `Unknown` value.
    pub fn from_token(t: &str) -> Option<PresentModeKind> {
        let n: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        Some(match n.as_str() {
            "" | "unknown" => return None,
            s if s.contains("independentflip") => PresentModeKind::IndependentFlip,
            s if s.contains("legacyflip") => PresentModeKind::LegacyFlip,
            s if s.contains("copy") => PresentModeKind::Copy,
            s if s.contains("composedflip") => PresentModeKind::ComposedFlip,
            _ => PresentModeKind::Other,
        })
    }
    /// Short label for the Details screen.
    pub fn label(self) -> &'static str {
        match self {
            PresentModeKind::IndependentFlip => "Independent Flip",
            PresentModeKind::LegacyFlip => "Legacy Flip",
            PresentModeKind::ComposedFlip => "Composed Flip",
            PresentModeKind::Copy => "Copy",
            PresentModeKind::Other => "Other",
        }
    }
}

/// One kept row (§5.3, R1-1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmFrame {
    pub kind: FrameKind,
    /// Present start, ms since the first kept row.
    pub t_ms: f64,
    pub between_presents_ms: Option<f64>,
    /// `MsBetweenDisplayChange` is not `NA`.
    pub displayed: bool,
    pub between_display_change_ms: Option<f64>,
    pub until_displayed_ms: Option<f64>,
    /// `Some` only on `Application` rows (generated rows carry `0`).
    pub between_app_start_ms: Option<f64>,
    /// S5: `MsGPUBusy` of `Application` rows (GPU busy time of the frame); `None` when the column is
    /// missing or `NA`. Private; older files omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_busy_ms: Option<f64>,
    /// A-22: the row's `PresentMode` folded to a closed set; private, older files omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub present_mode: Option<PresentModeKind>,
}

/// The private series: the dominant swap chain of the selected PID only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmSeries {
    pub frames: Vec<PmFrame>,
    /// `MsBetweenAppStart` of `Application` rows.
    pub rendered_ms: Vec<f64>,
    /// `MsBetweenDisplayChange` of displayed rows, any kind.
    pub displayed_ms: Vec<f64>,
    /// V1-8 MO-2 (SECMO-13): the absolute QPC time of the first kept row, in
    /// ms (`ticks * 1000 / hz`); `None` unless the file's time column is
    /// QPC. A row's absolute time is `qpc0_ms + t_ms`. Private (uptime is a
    /// weak fingerprint) and never in the summary; older files omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qpc0_ms: Option<f64>,
    /// Every swap chain of the selected process (the kept one included): rows
    /// and first/last present time in ms relative to the first kept row. For
    /// the diagnostics only; never in the summary; older files omit it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<ChainSpan>,
}

/// One swap chain of the selected process (no address: counts and times only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainSpan {
    pub kept: bool,
    pub rows: u64,
    pub app_rows: u64,
    pub first_ms: f64,
    pub last_ms: f64,
}

/// The shareable summary (`summary.json`): typed numbers and enums only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmSummary {
    pub schema: SafeSchema,
    pub pm_version: SafeVersion,
    pub provenance: PmProvenance,
    pub time_unit: PmTimeUnit,
    pub frame_type_tracked: bool,
    /// First-to-last present-start span of the kept rows (R1-1).
    pub duration_ms: f64,
    pub n_rows: u64,
    pub n_unparsed: u64,
    pub n_other_pid: u64,
    pub n_other_swapchain: u64,
    pub n_application: u64,
    pub n_intel_xefg: u64,
    pub n_amd_afmf: u64,
    pub n_amd_fsr_fg: u64,
    pub n_unknown: u64,
    pub n_displayed: u64,
    /// Kept rows never displayed (`MsUntilDisplayed` is `NA`).
    pub n_dropped: u64,
    /// SEC5-4 / R1-1: `n_application` minus 1 if the first kept row is `Application`.
    pub n_app_intervals: u64,
    /// SEC5-4 / R1-1: `n_displayed` minus 1 if the first kept row is displayed.
    pub n_disp_intervals: u64,
    pub app_fps: Option<f64>,
    pub displayed_fps: Option<f64>,
    /// SHA-256 of the exact bytes ingested.
    pub csv_sha256: SafeHex,
    /// R6-2: the run-input launch id this capture is bound to (`pm capture
    /// --launch-id`). Self-attested, inside the hashed summary bytes; `None`
    /// (no key written) can never clear `FG_UNMEASURED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<SafeToken>,
    pub validity: PmValidity,
    pub flags: Vec<PmCode>,
}

/// `capture.json`: the summary plus the private series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmCapture {
    pub summary: PmSummary,
    pub private: PmPrivate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PmPrivate {
    pub series: PmSeries,
}

impl PmSummary {
    /// Kept rows (all frame kinds of the selected PID's dominant swap chain).
    pub fn kept(&self) -> Option<u64> {
        self.n_application.checked_add(self.n_intel_xefg)?.checked_add(self.n_amd_afmf)?.checked_add(self.n_amd_fsr_fg)?.checked_add(self.n_unknown)
    }

    /// Generated (frame-generation) rows.
    pub fn n_generated(&self) -> Option<u64> {
        self.n_intel_xefg.checked_add(self.n_amd_afmf)?.checked_add(self.n_amd_fsr_fg)
    }

    /// SEC5-4: the summary is internally consistent. Called by the ingest
    /// before writing and by S3 after reading. Every comparison is written so
    /// that a NaN fails.
    pub fn check_invariants(&self) -> Result<(), PmCode> {
        self.invariants().ok_or(PmCode::PmSummaryInconsistent)
    }

    fn invariants(&self) -> Option<()> {
        let ok = |c: bool| c.then_some(());
        ok(crate::schema::is(self.schema.as_str(), PMCAPTURE_SCHEMA))?;
        ok(self.pm_version.as_str() == PM_VERSION)?;
        let kept = self.kept()?;
        let rows = kept.checked_add(self.n_unparsed)?.checked_add(self.n_other_pid)?.checked_add(self.n_other_swapchain)?;
        ok(rows == self.n_rows)?;
        ok(self.n_displayed.checked_add(self.n_dropped)? <= kept)?;
        ok(self.n_app_intervals == self.n_application || Some(self.n_app_intervals) == self.n_application.checked_sub(1))?;
        ok(self.n_disp_intervals == self.n_displayed || Some(self.n_disp_intervals) == self.n_displayed.checked_sub(1))?;
        ok(self.duration_ms.is_finite() && self.duration_ms >= 0.0)?;
        let positive = self.duration_ms > 0.0;
        ok(rate_ok(self.app_fps, self.n_app_intervals, self.duration_ms, positive))?;
        ok(rate_ok(self.displayed_fps, self.n_disp_intervals, self.duration_ms, positive))?;
        match &self.validity {
            PmValidity::Valid => {
                ok(self.duration_ms >= MIN_DURATION_MS)?;
                ok(self.n_application >= MIN_APPLICATION)?;
                ok(self.app_fps.is_some_and(|f| f > 0.0))?;
            }
            PmValidity::Invalid { codes } => ok(!codes.is_empty())?,
        }
        Some(())
    }
}

/// `rate` is `Some` iff `positive`, and then equals `1000·n/duration` within
/// [`RATE_TOLERANCE`] (relative, at least absolute 1e-9).
fn rate_ok(rate: Option<f64>, n: u64, duration_ms: f64, positive: bool) -> bool {
    match (rate, positive) {
        (None, false) => true,
        (Some(r), true) => {
            let expect = 1000.0 * n as f64 / duration_ms;
            r.is_finite() && (r - expect).abs() <= RATE_TOLERANCE * r.abs().max(1.0)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> PmSummary {
        PmSummary {
            schema: SafeSchema::new(PMCAPTURE_SCHEMA).unwrap(),
            pm_version: SafeVersion::new(PM_VERSION).unwrap(),
            provenance: PmProvenance::External,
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
            launch_id: None,
            validity: PmValidity::Valid,
            flags: vec![],
        }
    }

    /// The top-level keys of a serialized summary, in written order.
    fn top_keys(s: &PmSummary) -> Vec<String> {
        let text = serde_json::to_string_pretty(s).unwrap();
        text.lines().filter_map(|l| l.strip_prefix("  \"")).filter(|l| !l.starts_with(' ')).map(|l| l.split('"').next().unwrap().to_string()).collect()
    }

    const S5C_KEYS: [&str; 24] = [
        "schema", "pm_version", "provenance", "time_unit", "frame_type_tracked", "duration_ms", "n_rows", "n_unparsed", "n_other_pid", "n_other_swapchain", "n_application", "n_intel_xefg",
        "n_amd_afmf", "n_amd_fsr_fg", "n_unknown", "n_displayed", "n_dropped", "n_app_intervals", "n_disp_intervals", "app_fps", "displayed_fps", "csv_sha256", "validity", "flags",
    ];

    /// R6-A4 / SEC-R6-3: `launch_id: None` writes no key (the S5c key list,
    /// byte for byte); `Some("m1")` round-trips right after `csv_sha256`; a
    /// non-token, a number or a repeated key fails to parse; `null` is `None`.
    #[test]
    fn r6_a4_launch_id_schema() {
        let s = valid();
        assert_eq!(top_keys(&s), S5C_KEYS);
        let j = serde_json::to_string(&s).unwrap();
        assert!(!j.contains("launch_id"));
        let mut b = valid();
        b.launch_id = Some(SafeToken::new("m1").unwrap());
        let jb = serde_json::to_string(&b).unwrap();
        assert!(jb.contains("\"csv_sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"launch_id\":\"m1\",\"validity\""), "{jb}");
        assert_eq!(serde_json::from_str::<PmSummary>(&jb).unwrap(), b);
        assert_eq!(jb.replacen(",\"launch_id\":\"m1\"", "", 1), j, "only the key is added");
        for bad in ["\"a b\"", "5", "\"C:\\\\Users\""] {
            let t = jb.replacen("\"launch_id\":\"m1\"", &format!("\"launch_id\":{bad}"), 1);
            assert!(serde_json::from_str::<PmSummary>(&t).is_err(), "{t}");
        }
        let twice = jb.replacen("\"launch_id\":\"m1\"", "\"launch_id\":\"m1\",\"launch_id\":\"m2\"", 1);
        assert!(serde_json::from_str::<PmSummary>(&twice).is_err(), "duplicate key");
        let null = jb.replacen("\"launch_id\":\"m1\"", "\"launch_id\":null", 1);
        assert_eq!(serde_json::from_str::<PmSummary>(&null).unwrap().launch_id, None);
    }

    #[test]
    fn tokens_are_exact() {
        assert_eq!(FrameKind::from_token("Intel XeSS-FG"), Some(FrameKind::IntelXefg));
        assert_eq!(FrameKind::from_token("Intel_XEFG"), Some(FrameKind::IntelXefg));
        assert_eq!(FrameKind::from_token("AMD FSR-FG"), Some(FrameKind::AmdFsrFg));
        assert_eq!(FrameKind::from_token("AMD_AFMF"), Some(FrameKind::AmdAfmf));
        for bad in ["application", "Intel XeSS-FG2", " Application", "NotSet", "Repeated", ""] {
            assert_eq!(FrameKind::from_token(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn valid_summary_passes_and_round_trips() {
        let s = valid();
        assert_eq!(s.check_invariants(), Ok(()));
        let j = serde_json::to_string(&s).unwrap();
        let back: PmSummary = serde_json::from_str(&j).unwrap();
        assert_eq!(back, s);
        assert!(j.contains("\"validity\":\"Valid\""));
        assert!(j.contains("\"provenance\":\"External\""));
    }

    /// SEC5-4: each broken invariant fails, including NaN-producing edits.
    #[test]
    fn broken_invariants_fail() {
        type Edit = Box<dyn Fn(&mut PmSummary)>;
        let edits: Vec<(&str, Edit)> = vec![
            ("rows", Box::new(|s| s.n_rows += 1)),
            ("displayed+dropped", Box::new(|s| s.n_dropped = 2)),
            ("app intervals", Box::new(|s| s.n_app_intervals = 358)),
            ("disp intervals", Box::new(|s| s.n_disp_intervals = 721)),
            ("app fps edited", Box::new(|s| s.app_fps = Some(30.1))),
            ("app fps nan", Box::new(|s| s.app_fps = Some(f64::NAN))),
            ("disp fps none", Box::new(|s| s.displayed_fps = None)),
            ("duration nan", Box::new(|s| s.duration_ms = f64::NAN)),
            ("duration negative", Box::new(|s| s.duration_ms = -1.0)),
            ("valid but short", Box::new(|s| {
                s.duration_ms = 9000.0;
                s.app_fps = Some(1000.0 * 360.0 / 9000.0);
                s.displayed_fps = Some(1000.0 * 720.0 / 9000.0);
            })),
            ("valid but few app", Box::new(|s| {
                s.n_application = 299;
                s.n_app_intervals = 299;
                s.n_intel_xefg = 362;
                s.app_fps = Some(1000.0 * 299.0 / 12000.0);
            })),
            ("invalid without codes", Box::new(|s| s.validity = PmValidity::Invalid { codes: vec![] })),
            ("version", Box::new(|s| s.pm_version = SafeVersion::new("2.6.0").unwrap())),
            ("schema", Box::new(|s| s.schema = SafeSchema::new("mbench-pmcapture/2").unwrap())),
            ("overflow", Box::new(|s| s.n_unknown = u64::MAX)),
        ];
        for (name, edit) in edits {
            let mut s = valid();
            edit(&mut s);
            assert_eq!(s.check_invariants(), Err(PmCode::PmSummaryInconsistent), "{name}");
        }
        // Zero duration: both rates None is consistent (an INVALID capture).
        let mut s = valid();
        s.duration_ms = 0.0;
        s.app_fps = None;
        s.displayed_fps = None;
        s.validity = PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] };
        assert_eq!(s.check_invariants(), Ok(()));
    }

    #[test]
    fn unknown_fields_rejected() {
        let mut v = serde_json::to_value(valid()).unwrap();
        v["extra"] = serde_json::json!(1);
        assert!(serde_json::from_value::<PmSummary>(v).is_err());
        let mut v = serde_json::to_value(valid()).unwrap();
        v["csv_sha256"] = serde_json::json!("C:\\Users\\x");
        assert!(serde_json::from_value::<PmSummary>(v).is_err());
    }

    #[test]
    fn codes_serialize_as_strings() {
        for c in [PmCode::PmCaptureTooShort, PmCode::PmCsvTooManyBadRows, PmCode::PmTimeNonmonotonic, PmCode::PmNoFrametype, PmCode::PmFrametypeUnrecognised, PmCode::PmQpcFreqAssumed, PmCode::PmSummaryInconsistent] {
            assert_eq!(serde_json::to_string(&c).unwrap(), format!("\"{}\"", c.as_str()));
        }
    }
}
