// SPDX-License-Identifier: GPL-3.0-or-later
//! DM-1 (record only): the host samples the game window's mode, client size
//! and focus at the Director's `GO` line and at each `SCENE n MEASURE_OPEN`,
//! and the focus about once a poll while a window is open (until its
//! `MEASURE_CLOSE`). The game window is found through the **verified target
//! pid** only (exactly one process matching the run's target descriptor,
//! [`mbench_sweep::spawn::GameTarget::verified_pid`]: the test copy's `larp.exe`
//! under the test root, or a runner's own exe under its folder, plus an exact
//! child-title image if one is named) and read with the read-only queries of
//! [`mbench_sweep::gamewin`]. The samples move and send nothing (the focus
//! keeper below is separate); no position, title or handle is kept.
//!
//! Fail closed: a sample that finds no single game window counts as not
//! foreground, so a window with such a sample is excluded (`FOCUS_LOST`).

use mbench_score::display::{DisplayRecord, Sample, WindowDisplay};
use mbench_sweep::focuskeep;
use mbench_sweep::gamewin::{self, Pick};
use mbench_sweep::spawn::GameTarget;
use std::time::{Duration, Instant};

/// The sampler (production: [`sample_game_window`]).
pub type Sampler = fn(&GameTarget, &mut Option<u32>) -> Sample;

/// The production sampler: the verified target pid (fixed at its first
/// successful check and reused; a later pid change reads as "no window"),
/// then exactly one candidate window of it.
pub fn sample_game_window(target: &GameTarget, pid: &mut Option<u32>) -> Sample {
    if pid.is_none() {
        *pid = target.verified_pid();
    }
    let Some(p) = *pid else { return Sample::unknown() };
    match gamewin::pick(gamewin::facts_of(p).as_deref()) {
        Pick::One(f) => Sample { found: true, mode: f.mode.as_str().into(), client_w: f.client_w, client_h: f.client_h, foreground: f.foreground },
        _ => Sample::unknown(),
    }
}

/// D3: the screenshot taker (production: [`shoot_game_window`]); `None` = no picture.
pub type Shooter = fn(&GameTarget, &mut Option<u32>) -> Option<Vec<u8>>;

/// Production: the PNG of the verified target pid's single foreground window.
pub fn shoot_game_window(target: &GameTarget, pid: &mut Option<u32>) -> Option<Vec<u8>> {
    if pid.is_none() {
        *pid = target.verified_pid();
    }
    mbench_sweep::shot::capture_game((*pid)?)
}

/// The focus keeper's seams (production: [`Keeper::production`]).
#[derive(Debug)]
pub struct Keeper {
    fg: fn() -> Option<(u32, String)>,
    bring: fn(u32) -> bool,
    escape: fn(),
    /// The verified target pid (looked up until found; production: the run's
    /// [`GameTarget`], e.g. the test-copy `larp.exe` or the runner's exe).
    pid_of: fn(&GameTarget) -> Option<u32>,
    /// LF2-3: is the foreground owner (pid) above us (an administrator window)?
    above: fn(u32) -> bool,
    /// Tell the taskbar the game's window is full screen (production:
    /// [`crate::fullscreen::mark_game_fullscreen`]); `true` when accepted.
    mark: fn(u32) -> bool,
    limit: focuskeep::RateLimit,
}

impl Keeper {
    pub fn production() -> Keeper {
        Keeper::with(focuskeep::foreground_owner, focuskeep::bring_game_forward, focuskeep::send_escape)
            .with_pid_of(|t| t.verified_pid())
            .with_above(focuskeep::owner_above_us)
            .with_mark(crate::fullscreen::mark_game_fullscreen)
    }
    pub fn with(fg: fn() -> Option<(u32, String)>, bring: fn(u32) -> bool, escape: fn()) -> Keeper {
        Keeper { fg, bring, escape, pid_of: |_| None, above: |_| false, mark: |_| false, limit: focuskeep::RateLimit::new(focuskeep::ACT_GAP) }
    }
    pub fn with_mark(mut self, mark: fn(u32) -> bool) -> Keeper {
        self.mark = mark;
        self
    }
    pub fn with_above(mut self, above: fn(u32) -> bool) -> Keeper {
        self.above = above;
        self
    }
    pub fn with_pid_of(mut self, pid_of: fn(&GameTarget) -> Option<u32>) -> Keeper {
        self.pid_of = pid_of;
        self
    }
}

/// At most this many pictures per run (also the window cap).
const MAX_SHOTS: usize = 64;

/// The line tracker over the Director log (complete lines only).
#[derive(Debug, Default)]
pub struct DisplayWatch {
    consumed: usize,
    open: Option<usize>,
    pid: Option<u32>,
    pub record: DisplayRecord,
    shooter: Option<Shooter>,
    /// Window length in seconds per scene position.
    window_s: Vec<u32>,
    /// When the open window gets its picture (`None`: taken or not wanted).
    shoot_at: Option<Instant>,
    /// Pictures taken: scene, PNG bytes.
    shots: Vec<(u32, Vec<u8>)>,
    keeper: Option<Keeper>,
    rescues: u32,
    launched: bool,
    launch_tries: u32,
    pid_looked: Option<Instant>,
    /// LF2-3: polls on which a failed bring met an administrator window in front.
    elevated: u32,
    /// The game window was marked full screen for the taskbar (after GO).
    marked: bool,
    mark_tries: u32,
}

/// At most this many full-screen mark attempts per run.
const MARK_TRIES: u32 = 3;

/// LF2-3: the `focus_thieves` key that counts polls blocked by an administrator window.
pub const ELEVATED_KEY: &str = focuskeep::FOCUS_BLOCKED_ELEVATED;

fn lost(s: &Sample) -> bool {
    !s.found || !s.foreground
}

impl DisplayWatch {
    pub fn new() -> DisplayWatch {
        DisplayWatch::default()
    }

    /// D3: take one picture per scene, mid-window, with `shooter`.
    pub fn with_shots(mut self, shooter: Shooter, window_s: Vec<u32>) -> DisplayWatch {
        self.shooter = Some(shooter);
        self.window_s = window_s;
        self
    }

    /// Foreground diagnostics plus the focus keeper, from GO on.
    pub fn with_keeper(mut self, keeper: Keeper) -> DisplayWatch {
        self.keeper = Some(keeper);
        self
    }

    /// One focus poll after GO: count who holds the foreground when the game
    /// does not; act only on a Windows shell host (rate limited).
    fn keep(&mut self, target: &GameTarget) {
        let Some(k) = self.keeper.as_mut() else { return };
        let before_go = self.record.at_go.is_none();
        if before_go && !self.launched && self.pid.is_none() && self.pid_looked.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.pid_looked = Some(Instant::now());
            self.pid = (k.pid_of)(target);
        }
        let fg = (k.fg)();
        if before_go {
            // Launch moment: the game window exists but never got the foreground (the terminal that started
            // us kept it). Bring it forward whatever holds it, re-armed on every rate-limited poll until GO
            // arrives or it has been foreground once (a slow load must not end the grab after ~18 s).
            // The window samples stay honest: nothing is recorded as focused by this.
            let Some(pid) = self.pid else { return };
            if fg.as_ref().is_some_and(|(p, _)| *p == pid) {
                self.launched = true;
            } else if !self.launched && k.limit.allow(Instant::now()) {
                self.launch_tries += 1;
                let ok = (k.bring)(pid);
                self.rescues += 1;
                println!("focus: launch grab {} ({})", self.launch_tries, if ok { "game foreground" } else { "not yet" });
                self.launched = ok;
                if !ok {
                    let fg_pid = fg.as_ref().map(|(p, _)| *p);
                    self.check_elevated(fg_pid);
                }
            }
            return;
        }
        // After GO, the first poll that finds the game in front marks its window
        // full screen for the taskbar: a game that got the foreground while it
        // was still loading as a normal window is otherwise never re-checked by
        // the shell, and the taskbar stays over the borderless window.
        if !self.marked && self.mark_tries < MARK_TRIES {
            if let Some(pid) = self.pid.filter(|p| fg.as_ref().is_some_and(|(f, _)| f == p)) {
                self.mark_tries += 1;
                self.marked = (k.mark)(pid);
                if self.marked {
                    println!("focus: game window marked full screen for the taskbar");
                }
            }
        }
        let d = focuskeep::decide(self.pid, fg.as_ref().map(|(p, n)| (*p, n.as_str())), &mut k.limit, Instant::now());
        let (owner, act) = match d {
            focuskeep::Decision::Fine => return,
            focuskeep::Decision::Count(o) => (o, false),
            focuskeep::Decision::Act(o) => (o, true),
        };
        let n = self.record.focus_thieves.entry(owner.key().to_string()).or_insert(0);
        *n += 1;
        if *n == 1 {
            println!("focus: game not foreground, owner class {}", owner.key());
        }
        if act {
            // Key-free first; one targeted Escape only while the shell host is still foreground.
            let pid = self.pid.unwrap_or(0);
            let brought = (k.bring)(pid);
            if !brought && (k.fg)().is_some_and(|(_, n)| focuskeep::classify(&n).escape_ok()) {
                (k.escape)();
            }
            self.rescues += 1;
            println!("focus: keeper acted on {} (rescue {})", owner.key(), self.rescues);
            if !brought {
                let fg_pid = fg.as_ref().map(|(p, _)| *p);
                self.check_elevated(fg_pid);
            }
        }
    }

    /// LF2-3: after a failed bring, an administrator window in front is named
    /// (once in the run output, counted in `display.json` under [`ELEVATED_KEY`]).
    fn check_elevated(&mut self, fg_pid: Option<u32>) {
        let Some(k) = self.keeper.as_ref() else { return };
        let Some(p) = fg_pid.filter(|p| *p != 0) else { return };
        if !(k.above)(p) {
            return;
        }
        self.elevated += 1;
        *self.record.focus_thieves.entry(ELEVATED_KEY.to_string()).or_insert(0) += 1;
        if self.elevated == 1 {
            println!("focus: {}: {}", focuskeep::FOCUS_BLOCKED_ELEVATED, focuskeep::FOCUS_BLOCKED_ELEVATED_MESSAGE);
        }
    }

    /// The verified game pid, once a sample has seen the game window.
    pub fn game_pid(&self) -> Option<u32> {
        self.pid
    }

    /// The pictures taken so far (scene, PNG), leaving none behind.
    pub fn take_shots(&mut self) -> Vec<(u32, Vec<u8>)> {
        std::mem::take(&mut self.shots)
    }

    /// Feed the whole Director log so far (`bytes` only grows); new complete
    /// lines are handled, then an open window's focus is sampled once.
    pub fn update(&mut self, bytes: &[u8], target: &GameTarget, sample: Sampler) {
        let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        if end > self.consumed {
            let text = String::from_utf8_lossy(&bytes[self.consumed..end]).into_owned();
            self.consumed = end;
            for line in text.lines() {
                self.line(line, target, sample);
            }
        }
        self.tick(target, sample);
        self.keep(target);
    }

    fn line(&mut self, line: &str, target: &GameTarget, sample: Sampler) {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            [_, "GO", ..] if self.record.at_go.is_none() => self.record.at_go = Some(sample(target, &mut self.pid)),
            [_, "SCENE", n, "MEASURE_OPEN", ..] => {
                let Ok(scene) = n.parse::<u32>() else { return };
                if self.record.windows.len() >= 64 {
                    return;
                }
                let s = sample(target, &mut self.pid);
                let focus_lost = lost(&s);
                self.record.windows.push(WindowDisplay { scene, at_open: s, focus_lost });
                self.open = Some(self.record.windows.len() - 1);
                let w = self.window_s.get(scene as usize).copied().unwrap_or(0);
                self.shoot_at = (self.shooter.is_some() && w > 0 && self.shots.len() < MAX_SHOTS).then(|| Instant::now() + Duration::from_millis(u64::from(w) * 500));
            }
            [_, "SCENE", n, "MEASURE_CLOSE", ..] if self.open.is_some_and(|i| n.parse::<u32>().is_ok_and(|s| self.record.windows[i].scene == s)) => {
                self.open = None;
                self.shoot_at = None;
            }
            _ => {}
        }
    }

    fn tick(&mut self, target: &GameTarget, sample: Sampler) {
        if let Some(i) = self.open {
            let s = sample(target, &mut self.pid);
            if !self.record.windows[i].focus_lost && lost(&s) {
                self.record.windows[i].focus_lost = true;
            }
            // D3: mid-window, once, and only while the game is visible in the foreground.
            if let (Some(at), Some(shoot)) = (self.shoot_at, self.shooter) {
                if Instant::now() >= at && !lost(&s) {
                    self.shoot_at = None;
                    if let Some(png) = shoot(target, &mut self.pid) {
                        self.shots.push((self.record.windows[i].scene, png));
                    }
                }
            }
        }
    }

    /// The run ended: a window still open counts as it was sampled.
    pub fn finish(mut self) -> DisplayRecord {
        self.record.focus_rescues = (self.rescues > 0).then_some(self.rescues);
        self.record
    }
}

#[cfg(test)]
pub fn fixture_foreground(_: &GameTarget, _: &mut Option<u32>) -> Sample {
    Sample { found: true, mode: "borderless".into(), client_w: 2560, client_h: 1440, foreground: true }
}

#[cfg(test)]
pub fn fixture_no_shot(_: &GameTarget, _: &mut Option<u32>) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static FG: Cell<bool> = const { Cell::new(true) };
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }

    fn target() -> GameTarget {
        GameTarget { root: std::path::PathBuf::from(r"C:\x"), exe_names: vec!["larp.exe".into()], exact_images: Vec::new() }
    }

    fn scripted(_: &GameTarget, pid: &mut Option<u32>) -> Sample {
        CALLS.with(|c| c.set(c.get() + 1));
        *pid = Some(7);
        Sample { found: true, mode: "windowed".into(), client_w: 1920, client_h: 1080, foreground: FG.with(|f| f.get()) }
    }

    fn shooter(_: &GameTarget, _: &mut Option<u32>) -> Option<Vec<u8>> {
        Some(vec![1, 2, 3])
    }

    /// D3: one picture per scene, taken mid-window while the game is in the
    /// foreground; none after the close, none while focus is lost.
    #[test]
    fn one_shot_per_scene_mid_window_and_only_in_foreground() {
        let root = target();
        FG.with(|f| f.set(true));
        // Window of 0 s: never a picture. Scene 1: window 0.0 s mid is immediate through a 0-length wait.
        let mut w = DisplayWatch::new().with_shots(shooter, vec![0, 1, 1, 1]);
        let mut log = String::from("LBDIRECTOR 1\n2 GO\n10 SCENE 0 MEASURE_OPEN\n");
        w.update(log.as_bytes(), &root, scripted);
        log.push_str("20 SCENE 0 MEASURE_CLOSE\n30 SCENE 1 MEASURE_OPEN\n");
        w.update(log.as_bytes(), &root, scripted);
        assert!(w.take_shots().is_empty(), "no picture before mid-window");
        std::thread::sleep(Duration::from_millis(600));
        FG.with(|f| f.set(false));
        w.update(log.as_bytes(), &root, scripted);
        assert!(w.take_shots().is_empty(), "no picture while the game is not in the foreground");
        FG.with(|f| f.set(true));
        w.update(log.as_bytes(), &root, scripted);
        w.update(log.as_bytes(), &root, scripted);
        assert_eq!(w.take_shots(), [(1, vec![1, 2, 3])], "exactly one picture for scene 1");
        // A window that closes before mid-window gets none.
        log.push_str("40 SCENE 1 MEASURE_CLOSE\n50 SCENE 2 MEASURE_OPEN\n60 SCENE 2 MEASURE_CLOSE\n");
        w.update(log.as_bytes(), &root, scripted);
        std::thread::sleep(Duration::from_millis(600));
        w.update(log.as_bytes(), &root, scripted);
        assert!(w.take_shots().is_empty());
        // Without a shooter nothing is ever taken.
        let mut n = DisplayWatch::new();
        n.update("1 SCENE 0 MEASURE_OPEN\n".as_bytes(), &root, scripted);
        assert!(n.take_shots().is_empty());
    }

    #[test]
    fn go_open_close_and_focus_loss() {
        let root = target();
        let mut w = DisplayWatch::new();
        let mut log = String::from("LBDIRECTOR 1\n2 START hook=1\n81022 GO\n81042 SCENE 0 GATE\n");
        w.update(log.as_bytes(), &root, scripted);
        assert_eq!(w.record.at_go.as_ref().unwrap().label(), "1920x1080 windowed");
        log.push_str("90000 SCENE 0 MEASURE_OPEN\n");
        w.update(log.as_bytes(), &root, scripted);
        // Focus lost while scene 0 is open → excluded.
        FG.with(|f| f.set(false));
        w.update(log.as_bytes(), &root, scripted);
        FG.with(|f| f.set(true));
        log.push_str("150000 SCENE 0 MEASURE_CLOSE\n150001 SCENE 1 MEASURE_OPEN\n");
        w.update(log.as_bytes(), &root, scripted);
        // A partial line is not handled yet.
        log.push_str("200000 SCENE 1 MEASURE_CL");
        w.update(log.as_bytes(), &root, scripted);
        log.push_str("OSE\n");
        w.update(log.as_bytes(), &root, scripted);
        // After the close, focus is no longer sampled for scene 1.
        FG.with(|f| f.set(false));
        let before = CALLS.with(|c| c.get());
        w.update(log.as_bytes(), &root, scripted);
        assert_eq!(CALLS.with(|c| c.get()), before, "no sample with no window open");
        let r = w.finish();
        assert_eq!(r.windows.len(), 2);
        assert_eq!(r.focus_lost_scenes(), [0]);
        assert!(!r.to_json().contains("\"x\"") && !r.to_json().contains("title"));
    }

    #[test]
    fn no_window_is_focus_lost() {
        let mut w = DisplayWatch::new();
        w.update(b"1 GO\n2 SCENE 3 MEASURE_OPEN\n", &target(), |_, _| Sample::unknown());
        let r = w.finish();
        assert_eq!(r.focus_lost_scenes(), [3], "fail closed");
        assert!(r.labels().is_empty());
    }

    /// LF2-3: an administrator console holds the foreground and every bring
    /// fails (Windows refuses it): the watch names the advisory code (with its
    /// plain message) and counts it in `display.json`, never a silent result.
    #[test]
    fn elevated_window_in_front_is_named() {
        fn fg_admin_console() -> Option<(u32, String)> {
            Some((24504, "powershell.exe".into()))
        }
        fn never(_: u32) -> bool {
            false
        }
        fn above(pid: u32) -> bool {
            pid == 24504
        }
        fn nokey() {}
        let k = Keeper::with(fg_admin_console, never, nokey).with_pid_of(|_| Some(10)).with_above(above);
        let mut w = DisplayWatch::new().with_keeper(k);
        // Before GO (the launch grab) and after GO (the keeper) both meet it.
        w.update(b"", &target(), scripted);
        assert_eq!(w.record.focus_thieves.get(ELEVATED_KEY), Some(&1), "named at the launch grab");
        std::thread::sleep(focuskeep::ACT_GAP);
        w.update(b"0 GO\n", &target(), scripted);
        let r = w.finish();
        assert!(r.focus_thieves.get(ELEVATED_KEY).is_some_and(|n| *n >= 1), "{:?}", r.focus_thieves);
        assert!(r.to_json().contains("\"FOCUS_BLOCKED_ELEVATED\""));
        assert_eq!(focuskeep::FOCUS_BLOCKED_ELEVATED_MESSAGE, "An administrator window is in front of the game. Minimise it and run again.");
        // The same owner at our own level: no advisory.
        let mut w = DisplayWatch::new().with_keeper(Keeper::with(fg_admin_console, never, nokey).with_pid_of(|_| Some(10)));
        w.update(b"", &target(), scripted);
        assert!(w.record.focus_thieves.is_empty() && w.elevated == 0);
    }

    use std::sync::atomic::{AtomicU32, Ordering};
    static ESC: AtomicU32 = AtomicU32::new(0);
    static BRING: AtomicU32 = AtomicU32::new(0);

    #[test]
    fn keeper_counts_thieves_and_acts_only_after_go_on_shell_hosts() {
        fn fg_start() -> Option<(u32, String)> {
            Some((99, "StartMenuExperienceHost.exe".into()))
        }
        fn bring_fail(_: u32) -> bool {
            BRING.fetch_add(1, Ordering::SeqCst);
            false
        }
        fn esc() {
            ESC.fetch_add(1, Ordering::SeqCst);
        }
        let mut w = DisplayWatch::new().with_keeper(Keeper::with(fg_start, bring_fail, esc));
        w.pid = Some(10);
        w.update(b"", &target(), scripted);
        assert!(w.record.focus_thieves.is_empty(), "before GO nothing is counted");
        assert_eq!(BRING.load(Ordering::SeqCst), 1, "launch grab: one attempt, rate limited");
        assert_eq!(ESC.load(Ordering::SeqCst), 0, "the launch grab never sends a key");
        BRING.store(0, Ordering::SeqCst);
        std::thread::sleep(focuskeep::ACT_GAP);
        w.update(b"0 GO\n", &target(), scripted);
        w.update(b"0 GO\n", &target(), scripted);
        assert_eq!(BRING.load(Ordering::SeqCst), 1, "rate limited");
        assert_eq!(ESC.load(Ordering::SeqCst), 1, "escape only after the key-free attempt failed");
        let r = w.finish();
        assert_eq!(r.focus_thieves.get("StartMenuExperienceHost"), Some(&2));
        assert_eq!(r.focus_rescues, Some(2), "launch grab + one rescue");
    }

    #[test]
    fn launch_grab_continues_while_at_go_is_none_beyond_ten_tries() {
        use std::sync::atomic::AtomicU32;
        static TRIES: AtomicU32 = AtomicU32::new(0);
        fn fg_other() -> Option<(u32, String)> {
            Some((99, "chrome.exe".into()))
        }
        fn bring_fail(_: u32) -> bool {
            TRIES.fetch_add(1, Ordering::SeqCst);
            false
        }
        fn nokey() {}
        let mut k = Keeper::with(fg_other, bring_fail, nokey).with_pid_of(|_| Some(10));
        // No real waiting in the test: every poll may attempt the grab.
        k.limit = focuskeep::RateLimit::new(Duration::ZERO);
        let mut w = DisplayWatch::new().with_keeper(k);
        for _ in 0..16 {
            w.update(b"", &target(), scripted);
        }
        assert_eq!(TRIES.load(Ordering::SeqCst), 16, "the launch grab stays armed beyond the old ten tries while GO has not arrived");
        assert_eq!(w.launch_tries, 16);
        assert!(!w.launched);
        // GO arrives: the launch grab ends and the normal keeper takes over (chrome is not actionable).
        w.update(b"0 GO\n", &target(), scripted);
        assert!(w.record.at_go.is_some());
        w.update(b"0 GO\n", &target(), scripted);
        assert_eq!(TRIES.load(Ordering::SeqCst), 16, "no launch grab after GO");
        assert_eq!(w.record.focus_thieves.get("other"), Some(&2));
    }

    #[test]
    fn launch_grab_takes_any_holder_once_then_only_console_and_shell() {
        fn fg_chrome() -> Option<(u32, String)> {
            Some((99, "chrome.exe".into()))
        }
        fn fg_term() -> Option<(u32, String)> {
            Some((98, "WindowsTerminal.exe".into()))
        }
        fn bring_ok(_: u32) -> bool {
            true
        }
        fn nokey() {}
        // Launch moment: an unrelated app holds the foreground; the game is brought forward once, and not again.
        let mut w = DisplayWatch::new().with_keeper(Keeper::with(fg_chrome, bring_ok, nokey).with_pid_of(|_| Some(10)));
        w.update(b"", &target(), scripted);
        assert_eq!(w.pid, Some(10));
        assert_eq!(w.launch_tries, 1);
        assert!(w.launched);
        w.update(b"", &target(), scripted);
        assert_eq!(w.launch_tries, 1, "done once the grab worked");
        // After GO an unrelated app is counted, never acted on.
        w.update(b"0 GO\n", &target(), scripted);
        std::thread::sleep(focuskeep::ACT_GAP);
        w.update(b"0 GO\n", &target(), scripted);
        assert_eq!(w.rescues, 1);
        assert_eq!(w.record.focus_thieves.get("other"), Some(&2));
        // Our own terminal is re-asserted over during the run.
        w.keeper = Some(Keeper::with(fg_term, bring_ok, nokey));
        w.update(b"0 GO\n", &target(), scripted);
        assert_eq!(w.rescues, 2);
        assert_eq!(w.record.focus_thieves.get("console"), Some(&1));
    }

    /// Live A/B 2026-12-18: the game took the foreground during its load (the
    /// launch grab ended after 4 tries, not at GO) and the taskbar stayed drawn
    /// over the borderless window for the whole run. After GO the keeper marks
    /// the game's window full screen for the taskbar once, on the first poll
    /// that finds the game in front: never before GO, never for another
    /// window, retried (bounded) only when the shell refused.
    #[test]
    fn after_go_the_game_window_is_marked_full_screen_once() {
        static MARKS: AtomicU32 = AtomicU32::new(0);
        static REFUSED: AtomicU32 = AtomicU32::new(0);
        thread_local! {
            static GAME_FG: Cell<bool> = const { Cell::new(true) };
        }
        fn fg() -> Option<(u32, String)> {
            Some(if GAME_FG.with(|g| g.get()) { (7, "larp.exe".into()) } else { (99, "chrome.exe".into()) })
        }
        fn bring_ok(_: u32) -> bool {
            true
        }
        fn mark(pid: u32) -> bool {
            assert_eq!(pid, 7, "only the game's window");
            MARKS.fetch_add(1, Ordering::SeqCst);
            true
        }
        fn refuse(_: u32) -> bool {
            REFUSED.fetch_add(1, Ordering::SeqCst);
            false
        }
        fn nokey() {}
        // The game is in front already during the load (the new run's case).
        GAME_FG.with(|g| g.set(true));
        let mut w = DisplayWatch::new().with_keeper(Keeper::with(fg, bring_ok, nokey).with_pid_of(|_| Some(7)).with_mark(mark));
        for _ in 0..3 {
            w.update(b"", &target(), scripted);
        }
        assert!(w.launched && w.launch_tries == 0, "foreground during the load: no grab needed");
        assert_eq!(MARKS.load(Ordering::SeqCst), 0, "never before GO");
        // GO while another app holds the foreground: not yet.
        GAME_FG.with(|g| g.set(false));
        w.update(b"0 GO
", &target(), scripted);
        assert_eq!(MARKS.load(Ordering::SeqCst), 0, "not while another window is in front");
        GAME_FG.with(|g| g.set(true));
        for _ in 0..5 {
            w.update(b"0 GO
", &target(), scripted);
        }
        assert_eq!(MARKS.load(Ordering::SeqCst), 1, "marked once, on the first poll with the game in front");
        assert!(w.marked);
        // The shell refuses: bounded retries, then it stops asking.
        let mut w = DisplayWatch::new().with_keeper(Keeper::with(fg, bring_ok, nokey).with_pid_of(|_| Some(7)).with_mark(refuse));
        for _ in 0..10 {
            w.update(b"0 GO
", &target(), scripted);
        }
        assert_eq!(REFUSED.load(Ordering::SeqCst), MARK_TRIES);
        // A keeper without the seam (tests, attach) never marks.
        assert!(!(Keeper::with(fg, bring_ok, nokey).mark)(7));
    }

    /// The production mark on a pid with no window (this test process has
    /// none) is refused without touching the shell, and pid 0 never asks.
    #[test]
    fn the_production_mark_needs_the_game_window() {
        assert!(!crate::fullscreen::mark_game_fullscreen(0));
        assert!(!crate::fullscreen::mark_game_fullscreen(std::process::id()));
    }

    thread_local! {
        static SEEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn note(t: &GameTarget, what: &str) {
        SEEN.with(|v| v.borrow_mut().push(format!("{what}:{}|{}|{}", t.root.display(), t.exe_names.join(","), t.exact_images.len())));
    }

    fn target_sampler(t: &GameTarget, _: &mut Option<u32>) -> Sample {
        note(t, "sample");
        Sample { found: true, mode: "borderless".into(), client_w: 1280, client_h: 720, foreground: true }
    }

    fn target_shooter(t: &GameTarget, _: &mut Option<u32>) -> Option<Vec<u8>> {
        note(t, "shot");
        Some(vec![7, 8])
    }

    fn target_pid(t: &GameTarget) -> Option<u32> {
        note(t, "pid");
        Some(11)
    }

    fn fg_other() -> Option<(u32, String)> {
        Some((99, "other.exe".into()))
    }

    fn bring_ok(_: u32) -> bool {
        true
    }

    fn nokey() {}

    /// S2b: the sampler, shooter and keeper pid lookup all get the same runner
    /// target descriptor (root, exe names, exact title image) instead of the
    /// test copy's root; production entry points fail closed on a missing target.
    #[test]
    fn target_descriptor_reaches_sampler_shooter_and_keeper() {
        let t = GameTarget { root: std::path::PathBuf::from(r"C:\r\VODKA"), exe_names: vec!["vodka.exe".into()], exact_images: vec![std::path::PathBuf::from(r"C:\g\Game\game_scarlett_master.exe")] };
        let mut w = DisplayWatch::new().with_shots(target_shooter, vec![1]).with_keeper(Keeper::with(fg_other, bring_ok, nokey).with_pid_of(target_pid));
        w.update(b"", &t, target_sampler);
        assert_eq!(w.pid, Some(11), "the keeper's pid lookup gets the target and sets the pid");
        let mut log = String::from("1 GO\n2 SCENE 0 MEASURE_OPEN\n");
        w.update(log.as_bytes(), &t, target_sampler);
        std::thread::sleep(Duration::from_millis(600));
        log.push_str("");
        w.update(log.as_bytes(), &t, target_sampler);
        assert_eq!(w.take_shots(), [(0, vec![7, 8])], "the shooter gets the target and takes the picture");
        let want = r"sample:C:\r\VODKA|vodka.exe|1";
        let shot = r"shot:C:\r\VODKA|vodka.exe|1";
        let pid = r"pid:C:\r\VODKA|vodka.exe|1";
        SEEN.with(|v| {
            let v = v.borrow();
            assert!(v.iter().any(|x| x == want), "{v:?}");
            assert!(v.iter().any(|x| x == shot), "{v:?}");
            assert!(v.iter().any(|x| x == pid), "{v:?}");
            assert!(v.iter().all(|x| !x.contains("larp.exe")), "no test-copy descriptor: {v:?}");
        });
        // Production entry points take the same descriptor and fail closed when
        // no matching process exists.
        let missing = GameTarget { root: std::path::PathBuf::from(r"C:\Deferred\NoSuchRuntime"), exe_names: vec!["no-such-game-x.exe".into()], exact_images: Vec::new() };
        let mut pid = None;
        assert!(!sample_game_window(&missing, &mut pid).found);
        assert!(pid.is_none());
        assert!(shoot_game_window(&missing, &mut pid).is_none());
    }
}
