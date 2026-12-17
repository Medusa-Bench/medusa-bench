// SPDX-License-Identifier: GPL-3.0-or-later
//! T6: the overlay strip's timeline log (the launcher's strip and `mbench pack run` on the console). Every change of what the strip shows
//! is appended (UTC ms, text, percent) to `<state dir>\overlay\overlay-<ms>.jsonl`,
//! one file per session of the launcher; `mbench overlay-burn` draws the strip
//! into a recording from it. Best effort: a log that cannot be written never
//! disturbs the run. Text only, the same words the strip shows (no path).

use crate::timeline::Recorder;
use mbench_detect::out;
use std::path::{Path, PathBuf};

/// Files kept (the newest); older ones are removed when a new one starts.
const KEEP: usize = 20;
pub const DIR: &str = "overlay";

#[derive(Default)]
pub struct TimelineLog {
    rec: Recorder,
    /// The folder and file name of this session's log, once the first line is written.
    file: Option<(PathBuf, String)>,
    /// `<state dir>`, the parent of the `overlay` folder.
    base: Option<PathBuf>,
}

impl TimelineLog {
    /// Log into `dir` (`<state dir>\overlay`); `None` disables logging.
    pub fn new(state_dir: Option<&Path>) -> TimelineLog {
        TimelineLog { rec: Recorder::default(), file: None, base: state_dir.map(Path::to_path_buf) }
    }

    fn open(&mut self, t_ms: u64) {
        let Some(base) = &self.base else { return };
        let Ok(dir) = out::ensure_dir_in(base, DIR) else { return };
        prune(&dir);
        self.file = Some((dir, format!("overlay-{t_ms}.jsonl")));
    }

    /// The strip shows `line` at `pct` now.
    pub fn shown(&mut self, t_ms: u64, line: &str, pct: u32) {
        if let Some(s) = self.rec.note(t_ms, line, pct) {
            self.write(t_ms, &s);
        }
    }

    /// The strip is not shown now.
    pub fn hidden(&mut self, t_ms: u64) {
        if let Some(s) = self.rec.hidden(t_ms) {
            self.write(t_ms, &s);
        }
    }

    /// The session is over: the next strip starts a new file.
    pub fn end(&mut self) {
        self.file = None;
        self.rec = Recorder::default();
    }

    fn write(&mut self, t_ms: u64, s: &str) {
        if self.file.is_none() {
            self.open(t_ms);
        }
        if let Some((dir, name)) = &self.file {
            let _ = out::append_loose_in(dir, name, s.as_bytes());
        }
    }
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("overlay-") && n.to_string_lossy().ends_with(".jsonl"))).collect();
    v.sort();
    if v.len() >= KEEP {
        for p in &v[..v.len() + 1 - KEEP] {
            if let Some(n) = p.file_name() {
                let _ = out::discard_loose_file_in(dir, &n.to_string_lossy());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_changes_to_one_file_per_session_and_prunes() {
        let td = mbench_testkit::temp();
        let tmp = td.path().to_path_buf();
        let mut t = TimelineLog::new(Some(&tmp));
        t.shown(1_000, "Scene 1/4   5%", 5);
        t.shown(1_500, "Scene 1/4   5%", 5);
        t.shown(2_000, "Scene 1/4   6%", 6);
        t.hidden(3_000);
        t.end();
        t.shown(9_000, "Scene 1/2   1%", 1);
        let files: Vec<_> = std::fs::read_dir(tmp.join(DIR)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let first = crate::timeline::parse(&std::fs::read_to_string(tmp.join(DIR).join("overlay-1000.jsonl")).unwrap());
        assert_eq!(first.iter().map(|e| (e.t, e.pct, e.line.is_empty())).collect::<Vec<_>>(), [(1000, 5, false), (2000, 6, false), (3000, 0, true)]);
        for i in 0..25u64 {
            let mut x = TimelineLog::new(Some(&tmp));
            x.shown(10_000 + i, "x", 0);
        }
        assert!(std::fs::read_dir(tmp.join(DIR)).unwrap().count() <= KEEP);
    }

    #[test]
    fn disabled_without_a_state_dir() {
        let mut t = TimelineLog::new(None);
        t.shown(1, "x", 1);
        assert!(t.file.is_none());
    }
}
