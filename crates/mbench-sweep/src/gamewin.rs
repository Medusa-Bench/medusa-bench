// SPDX-License-Identifier: GPL-3.0-or-later
//! Phase 0 (PM target, DM-1): read-only facts about the game's top-level
//! window, found by the **verified game pid** only.
//!
//! - [`facts_of`]: `EnumWindows` + per-window queries (`GetWindowThreadProcessId`,
//!   `IsWindowVisible`, `GetWindow(GW_OWNER)`, `GetWindowLongW`, `GetClassNameW`,
//!   `GetClientRect`, `GetWindowRect`, `MonitorFromWindow` + `GetMonitorInfoW`,
//!   `GetForegroundWindow`). Query calls only: nothing is moved, shown, focused
//!   or sent a message.
//! - [`pick`]: the pure rule over those facts (tested without a desktop).
//!
//! Privacy: a [`WinFacts`] keeps no title, no handle and no position. The
//! window and monitor rectangles are compared inside [`facts_of`] (to tell a
//! borderless window from a windowed one) and dropped there; only the client
//! size, the mode word and the foreground flag leave this module.

use std::ffi::c_void;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, WS_CAPTION, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

/// The window mode words (closed set; printed on the card).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WinMode {
    /// A caption or sizing frame.
    Windowed,
    /// No caption or frame, and the window covers its whole monitor (or its work area).
    Borderless,
    /// Neither (a frameless window smaller than its monitor, or minimised).
    Other,
}

impl WinMode {
    pub fn as_str(self) -> &'static str {
        match self {
            WinMode::Windowed => "windowed",
            WinMode::Borderless => "borderless",
            WinMode::Other => "other",
        }
    }
}

/// One top-level window of the pid (no title, handle or position).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinFacts {
    pub visible: bool,
    /// `WS_EX_TOOLWINDOW`, an owner window, or the console class: never the
    /// game's presenting window.
    pub auxiliary: bool,
    pub client_w: u32,
    pub client_h: u32,
    pub mode: WinMode,
    pub foreground: bool,
    /// Minimised (`IsIconic`): never photographed.
    pub minimized: bool,
    /// Whether the window sits on the same monitor as the foreground window
    /// (the primary monitor when there is none). No handle or position leaves
    /// this module.
    pub same_monitor: bool,
}

impl WinFacts {
    /// A candidate for the presenting game window: visible, not auxiliary,
    /// a non-empty client area.
    pub fn candidate(&self) -> bool {
        self.visible && !self.auxiliary && self.client_w > 0 && self.client_h > 0
    }
}

/// The game-window decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// The window query failed (fail closed: never "no window").
    Failed,
    /// The pid owns no candidate window (it does not present).
    None,
    /// The chosen candidate window.
    One(WinFacts),
    /// Two or more candidates tied on the ranking keys (ambiguous; never a guess).
    Many,
}

/// Ranking keys of one candidate: largest client area, then foreground, then
/// same monitor, then not minimised. A genuine tie stays ambiguous.
fn rank_of(f: &WinFacts) -> (u64, bool, bool, bool) {
    (u64::from(f.client_w) * u64::from(f.client_h), f.foreground, f.same_monitor, !f.minimized)
}

/// The best candidate index and whether a tie on all ranking keys remains.
fn pick_best(facts: &[WinFacts]) -> (Option<usize>, bool) {
    let mut best: Option<(usize, WinFacts)> = None;
    let mut tie = false;
    for (i, f) in facts.iter().enumerate().filter(|(_, f)| f.candidate()) {
        match best {
            None => {
                best = Some((i, *f));
                tie = false;
            }
            Some((_, b)) => {
                let (r, rb) = (rank_of(f), rank_of(&b));
                if r > rb {
                    best = Some((i, *f));
                    tie = false;
                } else if r == rb {
                    tie = true;
                }
            }
        }
    }
    (best.map(|(i, _)| i), tie)
}

/// The pure rule: rank the candidates; the best one wins unless two tie on all
/// ranking keys. No candidate -> `None`; a failed query -> `Failed`.
pub fn pick(facts: Option<&[WinFacts]>) -> Pick {
    let Some(facts) = facts else { return Pick::Failed };
    let (idx, tie) = pick_best(facts);
    match idx {
        None => Pick::None,
        Some(_) if tie => Pick::Many,
        Some(i) => Pick::One(facts[i]),
    }
}

/// A screen rectangle `(left, top, right, bottom)` in physical pixels.
pub type WinRect = (i32, i32, i32, i32);
/// Edge tolerance for a frameless window covering its monitor (dwm rounding).
pub const FULLSCREEN_TOL: i32 = 2;

/// Pure: does a frameless window cover its monitor (within [`FULLSCREEN_TOL`]
/// pixels on every edge) or its work area (e.g. taskbar-excluded maximised)?
pub fn covers_monitor(window: WinRect, monitor: WinRect, work: WinRect) -> bool {
    let near = |a: i32, b: i32| (a - b).abs() <= FULLSCREEN_TOL;
    let exact = monitor.2 > monitor.0 && monitor.3 > monitor.1 && near(window.0, monitor.0) && near(window.1, monitor.1) && near(window.2, monitor.2) && near(window.3, monitor.3);
    // e4/e10: the work-area branch allows the same dwm rounding tolerance as
    // the monitor branch (a work-area-sized window can sit 1-2 px inside it).
    let work_cover = work.2 > work.0 && work.3 > work.1 && near(window.0, work.0) && near(window.1, work.1) && near(window.2, work.2) && near(window.3, work.3);
    exact || work_cover
}

/// Classify the mode from the style bits, the window/monitor/work rectangles
/// and whether the window is minimised (pure).
pub fn mode_of(style: u32, window: WinRect, monitor: WinRect, work: WinRect, iconic: bool) -> WinMode {
    if iconic {
        return WinMode::Other;
    }
    if style & WS_CAPTION.0 == WS_CAPTION.0 || style & WS_THICKFRAME.0 != 0 {
        return WinMode::Windowed;
    }
    if covers_monitor(window, monitor, work) {
        WinMode::Borderless
    } else {
        WinMode::Other
    }
}

/// Pure: the device name to query from a monitor's reported device string
/// (`\\.\DISPLAYn`): trimmed when non-empty, else `None` (primary display).
pub fn refresh_device(device: Option<&str>) -> Option<&str> {
    device.map(str::trim).filter(|s| !s.is_empty())
}

/// The display device name (`\\.\DISPLAYn`) of an `HMONITOR`, when reported.
pub fn monitor_device_name(hmon: isize) -> Option<String> {
    let m = HMONITOR(hmon as *mut c_void);
    if m.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: valid monitor handle and correctly sized MONITORINFOEXW.
    if !unsafe { GetMonitorInfoW(m, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool() {
        return None;
    }
    let raw = &mi.szDevice;
    let n = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    let s = String::from_utf16_lossy(&raw[..n]);
    refresh_device(Some(&s)).map(str::to_string)
}

/// Query the current mode of `device` (a name from [`monitor_device_name`]);
/// an unknown device or a failed query falls back to the primary display.
pub fn active_refresh_hz_on(device: Option<&str>) -> Option<f64> {
    fn query(device: Option<&str>) -> Option<f64> {
        use windows::core::PCWSTR;
        use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
        let wide: Vec<u16> = device.map(|s| s.encode_utf16().chain([0]).collect()).unwrap_or_default();
        let name = if wide.is_empty() { PCWSTR::null() } else { PCWSTR(wide.as_ptr()) };
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `dm` is sized and writable; the static mode asks for the current mode.
        let ok = unsafe { EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool();
        let hz = dm.dmDisplayFrequency;
        (ok && (10..=1000).contains(&hz)).then_some(f64::from(hz))
    }
    refresh_device(device).and_then(|d| query(Some(d))).or_else(|| query(None))
}

/// The active display refresh rate in Hz (`EnumDisplaySettings`
/// `DM_DISPLAYFREQUENCY` of the current mode) of the primary display, when
/// the OS reports one.
pub fn active_refresh_hz() -> Option<f64> {
    active_refresh_hz_on(None)
}

struct Collect {
    pid: u32,
    out: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` is the `&mut Collect` passed by `facts_of` for the
    // duration of the synchronous `EnumWindows` call.
    let c = unsafe { &mut *(lp.0 as *mut Collect) };
    let mut pid = 0u32;
    // SAFETY: query-only call with a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == c.pid && c.out.len() < 256 {
        c.out.push(hwnd);
    }
    BOOL(1)
}

/// Make this process per-monitor DPI aware (v2), once, before the first window
/// query. An unaware process is shown scaled sizes for other processes' windows
/// (a 2560x1440 game window at 125 % reads 2048x1152), so the display record
/// would name the wrong resolution. Returns whether the process is now (or was
/// already) DPI aware; a failure only means the old, scaled numbers.
pub fn make_dpi_aware() -> bool {
    use windows::Win32::UI::HiDpi::{GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_UNAWARE};
    // SAFETY: plain calls with a constant context; failure (already set) is fine.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) != DPI_AWARENESS_UNAWARE
    }
}

fn windows_of(pid: u32) -> Option<Vec<HWND>> {
    if pid == 0 {
        return None;
    }
    let mut c = Collect { pid, out: Vec::new() };
    // SAFETY: synchronous enumeration; the callback only reads `lp` as the
    // `Collect` above, which outlives the call.
    unsafe { EnumWindows(Some(enum_cb), LPARAM(&mut c as *mut Collect as *mut c_void as isize)) }.ok()?;
    Some(c.out)
}

/// The foreground window and its monitor (the primary monitor when none is foreground).
fn foreground_monitor() -> (HWND, HMONITOR) {
    // SAFETY: plain query; the reference monitor is the foreground window's,
    // or the primary monitor when no window is foreground.
    unsafe {
        let fg = GetForegroundWindow();
        let m = if fg.0.is_null() { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) } else { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
        (fg, m)
    }
}

/// The facts of every top-level window of `pid`; `None` when the
/// enumeration failed. Read-only Win32 queries.
pub fn facts_of(pid: u32) -> Option<Vec<WinFacts>> {
    let wins = windows_of(pid)?;
    let (fg, fg_mon) = foreground_monitor();
    Some(wins.iter().map(|&h| one(h, fg, fg_mon)).collect())
}

/// The `HMONITOR` of the presenting window of `pid` (the same window [`pick`]
/// chooses), when exactly one is chosen; read-only query.
pub fn game_monitor(pid: u32) -> Option<isize> {
    let wins = windows_of(pid)?;
    let (fg, fg_mon) = foreground_monitor();
    let facts: Vec<WinFacts> = wins.iter().map(|&h| one(h, fg, fg_mon)).collect();
    let (idx, tie) = pick_best(&facts);
    if tie {
        return None;
    }
    let h = wins[idx?];
    // SAFETY: query on a window handle from EnumWindows.
    let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    (!m.is_invalid()).then_some(m.0 as isize)
}

/// The game window's monitor handle and its display device name, when known
/// (the handle stays with the caller for adapter selection; never printed).
pub fn game_monitor_facts(pid: u32) -> Option<(isize, Option<String>)> {
    let m = game_monitor(pid)?;
    Some((m, monitor_device_name(m)))
}

fn one(h: HWND, fg: HWND, fg_mon: windows::Win32::Graphics::Gdi::HMONITOR) -> WinFacts {
    // SAFETY: query-only calls on a window handle from `EnumWindows`; a
    // window destroyed meanwhile makes them fail, which reads as "not a
    // candidate" (zero client size / not visible).
    unsafe {
        let visible = IsWindowVisible(h).as_bool();
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        let mut cls = [0u16; 64];
        let n = GetClassNameW(h, &mut cls).max(0) as usize;
        let console = String::from_utf16_lossy(&cls[..n.min(cls.len())]) == "ConsoleWindowClass";
        let mut cr = RECT::default();
        let (cw, ch) = if GetClientRect(h, &mut cr).is_ok() { ((cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32) } else { (0, 0) };
        let mut wr = RECT::default();
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let have = GetWindowRect(h, &mut wr).is_ok() && GetMonitorInfoW(mon, &mut mi).as_bool();
        let wr_t = (wr.left, wr.top, wr.right, wr.bottom);
        let mr = if have { (mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom) } else { (0, 0, 0, 0) };
        let work = if have { (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom) } else { (0, 0, 0, 0) };
        let iconic = IsIconic(h).as_bool();
        WinFacts {
            visible,
            auxiliary: ex & WS_EX_TOOLWINDOW.0 != 0 || owned || console,
            client_w: cw,
            client_h: ch,
            mode: mode_of(style, wr_t, mr, work, iconic),
            foreground: h == fg,
            minimized: iconic,
            same_monitor: have && mon == fg_mon,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(visible: bool, auxiliary: bool, cw: u32, fg: bool) -> WinFacts {
        WinFacts { visible, auxiliary, client_w: cw, client_h: if cw > 0 { 1440 } else { 0 }, mode: WinMode::Borderless, foreground: fg, minimized: false, same_monitor: true }
    }

    #[test]
    fn pick_rule() {
        assert_eq!(pick(None), Pick::Failed);
        assert_eq!(pick(Some(&[])), Pick::None);
        // Hidden, auxiliary and empty windows never count.
        assert_eq!(pick(Some(&[w(false, false, 2560, false), w(true, true, 2560, false), w(true, false, 0, false)])), Pick::None);
        let g = w(true, false, 2560, true);
        assert_eq!(pick(Some(&[w(true, true, 800, false), g])), Pick::One(g));
        // Main 2560x1440 plus a small visible same-pid window: the main window wins.
        let small = w(true, false, 1280, false);
        assert_eq!(pick(Some(&[small, g])), Pick::One(g));
        assert_eq!(pick(Some(&[g, small])), Pick::One(g));
        let main = w(true, false, 2560, false);
        assert_eq!(pick(Some(&[main, small])), Pick::One(main), "largest client area wins even without foreground");
        // Two equal main-sized windows with the same ranking keys are a genuine tie: ambiguous.
        let twin = w(true, false, 2560, false);
        assert_eq!(pick(Some(&[main, twin])), Pick::Many, "equal area, foreground, monitor and minimised state");
        // Foreground breaks an equal-area tie.
        assert_eq!(pick(Some(&[main, WinFacts { foreground: true, ..twin }])), Pick::One(WinFacts { foreground: true, ..twin }));
        // Same monitor breaks an otherwise equal tie (both not foreground).
        let other_mon = WinFacts { same_monitor: false, ..twin };
        assert_eq!(pick(Some(&[twin, other_mon])), Pick::One(twin));
        // A minimised window loses to an equal non-minimised one.
        assert_eq!(pick(Some(&[WinFacts { minimized: true, ..twin }, twin])), Pick::One(twin));
    }

    #[test]
    fn process_becomes_dpi_aware() {
        assert!(make_dpi_aware());
        assert!(make_dpi_aware(), "idempotent");
    }

    #[test]
    fn mode_rule() {
        let cap = WS_CAPTION.0;
        let mon = (0, 0, 1920, 1080);
        let work = (0, 0, 1920, 1040);
        assert_eq!(mode_of(cap, mon, mon, work, false), WinMode::Windowed);
        assert_eq!(mode_of(cap, mon, mon, work, false), WinMode::Windowed, "a captioned window covering the monitor is still windowed");
        assert_eq!(mode_of(WS_THICKFRAME.0, (100, 100, 900, 700), mon, work, false), WinMode::Windowed);
        assert_eq!(mode_of(0, mon, mon, work, false), WinMode::Borderless);
        // Frameless, 1 px smaller than the monitor: still borderless.
        assert_eq!(mode_of(0, (0, 1, 1919, 1079), mon, work, false), WinMode::Borderless);
        // Frameless, sized to the work area (taskbar excluded): borderless.
        assert_eq!(mode_of(0, work, mon, work, false), WinMode::Borderless);
        // e4/e10: 1 px / 2 px inside the work area (dwm rounding) is still borderless.
        assert_eq!(mode_of(0, (1, 1, 1919, 1039), mon, work, false), WinMode::Borderless);
        assert_eq!(mode_of(0, (2, 0, 1920, 1038), mon, work, false), WinMode::Borderless);
        // Clearly smaller than the work area is still other.
        assert_eq!(mode_of(0, (5, 5, 1915, 1035), mon, work, false), WinMode::Other);
        // Frameless, clearly smaller than the monitor: other.
        assert_eq!(mode_of(0, (100, 100, 1000, 700), mon, work, false), WinMode::Other);
        assert_eq!(mode_of(cap, mon, mon, work, true), WinMode::Other, "minimised");
        assert_eq!(WinMode::Borderless.as_str(), "borderless");
    }

    #[test]
    fn active_refresh_rate_is_plausible_when_present() {
        if let Some(hz) = active_refresh_hz() {
            assert!(hz.is_finite() && (10.0..=1000.0).contains(&hz), "{hz}");
        }
    }

    /// e6: the device name for `EnumDisplaySettingsW` is the game monitor's
    /// when it has one; empty/blank/absent asks the primary display (NULL).
    #[test]
    fn refresh_device_selection_prefers_monitor_else_primary() {
        assert_eq!(refresh_device(Some("\\\\.\\DISPLAY2")), Some("\\\\.\\DISPLAY2"));
        assert_eq!(refresh_device(Some("  \\\\.\\DISPLAY3 \r\n")), Some("\\\\.\\DISPLAY3"));
        assert_eq!(refresh_device(Some("")), None);
        assert_eq!(refresh_device(Some("   ")), None);
        assert_eq!(refresh_device(None), None);
        // An unknown monitor device falls back to the primary display.
        assert_eq!(active_refresh_hz_on(Some("\\\\.\\DISPLAY_MISSING")), active_refresh_hz());
        assert_eq!(game_monitor_facts(0), None);
    }

    /// The live query of a pid that owns no window (this test process) is
    /// `None` or only non-candidates; pid 0 is refused.
    #[test]
    fn live_query_of_windowless_pid() {
        assert_eq!(facts_of(0), None);
        let f = facts_of(std::process::id()).expect("enumeration");
        assert!(!matches!(pick(Some(&f)), Pick::One(_) | Pick::Many), "{f:?}");
    }
}
