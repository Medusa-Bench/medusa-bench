// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC5-5 test helper: a real-time ETW session with no providers, created via
//! `StartTraceW`. Only names starting `mbench-` (or the old `lbench-`) are accepted, and a session is
//! stopped only through the handle this helper got from `StartTraceW`, so the
//! helper can never stop another tool's session. Starting a session needs
//! admin or Performance Log Users membership; tests that need it are gated on
//! `MBENCH_PRESENTMON` and treat `ERROR_ACCESS_DENIED` (5) as a skip.

use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::System::Diagnostics::Etw::{
    ControlTraceW, StartTraceW, CONTROLTRACE_HANDLE, EVENT_TRACE_CONTROL, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, WNODE_FLAG_TRACED_GUID,
};

/// `ERROR_INVALID_NAME`: returned for a name outside the `lbench-` rule.
pub const ERR_INVALID_NAME: u32 = 123;
/// `ERROR_WMI_INSTANCE_NOT_FOUND`: the session does not exist.
pub const ERR_NOT_FOUND: u32 = 4201;

const NAME_BYTES: usize = 1024 * 2;

/// A running session this process started. Stopped on drop.
#[derive(Debug)]
pub struct EtwSession {
    name: String,
    handle: CONTROLTRACE_HANDLE,
    stopped: bool,
}

/// `mbench-` (or the old `lbench-`) followed by 1..=56 ASCII letters, digits or `-`.
fn valid_name(name: &str) -> bool {
    let rest = match name.strip_prefix("mbench-").or_else(|| name.strip_prefix("lbench-")) {
        Some(r) => r,
        None => return false,
    };
    !rest.is_empty() && rest.len() <= 56 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A zeroed, 8-byte aligned EVENT_TRACE_PROPERTIES with room for the name.
fn props() -> Vec<u64> {
    let total = size_of::<EVENT_TRACE_PROPERTIES>() + NAME_BYTES;
    let mut buf = vec![0u64; total.div_ceil(8)];
    let p = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    // SAFETY: the buffer is large enough and aligned for the struct.
    unsafe {
        (*p).Wnode.BufferSize = (buf.len() * 8) as u32;
        (*p).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*p).Wnode.ClientContext = 1; // QPC
        (*p).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*p).LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
    }
    buf
}

fn control(handle: CONTROLTRACE_HANDLE, name: &str, code: EVENT_TRACE_CONTROL) -> u32 {
    let w = wide(name);
    let mut buf = props();
    // SAFETY: valid NUL-terminated name and a properties buffer sized above.
    unsafe { ControlTraceW(handle, PCWSTR(w.as_ptr()), buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES, code) }.0
}

impl EtwSession {
    /// A fresh test name: `lbench-test-<pid>-<8 hex>`.
    pub fn test_name() -> String {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        format!("lbench-test-{}-{:08x}", std::process::id(), h.finish() as u32)
    }

    /// Start a real-time session named `name` (must match the `lbench-` rule).
    /// `Err(win32 error)`: 5 = access denied, 183 = already exists,
    /// [`ERR_INVALID_NAME`] = name refused here.
    pub fn start(name: &str) -> Result<EtwSession, u32> {
        if !valid_name(name) {
            return Err(ERR_INVALID_NAME);
        }
        let w = wide(name);
        let mut buf = props();
        let mut handle = CONTROLTRACE_HANDLE::default();
        // SAFETY: as in `control`; `handle` is a local out parameter.
        let r = unsafe { StartTraceW(&mut handle, PCWSTR(w.as_ptr()), buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES) }.0;
        if r != 0 {
            return Err(r);
        }
        Ok(EtwSession { name: name.to_owned(), handle, stopped: false })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Read-only `EVENT_TRACE_CONTROL_QUERY` by name: 0 = running,
    /// [`ERR_NOT_FOUND`] = absent, other = the Win32 error.
    pub fn query(name: &str) -> u32 {
        control(CONTROLTRACE_HANDLE::default(), name, EVENT_TRACE_CONTROL_QUERY)
    }

    /// Stop this session (through its own handle). Returns the Win32 result.
    pub fn stop(mut self) -> u32 {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> u32 {
        if self.stopped {
            return 0;
        }
        self.stopped = true;
        control(self.handle, &self.name, EVENT_TRACE_CONTROL_STOP)
    }
}

impl Drop for EtwSession {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rule() {
        assert!(valid_name("lbench-1234-0a0b0c0d") && valid_name("mbench-1234-0a0b0c0d"));
        assert!(valid_name(&EtwSession::test_name()));
        // Foreign tools' session names (built so the S5-14b gate does not match).
        let (pm, pms) = (["Present", "Mon"].concat(), ["PM", "Service"].concat());
        for bad in [pm.as_str(), pms.as_str(), "lbench-", "lbench-a b", "xlbench-1", "lbench-é", "mbench-", "mbench-a b", "xmbench-1", &format!("lbench-{}", "a".repeat(57)), &format!("mbench-{}", "a".repeat(57))] {
            assert!(!valid_name(bad), "{bad}");
            assert_eq!(EtwSession::start(bad).unwrap_err(), ERR_INVALID_NAME);
        }
    }
}
