// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-3 additions (PLAN-S6 R1-18): mbench's own checks over the built
//! `ViceHook.dll`, which S6-0 could only check with `dumpbin` and
//! `scan-src.ps1`. Each test needs `MBENCH_VICEHOOK_DLL` (the verifier sets it
//! to `%LOCALAPPDATA%\mbench\vicehook\out\ViceHook.dll`) and skips without it;
//! the skip decision itself is tested. A disagreement with the S6-0 build
//! record fails here and is never reconciled by editing the pin.

use mbench_detect::pe;
use mbench_detect::sys;
use mbench_vicehook::pin::{VH_DELAY_IMPORTS, VH_DLL_SHA256, VH_DLL_SIZE, VH_IMPORTS};
use mbench_vicehook::verify::{is_network_dll, privacy_scan};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::PathBuf;

/// The skip rule: no variable, or an empty one, means skip.
fn built_dll_from(v: Option<OsString>) -> Option<PathBuf> {
    v.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The built DLL's bytes, after checking they are the pinned build (so every
/// later assertion is about exactly the pinned bytes).
fn built() -> Option<Vec<u8>> {
    let p = built_dll_from(std::env::var_os("MBENCH_VICEHOOK_DLL"))?;
    let b = std::fs::read(&p).expect("read MBENCH_VICEHOOK_DLL");
    assert_eq!(b.len() as u64, VH_DLL_SIZE, "MBENCH_VICEHOOK_DLL is not the pinned build (size)");
    assert_eq!(<[u8; 32]>::from(Sha256::digest(&b)), VH_DLL_SHA256, "MBENCH_VICEHOOK_DLL is not the pinned build (SHA-256)");
    Some(b)
}

macro_rules! built_or_skip {
    () => {
        match built() {
            Some(b) => b,
            None => {
                eprintln!("skipped: MBENCH_VICEHOOK_DLL unset");
                return;
            }
        }
    };
}

fn lower_sorted(v: Vec<String>) -> Vec<String> {
    let mut v: Vec<String> = v.into_iter().map(|s| s.to_ascii_lowercase()).collect();
    v.sort();
    v
}

#[test]
fn r1_18_skip_path() {
    assert_eq!(built_dll_from(None), None);
    assert_eq!(built_dll_from(Some(OsString::new())), None);
    assert_eq!(built_dll_from(Some("C:\\x\\ViceHook.dll".into())), Some(PathBuf::from("C:\\x\\ViceHook.dll")));
}

/// `pe::import_dlls` (static + delay) of the built DLL, lowercased and
/// sorted, equals `VH_IMPORTS`, which equals the S6-0 `dumpbin /imports` set
/// (d2d1, dwrite, gdi32, kernel32, ole32, user32); none is a network DLL.
#[test]
fn r1_18_imports_equal_pin() {
    let b = built_or_skip!();
    let all = lower_sorted(pe::import_dlls(&b).expect("parse imports"));
    assert_eq!(all, VH_IMPORTS);
    assert_eq!(lower_sorted(pe::static_import_dlls(&b).unwrap()), VH_IMPORTS);
    assert!(all.iter().all(|d| !is_network_dll(d)), "network import");
    assert_eq!(VH_IMPORTS, ["d2d1.dll", "dwrite.dll", "gdi32.dll", "kernel32.dll", "ole32.dll", "user32.dll"], "S6-0 dumpbin set");
}

/// The delay-import directory is empty (S6-0: `0 [0]`), read both through
/// the parser and from the raw data directory entry 13.
#[test]
fn r1_18_no_delay_imports() {
    let b = built_or_skip!();
    assert!(pe::delay_import_dlls(&b).unwrap().is_empty());
    assert!(VH_DELAY_IMPORTS.is_empty());
    let lfanew = u32::from_le_bytes(b[0x3c..0x40].try_into().unwrap()) as usize;
    let opt = lfanew + 24;
    assert_eq!(u16::from_le_bytes([b[opt], b[opt + 1]]), 0x20b, "PE32+");
    let e13 = opt + 112 + 13 * 8;
    assert_eq!(&b[e13..e13 + 8], &[0u8; 8], "delay-import data directory is not empty");
    let f = pe::image_facts(&b).unwrap();
    assert_eq!((f.machine, f.magic, f.characteristics & pe::IMAGE_FILE_DLL), (pe::MACHINE_AMD64, pe::MAGIC_PE32_PLUS, pe::IMAGE_FILE_DLL));
}

/// mbench's SR3 needle scan over the DLL bytes (UTF-8 and UTF-16LE views)
/// finds nothing; the build-path literal `lbench-build` (S6-0 needle N7) is
/// absent in both encodings too. Hits are reported by kind only.
#[test]
fn r1_18_needle_scan_clean() {
    let b = built_or_skip!();
    let needles = sys::host_needles(&sys::host_env());
    assert!(needles.identity_complete(), "no user-name or profile needle could be built");
    let hits = privacy_scan(&b, &needles);
    let kinds: Vec<String> = hits.iter().map(|h| format!("{:?}/{}", h.kind, h.view)).collect();
    assert!(hits.is_empty(), "privacy needles found in the built DLL: {kinds:?}");
    let lower: Vec<u8> = b.iter().map(u8::to_ascii_lowercase).collect();
    let lit = b"lbench-build";
    let wide: Vec<u8> = lit.iter().flat_map(|&c| [c, 0]).collect();
    assert!(!lower.windows(lit.len()).any(|w| w == lit), "build path literal (UTF-8)");
    assert!(!lower.windows(wide.len()).any(|w| w == wide.as_slice()), "build path literal (UTF-16LE)");
}

/// Negative probe: an in-memory copy with a planted `C:\Users\<user name>`
/// string, in UTF-8 and (separately) in UTF-16LE, is caught.
#[test]
fn r1_18_needle_scan_negative_probe() {
    let b = built_or_skip!();
    let needles = sys::host_needles(&sys::host_env());
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "x".into());
    let plant = format!("C:\\Users\\{user}\\AppData");
    for wide in [false, true] {
        let bytes: Vec<u8> = if wide { plant.encode_utf16().flat_map(u16::to_le_bytes).collect() } else { plant.as_bytes().to_vec() };
        let mut copy = b.clone();
        let at = copy.len() / 2 + usize::from(wide);
        copy[at..at + bytes.len()].copy_from_slice(&bytes);
        let hits = privacy_scan(&copy, &needles);
        assert!(!hits.is_empty(), "planted needle not found (wide = {wide})");
    }
}
