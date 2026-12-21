// SPDX-License-Identifier: GPL-3.0-or-later
//! Chart math for the results screen: bar scaling, axis ticks, labels and the
//! frame-time line. Pure numbers; the window code only draws what it returns.

use crate::theme::Rc;

/// A "nice" axis maximum above `v` (1, 2, 2.5, 5 x 10^n), never below 1.
pub fn nice_max(v: f64) -> f64 {
    if !v.is_finite() || v <= 1.0 {
        return 1.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if m * mag >= v {
            return m * mag;
        }
    }
    10.0 * mag
}

/// Axis ticks from 0 to `max` (inclusive), `n` intervals.
pub fn ticks(max: f64, n: usize) -> Vec<f64> {
    (0..=n).map(|i| max * i as f64 / n as f64).collect()
}

pub fn fps_label(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

pub fn ms_label(v: f64) -> String {
    format!("{v:.1} ms")
}

/// One bar: the fill width and the x of the min tick, both in `0..=plot_w`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub fill: i32,
    pub min_x: i32,
}

pub fn scale_x(v: f64, max: f64, plot_w: i32) -> i32 {
    if !(v.is_finite() && max > 0.0) {
        return 0;
    }
    ((v / max).clamp(0.0, 1.0) * f64::from(plot_w)).round() as i32
}

/// Bars for `(median, min)` pairs on one shared axis. Returns the axis maximum too.
pub fn bars(vals: &[(f64, f64)], plot_w: i32) -> (f64, Vec<Bar>) {
    let top = vals.iter().map(|v| v.0.max(v.1)).fold(0.0, f64::max);
    let max = nice_max(top);
    (max, vals.iter().map(|&(m, lo)| Bar { fill: scale_x(m, max, plot_w), min_x: scale_x(lo, max, plot_w) }).collect())
}

fn finite_values(ys: &[f64]) -> Vec<f64> {
    ys.iter().copied().filter(|y| y.is_finite()).collect()
}

/// Map the finite values through `t_of` (0 at the bottom, 1 at the top) onto `r`.
/// Non-finite values are skipped. One value becomes a flat 2-point line across
/// the whole rect so a single-window run still draws; none gives none.
fn line_from(vals: &[f64], t_of: impl Fn(f64) -> f64, r: &Rc) -> Vec<(i32, i32)> {
    let n = vals.len();
    // A rect with no width or height (including a negative one, where bottom < top)
    // has no valid drawing area; clamp() would panic on it.
    if n == 0 || r.w <= 0 || r.h <= 0 {
        return Vec::new();
    }
    let w = r.w.max(0);
    let h = r.h.max(0);
    let y_of = |v: f64| {
        let t = t_of(v).clamp(0.0, 1.0);
        let y = r.bottom() - (t * f64::from(h)).round() as i32;
        y.clamp(r.y, r.bottom())
    };
    if n == 1 {
        let y = y_of(vals[0]);
        return vec![(r.x, y), (r.x + w, y)];
    }
    vals.iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = r.x + ((i as i64 * i64::from(w)) / (n as i64 - 1)) as i32;
            (x, y_of(v))
        })
        .collect()
}

/// Points of a line graph inside `r`, `ys` scaled from 0 to `ymax` (top = ymax).
/// Non-finite values are skipped (nothing is drawn outside the rect); a single
/// value gives a flat 2-point line across the rect; none gives none.
pub fn line_points(ys: &[f64], ymax: f64, r: &Rc) -> Vec<(i32, i32)> {
    let vals = finite_values(ys);
    if !(ymax.is_finite() && ymax > 0.0) {
        // No usable axis: every finite value sits at the bottom (the old clamping rule).
        return line_from(&vals, |_| 0.0, r);
    }
    line_from(&vals, |y| y / ymax, r)
}

/// Like [`line_points`] with an explicit value range: `ymin` is the bottom of
/// `r`, `ymax` the top, so frame-time charts do not have to start at 0. Values
/// outside the range are clamped, non-finite values are skipped, and a single
/// value gives a flat 2-point line across `r`. An invalid range gives no points.
pub fn line_points_range(ys: &[f64], ymin: f64, ymax: f64, r: &Rc) -> Vec<(i32, i32)> {
    if !(ymin.is_finite() && ymax.is_finite() && ymax > ymin) {
        return Vec::new();
    }
    let vals = finite_values(ys);
    let span = ymax - ymin;
    line_from(&vals, |y| (y - ymin) / span, r)
}

/// 0.1.5: a dashed polyline as plain segments: `on` pixels drawn, `off` pixels skipped,
/// measured along the whole line (the pattern runs on across the corners). The p99 line of
/// the frame-time chart used to draw every other segment solid, which did not read as dashed.
pub fn dashes(pts: &[(f32, f32)], on: f32, off: f32) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = Vec::new();
    if on <= 0.0 || off < 0.0 {
        return out;
    }
    // Distance into the current on+off period.
    let mut phase = 0.0f32;
    for w in pts.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        if !len.is_finite() || len <= 0.0 {
            continue;
        }
        let at = |d: f32| (x0 + (x1 - x0) * d / len, y0 + (y1 - y0) * d / len);
        let mut d = 0.0f32;
        while d < len {
            let period_left = if phase < on { on - phase } else { on + off - phase };
            let step = period_left.min(len - d);
            if phase < on {
                out.push((at(d), at(d + step)));
            }
            d += step;
            phase += step;
            if phase >= on + off - 1e-4 {
                phase = 0.0;
            }
        }
    }
    out
}

/// Round a positive step up to 1, 2, 2.5 or 5 times a power of ten.
fn nice_step(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if m * mag >= v {
            return m * mag;
        }
    }
    10.0 * mag
}

/// Y-axis tick values inside `ymin..=ymax` for a plot `pixel_h` pixels tall whose
/// labels need at least `min_gap_px` between them. Ascending (bottom to top);
/// the step is a round number so labels stay readable and never collide.
pub fn y_ticks(ymin: f64, ymax: f64, pixel_h: i32, min_gap_px: i32) -> Vec<f64> {
    if !(ymin.is_finite() && ymax.is_finite()) {
        return Vec::new();
    }
    if ymax <= ymin {
        return vec![ymin];
    }
    if pixel_h <= 0 {
        return Vec::new();
    }
    let gap = min_gap_px.max(1);
    let max_ticks = (pixel_h / gap) as usize + 1;
    if max_ticks <= 1 {
        return vec![ymin];
    }
    let step = nice_step((ymax - ymin) / (max_ticks - 1) as f64);
    let eps = step * 1e-9;
    let k0 = ((ymin - eps) / step).ceil() as i64;
    let k1 = ((ymax + eps) / step).floor() as i64;
    let mut out = Vec::new();
    if k0 <= k1 {
        for k in k0..=k1 {
            let v = ((k as f64 * step) * 1e9).round() / 1e9;
            if v >= ymin - eps && v <= ymax + eps {
                out.push(v);
            }
        }
    }
    if out.is_empty() {
        out.push(ymin);
    }
    out
}

/// One bar of the stutter timeline, in pixels inside the plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TBar {
    pub scene: u32,
    pub x: i32,
    pub w: i32,
    pub h: i32,
}

/// The stutter timeline: `(scene, seconds, stutters per minute)` windows laid end to end across
/// `plot` by time. Returns the axis maximum (stutters per minute, at least 5) and the bars.
pub fn timeline(wins: &[(u32, f64, f64)], plot: &Rc) -> (f64, Vec<TBar>) {
    let total: f64 = wins.iter().map(|w| w.1.max(0.0)).sum();
    let max = nice_max(wins.iter().map(|w| w.2).fold(5.0, f64::max));
    let mut t = 0.0;
    let bars = wins
        .iter()
        .map(|&(scene, secs, per_min)| {
            let x0 = if total > 0.0 { (t / total * f64::from(plot.w)).round() as i32 } else { 0 };
            t += secs.max(0.0);
            let x1 = if total > 0.0 { (t / total * f64::from(plot.w)).round() as i32 } else { 0 };
            TBar { scene, x: plot.x + x0, w: (x1 - x0).max(1), h: scale_x(per_min, max, plot.h) }
        })
        .collect();
    (max, bars)
}

/// L3: the first of `options` (longest first) whose width fits in `avail`; None
/// when none does (the caller then draws the last one with an ellipsis).
pub fn first_fit<'a>(avail: i32, options: &[&'a str], width: &dyn Fn(&str) -> i32) -> Option<&'a str> {
    options.iter().copied().find(|o| width(o) <= avail)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.1.5: the p99 line is really dashed: a two-point line gives several dashes with gaps,
    /// an odd number of points keeps its last segment, and the pattern runs on across corners.
    #[test]
    fn dashes_cut_a_line_into_dashes_with_gaps() {
        let d = dashes(&[(0.0, 0.0), (100.0, 0.0)], 6.0, 4.0);
        assert_eq!(d.len(), 10, "{d:?}");
        assert_eq!(d[0], ((0.0, 0.0), (6.0, 0.0)));
        assert_eq!(d[1].0, (10.0, 0.0));
        let drawn: f32 = d.iter().map(|(a, b)| b.0 - a.0).sum();
        assert!((drawn - 60.0).abs() < 0.01, "{drawn}");
        // Three points (two segments of 5 px): the dash crosses the corner, the last segment is kept.
        let c = dashes(&[(0.0, 0.0), (5.0, 0.0), (5.0, 20.0)], 6.0, 4.0);
        assert_eq!(c[0], ((0.0, 0.0), (5.0, 0.0)));
        assert_eq!(c[1], ((5.0, 0.0), (5.0, 1.0)));
        assert!(c.iter().any(|(a, _)| a.1 >= 15.0), "{c:?}");
        assert!(dashes(&[(1.0, 1.0)], 6.0, 4.0).is_empty());
        assert!(dashes(&[(0.0, 0.0), (10.0, 0.0)], 0.0, 4.0).is_empty());
    }

    #[test]
    fn nice_max_rounds_up_to_round_numbers() {
        assert_eq!(nice_max(0.0), 1.0);
        assert_eq!(nice_max(f64::NAN), 1.0);
        assert_eq!(nice_max(58.0), 100.0);
        assert_eq!(nice_max(48.0), 50.0);
        assert_eq!(nice_max(100.0), 100.0);
        assert_eq!(nice_max(101.0), 200.0);
        assert_eq!(nice_max(7.3), 10.0);
        assert_eq!(nice_max(2.2), 2.5);
    }

    #[test]
    fn bars_share_one_axis_and_clamp() {
        let (max, b) = bars(&[(60.0, 55.0), (30.0, 28.0)], 400);
        assert_eq!(max, 100.0);
        assert_eq!(b[0], Bar { fill: 240, min_x: 220 });
        assert_eq!(b[1], Bar { fill: 120, min_x: 112 });
        assert!(b.iter().all(|x| x.min_x <= x.fill + 40 && x.fill <= 400));
        assert_eq!(scale_x(500.0, 100.0, 400), 400);
        assert_eq!(scale_x(-5.0, 100.0, 400), 0);
        assert_eq!(scale_x(5.0, 0.0, 400), 0);
        assert_eq!(bars(&[], 400).1.len(), 0);
    }

    #[test]
    fn timeline_lays_windows_by_time_and_scales_stutters() {
        let plot = Rc::new(10, 0, 200, 100);
        let (max, b) = timeline(&[(0, 30.0, 0.0), (1, 90.0, 10.0)], &plot);
        assert_eq!(max, 10.0);
        assert_eq!(b[0], TBar { scene: 0, x: 10, w: 50, h: 0 });
        assert_eq!(b[1], TBar { scene: 1, x: 60, w: 150, h: 100 });
        assert!(timeline(&[], &plot).1.is_empty());
        assert_eq!(timeline(&[(0, 0.0, 1.0)], &plot).1[0].w, 1);
    }

    #[test]
    fn ticks_and_labels() {
        assert_eq!(ticks(100.0, 4), vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        assert_eq!(fps_label(72.46), "72.5");
        assert_eq!(fps_label(144.4), "144");
        assert_eq!(ms_label(16.67), "16.7 ms");
    }

    #[test]
    fn line_points_span_the_rect() {
        let r = Rc::new(10, 20, 100, 50);
        let p = line_points(&[0.0, 10.0, 20.0], 20.0, &r);
        assert_eq!(p, vec![(10, 70), (60, 45), (110, 20)]);
        // A 1-value series is a flat 2-point line across the plot: one centred
        // point drew nothing (the blank frame-time chart bug).
        assert_eq!(line_points(&[5.0], 10.0, &r), vec![(10, 45), (110, 45)]);
        assert!(line_points(&[], 10.0, &r).is_empty());
        assert_eq!(line_points(&[99.0], 10.0, &r)[0].1, 20, "clamped to the top");
        assert_eq!(line_points(&[-5.0], 10.0, &r)[0].1, 70, "clamped to the bottom");
    }

    #[test]
    fn line_points_skip_non_finite_and_stay_in_the_rect() {
        let r = Rc::new(10, 20, 100, 50);
        assert!(line_points(&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY], 10.0, &r).is_empty());
        // Only the finite value remains, so it draws as the flat single-value line.
        assert_eq!(line_points(&[f64::NAN, 10.0, f64::INFINITY], 20.0, &r), vec![(10, 45), (110, 45)]);
        let p = line_points(&[f64::NAN, 0.0, 10.0, 20.0, f64::INFINITY], 20.0, &r);
        assert_eq!(p, vec![(10, 70), (60, 45), (110, 20)]);
        for &(x, y) in &p {
            assert!(r.x <= x && x <= r.right() && r.y <= y && y <= r.bottom(), "({x},{y}) outside {r:?}");
        }
        assert_eq!(line_points(&[5.0], f64::NAN, &r), vec![(10, 70), (110, 70)], "no usable axis: flat at the bottom");
    }

    #[test]
    fn line_points_do_not_panic_on_invalid_rects() {
        let negative = Rc::new(10, 20, 100, -50);
        assert!(line_points(&[0.0, 10.0, 20.0], 20.0, &negative).is_empty());
        assert!(line_points(&[5.0], 10.0, &negative).is_empty());
        assert!(line_points(&[5.0], f64::NAN, &negative).is_empty());
        assert!(line_points_range(&[20.0, 40.0], 20.0, 40.0, &negative).is_empty());
        let zero_h = Rc::new(10, 20, 100, 0);
        let zero_w = Rc::new(10, 20, 0, 50);
        assert!(line_points(&[5.0], 10.0, &zero_h).is_empty());
        assert!(line_points(&[5.0], 10.0, &zero_w).is_empty());
    }

    #[test]
    fn line_points_range_scales_between_ymin_and_ymax() {
        let r = Rc::new(10, 20, 100, 50);
        assert_eq!(line_points_range(&[20.0, 30.0, 40.0], 20.0, 40.0, &r), vec![(10, 70), (60, 45), (110, 20)]);
        assert_eq!(line_points_range(&[0.0, 100.0], 20.0, 40.0, &r), vec![(10, 70), (110, 20)], "clamped to the range");
        assert_eq!(line_points_range(&[30.0], 20.0, 40.0, &r), vec![(10, 45), (110, 45)], "single value is a flat line");
        assert!(line_points_range(&[], 20.0, 40.0, &r).is_empty());
        assert!(line_points_range(&[30.0], 40.0, 40.0, &r).is_empty(), "zero-height range has no usable mapping");
        assert!(line_points_range(&[30.0], 40.0, 20.0, &r).is_empty());
        assert!(line_points_range(&[30.0], f64::NAN, 40.0, &r).is_empty());
    }

    #[test]
    fn y_ticks_keep_the_minimum_pixel_gap() {
        let h = 200;
        let gap = 24;
        let ts = y_ticks(0.0, 100.0, h, gap);
        assert_eq!(ts, vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        for w in ts.windows(2) {
            let px = (w[1] - w[0]) / 100.0 * h as f64;
            assert!(px >= gap as f64 - 1e-9, "{} -> {} = {px} px", w[0], w[1]);
        }
        // Free-like ranges still give round steps.
        assert_eq!(y_ticks(0.0, 40.0, 100, 24), vec![0.0, 10.0, 20.0, 30.0, 40.0]);
        assert_eq!(y_ticks(15.0, 40.0, 100, 24), vec![20.0, 30.0, 40.0]);
        // Too little room for two labels: a single tick, never a collision.
        assert_eq!(y_ticks(0.0, 100.0, 20, 30), vec![0.0]);
        assert_eq!(y_ticks(0.0, 100.0, 50, 30), vec![0.0, 100.0]);
        assert!(y_ticks(f64::NAN, 1.0, 100, 20).is_empty());
        assert!(y_ticks(0.0, 1.0, 0, 20).is_empty());
        assert_eq!(y_ticks(5.0, 5.0, 100, 20), vec![5.0]);
    }

    #[test]
    fn first_fit_prefers_the_longest_that_fits() {
        let w = |s: &str| s.len() as i32 * 7;
        assert_eq!(first_fit(150, &["Busy: 14 peds, 1 vehicle", "14 peds, 1 veh"], &w), Some("14 peds, 1 veh"));
        assert_eq!(first_fit(300, &["Busy: 14 peds, 1 vehicle", "14 peds, 1 veh"], &w), Some("Busy: 14 peds, 1 vehicle"));
        assert_eq!(first_fit(20, &["Busy: 14 peds, 1 vehicle", "14 peds, 1 veh"], &w), None);
    }
}
