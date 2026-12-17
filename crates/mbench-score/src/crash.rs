// SPDX-License-Identifier: GPL-3.0-or-later
//! Crash classification from the game's merged log (`logs/play.log`, stderr
//! appended by the test script). Pure text in, a code and numbers out; no
//! addresses, no module names, no paths.
//!
//! - `GAME_STALL_CRASH`: the game stopped starting frames (`stall: no frame
//!   begun for N s`) and its own watchdog then ended it with an unhandled
//!   exception (the display going to sleep did this in the first live run).
//! - `GAME_CRASH`: an unhandled exception with no stall line before it.
//! - `GAME_STALL`: a stall line and no exception (the run was cut by the host).

use serde::Serialize;

pub const GAME_STALL_CRASH: &str = "GAME_STALL_CRASH";
pub const GAME_CRASH: &str = "GAME_CRASH";
pub const GAME_STALL: &str = "GAME_STALL";
/// smallfix item 5: the game process ended with `0x887A0005` (DXGI_ERROR_DEVICE_REMOVED:
/// the graphics driver reset) before the world was reached.
pub const DEVICE_REMOVED_LOADING: &str = "DEVICE_REMOVED_LOADING";

/// `0x887A0005` as the launch tool records a process exit code (a signed 32-bit number in
/// PowerShell, or the unsigned value).
const DEVICE_REMOVED_EXIT: [i64; 2] = [0x887A_0005_u32 as i32 as i64, 0x887A_0005];

/// smallfix item 5: [`DEVICE_REMOVED_LOADING`] when the launch tool's `summary.json`
/// (already parsed) says the game exited with `0x887A0005` and the world was never
/// reached (`world_reached_s` null or absent). The exit code comes from `exit_code`, or
/// from a `stop_reason` of the form `exited code <n>`.
pub fn loading_exit_code(summary: &serde_json::Value) -> Option<&'static str> {
    let reached = summary.get("world_reached_s").is_some_and(|w| !w.is_null());
    if reached {
        return None;
    }
    let from_field = summary.get("exit_code").and_then(serde_json::Value::as_i64);
    let from_reason = summary.get("stop_reason").and_then(|r| r.as_str()).and_then(|r| r.strip_prefix("exited code ")).and_then(|n| n.trim().parse::<i64>().ok());
    from_field.or(from_reason).filter(|c| DEVICE_REMOVED_EXIT.contains(c)).map(|_| DEVICE_REMOVED_LOADING)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Crash {
    pub code: &'static str,
    /// The stall's length in seconds as the game logged it.
    pub stall_s: Option<u32>,
    /// `HH:MM:SS` (UTC) of the stall line.
    pub stall_at: Option<String>,
    /// `HH:MM:SS` (UTC) of the last timestamped line before the exception.
    pub crash_at: Option<String>,
    /// The exception code word, e.g. `0xc0000005`.
    pub exception: Option<String>,
}

fn strip_ansi(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d == 'm' {
                    break;
                }
            }
            continue;
        }
        o.push(c);
    }
    o
}

/// `2026-12-13T19:04:24.289578Z ...` to `19:04:24`.
fn hms(line: &str) -> Option<String> {
    let ts = line.split_whitespace().next()?;
    let t = ts.split_once('T')?.1;
    let h = t.get(..8)?;
    let ok = h.bytes().enumerate().all(|(i, c)| if i == 2 || i == 5 { c == b':' } else { c.is_ascii_digit() });
    ok.then(|| h.to_string())
}

pub fn classify(log: &str) -> Option<Crash> {
    classify_for(log, crate::window::DEFAULT_FAMILY)
}

/// [`classify`] for the log of engine family `family` (`<family>: unhandled exception`).
pub fn classify_for(log: &str, family: &str) -> Option<Crash> {
    let unhandled = format!("{family}: unhandled exception ");
    let mut stall: Option<(Option<u32>, Option<String>)> = None;
    let mut last_ts: Option<String> = None;
    let mut exc: Option<(Option<String>, Option<String>)> = None;
    for raw in log.lines() {
        let line = strip_ansi(raw.trim_end_matches('\r'));
        if let Some(t) = hms(&line) {
            last_ts = Some(t);
        }
        if stall.is_none() {
            if let Some(i) = line.find("stall: no frame begun for ") {
                let n: Option<u32> = line[i + "stall: no frame begun for ".len()..].split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok());
                stall = Some((n, hms(&line)));
            }
        }
        if exc.is_none() && line.starts_with(unhandled.as_str()) {
            let code = line[unhandled.len()..].split_whitespace().next().filter(|c| c.len() <= 12 && c.starts_with("0x") && c[2..].bytes().all(|b| b.is_ascii_hexdigit())).map(|c| c.to_ascii_lowercase());
            exc = Some((code, last_ts.clone()));
        }
    }
    match (stall, exc) {
        (Some((s, at)), Some((e, cat))) => Some(Crash { code: GAME_STALL_CRASH, stall_s: s, stall_at: at, crash_at: cat, exception: e }),
        (None, Some((e, cat))) => Some(Crash { code: GAME_CRASH, stall_s: None, stall_at: None, crash_at: cat, exception: e }),
        (Some((s, at)), None) => Some(Crash { code: GAME_STALL, stall_s: s, stall_at: at, crash_at: None, exception: None }),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// smallfix item 5: a game exit with 0x887A0005 before the world gives one plain code.
    #[test]
    fn device_removed_exit_while_loading_is_one_code() {
        let j = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        for s in [
            r#"{"stop_reason":"exited code -2005270523","exit_code":-2005270523,"world_reached_s":null}"#,
            r#"{"stop_reason":"exited code -2005270523"}"#,
            r#"{"stop_reason":"x","exit_code":2289696773}"#,
        ] {
            assert_eq!(loading_exit_code(&j(s)), Some(DEVICE_REMOVED_LOADING), "{s}");
        }
        for s in [
            r#"{"stop_reason":"exited code -2005270523","exit_code":-2005270523,"world_reached_s":42}"#,
            r#"{"stop_reason":"exited code 1","exit_code":1,"world_reached_s":null}"#,
            r#"{"stop_reason":"director end","exit_code":null}"#,
            r#"{"stop_reason":"exited code -2005270522"}"#,
            r#"{}"#,
        ] {
            assert_eq!(loading_exit_code(&j(s)), None, "{s}");
        }
    }

    // The shape of the first live run's merged log (addresses and thread names shortened).
    const LIVE: &str = "\u{1b}[2m2026-12-13T19:04:07.328794Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m larp_hle::spatial_fallback: audio\n\
2026-12-13T19:04:24.289578Z  WARN larp_gpu::stall: stall: no frame begun for 20 s (frame 46533); the submitting thread is between submissions\n\
larp: first-chance exception 0xc0000005 at x.dll+0x23cf683 (write 0x0: nothing mapped there)\n\
  #0  x.dll+0x23cf683\n\
larp: unhandled exception 0xc0000005 at x.dll+0x23cf683 (write 0x0: nothing mapped there)\n";

    #[test]
    fn live_run_is_a_stall_crash() {
        let c = classify(LIVE).unwrap();
        assert_eq!(c.code, GAME_STALL_CRASH);
        assert_eq!(c.stall_s, Some(20));
        assert_eq!(c.stall_at.as_deref(), Some("19:04:24"));
        assert_eq!(c.crash_at.as_deref(), Some("19:04:24"));
        assert_eq!(c.exception.as_deref(), Some("0xc0000005"));
    }

    #[test]
    fn crash_without_stall_and_stall_without_crash() {
        let only_exc = "2026-12-13T10:00:01.000000Z  INFO a: b\nlarp: unhandled exception 0xC0000094 at y\n";
        let c = classify(only_exc).unwrap();
        assert_eq!((c.code, c.exception.as_deref(), c.crash_at.as_deref()), (GAME_CRASH, Some("0xc0000094"), Some("10:00:01")));
        let only_stall = "2026-12-13T10:00:01.000000Z  WARN larp_gpu::stall: stall: no frame begun for 35 s (frame 1)\n";
        assert_eq!(classify(only_stall).unwrap().code, GAME_STALL);
    }

    #[test]
    fn a_first_chance_exception_alone_is_not_a_crash() {
        assert_eq!(classify("larp: first-chance exception 0xc0000005 at x\n2026-12-13T10:00:01.000000Z INFO ok\n"), None);
        assert_eq!(classify(""), None);
    }

    #[test]
    fn odd_exception_text_is_not_carried() {
        let c = classify("larp: unhandled exception C:\\secret\\path at y\n").unwrap();
        assert_eq!(c.exception, None);
    }
}
