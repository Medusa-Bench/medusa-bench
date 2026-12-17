// SPDX-License-Identifier: GPL-3.0-or-later
//! §3.3 h + SEC5-9: Authenticode check of the held exe handle.
//!
//! `wintrust.dll` and `crypt32.dll` are never static imports (A#11): they are
//! loaded at run time from System32 only and their exports taken with
//! `GetProcAddress`, like S1's DXGI. `WinVerifyTrust` runs with no UI, no
//! revocation check and cache-only URL retrieval (constraint 3: no network).
//! Revocation is skipped on purpose: the file's SHA-256 is pinned and checked
//! first, so `WinVerifyTrust` only ever parses the pinned bytes; the signature
//! is defence in depth. `WTD_STATEACTION_CLOSE` runs on every path after a
//! `WTD_STATEACTION_VERIFY` (RAII guard).

use crate::pin::Pin;
use std::ffi::c_void;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::core::{BOOL, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND};
use windows::Win32::Security::Cryptography::CERT_CONTEXT;
use windows::Win32::Security::WinTrust::{
    CRYPT_PROVIDER_SGNR, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleBaseNameW};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Leaf signer facts read from a verified signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// Subject `O=` (organisation), exact.
    pub org: String,
    /// SHA-1 thumbprint of the leaf certificate.
    pub thumbprint: [u8; 20],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigFail {
    /// `WinVerifyTrust` returned this non-zero status (HRESULT bits).
    Invalid(i32),
    /// Verified, but no signer / leaf certificate could be read.
    NoSigner,
    /// `wintrust.dll` / `crypt32.dll` or an export could not be loaded.
    Unavailable,
}

/// The signature check, injectable for tests (S5-4).
pub trait SigVerifier {
    fn verify(&self, file: &File, final_path: &Path) -> Result<Signer, SigFail>;
}

/// The signer policy: organisation exactly equal, thumbprint equal.
pub fn signer_ok(s: &Signer, pin: &Pin) -> bool {
    s.org == pin.signer_o && s.thumbprint == pin.thumbprint
}

/// The exact `WINTRUST_DATA` used for verification (unit-tested field by field).
pub fn wintrust_data(file_info: *mut WINTRUST_FILE_INFO) -> WINTRUST_DATA {
    WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: file_info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    }
}

type WinVerifyTrustFn = unsafe extern "system" fn(HWND, *mut GUID, *mut c_void) -> i32;
type ProvDataFn = unsafe extern "system" fn(HANDLE) -> *mut c_void;
type ProvSignerFn = unsafe extern "system" fn(*mut c_void, u32, BOOL, u32) -> *mut CRYPT_PROVIDER_SGNR;
type CertNameFn = unsafe extern "system" fn(*const CERT_CONTEXT, u32, u32, *const c_void, PWSTR, u32) -> u32;
type CertPropFn = unsafe extern "system" fn(*const CERT_CONTEXT, u32, *mut c_void, *mut u32) -> BOOL;

const CERT_NAME_ATTR_TYPE: u32 = 3;
const CERT_SHA1_HASH_PROP_ID: u32 = 3;
/// szOID_ORGANIZATION_NAME, ANSI, NUL-terminated.
const OID_ORGANIZATION: &[u8] = b"2.5.4.10\0";

fn system_dll(name: &str) -> Result<HMODULE, SigFail> {
    let w: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: System32-only search; the module stays loaded for the process.
    unsafe { LoadLibraryExW(PCWSTR(w.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|_| SigFail::Unavailable)
}

fn export(m: HMODULE, name: &'static [u8]) -> Result<unsafe extern "system" fn() -> isize, SigFail> {
    debug_assert!(name.ends_with(b"\0"));
    // SAFETY: NUL-terminated static ASCII name.
    unsafe { GetProcAddress(m, windows::core::PCSTR(name.as_ptr())) }.ok_or(SigFail::Unavailable)
}

/// Runs `WTD_STATEACTION_CLOSE` when dropped.
struct CloseGuard<'a> {
    wvt: WinVerifyTrustFn,
    data: &'a mut WINTRUST_DATA,
}

impl Drop for CloseGuard<'_> {
    fn drop(&mut self) {
        self.data.dwStateAction = WTD_STATEACTION_CLOSE;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: same data block as the VERIFY call; CLOSE frees its state.
        unsafe { (self.wvt)(HWND(-1isize as *mut c_void), &mut action, self.data as *mut WINTRUST_DATA as *mut c_void) };
    }
}

/// The real verifier (WinVerifyTrust from System32).
pub struct WinTrust;

impl SigVerifier for WinTrust {
    fn verify(&self, file: &File, final_path: &Path) -> Result<Signer, SigFail> {
        let wt = system_dll("wintrust.dll")?;
        let c32 = system_dll("crypt32.dll")?;
        // SAFETY: each export has exactly the declared signature (wintrust.h / wincrypt.h).
        let (wvt, prov_data, prov_signer, cert_name, cert_prop) = unsafe {
            (
                std::mem::transmute::<unsafe extern "system" fn() -> isize, WinVerifyTrustFn>(export(wt, b"WinVerifyTrust\0")?),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, ProvDataFn>(export(wt, b"WTHelperProvDataFromStateData\0")?),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, ProvSignerFn>(export(wt, b"WTHelperGetProvSignerFromChain\0")?),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, CertNameFn>(export(c32, b"CertGetNameStringW\0")?),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, CertPropFn>(export(c32, b"CertGetCertificateContextProperty\0")?),
            )
        };
        let path_w: Vec<u16> = final_path.as_os_str().encode_wide().chain([0]).collect();
        let mut fi = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(path_w.as_ptr()),
            hFile: HANDLE(file.as_raw_handle()),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = wintrust_data(&mut fi);
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: data and file info live until the guard's CLOSE call; no UI.
        let r = unsafe { wvt(HWND(-1isize as *mut c_void), &mut action, &mut data as *mut WINTRUST_DATA as *mut c_void) };
        let state = data.hWVTStateData;
        let _guard = CloseGuard { wvt, data: &mut data };
        if r != 0 {
            return Err(SigFail::Invalid(r));
        }
        // SAFETY: state handle from the successful VERIFY above, still open.
        let pd = unsafe { prov_data(state) };
        if pd.is_null() {
            return Err(SigFail::NoSigner);
        }
        // SAFETY: valid provider data; signer 0, not a counter-signer.
        let sg = unsafe { prov_signer(pd, 0, BOOL(0), 0) };
        if sg.is_null() {
            return Err(SigFail::NoSigner);
        }
        // SAFETY: non-null signer owned by the provider state.
        let sg = unsafe { &*sg };
        if sg.csCertChain == 0 || sg.pasCertChain.is_null() {
            return Err(SigFail::NoSigner);
        }
        // SAFETY: index 0 < csCertChain; leaf certificate.
        let leaf = unsafe { (*sg.pasCertChain).pCert };
        if leaf.is_null() {
            return Err(SigFail::NoSigner);
        }
        let mut buf = vec![0u16; 512];
        // SAFETY: valid cert context; buffer length in chars.
        let n = unsafe { cert_name(leaf, CERT_NAME_ATTR_TYPE, 0, OID_ORGANIZATION.as_ptr() as *const c_void, PWSTR(buf.as_mut_ptr()), buf.len() as u32) } as usize;
        if n <= 1 || n > buf.len() {
            return Err(SigFail::NoSigner);
        }
        let org = String::from_utf16(&buf[..n - 1]).map_err(|_| SigFail::NoSigner)?;
        let mut tp = [0u8; 20];
        let mut tl = 20u32;
        // SAFETY: valid cert context; 20-byte buffer.
        if !unsafe { cert_prop(leaf, CERT_SHA1_HASH_PROP_ID, tp.as_mut_ptr() as *mut c_void, &mut tl) }.as_bool() || tl != 20 {
            return Err(SigFail::NoSigner);
        }
        Ok(Signer { org, thumbprint: tp })
    }
}

/// Lower-case base names of every module loaded in this process (SEC5-9).
pub fn loaded_modules() -> Vec<String> {
    let me = unsafe { GetCurrentProcess() };
    let mut mods = vec![HMODULE::default(); 1024];
    let mut need = 0u32;
    // SAFETY: buffer and byte size are consistent.
    let ok = unsafe { K32EnumProcessModules(me, mods.as_mut_ptr(), std::mem::size_of_val(mods.as_slice()) as u32, &mut need) }.as_bool();
    if !ok {
        return Vec::new();
    }
    let n = (need as usize / std::mem::size_of::<HMODULE>()).min(mods.len());
    let mut out = Vec::new();
    for m in &mods[..n] {
        let mut b = [0u16; 260];
        // SAFETY: own process, valid module handle, sized buffer.
        let l = unsafe { K32GetModuleBaseNameW(me, Some(*m), &mut b) } as usize;
        if l > 0 {
            out.push(String::from_utf16_lossy(&b[..l]).to_lowercase());
        }
    }
    out.sort();
    out
}

/// SEC5-9: a network client module loaded into mbench is a refusal.
pub const NET_MODULES: &[&str] = &["winhttp.dll", "wininet.dll"];
/// Loaded by crypt32 even with cache-only retrieval: flagged, not refused.
pub const CRYPTNET: &str = "cryptnet.dll";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin::{Pin, PM_SIGNER_THUMBPRINT};

    /// S5-26 / SEC5-9: the constructed WINTRUST_DATA.
    #[test]
    fn s5_26_wintrust_data_fields() {
        let mut fi = WINTRUST_FILE_INFO::default();
        let d = wintrust_data(&mut fi);
        assert_eq!(d.cbStruct as usize, std::mem::size_of::<WINTRUST_DATA>());
        assert_eq!(d.dwUIChoice, WTD_UI_NONE);
        assert_eq!(d.dwUIChoice.0, 2);
        assert_eq!(d.fdwRevocationChecks, WTD_REVOKE_NONE);
        assert_eq!(d.fdwRevocationChecks.0, 0);
        assert_eq!(d.dwProvFlags, WTD_CACHE_ONLY_URL_RETRIEVAL);
        assert_eq!(d.dwProvFlags.0, 0x1000);
        assert_eq!(d.dwUnionChoice, WTD_CHOICE_FILE);
        assert_eq!(d.dwStateAction, WTD_STATEACTION_VERIFY);
        // SAFETY: union written with pFile above.
        assert_eq!(unsafe { d.Anonymous.pFile }, &mut fi as *mut _);
        assert!(d.pPolicyCallbackData.is_null() && d.pSIPClientData.is_null() && d.pwszURLReference.is_null());
        assert!(d.hWVTStateData.0.is_null());
    }

    /// SEC5-9: organisation equality is exact.
    #[test]
    fn sec5_9_signer_equality_is_exact() {
        let p = Pin::PRESENTMON;
        let s = |o: &str| Signer { org: o.into(), thumbprint: PM_SIGNER_THUMBPRINT };
        assert!(signer_ok(&s("Intel Corporation"), &p));
        for bad in ["Intel Corporation Ltd", "Not Intel Corporation", "intel corporation", "Intel Corporation ", ""] {
            assert!(!signer_ok(&s(bad), &p), "{bad}");
        }
        let mut t = PM_SIGNER_THUMBPRINT;
        t[0] ^= 1;
        assert!(!signer_ok(&Signer { org: "Intel Corporation".into(), thumbprint: t }, &p));
    }

    #[test]
    fn module_list_sees_kernel32() {
        assert!(loaded_modules().iter().any(|m| m == "kernel32.dll"));
    }
}
