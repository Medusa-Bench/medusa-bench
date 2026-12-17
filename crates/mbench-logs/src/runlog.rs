// SPDX-License-Identifier: GPL-3.0-or-later
//! The structured per-run log, `mbench.log.jsonl` (schema `mbench-log/1`, R25 §2.1).
//!
//! One JSON object per line: `t_ms` (since the log was opened), `run_id`,
//! `level` (TRACE..FATAL, OTel names; INFO is the default threshold), `src`,
//! `stage`, `scene`, a stable `code` and typed `attrs`. The first line is
//! always `RUN_START`, the last always `RUN_END`.
//!
//! Off the hot path: callers only push a small struct into a channel; a
//! background thread owns the buffer. Nothing is serialized or written until
//! [`RunLog::finish`], which returns the bytes; the caller writes them through
//! `mbench_detect::out` (this crate has no write API, SR11). A run that is
//! logged at TRACE is marked `comparable: false` in `RUN_START`.

use serde_json::{json, Map, Value};
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

pub const SCHEMA: &str = "mbench-log/1";
pub const FILE: &str = "lbench.log.jsonl";
/// Entries kept between RUN_START and RUN_END; the rest are only counted.
pub const MAX_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
            Level::Fatal => "FATAL",
        }
    }

    /// OpenTelemetry severity number of the level's first value.
    pub fn severity(self) -> u8 {
        match self {
            Level::Trace => 1,
            Level::Debug => 5,
            Level::Info => 9,
            Level::Warn => 13,
            Level::Error => 17,
            Level::Fatal => 21,
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        Some(match s.trim().to_ascii_uppercase().as_str() {
            "TRACE" => Level::Trace,
            "DEBUG" => Level::Debug,
            "INFO" => Level::Info,
            "WARN" => Level::Warn,
            "ERROR" => Level::Error,
            "FATAL" => Level::Fatal,
            _ => return None,
        })
    }
}

/// Typed attributes of one entry.
pub type Attrs = Map<String, Value>;

/// Build [`Attrs`] from `(name, value)` pairs.
pub fn attrs<const N: usize>(pairs: [(&str, Value); N]) -> Attrs {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

struct Entry {
    t_ms: u64,
    level: Level,
    src: &'static str,
    stage: &'static str,
    scene: Option<u32>,
    code: &'static str,
    attrs: Attrs,
}

enum Msg {
    Ev(Entry),
    Stop,
}

/// The open log of one run.
pub struct RunLog {
    tx: Sender<Msg>,
    handle: Option<JoinHandle<(Vec<Entry>, u64)>>,
    t0: Instant,
    min: Level,
}

impl RunLog {
    /// Open the log and write `RUN_START` (`header` holds facts known at start,
    /// e.g. pack id, adapter). `min` is the lowest level kept.
    pub fn start(min: Level, header: Attrs) -> RunLog {
        let (tx, rx) = channel::<Msg>();
        let handle = std::thread::spawn(move || {
            let mut v: Vec<Entry> = Vec::new();
            let mut dropped = 0u64;
            while let Ok(Msg::Ev(e)) = rx.recv() {
                if matches!(e.code, "RUN_START" | "RUN_END") || v.len() < MAX_ENTRIES {
                    v.push(e);
                } else {
                    dropped += 1;
                }
            }
            (v, dropped)
        });
        let log = RunLog { tx, handle: Some(handle), t0: Instant::now(), min };
        let mut h = header;
        h.insert("schema".into(), json!(SCHEMA));
        h.insert("tool_version".into(), json!(env!("CARGO_PKG_VERSION")));
        h.insert("min_level".into(), json!(min.as_str()));
        // A TRACE run is slower and bigger: not comparable (R25 §2.1 item 6).
        h.insert("comparable".into(), json!(min > Level::Debug));
        log.push(Entry { t_ms: 0, level: Level::Info, src: "lbench", stage: "start", scene: None, code: "RUN_START", attrs: h }, true);
        log
    }

    /// The threshold from `MBENCH_LOG_LEVEL`, INFO when unset or unknown.
    pub fn level_from_env() -> Level {
        mbench_detect::sys::env_knob("MBENCH_LOG_LEVEL").and_then(|s| Level::parse(&s.to_string_lossy())).unwrap_or(Level::Info)
    }

    fn push(&self, mut e: Entry, force: bool) {
        if e.level < self.min && !force {
            return;
        }
        e.t_ms = self.t0.elapsed().as_millis() as u64;
        let _ = self.tx.send(Msg::Ev(e));
    }

    /// Record one event (dropped when below the threshold).
    pub fn event(&self, level: Level, src: &'static str, stage: &'static str, scene: Option<u32>, code: &'static str, attrs: Attrs) {
        self.push(Entry { t_ms: 0, level, src, stage, scene, code, attrs }, false);
    }

    pub fn info(&self, stage: &'static str, code: &'static str, attrs: Attrs) {
        self.event(Level::Info, "lbench", stage, None, code, attrs);
    }

    /// Write `RUN_END` (always), stop the thread and return the JSONL bytes.
    /// `run_id` is stamped on every line here.
    pub fn finish(mut self, run_id: &str, status: &str, mut end: Attrs) -> Vec<u8> {
        let level = match status {
            "ok" => Level::Info,
            "invalid" => Level::Warn,
            "aborted" => Level::Fatal,
            _ => Level::Error,
        };
        end.insert("status".into(), json!(status));
        self.push(Entry { t_ms: 0, level, src: "lbench", stage: "end", scene: None, code: "RUN_END", attrs: end }, true);
        let _ = self.tx.send(Msg::Stop);
        let (mut entries, dropped) = self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default();
        if dropped > 0 {
            if let Some(last) = entries.last_mut() {
                last.attrs.insert("dropped_entries".into(), json!(dropped));
            }
        }
        render(run_id, &entries)
    }
}

impl Drop for RunLog {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn render(run_id: &str, entries: &[Entry]) -> Vec<u8> {
    let mut out = String::new();
    for e in entries {
        let line = json!({
            "t_ms": e.t_ms,
            "run_id": run_id,
            "level": e.level.as_str(),
            "sev": e.level.severity(),
            "src": e.src,
            "stage": e.stage,
            "scene": e.scene,
            "code": e.code,
            "attrs": e.attrs,
        });
        out.push_str(&line.to_string());
        out.push('\n');
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(b: &[u8]) -> Vec<Value> {
        String::from_utf8(b.to_vec()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn header_footer_and_fields() {
        let log = RunLog::start(Level::Info, attrs([("pack", json!("p1"))]));
        log.info("launch", "TOOL_SPAWNED", attrs([("soak_min", json!(3))]));
        log.event(Level::Debug, "lbench", "launch", None, "HIDDEN", Attrs::new());
        log.event(Level::Warn, "lbench", "measure", Some(2), "FOCUS_LOST", attrs([("n", json!(1u32))]));
        let l = lines(&log.finish("director-1", "ok", Attrs::new()));
        assert_eq!(l.len(), 4);
        assert_eq!(l[0]["code"], "RUN_START");
        assert_eq!(l[0]["attrs"]["schema"], SCHEMA);
        assert_eq!(l[0]["attrs"]["comparable"], true);
        assert_eq!(l[3]["code"], "RUN_END");
        assert_eq!(l[3]["attrs"]["status"], "ok");
        assert_eq!(l[2]["scene"], 2);
        assert_eq!(l[2]["level"], "WARN");
        assert_eq!(l[2]["sev"], 13);
        for x in &l {
            for k in ["t_ms", "run_id", "level", "src", "stage", "scene", "code", "attrs"] {
                assert!(x.get(k).is_some(), "{k}");
            }
            assert_eq!(x["run_id"], "director-1");
        }
        assert!(l.windows(2).all(|w| w[0]["t_ms"].as_u64() <= w[1]["t_ms"].as_u64()));
    }

    #[test]
    fn trace_run_is_not_comparable_and_keeps_trace() {
        let log = RunLog::start(Level::Trace, Attrs::new());
        log.event(Level::Trace, "lbench", "poll", None, "TICK", Attrs::new());
        let l = lines(&log.finish("r", "error", Attrs::new()));
        assert_eq!(l[0]["attrs"]["comparable"], false);
        assert_eq!(l[1]["level"], "TRACE");
        assert_eq!(l[2]["level"], "ERROR");
    }

    #[test]
    fn footer_survives_overflow() {
        let log = RunLog::start(Level::Info, Attrs::new());
        for _ in 0..MAX_ENTRIES + 10 {
            log.info("x", "SPAM", Attrs::new());
        }
        let l = lines(&log.finish("r", "aborted", Attrs::new()));
        let last = l.last().unwrap();
        assert_eq!(last["code"], "RUN_END");
        assert_eq!(last["level"], "FATAL");
        assert!(last["attrs"]["dropped_entries"].as_u64().unwrap() >= 10);
    }

    #[test]
    fn levels() {
        assert_eq!(Level::parse(" warn "), Some(Level::Warn));
        assert_eq!(Level::parse("loud"), None);
        assert!(Level::Fatal > Level::Info);
    }
}
