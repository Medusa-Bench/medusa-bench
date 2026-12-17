// SPDX-License-Identifier: GPL-3.0-or-later
//! R31 save fingerprint and minimum-save prerequisite (read-only, test copy
//! or selected runtime data folder only): the completion bucket (`<30`,
//! `30-70`, `70-100`) and the tutorial state of the newest valid play-save
//! header under `<root>\data\7952987A\saves`.
//!
//! A Rust port of `tools\save_header.py`: ASAV v2 header, key-free, joaat
//! checksum over the header with its checksum field zeroed. Only the bucket
//! and the tutorial state leave this module: never the percentage, slot name,
//! title or time.

use std::io::Read;
use std::path::Path;

pub const HDR: usize = 0x170;
/// A save under 1 % completion is taken as "still in the opening tutorial".
pub const TUTORIAL_MIN_PCT: f32 = 1.0;
/// At most this many save headers are read.
pub const MAX_HEADERS: usize = 512;
const MAX_DEPTH: usize = 6;

fn joaat_signed(data: &[u8], seed: u32) -> u32 {
    let mut h = seed;
    for &b in data {
        h = h.wrapping_add(b as i8 as i32 as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// One parsed header: `(save time, completion %)` when the header is ASAV
/// with a valid checksum.
pub fn parse_header(hdr: &[u8]) -> Option<(u64, f32)> {
    if hdr.len() < HDR || &hdr[..4] != b"ASAV" {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes(hdr[o..o + 4].try_into().unwrap());
    // Only real play-save slots (kind 1); profile/settings headers (kind 2/3) are not saves.
    if u32_at(8) != 1 {
        return None;
    }
    let t = u64::from_le_bytes(hdr[0x20..0x28].try_into().unwrap());
    let pct = f32::from_le_bytes(hdr[0x158..0x15C].try_into().unwrap());
    let ck = u32_at(0x160);
    let mut z = hdr[..HDR].to_vec();
    z[0x160..0x164].fill(0);
    (joaat_signed(&z, 0x4BF6_72ED) == ck && pct.is_finite()).then_some((t, pct))
}

/// The bucket of a completion percentage.
pub fn bucket(pct: f32) -> Option<&'static str> {
    if !pct.is_finite() || !(0.0..=100.5).contains(&pct) {
        return None;
    }
    Some(if pct < 30.0 {
        "<30"
    } else if pct < 70.0 {
        "30-70"
    } else {
        "70-100"
    })
}

/// W2 / R31: whether the opening tutorial looks finished, from the newest
/// valid save header's completion percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tutorial {
    Done,
    NotDone,
    #[default]
    Unknown,
}

/// R31: what the launcher shows before a run (bucket text is the closed set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaveState {
    pub bucket: Option<&'static str>,
    pub tutorial: Tutorial,
}

fn best(headers: &[Vec<u8>]) -> Option<(u64, f32)> {
    let mut best: Option<(u64, f32)> = None;
    for h in headers.iter().filter_map(|b| parse_header(b)) {
        if best.is_none_or(|x| h.0 > x.0) {
            best = Some(h);
        }
    }
    best
}

fn state_from_best(best: Option<(u64, f32)>) -> SaveState {
    match best {
        Some((_, p)) if bucket(p).is_some() => SaveState { bucket: bucket(p), tutorial: if p >= TUTORIAL_MIN_PCT { Tutorial::Done } else { Tutorial::NotDone } },
        _ => SaveState::default(),
    }
}

/// The bucket and tutorial state of the newest valid header (pure).
pub fn state_from_headers(headers: &[Vec<u8>]) -> SaveState {
    state_from_best(best(headers))
}

/// The bucket of the newest valid header (pure). `None` when none is valid.
pub fn newest_bucket(headers: &[Vec<u8>]) -> Option<&'static str> {
    best(headers).and_then(|(_, p)| bucket(p))
}

/// The tutorial state from the newest valid header (pure). No valid header = unknown.
pub fn tutorial_from_headers(headers: &[Vec<u8>]) -> Tutorial {
    state_from_best(best(headers)).tutorial
}

/// The plain pre-run message, `None` when the tutorial looks finished.
pub fn tutorial_message(t: Tutorial) -> Option<&'static str> {
    match t {
        Tutorial::Done => None,
        Tutorial::NotDone => Some("Finish the opening tutorial first: the newest save looks like it is still at the start of the game. Benchmark scenes are made for a save from after the tutorial, so results from this save may be wrong."),
        Tutorial::Unknown => Some("Could not tell whether the opening tutorial is finished (no readable save found). Finish the opening tutorial first; the run goes on anyway."),
    }
}

fn read_headers(root: &Path) -> Vec<Vec<u8>> {
    use mbench_detect::fsread;
    let saves = root.join("data").join("7952987A").join("saves");
    let mut headers: Vec<Vec<u8>> = Vec::new();
    if !fsread::is_plain_dir(&saves) {
        return headers;
    }
    let mut stack = vec![(saves, 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let p = e.path();
            if ft.is_dir() {
                if depth < MAX_DEPTH && fsread::is_plain_dir(&p) {
                    stack.push((p, depth + 1));
                }
            } else if ft.is_file() && e.file_name() == "0" && dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('v')) && headers.len() < MAX_HEADERS && fsread::is_plain_file(&p) {
                if let Ok((f, _)) = fsread::open_stream(&p) {
                    let mut b = vec![0u8; HDR];
                    if f.take(HDR as u64).read_exact(&mut b).is_ok() {
                        headers.push(b);
                    }
                }
            }
        }
    }
    headers
}

/// The bucket and tutorial state of the newest valid save header under
/// `<root>\data\7952987A\saves` (depth <= 6, at most 512 headers read).
/// A missing or unreadable saves folder is `Unknown` with no bucket.
pub fn state(root: &Path) -> SaveState {
    state_from_headers(&read_headers(root))
}

/// The bucket of the newest valid save header under
/// `<root>\data\7952987A\saves`. `None` when none is valid.
pub fn save_bucket(root: &Path) -> Option<&'static str> {
    state(root).bucket
}

pub fn tutorial_state(root: &Path) -> Tutorial {
    state(root).tutorial
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(t: u64, pct: f32) -> Vec<u8> {
        let mut h = vec![0u8; HDR];
        h[..4].copy_from_slice(b"ASAV");
        h[4..8].copy_from_slice(&2u32.to_le_bytes());
        h[8..12].copy_from_slice(&1u32.to_le_bytes());
        h[0x20..0x28].copy_from_slice(&t.to_le_bytes());
        h[0x128..0x130].copy_from_slice(b"SLOTNAME");
        h[0x158..0x15C].copy_from_slice(&pct.to_le_bytes());
        let ck = joaat_signed(&h, 0x4BF6_72ED);
        h[0x160..0x164].copy_from_slice(&ck.to_le_bytes());
        h
    }

    /// The Python reference: `joaat_signed(b'ASAV\x80\xff\x01', 0x4BF672ED)`
    /// from tools\save_header.py prints 0xf682b855 (bytes >= 0x80 signed).
    #[test]
    fn joaat_matches_python_reference() {
        assert_eq!(joaat_signed(b"ASAV\x80\xff\x01", 0x4BF6_72ED), 0xf682_b855);
    }

    /// W2 / R31: tutorial state from the newest valid header; nothing valid = unknown (warn, never block).
    #[test]
    fn tutorial_states() {
        assert_eq!(tutorial_from_headers(&[]), Tutorial::Unknown);
        assert_eq!(tutorial_from_headers(&[vec![0u8; HDR]]), Tutorial::Unknown);
        assert_eq!(tutorial_from_headers(&[header(5, 0.0)]), Tutorial::NotDone);
        assert_eq!(tutorial_from_headers(&[header(5, 12.0)]), Tutorial::Done);
        assert_eq!(tutorial_from_headers(&[header(9, 0.2), header(5, 40.0)]), Tutorial::NotDone, "the newest header decides");
        assert!(tutorial_message(Tutorial::Done).is_none());
        assert!(tutorial_message(Tutorial::NotDone).unwrap().starts_with("Finish the opening tutorial first"));
        assert!(tutorial_message(Tutorial::Unknown).unwrap().contains("goes on anyway"));
    }

    #[test]
    fn header_and_bucket() {
        assert_eq!(parse_header(&header(5, 62.4)), Some((5, 62.4)));
        let mut bad = header(5, 62.4);
        bad[0x158] ^= 1;
        assert_eq!(parse_header(&bad), None, "checksum");
        assert_eq!(parse_header(&header(5, 62.4)[..0x100]), None, "short");
        assert_eq!(bucket(15.0), Some("<30"));
        assert_eq!(bucket(30.0), Some("30-70"));
        assert_eq!(bucket(69.9), Some("30-70"));
        assert_eq!(bucket(70.0), Some("70-100"));
        assert_eq!(bucket(100.0), Some("70-100"));
        assert_eq!(bucket(f32::NAN), None);
        assert_eq!(bucket(250.0), None);
    }

    #[test]
    fn newest_valid_save_wins() {
        let mut invalid_newer = header(300, 85.0);
        invalid_newer[0x161] ^= 0xFF;
        let hs = vec![header(100, 15.0), invalid_newer, header(200, 50.0)];
        assert_eq!(newest_bucket(&hs), Some("30-70"), "the invalid newer header is skipped");
        assert_eq!(newest_bucket(&[]), None);
        // A newer settings/profile header (kind 2) is not a play save and must be ignored.
        let mut profile = header(999, 0.0);
        profile[8..12].copy_from_slice(&2u32.to_le_bytes());
        profile[0x161] = 0;
        let ck = joaat_signed(&profile[..HDR], 0x4BF6_72ED);
        profile[0x160..0x164].copy_from_slice(&ck.to_le_bytes());
        assert_eq!(newest_bucket(&[header(100, 15.0), profile.clone()]), Some("<30"));
        assert_eq!(tutorial_from_headers(&[header(100, 15.0), profile]), Tutorial::Done);
        // A missing saves folder reads as no bucket.
        assert_eq!(save_bucket(Path::new(r"C:\lbench-no-such-root")), None);
    }

    /// R31: the combined pre-run state and the folder scan (read-only).
    #[test]
    fn state_reads_the_test_copy_saves_folder() {
        let t = mbench_testkit::temp();
        assert_eq!(state(t.path()), SaveState { bucket: None, tutorial: Tutorial::Unknown });
        assert_eq!(tutorial_state(t.path()), Tutorial::Unknown);
        let put = |rel: &str, b: &[u8]| mbench_testkit::put(t.path(), rel, b);
        put(r"data\7952987A\saves\slot~a\v1\0", &header(5, 0.4));
        assert_eq!(state(t.path()), SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone });
        put(r"data\7952987A\saves\slot~a\v2\0", &header(9, 42.0));
        assert_eq!(state(t.path()), SaveState { bucket: Some("30-70"), tutorial: Tutorial::Done });
        // A newer profile header does not count.
        let mut profile = header(99, 0.0);
        profile[8..12].copy_from_slice(&2u32.to_le_bytes());
        let ck = joaat_signed(&profile[..HDR], 0x4BF6_72ED);
        profile[0x160..0x164].copy_from_slice(&ck.to_le_bytes());
        put(r"data\7952987A\saves\slot~a\v99\0", &profile);
        assert_eq!(state(t.path()).bucket, Some("30-70"));
        // Files that are not a v<N>/0 play-save slot are ignored.
        put(r"data\7952987A\saves\slot~a\v3\1", &header(500, 100.0));
        put(r"data\7952987A\saves\slot~a\note\0", &header(500, 100.0));
        assert_eq!(tutorial_state(t.path()), Tutorial::Done);
        assert_eq!(state(t.path()).bucket, Some("30-70"));
        // Pure combination: Done, NotDone, Unknown.
        assert_eq!(state_from_headers(&[header(1, 12.0)]), SaveState { bucket: Some("<30"), tutorial: Tutorial::Done });
        assert_eq!(state_from_headers(&[header(1, 0.0)]), SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone });
        assert_eq!(state_from_headers(&[]), SaveState { bucket: None, tutorial: Tutorial::Unknown });
    }
}
