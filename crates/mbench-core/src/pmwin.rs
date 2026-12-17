// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-8 MO-2 (SECMO-13/14/15): per-window frame-time statistics of one
//! Director run, cut from the private PresentMon series on QPC time.
//!
//! Pure data in, numbers out: no file, no process, no path. A window is the
//! Director's `WINDOW` line (`qpc0_ms` = the absolute QPC ms of
//! `MEASURE_OPEN`, `qpc_ms` = its QPC length); the cut is
//! `[qpc0 + 1 s, qpc0 + qpc_ms - 1 s]` (the same 1 s edges as the meter cut).
//! A window the capture does not fully cover is `PM_WINDOW_UNCOVERED` with no
//! partial statistics.
//!
//! Two bases, never mixed (SECMO-15): `rendered` = `Application` rows with
//! their `MsBetweenAppStart`; `displayed` = displayed rows of any kind with
//! their `MsBetweenDisplayChange`. The first row of a window only closes the
//! interval that began before the window, so its interval is dropped.
//!
//! Low-fps method (declared in the output): `low1_fps = 1000 / p99` and
//! `low01_fps = 1000 / p99.9` of the interval list, percentiles by nearest
//! rank on the ascending list.

use crate::pm::{PmSeries, PresentModeKind};
use serde::Serialize;

/// Schema id of the typed, numbers-only output.
pub const PMWIN_SCHEMA: &str = "mbench-pmwindows/1";
/// The 1 s edge trimmed from both ends of a window (as the meter cut).
pub const EDGE_MS: f64 = 1000.0;
/// E7 / SECMO-15: the meter and PresentMon rendered fps must agree within 1 %.
pub const METER_DISAGREE_PCT: f64 = 1.0;
/// Hitch thresholds (ms).
pub const HITCH_50_MS: f64 = 50.0;
pub const HITCH_100_MS: f64 = 100.0;
/// S5: a frame is GPU-bound when `MsGPUBusy` is at least this share of its frame time.
pub const GPU_BOUND_FRAC: f64 = 0.95;
/// The declared basis of the low-fps numbers.
pub const LOW_METHOD: &str = "low1 = 1000/p99, low01 = 1000/p99.9 of frame times, nearest rank";

/// Status codes of one window (closed set).
pub const OK: &str = "OK";
pub const UNCOVERED: &str = "PM_WINDOW_UNCOVERED";
pub const NO_QPC: &str = "PM_WINDOW_NO_QPC";
pub const NO_FRAMES: &str = "PM_WINDOW_NO_FRAMES";

/// One Director window (from the raw `WINDOW` line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSpec {
    pub scene: u32,
    /// Absolute QPC ms of `MEASURE_OPEN`; `None` for a log of an older Director.
    pub qpc0_ms: Option<u64>,
    pub qpc_ms: u64,
}

/// Statistics of one basis in one window (numbers only).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Basis {
    /// Rows of the basis inside the window.
    pub frames: u64,
    /// Frame-time intervals used (frames minus the first row; `NA` skipped).
    pub intervals: u64,
    pub avg_fps: f64,
    pub low1_fps: f64,
    pub low01_fps: f64,
    pub p50_ms: f64,
    /// R32 M1: frame-time percentile bands (p90, p95, p99.9; p50 and p99 are above).
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub longest_ms: f64,
    /// R32 M1: fps of the longest (slowest) frame in the window, `1000 / longest_ms`.
    pub min_frame_fps: f64,
    /// R32 M2: worst 1-second average fps over sliding 1 s windows of the base's rows;
    /// `None` when the window spans under 1 s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_1s_fps: Option<f64>,
    /// R32 M1: share (percent) of the window's intervals over 33 ms and over 50 ms.
    pub pct_gt_33ms: f64,
    pub pct_gt_50ms: f64,
    pub hitch_50: u64,
    pub hitch_100: u64,
    /// S5: share (percent) of the window's rendered intervals whose GPU busy time was at least
    /// [`GPU_BOUND_FRAC`] of the frame time. `None` without `MsGPUBusy` data (rendered basis only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_bound_pct: Option<f64>,
}

/// A-22: the share (percent, one decimal) of a window's rendered rows per `PresentMode`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ModeShare {
    pub mode: PresentModeKind,
    pub pct: f64,
}

/// One window's result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowResult {
    pub scene: u32,
    /// A-22: PresentMode mix of the window's rendered rows, largest first; empty without the column.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub present_modes: Vec<ModeShare>,
    pub status: &'static str,
    pub rendered: Option<Basis>,
    pub displayed: Option<Basis>,
    /// The meter's mean fps of the same window, when supplied.
    pub meter_fps: Option<f64>,
    /// `|meter - rendered avg| / rendered avg`, percent.
    pub meter_delta_pct: Option<f64>,
    /// `meter_delta_pct > METER_DISAGREE_PCT`.
    pub meter_disagree: bool,
}

/// The whole cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub low_method: &'static str,
    /// Run-level flags (`PM_QPC_FREQ_ASSUMED` when the capture's QPC frequency was assumed).
    pub flags: Vec<&'static str>,
    pub windows: Vec<WindowResult>,
}

fn rank(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let i = ((p * n as f64).ceil() as usize).clamp(1, n) - 1;
    sorted[i]
}

/// R32 M2: the worst 1-second average fps ("1 s low") over sliding 1 s
/// windows of frame present-start times (ms). Counts frames in each half-open
/// `[t, t + 1000 ms)` window starting at a frame time, over starts that have a
/// full second of data to their right; `None` under two frames or under 1 s
/// of data.
pub fn low_1s_fps(times: &[f64]) -> Option<f64> {
    let mut ts: Vec<f64> = times.iter().copied().filter(|t| t.is_finite()).collect();
    if ts.len() < 2 {
        return None;
    }
    ts.sort_by(f64::total_cmp);
    let last = *ts.last()?;
    let mut best: Option<f64> = None;
    let mut j = 0usize;
    for (i, &start) in ts.iter().enumerate() {
        if last - start < 1000.0 {
            break;
        }
        while j < ts.len() && ts[j] < start + 1000.0 {
            j += 1;
        }
        let count = j.saturating_sub(i);
        if count > 0 {
            let fps = count as f64;
            best = Some(best.map_or(fps, |b: f64| b.min(fps)));
        }
    }
    best
}

/// Statistics of an interval list; `None` when empty or degenerate. `times`
/// are the basis's frame present-start times (absolute ms) for the 1 s low.
fn basis(frames: u64, mut ft: Vec<f64>, times: &[f64]) -> Option<Basis> {
    ft.retain(|v| v.is_finite() && *v > 0.0);
    if ft.is_empty() {
        return None;
    }
    let n = ft.len();
    let sum: f64 = ft.iter().sum();
    ft.sort_by(f64::total_cmp);
    let (p50, p90, p95, p99, p999) = (rank(&ft, 0.5), rank(&ft, 0.90), rank(&ft, 0.95), rank(&ft, 0.99), rank(&ft, 0.999));
    let longest = ft[n - 1];
    let pct = |limit: f64| 100.0 * ft.iter().filter(|v| **v > limit).count() as f64 / n as f64;
    Some(Basis {
        frames,
        intervals: n as u64,
        avg_fps: 1000.0 * n as f64 / sum,
        low1_fps: 1000.0 / p99,
        low01_fps: 1000.0 / p999,
        p50_ms: p50,
        p90_ms: p90,
        p95_ms: p95,
        p99_ms: p99,
        p999_ms: p999,
        longest_ms: longest,
        min_frame_fps: 1000.0 / longest,
        low_1s_fps: low_1s_fps(times),
        pct_gt_33ms: pct(33.0),
        pct_gt_50ms: pct(HITCH_50_MS),
        hitch_50: ft.iter().filter(|v| **v > HITCH_50_MS).count() as u64,
        hitch_100: ft.iter().filter(|v| **v > HITCH_100_MS).count() as u64,
        gpu_bound_pct: None,
    })
}

/// Cut `series` to every window. `Err(NO_QPC)` when the series has no
/// absolute QPC origin (a non-QPC time column): nothing can be aligned.
pub fn cut(series: &PmSeries, windows: &[WindowSpec]) -> Result<Report, &'static str> {
    let q0 = series.qpc0_ms.ok_or(NO_QPC)?;
    let abs = |t: f64| q0 + t;
    let first = series.frames.iter().map(|f| abs(f.t_ms)).fold(f64::INFINITY, f64::min);
    let last = series.frames.iter().map(|f| abs(f.t_ms)).fold(f64::NEG_INFINITY, f64::max);
    let mut out = Vec::new();
    for w in windows {
        let mut r = WindowResult { scene: w.scene, present_modes: Vec::new(), status: OK, rendered: None, displayed: None, meter_fps: None, meter_delta_pct: None, meter_disagree: false };
        let Some(w0) = w.qpc0_ms else {
            r.status = NO_QPC;
            out.push(r);
            continue;
        };
        let (lo, hi) = (w0 as f64 + EDGE_MS, w0 as f64 + w.qpc_ms as f64 - EDGE_MS);
        if hi <= lo || !first.is_finite() || first > lo || last < hi {
            r.status = UNCOVERED;
            out.push(r);
            continue;
        }
        let (mut rf, mut df) = (0u64, 0u64);
        let (mut rft, mut dft) = (Vec::new(), Vec::new());
        let (mut rtimes, mut dtimes) = (Vec::new(), Vec::new());
        let (mut bound, mut busy_n) = (0u64, 0u64);
        let mut modes: std::collections::BTreeMap<PresentModeKind, u64> = std::collections::BTreeMap::new();
        for f in series.frames.iter().filter(|f| (lo..=hi).contains(&abs(f.t_ms))) {
            if f.kind == crate::pm::FrameKind::Application {
                if let Some(m) = f.present_mode {
                    *modes.entry(m).or_default() += 1;
                }
                rtimes.push(abs(f.t_ms));
                if rf > 0 {
                    rft.extend(f.between_app_start_ms);
                    if let (Some(ft), Some(g)) = (f.between_app_start_ms.filter(|v| v.is_finite() && *v > 0.0), f.gpu_busy_ms.filter(|v| v.is_finite() && *v >= 0.0)) {
                        busy_n += 1;
                        bound += u64::from(g >= GPU_BOUND_FRAC * ft);
                    }
                }
                rf += 1;
            }
            if f.displayed {
                dtimes.push(abs(f.t_ms));
                if df > 0 {
                    dft.extend(f.between_display_change_ms);
                }
                df += 1;
            }
        }
        let total: u64 = modes.values().sum();
        if total > 0 {
            let mut v: Vec<ModeShare> = modes.into_iter().map(|(mode, n)| ModeShare { mode, pct: (1000.0 * n as f64 / total as f64).round() / 10.0 }).collect();
            v.sort_by(|a, b| b.pct.total_cmp(&a.pct));
            r.present_modes = v;
        }
        r.rendered = basis(rf, rft, &rtimes);
        if let Some(b) = r.rendered.as_mut() {
            b.gpu_bound_pct = (busy_n > 0).then(|| 100.0 * bound as f64 / busy_n as f64);
        }
        r.displayed = basis(df, dft, &dtimes);
        if r.rendered.is_none() && r.displayed.is_none() {
            r.status = NO_FRAMES;
        }
        out.push(r);
    }
    Ok(Report { schema: PMWIN_SCHEMA, low_method: LOW_METHOD, flags: Vec::new(), windows: out })
}

/// The coverage facts of one window, for the diagnostics of a window without
/// statistics. Both clocks are QPC (the capture's `TimeInQPC` origin and the
/// Director's `qpc0_ms`), so no offset is applied: every time here is ms
/// relative to the window's `MEASURE_OPEN`. The cut needs the capture's first
/// frame at or before `EDGE_MS` and its last frame at or after
/// `window_ms - EDGE_MS`. Relative times only (absolute QPC is uptime).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Coverage {
    pub scene: u32,
    pub status: &'static str,
    /// The window's QPC length (ms).
    pub window_ms: u64,
    /// The capture's first and last kept frame; `None` without frames or
    /// without a QPC time on either side.
    pub capture_first_ms: Option<f64>,
    pub capture_last_ms: Option<f64>,
}

/// The coverage facts of every window of `report` (same order as `windows`).
pub fn coverage(series: &PmSeries, windows: &[WindowSpec], report: &Report) -> Vec<Coverage> {
    let ends = series.qpc0_ms.and_then(|q0| {
        let first = series.frames.iter().map(|f| f.t_ms).fold(f64::INFINITY, f64::min);
        let last = series.frames.iter().map(|f| f.t_ms).fold(f64::NEG_INFINITY, f64::max);
        (first.is_finite() && last.is_finite()).then_some((q0 + first, q0 + last))
    });
    windows
        .iter()
        .zip(&report.windows)
        .map(|(w, r)| {
            let rel = w.qpc0_ms.zip(ends).map(|(w0, (a, b))| (a - w0 as f64, b - w0 as f64));
            Coverage { scene: w.scene, status: r.status, window_ms: w.qpc_ms, capture_first_ms: rel.map(|x| x.0), capture_last_ms: rel.map(|x| x.1) }
        })
        .collect()
}

impl Report {
    /// SECMO-15: compare each window's rendered average with the meter's
    /// mean fps of the same scene; more than [`METER_DISAGREE_PCT`] apart sets
    /// `meter_disagree`. A scene without a meter value is left untouched.
    pub fn apply_meter(&mut self, meter: &[(u32, f64)]) {
        for w in &mut self.windows {
            let (Some(b), Some((_, m))) = (&w.rendered, meter.iter().find(|(s, _)| *s == w.scene)) else { continue };
            if !m.is_finite() || b.avg_fps <= 0.0 {
                continue;
            }
            let d = (m - b.avg_fps).abs() / b.avg_fps * 100.0;
            w.meter_fps = Some(*m);
            w.meter_delta_pct = Some(d);
            w.meter_disagree = d > METER_DISAGREE_PCT;
        }
    }

    /// One numbers-only line per window.
    pub fn human(&self) -> String {
        let mut o = String::new();
        if !self.flags.is_empty() {
            o.push_str(&format!("pm flags: {}\n", self.flags.join(", ")));
        }
        for w in &self.windows {
            o.push_str(&format!("pm window {}: {}", w.scene, w.status));
            if let Some(b) = &w.rendered {
                o.push_str(&format!(
                    "; rendered {} frames avg {:.2} fps low1 {:.2} low01 {:.2} p50 {:.2} ms p90 {:.2} ms p95 {:.2} ms p99 {:.2} ms p99.9 {:.2} ms min-frame {:.2} fps >33ms {:.2}% >50ms {:.2}% 1s-low {} longest {:.2} ms hitch>50 {} hitch>100 {}",
                    b.frames,
                    b.avg_fps,
                    b.low1_fps,
                    b.low01_fps,
                    b.p50_ms,
                    b.p90_ms,
                    b.p95_ms,
                    b.p99_ms,
                    b.p999_ms,
                    b.min_frame_fps,
                    b.pct_gt_33ms,
                    b.pct_gt_50ms,
                    b.low_1s_fps.map_or("n/a".to_string(), |v| format!("{v:.2}")),
                    b.longest_ms,
                    b.hitch_50,
                    b.hitch_100
                ));
            }
            if let Some(b) = &w.displayed {
                o.push_str(&format!(
                    "; displayed {} frames avg {:.2} fps low1 {:.2} low01 {:.2} p99 {:.2} ms p99.9 {:.2} ms min-frame {:.2} fps 1s-low {}",
                    b.frames,
                    b.avg_fps,
                    b.low1_fps,
                    b.low01_fps,
                    b.p99_ms,
                    b.p999_ms,
                    b.min_frame_fps,
                    b.low_1s_fps.map_or("n/a".to_string(), |v| format!("{v:.2}"))
                ));
            }
            if let Some(d) = w.meter_delta_pct {
                o.push_str(&format!("; meter delta {:.2}%{}", d, if w.meter_disagree { " DISAGREE" } else { "" }));
            }
            o.push('\n');
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pm::{FrameKind, PmFrame};

    fn fr(kind: FrameKind, t: f64, app: Option<f64>, disp: Option<f64>) -> PmFrame {
        PmFrame { kind, t_ms: t, between_presents_ms: None, displayed: disp.is_some(), between_display_change_ms: disp, until_displayed_ms: None, between_app_start_ms: app, gpu_busy_ms: None, present_mode: None }
    }

    /// Application rows every 20 ms (50 fps) for 30 s at absolute 100000 ms,
    /// one 120 ms hitch, plus a generated row between each (displayed 100 fps).
    fn series() -> PmSeries {
        let mut frames = Vec::new();
        let mut t = 0.0;
        let mut k = 0;
        while t <= 30_000.0 {
            let gap = if k == 1000 { 120.0 } else { 20.0 };
            frames.push(fr(FrameKind::Application, t, Some(gap), Some(gap / 2.0)));
            frames.push(fr(FrameKind::IntelXefg, t + gap / 2.0, None, Some(gap / 2.0)));
            t += gap;
            k += 1;
        }
        PmSeries { frames, rendered_ms: vec![], displayed_ms: vec![], qpc0_ms: Some(100_000.0), chains: vec![] }
    }

    #[test]
    fn present_mode_mix_per_window() {
        use crate::pm::PresentModeKind as K;
        let mut s = series();
        for (i, f) in s.frames.iter_mut().filter(|f| f.kind == crate::pm::FrameKind::Application).enumerate() {
            f.present_mode = Some(if i % 4 == 0 { K::ComposedFlip } else { K::IndependentFlip });
        }
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        let m = &r.windows[0].present_modes;
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].mode, K::IndependentFlip);
        assert!((m[0].pct - 75.0).abs() < 0.6 && (m[1].pct - 25.0).abs() < 0.6, "{m:?}");
        // No column: no mix.
        assert!(cut(&series(), &[w(0, Some(105_000), 10_000)]).unwrap().windows[0].present_modes.is_empty());
    }

    #[test]
    fn present_mode_tokens_fold() {
        use crate::pm::PresentModeKind as K;
        assert_eq!(K::from_token("Hardware: Independent Flip"), Some(K::IndependentFlip));
        assert_eq!(K::from_token("Hardware Composed: Independent Flip"), Some(K::IndependentFlip));
        assert_eq!(K::from_token("Hardware: Legacy Flip"), Some(K::LegacyFlip));
        assert_eq!(K::from_token("Composed: Flip"), Some(K::ComposedFlip));
        assert_eq!(K::from_token("Composed: Copy with GPU GDI"), Some(K::Copy));
        assert_eq!(K::from_token("Unknown"), None);
    }

    fn w(s: u32, q0: Option<u64>, ms: u64) -> WindowSpec {
        WindowSpec { scene: s, qpc0_ms: q0, qpc_ms: ms }
    }

    #[test]
    fn exact_counts_and_stats_on_qpc_time() {
        let s = series();
        // The window [105000, 115000] is cut as [106000, 114000].
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        let x = &r.windows[0];
        assert_eq!(x.status, OK);
        let b = x.rendered.as_ref().unwrap();
        // Rows at 20 ms steps from t=0: absolute 100000 + 20k; the hitch at k=1000
        // shifts rows after it by +100 ms, so count by brute force from the series.
        let want: Vec<&PmFrame> = s.frames.iter().filter(|f| f.kind == FrameKind::Application && (106_000.0..=114_000.0).contains(&(100_000.0 + f.t_ms))).collect();
        assert_eq!(b.frames, want.len() as u64);
        assert_eq!(b.intervals, b.frames - 1);
        // The hitch row (t = 20000 + 120 = ...) lies at absolute 120100+: outside; all 20 ms here.
        assert!((b.avg_fps - 50.0).abs() < 1e-9 && (b.p50_ms - 20.0).abs() < 1e-9 && (b.low1_fps - 50.0).abs() < 1e-9);
        assert_eq!((b.hitch_50, b.hitch_100), (0, 0));
        let d = x.displayed.as_ref().unwrap();
        assert!((d.avg_fps - 100.0).abs() < 1e-9, "displayed basis is separate: {d:?}");
        assert!(d.frames > b.frames);
    }

    #[test]
    fn hitches_longest_and_lows() {
        let s = series();
        // The 120 ms frame sits at t = 1000*20 = 20000 ms -> absolute 120000.
        let r = cut(&s, &[w(1, Some(115_000), 10_000)]).unwrap();
        let b = r.windows[0].rendered.as_ref().unwrap();
        assert_eq!((b.hitch_50, b.hitch_100), (1, 1));
        assert!((b.longest_ms - 120.0).abs() < 1e-9);
        // 1 of ~400 intervals is 120 ms: p99 is still 20 ms (nearest rank), p99.9 is 120.
        assert!((b.p99_ms - 20.0).abs() < 1e-9 && (b.low01_fps - 1000.0 / 120.0).abs() < 1e-9, "{b:?}");
    }

    #[test]
    fn uncovered_windows_have_no_partial_stats() {
        let s = series();
        // Capture ends at absolute ~130000: a window to 135000 is uncovered; so is one before the start.
        let r = cut(&s, &[w(0, Some(125_000), 10_000), w(1, Some(95_000), 10_000), w(2, Some(110_000), 1_500), w(3, None, 10_000)]).unwrap();
        assert_eq!(r.windows[0].status, UNCOVERED);
        assert_eq!(r.windows[1].status, UNCOVERED);
        assert_eq!(r.windows[2].status, UNCOVERED, "shorter than the two 1 s edges");
        assert_eq!(r.windows[3].status, NO_QPC);
        assert!(r.windows.iter().all(|x| x.rendered.is_none() && x.displayed.is_none()));
        // Edge case: exactly covered.
        let last = s.frames.iter().map(|f| f.t_ms).fold(0.0, f64::max);
        let ok = cut(&s, &[w(0, Some(100_000), (last as u64) + 1000)]).unwrap();
        assert_eq!(ok.windows[0].status, OK);
    }

    #[test]
    fn gpu_bound_share_counts_frames_at_95_percent_busy() {
        let mut s = series();
        // 20 ms frames: every 4th Application row is GPU-bound (19 ms busy), the rest 5 ms.
        for (k, f) in s.frames.iter_mut().filter(|f| f.kind == FrameKind::Application).enumerate() {
            f.gpu_busy_ms = Some(if k % 4 == 0 { 19.0 } else { 5.0 });
        }
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        let p = r.windows[0].rendered.as_ref().unwrap().gpu_bound_pct.unwrap();
        assert!((p - 25.0).abs() < 1.0, "{p}");
        // No GPU busy data: no field at all.
        let r = cut(&series(), &[w(0, Some(105_000), 10_000)]).unwrap();
        assert!(r.windows[0].rendered.as_ref().unwrap().gpu_bound_pct.is_none());
        assert!(!serde_json::to_string(&r).unwrap().contains("gpu_bound"));
    }

    #[test]
    fn a_series_without_qpc_origin_cannot_be_cut() {
        let mut s = series();
        s.qpc0_ms = None;
        assert_eq!(cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap_err(), NO_QPC);
    }

    #[test]
    fn meter_disagreement_uses_one_percent() {
        let s = series();
        let mut r = cut(&s, &[w(0, Some(105_000), 10_000), w(1, Some(107_000), 10_000)]).unwrap();
        r.apply_meter(&[(0, 50.4), (1, 51.0)]);
        // 50.4 vs 50.0 = 0.8 %: agrees; 51.0 = 2 %: flagged.
        assert!(!r.windows[0].meter_disagree && r.windows[1].meter_disagree);
        assert!((r.windows[1].meter_delta_pct.unwrap() - 2.0).abs() < 1e-6);
        r.apply_meter(&[(0, 50.6)]);
        assert!(r.windows[0].meter_disagree, "1.2 % is over the threshold");
        assert!(r.human().contains("DISAGREE"));
    }

    #[test]
    fn output_is_numbers_only() {
        let s = series();
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        let j = serde_json::to_string(&r).unwrap();
        assert!(j.contains("mbench-pmwindows/1") && !j.contains("qpc") && !j.contains("100000"), "{j}");
    }

    #[test]
    fn m1_percentile_bands_and_over_threshold_shares() {
        let s = series();
        // Clean 20 ms stream window: every percentile is 20 ms, no frame over 33 ms.
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        let b = r.windows[0].rendered.as_ref().unwrap();
        assert!((b.p50_ms - 20.0).abs() < 1e-9 && (b.p90_ms - 20.0).abs() < 1e-9 && (b.p95_ms - 20.0).abs() < 1e-9);
        assert!((b.p99_ms - 20.0).abs() < 1e-9 && (b.p999_ms - 20.0).abs() < 1e-9);
        assert!((b.min_frame_fps - 50.0).abs() < 1e-9 && (b.pct_gt_33ms - 0.0).abs() < 1e-9 && (b.pct_gt_50ms - 0.0).abs() < 1e-9);
        // The window with the 120 ms hitch: p99.9 and longest catch it, p99 stays 20 ms by nearest rank.
        let r = cut(&s, &[w(1, Some(115_000), 10_000)]).unwrap();
        let h = r.windows[0].rendered.as_ref().unwrap();
        assert!((h.p99_ms - 20.0).abs() < 1e-9 && (h.p999_ms - 120.0).abs() < 1e-9, "{h:?}");
        assert!((h.min_frame_fps - 1000.0 / 120.0).abs() < 1e-9);
        let n = h.intervals as f64;
        assert!((h.pct_gt_33ms - 100.0 / n).abs() < 1e-9 && (h.pct_gt_50ms - 100.0 / n).abs() < 1e-9, "{h:?}");
        // A 40 ms stream: 90/95/99/99.9 all 40 ms, every frame over 33 ms, none over 50 ms.
        let frames: Vec<PmFrame> = (0..200).map(|i| fr(FrameKind::Application, i as f64 * 40.0, (i > 0).then_some(40.0), Some(40.0))).collect();
        let slow = PmSeries { frames, rendered_ms: vec![], displayed_ms: vec![], qpc0_ms: Some(100_000.0), chains: vec![] };
        let r = cut(&slow, &[w(0, Some(100_500), 5_000)]).unwrap();
        let b = r.windows[0].rendered.as_ref().unwrap();
        assert!((b.p90_ms - 40.0).abs() < 1e-9 && (b.pct_gt_33ms - 100.0).abs() < 1e-9 && b.pct_gt_50ms.abs() < 1e-9);
    }

    #[test]
    fn m2_worst_one_second_average_fps() {
        assert_eq!(low_1s_fps(&[]), None);
        assert_eq!(low_1s_fps(&[0.0]), None);
        assert_eq!(low_1s_fps(&[0.0, 999.0]), None, "less than one second");
        assert_eq!(low_1s_fps(&[0.0, 1000.0]), Some(1.0));
        // 60 fps for 5 s, with one 200 ms stall: the worst 1 s window loses four frames.
        let mut ts: Vec<f64> = (0..300).map(|i| i as f64 * 1000.0 / 60.0).collect();
        for t in ts.iter_mut().skip(120) {
            *t += 200.0;
        }
        let low = low_1s_fps(&ts).unwrap();
        assert!((45.0..60.0).contains(&low), "worst 1 s fps {low}");
        // Steady 30 fps gives 30.
        let steady: Vec<f64> = (0..150).map(|i| i as f64 * 1000.0 / 30.0).collect();
        assert_eq!(low_1s_fps(&steady), Some(30.0));
        // The cut reports it for both bases; a window with too few frames has none.
        let s = series();
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        assert!((r.windows[0].rendered.as_ref().unwrap().low_1s_fps.unwrap() - 50.0).abs() < 1e-6);
        assert!((r.windows[0].displayed.as_ref().unwrap().low_1s_fps.unwrap() - 100.0).abs() < 1e-6);
    }

    #[test]
    fn empty_or_short_bases_give_no_stats() {
        // Covered window with no rows inside it: NO_FRAMES, no basis.
        let mut s = series();
        s.frames.retain(|f| f.t_ms < 1000.0 || f.t_ms > 19_000.0);
        let r = cut(&s, &[w(0, Some(105_000), 10_000)]).unwrap();
        assert_eq!(r.windows[0].status, NO_FRAMES);
        assert!(r.windows[0].rendered.is_none() && r.windows[0].displayed.is_none());
        // A short time list has no 1 s low.
        assert_eq!(low_1s_fps(&[0.0, 500.0]), None);
    }
}
