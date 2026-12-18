// SPDX-License-Identifier: GPL-3.0-or-later
//! Stdout mode (live overlay numbers): the recorder writes its CSV to its
//! stdout pipe (`cmd::build_stdout`) and mbench writes `capture.csv` itself,
//! on the one thread that reads that pipe ([`Sink`], driven by `spawn`).
//!
//! The file: `<staging>\capture.csv`, the name `cmd::prepare_out` already
//! recorded with `Staging::expect_external`, so the staging folder, its
//! protected DACL, `seal_check`, the ingest, `--keep-csv` promotion and
//! `discard` treat it exactly as the recorder's own file. It is created new on
//! the first byte by `out::create_new_held_in` (create-new, never an existing
//! file or a link; the staging folder re-checked as a plain folder; SR11:
//! files are created only by `mbench_detect::out`) and held open with NO
//! sharing until the writer ends, so nothing else can open, change, delete or
//! replace it meanwhile; it is never reopened between writes. Output is
//! buffered ([`FLUSH_BYTES`] or [`FLUSH_EVERY`], whichever comes first, and at
//! the end); the handle is closed before the writer reports.
//!
//! Every byte is counted; past `cap` (the ingest's `csv::MAX_FILE_BYTES`)
//! nothing more is written, the pipe is still drained so the recorder never
//! blocks, and the capture is refused as too large. A failed write stops all
//! further writes and refuses the capture. A copy of every chunk goes to the
//! overlay's [`LiveQueue`] after the file got it; that queue never makes the
//! file wait.

use crate::cmd::CSV_NAME;
use crate::live::LiveQueue;
use mbench_detect::out;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Buffered bytes that trigger a write.
pub const FLUSH_BYTES: usize = 256 * 1024;
/// Longest time buffered bytes wait for their write (checked as bytes arrive).
pub const FLUSH_EVERY: Duration = Duration::from_secs(1);

/// What the writer did, sent back when the pipe reached its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SinkOut {
    /// Bytes read from the recorder's stdout.
    pub bytes_in: u64,
    /// Bytes written to `capture.csv`.
    pub bytes_written: u64,
    /// More than `cap` bytes arrived; the file holds the first `cap` only.
    pub overflow: bool,
    /// A write failed (or the caller gave up on the writer); the file is incomplete.
    pub write_failed: bool,
    /// The writer reached the end of the pipe and reported. `false` = it did
    /// not finish in time (filled in by the waiting side).
    pub finished: bool,
}

impl SinkOut {
    /// The capture refusal this writer result calls for, if any:
    /// `(state, exit, message)`. Too large is reported exactly as the
    /// ingest reports a file over the cap.
    pub fn refusal(&self) -> Option<(&'static str, u8, String)> {
        if !self.finished {
            return Some((WRITE_FAILED, 7, "the capture file writer did not finish in time; nothing was kept".into()));
        }
        if self.write_failed {
            return Some((WRITE_FAILED, 7, "mbench could not write PresentMon's frames to the capture file; nothing was kept".into()));
        }
        if self.overflow {
            let e = crate::ingest::IngestErr::Csv(crate::csv::CsvErr::TooLarge);
            return Some((e.code(), 5, format!("{}; nothing was kept", e.message())));
        }
        None
    }
}

/// The refusal code of a failed or unfinished writer.
pub const WRITE_FAILED: &str = "PM_CSV_WRITE_FAILED";

/// The writer of one stdout-mode capture.
#[derive(Debug)]
pub struct Sink {
    dir: PathBuf,
    cap: u64,
    tap: Option<Arc<LiveQueue>>,
    /// Set by the waiting side when it stops waiting: no further writes.
    abandon: Arc<AtomicBool>,
    buf: Vec<u8>,
    last_flush: Instant,
    /// `capture.csv`, held with no sharing from its first write to [`Sink::finish`].
    file: Option<File>,
    out: SinkOut,
}

impl Sink {
    /// `dir` = the staging folder (`capture.csv` must not exist there yet);
    /// `cap` = most bytes kept; `tap` = the overlay's queue, if any.
    pub fn new(dir: PathBuf, cap: u64, tap: Option<Arc<LiveQueue>>) -> Sink {
        Sink { dir, cap, tap, abandon: Arc::new(AtomicBool::new(false)), buf: Vec::new(), last_flush: Instant::now(), file: None, out: SinkOut::default() }
    }

    /// The flag the waiting side sets when it gives up on this writer.
    pub fn abandon_flag(&self) -> Arc<AtomicBool> {
        self.abandon.clone()
    }

    /// One chunk of the recorder's stdout.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.out.bytes_in += bytes.len() as u64;
        if !self.out.overflow && !self.out.write_failed {
            let kept = self.out.bytes_written + self.buf.len() as u64;
            if kept + bytes.len() as u64 > self.cap {
                self.out.overflow = true;
                self.buf.clear();
            } else {
                self.buf.extend_from_slice(bytes);
                if self.buf.len() >= FLUSH_BYTES || self.last_flush.elapsed() >= FLUSH_EVERY {
                    self.flush();
                }
            }
        }
        if let Some(t) = &self.tap {
            t.offer(bytes);
        }
    }

    fn flush(&mut self) {
        self.last_flush = Instant::now();
        if self.buf.is_empty() || self.out.write_failed {
            return;
        }
        if self.abandon.load(Ordering::SeqCst) {
            self.fail();
            return;
        }
        if self.file.is_none() {
            match out::create_new_held_in(&self.dir, CSV_NAME) {
                Ok(f) => self.file = Some(f),
                Err(_) => return self.fail(),
            }
        }
        match self.file.as_mut().map(|f| f.write_all(&self.buf)) {
            Some(Ok(())) => self.out.bytes_written += self.buf.len() as u64,
            _ => return self.fail(),
        }
        self.buf.clear();
    }

    /// Stop writing for good: the file (if any) is closed, the capture is refused.
    fn fail(&mut self) {
        self.out.write_failed = true;
        self.buf.clear();
        self.file = None;
    }

    /// The pipe ended: write what is buffered, close the file and report.
    pub fn finish(mut self) -> SinkOut {
        if !self.out.overflow {
            self.flush();
        }
        if let Some(f) = self.file.take() {
            if f.sync_all().is_err() {
                self.out.write_failed = true;
            }
        }
        self.out.finished = true;
        self.out
    }

    /// Tests: the file is created and held.
    #[cfg(test)]
    fn holds_file(&self) -> bool {
        self.file.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{LiveItem, QUEUE_MAX_BYTES};
    use mbench_testkit as tk;

    fn rows(n: usize) -> Vec<u8> {
        let mut s = String::from("Application,FrameType,MsBetweenPresents\r\n");
        for i in 0..n {
            s.push_str(&format!("x.exe,Application,{}.5\r\n", 10 + i % 7));
        }
        s.into_bytes()
    }

    /// The file holds exactly the bytes fed, in order, also across many
    /// small chunks and the size-triggered flushes; created only on the first byte.
    #[test]
    fn writes_every_byte_in_order_created_on_first_byte() {
        let t = tk::temp();
        let body = rows(40_000);
        let mut s = Sink::new(t.path().to_path_buf(), crate::csv::MAX_FILE_BYTES, None);
        s.feed(&[]);
        assert!(!t.path().join(CSV_NAME).exists(), "nothing before the first byte");
        for c in body.chunks(97) {
            s.feed(c);
        }
        let o = s.finish();
        assert_eq!(o, SinkOut { bytes_in: body.len() as u64, bytes_written: body.len() as u64, overflow: false, write_failed: false, finished: true });
        assert_eq!(std::fs::read(t.path().join(CSV_NAME)).unwrap(), body);
        assert_eq!(o.refusal(), None);
        // No output at all: no file (as the recorder in file mode writes none).
        let t2 = tk::temp();
        let o2 = Sink::new(t2.path().to_path_buf(), 100, None).finish();
        assert_eq!((o2.bytes_written, o2.refusal()), (0, None));
        assert!(!t2.path().join(CSV_NAME).exists());
    }

    /// The writer holds the file with no sharing from its first write to its
    /// end: a second open for read or for write fails meanwhile (also through
    /// the output module), it is never reopened, and the finished file is
    /// byte-complete and readable.
    #[test]
    fn the_file_is_held_without_sharing_until_the_writer_ends() {
        let t = tk::temp();
        let p = t.path().join(CSV_NAME);
        let body = rows(30_000);
        assert!(body.len() > 2 * FLUSH_BYTES);
        let mut s = Sink::new(t.path().to_path_buf(), crate::csv::MAX_FILE_BYTES, None);
        s.feed(&body[..FLUSH_BYTES + 10]);
        assert!(s.holds_file(), "created on the first write");
        let refused = |what: &str| {
            assert_eq!(std::fs::File::open(&p).map(|_| ()).map_err(|e| e.raw_os_error()), Err(Some(32)), "{what}: a read open is refused (sharing violation)");
            assert!(mbench_detect::fsread::open_read_shared(&p).is_err(), "{what}: a read open sharing everything is refused");
            assert!(out::append_loose_in(t.path(), CSV_NAME, b"x").is_err(), "{what}: a write open is refused");
            assert!(out::create_new_held_in(t.path(), CSV_NAME).is_err(), "{what}: a second create is refused");
        };
        refused("after the first write");
        s.feed(&body[FLUSH_BYTES + 10..]);
        refused("after more writes");
        let o = s.finish();
        assert_eq!((o.bytes_written, o.refusal()), (body.len() as u64, None));
        assert_eq!(std::fs::read(&p).unwrap(), body, "byte-complete, readable once the writer ended");
    }

    /// Size cap: past `cap` nothing more is written, the rest is still read
    /// (counted), and the capture is refused exactly as the ingest refuses a
    /// file over the cap (`PM_CSV_TOO_LARGE`, exit 5).
    #[test]
    fn size_cap_stops_writing_and_refuses_as_too_large() {
        let t = tk::temp();
        let body = rows(2_000);
        let cap = 10_000u64;
        let mut s = Sink::new(t.path().to_path_buf(), cap, None);
        for c in body.chunks(500) {
            s.feed(c);
        }
        let o = s.finish();
        assert!(o.overflow && !o.write_failed && o.finished, "{o:?}");
        assert_eq!(o.bytes_in, body.len() as u64);
        assert!(o.bytes_written <= cap, "{o:?}");
        let on_disk = std::fs::metadata(t.path().join(CSV_NAME)).map(|m| m.len()).unwrap_or(0);
        assert!(on_disk <= cap, "{on_disk}");
        let ingest = crate::ingest::IngestErr::Csv(crate::csv::CsvErr::TooLarge);
        assert_eq!(o.refusal(), Some(("PM_CSV_TOO_LARGE", 5, format!("{}; nothing was kept", ingest.message()))));
        // Exactly at the cap is fine.
        let t2 = tk::temp();
        let mut s2 = Sink::new(t2.path().to_path_buf(), body.len() as u64, None);
        s2.feed(&body);
        assert_eq!(s2.finish().refusal(), None);
    }

    /// A failing write (the file already exists, so create-new refuses; or
    /// the folder is gone) refuses the capture and never writes into the
    /// existing file. A writer the waiting side gave up on writes nothing more.
    #[test]
    fn a_failing_or_abandoned_writer_refuses_the_capture() {
        let t = tk::temp();
        tk::put(t.path(), CSV_NAME, b"planted");
        let mut s = Sink::new(t.path().to_path_buf(), 1 << 20, None);
        s.feed(&rows(10));
        let o = s.finish();
        assert!(o.write_failed && o.finished, "{o:?}");
        assert_eq!(o.refusal().map(|r| (r.0, r.1)), Some((WRITE_FAILED, 7)));
        assert_eq!(std::fs::read(t.path().join(CSV_NAME)).unwrap(), b"planted", "never written into");
        // The staging folder is not there.
        let mut s = Sink::new(t.path().join("gone"), 1 << 20, None);
        s.feed(&rows(10));
        assert!(s.finish().write_failed);
        // Abandoned before its first write.
        let t3 = tk::temp();
        let mut s = Sink::new(t3.path().to_path_buf(), 1 << 20, None);
        s.abandon_flag().store(true, Ordering::SeqCst);
        s.feed(&rows(10));
        assert!(s.finish().write_failed);
        assert!(!t3.path().join(CSV_NAME).exists());
        // Not finished (the waiting side's view).
        let stuck = SinkOut { finished: false, ..SinkOut::default() };
        assert_eq!(stuck.refusal().map(|r| (r.0, r.1)), Some((WRITE_FAILED, 7)));
    }

    /// A full overlay queue: the scored file is still complete and the
    /// overlay's copy is marked with a gap where chunks were dropped.
    #[test]
    fn a_full_overlay_queue_never_costs_the_scored_file_a_byte() {
        let t = tk::temp();
        let q = Arc::new(LiveQueue::new());
        let body = rows(400_000);
        assert!(body.len() > 2 * QUEUE_MAX_BYTES, "the body overfills the queue");
        let mut s = Sink::new(t.path().to_path_buf(), crate::csv::MAX_FILE_BYTES, Some(q.clone()));
        // Nobody drains the queue while the whole body is fed.
        for c in body.chunks(4096) {
            s.feed(c);
        }
        let o = s.finish();
        assert_eq!((o.bytes_written, o.refusal()), (body.len() as u64, None));
        assert_eq!(std::fs::read(t.path().join(CSV_NAME)).unwrap(), body, "scored file complete");
        assert!(q.dropped() > 0);
        let items = q.drain();
        let kept: usize = items.iter().map(|i| if let LiveItem::Bytes(b) = i { b.len() } else { 0 }).sum();
        assert!(kept <= QUEUE_MAX_BYTES && kept < body.len());
        assert_eq!(items.last(), Some(&LiveItem::Gap), "the dropped tail is marked");
        // The overlay's copy up to the gap is the start of the file.
        let first: Vec<u8> = items.iter().take_while(|i| matches!(i, LiveItem::Bytes(_))).flat_map(|i| if let LiveItem::Bytes(b) = i { b.clone() } else { Vec::new() }).collect();
        assert_eq!(&body[..first.len()], &first[..]);
    }
}
