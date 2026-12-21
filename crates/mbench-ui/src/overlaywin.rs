// SPDX-License-Identifier: GPL-3.0-or-later
//! UI-2: the overlay strip (the Medusa logo, scene x/N and stage, scene %,
//! ETA, elapsed and the bar; see `overlay` for the SECUI-4 amendment), a second
//! window of the launcher process. It is a layered, click-through, topmost tool
//! window that is never activated and never takes focus (SECUI-5): unowned,
//! `SW_SHOWNOACTIVATE`, `SWP_NOACTIVATE`, `WM_MOUSEACTIVATE` answers
//! `MA_NOACTIVATE`, `WM_NCHITTEST` answers `HTTRANSPARENT`. It draws only into
//! its own window, at most twice a second, and never touches the game window.
//!
//! Every HUD level (Strip 580 x 60, Advanced 640 x 148, Full 640 x 456; see
//! `hud`) is drawn with the launcher's Direct2D/DirectWrite canvas (embedded
//! Inter) into this one click-through window, repainted only when the frame
//! changed.

use crate::follow::{Follow, Rc};
use crate::gfx::Canvas;
use crate::hud::{self, HudData};
use crate::overlay::HudLevel;
use std::cell::{Cell, RefCell};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, DeleteObject, EndPaint, InvalidateRect, MonitorFromPoint, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE,
    SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::Win32::Graphics::Gdi::SetWindowRgn;

/// Layout in logical pixels (96 dpi); `px` scales it to the window's DPI (G6).
pub const WIDTH: i32 = 580;
/// A little taller strip: the logo, one readable line and a 6 px bar.
pub const HEIGHT: i32 = 60 + hud::NOTE_H;
pub const LOGO_X: i32 = 12;
pub const LOGO_Y: i32 = 9;
pub const LOGO_SIZE: i32 = 42;
pub const TEXT_X: i32 = 66;
pub const TEXT_Y: i32 = 12;
pub const TEXT_W: i32 = WIDTH - TEXT_X - 14;
pub const BAR_X: i32 = 12;
pub const BAR_Y: i32 = 46;
pub const BAR_H: i32 = 6;
const ALPHA: u8 = 200;
/// Strip background: the logo's own dark background, blended warm.
const BG_COLOR: u32 = hud::HUD_BG;
/// The same 256x256 raw BGR logo the launcher header uses (top-down).
const LOGO_BGR: &[u8] = include_bytes!("../assets/logo-sidebar.bgr");
const LOGO_PX: i32 = 256;

// Advanced panel (logical pixels at 96 dpi). The standard strip above stays
// exactly as it was; these constants only apply when the advanced panel is on.
pub const ADV_WIDTH: i32 = 640;
pub const ADV_HEIGHT: i32 = 148 + hud::NOTE_H;
pub const ADV_PAD_X: i32 = 14;
pub const ADV_COL_GAP: i32 = 12;
pub const ADV_TEXT_X: i32 = 66;
pub const ADV_TEXT_W: i32 = ADV_WIDTH - ADV_TEXT_X - ADV_PAD_X;
pub const ADV_HEADER_Y: i32 = 8;
pub const ADV_HEADER_H: i32 = 22;
pub const ADV_SUB_Y: i32 = 31;
pub const ADV_SUB_H: i32 = 18;
pub const ADV_BAR_X: i32 = 12;
pub const ADV_BAR_Y: i32 = 54;
pub const ADV_BAR_H: i32 = 6;
pub const ADV_DIVIDER_Y: i32 = 67;
pub const ADV_LABEL_H: i32 = 13;
pub const ADV_VALUE_H: i32 = 18;
pub const ADV_ROW1_LABEL_Y: i32 = 72;
pub const ADV_ROW1_VALUE_Y: i32 = 85;
pub const ADV_ROW2_LABEL_Y: i32 = 107;
pub const ADV_ROW2_VALUE_Y: i32 = 120;

/// Column `i` (0..3) of the two tile rows: `(x, width)` in logical pixels.
pub fn adv_col(i: usize) -> (i32, i32) {
    let inner = ADV_WIDTH - 2 * ADV_PAD_X;
    let w = (inner - 2 * ADV_COL_GAP) / 3;
    (ADV_PAD_X + i as i32 * (w + ADV_COL_GAP), w)
}

/// Window size in device pixels for a HUD level (Off: the strip size).
pub fn panel_px(level: HudLevel, dpi: u32) -> (i32, i32) {
    let (w, h) = hud::size(level).unwrap_or((WIDTH, HEIGHT));
    (px(w, dpi), px(h, dpi))
}

/// A logical length at `dpi` (96 = 100 %), rounded.
pub fn px(v: i32, dpi: u32) -> i32 {
    (i64::from(v) * i64::from(dpi.max(96)) + 48).div_euclid(96) as i32
}

fn dpi_of(h: HWND) -> u32 {
    // SAFETY: a query on a window handle; 0 for an invalid one, which `px` treats as 96.
    unsafe { GetDpiForWindow(h) }
}

/// DPI of the monitor that holds `rc` (the game window's monitor). The overlay
/// window itself may still be on another monitor before its first move.
fn dpi_for_rect(rc: &RECT) -> Option<u32> {
    let pt = POINT { x: rc.left + (rc.right - rc.left) / 2, y: rc.top + (rc.bottom - rc.top) / 2 };
    // SAFETY: query-only calls on a point and monitor handle.
    unsafe {
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if m.is_invalid() {
            return None;
        }
        let (mut dx, mut dy) = (0u32, 0u32);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).ok()?;
        (dx >= 96).then_some(dx)
    }
}

/// The extended style of the overlay (asserted by a test).
pub const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0);
/// A bare popup: no caption, no owner, no activation.
pub const STYLE: WINDOW_STYLE = WS_POPUP;

#[derive(Default, Clone, PartialEq)]
struct Content {
    level: HudLevel,
    data: HudData,
}

thread_local! {
    static CONTENT: RefCell<Content> = RefCell::new(Content::default());
    // One off-screen Direct2D canvas per paint thread, rebuilt when the DPI
    // scale or the panel size changes (tests render the same canvas directly).
    static ADV_CANVAS: RefCell<Option<(Canvas, u32, u32, f64)>> = const { RefCell::new(None) };
    // The DPI of the game monitor chosen by `present`; the window reports the
    // old monitor's DPI until it has moved there.
    static PAINT_DPI: Cell<u32> = const { Cell::new(0) };
}

pub struct Overlay {
    hwnd: HWND,
    shown: bool,
    follow: Follow,
    content: Content,
    /// (width, height) of the rounded window region currently set, in pixels.
    region: (i32, i32),
}

/// Corner radius in pixels for a DPI (96 = 100 %; 0 means unknown/96).
fn corner_radius(dpi: u32) -> i32 {
    px(18, dpi).max(2)
}

/// Gives the overlay rounded corners (the region is owned by the system once set).
fn set_round_region(h: HWND, w: i32, h_: i32, dpi: u32) {
    if w <= 0 || h_ <= 0 {
        return;
    }
    // SAFETY: creates a GDI region and hands it to this process's own window;
    // on success the system owns the region, otherwise it is deleted here.
    unsafe {
        // Scale the corner with the target monitor's DPI (falls back to 96 dpi).
        let corner = corner_radius(dpi);
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h_ + 1, corner, corner);
        if rgn.is_invalid() {
            return;
        }
        if SetWindowRgn(h, Some(rgn), true) == 0 {
            let _ = DeleteObject(rgn.into());
        }
    }
}

/// The embedded logo as top-down BGRA for the Direct2D canvas.
pub(crate) fn logo_bgra() -> &'static [u8] {
    static BGRA: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BGRA.get_or_init(|| {
        if LOGO_BGR.len() != (LOGO_PX * LOGO_PX * 3) as usize {
            return Vec::new();
        }
        let mut v = Vec::with_capacity((LOGO_PX * LOGO_PX * 4) as usize);
        for p in LOGO_BGR.as_chunks::<3>().0 {
            v.extend_from_slice(&[p[0], p[1], p[2], 0xFF]);
        }
        v
    })
}

/// Paints the HUD level for the window's DC using a cached off-screen
/// canvas at the window's DPI scale.
fn paint_window(dc: windows::Win32::Graphics::Gdi::HDC, dpi: u32, c: &Content) {
    let scale = f64::from(dpi.max(96)) / 96.0;
    let (pw, ph) = panel_px(c.level, dpi);
    let (pw, ph) = (pw.max(1) as u32, ph.max(1) as u32);
    ADV_CANVAS.with(|slot| {
        let mut guard = slot.borrow_mut();
        let rebuild = guard.as_ref().is_none_or(|(c, w, h, s)| *w != pw || *h != ph || *s != scale || c.scale() != scale);
        if rebuild {
            *guard = Some((Canvas::new(pw, ph, scale), pw, ph, scale));
        }
        if let Some((cv, _, _, _)) = guard.as_mut() {
            cv.begin_frame(BG_COLOR);
            hud::paint(cv, c.level, &c.data);
            cv.end_frame();
            cv.present(dc, pw as i32, ph as i32);
        }
    });
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let c = CONTENT.with(|c| c.borrow().clone());
            // SAFETY: standard paint sequence on this window.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let chosen = PAINT_DPI.with(|c| c.get());
                let dpi = if chosen >= 96 { chosen } else { dpi_of(h) };
                paint_window(dc, dpi, &c);
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}

impl Overlay {
    pub fn create() -> Option<Overlay> {
        // SAFETY: class registration and window creation with constants; the
        // window has no owner and is created hidden.
        unsafe {
            let inst = GetModuleHandleW(None).ok()?;
            let class = w!("MedusaBenchOverlay");
            let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(EX_STYLE, class, w!(""), STYLE, 0, 0, WIDTH, HEIGHT, None, None, Some(inst.into()), None).ok()?;
            SetLayeredWindowAttributes(hwnd, COLORREF(0), ALPHA, LWA_ALPHA).ok()?;
            // No display affinity: the strip must show in screen recordings,
            // streams and remote-desktop tools. It can therefore also appear in
            // a scene still's corner (mbench-sweep shot.rs pins this).
            Some(Overlay { hwnd, shown: false, follow: Follow::new(), content: Content::default(), region: (0, 0) })
        }
    }

    /// Show `level` (never activating) at the top-left of `game`. Off hides.
    pub fn show(&mut self, game: &RECT, level: HudLevel, data: &HudData) {
        if !level.on() {
            self.hide();
            return;
        }
        self.present(game, Content { level, data: data.clone() });
    }

    fn present(&mut self, game: &RECT, c: Content) {
        let changed = c != self.content;
        self.content = c.clone();
        CONTENT.with(|x| *x.borrow_mut() = c);
        let rc = Rc { left: game.left, top: game.top, right: game.right, bottom: game.bottom };
        // e2: size and place the strip for the monitor the game window is on,
        // not the DPI of the monitor the overlay window happened to be created on.
        let dpi = dpi_for_rect(game).or_else(|| {
            let d = dpi_of(self.hwnd);
            (d >= 96).then_some(d)
        }).unwrap_or(96);
        let (ww, hh) = panel_px(self.content.level, dpi);
        let margin = px(crate::follow::MARGIN, dpi);
        let size_changed = self.region != (ww, hh);
        let Some(step) = self.follow.tick_with_margin(Some(&rc), ww, hh, margin) else { return };
        PAINT_DPI.with(|c| c.set(dpi));
        // SAFETY: positions, shapes and shows this process's own window without activation.
        unsafe {
            if size_changed {
                set_round_region(self.hwnd, ww, hh, dpi);
                self.region = (ww, hh);
            }
            if step.move_to.is_some() || step.reassert || !self.shown || size_changed {
                let (x, y) = step.move_to.unwrap_or_else(|| crate::follow::place_with_margin(&rc, ww, hh, margin));
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, ww, hh, SET_WINDOW_POS_FLAGS(SWP_NOACTIVATE.0));
            }
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.shown = true;
            }
            if changed {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub fn hide(&mut self) {
        self.follow.tick(None, WIDTH, HEIGHT);
        if self.shown {
            // SAFETY: hides this process's own window.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.shown = false;
        }
    }

    pub fn visible(&self) -> bool {
        self.shown
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: destroys this process's own window.
        let _ = unsafe { DestroyWindow(self.hwnd) };
        release_thread_canvas();
    }
}

/// Drops this thread's off-screen overlay canvas and its Direct2D objects.
///
/// It must not be left to the thread-local destructor: on the launcher's main
/// thread that destructor runs inside `ExitProcess`, where DXGI refuses the
/// release by raising exception 0x87a (DXGI_ERROR_INVALID_CALL), which Windows
/// records as an application crash on every close after a run.
pub(crate) fn release_thread_canvas() {
    let canvas = ADV_CANVAS.try_with(|slot| slot.try_borrow_mut().ok().and_then(|mut s| s.take())).ok().flatten();
    drop(canvas);
}

/// Tests: paint one advanced panel into this thread's canvas, as a run does.
#[cfg(test)]
pub(crate) fn fill_thread_canvas_for_test() -> bool {
    let c = Content { level: HudLevel::Advanced, data: HudData::live(&crate::hud::tests::detail(), Some(&crate::hud::tests::live_frame()), false, Vec::new(), 30) };
    let (pw, ph) = panel_px(c.level, 96);
    ADV_CANVAS.with(|slot| {
        let mut cv = Canvas::new(pw.max(1) as u32, ph.max(1) as u32, 1.0);
        cv.begin_frame(BG_COLOR);
        hud::paint(&mut cv, c.level, &c.data);
        cv.end_frame();
        let ok = cv.has_backend();
        *slot.borrow_mut() = Some((cv, pw as u32, ph as u32, 1.0));
        ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_APPWINDOW, WS_CAPTION, WS_CHILD};

    fn sample() -> HudData {
        HudData::live(&crate::hud::tests::detail(), Some(&crate::hud::tests::live_frame()), false, Vec::new(), 30)
    }

    #[test]
    fn px_scales_with_dpi() {
        assert_eq!(px(WIDTH, 96), WIDTH);
        assert_eq!(px(480, 144), 720);
        assert_eq!(px(HEIGHT, 192), 2 * HEIGHT);
        assert_eq!(px(10, 0), 10, "an unknown dpi means 100 %");
        assert_eq!(px(5, 120), 6);
        assert_eq!(corner_radius(96), 18);
        assert_eq!(corner_radius(144), 27, "corner scales with the window's DPI");
        assert_eq!(corner_radius(192), 36);
        assert_eq!(corner_radius(0), 18, "unknown DPI falls back to 96");
    }

    #[test]
    fn strip_layout_fits_the_logo_and_line() {
        assert_eq!(LOGO_BGR.len(), (LOGO_PX * LOGO_PX * 3) as usize);
        assert!(LOGO_BGR[..3].iter().all(|&b| b < 40), "the logo background blends with the strip");
        assert!(LOGO_BGR.iter().any(|&b| b > 200), "cream line art present");
        // Logo, text and bar sit inside the strip without touching each other.
        for dpi in [96u32, 120, 144, 192] {
            assert!(px(LOGO_X + LOGO_SIZE, dpi) < px(TEXT_X, dpi));
            assert!(px(TEXT_X + TEXT_W, dpi) <= px(WIDTH, dpi));
            assert!(px(TEXT_Y, dpi) > 0 && px(TEXT_Y + 24, dpi) <= px(BAR_Y, dpi));
            assert!(px(LOGO_Y + LOGO_SIZE, dpi) < px(HEIGHT, dpi));
            assert!(px(BAR_Y + BAR_H, dpi) < px(HEIGHT, dpi));
        }
        assert_eq!(px(BAR_H, 192), 12);
    }

    #[test]
    fn extended_style_never_takes_focus_or_clicks() {
        for f in [WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_NOACTIVATE] {
            assert!(EX_STYLE.contains(f), "{f:?}");
        }
        assert!(!EX_STYLE.contains(WS_EX_APPWINDOW));
        assert_eq!(STYLE, WS_POPUP);
        assert_eq!(STYLE.0 & (WS_CAPTION.0 | WS_CHILD.0), 0);
    }

    #[test]
    fn panel_size_and_placement_use_the_target_monitor_dpi() {
        assert_eq!(panel_px(HudLevel::Strip, 96), (580, 80));
        assert_eq!(panel_px(HudLevel::Strip, 144), (870, 120));
        assert_eq!(panel_px(HudLevel::Strip, 192), (1160, 160));
        assert_eq!(panel_px(HudLevel::Advanced, 96), (ADV_WIDTH, ADV_HEIGHT));
        assert_eq!(panel_px(HudLevel::Advanced, 192), (ADV_WIDTH * 2, ADV_HEIGHT * 2));
        // Same game window on a 96 dpi monitor and on a 192 dpi monitor: both
        // the panel size and the placement margin follow that monitor's DPI.
        let game = crate::follow::Rc { left: 100, top: 100, right: 2660, bottom: 1540 };
        let at96 = crate::follow::place_with_margin(&game, panel_px(HudLevel::Advanced, 96).0, panel_px(HudLevel::Advanced, 96).1, px(crate::follow::MARGIN, 96));
        let at192 = crate::follow::place_with_margin(&game, panel_px(HudLevel::Advanced, 192).0, panel_px(HudLevel::Advanced, 192).1, px(crate::follow::MARGIN, 192));
        assert_eq!(at96, (116, 116));
        assert_eq!(at192, (132, 132));
        assert_eq!((px(crate::follow::MARGIN, 96), px(crate::follow::MARGIN, 192)), (16, 32));
        assert!(at192.0 + panel_px(HudLevel::Advanced, 192).0 <= game.right && at192.1 + panel_px(HudLevel::Advanced, 192).1 <= game.bottom);
        // On a smaller game window the scaled panel is still pulled inside.
        let small = crate::follow::Rc { left: 50, top: 50, right: 900, bottom: 700 };
        let p = crate::follow::place_with_margin(&small, panel_px(HudLevel::Advanced, 192).0, panel_px(HudLevel::Advanced, 192).1, px(crate::follow::MARGIN, 192));
        assert_eq!(p, (50, 82));
    }

    #[test]
    fn a_live_window_is_not_hidden_from_screen_capture() {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowDisplayAffinity, WDA_NONE};
        let mut o = Overlay::create().expect("overlay");
        let game = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        o.show(&game, HudLevel::Strip, &sample());
        let mut aff = u32::MAX;
        // SAFETY: query on this process's own overlay window.
        unsafe { GetWindowDisplayAffinity(o.hwnd, &mut aff).expect("display affinity") };
        assert_eq!(aff, WDA_NONE.0, "recordings, streams and remote-desktop tools must see the overlay strip");
        o.hide();
    }

    #[test]
    fn a_live_window_has_the_style_and_never_becomes_foreground() {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowLongW, GWL_EXSTYLE};
        let mut o = Overlay::create().expect("overlay");
        // SAFETY: read-only queries.
        let ex = unsafe { GetWindowLongW(o.hwnd, GWL_EXSTYLE) } as u32;
        assert_eq!(ex & EX_STYLE.0, EX_STYLE.0);
        let before = unsafe { GetForegroundWindow() };
        let game = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        for i in 0..10 {
            let mut d = sample();
            d.pct = i * 10;
            o.show(&game, HudLevel::Strip, &d);
            assert!(o.visible());
            o.hide();
        }
        let after = unsafe { GetForegroundWindow() };
        assert_eq!(before, after, "foreground changed over 10 show/hide cycles");
    }

    #[test]
    fn advanced_panel_keeps_the_click_through_style_and_shows_when_on() {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowLongW, GWL_EXSTYLE};
        let mut o = Overlay::create().expect("overlay");
        // SAFETY: read-only queries.
        let ex = unsafe { GetWindowLongW(o.hwnd, GWL_EXSTYLE) } as u32;
        assert_eq!(ex & EX_STYLE.0, EX_STYLE.0);
        let before = unsafe { GetForegroundWindow() };
        let game = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        let d = sample();
        for level in [HudLevel::Advanced, HudLevel::Full, HudLevel::Strip] {
            o.show(&game, level, &d);
            assert!(o.visible());
            assert_eq!(o.content.level, level);
            assert_eq!(o.region, panel_px(level, dpi_for_rect(&game).unwrap_or(96)), "the window takes the level's size");
        }
        // Off hides the window.
        o.show(&game, HudLevel::Off, &d);
        assert!(!o.visible());
        o.show(&game, HudLevel::Strip, &d);
        o.hide();
        assert!(!o.visible());
        let after = unsafe { GetForegroundWindow() };
        assert_eq!(before, after, "the advanced panel neither activates nor takes focus");
    }

    #[test]
    fn advanced_layout_fits_all_dpi_scales_and_keeps_rows_apart() {
        assert_eq!(panel_px(HudLevel::Strip, 96), (WIDTH, HEIGHT), "the strip keeps its own size");
        assert_eq!(panel_px(HudLevel::Strip, 144), (px(WIDTH, 144), px(HEIGHT, 144)));
        assert_eq!(panel_px(HudLevel::Advanced, 96), (ADV_WIDTH, ADV_HEIGHT));
        // Header, sub line, bar, divider and the two tile rows stack without overlap.
        const {
            assert!(ADV_HEIGHT > HEIGHT && ADV_WIDTH > WIDTH);
            assert!(ADV_HEADER_Y + ADV_HEADER_H <= ADV_SUB_Y);
            assert!(ADV_SUB_Y + ADV_SUB_H <= ADV_BAR_Y);
            assert!(ADV_BAR_Y + ADV_BAR_H <= ADV_DIVIDER_Y);
            assert!(ADV_DIVIDER_Y < ADV_ROW1_LABEL_Y);
            assert!(ADV_ROW1_LABEL_Y + ADV_LABEL_H <= ADV_ROW1_VALUE_Y);
            assert!(ADV_ROW1_VALUE_Y + ADV_VALUE_H <= ADV_ROW2_LABEL_Y);
            assert!(ADV_ROW2_LABEL_Y + ADV_LABEL_H <= ADV_ROW2_VALUE_Y);
            assert!(ADV_ROW2_VALUE_Y + ADV_VALUE_H < ADV_HEIGHT);
            assert!(LOGO_Y + LOGO_SIZE <= ADV_BAR_Y);
            assert!(ADV_TEXT_X > LOGO_X + LOGO_SIZE);
            assert!(ADV_TEXT_X + ADV_TEXT_W < ADV_WIDTH);
        }
        // Three columns fill the panel width with equal gaps and stay inside.
        let (x0, w) = adv_col(0);
        let (x1, _) = adv_col(1);
        let (x2, _) = adv_col(2);
        assert_eq!(x0, ADV_PAD_X);
        assert_eq!(x1 - (x0 + w), ADV_COL_GAP);
        assert_eq!(x2 - x1, w + ADV_COL_GAP);
        assert!(x2 + w <= ADV_WIDTH - ADV_PAD_X);
        // Every scaled pixel rect sits inside the scaled panel at common DPIs.
        for dpi in [96u32, 120, 144, 192] {
            let (pw, ph) = panel_px(HudLevel::Advanced, dpi);
            for (y, h) in [(ADV_HEADER_Y, ADV_HEADER_H), (ADV_SUB_Y, ADV_SUB_H), (ADV_BAR_Y, ADV_BAR_H), (ADV_ROW1_VALUE_Y, ADV_VALUE_H), (ADV_ROW2_VALUE_Y, ADV_VALUE_H)] {
                assert!(px(y, dpi) >= 0 && px(y + h, dpi) <= ph, "dpi {dpi} row {y}+{h} in {ph}");
            }
            for i in 0..3 {
                let (x, w) = adv_col(i);
                assert!(px(x, dpi) >= 0 && px(x + w, dpi) <= pw, "dpi {dpi} col {i}");
            }
        }
    }

    #[test]
    fn every_level_has_its_own_panel_size() {
        assert_eq!(panel_px(HudLevel::Full, 96), (hud::FULL_W, hud::FULL_H));
        assert_eq!(panel_px(HudLevel::Full, 192), (2 * hud::FULL_W, 2 * hud::FULL_H));
        assert_eq!(panel_px(HudLevel::Off, 96), (WIDTH, HEIGHT));
        assert_eq!((hud::STRIP_W, hud::STRIP_H, hud::ADV_W, hud::ADV_H), (WIDTH, HEIGHT, ADV_WIDTH, ADV_HEIGHT));
    }
}
