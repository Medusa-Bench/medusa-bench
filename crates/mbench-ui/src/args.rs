// SPDX-License-Identifier: GPL-3.0-or-later
//! The closed table of runs the launcher can start (SECUI-3). Every argument
//! of the child comes from a constant of this table or from the repo root;
//! nothing a user types, no `--dormant-knob`, no shell.

use crate::profile::Setup;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Whether the `mbench` this launcher is built with knows `pack run --presentmon`
/// (SECUI-12: a compile-time choice, never a `--help` parse). Master has it
/// after the motion merge of 2026-12-13.
pub const MBENCH_HAS_PRESENTMON: bool = true;
/// A-22: this build of `mbench pack run` knows `--overlay`.
pub const MBENCH_HAS_OVERLAY_FLAG: bool = true;
/// T3: this build of `mbench pack run` knows `--runtime`.
pub const MBENCH_HAS_RUNTIME_FLAG: bool = true;
/// Whether `pack run --fx` exists (the Explosions pack).
pub const MBENCH_HAS_FX: bool = true;
/// OL1: this build of `mbench pack run` knows `--probe vs-full` (flights, drive and combat
/// chained in one launch with a reset between the drive and combat).
pub const MBENCH_HAS_ONE_LAUNCH: bool = true;
/// OL1: the probe step of a one-launch Full benchmark.
pub const ONE_LAUNCH_PROBE: &str = "vs-full";
/// The environment variable `mbench` reads the PresentMon path from.
pub const PRESENTMON_ENV: &str = "MBENCH_PRESENTMON";

/// One entry of the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    V02,
    /// Part 2 of the Full benchmark (driving in traffic); never a picker entry.
    V02Drive,
    /// Part 3 of the Full benchmark (the fast highway drive); never a picker entry.
    V02DriveFast,
    /// Part 4 of the Full benchmark (close explosions); never a picker entry.
    V02Fx,
    V01Full,
    V01Quick,
    MotionPan,
    MotionDolly,
    MotionFlight,
    Explosions,
}

pub const ALL: [Pack; 7] = [Pack::V02, Pack::V01Full, Pack::V01Quick, Pack::MotionPan, Pack::MotionDolly, Pack::MotionFlight, Pack::Explosions];

/// The launcher's offered tests: the v0.2 benchmark and Explosions only (the
/// current explosions pack, `v02-combat`). The legacy v0.1, v0.1 explosions and
/// motion packs stay in the tables below only to name old runs in History; the
/// launcher never starts them (see [`Pack::launchable`]).
pub const OFFERED: [Pack; 2] = [Pack::V02, Pack::V02Fx];

/// Every pack the launcher can run, picker entries and session parts (history names, scene tables).
pub const EVERY: [Pack; 10] = [Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02Fx, Pack::V01Full, Pack::V01Quick, Pack::MotionPan, Pack::MotionDolly, Pack::MotionFlight, Pack::Explosions];

impl Pack {
    /// The picker text.
    pub fn label(self) -> &'static str {
        match self {
            Pack::V02 => "Full benchmark v0.2",
            Pack::V02Drive => "Full benchmark v0.2: driving",
            Pack::V02DriveFast => "Full benchmark v0.2: fast highway drive",
            Pack::V02Fx => "Full benchmark v0.2: explosions",
            Pack::V01Full => "v0.1 Full",
            Pack::V01Quick => "v0.1 Quick (scenes 1, 3, 4)",
            Pack::MotionPan => "Motion test: pan",
            Pack::MotionDolly => "Motion test: dolly",
            Pack::MotionFlight => "Motion test: flight",
            Pack::Explosions => "Explosions (may crash some builds)",
        }
    }

    /// Short name for the history list and the parts of a chained session.
    pub fn short(self) -> &'static str {
        match self {
            Pack::V02 => "Flights",
            Pack::V02Drive => "Driving",
            Pack::V02DriveFast => "Fast drive",
            Pack::V02Fx => "Explosions",
            Pack::V01Full => "v0.1 Full",
            Pack::V01Quick => "v0.1 Quick",
            Pack::MotionPan => "Motion pan",
            Pack::MotionDolly => "Motion dolly",
            Pack::MotionFlight => "Motion flight",
            Pack::Explosions => "Explosions",
        }
    }

    /// The pack folder below the repo root, as path parts.
    pub fn dir_parts(self) -> &'static [&'static str] {
        match self {
            Pack::V02 => &["packs", "v02"],
            Pack::V02Drive => &["packs", "v02-drive"],
            Pack::V02DriveFast => &["packs", "v02-drive-fast"],
            Pack::V02Fx => &["packs", "v02-combat"],
            Pack::V01Full => &["packs", "v01"],
            Pack::V01Quick => &["packs", "v01-quick"],
            Pack::MotionPan => &["packs", "test", "motion-pan"],
            Pack::MotionDolly => &["packs", "test", "motion-dolly"],
            Pack::MotionFlight => &["packs", "test", "motion-flight"],
            Pack::Explosions => &["packs", "v01-fx"],
        }
    }

    /// The pack id `pack-run.json` records (the folder name).
    pub fn pack_id(self) -> &'static str {
        match self {
            Pack::V02 => "v02",
            Pack::V02Drive => "v02-drive",
            Pack::V02DriveFast => "v02-drive-fast",
            Pack::V02Fx => "v02-combat",
            Pack::V01Full => "v01",
            Pack::V01Quick => "v01-quick",
            Pack::MotionPan => "motion-pan",
            Pack::MotionDolly => "motion-dolly",
            Pack::MotionFlight => "motion-flight",
            Pack::Explosions => "v01-fx",
        }
    }

    /// The approved probe step passed as `--probe`.
    pub fn probe(self) -> &'static str {
        match self {
            Pack::V02 | Pack::V01Full | Pack::V01Quick => "v01",
            Pack::Explosions => "vs-fx",
            // G1-G3: the combat scene (gunfire, burning cars, the walk, a crowd).
            Pack::V02Fx => "vs-combat",
            Pack::V02Drive | Pack::V02DriveFast => "vs-drive",
            Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight => "vs-motion",
        }
    }

    /// `--max-wall-minutes`: the launch's wall time cap.
    pub fn max_wall_minutes(self) -> u32 {
        match self {
            Pack::V02 | Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx => 30,
            Pack::V01Full => 60,
            Pack::V01Quick => 30,
            Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight => 20,
            Pack::Explosions => 40,
        }
    }

    /// Passes `--fx` (only the Explosions pack).
    pub fn is_fx(self) -> bool {
        matches!(self, Pack::Explosions | Pack::V02Fx)
    }

    /// Passes `--spawn` (the driving part: one sedan is spawned).
    pub fn is_spawn(self) -> bool {
        matches!(self, Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx)
    }

    /// The parts one press of Start runs, in order, as one session. The Full
    /// benchmark is the moving set: flights, then driving in traffic, then
    /// (unless skipped) close explosions. Every other entry is one part.
    /// Packs cannot mix spawn and fx in one plan, hence the chain.
    pub fn parts(self, explosions: bool) -> Vec<Pack> {
        self.parts_q(explosions, false)
    }

    /// [`Pack::parts`] with Quick mode: one drive only (the city and fast-highway drives are left out).
    pub fn parts_q(self, explosions: bool, quick: bool) -> Vec<Pack> {
        match self {
            Pack::V02 if quick && explosions => vec![Pack::V02, Pack::V02Drive, Pack::V02Fx],
            Pack::V02 if quick => vec![Pack::V02, Pack::V02Drive],
            Pack::V02 if explosions => vec![Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02Fx],
            Pack::V02 => vec![Pack::V02, Pack::V02Drive, Pack::V02DriveFast],
            p => vec![p],
        }
    }

    /// Rough share of a chained session's wall time (minutes: game start,
    /// then each scene), used only to spread the overall progress bar.
    pub fn weight(self) -> u32 {
        match self {
            // v0.3: per-scene settle (10..45 s moving, 5..20 s spin); drive and fx are one scene each.
            Pack::V02 => 9,
            Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx => 4,
            _ => 1,
        }
    }

    /// Scene names for the overlay, from this table only (SECUI-7): the child
    /// never names a scene. Index 0 is scene 1. Beyond the table the overlay
    /// shows no name.
    pub fn scene_names(self) -> &'static [&'static str] {
        match self {
            Pack::V02 => &["sanity-spin", "flight-hwy", "flight-city-entry", "flight-low-square"],
            Pack::V02Drive => &["drive"],
            Pack::V02DriveFast => &["drive-highway-fast"],
            Pack::V02Fx => &["combat"],
            Pack::V01Full => &["vista-static", "vista-spin", "town-dolly", "road-flight", "city-traffic", "city-heavy", "vista-static"],
            Pack::V01Quick => &["vista-static", "town-dolly", "road-flight", "vista-static"],
            Pack::MotionPan => &["pan"],
            Pack::MotionDolly => &["dolly"],
            Pack::MotionFlight => &["flight"],
            Pack::Explosions => &["vista-static", "vista-static", "fx-port"],
        }
    }

    /// What the test does, in plain words (no path, no scene story).
    pub fn plain(self) -> &'static str {
        match self {
            Pack::V02 => "One quick check that the game renders, then everything moving: fast flights through busy areas, driving in traffic and close explosions. The score you can share and compare. About 16 to 20 minutes.",
            Pack::V01Full => "Every scene, in order. Gives the score you can share and compare. About 25 minutes.",
            Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx => "Part of the Full benchmark.",
            Pack::V01Quick => "Three scenes. A fast check after a driver or settings change. About 10 minutes.",
            Pack::MotionPan => "Turns the camera on the spot and checks how smooth motion looks. About 5 minutes.",
            Pack::MotionDolly => "Moves the camera along a street and checks smoothness while travelling. About 5 minutes.",
            Pack::MotionFlight => "Flies the camera over the map and checks smoothness at speed. About 5 minutes.",
            Pack::Explosions => "Heavy effects in the last scene. Opt-in, and may crash some game builds. About 8 to 9 minutes.",
        }
    }

    /// Whether this build of mbench can run the entry at all.
    pub fn supported(self) -> bool {
        !self.is_fx() || MBENCH_HAS_FX
    }

    pub fn dir(self, repo: &Path) -> PathBuf {
        self.dir_parts().iter().fold(repo.to_path_buf(), |p, c| p.join(c))
    }

    /// OL1: a drive part (it owns the plan's one seated-vehicle scene).
    pub fn is_drive(self) -> bool {
        matches!(self, Pack::V02Drive | Pack::V02DriveFast)
    }

    /// uiwire item 2: a pack the launcher may start. Only the current v0.2
    /// packs; the legacy v0.1, v0.1 explosions (`v01-fx`) and motion packs are
    /// History names only, and every launch argument builder refuses them.
    pub fn launchable(self) -> bool {
        matches!(self, Pack::V02 | Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx)
    }
}

/// OL1: whether these parts of the Full benchmark can run in ONE game launch
/// (`--session ... --probe vs-full`): two or more parts, all of the Full
/// benchmark, flights first if present, at most one drive, the explosions part
/// last if present. Otherwise the launcher starts one launch per part.
pub fn one_launch(parts: &[Pack]) -> bool {
    let full = |p: &Pack| matches!(p, Pack::V02 | Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx);
    MBENCH_HAS_ONE_LAUNCH
        && parts.len() >= 2
        && parts.iter().all(full)
        && parts.iter().filter(|p| p.is_drive()).count() <= 1
        && parts.iter().skip(1).all(|p| *p != Pack::V02)
        && parts.iter().rev().skip(1).all(|p| *p != Pack::V02Fx)
        && parts.iter().enumerate().all(|(i, p)| !parts[..i].contains(p))
}

/// OL1: the part of a one-launch session that scene `j` of `m` (1-based, the
/// whole launch's numbering) belongs to, and the scene's number and count
/// inside that part: every part after the first has its fixed scene table
/// ([`Pack::scene_names`]); the first part gets the rest. `None` when the
/// numbers do not fit.
pub fn part_of_scene(parts: &[Pack], j: u32, m: u32) -> Option<(usize, u32, u32)> {
    let tail: u32 = parts.iter().skip(1).map(|p| p.scene_names().len() as u32).sum();
    let first = m.checked_sub(tail).filter(|f| *f >= 1)?;
    if j == 0 || j > m {
        return None;
    }
    let mut lo = 0u32;
    for (i, p) in parts.iter().enumerate() {
        let n = if i == 0 { first } else { p.scene_names().len() as u32 };
        if j <= lo + n {
            return Some((i, j - lo, n));
        }
        lo += n;
    }
    None
}

/// OL1: the argument vector of a one-launch Full benchmark. Exactly:
/// `pack run --session <dir> <dir> ... --probe vs-full --max-launches 1
/// --max-wall-minutes <sum> [--presentmon] [--fx] [--spawn]` plus the setup
/// flags; every value from this table or the repo root. `None` when the parts
/// cannot share a launch.
pub fn argv_session(parts: &[Pack], repo: &Path, presentmon: bool, fx_opt_in: bool, setup: Setup) -> Option<Result<Vec<OsString>, ArgsErr>> {
    if !one_launch(parts) || !parts.iter().all(|p| p.launchable()) {
        return None;
    }
    if parts.iter().any(|p| p.is_fx()) && !fx_opt_in {
        return Some(Err(ArgsErr::FxNotOptedIn));
    }
    let mut v: Vec<OsString> = vec!["pack".into(), "run".into(), "--session".into()];
    v.extend(parts.iter().map(|p| p.dir(repo).into_os_string()));
    let wall: u32 = parts.iter().map(|p| p.max_wall_minutes()).sum();
    v.extend(["--probe".into(), ONE_LAUNCH_PROBE.into(), "--max-launches".into(), "1".into(), "--max-wall-minutes".into(), wall.to_string().into()]);
    if presentmon && MBENCH_HAS_PRESENTMON {
        v.push("--presentmon".into());
    }
    if parts.iter().any(|p| p.is_fx()) && MBENCH_HAS_FX {
        v.push("--fx".into());
    }
    if parts.iter().any(|p| p.is_spawn()) {
        v.push("--spawn".into());
    }
    v.extend(setup.extra_args().into_iter().map(OsString::from));
    Some(Ok(v))
}

/// The scene name of 1-based scene `n` of `pack`, or `""`.
pub fn scene_name(pack: Pack, n: u32) -> &'static str {
    n.checked_sub(1).and_then(|i| pack.scene_names().get(i as usize)).copied().unwrap_or("")
}

/// Entries to offer: the pack folder exists (checked at startup, never by
/// parsing `--help`) and the entry is supported; Explosions only when its
/// opt-in box is ticked.
pub fn offered(repo: &Path, explosions_opt_in: bool) -> Vec<Pack> {
    offered_with(explosions_opt_in, |p| mbench_detect::fsread::is_plain_dir(&p.dir(repo)))
}

pub fn offered_with(explosions_opt_in: bool, exists: impl Fn(Pack) -> bool) -> Vec<Pack> {
    OFFERED.into_iter().filter(|p| p.supported() && (!p.is_fx() || explosions_opt_in) && exists(*p)).collect()
}

/// Why an argument vector was not built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgsErr {
    /// Explosions asked without its opt-in box.
    FxNotOptedIn,
    /// A legacy pack the launcher never starts.
    Legacy,
}

/// The whole argument vector (no program name). Exactly:
/// `pack run --pack <dir> --probe <p> --max-launches 1 --max-wall-minutes <n>
/// [--presentmon] [--fx]`.
pub fn argv(pack: Pack, repo: &Path, presentmon: bool, fx_opt_in: bool) -> Result<Vec<OsString>, ArgsErr> {
    argv_setup(pack, repo, presentmon, fx_opt_in, Setup::default())
}

/// [`argv`] plus the setup flags (`--profile`, `--upscaler`) that this build
/// of `mbench` knows (see `profile::MBENCH_HAS_*`); ids come from a closed table.
pub fn argv_setup(pack: Pack, repo: &Path, presentmon: bool, fx_opt_in: bool, setup: Setup) -> Result<Vec<OsString>, ArgsErr> {
    if !pack.launchable() {
        return Err(ArgsErr::Legacy);
    }
    if pack.is_fx() && !fx_opt_in {
        return Err(ArgsErr::FxNotOptedIn);
    }
    let mut v: Vec<OsString> = vec!["pack".into(), "run".into(), "--pack".into(), pack.dir(repo).into_os_string(), "--probe".into(), pack.probe().into(), "--max-launches".into(), "1".into(), "--max-wall-minutes".into(), pack.max_wall_minutes().to_string().into()];
    if presentmon && MBENCH_HAS_PRESENTMON {
        v.push("--presentmon".into());
    }
    if pack.is_fx() && MBENCH_HAS_FX {
        v.push("--fx".into());
    }
    if pack.is_spawn() {
        v.push("--spawn".into());
    }
    v.extend(setup.extra_args().into_iter().map(OsString::from));
    Ok(v)
}

/// A-22: `--overlay true|false` (only a build that knows the flag gets it).
pub fn overlay_args(overlay: bool) -> Vec<OsString> {
    if MBENCH_HAS_OVERLAY_FLAG {
        vec!["--overlay".into(), if overlay { "true" } else { "false" }.into()]
    } else {
        Vec::new()
    }
}

/// Quick mode: `--quick` for the parts of the Full benchmark (the other packs are never shortened).
pub fn quick_args(quick: bool, pack: Pack) -> Vec<OsString> {
    if quick && matches!(pack, Pack::V02 | Pack::V02Drive | Pack::V02DriveFast | Pack::V02Fx) {
        vec!["--quick".into()]
    } else {
        Vec::new()
    }
}

/// T3: `--runtime <exe>` for the "Run with" pick (a detected runtime's exe, never typed text).
/// `--allow-unpinned` is deliberately not offered here: an unpinned runtime is refused with a plain
/// message; the flag exists on the command line only.
pub fn runtime_args(exe: Option<&Path>) -> Vec<OsString> {
    match exe {
        Some(p) if MBENCH_HAS_RUNTIME_FLAG => vec!["--runtime".into(), p.as_os_str().to_owned()],
        _ => Vec::new(),
    }
}

/// The arguments of the one-click recovery: the tool's own `recover`
/// (SECST-9: a leftover saves + settings.ini snapshot of `pack run`, then
/// `sweep recover`; restores from verified backups only, never deletes by
/// hand, never launches).
pub fn recover_argv() -> Vec<OsString> {
    vec!["recover".into()]
}

/// Save import: `mbench setup import-save` (fixed; the source is the play install setup recorded).
pub fn import_save_argv() -> Vec<OsString> {
    vec!["setup".into(), "import-save".into()]
}

/// First start: `mbench setup first-start` with no `--max-minutes` (sgv2d A3), so the
/// verb's own default per copy kind applies (30 minutes for larp.exe, 45 for a generic
/// copy); the launcher's timeout is derived from the longer one.
pub fn first_start_argv() -> Vec<OsString> {
    vec!["setup".into(), "first-start".into()]
}

/// L2: the arguments of the graceful stop: `mbench pack stop` writes the stop
/// request the running `pack run` polls; it ends after its current scene.
pub fn stop_argv() -> Vec<OsString> {
    vec!["pack".into(), "stop".into()]
}

/// The four first-time setup steps (a closed table: no step takes a user-typed
/// argument; the folders are the defaults `mbench setup` picks itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    Find,
    Copy,
    Tools,
    Undo,
}

pub const SETUP_STEPS: [SetupStep; 4] = [SetupStep::Find, SetupStep::Copy, SetupStep::Tools, SetupStep::Undo];

impl SetupStep {
    pub fn argv(self) -> Vec<OsString> {
        let v: &[&str] = match self {
            SetupStep::Find => &["setup", "detect"],
            SetupStep::Copy => &["setup", "make-copy"],
            SetupStep::Tools => &["setup", "install"],
            SetupStep::Undo => &["setup", "uninstall"],
        };
        v.iter().map(OsString::from).collect()
    }

    /// Like [`argv`](Self::argv); the copy step also names the install the player picked in the list
    /// (never typed by the user, and never shown in the window).
    pub fn argv_from(self, from: Option<&std::path::Path>) -> Vec<OsString> {
        let mut v = self.argv();
        if let (SetupStep::Copy, Some(f)) = (self, from) {
            v.push("--from".into());
            v.push(f.as_os_str().to_owned());
        }
        v
    }
}

/// G8: the install wizard's other `mbench setup` verbs. A closed table; the only free values are a
/// folder the user picked (checked by `mbench`, never shown) and the confirm word `mbench` printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WizardCmd {
    /// Adopt this folder as the benchmark copy.
    Adopt(PathBuf),
    /// Is the game build in this copy supported?
    Verdict(PathBuf),
    /// Is the pinned PresentMon in place?
    Presentmon,
    /// GPU, driver and preset.
    Ready,
    /// Ask to delete the benchmark copy (answers with the confirm word).
    RemoveAsk,
    /// Delete the benchmark copy with the confirm word.
    RemoveGo(String),
}

/// A confirm word is what `mbench` printed: short, letters and digits only.
pub fn valid_confirm_word(w: &str) -> bool {
    (1..=16).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl WizardCmd {
    pub fn argv(&self) -> Option<Vec<OsString>> {
        let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        Some(match self {
            WizardCmd::Adopt(p) => [s(&["setup", "adopt", "--path"]), vec![p.as_os_str().to_owned()]].concat(),
            WizardCmd::Verdict(p) => [s(&["setup", "verdict", "--path"]), vec![p.as_os_str().to_owned()]].concat(),
            WizardCmd::Presentmon => s(&["setup", "presentmon"]),
            WizardCmd::Ready => s(&["setup", "ready"]),
            WizardCmd::RemoveAsk => s(&["setup", "uninstall-copy"]),
            WizardCmd::RemoveGo(w) if valid_confirm_word(w) => [s(&["setup", "uninstall-copy", "--confirm"]), vec![OsString::from(w)]].concat(),
            WizardCmd::RemoveGo(_) => return None,
        })
    }
}

/// S-TESTER-UI (PLAN-TRUST R5): the consent card's two setup verbs. A closed
/// table: the record step takes no argument, and the accept step takes only a
/// [`RuntimeCode`](crate::consent::RuntimeCode), which only the record step's
/// own output can make. No flag, env var or file selects the accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordCmd {
    /// `mbench setup record-copy`: check the copy, record it when it has no
    /// record yet, and print its 12-character code (never accepts).
    Check,
    /// `mbench setup record-copy --accept <code>`: accept exactly this code.
    Accept(crate::consent::RuntimeCode),
}

impl RecordCmd {
    pub fn argv(&self) -> Vec<OsString> {
        let mut v: Vec<OsString> = ["setup", "record-copy"].iter().map(OsString::from).collect();
        if let RecordCmd::Accept(code) = self {
            v.push("--accept".into());
            v.push(code.as_str().into());
        }
        v
    }
}

/// The value of `MBENCH_PRESENTMON` for the child: the configured/pinned path
/// when the box is ticked and mbench supports it, else `None` (the variable is
/// removed).
pub fn presentmon_env(config: &mbench_detect::config::Config, presentmon: bool) -> Option<String> {
    (presentmon && MBENCH_HAS_PRESENTMON).then(|| config.presentmon.to_string_lossy().into_owned())
}

/// The `mbench.exe` to spawn for `repo_root`: the file beside this exe, else
/// the one in the checkout `repo_root` names. Fixed; no override.
pub fn mbench_exe_for(repo_root: &Path) -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("mbench.exe")));
    beside.into_iter().chain([repo_root.join("target").join("release").join("mbench.exe")]).find(|p| mbench_detect::fsread::is_plain_file(p))
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlay_flag_is_a_closed_pair() {
        let a: Vec<String> = overlay_args(true).iter().map(|o| o.to_string_lossy().into_owned()).collect();
        let b: Vec<String> = overlay_args(false).iter().map(|o| o.to_string_lossy().into_owned()).collect();
        assert_eq!(a, ["--overlay", "true"]);
        assert_eq!(b, ["--overlay", "false"]);
    }

    #[test]
    fn full_benchmark_chains_flights_driving_and_optional_explosions() {
        assert_eq!(Pack::V02.parts(true), [Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02Fx]);
        assert_eq!(Pack::V02.parts(false), [Pack::V02, Pack::V02Drive, Pack::V02DriveFast]);
        assert_eq!(Pack::V01Quick.parts(true), [Pack::V01Quick]);
        assert_eq!(Pack::V02.parts_q(false, true), [Pack::V02, Pack::V02Drive]);
        assert_eq!(Pack::V02.parts_q(true, true), [Pack::V02, Pack::V02Drive, Pack::V02Fx]);
        assert_eq!(s(quick_args(true, Pack::V02Drive)), ["--quick"]);
        assert!(quick_args(true, Pack::V01Full).is_empty() && quick_args(false, Pack::V02).is_empty());
        let repo = Path::new(r"C:\r");
        let s = |p: Pack| argv(p, repo, false, true).unwrap().iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let (d, f, v) = (s(Pack::V02Drive), s(Pack::V02Fx), s(Pack::V02));
        assert!(d.contains(&"--spawn".to_string()) && !d.contains(&"--fx".to_string()) && d.contains(&"vs-drive".to_string()));
        assert!(f.contains(&"--fx".to_string()) && f.contains(&"--spawn".to_string()) && f.contains(&"vs-combat".to_string()));
        assert!(!v.contains(&"--spawn".to_string()) && !v.contains(&"--fx".to_string()));
        assert_eq!(argv(Pack::V02Fx, repo, false, false), Err(ArgsErr::FxNotOptedIn));
    }

    use super::*;

    /// OL1: the Quick Full benchmark (flights, drive, combat) and flights + drive run in one
    /// launch; the long Full run (two drives) falls back to one launch per part.
    #[test]
    fn ol1_full_benchmark_one_launch_when_the_parts_chain() {
        assert!(one_launch(&Pack::V02.parts_q(true, true)));
        assert!(one_launch(&Pack::V02.parts_q(false, true)));
        assert!(!one_launch(&Pack::V02.parts_q(true, false)), "two drives: separate launches");
        assert!(!one_launch(&Pack::V02.parts_q(false, false)));
        assert!(!one_launch(&[Pack::V02]) && !one_launch(&[Pack::V01Quick, Pack::V02Drive]));
        assert!(!one_launch(&[Pack::V02, Pack::V02Fx, Pack::V02Drive]), "explosions last");
        assert!(!one_launch(&[Pack::V02Drive, Pack::V02]), "flights first");
        assert!(!one_launch(&[Pack::V02, Pack::V02]));
        let repo = Path::new(r"C:\r");
        let v = s(argv_session(&Pack::V02.parts_q(true, true), repo, true, true, Setup::default()).unwrap().unwrap());
        let head: Vec<String> = [
            "pack", "run", "--session", r"C:\r\packs\v02", r"C:\r\packs\v02-drive", r"C:\r\packs\v02-combat", "--probe", "vs-full", "--max-launches", "1", "--max-wall-minutes", "90", "--presentmon", "--fx", "--spawn",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(v[..head.len()], head[..]);
        let nofx = s(argv_session(&Pack::V02.parts_q(false, true), repo, false, false, Setup::default()).unwrap().unwrap());
        assert!(nofx.contains(&"--spawn".to_string()) && !nofx.contains(&"--fx".to_string()) && nofx.contains(&"vs-full".to_string()));
        assert_eq!(argv_session(&Pack::V02.parts_q(true, true), repo, false, false, Setup::default()), Some(Err(ArgsErr::FxNotOptedIn)));
        assert_eq!(argv_session(&Pack::V02.parts_q(true, false), repo, false, true, Setup::default()), None);
        assert_eq!(s(quick_args(true, Pack::V02)), ["--quick"]);
    }

    /// OL1: the part (and its own scene number) of a scene of the one launch.
    #[test]
    fn ol1_part_of_scene() {
        let parts = [Pack::V02, Pack::V02Drive, Pack::V02Fx];
        // 4 flight scenes, then the drive, then combat.
        assert_eq!(part_of_scene(&parts, 1, 6), Some((0, 1, 4)));
        assert_eq!(part_of_scene(&parts, 4, 6), Some((0, 4, 4)));
        assert_eq!(part_of_scene(&parts, 5, 6), Some((1, 1, 1)));
        assert_eq!(part_of_scene(&parts, 6, 6), Some((2, 1, 1)));
        // Quick: 3 flight scenes.
        assert_eq!(part_of_scene(&parts, 3, 5), Some((0, 3, 3)));
        assert_eq!(part_of_scene(&parts, 4, 5), Some((1, 1, 1)));
        assert_eq!(part_of_scene(&parts, 0, 6), None);
        assert_eq!(part_of_scene(&parts, 7, 6), None);
        assert_eq!(part_of_scene(&parts, 1, 2), None);
    }

    #[test]
    fn t3_runtime_pick_becomes_a_runtime_argument_and_never_allow_unpinned() {
        assert!(runtime_args(None).is_empty());
        let a: Vec<String> = runtime_args(Some(Path::new(r"E:\vodka-test\vodka.exe"))).iter().map(|o| o.to_string_lossy().into_owned()).collect();
        assert_eq!(a, ["--runtime", r"E:\vodka-test\vodka.exe"]);
        // the closed table never offers the unpinned override
        assert!(!a.iter().any(|x| x.contains("allow")));
    }

    fn s(v: Vec<OsString>) -> Vec<String> {
        v.into_iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn args_table_is_exhaustive_and_exact() {
        let repo = Path::new(r"C:\r");
        let expect = |dir: &str, probe: &str, wall: &str| -> Vec<String> { ["pack", "run", "--pack", dir, "--probe", probe, "--max-launches", "1", "--max-wall-minutes", wall].map(String::from).to_vec() };
        for pm in [false, true] {
            for fx in [false, true] {
                for p in EVERY {
                    let got = argv(p, repo, pm, fx);
                    if !p.launchable() {
                        // uiwire item 2: legacy packs are History names only.
                        assert_eq!(got, Err(ArgsErr::Legacy), "{p:?}");
                        continue;
                    }
                    if p.is_fx() && !fx {
                        assert_eq!(got, Err(ArgsErr::FxNotOptedIn));
                        continue;
                    }
                    let (dir, probe, wall) = match p {
                        Pack::V02 => (r"C:\r\packs\v02", "v01", "30"),
                        Pack::V02Drive => (r"C:\r\packs\v02-drive", "vs-drive", "30"),
                        Pack::V02DriveFast => (r"C:\r\packs\v02-drive-fast", "vs-drive", "30"),
                        Pack::V02Fx => (r"C:\r\packs\v02-combat", "vs-combat", "30"),
                        Pack::V01Full | Pack::V01Quick | Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight | Pack::Explosions => unreachable!("legacy"),
                    };
                    let mut want = expect(dir, probe, wall);
                    if pm {
                        want.push("--presentmon".into());
                    }
                    if p.is_fx() {
                        want.push("--fx".into());
                    }
                    if p.is_spawn() {
                        want.push("--spawn".into());
                    }
                    want.extend(["--profile", "series-x", "--resolution", "1440p", "--upscaler", "balanced"].map(String::from));
                    assert_eq!(s(got.unwrap()), want, "{p:?} pm={pm} fx={fx}");
                }
            }
        }
    }

    #[test]
    fn no_argument_is_user_text_or_a_knob() {
        for p in EVERY.into_iter().filter(|p| p.launchable()) {
            let a = s(argv(p, Path::new(r"C:\r"), true, true).unwrap());
            assert!(!a.iter().any(|x| x.contains("dormant") || x.contains(' ') || x.contains('"')), "{a:?}");
            assert!(p.max_wall_minutes() >= 1 && p.max_wall_minutes() <= 600);
        }
    }

    #[test]
    fn recover_is_the_tools_own_verb_and_card_text_is_plain() {
        assert_eq!(s(recover_argv()), ["recover"]);
        assert_eq!(s(stop_argv()), ["pack", "stop"]);
        for p in ALL {
            let t = p.plain();
            assert!(t.is_ascii() && !t.contains('\\') && !t.contains('/'), "{t}");
        }
    }

    #[test]
    fn setup_flags_follow_the_build_and_never_user_text() {
        let a = s(argv_setup(Pack::V02Drive, Path::new(r"C:\r"), false, false, Setup::default()).unwrap());
        assert_eq!(a.contains(&"--profile".to_string()), crate::profile::MBENCH_HAS_PROFILE);
        assert!(a.len() >= 10);
    }

    #[test]
    fn setup_steps_are_a_closed_table_of_setup_verbs() {
        let want = ["detect", "make-copy", "install", "uninstall"];
        for (s, w) in SETUP_STEPS.iter().zip(want) {
            assert_eq!(s.argv(), vec![OsString::from("setup"), OsString::from(w)]);
        }
    }

    #[test]
    fn copy_step_passes_the_picked_install_and_others_do_not() {
        let p = std::path::Path::new(concat!("C:\\Games\\Larp\\", "main\\Larp"));
        assert_eq!(SetupStep::Copy.argv_from(Some(p)), ["setup", "make-copy", "--from", concat!("C:\\Games\\Larp\\", "main\\Larp")].map(OsString::from));
        assert_eq!(SetupStep::Copy.argv_from(None), SetupStep::Copy.argv());
        assert_eq!(SetupStep::Tools.argv_from(Some(p)), SetupStep::Tools.argv());
    }

    #[test]
    fn wizard_commands_are_setup_verbs_and_the_confirm_word_is_checked() {
        let p = PathBuf::from(r"D:\copy");
        assert_eq!(WizardCmd::Adopt(p.clone()).argv().unwrap(), ["setup", "adopt", "--path", r"D:\copy"].map(OsString::from));
        assert_eq!(WizardCmd::Verdict(p).argv().unwrap()[1], OsString::from("verdict"));
        assert_eq!(WizardCmd::RemoveAsk.argv().unwrap(), ["setup", "uninstall-copy"].map(OsString::from));
        assert_eq!(WizardCmd::RemoveGo("ab12cd34".into()).argv().unwrap().last().unwrap(), &OsString::from("ab12cd34"));
        for bad in ["", "a b", "--x", "abc;def", "12345678901234567"] {
            assert!(WizardCmd::RemoveGo(bad.into()).argv().is_none(), "{bad:?}");
        }
    }

    #[test]
    fn presentmon_env_only_when_ticked() {
        let cfg = mbench_detect::config::Config {
            play_install: None,
            bench_root: PathBuf::from(r"D:\Bench"),
            runs_root: PathBuf::from(r"D:\Runs"),
            presentmon: PathBuf::from(r"D:\pm\PresentMon.exe"),
        };
        assert_eq!(presentmon_env(&cfg, false), None);
        assert_eq!(presentmon_env(&cfg, true).as_deref(), Some(r"D:\pm\PresentMon.exe"));
    }

    #[test]
    fn picker_offers_only_v02_and_gates_explosions() {
        let all = |_: Pack| true;
        assert_eq!(offered_with(false, all), vec![Pack::V02]);
        assert_eq!(offered_with(true, all), vec![Pack::V02, Pack::V02Fx]);
        // Legacy v0.1, v0.1 explosions and motion packs stay out of the picker even when present,
        // and no launch argument builder accepts them (uiwire item 2).
        for old in [Pack::V01Full, Pack::V01Quick, Pack::MotionPan, Pack::MotionDolly, Pack::MotionFlight, Pack::Explosions] {
            assert!(offered_with(true, |p| p == old).is_empty(), "{old:?}");
            assert!(!old.launchable() && argv_setup(old, Path::new(r"C:\r"), true, true, Setup::default()) == Err(ArgsErr::Legacy), "{old:?}");
            assert!(argv_session(&[Pack::V02, old], Path::new(r"C:\r"), true, true, Setup::default()).is_none(), "{old:?}");
        }
        assert_eq!(offered_with(true, |p| p == Pack::V02Fx), vec![Pack::V02Fx]);
        assert_eq!(offered_with(false, |p| p == Pack::V02Fx), Vec::new());
        assert_eq!(Pack::V02Fx.dir_parts(), &["packs", "v02-combat"]);
        assert!(offered_with(true, |_| false).is_empty());
    }

    #[test]
    fn scene_names_come_from_the_table() {
        assert_eq!(scene_name(Pack::MotionPan, 1), "pan");
        assert_eq!(scene_name(Pack::MotionPan, 2), "");
        assert_eq!(scene_name(Pack::V01Full, 0), "");
    }
}
