// SPDX-License-Identifier: GPL-3.0-or-later
//! Results -> Compare (P2b): two run pickers from history, a per-scene delta
//! table with noise verdicts, plain incomparable reasons, and the screenshot
//! slider sub-view (drag divider, clamped scene steps).

use super::components::*;
use super::*;
use crate::chart;
use crate::compare::{self, Comparison, Gap};
use crate::gfx::{self, Font, HAlign};
use crate::history::HistoryEntry;
use crate::kit::{self, BadgeKind, BannerKind, ButtonKind, ButtonSize, Ui};
use crate::shell::Layout;
use crate::slider;
use crate::theme as th;
use crate::theme::Rc;
use std::path::PathBuf;

const PICK_PAD: i32 = 20;
const PICK_LIST_H: i32 = 132;
const PICKER_H: i32 = 272;
const PIC_MAX_W: i32 = 680;
const PIC_MAX_H: i32 = 360;

struct PicsState {
    dir_a: Option<PathBuf>,
    dir_b: Option<PathBuf>,
    shared: Vec<u32>,
    idx: usize,
}

enum CmpInfo {
    Pick,
    Loading,
    Incomparable { reasons: Vec<String>, notes: Vec<String>, changed: Vec<String> },
    Comparable { cmp: Box<Comparison>, verdict: String, kind: BannerKind, notes: Vec<String>, changed: Vec<String> },
}

fn within_chip(within: Option<bool>) -> (&'static str, BadgeKind) {
    match within {
        Some(true) => ("Within noise", BadgeKind::Neutral),
        Some(false) => ("Real gap", BadgeKind::Accent),
        None => ("Unknown", BadgeKind::Neutral),
    }
}

fn pair_text(a: Option<f64>, b: Option<f64>, fmt: impl Fn(f64) -> String) -> String {
    match (a, b) {
        (Some(x), Some(y)) => format!("{} / {}", fmt(x), fmt(y)),
        (Some(x), None) => format!("{} / -", fmt(x)),
        (None, Some(y)) => format!("- / {}", fmt(y)),
        (None, None) => "-".into(),
    }
}

fn pct_text(d: &compare::Delta) -> String {
    match d.pct {
        Some(p) => format!("{p:+.1}%"),
        None => format!("{:+.1} fps", d.abs),
    }
}

impl App {
    fn pick_entry(&self, slot: usize) -> Option<&HistoryEntry> {
        self.pick[slot].and_then(|i| self.entries.get(i))
    }

    fn cmp_info(&self) -> CmpInfo {
        if self.entries.is_empty() || self.pick[0].is_none() || self.pick[1].is_none() {
            return CmpInfo::Pick;
        }
        if self.pick_rep[0].is_none() || self.pick_rep[1].is_none() {
            return CmpInfo::Loading;
        }
        let (Some(a), Some(b)) = (self.pick_rep[0].as_ref(), self.pick_rep[1].as_ref()) else { return CmpInfo::Loading };
        let cmp = compare::compare_detailed(a, b);
        let changed: Vec<String> = cmp.changed.iter().map(|s| s.to_string()).chain(cmp.changed_setup.iter().cloned()).collect();
        let notes = cmp.notes.clone();
        if !compare::comparable(a, b) {
            let mut reasons = cmp.incomparable.clone();
            if reasons.is_empty() {
                reasons.push("My settings runs are personal and are not compared with other runs.".into());
            }
            return CmpInfo::Incomparable { reasons, notes, changed };
        }
        let v = compare::verdict(&cmp);
        let kind = match v.gap {
            Gap::Real { .. } => BannerKind::Ok,
            Gap::NoRealDifference => BannerKind::Info,
            Gap::Unknown => BannerKind::Warn,
        };
        CmpInfo::Comparable { cmp: Box::new(cmp), verdict: v.text, kind, notes, changed }
    }

    fn pics_state(&self) -> PicsState {
        let dir_a = self.pick_entry(0).map(|e| e.data_dir().to_path_buf());
        let dir_b = self.pick_entry(1).map(|e| e.data_dir().to_path_buf());
        let files_a = dir_a.as_deref().map(slider::scene_files).unwrap_or_default();
        let files_b = dir_b.as_deref().map(slider::scene_files).unwrap_or_default();
        let shared = slider::shared_scenes(&files_a, &files_b);
        let idx = if shared.is_empty() { 0 } else { self.pic_scene.min(shared.len() - 1) };
        if let (Some(da), Some(db)) = (&dir_a, &dir_b) {
            if let Some(&scene) = shared.get(idx) {
                self.ensure_pic_cache(da, db, scene, &files_a, &files_b);
            }
        }
                PicsState { dir_a, dir_b, shared, idx }
    }

    fn ensure_pic_cache(&self, dir_a: &std::path::Path, dir_b: &std::path::Path, scene: u32, files_a: &[(u32, PathBuf)], files_b: &[(u32, PathBuf)]) {
        let fresh = self
            .pic_cache
            .borrow()
            .as_ref()
            .is_some_and(|(da, db, sc, _)| da == dir_a && db == dir_b && *sc == scene);
        if fresh {
            return;
        }
        let load = |files: &[(u32, PathBuf)], n: u32| -> Option<slider::Pic> {
            let (_, p) = files.iter().find(|x| x.0 == n)?;
            let bytes = mbench_detect::fsread::read_capped(p, 16 * 1024 * 1024).ok()?;
            slider::decode_png(&bytes)
        };
        let pair = match (load(files_a, scene), load(files_b, scene)) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        };
        *self.pic_cache.borrow_mut() = Some((dir_a.to_path_buf(), dir_b.to_path_buf(), scene, pair));
    }

    fn cmp_text_lines_h(ui: &Ui, lines: &[String], font: Font, w: i32) -> i32 {
        lines.iter().map(|l| wrap_h(ui.cv, l, font, w) + 4).sum()
    }

    fn compare_mid_h(&self, ui: &Ui, sw: i32, info: &CmpInfo) -> i32 {
        match info {
            CmpInfo::Pick => 60 + 12,
            CmpInfo::Loading => 60 + 12,
            CmpInfo::Incomparable { reasons, notes, changed } => {
                let mut h = (wrap_h(ui.cv, "These runs are not directly comparable.", Font::medium(13), (sw - 30).max(40)) + 16).max(40) + 8;
                let lines: Vec<String> = reasons.iter().map(|r| format!("- {r}")).collect();
                h += Self::cmp_text_lines_h(ui, &lines, Font::regular(13), sw);
                let hint = "Pick two runs of the same test, length and settings for a side-by-side result.";
                h += 4 + wrap_h(ui.cv, hint, Font::regular(12), sw);
                if !notes.is_empty() {
                    let nl: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
                    h += 6 + Self::cmp_text_lines_h(ui, &nl, Font::regular(12), sw);
                }
                if !changed.is_empty() {
                    let t = format!("Changed between the runs: {}.", changed.join(", "));
                    h += 6 + wrap_h(ui.cv, &t, Font::regular(12), sw);
                }
                h + 12
            }
            CmpInfo::Comparable { cmp, verdict, notes, changed, .. } => {
                let mut h = (wrap_h(ui.cv, verdict, Font::medium(13), (sw - 30).max(40)) + 16).max(40) + 8;
                let head = compare::headline_ab(cmp, "Run A", "Run B");
                h += wrap_h(ui.cv, &head, Font::regular(13), sw) + 8;
                let rows = 1 + cmp.scenes.len() as i32;
                h += 28 + rows * 32 + 8;
                let nl: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
                h += Self::cmp_text_lines_h(ui, &nl, Font::regular(12), sw);
                if !changed.is_empty() {
                    let t = format!("Changed between the runs: {}.", changed.join(", "));
                    h += 6 + wrap_h(ui.cv, &t, Font::regular(12), sw);
                }
                let foot = "Same pack, game build, driver, hardware and settings. 1% low is shown in fps.";
                h += 8 + wrap_h(ui.cv, foot, Font::regular(12), sw);
                h + 12
            }
        }
    }

    fn pics_card_h(ui: &Ui, sw: i32, state: Option<&PicsState>) -> i32 {
        let iw = (sw - 2 * PICK_PAD).max(120);
        let Some(st) = state else { return 0 };
        if st.dir_a.is_none() || st.dir_b.is_none() || st.shared.is_empty() {
            let msg = if st.dir_a.is_none() || st.dir_b.is_none() {
                "Pick two runs to compare their scene pictures."
            } else {
                "No shared scene pictures in these two runs."
            };
            let mh = wrap_h(ui.cv, msg, Font::regular(13), iw);
            let note = "A run saves a picture for each scene (scene-0.png, scene-1.png, ...) when screenshots are recorded.";
            let nh = wrap_h(ui.cv, note, Font::regular(12), iw);
            return PICK_PAD + 24 + 8 + mh + 6 + nh + PICK_PAD;
        }
        let (_pw, ph) = Self::pic_size(iw);
        let legend = "A on the left, B on the right. Drag the slider to compare the same moment in both runs.";
        let lh = wrap_h(ui.cv, legend, Font::regular(12), iw);
        PICK_PAD + 24 + 8 + ph + 12 + 36 + 8 + lh + PICK_PAD
    }

    fn pic_size(iw: i32) -> (i32, i32) {
        let pw = iw.min(PIC_MAX_W);
        let ph = ((pw as f32) * 9.0 / 16.0).round() as i32;
        (pw.max(120), ph.clamp(160, PIC_MAX_H))
    }

    fn compare_total(&self, ui: &Ui, sw: i32, info: &CmpInfo, pics: Option<&PicsState>) -> i32 {
        let mut h = 18 + self.results_header_h(ui, sw);
        h += self.result_note_h(ui, sw);
        h += self.skipped_notice_h(ui, sw);
        if self.entries.is_empty() {
            if self.hist_loading {
                return h + 60 + 14;
            }
            let t = self.compare_empty_text();
            return h + 20 + wrap_h(ui.cv, t, Font::regular(13), sw - 40) + 12 + 32 + 20 + 14;
        }
        h += PICKER_H + 12;
        h += self.compare_mid_h(ui, sw, info);
        h += 36 + 10;
        if self.pics {
            h += Self::pics_card_h(ui, sw, pics);
        }
        h + 14
    }

    fn compare_empty_text(&self) -> &'static str {
        if self.hist_skipped > 0 {
            "No readable finished runs. The note above counts the run folders whose record could not be read."
        } else {
            "No finished runs yet. Start a benchmark from the Benchmark page; finished runs appear here."
        }
    }

    fn paint_picker(&self, ui: &mut Ui, x: i32, y: i32, w: i32, slot: usize) {
        let h = PICKER_H;
        let rect = Rc::new(x, y, w, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, if slot == 0 { "compare-pick-a" } else { "compare-pick-b" });
        let ix = x + PICK_PAD;
        let iw = w - 2 * PICK_PAD;
        let title = if slot == 0 { "Run A (newer)" } else { "Run B (older)" };
        ui.text_left(Rc::new(ix, y + PICK_PAD, iw, 24), title, Font::semibold(15), th::FG_TITLE);
        let base = y + PICK_PAD + 24 + 4;
        let mut iy = base;
        if let Some(e) = self.pick_entry(slot) {
            ui.text_left(Rc::new(ix, iy, iw, 22), &format!("{} - {}", e.when, e.test_label), Font::medium(13), th::FG_TITLE);
            iy += 22 + 2;
            let sub = if e.chained {
                format!("Chained session, {} parts. Opens: {}.", e.parts.len(), e.parts.first().map(|p| p.test_label.as_str()).unwrap_or("first part"))
            } else {
                format!("Score {} | {} fps | 1% low {}", e.score_text, e.fps_text, e.low1_text)
            };
            ui.text_left(Rc::new(ix, iy, iw, 18), &sub, Font::regular(12), th::DIM);
            iy += 18 + 2;
            ui.text_left(Rc::new(ix, iy, iw, 18), &e.settings_label, Font::regular(12), th::FAINT);
        } else {
            ui.text_left(Rc::new(ix, base, iw, 22), "Pick a run below.", Font::regular(13), th::DIM);
        }
        let list = Rc::new(ix, base + 72, iw, PICK_LIST_H);
        let n = self.entries.len();
        ui.scroll_area(if slot == 0 { "cmp-list-a" } else { "cmp-list-b" }, list, n as i32 * 32, |ui, inner| {
            ui.cv.fill_round_rect(Rc::new(list.x, list.y, list.w, list.h), 8.0, th::BG_SUNKEN);
            if self.entries.is_empty() {
                ui.text_left(Rc::new(inner.x + 12, inner.y + 8, inner.w - 24, 22), "No finished runs yet.", Font::regular(13), th::DIM);
                return;
            }
            let row_w = inner.w - 8;
            let usable = row_w - 24;
            let when_w = 112.min(usable / 3);
            let score_w = 56;
            let test_w = (usable - when_w - score_w).max(80);
            for (i, e) in self.entries.iter().enumerate() {
                let ry = inner.y + i as i32 * 32;
                let rr = Rc::new(inner.x, ry, row_w, 30);
                let selected = self.pick[slot] == Some(i);
                let id = kit::id_of(&format!("cmp-pick-{slot}-{i}"));
                let hot = ui.pointer_in(rr);
                if selected {
                    ui.cv.fill_round_rect(rr, 6.0, th::ACCENT_SOFT);
                } else if hot {
                    ui.cv.fill_round_rect(rr, 6.0, th::SURFACE_2);
                }
                let score_t = if e.chained { format!("{} parts", e.parts.len()) } else { e.score_text.clone() };
                let cells = [
                    kit::Cell::text(&e.when, when_w).colored(if selected { th::FG } else { th::DIM }),
                    kit::Cell::text(&e.test_label, test_w).colored(if selected { th::FG_TITLE } else { th::FG }),
                    kit::Cell::num(&score_t, score_w).colored(th::DIM),
                ];
                paint_cells(ui, Rc::new(rr.x, rr.y, row_w, 30), &cells);
                ui.add_hit(id, rr, true, true);
                if ui.was_clicked(id) {
                    if slot == 0 {
                        self.queue(Act::PickA(i));
                    } else {
                        self.queue(Act::PickB(i));
                    }
                }
            }
        });
    }

    fn paint_compare_mid(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, info: &CmpInfo) -> i32 {
        match info {
            CmpInfo::Pick => {
                card_box(ui, Rc::new(x, y, sw, 60), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(x + 16, y, sw - 32, 60), "Pick a run for A and a run for B above.", Font::regular(13), th::DIM);
                y + 60 + 12
            }
            CmpInfo::Loading => {
                card_box(ui, Rc::new(x, y, sw, 60), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(x + 16, y, sw - 32, 60), "Reading the selected runs...", Font::regular(13), th::DIM);
                y + 60 + 12
            }
            CmpInfo::Incomparable { reasons, notes, changed } => {
                let bh = banner_box(ui, x, y, sw, BannerKind::Warn, "These runs are not directly comparable.");
                let mut yy = y + bh + 8;
                let lines: Vec<String> = reasons.iter().map(|r| format!("- {r}")).collect();
                yy = paint_text_lines(ui, x, yy, sw, &lines, Font::regular(13), th::FG);
                let hint = "Pick two runs of the same test, length and settings for a side-by-side result.";
                let hh = wrap_h(ui.cv, hint, Font::regular(12), sw);
                ui.text_wrap(Rc::new(x, yy + 4, sw, hh), hint, Font::regular(12), th::FAINT);
                yy += 4 + hh;
                if !notes.is_empty() {
                    let nl: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
                    yy = paint_text_lines(ui, x, yy + 6, sw, &nl, Font::regular(12), th::DIM);
                }
                if !changed.is_empty() {
                    let t = format!("Changed between the runs: {}.", changed.join(", "));
                    let ch = wrap_h(ui.cv, &t, Font::regular(12), sw);
                    ui.text_wrap(Rc::new(x, yy + 6, sw, ch), &t, Font::regular(12), th::WARN);
                    yy += 6 + ch;
                }
                yy + 12
            }
            CmpInfo::Comparable { cmp, verdict, kind, notes, changed } => {
                let mut yy = y + banner_box(ui, x, y, sw, *kind, verdict) + 8;
                let head = compare::headline_ab(cmp, "Run A", "Run B");
                let hh = wrap_h(ui.cv, &head, Font::regular(13), sw);
                ui.text_wrap(Rc::new(x, yy, sw, hh), &head, Font::regular(13), th::DIM);
                yy += hh + 8;
                yy = self.paint_compare_table(ui, x, yy, sw, cmp);
                yy += 8;
                if !notes.is_empty() {
                    let nl: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
                    yy = paint_text_lines(ui, x, yy, sw, &nl, Font::regular(12), th::DIM);
                }
                if !changed.is_empty() {
                    let t = format!("Changed between the runs: {}.", changed.join(", "));
                    let ch = wrap_h(ui.cv, &t, Font::regular(12), sw);
                    ui.text_wrap(Rc::new(x, yy + 6, sw, ch), &t, Font::regular(12), th::WARN);
                    yy += 6 + ch;
                }
                let foot = "Same pack, game build, driver, hardware and settings. 1% low is shown in fps.";
                let fh = wrap_h(ui.cv, foot, Font::regular(12), sw);
                ui.text_wrap(Rc::new(x, yy + 8, sw, fh), foot, Font::regular(12), th::FAINT);
                yy + 8 + fh + 12
            }
        }
    }

    fn paint_compare_table(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, cmp: &Comparison) -> i32 {
        let usable = sw - 24;
        let (a_w, b_w, chg_w, low_w, p99_w, st_w, ver_w) = (58, 58, 78, 96, 96, 92, 100);
        let scene_w = (usable - a_w - b_w - chg_w - low_w - p99_w - st_w - ver_w).max(110);
        let hy = y;
        let cols = [
            HeadCol { label: "Scene", width: scene_w, align: HAlign::Left, tip: "" },
            HeadCol { label: "A fps", width: a_w, align: HAlign::Right, tip: "Frames per second of run A." },
            HeadCol { label: "B fps", width: b_w, align: HAlign::Right, tip: "Frames per second of run B." },
            HeadCol { label: "Change", width: chg_w, align: HAlign::Right, tip: crate::pages::tip("change") },
            HeadCol { label: "1% low A / B", width: low_w, align: HAlign::Right, tip: crate::pages::tip("low") },
            HeadCol { label: "p99 A / B", width: p99_w, align: HAlign::Right, tip: "p99 frame time in milliseconds of A and B; lower is better." },
            HeadCol { label: "Stutters A / B", width: st_w, align: HAlign::Right, tip: crate::pages::tip("stutters") },
            HeadCol { label: "Verdict", width: ver_w, align: HAlign::Left, tip: crate::pages::tip("noise") },
        ];
        paint_header(ui, Rc::new(x, hy, usable + 24, 28), &cols);
        ui.cv.fill_rect(Rc::new(x, hy + 27, sw, 1), th::LINE);
        let mut ry = hy + 28;
        let ver_x = x + 12 + scene_w + a_w + b_w + chg_w + low_w + p99_w + st_w;
        let (Some(a), Some(b)) = (self.pick_rep[0].as_ref(), self.pick_rep[1].as_ref()) else { return ry };
        // Overall row.
        let mut cells: Vec<kit::Cell> = Vec::new();
        let a_s = a.overall_fps.map_or_else(|| "-".to_string(), chart::fps_label);
        let b_s = b.overall_fps.map_or_else(|| "-".to_string(), chart::fps_label);
        let (chg, chg_col) = match &cmp.overall {
            Some(d) => (pct_text(d), change_color(d.abs, cmp.overall_within_noise)),
            None => ("-".to_string(), th::DIM),
        };
        let low = pair_text(a.low1_fps, b.low1_fps, chart::fps_label);
        let p99 = pair_text(a.p99_ms, b.p99_ms, |v| format!("{v:.1}"));
        cells.push(kit::Cell::text("Overall", scene_w).strong());
        cells.push(kit::Cell::num(&a_s, a_w).strong());
        cells.push(kit::Cell::num(&b_s, b_w));
        cells.push(kit::Cell::num(&chg, chg_w).colored(chg_col));
        cells.push(kit::Cell::num(&low, low_w));
        cells.push(kit::Cell::num(&p99, p99_w));
        cells.push(kit::Cell::num("-", st_w));
        paint_cells(ui, Rc::new(x, ry, usable + 24, 32), &cells);
        let (vl, vk) = within_chip(cmp.overall_within_noise);
        let bw = badge_w(ui, vl).min(ver_w - 8);
        ui.badge(Rc::new(ver_x + 4, ry + 5, bw, 22), vl, vk);
        ui.cv.fill_rect(Rc::new(x + 8, ry + 31, sw - 16, 1), th::LINE);
        ry += 32;
        for sd in &cmp.scenes {
            let name = scene_display(&sd.name, sd.scene);
            let a_s = chart::fps_label(sd.new);
            let b_s = chart::fps_label(sd.old);
            let chg = pct_text(&sd.delta);
            let chg_col = change_color(sd.delta.abs, sd.within_noise);
            let low = pair_text(sd.low1_new, sd.low1_old, chart::fps_label);
            let p99 = pair_text(sd.p99_new, sd.p99_old, |v| format!("{v:.1}"));
            let st = pair_text(sd.stutter_new, sd.stutter_old, |v| format!("{v:.1}"));
            let cells = [
                kit::Cell::text(&name, scene_w).colored(th::FG_TITLE),
                kit::Cell::num(&a_s, a_w),
                kit::Cell::num(&b_s, b_w),
                kit::Cell::num(&chg, chg_w).colored(chg_col),
                kit::Cell::num(&low, low_w),
                kit::Cell::num(&p99, p99_w),
                kit::Cell::num(&st, st_w),
            ];
            paint_cells(ui, Rc::new(x, ry, usable + 24, 32), &cells);
            let (vl, vk) = within_chip(sd.within_noise);
            let bw = badge_w(ui, vl).min(ver_w - 8);
            ui.badge(Rc::new(ver_x + 4, ry + 5, bw, 22), vl, vk);
            ui.cv.fill_rect(Rc::new(x + 8, ry + 31, sw - 16, 1), th::LINE);
            ry += 32;
        }
        ry
    }

    fn paint_pics_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, st: &PicsState) -> i32 {
        let h = Self::pics_card_h(ui, sw, Some(st));
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "compare-pictures");
        let ix = x + PICK_PAD;
        let iw = sw - 2 * PICK_PAD;
        let mut iy = y + PICK_PAD;
        ui.text_left(Rc::new(ix, iy, iw, 24), "Compare pictures", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 8;
        if st.dir_a.is_none() || st.dir_b.is_none() || st.shared.is_empty() {
            let msg = if st.dir_a.is_none() || st.dir_b.is_none() { "Pick two runs to compare their scene pictures." } else { "No shared scene pictures in these two runs." };
            let mh = wrap_h(ui.cv, msg, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, mh), msg, Font::regular(13), th::DIM);
            iy += mh + 6;
            let note = "A run saves a picture for each scene (scene-0.png, scene-1.png, ...) when screenshots are recorded.";
            let nh = wrap_h(ui.cv, note, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(12), th::FAINT);
            return y + h;
        }
        let n = st.shared.len();
        let idx = st.idx.min(n - 1);
        let scene_no = st.shared[idx];
        let (pw, ph) = Self::pic_size(iw);
        let dst = Rc::new(ix + (iw - pw) / 2, iy, pw, ph);
        ui.cv.fill_round_rect(dst, 8.0, th::BG_SUNKEN);
        // Cached decoded pair and composited image.
        let pair_ok = self
            .pic_cache
            .borrow()
            .as_ref()
            .is_some_and(|(da, db, sc, pair)| pair.is_some() && Some(da.as_path()) == st.dir_a.as_deref() && Some(db.as_path()) == st.dir_b.as_deref() && *sc == scene_no);
        if pair_ok {
            let frac = self.pic_split.get().clamp(0.0, 1.0);
            let split_px = (frac * pw as f32).round() as i32;
            let need = {
                let comp = self.pic_comp.borrow();
                match comp.as_ref() {
                    Some((da, db, sc, sp, cw, ch, _)) => {
                        !(Some(da.as_path()) == st.dir_a.as_deref() && Some(db.as_path()) == st.dir_b.as_deref() && *sc == scene_no && *sp == split_px && *cw == pw as u32 && *ch == ph as u32)
                    }
                    None => true,
                }
            };
            if need {
                let cache = self.pic_cache.borrow();
                if let Some((da, db, sc, Some((pa, pb)))) = cache.as_ref() {
                    if Some(da.as_path()) == st.dir_a.as_deref() && Some(db.as_path()) == st.dir_b.as_deref() && *sc == scene_no {
                        let bgr = slider::composite_bgr(pa, pb, frac, pw as u32, ph as u32);
                        let mut bgra = Vec::with_capacity(bgr.len() / 3 * 4);
                        for p in bgr.as_chunks::<3>().0 {
                            bgra.extend_from_slice(&[p[0], p[1], p[2], 0xFF]);
                        }
                        *self.pic_comp.borrow_mut() = Some((da.clone(), db.clone(), *sc, split_px, pw as u32, ph as u32, bgra));
                    }
                }
            }
            let comp = self.pic_comp.borrow();
            if let Some((da, db, sc, sp, cw, ch, bgra)) = comp.as_ref() {
                if Some(da.as_path()) == st.dir_a.as_deref() && Some(db.as_path()) == st.dir_b.as_deref() && *sc == scene_no && *sp == split_px && *cw == pw as u32 && *ch == ph as u32 {
                    ui.cv.image_cached(gfx::ImageId(0x3000_0000_0000_0001), gfx::RectF::from_rc(dst), bgra, *cw, *ch);
                }
            }
            // Drag the divider: click sets the split, then pointer moves follow until mouse up.
            let pic_id = kit::id_of("cmp-pic");
            ui.add_hit(pic_id, dst, true, true);
            let pointer = ui.input.pointer;
            if ui.was_clicked(pic_id) {
                self.pic_drag.set(true);
                self.pic_split.set(slider::frac_at(pointer.0, dst.x, dst.w));
            } else if self.pic_drag.get() && pointer.0 >= 0 && pointer.1 >= 0 {
                self.pic_split.set(slider::frac_at(pointer.0, dst.x, dst.w));
            }
        } else {
            ui.text_center(Rc::new(dst.x + 12, dst.y, dst.w - 24, dst.h), "The pictures for this scene could not be read.", Font::regular(13), th::DIM);
        }
        iy = dst.bottom() + 12;
        // Scene controls.
        let prev_en = idx > 0;
        let next_en = idx + 1 < n;
        if ui.button(kit::id_of("cmp-prev"), Rc::new(ix, iy, 136, 36), "Previous scene", ButtonKind::Default, ButtonSize::Md, prev_en) {
            self.queue(Act::CmpScene(-1));
        }
        if ui.button(kit::id_of("cmp-next"), Rc::new(ix + 144, iy, 112, 36), "Next scene", ButtonKind::Default, ButtonSize::Md, next_en) {
            self.queue(Act::CmpScene(1));
        }
        ui.text_right(Rc::new(ix + 264, iy, iw - 264, 36), &format!("Scene {} of {}", idx + 1, n), Font::medium(13), th::FG);
        iy += 36 + 8;
        let legend = "A on the left, B on the right. Drag the slider to compare the same moment in both runs.";
        let lh = wrap_h(ui.cv, legend, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, lh), legend, Font::regular(12), th::FAINT);
        let _ = iy;
        y + h
    }

    pub(super) fn view_compare(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let info = self.cmp_info();
        let pics = if self.pics { Some(self.pics_state()) } else { None };
        let total = self.compare_total(ui, sw, &info, pics.as_ref());
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.results_header(ui, c.x, c.y, sw);
            y += self.paint_result_note(ui, c.x, y, sw);
            if self.hist_skipped > 0 {
                self.paint_skipped_notice(ui, c.x, y, sw);
                y += self.skipped_notice_h(ui, sw);
            }
            if self.entries.is_empty() {
                if self.hist_loading {
                    card_box(ui, Rc::new(c.x, y, sw, 60), th::SURFACE, th::LINE);
                    ui.text_left(Rc::new(c.x + 16, y, sw - 32, 60), "Reading finished runs...", Font::regular(13), th::DIM);
                    return;
                }
                let t = self.compare_empty_text();
                let thh = wrap_h(ui.cv, t, Font::regular(13), sw - 40);
                card_box(ui, Rc::new(c.x, y, sw, 20 + thh + 12 + 32 + 20), th::SURFACE, th::LINE);
                ui.text_wrap(Rc::new(c.x + 20, y + 20, sw - 40, thh), t, Font::regular(13), th::DIM);
                if ui.button(kit::id_of("cmp-empty-start"), Rc::new(c.x + 20, y + 20 + thh + 12, 180, 32), "Start a benchmark", ButtonKind::Primary, ButtonSize::Sm, true) {
                    self.queue(Act::Nav(Dest::Benchmark));
                }
                return;
            }
            let gap = 12;
            let w = (sw - gap) / 2;
            self.paint_picker(ui, c.x, y, w, 0);
            self.paint_picker(ui, c.x + w + gap, y, w, 1);
            y += PICKER_H + 12;
            y = self.paint_compare_mid(ui, c.x, y, sw, &info);
            let pics_en = self.pick_rep[0].is_some() && self.pick_rep[1].is_some();
            let label = if self.pics { "Hide pictures" } else { "Compare pictures" };
            if ui.button(kit::id_of("cmp-pics"), Rc::new(c.x, y, 170, 36), label, ButtonKind::Default, ButtonSize::Md, pics_en) {
                self.queue(Act::CmpPics);
            }
            y += 36 + 10;
            if self.pics {
                if let Some(st) = pics.as_ref() {
                    y = self.paint_pics_card(ui, c.x, y, sw, st);
                }
            }
            let _ = y;
        });
    }
}

fn paint_text_lines(ui: &mut Ui, x: i32, mut y: i32, w: i32, lines: &[String], font: Font, color: u32) -> i32 {
    for l in lines {
        let lh = wrap_h(ui.cv, l, font, w);
        ui.text_wrap(Rc::new(x, y, w, lh), l, font, color);
        y += lh + 4;
    }
    y
}
