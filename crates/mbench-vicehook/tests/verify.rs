// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-3 (library side): `verify` refusals on synthetic PE fixtures and, when
//! `MBENCH_VICEHOOK_DLL` is set, on the built DLL and tampered copies of it.
//! Every fixture is written by the test kit (SR11); nothing is loaded.

use mbench_testkit as tk;
use mbench_testkit::vh::{pe_image, PeSpec, VH_EXPORTS, VH_IMPORTS};
use mbench_vicehook::pin::{self, Pin};
use mbench_vicehook::verify::{check_pe, is_network_dll, verify_with, PeWhy, VhRefuse};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// A pin for `bytes` with the real import / export rules.
fn pin_for(bytes: &[u8]) -> Pin {
    Pin { size: bytes.len() as u64, sha256: Sha256::digest(bytes).into(), ..Pin::VICEHOOK }
}

fn real_dll() -> Option<PathBuf> {
    std::env::var_os("MBENCH_VICEHOOK_DLL").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The subject: the built DLL and the real pin when `MBENCH_VICEHOOK_DLL` is
/// set, else the look-alike fixture and its own pin.
fn subject() -> (Vec<u8>, Pin) {
    match real_dll() {
        Some(p) => (std::fs::read(p).expect("read MBENCH_VICEHOOK_DLL"), Pin::VICEHOOK),
        None => {
            eprintln!("note: MBENCH_VICEHOOK_DLL unset; S6-3 cases run on the look-alike fixture with its own pin");
            let b = tk::vh::vh_like_dll();
            let p = pin_for(&b);
            (b, p)
        }
    }
}

#[test]
fn s6_3_good_file_verifies() {
    let (b, pin) = subject();
    let t = tk::temp();
    let p = tk::put(t.path(), "ok\\ViceHook.dll", &b);
    let v = verify_with(&p, &pin).expect("verifies");
    assert_eq!(v.version, "0.6.0");
    assert_eq!(&v.commit[..7], "61ea9b7");
    assert_eq!(v.imports, VH_IMPORTS);
    assert!(v.delay_imports.is_empty());
    assert_eq!(v.size, b.len() as u64);
}

#[test]
fn s6_3_flipped_byte_is_hash_mismatch() {
    let (mut b, pin) = subject();
    let i = b.len() / 2;
    b[i] ^= 0x01;
    let t = tk::temp();
    let p = tk::put(t.path(), "ViceHook.dll", &b);
    let e = verify_with(&p, &pin).unwrap_err();
    assert!(matches!(e, VhRefuse::HashMismatch { size_differs: false, found: Some(_) }), "{e:?}");
    assert_eq!((e.code(), e.exit()), ("VH_HASH_MISMATCH", 3));
}

#[test]
fn s6_3_truncated_copy_is_hash_mismatch() {
    let (b, pin) = subject();
    let t = tk::temp();
    let p = tk::put(t.path(), "ViceHook.dll", &b[..b.len() - 1]);
    let e = verify_with(&p, &pin).unwrap_err();
    assert_eq!(e, VhRefuse::HashMismatch { size_differs: true, found: None });
    assert_eq!(e.exit(), 3);
    // One byte longer: refused on size too.
    let mut long = b.clone();
    long.push(0);
    let p2 = tk::put(t.path(), "long\\ViceHook.dll", &long);
    assert_eq!(verify_with(&p2, &pin).unwrap_err(), VhRefuse::HashMismatch { size_differs: true, found: None });
}

#[test]
fn s6_3_junction_and_directory_are_not_regular() {
    let (b, pin) = subject();
    let t = tk::temp();
    let real = tk::put(t.path(), "real\\ViceHook.dll", &b);
    assert!(verify_with(&real, &pin).is_ok());
    let link = t.path().join("j");
    tk::junction(&link, &t.path().join("real"));
    let e = verify_with(&link.join("ViceHook.dll"), &pin).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("VH_NOT_REGULAR", 3));
    // The junction itself named as the file.
    assert_eq!(verify_with(&link, &pin).unwrap_err().code(), "VH_NOT_REGULAR");
    // A directory.
    let d = tk::mkdir(t.path(), "dir\\ViceHook.dll");
    let e = verify_with(&d, &pin).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("VH_NOT_REGULAR", 3));
}

#[test]
fn s6_3_missing_and_bad_paths_exit_2() {
    let t = tk::temp();
    let e = verify_with(&t.path().join("none.dll"), &Pin::VICEHOOK).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("VH_DLL_NOT_FOUND", 2));
    for bad in ["ViceHook.dll", "\\\\server\\share\\ViceHook.dll", "C:\\x\\.\\ViceHook.dll", "C:\\x.\\ViceHook.dll", "C:\\x \\ViceHook.dll", "C:\\a\\..\\ViceHook.dll"] {
        let e = verify_with(&PathBuf::from(bad), &Pin::VICEHOOK).unwrap_err();
        assert_eq!((e.code(), e.exit()), ("VH_PATH_REJECTED", 2), "{bad}");
    }
}

/// A fixture whose hash is pinned but whose PE content breaks a rule.
fn pe_case(spec: &PeSpec<'_>) -> VhRefuse {
    let b = pe_image(spec);
    let t = tk::temp();
    let p = tk::put(t.path(), "ViceHook.dll", &b);
    verify_with(&p, &pin_for(&b)).unwrap_err()
}

#[test]
fn s6_3_pe_rules_refuse_with_vh_pe_unexpected() {
    let base = PeSpec { exports: VH_EXPORTS, imports: VH_IMPORTS, ..PeSpec::default() };
    // A network import (the plan's probe): winhttp.dll.
    let net = [VH_IMPORTS, &["winhttp.dll"][..]].concat();
    let e = pe_case(&PeSpec { imports: &net, ..base.clone() });
    assert_eq!(e, VhRefuse::PeUnexpected(PeWhy::NetworkImport("winhttp.dll".into())));
    assert_eq!((e.code(), e.exit()), ("VH_PE_UNEXPECTED", 3));
    // A network delay-load import, and a network api set.
    assert_eq!(pe_case(&PeSpec { delay_imports: &["WS2_32.dll"], ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::NetworkImport("ws2_32.dll".into())));
    let apiset = [VH_IMPORTS, &["api-ms-win-core-winhttp-l1-1-0.dll"][..]].concat();
    assert!(matches!(pe_case(&PeSpec { imports: &apiset, ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::NetworkImport(_))));
    // An import outside the pin that is not a network DLL.
    let extra = [VH_IMPORTS, &["advapi32.dll"][..]].concat();
    assert_eq!(pe_case(&PeSpec { imports: &extra, ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::ImportNotPinned("advapi32.dll".into())));
    // Any delay-load import (the pin has none).
    assert_eq!(pe_case(&PeSpec { delay_imports: &["d2d1.dll"], ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::DelayImportNotPinned("d2d1.dll".into())));
    // A missing export.
    assert_eq!(pe_case(&PeSpec { exports: &VH_EXPORTS[1..], ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::MissingExport("getGameVersion".into())));
    // PE32, not AMD64, not a DLL, not a PE.
    assert_eq!(pe_case(&PeSpec { magic: 0x10b, ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::NotPe32Plus));
    assert_eq!(pe_case(&PeSpec { machine: 0x14c, ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::NotAmd64));
    assert_eq!(pe_case(&PeSpec { characteristics: 0x0022, ..base.clone() }), VhRefuse::PeUnexpected(PeWhy::NotDll));
    let junk = vec![0x41u8; 4096];
    let t = tk::temp();
    let p = tk::put(t.path(), "ViceHook.dll", &junk);
    assert_eq!(verify_with(&p, &pin_for(&junk)).unwrap_err(), VhRefuse::PeUnexpected(PeWhy::Unparsable));
    // Positive control: the base fixture passes.
    let ok = pe_image(&base);
    assert!(check_pe(&ok, &pin_for(&ok)).is_ok());
}

#[test]
fn s6_3_network_list() {
    for d in pin::NET_DLLS {
        assert!(is_network_dll(d), "{d}");
    }
    assert!(is_network_dll("api-ms-win-core-sockets-l1-1-0.dll"));
    assert!(is_network_dll("api-ms-win-net-isolation-l1-1-0.dll"));
    assert!(!is_network_dll("api-ms-win-core-file-l1-1-0.dll"));
    for d in VH_IMPORTS {
        assert!(!is_network_dll(d), "{d}");
    }
}

/// The hash check comes first: a file with the right size but other bytes is
/// a hash mismatch even when its PE content would also be refused.
#[test]
fn s6_3_hash_before_pe() {
    let b = pe_image(&PeSpec { imports: &["winhttp.dll"], ..PeSpec::default() });
    let mut pin = pin_for(&b);
    pin.sha256[0] ^= 1;
    let t = tk::temp();
    let p = tk::put(t.path(), "ViceHook.dll", &b);
    assert!(matches!(verify_with(&p, &pin).unwrap_err(), VhRefuse::HashMismatch { size_differs: false, .. }));
}

/// Tampered copies of the real built DLL (only with `MBENCH_VICEHOOK_DLL`).
#[test]
fn s6_3_real_dll_and_tampered_copies() {
    let Some(p) = real_dll() else {
        eprintln!("skipped: MBENCH_VICEHOOK_DLL unset");
        return;
    };
    let v = mbench_vicehook::verify(&p).expect("the built DLL verifies against the real pin");
    assert_eq!(v.sha256, pin::hex(&pin::VH_DLL_SHA256));
    let b = std::fs::read(&p).unwrap();
    let t = tk::temp();
    let mut flipped = b.clone();
    flipped[0x400] ^= 0x80;
    let f = tk::put(t.path(), "flip\\ViceHook.dll", &flipped);
    assert_eq!(mbench_vicehook::verify(&f).unwrap_err().code(), "VH_HASH_MISMATCH");
    let tr = tk::put(t.path(), "trunc\\ViceHook.dll", &b[..b.len() / 2]);
    assert_eq!(mbench_vicehook::verify(&tr).unwrap_err().code(), "VH_HASH_MISMATCH");
}

/// R1-18 scanner itself (always runs): a planted path is found in the UTF-8
/// view and in the UTF-16LE view at both byte alignments; clean bytes give no hit.
#[test]
fn r1_18_privacy_scan_views() {
    use mbench_core::privacy::{NeedleKind, Needles};
    use mbench_vicehook::verify::privacy_scan;
    let mut n = Needles::base();
    n.add(NeedleKind::Username, "SomeName");
    let clean: Vec<u8> = (0..65536u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    assert!(privacy_scan(&clean, &n).is_empty());
    let plant = "D:\\Data\\SOMENAME\\x";
    for (wide, odd) in [(false, false), (true, false), (true, true)] {
        let bytes: Vec<u8> = if wide { plant.encode_utf16().flat_map(u16::to_le_bytes).collect() } else { plant.as_bytes().to_vec() };
        let mut b = clean.clone();
        let at = 1000 + usize::from(odd);
        b[at..at + bytes.len()].copy_from_slice(&bytes);
        let hits = privacy_scan(&b, &n);
        assert!(hits.iter().any(|h| h.kind == NeedleKind::Username), "wide {wide} odd {odd}");
    }
}

/// R3-9 (FIX1-SEC-1): needles that contain `&` (a `Documents` path and a
/// `Username`) are caught by the scanner in the UTF-8 view and in the
/// UTF-16LE view at both byte alignments.
#[test]
fn r3_9_privacy_scan_ampersand_needles() {
    use mbench_core::privacy::{NeedleKind, Needles};
    use mbench_vicehook::verify::privacy_scan;
    let mut n = Needles::base();
    n.add(NeedleKind::Documents, "C:\\Users\\SomeName\\OneDrive - A & B Corp\\Documents");
    n.add(NeedleKind::Username, "A&B");
    let clean: Vec<u8> = (0..65536u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    assert!(privacy_scan(&clean, &n).is_empty());
    for (kind, plant) in [(NeedleKind::Documents, "E:\\Users\\SomeName\\OneDrive - A & B Corp\\Documents\\x"), (NeedleKind::Username, "owner=A&B.")] {
        for (wide, odd) in [(false, false), (true, false), (true, true)] {
            let bytes: Vec<u8> = if wide { plant.encode_utf16().flat_map(u16::to_le_bytes).collect() } else { plant.as_bytes().to_vec() };
            let mut b = clean.clone();
            let at = 1000 + usize::from(odd);
            b[at..at + bytes.len()].copy_from_slice(&bytes);
            let hits = privacy_scan(&b, &n);
            assert!(hits.iter().any(|h| h.kind == kind), "{kind:?} wide {wide} odd {odd}");
        }
    }
}
