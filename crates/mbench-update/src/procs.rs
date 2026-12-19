// SPDX-License-Identifier: GPL-3.0-or-later
//! Requirement 6: the switch waits until the launcher and every program of
//! this install has exited, and never runs while a benchmark runs or a game
//! process is alive. Read-only (process snapshot and image paths through
//! `mbench_sweep::spawn::process_list`).

use crate::Refusal;
use mbench_sweep::spawn::ProcEntry;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

/// Program names of this project: an unreadable image with one of these
/// names counts as a program of this install (fail closed).
pub const OWN_NAMES: [&str; 4] = ["mbench.exe", "mbench-fetch.exe", "mbench-launcher.exe", "medusabench.exe"];

/// Why one process blocks the switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    /// A program started from the install folder (or one of ours whose image cannot be read).
    Install(String),
    /// A game process (a benchmark run may still be using it).
    Game(String),
}

/// The processes that block a switch of `root` (pure; the caller passes the
/// snapshot and the runtime's game exe names).
pub fn blockers(root: &Path, procs: &[ProcEntry], game_names: &[&str]) -> Vec<Blocker> {
    let root_s = root.to_string_lossy();
    let mut out = Vec::new();
    for p in procs {
        if game_names.iter().any(|g| g.eq_ignore_ascii_case(&p.name)) {
            out.push(Blocker::Game(p.name.clone()));
            continue;
        }
        match &p.image {
            Some(img) if mbench_sweep::paths::is_under_or_eq(img, &root_s) => out.push(Blocker::Install(p.name.clone())),
            Some(_) => {}
            None if OWN_NAMES.iter().any(|n| n.eq_ignore_ascii_case(&p.name)) => out.push(Blocker::Install(p.name.clone())),
            None => {}
        }
    }
    out
}

/// Wait up to `limit` for process `pid` to end. True when it ended (or was
/// already gone).
pub fn wait_for_pid(pid: u32, limit: Duration) -> bool {
    // SAFETY: synchronize-only access to a pid.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return true };
    let ms = limit.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: valid process handle from OpenProcess.
    let r = unsafe { WaitForSingleObject(h, ms) };
    // SAFETY: handle opened above, closed once.
    unsafe {
        let _ = CloseHandle(h);
    }
    r == WAIT_OBJECT_0
}

/// Wait up to `limit` until no process blocks a switch of `root`. A failed
/// snapshot blocks (fail closed).
pub fn wait_until_clear(root: &Path, limit: Duration) -> Result<(), Refusal> {
    let games = mbench_sweep::spawn::game_exe_names();
    let end = Instant::now() + limit;
    loop {
        let found = match mbench_sweep::spawn::process_list() {
            Some(list) => blockers(root, &list, &games),
            None => vec![Blocker::Install("?".into())],
        };
        if found.is_empty() {
            return Ok(());
        }
        if Instant::now() >= end {
            let game = found.iter().any(|b| matches!(b, Blocker::Game(_)));
            let text = if game {
                "A game is still running (a benchmark run may be using it), so the update was not installed. Close the game, then start Medusa Bench and try the update again."
            } else {
                "A Medusa Bench program from this folder is still running, so the update was not installed. Close it, then start Medusa Bench and try the update again."
            };
            return Err(Refusal::new("UPDATE_BUSY", text));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, image: Option<&str>) -> ProcEntry {
        ProcEntry { pid: 1, name: name.into(), image: image.map(str::to_string) }
    }

    #[test]
    fn blocker_rules() {
        let root = Path::new(r"C:\Tools\MedusaBench");
        let games = ["game.exe"];
        let list = vec![
            p("explorer.exe", Some(r"C:\Windows\explorer.exe")),
            p("mbench.exe", Some(r"C:\Tools\MedusaBench\app\mbench.exe")),
            p("MedusaBench.exe", Some(r"c:\tools\medusabench\MedusaBench.exe")),
            p("mbench.exe", Some(r"D:\Other\app\mbench.exe")),
            p("mbench-fetch.exe", None),
            p("svchost.exe", None),
            p("GAME.EXE", Some(r"E:\Copy\game.exe")),
            p("x.exe", Some(r"C:\Tools\MedusaBenchOther\x.exe")),
        ];
        let b = blockers(root, &list, &games);
        assert_eq!(
            b,
            vec![Blocker::Install("mbench.exe".into()), Blocker::Install("MedusaBench.exe".into()), Blocker::Install("mbench-fetch.exe".into()), Blocker::Game("GAME.EXE".into())]
        );
        assert!(blockers(root, &list[..1], &games).is_empty());
    }

    #[test]
    fn waiting_for_a_finished_pid_returns_at_once() {
        let mut c = mbench_testkit::self_test_command("no_such_test_filter_xyz");
        let mut child = c.spawn().unwrap();
        let pid = child.id();
        let _ = child.wait();
        assert!(wait_for_pid(pid, Duration::from_secs(5)));
        assert!(!wait_for_pid(std::process::id(), Duration::from_millis(50)), "this process is alive");
    }
}
