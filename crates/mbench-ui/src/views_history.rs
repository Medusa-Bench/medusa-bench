// SPDX-License-Identifier: GPL-3.0-or-later
//! Results -> History (P2b): every finished run, newest first, with status chips,
//! expandable chained sessions (one row per session, parts listed inside), a
//! test filter and two-run compare selection.

use super::components::*;
use super::*;
use crate::chart;
use crate::gfx::{Font, HAlign};
use crate::history::{HistoryEntry, HistoryStatus};
use crate::kit::{self, BadgeKind, ButtonKind, ButtonSize, Ui};
use crate::shell::Layout;
use crate::theme as th;
use crate::theme::Rc;

/// 0.1.6: the Website cell: a badge that opens the page (every part is up) or the result
/// (only some are, where "Upload the rest" is), with its sentence as the tooltip.
fn site_chip(e: &HistoryEntry) -> Option<(&'static str, BadgeKind, String)> {
    if e.online.complete() {
        Some(("On site", BadgeKind::Ok, format!("{}. Click to open its page.", crate::online::ON_SITE_TEXT)))
    } else if e.online.any() {
        Some(("Incomplete", BadgeKind::Warn, format!("{}. Click to open the result and upload the rest.", e.online.line().unwrap_or_default())))
    } else {
        None
    }
}

/// 0.1.6: Settings is at least as wide as before; Test keeps at least this much.
const SET_MIN_W: i32 = 116;
const TEST_MIN_W: i32 = 130;

fn chip_of(e: &HistoryEntry) -> (&'static str, BadgeKind) {
    if e.personal {
        return ("Personal", BadgeKind::Accent);
    }
    match e.status {
        HistoryStatus::Valid => ("Valid", BadgeKind::Ok),
        HistoryStatus::Partial => ("Partial", BadgeKind::Warn),
        HistoryStatus::EndedEarly => ("Ended early", BadgeKind::Bad),
        HistoryStatus::Invalid => ("Invalid", BadgeKind::Bad),
    }
}

fn part_chip(p: &crate::history::HistoryPart) -> (&'static str, BadgeKind) {
    if p.personal {
        return ("Personal", BadgeKind::Accent);
    }
    match p.status {
        HistoryStatus::Valid => ("Valid", BadgeKind::Ok),
        HistoryStatus::Partial => ("Partial", BadgeKind::Warn),
        HistoryStatus::EndedEarly => ("Ended early", BadgeKind::Bad),
        HistoryStatus::Invalid => ("Invalid", BadgeKind::Bad),
    }
}

impl App {
    fn hist_labels(&self) -> Vec<String> {
        let mut v: Vec<String> = vec!["All tests".into()];
        for e in &self.entries {
            if !v.contains(&e.test_label) {
                v.push(e.test_label.clone());
            }
        }
        v
    }

    fn hist_filter_idx(&self) -> usize {
        let n = self.hist_labels().len();
        self.hist_filter.min(n.saturating_sub(1))
    }

    pub(super) fn hist_filtered(&self) -> Vec<usize> {
        let labels = self.hist_labels();
        let fi = self.hist_filter_idx();
        let want = labels.get(fi).cloned().unwrap_or_else(|| "All tests".into());
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| fi == 0 || e.test_label == want)
            .map(|(i, _)| i)
            .collect()
    }

    fn hist_any_chained(&self, list: &[usize]) -> bool {
        list.iter().any(|&i| self.entries.get(i).is_some_and(|e| e.chained))
    }

    fn hist_parts_expanded(&self, i: usize) -> bool {
        self.hist_expanded == Some(i) && self.entries.get(i).is_some_and(|e| e.chained && !e.parts.is_empty())
    }

    fn hist_row_h(&self, i: usize) -> i32 {
        let mut h = 36;
        if self.hist_parts_expanded(i) {
            h += self.entries.get(i).map_or(0, |e| e.parts.len() as i32) * 30 + 4;
        }
        h
    }

    fn hist_table_h(&self, list: &[usize]) -> i32 {
        28 + list.iter().map(|&i| self.hist_row_h(i)).sum::<i32>()
    }

    fn history_total(&self, ui: &Ui, sw: i32) -> i32 {
        let mut h = 18 + self.results_header_h(ui, sw);
        h += self.result_note_h(ui, sw);
        h += self.skipped_notice_h(ui, sw);
        h += 38 + 10;
        if self.hist_loading && self.entries.is_empty() {
            return h + 60 + 14;
        }
        if self.entries.is_empty() {
            let t = self.history_empty_text();
            return h + 20 + wrap_h(ui.cv, t, Font::regular(13), sw - 40) + 12 + 32 + 20 + 14;
        }
        let list = self.hist_filtered();
        h += self.hist_table_h(&list);
        let foot = format!("{} runs, last 50 kept. Chained runs show as one result. Click a run to open its result.", self.entries.len());
        h += 10 + wrap_h(ui.cv, &foot, Font::regular(12), sw);
        h + 14
    }

    fn history_empty_text(&self) -> &'static str {
        if self.hist_skipped > 0 {
            "No readable finished runs. The note above counts the run folders whose record could not be read."
        } else {
            "No finished runs yet. Start a benchmark from the Benchmark page; finished runs appear here."
        }
    }

    fn paint_hist_badge(ui: &mut Ui, x: i32, y: i32, w: i32, label: &str, kind: BadgeKind, tip: &str) {
        let bw = badge_w(ui, label).min(w.max(24));
        let r = Rc::new(x, y, bw, 22);
        ui.badge(r, label, kind);
        if !tip.is_empty() {
            ui.tip(r, tip);
        }
    }

    pub(super) fn view_history(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.history_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.results_header(ui, c.x, c.y, sw);
            y += self.paint_result_note(ui, c.x, y, sw);
            if self.hist_skipped > 0 {
                self.paint_skipped_notice(ui, c.x, y, sw);
                y += self.skipped_notice_h(ui, sw);
            }
            // Controls: filter, compare selected, refresh.
            let labels = self.hist_labels();
            let fi = self.hist_filter_idx();
            let fw = 176;
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            if let Some(i) = ui.dropdown(kit::id_of("hist-filter"), Rc::new(c.x, y, fw, 36), &labels[fi], &refs, fi, true) {
                self.queue(Act::HistFilter(i));
            }
            let cmp_enabled = self.hist_sel.len() == 2;
            let cmp_x = c.x + fw + 10;
            if ui.button(kit::id_of("hist-compare"), Rc::new(cmp_x, y, 170, 36), "Compare selected", ButtonKind::Primary, ButtonSize::Md, cmp_enabled) {
                self.queue(Act::HistCompare);
            }
            let hint = if cmp_enabled { "Two runs chosen." } else { "Pick two runs below." };
            let hint_x = cmp_x + 170 + 10;
            let hint_w = sw - (hint_x - c.x) - 104;
            if hint_w > 60 {
                ui.text_left(Rc::new(hint_x, y, hint_w, 36), hint, Font::regular(12), th::FAINT);
            }
            let ref_label = if self.hist_loading { "Reading..." } else { "Refresh" };
            if ui.button(kit::id_of("hist-refresh"), Rc::new(c.x + sw - 96, y, 96, 36), ref_label, ButtonKind::Default, ButtonSize::Md, !self.hist_loading) {
                self.queue(Act::HistRefresh);
            }
            y += 38 + 10;

            if self.hist_loading && self.entries.is_empty() {
                card_box(ui, Rc::new(c.x, y, sw, 60), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(c.x + 16, y, sw - 32, 60), "Reading finished runs...", Font::regular(13), th::DIM);
                return;
            }
            if self.entries.is_empty() {
                let t = self.history_empty_text();
                let thh = wrap_h(ui.cv, t, Font::regular(13), sw - 40);
                card_box(ui, Rc::new(c.x, y, sw, 20 + thh + 12 + 32 + 20), th::SURFACE, th::LINE);
                ui.text_wrap(Rc::new(c.x + 20, y + 20, sw - 40, thh), t, Font::regular(13), th::DIM);
                if ui.button(kit::id_of("hist-empty-start"), Rc::new(c.x + 20, y + 20 + thh + 12, 180, 32), "Start a benchmark", ButtonKind::Primary, ButtonSize::Sm, true) {
                    self.queue(Act::Nav(Dest::Benchmark));
                }
                return;
            }

            let list = self.hist_filtered();
            let exp = self.hist_any_chained(&list);
            // Table header.
            let tw = sw;
            let exp_w = if exp { 68 } else { 0 };
            // 0.1.6: the benchmark's place on medusabench.com, outside the row's own click area. It and
            // Status are as wide as their widest chip (they had 96 px each), so the room goes to
            // Test and Settings.
            let shown: Vec<&HistoryEntry> = list.iter().filter_map(|&i| self.entries.get(i)).collect();
            let site_w = shown.iter().filter_map(|e| site_chip(e)).map(|(l, _, _)| badge_w(ui, l) + 12).max().unwrap_or(0);
            let site_w = if site_w > 0 { site_w.max(ui.measure("Website", Font::medium(12)).0.ceil() as i32 + 12) } else { 0 };
            let main_x = c.x + 32;
            let main_w = tw - 32 - exp_w - site_w - 8;
            let usable = main_w - 24;
            // 0.1.5: "yyyy-mm-dd hh:mm" was cut at 140 px; the column fits the widest date
            // the row font draws (each cell keeps 4 px on each side).
            let when_w = (ui.measure("0000-00-00 00:00", Font::regular(14)).0.ceil() as i32 + 12).max(140);
            let (score_w, fps_w, low_w) = (62, 58, 64);
            let st_w = shown.iter().map(|e| badge_w(ui, chip_of(e).0) + 12).max().unwrap_or(0).max(ui.measure("Status", Font::medium(12)).0.ceil() as i32 + 12).max(64);
            // 0.1.6: Settings shows the settings and, under them, the runtime; it gets the width its
            // longest line needs (Test keeps at least TEST_MIN_W, and wraps onto two lines when it
            // is still too narrow) instead of a fixed 116 px.
            let set_need = shown
                .iter()
                .flat_map(|e| [e.settings_label.as_str(), e.runtime_label.as_str()])
                .map(|t| ui.measure(t, Font::regular(12)).0.ceil() as i32 + 12)
                .max()
                .unwrap_or(0);
            let set_room = usable - when_w - score_w - fps_w - low_w - st_w - TEST_MIN_W;
            let set_w = set_need.clamp(SET_MIN_W, set_room.max(SET_MIN_W));
            let test_w = (usable - when_w - score_w - fps_w - low_w - set_w - st_w).max(110);
            let hy = y;
            ui.checkbox(kit::id_of("hist-sel-head"), Rc::new(c.x + 6, hy, 24, 26), "", false, false);
            ui.tip(Rc::new(c.x + 6, hy, 24, 26), "Tick two runs to compare them side by side.");
            let head_rect = Rc::new(main_x, hy, main_w, 26);
            let cols = [
                ("When", when_w, HAlign::Left, ""),
                ("Test", test_w, HAlign::Left, ""),
                ("Score", score_w, HAlign::Right, "The run's score: 100 equals the reference, higher is better."),
                ("FPS", fps_w, HAlign::Right, "Frames per second of the run."),
                ("1% low", low_w, HAlign::Right, "1 % low: the speed of the slowest 1 % of frames."),
                ("Settings", set_w, HAlign::Left, "Preset, console, resolution and upscaler recorded for the run, and the runtime it ran on."),
                ("Status", st_w, HAlign::Left, "Valid: every scene was measured. Partial or ended early: some scenes are missing."),
            ];
            let hc: Vec<HeadCol> = cols.iter().map(|(label, width, align, tip)| HeadCol { label, width: *width, align: *align, tip }).collect();
            paint_header(ui, head_rect, &hc);
            if exp {
                ui.text_left(Rc::new(c.x + tw - exp_w, hy, exp_w - 8, 26), "Parts", Font::medium(12), th::FAINT);
            }
            if site_w > 0 {
                let sr = Rc::new(c.x + tw - exp_w - site_w, hy, site_w - 8, 26);
                ui.text_left(sr, "Website", Font::medium(12), th::FAINT);
                ui.tip(sr, "Whether the benchmark is on medusabench.com. Click to open it.");
            }
            ui.cv.fill_rect(Rc::new(c.x, hy + 27, tw, 1), th::LINE);
            let mut ry = hy + 28;

            for &i in &list {
                let Some(e) = self.entries.get(i) else { continue };
                let selected = self.hist_sel.contains(&i);
                if selected {
                    ui.cv.fill_round_rect(Rc::new(c.x, ry + 1, tw, 34), 6.0, th::SURFACE_2);
                }
                ui.cv.fill_rect(Rc::new(c.x + 8, ry + 35, tw - 16, 1), th::LINE);
                if ui.checkbox(kit::id_of(&format!("hist-sel-{i}")), Rc::new(c.x + 6, ry + 5, 24, 26), "", selected, true) {
                    self.queue(Act::HistSelect(i));
                }
                let row_hit = Rc::new(main_x, ry, main_w, 36);
                let hot = ui.pointer_in(row_hit);
                if hot && !selected {
                    ui.cv.fill_round_rect(Rc::new(main_x, ry + 1, main_w, 34), 6.0, th::tint(th::SURFACE_2, 170));
                }
                // 0.1.5: a benchmark of several parts shows its combined score (as the Results page does).
                let (score_t, fps_t, low_t) = (e.score_text.clone(), e.fps_text.clone(), e.low1_text.clone());
                // 0.1.6: the runtime goes under the settings (two short lines in the 36 px row).
                let two = !e.runtime_label.is_empty();
                let wrap_test = ui.measure(&e.test_label, Font::regular(14)).0.ceil() as i32 > test_w - 8;
                let cells = [
                    kit::Cell::text(&e.when, when_w).colored(th::DIM),
                    kit::Cell::text(if wrap_test { "" } else { &e.test_label }, test_w).colored(th::FG_TITLE),
                    kit::Cell::num(&score_t, score_w).strong(),
                    kit::Cell::num(&fps_t, fps_w).colored(th::FG),
                    kit::Cell::num(&low_t, low_w).colored(th::FG),
                    kit::Cell::text(if two { "" } else { &e.settings_label }, set_w).colored(th::DIM),
                ];
                paint_cells(ui, Rc::new(main_x, ry, usable + 24, 36), &cells);
                if wrap_test {
                    let tx = main_x + 12 + when_w + 4;
                    let th_ = wrap_h(ui.cv, &e.test_label, Font::regular(13), test_w - 8).min(34);
                    ui.text_wrap(Rc::new(tx, ry + (36 - th_) / 2, test_w - 8, th_), &e.test_label, Font::regular(13), th::FG_TITLE);
                }
                if two {
                    let set_x = main_x + 12 + when_w + test_w + score_w + fps_w + low_w + 4;
                    ui.text_left(Rc::new(set_x, ry + 2, set_w - 8, 16), &e.settings_label, Font::regular(12), th::DIM);
                    ui.text_left(Rc::new(set_x, ry + 18, set_w - 8, 16), &e.runtime_label, Font::regular(12), th::FAINT);
                }
                let sx = main_x + 12 + when_w + test_w + score_w + fps_w + low_w + set_w;
                let (label, kind) = chip_of(e);
                Self::paint_hist_badge(ui, sx + 4, ry + 7, st_w - 12, label, kind, &e.status_text);
                let rid = kit::id_of(&format!("hist-row-{i}"));
                ui.add_hit(rid, row_hit, true, true);
                if ui.was_clicked(rid) {
                    self.queue(Act::HistEntry(i));
                }
                if let Some((label, kind, tip)) = site_chip(e).filter(|_| site_w > 0) {
                    let bw = badge_w(ui, label).min(site_w - 8);
                    let br = Rc::new(c.x + tw - exp_w - site_w, ry + 7, bw, 22);
                    ui.badge(br, label, kind);
                    ui.tip(br, &tip);
                    let sid = kit::id_of(&format!("hist-site-{i}"));
                    ui.add_hit(sid, br, true, true);
                    if ui.was_clicked(sid) {
                        self.queue(Act::HistOnline(i));
                    }
                }
                if e.chained && !e.parts.is_empty() {
                    let label = if self.hist_parts_expanded(i) { "Hide" } else { "Parts" };
                    let bx = c.x + tw - exp_w;
                    if ui.button(kit::id_of(&format!("hist-exp-{i}")), Rc::new(bx, ry + 4, exp_w - 8, 28), label, ButtonKind::Default, ButtonSize::Sm, true) {
                        self.queue(Act::HistExpand(i));
                    }
                }
                ry += 36;
                if self.hist_parts_expanded(i) {
                    let pw = tw - 44 - 12;
                    let p_usable = pw - 24;
                    let (p_score, p_fps, p_low, p_st) = (64, 58, 64, 100);
                    let p_label = (p_usable - p_score - p_fps - p_low - p_st).max(100);
                    for (pi, p) in e.parts.iter().enumerate() {
                        let pr = Rc::new(c.x + 44, ry, pw, 28);
                        let pid = kit::id_of(&format!("hist-part-{i}-{pi}"));
                        let phot = ui.pointer_in(pr);
                        ui.cv.fill_round_rect(pr, 5.0, if phot { th::SURFACE_2 } else { th::BG_SUNKEN });
                        let pt = format!("Part: {}", p.test_label);
                        let score = p.score.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
                        let fps = p.rendered_fps.or(p.overall_fps).map_or_else(|| "-".to_string(), chart::fps_label);
                        let low = p.low1_fps.map_or_else(|| "-".to_string(), chart::fps_label);
                        let pcells = [
                            kit::Cell::text(&pt, p_label).colored(th::FG),
                            kit::Cell::num(&score, p_score),
                            kit::Cell::num(&fps, p_fps),
                            kit::Cell::num(&low, p_low),
                        ];
                        paint_cells(ui, Rc::new(pr.x, pr.y, p_usable + 24, 28), &pcells);
                        let psx = pr.x + 12 + p_label + p_score + p_fps + p_low;
                        let (pl, pk) = part_chip(p);
                        Self::paint_hist_badge(ui, psx + 4, pr.y + 3, p_st - 12, pl, pk, &p.status_text);
                        ui.add_hit(pid, pr, true, true);
                        if ui.was_clicked(pid) {
                            self.queue(Act::HistPart(i, pi));
                        }
                        ry += 30;
                    }
                    ry += 4;
                }
            }
            y = ry;
            let foot = format!("{} runs, last 50 kept. Chained runs show as one result. Click a run to open its result.", self.entries.len());
            let fh = wrap_h(ui.cv, &foot, Font::regular(12), sw);
            ui.text_wrap(Rc::new(c.x, y + 10, sw, fh), &foot, Font::regular(12), th::FAINT);
        });
    }
}
