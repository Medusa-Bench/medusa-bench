// SPDX-License-Identifier: GPL-3.0-or-later
//! §5.1 / §5.2 (+ SEC5-10, SEC5-13) CSV layer of the ingest: the accepted
//! PresentMon 2.6.1 layout, the streamed line reader and the per-field
//! validators. Fail-closed throughout: whole-file problems are an
//! [`CsvErr`]; a bad field only makes its row `unparsed` (the totals rule in
//! `ingest` then decides validity).
//!
//! No CSV crate (SR10): PresentMon never quotes, so a row is a plain `,`
//! split, and any `"` rejects the whole file. Numbers are checked against
//! linear-time regexes before `parse`, so `inf`, `NaN`, exponents, hex and a
//! leading `+` never reach the float parser. No string from the file is ever
//! printed: errors carry column indices only (SEC5-13).
//!
//! Facts from the v2.6.1 source (`PresentMon/CsvOutput.cpp`, tag v2.6.1,
//! read-only) that the body text of the plan did not have, each also seen in a
//! real 2.6.1 file written through `mbench pm capture` against the test's own
//! `present-probe` (see the S5c session report):
//! - the file is opened with `_wfopen_s(.., L"w,ccs=UTF-8")`, so it starts
//!   with a UTF-8 BOM (stripped here, §5.2);
//! - `MsBetweenPresents`, `MsBetweenDisplayChange`, `MsInPresentAPI`,
//!   `MsRenderPresentLatency` and `TimeInSeconds` are written with
//!   `%.*lf, DBL_DIG - 1` = 14 fraction digits, the other ms columns with
//!   `%.4lf`; the decimal pattern therefore allows up to 14 fraction digits
//!   (the plan's 9 would reject every real row);
//! - `DisplayTimeAbs` is `%.4lf` of milliseconds since the session start (not
//!   QPC ticks, plan Q5), and `AnimationTime` is milliseconds since the first
//!   application frame: both are timestamps that grow past 60000 in a long
//!   capture, so they are range-checked as timestamps, not as 60-s intervals;
//! - `NA` is also written for `MsPCLatency`, `MsAllInputToPhotonLatency`,
//!   `MsClickToPhotonLatency` and `MsInstrumentedLatency` (absent from the
//!   mbench header; relevant only to user-supplied files).

use regex::Regex;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::OnceLock;

/// §5.2 size cap.
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// §5.2 per-line cap (line content, without the line ending).
pub const MAX_LINE_BYTES: usize = 4096;
/// §5.2 data-row cap.
pub const MAX_DATA_ROWS: u64 = 2_000_000;
/// §5.2 column cap.
pub const MAX_COLUMNS: usize = 64;
/// Read chunk; the same buffer feeds the SHA-256 and the line splitter.
const CHUNK: usize = 64 * 1024;

/// How a column's fields are validated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColKind {
    /// The process name: any UTF-8 without `,` / `"` (private, never printed).
    Name,
    /// A short word such as `DXGI` or `Composed: Flip` (validated, unused).
    Word,
    /// `SwapChainAddress`: `0x` + 1..16 hex digits.
    Hex,
    /// `FrameType`: the §5.3 token table.
    FrameType,
    /// Unsigned integer, `^[0-9]{1,20}$`, must fit `u64`.
    UInt,
    /// Milliseconds interval in `[0, 60000]`.
    Ms,
    /// `MsAnimationError`: milliseconds in `[-60000, 60000]`.
    MsSigned,
    /// A timestamp (ms or s since the session start): `>= 0`, no 60-s cap.
    Stamp,
}

/// One column of [`KNOWN_261`].
#[derive(Debug, Clone, Copy)]
pub struct Col {
    pub name: &'static str,
    pub kind: ColKind,
    /// `NA` is a valid field value (§5.2 list, plus the source-proven ones).
    pub na_ok: bool,
}

const fn c(name: &'static str, kind: ColKind, na_ok: bool) -> Col {
    Col { name, kind, na_ok }
}

/// §5.1 `KNOWN_261`: every column `WriteCsvHeader` can emit at v2.6.1 in the
/// default mode (neither the v1 nor the v2 metric set), from both header
/// writers in `PresentMon/CsvOutput.cpp` (tag v2.6.1). `TimeInDateTime` and
/// `CPUStartDateTime` are known but rejected as an unsupported layout.
pub const KNOWN_261: [Col; 53] = [
    c("Application", ColKind::Name, false),
    c("ProcessID", ColKind::UInt, false),
    c("SwapChainAddress", ColKind::Hex, false),
    c("PresentRuntime", ColKind::Word, false),
    c("SyncInterval", ColKind::UInt, false),
    c("PresentFlags", ColKind::UInt, false),
    c("VidPnSourceId", ColKind::UInt, false),
    c("LayerIndex", ColKind::UInt, false),
    c("AllowsTearing", ColKind::UInt, false),
    c("PresentMode", ColKind::Word, false),
    c("FrameType", ColKind::FrameType, false),
    c("HybridPresent", ColKind::UInt, false),
    c("TimeInMs", ColKind::Stamp, false),
    c("TimeInQPC", ColKind::UInt, false),
    c("TimeInSeconds", ColKind::Stamp, false),
    c("TimeInDateTime", ColKind::Word, false),
    c("MsBetweenSimulationStart", ColKind::Ms, true),
    c("MsBetweenPresents", ColKind::Ms, true),
    c("MsBetweenDisplayChange", ColKind::Ms, true),
    c("MsInPresentAPI", ColKind::Ms, false),
    c("MsRenderPresentLatency", ColKind::Ms, false),
    c("MsUntilDisplayed", ColKind::Ms, true),
    c("MsPCLatency", ColKind::Ms, true),
    c("CPUStartTimeInMs", ColKind::Stamp, false),
    c("CPUStartQPC", ColKind::UInt, false),
    c("CPUStartQPCTimeInMs", ColKind::Stamp, false),
    c("CPUStartDateTime", ColKind::Word, false),
    c("CPUStartTimeInSeconds", ColKind::Stamp, false),
    c("MsBetweenAppStart", ColKind::Ms, false),
    c("MsCPUBusy", ColKind::Ms, false),
    c("MsCPUWait", ColKind::Ms, false),
    c("MsGPULatency", ColKind::Ms, false),
    c("MsGPUTime", ColKind::Ms, false),
    c("MsGPUBusy", ColKind::Ms, false),
    c("MsGPUWait", ColKind::Ms, false),
    c("MsVideoBusy", ColKind::Ms, false),
    c("MsAnimationError", ColKind::MsSigned, true),
    c("AnimationTime", ColKind::Stamp, true),
    c("MsFlipDelay", ColKind::Ms, true),
    c("MsAllInputToPhotonLatency", ColKind::Ms, true),
    c("MsClickToPhotonLatency", ColKind::Ms, true),
    c("MsInstrumentedLatency", ColKind::Ms, true),
    c("DisplayTimeAbs", ColKind::Stamp, true),
    c("FrameId", ColKind::UInt, false),
    c("PresentId", ColKind::UInt, false),
    c("AppFrameId", ColKind::UInt, false),
    c("PCLFrameId", ColKind::UInt, false),
    c("EtwBufferFillPct", ColKind::Ms, false),
    c("EtwBuffersInUse", ColKind::UInt, false),
    c("EtwTotalBuffers", ColKind::UInt, false),
    c("EtwEventsLost", ColKind::UInt, false),
    c("EtwBuffersLost", ColKind::UInt, false),
    c("OverflowedPresents", ColKind::UInt, false),
];
const _: () = assert!(KNOWN_261.len() <= MAX_COLUMNS);

/// The three accepted time columns.
pub const TIME_COLUMNS: [&str; 3] = ["TimeInQPC", "TimeInMs", "TimeInSeconds"];
/// §5.1 required columns besides the time column.
pub const REQUIRED: [&str; 7] = ["Application", "ProcessID", "SwapChainAddress", "MsBetweenPresents", "MsBetweenDisplayChange", "MsUntilDisplayed", "MsBetweenAppStart"];
/// Names that mark a v1-metrics header.
const V1_MARKERS: [&str; 5] = ["Dropped", "msBetweenPresents", "Runtime", "msInPresentAPI", "msBetweenDisplayChange"];
/// Names that mark a v2-metrics header.
const V2_MARKERS: [&str; 6] = ["FrameTime", "CPUStartTime", "DisplayedTime", "CPUBusy", "CPUStartQPCTime", "DisplayLatency"];
/// Date-time layouts (rejected).
const DATETIME: [&str; 2] = ["TimeInDateTime", "CPUStartDateTime"];

/// A whole-file rejection (exit 5 unless stated otherwise by the caller).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CsvErr {
    TooLarge,
    LineTooLong,
    TooManyRows,
    TooManyColumns,
    /// UTF-16 BOM, NUL byte or non-UTF-8 bytes.
    Encoding,
    Quoted,
    /// No header line at all.
    Empty,
    /// 0-based column index only (SEC5-13).
    UnknownColumn { index: usize },
    DupColumn { index: usize },
    /// One of mbench's own required names (a constant, not file text).
    MissingColumn { name: &'static str },
    UnsupportedLayout,
    /// Pinned capture: the header is not `PM261_HEADER_MBENCH`. `cols` and
    /// `first_diff` are integers only (R5-3 diagnostic).
    HeaderDrift { cols: usize, first_diff: usize },
    Io,
}

impl CsvErr {
    pub fn code(&self) -> &'static str {
        match self {
            CsvErr::TooLarge => "PM_CSV_TOO_LARGE",
            CsvErr::LineTooLong => "PM_CSV_LINE_TOO_LONG",
            CsvErr::TooManyRows => "PM_CSV_TOO_MANY_ROWS",
            CsvErr::TooManyColumns => "PM_CSV_TOO_MANY_COLUMNS",
            CsvErr::Encoding => "PM_CSV_ENCODING",
            CsvErr::Quoted => "PM_CSV_QUOTED",
            CsvErr::Empty => "PM_CSV_EMPTY",
            CsvErr::UnknownColumn { .. } => "PM_CSV_UNKNOWN_COLUMN",
            CsvErr::DupColumn { .. } => "PM_CSV_DUP_COLUMN",
            CsvErr::MissingColumn { .. } => "PM_CSV_MISSING_COLUMN",
            CsvErr::UnsupportedLayout => "PM_CSV_UNSUPPORTED_LAYOUT",
            CsvErr::HeaderDrift { .. } => "PM_CSV_HEADER_DRIFT",
            CsvErr::Io => "PM_CSV_UNREADABLE",
        }
    }

    /// Plain English; never a name or value from the file.
    pub fn message(&self) -> String {
        match self {
            CsvErr::TooLarge => format!("the CSV is larger than {} MiB", MAX_FILE_BYTES >> 20),
            CsvErr::LineTooLong => format!("a CSV line is longer than {MAX_LINE_BYTES} bytes"),
            CsvErr::TooManyRows => format!("the CSV has more than {MAX_DATA_ROWS} data rows"),
            CsvErr::TooManyColumns => format!("the CSV header has more than {MAX_COLUMNS} columns"),
            CsvErr::Encoding => "the CSV is not plain UTF-8 text (UTF-16, a NUL byte or invalid bytes)".into(),
            CsvErr::Quoted => "the CSV contains a double quote; PresentMon never quotes, so the file was not written by PresentMon 2.6.1".into(),
            CsvErr::Empty => "the CSV has no header line".into(),
            CsvErr::UnknownColumn { index } => format!("header column index {index} (0-based) is not a PresentMon 2.6.1 column"),
            CsvErr::DupColumn { index } => format!("header column index {index} (0-based) repeats an earlier column"),
            CsvErr::MissingColumn { name } => format!("the required column {name} is missing"),
            CsvErr::UnsupportedLayout => "the CSV uses a layout mbench does not read (v1 or v2 metrics, a date-time time column, or several time columns)".into(),
            CsvErr::HeaderDrift { cols, first_diff } => format!("the CSV header differs from the pinned PresentMon 2.6.1 header ({cols} columns, first difference at index {first_diff})"),
            CsvErr::Io => "the CSV could not be read".into(),
        }
    }
}

/// The validated header: for each file column, its [`KNOWN_261`] entry.
#[derive(Debug, Clone)]
pub struct Header {
    pub cols: Vec<Col>,
}

impl Header {
    /// Position of `name` in the file, if present.
    pub fn index(&self, name: &str) -> Option<usize> {
        self.cols.iter().position(|c| c.name == name)
    }
}

fn known(name: &str) -> Option<Col> {
    KNOWN_261.iter().copied().find(|c| c.name == name)
}

/// R5-3 diagnostic: column count and the first differing 0-based index
/// between `line` and `pinned` (both split on `,`). Integers only.
pub fn header_diff(line: &str, pinned: &str) -> (usize, usize) {
    let a: Vec<&str> = line.split(',').collect();
    let b: Vec<&str> = pinned.split(',').collect();
    let first = a.iter().zip(b.iter()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    (a.len(), first)
}

/// §5.1: validate the header line (BOM and line ending already removed).
/// `pinned`: the file came from `pm capture` / `pm self-test`, so the header
/// must equal it byte for byte.
pub fn parse_header(line: &str, pinned: Option<&str>) -> Result<Header, CsvErr> {
    if let Some(p) = pinned {
        if line != p {
            let (cols, first_diff) = header_diff(line, p);
            return Err(CsvErr::HeaderDrift { cols, first_diff });
        }
    }
    let names: Vec<&str> = line.split(',').collect();
    if names.len() > MAX_COLUMNS {
        return Err(CsvErr::TooManyColumns);
    }
    if names.iter().any(|n| V1_MARKERS.contains(n) || V2_MARKERS.contains(n) || DATETIME.contains(n)) {
        return Err(CsvErr::UnsupportedLayout);
    }
    let mut cols: Vec<Col> = Vec::new();
    for (index, n) in names.iter().enumerate() {
        let Some(col) = known(n) else { return Err(CsvErr::UnknownColumn { index }) };
        if cols.iter().any(|c| c.name == col.name) {
            return Err(CsvErr::DupColumn { index });
        }
        cols.push(col);
    }
    for name in REQUIRED {
        if !names.contains(&name) {
            return Err(CsvErr::MissingColumn { name });
        }
    }
    match TIME_COLUMNS.iter().filter(|t| names.contains(t)).count() {
        0 => return Err(CsvErr::MissingColumn { name: "TimeInQPC" }),
        1 => {}
        _ => return Err(CsvErr::UnsupportedLayout),
    }
    Ok(Header { cols })
}

fn re_uint() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[0-9]{1,20}$").unwrap())
}

fn re_dec() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^-?[0-9]{1,9}(\.[0-9]{1,14})?$").unwrap())
}

fn re_hex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^0x[0-9A-Fa-f]{1,16}$").unwrap())
}

fn re_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9 :._-]{0,63}$").unwrap())
}

/// SEC5-10: `^[0-9]{1,20}$`, then `u64` (overflow → `None`).
pub fn parse_uint(s: &str) -> Option<u64> {
    re_uint().is_match(s).then(|| s.parse::<u64>().ok()).flatten()
}

/// §5.2 decimal: the pattern first, then a finite `f64`.
pub fn parse_dec(s: &str) -> Option<f64> {
    re_dec().is_match(s).then(|| s.parse::<f64>().ok().filter(|v| v.is_finite())).flatten()
}

/// `SwapChainAddress` → its value (private).
pub fn parse_hex(s: &str) -> Option<u64> {
    re_hex().is_match(s).then(|| u64::from_str_radix(&s[2..], 16).ok()).flatten()
}

/// A field's typed value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Na,
    UInt(u64),
    Num(f64),
    Hex(u64),
    /// Validated text (name, word or frame-type token); the caller reads the
    /// raw slice itself when it needs it.
    Text,
}

/// Validate one field against its column. `None` = the row is unparsed.
pub fn check_field(col: &Col, s: &str) -> Option<Field> {
    if s == "NA" {
        return col.na_ok.then_some(Field::Na);
    }
    match col.kind {
        ColKind::Name => (!s.is_empty()).then_some(Field::Text),
        ColKind::Word => re_word().is_match(s).then_some(Field::Text),
        ColKind::FrameType => mbench_core::FrameKind::from_token(s).map(|_| Field::Text),
        ColKind::Hex => parse_hex(s).map(Field::Hex),
        ColKind::UInt => parse_uint(s).map(Field::UInt),
        ColKind::Ms => parse_dec(s).filter(|v| (0.0..=60000.0).contains(v)).map(Field::Num),
        ColKind::MsSigned => parse_dec(s).filter(|v| (-60000.0..=60000.0).contains(v)).map(Field::Num),
        ColKind::Stamp => parse_dec(s).filter(|v| *v >= 0.0).map(Field::Num),
    }
}

/// What [`stream_lines`] saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDone {
    /// SHA-256 (lowercase hex) of every byte read, BOM included.
    pub sha256: String,
    pub bytes: u64,
}

/// §5.2 streamed reader. Reads `r` in chunks; each chunk goes to the SHA-256
/// and to the line splitter from the same buffer (SEC5-10). Calls
/// `on_line(i, line)` for every line (`i = 0` is the header) with one trailing
/// `\r` removed and, on the first line, an optional UTF-8 BOM removed.
/// Trailing empty lines are dropped; an empty line before a non-empty one is
/// passed on (the caller counts it unparsed). Any `"` → `Quoted`; a NUL byte,
/// a UTF-16 BOM or non-UTF-8 → `Encoding`; a line over [`MAX_LINE_BYTES`] →
/// `LineTooLong`; more than `max_bytes` → `TooLarge`.
pub fn stream_lines<R: Read>(mut r: R, max_bytes: u64, on_line: &mut dyn FnMut(u64, &str) -> Result<(), CsvErr>) -> Result<StreamDone, CsvErr> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut line: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut index: u64 = 0;
    let mut pending_empty: u64 = 0;
    let mut emit = |raw: &[u8], index: &mut u64, pending_empty: &mut u64| -> Result<(), CsvErr> {
        let mut l = raw.strip_suffix(b"\r").unwrap_or(raw);
        if *index == 0 {
            if l.starts_with(&[0xFF, 0xFE]) || l.starts_with(&[0xFE, 0xFF]) {
                return Err(CsvErr::Encoding);
            }
            l = l.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(l);
        }
        if l.len() > MAX_LINE_BYTES {
            return Err(CsvErr::LineTooLong);
        }
        if l.is_empty() && *index > 0 {
            *pending_empty += 1;
            return Ok(());
        }
        while *pending_empty > 0 {
            on_line(*index, "")?;
            *index += 1;
            *pending_empty -= 1;
        }
        let s = std::str::from_utf8(l).map_err(|_| CsvErr::Encoding)?;
        on_line(*index, s)?;
        *index += 1;
        Ok(())
    };
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(CsvErr::Io),
        };
        total += n as u64;
        if total > max_bytes {
            return Err(CsvErr::TooLarge);
        }
        let chunk = &buf[..n];
        hasher.update(chunk);
        if total == n as u64 && (chunk.starts_with(&[0xFF, 0xFE]) || chunk.starts_with(&[0xFE, 0xFF])) {
            return Err(CsvErr::Encoding);
        }
        for piece in chunk.split_inclusive(|&b| b == b'\n') {
            if piece.contains(&0) {
                return Err(CsvErr::Encoding);
            }
            if piece.contains(&b'"') {
                return Err(CsvErr::Quoted);
            }
            let (body, ends) = match piece.strip_suffix(b"\n") {
                Some(b) => (b, true),
                None => (piece, false),
            };
            // + 4 for a trailing `\r` and a first-line BOM; the exact cap is
            // checked in `emit`.
            if line.len() + body.len() > MAX_LINE_BYTES + 4 {
                return Err(CsvErr::LineTooLong);
            }
            line.extend_from_slice(body);
            if ends {
                emit(&line, &mut index, &mut pending_empty)?;
                line.clear();
            }
        }
    }
    if !line.is_empty() {
        emit(&line, &mut index, &mut pending_empty)?;
    }
    if index == 0 {
        return Err(CsvErr::Empty);
    }
    Ok(StreamDone { sha256: mbench_detect::fsread::hex(&hasher.finalize()), bytes: total })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::PM261_HEADER_MBENCH;

    fn lines(input: &[u8]) -> Result<(Vec<String>, StreamDone), CsvErr> {
        let mut out = Vec::new();
        let d = stream_lines(input, MAX_FILE_BYTES, &mut |_, l| {
            out.push(l.to_string());
            Ok(())
        })?;
        Ok((out, d))
    }

    #[test]
    fn known_261_has_no_duplicates_and_holds_the_pinned_header() {
        for (i, a) in KNOWN_261.iter().enumerate() {
            assert!(KNOWN_261[i + 1..].iter().all(|b| b.name != a.name), "{}", a.name);
        }
        let h = parse_header(PM261_HEADER_MBENCH, Some(PM261_HEADER_MBENCH)).unwrap();
        assert_eq!(h.cols.len(), 28);
    }

    #[test]
    fn header_rejections() {
        let base = PM261_HEADER_MBENCH;
        let cases: Vec<(String, CsvErr)> = vec![
            (format!("{base},Foo"), CsvErr::UnknownColumn { index: 28 }),
            (format!("{base},FrameType"), CsvErr::DupColumn { index: 28 }),
            (base.replace(",MsBetweenAppStart", ""), CsvErr::MissingColumn { name: "MsBetweenAppStart" }),
            ("Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents".into(), CsvErr::UnsupportedLayout),
            ("Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,FrameType,CPUStartQPC,FrameTime,CPUBusy,CPUWait".into(), CsvErr::UnsupportedLayout),
            (base.replace("TimeInQPC", "TimeInDateTime"), CsvErr::UnsupportedLayout),
            (format!("{base},TimeInMs"), CsvErr::UnsupportedLayout),
            (base.replace("TimeInQPC,", ""), CsvErr::MissingColumn { name: "TimeInQPC" }),
            ((0..65).map(|i| format!("C{i}")).collect::<Vec<_>>().join(","), CsvErr::TooManyColumns),
        ];
        for (h, want) in cases {
            assert_eq!(parse_header(&h, None).unwrap_err(), want, "{h}");
        }
        // FrameType is optional.
        assert!(parse_header(&base.replace("FrameType,", ""), None).is_ok());
        // Pinned: any difference is drift, with integer diagnostics only.
        assert_eq!(parse_header(&base.replace("FrameType,", ""), Some(base)).unwrap_err(), CsvErr::HeaderDrift { cols: 27, first_diff: 8 });
    }

    /// SEC5-13: the unknown-column error and its message carry the index only.
    #[test]
    fn unknown_column_message_has_no_name() {
        let e = parse_header(&format!("{PM261_HEADER_MBENCH},SomeUserName"), None).unwrap_err();
        assert!(!format!("{e:?} {}", e.message()).contains("SomeUserName"));
    }

    #[test]
    fn numbers_are_strict() {
        for good in ["0", "16.666666667", "3.56450000000000", "60000", "0.0000"] {
            assert!(parse_dec(good).is_some(), "{good}");
        }
        for bad in ["inf", "NaN", "1e5", "+3", "0x10", "1.", ".5", "1234567890", "1.123456789012345", "", " 1", "1,0"] {
            assert!(parse_dec(bad).is_none(), "{bad}");
        }
        assert_eq!(parse_uint("18446744073709551615"), Some(u64::MAX));
        for bad in ["18446744073709551616", "+5", "-1", "1.0", "", "123456789012345678901"] {
            assert!(parse_uint(bad).is_none(), "{bad}");
        }
        assert_eq!(parse_hex("0x1C696371E20"), Some(0x1C696371E20));
        assert!(parse_hex("0xDEADBEEFDEADBEEF0").is_none());
        let ms = known("MsBetweenPresents").unwrap();
        assert_eq!(check_field(&ms, "NA"), Some(Field::Na));
        assert!(check_field(&ms, "-0.5").is_none());
        assert!(check_field(&ms, "60000.0001").is_none());
        assert!(check_field(&known("MsBetweenAppStart").unwrap(), "NA").is_none());
        assert_eq!(check_field(&known("MsAnimationError").unwrap(), "-12.5"), Some(Field::Num(-12.5)));
        assert_eq!(check_field(&known("DisplayTimeAbs").unwrap(), "900123.4567"), Some(Field::Num(900123.4567)));
        assert!(check_field(&known("FrameType").unwrap(), "Intel XeSS-FG2").is_none());
    }

    #[test]
    fn reader_bom_crlf_and_trailing_lines() {
        let (l, d) = lines(b"\xEF\xBB\xBFa,b\r\n1,2\r\n\r\n").unwrap();
        assert_eq!(l, ["a,b", "1,2"]);
        assert_eq!(d.bytes, 15);
        let (l, _) = lines(b"a,b\n\n1,2").unwrap();
        assert_eq!(l, ["a,b", "", "1,2"], "inner empty line is passed on, last line without newline kept");
        assert_eq!(lines(b"").unwrap_err(), CsvErr::Empty);
    }

    #[test]
    fn reader_rejections() {
        assert_eq!(lines(b"\xFF\xFEa\0,\0").unwrap_err(), CsvErr::Encoding);
        assert_eq!(lines(b"a,b\n1,\x002\n").unwrap_err(), CsvErr::Encoding);
        assert_eq!(lines(b"a,b\n1,\xC3\x28\n").unwrap_err(), CsvErr::Encoding);
        assert_eq!(lines(b"a,b\n\"1\",2\n").unwrap_err(), CsvErr::Quoted);
        let long = format!("a,b\n{}\n", "1".repeat(5 * 1024));
        assert_eq!(lines(long.as_bytes()).unwrap_err(), CsvErr::LineTooLong);
        let exact = format!("a,b\r\n{}\r\n", "1".repeat(MAX_LINE_BYTES));
        assert!(lines(exact.as_bytes()).is_ok());
        assert_eq!(stream_lines(&b"a,b\n1,2\n"[..], 5, &mut |_, _| Ok(())).unwrap_err(), CsvErr::TooLarge);
    }

    /// SEC5-10: `csv_sha256` is the SHA-256 of the bytes as read, across
    /// chunk boundaries.
    #[test]
    fn sha_covers_every_byte_read() {
        let mut big = b"\xEF\xBB\xBFh\r\n".to_vec();
        for i in 0..20_000 {
            big.extend_from_slice(format!("{i}\r\n").as_bytes());
        }
        let (_, d) = lines(&big).unwrap();
        assert_eq!(d.sha256, mbench_detect::fsread::sha256_bytes(&big));
        assert_eq!(d.bytes, big.len() as u64);
    }
}
