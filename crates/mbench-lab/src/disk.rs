// SPDX-License-Identifier: GPL-3.0-or-later
//! Free space of a volume: the one Win32 call S4 adds. `GetDiskFreeSpaceExW`
//! is read-only and takes no handle.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

/// Bytes available to the caller on `p`'s volume, or None when the call fails.
pub fn free_bytes(p: &Path) -> Option<u64> {
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `w` is NUL-terminated and outlives the call; the out-pointer is valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// The nearest ancestor of `p` (or `p`) that exists, for the volume query.
pub fn nearest_existing(p: &Path) -> Option<&Path> {
    p.ancestors().find(|a| mbench_detect::fsread::exists_nofollow(a))
}
