// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared drawing helpers for the new shell screens (P2a): measured text
//! helpers, card/banner boxes, badge sizing, real card-art drawing and the
//! header/footer/chrome. All coordinates are logical pixels inside the
//! scroll area or the fixed chrome passed in by the caller.

use super::*;
use crate::gfx::{Canvas, Font, HAlign, TextOpts};
use crate::kit::{self, BannerKind, ButtonKind, ButtonSize, Ui};
use crate::shell::{Dest, Layout};
use crate::theme as th;
use crate::theme::Rc;
use std::cell::RefCell;
use std::collections::HashMap;

/// A safe one-line text height for a font of `px` logical pixels.
pub(super) fn line_h(px: u16) -> i32 {
    (px as i32 * 3 / 2 + 4).max(18)
}

/// Wrapped text height (with a small safety margin) at width `w`.
pub(super) fn wrap_h(cv: &Canvas, s: &str, font: Font, w: i32) -> i32 {
    if s.is_empty() || w <= 0 {
        return 0;
    }
    cv.measure_wrapped(s, font, w as f32).1.ceil() as i32 + 4
}

/// Width of a badge that holds `label` without trimming.
pub(super) fn badge_w(ui: &Ui, label: &str) -> i32 {
    ui.measure(label, Font::medium(12)).0.ceil() as i32 + 18
}

/// A rounded card box (surface fill, optional hairline border).
pub(super) fn card_box(ui: &mut Ui, r: Rc, fill: u32, border: u32) {
    ui.cv.fill_round_rect(r, th::R_CARD as f32, fill);
    if border != fill {
        ui.cv.stroke_round_rect(r, th::R_CARD as f32, border, 1.0);
    }
}

/// A wrapped banner card (text never trimmed). Returns its height.
pub(super) fn banner_box(ui: &mut Ui, x: i32, y: i32, w: i32, kind: BannerKind, text: &str) -> i32 {
    let font = Font::medium(13);
    let th_ = wrap_h(ui.cv, text, font, (w - 30).max(40));
    let h = (th_ + 16).max(40);
    let (bg, bar) = match kind {
        BannerKind::Info => (th::SURFACE, th::ACCENT),
        BannerKind::Ok => (th::OK_SOFT, th::OK),
        BannerKind::Warn => (th::WARN_SOFT, th::WARN),
        BannerKind::Bad => (th::BAD_SOFT, th::BAD),
    };
    let r = Rc::new(x, y, w, h);
    ui.cv.fill_round_rect(r, th::R_UI as f32, bg);
    if matches!(kind, BannerKind::Info) {
        ui.cv.stroke_round_rect(r, th::R_UI as f32, th::LINE, 1.0);
    }
    ui.cv.fill_round_rect(Rc::new(x + 1, y + 3, 3, h - 6), 1.5, bar);
    ui.text_wrap(Rc::new(x + 16, y + 8, (w - 30).max(20), (h - 16).max(16)), text, font, th::FG);
    h
}

/// Wraps items of widths `widths` into rows inside `max_w`. Returns each
/// item's offset from (0, 0) and the total height (rows of `row_h`).
pub(super) fn flow(w: &[i32], max_w: i32, gap_x: i32, gap_y: i32, row_h: i32) -> (Vec<(i32, i32)>, i32) {
    let mut out = Vec::with_capacity(w.len());
    let (mut x, mut y, mut rows) = (0, 0, 1);
    for (i, &iw) in w.iter().enumerate() {
        if i > 0 && x + iw > max_w && x > 0 {
            x = 0;
            y += row_h + gap_y;
            rows += 1;
        }
        out.push((x, y));
        x += iw + gap_x;
    }
    if w.is_empty() {
        rows = 0;
    }
    let total = if rows == 0 { 0 } else { rows * row_h + (rows - 1) * gap_y };
    (out, total)
}

// ----------------------------------------------------------- real card art

thread_local! {
    static ART_BGRA: RefCell<HashMap<usize, Vec<u8>>> = RefCell::new(HashMap::new());
}

/// Draws one embedded 480x270 BGR capture into `dst`, converting to BGRA once
/// and caching the converted buffer and the Direct2D bitmap.
pub(super) fn draw_art(cv: &mut Canvas, art: thumb::Art, dst: Rc) {
    if art.w == 0 || art.h == 0 || art.bytes.len() != (art.w as usize) * (art.h as usize) * 3 {
        return;
    }
    let key = art.bytes.as_ptr() as usize;
    ART_BGRA.with(|cell| {
        let mut map = cell.borrow_mut();
        let buf = map.entry(key).or_insert_with(|| {
            let mut v = Vec::with_capacity((art.w as usize) * (art.h as usize) * 4);
            for p in art.bytes.as_chunks::<3>().0 {
                v.extend_from_slice(&[p[0], p[1], p[2], 0xFF]);
            }
            v
        });
        let id = gfx::ImageId(0x1000_0000_0000_0000u64 | (key as u64));
        cv.image_cached(id, gfx::RectF::from_rc(dst), buf, art.w, art.h);
    });
}

/// Draws card art cropped to fill `dst` without distorting its 16:9 aspect
/// (the extra width or height is clipped, centred).
pub(super) fn draw_art_cover(ui: &mut Ui, art: thumb::Art, dst: Rc) {
    if dst.w <= 0 || dst.h <= 0 {
        return;
    }
    let ratio = art.w as f32 / art.h.max(1) as f32;
    let (dw, dh) = (dst.w as f32, dst.h as f32);
    let (full_w, full_h) = if dw / dh > ratio { (dw, dw / ratio) } else { (dh * ratio, dh) };
    let ox = dst.x as f32 + (dw - full_w) / 2.0;
    let oy = dst.y as f32 + (dh - full_h) / 2.0;
    ui.push_clip(dst);
    draw_art(ui.cv, art, Rc::new(ox.round() as i32, oy.round() as i32, full_w.ceil() as i32, full_h.ceil() as i32));
    ui.pop_clip();
}

// --------------------------------------------------------------- page bits

/// Page title and optional sub line; returns the height used.
pub(super) fn page_head(ui: &mut Ui, x: i32, y: i32, w: i32, title: &str, sub: &str) -> i32 {
    let title_h = line_h(26);
    ui.text_left(Rc::new(x, y, w, title_h), title, Font::semibold(26), th::FG_TITLE);
    let mut h = title_h;
    if !sub.is_empty() {
        let sh = wrap_h(ui.cv, sub, Font::regular(13), w);
        ui.text_wrap(Rc::new(x, y + h + 2, w, sh), sub, Font::regular(13), th::DIM);
        h += 2 + sh;
    }
    h
}

pub(super) fn label_box(ui: &mut Ui, x: i32, y: i32, w: i32, h: i32, s: &str, color: u32) {
    ui.text_left(Rc::new(x, y, w, h), s, Font::semibold(12), color);
}

/// One labelled fact: "Elapsed  4:12" drawn inline; returns width used.
pub(super) fn fact_w(ui: &Ui, label: &str, value: &str) -> i32 {
    let lw = ui.measure(label, Font::regular(13)).0.ceil() as i32;
    let vw = ui.measure(value, Font::semibold(13)).0.ceil() as i32;
    lw + 6 + vw
}

pub(super) fn fact_at(ui: &mut Ui, x: i32, y: i32, label: &str, value: &str) {
    let lw = ui.measure(label, Font::regular(13)).0.ceil() as i32;
    let vw = ui.measure(value, Font::semibold(13)).0.ceil() as i32;
    let h = line_h(13);
    ui.text_left(Rc::new(x, y, lw + 2, h), label, Font::regular(13), th::DIM);
    ui.text_left(Rc::new(x + lw + 6, y, vw + 2, h), value, Font::semibold(13), th::FG);
}

impl App {
    /// g5: plain warning shown in History and Compare when run folders were
    /// skipped (missing/damaged record); includes its bottom gap.
    pub(super) fn skipped_notice_h(&self, ui: &Ui, w: i32) -> i32 {
        if self.hist_skipped == 0 {
            return 0;
        }
        let t = self.skipped_notice_text();
        let inner = (w - 32).max(80);
        16 + wrap_h(ui.cv, &t, Font::regular(13), inner) + 10 + 32 + 16 + 12
    }

    pub(super) fn skipped_notice_text(&self) -> String {
        let n = self.hist_skipped;
        if n == 1 {
            "1 run folder could not be read (missing or damaged run record) and is not listed. Open the run data folder to see what is there.".to_string()
        } else {
            format!("{n} run folders could not be read (missing or damaged run record) and are not listed. Open the run data folder to see what is there.")
        }
    }

    pub(super) fn paint_skipped_notice(&self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        if self.hist_skipped == 0 {
            return;
        }
        let h = self.skipped_notice_h(ui, w) - 12;
        card_box(ui, Rc::new(x, y, w, h), th::SURFACE, th::WARN);
        ui.record_container(Rc::new(x, y, w, h), "history-skipped");
        let ix = x + 16;
        let iw = (w - 32).max(80);
        let mut iy = y + 16;
        let t = self.skipped_notice_text();
        let th_ = wrap_h(ui.cv, &t, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, th_), &t, Font::regular(13), th::FG);
        iy += th_ + 10;
        if ui.button(kit::id_of("hist-skipped-open"), Rc::new(ix, iy, 176, 32), "Open run data folder", ButtonKind::Default, ButtonSize::Sm, true) {
            self.queue(Act::OpenRuns);
        }
    }

    /// P4: the plain folder-action failure note (`result_note`, e.g. "Could not
    /// open the results folder.") on History and Compare too; includes its gap.
    pub(super) fn result_note_h(&self, ui: &Ui, w: i32) -> i32 {
        if self.result_note.is_empty() {
            return 0;
        }
        8 + wrap_h(ui.cv, &self.result_note, Font::regular(12), w)
    }

    pub(super) fn paint_result_note(&self, ui: &mut Ui, x: i32, y: i32, w: i32) -> i32 {
        if self.result_note.is_empty() {
            return 0;
        }
        let nh = wrap_h(ui.cv, &self.result_note, Font::regular(12), w);
        ui.text_wrap(Rc::new(x, y + 8, w, nh), &self.result_note, Font::regular(12), th::DIM);
        8 + nh
    }

    pub(super) fn paint_header(&self, ui: &mut Ui, l: &Layout) {
        ui.cv.fill_rect(Rc::new(0, 0, l.client.w, l.header.h), th::BG);
        ui.cv.fill_rect(Rc::new(0, l.header.bottom() - 1, l.client.w, 1), th::LINE);
        self.logo(ui.cv, l.logo);
        ui.text_left(Rc::new(l.brand.x, l.brand.y, l.brand.w, l.brand.h), "Medusa Bench", Font::semibold(15), th::FG_TITLE);
        for d in Dest::ALL {
            let r = l.nav[d.index()];
            let id = kit::id_of(&format!("nav-{}", d.label().to_lowercase()));
            let kind = if self.dest == d { ButtonKind::Default } else { ButtonKind::Ghost };
            if ui.button(id, r, d.label(), kind, ButtonSize::Md, true) {
                self.queue(Act::Nav(d));
            }
        }
    }

    /// What the footer summary says for the current start options.
    pub(super) fn footer_summary(&self) -> String {
        let mode = if self.setup.my_settings { "My settings" } else { "Fixed preset" };
        let test = match self.selected_choice() {
            Some(c) => c.title().to_string(),
            None => "no test".into(),
        };
        format!("{mode} - {test}")
    }

    pub(super) fn paint_footer(&self, ui: &mut Ui, l: &Layout) {
        ui.cv.fill_rect(l.footer, th::BG_SUNKEN);
        ui.cv.fill_rect(Rc::new(l.footer.x, l.footer.y, l.footer.w, 1), th::LINE);
        let ver = format!("Medusa Bench v{}", env!("CARGO_PKG_VERSION"));
        ui.text_left(l.foot_version, &ver, Font::regular(12), th::FAINT);
        // The update notice sits right beside the version (bottom left) and
        // takes the summary's place while there is something to say.
        let n = self.update_notice();
        if n.phase == crate::update_notice::Phase::Hidden {
            ui.text_left(l.foot_summary, &self.footer_summary(), Font::regular(12), th::FAINT);
        } else {
            self.paint_update_notice(ui, l.foot_summary, &n);
        }
        if self.running() {
            let r = l.foot_status;
            let (pct, stage, eta) = match self.view.as_ref() {
                Some(v) => (v.overall_pct, v.stage_text.clone(), v.eta.clone()),
                None => (0, "Starting the game".to_string(), "--".to_string()),
            };
            let eta_w = 84.min(r.w / 3);
            let pct_w = 40;
            let bar_w = 96.min((r.w / 3).max(40));
            let eta_r = Rc::new(r.right() - eta_w, r.y, eta_w, r.h);
            let pct_r = Rc::new(eta_r.x - pct_w - 4, r.y, pct_w, r.h);
            let bar_r = Rc::new((pct_r.x - bar_w - 8).max(r.x), r.y + (r.h - 6) / 2, bar_w, 6);
            let stage_w = (bar_r.x - 8 - r.x).max(0);
            if stage_w > 0 {
                ui.text_left(Rc::new(r.x, r.y, stage_w, r.h), &stage, Font::regular(12), th::FG);
            }
            ui.progress(bar_r, f64::from(pct) / 100.0);
            ui.text_right(pct_r, &format!("{pct}%"), Font::medium(12), th::FG);
            ui.text_right(eta_r, &format!("ETA {eta}"), Font::regular(12), th::DIM);
        } else {
            ui.text_right(l.foot_status, "Idle", Font::regular(12), th::DIM);
        }
    }

    /// The bottom-left update notice: a small dot, the short words (the
    /// detail sentence as their tooltip) and the one button.
    fn paint_update_notice(&self, ui: &mut Ui, r: Rc, n: &crate::update_notice::Notice) {
        use crate::update_notice::Phase;
        let (dot, color) = match n.phase {
            Phase::Available | Phase::Ready => (Some(th::ACCENT), th::FG),
            Phase::Downloading | Phase::Restarting => (Some(th::DIM), th::FG),
            Phase::Failed => (Some(th::BAD), th::FG),
            Phase::Updated => (Some(th::OK), th::DIM),
            Phase::Manual => (Some(th::ACCENT), th::FG),
            Phase::Off | Phase::Hidden => (None, th::FAINT),
        };
        let mut x = r.x;
        if let Some(c) = dot {
            ui.cv.fill_round_rect(Rc::new(x, r.y + r.h / 2 - 3, 6, 6), 3.0, c);
            x += 12;
        }
        let font = Font::medium(12);
        let tw = (ui.measure(&n.text, font).0.ceil() as i32 + 4).min((r.right() - x).max(0));
        let tr = Rc::new(x, r.y, tw, r.h);
        ui.text_left(tr, &n.text, font, color);
        if !n.detail.is_empty() {
            ui.tip(tr, n.detail.clone());
        }
        x += tw + 10;
        if let Some((id, label, action)) = n.button {
            let bw = (ui.measure(label, Font::medium(12)).0.ceil() as i32 + 24).min((r.right() - x).max(0));
            let kind = if matches!(action, crate::update_notice::Action::OpenReleases) { ButtonKind::Default } else { ButtonKind::Primary };
            if bw > 0 && ui.button(kit::id_of(id), Rc::new(x, r.y + (r.h - 24) / 2, bw, 24), label, kind, ButtonSize::Sm, true) {
                self.queue(super::views_system::notice_act(action));
            }
        }
    }

    /// Tooltip under the pointer from the kit's tip registry (drawn after the
    /// frame, outside the audit text list).
    pub(super) fn paint_tooltip(&self, cv: &mut Canvas, client: Rc, pointer: (i32, i32), tips: &[(Rc, String)]) {
        if pointer.0 < 0 || pointer.1 < 0 {
            return;
        }
        let Some(text) = tips.iter().rev().find(|(r, _)| r.contains(pointer.0, pointer.1)).map(|t| t.1.clone()) else { return };
        let w = 320.min((client.w - 16).max(120));
        let font = Font::regular(13);
        let h = wrap_h(cv, &text, font, w - 24).max(20) + 16;
        let mut x = pointer.0 + 14;
        if x + w > client.right() - 4 {
            x = pointer.0 - w - 12;
        }
        let x = x.max(4);
        let mut y = pointer.1 + 22;
        if y + h > client.bottom() - 4 {
            y = pointer.1 - h - 10;
        }
        let y = y.max(4);
        let r = Rc::new(x, y, w, h);
        cv.fill_round_rect(r, 8.0, th::SURFACE_2);
        cv.stroke_round_rect(r, 8.0, th::ACCENT_HI, 1.0);
        cv.draw_text(Rc::new(x + 12, y + 8, w - 24, h - 16), &text, font, th::FG, TextOpts::WRAP);
    }

}

/// Draws table cells (same geometry as the kit's table row) with no hit area.
pub(super) fn paint_cells(ui: &mut Ui, rect: Rc, cells: &[kit::Cell]) {
    let mut x = rect.x + 12;
    for cell in cells {
        if cell.width <= 0 {
            continue;
        }
        let cr = Rc::new(x + 4, rect.y, (cell.width - 8).max(0), rect.h);
        let opts = match cell.align {
            HAlign::Left => TextOpts::LEFT,
            HAlign::Center => TextOpts::CENTER,
            HAlign::Right => TextOpts::RIGHT,
        };
        ui.text(cr, cell.text, cell.font, cell.color, opts);
        x += cell.width;
    }
}

/// One column of a table header: label, width, align and optional tooltip.
pub(super) struct HeadCol<'a> {
    pub label: &'a str,
    pub width: i32,
    pub align: HAlign,
    pub tip: &'a str,
}

/// Draws a table header row (small caps-like label) and registers tooltips.
pub(super) fn paint_header(ui: &mut Ui, rect: Rc, cols: &[HeadCol]) {
    let mut x = rect.x + 12;
    for c in cols {
        let cr = Rc::new(x + 4, rect.y, (c.width - 8).max(0), rect.h);
        let opts = match c.align {
            HAlign::Left => TextOpts::LEFT,
            HAlign::Center => TextOpts::CENTER,
            HAlign::Right => TextOpts::RIGHT,
        };
        ui.text(cr, c.label, Font::medium(12), th::FAINT, opts);
        if !c.tip.is_empty() {
            ui.tip(cr, c.tip);
        }
        x += c.width;
    }
}

/// Maps a raw scene table name to a short display name (plain, no spoilers).
pub(super) fn scene_display(raw: &str, index: u32) -> String {
    let key: String = raw.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    let name = match key.as_str() {
        "sanity-spin" | "check" => "Check",
        "flight-hwy" | "flight-highway" => "Flight 1",
        "flight-city-entry" => "Flight 2",
        "flight-low-square" => "Flight 3",
        "drive" => "Drive",
        "drive-highway-fast" => "Fast drive",
        "drive-city" => "City drive",
        "combat" | "fx-port" | "close-explosions" => "Close explosions",
        "city-pan-1" => "City 1",
        "city-pan-3" => "City 2",
        "city-telephoto" => "City 3",
        "night-pan-1" => "Night city 1",
        "night-pan-3" => "Night city 2",
        "night-city-telephoto" => "Night city 3",
        "vista-static" => "Vista",
        "vista-spin" => "Spin",
        "town-dolly" => "Town",
        "road-flight" => "Road",
        "city-traffic" => "City traffic",
        "city-heavy" => "City heavy",
        "pan" | "dolly" | "flight" => {
            return match key.as_str() {
                "pan" => "Pan".to_string(),
                "dolly" => "Dolly".to_string(),
                _ => "Flight".to_string(),
            }
        }
        _ => return format!("Scene {}", index + 1),
    };
    name.to_string()
}

/// Pretty name for a scene table key in the running heading (unknown keys stay raw).
pub(super) fn scene_heading_name(raw: &str) -> String {
    let key: String = raw.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    match key.as_str() {
        "sanity-spin" => "Check".into(),
        "flight-hwy" | "flight-highway" => "Flight 1".into(),
        "flight-city-entry" => "Flight 2".into(),
        "flight-low-square" => "Flight 3".into(),
        "drive" => "Drive".into(),
        "drive-highway-fast" => "Fast drive".into(),
        "drive-city" => "City drive".into(),
        "combat" | "fx-port" | "close-explosions" => "Close explosions".into(),
        "city-pan-1" => "City 1".into(),
        "city-pan-3" => "City 2".into(),
        "city-telephoto" => "City 3".into(),
        "night-pan-1" => "Night city 1".into(),
        "night-pan-3" => "Night city 2".into(),
        "night-city-telephoto" => "Night city 3".into(),
        "vista-static" => "Vista".into(),
        "vista-spin" => "Spin".into(),
        "town-dolly" => "Town".into(),
        "road-flight" => "Road".into(),
        "city-traffic" => "City traffic".into(),
        "city-heavy" => "City heavy".into(),
        "pan" => "Pan".into(),
        "dolly" => "Dolly".into(),
        "flight" => "Flight".into(),
        _ => raw.trim().to_string(),
    }
}
