// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-launch evidence (body §6-§7, SECV11-5/-9/-12). Everything here is
//! read-only and treats the tool's output folder as untrusted input:
//! `summary.json` is read ≤256 KiB and only the needed names are taken
//! (it is never copied into a V1-1 output); the logs are read capped.
//!
//! V1-1F.1: [`evaluate_with_pm`] adds the PresentMon evidence of a measured
//! `presentmon: true` launch (`<sweep dir>\pm\<name>\summary.json`, untrusted:
//! read ≤256 KiB with writers denied, `deny_unknown_fields`, invariants, the
//! launch binding); [`evaluate`] is unchanged in signature and values.
//!
//! V1-2a: [`evaluate`] compares the env with `plan::planned_env_for` at the
//! spec's frame cap and records the meter's GPU busy share
//! ([`meter_busy`]); [`overhead_codes`] checks that an overhead launch shows
//! its arm (read-only, capped readers, the `mbench-vicehook` analyzers by
//! call only) and that a measured one started with a warm manifest.

use crate::paths::Paths;
use crate::plan;
use crate::spec::{CheckedArm, Checked, OverheadArm};
use crate::table::{self, Canary, Table};
use crate::{codes, refuse, Res};
use mbench_core::pm::PmSummary;
use mbench_presentmon::fg::PmFgObs;
use std::path::{Path, PathBuf};

pub const SUMMARY_CAP: u64 = 256 * 1024;
pub const LOG_CAP: u64 = 64 * 1024 * 1024;
/// The proven frame-cap ceiling on this test copy (SECV11-5; L-S0 not run).
pub const PROVEN_CEILING: u32 = 60;
/// A launch whose fps reaches cap / 1.10 is `CAPPED` (E6, V1-2 rule).
pub const CAP_MARGIN: f64 = 1.10;

/// Find the launch folder `<name>` under every `runs\<yyyy-mm-dd>\`
/// (SECV11-9): none → `None`, exactly one → `Some`, more → ambiguous.
pub fn find_launch_dir(paths: &Paths, name: &str) -> Res<Option<PathBuf>> {
    let mut hits = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&paths.runs_dir) {
        for e in rd.flatten() {
            let d = e.file_name().to_string_lossy().into_owned();
            if crate::date::is_date(&d) {
                let p = e.path().join(name);
                if std::fs::symlink_metadata(&p).is_ok() {
                    hits.push(p);
                }
            }
        }
    }
    match hits.len() {
        0 => Ok(None),
        1 => Ok(hits.pop()),
        _ => refuse(codes::SWEEP_OUTPUT_AMBIGUOUS, format!("{} folders named {name}", hits.len())),
    }
}

/// Frame-generation mode of a launch, from the OptiScaler FrameGen config
/// events only (V1-1F.0). Only this enum leaves the parse; values are never copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FgMode {
    Off,
    On,
    Unknown,
}

impl FgMode {
    pub fn as_str(self) -> &'static str {
        match self {
            FgMode::Off => "off",
            FgMode::On => "on",
            FgMode::Unknown => "unknown",
        }
    }
}

/// The FG mode of one parsed event list (rows applied in order, first match wins).
pub fn fg_config(events: &[mbench_core::LogEvent]) -> FgMode {
    use mbench_core::{LogEventKind, OptiFgKey};
    let mut seen: [Vec<String>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for e in events {
        if let LogEventKind::OptiFgConfig { key, value } = &e.kind {
            let i = match key {
                OptiFgKey::Enabled => 0,
                OptiFgKey::FGInput => 1,
                OptiFgKey::FGOutput => 2,
            };
            let v = value.as_str().to_ascii_lowercase();
            if !seen[i].contains(&v) {
                seen[i].push(v);
            }
        }
    }
    if seen.iter().any(|v| v.len() >= 2) {
        return FgMode::Unknown;
    }
    let [en, inp, outp] = seen.map(|v| v.into_iter().next());
    match (en.as_deref(), inp.as_deref(), outp.as_deref()) {
        (Some("false"), _, _) => FgMode::Off,
        (Some("true"), Some("nofg"), _) | (Some("true"), _, Some("nofg")) => FgMode::Off,
        (Some("true"), Some(_), Some(_)) => FgMode::On,
        _ => FgMode::Unknown,
    }
}

/// The FG mode of a launch's copied logs: files without an FG event
/// contribute nothing; disagreeing files → `Unknown`.
pub fn fg_mode(out: &[u8], err: Option<&[u8]>) -> FgMode {
    let mut got: Vec<FgMode> = Vec::new();
    for b in [Some(out), err].into_iter().flatten().filter(|b| !b.is_empty()) {
        let doc = mbench_logs::parse_reader(b).doc;
        if doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::OptiFgConfig { .. })) {
            got.push(fg_config(&doc.events));
        }
    }
    match got.as_slice() {
        [] => FgMode::Unknown,
        [a] => *a,
        [a, b] if a == b => *a,
        _ => FgMode::Unknown,
    }
}

/// V1-1F.1: where a launch's FG mode came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FgSource {
    Config,
    Presentmon,
    ConfigPresentmon,
}

impl FgSource {
    pub fn as_str(self) -> &'static str {
        match self {
            FgSource::Config => "config",
            FgSource::Presentmon => "presentmon",
            FgSource::ConfigPresentmon => "config+presentmon",
        }
    }
}

/// V1-1F.1: which PresentMon number the meter fps is close to (within
/// `fg::LAUNCH_TOLERANCE`); approximate, never a gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterBasis {
    Rendered,
    Displayed,
    Indistinct,
    Neither,
    Unknown,
}

impl MeterBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            MeterBasis::Rendered => "rendered",
            MeterBasis::Displayed => "displayed",
            MeterBasis::Indistinct => "indistinct",
            MeterBasis::Neither => "neither",
            MeterBasis::Unknown => "unknown",
        }
    }
}

/// What one launch showed.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    /// Time-weighted in-world fps (None: no meter).
    pub fps: Option<f64>,
    /// `FRAME_RATE` from the recorded env.
    pub effective_cap: Option<u32>,
    /// `capped_meter || capped_rendered == Some(true)`.
    pub capped: bool,
    /// Frame-generation mode (V1-1F.0); V1-1F.1: the combined mode of
    /// [`fg_combined`] (the config mode when there is no counting capture).
    pub fg: FgMode,
    /// Failure codes; empty = a valid launch.
    pub codes: Vec<&'static str>,
    /// V1-1F.1: the config mode ([`fg_mode`] of the copied logs).
    pub fg_config: FgMode,
    pub fg_source: FgSource,
    /// A row flag (`FG_CONFIG_MISMATCH`, `PM_FG_NOT_TYPED` or a `PmFgCode`),
    /// never a launch failure.
    pub fg_flag: Option<&'static str>,
    /// The capture's own result code (set by the runner; not in `codes`).
    pub pm_code: Option<&'static str>,
    /// PresentMon `app_fps` / `displayed_fps`, only from a counting capture.
    pub rendered_fps: Option<f64>,
    pub displayed_fps: Option<f64>,
    pub capped_meter: bool,
    pub capped_rendered: Option<bool>,
    pub meter_basis: MeterBasis,
    /// V1-2a: the mean larp meter GPU busy share (percent) over the
    /// in-world windows `meter_fps` uses ([`meter_busy`]).
    pub gpu_busy_pct: Option<f64>,
}

impl Facts {
    pub fn ok(&self) -> bool {
        self.codes.is_empty()
    }
}

/// The recorded `<prefix>*` env of a `summary.json` (untrusted): only the
/// `env` member, as `NAME=value` strings (a string or an array).
/// `(name, value)` pairs of an env.
pub type EnvPairs = Vec<(String, String)>;

pub fn recorded_env(summary: &[u8]) -> Option<(EnvPairs, Option<f64>)> {
    let text = String::from_utf8_lossy(summary.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(summary)).into_owned();
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let list: Vec<&str> = match v.get("env")? {
        serde_json::Value::String(s) => vec![s.as_str()],
        serde_json::Value::Array(a) => a.iter().map(|x| x.as_str()).collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let mut env = Vec::new();
    for s in list {
        let (n, val) = s.split_once('=')?;
        if n.starts_with(table::prefix()) {
            env.push((n.to_string(), val.to_string()));
        }
    }
    let world = v.get("world_reached_s").and_then(|x| x.as_f64());
    Some((env, world))
}

fn read(p: &Path, cap: u64) -> Option<Vec<u8>> {
    mbench_detect::fsread::read_capped(p, cap).ok()
}

/// SECV11-5 applied-canary for one edit, over the copied logs' text.
pub fn canary_seen(text: &str, canary: Canary, section: &str, key: &str, value: &str) -> bool {
    match canary {
        Canary::OptiConfig => {
            let Some(at) = text.find("Config parameters:") else { return false };
            let want = format!("{section}.{key}: {value}");
            text[at..].lines().any(|l| l.trim_end().ends_with(&want))
        }
        Canary::LarpOptionsSet => {
            let tok = format!("{key}={value}");
            let set = text.lines().any(|l| {
                l.contains("options set:")
                    && l.match_indices(&tok).any(|(i, _)| {
                        let before = l[..i].chars().last();
                        let after = l[i + tok.len()..].chars().next();
                        matches!(before, Some(' ' | ',' | ':')) && after.is_none_or(|c| c == ' ' || c == ',' || c == ';')
                    })
            });
            let unknown = text.contains(&format!("`{value}` is not a value of {key}"));
            set && !unknown
        }
    }
}

/// A device-lost or device-hung line (E7: every `DXGI_ERROR_DEVICE_*`).
pub fn device_lost(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    ["dxgi_error_device_", "0x887a0005", "0x887a0006", "0x887a0007", "0x887a0020", "device removed: "].iter().any(|n| low.contains(n))
}

/// Time-weighted in-world fps of a meter log; `None` = `PARSE_UNKNOWN`.
pub fn meter_fps(log: &[u8]) -> Option<f64> {
    let p = mbench_logs::parse_reader(log);
    let min = p.doc.in_world_draws;
    let ws: Vec<_> = p.doc.windows.iter().filter(|w| w.draws.is_some_and(|d| d >= min)).collect();
    // Time-weighted over the frame counts when the log has them; else the
    // median window fps (fail closed: no window → `None`).
    let tw = mbench_logs::analyze::tw_fps(ws.iter().copied());
    let fps = tw.or_else(|| {
        let mut v: Vec<f64> = ws.iter().map(|w| w.fps).collect();
        mbench_logs::analyze::median(&mut v)
    });
    fps.filter(|f| f.is_finite() && *f > 0.0)
}

/// V1-2a: the mean `busy_pct` of the same in-world windows [`meter_fps`]
/// uses (larp's "the card about N% busy"). `None` when there is no such
/// window or any of them lacks a busy share (fail closed).
pub fn meter_busy(log: &[u8]) -> Option<f64> {
    let p = mbench_logs::parse_reader(log);
    let min = p.doc.in_world_draws;
    let ws: Vec<_> = p.doc.windows.iter().filter(|w| w.draws.is_some_and(|d| d >= min)).collect();
    if ws.is_empty() {
        return None;
    }
    let v: Option<Vec<f64>> = ws.iter().map(|w| w.busy_pct.map(f64::from)).collect();
    let v = v?;
    let m = v.iter().sum::<f64>() / v.len() as f64;
    m.is_finite().then_some(m)
}

/// Is `fps` capped against `cap` (min with the proven ceiling)?
pub fn is_capped(fps: f64, cap: Option<u32>) -> bool {
    let c = cap.unwrap_or(PROVEN_CEILING).min(PROVEN_CEILING);
    fps * CAP_MARGIN >= f64::from(c)
}

/// Evaluate one launch folder for `arm`.
pub fn evaluate(paths: &Paths, c: &Checked, table: &Table, arm: &CheckedArm, dir: &Path, tool_exit: Option<u32>) -> Facts {
    let mut codes_: Vec<&'static str> = Vec::new();
    if tool_exit != Some(0) {
        codes_.push(codes::TOOL_FAILED);
    }
    let mut effective_cap = None;
    match read(&dir.join("summary.json"), SUMMARY_CAP).as_deref().and_then(recorded_env) {
        None => codes_.push(codes::SUMMARY_INVALID),
        Some((env, world)) => {
            let mut got = env.clone();
            got.sort();
            let mut want = plan::planned_env_for(paths, arm, c.spec.frame_cap);
            want.sort();
            if got != want {
                codes_.push(codes::ENV_MISMATCH);
            }
            effective_cap = env.iter().find(|(n, _)| *n == table::full("FRAME_RATE")).and_then(|(_, v)| v.parse::<u32>().ok());
            if world.is_none() {
                codes_.push(codes::WORLD_NOT_REACHED);
            }
        }
    }
    let out = read(&dir.join("logs").join("play.log"), LOG_CAP).unwrap_or_default();
    let err = read(&dir.join("logs").join("play.log.err"), LOG_CAP);
    let text = format!("{}\n{}", String::from_utf8_lossy(&out), err.as_deref().map(String::from_utf8_lossy).unwrap_or_default());
    if device_lost(&text) {
        codes_.push(codes::DEVICE_LOST);
    }
    let meter_log = err.as_deref().filter(|e| !e.is_empty()).unwrap_or(&out);
    let fps = meter_fps(meter_log);
    let gpu_busy_pct = meter_busy(meter_log);
    if fps.is_none() {
        codes_.push(codes::PARSE_UNKNOWN);
    }
    for e in &arm.ini {
        let canary = table.find(e.file, e.section, e.key).map(|t| t.canary);
        if !canary.is_some_and(|k| canary_seen(&text, k, e.section, e.key, &e.value)) {
            codes_.push(codes::VARIANT_NOT_APPLIED);
            break;
        }
    }
    codes_.dedup();
    let capped = fps.is_some_and(|f| is_capped(f, effective_cap));
    let fg = fg_mode(&out, err.as_deref());
    Facts {
        fps,
        effective_cap,
        capped,
        fg,
        codes: codes_,
        fg_config: fg,
        fg_source: FgSource::Config,
        fg_flag: None,
        pm_code: None,
        rendered_fps: None,
        displayed_fps: None,
        capped_meter: capped,
        capped_rendered: None,
        meter_basis: MeterBasis::Unknown,
        gpu_busy_pct,
    }
}

// ---------------------------------------------------------------- V1-2a

/// SECV12a-r2-5: the larp mods (file stems) a hooked launch's copied logs
/// must show as loaded, exactly. Derived read-only from larp's loader at
/// the test copy's commit `d61fde2` (`apps/larp/src/mods.rs`): with
/// `ViceHook.dll` and `lbench-director.asi` in `<root>\mods`, `vicehook.dll`
/// is the folder's plugin host (`ASI_HOSTS`), larp loads it (`mod loaded`),
/// and the `.asi` is left to it (`mod left to its plugin host`, not
/// `mod loaded`). Launch acceptance P0 confirms it against L-D1's log.
pub const MOD_LOADED_EXPECTED: [&str; 1] = ["ViceHook"];

/// `line` without ANSI SGR/CSI escapes (larp's tracing output is coloured).
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for x in it.by_ref() {
                    if ('@'..='~').contains(&x) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The larp `mod loaded` lines of a copied log text, by form: the names of
/// the tracing lines (`<target>: mod loaded mod_name=<name> path=...`) and
/// of the stderr lines (`Mod <name> loaded (<path>).`), each sorted.
pub fn mod_loaded_names(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut tr, mut er) = (Vec::new(), Vec::new());
    for raw in text.lines() {
        let l = strip_ansi(raw);
        let l = l.trim_end_matches('\r');
        if let Some(at) = l.find(": mod loaded") {
            let rest = &l[at + ": mod loaded".len()..];
            if rest.is_empty() || rest.starts_with(' ') {
                let name = rest.split(' ').find_map(|t| t.strip_prefix("mod_name=")).unwrap_or("");
                tr.push(name.to_string());
                continue;
            }
        }
        if let Some(rest) = l.strip_prefix("Mod ") {
            if let Some(i) = rest.find(" loaded (") {
                if l.ends_with(").") {
                    er.push(rest[..i].to_string());
                }
            }
        }
    }
    tr.sort();
    er.sort();
    (tr, er)
}

/// A string member of a JSON object (missing, `null` or another type → `None`).
fn json_str<'a>(v: &'a serde_json::Value, obj: &str, key: &str) -> Option<&'a str> {
    v.get(obj)?.as_object()?.get(key)?.as_str()
}

/// A bool member of a JSON object (missing, `null` or another type → `None`).
fn json_bool(v: &serde_json::Value, obj: &str, key: &str) -> Option<bool> {
    v.get(obj)?.as_object()?.get(key)?.as_bool()
}

/// The hooked arm's rule (SECV12a-r2-3 (a)-(c), SECV12a-r2-5) over `<dir>\vh`,
/// the summary and the copied larp log text. `true` = applied.
fn hooked_applied(dir: &Path, summary: Option<&serde_json::Value>, text: &str) -> bool {
    use mbench_vicehook::director_log::{self, HostFacts};
    use mbench_vicehook::log;
    let vh = dir.join("vh");
    if !mbench_detect::fsread::is_plain_dir(&vh) {
        return false;
    }
    // (a) the merged analyzer, unchanged (calls only): valid, the Director
    // never armed and dormant for `NO_PLAN` only. Its E6 codes are not gated.
    let hook = log::read_log(&vh, log::HOOK_LOG);
    let a = director_log::analyze(director_log::read_director_log(&vh), hook.clone(), HostFacts { marker_held: false });
    let dormant_ok = a.director.as_ref().is_some_and(|d| d.armed == 0 && d.dormant == ["NO_PLAN"]);
    if !a.valid() || !dormant_ok {
        return false;
    }
    // (b) the ViceHook log facts.
    let Ok(lines) = hook else { return false };
    let h = log::parse_hook(&lines);
    if !(h.ready && h.faults == 0 && h.stays_off == 0 && !h.no_asi_plugins && h.build_known == Some(true)) {
        return false;
    }
    // (c) the tool's summary (untrusted; a missing key, `null` or a wrong
    // type fails closed).
    let Some(v) = summary else { return false };
    let plan_null = v.get("director").and_then(|d| d.as_object()).and_then(|d| d.get("plan_sha256")).is_some_and(|x| x.is_null());
    if json_str(v, "vicehook", "vh_state_after") != Some("CLEAN") || json_bool(v, "vicehook", "vh_uninstall_failed") != Some(false) || !plan_null || json_bool(v, "director", "console_run_seen") != Some(false) {
        return false;
    }
    // SECV12a-r2-5: the larp `mod loaded` lines name exactly the expected
    // set, in each of the two forms larp writes.
    let (tr, er) = mod_loaded_names(text);
    tr == MOD_LOADED_EXPECTED && er == MOD_LOADED_EXPECTED
}

/// An array member of a JSON object that is present and empty (missing,
/// `null`, another type or a non-empty array → `false`).
fn json_empty_array(v: &serde_json::Value, obj: &str, key: &str) -> bool {
    v.get(obj).and_then(|o| o.as_object()).and_then(|o| o.get(key)).and_then(|x| x.as_array()).is_some_and(|a| a.is_empty())
}

/// V1-2b scope 4: the host-idle arm's rule (R13 arm B: the pinned ViceHook
/// alone) over `<dir>\vh`, the summary and the copied larp log text, clauses
/// (a)-(g); `true` = applied. Read-only, through the capped readers; the
/// summary and every log are untrusted, and a refused read fails closed. No
/// log or summary value leaves this function (R1-15): only the bool.
fn host_idle_applied(dir: &Path, summary: Option<&serde_json::Value>, text: &str) -> bool {
    use mbench_vicehook::director_log;
    use mbench_vicehook::log::{self, FileStatus};
    // (a) `<dir>\vh` is a plain folder (not a file, junction or link).
    let vh = dir.join("vh");
    if !mbench_detect::fsread::is_plain_dir(&vh) {
        return false;
    }
    // (b) no Director: no Director log (any other read status, a refused
    // read included, fails closed), and no `director` summary key at all.
    if !matches!(director_log::read_director_log(&vh), Err(director_log::LogStatus::Missing)) {
        return false;
    }
    let Some(v) = summary else { return false };
    if !v.is_object() || v.get("director").is_some() {
        return false;
    }
    // (c) the ViceHook log is read (a refused read is `VH_LOG_REFUSED` in
    // `analyze`), with no `plugins unloaded` and no `faulted` line
    // (`PLUGINS_UNLOADED`, `VICEHOOK_FAULT`).
    let Ok(lines) = log::read_log(&vh, log::HOOK_LOG) else { return false };
    if director_log::hook_lines(&lines) != (0, 0) {
        return false;
    }
    // (d) the ViceHook log facts: ready, no fault, not off, no `.asi` loaded
    // (the no-plugins line present, no plugin line), a known build.
    let h = log::parse_hook(&lines);
    if !(h.ready && h.faults == 0 && h.stays_off == 0 && h.no_asi_plugins && h.plugin_lines == 0 && h.build_known == Some(true)) {
        return false;
    }
    // (e) the tool's summary (a missing key, `null` or a wrong type fails
    // closed): uninstalled cleanly, no script armed, no console segment and
    // no console code (SECV12b-r2-1).
    if json_str(v, "vicehook", "vh_state_after") != Some("CLEAN") || json_bool(v, "vicehook", "vh_uninstall_failed") != Some(false) {
        return false;
    }
    if !["scripts", "segments", "codes"].iter().all(|k| json_empty_array(v, "vicehook", k)) {
        return false;
    }
    // (f) SECV12a-r2-5: the larp `mod loaded` lines name exactly the
    // expected set, in each of the two forms larp writes.
    let (tr, er) = mod_loaded_names(text);
    if tr != MOD_LOADED_EXPECTED || er != MOD_LOADED_EXPECTED {
        return false;
    }
    // (g) SECV12b-r2-1: no console activity. A missing console log passes;
    // a read one may hold only session banners and known no-number lines;
    // every other read status fails closed.
    match log::read_log(&vh, log::CONSOLE_LOG) {
        Err(FileStatus::Missing) => true,
        Err(_) => false,
        Ok(lines) => {
            let c = log::parse_console(&lines);
            c.segments.is_empty() && c.typed_lines == 0 && c.results_outside_segments == 0 && c.errors_outside_segments == 0 && c.unparsed == 0
        }
    }
}

/// V1-2a scope 4: the overhead codes of one launch folder of arm `arm`
/// (read-only; the capped readers; `summary.json` and the logs are
/// untrusted). `OVERHEAD_ARM_NOT_APPLIED` when the folder does not show the
/// arm: a `plain` launch with a larp `mod loaded` line, a `<dir>\vh`
/// entry or a `vicehook` summary key; a `hooked_dormant` launch failing the
/// SECV12a-r2-3 / -5 rule; (V1-2b) a `host_idle` launch failing the
/// host-idle rule (a)-(g). `COLD_MANIFEST` (only when `measured`) when
/// either copied log stream sets `Flag::ColdManifest`.
pub fn overhead_codes(dir: &Path, arm: OverheadArm, measured: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    let summary = read(&dir.join("summary.json"), SUMMARY_CAP).and_then(|b| {
        let text = String::from_utf8_lossy(b.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&b)).into_owned();
        serde_json::from_str::<serde_json::Value>(&text).ok()
    });
    let play = read(&dir.join("logs").join("play.log"), LOG_CAP).unwrap_or_default();
    let err = read(&dir.join("logs").join("play.log.err"), LOG_CAP).unwrap_or_default();
    let text = format!("{}\n{}", String::from_utf8_lossy(&play), String::from_utf8_lossy(&err));
    let applied = match arm {
        OverheadArm::Plain => {
            let (tr, er) = mod_loaded_names(&text);
            let no_vicehook_key = summary.as_ref().is_some_and(|v| v.is_object() && v.get("vicehook").is_none());
            tr.is_empty() && er.is_empty() && !mbench_detect::fsread::exists_nofollow(&dir.join("vh")) && no_vicehook_key
        }
        OverheadArm::HookedDormant => hooked_applied(dir, summary.as_ref(), &text),
        OverheadArm::HostIdle => host_idle_applied(dir, summary.as_ref(), &text),
    };
    if !applied {
        out.push(codes::OVERHEAD_ARM_NOT_APPLIED);
    }
    if measured {
        let cold = [&play, &err].iter().any(|b| !b.is_empty() && mbench_logs::parse_reader(b.as_slice()).doc.flags.contains(&mbench_core::Flag::ColdManifest));
        if cold {
            out.push(codes::COLD_MANIFEST);
        }
    }
    out
}

// ---------------------------------------------------------------- V1-1F.1

/// Scope 1.3: the combined FG mode of a launch from its config mode and its
/// PresentMon observation (closed table; `M` = `fg::MIN_FG_ROWS`). Zero
/// generated rows never mean "off" on their own (E7).
pub fn fg_combined(config: FgMode, obs: Option<PmFgObs>) -> (FgMode, FgSource, Option<&'static str>) {
    use FgMode::{Off, On, Unknown};
    let m = mbench_presentmon::fg::MIN_FG_ROWS;
    match obs {
        None => (config, FgSource::Config, None),
        Some(PmFgObs::NotCounted(c)) => (config, FgSource::Config, Some(c.as_str())),
        Some(PmFgObs::Generated(g)) if g > 0 && g < m => (Unknown, FgSource::Presentmon, Some(PM_FG_NOT_TYPED)),
        Some(PmFgObs::Generated(g)) if g >= m => match config {
            On => (On, FgSource::ConfigPresentmon, None),
            Unknown => (On, FgSource::Presentmon, None),
            Off => (On, FgSource::Presentmon, Some(codes::FG_CONFIG_MISMATCH)),
        },
        Some(PmFgObs::Generated(_)) => match config {
            Off => (Off, FgSource::ConfigPresentmon, None),
            On => (Unknown, FgSource::ConfigPresentmon, Some(codes::FG_CONFIG_MISMATCH)),
            Unknown => (Unknown, FgSource::Config, None),
        },
    }
}

/// The row flag for a capture with some but fewer than `MIN_FG_ROWS` generated rows.
pub const PM_FG_NOT_TYPED: &str = "PM_FG_NOT_TYPED";

/// `x` within `fg::LAUNCH_TOLERANCE` of the meter (relative to the meter;
/// a NaN fails).
fn near(meter: f64, x: f64) -> bool {
    matches!(((x - meter).abs() / meter).partial_cmp(&mbench_presentmon::fg::LAUNCH_TOLERANCE), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal))
}

/// Which PresentMon number the meter fps matches (approximate: the capture
/// covers a sub-window of the meter's soak; never a gate).
pub fn meter_basis(meter: Option<f64>, app: Option<f64>, disp: Option<f64>) -> MeterBasis {
    let (Some(m), Some(a), Some(d)) = (meter.filter(|v| v.is_finite() && *v > 0.0), app, disp) else {
        return MeterBasis::Unknown;
    };
    match (near(m, a), near(m, d)) {
        (true, true) => MeterBasis::Indistinct,
        (true, false) => MeterBasis::Rendered,
        (false, true) => MeterBasis::Displayed,
        (false, false) => MeterBasis::Neither,
    }
}

/// SR-1F-5(a): the launch's `pm\<name>\summary.json`, opened with writers
/// denied (a reparse point on the final component refused on the handle),
/// read through `take(256 KiB + 1)`, parsed as `PmSummary`
/// (`deny_unknown_fields`) and checked with `check_invariants`. These are
/// well-formedness checks, not proof of who wrote the file.
fn read_pm_summary(p: &Path) -> Option<PmSummary> {
    use std::io::Read;
    let f = mbench_detect::fsread::open_read_deny_write(p).ok()?;
    let mut b = Vec::new();
    f.take(SUMMARY_CAP + 1).read_to_end(&mut b).ok()?;
    if b.len() as u64 > SUMMARY_CAP {
        return None;
    }
    let s: PmSummary = serde_json::from_slice(&b).ok()?;
    s.check_invariants().ok()?;
    Some(s)
}

/// Scope 6: [`evaluate`], then (only with spec `presentmon: true`) the
/// launch's PresentMon evidence at `<sweep_dir>\pm\<name>\summary.json`.
/// Without `presentmon` it returns `evaluate`'s `Facts` unchanged and reads
/// no other path. A missing or unreadable summary, a parse or invariant
/// failure, or a summary that fails the binding checks (not `Valid`, not
/// the pinned PresentMon, another launch id) adds `PM_NOT_CAPTURED`. A bound
/// summary whose frame types do not count (no `FrameType`, `Unknown` rows,
/// an overflowing count) keeps the launch, with its code as the row flag.
/// `pm_code` stays `None` (the runner sets it).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_with_pm(paths: &Paths, c: &Checked, table: &Table, arm: &CheckedArm, dir: &Path, tool_exit: Option<u32>, sweep_dir: &Path, name: &str) -> Facts {
    let mut f = evaluate(paths, c, table, arm, dir, tool_exit);
    if !c.spec.presentmon {
        return f;
    }
    let summary = read_pm_summary(&sweep_dir.join("pm").join(name).join("summary.json"));
    let obs = summary.as_ref().map(|s| mbench_presentmon::fg::observed_fg(s, name));
    use mbench_presentmon::PmFgCode::{PmCaptureInvalid, PmExternalCapture, PmLaunchMismatch};
    if matches!(obs, None | Some(PmFgObs::NotCounted(PmCaptureInvalid | PmExternalCapture | PmLaunchMismatch))) {
        f.codes.push(codes::PM_NOT_CAPTURED);
    }
    let (mode, source, flag) = fg_combined(f.fg_config, obs);
    f.fg = mode;
    f.fg_source = source;
    f.fg_flag = flag;
    if let (Some(s), Some(PmFgObs::Generated(_))) = (&summary, obs) {
        let ok = |v: Option<f64>| v.filter(|x| x.is_finite() && *x > 0.0);
        f.rendered_fps = ok(s.app_fps);
        f.displayed_fps = ok(s.displayed_fps);
    }
    f.capped_rendered = f.rendered_fps.map(|r| is_capped(r, f.effective_cap));
    f.capped = f.capped_meter || f.capped_rendered == Some(true);
    f.meter_basis = meter_basis(f.fps, f.rendered_fps, f.displayed_fps);
    f.codes.dedup();
    f
}
