// SPDX-License-Identifier: GPL-3.0-or-later
//! Reusable measured layout and widget kit for the launcher rewrite (P2/P3).
//!
//! `Ui` wraps the Direct2D canvas for one frame. It owns the clip stack, named
//! scroll areas, the hit registry (with modal layering), hover/pressed/focus
//! state, the tooltip registry and the optional layout audit records. Widgets
//! draw hover/pressed/disabled visuals per docs/UI-DESIGN-RULES.md and return
//! whether they were clicked (or the clicked index).
//!
//! Clicks resolve against the previous frame's hit registry, so overlapping
//! controls and modal layers are decided by z-order and layer depth, not by
//! paint order alone. Paint a frame, then feed a click in the next frame.
//! Hover is immediate (the pointer position of the current frame).
//!
//! Audit mode (`UiState::audit = true`) measures every text draw through
//! `Ui::text` and records containers and hits. `FrameOutput::violations` lists
//! text that overflows its rect (horizontal overflow is allowed only with the
//! ellipsis flag), hits outside the logical client rect, and overlapping
//! enabled leaf hits in the top layer.

use crate::gfx::{Canvas, Font, HAlign, TextOpts};
use crate::theme as th;
use crate::theme::Rc;
use std::collections::HashMap;

/// A stable widget identifier (hash a label or allocate by position).
pub type Id = u64;

/// FNV-1a hash of a name, for stable ids across frames.
pub fn id_of(name: &str) -> Id {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A child id derived from a control id and an index (segments, tabs).
pub fn child_id(base: Id, index: usize) -> Id {
    base.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(index as u64 + 1)
}

/// Per-frame input in logical canvas coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameInput {
    /// Pointer position in logical pixels; (-1, -1) when outside.
    pub pointer: (i32, i32),
    /// True on the frame a click lands.
    pub click: bool,
    /// Mouse wheel notches (positive = scroll up).
    pub wheel: f32,
    /// Shift modifier (for reverse keyboard focus moves).
    pub shift: bool,
}

impl Default for FrameInput {
    fn default() -> Self {
        FrameInput { pointer: (-1, -1), click: false, wheel: 0.0, shift: false }
    }
}

/// Persistent interaction state owned by a screen/app across frames.
#[derive(Debug, Default)]
pub struct UiState {
    scroll: HashMap<String, f32>,
    last_hits: Vec<Hit>,
    /// Top layer drawn last frame (the modal layer when a modal is open).
    top_layer: u32,
    /// Widget under the pointer last frame (top layer only).
    pub hot: Option<Id>,
    /// Widget that was clicked last frame.
    pub active: Option<Id>,
    /// Keyboard focus id; widgets draw a 2 px accent ring when it matches.
    pub focus: Option<Id>,
    /// Opt-in layout audit (measures text and records audit data).
    pub audit: bool,
    /// Scroll area that received the wheel this frame.
    pub wheel_target: Option<String>,
    /// The select field whose dropdown list is open, if any.
    open_select: Option<Id>,
    /// First option shown in the open dropdown (for long lists).
    select_scroll: usize,
    /// Geometry of the open dropdown, recorded each frame it is drawn: total
    /// options and visible rows (for keyboard navigation past hidden rows).
    select_len: usize,
    select_rows: usize,
}

impl UiState {
    pub fn new() -> UiState {
        UiState::default()
    }

    /// Current offset of a named scroll area.
    pub fn scroll_offset(&self, id: &str) -> f32 {
        self.scroll.get(id).copied().unwrap_or(0.0)
    }

    /// Sets a scroll offset; the next `scroll_area` clamps it to its content.
    pub fn set_scroll(&mut self, id: &str, offset: f32) {
        self.scroll.insert(id.to_string(), offset);
    }

    /// Sets or clears the keyboard focus id.
    pub fn set_focus(&mut self, id: Option<Id>) {
        self.focus = id;
    }

    /// Moves keyboard focus through `order` (forward or backward, wrapping).
    pub fn cycle_focus(&mut self, order: &[Id], forward: bool) -> Option<Id> {
        if order.is_empty() {
            self.focus = None;
            return None;
        }
        let at = self.focus.and_then(|f| order.iter().position(|x| *x == f));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => order.len() - 1,
            (Some(i), true) => (i + 1) % order.len(),
            (Some(i), false) => (i + order.len() - 1) % order.len(),
        };
        self.focus = Some(order[next]);
        self.focus
    }

    /// Whether `id` is the current keyboard focus.
    pub fn is_focused(&self, id: Id) -> bool {
        self.focus == Some(id)
    }

    /// The id of the dropdown field that is open, if any.
    pub fn open_select(&self) -> Option<Id> {
        self.open_select
    }

    /// Closes an open dropdown without choosing anything. Returns true when one was open.
    pub fn close_select(&mut self) -> bool {
        let was = self.open_select.take().is_some();
        if was {
            self.select_scroll = 0;
            self.select_len = 0;
            self.select_rows = 0;
        }
        was
    }

    /// Moves the open dropdown's keyboard focus by `delta` options (wrapping
    /// across every option, not only the visible rows) and scrolls the list so
    /// the focused row is visible. Returns the new focus id, or `None` when no
    /// options are known.
    pub fn select_move(&mut self, base: Id, delta: i32) -> Option<Id> {
        let len = self.select_len;
        if len == 0 {
            return None;
        }
        let rows = self.select_rows.max(1).min(len);
        let start = self.select_scroll.min(len.saturating_sub(rows));
        let cur = (start..start + rows).find(|i| self.focus == Some(child_id(base, *i)));
        let next = match cur {
            Some(i) => (i as i32 + delta).rem_euclid(len as i32) as usize,
            None => if delta >= 0 { start } else { start + rows - 1 },
        };
        let max_scroll = len.saturating_sub(rows);
        if next < self.select_scroll {
            self.select_scroll = next;
        } else if next >= self.select_scroll + rows {
            self.select_scroll = next + 1 - rows;
        }
        self.select_scroll = self.select_scroll.min(max_scroll);
        self.focus = Some(child_id(base, next));
        self.focus
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hit {
    id: Id,
    rect: Rc,
    enabled: bool,
    leaf: bool,
    layer: u32,
}

/// A recorded hit rectangle (from a frame's output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitInfo {
    pub id: Id,
    pub rect: Rc,
    pub enabled: bool,
    pub leaf: bool,
    pub layer: u32,
}

/// One measured text draw recorded in audit mode.
#[derive(Debug, Clone, PartialEq)]
pub struct TextDraw {
    pub rect: Rc,
    pub measured_w: f32,
    pub measured_h: f32,
    pub text: String,
    pub ellipsis: bool,
    pub wrap: bool,
}

/// One recorded container/card rectangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRec {
    pub rect: Rc,
    pub name: String,
}

/// A layout audit failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationKind {
    TextOverflowX,
    TextOverflowY,
    HitOutsideClient,
    OverlappingHits,
}

/// One audit violation with a human-readable detail line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub kind: ViolationKind,
    pub detail: String,
}

/// Everything a frame produced, returned by `Ui::finish`.
#[derive(Debug, Clone, Default)]
pub struct FrameOutput {
    pub clicked: Option<Id>,
    pub hot: Option<Id>,
    pub hits: Vec<HitInfo>,
    pub texts: Vec<TextDraw>,
    pub containers: Vec<ContainerRec>,
    pub tips: Vec<(Rc, String)>,
    pub violations: Vec<Violation>,
    pub wheel_target: Option<String>,
}

const OVERFLOW_EPS: f32 = 0.75;

/// Computes audit violations over recorded text draws and hits.
pub fn audit_violations(client: Rc, texts: &[TextDraw], hits: &[HitInfo]) -> Vec<Violation> {
    let mut v = Vec::new();
    for t in texts {
        if !t.ellipsis && t.measured_w > t.rect.w as f32 + OVERFLOW_EPS {
            v.push(Violation {
                kind: ViolationKind::TextOverflowX,
                detail: format!("text overflows width: {:.1} > {} in {}x{}: {:?}", t.measured_w, t.rect.w, t.rect.x, t.rect.y, t.text),
            });
        }
        if t.measured_h > t.rect.h as f32 + OVERFLOW_EPS {
            v.push(Violation {
                kind: ViolationKind::TextOverflowY,
                detail: format!("text overflows height: {:.1} > {} in {}x{}: {:?}", t.measured_h, t.rect.h, t.rect.x, t.rect.y, t.text),
            });
        }
    }
    for h in hits {
        if !h.rect.within(&client) {
            v.push(Violation {
                kind: ViolationKind::HitOutsideClient,
                detail: format!("hit {} at {:?} is outside client {:?}", h.id, h.rect, client),
            });
        }
    }
    let top = hits.iter().map(|h| h.layer).max().unwrap_or(0);
    let active: Vec<&HitInfo> = hits.iter().filter(|h| h.enabled && h.leaf && h.layer == top).collect();
    for i in 0..active.len() {
        for j in i + 1..active.len() {
            if active[i].rect.overlaps(&active[j].rect) {
                v.push(Violation {
                    kind: ViolationKind::OverlappingHits,
                    detail: format!("hits {} {:?} and {} {:?} overlap", active[i].id, active[i].rect, active[j].id, active[j].rect),
                });
            }
        }
    }
    v
}

/// One option row of a dropdown list waiting to be painted on top of the frame.
struct PendingOption {
    rect: Rc,
    label: String,
    selected: bool,
    hovered: bool,
    focused: bool,
}

/// The open dropdown list, queued so it is drawn after every screen widget.
struct PendingSelect {
    panel: Rc,
    clip: Option<Rc>,
    rows: Vec<PendingOption>,
}

/// Per-frame UI context wrapping the canvas and persistent state.
pub struct Ui<'a> {
    pub cv: &'a mut Canvas,
    pub state: &'a mut UiState,
    pub input: FrameInput,
    pub audit: bool,
    clicked: Option<Id>,
    hits: Vec<Hit>,
    tips: Vec<(Rc, String)>,
    texts: Vec<TextDraw>,
    containers: Vec<ContainerRec>,
    clip_stack: Vec<Rc>,
    /// The layer widgets are currently painted into (`push_modal` raises it).
    modal_depth: u32,
    /// The highest layer this frame has reached so far.
    max_layer: u32,
    seen_scroll: Vec<String>,
    pending_select: Option<PendingSelect>,
}

impl<'a> Ui<'a> {
    /// Starts a frame. Clicks are resolved from the previous frame's hit list.
    pub fn new(cv: &'a mut Canvas, state: &'a mut UiState, input: FrameInput) -> Ui<'a> {
        let top = state.top_layer.max(state.last_hits.iter().map(|h| h.layer).max().unwrap_or(0));
        let clicked = if input.click {
            let (px, py) = input.pointer;
            state
                .last_hits
                .iter()
                .rev()
                .find(|h| h.layer == top && h.enabled && h.leaf && h.rect.contains(px, py))
                .map(|h| h.id)
        } else {
            None
        };
        state.wheel_target = None;
        let audit = state.audit;
        Ui {
            cv,
            state,
            input,
            audit,
            clicked,
            hits: Vec::new(),
            tips: Vec::new(),
            texts: Vec::new(),
            containers: Vec::new(),
            clip_stack: Vec::new(),
            modal_depth: 0,
            max_layer: 0,
            seen_scroll: Vec::new(),
            pending_select: None,
        }
    }

    /// The current modal/lock depth.
    pub fn modal_depth(&self) -> u32 {
        self.modal_depth
    }

    /// True when the kit resolved this frame's click to `id` (enabled, visible,
    /// top layer). Lets custom hit areas react to the same click resolution.
    pub fn was_clicked(&self, id: Id) -> bool {
        self.clicked == Some(id)
    }

    /// Opens a modal layer: hits registered after this call are in a deeper
    /// layer, and every hit registered before it is locked out of clicks,
    /// wheel and hover/pressed visuals. Pair with `pop_modal`.
    pub fn push_modal(&mut self) {
        self.modal_depth = self.modal_depth.saturating_add(1);
        self.max_layer = self.max_layer.max(self.modal_depth);
    }

    /// Closes the innermost modal layer.
    pub fn pop_modal(&mut self) {
        self.modal_depth = self.modal_depth.saturating_sub(1);
    }

    /// Logical client size of the canvas.
    pub fn client(&self) -> Rc {
        let (w, h) = self.cv.logical_size();
        Rc::new(0, 0, w, h)
    }

    fn clip_rect(&self, r: Rc) -> Rc {
        match self.clip_stack.last() {
            Some(c) => r.clip(c),
            None => r,
        }
    }

    /// Pushes an axis-aligned clip (intersected with the active clip).
    pub fn push_clip(&mut self, r: Rc) {
        let eff = match self.clip_stack.last() {
            Some(prev) => r.clip(prev),
            None => r,
        };
        self.clip_stack.push(eff);
        self.cv.push_clip(eff);
    }

    /// Pops the innermost clip.
    pub fn pop_clip(&mut self) {
        if self.clip_stack.pop().is_some() {
            self.cv.pop_clip();
        }
    }

    /// True when the pointer is inside `rect` and the visible part of the
    /// current clip, and this layer is not below an active modal. The top layer
    /// is the modal, so widgets painted underneath draw no hover/pressed state.
    pub fn pointer_in(&self, rect: Rc) -> bool {
        if self.modal_depth < self.state.top_layer.max(self.max_layer) {
            return false;
        }
        let (px, py) = self.input.pointer;
        let vis = self.clip_rect(rect);
        vis.w > 0 && vis.h > 0 && vis.contains(px, py)
    }

    /// Registers a hit rectangle clipped to the active clip. Returns the visible rect.
    pub fn add_hit(&mut self, id: Id, rect: Rc, enabled: bool, leaf: bool) -> Rc {
        let vis = self.clip_rect(rect);
        if vis.w > 0 && vis.h > 0 {
            self.hits.push(Hit { id, rect: vis, enabled, leaf, layer: self.modal_depth });
        }
        vis
    }

    /// Records a container rectangle for tests/audit.
    pub fn record_container(&mut self, rect: Rc, name: &str) {
        self.containers.push(ContainerRec { rect, name: name.to_string() });
    }

    /// Adds a hover tooltip for `rect`.
    pub fn tip(&mut self, rect: Rc, text: impl Into<String>) {
        self.tips.push((rect, text.into()));
    }

    /// Natural size of `s` in `font` (logical pixels).
    pub fn measure(&self, s: &str, font: Font) -> (f32, f32) {
        self.cv.measure_text(s, font)
    }

    fn record_text(&mut self, rect: Rc, s: &str, font: Font, opts: TextOpts) -> (f32, f32) {
        if !self.audit || s.is_empty() {
            return (0.0, 0.0);
        }
        let (w, h) = if opts.wrap { self.cv.measure_wrapped(s, font, rect.w.max(1) as f32) } else { self.cv.measure_text(s, font) };
        self.texts.push(TextDraw { rect, measured_w: w, measured_h: h, text: s.to_string(), ellipsis: opts.ellipsis && !opts.wrap, wrap: opts.wrap });
        (w, h)
    }

    /// Draws text inside `rect` and, in audit mode, records its measured size.
    /// Returns the measured size in audit mode, (0, 0) otherwise.
    pub fn text(&mut self, rect: Rc, s: &str, font: Font, color: u32, opts: TextOpts) -> (f32, f32) {
        if s.is_empty() || rect.w <= 0 || rect.h <= 0 {
            return (0.0, 0.0);
        }
        let m = self.record_text(rect, s, font, opts);
        // Scroll lag: text wholly outside the current clip (rows scrolled out of a
        // scroll area) is not laid out or drawn. The 24 px margin keeps glyphs that
        // overhang their rectangle.
        let near = Rc::new(rect.x - 24, rect.y - 24, rect.w + 48, rect.h + 48);
        if self.clip_stack.last().is_none_or(|c| {
            let v = near.clip(c);
            v.w > 0 && v.h > 0
        }) {
            self.cv.draw_text(rect, s, font, color, opts);
        }
        m
    }

    /// Single-line left/middle text with ellipsis.
    pub fn text_left(&mut self, rect: Rc, s: &str, font: Font, color: u32) -> (f32, f32) {
        self.text(rect, s, font, color, TextOpts::LEFT)
    }

    /// Single-line centred text with ellipsis.
    pub fn text_center(&mut self, rect: Rc, s: &str, font: Font, color: u32) -> (f32, f32) {
        self.text(rect, s, font, color, TextOpts::CENTER)
    }

    /// Single-line right-aligned text with ellipsis.
    pub fn text_right(&mut self, rect: Rc, s: &str, font: Font, color: u32) -> (f32, f32) {
        self.text(rect, s, font, color, TextOpts::RIGHT)
    }

    /// Wrapped block text (top-left).
    pub fn text_wrap(&mut self, rect: Rc, s: &str, font: Font, color: u32) -> (f32, f32) {
        self.text(rect, s, font, color, TextOpts::WRAP)
    }

    fn draw_focus_ring(&mut self, rect: Rc, radius: f32) {
        let ring = Rc::new(rect.x - 4, rect.y - 4, rect.w + 8, rect.h + 8);
        self.cv.stroke_round_rect(ring, radius + 4.0, th::ACCENT, 2.0);
    }

    fn focus_ring(&mut self, id: Id, rect: Rc, radius: f32) {
        if self.state.focus == Some(id) {
            self.draw_focus_ring(rect, radius);
        }
    }

    /// A named scrollable area: clips, translates content by its clamped
    /// offset, handles the mouse wheel while the pointer is inside, draws a
    /// thin scrollbar and passes the clipped inner rect to `f`. Children
    /// outside the visible part do not register hits.
    pub fn scroll_area(&mut self, id: &str, rect: Rc, content_height: i32, f: impl FnOnce(&mut Ui, Rc)) {
        self.scroll_area_excluding(id, rect, content_height, &[], f);
    }

    /// [`Ui::scroll_area`] that leaves the mouse wheel alone while the pointer
    /// is inside any of `exclude` (screen rects), so a nested scroll area drawn
    /// inside it is the only one that scrolls.
    pub fn scroll_area_excluding(&mut self, id: &str, rect: Rc, content_height: i32, exclude: &[Rc], f: impl FnOnce(&mut Ui, Rc)) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let content_height = content_height.max(0);
        let max = (content_height - rect.h).max(0) as f32;
        let mut off = self.state.scroll.get(id).copied().unwrap_or(0.0);
        off = if max <= 0.0 { 0.0 } else { off.clamp(0.0, max) };
        let (px, py) = self.input.pointer;
        if rect.contains(px, py) && !exclude.iter().any(|e| e.contains(px, py)) && self.state.open_select.is_none() {
            self.state.wheel_target = Some(id.to_string());
            if self.input.wheel != 0.0 && self.modal_depth == 0 {
                off = (off - self.input.wheel * 48.0).clamp(0.0, max);
            }
        }
        self.state.scroll.insert(id.to_string(), off);
        self.seen_scroll.push(id.to_string());
        let bar_w = if max > 0.0 { 6 } else { 0 };
        let inner = Rc::new(rect.x, rect.y - off.round() as i32, (rect.w - bar_w).max(0), content_height);
        self.push_clip(rect);
        f(self, inner);
        self.pop_clip();
        if max > 0.0 {
            let track_x = rect.right() - 5;
            let thumb_h = ((rect.h as f32) * (rect.h as f32 / content_height.max(1) as f32)).max(20.0).min(rect.h as f32).round() as i32;
            let travel = (rect.h - thumb_h).max(0);
            let ty = rect.y + ((off / max) * travel as f32).round() as i32;
            self.cv.fill_round_rect(Rc::new(track_x, rect.y, 3, rect.h), 1.5, th::tint(th::SURFACE_3, 120));
            self.cv.fill_round_rect(Rc::new(track_x, ty, 3, thumb_h), 1.5, th::LINE_STRONG);
        }
    }

    /// Finishes the frame: balances clips, prunes unseen scroll ids, stores the
    /// hit list for next-frame click resolution and computes audit violations.
    pub fn finish(mut self) -> FrameOutput {
        let pending = self.pending_select.take();
        while self.clip_stack.pop().is_some() {
            self.cv.pop_clip();
        }
        if let Some(p) = pending {
            self.paint_select_popup(p);
        }
        let hits: Vec<HitInfo> = self.hits.iter().map(|h| HitInfo { id: h.id, rect: h.rect, enabled: h.enabled, leaf: h.leaf, layer: h.layer }).collect();
        let client = Rc::new(0, 0, self.cv.logical_size().0, self.cv.logical_size().1);
        let violations = audit_violations(client, &self.texts, &hits);
        let top_layer = hits.iter().map(|h| h.layer).max().unwrap_or(0).max(self.max_layer);
        let (px, py) = self.input.pointer;
        let hot = hits.iter().rev().find(|h| h.layer == top_layer && h.rect.contains(px, py)).map(|h| h.id);
        let clicked = self.clicked.filter(|id| hits.iter().any(|h| h.id == *id && h.enabled && h.leaf));
        self.state.top_layer = top_layer;
        self.state.hot = hot;
        self.state.active = clicked;
        self.state.last_hits = self.hits;
        self.state.scroll.retain(|k, _| self.seen_scroll.iter().any(|s| s == k));
        let wheel_target = self.state.wheel_target.take();
        FrameOutput {
            clicked,
            hot,
            hits,
            texts: self.texts,
            containers: self.containers,
            tips: self.tips,
            violations,
            wheel_target,
        }
    }
}

// ------------------------------------------------------------------ widgets

/// Button visual kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Default,
    Ghost,
    Danger,
}

/// Button heights: 28, 36, 44 logical px.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    Md,
    Lg,
}

impl ButtonSize {
    pub fn height(self) -> i32 {
        match self {
            ButtonSize::Sm => 28,
            ButtonSize::Md => 36,
            ButtonSize::Lg => 44,
        }
    }
    pub fn font_px(self) -> u16 {
        match self {
            ButtonSize::Sm => 13,
            ButtonSize::Md => 14,
            ButtonSize::Lg => 15,
        }
    }
}

/// Badge kinds (always word + colour, never colour alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Neutral,
    Accent,
    Ok,
    Warn,
    Bad,
    Gold,
}

/// Banner kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Info,
    Ok,
    Warn,
    Bad,
}

/// Field kinds: plain value box or select-style box with a chevron.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Input,
    Select,
}

/// One cell of a table row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell<'a> {
    pub text: &'a str,
    pub width: i32,
    pub align: HAlign,
    pub color: u32,
    pub font: Font,
}

impl<'a> Cell<'a> {
    pub fn new(text: &'a str, width: i32, align: HAlign) -> Cell<'a> {
        Cell { text, width, align, color: th::FG, font: Font::regular(14) }
    }
    pub fn text(text: &'a str, width: i32) -> Cell<'a> {
        Cell::new(text, width, HAlign::Left)
    }
    pub fn num(text: &'a str, width: i32) -> Cell<'a> {
        Cell::new(text, width, HAlign::Right)
    }
    pub fn strong(mut self) -> Self {
        self.font = Font::semibold(14);
        self.color = th::FG_TITLE;
        self
    }
    pub fn colored(mut self, color: u32) -> Self {
        self.color = color;
        self
    }
}

impl Ui<'_> {
    /// Draws a button. Returns true when clicked this frame (enabled only).
    /// Focus ring: 2 px accent, drawn 2 px outside the control, keyboard focus only.
    pub fn button(&mut self, id: Id, rect: Rc, label: &str, kind: ButtonKind, size: ButtonSize, enabled: bool) -> bool {
        if rect.w <= 0 || rect.h <= 0 {
            return false;
        }
        let hovered = enabled && self.pointer_in(rect);
        let pressed = hovered && self.input.click;
        let focused = self.state.focus == Some(id);
        let radius = th::R_UI as f32;
        let (fill, border, text, weight) = match (kind, enabled) {
            (ButtonKind::Primary, true) => {
                let fill = if pressed { th::tint(th::ACCENT, 220) } else if hovered { th::ACCENT_HI } else { th::ACCENT };
                (Some(fill), Some(fill), th::ACCENT_INK, 600)
            }
            (ButtonKind::Primary, false) => (Some(th::tint(th::ACCENT, 70)), Some(th::tint(th::ACCENT, 70)), th::tint(th::ACCENT_INK, 128), 600),
            (ButtonKind::Default, true) => {
                let fill = if hovered || pressed { th::SURFACE_3 } else { th::SURFACE_2 };
                let border = if hovered { th::rgb(0x4A, 0x43, 0x3C) } else { th::LINE_STRONG };
                (Some(fill), Some(border), th::FG_TITLE, 500)
            }
            (ButtonKind::Default, false) => (Some(th::tint(th::SURFACE_2, 110)), Some(th::tint(th::LINE_STRONG, 110)), th::tint(th::FG_TITLE, 110), 500),
            (ButtonKind::Ghost, true) => {
                let fill = if pressed { Some(th::SURFACE_3) } else if hovered { Some(th::SURFACE_2) } else { None };
                (fill, None, if hovered { th::FG_TITLE } else { th::DIM }, 500)
            }
            (ButtonKind::Ghost, false) => (None, None, th::tint(th::DIM, 110), 500),
            (ButtonKind::Danger, true) => {
                let fill = if hovered || pressed { Some(th::BAD_SOFT) } else { None };
                let border = if hovered { th::BAD } else { th::tint(th::BAD, 115) };
                (fill, Some(border), th::BAD, 500)
            }
            (ButtonKind::Danger, false) => (None, Some(th::tint(th::BAD, 70)), th::tint(th::BAD, 110), 500),
        };
        if let Some(fill) = fill {
            self.cv.fill_round_rect(rect, radius, fill);
        }
        if let Some(border) = border {
            self.cv.stroke_round_rect(rect, radius, border, 1.0);
        }
        let font = Font::new(size.font_px(), weight);
        let label_rect = Rc::new(rect.x + 8, rect.y, (rect.w - 16).max(0), rect.h);
        self.text_center(label_rect, label, font, text);
        if focused && enabled {
            self.focus_ring(id, rect, radius);
        }
        self.add_hit(id, rect, enabled, true);
        enabled && self.clicked == Some(id)
    }

    /// Draws a badge/chip (non-interactive). Always keep a word in the badge.
    pub fn badge(&mut self, rect: Rc, label: &str, kind: BadgeKind) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let (fill, border, text) = match kind {
            BadgeKind::Neutral => (None, Some(th::LINE_STRONG), th::DIM),
            BadgeKind::Accent => (Some(th::ACCENT_SOFT), None, th::ACCENT_HI),
            BadgeKind::Ok => (Some(th::OK_SOFT), None, th::OK),
            BadgeKind::Warn => (Some(th::WARN_SOFT), None, th::WARN),
            BadgeKind::Bad => (Some(th::BAD_SOFT), None, th::BAD),
            BadgeKind::Gold => (Some(th::GOLD_SOFT), None, th::GOLD),
        };
        let radius = th::R_SM as f32;
        if let Some(fill) = fill {
            self.cv.fill_round_rect(rect, radius, fill);
        }
        if let Some(border) = border {
            self.cv.stroke_round_rect(rect, radius, border, 1.0);
        }
        let inner = Rc::new(rect.x + 4, rect.y, (rect.w - 8).max(0), rect.h);
        self.text_center(inner, label, Font::medium(12), text);
    }

    /// Draws a banner: 8 px radius, 3 px left state bar, tinted background.
    pub fn banner(&mut self, rect: Rc, kind: BannerKind, text: &str) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let (bg, bar) = match kind {
            BannerKind::Info => (th::SURFACE, th::ACCENT),
            BannerKind::Ok => (th::OK_SOFT, th::OK),
            BannerKind::Warn => (th::WARN_SOFT, th::WARN),
            BannerKind::Bad => (th::BAD_SOFT, th::BAD),
        };
        let radius = th::R_UI as f32;
        self.cv.fill_round_rect(rect, radius, bg);
        if matches!(kind, BannerKind::Info) {
            self.cv.stroke_round_rect(rect, radius, th::LINE, 1.0);
        }
        if rect.h >= 8 {
            self.cv.fill_round_rect(Rc::new(rect.x + 1, rect.y + 3, 3, rect.h - 6), 1.5, bar);
        }
        let tr = Rc::new(rect.x + 14, rect.y + 3, (rect.w - 24).max(0), (rect.h - 6).max(0));
        self.text_left(tr, text, Font::medium(13), th::FG);
    }

    /// Segmented control (2-4 options). Returns the clicked segment index.
    pub fn segmented(&mut self, id: Id, rect: Rc, labels: &[&str], selected: usize, enabled: bool) -> Option<usize> {
        if labels.is_empty() || rect.w <= 0 || rect.h <= 0 {
            return None;
        }
        let radius = th::R_SM as f32 + 4.0;
        self.cv.fill_round_rect(rect, radius, th::BG_SUNKEN);
        self.cv.stroke_round_rect(rect, radius, if enabled { th::LINE } else { th::tint(th::LINE, 128) }, 1.0);
        let inner = rect.inset(3);
        let n = labels.len() as i32;
        let seg_w = inner.w / n.max(1);
        let mut clicked = None;
        let mut focused: Option<Rc> = None;
        for (i, label) in labels.iter().enumerate() {
            let sx = inner.x + i as i32 * seg_w;
            let sw = if i as i32 == n - 1 { inner.right() - sx } else { seg_w };
            let seg = Rc::new(sx, inner.y, sw, inner.h);
            let sid = child_id(id, i);
            let on = i == selected;
            let hov = enabled && self.pointer_in(seg);
            if on {
                self.cv.fill_round_rect(seg, th::R_SM as f32, th::SURFACE_2);
                self.cv.stroke_round_rect(seg, th::R_SM as f32, th::LINE_STRONG, 1.0);
            } else if hov {
                self.cv.fill_round_rect(seg, th::R_SM as f32, th::SURFACE);
            }
            let col = if !enabled {
                th::tint(th::DIM, 128)
            } else if on || hov {
                th::FG_TITLE
            } else {
                th::DIM
            };
            let lr = Rc::new(seg.x + 4, seg.y, (seg.w - 8).max(0), seg.h);
            self.text_center(lr, label, Font::medium(13), col);
            self.add_hit(sid, seg, enabled, true);
            if enabled && self.state.focus == Some(sid) {
                focused = Some(seg);
            }
            if enabled && self.clicked == Some(sid) {
                clicked = Some(i);
            }
        }
        if enabled {
            // Hits are child ids, so keyboard focus lands on one segment.
            if let Some(seg) = focused {
                self.draw_focus_ring(seg, th::R_SM as f32);
            }
            if self.state.focus == Some(id) {
                self.draw_focus_ring(rect, radius);
            }
        }
        clicked
    }

    /// Underline tabs. Returns the clicked tab index.
    pub fn tabs(&mut self, id: Id, rect: Rc, labels: &[&str], selected: usize, enabled: bool) -> Option<usize> {
        if labels.is_empty() || rect.w <= 0 || rect.h <= 0 {
            return None;
        }
        let n = labels.len() as i32;
        let w = rect.w / n.max(1);
        let line_y = rect.bottom() - 1;
        self.cv.fill_rect(Rc::new(rect.x, line_y, rect.w, 1), th::LINE);
        let mut clicked = None;
        let mut focused: Option<Rc> = None;
        for (i, label) in labels.iter().enumerate() {
            let tx = rect.x + i as i32 * w;
            let tw = if i as i32 == n - 1 { rect.right() - tx } else { w };
            let tab = Rc::new(tx, rect.y, tw, rect.h - 2);
            let tid = child_id(id, i);
            let on = i == selected;
            let hov = enabled && self.pointer_in(tab);
            let col = if !enabled {
                th::tint(th::DIM, 128)
            } else if on || hov {
                th::FG_TITLE
            } else {
                th::DIM
            };
            let lr = Rc::new(tab.x + 6, tab.y, (tab.w - 12).max(0), tab.h);
            self.text_center(lr, label, Font::new(14, if on { 600 } else { 500 }), col);
            if on {
                self.cv.fill_round_rect(Rc::new(tab.x + 8, line_y - 1, (tab.w - 16).max(0), 2), 1.0, if enabled { th::ACCENT } else { th::tint(th::ACCENT, 128) });
            }
            self.add_hit(tid, tab, enabled, true);
            if enabled && self.state.focus == Some(tid) {
                focused = Some(tab);
            }
            if enabled && self.clicked == Some(tid) {
                clicked = Some(i);
            }
        }
        if enabled {
            // Hits are child ids, so keyboard focus lands on one tab.
            if let Some(tab) = focused {
                self.draw_focus_ring(tab, th::R_SM as f32);
            }
            if self.state.focus == Some(id) {
                self.draw_focus_ring(rect, th::R_SM as f32);
            }
        }
        clicked
    }

    /// Checkbox/toggle row with a label. Returns true when clicked.
    pub fn toggle(&mut self, id: Id, rect: Rc, label: &str, on: bool, enabled: bool) -> bool {
        if rect.w <= 0 || rect.h <= 0 {
            return false;
        }
        let hovered = enabled && self.pointer_in(rect);
        let focused = self.state.focus == Some(id);
        let box_sz = 18;
        let b = Rc::new(rect.x + 2, rect.y + (rect.h - box_sz) / 2, box_sz, box_sz);
        let (bfill, bborder) = if !enabled {
            (if on { th::tint(th::ACCENT, 100) } else { th::tint(th::BG_SUNKEN, 128) }, th::tint(th::LINE_STRONG, 110))
        } else if on {
            (th::ACCENT, th::ACCENT)
        } else if hovered {
            (th::BG_SUNKEN, th::ACCENT_HI)
        } else {
            (th::BG_SUNKEN, th::LINE_STRONG)
        };
        self.cv.fill_round_rect(b, 4.0, bfill);
        self.cv.stroke_round_rect(b, 4.0, bborder, 1.0);
        if on {
            let col = if enabled { th::ACCENT_INK } else { th::tint(th::ACCENT_INK, 140) };
            let tick = [(b.x as f32 + 4.0, b.y as f32 + 9.0), (b.x as f32 + 7.5, b.y as f32 + 12.5), (b.x as f32 + 14.0, b.y as f32 + 5.5)];
            self.cv.polyline(&tick, col, 2.0);
        }
        let lr = Rc::new(rect.x + 28, rect.y, (rect.w - 28).max(0), rect.h);
        let lcol = if !enabled { th::tint(th::FG, 120) } else if hovered { th::FG_TITLE } else { th::FG };
        self.text_left(lr, label, Font::regular(14), lcol);
        if focused && enabled {
            self.focus_ring(id, rect, th::R_SM as f32);
        }
        self.add_hit(id, rect, enabled, true);
        enabled && self.clicked == Some(id)
    }

    /// Alias of `toggle` for checkbox wording.
    pub fn checkbox(&mut self, id: Id, rect: Rc, label: &str, on: bool, enabled: bool) -> bool {
        self.toggle(id, rect, label, on, enabled)
    }

    /// Draws a field box and registers its hit. `open` draws the accent border
    /// of an open dropdown. Returns true when the field itself was clicked.
    fn draw_field(&mut self, id: Id, rect: Rc, value: &str, kind: FieldKind, enabled: bool, open: bool) -> bool {
        if rect.w <= 0 || rect.h <= 0 {
            return false;
        }
        let hovered = enabled && self.pointer_in(rect);
        let focused = self.state.focus == Some(id);
        let radius = th::R_UI as f32;
        self.cv.fill_round_rect(rect, radius, th::BG_SUNKEN);
        let border = if !enabled {
            th::tint(th::LINE_STRONG, 110)
        } else if focused || open {
            th::ACCENT
        } else if hovered {
            th::rgb(0x4A, 0x43, 0x3C)
        } else {
            th::LINE_STRONG
        };
        self.cv.stroke_round_rect(rect, radius, border, 1.0);
        let pad_r = if matches!(kind, FieldKind::Select) { 32 } else { 12 };
        let tr = Rc::new(rect.x + 12, rect.y, (rect.w - 12 - pad_r).max(0), rect.h);
        let col = if !enabled {
            th::tint(th::FG, 120)
        } else if value.is_empty() {
            th::FAINT
        } else {
            th::FG
        };
        self.text_left(tr, value, Font::regular(14), col);
        if matches!(kind, FieldKind::Select) {
            let cx = rect.right() - 18;
            let cy = rect.y + rect.h / 2;
            let chev = [(cx as f32 - 4.0, cy as f32 - 2.0), (cx as f32, cy as f32 + 2.0), (cx as f32 + 4.0, cy as f32 - 2.0)];
            self.cv.polyline(&chev, if enabled { th::DIM } else { th::tint(th::DIM, 110) }, 1.5);
        }
        if focused && enabled {
            self.focus_ring(id, rect, radius);
        }
        self.add_hit(id, rect, enabled, true);
        enabled && self.clicked == Some(id)
    }

    /// Field/select-style value box. Returns true when clicked (enabled only).
    pub fn field(&mut self, id: Id, rect: Rc, value: &str, kind: FieldKind, enabled: bool) -> bool {
        self.draw_field(id, rect, value, kind, enabled, false)
    }

    /// Select field with a real dropdown list: clicking the field opens the
    /// options in the modal layer, clicking an option selects exactly that
    /// index and closes the list, and an outside click or Esc closes it without
    /// changing anything. Only one dropdown is open at a time; the open state
    /// lives in [`UiState`]. Returns `Some(index)` when an option is chosen this
    /// frame. The option rows use `child_id(id, option_index)` as their hit ids.
    pub fn dropdown(&mut self, id: Id, rect: Rc, value: &str, options: &[&str], selected: usize, enabled: bool) -> Option<usize> {
        if rect.w <= 0 || rect.h <= 0 {
            return None;
        }
        if !enabled {
            if self.state.open_select == Some(id) {
                self.state.close_select();
            }
            self.draw_field(id, rect, value, FieldKind::Select, false, false);
            return None;
        }
        let mut open = self.state.open_select == Some(id);
        let clicked_here = self.clicked == Some(id);
        let _ = self.draw_field(id, rect, value, FieldKind::Select, true, open || clicked_here);
        let mut just_opened = false;
        if clicked_here {
            // While the list is open the field is on layer 0 and cannot resolve a click,
            // so this only happens while closed: open the list.
            if open {
                self.state.close_select();
                open = false;
            } else {
                self.state.open_select = Some(id);
                self.state.select_scroll = 0;
                open = true;
                just_opened = true;
            }
        } else if open {
            if let Some(i) = options.iter().enumerate().find_map(|(i, _)| (self.clicked == Some(child_id(id, i))).then_some(i)) {
                self.state.close_select();
                return Some(i);
            }
            if self.input.click {
                // A click anywhere else (an underlying control included) closes the list.
                self.state.close_select();
                open = false;
            }
        }
        if !open || options.is_empty() {
            return None;
        }
        let client = self.client();
        let bounds = self.clip_stack.last().copied().map_or(client, |c| c.clip(&client));
        if bounds.w <= 0 || bounds.h <= 0 {
            return None;
        }
        let (row_h, pad, max_rows, gap) = (34i32, 4i32, 8usize, 4i32);
        let space_below = (bounds.bottom() - (rect.bottom() + gap)).max(0);
        let space_above = (rect.y - gap - bounds.y).max(0);
        let wanted_rows = options.len().min(max_rows);
        let wanted_h = 2 * pad + wanted_rows as i32 * row_h;
        let fit = |space: i32| ((space - 2 * pad).max(0) / row_h) as usize;
        let mut below = space_below >= wanted_h;
        if !below {
            if space_above >= wanted_h {
                below = false;
            } else {
                below = space_below >= space_above;
            }
        }
        let mut rows_n = fit(if below { space_below } else { space_above }).min(wanted_rows);
        if rows_n == 0 {
            let other = !below;
            rows_n = fit(if other { space_below } else { space_above }).min(wanted_rows);
            if rows_n > 0 {
                below = other;
            }
        }
        if rows_n == 0 {
            self.state.close_select();
            return None;
        }
        let max_scroll = options.len().saturating_sub(rows_n);
        let sel = selected.min(options.len() - 1);
        self.state.select_len = options.len();
        self.state.select_rows = rows_n;
        if just_opened {
            self.state.select_scroll = if sel >= rows_n { sel + 1 - rows_n } else { 0 }.min(max_scroll);
        }
        self.state.select_scroll = self.state.select_scroll.min(max_scroll);
        let font = Font::regular(14);
        let max_label_w = options.iter().map(|o| self.measure(o, font).0.ceil() as i32).max().unwrap_or(0);
        let max_w = (bounds.w - 8).max(40);
        let panel_w = (max_label_w + 36).max(rect.w).clamp(rect.w.min(max_w), max_w);
        let panel_x = rect.x.min(bounds.right() - 4 - panel_w).max(bounds.x + 4);
        let panel_h = 2 * pad + rows_n as i32 * row_h;
        let panel_y = if below {
            (rect.bottom() + gap).min(bounds.bottom() - 2 - panel_h).max(bounds.y + 2)
        } else {
            (rect.y - gap - panel_h).max(bounds.y + 2).min(bounds.bottom() - 2 - panel_h)
        };
        let panel = Rc::new(panel_x, panel_y, panel_w, panel_h);
        // Wheel over the list scrolls a long option list.
        let (px, py) = self.input.pointer;
        if self.input.wheel != 0.0 && panel.contains(px, py) {
            let notches = self.input.wheel.round() as i32;
            self.state.select_scroll = (self.state.select_scroll as i32 - notches).clamp(0, max_scroll as i32) as usize;
        }
        if just_opened {
            self.state.focus = Some(child_id(id, sel));
        }
        let start = self.state.select_scroll.min(max_scroll);
        let clip = self.clip_stack.last().copied();
        let mut rows = Vec::with_capacity(rows_n);
        for r in 0..rows_n {
            let i = start + r;
            let row_rect = Rc::new(panel_x + pad, panel_y + pad + r as i32 * row_h, (panel_w - 2 * pad).max(1), row_h);
            let vis = row_rect.clip(&bounds);
            let hovered = vis.w > 0 && vis.h > 0 && vis.contains(px, py);
            let hit_id = child_id(id, i);
            let focused = self.state.focus == Some(hit_id);
            let saved = self.modal_depth;
            self.modal_depth = self.modal_depth.saturating_add(1);
            self.add_hit(hit_id, row_rect, true, true);
            self.modal_depth = saved;
            rows.push(PendingOption { rect: row_rect, label: options[i].to_string(), selected: i == sel, hovered, focused });
        }
        self.pending_select = Some(PendingSelect { panel, clip, rows });
        None
    }

    /// Paints the queued dropdown list in the modal layer, after every screen
    /// widget, clipped to the screen/clip area it was opened in.
    fn paint_select_popup(&mut self, p: PendingSelect) {
        if p.clip.is_some_and(|c| c.w <= 0 || c.h <= 0) {
            return;
        }
        if let Some(clip) = p.clip {
            self.cv.push_clip(clip);
        }
        let radius = th::R_SM as f32 + 2.0;
        self.cv.fill_round_rect(p.panel, radius, th::SURFACE_2);
        self.cv.stroke_round_rect(p.panel, radius, th::LINE_STRONG, 1.0);
        for row in p.rows {
            let r = row.rect;
            if row.selected {
                self.cv.fill_round_rect(r, th::R_SM as f32, th::ACCENT_SOFT);
            } else if row.hovered {
                self.cv.fill_round_rect(r, th::R_SM as f32, th::SURFACE_3);
            }
            if row.focused {
                self.cv.stroke_round_rect(r, th::R_SM as f32, th::ACCENT, 1.5);
            }
            let tr = Rc::new(r.x + 12, r.y + 5, (r.w - 24).max(0), (r.h - 10).max(0));
            let col = if row.selected {
                th::ACCENT_HI
            } else if row.hovered {
                th::FG_TITLE
            } else {
                th::FG
            };
            let font = if row.selected { Font::medium(14) } else { Font::regular(14) };
            self.text_left(tr, &row.label, font, col);
        }
        if p.clip.is_some() {
            self.cv.pop_clip();
        }
    }

    /// Card container: surface fill, hairline border, 12 px radius, 20 px
    /// padding and an optional 15 px/600 title. Passes the inner content rect
    /// (below the title when present) to `f`.
    pub fn card(&mut self, rect: Rc, title: &str, f: impl FnOnce(&mut Ui, Rc)) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let radius = th::R_CARD as f32;
        self.cv.fill_round_rect(rect, radius, th::SURFACE);
        self.cv.stroke_round_rect(rect, radius, th::LINE, 1.0);
        if rect.w > 2 * th::R_CARD {
            self.cv.fill_rect(Rc::new(rect.x + th::R_CARD, rect.y + 1, rect.w - 2 * th::R_CARD, 1), th::tint(th::FG_TITLE, 9));
        }
        self.record_container(rect, if title.is_empty() { "card" } else { title });
        let pad = th::S5;
        let inner = Rc::new(rect.x + pad, rect.y + pad, (rect.w - 2 * pad).max(0), (rect.h - 2 * pad).max(0));
        let content = if title.is_empty() {
            inner
        } else {
            if inner.w > 0 && inner.h >= 28 {
                self.text_left(Rc::new(inner.x, inner.y, inner.w, 22), title, Font::semibold(15), th::FG_TITLE);
            }
            Rc::new(inner.x, inner.y + 30, inner.w, (inner.h - 30).max(0))
        };
        f(self, content);
    }

    /// Stat tile: surface card, accent rule with a dot, label and value.
    pub fn stat_tile(&mut self, rect: Rc, label: &str, value: &str) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let radius = th::R_CARD as f32;
        self.cv.fill_round_rect(rect, radius, th::SURFACE);
        self.cv.stroke_round_rect(rect, radius, th::LINE, 1.0);
        let compact = rect.h < 72;
        let line_y = if compact { 7 } else { 12 };
        let line_h = (rect.h - 2 * line_y).max(4);
        self.cv.fill_round_rect(Rc::new(rect.x + 14, rect.y + line_y, 2, line_h), 1.0, th::ACCENT);
        self.cv.ellipse(Rc::new(rect.x + 12, rect.y + line_y - 2, 6, 6), th::ACCENT);
        let tx = rect.x + 26;
        let tw = (rect.w - 38).max(0);
        let (ly, lh, lf, vy, vh, vf) = if compact {
            (5, 16, Font::medium(12), 20, 26, Font::semibold(18))
        } else {
            (10, 18, Font::medium(13), 30, 38, Font::semibold(28))
        };
        self.text_left(Rc::new(tx, rect.y + ly, tw, lh), label, lf, th::DIM);
        self.text_left(Rc::new(tx, rect.y + vy, tw, vh), value, vf, th::FG_TITLE);
        self.record_container(rect, "stat");
    }

    /// Progress bar in the accent colour.
    pub fn progress(&mut self, rect: Rc, frac: f64) {
        self.progress_color(rect, frac, th::ACCENT);
    }

    /// Progress bar with a chosen fill colour.
    pub fn progress_color(&mut self, rect: Rc, frac: f64, color: u32) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let radius = rect.h as f32 / 2.0;
        self.cv.fill_round_rect(rect, radius, th::SURFACE_3);
        let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
        let fw = (rect.w as f64 * f).round() as i32;
        if fw > 0 {
            self.cv.fill_round_rect(Rc::new(rect.x, rect.y, fw, rect.h), radius, color);
        }
    }

    /// Table row with cells, hover/selected surfaces, divider and click. Returns
    /// true when clicked (enabled only).
    pub fn table_row(&mut self, id: Id, rect: Rc, cells: &[Cell], selected: bool, enabled: bool) -> bool {
        if rect.w <= 0 || rect.h <= 0 {
            return false;
        }
        let hovered = enabled && self.pointer_in(rect);
        let radius = th::R_SM as f32;
        if selected {
            self.cv.fill_round_rect(rect, radius, th::SURFACE_2);
            self.cv.stroke_round_rect(rect, radius, th::LINE_STRONG, 1.0);
        } else if hovered {
            self.cv.fill_round_rect(rect, radius, th::tint(th::SURFACE_2, 200));
        }
        self.cv.fill_rect(Rc::new(rect.x + 8, rect.bottom() - 1, (rect.w - 16).max(0), 1), th::LINE);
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
            let col = if enabled { cell.color } else { th::tint(cell.color, 128) };
            self.text(cr, cell.text, cell.font, col, opts);
            x += cell.width;
        }
        if self.state.focus == Some(id) && enabled {
            self.focus_ring(id, rect, radius);
        }
        self.add_hit(id, rect, enabled, true);
        enabled && self.clicked == Some(id)
    }
}

/// A small, violation-free demo screen that exercises every widget. Used by
/// the kit tests and the screenshot exporter.
pub fn demo_screen(ui: &mut Ui) {
    ui.text_left(Rc::new(40, 26, 520, 36), "Medusa Bench kit", Font::semibold(28), th::FG_TITLE);
    ui.text_left(Rc::new(40, 66, 760, 22), "Inter type, warm palette, measured layout and reusable widgets.", Font::regular(14), th::DIM);

    ui.card(Rc::new(40, 104, 500, 268), "Buttons and inputs", |ui, c| {
        ui.button(id_of("btn-primary"), Rc::new(c.x, c.y, 132, ButtonSize::Md.height()), "Primary", ButtonKind::Primary, ButtonSize::Md, true);
        ui.button(id_of("btn-default"), Rc::new(c.x + 142, c.y, 120, 36), "Default", ButtonKind::Default, ButtonSize::Md, true);
        ui.button(id_of("btn-ghost"), Rc::new(c.x + 272, c.y, 88, 36), "Ghost", ButtonKind::Ghost, ButtonSize::Md, true);
        ui.button(id_of("btn-danger"), Rc::new(c.x, c.y + 46, 120, 36), "Danger", ButtonKind::Danger, ButtonSize::Md, true);
        ui.button(id_of("btn-disabled"), Rc::new(c.x + 130, c.y + 46, 120, 36), "Disabled", ButtonKind::Default, ButtonSize::Md, false);
        ui.button(id_of("btn-sm"), Rc::new(c.x + 260, c.y + 50, 84, 28), "Small", ButtonKind::Default, ButtonSize::Sm, true);
        ui.toggle(id_of("toggle-a"), Rc::new(c.x, c.y + 96, 200, 26), "Record frame times", true, true);
        ui.toggle(id_of("toggle-b"), Rc::new(c.x + 220, c.y + 96, 200, 26), "Quick mode", false, true);
        ui.field(id_of("field-a"), Rc::new(c.x, c.y + 134, 210, 36), "Fixed preset", FieldKind::Input, true);
        ui.field(id_of("field-b"), Rc::new(c.x + 222, c.y + 134, 190, 36), "1440p", FieldKind::Select, true);
        ui.text_left(Rc::new(c.x, c.y + 178, 280, 20), "Setup options above change the result.", Font::regular(13), th::DIM);
    });

    ui.card(Rc::new(556, 104, 524, 268), "Badges, banners and tabs", |ui, c| {
        let _ = ui.segmented(id_of("seg"), Rc::new(c.x, c.y, 220, 36), &["Fixed", "Personal"], 0, true);
        ui.tabs(id_of("tabs"), Rc::new(c.x + 240, c.y, 260, 36), &["Overview", "Details", "Logs"], 0, true);
        let by = c.y + 42;
        for (i, (label, kind, w)) in [("Neutral", BadgeKind::Neutral, 76), ("New", BadgeKind::Accent, 56), ("Valid", BadgeKind::Ok, 62), ("Flagged", BadgeKind::Warn, 78), ("Invalid", BadgeKind::Bad, 70), ("Gold", BadgeKind::Gold, 58)].into_iter().enumerate() {
            let x = c.x + (i as i32) * 78;
            ui.badge(Rc::new(x, by, w, 24), label, kind);
        }
        ui.banner(Rc::new(c.x, c.y + 70, c.w, 40), BannerKind::Info, "Valid run. Nothing to flag.");
        ui.banner(Rc::new(c.x, c.y + 114, c.w, 40), BannerKind::Warn, "One scene was flagged: check the warnings.");
        ui.progress(Rc::new(c.x, c.y + 158, c.w, 8), 0.62);
        ui.text_left(Rc::new(c.x, c.y + 166, c.w, 18), "62 percent of the run is done.", Font::regular(13), th::DIM);
    });

    ui.stat_tile(Rc::new(40, 392, 250, 90), "Median frames per second", "72.4");
    ui.stat_tile(Rc::new(306, 392, 250, 90), "1 percent low", "48.1");
    ui.stat_tile(Rc::new(572, 392, 250, 90), "Score", "100.0");
    ui.stat_tile(Rc::new(838, 392, 242, 90), "Stutter rate", "2.1/min");

    ui.card(Rc::new(40, 502, 500, 246), "Results table", |ui, c| {
        ui.table_row(id_of("row-1"), Rc::new(c.x, c.y, c.w, 34), &[Cell::text("Run", 160), Cell::num("Score", 80).strong(), Cell::num("1 % low", 100), Cell::num("Stutters", 100)], true, true);
        ui.table_row(id_of("row-2"), Rc::new(c.x, c.y + 36, c.w, 34), &[Cell::text("Flights", 160), Cell::num("100.2", 80).strong(), Cell::num("51.0", 100), Cell::num("1.8", 100)], false, true);
        ui.table_row(id_of("row-3"), Rc::new(c.x, c.y + 72, c.w, 34), &[Cell::text("Driving", 160), Cell::num("98.7", 80).strong(), Cell::num("46.2", 100), Cell::num("2.6", 100)], false, true);
        ui.table_row(id_of("row-4"), Rc::new(c.x, c.y + 108, c.w, 34), &[Cell::text("Explosions", 160), Cell::num("97.5", 80).strong(), Cell::num("44.9", 100), Cell::num("2.1", 100)], false, true);
    });

    ui.card(Rc::new(556, 502, 524, 246), "Scroll list", |ui, c| {
        let rows = 9;
        ui.scroll_area("kit-demo-scroll", Rc::new(c.x, c.y, c.w, c.h), rows * 40, |ui, inner| {
            for i in 0..rows {
                let r = Rc::new(inner.x, inner.y + i * 40, inner.w, 36);
                ui.table_row(id_of(&format!("srow-{i}")), r, &[Cell::text("Entry", 60), Cell::num("72.4", 130), Cell::num("48.1", 130)], i == 0, true);
            }
        });
    });

    ui.text_left(Rc::new(40, 760, 700, 20), "Medusa Bench launcher kit P1", Font::regular(13), th::FAINT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{Canvas, VAlign};

    fn canvas(w: u32, h: u32) -> Canvas {
        let mut c = Canvas::new(w, h, 1.0);
        c.begin_frame(th::BG);
        c
    }

    fn pixel(cv: &Canvas, x: u32, y: u32) -> (u8, u8, u8) {
        let px = cv.snapshot_bgra();
        let (w, _) = cv.logical_size();
        let i = (y as usize * w as usize + x as usize) * 4;
        (px[i + 2], px[i + 1], px[i])
    }

    #[test]
    fn audit_flags_text_overflow_and_ellipsis_allows_horizontal() {
        let mut cv = canvas(420, 160);
        let mut state = UiState::new();
        state.audit = true;
        let long = "This label is much wider than its rectangle";
        {
            let mut ui = Ui::new(&mut cv, &mut state, FrameInput::default());
            ui.text(Rc::new(10, 10, 80, 22), long, Font::regular(14), th::FG, TextOpts::LEFT);
            ui.text(Rc::new(10, 40, 300, 22), "A short line", Font::regular(14), th::FG, TextOpts { align: HAlign::Left, valign: VAlign::Middle, wrap: false, ellipsis: false });
            ui.text(Rc::new(10, 70, 120, 12), "Wrapped text that needs more than one line of space to fit", Font::regular(14), th::FG, TextOpts::WRAP);
            let out = ui.finish();
            let kinds: Vec<ViolationKind> = out.violations.iter().map(|v| v.kind).collect();
            assert!(!kinds.contains(&ViolationKind::TextOverflowX), "ellipsis allows horizontal overflow: {:?}", out.violations);
            assert!(kinds.contains(&ViolationKind::TextOverflowY), "wrapped text too tall is flagged: {:?}", out.violations);
            assert!(!out.texts.is_empty());
            let rec = out.texts.iter().find(|t| t.text == long).unwrap();
            assert!(rec.measured_w > 80.0 && rec.ellipsis);
        }
        let mut cv2 = canvas(420, 60);
        let mut st2 = UiState::new();
        st2.audit = true;
        {
            let no_ellipsis = TextOpts { align: HAlign::Left, valign: VAlign::Middle, wrap: false, ellipsis: false };
            let mut ui = Ui::new(&mut cv2, &mut st2, FrameInput::default());
            ui.text(Rc::new(10, 10, 80, 22), long, Font::regular(14), th::FG, no_ellipsis);
            let out = ui.finish();
            assert!(out.violations.iter().any(|v| v.kind == ViolationKind::TextOverflowX), "{:?}", out.violations);
        }
    }

    #[test]
    fn scroll_area_clamps_wheel_clips_and_skips_hidden_hits() {
        let mut cv = canvas(240, 160);
        let mut state = UiState::new();
        let area = Rc::new(10, 10, 200, 100);
        let rows = 8;
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| -> FrameOutput {
            let mut ui = Ui::new(cv, state, input);
            ui.cv.fill_rect(Rc::new(0, 120, 240, 20), th::SURFACE_2);
            ui.scroll_area("list", area, rows * 40, |ui, inner| {
                ui.cv.fill_rect(Rc::new(inner.x, inner.y, inner.w, rows * 40), th::BG_SUNKEN);
                for i in 0..rows {
                    let r = Rc::new(inner.x, inner.y + i * 40, inner.w, 36);
                    ui.button(id_of(&format!("row-{i}")), r, &format!("Row {i}"), ButtonKind::Default, ButtonSize::Md, true);
                }
            });
            ui.finish()
        };
        // Frame 1: no wheel; only rows intersecting [10, 110) register hits: rows 0, 1, 2 (row 2 is clipped).
        let out = paint(&mut cv, &mut state, FrameInput { pointer: (50, 50), ..Default::default() });
        assert_eq!(out.wheel_target.as_deref(), Some("list"));
        let ids: Vec<Id> = out.hits.iter().map(|h| h.id).collect();
        assert_eq!(ids.len(), 3, "{ids:?}");
        assert_eq!(state.scroll_offset("list"), 0.0);
        // Frame 2: wheel down scrolls by 48 px; row 0 is outside and must not register.
        let out = paint(&mut cv, &mut state, FrameInput { pointer: (50, 50), wheel: -1.0, ..Default::default() });
        assert_eq!(state.scroll_offset("list"), 48.0);
        assert!(!out.hits.iter().any(|h| h.id == id_of("row-0")), "hidden row 0 must not be a hit");
        assert!(out.hits.iter().any(|h| h.id == id_of("row-2")), "visible row 2 is a hit");
        // Huge wheel clamps to content_height - view height (320 - 100 = 220).
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: (50, 50), wheel: -100.0, ..Default::default() });
        assert_eq!(state.scroll_offset("list"), 220.0);
        // Scrolling back up clamps to zero.
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: (50, 50), wheel: 100.0, ..Default::default() });
        assert_eq!(state.scroll_offset("list"), 0.0);
        // Pointer outside the area does not take the wheel and is not the wheel target.
        let out = paint(&mut cv, &mut state, FrameInput { pointer: (230, 150), wheel: -1.0, ..Default::default() });
        assert_eq!(out.wheel_target, None);
        assert_eq!(state.scroll_offset("list"), 0.0);
        // Setting an out-of-range offset from outside is clamped on the next paint.
        state.set_scroll("list", 500.0);
        let _ = paint(&mut cv, &mut state, FrameInput::default());
        assert_eq!(state.scroll_offset("list"), 220.0);
        // Reset to top for the clip pixel check: children extend past the clip but must not paint over y=130.
        state.set_scroll("list", 0.0);
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: (50, 50), ..Default::default() });
        cv.end_frame();
        assert_eq!(pixel(&cv, 50, 130), (0x1D, 0x1A, 0x18), "scroll children were clipped to the viewport");
    }

    #[test]
    fn scroll_area_excluding_keeps_one_wheel_target() {
        let mut cv = canvas(240, 200);
        let mut state = UiState::new();
        let outer = Rc::new(10, 10, 200, 160);
        let inner_box = Rc::new(30, 50, 120, 60);
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| -> FrameOutput {
            let mut ui = Ui::new(cv, state, input);
            ui.scroll_area_excluding("outer", outer, 400, &[inner_box], |ui, inner| {
                ui.cv.fill_rect(Rc::new(inner.x, inner.y, inner.w, 400), th::BG_SUNKEN);
                ui.scroll_area("inner", inner_box, 300, |ui, lin| {
                    ui.cv.fill_rect(Rc::new(lin.x, lin.y, lin.w, 300), th::SURFACE);
                });
            });
            ui.finish()
        };
        // Pointer over the excluded inner rect: only the inner area scrolls.
        let out = paint(&mut cv, &mut state, FrameInput { pointer: (60, 70), wheel: -1.0, ..Default::default() });
        assert_eq!(state.scroll_offset("outer"), 0.0);
        assert_eq!(state.scroll_offset("inner"), 48.0);
        assert_eq!(out.wheel_target.as_deref(), Some("inner"));
        // Pointer over the outer area but outside the exclusion: only the outer area scrolls.
        let out = paint(&mut cv, &mut state, FrameInput { pointer: (20, 20), wheel: -1.0, ..Default::default() });
        assert_eq!(state.scroll_offset("outer"), 48.0);
        assert_eq!(state.scroll_offset("inner"), 48.0);
        assert_eq!(out.wheel_target.as_deref(), Some("outer"));
    }

    #[test]
    fn modal_layer_locks_underlying_hits() {
        let mut cv = canvas(320, 200);
        let mut state = UiState::new();
        let base_r = Rc::new(10, 10, 140, 36);
        let modal_r = Rc::new(10, 90, 140, 36);
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| -> (bool, bool, FrameOutput) {
            let mut ui = Ui::new(cv, state, input);
            let base = ui.button(id_of("base"), base_r, "Base", ButtonKind::Default, ButtonSize::Md, true);
            ui.push_modal();
            assert_eq!(ui.modal_depth(), 1);
            let modal = ui.button(id_of("modal"), modal_r, "Modal", ButtonKind::Primary, ButtonSize::Md, true);
            ui.pop_modal();
            assert_eq!(ui.modal_depth(), 0);
            let out = ui.finish();
            (base, modal, out)
        };
        let (_, _, out1) = paint(&mut cv, &mut state, FrameInput::default());
        assert_eq!(out1.hits.len(), 2);
        assert!(out1.hits.iter().any(|h| h.id == id_of("base") && h.layer == 0));
        assert!(out1.hits.iter().any(|h| h.id == id_of("modal") && h.layer == 1));
        // Click the base button while the modal is open: it is locked out.
        let (base, modal, out2) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 25), click: true, ..Default::default() });
        assert!(!base && !modal, "underlying hit must be locked by the modal layer");
        assert_eq!(out2.clicked, None);
        // Click the modal button: the modal receives it, the base stays false.
        let (base, modal, out3) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 105), click: true, ..Default::default() });
        assert!(!base && modal);
        assert_eq!(out3.clicked, Some(id_of("modal")));
        cv.end_frame();
    }

    #[test]
    fn modal_lock_hides_underlying_hover_and_pressed_visuals() {
        let mut cv = Canvas::new(320, 200, 1.0);
        let mut state = UiState::new();
        let base_r = Rc::new(10, 10, 140, 36);
        let modal_r = Rc::new(10, 90, 140, 36);
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| -> (bool, bool, FrameOutput) {
            cv.begin_frame(th::BG);
            let mut ui = Ui::new(cv, state, input);
            let base = ui.button(id_of("base"), base_r, "Base", ButtonKind::Primary, ButtonSize::Md, true);
            ui.push_modal();
            let modal = ui.button(id_of("modal"), modal_r, "Modal", ButtonKind::Primary, ButtonSize::Md, true);
            ui.pop_modal();
            let out = ui.finish();
            cv.end_frame();
            (base, modal, out)
        };
        // Frame 1: pointer over the base button; the modal layer is registered.
        let (_, _, out1) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 25), ..Default::default() });
        assert!(out1.hits.iter().any(|h| h.id == id_of("modal") && h.layer == 1));
        // Frame 2: the pointer is still over the base button, but the modal locks it.
        let (base, modal, out2) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 25), ..Default::default() });
        assert!(!base && !modal);
        assert_ne!(out2.hot, Some(id_of("base")), "base button must not be hot under a modal");
        assert_eq!(state.hot, None);
        let base_px = pixel(&cv, (base_r.x + 4) as u32, (base_r.y + 4) as u32);
        assert_eq!(base_px, (0xFF, 0x7A, 0x4D), "underlying button draws its normal fill, not the hover fill");
        // Frame 3: clicking the base button under the modal does nothing and shows no pressed fill.
        let (base, modal, out3) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 25), click: true, ..Default::default() });
        assert!(!base && !modal);
        assert_eq!(out3.clicked, None);
        let base_px = pixel(&cv, (base_r.x + 4) as u32, (base_r.y + 4) as u32);
        assert_eq!(base_px, (0xFF, 0x7A, 0x4D), "underlying button draws no pressed fill under a modal");
        // Frame 4: the modal's own button still hovers and shows its hover fill.
        let (base, modal, out4) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 105), ..Default::default() });
        assert!(!base && !modal);
        assert_eq!(out4.hot, Some(id_of("modal")));
        assert_eq!(state.hot, Some(id_of("modal")));
        let modal_px = pixel(&cv, (modal_r.x + 4) as u32, (modal_r.y + 4) as u32);
        assert_eq!(modal_px, (0xFF, 0x9A, 0x76), "modal button shows the hover fill");
        // Frame 5: the modal's own button still clicks.
        let (base, modal, out5) = paint(&mut cv, &mut state, FrameInput { pointer: (30, 105), click: true, ..Default::default() });
        assert!(!base && modal);
        assert_eq!(out5.clicked, Some(id_of("modal")));
    }

    #[test]
    fn segmented_and_tabs_focus_rings_follow_child_hits() {
        let mut cv = Canvas::new(520, 220, 1.0);
        let mut state = UiState::new();
        let seg_ctrl = Rc::new(40, 40, 220, 36);
        let tab_ctrl = Rc::new(40, 110, 240, 36);
        let seg_id = id_of("seg");
        let tab_id = id_of("tabs");
        let paint = |cv: &mut Canvas, state: &mut UiState| -> FrameOutput {
            cv.begin_frame(th::BG);
            let mut ui = Ui::new(cv, state, FrameInput::default());
            ui.segmented(seg_id, seg_ctrl, &["One", "Two"], 0, true);
            ui.tabs(tab_id, tab_ctrl, &["Alpha", "Beta"], 0, true);
            let out = ui.finish();
            cv.end_frame();
            out
        };
        let out = paint(&mut cv, &mut state);
        let order: Vec<Id> = out.hits.iter().map(|h| h.id).collect();
        assert_eq!(order, vec![child_id(seg_id, 0), child_id(seg_id, 1), child_id(tab_id, 0), child_id(tab_id, 1)]);
        // Ring pixels: left stroke of each segment (segments are inset 3 px) and tab.
        let points = [(40u32, 58u32), (147, 58), (37, 127), (157, 127)];
        for (i, &(rx, ry)) in points.iter().enumerate() {
            assert_ne!(pixel(&cv, rx, ry), (0xFF, 0x7A, 0x4D), "no ring before focus at {rx},{ry}");
            let focus = state.cycle_focus(&order, true);
            assert_eq!(focus, Some(order[i]));
            let _ = paint(&mut cv, &mut state);
            assert_eq!(pixel(&cv, rx, ry), (0xFF, 0x7A, 0x4D), "ring on focused hit {i} at {rx},{ry}");
            for (j, &(ox, oy)) in points.iter().enumerate() {
                if j != i {
                    assert_ne!(pixel(&cv, ox, oy), (0xFF, 0x7A, 0x4D), "only the focused hit has a ring ({j} at {ox},{oy})");
                }
            }
        }
        // The legacy control-id focus still rings the whole control.
        state.set_focus(Some(seg_id));
        let _ = paint(&mut cv, &mut state);
        assert_eq!(pixel(&cv, 37, 58), (0xFF, 0x7A, 0x4D), "whole-control focus ring");
    }

    #[test]
    fn widgets_hit_hover_focus_and_visuals() {
        let mut cv = canvas(520, 320);
        let mut state = UiState::new();
        let btn = Rc::new(20, 20, 140, 36);
        let seg = Rc::new(20, 80, 220, 36);
        let tab = Rc::new(20, 130, 240, 36);
        let tog = Rc::new(20, 180, 180, 26);
        let fld = Rc::new(20, 220, 180, 36);
        let row = Rc::new(20, 270, 300, 34);
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| {
            let mut ui = Ui::new(cv, state, input);
            let b = ui.button(id_of("b"), btn, "Start", ButtonKind::Primary, ButtonSize::Md, true);
            let s = ui.segmented(id_of("seg"), seg, &["One", "Two"], 0, true);
            let t = ui.tabs(id_of("tabs"), tab, &["Alpha", "Beta"], 0, true);
            let g = ui.toggle(id_of("tog"), tog, "Option", false, true);
            let f = ui.field(id_of("fld"), fld, "1440p", FieldKind::Select, true);
            let r = ui.table_row(id_of("row"), row, &[Cell::text("Scenes", 140), Cell::num("72.4", 120)], false, true);
            let out = ui.finish();
            (b, s, t, g, f, r, out)
        };
        // Hover: pointer over the primary button; no click yet.
        let (b, _, _, _, _, _, out) = paint(&mut cv, &mut state, FrameInput { pointer: (40, 30), ..Default::default() });
        assert!(!b);
        assert_eq!(out.hot, Some(id_of("b")));
        assert_eq!(state.hot, Some(id_of("b")));
        // Click in the next frame (hit list comes from the previous frame).
        let (b, _, _, _, _, _, out) = paint(&mut cv, &mut state, FrameInput { pointer: (40, 30), click: true, ..Default::default() });
        assert!(b);
        assert_eq!(out.clicked, Some(id_of("b")));
        // Segment, tab, toggle, field, table row clicks.
        let (_, s, _, _, _, _, _) = paint(&mut cv, &mut state, FrameInput { pointer: (190, 90), click: true, ..Default::default() });
        assert_eq!(s, Some(1));
        let (_, _, t, _, _, _, _) = paint(&mut cv, &mut state, FrameInput { pointer: (200, 140), click: true, ..Default::default() });
        assert_eq!(t, Some(1));
        let (_, _, _, g, _, _, _) = paint(&mut cv, &mut state, FrameInput { pointer: (40, 190), click: true, ..Default::default() });
        assert!(g);
        let (_, _, _, _, f, _, _) = paint(&mut cv, &mut state, FrameInput { pointer: (40, 230), click: true, ..Default::default() });
        assert!(f);
        let (_, _, _, _, _, r, _) = paint(&mut cv, &mut state, FrameInput { pointer: (60, 280), click: true, ..Default::default() });
        assert!(r);
        // Visual check: primary button fill is accent (sample near a corner inside the fill).
        cv.end_frame();
        let (r, g, b) = pixel(&cv, 23, 23);
        assert_eq!((r, g, b), (0xFF, 0x7A, 0x4D), "primary button uses the accent fill");
        // Focus ring appears only when the keyboard focus matches the widget.
        let paint_focus = |cv: &mut Canvas, state: &mut UiState| {
            let mut ui = Ui::new(cv, state, FrameInput::default());
            ui.button(id_of("b"), btn, "Start", ButtonKind::Primary, ButtonSize::Md, true);
            ui.finish();
        };
        state.set_focus(None);
        cv.begin_frame(th::BG);
        paint_focus(&mut cv, &mut state);
        cv.end_frame();
        let without = pixel(&cv, btn.x as u32 - 3, (btn.y + btn.h / 2) as u32);
        assert_eq!(without, (0x0D, 0x0C, 0x0B), "no ring without keyboard focus");
        state.set_focus(Some(id_of("b")));
        cv.begin_frame(th::BG);
        paint_focus(&mut cv, &mut state);
        cv.end_frame();
        let with = pixel(&cv, btn.x as u32 - 3, (btn.y + btn.h / 2) as u32);
        assert_eq!(with, (0xFF, 0x7A, 0x4D), "2 px accent ring on keyboard focus");
    }

    #[test]
    fn audit_violations_detects_good_demo_and_bad_layouts() {
        let mut cv = canvas(1120, 800);
        let mut state = UiState::new();
        state.audit = true;
        {
            let mut ui = Ui::new(&mut cv, &mut state, FrameInput::default());
            demo_screen(&mut ui);
            let out = ui.finish();
            assert!(out.violations.is_empty(), "demo screen violations: {:#?}", out.violations);
            assert!(out.texts.len() > 20, "texts were recorded");
            assert!(out.containers.len() >= 4, "containers were recorded");
            assert!(out.hits.len() >= 12, "hits were recorded");
            let b = out.hits.iter().find(|h| h.id == id_of("btn-primary")).unwrap();
            assert!(b.rect.within(&Rc::new(0, 0, 1120, 800)));
        }
        cv.end_frame();
        // A deliberately bad layout: overlapping leaf hits and a hit outside the client.
        let mut cv = canvas(300, 200);
        let mut state = UiState::new();
        state.audit = true;
        {
            let mut ui = Ui::new(&mut cv, &mut state, FrameInput::default());
            ui.button(1, Rc::new(10, 10, 120, 36), "One", ButtonKind::Default, ButtonSize::Md, true);
            ui.button(2, Rc::new(60, 20, 120, 36), "Two", ButtonKind::Default, ButtonSize::Md, true);
            ui.button(3, Rc::new(260, 10, 100, 36), "Out", ButtonKind::Default, ButtonSize::Md, true);
            ui.text(Rc::new(10, 80, 40, 18), "Too wide for its box", Font::regular(14), th::FG, TextOpts { align: HAlign::Left, valign: VAlign::Middle, wrap: false, ellipsis: false });
            let out = ui.finish();
            let kinds: Vec<ViolationKind> = out.violations.iter().map(|v| v.kind).collect();
            assert!(kinds.contains(&ViolationKind::OverlappingHits), "{:?}", out.violations);
            assert!(kinds.contains(&ViolationKind::HitOutsideClient), "{:?}", out.violations);
            assert!(kinds.contains(&ViolationKind::TextOverflowX), "{:?}", out.violations);
        }
        cv.end_frame();
        // A clean two-button row reports no violations.
        let out = {
            let mut ui = Ui::new(&mut cv, &mut state, FrameInput::default());
            ui.button(1, Rc::new(10, 10, 120, 36), "One", ButtonKind::Default, ButtonSize::Md, true);
            ui.button(2, Rc::new(150, 10, 120, 36), "Two", ButtonKind::Default, ButtonSize::Md, true);
            ui.finish()
        };
        assert!(out.violations.is_empty(), "{:?}", out.violations);
    }

    #[test]
    fn dropdown_opens_selects_one_exact_option_and_closes_without_changing() {
        let mut cv = Canvas::new(480, 320, 1.0);
        let mut state = UiState::new();
        state.audit = true;
        let first = id_of("drop-one");
        let second = id_of("drop-two");
        let r1 = Rc::new(20, 20, 200, 36);
        let r2 = Rc::new(260, 20, 180, 36);
        let opts1 = ["Alpha", "Beta", "Gamma"];
        let opts2 = ["One", "Two", "Three"];
        let paint = |cv: &mut Canvas, state: &mut UiState, input: FrameInput| -> (Option<usize>, Option<usize>, FrameOutput) {
            cv.begin_frame(th::BG);
            let mut ui = Ui::new(cv, state, input);
            let a = ui.dropdown(first, r1, "Alpha", &opts1, 0, true);
            let b = ui.dropdown(second, r2, "Two", &opts2, 1, true);
            let out = ui.finish();
            cv.end_frame();
            (a, b, out)
        };
        let c1 = (r1.x + r1.w / 2, r1.y + r1.h / 2);
        let c2 = (r2.x + r2.w / 2, r2.y + r2.h / 2);
        // Closed: fields are hits, no option rows, no option text.
        let (_, _, out) = paint(&mut cv, &mut state, FrameInput::default());
        assert!(out.hits.iter().any(|h| h.id == first && h.layer == 0));
        assert!(!out.hits.iter().any(|h| h.id == child_id(first, 0)));
        assert!(!out.texts.iter().any(|t| t.text == "Gamma"), "closed list draws no options");
        assert!(out.violations.is_empty(), "{:?}", out.violations);
        // Click field one: the list opens on the modal layer with all options.
        let (_, _, out) = paint(&mut cv, &mut state, FrameInput { pointer: c1, click: true, ..Default::default() });
        assert_eq!(state.open_select(), Some(first));
        assert_eq!(out.clicked, Some(first), "the opening click is the field's");
        for i in 0..opts1.len() {
            assert!(out.hits.iter().any(|h| h.id == child_id(first, i) && h.layer == 1), "option {i}");
        }
        assert!(out.texts.iter().any(|t| t.text == "Gamma"));
        assert!(out.violations.is_empty(), "open list audit: {:?}", out.violations);
        // Pick option index 2 exactly (a cycling control would have picked 1).
        let g = out.hits.iter().find(|h| h.id == child_id(first, 2)).unwrap().rect;
        let (a, b, out) = paint(&mut cv, &mut state, FrameInput { pointer: (g.x + g.w / 2, g.y + g.h / 2), click: true, ..Default::default() });
        assert_eq!((a, b), (Some(2), None));
        assert_eq!(state.open_select(), None);
        assert!(!out.hits.iter().any(|h| h.id == child_id(first, 0) && h.layer == 1));
        assert!(out.violations.is_empty(), "{:?}", out.violations);
        // Outside click closes without a choice.
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: c1, click: true, ..Default::default() });
        assert_eq!(state.open_select(), Some(first));
        let (a, _, out) = paint(&mut cv, &mut state, FrameInput { pointer: (460, 300), click: true, ..Default::default() });
        assert_eq!(a, None);
        assert_eq!(state.open_select(), None);
        assert!(out.violations.is_empty(), "{:?}", out.violations);
        // Clicking another field while open only closes the first; a second click opens the other.
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: c1, click: true, ..Default::default() });
        let (a, b, out) = paint(&mut cv, &mut state, FrameInput { pointer: c2, click: true, ..Default::default() });
        assert_eq!((a, b), (None, None));
        assert_eq!(state.open_select(), None);
        assert!(out.violations.is_empty(), "{:?}", out.violations);
        let _ = paint(&mut cv, &mut state, FrameInput { pointer: c2, click: true, ..Default::default() });
        assert_eq!(state.open_select(), Some(second));
        let (a, b, out) = paint(&mut cv, &mut state, FrameInput { pointer: c2, click: true, ..Default::default() });
        // Clicking the open field itself closes it.
        assert_eq!((a, b), (None, None));
        assert_eq!(state.open_select(), None);
        assert!(out.violations.is_empty(), "{:?}", out.violations);
        // Esc-style close helper closes an open list without a choice.
        let (_, _, out) = paint(&mut cv, &mut state, FrameInput { pointer: c1, click: true, ..Default::default() });
        assert!(out.hits.iter().any(|h| h.id == child_id(first, 0) && h.layer == 1));
        assert!(state.close_select());
        assert_eq!(state.open_select(), None);
        assert!(!state.close_select());
        let (_, _, out) = paint(&mut cv, &mut state, FrameInput::default());
        assert!(!out.hits.iter().any(|h| h.id == child_id(first, 0)));
    }

    #[test]
    fn tooltip_registry_and_badges_banners_draw_without_hits() {
        let mut cv = canvas(400, 200);
        let mut state = UiState::new();
        let mut ui = Ui::new(&mut cv, &mut state, FrameInput::default());
        ui.badge(Rc::new(10, 10, 70, 24), "Valid", BadgeKind::Ok);
        ui.banner(Rc::new(10, 44, 300, 40), BannerKind::Ok, "All checks passed.");
        let tip_r = Rc::new(10, 100, 120, 20);
        ui.tip(tip_r, "Helpful text");
        ui.text_left(tip_r, "Hover me", Font::regular(14), th::FG);
        let out = ui.finish();
        assert_eq!(out.tips.len(), 1);
        assert_eq!(out.tips[0].1, "Helpful text");
        assert_eq!(out.hits.len(), 0, "badges and banners are not hits");
        assert!(out.violations.is_empty());
        cv.end_frame();
    }
}
