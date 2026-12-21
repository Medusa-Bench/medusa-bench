// SPDX-License-Identifier: GPL-3.0-or-later
//! Results destination (P2a): the Results tabs row, the Summary screen
//! (banner, hero, "Since your last run" / "Why it ended", scene cards,
//! warnings, actions), P2b placeholders for the other tabs, and the Share
//! modal.

use super::components::*;
use super::views_start::is_tool_error_code;
use super::*;
use crate::chart;
use crate::gfx::Font;
use crate::history::HistoryStatus;
use crate::kit::{self, BannerKind, ButtonKind, ButtonSize, Ui};
use crate::report::{crowd_in_band, fg_ratio_line, light_delta_line, pacing_line, vram_compact_body, FpsBasis, GpuSource, Report};
use crate::shell::{Dest, Layout, ResultsTab};
use crate::theme as th;
use crate::theme::Rc;

/// One compact line of the Summary "Run metrics" card.
pub(super) struct MetricLine {
    pub(super) text: String,
    pub(super) warn: bool,
}

pub(super) struct SceneCard {
    pub name: String,
    pub art: Option<thumb::Art>,
    pub fps: String,
    pub sub: String,
    pub dim: bool,
}

/// One combined headline across every part and scene of a multi-part run.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Combined {
    pub fps: Option<f64>,
    pub score: Option<f64>,
    pub low1: Option<f64>,
    pub p99: Option<f64>,
    /// smallfix item 12: the 0.1 % low (geometric mean over every scene, each needs one)
    /// and the longest single frame of any part.
    pub low01: Option<f64>,
    pub longest: Option<f64>,
    pub basis: FpsBasis,
    pub scenes: usize,
    pub parts: usize,
    /// Parts the session declared (may be more than `parts` when one is missing).
    pub declared_parts: usize,
    /// Display labels of declared parts with no loaded result.
    pub missing: Vec<String>,
    /// Why the parts are not directly comparable (empty when they are).
    pub issues: Vec<String>,
    pub partial: bool,
    /// Loaded parts that are incomplete on their own (missing scenes, no score, crashed).
    pub partial_parts: usize,
    pub personal: bool,
}

impl Combined {
    fn comparable(&self) -> bool {
        self.issues.is_empty()
    }
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn geo(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    Some((vals.iter().map(|f| f.max(0.001).ln()).sum::<f64>() / vals.len() as f64).exp())
}

fn median(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// Combines every part of a multi-part run into one overall result with the
/// scorer's definition: geometric mean of the per-scene rendered fps x 100 /
/// reference fps (or the meter fps when a part lacks a rendered cut of every
/// scene, exactly as the per-run score falls back). When the parts differ in
/// quick mode, preset, comparability key, score basis or personal/fixed mode
/// the pooled numbers are withheld (the per-part rows still show each part).
pub(crate) fn combine_reports(reports: &[&Report]) -> Combined {
    let scenes: Vec<&report::SceneRow> = reports.iter().flat_map(|r| r.scenes.iter()).collect();
    let rendered = !scenes.is_empty() && reports.iter().filter(|r| !r.scenes.is_empty()).all(|r| r.fps_basis == FpsBasis::Rendered);
    let basis = if rendered { FpsBasis::Rendered } else { FpsBasis::Meter };
    let mut issues: Vec<String> = Vec::new();
    let mut note = |s: &str| {
        if !issues.iter().any(|x| x == s) {
            issues.push(s.to_string());
        }
    };
    for pair in reports.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.quick != b.quick {
            note("shortened and full-length parts were mixed");
        }
        if (a.preset.clone(), a.preset_text.clone()) != (b.preset.clone(), b.preset_text.clone()) {
            note("different settings presets were used");
        }
        if a.score_basis != b.score_basis {
            note("different score bases");
        }
    }
    // The same key rule as the CLI combined block (one function, so the two cannot drift).
    let keys: Vec<(Option<&str>, Option<&str>)> = reports.iter().map(|r| (r.comparability.as_deref(), r.key_na.as_deref())).collect();
    if let Some(why) = mbench_score::parts_key_mismatch(&keys) {
        note(why);
    }
    let personal = reports.iter().any(|r| r.personal());
    let all_personal = !reports.is_empty() && reports.iter().all(|r| r.personal());
    if personal && !all_personal {
        note("a mix of My settings and fixed-preset parts");
    }
    drop(note);
    let comparable = issues.is_empty();
    let (fps, score, low1, p99, low01, longest) = if comparable {
        let vals: Vec<f64> = reports.iter().flat_map(|r| r.scenes.iter()).map(|s| if rendered { s.rendered_fps.unwrap_or(s.fps_median) } else { s.fps_median }).collect();
        let g = geo(&vals);
        let fps = g.map(r1);
        let score = g.map(|x| r1(x * 100.0 / mbench_score::REFERENCE_FPS));
        let lows: Vec<f64> = scenes.iter().filter_map(|s| s.low1_fps).collect();
        let low1 = (!scenes.is_empty() && lows.len() == scenes.len()).then(|| geo(&lows).map(r1)).flatten();
        let p99s: Vec<f64> = scenes.iter().filter_map(|s| s.p99_ms).collect();
        let p99 = median(&p99s);
        let lows01: Vec<f64> = scenes.iter().filter_map(|s| s.low01_fps).collect();
        let low01 = (!scenes.is_empty() && lows01.len() == scenes.len()).then(|| geo(&lows01).map(r1)).flatten();
        let longest = scenes.iter().filter_map(|s| s.longest_ms).reduce(f64::max).or_else(|| reports.iter().filter_map(|r| r.longest_ms).reduce(f64::max));
        (fps, score, low1, p99, low01, longest)
    } else {
        (None, None, None, None, None, None)
    };
    let partial_parts = reports.iter().filter(|r| r.partial || !r.missing_scenes.is_empty() || r.score.is_none() || r.crash.is_some() || !r.game_crashed.is_empty()).count();
    let partial = partial_parts > 0;
    Combined { fps, score, low1, p99, low01, longest, basis, scenes: scenes.len(), parts: reports.len(), declared_parts: reports.len(), missing: Vec::new(), issues, partial, partial_parts, personal }
}

impl App {
    pub(super) fn result_status(&self, s: &Shown) -> (HistoryStatus, String) {
        self.status_in(s, &self.session_scope)
    }

    /// One part's own status, without the session's missing parts.
    fn part_status(&self, s: &Shown) -> (HistoryStatus, String) {
        self.status_in(s, &SessionScope::default())
    }

    fn status_in(&self, s: &Shown, scope: &SessionScope) -> (HistoryStatus, String) {
        let r = &s.report;
        // The selected part's own missing scenes, when the report says it is partial.
        let scene_detail = if r.partial || !r.missing_scenes.is_empty() {
            Some(crate::report::missing_text(&r.missing_scenes, &r.left_out))
        } else {
            None
        };
        let scope_detail = || -> String {
            if scope.status == Some(HistoryStatus::Partial) && !scope.status_text.is_empty() {
                scope.status_text.strip_prefix("Partial: ").unwrap_or(&scope.status_text).to_string()
            } else if !scope.missing.is_empty() && !scope.declared.is_empty() {
                format!("{} of {} parts measured", scope.declared.len().saturating_sub(scope.missing.len()), scope.declared.len())
            } else {
                "some parts were not measured".to_string()
            }
        };
        match s.status {
            Some(HistoryStatus::Valid) | None => {
                // A stored "Valid"/unknown status never hides a report that
                // actually ended early, has no score, or is missing scenes.
                // g6: a crash/early end is classified before score absence (the
                // missing score is an extra note, never hiding Why it ended).
                if r.crash.is_some() || !r.game_crashed.is_empty() {
                    let detail = if let Some(c) = &r.crash { c.title.to_string() } else { "the game crashed".to_string() };
                    let score_note = if r.score.is_none() { " (no score)" } else { "" };
                    return (HistoryStatus::EndedEarly, format!("Ended early: {detail}{score_note}"));
                }
                if r.score.is_none() {
                    let why = r.no_score.clone().unwrap_or_else(|| "no usable score".into());
                    return (HistoryStatus::Invalid, format!("No score: {why}"));
                }
                // A scene-partial part keeps its own scene detail, even inside
                // a session that is also missing another part.
                if let Some(detail) = scene_detail {
                    return (HistoryStatus::Partial, format!("Partial: {detail}"));
                }
                if scope.partial() {
                    return (HistoryStatus::Partial, format!("Partial: {}", scope_detail()));
                }
                // 0.1.2: the card's one verdict (the share file says the same): a
                // check that left out a scored scene's window makes it not valid.
                if let Some(mbench_score::NotValid::Excluded { scene, code }) = r.verdict.why.as_ref() {
                    let what = scene.map_or_else(|| "a check failed".to_string(), |n| format!("scene {} was left out", n + 1));
                    return (HistoryStatus::Invalid, format!("Not valid: {what} ({})", crate::report::plain_code(code)));
                }
                let text = if s.status == Some(HistoryStatus::Valid) && !s.status_text.is_empty() { s.status_text.clone() } else { "All scenes measured".to_string() };
                (HistoryStatus::Valid, text)
            }
            Some(st) => {
                if st == HistoryStatus::Partial {
                    // When the status text is empty or only the generic line,
                    // use the specific missing scene (or session) detail.
                    let generic = s.status_text.is_empty() || s.status_text == "Partial: some scenes were not measured" || s.status_text == "Partial: some parts were not measured";
                    if generic {
                        if let Some(detail) = scene_detail {
                            return (HistoryStatus::Partial, format!("Partial: {detail}"));
                        }
                        if scope.partial() {
                            return (HistoryStatus::Partial, format!("Partial: {}", scope_detail()));
                        }
                    }
                    let text = if s.status_text.is_empty() { "Partial: some scenes were not measured".to_string() } else { s.status_text.clone() };
                    return (HistoryStatus::Partial, text);
                }
                (st, s.status_text.clone())
            }
        }
    }

    fn result_banner(&self, s: &Shown) -> (BannerKind, String, bool) {
        let r = &s.report;
        let (st, st_text) = self.result_status(s);
        let ended = st == HistoryStatus::EndedEarly || r.crash.is_some() || !r.game_crashed.is_empty();
        if ended {
            let detail = if let Some(c) = &r.crash {
                c.title.to_string()
            } else if !r.game_crashed.is_empty() {
                "the game crashed".to_string()
            } else {
                st_text.strip_prefix("Ended early: ").unwrap_or(&st_text).to_string()
            };
            let mut t = format!("The run ended early: {detail}. The scenes measured before it are kept.");
            if r.score.is_none() {
                t.push_str(" No score was recorded.");
            }
            return (BannerKind::Bad, t, true);
        }
        if st == HistoryStatus::Invalid && r.score.is_some() {
            let why = st_text.strip_prefix("Not valid: ").unwrap_or(&st_text);
            return (BannerKind::Warn, format!("Not a valid run: {why}. The numbers are shown but cannot be uploaded."), false);
        }
        if st == HistoryStatus::Invalid || r.score.is_none() {
            let why = r.no_score.clone().unwrap_or_else(|| st_text.strip_prefix("No score: ").unwrap_or("no score was recorded").to_string());
            return (BannerKind::Warn, format!("No score for this run: {why}."), false);
        }
        if st == HistoryStatus::Partial || r.partial || !r.missing_scenes.is_empty() {
            let detail = st_text.strip_prefix("Partial: ").unwrap_or(&st_text);
            let n = r.scenes.len();
            let sw = if n == 1 { "scene" } else { "scenes" };
            let notes = self.notes_suffix(r);
            return (BannerKind::Warn, format!("Partial result: {detail}. {n} {sw} measured.{notes}"), false);
        }
        let n = r.scenes.len();
        let sw = if n == 1 { "scene" } else { "scenes" };
        let notes = self.notes_suffix(r);
        (BannerKind::Ok, format!("Valid run. {n} {sw} measured.{notes}"), false)
    }

    /// The notes count of the whole run: every part's notes when the run has parts.
    fn notes_suffix(&self, r: &Report) -> String {
        if self.results.len() > 1 {
            return match self.results.iter().map(|p| p.report.warnings.len()).sum::<usize>() {
                0 => String::new(),
                1 => " 1 note below.".to_string(),
                k => format!(" {k} notes below."),
            };
        }
        match r.warnings.len() {
            0 => String::new(),
            1 => " 1 note below.".to_string(),
            k => format!(" {k} notes below."),
        }
    }

    fn result_card_items(&self, s: &Shown, ended: bool) -> Vec<SceneCard> {
        let r = &s.report;
        let mut out = Vec::new();
        for row in &r.scenes {
            let fps = if r.fps_basis == FpsBasis::Rendered { row.rendered_fps.unwrap_or(row.fps_median) } else { row.fps_median };
            let key = report::scene_key(&row.name);
            let art = thumb::scene_art(&key).or_else(|| {
                crate::args::EVERY.iter().find(|p| p.pack_id() == r.pack_id.as_str()).and_then(|p| p.scene_names().get(row.scene as usize)).and_then(|k| thumb::scene_art(k))
            });
            let low = row.low1_fps.map(|v| format!("1% low {}", chart::fps_label(v)));
            // 0.1.5: the rate names itself ("0.0/min" stood alone next to the 1% low).
            let hitch = row.hitches_per_min.map(|v| format!("{v:.1} stutters/min"));
            let sub = match (low, hitch) {
                (Some(a), Some(b)) => format!("{a}  {b}"),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => "No frame times recorded".to_string(),
            };
            let name = scene_display(&row.name, row.scene);
            out.push(SceneCard { name, art, fps: format!("{} fps", chart::fps_label(fps)), sub, dim: false });
        }
        if ended {
            let expected = if r.expected_scenes > 0 {
                r.expected_scenes
            } else {
                r.scenes.iter().map(|x| x.scene + 1).max().unwrap_or(0)
            };
            for idx in 0..expected {
                if r.scenes.iter().any(|row| row.scene == idx) {
                    continue;
                }
                let raw = crate::args::EVERY.iter().find(|p| p.pack_id() == r.pack_id.as_str()).and_then(|p| p.scene_names().get(idx as usize)).copied().unwrap_or("");
                let name = if raw.is_empty() { format!("Scene {}", idx + 1) } else { scene_display(raw, idx) };
                let art = if raw.is_empty() { None } else { thumb::scene_art(raw) };
                out.push(SceneCard { name, art, fps: "not reached".into(), sub: "The game closed before this scene.".into(), dim: true });
            }
        }
        out
    }

    fn combined(&self) -> Option<Combined> {
        let scope = &self.session_scope;
        let missing_declared = scope.declared.len() > 1 && !scope.missing.is_empty();
        if self.results.is_empty() || (self.results.len() <= 1 && !missing_declared) {
            return None;
        }
        let refs: Vec<&Report> = self.results.iter().map(|s| &s.report).collect();
        let mut c = combine_reports(&refs);
        c.declared_parts = scope.declared.len().max(c.parts);
        c.missing = scope.missing.iter().map(|id| missing_part_label(id)).collect();
        if !c.missing.is_empty() || scope.partial() {
            c.partial = true;
        }
        Some(c)
    }

    fn combined_label(c: &Combined) -> String {
        if !c.comparable() {
            let base = "Whole run: parts are not directly comparable";
            if !c.missing.is_empty() || c.parts != c.declared_parts {
                return format!("{base} - Partial: {} of {} parts", c.parts, c.declared_parts);
            }
            if c.partial {
                let n = c.partial_parts.max(1);
                return format!("{base} - Partial: {n} of {} parts", c.declared_parts);
            }
            return base.to_string();
        }
        match c.basis {
            FpsBasis::Rendered => "Whole run: rendered frames per second over all parts".to_string(),
            FpsBasis::Meter => "Whole run: frames per second over all parts (game meter)".to_string(),
        }
    }

    fn combined_sub(&self, c: &Combined, parts: &[Shown]) -> String {
        let names: Vec<String> = parts.iter().map(|p| part_tab_label(&p.report.pack_id, &p.test_label)).collect();
        let mut s = if !c.comparable() {
            format!("{} parts: {} ({} scenes). ", c.parts, names.join(", "), c.scenes)
        } else if c.missing.is_empty() {
            format!("All {} parts combined: {} ({} scenes). ", c.parts, names.join(", "), c.scenes)
        } else {
            format!("Partial: {} of {} parts combined: {} ({} scenes). ", c.parts, c.declared_parts, names.join(", "), c.scenes)
        };
        if !c.comparable() {
            s.push_str(&format!("These parts used different settings ({}), so the combined score is not shown. ", c.issues.join("; ")));
        } else {
            match c.basis {
                FpsBasis::Rendered => s.push_str("Real game frames, without frame generation. "),
                FpsBasis::Meter => s.push_str("The game's own fps meter; rendered frame times were not recorded for every scene. "),
            }
            s.push_str(&format!("Score: geometric mean across every scene, 100 = {:.0} fps.", mbench_score::REFERENCE_FPS));
        }
        if !c.missing.is_empty() {
            s.push_str(&format!(" Not measured: {}. Only the parts and scenes measured so far are included.", c.missing.join(", ")));
        } else if c.partial {
            s.push_str(" Only the scenes measured so far are included.");
        }
        if c.personal {
            s.push_str(" My settings runs are personal and are not compared with other runs.");
        }
        s
    }

    fn combined_card_h(&self, ui: &Ui, c: &Combined, parts: &[Shown], sw: i32) -> i32 {
        let iw = (sw - 40).max(40);
        let sub = self.combined_sub(c, parts);
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), iw);
        let rows = parts.len() + c.missing.len();
        20 + 20 + 4 + 56 + 4 + sh + 14 + 64 + 12 + 20 + rows as i32 * 30 + 20
    }

    fn paint_combined(&self, ui: &mut Ui, r: Rc, c: &Combined, parts: &[Shown]) {
        card_box(ui, r, th::SURFACE, th::LINE);
        ui.record_container(r, "results-combined");
        let ix = r.x + 20;
        let iw = r.w - 40;
        let mut iy = r.y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 20), &Self::combined_label(c), Font::medium(12), th::ACCENT_HI);
        iy += 20 + 4;
        let fps_text = c.fps.map(chart::fps_label);
        if let Some(v) = &fps_text {
            let num_f = Font::semibold(40);
            let nw = ui.measure(v, num_f).0.ceil() as i32;
            ui.text_left(Rc::new(ix, iy, nw + 4, 56), v, num_f, th::FG_TITLE);
            ui.text_left(Rc::new(ix + nw + 6, iy + 14, 60, 30), "fps", Font::medium(18), th::FAINT);
        } else {
            ui.text_left(Rc::new(ix, iy, iw, 56), "-", Font::semibold(40), th::DIM);
        }
        iy += 56 + 4;
        let sub = self.combined_sub(c, parts);
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, sh), &sub, Font::regular(13), th::DIM);
        iy += sh + 14;
        let tw = (iw - 4 * 8) / 5;
        let score = c.score.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
        let low = c.low1.map_or_else(|| "-".to_string(), |v| format!("{} fps", chart::fps_label(v)));
        let p99 = c.p99.map_or_else(|| "-".to_string(), chart::ms_label);
        let low01 = c.low01.map_or_else(|| "-".to_string(), |v| format!("{} fps", chart::fps_label(v)));
        let longest = c.longest.map_or_else(|| "-".to_string(), chart::ms_label);
        for (k, (label, val)) in [("Score", &score), ("1% low", &low), ("p99 frame time", &p99), ("0.1% low", &low01), ("Longest frame", &longest)].into_iter().enumerate() {
            ui.stat_tile(Rc::new(ix + k as i32 * (tw + 8), iy, tw, 64), label, val);
        }
        iy += 64 + 12;
        // Per-part rows keep every part's headline visible without switching tabs.
        let name_w = 150.min(iw / 4);
        let status_w = (iw - name_w - 92 - 76 - 92).max(80);
        let cols = [("Part", name_w, false), ("Part fps", 92, true), ("Score", 76, true), ("1% low", 92, true), ("Status", status_w, false)];
        let mut cx = ix;
        for (label, w, right) in cols {
            let cr = Rc::new(cx + 4, iy, w - 8, 20);
            if right {
                ui.text_right(cr, label, Font::medium(12), th::FAINT);
            } else {
                ui.text_left(cr, label, Font::medium(12), th::FAINT);
            }
            cx += w;
        }
        iy += 20;
        for (i, p) in parts.iter().enumerate() {
            let rr = Rc::new(ix, iy, iw, 28);
            let hot = ui.pointer_in(rr);
            if i == self.sel_part || hot {
                ui.cv.fill_round_rect(rr, th::R_SM as f32, if hot { th::SURFACE_3 } else { th::SURFACE_2 });
            }
            ui.cv.fill_rect(Rc::new(ix + 4, iy + 27, (iw - 8).max(0), 1), th::LINE);
            let name = part_tab_label(&p.report.pack_id, &p.test_label);
            let fps = p.report.overall_fps.map_or_else(|| "-".to_string(), chart::fps_label);
            let score = p.report.score.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
            let low = p.report.low1_fps.map_or_else(|| "-".to_string(), chart::fps_label);
            let mut cx = ix;
            ui.text_left(Rc::new(cx + 4, iy, name_w - 8, 28), &name, Font::medium(13), th::FG_TITLE);
            cx += name_w;
            ui.text_right(Rc::new(cx + 4, iy, 92 - 8, 28), &fps, Font::regular(13), th::FG);
            cx += 92;
            ui.text_right(Rc::new(cx + 4, iy, 76 - 8, 28), &score, Font::semibold(13), th::FG_TITLE);
            cx += 76;
            ui.text_right(Rc::new(cx + 4, iy, 92 - 8, 28), &low, Font::regular(13), th::FG);
            cx += 92;
            let (st, st_full) = self.part_status(p);
            let st_text = if st == HistoryStatus::Valid || st_full.is_empty() { st.label().to_string() } else { st_full };
            let st_col = if st == HistoryStatus::Valid { th::OK } else { th::WARN };
            ui.text_left(Rc::new(cx + 12, iy, status_w - 16, 28), &st_text, Font::regular(13), st_col);
            let id = kit::id_of(&format!("res-part-row-{i}"));
            ui.add_hit(id, rr, true, true);
            if ui.was_clicked(id) {
                self.queue(Act::Part(i));
            }
            iy += 30;
        }
        // Declared parts with no measured result stay visible in the card.
        for name in &c.missing {
            ui.cv.fill_rect(Rc::new(ix + 4, iy + 27, (iw - 8).max(0), 1), th::LINE);
            let mut cx = ix;
            ui.text_left(Rc::new(cx + 4, iy, name_w - 8, 28), &format!("{name} (not measured)"), Font::regular(13), th::FAINT);
            cx += name_w;
            ui.text_right(Rc::new(cx + 4, iy, 92 - 8, 28), "-", Font::regular(13), th::FAINT);
            cx += 92;
            ui.text_right(Rc::new(cx + 4, iy, 76 - 8, 28), "-", Font::semibold(13), th::FAINT);
            cx += 76;
            ui.text_right(Rc::new(cx + 4, iy, 92 - 8, 28), "-", Font::regular(13), th::FAINT);
            cx += 92;
            ui.text_left(Rc::new(cx + 12, iy, status_w - 16, 28), "Not run", Font::regular(13), th::FAINT);
            iy += 30;
        }
    }

    fn hero_sub(&self, s: &Shown, ended: bool) -> String {
        let r = &s.report;
        let measured = r.scenes.len();
        let expected = if r.expected_scenes > 0 { r.expected_scenes as usize } else { measured };
        let count = if ended && expected > measured { format!("{measured} of {expected} scenes were measured before the run stopped. ") } else { String::new() };
        let basis = if r.overall_fps.is_none() {
            "No frames per second were recorded for this run.".to_string()
        } else {
            match r.fps_basis {
                FpsBasis::Rendered => {
                    let mut t = "Real game frames, without frame generation.".to_string();
                    if r.frame_gen_on {
                        if let Some(g) = r.frame_gen_fps {
                            t.push_str(&format!(" Shown with frame generation: {} fps.", chart::fps_label(g)));
                        }
                    }
                    t
                }
                FpsBasis::Meter => {
                    let mut t = "The game's own fps meter; rendered frame times were not recorded for this run.".to_string();
                    if r.frame_gen_on {
                        t.push_str(" The meter may count generated frames.");
                    }
                    t
                }
            }
        };
        format!("{count}{basis}")
    }

    fn hero_label(&self, r: &Report, ended: bool) -> String {
        let base = match r.fps_basis {
            FpsBasis::Rendered => "Rendered frames per second",
            FpsBasis::Meter => "Frames per second (game meter)",
        };
        if ended { format!("{base} (measured scenes)") } else { base.to_string() }
    }

    fn hero_height(&self, ui: &Ui, s: &Shown, ended: bool, inner_w: i32) -> (i32, i32) {
        let sub = self.hero_sub(s, ended);
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), inner_w);
        let h = 20 + 20 + 4 + 56 + 4 + sh + 14 + 64 + 20;
        (h, sh)
    }

    /// Compact high-signal lines for the Summary card: frame pacing (0.1 % low and the
    /// longest frame, beside the hero's 1 % low), scene warning codes, VRAM headroom,
    /// frame-generation ratio and day/night light deltas.
    pub(super) fn summary_metric_lines(r: &Report) -> Vec<MetricLine> {
        let mut out: Vec<MetricLine> = Vec::new();
        if let Some(t) = pacing_line(r) {
            out.push(MetricLine { text: t, warn: false });
        }
        for s in &r.scenes {
            if s.warnings.is_empty() {
                continue;
            }
            let issue = s.warnings.iter().any(|w| !crowd_in_band(w));
            out.push(MetricLine { text: format!("Scene {} ({}): {}", s.scene + 1, scene_display(&s.name, s.scene), s.warnings.join(", ")), warn: issue });
        }
        if let Some(v) = &r.vram_headroom {
            out.push(MetricLine { text: format!("VRAM headroom: {}", vram_compact_body(v)), warn: v.drops > 0 });
        }
        if let Some(fg) = r.frame_gen_ratio {
            out.push(MetricLine { text: fg_ratio_line(fg), warn: false });
        }
        for d in &r.light_deltas {
            out.push(MetricLine { text: light_delta_line(d), warn: false });
        }
        out
    }

    fn summary_metrics_h(&self, ui: &Ui, r: &Report, inner_w: i32) -> i32 {
        let lines = Self::summary_metric_lines(r);
        if lines.is_empty() {
            return 0;
        }
        let mut h = 20 + 20 + 4;
        for l in &lines {
            h += wrap_h(ui.cv, &l.text, Font::regular(13), inner_w) + 6;
        }
        h + 14
    }

    fn paint_summary_metrics(&self, ui: &mut Ui, r: Rc, s: &Shown) {
        card_box(ui, r, th::SURFACE, th::LINE);
        ui.record_container(r, "results-metrics");
        let ix = r.x + 20;
        let iw = r.w - 40;
        let mut iy = r.y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 20), "Run metrics", Font::semibold(12), th::FAINT);
        iy += 20 + 4;
        for l in Self::summary_metric_lines(&s.report) {
            let lh = wrap_h(ui.cv, &l.text, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, lh), &l.text, Font::regular(13), if l.warn { th::WARN } else { th::FG });
            iy += lh + 6;
        }
    }

    fn hw_recorded(&self, r: &Report) -> Option<String> {
        if r.gpu_source != GpuSource::Recorded {
            return None;
        }
        let gpu = r.setup_value("Graphics").or_else(|| r.setup_value("GPU")).or_else(|| r.gpu.as_ref().map(|g| g.name.clone()))?;
        let driver = r.setup_value("Driver").or_else(|| r.fp.driver.clone()).or_else(|| r.gpu.as_ref().and_then(|g| g.driver.clone()));
        Some(match driver {
            Some(d) => format!("Graphics card: {gpu}. Driver: {d}."),
            None => format!("Graphics card: {gpu}."),
        })
    }

    fn why_text(&self, s: &Shown) -> (String, String, String) {
        let r = &s.report;
        let (_, st_text) = self.result_status(s);
        if let Some(c) = &r.crash {
            (c.title.to_string(), c.plain.to_string(), c.hint.to_string())
        } else {
            let title = "The run ended early".to_string();
            let plain = if !r.game_crashed.is_empty() { "The game closed before the run finished. The scenes measured before it are kept.".to_string() } else { format!("{}. The scenes measured before it are kept.", st_text.strip_prefix("Ended early: ").unwrap_or(&st_text)) };
            (title, plain, "Run again when you are ready. Open the logs for the last lines of the run.".to_string())
        }
    }

    fn why_height(&self, ui: &Ui, s: &Shown, inner_w: i32) -> i32 {
        let (title, plain, hint) = self.why_text(s);
        let th_ = wrap_h(ui.cv, &title, Font::semibold(15), inner_w);
        let ph = wrap_h(ui.cv, &plain, Font::regular(13), inner_w);
        let hh = wrap_h(ui.cv, &hint, Font::regular(13), inner_w);
        let mut h = 20 + 20 + 4 + th_ + 4 + ph + 8 + hh;
        if let Some(t) = &self.tool_tail {
            if self.error.as_deref().is_some_and(is_tool_error_code) {
                let line = format!("Last tool output: {t}");
                h += 8 + wrap_h(ui.cv, &line, Font::regular(12), inner_w);
            }
        }
        h + 12 + 36 + 20
    }

    fn since_height(&self, ui: &Ui, s: &Shown, inner_w: i32) -> i32 {
        let Some(c) = s.cmp.as_ref() else {
            let big = wrap_h(ui.cv, "No earlier comparable run.", Font::semibold(16), inner_w);
            let sub = s.report.no_compare_text();
            let sh = wrap_h(ui.cv, &sub, Font::regular(13), inner_w);
            let hint = "Comparisons only use runs with the same test, length, settings and recorded hardware.";
            let hh = wrap_h(ui.cv, hint, Font::regular(12), inner_w);
            let hw = self.hw_recorded(&s.report).unwrap_or_else(|| "Graphics card and driver were not recorded in this run.".to_string());
            let wh = wrap_h(ui.cv, &hw, Font::regular(12), inner_w);
            return 20 + 20 + 4 + big + 4 + sh + 10 + hh + 6 + wh + 20;
        };
        let mut h = 20 + 20 + 4;
        if let Some(d) = &c.overall {
            h += line_h(20) + 4;
            let headline = compare::headline_ab(c, "This run", s.prev_when.as_deref().unwrap_or("the previous run"));
            h += wrap_h(ui.cv, &headline, Font::regular(13), inner_w) + 8;
            let changed = if c.changed.is_empty() && c.changed_setup.is_empty() {
                "Same test and settings.".to_string()
            } else {
                let all: Vec<&str> = c.changed.iter().copied().chain(c.changed_setup.iter().map(String::as_str)).collect();
                format!("Changed since then: {}", all.join(", "))
            };
            h += wrap_h(ui.cv, &changed, Font::regular(12), inner_w) + 6;
            let notes = c.notes.join(" ");
            if !notes.is_empty() {
                h += wrap_h(ui.cv, &notes, Font::regular(12), inner_w) + 6;
            }
            let hw = self.hw_recorded(&s.report).unwrap_or_else(|| "Graphics card and driver were not recorded in this run.".to_string());
            h += wrap_h(ui.cv, &hw, Font::regular(12), inner_w);
            let _ = d;
        } else {
            let headline = compare::headline_ab(c, "This run", s.prev_when.as_deref().unwrap_or("the previous run"));
            h += wrap_h(ui.cv, &headline, Font::semibold(16), inner_w);
        }
        h + 20
    }

    fn paint_hero(&self, ui: &mut Ui, r: Rc, s: &Shown, ended: bool) {
        card_box(ui, r, th::SURFACE, th::LINE);
        ui.record_container(r, "results-hero");
        let ix = r.x + 20;
        let iw = r.w - 40;
        let mut iy = r.y + 20;
        let label = self.hero_label(&s.report, ended);
        ui.text_left(Rc::new(ix, iy, iw, 20), &label, Font::medium(12), th::FAINT);
        iy += 20 + 4;
        let fps_text = s.report.overall_fps.map(chart::fps_label);
        if let Some(v) = &fps_text {
            let num_f = Font::semibold(40);
            let nw = ui.measure(v, num_f).0.ceil() as i32;
            ui.text_left(Rc::new(ix, iy, nw + 4, 56), v, num_f, th::FG_TITLE);
            ui.text_left(Rc::new(ix + nw + 6, iy + 14, 60, 30), "fps", Font::medium(18), th::FAINT);
        } else {
            ui.text_left(Rc::new(ix, iy, iw, 56), "-", Font::semibold(40), th::DIM);
        }
        iy += 56 + 4;
        let sub = self.hero_sub(s, ended);
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, sh), &sub, Font::regular(13), th::DIM);
        iy += sh + 14;
        let tw = (iw - 2 * 8) / 3;
        let score = s.report.score.map_or("-".to_string(), |v| format!("{v:.1}"));
        let low = s.report.low1_fps.map_or("-".to_string(), |v| format!("{} fps", chart::fps_label(v)));
        let p99 = s.report.p99_ms.map_or("-".to_string(), chart::ms_label);
        ui.stat_tile(Rc::new(ix, iy, tw, 64), "Score", &score);
        ui.stat_tile(Rc::new(ix + tw + 8, iy, tw, 64), "1% low", &low);
        ui.stat_tile(Rc::new(ix + 2 * (tw + 8), iy, tw, 64), "p99 frame time", &p99);
    }

    fn paint_why(&self, ui: &mut Ui, r: Rc, s: &Shown) {
        card_box(ui, r, th::SURFACE, th::LINE);
        ui.record_container(r, "why-ended");
        let ix = r.x + 20;
        let iw = r.w - 40;
        let mut iy = r.y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 20), "Why it ended", Font::semibold(12), th::FAINT);
        iy += 20 + 4;
        let (title, plain, hint) = self.why_text(s);
        let th_ = wrap_h(ui.cv, &title, Font::semibold(15), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, th_), &title, Font::semibold(15), th::BAD);
        iy += th_ + 4;
        let ph = wrap_h(ui.cv, &plain, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, ph), &plain, Font::regular(13), th::DIM);
        iy += ph + 8;
        let hh = wrap_h(ui.cv, &hint, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, hh), &hint, Font::regular(13), th::DIM);
        iy += hh;
        if let Some(t) = &self.tool_tail {
            if self.error.as_deref().is_some_and(is_tool_error_code) {
                iy += 8;
                let line = format!("Last tool output: {t}");
                let lh = wrap_h(ui.cv, &line, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, lh), &line, Font::regular(12), th::DIM);
                iy += lh;
            }
        }
        iy += 12;
        if ui.button(kit::id_of("res-open-logs"), Rc::new(ix, iy, 128, 36), "Open logs", ButtonKind::Primary, ButtonSize::Md, true) {
            self.queue(Act::OpenLogsView);
        }
    }

    fn paint_since(&self, ui: &mut Ui, r: Rc, s: &Shown) {
        card_box(ui, r, th::SURFACE, th::LINE);
        ui.record_container(r, "since-last");
        let ix = r.x + 20;
        let iw = r.w - 40;
        let mut iy = r.y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 20), "Since your last run", Font::semibold(12), th::FAINT);
        iy += 20 + 4;
        if let Some(c) = s.cmp.as_ref() {
            if let Some(d) = &c.overall {
                let col = change_color(d.abs, c.overall_within_noise);
                ui.text_left(Rc::new(ix, iy, iw, line_h(20)), &compare::delta_text(d), Font::semibold(20), col);
                iy += line_h(20) + 4;
                let headline = compare::headline_ab(c, "This run", s.prev_when.as_deref().unwrap_or("the previous run"));
                let hh = wrap_h(ui.cv, &headline, Font::regular(13), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, hh), &headline, Font::regular(13), th::DIM);
                iy += hh + 8;
                let changed = if c.changed.is_empty() && c.changed_setup.is_empty() {
                    ("Same test and settings.".to_string(), th::DIM)
                } else {
                    let all: Vec<&str> = c.changed.iter().copied().chain(c.changed_setup.iter().map(String::as_str)).collect();
                    (format!("Changed since then: {}", all.join(", ")), th::WARN)
                };
                let ch = wrap_h(ui.cv, &changed.0, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, ch), &changed.0, Font::regular(12), changed.1);
                iy += ch + 6;
                let notes = c.notes.join(" ");
                if !notes.is_empty() {
                    let nh = wrap_h(ui.cv, &notes, Font::regular(12), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, nh), &notes, Font::regular(12), th::DIM);
                    iy += nh + 6;
                }
                let hw = self.hw_recorded(&s.report).unwrap_or_else(|| "Graphics card and driver were not recorded in this run.".to_string());
                let wh = wrap_h(ui.cv, &hw, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, wh), &hw, Font::regular(12), th::DIM);
                return;
            }
            let headline = compare::headline_ab(c, "This run", s.prev_when.as_deref().unwrap_or("the previous run"));
            let hh = wrap_h(ui.cv, &headline, Font::semibold(16), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, hh), &headline, Font::semibold(16), th::FG_TITLE);
            return;
        }
        let big = "No earlier comparable run.";
        let bh = wrap_h(ui.cv, big, Font::semibold(16), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, bh), big, Font::semibold(16), th::FG_TITLE);
        iy += bh + 4;
        let sub = s.report.no_compare_text();
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, sh), &sub, Font::regular(13), th::DIM);
        iy += sh + 10;
        let hint = "Comparisons only use runs with the same test, length, settings and recorded hardware.";
        let hh = wrap_h(ui.cv, hint, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, hh), hint, Font::regular(12), th::FAINT);
        iy += hh + 6;
        let hw = self.hw_recorded(&s.report).unwrap_or_else(|| "Graphics card and driver were not recorded in this run.".to_string());
        let wh = wrap_h(ui.cv, &hw, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, wh), &hw, Font::regular(12), th::DIM);
    }

    /// g2: the catalogue error card height (0 when there is no error to show).
    pub(super) fn result_error_h(&self, ui: &Ui, sw: i32) -> i32 {
        let Some(code) = &self.error else { return 0 };
        let en = errors::lookup(code);
        let inner = (sw - 32).max(80);
        let wh = wrap_h(ui.cv, en.what, Font::regular(13), inner);
        let fix = if errors::has_fix(&en) { format!("What to do: {}", en.fix) } else { String::new() };
        let fh = if fix.is_empty() { 0 } else { wrap_h(ui.cv, &fix, Font::regular(13), inner) };
        let mut h = 16 + 28 + 4 + wh + 8 + fh;
        if let Some(t) = &self.tool_tail {
            if is_tool_error_code(code) {
                h += 8 + wrap_h(ui.cv, &format!("Last tool output: {t}"), Font::regular(12), inner);
            }
        }
        if en.recover {
            h += 10 + 42;
        }
        h + 16
    }

    /// g2: the same plain error card as the Benchmark page, with the one-click
    /// Recover action when the catalogue entry offers it.
    pub(super) fn paint_result_error(&self, ui: &mut Ui, x: i32, y: i32, sw: i32) {
        let Some(code) = &self.error else { return };
        let en = errors::lookup(code);
        let h = self.result_error_h(ui, sw);
        card_box(ui, Rc::new(x, y, sw, h), th::SURFACE, th::BAD);
        ui.record_container(Rc::new(x, y, sw, h), "results-error");
        let ix = x + 16;
        let iw = (sw - 32).max(80);
        let mut iy = y + 16;
        ui.text_left(Rc::new(ix, iy, iw - 130, 28), en.title, Font::semibold(15), th::BAD);
        ui.text_right(Rc::new(x + sw - 16 - 130, iy, 130, 28), &format!("Code: {code}"), Font::regular(12), th::DIM);
        iy += 28 + 4;
        let wh = wrap_h(ui.cv, en.what, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, wh), en.what, Font::regular(13), th::FG);
        iy += wh + 8;
        let fix = if errors::has_fix(&en) { format!("What to do: {}", en.fix) } else { String::new() };
        let fh = if fix.is_empty() { 0 } else { wrap_h(ui.cv, &fix, Font::regular(13), iw) };
        if !fix.is_empty() {
            ui.text_wrap(Rc::new(ix, iy, iw, fh), &fix, Font::regular(13), th::WARN);
        }
        iy += fh;
        if let Some(t) = &self.tool_tail {
            if is_tool_error_code(code) {
                iy += 8;
                let line = format!("Last tool output: {t}");
                let lh = wrap_h(ui.cv, &line, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, lh), &line, Font::regular(12), th::DIM);
                iy += lh;
            }
        }
        if en.recover {
            iy += 10;
            let rec_label = if self.recovering { "Recovering..." } else { "Recover after an interrupted run" };
            if ui.button(kit::id_of("res-error-recover"), Rc::new(ix, iy, 282, 42), rec_label, ButtonKind::Primary, ButtonSize::Md, !self.recovering && !self.running()) {
                self.queue(Act::Recover);
            }
        }
    }

    pub(super) fn results_tab_sub(&self) -> &'static str {
        match self.results_tab {
            ResultsTab::Summary => "",
            ResultsTab::Details => "Frames per second by scene, frame time and hardware for the selected run.",
            ResultsTab::History => "Every finished run on this PC, newest first.",
            ResultsTab::Compare => "Put two runs of the same test side by side.",
            ResultsTab::Sweep => "Test several presets in a row on the same PC.",
        }
    }

    /// Title, subtitle and the Results tabs row; returns the y below the tabs.
    pub(super) fn results_header(&self, ui: &mut Ui, x: i32, y: i32, sw: i32) -> i32 {
        let sub = self.results_tab_sub();
        ui.text_left(Rc::new(x, y, sw, line_h(26)), "Results", Font::semibold(26), th::FG_TITLE);
        let mut yy = y + line_h(26) + 2;
        let sh = wrap_h(ui.cv, sub, Font::regular(13), sw);
        ui.text_wrap(Rc::new(x, yy, sw, sh), sub, Font::regular(13), th::DIM);
        yy += sh + 8;
        let tabs_w = sw.min(620);
        let labels: Vec<&str> = ResultsTab::ALL.iter().map(|t| t.label()).collect();
        if let Some(i) = ui.tabs(kit::id_of("results-tabs"), Rc::new(x, yy, tabs_w, 38), &labels, self.results_tab.index(), true) {
            self.queue(Act::ResultsTab(ResultsTab::ALL[i]));
        }
        yy + 38 + 14
    }

    pub(super) fn results_header_h(&self, ui: &Ui, sw: i32) -> i32 {
        let sub = self.results_tab_sub();
        line_h(26) + 2 + wrap_h(ui.cv, sub, Font::regular(13), sw) + 8 + 38 + 14
    }

    pub(super) fn view_results(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        match self.results_tab {
            ResultsTab::Details => return self.view_details(ui, l),
            ResultsTab::History => return self.view_history(ui, l),
            ResultsTab::Compare => return self.view_compare(ui, l),
            ResultsTab::Sweep => return self.view_sweep(ui, l),
            ResultsTab::Summary => {}
        }
        let total = self.summary_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = c.y;
            let (sub, _head_h) = self.results_head(ui, sw);
            ui.text_left(Rc::new(c.x, y, sw, line_h(26)), "Results", Font::semibold(26), th::FG_TITLE);
            y += line_h(26) + 2;
            let sub_sh = wrap_h(ui.cv, &sub, Font::regular(13), sw);
            ui.text_wrap(Rc::new(c.x, y, sw, sub_sh), &sub, Font::regular(13), th::DIM);
            y += sub_sh + 8;
            let tabs_w = sw.min(620);
            let labels: Vec<&str> = ResultsTab::ALL.iter().map(|t| t.label()).collect();
            if let Some(i) = ui.tabs(kit::id_of("results-tabs"), Rc::new(c.x, y, tabs_w, 38), &labels, self.results_tab.index(), true) {
                self.queue(Act::ResultsTab(ResultsTab::ALL[i]));
            }
            let _ = sub;
            y += 38 + 14;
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
                if ui.button(kit::id_of("res-empty-history"), Rc::new(c.x + 20, y + 68, 150, 32), "Open history", ButtonKind::Default, ButtonSize::Sm, true) {
                    self.queue(Act::ResultsTab(ResultsTab::History));
                }
                if ui.button(kit::id_of("res-empty-start"), Rc::new(c.x + 178, y + 68, 180, 32), "Start a benchmark", ButtonKind::Primary, ButtonSize::Sm, true) {
                    self.queue(Act::Nav(Dest::Benchmark));
                }
                return;
            };
            if self.loading {
                card_box(ui, Rc::new(c.x, y, sw, 60), th::SURFACE, th::LINE);
                ui.text_left(Rc::new(c.x + 16, y, sw - 32, 60), "Reading the run...", Font::regular(13), th::DIM);
                return;
            }
            let (_, _, ended_now) = self.result_banner(s);
            let acts = self.result_actions(s, ended_now);
            let widths: Vec<i32> = acts.iter().map(|(l, _, _, _)| (ui.measure(l, Font::medium(14)).0.ceil() as i32 + 36).max(110)).collect();
            let (pos, ah) = flow(&widths, sw, 10, 8, 36);
            for (k, (label, act, kind, en)) in acts.into_iter().enumerate() {
                let (ox, oy) = pos[k];
                let id = match act {
                    Act::OpenLogsView | Act::OpenDetails => "res-primary",
                    Act::OpenShare => "res-share",
                    Act::Copy => "res-copy",
                    Act::Open => "res-open-folder",
                    _ => "res-other",
                };
                if ui.button(kit::id_of(id), Rc::new(c.x + ox, y + oy, widths[k], 36), label, kind, ButtonSize::Md, en) {
                    self.queue(act);
                }
            }
            y += ah;
            if !self.result_note.is_empty() {
                y += 8;
                let nh = wrap_h(ui.cv, &self.result_note, Font::regular(12), sw);
                ui.text_wrap(Rc::new(c.x, y, sw, nh), &self.result_note, Font::regular(12), th::DIM);
                y += nh;
            }
            // 0.1.6: its place on medusabench.com, and removing it.
            let online = self.online_panel();
            if !online.is_empty() {
                let oy = y;
                y = paint_panel(self, ui, &online, c.x, y, sw);
                ui.record_container(Rc::new(c.x, oy, sw, y - oy), "online-panel");
            }
            y += 12;
            let (kind, btext) = self.top_verdict(s);
            let bh = banner_box(ui, c.x, y, sw, kind, &btext);
            y += bh + 12;
            if let Some(comb) = self.combined() {
                let ch = self.combined_card_h(ui, &comb, &self.results, sw);
                self.paint_combined(ui, Rc::new(c.x, y, sw, ch), &comb, &self.results);
                y += ch + 12;
            } else {
                let ended = self.result_banner(s).2;
                let gap = 12;
                let right_w = (((sw - gap) * 100) / 255).max(300);
                let right_w = right_w.min(sw - gap - 280).max(240);
                let left_w = sw - gap - right_w;
                let (hero_h, _) = self.hero_height(ui, s, ended, left_w - 40);
                let right_h = if ended { self.why_height(ui, s, right_w - 40) } else { self.since_height(ui, s, right_w - 40) };
                let row_h = hero_h.max(right_h);
                self.paint_hero(ui, Rc::new(c.x, y, left_w, row_h), s, ended);
                if ended {
                    self.paint_why(ui, Rc::new(c.x + left_w + gap, y, right_w, row_h), s);
                } else {
                    self.paint_since(ui, Rc::new(c.x + left_w + gap, y, right_w, row_h), s);
                }
                y += row_h + 14;
                let mh = self.summary_metrics_h(ui, &s.report, sw - 40);
                if mh > 0 {
                    self.paint_summary_metrics(ui, Rc::new(c.x, y, sw, mh), s);
                    y += mh + 12;
                }
            }
            self.paint_note_lines(ui, c.x, y, sw, s);

        });
    }

    /// The verdict line at the top: the whole run when it has parts, else the shown result.
    fn top_verdict(&self, s: &Shown) -> (BannerKind, String) {
        if self.combined().is_none() {
            let (k, t, _) = self.result_banner(s);
            return (k, t);
        }
        let mut ok = 0;
        let mut bad: Vec<String> = Vec::new();
        let (mut scenes, mut checks, mut stress) = (0, 0, 0);
        for p in &self.results {
            scenes += p.report.scenes.len();
            checks += p.report.check_scenes;
            stress += p.report.stress_scenes;
            let name = part_tab_label(&p.report.pack_id, &p.test_label);
            match self.part_status(p).0 {
                HistoryStatus::Valid => ok += 1,
                HistoryStatus::Partial => bad.push(format!("{name} partial")),
                HistoryStatus::EndedEarly => bad.push(format!("{name} ended early")),
                HistoryStatus::Invalid if p.report.score.is_some() => bad.push(format!("{name} not valid")),
                HistoryStatus::Invalid => bad.push(format!("{name} has no score")),
            }
        }
        for m in &self.session_scope.missing {
            bad.push(format!("{} not run", missing_part_label(m)));
        }
        let total = self.results.len() + self.session_scope.missing.len();
        let notes = self.notes_suffix(&s.report);
        let counted = scene_counts(scenes, checks, stress);
        if bad.is_empty() {
            (BannerKind::Ok, format!("Valid run. All {total} parts finished: {counted} measured.{notes}"))
        } else {
            (BannerKind::Warn, format!("Partial run: {ok} of {total} parts valid ({}). {counted} measured.{notes}", bad.join(", ")))
        }
    }

    /// Every note of the run, one line each; a run with parts names the part.
    fn note_lines(&self, s: &Shown) -> Vec<String> {
        if self.results.len() > 1 {
            self.results
                .iter()
                .flat_map(|p| {
                    let name = part_tab_label(&p.report.pack_id, &p.test_label);
                    p.report.warnings.iter().map(move |w| format!("{name}: {w}"))
                })
                .collect()
        } else {
            s.report.warnings.clone()
        }
    }

    fn note_lines_h(&self, s: &Shown) -> i32 {
        let n = self.note_lines(s).len();
        if n == 0 {
            return 0;
        }
        (n.min(NOTE_LINES_MAX) as i32 + i32::from(n > NOTE_LINES_MAX)) * 22
    }

    /// The notes as one plain line each (the full text is on the Details tab).
    fn paint_note_lines(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, s: &Shown) {
        let lines = self.note_lines(s);
        let mut iy = y;
        for l in lines.iter().take(NOTE_LINES_MAX) {
            ui.cv.fill_round_rect(Rc::new(x + 2, iy + 8, 6, 6), 3.0, th::WARN);
            ui.text_left(Rc::new(x + 16, iy, sw - 16, 22), l, Font::regular(13), th::DIM);
            iy += 22;
        }
        if lines.len() > NOTE_LINES_MAX {
            let more = lines.len() - NOTE_LINES_MAX;
            let t = if more == 1 { "1 more note on the Details tab.".to_string() } else { format!("{more} more notes on the Details tab.") };
            ui.text_left(Rc::new(x + 16, iy, sw - 16, 22), &t, Font::regular(12), th::FAINT);
        }
    }

    /// The shown result's notes in full (Details tab).
    pub(super) fn full_notes_h(&self, ui: &Ui, s: &Shown, sw: i32) -> i32 {
        s.report.warnings.iter().map(|w| (wrap_h(ui.cv, w, Font::medium(13), (sw - 30).max(40)) + 16).max(40) + 8).sum()
    }

    pub(super) fn paint_full_notes(&self, ui: &mut Ui, x: i32, mut y: i32, sw: i32, s: &Shown) -> i32 {
        for w in &s.report.warnings {
            y += banner_box(ui, x, y, sw, BannerKind::Warn, w) + 8;
        }
        y
    }

    /// The scene picture cards of the shown result (Details tab).
    pub(super) fn scene_grid_h(&self, ui: &Ui, s: &Shown, sw: i32) -> i32 {
        let items = self.result_card_items(s, self.result_banner(s).2);
        if items.is_empty() {
            return 20 + 6 + 24 + 8;
        }
        let cols = if sw >= 860 { 5 } else if sw >= 620 { 4 } else if sw >= 430 { 3 } else { 2 };
        let gap = 10;
        let card_w = ((sw - (cols - 1) * gap) / cols).max(110);
        let inner_cw = card_w - 20;
        let sub_h = items.iter().map(|it| wrap_h(ui.cv, &it.sub, Font::regular(12), inner_cw)).max().unwrap_or(0);
        let card_h = 10 + 62 + 8 + 18 + 2 + 26 + 2 + sub_h + 10;
        let rows = (items.len() as i32 + cols - 1) / cols;
        20 + 6 + rows * card_h + (rows - 1) * gap + 8
    }

    pub(super) fn paint_scene_grid(&self, ui: &mut Ui, x: i32, mut y: i32, sw: i32, s: &Shown) -> i32 {
        let ended = self.result_banner(s).2;
        label_box(ui, x, y, sw, 20, "Scenes", th::FAINT);
        y += 20 + 6;
        let items = self.result_card_items(s, ended);
        if items.is_empty() {
            ui.text_left(Rc::new(x, y, sw, 24), "No scenes were measured in this run.", Font::regular(13), th::DIM);
            y += 24 + 8;
        } else {
            let cols = if sw >= 860 { 5 } else if sw >= 620 { 4 } else if sw >= 430 { 3 } else { 2 };
            let gap = 10;
            let card_w = ((sw - (cols - 1) * gap) / cols).max(110);
            let inner_cw = card_w - 20;
            let mut sub_h = 0;
            for it in &items {
                sub_h = sub_h.max(wrap_h(ui.cv, &it.sub, Font::regular(12), inner_cw));
            }
            let card_h = 10 + 62 + 8 + 18 + 2 + 26 + 2 + sub_h + 10;
            for (n, it) in items.iter().enumerate() {
                let row = (n as i32) / cols;
                let col = (n as i32) % cols;
                let r = Rc::new(x + col * (card_w + gap), y + row * (card_h + gap), card_w, card_h);
                ui.cv.fill_round_rect(r, 10.0, th::SURFACE);
                ui.cv.stroke_round_rect(r, 10.0, th::LINE, 1.0);
                ui.record_container(r, "scene-card");
                let img = Rc::new(r.x + 10, r.y + 10, inner_cw, 62);
                ui.cv.fill_round_rect(img, 6.0, th::BG_SUNKEN);
                if let Some(art) = it.art {
                    draw_art_cover(ui, art, img);
                }
                if it.dim {
                    ui.cv.fill_rect(img, th::tint(th::BG_SUNKEN, 170));
                }
                let tx = r.x + 10;
                let ty = img.bottom() + 8;
                ui.text_left(Rc::new(tx, ty, inner_cw, 18), &it.name, Font::regular(12), if it.dim { th::FAINT } else { th::DIM });
                let fy = ty + 18 + 2;
                ui.text_left(Rc::new(tx, fy, inner_cw, 26), &it.fps, Font::semibold(18), if it.dim { th::FAINT } else { th::FG_TITLE });
                let sy = fy + 26 + 2;
                ui.text_wrap(Rc::new(tx, sy, inner_cw, sub_h), &it.sub, Font::regular(12), th::FAINT);
            }
            let rows = (items.len() as i32 + cols - 1) / cols;
            y += rows * card_h + (rows - 1) * gap + 8;
        }
        y
    }

    fn results_head(&self, ui: &Ui, sw: i32) -> (String, i32) {
        let sub = match self.shown.as_ref() {
            Some(s) => {
                let ended = self.result_banner(s).2;
                let mut t = format!("{} - {}", s.header_label(), s.when);
                if ended {
                    t.push_str(" - ended early");
                }
                // S-TESTER-UI: a run on the player's own accepted copy (trust tier recorded).
                if s.report.untested_runtime {
                    t.push_str(" - untested runtime");
                }
                t
            }
            None => "Finished runs on this PC.".to_string(),
        };
        let sh = wrap_h(ui.cv, &sub, Font::regular(13), sw);
        let _ = sh;
        (sub.clone(), line_h(26) + 2 + sh)
    }

    /// The header row of a shown result: Share first, then Copy, details or logs, the folder.
    fn result_actions(&self, s: &Shown, ended: bool) -> Vec<(&'static str, Act, ButtonKind, bool)> {
        let primary = if ended { ("Open logs", Act::OpenLogsView) } else { ("Open details", Act::OpenDetails) };
        vec![
            ("Share result", Act::OpenShare, ButtonKind::Primary, s.dir.is_some()),
            ("Copy", Act::Copy, ButtonKind::Default, true),
            (primary.0, primary.1, ButtonKind::Default, true),
            ("Open run data folder", Act::Open, ButtonKind::Ghost, s.dir.is_some()),
        ]
    }

    fn summary_total(&self, ui: &Ui, sw: i32) -> i32 {
        let (_, head_h) = self.results_head(ui, sw);
        let mut h = 18 + head_h + 8 + 38 + 14;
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
        let widths: Vec<i32> = self.result_actions(s, self.result_banner(s).2).iter().map(|(l, _, _, _)| (ui.measure(l, Font::medium(14)).0.ceil() as i32 + 36).max(110)).collect();
        h += flow(&widths, sw, 10, 8, 36).1;
        if !self.result_note.is_empty() {
            h += 8 + wrap_h(ui.cv, &self.result_note, Font::regular(12), sw);
        }
        h += panel_height(ui, &self.online_panel(), sw);
        h += 12;
        let (_, vtext) = self.top_verdict(s);
        h += (wrap_h(ui.cv, &vtext, Font::medium(13), (sw - 30).max(40)) + 16).max(40) + 12;
        if let Some(c) = self.combined() {
            h += self.combined_card_h(ui, &c, &self.results, sw) + 12;
        } else {
            let ended = self.result_banner(s).2;
            let gap = 12;
            let right_w = (((sw - gap) * 100) / 255).max(300);
            let right_w = right_w.min(sw - gap - 280).max(240);
            let left_w = sw - gap - right_w;
            let (hero_h, _) = self.hero_height(ui, s, ended, left_w - 40);
            let right_h = if ended { self.why_height(ui, s, right_w - 40) } else { self.since_height(ui, s, right_w - 40) };
            h += hero_h.max(right_h) + 14;
            let mh = self.summary_metrics_h(ui, &s.report, sw - 40);
            if mh > 0 {
                h += mh + 12;
            }
        }
        h += self.note_lines_h(s);
        h + 14 + 10
    }



    // ------------------------------------------------------------- share modal

    pub(super) fn paint_share_modal(&self, ui: &mut Ui, l: &Layout) {
        if !self.share_open {
            return;
        }
        ui.push_modal();
        ui.cv.fill_rect(l.client, th::tint(th::BG_SUNKEN, 204));
        let w = 620.min((l.client.w - 60).max(360));
        let inner_w = w - 40;
        let intro = "Nothing leaves this PC unless you upload it. The share file holds scores, your graphics card, driver and a coarse PC summary, never your folder names, user name or paths.";
        let ih = wrap_h(ui.cv, intro, Font::regular(13), inner_w);
        let result_line = self.shown.as_ref().map(|s| {
            let n = self.results.len();
            if n > 1 {
                format!("Sharing part {} of {}: {} - {}", self.sel_part + 1, n, s.test_label, s.when)
            } else {
                format!("Sharing: {} - {}", s.test_label, s.when)
            }
        });
        let rh = if result_line.is_some() { line_h(13) + 4 } else { 0 };
        let parts_note = (self.results.len() > 1).then(|| format!("Upload sends this benchmark as one result, with all {} parts. Save share file and Save picture save the part shown; pick another part in the parts table to save it.", self.results.len()));
        let ph = parts_note.as_ref().map_or(0, |t| wrap_h(ui.cv, t, Font::regular(12), inner_w) + 4);
        // 0.1.5: not while an upload is waiting for its approval or sending (it saves the share file itself).
        let can_export = self.shown.as_ref().is_some_and(|s| s.dir.is_some()) && !self.save_busy && !self.running() && !self.upload_busy();
        let upload_off = self.upload_off();
        let idle = self.upload_stage == UploadStage::Idle;
        // 0.1.2: a run that cannot be uploaded says why next to the disabled button, before any click.
        let block = if upload_off || !idle { None } else { self.upload_block() };
        let bh = block.as_ref().map_or(0, |t| 8 + wrap_h(ui.cv, t, Font::regular(13), inner_w));
        // The manual way (path, upload page) only while no upload panel is open.
        // 0.1.2: the file the user saved (where they chose), never the run folder's own copy.
        let path = self.saved_path.as_ref().filter(|_| idle).map(|p| if self.save_cancelled { format!("Saved earlier: {}", p.display()) } else { p.display().to_string() });
        let path_h = path.as_ref().map_or(0, |t| 8 + wrap_h(ui.cv, t, Font::medium(13), inner_w));
        let how = "To upload by hand: click Open upload page, click Browse on the page, paste the path into the file name box and press Enter.";
        let is_share = self.saved_path.as_ref().and_then(|p| p.extension()).is_some_and(|e| e.eq_ignore_ascii_case(mbench_score::share::EXT));
        let how_h = if path.is_some() { 8 + 36 + if is_share { 8 + wrap_h(ui.cv, how, Font::regular(12), inner_w) } else { 0 } } else { 0 };
        let msg = self.share_msg.clone();
        let mh = if msg.is_empty() { 0 } else { 8 + wrap_h(ui.cv, &msg, Font::regular(13), inner_w) };
        let panel = self.upload_panel(upload_off);
        let panel_h = panel_height(ui, &panel, inner_w);
        let h = 20 + 36 + 8 + ih + 8 + rh + ph + 12 + 36 + 8 + 36 + bh + panel_h + path_h + how_h + mh + 20;
        let x = (l.client.w - w) / 2;
        let y = ((l.client.h - h) / 2).max(12);
        let r = Rc::new(x, y, w, h);
        card_box(ui, r, th::SURFACE, th::LINE_STRONG);
        ui.record_container(r, "share-modal");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy + 5, inner_w - 100, 26), "Share a result", Font::semibold(15), th::FG_TITLE);
        if ui.button(kit::id_of("share-close"), Rc::new(ix + inner_w - 92, iy, 92, 36), "Close", ButtonKind::Ghost, ButtonSize::Md, true) {
            self.queue(Act::CloseShare);
        }
        iy += 36 + 8;
        ui.text_wrap(Rc::new(ix, iy, inner_w, ih), intro, Font::regular(13), th::DIM);
        iy += ih + 8;
        if let Some(line) = result_line {
            ui.text_left(Rc::new(ix, iy, inner_w, line_h(13)), &line, Font::medium(13), th::FG);
            iy += line_h(13) + 4;
        }
        if let Some(t) = parts_note.as_deref() {
            let th_ = wrap_h(ui.cv, t, Font::regular(12), inner_w);
            ui.text_wrap(Rc::new(ix, iy, inner_w, th_), t, Font::regular(12), th::FAINT);
            iy += th_ + 4;
        }
        iy += 12;
        let mut bx = ix;
        if !upload_off {
            let label = "Upload to medusabench.com";
            let bw = (ui.measure(label, Font::medium(14)).0.ceil() as i32 + 36).max(110);
            let can_upload = can_export && block.is_none() && (idle || (self.upload_stage == UploadStage::Active && self.upload_view.done));
            if ui.button(kit::id_of("share-upload"), Rc::new(bx, iy, bw, 36), label, if idle { ButtonKind::Primary } else { ButtonKind::Default }, ButtonSize::Md, can_upload) {
                self.queue(Act::UploadBegin);
            }
            bx += bw + 8;
        }
        let export_kind = if upload_off && self.saved_path.is_none() { ButtonKind::Primary } else { ButtonKind::Default };
        if ui.button(kit::id_of("share-export"), Rc::new(bx, iy, 150, 36), "Save share file", export_kind, ButtonSize::Md, can_export) {
            self.queue(Act::ShareExport);
        }
        bx += 158;
        if ui.button(kit::id_of("share-copy"), Rc::new(bx, iy, 132, 36), "Copy results", ButtonKind::Default, ButtonSize::Md, self.shown.is_some()) {
            self.queue(Act::Copy);
        }
        iy += 36 + 8;
        if ui.button(kit::id_of("share-picture"), Rc::new(ix, iy, 150, 36), "Save picture", ButtonKind::Default, ButtonSize::Md, can_export) {
            self.queue(Act::SharePicture);
        }
        iy += 36;
        if let Some(t) = block.as_deref() {
            iy += 8;
            let bh2 = wrap_h(ui.cv, t, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(ix, iy, inner_w, bh2), t, Font::regular(13), th::WARN);
            iy += bh2;
        }
        iy = paint_panel(self, ui, &panel, ix, iy, inner_w);
        if let Some(p) = path {
            iy += 8;
            let ph2 = wrap_h(ui.cv, &p, Font::medium(13), inner_w);
            ui.text_wrap(Rc::new(ix, iy, inner_w, ph2), &p, Font::medium(13), th::FG);
            iy += ph2 + 8;
            if ui.button(kit::id_of("share-copy-path"), Rc::new(ix, iy, 120, 36), "Copy path", ButtonKind::Default, ButtonSize::Md, true) {
                self.queue(Act::ShareCopyPath);
            }
            if ui.button(kit::id_of("share-open-folder"), Rc::new(ix + 128, iy, 128, 36), "Open folder", ButtonKind::Default, ButtonSize::Md, true) {
                self.queue(Act::ShareOpenFolder);
            }
            iy += 36;
            if is_share {
                let open_kind = if upload_off { ButtonKind::Primary } else { ButtonKind::Default };
                if ui.button(kit::id_of("share-open-upload"), Rc::new(ix + 264, iy - 36, 172, 36), "Open upload page", open_kind, ButtonSize::Md, true) {
                    self.queue(Act::ShareOpenUpload);
                }
                iy += 8;
                let hw = wrap_h(ui.cv, how, Font::regular(12), inner_w);
                ui.text_wrap(Rc::new(ix, iy, inner_w, hw), how, Font::regular(12), th::DIM);
                iy += hw;
            }
        }
        if !msg.is_empty() {
            iy += 8;
            let mm = wrap_h(ui.cv, &msg, Font::regular(13), inner_w);
            let ok = msg.starts_with("Saved") || msg.starts_with("Results copied.") || msg.starts_with("Path copied.");
            let calm = msg == super::SAVE_CANCELLED_TEXT;
            ui.text_wrap(Rc::new(ix, iy, inner_w, mm), &msg, Font::regular(13), if ok { th::OK } else if calm { th::DIM } else { th::WARN });
        }
        ui.pop_modal();
    }

    /// The upload part of the share window, as a list of rows (measured and
    /// painted by the same list, so the height always matches).
    fn upload_panel(&self, off: bool) -> Vec<Row> {
        use crate::upload::End;
        let mut v = Vec::new();
        if off {
            v.push(Row::Gap(8));
            v.push(Row::Text(crate::upload::OPTED_OUT_TEXT.into(), Font::regular(13), th::DIM));
            return v;
        }
        let p = &self.upload_view;
        match self.upload_stage {
            UploadStage::Idle => return v,
            UploadStage::Consent => {
                v.push(Row::Gap(14));
                let names: Vec<String> = self.upload_parts().into_iter().map(|(n, _)| n).collect();
                v.push(Row::Text(crate::upload::consent_title(names.len()), Font::semibold(14), th::FG_TITLE));
                v.push(Row::Gap(4));
                v.push(Row::Text(crate::upload::consent_sent_line(&names), Font::regular(13), th::FG));
                for line in crate::upload::CONSENT_LINES {
                    v.push(Row::Gap(4));
                    v.push(Row::Text(line.into(), Font::regular(13), th::FG));
                }
                v.push(Row::Gap(10));
                v.push(Row::Buttons(vec![("upload-confirm", "Upload", ButtonKind::Primary, Act::UploadConfirm), ("upload-cancel", "Cancel", ButtonKind::Default, Act::UploadCancel)]));
                return v;
            }
            UploadStage::Active => {}
        }
        v.push(Row::Gap(14));
        let running = !p.done;
        if running && p.results.is_empty() {
            match (&p.code, p.approved) {
                (None, _) => {
                    v.push(Row::Text("Starting the online helper and asking medusabench.com for an approval code.".into(), Font::regular(13), th::DIM));
                    v.push(Row::Gap(10));
                    v.push(Row::Buttons(vec![("upload-cancel", "Cancel upload", ButtonKind::Default, Act::UploadCancel)]));
                }
                (Some((code, _)), false) => {
                    v.push(Row::Text("Approve this upload in your browser. Your code:".into(), Font::medium(13), th::FG));
                    v.push(Row::Gap(4));
                    v.push(Row::Text(code.clone(), Font::mono(30), th::FG_TITLE));
                    let left = p.secs_left(Instant::now());
                    v.push(Row::Text(format!("Time left: {}:{:02}", left / 60, left % 60), Font::regular(13), th::DIM));
                    v.push(Row::Gap(10));
                    v.push(Row::Buttons(vec![("upload-approve", "Approve in browser", ButtonKind::Primary, Act::UploadApprove), ("upload-cancel", "Cancel upload", ButtonKind::Default, Act::UploadCancel)]));
                    if let Some(url) = crate::upload::device_url(code) {
                        v.push(Row::Gap(8));
                        v.push(Row::Text(format!("On another device, type this address: {url}"), Font::regular(12), th::DIM));
                    }
                }
                (Some(_), true) => {
                    // No Cancel from here: the helper is sending and saving the delete key.
                    v.push(Row::Text(UPLOADING_TEXT.into(), Font::medium(13), th::FG));
                }
            }
        }
        // 0.1.4: one benchmark is one result: one link (the first part's; the website opens
        // the whole benchmark from it), never one line per part.
        if let Some(r) = p.link() {
            let head = crate::upload::published_head(p);
            // 0.1.5: success colour only when every part is on the site; a benchmark that is only
            // partly there is a warning; while sending it is plain text.
            let tone = match crate::upload::published_tone(p) {
                crate::upload::Tone::Ok => th::OK,
                crate::upload::Tone::Warn => th::WARN,
                crate::upload::Tone::Plain => th::FG,
            };
            v.push(Row::Text(head, Font::medium(13), tone));
            v.push(Row::Gap(2));
            v.push(Row::Text(r.url.clone(), Font::mono(13), th::FG));
            v.push(Row::Gap(8));
            let open = if p.done && p.all_in() { ButtonKind::Primary } else { ButtonKind::Default };
            let b = vec![("upload-open-result", "Open result", open, Act::UploadOpenResult), ("upload-copy-link", "Copy link", ButtonKind::Default, Act::UploadCopyLink)];
            v.push(Row::Buttons(b));
            if running {
                v.push(Row::Gap(8));
                v.push(Row::Text(UPLOADING_TEXT.into(), Font::regular(13), th::DIM));
            }
        }
        if running && p.overdue {
            v.push(Row::Gap(8));
            v.push(Row::Text(OVERDUE_TEXT.into(), Font::regular(13), th::WARN));
        }
        if p.done {
            let end = match &p.end {
                Some(End::Ok) | None => None,
                // 0.1.2: a validity refusal names the part and its reason when the launcher knows it.
                Some(End::Refused(c)) if c == "UPLOAD_NOT_VALID" || c == "UPLOAD_PARTIAL" => Some((self.upload_block().unwrap_or_else(|| crate::upload::refusal_text(c).to_string()), th::WARN)),
                Some(End::Refused(c)) => Some((crate::upload::refusal_line(c, p), th::WARN)),
                Some(End::Broken(t)) if p.approved && p.results.is_empty() => Some((format!("{t} {MAYBE_ON_SITE}"), th::WARN)),
                Some(End::Broken(t)) => Some(((*t).to_string(), th::WARN)),
                Some(End::Cancelled) => Some(("Upload cancelled. The online helper was stopped.".to_string(), th::DIM)),
                Some(End::TimedOut) => Some(("The upload took too long, so the online helper was stopped.".to_string(), th::WARN)),
                Some(End::NotStarted(t)) => Some((t.clone(), th::WARN)),
            };
            let partial = crate::upload::partial(p);
            if let Some((t, c)) = end {
                if !p.results.is_empty() {
                    v.push(Row::Gap(8));
                }
                v.push(Row::Text(t, Font::regular(13), c));
                // 0.1.5: only part of the benchmark is on the site: "Upload the rest" (also after a
                // refusal, where the panel used to offer no way on).
                if !partial && (!matches!(p.end, Some(End::Refused(_))) || p.results.is_empty()) {
                    v.push(Row::Gap(10));
                    v.push(Row::Buttons(vec![("upload-again", "Try again", if p.results.is_empty() { ButtonKind::Primary } else { ButtonKind::Default }, Act::UploadBegin)]));
                }
            }
            if partial {
                v.push(Row::Gap(10));
                v.push(Row::Buttons(vec![("upload-rest", "Upload the rest", ButtonKind::Primary, Act::UploadBegin)]));
                v.push(Row::Gap(4));
                v.push(Row::Text(crate::upload::UPLOAD_REST_NOTE.into(), Font::regular(12), th::DIM));
            }
        }
        if !self.upload_note.is_empty() {
            v.push(Row::Gap(8));
            v.push(Row::Text(self.upload_note.clone(), Font::regular(12), th::WARN));
        }
        v
    }
}

impl App {
    /// 0.1.6: the shown benchmark on medusabench.com: "On medusabench.com" with Open, or
    /// "Incomplete on medusabench.com: k of n parts" (warning) with Upload the rest; then
    /// "Remove from medusabench.com", which asks in this window before anything runs.
    pub(super) fn online_panel(&self) -> Vec<Row> {
        let mut v = Vec::new();
        let o = self.online();
        let stage = self.takedown_stage_shown();
        let blocked = self.takedown_blocked();
        if !o.any() && stage != RemoveStage::Active {
            return v;
        }
        v.push(Row::Gap(10));
        if let Some(line) = o.line() {
            v.push(Row::Text(line, Font::medium(13), if o.complete() { th::OK } else { th::WARN }));
        }
        let actions = |v: &mut Vec<Row>| {
            let mut b: Vec<(&'static str, &'static str, ButtonKind, Act)> = Vec::new();
            if !o.complete() && !self.upload_off() {
                b.push(("online-upload-rest", "Upload the rest", ButtonKind::Primary, Act::OnlineUploadRest));
            }
            b.push(("online-open", "Open", ButtonKind::Default, Act::OnlineOpen));
            // Not offered while an upload is sending or a remove runs.
            if !blocked {
                b.push(("online-remove", "Remove from medusabench.com", ButtonKind::Ghost, Act::RemoveAsk));
            }
            v.push(Row::Gap(8));
            v.push(Row::Buttons(b));
        };
        match stage {
            RemoveStage::Idle => actions(&mut v),
            RemoveStage::Confirm => {
                v.push(Row::Gap(8));
                v.push(Row::Text(crate::online::REMOVE_ASK.into(), Font::medium(13), th::FG));
                v.push(Row::Gap(8));
                let mut b = Vec::new();
                if !blocked {
                    b.push(("remove-confirm", "Remove", ButtonKind::Danger, Act::RemoveConfirm));
                }
                b.push(("remove-keep", "Keep", ButtonKind::Default, Act::RemoveKeep));
                v.push(Row::Buttons(b));
            }
            RemoveStage::Active => {
                v.push(Row::Gap(8));
                match self.takedown_view.outcome(&self.takedown_ids) {
                    None => v.push(Row::Text(crate::online::REMOVING_TEXT.into(), Font::regular(13), th::DIM)),
                    Some((t, warn)) => {
                        v.push(Row::Text(t, Font::regular(13), if warn { th::WARN } else { th::OK }));
                        // The site had no result for the key: the page may still be public.
                        if self.takedown_open_target().is_some() {
                            v.push(Row::Gap(8));
                            v.push(Row::Buttons(vec![("remove-open-page", "Open its page", ButtonKind::Default, Act::RemoveOpenPage)]));
                        }
                        if o.any() {
                            actions(&mut v);
                        }
                    }
                }
            }
        }
        v
    }
}

/// Shown from `APPROVED` until the helper ends (there is no Cancel then).
pub(super) const UPLOADING_TEXT: &str = "Uploading, this takes a few seconds. Closing the window lets it finish.";
/// Approved and past the launcher's bound: the helper is still left to finish.
pub(super) const OVERDUE_TEXT: &str = "This is taking longer than expected. The result may already be on medusabench.com; the upload is left to finish.";
pub(super) const MAYBE_ON_SITE: &str = "The result may already be on medusabench.com.";

/// One row of the upload panel.
pub(super) enum Row {
    Gap(i32),
    Text(String, Font, u32),
    /// (id, label, kind, act) on one 36 px row.
    Buttons(Vec<(&'static str, &'static str, ButtonKind, Act)>),
}

fn panel_height(ui: &Ui, rows: &[Row], w: i32) -> i32 {
    rows.iter()
        .map(|r| match r {
            Row::Gap(g) => *g,
            Row::Text(t, f, _) => wrap_h(ui.cv, t, *f, w),
            Row::Buttons(_) => 36,
        })
        .sum()
}

fn paint_panel(app: &App, ui: &mut Ui, rows: &[Row], x: i32, mut y: i32, w: i32) -> i32 {
    for r in rows {
        match r {
            Row::Gap(g) => y += *g,
            Row::Text(t, f, c) => {
                let h = wrap_h(ui.cv, t, *f, w);
                ui.text_wrap(Rc::new(x, y, w, h), t, *f, *c);
                y += h;
            }
            Row::Buttons(bs) => {
                let mut bx = x;
                for (id, label, kind, act) in bs {
                    let bw = (ui.measure(label, Font::medium(14)).0.ceil() as i32 + 36).max(110);
                    if ui.button(kit::id_of(id), Rc::new(bx, y, bw, 36), label, *kind, ButtonSize::Md, true) {
                        app.queue(*act);
                    }
                    bx += bw + 8;
                }
                y += 36;
            }
        }
    }
    y
}

/// Notes shown as single lines on the summary; the rest are counted.
const NOTE_LINES_MAX: usize = 3;

/// small item 4: the measured scenes of a run in exact words: "5 scored scenes and 1 check
/// scene" (scenes outside the score are named only when there are any).
pub(super) fn scene_counts(scored: usize, checks: usize, stress: usize) -> String {
    let n = |k: usize, what: &str| format!("{k} {what} scene{}", if k == 1 { "" } else { "s" });
    let mut parts = vec![n(scored, "scored")];
    if checks > 0 {
        parts.push(n(checks, "check"));
    }
    if stress > 0 {
        parts.push(n(stress, "stress"));
    }
    match parts.len() {
        1 => parts.remove(0),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("{} and {last}", parts.join(", "))
        }
    }
}

pub(super) fn part_tab_label(pack_id: &str, fallback: &str) -> String {
    match pack_id {
        "v02" => "Flights".into(),
        "v02-drive" => "Driving".into(),
        "v02-drive-fast" => "Fast drive".into(),
        "v02-combat" | "v02-fx-close" => "Explosions".into(),
        _ if !fallback.is_empty() => fallback.to_string(),
        _ => "Part".into(),
    }
}

/// Label for a declared part that has no measured result (pack id only).
fn missing_part_label(pack_id: &str) -> String {
    match part_tab_label(pack_id, "") {
        s if s == "Part" => pack_id.to_string(),
        s => s,
    }
}

#[cfg(test)]
mod scene_count_tests {
    use super::scene_counts;

    #[test]
    fn valid_banner_counts_scored_and_check_scenes_exactly() {
        assert_eq!(scene_counts(5, 1, 0), "5 scored scenes and 1 check scene");
        assert_eq!(scene_counts(1, 0, 0), "1 scored scene");
        assert_eq!(scene_counts(4, 2, 1), "4 scored scenes, 2 check scenes and 1 stress scene");
        assert_eq!(scene_counts(0, 1, 0), "0 scored scenes and 1 check scene");
    }
}
