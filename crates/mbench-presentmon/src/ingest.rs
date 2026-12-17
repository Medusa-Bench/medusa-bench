// SPDX-License-Identifier: GPL-3.0-or-later
//! §5 CSV ingest (+ R1-1, SEC5-10): a PresentMon 2.6.1 CSV in, a typed
//! [`PmCapture`] (shareable [`PmSummary`] + private [`PmSeries`]) out.
//!
//! - The file is opened through `mbench_detect::fsread::open_stream` after the
//!   S1 path validator (plain regular file, never a reparse point), size cap
//!   256 MiB from the metadata before a byte is read (`PM_CSV_TOO_LARGE`).
//! - Rows are split and typed by [`crate::csv`]; a bad field makes its row
//!   `unparsed`. Row selection (§5.3): the target PID (capture, or `--pid`) or
//!   the single PID present (several → `PM_CSV_MULTI_PID`); within it the
//!   dominant swap chain (most rows; a tie goes to the chain seen first).
//! - Validity: `unparsed > 100` or `> 0.1 %` of the data rows →
//!   `PM_CSV_TOO_MANY_BAD_ROWS`; a time step back within any swap chain →
//!   `PM_TIME_NONMONOTONIC` (`checked_sub`, never a wrap); `duration_ms <
//!   10000` or `n_application < 300` → `PM_CAPTURE_TOO_SHORT`.
//! - The whole ingest runs under `catch_unwind` → `PM_PARSE_PANIC`.
//! - `PmSummary::check_invariants` runs before anything is returned.
//!
//! The executable name, PID and swap-chain address stay inside this module;
//! nothing from the file is printed or reaches the summary.
//!
//! Output (SEC5-4 file layout, SEC5-1b): `summary.json` (the shareable
//! [`PmSummary`] only, privacy self-tested before it is staged) and
//! `capture.json` (private: `{summary, private}`), staged in a protected
//! folder inside a pm out dir that passed the R4-1 out-dir rule, then
//! promoted together; any failure leaves nothing in the out dir.

use crate::acl::{self, OutDirKind};
use crate::cmd::StageErr;
use crate::csv::{self, CsvErr, Field, Header};
use mbench_core::pm::{ChainSpan, FrameKind, PmCapture, PmCode, PmFrame, PmPrivate, PmProvenance, PmSeries, PmSummary, PmTimeUnit, PmValidity, MIN_APPLICATION, MIN_DURATION_MS, PMCAPTURE_SCHEMA, PM_VERSION};
use mbench_core::{Needles, SafeHex, SafeSchema, SafeToken, SafeVersion};
use mbench_detect::fsread::{self, ReadErr};
use mbench_detect::guard;
use mbench_detect::out::{self, OutErr, Staging};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The shareable summary file (SEC5-4).
pub const SUMMARY_NAME: &str = "summary.json";
/// The private capture file: `{summary, private: {series}}` (SEC5-4).
pub const CAPTURE_JSON_NAME: &str = "capture.json";

/// R1-1: accepted `--qpc-freq` range.
pub const QPC_FREQ_MAX: u64 = 10_000_000_000;
/// §5.2 totals rule: absolute bound on unparsed rows.
pub const MAX_UNPARSED: u64 = 100;

/// The QPC frequency used for a `TimeInQPC` file (R1-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QpcFreq {
    pub hz: u64,
    /// Taken from this machine for a file captured elsewhere
    /// (`PM_QPC_FREQ_ASSUMED`).
    pub assumed: bool,
}

/// What to ingest and how.
#[derive(Debug, Clone)]
pub struct Req {
    pub provenance: PmProvenance,
    /// `Some(PM261_HEADER_MBENCH)` for `pm capture` / `pm self-test` files.
    pub pinned_header: Option<&'static str>,
    /// Target PID (capture) or `--pid`; `None` = the single PID present.
    pub pid: Option<u32>,
    pub qpc: QpcFreq,
    /// R6-2: copied into the summary; `pm capture --launch-id` only, else `None`.
    pub launch_id: Option<SafeToken>,
}

/// Why the ingest refused (no summary is produced).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestErr {
    /// The S1 path validator refused the input path.
    PathRejected,
    NotFound,
    /// Not a plain regular file (directory, reparse point, offline entry).
    NotRegular,
    /// `qpc_freq_hz` outside `1..=10^10`.
    QpcFreq,
    Csv(CsvErr),
    /// Several PIDs and no `--pid`.
    MultiPid,
    /// A panic inside the parser was contained.
    ParsePanic,
    /// The built summary failed `check_invariants` (internal error).
    Inconsistent,
}

impl IngestErr {
    pub fn code(&self) -> &'static str {
        match self {
            IngestErr::PathRejected => "PM_CSV_PATH_REJECTED",
            IngestErr::NotFound => "PM_CSV_NOT_FOUND",
            IngestErr::NotRegular => "PM_CSV_NOT_REGULAR",
            IngestErr::QpcFreq => "PM_QPC_FREQ_INVALID",
            IngestErr::Csv(e) => e.code(),
            IngestErr::MultiPid => "PM_CSV_MULTI_PID",
            IngestErr::ParsePanic => "PM_PARSE_PANIC",
            IngestErr::Inconsistent => "PM_SUMMARY_INCONSISTENT",
        }
    }

    /// 2 = refused input, 3 = refused file kind, 5 = the CSV is not accepted.
    pub fn exit(&self) -> u8 {
        match self {
            IngestErr::PathRejected | IngestErr::NotFound | IngestErr::QpcFreq => 2,
            IngestErr::NotRegular => 3,
            _ => 5,
        }
    }

    /// Plain English, no path and nothing from the file.
    pub fn message(&self) -> String {
        match self {
            IngestErr::PathRejected => "the CSV path must be an absolute path on a fixed drive (no UNC or device path)".into(),
            IngestErr::NotFound => "the CSV file does not exist".into(),
            IngestErr::NotRegular => "the CSV path is not a plain file (a folder, link, junction or cloud placeholder)".into(),
            IngestErr::QpcFreq => format!("--qpc-freq must be between 1 and {QPC_FREQ_MAX}"),
            IngestErr::Csv(e) => e.message(),
            IngestErr::MultiPid => "the CSV holds frames of several processes; pick one with --pid".into(),
            IngestErr::ParsePanic => "internal error while parsing the CSV; nothing was produced".into(),
            IngestErr::Inconsistent => "internal error: the computed summary is not self-consistent; nothing was produced".into(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// S5-21 test hook: panic inside the row parser.
    static PANIC_IN_ROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Time value of the single time column.
#[derive(Debug, Clone, Copy)]
enum TimeVal {
    Qpc(u64),
    Num(f64),
}

/// One parsed row (private).
#[derive(Debug, Clone, Copy)]
struct Row {
    pid: u32,
    chain: u64,
    kind: FrameKind,
    time: TimeVal,
    between_presents: Option<f64>,
    between_display_change: Option<f64>,
    until_displayed: Option<f64>,
    between_app_start: Option<f64>,
    gpu_busy: Option<f64>,
    present_mode: Option<mbench_core::pm::PresentModeKind>,
}

/// Column positions the ingest reads.
struct Cols {
    n: usize,
    pid: usize,
    chain: usize,
    frame_type: Option<usize>,
    time: usize,
    unit: PmTimeUnit,
    between_presents: usize,
    between_display_change: usize,
    until_displayed: usize,
    between_app_start: usize,
    /// Optional: `MsGPUBusy` (S5).
    gpu_busy: Option<usize>,
    present_mode: Option<usize>,
}

impl Cols {
    fn of(h: &Header) -> Cols {
        // parse_header guarantees every required column and exactly one time column.
        let at = |n: &str| h.index(n).unwrap_or(usize::MAX);
        let (time, unit) = match (h.index("TimeInQPC"), h.index("TimeInMs"), h.index("TimeInSeconds")) {
            (Some(i), _, _) => (i, PmTimeUnit::Qpc),
            (_, Some(i), _) => (i, PmTimeUnit::Ms),
            (_, _, Some(i)) => (i, PmTimeUnit::Seconds),
            _ => (usize::MAX, PmTimeUnit::Qpc),
        };
        Cols {
            n: h.cols.len(),
            pid: at("ProcessID"),
            chain: at("SwapChainAddress"),
            frame_type: h.index("FrameType"),
            time,
            unit,
            between_presents: at("MsBetweenPresents"),
            between_display_change: at("MsBetweenDisplayChange"),
            until_displayed: at("MsUntilDisplayed"),
            between_app_start: at("MsBetweenAppStart"),
            gpu_busy: h.index("MsGPUBusy"),
            present_mode: h.index("PresentMode"),
        }
    }
}

/// `x >= min`, written so that a NaN on either side is `false` (SEC5-4
/// fail-closed comparisons).
fn at_least(x: f64, min: f64) -> bool {
    matches!(x.partial_cmp(&min), Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal))
}

fn num(f: Field) -> Option<f64> {
    match f {
        Field::Num(v) => Some(v),
        _ => None,
    }
}

/// One data line → a row, or `None` (unparsed). `bad_token` is set when the
/// only problem was an unrecognised `FrameType`.
fn parse_row(h: &Header, c: &Cols, line: &str, bad_token: &mut bool) -> Option<Row> {
    #[cfg(test)]
    if PANIC_IN_ROW.with(|p| p.get()) {
        panic!("S5-21 test hook");
    }
    let mut fields: Vec<&str> = Vec::new();
    for (i, f) in line.split(',').enumerate() {
        if i >= c.n {
            return None;
        }
        fields.push(f);
    }
    if fields.len() != c.n {
        return None;
    }
    let mut typed: Vec<Field> = Vec::new();
    for (i, (col, s)) in h.cols.iter().zip(fields.iter()).enumerate() {
        match csv::check_field(col, s) {
            Some(f) => typed.push(f),
            None => {
                *bad_token = Some(i) == c.frame_type;
                return None;
            }
        }
    }
    let pid = match typed[c.pid] {
        Field::UInt(v) => u32::try_from(v).ok()?,
        _ => return None,
    };
    let chain = match typed[c.chain] {
        Field::Hex(v) => v,
        _ => return None,
    };
    let kind = match c.frame_type {
        Some(i) => FrameKind::from_token(fields[i])?,
        None => FrameKind::Application,
    };
    let time = match (c.unit, typed[c.time]) {
        (PmTimeUnit::Qpc, Field::UInt(v)) => TimeVal::Qpc(v),
        (PmTimeUnit::Ms | PmTimeUnit::Seconds, Field::Num(v)) => TimeVal::Num(v),
        _ => return None,
    };
    let app_start = num(typed[c.between_app_start]);
    Some(Row {
        pid,
        chain,
        kind,
        time,
        between_presents: num(typed[c.between_presents]),
        between_display_change: num(typed[c.between_display_change]),
        until_displayed: num(typed[c.until_displayed]),
        // §0.4: generated rows carry 0 (not NA) in CPU metrics: absent.
        between_app_start: if kind == FrameKind::Application { app_start } else { None },
        gpu_busy: if kind == FrameKind::Application { c.gpu_busy.and_then(|i| num(typed[i])) } else { None },
        present_mode: c.present_mode.and_then(|i| mbench_core::pm::PresentModeKind::from_token(fields[i])),
    })
}

/// Everything collected while streaming.
struct Acc {
    header: Option<(Header, Cols)>,
    rows: Vec<Row>,
    n_rows: u64,
    n_unparsed: u64,
    bad_token: bool,
}

/// §5 ingest of an open stream (the path checks are the caller's).
pub fn ingest_reader<R: Read>(r: R, req: &Req) -> Result<PmCapture, IngestErr> {
    if req.qpc.hz == 0 || req.qpc.hz > QPC_FREQ_MAX {
        return Err(IngestErr::QpcFreq);
    }
    let run = std::panic::AssertUnwindSafe(|| ingest_inner(r, req));
    std::panic::catch_unwind(run).unwrap_or(Err(IngestErr::ParsePanic))
}

fn ingest_inner<R: Read>(r: R, req: &Req) -> Result<PmCapture, IngestErr> {
    let mut acc = Acc { header: None, rows: Vec::new(), n_rows: 0, n_unparsed: 0, bad_token: false };
    let done = csv::stream_lines(r, csv::MAX_FILE_BYTES, &mut |i, line| {
        if i == 0 {
            let h = csv::parse_header(line, req.pinned_header)?;
            let c = Cols::of(&h);
            acc.header = Some((h, c));
            return Ok(());
        }
        acc.n_rows += 1;
        if acc.n_rows > csv::MAX_DATA_ROWS {
            return Err(CsvErr::TooManyRows);
        }
        let Some((h, c)) = acc.header.as_ref() else { return Err(CsvErr::Empty) };
        let mut bad = false;
        match parse_row(h, c, line, &mut bad) {
            Some(row) => acc.rows.push(row),
            None => {
                acc.n_unparsed += 1;
                acc.bad_token |= bad;
            }
        }
        Ok(())
    })
    .map_err(IngestErr::Csv)?;
    let Some((_, cols)) = acc.header else { return Err(IngestErr::Csv(CsvErr::Empty)) };
    build(req, &cols, acc.rows, acc.n_rows, acc.n_unparsed, acc.bad_token, &done.sha256)
}

fn build(req: &Req, cols: &Cols, rows: Vec<Row>, n_rows: u64, n_unparsed: u64, bad_token: bool, sha: &str) -> Result<PmCapture, IngestErr> {
    // Row selection: target PID, or the single PID present.
    let pid = match req.pid {
        Some(p) => Some(p),
        None => {
            let mut pids = rows.iter().map(|r| r.pid);
            let first = pids.next();
            if let Some(f) = first {
                if rows.iter().any(|r| r.pid != f) {
                    return Err(IngestErr::MultiPid);
                }
            }
            first
        }
    };
    // Dominant swap chain of that PID: most rows, ties to the first seen.
    let mut counts: HashMap<u64, (u64, usize)> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        if Some(r.pid) == pid {
            counts.entry(r.chain).or_insert((0, i)).0 += 1;
        }
    }
    let chain = counts.iter().max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1))).map(|(k, _)| *k);
    // Monotonic present-start time within every swap chain.
    let mut nonmonotonic = false;
    let mut last: HashMap<(u32, u64), TimeVal> = HashMap::new();
    for r in &rows {
        if let Some(prev) = last.insert((r.pid, r.chain), r.time) {
            let back = match (prev, r.time) {
                (TimeVal::Qpc(a), TimeVal::Qpc(b)) => b.checked_sub(a).is_none(),
                (TimeVal::Num(a), TimeVal::Num(b)) => !at_least(b, a),
                _ => true,
            };
            nonmonotonic |= back;
        }
    }
    let mut n_other_pid = 0u64;
    let mut n_other_swapchain = 0u64;
    let mut kept: Vec<Row> = Vec::new();
    let mut rows_of_pid: Vec<Row> = Vec::new();
    for r in rows {
        if Some(r.pid) != pid {
            n_other_pid += 1;
        } else if Some(r.chain) != chain {
            n_other_swapchain += 1;
            rows_of_pid.push(r);
        } else {
            rows_of_pid.push(r);
            kept.push(r);
        }
    }
    // R1-1 row times relative to the first kept row.
    let mut frames: Vec<PmFrame> = Vec::new();
    let first_time = kept.first().map(|r| r.time);
    // Diagnostics: every swap chain of the selected pid, times relative to the first kept row.
    let rel = |t: TimeVal| -> f64 {
        match (first_time, t) {
            (Some(TimeVal::Qpc(q0)), TimeVal::Qpc(q)) => (q as f64 - q0 as f64) * 1000.0 / req.qpc.hz as f64,
            (Some(TimeVal::Num(v0)), TimeVal::Num(v)) => (v - v0) * if cols.unit == PmTimeUnit::Seconds { 1000.0 } else { 1.0 },
            _ => 0.0,
        }
    };
    let mut spans: Vec<(u64, ChainSpan)> = Vec::new();
    for r in rows_of_pid.iter() {
        let t = rel(r.time);
        let i = match spans.iter().position(|(c, _)| *c == r.chain) {
            Some(i) => i,
            None => {
                spans.push((r.chain, ChainSpan { kept: Some(r.chain) == chain, rows: 0, app_rows: 0, first_ms: t, last_ms: t }));
                spans.len() - 1
            }
        };
        let s = &mut spans[i].1;
        s.rows += 1;
        s.app_rows += u64::from(r.kind == FrameKind::Application);
        s.first_ms = s.first_ms.min(t);
        s.last_ms = s.last_ms.max(t);
    }
    let chains: Vec<ChainSpan> = spans.into_iter().map(|(_, s)| s).collect();
    for r in &kept {
        let t = match (first_time, r.time) {
            (Some(TimeVal::Qpc(q0)), TimeVal::Qpc(q)) => match q.checked_sub(q0) {
                Some(d) => d as f64 * 1000.0 / req.qpc.hz as f64,
                None => {
                    nonmonotonic = true;
                    0.0
                }
            },
            (Some(TimeVal::Num(v0)), TimeVal::Num(v)) => {
                let d = v - v0;
                let d = if cols.unit == PmTimeUnit::Seconds { d * 1000.0 } else { d };
                if !at_least(d, 0.0) {
                    nonmonotonic = true;
                    0.0
                } else {
                    d
                }
            }
            _ => 0.0,
        };
        frames.push(PmFrame {
            kind: r.kind,
            t_ms: t,
            between_presents_ms: r.between_presents,
            displayed: r.between_display_change.is_some(),
            between_display_change_ms: r.between_display_change,
            until_displayed_ms: r.until_displayed,
            between_app_start_ms: r.between_app_start,
            gpu_busy_ms: r.gpu_busy,
            present_mode: r.present_mode,
        });
    }
    let count = |k: FrameKind| frames.iter().filter(|f| f.kind == k).count() as u64;
    let n_application = count(FrameKind::Application);
    let n_displayed = frames.iter().filter(|f| f.displayed).count() as u64;
    let n_dropped = frames.iter().filter(|f| !f.displayed && f.until_displayed_ms.is_none()).count() as u64;
    let duration_ms = frames.last().map(|f| f.t_ms).unwrap_or(0.0);
    let first = frames.first();
    let n_app_intervals = n_application - u64::from(first.is_some_and(|f| f.kind == FrameKind::Application));
    let n_disp_intervals = n_displayed - u64::from(first.is_some_and(|f| f.displayed));
    let rate = |n: u64| (duration_ms > 0.0).then(|| 1000.0 * n as f64 / duration_ms);

    let mut invalid: Vec<PmCode> = Vec::new();
    if n_unparsed > MAX_UNPARSED || n_unparsed.saturating_mul(1000) > n_rows {
        invalid.push(PmCode::PmCsvTooManyBadRows);
    }
    if nonmonotonic {
        invalid.push(PmCode::PmTimeNonmonotonic);
    }
    if !at_least(duration_ms, MIN_DURATION_MS) || n_application < MIN_APPLICATION {
        invalid.push(PmCode::PmCaptureTooShort);
    }
    let mut flags: BTreeSet<PmCode> = BTreeSet::new();
    if cols.frame_type.is_none() {
        flags.insert(PmCode::PmNoFrametype);
    }
    if bad_token {
        flags.insert(PmCode::PmFrametypeUnrecognised);
    }
    if req.qpc.assumed && cols.unit == PmTimeUnit::Qpc {
        flags.insert(PmCode::PmQpcFreqAssumed);
    }

    let summary = PmSummary {
        schema: SafeSchema::new(PMCAPTURE_SCHEMA).ok_or(IngestErr::Inconsistent)?,
        pm_version: SafeVersion::new(PM_VERSION).ok_or(IngestErr::Inconsistent)?,
        provenance: req.provenance.clone(),
        time_unit: cols.unit,
        frame_type_tracked: cols.frame_type.is_some(),
        duration_ms,
        n_rows,
        n_unparsed,
        n_other_pid,
        n_other_swapchain,
        n_application,
        n_intel_xefg: count(FrameKind::IntelXefg),
        n_amd_afmf: count(FrameKind::AmdAfmf),
        n_amd_fsr_fg: count(FrameKind::AmdFsrFg),
        n_unknown: count(FrameKind::Unknown),
        n_displayed,
        n_dropped,
        n_app_intervals,
        n_disp_intervals,
        app_fps: rate(n_app_intervals),
        displayed_fps: rate(n_disp_intervals),
        csv_sha256: SafeHex::new(sha).ok_or(IngestErr::Inconsistent)?,
        launch_id: req.launch_id.clone(),
        validity: if invalid.is_empty() { PmValidity::Valid } else { PmValidity::Invalid { codes: invalid } },
        flags: flags.into_iter().collect(),
    };
    summary.check_invariants().map_err(|_| IngestErr::Inconsistent)?;
    let rendered_ms = frames.iter().filter_map(|f| f.between_app_start_ms).collect();
    let displayed_ms = frames.iter().filter_map(|f| f.between_display_change_ms).collect();
    // V1-8 MO-2 (SECMO-13): the absolute QPC origin, QPC files only.
    let qpc0_ms = match first_time {
        Some(TimeVal::Qpc(q0)) if cols.unit == PmTimeUnit::Qpc => Some(q0 as f64 * 1000.0 / req.qpc.hz as f64),
        _ => None,
    };
    Ok(PmCapture { summary, private: PmPrivate { series: PmSeries { frames, rendered_ms, displayed_ms, qpc0_ms, chains } } })
}

/// §5.2: S1 path validator, plain-file check (no reparse point), size cap
/// from the metadata before reading, then [`ingest_reader`].
pub fn ingest_file(path: &Path, req: &Req) -> Result<PmCapture, IngestErr> {
    let s = path.to_str().ok_or(IngestErr::PathRejected)?;
    mbench_detect::paths::validate_fixed_path(s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| IngestErr::PathRejected)?;
    let (f, len) = fsread::open_stream(path).map_err(|e| match e {
        ReadErr::Missing => IngestErr::NotFound,
        ReadErr::NotRegular => IngestErr::NotRegular,
        ReadErr::TooLarge => IngestErr::Csv(CsvErr::TooLarge),
        ReadErr::Io => IngestErr::Csv(CsvErr::Io),
    })?;
    if len > csv::MAX_FILE_BYTES {
        return Err(IngestErr::Csv(CsvErr::TooLarge));
    }
    ingest_reader(f.take(csv::MAX_FILE_BYTES + 1), req)
}

/// R1-1: this machine's `QueryPerformanceFrequency`, `None` if it fails or
/// is outside `1..=10^10`.
pub fn qpc_frequency() -> Option<u64> {
    let mut f = 0i64;
    // SAFETY: plain call with a valid out pointer.
    unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&mut f) }.ok()?;
    u64::try_from(f).ok().filter(|v| (1..=QPC_FREQ_MAX).contains(v))
}

/// The two output files, serialized.
#[derive(Debug, Clone)]
pub struct OutFiles {
    pub summary: Vec<u8>,
    pub capture: Vec<u8>,
}

/// Why the output was not written. Messages carry no path.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteErr {
    /// The privacy self-test (SR3) hit on the shareable summary.
    PrivacyHit,
    /// The out dir or staging folder was refused (R4-1, `out`, `guard`).
    Stage(StageErr),
    /// A file could not be staged.
    Write,
    /// A file of the same name is already in the out dir; nothing replaced.
    Exists,
    /// The staged files could not be moved into the out dir.
    Promote,
}

impl WriteErr {
    pub fn code(&self) -> &'static str {
        match self {
            WriteErr::PrivacyHit => "PRIVACY_HIT",
            WriteErr::Stage(e) => e.code(),
            WriteErr::Write => "PM_OUT_WRITE_FAILED",
            WriteErr::Exists | WriteErr::Promote => "PM_KEEP_FAILED",
        }
    }

    pub fn exit(&self) -> u8 {
        match self {
            WriteErr::PrivacyHit => 4,
            WriteErr::Stage(e) => e.exit(),
            _ => 3,
        }
    }

    pub fn message(&self) -> String {
        match self {
            WriteErr::PrivacyHit => "privacy self-test failed on the capture summary; nothing was written".into(),
            WriteErr::Stage(e) => e.message(),
            WriteErr::Write => "the capture files could not be staged; nothing was written".into(),
            WriteErr::Exists => "a summary.json, capture.json or capture.csv is already in the out folder; mbench replaces nothing. Move them away, then run again. Nothing was written.".into(),
            WriteErr::Promote => "the capture files could not be moved into the out folder".into(),
        }
    }
}

/// Serialize both files after the SR3 privacy self-test on the shareable
/// summary. `PmSummary` holds no free string, so a hit means a bug.
pub fn out_files(c: &PmCapture, needles: &Needles) -> Result<OutFiles, WriteErr> {
    let summary = serde_json::to_vec_pretty(&c.summary).map_err(|_| WriteErr::Write)?;
    if !needles.self_test(&summary).is_empty() {
        return Err(WriteErr::PrivacyHit);
    }
    let capture = serde_json::to_vec(c).map_err(|_| WriteErr::Write)?;
    Ok(OutFiles { summary, capture })
}

/// Stage both files in `st`; on failure the caller discards `st`.
pub fn stage_files(st: &mut Staging, f: &OutFiles) -> Result<(), WriteErr> {
    st.write(SUMMARY_NAME, &f.summary).and_then(|_| st.write(CAPTURE_JSON_NAME, &f.capture)).map_err(|_| WriteErr::Write)
}

/// Promote, keeping the recorded external files named in `keep`; every
/// failure before the first move discards the staging folder.
pub fn promote(st: Staging, keep: &[&str]) -> Result<bool, WriteErr> {
    st.promote_with(keep).map(|p| p.staging_removed).map_err(|e| match e {
        OutErr::DestinationExists(_) => WriteErr::Exists,
        _ => WriteErr::Promote,
    })
}

/// `pm ingest --out DIR`: `DIR` must exist (never created) and pass the R4-1
/// out-dir rule before a protected staging folder is made in it; both files
/// are staged and promoted together. Returns whether the staging folder is gone.
pub fn write_out(dir: &Path, roots: &[PathBuf], f: &OutFiles) -> Result<bool, WriteErr> {
    let stage = |e: StageErr| WriteErr::Stage(e);
    let r = guard::check_target(dir, roots).map_err(|e| stage(OutErr::from(e).into()))?;
    let d = r.as_path().to_path_buf();
    if !fsread::is_plain_dir(&d) {
        return Err(stage(StageErr::OutDirMissing));
    }
    acl::check_pm_out_dir(&d, OutDirKind::Explicit).map_err(|e| stage(e.into()))?;
    let mut st = out::create_staging_protected(&d, roots).map_err(|e| stage(e.into()))?;
    if let Err(e) = stage_files(&mut st, f) {
        st.discard();
        return Err(e);
    }
    promote(st, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::PM261_HEADER_MBENCH;

    fn ext() -> Req {
        Req { provenance: PmProvenance::External, pinned_header: None, pid: None, qpc: QpcFreq { hz: 6_000_000, assumed: false }, launch_id: None }
    }

    fn row(i: u64, kind: &str) -> String {
        let app = kind == "Application";
        let (bp, bdc, sim) = if i == 0 { ("NA", "NA", "NA") } else { ("16.666666667", "16.666666667", "NA") };
        let bas = if app { "33.333333333" } else { "0.0000" };
        let cpu = if app { "1.5000" } else { "0.0000" };
        format!(
            "x.exe,4242,0x1A2B3C,DXGI,1,0,0,Composed: Flip,{kind},{},{sim},{bp},{bdc},0.1,0.2,5.0,{},{bas},{cpu},{cpu},0.3000,4.0000,3.0000,1.0000,NA,NA,NA,NA",
            600_000_000 + 100_000 * i,
            600_000_000 + 100_000 * i - 10
        )
    }

    fn file(n: u64) -> String {
        let mut s = format!("{PM261_HEADER_MBENCH}\r\n");
        for i in 0..n {
            s.push_str(&row(i, if i % 2 == 0 { "Intel XeSS-FG" } else { "Application" }));
            s.push_str("\r\n");
        }
        s
    }

    /// S5-21: a panic inside the row parser is contained → `PM_PARSE_PANIC`.
    #[test]
    fn s5_21_panic_is_contained() {
        PANIC_IN_ROW.with(|p| p.set(true));
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let r = ingest_reader(file(3).as_bytes(), &ext());
        std::panic::set_hook(prev);
        PANIC_IN_ROW.with(|p| p.set(false));
        let e = r.unwrap_err();
        assert_eq!((e.code(), e.exit()), ("PM_PARSE_PANIC", 5));
    }

    #[test]
    fn qpc_freq_range() {
        for hz in [0, QPC_FREQ_MAX + 1] {
            let mut q = ext();
            q.qpc.hz = hz;
            assert_eq!(ingest_reader(file(3).as_bytes(), &q).unwrap_err(), IngestErr::QpcFreq);
        }
    }

    /// The row builder used by the fixture tests reproduces R1-4 here too.
    #[test]
    fn r1_4_in_memory() {
        let c = ingest_reader(file(721).as_bytes(), &ext()).unwrap();
        let s = &c.summary;
        assert_eq!((s.n_application, s.n_intel_xefg, s.n_displayed, s.n_dropped), (360, 361, 720, 0));
        assert_eq!(s.duration_ms, 12000.0);
        assert_eq!(s.validity, PmValidity::Valid);
    }

    /// `--pid` selecting a PID with no rows → kept 0, everything other-pid,
    /// `PM_CAPTURE_TOO_SHORT`, consistent summary.
    #[test]
    fn pid_without_rows() {
        let mut q = ext();
        q.pid = Some(7);
        let s = ingest_reader(file(10).as_bytes(), &q).unwrap().summary;
        assert_eq!((s.n_other_pid, s.kept(), s.app_fps), (10, Some(0), None));
        assert_eq!(s.validity, PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] });
    }
}
