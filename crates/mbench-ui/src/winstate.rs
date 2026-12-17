// SPDX-License-Identifier: GPL-3.0-or-later
//! L3: remember the launcher window's position and size between runs of the
//! launcher. A small text file in the tool's state folder (`ui-window.txt`:
//! `x=..`, `y=..`, `w=..`, `h=..`, whole numbers, nothing else). On start the
//! saved place is clamped so the window is fully on a monitor that exists now
//! (a monitor that was unplugged must never hide the window). The clamp and the
//! text are pure and tested; only [`monitors`] asks Windows.

use windows::Win32::Foundation::{LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Plausible bounds: anything else in the file is ignored (first start).
const MIN_SIDE: i32 = 200;
const MAX_SIDE: i32 = 20_000;
const MAX_POS: i32 = 100_000;

pub fn render(p: &Place) -> String {
    format!("x={}\ny={}\nw={}\nh={}\n", p.x, p.y, p.w, p.h)
}

/// Parse the file text; None for anything not exactly the four numbers.
pub fn parse(text: &str) -> Option<Place> {
    let (mut x, mut y, mut w, mut h) = (None, None, None, None);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (k, v) = line.split_once('=')?;
        let n: i32 = v.trim().parse().ok()?;
        let slot = match k.trim() {
            "x" => &mut x,
            "y" => &mut y,
            "w" => &mut w,
            "h" => &mut h,
            _ => return None,
        };
        if slot.replace(n).is_some() {
            return None;
        }
    }
    let p = Place { x: x?, y: y?, w: w?, h: h? };
    ((MIN_SIDE..=MAX_SIDE).contains(&p.w) && (MIN_SIDE..=MAX_SIDE).contains(&p.h) && p.x.abs() <= MAX_POS && p.y.abs() <= MAX_POS).then_some(p)
}

/// Where to put a window of `want` size given the saved place and the
/// monitors' work areas (left, top, right, bottom). The window keeps its own
/// size (`want`; the launcher window is fixed-size); the saved position is
/// moved the least that puts it fully inside the monitor it overlaps most (the
/// nearest one when none overlaps). None when there are no monitors.
pub fn clamp(saved: &Place, want: (i32, i32), monitors: &[(i32, i32, i32, i32)]) -> Option<(i32, i32)> {
    let (w, h) = want;
    let area = |m: &(i32, i32, i32, i32)| {
        let ox = (saved.x + w).min(m.2) - saved.x.max(m.0);
        let oy = (saved.y + h).min(m.3) - saved.y.max(m.1);
        i64::from(ox.max(0)) * i64::from(oy.max(0))
    };
    let dist = |m: &(i32, i32, i32, i32)| {
        let dx = (m.0 - (saved.x + w)).max(saved.x - m.2).max(0);
        let dy = (m.1 - (saved.y + h)).max(saved.y - m.3).max(0);
        i64::from(dx) * i64::from(dx) + i64::from(dy) * i64::from(dy)
    };
    let best = monitors.iter().max_by(|a, b| area(a).cmp(&area(b)).then(dist(b).cmp(&dist(a))))?;
    // Fits: keep inside; larger than the monitor: stick to its top-left.
    let x = saved.x.min(best.2 - w).max(best.0);
    let y = saved.y.min(best.3 - h).max(best.1);
    Some((x, y))
}

/// Choose the monitor a saved window rect belongs to: the one it overlaps most,
/// or the nearest when none overlaps. `None` when there are no monitors.
pub fn monitor_index(rect: &Place, monitors: &[(i32, i32, i32, i32)]) -> Option<usize> {
    let area = |m: &(i32, i32, i32, i32)| {
        let ox = (rect.x + rect.w).min(m.2) - rect.x.max(m.0);
        let oy = (rect.y + rect.h).min(m.3) - rect.y.max(m.1);
        i64::from(ox.max(0)) * i64::from(oy.max(0))
    };
    let dist = |m: &(i32, i32, i32, i32)| {
        let dx = (m.0 - (rect.x + rect.w)).max(rect.x - m.2).max(0);
        let dy = (m.1 - (rect.y + rect.h)).max(rect.y - m.3).max(0);
        i64::from(dx) * i64::from(dx) + i64::from(dy) * i64::from(dy)
    };
    (0..monitors.len()).max_by(|&a, &b| area(&monitors[a]).cmp(&area(&monitors[b])).then(dist(&monitors[b]).cmp(&dist(&monitors[a]))))
}

/// A monitor work area `(left, top, right, bottom)` and its effective DPI.
pub type MonitorDpi = ((i32, i32, i32, i32), u32);

/// Clamp a restored saved window place: the saved size is clamped to the
/// destination monitor's work area and the minimum track size computed at
/// that monitor's DPI and work size (`min_for(dpi, work_w, work_h)`), and the
/// position is moved the least to keep the whole window inside that monitor.
/// `None` when there are no monitors.
pub fn clamp_restored_with_dpi(saved: &Place, monitors: &[MonitorDpi], min_for: impl Fn(u32, i32, i32) -> (i32, i32)) -> Option<Place> {
    let rects: Vec<(i32, i32, i32, i32)> = monitors.iter().map(|(r, _)| *r).collect();
    let idx = monitor_index(saved, &rects)?;
    let (best, dpi) = monitors[idx];
    let work_w = (best.2 - best.0).max(1);
    let work_h = (best.3 - best.1).max(1);
    let min = min_for(dpi, work_w, work_h);
    let w = saved.w.clamp(min.0.min(work_w).max(1), work_w);
    let h = saved.h.clamp(min.1.min(work_h).max(1), work_h);
    let x = saved.x.min(best.2 - w).max(best.0);
    let y = saved.y.min(best.3 - h).max(best.1);
    Some(Place { x, y, w, h })
}

/// Clamp a restored saved window place against one minimum track size `min`.
pub fn clamp_restored(saved: &Place, min: (i32, i32), monitors: &[(i32, i32, i32, i32)]) -> Option<Place> {
    let with: Vec<MonitorDpi> = monitors.iter().map(|m| (*m, 0)).collect();
    clamp_restored_with_dpi(saved, &with, |_, _, _| min)
}

/// The work areas of the connected monitors.
pub fn monitors() -> Vec<(i32, i32, i32, i32)> {
    unsafe extern "system" fn each(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: `data` is the address of the Vec passed below, alive for the whole call.
        let v = unsafe { &mut *(data.0 as *mut Vec<(i32, i32, i32, i32)>) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: valid monitor handle and a correctly sized struct.
        if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
            let r = info.rcWork;
            v.push((r.left, r.top, r.right, r.bottom));
        }
        TRUE
    }
    let mut v: Vec<(i32, i32, i32, i32)> = Vec::new();
    // SAFETY: the callback only touches the Vec for the duration of the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize)) };
    v
}

/// Full monitor rectangles (not work areas) of the connected monitors.
pub fn monitor_rects() -> Vec<(i32, i32, i32, i32)> {
    unsafe extern "system" fn each(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: `data` is the address of the Vec passed below, alive for the whole call.
        let v = unsafe { &mut *(data.0 as *mut Vec<(i32, i32, i32, i32)>) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: valid monitor handle and a correctly sized struct.
        if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
            let r = info.rcMonitor;
            v.push((r.left, r.top, r.right, r.bottom));
        }
        TRUE
    }
    let mut v: Vec<(i32, i32, i32, i32)> = Vec::new();
    // SAFETY: the callback only touches the Vec for the duration of the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize)) };
    v
}

/// The primary monitor's size in pixels, when it can be queried.
pub fn primary_size() -> Option<(i32, i32)> {
    // SAFETY: query on the primary monitor handle.
    let m = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if m.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: valid monitor handle and a correctly sized struct.
    if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        let r = info.rcMonitor;
        Some(((r.right - r.left).max(1), (r.bottom - r.top).max(1)))
    } else {
        None
    }
}

/// The saved place from an explicit state folder (`dir`), when the file is there and sound.
pub fn load_from(dir: &std::path::Path) -> Option<Place> {
    let bytes = mbench_detect::fsread::read_capped(&dir.join(mbench_detect::out::WINDOW_FILE), 1024).ok()?;
    parse(std::str::from_utf8(&bytes).ok()?)
}

/// Write the place to an explicit state folder (`dir`); best effort: a failure only means the next start is at the default place.
pub fn save_to(dir: &std::path::Path, p: &Place) {
    let _ = mbench_detect::out::put_state_file(dir, mbench_detect::out::WINDOW_FILE, render(p).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    const M1: (i32, i32, i32, i32) = (0, 0, 1920, 1040);
    const M2: (i32, i32, i32, i32) = (1920, 0, 3840, 1040);
    const SIZE: (i32, i32) = (1100, 800);

    fn at(x: i32, y: i32) -> Place {
        Place { x, y, w: SIZE.0, h: SIZE.1 }
    }

    #[test]
    fn text_round_trips_and_rejects_junk() {
        let p = at(-1200, 40);
        assert_eq!(parse(&render(&p)), Some(p));
        assert_eq!(parse("x=1\ny=2\nw=1000\n"), None);
        assert_eq!(parse("x=1\ny=2\nw=1000\nh=900\nz=3\n"), None);
        assert_eq!(parse("x=1\nx=2\ny=2\nw=1000\nh=900\n"), None);
        assert_eq!(parse("x=a\ny=2\nw=1000\nh=900\n"), None);
        assert_eq!(parse("x=1\ny=2\nw=5\nh=900\n"), None);
        assert_eq!(parse("x=999999\ny=2\nw=1000\nh=900\n"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn a_visible_place_is_kept() {
        assert_eq!(clamp(&at(100, 50), SIZE, &[M1, M2]), Some((100, 50)));
        assert_eq!(clamp(&at(2000, 100), SIZE, &[M1, M2]), Some((2000, 100)));
    }

    #[test]
    fn a_window_off_screen_is_pulled_back() {
        // Saved on a monitor that is gone: right of both.
        assert_eq!(clamp(&at(5000, 100), SIZE, &[M1, M2]), Some((3840 - SIZE.0, 100)));
        // Far left and above everything.
        assert_eq!(clamp(&at(-4000, -900), SIZE, &[M1]), Some((0, 0)));
        // Hanging off the bottom right.
        assert_eq!(clamp(&at(1500, 900), SIZE, &[M1]), Some((1920 - SIZE.0, 1040 - SIZE.1)));
    }

    #[test]
    fn straddling_two_monitors_lands_on_the_one_with_more_of_it() {
        // 1500..2600: 420 px on M1, 680 px on M2.
        assert_eq!(clamp(&at(1500, 100), SIZE, &[M1, M2]), Some((1920, 100)));
        // 1000..2100: 920 px on M1.
        assert_eq!(clamp(&at(1000, 100), SIZE, &[M1, M2]), Some((820, 100)));
    }

    #[test]
    fn a_window_bigger_than_the_monitor_sticks_to_the_top_left() {
        let small = (0, 0, 800, 600);
        assert_eq!(clamp(&at(300, 300), SIZE, &[small]), Some((0, 0)));
    }

    #[test]
    fn no_monitor_gives_nothing() {
        assert_eq!(clamp(&at(0, 0), SIZE, &[]), None);
        assert_eq!(clamp_restored(&at(0, 0), (900, 600), &[]), None);
    }

    #[test]
    fn restored_size_is_clamped_to_the_work_area_and_minimum() {
        let saved = |x, y, w, h| Place { x, y, w, h };
        // Saved larger than the monitor: shrunk to the work area and moved inside.
        assert_eq!(clamp_restored(&saved(100, 50, 3000, 2000), (1000, 700), &[M1]), Some(Place { x: 0, y: 0, w: 1920, h: 1040 }));
        // Saved smaller than the minimum track size: grown to the minimum.
        assert_eq!(clamp_restored(&saved(100, 50, 400, 300), (1000, 700), &[M1]), Some(Place { x: 100, y: 50, w: 1000, h: 700 }));
        // Saved on the second monitor: kept there and fitted to that work area.
        assert_eq!(clamp_restored(&saved(2000, 100, 1100, 800), (1000, 700), &[M1, M2]), Some(Place { x: 2000, y: 100, w: 1100, h: 800 }));
        assert_eq!(clamp_restored(&saved(3500, 100, 2000, 1100), (1000, 700), &[M1, M2]), Some(Place { x: 1920, y: 0, w: 1920, h: 1040 }));
        // A minimum larger than the monitor work area is clamped down to it.
        assert_eq!(clamp_restored(&saved(0, 0, 500, 400), (2400, 1400), &[M1]), Some(Place { x: 0, y: 0, w: 1920, h: 1040 }));
    }

    /// e1/e5: the restored minimum uses the destination monitor's DPI and work
    /// area, not the window's pre-move DPI; same-DPI monitors of different
    /// resolutions still give different minimums.
    #[test]
    fn restored_minimum_uses_the_destination_monitor() {
        let saved = |x, y, w, h| Place { x, y, w, h };
        let mons = [((0, 0, 1920, 1040), 96u32), ((1920, 0, 4480, 1440), 192u32)];
        let min_for = |dpi: u32, _ww: i32, _wh: i32| if dpi >= 192 { (1700, 1100) } else { (900, 600) };
        // Saved on the second (192 DPI) monitor: grown to its minimum, kept there.
        let p = clamp_restored_with_dpi(&saved(2000, 100, 400, 300), &mons, min_for).unwrap();
        assert_eq!(p, Place { x: 2000, y: 100, w: 1700, h: 1100 });
        // Saved on the first (96 DPI) monitor: the first monitor's minimum.
        let p = clamp_restored_with_dpi(&saved(100, 50, 400, 300), &mons, min_for).unwrap();
        assert_eq!(p, Place { x: 100, y: 50, w: 900, h: 600 });
        // Straddling: the monitor holding most of the window picks the minimum.
        let p = clamp_restored_with_dpi(&saved(1900, 50, 400, 300), &mons, min_for).unwrap();
        assert_eq!(p.x, 1920);
        assert_eq!(p.w, 1700);
        // Same DPI, different resolutions: the work area still changes the min.
        let same = [((0, 0, 1024, 600), 96u32), ((1024, 0, 2944, 1080), 96u32)];
        let min_for = |_: u32, ww: i32, wh: i32| (900.min(ww), 800.min(wh));
        assert_eq!(clamp_restored_with_dpi(&saved(0, 0, 400, 300), &same, min_for).unwrap().h, 600);
        assert_eq!(clamp_restored_with_dpi(&saved(1100, 0, 400, 300), &same, min_for).unwrap().h, 800);
    }
}
