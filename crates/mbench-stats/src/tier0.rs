// SPDX-License-Identifier: GPL-3.0-or-later
//! Formula 1: Tier-0 scene rendered fps of one launch, from meter windows.
//!
//! **Window rule (PV3-S3-2).** Every scene statistic (rfps, coverage,
//! SHORT_WINDOW's fully-inside count, FRAMES_300, NO_FRAME_COUNT, FRAME_10S,
//! CAPPED, the median and the VRAM figures) uses windows that are
//! `in_world && !in_break` only: in-world windows outside reported scene
//! breaks. In-world windows that are in a break are counted in
//! `excluded_in_break`. Event-based reasons (VRAM budget, shader compile) use
//! the scene's time range, not the window filter.
//!
//! A window spans `[t_end − dt, t_end]` with `dt = n·1000/fps` ms (S2 `dt_ms`).

use crate::reason::Code;
use mbench_core::{LogEvent, LogEventKind, MeterWindow};

/// Gate thresholds (formula 1).
pub const MIN_COVERAGE: f64 = 0.90;
pub const MIN_SCENE_MS: f64 = 45_000.0;
pub const MIN_FULL_WINDOWS: u32 = 6;
pub const MIN_FRAMES: f64 = 300.0;
pub const FRAME_10S_MS: f64 = 10_000.0;
pub const SHADER_WAIT_MS: u32 = 100;
/// CAPPED: more than this share of scene window time within CAP_TOL of the selected interval.
pub const CAP_SHARE: f64 = 0.5;
pub const CAP_TOL: f64 = 0.03;
/// WINDOWS_OVERLAP tolerance: 1 ms plus 1 % of the shorter window. `dt` is
/// rebuilt from `n / fps` with fps printed to 0.1 and `t_end` is the log line's
/// time, so contiguous real windows overlap by up to ~0.25 % of dt (12 ms on
/// the 12-09 log). A duplicated or merged window overlaps by ~100 %.
pub const OVERLAP_ABS_MS: f64 = 1.0;
pub const OVERLAP_REL: f64 = 0.01;
/// Coverage above this means the counted windows overlap each other in time
/// (`Σ o > e − s` is only possible when spans overlap); [`measure`] then
/// raises WINDOWS_OVERLAP (H) for the scene. Contiguous real windows reach
/// ~1.0025 from reconstruction error.
pub const MAX_COVERAGE: f64 = 1.05;

fn dt_ms(w: &MeterWindow) -> Option<f64> {
    w.n_frames.map(|n| f64::from(n) * 1000.0 / w.fps)
}

/// What one launch measured over one scene.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneMeasure {
    /// `Σ f·n / Σ f·dt` (fps); `None` when `Σ f·dt = 0`.
    pub rfps: Option<f64>,
    /// `Σ o / (e − s)`.
    pub coverage: f64,
    /// Median window fps of the fully-inside windows.
    pub median_window_fps: Option<f64>,
    /// `Σ f·n` (weighted frames) and `Σ f·dt` in seconds.
    pub frames: f64,
    pub seconds: f64,
    /// Counted windows that overlap the scene / lie fully inside it.
    pub windows: u32,
    pub fully_inside: u32,
    /// In-world windows overlapping the scene that were left out because they are in a break.
    pub excluded_in_break: u32,
    pub min_budget_mb: Option<u32>,
    pub peak_used_mb: Option<u32>,
    /// TIME_COVERAGE, SHORT_WINDOW, FRAMES_300, NO_FRAME_COUNT, FRAME_10S, CAPPED,
    /// WINDOWS_OVERLAP (coverage above [`MAX_COVERAGE`]).
    pub codes: Vec<Code>,
}

/// Measure scene `[s, e]` (log ms, `e > s`) over one launch's windows.
/// `selected_interval_ms` is the frame-rate cap's interval for CAPPED.
pub fn measure(ws: &[MeterWindow], s: f64, e: f64, selected_interval_ms: Option<f64>) -> SceneMeasure {
    let (mut sum_fn, mut sum_fdt, mut sum_o) = (0.0f64, 0.0f64, 0.0f64);
    let (mut windows, mut fully, mut excluded) = (0u32, 0u32, 0u32);
    let (mut no_count, mut frame_10s) = (false, false);
    let (mut cap_time, mut cap_hit) = (0.0f64, 0.0f64);
    let mut fps_full: Vec<f64> = Vec::new();
    let (mut min_budget, mut peak_used) = (None::<u32>, None::<u32>);
    for w in ws.iter().filter(|w| w.in_world) {
        let t_end = w.t_end_ms as f64;
        let Some(dt) = dt_ms(w) else {
            // No frame count: the window cannot be placed; it "overlaps" when it ends inside.
            if t_end >= s && t_end <= e && !w.in_break {
                no_count = true;
            }
            continue;
        };
        let start = t_end - dt;
        let o = (e.min(t_end) - s.max(start)).max(0.0);
        if o <= 0.0 {
            continue;
        }
        if w.in_break {
            excluded += 1;
            continue;
        }
        let f = o / dt;
        windows += 1;
        sum_fn += f * f64::from(w.n_frames.unwrap_or(0));
        sum_fdt += f * dt;
        sum_o += o;
        if start >= s && t_end <= e {
            fully += 1;
            fps_full.push(w.fps);
        }
        if w.iv.as_ref().is_some_and(|iv| iv.longest >= FRAME_10S_MS) {
            frame_10s = true;
        }
        if let Some(sel) = selected_interval_ms {
            cap_time += o;
            if (w.ms_per_frame - sel).abs() <= CAP_TOL * sel {
                cap_hit += o;
            }
        }
        if let Some(v) = w.vram {
            min_budget = Some(min_budget.map_or(v.local_budget_mb, |m| m.min(v.local_budget_mb)));
            peak_used = Some(peak_used.map_or(v.local_used_mb, |m| m.max(v.local_used_mb)));
        }
    }
    let coverage = sum_o / (e - s);
    let mut codes = Vec::new();
    if coverage < MIN_COVERAGE {
        codes.push(Code::TimeCoverage);
    }
    if coverage > MAX_COVERAGE {
        codes.push(Code::WindowsOverlap);
    }
    if e - s < MIN_SCENE_MS || fully < MIN_FULL_WINDOWS {
        codes.push(Code::ShortWindow);
    }
    if sum_fn < MIN_FRAMES {
        codes.push(Code::Frames300);
    }
    if no_count {
        codes.push(Code::NoFrameCount);
    }
    if frame_10s {
        codes.push(Code::Frame10s);
    }
    if cap_time > 0.0 && cap_hit / cap_time > CAP_SHARE {
        codes.push(Code::Capped);
    }
    fps_full.sort_by(f64::total_cmp);
    let median = match fps_full.len() {
        0 => None,
        n if n % 2 == 1 => Some(fps_full[n / 2]),
        n => Some((fps_full[n / 2 - 1] + fps_full[n / 2]) / 2.0),
    };
    SceneMeasure {
        rfps: (sum_fdt > 0.0).then(|| sum_fn / (sum_fdt / 1000.0)),
        coverage,
        median_window_fps: median,
        frames: sum_fn,
        seconds: sum_fdt / 1000.0,
        windows,
        fully_inside: fully,
        excluded_in_break: excluded,
        min_budget_mb: min_budget,
        peak_used_mb: peak_used,
        codes,
    }
}

/// Event-based reasons inside the scene's time range `[s, e]`:
/// VRAM_BUDGET_DROPPED (any BudgetDrop) and SHADER_COMPILE (a PipelineWait ≥ 100 ms).
pub fn event_codes(events: &[LogEvent], s: f64, e: f64) -> Vec<Code> {
    let inside = |ev: &&LogEvent| (ev.t_ms as f64) >= s && (ev.t_ms as f64) <= e;
    let mut v = Vec::new();
    if events.iter().filter(inside).any(|ev| matches!(ev.kind, LogEventKind::BudgetDrop { .. })) {
        v.push(Code::VramBudgetDropped);
    }
    if events.iter().filter(inside).any(|ev| matches!(ev.kind, LogEventKind::PipelineWait { ms, .. } if ms >= SHADER_WAIT_MS)) {
        v.push(Code::ShaderCompile);
    }
    v
}

/// SEC-F8: true when `t_end` goes backwards, or a placed window overlaps the
/// previous placed window by more than the reconstruction tolerance. Windows
/// without a frame count cannot be placed and are skipped, so they do not hide
/// an overlap between the placed windows around them.
pub fn windows_overlap(ws: &[MeterWindow]) -> bool {
    if ws.windows(2).any(|p| p[1].t_end_ms < p[0].t_end_ms) {
        return true;
    }
    let mut prev: Option<(f64, f64)> = None;
    for w in ws {
        let Some(db) = dt_ms(w) else { continue };
        let end = w.t_end_ms as f64;
        if let Some((a_end, da)) = prev {
            if a_end - (end - db) > OVERLAP_ABS_MS + OVERLAP_REL * da.min(db) {
                return true;
            }
        }
        prev = Some((end, db));
    }
    false
}
