// SPDX-License-Identifier: GPL-3.0-or-later
//! Crash records: what a game exit most likely was, in plain words. The decision
//! ([`classify`]) is a pure function over [`Evidence`]; [`evidence_from_dir`] reads
//! the evidence a run already left in its folder (`os-events.json`) and writes
//! nothing. An exit with no evidence is never called a crash.

use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The graphics driver reset or the device was removed (often out of video memory).
    DeviceRemoved,
    AccessViolation,
    /// Out of system memory or commit.
    OutOfMemory,
    /// The game's own fail-fast (stack buffer overrun, abort).
    FailFast,
    /// The run was ended by its time limit.
    Timeout,
    /// An exception code this tool has no words for.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: Kind,
    pub title: &'static str,
    pub plain: &'static str,
    /// What to try.
    pub hint: &'static str,
    /// The card's memory budget also fell during the run, which supports the video-memory reading.
    pub vram_pressure: bool,
}

/// Everything known about how a run ended. Empty means "nothing wrong seen".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    /// Display driver resets (Windows event 4101) inside the run window.
    pub tdr_events: usize,
    /// Exception codes seen (the game's crash log or Windows error reports), any case, with or without `0x`.
    pub exception_codes: Vec<String>,
    /// The game or the run log said the graphics device was removed.
    pub device_removed_logged: bool,
    /// A scene's video-memory budget fell 5 % or more.
    pub vram_drop: bool,
    /// Refusal or ending codes of the run (for example `LAUNCH_BUDGET_REACHED`).
    pub run_codes: Vec<String>,
    /// The game logged a crash of some kind.
    pub game_crashed: bool,
}

fn norm(code: &str) -> String {
    let c = code.trim().to_ascii_lowercase();
    c.strip_prefix("0x").unwrap_or(&c).to_string()
}

fn has(e: &Evidence, codes: &[&str]) -> bool {
    e.exception_codes.iter().any(|c| {
        let c = norm(c);
        codes.iter().any(|k| c == *k || c.ends_with(k))
    })
}

/// The most likely reading, or `None` when the evidence shows no crash or stop.
pub fn classify(e: &Evidence) -> Option<Record> {
    let rec = |kind, title, plain, hint| Some(Record { kind, title, plain, hint, vram_pressure: e.vram_drop });
    if e.device_removed_logged || e.tdr_events > 0 || has(e, &["887a0005", "887a0006", "887a0007", "887a0020"]) {
        let (plain, hint) = if e.vram_drop {
            ("The graphics driver reset or the card was removed, and the card's video memory budget fell during the run. This is most likely the card running out of video memory (VRAM).", "Lower the resolution or the upscaler quality, close other programs that use the graphics card, then run again.")
        } else {
            ("The graphics driver reset or the card was removed. The usual cause is the card running out of video memory (VRAM), a driver fault, or too much overclock.", "Lower the resolution or the upscaler quality, remove any overclock, update the graphics driver, then run again.")
        };
        return rec(Kind::DeviceRemoved, "Graphics device removed", plain, hint);
    }
    if has(e, &["c0000005"]) {
        return rec(Kind::AccessViolation, "Access violation", "The game touched memory it should not have and Windows ended it. This is a fault in the game or in an add-on it loaded, not in your PC.", "Run again. If it repeats at the same place, press Copy diagnostics on the Logs page and report it.");
    }
    if has(e, &["c0000017", "c000012d", "c00000fd"]) {
        return rec(Kind::OutOfMemory, "Out of memory", "Windows had no memory left for the game (system memory or the page file ran out).", "Close other programs, make sure the page file is on automatic, then run again.");
    }
    if has(e, &["c0000409", "c0000374"]) {
        return rec(Kind::FailFast, "The game stopped itself", "The game detected a corrupt state and ended itself (a fail-fast or heap corruption).", "Run again. If it repeats, press Copy diagnostics on the Logs page and report it.");
    }
    if e.run_codes.iter().any(|c| c.contains("TIMEOUT") || c == "LAUNCH_BUDGET_REACHED" || c == "LAUNCH_BUDGET_EXCEEDED") {
        return rec(Kind::Timeout, "Run timed out", "The run hit its time limit before it finished, so the game was ended. A slow load, a hang or a stuck scene can cause this.", "Close other programs, make sure the game window stays visible, then run again.");
    }
    if !e.exception_codes.is_empty() || e.game_crashed {
        return rec(Kind::Other, "The game crashed", "The game logged a crash that this tool has no plain reading for.", "Press Copy diagnostics on the Logs page and report it with the code.");
    }
    None
}

/// Read what `os-events.json` in a run folder says (missing or odd files give nothing).
pub fn evidence_from_dir(dir: &Path) -> Evidence {
    let mut e = Evidence::default();
    let p = dir.join(crate::osevents::FILE);
    if !crate::fsread::is_plain_file(&p) {
        return e;
    }
    let Ok(b) = crate::fsread::read_capped(&p, 2 * 1024 * 1024) else { return e };
    let Ok(v) = serde_json::from_slice::<Value>(&b) else { return e };
    e.tdr_events = v.get("display_tdr_4101").and_then(Value::as_u64).unwrap_or(0) as usize;
    for ev in v.get("events").and_then(Value::as_array).into_iter().flatten() {
        if ev.get("event_id").and_then(Value::as_u64) != Some(1000) {
            continue;
        }
        for d in ev.get("data").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            let n = norm(d);
            if n.len() == 8 && n.bytes().all(|c| c.is_ascii_hexdigit()) && !e.exception_codes.contains(&d.to_string()) {
                e.exception_codes.push(d.to_string());
            }
        }
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(f: impl FnOnce(&mut Evidence)) -> Evidence {
        let mut e = Evidence::default();
        f(&mut e);
        e
    }

    #[test]
    fn nothing_seen_is_not_a_crash() {
        assert_eq!(classify(&Evidence::default()), None);
    }

    #[test]
    fn device_removed_is_likely_vram_and_says_more_with_a_budget_drop() {
        let a = classify(&ev(|e| e.tdr_events = 1)).unwrap();
        assert_eq!(a.kind, Kind::DeviceRemoved);
        assert!(!a.vram_pressure && a.plain.contains("VRAM"));
        let b = classify(&ev(|e| {
            e.device_removed_logged = true;
            e.vram_drop = true;
        }))
        .unwrap();
        assert!(b.vram_pressure && b.plain.contains("most likely the card running out"));
        assert_eq!(classify(&ev(|e| e.exception_codes = vec!["0x887A0005".into()])).unwrap().kind, Kind::DeviceRemoved);
    }

    #[test]
    fn exception_codes_map_with_or_without_prefix_and_case() {
        let k = |c: &str| classify(&ev(|e| e.exception_codes = vec![c.into()])).unwrap().kind;
        assert_eq!(k("0xc0000005"), Kind::AccessViolation);
        assert_eq!(k("C0000005"), Kind::AccessViolation);
        assert_eq!(k("c0000017"), Kind::OutOfMemory);
        assert_eq!(k("c0000409"), Kind::FailFast);
        assert_eq!(k("e0434352"), Kind::Other);
    }

    #[test]
    fn timeout_comes_from_the_ending_code_and_loses_to_a_real_crash() {
        let t = classify(&ev(|e| e.run_codes = vec!["LAUNCH_BUDGET_REACHED".into()])).unwrap();
        assert_eq!(t.kind, Kind::Timeout);
        let both = classify(&ev(|e| {
            e.run_codes = vec!["LAUNCH_BUDGET_REACHED".into()];
            e.exception_codes = vec!["c0000005".into()];
        }))
        .unwrap();
        assert_eq!(both.kind, Kind::AccessViolation);
        assert_eq!(classify(&ev(|e| e.run_codes = vec!["RUN_STOPPED".into()])), None, "a stop you asked for is not a crash");
    }

    #[test]
    fn game_crashed_without_a_code_is_other() {
        assert_eq!(classify(&ev(|e| e.game_crashed = true)).unwrap().kind, Kind::Other);
    }

    #[test]
    fn plain_texts_have_no_paths() {
        for e in [ev(|e| e.tdr_events = 1), ev(|e| e.exception_codes = vec!["c0000005".into()]), ev(|e| e.exception_codes = vec!["c0000017".into()]), ev(|e| e.exception_codes = vec!["c0000409".into()]), ev(|e| e.run_codes = vec!["LAUNCH_BUDGET_REACHED".into()]), ev(|e| e.game_crashed = true)] {
            let r = classify(&e).unwrap();
            for t in [r.title, r.plain, r.hint] {
                assert!(t.is_ascii() && !t.contains('\\') && !t.contains(":/"), "{t}");
            }
        }
    }

    #[test]
    fn reads_os_events_from_a_run_folder_and_tolerates_junk() {
        let t = mbench_testkit::temp();
        assert_eq!(evidence_from_dir(t.path()), Evidence::default());
        let json = r#"{"schema":"mbench-os-events/1","display_tdr_4101":2,"events":[{"log":"Application","provider":"Application Error","event_id":1000,"time_utc":"x","level":2,"data":["larp.exe","1.0","larp-gpu.dll","0xc0000005","7f"]}]}"#;
        mbench_testkit::put(t.path(), "os-events.json", json);
        let e = evidence_from_dir(t.path());
        assert_eq!(e.tdr_events, 2);
        assert!(e.exception_codes.iter().any(|c| norm(c) == "c0000005"));
        assert_eq!(classify(&e).unwrap().kind, Kind::DeviceRemoved, "the driver reset wins over the access violation");
        let j = mbench_testkit::temp();
        mbench_testkit::put(j.path(), "os-events.json", "not json");
        assert_eq!(evidence_from_dir(j.path()), Evidence::default());
    }
}
