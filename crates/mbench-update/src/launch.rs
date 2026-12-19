// SPDX-License-Identifier: GPL-3.0-or-later
//! Requirement 10: the one process start of the update (process gate, named
//! edit). The program is opened with a handle that denies every writer
//! (share read only: it cannot be written, replaced, renamed or deleted, nor
//! its folder renamed, while the handle lives), its SHA-256 is computed from
//! that handle and compared with the signed value, and only then is it
//! started by `CreateProcessW` with `lpApplicationName` set to the full path
//! (no PATH or current-directory search), no inherited handles, the given
//! working folder, and out of the caller's job when Windows allows it (so the
//! helper outlives a launcher started inside a kill-on-close job).

use crate::Refusal;
use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{CreateProcessW, CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};

/// One argument quoted for `CommandLineToArgvW` (backslashes before a quote
/// or the closing quote are doubled; an embedded quote is refused by the
/// callers, which pass paths, hex and numbers only).
pub fn quote_arg(a: &str) -> Option<String> {
    if a.contains('"') || a.chars().any(|c| c.is_control()) {
        return None;
    }
    let trailing = a.len() - a.trim_end_matches('\\').len();
    Some(format!("\"{a}{}\"", "\\".repeat(trailing)))
}

fn wide_os(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn not_started() -> Refusal {
    Refusal::new("UPDATE_START_FAILED", "The update helper could not be started. Nothing was changed.")
}

/// Start `exe` with `args` in `cwd` after checking its SHA-256 equals `want`.
/// `console` false adds `CREATE_NO_WINDOW` (the helper is a console program
/// that must not flash a window). Returns the new process id.
pub fn start_verified(exe: &Path, args: &[String], cwd: &Path, want: &[u8; 32], console: bool) -> Result<u32, Refusal> {
    if !exe.is_absolute() || !cwd.is_absolute() {
        return Err(not_started());
    }
    let mut f = mbench_detect::fsread::open_read_deny_write(exe).map_err(|_| not_started())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|_| not_started())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let got: [u8; 32] = h.finalize().into();
    if &got != want {
        return Err(Refusal::new("UPDATE_FILE_MISMATCH", "A program of the update does not match the signed list, so it was not started."));
    }
    let exe_s = exe.to_str().ok_or_else(not_started)?;
    let mut line = quote_arg(exe_s).ok_or_else(not_started)?;
    for a in args {
        line.push(' ');
        line.push_str(&quote_arg(a).ok_or_else(not_started)?);
    }
    let app_w = wide_os(exe.as_os_str());
    let cwd_w = wide_os(cwd.as_os_str());
    let base = CREATE_UNICODE_ENVIRONMENT | if console { PROCESS_CREATION_FLAGS(0) } else { CREATE_NO_WINDOW };
    for flags in [base | CREATE_BREAKAWAY_FROM_JOB, base] {
        let mut cmd_w: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: every pointer refers to a live local; the command-line buffer
        // is mutable as CreateProcessW requires; no handle is inherited.
        let r = unsafe { CreateProcessW(PCWSTR(app_w.as_ptr()), Some(PWSTR(cmd_w.as_mut_ptr())), None, None, false, flags, None::<*const c_void>, PCWSTR(cwd_w.as_ptr()), &si, &mut pi) };
        if r.is_ok() {
            // SAFETY: handles returned by CreateProcessW, closed once.
            unsafe {
                let _ = CloseHandle(pi.hThread);
                let _ = CloseHandle(pi.hProcess);
            }
            drop(f);
            return Ok(pi.dwProcessId);
        }
    }
    Err(not_started())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg(r"C:\a b\c.exe").unwrap(), r#""C:\a b\c.exe""#);
        assert_eq!(quote_arg(r"C:\a\").unwrap(), r#""C:\a\\""#);
        assert!(quote_arg("a\"b").is_none());
        assert!(quote_arg("a\nb").is_none());
    }

    #[test]
    fn a_program_with_another_hash_is_never_started() {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        let e = start_verified(&exe, &[], dir, &[0u8; 32], false).unwrap_err();
        assert_eq!(e.code, "UPDATE_FILE_MISMATCH");
        assert_eq!(start_verified(Path::new("relative.exe"), &[], dir, &[0u8; 32], false).unwrap_err().code, "UPDATE_START_FAILED");
    }

    #[test]
    fn a_verified_program_starts_by_full_path() {
        // This test binary itself, asked to run no test: it exits at once.
        let exe = std::env::current_exe().unwrap();
        let (sha, _) = mbench_detect::fsread::sha256_file(&exe, None).unwrap();
        let want = crate::parse_hex32(&sha).unwrap();
        let pid = start_verified(&exe, &["--exact".into(), "no_such_test_xyz".into()], exe.parent().unwrap(), &want, false).unwrap();
        assert!(pid > 0);
        assert!(crate::procs::wait_for_pid(pid, std::time::Duration::from_secs(60)));
    }
}
