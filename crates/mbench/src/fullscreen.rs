// SPDX-License-Identifier: GPL-3.0-or-later
//! Taskbar order for the game's borderless window: the shell keeps its
//! taskbar above a window it does not treat as full screen. Windows decides
//! that when the window is activated; a game that took the foreground while it
//! was still a normal window (during its load) and only then turned
//! borderless at the monitor's size is never re-checked, so the taskbar stays
//! drawn over it for the whole run. `ITaskbarList2::MarkFullscreenWindow`
//! tells the shell directly that the window is full screen, so the taskbar
//! goes below it while it is active. Key-free; changes nothing in the game.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW};

struct Find {
    pid: u32,
    hwnd: Option<HWND>,
}

unsafe extern "system" fn find_cb(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
    // SAFETY: `lp` is the `&mut Find` of the synchronous enumeration below.
    let f = unsafe { &mut *(lp.0 as *mut Find) };
    let mut pid = 0u32;
    // SAFETY: query-only calls on a window handle the enumeration gave us.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let aux = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 || GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        if pid == f.pid && IsWindowVisible(hwnd).as_bool() && !aux && f.hwnd.is_none() {
            f.hwnd = Some(hwnd);
        }
    }
    windows::core::BOOL(1)
}

/// The game's first visible, unowned, non-tool top-level window (the rule of
/// the focus keeper's `bring_game_forward`).
fn game_window(pid: u32) -> Option<HWND> {
    let mut f = Find { pid, hwnd: None };
    // SAFETY: synchronous enumeration; `f` outlives the call.
    let _ = unsafe { EnumWindows(Some(find_cb), LPARAM(&mut f as *mut Find as isize)) };
    f.hwnd
}

/// Mark the verified game pid's window as full screen for the taskbar.
/// `true` when the shell accepted the mark.
pub fn mark_game_fullscreen(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Some(hwnd) = game_window(pid) else { return false };
    // SAFETY: COM on this thread for the one call (an apartment already set
    // up differently is used as it is); the interface is released before return.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let ok = match CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            Ok(list) => list.HrInit().is_ok() && list.MarkFullscreenWindow(hwnd, true).is_ok(),
            Err(_) => false,
        };
        if init {
            CoUninitialize();
        }
        ok
    }
}
