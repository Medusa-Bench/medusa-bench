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
/// chained in one launch with a reset between the drive and combat). OL2: and several drives
/// in that one launch (a reset after each).
pub const MBENCH_HAS_ONE_LAUNCH: bool = true;
/// OL1: the probe step of a one-launch session whose parts need different steps (the union
/// of `v01`, `vs-drive` and `vs-combat`). Parts that all share one step run under that step.
pub const ONE_LAUNCH_PROBE: &str = "vs-full";
/// OL2: the most drive parts (seated-vehicle scenes) one launch holds; the plan's seat cap
/// (`mbench_pack::plan::MAX_SEATS`, the plugin's `LB_PLAN_MAX_SEATS`).
pub const ONE_LAUNCH_MAX_DRIVES: usize = 4;
/// The most parts `mbench pack run --session` chains (`mbench_pack::session::MAX_PARTS`).
pub const ONE_LAUNCH_MAX_PARTS: usize = 8;
/// 0.1.4: this build of `mbench pack run` knows `--bench`, `--bench-explosions`, `--bench-id`,
/// `--bench-part` and `--bench-of` (the benchmark a launch belongs to).
pub const MBENCH_HAS_BENCH_FLAG: bool = true;
/// The environment variable `mbench` reads the PresentMon path from.
pub const PRESENTMON_ENV: &str = "MBENCH_PRESENTMON";

/// One pack the launcher knows: a part of an offered choice, or an old pack kept only to name
/// old runs in History.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    V02,
    /// Driving in traffic (Standard and Extended); never a picker entry.
    V02Drive,
    /// The fast highway drive (Extended); never a picker entry.
    V02DriveFast,
    /// The city drive (Extended); never a picker entry.
    V02DriveCity,
    /// The explosions part of Standard and Extended and the Explosions only card (`v02-explosions`).
    V02Fx,
    /// The explosions pack of 0.1.0 (`v02-combat`): a History name only, never started.
    V02Combat,
    /// Night: the flights part.
    V02NightFlight,
    /// Night: the highway drive part.
    V02NightHighway,
    /// Night: the city drive part.
    V02NightCity,
    /// Night: the explosions part (`v02-fx-combat-cam`).
    V02NightFx,
    /// City skyline: the day part.
    V02SkyDay,
    /// City skyline: the night part.
    V02SkyNight,
    V01Full,
    V01Quick,
    MotionPan,
    MotionDolly,
    MotionFlight,
    Explosions,
}

pub const ALL: [Pack; 7] = [Pack::V02, Pack::V01Full, Pack::V01Quick, Pack::MotionPan, Pack::MotionDolly, Pack::MotionFlight, Pack::Explosions];

/// The launcher's test cards: the v0.2 benchmark (Standard, Extended, Night or City skyline,
/// see [`Choice`]) and Explosions only (`v02-explosions`). The legacy v0.1, v0.1 explosions,
/// motion and 0.1.0 explosions (`v02-combat`) packs stay in the tables below only to name old
/// runs in History; the launcher never starts them (see [`Pack::launchable`]).
pub const OFFERED: [Pack; 2] = [Pack::V02, Pack::V02Fx];

/// Every pack the launcher knows, picker entries and session parts (history names, scene tables).
pub const EVERY: [Pack; 18] = [
    Pack::V02,
    Pack::V02Drive,
    Pack::V02DriveFast,
    Pack::V02DriveCity,
    Pack::V02Fx,
    Pack::V02Combat,
    Pack::V02NightFlight,
    Pack::V02NightHighway,
    Pack::V02NightCity,
    Pack::V02NightFx,
    Pack::V02SkyDay,
    Pack::V02SkyNight,
    Pack::V01Full,
    Pack::V01Quick,
    Pack::MotionPan,
    Pack::MotionDolly,
    Pack::MotionFlight,
    Pack::Explosions,
];

impl Pack {
    /// The picker text.
    pub fn label(self) -> &'static str {
        match self {
            Pack::V02 => "Full benchmark v0.2",
            Pack::V02Drive => "Full benchmark v0.2: driving",
            Pack::V02DriveFast => "Full benchmark v0.2: fast highway drive",
            Pack::V02DriveCity => "Full benchmark v0.2: city drive",
            Pack::V02Fx => "Full benchmark v0.2: explosions",
            Pack::V02Combat => "Full benchmark v0.2: explosions (older pack)",
            Pack::V02NightFlight => "Night benchmark: flights",
            Pack::V02NightHighway => "Night benchmark: highway drive",
            Pack::V02NightCity => "Night benchmark: city drive",
            Pack::V02NightFx => "Night benchmark: explosions",
            Pack::V02SkyDay => "City skyline: day",
            Pack::V02SkyNight => "City skyline: night",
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
            Pack::V02DriveCity => "City drive",
            Pack::V02Fx => "Explosions",
            Pack::V02Combat => "Explosions (older pack)",
            Pack::V02NightFlight => "Night flights",
            Pack::V02NightHighway => "Night highway drive",
            Pack::V02NightCity => "Night city drive",
            Pack::V02NightFx => "Night explosions",
            Pack::V02SkyDay => "Skyline day",
            Pack::V02SkyNight => "Skyline night",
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
            Pack::V01Full => &["packs", "v01"],
            Pack::V01Quick => &["packs", "v01-quick"],
            Pack::MotionPan => &["packs", "test", "motion-pan"],
            Pack::MotionDolly => &["packs", "test", "motion-dolly"],
            Pack::MotionFlight => &["packs", "test", "motion-flight"],
            Pack::Explosions => &["packs", "v01-fx"],
            Pack::V02 => &["packs", "v02"],
            Pack::V02Drive => &["packs", "v02-drive"],
            Pack::V02DriveFast => &["packs", "v02-drive-fast"],
            Pack::V02DriveCity => &["packs", "v02-drive-city"],
            Pack::V02Fx => &["packs", "v02-explosions"],
            Pack::V02Combat => &["packs", "v02-combat"],
            Pack::V02NightFlight => &["packs", "v02-night-flight"],
            Pack::V02NightHighway => &["packs", "v02-night-highway-drive"],
            Pack::V02NightCity => &["packs", "v02-night-city-drive"],
            Pack::V02NightFx => &["packs", "v02-fx-combat-cam"],
            Pack::V02SkyDay => &["packs", "v02-sky-day-core"],
            Pack::V02SkyNight => &["packs", "v02-sky-night-core"],
        }
    }

    /// The pack id `pack-run.json` records (the folder name).
    pub fn pack_id(self) -> &'static str {
        match self {
            Pack::V01Full => "v01",
            Pack::V01Quick => "v01-quick",
            Pack::MotionPan => "motion-pan",
            Pack::MotionDolly => "motion-dolly",
            Pack::MotionFlight => "motion-flight",
            Pack::Explosions => "v01-fx",
            p => p.dir_parts()[1],
        }
    }

    /// The approved probe step passed as `--probe`.
    pub fn probe(self) -> &'static str {
        match self {
            Pack::V02 | Pack::V02NightFlight | Pack::V02SkyDay | Pack::V02SkyNight | Pack::V01Full | Pack::V01Quick => "v01",
            Pack::Explosions => "vs-fx",
            // G1-G3: the combat scenes (gunfire, burning cars, explosions).
            Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx => "vs-combat",
            Pack::V02Drive | Pack::V02DriveFast | Pack::V02DriveCity | Pack::V02NightHighway | Pack::V02NightCity => "vs-drive",
            Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight => "vs-motion",
        }
    }

    /// `--max-wall-minutes`: the launch's wall time cap (the longest recorded v0.2 launch,
    /// the flights with the game start, took about 12 minutes).
    pub fn max_wall_minutes(self) -> u32 {
        match self {
            Pack::V01Full => 60,
            Pack::V01Quick => 30,
            Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight => 20,
            Pack::Explosions => 40,
            _ => 30,
        }
    }

    /// Passes `--fx` (the explosions packs).
    pub fn is_fx(self) -> bool {
        matches!(self, Pack::Explosions | Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx)
    }

    /// Passes `--spawn` (the drives spawn one sedan; the explosions packs spawn the cars).
    pub fn is_spawn(self) -> bool {
        self.is_drive() || matches!(self, Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx)
    }

    /// Scene names for the overlay, from this table only (SECUI-7): the child
    /// never names a scene. Index 0 is scene 1, in the pack's `order`. Beyond
    /// the table the overlay shows no name.
    pub fn scene_names(self) -> &'static [&'static str] {
        match self {
            Pack::V02 => &["sanity-spin", "flight-hwy", "flight-city-entry", "flight-low-square"],
            Pack::V02Drive | Pack::V02NightHighway => &["drive"],
            Pack::V02DriveFast => &["drive-highway-fast"],
            Pack::V02DriveCity | Pack::V02NightCity => &["drive-city"],
            Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx => &["combat"],
            Pack::V02NightFlight => &["sanity-spin", "flight-hwy", "flight-city-entry"],
            Pack::V02SkyDay => &["sanity-spin", "city-pan-1", "city-pan-3", "city-telephoto"],
            Pack::V02SkyNight => &["sanity-spin", "night-pan-1", "night-pan-3", "night-city-telephoto"],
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
            Pack::V02 => "One quick check that the game renders, then everything moving: fast flights through busy areas, driving in traffic and explosions. The score you can share and compare. About 11 to 12 minutes.",
            Pack::V01Full => "Every scene, in order. Gives the score you can share and compare. About 25 minutes.",
            Pack::V02Drive | Pack::V02DriveFast | Pack::V02DriveCity | Pack::V02Fx | Pack::V02Combat => "Part of the Full benchmark.",
            Pack::V02NightFlight | Pack::V02NightHighway | Pack::V02NightCity | Pack::V02NightFx => "Part of the Night benchmark.",
            Pack::V02SkyDay | Pack::V02SkyNight => "Part of the City skyline benchmark.",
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

    /// OL1: a drive part (it owns one seated-vehicle scene of the plan; OL2: up to
    /// [`ONE_LAUNCH_MAX_DRIVES`] per launch).
    pub fn is_drive(self) -> bool {
        matches!(self, Pack::V02Drive | Pack::V02DriveFast | Pack::V02DriveCity | Pack::V02NightHighway | Pack::V02NightCity)
    }

    /// uiwire item 2: a pack the launcher may start: the parts of the offered choices. The
    /// legacy v0.1, v0.1 explosions (`v01-fx`), motion and 0.1.0 explosions (`v02-combat`)
    /// packs are History names only, and every launch argument builder refuses them.
    pub fn launchable(self) -> bool {
        matches!(
            self,
            Pack::V02
                | Pack::V02Drive
                | Pack::V02DriveFast
                | Pack::V02DriveCity
                | Pack::V02Fx
                | Pack::V02NightFlight
                | Pack::V02NightHighway
                | Pack::V02NightCity
                | Pack::V02NightFx
                | Pack::V02SkyDay
                | Pack::V02SkyNight
        )
    }
}

/// What one press of Start runs: the picker's choices, in the picker's order. Standard,
/// Extended, Night and City skyline are the v0.2 benchmark card; Explosions only is its own card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Standard,
    Extended,
    Night,
    Skyline,
    ExplosionsOnly,
}

/// Every choice, in the picker's order (Standard is the default).
pub const CHOICES: [Choice; 5] = [Choice::Standard, Choice::Extended, Choice::Night, Choice::Skyline, Choice::ExplosionsOnly];
/// The choices of the v0.2 benchmark card, in the order of its selector.
pub const BENCH_CHOICES: [Choice; 4] = [Choice::Standard, Choice::Extended, Choice::Night, Choice::Skyline];

impl Choice {
    /// The selector text.
    pub fn name(self) -> &'static str {
        match self {
            Choice::Standard => "Standard",
            Choice::Extended => "Extended",
            Choice::Night => "Night",
            Choice::Skyline => "City skyline",
            Choice::ExplosionsOnly => "Explosions only",
        }
    }

    /// The test name on the card, the Running view and Results.
    pub fn title(self) -> &'static str {
        match self {
            Choice::Standard => "Standard benchmark",
            Choice::Extended => "Extended benchmark",
            Choice::Night => "Night benchmark",
            Choice::Skyline => "City skyline",
            Choice::ExplosionsOnly => "Explosions only",
        }
    }

    /// 0.1.4: the test word the benchmark records (`--bench`, the share file's `session.test`).
    pub fn test_word(self) -> &'static str {
        match self {
            Choice::Standard => "standard",
            Choice::Extended => "extended",
            Choice::Night => "night",
            Choice::Skyline => "skyline",
            Choice::ExplosionsOnly => "explosions",
        }
    }

    /// Whether the Include Explosions box adds a part to this choice.
    pub fn has_explosions_part(self) -> bool {
        !matches!(self, Choice::Skyline)
    }

    /// The parts one press of Start runs, in order, as one session: one game launch
    /// ([`one_launch`] allows every choice; one launch per part only when the runner
    /// refuses the chain). The explosions part comes last and only when `explosions`
    /// (the opt-in box) is ticked.
    pub fn parts(self, explosions: bool) -> Vec<Pack> {
        let (mut v, fx) = match self {
            Choice::Standard => (vec![Pack::V02, Pack::V02Drive], Some(Pack::V02Fx)),
            Choice::Extended => (vec![Pack::V02, Pack::V02Drive, Pack::V02DriveFast, Pack::V02DriveCity], Some(Pack::V02Fx)),
            Choice::Night => (vec![Pack::V02NightFlight, Pack::V02NightHighway, Pack::V02NightCity], Some(Pack::V02NightFx)),
            Choice::Skyline => (vec![Pack::V02SkyDay, Pack::V02SkyNight], None),
            Choice::ExplosionsOnly => return vec![Pack::V02Fx],
        };
        if let (true, Some(f)) = (explosions, fx) {
            v.push(f);
        }
        v
    }

    /// What the choice runs, in plain words (no path, no scene story).
    pub fn about(self, explosions: bool) -> &'static str {
        match (self, explosions) {
            (Choice::Standard, true) => "Flights, driving and explosions in one game launch. The score you can share and compare.",
            (Choice::Standard, false) => "Flights and driving in one game launch. The score you can share and compare.",
            (Choice::Extended, true) => "Every flight, three drives and explosions in one game launch. The score you can share and compare.",
            (Choice::Extended, false) => "Every flight and three drives in one game launch. The score you can share and compare.",
            (Choice::Night, true) => "Flights, two drives and explosions, all at night, in one game launch. Compares with other Night runs.",
            (Choice::Night, false) => "Flights and two drives, all at night, in one game launch. Compares with other Night runs.",
            (Choice::Skyline, _) => "Slow camera moves over the city, by day and by night, in one game launch. Compares with other City skyline runs.",
            (Choice::ExplosionsOnly, _) => "Explosions, gunfire and burning cars in one scene and one game launch. Opt-in, and some builds crash in it.",
        }
    }

    /// An honest wall-time estimate of the one game launch: one game start (about 3.5 minutes
    /// with the world load and the exit) plus each part's scenes (their settle and window times
    /// from the pack timelines, plus teleport, streaming and teardown). 0.1.3: corrected from
    /// live 0.1.2 runs, Start click to results page: Extended with explosions 14.9 minutes,
    /// Night with explosions 11.6, City skyline 17.0 (the explosions part adds about 2).
    /// 0.1.5: Standard from a live 0.1.5 run: with explosions 12.1 minutes (RUN_START to
    /// RUN_END 728 s), so about 12, and about 10.5 without (shown 11, rounded up); it had
    /// Extended's 15/13, although Extended has two drives more.
    /// [`Choice::duration`] as minutes. (0.1.5: the running ETA comes from `crate::eta`, whose
    /// scene table gives the same lengths.)
    pub fn minutes(self, explosions: bool) -> u32 {
        match (self, explosions) {
            (Choice::Standard, true) => 12,
            (Choice::Standard, false) => 11,
            (Choice::Extended, true) => 15,
            (Choice::Extended, false) => 13,
            (Choice::Night, true) => 12,
            (Choice::Night, false) => 10,
            (Choice::Skyline, _) => 17,
            (Choice::ExplosionsOnly, _) => 5,
        }
    }

    pub fn duration(self, explosions: bool) -> &'static str {
        match (self, explosions) {
            (Choice::Standard, true) => "About 12 minutes",
            (Choice::Standard, false) => "About 11 minutes",
            (Choice::Extended, true) => "About 15 minutes",
            (Choice::Extended, false) => "About 13 minutes",
            (Choice::Night, true) => "About 12 minutes",
            (Choice::Night, false) => "About 10 minutes",
            (Choice::Skyline, _) => "About 17 minutes",
            (Choice::ExplosionsOnly, _) => "About 5 minutes",
        }
    }
}

/// OL1/OL2: whether these parts can run in ONE game launch (`--session ...`): 2 to
/// [`ONE_LAUNCH_MAX_PARTS`] launchable parts, none twice, the camera parts first, then at most
/// [`ONE_LAUNCH_MAX_DRIVES`] drives, then the explosions part last if present (the plugin
/// allows the fx scene only in the plan's last scene and resets after every drive that is
/// not last). Every offered choice qualifies: Standard, Extended, Night and City skyline,
/// with or without the explosions part. A session the runner still refuses (SESSION_CHAIN)
/// falls back to one launch per part.
pub fn one_launch(parts: &[Pack]) -> bool {
    // 0 camera parts, 1 drives, 2 the explosions part: never decreasing along the session.
    let rank = |p: &Pack| if p.is_fx() { 2 } else if p.is_drive() { 1 } else { 0 };
    MBENCH_HAS_ONE_LAUNCH
        && (2..=ONE_LAUNCH_MAX_PARTS).contains(&parts.len())
        && parts.iter().all(|p| p.launchable())
        && parts.iter().filter(|p| p.is_drive()).count() <= ONE_LAUNCH_MAX_DRIVES
        && parts.iter().filter(|p| p.is_fx()).count() <= 1
        && parts.windows(2).all(|w| rank(&w[0]) <= rank(&w[1]))
        && parts.iter().enumerate().all(|(i, p)| !parts[..i].contains(p))
}

/// OL2: the probe step of a one-launch session: the parts' own step when they all share
/// one (City skyline: `v01`, so the launch gets no spawn or fx natives at all), else the
/// union step [`ONE_LAUNCH_PROBE`]. Each part compiles under either to the records and pack
/// hash of its own step (tested in `mbench-pack`).
pub fn session_probe(parts: &[Pack]) -> &'static str {
    match parts.split_first() {
        Some((f, rest)) if rest.iter().all(|p| p.probe() == f.probe()) => f.probe(),
        _ => ONE_LAUNCH_PROBE,
    }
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

/// OL1/OL2: the argument vector of a one-launch session. Exactly:
/// `pack run --session <dir> <dir> ... --probe <session_probe> --max-launches 1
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
    v.extend(["--probe".into(), session_probe(parts).into(), "--max-launches".into(), "1".into(), "--max-wall-minutes".into(), wall.to_string().into()]);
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

/// 0.1.4: the benchmark one press of Start belongs to, passed to every scored launch
/// of it: the launcher's random id (so the launches of a benchmark run one launch per
/// part share it), the test word, whether the explosions part is included and, for one
/// launch of a benchmark run one launch per part, its `(part, of)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bench {
    pub id: String,
    pub test: &'static str,
    pub explosions: bool,
    pub part: Option<(u8, u8)>,
}

impl Bench {
    /// A new benchmark of `choice` with the parts `parts` (a fresh random id).
    pub fn new(choice: Choice, parts: &[Pack]) -> Bench {
        Bench { id: mbench_score::share::new_submission_id(), test: choice.test_word(), explosions: parts.iter().any(|p| p.is_fx()), part: None }
    }
}

/// `--bench <test> [--bench-explosions] --bench-id <id> [--bench-part <n> --bench-of <m>]`
/// (only a build that knows the flags gets them; an id that is not 32 lowercase hex, or a
/// place outside `1 <= part <= of <= 8`, gives nothing).
pub fn bench_args(b: Option<&Bench>) -> Vec<OsString> {
    let Some(b) = b.filter(|b| MBENCH_HAS_BENCH_FLAG && mbench_score::share::session_id_ok(&b.id) && mbench_score::share::session_test_ok(b.test)) else { return Vec::new() };
    if b.part.is_some_and(|(n, m)| !(1..=8).contains(&m) || !(1..=m).contains(&n)) {
        return Vec::new();
    }
    let mut v: Vec<OsString> = vec!["--bench".into(), b.test.into()];
    if b.explosions {
        v.push("--bench-explosions".into());
    }
    v.extend(["--bench-id".into(), b.id.clone().into()]);
    if let Some((n, m)) = b.part {
        v.extend(["--bench-part".into(), n.to_string().into(), "--bench-of".into(), m.to_string().into()]);
    }
    v
}

/// 0.1.4: the test word and explosions flag of a benchmark saved before 0.1.4, from its
/// declared pack ids (`session.json`): a launcher choice only when the list is exactly that
/// choice's parts (with or without its explosions part), else `custom`.
pub fn infer_test(pack_ids: &[String]) -> (String, bool) {
    for c in CHOICES {
        for fx in [false, true] {
            let parts = c.parts(fx);
            if parts.iter().map(|p| p.pack_id()).eq(pack_ids.iter().map(String::as_str)) {
                return (c.test_word().to_string(), parts.iter().any(|p| p.is_fx()));
            }
        }
    }
    ("custom".to_string(), pack_ids.iter().any(|id| EVERY.iter().any(|p| p.is_fx() && p.pack_id() == id)))
}

/// Maps a raw scene table name to a short display name (plain, no spoilers):
/// "combat" reads "Close explosions", an unknown key "Scene N". 0.1.3: here (beside
/// the scene table) so the running screen, the overlay and the notes share it.
pub fn scene_plain(raw: &str, index: u32) -> String {
    let key: String = raw.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    let name = match key.as_str() {
        "sanity-spin" | "check" => "Check",
        "flight-hwy" | "flight-highway" => "Flight 1",
        "flight-city-entry" => "Flight 2",
        "flight-low-square" => "Flight 3",
        "drive" => "Drive",
        "drive-highway-fast" => "Fast drive",
        "drive-city" => "City drive",
        "combat" | "fx-port" | "close-explosions" => "Close explosions",
        "city-pan-1" => "City 1",
        "city-pan-3" => "City 2",
        "city-telephoto" => "City 3",
        "night-pan-1" => "Night city 1",
        "night-pan-3" => "Night city 2",
        "night-city-telephoto" => "Night city 3",
        "vista-static" => "Vista",
        "vista-spin" => "Spin",
        "town-dolly" => "Town",
        "road-flight" => "Road",
        "city-traffic" => "City traffic",
        "city-heavy" => "City heavy",
        "pan" | "dolly" | "flight" => {
            return match key.as_str() {
                "pan" => "Pan".to_string(),
                "dolly" => "Dolly".to_string(),
                _ => "Flight".to_string(),
            }
        }
        _ => return format!("Scene {}", index + 1),
    };
    name.to_string()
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

/// Quick mode: `--quick` for a launchable pack. Since 0.1.1 the launcher passes it only for
/// the unmeasured shader warm-up launch; every scored part runs in full (`--quick` stays a
/// command-line option of `mbench pack run`).
pub fn quick_args(quick: bool, pack: Pack) -> Vec<OsString> {
    if quick && pack.launchable() {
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

/// The `mbench.exe` this launcher starts, from its own app root
/// ([`mbench_sweep::paths::try_app_root`], the same resolution as the launcher's
/// `repo_root`) by [`mbench_exe_in`]. Fixed; no override.
pub fn mbench_exe_for() -> Option<PathBuf> {
    mbench_exe_in(mbench_sweep::paths::try_app_root().as_ref())
}

/// The runner for an app root, by fixed names only and only inside the
/// program's own folder:
/// - [`RootShape::App`](mbench_sweep::paths::RootShape::App): `<launcher dir>\app\mbench.exe`
///   (it wins over a stale `mbench.exe` beside the launcher);
/// - [`RootShape::Own`](mbench_sweep::paths::RootShape::Own): `mbench.exe` in the launcher's own
///   folder (the flat 0.1.0 layout);
/// - [`RootShape::Checkout`](mbench_sweep::paths::RootShape::Checkout): `mbench.exe` beside the
///   launcher in `target\release` or `target\debug`, else the checkout's
///   `target\release\mbench.exe`. This is the only shape that allows `target\release`.
///
/// No root (the app files are missing): no runner path at all. Every candidate
/// must be a plain file (no link or reparse point). No PATH, working directory,
/// parent folder, registry or environment lookup.
pub fn mbench_exe_in(root: Option<&mbench_sweep::paths::AppRoot>) -> Option<PathBuf> {
    use mbench_sweep::paths::RootShape;
    let r = root?;
    let cands: Vec<PathBuf> = match r.shape() {
        RootShape::App | RootShape::Own => vec![r.root().join("mbench.exe")],
        RootShape::Checkout => vec![r.exe_dir().join("mbench.exe"), r.root().join("target").join("release").join("mbench.exe")],
    };
    cands.into_iter().find(|p| mbench_detect::fsread::is_plain_file(p))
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
    fn choices_chain_their_parts_with_the_explosions_part_last_and_optional() {
        use Pack::*;
        assert_eq!(Choice::Standard.parts(true), [V02, V02Drive, V02Fx]);
        assert_eq!(Choice::Standard.parts(false), [V02, V02Drive]);
        assert_eq!(Choice::Extended.parts(true), [V02, V02Drive, V02DriveFast, V02DriveCity, V02Fx]);
        assert_eq!(Choice::Extended.parts(false), [V02, V02Drive, V02DriveFast, V02DriveCity]);
        assert_eq!(Choice::Night.parts(true), [V02NightFlight, V02NightHighway, V02NightCity, V02NightFx]);
        assert_eq!(Choice::Night.parts(false), [V02NightFlight, V02NightHighway, V02NightCity]);
        assert_eq!(Choice::Skyline.parts(true), [V02SkyDay, V02SkyNight], "no explosions part");
        assert_eq!(Choice::Skyline.parts(false), [V02SkyDay, V02SkyNight]);
        assert_eq!(Choice::ExplosionsOnly.parts(false), [V02Fx]);
        assert_eq!(CHOICES.map(|c| c.name()), ["Standard", "Extended", "Night", "City skyline", "Explosions only"]);
        for c in CHOICES {
            for fx in [false, true] {
                let parts = c.parts(fx);
                assert!(parts.iter().all(|p| p.launchable() && p.supported()), "{c:?}");
                // Only the last part may carry the plan's fx scene.
                assert!(parts.iter().rev().skip(1).all(|p| !p.is_fx()), "{c:?}");
                assert!(c.duration(fx).starts_with("About ") && c.about(fx).is_ascii() && !c.about(fx).contains('/'));
            }
        }
        // `--quick` only for a launchable pack (the warm-up); never for a History-only pack.
        assert_eq!(s(quick_args(true, Pack::V02NightFlight)), ["--quick"]);
        assert!(quick_args(true, Pack::V01Full).is_empty() && quick_args(true, Pack::V02Combat).is_empty() && quick_args(false, Pack::V02).is_empty());
        let repo = Path::new(r"C:\r");
        let s = |p: Pack| argv(p, repo, false, true).unwrap().iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let (d, f, v) = (s(Pack::V02Drive), s(Pack::V02Fx), s(Pack::V02));
        assert!(d.contains(&"--spawn".to_string()) && !d.contains(&"--fx".to_string()) && d.contains(&"vs-drive".to_string()));
        assert!(f.contains(&"--fx".to_string()) && f.contains(&"--spawn".to_string()) && f.contains(&"vs-combat".to_string()));
        assert!(!v.contains(&"--spawn".to_string()) && !v.contains(&"--fx".to_string()));
        assert_eq!(argv(Pack::V02Fx, repo, false, false), Err(ArgsErr::FxNotOptedIn));
        assert_eq!(argv(Pack::V02NightFx, repo, false, false), Err(ArgsErr::FxNotOptedIn));
    }

    /// 0.1.3 fault: the estimates were too high against live runs (Extended with
    /// explosions took 14.9 minutes, shown 20; Night 11.6, shown 15; City skyline 17.0,
    /// shown 18). The shown values follow the measurements.
    #[test]
    fn durations_follow_the_live_runs() {
        let want = [
            (Choice::Standard, true, "About 12 minutes"),
            (Choice::Standard, false, "About 11 minutes"),
            (Choice::Extended, true, "About 15 minutes"),
            (Choice::Extended, false, "About 13 minutes"),
            (Choice::Night, true, "About 12 minutes"),
            (Choice::Night, false, "About 10 minutes"),
            (Choice::Skyline, true, "About 17 minutes"),
            (Choice::Skyline, false, "About 17 minutes"),
            (Choice::ExplosionsOnly, true, "About 5 minutes"),
        ];
        for (c, fx, d) in want {
            assert_eq!(c.duration(fx), d, "{c:?} {fx}");
            assert_eq!(format!("About {} minutes", c.minutes(fx)), d, "the ETA plan matches the shown estimate");
        }
    }

    /// 0.1.4: the benchmark flags carry the choice's test word, the explosions flag, the
    /// launcher's id and (one launch per part) the place; a bad id or place gives nothing.
    #[test]
    fn bench_args_name_the_benchmark() {
        let s = |v: Vec<OsString>| v.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(CHOICES.map(|c| c.test_word()), ["standard", "extended", "night", "skyline", "explosions"]);
        assert!(CHOICES.iter().all(|c| mbench_score::share::session_test_ok(c.test_word())));
        let b = Bench::new(Choice::Night, &Choice::Night.parts(true));
        assert!(mbench_score::share::session_id_ok(&b.id) && b.explosions && b.part.is_none());
        assert!(!Bench::new(Choice::Skyline, &Choice::Skyline.parts(true)).explosions);
        assert!(Bench::new(Choice::ExplosionsOnly, &Choice::ExplosionsOnly.parts(false)).explosions);
        assert_eq!(s(bench_args(Some(&b))), ["--bench", "night", "--bench-explosions", "--bench-id", b.id.as_str()]);
        let one = Bench { part: Some((2, 3)), explosions: false, ..b.clone() };
        assert_eq!(s(bench_args(Some(&one))), ["--bench", "night", "--bench-id", b.id.as_str(), "--bench-part", "2", "--bench-of", "3"]);
        assert!(bench_args(None).is_empty());
        for bad in [Bench { id: "x".into(), ..b.clone() }, Bench { id: b.id.to_uppercase(), ..b.clone() }, Bench { part: Some((4, 3)), ..b.clone() }, Bench { part: Some((1, 9)), ..b.clone() }, Bench { test: "full", ..b.clone() }] {
            assert!(bench_args(Some(&bad)).is_empty(), "{bad:?}");
        }
    }

    /// 0.1.4: an old benchmark's test word comes from its exact part list.
    #[test]
    fn old_benchmarks_get_their_test_word_from_the_part_list() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(infer_test(&ids(&["v02", "v02-drive"])), ("standard".into(), false));
        let ext: Vec<String> = Choice::Extended.parts(true).iter().map(|p| p.pack_id().to_string()).collect();
        assert_eq!(infer_test(&ext), ("extended".into(), true));
        let night: Vec<String> = Choice::Night.parts(false).iter().map(|p| p.pack_id().to_string()).collect();
        assert_eq!(infer_test(&night), ("night".into(), false));
        let sky: Vec<String> = Choice::Skyline.parts(false).iter().map(|p| p.pack_id().to_string()).collect();
        assert_eq!(infer_test(&sky), ("skyline".into(), false));
        // The 0.1.0 explosions pack, another order, or an unknown pack: custom.
        assert_eq!(infer_test(&ids(&["v02", "v02-drive", "v02-combat"])), ("custom".into(), true));
        assert_eq!(infer_test(&ids(&["v02-drive", "v02"])), ("custom".into(), false));
        assert_eq!(infer_test(&ids(&["x"])), ("custom".into(), false));
    }

    use super::*;

    /// OL2: every offered choice, with and without the explosions part, is ONE
    /// `pack run --session ... --max-launches 1` command (never shortened); the order rules
    /// (camera parts, then drives, then the explosions part last), the drive cap and the
    /// part cap still refuse.
    #[test]
    fn ol2_every_choice_is_one_launch_and_the_order_rules_hold() {
        use Pack::*;
        for c in BENCH_CHOICES {
            for fx in [false, true] {
                assert!(one_launch(&c.parts(fx)), "{c:?} fx={fx}");
            }
        }
        assert!(!one_launch(&Choice::ExplosionsOnly.parts(true)), "one pack: a plain launch, no session");
        assert!(!one_launch(&[V02]) && !one_launch(&[V01Quick, V02Drive]));
        assert!(!one_launch(&[V02, V02Fx, V02Drive]), "explosions last");
        assert!(!one_launch(&[V02, V02Fx, V02NightFx]), "one explosions part");
        assert!(!one_launch(&[V02Drive, V02]), "camera parts before the drives");
        assert!(!one_launch(&[V02, V02Drive, V02SkyDay]), "camera parts before the drives");
        assert!(!one_launch(&[V02, V02]));
        assert!(!one_launch(&[V02, V02Drive, V02Combat]), "never the 0.1.0 explosions pack");
        // Two, three and four drives share a launch; five do not (the plugin's seat cap).
        assert!(one_launch(&[V02, V02Drive, V02DriveFast]));
        assert!(one_launch(&[V02, V02Drive, V02DriveFast, V02DriveCity]));
        assert!(one_launch(&[V02, V02Drive, V02DriveFast, V02DriveCity, V02NightHighway, V02Fx]));
        assert!(!one_launch(&[V02, V02Drive, V02DriveFast, V02DriveCity, V02NightHighway, V02NightCity]));
        assert!(!one_launch(&[V02Drive, V02DriveFast, V02DriveCity, V02NightHighway, V02NightCity]));
        let repo = Path::new(r"C:\r");
        let line = |c: Choice, fx: bool, pm: bool| s(argv_session(&c.parts(fx), repo, pm, fx, Setup::default()).unwrap().unwrap());
        let head = |dirs: &[&str], probe: &str, wall: &str, tail: &[&str]| -> Vec<String> {
            let mut v: Vec<String> = ["pack", "run", "--session"].map(String::from).to_vec();
            v.extend(dirs.iter().map(|d| format!(r"C:\r\packs\{d}")));
            v.extend(["--probe", probe, "--max-launches", "1", "--max-wall-minutes", wall].map(String::from));
            v.extend(tail.iter().map(|t| t.to_string()));
            v
        };
        let cases: [(Choice, bool, Vec<String>); 8] = [
            (Choice::Standard, true, head(&["v02", "v02-drive", "v02-explosions"], "vs-full", "90", &["--presentmon", "--fx", "--spawn"])),
            (Choice::Standard, false, head(&["v02", "v02-drive"], "vs-full", "60", &["--presentmon", "--spawn"])),
            (Choice::Extended, true, head(&["v02", "v02-drive", "v02-drive-fast", "v02-drive-city", "v02-explosions"], "vs-full", "150", &["--presentmon", "--fx", "--spawn"])),
            (Choice::Extended, false, head(&["v02", "v02-drive", "v02-drive-fast", "v02-drive-city"], "vs-full", "120", &["--presentmon", "--spawn"])),
            (Choice::Night, true, head(&["v02-night-flight", "v02-night-highway-drive", "v02-night-city-drive", "v02-fx-combat-cam"], "vs-full", "120", &["--presentmon", "--fx", "--spawn"])),
            (Choice::Night, false, head(&["v02-night-flight", "v02-night-highway-drive", "v02-night-city-drive"], "vs-full", "90", &["--presentmon", "--spawn"])),
            (Choice::Skyline, true, head(&["v02-sky-day-core", "v02-sky-night-core"], "v01", "60", &["--presentmon"])),
            (Choice::Skyline, false, head(&["v02-sky-day-core", "v02-sky-night-core"], "v01", "60", &["--presentmon"])),
        ];
        for (c, fx, want) in cases {
            let v = line(c, fx, true);
            assert_eq!(v[..want.len()], want[..], "{c:?} fx={fx}");
            assert_eq!(v.iter().filter(|a| *a == "--session").count(), 1);
            assert!(!v.contains(&"--quick".to_string()) && !v.contains(&"--pack".to_string()), "{c:?} fx={fx}");
        }
        assert_eq!(session_probe(&Choice::Skyline.parts(false)), "v01");
        assert_eq!(session_probe(&Choice::Night.parts(false)), ONE_LAUNCH_PROBE);
        assert_eq!(argv_session(&Choice::Standard.parts(true), repo, false, false, Setup::default()), Some(Err(ArgsErr::FxNotOptedIn)));
        assert_eq!(argv_session(&Choice::Night.parts(true), repo, false, false, Setup::default()), Some(Err(ArgsErr::FxNotOptedIn)));
        assert_eq!(argv_session(&Choice::ExplosionsOnly.parts(true), repo, false, true, Setup::default()), None);
        assert_eq!(ONE_LAUNCH_MAX_DRIVES, 4);
        // Every text says one game launch.
        for c in CHOICES {
            for fx in [false, true] {
                assert!(c.about(fx).contains("one game launch") && !c.about(fx).contains("per part") && !c.about(fx).contains("each."), "{c:?}");
            }
        }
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
                        Pack::V02DriveCity => (r"C:\r\packs\v02-drive-city", "vs-drive", "30"),
                        Pack::V02Fx => (r"C:\r\packs\v02-explosions", "vs-combat", "30"),
                        Pack::V02NightFlight => (r"C:\r\packs\v02-night-flight", "v01", "30"),
                        Pack::V02NightHighway => (r"C:\r\packs\v02-night-highway-drive", "vs-drive", "30"),
                        Pack::V02NightCity => (r"C:\r\packs\v02-night-city-drive", "vs-drive", "30"),
                        Pack::V02NightFx => (r"C:\r\packs\v02-fx-combat-cam", "vs-combat", "30"),
                        Pack::V02SkyDay => (r"C:\r\packs\v02-sky-day-core", "v01", "30"),
                        Pack::V02SkyNight => (r"C:\r\packs\v02-sky-night-core", "v01", "30"),
                        Pack::V02Combat | Pack::V01Full | Pack::V01Quick | Pack::MotionPan | Pack::MotionDolly | Pack::MotionFlight | Pack::Explosions => unreachable!("legacy"),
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
        for p in EVERY {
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
        for old in [Pack::V02Combat, Pack::V01Full, Pack::V01Quick, Pack::MotionPan, Pack::MotionDolly, Pack::MotionFlight, Pack::Explosions] {
            assert!(offered_with(true, |p| p == old).is_empty(), "{old:?}");
            assert!(!old.launchable() && argv_setup(old, Path::new(r"C:\r"), true, true, Setup::default()) == Err(ArgsErr::Legacy), "{old:?}");
            assert!(argv_session(&[Pack::V02, old], Path::new(r"C:\r"), true, true, Setup::default()).is_none(), "{old:?}");
        }
        assert_eq!(offered_with(true, |p| p == Pack::V02Fx), vec![Pack::V02Fx]);
        assert_eq!(offered_with(false, |p| p == Pack::V02Fx), Vec::new());
        assert_eq!(Pack::V02Fx.dir_parts(), &["packs", "v02-explosions"]);
        assert!(offered_with(true, |_| false).is_empty());
    }

    /// The repo's `packs` folder and its ship list (`packs/ship-list.txt`, read by
    /// `tools/release/make-release.ps1`).
    fn packs_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("packs")
    }

    fn ship_list() -> Vec<String> {
        let t = std::fs::read_to_string(packs_root().join("ship-list.txt")).expect("packs/ship-list.txt");
        t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
    }

    fn pack_toml(p: Pack) -> String {
        std::fs::read_to_string(p.dir(&packs_root().join("..")).join("pack.toml")).unwrap_or_default()
    }

    /// Item I: the release zip ships exactly the packs the launcher can start (plus the pack
    /// data licence); every listed entry exists; nothing is listed twice.
    #[test]
    fn ship_list_is_exactly_the_launchable_packs_and_every_entry_exists() {
        let list = ship_list();
        let mut seen = std::collections::BTreeSet::new();
        for e in &list {
            assert!(seen.insert(e.clone()), "listed twice: {e}");
            assert!(!e.contains(['/', '\\', ' ']) && e != "." && e != "..", "one plain name per line: {e:?}");
            let path = packs_root().join(e);
            assert!(path.is_dir() || path.is_file(), "listed entry missing: {e}");
            if path.is_dir() {
                assert!(path.join("pack.toml").is_file() && path.join("anchors.toml").is_file() && path.join("license").is_file(), "not a pack folder: {e}");
                assert!(EVERY.iter().any(|p| p.launchable() && p.pack_id() == e), "listed pack the launcher cannot start: {e}");
            }
        }
        assert!(list.iter().any(|e| e == "LICENSE"), "the pack data licence ships");
        for p in EVERY.into_iter().filter(|p| p.launchable()) {
            assert_eq!(p.dir_parts().len(), 2, "{p:?}");
            assert!(list.iter().any(|e| e == p.pack_id()), "launchable pack not shipped: {p:?}");
        }
        for c in CHOICES {
            for fx in [false, true] {
                assert!(c.parts(fx).iter().all(|p| list.iter().any(|e| e == p.pack_id())), "{c:?}");
            }
        }
    }

    /// Item G: each launchable pack's id is its folder name, the overlay scene table is the
    /// pack's `order`, and the launcher's probe step and `--fx`/`--spawn` follow the pack: an
    /// fx opt-in pack runs under vs-combat with both flags, a pack with a drive route under
    /// vs-drive with `--spawn`, every other pack under v01 with neither.
    #[test]
    fn launchable_packs_match_their_pack_files() {
        for p in EVERY.into_iter().filter(|p| p.launchable()) {
            let t = pack_toml(p);
            assert!(t.contains(&format!("id = \"{}\"\n", p.pack_id())), "{p:?}: pack id");
            let order_line = t.lines().find(|l| l.starts_with("order")).unwrap_or_else(|| panic!("{p:?}: order"));
            let order: Vec<&str> = order_line.split('"').skip(1).step_by(2).collect();
            assert_eq!(order, p.scene_names(), "{p:?}: scene table");
            let fx = t.lines().any(|l| l.trim() == "fx_opt_in = true");
            let drive = t.lines().any(|l| l.starts_with("route = "));
            let (probe, is_fx, is_spawn) = if fx {
                ("vs-combat", true, true)
            } else if drive {
                ("vs-drive", false, true)
            } else {
                ("v01", false, false)
            };
            assert_eq!((p.probe(), p.is_fx(), p.is_spawn(), p.is_drive()), (probe, is_fx, is_spawn, drive), "{p:?}");
        }
    }

    #[test]
    fn scene_names_come_from_the_table() {
        assert_eq!(scene_name(Pack::MotionPan, 1), "pan");
        assert_eq!(scene_name(Pack::MotionPan, 2), "");
        assert_eq!(scene_name(Pack::V01Full, 0), "");
    }

    /// 0.1.1 one-program layout: the runner comes only from the launcher's own app root plus
    /// fixed names; `app\mbench.exe` wins over a stale flat one; the old layouts still work;
    /// `target\release\mbench.exe` only for a checkout root (I-1).
    #[test]
    fn runner_lookup_app_flat_checkout_and_refusals() {
        use mbench_sweep::paths::resolve_app_root;
        use mbench_testkit as tk;
        let t = tk::temp();
        let exe = |d: &Path| d.join("mbench.exe");
        let files = |d: &Path| {
            tk::mkdir(d, "packs");
            tk::put(d, "tools/run-test.ps1", b"# test");
        };
        let runner = |d: &Path| mbench_exe_in(resolve_app_root(d).as_ref());
        // One-program layout.
        let top = t.path().join("MedusaBench");
        tk::put(&top, "MedusaBench.exe", b"MZ");
        tk::put(&top, "app/mbench.exe", b"MZ");
        let root = top.join("app");
        files(&root);
        assert_eq!(runner(&top), Some(exe(&root)));
        // A stale 0.1.0 runner beside the launcher does not win.
        tk::put(&top, "mbench.exe", b"MZ old");
        assert_eq!(runner(&top), Some(exe(&root)));
        // Flat layout (no app folder).
        let flat = t.path().join("Flat");
        files(&flat);
        tk::put(&flat, "mbench.exe", b"MZ");
        assert_eq!(runner(&flat), Some(exe(&flat)));
        // Flat files but no runner beside them: nothing (never target\release of a non-checkout).
        let flat2 = t.path().join("Flat2");
        files(&flat2);
        tk::put(&flat2, "target/release/mbench.exe", b"MZ planted");
        assert_eq!(runner(&flat2), None);
        // Developer layout: the launcher in target\release or target\debug of a checkout.
        let repo = t.path().join("Repo");
        files(&repo);
        tk::put(&repo, "Cargo.toml", b"[workspace]\nmembers = []\n");
        let rel = repo.join("target").join("release");
        let dbg = repo.join("target").join("debug");
        tk::put(&rel, "mbench.exe", b"MZ");
        tk::mkdir(&repo, "target/debug");
        assert_eq!(runner(&rel), Some(exe(&rel)));
        assert_eq!(runner(&dbg), Some(exe(&rel)), "the checkout's release runner");
        tk::put(&dbg, "mbench.exe", b"MZ");
        assert_eq!(runner(&dbg), Some(exe(&dbg)), "the runner beside the launcher first");
        // The same checkout without the workspace marker: no root, no runner.
        tk::rmfile(&repo.join("Cargo.toml"));
        assert_eq!(runner(&rel), None);
        assert_eq!(runner(&dbg), None);
        // `app` is a file: not the one-program layout; the flat files beside it are used.
        let file_app = t.path().join("FileApp");
        tk::put(&file_app, "app", b"x");
        files(&file_app);
        tk::put(&file_app, "mbench.exe", b"MZ");
        assert_eq!(runner(&file_app), Some(exe(&file_app)));
        // `app\mbench.exe` is a folder: refused, nothing else there.
        let dir_exe = t.path().join("DirExe");
        tk::mkdir(&dir_exe, "app/mbench.exe");
        assert_eq!(runner(&dir_exe), None);
        // `app` is a junction to a real app folder: never followed.
        let linked = t.path().join("Linked");
        tk::mkdir(t.path(), "Linked");
        if tk::try_junction(&linked.join("app"), &root) {
            assert!(linked.join("app").join("mbench.exe").is_file(), "the junction resolves");
            assert_eq!(runner(&linked), None);
        } else {
            eprintln!("skipped: junction not created");
        }
        // No root, or a relative folder: nothing (never a path relative to the working directory).
        assert_eq!(mbench_exe_in(None), None);
        assert_eq!(runner(Path::new("MedusaBench")), None);
    }

    /// I-1 (0.1.1 security check): a launcher alone in a folder whose ancestors (1 to 6
    /// levels up) hold planted `packs`, `tools\run-test.ps1`, a workspace manifest and
    /// `target\release\mbench.exe` (and an `app` folder without its runner) gets no root
    /// and no runner path.
    #[test]
    fn launcher_alone_never_takes_a_planted_ancestor_runner() {
        use mbench_sweep::paths::resolve_app_root;
        use mbench_testkit as tk;
        let t = tk::temp();
        let plant = |d: &Path| {
            tk::mkdir(d, "packs");
            tk::put(d, "tools/run-test.ps1", b"# planted");
            tk::put(d, "Cargo.toml", b"[workspace]\n");
            tk::put(d, "target/release/mbench.exe", b"MZ planted");
            tk::put(d, "mbench.exe", b"MZ planted");
        };
        plant(t.path());
        let mut dir = t.path().to_path_buf();
        for k in 0..6 {
            dir = dir.join(format!("up{k}"));
            plant(&dir);
        }
        let prog = dir.join("Prog");
        tk::put(&prog, "MedusaBench.exe", b"MZ launcher");
        assert_eq!(resolve_app_root(&prog), None);
        assert_eq!(mbench_exe_in(resolve_app_root(&prog).as_ref()), None);
        // `app` present with its files but `app\mbench.exe` missing.
        tk::mkdir(&prog, "app/packs");
        tk::put(&prog, "app/tools/run-test.ps1", b"# test");
        assert_eq!(resolve_app_root(&prog), None);
        assert_eq!(mbench_exe_in(resolve_app_root(&prog).as_ref()), None);
        // Nothing outside Prog is ever named.
        tk::put(&prog, "app/mbench.exe", b"MZ runner");
        let r = resolve_app_root(&prog).expect("the real app folder");
        assert_eq!(mbench_exe_in(Some(&r)), Some(prog.join("app").join("mbench.exe")));
    }
}
