// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only Windows event evidence for a run window (R25 §2.1 item 5),
//! written as `os-events.json` (`mbench-os-events/1`).
//!
//! Events kept: System/`Display` 4101 (the display driver stopped responding
//! and recovered: TDR), Application/`Application Error` 1000 and
//! Application/`Windows Error Reporting` 1001 for the game exe (or a
//! `LiveKernelEvent` report). The Windows Event Log API (`wevtapi.dll`,
//! `EvtQuery`/`EvtNext`/`EvtRender`/`EvtClose`) is loaded at run time from
//! System32 like `dxgi.dll` in `sys.rs`, so the import table stays unchanged.
//! This module only reads: it never touches WER, DRED or any setting.
//!
//! Only whitelisted fields leave the event XML (id, provider, UTC time,
//! level, a few data items); any data item that looks like a path is cut to
//! its file name, and no computer name, SID or user name is kept.

use serde::Serialize;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

pub const SCHEMA: &str = "mbench-os-events/1";
pub const FILE: &str = "os-events.json";
/// Hard limit on events kept per query.
const MAX_PER_QUERY: usize = 50;
const MAX_ITEM_LEN: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OsEvent {
    pub log: &'static str,
    pub provider: String,
    pub event_id: u32,
    /// `YYYY-MM-DDTHH:MM:SS.mmmZ`
    pub time_utc: String,
    pub level: Option<u32>,
    /// Whitelisted data items (paths cut to file names).
    pub data: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OsEvents {
    pub schema: &'static str,
    pub window_start_utc: String,
    pub window_end_utc: String,
    pub game_exes: Vec<String>,
    /// `true` when the event log could be queried at all.
    pub queried: bool,
    pub display_tdr_4101: usize,
    pub app_error_1000: usize,
    pub wer_1001: usize,
    pub events: Vec<OsEvent>,
}

impl OsEvents {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialize") + "\n"
    }
}

/// `ms` since the Unix epoch as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn iso_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's civil-from-days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, (rem % 3600) / 60, rem % 60, ms % 1000)
}

fn time_clause(start: &str, end: &str) -> String {
    format!("TimeCreated[@SystemTime>='{start}' and @SystemTime<='{end}']")
}

/// The XPath filters, as `(channel, query)`.
pub fn queries(start: &str, end: &str) -> Vec<(&'static str, &'static str, String)> {
    let t = time_clause(start, end);
    vec![
        ("System", "display", format!("*[System[Provider[@Name='Display'] and EventID=4101 and {t}]]")),
        ("Application", "app", format!("*[System[Provider[@Name='Application Error'] and EventID=1000 and {t}]]")),
        ("Application", "wer", format!("*[System[Provider[@Name='Windows Error Reporting'] and EventID=1001 and {t}]]")),
    ]
}

fn tag_attr<'a>(xml: &'a str, tag: &str, attr: &str) -> Option<&'a str> {
    let i = xml.find(&format!("<{tag} "))?;
    let rest = &xml[i..xml[i..].find('>').map(|e| i + e)?];
    let j = rest.find(&format!("{attr}='")).map(|j| (j, '\'')).or_else(|| rest.find(&format!("{attr}=\"")).map(|j| (j, '"')))?;
    let from = j.0 + attr.len() + 2;
    let len = rest[from..].find(j.1)?;
    Some(&rest[from..from + len])
}

fn tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = xml.find(&format!("<{tag}>")).map(|i| i + tag.len() + 2).or_else(|| {
        let i = xml.find(&format!("<{tag} "))?;
        Some(i + xml[i..].find('>')? + 1)
    })?;
    let len = xml[open..].find(&format!("</{tag}>"))?;
    Some(&xml[open..open + len])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// A data item cut to a safe form: a path becomes its file name; cut to
/// [`MAX_ITEM_LEN`] chars.
pub fn safe_item(s: &str) -> String {
    let s = s.trim();
    let looks_path = s.contains(":\\") || s.contains(":/") || s.starts_with("\\\\") || s.contains('\\');
    let t = if looks_path { s.rsplit(['\\', '/']).next().unwrap_or("") } else { s };
    t.chars().filter(|c| !c.is_control()).take(MAX_ITEM_LEN).collect()
}

fn data_items(xml: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<Data") {
        let after = &rest[i..];
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            v.push(String::new());
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</Data>") else { break };
        v.push(unescape(&body[..end]));
        rest = &body[end + 7..];
    }
    v
}

/// Parse one rendered event. `kind` is the query kind (`display`, `app`, `wer`).
/// Returns `None` when the event is not about one of `exes` (app and wer kinds; a WER
/// `LiveKernelEvent` report is kept for any process).
pub fn parse_event(xml: &str, kind: &str, exes: &[&str]) -> Option<OsEvent> {
    let provider = unescape(tag_attr(xml, "Provider", "Name")?);
    let event_id: u32 = tag_text(xml, "EventID")?.trim().parse().ok()?;
    let time_utc = tag_attr(xml, "TimeCreated", "SystemTime")?.to_string();
    let level = tag_text(xml, "Level").and_then(|l| l.trim().parse().ok());
    let items = data_items(xml);
    let exes_l: Vec<String> = exes.iter().map(|e| e.to_ascii_lowercase()).collect();
    let about_exe = items.iter().any(|d| {
        let d = d.to_ascii_lowercase();
        exes_l.iter().any(|e| !e.is_empty() && d.contains(e.as_str()))
    });
    let (log, data): (&'static str, Vec<String>) = match kind {
        "display" => ("System", Vec::new()),
        "app" => {
            if !about_exe {
                return None;
            }
            // 0 app, 1 version, 3 faulting module, 6 exception code, 7 offset.
            ("Application", [0usize, 1, 3, 6, 7].iter().filter_map(|&i| items.get(i)).map(|d| safe_item(d)).collect())
        }
        "wer" => {
            let live_kernel = items.iter().any(|d| d.eq_ignore_ascii_case("LiveKernelEvent"));
            if !about_exe && !live_kernel {
                return None;
            }
            // 2 event name, then the first parameters.
            ("Application", items.iter().skip(2).take(6).map(|d| safe_item(d)).collect())
        }
        _ => return None,
    };
    Some(OsEvent { log, provider, event_id, time_utc, level, data })
}

type EvtQuery = unsafe extern "system" fn(isize, PCWSTR, PCWSTR, u32) -> isize;
type EvtNext = unsafe extern "system" fn(isize, u32, *mut isize, u32, u32, *mut u32) -> i32;
type EvtRender = unsafe extern "system" fn(isize, isize, u32, u32, *mut c_void, *mut u32, *mut u32) -> i32;
type EvtClose = unsafe extern "system" fn(isize) -> i32;

struct Api {
    query: EvtQuery,
    next: EvtNext,
    render: EvtRender,
    close: EvtClose,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn load_api() -> Option<Api> {
    let dll = wide("wevtapi.dll");
    // SAFETY: System32-only search, as for dxgi.dll in sys.rs; stays loaded.
    let h = unsafe { LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    macro_rules! sym {
        ($n:literal, $t:ty) => {{
            // SAFETY: static NUL-terminated name; the signature is the documented one.
            let p = unsafe { GetProcAddress(h, windows::core::s!($n)) }?;
            // SAFETY: the exported function has exactly this signature.
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p) }
        }};
    }
    Some(Api { query: sym!("EvtQuery", EvtQuery), next: sym!("EvtNext", EvtNext), render: sym!("EvtRender", EvtRender), close: sym!("EvtClose", EvtClose) })
}

fn run_query(api: &Api, channel: &str, kind: &str, xpath: &str, exes: &[&str], out: &mut Vec<OsEvent>) -> bool {
    const CHANNEL_PATH: u32 = 0x1;
    const REVERSE: u32 = 0x200;
    const RENDER_XML: u32 = 1;
    let (c, q) = (wide(channel), wide(xpath));
    // SAFETY: valid NUL-terminated wide strings; a null session is the local machine.
    let h = unsafe { (api.query)(0, PCWSTR(c.as_ptr()), PCWSTR(q.as_ptr()), CHANNEL_PATH | REVERSE) };
    if h == 0 {
        return false;
    }
    let mut kept = 0usize;
    'outer: loop {
        let mut evs = [0isize; 16];
        let mut got = 0u32;
        // SAFETY: `evs` holds 16 handles; `got` is a valid out-pointer.
        if unsafe { (api.next)(h, 16, evs.as_mut_ptr(), 1000, 0, &mut got) } == 0 || got == 0 {
            break;
        }
        for &e in &evs[..got as usize] {
            let mut used = 0u32;
            let mut props = 0u32;
            // SAFETY: first call sizes the buffer (fails with a size error by design).
            unsafe { (api.render)(0, e, RENDER_XML, 0, std::ptr::null_mut(), &mut used, &mut props) };
            if used > 0 && used <= 1 << 20 {
                let mut buf = vec![0u16; used as usize / 2 + 1];
                // SAFETY: `buf` is at least `used` bytes.
                let ok = unsafe { (api.render)(0, e, RENDER_XML, used, buf.as_mut_ptr() as *mut c_void, &mut used, &mut props) } != 0;
                if ok {
                    let n = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
                    if let Some(ev) = parse_event(&String::from_utf16_lossy(&buf[..n]), kind, exes) {
                        out.push(ev);
                        kept += 1;
                    }
                }
            }
            // SAFETY: handle returned by EvtNext.
            unsafe { (api.close)(e) };
            if kept >= MAX_PER_QUERY {
                break 'outer;
            }
        }
    }
    // SAFETY: handle returned by EvtQuery.
    unsafe { (api.close)(h) };
    true
}

/// Query the three event kinds between `start_ms` and `end_ms` (ms since the
/// Unix epoch), for the game exe names `exes`. Read-only.
pub fn collect(start_ms: u64, end_ms: u64, exes: &[&str]) -> OsEvents {
    let (s, e) = (iso_utc(start_ms), iso_utc(end_ms));
    let mut events = Vec::new();
    let mut queried = false;
    if let Some(api) = load_api() {
        for (ch, kind, q) in queries(&s, &e) {
            queried |= run_query(&api, ch, kind, &q, exes, &mut events);
        }
    }
    events.sort_by(|a, b| a.time_utc.cmp(&b.time_utc));
    let count = |id: u32| events.iter().filter(|v| v.event_id == id).count();
    OsEvents { schema: SCHEMA, window_start_utc: s, window_end_utc: e, game_exes: exes.iter().map(|e| e.to_string()).collect(), queried, display_tdr_4101: count(4101), app_error_1000: count(1000), wer_1001: count(1001), events }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TDR: &str = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Display'/><EventID>4101</EventID><Level>3</Level><TimeCreated SystemTime='2026-12-14T10:00:01.123456700Z'/><Computer>SECRET-PC</Computer><Security UserID='S-1-5-21-1'/></System><EventData><Data>\\Device\\Video3</Data></EventData></Event>";
    const APPERR: &str = "<Event><System><Provider Name='Application Error'/><EventID Qualifiers='0'>1000</EventID><Level>2</Level><TimeCreated SystemTime='2026-12-14T10:05:00.000Z'/><Computer>SECRET-PC</Computer></System><EventData><Data>game_scarlett_master.exe</Data><Data>1.0.2.1</Data><Data>5f</Data><Data>larp.dll</Data><Data>1</Data><Data>2</Data><Data>c0000005</Data><Data>0000000000abcdef</Data><Data>1234</Data><Data>C:\\Users\\bob\\Games\\game_scarlett_master.exe</Data></EventData></Event>";

    #[test]
    fn iso_time() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(1_781_431_200_123), "2026-06-14T10:00:00.123Z");
        assert_eq!(iso_utc(1_765_706_400_000), "2025-12-14T10:00:00.000Z");
    }

    #[test]
    fn query_text() {
        let q = queries("A", "B");
        assert_eq!(q.len(), 3);
        assert!(q[0].2.contains("EventID=4101") && q[0].2.contains("@SystemTime>='A'") && q[0].2.contains("@SystemTime<='B'"));
        assert!(q[1].2.contains("Application Error") && q[2].2.contains("Windows Error Reporting"));
    }

    #[test]
    fn tdr_keeps_no_identity() {
        let e = parse_event(TDR, "display", &["game_scarlett_master.exe"]).unwrap();
        assert_eq!((e.event_id, e.provider.as_str(), e.level), (4101, "Display", Some(3)));
        assert!(e.data.is_empty());
        let j = serde_json::to_string(&e).unwrap();
        assert!(!j.contains("SECRET") && !j.contains("S-1-5"));
    }

    #[test]
    fn app_error_only_for_the_game_and_cuts_paths() {
        let e = parse_event(APPERR, "app", &["GAME_SCARLETT_MASTER.EXE"]).unwrap();
        assert_eq!(e.event_id, 1000);
        assert_eq!(e.data, ["game_scarlett_master.exe", "1.0.2.1", "larp.dll", "c0000005", "0000000000abcdef"]);
        assert!(parse_event(APPERR, "app", &["other.exe"]).is_none());
        assert_eq!(safe_item("C:\\Users\\bob\\x\\file.dll"), "file.dll");
    }

    #[test]
    fn wer_live_kernel_event_kept_for_any_process() {
        let x = "<Event><System><Provider Name='Windows Error Reporting'/><EventID>1001</EventID><TimeCreated SystemTime='2026-12-14T10:06:00.000Z'/></System><EventData><Data>123</Data><Data>5</Data><Data>LiveKernelEvent</Data><Data>Not available</Data><Data>141</Data></EventData></Event>";
        let e = parse_event(x, "wer", &["game.exe"]).unwrap();
        assert_eq!(e.data[0], "LiveKernelEvent");
        assert!(parse_event(&x.replace("LiveKernelEvent", "APPCRASH"), "wer", &["game.exe"]).is_none());
    }

    /// The real API answers on this machine (read-only query of an empty window).
    #[test]
    fn live_query_runs() {
        let r = collect(1_000, 2_000, &["game_scarlett_master.exe"]);
        assert!(r.queried, "wevtapi could not be queried");
        assert!(r.events.is_empty());
    }
}
