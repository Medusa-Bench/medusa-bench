// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding the game window for the overlay (SECUI-6). A window counts only
//! when its process (a) belongs to the launcher's job object, which `mbench`
//! was started in, and (b) has the image path of the test copy's game exe. A
//! same-name process anywhere else (the main install!) is never chosen.
//!
//! Read-only: `GetWindowRect`, `IsWindow`, `GetWindowThreadProcessId`. Nothing
//! is ever sent to, moved on or changed on the game window.

use crate::spawn::Job;
use std::sync::Arc;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible};

/// The full image path of the benchmark copy's game exe, in comparison form.
pub fn expected_image_for(root: &std::path::Path) -> Option<String> {
    let p = format!(r"{}\bin\{}", root.display(), mbench_runtime::pins::larp_exe_folded());
    mbench_sweep::paths::norm(&p)
}

/// The expected image for one run: the chosen runtime's own game exe when the
/// launcher starts one (a copy whose program is not `bin\larp.exe`), else the
/// benchmark copy's `bin\larp.exe`.
pub fn expected_image(bench_root: &std::path::Path, runtime_exe: Option<&std::path::Path>) -> Option<String> {
    match runtime_exe {
        Some(exe) => mbench_sweep::paths::norm(&exe.display().to_string()),
        None => expected_image_for(bench_root),
    }
}

/// The choice rule, apart from the OS: in the job AND the exact image path.
pub fn accept(image: Option<&str>, expected: &str, in_job: bool) -> bool {
    in_job && image.and_then(mbench_sweep::paths::norm).is_some_and(|i| i == expected)
}

struct Proc(HANDLE);

impl Drop for Proc {
    fn drop(&mut self) {
        // SAFETY: the handle this module opened.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn image_of(h: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: sized buffer, `len` in/out.
    unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Is `pid` a member of `job` with the expected image? Holds the handle for
/// the caller to keep.
fn check_pid(pid: u32, job: &Job, expected: &str) -> Option<Proc> {
    // SAFETY: query + synchronize rights only (no memory or thread access).
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
    let p = Proc(h);
    let mut r = BOOL(0);
    // SAFETY: valid process and job handles; out-pointer valid.
    let in_job = unsafe { IsProcessInJob(p.0, Some(job.0), &mut r) }.is_ok() && r.as_bool();
    accept(image_of(p.0).as_deref(), expected, in_job).then_some(p)
}

/// Whether `pid` is in `job` (also used by tests with a stub child).
pub fn in_job(pid: u32, job: &Job) -> bool {
    // SAFETY: query-only rights.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
    let p = Proc(h);
    let mut r = BOOL(0);
    // SAFETY: as in `check_pid`.
    unsafe { IsProcessInJob(p.0, Some(job.0), &mut r) }.is_ok() && r.as_bool()
}

unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: `l` is the address of the Vec passed by `windows_of`.
    let v = unsafe { &mut *(l.0 as *mut Vec<(HWND, u32)>) };
    // SAFETY: read-only queries on a top-level window.
    unsafe {
        if IsWindowVisible(h).as_bool() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != 0 {
                v.push((h, pid));
            }
        }
    }
    BOOL(1)
}

fn windows_of() -> Vec<(HWND, u32)> {
    let mut v: Vec<(HWND, u32)> = Vec::new();
    // SAFETY: the callback only reads and pushes to `v`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut v as *mut _ as isize)) };
    v
}

fn rect_of(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    // SAFETY: read-only query with a valid out-pointer.
    unsafe { GetWindowRect(h, &mut r) }.ok()?;
    ((r.right - r.left) >= 200 && (r.bottom - r.top) >= 150).then_some(r)
}

/// Follows the game window of one run.
pub struct Tracker {
    job: Arc<Job>,
    expected: String,
    /// The benchmark copy's own exe, also accepted when a runtime exe was chosen.
    alt: Option<String>,
    held: Option<(HWND, u32, Proc)>,
}

// SAFETY: window and process handles are plain values used from one thread.
unsafe impl Send for Tracker {}

impl Tracker {
    pub fn new(job: Arc<Job>, bench_root: &std::path::Path, runtime_exe: Option<&std::path::Path>) -> Option<Tracker> {
        let expected = expected_image(bench_root, runtime_exe)?;
        let alt = expected_image_for(bench_root).filter(|a| *a != expected);
        Some(Tracker { job, expected, alt, held: None })
    }

    /// The current game window's rectangle (for the monitor of the game window).
    pub fn current_rect(&mut self) -> Option<RECT> {
        self.tick()
    }

    /// The game window's rectangle, or `None` (no overlay) on any doubt.
    pub fn tick(&mut self) -> Option<RECT> {
        if let Some((h, pid, p)) = &self.held {
            // SAFETY: read-only checks on handles this tracker holds.
            let ok = unsafe {
                let mut now = 0u32;
                IsWindow(Some(*h)).as_bool() && {
                    GetWindowThreadProcessId(*h, Some(&mut now));
                    now == *pid
                } && WaitForSingleObject(p.0, 0) == WAIT_TIMEOUT
            };
            if ok {
                // SAFETY: as above.
                return if unsafe { IsIconic(*h) }.as_bool() { None } else { rect_of(*h) };
            }
            self.held = None;
        }
        let mut seen: Vec<u32> = Vec::new();
        for (h, pid) in windows_of() {
            if seen.contains(&pid) {
                continue;
            }
            if rect_of(h).is_none() {
                continue;
            }
            seen.push(pid);
            let Some(p) = check_pid(pid, &self.job, &self.expected).or_else(|| self.alt.as_deref().and_then(|a| check_pid(pid, &self.job, a))) else { continue };
            // e9: rank this pid's visible windows by largest client area, then
            // foreground; a genuine tie leaves no overlay (fail closed).
            let fg = unsafe { GetForegroundWindow() };
            let mut best: Option<(HWND, (u64, bool))> = None;
            let mut tie = false;
            for (wh, wp) in windows_of() {
                if wp != pid || rect_of(wh).is_none() {
                    continue;
                }
                // SAFETY: read-only client-size query on a window handle.
                let (cw, ch) = unsafe {
                    let mut cr = RECT::default();
                    if GetClientRect(wh, &mut cr).is_ok() { ((cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32) } else { (0, 0) }
                };
                let score = (u64::from(cw) * u64::from(ch), wh == fg);
                match best {
                    None => {
                        best = Some((wh, score));
                        tie = false;
                    }
                    Some((_, bs)) => {
                        if score > bs {
                            best = Some((wh, score));
                            tie = false;
                        } else if score == bs {
                            tie = true;
                        }
                    }
                }
            }
            let (h, _) = best.filter(|_| !tie)?;
            self.held = Some((h, pid, p));
            // SAFETY: read-only query.
            return if unsafe { IsIconic(h) }.as_bool() { None } else { rect_of(h) };
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_runtime_exe_is_the_expected_image() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let other = std::path::Path::new(r"D:\Games\Other\game.exe");
        let want = expected_image(&copy, Some(other)).unwrap();
        assert!(accept(Some(r"d:\games\other\GAME.EXE"), &want, true));
        assert!(!accept(Some(r"D:\Games\Other\game.exe"), &want, false), "outside the job");
        let larp = format!(r"{}\bin\{}", copy.display(), mbench_runtime::pins::larp_exe_folded());
        assert!(!accept(Some(&larp), &want, true), "the benchmark copy's own exe is not this run's game");
        assert_eq!(expected_image(&copy, None), expected_image_for(&copy));
    }

    #[test]
    fn only_the_job_member_with_the_exact_image_is_chosen() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let want = expected_image_for(&copy).unwrap();
        let game = format!(r"{}\bin\{}", copy.display(), mbench_runtime::pins::larp_exe_folded());
        assert!(accept(Some(&game), &want, true));
        assert!(accept(Some(&game.to_uppercase()), &want, true));
        // A decoy with the same exe name outside the job.
        assert!(!accept(Some(&game), &want, false));
        // A decoy in the job under another root, and a path that merely holds `main`.
        let other = format!(r"D:\Other\Larp\bin\{}", mbench_runtime::pins::larp_exe_folded());
        assert!(!accept(Some(&other), &want, true));
        let main = format!(r"D:\Decoy\main\bin\{}", mbench_runtime::pins::larp_exe_folded());
        assert!(!accept(Some(&main), &want, true));
        assert!(!accept(None, &want, true));
        // A UNC form never normalises.
        assert!(!accept(Some(&format!(r"\\srv\x\bin\{}", mbench_runtime::pins::larp_exe_folded())), &want, true));
    }

    #[test]
    fn membership_follows_the_job_not_the_name() {
        use crate::{args::Pack, spawn};
        // The stub is spawned into a launcher job; this very process is not.
        let sys = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap().join("System32");
        let run = spawn::test_spawn(&sys.join("ping.exe"), &["-n", "3", "127.0.0.1"], Pack::V01Full).unwrap();
        let job = run.job.clone().unwrap();
        assert!(in_job(run.pid, &job));
        assert!(!in_job(std::process::id(), &job));
    }
}
