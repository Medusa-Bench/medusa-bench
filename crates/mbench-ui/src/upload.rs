// SPDX-License-Identifier: GPL-3.0-or-later
//! Result upload from the share window: the plain logic. The launcher itself
//! sends nothing; it starts the online helper (`mbench-fetch.exe upload
//! --file <path>`, see `spawn::start_upload`) and reads its stdout here.
//!
//! The helper's stdout contract (`mbench_fetch.rs`, docs/SITE-API.md
//! "Launcher upload"), one line each, in this order:
//!
//! * `CODE <code> <seconds>`: `<code>` is 8 characters `[a-z2-7]`, `<seconds>` 60..=900.
//! * `APPROVED`
//! * `RESULT <n> <new|existing> https://medusabench.com/r/<26 characters [a-z2-7]>`
//! * last line `OK: <sentence>` (exit 0) or `REFUSED <CODE>: <sentence>` (exit 3).
//!
//! Every line is checked against exactly these patterns and this order. Any
//! other line, a line longer than [`MAX_LINE`], more than [`MAX_LINES`] lines
//! or anything after the last line ends the attempt. Nothing the helper
//! prints is shown or kept except the validated code, the validated result
//! address and the refusal code (shown as the launcher's own sentence).
//!
//! 0.1.5: the reason the site refuses a part is a closed code too (`UPLOAD_CONFLICT_*`,
//! one per reason), never the helper's words. An older helper prints `UPLOAD_REJECTED`
//! for all of them and still works; a code this launcher does not know gets a general
//! sentence. `testdata/helper-upload-conflict.txt` is the helper's real output for each
//! reason (its own test keeps the file current); [`tests`] feeds it through the reader.

use std::io::Read;
use std::sync::Mutex;

/// Environment switch: any value other than empty or `0` turns uploads off
/// (the same rule as the helper's).
pub const NO_UPLOAD_ENV: &str = "MBENCH_NO_UPLOAD";

/// The only site results go to, and the two address forms the launcher opens.
const DEVICE_PREFIX: &str = "https://medusabench.com/device?code=";
const RESULT_PREFIX: &str = "https://medusabench.com/r/";

/// The longest helper line read (the longest refusal sentence is about 220 bytes).
pub const MAX_LINE: usize = 512;
/// The helper's file cap (`UPLOAD_MAX_FILES` in `mbench_fetch.rs`, 6 since 0.1.1).
pub const HELPER_MAX_FILES: usize = 6;
/// The longest stdout the contract allows: one `RESULT` line per file plus `CODE`,
/// `APPROVED` and the last line.
pub const MAX_LINES: usize = HELPER_MAX_FILES + 3;

/// After a contract break while approved, the most output still read (and dropped).
pub const DRAIN_MAX: usize = 1 << 20;

/// Shown instead of the upload button when [`NO_UPLOAD_ENV`] is set.
pub const OPTED_OUT_TEXT: &str = "Uploads are turned off on this PC (MBENCH_NO_UPLOAD).";

fn opted_out_from(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_some_and(|v| !v.is_empty() && v != std::ffi::OsStr::new("0"))
}

/// Whether uploads are turned off on this PC.
pub fn opted_out() -> bool {
    opted_out_from(std::env::var_os(NO_UPLOAD_ENV).as_deref())
}

fn is_b32(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// An approval code: exactly 8 characters from `[a-z2-7]`.
pub fn code_ok(code: &str) -> bool {
    is_b32(code, 8)
}

/// The approval address for a code that passes [`code_ok`]; nothing else.
pub fn device_url(code: &str) -> Option<String> {
    code_ok(code).then(|| format!("{DEVICE_PREFIX}{code}"))
}

/// A result address exactly as the helper prints it:
/// `https://medusabench.com/r/` and 26 characters from `[a-z2-7]`.
pub fn result_url_ok(url: &str) -> bool {
    url.strip_prefix(RESULT_PREFIX).is_some_and(|id| is_b32(id, 26))
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// `OK:` and exit code 0.
    Ok,
    /// `REFUSED <CODE>:` and exit code 3; the code passed [`refusal_code_ok`].
    Refused(String),
    /// The helper broke the contract; the text is one of this module's fixed sentences.
    Broken(&'static str),
    /// The person pressed Cancel and the helper was stopped.
    Cancelled,
    /// The helper ran past the launcher's bound and was stopped.
    TimedOut,
    /// Nothing was started (fixed launcher sentence).
    NotStarted(String),
}

/// One published result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// Passed [`result_url_ok`].
    pub url: String,
    /// The site already held these exact bytes.
    pub existing: bool,
}

/// What the helper has said so far (written by the reader thread, read by the window).
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// The approval code (passed [`code_ok`]) and its lifetime in seconds.
    pub code: Option<(String, u32)>,
    /// When the code line arrived (the time left counts down from here).
    pub code_at: Option<std::time::Instant>,
    pub approved: bool,
    /// Approved, and past the launcher's bound: the helper is left to finish.
    pub overdue: bool,
    pub results: Vec<Published>,
    /// 0.1.4: the files this upload sends (one per part of the benchmark; 0 reads as 1):
    /// the helper prints one `RESULT` line per file, and `OK` only after all of them.
    pub files: usize,
    /// The last line seen (`OK` or `REFUSED`), or a contract break.
    pub end: Option<End>,
    /// The helper has exited and the end is final.
    pub done: bool,
    lines: usize,
    /// The stdout reader has finished.
    pub reader_done: bool,
}

pub const BROKEN_TEXT: &str = "The online helper sent an answer this launcher does not understand, so the upload was stopped.";
pub const BROKEN_LONG_TEXT: &str = "The online helper sent more output than an upload can produce, so the upload was stopped.";
pub const BROKEN_EXIT_TEXT: &str = "The online helper stopped without finishing the upload.";

/// A refusal code as the helper prints it: upper case letters, digits and `_`.
pub fn refusal_code_ok(c: &str) -> bool {
    (1..=40).contains(&c.len()) && c.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) && c.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

impl Progress {
    /// A new attempt that sends `files` share files (one per part).
    pub fn expecting(files: usize) -> Progress {
        Progress { files, ..Progress::default() }
    }

    /// The `RESULT` lines this attempt expects (at least one).
    pub fn want(&self) -> usize {
        self.files.max(1)
    }

    /// Every file is on the website (all `RESULT` lines are in).
    pub fn all_in(&self) -> bool {
        self.results.len() == self.want()
    }

    /// The result to show and open: the first part's address. The website opens the
    /// whole benchmark from any of its parts, so one link stands for all of them.
    pub fn link(&self) -> Option<&Published> {
        self.results.first()
    }

    /// A finished attempt that never started a helper (`text` is the launcher's own sentence).
    pub fn not_started(text: &str) -> Progress {
        Progress { end: Some(End::NotStarted(text.to_string())), done: true, reader_done: true, ..Progress::default() }
    }

    fn brake(&mut self, why: &'static str) {
        if !matches!(self.end, Some(End::Broken(_))) {
            self.end = Some(End::Broken(why));
        }
    }

    /// Whether the helper broke the contract (the caller stops it).
    pub fn broken(&self) -> bool {
        matches!(self.end, Some(End::Broken(_)))
    }

    /// Feed one stdout line (without its line end). `false` once the attempt
    /// has ended by a contract break; the reader then stops reading.
    pub fn feed(&mut self, line: &[u8]) -> bool {
        if self.broken() {
            return false;
        }
        self.lines += 1;
        if self.lines > MAX_LINES {
            self.brake(BROKEN_LONG_TEXT);
            return false;
        }
        if line.len() > MAX_LINE {
            self.brake(BROKEN_LONG_TEXT);
            return false;
        }
        if self.end.is_some() || !line.iter().all(|b| (0x20..=0x7e).contains(b)) {
            self.brake(BROKEN_TEXT);
            return false;
        }
        // Printable ASCII only, so this cannot fail.
        let Ok(l) = std::str::from_utf8(line) else {
            self.brake(BROKEN_TEXT);
            return false;
        };
        if self.take(l) {
            true
        } else {
            self.brake(BROKEN_TEXT);
            false
        }
    }

    /// One printable line in contract order; `false` if it does not fit.
    fn take(&mut self, l: &str) -> bool {
        if let Some(rest) = l.strip_prefix("REFUSED ") {
            let Some((code, text)) = rest.split_once(": ") else { return false };
            if !refusal_code_ok(code) || text.trim().is_empty() {
                return false;
            }
            self.end = Some(End::Refused(code.to_string()));
            return true;
        }
        if let Some(text) = l.strip_prefix("OK: ") {
            if text.trim().is_empty() || !self.approved || !self.all_in() {
                return false;
            }
            self.end = Some(End::Ok);
            return true;
        }
        let parts: Vec<&str> = l.split(' ').collect();
        match parts.as_slice() {
            ["CODE", code, secs] if self.code.is_none() && !self.approved => {
                if !code_ok(code) || secs.is_empty() || secs.len() > 3 || !secs.bytes().all(|b| b.is_ascii_digit()) {
                    return false;
                }
                let Ok(s) = secs.parse::<u32>() else { return false };
                if !(60..=900).contains(&s) {
                    return false;
                }
                self.code = Some((code.to_string(), s));
                self.code_at = Some(std::time::Instant::now());
                true
            }
            ["APPROVED"] if self.code.is_some() && !self.approved => {
                self.approved = true;
                true
            }
            ["RESULT", n, kind, url] if self.approved => {
                let next = self.results.len() + 1;
                if *n != next.to_string() || next > self.want() || !result_url_ok(url) {
                    return false;
                }
                let existing = match *kind {
                    "new" => false,
                    "existing" => true,
                    _ => return false,
                };
                self.results.push(Published { url: url.to_string(), existing });
                true
            }
            _ => false,
        }
    }

    /// Seconds left on the approval code (0 once it has run out).
    pub fn secs_left(&self, now: std::time::Instant) -> u64 {
        match (&self.code, self.code_at) {
            (Some((_, s)), Some(at)) => u64::from(*s).saturating_sub(now.saturating_duration_since(at).as_secs()),
            _ => 0,
        }
    }

    /// The final word once the helper is gone. `exit` is its exit code
    /// (`None` when it could not be read).
    pub fn finish(&mut self, how: Finish, exit: Option<i32>) {
        if self.done {
            return;
        }
        match how {
            Finish::Cancelled if !matches!(self.end, Some(End::Ok | End::Refused(_))) && !self.broken() => self.end = Some(End::Cancelled),
            Finish::TimedOut if !self.broken() => self.end = Some(End::TimedOut),
            Finish::Exited => match (&self.end, exit) {
                (Some(End::Ok), Some(0)) | (Some(End::Refused(_)), Some(3)) | (Some(End::Broken(_)), _) => {}
                _ => self.end = Some(End::Broken(BROKEN_EXIT_TEXT)),
            },
            _ => {}
        }
        self.done = true;
    }
}

/// Tests: the progress after `lines`; `exit` finishes it with that exit code.
#[cfg(test)]
pub(crate) fn progress_of(lines: &[&str], exit: Option<i32>) -> Progress {
    let mut p = Progress::default();
    for l in lines {
        p.feed(l.as_bytes());
    }
    p.reader_done = true;
    if let Some(c) = exit {
        p.finish(Finish::Exited, Some(c));
    }
    p
}

/// How the helper process went away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Exited,
    Cancelled,
    TimedOut,
}

/// Read the helper's stdout into `p`, line by line, until it closes or the
/// contract breaks. A line is cut at the first `\n` (a trailing `\r` is
/// dropped); bytes past [`MAX_LINE`] are not kept, the line is refused.
pub fn read_answer<R: Read>(mut r: R, p: &Mutex<Progress>) {
    let mut buf = [0u8; 1024];
    let mut cur: Vec<u8> = Vec::with_capacity(MAX_LINE + 1);
    let mut over = false;
    let feed = |line: &[u8], over: bool| -> bool {
        let Ok(mut g) = p.lock() else { return false };
        if over {
            // Too long: refused without keeping the bytes.
            g.feed(&[b'x'; MAX_LINE + 1])
        } else {
            g.feed(line)
        }
    };
    let mut draining = false;
    let mut drained = 0usize;
    'read: loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if draining {
            drained += n;
            if drained > DRAIN_MAX {
                break;
            }
            continue;
        }
        for &b in &buf[..n] {
            if b == b'\n' {
                if cur.last() == Some(&b'\r') {
                    cur.pop();
                }
                if !draining && !feed(&cur, over) {
                    // Approved: the helper is sending. Keep emptying the pipe
                    // (never parsed) so it is not stopped by a full or closed
                    // pipe before it saves the delete key.
                    if !p.lock().is_ok_and(|g| g.approved) {
                        break 'read;
                    }
                    draining = true;
                }
                cur.clear();
                over = false;
            } else if cur.len() <= MAX_LINE {
                cur.push(b);
            } else {
                over = true;
            }
        }
    }
    if !draining && (!cur.is_empty() || over) {
        let _ = feed(&cur, over);
    }
    if let Ok(mut g) = p.lock() {
        g.reader_done = true;
    }
}

/// The launcher's own sentence for each refusal code of the helper.
pub fn refusal_text(code: &str) -> &'static str {
    match code {
        "UPLOAD_DISABLED" => "Uploading is turned off on this PC. Nothing was sent.",
        "FETCH_USAGE" => "The launcher and its online helper do not match. Reinstall Medusa Bench and try again. Nothing was sent.",
        "UPLOAD_FILE_INVALID" => "The share file is not a plain file in your results folder, so nothing was sent.",
        "UPLOAD_FILE_TOO_LARGE" => "The share file is larger than the website accepts, so nothing was sent.",
        "UPLOAD_NOT_A_RESULT" => "The share file is not a Medusa Bench result, so nothing was sent.",
        "UPLOAD_PARTIAL" => "A part of this run did not measure every scored scene, so nothing was sent. Run the test again to get a result you can upload.",
        "UPLOAD_NOT_VALID" => "A part of this run is not a valid run (a check left out a scored scene, or its numbers did not pass the share check), so nothing was sent. Run the test again to get a result you can upload.",
        "UPLOAD_PRIVACY" => "The share file holds this PC's user or computer name, so nothing was sent.",
        "UPLOAD_SAME_FILE" => "The same result was given twice, so nothing was sent.",
        "UPLOAD_TOKEN_FOLDER" => "The folder that keeps your delete keys is missing or not protected, so nothing was sent. Remove the upload-tokens folder in your Medusa Bench data folder and try again.",
        "UPLOAD_NETWORK" => "The connection to medusabench.com failed. Check your internet connection and try again.",
        "UPLOAD_SESSION_FAILED" => "medusabench.com could not start an upload. Nothing was sent; try again later.",
        "UPLOAD_RATE_LIMITED" => "medusabench.com is receiving too many uploads from this connection. Wait a minute and try again.",
        "UPLOAD_BAD_ANSWER" => "medusabench.com sent an answer this version does not accept, so nothing more was sent.",
        "UPLOAD_REDIRECT" => "medusabench.com answered with a redirect, which is refused, so nothing more was sent.",
        "UPLOAD_SESSION_LOST" => "The website no longer knows this approval. Upload again to get a new code.",
        "UPLOAD_EXPIRED" => "The approval code expired. Upload again to get a new code.",
        "UPLOAD_TIMEOUT" => "Nobody approved the upload in time. Nothing was sent.",
        "UPLOAD_REJECTED" => "medusabench.com refused the file it was sent, so nothing more was sent.",
        "UPLOAD_TOKEN_NOT_SAVED" => "The upload reached medusabench.com, but a delete key could not be saved on this PC, so only the site owner can remove it.",
        // 0.1.5: a part that cannot join its benchmark on the site, one sentence per reason.
        "UPLOAD_CONFLICT_TEST" => "This part belongs to a different test than the benchmark already on the site, so the site will not add it to that benchmark.",
        "UPLOAD_CONFLICT_PART_COUNT" => "The benchmark on the site has a different number of parts than this one, so the site will not add this part to it.",
        "UPLOAD_CONFLICT_PACK" => "This part's scenes do not belong to this benchmark, or the site already has a part with the same scenes, so it was not added.",
        "UPLOAD_CONFLICT_PART" => "The site already holds a different file for this part of the benchmark, so it was not added.",
        "UPLOAD_CONFLICT_SETUP" => "The parts were measured with different settings or on different hardware, so the site will not join them into one benchmark.",
        "UPLOAD_CONFLICT_FULL" => "The benchmark on the site already has all its parts, so this part was not added.",
        "UPLOAD_CONFLICT_EXPIRED" => "The rest of this benchmark went to the site too long ago, so the site no longer adds parts to it.",
        c if c == "UPLOAD_CONFLICT" || c.starts_with("UPLOAD_CONFLICT_") => CONFLICT_TEXT,
        _ => "The upload was refused. Nothing more was sent.",
    }
}

/// 0.1.5: a part that cannot join its benchmark, for a reason this launcher has no own sentence for.
pub const CONFLICT_TEXT: &str = "The site would not add this part to the rest of this benchmark.";

/// 0.1.5: the refusal line under the result link: the launcher's sentence, and for a
/// benchmark of several parts the part the site refused (the first one not sent).
///
/// 0.1.6: every refusal after the approval names its part (the helper only refuses then
/// while sending one part, or right after it saved one part's key); before the approval no
/// part is involved and none is named. A lost connection says which parts are not on the site.
pub fn refusal_line(code: &str, p: &Progress) -> String {
    let t = refusal_text(code);
    if p.want() <= 1 || !p.approved || p.all_in() {
        return t.to_string();
    }
    let (k, n) = (p.results.len(), p.want());
    match code {
        "UPLOAD_NETWORK" => {
            let were = if n - k == 1 { "was" } else { "were" };
            let next = if k > 0 { "then press Upload the rest" } else { "then try again" };
            format!("{} {were} not sent: no connection to medusabench.com. Check your internet connection, {next}.", parts_words(k + 1, n))
        }
        // The delete key of the part whose result line came last could not be saved.
        "UPLOAD_TOKEN_NOT_SAVED" if k > 0 => format!("Part {k}: {t}"),
        "UPLOAD_TOKEN_NOT_SAVED" => t.to_string(),
        _ => format!("Part {}: {t}", k + 1),
    }
}

/// Every refusal code the helper prints for `upload` (docs/SITE-API.md).
pub const REFUSAL_CODES: [&str; 28] = [
    "FETCH_USAGE",
    "UPLOAD_DISABLED",
    "UPLOAD_FILE_INVALID",
    "UPLOAD_FILE_TOO_LARGE",
    "UPLOAD_NOT_A_RESULT",
    "UPLOAD_PARTIAL",
    "UPLOAD_NOT_VALID",
    "UPLOAD_PRIVACY",
    "UPLOAD_SAME_FILE",
    "UPLOAD_TOKEN_FOLDER",
    "UPLOAD_NETWORK",
    "UPLOAD_SESSION_FAILED",
    "UPLOAD_RATE_LIMITED",
    "UPLOAD_BAD_ANSWER",
    "UPLOAD_REDIRECT",
    "UPLOAD_SESSION_LOST",
    "UPLOAD_EXPIRED",
    "UPLOAD_TIMEOUT",
    "UPLOAD_REJECTED",
    "UPLOAD_TOKEN_NOT_SAVED",
    "UPLOAD_CONFLICT_TEST",
    "UPLOAD_CONFLICT_PART_COUNT",
    "UPLOAD_CONFLICT_PACK",
    "UPLOAD_CONFLICT_PART",
    "UPLOAD_CONFLICT_SETUP",
    "UPLOAD_CONFLICT_FULL",
    "UPLOAD_CONFLICT_EXPIRED",
    "UPLOAD_CONFLICT",
];

/// 0.1.4: what one upload is, in words: one benchmark is one result, however many
/// parts it has ("1 benchmark (4 parts)"; one part: "1 result").
pub fn benchmark_words(parts: usize) -> String {
    if parts > 1 {
        format!("1 benchmark ({parts} parts)")
    } else {
        "1 result".into()
    }
}

/// The consent's first line: exactly what the upload sends, from the same list the
/// upload is started from. 0.1.4: a benchmark of several parts is one result (one
/// file per part, named), never counted as several runs.
pub fn consent_sent_line(parts: &[String]) -> String {
    const WHAT: &str = "scores, frame statistics, graphics card and driver, settings";
    const NOT: &str = "No user name and no folder paths.";
    match parts {
        [] | [_] => format!("What is sent: 1 result file ({WHAT}). {NOT}"),
        _ => format!("What is sent: 1 benchmark with {} parts ({}), one file per part, each with {WHAT}. {NOT}", parts.len(), parts.join(", ")),
    }
}

/// The consent's heading for an upload of `n` parts (one benchmark either way).
pub fn consent_title(n: usize) -> String {
    if n > 1 {
        format!("Upload this benchmark ({n} parts) to medusabench.com?")
    } else {
        "Upload this result to medusabench.com?".into()
    }
}

/// 0.1.5: the helper is done and some, not all, parts of the benchmark are on the site
/// (a refused part, a delete key not saved, a lost connection after the first part).
pub fn partial(p: &Progress) -> bool {
    p.done && !p.results.is_empty() && !p.all_in()
}

/// "Part 3", "Parts 2 and 3", "Parts 2, 3 and 4" for parts `from..=to` (1-based).
fn parts_words(from: usize, to: usize) -> String {
    let n: Vec<String> = (from..=to).map(|i| i.to_string()).collect();
    match n.as_slice() {
        [one] => format!("Part {one}"),
        [rest @ .., last] => format!("Parts {} and {last}", rest.join(", ")),
        [] => String::new(),
    }
}

/// The colour role of [`published_head`]: success only when every part is on the site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Plain,
}

pub fn published_tone(p: &Progress) -> Tone {
    if partial(p) {
        Tone::Warn
    } else if p.done && p.all_in() {
        Tone::Ok
    } else {
        Tone::Plain
    }
}

/// Under [`partial`]: "Upload the rest" sends the same files again; the site answers the
/// parts it already holds with that result, so they are not stored twice.
pub const UPLOAD_REST_NOTE: &str = "Upload the rest sends the whole benchmark again. Parts already on the site are not sent twice.";

/// 0.1.4: the line over the result link while and after the upload runs: one benchmark,
/// one result, whatever the part count. 0.1.5: never "Uploading" once the helper is done;
/// a benchmark that is only partly on the site says which parts are missing and what that means.
pub fn published_head(p: &Progress) -> String {
    let n = p.want();
    let k = p.results.len();
    if k > 0 && p.results.iter().all(|r| r.existing) && p.all_in() {
        return "Already on the website".into();
    }
    if p.all_in() && p.done {
        return if n > 1 { format!("Uploaded: {}. It is public on medusabench.com.", benchmark_words(n)) } else { "Uploaded. The result is public on medusabench.com.".into() };
    }
    if partial(p) {
        let is = if k == 1 { "is" } else { "are" };
        let were = if n - k == 1 { "was" } else { "were" };
        return format!("{k} of {n} parts {is} on medusabench.com. {} {were} not sent, so the site shows this benchmark as incomplete and does not rank it.", parts_words(k + 1, n));
    }
    if n > 1 {
        format!("Uploading {}: {k} of {n} parts sent.", benchmark_words(n))
    } else {
        "Uploading to medusabench.com".into()
    }
}

/// The rest of the consent text shown before every first upload in a share
/// window, under [`consent_sent_line`].
pub const CONSENT_LINES: [&str; 4] = [
    "The file also lists your processor model and thread count, memory size, Windows build, game version and a hash of the game program, runtime version, and a rough range of how far your save is.",
    "The result becomes public on medusabench.com.",
    "The launcher's online helper (mbench-fetch.exe) contacts medusabench.com. You approve the upload in your browser with a short code.",
    "You can remove it later: its delete key stays on this PC.",
];

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const ID: &str = "abcdefghijklmnopqrstuvwxyz";

    fn run(lines: &[&str]) -> Progress {
        run_n(lines, 1)
    }

    fn run_n(lines: &[&str], files: usize) -> Progress {
        let text: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
        let m = Mutex::new(Progress::expecting(files));
        read_answer(text.as_bytes(), &m);
        m.into_inner().unwrap()
    }

    /// 0.1.4 fault: a benchmark of four parts sends four files and the helper prints
    /// four RESULT lines; the reader expected one and called the second a broken answer.
    /// It now takes one line per file sent, in order, and `OK` only after all of them.
    #[test]
    fn a_benchmark_of_several_parts_is_one_upload_with_one_link() {
        let u = |c: char| format!("https://medusabench.com/r/{}", c.to_string().repeat(26));
        let (a, b, c, d) = (u('a'), u('b'), u('c'), u('d'));
        let lines = ["CODE abcd2345 600".to_string(), "APPROVED".into(), format!("RESULT 1 new {a}"), format!("RESULT 2 new {b}"), format!("RESULT 3 existing {c}"), format!("RESULT 4 new {d}"), "OK: 4 results are shared on medusabench.com.".into()];
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut p = run_n(&refs, 4);
        assert_eq!(p.end, Some(End::Ok));
        assert_eq!(p.results.len(), 4);
        assert_eq!(p.link().map(|r| r.url.as_str()), Some(a.as_str()), "the first part's link stands for the benchmark");
        p.finish(Finish::Exited, Some(0));
        assert_eq!(published_head(&p), "Uploaded: 1 benchmark (4 parts). It is public on medusabench.com.");
        // While sending: how many parts are in.
        let mut q = run_n(&refs[..4], 4);
        q.done = false;
        assert_eq!(published_head(&q), "Uploading 1 benchmark (4 parts): 2 of 4 parts sent.");
        // OK before every part is in, or one RESULT too many, breaks the contract.
        assert!(run_n(&[refs[0], refs[1], refs[2], refs[6]], 4).broken());
        assert!(run_n(&refs[..6], 3).broken());
        assert!(run_n(&[refs[0], refs[1], refs[3]], 4).broken(), "out of order");
        // Every part already there.
        let all: Vec<String> = (1..=2).map(|n| format!("RESULT {n} existing {}", u('e'))).collect();
        let mut e = run_n(&[refs[0], refs[1], &all[0], &all[1], "OK: done."], 2);
        e.finish(Finish::Exited, Some(0));
        assert_eq!(published_head(&e), "Already on the website");
        // One part, as before.
        let mut one = run(&[refs[0], refs[1], refs[2], "OK: 1 result is shared."]);
        one.finish(Finish::Exited, Some(0));
        assert_eq!(published_head(&one), "Uploaded. The result is public on medusabench.com.");
        assert_eq!(Progress::default().want(), 1);
    }

    /// 0.1.5 fault: the site refused part 2 of a benchmark and the window said only
    /// "medusabench.com refused this result." under a green "Uploading ... 1 of 3 parts sent."
    /// The helper's real output for each reason (kept current by the helper's own test) is fed
    /// through the reader here: each reason shows its own sentence, and the head says which
    /// parts are missing, in the warning colour, never "Uploading" once the helper is done.
    #[test]
    fn a_refused_part_shows_its_reason_and_the_partial_state() {
        let fixture = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/helper-upload-conflict.txt")).unwrap();
        let want = [
            ("test", "UPLOAD_CONFLICT_TEST"),
            ("part_count", "UPLOAD_CONFLICT_PART_COUNT"),
            ("pack", "UPLOAD_CONFLICT_PACK"),
            ("part", "UPLOAD_CONFLICT_PART"),
            ("setup", "UPLOAD_CONFLICT_SETUP"),
            ("full", "UPLOAD_CONFLICT_FULL"),
            ("expired", "UPLOAD_CONFLICT_EXPIRED"),
            ("something_new", "UPLOAD_CONFLICT"),
        ];
        let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
        for l in fixture.lines().filter(|l| !l.starts_with('#')) {
            if let Some(r) = l.strip_prefix("reason ") {
                blocks.push((r.to_string(), Vec::new()));
            } else if l != "end" {
                blocks.last_mut().unwrap().1.push(l.to_string());
            }
        }
        assert_eq!(blocks.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), want.map(|w| w.0).to_vec());
        let mut seen = std::collections::HashSet::new();
        for ((reason, lines), (_, code)) in blocks.iter().zip(want) {
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            let mut p = run_n(&refs, 3);
            p.finish(Finish::Exited, Some(3));
            assert_eq!(p.end, Some(End::Refused(code.to_string())), "{reason}");
            let shown = refusal_line(code, &p);
            assert!(shown.starts_with("Part 2: ") && shown.ends_with(refusal_text(code)), "{reason}: {shown}");
            assert!(!shown.contains("site could not add"), "{reason}: the helper's words are never shown");
            assert_ne!(refusal_text(code), refusal_text("UPLOAD_REJECTED"), "{reason}: the reason reaches the screen");
            assert!(seen.insert(refusal_text(code)), "{reason}: its own sentence");
            assert!(partial(&p) && published_tone(&p) == Tone::Warn);
            assert_eq!(published_head(&p), "1 of 3 parts is on medusabench.com. Parts 2 and 3 were not sent, so the site shows this benchmark as incomplete and does not rank it.");
        }
        assert_eq!(refusal_text("UPLOAD_CONFLICT_NEWER"), CONFLICT_TEXT, "a newer helper's reason: the general sentence for a part that cannot join");
        assert_eq!(refusal_text("UPLOAD_CONFLICT"), CONFLICT_TEXT);
        // An older helper (no reason code) still works: the general refusal, the partial head.
        let old = ["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new https://medusabench.com/r/{ID}"), "REFUSED UPLOAD_REJECTED: The site could not add this part to its benchmark (the parts do not match)."];
        let mut p = run_n(&old, 3);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(p.end, Some(End::Refused("UPLOAD_REJECTED".into())));
        assert_eq!(refusal_line("UPLOAD_REJECTED", &p), format!("Part 2: {}", refusal_text("UPLOAD_REJECTED")));
        assert!(partial(&p));
        // The same benchmark while the helper still sends: plain, never a warning.
        let mut q = run_n(&old[..3], 3);
        assert!(!partial(&q) && published_tone(&q) == Tone::Plain);
        assert_eq!(published_head(&q), "Uploading 1 benchmark (3 parts): 1 of 3 parts sent.");
        // A lost connection after two of four parts, and a delete key not saved after one of two.
        q = run_n(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new https://medusabench.com/r/{ID}"), &format!("RESULT 2 existing https://medusabench.com/r/{ID}"), "REFUSED UPLOAD_NETWORK: x."], 4);
        q.finish(Finish::Exited, Some(3));
        assert_eq!(published_head(&q), "2 of 4 parts are on medusabench.com. Parts 3 and 4 were not sent, so the site shows this benchmark as incomplete and does not rank it.");
        // 0.1.6: a lost connection says which parts are not on the site (it used to give only the general sentence).
        assert_eq!(refusal_line("UPLOAD_NETWORK", &q), "Parts 3 and 4 were not sent: no connection to medusabench.com. Check your internet connection, then press Upload the rest.");
        q = run_n(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new https://medusabench.com/r/{ID}"), "REFUSED UPLOAD_TOKEN_NOT_SAVED: x."], 2);
        q.finish(Finish::Exited, Some(3));
        assert_eq!(published_head(&q), "1 of 2 parts is on medusabench.com. Part 2 was not sent, so the site shows this benchmark as incomplete and does not rank it.");
        // 0.1.6: the key that was not saved is part 1's (its result line came last).
        assert_eq!(refusal_line("UPLOAD_TOKEN_NOT_SAVED", &q), format!("Part 1: {}", refusal_text("UPLOAD_TOKEN_NOT_SAVED")));
        assert_eq!(parts_words(2, 4), "Parts 2, 3 and 4");
        // Every part in, then a refusal (a delete key not saved on the last part): uploaded, green.
        q = run_n(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new https://medusabench.com/r/{ID}"), "REFUSED UPLOAD_TOKEN_NOT_SAVED: x."], 1);
        q.finish(Finish::Exited, Some(3));
        assert!(!partial(&q) && published_tone(&q) == Tone::Ok);
        assert_eq!(published_head(&q), "Uploaded. The result is public on medusabench.com.");
    }

    /// 0.1.6: a refusal after the approval names its part; before the approval, or for a
    /// one-part upload, no part is named.
    #[test]
    fn refusals_after_the_approval_name_their_part_and_none_before() {
        let r1 = format!("RESULT 1 new https://medusabench.com/r/{ID}");
        for code in ["UPLOAD_EXPIRED", "UPLOAD_RATE_LIMITED", "UPLOAD_REDIRECT", "UPLOAD_BAD_ANSWER", "UPLOAD_REJECTED", "UPLOAD_CONFLICT_PART"] {
            let last = format!("REFUSED {code}: x.");
            let mut p = run_n(&["CODE abcd2345 600", "APPROVED", &r1, &last], 3);
            p.finish(Finish::Exited, Some(3));
            assert_eq!(refusal_line(code, &p), format!("Part 2: {}", refusal_text(code)), "{code}");
            // The first part refused right after the approval: part 1.
            let mut p = run_n(&["CODE abcd2345 600", "APPROVED", &last], 3);
            p.finish(Finish::Exited, Some(3));
            assert_eq!(refusal_line(code, &p), format!("Part 1: {}", refusal_text(code)), "{code}");
            // Before the approval no part is involved.
            let mut p = run_n(&["CODE abcd2345 600", &last], 3);
            p.finish(Finish::Exited, Some(3));
            assert_eq!(refusal_line(code, &p), refusal_text(code), "{code}");
            // One part: nothing to name.
            let mut p = run_n(&["CODE abcd2345 600", "APPROVED", &last], 1);
            p.finish(Finish::Exited, Some(3));
            assert_eq!(refusal_line(code, &p), refusal_text(code), "{code}");
        }
        // A lost connection while sending part 1 of 2: no "Upload the rest" there, so "try again".
        let mut p = run_n(&["CODE abcd2345 600", "APPROVED", "REFUSED UPLOAD_NETWORK: x."], 2);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(refusal_line("UPLOAD_NETWORK", &p), "Parts 1 and 2 were not sent: no connection to medusabench.com. Check your internet connection, then try again.");
        let mut p = run_n(&["CODE abcd2345 600", "APPROVED", &r1, "REFUSED UPLOAD_NETWORK: x."], 2);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(refusal_line("UPLOAD_NETWORK", &p), "Part 2 was not sent: no connection to medusabench.com. Check your internet connection, then press Upload the rest.");
        // While waiting for the approval the network sentence stays general.
        let mut p = run_n(&["CODE abcd2345 600", "REFUSED UPLOAD_NETWORK: x."], 2);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(refusal_line("UPLOAD_NETWORK", &p), refusal_text("UPLOAD_NETWORK"));
    }

    #[test]
    fn opt_out_matches_the_helper_rule() {
        assert!(opted_out_from(Some("1".as_ref())));
        assert!(opted_out_from(Some("yes".as_ref())));
        assert!(!opted_out_from(Some("0".as_ref())));
        assert!(!opted_out_from(Some("".as_ref())));
        assert!(!opted_out_from(None));
    }

    #[test]
    fn only_the_two_fixed_address_forms_pass() {
        assert_eq!(device_url("abcd2345").as_deref(), Some("https://medusabench.com/device?code=abcd2345"));
        for bad in ["", "abcd234", "abcd23456", "ABCD2345", "abcd2341", "abcd 234", "abcd234&", "abcd234/", "abcd23\u{e9}"] {
            assert!(device_url(bad).is_none(), "{bad:?}");
        }
        assert!(result_url_ok(&format!("https://medusabench.com/r/{ID}")));
        for bad in [
            format!("http://medusabench.com/r/{ID}"),
            format!("https://medusabench.com/r/{ID}x"),
            format!("https://medusabench.com/r/{}", &ID[..25]),
            format!("https://medusabench.com.evil.example/r/{ID}"),
            format!("https://evil.example/r/{ID}"),
            format!("https://medusabench.com/r/{}", ID.to_uppercase()),
            format!("https://medusabench.com/r/{ID}?x=1"),
            format!("https://medusabench.com/r/../{}", &ID[..23]),
            format!("https://medusabench.com/device?code={}", &ID[..8]),
        ] {
            assert!(!result_url_ok(&bad), "{bad}");
        }
    }

    #[test]
    fn happy_path_and_existing_result() {
        let url = format!("https://medusabench.com/r/{ID}");
        for (kind, existing) in [("new", false), ("existing", true)] {
            let p = run(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 {kind} {url}"), "OK: 1 result is shared on medusabench.com."]);
            assert_eq!(p.code, Some(("abcd2345".to_string(), 600)));
            assert!(p.approved && p.reader_done);
            assert_eq!(p.results, vec![Published { url: url.clone(), existing }]);
            assert_eq!(p.end, Some(End::Ok));
            let mut q = p.clone();
            q.finish(Finish::Exited, Some(0));
            assert_eq!(q.end, Some(End::Ok));
            let mut q = p.clone();
            q.finish(Finish::Exited, Some(3));
            assert_eq!(q.end, Some(End::Broken(BROKEN_EXIT_TEXT)), "OK with a refusal exit code");
        }
    }

    #[test]
    fn every_refusal_code_has_its_own_plain_sentence_and_published_links_stay() {
        let mut seen = std::collections::HashSet::new();
        for c in REFUSAL_CODES {
            let p = run(&["CODE abcd2345 600", &format!("REFUSED {c}: helper text that is never shown.")]);
            assert_eq!(p.end, Some(End::Refused(c.to_string())));
            let t = refusal_text(c);
            assert!(seen.insert(t), "{c} shares a sentence");
            assert!(t.ends_with('.') && !t.contains("helper text") && t.is_ascii(), "{c}: {t}");
            assert_ne!(t, refusal_text("SOMETHING_ELSE"), "{c}");
        }
        // The helper's own refusal list matches this one.
        let helper = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SITE-API.md")).unwrap();
        let sect = &helper[helper.find("Refusal codes:").unwrap()..];
        let sect = &sect[..sect.find("Nothing goes to stderr").unwrap()];
        let listed: Vec<&str> = sect.split('`').filter(|s| refusal_code_ok(s)).collect();
        assert_eq!(listed, REFUSAL_CODES.to_vec());
        // A refusal after a published result keeps the link.
        let url = format!("https://medusabench.com/r/{ID}");
        let mut p = run(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new {url}"), "REFUSED UPLOAD_TOKEN_NOT_SAVED: x."]);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(p.end, Some(End::Refused("UPLOAD_TOKEN_NOT_SAVED".into())));
        assert_eq!(p.results.len(), 1);
        // Refused before any code.
        let mut p = run(&["REFUSED UPLOAD_DISABLED: Uploading is turned off."]);
        p.finish(Finish::Exited, Some(3));
        assert_eq!(p.end, Some(End::Refused("UPLOAD_DISABLED".into())));
    }

    #[test]
    fn malformed_out_of_order_and_oversized_output_ends_the_attempt() {
        let url = format!("https://medusabench.com/r/{ID}");
        let r1 = format!("RESULT 1 new {url}");
        let long = format!("REFUSED UPLOAD_NETWORK: {}", "x".repeat(MAX_LINE));
        let cases: Vec<Vec<&str>> = vec![
            vec!["hello"],
            vec![""],
            vec!["APPROVED"],
            vec!["CODE abcd2345 600", "CODE abcd2345 600"],
            vec!["CODE abcd234 600"],
            vec!["CODE ABCD2345 600"],
            vec!["CODE abcd2345 59"],
            vec!["CODE abcd2345 901"],
            vec!["CODE abcd2345 +60"],
            vec!["CODE abcd2345 0600"],
            vec!["CODE  abcd2345 600"],
            vec!["CODE abcd2345 600 "],
            vec!["CODE abcd2345 600", &r1],
            vec!["CODE abcd2345 600", "APPROVED", "RESULT 2 new https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz"],
            vec!["CODE abcd2345 600", "APPROVED", "RESULT 1 old https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz"],
            vec!["CODE abcd2345 600", "APPROVED", "RESULT 1 new https://evil.example/r/abcdefghijklmnopqrstuvwxyz"],
            vec!["CODE abcd2345 600", "APPROVED", &r1, &r1],
            vec!["CODE abcd2345 600", "APPROVED", "OK: done."],
            vec!["CODE abcd2345 600", "APPROVED", &r1, "OK: done.", "OK: again."],
            vec!["CODE abcd2345 600", "APPROVED", &r1, "OK:"],
            vec!["REFUSED upload_network: x"],
            vec!["REFUSED UPLOAD_NETWORK:"],
            vec!["REFUSED UPLOAD_NETWORK x"],
            vec!["CODE abcd2345 600", "REFUSED UPLOAD_EXPIRED: x.", "APPROVED"],
            vec!["CODE abcd2345 600\tx"],
            vec![&long],
        ];
        for c in cases {
            let mut p = run(&c);
            assert!(p.broken(), "{c:?} -> {:?}", p.end);
            p.finish(Finish::Exited, Some(0));
            assert!(matches!(p.end, Some(End::Broken(_))), "{c:?}");
        }
        // The line cap follows the helper's file cap (one RESULT line per file plus three).
        let fetch = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench/src/bin/mbench_fetch.rs")).unwrap();
        assert!(fetch.contains(&format!("const UPLOAD_MAX_FILES: usize = {HELPER_MAX_FILES};")), "helper and launcher caps agree");
        assert_eq!(MAX_LINES, 9);
        // Too many lines: the cap holds even for a stream of refusals.
        let many: Vec<String> = (0..MAX_LINES + 2).map(|_| "x".to_string()).collect();
        let m = Mutex::new(Progress::default());
        read_answer(many.join("\n").as_bytes(), &m);
        assert!(m.lock().unwrap().broken());
        // An unbounded line without a line end is refused, not kept.
        let m = Mutex::new(Progress::default());
        read_answer(vec![b'C'; 1 << 20].as_slice(), &m);
        let g = m.lock().unwrap();
        assert_eq!(g.end, Some(End::Broken(BROKEN_LONG_TEXT)));
        assert!(g.code.is_none() && g.reader_done);
        // Non-ASCII bytes.
        let m = Mutex::new(Progress::default());
        read_answer(&b"CODE abcd2345 600\xff\n"[..], &m);
        assert!(m.lock().unwrap().broken());
        // A helper that ends without a last line.
        let mut p = run(&["CODE abcd2345 600", "APPROVED"]);
        p.finish(Finish::Exited, Some(0));
        assert_eq!(p.end, Some(End::Broken(BROKEN_EXIT_TEXT)));
    }

    #[test]
    fn after_approval_bad_output_is_drained_not_left_in_the_pipe() {
        struct Count<'a>(&'a [u8], usize);
        impl Read for Count<'_> {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = b.len().min(self.0.len() - self.1).min(7);
                b[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
                self.1 += n;
                Ok(n)
            }
        }
        let text = format!("CODE abcd2345 600\nAPPROVED\nodd\n{}\nRESULT 1 new https://medusabench.com/r/{ID}\n", "y\n".repeat(50));
        let m = Mutex::new(Progress::default());
        let mut r = Count(text.as_bytes(), 0);
        read_answer(&mut r, &m);
        assert_eq!(r.1, text.len(), "everything was read");
        let g = m.lock().unwrap();
        assert!(g.broken() && g.approved && g.results.is_empty() && g.reader_done);
        // Before APPROVED the reader stops at the first bad line.
        let text2 = "CODE abcd2345 600\nodd\nmore\nmore\nmore\n".repeat(3);
        let mut r2 = Count(text2.as_bytes(), 0);
        let m2 = Mutex::new(Progress::default());
        read_answer(&mut r2, &m2);
        assert!(r2.1 < text2.len() && m2.lock().unwrap().broken());
        // Draining is bounded.
        let flood = format!("CODE abcd2345 600\nAPPROVED\nodd\n{}", "z".repeat(DRAIN_MAX + 4096));
        let mut r3 = Count(flood.as_bytes(), 0);
        let m3 = Mutex::new(Progress::default());
        read_answer(&mut r3, &m3);
        assert!(r3.1 < flood.len());
    }

    #[test]
    fn cancel_and_timeout_keep_published_links_and_a_final_word() {
        let url = format!("https://medusabench.com/r/{ID}");
        let mut p = run(&["CODE abcd2345 600", "APPROVED", &format!("RESULT 1 new {url}")]);
        p.finish(Finish::Cancelled, Some(1));
        assert_eq!(p.end, Some(End::Cancelled));
        assert_eq!(p.results.len(), 1);
        assert!(p.done);
        p.finish(Finish::Exited, Some(0));
        assert_eq!(p.end, Some(End::Cancelled), "the first final word stays");
        let mut p = run(&["CODE abcd2345 600"]);
        p.finish(Finish::TimedOut, None);
        assert_eq!(p.end, Some(End::TimedOut));
        let p = run(&["CODE abcd2345 120"]);
        let at = p.code_at.unwrap();
        assert_eq!(p.secs_left(at + std::time::Duration::from_secs(20)), 100);
        assert_eq!(p.secs_left(at + std::time::Duration::from_secs(500)), 0);
    }

    #[test]
    fn consent_names_what_is_sent_and_what_is_not() {
        let all = format!("{} {}", consent_sent_line(&["Flights".into()]), CONSENT_LINES.join(" "));
        for need in ["1 result file (", "scores", "frame statistics", "graphics card and driver", "settings", "No user name", "no folder paths", "public", "medusabench.com", "remove it later",
            "processor model", "thread count", "memory size", "Windows build", "game version", "hash of the game program", "runtime version", "how far your save is"] {
            assert!(all.contains(need), "{need}");
        }
        assert!(all.is_ascii());
    }

    /// 0.1.3 fault: the consent said "this result file only" while a run of
    /// three parts sends three files. It now counts and names the parts.
    #[test]
    fn consent_counts_and_names_every_part_sent() {
        let three: Vec<String> = ["Flights", "Driving", "Explosions"].map(String::from).to_vec();
        let l = consent_sent_line(&three);
        assert!(l.starts_with("What is sent: 1 benchmark with 3 parts (Flights, Driving, Explosions), one file per part"), "{l}");
        assert!(!l.contains("only") && !l.contains("runs") && !l.contains("3 result"), "0.1.4: one benchmark, never counted as runs: {l}");
        assert_eq!(consent_title(3), "Upload this benchmark (3 parts) to medusabench.com?");
        assert_eq!(benchmark_words(4), "1 benchmark (4 parts)");
        assert!(consent_sent_line(&["Flights".into()]).starts_with("What is sent: 1 result file ("));
        assert_eq!(consent_title(1), "Upload this result to medusabench.com?");
    }
}
