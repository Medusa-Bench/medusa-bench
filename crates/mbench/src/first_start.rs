// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench setup first-start`: the first start of the configured benchmark
//! copy, without a human step.
//!
//! The copy is launched once through the existing hardened launch tool
//! (`tools\run-test.ps1 -FirstStart`): the plain arm (no ViceHook, no
//! Director staged, `LARP_NO_MODS=1`), the same environment block, input
//! script, main-install / play-install refusals, process and kill filters.
//! The tool ends the game through its own kill path once the copy's saves
//! folder and `settings.ini` exist (or after the bound). This module only:
//!
//! * refuses unless the target is the configured, marked benchmark copy that
//!   has not been started yet ([`saveguard::check_first_start_target`]: the
//!   saves guard's own main-install, play-install, pinned-root, reparse and
//!   final-path checks), or when a game runs, or when the saves lock is held
//!   (one run or recovery at a time);
//! * spawns the tool through the one tool builder and spawner
//!   (`paths::tool_cmd`, `spawn::run_tool`: kill-on-close job);
//! * prints plain progress lines (no path) while it waits;
//! * after the tool returns, waits for the game to be gone and reports.
//!
//! The caller runs the same clean-up as `mbench recover` afterwards.
//! There is no user-supplied exe, argument, folder or environment switch.
//!
//! S-GENERIC order (make-copy -> record -> accept -> first start -> run): a
//! copy whose engine is not `larp.exe` is started only when the arm gate says
//! its record is accepted and unchanged (the decision a generic `pack run`
//! uses). It then runs under the full real-data watch (`RealWatch`: marker,
//! fingerprints before launch and after exit, one-way saves copy, blocked
//! file on any difference), with the compiled generic block of the record.
//! The copy proof is the copy's own saves folder and settings, made by the
//! engine. When the first start changed recorded files the answer says so
//! (COPY_RECORD_CHANGED) and names the next step.
//!
//! g10: the first start is done only when the launch tool closed the game
//! itself (its summary says `first start done`: the game was alive when the
//! tool decided to close it) and the exit was not a crash code. A game that
//! closed by itself is refused (GAME_CRASHED_BEFORE_START when its crash log
//! shows a graphics-driver crash, otherwise FIRST_START_GAME_CLOSED); only the
//! generic watch's unchanged-roots check can block the copy then. When the
//! game had already made its saves and settings, an "unconfirmed" note (in
//! the runs folder, naming the copy) lets the next first start run once again
//! (`-FirstStartAgain`) instead of reporting it done.
//!
//! sgv2c F2: a generic first start (launch facts inferred) keeps the game
//! running after its saves and settings exist until the copy's cache folder
//! has not grown for 45 s (the game build's one-time shader preparation; the
//! launch tool decides and closes the game as before). Still growing at the
//! limit: the game is closed, the first start is not done, the "unconfirmed"
//! note is written and the answer is FIRST_START_STILL_PREPARING. While it
//! waits a progress line names the number of files in the cache folder
//! ([`cache_files`]: read-only, never follows a link, bounded). Without
//! `--max-minutes` the limit is [`GENERIC_DEFAULT_MINUTES`] for a generic copy
//! and [`DEFAULT_MINUTES`] for larp.exe (unchanged).

use mbench_sweep::{codes, paths, saveguard, spawn};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The largest bound accepted (the verb's default is 30 minutes: a first start
/// may prepare shaders for a long time).
pub const MAX_MINUTES: u32 = 120;
/// S-GENERIC with first start: the copy's game program is not `larp.exe`.
pub const GENERIC_FIRST_START: &str = "GENERIC_FIRST_START";
/// The plain sentence of [`GENERIC_FIRST_START`].
pub const GENERIC_FIRST_START_TEXT: &str = "This copy's game program is not larp.exe and its launch settings could not be inferred from its record, so nothing was started.";
/// The plain sentence when a generic copy is not recorded and accepted yet.
pub const GENERIC_RECORD_FIRST_TEXT: &str = "This runtime's launch settings are inferred, so it is recorded and accepted before its first start. Next: mbench setup record-copy, then mbench setup record-copy --accept with the characters it shows. Nothing was started.";
/// The plain sentence when the record reads CHANGED (before or after a first start).
pub const GENERIC_RECORD_AGAIN_TEXT: &str = "Files the runtime record covers were changed, so nothing runs on this copy. Next: record again and accept (mbench setup record-copy, then mbench setup record-copy --accept with the characters it shows).";
/// g10: the game closed by itself during the first start (no graphics-driver crash shown).
pub const FIRST_START_GAME_CLOSED: &str = "FIRST_START_GAME_CLOSED";
/// The tail of every "closed by itself" refusal: the next step.
/// W1: the next step is the first start again, directly (Recover has nothing to do for it).
pub const AGAIN_TEXT: &str = "The first start is not done and the copy is not blocked: run the first start again directly (mbench setup first-start); Recover is not needed.";
/// g10: the note in the runs folder that the copy's first start made its files but was not confirmed.
pub const UNCONFIRMED_NAME: &str = mbench_detect::config::FIRST_START_UNCONFIRMED_NAME;
/// The first start's default wait (larp.exe copies; unchanged).
pub const DEFAULT_MINUTES: u32 = 30;
/// sgv2c F2: the default wait of a generic copy (its shader preparation may take long).
pub const GENERIC_DEFAULT_MINUTES: u32 = 45;
/// sgv2c F2: the limit was reached while the game build still prepared its shaders.
pub const FIRST_START_STILL_PREPARING: &str = "FIRST_START_STILL_PREPARING";
/// The plain sentence of [`FIRST_START_STILL_PREPARING`].
pub const STILL_PREPARING_TEXT: &str = "The game build was still preparing its shaders. Run the first start again; it continues where it stopped.";
/// sgv2c F2: the bounds of one count of the cache folder.
const CACHE_COUNT_MAX: usize = 2_000_000;
const CACHE_COUNT_SECONDS: u64 = 5;
/// Extra wall time for the tool beyond the bound (its preflight and kill path).
const TOOL_MARGIN: Duration = Duration::from_secs(10 * 60);

/// Everything the first start reads; production from the setup file, tests over temp trees.
pub struct Inputs {
    pub root: PathBuf,
    pub layout: saveguard::Layout,
    pub app_root: PathBuf,
    pub tool_script: PathBuf,
    pub runs_root: PathBuf,
    pub play_install: Option<PathBuf>,
    /// The bound in minutes, passed to the tool as `-MaxWaitWorldMinutes`.
    pub minutes: u32,
    /// One minute (tests shorten it for the tool's wall limit).
    pub minute: Duration,
    pub poll: Duration,
    /// How often a waiting line is printed.
    pub report_every: Duration,
    /// sgv2c F2: how often the shader-preparation line is printed (production 15 s).
    pub prep_every: Duration,
    /// sgv2c F2: the wait of a generic copy when no `--max-minutes` was given (production
    /// `Some(GENERIC_DEFAULT_MINUTES)`; `None` keeps `minutes`).
    pub generic_minutes: Option<u32>,
    /// `true` = a game runs in the copy, or that cannot be ruled out.
    pub game_running: fn(&Path) -> bool,
    /// The console display state (production: `screen::console_display`; tests: a fixed state).
    pub screen: fn() -> mbench_sweep::screen::DisplayPower,
    /// 0.1.5: a Windows Remote Desktop session (production: `screen::remote_session`; tests: fixed).
    pub remote: fn() -> bool,
    /// Tests: `Some(elevated)`; production asks the process token.
    pub elevated: Option<bool>,
    /// The host folders (record store, watched roots) and temp folder of the arm gate.
    pub env: mbench_vicehook::state::VhEnv,
    /// Test seam: the arm gate's pins (production: the compiled-in pins).
    #[cfg(test)]
    pub seam: Option<crate::director_run::RunSeam>,
}

/// A plain refusal or failure: code and one sentence without paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub text: String,
}

fn fail(code: &'static str, text: &str) -> Fail {
    Fail { code, text: text.to_string() }
}

/// What the first start did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The copy already holds its saves and settings; nothing was started.
    AlreadyDone,
    /// The game was started and ended; the files exist now.
    Done { seconds: u64 },
    /// S-GENERIC: as `Done`, but the record now reads CHANGED (the engine wrote
    /// into recorded files): record again and accept before anything runs.
    DoneRecordChanged { seconds: u64 },
    /// S-GENERIC: as `Done` on an accepted record that is still unchanged: the copy can run.
    DoneGeneric { seconds: u64 },
}

/// The result plus whether the launch tool was spawned (the caller then runs the clean-up).
pub struct Report {
    pub result: Result<Outcome, Fail>,
    pub launched: bool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn minutes_text(m: u32) -> String {
    if m == 1 { "1 minute".into() } else { format!("{m} minutes") }
}

/// The production game check: a game process of the copy (an unreadable image
/// or a failed process snapshot counts: fail closed).
pub fn game_in_copy(root: &Path) -> bool {
    spawn::game_pids(root, &spawn::game_exe_names()).is_none_or(|v| !v.is_empty())
}

/// The first start. `line` receives the progress lines (plain, no path).
pub fn run(i: &Inputs, line: &mut dyn FnMut(&str)) -> Report {
    let mut launched = false;
    let result = run_inner(i, line, &mut launched);
    Report { result, launched }
}

fn run_inner(i: &Inputs, line: &mut dyn FnMut(&str), launched: &mut bool) -> Result<Outcome, Fail> {
    if i.minutes == 0 || i.minutes > MAX_MINUTES {
        return Err(fail("FIRST_START_ARGS", "The wait must be 1 to 120 minutes."));
    }
    let elevated = match i.elevated {
        Some(e) => e,
        None => spawn::elevation_check(&spawn::ProcessToken).is_err(),
    };
    if elevated {
        return Err(fail("ELEVATED", "mbench is running as administrator. Start it normally, then try again."));
    }
    let root = &i.root;
    if !mbench_detect::fsread::is_plain_dir(root) || mbench_detect::config::read_marker(root).is_none() || mbench_vicehook::state::check_package(root).is_err() {
        return Err(fail("COPY_MARKER_MISSING", "This folder is not a benchmark copy made by mbench. Make the copy (or adopt it) first."));
    }
    // S-GENERIC: a copy whose engine is not larp.exe takes the generic path (the
    // same rule as the record: `bin\larp.exe` present = the larp.exe rules).
    // g10: an earlier first start made the files but was not confirmed: start once again.
    let again = saveguard::copy_started(root) && unconfirmed(&i.layout.runs_dir, root);
    let generic = if mbench_setup::record::engine_is_larp_exe(root) { None } else { Some(generic_gate(i, root, again)?) };
    if generic.is_none() {
        if saveguard::copy_started(root) && !again {
            return Ok(Outcome::AlreadyDone);
        }
        // The tool is given the larpcity block, which starts exactly the copy's own
        // bin\larp.exe; anything else named larp.exe is refused before the lock.
        let larpcity_exe = mbench_runtime::compat::launcher_profiles().iter().find(|p| p.id == "larpcity").and_then(mbench_runtime::compat::effective_launch_block).map(|b| b.exe);
        if !larpcity_exe.is_some_and(|e| mbench_detect::fsread::is_plain_file(&root.join(e))) {
            return Err(fail(GENERIC_FIRST_START, GENERIC_FIRST_START_TEXT));
        }
    }
    let generic = match generic {
        Some(GenericGate::AlreadyDone) => return Ok(Outcome::AlreadyDone),
        Some(GenericGate::Ready { exe, block, stem }) => Some((exe, block, stem)),
        None => None,
    };
    let mut names = spawn::game_exe_names().into_iter().map(str::to_string).collect::<Vec<_>>();
    if let Some((exe, _, _)) = &generic {
        names.push(exe.clone());
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // sgv2c F2: a generic copy without `--max-minutes` waits GENERIC_DEFAULT_MINUTES.
    let minutes = match (&generic, i.generic_minutes) {
        (Some(_), Some(m)) => m,
        _ => i.minutes,
    };
    // The runs folder: created after the same path checks a pack run makes.
    if std::fs::symlink_metadata(&i.layout.runs_dir).is_err() {
        saveguard::runs_dir_creatable(&i.layout, root).map_err(|e| Fail { code: e.code, text: "The results folder is not usable. Run the setup again, then try again.".into() })?;
        mbench_setup::ensure_runs_dir(&i.layout.runs_dir).map_err(|_| fail(codes::SAVES_TARGET_REFUSED, "The results folder could not be created. Run the setup again, then try again."))?;
    }
    let target = if again { saveguard::check_first_start_again_target(&i.layout, root) } else { saveguard::check_first_start_target(&i.layout, root) };
    match target {
        Ok(()) => {}
        Err(e) if e.code == codes::FIRST_START_DONE => return Ok(Outcome::AlreadyDone),
        Err(e) if e.code == codes::SAVES_MAIN_REFUSED => return Err(fail(codes::SAVES_MAIN_REFUSED, "The benchmark copy is your own game install or inside it. Make a separate benchmark copy in the setup steps.")),
        Err(e) => return Err(Fail { code: e.code, text: "This is not the configured benchmark copy, or a folder on its path is a link. Make or adopt the benchmark copy in the setup steps.".into() }),
    }
    if (i.game_running)(root) || (generic.is_some() && spawn::game_pids(root, &names).is_none_or(|v| !v.is_empty())) {
        return Err(fail("GAME_RUNNING", "A game is running. Close it, then try again."));
    }
    // 0.1.5: a Remote Desktop session first, with its own sentence (as the pack run does):
    // under RDP the console screen also reads off, which said "The screen is off".
    if (i.remote)() {
        return Err(fail(crate::director_run::codes::REMOTE_DESKTOP, crate::director_run::REMOTE_DESKTOP_MESSAGE));
    }
    // A screen that is off shows no frames: refused before the lock and the launch,
    // with the pack run's sentence (an unreadable state goes on).
    if (i.screen)().is_off() {
        return Err(fail(crate::director_run::codes::DISPLAY_OFF, crate::director_run::DISPLAY_OFF_MESSAGE));
    }
    // One run or recovery at a time (the saves lock of pack runs and recovery).
    let _lock = spawn::acquire(&i.layout.lock_name).map_err(|_| fail(codes::SAVES_BUSY, "Another mbench run or recovery is busy. Wait for it to finish, then try again."))?;
    crate::director_run::ensure_input_script(&i.runs_root).map_err(|_| fail("FIRST_START_FAILED", "The game's input script could not be prepared. Check free space, then try again."))?;
    let tool = paths::tool_cmd(&i.app_root, &i.tool_script).map_err(|_| fail(codes::TOOL_FAILED, "The launch tool is missing or was changed. Reinstall the app, then try again."))?;
    let name = format!("first-start-{}", now_ms());
    let mut targs: Vec<String> = vec!["-Name".into(), name.clone(), "-FirstStart".into(), "-MaxWaitWorldMinutes".into(), minutes.to_string()];
    if again {
        targs.push("-FirstStartAgain".into());
    }
    let profiles = mbench_runtime::compat::launcher_profiles();
    // S-GENERIC: the compiled generic block of the accepted record (the tool checks it is
    // exactly that block for the recorded exe); otherwise the larpcity block.
    let block = match &generic {
        Some((_, b, _)) => Some(b.clone()),
        None => profiles.iter().find(|p| p.id == "larpcity").and_then(mbench_runtime::compat::launch_profile_json),
    };
    if let Some(j) = block {
        targs.push("-LaunchProfileJson".into());
        targs.push(j);
    }
    // S-GENERIC: the real-data watch, opened under the lock, before the launch (marker,
    // fingerprints, one-way saves copy); any failure refuses before the tool starts.
    let mut watch = match &generic {
        Some((exe, b, stem)) => Some(crate::director_run::RealWatch::open(&i.env.host, &i.layout, root, exe, stem, b, false).map_err(|e| watch_fail(e, &i.env.host))?),
        None => None,
    };
    if let Some(p) = &i.play_install {
        targs.push("-PlayInstall".into());
        targs.push(p.to_string_lossy().into_owned());
    }
    let wall = i.minute * minutes + TOOL_MARGIN.min(i.minute * 10);
    if again {
        line("first start: the earlier first start was not confirmed (the game closed by itself); starting the benchmark copy once again");
    }
    line(&format!("first start: starting the benchmark copy (at most {}; the game may prepare shaders first)", minutes_text(minutes)));
    *launched = true;
    let started = Instant::now();
    let tool_started = std::time::SystemTime::now();
    let mut seen_game = false;
    let exit = std::thread::scope(|sc| {
        let h = sc.spawn(|| spawn::run_tool(&tool, &targs, wall));
        let mut last = Instant::now();
        // Once again: the files exist already; the tool closes the game after its settle time.
        let mut found = again;
        while !h.is_finished() {
            std::thread::sleep(i.poll);
            let alive = spawn::live_game_count(root, &names) > 0;
            seen_game |= alive;
            if !found && saveguard::copy_started(root) {
                found = true;
                if generic.is_some() {
                    line("first start: saves and settings found; the game is closed once its shader preparation is finished");
                } else {
                    line("first start: saves and settings found; the game is being closed");
                }
                last = Instant::now();
            } else if generic.is_some() && found {
                // sgv2c F2: the launch tool keeps the game running until the cache folder is quiet.
                if last.elapsed() >= i.prep_every {
                    last = Instant::now();
                    line(&format!("first start: preparing shaders: {} files so far (this happens once and can take 10 to 30 minutes)", cache_files(&root.join("cache"))));
                }
            } else if last.elapsed() >= i.report_every {
                last = Instant::now();
                let s = started.elapsed().as_secs();
                let what = if again && alive {
                    "the game is running; it is closed after a short while"
                } else if found {
                    "closing the game"
                } else if alive {
                    "the game is running; waiting for it to create its saves and settings"
                } else if seen_game {
                    "the game is not running"
                } else {
                    "waiting for the game to start"
                };
                line(&format!("first start: {what} ({s} s of at most {})", minutes_text(minutes)));
            }
        }
        h.join()
    });
    let exit = match exit {
        Ok(Ok(e)) => e,
        _ => return Err(fail(codes::TOOL_FAILED, "The launch tool could not be run. Press Recover, then try again.")),
    };
    let left = wait_no_game(root, &names, i.poll * 30);
    let secs = started.elapsed().as_secs();
    if left > 0 {
        // A generic watch is dropped here: unchanged roots clear the marker,
        // otherwise it stays and every next run refuses until Recover.
        return Err(fail("FIRST_START_FAILED", "The game did not close after the first start. Close it, press Recover, then try again."));
    }
    let made = saveguard::copy_started(root);
    // Defect A (g9): the tool's own exit code says it stopped before the game process was ever
    // created; mbench saw no game and no saves were made (fail closed on any of them). The watch
    // is closed after the unchanged-roots check; escaped data still blocks, nothing else does.
    if crate::director_run::refused_before_launch(&exit) && !seen_game && (!made || again) {
        let (code, sentence) = crate::director_run::pre_launch_refusal(i.env.host.local_appdata.as_deref(), tool_started, &i.env.host);
        if let Some(w) = watch.as_mut() {
            let codes = w.finish_not_launched();
            let blocked = codes.first().is_some_and(|reason| crate::director_run::write_blocked(root, i.env.host.local_appdata.as_deref(), reason, &now_ms().to_string(), w.run_id()));
            let mut notes = Vec::new();
            w.settle(&codes, blocked, &mut notes);
            for n in &notes {
                line(n);
            }
            if let Some(&reason) = codes.first() {
                return Err(fail(reason, "Your own game data folders changed while the launch tool ran, so the copy is blocked (see the saves copy line above). Next: check your saves, then record again and accept (mbench setup record-copy)."));
            }
        }
        return Err(Fail { code, text: format!("{sentence} The launch tool refused before it started the game; nothing was started and the copy is not blocked.") });
    }
    // g10: how the game ended, from the tool's own summary (fail closed: no summary is not "closed").
    let end = tool_end(&i.runs_root, &name);
    if let Some(w) = watch.as_mut() {
        // A game that closed by itself: only the unchanged-roots check blocks (a crash is no sign
        // that data went elsewhere; the next first start asks for the copy proof again).
        let codes = if matches!(end, End::SelfClosed(_)) { w.finish_not_launched() } else { w.finish_first_start(made) };
        let blocked = codes.first().is_some_and(|reason| crate::director_run::write_blocked(root, i.env.host.local_appdata.as_deref(), reason, &now_ms().to_string(), w.run_id()));
        let mut notes = Vec::new();
        w.settle(&codes, blocked, &mut notes);
        for n in &notes {
            line(n);
        }
        if let Some(&reason) = codes.first() {
            let text = if reason == mbench_sweep::realwatch::GENERIC_DATA_ESCAPED {
                "Your own game data folders changed while this runtime ran, so the copy is blocked (see the saves copy line above). Next: check your saves, then record again and accept (mbench setup record-copy)."
            } else {
                "The game did not create its saves and settings inside the benchmark copy, so the copy is blocked. Next: record again and accept (mbench setup record-copy), then start it once again."
            };
            return Err(fail(reason, text));
        }
    }
    if let End::SelfClosed(exit_code) = end {
        if made && !set_unconfirmed(&i.layout.runs_dir, root) {
            line("first start: the note that this first start is not confirmed could not be written");
        }
        line(&format!("first start: the game closed by itself after {secs} s"));
        return Err(self_closed_fail(root, tool_started, exit_code, generic.as_ref().map_or(mbench_runtime::compat::GENERIC_STEM, |g| g.2.as_str())));
    }
    if end == End::StillPreparing {
        // sgv2c F2: the limit was reached while the cache still grew: not done; the next first
        // start runs once again (-FirstStartAgain) and the build continues its preparation.
        if made && !set_unconfirmed(&i.layout.runs_dir, root) {
            line("first start: the note that this first start is not confirmed could not be written");
        }
        line(&format!("first start: the game was closed after {secs} s while it still prepared its shaders"));
        return Err(fail(FIRST_START_STILL_PREPARING, STILL_PREPARING_TEXT));
    }
    if made && end != End::Closed {
        if !set_unconfirmed(&i.layout.runs_dir, root) {
            line("first start: the note that this first start is not confirmed could not be written");
        }
        return Err(fail("FIRST_START_FAILED", "The launch tool did not confirm that it closed the game, so the first start is not done. Press Recover, then start the benchmark copy once again (mbench setup first-start)."));
    }
    if made {
        if !clear_unconfirmed(&i.layout.runs_dir) {
            line("first start: the old note that a first start was not confirmed could not be removed");
        }
        line(&format!("first start: the game was closed after {secs} s"));
        // S-GENERIC (c): the record is read again; CHANGED stops here with the next step.
        if generic.is_some() && gate_report(i, root).arm_gate.record_codes.contains(&"COPY_RECORD_CHANGED") {
            line("first start: the runtime record now reads CHANGED (the game wrote into recorded files)");
            return Ok(Outcome::DoneRecordChanged { seconds: secs });
        }
        return Ok(if generic.is_some() { Outcome::DoneGeneric { seconds: secs } } else { Outcome::Done { seconds: secs } });
    }
    if exit.timed_out {
        return Err(fail("FIRST_START_TIMEOUT", "The first start did not finish in time. Press Start the benchmark copy once again; a first start can take long while the game prepares shaders."));
    }
    match exit.code {
        Some(0) => Err(fail("FIRST_START_INCOMPLETE", "The game ended before it created its saves and settings. Press Start the benchmark copy once again.")),
        _ => Err(fail("FIRST_START_FAILED", "The launch tool stopped before the game created its saves and settings. Press Recover, then try again.")),
    }
}

/// What the generic gate decided.
enum GenericGate {
    AlreadyDone,
    Ready { exe: String, block: String, stem: String },
}

/// The arm gate a generic `pack run` uses (arm `director`, path B).
fn gate_report(i: &Inputs, root: &Path) -> mbench_vicehook::state::Report {
    use mbench_vicehook::state::{self, Arm};
    #[cfg(test)]
    if let Some(s) = &i.seam {
        return state::state_with_gate(root, &i.env, &mbench_vicehook::pin::Pin::VICEHOOK, None, Arm::Director, &s.pins, &s.digest);
    }
    state::state_with_embedded_gate(root, &i.env, &mbench_vicehook::pin::Pin::VICEHOOK, None, Arm::Director)
}

/// S-GENERIC order: an unfinished generic run or first start refuses first
/// (GENERIC_RUN_UNFINISHED until Recover); a started copy is done; otherwise
/// the record must be accepted and unchanged (every refusal of the arm gate
/// applies, GENERIC_BLOCKED included) and its launch settings inferred.
fn generic_gate(i: &Inputs, root: &Path, again: bool) -> Result<GenericGate, Fail> {
    use mbench_sweep::realwatch as rw;
    let ctx = mbench_vicehook::record::context(root, i.env.host.local_appdata.as_deref()).map_err(|_| fail("COPY_NOT_CONFIGURED", "This folder is not your configured benchmark copy. Make the copy (or adopt it) first."))?;
    if !matches!(rw::read_running(&ctx.records_dir), rw::MarkerRead::Absent) {
        return Err(fail(rw::GENERIC_RUN_UNFINISHED, rw::RUN_UNFINISHED_TEXT));
    }
    if saveguard::copy_started(root) && !again {
        return Ok(GenericGate::AlreadyDone);
    }
    let r = gate_report(i, root);
    if r.arm_gate.result != mbench_vicehook::state::GateResult::Proceed {
        return Err(match r.arm_gate.record_codes.first().and_then(|c| crate::director_run::record_refusal_code(c)) {
            Some(c @ ("COPY_RECORD_MISSING" | "COPY_CONSENT_MISSING")) => fail(c, GENERIC_RECORD_FIRST_TEXT),
            Some(c @ "COPY_RECORD_CHANGED") => fail(c, GENERIC_RECORD_AGAIN_TEXT),
            Some(c @ "OPTI_PRESET_PENDING") => fail(c, "A setting from an earlier run is still in the benchmark copy's OptiScaler.ini. Next: press Recover. Nothing was started."),
            Some(c @ "GENERIC_BLOCKED") => fail(c, "This copy is blocked after an earlier run or first start on it. Next: record again and accept (mbench setup record-copy shows the reason first). Nothing was started."),
            Some(c) => Fail { code: c, text: format!("The benchmark copy failed its check ({c}). Nothing was started.") },
            None => fail("ARM_GATE_REFUSED", "The benchmark copy failed its safety check. Nothing was started."),
        });
    }
    if r.arm_gate.launch_facts != Some("inferred") {
        return Err(fail(GENERIC_FIRST_START, GENERIC_FIRST_START_TEXT));
    }
    match (r.arm_gate.engine_exe, r.arm_gate.generic_block_json, r.arm_gate.engine_stem) {
        (Some(exe), Some(block), Some(stem)) if mbench_runtime::compat::generic_exe_name_ok(&exe) && crate::director_run::family_matches(&stem, &exe) => Ok(GenericGate::Ready { exe, block, stem }),
        _ => Err(fail("GENERIC_BLOCK_INVALID", "The inferred launch settings are not usable. Record the copy again, then try again.")),
    }
}

/// A refusal of the real-data watch as a plain sentence (no path).
fn watch_fail(e: crate::director_run::RunErr, host: &mbench_detect::scan::HostEnv) -> Fail {
    use mbench_sweep::realwatch as rw;
    let text = match e.code {
        rw::GENERIC_RUN_UNFINISHED => rw::RUN_UNFINISHED_TEXT.to_string(),
        rw::GENERIC_WATCH_UNREADABLE => rw::WATCH_UNREADABLE_TEXT.to_string(),
        rw::GENERIC_WATCH_TOO_DEEP => rw::WATCH_TOO_DEEP_TEXT.to_string(),
        rw::GENERIC_ROOT_NOT_GAME => rw::ROOT_NOT_GAME_TEXT.to_string(),
        c => {
            let d = rw::shown_text(&e.detail, host);
            if d.is_empty() { format!("The watch on your game data could not start ({c}). Nothing was started.") } else { format!("The watch on your game data could not start ({c}): {d}. Nothing was started.") }
        }
    };
    Fail { code: e.code, text }
}

/// g10: how the game of a first start ended, from the launch tool's `summary.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The tool decided to close the game while it was alive (`first start done`) and the exit
    /// was not a crash code.
    Closed,
    /// The game closed by itself (the tool saw it exit, or it exited with a crash code).
    SelfClosed(Option<i64>),
    /// sgv2c F2: the tool closed the game at the limit while its cache folder still grew
    /// (`first start still preparing`, no crash code).
    StillPreparing,
    /// Anything else: no readable summary, a time-out, a device removal.
    Other,
}

/// A crash exit code: an NTSTATUS error or warning (negative as a 32-bit value).
fn crash_code(c: i64) -> bool {
    !(0..0x8000_0000).contains(&c)
}

/// [`End`] from the summary's bytes (`stop_reason`, `exit_code`).
fn end_of(b: &[u8]) -> End {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(b.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(b)) else { return End::Other };
    let Some(reason) = v.get("stop_reason").and_then(serde_json::Value::as_str) else { return End::Other };
    let exit = v.get("exit_code").and_then(serde_json::Value::as_i64);
    let crashed = exit.is_some_and(crash_code);
    match reason {
        "first start done" if !crashed => End::Closed,
        "first start still preparing" if !crashed => End::StillPreparing,
        "first start done" | "first start not done in time" | "first start still preparing" if crashed => End::SelfClosed(exit),
        r if r.starts_with("exited code ") => End::SelfClosed(exit),
        _ => End::Other,
    }
}

/// [`End`] of the tool run `name` (`<runs root>\<date>\<name>\summary.json`, read capped).
fn tool_end(runs_root: &Path, name: &str) -> End {
    let Ok(rd) = std::fs::read_dir(runs_root) else { return End::Other };
    for e in rd.flatten() {
        let f = e.path().join(name).join("summary.json");
        if let Ok(b) = mbench_detect::fsread::read_capped(&f, 1024 * 1024) {
            return end_of(&b);
        }
    }
    End::Other
}

/// The refusal of a game that closed by itself: the GAME_CRASHED_BEFORE_START headline when its
/// crash log shows a graphics-driver crash in this first start, else FIRST_START_GAME_CLOSED.
fn self_closed_fail(root: &Path, since: std::time::SystemTime, exit_code: Option<i64>, stem: &str) -> Fail {
    use mbench_score::crashlog;
    let from = since.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let headline = crashlog::scan_test_copy_facts_for(root, from, now_ms(), stem).and_then(|f| crashlog::before_start_headline(&f, false, exit_code));
    if let Some(h) = headline {
        let body = h.strip_prefix(crashlog::GAME_CRASHED_BEFORE_START).and_then(|r| r.strip_prefix(": ")).unwrap_or(&h);
        let mut c = body.chars();
        let body = c.next().map_or_else(String::new, |f| f.to_ascii_uppercase().to_string() + c.as_str());
        return Fail { code: crashlog::GAME_CRASHED_BEFORE_START, text: format!("{body}. {AGAIN_TEXT}") };
    }
    let exit = exit_code.map_or_else(|| "no exit code".to_string(), |c| format!("exit code {c}"));
    Fail { code: FIRST_START_GAME_CLOSED, text: format!("The game closed by itself during the first start ({exit}), before mbench closed it. {AGAIN_TEXT}") }
}

/// g10: whether the runs folder holds the "not confirmed" note for exactly this copy (a plain file).
fn unconfirmed(runs_dir: &Path, root: &Path) -> bool {
    mbench_detect::config::first_start_unconfirmed(runs_dir, root)
}

/// Write the note for `root` through the output module (a plain file in the plain runs folder,
/// written beside and renamed over; anything else there refuses).
fn set_unconfirmed(runs_dir: &Path, root: &Path) -> bool {
    mbench_detect::out::put_state_file(runs_dir, UNCONFIRMED_NAME, mbench_detect::config::first_start_note_form(root).as_bytes()).is_ok()
}

/// Remove the note (a plain file only); `true` when no note is left.
fn clear_unconfirmed(runs_dir: &Path) -> bool {
    mbench_detect::out::drop_state_file(runs_dir, UNCONFIRMED_NAME)
}

/// sgv2c F2: the number of files below the copy's cache folder, for the progress line only.
/// Read-only: lists folders (never opens a file), never follows a link or junction (a
/// reparse point is never entered; a cache folder that is one counts 0), bounded by
/// [`CACHE_COUNT_MAX`] entries and [`CACHE_COUNT_SECONDS`]. A missing folder counts 0.
pub(crate) fn cache_files(cache: &Path) -> usize {
    use std::os::windows::fs::MetadataExt;
    const REPARSE: u32 = 0x400;
    let plain_dir = |m: &std::fs::Metadata| m.is_dir() && m.file_attributes() & REPARSE == 0;
    if !std::fs::symlink_metadata(cache).is_ok_and(|m| plain_dir(&m)) {
        return 0;
    }
    let end = Instant::now() + Duration::from_secs(CACHE_COUNT_SECONDS);
    let (mut files, mut entries) = (0usize, 0usize);
    let mut stack = vec![cache.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            entries += 1;
            // DirEntry metadata on Windows comes from the listing itself (no link is followed).
            match e.metadata() {
                Ok(m) if plain_dir(&m) => stack.push(e.path()),
                Ok(m) if m.is_file() => files += 1,
                _ => {}
            }
            if entries >= CACHE_COUNT_MAX || Instant::now() >= end {
                return files;
            }
        }
    }
    files
}

/// Wait up to `wait` for no live game (any of `names`) below `root`; the count left.
fn wait_no_game(root: &Path, names: &[&str], wait: Duration) -> usize {
    let end = Instant::now() + wait;
    loop {
        let n = spawn::live_game_count(root, names);
        if n == 0 || Instant::now() >= end {
            return n;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The production inputs from the setup file (configured, marked copy).
/// sgv2c F2: `minutes` is `--max-minutes`; without it the wait is [`DEFAULT_MINUTES`]
/// (larp.exe) or [`GENERIC_DEFAULT_MINUTES`] (a generic copy).
pub fn production(minutes: Option<u32>) -> Result<Inputs, Fail> {
    let cfg = paths::configured().map_err(|e| if paths::unconfigured(&e) { fail("COPY_NOT_CONFIGURED", "No benchmark copy is set up yet. Make or adopt one in the setup steps first.") } else { Fail { code: e.code, text: "The setup file could not be used. Run the setup again, then try again.".into() } })?;
    let app_root = paths::try_repo_root().ok_or_else(|| fail("APP_FILES_MISSING", "The benchmark tools are missing beside this program. Reinstall the app."))?;
    let layout = saveguard::Layout::production_for(&cfg);
    Ok(Inputs {
        root: cfg.bench_root.clone(),
        layout,
        tool_script: app_root.join(paths::TOOL_REL),
        app_root,
        runs_root: cfg.runs_root.clone(),
        play_install: cfg.play_install.clone(),
        minutes: minutes.unwrap_or(DEFAULT_MINUTES),
        minute: Duration::from_secs(60),
        poll: Duration::from_secs(1),
        report_every: Duration::from_secs(30),
        prep_every: Duration::from_secs(15),
        generic_minutes: if minutes.is_none() { Some(GENERIC_DEFAULT_MINUTES) } else { None },
        game_running: game_in_copy,
        screen: mbench_sweep::screen::console_display,
        remote: mbench_sweep::screen::remote_session,
        elevated: None,
        env: mbench_vicehook::state::VhEnv::from_process(),
        #[cfg(test)]
        seam: None,
    })
}

#[cfg(test)]
mod tests;
