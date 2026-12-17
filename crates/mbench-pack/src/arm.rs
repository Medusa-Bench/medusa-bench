// SPDX-License-Identifier: GPL-3.0-or-later
//! Host side of the host-alive arm event (SECV13-2).
//!
//! `create_arm_event` creates `Local\lbench-arm-<nonce hex>` with null
//! security attributes (so the handle is not inheritable), manual reset,
//! initially non-signalled. If the name already exists the handle is closed
//! and `ARM_EVENT_EXISTS` is returned: no plan may then be written or
//! copied. The handle lives in one RAII value for the whole launch and is
//! closed on drop. The mbench host spawns the tool through
//! `std::process::Command` (handle inheritance on); a non-inheritable
//! handle is never passed down, so neither the tool nor the game holds it.

use crate::error::{err, Code, PackErr};
use crate::nonce::nonce_hex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetHandleInformation, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT};
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};

/// The event name for a nonce.
pub fn event_name(nonce: &[u8; 16]) -> String {
    format!("Local\\lbench-arm-{}", nonce_hex(nonce))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The held arm event. Dropping it closes the handle.
#[derive(Debug)]
pub struct ArmEvent {
    handle: HANDLE,
}

impl ArmEvent {
    /// True when the held handle has `HANDLE_FLAG_INHERIT` clear.
    pub fn not_inheritable(&self) -> bool {
        let mut flags = 0u32;
        unsafe { GetHandleInformation(self.handle, &mut flags) }.is_ok() && flags & HANDLE_FLAG_INHERIT.0 == 0
    }
}

impl Drop for ArmEvent {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// Create the arm event for `nonce`; refuse a name that already exists.
pub fn create_arm_event(nonce: &[u8; 16]) -> Result<ArmEvent, PackErr> {
    if *nonce == [0; 16] {
        return err(Code::NonceZero, "nonce is all zero");
    }
    let name = wide(&event_name(nonce));
    let h = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) };
    let last = unsafe { GetLastError() };
    let h = h.map_err(|_| PackErr::new(Code::ArmEventFailed, "CreateEventW failed"))?;
    if last == ERROR_ALREADY_EXISTS {
        let _ = unsafe { CloseHandle(h) };
        return err(Code::ArmEventExists, "the arm event already exists");
    }
    Ok(ArmEvent { handle: h })
}

/// Whether the event for `nonce` exists (open for SYNCHRONIZE, close at
/// once; the reference of the Director's per-check open).
pub fn event_exists(nonce: &[u8; 16]) -> bool {
    let name = wide(&event_name(nonce));
    match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
        Ok(h) => {
            let _ = unsafe { CloseHandle(h) };
            true
        }
        Err(_) => false,
    }
}

/// V1-4 (SECV14-1): the Director's consumed-arm marker name for a nonce.
pub fn armed_marker_name(nonce: &[u8; 16]) -> String {
    format!("Local\\lbench-armed-{}", nonce_hex(nonce))
}

/// The held consumed-arm marker. Dropping it closes the handle.
#[derive(Debug)]
pub struct ArmedMarker {
    handle: HANDLE,
}

impl Drop for ArmedMarker {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// V1-4 (SECV14-1): open the Director's consumed-arm marker
/// `Local\lbench-armed-<nonce hex>` for SYNCHRONIZE and hold it, so the
/// named object outlives the game process for this launch (a larp relaunch
/// then finds it and stays dormant). `None` while the Director has not
/// created it. The handle is not inheritable (`bInheritHandle = FALSE`).
pub fn hold_armed_marker(nonce: &[u8; 16]) -> Option<ArmedMarker> {
    let name = wide(&armed_marker_name(nonce));
    unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) }.ok().map(|handle| ArmedMarker { handle })
}
