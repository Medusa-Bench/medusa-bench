// SPDX-License-Identifier: GPL-3.0-or-later
//! Setup destination (P2a): the first-time onboarding flow and the Setup
//! management page (benchmark copy, tools, PresentMon, installs/runners,
//! advanced tools). All painting uses the kit widgets; every action queues an
//! `Act` and every visible to-do is a button or a clickable row.

use super::components::*;
use super::*;
use crate::gfx::Font;
use crate::kit::{self, BadgeKind, ButtonKind, ButtonSize, Ui};
use crate::runtime_pick::Source;
use crate::setup_status::{CopyStatus, PresentmonStatus, ToolsState, ToolsStatus};
use crate::shell::Layout;
use crate::theme as th;
use crate::theme::Rc;

const ONB_MAX_W: i32 = 760;
const CARD_PAD: i32 = 16;
const CARD_RADIUS: f32 = 12.0;

fn box_panel(ui: &mut Ui, r: Rc, fill: u32, border: u32) {
    ui.cv.fill_round_rect(r, CARD_RADIUS, fill);
    if border != fill {
        ui.cv.stroke_round_rect(r, CARD_RADIUS, border, 1.0);
    }
}

const DETECT_NOTE: &str = "Detect only rows were found on this PC, but they have no verified launch path yet; this launcher cannot start them.";
pub(super) const FIRST_START_TODO: &str = "First start: to do. Press Start the benchmark copy once: mbench starts the game, waits until it has made its saves and settings, then closes it again.";
/// S-GENERIC order: a copy whose game program is not larp.exe is recorded and accepted before its first start.
pub(super) const FIRST_START_TODO_GENERIC: &str = "First start: to do. This runtime's launch settings are inferred, so it is recorded and accepted first: press Start the benchmark copy once, accept the runtime on the card that opens, then press it again.";
const FIRST_START_DONE: &str = "First start: done. The game's saves and settings are in place.";
/// What the benchmark copy is: one plain sentence, always shown on its cards.
pub(crate) const COPY_EXPLAIN: &str = "The benchmark copy is a separate copy of your game's program files that the benchmark runs on, so the install you play on and your saves are never changed.";
/// The setup steps' small heading: a real first run, or setup that is partly done.
pub(crate) const ONB_KICKER_FIRST: &str = "First-time setup";
pub(crate) const ONB_KICKER_FINISH: &str = "Finish setup";
const ONB_LEAD_FIRST: &str = "Three short steps. Your own game install and saves are never changed.";
const ONB_LEAD_FINISH: &str = "Some steps are still open. Finished steps are marked Done. Your own game install and saves are never changed.";
pub(super) const START_COPY_LABEL: &str = "Start the benchmark copy once";
/// Save import (`COPY_NO_SAVE`): the copy is started but holds no save.
pub(super) const NO_SAVE_TODO: &str = "Save: to do. This benchmark copy has no save yet. Copy your save into it from here; your own save is only read.";
pub(super) const IMPORT_SAVE_LABEL: &str = "Copy your save";

/// The button id of a copy to-do action (first start or save import).
fn todo_btn(act: &Act, first_start: &'static str, import: &'static str) -> &'static str {
    if matches!(act, Act::ImportSave) { import } else { first_start }
}

fn chip_for(rt: &mbench_detect::runtimes::RuntimeInfo, src: Source, role: crate::runtime_pick::Role) -> (String, BadgeKind) {
    if crate::runtime_pick::detect_only(rt) {
        return ("Detect only".into(), BadgeKind::Warn);
    }
    if matches!(role, crate::runtime_pick::Role::Blocked(_)) && (rt.launch == "run" || src == Source::Runner) {
        return ("Not launchable".into(), BadgeKind::Warn);
    }
    match src {
        Source::BenchCopy => ("Benchmark copy, ready".into(), BadgeKind::Accent),
        Source::Runner => {
            let label = match rt.status.as_str() {
                "supported" => "Runner, pinned",
                "unsupported" => "Runner, unsupported",
                _ => "Runner, untested",
            };
            let kind = match rt.status.as_str() {
                "supported" => BadgeKind::Ok,
                "unsupported" => BadgeKind::Bad,
                _ => BadgeKind::Neutral,
            };
            (label.into(), kind)
        }
        Source::Install => match mbench_detect::runtimes::status_label(rt) {
            "Pinned" => ("Pinned".into(), BadgeKind::Ok),
            "Unsupported" => ("Unsupported".into(), BadgeKind::Bad),
            "Family-compatible, untested" => ("Untested".into(), BadgeKind::Warn),
            other => (other.into(), BadgeKind::Warn),
        },
    }
}

fn tools_chip(st: &ToolsState) -> (String, BadgeKind) {
    match st.status {
        ToolsStatus::Installed => ("Installed".into(), BadgeKind::Ok),
        ToolsStatus::Missing => ("Missing".into(), BadgeKind::Warn),
        ToolsStatus::Tampered => ("Changed".into(), BadgeKind::Bad),
        ToolsStatus::Foreign => ("Foreign".into(), BadgeKind::Bad),
        ToolsStatus::OutOfDate => ("Out of date".into(), BadgeKind::Warn),
    }
}

fn pm_chip(status: PresentmonStatus) -> (String, BadgeKind) {
    match status {
        PresentmonStatus::Ok => ("Installed".into(), BadgeKind::Ok),
        PresentmonStatus::Missing => ("Missing".into(), BadgeKind::Warn),
        PresentmonStatus::Wrong => ("Wrong file".into(), BadgeKind::Bad),
        PresentmonStatus::Unknown => ("Checking".into(), BadgeKind::Neutral),
    }
}

/// small item 3: setup step 3 covers the benchmark tools and PresentMon with one
/// state chip: "Installed" when both are, else the state of the one that needs
/// attention (the worse one when both do), never two chips side by side.
fn step3_chip(tools: &ToolsState, pm: PresentmonStatus) -> (String, BadgeKind) {
    let rank = |k: BadgeKind| match k {
        BadgeKind::Bad => 3,
        BadgeKind::Warn => 2,
        BadgeKind::Neutral => 1,
        _ => 0,
    };
    let (t, p) = (tools_chip(tools), pm_chip(pm));
    if rank(p.1) > rank(t.1) {
        p
    } else {
        t
    }
}

/// What the PresentMon online fallback offers in a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PmOffer {
    Hidden,
    Offer,
    NoHelper,
}

/// P5b: the online fallback is offered when PresentMon is missing or wrong, or
/// when the bundle install refused with BUNDLE_PRESENTMON_MISSING. Without the
/// sibling helper exe it explains that plainly instead of showing a button.
pub(super) fn pm_offer_for(status: PresentmonStatus, bundle_refused: bool, helper_present: bool) -> PmOffer {
    let need = bundle_refused || matches!(status, PresentmonStatus::Missing | PresentmonStatus::Wrong);
    if !need {
        PmOffer::Hidden
    } else if helper_present {
        PmOffer::Offer
    } else {
        PmOffer::NoHelper
    }
}


struct RuntimeRow {
    i: usize,
    name: String,
    folder: String,
    chips: Vec<(String, BadgeKind)>,
    is_default: bool,
    action: String,
    action_enabled: bool,
    detect_only: bool,
}

struct AdvCard {
    title: &'static str,
    desc: String,
    answer: Option<(String, u32)>,
    button: (&'static str, Act, bool),
}

impl App {
    pub(super) fn pm_offer(&self) -> PmOffer {
        let helper_present = self.pm_helper_present_override.unwrap_or_else(|| self.helper_present());
        pm_offer_for(self.pm_status(), self.setup_codes[2] == "BUNDLE_PRESENTMON_MISSING", helper_present)
    }

    fn pm_offer_status(&self) -> Option<(String, u32)> {
        if self.pm_fetch_busy {
            return Some(("Downloading the pinned PresentMon 2.6.1...".into(), th::WARN));
        }
        self.pm_fetch_msg.as_ref().map(|(ok, m)| (m.clone(), if *ok { th::OK } else { th::BAD }))
    }

    fn pm_offer_h(&self, ui: &Ui, iw: i32) -> i32 {
        let mut h = 0;
        if let Some((t, _)) = self.pm_offer_status() {
            h += 8 + wrap_h(ui.cv, &t, Font::regular(13), iw);
        }
        match self.pm_offer() {
            PmOffer::Offer => h += 8 + 30,
            PmOffer::NoHelper => h += 8 + wrap_h(ui.cv, spawn::FETCH_NO_HELPER, Font::regular(12), iw),
            PmOffer::Hidden => {}
        }
        h
    }

    fn paint_pm_offer(&self, ui: &mut Ui, ix: i32, iy: &mut i32, iw: i32, btn_id: &str) {
        if let Some((t, col)) = self.pm_offer_status() {
            let thh = wrap_h(ui.cv, &t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, *iy + 8, iw, thh), &t, Font::regular(13), col);
            *iy += 8 + thh;
        }
        match self.pm_offer() {
            PmOffer::Offer => {
                *iy += 8;
                let busy = self.pm_fetch_busy || self.running() || self.setup_busy.is_some() || self._mutex.is_none();
                let label = if self.pm_fetch_busy { "Downloading..." } else { "Download PresentMon online" };
                if ui.button(kit::id_of(btn_id), Rc::new(ix, *iy, 206, 30), label, ButtonKind::Default, ButtonSize::Sm, !busy) {
                    self.queue(Act::FetchPresentmon);
                }
                let hint = "Downloads the pinned 2.6.1 file from the project release page, checks its hash, then installs the tools.";
                let hx = ix + 214;
                if iw - 224 > 80 {
                    ui.text_left(Rc::new(hx, *iy, iw - 224, 30), hint, Font::regular(12), th::FAINT);
                }
                *iy += 30;
            }
            PmOffer::NoHelper => {
                *iy += 8;
                let thh = wrap_h(ui.cv, spawn::FETCH_NO_HELPER, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, *iy, iw, thh), spawn::FETCH_NO_HELPER, Font::regular(12), th::WARN);
                *iy += thh;
            }
            PmOffer::Hidden => {}
        }
    }

    // ------------------------------------------------------------ onboarding

    fn onb_copy_state(&self) -> (String, BadgeKind, String, Option<(&'static str, Act)>) {
        let Some(rt) = self.runtime_pick.current() else {
            return ("Pick a game first".into(), BadgeKind::Neutral, "Choose a game install or runner in step 1.".into(), None);
        };
        let src = self.rt_source(rt);
        let role = self.runtime_role(rt);
        if matches!(role, crate::runtime_pick::Role::Blocked(_)) && (rt.launch == "run" || src == Source::Runner) {
            let note = match role {
                crate::runtime_pick::Role::Blocked(n) => n,
                _ => "",
            };
            return (
                "Not launchable".into(),
                BadgeKind::Warn,
                format!("{} cannot be used for a run: {}. Pick another runner, or pick a larp install and make a benchmark copy.", rt.display, note),
                None,
            );
        }
        match src {
            Source::Runner => (
                "Not needed".into(),
                BadgeKind::Ok,
                format!("{} starts the game itself, so no copy is needed. You can run the benchmark through it directly.", rt.display),
                None,
            ),
            Source::BenchCopy => ("Ready".into(), BadgeKind::Ok, "This folder is already a benchmark copy. It will be used as it is.".into(), Some(("Use this copy", Act::SetupStep(1)))),
            Source::Install => {
                let st = &self.sst.benchmark_copy;
                if st.status == CopyStatus::Ready {
                    // P1-10: a ready copy already exists; never re-target its non-empty folder with
                    // "Make the copy". Offer to select it (when it is a runtime row) or nothing.
                    let text = "A benchmark copy already exists. It will be used as it is; making a new one is not needed.".to_string();
                    let pick = self.runtime_pick.items.iter().position(|r| !crate::runtime_pick::detect_only(r) && self.rt_source(r) == Source::BenchCopy);
                    return ("Ready".into(), BadgeKind::Ok, text, pick.map(|i| ("Use existing copy", Act::RtPick(i))));
                }
                let (chip, kind) = match st.status {
                    CopyStatus::Ready => ("Ready".into(), BadgeKind::Ok),
                    CopyStatus::NotMarked => ("To do".into(), BadgeKind::Warn),
                    CopyStatus::Missing => ("To do".into(), BadgeKind::Warn),
                };
                let mut text = "Make it from the install you picked in step 1. Your game settings stay untouched too.".to_string();
                if st.status == CopyStatus::NotMarked && !st.reason.is_empty() {
                    text.push(' ');
                    text.push_str(&st.reason);
                }
                (chip, kind, text, Some(("Make the benchmark copy", Act::SetupStep(1))))
            }
        }
    }

    /// P1-9: height of the "First start" block inside the onboarding step 2
    /// card (after the copy action row). 0 when the copy is not ready.
    fn onb_first_start_h(&self, ui: &Ui, inner: i32, row_h: i32) -> i32 {
        if self.sst.benchmark_copy.status != CopyStatus::Ready {
            return 0;
        }
        let todo = self.copy_todo();
        let t = todo.as_ref().map_or(FIRST_START_DONE, |t| t.0);
        let th = wrap_h(ui.cv, t, Font::regular(13), inner);
        (if row_h > 0 { 8 } else { 0 }) + th + if todo.is_none() { 0 } else { 8 + 30 }
    }

    /// f5: height of the warn card shown for a damaged setup file (0 when none).
    pub(super) fn config_card_h(&self, ui: &Ui, w: i32) -> i32 {
        let Some(issue) = &self.sst.config_error else { return 0 };
        let inner = w - 32;
        let bh = wrap_h(ui.cv, &issue.text, Font::regular(13), inner);
        16 + 26 + 4 + bh + 10 + 36 + 16
    }

    /// f5: a warn card with the plain setup-file problem and a clickable
    /// "Open the setup steps" action.
    pub(super) fn paint_config_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32, btn_id: &str) {
        let Some(issue) = &self.sst.config_error else { return };
        let h = self.config_card_h(ui, w);
        card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::WARN);
        let ix = x + 16;
        let iw = w - 32;
        let mut iy = y + 16;
        ui.text_left(Rc::new(ix, iy, iw - 150, 26), "Setup file problem", Font::semibold(15), th::WARN);
        ui.text_right(Rc::new(x + w - 16 - 150, iy, 150, 26), &format!("Code: {}", issue.code), Font::regular(12), th::DIM);
        iy += 26 + 4;
        let bh = wrap_h(ui.cv, &issue.text, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, bh), &issue.text, Font::regular(13), th::FG);
        iy += bh + 10;
        if ui.button(kit::id_of(btn_id), Rc::new(ix, iy, 210, 36), "Open the setup steps", ButtonKind::Default, ButtonSize::Md, !self.running()) {
            self.queue(Act::OpenOnboarding);
        }
    }

    fn onb_step1_empty(&self) -> &'static str {
        if self.setup_scan_busy {
            "Looking for installs. Please keep this window open."
        } else {
            "No install found yet. Press Look again, or pick another folder."
        }
    }

    fn runtime_empty_text(&self) -> &'static str {
        if self.setup_scan_busy {
            "Looking for game installs and runners..."
        } else {
            "No game install or runner found yet. Press Scan again."
        }
    }

    fn onb_step1_desc(&self) -> String {
        let base = "Pick the install to benchmark. If you use a runner like VODKA that starts the game itself, pick it here.";
        let any_detect = self.runtime_pick.items.iter().any(crate::runtime_pick::detect_only);
        let any_blocked = self.runtime_pick.items.iter().any(|r| {
            let src = self.rt_source(r);
            (r.launch == "run" || src == Source::Runner) && matches!(self.runtime_role(r), crate::runtime_pick::Role::Blocked(_))
        });
        if any_detect || any_blocked {
            format!("{base} Rows marked Detect only or Not launchable cannot be launched by this launcher.")
        } else {
            base.to_string()
        }
    }

    fn onb_step3_desc(&self) -> &'static str {
        "Two checked helper files and the frame-time recorder (PresentMon 2.6.1). One click, hash-checked before anything is placed. Installed from the bundle that ships with Medusa Bench."
    }

    fn onb_msg<'a>(&'a self, i: usize, busy_idx: usize, busy_text: &'a str, idle: &'a str) -> Option<(String, u32)> {
        if let Some((ok, t)) = self.setup_msgs.get(i).and_then(|m| m.as_ref()) {
            return Some((t.clone(), if *ok { th::OK } else { th::BAD }));
        }
        if self.setup_busy == Some(busy_idx) {
            return Some((busy_text.to_string(), th::WARN));
        }
        if self.setup_scan_busy && i == 0 {
            return Some((idle.to_string(), th::WARN));
        }
        None
    }

    fn onb_step_cards(&self, ui: &Ui, w: i32) -> (i32, i32, i32) {
        let inner = w - 2 * CARD_PAD;
        // Step 1
        let d1 = wrap_h(ui.cv, &self.onb_step1_desc(), Font::regular(13), inner);
        let picks_h = if self.runtime_pick.items.is_empty() {
            wrap_h(ui.cv, self.onb_step1_empty(), Font::regular(13), inner - 24).max(20) + 24
        } else {
            self.runtime_pick.items.len() as i32 * 36
        };
        let m1 = self.onb_msg(0, 0, "Looking. Please keep this window open.", "Looking for installs...");
        let m1_h = m1.as_ref().map_or(0, |(t, _)| 8 + wrap_h(ui.cv, t, Font::regular(13), inner));
        let step1 = CARD_PAD + 26 + 4 + d1 + 8 + picks_h + 10 + 30 + m1_h + CARD_PAD;

        // Step 2
        let (_, _, copy_text, copy_action) = self.onb_copy_state();
        let d2 = wrap_h(ui.cv, COPY_EXPLAIN, Font::regular(13), inner) + 6 + wrap_h(ui.cv, &copy_text, Font::regular(13), inner);
        let runner_line = self.runtime_pick.current().is_some_and(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner);
        let action_h = if copy_action.is_some() || runner_line { 30 } else { 0 };
        let first_h = self.onb_first_start_h(ui, inner, action_h);
        let partial_h = if self.partial_cleanup_needed() { 8 + wrap_h(ui.cv, PARTIAL_NOTE, Font::regular(13), inner) + 8 + 30 } else { 0 };
        let m2 = self.onb_msg(1, 1, "Working. Please keep this window open.", "");
        let m2_h = m2.as_ref().map_or(0, |(t, _)| 8 + wrap_h(ui.cv, t, Font::regular(13), inner));
        let step2 = CARD_PAD + 26 + 4 + d2 + 10 + action_h + first_h + partial_h + m2_h + CARD_PAD;

        // Step 3
        let d3 = wrap_h(ui.cv, self.onb_step3_desc(), Font::regular(13), inner);
        let (tools_t, pm_t) = (self.tools_reason(), self.pm_reason());
        let t_h = wrap_h(ui.cv, &tools_t, Font::regular(13), inner);
        let p_h = wrap_h(ui.cv, &pm_t, Font::regular(13), inner);
        let perm_h = self.pm_perm_note().map_or(0, |t| wrap_h(ui.cv, t, Font::regular(13), inner) + 8);
        let done = self.sst.tools.status == ToolsStatus::Installed && self.sst.tools.verified && self.pm_status() == PresentmonStatus::Ok;
        let act_h = 30;
        let offer_h = self.pm_offer_h(ui, inner);
        let m3 = self.onb_msg(2, 2, "Working. Please keep this window open.", "");
        let m3_h = m3.as_ref().map_or(0, |(t, _)| 8 + wrap_h(ui.cv, t, Font::regular(13), inner));
        let step3 = CARD_PAD + 26 + 4 + d3 + 8 + t_h + 4 + p_h + 10 + perm_h + act_h + offer_h + m3_h + CARD_PAD;
        let _ = done;
        (step1, step2, step3)
    }

    fn onb_total(&self, ui: &Ui, cw: i32) -> i32 {
        let w = cw.min(ONB_MAX_W);
        let (s1, s2, s3) = self.onb_step_cards(ui, w);
        let lead_h = wrap_h(ui.cv, self.onb_lead(), Font::regular(14), w);
        let lock_h = self.lock_reason().map_or(0, |t| wrap_h(ui.cv, t, Font::regular(12), w) + 10);
        let cfg_h = self.config_card_h(ui, w);
        let cfg_extra = if cfg_h > 0 { cfg_h + 12 } else { 0 };
        let ready_reason = self.setup_ready_reason();
        let reason_h = ready_reason.as_ref().map_or(0, |t| 8 + wrap_h(ui.cv, t, Font::regular(12), w));
        // The consent card (its height already holds the 12 px gap below it).
        let consent_h = self.consent_card_h(ui, w);
        18 + 18 + 2 + line_h(28) + 2 + lead_h + 12 + lock_h + cfg_extra + consent_h + s1 + 12 + s2 + 12 + s3 + 14 + 44 + reason_h + 16
    }

    /// "First-time setup" only on a real first run; "Finish setup" when setup is partly done.
    pub(super) fn onb_kicker(&self) -> &'static str {
        if self.sst.first_run { ONB_KICKER_FIRST } else { ONB_KICKER_FINISH }
    }

    fn onb_lead(&self) -> &'static str {
        if self.sst.first_run { ONB_LEAD_FIRST } else { ONB_LEAD_FINISH }
    }

    /// Whether setup step `i` (0, 1, 2) is finished: a run target is chosen; the copy is
    /// ready (first start done) or not needed; the tools and PresentMon are verified.
    pub(super) fn onb_step_done(&self, i: usize) -> bool {
        match i {
            0 => self.runtime_pick.current().is_some_and(|r| matches!(self.runtime_role(r), crate::runtime_pick::Role::BenchCopy | crate::runtime_pick::Role::Runner)),
            1 => {
                let (_, kind, _, _) = self.onb_copy_state();
                kind == BadgeKind::Ok && !(self.sst.benchmark_copy.status == CopyStatus::Ready && self.copy_todo().is_some())
            }
            _ => self.tools_ok() && self.pm_ok(),
        }
    }

    pub(super) fn view_onboarding(&self, ui: &mut Ui, l: &Layout) {
        let cw = l.content_w();
        let total = self.onb_total(ui, cw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let w = cw.min(ONB_MAX_W);
            let x = c.x + (cw - w) / 2;
            let mut y = c.y;
            ui.text_left(Rc::new(x, y, w, 18), self.onb_kicker(), Font::semibold(12), th::ACCENT);
            y += 20;
            ui.text_left(Rc::new(x, y, w, line_h(28)), "Get your PC ready", Font::semibold(28), th::FG_TITLE);
            y += line_h(28) + 2;
            let lead = self.onb_lead();
            let lh = wrap_h(ui.cv, lead, Font::regular(14), w);
            ui.text_wrap(Rc::new(x, y, w, lh), lead, Font::regular(14), th::DIM);
            y += lh + 12;
            if let Some(r) = self.lock_reason() {
                let nh = wrap_h(ui.cv, r, Font::regular(12), w);
                ui.text_wrap(Rc::new(x, y, w, nh), r, Font::regular(12), th::WARN);
                y += nh + 10;
            }
            if self.sst.config_error.is_some() {
                let ch = self.config_card_h(ui, w);
                self.paint_config_card(ui, x, y, w, "onb-config-open");
                y += ch + 12;
            }
            // A setup step that answered COPY_RECORD_MISSING / _CONSENT_MISSING /
            // _RECORD_CHANGED opened the consent card: the same card as on Start.
            y = self.paint_consent_card(ui, x, y, w);

            let (s1, s2, s3) = self.onb_step_cards(ui, w);
            self.paint_onb_step1(ui, x, y, w, s1);
            y += s1 + 12;
            self.paint_onb_step2(ui, x, y, w, s2);
            y += s2 + 12;
            self.paint_onb_step3(ui, x, y, w, s3);
            y += s3 + 14;

            // Bottom actions.
            let blocked = self.running() || self.setup_busy.is_some() || self.setup_scan_busy;
            let ready = self.setup_ready() && !blocked;
            let start_w = 200;
            if ui.button(kit::id_of("onb-start"), Rc::new(x, y, start_w, 44), "Start benchmark", ButtonKind::Primary, ButtonSize::Lg, ready) {
                self.queue(Act::OnbStart);
            }
            if ui.button(kit::id_of("onb-skip"), Rc::new(x + start_w + 10, y, 130, 44), "Skip for now", ButtonKind::Ghost, ButtonSize::Lg, true) {
                self.queue(Act::OnbSkip);
            }
            if let Some(reason) = self.setup_ready_reason() {
                let rh = wrap_h(ui.cv, &reason, Font::regular(12), w);
                ui.text_wrap(Rc::new(x, y + 48, w, rh), &reason, Font::regular(12), th::DIM);
            }
        });
    }

    fn paint_onb_card_head(&self, ui: &mut Ui, x: i32, y: i32, w: i32, title: &str, chips: &[(String, BadgeKind)]) {
        ui.text_left(Rc::new(x, y, w - 220, 26), title, Font::semibold(15), th::FG_TITLE);
        let mut rx = x + w;
        for (label, kind) in chips.iter().rev() {
            let cw = badge_w(ui, label);
            ui.badge(Rc::new(rx - cw, y + 2, cw, 22), label, *kind);
            rx -= cw + 6;
        }
    }

    fn paint_onb_step1(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let inner_x = x + CARD_PAD;
        let inner_w = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let count = self.runtime_pick.items.len();
        let count_label = if self.setup_scan_busy { "Scanning...".to_string() } else { format!("{count} found") };
        let mut chips = vec![(count_label, BadgeKind::Neutral)];
        if self.onb_step_done(0) {
            chips.push(("Done".into(), BadgeKind::Ok));
        }
        self.paint_onb_card_head(ui, inner_x, iy, inner_w, "1. Choose your game", &chips);
        iy += 26 + 4;
        let desc = self.onb_step1_desc();
        let dh = wrap_h(ui.cv, &desc, Font::regular(13), inner_w);
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, dh), &desc, Font::regular(13), th::DIM);
        iy += dh + 8;

        let blocked = self.running() || self.setup_busy.is_some() || self.setup_scan_busy || self._mutex.is_none();
        let items = &self.runtime_pick.items;
        if items.is_empty() {
            let empty = self.onb_step1_empty();
            let box_h = wrap_h(ui.cv, empty, Font::regular(13), inner_w - 24).max(20) + 24;
            ui.cv.fill_round_rect(Rc::new(inner_x, iy, inner_w, box_h), 9.0, th::BG_SUNKEN);
            ui.cv.stroke_round_rect(Rc::new(inner_x, iy, inner_w, box_h), 9.0, th::LINE, 1.0);
            ui.text_wrap(Rc::new(inner_x + 12, iy + 12, inner_w - 24, box_h - 24), empty, Font::regular(13), if self.setup_scan_busy { th::DIM } else { th::WARN });
            iy += box_h;
        } else {
            let box_h = count as i32 * 36;
            ui.cv.fill_round_rect(Rc::new(inner_x, iy, inner_w, box_h), 9.0, th::BG_SUNKEN);
            ui.cv.stroke_round_rect(Rc::new(inner_x, iy, inner_w, box_h), 9.0, th::LINE, 1.0);
            for (k, rt) in items.iter().enumerate() {
                let ry = iy + k as i32 * 36;
                let rr = Rc::new(inner_x + 1, ry, inner_w - 2, 36);
                let detect = crate::runtime_pick::detect_only(rt);
                let src = self.rt_source(rt);
                let role = self.runtime_role(rt);
                let blocked_runner = !detect && matches!(role, crate::runtime_pick::Role::Blocked(_)) && (rt.launch == "run" || src == Source::Runner);
                let not_pickable = detect || blocked_runner;
                let selected = !not_pickable && k == self.runtime_pick.selected;
                let hot = !blocked && !not_pickable && ui.pointer_in(rr);
                if selected {
                    ui.cv.fill_round_rect(rr, 8.0, th::ACCENT_SOFT);
                } else if hot {
                    ui.cv.fill_round_rect(rr, 8.0, th::SURFACE_2);
                }
                if k > 0 {
                    ui.cv.fill_rect(Rc::new(inner_x + 8, ry, inner_w - 16, 1), th::LINE);
                }
                let c = Rc::new(rr.x + 10, ry + 11, 14, 14);
                ui.cv.fill_round_rect(c, 7.0, if selected { th::ACCENT } else if not_pickable { th::LINE } else { th::LINE_STRONG });
                ui.cv.fill_round_rect(Rc::new(c.x + 2, c.y + 2, 10, 10), 5.0, if selected { th::ACCENT } else { th::BG_SUNKEN });
                if selected {
                    ui.cv.fill_round_rect(Rc::new(c.x + 4, c.y + 4, 6, 6), 3.0, th::ACCENT_INK);
                }
                let (chip_label, chip_kind) = chip_for(rt, src, role);
                let chip_w = badge_w(ui, &chip_label);
                ui.badge(Rc::new(rr.right() - 8 - chip_w, ry + 7, chip_w, 22), &chip_label, chip_kind);
                let tx = rr.x + 32;
                let avail = (rr.right() - 8 - chip_w - 8 - tx).max(80);
                let name_w = (avail * 45 / 100).max(100).min(avail);
                let name = format!("{} {}", rt.display, rt.version.as_deref().unwrap_or("(version unknown)"));
                ui.text_left(Rc::new(tx, ry, name_w, 36), &name, Font::medium(13), if selected { th::FG_TITLE } else if not_pickable { th::DIM } else { th::FG });
                let folder = pages::friendly_path(&crate::runtime_pick::root_of(&rt.exe), self.host.env.user_profile.as_deref());
                let second = if detect {
                    crate::runtime_pick::row_note(rt).unwrap_or("Detected - not launchable with this launcher").to_string()
                } else if let crate::runtime_pick::Role::Blocked(note) = role {
                    note.to_string()
                } else {
                    folder.clone()
                };
                let second_r = Rc::new(tx + name_w + 8, ry, (avail - name_w - 8).max(0), 36);
                ui.text_left(second_r, &second, Font::regular(12), if not_pickable { th::WARN } else { th::FAINT });
                if not_pickable {
                    ui.tip(rr, format!("{second} ({folder})"));
                } else if !blocked {
                    let id = kit::id_of(&format!("onb-pick-{k}"));
                    ui.add_hit(id, rr, true, true);
                    if ui.was_clicked(id) {
                        self.queue(Act::SetupPick(k));
                    }
                }
            }
            iy += box_h;
        }
        iy += 10;
        let browse_w = 170;
        let rescan_w = 120;
        let can = !blocked;
        if ui.button(kit::id_of("onb-pick-folder"), Rc::new(inner_x, iy, browse_w, 30), "Pick another folder...", ButtonKind::Default, ButtonSize::Sm, can) {
            self.queue(Act::OnbPickFolder);
        }
        let rescan_label = if self.setup_scan_busy { "Looking..." } else { "Look again" };
        if ui.button(kit::id_of("onb-rescan"), Rc::new(inner_x + browse_w + 8, iy, rescan_w, 30), rescan_label, ButtonKind::Ghost, ButtonSize::Sm, !self.running() && self.setup_busy.is_none() && !self.setup_scan_busy) {
            self.queue(Act::SetupRescan);
        }
        let _ = iy;
        if let Some((t, color)) = self.onb_msg(0, 0, "Looking. Please keep this window open.", "Looking for installs...") {
            let mh = wrap_h(ui.cv, &t, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy + 38, inner_w, mh), &t, Font::regular(13), color);
        }
    }

    fn paint_onb_step2(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let inner_x = x + CARD_PAD;
        let inner_w = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let (chip, kind, text, action) = self.onb_copy_state();
        let mut chips = vec![(chip, kind)];
        if self.onb_step_done(1) {
            chips.insert(0, ("Done".into(), BadgeKind::Ok));
        }
        self.paint_onb_card_head(ui, inner_x, iy, inner_w, "2. Benchmark copy", &chips);
        iy += 26 + 4;
        let eh = wrap_h(ui.cv, COPY_EXPLAIN, Font::regular(13), inner_w);
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, eh), COPY_EXPLAIN, Font::regular(13), th::FG);
        iy += eh + 6;
        let dh = wrap_h(ui.cv, &text, Font::regular(13), inner_w);
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, dh), &text, Font::regular(13), th::DIM);
        iy += dh + 10;
        let blocked = self.running() || self.setup_busy.is_some() || self.setup_scan_busy || self._mutex.is_none();
        let runner = self.runtime_pick.current().is_some_and(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner);
        let mut row_h = 0;
        if let Some((label, act)) = action {
            let busy = self.setup_busy == Some(1);
            let text = if busy { "Working..." } else { label };
            if ui.button(kit::id_of("onb-copy"), Rc::new(inner_x, iy, 200, 30), text, ButtonKind::Primary, ButtonSize::Sm, !blocked) {
                self.queue(act);
            }
            if label == "Make the benchmark copy" {
                let hint = "Takes a few minutes.";
                let hw = inner_w - 212;
                if hw > 40 {
                    ui.text_left(Rc::new(inner_x + 212, iy, hw, 30), hint, Font::regular(12), th::FAINT);
                }
            }
            row_h = 30;
        } else if runner {
            ui.text_left(Rc::new(inner_x, iy, inner_w, 30), "No copy step is needed for this runner.", Font::regular(13), th::OK);
            row_h = 30;
        }
        iy += row_h;
        if self.sst.benchmark_copy.status == CopyStatus::Ready {
            if row_h > 0 {
                iy += 8;
            }
            let todo = self.copy_todo();
            let t = todo.as_ref().map_or(FIRST_START_DONE, |t| t.0);
            let thh = wrap_h(ui.cv, t, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy, inner_w, thh), t, Font::regular(13), if todo.is_none() { th::OK } else { th::WARN });
            iy += thh;
            if let Some((_, label, act)) = todo {
                iy += 8;
                if ui.button(kit::id_of(todo_btn(&act, "onb-start-copy", "onb-import-save")), Rc::new(inner_x, iy, 250, 30), label, ButtonKind::Default, ButtonSize::Sm, !blocked) {
                    self.queue(act);
                }
                iy += 30;
            }
        }
        if self.partial_cleanup_needed() {
            iy += 8;
            let nh = wrap_h(ui.cv, PARTIAL_NOTE, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy, inner_w, nh), PARTIAL_NOTE, Font::regular(13), th::WARN);
            iy += nh + 8;
            let label = if self.setup_busy == Some(1) { "Removing..." } else { "Remove the unfinished copy" };
            if ui.button(kit::id_of("onb-partial-clean"), Rc::new(inner_x, iy, 250, 30), label, ButtonKind::Default, ButtonSize::Sm, !blocked) {
                self.queue(Act::CleanPartial);
            }
            iy += 30;
        }
        if let Some((t, color)) = self.onb_msg(1, 1, "Working. Please keep this window open.", "") {
            iy += 8;
            let mh = wrap_h(ui.cv, &t, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy, inner_w, mh), &t, Font::regular(13), color);
        }
    }

    fn paint_onb_step3(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let inner_x = x + CARD_PAD;
        let inner_w = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let chips = if self.onb_step_done(2) { vec![("Done".into(), BadgeKind::Ok)] } else { vec![step3_chip(&self.sst.tools, self.pm_status())] };
        self.paint_onb_card_head(ui, inner_x, iy, inner_w, "3. Install the tools", &chips);
        iy += 26 + 4;
        let desc = self.onb_step3_desc();
        let dh = wrap_h(ui.cv, desc, Font::regular(13), inner_w);
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, dh), desc, Font::regular(13), th::DIM);
        iy += dh + 8;
        let tools_t = self.tools_reason();
        let thh = wrap_h(ui.cv, &tools_t, Font::regular(13), inner_w);
        let tools_ok = self.sst.tools.status == ToolsStatus::Installed && self.sst.tools.verified;
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, thh), &tools_t, Font::regular(13), if tools_ok { th::OK } else { th::FG });
        iy += thh + 4;
        let pm_t = self.pm_reason();
        let phh = wrap_h(ui.cv, &pm_t, Font::regular(13), inner_w);
        let pm_ok = self.pm_status() == PresentmonStatus::Ok;
        ui.text_wrap(Rc::new(inner_x, iy, inner_w, phh), &pm_t, Font::regular(13), if pm_ok { th::OK } else { th::FG });
        iy += phh + 10;
        if let Some(note) = self.pm_perm_note() {
            let nh = wrap_h(ui.cv, note, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy, inner_w, nh), note, Font::regular(13), th::WARN);
            iy += nh + 8;
        }
        let blocked = self.running() || self.setup_busy.is_some() || self.setup_scan_busy || self._mutex.is_none();
        if tools_ok && pm_ok {
            ui.text_left(Rc::new(inner_x, iy, inner_w, 30), "Installed and verified.", Font::medium(13), th::OK);
        } else {
            let busy = self.setup_busy == Some(2);
            let label = if busy { "Working..." } else if self.tools_reinstall() { "Reinstall the tools" } else { "Install the tools" };
            if ui.button(kit::id_of("onb-install"), Rc::new(inner_x, iy, 190, 30), label, ButtonKind::Primary, ButtonSize::Sm, !blocked) {
                self.queue(Act::SetupStep(2));
            }
            let hint = "Uses the tools bundle that ships with Medusa Bench.";
            let hw = inner_w - 202;
            if hw > 40 {
                ui.text_left(Rc::new(inner_x + 202, iy, hw, 30), hint, Font::regular(12), th::FAINT);
            }
        }
        iy += 30;
        self.paint_pm_offer(ui, inner_x, &mut iy, inner_w, "onb-pm-online");
        if let Some((t, color)) = self.onb_msg(2, 2, "Working. Please keep this window open.", "") {
            let mh = wrap_h(ui.cv, &t, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(inner_x, iy + 4, inner_w, mh), &t, Font::regular(13), color);
        }
    }

    // ------------------------------------------------------- setup management

    fn mgmt_copy_desc(&self) -> String {
        let st = &self.sst.benchmark_copy;
        let home = self.host.env.user_profile.as_deref();
        match (&st.path, st.status) {
            (Some(p), CopyStatus::Ready) => format!("{} - ready to use.", pages::friendly_path(p, home)),
            (Some(p), _) => format!("{} - {}", pages::friendly_path(p, home), st.reason),
            (None, _) => st.reason.clone(),
        }
    }

    /// P1-9: height of the "First start" row in the Setup copy card (0 when the
    /// copy is not ready).
    fn copy_first_start_h(&self, ui: &Ui, inner_w: i32) -> i32 {
        if self.sst.benchmark_copy.status != CopyStatus::Ready {
            return 0;
        }
        let todo = self.copy_todo();
        let t = todo.as_ref().map_or(FIRST_START_DONE, |t| t.0);
        wrap_h(ui.cv, t, Font::regular(13), inner_w) + if todo.is_none() { 0 } else { 8 + 30 } + 8
    }

    fn copy_card_parts(&self, ui: &Ui, inner_w: i32) -> (i32, i32, i32) {
        let desc = self.mgmt_copy_desc();
        let dh = wrap_h(ui.cv, &desc, Font::regular(13), inner_w);
        let explain_h = wrap_h(ui.cv, COPY_EXPLAIN, Font::regular(13), inner_w) + 6;
        let first_h = self.copy_first_start_h(ui, inner_w);
        let partial_h = if self.partial_cleanup_needed() { 8 + wrap_h(ui.cv, PARTIAL_NOTE, Font::regular(13), inner_w) + 8 + 30 } else { 0 };
        let msg_h = self.setup_msgs[1].as_ref().map_or(0, |(_, t)| 8 + wrap_h(ui.cv, t, Font::regular(13), inner_w));
        let mut confirm_h = 0;
        if let Some(w) = &self.wiz.confirm {
            let t = format!("This deletes the benchmark copy and its saves (code {w}). Your own game install and your results are not touched.");
            confirm_h = 10 + wrap_h(ui.cv, &t, Font::regular(13), inner_w) + 8 + 36;
        }
        let rm_h = self.wiz.remove.as_ref().map_or(0, |a| 8 + wrap_h(ui.cv, &a.text, Font::regular(13), inner_w));
        let card_h = CARD_PAD + 26 + 4 + explain_h + dh + 8 + first_h + partial_h + 30 + msg_h + confirm_h + rm_h + CARD_PAD;
        (dh, confirm_h, card_h)
    }

    fn paint_copy_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let ix = x + CARD_PAD;
        let iw = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let st = &self.sst.benchmark_copy;
        let (label, kind) = match st.status {
            CopyStatus::Ready => ("Ready".to_string(), BadgeKind::Ok),
            CopyStatus::NotMarked => ("Not marked".to_string(), BadgeKind::Warn),
            CopyStatus::Missing => ("Missing".to_string(), BadgeKind::Warn),
        };
        self.paint_onb_card_head(ui, ix, iy, iw, "Benchmark copy", &[(label, kind)]);
        iy += 26 + 4;
        let eh = wrap_h(ui.cv, COPY_EXPLAIN, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, eh), COPY_EXPLAIN, Font::regular(13), th::FG);
        iy += eh + 6;
        let desc = self.mgmt_copy_desc();
        let dh = wrap_h(ui.cv, &desc, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, dh), &desc, Font::regular(13), th::DIM);
        iy += dh + 8;
        let busy = self.wiz.busy || self.running();
        let locked = self._mutex.is_none();
        if st.status == CopyStatus::Ready {
            let todo = self.copy_todo();
            let t = todo.as_ref().map_or(FIRST_START_DONE, |t| t.0);
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), if todo.is_none() { th::OK } else { th::WARN });
            iy += thh;
            if let Some((_, label, act)) = todo {
                iy += 8;
                if ui.button(kit::id_of(todo_btn(&act, "setup-copy-start", "setup-import-save")), Rc::new(ix, iy, 250, 30), label, ButtonKind::Default, ButtonSize::Sm, !busy && !locked && self.setup_busy.is_none()) {
                    self.queue(act);
                }
                iy += 30;
            }
            iy += 8;
        }
        if self.partial_cleanup_needed() {
            iy += 8;
            let nh = wrap_h(ui.cv, PARTIAL_NOTE, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), PARTIAL_NOTE, Font::regular(13), th::WARN);
            iy += nh + 8;
            let label = if self.setup_busy == Some(1) { "Removing..." } else { "Remove the unfinished copy" };
            if ui.button(kit::id_of("setup-partial-clean"), Rc::new(ix, iy, 250, 30), label, ButtonKind::Default, ButtonSize::Sm, !busy && !locked && self.setup_busy.is_none()) {
                self.queue(Act::CleanPartial);
            }
            iy += 30;
        }
        let path_ok = self.copy_path_ok();
        let mut bx = ix;
        if ui.button(kit::id_of("setup-copy-open"), Rc::new(bx, iy, 112, 30), "Open folder", ButtonKind::Default, ButtonSize::Sm, path_ok) {
            self.queue(Act::OpenCopyDir);
        }
        bx += 120;
        let can_remove = path_ok && st.status != CopyStatus::Missing && !busy && !locked;
        if ui.button(kit::id_of("setup-copy-remove"), Rc::new(bx, iy, 108, 30), "Remove...", ButtonKind::Danger, ButtonSize::Sm, can_remove) {
            self.queue(Act::WizRemove);
        }
        bx += 116;
        if st.status != CopyStatus::Ready && ui.button(kit::id_of("setup-open-onboarding"), Rc::new(bx, iy, 168, 30), "Open the setup steps", ButtonKind::Default, ButtonSize::Sm, !busy) {
            self.queue(Act::OpenOnboarding);
        }
        iy += 30;
        if let Some((ok, t)) = &self.setup_msgs[1] {
            iy += 8;
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), if *ok { th::OK } else { th::BAD });
            iy += thh;
        }
        if let Some(word) = &self.wiz.confirm {
            iy += 10;
            let t = format!("This deletes the benchmark copy and its saves (code {word}). Your own game install and your results are not touched.");
            let thh = wrap_h(ui.cv, &t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), &t, Font::regular(13), th::FG);
            iy += thh + 8;
            if ui.button(kit::id_of("setup-remove-go"), Rc::new(ix, iy, 190, 36), "Yes, delete the copy", ButtonKind::Danger, ButtonSize::Md, !busy && !locked) {
                self.queue(Act::WizRemoveGo);
            }
            if ui.button(kit::id_of("setup-remove-cancel"), Rc::new(ix + 198, iy, 140, 36), "No, keep it", ButtonKind::Default, ButtonSize::Md, !busy) {
                self.queue(Act::WizRemoveCancel);
            }
            iy += 36;
        }
        if let Some(a) = &self.wiz.remove {
            iy += 8;
            let rh = wrap_h(ui.cv, &a.text, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, rh), &a.text, Font::regular(13), if a.ok { th::OK } else { th::BAD });
        }
    }

    fn tools_card_parts(&self, ui: &Ui, inner_w: i32) -> (i32, i32) {
        let reason = self.tools_reason();
        let dh = wrap_h(ui.cv, &reason, Font::regular(13), inner_w);
        let msg_h = self.setup_msgs[2].as_ref().map_or(0, |(_, t)| if self.setup_busy == Some(2) { 0 } else { 8 + wrap_h(ui.cv, t, Font::regular(13), inner_w) });
        let busy_h = if self.setup_busy == Some(2) { 8 + wrap_h(ui.cv, "Working. Please keep this window open.", Font::regular(13), inner_w) } else { 0 };
        let card_h = CARD_PAD + 26 + 4 + dh + 8 + 30 + msg_h + busy_h + CARD_PAD;
        (dh, card_h)
    }

    fn paint_tools_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let ix = x + CARD_PAD;
        let iw = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let (label, kind) = tools_chip(&self.sst.tools);
        self.paint_onb_card_head(ui, ix, iy, iw, "Benchmark tools", &[(label, kind)]);
        iy += 26 + 4;
        let reason = self.tools_reason();
        let dh = wrap_h(ui.cv, &reason, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, dh), &reason, Font::regular(13), th::DIM);
        iy += dh + 8;
        let busy = self.wiz.busy || self.running();
        let installing = self.setup_busy == Some(2);
        let verify_label = if self.verify_busy { "Verifying..." } else { "Verify" };
        if ui.button(kit::id_of("setup-tools-verify"), Rc::new(ix, iy, 100, 30), verify_label, ButtonKind::Default, ButtonSize::Sm, !busy && !self.verify_busy && !self.setup_scan_busy) {
            self.queue(Act::SetupVerify);
        }
        if !self.sst.tools.verified {
            let label = if installing { "Working..." } else if self.tools_reinstall() { "Reinstall tools" } else { "Install tools" };
            if ui.button(kit::id_of("setup-tools-install"), Rc::new(ix + 108, iy, 132, 30), label, ButtonKind::Primary, ButtonSize::Sm, !busy && !installing && self._mutex.is_some()) {
                self.queue(Act::SetupStep(2));
            }
        }
        iy += 30;
        if installing {
            iy += 8;
            let t = "Working. Please keep this window open.";
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::WARN);
        } else if let Some((ok, t)) = &self.setup_msgs[2] {
            iy += 8;
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), if *ok { th::OK } else { th::BAD });
        }
    }

    fn paint_pm_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let ix = x + CARD_PAD;
        let iw = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        let st = self.pm_status();
        let (label, kind) = pm_chip(st);
        self.paint_onb_card_head(ui, ix, iy, iw, "Frame-time recorder (PresentMon 2.6.1)", &[(label, kind)]);
        iy += 26 + 4;
        let reason = self.pm_reason();
        let dh = wrap_h(ui.cv, &reason, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, dh), &reason, Font::regular(13), th::DIM);
        iy += dh + 8;
        if let Some(note) = self.pm_perm_note() {
            let nh = wrap_h(ui.cv, note, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(13), th::WARN);
            iy += nh + 8;
        }
        if st != PresentmonStatus::Ok {
            let busy = self.wiz.busy || self.running() || self.setup_busy.is_some();
            let installing = self.setup_busy == Some(2);
            let label = if installing { "Working..." } else { "Install" };
            if ui.button(kit::id_of("setup-pm-install"), Rc::new(ix, iy, 118, 30), label, ButtonKind::Primary, ButtonSize::Sm, !busy && self._mutex.is_some()) {
                self.queue(Act::SetupStep(2));
            }
            let hint = "Copies or installs the pinned file from the tools bundle that ships with Medusa Bench.";
            let hw = iw - 130;
            if hw > 60 {
                ui.text_left(Rc::new(ix + 130, iy, hw, 30), hint, Font::regular(12), th::FAINT);
            }
            iy += 30;
        }
        self.paint_pm_offer(ui, ix, &mut iy, iw, "setup-pm-online");
    }

    fn pm_card_h(&self, ui: &Ui, inner_w: i32) -> i32 {
        let reason = self.pm_reason();
        let dh = wrap_h(ui.cv, &reason, Font::regular(13), inner_w);
        let perm_h = self.pm_perm_note().map_or(0, |t| wrap_h(ui.cv, t, Font::regular(13), inner_w) + 8);
        let action_h = if self.pm_status() != PresentmonStatus::Ok { 30 } else { 0 };
        let offer_h = self.pm_offer_h(ui, inner_w);
        CARD_PAD + 26 + 4 + dh + 8 + perm_h + action_h + offer_h + CARD_PAD
    }

    fn runtime_rows(&self) -> Vec<RuntimeRow> {
        let home = self.host.env.user_profile.as_deref();
        let active_idx = (self.runtime_pick.selected < self.runtime_pick.items.len()).then_some(self.runtime_pick.selected);
        self.runtime_pick
            .items
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let src = self.rt_source(r);
                let detect = crate::runtime_pick::detect_only(r);
                let role = self.runtime_role(r);
                let is_runner_src = src == Source::Runner || r.launch == "run";
                let blocked = matches!(role, crate::runtime_pick::Role::Blocked(_));
                let blocked_runner = blocked && !detect && is_runner_src;
                let launchable = matches!(role, crate::runtime_pick::Role::Runner | crate::runtime_pick::Role::BenchCopy);
                let (slabel, skind) = if detect {
                    ("Detect only".to_string(), BadgeKind::Warn)
                } else if blocked_runner {
                    ("Not launchable".to_string(), BadgeKind::Warn)
                } else {
                    match mbench_detect::runtimes::status_label(r) {
                        "Pinned" => ("Pinned".to_string(), BadgeKind::Ok),
                        "Unsupported" => ("Unsupported".to_string(), BadgeKind::Bad),
                        _ => ("Untested".to_string(), BadgeKind::Warn),
                    }
                };
                let mut chips = vec![(slabel, skind)];
                if active_idx == Some(i) && !blocked && !detect {
                    chips.push(("Default".to_string(), BadgeKind::Accent));
                }
                if role == crate::runtime_pick::Role::Runner {
                    chips.push(("Runner".to_string(), BadgeKind::Neutral));
                }
                let action = if detect || blocked_runner {
                    "Not launchable".to_string()
                } else if active_idx == Some(i) && launchable {
                    "In use".to_string()
                } else if role == crate::runtime_pick::Role::Runner {
                    format!("Run with {}", r.display)
                } else if role == crate::runtime_pick::Role::BenchCopy {
                    "Use for runs".to_string()
                } else {
                    "Copy first".to_string()
                };
                let folder = pages::friendly_path(&crate::runtime_pick::root_of(&r.exe), home);
                let name = format!("{} {}", r.display, r.version.as_deref().unwrap_or("(version unknown)"));
                RuntimeRow { i, name, folder, chips, is_default: active_idx == Some(i) && launchable, action, action_enabled: launchable && active_idx != Some(i), detect_only: detect }
            })
            .collect()
    }

    fn runtime_card_h(&self, ui: &Ui, inner_w: i32) -> i32 {
        let rows = self.runtime_rows();
        let mut h = CARD_PAD + 28 + 8;
        if self.sst.runtime.default.is_stale() {
            let t = "The saved default runtime is no longer available. Use the benchmark copy instead, or pick another row.";
            h += wrap_h(ui.cv, t, Font::regular(13), inner_w) + 8 + 30 + 10;
        }
        if rows.is_empty() {
            h += wrap_h(ui.cv, self.runtime_empty_text(), Font::regular(13), inner_w) + 12;
        } else {
            h += rows.len() as i32 * 50;
        }
        let has_runner = !rows.is_empty() && self.runtime_pick.items.iter().any(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner);
        if has_runner {
            let note = "VODKA starts the game itself, so it needs no benchmark copy. Pick it here or on the benchmark page.";
            h += 8 + wrap_h(ui.cv, note, Font::regular(12), inner_w);
        }
        if rows.iter().any(|r| r.detect_only) {
            h += 6 + wrap_h(ui.cv, DETECT_NOTE, Font::regular(12), inner_w);
        }
        if !self.rt_msg.is_empty() {
            h += 6 + wrap_h(ui.cv, &self.rt_msg, Font::regular(13), inner_w);
        }
        h + CARD_PAD
    }

    fn paint_runtime_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32) {
        box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
        let ix = x + CARD_PAD;
        let iw = w - 2 * CARD_PAD;
        let mut iy = y + CARD_PAD;
        ui.text_left(Rc::new(ix, iy, iw - 140, 28), "Game installs and runners", Font::semibold(15), th::FG_TITLE);
        let scan_label = if self.setup_scan_busy { "Looking..." } else { "Scan again" };
        if ui.button(kit::id_of("setup-rescan"), Rc::new(x + w - CARD_PAD - 116, iy, 116, 28), scan_label, ButtonKind::Ghost, ButtonSize::Sm, !self.running() && !self.setup_scan_busy && self.setup_busy.is_none()) {
            self.queue(Act::SetupRescan);
        }
        iy += 28 + 8;
        let blocked = self.running() || self.setup_scan_busy || self._mutex.is_none();
        if let mbench_detect::runtimes::DefaultRuntime::Stale { .. } = &self.sst.runtime.default {
            let t = "The saved default runtime is no longer available. Use the benchmark copy instead, or pick another row.";
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::WARN);
            iy += thh + 8;
            let has_copy = self.runtime_pick.items.iter().any(|r| !crate::runtime_pick::detect_only(r) && self.rt_source(r) == Source::BenchCopy);
            if ui.button(kit::id_of("setup-use-bench-default"), Rc::new(ix, iy, 240, 30), "Use the benchmark copy instead", ButtonKind::Default, ButtonSize::Sm, has_copy && !blocked) {
                self.queue(Act::UseBenchCopyDefault);
            }
            iy += 30 + 10;
        }
        let rows = self.runtime_rows();
        let rows_any_detect = rows.iter().any(|r| r.detect_only);
        if rows.is_empty() {
            let t = self.runtime_empty_text();
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
            iy += thh + 12;
        }
        for row in rows {
            let RuntimeRow { i, name, folder, chips, is_default, action, action_enabled, .. } = row;
            let ry = iy;
            if i > 0 {
                ui.cv.fill_rect(Rc::new(ix, ry, iw, 1), th::LINE);
            }
            let open_w = 96;
            let action_w = 136;
            let action_x = ix + iw - action_w;
            let open_x = action_x - 8 - open_w;
            let left_right = open_x - 8;
            let left = Rc::new(ix, ry + 2, (left_right - ix).max(60), 46);
            let hot = !blocked && action_enabled && ui.pointer_in(left);
            if hot {
                ui.cv.fill_round_rect(left, 8.0, th::SURFACE_2);
            }
            let dot = match chips.first().map(|c| c.1) {
                Some(BadgeKind::Ok) => th::OK,
                Some(BadgeKind::Bad) => th::BAD,
                Some(BadgeKind::Warn) => th::WARN,
                _ => th::FAINT,
            };
            ui.cv.fill_round_rect(Rc::new(ix + 6, ry + 13, 8, 8), 4.0, dot);
            // Chips right-aligned in the left area.
            let mut chip_x = left_right;
            let chip_y = ry + 6;
            for (cl, ck) in chips.iter().rev() {
                let cw = badge_w(ui, cl);
                chip_x -= cw;
                ui.badge(Rc::new(chip_x, chip_y, cw, 22), cl, *ck);
                chip_x -= 6;
            }
            let tx = ix + 22;
            let name_w = (chip_x - 2 - tx).max(80);
            let role_note = match self.runtime_role(&self.runtime_pick.items[i]) {
                crate::runtime_pick::Role::Blocked(n) => Some(n.to_string()),
                _ => None,
            };
            let launchable_row = action_enabled || is_default;
            ui.text_left(Rc::new(tx, ry + 3, name_w, 22), &name, Font::medium(13), if launchable_row { th::FG_TITLE } else { th::DIM });
            let second = role_note.clone().unwrap_or_else(|| folder.clone());
            ui.text_left(Rc::new(tx, ry + 25, (left_right - tx).max(60), 20), &second, Font::regular(12), if role_note.is_some() { th::WARN } else { th::FAINT });
            if let Some(n) = &role_note {
                ui.tip(left, format!("{n} ({folder})"));
            } else if action_enabled && !blocked {
                let rid = kit::id_of(&format!("setup-rt-row-{i}"));
                ui.add_hit(rid, left, true, true);
                if ui.was_clicked(rid) {
                    self.queue(Act::RtPick(i));
                }
            }
            if ui.button(kit::id_of(&format!("setup-rt-open-{i}")), Rc::new(open_x, ry + 10, open_w, 28), "Open folder", ButtonKind::Default, ButtonSize::Sm, true) {
                self.queue(Act::RtOpen(i));
            }
            if is_default {
                ui.button(kit::id_of(&format!("setup-rt-use-{i}")), Rc::new(action_x, ry + 10, action_w, 28), "In use", ButtonKind::Default, ButtonSize::Sm, false);
            } else if action_enabled && !blocked {
                if ui.button(kit::id_of(&format!("setup-rt-use-{i}")), Rc::new(action_x, ry + 10, action_w, 28), &action, ButtonKind::Default, ButtonSize::Sm, true) {
                    self.queue(Act::RtPick(i));
                }
            } else {
                ui.button(kit::id_of(&format!("setup-rt-use-{i}")), Rc::new(action_x, ry + 10, action_w, 28), &action, ButtonKind::Default, ButtonSize::Sm, false);
            }
            iy += 50;
        }
        iy += 8;
        let any_runner = self.runtime_pick.items.iter().any(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner);
        if any_runner {
            let note = "VODKA starts the game itself, so it needs no benchmark copy. Pick it here or on the benchmark page.";
            let nh = wrap_h(ui.cv, note, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(12), th::FAINT);
            iy += nh;
        }
        if rows_any_detect {
            iy += 6;
            let dh = wrap_h(ui.cv, DETECT_NOTE, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, dh), DETECT_NOTE, Font::regular(12), th::WARN);
            iy += dh;
        }
        if !self.rt_msg.is_empty() {
            iy += 6;
            let mh = wrap_h(ui.cv, &self.rt_msg, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, mh), &self.rt_msg, Font::regular(13), th::DIM);
        }
    }

    fn adv_card_h(ui: &Ui, inner_w: i32, desc: &str, answer: Option<&str>) -> i32 {
        let dh = wrap_h(ui.cv, desc, Font::regular(13), inner_w);
        let ah = answer.map_or(0, |a| 8 + wrap_h(ui.cv, a, Font::regular(13), inner_w));
        CARD_PAD + 26 + 4 + dh + 8 + 30 + ah + CARD_PAD
    }

    fn paint_adv_head(ui: &mut Ui, ix: i32, iy: i32, iw: i32, title: &str) {
        ui.text_left(Rc::new(ix, iy, iw, 26), title, Font::semibold(15), th::FG_TITLE);
    }

    pub(super) fn view_setup_manage(&self, ui: &mut Ui, l: &Layout) {
        let cw = l.content_w();
        let total = self.mgmt_total(ui, cw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = c.y;
            let lead = "Everything the benchmark needs. Your own game install is never changed.";
            let ph = page_head(ui, c.x, y, cw, "Setup", lead);
            y += ph + 12;
            if let Some(r) = self.lock_reason() {
                let nh = wrap_h(ui.cv, r, Font::regular(12), cw);
                ui.text_wrap(Rc::new(c.x, y, cw, nh), r, Font::regular(12), th::WARN);
                y += nh + 10;
            }
            if !self.setup_note.is_empty() {
                let nh = wrap_h(ui.cv, &self.setup_note, Font::regular(13), cw);
                ui.text_wrap(Rc::new(c.x, y, cw, nh), &self.setup_note, Font::regular(13), th::DIM);
                y += nh + 10;
            } else {
                y += 2;
            }
            if self.sst.config_error.is_some() {
                let ch = self.config_card_h(ui, cw);
                self.paint_config_card(ui, c.x, y, cw, "setup-config-open");
                y += ch + 10;
            }
            // The consent card a setup step opened: the same card as on Start.
            y = self.paint_consent_card(ui, c.x, y, cw);
            let (_, _, copy_h) = self.copy_card_parts(ui, cw - 2 * CARD_PAD);
            self.paint_copy_card(ui, c.x, y, cw, copy_h);
            y += copy_h + 10;
            let (_, tools_h) = self.tools_card_parts(ui, cw - 2 * CARD_PAD);
            self.paint_tools_card(ui, c.x, y, cw, tools_h);
            y += tools_h + 10;
            let pm_h = self.pm_card_h(ui, cw - 2 * CARD_PAD);
            self.paint_pm_card(ui, c.x, y, cw, pm_h);
            y += pm_h + 10;
            let rt_h = self.runtime_card_h(ui, cw - 2 * CARD_PAD);
            self.paint_runtime_card(ui, c.x, y, cw, rt_h);
            y += rt_h + 12;
            let toggle_label = if self.manage_open { "Hide advanced tools" } else { "More setup tools..." };
            if ui.button(kit::id_of("setup-manage-toggle"), Rc::new(c.x, y, 190, 32), toggle_label, ButtonKind::Ghost, ButtonSize::Md, true) {
                self.queue(Act::ManageToggle);
            }
            y += 32 + 10;
            if self.manage_open {
                self.paint_advanced(ui, c.x, y, cw);
            }
        });
    }

    fn mgmt_total(&self, ui: &Ui, cw: i32) -> i32 {
        let mut h = 18 + line_h(26) + 2 + wrap_h(ui.cv, "Everything the benchmark needs. Your own game install is never changed.", Font::regular(13), cw) + 14;
        if let Some(r) = self.lock_reason() {
            h += wrap_h(ui.cv, r, Font::regular(12), cw) + 10;
        }
        if !self.setup_note.is_empty() {
            h += wrap_h(ui.cv, &self.setup_note, Font::regular(13), cw) + 10;
        }
        if self.sst.config_error.is_some() {
            h += self.config_card_h(ui, cw) + 10;
        }
        h += self.consent_card_h(ui, cw);
        let inner = cw - 2 * CARD_PAD;
        h += self.copy_card_parts(ui, inner).2 + 10;
        h += self.tools_card_parts(ui, inner).1 + 10;
        h += self.pm_card_h(ui, inner) + 10;
        h += self.runtime_card_h(ui, inner) + 12;
        h += 32 + 10;
        if self.manage_open {
            h += self.adv_total(ui, cw);
        }
        h + 14
    }

    fn adv_cards(&self) -> Vec<AdvCard> {
        let busy = self.wiz.busy || self.running();
        let locked = self._mutex.is_none();
        let pm_busy = self.pm_busy || self.running();
        let mut v: Vec<AdvCard> = Vec::new();
        let adopt_ans = self.wiz.adopt.as_ref().map(|a| (a.text.clone(), if a.ok { th::OK } else { th::BAD }));
        v.push(AdvCard {
            title: "Use a folder I already have",
            desc: "Pick a larp package folder to use as the benchmark copy instead of making a new one.".into(),
            answer: adopt_ans,
            button: ("Choose a folder...", Act::WizPick, !busy && !locked),
        });
        let build_ans = self.wiz.build.as_ref().map(|a| (a.text.clone(), if a.ok { th::OK } else { th::BAD }));
        v.push(AdvCard {
            title: "Game build of the benchmark copy",
            desc: "Checks that the copy holds the game build the benchmark was made for.".into(),
            answer: build_ans,
            button: ("Check again", Act::WizCheck, !busy),
        });
        let pm_ans = self.pm_answer.as_ref().map(|a| (a.text.clone(), if a.ok { th::OK } else { th::BAD }));
        v.push(AdvCard {
            title: "PresentMon check",
            desc: "Asks the tool to check the configured PresentMon file against the pinned build.".into(),
            answer: pm_ans,
            button: (if self.pm_busy { "Checking..." } else { "Check PresentMon" }, Act::WizPmCheck, !pm_busy),
        });
        let ready_ans = self.wiz.ready.as_ref().map(|a| (a.lines.join("  "), if a.ok { th::OK } else { th::BAD }));
        v.push(AdvCard {
            title: "Ready check",
            desc: "Lists the graphics card, driver and preset the benchmark sees.".into(),
            answer: ready_ans,
            button: ("Run ready check", Act::WizReady, !busy),
        });
        let rm_ans = self.wiz.remove.as_ref().map(|a| (a.text.clone(), if a.ok { th::OK } else { th::BAD }));
        v.push(AdvCard {
            title: "Remove the benchmark copy",
            desc: "Deletes only a copy that mbench made or that you adopted, after a confirm step in the Benchmark copy card above. Your own game install is never deleted.".into(),
            answer: rm_ans,
            button: ("Remove the copy...", Act::WizRemove, !busy && !locked && self.sst.benchmark_copy.status != CopyStatus::Missing),
        });
        v
    }

    fn adv_total(&self, ui: &Ui, cw: i32) -> i32 {
        let inner = cw - 2 * CARD_PAD;
        let mut h = 0;
        for card in self.adv_cards() {
            let ah = card.answer.as_ref().map(|(t, _)| t.as_str());
            h += Self::adv_card_h(ui, inner, &card.desc, ah) + 10;
        }
        h
    }

    fn paint_advanced(&self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        let mut y = y;
        let busy = self.wiz.busy || self.running();
        let inner_w = w - 2 * CARD_PAD;
        let cards = self.adv_cards();
        for card in cards {
            let AdvCard { title, desc, answer: ans, button: (btn_label, act, enabled) } = card;
            let ah = ans.as_ref().map(|(t, _)| t.as_str());
            let confirm_word = if matches!(act, Act::WizRemove) { self.wiz.confirm.clone() } else { None };
            let confirm_text = confirm_word.as_ref().map(|w| format!("This deletes the benchmark copy and its saves (code {w}). Your own game install and your results are not touched."));
            let extra = confirm_text.as_ref().map_or(0, |t| 8 + wrap_h(ui.cv, t, Font::regular(13), inner_w) + 8 + 36);
            let h = Self::adv_card_h(ui, inner_w, &desc, ah) + extra;
            box_panel(ui, Rc::new(x, y, w, h), th::SURFACE, th::LINE);
            let ix = x + CARD_PAD;
            let mut iy = y + CARD_PAD;
            Self::paint_adv_head(ui, ix, iy, inner_w, title);
            iy += 26 + 4;
            let dh = wrap_h(ui.cv, &desc, Font::regular(13), inner_w);
            ui.text_wrap(Rc::new(ix, iy, inner_w, dh), &desc, Font::regular(13), th::DIM);
            iy += dh + 8;
            let id = format!("adv-{}", act_id(&act));
            if ui.button(kit::id_of(&id), Rc::new(ix, iy, 190, 30), btn_label, ButtonKind::Default, ButtonSize::Sm, enabled) {
                self.queue(act);
            }
            iy += 30;
            if let Some(t) = &confirm_text {
                iy += 8;
                let thh = wrap_h(ui.cv, t, Font::regular(13), inner_w);
                ui.text_wrap(Rc::new(ix, iy, inner_w, thh), t, Font::regular(13), th::FG);
                iy += thh + 8;
                if ui.button(kit::id_of("adv-confirm-go"), Rc::new(ix, iy, 190, 36), "Yes, delete the copy", ButtonKind::Danger, ButtonSize::Md, !busy && self._mutex.is_some()) {
                    self.queue(Act::WizRemoveGo);
                }
                if ui.button(kit::id_of("adv-confirm-cancel"), Rc::new(ix + 198, iy, 140, 36), "No, keep it", ButtonKind::Default, ButtonSize::Md, !busy) {
                    self.queue(Act::WizRemoveCancel);
                }
                iy += 36;
            }
            if let Some((t, color)) = ans {
                if !t.is_empty() {
                    iy += 8;
                    let thh = wrap_h(ui.cv, &t, Font::regular(13), inner_w);
                    ui.text_wrap(Rc::new(ix, iy, inner_w, thh), &t, Font::regular(13), color);
                }
            }
            y += h + 10;
        }
    }
}

fn act_id(a: &Act) -> &'static str {
    match a {
        Act::WizPick => "wiz-pick",
        Act::WizCheck => "wiz-check",
        Act::WizPmCheck => "wiz-pm",
        Act::WizReady => "wiz-ready",
        Act::WizRemove => "wiz-remove",
        _ => "other",
    }
}

#[cfg(test)]
mod step3_tests {
    use super::*;

    fn tools(status: ToolsStatus) -> ToolsState {
        ToolsState { status, verified: status == ToolsStatus::Installed, reason: String::new(), problems: Vec::new() }
    }

    #[test]
    fn setup_step3_shows_one_state_for_the_tools() {
        let chip = |s, p| step3_chip(&tools(s), p).0;
        assert_eq!(chip(ToolsStatus::OutOfDate, PresentmonStatus::Ok), "Out of date");
        assert_eq!(chip(ToolsStatus::Installed, PresentmonStatus::Ok), "Installed");
        assert_eq!(chip(ToolsStatus::Installed, PresentmonStatus::Missing), "Missing");
        assert_eq!(chip(ToolsStatus::Installed, PresentmonStatus::Unknown), "Checking");
        assert_eq!(chip(ToolsStatus::OutOfDate, PresentmonStatus::Wrong), "Wrong file");
        assert_eq!(chip(ToolsStatus::Tampered, PresentmonStatus::Missing), "Changed");
        assert_eq!(chip(ToolsStatus::Missing, PresentmonStatus::Missing), "Missing");
    }
}
