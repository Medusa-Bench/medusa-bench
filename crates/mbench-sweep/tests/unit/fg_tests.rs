// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1F.1: the image-rule parity (F-A3), the watcher state machine (F-A6),
//! the combined FG table (F-A8) and the source checks of the runner wiring.

use crate::measure::{self, FgMode, FgSource};
use crate::pmcap::{self, Action, Obs, Watch};
use mbench_presentmon::fg::{PmFgObs, MIN_FG_ROWS};
use mbench_presentmon::PmFgCode;
use std::path::Path;
use std::time::Duration;

const RUNNER: &str = include_str!("../../src/runner.rs");
const PMCAP: &str = include_str!("../../src/pmcap.rs");
const SPAWN: &str = include_str!("../../src/spawn.rs");
const MEASURE: &str = include_str!("../../src/measure.rs");

/// The text of `fn <name>` in `src` (from its `fn` line to the first `}` at
/// the item's own indentation).
fn body<'a>(src: &'a str, head: &str) -> &'a str {
    let at = src.find(head).unwrap_or_else(|| panic!("{head} not found"));
    let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    let indent = &src[line_start..at];
    let indent: String = indent.chars().take_while(|c| *c == ' ').collect();
    let close = format!("\n{indent}}}\n");
    let rest = &src[at..];
    &rest[..rest.find(&close).unwrap_or_else(|| panic!("{head}: no end")) + close.len()]
}

// ------------------------------------------------------------- F-A3 parity

/// F-A3 (`f3_image_rule_parity`): the presentmon copy of the path rule
/// gives `paths::is_under_or_eq`'s result on every root/image vector (with
/// the vector image's own file name allowed, so only the path rule
/// decides). A bare `starts_with` rule fails vector (3).
#[test]
fn f3_image_rule_parity() {
    let vectors: [(&str, &str, &str); 12] = [
        ("(1)", r"C:\g\t\bin\larp.exe", r"C:\g\t"),
        ("(3)", r"C:\g\t2\larp.exe", r"C:\g\t"),
        ("(4)", r"C:\G\T\bin\LARP.EXE", r"c:\g\t"),
        ("(5)", r"C:\g\t\larp.exe", r"\\?\C:\g\t"),
        ("(5r)", r"\\?\C:\g\t\larp.exe", r"C:\g\t"),
        ("(6)", r"\\srv\share\t\larp.exe", r"\\srv\share\t"),
        ("(6u)", r"\\?\UNC\srv\share\t\larp.exe", r"\\?\UNC\srv\share\t"),
        ("(7)", "C:/g/t/bin/larp.exe", "C:/g/t"),
        ("(7s)", "C:/g/t2/larp.exe", "C:/g/t"),
        ("(8)", r"C:\g\t\larp.exe", r"C:\g\t\"),
        ("(8s)", r"C:\g\t2\larp.exe", r"C:\g\t\"),
        ("(10)", r"C:\g", r"C:\g\t"),
    ];
    for (id, img, root) in vectors {
        let name = img.rsplit(['\\', '/']).next().unwrap();
        let names = [name];
        let pm = mbench_presentmon::capture::image_allowed(img, &mbench_presentmon::capture::ImageRule { root: Path::new(root), exe_names: &names, exact_images: &[] });
        let sweep = crate::paths::is_under_or_eq(img, root);
        assert_eq!(pm, sweep, "{id}: {img} under {root}");
    }
    // The probe: a bare prefix rule admits the sibling of vector (3).
    let bare = |img: &str, root: &str| img.to_ascii_lowercase().starts_with(&root.to_ascii_lowercase());
    let (img, root) = (r"C:\g\t2\larp.exe", r"C:\g\t");
    assert!(bare(img, root), "the probe rule");
    assert_ne!(bare(img, root), crate::paths::is_under_or_eq(img, root), "a bare starts_with would fail vector (3)");
}

// ------------------------------------------------------------- F-A6 watcher

/// A scripted run of the watcher: `pids(t)` is the snapshot at `t`;
/// `world(t)` says whether the live logs show the world at `t`;
/// `exit_at` is when the tool returns. Time advances by `poll` on `Sleep`.
/// Returns the action log with the time of each action.
fn simulate(pids: &dyn Fn(Duration) -> Option<Vec<u32>>, world: &dyn Fn(Duration) -> bool, exit_at: Option<Duration>, settle: Duration, seconds: u32) -> Vec<(Duration, Action)> {
    simulate_w(pids, world, &|_, _| crate::gamewin::pick(crate::pmcap::one_window_fixture(0).as_deref()), exit_at, settle, seconds)
}

/// [`simulate`] with the window decision `win(t, pid)` (Phase 0 PM target).
fn simulate_w(pids: &dyn Fn(Duration) -> Option<Vec<u32>>, world: &dyn Fn(Duration) -> bool, win: &dyn Fn(Duration, u32) -> crate::gamewin::Pick, exit_at: Option<Duration>, settle: Duration, seconds: u32) -> Vec<(Duration, Action)> {
    let poll = Duration::from_secs(5);
    let mut w = Watch::new(settle, seconds);
    let mut t = Duration::ZERO;
    let mut act = w.start();
    let mut log = vec![(t, act)];
    for _ in 0..1000 {
        if exit_at.is_some_and(|e| t >= e) && !matches!(act, Action::Done(_) | Action::Capture { .. }) {
            act = w.step(t, Obs::ToolExited);
            log.push((t, act));
        }
        act = match act {
            Action::ListPids => w.step(t, Obs::Pids(pids(t))),
            Action::ReadLogs => w.step(t, Obs::Logs { world: world(t) }),
            Action::CheckWindow { pid } => w.step(t, Obs::Window(win(t, pid))),
            Action::Sleep => {
                t += poll;
                w.step(t, Obs::Tick)
            }
            Action::Capture { .. } | Action::Done(_) => return log,
        };
        log.push((t, act));
    }
    panic!("the watcher never finished: {log:?}");
}

fn last(log: &[(Duration, Action)]) -> Action {
    log.last().unwrap().1
}

fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Phase 0 PM target regression (q-pm 2026-12-13: "PresentMon saw no frame
/// of the target process"): the only test-copy `larp.exe` pid is fixed, but
/// it owns no game window (it is not the process that presents, e.g. a
/// wrapper whose child presents). Before the fix the watcher captured it
/// anyway (`Capture { pid: 7 }` → an empty capture); now it never captures
/// a non-presenting pid and ends with a code.
#[test]
fn phase0_pm_target_must_present() {
    use crate::gamewin::{Pick, WinFacts, WinMode};
    let settle = s(30);
    let only7 = |_: Duration| Some(vec![7]);
    let world = |t: Duration| t >= s(40);
    let game = WinFacts { visible: true, auxiliary: false, client_w: 2560, client_h: 1440, mode: WinMode::Borderless, foreground: true, minimized: false, same_monitor: true };
    // The wrong pick: no window owned by the fixed pid, ever.
    let log = simulate_w(&only7, &world, &|_, _| Pick::None, None, settle, 60);
    assert_eq!(last(&log), Action::Done("PM_TARGET_NOT_PRESENTING"), "{log:?}");
    assert!(!log.iter().any(|(_, a)| matches!(a, Action::Capture { .. })), "a non-presenting pid is never captured");
    let (t_end, _) = *log.last().unwrap();
    assert!(t_end >= s(40) + settle + crate::pmcap::WINDOW_GRACE, "gives up only after the grace: {t_end:?}");
    // The same pid with its game window → captured.
    let log = simulate_w(&only7, &world, &|_, _| Pick::One(game), None, settle, 60);
    assert_eq!(last(&log), Action::Capture { pid: 7, seconds: 60 });
    // The window appears within the grace → captured then.
    let log = simulate_w(&only7, &world, &|t, _| if t >= s(90) { Pick::One(game) } else { Pick::None }, None, settle, 60);
    let (t_cap, cap) = *log.last().unwrap();
    assert_eq!(cap, Action::Capture { pid: 7, seconds: 60 });
    assert!(t_cap >= s(90), "{t_cap:?}");
    // Two candidate windows or a failed query → ambiguous (never a guess).
    for p in [Pick::Many, Pick::Failed] {
        let log = simulate_w(&only7, &world, &|_, _| p, None, settle, 60);
        assert_eq!(last(&log), Action::Done("PM_TARGET_AMBIGUOUS"), "{p:?}");
    }
    // The window is asked for the fixed pid only.
    let log = simulate_w(&only7, &world, &|_, pid| if pid == 7 { Pick::One(game) } else { Pick::Failed }, None, settle, 60);
    assert!(log.iter().all(|(_, a)| !matches!(a, Action::CheckWindow { pid } if *pid != 7)));
    // The new code is per-launch (retried), not machine-wide.
    assert!(crate::pmcap::per_launch("PM_TARGET_NOT_PRESENTING") && !crate::pmcap::machine_wide("PM_TARGET_NOT_PRESENTING"));
}

#[test]
fn f6_watch_states() {
    let settle = s(30);
    let never = |_: Duration| false;
    // 0 pids → wait (then the pid appears and the world comes).
    let log = simulate(&|t| Some(if t < s(20) { vec![] } else { vec![7] }), &|t| t >= s(40), None, settle, 60);
    assert_eq!(log[1].1, Action::Sleep, "0 pids → wait: {log:?}");
    assert_eq!(last(&log), Action::Capture { pid: 7, seconds: 60 });
    // World → capture at world + 30 (or the first poll after), with the plan's seconds.
    let (cap_t, cap) = *log.last().unwrap();
    assert_eq!(cap, Action::Capture { pid: 7, seconds: 60 });
    assert!(cap_t >= s(40) + settle && cap_t < s(40) + settle + s(5), "{cap_t:?}");
    // LF2-1: 2 pids are no failure before world: the watch keeps waiting
    // (here until the tool exits), and never captures before world + settle.
    let log = simulate(&|_| Some(vec![7, 8]), &never, Some(s(120)), settle, 60);
    assert_eq!(last(&log), Action::Done("PM_NOT_CAPTURED"));
    assert!(!log.iter().any(|(_, a)| matches!(a, Action::Capture { .. } | Action::CheckWindow { .. })));
    // LF2-1: the candidates are the latest snapshot; a pid change before or
    // during the settle is followed, and the presenting pid is captured.
    let log = simulate(&|t| Some(if t < s(10) { vec![7] } else { vec![9] }), &|t| t >= s(40), None, settle, 60);
    assert_eq!(last(&log), Action::Capture { pid: 9, seconds: 60 });
    let log = simulate(&|t| Some(if t < s(30) { vec![7] } else { vec![9] }), &|_| true, None, settle, 60);
    assert_eq!(last(&log), Action::Capture { pid: 9, seconds: 60 });
    // SR-1F-2: a failed snapshot (`None`) → ambiguous, never a wait and never a
    // capture: as the first observation, after the pid was fixed, and at the
    // world + settle re-check.
    type Snap = Box<dyn Fn(Duration) -> Option<Vec<u32>>>;
    let cases: [(&str, Snap); 3] = [
        ("first", Box::new(|_| None)),
        ("after fixed", Box::new(|t| if t < s(10) { Some(vec![7]) } else { None })),
        ("at the re-check", Box::new(|t| if t < s(30) { Some(vec![7]) } else { None })),
    ];
    for (what, p) in cases {
        let log = simulate(&*p, &|_| true, None, settle, 60);
        assert_eq!(last(&log), Action::Done("PM_TARGET_AMBIGUOUS"), "{what}: {log:?}");
        assert!(!log.iter().any(|(_, a)| matches!(a, Action::Capture { .. })), "{what}");
        // The `None` observation is the last one: it is answered by `Done`,
        // never by a wait.
        let n = log.len();
        assert_eq!(log[n - 2].1, Action::ListPids, "{what}: the last observation is a snapshot");
    }
    // Directly, in each state.
    let mut w = Watch::new(settle, 60);
    assert_eq!(w.step(s(0), Obs::Pids(None)), Action::Done("PM_TARGET_AMBIGUOUS"), "first observation");
    let mut w = Watch::new(settle, 60);
    assert_eq!(w.step(s(0), Obs::Pids(Some(vec![7]))), Action::ReadLogs);
    assert_eq!(w.step(s(0), Obs::Pids(None)), Action::Done("PM_TARGET_AMBIGUOUS"), "after the pid is fixed");
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7])));
    assert_eq!(w.step(s(1), Obs::Logs { world: true }), Action::Sleep);
    assert_eq!(w.step(s(31), Obs::Tick), Action::ListPids);
    assert_eq!(w.step(s(31), Obs::Pids(None)), Action::Done("PM_TARGET_AMBIGUOUS"), "at the re-check");
    // Log bytes observed before the pid was fixed never yield world.
    let mut w = Watch::new(settle, 60);
    assert_eq!(w.step(s(0), Obs::Logs { world: true }), Action::Sleep, "ignored before the pid");
    assert_eq!(w.step(s(5), Obs::Tick), Action::ListPids);
    assert_eq!(w.step(s(5), Obs::Pids(Some(vec![7]))), Action::ReadLogs);
    assert_eq!(w.step(s(5), Obs::Logs { world: false }), Action::Sleep);
    for k in 0..20u64 {
        let t = s(10 + 5 * k);
        assert_eq!(w.step(t, Obs::Tick), Action::ListPids);
        assert_eq!(w.step(t, Obs::Pids(Some(vec![7]))), Action::ReadLogs, "no world yet at {t:?}");
        assert_eq!(w.step(t, Obs::Logs { world: false }), Action::Sleep);
    }
    // The tool exits before the capture → PM_NOT_CAPTURED.
    let log = simulate(&|_| Some(vec![7]), &|t| t >= s(10), Some(s(25)), settle, 60);
    assert_eq!(last(&log), Action::Done("PM_NOT_CAPTURED"));
    let log = simulate(&|_| Some(vec![]), &never, Some(s(15)), settle, 60);
    assert_eq!(last(&log), Action::Done("PM_NOT_CAPTURED"));
    // E6: the production poll is at least 1 s; the production settle is 30 s.
    const { assert!(pmcap::PM_POLL.as_millis() >= 1000) };
    assert_eq!((pmcap::PM_POLL, pmcap::SETTLE_S), (Duration::from_secs(5), 30));
    // SR-1F-6: once world is fixed, no further log read.
    let log = simulate(&|_| Some(vec![7]), &|t| t >= s(15), None, settle, 60);
    let world_at = log.iter().position(|(t, a)| *a == Action::Sleep && *t >= s(15)).unwrap();
    assert!(!log[world_at..].iter().any(|(_, a)| *a == Action::ReadLogs), "{log:?}");
    assert!(matches!(last(&log), Action::Capture { .. }));
}

/// F-A6 / SR-1F-2 source checks: `live_game_count` maps a failed snapshot
/// (`game_pids` → `None`) to `usize::MAX` and otherwise counts the set;
/// `game_pids` returns `None`, not an empty set, when the snapshot fails.
#[test]
fn f6_game_pids_source() {
    let lgc = body(SPAWN, "pub fn live_game_count(");
    assert!(lgc.contains("match game_pids(root, exe_names) {") && lgc.contains("None => usize::MAX,") && lgc.contains("Some(v) => v.len(),"), "{lgc}");
    assert!(!lgc.contains("CreateToolhelp32Snapshot"), "one enumeration");
    let gp = body(SPAWN, "pub fn game_pids(");
    assert!(gp.contains("let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return None };"), "{gp}");
    assert!(gp.contains("_ => pids.push(e.th32ProcessID),"), "unreadable images are kept (fail closed)");
    // Live: no process named like this exists, so the set is empty, not None.
    let t = mbench_testkit::temp();
    assert_eq!(crate::spawn::game_pids(t.path(), &["no-such-game-x.exe"]), Some(vec![]));
}

/// S2b: runner-style pids (`--runtime`, e.g. vodka.exe under its own folder)
/// follow the same fail-closed watcher rules: one pid with one window is
/// captured; two pids (loader + child), a pid swap, or no window of the
/// runner never capture.
#[test]
fn s2b_runner_target_watch_states() {
    use crate::gamewin::{Pick, WinFacts, WinMode};
    let settle = s(30);
    let game = WinFacts { visible: true, auxiliary: false, client_w: 2560, client_h: 1440, mode: WinMode::Borderless, foreground: true, minimized: false, same_monitor: true };
    let world = |t: Duration| t >= s(40);
    let one = |_: Duration| Some(vec![4242]);
    let log = simulate_w(&one, &world, &|_, pid| if pid == 4242 { Pick::One(game) } else { Pick::Failed }, None, settle, 120);
    assert_eq!(last(&log), Action::Capture { pid: 4242, seconds: 120 });
    let log = simulate_w(&|_| Some(vec![4242, 4243]), &world, &|_, _| Pick::One(game), None, settle, 120);
    assert_eq!(last(&log), Action::Done("PM_TARGET_AMBIGUOUS"));
    assert!(!log.iter().any(|(_, a)| matches!(a, Action::Capture { .. })));
    let log = simulate_w(&one, &world, &|_, _| Pick::None, None, settle, 120);
    assert_eq!(last(&log), Action::Done("PM_TARGET_NOT_PRESENTING"));
    assert!(!log.iter().any(|(_, a)| matches!(a, Action::Capture { .. })));
    let log = simulate_w(&|t| Some(if t < s(10) { vec![4242] } else { vec![4243] }), &world, &|_, _| Pick::One(game), None, settle, 120);
    assert_eq!(last(&log), Action::Capture { pid: 4243, seconds: 120 }, "LF2-1: the latest candidate that presents");
}

/// LF2-1 (live 2026-12-16, VODKA: PM_TARGET_AMBIGUOUS, 0 frames): a runner
/// run sees the runner exe and the game exe. More than one candidate keeps
/// waiting until world + settle; then the one candidate that owns the game
/// window is captured. Two presenting candidates end ambiguous only after
/// the grace, with both kept for the diagnostics.
#[test]
fn lf2_1_several_candidates_pick_the_presenting_one() {
    use crate::gamewin::{Pick, WinFacts, WinMode};
    let settle = s(30);
    let game = WinFacts { visible: true, auxiliary: false, client_w: 2560, client_h: 1440, mode: WinMode::Borderless, foreground: true, minimized: false, same_monitor: true };
    let world = |t: Duration| t >= s(40);
    let (a, b) = (4242u32, 4243u32);
    // [a,b] then [b]: continues and captures b.
    let log = simulate_w(&|t| Some(if t < s(50) { vec![a, b] } else { vec![b] }), &world, &|_, _| Pick::One(game), None, settle, 120);
    assert_eq!(last(&log), Action::Capture { pid: b, seconds: 120 }, "{log:?}");
    // [a,b] where only b owns a window: captures b, at world + settle.
    let log = simulate_w(&|_| Some(vec![a, b]), &world, &|_, pid| if pid == b { Pick::One(game) } else { Pick::None }, None, settle, 120);
    let (t_cap, cap) = *log.last().unwrap();
    assert_eq!(cap, Action::Capture { pid: b, seconds: 120 });
    assert!(t_cap >= s(40) + settle && t_cap < s(40) + settle + s(5), "{t_cap:?}");
    assert!(log.iter().any(|(_, x)| *x == Action::CheckWindow { pid: a }) && log.iter().any(|(_, x)| *x == Action::CheckWindow { pid: b }), "both asked");
    // [a,b] both with windows: ambiguous after the grace, both listed.
    let mut w = Watch::new(settle, 120);
    let mut t = Duration::ZERO;
    let mut act = w.start();
    let mut n = 0;
    while !matches!(act, Action::Done(_) | Action::Capture { .. }) {
        n += 1;
        assert!(n < 1000, "never finished");
        act = match act {
            Action::ListPids => w.step(t, Obs::Pids(Some(vec![a, b]))),
            Action::ReadLogs => w.step(t, Obs::Logs { world: world(t) }),
            Action::CheckWindow { .. } => w.step(t, Obs::Window(Pick::One(game))),
            Action::Sleep => {
                t += s(5);
                w.step(t, Obs::Tick)
            }
            x => x,
        };
    }
    assert_eq!(act, Action::Done("PM_TARGET_AMBIGUOUS"));
    assert!(t >= s(40) + settle + pmcap::WINDOW_GRACE, "only after the grace: {t:?}");
    assert_eq!(w.candidates(), [a, b]);
    assert_eq!(w.most_candidates(), 2);
    // The diagnostics carry the candidate list (pid and image file name).
    let d = mbench_presentmon::capture::CaptureDiag::of_candidates(vec![(a, "vodka.exe".into()), (b, "game.exe".into())]);
    let h = d.human();
    assert!(h.contains("2 candidate processes") && h.contains("4242 vodka.exe") && h.contains("4243 game.exe"), "{h}");
    // A live image name of this process is its file name only, never a folder.
    let me = pmcap::image_file_name(std::process::id());
    assert!(!me.contains('\\') && me.to_ascii_lowercase().ends_with(".exe"), "{me}");
}

/// S2b: the image rule for a runner layout (runtime directory + runtime exe
/// name) against the test-copy layout, plus an exact child-title image path.
#[test]
fn s2b_image_rule_runner_layout() {
    use mbench_presentmon::capture::{image_allowed, ImageRule};
    use std::path::PathBuf;
    let names = ["vodka.exe"];
    let rule = ImageRule { root: Path::new(r"C:\r\VODKA"), exe_names: &names, exact_images: &[] };
    assert!(image_allowed(r"C:\r\VODKA\vodka.exe", &rule));
    assert!(image_allowed(r"C:\r\VODKA\VODKA.EXE", &rule));
    assert!(!image_allowed(r"C:\g\t\bin\larp.exe", &rule), "test-copy layout is not this runtime");
    assert!(!image_allowed(r"C:\r\VODKA2\vodka.exe", &rule), "sibling folder");
    assert!(!image_allowed(r"C:\r\VODKA\game_scarlett_master.exe", &rule), "other exe in the same folder");
    let exact = [PathBuf::from(r"C:\g\Game\game_scarlett_master.exe")];
    let rule2 = ImageRule { root: Path::new(r"C:\r\VODKA"), exe_names: &names, exact_images: &exact };
    assert!(image_allowed(r"C:\g\Game\game_scarlett_master.exe", &rule2));
    assert!(!image_allowed(r"C:\g\Game\other.exe", &rule2));
    assert!(!image_allowed(r"C:\g\Game2\game_scarlett_master.exe", &rule2), "exact path only, not its folder");
}

/// S2b: `GameTarget` matches the exe name under the target root, ignores a
/// sibling folder and the test-copy name, and accepts an exact child-title
/// image path only as that exact path (two matches stay ambiguous).
#[test]
fn s2b_game_target_matches_runtime_dir_and_exact_image() {
    use std::process::{Child, Command, Stdio};
    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let t = mbench_testkit::temp();
    let src = mbench_testkit::helper_exe("mbench-sleeper");
    let bytes = std::fs::read(&src).unwrap();
    let spawn = |dst: &Path| -> Kill {
        mbench_testkit::put(dst.parent().unwrap(), dst.file_name().unwrap().to_str().unwrap(), &bytes);
        Kill(Command::new(dst).arg("60").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn helper"))
    };
    let rt = t.path().join("VODKA");
    let a = spawn(&rt.join("vodka.exe"));
    let target = crate::spawn::GameTarget { root: rt.clone(), exe_names: vec!["vodka.exe".into()], exact_images: Vec::new() };
    let mut seen = target.pids();
    for _ in 0..40 {
        if seen.as_ref().is_some_and(|v| v.contains(&a.0.id())) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        seen = target.pids();
    }
    let pids = seen.expect("snapshot");
    assert!(pids.contains(&a.0.id()) && pids.iter().all(|p| *p == a.0.id()), "only the runtime pid: {pids:?}");
    assert_eq!(target.verified_pid(), Some(a.0.id()));
    // The test-copy target name does not match the runner exe.
    let larp = crate::spawn::GameTarget { root: t.path().to_path_buf(), exe_names: vec!["larp.exe".into()], exact_images: Vec::new() };
    assert!(!larp.pids().unwrap().contains(&a.0.id()));
    // A sibling folder with the same exe name is not matched.
    let b = spawn(&t.path().join("VODKA2").join("vodka.exe"));
    std::thread::sleep(std::time::Duration::from_millis(50));
    let pids = target.pids().unwrap();
    assert!(pids.contains(&a.0.id()) && !pids.contains(&b.0.id()), "{pids:?}");
    // An exact child-title image is matched only as that exact path; two matches are ambiguous.
    let game = t.path().join("Game").join("game_scarlett_master.exe");
    let g = spawn(&game);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!target.pids().unwrap().contains(&g.0.id()), "not matched without the exact path");
    let with_title = crate::spawn::GameTarget { exact_images: vec![game.clone()], ..target.clone() };
    let pids = with_title.pids().unwrap();
    assert!(pids.contains(&a.0.id()) && pids.contains(&g.0.id()) && !pids.contains(&b.0.id()), "{pids:?}");
    assert_eq!(with_title.verified_pid(), None, "two matching pids are ambiguous");
    let exact_only = crate::spawn::GameTarget { root: t.path().join("nowhere"), exe_names: vec!["no-such.exe".into()], exact_images: vec![game] };
    assert_eq!(exact_only.verified_pid(), Some(g.0.id()));
}

// ------------------------------------------------------------- F-A8 combined mode

/// F-A8 (`f8_fg_combined_table`): one case per row of the scope 1.3 table.
#[test]
fn f8_fg_combined_table() {
    use FgMode::{Off, On, Unknown};
    use PmFgObs::{Generated, NotCounted};
    let m = MIN_FG_ROWS;
    let c = measure::fg_combined;
    for cfg in [Off, On, Unknown] {
        assert_eq!(c(cfg, None), (cfg, FgSource::Config, None), "no capture");
        assert_eq!(c(cfg, Some(NotCounted(PmFgCode::PmNoFrametype))), (cfg, FgSource::Config, Some("PM_NO_FRAMETYPE")));
        assert_eq!(c(cfg, Some(NotCounted(PmFgCode::PmLaunchMismatch))), (cfg, FgSource::Config, Some("PM_LAUNCH_MISMATCH")));
        for g in [1, m - 1] {
            assert_eq!(c(cfg, Some(Generated(g))), (Unknown, FgSource::Presentmon, Some("PM_FG_NOT_TYPED")), "{cfg:?} {g}");
        }
    }
    assert_eq!(c(On, Some(Generated(m))), (On, FgSource::ConfigPresentmon, None));
    assert_eq!(c(Unknown, Some(Generated(m))), (On, FgSource::Presentmon, None));
    assert_eq!(c(Off, Some(Generated(m + 500))), (On, FgSource::Presentmon, Some("FG_CONFIG_MISMATCH")));
    assert_eq!(c(Off, Some(Generated(0))), (Off, FgSource::ConfigPresentmon, None));
    assert_eq!(c(On, Some(Generated(0))), (Unknown, FgSource::ConfigPresentmon, Some("FG_CONFIG_MISMATCH")));
    assert_eq!(c(Unknown, Some(Generated(0))), (Unknown, FgSource::Config, None), "E7: zero rows never mean off");
    assert_eq!([FgSource::Config, FgSource::Presentmon, FgSource::ConfigPresentmon].map(FgSource::as_str), ["config", "presentmon", "config+presentmon"]);
    // `fg_combined` is the only new FG-mode function; `fg_mode(out, err)` keeps its signature.
    assert!(MEASURE.contains("pub fn fg_mode(out: &[u8], err: Option<&[u8]>) -> FgMode {"));
    assert_eq!(MEASURE.matches("pub fn fg_combined(").count(), 1);
}

// ------------------------------------------------------------- source checks

/// F-A8 / scope 6: `evaluate`'s signature line is the `BASE` one, and
/// `runner.rs` calls only `evaluate_with_pm` (no direct `evaluate` call).
#[test]
fn f8_evaluate_signature_and_callers() {
    assert!(MEASURE.contains("\npub fn evaluate(paths: &Paths, c: &Checked, table: &Table, arm: &CheckedArm, dir: &Path, tool_exit: Option<u32>) -> Facts {\n"));
    assert!(!RUNNER.contains("measure::evaluate("), "a direct evaluate call in runner.rs");
    assert_eq!(RUNNER.matches("measure::evaluate_with_pm(").count(), 3, "launch_facts (measured and warm-up) and collect_measured");
    assert_eq!(RUNNER.matches("report::build(").count(), 0);
    assert_eq!(RUNNER.matches("report::build_pm(").count(), 2);
}

/// F-A7 / SR-1F-11 source check: in `launch_once`, `run_tool` → stop flag →
/// `join()` → persist → `wait_no_game` → evaluate; no write call in the
/// watcher closure; the thread gets owned values, never `ctx`.
#[test]
fn f7_runner_order_source() {
    let lo = body(RUNNER, "fn launch_once(");
    let pos = |needle: &str| lo.find(needle).unwrap_or_else(|| panic!("{needle} not in launch_once"));
    let order = [
        "scope.spawn(|| pmcap::watch(w, &stop, capture_fn))",
        "let exit = spawn::run_tool(&ctx.paths.tool, &plan::overhead_tool_args(c, &sw.run, &s, attempt, &ctx.hooks), ctx.paths.minute * c.spec.timeouts.launch_minutes);",
        "stop.store(true, Ordering::SeqCst);",
        "h.join()",
        "ctx.wrote();\n                if let Err(e) = pmcap::persist(",
        "let left = spawn::wait_no_game(",
        "launch_facts(ctx, c, slot.arm, &d, e.code, &sw.dir, &name, warmup)",
    ];
    for w in order.windows(2) {
        assert!(pos(w[0]) < pos(w[1]), "{} before {}", w[0], w[1]);
    }
    assert_eq!(lo.matches("spawn::run_tool(").count(), 1, "one run_tool call");
    let closure = &lo[pos("scope.spawn(")..pos("let exit = spawn::run_tool(")];
    for bad in ["ctx", "wrote", "persist", "durable", "write"] {
        assert!(!closure.contains(bad), "the watcher closure names {bad}: {closure}");
    }
    let watch = body(PMCAP, "pub fn watch(");
    for bad in ["persist", "durable", "out::", "wrote", ".write("] {
        assert!(!watch.contains(bad), "the watcher names {bad}");
    }
    // The watcher input: the test root for logs, and the target root/names (unchanged test copy).
    assert!(lo.contains("pmcap::WatchInput { test_root: ctx.paths.test_root.clone(), target_root: ctx.paths.test_root.clone(), exe_names: spawn::game_exe_names().into_iter().map(str::to_string).collect(), exact_images: Vec::new(),"));
}

/// F-A3 / F-A5 (SR-1F-1, SR-1F-4) source checks of the production capture:
/// `locate`, `verify` and `perm::check` in the same function before
/// `run_unpersisted`; the image rule is the request's target root, exe
/// names and exact images (set from `ctx.paths.test_root` and
/// `spawn::game_exe_names()` in `launch_once`); no env read; `run` is never called.
#[test]
fn f3_f5_production_capture_source() {
    let cp = body(PMCAP, "pub fn capture_production(");
    let at = |n: &str| cp.find(n).unwrap_or_else(|| panic!("{n} not in capture_production"));
    assert!(at("mbench_presentmon::locate(None, r.pm)") < at("capture::run_unpersisted("));
    assert!(at("mbench_presentmon::verify(&p, r.pm)") < at("capture::run_unpersisted("));
    assert!(at("perm::check()") < at("capture::run_unpersisted("));
    assert!(cp.contains("ImageRule { root: r.target_root, exe_names: r.exe_names, exact_images: r.exact_images }"));
    assert!(cp.contains("out: None, keep_csv: false"));
    for bad in ["MBENCH_PRESENTMON", "sweep_pm_env", "var_os", "env::var"] {
        assert!(!cp.contains(bad), "capture_production names {bad}");
    }
    // `run(` of mbench-presentmon's capture is never called by the sweep.
    for src in [RUNNER, PMCAP] {
        assert!(!src.contains(&["capture::", "run("].concat()), "the persisting capture in the sweep");
    }
    // The pm env is built once (preflight), and the plan line builds its own.
    assert_eq!(RUNNER.matches("capture::sweep_pm_env()").count(), 2);
    let pf = body(RUNNER, "fn preflight(");
    assert!(pf.find("pins_present(ctx, &c)?;").unwrap() < pf.find("ctx.pm_readiness_check(&pm)?;").unwrap(), "readiness last in preflight");
}

/// F-A5 source check: `pm_readiness` calls `locate`, `verify`,
/// `perm::check`, `etw::list_mbench` and `pm_dir_ready` in that order; it and
/// `pm_dir_ready` name no spawn, create, write, rename or remove call;
/// `pm_dir_ready` calls the ACL check only after the `NotFound` return and
/// the `.staging-*` listing; preflight and the plan line call the readiness
/// (the seam replaces it only in test builds).
#[test]
fn f5_readiness_source() {
    let r = body(PMCAP, "pub fn pm_readiness(");
    let steps = ["mbench_presentmon::locate(", "mbench_presentmon::verify(", "perm::check()", "etw::list_mbench()", "pm_dir_ready(host)"];
    let at: Vec<usize> = steps.iter().map(|s| r.find(s).unwrap_or_else(|| panic!("{s}"))).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
    let d = body(PMCAP, "pub fn pm_dir_ready(");
    for b in [r, d] {
        for bad in ["spawn", "Command", "create", "write", "rename", "remove", "copy", "delete", "Create", "Write"] {
            assert!(!b.contains(bad), "readiness names {bad}");
        }
    }
    let nf = d.find("ErrorKind::NotFound => return Ok(())").unwrap();
    let st = d.find("\".staging-\"").unwrap();
    let acl_at = d.find("acl::check_pm_out_dir(&dir, OutDirKind::Default)").unwrap();
    assert!(nf < st && st < acl_at);
    let ctx_check = body(RUNNER, "fn pm_readiness_check(");
    assert!(ctx_check.contains("pmcap::pm_readiness(pm, &pm.host)"));
    let seam = ctx_check.find("self.pm_ready").unwrap();
    let gate = ctx_check.find("#[cfg(any(test, feature = \"testkit\"))]").unwrap();
    assert!(gate < seam, "the seam is test-only");
    assert!(body(RUNNER, "fn preflight(").contains("ctx.pm_readiness_check(&pm)?;"));
    assert!(body(RUNNER, "pub fn plan(").contains("ctx.pm_readiness_check(&mbench_presentmon::capture::sweep_pm_env())"));
}

/// F-A7: the closed code table (SR-1F-10).
#[test]
fn f7_code_table() {
    for c in ["PM_STAGING_UNEXPECTED", "PM_STAGING_LEFTOVER", "PM_OUT_DIR_WEAK_ACL", "PM_OUT_DIR_NOT_OWNED", "PM_OUT_DIR_MISSING", "NEEDS_PERMISSION", "PM_PERM_DISAGREE", "PM_ELEVATION_REQUIRED", "PM_MITIGATION_UNAVAILABLE", "PM_SESSION_LEAKED", "PM_SESSION_NAME_BUSY", "PM_SESSION_QUERY_FAILED", "PM_HASH_MISMATCH", "PM_EXE_NOT_CONFIGURED", "PM_EXE_NOT_FOUND", "PM_SIZE_MISMATCH", "PM_SIGNATURE_INVALID", "PM_SIGNER_UNEXPECTED", "PM_PATH_REJECTED", "PM_DIR_UNSAFE", "PM_OPEN_FAILED", "PM_NET_MODULE_LOADED", "PM_CRYPTNET_LOADED", "PM_IMAGE_SWAPPED", "PM_JOB_FAILED", "PM_SPAWN_FAILED", "PRIVACY_HIT", "PM_SOMETHING_NEW", ""] {
        assert!(pmcap::machine_wide(c) && !pmcap::per_launch(c), "{c} must be machine-wide");
    }
    for c in ["PM_TARGET_AMBIGUOUS", "PM_TARGET_IMAGE_REFUSED", "PM_PID_NOT_FOUND", "PM_PID_EXITED", "PM_CAPTURE_TOO_SHORT", "PM_CAPTURE_INVALID", "PM_TIMEOUT", "PM_FAILED", "PM_CSV_HEADER_DRIFT", "PM_CSV_ROW_INVALID", "PM_QPC_FREQ_INVALID", "PM_SUMMARY_INCONSISTENT", "PM_PARSE_PANIC", "PM_NOT_CAPTURED"] {
        assert!(pmcap::per_launch(c) && !pmcap::machine_wide(c), "{c} must be per-launch");
    }
    assert!(!pmcap::machine_wide("OK") && !pmcap::per_launch("OK"));
}

// ------------------------------------------------------------- fixtures

/// A `Valid`, consistent capture summary by the pinned PresentMon, bound to
/// launch `name`, over 60 s: `app` rendered fps, `disp` displayed fps and
/// `generated` XeFG rows (`disp * 60 <= app * 60 + generated`).
pub(super) fn pm_summary(name: &str, app: f64, disp: f64, generated: u64) -> mbench_core::pm::PmSummary {
    use mbench_core::pm::{PmProvenance, PmSummary, PmTimeUnit, PmValidity, PMCAPTURE_SCHEMA, PM_VERSION};
    use mbench_core::{SafeHex, SafeSchema, SafeToken, SafeVersion};
    let dur = 60_000.0;
    let n_app = (app * 60.0).round() as u64;
    let n_disp = (disp * 60.0).round() as u64;
    let s = PmSummary {
        schema: SafeSchema::new(PMCAPTURE_SCHEMA).unwrap(),
        pm_version: SafeVersion::new(PM_VERSION).unwrap(),
        provenance: PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&mbench_presentmon::pin::hex(&mbench_presentmon::pin::PM_SHA256)).unwrap() },
        time_unit: PmTimeUnit::Qpc,
        frame_type_tracked: true,
        duration_ms: dur,
        n_rows: n_app + generated,
        n_unparsed: 0,
        n_other_pid: 0,
        n_other_swapchain: 0,
        n_application: n_app,
        n_intel_xefg: generated,
        n_amd_afmf: 0,
        n_amd_fsr_fg: 0,
        n_unknown: 0,
        n_displayed: n_disp,
        n_dropped: 0,
        n_app_intervals: n_app,
        n_disp_intervals: n_disp,
        app_fps: Some(1000.0 * n_app as f64 / dur),
        displayed_fps: Some(1000.0 * n_disp as f64 / dur),
        csv_sha256: SafeHex::new(&"a".repeat(64)).unwrap(),
        launch_id: Some(SafeToken::new(name).unwrap()),
        validity: PmValidity::Valid,
        flags: vec![],
    };
    assert_eq!(s.check_invariants(), Ok(()), "fixture {name} {app} {disp} {generated}");
    s
}

/// A `presentmon: true` spec (window 2) with OptiScaler `Dx12Upscaler` variants.
pub(super) fn pm_spec(variants: &[(&str, &str)], repeats: u32, launches: u32, presentmon: bool) -> Vec<u8> {
    let mut v: serde_json::Value = serde_json::from_slice(&super::spec(variants, repeats, launches)).unwrap();
    v["presentmon"] = serde_json::json!(presentmon);
    v["window_minutes"] = serde_json::json!(2);
    serde_json::to_vec(&v).unwrap()
}

/// No silent failure: every way a watch ends without a capture names a reason
/// (the run folder's `pm-diag.json` and the printed line carry it).
#[test]
fn watch_end_reasons() {
    use crate::gamewin::Pick;
    let settle = s(30);
    // Tool exit while no game process was seen.
    let mut w = Watch::new(settle, 60);
    assert_eq!(w.step(s(0), Obs::Pids(Some(vec![]))), Action::Sleep);
    assert_eq!(w.step(s(5), Obs::ToolExited), Action::Done("PM_NOT_CAPTURED"));
    assert_eq!((w.reason(), w.world_seen()), ("WATCH_TOOL_EXITED_NO_PROCESS", None));
    // Tool exit before the live log showed the world (the VODKA 0.7.3 case).
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7])));
    w.step(s(0), Obs::Logs { world: false });
    assert_eq!(w.step(s(200), Obs::ToolExited), Action::Done("PM_NOT_CAPTURED"));
    assert_eq!((w.reason(), w.candidates()), ("WATCH_TOOL_EXITED_BEFORE_WORLD", &[7u32][..]));
    // Tool exit during the settle time.
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7])));
    w.step(s(10), Obs::Logs { world: true });
    assert_eq!(w.step(s(20), Obs::ToolExited), Action::Done("PM_NOT_CAPTURED"));
    assert_eq!((w.reason(), w.world_seen()), ("WATCH_TOOL_EXITED_SETTLING", Some(s(10))));
    // Tool exit after the settle with no single window yet: the round is kept.
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7, 8])));
    w.step(s(0), Obs::Logs { world: true });
    assert_eq!(w.step(s(31), Obs::Pids(Some(vec![7, 8]))), Action::CheckWindow { pid: 7 });
    assert_eq!(w.step(s(31), Obs::Window(Pick::None)), Action::CheckWindow { pid: 8 });
    assert_eq!(w.step(s(31), Obs::Window(Pick::Failed)), Action::Sleep);
    assert_eq!(w.step(s(40), Obs::ToolExited), Action::Done("PM_NOT_CAPTURED"));
    assert_eq!(w.reason(), "WATCH_TOOL_EXITED_NO_WINDOW");
    assert_eq!(w.window_round(), vec![(7, "none".to_string()), (8, "failed".to_string())]);
    // A failed snapshot.
    let mut w = Watch::new(settle, 60);
    assert_eq!(w.step(s(0), Obs::Pids(None)), Action::Done("PM_TARGET_AMBIGUOUS"));
    assert_eq!(w.reason(), "WATCH_SNAPSHOT_FAILED");
    // No single presenting window within the grace time.
    let log = simulate_w(&|_| Some(vec![7]), &|_| true, &|_, _| Pick::None, None, settle, 60);
    assert_eq!(last(&log), Action::Done("PM_TARGET_NOT_PRESENTING"));
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7])));
    w.step(s(0), Obs::Logs { world: true });
    w.step(s(31), Obs::Pids(Some(vec![7])));
    assert_eq!(w.step(s(100), Obs::Window(Pick::Many)), Action::Done("PM_TARGET_AMBIGUOUS"));
    assert_eq!((w.reason(), w.window_round()), ("WATCH_NO_SINGLE_WINDOW", vec![(7, "many".to_string())]));
    // A capture that started has no watch reason (the capture result carries its own code).
    let mut w = Watch::new(settle, 60);
    w.step(s(0), Obs::Pids(Some(vec![7])));
    w.step(s(0), Obs::Logs { world: true });
    w.step(s(31), Obs::Pids(Some(vec![7])));
    assert!(matches!(w.step(s(31), Obs::Window(crate::gamewin::pick(pmcap::one_window_fixture(0).as_deref()))), Action::Capture { pid: 7, .. }));
    assert_eq!(w.reason(), "");
}

/// The watch driver: a watch that ends without a capture always returns a
/// diagnostic with the reason, candidates and timings; a failed capture keeps
/// the watch facts beside its own.
#[test]
fn watch_driver_always_returns_a_diag() {
    use std::sync::atomic::AtomicBool;
    let t = mbench_testkit::temp();
    let w = pmcap::WatchInput {
        test_root: t.path().to_path_buf(),
        target_root: t.path().to_path_buf(),
        exe_names: vec!["mbench-no-such-game.exe".into()],
        exact_images: Vec::new(),
        settle: Duration::from_millis(10),
        poll: Duration::from_millis(10),
        seconds: 5,
        launch: "director-1".into(),
        pm: mbench_presentmon::capture::sweep_pm_env(),
        roots: vec![t.path().to_path_buf()],
        stop_at_tool_exit: true,
        windows: pmcap::one_window_fixture,
    };
    let stop = AtomicBool::new(true);
    let out = pmcap::watch(&w, &stop, &|_| panic!("no capture without a process"));
    assert_eq!(out.code, "PM_NOT_CAPTURED");
    let d = out.diag.expect("a diagnostic");
    assert_eq!(d.reason, "WATCH_TOOL_EXITED_NO_PROCESS");
    assert!(d.ended_ms.is_some() && d.candidates.is_empty() && d.world_seen_ms.is_none());
    assert!(d.human().starts_with("WATCH_TOOL_EXITED_NO_PROCESS: the run ended before a game process was seen"), "{}", d.human());
    assert!(d.to_json().contains("\"reason\": \"WATCH_TOOL_EXITED_NO_PROCESS\""));
}
