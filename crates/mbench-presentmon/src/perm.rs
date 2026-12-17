// SPDX-License-Identifier: GPL-3.0-or-later
//! §4.1 permission check: may this user start an ETW trace? Win32 token APIs
//! only (no `whoami`/`net`, no WMI, no registry). Read-only; it never
//! elevates: no shell-execute API, no elevation verb, no restart-as-admin
//! flag (gate S5-14b).
//!
//! The check is advisory: PresentMon's own "access denied" is the ground truth
//! and wins when they disagree (`PM_PERM_DISAGREE`, §4.4 / §6).
//!
//! Token membership reflects the current logon: a user just added to
//! "Performance Log Users" stays `NEEDS_PERMISSION` until they sign out and
//! back in (the message says so).

use std::ffi::c_void;
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, TokenElevation, WinBuiltinAdministratorsSid, WinBuiltinPerfLoggingUsersSid, PSID, SECURITY_MAX_SID_SIZE, TOKEN_ELEVATION, TOKEN_QUERY,
    WELL_KNOWN_SID_TYPE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Result of the permission check, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermState {
    /// Elevated token with Administrators effective.
    PermittedAdmin,
    /// "Performance Log Users" (S-1-5-32-559) effective in the token.
    PermittedPerfLogUsers,
    NeedsPermission,
}

/// The exact plain-English `NEEDS_PERMISSION` text (§4.1; no path, no user name).
pub const NEEDS_PERMISSION_MESSAGE: &str = "Frame capture needs Windows permission to read graphics timing events. Ask an administrator to add your account to the built-in group \"Performance Log Users\" (Computer Management \u{2192} Local Users and Groups \u{2192} Groups), then sign out and back in. mbench will never ask for administrator rights itself. Until then, results with frame generation on stay INCONCLUSIVE.";

impl PermState {
    pub fn code(&self) -> &'static str {
        match self {
            PermState::PermittedAdmin => "PERMITTED_ADMIN",
            PermState::PermittedPerfLogUsers => "PERMITTED_PERF_LOG_USERS",
            PermState::NeedsPermission => "NEEDS_PERMISSION",
        }
    }

    pub fn permitted(&self) -> bool {
        !matches!(self, PermState::NeedsPermission)
    }

    /// Exit code when the state refuses a run (6), else 0.
    pub fn exit(&self) -> u8 {
        if self.permitted() {
            0
        } else {
            6
        }
    }

    /// `Some(NEEDS_PERMISSION_MESSAGE)` for [`PermState::NeedsPermission`].
    pub fn message(&self) -> Option<&'static str> {
        (*self == PermState::NeedsPermission).then_some(NEEDS_PERMISSION_MESSAGE)
    }
}

/// How a group appears in the token. A UAC-filtered token carries
/// Administrators as deny-only, which is not effective.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    /// `CheckTokenMembership` says yes.
    Effective,
    /// In the token for deny only (test input; the real source cannot tell
    /// this from `Absent` and reports `Absent`).
    DenyOnly,
    /// Not effective (absent, or the query failed: fail closed).
    Absent,
}

/// The token facts the decision needs. Injected in tests (S5-7).
pub trait TokenFacts {
    fn elevated(&self) -> bool;
    fn administrators(&self) -> Membership;
    fn perf_log_users(&self) -> Membership;
}

/// §4.1 decision: `PERMITTED_ADMIN` (elevated and Administrators effective) >
/// `PERMITTED_PERF_LOG_USERS` > `NEEDS_PERMISSION`.
pub fn decide(t: &dyn TokenFacts) -> PermState {
    if t.elevated() && t.administrators() == Membership::Effective {
        PermState::PermittedAdmin
    } else if t.perf_log_users() == Membership::Effective {
        PermState::PermittedPerfLogUsers
    } else {
        PermState::NeedsPermission
    }
}

/// The real token of this process. Every failed query counts as "no".
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessToken;

impl TokenFacts for ProcessToken {
    fn elevated(&self) -> bool {
        token_elevated().unwrap_or(false)
    }
    fn administrators(&self) -> Membership {
        member(WinBuiltinAdministratorsSid)
    }
    fn perf_log_users(&self) -> Membership {
        member(WinBuiltinPerfLoggingUsersSid)
    }
}

/// §4.1 on this process's token.
pub fn check() -> PermState {
    decide(&ProcessToken)
}

fn token_elevated() -> Option<bool> {
    let mut tok = HANDLE::default();
    // SAFETY: pseudo-handle of this process; out-pointer valid.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.ok()?;
    let mut e = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: `e` is a TOKEN_ELEVATION of the size passed; the token is valid.
    let r = unsafe { GetTokenInformation(tok, TokenElevation, Some(&mut e as *mut _ as *mut c_void), size_of::<TOKEN_ELEVATION>() as u32, &mut len) };
    // SAFETY: token handle opened above.
    unsafe {
        let _ = CloseHandle(tok);
    }
    r.ok().map(|_| e.TokenIsElevated != 0)
}

fn member(kind: WELL_KNOWN_SID_TYPE) -> Membership {
    let mut buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut len = buf.len() as u32;
    let sid = PSID(buf.as_mut_ptr() as *mut c_void);
    // SAFETY: `buf` holds SECURITY_MAX_SID_SIZE bytes, `len` says so; no domain SID for builtin groups.
    if unsafe { CreateWellKnownSid(kind, None, Some(sid), &mut len) }.is_err() {
        return Membership::Absent;
    }
    let mut is = BOOL(0);
    // SAFETY: NULL token = the caller's effective token; `sid` built above; out-pointer valid.
    match unsafe { CheckTokenMembership(None, sid, &mut is) } {
        Ok(()) if is.as_bool() => Membership::Effective,
        _ => Membership::Absent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Facts(bool, Membership, Membership);
    impl TokenFacts for Facts {
        fn elevated(&self) -> bool {
            self.0
        }
        fn administrators(&self) -> Membership {
            self.1
        }
        fn perf_log_users(&self) -> Membership {
            self.2
        }
    }
    use Membership::*;

    #[test]
    fn s5_7_decision_table() {
        assert_eq!(decide(&Facts(true, Effective, Absent)), PermState::PermittedAdmin);
        assert_eq!(decide(&Facts(true, Effective, Effective)), PermState::PermittedAdmin);
        // UAC-filtered admin in a normal shell, member of Performance Log Users.
        assert_eq!(decide(&Facts(false, DenyOnly, Effective)), PermState::PermittedPerfLogUsers);
        assert_eq!(decide(&Facts(false, Absent, Effective)), PermState::PermittedPerfLogUsers);
        assert_eq!(decide(&Facts(false, Absent, Absent)), PermState::NeedsPermission);
        // Deny-only Administrators never counts, elevated or not.
        assert_eq!(decide(&Facts(false, DenyOnly, Absent)), PermState::NeedsPermission);
        assert_eq!(decide(&Facts(true, DenyOnly, Absent)), PermState::NeedsPermission);
        assert_eq!(decide(&Facts(false, Effective, Absent)), PermState::NeedsPermission);
        assert_eq!(decide(&Facts(false, DenyOnly, DenyOnly)), PermState::NeedsPermission);
        assert_eq!(decide(&Facts(true, DenyOnly, Effective)), PermState::PermittedPerfLogUsers);
    }

    #[test]
    fn s5_7_codes_and_exact_text() {
        let n = PermState::NeedsPermission;
        assert_eq!(n.code(), "NEEDS_PERMISSION");
        assert_eq!(n.exit(), 6);
        assert_eq!(
            n.message().unwrap(),
            "Frame capture needs Windows permission to read graphics timing events. Ask an administrator to add your account to the built-in group \"Performance Log Users\" (Computer Management → Local Users and Groups → Groups), then sign out and back in. mbench will never ask for administrator rights itself. Until then, results with frame generation on stay INCONCLUSIVE."
        );
        assert_eq!(PermState::PermittedAdmin.code(), "PERMITTED_ADMIN");
        assert_eq!(PermState::PermittedPerfLogUsers.code(), "PERMITTED_PERF_LOG_USERS");
        assert!(PermState::PermittedAdmin.message().is_none() && PermState::PermittedPerfLogUsers.exit() == 0);
        // No path, drive or user-folder shape in the text.
        for bad in [":\\", "\\\\", "/", "%", "Users\\"] {
            assert!(!NEEDS_PERMISSION_MESSAGE.contains(bad), "{bad}");
        }
    }

    #[test]
    fn real_token_is_consistent() {
        // Whatever this machine says, the real source must agree with `decide`
        // over its own facts (read-only; no assertion on the outcome itself).
        let t = ProcessToken;
        assert_eq!(check(), decide(&Facts(t.elevated(), t.administrators(), t.perf_log_users())));
        assert_ne!(t.administrators(), DenyOnly);
    }
}
