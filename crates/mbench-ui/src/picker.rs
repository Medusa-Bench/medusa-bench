// SPDX-License-Identifier: GPL-3.0-or-later
//! G8: the system folder picker (`IFileOpenDialog` in folders mode). It only asks the user for a
//! folder; the answer goes to `mbench setup adopt --path`, which checks it. Call from a worker
//! thread (the dialog is modal for its owner, not for the launcher's message loop).

use std::path::PathBuf;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};

/// A folder the user picked, or `None` (cancelled, or no dialog available). `owner` is the launcher's window handle.
pub fn pick_folder(owner: isize) -> Option<PathBuf> {
    // SAFETY: COM is initialised on this thread for the whole call and released at the end;
    // every pointer handed to COM is a live local; the returned string is freed once.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = (|| {
            let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dlg.GetOptions().ok()?;
            dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
            dlg.Show(Some(HWND(owner as *mut core::ffi::c_void))).ok()?;
            let item = dlg.GetResult().ok()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = name.to_string().ok();
            CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
            s.filter(|s| !s.is_empty()).map(PathBuf::from)
        })();
        if init {
            CoUninitialize();
        }
        r
    }
}
