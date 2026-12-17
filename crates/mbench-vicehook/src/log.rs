// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench analyze-vh --dir D` (PLAN-S6 §7, R1-11, R1-15): typed results from
//! copies of `ViceHook.log` and `ViceConsole.log` in a run folder.
//!
//! - Each file is read once through `fsread` (1 MiB cap, 64 KiB per line,
//!   UTF-8 only: a UTF-16 file, a NUL byte or invalid UTF-8 is refused as a
//!   whole, fail closed). The caller runs the parse under `catch_unwind`.
//! - `ViceHook.log` lines are matched against the format strings of
//!   `src/core.cpp` (and `input.cpp` / `overlay.cpp` for two informational
//!   prefixes) at the pin; the folder path in the version line and every
//!   address, module name and thread id are discarded. Anything else counts
//!   as `unparsed` (never a guessed number).
//! - `ViceConsole.log` (append mode, so several game sessions) is split into
//!   sessions (the console's start line) and segments (`ViceConsole.run
//!   changed: <n> lines`). Each segment reports the echoed script header's id
//!   and `results-from`, the first result index (`VH_SCRIPT_INDEX_SHIFT`
//!   when it differs), error and fault lines, and derived numbers only.
//! - R1-15: vector results are parsed into the private [`Pos`] type, which is
//!   neither printed nor serialized; only distances between consecutive
//!   readbacks of the same native leave this module. Integer results
//!   (`GET_FRAME_COUNT`, `GET_GAME_TIMER`) leave only as deltas.
//!
//! Shareable output: version, build-known flag, counts, codes, tick rates and
//! coverage numbers. Never a path, address, raw line or result value.

use crate::script;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const ANALYZE_SCHEMA: &str = "lbench-vh-analyze/1";
pub const HOOK_LOG: &str = "ViceHook.log";
pub const CONSOLE_LOG: &str = "ViceConsole.log";
pub const LOG_CAP: u64 = 1024 * 1024;
pub const LINE_CAP: usize = 64 * 1024;

/// How a log file was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FileStatus {
    Ok,
    /// `VH_LOG_MISSING`: not there (not an error by itself).
    Missing,
    /// `VH_LOG_TOO_LARGE`: over 1 MiB.
    TooLarge,
    /// `VH_LOG_LINE_TOO_LONG`: a line over 64 KiB.
    LineTooLong,
    /// `VH_LOG_ENCODING`: UTF-16, NUL bytes or invalid UTF-8.
    Encoding,
    /// `VH_LOG_UNREADABLE`: not a plain file, reparse point, or an I/O error.
    Unreadable,
}

impl FileStatus {
    pub fn code(self) -> Option<&'static str> {
        match self {
            FileStatus::Ok => None,
            FileStatus::Missing => Some("VH_LOG_MISSING"),
            FileStatus::TooLarge => Some("VH_LOG_TOO_LARGE"),
            FileStatus::LineTooLong => Some("VH_LOG_LINE_TOO_LONG"),
            FileStatus::Encoding => Some("VH_LOG_ENCODING"),
            FileStatus::Unreadable => Some("VH_LOG_UNREADABLE"),
        }
    }
    /// A refusal (fail closed): the file was there but not analysed.
    pub fn refused(self) -> bool {
        !matches!(self, FileStatus::Ok | FileStatus::Missing)
    }
}

/// Decode a log buffer into lines (fail closed).
pub fn decode(b: &[u8]) -> Result<Vec<String>, FileStatus> {
    if b.len() as u64 > LOG_CAP {
        return Err(FileStatus::TooLarge);
    }
    if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) || b.contains(&0) {
        return Err(FileStatus::Encoding);
    }
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    let s = std::str::from_utf8(b).map_err(|_| FileStatus::Encoding)?;
    let mut out = Vec::new();
    for l in s.split('\n') {
        if l.len() > LINE_CAP {
            return Err(FileStatus::LineTooLong);
        }
        out.push(l.strip_suffix('\r').unwrap_or(l).to_string());
    }
    if out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    Ok(out)
}

/// Read one log of the run folder.
pub fn read_log(dir: &Path, name: &str) -> Result<Vec<String>, FileStatus> {
    use mbench_detect::fsread::{self, ReadErr};
    let p = dir.join(name);
    if !fsread::exists_nofollow(&p) {
        return Err(FileStatus::Missing);
    }
    match fsread::read_capped(&p, LOG_CAP) {
        Ok(b) => decode(&b),
        Err(ReadErr::TooLarge) => Err(FileStatus::TooLarge),
        Err(ReadErr::Missing) => Err(FileStatus::Missing),
        Err(_) => Err(FileStatus::Unreadable),
    }
}

// ---------------------------------------------------------------------------
// ViceHook.log
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HookFacts {
    pub lines: u32,
    /// R20 S2: spawn gate markers and pinned spawn.cpp messages (counted only).
    pub spawn_lines: u32,
    /// `x.y.z` from the version line (the folder path is discarded).
    pub version: Option<String>,
    pub build_known: Option<bool>,
    pub natives_bound: Option<u64>,
    pub tick_hook: bool,
    pub ready: bool,
    /// `script ticks: <x> per second over 10 s` values, in order.
    pub tick_rates: Vec<f64>,
    pub thread_elections: u32,
    pub thread_reelections: u32,
    pub faults: u32,
    pub stays_off: u32,
    pub no_asi_plugins: bool,
    pub plugin_lines: u32,
    pub unparsed: u32,
}

/// `[hh:mm:ss.mmm] ` → the message.
fn hook_msg(l: &str) -> Option<&str> {
    let b = l.as_bytes();
    let ok = b.len() >= 15
        && b[0] == b'['
        && b[13] == b']'
        && b[14] == b' '
        && [1, 2, 4, 5, 7, 8, 10, 11, 12].iter().all(|&i| b[i].is_ascii_digit())
        && b[3] == b':'
        && b[6] == b':'
        && b[9] == b'.';
    ok.then(|| &l[15..])
}

fn version_of(m: &str) -> Option<String> {
    let rest = m.strip_prefix("ViceHook ")?;
    let (v, _path) = rest.split_once(" in ")?;
    let parts: Vec<&str> = v.split('.').collect();
    (parts.len() == 3 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()))).then(|| v.to_string())
}

/// R20 S2 (SECST-11): the exact spawn-related hook messages: the
/// Director's `lbench-director: SPAWN_GATE <scene>` marker, the pinned
/// `src/spawn.cpp` messages of `spawnVehicle` (ViceHook 61ea9b70) and its
/// TLS-slot note. Anything else stays unparsed.
pub fn is_spawn_line(m: &str) -> bool {
    let digits = |s: &str| (1..=3).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit());
    m.strip_prefix("lbench-director: SPAWN_GATE ").is_some_and(digits)
        || m.strip_prefix("the game's TLS slot is ").is_some_and(digits)
        || SPAWN_HOOK_LINES.iter().any(|(l, _)| *l == m)
}

/// R20 S2 (SECST-11): `spawnVehicle` messages of the pinned spawn.cpp and
/// the code each maps to (director_log). `not done after` = the task stays
/// pinned for good (a leak): SPAWN_LEAK.
pub const SPAWN_HOOK_LINES: [(&str, &str); 5] = [
    ("spawnVehicle: not done after 300 frames", "SPAWN_LEAK"),
    ("spawnVehicle: the game refused it (error object at +0x20)", "SPAWN_REFUSED"),
    ("spawnVehicle: the create native gave no task it could hold", "SPAWN_NO_TASK"),
    ("spawnVehicle: no vehicle task type in this script program", "SPAWN_NO_TASK_TYPE"),
    ("spawnVehicle: spawning only knows build 1.0.2.1", "SPAWN_WRONG_BUILD"),
];

pub fn parse_hook(lines: &[String]) -> HookFacts {
    let mut f = HookFacts { lines: lines.len() as u32, ..HookFacts::default() };
    for l in lines {
        let Some(m) = hook_msg(l) else {
            f.unparsed += 1;
            continue;
        };
        if let Some(v) = version_of(m) {
            f.version = Some(v);
        } else if m.starts_with("game image at ") && m.ends_with(" (Xbox Series 1.0.2.1)") && m.contains("), build ") {
            f.build_known = Some(true);
        } else if m.starts_with("game image at ") && m.contains("), build ") && m.contains(" (UNKNOWN build") {
            f.build_known = Some(false);
        } else if let Some(n) = m.strip_prefix("natives bound: ").filter(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|c| c.is_ascii_digit())) {
            f.natives_bound = n.parse().ok();
        } else if m.starts_with("tick on PLAYER_PED_ID at game+0x") {
            f.tick_hook = true;
        } else if m.starts_with("ready: ") {
            f.ready = true;
        } else if let Some(x) = m.strip_prefix("script ticks: ").and_then(|r| r.split_once(" per second over 10 s")).and_then(|(x, _)| x.parse::<f64>().ok()).filter(|x| x.is_finite() && *x >= 0.0) {
            f.tick_rates.push(x);
        } else if m.starts_with("plugin scripts run in game script thread ") {
            f.thread_elections += 1;
        } else if m.starts_with("game script thread ") && m.ends_with(" stopped: electing another") {
            f.thread_reelections += 1;
        } else if (m.starts_with("native 0x") && m.contains(": faulted ")) || (m.starts_with("script of module ") && m.contains(" faulted (0x") && m.ends_with(" and was stopped")) || m.starts_with("tick faulted (0x") {
            f.faults += 1;
        } else if m.ends_with("ViceHook stays off") {
            f.stays_off += 1;
        } else if m.starts_with("no .asi plugins in ") {
            f.no_asi_plugins = true;
        } else if (m.starts_with("plugin ") && (m.ends_with(" loaded") || m.contains(" did not load"))) || m.starts_with("plugins unloaded") {
            f.plugin_lines += 1;
        } else if is_spawn_line(m) {
            // R20 S2 (SECST-11): the Director's spawn gate marker and the
            // pinned spawn.cpp messages; mapped to codes by director_log.
            f.spawn_lines += 1;
        } else if m.starts_with("GetModuleFileName") || m.starts_with("script registered by module ") || m.starts_with("input: ") || m.starts_with("overlay: on window ") {
            // informational, no number taken
        } else {
            f.unparsed += 1;
        }
    }
    f
}

// ---------------------------------------------------------------------------
// ViceConsole.log
// ---------------------------------------------------------------------------

/// A vector result. Private on purpose (R1-15): no `Debug`, no `Serialize`,
/// no accessor; only [`Pos::dist`] leaves.
#[derive(Clone, Copy)]
struct Pos([f64; 3]);

impl Pos {
    fn parse(v: &str) -> Option<Pos> {
        let inner = v.strip_prefix('(')?.strip_suffix(')')?;
        let c: Vec<f64> = inner.split(", ").map(|x| x.parse::<f64>().ok().filter(|f| f.is_finite())).collect::<Option<_>>()?;
        (c.len() == 3).then(|| Pos([c[0], c[1], c[2]]))
    }
    fn dist(&self, o: &Pos) -> f64 {
        let d: f64 = (0..3).map(|i| (self.0[i] - o.0[i]).powi(2)).sum();
        d.sqrt()
    }
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Deltas between consecutive integer readbacks of one native.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IntSeries {
    pub native: &'static str,
    pub readbacks: u32,
    pub delta_min: Option<i64>,
    pub delta_max: Option<i64>,
    pub delta_mean: Option<f64>,
    /// Steps whose delta is exactly 1 (for `GET_FRAME_COUNT`: one pose per
    /// frame, the C2-lite tick coverage).
    pub deltas_of_one: u32,
}

/// Distances between consecutive vector readbacks of one native (R1-15).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VecSeries {
    pub native: &'static str,
    pub readbacks: u32,
    pub step_min: Option<f64>,
    pub step_max: Option<f64>,
    pub step_mean: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Segment {
    /// 1-based game session (the console's start line) this segment ran in.
    pub session: u32,
    /// `ViceConsole.run changed: <n> lines`.
    pub lines: u32,
    /// Lines echoed (`> …`) in this segment: equals `lines` when the
    /// script ran to its end.
    pub lines_run: u32,
    /// The echoed header's id and `results-from` (none for an empty file).
    pub id: Option<String>,
    pub results_from: Option<u32>,
    pub first_result: Option<u32>,
    pub results: u32,
    pub index_shift: bool,
    pub errors: u32,
    pub faults: u32,
    pub int_series: Vec<IntSeries>,
    pub vec_series: Vec<VecSeries>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConsoleFacts {
    pub lines: u32,
    pub sessions: u32,
    pub segments: Vec<Segment>,
    /// Lines echoed outside any script segment (typed in the console).
    pub typed_lines: u32,
    pub results_outside_segments: u32,
    pub errors_outside_segments: u32,
    pub unparsed: u32,
}

/// `[YYYY-MM-DD hh:mm:ss] ` → the message.
fn console_msg(l: &str) -> Option<&str> {
    let b = l.as_bytes();
    let ok = b.len() >= 22
        && b[0] == b'['
        && b[20] == b']'
        && b[21] == b' '
        && [1, 2, 3, 4, 6, 7, 9, 10, 12, 13, 15, 16, 18, 19].iter().all(|&i| b[i].is_ascii_digit())
        && b[5] == b'-'
        && b[8] == b'-'
        && b[11] == b' '
        && b[14] == b':'
        && b[17] == b':';
    ok.then(|| &l[22..])
}

fn is_error(m: &str) -> bool {
    m.starts_with("missing argument ")
        || m.starts_with("too many arguments")
        || (m.starts_with("argument ") && (m.contains(": can't read ") || m.contains(" is a vector3")))
        || m.starts_with("no native or command ")
        || m.ends_with(" is not in this game build")
        || is_fault(m)
}

fn is_fault(m: &str) -> bool {
    m.contains(" faulted (0x")
}

#[derive(Default)]
struct Acc {
    ints: BTreeMap<&'static str, Vec<i64>>,
    vecs: BTreeMap<&'static str, Vec<Pos>>,
}

/// The natives whose results are turned into derived numbers.
const INT_NATIVES: &[&str] = &["GET_FRAME_COUNT", "GET_GAME_TIMER"];
const VEC_NATIVES: &[&str] = &["GET_CAM_COORD", "GET_FINAL_RENDERED_CAM_COORD", "GET_ENTITY_COORDS", "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"];

fn finish(seg: &mut Segment, acc: Acc) {
    for (native, v) in acc.ints {
        let d: Vec<i64> = v.windows(2).map(|w| w[1].saturating_sub(w[0])).collect();
        seg.int_series.push(IntSeries {
            native,
            readbacks: v.len() as u32,
            delta_min: d.iter().min().copied(),
            delta_max: d.iter().max().copied(),
            delta_mean: (!d.is_empty()).then(|| r2(d.iter().map(|x| *x as f64).sum::<f64>() / d.len() as f64)),
            deltas_of_one: d.iter().filter(|x| **x == 1).count() as u32,
        });
    }
    for (native, v) in acc.vecs {
        let d: Vec<f64> = v.windows(2).map(|w| w[1].dist(&w[0])).collect();
        seg.vec_series.push(VecSeries {
            native,
            readbacks: v.len() as u32,
            step_min: d.iter().copied().reduce(f64::min).map(r2),
            step_max: d.iter().copied().reduce(f64::max).map(r2),
            step_mean: (!d.is_empty()).then(|| r2(d.iter().sum::<f64>() / d.len() as f64)),
        });
    }
    seg.index_shift = matches!((seg.results_from, seg.first_result), (Some(rf), Some(k)) if rf != k);
}

pub fn parse_console(lines: &[String]) -> ConsoleFacts {
    let mut f = ConsoleFacts { lines: lines.len() as u32, ..ConsoleFacts::default() };
    let mut cur: Option<(Segment, Acc)> = None;
    let mut pending: Option<&'static str> = None;
    let close = |cur: &mut Option<(Segment, Acc)>, f: &mut ConsoleFacts| {
        if let Some((mut s, acc)) = cur.take() {
            finish(&mut s, acc);
            f.segments.push(s);
        }
    };
    for l in lines {
        let Some(m) = console_msg(l) else {
            f.unparsed += 1;
            continue;
        };
        if m.starts_with("ViceHook console: type help.") {
            close(&mut cur, &mut f);
            f.sessions += 1;
            pending = None;
        } else if let Some(n) = m.strip_prefix("ViceConsole.run changed: ").and_then(|r| r.strip_suffix(" lines")).filter(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|c| c.is_ascii_digit())) {
            close(&mut cur, &mut f);
            let seg = Segment {
                session: f.sessions.max(1),
                lines: n.parse().unwrap_or(0),
                lines_run: 0,
                id: None,
                results_from: None,
                first_result: None,
                results: 0,
                index_shift: false,
                errors: 0,
                faults: 0,
                int_series: Vec::new(),
                vec_series: Vec::new(),
            };
            cur = Some((seg, Acc::default()));
            pending = None;
        } else if let Some(echo) = m.strip_prefix("> ") {
            match cur.as_mut() {
                Some((s, _)) => {
                    s.lines_run += 1;
                    if s.lines_run == 1 {
                        if let Some(h) = script::parse_header(echo) {
                            s.id = Some(h.id());
                            s.results_from = Some(h.results_from);
                        }
                    }
                }
                None => f.typed_lines += 1,
            }
            let name = echo.split(' ').next().unwrap_or("");
            pending = INT_NATIVES.iter().chain(VEC_NATIVES).copied().find(|n| *n == name);
        } else if let Some((k, v)) = m.strip_prefix('$').and_then(|r| r.split_once(" = ")) {
            let Ok(k) = k.parse::<u32>() else {
                f.unparsed += 1;
                continue;
            };
            match cur.as_mut() {
                Some((s, acc)) => {
                    s.results += 1;
                    s.first_result.get_or_insert(k);
                    match pending.take() {
                        Some(n) if INT_NATIVES.contains(&n) => {
                            if let Ok(x) = v.parse::<i64>() {
                                acc.ints.entry(n).or_default().push(x);
                            }
                        }
                        Some(n) => {
                            if let Some(p) = Pos::parse(v) {
                                acc.vecs.entry(n).or_default().push(p);
                            }
                        }
                        None => {}
                    }
                }
                None => f.results_outside_segments += 1,
            }
        } else if m == "done" || m == "noted in ViceConsole.log" {
            // known, no number
        } else if is_error(m) {
            match cur.as_mut() {
                Some((s, _)) => {
                    s.errors += 1;
                    if is_fault(m) {
                        s.faults += 1;
                    }
                }
                None => f.errors_outside_segments += 1,
            }
        } else {
            f.unparsed += 1;
        }
    }
    close(&mut cur, &mut f);
    f
}

// ---------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodeCount {
    pub code: &'static str,
    /// H hard, S soft, I info, F fail-closed (deep-dive §6 letters plus F).
    pub severity: &'static str,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Analysis {
    pub schema: &'static str,
    pub hook_log: FileStatus,
    pub console_log: FileStatus,
    pub hook: Option<HookFacts>,
    pub console: Option<ConsoleFacts>,
    pub codes: Vec<CodeCount>,
}

impl Analysis {
    /// 0 analysed, 2 neither log present, 3 a log refused (fail closed).
    pub fn exit(&self) -> u8 {
        if self.hook_log.refused() || self.console_log.refused() {
            3
        } else if self.hook.is_none() && self.console.is_none() {
            2
        } else {
            0
        }
    }
}

/// Analyse already-read logs (each `Err` is its read status).
pub fn analyze(hook: Result<Vec<String>, FileStatus>, console: Result<Vec<String>, FileStatus>) -> Analysis {
    let (hs, h) = match hook {
        Ok(l) => (FileStatus::Ok, Some(parse_hook(&l))),
        Err(s) => (s, None),
    };
    let (cs, c) = match console {
        Ok(l) => (FileStatus::Ok, Some(parse_console(&l))),
        Err(s) => (s, None),
    };
    let mut codes = Vec::new();
    let mut add = |code: &'static str, severity: &'static str, count: u32| {
        if count > 0 {
            codes.push(CodeCount { code, severity, count });
        }
    };
    for s in [hs, cs] {
        if s.refused() {
            add(s.code().unwrap_or("VH_LOG_UNREADABLE"), "F", 1);
        }
    }
    let seg_sum = |g: &dyn Fn(&Segment) -> u32| c.as_ref().map_or(0, |c| c.segments.iter().map(g).sum::<u32>());
    let hook_faults = h.as_ref().map_or(0, |h| h.faults);
    add("VICEHOOK_FAULT", "H", hook_faults + seg_sum(&|s| s.faults));
    add("VH_OFF", "H", h.as_ref().map_or(0, |h| h.stays_off));
    add("VH_BUILD_UNKNOWN", "H", u32::from(h.as_ref().is_some_and(|h| h.build_known == Some(false))));
    add("VH_PLUGIN_LOADED", "H", h.as_ref().map_or(0, |h| h.plugin_lines));
    add("VH_THREAD_REELECTED", "S", h.as_ref().map_or(0, |h| h.thread_reelections));
    add("VH_SCRIPT_ERROR", "S", seg_sum(&|s| s.errors) + c.as_ref().map_or(0, |c| c.errors_outside_segments));
    add("VH_SCRIPT_INDEX_SHIFT", "S", seg_sum(&|s| u32::from(s.index_shift)));
    add("VH_UNPARSED", "I", h.as_ref().map_or(0, |h| h.unparsed) + c.as_ref().map_or(0, |c| c.unparsed));
    Analysis { schema: ANALYZE_SCHEMA, hook_log: hs, console_log: cs, hook: h, console: c, codes }
}

/// Read both logs of `dir` and analyse them.
pub fn analyze_dir(dir: &Path) -> Analysis {
    analyze(read_log(dir, HOOK_LOG), read_log(dir, CONSOLE_LOG))
}

fn status_word(s: FileStatus) -> &'static str {
    s.code().unwrap_or("OK")
}

fn opt<T: std::fmt::Display>(o: &Option<T>) -> String {
    o.as_ref().map_or("-".into(), |x| x.to_string())
}

/// The human report (derived numbers and codes only).
pub fn human(a: &Analysis) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let _ = writeln!(o, "ViceHook.log: {}", status_word(a.hook_log));
    if let Some(h) = &a.hook {
        let build = match h.build_known {
            Some(true) => "known",
            Some(false) => "UNKNOWN",
            None => "-",
        };
        let yn = |b: bool| if b { "yes" } else { "no" };
        let _ = writeln!(o, "  version {}, build {build}, natives bound {}, tick hook {}, ready {}", opt(&h.version), opt(&h.natives_bound), yn(h.tick_hook), yn(h.ready));
        if !h.tick_rates.is_empty() {
            let r: Vec<String> = h.tick_rates.iter().map(|x| format!("{x:.1}")).collect();
            let _ = writeln!(o, "  script ticks per second: {}", r.join(", "));
        }
        let _ = writeln!(o, "  faults {}, stays-off {}, thread elections {}, re-elections {}, plugin lines {}, no .asi plugins {}, unparsed {}", h.faults, h.stays_off, h.thread_elections, h.thread_reelections, h.plugin_lines, yn(h.no_asi_plugins), h.unparsed);
    }
    let _ = writeln!(o, "ViceConsole.log: {}", status_word(a.console_log));
    if let Some(c) = &a.console {
        let _ = writeln!(o, "  sessions {}, segments {}, typed lines {}, results outside segments {}, unparsed {}", c.sessions, c.segments.len(), c.typed_lines, c.results_outside_segments, c.unparsed);
        for (i, s) in c.segments.iter().enumerate() {
            let range = match (s.first_result, s.results) {
                (Some(k), n) if n > 0 => format!("results ${k}..${}", k + n - 1),
                _ => "no results".into(),
            };
            let _ = writeln!(
                o,
                "  segment {} (session {}): {}, {}/{} lines run, {range}, results-from {}{}, errors {}, faults {}",
                i + 1,
                s.session,
                s.id.as_deref().unwrap_or("(no header)"),
                s.lines_run,
                s.lines,
                opt(&s.results_from),
                if s.index_shift { " INDEX SHIFT" } else { "" },
                s.errors,
                s.faults
            );
            for x in &s.int_series {
                let _ = writeln!(o, "    {}: {} readbacks, delta {}..{} (mean {}), deltas of 1: {}", x.native, x.readbacks, opt(&x.delta_min), opt(&x.delta_max), opt(&x.delta_mean), x.deltas_of_one);
            }
            for x in &s.vec_series {
                let _ = writeln!(o, "    {}: {} readbacks, step distance {}..{} m (mean {})", x.native, x.readbacks, opt(&x.step_min), opt(&x.step_max), opt(&x.step_mean));
            }
        }
    }
    if a.codes.is_empty() {
        o.push_str("codes: none\n");
    } else {
        let c: Vec<String> = a.codes.iter().map(|c| format!("{} ({}) x{}", c.code, c.severity, c.count)).collect();
        let _ = writeln!(o, "codes: {}", c.join(", "));
    }
    // Every value above is derived or validated; strip controls per line anyway.
    o.lines().map(|l| mbench_core::sanitize_display(l) + "\n").collect()
}
