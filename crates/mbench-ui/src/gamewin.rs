// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding the game window for the overlay (SECUI-6). A window counts only
//! when its process (a) belongs to the launcher's job object, which `mbench`
//! was started in, and (b) has the image path of the test copy's game exe. A
//! same-name process anywhere else (the main install!) is never chosen.
//!
//! Read-only: `GetWindowRect`, `IsWindow`, `IsWindowVisible`, `GetWindowThreadProcessId`.
//! Nothing is ever sent to, moved on or changed on the game window.
//!
//! 0.1.5: a held window must stay visible, and every [`RERANK_EVERY`] the eligible windows
//! (the same two rules) are ranked again, so a splash window that a runtime hides instead
//! of closing is replaced by the real game window.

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

/// 0.1.5: how often a held window is ranked again against the other eligible windows.
pub const RERANK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// The ranking of one process's windows (e9): the largest client area, then the foreground
/// window; a genuine tie gives `None` (no overlay, fail closed).
pub fn rank<T: Copy>(cands: impl IntoIterator<Item = (T, u64, bool)>) -> Option<T> {
    let mut best: Option<(T, (u64, bool))> = None;
    let mut tie = false;
    for (w, area, fg) in cands {
        let score = (area, fg);
        match best {
            None => best = Some((w, score)),
            Some((_, bs)) if score > bs => {
                best = Some((w, score));
                tie = false;
            }
            Some((_, bs)) if score == bs => tie = true,
            Some(_) => {}
        }
    }
    best.filter(|_| !tie).map(|(w, _)| w)
}

/// 0.1.5: whether a held window may still be followed without a new search: it still exists,
/// is visible, belongs to the same process, the process runs, and the last ranking is recent.
pub fn keep_held(exists: bool, visible: bool, same_pid: bool, alive: bool, since_rank: std::time::Duration) -> bool {
    exists && visible && same_pid && alive && since_rank < RERANK_EVERY
}

/// Follows the game window of one run.
pub struct Tracker {
    job: Arc<Job>,
    expected: String,
    /// The benchmark copy's own exe, also accepted when a runtime exe was chosen.
    alt: Option<String>,
    held: Option<(HWND, u32, Proc)>,
    /// When the held window was last chosen by a full ranking.
    ranked_at: std::time::Instant,
}

// SAFETY: window and process handles are plain values used from one thread.
unsafe impl Send for Tracker {}

impl Tracker {
    pub fn new(job: Arc<Job>, bench_root: &std::path::Path, runtime_exe: Option<&std::path::Path>) -> Option<Tracker> {
        let expected = expected_image(bench_root, runtime_exe)?;
        let alt = expected_image_for(bench_root).filter(|a| *a != expected);
        Some(Tracker { job, expected, alt, held: None, ranked_at: std::time::Instant::now() })
    }

    /// The current game window's rectangle (for the monitor of the game window).
    pub fn current_rect(&mut self) -> Option<RECT> {
        self.tick()
    }

    /// The game window's rectangle, or `None` (no overlay) on any doubt.
    pub fn tick(&mut self) -> Option<RECT> {
        let mut still_valid = false;
        if let Some((h, pid, p)) = &self.held {
            // SAFETY: read-only checks on handles this tracker holds.
            let (exists, visible, same, alive) = unsafe {
                let mut now = 0u32;
                let exists = IsWindow(Some(*h)).as_bool();
                GetWindowThreadProcessId(*h, Some(&mut now));
                (exists, exists && IsWindowVisible(*h).as_bool(), now == *pid, WaitForSingleObject(p.0, 0) == WAIT_TIMEOUT)
            };
            if keep_held(exists, visible, same, alive, self.ranked_at.elapsed()) {
                // SAFETY: as above.
                return if unsafe { IsIconic(*h) }.as_bool() { None } else { rect_of(*h) };
            }
            still_valid = exists && visible && same && alive;
        }
        // A new search: the held window was lost or hidden, or it is time to rank again.
        match self.search() {
            Some((h, pid, p)) => {
                self.held = Some((h, pid, p));
                self.ranked_at = std::time::Instant::now();
                // SAFETY: read-only query.
                if unsafe { IsIconic(h) }.as_bool() {
                    None
                } else {
                    rect_of(h)
                }
            }
            None if still_valid => {
                // Nothing better found (for example a tie): keep the held window until the next ranking.
                self.ranked_at = std::time::Instant::now();
                let h = self.held.as_ref().map(|x| x.0)?;
                // SAFETY: read-only query on the held window.
                if unsafe { IsIconic(h) }.as_bool() {
                    None
                } else {
                    rect_of(h)
                }
            }
            None => {
                self.held = None;
                None
            }
        }
    }

    /// Every visible window of a process in the job with the expected image, ranked (e9).
    fn search(&self) -> Option<(HWND, u32, Proc)> {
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
            // SAFETY: plain query.
            let fg = unsafe { GetForegroundWindow() };
            let cands = windows_of().into_iter().filter(|(wh, wp)| *wp == pid && rect_of(*wh).is_some()).map(|(wh, _)| {
                // SAFETY: read-only client-size query on a window handle.
                let (cw, ch) = unsafe {
                    let mut cr = RECT::default();
                    if GetClientRect(wh, &mut cr).is_ok() { ((cr.right - cr.left).max(0) as u32, (cr.bottom - cr.top).max(0) as u32) } else { (0, 0) }
                };
                (wh, u64::from(cw) * u64::from(ch), wh == fg)
            });
            let h = rank(cands)?;
            return Some((h, pid, p));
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

    /// 0.1.5: the HUD held a runtime's splash window after it was hidden (only IsWindow and
    /// the pid were checked). A hidden or stale held window now triggers a new ranking among
    /// the eligible windows (the job and exact-image rules stay those of the search).
    #[test]
    fn a_hidden_or_stale_held_window_is_ranked_again() {
        use std::time::Duration;
        let fresh = Duration::from_millis(500);
        assert!(keep_held(true, true, true, true, fresh));
        assert!(!keep_held(true, false, true, true, fresh), "a hidden splash is searched again");
        assert!(!keep_held(false, true, true, true, fresh));
        assert!(!keep_held(true, true, false, true, fresh));
        assert!(!keep_held(true, true, true, false, fresh));
        assert!(!keep_held(true, true, true, true, RERANK_EVERY), "every 2 s the windows are ranked again");
        // The ranking: the larger game window beats a small splash; the foreground breaks a size tie;
        // a genuine tie gives no window.
        assert_eq!(rank([("splash", 640 * 360, true), ("game", 2560 * 1440, false)]), Some("game"));
        assert_eq!(rank([("a", 100, false), ("b", 100, true)]), Some("b"));
        assert_eq!(rank([("a", 100, false), ("b", 100, false)]), None);
        assert_eq!(rank([("a", 100, false), ("b", 100, false), ("c", 200, false)]), Some("c"), "a tie below the best does not count");
        assert_eq!(rank(Vec::<(&str, u64, bool)>::new()), None);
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
