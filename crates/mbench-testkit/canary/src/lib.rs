// SPDX-License-Identifier: GPL-3.0-or-later
//! SR1 / A#12 canary: a loadable DLL that writes a marker file from DllMain
//! when it is loaded. Test artifact only; planted beside a copy of mbench.exe
//! under a temp dir. The marker path comes from MBENCH_CANARY_MARKER.

use std::ffi::c_void;

const DLL_PROCESS_ATTACH: u32 = 1;

#[no_mangle]
pub extern "system" fn DllMain(_inst: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        if let Some(p) = std::env::var_os("MBENCH_CANARY_MARKER") {
            let _ = std::fs::write(p, b"loaded");
        }
    }
    1
}

/// Entry point for the positive control (`rundll32 canary.dll,Probe`).
#[no_mangle]
pub extern "system" fn Probe(_hwnd: *mut c_void, _inst: *mut c_void, _cmd: *const u8, _show: i32) {}
