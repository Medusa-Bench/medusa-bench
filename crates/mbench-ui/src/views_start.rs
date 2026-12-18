// SPDX-License-Identifier: GPL-3.0-or-later
//! Benchmark destination (P2a): the Start screen (test cards, setup, options,
//! notices) and the Running view (stage, progress, scene list, stop action).

use super::components::*;
use super::*;
use crate::args::Pack;
use crate::gfx::Font;
use crate::kit::{self, BadgeKind, ButtonKind, ButtonSize, FieldKind, Ui};
use crate::profile::{self, Console};
use crate::shell::{Layout, CONTENT_PAD_BOTTOM, CONTENT_PAD_TOP};
use crate::theme as th;
use crate::theme::Rc;

const TEST_IMG_H: i32 = 108;

struct RunSceneRow {
    name: String,
    status: &'static str,
    kind: BadgeKind,
    right: String,
}

impl App {
    // ------------------------------------------------------------- test cards

    fn card_indices(&self) -> Vec<usize> {
        (0..CARD_COUNT).filter(|i| self.offered.contains(&card_pack(*i))).collect()
    }

    pub(super) fn card_info(&self, pack: Pack) -> (String, String, &'static str) {
        match pack {
            Pack::V02 => {
                let effects = if self.fx { "Flights, driving and close explosions." } else { "Flights and driving." };
                if self.quick {
                    (
                        "Standard benchmark".into(),
                        format!("{effects} Shortened scenes in one game launch. The score you can share and compare."),
                        "Standard: about 10 minutes",
                    )
                } else {
                    (
                        "Extended benchmark".into(),
                        format!("{effects} The long run with all flights and drives. The score you can share and compare."),
                        "Extended: about 16 to 20 minutes",
                    )
                }
            }
            Pack::V02Fx => ("Explosions only".into(), "Close explosions, gunfire and burning cars in one scene. Opt-in, and some builds crash in it.".into(), "A few minutes"),
            _ => (pack.label().into(), pack.plain().into(), ""),
        }
    }

    fn cards_metrics(&self, ui: &Ui, sw: i32) -> (Vec<usize>, i32, i32, i32) {
        let idxs = self.card_indices();
        let n = idxs.len().max(1) as i32;
        let cols = if n == 1 { 1 } else if sw >= 820 { n.min(4) } else { 2 };
        let gap = 12;
        let card_w = ((sw - (cols - 1) * gap) / cols).max(120);
        let mut desc_h = 0;
        for i in &idxs {
            let pack = card_pack(*i);
            let (_, desc, _) = self.card_info(pack);
            desc_h = desc_h.max(wrap_h(ui.cv, &desc, Font::regular(13), (card_w - 24).max(40)));
        }
        let card_h = TEST_IMG_H + 70 + desc_h;
        (idxs, cols, card_w, card_h)
    }

    // ----------------------------------------------------------- start layout

    fn setup_card_metrics(&self, ui: &Ui, inner_w: i32) -> (i32, i32) {
        let hint = self.setup_mode_hint();
        let hint_h = wrap_h(ui.cv, &hint, Font::regular(12), inner_w);
        let inner_h = 36 + 12 + 18 + 20 + 36 + 10 + hint_h;
        (hint_h, inner_h + 2 * th::S5)
    }

    fn setup_mode_hint(&self) -> String {
        let sel = self.setup;
        if sel.my_settings {
            return "Your own in-game settings are read (never changed) and recorded. The result is personal: not comparable.".into();
        }
        let mut s = String::new();
        if !profile::MBENCH_HAS_PROFILE {
            s.push_str("This build does not pass the setup to the benchmark yet: it runs with the test copy's current setup. ");
        }
        if sel.profile.console == Console::SeriesS {
            s.push_str("Series S has no 4K setup. ");
        } else {
            s.push_str("1440p (2K) is the usual choice. ");
        }
        s.push_str("The upscaler is the game's own. The fixed preset is applied to the benchmark copy only during a run.");
        // e5: warn (with the largest fitting preset or My settings as the way
        // out) when the chosen preset is larger than the monitor.
        if let Some(w) = sel.display_warning(self.monitor_px) {
            s.push(' ');
            s.push_str(&w);
        }
        s
    }

    /// Standard/Extended only applies to the v0.2 benchmark card; Explosions
    /// only has one fixed length and ignores `quick`.
    fn run_length_applies(&self) -> bool {
        self.selected_pack() == Some(Pack::V02)
    }

    fn run_length_hint(&self) -> &'static str {
        if !self.run_length_applies() {
            "This test has one fixed length. Standard and Extended only apply to the full benchmark."
        } else if self.quick {
            "Standard: the shortened benchmark (one drive, shorter scenes) in one game launch, with a check that the game renders first. About 10 minutes. Its score compares with other Standard runs."
        } else {
            "Extended: the long benchmark with every flight and both drives. About 16 to 20 minutes. Its score compares with other Extended runs."
        }
    }

    fn run_length_h(&self, ui: &Ui, inner_w: i32) -> i32 {
        let hint_h = wrap_h(ui.cv, self.run_length_hint(), Font::regular(12), inner_w);
        if self.run_length_applies() {
            36 + 8 + hint_h
        } else {
            hint_h
        }
    }

    fn toggles(&self) -> Vec<(&'static str, String, bool, Act, &'static str, bool)> {
        let mut toggles = vec![
            ("opt-pm", "Record frame times".into(), self.pm, Act::TogglePm, "Records every frame with PresentMon. Without it there are no 1 % lows or stutter counts.", true),
            ("opt-hud", format!("HUD over the game: {}", self.hud.label()), self.hud.on(), Act::CycleHud, "Click to change: Off, Strip, Advanced, Full. Live fps, 1% low, frame times, GPU, CPU and memory in a click-through panel. It never draws inside the game and is left out of scene stills.", true),
            ("opt-warm", if self.warm_done { "Warmed up".into() } else { "Warm up shaders first (runs the first part once, not scored)".into() }, self.warm && !self.warm_done, Act::ToggleWarm, "Plays the benchmark's first part once, unmeasured, so the game builds its shaders. That run is not scored and has no result; the benchmark follows.", !self.warm_done),
        ];
        // Explosions only has a fixed length; the Include Explosions toggle belongs to the v0.2 benchmark card.
        if self.selected_pack() != Some(Pack::V02Fx) {
            toggles.push(("opt-fx", "Include Explosions".into(), self.fx, Act::ToggleFx, "Adds the close-explosion part to the benchmark. Untick to skip it; some builds crash in it.", true));
        }
        toggles
    }

    fn toggle_layout(&self, ui: &Ui, inner_w: i32) -> (Vec<i32>, Vec<(i32, i32)>, i32) {
        let widths: Vec<i32> = self.toggles().iter().map(|(_, label, _, _, _, _)| 28 + ui.measure(label, Font::regular(14)).0.ceil() as i32 + 18).collect();
        let (pos, h) = flow(&widths, inner_w, 8, 8, 30);
        (widths, pos, h)
    }

    fn running_on_chip(&self) -> String {
        match self.runtime_pick.current() {
            None => "benchmark copy".into(),
            Some(rt) => match self.runtime_role(rt) {
                crate::runtime_pick::Role::Blocked(_) if crate::runtime_pick::detect_only(rt) => "Detect only".into(),
                crate::runtime_pick::Role::Blocked(_) if rt.launch == "run" || self.rt_source(rt) == Source::Runner => format!("{} not launchable", rt.display),
                crate::runtime_pick::Role::Blocked(_) => "benchmark copy".into(),
                crate::runtime_pick::Role::BenchCopy | crate::runtime_pick::Role::Runner => {
                    let v = rt.version.as_deref().filter(|v| !v.is_empty());
                    match v {
                        Some(v) => format!("{} {}", rt.display, v),
                        None => rt.display.clone(),
                    }
                }
            },
        }
    }

    fn start_disabled_reason(&self) -> Option<String> {
        if self.running() {
            return Some("A run is already going.".into());
        }
        if let Some(m) = self.start_block_reason() {
            return Some(m);
        }
        if self.pre_busy {
            return Some("Checking the PC before the run...".into());
        }
        if self.recovering {
            return Some(RECOVERY_RUNNING.to_string());
        }
        if let Some(m) = self.setup_helper_block() {
            return Some(m);
        }
        if self._mutex.is_none() {
            return Some("Another launcher is already open.".into());
        }
        if self.selected_pack().is_none() {
            return Some("That test is not available in this build.".into());
        }
        None
    }

    fn start_enabled(&self) -> bool {
        self.start_disabled_reason().is_none()
    }

    fn start_actions_layout(&self, _ui: &Ui, sw: i32) -> (Vec<i32>, Vec<(i32, i32)>, i32) {
        let widths = vec![200, 176, 214];
        let (pos, h) = flow(&widths, sw, 10, 8, 44);
        (widths, pos, h)
    }

    /// R31: the pre-run save warning (unknown / still in the tutorial) as a
    /// card, or nothing when the save is past the tutorial.
    fn save_warning_h(&self, ui: &Ui, sw: i32) -> i32 {
        let Some(body) = precheck::save_warning(self.save_state) else { return 0 };
        let inner = sw - 32;
        let bh = wrap_h(ui.cv, &body, Font::regular(13), inner);
        16 + 26 + 4 + bh + 16
    }

    /// R31: height of the save notice block (warning card, or the quiet
    /// post-tutorial completion line) including its bottom gap.
    fn save_notice_h(&self, ui: &Ui, sw: i32) -> i32 {
        if precheck::save_warning(self.save_state).is_some() {
            self.save_warning_h(ui, sw) + 12
        } else {
            let body = precheck::save_line(self.save_state);
            wrap_h(ui.cv, &body, Font::regular(12), sw) + 8
        }
    }

    fn warn_card_h(&self, ui: &Ui, sw: i32) -> i32 {
        if self.pre_warn.is_empty() || self.running() {
            return 0;
        }
        let body = self.pre_warn.join(" ");
        let inner = sw - 32;
        let bh = wrap_h(ui.cv, &body, Font::regular(13), inner);
        16 + 26 + 4 + bh + 10 + 36 + 16
    }

    /// P1-6: height of the up-front frame-capture permission card (0 when not
    /// needed or a run is going).
    fn pm_perm_card_h(&self, ui: &Ui, sw: i32) -> i32 {
        if !self.pm_needs_permission() || self.running() {
            return 0;
        }
        let inner = sw - 32;
        let bh = wrap_h(ui.cv, PM_PERM_BODY, Font::regular(13), inner);
        16 + 26 + 4 + bh + 10 + 36 + 16
    }

    /// True when the catalogue error card is painted. A pre-run refusal message
    /// (pre_block) takes priority over a stale error from an earlier run.
    fn error_visible(&self) -> bool {
        // S-TESTER-UI: the consent card replaces the catalogue card of its own codes.
        let consent_shown = self.consent_visible() && self.error.as_deref().is_some_and(crate::consent::opens_card);
        self.error.is_some() && !consent_shown && !(self.pre_block && !self.message.is_empty() && !self.running())
    }

    /// True when the plain message/notice card is painted.
    fn msg_visible(&self) -> bool {
        !self.running() && self.pre_warn.is_empty() && !self.message.is_empty() && (self.error.is_none() || self.pre_block)
    }

    fn error_card_h(&self, ui: &Ui, sw: i32) -> i32 {
        if !self.error_visible() {
            return 0;
        }
        let Some(code) = &self.error else { return 0 };
        let en = self.card_entry(code);
        let inner = sw - 32;
        let wh = wrap_h(ui.cv, en.what, Font::regular(13), inner);
        let fix = if errors::has_fix(&en) { format!("What to do: {}", en.fix) } else { String::new() };
        let fh = if fix.is_empty() { 0 } else { wrap_h(ui.cv, &fix, Font::regular(13), inner) };
        let mut h = 16 + 28 + 4 + wh + 8 + fh;
        if let Some(t) = &self.tool_tail {
            if is_tool_error_code(code) {
                let line = format!("Last tool output: {t}");
                h += 8 + wrap_h(ui.cv, &line, Font::regular(12), inner);
            }
        }
        if en.recover {
            h += 10 + 42;
        }
        if self.card_offers_first_start(code) {
            h += 10 + 42;
        }
        if errors::offers_import_save(code) && self.sst.benchmark_copy.status == CopyStatus::Ready {
            h += 10 + 42;
        }
        if matches!(code.as_str(), "PRESENTMON_UNAVAILABLE" | "NEEDS_PERMISSION") && self.pm {
            h += 10 + 42;
        }
        h + 16
    }

    /// d5: the precheck refusal card offers one extra action beside Check
    /// again: "Run anyway" for a cargo build, Recover for an orphaned mbench.
    fn pre_block_action(&self) -> Option<(precheck::Refusal, &'static str, &'static str, Act)> {
        if !self.pre_block || self.recovering {
            return None;
        }
        match self.pre_blocker.as_ref().map(|b| b.refusal) {
            Some(precheck::Refusal::CargoRunning) => Some((precheck::Refusal::CargoRunning, "start-cargo-anyway", "Run anyway", Act::CargoAnyway)),
            Some(precheck::Refusal::MbenchRunning) => Some((precheck::Refusal::MbenchRunning, "start-block-recover", "Recover after an interrupted run", Act::Recover)),
            // A11: the one-click reinstall (the same install step as the first setup).
            Some(r @ (precheck::Refusal::ToolsOutOfDate | precheck::Refusal::ToolsChanged)) => Some((r, "start-block-reinstall", "Reinstall the tools", Act::SetupStep(2))),
            _ => None,
        }
    }

    fn msg_card_h(&self, ui: &Ui, sw: i32) -> i32 {
        if !self.msg_visible() {
            return 0;
        }
        let inner = sw - 32;
        let mh = wrap_h(ui.cv, &self.message, Font::regular(13), inner);
        let check = self.pre_block && !self.pre_busy && !self.recovering;
        16 + mh + if check { 8 + 30 } else { 0 } + 16
    }

    fn start_total(&self, ui: &Ui, sw: i32) -> i32 {
        let page_h = self.start_page_head_h(ui, sw);
        let (_, _, _, card_h) = self.cards_metrics(ui, sw);
        let (_, setup_h) = self.setup_card_metrics(ui, sw - 2 * th::S5);
        let run_h = self.run_length_h(ui, sw);
        let (_, _, opt_h) = self.toggle_layout(ui, sw);
        let (_, _, act_h) = self.start_actions_layout(ui, sw);
        let reason_h = self.start_disabled_reason().map_or(0, |t| 6 + wrap_h(ui.cv, &t, Font::regular(12), sw));
        let cfg_h = self.config_card_h(ui, sw);
        let cfg_extra = if cfg_h > 0 { cfg_h + 10 } else { 0 };
        let perm_h = self.pm_perm_card_h(ui, sw);
        let perm_extra = if perm_h > 0 { perm_h + 12 } else { 0 };
        let notices = self.save_notice_h(ui, sw) + perm_extra + self.warn_card_h(ui, sw) + self.error_card_h(ui, sw) + self.msg_card_h(ui, sw) + self.consent_card_h(ui, sw) + 12;
        let bottom_pad = CONTENT_PAD_BOTTOM;
        let top_pad = CONTENT_PAD_TOP;
        top_pad + page_h + 10 + self.update_notice_h() + cfg_extra + 20 + 6 + card_h + 14 + 20 + 6 + setup_h + 12 + 20 + 6 + run_h + 12 + opt_h + 14 + act_h + reason_h + 12 + notices + bottom_pad + 8
    }

    /// The update notice line ("Update available: ...") when the startup check found one.
    pub(super) fn update_notice_text(&self) -> Option<String> {
        let a = self.update_answer.as_ref().filter(|a| a.ok && a.available)?;
        Some(format!("Update available: {} (this build is {}).", a.latest, a.current))
    }

    /// Height of the update notice row plus its gap (0 when there is no update).
    fn update_notice_h(&self) -> i32 {
        if self.update_notice_text().is_some() { 40 + 10 } else { 0 }
    }

    fn start_page_head_h(&self, ui: &Ui, sw: i32) -> i32 {
        let (_, _, block_w) = self.runs_on_parts(ui);
        let tw = (sw - block_w - 20).max(200);
        let lead = "A fixed set of scenes that measures real game frames.";
        (line_h(26) + 2 + wrap_h(ui.cv, lead, Font::regular(14), tw)).max(36)
    }

    fn runs_on_parts(&self, ui: &Ui) -> (i32, i32, i32) {
        let lw = ui.measure("Runs on:", Font::regular(13)).0.ceil() as i32;
        let chip = self.running_on_chip();
        let cw = badge_w(ui, &chip).min(220);
        (lw, cw, lw + 8 + cw + 8 + 72)
    }

    pub(super) fn view_start(&self, ui: &mut Ui, l: &Layout) {
        let cw = l.content_w();
        let total = self.start_total(ui, cw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = c.y;

            // Page head with the "Runs on" summary and Change.
            let (lw, chip_w, block_w) = self.runs_on_parts(ui);
            let title_w = (cw - block_w - 20).max(200);
            ui.text_left(Rc::new(c.x, y, title_w, line_h(26)), "Start a benchmark", Font::semibold(26), th::FG_TITLE);
            let lead = "A fixed set of scenes that measures real game frames.";
            let lh = wrap_h(ui.cv, lead, Font::regular(14), title_w);
            ui.text_wrap(Rc::new(c.x, y + line_h(26) + 2, title_w, lh), lead, Font::regular(14), th::DIM);
            let bx = c.right() - block_w;
            let by = y + 4;
            ui.text_left(Rc::new(bx, by, lw + 2, 30), "Runs on:", Font::regular(13), th::DIM);
            let chip = self.running_on_chip();
            ui.badge(Rc::new(bx + lw + 8, by + 4, chip_w, 22), &chip, BadgeKind::Neutral);
            if ui.button(kit::id_of("runwith-change"), Rc::new(bx + lw + 8 + chip_w + 8, by, 72, 30), "Change", ButtonKind::Ghost, ButtonSize::Sm, true) {
                self.queue(Act::Nav(Dest::Setup));
            }
            y += self.start_page_head_h(ui, cw) + 10;
            // A calm one-line update notice; the button opens the Data card (System > This PC).
            if let Some(t) = self.update_notice_text() {
                let r = Rc::new(c.x, y, cw, 40);
                card_box(ui, r, th::SURFACE, th::LINE);
                ui.text_left(Rc::new(c.x + 14, y, (cw - 14 - 130 - 14).max(80), 40), &t, Font::regular(13), th::FG);
                if ui.button(kit::id_of("start-update"), Rc::new(r.right() - 10 - 120, y + 5, 120, 30), "See update", ButtonKind::Ghost, ButtonSize::Sm, true) {
                    self.queue(Act::OpenUpdate);
                }
                y += self.update_notice_h();
            }
            if self.sst.config_error.is_some() {
                let ch = self.config_card_h(ui, cw);
                self.paint_config_card(ui, c.x, y, cw, "start-config-open");
                y += ch + 10;
            }

            // 1. Choose a test.
            label_box(ui, c.x, y, cw, 20, "1. Choose a test", th::FAINT);
            y += 20 + 6;
            let (idxs, cols, card_w, card_h) = self.cards_metrics(ui, cw);
            let gap = 12;
            for (n, i) in idxs.iter().enumerate() {
                let row = (n as i32) / cols;
                let col = (n as i32) % cols;
                let r = Rc::new(c.x + col * (card_w + gap), y + row * (card_h + gap), card_w, card_h);
                let pack = card_pack(*i);
                let sel = self.card == *i;
                let hot = ui.pointer_in(r);
                ui.cv.fill_round_rect(r, th::R_CARD as f32, th::SURFACE);
                let img_r = Rc::new(r.x + 1, r.y + 1, r.w - 2, TEST_IMG_H);
                if let Some(art) = thumb::pack_art(pack) {
                    draw_art_cover(ui, art, img_r);
                }
                ui.cv.fill_rect(Rc::new(r.x + 1, r.y + TEST_IMG_H, r.w - 2, 1), th::LINE);
                if sel {
                    ui.cv.stroke_round_rect(r, th::R_CARD as f32, th::ACCENT, 2.0);
                } else {
                    ui.cv.stroke_round_rect(r, th::R_CARD as f32, if hot { th::LINE_STRONG } else { th::LINE }, 1.0);
                }
                let (title, desc, meta) = self.card_info(pack);
                let bx = r.x + 12;
                let bw = r.w - 24;
                let ty = r.y + TEST_IMG_H + 10;
                let mut title_w = bw;
                if sel {
                    let cw2 = badge_w(ui, "Selected");
                    ui.badge(Rc::new(r.x + r.w - 10 - cw2, ty, cw2, 20), "Selected", BadgeKind::Accent);
                    title_w = (bw - cw2 - 6).max(40);
                } else if pack == Pack::V02 && self.quick {
                    let cw2 = badge_w(ui, "Default");
                    ui.badge(Rc::new(r.x + r.w - 10 - cw2, ty, cw2, 20), "Default", BadgeKind::Neutral);
                    title_w = (bw - cw2 - 6).max(40);
                }
                ui.text_left(Rc::new(bx, ty, title_w, 24), &title, Font::semibold(14), th::FG_TITLE);
                let dy = ty + 24 + 2;
                let dh = wrap_h(ui.cv, &desc, Font::regular(13), bw);
                ui.text_wrap(Rc::new(bx, dy, bw, dh), &desc, Font::regular(13), th::DIM);
                let my = dy + dh + 4;
                ui.text_left(Rc::new(bx, my, bw, 18), meta, Font::regular(12), th::FAINT);
                let id = kit::id_of(&format!("test-card-{i}"));
                ui.add_hit(id, r, true, true);
                if ui.was_clicked(id) {
                    self.queue(Act::Card(*i));
                }
            }
            let rows = if idxs.is_empty() { 1 } else { (idxs.len() as i32 + cols - 1) / cols };
            y += rows * card_h + (rows - 1) * gap + 14;

            // 2. Setup.
            label_box(ui, c.x, y, cw, 20, "2. Setup", th::FAINT);
            y += 20 + 6;
            let (hint_h, setup_h) = self.setup_card_metrics(ui, cw - 2 * th::S5);
            ui.card(Rc::new(c.x, y, cw, setup_h), "", |ui, inner| {
                let sel = self.setup;
                let seg_ids = ["Fixed preset (comparable)", "My settings (personal)"];
                let seg_w = inner.w.min(520);
                if let Some(i) = ui.segmented(kit::id_of("setup-mode"), Rc::new(inner.x, inner.y, seg_w, 36), &seg_ids, usize::from(sel.my_settings), true) {
                    self.queue(Act::Mode(i == 1));
                }
                let fy = inner.y + 36 + 12;
                let fw = ((inner.w - 2 * 12) / 3).min(220);
                for (li, name) in ["Console", "Resolution", "Upscaler"].into_iter().enumerate() {
                    let col_x = inner.x + li as i32 * (fw + 12);
                    label_box(ui, col_x, fy, fw, 18, name, th::FAINT);
                    let fr = Rc::new(col_x, fy + 20, fw, 36);
                    match li {
                        0 => {
                            let opts: Vec<&str> = profile::CONSOLES.iter().map(|c| c.label()).collect();
                            let cur = profile::CONSOLES.iter().position(|c| *c == sel.profile.console).unwrap_or(0);
                            if let Some(i) = ui.dropdown(kit::id_of("setup-console"), fr, sel.profile.console.label(), &opts, cur, true) {
                                self.queue(Act::Console(i));
                            }
                        }
                        1 => {
                            let en = !sel.my_settings && profile::MBENCH_HAS_PROFILE;
                            let val = if profile::MBENCH_HAS_PROFILE { sel.profile.res.label() } else { "Not passed" };
                            if en {
                                let valid: Vec<(usize, &profile::Res)> = profile::RESOLUTIONS.iter().enumerate().filter(|(_, r)| profile::Profile::new(sel.profile.console, **r).is_some()).collect();
                                let opts: Vec<&str> = valid.iter().map(|(_, r)| r.label()).collect();
                                let cur = valid.iter().position(|(_, r)| **r == sel.profile.res).unwrap_or(0);
                                if let Some(i) = ui.dropdown(kit::id_of("setup-resolution"), fr, val, &opts, cur, true) {
                                    if let Some(&(res_idx, _)) = valid.get(i) {
                                        self.queue(Act::Resolution(res_idx));
                                    }
                                }
                            } else {
                                ui.field(kit::id_of("setup-resolution"), fr, val, FieldKind::Select, false);
                            }
                        }
                        _ => {
                            let en = !sel.my_settings && profile::MBENCH_HAS_UPSCALER;
                            let val = if profile::MBENCH_HAS_UPSCALER { sel.upscaler.label() } else { "Not passed" };
                            if en {
                                let opts: Vec<&str> = profile::UPSCALERS.iter().map(|u| u.label()).collect();
                                let cur = profile::UPSCALERS.iter().position(|u| *u == sel.upscaler).unwrap_or(2);
                                if let Some(i) = ui.dropdown(kit::id_of("setup-upscaler"), fr, val, &opts, cur, true) {
                                    self.queue(Act::Up(i));
                                }
                            } else {
                                ui.field(kit::id_of("setup-upscaler"), fr, val, FieldKind::Select, false);
                            }
                        }
                    }
                }
                let hy = fy + 20 + 36 + 10;
                let hint = self.setup_mode_hint();
                let monitor_warn = !sel.my_settings && sel.display_warning(self.monitor_px).is_some();
                let color = if sel.my_settings || !profile::MBENCH_HAS_PROFILE || monitor_warn { th::WARN } else { th::DIM };
                let hh = wrap_h(ui.cv, &hint, Font::regular(12), inner.w);
                ui.text_wrap(Rc::new(inner.x, hy, inner.w, hh), &hint, Font::regular(12), color);
                let _ = hint_h;
            });
            y += setup_h + 12;

            // 3. Options: run length choice, then the toggles.
            label_box(ui, c.x, y, cw, 20, "3. Options", th::FAINT);
            y += 20 + 6;
            let run_h = self.run_length_h(ui, cw);
            let len_hint = self.run_length_hint();
            let len_hh = wrap_h(ui.cv, len_hint, Font::regular(12), cw);
            if self.run_length_applies() {
                let seg_w = cw.min(360);
                let sel_len = usize::from(!self.quick);
                if let Some(i) = ui.segmented(kit::id_of("run-length"), Rc::new(c.x, y, seg_w, 36), &["Standard", "Extended"], sel_len, true) {
                    self.queue(Act::RunLength(i == 0));
                }
                ui.text_wrap(Rc::new(c.x, y + 36 + 8, cw, len_hh), len_hint, Font::regular(12), th::DIM);
            } else {
                ui.text_wrap(Rc::new(c.x, y, cw, len_hh), len_hint, Font::regular(12), th::DIM);
            }
            y += run_h + 12;

            let (widths, pos, opt_h) = self.toggle_layout(ui, cw);
            let toggles = self.toggles();
            for (k, (idn, label, on, act, tip, en)) in toggles.into_iter().enumerate() {
                let (ox, oy) = pos[k];
                let r = Rc::new(c.x + ox, y + oy, widths[k], 30);
                if ui.toggle(kit::id_of(idn), r, &label, on, en) {
                    self.queue(act);
                }
                ui.tip(r, tip);
            }
            y += opt_h + 14;

            // Actions.
            let (aw, apos, act_h) = self.start_actions_layout(ui, cw);
            let _ = act_h;
            let start_en = self.start_enabled();
            if ui.button(kit::id_of("start-run"), Rc::new(c.x + apos[0].0, y + apos[0].1, aw[0], 44), "Start benchmark", ButtonKind::Primary, ButtonSize::Lg, start_en) {
                self.queue(Act::Run);
            }
            if ui.button(kit::id_of("start-open-folder"), Rc::new(c.x + apos[1].0, y + apos[1].1 + 4, aw[1], 36), "Open results folder", ButtonKind::Default, ButtonSize::Md, true) {
                self.queue(Act::Open);
            }
            let rec_label = if self.recovering { "Recovering..." } else { "Recover an interrupted run" };
            if ui.button(kit::id_of("start-recover"), Rc::new(c.x + apos[2].0, y + apos[2].1 + 4, aw[2], 36), rec_label, ButtonKind::Ghost, ButtonSize::Md, !self.recovering && !self.running() && self._mutex.is_some()) {
                self.queue(Act::Recover);
            }
            let mut ay = y + act_h;
            if let Some(reason) = self.start_disabled_reason() {
                ay += 6;
                let rh = wrap_h(ui.cv, &reason, Font::regular(12), cw);
                ui.text_wrap(Rc::new(c.x, ay, cw, rh), &reason, Font::regular(12), th::DIM);
                ay += rh;
            }
            y = ay + 12;

            // Notices.
            self.paint_start_notices(ui, c.x, y, cw);
        });
    }

    /// R31: the visible save banner (bucket + shared tutorial message) or the
    /// quiet completion line when the save is post-tutorial.
    fn paint_save_notice(&self, ui: &mut Ui, x: i32, y: i32, w: i32) -> i32 {
        if let Some(body) = precheck::save_warning(self.save_state) {
            let h = self.save_warning_h(ui, w);
            card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::WARN);
            let ix = x + 16;
            let iw = w - 32;
            let mut iy = y + 16;
            ui.text_left(Rc::new(ix, iy, iw, 26), "Save check", Font::semibold(15), th::WARN);
            iy += 26 + 4;
            let bh = wrap_h(ui.cv, &body, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, bh), &body, Font::regular(13), th::FG);
            y + h + 12
        } else {
            let body = precheck::save_line(self.save_state);
            let bh = wrap_h(ui.cv, &body, Font::regular(12), w);
            ui.text_wrap(Rc::new(x, y, w, bh), &body, Font::regular(12), th::FAINT);
            y + bh + 8
        }
    }

    fn paint_start_notices(&self, ui: &mut Ui, x: i32, y: i32, w: i32) -> i32 {
        let y = self.paint_save_notice(ui, x, y, w);
        let mut y = self.paint_consent_card(ui, x, y, w);
        if self.pm_needs_permission() && !self.running() {
            let h = self.pm_perm_card_h(ui, w);
            card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::WARN);
            let ix = x + 16;
            let iw = w - 32;
            let mut iy = y + 16;
            ui.text_left(Rc::new(ix, iy, iw, 26), PM_PERM_TITLE, Font::semibold(15), th::WARN);
            iy += 26 + 4;
            let bh = wrap_h(ui.cv, PM_PERM_BODY, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, bh), PM_PERM_BODY, Font::regular(13), th::FG);
            iy += bh + 10;
            if ui.button(kit::id_of("start-pm-perm-off"), Rc::new(ix, iy, 226, 36), "Turn off Record frame times", ButtonKind::Primary, ButtonSize::Md, true) {
                self.queue(Act::PmPermOff);
            }
            if ui.button(kit::id_of("start-pm-perm-start"), Rc::new(ix + 234, iy, 206, 36), "Start without frame times", ButtonKind::Default, ButtonSize::Md, self._mutex.is_some() && !self.pre_busy) {
                self.queue(Act::StartWithoutPm);
            }
            y += h + 12;
        }
        if !self.pre_warn.is_empty() && !self.running() {
            let h = self.warn_card_h(ui, w);
            card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::WARN);
            let ix = x + 16;
            let iw = w - 32;
            let mut iy = y + 16;
            ui.text_left(Rc::new(ix, iy, iw, 26), "Before you start", Font::semibold(15), th::WARN);
            iy += 26 + 4;
            let body = self.pre_warn.join(" ");
            let bh = wrap_h(ui.cv, &body, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, bh), &body, Font::regular(13), th::FG);
            iy += bh + 10;
            if ui.button(kit::id_of("start-anyway"), Rc::new(ix, iy, 136, 36), "Start anyway", ButtonKind::Primary, ButtonSize::Md, true) {
                self.queue(Act::RunAnyway);
            }
            if ui.button(kit::id_of("start-not-now"), Rc::new(ix + 144, iy, 110, 36), "Not now", ButtonKind::Default, ButtonSize::Md, true) {
                self.queue(Act::CancelPre);
            }
            y += h + 12;
        } else if self.msg_visible() {
            let h = self.msg_card_h(ui, w);
            card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
            let ix = x + 16;
            let iw = w - 32;
            let mut iy = y + 16;
            let ok = self.message.starts_with("Recovery finished") || self.message.starts_with("Run finished") || self.message.starts_with("Tools reinstalled");
            let mh = wrap_h(ui.cv, &self.message, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, mh), &self.message, Font::regular(13), if ok { th::OK } else { th::WARN });
            iy += mh;
            if self.pre_block && !self.pre_busy && !self.recovering {
                iy += 8;
                if ui.button(kit::id_of("start-check-again"), Rc::new(ix, iy, 120, 30), "Check again", ButtonKind::Default, ButtonSize::Sm, true) {
                    self.queue(Act::CheckAgain);
                }
                if let Some((_, id, label, act)) = self.pre_block_action() {
                    let w_b = match act {
                        Act::Recover => 282,
                        Act::SetupStep(_) => 180,
                        _ => 132,
                    };
                    let free = !self.running() && !(matches!(act, Act::SetupStep(_)) && self.setup_busy.is_some());
                    if ui.button(kit::id_of(id), Rc::new(ix + 128, iy, w_b, 30), label, ButtonKind::Default, ButtonSize::Sm, free) {
                        self.queue(act);
                    }
                }
            }
            y += h + 12;
        } else if self.error_visible() {
            let code = self.error.as_deref().unwrap_or_default();
            let en = self.card_entry(code);
            let h = self.error_card_h(ui, w);
            card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::BAD);
            let ix = x + 16;
            let iw = w - 32;
            let mut iy = y + 16;
            ui.text_left(Rc::new(ix, iy, iw - 130, 28), en.title, Font::semibold(15), th::BAD);
            ui.text_right(Rc::new(x + w - 16 - 130, iy, 130, 28), &format!("Code: {code}"), Font::regular(12), th::DIM);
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
                    let thh = wrap_h(ui.cv, &line, Font::regular(12), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, thh), &line, Font::regular(12), th::DIM);
                    iy += thh;
                }
            }
            if en.recover {
                iy += 10;
                let rec_label = if self.recovering { "Recovering..." } else { "Recover after an interrupted run" };
                if ui.button(kit::id_of("notice-recover"), Rc::new(ix, iy, 282, 42), rec_label, ButtonKind::Primary, ButtonSize::Md, !self.recovering && !self.running() && self._mutex.is_some()) {
                    self.queue(Act::Recover);
                }
            }
            if self.card_offers_first_start(code) {
                iy += 10;
                let mut bx = ix;
                if self.sst.benchmark_copy.status == CopyStatus::Ready {
                    if ui.button(kit::id_of("notice-start-copy"), Rc::new(bx, iy, 260, 42), "Start the benchmark copy once", ButtonKind::Primary, ButtonSize::Md, !self.running() && self.setup_busy.is_none() && self._mutex.is_some()) {
                        self.queue(Act::StartBenchCopyOnce);
                    }
                    bx += 268;
                }
                if ui.button(kit::id_of("notice-open-setup"), Rc::new(bx, iy, 210, 42), "Open the setup steps", ButtonKind::Default, ButtonSize::Md, !self.running()) {
                    self.queue(Act::OpenOnboarding);
                }
            }
            if errors::offers_import_save(code) && self.sst.benchmark_copy.status == CopyStatus::Ready {
                iy += 10;
                if ui.button(kit::id_of("notice-import-save"), Rc::new(ix, iy, 260, 42), "Copy your save", ButtonKind::Primary, ButtonSize::Md, !self.running() && self.setup_busy.is_none() && self._mutex.is_some()) {
                    self.queue(Act::ImportSave);
                }
            }
            if matches!(code, "PRESENTMON_UNAVAILABLE" | "NEEDS_PERMISSION") && self.pm {
                iy += 10;
                if ui.button(kit::id_of("notice-pm-off"), Rc::new(ix, iy, 240, 42), "Turn off Record frame times", ButtonKind::Primary, ButtonSize::Md, !self.running()) {
                    self.queue(Act::PmPermOff);
                }
            }
            y += h + 12;

        }
        y
    }

    // ------------------------------------------------------------- running

    fn run_test_label(&self) -> String {
        let one = self.session_parts_at(self.chain_i);
        let pack = if !one.is_empty() { one[0] } else { self.run.as_ref().map(|r| r.pack).or_else(|| self.chain.get(self.chain_i).copied()).unwrap_or(Pack::V02) };
        self.test_label(pack)
    }

    fn run_setup_label(&self) -> String {
        let sel = self.setup;
        if sel.my_settings {
            format!("My settings ({})", sel.profile.console.label())
        } else {
            format!("{}, {}", sel.profile.label(), sel.upscaler.label())
        }
    }

    fn running_heading(&self) -> String {
        let (stage, scene) = match &self.view {
            Some(v) => (v.stage_text.clone(), v.scene_text.clone()),
            None => ("Starting the game".to_string(), String::new()),
        };
        if scene.is_empty() {
            return stage;
        }
        if let Some(rest) = scene.strip_prefix("Scene ") {
            let (jm, name) = rest.split_once(' ').unwrap_or((rest, ""));
            if let Some((j, m)) = jm.split_once('/') {
                return if name.is_empty() { format!("{stage} scene {j} of {m}") } else { format!("{stage} scene {j} of {m}: {}", scene_heading_name(name)) };
            }
        }
        format!("{stage}: {scene}")
    }

    fn run_scene_rows(&self) -> Vec<RunSceneRow> {
        use crate::parse::Stage;
        let progress = self.run.as_ref().and_then(|r| r.shared.lock().ok().and_then(|s| s.progress.clone()));
        let pack = self.run.as_ref().map(|r| r.pack).or_else(|| self.chain.get(self.chain_i).copied()).unwrap_or(Pack::V02);
        let one = self.session_parts_at(self.chain_i).to_vec();
        let m = progress.as_ref().and_then(|p| p.scene.1).unwrap_or_else(|| {
            if one.is_empty() {
                pack.scene_names().len() as u32
            } else {
                one.iter().map(|p| p.scene_names().len() as u32).sum()
            }
        });
        let cur = progress.as_ref().and_then(|p| p.scene.0);
        let stage = progress.as_ref().map(|p| p.stage);
        let done_all = stage == Some(Stage::Done);
        let mut rows = Vec::with_capacity(m.max(1) as usize);
        for k in 1..=m.max(1) {
            let name = if one.is_empty() {
                scene_display(args::scene_name(pack, k), k - 1)
            } else if let Some((pi, j, _)) = args::part_of_scene(&one, k, m) {
                scene_display(args::scene_name(one[pi], j), j - 1)
            } else {
                format!("Scene {k}")
            };
            let (status, kind) = if done_all {
                ("Done", BadgeKind::Ok)
            } else if let Some(j) = cur {
                if k < j {
                    ("Done", BadgeKind::Ok)
                } else if k == j {
                    match stage {
                        Some(Stage::Measuring) => ("Measuring", BadgeKind::Accent),
                        Some(Stage::Settling) => ("Settling", BadgeKind::Accent),
                        Some(Stage::LoadingScene) => ("Loading scene", BadgeKind::Accent),
                        Some(Stage::MovingToScene) => ("Moving to scene", BadgeKind::Accent),
                        Some(Stage::CleaningUp) => ("Cleaning up", BadgeKind::Accent),
                        Some(s) => (s.plain(), BadgeKind::Accent),
                        None => ("Measuring", BadgeKind::Accent),
                    }
                } else {
                    ("Waiting", BadgeKind::Neutral)
                }
            } else {
                ("Waiting", BadgeKind::Neutral)
            };
            let right = if !done_all && cur == Some(k) {
                match self.view.as_ref() {
                    Some(v) => match v.scene_pct.or(v.stage_pct) {
                        Some(p) => format!("{p}%"),
                        None => String::new(),
                    },
                    None => String::new(),
                }
            } else {
                String::new()
            };
            rows.push(RunSceneRow { name, status, kind, right });
        }
        rows
    }

    fn running_total(&self, ui: &Ui, sw: i32) -> i32 {
        let w = sw.min(800);
        let inner = w - 48;
        let heading = self.running_heading();
        let hh = wrap_h(ui.cv, &heading, Font::semibold(22), inner - 110).max(30);
        let facts = self.running_facts();
        let fw: Vec<i32> = facts.iter().map(|(l, v)| fact_w(ui, l, v)).collect();
        let (_, fh) = flow(&fw, inner, 18, 6, 22);
        let rows = self.run_scene_rows();
        let list_h = (rows.len() as i32 * 34 + 1).max(1);
        let note = self.running_note(ui, inner);
        let card_h = 22 + 18 + 2 + hh + 12 + 8 + 8 + fh + 14 + list_h + 14 + 36 + 10 + note + 22;
        card_h + CONTENT_PAD_TOP + CONTENT_PAD_BOTTOM + 8
    }

    fn running_facts(&self) -> Vec<(String, String)> {
        let v = self.view.as_ref();
        let elapsed = v.map_or("0:00".into(), |x| x.elapsed.clone());
        let eta = v.map_or("--".into(), |x| x.eta.clone());
        vec![
            ("Elapsed".into(), elapsed),
            ("Left".into(), eta),
            ("Run".into(), format!("{}, {}", self.run_test_label(), self.run_setup_label())),
        ]
    }

    pub(super) fn running_note_text(&self) -> &'static str {
        let note = match self.hud {
            crate::overlay::HudLevel::Off => "The HUD over the game is off. Saves are backed up and restored after the run.",
            crate::overlay::HudLevel::Strip => "A slim strip over the game shows fps, the 1% low, the scene and percent. Saves are backed up and restored after the run.",
            crate::overlay::HudLevel::Advanced => "The advanced HUD over the game shows fps, frame times, lows, GPU, CPU and VRAM with the scene timing. Saves are backed up and restored after the run.",
            crate::overlay::HudLevel::Full => "The Full HUD over the game adds the frame-time graph, worst second, memory and render config. Saves are backed up and restored after the run.",
        };
        if self.warm_lead && self.chain_i == 0 {
            match self.hud {
                crate::overlay::HudLevel::Off => "Warm-up run: not scored. The benchmark follows. Saves are backed up and restored after the run.",
                _ => "Warm-up run: not scored. The benchmark follows. The HUD over the game marks the warm-up.",
            }
        } else {
            note
        }
    }

    fn running_note(&self, ui: &Ui, inner: i32) -> i32 {
        let mut h = 0;
        let note = self.running_note_text();
        h += wrap_h(ui.cv, note, Font::regular(12), inner);
        if let Some(v) = self.view.as_ref() {
            if !v.last_event.is_empty() && v.last_event != "-" {
                let ev = format!("Last event: {}", v.last_event);
                h += 4 + wrap_h(ui.cv, &ev, Font::regular(12), inner);
            }
        }
        h
    }

    pub(super) fn view_running(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.running_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let w = sw.min(800);
            let x = c.x + (sw - w) / 2;
            let y = c.y;
            let inner_w = w - 48;
            let heading = self.running_heading();
            let hh = wrap_h(ui.cv, &heading, Font::semibold(22), inner_w - 110).max(30);
            let facts = self.running_facts();
            let fw: Vec<i32> = facts.iter().map(|(l, v)| fact_w(ui, l, v)).collect();
            let (fpos, fh) = flow(&fw, inner_w, 18, 6, 22);
            let rows = self.run_scene_rows();
            let list_h = (rows.len() as i32 * 34 + 1).max(1);
            let note_h = self.running_note(ui, inner_w);
            let card_h = 22 + 18 + 2 + hh + 12 + 8 + 8 + fh + 14 + list_h + 14 + 36 + 10 + note_h + 22;
            // Card box.
            ui.cv.fill_round_rect(Rc::new(x, y, w, card_h), th::R_CARD as f32, th::SURFACE);
            ui.cv.stroke_round_rect(Rc::new(x, y, w, card_h), th::R_CARD as f32, th::LINE, 1.0);
            ui.record_container(Rc::new(x, y, w, card_h), "running");
            let ix = x + 24;
            let iw = inner_w;
            let mut iy = y + 22;
            ui.text_left(Rc::new(ix, iy, iw, 18), "Benchmark running", Font::semibold(12), th::ACCENT);
            iy += 18 + 2;
            ui.text_wrap(Rc::new(ix, iy, iw - 110, hh), &heading, Font::semibold(22), th::FG_TITLE);
            if self.stop_asked {
                let label = "Stopping after this scene";
                let cw = badge_w(ui, label);
                ui.badge(Rc::new(x + w - 24 - cw, iy, cw, 24), label, BadgeKind::Warn);
            } else {
                let label = "Live";
                let cw = badge_w(ui, label);
                ui.badge(Rc::new(x + w - 24 - cw, iy, cw, 24), label, BadgeKind::Accent);
            }
            iy += hh + 12;
            let pct = self.view.as_ref().map_or(0, |v| v.overall_pct);
            ui.progress(Rc::new(ix, iy, iw, 8), f64::from(pct) / 100.0);
            iy += 8 + 8;
            for (k, (label, value)) in facts.iter().enumerate() {
                let (ox, oy) = fpos[k];
                fact_at(ui, ix + ox, iy + oy, label, value);
            }
            iy += fh + 14;
            ui.cv.fill_rect(Rc::new(ix, iy, iw, 1), th::LINE);
            iy += 1;
            for (n, row) in rows.iter().enumerate() {
                let r = Rc::new(ix, iy, iw, 34);
                let done = row.status == "Done";
                let is_cur = row.kind == BadgeKind::Accent;
                let name_font = if is_cur { Font::semibold(13) } else { Font::regular(13) };
                let name_col = if is_cur { th::FG_TITLE } else if done { th::DIM } else { th::FG };
                ui.text_left(Rc::new(r.x + 4, iy, 22, 34), &format!("{}", n + 1), Font::regular(12), th::FAINT);
                let chip_w = badge_w(ui, row.status);
                let right_w = 60;
                let name_w = (iw - 22 - 10 - chip_w - 12 - right_w).max(60);
                ui.text_left(Rc::new(r.x + 28, iy, name_w, 34), &row.name, name_font, name_col);
                ui.badge(Rc::new(r.x + 28 + name_w + 8, iy + 6, chip_w, 22), row.status, row.kind);
                if !row.right.is_empty() {
                    ui.text_right(Rc::new(r.right() - right_w - 2, iy, right_w, 34), &row.right, Font::regular(12), th::FAINT);
                }
                ui.cv.fill_rect(Rc::new(ix + 8, iy + 33, iw - 16, 1), th::LINE);
                iy += 34;
            }
            iy += 14;
            let blocked = self.run.is_none() || self.stop_asked;
            let label = if self.stop_asked { "Stopping after this scene..." } else { "Stop after this scene" };
            if ui.button(kit::id_of("run-stop-scene"), Rc::new(ix, iy, 210, 36), label, ButtonKind::Default, ButtonSize::Md, !blocked) {
                self.queue(Act::StopScene);
            }
            let hint = "Keep the game in front. Do not close it.";
            let hw = iw - 222;
            if hw > 60 {
                ui.text_left(Rc::new(ix + 222, iy, hw, 36), hint, Font::regular(12), th::FAINT);
            }
            iy += 36 + 10;
            let note = self.running_note_text();
            let nh = wrap_h(ui.cv, note, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(12), th::FAINT);
            iy += nh;
            if let Some(v) = self.view.as_ref() {
                if !v.last_event.is_empty() && v.last_event != "-" {
                    iy += 4;
                    let ev = format!("Last event: {}", v.last_event);
                    let eh = wrap_h(ui.cv, &ev, Font::regular(12), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, eh), &ev, Font::regular(12), th::DIM);
                }
            }
        });
    }
}

pub(super) fn is_tool_error_code(code: &str) -> bool {
    code == "TOOL_EXIT" || code == "TOOL_FAILED" || code.starts_with("TOOL_")
}
