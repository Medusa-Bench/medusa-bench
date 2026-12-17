// SPDX-License-Identifier: GPL-3.0-or-later
//! Streaming pass over a play.log: envelope handling, grammars, window
//! assembly. Fail-closed: a meter-family line that misses its exact grammar is
//! counted, never turned into a partial number. Nothing here writes or opens
//! anything; the caller hands in a reader.

use crate::analyze::{self, Break, Extras};
use crate::grammar::{epoch_ms, grammar, is_meter_family, num, Grammar, LogConfig};
use mbench_core::{
    sanitize_display, Intervals, LogEvent, LogEventKind, ManifestState, MeterWindow, OptiFgKey, SafeDate, SafeHex, SafeTarget, SafeToken, SafeVersion, UnparsedCounts, Vram,
    WindowsDoc, BY_TARGET_MAX, IN_WORLD_DRAWS, WINDOWS_SCHEMA,
};
use mbench_detect::playlog::{LINE_CAP, TOTAL_CAP};
use serde::Serialize;
use std::io::{BufRead, BufReader, Read};

/// Bytes of a over-long line kept so it can still be recognised as a meter line.
const HEAD: usize = 4096;

/// Personal facts, printed only with `--include-private` (never self-tested).
#[derive(Debug, Clone, Default, Serialize)]
pub struct PrivateLogFacts {
    pub first_timestamp: Option<String>,
    pub last_timestamp: Option<String>,
    pub dstorage_dir: Option<String>,
}

pub struct Parsed {
    pub doc: WindowsDoc,
    pub private: PrivateLogFacts,
}

/// Like S1's `next_line`, but keeps the first `HEAD` bytes of a long line.
fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, long: &mut bool) -> std::io::Result<usize> {
    buf.clear();
    *long = false;
    let mut consumed = 0;
    loop {
        let avail = r.fill_buf()?;
        if avail.is_empty() {
            return Ok(consumed);
        }
        let (take, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (avail.len(), false),
        };
        if !*long {
            if buf.len() + take > LINE_CAP {
                *long = true;
                let keep = HEAD.saturating_sub(buf.len()).min(take);
                buf.extend_from_slice(&avail[..keep]);
                buf.truncate(HEAD);
            } else {
                buf.extend_from_slice(&avail[..take]);
            }
        }
        r.consume(take);
        consumed += take;
        if done {
            return Ok(consumed);
        }
    }
}

struct PendingIv {
    target: String,
    since: u8,
    n: u32,
    iv: Intervals,
}

struct PendingMem {
    target: String,
    since: u8,
    idx: usize,
}

#[derive(Default)]
struct State {
    cfg: LogConfig,
    unparsed: UnparsedCounts,
    windows: Vec<MeterWindow>,
    events: Vec<LogEvent>,
    origin: Option<i64>,
    last_t: i64,
    session_date: Option<String>,
    private: PrivateLogFacts,
    pend_iv: Option<PendingIv>,
    pend_mem: Option<PendingMem>,
    canonical: u32,
    victory: u32,
    ds_count: u32,
    wm_count: u32,
    session_marks: Vec<usize>,
    breaks: Vec<Break>,
    frame_rate: Option<u32>,
    selected_interval_ms: Option<f64>,
}

/// An event line's `after_seq`: the last window assembled so far.
fn after_seq(n: usize) -> Option<u32> {
    n.checked_sub(1).map(|i| i as u32)
}

impl State {
    fn event(&mut self, kind: LogEventKind) {
        let a = after_seq(self.windows.len());
        self.events.push(LogEvent { kind, after_seq: a, t_ms: self.last_t });
    }

    fn by_target(&mut self, target: &str) {
        match SafeTarget::new(target) {
            Some(k) if self.unparsed.by_target.contains_key(&k) || self.unparsed.by_target.len() < BY_TARGET_MAX => {
                *self.unparsed.by_target.entry(k).or_insert(0) += 1;
            }
            _ => self.unparsed.by_target_overflow += 1,
        }
    }

    fn orphan_iv(&mut self) {
        if self.pend_iv.take().is_some() {
            self.unparsed.meter_orphan += 1;
        }
    }

    /// Age the pending assembly state: a follow-up must be among the next 3
    /// lines of the same target.
    fn age(&mut self, target: &str) {
        if let Some(p) = &mut self.pend_iv {
            if p.target == target {
                p.since += 1;
            }
        }
        if self.pend_iv.as_ref().is_some_and(|p| p.since > 3) {
            self.orphan_iv();
        }
        if let Some(p) = &mut self.pend_mem {
            if p.target == target {
                p.since += 1;
            }
        }
        if self.pend_mem.as_ref().is_some_and(|p| p.since > 3) {
            self.pend_mem = None;
        }
    }

    fn meter_fail(&mut self) {
        self.unparsed.meter += 1;
    }

    fn e1(&mut self, g: &Grammar, t_ms: i64, level: &str, target: &str, msg: &str, long: bool) {
        self.last_t = t_ms;
        let first = target.split("::").next().unwrap_or("");
        let host = target.ends_with("::host");
        if long {
            // Content is dropped; a meter-family head still fails closed.
            if host && is_meter_family(msg) {
                self.meter_fail();
            }
            return;
        }
        self.age(target);
        if msg.starts_with("panicked at") || target == "panic" {
            self.event(LogEventKind::Panic);
            return;
        }
        let larpish = self.cfg.matches_crash_prefix(first);
        if larpish && matches!(level, "ERROR" | "WARN") {
            let up = msg.to_uppercase();
            if msg.contains("device removed: ") || up.contains("0X887A0005") || up.contains("0X887A0006") {
                self.event(LogEventKind::DeviceRemoved);
                return;
            }
        }
        if !self.cfg.matches_target(first) {
            self.unparsed.foreign_target += 1;
            return;
        }
        let ok = if host {
            return self.meter_line(g, t_ms, target, msg);
        } else if target.ends_with("::sessionwatch") {
            self.sessionwatch(g, msg)
        } else if target.ends_with("::pipeline::make") {
            self.pipeline_make(g, msg)
        } else if target.ends_with("::pipeline::manifest") {
            self.manifest(g, msg)
        } else if target.ends_with("::frame") {
            self.frame_interval(g, msg)
        } else if target.ends_with("::dstorage::store") {
            self.dstorage(g, msg)
        } else {
            false
        };
        if !ok {
            self.by_target(target);
        }
    }

    fn meter_line(&mut self, g: &Grammar, t_ms: i64, target: &str, msg: &str) {
        if let Some(c) = g.iv.captures(msg) {
            let p = |i: usize| num(&c[i]);
            let parsed = (|| {
                let n: u32 = c[1].parse().ok().filter(|n| *n > 0)?;
                let iv = Intervals { shortest: p(2)?, p50: p(3)?, p95: p(4)?, p99: p(5)?, longest: p(6)?, step_p50: p(7)?, step_p95: p(8)?, step_max: p(9)? };
                Some((n, iv))
            })();
            match parsed {
                Some((n, iv)) => {
                    self.orphan_iv();
                    self.pend_iv = Some(PendingIv { target: target.to_string(), since: 0, n, iv });
                }
                None => self.meter_fail(),
            }
        } else if let Some(c) = g.fps.captures(msg) {
            let parsed = (|| {
                let fps = num(&c[1]).filter(|v| *v > 0.0)?;
                let mspf = num(&c[2])?;
                for i in 3..=8 {
                    num(&c[i])?;
                }
                let busy = match c.get(13) {
                    Some(b) => Some(b.as_str().parse::<u8>().ok().filter(|v| *v <= 100)?),
                    None => None,
                };
                Some((fps, mspf, c[9].parse::<u32>().ok()?, c[10].parse::<u32>().ok()?, c[11].parse::<u32>().ok()?, c[12].parse::<u32>().ok()?, busy))
            })();
            let Some((fps, mspf, draws, dropped, being_made, indirect, busy)) = parsed else { return self.meter_fail() };
            let (n_frames, iv) = match self.pend_iv.take() {
                Some(p) if p.target == target => (Some(p.n), Some(p.iv)),
                other => {
                    if other.is_some() {
                        self.unparsed.meter_orphan += 1;
                    }
                    (None, None)
                }
            };
            self.canonical += 1;
            self.push_window(target, MeterWindow { seq: 0, t_end_ms: t_ms, n_frames, fps, ms_per_frame: mspf, draws: Some(draws), busy_pct: busy, dropped: Some(dropped), being_made: Some(being_made), indirect: Some(indirect), iv, vram: None, segment: 0, in_world: false, in_break: false });
        } else if let Some(c) = g.fps_v.captures(msg) {
            let parsed = (|| {
                let fps = num(&c[1]).filter(|v| *v > 0.0)?;
                let mspf = num(&c[2])?;
                num(&c[3])?;
                let busy = c[8].parse::<u8>().ok().filter(|v| *v <= 100)?;
                c[9].parse::<u32>().ok()?;
                Some((fps, mspf, c[4].parse::<u32>().ok()?, c[5].parse::<u32>().ok()?, c[6].parse::<u32>().ok()?, c[7].parse::<u32>().ok()?, busy))
            })();
            let Some((fps, mspf, draws, dropped, being_made, indirect, busy)) = parsed else { return self.meter_fail() };
            self.orphan_iv();
            self.victory += 1;
            self.push_window(target, MeterWindow { seq: 0, t_end_ms: t_ms, n_frames: None, fps, ms_per_frame: mspf, draws: Some(draws), busy_pct: Some(busy), dropped: Some(dropped), being_made: Some(being_made), indirect: Some(indirect), iv: None, vram: None, segment: 0, in_world: false, in_break: false });
        } else if let Some(c) = g.mem.captures(msg) {
            let p = |i: usize| c[i].parse::<u32>().ok();
            let Some(vram) = (|| Some(Vram { local_used_mb: p(1)?, local_budget_mb: p(2)?, shared_used_mb: p(3)?, shared_total_mb: p(4)? }))() else {
                return self.meter_fail();
            };
            match self.pend_mem.take() {
                Some(pm) if pm.target == target => self.windows[pm.idx].vram = Some(vram),
                _ => self.unparsed.meter_orphan += 1,
            }
        } else if is_meter_family(msg) {
            self.meter_fail();
        } else {
            self.by_target(target);
        }
    }

    fn push_window(&mut self, target: &str, mut w: MeterWindow) {
        w.seq = self.windows.len() as u32;
        self.pend_mem = Some(PendingMem { target: target.to_string(), since: 0, idx: self.windows.len() });
        self.windows.push(w);
    }

    fn sessionwatch(&mut self, g: &Grammar, msg: &str) -> bool {
        if let Some(c) = g.sw_min.captures(msg) {
            let (Ok(minute), Some(fps), Some(wait)) = (c[1].parse(), num(&c[2]), num(&c[3])) else { return false };
            self.event(LogEventKind::SessionMinute { minute, fps: Some(fps), gpu_wait_ms: Some(wait) });
            true
        } else if let Some(c) = g.sw_min0.captures(msg) {
            let Ok(minute) = c[1].parse() else { return false };
            self.event(LogEventKind::SessionMinute { minute, fps: None, gpu_wait_ms: None });
            true
        } else if let Some(c) = g.sw_brk.captures(msg) {
            let (Ok(index), Ok(seconds)) = (c[1].parse(), c[2].parse::<u32>()) else { return false };
            // The line is printed after `since` seconds of the world following the
            // break, when it says so; the break itself ended that long before.
            let since = c.get(3).and_then(|m| m.as_str().parse::<u32>().ok()).unwrap_or(0);
            self.breaks.push(Break { t_line_ms: self.last_t, seconds, since_s: since });
            self.event(LogEventKind::SceneBreak { index, seconds });
            true
        } else {
            false
        }
    }

    fn pipeline_make(&mut self, g: &Grammar, msg: &str) -> bool {
        if let Some(c) = g.pw.captures(msg) {
            let rest = &msg[c.get(0).map_or(0, |m| m.end()) - 1..];
            let (Ok(ms), Some(f)) = (c[1].parse::<u32>(), g.pw_frame.captures(rest)) else { return false };
            let Ok(frame) = f[1].parse::<u64>() else { return false };
            self.event(LogEventKind::PipelineWait { ms, frame });
            true
        } else if let Some(m) = g.pready.find(msg) {
            let rest = &msg[m.end() - 1..];
            let mut v = [0u64; 5];
            for (i, (_, r)) in g.kv.iter().enumerate() {
                match r.captures(rest).and_then(|c| c[1].parse::<u64>().ok()) {
                    Some(x) => v[i] = x,
                    None => return false,
                }
            }
            self.event(LogEventKind::PipelinesReady { made: v[0], created_without_blob: v[1], loaded_with_blob: v[2], skipped_with_blob: v[3], manifest_skipped: v[4] });
            true
        } else {
            false
        }
    }

    fn manifest(&mut self, g: &Grammar, msg: &str) -> bool {
        if !msg.starts_with("pipeline warm manifest:") {
            return false;
        }
        let state = match g.wm.captures(msg).map(|c| c[1].to_string()).as_deref() {
            Some("loaded") => ManifestState::Loaded,
            Some("off") => ManifestState::Off,
            Some("not read") => ManifestState::NotRead,
            Some("no entries") => ManifestState::NoEntries,
            _ => ManifestState::Unknown,
        };
        self.wm_count += 1;
        if self.wm_count >= 2 {
            self.session_marks.push(self.windows.len());
        }
        self.event(LogEventKind::WarmManifest { state });
        true
    }

    fn frame_interval(&mut self, g: &Grammar, msg: &str) -> bool {
        let Some(c) = g.fi.captures(msg) else { return false };
        let (Some(requested_ms), Some(selected_ms)) = (num(&c[1]), num(&c[2])) else { return false };
        self.selected_interval_ms = Some(selected_ms).filter(|v| *v > 0.0);
        self.event(LogEventKind::FrameInterval { requested_ms, selected_ms });
        true
    }

    fn dstorage(&mut self, g: &Grammar, msg: &str) -> bool {
        let Some(c) = g.ds.captures(msg) else { return false };
        let (Ok(entries), Ok(mb), Ok(cap_gb), Ok(bad_records)) = (c[2].parse(), c[3].parse(), c[4].parse(), c[5].parse()) else { return false };
        // The dir value is a path: kept for --include-private only.
        if self.private.dstorage_dir.is_none() {
            self.private.dstorage_dir = Some(sanitize_display(&c[1]));
        }
        self.ds_count += 1;
        if self.ds_count >= 2 {
            self.session_marks.push(self.windows.len());
        }
        self.event(LogEventKind::DstorageStore { entries, mb, cap_gb, bad_records });
        true
    }

    fn e2(&mut self, g: &Grammar, msg: &str) {
        if let Some(c) = g.o_load.captures(msg) {
            if let Some(version) = SafeVersion::new(&c[1]) {
                let commit = c.get(2).and_then(|m| SafeHex::new(m.as_str()));
                self.event(LogEventKind::OptiLoaded { version, commit });
            }
        } else if let Some(c) = g.o_fg.captures(msg) {
            let key = match &c[1] {
                "Enabled" => OptiFgKey::Enabled,
                "FGInput" => OptiFgKey::FGInput,
                _ => OptiFgKey::FGOutput,
            };
            if let Some(value) = SafeToken::new(&c[2]) {
                self.event(LogEventKind::OptiFgConfig { key, value });
            }
        } else if g.o_jump.is_match(msg) {
            self.event(LogEventKind::OptiFrameCountJump);
        } else if g.o_ups.is_match(msg) {
            self.unparsed.opti_upscaler_lines += 1;
        }
    }
}

/// Read every line of a play.log stream into the parser state (no analysis yet).
fn read_state<R: Read>(src: R, cfg: &LogConfig) -> State {
    let g = grammar();
    let mut st = State { cfg: cfg.clone(), ..Default::default() };
    let mut r = BufReader::with_capacity(1 << 16, src.take(TOTAL_CAP + 1));
    let mut buf = Vec::new();
    let mut long = false;
    let mut total = 0u64;
    while let Ok(n) = read_line(&mut r, &mut buf, &mut long) {
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > TOTAL_CAP {
            st.unparsed.truncated = true;
            break;
        }
        st.unparsed.lines += 1;
        if long {
            st.unparsed.long_lines += 1;
        }
        let raw = String::from_utf8_lossy(&buf);
        if !long && (raw.contains('\u{FFFD}') || raw.contains('\0')) {
            st.unparsed.undecodable_lines += 1;
            continue;
        }
        let line = g.ansi.replace_all(raw.trim_end_matches(['\r', '\n']), "");
        if let Some(c) = g.e1.captures(&line) {
            let Some(abs) = epoch_ms(&c[1], &c[2], &c[3], &c[4], c.get(5).map(|m| m.as_str())) else {
                st.unparsed.no_envelope += 1;
                continue;
            };
            let origin = *st.origin.get_or_insert(abs);
            if st.session_date.is_none() {
                st.session_date = Some(c[1].to_string());
                st.private.first_timestamp = Some(sanitize_display(&line[..line.find(' ').unwrap_or(line.len())]));
            }
            if !long {
                st.private.last_timestamp = Some(sanitize_display(&line[..line.find(' ').unwrap_or(line.len())]));
            }
            st.e1(g, abs - origin, &c[6], &c[7], &c[8], long);
        } else if long {
            // Nothing recognisable in the head of a long line.
        } else if let Some(c) = g.e2.captures(&line) {
            st.e2(g, &c[7]);
        } else {
            st.unparsed.no_envelope += 1;
            if st.frame_rate.is_none() {
                st.frame_rate = g.launch_rate.captures(&line).and_then(|c| c[1].parse().ok());
            }
        }
    }
    st.orphan_iv();
    st
}

/// Test hook: the windows and scene breaks exactly as `analyze` receives them.
#[cfg(test)]
pub(crate) fn windows_and_breaks<R: Read>(src: R) -> (Vec<MeterWindow>, Vec<Break>) {
    let st = read_state(src, &LogConfig::default());
    (st.windows, st.breaks)
}

/// Parse a play.log stream with a launcher profile's log config. Never panics
/// on hostile input by design; the CLI also runs this under `catch_unwind` (SR7).
pub fn parse_reader_with<R: Read>(src: R, cfg: &LogConfig) -> Parsed {
    let mut st = read_state(src, cfg);
    let variant = analyze::variant_with(st.canonical, st.victory, &st.cfg.grammar);
    let extras = Extras { breaks: &st.breaks, session_marks: &st.session_marks, selected_interval_ms: st.selected_interval_ms.or(st.frame_rate.filter(|f| *f > 0).map(|f| 1000.0 / f as f64)) };
    let (segments, derived, flags) = analyze::analyze(&mut st.windows, &st.events, &st.unparsed, &extras);
    let mut events = st.events;
    events.extend(derived);
    events.sort_by_key(|e| e.t_ms);
    Parsed {
        doc: WindowsDoc {
            schema: mbench_core::SafeSchema::new(WINDOWS_SCHEMA).expect("schema id"),
            variant,
            session_date: st.session_date.as_deref().and_then(SafeDate::new),
            in_world_draws: IN_WORLD_DRAWS,
            windows: st.windows,
            events,
            segments,
            unparsed: st.unparsed,
            flags,
        },
        private: st.private,
    }
}

/// Parse a play.log stream with the default larp runtime config.
pub fn parse_reader<R: Read>(src: R) -> Parsed {
    parse_reader_with(src, &LogConfig::default())
}

/// Parse a play.log stream with the log config of a launcher profile id
/// (unknown id: fail closed to the default larp config).
pub fn parse_reader_for_profile<R: Read>(src: R, profile_id: &str) -> Parsed {
    let cfg = LogConfig::for_profile_id(profile_id).unwrap_or_default();
    parse_reader_with(src, &cfg)
}
