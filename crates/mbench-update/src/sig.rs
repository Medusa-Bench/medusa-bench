// SPDX-License-Identifier: GPL-3.0-or-later
//! Detached ECDSA P-256 / SHA-256 signatures, verified with Windows' own CNG
//! (`bcrypt.dll`, loaded at run time from System32 only and resolved with
//! GetProcAddress, like winhttp.dll in `mbench-fetch`).
//!
//! The signature file (`update.json.sig`) is the standard base64 of the 64-byte
//! IEEE P1363 signature (`r || s`, 32 bytes each, big endian), optionally
//! followed by one line end. It is what .NET's `ECDsa.SignData(bytes,
//! SHA256)` produces, so `tools\release\make-update-manifest.ps1` needs
//! nothing but PowerShell 7.

use crate::keys::PublicKey;
use crate::Refusal;
use std::ffi::c_void;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type FnOpenAlg = unsafe extern "system" fn(*mut *mut c_void, *const u16, *const u16, u32) -> i32;
type FnCloseAlg = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type FnImportKeyPair = unsafe extern "system" fn(*mut c_void, *mut c_void, *const u16, *mut *mut c_void, *const u8, u32, u32) -> i32;
type FnVerify = unsafe extern "system" fn(*mut c_void, *const c_void, *const u8, u32, *const u8, u32, u32) -> i32;
type FnDestroyKey = unsafe extern "system" fn(*mut c_void) -> i32;
#[cfg(any(test, feature = "testkit"))]
type FnGenerate = unsafe extern "system" fn(*mut c_void, *mut *mut c_void, u32, u32) -> i32;
#[cfg(any(test, feature = "testkit"))]
type FnFinalize = unsafe extern "system" fn(*mut c_void, u32) -> i32;
#[cfg(any(test, feature = "testkit"))]
type FnExport = unsafe extern "system" fn(*mut c_void, *mut c_void, *const u16, *mut u8, u32, *mut u32, u32) -> i32;
#[cfg(any(test, feature = "testkit"))]
type FnSignHash = unsafe extern "system" fn(*mut c_void, *const c_void, *const u8, u32, *mut u8, u32, *mut u32, u32) -> i32;

/// `BCRYPT_ECDSA_PUBLIC_P256_MAGIC` ("ECS1").
const ECS1: u32 = 0x3153_4345;
/// NTSTATUS `STATUS_SUCCESS`.
const STATUS_SUCCESS: i32 = 0;

struct Cng {
    _module: usize,
    open_alg: FnOpenAlg,
    close_alg: FnCloseAlg,
    import_key_pair: FnImportKeyPair,
    verify: FnVerify,
    destroy_key: FnDestroyKey,
    #[cfg(any(test, feature = "testkit"))]
    generate: FnGenerate,
    #[cfg(any(test, feature = "testkit"))]
    finalize: FnFinalize,
    #[cfg(any(test, feature = "testkit"))]
    export: FnExport,
    #[cfg(any(test, feature = "testkit"))]
    sign_hash: FnSignHash,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn load_cng() -> Option<Cng> {
    let dll = wide("bcrypt.dll");
    // SAFETY: System32-only search; the module handle stays loaded for the process lifetime.
    let m: HMODULE = unsafe { LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    macro_rules! sym {
        ($n:literal, $t:ty) => {{
            // SAFETY: static NUL-terminated export name.
            let p = unsafe { GetProcAddress(m, windows::core::s!($n)) }?;
            // SAFETY: the exported CNG function has exactly this documented signature.
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p) }
        }};
    }
    Some(Cng {
        _module: m.0 as usize,
        open_alg: sym!("BCryptOpenAlgorithmProvider", FnOpenAlg),
        close_alg: sym!("BCryptCloseAlgorithmProvider", FnCloseAlg),
        import_key_pair: sym!("BCryptImportKeyPair", FnImportKeyPair),
        verify: sym!("BCryptVerifySignature", FnVerify),
        destroy_key: sym!("BCryptDestroyKey", FnDestroyKey),
        #[cfg(any(test, feature = "testkit"))]
        generate: sym!("BCryptGenerateKeyPair", FnGenerate),
        #[cfg(any(test, feature = "testkit"))]
        finalize: sym!("BCryptFinalizeKeyPair", FnFinalize),
        #[cfg(any(test, feature = "testkit"))]
        export: sym!("BCryptExportKey", FnExport),
        #[cfg(any(test, feature = "testkit"))]
        sign_hash: sym!("BCryptSignHash", FnSignHash),
    })
}

fn cng() -> Option<&'static Cng> {
    static API: OnceLock<Option<Cng>> = OnceLock::new();
    API.get_or_init(load_cng).as_ref()
}

/// An open ECDSA P-256 algorithm provider, closed on drop.
struct Alg(&'static Cng, *mut c_void);

impl Alg {
    fn open() -> Option<Alg> {
        let api = cng()?;
        let name = wide("ECDSA_P256");
        let mut h: *mut c_void = std::ptr::null_mut();
        // SAFETY: out-pointer and NUL-terminated algorithm id are valid for the call.
        let st = unsafe { (api.open_alg)(&mut h, name.as_ptr(), std::ptr::null(), 0) };
        (st == STATUS_SUCCESS && !h.is_null()).then_some(Alg(api, h))
    }
}

impl Drop for Alg {
    fn drop(&mut self) {
        // SAFETY: provider handle opened in `Alg::open`, closed once.
        unsafe {
            let _ = (self.0.close_alg)(self.1, 0);
        }
    }
}

/// A CNG key handle, destroyed on drop.
struct Key(&'static Cng, *mut c_void);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: key handle from import/generate, destroyed once.
        unsafe {
            let _ = (self.0.destroy_key)(self.1);
        }
    }
}

fn import_public(alg: &Alg, key: &PublicKey) -> Option<Key> {
    let mut blob = Vec::with_capacity(8 + 64);
    blob.extend_from_slice(&ECS1.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(&key.x);
    blob.extend_from_slice(&key.y);
    let kind = wide("ECCPUBLICBLOB");
    let mut h: *mut c_void = std::ptr::null_mut();
    // SAFETY: live provider; blob and type string outlive the call; out-pointer valid.
    let st = unsafe { (alg.0.import_key_pair)(alg.1, std::ptr::null_mut(), kind.as_ptr(), &mut h, blob.as_ptr(), blob.len() as u32, 0) };
    (st == STATUS_SUCCESS && !h.is_null()).then_some(Key(alg.0, h))
}

/// Why a signature check did not pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigErr {
    /// The signature file is not one base64 P1363 signature.
    Malformed,
    /// No trusted key verifies it.
    Invalid,
    /// Windows' crypto library could not be used (fail closed).
    Unavailable,
}

/// The 64-byte signature from the signature file's bytes: standard base64 of
/// exactly 64 bytes, optionally followed by one `\n` or `\r\n`.
pub fn parse_signature_file(b: &[u8]) -> Option<[u8; 64]> {
    if b.len() as u64 > crate::SIGNATURE_MAX {
        return None;
    }
    let s = std::str::from_utf8(b).ok()?;
    let s = s.strip_suffix("\r\n").or_else(|| s.strip_suffix('\n')).unwrap_or(s);
    let raw = crate::keys::base64_decode(s)?;
    raw.try_into().ok()
}

/// Verify one P1363 signature over SHA-256(`msg`) with `key`.
pub fn verify_one(msg: &[u8], sig: &[u8; 64], key: &PublicKey) -> Result<bool, SigErr> {
    let alg = Alg::open().ok_or(SigErr::Unavailable)?;
    let k = import_public(&alg, key).ok_or(SigErr::Unavailable)?;
    let hash = crate::sha256(msg);
    // SAFETY: live key; hash and signature buffers outlive the call; no padding info for ECDSA.
    let st = unsafe { (alg.0.verify)(k.1, std::ptr::null(), hash.as_ptr(), hash.len() as u32, sig.as_ptr(), sig.len() as u32, 0) };
    // Only STATUS_SUCCESS passes. STATUS_INVALID_SIGNATURE and any other status
    // (a bad parameter, a point the import accepted but the check refused)
    // are a failed check, never a pass.
    Ok(st == STATUS_SUCCESS)
}

/// Verify the signature file `sig_file` over the exact bytes `msg` against
/// each key in `keys`; the id of the first key that verifies. Each key is
/// tried on its own: a key that cannot be used (its import fails) never stops
/// the next one from being tried. Fail closed: without a key that verifies the
/// answer is an error (`Unavailable` when some key could not be used at all).
pub fn verify_detached(msg: &[u8], sig_file: &[u8], keys: &[PublicKey]) -> Result<String, SigErr> {
    let sig = parse_signature_file(sig_file).ok_or(SigErr::Malformed)?;
    let mut unavailable = false;
    for k in keys {
        match verify_one(msg, &sig, k) {
            Ok(true) => return Ok(k.id.clone()),
            Ok(false) => {}
            Err(_) => unavailable = true,
        }
    }
    Err(if unavailable { SigErr::Unavailable } else { SigErr::Invalid })
}

/// [`verify_detached`] as a refusal (`UPDATE_SIGNATURE_INVALID`).
pub fn verify_manifest(msg: &[u8], sig_file: &[u8], keys: &[PublicKey]) -> Result<String, Refusal> {
    verify_detached(msg, sig_file, keys).map_err(|e| match e {
        SigErr::Malformed => Refusal::new("UPDATE_SIGNATURE_INVALID", "The update information is not signed correctly (the signature file is not valid), so it was not used."),
        SigErr::Invalid => Refusal::new("UPDATE_SIGNATURE_INVALID", "The update information is not signed by the Medusa Bench release key, so it was not used."),
        SigErr::Unavailable => Refusal::new("UPDATE_SIGNATURE_INVALID", "Windows could not check the update signature, so the update was not used."),
    })
}

/// Test-only throwaway signing keys (generated in memory with CNG; never the
/// real release keys, which never enter this repository).
#[cfg(any(test, feature = "testkit"))]
pub mod testkey {
    use super::*;

    /// A freshly generated P-256 key pair that lives in memory only.
    pub struct TestKey {
        alg: Alg,
        key: Key,
        pub public: PublicKey,
    }

    impl TestKey {
        pub fn generate() -> TestKey {
            let alg = Alg::open().expect("CNG ECDSA_P256");
            let mut h: *mut c_void = std::ptr::null_mut();
            // SAFETY: live provider; out-pointer valid.
            assert_eq!(unsafe { (alg.0.generate)(alg.1, &mut h, 256, 0) }, STATUS_SUCCESS);
            let key = Key(alg.0, h);
            // SAFETY: freshly generated key handle.
            assert_eq!(unsafe { (alg.0.finalize)(key.1, 0) }, STATUS_SUCCESS);
            let kind = wide("ECCPUBLICBLOB");
            let mut buf = [0u8; 72];
            let mut n = 0u32;
            // SAFETY: live key; buffer and length match.
            assert_eq!(unsafe { (alg.0.export)(key.1, std::ptr::null_mut(), kind.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, &mut n, 0) }, STATUS_SUCCESS);
            assert_eq!(n, 72);
            let mut x = [0u8; 32];
            let mut y = [0u8; 32];
            x.copy_from_slice(&buf[8..40]);
            y.copy_from_slice(&buf[40..72]);
            let public = crate::keys::from_der(&crate::keys::to_der(&x, &y)).expect("der");
            TestKey { alg, key, public }
        }

        /// The raw 64-byte P1363 signature over SHA-256(`msg`).
        pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
            let hash = crate::sha256(msg);
            let mut sig = [0u8; 64];
            let mut n = 0u32;
            // SAFETY: live key; buffers and lengths match.
            let st = unsafe { (self.alg.0.sign_hash)(self.key.1, std::ptr::null(), hash.as_ptr(), 32, sig.as_mut_ptr(), 64, &mut n, 0) };
            assert_eq!((st, n), (STATUS_SUCCESS, 64));
            sig
        }

        /// The signature file bytes (base64 plus a line end), as the release tool writes it.
        pub fn sign_file(&self, msg: &[u8]) -> Vec<u8> {
            format!("{}\r\n", crate::keys::base64_encode(&self.sign(msg))).into_bytes()
        }

        /// The public key as a `PUBLIC KEY` PEM.
        pub fn pem(&self) -> String {
            let b = crate::keys::base64_encode(&crate::keys::to_der(&self.public.x, &self.public.y));
            format!("-----BEGIN PUBLIC KEY-----\n{}\n{}\n-----END PUBLIC KEY-----\n", &b[..64], &b[64..])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testkey::TestKey;
    use super::*;

    #[test]
    fn good_signature_verifies_with_the_right_key_only() {
        let a = TestKey::generate();
        let b = TestKey::generate();
        let msg = br#"{"schema":"mbench-signed-update/1"}"#;
        let sig = a.sign_file(msg);
        assert_eq!(verify_detached(msg, &sig, std::slice::from_ref(&a.public)).unwrap(), a.public.id);
        // Either trusted key may sign: the second key of the list verifies too.
        assert_eq!(verify_detached(msg, &b.sign_file(msg), &[a.public.clone(), b.public.clone()]).unwrap(), b.public.id);
        // Wrong key.
        assert_eq!(verify_detached(msg, &sig, std::slice::from_ref(&b.public)), Err(SigErr::Invalid));
        // The compiled-in keys do not accept a throwaway key's signature.
        assert_eq!(verify_detached(msg, &sig, &crate::keys::trusted()), Err(SigErr::Invalid));
        // No key at all.
        assert_eq!(verify_detached(msg, &sig, &[]), Err(SigErr::Invalid));
        // PEM round trip of the throwaway key.
        assert_eq!(crate::keys::parse_pem(&a.pem()).unwrap(), a.public);
    }

    /// I3: a first key whose import fails never stops the second one from
    /// being tried; without a key that verifies the check still fails.
    #[test]
    fn an_unusable_first_key_does_not_stop_the_second() {
        let good = TestKey::generate();
        let msg = b"update bytes";
        let sig_file = good.sign_file(msg);
        // A point off the curve: Windows refuses to import it.
        let broken = PublicKey { x: [0u8; 32], y: [0u8; 32], id: "0000000000000000".into() };
        let sig = parse_signature_file(&sig_file).unwrap();
        assert_eq!(verify_one(msg, &sig, &broken), Err(SigErr::Unavailable), "the broken key really fails to import");
        assert_eq!(verify_detached(msg, &sig_file, &[broken.clone(), good.public.clone()]).unwrap(), good.public.id);
        let other = TestKey::generate();
        assert_eq!(verify_detached(msg, &sig_file, &[broken.clone(), other.public.clone()]), Err(SigErr::Unavailable));
        assert_eq!(verify_detached(msg, &sig_file, std::slice::from_ref(&other.public)), Err(SigErr::Invalid));
        assert_eq!(verify_manifest(msg, &sig_file, &[broken]).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
    }

    #[test]
    fn tampered_message_or_signature_fails() {
        let k = TestKey::generate();
        let keys = [k.public.clone()];
        let msg = b"{\"sequence\":7,\"version\":\"0.1.2\"}".to_vec();
        let raw = k.sign(&msg);
        let file = k.sign_file(&msg);
        assert!(verify_detached(&msg, &file, &keys).is_ok());
        for i in 0..msg.len() {
            let mut m = msg.clone();
            m[i] ^= 0x01;
            assert_eq!(verify_detached(&m, &file, &keys), Err(SigErr::Invalid), "message byte {i}");
        }
        let mut longer = msg.clone();
        longer.push(b' ');
        assert_eq!(verify_detached(&longer, &file, &keys), Err(SigErr::Invalid));
        for i in [0usize, 31, 32, 63] {
            let mut s = raw;
            s[i] ^= 0x80;
            let f = crate::keys::base64_encode(&s).into_bytes();
            assert_eq!(verify_detached(&msg, &f, &keys), Err(SigErr::Invalid), "signature byte {i}");
        }
        // An all-zero signature is never valid.
        let zero = crate::keys::base64_encode(&[0u8; 64]).into_bytes();
        assert_eq!(verify_detached(&msg, &zero, &keys), Err(SigErr::Invalid));
    }

    #[test]
    fn signature_file_shape_is_strict() {
        let k = TestKey::generate();
        let msg = b"x";
        let raw = k.sign(msg);
        let b64 = crate::keys::base64_encode(&raw);
        assert!(parse_signature_file(b64.as_bytes()).is_some());
        assert!(parse_signature_file(format!("{b64}\n").as_bytes()).is_some());
        assert!(parse_signature_file(format!("{b64}\r\n").as_bytes()).is_some());
        assert!(parse_signature_file(format!("{b64}\n\n").as_bytes()).is_none());
        assert!(parse_signature_file(format!(" {b64}").as_bytes()).is_none());
        assert!(parse_signature_file(crate::keys::base64_encode(&raw[..63]).as_bytes()).is_none());
        assert!(parse_signature_file(crate::keys::base64_encode(&[raw.as_slice(), &[0]].concat()).as_bytes()).is_none());
        assert!(parse_signature_file(&vec![b'A'; 600]).is_none());
        assert_eq!(verify_detached(msg, b"not base64!", std::slice::from_ref(&k.public)), Err(SigErr::Malformed));
        assert_eq!(verify_manifest(msg, b"", std::slice::from_ref(&k.public)).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
    }
}
