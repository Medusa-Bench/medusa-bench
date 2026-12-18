// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only pre-checks before a run (SECUI-2, SECUI-10). The decision is a
//! pure function over [`Facts`]; [`gather`] reads the facts from the OS
//! (a process snapshot by name, the token's elevation) and writes nothing.

use crate::args::Pack;
use mbench_score::save::{self, SaveState, Tutorial};
use std::io;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::PWSTR;

/// Why a run was not started. Zero processes are spawned for any of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    AlreadyRunning,
    Elevated,
    SnapshotFailed,
    GameRunning,
    CargoRunning,
    MbenchRunning,
    NoMbench,
    PackMissing,
    FxNotOptedIn,
    TutorialNotDone,
    /// A11: the tools setup added are from before an update (reinstall).
    ToolsOutOfDate,
    /// A11: a tool file was changed by something else after setup (reinstall).
    ToolsChanged,
}

impl Refusal {
    /// Plain words for the window (no paths).
    pub fn text(self) -> &'static str {
        match self {
            Refusal::AlreadyRunning => "A run is already in progress.",
            Refusal::Elevated => "The launcher refuses to run as administrator. Start it normally.",
            Refusal::SnapshotFailed => "Could not check the running programs. Not starting.",
            Refusal::GameRunning => "The game is already running. Close it first.",
            Refusal::CargoRunning => "A build (cargo) is running. Wait for it to finish.",
            Refusal::MbenchRunning => "Another mbench is running. Wait for it to finish.",
            Refusal::NoMbench => "mbench.exe was not found in the app folder beside the launcher.",
            Refusal::PackMissing => "That pack is not part of this build.",
            Refusal::FxNotOptedIn => "Tick the Explosions box first.",
            Refusal::ToolsOutOfDate => "These tools are not the version this build uses. Reinstall them.",
            Refusal::ToolsChanged => "A benchmark tool file was changed by something else after setup added it, so nothing was started. Reinstall the tools, then start again.",
            Refusal::TutorialNotDone => "Finish the opening tutorial first. The newest save is still at the start of the game, so a benchmark run will not start. Finish the tutorial and reach free roam in the benchmark copy, then save the game and press Check again.",
        }
    }
}

/// A11: the pre-run tools check. Out of date after an update and changed by
/// something else are told apart; both are fixed by reinstalling the tools.
/// Missing or foreign tools are left to the setup steps.
pub fn tools_block(status: crate::setup_status::ToolsStatus) -> Option<Blocker> {
    use crate::setup_status::ToolsStatus;
    let refusal = match status {
        ToolsStatus::OutOfDate => Refusal::ToolsOutOfDate,
        ToolsStatus::Tampered => Refusal::ToolsChanged,
        _ => return None,
    };
    Some(Blocker { refusal, proc: None })
}

/// R31: the minimum save prerequisite. Only a save still in the opening
/// tutorial blocks a run; an unknown save fails open with a warning.
pub fn save_block(state: SaveState) -> Option<Blocker> {
    (state.tutorial == Tutorial::NotDone).then_some(Blocker { refusal: Refusal::TutorialNotDone, proc: None })
}

fn bucket_label(bucket: Option<&str>) -> String {
    match bucket {
        Some(b) => format!("{b} %"),
        None => "unknown".to_string(),
    }
}

/// R31: the visible pre-run warning (the save bucket and the shared
/// `tutorial_message`), `None` when the save looks post-tutorial.
pub fn save_warning(state: SaveState) -> Option<String> {
    let msg = save::tutorial_message(state.tutorial)?;
    let bucket = bucket_label(state.bucket);
    let next = if state.tutorial == Tutorial::NotDone { " Next step: finish the opening tutorial and reach free roam in the benchmark copy, then save the game." } else { "" };
    Some(format!("Save completion: {bucket}. {msg}{next}"))
}

/// R31: the quiet line shown when the save is past the tutorial (no warning).
pub fn save_line(state: SaveState) -> String {
    format!("Save completion: {} (after the tutorial).", bucket_label(state.bucket))
}

/// One running process from the snapshot (lower-cased image name and PID),
/// with its full image path and parent PID when the OS could provide them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub name: String,
    pub pid: u32,
    /// Full image path (`QueryFullProcessImageNameW`), `None` when unreadable.
    pub image: Option<String>,
    /// Parent process id from the snapshot (0 when unknown).
    pub parent_pid: u32,
}

impl Proc {
    /// A process fixture without image or parent information.
    pub fn named(name: &str, pid: u32) -> Proc {
        Proc { name: name.to_string(), pid, image: None, parent_pid: 0 }
    }
}

/// A refusal with the process that caused it, when there is one (RB5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub refusal: Refusal,
    pub proc: Option<Proc>,
}

impl Blocker {
    pub fn text(&self) -> String {
        let pri = |name: &str, pid: u32| if pid > 0 { format!("{name}, PID {pid}") } else { name.to_string() };
        match self.refusal {
            Refusal::AlreadyRunning => match &self.proc {
                Some(p) => format!("A run is already in progress ({}).", pri(&p.name, p.pid)),
                None => self.refusal.text().to_string(),
            },
            Refusal::GameRunning => match &self.proc {
                Some(p) => format!("The game is already running ({}). Close it first.", pri(&p.name, p.pid)),
                None => self.refusal.text().to_string(),
            },
            Refusal::CargoRunning => match &self.proc {
                Some(p) => format!("A build (cargo) is running ({}). Results may be noisy; wait for it to finish, or run anyway.", pri(&p.name, p.pid)),
                None => self.refusal.text().to_string(),
            },
            Refusal::MbenchRunning => match &self.proc {
                Some(p) => format!("mbench.exe from this benchmark is still running ({}). If it is left over from an interrupted run, press Recover; otherwise wait for it to finish.", pri(&p.name, p.pid)),
                None => self.refusal.text().to_string(),
            },
            _ => self.refusal.text().to_string(),
        }
    }
}

/// Everything the decision needs.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// `Some(true)` elevated; `None` unknown (refused as well).
    pub elevated: Option<bool>,
    /// Lower-cased image names of every process, `None` when the snapshot failed.
    pub processes: Option<Vec<String>>,
    /// The same processes with PIDs (when gathered from the OS).
    pub process_table: Option<Vec<Proc>>,
    pub child_alive: bool,
    /// PID of the run this launcher already started, when known.
    pub child_pid: Option<u32>,
    pub mbench_exe: bool,
    /// The launcher's own resolved `mbench.exe` image path, when known.
    pub own_mbench: Option<String>,
    /// This launcher's process id: its transient helper children are ignored.
    pub own_pid: u32,
    pub pack_dir: bool,
    pub fx_opt_in: bool,
    /// R31: save completion bucket and tutorial state of the runtime to run.
    pub save: SaveState,
}

fn proc_of(f: &Facts, name: &str) -> Option<Proc> {
    if let Some(t) = &f.process_table {
        if let Some(p) = t.iter().find(|p| p.name == name) {
            return Some(p.clone());
        }
    }
    f.processes.as_ref().filter(|v| v.iter().any(|p| p == name)).map(|_| Proc::named(name, 0))
}

/// The launcher's own transient helper children are direct children of this
/// launcher process; they are never another run and must not block Start.
fn is_own_helper(p: &Proc, own_pid: u32) -> bool {
    own_pid != 0 && p.parent_pid == own_pid
}

fn same_image(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The blocking `mbench.exe`, matched by full image path against this
/// launcher's resolved `mbench.exe` (never by name alone), excluding this
/// launcher's own helper children. An unreadable image path fails closed.
fn own_mbench_proc(f: &Facts) -> Option<Proc> {
    if let Some(t) = &f.process_table {
        for p in t.iter().filter(|p| p.name == "mbench.exe") {
            if is_own_helper(p, f.own_pid) {
                continue;
            }
            match (p.image.as_deref(), f.own_mbench.as_deref()) {
                (Some(img), Some(own)) if !same_image(img, own) => continue,
                _ => return Some(p.clone()),
            }
        }
        return None;
    }
    f.processes.as_ref().filter(|v| v.iter().any(|p| p == "mbench.exe")).map(|_| Proc::named("mbench.exe", 0))
}

/// First refusal with its blocking process, in a fixed order; `Ok` when the run may start.
pub fn decide_detail(pack: Pack, f: &Facts, game_exe: &str) -> Result<(), Blocker> {
    decide_detail_with(pack, f, game_exe, false)
}

/// [`decide_detail`] with the user's "Run anyway" override for a running
/// cargo build: when `ignore_cargo` is true only the cargo refusal is skipped
/// and every other check still runs in the same order.
pub fn decide_detail_with(pack: Pack, f: &Facts, game_exe: &str, ignore_cargo: bool) -> Result<(), Blocker> {
    let no = |refusal: Refusal| Blocker { refusal, proc: None };
    if f.child_alive {
        return Err(Blocker { refusal: Refusal::AlreadyRunning, proc: Some(Proc { name: "mbench.exe".into(), pid: f.child_pid.unwrap_or(0), image: None, parent_pid: f.own_pid }) });
    }
    if f.elevated != Some(false) {
        return Err(no(Refusal::Elevated));
    }
    let Some(procs) = &f.processes else { return Err(no(Refusal::SnapshotFailed)) };
    let has = |n: &str| procs.iter().any(|p| p == n);
    if has(game_exe) {
        return Err(Blocker { refusal: Refusal::GameRunning, proc: proc_of(f, game_exe) });
    }
    if has("cargo.exe") && !ignore_cargo {
        return Err(Blocker { refusal: Refusal::CargoRunning, proc: proc_of(f, "cargo.exe") });
    }
    if let Some(p) = own_mbench_proc(f) {
        return Err(Blocker { refusal: Refusal::MbenchRunning, proc: Some(p) });
    }
    if !f.mbench_exe {
        return Err(no(Refusal::NoMbench));
    }
    if !f.pack_dir {
        return Err(no(Refusal::PackMissing));
    }
    if pack.is_fx() && !f.fx_opt_in {
        return Err(no(Refusal::FxNotOptedIn));
    }
    if let Some(b) = save_block(f.save) {
        return Err(b);
    }
    Ok(())
}

/// First refusal, in a fixed order; `Ok` when the run may start.
pub fn decide(pack: Pack, f: &Facts, game_exe: &str) -> Result<(), Refusal> {
    decide_detail(pack, f, game_exe).map_err(|b| b.refusal)
}

/// Decide, then spawn at most once.
pub fn try_start<S>(pack: Pack, f: &Facts, game_exe: &str, spawn: impl FnOnce() -> io::Result<S>) -> Result<io::Result<S>, Refusal> {
    decide(pack, f, game_exe)?;
    Ok(spawn())
}

/// Full image path of one process; `None` when it cannot be read.
fn image_of(pid: u32) -> Option<String> {
    // SAFETY: query-only handle, closed below.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: sized buffer; `len` in/out.
    let r = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) };
    // SAFETY: handle opened above.
    let _ = unsafe { CloseHandle(h) };
    r.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Names, PIDs, image paths and parent PIDs of all running processes,
/// lower-cased names; `None` when the snapshot fails.
pub fn process_table() -> Option<Vec<Proc>> {
    // SAFETY: plain snapshot call; the handle is closed below.
    let snap: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut out = Vec::new();
    // SAFETY: valid snapshot and a correctly sized entry.
    let mut ok = unsafe { Process32FirstW(snap, &mut e) }.is_ok();
    while ok {
        let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
        let image = if name == "mbench.exe" { image_of(e.th32ProcessID) } else { None };
        out.push(Proc { name, pid: e.th32ProcessID, image, parent_pid: e.th32ParentProcessID });
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut e) }.is_ok();
    }
    // SAFETY: the handle this function opened.
    let _ = unsafe { CloseHandle(snap) };
    Some(out)
}

/// Names of all running processes, lower-cased; `None` when the snapshot fails.
pub fn process_names() -> Option<Vec<String>> {
    process_table().map(|v| v.into_iter().map(|p| p.name).collect())
}

/// The game's image name, folded, from the runtime profile (never a literal).
pub fn game_exe() -> String {
    mbench_runtime::pins::larp_exe_folded()
}

/// Read the facts for `pack` from the OS. `save_root` is the package root
/// whose saves the run will use (the test copy, or a runner's data folder).
pub fn gather(pack: Pack, child_alive: bool, fx_opt_in: bool, save_root: &std::path::Path, host: &crate::host::Host) -> Facts {
    use mbench_sweep::spawn::{Principal, ProcessToken};
    let table = process_table();
    let processes = table.as_ref().map(|v| v.iter().map(|p| p.name.clone()).collect());
    Facts {
        elevated: ProcessToken.elevated(),
        processes,
        process_table: table,
        child_alive,
        child_pid: None,
        mbench_exe: host.mbench_exe.is_some(),
        own_mbench: host.mbench_exe.as_ref().map(|p| p.to_string_lossy().into_owned()),
        own_pid: std::process::id(),
        pack_dir: mbench_detect::fsread::is_plain_dir(&pack.dir(&host.repo_root)),
        fx_opt_in,
        save: save::state(save_root),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const GAME: &str = "game.exe";

    fn ok() -> Facts {
        Facts { elevated: Some(false), processes: Some(vec!["explorer.exe".into()]), child_alive: false, mbench_exe: true, pack_dir: true, fx_opt_in: false, ..Default::default() }
    }

    #[test]
    fn each_blocker_refuses_with_zero_spawns() {
        let cases: Vec<(Facts, Refusal)> = vec![
            (Facts { child_alive: true, ..ok() }, Refusal::AlreadyRunning),
            (Facts { elevated: Some(true), ..ok() }, Refusal::Elevated),
            (Facts { elevated: None, ..ok() }, Refusal::Elevated),
            (Facts { processes: None, ..ok() }, Refusal::SnapshotFailed),
            (Facts { processes: Some(vec![GAME.into()]), ..ok() }, Refusal::GameRunning),
            (Facts { processes: Some(vec!["cargo.exe".into()]), ..ok() }, Refusal::CargoRunning),
            (Facts { processes: Some(vec!["mbench.exe".into()]), ..ok() }, Refusal::MbenchRunning),
            (Facts { mbench_exe: false, ..ok() }, Refusal::NoMbench),
            (Facts { pack_dir: false, ..ok() }, Refusal::PackMissing),
        ];
        for (f, want) in cases {
            let n = Cell::new(0);
            let r = try_start(Pack::V01Full, &f, GAME, || {
                n.set(n.get() + 1);
                Ok(())
            });
            assert_eq!(r.err(), Some(want));
            assert_eq!(n.get(), 0, "{want:?} spawned");
        }
        let n = Cell::new(0);
        assert_eq!(try_start(Pack::Explosions, &ok(), GAME, || { n.set(1); Ok(()) }).err(), Some(Refusal::FxNotOptedIn));
        assert_eq!(n.get(), 0);
    }

    #[test]
    fn all_clear_spawns_once_and_a_second_run_is_refused() {
        let n = Cell::new(0);
        let mut f = ok();
        assert!(try_start(Pack::V01Full, &f, GAME, || { n.set(n.get() + 1); Ok(()) }).unwrap().is_ok());
        f.child_alive = true;
        assert_eq!(try_start(Pack::V01Full, &f, GAME, || { n.set(n.get() + 1); Ok(()) }).err(), Some(Refusal::AlreadyRunning));
        assert_eq!(n.get(), 1);
        assert!(try_start(Pack::Explosions, &Facts { fx_opt_in: true, ..ok() }, GAME, || Ok(())).is_ok());
    }

    #[test]
    fn busy_refusals_name_the_blocking_process_and_pid() {
        let with = |name: &str, pid: u32| Facts { processes: Some(vec![name.into()]), process_table: Some(vec![Proc::named(name, pid)]), ..ok() };
        for (f, want, needle) in [
            (with("cargo.exe", 4242), Refusal::CargoRunning, "cargo.exe"),
            (with("mbench.exe", 777), Refusal::MbenchRunning, "mbench.exe"),
            (with(GAME, 5151), Refusal::GameRunning, GAME),
            (Facts { child_alive: true, child_pid: Some(9001), ..ok() }, Refusal::AlreadyRunning, "mbench.exe"),
        ] {
            let b = decide_detail(Pack::V01Full, &f, GAME).unwrap_err();
            assert_eq!(b.refusal, want);
            let t = b.text();
            assert!(t.contains(needle), "{t}");
        }
        let c = decide_detail(Pack::V01Full, &with("cargo.exe", 4242), GAME).unwrap_err().text();
        assert!(c.contains("4242") && c.contains("PID"), "{c}");
        let g = decide_detail(Pack::V01Full, &with(GAME, 5151), GAME).unwrap_err().text();
        assert!(g.contains("5151") && g.contains(GAME), "{g}");
        let a = decide_detail(Pack::V01Full, &Facts { child_alive: true, child_pid: Some(9001), ..ok() }, GAME).unwrap_err().text();
        assert!(a.contains("9001"), "{a}");
        // Without a process table the name from the process list still appears; no invented PID.
        let only_names = Facts { processes: Some(vec!["cargo.exe".into()]), process_table: None, ..ok() };
        let t = decide_detail(Pack::V01Full, &only_names, GAME).unwrap_err().text();
        assert!(t.contains("cargo.exe") && !t.contains("PID"), "{t}");
        // Other refusals keep their plain text.
        let e = decide_detail(Pack::V01Full, &Facts { elevated: Some(true), ..ok() }, GAME).unwrap_err();
        assert_eq!(e.refusal, Refusal::Elevated);
        assert_eq!(e.text(), Refusal::Elevated.text());
    }

    /// R31: only a save still in the opening tutorial blocks a run (zero spawns);
    /// an unknown save fails open; a post-tutorial save passes.
    #[test]
    fn save_prerequisite_blocks_only_the_opening_tutorial() {
        let done = Facts { save: SaveState { bucket: Some("70-100"), tutorial: Tutorial::Done }, ..ok() };
        assert!(decide_detail(Pack::V01Full, &done, GAME).is_ok());
        let unknown = Facts { save: SaveState::default(), ..ok() };
        assert!(decide_detail(Pack::V01Full, &unknown, GAME).is_ok(), "unknown save fails open");
        let n = Cell::new(0);
        assert!(try_start(Pack::V01Full, &unknown, GAME, || {
            n.set(n.get() + 1);
            Ok(())
        })
        .is_ok());
        assert_eq!(n.get(), 1, "unknown save still starts (fail-open)");
        let not_done = Facts { save: SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone }, ..ok() };
        let b = decide_detail(Pack::V01Full, &not_done, GAME).unwrap_err();
        assert_eq!(b.refusal, Refusal::TutorialNotDone);
        let t = b.text();
        assert!(t.contains("tutorial") && t.contains("free roam") && t.contains("save") && t.contains("Check again"), "{t}");
        let n = Cell::new(0);
        let r = try_start(Pack::V01Full, &not_done, GAME, || {
            n.set(n.get() + 1);
            Ok(())
        });
        assert_eq!(r.err(), Some(Refusal::TutorialNotDone));
        assert_eq!(n.get(), 0, "not done must spawn nothing");
        // Busy processes still win over the save state (RB5 order).
        let busy = Facts { processes: Some(vec!["cargo.exe".into()]), ..not_done.clone() };
        assert_eq!(decide_detail(Pack::V01Full, &busy, GAME).unwrap_err().refusal, Refusal::CargoRunning);
    }

    /// R31: the visible pre-run warning carries the save bucket and the shared
    /// tutorial message; done saves show no warning.
    #[test]
    fn save_warning_and_line_texts() {
        let done = SaveState { bucket: Some("30-70"), tutorial: Tutorial::Done };
        assert!(save_warning(done).is_none());
        assert_eq!(save_line(done), "Save completion: 30-70 % (after the tutorial).");
        let unknown = SaveState::default();
        let w = save_warning(unknown).expect("unknown warns");
        assert!(w.contains("Save completion: unknown"), "{w}");
        assert!(w.contains(save::tutorial_message(Tutorial::Unknown).unwrap()), "{w}");
        assert!(w.contains("goes on anyway"), "{w}");
        let not_done = SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone };
        let w = save_warning(not_done).expect("not done warns");
        assert!(w.contains("Save completion: <30 %"), "{w}");
        assert!(w.contains(save::tutorial_message(Tutorial::NotDone).unwrap()), "{w}");
        assert!(w.contains("Next step:") && w.contains("free roam"), "{w}");
    }

    /// d5: mbench.exe is matched by its full image path, never by name alone.
    /// An unrelated mbench.exe elsewhere is allowed; the launcher's own
    /// mbench.exe (same image path) blocks; its transient helper children
    /// (parent pid == the launcher pid) are ignored; an unreadable image is
    /// still refused (fail closed).
    #[test]
    fn mbench_process_is_matched_by_image_path_and_own_helpers_are_ignored() {
        let own = r"C:\Apps\MedusaBench\mbench.exe";
        let base = Facts { own_mbench: Some(own.into()), own_pid: 9000, ..ok() };
        let proc = |name: &str, pid: u32, image: Option<&str>, parent_pid: u32| Proc { name: name.into(), pid, image: image.map(str::to_string), parent_pid };
        // Unrelated mbench.exe elsewhere: allowed (even with its name in the
        // plain process list, its image path is not the launcher's own).
        let other = Facts { processes: Some(vec!["mbench.exe".into()]), process_table: Some(vec![proc("mbench.exe", 111, Some(r"D:\Other\tools\mbench.exe"), 500)]), ..base.clone() };
        assert!(decide_detail(Pack::V01Full, &other, GAME).is_ok(), "an unrelated mbench.exe elsewhere must not block");
        // Same image path (case-insensitive): blocked.
        let own_proc = Facts { processes: Some(vec!["mbench.exe".into()]), process_table: Some(vec![proc("mbench.exe", 222, Some(r"c:\apps\medusabench\MBENCH.EXE"), 500)]), ..base.clone() };
        let b = decide_detail(Pack::V01Full, &own_proc, GAME).unwrap_err();
        assert_eq!(b.refusal, Refusal::MbenchRunning);
        assert_eq!(b.proc.as_ref().map(|p| p.pid), Some(222));
        assert!(b.text().contains("Recover") && b.text().contains("222"), "{}", b.text());
        // The launcher's own helper child (same image, parent = launcher pid): ignored.
        let helper = Facts { process_table: Some(vec![proc("mbench.exe", 333, Some(own), 9000)]), ..base.clone() };
        assert!(decide_detail(Pack::V01Full, &helper, GAME).is_ok(), "own helper child must not block Start");
        // A helper's own child (parent pid != launcher pid) still blocks as an orphan.
        let orphan = Facts { process_table: Some(vec![proc("mbench.exe", 444, Some(own), 1)]), ..base.clone() };
        assert_eq!(decide_detail(Pack::V01Full, &orphan, GAME).unwrap_err().refusal, Refusal::MbenchRunning);
        // Unreadable image path with the launcher exe known: fail closed.
        let unreadable = Facts { process_table: Some(vec![proc("mbench.exe", 555, None, 1)]), ..base.clone() };
        assert_eq!(decide_detail(Pack::V01Full, &unreadable, GAME).unwrap_err().refusal, Refusal::MbenchRunning);
        // Launcher path unknown: the fallback still refuses by name.
        let unknown_own = Facts { own_mbench: None, process_table: Some(vec![proc("mbench.exe", 666, Some(r"D:\x\mbench.exe"), 1)]), ..ok() };
        assert_eq!(decide_detail(Pack::V01Full, &unknown_own, GAME).unwrap_err().refusal, Refusal::MbenchRunning);
        // own_pid 0 never matches a real parent (PID 0 is the idle process).
        let no_self = Facts { own_pid: 0, process_table: Some(vec![proc("mbench.exe", 777, Some(own), 0)]), ..base };
        assert_eq!(decide_detail(Pack::V01Full, &no_self, GAME).unwrap_err().refusal, Refusal::MbenchRunning);
    }

    /// d5: the "Run anyway" cargo override skips only the cargo refusal; every
    /// later check (missing tool, missing pack, save prerequisite) still runs.
    #[test]
    fn cargo_override_skips_only_the_cargo_refusal() {
        let cargo_missing_exe = Facts { processes: Some(vec!["cargo.exe".into()]), process_table: Some(vec![Proc::named("cargo.exe", 42)]), mbench_exe: false, ..ok() };
        assert_eq!(decide_detail(Pack::V01Full, &cargo_missing_exe, GAME).unwrap_err().refusal, Refusal::CargoRunning);
        assert_eq!(decide_detail_with(Pack::V01Full, &cargo_missing_exe, GAME, true).unwrap_err().refusal, Refusal::NoMbench);
        let cargo_ok = Facts { processes: Some(vec!["cargo.exe".into()]), process_table: Some(vec![Proc::named("cargo.exe", 42)]), ..ok() };
        assert!(decide_detail_with(Pack::V01Full, &cargo_ok, GAME, true).is_ok());
        let cargo_not_done = Facts { processes: Some(vec!["cargo.exe".into()]), save: SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone }, ..ok() };
        assert_eq!(decide_detail_with(Pack::V01Full, &cargo_not_done, GAME, true).unwrap_err().refusal, Refusal::TutorialNotDone);
    }

    #[test]
    fn snapshot_sees_this_process_and_the_game_name_is_folded() {
        let names = process_names().expect("snapshot");
        assert!(names.iter().any(|n| n.starts_with("mbench_ui") || n.contains("mbench")), "own process not listed");
        assert_eq!(game_exe(), game_exe().to_lowercase());
    }
}
