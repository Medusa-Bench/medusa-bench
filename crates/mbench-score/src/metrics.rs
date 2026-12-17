// SPDX-License-Identifier: GPL-3.0-or-later
//! R32 M1-M8: shared metric types, thresholds and pure checks for the score
//! card, the run record and the share document. Numbers, codes and hashes
//! only: no coordinates, no paths, no names.

use crate::still::{self, StillStats};
use crate::SceneCrowd;
use serde::{Deserialize, Serialize};

/// Day/night class derived from a scene's pinned clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Night,
}

/// Clock minutes at scene open -> day/night class. Night is 20:00..05:00,
/// day is 06:00..18:00; dusk/dawn (05:00-06:00, 18:00-20:00) is unclassified
/// so day/night still pairing skips it silently.
pub fn period_of_minute(minute: u16) -> Option<Period> {
    if minute >= 24 * 60 {
        return None;
    }
    if !(5 * 60..20 * 60).contains(&minute) {
        Some(Period::Night)
    } else if (6 * 60..18 * 60).contains(&minute) {
        Some(Period::Day)
    } else {
        None
    }
}

/// R32 M5: expected crowd band of a scene (pack metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrowdBand {
    #[serde(rename = "sterile")]
    Sterile,
    #[serde(rename = "populated-1")]
    Populated1,
    #[serde(rename = "populated-3")]
    Populated3,
}

impl CrowdBand {
    pub fn token(self) -> &'static str {
        match self {
            CrowdBand::Sterile => "sterile",
            CrowdBand::Populated1 => "populated-1",
            CrowdBand::Populated3 => "populated-3",
        }
    }

    pub fn from_token(s: &str) -> Option<CrowdBand> {
        match s {
            "sterile" => Some(CrowdBand::Sterile),
            "populated-1" => Some(CrowdBand::Populated1),
            "populated-3" => Some(CrowdBand::Populated3),
            _ => None,
        }
    }
}

/// Warning codes added in R32 (warning-only: never exclusions, never validity).
pub const NIGHT_BLIND: &str = "NIGHT_BLIND";
pub const NIGHT_CLIPPED: &str = "NIGHT_CLIPPED";
pub const DAY_TOO_DARK: &str = "DAY_TOO_DARK";
pub const LIGHT_DELTA_LOW: &str = "LIGHT_DELTA_LOW";
pub const CROWD_IN_BAND: &str = "CROWD_IN_BAND";
pub const CROWD_LOW: &str = "CROWD_LOW";
pub const CROWD_HIGH: &str = "CROWD_HIGH";
pub const METRIC_WARNINGS: [&str; 7] = [NIGHT_BLIND, NIGHT_CLIPPED, DAY_TOO_DARK, LIGHT_DELTA_LOW, CROWD_IN_BAND, CROWD_LOW, CROWD_HIGH];

/// R32 M4: night/day mean-luma ratio below this warns `LIGHT_DELTA_LOW`.
pub const LIGHT_DELTA_MIN_RATIO: f64 = 1.15;

/// R32 M5 provisional band thresholds on the median `peds + vehicles` within
/// 50 m (warning-only; calibrate on more data before making them gates).
/// Sterile expects near zero; populated 1.0 normal traffic; populated 3.0 heavy.
///
/// Calibrated on the 2026-12-16 overnight runs (v02-sky-day-core,
/// v02-sky-night-core, v02-exp-night-city-pan-1/-3): observed medians were
/// sterile 2, populated-1 16-36 (day city-pan 16+20=36, telephoto 8+9=17;
/// night 5+22=27, 6+10=16, 6+17=23), populated-3 19-31 (day 4+15=19, night
/// 11+16=27, 18+13=31). Day traffic raised the populated-1 median above the
/// old 30 cap while the populated-3 anchor read 19, just under the old 20
/// floor, inverting the two provisional bands (CROWD_HIGH on populated-1,
/// CROWD_LOW on populated-3). The 1.0/3.0 multipliers and the different
/// city-01 anchors do not separate nearby totals into disjoint ranges, so
/// both populated bands accept the observed live-traffic range: populated-1
/// 3-60, populated-3 12-150 (overlapping, warning-only); sterile stays <=4.
pub const CROWD_STERILE_MAX_TOTAL: u32 = 4;
pub const CROWD_POP1_MIN_TOTAL: u32 = 3;
pub const CROWD_POP1_MAX_TOTAL: u32 = 60;
pub const CROWD_POP3_MIN_TOTAL: u32 = 12;
pub const CROWD_POP3_MAX_TOTAL: u32 = 150;

/// R32 M6: camera motion coverage of one scene's camera path (pack metadata).
/// All numbers only: yaw span, angular rate (deg/s, magnitude over pitch/roll/yaw),
/// translation (m/s), field-of-view range, path length vs measuring window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionMeta {
    pub yaw_span_deg: f64,
    pub angular_rate_mean_deg_s: f64,
    pub angular_rate_max_deg_s: f64,
    pub translation_mean_mps: f64,
    pub translation_max_mps: f64,
    pub fov_min_deg: f64,
    pub fov_max_deg: f64,
    pub path_s: f64,
    pub window_s: u32,
}

/// R32 M7: VRAM headroom over the sampled card-memory lines of the windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VramHeadroom {
    pub peak_used_mb: u32,
    pub min_budget_mb: u32,
    /// Highest `used / budget * 100` of a sample.
    pub peak_pct: f64,
    /// Share (percent) of sampled window time with used >= 90 % of budget.
    pub over_90_pct: f64,
    /// Seconds above 90 % of budget (sum of sample intervals).
    pub above_90_s: f64,
    /// Sampled window seconds covered.
    pub total_s: f64,
    /// Downward budget steps of >= 5 % from the previous sample.
    pub drops: u32,
    pub samples: u32,
}

impl VramHeadroom {
    /// Fold another window's headroom into this one (max peak, min budget,
    /// time-weighted share, summed drops).
    pub fn merge(&mut self, o: &VramHeadroom) {
        if self.samples == 0 {
            *self = o.clone();
            return;
        }
        self.peak_used_mb = self.peak_used_mb.max(o.peak_used_mb);
        self.min_budget_mb = if o.min_budget_mb == 0 { self.min_budget_mb } else { self.min_budget_mb.min(o.min_budget_mb) };
        self.peak_pct = self.peak_pct.max(o.peak_pct);
        self.above_90_s = r1(self.above_90_s + o.above_90_s);
        self.total_s = r1(self.total_s + o.total_s);
        self.over_90_pct = if self.total_s > 0.0 { r1(self.above_90_s / self.total_s * 100.0) } else { 0.0 };
        self.drops += o.drops;
        self.samples += o.samples;
    }
}

/// Merge a list of headrooms (`None` when empty).
pub fn merge_vram<'a>(items: impl Iterator<Item = &'a VramHeadroom>) -> Option<VramHeadroom> {
    let mut out: Option<VramHeadroom> = None;
    for x in items {
        match &mut out {
            Some(a) => a.merge(x),
            None => out = Some(x.clone()),
        }
    }
    out
}

/// HUD card: shader pipeline facts of a run from the runtime's play.log. `None`
/// fields mean the log had no source for that number (never zero by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineStats {
    /// Pipelines made while the game loaded (`pipelines: every queued one is made ... made=N`).
    pub made: Option<u64>,
    /// Distinct pipelines a draw or dispatch waited for in play; `None` when the
    /// runtime does not log pipeline making at all.
    pub waits: Option<u32>,
    /// The longest of those waits (ms); `None` without a wait.
    pub longest_wait_ms: Option<u32>,
}

impl PipelineStats {
    /// Fold another launch's facts into this one (sums and the larger wait).
    pub fn merge(&mut self, o: &PipelineStats) {
        let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(x), Some(y)) => Some(x.saturating_add(y)),
            (x, y) => x.or(y),
        };
        self.made = add(self.made, o.made);
        self.waits = add(self.waits.map(u64::from), o.waits.map(u64::from)).map(|v| u32::try_from(v).unwrap_or(u32::MAX));
        self.longest_wait_ms = self.longest_wait_ms.max(o.longest_wait_ms);
    }
}

/// R32 M4: day/night still delta on one paired anchor/path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightDelta {
    /// Short hash of the anchor + path pair (never the names or coordinates).
    pub pair: String,
    pub night_scene: u32,
    pub day_scene: u32,
    pub night_mean_luma: f64,
    pub day_mean_luma: f64,
    pub mean_luma_ratio: f64,
    /// Night minus day share of pixels with luma above 250.
    pub bright_pixel_delta: f64,
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn r4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// R32 M3: luma warning flags for one still, using the scene's clock period.
/// Unknown period applies the dark/clipped checks (not `DAY_TOO_DARK`).
pub fn still_warnings(s: &StillStats, period: Option<Period>) -> Vec<&'static str> {
    let day = period == Some(Period::Day);
    still::still_warnings(s, !day, day)
}

/// R32 M5: the band code (`CROWD_IN_BAND` / `CROWD_LOW` / `CROWD_HIGH`) for a
/// scene's median crowd and its expected band.
pub fn crowd_band_warning(expected: CrowdBand, crowd: &SceneCrowd) -> &'static str {
    let total = crowd.peds.saturating_add(crowd.vehicles);
    match expected {
        CrowdBand::Sterile => {
            if total <= CROWD_STERILE_MAX_TOTAL {
                CROWD_IN_BAND
            } else {
                CROWD_HIGH
            }
        }
        CrowdBand::Populated1 => {
            if total < CROWD_POP1_MIN_TOTAL {
                CROWD_LOW
            } else if total > CROWD_POP1_MAX_TOTAL {
                CROWD_HIGH
            } else {
                CROWD_IN_BAND
            }
        }
        CrowdBand::Populated3 => {
            if total < CROWD_POP3_MIN_TOTAL {
                CROWD_LOW
            } else if total > CROWD_POP3_MAX_TOTAL {
                CROWD_HIGH
            } else {
                CROWD_IN_BAND
            }
        }
    }
}

/// R32 M4: the delta of a paired day and night still; `None` when the day
/// mean luma is zero (the ratio is undefined) or either value is not finite.
pub fn day_night_delta(pair: &str, day_scene: u32, night_scene: u32, day: &StillStats, night: &StillStats) -> Option<LightDelta> {
    if !day.mean_luma.is_finite() || !night.mean_luma.is_finite() || day.mean_luma <= 0.0 {
        return None;
    }
    let ratio = night.mean_luma / day.mean_luma;
    if !ratio.is_finite() {
        return None;
    }
    Some(LightDelta {
        pair: pair.to_string(),
        night_scene,
        day_scene,
        night_mean_luma: r2(night.mean_luma),
        day_mean_luma: r2(day.mean_luma),
        mean_luma_ratio: r3(ratio),
        bright_pixel_delta: r4(night.frac_gt250 - day.frac_gt250),
    })
}

/// R32 M4: `LIGHT_DELTA_LOW` when the night/day mean-luma ratio is under [`LIGHT_DELTA_MIN_RATIO`].
pub fn light_delta_low(ratio: f64) -> bool {
    ratio.is_finite() && ratio < LIGHT_DELTA_MIN_RATIO
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(mean: f64, gt250: f64) -> StillStats {
        StillStats { mean_luma: mean, frac_lt8: 0.0, frac_gt250: gt250, frac_saturated_bright: 0.0, frame_gen_on: None }
    }

    #[test]
    fn period_classification() {
        assert_eq!(period_of_minute(22 * 60), Some(Period::Night));
        assert_eq!(period_of_minute(0), Some(Period::Night));
        assert_eq!(period_of_minute(4 * 60 + 59), Some(Period::Night));
        assert_eq!(period_of_minute(5 * 60), None);
        assert_eq!(period_of_minute(6 * 60), Some(Period::Day));
        assert_eq!(period_of_minute(12 * 60), Some(Period::Day));
        assert_eq!(period_of_minute(17 * 60 + 59), Some(Period::Day));
        assert_eq!(period_of_minute(18 * 60 + 30), None);
        assert_eq!(period_of_minute(20 * 60), Some(Period::Night));
        assert_eq!(period_of_minute(1440), None);
    }

    #[test]
    fn band_codes_and_thresholds() {
        let crowd = |peds, vehicles| SceneCrowd { peds, vehicles, peds_max: peds, vehicles_max: vehicles, windows: 1 };
        assert_eq!(crowd_band_warning(CrowdBand::Sterile, &crowd(0, 0)), CROWD_IN_BAND);
        assert_eq!(crowd_band_warning(CrowdBand::Sterile, &crowd(3, 1)), CROWD_IN_BAND);
        assert_eq!(crowd_band_warning(CrowdBand::Sterile, &crowd(3, 2)), CROWD_HIGH);
        assert_eq!(crowd_band_warning(CrowdBand::Populated1, &crowd(0, 2)), CROWD_LOW);
        assert_eq!(crowd_band_warning(CrowdBand::Populated1, &crowd(2, 1)), CROWD_IN_BAND);
        assert_eq!(crowd_band_warning(CrowdBand::Populated1, &crowd(16, 20)), CROWD_IN_BAND, "overnight day city-pan-1: 36");
        assert_eq!(crowd_band_warning(CrowdBand::Populated1, &crowd(30, 30)), CROWD_IN_BAND, "60 is the top");
        assert_eq!(crowd_band_warning(CrowdBand::Populated1, &crowd(30, 31)), CROWD_HIGH);
        assert_eq!(crowd_band_warning(CrowdBand::Populated3, &crowd(4, 15)), CROWD_IN_BAND, "overnight day city-pan-3: 19");
        assert_eq!(crowd_band_warning(CrowdBand::Populated3, &crowd(6, 5)), CROWD_LOW, "11 is below the floor");
        assert_eq!(crowd_band_warning(CrowdBand::Populated3, &crowd(6, 6)), CROWD_IN_BAND, "12 is the floor");
        assert_eq!(crowd_band_warning(CrowdBand::Populated3, &crowd(12, 8)), CROWD_IN_BAND);
        assert_eq!(crowd_band_warning(CrowdBand::Populated3, &crowd(100, 51)), CROWD_HIGH);
        assert_eq!(CrowdBand::from_token("populated-3"), Some(CrowdBand::Populated3));
        assert_eq!(CrowdBand::from_token("heavy"), None);
        assert_eq!(CrowdBand::Populated1.token(), "populated-1");
    }

    #[test]
    fn still_warnings_by_period() {
        let s = |mean, lt8, gt250| StillStats { mean_luma: mean, frac_lt8: lt8, frac_gt250: gt250, frac_saturated_bright: 0.0, frame_gen_on: None };
        assert_eq!(still_warnings(&s(5.0, 0.99, 0.0), Some(Period::Night)), vec![NIGHT_BLIND]);
        assert_eq!(still_warnings(&s(5.0, 0.99, 0.0), Some(Period::Day)), vec![DAY_TOO_DARK]);
        assert_eq!(still_warnings(&s(5.0, 0.99, 0.0), None), vec![NIGHT_BLIND]);
        assert_eq!(still_warnings(&s(100.0, 0.0, 0.30), Some(Period::Night)), vec![NIGHT_CLIPPED]);
        assert_eq!(still_warnings(&s(100.0, 0.0, 0.30), Some(Period::Day)), Vec::<&str>::new());
    }

    #[test]
    fn day_night_delta_ratio_and_bright_delta() {
        let d = day_night_delta("abcdef012345", 0, 1, &still(40.0, 0.05), &still(20.0, 0.12)).unwrap();
        assert_eq!(d.pair, "abcdef012345");
        assert_eq!((d.day_scene, d.night_scene), (0, 1));
        assert!((d.mean_luma_ratio - 0.5).abs() < 1e-9);
        assert!((d.bright_pixel_delta - 0.07).abs() < 1e-9);
        assert!(light_delta_low(d.mean_luma_ratio));
        let ok = day_night_delta("abcdef012345", 0, 1, &still(20.0, 0.0), &still(24.0, 0.0)).unwrap();
        assert!((ok.mean_luma_ratio - 1.2).abs() < 1e-9 && !light_delta_low(ok.mean_luma_ratio));
        assert_eq!(day_night_delta("x", 0, 1, &still(0.0, 0.0), &still(20.0, 0.0)), None, "zero day luma has no ratio");
        assert!(!light_delta_low(f64::NAN));
    }

    #[test]
    fn vram_headroom_merge_is_time_weighted() {
        let a = VramHeadroom { peak_used_mb: 100, min_budget_mb: 1000, peak_pct: 10.0, over_90_pct: 50.0, above_90_s: 5.0, total_s: 10.0, drops: 1, samples: 2 };
        let b = VramHeadroom { peak_used_mb: 950, min_budget_mb: 1000, peak_pct: 95.0, over_90_pct: 0.0, above_90_s: 0.0, total_s: 30.0, drops: 2, samples: 4 };
        let m = merge_vram([&a, &b].into_iter()).unwrap();
        assert_eq!((m.peak_used_mb, m.peak_pct, m.drops, m.samples), (950, 95.0, 3, 6));
        assert!((m.over_90_pct - 12.5).abs() < 1e-9);
        assert_eq!(merge_vram(std::iter::empty()), None);
    }
}
