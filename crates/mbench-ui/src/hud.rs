// SPDX-License-Identifier: GPL-3.0-or-later
//! The live performance HUD over the game, in three looks (Strip, Advanced,
//! Full; Off shows nothing), drawn with the launcher's Direct2D/DirectWrite
//! `Canvas`, theme tokens, the embedded Medusa logo and Inter.
//!
//! Numbers come from the child's `hud/1` line (`parse::hud_line`); the words
//! (stage, scene, ETA, timing) from the progress line the launcher already
//! shows. A value with no source is a plain dash; nothing is estimated, and a
//! graph or meter with no data is left empty.
//!
//! - Strip (580 x 60): logo, fps + ms, 1% low, scene and stage, thin bar.
//! - Advanced (640 x 148): header, fps + ms, 60 s frame-time sparkline, six
//!   tiles (1% low, longest, VRAM used / budget, GPU busy, CPU, scene time /
//!   pace) and the bar.
//! - Full (640 x 456): header, stage line, bar, 60 s frame-time graph with its
//!   peak, 1% / 0.1% low, longest and worst second, GPU busy / CPU / prep
//!   meters, system rows, VRAM used against budget, the render config the run
//!   asked for, pipelines being made and the session time.

use crate::gfx::{Canvas, Font, ImageId, RectF, TextOpts};
use crate::overlay::{Detail, HudLevel};
use crate::parse::{HudFrame, HudSrc};
use crate::theme as th;
use crate::theme::Rc;

/// Height of the reminder band at the foot of every level.
pub const NOTE_H: i32 = 20;
pub const STRIP_W: i32 = 580;
pub const STRIP_H: i32 = 60 + NOTE_H;
pub const ADV_W: i32 = 640;
pub const ADV_H: i32 = 148 + NOTE_H;
pub const FULL_W: i32 = 640;
pub const FULL_H: i32 = 456 + NOTE_H;

/// The one calm line every level shows while a run is live: input in another
/// window can take focus from the game and lose a scene.
pub const HANDS_OFF: &str = "Benchmark running. Don't touch the mouse or keyboard.";

/// The HUD background: the logo's own dark ground, blended warm.
pub const HUD_BG: u32 = 0x0015_0B0B;
const LOGO_PX: u32 = 256;
const PAD: i32 = 14;
const DASH: &str = "-";

/// Logical size of a level's panel (Off has none).
pub fn size(level: HudLevel) -> Option<(i32, i32)> {
    match level {
        HudLevel::Off => None,
        HudLevel::Strip => Some((STRIP_W, STRIP_H)),
        HudLevel::Advanced => Some((ADV_W, ADV_H)),
        HudLevel::Full => Some((FULL_W, FULL_H)),
    }
}

/// Data source of a render-config row, shown as a small pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    /// What this run asked the game for (the preset written to settings.ini).
    Settings,
    /// Not known during the run; the value is "-".
    Unavailable,
}

/// One render-config row: label, value text and its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigRow {
    pub label: &'static str,
    pub value: String,
    pub tag: Tag,
}

impl ConfigRow {
    pub fn known(label: &'static str, value: &str) -> ConfigRow {
        let v = value.trim();
        if v.is_empty() || v == DASH {
            ConfigRow::unknown(label)
        } else {
            ConfigRow { label, value: v.to_string(), tag: Tag::Settings }
        }
    }

    pub fn unknown(label: &'static str) -> ConfigRow {
        ConfigRow { label, value: DASH.to_string(), tag: Tag::Unavailable }
    }
}

/// Everything one HUD frame shows, as display-ready texts and numbers.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HudData {
    pub header: String,
    pub stage_line: String,
    pub strip_scene_stage: String,
    pub strip_meta: String,
    pub pct: u32,
    pub warmup: bool,
    pub fps: String,
    pub frame_ms: String,
    pub low1: String,
    pub low1_ms: String,
    pub low01: String,
    pub low01_ms: String,
    pub longest: String,
    pub longest_fps: String,
    pub worst_1s: String,
    pub worst_1s_ms: String,
    pub scene_time: String,
    pub scene_pace: String,
    /// Frame-time points (ms, oldest first) and seconds per point.
    pub graph: Vec<f32>,
    pub graph_step: u32,
    pub src: HudSrc,
    pub gpu_busy: Option<f32>,
    pub cpu: Option<f32>,
    pub prep_ms: Option<f32>,
    /// MB in use / total.
    pub ram: Option<(f32, f32)>,
    /// MB in use / budget.
    pub vram: Option<(f32, f32)>,
    pub shared: Option<f32>,
    pub pipe: Option<f32>,
    pub config: Vec<ConfigRow>,
    pub session: String,
}

fn one(v: Option<f32>) -> String {
    v.map_or(DASH.to_string(), |x| format!("{x:.1}"))
}

/// fps <-> ms of the same value (1000 / x), or a dash.
fn inv(v: Option<f32>) -> String {
    one(v.filter(|x| *x > 0.0).map(|x| 1000.0 / x))
}

fn pct_text(v: Option<f32>) -> String {
    v.map_or(DASH.to_string(), |x| format!("{x:.0}%"))
}

fn gb(mb: f32) -> String {
    format!("{:.1}", mb / 1024.0)
}

/// Split the strip line (`Part 1/2   Scene 1/2   Measuring   42%   ETA ~4:30
/// elapsed 7:12`) into its scene/stage words and its progress words.
pub fn split_line(line: &str) -> (String, String) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for t in line.split("   ").map(str::trim).filter(|t| !t.is_empty()) {
        if t.ends_with('%') || t.starts_with("ETA") || t.starts_with("elapsed") {
            b.push(t);
        } else {
            a.push(t);
        }
    }
    (a.join("   "), b.join("   "))
}

impl HudData {
    /// One frame from the panel words, the newest HUD line (if any), the
    /// render config and the session clock.
    pub fn live(d: &Detail, f: Option<&HudFrame>, warmup: bool, config: Vec<ConfigRow>, session_s: u64) -> HudData {
        let none = HudFrame::default();
        let f = f.unwrap_or(&none);
        let (mut scene_stage, mut meta) = split_line(&d.line);
        let mut header = d.line.clone();
        if warmup {
            header = format!("Warm-up, not scored   {scene_stage}");
            scene_stage = "Warm-up, not scored".to_string();
            meta = if meta.is_empty() { "the benchmark follows".to_string() } else { format!("{meta}   benchmark follows") };
        }
        let (graph, graph_step) = f.ft.clone().map_or((Vec::new(), 1), |(s, p)| (p, s));
        HudData {
            header,
            stage_line: if warmup { format!("{}   Builds shaders; the benchmark follows.", d.stage_line) } else { d.stage_line.clone() },
            strip_scene_stage: scene_stage,
            strip_meta: meta,
            pct: d.pct.min(100),
            warmup,
            fps: one(f.fps),
            frame_ms: one(f.ms),
            low1: one(f.low1),
            low1_ms: inv(f.low1),
            low01: one(f.low01),
            low01_ms: inv(f.low01),
            longest: one(f.longest),
            longest_fps: inv(f.longest),
            worst_1s: one(f.worst1s),
            worst_1s_ms: inv(f.worst1s),
            scene_time: d.scene_time.clone(),
            scene_pace: d.scene_pace.replace("   ", "  "),
            graph,
            graph_step,
            src: f.src,
            gpu_busy: f.gpu,
            cpu: f.cpu,
            prep_ms: f.prep,
            ram: f.ram,
            vram: f.vram,
            shared: f.shared,
            pipe: f.pipe,
            config,
            session: format!("session {}", crate::view::mmss(session_s)),
        }
    }

    fn vram_text(&self) -> (String, String) {
        match self.vram {
            Some((u, b)) if b > 0.0 => (format!("{} / {} GB", gb(u), gb(b)), format!("{:.0}%", 100.0 * u / b)),
            _ => (DASH.to_string(), String::new()),
        }
    }

    fn src_note(&self) -> &'static str {
        match self.src {
            HudSrc::Capture => "frame capture",
            HudSrc::GameLog => "game log, 5 s",
            HudSrc::None => "no frame data yet",
        }
    }
}

fn edge(cv: &mut Canvas, w: i32, h: i32) {
    let c = th::LINE_STRONG;
    cv.fill_rect(Rc::new(0, 0, w, 1), c);
    cv.fill_rect(Rc::new(0, h - 1, w, 1), c);
    cv.fill_rect(Rc::new(0, 0, 1, h), c);
    cv.fill_rect(Rc::new(w - 1, 0, 1, h), c);
}

fn logo(cv: &mut Canvas, x: i32, y: i32, size: i32) {
    let bgra = crate::overlaywin::logo_bgra();
    if bgra.len() == (LOGO_PX * LOGO_PX * 4) as usize {
        cv.image_cached(ImageId::LOGO, RectF::new(x as f32, y as f32, size as f32, size as f32), bgra, LOGO_PX, LOGO_PX);
    }
}

/// A rounded bar: track then fill, `frac` in 0..1 (`None` = track only).
fn bar(cv: &mut Canvas, r: Rc, frac: Option<f32>, fill: u32) {
    let radius = r.h as f32 / 2.0;
    cv.fill_round_rect(r, radius, th::SURFACE_3);
    let fw = (r.w as f32 * frac.unwrap_or(0.0).clamp(0.0, 1.0)).round() as i32;
    if fw > 0 {
        cv.fill_round_rect(Rc::new(r.x, r.y, fw.min(r.w), r.h), radius, fill);
    }
}

/// Hero fps, "fps", frame time, "ms" from `x`; returns the x right of it.
fn hero(cv: &mut Canvas, x: i32, y: i32, fps_px: u16, d: &HudData) -> i32 {
    let h = fps_px as i32 + 6;
    let big = Font::semibold(fps_px);
    let (fw, _) = cv.measure_text(&d.fps, big);
    cv.draw_text(Rc::new(x, y, 140, h), &d.fps, big, th::FG_TITLE, TextOpts::LEFT);
    let mut cx = x + fw.round() as i32 + 4;
    let unit = Font::medium(10);
    let (uw, _) = cv.measure_text("fps", unit);
    cv.draw_text(Rc::new(cx, y + h / 2 - 5, 30, 14), "fps", unit, th::DIM, TextOpts::LEFT);
    cx += uw.round() as i32 + 12;
    let ms_font = Font::semibold(15);
    let ms_h = ms_font.px as i32 + 5;
    let ms_y = y + (h - ms_h) / 2 + 1;
    let (mw, _) = cv.measure_text(&d.frame_ms, ms_font);
    cv.draw_text(Rc::new(cx, ms_y, 70, ms_h), &d.frame_ms, ms_font, th::FG_TITLE, TextOpts::LEFT);
    cx += mw.round() as i32 + 3;
    cv.draw_text(Rc::new(cx, y + h / 2 - 5, 24, 14), "ms", unit, th::DIM, TextOpts::LEFT);
    cx + 20
}

/// Catmull-Rom sampling of `vals` across x0..x1, mapped by `y_of`.
fn smooth_curve(vals: &[f32], x0: f32, x1: f32, y_of: impl Fn(f32) -> f32, steps: usize) -> Vec<(f32, f32)> {
    let n = vals.len();
    if n < 2 {
        return Vec::new();
    }
    let span = x1 - x0;
    let mut pts = Vec::with_capacity((n - 1) * steps + 1);
    for i in 0..n - 1 {
        let (p0, p1, p2, p3) = (vals[i.saturating_sub(1)], vals[i], vals[i + 1], vals[(i + 2).min(n - 1)]);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let v = 0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
            pts.push((x0 + (i as f32 + t) / (n - 1) as f32 * span, y_of(v)));
        }
    }
    pts.push((x1, y_of(vals[n - 1])));
    pts
}

/// Coral micro frame-time sparkline: smooth line, soft fill, end dot.
fn draw_spark(cv: &mut Canvas, r: Rc, vals: &[f32]) {
    if vals.len() < 2 || r.w <= 4 || r.h <= 4 {
        return;
    }
    let (lo, hi) = vals.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let pad = ((hi - lo) * 0.25).max(0.8);
    let (lo, hi) = (lo - pad, hi + pad);
    let bottom = (r.y + r.h) as f32;
    let y_of = move |v: f32| bottom - ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * r.h as f32;
    let (x0, x1) = (r.x as f32 + 2.0, (r.x + r.w) as f32 - 3.0);
    let pts = smooth_curve(vals, x0, x1, y_of, 10);
    if pts.len() < 2 {
        return;
    }
    let mut poly = pts.clone();
    poly.push((x1, bottom));
    poly.push((x0, bottom));
    cv.polygon(&poly, th::tint(th::ACCENT, 34));
    cv.polyline(&pts, th::ACCENT, 1.5);
    if let Some(&(ex, ey)) = pts.last() {
        cv.ellipse(Rc::new((ex - 2.5).round() as i32, (ey - 2.5).round() as i32, 5, 5), th::ACCENT_HI);
    }
}

/// The graph's top: the next multiple of 15 ms above the peak, at least 30.
pub fn graph_top(vals: &[f32]) -> f32 {
    let peak = vals.iter().copied().fold(0.0f32, f32::max);
    ((peak * 1.1 / 15.0).ceil() * 15.0).max(30.0)
}

fn draw_frame_graph(cv: &mut Canvas, d: &HudData, r: Rc) {
    cv.fill_round_rect(r, 6.0, th::BG_SUNKEN);
    let (x0, x1, y0, y1) = (r.x + 32, r.right() - 8, r.y + 6, r.bottom() - 6);
    let ymax = graph_top(&d.graph);
    let y_of = |ms: f32| y1 as f32 - (ms / ymax).clamp(0.0, 1.0) * (y1 - y0) as f32;
    for i in 0..4 {
        let tick = ymax * i as f32 / 3.0;
        let y = y_of(tick).round() as i32;
        cv.draw_text(Rc::new(r.x + 2, y - 6, 24, 12), &format!("{tick:.0}"), Font::regular(9), th::FAINT, TextOpts::RIGHT);
        if i > 0 {
            cv.fill_rect(Rc::new(x0, y, x1 - x0, 1), th::GRID);
        }
    }
    cv.fill_rect(Rc::new(x0, y1, x1 - x0, 1), th::LINE_STRONG);
    let n = d.graph.len();
    if n < 2 {
        cv.draw_text(Rc::new(x0, r.y + r.h / 2 - 8, x1 - x0, 16), "Waiting for frame data", Font::regular(11), th::FAINT, TextOpts::CENTER);
        return;
    }
    let x_of = |i: usize| x0 as f32 + i as f32 / (n - 1) as f32 * (x1 - x0) as f32;
    let pts: Vec<(f32, f32)> = d.graph.iter().enumerate().map(|(i, &ms)| (x_of(i), y_of(ms))).collect();
    let mut poly = pts.clone();
    poly.push((x1 as f32, y1 as f32));
    poly.push((x0 as f32, y1 as f32));
    cv.polygon(&poly, th::tint(th::ACCENT, 32));
    cv.polyline(&pts, th::ACCENT, 1.4);
    if let Some((pi, &pm)) = d.graph.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) {
        let (px, py) = (x_of(pi), y_of(pm));
        cv.line(px, py, px, y1 as f32, th::tint(th::ACCENT_HI, 150), 1.0);
        cv.ellipse(Rc::new((px - 3.0).round() as i32, (py - 3.0).round() as i32, 6, 6), th::FG_TITLE);
    }
}

fn stat_tile(cv: &mut Canvas, r: Rc, label: &str, value: &str, unit: &str, sub: &str) {
    cv.fill_round_rect(r, th::R_UI as f32, th::SURFACE_2);
    cv.stroke_round_rect(r, th::R_UI as f32, th::LINE, 1.0);
    cv.draw_text(Rc::new(r.x + 10, r.y + 4, r.w - 20, 12), label, Font::medium(10), th::FAINT, TextOpts::LEFT);
    if !sub.is_empty() && value != DASH {
        cv.draw_text(Rc::new(r.x + 10, r.y + 4, r.w - 20, 12), sub, Font::regular(10), th::DIM, TextOpts::RIGHT);
    }
    let big = Font::semibold(20);
    let (vw, _) = cv.measure_text(value, big);
    cv.draw_text(Rc::new(r.x + 10, r.y + 15, r.w - 20, 26), value, big, th::FG_TITLE, TextOpts::LEFT);
    if !unit.is_empty() && value != DASH {
        cv.draw_text(Rc::new(r.x + 10 + vw.round() as i32 + 4, r.y + 20, 40, 18), unit, Font::regular(11), th::DIM, TextOpts::LEFT);
    }
}

fn meter(cv: &mut Canvas, r: Rc, label: &str, value: &str, frac: Option<f32>, color: u32) {
    cv.draw_text(Rc::new(r.x, r.y, r.w / 2 + 20, 15), label, Font::medium(10), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(r.x + r.w - 130, r.y, 130, 15), value, Font::semibold(12), th::FG_TITLE, TextOpts::RIGHT);
    bar(cv, Rc::new(r.x, r.y + 18, r.w, 4), frac, color);
}

fn row(cv: &mut Canvas, x: i32, y: i32, w: i32, label: &str, model: &str, value: &str) {
    cv.draw_text(Rc::new(x, y, 36, 16), label, Font::medium(9), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(x + 36, y, w - 156, 16), model, Font::medium(11), th::FG, TextOpts::LEFT);
    cv.draw_text(Rc::new(x + w - 120, y, 120, 16), value, Font::regular(11), th::DIM, TextOpts::RIGHT);
}

fn pill_spec(tag: Tag) -> (&'static str, u32, u32) {
    match tag {
        Tag::Settings => ("SETTINGS", th::GOLD_SOFT, th::GOLD),
        Tag::Unavailable => ("UNAVAILABLE", th::SURFACE_3, th::FAINT),
    }
}

fn pill_width(cv: &Canvas, tag: Tag) -> i32 {
    cv.measure_text(pill_spec(tag).0, Font::medium(9)).0.ceil() as i32 + 10
}

fn draw_pill(cv: &mut Canvas, x: i32, y: i32, tag: Tag) {
    let (label, bg, fg) = pill_spec(tag);
    let w = pill_width(cv, tag);
    cv.fill_round_rect(Rc::new(x, y, w, 14), 4.0, bg);
    cv.draw_text(Rc::new(x, y, w, 14), label, Font::medium(9), fg, TextOpts::CENTER);
}

/// A soft warm badge that marks the warm-up run.
fn warm_badge(cv: &mut Canvas, right: i32, y: i32) {
    let t = "WARM-UP";
    let w = cv.measure_text(t, Font::medium(9)).0.ceil() as i32 + 12;
    cv.fill_round_rect(Rc::new(right - w, y, w, 15), 4.0, th::GOLD_SOFT);
    cv.draw_text(Rc::new(right - w, y, w, 15), t, Font::medium(9), th::GOLD, TextOpts::CENTER);
}

/// Strip (580 x 60): logo, fps and ms, 1% low, scene and stage, thin bar.
pub fn paint_strip(cv: &mut Canvas, d: &HudData) {
    cv.clear(HUD_BG);
    edge(cv, STRIP_W, STRIP_H);
    logo(cv, 12, 9, 42);
    let hx = hero(cv, 66, 4, 24, d);
    let sep = hx + 10;
    cv.fill_rect(Rc::new(sep, 11, 1, 32), th::LINE_STRONG);
    let bx = sep + 13;
    cv.draw_text(Rc::new(bx, 10, 70, 12), "1% LOW", Font::medium(9), th::FAINT, TextOpts::LEFT);
    let low = if d.low1 == DASH { DASH.to_string() } else { format!("{} fps", d.low1) };
    let (lw, _) = cv.measure_text(&low, Font::medium(13));
    cv.draw_text(Rc::new(bx, 23, lw.ceil() as i32 + 4, 18), &low, Font::medium(13), th::FG_TITLE, TextOpts::LEFT);
    // The scene block takes what is left right of the 1% low.
    let sx = (bx + lw.ceil() as i32 + 16).max(260);
    let color = if d.warmup { th::GOLD } else { th::FG_TITLE };
    cv.draw_text(Rc::new(sx, 6, STRIP_W - 12 - sx, 20), &d.strip_scene_stage, Font::semibold(13), color, TextOpts::RIGHT);
    cv.draw_text(Rc::new(260, 26, 308, 16), &d.strip_meta, Font::regular(11), th::DIM, TextOpts::RIGHT);
    bar(cv, Rc::new(12, 53, STRIP_W - 24, 3), Some(d.pct as f32 / 100.0), if d.warmup { th::GOLD } else { th::ACCENT });
    hands_off(cv, STRIP_W, STRIP_H);
}

/// The reminder band below the panel's own content (`h` = the panel height).
fn hands_off(cv: &mut Canvas, w: i32, h: i32) {
    let y = h - NOTE_H;
    cv.fill_rect(Rc::new(PAD, y, w - 2 * PAD, 1), th::LINE);
    cv.draw_text(Rc::new(PAD, y + 3, w - 2 * PAD, 14), HANDS_OFF, Font::regular(10), th::DIM, TextOpts::CENTER);
}

fn adv_tile(cv: &mut Canvas, x: i32, w: i32, ys: (i32, i32), label: &str, value: &str, sub: &str) {
    let (label_y, value_y) = ys;
    cv.draw_text(Rc::new(x, label_y, w, 12), label, Font::medium(10), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(x, value_y, w, 17), value, Font::medium(13), th::FG_TITLE, TextOpts::LEFT);
    if !sub.is_empty() {
        cv.draw_text(Rc::new(x, value_y, w, 17), sub, Font::regular(10), th::DIM, TextOpts::RIGHT);
    }
}

fn with_unit(v: &str, unit: &str) -> String {
    if v == DASH { DASH.to_string() } else { format!("{v} {unit}") }
}

fn sub_unit(v: &str, unit: &str) -> String {
    if v == DASH { String::new() } else { format!("{v} {unit}") }
}

/// Advanced (640 x 148): header, fps + ms, 60 s sparkline, six tiles, bar.
pub fn paint_advanced(cv: &mut Canvas, d: &HudData) {
    cv.clear(HUD_BG);
    edge(cv, ADV_W, ADV_H);
    logo(cv, 12, 8, 42);
    let hcolor = if d.warmup { th::GOLD } else { th::FG_TITLE };
    cv.draw_text(Rc::new(66, 4, 560, 22), &d.header, Font::semibold(16), hcolor, TextOpts::LEFT);
    let hx = hero(cv, 66, 27, 26, d);
    let sx = (hx + 12).max(228);
    let cap = if d.graph_step > 1 { format!("FRAME TIME  60 S  ({} s points)", d.graph_step) } else { "FRAME TIME  60 S".to_string() };
    cv.draw_text(Rc::new(sx, 27, 220, 11), &cap, Font::medium(9), th::FAINT, TextOpts::LEFT);
    draw_spark(cv, Rc::new(sx, 33, ADV_W - 14 - sx, 29), &d.graph);
    bar(cv, Rc::new(12, 64, ADV_W - 24, 5), Some(d.pct as f32 / 100.0), if d.warmup { th::GOLD } else { th::ACCENT });
    cv.fill_rect(Rc::new(14, 74, ADV_W - 28, 1), th::LINE);
    let (vram, vram_pct) = d.vram_text();
    let row1 = [
        ("1% LOW", with_unit(&d.low1, "fps"), sub_unit(&d.low1_ms, "ms")),
        ("LONGEST", with_unit(&d.longest, "ms"), sub_unit(&d.longest_fps, "fps")),
        ("VRAM USED / BUDGET", vram, vram_pct),
    ];
    let row2 = [
        ("GPU BUSY", pct_text(d.gpu_busy), String::new()),
        ("CPU (PC)", pct_text(d.cpu), String::new()),
        ("SCENE TIME / PACE", d.scene_time.clone(), if d.scene_pace == DASH { String::new() } else { d.scene_pace.clone() }),
    ];
    for (r, ys) in [(row1, (79, 92)), (row2, (113, 126))] {
        for (i, (label, value, sub)) in r.iter().enumerate() {
            let (x, w) = crate::overlaywin::adv_col(i);
            adv_tile(cv, x, w, ys, label, value, sub);
        }
    }
    hands_off(cv, ADV_W, ADV_H);
}

/// Full (640 x 456).
pub fn paint_full(cv: &mut Canvas, d: &HudData) {
    cv.clear(HUD_BG);
    edge(cv, FULL_W, FULL_H);
    logo(cv, 12, 8, 42);
    let hcolor = if d.warmup { th::GOLD } else { th::FG_TITLE };
    cv.draw_text(Rc::new(66, 3, 560, 21), &d.header, Font::semibold(16), hcolor, TextOpts::LEFT);
    cv.draw_text(Rc::new(66, 23, 560, 16), &d.stage_line, Font::regular(12), th::DIM, TextOpts::LEFT);
    bar(cv, Rc::new(12, 51, FULL_W - 24, 5), Some(d.pct as f32 / 100.0), if d.warmup { th::GOLD } else { th::ACCENT });
    cv.fill_rect(Rc::new(PAD, 63, FULL_W - 2 * PAD, 1), th::LINE);
    // Frame-time graph.
    let lf = Font::medium(10);
    cv.draw_text(Rc::new(PAD, 66, 160, 13), "FRAME TIME (ms)", lf, th::FAINT, TextOpts::LEFT);
    let (lw, _) = cv.measure_text("FRAME TIME (ms)", lf);
    let note = format!("last 60 s, {}", d.src_note());
    cv.draw_text(Rc::new(PAD + lw.ceil() as i32 + 8, 66, 220, 13), &note, Font::regular(10), th::FAINT, TextOpts::LEFT);
    if let Some(peak) = d.graph.iter().copied().max_by(f32::total_cmp) {
        cv.draw_text(Rc::new(FULL_W - PAD - 160, 66, 160, 13), &format!("peak {peak:.1} ms"), lf, th::FG, TextOpts::RIGHT);
    }
    draw_frame_graph(cv, d, Rc::new(PAD, 83, FULL_W - 2 * PAD, 83));
    // Stats row.
    let tile_w = (FULL_W - 2 * PAD - 3 * 8) / 4;
    let stats = [
        ("1% LOW", &d.low1, "fps", sub_unit(&d.low1_ms, "ms")),
        ("0.1% LOW", &d.low01, "fps", sub_unit(&d.low01_ms, "ms")),
        ("LONGEST", &d.longest, "ms", sub_unit(&d.longest_fps, "fps")),
        ("WORST 1 S", &d.worst_1s, "fps", sub_unit(&d.worst_1s_ms, "ms")),
    ];
    for (i, (label, value, unit, sub)) in stats.iter().enumerate() {
        stat_tile(cv, Rc::new(PAD + i as i32 * (tile_w + 8), 173, tile_w, 44), label, value, unit, sub);
    }
    // Meters.
    let mw = (FULL_W - 2 * PAD - 2 * 14) / 3;
    let meters = [
        ("GPU BUSY", pct_text(d.gpu_busy), d.gpu_busy.map(|v| v / 100.0), th::ACCENT),
        ("CPU (PC)", pct_text(d.cpu), d.cpu.map(|v| v / 100.0), th::SAND),
        ("PREP", d.prep_ms.map_or(DASH.to_string(), |v| format!("{v:.1} ms")), d.prep_ms.map(|v| v / 16.7), th::GOLD),
    ];
    for (i, (label, value, frac, color)) in meters.iter().enumerate() {
        meter(cv, Rc::new(PAD + i as i32 * (mw + 14), 224, mw, 22), label, value, *frac, *color);
    }
    cv.fill_rect(Rc::new(PAD, 253, FULL_W - 2 * PAD, 1), th::LINE);
    // System and VRAM on the left, render config on the right.
    let col_w = 300;
    let rx = FULL_W - PAD - col_w;
    cv.draw_text(Rc::new(PAD, 262, 120, 12), "SYSTEM", Font::medium(10), th::FAINT, TextOpts::LEFT);
    let ram = d.ram.filter(|r| r.1 > 0.0);
    row(cv, PAD, 278, col_w, "GPU", "busy", &pct_text(d.gpu_busy));
    row(cv, PAD, 296, col_w, "CPU", "whole PC", &pct_text(d.cpu));
    row(cv, PAD, 314, col_w, "RAM", &ram.map_or(DASH.to_string(), |(u, t)| format!("{} / {} GB", gb(u), gb(t))), &ram.map_or(String::new(), |(u, t)| format!("{:.0}%", 100.0 * u / t)));
    cv.draw_text(Rc::new(PAD, 336, 40, 14), "VRAM", Font::medium(10), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(PAD + 40, 337, 130, 12), "used / budget", Font::regular(9), th::FAINT, TextOpts::LEFT);
    let (vram, _) = d.vram_text();
    cv.draw_text(Rc::new(PAD + col_w - 164, 336, 164, 14), &vram, Font::medium(11), th::FG_TITLE, TextOpts::RIGHT);
    let vb = Rc::new(PAD, 356, col_w, 8);
    match d.vram.filter(|v| v.1 > 0.0) {
        Some((u, b)) => {
            let scale = b * 1.12;
            bar(cv, vb, Some(u / scale), th::ACCENT);
            let bx = PAD + (b / scale * col_w as f32).round() as i32;
            cv.fill_rect(Rc::new(bx - 1, 351, 2, 18), th::FG_TITLE);
            cv.draw_text(Rc::new(bx - 22, 369, 44, 11), "budget", Font::medium(9), th::FAINT, TextOpts::CENTER);
        }
        None => bar(cv, vb, None, th::ACCENT),
    }
    let shared = d.shared.map_or(DASH.to_string(), |s| format!("{} GB", gb(s)));
    row(cv, PAD, 384, col_w, "", "Shared with the card", &shared);
    cv.draw_text(Rc::new(rx, 262, 150, 12), "RENDER CONFIG", Font::medium(10), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(rx, 262, col_w, 12), "data source", Font::regular(9), th::FAINT, TextOpts::RIGHT);
    for (i, r) in d.config.iter().take(6).enumerate() {
        let y = 278 + i as i32 * 17;
        let pw = pill_width(cv, r.tag);
        let pill_x = rx + col_w - pw;
        draw_pill(cv, pill_x, y + 1, r.tag);
        let vf = Font::medium(11);
        let vw = cv.measure_text(&r.value, vf).0.ceil() as i32;
        let vx = pill_x - 8 - vw - 2;
        cv.draw_text(Rc::new(vx, y, vw + 2, 15), &r.value, vf, th::FG_TITLE, TextOpts::RIGHT);
        cv.draw_text(Rc::new(rx, y, (vx - 6 - rx).max(10), 15), r.label, Font::regular(11), th::DIM, TextOpts::LEFT);
    }
    cv.draw_text(Rc::new(rx, 384, col_w, 14), "VRAM by pool: not available", Font::regular(10), th::FAINT, TextOpts::LEFT);
    // Pipelines.
    cv.draw_text(Rc::new(PAD, 410, 76, 14), "PIPELINES", Font::medium(10), th::FAINT, TextOpts::LEFT);
    let pipe = d.pipe.map_or(DASH.to_string(), |p| format!("{p:.0} being made"));
    cv.draw_text(Rc::new(PAD + 80, 410, 200, 14), &pipe, Font::medium(11), if d.pipe.is_some_and(|p| p > 0.0) { th::WARN } else { th::FG_TITLE }, TextOpts::LEFT);
    if d.warmup {
        warm_badge(cv, FULL_W - PAD, 409);
    }
    cv.fill_rect(Rc::new(PAD, 430, FULL_W - 2 * PAD, 1), th::LINE);
    let build = format!("mbench {}", env!("CARGO_PKG_VERSION"));
    cv.draw_text(Rc::new(PAD, 436, 300, 12), &build, Font::regular(10), th::FAINT, TextOpts::LEFT);
    cv.draw_text(Rc::new(rx, 436, col_w, 12), &d.session, Font::regular(10), th::FAINT, TextOpts::RIGHT);
    hands_off(cv, FULL_W, FULL_H);
}

/// Paint `level` (not Off) into `cv`.
pub fn paint(cv: &mut Canvas, level: HudLevel, d: &HudData) {
    match level {
        HudLevel::Off => {}
        HudLevel::Strip => paint_strip(cv, d),
        HudLevel::Advanced => paint_advanced(cv, d),
        HudLevel::Full => paint_full(cv, d),
    }
}

/// Render `level` at `scale` (1.0 = 96 dpi) as a top-down 32-bit BMP.
pub fn render_bmp(level: HudLevel, d: &HudData, scale: f64) -> Vec<u8> {
    let Some((w, h)) = size(level) else { return Vec::new() };
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let pw = ((f64::from(w) * scale).round() as u32).max(1);
    let ph = ((f64::from(h) * scale).round() as u32).max(1);
    let mut cv = Canvas::new(pw, ph, scale);
    cv.begin_frame(HUD_BG);
    paint(&mut cv, level, d);
    cv.end_frame();
    cv.snapshot_bmp()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    pub(crate) fn detail() -> Detail {
        crate::overlay::detail(&crate::overlay::DetailInput {
            line: "Part 1/2   Scene 1/2   Measuring   42%   ETA ~4:30   elapsed 7:12",
            pct: 42,
            stage: crate::parse::Stage::Measuring,
            in_stage_ms: 12_000,
            launch: (1, 1),
            scene: (Some(1), Some(2)),
            scene_label: "",
            scene_pct: Some(42),
            overall_pct: 37,
            part: "Part 1/2",
            event: None,
            timing: crate::overlay::SceneTimingView { current_s: Some(41), last_s: Some(65), avg_s: Some(62), done: 2 },
        })
    }

    /// A live-shaped frame as the child sends it (capture source).
    pub(crate) fn live_frame() -> HudFrame {
        let ft: Vec<String> = (0..60).map(|i| format!("{:.1}", 10.5 + 0.6 * ((i as f32) * 0.4).sin() + if i == 44 { 30.0 } else { 0.0 })).collect();
        crate::parse::hud_line(&format!(
            "hud/1 src=pm fps=92.4 ms=10.82 low1=68.2 low01=44.6 longest=41.2 worst1s=58.4 gpu=96 prep=0.2 cpu=38 ram=21914/32768 vram=12083/16281 shared=614 pipe=6 ft=1:{}",
            ft.join(",")
        ))
        .unwrap()
    }

    fn config() -> Vec<ConfigRow> {
        vec![
            ConfigRow::known("Resolution", "3840x2160"),
            ConfigRow::known("Upscaler", "FSR Quality"),
            ConfigRow::known("Frame gen", "Off"),
            ConfigRow::unknown("Ray tracing"),
            ConfigRow::unknown("Anti-Lag 2"),
        ]
    }

    fn bgra_at(bmp: &[u8], w: usize, x: usize, y: usize) -> (u8, u8, u8, u8) {
        let i = 54 + (y * w + x) * 4;
        (bmp[i], bmp[i + 1], bmp[i + 2], bmp[i + 3])
    }

    fn non_bg(bmp: &[u8]) -> usize {
        bmp[54..].as_chunks::<4>().0.iter().filter(|p| p[0] != 0x15 || p[1] != 0x0B || p[2] != 0x0B).count()
    }

    #[test]
    fn live_data_fills_every_level_and_missing_data_shows_dashes() {
        let live = HudData::live(&detail(), Some(&live_frame()), false, config(), 1458);
        assert_eq!((live.fps.as_str(), live.frame_ms.as_str(), live.low1.as_str(), live.low1_ms.as_str()), ("92.4", "10.8", "68.2", "14.7"));
        assert_eq!((live.longest.as_str(), live.longest_fps.as_str(), live.worst_1s.as_str()), ("41.2", "24.3", "58.4"));
        assert_eq!(live.graph.len(), 60);
        assert_eq!(live.session, "session 24:18");
        assert_eq!(live.vram_text(), ("11.8 / 15.9 GB".to_string(), "74%".to_string()));
        assert_eq!(split_line(&detail().line), ("Part 1/2   Scene 1/2   Measuring".to_string(), "42%   ETA ~4:30   elapsed 7:12".to_string()));
        let empty = HudData::live(&detail(), None, false, vec![ConfigRow::unknown("Ray tracing")], 0);
        for v in [&empty.fps, &empty.frame_ms, &empty.low1, &empty.low1_ms, &empty.low01, &empty.longest, &empty.worst_1s] {
            assert_eq!(v, DASH);
        }
        assert!(empty.graph.is_empty() && empty.vram.is_none() && empty.gpu_busy.is_none());
        assert_eq!(empty.vram_text().0, DASH);
        assert_eq!(ConfigRow::known("Upscaler", " "), ConfigRow::unknown("Upscaler"));
        let cv = Canvas::new(640, 456, 1.0);
        assert_eq!(cv.font_family(), "Inter");
        for level in [HudLevel::Strip, HudLevel::Advanced, HudLevel::Full] {
            let (w, h) = size(level).unwrap();
            for (name, d) in [("live", &live), ("empty", &empty)] {
                let bmp = render_bmp(level, d, 1.0);
                assert_eq!(bmp.len(), 54 + (w * h * 4) as usize, "{level:?} {name}");
                assert_eq!(bgra_at(&bmp, w as usize, 0, 0), (0x2C, 0x31, 0x36, 0xFF), "{level:?} {name} hairline edge");
                assert_eq!(bgra_at(&bmp, w as usize, w as usize - 2, h as usize - 2), (0x15, 0x0B, 0x0B, 0xFF), "{level:?} {name} background");
                assert!(non_bg(&bmp) > 1500, "{level:?} {name} drew too little");
            }
            // Live data draws more than the empty frame (numbers, curves, meters).
            assert!(non_bg(&render_bmp(level, &live, 1.0)) > non_bg(&render_bmp(level, &empty, 1.0)), "{level:?}");
        }
        assert!(render_bmp(HudLevel::Off, &live, 1.0).is_empty());
        assert_eq!(graph_top(&[10.0, 41.2]), 60.0);
        assert_eq!(graph_top(&[]), 30.0);
    }

    #[test]
    fn warm_up_frames_say_not_scored_and_that_the_benchmark_follows() {
        let w = HudData::live(&detail(), Some(&live_frame()), true, config(), 30);
        assert!(w.header.starts_with("Warm-up, not scored"));
        assert_eq!(w.strip_scene_stage, "Warm-up, not scored");
        assert!(w.strip_meta.ends_with("benchmark follows"));
        assert!(w.stage_line.contains("the benchmark follows"));
        let cv = Canvas::new(640, 148, 1.0);
        assert!(cv.measure_text(&w.header, Font::semibold(16)).0 <= 560.0, "warm-up header fits");
        assert!(cv.measure_text(&w.strip_meta, Font::regular(11)).0 <= 308.0, "warm-up strip meta fits");
        let n = HudData::live(&detail(), None, false, config(), 30);
        assert!(!n.header.contains("Warm-up"));
    }

    #[test]
    fn layouts_fit_with_wide_values() {
        let cv = Canvas::new(640, 456, 1.0);
        let d = HudData::live(&detail(), Some(&live_frame()), false, config(), 30);
        // Strip: hero + 1% low stay left of the scene block.
        let hero_w = cv.measure_text("240.0", Font::semibold(24)).0 + 4.0 + cv.measure_text("fps", Font::medium(10)).0 + 12.0 + cv.measure_text("99.9", Font::semibold(15)).0 + 3.0 + cv.measure_text("ms", Font::medium(10)).0 + 20.0;
        let low_w = cv.measure_text("240.0 fps", Font::medium(13)).0;
        let scene_w = cv.measure_text("Part 1/2   Scene 1/2   Measuring", Font::semibold(13)).0;
        assert!(66.0 + hero_w + 23.0 + low_w + 16.0 + scene_w <= (STRIP_W - 12) as f32, "strip hero, low and scene block overlap");
        assert!(cv.measure_text(&d.strip_scene_stage, Font::semibold(13)).0 <= 268.0);
        // Advanced tiles fit their 196 px columns with the widest plain values.
        for (v, s) in [("999.9 fps", "99.9 ms"), ("99.9 / 99.9 GB", "100%"), ("0:41", "last 1:05  avg 1:02")] {
            let w = cv.measure_text(v, Font::medium(13)).0 + 10.0 + cv.measure_text(s, Font::regular(10)).0;
            assert!(w <= crate::overlaywin::adv_col(0).1 as f32, "{v} / {s}: {w}");
        }
        // Config rows fit 300 px.
        for r in &d.config {
            let w = cv.measure_text(r.label, Font::regular(11)).0 + 6.0 + cv.measure_text(&r.value, Font::medium(11)).0 + 8.0 + pill_width(&cv, r.tag) as f32;
            assert!(w <= 300.0, "{}", r.label);
        }
    }

    #[test]
    fn every_level_shows_the_hands_off_line_below_its_content() {
        let cv = Canvas::new(640, 456, 1.0);
        let (tw, _) = cv.measure_text(HANDS_OFF, Font::regular(10));
        let live = HudData::live(&detail(), Some(&live_frame()), false, config(), 30);
        // Lowest content of each level before the band: strip bar 53+3,
        // advanced tiles 126+17, full footer 436+12.
        for (level, content_bottom) in [(HudLevel::Strip, 56), (HudLevel::Advanced, 143), (HudLevel::Full, 448)] {
            let (w, h) = size(level).unwrap();
            assert!(tw <= (w - 2 * PAD) as f32, "{level:?}: the line fits the width");
            assert!(content_bottom < h - NOTE_H, "{level:?}: the band covers no progress or numbers");
            // The band draws the line: some pixels in it are not background.
            let bmp = render_bmp(level, &live, 1.0);
            let band = (h - NOTE_H + 3..h - 3).flat_map(|y| (PAD..w - PAD).map(move |x| (x, y)));
            let lit = band.filter(|&(x, y)| bgra_at(&bmp, w as usize, x as usize, y as usize).0 != 0x15).count();
            assert!(lit > 100, "{level:?}: the reminder is drawn ({lit})");
        }
        assert!(size(HudLevel::Off).is_none(), "Off has no panel and no reminder");
        assert!(HANDS_OFF.is_ascii());
    }

    fn ensure_output_dir(dir: &Path) -> bool {
        if mbench_detect::fsread::is_plain_dir(dir) {
            return true;
        }
        let mut missing: Vec<String> = Vec::new();
        let mut cur = dir.to_path_buf();
        while !mbench_detect::fsread::is_plain_dir(&cur) {
            let Some(n) = cur.file_name().and_then(|s| s.to_str()).map(str::to_string) else { return false };
            missing.push(n);
            if !cur.pop() {
                return false;
            }
        }
        for n in missing.into_iter().rev() {
            if mbench_detect::out::ensure_dir_in(&cur, &n).is_err() {
                return false;
            }
            cur.push(n);
        }
        true
    }

    /// Dev aid, not a gate: writes each level with live-shaped data, with no
    /// data and as a warm-up into `MBENCH_HUD_SHOTS_DIR` (else
    /// `runs/2026-12-16/hud-live`).
    #[test]
    #[ignore]
    fn render_hud_levels_to_bmp() {
        let dir = match mbench_detect::sys::env_knob("MBENCH_HUD_SHOTS_DIR") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../runs/2026-12-16/hud-live"),
        };
        assert!(ensure_output_dir(&dir));
        let live = HudData::live(&detail(), Some(&live_frame()), false, config(), 1458);
        let empty = HudData::live(&detail(), None, false, config(), 12);
        let mut log = live_frame();
        log.src = HudSrc::GameLog;
        log.ft = Some((5, vec![10.9, 11.2, 10.7, 10.8, 12.1, 11.0, 10.6, 10.9, 11.4, 13.2, 11.0, 10.8]));
        (log.low1, log.low01, log.worst1s) = (None, None, None);
        let logd = HudData::live(&detail(), Some(&log), false, config(), 600);
        let warm = HudData::live(&detail(), Some(&log), true, config(), 90);
        for (tag, d) in [("live", &live), ("empty", &empty), ("log", &logd), ("warmup", &warm)] {
            for level in [HudLevel::Strip, HudLevel::Advanced, HudLevel::Full] {
                let name = format!("hud-{}-{tag}.bmp", level.word());
                let _ = mbench_detect::out::discard_loose_file_in(&dir, &name);
                assert!(mbench_detect::out::write_new_loose_in(&dir, &name, &render_bmp(level, d, 1.0)).is_ok());
            }
        }
    }
}
