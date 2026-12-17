// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S8: pure plausibility validator for a [`ShareDoc`]. No I/O: the same rules
//! are meant to run server-side later. It re-derives the score from the scene
//! fps, checks bounds and relations, and flags MAD outliers against a reference
//! set. An honest limit: it raises the cost of editing a result, it is not proof.

use crate::metrics::{LightDelta, MotionMeta, VramHeadroom, METRIC_WARNINGS};
use crate::share::{ShareDoc, ShareScene};
use crate::still::StillStats;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    /// Errors reject the document; warnings only flag it for review.
    pub error: bool,
}

const SCORE_TOL_PCT: f64 = 0.6;
const MAX_FPS: f64 = 1000.0;
/// Frame generation shows at most about 2x the rendered fps (with headroom).
const MAX_FG_RATIO: f64 = 2.3;
/// p99 vs 1000/low1: the two are medians of different windows, so loose.
const P99_TOL: f64 = 0.15;
pub const MAD_K: f64 = 6.0;

fn geo(v: &[f64]) -> f64 {
    (v.iter().map(|f| f.max(0.001).ln()).sum::<f64>() / v.len() as f64).exp()
}

/// The per-scene fps the score is built from, or `None` when the basis is unusable.
fn basis(d: &ShareDoc) -> Option<Vec<f64>> {
    let s = &d.result.scenes;
    if d.result.score_basis == "rendered" {
        s.iter().map(|x| x.rendered_fps).collect()
    } else {
        Some(s.iter().map(|x| x.fps_median).collect())
    }
}

/// Re-derive the score the way the card does: geometric mean x 100 / reference.
pub fn derive_score(d: &ShareDoc) -> Option<f64> {
    let b = basis(d)?;
    (!b.is_empty() && d.result.reference_fps > 0.0).then(|| geo(&b) * 100.0 / d.result.reference_fps)
}

fn still_ok(s: &StillStats) -> bool {
    s.mean_luma.is_finite()
        && (0.0..=255.0).contains(&s.mean_luma)
        && [s.frac_lt8, s.frac_gt250, s.frac_saturated_bright].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

fn motion_ok(m: &MotionMeta) -> bool {
    let nonneg = |v: f64| v.is_finite() && v >= 0.0;
    nonneg(m.yaw_span_deg)
        && m.yaw_span_deg <= 3600.0
        && nonneg(m.angular_rate_mean_deg_s)
        && nonneg(m.angular_rate_max_deg_s)
        && m.angular_rate_max_deg_s <= 3600.0
        && nonneg(m.translation_mean_mps)
        && nonneg(m.translation_max_mps)
        && m.translation_max_mps <= 1000.0
        && m.fov_min_deg.is_finite()
        && m.fov_max_deg.is_finite()
        && (1.0..=179.0).contains(&m.fov_min_deg)
        && (1.0..=179.0).contains(&m.fov_max_deg)
        && m.fov_min_deg <= m.fov_max_deg
        && nonneg(m.path_s)
        && m.path_s <= 3600.0
        && (1..=3600).contains(&m.window_s)
}

fn vram_ok(v: &VramHeadroom) -> bool {
    v.peak_used_mb <= 16_000_000
        && v.min_budget_mb > 0
        && v.min_budget_mb <= 16_000_000
        && v.peak_pct.is_finite()
        && v.peak_pct >= 0.0
        && v.over_90_pct.is_finite()
        && (0.0..=100.0).contains(&v.over_90_pct)
        && v.above_90_s.is_finite()
        && v.above_90_s >= 0.0
        && v.total_s.is_finite()
        && v.total_s >= 0.0
        && v.above_90_s <= v.total_s + 1.0
        && v.samples > 0
}

fn light_delta_ok(d: &LightDelta) -> bool {
    d.pair.len() == 12
        && d.pair.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && d.night_mean_luma.is_finite()
        && d.day_mean_luma.is_finite()
        && (0.0..=255.0).contains(&d.night_mean_luma)
        && (0.0..=255.0).contains(&d.day_mean_luma)
        && d.mean_luma_ratio.is_finite()
        && d.mean_luma_ratio >= 0.0
        && d.bright_pixel_delta.is_finite()
        && (-1.0..=1.0).contains(&d.bright_pixel_delta)
}

fn scene_findings(s: &ShareScene, out: &mut Vec<Finding>) {
    if s.gpu_bound_pct.is_some_and(|g| !g.is_finite() || !(0.0..=100.0).contains(&g)) {
        out.push(Finding { code: "SCENE_GPU_BOUND_RANGE", error: true });
    }
    if s.crowd.is_some_and(|c| c.peds_median > c.peds_max || c.vehicles_median > c.vehicles_max) {
        out.push(Finding { code: "SCENE_CROWD_INVALID", error: true });
    }
    let pos = |v: Option<f64>| v.is_none_or(|x| x.is_finite() && x > 0.0 && x <= MAX_FPS * 1000.0);
    if !pos(s.p50_ms) || !pos(s.p90_ms) || !pos(s.p95_ms) || !pos(s.p999_ms) || !pos(s.min_frame_fps) || !pos(s.low_1s_fps) {
        out.push(Finding { code: "SCENE_FRAME_BAND_RANGE", error: true });
    }
    if s.pct_gt_33ms.is_some_and(|v| !v.is_finite() || !(0.0..=100.0).contains(&v)) || s.pct_gt_50ms.is_some_and(|v| !v.is_finite() || !(0.0..=100.0).contains(&v)) {
        out.push(Finding { code: "SCENE_FRAME_BAND_RANGE", error: true });
    }
    let chain = [s.p50_ms, s.p90_ms, s.p95_ms, s.p99_ms, s.p999_ms];
    if chain.windows(2).any(|w| match (w[0], w[1]) {
        (Some(a), Some(b)) => a > b * 1.001,
        _ => false,
    }) {
        out.push(Finding { code: "SCENE_PERCENTILE_ORDER", error: true });
    }
    if s.still.as_ref().is_some_and(|st| !still_ok(st)) {
        out.push(Finding { code: "SCENE_STILL_RANGE", error: true });
    }
    if s.motion.as_ref().is_some_and(|m| !motion_ok(m)) {
        out.push(Finding { code: "SCENE_MOTION_RANGE", error: true });
    }
    if s.vram_headroom.as_ref().is_some_and(|v| !vram_ok(v)) {
        out.push(Finding { code: "SCENE_VRAM_RANGE", error: true });
    }
    if s.frame_gen_ratio.is_some_and(|r| !r.is_finite() || !(0.4..=2.5).contains(&r)) {
        out.push(Finding { code: "SCENE_FG_RATIO_RANGE", error: true });
    }
    if s.warnings.iter().any(|w| !METRIC_WARNINGS.contains(&w.as_str())) {
        out.push(Finding { code: "SCENE_WARNING_UNKNOWN", error: true });
    }
    let ok = |v: f64| v.is_finite() && v > 0.0 && v <= MAX_FPS;
    let mut bad = |code| out.push(Finding { code, error: true });
    if !ok(s.fps_median) || !ok(s.fps_min) || s.rendered_fps.is_some_and(|v| !ok(v)) || s.low1_fps.is_some_and(|v| !ok(v)) {
        return bad("SCENE_FPS_OUT_OF_BOUNDS");
    }
    if s.windows == 0 {
        bad("SCENE_NO_WINDOWS");
    }
    // The min is over per-window means, the median over the same set: min <= median.
    if s.fps_min > s.fps_median * 1.001 {
        bad("SCENE_MIN_ABOVE_MEDIAN");
    }
    if let Some(l) = s.low1_fps {
        if l > s.rendered_fps.unwrap_or(s.fps_median) * 1.02 {
            bad("SCENE_LOW1_ABOVE_AVERAGE");
        }
        if let Some(p) = s.p99_ms {
            if p.is_finite() && p > 0.0 && (p - 1000.0 / l).abs() > P99_TOL * (1000.0 / l) {
                bad("SCENE_P99_LOW1_MISMATCH");
            }
        }
    }
}

/// Validate one document on its own (no reference data).
pub fn validate(d: &ShareDoc) -> Vec<Finding> {
    let mut f = Vec::new();
    let mut err = |code| f.push(Finding { code, error: true });
    if crate::share::schema_version(&d.schema).is_none() {
        err("SCHEMA");
    }
    if d.validity.attestation != crate::share::ATTESTATION {
        err("ATTESTATION");
    }
    if d.submission_id.len() != 32 || !d.submission_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        err("SUBMISSION_ID");
    }
    match (d.result.score, derive_score(d)) {
        (Some(s), Some(r)) => {
            if !s.is_finite() || s <= 0.0 || (s - r).abs() > r * SCORE_TOL_PCT / 100.0 + 0.06 {
                err("SCORE_MISMATCH");
            }
        }
        (Some(_), None) => err("SCORE_NOT_DERIVABLE"),
        (None, _) => err("NO_SCORE"),
    }
    if d.result.scenes.is_empty() {
        err("NO_SCENES");
    }
    for s in &d.result.scenes {
        scene_findings(s, &mut f);
    }
    if let (Some(r), Some(g)) = (d.result.rendered_fps, d.result.frame_gen_fps) {
        if g > r * MAX_FG_RATIO || g < r * 0.9 {
            f.push(Finding { code: "FRAME_GEN_RATIO", error: true });
        }
    }
    if d.result.frame_gen_ratio.is_some_and(|r| !r.is_finite() || !(0.4..=2.5).contains(&r)) {
        f.push(Finding { code: "RESULT_FG_RATIO_RANGE", error: true });
    }
    if d.result.vram_headroom.as_ref().is_some_and(|v| !vram_ok(v)) {
        f.push(Finding { code: "RESULT_VRAM_RANGE", error: true });
    }
    if d.result.light_deltas.iter().any(|x| !light_delta_ok(x)) {
        f.push(Finding { code: "RESULT_LIGHT_DELTA_RANGE", error: true });
    }
    if d.result.partial && d.validity.valid {
        f.push(Finding { code: "PARTIAL_BUT_VALID", error: true });
    }
    if d.pack.pack_sha256.as_ref().is_none_or(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit())) {
        f.push(Finding { code: "PACK_HASH", error: true });
    }
    if d.date.as_ref().is_some_and(|x| x.len() != 10) {
        f.push(Finding { code: "DATE_NOT_A_DAY", error: true });
    }
    f
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// Median and scaled MAD (x1.4826) of a reference set; `None` under 3 values.
pub fn robust_stats(reference: &[f64]) -> Option<(f64, f64)> {
    if reference.len() < 3 {
        return None;
    }
    let mut v = reference.to_vec();
    let m = median(&mut v);
    let mut dev: Vec<f64> = reference.iter().map(|x| (x - m).abs()).collect();
    Some((m, 1.4826 * median(&mut dev)))
}

/// MAD outlier test: `value` above median + [`MAD_K`] x MAD of `reference` (same GPU, same key).
/// A zero MAD falls back to 5 % of the median so identical references do not flag everything.
pub fn is_outlier_high(value: f64, reference: &[f64]) -> bool {
    robust_stats(reference).is_some_and(|(m, mad)| value > m + MAD_K * mad.max(m * 0.05))
}

/// Validate and compare the score with a reference set of scores from the same comparability key.
pub fn validate_with_reference(d: &ShareDoc, reference: &[f64]) -> Vec<Finding> {
    let mut f = validate(d);
    if d.result.score.is_some_and(|s| is_outlier_high(s, reference)) {
        f.push(Finding { code: "SCORE_MAD_OUTLIER", error: false });
    }
    f
}

pub fn is_ok(f: &[Finding]) -> bool {
    !f.iter().any(|x| x.error)
}
