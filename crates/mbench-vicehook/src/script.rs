// SPDX-License-Identifier: GPL-3.0-or-later
//! ViceHook console scripts (PLAN-S6 §5.2-§5.5 as overridden by R1-10,
//! R1-11, R1-20 and R1-23): the fail-closed checker behind
//! `mbench vh script check` and the generator behind `mbench vh script gen`.
//!
//! A script is a `ViceConsole.run` file: ViceHook runs its lines "as if
//! typed" whenever its mtime changes. The checker accepts only a narrow,
//! position-relative subset of the console language:
//!
//! - printable ASCII, `\n` or `\r\n` line ends, no BOM, no blank line;
//! - ≤ 65,536 bytes, ≤ 1,024 lines, each line ≤ 1,000 bytes (below ViceHook's
//!   1,024-byte `fgets` buffer, so a line is never joined);
//! - line 1 is the header (test script or restore script, R1-23 B); other
//!   `#` lines are `# lbench [a-z0-9 =_.-]{0,80}` only (no free text);
//! - `wait <ms>` (0..=600,000) and calls of usable natives from
//!   [`crate::natives`], tokens separated by exactly one space, exactly the
//!   table's arity, typed literals or `$k` references with a matching type;
//!   every console command (`call`, `peek`, `flow`, `spawn`, …) is refused;
//! - absolute positions never appear: a `v` argument is a `$k` result, except
//!   argument 2 of `GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS`, a literal
//!   player-relative offset with every component ≤ 200 (R1-15, §5.4);
//! - budgets: Σ wait ≤ 15 min, ≤ 64 explosions, ≤ 240 lines per native, and
//!   explosions only after the safety lines, at ≥ 20 m horizontally.
//!
//! Every refusal is a code plus the line number, never the line's text.
//! Nothing here touches the file system; the CLI reads each file once into a
//! buffer and both the hash and the check run over that buffer (R1-10, R1-23).

use crate::natives::{self, NativeRow};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The pinned ViceHook commit, short form, as written in every header.
pub const PIN_SHORT: &str = "61ea9b7";
pub const HEADER_PREFIX: &str = "# lbench vh-script/1";
pub const MAX_BYTES: usize = 65_536;
pub const MAX_LINES: usize = 1_024;
pub const MAX_LINE_BYTES: usize = 1_000;
pub const MAX_RESULTS_FROM: u32 = 99_999;
/// T6 repetition bound: lines per native name per script.
pub const MAX_PER_NATIVE: usize = 240;
pub const MAX_WAIT_MS: u64 = 600_000;
pub const MAX_TOTAL_WAIT_MS: u64 = 15 * 60 * 1000;
pub const MAX_EXPLOSIONS: usize = 64;
pub const MAX_OFFSET: f64 = 200.0;
pub const MAX_FLOAT: f64 = 10_000.0;
pub const MIN_EXPLOSION_DIST: f64 = 20.0;
/// The CLI reads at most this many bytes of a script (then the caps above
/// name the line).
pub const READ_CAP: u64 = 1024 * 1024;
const OFFSET_NATIVE: &str = "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS";
const ID_MAX: usize = 32;

/// Console commands that are never allowed (§5.2 and R1-20 finding 4).
/// Compared case-insensitively, as the console upper-cases them.
pub const REFUSED_COMMANDS: &[&str] = &[
    "help", "?", "clear", "reload", "overlayshot", "trace", "untrace", "find", "info", "peek", "tasktypes", "flow", "cash", "spawn", "pin", "unpin", "call",
];

/// Refusal codes (all exit 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    ReadFailed,
    HashMismatch,
    PredMissing,
    PredMismatch,
    PredInvalid,
    TooLarge,
    Encoding,
    BlankLine,
    Header,
    Comment,
    Syntax,
    CmdRefused,
    Arity,
    Arg,
    AbsVector,
    OffsetRange,
    RefForward,
    RefRange,
    RefType,
    Budget,
    ExplosionUnsafe,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::ReadFailed => "VH_SCRIPT_READ_FAILED",
            Code::HashMismatch => "VH_SCRIPT_HASH_MISMATCH",
            Code::PredMissing => "VH_SCRIPT_PRED_MISSING",
            Code::PredMismatch => "VH_SCRIPT_PRED_MISMATCH",
            Code::PredInvalid => "VH_SCRIPT_PRED_INVALID",
            Code::TooLarge => "VH_SCRIPT_TOO_LARGE",
            Code::Encoding => "VH_SCRIPT_ENCODING",
            Code::BlankLine => "VH_SCRIPT_BLANK_LINE",
            Code::Header => "VH_SCRIPT_HEADER",
            Code::Comment => "VH_SCRIPT_COMMENT",
            Code::Syntax => "VH_SCRIPT_SYNTAX",
            Code::CmdRefused => "VH_SCRIPT_CMD_REFUSED",
            Code::Arity => "VH_SCRIPT_ARITY",
            Code::Arg => "VH_SCRIPT_ARG",
            Code::AbsVector => "VH_SCRIPT_ABS_VECTOR",
            Code::OffsetRange => "VH_SCRIPT_OFFSET_RANGE",
            Code::RefForward => "VH_SCRIPT_REF_FORWARD",
            Code::RefRange => "VH_SCRIPT_REF_RANGE",
            Code::RefType => "VH_SCRIPT_REF_TYPE",
            Code::Budget => "VH_SCRIPT_BUDGET",
            Code::ExplosionUnsafe => "VH_SCRIPT_EXPLOSION_UNSAFE",
        }
    }
}

/// A refusal: a code and, when it concerns one line, that line's number
/// (1-based, in FILE). Never the line's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptErr {
    pub code: Code,
    pub line: Option<usize>,
}

impl ScriptErr {
    fn at(code: Code, line: usize) -> ScriptErr {
        ScriptErr { code, line: Some(line) }
    }
    /// A refusal that concerns the whole file (no line number).
    pub fn file(code: Code) -> ScriptErr {
        ScriptErr { code, line: None }
    }
    /// `VH_SCRIPT_X, line N` (or the code alone).
    pub fn render(&self) -> String {
        match self.line {
            Some(n) => format!("{}, line {n}", self.code.as_str()),
            None => self.code.as_str().to_string(),
        }
    }
}

/// A parsed header line (R1-23 B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The id without `.restore`.
    pub base_id: String,
    pub restore: bool,
    pub results_from: u32,
    /// `pred=` and `pred-sha256=` of a restore script.
    pub pred: Option<(String, [u8; 32])>,
}

impl Header {
    pub fn id(&self) -> String {
        if self.restore {
            format!("{}.restore", self.base_id)
        } else {
            self.base_id.clone()
        }
    }
}

fn valid_id(s: &str) -> bool {
    (1..=ID_MAX).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// Decimal without leading zero, 1..=99,999.
fn parse_rf(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 5 || s.starts_with('0') || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|v| (1..=MAX_RESULTS_FROM).contains(v))
}

fn parse_hex32(s: &str, lower_only: bool) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c) || (!lower_only && (b'A'..=b'F').contains(&c))) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// A user-supplied SHA-256 (`--expect-sha256`): 64 hex digits, either case.
pub fn parse_sha256_arg(s: &str) -> Option<[u8; 32]> {
    parse_hex32(s, false)
}

pub fn sha256(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

/// Parse line 1. `None` = `VH_SCRIPT_HEADER`.
pub fn parse_header(line: &str) -> Option<Header> {
    let rest = line.strip_prefix(HEADER_PREFIX)?.strip_prefix(' ')?;
    let t: Vec<&str> = rest.split(' ').collect();
    if t.len() != 3 && t.len() != 5 {
        return None;
    }
    let id = t[0].strip_prefix("id=")?;
    let (base, restore) = match id.strip_suffix(".restore") {
        Some(b) => (b, true),
        None => (id, false),
    };
    if !valid_id(base) || t[1] != format!("pin={PIN_SHORT}") {
        return None;
    }
    let results_from = parse_rf(t[2].strip_prefix("results-from=")?)?;
    let pred = if t.len() == 5 {
        let p = t[3].strip_prefix("pred=")?;
        let h = parse_hex32(t[4].strip_prefix("pred-sha256=")?, true)?;
        Some((p.to_string(), h))
    } else {
        None
    };
    match (&pred, restore) {
        (Some((p, _)), true) if p == base => {}
        (None, false) => {}
        _ => return None,
    }
    Some(Header { base_id: base.to_string(), restore, results_from, pred })
}

/// Structural pass: split into lines and enforce the caps and the byte rules
/// in line order. Returns the lines without their terminators.
fn split_lines(buf: &[u8]) -> Result<Vec<&str>, ScriptErr> {
    if buf.is_empty() {
        return Err(ScriptErr::at(Code::Header, 1));
    }
    let mut lines = Vec::new();
    let mut running = 0usize;
    let mut start = 0usize;
    let mut n = 0usize;
    while start < buf.len() {
        n += 1;
        let end = buf[start..].iter().position(|&c| c == b'\n').map(|p| start + p);
        let (content_end, next) = match end {
            Some(e) => (if e > start && buf[e - 1] == b'\r' { e - 1 } else { e }, e + 1),
            None => (buf.len(), buf.len()),
        };
        if n > MAX_LINES {
            return Err(ScriptErr::at(Code::TooLarge, n));
        }
        running += next - start;
        if running > MAX_BYTES {
            return Err(ScriptErr::at(Code::TooLarge, n));
        }
        let content = &buf[start..content_end];
        if content.len() > MAX_LINE_BYTES {
            return Err(ScriptErr::at(Code::TooLarge, n));
        }
        if !content.iter().all(|&c| (0x20..=0x7e).contains(&c)) {
            return Err(ScriptErr::at(Code::Encoding, n));
        }
        if content.iter().all(|&c| c == b' ') {
            return Err(ScriptErr::at(Code::BlankLine, n));
        }
        // Printable ASCII only, so this cannot fail.
        lines.push(std::str::from_utf8(content).map_err(|_| ScriptErr::at(Code::Encoding, n))?);
        start = next;
    }
    Ok(lines)
}

/// One result slot (`$k`): the native's return letter and, for an offset
/// result, the literal offset's horizontal distance from the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub ty: u8,
    pub horiz: Option<f64>,
}

/// A script that passed.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub header: Header,
    /// Lines including the header.
    pub lines: usize,
    pub total_wait_ms: u64,
    /// This script's own results, from `header.results_from` up.
    pub slots: Vec<Slot>,
    /// Lines per native name.
    pub native_counts: BTreeMap<String, usize>,
    /// The declared predecessor (restore scripts): id, results-from, result count.
    pub pred: Option<(String, u32, u32)>,
    pub sha256: [u8; 32],
}

impl Checked {
    pub fn id(&self) -> String {
        self.header.id()
    }
    pub fn results(&self) -> u32 {
        self.slots.len() as u32
    }
    /// The next free result index after this script.
    pub fn next_index(&self) -> u32 {
        self.header.results_from + self.results()
    }
    /// `OK <id>, <n> lines, <r> results ($a..$b)[, pred <p> ($c..$d)], total wait <s> s`.
    pub fn summary(&self) -> String {
        let range = |from: u32, n: u32| if n == 0 { "(none)".to_string() } else { format!("(${from}..${})", from + n - 1) };
        let mut s = format!("OK {}, {} lines, {} results {}", self.id(), self.lines, self.results(), range(self.header.results_from, self.results()));
        if let Some((p, rf, n)) = &self.pred {
            let _ = write!(s, ", pred {p} {}", range(*rf, *n));
        }
        let _ = write!(s, ", total wait {}.{} s", self.total_wait_ms / 1000, (self.total_wait_ms % 1000) / 100);
        s
    }
}

fn is_int(s: &str) -> Option<i64> {
    let d = s.strip_prefix('-').unwrap_or(s);
    if d.is_empty() || d.len() > 10 || (d.starts_with('0') && d.len() > 1) || !d.bytes().all(|c| c.is_ascii_digit()) || s == "-0" {
        return None;
    }
    s.parse::<i64>().ok().filter(|v| (i32::MIN as i64..=i32::MAX as i64).contains(v))
}

/// `-?(0|[1-9][0-9]{0,4})(\.[0-9]{1,6})?`, finite, |x| ≤ `max`. Returns
/// `Err(true)` when the form is right but the value is out of range.
fn parse_float(s: &str, max: f64) -> Result<f64, bool> {
    let d = s.strip_prefix('-').unwrap_or(s);
    let (ip, fp) = match d.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (d, None),
    };
    let ip_ok = !ip.is_empty() && ip.len() <= 5 && ip.bytes().all(|c| c.is_ascii_digit()) && !(ip.starts_with('0') && ip.len() > 1);
    let fp_ok = fp.is_none_or(|f| (1..=6).contains(&f.len()) && f.bytes().all(|c| c.is_ascii_digit()));
    if !ip_ok || !fp_ok {
        return Err(false);
    }
    let v: f64 = s.parse().map_err(|_| false)?;
    if !v.is_finite() || v.abs() > max {
        return Err(true);
    }
    Ok(v)
}

fn is_hash_literal(s: &str) -> bool {
    s.len() >= 3 && s.len() <= 65 && s.starts_with('"') && s.ends_with('"') && s[1..s.len() - 1].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// `$k` with `k` in 1..=999,999. `None` = not a reference token.
fn parse_ref(s: &str) -> Option<Result<u32, ()>> {
    let d = s.strip_prefix('$')?;
    if d.is_empty() || d.len() > 6 || d.starts_with('0') || !d.bytes().all(|c| c.is_ascii_digit()) {
        return Some(Err(()));
    }
    Some(d.parse().map_err(|_| ()))
}

/// The result table a body is checked against (R1-23 B step 8).
struct Table<'a> {
    /// First index this script may reference: P.rf, or FILE.rf without a predecessor.
    base: u32,
    pred: &'a [Slot],
    own_from: u32,
    own: Vec<Slot>,
}

impl Table<'_> {
    fn next(&self) -> u32 {
        self.own_from + self.own.len() as u32
    }
    fn get(&self, k: u32, line: usize, want: u8) -> Result<Slot, ScriptErr> {
        if k < self.base {
            return Err(ScriptErr::at(Code::RefRange, line));
        }
        if k >= self.next() {
            return Err(ScriptErr::at(Code::RefForward, line));
        }
        let s = if k < self.own_from { self.pred[(k - self.base) as usize] } else { self.own[(k - self.own_from) as usize] };
        if s.ty != want {
            return Err(ScriptErr::at(Code::RefType, line));
        }
        Ok(s)
    }
}

/// Check one call line's arguments. Returns the slot it produces, if any.
fn check_call(row: &NativeRow, toks: &[&str], line: usize, table: &Table<'_>) -> Result<(Option<Slot>, Vec<Option<Slot>>), ScriptErr> {
    let err = |c| ScriptErr::at(c, line);
    let mut refs = Vec::new();
    let mut a = 1usize;
    let mut offset_horiz = None;
    for (pi, p) in row.params.bytes().enumerate() {
        let Some(&w) = toks.get(a) else { return Err(err(Code::Arity)) };
        let r = parse_ref(w);
        if let Some(Err(())) = r {
            return Err(err(Code::Arg));
        }
        let mut used = None;
        match p {
            b'i' | b'h' => match r {
                Some(Ok(k)) => used = Some(table.get(k, line, b'i')?),
                _ => {
                    if is_int(w).is_none() && !(p == b'h' && is_hash_literal(w)) {
                        return Err(err(Code::Arg));
                    }
                }
            },
            b'f' => {
                if r.is_some() {
                    return Err(err(Code::RefType));
                }
                parse_float(w, MAX_FLOAT).map_err(|_| err(Code::Arg))?;
            }
            b'b' => {
                if r.is_some() {
                    return Err(err(Code::RefType));
                }
                if w != "true" && w != "false" {
                    return Err(err(Code::Arg));
                }
            }
            b'e' => {
                if w != "me" {
                    return Err(err(Code::Arg));
                }
            }
            b'v' if row.name == OFFSET_NATIVE && pi == 1 => {
                let mut c = [0f64; 3];
                for (j, cj) in c.iter_mut().enumerate() {
                    let Some(&t) = toks.get(a + j) else { return Err(err(Code::Arity)) };
                    *cj = parse_float(t, MAX_OFFSET).map_err(|range| err(if range { Code::OffsetRange } else { Code::Arg }))?;
                }
                offset_horiz = Some(c[0].hypot(c[1]));
                a += 2;
            }
            b'v' => match r {
                Some(Ok(k)) => used = Some(table.get(k, line, b'v')?),
                _ => return Err(err(if parse_float(w, f64::MAX).is_ok() { Code::AbsVector } else { Code::Arg })),
            },
            _ => return Err(err(Code::CmdRefused)),
        }
        refs.push(used);
        a += 1;
    }
    if a != toks.len() {
        return Err(err(Code::Arity));
    }
    let slot = row.ret.bytes().next().map(|ty| Slot { ty, horiz: offset_horiz });
    Ok((slot, refs))
}

/// The body check (§5.2, R1-23). `pred_slots` are the predecessor's results
/// (empty without one); `base` is P.rf (or FILE.rf).
/// A body's own result slots, lines per native, and total wait (ms).
type Body = (Vec<Slot>, BTreeMap<String, usize>, u64);

fn check_body(lines: &[&str], header: &Header, base: u32, pred_slots: &[Slot]) -> Result<Body, ScriptErr> {
    let mut table = Table { base, pred: pred_slots, own_from: header.results_from, own: Vec::new() };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut wait = 0u64;
    let mut explosions = 0usize;
    let (mut wanted0, mut invincible) = (false, false);
    for (i, l) in lines.iter().enumerate().skip(1) {
        let n = i + 1;
        if l.starts_with('#') {
            let ok = l.strip_prefix("# lbench ").is_some_and(|r| r.len() <= 80 && r.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b" =_.-".contains(&c)));
            if !ok {
                return Err(ScriptErr::at(Code::Comment, n));
            }
            continue;
        }
        if l.bytes().any(|c| b",()\t".contains(&c)) {
            return Err(ScriptErr::at(Code::Syntax, n));
        }
        let toks: Vec<&str> = l.split(' ').collect();
        if toks.iter().any(|t| t.is_empty()) {
            return Err(ScriptErr::at(Code::Syntax, n));
        }
        let cmd = toks[0];
        if cmd == "wait" {
            let ms = (toks.len() == 2)
                .then(|| toks[1])
                .filter(|d| !d.is_empty() && d.len() <= 6 && d.bytes().all(|c| c.is_ascii_digit()) && !(d.starts_with('0') && d.len() > 1))
                .and_then(|d| d.parse::<u64>().ok())
                .filter(|v| *v <= MAX_WAIT_MS)
                .ok_or(ScriptErr::at(Code::Syntax, n))?;
            wait += ms;
            if wait > MAX_TOTAL_WAIT_MS {
                return Err(ScriptErr::at(Code::Budget, n));
            }
            continue;
        }
        if REFUSED_COMMANDS.iter().any(|c| c.eq_ignore_ascii_case(cmd)) {
            return Err(ScriptErr::at(Code::CmdRefused, n));
        }
        let row = natives::by_name(cmd).filter(|r| r.usable()).ok_or(ScriptErr::at(Code::CmdRefused, n))?;
        let c = counts.entry(row.name.to_string()).or_default();
        *c += 1;
        if *c > MAX_PER_NATIVE {
            return Err(ScriptErr::at(Code::Budget, n));
        }
        let (slot, refs) = check_call(row, &toks, n, &table)?;
        match row.name {
            "SET_MAX_WANTED_LEVEL" => wanted0 = toks[1] == "0",
            "SET_ENTITY_INVINCIBLE" => invincible = toks[2] == "true",
            "ADD_EXPLOSION" => {
                explosions += 1;
                if explosions > MAX_EXPLOSIONS {
                    return Err(ScriptErr::at(Code::Budget, n));
                }
                let far = refs.first().copied().flatten().and_then(|s| s.horiz).is_some_and(|d| d >= MIN_EXPLOSION_DIST);
                if !wanted0 || !invincible || !far {
                    return Err(ScriptErr::at(Code::ExplosionUnsafe, n));
                }
            }
            _ => {}
        }
        if let Some(s) = slot {
            table.own.push(s);
        }
    }
    Ok((table.own, counts, wait))
}

fn header_of(lines: &[&str]) -> Result<Header, ScriptErr> {
    lines.first().and_then(|l| parse_header(l)).ok_or(ScriptErr::at(Code::Header, 1))
}

/// Check a buffer as a stand-alone script: a test script, or a restore
/// script without its predecessor (refused: `VH_SCRIPT_PRED_MISSING`).
pub fn check_test(buf: &[u8]) -> Result<Checked, ScriptErr> {
    check(buf, None, None)
}

/// The full `vh script check` order (R1-23 B, steps 1-8). `pred` is the
/// predecessor buffer with its optional expected hash.
pub fn check(file: &[u8], expect: Option<[u8; 32]>, pred: Option<(&[u8], Option<[u8; 32]>)>) -> Result<Checked, ScriptErr> {
    let fh = sha256(file);
    // 1.
    if expect.is_some_and(|e| e != fh) {
        return Err(ScriptErr::at(Code::HashMismatch, 1));
    }
    let lines = split_lines(file)?;
    let header = header_of(&lines)?;
    // 2.
    match (&header.pred, &pred) {
        (Some(_), None) => return Err(ScriptErr::at(Code::PredMissing, 1)),
        (None, Some(_)) => return Err(ScriptErr::at(Code::PredMismatch, 1)),
        _ => {}
    }
    let (base, pred_slots, pred_sum) = match (&header.pred, pred) {
        (Some((pid, phash)), Some((pbuf, pexpect))) => {
            let ph = sha256(pbuf);
            // 3.
            if pexpect.is_some_and(|e| e != ph) {
                return Err(ScriptErr::at(Code::HashMismatch, 1));
            }
            // 4.
            if ph != *phash {
                return Err(ScriptErr::at(Code::PredMismatch, 1));
            }
            // 5. a valid test script (no predecessor of its own).
            let p = check(pbuf, None, None).map_err(|_| ScriptErr::at(Code::PredInvalid, 1))?;
            if p.header.restore {
                return Err(ScriptErr::at(Code::PredInvalid, 1));
            }
            // 6.
            if p.header.base_id != *pid {
                return Err(ScriptErr::at(Code::PredMismatch, 1));
            }
            // 7.
            if header.results_from != p.next_index() {
                return Err(ScriptErr::at(Code::PredMismatch, 1));
            }
            (p.header.results_from, p.slots.clone(), Some((p.id(), p.header.results_from, p.results())))
        }
        _ => (header.results_from, Vec::new(), None),
    };
    // 8.
    let (slots, native_counts, total_wait_ms) = check_body(&lines, &header, base, &pred_slots)?;
    Ok(Checked { header, lines: lines.len(), total_wait_ms, slots, native_counts, pred: pred_sum, sha256: fh })
}

// ---------------------------------------------------------------------------
// Generator (§5.3 as amended by R1-11 and R1-23)
// ---------------------------------------------------------------------------

/// The script kinds `vh script gen` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    X10C1,
    X10C2Lite,
    X10Expl,
    X10Storm,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::X10C1, Kind::X10C2Lite, Kind::X10Expl, Kind::X10Storm];
    pub fn id(self) -> &'static str {
        match self {
            Kind::X10C1 => "x10-c1",
            Kind::X10C2Lite => "x10-c2lite",
            Kind::X10Expl => "x10-expl",
            Kind::X10Storm => "x10-storm",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == s)
    }
}

/// R1-23 A: the C2-lite step count.
pub const C2LITE_STEPS: usize = 240;
/// C2-lite: radius and height of the camera circle around the player.
pub const C2LITE_RADIUS: f64 = 12.0;
pub const C2LITE_HEIGHT: f64 = 3.0;
/// R1-23 A: the stated byte bound for the C2-lite script.
pub const C2LITE_MAX_BYTES: usize = 30_669;
/// C1: readback steps and the interpolation time.
pub const C1_STEPS: usize = 40;
pub const C1_INTERP_MS: u32 = 8000;
/// Explosions: count, explosion type, ring distance (≥ 30 m, §5.3).
pub const EXPL_COUNT: usize = 8;
pub const EXPL_TYPE: i32 = 0;
pub const EXPL_DIST: f64 = 30.0;
/// Storm: the weather type and flashes. The name is the one Kerosene uses
/// for its "Thunderstorm" entry (ACDevkit/Kerosene `cfaa421`,
/// `src/weather_types.inc:36`), set with Kerosene's own argument shape
/// (`src/weather.cpp:99`: now, persistent, no transition, flags 0; the
/// console turns any non-zero `b` into 1, so Kerosene's clouds flag 2 cannot
/// be passed and `false` is used).
pub const STORM_WEATHER: &str = "am_thunder_storm";
pub const STORM_FLASHES: usize = 6;

/// Offset component: at most 3 decimals, no `-0`.
pub fn fmt3(x: f64) -> String {
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

struct Builder {
    lines: Vec<String>,
    next: u32,
}

impl Builder {
    fn new(header: String, rf: u32) -> Builder {
        Builder { lines: vec![header], next: rf }
    }
    fn line(&mut self, l: impl Into<String>) {
        self.lines.push(l.into());
    }
    /// A result-producing call; returns its `$k`.
    fn res(&mut self, l: impl Into<String>) -> u32 {
        self.lines.push(l.into());
        self.next += 1;
        self.next - 1
    }
    fn offset(&mut self, x: f64, y: f64, z: f64) -> u32 {
        self.res(format!("{OFFSET_NATIVE} me {} {} {}", fmt3(x), fmt3(y), fmt3(z)))
    }
    fn bytes(&self) -> Vec<u8> {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s.into_bytes()
    }
}

fn test_header(id: &str, rf: u32) -> String {
    format!("{HEADER_PREFIX} id={id} pin={PIN_SHORT} results-from={rf}")
}

/// Build the test script; returns its bytes and the restore body lines.
fn build_test(kind: Kind, rf: u32) -> (Vec<u8>, Vec<String>) {
    let mut b = Builder::new(test_header(kind.id(), rf), rf);
    let mut restore = Vec::new();
    match kind {
        Kind::X10C1 => {
            let a = b.res("CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false");
            let c = b.res("CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false");
            let pa = b.offset(-10.0, -10.0, 3.0);
            let pb = b.offset(10.0, -10.0, 3.0);
            let look = b.offset(0.0, 0.0, 1.0);
            b.line(format!("SET_CAM_COORD ${a} ${pa} true"));
            b.line(format!("SET_CAM_COORD ${c} ${pb} true"));
            b.line(format!("POINT_CAM_AT_COORD ${a} ${look}"));
            b.line(format!("POINT_CAM_AT_COORD ${c} ${look}"));
            b.line(format!("SET_CAM_ACTIVE ${a} true"));
            b.line("RENDER_SCRIPT_CAMS true false 0 true false 0");
            b.line(format!("SET_CAM_ACTIVE_WITH_INTERP ${c} ${a} {C1_INTERP_MS} 1 1"));
            for _ in 0..C1_STEPS {
                b.res(format!("IS_CAM_INTERPOLATING ${c}"));
                b.res(format!("GET_CAM_COORD ${c}"));
                b.res("GET_FRAME_COUNT");
                b.line("wait 200");
            }
            restore.push("RENDER_SCRIPT_CAMS false false 0 true false 0".to_string());
            restore.push(format!("DESTROY_CAM ${a} false"));
            restore.push(format!("DESTROY_CAM ${c} false"));
        }
        Kind::X10C2Lite => {
            let cam = b.res("CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false");
            for i in 0..C2LITE_STEPS {
                let t = std::f64::consts::TAU * i as f64 / C2LITE_STEPS as f64;
                let k = b.offset(C2LITE_RADIUS * t.cos(), C2LITE_RADIUS * t.sin(), C2LITE_HEIGHT);
                b.line(format!("SET_CAM_COORD ${cam} ${k} true"));
                if i == 0 {
                    b.line(format!("SET_CAM_ACTIVE ${cam} true"));
                    b.line("RENDER_SCRIPT_CAMS true false 0 true false 0");
                }
                b.res("GET_FRAME_COUNT");
                b.line("wait 0");
            }
            restore.push("RENDER_SCRIPT_CAMS false false 0 true false 0".to_string());
            restore.push(format!("DESTROY_CAM ${cam} false"));
        }
        Kind::X10Expl => {
            b.line("SET_MAX_WANTED_LEVEL 0");
            b.line("SET_ENTITY_INVINCIBLE me true");
            for i in 0..EXPL_COUNT {
                let t = std::f64::consts::TAU * i as f64 / EXPL_COUNT as f64;
                let k = b.offset(EXPL_DIST * t.cos(), EXPL_DIST * t.sin(), 0.0);
                b.line(format!("ADD_EXPLOSION ${k} {EXPL_TYPE} 1.0 true false 0.5"));
                b.res("GET_GAME_TIMER");
                b.line("wait 4000");
            }
            restore.push("SET_ENTITY_INVINCIBLE me false".to_string());
            restore.push("SET_MAX_WANTED_LEVEL 5".to_string());
        }
        Kind::X10Storm => {
            b.line("SET_CLOCK_TIME 12 0 0 false");
            b.line("PAUSE_CLOCK true false");
            b.line(format!("SET_WEATHER_TYPE \"{STORM_WEATHER}\" true true false 0.0 false false"));
            for _ in 0..STORM_FLASHES {
                b.line("FORCE_LIGHTNING_FLASH");
                b.res("GET_GAME_TIMER");
                b.line("wait 5000");
            }
            restore.push("CLEAR_WEATHER_TYPE_PERSIST".to_string());
            restore.push("CLEAR_OVERRIDE_WEATHER".to_string());
            restore.push("PAUSE_CLOCK false false".to_string());
        }
    }
    (b.bytes(), restore)
}

/// A generated file: its bytes and its check result.
pub type Generated = (Vec<u8>, Checked);

/// Generate a kind's test script and its restore script (R1-23 B
/// generator): the test bytes are built and checked first; the restore
/// declares `pred=<id>`, `pred-sha256=` of those bytes and `results-from` =
/// the test's next index, ends with the `GET_GAME_TIMER` sentinel (R1-11),
/// and is checked against the in-memory test bytes. Returns
/// `(test, restore)` with both check results.
pub fn generate(kind: Kind, rf: u32) -> Result<(Generated, Generated), ScriptErr> {
    if !(1..=MAX_RESULTS_FROM).contains(&rf) {
        return Err(ScriptErr::at(Code::Header, 1));
    }
    let (test, body) = build_test(kind, rf);
    let tc = check_test(&test)?;
    let rrf = tc.next_index();
    let header = format!("{HEADER_PREFIX} id={}.restore pin={PIN_SHORT} results-from={rrf} pred={} pred-sha256={}", kind.id(), kind.id(), crate::pin::hex(&tc.sha256));
    let mut b = Builder::new(header, rrf);
    for l in body {
        b.line(l);
    }
    b.res("GET_GAME_TIMER");
    let restore = b.bytes();
    let rc = check(&restore, None, Some((&test, Some(tc.sha256))))?;
    Ok(((test, tc), (restore, rc)))
}

/// File names in the out folder.
pub fn file_names(kind: Kind) -> (String, String) {
    (format!("{}.run", kind.id()), format!("{}.restore.run", kind.id()))
}

/// R1-21 / R1-22: a short name counts only as a token: the bytes on each
/// side are not `[A-Za-z0-9]` (case-insensitive match). An empty name never hits.
pub fn short_token_hit(text: &[u8], name: &str) -> bool {
    let n = name.as_bytes();
    if n.is_empty() || n.len() > text.len() {
        return false;
    }
    let alnum = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    (0..=text.len() - n.len()).any(|i| text[i..i + n.len()].eq_ignore_ascii_case(n) && !alnum(i.checked_sub(1).and_then(|j| text.get(j))) && !alnum(text.get(i + n.len())))
}

/// Why `vh script gen` wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenErr {
    /// A generated file failed its own check (a bug, or `--results-from`
    /// too high for the restore's header bound): exit 2.
    Check(ScriptErr),
    /// `--out` missing / not a plain folder (exit 2) or refused by the guard (exit 3).
    OutDir(&'static str),
    /// `--out` or an ancestor fails the R4-1 ACL rule (exit 3).
    WeakAcl,
    /// A destination file is already there (exit 3); nothing replaced.
    Exists,
    /// The privacy self-test hit a generated file (exit 4); nothing written.
    Privacy,
    /// Staging or promotion failed (exit 3).
    Io,
}

impl GenErr {
    pub fn code(&self) -> &'static str {
        match self {
            GenErr::Check(e) => e.code.as_str(),
            GenErr::OutDir(c) => c,
            GenErr::WeakAcl => "VH_OUT_DIR_WEAK_ACL",
            GenErr::Exists => "VH_SCRIPT_EXISTS",
            GenErr::Privacy => "PRIVACY_SELF_TEST",
            GenErr::Io => "VH_SCRIPT_WRITE_FAILED",
        }
    }
    pub fn exit(&self) -> u8 {
        match self {
            GenErr::Check(_) | GenErr::OutDir("VH_OUT_DIR_MISSING") => 2,
            GenErr::Privacy => 4,
            _ => 3,
        }
    }
}

/// `vh script gen`: generate, check, then write both files through `out.rs`
/// (guard, R4-1 ACL rule on `out_dir` and its ancestors, protected staging,
/// `create_new`, promote without replacing). Same path as the R1-13 bin
/// baseline write.
///
/// `computer_name` (read once by the caller) feeds the R1-22 text-artefact
/// rule for a name shorter than the self-test's 3-character minimum: a
/// token-bounded, case-insensitive hit in a generated file is a stop.
pub fn write_scripts(out_dir: &std::path::Path, host: &mbench_detect::scan::HostEnv, computer_name: Option<&str>, kind: Kind, rf: u32) -> Result<(Checked, Checked), GenErr> {
    use mbench_detect::{fsread, guard, out, sys};
    use mbench_presentmon::acl::{check_pm_out_dir, OutDirKind};
    let ((tb, tc), (rb, rc)) = generate(kind, rf).map_err(GenErr::Check)?;
    let needles = sys::host_needles(host);
    if !needles.self_test(&tb).is_empty() || !needles.self_test(&rb).is_empty() {
        return Err(GenErr::Privacy);
    }
    if let Some(n) = computer_name.filter(|n| n.chars().count() < mbench_core::privacy::MIN_NEEDLE_LEN) {
        if short_token_hit(&tb, n) || short_token_hit(&rb, n) {
            return Err(GenErr::Privacy);
        }
    }
    let roots = guard::protected_roots(host, None);
    let r = guard::check_target(out_dir, &roots).map_err(|_| GenErr::OutDir("VH_OUT_DIR_REFUSED"))?;
    let d = r.as_path().to_path_buf();
    if !fsread::is_plain_dir(&d) {
        return Err(GenErr::OutDir("VH_OUT_DIR_MISSING"));
    }
    check_pm_out_dir(&d, OutDirKind::Explicit).map_err(|_| GenErr::WeakAcl)?;
    let (tn, rn) = file_names(kind);
    if fsread::exists_nofollow(&d.join(&tn)) || fsread::exists_nofollow(&d.join(&rn)) {
        return Err(GenErr::Exists);
    }
    let mut st = out::create_staging_protected(&d, &roots).map_err(|_| GenErr::Io)?;
    if st.write(&tn, &tb).is_err() || st.write(&rn, &rb).is_err() {
        st.discard();
        return Err(GenErr::Io);
    }
    match st.promote() {
        Ok(_) => Ok((tc, rc)),
        Err(out::OutErr::DestinationExists(_)) => Err(GenErr::Exists),
        Err(_) => Err(GenErr::Io),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_grammar() {
        let h = parse_header("# lbench vh-script/1 id=x10-c1 pin=61ea9b7 results-from=1").unwrap();
        assert_eq!((h.base_id.as_str(), h.restore, h.results_from, h.pred.is_none()), ("x10-c1", false, 1, true));
        let hx = "a".repeat(64);
        let r = parse_header(&format!("# lbench vh-script/1 id=x.restore pin=61ea9b7 results-from=5 pred=x pred-sha256={hx}")).unwrap();
        assert!(r.restore && r.pred.is_some() && r.id() == "x.restore");
        for bad in [
            "# lbench vh-script/1 id=x pin=61ea9b7 results-from=0",
            "# lbench vh-script/1 id=x pin=61ea9b7 results-from=100000",
            "# lbench vh-script/1 id=x pin=61ea9b7 results-from=01",
            "# lbench vh-script/1 id=X pin=61ea9b7 results-from=1",
            "# lbench vh-script/1 id=x pin=5180b44 results-from=1",
            "# lbench vh-script/1 id=x pin=61ea9b7 results-from=1 ",
            "# lbench vh-script/1  id=x pin=61ea9b7 results-from=1",
            "# lbench vh-script/1 id=x.restore pin=61ea9b7 results-from=1",
            &format!("# lbench vh-script/1 id=x pin=61ea9b7 results-from=1 pred=x pred-sha256={hx}"),
            &format!("# lbench vh-script/1 id=x.restore pin=61ea9b7 results-from=1 pred=y pred-sha256={hx}"),
            &format!("# lbench vh-script/1 id=x.restore pin=61ea9b7 results-from=1 pred=x pred-sha256={}", "A".repeat(64)),
            &format!("# lbench vh-script/1 id={} pin=61ea9b7 results-from=1", "a".repeat(33)),
        ] {
            assert!(parse_header(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn short_token_rule() {
        assert!(short_token_hit(b"GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 1 2 3", "ME"));
        assert!(!short_token_hit(b"SET_CLOCK_TIME 12 0 0 false", "me"));
        assert!(!short_token_hit(b"abc", ""));
        assert!(short_token_hit(b"x1", "X1") && !short_token_hit(b"x12", "x1"));
    }

    #[test]
    fn literals() {
        assert_eq!(is_int("-2147483648"), Some(i32::MIN as i64));
        assert!(is_int("2147483648").is_none() && is_int("0x10").is_none() && is_int("-0").is_none() && is_int("01").is_none());
        assert_eq!(parse_float("200", MAX_OFFSET), Ok(200.0));
        assert_eq!(parse_float("200.001", MAX_OFFSET), Err(true));
        for bad in ["1e3", "inf", "nan", ".5", "5.", "1.0f", "--1", "+1", "00.5"] {
            assert_eq!(parse_float(bad, MAX_FLOAT), Err(false), "{bad}");
        }
        assert!(is_hash_literal("\"DEFAULT_SCRIPTED_CAMERA\"") && !is_hash_literal("\"a b\"") && !is_hash_literal("\"\""));
        assert_eq!(fmt3(-0.0001), "0");
        assert_eq!(fmt3(11.99634), "11.996");
        assert_eq!(fmt3(3.0), "3");
    }
}
