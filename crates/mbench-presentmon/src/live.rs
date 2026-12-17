// SPDX-License-Identifier: GPL-3.0-or-later
//! Live HUD inputs read while a run is going: a capture CSV read as it grows
//! ([`Tail`], [`Cols`]) and a cheap whole-PC CPU / RAM sample ([`SysSampler`]).
//!
//! Nothing here starts PresentMon or changes its arguments. PresentMon 2.6.1
//! opens its CSV with `_wfopen_s(.., "w")`, which shares nothing with other
//! openers while it writes; an open that fails is reported as
//! [`TailErr::Busy`] and the caller uses another source. Every open is
//! read-only, never follows a reparse point (`fsread::open_stream`) and is
//! closed again before the call returns, so the writer is never held up.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// At most this many new bytes are read per call (the rest waits for the next).
pub const READ_CAP: u64 = 4 * 1024 * 1024;
/// A line longer than this is dropped (a CSV row is a few hundred bytes).
const MAX_LINE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailErr {
    /// The file is not there (yet).
    Missing,
    /// The file exists but cannot be opened now (held by its writer) or read.
    Busy,
}

/// Reads complete new lines of a file that another process appends to.
/// A partial last line is kept until its newline arrives; a file that got
/// shorter (a new capture in the same place) starts over from the top.
#[derive(Debug)]
pub struct Tail {
    path: PathBuf,
    pos: u64,
    partial: Vec<u8>,
    over: bool,
}

impl Tail {
    pub fn new(path: &Path) -> Tail {
        Tail { path: path.to_path_buf(), pos: 0, partial: Vec::new(), over: false }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The complete lines added since the last call (UTF-8 BOM and `\r`
    /// removed, decoded lossily).
    pub fn read_new(&mut self) -> Result<Vec<String>, TailErr> {
        let (mut f, len) = match mbench_detect::fsread::open_stream(&self.path) {
            Ok(x) => x,
            Err(mbench_detect::fsread::ReadErr::Missing) => return Err(TailErr::Missing),
            Err(_) => return Err(TailErr::Busy),
        };
        if len < self.pos {
            self.pos = 0;
            self.partial.clear();
            self.over = false;
        }
        if len == self.pos {
            return Ok(Vec::new());
        }
        f.seek(SeekFrom::Start(self.pos)).map_err(|_| TailErr::Busy)?;
        let want = (len - self.pos).min(READ_CAP);
        let mut buf = Vec::with_capacity(want as usize);
        (&mut f).take(want).read_to_end(&mut buf).map_err(|_| TailErr::Busy)?;
        drop(f);
        let start = self.pos;
        self.pos += buf.len() as u64;
        let mut out = Vec::new();
        let mut bytes: &[u8] = &buf;
        if start == 0 && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            bytes = &bytes[3..];
        }
        for &b in bytes {
            if b == b'\n' {
                if self.partial.last() == Some(&b'\r') {
                    self.partial.pop();
                }
                if !self.over {
                    out.push(String::from_utf8_lossy(&self.partial).into_owned());
                }
                self.partial.clear();
                self.over = false;
            } else if self.partial.len() < MAX_LINE {
                self.partial.push(b);
            } else {
                self.over = true;
            }
        }
        Ok(out)
    }
}

/// Column positions in a PresentMon CSV header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    between: usize,
    frame_type: Option<usize>,
    n: usize,
}

impl Cols {
    /// From the header line; `None` when `MsBetweenPresents` is missing.
    pub fn of(header: &str) -> Option<Cols> {
        let names: Vec<&str> = header.split(',').map(str::trim).collect();
        let between = names.iter().position(|c| *c == "MsBetweenPresents")?;
        let frame_type = names.iter().position(|c| *c == "FrameType");
        Some(Cols { between, frame_type, n: names.len() })
    }

    /// The time since the previous presented application frame in ms, for a
    /// data row; `None` for a generated frame (frame generation), a row of
    /// the wrong width or an odd number.
    pub fn frame_ms(&self, row: &str) -> Option<f64> {
        let f: Vec<&str> = row.split(',').collect();
        if f.len() != self.n {
            return None;
        }
        if let Some(i) = self.frame_type {
            let t = f[i].trim();
            if !(t.is_empty() || t == "-" || t.eq_ignore_ascii_case("Application")) {
                return None;
            }
        }
        f[self.between].trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0 && *v < 60_000.0)
    }
}

/// The PresentMon CSV of the capture this process is running now, if one is
/// being written: `<pm out>\.staging-<pid>-<n>\capture.csv` (the staging
/// folder name rule of `mbench_detect::out`). The highest `n` wins.
pub fn staging_csv(pm_out: &Path, pid: u32) -> Option<PathBuf> {
    let prefix = format!(".staging-{pid}-");
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(pm_out).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(n) = name.strip_prefix(&prefix).and_then(|r| r.parse::<u64>().ok()) else { continue };
        let dir = e.path();
        if !mbench_detect::fsread::is_plain_dir(&dir) {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| n > *b) {
            best = Some((n, dir.join(crate::cmd::CSV_NAME)));
        }
    }
    best.map(|(_, p)| p)
}

/// Whole-PC CPU busy share and RAM in use, from two cheap kernel32 calls
/// (`GetSystemTimes`, `GlobalMemoryStatusEx`); no PDH query, no thread.
#[derive(Debug, Default)]
pub struct SysSampler {
    last: Option<(u64, u64)>,
}

/// One whole-PC sample. `cpu_pct` needs two samples (the first is `None`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SysSample {
    pub cpu_pct: Option<f64>,
    pub ram_used_mb: Option<u64>,
    pub ram_total_mb: Option<u64>,
}

/// CPU busy percent between two `(idle, total)` time pairs.
pub fn cpu_pct(prev: (u64, u64), now: (u64, u64)) -> Option<f64> {
    let idle = now.0.checked_sub(prev.0)?;
    let total = now.1.checked_sub(prev.1)?;
    (total > 0 && idle <= total).then(|| 100.0 * (total - idle) as f64 / total as f64)
}

impl SysSampler {
    pub fn new() -> SysSampler {
        SysSampler::default()
    }

    pub fn sample(&mut self) -> SysSample {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        use windows::Win32::System::Threading::GetSystemTimes;
        let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: plain out-parameter queries of this process's view of the PC.
        let times = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_ok().then(|| (ft(idle), ft(kernel).saturating_add(ft(user))));
        let cpu = match (self.last, times) {
            (Some(p), Some(n)) => cpu_pct(p, n),
            _ => None,
        };
        if times.is_some() {
            self.last = times;
        }
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the struct is sized as the call requires.
        let mem = unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok().then_some(m);
        let mb = 1024 * 1024;
        SysSample {
            cpu_pct: cpu,
            ram_used_mb: mem.map(|m| m.ullTotalPhys.saturating_sub(m.ullAvailPhys) / mb),
            ram_total_mb: mem.map(|m| m.ullTotalPhys / mb).filter(|v| *v > 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn a_growing_file_gives_each_complete_line_once_and_keeps_the_partial_last_line() {
        let t = tk::temp();
        let p = t.path().join("capture.csv");
        let mut tail = Tail::new(&p);
        assert_eq!(tail.read_new(), Err(TailErr::Missing));
        // The file only grows between reads (rewritten with the same start).
        let mut body: Vec<u8> = b"\xEF\xBB\xBFApplication,FrameType,MsBetweenPresents\r\nx.exe,Application,10.5\r\nx.exe,Appl".to_vec();
        tk::put(t.path(), "capture.csv", &body);
        assert_eq!(tail.read_new().unwrap(), ["Application,FrameType,MsBetweenPresents", "x.exe,Application,10.5"]);
        assert_eq!(tail.read_new().unwrap(), Vec::<String>::new(), "no new bytes: nothing");
        body.extend_from_slice(b"ication,11.0\nx.exe,Intel_XEFG,5.0\n");
        tk::put(t.path(), "capture.csv", &body);
        assert_eq!(tail.read_new().unwrap(), ["x.exe,Application,11.0", "x.exe,Intel_XEFG,5.0"]);
        // An over-long line is dropped whole; the next line still arrives.
        body.extend_from_slice(&[b'z'; 5000]);
        body.extend_from_slice(b"\nok\n");
        tk::put(t.path(), "capture.csv", &body);
        assert_eq!(tail.read_new().unwrap(), ["ok"]);
        // A new, shorter file in the same place starts over.
        tk::put(t.path(), "capture.csv", b"h\n");
        assert_eq!(tail.read_new().unwrap(), ["h"]);
    }

    #[test]
    fn an_entry_that_cannot_be_opened_as_a_file_is_busy_not_an_error() {
        // PresentMon 2.6.1 holds its CSV unshared while it writes; any open
        // that fails on an existing entry reads as Busy (here: a folder).
        let t = tk::temp();
        let p = tk::mkdir(t.path(), "capture.csv");
        assert_eq!(Tail::new(&p).read_new(), Err(TailErr::Busy));
    }

    #[test]
    fn columns_pick_application_frames_from_the_pinned_header() {
        let c = Cols::of(crate::cmd::PM261_HEADER_MBENCH).expect("pinned header");
        let n = crate::cmd::PM261_HEADER_MBENCH.split(',').count();
        let row = |ft: &str, ms: &str| {
            let mut v = vec!["0"; n];
            v[8] = ft;
            v[11] = ms;
            v.join(",")
        };
        assert_eq!(c.frame_ms(&row("Application", "10.25")), Some(10.25));
        assert_eq!(c.frame_ms(&row("AMD_AFMF", "5.0")), None, "generated frames are not rendered frames");
        assert_eq!(c.frame_ms(&row("Application", "NaN")), None);
        assert_eq!(c.frame_ms(&row("Application", "-3")), None);
        assert_eq!(c.frame_ms("a,b"), None);
        assert_eq!(Cols::of("a,b,c"), None);
    }

    #[test]
    fn staging_csv_finds_this_process_newest_staging_folder_only() {
        let t = tk::temp();
        assert_eq!(staging_csv(t.path(), 42), None);
        for d in [".staging-42-1", ".staging-42-3", ".staging-7-9", "other"] {
            tk::mkdir(t.path(), d);
        }
        assert_eq!(staging_csv(t.path(), 42), Some(t.path().join(".staging-42-3").join("capture.csv")));
        assert_eq!(staging_csv(t.path(), 5), None);
    }

    #[test]
    fn cpu_share_and_ram_sample() {
        assert_eq!(cpu_pct((100, 1000), (150, 1100)), Some(50.0));
        assert_eq!(cpu_pct((100, 1000), (100, 1000)), None);
        assert_eq!(cpu_pct((200, 1000), (100, 1100)), None);
        let mut s = SysSampler::new();
        let a = s.sample();
        assert_eq!(a.cpu_pct, None, "the first sample has no CPU share yet");
        assert!(a.ram_total_mb.is_some_and(|t| t > 0) && a.ram_used_mb.is_some());
        std::thread::sleep(std::time::Duration::from_millis(30));
        let b = s.sample();
        assert!(b.cpu_pct.is_none_or(|c| (0.0..=100.0).contains(&c)));
    }
}
