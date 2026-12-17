// SPDX-License-Identifier: GPL-3.0-or-later
//! S-TESTER-UI: the consent card on the Start screen ("Use this runtime").
//! What it says comes from `consent::Card` and the error catalogue only.

use super::components::*;
use super::*;
use crate::gfx::Font;
use crate::kit::{self, ButtonKind, ButtonSize, Ui};
use crate::theme as th;
use crate::theme::Rc;

const BTN_H: i32 = 36;

fn line_font(t: &str) -> Font {
    if t.starts_with("Runtime code: ") {
        Font::semibold(14)
    } else if t.starts_with("  ") {
        Font::regular(12)
    } else {
        Font::regular(13)
    }
}

fn line_color(kind: u8) -> u32 {
    match kind {
        1 => th::DIM,
        2 => th::OK,
        3 => th::WARN,
        _ => th::FG,
    }
}

impl App {
    /// True when the consent card is painted (never during a run).
    pub(super) fn consent_visible(&self) -> bool {
        self.consent.is_some() && !self.running()
    }

    /// The card's buttons: Use this runtime (only while a code is shown and not
    /// accepted), Check again (when no step runs and nothing is accepted), and
    /// Recover for a refusal whose entry offers it.
    fn consent_buttons(&self) -> Vec<(&'static str, &'static str, Act, bool, i32)> {
        let Some(card) = self.consent.as_ref() else { return Vec::new() };
        let mut v = Vec::new();
        if card.can_accept() {
            v.push(("consent-use", "Use this runtime", Act::ConsentUse, true, 176));
        }
        if !card.accepted() {
            v.push(("consent-check", "Check again", Act::ConsentCheck, !card.busy(), 128));
        }
        if let consent::Phase::Refused { code } = &card.phase {
            if errors::lookup(code).recover {
                v.push(("consent-recover", "Recover after an interrupted run", Act::Recover, !self.recovering && self._mutex.is_some(), 282));
            }
        }
        v
    }

    pub(super) fn consent_card_h(&self, ui: &Ui, sw: i32) -> i32 {
        let Some(card) = self.consent.as_ref().filter(|_| self.consent_visible()) else { return 0 };
        let inner = sw - 32;
        let mut h = 16 + 26 + 4;
        for (t, _) in card.lines() {
            h += wrap_h(ui.cv, &t, line_font(&t), inner) + 6;
        }
        if !self.consent_buttons().is_empty() {
            h += 6 + BTN_H;
        }
        h + 16 + 12
    }

    /// Paint the card at `y`; returns the next free `y`.
    pub(super) fn paint_consent_card(&self, ui: &mut Ui, x: i32, y: i32, w: i32) -> i32 {
        let Some(card) = self.consent.as_ref().filter(|_| self.consent_visible()) else { return y };
        let h = self.consent_card_h(ui, w) - 12;
        let border = match card.phase {
            consent::Phase::Refused { .. } | consent::Phase::Failed => th::BAD,
            _ if card.accepted() => th::OK,
            _ => th::ACCENT,
        };
        card_box(ui, Rc::new(x, y, w, h), th::SURFACE, border);
        let (ix, iw) = (x + 16, w - 32);
        let mut iy = y + 16;
        ui.text_left(Rc::new(ix, iy, iw, 26), card.title(), Font::semibold(15), th::FG);
        iy += 26 + 4;
        for (t, kind) in card.lines() {
            let f = line_font(&t);
            let lh = wrap_h(ui.cv, &t, f, iw);
            ui.text_wrap(Rc::new(ix, iy, iw, lh), &t, f, line_color(kind));
            iy += lh + 6;
        }
        let mut bx = ix;
        let buttons = self.consent_buttons();
        if !buttons.is_empty() {
            iy += 6;
        }
        for (id, label, act, enabled, bw) in buttons {
            let kind = if matches!(act, Act::ConsentUse) { ButtonKind::Primary } else { ButtonKind::Default };
            if ui.button(kit::id_of(id), Rc::new(bx, iy, bw, BTN_H), label, kind, ButtonSize::Md, enabled && !self.running()) {
                self.queue(act);
            }
            bx += bw + 8;
        }
        y + h + 12
    }
}
