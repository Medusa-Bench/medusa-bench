// SPDX-License-Identifier: GPL-3.0-or-later
//! `pm-windows.json` (MO-2 -> SC-1): the per-window PresentMon cut of one run,
//! numbers only, stored next to `pack-run.json`. Only the fields the card
//! needs are read; the file is the `mbench-pmwindows/1` report as written by
//! `pack run --presentmon`.

use serde::Deserialize;

pub const FILE: &str = "pm-windows.json";
pub const SCHEMA: &str = "mbench-pmwindows/1";

/// One window's rendered-basis (base fps, no generated frames) numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct PmWindow {
    pub scene: u32,
    pub low1_fps: f64,
    pub p99_ms: f64,
    /// Rendered (base) average fps of the window: the headline number.
    pub avg_fps: Option<f64>,
    /// Displayed average fps (with generated frames) of the same window.
    pub displayed_avg_fps: Option<f64>,
    /// R24 S5: rendered frames over 50 ms in the window and the window's rendered seconds.
    pub hitch_50: Option<u64>,
    pub secs: Option<f64>,
    /// S5: percent of the window's rendered frames that were GPU-bound (GPU busy >= ~95 % of frame time).
    pub gpu_bound_pct: Option<f64>,
    /// A-22: PresentMode mix of the window's rendered rows (label, percent), largest first; empty when not recorded.
    pub present_modes: Vec<(String, f64)>,
    /// R32 M1/M2: optional frame-time percentile bands, min-frame fps, over-threshold
    /// shares and worst 1 s average fps. `None` on windows written before R32.
    pub p50_ms: Option<f64>,
    pub p90_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p999_ms: Option<f64>,
    pub min_frame_fps: Option<f64>,
    pub pct_gt_33ms: Option<f64>,
    pub pct_gt_50ms: Option<f64>,
    pub low_1s_fps: Option<f64>,
    /// HUD card: 0.1 % low fps (`1000 / p99.9`) and the longest single frame (ms) of the
    /// window, as `pmwin` writes them. `None` when the file does not carry them.
    pub low01_fps: Option<f64>,
    pub longest_ms: Option<f64>,
}

#[derive(Deserialize)]
struct Doc {
    schema: String,
    windows: Vec<Win>,
}

#[derive(Deserialize)]
struct Win {
    scene: u32,
    status: String,
    rendered: Option<Basis>,
    displayed: Option<Shown>,
    #[serde(default)]
    present_modes: Vec<Mode>,
}

#[derive(Deserialize)]
struct Mode {
    mode: String,
    pct: f64,
}

/// The closed set the report writes (`mbench_core::pm::PresentModeKind`), as card labels.
fn mode_label(m: &str) -> Option<&'static str> {
    Some(match m {
        "independent_flip" => "Independent Flip",
        "legacy_flip" => "Legacy Flip",
        "composed_flip" => "Composed Flip",
        "copy" => "Copy",
        "other" => "Other",
        _ => return None,
    })
}

#[derive(Deserialize)]
struct Basis {
    low1_fps: f64,
    p99_ms: f64,
    avg_fps: Option<f64>,
    #[serde(default)]
    hitch_50: Option<u64>,
    #[serde(default)]
    frames: Option<u64>,
    #[serde(default)]
    gpu_bound_pct: Option<f64>,
    #[serde(default)]
    p50_ms: Option<f64>,
    #[serde(default)]
    p90_ms: Option<f64>,
    #[serde(default)]
    p95_ms: Option<f64>,
    #[serde(default)]
    p999_ms: Option<f64>,
    #[serde(default)]
    min_frame_fps: Option<f64>,
    #[serde(default)]
    pct_gt_33ms: Option<f64>,
    #[serde(default)]
    pct_gt_50ms: Option<f64>,
    #[serde(default)]
    low_1s_fps: Option<f64>,
    #[serde(default)]
    low01_fps: Option<f64>,
    #[serde(default)]
    longest_ms: Option<f64>,
}

#[derive(Deserialize)]
struct Shown {
    avg_fps: Option<f64>,
}

/// Strict parse: wrong schema or odd numbers give `None`; windows that are not
/// `OK` or have no rendered basis are left out.
pub fn parse(text: &str) -> Option<Vec<PmWindow>> {
    let d: Doc = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if !crate::schema_is(&d.schema, SCHEMA) {
        return None;
    }
    let ok = |v: f64| v.is_finite() && v > 0.0;
    Some(d.windows.into_iter().filter(|w| w.status == "OK").filter_map(|w| {
        let shown = w.displayed.and_then(|s| s.avg_fps).filter(|f| ok(*f));
        let modes: Vec<(String, f64)> = w.present_modes.iter().filter(|m| m.pct.is_finite() && (0.0..=100.0).contains(&m.pct)).filter_map(|m| mode_label(&m.mode).map(|l| (l.to_string(), m.pct))).collect();
        w.rendered.filter(|b| ok(b.low1_fps) && ok(b.p99_ms)).map(|b| { let avg = b.avg_fps.filter(|f| ok(*f)); let pos = |v: Option<f64>| v.filter(|x| ok(*x)); let pct = |v: Option<f64>| v.filter(|x| x.is_finite() && (0.0..=100.0).contains(x)); PmWindow { scene: w.scene, low1_fps: b.low1_fps, p99_ms: b.p99_ms, avg_fps: avg, displayed_avg_fps: shown, hitch_50: b.hitch_50, secs: match (b.frames, avg) { (Some(n), Some(f)) => Some(n as f64 / f), _ => None }, gpu_bound_pct: b.gpu_bound_pct.filter(|v| v.is_finite() && (0.0..=100.0).contains(v)), present_modes: modes, p50_ms: pos(b.p50_ms), p90_ms: pos(b.p90_ms), p95_ms: pos(b.p95_ms), p999_ms: pos(b.p999_ms), min_frame_fps: pos(b.min_frame_fps), pct_gt_33ms: pct(b.pct_gt_33ms), pct_gt_50ms: pct(b.pct_gt_50ms), low_1s_fps: pos(b.low_1s_fps), low01_fps: pos(b.low01_fps), longest_ms: pos(b.longest_ms) } })
    }).collect())
}
