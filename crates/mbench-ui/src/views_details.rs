// SPDX-License-Identifier: GPL-3.0-or-later
//! Results -> Details (P2b): per-scene fps bars, frame-time chart over the run,
//! stutter windows and the full recorded hardware/settings table. Every number
//! comes from the currently shown report; an unrecorded GPU is never replaced by
//! this PC's adapter.

use super::components::*;
use super::views_results::part_tab_label;
use super::*;
use crate::chart;
use crate::gfx::Font;
use crate::kit::{self, BannerKind, ButtonKind, ButtonSize, Ui};
use crate::report::{fg_ratio_line, frame_bands_line, hud_groups, HudGroup, NO_VALUE, light_delta_line, metric_warnings_line, motion_line, still_line, vram_detail_body, FpsBasis, GpuSource, Report};
use crate::shell::{Layout, ResultsTab};
use crate::theme as th;
use crate::theme::Rc;

const PAD: i32 = 20;

impl App {
    fn details_scene_vals(r: &Report) -> Vec<(String, f64, Option<f64>)> {
        r.scenes
            .iter()
            .map(|row| {
                let fps = if r.fps_basis == FpsBasis::Rendered { row.rendered_fps.unwrap_or(row.fps_median) } else { row.fps_median };
                (scene_display(&row.name, row.scene), fps, row.low1_fps)
            })
            .collect()
    }

    fn hw_rows(r: &Report, test_label: &str) -> Vec<(String, String, bool)> {
        let mut rows: Vec<(String, String, bool)> = Vec::new();
        let recorded = r.gpu_source == GpuSource::Recorded;
        if recorded {
            if r.setup_value("Graphics").is_none() && r.setup_value("GPU").is_none() {
                if let Some(g) = &r.gpu {
                    rows.push(("Graphics".into(), g.name.clone(), false));
                }
            }
            if r.setup_value("Driver").is_none() {
                if let Some(d) = r.gpu.as_ref().and_then(|g| g.driver.clone()).or_else(|| r.fp.driver.clone()) {
                    rows.push(("Driver".into(), d, false));
                }
            }
        } else {
            rows.push(("Graphics".into(), "not recorded in this run".into(), true));
            rows.push(("Driver".into(), "not recorded in this run".into(), true));
        }
        for (k, v) in &r.setup {
            if !recorded && (k == "Graphics" || k == "GPU" || k == "Driver") {
                continue;
            }
            rows.push((k.clone(), v.clone(), false));
        }
        if r.setup_value("Test").is_none() && !test_label.is_empty() {
            rows.push(("Test".into(), test_label.to_string(), false));
        }
        if r.setup_value("Preset").is_none() && !r.preset_text.is_empty() {
            rows.push(("Preset".into(), r.preset_text.clone(), false));
        }
        if r.setup_value("Runtime").is_none() && !r.runtime.is_empty() {
            rows.push(("Runtime".into(), r.runtime.join(", "), false));
        }
        if r.setup_value("Game build").is_none() && !r.fp.game_build.as_deref().unwrap_or("").is_empty() {
            rows.push(("Game build".into(), r.fp.game_build.clone().unwrap_or_default(), false));
        }
        if r.setup_value("Frame generation").is_none() {
            if let Some(fg) = &r.fp.frame_gen {
                rows.push(("Frame generation".into(), fg.clone(), false));
            }
        }
        if r.setup_value("Progress overlay").is_none() {
            if let Some(ov) = r.overlay {
                rows.push(("Progress overlay".into(), if ov { "shown during the run".into() } else { "not shown".into() }, false));
            }
        }
        rows
    }

    // -------------------------------------------------------------- geometry

    fn scene_rows_h(r: &Report) -> i32 {
        if r.scenes.is_empty() {
            22
        } else {
            r.scenes.len() as i32 * 30
        }
    }

    fn scene_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let cols = Self::details_scene_vals(r);
        let max = cols.iter().map(|c| c.1).fold(0.0, f64::max);
        let axis = format!("Axis from 0 to {} fps. Score weights the scenes that matter for overall play.", chart::fps_label(chart::nice_max(max)));
        let ah = wrap_h(ui.cv, &axis, Font::regular(12), iw);
        PAD + 24 + 4 + 18 + 8 + Self::scene_rows_h(r) + 8 + ah + PAD
    }

    fn frame_vals(r: &Report) -> (Vec<f64>, Vec<f64>) {
        let solid: Vec<f64> = r.series.iter().map(|x| x.2).filter(|v| v.is_finite() && *v > 0.0).collect();
        let p99: Vec<f64> = r.series.iter().map(|x| x.1).filter(|v| v.is_finite() && *v > 0.0).collect();
        (solid, p99)
    }

    fn frame_note(r: &Report) -> String {
        if r.series.is_empty() {
            return "No frame times were recorded for this run.".into();
        }
        let p99 = r.p99_ms.map(|v| format!(" ({}).", chart::ms_label(v))).unwrap_or_else(|| ".".into());
        let mut t = format!("Each point is one measured stretch of play. Solid line: frame time (1% low). Dashed line: p99 frame time{p99}");
        if r.series.len() == 1 {
            t.push_str(" Only one stretch was measured, so the line is flat.");
        }
        t
    }

    fn frame_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let note = Self::frame_note(r);
        let nh = wrap_h(ui.cv, &note, Font::regular(12), iw);
        if r.series.is_empty() {
            return PAD + 24 + 4 + nh + PAD;
        }
        let xlabels = if r.windows.is_empty() { 0 } else { 20 };
        PAD + 24 + 4 + 10 + 180 + xlabels + 8 + nh + PAD
    }

    /// 0.1.3: one naming scheme for the stutter chart and its note: the part's
    /// own scene label (the run's scene row, else the part's scene table), so
    /// the unscored check scene reads "Check" next to "Flight 1" (it used to
    /// fall back to "Scene 1"). "Scene N" only when neither names it.
    fn part_scene_name(r: &Report, sc: u32) -> String {
        let fallback = format!("Scene {}", sc + 1);
        if let Some(n) = r.scenes.iter().find(|s| s.scene == sc).map(|s| scene_display(&s.name, sc)).filter(|n| *n != fallback) {
            return n;
        }
        scene_display(&crate::report::scene_key(&crate::report::scene_label(&r.pack_id, sc)), sc)
    }

    fn stutter_wins(r: &Report) -> Vec<(u32, f64, f64)> {
        r.windows.iter().map(|w| (w.scene, w.secs.max(0.0), w.per_min())).collect()
    }

    fn stutter_summary(&self, r: &Report) -> String {
        if r.windows.is_empty() {
            return "No stutter data was recorded for this run.".into();
        }
        let total: u64 = r.windows.iter().map(|w| w.hitches).sum();
        let n = r.windows.len();
        // 0.1.5: plain words and a plural that fits ("in 1 windows" before).
        let stretches = if n == 1 { "1 measured stretch".to_string() } else { format!("{n} measured stretches") };
        if total == 0 {
            return format!("No frames over 50 ms in {stretches}.");
        }
        let mut worst: Option<(u32, u64)> = None;
        for w in &r.windows {
            let sum = r.windows.iter().filter(|x| x.scene == w.scene).map(|x| x.hitches).sum::<u64>();
            if worst.is_none_or(|(_, b)| sum > b) {
                worst = Some((w.scene, sum));
            }
        }
        let name = match worst.map(|(sc, _)| Self::part_scene_name(r, sc)) {
            Some(n) if n == "Check" => "the check scene".into(),
            Some(n) => n,
            None => "the last scene".into(),
        };
        let tw = if total == 1 { "1 frame" } else { "frames" };
        let worst = if n == 1 { "It is in" } else { "The worst are in" };
        format!("{total} {tw} over 50 ms in {stretches}. {worst} {name}.")
    }

    fn stutter_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let note = self.stutter_summary(r);
        let nh = wrap_h(ui.cv, &note, Font::regular(12), iw);
        if r.windows.is_empty() {
            return PAD + 24 + 4 + nh + PAD;
        }
        PAD + 24 + 4 + 18 + 6 + 120 + 20 + 8 + nh + PAD
    }

    /// Per-scene R32 metric blocks plus the run-level block; empty for old runs.
    fn detail_metric_sections(r: &Report) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for s in r.scenes.iter().filter(|s| s.has_metrics()) {
            let mut lines = Vec::new();
            if let Some(l) = frame_bands_line(s) {
                lines.push(l);
            }
            if let Some(st) = &s.still {
                lines.push(still_line(st));
            }
            if let Some(m) = &s.motion {
                lines.push(motion_line(m));
            }
            if let Some(v) = &s.vram_headroom {
                lines.push(format!("VRAM headroom: {}", vram_detail_body(v)));
            }
            if let Some(fg) = s.frame_gen_ratio {
                lines.push(fg_ratio_line(fg));
            }
            lines.push(metric_warnings_line(&s.warnings));
            out.push((format!("Scene {} ({})", s.scene + 1, scene_display(&s.name, s.scene)), lines));
        }
        let mut run = Vec::new();
        if let Some(fg) = r.frame_gen_ratio {
            run.push(fg_ratio_line(fg));
        }
        if let Some(v) = &r.vram_headroom {
            run.push(format!("VRAM headroom across the run: {}", vram_detail_body(v)));
        }
        for d in &r.light_deltas {
            run.push(light_delta_line(d));
        }
        if !run.is_empty() {
            out.push(("Across the run".to_string(), run));
        }
        out
    }

    fn metrics_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let sections = Self::detail_metric_sections(r);
        if sections.is_empty() {
            return 0;
        }
        let mut h = PAD + 24 + 6;
        for (i, (title, lines)) in sections.iter().enumerate() {
            h += wrap_h(ui.cv, title, Font::semibold(13), iw) + 4;
            for l in lines {
                h += wrap_h(ui.cv, l, Font::regular(13), iw) + 4;
            }
            if i + 1 < sections.len() {
                h += 6;
            }
        }
        h + PAD
    }

    fn hw_card_h(&self, ui: &Ui, r: &Report, test_label: &str, iw: i32) -> i32 {
        let rows = Self::hw_rows(r, test_label);
        let label_w = 190.min(iw / 3);
        let val_w = (iw - label_w - 12).max(80);
        let mut h = PAD + 24 + 6;
        if rows.is_empty() {
            h += wrap_h(ui.cv, "No hardware or settings were recorded for this run.", Font::regular(13), iw);
        } else {
            for (_, v, _) in &rows {
                h += wrap_h(ui.cv, v, Font::regular(13), val_w).max(22) + 8;
            }
        }
        let foot = "Hardware and settings come only from what the run recorded.";
        h + 4 + wrap_h(ui.cv, foot, Font::regular(12), iw) + PAD
    }

    /// HUD card: three columns side by side when there is room, else stacked.
    fn hud_columns(iw: i32) -> bool {
        iw >= 600
    }

    fn hud_group_h(g: &HudGroup) -> i32 {
        20 + 4 + g.rows.len() as i32 * 24 + if g.bar.is_some() { 6 + 6 } else { 0 }
    }

    fn hud_card_h(&self, iw: i32, r: &Report) -> i32 {
        let groups = hud_groups(r);
        let body = if Self::hud_columns(iw) {
            groups.iter().map(Self::hud_group_h).max().unwrap_or(0)
        } else {
            groups.iter().map(|g| Self::hud_group_h(g) + 12).sum::<i32>() - 12
        };
        PAD + 24 + 6 + body + PAD
    }

    fn paint_hud_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let h = self.hud_card_h(iw, r);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-run-health");
        let ix = x + PAD;
        let top = y + PAD;
        ui.text_left(Rc::new(ix, top, iw, line_h(15)), "Run health", Font::semibold(15), th::FG_TITLE);
        let groups = hud_groups(r);
        let cols = Self::hud_columns(iw);
        let gap = 28;
        let col_w = if cols { (iw - 2 * gap) / 3 } else { iw.min(420) };
        let mut gy = top + 24 + 6;
        for (i, g) in groups.iter().enumerate() {
            let gx = if cols { ix + i as i32 * (col_w + gap) } else { ix };
            let mut ry = if cols { top + 24 + 6 } else { gy };
            ui.text_left(Rc::new(gx, ry, col_w, 20), g.title, Font::semibold(13), th::FAINT);
            ry += 20 + 4;
            for (k, v) in &g.rows {
                ui.text_left(Rc::new(gx, ry, col_w, 22), k, Font::regular(13), th::DIM);
                let col = if v == NO_VALUE { th::FAINT } else { th::FG_TITLE };
                ui.text_right(Rc::new(gx, ry, col_w, 22), v, Font::semibold(13), col);
                ry += 24;
            }
            if let Some(f) = g.bar {
                ui.progress_color(Rc::new(gx, ry + 6, col_w, 6), f, if f >= 0.9 { th::WARN } else { th::ACCENT });
            }
            gy += Self::hud_group_h(g) + 12;
        }
        y + h
    }

    fn opti_warn_h(ui: &Ui, r: &Report, sw: i32) -> i32 {
        if !r.optiscaler_fps {
            return 0;
        }
        (wrap_h(ui.cv, mbench_score::forkoverlay::WARNING, Font::medium(13), (sw - 30).max(40)) + 16).max(40)
    }

    fn render_rows(r: &Report) -> Vec<(String, String)> {
        let mut rows = r.render_config.as_ref().map(crate::report::render_config_rows).unwrap_or_default();
        if let Some(w) = crate::report::preset_mismatch_text(r.preset.as_deref(), r.render_config.as_ref()) {
            rows.push(("Warning".to_string(), w));
        }
        rows
    }

    fn render_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let rows = Self::render_rows(r);
        if rows.is_empty() {
            return 0;
        }
        let label_w = 190.min(iw / 3);
        let val_w = (iw - label_w - 12).max(80);
        let mut h = PAD + 24 + 6;
        for (_, v) in &rows {
            h += wrap_h(ui.cv, v, Font::regular(13), val_w).max(22) + 8;
        }
        h + PAD
    }

    /// small item 6: the run's `RUN_END` codes, one plain line each; an unknown code by its code only.
    fn run_note_rows(r: &Report) -> Vec<String> {
        r.run_end_codes.iter().map(|c| crate::report::run_end_note(c).map_or_else(|| c.clone(), |t| format!("{t} ({c})"))).collect()
    }

    fn run_notes_card_h(&self, ui: &Ui, r: &Report, iw: i32) -> i32 {
        let rows = Self::run_note_rows(r);
        if rows.is_empty() {
            return 0;
        }
        PAD + 24 + 6 + rows.iter().map(|t| wrap_h(ui.cv, t, Font::regular(13), iw) + 8).sum::<i32>() + PAD
    }

    fn paint_run_notes_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let h = self.run_notes_card_h(ui, r, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-run-notes");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw, line_h(15)), "Notes from the run", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 6;
        for t in Self::run_note_rows(r) {
            let th_ = wrap_h(ui.cv, &t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, th_), &t, Font::regular(13), th::FG);
            iy += th_ + 8;
        }
        y + h
    }

    fn details_total(&self, ui: &Ui, sw: i32) -> i32 {
        let head = self.results_header_h(ui, sw);
        let mut h = 18 + head;
        let eh = self.result_error_h(ui, sw);
        if eh > 0 {
            h += eh + 12;
        }
        let Some(s) = self.shown.as_ref() else {
            return h + if self.hist_loading { 60 } else { 116 } + 14;
        };
        if self.loading {
            return h + 60 + 14;
        }
        if self.results.len() > 1 {
            h += 38 + 12;
        }
        let iw = (sw - 2 * PAD).max(120);
        let r = &s.report;
        let wh = Self::opti_warn_h(ui, r, sw);
        if wh > 0 {
            h += wh + 12;
        }
        h += self.full_notes_h(ui, s, sw);
        h += self.scene_grid_h(ui, s, sw);
        h += self.scene_card_h(ui, r, iw) + 12;
        h += self.hud_card_h(iw, r) + 12;
        let mh = self.metrics_card_h(ui, r, iw);
        if mh > 0 {
            h += mh + 12;
        }
        h += self.frame_card_h(ui, r, iw) + 12;
        h += self.stutter_card_h(ui, r, iw) + 12;
        let rh = self.render_card_h(ui, r, iw);
        if rh > 0 {
            h += rh + 12;
        }
        let nh = self.run_notes_card_h(ui, r, iw);
        if nh > 0 {
            h += nh + 12;
        }
        h += self.hw_card_h(ui, r, &s.test_label, iw);
        if !self.result_note.is_empty() {
            h += 8 + wrap_h(ui.cv, &self.result_note, Font::regular(12), sw);
        }
        h + 14
    }

    pub(super) fn view_details(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.details_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.results_header(ui, c.x, c.y, sw);
            let eh = self.result_error_h(ui, sw);
            if eh > 0 {
                self.paint_result_error(ui, c.x, y, sw);
                y += eh + 12;
            }
            let Some(s) = self.shown.as_ref() else {
                if self.hist_loading {
                    card_box(ui, Rc::new(c.x, y, sw, 60), th::SURFACE, th::LINE);
                    ui.text_left(Rc::new(c.x + 16, y, sw - 32, 60), "Reading finished runs...", Font::regular(13), th::DIM);
                    return;
                }
                card_box(ui, Rc::new(c.x, y, sw, 116), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(c.x + 20, y + 18, sw - 40, line_h(15)), "No run selected", Font::semibold(15), th::FG_TITLE);
                ui.text_left(Rc::new(c.x + 20, y + 46, sw - 40, line_h(13)), "Pick a run in History, or start a benchmark from the Benchmark page.", Font::regular(13), th::DIM);
                if ui.button(kit::id_of("details-empty-history"), Rc::new(c.x + 20, y + 68, 150, 32), "Open history", ButtonKind::Default, ButtonSize::Sm, true) {
                    self.queue(Act::ResultsTab(ResultsTab::History));
                }
                if ui.button(kit::id_of("details-empty-start"), Rc::new(c.x + 178, y + 68, 180, 32), "Start a benchmark", ButtonKind::Primary, ButtonSize::Sm, true) {
                    self.queue(Act::Nav(Dest::Benchmark));
                }
                return;
            };
            if self.loading {
                card_box(ui, Rc::new(c.x, y, sw, 60), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(c.x + 16, y, sw - 32, 60), "Reading the run...", Font::regular(13), th::DIM);
                return;
            }
            if self.results.len() > 1 {
                let plabels: Vec<String> = self.results.iter().map(|p| part_tab_label(&p.report.pack_id, &p.test_label)).collect();
                let refs: Vec<&str> = plabels.iter().map(String::as_str).collect();
                let pw = sw.min(620);
                if let Some(i) = ui.tabs(kit::id_of("result-parts"), Rc::new(c.x, y, pw, 38), &refs, self.sel_part.min(self.results.len() - 1), true) {
                    self.queue(Act::Part(i));
                }
                y += 38 + 12;
            }
            let iw = sw - 2 * PAD;
            let r = &s.report;
            if r.optiscaler_fps {
                y += banner_box(ui, c.x, y, sw, BannerKind::Warn, mbench_score::forkoverlay::WARNING) + 12;
            }
            y = self.paint_full_notes(ui, c.x, y, sw, s);
            y = self.paint_scene_grid(ui, c.x, y, sw, s);
            y = self.paint_scene_card(ui, c.x, y, sw, s, iw) + 12;
            y = self.paint_hud_card(ui, c.x, y, sw, r, iw) + 12;
            if self.metrics_card_h(ui, r, iw) > 0 {
                y = self.paint_metrics_card(ui, c.x, y, sw, r, iw) + 12;
            }
            y = self.paint_frame_card(ui, c.x, y, sw, r, iw) + 12;
            y = self.paint_stutter_card(ui, c.x, y, sw, r, iw) + 12;
            if self.render_card_h(ui, r, iw) > 0 {
                y = self.paint_render_card(ui, c.x, y, sw, r, iw) + 12;
            }
            if self.run_notes_card_h(ui, r, iw) > 0 {
                y = self.paint_run_notes_card(ui, c.x, y, sw, r, iw) + 12;
            }
            y = self.paint_hw_card(ui, c.x, y, sw, r, &s.test_label);
            if !self.result_note.is_empty() {
                y += 8;
                let nh = wrap_h(ui.cv, &self.result_note, Font::regular(12), sw);
                ui.text_wrap(Rc::new(c.x, y, sw, nh), &self.result_note, Font::regular(12), th::DIM);
            }
        });
    }

    // --------------------------------------------------------------- sections

    fn paint_scene_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, s: &Shown, iw: i32) -> i32 {
        let r = &s.report;
        let h = self.scene_card_h(ui, r, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-scenes");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw - 260, line_h(15)), "Frames per second by scene", Font::semibold(15), th::FG_TITLE);
        let legend = "bar: median fps - white tick: 1% low";
        ui.text_right(Rc::new(ix + iw - 300, iy, 300, 24), legend, Font::regular(12), th::FAINT);
        iy += 24 + 4;
        ui.text_left(Rc::new(ix, iy, iw, 18), "Scene and frames per second", Font::medium(12), th::FAINT);
        iy += 18 + 8;
        let cols = Self::details_scene_vals(r);
        if cols.is_empty() {
            ui.text_left(Rc::new(ix, iy, iw, 22), "No scene results were recorded in this run.", Font::regular(13), th::DIM);
            return y + h;
        }
        let lw = (iw * 2 / 9).clamp(110, 170);
        let vw = 82;
        let plot_x = ix + lw;
        let plot_w = (iw - lw - vw - 8).max(40);
        let vals: Vec<(f64, f64)> = cols.iter().map(|c| (c.1, c.2.unwrap_or(0.0))).collect();
        let (max, bars) = chart::bars(&vals, plot_w);
        for (n, (c, bar)) in cols.iter().zip(bars.iter()).enumerate() {
            let ry = iy + n as i32 * 30;
            ui.text_left(Rc::new(ix, ry, lw - 10, 24), &c.0, Font::regular(13), th::FG);
            let track = Rc::new(plot_x, ry + 7, plot_w, 12);
            ui.cv.fill_round_rect(track, 4.0, th::BG_SUNKEN);
            if bar.fill > 0 {
                ui.cv.fill_round_rect(Rc::new(plot_x, ry + 7, bar.fill, 12), 4.0, th::ACCENT);
            }
            if c.2.is_some() {
                let tx = (plot_x + bar.min_x - 1).clamp(plot_x, plot_x + plot_w - 2);
                ui.cv.fill_rect(Rc::new(tx, ry + 4, 2, 18), th::FG_TITLE);
            }
            ui.text_right(Rc::new(ix + iw - vw, ry, vw, 24), &format!("{} fps", chart::fps_label(c.1)), Font::semibold(13), th::FG_TITLE);
            let _ = ry;
        }
        iy += Self::scene_rows_h(r) + 8;
        let axis = format!("Axis from 0 to {} fps. Score weights the scenes that matter for overall play.", chart::fps_label(max));
        let ah = wrap_h(ui.cv, &axis, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, ah), &axis, Font::regular(12), th::FAINT);
        y + h
    }

    fn paint_metrics_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let h = self.metrics_card_h(ui, r, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-metrics");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw, line_h(15)), "Detailed metrics", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 6;
        let sections = Self::detail_metric_sections(r);
        for (i, (title, lines)) in sections.iter().enumerate() {
            let th_ = wrap_h(ui.cv, title, Font::semibold(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, th_), title, Font::semibold(13), th::FG_TITLE);
            iy += th_ + 4;
            for l in lines {
                let lh = wrap_h(ui.cv, l, Font::regular(13), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, lh), l, Font::regular(13), th::FG);
                iy += lh + 4;
            }
            if i + 1 < sections.len() {
                iy += 6;
            }
        }
        y + h
    }

    fn paint_frame_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let h = self.frame_card_h(ui, r, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-frame-time");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw, line_h(15)), "Frame time over the run", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        let note = Self::frame_note(r);
        let nh = wrap_h(ui.cv, &note, Font::regular(12), iw);
        if r.series.is_empty() {
            ui.text_wrap(Rc::new(ix, iy, iw, nh), &note, Font::regular(12), th::DIM);
            return y + h;
        }
        let (solid, p99) = Self::frame_vals(r);
        let top = solid.iter().chain(p99.iter()).copied().fold(0.0f64, f64::max);
        let ymax = chart::nice_max(top.max(1.0));
        iy += 10;
        let gutter = 54;
        let plot = Rc::new(ix + gutter, iy, (iw - gutter - 10).max(60), 180);
        ui.cv.fill_round_rect(plot, 6.0, th::BG_SUNKEN);
        for t in chart::y_ticks(0.0, ymax, plot.h, 28) {
            let ty = plot.bottom() - ((t / ymax) * f64::from(plot.h)).round() as i32;
            let ty = ty.clamp(plot.y, plot.bottom());
            ui.cv.fill_rect(Rc::new(plot.x, ty, plot.w, 1), th::GRID);
            let label = if (t - ymax).abs() < 1e-6 { format!("{} ms", if t >= 10.0 { format!("{t:.0}") } else { format!("{t:.1}") }) } else if t >= 10.0 { format!("{t:.0}") } else { format!("{t:.1}") };
            ui.text_right(Rc::new(ix, ty - 9, gutter - 8, 18), &label, Font::regular(12), th::FAINT);
        }
        let pts = chart::line_points_range(&solid, 0.0, ymax, &plot);
        if pts.len() >= 2 {
            let poly: Vec<(f32, f32)> = pts.iter().map(|&(px, py)| (px as f32, py as f32)).collect();
            ui.cv.polyline(&poly, th::ACCENT, 2.0);
        }
        // 0.1.5: really dashed (it drew every other segment solid), as the note says.
        let ppts = chart::line_points_range(&p99, 0.0, ymax, &plot);
        if ppts.len() >= 2 {
            let poly: Vec<(f32, f32)> = ppts.iter().map(|&(px, py)| (px as f32, py as f32)).collect();
            for (a, b) in chart::dashes(&poly, 6.0, 4.0) {
                ui.cv.line(a.0, a.1, b.0, b.1, th::SAND, 1.5);
            }
        }
        iy = plot.bottom();
        let total_secs: f64 = r.windows.iter().map(|w| w.secs.max(0.0)).sum();
        if total_secs > 0.0 {
            iy += 4;
            let lw = 56;
            for k in 0..5 {
                let frac = k as f64 / 4.0;
                let lx = plot.x + ((frac * f64::from(plot.w)).round() as i32);
                let rx = (lx - lw / 2).clamp(ix, ix + iw - lw);
                let t = (total_secs * frac).round() as u64;
                ui.text_center(Rc::new(rx, iy, lw, 16), &crate::view::mmss(t), Font::regular(12), th::FAINT);
            }
            iy += 20;
        }
        iy += 8;
        ui.text_wrap(Rc::new(ix, iy, iw, nh), &note, Font::regular(12), th::FAINT);
        y + h
    }

    fn paint_stutter_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let h = self.stutter_card_h(ui, r, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-stutters");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw - 260, line_h(15)), "Stutters over the run", Font::semibold(15), th::FG_TITLE);
        ui.text_right(Rc::new(ix + iw - 300, iy, 300, 24), "frames over 50 ms, per minute", Font::regular(12), th::FAINT);
        iy += 24 + 4;
        let note = self.stutter_summary(r);
        let nh = wrap_h(ui.cv, &note, Font::regular(12), iw);
        if r.windows.is_empty() {
            ui.text_wrap(Rc::new(ix, iy, iw, nh), &note, Font::regular(12), th::DIM);
            return y + h;
        }
        iy += 18 + 6;
        let gutter = 32;
        let plot = Rc::new(ix + gutter, iy, (iw - gutter - 8).max(60), 120);
        let wins = Self::stutter_wins(r);
        let (max, bars) = chart::timeline(&wins, &plot);
        ui.cv.fill_round_rect(plot, 6.0, th::BG_SUNKEN);
        ui.cv.fill_rect(Rc::new(plot.x, plot.bottom() - 1, plot.w, 1), th::GRID);
        let top_y = plot.bottom() - plot.h;
        ui.cv.fill_rect(Rc::new(plot.x, top_y, plot.w, 1), th::GRID);
        ui.text_right(Rc::new(ix, plot.y, gutter - 6, 16), &format!("{max:.0}"), Font::regular(12), th::FAINT);
        ui.text_right(Rc::new(ix, plot.bottom() - 9, gutter - 6, 16), "0", Font::regular(12), th::FAINT);
        for b in &bars {
            if b.h > 0 {
                let bh = b.h.min(plot.h);
                ui.cv.fill_round_rect(Rc::new(b.x, plot.bottom() - bh, b.w.max(2), bh), 1.5, th::ACCENT);
            }
        }
        // Scene names below the plot, each inside its own time span (never over the bars).
        let total: f64 = wins.iter().map(|w| w.1).sum();
        let mut spans: Vec<(u32, i32, i32)> = Vec::new();
        let mut t = 0.0;
        for (sc, secs, _) in &wins {
            let x0 = if total > 0.0 { (t / total * f64::from(plot.w)).round() as i32 } else { 0 };
            t += secs.max(0.0);
            let x1 = if total > 0.0 { (t / total * f64::from(plot.w)).round() as i32 } else { 0 };
            if let Some(last) = spans.last_mut().filter(|l| l.0 == *sc) {
                last.2 = x1;
            } else {
                spans.push((*sc, x0, x1));
            }
        }
        let ly = plot.bottom() + 4;
        for (sc, x0, x1) in spans {
            let w = (x1 - x0).max(0);
            if w < 12 {
                continue;
            }
            let name = Self::part_scene_name(r, sc);
            ui.text_left(Rc::new(plot.x + x0, ly, w, 16), &name, Font::regular(12), th::FAINT);
        }
        iy = ly + 20 + 8;
        ui.text_wrap(Rc::new(ix, iy, iw, nh), &note, Font::regular(12), th::FAINT);
        y + h
    }

    fn paint_render_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, iw: i32) -> i32 {
        let rows = Self::render_rows(r);
        let h = self.render_card_h(ui, r, iw);
        if rows.is_empty() {
            return y + h;
        }
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-render-config");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw, line_h(15)), "Render config", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 6;
        let label_w = 190.min(iw / 3);
        let val_w = (iw - label_w - 12).max(80);
        for (k, v) in &rows {
            let vh = wrap_h(ui.cv, v, Font::regular(13), val_w).max(22);
            ui.text_left(Rc::new(ix, iy, label_w - 10, 22), k, Font::medium(12), th::DIM);
            ui.text_wrap(Rc::new(ix + label_w, iy, val_w, vh), v, Font::regular(13), th::FG);
            ui.cv.fill_rect(Rc::new(ix, iy + vh + 3, iw, 1), th::LINE);
            iy += vh + 8;
        }
        y + h
    }

    fn paint_hw_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, r: &Report, test_label: &str) -> i32 {
        let iw = sw - 2 * PAD;
        let h = self.hw_card_h(ui, r, test_label, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "details-hardware");
        let ix = x + PAD;
        let mut iy = y + PAD;
        ui.text_left(Rc::new(ix, iy, iw, line_h(15)), "Hardware and settings", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 6;
        let rows = Self::hw_rows(r, test_label);
        let label_w = 190.min(iw / 3);
        let val_w = (iw - label_w - 12).max(80);
        if rows.is_empty() {
            ui.text_wrap(Rc::new(ix, iy, iw, 22), "No hardware or settings were recorded for this run.", Font::regular(13), th::DIM);
        } else {
            for (k, v, unrecorded) in &rows {
                let vh = wrap_h(ui.cv, v, Font::regular(13), val_w).max(22);
                ui.text_left(Rc::new(ix, iy, label_w - 10, 22), k, Font::medium(12), th::DIM);
                ui.text_wrap(Rc::new(ix + label_w, iy, val_w, vh), v, Font::regular(13), if *unrecorded { th::WARN } else { th::FG });
                ui.cv.fill_rect(Rc::new(ix, iy + vh + 3, iw, 1), th::LINE);
                iy += vh + 8;
            }
        }
        let foot = "Hardware and settings come only from what the run recorded.";
        ui.text_wrap(Rc::new(ix, iy + 4, iw, wrap_h(ui.cv, foot, Font::regular(12), iw)), foot, Font::regular(12), th::FAINT);
        let _ = iy;
        y + h
    }
}

/// HUD card render tests: the Summary and Details screens drawn off-screen with
/// the new numbers, an old run (dashes, no warning) and the counter warning.
#[cfg(test)]
mod hud_tests {
    use super::*;
    use mbench_score::metrics::{PipelineStats, VramHeadroom};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};

    fn report(hud: bool) -> Report {
        let row = |scene: u32, name: &str, fps: f64| report::SceneRow {
            scene,
            name: name.into(),
            fps_median: fps,
            fps_min: fps * 0.8,
            cv_pct: Some(1.0),
            noise: "ok".into(),
            low1_fps: Some(fps * 0.7),
            p99_ms: Some(24.0),
            low01_fps: None,
            longest_ms: None,
            rendered_fps: Some(fps),
            displayed_fps: None,
            hitches_per_min: Some(0.0),
            gpu_bound_pct: None,
            crowd: None,
            p50_ms: None,
            p90_ms: None,
            p95_ms: None,
            p999_ms: None,
            min_frame_fps: None,
            pct_gt_33ms: None,
            pct_gt_50ms: None,
            low_1s_fps: None,
            still: None,
            motion: None,
            warnings: vec![],
            vram_headroom: None,
            frame_gen_ratio: None,
        };
        let mut r = Report { pack_id: "v02".into(), score: Some(72.4), overall_fps: Some(55.0), low1_fps: Some(38.5), p99_ms: Some(24.0), rendered_fps: Some(55.0), fps_basis: FpsBasis::Rendered, scenes: vec![row(0, "flight-hwy", 61.2), row(1, "vista-static", 49.0)], ..Report::empty() };
        if hud {
            r.low01_fps = Some(24.5);
            r.longest_ms = Some(80.0);
            r.worst_1s_fps = Some(33.0);
            r.pipelines = Some(PipelineStats { made: Some(84069), waits: Some(2), longest_wait_ms: Some(1012) });
            r.vram_headroom = Some(VramHeadroom { peak_used_mb: 10274, min_budget_mb: 11765, peak_pct: 87.3, over_90_pct: 0.0, above_90_s: 0.0, total_s: 60.0, drops: 0, samples: 12 });
            r.optiscaler_fps = true;
            r.warnings = vec![mbench_score::forkoverlay::WARNING.to_string()];
        }
        r
    }

    /// Every text drawn on the Summary and the Details tab for `r` (wide window).
    fn draw(r: Report) -> (Vec<String>, Vec<String>) {
        let fake = mbench_testkit::FakeProfile::new();
        fake.make_bench_copy();
        let repo = fake.root().join("repo");
        mbench_testkit::mkdir(&repo, "packs");
        let exe = mbench_testkit::put(fake.root(), "app/mbench.exe", b"MZ");
        let host = Host::from_env(fake.host_env(), repo, Some(exe));
        // SAFETY: a hidden helper window owned by this test.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap() };
        let mut app = on_create_with(hwnd, host);
        app.launcher_lock_name = format!(r"Local\mbench-launcher-hudtest-{}", std::process::id());
        app._mutex = None;
        app.scale = 1.0;
        app.monitor_px = None;
        app.ui_state.borrow_mut().audit = true;
        app.hist_loading = false;
        app.loading = false;
        app.error = None;
        app.results.clear();
        let mut s = Shown::new("Standard benchmark".into(), "2026-12-16 06:40".into(), None);
        s.report = r;
        s.status = Some(HistoryStatus::Valid);
        s.status_text = "All scenes measured".into();
        app.shown = Some(s);
        app.dest = Dest::Results;
        let mut out = Vec::new();
        for tab in [ResultsTab::Summary, ResultsTab::Details] {
            app.results_tab = tab;
            let _ = app.render_to_canvas(1400, 3000);
            out.push(app.last_frame.borrow().texts.iter().map(|t| t.text.clone()).collect::<Vec<String>>());
        }
        // The hidden helper window ends with the test process (window-changing calls stay in ui.rs, SECUI-5).
        let details = out.pop().unwrap_or_default();
        (out.pop().unwrap_or_default(), details)
    }

    fn has(t: &[String], needle: &str) -> bool {
        t.iter().any(|x| x.contains(needle))
    }

    #[test]
    fn summary_and_details_show_the_hud_numbers_and_the_counter_warning() {
        let (sum, det) = draw(report(true));
        assert!(has(&sum, "Frame pacing: 0.1% low 24.5 fps, longest frame 80.0 ms"), "{sum:?}");
        assert!(has(&sum, "OptiScaler's FPS counter was on during this run."), "{sum:?}");
        assert!(has(&sum, "1% low"), "the hero tile stays");
        for want in ["Run health", "Frame pacing", "Video memory", "Shader pipelines", "0.1% low", "24.5 fps", "80.0 ms", "Worst 1 s", "33.0 fps", "10,274 MB", "11,765 MB", "87 %", "84,069", "Made the game wait", "1012 ms", "OptiScaler's FPS counter was on during this run."] {
            assert!(has(&det, want), "{want}: {det:?}");
        }
    }

    /// 0.1.3 fault: the stutter chart's axis read "Scene 1, Flight 1, Flight 2,
    /// Flight 3" (the unscored check scene fell back to "Scene N"). One scheme
    /// now: the part's own scene labels, the check scene "Check".
    #[test]
    fn stutter_chart_names_every_scene_by_the_parts_own_labels() {
        let mut r = report(false);
        let base = r.scenes[0].clone();
        r.scenes = ["flight-hwy", "flight-city-entry", "flight-low-square"].iter().enumerate().map(|(i, n)| report::SceneRow { scene: i as u32 + 1, name: (*n).into(), ..base.clone() }).collect();
        r.windows = (0..4).map(|sc| report::WinRow { scene: sc, secs: 30.0, hitches: if sc == 0 { 9 } else { 1 } }).collect();
        let names: Vec<String> = (0..4).map(|sc| App::part_scene_name(&r, sc)).collect();
        assert_eq!(names, ["Check", "Flight 1", "Flight 2", "Flight 3"]);
        let (_, det) = draw(r.clone());
        for want in ["Check", "Flight 1", "Flight 2", "Flight 3", "The worst are in the check scene."] {
            assert!(det.iter().any(|t| t.contains(want)), "{want}: {det:?}");
        }
        assert!(!det.iter().any(|t| t == "Scene 1"), "{det:?}");
    }

    #[test]
    fn an_old_run_renders_with_dashes_and_no_warning() {
        let (sum, det) = draw(report(false));
        assert!(!has(&sum, "Frame pacing") && !has(&sum, "OptiScaler"), "{sum:?}");
        assert!(has(&det, "Run health") && has(&det, "Longest frame") && has(&det, "Made while loading"), "{det:?}");
        assert!(det.iter().filter(|t| t.as_str() == crate::report::NO_VALUE).count() >= 9, "dashes for every unrecorded number: {det:?}");
        assert!(!has(&det, "OptiScaler"), "{det:?}");
    }

    /// small item 6: the RUN_END codes are listed under Details (not Summary), one plain
    /// sentence each; an unknown code is shown by its code only.
    #[test]
    fn details_lists_the_run_end_codes_as_notes_from_the_run() {
        let line = r#"{"t_ms":9,"attrs":{"codes":"DIRECTOR_DRIFT,DIRECTOR_SPIKE,WEATHER_UNVERIFIED,SOME_NEW_CODE,bad code","status":"ok","valid":true},"code":"RUN_END","level":"INFO"}"#;
        let codes = crate::report::run_end_codes_of(&format!("{{\"code\":\"RUN_START\"}}\n{line}\n"));
        assert_eq!(codes, ["DIRECTOR_DRIFT", "DIRECTOR_SPIKE", "WEATHER_UNVERIFIED", "SOME_NEW_CODE"]);
        assert!(crate::report::run_end_codes_of("{\"code\":\"RUN_START\"}").is_empty());
        let mut r = report(false);
        r.run_end_codes = codes;
        let (sum, det) = draw(r);
        assert!(has(&det, "Notes from the run"), "{det:?}");
        assert!(has(&det, "The scene script took longer than usual on some steps. The result still counts. (DIRECTOR_DRIFT)"), "{det:?}");
        assert!(has(&det, "unusually long step") && has(&det, "(WEATHER_UNVERIFIED)"), "{det:?}");
        assert!(det.iter().any(|t| t == "SOME_NEW_CODE"), "unknown code by its code only: {det:?}");
        assert!(!has(&sum, "Notes from the run"), "{sum:?}");
        let (_, det) = draw(report(false));
        assert!(!has(&det, "Notes from the run"), "no card without codes");
    }
}
