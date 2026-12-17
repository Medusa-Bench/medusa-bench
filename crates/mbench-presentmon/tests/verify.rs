// SPDX-License-Identifier: GPL-3.0-or-later
//! S5-4 (+ SEC5-3a, SEC5-8), S5-3 library side: verification refusals on
//! temp-dir fakes, and the real exe when `MBENCH_PRESENTMON` is set.
//! Every fake is written by the test kit (SR11); nothing here starts a process.

use mbench_presentmon::pin::Pin;
use mbench_presentmon::trust::{SigFail, SigVerifier, Signer, WinTrust};
use mbench_presentmon::{locate, verify, verify_with, PmEnv, PmRefuse};
use mbench_testkit as tk;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::fs::File;
use std::path::{Path, PathBuf};

const EXE: &str = "PresentMon-2.6.1-x64.exe";

fn env() -> PmEnv {
    PmEnv::default()
}

/// The real exe path from `MBENCH_PRESENTMON` (read once, never set).
fn real_exe() -> Option<PathBuf> {
    std::env::var_os("MBENCH_PRESENTMON").map(PathBuf::from)
}

/// Injected signature verifier; counts calls.
struct FakeSig {
    r: Result<Signer, SigFail>,
    calls: Cell<u32>,
}

impl FakeSig {
    fn new(r: Result<Signer, SigFail>) -> Self {
        FakeSig { r, calls: Cell::new(0) }
    }
}

impl SigVerifier for FakeSig {
    fn verify(&self, _f: &File, _p: &Path) -> Result<Signer, SigFail> {
        self.calls.set(self.calls.get() + 1);
        self.r.clone()
    }
}

const STUB_THUMB: [u8; 20] = [7; 20];

fn intel() -> Signer {
    Signer { org: "Intel Corporation".into(), thumbprint: STUB_THUMB }
}

fn stub_bytes() -> Vec<u8> {
    (0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect()
}

fn stub_pin(b: &[u8]) -> Pin {
    Pin { size: b.len() as u64, sha256: Sha256::digest(b).into(), signer_o: "Intel Corporation", thumbprint: STUB_THUMB }
}

/// What the S5-4 cases run against: the real exe + real pin + WinTrust when
/// `MBENCH_PRESENTMON` is set, else a validly hashed, unsigned stub with a
/// stub pin and an accepting fake verifier.
struct Subject {
    bytes: Vec<u8>,
    pin: Pin,
    sig: Box<dyn SigVerifier>,
}

fn subject() -> Subject {
    match real_exe() {
        Some(p) => Subject { bytes: std::fs::read(p).expect("read MBENCH_PRESENTMON"), pin: Pin::PRESENTMON, sig: Box::new(WinTrust) },
        None => {
            eprintln!("note: MBENCH_PRESENTMON unset; S5-4 cases run on a stub with an injected verifier");
            let b = stub_bytes();
            Subject { pin: stub_pin(&b), bytes: b, sig: Box::new(FakeSig::new(Ok(intel()))) }
        }
    }
}

/// `root/rel/<EXE>` holding `bytes`, alone in its folder.
fn place(root: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
    tk::put(root, &format!("{rel}\\{EXE}"), bytes)
}

fn code(r: Result<mbench_presentmon::VerifiedExe, PmRefuse>) -> &'static str {
    match r {
        Ok(_) => "OK",
        Err(e) => {
            assert!(!e.message().contains(":\\"), "message carries a path: {}", e.message());
            e.code()
        }
    }
}

fn run(s: &Subject, p: &Path) -> &'static str {
    code(verify_with(p, &env(), &s.pin, s.sig.as_ref()))
}

#[test]
fn s5_4_baseline_passes() {
    let t = tk::protected_temp();
    let s = subject();
    let p = place(t.path(), "pm", &s.bytes);
    let v = verify_with(&p, &env(), &s.pin, s.sig.as_ref()).expect("baseline verifies");
    assert_eq!(v.version(), "2.6.1");
    assert_eq!(v.signer_o(), "Intel Corporation");
    assert!(mbench_detect::guard::resolve(&p).to_string_lossy().eq_ignore_ascii_case(&v.final_path().to_string_lossy()));
}

#[test]
fn s5_4_hash_and_size() {
    let t = tk::protected_temp();
    let s = subject();
    // One flipped byte.
    let mut b = s.bytes.clone();
    let mid = b.len() / 2;
    b[mid] ^= 0x01;
    assert_eq!(run(&s, &place(t.path(), "flip", &b)), "PM_HASH_MISMATCH");
    // Right size (real pin), random bytes: refused before any signature call.
    let rnd: Vec<u8> = (0..mbench_presentmon::pin::PM_SIZE).map(|i| (i.wrapping_mul(6_364_136_223_846_793_005) >> 33) as u8).collect();
    let sig = FakeSig::new(Ok(intel()));
    assert_eq!(code(verify_with(&place(t.path(), "rnd", &rnd), &env(), &Pin::PRESENTMON, &sig)), "PM_HASH_MISMATCH");
    assert_eq!(sig.calls.get(), 0, "signature checked before the hash");
    // Real pin and real verifier, too.
    assert_eq!(code(verify(&place(t.path(), "rnd2", &rnd), &env())), "PM_HASH_MISMATCH");
    // Another size.
    assert_eq!(code(verify(&place(t.path(), "small", b"MZ not presentmon"), &env())), "PM_SIZE_MISMATCH");
    let mut big = s.bytes.clone();
    big.push(0);
    assert_eq!(run(&s, &place(t.path(), "big", &big)), "PM_SIZE_MISMATCH");
}

#[test]
fn s5_4_dir_rules() {
    let t = tk::protected_temp();
    let s = subject();
    let p = place(t.path(), "dll", &s.bytes);
    tk::put(t.path(), "dll\\dummy.dll", "x");
    assert_eq!(run(&s, &p), "PM_DIR_UNSAFE");
    let p = place(t.path(), "local", &s.bytes);
    tk::mkdir(t.path(), &format!("local\\{EXE}.local"));
    assert_eq!(run(&s, &p), "PM_DIR_UNSAFE");
    // SEC5-3a: an empty subfolder; one extra file of any extension.
    let p = place(t.path(), "sub", &s.bytes);
    tk::mkdir(t.path(), "sub\\empty");
    assert_eq!(run(&s, &p), "PM_DIR_UNSAFE");
    for ext in ["txt", "manifest", "exe", "ini", "bin"] {
        let rel = format!("x{ext}");
        let p = place(t.path(), &rel, &s.bytes);
        tk::put(t.path(), &format!("{rel}\\extra.{ext}"), "x");
        assert_eq!(run(&s, &p), "PM_DIR_UNSAFE", "extra .{ext}");
    }
    let e = verify_with(&t.path().join("xbin").join(EXE), &env(), &s.pin, s.sig.as_ref()).unwrap_err();
    assert!(e.message().contains("1 other file(s)") && !e.message().contains("extra"), "{}", e.message());
}

#[test]
fn sec5_3a_weak_acl() {
    let t = tk::protected_temp();
    let s = subject();
    let p = place(t.path(), "acl", &s.bytes);
    assert_eq!(run(&s, &p), "OK");
    tk::grant_add_file_to_authenticated_users(&t.path().join("acl"));
    assert_eq!(run(&s, &p), "PM_DIR_WEAK_ACL");
}

#[test]
fn s5_4_path_rules() {
    let t = tk::protected_temp();
    let s = subject();
    // Junction on the path.
    place(t.path(), "real\\pm", &s.bytes);
    tk::junction(&t.path().join("link"), &t.path().join("real"));
    assert_eq!(run(&s, &t.path().join("link").join("pm").join(EXE)), "PM_PATH_REPARSE");
    // UNC, device and verbatim forms.
    for bad in ["\\\\server\\share\\pm\\PresentMon.exe", "\\\\.\\C:\\pm\\PresentMon.exe", "\\\\?\\C:\\pm\\PresentMon.exe", "\\\\?\\UNC\\srv\\x\\p.exe", "pm\\PresentMon.exe"] {
        assert_eq!(run(&s, Path::new(bad)), "PM_PATH_REJECTED", "{bad}");
    }
    // Trailing dot / space component.
    let base = t.path().to_string_lossy().into_owned();
    assert_eq!(run(&s, Path::new(&format!("{base}\\real.\\pm\\{EXE}"))), "PM_PATH_REJECTED");
    assert_eq!(run(&s, Path::new(&format!("{base}\\real\\.\\pm\\{EXE}"))), "PM_PATH_REJECTED");
    // Inside a fake package; under a folder holding game-dir.txt (SEC5-8).
    tk::put(t.path(), "Larp\\bin\\larp.exe", "x");
    assert_eq!(run(&s, &place(t.path(), "Larp\\tools\\pm", &s.bytes)), "PM_PATH_PROTECTED");
    tk::put(t.path(), "gd\\game-dir.txt", "D:\\Games\\GTA\n");
    assert_eq!(run(&s, &place(t.path(), "gd\\a\\pm", &s.bytes)), "PM_PATH_PROTECTED");
    // Missing file.
    assert_eq!(run(&s, &t.path().join("nothere").join(EXE)), "PM_EXE_NOT_FOUND");
}

/// SEC5-8: an 8.3 short-path input resolves to the same file and passes.
#[test]
fn sec5_8_short_path_passes() {
    let t = tk::protected_temp();
    let s = subject();
    let p = place(t.path(), "Long Folder Name For Short Path", &s.bytes);
    match tk::short_path(&p) {
        Some(sp) => {
            assert_ne!(sp, p);
            assert_eq!(run(&s, &sp), "OK");
        }
        None => eprintln!("skipped: 8.3 names are disabled on this volume"),
    }
}

/// S5-4: the signature path through the injected verifier.
#[test]
fn s5_4_signature_failures() {
    let t = tk::protected_temp();
    let b = stub_bytes();
    let pin = stub_pin(&b);
    let p = place(t.path(), "sig", &b);
    let go = |r: Result<Signer, SigFail>| code(verify_with(&p, &env(), &pin, &FakeSig::new(r)));
    assert_eq!(go(Ok(intel())), "OK");
    // TRUST_E_NOSIGNATURE, TRUST_E_BAD_DIGEST, CERT_E_UNTRUSTEDROOT, CERT_E_REVOKED, TRUST_E_EXPLICIT_DISTRUST.
    for hr in [0x800B_0100u32, 0x8009_6010, 0x800B_0109, 0x800B_010C, 0x800B_0111] {
        assert_eq!(go(Err(SigFail::Invalid(hr as i32))), "PM_SIGNATURE_INVALID");
    }
    assert_eq!(go(Err(SigFail::Unavailable)), "PM_SIGNATURE_INVALID");
    assert_eq!(go(Err(SigFail::NoSigner)), "PM_SIGNER_UNEXPECTED");
    for org in ["Intel Corporation Ltd", "Not Intel Corporation", "intel corporation"] {
        assert_eq!(go(Ok(Signer { org: org.into(), thumbprint: STUB_THUMB })), "PM_SIGNER_UNEXPECTED", "{org}");
    }
    assert_eq!(go(Ok(Signer { org: "Intel Corporation".into(), thumbprint: [8; 20] })), "PM_SIGNER_UNEXPECTED");
    // The real verifier on the unsigned stub.
    assert_eq!(code(verify_with(&p, &env(), &pin, &WinTrust)), "PM_SIGNATURE_INVALID");
}

/// §3.2: `--presentmon` wins over `MBENCH_PRESENTMON`; neither = not configured (exit 2).
#[test]
fn locate_order() {
    let mut e = env();
    let r = locate(None, &e).unwrap_err();
    assert_eq!((r.code(), r.exit()), ("PM_EXE_NOT_CONFIGURED", 2));
    e.presentmon = Some(PathBuf::from("C:\\from-env.exe"));
    assert_eq!(locate(None, &e).unwrap(), PathBuf::from("C:\\from-env.exe"));
    assert_eq!(locate(Some(Path::new("C:\\from-arg.exe")), &e).unwrap(), PathBuf::from("C:\\from-arg.exe"));
    assert_eq!(PmRefuse::HashMismatch { expected: String::new(), found: String::new() }.exit(), 3);
}

/// S5-3 / SEC5-3a (library side): the installed exe passes with the real pin
/// and the real Authenticode check.
#[test]
fn s5_3_real_exe_verifies() {
    let Some(p) = real_exe() else {
        eprintln!("skipped: MBENCH_PRESENTMON is not set");
        return;
    };
    let v = verify(&p, &env()).unwrap_or_else(|e| panic!("{}: {}", e.code(), e.message()));
    assert_eq!(v.sha256_hex(), "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a");
    assert_eq!(v.signer_o(), "Intel Corporation");
}

/// §3.4: the pinned exe's import table (S1 PE parser). Every import is an
/// API set or a DLL present in System32; the list is recorded in DEPENDENCIES.md.
#[test]
fn s3_4_exe_imports_are_system32() {
    let Some(p) = real_exe() else {
        eprintln!("skipped: MBENCH_PRESENTMON is not set");
        return;
    };
    let b = std::fs::read(p).unwrap();
    let mut dlls: Vec<String> = mbench_detect::pe::import_dlls(&b).expect("imports").into_iter().map(|d| d.to_lowercase()).collect();
    dlls.sort();
    let sys32 = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
    for d in &dlls {
        assert!(d.starts_with("api-ms-win-") || d.starts_with("ext-ms-") || sys32.join(d).is_file(), "{d} is not in System32");
    }
    eprintln!("imports: {}", dlls.join(", "));
}
