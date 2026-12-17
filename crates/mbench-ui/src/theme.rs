// SPDX-License-Identifier: GPL-3.0-or-later
//! Look and layout of the launcher: colours, type sizes, and the rectangles of
//! every screen in logical pixels (96 dpi). The window code multiplies by the
//! DPI scale; nothing here touches Win32, so the layout math is tested.

pub const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    (r & 0xFF) | ((g & 0xFF) << 8) | ((b & 0xFF) << 16)
}

/// The same colour with an alpha byte in bits 24..31 (0 means opaque).
pub const fn tint(color: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (color & 0x00FF_FFFF)
}

// Site palette tokens (docs/UI-DESIGN-RULES.md, site/public/style.css).
pub const BG: u32 = rgb(0x0D, 0x0C, 0x0B);
pub const BG_SUNKEN: u32 = rgb(0x08, 0x07, 0x07);
pub const SURFACE: u32 = rgb(0x15, 0x13, 0x12);
pub const SURFACE_2: u32 = rgb(0x1D, 0x1A, 0x18);
pub const SURFACE_3: u32 = rgb(0x28, 0x24, 0x1F);
pub const LINE: u32 = rgb(0x25, 0x21, 0x1E);
pub const LINE_STRONG: u32 = rgb(0x36, 0x31, 0x2C);
pub const GRID: u32 = rgb(0x22, 0x1F, 0x1C);
pub const FG_TITLE: u32 = rgb(0xFA, 0xF6, 0xF1);
pub const FG: u32 = rgb(0xE7, 0xE1, 0xDA);
pub const DIM: u32 = rgb(0xAB, 0xA3, 0x9A);
pub const FAINT: u32 = rgb(0x8D, 0x85, 0x7C);
pub const ACCENT: u32 = rgb(0xFF, 0x7A, 0x4D);
pub const ACCENT_HI: u32 = rgb(0xFF, 0x9A, 0x76);
pub const ACCENT_INK: u32 = rgb(0x1E, 0x0C, 0x05);
pub const SAND: u32 = rgb(0xCD, 0xBF, 0xAE);
pub const PINK: u32 = rgb(0xF2, 0x63, 0x8C);
pub const OK: u32 = rgb(0x52, 0xC0, 0x8A);
pub const WARN: u32 = rgb(0xE9, 0xB1, 0x4C);
pub const BAD: u32 = rgb(0xF0, 0x66, 0x5F);
pub const GOLD: u32 = rgb(0xD9, 0xBC, 0x66);

/// Soft tinted backgrounds behind badges and banners (12 to 13 percent alpha).
pub const ACCENT_SOFT: u32 = tint(ACCENT, 33);
pub const OK_SOFT: u32 = tint(OK, 31);
pub const WARN_SOFT: u32 = tint(WARN, 33);
pub const BAD_SOFT: u32 = tint(BAD, 31);
pub const GOLD_SOFT: u32 = tint(GOLD, 33);

pub const BASE_W: i32 = 1120;
pub const BASE_H: i32 = 800;
/// The bottom bar (version, updates, run progress) across the whole window.
pub const BAR_H: i32 = 40;
pub const BAR: Rc = Rc::new(0, BASE_H - BAR_H, BASE_W, BAR_H);
pub const SIDEBAR_W: i32 = 190;
pub const PAD: i32 = 24;
pub const GAP: i32 = 16;
/// Corner radii: sm 6 (badges, pills), ui 8 (buttons, inputs), card 12 (cards).
pub const R_SM: i32 = 6;
pub const R_UI: i32 = 8;
pub const R_CARD: i32 = 12;
pub const RADIUS: i32 = R_CARD;
/// Spacing scale on the 4 px grid.
pub const S1: i32 = 4;
pub const S2: i32 = 8;
pub const S3: i32 = 12;
pub const S4: i32 = 16;
pub const S5: i32 = 20;
pub const S6: i32 = 24;
pub const S8: i32 = 32;
pub const S10: i32 = 40;
pub const S12: i32 = 48;
/// Logo in the sidebar header (logical px), centred in the sidebar.
pub const LOGO: Rc = Rc::new(20, 12, 150, 150);

/// Type scale in logical pixels (site tokens xs through 3xl).
pub const FS_XS: f32 = 12.0;
pub const FS_SM: f32 = 13.0;
pub const FS_BASE: f32 = 14.0;
pub const FS_MD: f32 = 15.0;
pub const FS_LG: f32 = 18.0;
pub const FS_XL: f32 = 22.0;
pub const FS_2XL: f32 = 28.0;
pub const FS_3XL: f32 = 40.0;
/// Weights: body 400, labels/buttons/numbers 500, headings 600.
pub const W_REGULAR: u16 = 400;
pub const W_MEDIUM: u16 = 500;
pub const W_SEMIBOLD: u16 = 600;

/// Slots used by the ported launcher screens: title, score, stage, heading, body, small.
pub const SZ_TITLE: f32 = FS_2XL;
pub const SZ_SCORE: f32 = FS_3XL;
pub const SZ_BIG: f32 = FS_2XL;
pub const SZ_HEAD: f32 = FS_MD;
pub const SZ_BODY: f32 = FS_BASE;
pub const SZ_SMALL: f32 = FS_XS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rc {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rc {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rc {
        Rc { x, y, w, h }
    }
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn inset(&self, d: i32) -> Rc {
        Rc::new(self.x + d, self.y + d, (self.w - 2 * d).max(0), (self.h - 2 * d).max(0))
    }
    /// The part of `self` inside `o`.
    pub fn clip(&self, o: &Rc) -> Rc {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rc::new(x, y, (self.right().min(o.right()) - x).max(0), (self.bottom().min(o.bottom()) - y).max(0))
    }
    pub fn within(&self, outer: &Rc) -> bool {
        self.x >= outer.x && self.y >= outer.y && self.right() <= outer.right() && self.bottom() <= outer.bottom()
    }
    pub fn overlaps(&self, o: &Rc) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    /// The same rectangle at a DPI scale (rounded per edge so neighbours stay flush).
    pub fn scaled(&self, s: f64) -> Rc {
        let e = |v: i32| (f64::from(v) * s).round() as i32;
        Rc::new(e(self.x), e(self.y), e(self.right()) - e(self.x), e(self.bottom()) - e(self.y))
    }
}

pub const WINDOW: Rc = Rc::new(0, 0, BASE_W, BASE_H);
/// Everything right of the sidebar, without padding.
pub const CONTENT: Rc = Rc::new(SIDEBAR_W, 0, BASE_W - SIDEBAR_W, BASE_H);

/// The page area (content minus padding).
pub fn page() -> Rc {
    CONTENT.inset(PAD)
}

pub const NAV_LABELS: [&str; 11] = ["Home", "Results", "Details", "History", "Compare", "Sweep", "Logs", "System", "Runtimes", "Game", "Installs"];

/// Sidebar navigation buttons, top to bottom: a 40 px rhythm, with one extra gap before the tools group.
pub fn nav() -> [Rc; 11] {
    let mut v = [Rc::new(0, 0, 0, 0); 11];
    for (i, r) in v.iter_mut().enumerate() {
        *r = Rc::new(8, 224 + i as i32 * 40 + if i >= 6 { 16 } else { 0 }, SIDEBAR_W - 16, 32);
    }
    v
}

/// Logs page: title row, filter chips, the line area, the buttons below it.
pub struct LogsLayout {
    pub title: Rc,
    pub chips: [Rc; 4],
    pub lines: Rc,
    pub buttons: [Rc; 3],
    pub note: Rc,
}

pub fn logs() -> LogsLayout {
    let p = page();
    LogsLayout {
        title: Rc::new(p.x, p.y, 400, 40),
        chips: row_of::<4>(p.x, p.y + 56, 104, 32, 8),
        lines: Rc::new(p.x, p.y + 104, p.w, 520),
        buttons: [Rc::new(p.x, p.y + 640, 224, 40), Rc::new(p.x + 240, p.y + 640, 224, 40), Rc::new(p.x + 480, p.y + 640, 224, 40)],
        note: Rc::new(p.x + 720, p.y + 640, p.w - 720, 40),
    }
}

/// System and Installs pages: a title, rows of 56 px, a button row.
pub struct ListLayout {
    pub title: Rc,
    pub intro: Rc,
    pub warn: Rc,
    pub rows: Vec<Rc>,
    pub button: Rc,
    pub note: Rc,
}

pub fn list(n: usize) -> ListLayout {
    let p = page();
    ListLayout {
        title: Rc::new(p.x, p.y, p.w, 40),
        intro: Rc::new(p.x, p.y + 44, p.w, 24),
        warn: Rc::new(p.x, p.y + 80, p.w, 56),
        rows: (0..n).map(|i| Rc::new(p.x, p.y + 152 + i as i32 * 56, p.w, 48)).collect(),
        button: Rc::new(p.x, p.y + 152 + n as i32 * 56 + 16, 224, 40),
        note: Rc::new(p.x + 240, p.y + 152 + n as i32 * 56 + 16, p.w - 240, 40),
    }
}

pub struct HomeLayout {
    pub title: Rc,
    /// R24 S6: the detected runner and its compatibility status.
    pub compat: Rc,
    pub step1: Rc,
    pub cards: [Rc; 4],
    pub step2: Rc,
    /// M2: "Fixed preset (comparable)" / "My settings (personal)", right of the step 2 title.
    pub mode: [Rc; 2],
    /// Row captions: console, resolution, upscaler.
    pub row_labels: [Rc; 3],
    pub chips_console: [Rc; 2],
    pub chips_res: [Rc; 3],
    pub chips_up: [Rc; 4],
    pub note: Rc,
    pub step3: Rc,
    pub toggles: [Rc; 5],
    /// The big Start button.
    pub start: Rc,
    /// Open results folder, Recover after an interrupted run.
    pub buttons: [Rc; 2],
    /// While a run is going: the big status panel (replaces steps 1 to 3).
    pub status: Rc,
    /// Refusal / error card or the one-line message, below everything.
    pub notice: Rc,
    /// "First-time setup" link at the right end of the title row.
    pub setup_link: Rc,
}

fn row_of<const N: usize>(x: i32, y: i32, w: i32, h: i32, gap: i32) -> [Rc; N] {
    let mut v = [Rc::new(0, 0, 0, 0); N];
    for (i, r) in v.iter_mut().enumerate() {
        *r = Rc::new(x + i as i32 * (w + gap), y, w, h);
    }
    v
}

pub fn home() -> HomeLayout {
    let p = page();
    let cw = (p.w - 3 * GAP) / 4;
    let cards = row_of::<4>(p.x, p.y + 70, cw, 210, GAP);
    let chip_x = p.x + 120;
    let toggles = row_of::<5>(p.x, p.y + 484, (p.w - 4 * 12) / 5, 34, 12);
    HomeLayout {
        title: Rc::new(p.x, p.y, p.w - 270, 40),
        compat: Rc::new(p.x + 340, p.y + 8, p.w - 340 - 270, 26),
        setup_link: Rc::new(p.right() - 250, p.y + 2, 250, 34),
        step1: Rc::new(p.x, p.y + 44, p.w, 22),
        cards,
        step2: Rc::new(p.x, p.y + 294, 320, 22),
        mode: row_of::<2>(p.x + 330, p.y + 288, 270, 30, 10),
        row_labels: [Rc::new(p.x, p.y + 322, 110, 34), Rc::new(p.x, p.y + 360, 110, 34), Rc::new(p.x, p.y + 398, 110, 34)],
        chips_console: row_of::<2>(chip_x, p.y + 322, 190, 34, 10),
        chips_res: row_of::<3>(chip_x, p.y + 360, 190, 34, 10),
        chips_up: row_of::<4>(chip_x, p.y + 398, 150, 34, 10),
        note: Rc::new(p.x, p.y + 434, p.w, 20),
        step3: Rc::new(p.x, p.y + 458, p.w, 22),
        toggles,
        start: Rc::new(p.x, p.y + 530, 320, 58),
        buttons: [Rc::new(p.x + 320 + GAP, p.y + 530, 210, 58), Rc::new(p.x + 320 + 210 + 2 * GAP, p.y + 530, 300, 58)],
        status: Rc::new(p.x, p.y + 56, p.w, 440),
        notice: Rc::new(p.x, p.y + 602, p.w, 112),
    }
}

/// The first-time setup screen: title, intro, four step panels, a way back.
pub struct SetupLayout {
    pub title: Rc,
    pub intro: Rc,
    pub rows: [Rc; 4],
    /// Step 1's clickable install rows (inside `rows[0]`).
    pub picks: [Rc; PICK_ROWS],
    pub back: Rc,
    /// G8: opens the wizard's other tools (existing copy, build check, remove).
    pub more: Rc,
    pub notice: Rc,
}

/// How many install rows step 1 shows at once.
pub const PICK_ROWS: usize = 5;

pub fn setup() -> SetupLayout {
    let p = page();
    // Step 1 is tall (it holds the install list); steps 2 to 4 are short.
    let top = p.y + 108;
    let h1 = 56 + PICK_ROWS as i32 * 34 + 24;
    let mut rows = [Rc::new(0, 0, 0, 0); 4];
    rows[0] = Rc::new(p.x, top, p.w, h1);
    for (i, r) in rows.iter_mut().enumerate().skip(1) {
        *r = Rc::new(p.x, top + h1 + 8 + (i as i32 - 1) * 92, p.w, 84);
    }
    let mut picks = [Rc::new(0, 0, 0, 0); PICK_ROWS];
    for (i, r) in picks.iter_mut().enumerate() {
        *r = Rc::new(p.x + 12, top + 56 + i as i32 * 34, p.w - 24, 32);
    }
    let by = rows[3].bottom() + 10;
    SetupLayout { title: Rc::new(p.x, p.y, p.w, 40), intro: Rc::new(p.x, p.y + 46, p.w, 56), rows, picks, back: Rc::new(p.x, by, 240, 44), more: Rc::new(p.x + 252, by, 300, 44), notice: Rc::new(p.x + 568, by, p.w - 568, 44) }
}

/// G8: the wizard's other tools: adopt a folder you already have, the game-build check, the PresentMon
/// check, the Ready summary and removing the benchmark copy (with its confirm step).
pub struct WizardLayout {
    pub title: Rc,
    pub intro: Rc,
    pub adopt: Rc,
    pub build: Rc,
    pub pm: Rc,
    pub ready: Rc,
    pub remove: Rc,
    pub back: Rc,
    pub notice: Rc,
}

pub fn wizard() -> WizardLayout {
    let p = page();
    WizardLayout {
        title: Rc::new(p.x, p.y, p.w, 40),
        intro: Rc::new(p.x, p.y + 44, p.w, 44),
        adopt: Rc::new(p.x, p.y + 92, p.w, 88),
        build: Rc::new(p.x, p.y + 188, p.w, 88),
        pm: Rc::new(p.x, p.y + 284, p.w, 68),
        ready: Rc::new(p.x, p.y + 360, p.w, 100),
        remove: Rc::new(p.x, p.y + 468, p.w, 100),
        back: Rc::new(p.x, p.y + 580, 240, 44),
        notice: Rc::new(p.x + 260, p.y + 580, p.w - 260, 44),
    }
}

/// R24 S7: the Share screen: title, intro, three option panels (button per run,
/// export file, auto-share toggle), a way back and one status line.
pub struct ShareLayout {
    pub title: Rc,
    pub intro: Rc,
    pub rows: [Rc; 3],
    pub back: Rc,
    pub notice: Rc,
}

pub fn share() -> ShareLayout {
    let p = page();
    let mut rows = [Rc::new(0, 0, 0, 0); 3];
    for (i, r) in rows.iter_mut().enumerate() {
        *r = Rc::new(p.x, p.y + 116 + i as i32 * 114, p.w, 104);
    }
    ShareLayout { title: Rc::new(p.x, p.y, p.w, 40), intro: Rc::new(p.x, p.y + 46, p.w, 62), rows, back: Rc::new(p.x, p.y + 116 + 3 * 114, 240, 44), notice: Rc::new(p.x + 260, p.y + 116 + 3 * 114, p.w - 260, 44) }
}

pub struct ResultsLayout {
    pub title: Rc,
    pub banner: Rc,
    pub hero: Rc,
    pub facts: Rc,
    /// Up to eight scene cards in two rows of four.
    pub cards: [Rc; 8],
    pub graph: Rc,
    pub warnings: Rc,
    pub buttons: [Rc; 4],
}

pub fn results() -> ResultsLayout {
    results_for(2)
}

/// The layout with `rows` (1 or 2) rows of scene cards; the chart and the
/// warnings move up when the run has four scenes or fewer.
pub fn results_for(rows: i32) -> ResultsLayout {
    let rows = rows.clamp(1, 2);
    let p = page();
    let left = 440;
    let cw = (p.w - 3 * GAP) / 4;
    let row1 = row_of::<4>(p.x, p.y + 238, cw, 98, GAP);
    let row2 = row_of::<4>(p.x, p.y + 238 + 98 + GAP, cw, 98, GAP);
    let mut cards = [Rc::new(0, 0, 0, 0); 8];
    cards[..4].copy_from_slice(&row1);
    cards[4..].copy_from_slice(&row2);
    ResultsLayout {
        title: Rc::new(p.x, p.y, p.w, 36),
        banner: Rc::new(p.x, p.y + 44, p.w, 40),
        hero: Rc::new(p.x, p.y + 94, left, 134),
        facts: Rc::new(p.x + left + GAP, p.y + 94, p.w - left - GAP, 134),
        cards,
        graph: Rc::new(p.x, p.y + 238 + rows * (98 + GAP), 520, 164),
        warnings: Rc::new(p.x + 520 + GAP, p.y + 238 + rows * (98 + GAP), p.w - 520 - GAP, 164),
        buttons: [Rc::new(p.x, p.y + 668, 190, 40), Rc::new(p.x + 190 + GAP, p.y + 668, 150, 40), Rc::new(p.x + 340 + 2 * GAP, p.y + 668, 150, 40), Rc::new(p.x + 490 + 3 * GAP, p.y + 668, 150, 40)],
    }
}

/// The Details screen: per-scene bars, the stutter timeline, the hardware and settings block.
pub struct DetailLayout {
    pub title: Rc,
    pub bars: Rc,
    pub timeline: Rc,
    pub setup: Rc,
}

pub fn detail() -> DetailLayout {
    let p = page();
    DetailLayout { title: Rc::new(p.x, p.y, p.w, 36), bars: Rc::new(p.x, p.y + 46, p.w, 250), timeline: Rc::new(p.x, p.y + 306, p.w, 156), setup: Rc::new(p.x, p.y + 472, p.w, 214) }
}

/// The settings-sweep screen: controls, the queue, the results table.
pub struct SweepLayout {
    pub title: Rc,
    pub buttons: [Rc; 5],
    pub queue: Rc,
    pub table: Rc,
    pub status: Rc,
}

/// Most runs one sweep can hold.
pub const SWEEP_MAX: usize = 8;

pub fn sweep() -> SweepLayout {
    let p = page();
    SweepLayout { title: Rc::new(p.x, p.y, p.w, 36), buttons: row_of::<5>(p.x, p.y + 46, 164, 38, GAP), queue: Rc::new(p.x, p.y + 98, p.w, 212), table: Rc::new(p.x, p.y + 322, p.w, 300), status: Rc::new(p.x, p.y + 634, p.w, 56) }
}

pub const LIST_ROW_H: i32 = 30;

pub struct HistoryLayout {
    pub title: Rc,
    pub list: Rc,
    pub detail: Rc,
    pub rows_visible: usize,
}

pub fn history() -> HistoryLayout {
    let p = page();
    let list = Rc::new(p.x, p.y + 46, p.w, 480);
    HistoryLayout { title: Rc::new(p.x, p.y, p.w, 36), list, detail: Rc::new(p.x, p.y + 540, p.w, 150), rows_visible: ((list.h - 16) / LIST_ROW_H) as usize }
}

pub struct CompareLayout {
    pub title: Rc,
    pub pick_a: Rc,
    pub pick_b: Rc,
    pub table: Rc,
    pub rows_visible: usize,
}

pub fn compare() -> CompareLayout {
    let p = page();
    let half = (p.w - GAP) / 2;
    let pick_a = Rc::new(p.x, p.y + 46, half, 214);
    CompareLayout {
        title: Rc::new(p.x, p.y, p.w, 36),
        pick_a,
        pick_b: Rc::new(p.x + half + GAP, p.y + 46, p.w - half - GAP, 214),
        table: Rc::new(p.x, p.y + 274, p.w, 356),
        rows_visible: ((pick_a.h - 44) / 24) as usize,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_rects() -> Vec<(&'static str, Rc)> {
        let h = home();
        let r = results();
        let hi = history();
        let c = compare();
        let mut v = vec![("h.title", h.title), ("h.step1", h.step1), ("h.step2", h.step2), ("h.step3", h.step3), ("h.note", h.note), ("h.status", h.status), ("h.notice", h.notice), ("h.start", h.start), ("r.title", r.title), ("r.banner", r.banner), ("r.hero", r.hero), ("r.facts", r.facts), ("r.graph", r.graph), ("r.warn", r.warnings), ("hi.list", hi.list), ("hi.detail", hi.detail), ("c.a", c.pick_a), ("c.b", c.pick_b), ("c.table", c.table)];
        let (d, sw) = (detail(), sweep());
        v.extend([("d.bars", d.bars), ("d.timeline", d.timeline), ("d.setup", d.setup), ("sw.queue", sw.queue), ("sw.table", sw.table), ("sw.status", sw.status)]);
        v.extend(sw.buttons.iter().map(|x| ("sw.button", *x)));
        v.extend(h.cards.iter().map(|x| ("card", *x)));
        v.extend(h.row_labels.iter().map(|x| ("rowlabel", *x)));
        v.extend(h.mode.iter().map(|x| ("mode", *x)));
        v.extend(h.chips_console.iter().chain(h.chips_res.iter()).chain(h.chips_up.iter()).map(|x| ("chip", *x)));
        v.extend(h.toggles.iter().map(|x| ("toggle", *x)));
        v.extend(h.buttons.iter().map(|x| ("button", *x)));
        v.extend(r.cards.iter().map(|x| ("scenecard", *x)));
        v.extend(r.buttons.iter().map(|x| ("rbutton", *x)));
        let sh = share();
        v.extend(sh.rows.iter().map(|x| ("sharerow", *x)));
        v.extend([("share.back", sh.back), ("share.notice", sh.notice)]);
        v.extend(nav().iter().map(|x| ("nav", *x)));
        v
    }

    #[test]
    fn everything_fits_the_window() {
        for (n, r) in all_rects() {
            assert!(r.within(&WINDOW), "{n} {r:?}");
        }
        for n in nav() {
            assert!(n.right() <= SIDEBAR_W);
        }
    }

    #[test]
    fn no_overlaps_within_a_screen() {
        let h = home();
        // Idle Home: the status panel is not drawn, so it is not in this set.
        let mut hv: Vec<Rc> = vec![h.title, h.step1, h.step2, h.step3, h.note, h.start, h.notice];
        hv.extend(h.cards);
        hv.extend(h.mode);
        hv.extend(h.row_labels);
        hv.extend(h.chips_console);
        hv.extend(h.chips_res);
        hv.extend(h.chips_up);
        hv.extend(h.toggles);
        hv.extend(h.buttons);
        // Running Home: title, status, notice only.
        let running = vec![h.title, h.status, h.notice];
        let r = results();
        let mut rv: Vec<Rc> = vec![r.title, r.banner, r.hero, r.facts, r.graph, r.warnings];
        rv.extend(r.cards);
        rv.extend(r.buttons);
        let c = compare();
        let hi = history();
        let sh = share();
        let mut shv = vec![sh.title, sh.intro, sh.back, sh.notice];
        shv.extend(sh.rows);
        let (d, sw) = (detail(), sweep());
        let mut swv = vec![sw.title, sw.queue, sw.table, sw.status];
        swv.extend(sw.buttons);
        for set in [swv, vec![d.title, d.bars, d.timeline, d.setup], shv, hv, running, rv, vec![c.title, c.pick_a, c.pick_b, c.table], vec![hi.title, hi.list, hi.detail]] {
            for (i, a) in set.iter().enumerate() {
                for b in &set[i + 1..] {
                    assert!(!a.overlaps(b), "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    #[test]
    fn setup_screen_fits_and_does_not_overlap() {
        let s = setup();
        let mut all = vec![s.title, s.intro, s.back, s.more, s.notice];
        all.extend(s.rows);
        for (i, a) in all.iter().enumerate() {
            assert!(a.within(&WINDOW) && a.bottom() <= BASE_H - 8, "{a:?}");
            for b in &all[i + 1..] {
                assert!(!a.overlaps(b), "{a:?} overlaps {b:?}");
            }
        }
        let h = home();
        assert!(!h.setup_link.overlaps(&h.title) && h.setup_link.right() <= page().right() && !h.setup_link.overlaps(&h.cards[0]));
    }

    #[test]
    fn wizard_screen_fits_and_does_not_overlap() {
        let w = wizard();
        let all = [w.title, w.intro, w.adopt, w.build, w.pm, w.ready, w.remove, w.back, w.notice];
        for (i, a) in all.iter().enumerate() {
            assert!(a.within(&WINDOW) && a.bottom() <= BASE_H - 8, "{a:?}");
            for b in &all[i + 1..] {
                assert!(!a.overlaps(b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn logo_sits_in_the_sidebar_above_the_nav() {
        assert!(LOGO.within(&Rc::new(0, 0, SIDEBAR_W, BASE_H)));
        assert_eq!(LOGO.w, LOGO.h);
        assert!(nav().iter().all(|n| !n.overlaps(&LOGO) && n.y > LOGO.bottom() + 40));
    }

    #[test]
    fn palette_matches_the_site_tokens() {
        let ch = |c: u32| (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
        for (got, want, name) in [
            (BG, (0x0D, 0x0C, 0x0B), "bg"),
            (BG_SUNKEN, (0x08, 0x07, 0x07), "bg-sunken"),
            (SURFACE, (0x15, 0x13, 0x12), "surface"),
            (SURFACE_2, (0x1D, 0x1A, 0x18), "surface-2"),
            (SURFACE_3, (0x28, 0x24, 0x1F), "surface-3"),
            (LINE, (0x25, 0x21, 0x1E), "line"),
            (LINE_STRONG, (0x36, 0x31, 0x2C), "line-strong"),
            (GRID, (0x22, 0x1F, 0x1C), "grid"),
            (FG_TITLE, (0xFA, 0xF6, 0xF1), "fg-title"),
            (FG, (0xE7, 0xE1, 0xDA), "fg"),
            (DIM, (0xAB, 0xA3, 0x9A), "dim"),
            (FAINT, (0x8D, 0x85, 0x7C), "faint"),
            (ACCENT, (0xFF, 0x7A, 0x4D), "accent"),
            (ACCENT_HI, (0xFF, 0x9A, 0x76), "accent-hi"),
            (ACCENT_INK, (0x1E, 0x0C, 0x05), "accent-ink"),
            (SAND, (0xCD, 0xBF, 0xAE), "sand"),
            (PINK, (0xF2, 0x63, 0x8C), "pink"),
            (OK, (0x52, 0xC0, 0x8A), "ok"),
            (WARN, (0xE9, 0xB1, 0x4C), "warn"),
            (BAD, (0xF0, 0x66, 0x5F), "bad"),
            (GOLD, (0xD9, 0xBC, 0x66), "gold"),
        ] {
            assert_eq!(ch(got), want, "{name}");
        }
        assert_eq!(tint(ACCENT, 33), (33 << 24) | ACCENT);
        assert_eq!(ACCENT_SOFT >> 24, 33);
        assert_eq!(OK_SOFT >> 24, 31);
        assert_eq!(WARN_SOFT >> 24, 33);
        assert_eq!(BAD_SOFT >> 24, 31);
        assert_eq!(GOLD_SOFT >> 24, 33);
        assert_eq!(ACCENT_SOFT & 0xFFFFFF, ACCENT);
    }

    #[test]
    fn type_scale_spacing_and_radii_match_the_rules() {
        assert_eq!([FS_XS, FS_SM, FS_BASE, FS_MD, FS_LG, FS_XL, FS_2XL, FS_3XL], [12.0, 13.0, 14.0, 15.0, 18.0, 22.0, 28.0, 40.0]);
        assert_eq!([W_REGULAR, W_MEDIUM, W_SEMIBOLD], [400, 500, 600]);
        assert_eq!([S1, S2, S3, S4, S5, S6, S8, S10, S12], [4, 8, 12, 16, 20, 24, 32, 40, 48]);
        assert_eq!([R_SM, R_UI, R_CARD], [6, 8, 12]);
        assert_eq!(RADIUS, R_CARD);
    }

    #[test]
    fn four_cards_span_the_page_evenly() {
        let h = home();
        assert!(results().cards[3].right() <= page().right());
        assert_eq!(h.cards[0].x, page().x);
        assert!(h.cards[3].right() <= page().right());
        assert!(page().right() - h.cards[3].right() < 4);
        assert!(h.cards.iter().all(|c| c.w == h.cards[0].w));
    }

    #[test]
    fn scaling_keeps_neighbours_flush_and_hit_tests_agree() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let h = home();
            for w in h.cards.windows(2) {
                let (a, b) = (w[0].scaled(s), w[1].scaled(s));
                assert!(!a.overlaps(&b), "scale {s}");
            }
            assert_eq!(WINDOW.scaled(s).w, (f64::from(BASE_W) * s).round() as i32);
            let c = h.cards[1];
            let sc = c.scaled(s);
            assert!(sc.contains(sc.x + sc.w / 2, sc.y + sc.h / 2));
        }
    }

    #[test]
    fn rows_visible_are_positive_and_rc_helpers_work() {
        assert!(history().rows_visible >= 10);
        assert!(compare().rows_visible >= 6);
        let r = Rc::new(10, 10, 20, 20);
        assert!(r.contains(10, 10) && !r.contains(30, 10));
        assert_eq!(r.inset(5), Rc::new(15, 15, 10, 10));
    }
}
