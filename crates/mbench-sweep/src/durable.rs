// SPDX-License-Identifier: GPL-3.0-or-later
//! Durable marker and journal writes (SECV11-2/-7/-8, R1 SECV1-9), and the
//! sweep folders under `benchmark\runs`. Both file paths are derived from
//! compiled-in constants plus the typed run id and date, never from input.
//!
//! - Marker `runs\sweep-armed.json` (≤16 KiB, `deny_unknown_fields`, no
//!   path): staged as `sweep-armed.json.mbench-stage-<runid>` with
//!   `CREATE_NEW`, written, `sync_all`ed, then moved with
//!   `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`. Removed only after a
//!   verified restore.
//! - Journal `runs\<date>\sweep-<runid>\journal.jsonl` (≤4 MiB): a header
//!   line, then at most two records per launch (`started` before the spawn,
//!   `finished` after); each appended and `sync_all`ed. A torn last line
//!   means "that launch did not complete"; any other bad line is
//!   `SWEEP_JOURNAL_CORRUPT`.
//! - SECST-9 (BUILD-LOOP D1): [`saves_io`], the raw write primitives of the
//!   saves + settings.ini guard. Only `saveguard.rs` calls them, and only
//!   from its six writer functions, each after its own path guard (never
//!   main, inside the saves folder, settings.ini or `runs\saves-backup`, no
//!   reparse point on the way); gate in `crates/mbench/tests/gates.rs`.

use crate::paths::{self, Paths};
use crate::{codes, date, refuse, Refusal, Res, RunId};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};

pub const MARKER_SCHEMA: &str = "lbench-sweep-marker/1";
pub const JOURNAL_SCHEMA: &str = "lbench-sweep-journal/1";
pub const MARKER_CAP: u64 = 16 * 1024;
pub const JOURNAL_CAP: u64 = 4 * 1024 * 1024;
pub const JOURNAL_NAME: &str = "journal.jsonl";
const FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const ATTR_REPARSE_POINT: u32 = 0x400;

fn io(what: &str) -> Refusal {
    Refusal::new(codes::SWEEP_IO, what.to_string())
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A durable write target must be below the runs folder, outside the test
/// copy and outside the main install.
fn check_runs_target(paths: &Paths, p: &Path) -> Res<()> {
    let s = p.to_string_lossy();
    if paths::is_main(&s) || paths::is_under_or_eq(&s, &paths.test_root.to_string_lossy()) || !paths::is_under_or_eq(&s, &paths.runs_dir.to_string_lossy()) {
        return refuse(codes::SWEEP_PATH_REFUSED, "a durable write outside benchmark\\runs");
    }
    Ok(())
}

fn plain_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & ATTR_REPARSE_POINT == 0)
}

// ---------------------------------------------------------------- marker

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkerFile {
    pub idx: usize,
    pub pre_edit_sha256: String,
    /// Every hash the runner wrote or is about to write (SECV11-7).
    pub written_sha256: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub schema: String,
    pub run_id: String,
    pub date: String,
    pub files: Vec<MarkerFile>,
}

impl Marker {
    pub fn run(&self) -> RunId {
        RunId::parse(&self.run_id).expect("validated")
    }

    /// Typed checks after parsing: run id, date, indices, hashes, sizes.
    fn validate(&self) -> Res<()> {
        let bad = |w: &str| refuse(codes::SWEEP_MARKER_INVALID, w.to_string());
        if self.schema != MARKER_SCHEMA || RunId::parse(&self.run_id).is_none() || !date::is_date(&self.date) {
            return bad("schema, run id or date");
        }
        for (i, f) in self.files.iter().enumerate() {
            if f.idx >= paths::ALLOWLIST.len() || self.files[..i].iter().any(|g| g.idx == f.idx) || !is_hex64(&f.pre_edit_sha256) || f.written_sha256.len() > 64 || !f.written_sha256.iter().all(|h| is_hex64(h)) {
                return bad("a file entry");
            }
        }
        Ok(())
    }
}

/// Read the marker (≤16 KiB, typed). `Ok(None)` when absent.
pub fn read_marker(paths: &Paths) -> Res<Option<Marker>> {
    let p = paths.marker();
    if fs::symlink_metadata(&p).is_err() {
        return Ok(None);
    }
    let b = mbench_detect::fsread::read_capped(&p, MARKER_CAP).map_err(|_| Refusal::new(codes::SWEEP_MARKER_INVALID, "the marker is unreadable or larger than 16 KiB"))?;
    let m: Marker = serde_json::from_slice(&b).map_err(|_| Refusal::new(codes::SWEEP_MARKER_INVALID, "the marker does not parse (unknown field, path or bad shape)"))?;
    m.validate()?;
    Ok(Some(m))
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// Stage + sync + atomic replace of `dst` with `bytes` (same folder).
fn replace_durable(paths: &Paths, dst: &Path, run: &RunId, bytes: &[u8]) -> Res<()> {
    check_runs_target(paths, dst)?;
    let name = dst.file_name().and_then(|n| n.to_str()).ok_or_else(|| io("name"))?;
    let stage = dst.with_file_name(crate::apply::stage_name(name, run));
    check_runs_target(paths, &stage)?;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(FLAG_OPEN_REPARSE_POINT).open(&stage).map_err(|_| Refusal::new(codes::SWEEP_PATH_REFUSED, "a marker stage file exists or cannot be created; recovery is the only cleaner"))?;
    if f.write_all(bytes).is_err() || f.sync_all().is_err() {
        drop(f);
        let _ = fs::remove_file(&stage);
        return refuse(codes::SWEEP_IO, "marker staging failed");
    }
    drop(f);
    let (sw, dw) = (wide(&stage), wide(dst));
    // SAFETY: NUL-terminated wide strings that outlive the call.
    if unsafe { MoveFileExW(PCWSTR(sw.as_ptr()), PCWSTR(dw.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.is_err() {
        let _ = fs::remove_file(&stage);
        return refuse(codes::SWEEP_IO, "marker replace failed");
    }
    Ok(())
}

/// Write (create or update) the marker.
pub fn write_marker(paths: &Paths, m: &Marker) -> Res<()> {
    m.validate()?;
    let bytes = serde_json::to_vec_pretty(m).map_err(|_| io("serialize"))?;
    if bytes.len() as u64 > MARKER_CAP {
        return refuse(codes::SWEEP_MARKER_INVALID, "the marker would exceed 16 KiB");
    }
    replace_durable(paths, &paths.marker(), &m.run(), &bytes)
}

/// Remove the marker of `run` (only after a verified restore).
pub fn clear_marker(paths: &Paths, run: &RunId) -> Res<()> {
    match read_marker(paths)? {
        Some(m) if m.run() == *run => fs::remove_file(paths.marker()).map_err(|_| io("marker removal")),
        Some(_) => refuse(codes::SWEEP_MARKER_INVALID, "the marker belongs to another run"),
        None => Ok(()),
    }
}

/// SECV11-7: remove `sweep-armed.json.mbench-stage-<runid>` and the old
/// `sweep-armed.json.lbench-stage-<runid>` (exact names only).
pub fn clear_marker_stage(paths: &Paths, run: &RunId) -> Res<bool> {
    let mut removed = false;
    for n in [crate::apply::stage_name(paths::MARKER_NAME, run), crate::apply::legacy_stage_name(paths::MARKER_NAME, run)] {
        let stage = paths.runs_dir.join(n);
        check_runs_target(paths, &stage)?;
        match fs::symlink_metadata(&stage) {
            Err(_) => {}
            Ok(m) if m.file_attributes() & ATTR_REPARSE_POINT != 0 || m.is_dir() => return refuse(codes::SWEEP_PATH_REFUSED, "a marker stage leftover is not a plain file"),
            Ok(_) => {
                fs::remove_file(&stage).map_err(|_| io("marker stage removal"))?;
                removed = true;
            }
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------- folders

/// Create `runs\<date>\sweep-<runid>\backup` (the date folder only when
/// absent; the sweep folder must be new: `SWEEP_OUTPUT_EXISTS`).
pub fn create_sweep_dir(paths: &Paths, day: &str, run: &RunId) -> Res<PathBuf> {
    if !date::is_date(day) || !plain_dir(&paths.runs_dir) {
        return refuse(codes::SWEEP_PATH_REFUSED, "the runs folder is missing or not a plain folder");
    }
    let dd = paths.runs_dir.join(day);
    check_runs_target(paths, &dd)?;
    if fs::symlink_metadata(&dd).is_err() {
        fs::create_dir(&dd).map_err(|_| io("date folder"))?;
    }
    if !plain_dir(&dd) {
        return refuse(codes::SWEEP_PATH_REFUSED, "the date folder is not a plain folder");
    }
    let sd = paths.sweep_dir(day, run);
    check_runs_target(paths, &sd)?;
    fs::create_dir(&sd).map_err(|_| Refusal::new(codes::SWEEP_OUTPUT_EXISTS, "the sweep folder already exists"))?;
    fs::create_dir(sd.join("backup")).map_err(|_| io("backup folder"))?;
    Ok(sd)
}

/// Create a new `report-<k>` folder (k = 1..=99, first unused).
pub fn create_report_dir(paths: &Paths, sweep_dir: &Path) -> Res<PathBuf> {
    for k in 1..=99 {
        let d = sweep_dir.join(format!("report-{k}"));
        check_runs_target(paths, &d)?;
        if fs::symlink_metadata(&d).is_err() {
            fs::create_dir(&d).map_err(|_| io("report folder"))?;
            return Ok(d);
        }
    }
    refuse(codes::SWEEP_IO, "99 report folders exist")
}

/// V1-1F.1 (SR-1F-9): create `<sweep dir>\pm` when absent (never
/// `create_dir_all`) and the new `<sweep dir>\pm\<name>`; returns the latter.
/// Each path passes `check_runs_target` before its `create_dir`, and each
/// folder must be a plain folder afterwards (`SWEEP_PATH_REFUSED`). An
/// existing `pm\<name>` of any kind is `SWEEP_OUTPUT_EXISTS`; nothing is
/// replaced. `name` must be one plain component (`a-z 0-9 -`).
pub fn create_pm_dir(paths: &Paths, sweep_dir: &Path, name: &str) -> Res<PathBuf> {
    if name.is_empty() || name.len() > 64 || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return refuse(codes::SWEEP_PATH_REFUSED, "a pm launch folder name is not one plain component");
    }
    let pm = sweep_dir.join("pm");
    check_runs_target(paths, &pm)?;
    if fs::symlink_metadata(&pm).is_err() {
        fs::create_dir(&pm).map_err(|_| io("pm folder"))?;
    }
    if !plain_dir(&pm) {
        return refuse(codes::SWEEP_PATH_REFUSED, "the pm folder is not a plain folder");
    }
    let d = pm.join(name);
    check_runs_target(paths, &d)?;
    fs::create_dir(&d).map_err(|_| Refusal::new(codes::SWEEP_OUTPUT_EXISTS, "the pm launch folder already exists"))?;
    if !plain_dir(&d) {
        return refuse(codes::SWEEP_PATH_REFUSED, "the pm launch folder is not a plain folder");
    }
    Ok(d)
}

/// V1-1F.1 (SR-1F-9): the re-check of a `pm\<name>` folder immediately
/// before the summary write: below the runs folder, outside the test copy
/// and the main install, and a plain folder (else `SWEEP_PATH_REFUSED`).
pub fn check_pm_dir(paths: &Paths, dir: &Path) -> Res<()> {
    check_runs_target(paths, dir)?;
    if !plain_dir(dir) {
        return refuse(codes::SWEEP_PATH_REFUSED, "the pm launch folder is not a plain folder");
    }
    Ok(())
}

// ---------------------------------------------------------------- journal

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub schema: String,
    pub run_id: String,
    pub date: String,
    pub spec_sha256: String,
    pub budget_launches: u32,
    pub deadline_unix_ms: u64,
    /// Self-reported hashes of the running `mbench.exe`, the tool script and
    /// the compiled-in allowlist table (SECV11-8).
    pub lbench_sha256: String,
    pub tool_sha256: String,
    pub table_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum Record {
    Started { idx: usize, attempt: u32, warmup: bool },
    Finished { idx: usize, attempt: u32, warmup: bool, ok: bool, code: Option<String> },
}

/// A parsed journal.
#[derive(Debug, Clone)]
pub struct Journal {
    pub header: Header,
    /// Complete records (the torn last line excluded).
    pub records: Vec<Record>,
    /// A torn last line that parses as `started` (counted against the budget).
    pub torn_started: Option<(usize, u32)>,
}

impl Journal {
    pub fn started(&self) -> usize {
        self.records.iter().filter(|r| matches!(r, Record::Started { .. })).count() + usize::from(self.torn_started.is_some())
    }
}

fn journal_path(paths: &Paths, sweep_dir: &Path) -> Res<PathBuf> {
    let p = sweep_dir.join(JOURNAL_NAME);
    check_runs_target(paths, &p)?;
    Ok(p)
}

/// Create the journal with its header line (synced).
pub fn create_journal(paths: &Paths, sweep_dir: &Path, h: &Header) -> Res<()> {
    let p = journal_path(paths, sweep_dir)?;
    let mut line = serde_json::to_vec(h).map_err(|_| io("serialize"))?;
    line.push(b'\n');
    let mut f = fs::OpenOptions::new().write(true).create_new(true).custom_flags(FLAG_OPEN_REPARSE_POINT).open(&p).map_err(|_| io("journal create"))?;
    f.write_all(&line).and_then(|_| f.sync_all()).map_err(|_| io("journal write"))
}

/// Append one record and sync it before the next action. A torn last line
/// gets its `\n` first. The journal stays ≤4 MiB.
pub fn append(paths: &Paths, sweep_dir: &Path, r: &Record) -> Res<()> {
    let p = journal_path(paths, sweep_dir)?;
    let cur = mbench_detect::fsread::read_capped(&p, JOURNAL_CAP).map_err(|_| Refusal::new(codes::SWEEP_JOURNAL_CORRUPT, "the journal is unreadable or larger than 4 MiB"))?;
    let mut line = Vec::new();
    if !cur.is_empty() && cur.last() != Some(&b'\n') {
        line.push(b'\n');
    }
    line.extend(serde_json::to_vec(r).map_err(|_| io("serialize"))?);
    line.push(b'\n');
    if (cur.len() + line.len()) as u64 > JOURNAL_CAP {
        return refuse(codes::SWEEP_JOURNAL_CORRUPT, "the journal would exceed 4 MiB");
    }
    let mut f = fs::OpenOptions::new().append(true).custom_flags(FLAG_OPEN_REPARSE_POINT).open(&p).map_err(|_| io("journal open"))?;
    f.write_all(&line).and_then(|_| f.sync_all()).map_err(|_| io("journal append"))
}

/// Parse journal bytes (SECV11-2/-8 rules). `max_records` caps the lines.
pub fn parse_journal(b: &[u8], max_records: usize) -> Res<Journal> {
    let corrupt = |w: &str| Refusal::new(codes::SWEEP_JOURNAL_CORRUPT, w.to_string());
    if b.len() as u64 > JOURNAL_CAP {
        return Err(corrupt("larger than 4 MiB"));
    }
    let complete_end = b.iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1);
    let (body, tail) = b.split_at(complete_end);
    let mut lines = body.split(|&c| c == b'\n').filter(|l| !l.is_empty());
    let first = lines.next().ok_or_else(|| corrupt("no header line"))?;
    let header: Header = serde_json::from_slice(first).map_err(|_| corrupt("the header does not parse"))?;
    if header.schema != JOURNAL_SCHEMA || RunId::parse(&header.run_id).is_none() || !date::is_date(&header.date) {
        return Err(corrupt("a bad header"));
    }
    let mut records = Vec::new();
    for l in body.split(|&c| c == b'\n').skip(1) {
        if l.is_empty() {
            continue;
        }
        records.push(serde_json::from_slice::<Record>(l).map_err(|_| corrupt("a malformed record before the last line"))?);
    }
    if records.len() > max_records {
        return Err(corrupt("more records than two per budgeted launch"));
    }
    let torn_started = match serde_json::from_slice::<Record>(tail) {
        Ok(Record::Started { idx, attempt, .. }) if !tail.is_empty() => Some((idx, attempt)),
        _ => None,
    };
    Ok(Journal { header, records, torn_started })
}

/// Read and parse the journal of a sweep folder.
pub fn read_journal(paths: &Paths, sweep_dir: &Path, max_records: usize) -> Res<Journal> {
    let p = journal_path(paths, sweep_dir)?;
    let b = mbench_detect::fsread::read_capped(&p, JOURNAL_CAP).map_err(|_| Refusal::new(codes::SWEEP_JOURNAL_CORRUPT, "the journal is unreadable or larger than 4 MiB"))?;
    parse_journal(&b, max_records)
}

/// N6 test seam: runs right before the saves guard creates a new file (tests
/// swap a folder for a junction here). Test builds only.
#[cfg(test)]
pub(crate) mod create_seam {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path)>;
    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }
    pub(crate) fn set(f: Option<Hook>) {
        HOOK.with(|h| *h.borrow_mut() = f);
    }
    pub(crate) fn run(p: &Path) {
        HOOK.with(|h| {
            if let Some(f) = h.borrow_mut().as_mut() {
                f(p);
            }
        });
    }
}

/// SECST-9: the saves guard's write primitives (see the module header).
/// No path is derived here: every caller passes a path its own guard
/// checked. No recursive delete; nothing replaces a folder.
pub(crate) mod saves_io {
    use super::{FLAG_OPEN_REPARSE_POINT, ATTR_REPARSE_POINT};
    use std::fs;
    use std::io::{self, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::Path;
    use windows::core::PCWSTR;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, GetFinalPathNameByHandleW, GetLongPathNameW, MoveFileExW, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO, GETFINALPATHNAMEBYHANDLE_FLAGS, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }

    fn not_plain() -> io::Error {
        io::Error::other("not a plain entry")
    }

    /// One folder (the parent must exist).
    pub(crate) fn mkdir_one(p: &Path) -> io::Result<()> {
        fs::create_dir(p)
    }

    /// A new file (`CREATE_NEW`, never follows or replaces), written and flushed
    /// (through [`create_new`], so its place is checked before any byte).
    pub(crate) fn put_new(p: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut f = create_new(p)?;
        f.write_all(bytes)?;
        f.sync_all()
    }

    /// F6: a new file (`CREATE_NEW`, no sharing, never a reparse point) to be
    /// written in chunks by the caller, who then calls `sync_all`.
    /// N6: the caller's guard checked `p` by its text; a folder on the way
    /// could still be swapped for a junction before the create. So before any
    /// byte is written, the new file's final path (by its handle) must be `p`
    /// itself (long names, case ignored); otherwise the new, empty file is
    /// deleted through its own handle and the create is refused.
    pub(crate) fn create_new(p: &Path) -> io::Result<fs::File> {
        #[cfg(test)]
        super::create_seam::run(p);
        let f = fs::OpenOptions::new().write(true).access_mode(GENERIC_WRITE.0 | DELETE.0).create_new(true).share_mode(0).custom_flags(FLAG_OPEN_REPARSE_POINT).open(p)?;
        if is_where_asked(&f, p) {
            return Ok(f);
        }
        let d = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: a live handle opened with DELETE access; a sized, plain struct.
        let _ = unsafe { SetFileInformationByHandle(HANDLE(f.as_raw_handle()), FileDispositionInfo, &d as *const FILE_DISPOSITION_INFO as *const _, size_of::<FILE_DISPOSITION_INFO>() as u32) };
        drop(f);
        Err(io::Error::other("the new file is not where it was asked for (a folder on the way is a link)"))
    }

    /// N6: the final path of the open file `f` is `p` (its folder's long-name
    /// path plus its name), case ignored.
    fn is_where_asked(f: &fs::File, p: &Path) -> bool {
        let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else { return false };
        let mut buf = vec![0u16; 1024];
        // SAFETY: a live handle; the buffer is sized by its slice.
        let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut buf, GETFINALPATHNAMEBYHANDLE_FLAGS(0)) } as usize;
        if n == 0 || n >= buf.len() {
            return false;
        }
        let fin = String::from_utf16_lossy(&buf[..n]);
        let Some(fin) = fin.strip_prefix(r"\\?\") else { return false };
        let w = wide(parent);
        let mut lb = vec![0u16; 1024];
        // SAFETY: NUL-terminated input; the output is sized by its slice.
        let m = unsafe { GetLongPathNameW(PCWSTR(w.as_ptr()), Some(&mut lb)) } as usize;
        if m == 0 || m >= lb.len() {
            return false;
        }
        let want = format!("{}\\{}", String::from_utf16_lossy(&lb[..m]).trim_end_matches('\\'), name.to_string_lossy());
        fin.to_lowercase() == want.to_lowercase()
    }

    /// Move `stage` over `target` (replacing a file, write-through).
    pub(crate) fn swap_in(stage: &Path, target: &Path) -> io::Result<()> {
        let (s, d) = (wide(stage), wide(target));
        // SAFETY: NUL-terminated wide strings that outlive the call.
        unsafe { MoveFileExW(PCWSTR(s.as_ptr()), PCWSTR(d.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.map_err(|_| io::Error::other("replace failed"))
    }

    /// One plain file (never a folder or a reparse point).
    pub(crate) fn unlink_plain(p: &Path) -> io::Result<()> {
        match fs::symlink_metadata(p) {
            Ok(m) if m.is_file() && m.file_attributes() & ATTR_REPARSE_POINT == 0 => fs::remove_file(p),
            _ => Err(not_plain()),
        }
    }

    /// One empty plain folder (non-recursive: a folder with content fails).
    pub(crate) fn rmdir_empty(p: &Path) -> io::Result<()> {
        match fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() && m.file_attributes() & ATTR_REPARSE_POINT == 0 => fs::remove_dir(p),
            _ => Err(not_plain()),
        }
    }

    /// Rename a folder; never replaces an existing one.
    pub(crate) fn move_dir_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        let (s, d) = (wide(from), wide(to));
        // SAFETY: NUL-terminated wide strings that outlive the call.
        unsafe { MoveFileExW(PCWSTR(s.as_ptr()), PCWSTR(d.as_ptr()), MOVEFILE_WRITE_THROUGH) }.map_err(|_| io::Error::other("rename failed"))
    }
}

/// S-GENERIC (P1): the one-way copy of the watched real roots' saves layout,
/// made before an inferred run launches, and its removal once nothing
/// changed. The copy goes only into `<runs>\generic-saves\<run id>\<root n>`
/// (a new folder each run, never reused). Watched roots are only ever read
/// here: listed, and their plain files read through the capped plain-file
/// reader; a link or junction anywhere refuses `GENERIC_WATCH_LINK`, never
/// followed. Writes go only below the new run folder, which must not be a
/// watched root, be inside one, hold one, or be inside the main install.
/// No recursive delete: removal unlinks plain files and empty plain folders.
/// G9 F1: every refusal detail here is a fixed sentence: no path, and no
/// file or folder name read from a watched root (those names are chosen by
/// whoever can write there, so they are never printed).
pub mod generic_backup {
    use super::{plain_dir, saves_io, ATTR_REPARSE_POINT};
    use crate::realwatch::{GENERIC_WATCH_LINK, GENERIC_WATCH_TOO_BIG, GENERIC_WATCH_TOO_DEEP, GENERIC_WATCH_UNREADABLE, WATCH_DEPTH};
    use crate::saveguard::{SAVES_REL, SETTINGS_REL};
    use crate::{codes, paths, refuse, Refusal, Res};
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    /// The folder under the runs folder that holds the per-run copies.
    pub const DIR: &str = "generic-saves";
    /// At most this many bytes are copied per run (the saves guard's total cap).
    pub const BYTE_CAP: u64 = 512 << 20;
    /// One copied file at most (the saves guard's per-file cap).
    pub const FILE_CAP: u64 = 64 << 20;

    fn fold(p: &Path) -> String {
        p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
    }

    fn inside(a: &str, b: &str) -> bool {
        a == b || a.starts_with(&format!("{b}\\"))
    }

    /// A run id: `[a-z0-9-]{1,64}`, not starting with `-`.
    pub fn run_id_ok(id: &str) -> bool {
        (1..=64).contains(&id.len()) && !id.starts_with('-') && id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    }

    /// The run's copy folder, after the path guard (see the module header).
    pub fn dest(gs_dir: &Path, run_id: &str, roots: &[PathBuf]) -> Res<PathBuf> {
        if !run_id_ok(run_id) || !gs_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case(DIR)) {
            return refuse(codes::SAVES_TARGET_REFUSED, "the saves copy folder name is not the generic one");
        }
        if !plain_dir(gs_dir) || !mbench_vicehook::record::no_reparse(gs_dir) {
            return refuse(codes::SAVES_TARGET_REFUSED, "the saves copy folder is missing or behind a link");
        }
        let d = gs_dir.join(run_id);
        let k = fold(&d);
        // N3: by path text and by final path (the way `check_target` compares
        // with `canon()`), so a short name or drive alias of a watched root or
        // of the main install cannot hold the copy. Unresolvable: refused.
        let main_final = crate::realwatch::final_path(&d).is_none_or(|f| paths::is_main(&f));
        if paths::is_main(&d.to_string_lossy()) || main_final || roots.iter().map(|r| fold(r)).any(|r| inside(&k, &r) || inside(&r, &k)) || !crate::realwatch::outside_roots(&d, roots) {
            return refuse(codes::SAVES_TARGET_REFUSED, "the saves copy folder would be inside a watched folder or the main install");
        }
        Ok(d)
    }

    fn link_or_none(p: &Path) -> Res<Option<std::fs::Metadata>> {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_attributes() & ATTR_REPARSE_POINT != 0 => Err(Refusal::new(GENERIC_WATCH_LINK, "a link or junction in a watched folder: a write through it would not be seen")),
            Ok(m) => Ok(Some(m)),
            Err(_) => Ok(None),
        }
    }

    fn mk(p: &Path) -> Res<()> {
        saves_io::mkdir_one(p).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "the saves copy folder could not be made"))
    }

    struct Budget {
        entries: usize,
        bytes: u64,
        entry_cap: usize,
    }

    impl Budget {
        fn take(&mut self, bytes: u64) -> Res<()> {
            self.entries += 1;
            self.bytes += bytes;
            if self.entries > self.entry_cap || self.bytes > BYTE_CAP {
                return refuse(GENERIC_WATCH_TOO_BIG, "the saves in the watched folders are too large to copy");
            }
            Ok(())
        }
    }

    fn copy_file(from: &Path, to: &Path, b: &mut Budget) -> Res<()> {
        // N5: over the cap is too big; anything else that stops the read is unreadable.
        let over = std::fs::symlink_metadata(from).is_ok_and(|m| m.len() > FILE_CAP);
        let bytes = mbench_detect::fsread::read_capped(from, FILE_CAP).map_err(|_| {
            if over {
                Refusal::new(GENERIC_WATCH_TOO_BIG, "a save file is over 64 MiB")
            } else {
                Refusal::new(GENERIC_WATCH_UNREADABLE, "a save file could not be read")
            }
        })?;
        b.take(bytes.len() as u64)?;
        saves_io::put_new(to, &bytes).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "a save file could not be copied"))
    }

    /// Copy `<root>\data\7952987A\saves\**` and `settings.ini` of every
    /// watched root that has them into `<gs_dir>\<run id>\<root index>\`.
    /// Gives the run folder and the per-root folders made. The run folder
    /// is new (an existing one refuses). On a refusal the partial copy is
    /// left for [`discard`].
    pub fn copy_saves(roots: &[PathBuf], gs_dir: &Path, run_id: &str, entry_cap: usize) -> Res<(PathBuf, Vec<PathBuf>)> {
        let d = dest(gs_dir, run_id, roots)?;
        mk(&d)?;
        let mut b = Budget { entries: 0, bytes: 0, entry_cap };
        let mut made = Vec::new();
        for (i, root) in roots.iter().enumerate() {
            if link_or_none(root)?.is_none() {
                continue;
            }
            let saves = root.join(SAVES_REL);
            let settings = root.join(SETTINGS_REL);
            let sm = link_or_none(&saves)?.filter(|m| m.is_dir());
            let tm = link_or_none(&settings)?.filter(|m| m.is_file());
            if sm.is_none() && tm.is_none() {
                continue;
            }
            link_or_none(&root.join("data"))?;
            link_or_none(&root.join(r"data\7952987A"))?;
            let to = d.join(i.to_string());
            mk(&to)?;
            mk(&to.join("data"))?;
            let base = to.join(r"data\7952987A");
            mk(&base)?;
            if tm.is_some() {
                copy_file(&settings, &base.join("settings.ini"), &mut b)?;
            }
            if sm.is_some() {
                let top = base.join("saves");
                mk(&top)?;
                let mut stack: Vec<(PathBuf, PathBuf, usize)> = vec![(saves.clone(), top, 0)];
                while let Some((src, dst, depth)) = stack.pop() {
                    let rd = std::fs::read_dir(&src).map_err(|_| Refusal::new(GENERIC_WATCH_UNREADABLE, "a saves folder could not be listed"))?;
                    for e in rd {
                        let e = e.map_err(|_| Refusal::new(GENERIC_WATCH_UNREADABLE, "a saves folder could not be listed"))?;
                        let s = e.path();
                        let t = dst.join(e.file_name());
                        match link_or_none(&s)? {
                            Some(m) if m.is_dir() => {
                                if depth + 1 >= WATCH_DEPTH {
                                    return refuse(GENERIC_WATCH_TOO_DEEP, "the saves folders are nested too deep to copy");
                                }
                                b.take(0)?;
                                mk(&t)?;
                                stack.push((s, t, depth + 1));
                            }
                            Some(_) => copy_file(&s, &t, &mut b)?,
                            None => return refuse(GENERIC_WATCH_TOO_BIG, "a save entry went away while it was copied"),
                        }
                    }
                }
            }
            made.push(to);
        }
        Ok((d, made))
    }

    /// Remove the run's copy folder (plain files and empty plain folders
    /// only; any link inside refuses and leaves everything). Absent is fine.
    pub fn discard(gs_dir: &Path, run_id: &str, roots: &[PathBuf]) -> Res<()> {
        let d = dest(gs_dir, run_id, roots)?;
        let Ok(m) = std::fs::symlink_metadata(&d) else { return Ok(()) };
        if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 {
            return refuse(codes::SAVES_TARGET_REFUSED, "the saves copy folder is not a plain folder");
        }
        let (mut files, mut dirs) = (Vec::new(), vec![d.clone()]);
        let mut stack = vec![d.clone()];
        while let Some(dir) = stack.pop() {
            let rd = std::fs::read_dir(&dir).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "the saves copy folder could not be listed"))?;
            for e in rd {
                let p = e.map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "the saves copy folder could not be listed"))?.path();
                let m = std::fs::symlink_metadata(&p).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "the saves copy folder changed while it was removed"))?;
                if m.file_attributes() & ATTR_REPARSE_POINT != 0 {
                    return refuse(codes::SAVES_TARGET_REFUSED, "a link inside the saves copy folder; nothing was removed");
                }
                if m.is_dir() {
                    dirs.push(p.clone());
                    stack.push(p);
                } else {
                    files.push(p);
                }
                if files.len() + dirs.len() > 2 * crate::realwatch::WATCH_CAP {
                    return refuse(codes::SAVES_TARGET_REFUSED, "the saves copy folder holds too many entries");
                }
            }
        }
        for f in &files {
            saves_io::unlink_plain(f).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "a copied save could not be removed"))?;
        }
        dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for p in &dirs {
            saves_io::rmdir_empty(p).map_err(|_| Refusal::new(codes::SAVES_TARGET_REFUSED, "a copy folder could not be removed"))?;
        }
        Ok(())
    }
}
