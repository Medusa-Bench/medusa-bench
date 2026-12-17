// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC5-3 rule (d2): the folder holding the PresentMon exe must not be
//! writable by anyone outside a small trusted set. Read-only: the security
//! descriptor is read from a query-only folder handle (`fsread::open_dir_query`)
//! with `GetSecurityInfo`; nothing here changes any ACL.
//!
//! Trusted set: the current user (from this process's token), SYSTEM,
//! Administrators, TrustedInstaller, OWNER RIGHTS. The owner must be in the set;
//! a NULL DACL fails; every non-inherit-only ACCESS_ALLOWED ACE for a SID outside
//! the set fails when its generic-mapped mask grants add-file, add-subfolder,
//! delete-child, WRITE_DAC, WRITE_OWNER or DELETE; any ACE type other than
//! ACCESS_ALLOWED / ACCESS_DENIED fails closed. Deny ACEs are never relied on.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, GetTokenInformation, MapGenericMask, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
    DACL_SECURITY_INFORMATION, GENERIC_MAPPING, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINISTRATORS: &str = "S-1-5-32-544";
pub const SID_TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
pub const SID_OWNER_RIGHTS: &str = "S-1-3-4";

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const INHERIT_ONLY_ACE: u8 = 0x08;

// File / folder access bits (winnt.h).
const FILE_ADD_FILE: u32 = 0x0002;
const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
const FILE_DELETE_CHILD: u32 = 0x0040;
const DELETE: u32 = 0x0001_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;
/// Any of these for an untrusted SID makes the folder unsafe.
pub const DANGEROUS: u32 = FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER | DELETE;

/// The FILE generic mapping (FILE_GENERIC_READ / _WRITE / _EXECUTE, FILE_ALL_ACCESS).
const FILE_MAPPING: GENERIC_MAPPING = GENERIC_MAPPING { GenericRead: 0x0012_0089, GenericWrite: 0x0012_0116, GenericExecute: 0x0012_00A0, GenericAll: 0x001F_01FF };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AclFail {
    /// The security descriptor could not be read.
    QueryFailed,
    OwnerUntrusted,
    NullDacl,
    /// An untrusted SID may add, delete or re-permission entries.
    WeakAce,
    /// Object, callback, conditional or other ACE types (fail closed).
    UnknownAceType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AceFact {
    pub ace_type: u8,
    pub flags: u8,
    /// Mask after `MapGenericMask(FILE generic mapping)`.
    pub mask: u32,
    /// String SID; empty for non-allowed / non-denied ACE types.
    pub sid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdFacts {
    pub owner: Option<String>,
    /// `None` = NULL DACL.
    pub dacl: Option<Vec<AceFact>>,
}

/// The trusted set for `user_sid` (the current user's string SID).
pub fn trusted_set(user_sid: &str) -> Vec<String> {
    vec![user_sid.to_string(), SID_SYSTEM.into(), SID_ADMINISTRATORS.into(), SID_TRUSTED_INSTALLER.into(), SID_OWNER_RIGHTS.into()]
}

fn trusted(sid: &str, set: &[String]) -> bool {
    set.iter().any(|t| t.eq_ignore_ascii_case(sid))
}

/// Pure decision over the descriptor facts (SEC5-3 d2): `judge_mask` with
/// [`DANGEROUS`]. Behaviour unchanged since S5a.
pub fn judge(f: &SdFacts, set: &[String]) -> Result<(), AclFail> {
    judge_mask(f, set, DANGEROUS)
}

/// R4-1: rights on an ancestor of the pm out dir that let a holder rename or
/// delete a child, or grant itself the right to. Add-file / add-subfolder are
/// allowed on ancestors.
pub const ANCESTOR_DANGEROUS: u32 = DELETE | FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER;

/// Like [`judge`], with the untrusted-ACE mask given by the caller.
pub fn judge_mask(f: &SdFacts, set: &[String], mask: u32) -> Result<(), AclFail> {
    match &f.owner {
        Some(o) if trusted(o, set) => {}
        _ => return Err(AclFail::OwnerUntrusted),
    }
    let Some(aces) = &f.dacl else { return Err(AclFail::NullDacl) };
    for a in aces {
        match a.ace_type {
            ACCESS_DENIED_ACE_TYPE => {}
            ACCESS_ALLOWED_ACE_TYPE => {
                if a.flags & INHERIT_ONLY_ACE != 0 {
                    continue;
                }
                if !trusted(&a.sid, set) && a.mask & mask != 0 {
                    return Err(AclFail::WeakAce);
                }
            }
            _ => return Err(AclFail::UnknownAceType),
        }
    }
    Ok(())
}

/// String form of a SID, or `None`.
fn sid_string(sid: PSID) -> Option<String> {
    if sid.0.is_null() {
        return None;
    }
    let mut s = PWSTR::null();
    // SAFETY: `sid` points into a live security descriptor / token buffer.
    unsafe { ConvertSidToStringSidW(sid, &mut s) }.ok()?;
    // SAFETY: NUL-terminated string from the call above.
    let v = unsafe { s.to_string() }.ok();
    // SAFETY: allocated by ConvertSidToStringSidW.
    unsafe { LocalFree(Some(HLOCAL(s.0 as *mut c_void))) };
    v
}

/// Read owner and DACL facts from a self-relative or absolute descriptor.
///
/// # Safety
/// `sd` must point to a valid security descriptor that outlives the call.
pub unsafe fn facts_from_sd(sd: PSECURITY_DESCRIPTOR) -> Result<SdFacts, AclFail> {
    let mut owner = PSID::default();
    let mut defaulted = windows::core::BOOL(0);
    // SAFETY: caller guarantees a valid descriptor; out-pointers are valid.
    unsafe { GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) }.map_err(|_| AclFail::QueryFailed)?;
    let mut present = windows::core::BOOL(0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: as above.
    unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) }.map_err(|_| AclFail::QueryFailed)?;
    let owner = sid_string(owner);
    if !present.as_bool() || dacl.is_null() {
        return Ok(SdFacts { owner, dacl: None });
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: valid ACL pointer; buffer is an ACL_SIZE_INFORMATION.
    unsafe { GetAclInformation(dacl, &mut info as *mut _ as *mut c_void, std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) }.map_err(|_| AclFail::QueryFailed)?;
    let mut aces = Vec::new();
    for i in 0..info.AceCount {
        let mut p: *mut c_void = std::ptr::null_mut();
        // SAFETY: index < AceCount.
        unsafe { GetAce(dacl, i, &mut p) }.map_err(|_| AclFail::QueryFailed)?;
        // SAFETY: every ACE starts with an ACE_HEADER.
        let h = unsafe { *(p as *const ACE_HEADER) };
        let (mask, sid) = if h.AceType == ACCESS_ALLOWED_ACE_TYPE || h.AceType == ACCESS_DENIED_ACE_TYPE {
            // SAFETY: allowed and denied ACEs share the ACCESS_ALLOWED_ACE layout.
            let a = p as *const ACCESS_ALLOWED_ACE;
            let mut m = unsafe { (*a).Mask };
            // SAFETY: valid mask and mapping.
            unsafe { MapGenericMask(&mut m, &FILE_MAPPING) };
            // SAFETY: the SID starts at SidStart inside the ACE.
            let sid = unsafe { std::ptr::addr_of!((*a).SidStart) } as *mut c_void;
            (m, sid_string(PSID(sid)).ok_or(AclFail::QueryFailed)?)
        } else {
            (0, String::new())
        };
        aces.push(AceFact { ace_type: h.AceType, flags: h.AceFlags, mask, sid });
    }
    Ok(SdFacts { owner, dacl: Some(aces) })
}

/// Owner + DACL facts of an open folder handle.
pub fn handle_facts(dir: &File) -> Result<SdFacts, AclFail> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let h = HANDLE(dir.as_raw_handle());
    // SAFETY: valid handle opened with READ_CONTROL; the descriptor is freed below.
    let r = unsafe { GetSecurityInfo(h, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, None, None, None, None, Some(&mut sd)) };
    if r.0 != 0 || sd.0.is_null() {
        return Err(AclFail::QueryFailed);
    }
    // SAFETY: descriptor returned by GetSecurityInfo.
    let f = unsafe { facts_from_sd(sd) };
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    f
}

/// The current user's string SID, from this process's token.
pub fn current_user_sid() -> Option<String> {
    let mut tok = HANDLE::default();
    // SAFETY: pseudo-handle of this process; out-pointer valid.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.ok()?;
    let mut buf = vec![0u8; 256];
    let mut len = 0u32;
    // SAFETY: buffer and length are consistent; token is valid.
    let r = unsafe { GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, &mut len) };
    let out = r.ok().and_then(|_| {
        // SAFETY: GetTokenInformation(TokenUser) filled a TOKEN_USER at the start of buf.
        let tu = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        sid_string(tu.User.Sid)
    });
    // SAFETY: token handle opened above.
    unsafe {
        let _ = CloseHandle(tok);
    }
    out
}

/// SEC5-3 d2 for `dir`, read through a query-only handle.
pub fn check_dir(dir: &Path) -> Result<(), AclFail> {
    let h = mbench_detect::fsread::open_dir_query(dir).map_err(|_| AclFail::QueryFailed)?;
    let user = current_user_sid().ok_or(AclFail::QueryFailed)?;
    judge(&handle_facts(&h)?, &trusted_set(&user))
}

/// Which pm out dir is being checked (R4-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutDirKind {
    /// The default `%LOCALAPPDATA%\mbench\pm\`: its owner must be the current user.
    Default,
    /// An explicit `--out`.
    Explicit,
}

/// Why the pm out dir was refused (R4-1). `level` 0 = the out dir itself,
/// N = the folder N levels above it. Never carries a SID or a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutDirFail {
    /// `PM_OUT_DIR_NOT_OWNED`: a default out dir not owned by the current user.
    NotOwned,
    /// `PM_OUT_DIR_WEAK_ACL`.
    WeakAcl { level: usize, why: AclFail },
}

/// Pure part of rule 1: `judge`, plus owner = `user` for the default kind.
pub fn judge_out_dir(f: &SdFacts, user: &str, kind: OutDirKind) -> Result<(), OutDirFail> {
    judge(f, &trusted_set(user)).map_err(|why| OutDirFail::WeakAcl { level: 0, why })?;
    if kind == OutDirKind::Default && !f.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(user)) {
        return Err(OutDirFail::NotOwned);
    }
    Ok(())
}

fn dir_facts(p: &Path) -> Result<SdFacts, AclFail> {
    use std::os::windows::fs::MetadataExt;
    match mbench_detect::fsread::meta(p) {
        Some(m) if m.is_dir() && m.file_attributes() & mbench_detect::fsread::ATTR_SKIP == 0 => {}
        _ => return Err(AclFail::QueryFailed),
    }
    let h = mbench_detect::fsread::open_dir_query(p).map_err(|_| AclFail::QueryFailed)?;
    handle_facts(&h)
}

/// Rule 2 only: every ancestor of `dir`, up to and including the volume root,
/// passes `judge_mask(.., ANCESTOR_DANGEROUS)` with a trusted owner; a reparse
/// or unreadable ancestor fails.
pub fn check_ancestors(dir: &Path, user: &str) -> Result<(), OutDirFail> {
    let set = trusted_set(user);
    for (i, a) in dir.ancestors().enumerate().skip(1) {
        let f = dir_facts(a).map_err(|why| OutDirFail::WeakAcl { level: i, why })?;
        judge_mask(&f, &set, ANCESTOR_DANGEROUS).map_err(|why| OutDirFail::WeakAcl { level: i, why })?;
    }
    Ok(())
}

/// R4-1 out-dir rule on the resolved pm out dir, before `create_staging` and
/// before any spawn: rule 1 on the dir itself, rule 2 on every ancestor.
pub fn check_pm_out_dir(dir: &Path, kind: OutDirKind) -> Result<(), OutDirFail> {
    let user = current_user_sid().ok_or(OutDirFail::WeakAcl { level: 0, why: AclFail::QueryFailed })?;
    let f = dir_facts(dir).map_err(|why| OutDirFail::WeakAcl { level: 0, why })?;
    judge_out_dir(&f, &user, kind)?;
    check_ancestors(dir, &user)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;

    const USER: &str = "S-1-5-21-1-2-3-1001";

    fn sddl(s: &str) -> Result<(), AclFail> {
        let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: NUL-terminated SDDL; revision 1; freed below.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), 1, &mut sd, None) }.unwrap_or_else(|e| panic!("sddl {s}: {e}"));
        // SAFETY: descriptor built above.
        let f = unsafe { facts_from_sd(sd) }.unwrap();
        // SAFETY: allocated by the converter.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        judge(&f, &trusted_set(USER))
    }

    /// SEC5-3a on synthetic descriptors.
    #[test]
    fn sec5_3a_synthetic_descriptors() {
        // The step-0 DACL shape passes.
        assert_eq!(sddl(&format!("O:{USER}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{USER})")), Ok(()));
        // Read/execute for Authenticated Users and Users is fine.
        assert_eq!(sddl("O:BAD:P(A;;FA;;;SY)(A;;FRFX;;;AU)(A;;FRFX;;;BU)"), Ok(()));
        // TrustedInstaller owner and full control are trusted.
        assert_eq!(sddl(&format!("O:{SID_TRUSTED_INSTALLER}D:P(A;;FA;;;{SID_TRUSTED_INSTALLER})")), Ok(()));
        // Owner outside the set.
        assert_eq!(sddl("O:AUD:P(A;;FA;;;SY)"), Err(AclFail::OwnerUntrusted));
        assert_eq!(sddl("O:S-1-5-21-9-9-9-1002D:P(A;;FA;;;SY)"), Err(AclFail::OwnerUntrusted));
        // NULL DACL.
        assert_eq!(sddl("O:SYD:NO_ACCESS_CONTROL"), Err(AclFail::NullDacl));
        // GENERIC_WRITE only, mapped to FILE_ADD_FILE etc.
        assert_eq!(sddl("O:SYD:P(A;;GW;;;AU)"), Err(AclFail::WeakAce));
        // FILE_ADD_FILE alone (icacls WD on a folder).
        assert_eq!(sddl("O:SYD:P(A;;0x2;;;AU)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(A;;0x4;;;WD)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(A;;0x40;;;BU)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(A;;WD;;;AU)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(A;;WO;;;AU)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(A;;SD;;;AU)"), Err(AclFail::WeakAce));
        // Inherit-only ACE is ignored.
        assert_eq!(sddl("O:SYD:P(A;OICIIO;FA;;;AU)(A;;FA;;;SY)"), Ok(()));
        // A deny ACE does not rescue a weak allow ACE, and is otherwise ignored.
        assert_eq!(sddl("O:SYD:P(D;;FA;;;AU)(A;;GW;;;AU)"), Err(AclFail::WeakAce));
        assert_eq!(sddl("O:SYD:P(D;;FA;;;AU)(A;;FA;;;SY)"), Ok(()));
        // Object ACE type: fail closed.
        assert_eq!(sddl("O:SYD:P(OA;;FR;bf967aba-0de6-11d0-a285-00aa003049e2;;AU)"), Err(AclFail::UnknownAceType));
    }

    #[test]
    fn current_user_is_known() {
        assert!(current_user_sid().is_some_and(|s| s.starts_with("S-1-")));
    }

    fn facts(s: &str) -> SdFacts {
        let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: NUL-terminated SDDL; revision 1; freed below.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), 1, &mut sd, None) }.unwrap_or_else(|e| panic!("sddl {s}: {e}"));
        // SAFETY: descriptor built above.
        let f = unsafe { facts_from_sd(sd) }.unwrap();
        // SAFETY: allocated by the converter.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        f
    }

    fn anc(s: &str) -> Result<(), AclFail> {
        judge_mask(&facts(s), &trusted_set(USER), ANCESTOR_DANGEROUS)
    }

    /// R4-A4: the ancestor mask on synthetic descriptors.
    #[test]
    fn r4_a4_ancestor_mask() {
        // C:\ shapes: AU add-subfolder, and inherit-only AU Modify.
        assert_eq!(anc("O:SYD:P(A;;FA;;;SY)(A;;0x4;;;AU)(A;OICIIO;GA;;;AU)"), Ok(()));
        assert_eq!(anc("O:SYD:P(A;;0x2;;;AU)"), Ok(()));
        for bad in ["SD", "0x40", "WD", "WO", "GA", "0x1301ff", "FA"] {
            assert_eq!(anc(&format!("O:SYD:P(A;;{bad};;;AU)")), Err(AclFail::WeakAce), "{bad}");
        }
        assert_eq!(anc("O:AUD:P(A;;FA;;;SY)"), Err(AclFail::OwnerUntrusted));
        assert_eq!(anc("O:SYD:NO_ACCESS_CONTROL"), Err(AclFail::NullDacl));
        // judge (out dir itself) still refuses add-subfolder.
        assert_eq!(judge(&facts("O:SYD:P(A;;0x4;;;AU)"), &trusted_set(USER)), Err(AclFail::WeakAce));
    }

    /// R4-A4: default-kind owner rule.
    #[test]
    fn r4_a4_default_owner() {
        let user_owned = facts(&format!("O:{USER}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{USER})"));
        let admin_owned = facts(&format!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{USER})"));
        assert_eq!(judge_out_dir(&user_owned, USER, OutDirKind::Default), Ok(()));
        assert_eq!(judge_out_dir(&admin_owned, USER, OutDirKind::Default), Err(OutDirFail::NotOwned));
        assert_eq!(judge_out_dir(&admin_owned, USER, OutDirKind::Explicit), Ok(()));
        let weak = facts(&format!("O:{USER}D:P(A;;0x4;;;AU)"));
        assert_eq!(judge_out_dir(&weak, USER, OutDirKind::Default), Err(OutDirFail::WeakAcl { level: 0, why: AclFail::WeakAce }));
    }

    /// R4-A5 (read-only): rule 2 on the real %LOCALAPPDATA% chain passes;
    /// the %TEMP% result is printed, not asserted.
    #[test]
    fn r4_a5_real_chain() {
        let user = current_user_sid().unwrap();
        let Some(local) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) else { return };
        let probe = local.join("mbench");
        assert_eq!(check_ancestors(&probe, &user), Ok(()));
        if let Some(t) = std::env::var_os("TEMP").map(std::path::PathBuf::from) {
            eprintln!("R4-A5 %TEMP% child ancestors: {:?}", check_ancestors(&t.join("x"), &user));
        }
    }
}
