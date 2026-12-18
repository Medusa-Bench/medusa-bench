// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-window meter fps of one Director run: a Rust port of
//! `tools/vs-window-fps.py` (V1-5b.VS, SECVS-15). Pure text in, facts out.
//!
//! Director time t (ms) = the ViceHook thread-election wall time + t, with a 1 s
//! tolerance on both window edges. A meter line covers the interval since the
//! previous meter line and counts for a window only if that whole interval lies
//! inside [open + 1 s, close - 1 s]. Fail closed: any doubt excludes the window.

use crate::metrics::{PipelineStats, VramHeadroom};
use serde::Serialize;
use std::collections::BTreeMap;

pub const ALIGN_TOL_MS: i64 = 1000;
/// S-GENERIC v2: the engine family whose names a run's logs carry when the run
/// recorded none (`larp_gpu::host`, `larp: unhandled exception`).
pub const DEFAULT_FAMILY: &str = "larp";
pub const MIN_LINES: usize = 6;
pub const WORLD_DRAWS: u32 = 500;
/// A-4: a window's first-to-lowest budget fall (share of the first) that sets `vram_drop`
/// (the same 5 % as `analyze-log`'s `VRAM_BUDGET_DROPPED`).
pub const VRAM_DROP_FRAC: f64 = 0.05;
/// FIX2: the per-window Director budget (mirrors
/// `mbench_vicehook::director_log::self_over_budget`): a window's own `SELF`
/// total over this share of its QPC time (ppm; 10,000 = 1%), or more than
/// [`BUDGET_SLOW_STEPS`] steps in the histogram's open bucket (> 1 ms),
/// excludes that window only (`DIRECTOR_BUDGET`).
const BUDGET_WINDOW_PPM: u64 = 10_000;
const BUDGET_SLOW_STEPS: u64 = 10;
/// 0.1.1: the saturation of the Director's `clamp_ms` (mirrors
/// `mbench_vicehook::director_log::CLAMP_MAX_MS`, `director/director.h`
/// `LB_CLAMP_MAX_MS`); a larger value, or one over the window's `qpc_ms`, is
/// a log fault.
pub const CLAMP_MAX_MS: i64 = 600_000;

/// 0.1.1 `COUNTER_DISAGREE` (mirrors
/// `mbench_vicehook::director_log::counter_check`): the game timer and QPC
/// differ by more than `max(100 ms, 2%)` of the window's QPC time, and the
/// window's long frames do not explain it. `clamp_ms` (`Some` only when exact:
/// one Director step per frame) is the time the game timer, capped at about
/// 1/15 s per frame, could not count; the gap is explained when the game timer
/// is within the same limit of `qpc_ms - clamp_ms`. Without `clamp_ms` (an
/// older Director) this is the old rule.
pub fn counter_disagree(game_ms: i64, qpc_ms: i64, clamp_ms: Option<i64>) -> bool {
    let tol = 100.max(qpc_ms / 50);
    let old = game_ms.saturating_sub(qpc_ms).saturating_abs() > tol;
    old && clamp_ms.is_none_or(|c| game_ms.saturating_sub(qpc_ms.saturating_sub(c)).saturating_abs() > tol)
}

/// 0.1.1: a `clamp_ms` value: at most 10 digits, no sign or leading zero, at
/// most [`CLAMP_MAX_MS`] and at most the window's `qpc_ms`; else `None`.
/// The `clamp_ms` value of a WINDOW line's fields (`args[0]` = the scene):
/// `Ok(None)` when there is none; `Ok(Some(v))` only for exactly
/// `<s> game_ms=.. qpc_ms=.. qpc0_ms=.. clamp_ms=v` (the mirror's position
/// rule); `Err` for a `clamp_ms` anywhere else or more than once.
fn clamp_field<'a>(args: &[&'a str]) -> Result<Option<&'a str>, ()> {
    let n = args.iter().filter(|a| a.starts_with("clamp_ms=")).count();
    if n == 0 {
        return Ok(None);
    }
    match args {
        [_, g, q, z, c] if n == 1 && g.starts_with("game_ms=") && q.starts_with("qpc_ms=") && z.starts_with("qpc0_ms=") => Ok(c.strip_prefix("clamp_ms=")),
        _ => Err(()),
    }
}

fn clamp_value(v: &str, qpc_ms: i64) -> Option<i64> {
    if v.is_empty() || v.len() > 10 || !v.bytes().all(|c| c.is_ascii_digit()) || (v.len() > 1 && v.starts_with('0')) {
        return None;
    }
    v.parse::<i64>().ok().filter(|&c| c <= CLAMP_MAX_MS && c <= qpc_ms)
}

#[derive(Debug, Clone, Copy)]
pub struct Meter {
    pub t_ms: i64,
    pub fps: f64,
    pub ms_per_frame: f64,
    pub draws: u32,
}

/// R26 S8: the window's crowd readback (the Director's optional `CROWD` line):
/// min, median and max of the peds and vehicles within 50 m of the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct WindowCrowd {
    pub peds: [u32; 3],
    pub vehicles: [u32; 3],
    /// The 1 Hz samples behind it (`None`: the short line form).
    pub samples: Option<u32>,
}

/// One Director measure window with its meter facts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowFps {
    pub scene: u32,
    pub lines: usize,
    pub fps_mean: Option<f64>,
    pub fps_min: Option<f64>,
    pub ms_per_frame_mean: Option<f64>,
    pub exclusions: Vec<String>,
    pub included: bool,
    /// R26 S8: how busy the window was (optional; older logs have none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crowd: Option<WindowCrowd>,
    /// A-4: the card's memory budget fell at least [`VRAM_DROP_FRAC`] inside the window (play.log `card memory` lines).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vram_drop: bool,
    /// R32 M7: VRAM headroom over the card-memory lines inside the window; `None` without samples.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_headroom: Option<VramHeadroom>,
}

/// R31: one scene the Director skipped instead of measuring (`SKIP <scene>
/// <reason>`), e.g. a non-anchor scene whose anchor could not be reached on
/// this save. The scene has no window; the card marks it missing (partial).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedScene {
    pub scene: u32,
    pub reason: String,
}

/// The scene-outcome skip reasons of the Director log grammar (R31: the
/// anchor unreachable skip of a non-anchor scene is a partial-run case).
const SKIP_OUTCOMES: [&str; 5] = ["ANCHOR_UNREACHED", "CAMERA_NOT_RENDERING", "SPAWN_UNRESOLVED", "ROUTE_BLOCKED", "SEAT_FAILED"];

#[derive(Debug, Clone, PartialEq)]
pub struct RunWindows {
    pub windows: Vec<WindowFps>,
    pub run_exclusions: Vec<String>,
    /// Scenes the plan armed (`ARMED ... scenes=N`), when logged.
    pub armed_scenes: Option<u32>,
    pub game_build: Option<u64>,
    /// R31: scenes skipped by the Director (no window; partial, not a failure).
    pub skipped: Vec<SkippedScene>,
}

fn strip_ansi(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'[' {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b';') {
                j += 1;
            }
            if j < b.len() && b[j] == b'm' {
                i = j + 1;
                continue;
            }
        }
        // Copy one full char.
        let ch = s[i..].chars().next().unwrap_or(' ');
        o.push(ch);
        i += ch.len_utf8();
    }
    o
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn num(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `YYYY-MM-DDTHH:MM:SS[.f]Z` to epoch ms (UTC).
fn parse_iso_utc(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, mo, da) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    if d.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    let (hms, frac) = match time.split_once('.') {
        Some((a, b)) => (a, b),
        None => (time, ""),
    };
    let mut t = hms.split(':');
    let (h, mi, se) = (num(t.next()?)?, num(t.next()?)?, num(t.next()?)?);
    if t.next().is_some() || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let ms = if frac.is_empty() {
        0
    } else {
        num(frac)?;
        num(&format!("{:0<3}", &frac[..frac.len().min(3)]))?
    };
    Some(((days_from_civil(y, mo, da) * 24 + h) * 60 + mi) * 60_000 + se * 1000 + ms)
}

fn first_f64(s: &str) -> Option<(f64, &str)> {
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let v: f64 = s[..end].parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    Some((v, &s[end..]))
}

/// One meter line: `<iso>Z  INFO <family>_gpu::host: F fps, M ms/frame ... D draws/frame;`
/// (`host` is `<family>_gpu::host: `, exactly the run's family; no other prefix).
fn parse_meter_line(raw: &str, host: &str) -> Option<Meter> {
    let line = strip_ansi(raw.trim_end_matches('\r'));
    let (ts, rest) = line.split_once(' ')?;
    let t_ms = parse_iso_utc(ts)?;
    let body = rest.trim_start().strip_prefix("INFO")?.trim_start().strip_prefix(host)?;
    let (fps, r) = first_f64(body)?;
    let r = r.strip_prefix(" fps, ")?;
    let (mpf, r) = first_f64(r)?;
    let r = r.strip_prefix(" ms/frame ")?;
    let k = r.find(" draws/frame;")?;
    let head = &r[..k];
    let ds = head.rsplit(", ").next()?;
    let draws: u32 = ds.parse().ok()?;
    Some(Meter { t_ms, fps, ms_per_frame: mpf, draws })
}

/// A-4: `(time ms, budget MB)` of every `card memory` line of the play.log
/// (`... the card's own in use X MB of a budget of Y MB, ...`).
pub fn parse_budgets(text: &str) -> Vec<(i64, u32)> {
    const KEY: &str = "the card's own in use ";
    text.split('\n')
        .filter_map(|raw| {
            let line = strip_ansi(raw.trim_end_matches('\r'));
            let (ts, rest) = line.split_once(' ')?;
            let t = parse_iso_utc(ts)?;
            let i = rest.find(KEY)?;
            let r = &rest[i + KEY.len()..];
            let r = r[r.find(" MB of a budget of ")? + " MB of a budget of ".len()..].to_string();
            let n: String = r.chars().take_while(char::is_ascii_digit).collect();
            Some((t, n.parse::<u32>().ok().filter(|b| *b > 0)?))
        })
        .collect()
}

/// A-4: whether the budgets inside `[lo, hi]` fell by [`VRAM_DROP_FRAC`] or more from the first to the lowest.
pub fn budget_dropped(budgets: &[(i64, u32)], lo: i64, hi: i64) -> bool {
    let mut it = budgets.iter().filter(|(t, _)| (lo..=hi).contains(t)).map(|(_, b)| *b);
    let Some(first) = it.next() else { return false };
    let min = it.fold(first, u32::min);
    f64::from(first - min) >= VRAM_DROP_FRAC * f64::from(first)
}

/// R32 M7: `(time ms, in use MB, budget MB)` of every `card memory` line of
/// the play.log (`... the card's own in use X MB of a budget of Y MB ...`).
pub fn parse_memory(text: &str) -> Vec<(i64, u32, u32)> {
    const KEY: &str = "the card's own in use ";
    const MID: &str = " MB of a budget of ";
    text.split('\n')
        .filter_map(|raw| {
            let line = strip_ansi(raw.trim_end_matches('\r'));
            let (ts, rest) = line.split_once(' ')?;
            let t = parse_iso_utc(ts)?;
            let i = rest.find(KEY)?;
            let r = &rest[i + KEY.len()..];
            let (used_s, r2) = r.split_once(MID)?;
            if used_s.is_empty() || !used_s.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let budget_s: String = r2.chars().take_while(char::is_ascii_digit).collect();
            let budget: u32 = budget_s.parse().ok().filter(|b| *b > 0)?;
            let used: u32 = used_s.parse().ok()?;
            Some((t, used, budget))
        })
        .collect()
}

/// The digits right after `key` in `s` (`made=` -> 84069).
fn digits_after(s: &str, key: &str) -> Option<u64> {
    let i = s.find(key)? + key.len();
    let d: String = s[i..].chars().take_while(char::is_ascii_digit).collect();
    d.parse().ok()
}

/// A pipeline count above this is not believable (a real load makes about
/// 85,000); the parser treats it as no value.
pub const MAX_PIPELINE_COUNT: u64 = 10_000_000;

/// HUD card: shader pipeline facts of the play.log. `made` comes from the
/// load-time `pipelines: every queued one is made ... made=N` line; `waits`
/// counts distinct pipelines (by `pso=`, else by frame and wait) that a draw
/// or dispatch waited for in play, with the longest wait. `None` when the log
/// has no pipeline lines of the runtime at all (another runtime, or no log).
pub fn parse_pipelines(text: &str) -> Option<PipelineStats> {
    parse_pipelines_for(text, DEFAULT_FAMILY)
}

/// [`parse_pipelines`] for the logs of engine family `family` (its own
/// `<family>_gpu::pipeline::make` lines).
pub fn parse_pipelines_for(text: &str, family: &str) -> Option<PipelineStats> {
    let make = format!("{family}_gpu::pipeline::make");
    const MADE: &str = "pipelines: every queued one is made, the title gets its input ";
    const WAIT: &str = "pipeline: a draw or dispatch waited for its pipeline in play ms=";
    let mut seen = false;
    let mut made: Option<u64> = None;
    let mut keys: std::collections::BTreeSet<String> = Default::default();
    let mut longest: Option<u32> = None;
    for raw in text.split('\n').filter(|l| l.contains("pipeline")) {
        let line = strip_ansi(raw.trim_end_matches('\r'));
        if line.contains(make.as_str()) {
            seen = true;
        }
        if let Some(i) = line.find(MADE) {
            seen = true;
            made = digits_after(&line[i..], " made=").filter(|n| *n <= MAX_PIPELINE_COUNT).or(made);
        } else if let Some(i) = line.find(WAIT) {
            seen = true;
            let rest = &line[i..];
            let Some(ms) = digits_after(rest, " ms=").and_then(|v| u32::try_from(v).ok()) else { continue };
            let pso: String = rest.find(" pso=").map(|k| rest[k + 5..].chars().take_while(char::is_ascii_hexdigit).collect()).unwrap_or_default();
            let key = if pso.is_empty() { format!("{}:{ms}", digits_after(rest, " frame=").unwrap_or(0)) } else { pso };
            keys.insert(key);
            longest = longest.max(Some(ms));
        }
    }
    seen.then(|| PipelineStats { made, waits: Some(u32::try_from(keys.len()).unwrap_or(u32::MAX)), longest_wait_ms: longest })
}

/// R32 M7: used share of the budget at or above which time counts as "above 90 %".
pub const VRAM_NEAR_FRAC: f64 = 0.90;

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// R32 M7: headroom of the memory samples inside `[lo, hi]` (sorted by time).
/// `peak_pct` is the highest per-sample used/budget; `over_90_pct` is the
/// share of the covered window time with used >= 90 % of budget; `drops`
/// counts downward budget steps of >= 5 % between consecutive samples.
pub fn vram_headroom(samples: &[(i64, u32, u32)], lo: i64, hi: i64) -> Option<VramHeadroom> {
    let mut s: Vec<(i64, u32, u32)> = samples.iter().copied().filter(|(t, _, b)| (lo..=hi).contains(t) && *b > 0).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by_key(|x| x.0);
    let first_t = s[0].0;
    let last_bound = hi.max(first_t);
    let peak_used_mb = s.iter().map(|x| x.1).max().unwrap_or(0);
    let min_budget_mb = s.iter().map(|x| x.2).min().unwrap_or(0);
    let peak_pct = s.iter().map(|(_, u, b)| f64::from(*u) / f64::from(*b) * 100.0).fold(0.0, f64::max);
    let total_ms = (last_bound - first_t).max(0) as f64;
    let mut above_ms = 0.0;
    for (i, (t, used, budget)) in s.iter().enumerate() {
        let end = s.get(i + 1).map_or(last_bound, |n| n.0);
        let dur = (end - *t).max(0) as f64;
        if f64::from(*used) >= VRAM_NEAR_FRAC * f64::from(*budget) {
            above_ms += dur;
        }
    }
    let over_90_pct = if total_ms > 0.0 {
        100.0 * above_ms / total_ms
    } else {
        let over = s.iter().filter(|(_, u, b)| f64::from(*u) >= VRAM_NEAR_FRAC * f64::from(*b)).count();
        100.0 * over as f64 / s.len() as f64
    };
    let drops = s.windows(2).filter(|w| w[1].2 < w[0].2 && f64::from(w[0].2 - w[1].2) >= VRAM_DROP_FRAC * f64::from(w[0].2)).count() as u32;
    Some(VramHeadroom {
        peak_used_mb,
        min_budget_mb,
        peak_pct: round1(peak_pct),
        over_90_pct: round1(over_90_pct),
        above_90_s: round1(above_ms / 1000.0),
        total_s: round1(total_ms / 1000.0),
        drops,
        samples: s.len() as u32,
    })
}

pub fn parse_meter(text: &str) -> Result<Vec<Meter>, &'static str> {
    parse_meter_for(text, DEFAULT_FAMILY)
}

/// [`parse_meter`] for the logs of engine family `family`: only
/// `<family>_gpu::host:` meter lines count.
pub fn parse_meter_for(text: &str, family: &str) -> Result<Vec<Meter>, &'static str> {
    let host = format!("{family}_gpu::host: ");
    let out: Vec<Meter> = text.split('\n').filter_map(|l| parse_meter_line(l, &host)).collect();
    if out.len() < 2 {
        return Err("NO_METER");
    }
    if out.windows(2).any(|w| w[1].t_ms <= w[0].t_ms) {
        return Err("METER_NOT_MONOTONIC");
    }
    Ok(out)
}

const ELECT: &str = "] plugin scripts run in game script thread ";

/// The one thread-election line of ViceHook.log as local time-of-day (ms).
fn election_tod_ms(text: &str) -> Result<i64, &'static str> {
    let mut hits = Vec::new();
    for l in text.split('\n') {
        let l = l.trim_end_matches('\r');
        let Some(r) = l.strip_prefix('[') else { continue };
        let Some(k) = r.find(ELECT) else { continue };
        let after = &r[k + ELECT.len()..];
        if !after.bytes().next().is_some_and(|c| c.is_ascii_digit()) || !after.contains(' ') {
            continue;
        }
        let t = &r[..k];
        let (hms, ms) = t.split_once('.').ok_or("ALIGN_BAD_TIME")?;
        let mut p = hms.split(':');
        let (h, m, s) = (num(p.next().unwrap_or("")), num(p.next().unwrap_or("")), num(p.next().unwrap_or("")));
        let (Some(h), Some(m), Some(s), Some(ms)) = (h, m, s, num(ms)) else { return Err("ALIGN_BAD_TIME") };
        if h > 23 || m > 59 || s > 59 || ms > 999 {
            return Err("ALIGN_BAD_TIME");
        }
        hits.push(((h * 60 + m) * 60 + s) * 1000 + ms);
    }
    match hits.len() {
        0 => Err("ALIGN_NO_ELECTION"),
        1 => Ok(hits[0]),
        _ => Err("ALIGN_AMBIGUOUS"),
    }
}

/// Election wall time as UTC epoch ms. With `tz_min` (local minus UTC) given, the
/// election must be within an hour of the meter span; otherwise the local offset
/// is inferred (multiples of 15 min) so the election lies inside the meter span.
/// Without a recorded offset the inference needs an absolute anchor (the launch
/// time the run recorded or its folder id): the election is the first candidate
/// at or after it. With neither, the inference is refused when not unique.
fn election_utc(text: &str, meter: &[Meter], tz_min: Option<i32>, anchor_ms: Option<i64>) -> Result<i64, &'static str> {
    let tod = election_tod_ms(text)?;
    let (first, last) = (meter[0].t_ms, meter[meter.len() - 1].t_ms);
    let day0 = first.div_euclid(86_400_000);
    let mut cands: Vec<i64> = Vec::new();
    for dd in -1..=1 {
        let local = (day0 + dd) * 86_400_000 + tod;
        match tz_min {
            Some(tz) => {
                let u = local - tz as i64 * 60_000;
                if u >= first - 3_600_000 && u <= last + 3_600_000 {
                    cands.push(u);
                }
            }
            None => {
                for q in -56i64..=56 {
                    let u = local - q * 15 * 60_000;
                    if u >= first && u <= last && !cands.contains(&u) {
                        cands.push(u);
                    }
                }
            }
        }
    }
    if tz_min.is_none() {
        if let Some(a) = anchor_ms {
            cands.retain(|u| *u >= a);
            return cands.into_iter().min().ok_or("ALIGN_OUT_OF_RANGE");
        }
    }
    if cands.len() == 1 {
        Ok(cands[0])
    } else {
        Err("ALIGN_OUT_OF_RANGE")
    }
}

#[derive(Default)]
struct Win {
    open: i64,
    close: Option<i64>,
    game_ms: Option<i64>,
    qpc_ms: Option<i64>,
    /// 0.1.1: the window's `clamp_ms` (`None`: an older Director).
    clamp_ms: Option<i64>,
    /// 0.1.1: every `MOTION`/`DENSITY` line of the window shows one step per
    /// frame (`None`: no such line).
    one_step: Option<bool>,
    ex: Vec<String>,
    crowd: Option<WindowCrowd>,
}

/// R26 S8: `min/med/max` (ordered, each at most 1024), else `None`.
fn crowd_triple(s: &str) -> Option<[u32; 3]> {
    let mut it = s.split('/');
    let mut v = [0u32; 3];
    for x in &mut v {
        let t = it.next()?;
        if t.is_empty() || t.len() > 4 || !t.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *x = t.parse().ok()?;
    }
    (it.next().is_none() && v[0] <= v[1] && v[1] <= v[2] && v[2] <= 1024).then_some(v)
}

/// R26 S8: a `CROWD <s> peds=a/b/c vehicles=d/e/f [samples=n bad=k]` line's
/// facts; `None` when malformed or without a sample (informational only:
/// never an exclusion).
fn parse_crowd(args: &[&str]) -> Option<WindowCrowd> {
    let peds = crowd_triple(kv(args, "peds")?)?;
    let vehicles = crowd_triple(kv(args, "vehicles")?)?;
    let samples = match kv(args, "samples") {
        Some(n) => Some(n.parse::<u32>().ok().filter(|&n| n > 0)?),
        None => None,
    };
    Some(WindowCrowd { peds, vehicles, samples })
}

fn dline(raw: &str) -> Option<(i64, &str, Vec<&str>)> {
    let (t, rest) = raw.split_once(' ')?;
    if t.len() > 10 || (t.len() > 1 && t.starts_with('0')) {
        return None;
    }
    let t = num(t)?;
    let (ev, args) = match rest.split_once(' ') {
        Some((e, a)) => (e, Some(a)),
        None => (rest, None),
    };
    if ev.is_empty() || !ev.bytes().all(|c| c.is_ascii_uppercase() || c == b'_') {
        return None;
    }
    let toks: Vec<&str> = match args {
        Some(a) => a.split(' ').collect(),
        None => Vec::new(),
    };
    if toks.iter().any(|k| k.is_empty() || !k.bytes().all(|c| c.is_ascii_graphic())) {
        return None;
    }
    Some((t, ev, toks))
}

fn kv<'a>(args: &[&'a str], key: &str) -> Option<&'a str> {
    args.iter().find_map(|a| a.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

struct Parsed {
    run: Vec<String>,
    wins: BTreeMap<u32, Win>,
    armed: Option<u32>,
    build: Option<u64>,
    skipped: Vec<SkippedScene>,
}

fn parse_director(text: &str) -> Result<Parsed, &'static str> {
    let mut lines = text.split('\n');
    if lines.next().map(|l| l.trim_end_matches('\r')) != Some("LBDIRECTOR 1") {
        return Err("DIRECTOR_HEADER");
    }
    let mut run: Vec<String> = Vec::new();
    let add = |run: &mut Vec<String>, c: &str| {
        if !run.iter().any(|x| x == c) {
            run.push(c.to_string());
        }
    };
    let (mut end, mut open_scene) = (false, None::<u32>);
    let mut wins: BTreeMap<u32, Win> = BTreeMap::new();
    let mut selfs: Vec<(u32, u64, u64)> = Vec::new();
    let (mut armed, mut build) = (None, None);
    let mut skipped: Vec<SkippedScene> = Vec::new();
    for raw in lines {
        let raw = raw.trim_end_matches('\r');
        if raw.is_empty() {
            continue;
        }
        if raw == "LOG_CAP" {
            add(&mut run, "DIRECTOR_REFUSED");
            continue;
        }
        let (t, ev, args) = dline(raw).ok_or("DIRECTOR_LINE")?;
        let scene = args.first().and_then(|a| a.parse::<u32>().ok());
        match ev {
            "START" => build = kv(&args, "build").and_then(|v| v.parse().ok()),
            "ARMED" => armed = kv(&args, "scenes").and_then(|v| v.parse().ok()),
            "END" => end = true,
            "REFUSE" | "DORMANT" | "GAP" => add(&mut run, "DIRECTOR_REFUSED"),
            "STALL" => {
                // Only a stall inside a measure window excludes that window; one
                // outside (the game's own world-load hitch) is informational.
                if let Some(s) = open_scene {
                    if let Some(w) = wins.get_mut(&s) {
                        w.ex.push("WINDOW_STALL".into());
                    }
                }
            }
            "SCENE" if args.len() == 2 && (args[1] == "MEASURE_OPEN" || args[1] == "MEASURE_CLOSE") => {
                let s = scene.ok_or("DIRECTOR_LINE")?;
                if args[1] == "MEASURE_OPEN" {
                    if wins.contains_key(&s) || open_scene.is_some() {
                        return Err("DIRECTOR_WINDOW_ORDER");
                    }
                    wins.insert(s, Win { open: t, ..Win::default() });
                    open_scene = Some(s);
                } else {
                    if open_scene != Some(s) {
                        return Err("DIRECTOR_WINDOW_ORDER");
                    }
                    wins.get_mut(&s).ok_or("DIRECTOR_WINDOW_ORDER")?.close = Some(t);
                    open_scene = None;
                }
            }
            "WINDOW" => {
                let s = scene.ok_or("DIRECTOR_LINE")?;
                let w = wins.get_mut(&s).ok_or("DIRECTOR_WINDOW_ORDER")?;
                if w.qpc_ms.is_some() {
                    return Err("DIRECTOR_WINDOW_ORDER");
                }
                w.game_ms = Some(kv(&args, "game_ms").and_then(|v| v.parse().ok()).ok_or("DIRECTOR_LINE")?);
                let q = kv(&args, "qpc_ms").and_then(|v| v.parse().ok()).ok_or("DIRECTOR_LINE")?;
                w.qpc_ms = Some(q);
                // 0.1.1: the optional clamp_ms, by the Director log mirror's rule
                // (mbench-vicehook director_log.rs, WINDOW arm): at most once, only as
                // the last field directly after qpc0_ms (`WINDOW <s> game_ms= qpc_ms=
                // qpc0_ms= clamp_ms=`); a bad value or place is a log fault.
                w.clamp_ms = match clamp_field(&args) {
                    Ok(Some(v)) => Some(clamp_value(v, q).ok_or("DIRECTOR_LINE")?),
                    Ok(None) => None,
                    Err(()) => return Err("DIRECTOR_LINE"),
                };
            }
            // 0.1.1: one Director step per frame in the window (ticks == frames > 0).
            "MOTION" | "DENSITY" => {
                if let Some(w) = scene.and_then(|s| wins.get_mut(&s)).filter(|w| w.qpc_ms.is_some()) {
                    let n = |k: &str| kv(&args, k).and_then(|v| v.parse::<u64>().ok());
                    let one = matches!((n("ticks"), n("frames")), (Some(t), Some(f)) if f > 0 && t == f);
                    w.one_step = Some(w.one_step.unwrap_or(true) && one);
                }
            }
            // R26 S8: the window's crowd readback (optional, after its WINDOW line).
            "CROWD" => {
                if let (Some(s), Some(c)) = (scene, parse_crowd(&args)) {
                    if let Some(w) = wins.get_mut(&s).filter(|w| w.close.is_some()) {
                        w.crowd = Some(c);
                    }
                }
            }
            "SELF" => {
                let s = scene.ok_or("DIRECTOR_LINE")?;
                let _steps: u64 = kv(&args, "steps").and_then(|v| v.parse().ok()).ok_or("DIRECTOR_LINE")?;
                let total = kv(&args, "total_us").and_then(|v| v.parse().ok()).ok_or("DIRECTOR_LINE")?;
                // The open (> 1 ms) bucket; a missing or malformed histogram counts as over (fail closed).
                let slow = kv(&args, "hist").and_then(|h| h.split(',').nth(7)).and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
                selfs.push((s, slow, total));
            }
            // R31: a skipped scene has no window; record its outcome reason only
            // (known grammar reasons, counts and codes only, never a position).
            "SKIP" if args.len() == 2 => {
                if let (Some(s), Some(reason)) = (scene, SKIP_OUTCOMES.iter().find(|r| **r == args[1])) {
                    // R31: the anchor scene (scene 0) unreachable stays invalid
                    // (a run-level exclusion, so the card gives no score at all).
                    if s == 0 && *reason == "ANCHOR_UNREACHED" {
                        add(&mut run, "ANCHOR_UNREACHED");
                    }
                    if !skipped.iter().any(|x| x.scene == s) {
                        skipped.push(SkippedScene { scene: s, reason: (*reason).to_string() });
                    }
                }
            }
            _ => {}
        }
    }
    if !end {
        add(&mut run, "DIRECTOR_INCOMPLETE");
    }
    // FIX2: per window; an over-budget SELF excludes its own window, never another.
    for (s, slow, total) in selfs {
        let Some(w) = wins.get_mut(&s) else { continue };
        let q = w.qpc_ms.unwrap_or(0).max(0) as u64;
        if q == 0 || u128::from(total) * 1_000_000 > u128::from(BUDGET_WINDOW_PPM) * u128::from(q) * 1000 || slow > BUDGET_SLOW_STEPS {
            w.ex.push("DIRECTOR_BUDGET".into());
        }
    }
    for w in wins.values_mut() {
        match (w.close, w.game_ms, w.qpc_ms) {
            (Some(_), Some(g), Some(q)) => {
                // 0.1.1: the clamp counts only when exact (one step per frame).
                if counter_disagree(g, q, w.clamp_ms.filter(|_| w.one_step == Some(true))) {
                    w.ex.push("COUNTER_DISAGREE".into());
                }
            }
            _ => w.ex.push("NO_WINDOW_LINE".into()),
        }
    }
    run.sort();
    skipped.sort_by_key(|x| x.scene);
    Ok(Parsed { run, wins, armed, build, skipped })
}

/// The Director log line check of [`analyze`] alone (its grammar faults such as
/// `DIRECTOR_LINE`), without the meter and election inputs. Used by the test that
/// runs one table against this parser and the log mirror (`mbench-vicehook`).
pub fn check_director_lines(director: &str) -> Result<(), &'static str> {
    parse_director(director).map(|_| ())
}

/// Per-window fps for one run. `Err` is a refusal code (the whole run is unusable).
/// `tz_min` = local minus UTC at run time (recorded by the run); `anchor_ms` = an
/// absolute UTC time before the election (launch time), used only without `tz_min`.
pub fn analyze(director: &str, vicehook: &str, play: &str, tz_min: Option<i32>, anchor_ms: Option<i64>) -> Result<RunWindows, &'static str> {
    analyze_for(director, vicehook, play, tz_min, anchor_ms, DEFAULT_FAMILY)
}

/// [`analyze`] for a run of engine family `family` (its meter lines only).
pub fn analyze_for(director: &str, vicehook: &str, play: &str, tz_min: Option<i32>, anchor_ms: Option<i64>, family: &str) -> Result<RunWindows, &'static str> {
    let meter = parse_meter_for(play, family)?;
    let budgets = parse_budgets(play);
    let memory = parse_memory(play);
    let e = election_utc(vicehook, &meter, tz_min, anchor_ms)?;
    let p = parse_director(director)?;
    let mut out = Vec::new();
    for (s, w) in &p.wins {
        let mut ex: Vec<String> = w.ex.clone();
        ex.extend(p.run.iter().cloned());
        let mut rec = WindowFps { scene: *s, lines: 0, fps_mean: None, fps_min: None, ms_per_frame_mean: None, exclusions: Vec::new(), included: false, crowd: w.crowd, vram_drop: false, vram_headroom: None };
        if let Some(close) = w.close {
            let (lo, hi) = (e + w.open + ALIGN_TOL_MS, e + close - ALIGN_TOL_MS);
            let sel: Vec<&Meter> = meter.windows(2).filter(|p| p[0].t_ms >= lo && p[1].t_ms <= hi).map(|p| &p[1]).collect();
            rec.lines = sel.len();
            rec.vram_drop = budget_dropped(&budgets, lo, hi);
            rec.vram_headroom = vram_headroom(&memory, lo, hi);
            if !sel.is_empty() {
                let n = sel.len() as f64;
                rec.fps_mean = Some(round3(sel.iter().map(|m| m.fps).sum::<f64>() / n));
                rec.fps_min = Some(sel.iter().map(|m| m.fps).fold(f64::INFINITY, f64::min));
                rec.ms_per_frame_mean = Some(round3(sel.iter().map(|m| m.ms_per_frame).sum::<f64>() / n));
                if sel.iter().any(|m| m.draws < WORLD_DRAWS) {
                    ex.push("NOT_WORLD".into());
                }
            }
            if sel.len() < MIN_LINES {
                ex.push("METER_SHORT".into());
            }
        }
        ex.sort();
        ex.dedup();
        rec.included = ex.is_empty();
        rec.exclusions = ex;
        out.push(rec);
    }
    Ok(RunWindows { windows: out, run_exclusions: p.run, armed_scenes: p.armed, game_build: p.build, skipped: p.skipped })
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}
