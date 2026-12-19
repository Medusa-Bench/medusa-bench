// SPDX-License-Identifier: GPL-3.0-or-later
//! Is the screen on? A game whose frames are never shown gives PresentMon no
//! rows (R21 pm-etw-rootcause), so a run with the display powered off measures
//! nothing. [`console_display`] reads the console display state
//! (`GUID_CONSOLE_DISPLAY_STATE`, documented in "Power Setting GUIDs"): the
//! power state of the display(s) of the interactive console session. It is
//! read with `PowerSettingRegisterNotification(DEVICE_NOTIFY_CALLBACK)`, which
//! delivers the current value right after registering; it needs no window and
//! no elevation. `powrprof.dll` is not a KnownDLL: it is loaded at run time from
//! System32 only (never a static import, A11), like wtsapi32. Anything unclear is [`DisplayPower::Unknown`] (fail open): only
//! a value the OS reports as "off" is ever `Off`.
//!
//! A locked session (Win+L) is a different fact with its own check and code
//! (`SESSION_LOCKED`, `director_run::session_state`).

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::System::Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING};

/// `DEVICE_NOTIFY_CALLBACK`.
const DEVICE_NOTIFY_CALLBACK: u32 = 2;
type RegisterFn = unsafe extern "system" fn(*const GUID, u32, *const core::ffi::c_void, *mut *mut core::ffi::c_void) -> u32;
type UnregisterFn = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;

/// The two exports of `powrprof.dll`, loaded from System32 only.
fn powrprof() -> Option<(RegisterFn, UnregisterFn)> {
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    type RawFn = unsafe extern "system" fn() -> isize;
    let name: Vec<u16> = "powrprof.dll\0".encode_utf16().collect();
    // SAFETY: System32-only search; the module stays loaded for the process.
    let m = unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    let r = unsafe { GetProcAddress(m, PCSTR(c"PowerSettingRegisterNotification".as_ptr().cast())) }?;
    let u = unsafe { GetProcAddress(m, PCSTR(c"PowerSettingUnregisterNotification".as_ptr().cast())) }?;
    // SAFETY: each export has the documented signature.
    Some(unsafe { (std::mem::transmute::<RawFn, RegisterFn>(r), std::mem::transmute::<RawFn, UnregisterFn>(u)) })
}

/// `GUID_CONSOLE_DISPLAY_STATE` {6FE69556-704A-47A0-8F24-C28D936FDA47}.
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
/// `PBT_POWERSETTINGCHANGE`.
const PBT_POWERSETTINGCHANGE: u32 = 0x8013;
/// How long to wait for the first notification before saying `Unknown`.
const WAIT: Duration = Duration::from_millis(1500);

/// The console display's power state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPower {
    On,
    /// Dimmed by the idle timer: still shown, frames still count.
    Dimmed,
    Off,
    /// Not read (API failed, no answer in time, or a value this build does not know).
    Unknown,
}

impl DisplayPower {
    /// The documented values: 0 off, 1 on, 2 dimmed; anything else is unknown.
    pub fn from_value(v: Option<u32>) -> DisplayPower {
        match v {
            Some(0) => DisplayPower::Off,
            Some(1) => DisplayPower::On,
            Some(2) => DisplayPower::Dimmed,
            _ => DisplayPower::Unknown,
        }
    }

    /// Only a definite "off" refuses or explains a run.
    pub fn is_off(self) -> bool {
        self == DisplayPower::Off
    }

    pub fn word(self) -> &'static str {
        match self {
            DisplayPower::On => "on",
            DisplayPower::Dimmed => "dimmed",
            DisplayPower::Off => "off",
            DisplayPower::Unknown => "unknown",
        }
    }
}

/// `u32::MAX` = no answer yet; otherwise the display state value.
const NONE: u32 = u32::MAX;

unsafe extern "system" fn on_setting(context: *const core::ffi::c_void, kind: u32, setting: *const core::ffi::c_void) -> u32 {
    if kind != PBT_POWERSETTINGCHANGE || context.is_null() || setting.is_null() {
        return 0;
    }
    // SAFETY: the OS passes a POWERBROADCAST_SETTING for PBT_POWERSETTINGCHANGE;
    // the header is read unaligned and the DWORD only when DataLength covers it.
    let s = unsafe { std::ptr::read_unaligned(setting as *const POWERBROADCAST_SETTING) };
    if s.PowerSetting != GUID_CONSOLE_DISPLAY_STATE || (s.DataLength as usize) < 4 {
        return 0;
    }
    let data = unsafe { (setting as *const u8).add(std::mem::offset_of!(POWERBROADCAST_SETTING, Data)) };
    // SAFETY: DataLength >= 4 bytes follow the header.
    let v = unsafe { std::ptr::read_unaligned(data as *const u32) };
    // SAFETY: `context` is the leaked `AtomicU32` of `console_display` (lives for the process).
    let slot = unsafe { &*(context as *const AtomicU32) };
    slot.store(v, Ordering::SeqCst);
    0
}

/// Read the console display state once (see the module notes). Fails open to `Unknown`.
pub fn console_display() -> DisplayPower {
    // The slot is leaked (4 bytes per call, two calls per run): a callback that
    // races the unregister can never touch freed memory.
    let Some((register, unregister)) = powrprof() else { return DisplayPower::Unknown };
    let slot: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(NONE)));
    let params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(on_setting), Context: slot as *const AtomicU32 as *mut core::ffi::c_void };
    let mut handle: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `params` lives across the call (the OS copies it); `handle` is a valid out pointer.
    let r = unsafe { register(&GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_CALLBACK, &params as *const _ as *const core::ffi::c_void, &mut handle) };
    if r != 0 || handle.is_null() {
        return DisplayPower::Unknown;
    }
    let start = Instant::now();
    while slot.load(Ordering::SeqCst) == NONE && start.elapsed() < WAIT {
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: the handle registered above, released once.
    let _ = unsafe { unregister(handle) };
    let v = slot.load(Ordering::SeqCst);
    DisplayPower::from_value((v != NONE).then_some(v))
}

/// Whether this process runs in a Windows Remote Desktop (RDP) session
/// (`GetSystemMetrics(SM_REMOTESESSION)`). There the game draws for the remote
/// connection, not on this PC's own screen and graphics card, so a run cannot
/// be measured. Capture-based remote tools (which show the real screen) are
/// not RDP sessions and read `false`.
pub fn remote_session() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    // SAFETY: a plain metric query with a constant index.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live Remote Desktop reader answers (the host decides which) and never panics.
    #[test]
    fn live_remote_session_reader_answers() {
        println!("remote desktop session: {}", remote_session());
    }

    #[test]
    fn only_the_documented_off_value_is_off() {
        assert_eq!(DisplayPower::from_value(Some(0)), DisplayPower::Off);
        assert_eq!(DisplayPower::from_value(Some(1)), DisplayPower::On);
        assert_eq!(DisplayPower::from_value(Some(2)), DisplayPower::Dimmed);
        for v in [None, Some(3), Some(u32::MAX - 1)] {
            assert_eq!(DisplayPower::from_value(v), DisplayPower::Unknown, "{v:?}");
        }
        assert!(DisplayPower::Off.is_off());
        assert!(![DisplayPower::On, DisplayPower::Dimmed, DisplayPower::Unknown].iter().any(|p| p.is_off()));
    }

    /// The live reader answers (any state; the host decides which) and never panics.
    #[test]
    fn live_reader_returns_a_state() {
        let p = console_display();
        println!("console display: {}", p.word());
        assert!(matches!(p, DisplayPower::On | DisplayPower::Dimmed | DisplayPower::Off | DisplayPower::Unknown), "{p:?}");
    }
}
