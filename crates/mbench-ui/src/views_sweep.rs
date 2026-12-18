// SPDX-License-Identifier: GPL-3.0-or-later
//! Results -> Sweep (P2b): queue of setups (cap 8), repeat order, progress and
//! the results table with the best 1% low marked. Queue behaviour and the sweep
//! worker stay in sweep.rs / the existing App actions.

use super::components::*;
use super::*;
use crate::chart;
use crate::gfx::{Font, HAlign};
use crate::kit::{self, ButtonKind, ButtonSize, Ui};
use crate::shell::Layout;
use crate::sweep;
use crate::theme as th;
use crate::theme::Rc;

struct SweepBtn {
    label: String,
    act: Act,
    enabled: bool,
    kind: ButtonKind,
    w: i32,
    ox: i32,
    oy: i32,
}

fn sweep_btn_id(a: &Act) -> &'static str {
    match a {
        Act::SweepAdd => "sweep-add",
        Act::SweepUps => "sweep-ups",
        Act::SweepRes => "sweep-res",
        Act::SweepClear => "sweep-clear",
        Act::SweepRepeat => "sweep-repeat",
        _ => "sweep-other",
    }
}

impl App {
    fn sweep_rows(&self) -> &[sweep::Row] {
        if let Some(sw) = &self.sweep {
            &sw.rows
        } else {
            &self.sweep_last
        }
    }

    fn sweep_buttons(&self, ui: &Ui, iw: i32) -> (Vec<SweepBtn>, i32) {
        let idle = !self.running() && self.sweep.is_none();
        let q = &self.sweep_q.items;
        let rep_label = sweep::REPEATS[self.sweep_rep % sweep::REPEATS.len()].2;
        let specs: Vec<(String, Act, bool, ButtonKind)> = vec![
            ("Add current setup".into(), Act::SweepAdd, idle, ButtonKind::Default),
            ("All upscaler modes".into(), Act::SweepUps, idle, ButtonKind::Default),
            ("All resolutions".into(), Act::SweepRes, idle, ButtonKind::Default),
            ("Clear queue".into(), Act::SweepClear, idle && !q.is_empty(), ButtonKind::Default),
            (format!("Repeat: {rep_label}"), Act::SweepRepeat, idle, ButtonKind::Default),
        ];
        let mut out = Vec::new();
        let mut widths = Vec::new();
        for (label, act, en, kind) in specs {
            let w = (ui.measure(&label, Font::medium(13)).0.ceil() as i32 + 28).max(90);
            widths.push(w);
            out.push(SweepBtn { label, act, enabled: en, kind, w, ox: 0, oy: 0 });
        }
        let (pos, fh) = flow(&widths, iw, 8, 8, 28);
        for (b, (ox, oy)) in out.iter_mut().zip(pos) {
            b.ox = ox;
            b.oy = oy;
        }
        (out, fh)
    }

    fn sweep_queue_h(&self, ui: &Ui, iw: i32) -> i32 {
        let msg_h = if self.sweep_msg.is_empty() { 0 } else { 8 + wrap_h(ui.cv, &self.sweep_msg, Font::regular(13), iw) };
        let rows_h = if self.sweep_q.items.is_empty() { 24 } else { self.sweep_q.items.len() as i32 * 32 };
        let (_, fh) = self.sweep_buttons(ui, iw);
        20 + 24 + 4 + rows_h + 10 + fh + 10 + 36 + msg_h + 20
    }

    fn sweep_progress_text(&self) -> Option<String> {
        let sw = self.sweep.as_ref()?;
        let cur = sw.current()?;
        let done = sw.rows.len();
        let total = sw.queue.len();
        let base = format!("Measuring {done} of {total} done: {}", sweep::label(cur));
        if self.sweep_stop {
            Some(format!("Stopping after this run... {base}"))
        } else {
            Some(base)
        }
    }

    fn sweep_results_h(&self, ui: &Ui, iw: i32) -> i32 {
        let rows = self.sweep_rows();
        let prog = self.sweep_progress_text();
        let prog_h = prog.as_ref().map_or(0, |t| wrap_h(ui.cv, t, Font::regular(13), iw) + 6 + 8 + 6);
        if rows.is_empty() {
            let note = "No sweep results yet. Add setups to the queue and start a sweep above.";
            return 20 + 24 + 4 + prog_h + wrap_h(ui.cv, note, Font::regular(13), iw) + 20;
        }
        let foot = "Green: the best 1% low of the sweep (smoothest).";
        let foot_h = wrap_h(ui.cv, foot, Font::regular(12), iw);
        20 + 24 + 4 + prog_h + 28 + rows.len() as i32 * 32 + 8 + foot_h + 20
    }

    fn sweep_total(&self, ui: &Ui, sw: i32) -> i32 {
        let mut h = 18 + self.results_header_h(ui, sw);
        let iw = (sw - 40).max(120);
        h += self.sweep_queue_h(ui, iw) + 12;
        h += self.sweep_results_h(ui, iw);
        h + 14
    }

    fn paint_queue_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.sweep_queue_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "sweep-queue");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw - 260, 24), "Queue", Font::semibold(15), th::FG_TITLE);
        let test = match self.selected_choice() {
            Some(c) => c.title().to_string(),
            None => "no test".into(),
        };
        let rep = sweep::REPEATS[self.sweep_rep % sweep::REPEATS.len()].2;
        ui.text_right(Rc::new(ix + iw - 320, iy, 320, 24), &format!("{test} - {rep}"), Font::regular(12), th::FAINT);
        iy += 24 + 4;
        if self.sweep_q.items.is_empty() {
            ui.text_left(Rc::new(ix, iy, iw, 24), "The queue is empty. Add the current setup or a whole set of presets below.", Font::regular(13), th::DIM);
            iy += 24;
        } else {
            let idle = !self.running() && self.sweep.is_none();
            for (i, item) in self.sweep_q.items.iter().enumerate() {
                let ry = iy + i as i32 * 32;
                if i > 0 {
                    ui.cv.fill_rect(Rc::new(ix, ry, iw, 1), th::LINE);
                }
                ui.text_left(Rc::new(ix + 2, ry, 26, 32), &format!("{}", i + 1), Font::medium(13), th::FAINT);
                ui.text_left(Rc::new(ix + 30, ry, iw - 30 - 80, 32), &sweep::label(*item), Font::regular(14), th::FG);
                if ui.button(kit::id_of(&format!("sweep-del-{i}")), Rc::new(ix + iw - 74, ry + 3, 74, 26), "Remove", ButtonKind::Danger, ButtonSize::Sm, idle) {
                    self.queue(Act::SweepDel(i));
                }
            }
            iy += self.sweep_q.items.len() as i32 * 32;
        }
        iy += 10;
        let (btns, fh) = self.sweep_buttons(ui, iw);
        for b in btns {
            if ui.button(kit::id_of(sweep_btn_id(&b.act)), Rc::new(ix + b.ox, iy + b.oy, b.w, 28), &b.label, b.kind, ButtonSize::Sm, b.enabled) {
                self.queue(b.act);
            }
        }
        iy += fh + 10;
        // Start / stop row.
        let idle = !self.running() && self.sweep.is_none();
        let can_start = idle && !self.sweep_q.items.is_empty();
        if self.sweep.is_some() {
            let stop_en = !self.sweep_stop;
            let label = if self.sweep_stop { "Stopping after this run..." } else { "Stop sweep" };
            if ui.button(kit::id_of("sweep-stop"), Rc::new(ix, iy, 170, 36), label, ButtonKind::Danger, ButtonSize::Md, stop_en) {
                self.queue(Act::SweepStop);
            }
            let hint = "The sweep stops after the run in progress. Results so far are kept.";
            let hx = ix + 170 + 10;
            if iw - 180 > 80 {
                ui.text_left(Rc::new(hx, iy, iw - 180, 36), hint, Font::regular(12), th::FAINT);
            }
        } else {
            if ui.button(kit::id_of("sweep-go"), Rc::new(ix, iy, 150, 36), "Start sweep", ButtonKind::Primary, ButtonSize::Md, can_start) {
                self.queue(Act::SweepGo);
            }
            let hint = if self.sweep_q.items.is_empty() { "Add at least one setup to start." } else { "Each queued preset runs once, one after another. A sweep needs a free PC for a while." };
            let hx = ix + 150 + 10;
            if iw - 160 > 80 {
                ui.text_left(Rc::new(hx, iy, iw - 160, 36), hint, Font::regular(12), th::FAINT);
            }
        }
        iy += 36;
        if !self.sweep_msg.is_empty() {
            iy += 8;
            let mh = wrap_h(ui.cv, &self.sweep_msg, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, mh), &self.sweep_msg, Font::regular(13), th::DIM);
        }
        y + h
    }

    fn paint_results_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.sweep_results_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "sweep-results");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw - 220, 24), "Sweep results", Font::semibold(15), th::FG_TITLE);
        if let Some(sw_) = &self.sweep {
            let done = sw_.rows.len();
            let total = sw_.queue.len();
            let pct: i32 = self.view.as_ref().map_or((done * 100 / total.max(1)) as i32, |v| v.overall_pct.clamp(0, 100) as i32);
            ui.text_right(Rc::new(ix + iw - 200, iy, 200, 24), &format!("{pct}%"), Font::medium(13), th::FG);
        }
        iy += 24 + 4;
        if let Some(t) = self.sweep_progress_text() {
            let ph = wrap_h(ui.cv, &t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, ph), &t, Font::regular(13), th::WARN);
            iy += ph + 6;
            let frac = self.view.as_ref().map_or(0.0, |v| f64::from(v.overall_pct.clamp(0, 100)) / 100.0);
            ui.progress(Rc::new(ix, iy, iw, 8), frac);
            iy += 8 + 6;
        }
        let rows_all: Vec<sweep::Row> = self.sweep_rows().to_vec();
        if rows_all.is_empty() {
            let note = "No sweep results yet. Add setups to the queue and start a sweep above.";
            let nh = wrap_h(ui.cv, note, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(13), th::DIM);
            return y + h;
        }
        let usable = iw;
        let (fps_w, low_w, st_w, score_w) = (80, 80, 110, 80);
        let setup_w = (usable - 24 - fps_w - low_w - st_w - score_w).max(140);
        let cols = [
            HeadCol { label: "Setup", width: setup_w, align: HAlign::Left, tip: "" },
            HeadCol { label: "FPS", width: fps_w, align: HAlign::Right, tip: crate::pages::tip("fps") },
            HeadCol { label: "1% low", width: low_w, align: HAlign::Right, tip: crate::pages::tip("low") },
            HeadCol { label: "Stutters/min", width: st_w, align: HAlign::Right, tip: crate::pages::tip("stutters") },
            HeadCol { label: "Score", width: score_w, align: HAlign::Right, tip: crate::pages::tip("score_col") },
        ];
        paint_header(ui, Rc::new(ix, iy, usable + 24, 28), &cols);
        ui.cv.fill_rect(Rc::new(ix, iy + 27, iw, 1), th::LINE);
        iy += 28;
        let best = sweep::best_of(&rows_all);
        for (i, r) in rows_all.iter().enumerate() {
            let is_best = best == Some(i);
            let ry = iy + i as i32 * 32;
            if is_best {
                ui.cv.fill_round_rect(Rc::new(ix, ry + 1, iw, 30), 6.0, th::OK_SOFT);
            }
            let label = if is_best { format!("{} - best 1% low", sweep::label(r.setup)) } else { sweep::label(r.setup) };
            let fps = r.fps.map_or_else(|| "-".to_string(), chart::fps_label);
            let low = r.low1_fps.map_or_else(|| "-".to_string(), chart::fps_label);
            let st = r.stutters_per_min.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
            let score = r.score.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
            let cells = [
                kit::Cell::text(&label, setup_w).colored(if is_best { th::OK } else { th::FG_TITLE }),
                kit::Cell::num(&fps, fps_w).strong(),
                kit::Cell::num(&low, low_w).colored(if is_best { th::OK } else { th::FG }),
                kit::Cell::num(&st, st_w),
                kit::Cell::num(&score, score_w),
            ];
            paint_cells(ui, Rc::new(ix, ry, usable + 24, 32), &cells);
            ui.cv.fill_rect(Rc::new(ix + 8, ry + 31, iw - 16, 1), th::LINE);
        }
        iy += rows_all.len() as i32 * 32 + 8;
        let foot = "Green: the best 1% low of the sweep (smoothest).";
        let fh = wrap_h(ui.cv, foot, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, fh), foot, Font::regular(12), th::FAINT);
        let _ = iy;
        y + h
    }

    pub(super) fn view_sweep(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.sweep_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.results_header(ui, c.x, c.y, sw);
            let iw = sw - 40;
            y = self.paint_queue_card(ui, c.x, y, sw, iw) + 12;
            let _ = self.paint_results_card(ui, c.x, y, sw, iw);
        });
    }
}
