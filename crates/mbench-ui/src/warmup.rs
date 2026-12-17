// SPDX-License-Identifier: GPL-3.0-or-later
//! The shader warm-up run: one short unmeasured run before the timed ones, so first-run
//! shader building does not skew the score. Launcher-agnostic (the game is simply played
//! once); a launcher's own preload is an optional extra. Each timed run folder gets a small
//! marker, `warm` or `cold`; the warm-up run's own folder is marked `warmup-run` and is left
//! out of History and Results. Plain logic over names and folders.

use crate::args::Pack;
use std::path::Path;

/// The marker file inside a run folder.
pub const FILE: &str = "warm-state.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// A timed run that followed a warm-up run.
    Warm,
    /// A timed run with no warm-up run before it.
    Cold,
    /// The warm-up run itself: not a result.
    WarmupRun,
}

impl Mark {
    fn word(self) -> &'static str {
        match self {
            Mark::Warm => "warm",
            Mark::Cold => "cold",
            Mark::WarmupRun => "warmup-run",
        }
    }
}

/// The marker of a run folder (a missing or odd file gives `None`: an older run, never an error).
pub fn read(dir: &Path) -> Option<Mark> {
    let b = mbench_detect::fsread::read_capped(&dir.join(FILE), 64).ok()?;
    match std::str::from_utf8(&b).ok()?.trim() {
        "warm" => Some(Mark::Warm),
        "cold" => Some(Mark::Cold),
        "warmup-run" => Some(Mark::WarmupRun),
        _ => None,
    }
}

/// Write the marker; the tool never overwrites, so a folder keeps the first mark it got.
pub fn write(dir: &Path, m: Mark) -> bool {
    mbench_detect::out::write_new_file_in(dir, FILE, format!("{}\n", m.word()).as_bytes()).is_ok()
}

pub fn is_warmup_run(dir: &Path) -> bool {
    read(dir) == Some(Mark::WarmupRun)
}

/// The Details / Compare setup line for a run folder.
pub fn setup_line(dir: &Path) -> Option<(String, String)> {
    let v = match read(dir)? {
        Mark::Warm => "warm (an unmeasured warm-up run came first)",
        Mark::Cold => "cold (no warm-up run: first-run shader building may show)",
        Mark::WarmupRun => return None,
    };
    Some(("Shader warm-up".to_string(), v.to_string()))
}

/// The pack played unmeasured first: the first part of the benchmark that
/// follows (`next`), so the warm-up builds the shaders of the same family,
/// when that pack is on disk. Never the old v0.1 Quick pack; `None` means the
/// warm-up is skipped (the caller says so).
pub fn pick_pack(next: &[Pack], available: &[Pack]) -> Option<Pack> {
    next.first().copied().filter(|p| *p != Pack::V01Quick && available.contains(p))
}

/// The launch order with a warm-up: the warm-up pack, then the benchmark.
pub fn chain_with(warm: Pack, benchmark: &[Pack]) -> Vec<Pack> {
    let mut c = vec![warm];
    c.extend_from_slice(benchmark);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn marks_round_trip_and_never_overwrite() {
        let t = tk::temp();
        let d = tk::mkdir(t.path(), "run");
        assert_eq!(read(&d), None);
        assert!(write(&d, Mark::Cold));
        assert_eq!(read(&d), Some(Mark::Cold));
        assert!(!write(&d, Mark::Warm), "the first mark stays");
        assert_eq!(read(&d), Some(Mark::Cold));
    }

    #[test]
    fn warmup_run_folders_are_recognised_and_have_no_setup_line() {
        let t = tk::temp();
        let d = tk::mkdir(t.path(), "w");
        assert!(write(&d, Mark::WarmupRun));
        assert!(is_warmup_run(&d));
        assert_eq!(setup_line(&d), None);
        let timed = tk::mkdir(t.path(), "t");
        assert!(!is_warmup_run(&timed), "an older run with no marker is a normal run");
        write(&timed, Mark::Warm);
        assert!(setup_line(&timed).unwrap().1.starts_with("warm"));
    }

    #[test]
    fn odd_marker_text_is_ignored() {
        let t = tk::temp();
        tk::put(t.path(), FILE, "something else");
        assert_eq!(read(t.path()), None);
    }

    #[test]
    fn warmup_pack_is_the_benchmarks_first_part_and_never_v01_quick() {
        let all = crate::args::EVERY;
        assert_eq!(pick_pack(&[Pack::V02, Pack::V02Drive], &all), Some(Pack::V02));
        assert_eq!(pick_pack(&[Pack::Explosions], &all), Some(Pack::Explosions));
        assert_eq!(pick_pack(&[Pack::V02], &[Pack::V01Quick, Pack::MotionPan]), None, "skip rather than fall back");
        assert_eq!(pick_pack(&[Pack::V01Quick], &all), None);
        assert_eq!(pick_pack(&[], &all), None);
        assert_eq!(chain_with(Pack::V02, &[Pack::V02]), [Pack::V02, Pack::V02]);
    }
}
