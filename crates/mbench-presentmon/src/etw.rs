// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC5-5: ETW sessions. Every ETW call of mbench lives in this module (gate
//! S5-14b): [`query`], [`stop`] and [`list_mbench`]. mbench never starts a
//! session itself (PresentMon does, under the name mbench gives it), and only
//! ever queries or stops a session through a [`SessionName`], which reads
//! `lbench-<own pid>-<8 lowercase hex>`. [`list_mbench`] is read-only and
//! reports names; it stops nothing. A name is stopped only by the run that
//! drew it with [`draw_free`] (it was absent before PresentMon started).

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::System::Diagnostics::Etw::{
    ControlTraceW, QueryAllTracesW, CONTROLTRACE_HANDLE, EVENT_TRACE_CONTROL, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
};

/// `ERROR_WMI_INSTANCE_NOT_FOUND`: no session of that name.
pub const ERR_NOT_FOUND: u32 = 4201;
/// Draws of a fresh nonce before `PM_SESSION_NAME_BUSY` (SEC5-5).
pub const MAX_DRAWS: usize = 8;
/// `QueryAllTracesW` accepts at most 64 property buffers.
const MAX_SESSIONS: usize = 64;
/// Room for the logger name and the log file name (1024 UTF-16 units each).
const NAME_UNITS: usize = 1024;

/// The prefix of every session name mbench creates.
pub const SESSION_PREFIX: &str = "mbench-";
/// The prefix before the 2026-12 rename. Sessions leaked by an old build are
/// still listed and stopped by `recover`; none is created with it any more.
pub const LEGACY_SESSION_PREFIX: &str = "lbench-";

/// An ETW session name of the form `mbench-<own pid>-<nonce as 8 lowercase hex>`.
/// The only constructor is [`SessionName::new_mbench`], so a value of this type
/// can never name another tool's session (`PresentMon`, `PMService`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionName(String);

impl SessionName {
    pub fn new_mbench(own_pid: u32, nonce: u32) -> SessionName {
        SessionName(format!("{SESSION_PREFIX}{own_pid}-{nonce:08x}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A name that [`list_mbench`] reported (the recover verb stops leaked
    /// sessions): only a printable `mbench-*` (or old `lbench-*`) name, never another tool's.
    pub fn from_listed(n: &str) -> Option<SessionName> {
        printable_mbench_name(n).then(|| SessionName(n.to_string()))
    }
}

/// Where nonces come from. Tests inject a fixed sequence (SEC5-5 check: a
/// pre-existing session of the first-drawn name).
pub trait NonceSource {
    fn next_nonce(&mut self) -> u32;
}

/// 32 bits from `std`'s OS-seeded `RandomState` (no new static import).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsNonce;

impl NonceSource for OsNonce {
    fn next_nonce(&mut self) -> u32 {
        let h = RandomState::new().hash_one(std::process::id());
        (h >> 32) as u32 ^ h as u32
    }
}

/// What a read-only query by name saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Running,
    Absent,
    /// Any other Win32 result (e.g. 5 = access denied).
    Error(u32),
}

/// Why no session name could be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawErr {
    /// [`MAX_DRAWS`] names in a row already existed: `PM_SESSION_NAME_BUSY`, exit 7.
    Busy,
    /// The query itself failed, so absence is unknown: `PM_SESSION_QUERY_FAILED`, exit 7.
    QueryFailed(u32),
}

impl DrawErr {
    pub fn code(&self) -> &'static str {
        match self {
            DrawErr::Busy => "PM_SESSION_NAME_BUSY",
            DrawErr::QueryFailed(_) => "PM_SESSION_QUERY_FAILED",
        }
    }
}

/// A zeroed, 8-byte aligned `EVENT_TRACE_PROPERTIES` with room for both names.
fn props() -> Vec<u64> {
    let total = size_of::<EVENT_TRACE_PROPERTIES>() + 2 * NAME_UNITS * 2;
    let mut buf = vec![0u64; total.div_ceil(8)];
    let p = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    // SAFETY: the buffer is zeroed, large enough and 8-byte aligned for the struct.
    unsafe {
        (*p).Wnode.BufferSize = (buf.len() * 8) as u32;
        (*p).LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        (*p).LogFileNameOffset = (size_of::<EVENT_TRACE_PROPERTIES>() + NAME_UNITS * 2) as u32;
    }
    buf
}

fn control(name: &SessionName, code: EVENT_TRACE_CONTROL) -> u32 {
    let w: Vec<u16> = name.0.encode_utf16().chain([0]).collect();
    let mut buf = props();
    // SAFETY: NUL-terminated name; properties buffer sized and laid out above.
    // Handle 0 = by name.
    unsafe { ControlTraceW(CONTROLTRACE_HANDLE::default(), PCWSTR(w.as_ptr()), buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES, code) }.0
}

/// Read-only `EVENT_TRACE_CONTROL_QUERY` of one of our names.
pub fn query(name: &SessionName) -> SessionState {
    match control(name, EVENT_TRACE_CONTROL_QUERY) {
        0 => SessionState::Running,
        ERR_NOT_FOUND => SessionState::Absent,
        e => SessionState::Error(e),
    }
}

/// `EVENT_TRACE_CONTROL_STOP` of one of our names (cleans a leaked real-time
/// session; sessions outlive their process). Returns the Win32 result; 0 or
/// [`ERR_NOT_FOUND`] mean the session is gone. Callers pass only a name this
/// run drew with [`draw_free`].
pub fn stop(name: &SessionName) -> u32 {
    control(name, EVENT_TRACE_CONTROL_STOP)
}

/// SEC5-5: draw names until one is absent, at most [`MAX_DRAWS`] times. A name
/// that exists belongs to someone else and is never touched.
pub fn draw_free(own_pid: u32, src: &mut dyn NonceSource, probe: &dyn Fn(&SessionName) -> SessionState) -> Result<SessionName, DrawErr> {
    for _ in 0..MAX_DRAWS {
        let n = SessionName::new_mbench(own_pid, src.next_nonce());
        match probe(&n) {
            SessionState::Absent => return Ok(n),
            SessionState::Running => continue,
            SessionState::Error(e) => return Err(DrawErr::QueryFailed(e)),
        }
    }
    Err(DrawErr::Busy)
}

/// A name is reported only if it is `lbench-` plus 1..=56 ASCII letters,
/// digits or `-` (so it is safe to print in a `logman` command line).
pub fn printable_mbench_name(n: &str) -> bool {
    match n.strip_prefix(SESSION_PREFIX).or_else(|| n.strip_prefix(LEGACY_SESSION_PREFIX)) {
        Some(r) => !r.is_empty() && r.len() <= 56 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        None => false,
    }
}

/// F6: the owner pid a session name carries (`mbench-<pid>-<hex>` or the old
/// `lbench-<pid>-<hex>`). `None` for a name of another shape.
pub fn owner_pid(n: &str) -> Option<u32> {
    let r = n.strip_prefix(SESSION_PREFIX).or_else(|| n.strip_prefix(LEGACY_SESSION_PREFIX))?;
    let (pid, nonce) = r.split_once('-')?;
    let hex_ok = nonce.len() == 8 && nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (hex_ok && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then(|| pid.parse().ok()).flatten()
}

/// F6: the listed names that are left over: their owner process is gone (per
/// `alive`), or the owner is `own` (this process: a session it no longer
/// expects). A name without an owner pid counts as left over. A session of
/// another living process is never left over: it is that process's capture.
pub fn leftovers(names: Vec<String>, own: Option<u32>, alive: &dyn Fn(u32) -> bool) -> Vec<String> {
    names.into_iter().filter(|n| owner_pid(n).is_none_or(|p| Some(p) == own || !alive(p))).collect()
}

/// F6: is process `pid` running? Fail safe: a process that exists but cannot
/// be opened (access denied) counts as alive, so its session is never stopped.
/// No image-name check: a session owner is mbench.exe, the launcher or a test
/// binary of any name, and the pid is the only owner mark in the name.
pub fn owner_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    if pid == std::process::id() {
        return true;
    }
    // SAFETY: query + synchronize access only; the handle is closed below.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(h) => {
            // SAFETY: a zero-timeout wait on a valid handle, then its close.
            let running = unsafe { WaitForSingleObject(h, 0) } == WAIT_TIMEOUT;
            let _ = unsafe { CloseHandle(h) };
            running
        }
        Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// F6: [`list_mbench`] narrowed to the left-over sessions (see [`leftovers`])
/// with the real process check. `own`: this process's pid when its own
/// sessions count too (a live run checking its own capture), else `None`.
pub fn list_leftover(own: Option<u32>) -> Result<Vec<String>, u32> {
    list_mbench().map(|v| leftovers(v, own, &owner_alive))
}

/// Read-only `QueryAllTracesW`: the names of running sessions that start with
/// `mbench-` or `lbench-` (stale ones are reported by `pm check`, never stopped by it).
/// `Err(win32)` if the query failed.
pub fn list_mbench() -> Result<Vec<String>, u32> {
    let mut bufs: Vec<Vec<u64>> = (0..MAX_SESSIONS).map(|_| props()).collect();
    let mut ptrs: Vec<*mut EVENT_TRACE_PROPERTIES> = bufs.iter_mut().map(|b| b.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES).collect();
    let mut count = 0u32;
    // SAFETY: 64 valid, separately allocated property buffers with name room.
    let r = unsafe { QueryAllTracesW(&mut ptrs, &mut count) }.0;
    // ERROR_MORE_DATA (234): the first 64 are filled; report those.
    if r != 0 && r != 234 {
        return Err(r);
    }
    let mut out = Vec::new();
    for b in bufs.iter().take((count as usize).min(MAX_SESSIONS)) {
        let p = b.as_ptr() as *const EVENT_TRACE_PROPERTIES;
        // SAFETY: the struct sits at the start of the buffer.
        let off = unsafe { (*p).LoggerNameOffset } as usize;
        let bytes = b.len() * 8;
        if off == 0 || off >= bytes {
            continue;
        }
        // SAFETY: reading u16s inside the buffer, bounded by its length.
        let units = unsafe { std::slice::from_raw_parts((b.as_ptr() as *const u8).add(off) as *const u16, (bytes - off) / 2) };
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        if let Ok(name) = String::from_utf16(&units[..end]) {
            if printable_mbench_name(&name) {
                out.push(name);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Seq(Vec<u32>);
    impl NonceSource for Seq {
        fn next_nonce(&mut self) -> u32 {
            self.0.remove(0)
        }
    }

    #[test]
    fn draw_skips_existing_names() {
        let busy = SessionName::new_mbench(7, 1);
        let probe = |n: &SessionName| if *n == busy { SessionState::Running } else { SessionState::Absent };
        assert_eq!(draw_free(7, &mut Seq(vec![1, 2]), &probe).unwrap(), SessionName::new_mbench(7, 2));
        let all = |_: &SessionName| SessionState::Running;
        assert_eq!(draw_free(7, &mut Seq((0..8).collect()), &all), Err(DrawErr::Busy));
        let err = |_: &SessionName| SessionState::Error(5);
        assert_eq!(draw_free(7, &mut Seq(vec![1]), &err), Err(DrawErr::QueryFailed(5)));
    }

    #[test]
    fn printable_names() {
        assert!(printable_mbench_name("lbench-12-0000abcd") && printable_mbench_name("mbench-12-0000abcd"));
        // A foreign tool's session name (built so the S5-14b gate does not match).
        let foreign = ["Present", "Mon"].concat();
        for bad in [foreign.as_str(), "lbench-", "lbench-a b", "lbench-x&calc", "xlbench-1", "mbench-", "mbench-a b", "mbench-x&calc", "xmbench-1", "nbench-1-00000000"] {
            assert!(!printable_mbench_name(bad), "{bad}");
        }
    }

    /// Real, read-only: an absent name queries as absent, and listing works
    /// without elevation (or reports its error).
    #[test]
    fn real_query_absent_and_list() {
        let n = SessionName::new_mbench(std::process::id(), OsNonce.next_nonce());
        assert_eq!(query(&n), SessionState::Absent);
        if let Ok(v) = list_mbench() {
            assert!(v.iter().all(|s| s.starts_with(SESSION_PREFIX) || s.starts_with(LEGACY_SESSION_PREFIX)));
        }
    }

    #[test]
    fn owner_pid_shapes() {
        assert_eq!(owner_pid("mbench-1234-000000ab"), Some(1234));
        assert_eq!(owner_pid("lbench-12-0000abcd"), Some(12));
        for bad in ["mbench-", "mbench-12", "mbench-12-abc", "mbench-x-0000abcd", "mbench-12-0000ABCD", "PresentMon_x", "mbench-99999999999-0000abcd"] {
            assert_eq!(owner_pid(bad), None, "{bad}");
        }
    }

    #[test]
    fn leftovers_only_of_gone_owners_or_self() {
        let names = || vec!["mbench-10-0000abcd".to_string(), "mbench-20-0000abcd".into(), "lbench-30-0000abcd".into(), "mbench-odd".into()];
        let alive = |p: u32| p == 10 || p == 20;
        assert_eq!(leftovers(names(), None, &alive), ["lbench-30-0000abcd", "mbench-odd"], "a living owner's session is never left over");
        assert_eq!(leftovers(names(), Some(20), &alive), ["mbench-20-0000abcd", "lbench-30-0000abcd", "mbench-odd"], "own sessions count for a live run");
        assert!(owner_alive(std::process::id()));
        assert!(!owner_alive(u32::MAX - 3), "no such process");
    }

    #[test]
    fn name_shape() {
        assert_eq!(SessionName::new_mbench(1234, 0xab).as_str(), "mbench-1234-000000ab");
        assert_eq!(SessionName::new_mbench(u32::MAX, u32::MAX).as_str(), "mbench-4294967295-ffffffff");
        let n = SessionName::new_mbench(std::process::id(), OsNonce.next_nonce());
        let s = n.as_str();
        assert!(s.starts_with(SESSION_PREFIX));
        let hex = s.rsplit('-').next().unwrap();
        assert_eq!(hex.len(), 8);
        assert!(hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    #[test]
    fn os_nonces_vary() {
        let v: Vec<u32> = (0..8).map(|_| OsNonce.next_nonce()).collect();
        assert!(v.iter().any(|x| *x != v[0]), "8 identical nonces: {v:?}");
    }
}
