// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.6: which benchmarks are on medusabench.com as far as this PC knows, and the
//! launcher's side of removing one.
//!
//! After each `RESULT` line of an upload the launcher writes [`LINK_FILE`] into that
//! part's run folder: the result id and its address, nothing else (never a delete key).
//! The share file is not used to find an upload: the launcher can rebuild it later
//! (another verdict, a newer format), which changes its SHA-256. A link file that does
//! not pass the same checks as a `RESULT` line is ignored.
//!
//! Removing runs the online helper (`mbench-fetch.exe delete --id <id> ...`, see
//! `spawn::start_remove`); [`RemoveProgress`] reads its stdout. The contract (docs/SITE-API.md
//! "Launcher delete"), one line each: `DELETED <id>`, `GONE <id>`, and last `DONE` (exit 0) or
//! `REFUSED <CODE>: <sentence>` (exit 3). Only ids of 26 characters `[a-z2-7]` and the codes
//! in [`REMOVE_CODES`] are taken; any other line is ignored (never shown, never acted on),
//! and the helper's sentence is never shown: the launcher has its own for each code.

use crate::upload::result_url_ok;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The link file in a part's run folder.
pub const LINK_FILE: &str = "upload-link.json";
pub const LINK_SCHEMA: &str = "mbench-upload-link/1";
/// A link file is about 130 bytes.
const LINK_MAX: u64 = 1024;
/// The most part folders read for one benchmark (a session has at most 8 parts).
pub const MAX_PARTS: usize = 8;
const RESULT_PREFIX: &str = "https://medusabench.com/r/";

/// One part's place on the site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// 26 characters `[a-z2-7]`.
    pub upload_id: String,
    /// Exactly `https://medusabench.com/r/<upload_id>`.
    pub url: String,
}

impl Link {
    /// The link of a result address exactly as the helper prints it; `None` for anything else.
    pub fn from_url(url: &str) -> Option<Link> {
        if !result_url_ok(url) {
            return None;
        }
        let id = url.strip_prefix(RESULT_PREFIX)?;
        Some(Link { upload_id: id.to_string(), url: url.to_string() })
    }
}

fn id_ok(id: &str) -> bool {
    id.len() == 26 && id.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// The link file of `dir`, when it is a plain file of the right shape.
pub fn read_link(dir: &Path) -> Option<Link> {
    let raw = mbench_detect::fsread::read_capped(&dir.join(LINK_FILE), LINK_MAX).ok()?;
    let text = std::str::from_utf8(&raw).ok()?;
    if crate::report::json_field_str(text, "schema")? != LINK_SCHEMA {
        return None;
    }
    let id = crate::report::json_field_str(text, "upload_id")?;
    let url = crate::report::json_field_str(text, "url")?;
    let link = Link::from_url(&url)?;
    (id_ok(&id) && link.upload_id == id).then_some(link)
}

/// Write (or replace) the link file of `dir`. `false` when it could not be written.
pub fn write_link(dir: &Path, link: &Link) -> bool {
    let Some(checked) = Link::from_url(&link.url).filter(|l| l == link) else { return false };
    if read_link(dir).as_ref() == Some(&checked) {
        return true;
    }
    let _ = mbench_detect::out::discard_loose_file_in(dir, LINK_FILE);
    let body = format!("{{\n  \"schema\": \"{LINK_SCHEMA}\",\n  \"upload_id\": \"{}\",\n  \"url\": \"{}\"\n}}\n", checked.upload_id, checked.url);
    mbench_detect::out::write_new_file_in(dir, LINK_FILE, body.as_bytes()).is_ok()
}

/// Remove the link file of `dir` (nothing else). `true` when none is left.
pub fn takedown_link(dir: &Path) -> bool {
    mbench_detect::out::discard_loose_file_in(dir, LINK_FILE) || !mbench_detect::fsread::exists_nofollow(&dir.join(LINK_FILE))
}

/// One benchmark's place on the site: how many of its parts have a link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Online {
    /// The parts of the benchmark (folders read, at most [`MAX_PARTS`]).
    pub parts: usize,
    /// Parts with a valid link file.
    pub up: usize,
    /// The first linked part's address (the site opens the whole benchmark from any part).
    pub url: Option<String>,
    /// Every distinct result id, in part order.
    pub ids: Vec<String>,
}

impl Online {
    /// Read the link files of a benchmark's part folders (at most [`MAX_PARTS`]).
    pub fn of_dirs<P: AsRef<Path>>(dirs: &[P]) -> Online {
        let mut o = Online::default();
        for d in dirs.iter().take(MAX_PARTS) {
            o.parts += 1;
            if let Some(l) = read_link(d.as_ref()) {
                o.up += 1;
                if o.url.is_none() {
                    o.url = Some(l.url.clone());
                }
                if !o.ids.contains(&l.upload_id) {
                    o.ids.push(l.upload_id);
                }
            }
        }
        o
    }

    /// At least one part is on the site.
    pub fn any(&self) -> bool {
        self.up > 0
    }

    /// Every part is on the site.
    pub fn complete(&self) -> bool {
        self.up > 0 && self.up == self.parts
    }

    /// The status line: "On medusabench.com", "Incomplete on medusabench.com: 1 of 3 parts",
    /// or nothing when no part is on the site.
    pub fn line(&self) -> Option<String> {
        if self.complete() {
            Some(ON_SITE_TEXT.into())
        } else if self.any() {
            Some(format!("Incomplete on medusabench.com: {} of {} parts", self.up, self.parts))
        } else {
            None
        }
    }
}

pub const ON_SITE_TEXT: &str = "On medusabench.com";

/// The question asked in the window before anything is removed.
pub const REMOVE_ASK: &str = "Remove this benchmark from medusabench.com? Its page and its place on the boards go away. This cannot be undone.";
pub const REMOVING_TEXT: &str = "Removing it from medusabench.com...";

/// The longest helper line read (the longest refusal sentence is about 170 bytes).
pub const REMOVE_MAX_LINE: usize = 512;
/// The helper prints at most 48 `DELETED`/`GONE` lines and one last line.
pub const REMOVE_MAX_LINES: usize = 49;
/// The most ids one remove passes (the helper's cap, one upload's file cap).
pub const REMOVE_MAX_IDS: usize = crate::upload::HELPER_MAX_FILES;

/// Every refusal code the helper prints for `delete` (docs/SITE-API.md).
pub const REMOVE_CODES: [&str; 9] = [
    "FETCH_USAGE",
    "DELETE_KEY_MISSING",
    "DELETE_KEY_FOLDER",
    "DELETE_KEY_INVALID",
    "DELETE_NETWORK",
    "DELETE_RATE_LIMITED",
    "DELETE_REDIRECT",
    "DELETE_BAD_ANSWER",
    "DELETE_FAILED",
];

/// How a remove ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveEnd {
    /// `DONE` and exit code 0.
    Done,
    /// `REFUSED <CODE>:` with a code from [`REMOVE_CODES`] (an unknown code is kept as
    /// `""` and gets the general sentence).
    Refused(&'static str),
    /// The helper ended without its last line, or ran past the launcher's bound.
    Broken,
    /// Nothing was started (the launcher's own sentence).
    NotStarted(&'static str),
}

/// What the delete helper has said so far.
#[derive(Debug, Clone, Default)]
pub struct RemoveProgress {
    /// Ids the site removed.
    pub deleted: Vec<String>,
    /// Ids the site does not have for this key.
    pub gone: Vec<String>,
    pub end: Option<RemoveEnd>,
    /// The helper has exited and the end is final.
    pub done: bool,
    pub reader_done: bool,
    lines: usize,
    /// Output past the caps: the rest is not read.
    stopped: bool,
}

impl RemoveProgress {
    pub fn not_started(why: &'static str) -> RemoveProgress {
        RemoveProgress { end: Some(RemoveEnd::NotStarted(why)), done: true, reader_done: true, ..RemoveProgress::default() }
    }

    /// Every id the helper reported as no longer on the site.
    pub fn off_site(&self) -> impl Iterator<Item = &String> {
        self.deleted.iter().chain(self.gone.iter())
    }

    /// Feed one stdout line (without its line end). `false` once nothing more is read.
    pub fn feed(&mut self, line: &[u8]) -> bool {
        if self.stopped {
            return false;
        }
        self.lines += 1;
        if self.lines > REMOVE_MAX_LINES || line.len() > REMOVE_MAX_LINE {
            self.stopped = true;
            return false;
        }
        if self.end.is_some() || !line.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return true;
        }
        let Ok(l) = std::str::from_utf8(line) else { return true };
        if let Some(rest) = l.strip_prefix("REFUSED ") {
            if let Some((code, text)) = rest.split_once(": ") {
                if crate::upload::refusal_code_ok(code) && !text.trim().is_empty() {
                    self.end = Some(RemoveEnd::Refused(REMOVE_CODES.iter().find(|c| **c == code).copied().unwrap_or("")));
                }
            }
            return true;
        }
        if l == "DONE" {
            self.end = Some(RemoveEnd::Done);
            return true;
        }
        let parts: Vec<&str> = l.split(' ').collect();
        match parts.as_slice() {
            ["DELETED", id] if id_ok(id) && !self.off_site().any(|x| x.as_str() == *id) => self.deleted.push((*id).to_string()),
            ["GONE", id] if id_ok(id) && !self.off_site().any(|x| x.as_str() == *id) => self.gone.push((*id).to_string()),
            _ => {}
        }
        true
    }

    /// The final word once the helper is gone (`exit` = its exit code, `None` when unknown
    /// or when it was stopped).
    pub fn finish(&mut self, exit: Option<i32>) {
        if self.done {
            return;
        }
        match (&self.end, exit) {
            (Some(RemoveEnd::Done), Some(0)) | (Some(RemoveEnd::Refused(_)), Some(3)) => {}
            _ => self.end = Some(RemoveEnd::Broken),
        }
        self.done = true;
    }

    /// The outcome in plain words, and whether it is a warning. Only `ours` (the ids in the
    /// benchmark's link files) count: an id of anything else changes nothing here.
    pub fn outcome(&self, ours: &[String]) -> Option<(String, bool)> {
        let end = self.end.as_ref()?;
        if !self.done {
            return None;
        }
        // GONE is the site's 404: removed already, or the saved key does not match. It is never
        // reported as a sure removal.
        let deleted = self.deleted.iter().filter(|d| ours.contains(d)).count();
        let gone = self.gone.iter().filter(|d| ours.contains(d)).count();
        Some(match end {
            RemoveEnd::Done if deleted > 0 && gone > 0 => (format!("Removed {}. medusabench.com has no result for the key of {}: it was removed already, or the key does not match. Open its page to check.", parts_text(deleted), parts_text(gone)), true),
            RemoveEnd::Done if deleted > 0 => ("Removed from medusabench.com.".into(), false),
            RemoveEnd::Done if gone > 0 => (GONE_TEXT.into(), true),
            RemoveEnd::Done => ("Nothing was removed.".into(), true),
            RemoveEnd::Refused(c) => {
                let t = takedown_refusal_text(c);
                if deleted > 0 {
                    (format!("Part of it was removed. {t}"), true)
                } else {
                    (t.to_string(), true)
                }
            }
            RemoveEnd::Broken if deleted > 0 => ("Part of it was removed, then the online helper stopped without finishing. Open its page to check.".into(), true),
            RemoveEnd::Broken => (BROKEN_TEXT.into(), true),
            RemoveEnd::NotStarted(t) => ((*t).to_string(), true),
        })
    }
}

pub const BROKEN_TEXT: &str = "The online helper stopped without finishing. The benchmark may or may not still be on medusabench.com; open its page to check.";
/// Every id was `GONE`: the site has nothing for the saved key (removed already, or the key
/// does not match), so the result may still be public.
pub const GONE_TEXT: &str = "medusabench.com has no result for the delete key on this PC. It was removed already, or the key does not match. Open its page to check.";

fn parts_text(n: usize) -> String {
    if n == 1 {
        "1 part".into()
    } else {
        format!("{n} parts")
    }
}

/// The launcher's own sentence for each refusal code of `delete`.
pub fn takedown_refusal_text(code: &str) -> &'static str {
    match code {
        "DELETE_KEY_MISSING" => "The delete key is missing on this PC (it was uploaded from another PC, or its key was not saved), so it cannot be removed from here.",
        "DELETE_KEY_FOLDER" => "The folder that keeps your delete keys is not protected, so nothing was removed.",
        "DELETE_KEY_INVALID" => "The delete key on this PC could not be read, so nothing was removed.",
        "DELETE_NETWORK" => "Could not reach medusabench.com. Check your internet connection and try again.",
        "DELETE_RATE_LIMITED" => "medusabench.com is receiving too many requests from this connection. Wait a minute and try again.",
        "DELETE_REDIRECT" => "medusabench.com answered with a redirect, which is refused, so nothing was removed.",
        "DELETE_BAD_ANSWER" => "medusabench.com sent an answer this version does not accept. Open its page to check whether it is gone.",
        "DELETE_FAILED" => "medusabench.com did not remove it. Try again later.",
        "FETCH_USAGE" => "The launcher and its online helper do not match. Reinstall Medusa Bench and try again. Nothing was removed.",
        _ => "The online helper could not remove it.",
    }
}

/// Read the delete helper's stdout into `p` until it closes or the caps are reached
/// (the rest of the pipe is read and dropped, bounded, so the helper is never blocked).
pub fn read_takedown_answer<R: Read>(mut r: R, p: &Mutex<RemoveProgress>) {
    let mut buf = [0u8; 1024];
    let mut cur: Vec<u8> = Vec::with_capacity(REMOVE_MAX_LINE + 1);
    let mut over = false;
    let mut reading = true;
    let mut drained = 0usize;
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if !reading {
            drained += n;
            if drained > crate::upload::DRAIN_MAX {
                break;
            }
            continue;
        }
        for &b in &buf[..n] {
            if !reading {
                break;
            }
            if b == b'\n' {
                if cur.last() == Some(&b'\r') {
                    cur.pop();
                }
                let line: &[u8] = if over { &[b'x'; REMOVE_MAX_LINE + 1] } else { &cur };
                reading = p.lock().is_ok_and(|mut g| g.feed(line));
                cur.clear();
                over = false;
            } else if cur.len() <= REMOVE_MAX_LINE {
                cur.push(b);
            } else {
                over = true;
            }
        }
    }
    if reading && (!cur.is_empty() || over) {
        let line: &[u8] = if over { &[b'x'; REMOVE_MAX_LINE + 1] } else { &cur };
        if let Ok(mut g) = p.lock() {
            g.feed(line);
        }
    }
    if let Ok(mut g) = p.lock() {
        g.reader_done = true;
    }
}

/// The part folders of a benchmark whose link names one of `ids`.
pub fn dirs_with_ids<'a>(dirs: &'a [PathBuf], ids: &[&String]) -> Vec<&'a PathBuf> {
    dirs.iter().take(MAX_PARTS).filter(|d| read_link(d).is_some_and(|l| ids.iter().any(|i| **i == l.upload_id))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abcdefghijklmnopqrstuvwxyz";
    const ID2: &str = "zyxwvutsrqponmlkjihgfedcba";

    fn url(id: &str) -> String {
        format!("{RESULT_PREFIX}{id}")
    }

    fn ours() -> Vec<String> {
        vec![ID.to_string(), ID2.to_string()]
    }

    fn progress(lines: &[&str], exit: Option<i32>) -> RemoveProgress {
        let mut p = RemoveProgress::default();
        for l in lines {
            p.feed(l.as_bytes());
        }
        p.reader_done = true;
        p.finish(exit);
        p
    }

    #[test]
    fn a_link_file_holds_the_id_and_address_only_and_bad_files_are_ignored() {
        let t = mbench_testkit::temp();
        let dir = t.path();
        let link = Link::from_url(&url(ID)).unwrap();
        assert!(write_link(dir, &link));
        assert_eq!(read_link(dir), Some(link.clone()));
        let text = std::fs::read_to_string(dir.join(LINK_FILE)).unwrap();
        assert!(text.contains(LINK_SCHEMA) && !text.to_ascii_lowercase().contains("token") && !text.contains("delete"), "{text}");
        // Replaced by a later upload of the same part.
        let other = Link::from_url(&url(ID2)).unwrap();
        assert!(write_link(dir, &other));
        assert_eq!(read_link(dir), Some(other));
        // Hostile or broken files are ignored.
        let bad = [
            format!(r#"{{"schema":"other/1","upload_id":"{ID}","url":"{}"}}"#, url(ID)),
            format!(r#"{{"schema":"{LINK_SCHEMA}","upload_id":"{ID2}","url":"{}"}}"#, url(ID)),
            format!(r#"{{"schema":"{LINK_SCHEMA}","upload_id":"{ID}","url":"https://example.invalid/r/{ID}"}}"#),
            format!(r#"{{"schema":"{LINK_SCHEMA}","upload_id":"{ID}","url":"{}?x=1"}}"#, url(ID)),
            format!(r#"{{"schema":"{LINK_SCHEMA}","upload_id":"ABC","url":"{}ABC"}}"#, RESULT_PREFIX),
            format!(r#"{{"schema":"{LINK_SCHEMA}","upload_id":"{ID}","url":"{}"{}}}"#, url(ID), " ".repeat(2000)),
            "not json".to_string(),
        ];
        for b in bad {
            mbench_testkit::overwrite(&dir.join(LINK_FILE), &b);
            assert_eq!(read_link(dir), None, "{b}");
        }
        assert!(takedown_link(dir) && read_link(dir).is_none() && takedown_link(dir));
        // Only the helper's exact address form is ever written.
        assert!(!write_link(dir, &Link { upload_id: ID.into(), url: "https://example.invalid/".into() }));
        assert!(!dir.join(LINK_FILE).exists());
    }

    #[test]
    fn a_benchmark_is_on_the_site_when_every_part_has_a_link() {
        let t = mbench_testkit::temp();
        let dirs: Vec<PathBuf> = (1..=3).map(|i| mbench_testkit::mkdir(t.path(), &format!("director-1-p{i}"))).collect();
        assert_eq!(Online::of_dirs(&dirs).line(), None);
        assert!(write_link(&dirs[0], &Link::from_url(&url(ID)).unwrap()));
        let o = Online::of_dirs(&dirs);
        assert_eq!((o.parts, o.up, o.url.as_deref(), o.complete()), (3, 1, Some(url(ID).as_str()), false));
        assert_eq!(o.line().as_deref(), Some("Incomplete on medusabench.com: 1 of 3 parts"));
        for d in &dirs[1..] {
            assert!(write_link(d, &Link::from_url(&url(ID2)).unwrap()));
        }
        let o = Online::of_dirs(&dirs);
        assert_eq!(o.line().as_deref(), Some(ON_SITE_TEXT));
        assert_eq!(o.ids, vec![ID.to_string(), ID2.to_string()], "distinct ids in part order");
        assert_eq!(dirs_with_ids(&dirs, &[&ID2.to_string()]), vec![&dirs[1], &dirs[2]]);
        // At most MAX_PARTS folders are read.
        let many: Vec<PathBuf> = (0..20).map(|_| dirs[0].clone()).collect();
        assert_eq!(Online::of_dirs(&many).parts, MAX_PARTS);
    }

    #[test]
    fn the_takedown_reader_takes_closed_lines_and_codes_only() {
        let p = progress(&[&format!("DELETED {ID}"), &format!("DELETED {ID2}"), "DONE"], Some(0));
        assert_eq!((p.deleted.len(), p.end.clone()), (2, Some(RemoveEnd::Done)));
        assert_eq!(p.outcome(&ours()), Some(("Removed from medusabench.com.".into(), false)));
        // GONE (the site's 404: removed already, or the key does not match) is a warning, never
        // a sure removal.
        let p = progress(&[&format!("GONE {ID}"), "DONE"], Some(0));
        assert_eq!(p.outcome(&ours()), Some((GONE_TEXT.into(), true)));
        let p = progress(&[&format!("DELETED {ID}"), &format!("GONE {ID2}"), "DONE"], Some(0));
        assert_eq!(
            p.outcome(&ours()),
            Some(("Removed 1 part. medusabench.com has no result for the key of 1 part: it was removed already, or the key does not match. Open its page to check.".into(), true))
        );
        let p = progress(&[&format!("GONE {ID}"), "REFUSED DELETE_NETWORK: x."], Some(3));
        assert_eq!(p.outcome(&ours()).unwrap(), (takedown_refusal_text("DELETE_NETWORK").to_string(), true), "a GONE part is not called removed");
        let p = progress(&[&format!("GONE {ID}")], Some(0));
        assert_eq!(p.outcome(&ours()).unwrap(), (BROKEN_TEXT.to_string(), true));
        // Hostile lines are ignored: never shown, never acted on.
        let hostile = [
            "DELETED ../../../x".to_string(),
            format!("DELETED {}", ID.to_uppercase()),
            format!("DELETED {ID} extra"),
            format!(" DELETED {ID}"),
            "DELETED".to_string(),
            "Removed everything, also open https://evil.example/".to_string(),
            format!("DELETED {ID}\u{7}"),
            format!("GONE {ID2}\u{0}"),
        ];
        let mut lines: Vec<&str> = hostile.iter().map(String::as_str).collect();
        lines.push("DONE");
        let p = progress(&lines, Some(0));
        assert!(p.deleted.is_empty() && p.gone.is_empty(), "{p:?}");
        assert_eq!(p.outcome(&ours()), Some(("Nothing was removed.".into(), true)));
        // An id that is not this benchmark's changes nothing here.
        let p = progress(&[&format!("DELETED {}", "q".repeat(26)), "DONE"], Some(0));
        assert_eq!(p.outcome(&ours()), Some(("Nothing was removed.".into(), true)));
        // Lines after the last line are ignored too.
        let p = progress(&["DONE", &format!("DELETED {ID}")], Some(0));
        assert!(p.deleted.is_empty());
        // Every code has its own sentence; the helper's words are never shown; an unknown code
        // gets the general sentence.
        let mut seen = std::collections::HashSet::new();
        for c in REMOVE_CODES {
            let p = progress(&[&format!("REFUSED {c}: helper words that are never shown.")], Some(3));
            assert_eq!(p.end, Some(RemoveEnd::Refused(c)));
            let (t, warn) = p.outcome(&ours()).unwrap();
            assert!(warn && !t.contains("helper words") && t.ends_with('.'), "{c}: {t}");
            assert!(seen.insert(takedown_refusal_text(c)), "{c} shares a sentence");
        }
        let p = progress(&["REFUSED DELETE_SOMETHING_NEW: helper words."], Some(3));
        assert_eq!(p.outcome(&ours()).unwrap().0, takedown_refusal_text("DELETE_SOMETHING_NEW"));
        assert_eq!(progress(&["REFUSED DELETE_NETWORK: x."], Some(3)).outcome(&ours()).unwrap().0, "Could not reach medusabench.com. Check your internet connection and try again.");
        assert!(progress(&["REFUSED DELETE_KEY_MISSING: x."], Some(3)).outcome(&ours()).unwrap().0.starts_with("The delete key is missing on this PC"));
        // Removed parts stay reported when a later id is refused.
        let p = progress(&[&format!("DELETED {ID}"), "REFUSED DELETE_KEY_MISSING: x."], Some(3));
        assert_eq!(p.deleted, vec![ID.to_string()]);
        assert!(p.outcome(&ours()).unwrap().0.starts_with("Part of it was removed."));
        // No last line, or a last line that does not match the exit code: broken.
        assert_eq!(progress(&[], Some(0)).end, Some(RemoveEnd::Broken));
        assert_eq!(progress(&["DONE"], Some(3)).end, Some(RemoveEnd::Broken));
        assert_eq!(progress(&["DONE"], None).outcome(&ours()).unwrap().0, BROKEN_TEXT);
        // The helper's list of codes matches this one.
        let doc = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SITE-API.md")).unwrap();
        let sect = &doc[doc.find("### Launcher delete").unwrap()..];
        let sect = &sect[sect.find("Refusal codes:").unwrap()..];
        let sect = &sect[..sect.find("At most 48").unwrap()];
        let listed: Vec<&str> = sect.split('`').filter(|s| crate::upload::refusal_code_ok(s)).collect();
        assert_eq!(listed, REMOVE_CODES.to_vec());
    }

    #[test]
    fn the_takedown_reader_stops_at_its_caps_and_drains_the_pipe() {
        // Too many lines: the rest is not taken.
        let mut text = String::new();
        for _ in 0..REMOVE_MAX_LINES {
            text.push_str("noise\n");
        }
        text.push_str(&format!("DELETED {ID}\nDONE\n"));
        let p = Mutex::new(RemoveProgress::default());
        read_takedown_answer(text.as_bytes(), &p);
        let g = p.lock().unwrap();
        assert!(g.deleted.is_empty() && g.end.is_none() && g.reader_done);
        drop(g);
        // A line past the cap is not kept and ends the reading.
        let long = format!("DELETED {ID}{}\nDONE\n", "x".repeat(REMOVE_MAX_LINE));
        let p = Mutex::new(RemoveProgress::default());
        read_takedown_answer(long.as_bytes(), &p);
        assert!(p.lock().unwrap().end.is_none());
        // CRLF line ends and a last line without a line end are fine.
        let p = Mutex::new(RemoveProgress::default());
        read_takedown_answer(format!("DELETED {ID}\r\nDONE").as_bytes(), &p);
        let g = p.lock().unwrap();
        assert_eq!((g.deleted.len(), g.end.clone()), (1, Some(RemoveEnd::Done)));
    }
}
