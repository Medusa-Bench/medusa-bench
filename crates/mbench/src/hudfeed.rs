// SPDX-License-Identifier: GPL-3.0-or-later
//! The live HUD feed: while a run is going and the launcher's HUD is on, one
//! machine-readable line on stderr beside the progress lines, at most twice a
//! second and only when a value changed:
//!
//! `hud/1 src=pm|log|- fps=F ms=F low1=F low01=F longest=F worst1s=F gpu=N
//! prep=F cpu=N ram=U/T vram=U/B shared=N pipe=N ft=S:v,v,.. [gaps=N] [why=P,L]`
//!
//! Every value is a plain number (RAM and VRAM in MB) or `-` when it has no
//! source; nothing is ever estimated. `ft` is the frame-time graph: `S`
//! seconds per point, then up to 60 points in ms, oldest first.
//!
//! `why` is added only after [`NO_SOURCE_MS`] without any frame source
//! (`src=-` all that time), so a dash is never silent: `P` says what the
//! capture file did (`pm_none` no capture file of this process found,
//! `pm_wait` the file is not there yet, `pm_locked` it exists but cannot be
//! opened, `pm_quiet` it reads but gave no recent frame), `L` the same for the
//! game log (`log_none`, `log_missing`, `log_locked`, `log_quiet`). `gaps` is
//! added once the overlay's copy of the recorder output dropped chunks (its
//! queue was full): the count of such gaps; the scored file lost nothing. The
//! launcher's parser skips keys it does not know, so older launchers read the
//! line as before.
//!
//! Sources, all outside the game process:
//! - the PresentMon capture rows: fps, ms, rolling 1 % / 0.1 % low (1000 /
//!   p99, p99.9 nearest rank over the last 60 s, the same definitions as the
//!   results), longest, worst second and a 1 s graph. In stdout mode (the
//!   pinned recorder, an ASCII game exe name) they come from the overlay's
//!   in-process queue ([`Feed::with_tap`], `mbench_presentmon::live::LiveQueue`),
//!   a copy of what mbench writes to `capture.csv`. Otherwise (file mode) the
//!   CSV is read while it grows, but PresentMon 2.6.1 (`--output_file`) holds
//!   it with no sharing for the whole capture (seen live 2026-12-18), so this
//!   source reads nothing and the line says `why=pm_locked`;
//! - the game's `play.log` 5 s meter lines where the grammar is known: fps, ms,
//!   prep, GPU busy, pipelines being made, a 5 s graph, VRAM used / budget /
//!   shared, and longest from the "times between presents" lines;
//! - whole-PC CPU and RAM from two kernel32 calls.
//!
//! The feed needs no Director: [`Feed::new`] takes the capture file and the
//! log path (either may come later through [`Feed::set_csv`] / [`Feed::set_log`]).

use mbench_presentmon::live::{Cols, Lines, LiveItem, LiveQueue, SysSample, SysSampler, Tail, TailErr};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Version word that starts every line.
pub const PREFIX: &str = "hud/1";
/// Minimum time between two lines.
pub const MIN_GAP_MS: u64 = 500;
/// Rolling window for lows, longest and the graph.
pub const WINDOW_MS: f64 = 60_000.0;
/// Frames from the capture count as live for this long after they were read.
const PM_FRESH_MS: u64 = 3_000;
/// A log value older than this is shown as unknown.
const LOG_FRESH_MS: u64 = 12_000;
/// At most this many new log bytes per tick.
const LOG_CAP: u64 = 1024 * 1024;
/// After this long with no frame source (`src=-`) the line says why.
pub const NO_SOURCE_MS: u64 = 5_000;

/// What the last read of a source found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Seen {
    /// No path known yet.
    #[default]
    NoPath,
    /// The path is known; nothing is there.
    Missing,
    /// Something is there but it could not be opened or read (held by its writer).
    Locked,
    /// It was read.
    Read,
}

/// Should this run print HUD lines? Only when the launcher asked for its
/// overlay (any HUD level but Off), live progress is on, and stderr is a pipe
/// (the launcher's reader). A console, a file redirect (`2> file`) or the NUL
/// device gets no feed.
pub fn wanted(progress: bool, overlay: Option<bool>, stderr_pipe: bool) -> bool {
    progress && overlay == Some(true) && stderr_pipe
}

/// Whether `h` is a pipe (`GetFileType` == `FILE_TYPE_PIPE`): an anonymous or
/// named pipe. A disk file is `FILE_TYPE_DISK`, a console or NUL is
/// `FILE_TYPE_CHAR`; an invalid handle is `FILE_TYPE_UNKNOWN`.
pub fn handle_is_pipe(h: &impl std::os::windows::io::AsRawHandle) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
    // SAFETY: GetFileType only queries the handle; an invalid or null handle
    // gives FILE_TYPE_UNKNOWN (no pipe).
    let kind = unsafe { GetFileType(HANDLE(h.as_raw_handle())) };
    kind == FILE_TYPE_PIPE
}

/// Whether this process's stderr is a pipe.
pub fn stderr_is_pipe() -> bool {
    handle_is_pipe(&std::io::stderr())
}

/// Rolling frame statistics over the last 60 s of frame times.
#[derive(Debug, Default, Clone)]
pub struct Frames {
    /// (end time in ms since the first frame, frame time ms)
    v: VecDeque<(f64, f64)>,
    t: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameStats {
    pub fps: Option<f64>,
    pub ms: Option<f64>,
    pub low1: Option<f64>,
    pub low01: Option<f64>,
    pub longest: Option<f64>,
    pub worst1s: Option<f64>,
}

fn nearest_rank(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let k = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    Some(sorted[k - 1])
}

impl Frames {
    pub fn push(&mut self, ms: f64) {
        self.t += ms;
        self.v.push_back((self.t, ms));
        while self.v.front().is_some_and(|f| f.0 <= self.t - WINDOW_MS) {
            self.v.pop_front();
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.v.len()
    }

    pub fn stats(&self) -> FrameStats {
        let mut s = FrameStats::default();
        if self.v.is_empty() {
            return s;
        }
        let last: Vec<f64> = self.v.iter().filter(|f| f.0 > self.t - 1000.0).map(|f| f.1).collect();
        if !last.is_empty() {
            let mean = last.iter().sum::<f64>() / last.len() as f64;
            s.ms = Some(mean);
            s.fps = Some(1000.0 / mean);
        }
        let mut sorted: Vec<f64> = self.v.iter().map(|f| f.1).collect();
        sorted.sort_by(f64::total_cmp);
        s.longest = sorted.last().copied();
        // A low needs enough frames for its tail to exist.
        if sorted.len() >= 100 {
            s.low1 = nearest_rank(&sorted, 0.99).map(|p| 1000.0 / p);
        }
        if sorted.len() >= 1000 {
            s.low01 = nearest_rank(&sorted, 0.999).map(|p| 1000.0 / p);
        }
        s.worst1s = self.seconds().iter().map(|ms| 1000.0 / ms).min_by(f64::total_cmp);
        s
    }

    /// Mean frame time of each complete second in the window, oldest first.
    pub fn seconds(&self) -> Vec<f64> {
        let now_sec = (self.t / 1000.0).floor() as i64;
        let first = self.v.front().map(|f| (f.0 / 1000.0).floor() as i64).unwrap_or(now_sec);
        let mut out = Vec::new();
        let mut cur: Option<(i64, f64, u32)> = None;
        for &(t, ms) in &self.v {
            let sec = (t / 1000.0).floor() as i64;
            // The first and the running second are partial.
            if sec == first || sec >= now_sec {
                continue;
            }
            match cur {
                Some((c, sum, n)) if c == sec => cur = Some((c, sum + ms, n + 1)),
                Some((_, sum, n)) => {
                    out.push(sum / f64::from(n));
                    cur = Some((sec, ms, 1));
                }
                None => cur = Some((sec, ms, 1)),
            }
        }
        if let Some((_, sum, n)) = cur {
            out.push(sum / f64::from(n));
        }
        out
    }
}

/// Values from the game log, each with the time it was read.
#[derive(Debug, Default, Clone)]
struct LogVals {
    fps: Option<(u64, f64)>,
    ms: Option<(u64, f64)>,
    prep: Option<(u64, f64)>,
    gpu: Option<(u64, f64)>,
    pipe: Option<(u64, f64)>,
    vram: Option<(u64, f64, f64)>,
    shared: Option<(u64, f64)>,
    /// (read time, ms/frame) of each meter line, for the 5 s graph.
    pts: VecDeque<(u64, f64)>,
    /// (read time, longest ms) of each "times between presents" line.
    longest: VecDeque<(u64, f64)>,
}

impl LogVals {
    /// One raw log line, read at `now`.
    fn line(&mut self, raw: &str, now: u64) {
        let g = mbench_logs::grammar::grammar();
        let clean = g.ansi.replace_all(raw, "");
        let msg = match g.e1.captures(&clean).or_else(|| g.e2.captures(&clean)) {
            Some(c) => c.get(c.len() - 1).map(|m| m.as_str().to_string()).unwrap_or_default(),
            None => return,
        };
        let put = |slot: &mut Option<(u64, f64)>, v: Option<f64>| {
            if let Some(v) = v {
                *slot = Some((now, v));
            }
        };
        if let Some(c) = g.fps.captures(&msg) {
            put(&mut self.fps, c.get(1).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.ms, c.get(2).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.prep, c.get(3).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.pipe, c.get(11).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.gpu, c.get(13).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            if let Some(ms) = c.get(2).and_then(|m| mbench_logs::grammar::num(m.as_str())) {
                self.pts.push_back((now, ms));
            }
        } else if let Some(c) = g.fps_v.captures(&msg) {
            put(&mut self.fps, c.get(1).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.ms, c.get(2).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.prep, c.get(3).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.pipe, c.get(6).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            put(&mut self.gpu, c.get(8).and_then(|m| mbench_logs::grammar::num(m.as_str())));
            if let Some(ms) = c.get(2).and_then(|m| mbench_logs::grammar::num(m.as_str())) {
                self.pts.push_back((now, ms));
            }
        } else if let Some(c) = g.mem.captures(&msg) {
            if let (Some(u), Some(b)) = (c.get(1).and_then(|m| mbench_logs::grammar::num(m.as_str())), c.get(2).and_then(|m| mbench_logs::grammar::num(m.as_str()))) {
                self.vram = Some((now, u, b));
            }
            put(&mut self.shared, c.get(3).and_then(|m| mbench_logs::grammar::num(m.as_str())));
        } else if let Some(c) = g.iv.captures(&msg) {
            if let Some(l) = c.get(6).and_then(|m| mbench_logs::grammar::num(m.as_str())) {
                self.longest.push_back((now, l));
            }
        }
        let cut = now.saturating_sub(WINDOW_MS as u64);
        while self.pts.front().is_some_and(|p| p.0 < cut) {
            self.pts.pop_front();
        }
        while self.longest.front().is_some_and(|p| p.0 < cut) {
            self.longest.pop_front();
        }
    }

    fn fresh(slot: Option<(u64, f64)>, now: u64) -> Option<f64> {
        slot.filter(|s| now.saturating_sub(s.0) <= LOG_FRESH_MS).map(|s| s.1)
    }
}

/// The values of one HUD line before formatting.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Values {
    pub src: &'static str,
    pub frames: FrameStats,
    pub gpu: Option<f64>,
    pub prep: Option<f64>,
    pub cpu: Option<f64>,
    pub ram: Option<(u64, u64)>,
    pub vram: Option<(f64, f64)>,
    pub shared: Option<f64>,
    pub pipe: Option<f64>,
    /// (seconds per point, points)
    pub ft: Option<(u32, Vec<f64>)>,
    /// Why there is no frame source (`pm_..,log_..`), once it lasted [`NO_SOURCE_MS`].
    pub why: Option<String>,
    /// Gaps in the overlay's copy of the recorder output (0 = none).
    pub gaps: u64,
}

fn f(v: Option<f64>, dp: usize) -> String {
    match v {
        Some(x) if x.is_finite() && x >= 0.0 => format!("{x:.dp$}"),
        _ => "-".to_string(),
    }
}

/// The text of one HUD line.
pub fn format_line(v: &Values) -> String {
    let fs = &v.frames;
    let ram = v.ram.map_or("-".to_string(), |(u, t)| format!("{u}/{t}"));
    let vram = v.vram.map_or("-".to_string(), |(u, b)| format!("{u:.0}/{b:.0}"));
    let ft = match &v.ft {
        Some((step, pts)) if !pts.is_empty() => {
            let p: Vec<String> = pts.iter().rev().take(60).rev().map(|x| format!("{x:.1}")).collect();
            format!("{step}:{}", p.join(","))
        }
        _ => "-".to_string(),
    };
    let why = v.why.as_deref().map_or(String::new(), |w| format!(" why={w}"));
    let gaps = if v.gaps > 0 { format!(" gaps={}", v.gaps) } else { String::new() };
    format!(
        "{PREFIX} src={} fps={} ms={} low1={} low01={} longest={} worst1s={} gpu={} prep={} cpu={} ram={ram} vram={vram} shared={} pipe={} ft={ft}{gaps}{why}",
        if v.src.is_empty() { "-" } else { v.src },
        f(fs.fps, 1),
        f(fs.ms, 2),
        f(fs.low1, 1),
        f(fs.low01, 1),
        f(fs.longest, 1),
        f(fs.worst1s, 1),
        f(v.gpu, 0),
        f(v.prep, 1),
        f(v.cpu, 0),
        f(v.shared, 0),
        f(v.pipe, 0),
    )
}

/// The live feed of one run.
pub struct Feed {
    /// Stdout mode: the overlay's copy of the recorder output, and its line splitter.
    tap: Option<Arc<LiveQueue>>,
    tap_lines: Lines,
    /// The queue has delivered bytes: it is the frame source, the file is not read.
    tap_live: bool,
    gaps: u64,
    csv: Option<Tail>,
    cols: Option<Cols>,
    frames: Frames,
    pm_seen: Option<u64>,
    log: Option<PathBuf>,
    log_pos: u64,
    log_partial: Vec<u8>,
    vals: LogVals,
    sys: SysSampler,
    last_emit: Option<u64>,
    last_line: String,
    /// What the last read of the capture file and of the log found.
    csv_seen: Seen,
    log_seen: Seen,
    /// Since when the line has had no frame source (`src=-`).
    quiet_since: Option<u64>,
}

impl Feed {
    pub fn new(csv: Option<&Path>, log: Option<&Path>) -> Feed {
        Feed {
            tap: None,
            tap_lines: Lines::new(),
            tap_live: false,
            gaps: 0,
            csv: csv.map(Tail::new),
            cols: None,
            frames: Frames::default(),
            pm_seen: None,
            log: log.map(Path::to_path_buf),
            log_pos: 0,
            log_partial: Vec::new(),
            vals: LogVals::default(),
            sys: SysSampler::new(),
            last_emit: None,
            last_line: String::new(),
            csv_seen: Seen::NoPath,
            log_seen: Seen::NoPath,
            quiet_since: None,
        }
    }

    /// Register this process's overlay queue (`live::open_tap`): a capture in
    /// stdout mode copies the recorder output into it. Unregistered on drop.
    pub fn with_tap(mut self) -> Feed {
        self.tap = Some(mbench_presentmon::live::open_tap());
        self
    }

    /// Tests: a private queue instead of the process's registered one.
    #[cfg(test)]
    fn with_queue(mut self, q: Arc<LiveQueue>) -> Feed {
        self.tap = Some(q);
        self
    }

    /// One row line of the recorder output (the first line is the header).
    fn row(&mut self, l: &str, now: u64) {
        match self.cols {
            None => self.cols = Cols::of(l),
            Some(c) => {
                if let Some(ms) = c.frame_ms(l) {
                    self.frames.push(ms);
                    self.pm_seen = Some(now);
                }
            }
        }
    }

    /// Stdout mode: what the queue holds now. A gap drops the line in progress.
    fn read_tap(&mut self, now: u64) {
        let Some(q) = self.tap.clone() else { return };
        for item in q.drain() {
            match item {
                LiveItem::Bytes(b) => {
                    if !self.tap_live {
                        // The queue is the source from now on; rows come from it alone.
                        self.tap_live = true;
                        self.cols = None;
                    }
                    for l in self.tap_lines.push(&b) {
                        self.row(&l, now);
                    }
                }
                LiveItem::Gap => {
                    self.gaps += 1;
                    self.tap_lines.gap();
                }
            }
        }
        if self.tap_live {
            self.csv_seen = Seen::Read;
        }
    }

    pub fn has_csv(&self) -> bool {
        self.csv.is_some()
    }

    pub fn has_log(&self) -> bool {
        self.log.is_some()
    }

    pub fn set_csv(&mut self, p: &Path) {
        if self.csv.as_ref().is_none_or(|t| t.path() != p) {
            self.csv = Some(Tail::new(p));
            self.cols = None;
        }
    }

    pub fn set_log(&mut self, p: &Path) {
        if self.log.as_deref() != Some(p) {
            self.log = Some(p.to_path_buf());
            self.log_pos = 0;
            self.log_partial.clear();
        }
    }

    /// Whether a tick at `now` (ms, any monotonic origin) may sample at all.
    pub fn due(&self, now: u64) -> bool {
        self.last_emit.is_none_or(|t| now.saturating_sub(t) >= MIN_GAP_MS)
    }

    fn read_csv(&mut self, now: u64) {
        self.read_tap(now);
        if self.tap_live {
            return;
        }
        let Some(t) = self.csv.as_mut() else { return };
        let lines = match t.read_new() {
            Ok(l) => l,
            Err(e) => {
                self.csv_seen = if e == TailErr::Missing { Seen::Missing } else { Seen::Locked };
                return;
            }
        };
        self.csv_seen = Seen::Read;
        for l in lines {
            self.row(&l, now);
        }
    }

    fn read_log(&mut self, now: u64) {
        use std::io::{Read, Seek, SeekFrom};
        let Some(p) = self.log.as_ref() else { return };
        let (mut file, len) = match mbench_detect::fsread::open_stream(p) {
            Ok(x) => x,
            Err(mbench_detect::fsread::ReadErr::Missing) => {
                self.log_seen = Seen::Missing;
                return;
            }
            Err(_) => {
                self.log_seen = Seen::Locked;
                return;
            }
        };
        self.log_seen = Seen::Read;
        if len < self.log_pos {
            self.log_pos = 0;
            self.log_partial.clear();
        }
        if len == self.log_pos || file.seek(SeekFrom::Start(self.log_pos)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if (&mut file).take((len - self.log_pos).min(LOG_CAP)).read_to_end(&mut buf).is_err() {
            return;
        }
        drop(file);
        self.log_pos += buf.len() as u64;
        for b in buf {
            if b == b'\n' {
                let line = String::from_utf8_lossy(&self.log_partial).trim_end_matches('\r').to_string();
                self.vals.line(&line, now);
                self.log_partial.clear();
            } else if self.log_partial.len() < 4096 {
                self.log_partial.push(b);
            }
        }
    }

    /// The values now, from what has been read so far.
    pub fn values(&self, now: u64, sys: SysSample) -> Values {
        let pm_live = self.pm_seen.is_some_and(|t| now.saturating_sub(t) <= PM_FRESH_MS) && !self.frames.v.is_empty();
        let lv = &self.vals;
        let log_fps = LogVals::fresh(lv.fps, now);
        let (src, frames, ft) = if pm_live {
            let secs = self.frames.seconds();
            ("pm", self.frames.stats(), (!secs.is_empty()).then_some((1, secs)))
        } else {
            let longest = lv.longest.iter().map(|p| p.1).max_by(f64::total_cmp);
            let fs = FrameStats { fps: log_fps, ms: LogVals::fresh(lv.ms, now), longest, ..FrameStats::default() };
            let pts: Vec<f64> = lv.pts.iter().map(|p| p.1).collect();
            (if log_fps.is_some() { "log" } else { "-" }, fs, (pts.len() >= 2).then_some((5, pts)))
        };
        Values {
            src,
            frames,
            gpu: LogVals::fresh(lv.gpu, now),
            prep: LogVals::fresh(lv.prep, now),
            cpu: sys.cpu_pct,
            ram: sys.ram_used_mb.zip(sys.ram_total_mb),
            vram: lv.vram.filter(|v| now.saturating_sub(v.0) <= LOG_FRESH_MS).map(|v| (v.1, v.2)),
            shared: LogVals::fresh(lv.shared, now),
            pipe: LogVals::fresh(lv.pipe, now),
            ft,
            why: None,
            gaps: self.gaps,
        }
    }

    /// The reason code of a line without a frame source: what the capture
    /// file and the log reads last found.
    fn why_code(&self) -> String {
        let pm = match self.csv_seen {
            Seen::NoPath => "pm_none",
            Seen::Missing => "pm_wait",
            Seen::Locked => "pm_locked",
            Seen::Read => "pm_quiet",
        };
        let log = match self.log_seen {
            Seen::NoPath => "log_none",
            Seen::Missing => "log_missing",
            Seen::Locked => "log_locked",
            Seen::Read => "log_quiet",
        };
        format!("{pm},{log}")
    }

    /// Sample every source and return the line to print, when one is due and
    /// differs from the last one printed.
    pub fn tick(&mut self, now: u64) -> Option<String> {
        if !self.due(now) {
            return None;
        }
        self.read_csv(now);
        self.read_log(now);
        let sys = self.sys.sample();
        let mut v = self.values(now, sys);
        if v.src == "-" {
            let since = *self.quiet_since.get_or_insert(now);
            if now.saturating_sub(since) >= NO_SOURCE_MS {
                v.why = Some(self.why_code());
            }
        } else {
            self.quiet_since = None;
        }
        let line = format_line(&v);
        self.last_emit = Some(now);
        if line == self.last_line {
            return None;
        }
        self.last_line.clone_from(&line);
        Some(line)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(q) = &self.tap {
            mbench_presentmon::live::close_tap(q);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub static CAPTURE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Print one HUD line on stderr (tests capture it instead).
pub fn emit(line: &str) {
    #[cfg(test)]
    CAPTURE.with(|c| c.borrow_mut().push(line.to_string()));
    #[cfg(not(test))]
    eprintln!("{line}");
}

/// One tick of an optional feed: prints a due, changed line. A `None` feed
/// (HUD Off) does nothing at all.
pub fn pump(feed: Option<&mut Feed>, now: u64) {
    if let Some(line) = feed.and_then(|f| f.tick(now)) {
        emit(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn hud_lines_only_when_the_overlay_is_on_and_stderr_is_a_pipe() {
        assert!(wanted(true, Some(true), true));
        assert!(!wanted(true, Some(false), true), "HUD level Off sends --overlay false");
        assert!(!wanted(true, None, true), "a console run without --overlay");
        assert!(!wanted(false, Some(true), true));
        assert!(!wanted(true, Some(true), false), "a console, a file or NUL: no feed");
        // Level Off: no feed exists, so pumping prints nothing.
        CAPTURE.with(|c| c.borrow_mut().clear());
        let mut feed = wanted(true, Some(false), true).then(|| Feed::new(None, None));
        for i in 0..10 {
            pump(feed.as_mut(), i * 1000);
        }
        assert!(CAPTURE.with(|c| c.borrow().is_empty()));
    }

    /// Item 2: a pipe is a pipe; a disk file and the NUL device are not.
    #[test]
    fn handle_kinds_pipe_file_nul() {
        let (r, w) = std::io::pipe().unwrap();
        assert!(handle_is_pipe(&r) && handle_is_pipe(&w));
        let t = tk::temp();
        let f = tk::create_for_write(&t.path().join("err.txt"));
        assert!(!handle_is_pipe(&f), "a file redirect");
        let nul = std::fs::File::open("NUL").unwrap();
        assert!(!handle_is_pipe(&nul), "the NUL device");
    }

    const CHILD_ENV: &str = "MBENCH_TEST_HUD_STDERR_CHILD";

    /// Child side of the test below: prints whether its own stderr is a pipe.
    #[test]
    fn hud_stderr_child() {
        if std::env::var_os(CHILD_ENV).is_some() {
            println!("STDERR_PIPE={}", stderr_is_pipe());
        }
    }

    /// Item 2, end to end on a real process: stderr wired like the launcher's
    /// spawn (`Stdio::piped()`) gets the feed; `2> file` and `2> NUL` do not.
    #[test]
    fn hud_feed_only_for_a_piped_stderr_of_a_real_process() {
        use std::process::Stdio;
        let t = tk::temp();
        let kind = |err: Stdio| -> String {
            let out = tk::run_stdout(&std::env::current_exe().unwrap(), &["--exact", "hudfeed::tests::hud_stderr_child", "--nocapture", "--test-threads=1"], (CHILD_ENV, "1"), err);
            let s = String::from_utf8_lossy(&out).into_owned();
            s.split_once("STDERR_PIPE=").and_then(|(_, r)| r.split_whitespace().next()).map(str::to_string).unwrap_or_else(|| panic!("child said nothing: {s}"))
        };
        assert_eq!(kind(Stdio::piped()), "true", "the launcher's pipe");
        assert_eq!(kind(Stdio::from(tk::create_for_write(&t.path().join("err.txt")))), "false", "2> file");
        assert_eq!(kind(Stdio::null()), "false", "2> NUL");
        assert!(!wanted(true, Some(true), false) && wanted(true, Some(true), true));
    }

    #[test]
    fn rolling_stats_on_a_recorded_series() {
        let mut fr = Frames::default();
        // 10 s at 10 ms, with one 40 ms hitch and twenty 20 ms frames.
        for i in 0..1000 {
            fr.push(match i {
                500 => 40.0,
                600..620 => 20.0,
                _ => 10.0,
            });
        }
        let s = fr.stats();
        assert_eq!(fr.len(), 1000);
        assert!((s.fps.unwrap() - 100.0).abs() < 0.5 && (s.ms.unwrap() - 10.0).abs() < 0.01);
        assert_eq!(s.longest, Some(40.0));
        // p99 nearest rank of 1000 frames = 990th smallest = 20 ms -> 50 fps.
        assert_eq!(s.low1, Some(50.0));
        // p99.9 = 999th smallest = 20 ms (the 40 ms frame is the 1000th).
        assert_eq!(s.low01, Some(50.0));
        // The worst complete second holds the 40 ms hitch and the 20 ms run.
        let w = s.worst1s.unwrap();
        assert!(w < 100.0 && w > 50.0, "{w}");
        assert!(fr.seconds().len() >= 8);
        // Too few frames: no lows, never a guess.
        let mut few = Frames::default();
        for _ in 0..50 {
            few.push(16.0);
        }
        assert_eq!((few.stats().low1, few.stats().low01), (None, None));
        // The window keeps the last 60 s only.
        let mut long = Frames::default();
        for _ in 0..7000 {
            long.push(10.0);
        }
        assert_eq!(long.len(), 6000);
        assert_eq!(Frames::default().stats(), FrameStats::default());
    }

    #[test]
    fn line_format_uses_dashes_for_unknown_values() {
        let none = format_line(&Values::default());
        assert_eq!(none, "hud/1 src=- fps=- ms=- low1=- low01=- longest=- worst1s=- gpu=- prep=- cpu=- ram=- vram=- shared=- pipe=- ft=-");
        let v = Values {
            src: "log",
            frames: FrameStats { fps: Some(92.44), ms: Some(10.818), ..FrameStats::default() },
            gpu: Some(96.0),
            ram: Some((21_900, 32_768)),
            vram: Some((12_083.0, 16_281.0)),
            ft: Some((5, vec![10.8, 11.04])),
            ..Values::default()
        };
        assert_eq!(format_line(&v), "hud/1 src=log fps=92.4 ms=10.82 low1=- low01=- longest=- worst1s=- gpu=96 prep=- cpu=- ram=21900/32768 vram=12083/16281 shared=- pipe=- ft=5:10.8,11.0");
    }

    const FPS: &str = "2026-12-09T15:49:16.361281Z  INFO larp_gpu::host: 92.4 fps, 10.8 ms/frame (0.2 ms preparing: copies 0.1 ms 3 MB; 9.9 ms on the GPU; 0.1 ms copying back 1 MB), 4200 draws/frame; dropped per frame: 0 without a host pipeline (6 being made), 0 indirect executions; the card about 96% busy";
    const MEM: &str = "2026-12-09T15:49:16.400000Z  INFO larp_gpu::host:   card memory, the system's count: the card's own in use 12083 MB of a budget of 16281 MB, the PC's shared with the card in use 600 MB of 16000 MB";

    #[test]
    fn the_log_feeds_fps_gpu_pipelines_and_vram_when_the_capture_is_unreadable() {
        let t = tk::temp();
        let log = t.path().join("play.log");
        // No capture file at all (or one PresentMon holds): the log is used.
        let mut feed = Feed::new(Some(&t.path().join("capture.csv")), None);
        let first = feed.tick(0).expect("the first line");
        assert!(first.starts_with("hud/1 src=- fps=- "), "{first}");
        assert!(feed.tick(100).is_none(), "at most twice a second");
        feed.set_log(&log);
        tk::put(t.path(), "play.log", format!("{FPS}\n{MEM}\n2026-12-09T15:49:17Z  INFO larp_gpu::host: unrelated\n2026-12-09T15:49:17Z  INFO larp_gpu::host: 91.0 fps, 11.0 ms/frame (0.3 ms preparing\n"));
        let l = feed.tick(600).expect("changed");
        assert!(l.contains("src=log fps=92.4 ms=10.80 low1=- low01=-"), "{l}");
        assert!(l.contains(" gpu=96 prep=0.2 ") && l.contains(" vram=12083/16281 shared=600 pipe=6 "), "{l}");
        // Old log values turn back into dashes.
        let late = feed.tick(600 + LOG_FRESH_MS + 1_000).expect("changed");
        assert!(late.contains("src=- fps=- ") && late.contains(" vram=- "), "{late}");
    }

    /// Live 2026-12-18 (released 0.1.0-rc5, real run): PresentMon 2.6.1 holds
    /// `capture.csv` with no sharing for the whole capture, so the feed got no
    /// frame and the overlay showed dashes with nothing saying why. A writer
    /// that holds the file the same way: a read open is refused, the feed
    /// reads no frame, and after `NO_SOURCE_MS` the line names the cause
    /// (`why=pm_locked`). The same bytes read fine once the writer lets go.
    #[test]
    fn a_capture_file_held_without_sharing_gives_no_frames_and_the_line_says_why() {
        let t = tk::temp();
        let p = t.path().join("capture.csv");
        let mut body = format!("\u{FEFF}{}\r\n", mbench_presentmon::cmd::PM261_HEADER_MBENCH);
        let n = mbench_presentmon::cmd::PM261_HEADER_MBENCH.split(',').count();
        for _ in 0..300 {
            let mut v = vec!["0"; n];
            v[0] = "x.exe";
            v[8] = "Application";
            v[11] = "10.0";
            body.push_str(&v.join(","));
            body.push_str("\r\n");
        }
        tk::put(t.path(), "capture.csv", &body);
        // `_wfopen_s(.., "w")`: the writer holds it open with no sharing at all.
        let w = tk::hold_no_share_for(&p, std::time::Duration::from_secs(2));
        // A plain read open (sharing read, write and delete) is refused: sharing violation (32).
        assert_eq!(std::fs::File::open(&p).unwrap_err().raw_os_error(), Some(32));
        let mut feed = Feed::new(Some(&p), None);
        let mut lines = Vec::new();
        let mut now = 0;
        while now <= NO_SOURCE_MS + 1_000 {
            if let Some(l) = feed.tick(now) {
                lines.push(l);
            }
            now += MIN_GAP_MS;
        }
        assert!(feed.frames.v.is_empty(), "no frame read through the held file");
        assert!(lines.iter().all(|l| l.starts_with("hud/1 src=- fps=- ms=- low1=- ")), "{lines:?}");
        assert!(!lines[0].contains(" why="), "no reason before NO_SOURCE_MS: {}", lines[0]);
        let last = lines.last().unwrap();
        assert!(last.ends_with(" ft=- why=pm_locked,log_none"), "{last}");
        // The launcher's parser (`mbench-ui` `parse::hud_line`) splits on ' ' and '=' and
        // skips unknown keys: the reason is one extra `key=value` token, no space in it.
        let extra: Vec<&str> = last.split(' ').skip(16).collect();
        assert_eq!(extra, ["why=pm_locked,log_none"]);
        // Control: the writer lets go, the same bytes are read on the next tick.
        w.join().unwrap();
        let l = feed.tick(now).expect("changed");
        assert!(l.starts_with("hud/1 src=pm fps=100.0 ms=10.00 low1=100.0 ") && !l.contains("why="), "{l}");
        assert_eq!(feed.frames.v.len(), 300);
    }

    /// Each reason code: no capture file known, known but not there yet,
    /// readable but without a recent frame; the log likewise.
    #[test]
    fn the_reason_names_what_each_source_found() {
        let t = tk::temp();
        let quiet = |feed: &mut Feed| -> String {
            let mut last = String::new();
            let mut now = 0;
            while now <= NO_SOURCE_MS {
                if let Some(l) = feed.tick(now) {
                    last = l;
                }
                now += MIN_GAP_MS;
            }
            last.rsplit_once(" why=").map(|(_, w)| w.to_string()).unwrap_or_else(|| panic!("no reason: {last}"))
        };
        assert_eq!(quiet(&mut Feed::new(None, None)), "pm_none,log_none");
        assert_eq!(quiet(&mut Feed::new(Some(&t.path().join("capture.csv")), Some(&t.path().join("play.log")))), "pm_wait,log_missing");
        let csv = tk::put(t.path(), "capture.csv", "Application,FrameType,MsBetweenPresents\n");
        let log = tk::put(t.path(), "play.log", "2026-12-09T15:49:17Z  INFO larp_gpu::host: unrelated\n");
        assert_eq!(quiet(&mut Feed::new(Some(&csv), Some(&log))), "pm_quiet,log_quiet");
    }

    /// A stdout-mode body as the pinned recorder prints it (no BOM, CRLF):
    /// the pinned header, then `n` application rows of `ms` each.
    fn stdout_rows(n: usize, ms: &str) -> Vec<u8> {
        let h = mbench_presentmon::cmd::PM261_HEADER_MBENCH;
        let cols = h.split(',').count();
        let mut body = format!("{h}\r\n");
        for _ in 0..n {
            let mut v = vec!["0"; cols];
            v[0] = "x.exe";
            v[8] = "Application";
            v[11] = ms;
            body.push_str(&v.join(","));
            body.push_str("\r\n");
        }
        body.into_bytes()
    }

    /// Stdout mode: the rows reach the feed through the overlay queue (the
    /// copy the capture writer offers), in pipe-sized chunks that split rows,
    /// while the capture file next to it stays held without sharing: the
    /// line carries fps, ms and the 1 % low, with no reason token.
    #[test]
    fn stdout_mode_rows_reach_the_line_through_the_queue() {
        let t = tk::temp();
        let p = tk::put(t.path(), "capture.csv", b"held");
        let w = tk::hold_no_share_for(&p, std::time::Duration::from_secs(3));
        let q = Arc::new(LiveQueue::new());
        let mut feed = Feed::new(Some(&p), None).with_queue(q.clone());
        let body = stdout_rows(300, "10.0");
        for c in body.chunks(1000) {
            q.offer(c);
        }
        let l = feed.tick(0).expect("a line");
        assert!(l.starts_with("hud/1 src=pm fps=100.0 ms=10.00 low1=100.0 ") && !l.contains("why=") && !l.contains("gaps="), "{l}");
        assert_eq!(feed.frames.len(), 300);
        // More rows arrive later; a slower frame shows as longest.
        q.offer(&stdout_rows(1, "40.0")[mbench_presentmon::cmd::PM261_HEADER_MBENCH.len() + 2..]);
        let l2 = feed.tick(600).expect("changed");
        assert!(l2.contains(" longest=40.0 "), "{l2}");
        assert_eq!(feed.frames.len(), 301);
        w.join().unwrap();
    }

    /// A full overlay queue drops chunks for the overlay only: the feed marks
    /// the gap (`gaps=1`), throws away the broken row and keeps counting
    /// the whole rows after it.
    #[test]
    fn a_full_queue_is_marked_as_a_gap_on_the_line() {
        let q = Arc::new(LiveQueue::new());
        let mut feed = Feed::new(None, None).with_queue(q.clone());
        let body = stdout_rows(300, "10.0");
        q.offer(&body);
        // Nobody drains: fill the queue past its byte bound, then a cut row and whole rows.
        let filler = vec![b'#'; mbench_presentmon::live::QUEUE_MAX_BYTES];
        q.offer(&filler);
        assert!(q.dropped() >= 1);
        let rows = stdout_rows(5, "20.0");
        let tail = &rows[mbench_presentmon::cmd::PM261_HEADER_MBENCH.len() + 2..];
        let l = feed.tick(0).expect("a line");
        assert!(l.contains(" gaps=1") && l.starts_with("hud/1 src=pm fps=100.0 "), "{l}");
        assert_eq!(feed.frames.len(), 300);
        // After the gap: half a row (its start was lost), then whole rows.
        q.offer(&tail[10..]);
        feed.tick(600);
        assert_eq!(feed.frames.len(), 304, "the broken row is dropped, the four whole rows after it count");
        let extra: Vec<&str> = l.split(' ').skip(16).collect();
        assert_eq!(extra, ["gaps=1"], "one extra key=value token");
    }

    /// Live recorder (skipped when `MBENCH_PRESENTMON` is unset or this
    /// account may not trace): `pm capture` of `present-probe` (never the
    /// game) with the pinned exe runs in stdout mode, and the feed, ticking
    /// while the capture runs, gets frames: a line with `src=pm` and numeric
    /// fps, ms and 1 % low. The capture itself is ingested as valid.
    #[test]
    fn live_recorder_stdout_mode_feeds_the_overlay() {
        use mbench_presentmon::capture::{self, Input, DEFAULT_SLACK};
        use mbench_presentmon::selftest::RealRunner;
        let Some(pm) = std::env::var_os("MBENCH_PRESENTMON").filter(|v| !v.is_empty()) else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
        let perm = mbench_presentmon::perm::check();
        if !perm.permitted() {
            return eprintln!("skipped: this account may not start a trace");
        }
        let t = tk::protected_local_temp();
        let la = tk::mkdir(t.path(), "la");
        let env = mbench_presentmon::PmEnv { presentmon: Some(PathBuf::from(&pm)), host: mbench_detect::scan::HostEnv { local_appdata: Some(la.clone()), ..mbench_detect::sys::host_env() } };
        let exe = mbench_presentmon::locate(None, &env).and_then(|p| mbench_presentmon::verify(&p, &env));
        assert!(exe.as_ref().is_ok_and(|e| e.sha256_hex() == mbench_presentmon::pin::hex(&mbench_presentmon::pin::PM_SHA256)), "the pinned recorder");
        let roots = mbench_detect::guard::protected_roots(&env.host, None);
        let mut p = tk::Presenter::start(60);
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(p.running(), "present-probe did not start presenting");
        let mut feed = Feed::new(None, None).with_tap();
        let pid = p.pid();
        let (lines, c) = std::thread::scope(|sc| {
            let h = sc.spawn(|| {
                let input = Input { perm, exe, host: &env.host, roots: &roots, own_pid: std::process::id(), pid, seconds: 15, out: None, keep_csv: true, slack: DEFAULT_SLACK, launch_id: None, cancel: None };
                capture::run(input, &mut mbench_presentmon::etw::OsNonce, &mut RealRunner)
            });
            let start = std::time::Instant::now();
            let mut lines = Vec::new();
            while !h.is_finished() {
                if let Some(l) = feed.tick(start.elapsed().as_millis() as u64) {
                    lines.push(l);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            (lines, h.join().unwrap())
        });
        p.kill();
        let dropped = feed.tap.as_ref().map_or(0, |q| q.dropped());
        assert_eq!(c.report.state, "OK", "{:?}", c.report);
        let pm_args = c.facts.pm_args.join(" ");
        assert!(pm_args.contains(&["--output", "_stdout"].concat()) && !pm_args.contains("--output_file"), "stdout mode: {pm_args}");
        let num = |l: &str, k: &str| l.split(' ').find_map(|kv| kv.strip_prefix(k)).and_then(|v| v.parse::<f64>().ok());
        let live: Vec<&String> = lines.iter().filter(|l| l.starts_with("hud/1 src=pm ") && num(l, "fps=").is_some() && num(l, "ms=").is_some() && num(l, "low1=").is_some()).collect();
        assert!(!live.is_empty(), "no line with live fps, ms and 1 % low: {lines:?}");
        let s = c.summary.expect("summary");
        eprintln!("live: {} lines with fps/ms/low1 of {}; overlay chunks dropped {dropped}; last: {}; capture {} rows, {} application, app fps {:?}", live.len(), lines.len(), live.last().unwrap(), s.n_rows, s.n_application, s.app_fps);
        assert!(lines.iter().all(|l| !l.contains("why=pm_locked")));
        // The file mbench wrote is the kept capture.csv: the pinned header, no BOM.
        let kept = std::fs::read(la.join("mbench").join("pm").join("capture.csv")).unwrap();
        assert!(kept.starts_with(format!("{}\r\n", mbench_presentmon::cmd::PM261_HEADER_MBENCH).as_bytes()));
    }

    #[test]
    fn a_readable_growing_capture_is_the_primary_source() {
        let t = tk::temp();
        let mut body = String::from("Application,FrameType,MsBetweenPresents\n");
        for _ in 0..300 {
            body.push_str("x.exe,Application,10.0\n");
        }
        body.push_str("x.exe,Applica");
        let csv = tk::put(t.path(), "capture.csv", &body);
        let mut feed = Feed::new(Some(&csv), None);
        let l = feed.tick(0).unwrap();
        assert!(l.starts_with("hud/1 src=pm fps=100.0 ms=10.00 low1=100.0 low01=- longest=10.0 worst1s=100.0"), "{l}");
        assert!(l.contains(" ft=1:10.0,10.0"), "{l}");
        // The partial row completes later and is counted once.
        body.push_str("tion,40.0\n");
        tk::put(t.path(), "capture.csv", &body);
        let l2 = feed.tick(600).unwrap();
        assert!(l2.contains(" longest=40.0 "), "{l2}");
        assert_eq!(feed.frames.len(), 301);
    }
}
