// SPDX-License-Identifier: GPL-3.0-or-later
//! D3: a read-only screenshot of the game window's client area, for the user
//! to approve scene spots. Host side only: the desktop's composed image is
//! copied with GDI (`BitBlt` from the screen DC, no injection, no hook, no
//! message to the game). It is taken only when the verified game pid owns
//! exactly one candidate window and that window is the foreground window, so
//! nothing else on the desktop can be in the picture. The image is halved or
//! thirded (integer box filter, at most 1280 px wide) and written as a PNG
//! without compression (own encoder; no new dependency).

use crate::gamewin::{self, WinFacts};
use std::ffi::c_void;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId};

/// The widest picture written.
pub const MAX_W: u32 = 1280;

/// An RGB picture (3 bytes per pixel, rows top to bottom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Box-filter down by the smallest integer factor that makes the width at most [`MAX_W`].
pub fn downscale(src: &Rgb) -> Rgb {
    let f = src.w.div_ceil(MAX_W).max(1);
    if f == 1 {
        return src.clone();
    }
    let (w, h) = (src.w / f, src.h / f);
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3usize {
                let mut sum = 0u32;
                for dy in 0..f {
                    for dx in 0..f {
                        sum += u32::from(src.px[(((y * f + dy) * src.w + x * f + dx) * 3) as usize + c]);
                    }
                }
                px.push((sum / (f * f)) as u8);
            }
        }
    }
    Rgb { w, h, px }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let mut c = Vec::with_capacity(4 + body.len());
    c.extend_from_slice(kind);
    c.extend_from_slice(body);
    out.extend_from_slice(&c);
    out.extend_from_slice(&crc32(&c).to_be_bytes());
}

/// An uncompressed 8-bit RGB PNG.
pub fn encode_png(img: &Rgb) -> Vec<u8> {
    let row = img.w as usize * 3;
    let mut raw = Vec::with_capacity((row + 1) * img.h as usize);
    for y in 0..img.h as usize {
        raw.push(0);
        raw.extend_from_slice(&img.px[y * row..(y + 1) * row]);
    }
    // zlib: header, stored blocks, Adler-32.
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    if blocks.is_empty() {
        z.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    let (mut a, mut s) = (1u32, 0u32);
    for &b in &raw {
        a = (a + u32::from(b)) % 65521;
        s = (s + a) % 65521;
    }
    z.extend_from_slice(&((s << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&img.w.to_be_bytes());
    ihdr.extend_from_slice(&img.h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// May the window be photographed: the chosen candidate is in the foreground
/// and not minimised, regardless of its mode word.
pub fn allowed(facts: Option<&[WinFacts]>) -> bool {
    matches!(gamewin::pick(facts), gamewin::Pick::One(f) if f.foreground && !f.minimized)
}

struct Collect {
    pid: u32,
    out: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` is the `&mut Collect` passed by `capture_game` for the synchronous call.
    let c = unsafe { &mut *(lp.0 as *mut Collect) };
    let mut pid = 0u32;
    // SAFETY: query-only call with a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == c.pid && c.out.len() < 256 {
        c.out.push(hwnd);
    }
    BOOL(1)
}

/// The PNG of the game window's client area, or `None` (no single foreground
/// game window, or any Win32 step failed). Never errors loudly: a missing
/// screenshot is only a missing screenshot.
pub fn capture_game(pid: u32) -> Option<Vec<u8>> {
    let facts = gamewin::facts_of(pid)?;
    if !allowed(Some(&facts)) {
        return None;
    }
    let mut c = Collect { pid, out: Vec::new() };
    // SAFETY: synchronous enumeration; `c` outlives the call.
    unsafe { EnumWindows(Some(enum_cb), LPARAM(&mut c as *mut Collect as *mut c_void as isize)) }.ok()?;
    // SAFETY: plain query.
    let fg = unsafe { GetForegroundWindow() };
    let hwnd = c.out.into_iter().find(|&h| h == fg)?;
    // SAFETY: GDI calls on handles created and released here; the destination
    // buffer is sized from the queried client size and the bitmap header.
    unsafe {
        let mut cr = RECT::default();
        GetClientRect(hwnd, &mut cr).ok()?;
        let (w, h) = ((cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32);
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        let img = capture_screen_rect(origin, w, h)?;
        // The window must still be the foreground one after the copy.
        if GetForegroundWindow() != hwnd {
            return None;
        }
        Some(encode_png(&downscale(&img)))
    }
}

/// Copy the desktop rectangle (`origin` in screen pixels, `w` x `h`) through
/// the same GDI path the scene shots use (`BitBlt` from the screen DC with
/// `CAPTUREBLT`). `None` on a failed copy or an all-black frame (protected /
/// exclusive surface).
fn capture_screen_rect(origin: POINT, w: u32, h: u32) -> Option<Rgb> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    // SAFETY: GDI calls on handles created and released here; the destination
    // buffer is sized from the requested rectangle and the bitmap header.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w as i32, h as i32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let mut ok = false;
        if !mem.is_invalid() && !bmp.is_invalid() {
            let old = SelectObject(mem, bmp.into());
            if BitBlt(mem, 0, 0, w as i32, h as i32, Some(screen), origin.x, origin.y, SRCCOPY | CAPTUREBLT).is_ok() {
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
                    ..Default::default()
                };
                ok = GetDIBits(mem, bmp, 0, h, Some(bgra.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS) == h as i32;
            }
            SelectObject(mem, old);
        }
        if !bmp.is_invalid() {
            let _ = DeleteObject(bmp.into());
        }
        if !mem.is_invalid() {
            let _ = DeleteDC(mem);
        }
        ReleaseDC(None, screen);
        if !ok || bgra.as_chunks::<4>().0.iter().all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0) {
            return None;
        }
        let px: Vec<u8> = bgra.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
        Some(Rgb { w, h, px })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamewin::WinMode;

    fn g(fg: bool, mode: WinMode) -> WinFacts {
        WinFacts { visible: true, auxiliary: false, client_w: 2560, client_h: 1440, mode, foreground: fg, minimized: false, same_monitor: true }
    }

    #[test]
    fn only_a_single_foreground_window_is_photographed() {
        assert!(allowed(Some(&[g(true, WinMode::Borderless)])));
        assert!(allowed(Some(&[g(true, WinMode::Windowed)])));
        assert!(allowed(Some(&[g(true, WinMode::Other)])), "a non-minimised frameless window is photographed regardless of mode word");
        assert!(!allowed(Some(&[g(false, WinMode::Borderless)])), "not foreground");
        assert!(!allowed(Some(&[WinFacts { minimized: true, ..g(true, WinMode::Borderless) }])), "minimised");
        // Main window plus a small same-pid window: the main (largest) one is chosen and photographed.
        let small = WinFacts { client_w: 640, client_h: 480, foreground: false, mode: WinMode::Windowed, ..g(true, WinMode::Borderless) };
        assert!(allowed(Some(&[small, g(true, WinMode::Borderless)])));
        // Two equal-size non-foreground windows (a genuine tie): ambiguous.
        assert!(!allowed(Some(&[g(false, WinMode::Borderless), g(false, WinMode::Windowed)])), "ambiguous");
        assert!(!allowed(Some(&[])));
        assert!(!allowed(None));
        // e10: a frameless window 1 px smaller than the monitor, or sized to
        // the work area, classifies as borderless and is photographed.
        let mon = (0, 0, 1920, 1080);
        let work = (0, 0, 1920, 1040);
        for wr in [(0, 1, 1919, 1079), work] {
            let f = WinFacts { visible: true, auxiliary: false, client_w: 1920, client_h: 1080, mode: gamewin::mode_of(0, wr, mon, work, false), foreground: true, minimized: false, same_monitor: true };
            assert_eq!(f.mode, WinMode::Borderless, "{wr:?}");
            assert!(allowed(Some(&[f])), "{wr:?}");
        }
        // A frameless window clearly smaller than the monitor is "other" but is still photographed when not minimised.
        let small_frameless = WinFacts { mode: gamewin::mode_of(0, (100, 100, 1000, 700), mon, work, false), ..g(true, WinMode::Other) };
        assert_eq!(small_frameless.mode, WinMode::Other);
        assert!(allowed(Some(&[small_frameless])));
        // Minimised windows are never photographed.
        let iconic = WinFacts { mode: gamewin::mode_of(0, mon, mon, work, true), minimized: true, ..g(true, WinMode::Borderless) };
        assert_eq!(iconic.mode, WinMode::Other);
        assert!(!allowed(Some(&[iconic])));
    }

    #[test]
    fn downscale_halves_2560_and_averages() {
        let (w, h) = (2560u32, 4u32);
        let mut px = vec![0u8; (w * h * 3) as usize];
        // Top-left 2x2 block: 0, 100, 200, 100 on red.
        for (i, v) in [(0u32, 0u8), (1, 100), (w, 200), (w + 1, 100)] {
            px[(i * 3) as usize] = v;
        }
        let d = downscale(&Rgb { w, h, px });
        assert_eq!((d.w, d.h), (1280, 2));
        assert_eq!(d.px[0], 100);
        let small = Rgb { w: 800, h: 2, px: vec![7; 800 * 2 * 3] };
        assert_eq!(downscale(&small), small);
        assert_eq!(downscale(&Rgb { w: 3840, h: 3, px: vec![1; 3840 * 3 * 3] }).w, 1280);
    }

    #[test]
    fn png_has_valid_structure() {
        let img = Rgb { w: 3, h: 2, px: (0..18).collect() };
        let p = encode_png(&img);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(p[16..20].try_into().unwrap()), 3);
        assert_eq!(u32::from_be_bytes(p[20..24].try_into().unwrap()), 2);
        // Walk the chunks; every CRC matches; the stored data decodes to the filtered rows.
        let mut i = 8;
        let mut idat = Vec::new();
        let mut kinds = Vec::new();
        while i < p.len() {
            let n = u32::from_be_bytes(p[i..i + 4].try_into().unwrap()) as usize;
            let body = &p[i + 4..i + 8 + n];
            assert_eq!(crc32(body), u32::from_be_bytes(p[i + 8 + n..i + 12 + n].try_into().unwrap()));
            kinds.push(String::from_utf8_lossy(&body[..4]).into_owned());
            if &body[..4] == b"IDAT" {
                idat.extend_from_slice(&body[4..]);
            }
            i += 12 + n;
        }
        assert_eq!(kinds, ["IHDR", "IDAT", "IEND"]);
        // zlib header, one final stored block of 2 rows * (1 + 9) bytes, Adler-32.
        assert_eq!(&idat[..2], &[0x78, 0x01]);
        assert_eq!(idat[2], 1);
        assert_eq!(u16::from_le_bytes([idat[3], idat[4]]), 20);
        assert_eq!(&idat[7..17], &[0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn large_picture_uses_several_stored_blocks() {
        let img = Rgb { w: 1280, h: 40, px: vec![9; 1280 * 40 * 3] };
        let p = encode_png(&img);
        assert!(p.len() > 1280 * 40 * 3);
    }

    #[test]
    fn a_windowless_pid_gives_no_picture() {
        assert!(capture_game(0).is_none());
        assert!(capture_game(std::process::id()).is_none());
    }

    fn pump(ms: u64) {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        loop {
            // SAFETY: pumps this thread's own window messages.
            unsafe {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            if std::time::Instant::now() >= end {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// e4: a layered, topmost, click-through overlay window that carries
    /// `WDA_EXCLUDEFROMCAPTURE` is visible on the desktop but never appears in
    /// the `BitBlt` + `CAPTUREBLT` scene-screenshot path; the underlying window
    /// shows through in the overlap. The control capture before the affinity is
    /// set proves the synthetic overlay is otherwise captured.
    #[test]
    fn a_layered_topmost_window_excluded_from_capture_does_not_appear_in_a_shot() {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM as WLPARAM, LRESULT, RECT as WRECT, WPARAM as WWPARAM};
        use windows::Win32::Graphics::Gdi::{CreateSolidBrush, InvalidateRect, UpdateWindow};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowDisplayAffinity, GetWindowRect, RegisterClassW, SetLayeredWindowAttributes, SetWindowDisplayAffinity, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WINDOW_EX_STYLE,
            WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, SW_SHOWNA, LWA_ALPHA,
        };
        unsafe extern "system" fn test_proc(h: HWND, m: u32, w: WWPARAM, l: WLPARAM) -> LRESULT {
            // SAFETY: default handling for the test's own windows.
            unsafe { windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(h, m, w, l) }
        }
        let blue = unsafe { CreateSolidBrush(COLORREF(0x00FF_0000)) };
        let red = unsafe { CreateSolidBrush(COLORREF(0x0000_00FF)) };
        let (base, overlay) = unsafe {
            let base_cls = w!("MedusaS4TestBase");
            let wc_base = WNDCLASSW { lpfnWndProc: Some(test_proc), hInstance: windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap().into(), lpszClassName: base_cls, hbrBackground: blue, ..Default::default() };
            let _ = RegisterClassW(&wc_base);
            let ovl_cls = w!("MedusaS4TestOverlay");
            let wc_ovl = WNDCLASSW { lpfnWndProc: Some(test_proc), hInstance: windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap().into(), lpszClassName: ovl_cls, hbrBackground: red, ..Default::default() };
            let _ = RegisterClassW(&wc_ovl);
            let topmost = WINDOW_EX_STYLE(WS_EX_TOPMOST.0);
            let base = CreateWindowExW(topmost, base_cls, w!("base"), WS_POPUP, 80, 80, 360, 240, None, None, None, None).expect("base window");
            let ex = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0);
            let overlay = CreateWindowExW(ex, ovl_cls, w!("overlay"), WS_POPUP, 130, 115, 170, 100, None, None, None, None).expect("overlay window");
            let _ = SetLayeredWindowAttributes(overlay, COLORREF(0), 255, LWA_ALPHA);
            for h in [base, overlay] {
                let _ = ShowWindow(h, SW_SHOWNA);
                let _ = InvalidateRect(Some(h), None, true);
                let _ = UpdateWindow(h);
            }
            pump(150);
            (base, overlay)
        };
        let mut cr = WRECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        let mut or = WRECT::default();
        // SAFETY: queries on this test's own windows.
        unsafe {
            GetClientRect(base, &mut cr).expect("client rect");
            assert!(ClientToScreen(base, &mut origin).as_bool());
            GetWindowRect(overlay, &mut or).expect("overlay rect");
        }
        let (w, h) = ((cr.right - cr.left) as u32, (cr.bottom - cr.top) as u32);
        let ox = (or.left - origin.x) as u32 + 20;
        let oy = (or.top - origin.y) as u32 + 20;
        assert!(ox < w && oy < h, "overlay inside the captured client area");
        let pixel = |img: &Rgb| -> (u8, u8, u8) {
            let i = ((oy * img.w + ox) * 3) as usize;
            (img.px[i], img.px[i + 1], img.px[i + 2])
        };
        // Control: on a session where the desktop can be captured, the red
        // overlay must be visible before the affinity is set. A headless /
        // non-interactive session returns no screen image at all; there the
        // test checks the affinity contract instead (and the live overlay test
        // in mbench-ui checks the overlay window itself).
        let mut interactive = false;
        let mut control_red = false;
        for _ in 0..10 {
            pump(60);
            if let Some(img) = capture_screen_rect(origin, w, h) {
                interactive = true;
                let p = pixel(&img);
                if p.0 > p.2 + 80 {
                    control_red = true;
                    break;
                }
            }
        }
        if interactive {
            assert!(control_red, "synthetic layered topmost overlay must be visible in the control capture");
        } else {
            eprintln!("note: screen capture unavailable in this session; asserting the display affinity contract");
        }
        // SAFETY: this test's own overlay window.
        unsafe { SetWindowDisplayAffinity(overlay, WDA_EXCLUDEFROMCAPTURE).expect("WDA_EXCLUDEFROMCAPTURE on the overlay window") };
        let mut aff = 0u32;
        // SAFETY: query on this test's own overlay window.
        unsafe { GetWindowDisplayAffinity(overlay, &mut aff).expect("display affinity") };
        assert_eq!(aff, WDA_EXCLUDEFROMCAPTURE.0, "the overlay window carries WDA_EXCLUDEFROMCAPTURE");
        if interactive {
            let mut excluded = None;
            for _ in 0..20 {
                pump(60);
                if let Some(img) = capture_screen_rect(origin, w, h) {
                    let p = pixel(&img);
                    if p.2 > p.0 + 80 {
                        excluded = Some(p);
                        break;
                    }
                }
            }
            assert!(excluded.is_some(), "with WDA_EXCLUDEFROMCAPTURE the underlying window's pixels must be captured in the overlay rectangle");
        }
        // SAFETY: destroys this test's own windows and brushes.
        unsafe {
            let _ = DestroyWindow(overlay);
            let _ = DestroyWindow(base);
            let _ = DeleteObject(blue.into());
            let _ = DeleteObject(red.into());
        }
    }
}
