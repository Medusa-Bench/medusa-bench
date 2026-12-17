// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-8 (PLAN-S6 §7, R1-15): `analyze-vh` on the committed synthetic logs
//! under `fixtures/vh/logs/` (built from the format strings of ViceHook's
//! `src/core.cpp` / `src/console.cpp` at the pin; no real path), plus the
//! fail-closed inputs built in memory or written by the test kit into a
//! test temp dir. Also the R1-15 coordinate-sentinel test and its negative
//! probe, and the S6-12 / R1-15 fixture check.

use mbench_core::privacy::{NeedleKind, Needles};
use mbench_testkit as tk;
use mbench_vicehook::log::{self, analyze, decode, Analysis, FileStatus};
use std::path::PathBuf;

#[path = "common/cases.rs"]
mod cases;
use cases::{assert_no_sentinel, SENTINELS};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("vh")
}

fn fx(name: &str) -> Vec<String> {
    let b = std::fs::read(dir().join("logs").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    decode(&b).unwrap()
}

fn codes(a: &Analysis) -> Vec<(&'static str, u32)> {
    a.codes.iter().map(|c| (c.code, c.count)).collect()
}

fn code(a: &Analysis, c: &str) -> u32 {
    a.codes.iter().find(|x| x.code == c).map_or(0, |x| x.count)
}

fn json(a: &Analysis) -> String {
    serde_json::to_string_pretty(a).unwrap()
}

/// S6-8: a clean session.
#[test]
fn s6_8_clean_session() {
    let a = analyze(Ok(fx("hook-clean.txt")), Ok(fx("console-clean.txt")));
    assert_eq!(a.exit(), 0);
    assert!(a.codes.is_empty(), "{:?}", codes(&a));
    let h = a.hook.as_ref().unwrap();
    assert_eq!(h.version.as_deref(), Some("0.6.0"));
    assert_eq!((h.build_known, h.natives_bound, h.tick_hook, h.ready, h.no_asi_plugins), (Some(true), Some(6829), true, true, true));
    assert_eq!(h.tick_rates, [30.0, 29.9]);
    assert_eq!((h.thread_elections, h.faults, h.unparsed), (1, 0, 0));
    let c = a.console.as_ref().unwrap();
    assert_eq!((c.sessions, c.segments.len(), c.unparsed, c.typed_lines), (1, 2, 0, 0));
    let s = &c.segments[0];
    assert_eq!((s.id.as_deref(), s.results_from, s.first_result, s.results, s.lines, s.lines_run, s.index_shift), (Some("fx-clean"), Some(1), Some(1), 6, 8, 8, false));
    let fc = s.int_series.iter().find(|x| x.native == "GET_FRAME_COUNT").unwrap();
    assert_eq!((fc.readbacks, fc.delta_min, fc.delta_max, fc.delta_mean, fc.deltas_of_one), (3, Some(1), Some(2), Some(1.5), 1));
    let gt = s.int_series.iter().find(|x| x.native == "GET_GAME_TIMER").unwrap();
    assert_eq!((gt.readbacks, gt.delta_min), (2, Some(216)));
    // The empty-file stop segment.
    assert_eq!((c.segments[1].lines, c.segments[1].id.as_deref()), (0, None));
    let human = log::human(&a);
    assert!(human.contains("version 0.6.0, build known, natives bound 6829, tick hook yes, ready yes"), "{human}");
    assert!(human.contains("codes: none"));
    // No path from the version line or the plugin line leaves.
    assert!(!human.contains("fixture\\mods") && !json(&a).contains("fixture"), "a path leaked");
}

/// S6-8: each fault kind → VICEHOOK_FAULT; stays off → VH_OFF;
/// re-election → VH_THREAD_REELECTED; `plugin … loaded` → VH_PLUGIN_LOADED.
#[test]
fn s6_8_each_event_line() {
    let base = fx("hook-clean.txt");
    let events = fx("hook-events.txt");
    let want = ["VICEHOOK_FAULT", "VICEHOOK_FAULT", "VICEHOOK_FAULT", "VICEHOOK_FAULT", "VH_THREAD_REELECTED", "VH_PLUGIN_LOADED", "VH_OFF"];
    assert_eq!(events.len(), want.len());
    for (l, w) in events.iter().zip(want) {
        let mut lines = base.clone();
        lines.push(l.clone());
        let a = analyze(Ok(lines), Err(FileStatus::Missing));
        assert_eq!(codes(&a), [(w, 1)], "{l}");
        assert_eq!(a.exit(), 0);
    }
    let a = analyze(Ok(fx("hook-off.txt")), Err(FileStatus::Missing));
    assert_eq!(codes(&a), [("VH_OFF", 1)]);
    assert!(!a.hook.as_ref().unwrap().tick_hook);
    let a = analyze(Ok(fx("hook-unknown-build.txt")), Err(FileStatus::Missing));
    assert_eq!(codes(&a), [("VH_BUILD_UNKNOWN", 1)]);
    // Console errors and console faults.
    let a = analyze(Err(FileStatus::Missing), Ok(fx("console-errors.txt")));
    assert_eq!(code(&a, "VH_SCRIPT_ERROR"), 2);
    assert_eq!(code(&a, "VICEHOOK_FAULT"), 1);
    let s = &a.console.as_ref().unwrap().segments[0];
    assert_eq!((s.errors, s.faults, s.first_result, s.index_shift), (2, 1, Some(1), false));
}

/// S6-8: a segment whose first result is `$3` for a `results-from=1`
/// script → VH_SCRIPT_INDEX_SHIFT; two appended sessions → two segments; an
/// unknown line → unparsed +1.
#[test]
fn s6_8_shift_sessions_unparsed() {
    let a = analyze(Err(FileStatus::Missing), Ok(fx("console-shift.txt")));
    assert_eq!(codes(&a), [("VH_SCRIPT_INDEX_SHIFT", 1)]);
    let c = a.console.as_ref().unwrap();
    assert_eq!((c.typed_lines, c.results_outside_segments), (2, 2));
    assert_eq!((c.segments[0].results_from, c.segments[0].first_result, c.segments[0].index_shift), (Some(1), Some(3), true));
    assert!(log::human(&a).contains("INDEX SHIFT"));

    let a = analyze(Err(FileStatus::Missing), Ok(fx("console-two-sessions.txt")));
    let c = a.console.as_ref().unwrap();
    assert_eq!((c.sessions, c.segments.len()), (2, 2));
    assert_eq!((c.segments[0].session, c.segments[1].session), (1, 2));
    assert_eq!((c.segments[0].id.as_deref(), c.segments[1].id.as_deref()), (Some("fx-one"), Some("fx-two")));
    assert!(a.codes.is_empty(), "{:?}", codes(&a));

    for (hook, console) in [(true, false), (false, true)] {
        let mut h = fx("hook-clean.txt");
        let mut c = fx("console-clean.txt");
        if hook {
            h.push("[12:02:00.000] something new happened".into());
        }
        if console {
            c.push("[2026-12-11 12:02:00] something new happened".into());
        }
        let a = analyze(Ok(h), Ok(c));
        assert_eq!(codes(&a), [("VH_UNPARSED", 1)]);
        assert_eq!(a.exit(), 0);
    }
    // A line without the timestamp prefix is unparsed too.
    let mut h = fx("hook-clean.txt");
    h.push("ViceHook 0.6.0 in X:\\elsewhere".into());
    assert_eq!(analyze(Ok(h), Err(FileStatus::Missing)).hook.unwrap().unparsed, 1);
}

/// S6-8: fail-closed inputs, in memory and through the file reader.
#[test]
fn s6_8_fail_closed() {
    let ten_mb = vec![b'a'; 10 * 1024 * 1024];
    assert_eq!(decode(&ten_mb).unwrap_err(), FileStatus::TooLarge);
    let long_line = [b"[12:00:00.000] ".as_slice(), &vec![b'x'; 70 * 1024]].concat();
    assert_eq!(decode(&long_line).unwrap_err(), FileStatus::LineTooLong);
    let utf16: Vec<u8> = [0xFFu8, 0xFE].into_iter().chain("[12:00:00.000] ready: x\n".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
    assert_eq!(decode(&utf16).unwrap_err(), FileStatus::Encoding);
    let utf16_nobom: Vec<u8> = "[12:00:00.000] ready: x\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    assert_eq!(decode(&utf16_nobom).unwrap_err(), FileStatus::Encoding);
    assert_eq!(decode(b"\xff\xff\xffbad").unwrap_err(), FileStatus::Encoding);

    let t = tk::temp();
    tk::put(t.path(), "ViceHook.log", &ten_mb);
    tk::put(t.path(), "ViceConsole.log", &utf16);
    let a = log::analyze_dir(t.path());
    assert_eq!((a.hook_log, a.console_log, a.exit()), (FileStatus::TooLarge, FileStatus::Encoding, 3));
    assert_eq!(codes(&a), [("VH_LOG_TOO_LARGE", 1), ("VH_LOG_ENCODING", 1)]);
    assert!(a.hook.is_none() && a.console.is_none(), "no partial result from a refused file");

    let empty = tk::temp();
    let a = log::analyze_dir(empty.path());
    assert_eq!((a.hook_log, a.console_log, a.exit()), (FileStatus::Missing, FileStatus::Missing, 2));
    // A folder named like the log is not a plain file.
    tk::mkdir(empty.path(), "ViceHook.log");
    assert_eq!(log::analyze_dir(empty.path()).hook_log, FileStatus::Unreadable);
}

/// S6-8: the shareable JSON and human output pass the privacy self-test
/// with a `C:\Users\<needle>` path planted in the version line.
#[test]
fn s6_8_privacy_planted_path() {
    let mut h = fx("hook-clean.txt");
    h[0] = "[12:00:00.001] ViceHook 0.6.0 in C:\\Users\\zqxneedle\\Games\\Larp\\mods".into();
    h.push("[12:00:05.340] no .asi plugins in C:\\Users\\zqxneedle\\mods (ViceMenu.asi and other plugins go beside ViceHook.dll)".into());
    let a = analyze(Ok(h), Ok(fx("console-clean.txt")));
    assert_eq!(a.hook.as_ref().unwrap().version.as_deref(), Some("0.6.0"));
    let mut n = Needles::base();
    n.add(NeedleKind::Username, "zqxneedle");
    n.add(NeedleKind::UserProfile, "C:\\Users\\zqxneedle");
    for out in [json(&a), log::human(&a)] {
        assert!(n.self_test(out.as_bytes()).is_empty(), "privacy hit:\n{out}");
    }
    // Negative probe: the same needles catch the planted line itself.
    assert!(!n.self_test(b"ViceHook 0.6.0 in C:\\Users\\zqxneedle\\Games").is_empty());
}

/// R1-15 (S6-8 addition): sentinel readbacks of all four vector natives
/// leave only distances; the expected distances appear. Negative probe:
/// the assertion fails on an output that holds a sentinel.
#[test]
fn r1_15_coordinate_sentinels() {
    let a = analyze(Ok(fx("hook-clean.txt")), Ok(fx("console-sentinel.txt")));
    let j = json(&a);
    let h = log::human(&a);
    assert_no_sentinel(&j).unwrap();
    assert_no_sentinel(&h).unwrap();
    let s = &a.console.as_ref().unwrap().segments[0];
    let step = |n: &str| s.vec_series.iter().find(|x| x.native == n).map(|x| (x.readbacks, x.step_min, x.step_max)).unwrap();
    assert_eq!(step("GET_CAM_COORD"), (2, Some(5.0), Some(5.0)));
    assert_eq!(step("GET_FINAL_RENDERED_CAM_COORD"), (2, Some(12.0), Some(12.0)));
    assert_eq!(step("GET_ENTITY_COORDS"), (2, Some(0.0), Some(0.0)));
    assert_eq!(step("GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"), (2, Some(5.0), Some(5.0)));
    assert!(h.contains("GET_CAM_COORD: 2 readbacks, step distance 5..5 m (mean 5)"), "{h}");
    assert!(h.contains("GET_FINAL_RENDERED_CAM_COORD: 2 readbacks, step distance 12..12 m"), "{h}");
    assert!(j.contains("\"step_max\": 12.0"), "{j}");
    // Negative probes.
    assert!(assert_no_sentinel("segment 1: (-1234.57, 1, 2)").is_err());
    assert!(assert_no_sentinel("x 4322 y").is_err());
    assert!(assert_no_sentinel("2480.135").is_err());
    assert!(assert_no_sentinel("step distance 5..5 m").is_ok());
}

/// Every decimal number with a fraction in `text` (`-?\d+\.\d+`).
fn decimals(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit() && b[i - 1] != b'.') {
            let start = if i > 0 && b[i - 1] == b'-' { i - 1 } else { i };
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                let mut k = j + 1;
                while k < b.len() && b[k].is_ascii_digit() {
                    k += 1;
                }
                out.push(text[start..k].to_string());
                i = k;
                continue;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

fn fixture_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for sub in ["logs", "scripts"] {
        for e in std::fs::read_dir(dir().join(sub)).unwrap() {
            v.push(e.unwrap().path());
        }
    }
    v.sort();
    v
}

/// S6-12 / R1-15: no file under `fixtures/vh/` holds a coordinate-like
/// number other than an offset ≤ 200 or a listed sentinel (in its 2-decimal
/// console form), no `C:\Users` path, and no prose: every script fixture
/// passes the checker, every log fixture parses with nothing unparsed.
#[test]
fn s6_12_fixture_hygiene() {
    let allowed: Vec<String> = SENTINELS.iter().map(|s| format!("{s:.2}")).collect();
    let files = fixture_files();
    assert!(files.len() >= 17, "{}", files.len());
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        for d in decimals(&text) {
            let v: f64 = d.parse().unwrap();
            assert!(v.abs() <= 200.0 || allowed.contains(&d), "{}: coordinate-like {d}", p.display());
        }
        assert!(!text.to_lowercase().contains("\\users\\"), "{}", p.display());
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".run") {
            continue; // checked by s6_5 (each passes `vh script check`)
        }
        let lines = decode(text.as_bytes()).unwrap();
        let a = if name.starts_with("hook-") { analyze(Ok(lines), Err(FileStatus::Missing)) } else { analyze(Err(FileStatus::Missing), Ok(lines)) };
        assert_eq!(code(&a, "VH_UNPARSED"), 0, "{name}: unparsed line (prose?)");
    }
    // Probe: the scan finds a planted coordinate and ignores small offsets.
    assert_eq!(decimals("me 3.5 -12.25 0 (-1234.57, 4321.77, 2468.14) 0.6.0"), ["3.5", "-12.25", "-1234.57", "4321.77", "2468.14", "0.6"]);
}

/// FIX-2: the informational election line and the hook's own script
/// registration are not plugin loads; only a real `plugin X loaded` is.
#[test]
fn fix2_informational_lines_are_not_plugin_loads() {
    let base = fx("hook-clean.txt");
    for l in [
        "[12:02:00.000] plugin scripts run in game script thread 7 (calls on 36 of 60 frames, 3 threads seen)",
        "[12:02:00.000] script registered by module 00007FF9042D0000",
    ] {
        let mut lines = base.clone();
        lines.push(l.to_string());
        let a = analyze(Ok(lines), Err(FileStatus::Missing));
        assert_eq!(code(&a, "VH_PLUGIN_LOADED"), 0, "{l}");
        assert_eq!(a.hook.as_ref().unwrap().unparsed, 0, "{l}");
    }
    let mut lines = base;
    lines.push("[12:02:00.000] plugin Real.asi loaded".to_string());
    let a = analyze(Ok(lines), Err(FileStatus::Missing));
    assert_eq!(code(&a, "VH_PLUGIN_LOADED"), 1);
}
