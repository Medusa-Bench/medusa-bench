// SPDX-License-Identifier: GPL-3.0-or-later
//! The run history (SECUI-8): read-only, exactly two folder levels below the
//! runs root (`<yyyy-mm-dd>\director-<digits>`), each level checked as a plain
//! directory on a fixed drive. Only `pack-run.json` (capped, strictly parsed)
//! and the score are read; the list shows date, pack and score, never a path.

use crate::args::{Choice, Pack, CHOICES, EVERY};
use crate::report::{self, FpsBasis};
use mbench_detect::fsread;
use mbench_score::record::{PackRunRecord, FILE};
use std::path::{Path, PathBuf};

pub const MAX_ROWS: usize = 50;
/// Most entries [`list_entries`] returns (the same cap as [`list`]).
pub const MAX_ENTRIES: usize = 50;
/// Cap on reading one run's `pack-run.json`. The pretty-printed record holds
/// per-scene metadata (motion, crowd, clock) and, for personal runs, up to 16
/// detected settings, so it can exceed the old 4 KiB limit; 64 KiB matches the
/// other small JSON caps (sweep spec, capture summary) while staying bounded.
const RECORD_CAP: u64 = 64 * 1024;
const SESSION_CAP: u64 = 16 * 1024;
const SESSION_FILE: &str = "session.json";

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `2026-12-13 14:05` (local), or the folder date alone.
    pub when: String,
    pub pack: String,
    pub score: String,
    /// For matching the current run and opening its folder; never displayed.
    pub launch_ms: u64,
    pub pack_id: String,
    pub dir: PathBuf,
    /// Local minus UTC in minutes the run recorded, for reading it back.
    pub tz_min: Option<i32>,
}

impl Row {
    /// The one line shown in the history list.
    pub fn line(&self) -> String {
        format!("{}   {}   {}", self.when, self.pack, self.score)
    }
}

fn is_date(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

fn run_number(n: &str) -> Option<u64> {
    let d = n.strip_prefix("director-")?;
    // T5/OL1: a session launch's part folders are `director-<ms>-p<k>` (k 1..=8); the launch
    // folder itself has no pack-run.json and is skipped by `row`.
    let d = match d.split_once("-p") {
        Some((ms, k)) if k.len() == 1 && (b'1'..=b'8').contains(&k.as_bytes()[0]) => ms,
        Some(_) => return None,
        None => d,
    };
    (!d.is_empty() && d.len() <= 16 && d.bytes().all(|c| c.is_ascii_digit())).then(|| d.parse().ok()).flatten()
}

fn plain(p: &Path) -> bool {
    mbench_vicehook::verify::check_path(p).is_ok() && fsread::is_plain_dir(p)
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|rd| rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default()
}

fn pack_label(id: &str) -> String {
    EVERY.iter().find(|p| p.pack_id() == id).map_or_else(|| id.to_string(), |p| p.short().to_string())
}

/// The name of a shortened (`--quick`) Standard run: the 0.1.0 launcher's Standard, which
/// never compares with the full-length Standard of 0.1.1 and later.
pub const SHORT_STANDARD: &str = "Standard benchmark (shortened)";

/// Whole-run test name: a single flights run is the first launch of an Extended run (or a
/// shortened Standard); every other pack keeps its own short name.
fn run_label(id: &str, quick: bool) -> String {
    if id == "v02" {
        if quick {
            SHORT_STANDARD.to_string()
        } else {
            Choice::Extended.title().to_string()
        }
    } else {
        pack_label(id)
    }
}

/// `yyyy-mm-dd hh:mm` from a UTC epoch ms and a local offset in minutes.
pub fn local_time(utc_ms: u64, tz_min: Option<i32>) -> Option<String> {
    let secs = i64::try_from(utc_ms / 1000).ok()?.checked_add(i64::from(tz_min?) * 60)?;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60))
}

fn row(date: &str, dir: &Path) -> Option<Row> {
    // The unmeasured warm-up run is not a result.
    if crate::warmup::is_warmup_run(dir) {
        return None;
    }
    let text = fsread::read_capped(&dir.join(FILE), RECORD_CAP).ok()?;
    let rec = PackRunRecord::parse(std::str::from_utf8(&text).ok()?)?;
    let (card, _pm) = report::load_card(dir, rec.tz_offset_min);
    let quick = card.quick || rec.quick == Some(true);
    let score = match (card.score, card.partial) {
        (Some(s), false) => format!("{s:.1}"),
        (Some(s), true) => format!("{s:.1} (partial)"),
        (None, _) => "-".to_string(),
    };
    let when = local_time(rec.launch_utc_ms, rec.tz_offset_min).unwrap_or_else(|| date.to_string());
    Some(Row { when, pack: run_label(&rec.pack_id, quick), score, launch_ms: rec.launch_utc_ms, pack_id: rec.pack_id, dir: dir.to_path_buf(), tz_min: rec.tz_offset_min })
}

/// The newest [`MAX_ROWS`] runs below `root`, newest first. Anything that
/// does not fit (a link, a file, a bad name, an odd record) is skipped.
pub fn list(root: &Path) -> Vec<Row> {
    let mut out = Vec::new();
    if !plain(root) {
        return out;
    }
    let mut dates: Vec<String> = names(root).into_iter().filter(|n| is_date(n)).collect();
    dates.sort_unstable_by_key(|d| std::cmp::Reverse(d.clone()));
    for d in dates {
        let dd = root.join(&d);
        if !plain(&dd) {
            continue;
        }
        let mut runs: Vec<(u64, String)> = names(&dd).into_iter().filter_map(|n| run_number(&n).map(|k| (k, n))).collect();
        runs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        for (_, n) in runs {
            let rd = dd.join(&n);
            if let Some(r) = plain(&rd).then(|| row(&d, &rd)).flatten() {
                out.push(r);
                if out.len() >= MAX_ROWS {
                    return out;
                }
            }
        }
    }
    out
}

/// The run this launcher started: same pack id, launched between 5 s before
/// the spawn and the exit.
pub fn find_current(rows: &[Row], spawn_ms: u64, exit_ms: u64, pack: Pack) -> Option<&Row> {
    rows.iter().filter(|r| r.pack_id == pack.pack_id() && r.launch_ms + 5_000 >= spawn_ms && r.launch_ms <= exit_ms).max_by_key(|r| r.launch_ms)
}

// ---------- session-aware history (one entry per launch; chained runs grouped) ----------

/// The state of one run or session entry, in plain words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStatus {
    Valid,
    Partial,
    EndedEarly,
    Invalid,
}

impl HistoryStatus {
    pub fn label(self) -> &'static str {
        match self {
            HistoryStatus::Valid => "Valid",
            HistoryStatus::Partial => "Partial",
            HistoryStatus::EndedEarly => "Ended early",
            HistoryStatus::Invalid => "Invalid",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            HistoryStatus::Valid => "valid",
            HistoryStatus::Partial => "partial",
            HistoryStatus::EndedEarly => "ended-early",
            HistoryStatus::Invalid => "invalid",
        }
    }
}

/// One part of a run: the whole run for a single-pack launch, or one pack of a
/// chained (one-launch) session.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryPart {
    /// The part's own run folder (`director-<ms>` or `director-<ms>-p<k>`).
    pub dir: PathBuf,
    pub pack_id: String,
    pub test_label: String,
    pub score: Option<f64>,
    /// Rendered (PresentMon) average fps, when recorded.
    pub rendered_fps: Option<f64>,
    /// The headline fps (rendered when known, else the game's meter behind the score).
    pub overall_fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub partial: bool,
    /// A usable score exists (false for an invalid part).
    pub valid: bool,
    pub status: HistoryStatus,
    pub status_text: String,
    pub quick: bool,
    pub personal: bool,
    pub fps_basis: FpsBasis,
    /// The comparability key of this part, when it has one.
    pub comparability: Option<String>,
    /// Settings shown in the history table (preset text or "My settings").
    pub settings_label: String,
    /// 0.1.6: the runtime the part ran on, short (`larp v1.3.1-amd-rc.3`), or empty.
    pub runtime_label: String,
}

/// One finished run or chained session launch, as the History and Results screens see it.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// Local `yyyy-mm-dd hh:mm`, or the folder date when no offset was recorded.
    pub when: String,
    pub launch_ms: u64,
    pub tz_min: Option<i32>,
    /// Plain test name, no paths ("Standard benchmark", "Extended benchmark", "Driving", ...).
    pub test_label: String,
    /// For a single run its pack id; for a session the joined part pack ids (`v02+v02-drive+...`).
    pub pack_id: String,
    pub quick: bool,
    pub personal: bool,
    pub status: HistoryStatus,
    pub status_text: String,
    /// The folder to open for this entry. For a chained session this is the base
    /// session launch folder (`director-<ms>`, which keeps `session.json`, the raw
    /// logs and shared artifacts); its parts hold the scoreable run folders. Use
    /// [`HistoryEntry::data_dir`] to get the first part folder that has data.
    pub dir: PathBuf,
    /// The parts in session order (a single run has one part, its own folder).
    pub parts: Vec<HistoryPart>,
    /// For a chained session: every part pack id the session declared, in
    /// session order, including declared parts whose folder or record is
    /// missing. Empty for a single run.
    pub declared_parts: Vec<String>,
    /// True when this entry groups several parts of one session launch.
    pub chained: bool,
    // Display-ready summary of the entry as a whole. A chained session has no
    // numeric score/fps aggregate here (each part keeps its own pack, scene table and
    // score), so the numbers stay None; 0.1.5: its texts show the benchmark's combined
    // score, FPS and 1% low with the Results page's own rule (`combine_reports`), or "-"
    // when the parts cannot be combined. No number is invented.
    pub score: Option<f64>,
    pub rendered_fps: Option<f64>,
    pub overall_fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub score_text: String,
    pub fps_text: String,
    pub low1_text: String,
    /// Settings summary shared by the parts (`My settings`, preset text, ...).
    pub settings_label: String,
    /// 0.1.6: the runtime(s) the parts ran on, short, joined with " / " (empty when unknown).
    pub runtime_label: String,
    /// Comparability key for a single run, or the common key of every part of a session.
    pub comparability: Option<String>,
    /// The headline basis for a single run (`None` for a chained session, which has parts).
    pub fps_basis: Option<FpsBasis>,
    /// 0.1.6: how many of its parts are on medusabench.com (from the parts' link files).
    pub online: crate::online::Online,
}

impl HistoryEntry {
    /// The one line shown in the legacy/compact history row.
    pub fn line(&self) -> String {
        format!("{}   {}   {}", self.when, self.test_label, self.score_text)
    }

    /// The folder whose run data (score, scenes, screenshots) represents this entry:
    /// the run itself for a single run; for a chained session the first part with a
    /// usable result, else the first part, else the base session folder.
    pub fn data_dir(&self) -> &Path {
        if self.chained {
            self.parts.iter().find(|p| p.valid).or_else(|| self.parts.first()).map_or(self.dir.as_path(), |p| p.dir.as_path())
        } else {
            &self.dir
        }
    }

    /// The primary part of a chained session (first with a usable result, else first).
    pub fn primary_part(&self) -> Option<&HistoryPart> {
        if self.chained {
            self.parts.iter().find(|p| p.valid).or_else(|| self.parts.first())
        } else {
            self.parts.first()
        }
    }

    /// True when two entries share the same comparable baseline (same test pack,
    /// same length, same comparability key, neither personal). Used for "since your
    /// last run" matching on history rows without loading full reports.
    pub fn same_baseline(&self, other: &HistoryEntry) -> bool {
        if self.personal || other.personal || self.quick != other.quick || self.pack_id != other.pack_id {
            return false;
        }
        match (&self.comparability, &other.comparability) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        }
    }
}

fn fmt1(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), |x| format!("{x:.1}"))
}

fn score_str(score: Option<f64>, partial: bool) -> String {
    match (score, partial) {
        (Some(s), false) => format!("{s:.1}"),
        (Some(s), true) => format!("{s:.1} (partial)"),
        (None, _) => "-".to_string(),
    }
}

fn read_record(dir: &Path) -> Option<PackRunRecord> {
    let text = fsread::read_capped(&dir.join(FILE), RECORD_CAP).ok()?;
    PackRunRecord::parse(std::str::from_utf8(&text).ok()?)
}

fn settings_label(rep: &report::Report) -> String {
    if rep.personal() {
        return "My settings".to_string();
    }
    if let Some(p) = rep.preset.as_deref().filter(|p| !p.is_empty()) {
        return p.replace('-', " ");
    }
    let mut bits: Vec<String> = Vec::new();
    if let Some(c) = &rep.console {
        bits.push(match c.as_str() {
            "series-x" => "Series X".to_string(),
            "series-s" => "Series S".to_string(),
            x => x.to_string(),
        });
    }
    if let Some(r) = &rep.resolution {
        bits.push(r.clone());
    }
    bits.join(", ")
}

fn classify_report(rep: &report::Report, stopped_early: bool) -> (HistoryStatus, String) {
    // g6: an early end is classified before score absence; a missing score is
    // only an extra note beside it, never a reason to hide Why it ended.
    if stopped_early || rep.crash.is_some() || !rep.game_crashed.is_empty() {
        let detail = if let Some(c) = &rep.crash {
            c.title.to_string()
        } else if !rep.game_crashed.is_empty() {
            "the game crashed".to_string()
        } else {
            "stopped on request".to_string()
        };
        let score_note = if rep.score.is_none() { " (no score)" } else { "" };
        return (HistoryStatus::EndedEarly, format!("Ended early: {detail}{score_note}"));
    }
    if rep.score.is_none() {
        let why = rep.no_score.clone().unwrap_or_else(|| "no usable score".to_string());
        return (HistoryStatus::Invalid, format!("No score: {why}"));
    }
    if rep.partial {
        let detail = crate::report::missing_text(&rep.missing_scenes, &rep.left_out);
        return (HistoryStatus::Partial, format!("Partial: {detail}"));
    }
    (HistoryStatus::Valid, "All scenes measured".to_string())
}

fn part_from_report(dir: &Path, rep: &report::Report, rec: &PackRunRecord) -> HistoryPart {
    let (status, status_text) = classify_report(rep, rec.stopped_early == Some(true));
    let quick = rep.quick || rec.quick == Some(true);
    let personal = rep.personal() || rec.personal == Some(true);
    HistoryPart {
        dir: dir.to_path_buf(),
        pack_id: rec.pack_id.clone(),
        test_label: pack_label(&rec.pack_id),
        score: rep.score,
        rendered_fps: rep.rendered_fps,
        overall_fps: rep.overall_fps,
        low1_fps: rep.low1_fps,
        p99_ms: rep.p99_ms,
        partial: rep.partial,
        valid: rep.score.is_some(),
        status,
        status_text,
        quick,
        personal,
        fps_basis: rep.fps_basis,
        comparability: if personal { None } else { rep.comparability.clone() },
        settings_label: settings_label(rep),
        runtime_label: rep.runtime.first().map(|r| runtime_short(r)).unwrap_or_default(),
    }
}

/// 0.1.6: a run's runtime label without its GPU line and commit: `larp v1.3.1-amd-rc.3 (amd)
/// d61fde2856d0` -> `larp v1.3.1-amd-rc.3`, `clancy (version unknown)` -> `clancy`.
pub fn runtime_short(label: &str) -> String {
    let mut words = label.split_whitespace();
    let Some(family) = words.next() else { return String::new() };
    match words.next() {
        Some(v) if !v.starts_with('(') && !(v.len() == 12 && v.bytes().all(|b| b.is_ascii_hexdigit())) => format!("{family} {v}"),
        _ => family.to_string(),
    }
}

fn entry_from_run(date: &str, dir: &Path) -> Option<HistoryEntry> {
    if crate::warmup::is_warmup_run(dir) {
        return None;
    }
    let rec = read_record(dir)?;
    let rep = report::load(dir, rec.tz_offset_min);
    let part = part_from_report(dir, &rep, &rec);
    let when = local_time(rec.launch_utc_ms, rec.tz_offset_min).unwrap_or_else(|| date.to_string());
    let entry = HistoryEntry {
        when,
        launch_ms: rec.launch_utc_ms,
        tz_min: rec.tz_offset_min,
        test_label: run_label(&rec.pack_id, part.quick),
        pack_id: rec.pack_id.clone(),
        quick: part.quick,
        personal: part.personal,
        status: part.status,
        status_text: part.status_text.clone(),
        dir: dir.to_path_buf(),
        parts: vec![part.clone()],
        declared_parts: Vec::new(),
        chained: false,
        score: part.score,
        rendered_fps: part.rendered_fps,
        overall_fps: part.overall_fps,
        low1_fps: part.low1_fps,
        p99_ms: part.p99_ms,
        score_text: score_str(part.score, part.partial),
        fps_text: fmt1(part.overall_fps),
        low1_text: fmt1(part.low1_fps),
        settings_label: part.settings_label.clone(),
        runtime_label: part.runtime_label.clone(),
        comparability: part.comparability.clone(),
        fps_basis: Some(part.fps_basis),
        online: crate::online::Online::of_dirs(&[dir]),
    };
    Some(entry)
}

/// Parse the launch folder's `session.json` strictly. Returns `(folder, pack_id)`
/// in session order; any odd shape rejects the whole file (the parts then show
/// as single entries, never grouped with unrelated runs).
fn parse_session(text: &str, base_name: &str) -> Option<Vec<(String, String)>> {
    let schema = report::json_field_str(text, "schema")?;
    if !(schema == "mbench-session/1" || schema == "lbench-session/1") {
        return None;
    }
    let ms_text = base_name.strip_prefix("director-")?;
    if ms_text.is_empty() || ms_text.len() > 16 || !ms_text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let pos = report::json_member_start(text, "parts")?;
    let objs = report::json_array_objects_at(text, pos)?;
    if objs.is_empty() || objs.len() > 8 {
        return None;
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for obj in objs {
        let folder = report::json_field_str(obj, "folder")?;
        let pack_id = report::json_field_str(obj, "pack_id")?;
        let suffix = folder.strip_prefix(base_name)?.strip_prefix("-p")?;
        if suffix.len() != 1 || !(b'1'..=b'8').contains(&suffix.as_bytes()[0]) {
            return None;
        }
        if out.iter().any(|(f, _)| f == &folder) {
            return None;
        }
        if pack_id.is_empty() || pack_id.len() > 32 || !pack_id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
            return None;
        }
        out.push((folder, pack_id));
    }
    Some(out)
}

fn read_session(date_dir: &Path, base_name: &str) -> Option<Vec<(String, String)>> {
    let base = date_dir.join(base_name);
    if !plain(&base) {
        return None;
    }
    let raw = fsread::read_capped(&base.join(SESSION_FILE), SESSION_CAP).ok()?;
    parse_session(std::str::from_utf8(&raw).ok()?, base_name)
}

/// The name of a one-launch session, from its exact declared part list: a launcher choice
/// is named only when the list is exactly that choice's parts (with or without its
/// explosions part); the 0.1.0 shortened Standard (flights, drive, the 0.1.0 explosions
/// pack, all `--quick`) keeps its own name; any other list names its parts.
fn session_test_label(declared: &[&str], parts: &[HistoryPart], quick: bool) -> String {
    let is = |want: &[&str]| declared == want;
    if quick && (is(&["v02", "v02-drive"]) || is(&["v02", "v02-drive", "v02-combat"])) {
        return SHORT_STANDARD.to_string();
    }
    if !quick {
        if let Some(c) = CHOICES.iter().find(|c| [false, true].iter().any(|fx| c.parts(*fx).iter().map(|p| p.pack_id()).eq(declared.iter().copied()))) {
            return c.title().to_string();
        }
    }
    if parts.is_empty() {
        "Session".to_string()
    } else {
        parts.iter().map(|p| p.test_label.clone()).collect::<Vec<_>>().join(" + ")
    }
}

fn entry_from_session(date: &str, date_dir: &Path, base_name: &str, ms: u64, declared: &[(String, String)]) -> Option<HistoryEntry> {
    let base_dir = date_dir.join(base_name);
    if crate::warmup::is_warmup_run(&base_dir) {
        return None;
    }
    let mut parts: Vec<HistoryPart> = Vec::new();
    let mut missing = 0usize;
    let mut launch_ms = ms;
    let mut tz_min: Option<i32> = None;
    let mut when: Option<String> = None;
    let mut have_launch = false;
    let mut quick = false;
    let mut personal = false;
    let mut settings: Vec<String> = Vec::new();
    let mut runtimes: Vec<String> = Vec::new();
    let mut reports: Vec<report::Report> = Vec::new();
    for (folder, declared_pack) in declared {
        let pdir = date_dir.join(folder);
        if !plain(&pdir) {
            missing += 1;
            continue;
        }
        if crate::warmup::is_warmup_run(&pdir) {
            // The whole launch was the unmeasured warm-up run.
            return None;
        }
        let Some(rec) = read_record(&pdir) else {
            missing += 1;
            continue;
        };
        if rec.pack_id != *declared_pack {
            missing += 1;
            continue;
        }
        let rep = report::load(&pdir, rec.tz_offset_min);
        let part = part_from_report(&pdir, &rep, &rec);
        reports.push(rep);
        if !have_launch {
            launch_ms = rec.launch_utc_ms;
            tz_min = rec.tz_offset_min;
            when = local_time(rec.launch_utc_ms, rec.tz_offset_min);
            have_launch = true;
        }
        quick |= part.quick;
        personal |= part.personal;
        if !part.settings_label.is_empty() && !settings.contains(&part.settings_label) {
            settings.push(part.settings_label.clone());
        }
        if !part.runtime_label.is_empty() && !runtimes.contains(&part.runtime_label) {
            runtimes.push(part.runtime_label.clone());
        }
        parts.push(part);
    }
    let when = when.unwrap_or_else(|| date.to_string());
    let declared_packs: Vec<&str> = declared.iter().map(|(_, p)| p.as_str()).collect();
    // H: a session's identity is its exact declared part list (a missing part never makes a
    // Standard with explosions look like a Standard without them, or a Night like a Standard).
    let pack_id = declared_packs.join("+");
    let test_label = session_test_label(&declared_packs, &parts, quick);
    let all_invalid = parts.iter().all(|p| !p.valid);
    let any_early = parts.iter().any(|p| p.status == HistoryStatus::EndedEarly);
    let any_partial = missing > 0 || parts.iter().any(|p| matches!(p.status, HistoryStatus::Partial | HistoryStatus::Invalid));
    let (status, status_text) = if parts.is_empty() || all_invalid {
        let text = if parts.is_empty() {
            if missing > 0 {
                format!("No usable part ({missing} missing)")
            } else {
                "No usable part".to_string()
            }
        } else {
            "No part produced a usable score".to_string()
        };
        (HistoryStatus::Invalid, text)
    } else if any_early {
        let p = parts.iter().find(|p| p.status == HistoryStatus::EndedEarly).expect("any_early");
        let detail = p.status_text.strip_prefix("Ended early: ").unwrap_or(&p.status_text);
        (HistoryStatus::EndedEarly, format!("Ended early in {}: {}", p.test_label, detail))
    } else if any_partial {
        let text = if missing > 0 {
            format!("{} of {} parts measured", parts.iter().filter(|p| p.valid).count(), declared.len())
        } else {
            "some scenes were not measured".to_string()
        };
        (HistoryStatus::Partial, text)
    } else {
        (HistoryStatus::Valid, format!("All {} parts measured", parts.len()))
    };
    let comparability = parts.first().and_then(|first| {
        let key = first.comparability.clone()?;
        parts.iter().all(|p| p.comparability.as_deref() == Some(key.as_str())).then_some(key)
    });
    // 0.1.5: one benchmark, one score: the Results page's combined numbers, not "N parts".
    let combined = (!reports.is_empty()).then(|| crate::ui::combine_reports(&reports.iter().collect::<Vec<_>>()));
    let combined_partial = missing > 0 || combined.as_ref().is_some_and(|c| c.partial);
    let (score_text, fps_text, low1_text) = match &combined {
        Some(c) if c.score.is_some() => (score_str(c.score, combined_partial), fmt1(c.fps), fmt1(c.low1)),
        _ => ("-".to_string(), "-".to_string(), "-".to_string()),
    };
    let online = crate::online::Online::of_dirs(&parts.iter().map(|p| p.dir.clone()).collect::<Vec<_>>());
    Some(HistoryEntry {
        online,
        when,
        launch_ms,
        tz_min,
        test_label,
        pack_id,
        quick,
        personal,
        status,
        status_text,
        dir: base_dir,
        parts,
        declared_parts: declared.iter().map(|(_, p)| p.clone()).collect(),
        chained: true,
        score: None,
        rendered_fps: None,
        overall_fps: None,
        low1_fps: None,
        p99_ms: None,
        score_text,
        fps_text,
        low1_text,
        settings_label: settings.join(" / "),
        runtime_label: runtimes.join(" / "),
        comparability,
        fps_basis: None,
    })
}

/// The newest [`MAX_ENTRIES`] entries below `root`, newest first. A chained
/// (one-launch) session's base folder and its `director-<ms>-p<k>` parts group
/// into one [`HistoryEntry`] when the base has a valid `session.json`; plain
/// single runs stay single entries; orphan parts whose base is missing or
/// unreadable show as single entries. Links, bad names, odd records and warm-up
/// runs are skipped as in [`list`].
pub fn list_entries(root: &Path) -> Vec<HistoryEntry> {
    list_entries_report(root).0
}

/// True when `dir` carries finished-run result files written beside
/// `pack-run.json` (so a folder whose record went missing is still a finished
/// run that could not be read, not an in-progress folder).
fn has_result_artifacts(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        matches!(n.as_str(), "display.json" | "os-events.json" | "pdh.json" | "summary.json" | "pm-windows.json" | "routes.json")
            || (n.starts_with("scene-") && n.ends_with(".png"))
    })
}

/// A run folder counts as skipped when it has a record file that could not be
/// used, or when a finished run's result files are there without a record. An
/// in-progress run folder (no `pack-run.json` yet, only logs/vh so far) is not
/// counted.
fn is_unreadable_run_folder(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(FILE)).is_ok() || has_result_artifacts(dir)
}

/// The newest [`MAX_ENTRIES`] entries plus how many finished run folders below
/// `root` were skipped because their `pack-run.json` was unreadable, too large
/// or not a valid record (or the folder has result files but no record). A
/// session base folder with `session.json` and an in-progress folder are not
/// counted.
pub fn list_entries_report(root: &Path) -> (Vec<HistoryEntry>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    if !plain(root) {
        return (out, 0);
    }
    let mut dates: Vec<String> = names(root).into_iter().filter(|n| is_date(n)).collect();
    dates.sort_unstable_by_key(|d| std::cmp::Reverse(d.clone()));
    for d in dates {
        let dd = root.join(&d);
        if !plain(&dd) {
            continue;
        }
        let mut runs: Vec<(u64, String)> = names(&dd).into_iter().filter_map(|n| run_number(&n).map(|k| (k, n))).collect();
        runs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        // Valid session launches in this date folder, by launch ms.
        let mut sessions: std::collections::BTreeMap<u64, (String, Vec<(String, String)>)> = std::collections::BTreeMap::new();
        for (ms, n) in &runs {
            if n == &format!("director-{ms}") {
                if let Some(declared) = read_session(&dd, n) {
                    sessions.insert(*ms, (n.clone(), declared));
                }
            }
        }
        let mut emitted: Vec<u64> = Vec::new();
        for (ms, n) in runs {
            if let Some((base_name, declared)) = sessions.get(&ms) {
                let belongs = n == *base_name || declared.iter().any(|(f, _)| f == &n);
                if belongs {
                    if emitted.contains(&ms) {
                        continue;
                    }
                    emitted.push(ms);
                    if let Some(e) = entry_from_session(&d, &dd, base_name, ms, declared) {
                        out.push(e);
                        if out.len() >= MAX_ENTRIES {
                            return (out, skipped);
                        }
                    }
                    continue;
                }
            }
            let rd = dd.join(&n);
            if !plain(&rd) {
                continue;
            }
            if let Some(e) = entry_from_run(&d, &rd) {
                out.push(e);
                if out.len() >= MAX_ENTRIES {
                    return (out, skipped);
                }
            } else if !crate::warmup::is_warmup_run(&rd) && !fsread::exists_nofollow(&rd.join(SESSION_FILE)) && is_unreadable_run_folder(&rd) {
                skipped += 1;
            }
        }
    }
    (out, skipped)
}

/// The entry of the launch this launcher started (same pack on a part or single
/// run, launched between 5 s before the spawn and the exit).
pub fn find_current_entry(entries: &[HistoryEntry], spawn_ms: u64, exit_ms: u64, pack: Pack) -> Option<&HistoryEntry> {
    let id = pack.pack_id();
    entries.iter().filter(|e| e.launch_ms + 5_000 >= spawn_ms && e.launch_ms <= exit_ms && (e.pack_id == id || e.parts.iter().any(|p| p.pack_id == id))).max_by_key(|e| e.launch_ms)
}

/// The part folder of the launch this launcher started for `pack`.
pub fn find_current_part(entries: &[HistoryEntry], spawn_ms: u64, exit_ms: u64, pack: Pack) -> Option<&HistoryPart> {
    let id = pack.pack_id();
    entries
        .iter()
        .filter(|e| e.launch_ms + 5_000 >= spawn_ms && e.launch_ms <= exit_ms)
        .filter_map(|e| e.parts.iter().find(|p| p.pack_id == id).map(|p| (e.launch_ms, p)))
        .max_by_key(|(ms, _)| *ms)
        .map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_short_keeps_family_and_version_only() {
        assert_eq!(runtime_short("larp v1.3.1-amd-rc.3 (amd) d61fde2856d0"), "larp v1.3.1-amd-rc.3");
        assert_eq!(runtime_short("clancy v1.9.3 b1d47523482b"), "clancy v1.9.3");
        assert_eq!(runtime_short("clancy (version unknown)"), "clancy");
        assert_eq!(runtime_short("LarpCity v1.3.1-amd-rc.3 (untested runtime)"), "LarpCity v1.3.1-amd-rc.3");
        assert_eq!(runtime_short("runtime d61fde2856d0"), "runtime");
        assert_eq!(runtime_short(""), "");
    }

    use super::*;
    use mbench_testkit as tk;

    fn rec(pack: &str, ms: u64) -> String {
        PackRunRecord::new(pack, &"a".repeat(64), ms, Some(0)).to_json()
    }

    #[test]
    fn local_time_math() {
        assert_eq!(local_time(1_797_091_714_343, Some(0)).as_deref(), Some("2026-12-12 16:08"));
        assert_eq!(local_time(1_797_091_714_343, Some(-300)).as_deref(), Some("2026-12-12 11:08"));
        assert_eq!(local_time(0, None), None);
    }

    /// T5/OL1: a one-launch session's part folders are listed (each with its own pack id);
    /// the launch folder (no pack-run.json) and odd suffixes are not; `find_current` finds each part.
    #[test]
    fn session_part_folders_are_runs() {
        assert_eq!(run_number("director-1797255638489-p1"), Some(1_797_255_638_489));
        assert_eq!(run_number("director-12-p8"), Some(12));
        for bad in ["director-12-p0", "director-12-p9", "director-12-p10", "director-12-px", "director-12-", "director--p1", "director-12-q1"] {
            assert_eq!(run_number(bad), None, "{bad}");
        }
        let t = tk::temp();
        let r = t.path();
        tk::put(r, "2026-12-15/director-9000/session.json", "{}");
        tk::put(r, "2026-12-15/director-9000-p1/pack-run.json", rec("v02", 9_000));
        tk::put(r, "2026-12-15/director-9000-p2/pack-run.json", rec("v02-drive", 9_000));
        tk::put(r, "2026-12-15/director-9000-p3/pack-run.json", rec("v02-combat", 9_000));
        let rows = list(r);
        let ids: Vec<&str> = rows.iter().map(|x| x.pack_id.as_str()).collect();
        assert_eq!(ids, ["v02-combat", "v02-drive", "v02"]);
        for p in [Pack::V02, Pack::V02Drive, Pack::V02Combat] {
            assert_eq!(find_current(&rows, 8_000, 20_000, p).map(|x| x.pack_id.as_str()), Some(p.pack_id()));
        }
    }

    #[test]
    fn lists_newest_first_and_skips_decoys() {
        let t = tk::temp();
        let r = t.path();
        tk::put(r, "2026-12-12/director-1000/pack-run.json", rec("v01", 1_000));
        tk::put(r, "2026-12-13/director-3000/pack-run.json", rec("motion-pan", 3_000));
        tk::put(r, "2026-12-13/director-2000/pack-run.json", rec("v01", 2_000));
        // Decoys: a file named like a date, a file named like a run, bad name, bad JSON, wrong schema.
        tk::put(r, "2026-12-14", "x");
        tk::put(r, "2026-12-13/director-4000", "x");
        tk::put(r, "2026-12-13/director-12x/pack-run.json", rec("v01", 5));
        tk::put(r, "2026-12-13/director-5000/pack-run.json", "{not json");
        tk::put(r, "2026-12-13/director-6000/pack-run.json", rec("v01", 6_000).replace("mbench-pack-run/2", "other/9"));
        tk::put(r, "2026-12-13/notes/pack-run.json", rec("v01", 7));
        tk::sparse(r, "2026-12-13/director-7000/pack-run.json", 1 << 20);
        let rows = list(r);
        let ids: Vec<(&str, u64)> = rows.iter().map(|x| (x.pack_id.as_str(), x.launch_ms)).collect();
        assert_eq!(ids, vec![("motion-pan", 3_000), ("v01", 2_000), ("v01", 1_000)]);
        assert_eq!(rows[0].pack, "Motion pan");
        assert_eq!(rows[1].pack, "v0.1 Full");
        assert_eq!(rows[0].score, "-");
        for x in &rows {
            assert!(!x.line().contains(":\\") && !x.line().contains("\\\\"), "{}", x.line());
        }
    }

    #[test]
    fn junctions_are_not_followed() {
        let t = tk::temp();
        let outside = tk::temp();
        tk::put(outside.path(), "director-9000/pack-run.json", rec("v01", 9_000));
        tk::put(t.path(), "2026-12-11/director-1/pack-run.json", rec("v01", 1));
        tk::junction(&t.path().join("2026-12-13"), outside.path());
        tk::mkdir(t.path(), "2026-12-12");
        tk::junction(&t.path().join("2026-12-12").join("director-8000"), &outside.path().join("director-9000"));
        let rows = list(t.path());
        assert_eq!(rows.iter().map(|x| x.launch_ms).collect::<Vec<_>>(), vec![1]);
        // A junction as the root is refused too.
        let link = tk::temp();
        tk::junction(&link.path().join("root"), t.path());
        assert!(list(&link.path().join("root")).is_empty());
    }

    #[test]
    fn root_must_be_a_local_plain_dir_and_rows_are_capped() {
        assert!(list(Path::new(r"\\localhost\c$\x")).is_empty());
        assert!(list(Path::new(r"C:\definitely\not\here")).is_empty());
        let t = tk::temp();
        for i in 0..60u64 {
            tk::put(t.path(), &format!("2026-12-13/director-{}/pack-run.json", 1000 + i), rec("v01", 1000 + i));
        }
        let rows = list(t.path());
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(rows[0].launch_ms, 1059);
    }

    #[test]
    fn current_run_by_time_and_pack() {
        let mk = |ms: u64, id: &str| Row { when: String::new(), pack: String::new(), score: String::new(), launch_ms: ms, pack_id: id.into(), dir: PathBuf::new(), tz_min: None };
        let rows = vec![mk(100_000, "v01"), mk(50_000, "v01"), mk(120_000, "motion-pan")];
        assert_eq!(find_current(&rows, 98_000, 500_000, Pack::V01Full).map(|r| r.launch_ms), Some(100_000));
        assert_eq!(find_current(&rows, 200_000, 500_000, Pack::V01Full), None);
        assert_eq!(find_current(&rows, 98_000, 500_000, Pack::MotionPan).map(|r| r.launch_ms), Some(120_000));
        assert_eq!(find_current(&rows, 98_000, 110_000, Pack::MotionPan), None);
    }

    /// Lay a real scoring run (the score crate's trimmed fixture) out at `rel`.
    fn put_scoring_run(root: &Path, rel: &str, rec: PackRunRecord) {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log")] {
            let b = std::fs::read(src.join(from)).unwrap();
            tk::put(root, &format!("{rel}/{to}"), b);
        }
        tk::put(root, &format!("{rel}/pack-run.json"), rec.to_json().as_bytes());
    }

    fn scoring_rec(pack: &str, ms: u64, quick: bool) -> PackRunRecord {
        PackRunRecord::new(pack, &"a".repeat(64), ms, Some(0)).with_quick(quick)
    }

    fn session_tree(quick: bool) -> tk::TempDir {
        let t = tk::temp();
        put_session(t.path(), 1_797_090_671_112, &["v02", "v02-drive", "v02-combat"], quick);
        t
    }

    /// Lay one one-launch session (base folder with `session.json`, one scoring part per pack)
    /// out below `root`, every part with the same fixed-preset fingerprint.
    fn put_session(root: &Path, ms: u64, packs: &[&str], quick: bool) {
        let base = format!("2026-12-12/director-{ms}");
        let parts: Vec<String> = packs.iter().enumerate().map(|(i, p)| format!(r#"{{"folder": "director-{ms}-p{}", "pack_id": "{p}", "first_scene": {i}, "scenes": 1}}"#, i + 1)).collect();
        tk::put(root, &format!("{base}/session.json"), format!(r#"{{"schema": "mbench-session/1", "parts": [{}]}}"#, parts.join(", ")));
        for (i, pack) in packs.iter().enumerate() {
            let rec = scoring_rec(pack, ms, quick).with_fingerprint(Some("series-x-1440p-balanced"), Some("abc123def456"), Some("30-70"));
            put_scoring_run(root, &format!("{base}-p{}", i + 1), rec);
        }
    }

    #[test]
    fn chained_session_groups_base_and_parts_into_one_entry() {
        let t = session_tree(true);
        let entries = list_entries(t.path());
        assert_eq!(entries.len(), 1, "one launch, one entry: {entries:?}");
        let e = &entries[0];
        assert!(e.chained);
        assert_eq!(e.dir, t.path().join("2026-12-12/director-1797090671112"), "dir is the base session folder");
        assert_eq!(e.data_dir(), t.path().join("2026-12-12/director-1797090671112-p1"), "results load from the first valid part");
        assert_eq!(e.test_label, SHORT_STANDARD, "the 0.1.0 Standard was shortened");
        assert!(e.quick && !e.personal);
        let rows = list(t.path());
        assert!(rows.iter().any(|r| r.pack_id == "v02" && r.pack == SHORT_STANDARD), "single-run label matches the session length: {rows:?}");
        assert_eq!(e.when, local_time(1_797_090_671_112, Some(0)).unwrap());
        let ids: Vec<&str> = e.parts.iter().map(|p| p.pack_id.as_str()).collect();
        assert_eq!(ids, ["v02", "v02-drive", "v02-combat"], "parts keep session order");
        for (i, p) in e.parts.iter().enumerate() {
            assert_eq!(p.dir, t.path().join(format!("2026-12-12/director-1797090671112-p{}", i + 1)));
            assert_eq!(p.test_label, ["Flights", "Driving", "Explosions (older pack)"][i]);
            assert!(p.score.is_some(), "part {i} scored: {:?}", p);
            assert!(p.valid);
            assert_eq!(p.status, HistoryStatus::Valid);
            assert_eq!(p.fps_basis, FpsBasis::Meter);
            assert!(!p.partial);
        }
        assert_eq!((e.score, e.rendered_fps, e.overall_fps, e.low1_fps, e.p99_ms), (None, None, None, None, None), "no invented session aggregate");
        // 0.1.5: one benchmark, one score: the texts carry the Results page's combined numbers
        // (`combine_reports`); the fixture parts record no 1% low, so that stays "-".
        assert_eq!((e.score_text.as_str(), e.fps_text.as_str(), e.low1_text.as_str()), ("80.2", "48.1", "-"));
        assert_eq!(e.status, HistoryStatus::Valid);
        assert!(e.status_text.contains("3 parts"), "{}", e.status_text);
        // Display strings never carry paths.
        let mut texts = vec![e.test_label.clone(), e.status_text.clone(), e.score_text.clone(), e.fps_text.clone(), e.low1_text.clone(), e.settings_label.clone(), e.line()];
        for p in &e.parts {
            texts.extend([p.test_label.clone(), p.status_text.clone(), p.settings_label.clone()]);
        }
        for s in texts {
            assert!(!s.contains('\\') && !s.contains(":/") && !s.contains("director-"), "{s}");
        }
        // The current launch lookup finds the entry and the part by pack id.
        assert_eq!(find_current_entry(&entries, 1_797_090_670_000, 1_797_090_700_000, Pack::V02Drive).map(|x| x.dir.clone()), Some(e.dir.clone()));
        assert_eq!(find_current_part(&entries, 1_797_090_670_000, 1_797_090_700_000, Pack::V02Combat).map(|p| p.dir.clone()), Some(t.path().join("2026-12-12/director-1797090671112-p3")));
    }

    /// A and H: a session is named and identified by its exact part list. The 0.1.1
    /// Standard (full flights, drive, `v02-explosions`) is "Standard benchmark"; a full-length
    /// list that is no launcher choice names its parts; Night and City skyline lists get
    /// their names. No two of these entries share a baseline.
    #[test]
    fn sessions_are_named_and_identified_by_their_exact_part_list() {
        let t = tk::temp();
        let cases: [(u64, &[&str], bool, &str); 6] = [
            (1_797_090_671_000, &["v02", "v02-drive", "v02-combat"], true, SHORT_STANDARD),
            (1_797_090_672_000, &["v02", "v02-drive", "v02-explosions"], false, "Standard benchmark"),
            (1_797_090_673_000, &["v02", "v02-drive"], false, "Standard benchmark"),
            (1_797_090_674_000, &["v02", "v02-drive", "v02-combat"], false, "Flights + Driving + Explosions (older pack)"),
            (1_797_090_675_000, &["v02-night-flight", "v02-night-highway-drive"], false, "Night flights + Night highway drive"),
            (1_797_090_676_000, &["v02-sky-day-core", "v02-sky-night-core"], false, "City skyline"),
        ];
        for (ms, packs, quick, _) in cases {
            put_session(t.path(), ms, packs, quick);
        }
        let entries = list_entries(t.path());
        assert_eq!(entries.len(), cases.len());
        for (ms, packs, quick, label) in cases {
            let e = entries.iter().find(|e| e.dir.ends_with(format!("director-{ms}"))).expect("entry");
            assert_eq!((e.test_label.as_str(), e.pack_id.clone(), e.quick), (label, packs.join("+"), quick), "{packs:?}");
        }
        for (i, a) in entries.iter().enumerate() {
            for (j, b) in entries.iter().enumerate() {
                assert_eq!(a.same_baseline(b), i == j, "{} vs {}", a.pack_id, b.pack_id);
            }
        }
    }

    /// A: the flights part of a 0.1.0 Standard (`--quick`) and of a 0.1.1 Standard never share
    /// a comparability key: the old key carries the `|quick` token, the new one does not, and
    /// otherwise they are the same key. The 0.1.1 Standard and Extended flights part are one
    /// measurement and share it.
    #[test]
    fn standard_flights_key_differs_from_the_shortened_0_1_0_standard() {
        let t = tk::temp();
        put_session(t.path(), 1_797_090_671_000, &["v02", "v02-drive", "v02-combat"], true);
        put_session(t.path(), 1_797_090_672_000, &["v02", "v02-drive", "v02-explosions"], false);
        put_scoring_run(t.path(), "2026-12-12/director-1797090673000", scoring_rec("v02", 1_797_090_673_000, false).with_fingerprint(Some("series-x-1440p-balanced"), Some("abc123def456"), Some("30-70")));
        let entries = list_entries(t.path());
        let key = |ms: u64| -> String {
            let e = entries.iter().find(|e| e.dir.ends_with(format!("director-{ms}"))).expect("entry");
            let p = e.parts.iter().find(|p| p.pack_id == "v02").expect("flights part");
            p.comparability.clone().expect("a comparability key")
        };
        let (old, new, extended) = (key(1_797_090_671_000), key(1_797_090_672_000), key(1_797_090_673_000));
        eprintln!("0.1.0 Standard flights key: {old}\n0.1.1 Standard flights key: {new}");
        assert_ne!(old, new);
        assert!(old.split('|').any(|t| t == "quick") && !new.split('|').any(|t| t == "quick"), "{old} / {new}");
        assert_eq!(old.replacen("|quick", "", 1), new, "the only difference is the quick token");
        assert_eq!(new, extended, "Standard and Extended flights are one measurement");
    }

    #[test]
    fn a_plain_single_run_is_unchanged_as_an_entry() {
        let t = tk::temp();
        let ms = 1_797_090_671_112u64;
        put_scoring_run(t.path(), "2026-12-12/director-1797090671112", scoring_rec("v02", ms, false));
        let entries = list_entries(t.path());
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(!e.chained && e.parts.len() == 1);
        assert_eq!(e.pack_id, "v02");
        assert_eq!(e.test_label, "Extended benchmark");
        assert_eq!(e.parts[0].test_label, "Flights");
        assert_eq!(e.dir, t.path().join("2026-12-12/director-1797090671112"));
        assert_eq!(e.data_dir(), e.dir);
        assert!(e.score.is_some() && e.overall_fps.is_some());
        assert_eq!(e.score_text, format!("{:.1}", e.score.unwrap()));
        assert_eq!(e.fps_text, format!("{:.1}", e.overall_fps.unwrap()));
        assert_eq!(e.fps_basis, Some(FpsBasis::Meter));
        assert_eq!(e.status, HistoryStatus::Valid);
        assert_eq!(e.parts[0].score, e.score);
        assert!(e.parts[0].overall_fps.is_some());
    }

    #[test]
    fn orphan_parts_and_bad_sessions_show_as_single_entries() {
        let t = tk::temp();
        // Orphan part: no base folder at all.
        tk::put(t.path(), "2026-12-15/director-9000-p1/pack-run.json", rec("v01", 9_000));
        // Base with an invalid session.json (bad schema): its part stays a single entry too.
        tk::put(t.path(), "2026-12-15/director-8000/session.json", r#"{"schema":"other/1","parts":[]}"#);
        tk::put(t.path(), "2026-12-15/director-8000-p1/pack-run.json", rec("v01", 8_000));
        // Base with a session.json naming a part of another launch: refused, never grouped.
        tk::put(t.path(), "2026-12-15/director-7000/session.json", r#"{"schema":"mbench-session/1","parts":[{"folder":"director-6000-p1","pack_id":"v01"}]}"#);
        tk::put(t.path(), "2026-12-15/director-7000-p1/pack-run.json", rec("v01", 7_000));
        // Empty / traversal folder names are rejected too.
        tk::put(t.path(), "2026-12-15/director-5000/session.json", r#"{"schema":"mbench-session/1","parts":[{"folder":"../x","pack_id":"v01"}]}"#);
        tk::put(t.path(), "2026-12-15/director-5000-p1/pack-run.json", rec("v01", 5_000));
        let entries = list_entries(t.path());
        let ids: Vec<(String, u64)> = entries.iter().map(|e| (e.pack_id.clone(), e.launch_ms)).collect();
        assert_eq!(ids, vec![("v01".into(), 9_000), ("v01".into(), 8_000), ("v01".into(), 7_000), ("v01".into(), 5_000)]);
        assert!(entries.iter().all(|e| !e.chained && e.parts.len() == 1));
    }

    #[test]
    fn same_baseline_matches_pack_quick_and_personal() {
        let t = tk::temp();
        tk::put(t.path(), "2026-12-15/director-3000/pack-run.json", rec("v01", 3_000));
        tk::put(t.path(), "2026-12-15/director-2000/pack-run.json", rec("v01", 2_000));
        tk::put(t.path(), "2026-12-15/director-1000/pack-run.json", PackRunRecord::new("v01", &"a".repeat(64), 1_000, Some(0)).with_quick(true).to_json());
        let entries = list_entries(t.path());
        assert_eq!(entries.len(), 3);
        assert!(entries[0].same_baseline(&entries[1]));
        assert!(!entries[0].same_baseline(&entries[2]), "quick differs");
        assert_eq!(crate::compare::previous_comparable_entries(&entries, 0), Some(1));
        assert_eq!(crate::compare::previous_comparable_entries(&entries, 1), None);
        let mut personal = entries[0].clone();
        personal.personal = true;
        assert!(!personal.same_baseline(&entries[1]));
        assert_eq!(crate::compare::previous_comparable_entries(&entries, 2), None);
    }

    /// g5: a valid pretty-printed record over the old 4 KiB cap is still listed,
    /// and a finished run folder whose pack-run.json is missing (display.json is
    /// there) is counted as skipped; in-progress/empty folders are not.
    #[test]
    fn large_record_is_listed_and_unreadable_run_folder_is_counted() {
        use mbench_score::metrics::MotionMeta;
        use mbench_score::record::SceneMeta;
        let t = tk::temp();
        let motion = MotionMeta { yaw_span_deg: 120.0, angular_rate_mean_deg_s: 10.0, angular_rate_max_deg_s: 30.0, translation_mean_mps: 2.0, translation_max_mps: 5.0, fov_min_deg: 70.0, fov_max_deg: 100.0, path_s: 30.0, window_s: 30 };
        let scenes: Vec<SceneMeta> = (0..40u32).map(|i| SceneMeta { scene: i, time_min: Some(720), population: None, pair: None, motion: Some(motion.clone()) }).collect();
        let big = PackRunRecord::new("v02", &"a".repeat(64), 5_000, Some(0)).with_scene_meta(scenes);
        let json = big.to_json();
        assert!(json.len() > 4096 && json.len() < 64 * 1024, "fixture size {}", json.len());
        tk::put(t.path(), "2026-12-15/director-5000/pack-run.json", json.as_bytes());
        // A finished run folder with result files but no pack-run.json is skipped and counted.
        tk::put(t.path(), "2026-12-15/director-4000/display.json", "{}");
        // In-progress folders (empty, only notes, or logs/vh so far) are not counted.
        tk::mkdir(t.path(), "2026-12-15/director-3000");
        tk::put(t.path(), "2026-12-15/director-2000/notes.txt", "x");
        tk::put(t.path(), "2026-12-15/director-1000/logs/play.log", "running");
        let (entries, skipped) = list_entries_report(t.path());
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].launch_ms, 5_000);
        assert_eq!(skipped, 1);
        assert!(list(t.path()).iter().any(|r| r.launch_ms == 5_000), "the large record is listed");
        // An oversized record (> 64 KiB) is skipped and counted too.
        tk::sparse(t.path(), "2026-12-15/director-6000/pack-run.json", 128 * 1024);
        let (_, skipped) = list_entries_report(t.path());
        assert_eq!(skipped, 2);
        // A session base folder with session.json is a launch container, not a skipped run.
        tk::put(t.path(), "2026-12-15/director-7000/session.json", "{}");
        let (_, skipped) = list_entries_report(t.path());
        assert_eq!(skipped, 2);
    }

    /// P3: an in-progress run folder (no pack-run.json yet) is not reported as skipped.
    #[test]
    fn in_progress_run_folder_is_not_counted_as_skipped() {
        let t = tk::temp();
        tk::mkdir(t.path(), "2026-12-15/director-9000");
        tk::put(t.path(), "2026-12-15/director-9000/input-script.txt", "x");
        tk::put(t.path(), "2026-12-15/director-9000/logs/play.log", "running");
        tk::put(t.path(), "2026-12-15/director-9000/vh/ViceHook.log", "x");
        let (entries, skipped) = list_entries_report(t.path());
        assert!(entries.is_empty());
        assert_eq!(skipped, 0);
        // When the run ends with a damaged record, the folder is counted.
        tk::put(t.path(), "2026-12-15/director-9000/pack-run.json", "{broken");
        assert_eq!(list_entries_report(t.path()).1, 1);
    }

    /// g6: an early end is classified before score absence; the missing score is a note.
    #[test]
    fn crash_or_stop_without_score_is_ended_early_with_a_no_score_note() {
        let crash = mbench_detect::crash::classify(&mbench_detect::crash::Evidence { tdr_events: 1, ..Default::default() });
        let mut rep = report::Report::empty();
        rep.crash = crash;
        let (st, txt) = classify_report(&rep, false);
        assert_eq!(st, HistoryStatus::EndedEarly);
        assert!(txt.starts_with("Ended early:") && txt.contains("(no score)"), "{txt}");
        let mut stopped = report::Report::empty();
        stopped.no_score = Some("no usable score".into());
        let (st, txt) = classify_report(&stopped, true);
        assert_eq!(st, HistoryStatus::EndedEarly);
        assert!(txt.contains("(no score)"), "{txt}");
        // Without an early end, a missing score is still Invalid.
        let (st, txt) = classify_report(&stopped, false);
        assert_eq!(st, HistoryStatus::Invalid);
        assert!(txt.starts_with("No score:"), "{txt}");
    }

    #[test]
    fn entries_keep_link_refusal_warmup_skip_and_caps() {
        let t = tk::temp();
        let outside = tk::temp();
        tk::put(outside.path(), "director-9000/pack-run.json", rec("v01", 9_000));
        tk::put(t.path(), "2026-12-11/director-1/pack-run.json", rec("v01", 1));
        tk::junction(&t.path().join("2026-12-13"), outside.path());
        tk::mkdir(t.path(), "2026-12-12");
        tk::junction(&t.path().join("2026-12-12").join("director-8000"), &outside.path().join("director-9000"));
        // Warm-up run folder is skipped.
        tk::put(t.path(), "2026-12-11/director-2000/pack-run.json", rec("v01", 2_000));
        crate::warmup::write(&t.path().join("2026-12-11/director-2000"), crate::warmup::Mark::WarmupRun);
        let entries = list_entries(t.path());
        assert_eq!(entries.iter().map(|e| e.launch_ms).collect::<Vec<_>>(), vec![1]);
        let link = tk::temp();
        tk::junction(&link.path().join("root"), t.path());
        assert!(list_entries(&link.path().join("root")).is_empty());
        // Cap: 60 single entries -> newest 50.
        let cap = tk::temp();
        for i in 0..60u64 {
            tk::put(cap.path(), &format!("2026-12-13/director-{}/pack-run.json", 1000 + i), rec("v01", 1000 + i));
        }
        let es = list_entries(cap.path());
        assert_eq!(es.len(), MAX_ENTRIES);
        assert_eq!(es[0].launch_ms, 1059);
        assert_eq!(es[49].launch_ms, 1010);
    }
}
