// SPDX-License-Identifier: GPL-3.0-or-later
//! SECV11-11 INI rules and the SECV11-3 masked baseline.

use crate::ini;
use crate::table;

#[test]
fn a2_ini_ambiguous() {
    assert_eq!(ini::parse(b"[a]\nx = 1\n[b]\n[A]\n").unwrap_err().code, "INI_AMBIGUOUS");
    assert_eq!(ini::parse(b"[a]\nx = 1\nX = 2\n").unwrap_err().code, "INI_AMBIGUOUS");
    assert!(ini::parse(b"[a]\nx = 1\n[b]\nx = 2\n").is_ok());
}

#[test]
fn a3_byte_exact_preservation() {
    let src: &[u8] = b"\xEF\xBB\xBF; comment = not a key\r\n[Upscalers]\r\nDx12Upscaler = fsr31   \t; trailing comment\nDx11Upscaler=auto\r\n  # another comment  \n\n[Other]\r\nk = v";
    let out = ini::parse(src).unwrap().replaced("upscalers", "dx12upscaler", "xess").unwrap();
    let want: &[u8] = b"\xEF\xBB\xBF; comment = not a key\r\n[Upscalers]\r\nDx12Upscaler = xess   \t; trailing comment\nDx11Upscaler=auto\r\n  # another comment  \n\n[Other]\r\nk = v";
    assert_eq!(out, want);
    let back = ini::parse(&out).unwrap().replaced("Upscalers", "Dx12Upscaler", "fsr31").unwrap();
    assert_eq!(back, src);
    assert_eq!(ini::parse(src).unwrap().replaced("Upscalers", "Missing", "x").unwrap_err().code, "INI_KEY_MISSING");
}

#[test]
fn masked_hash_ignores_only_allowlisted_values() {
    let t = table::production();
    let a = super::OPTI.as_bytes();
    let b = super::opti_with("xess");
    assert_eq!(ini::masked_sha256(a, &t, 0).unwrap(), ini::masked_sha256(&b, &t, 0).unwrap());
    let c = super::OPTI.replace("CheckForUpdate = false", "CheckForUpdate = fals3");
    assert_ne!(ini::masked_sha256(a, &t, 0).unwrap(), ini::masked_sha256(c.as_bytes(), &t, 0).unwrap());
    // The fixture pins match the fixture files.
    let p = super::fixture_pins();
    assert_eq!(p.get(0).unwrap(), crate::hex(&ini::masked_sha256(a, &t, 0).unwrap()));
    assert_eq!(p.get(1).unwrap(), crate::hex(&ini::masked_sha256(super::SETTINGS.as_bytes(), &t, 1).unwrap()));
}

/// PV11-3: zero entries is the unpinned state (proven on a fixture, not
/// the production pins). The shipped pins are checked exactly either way:
/// the embedded text is the committed file byte for byte; empty refuses
/// every index; a capture pins every allowlisted index exactly once.
#[test]
fn a11_unpinned_state_and_shipped_pins() {
    let e = super::empty_pins();
    assert_eq!(e.get(0).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
    assert_eq!(e.get(1).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
    let one = super::idx1_only_pins();
    assert_eq!(one.get(0).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
    assert_eq!(one.get(1).unwrap(), super::fixture_pins().get(1).unwrap());

    let p = crate::pins::production();
    let on_disk = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("pins").join("config-baseline.json")).unwrap();
    assert_eq!(crate::hex(&crate::sha256(crate::pins::PRODUCTION_TEXT.as_bytes())), crate::hex(&crate::sha256(&on_disk)), "the embedded pins are the committed file");
    let reparsed = crate::pins::Pins::parse(std::str::from_utf8(&on_disk).unwrap()).unwrap();
    assert_eq!(reparsed.entries.len(), p.entries.len());
    if p.entries.is_empty() {
        assert_eq!(p.get(0).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
        assert_eq!(p.get(1).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
    } else {
        assert_eq!(p.entries.len(), crate::paths::ALLOWLIST.len(), "a capture pins every allowlisted index");
        let fx = super::fixture_pins();
        for idx in 0..crate::paths::ALLOWLIST.len() {
            let h = p.get(idx).unwrap();
            assert_eq!(p.entries.iter().filter(|e| e.idx == idx).count(), 1, "index {idx}");
            assert_eq!(reparsed.get(idx).unwrap(), h, "index {idx}");
            assert_ne!(h, fx.get(idx).unwrap(), "index {idx}: the real capture is not the synthetic fixture");
            assert!(p.entries.iter().all(|e| !e.source.trim().is_empty()));
        }
    }
    // deny_unknown_fields; a source on every entry.
    assert!(crate::pins::Pins::parse(r#"{"schema":"lbench-sweep-pins/1","source":"x","entries":[],"extra":1}"#).is_err());
    assert!(crate::pins::Pins::parse(&format!(r#"{{"schema":"lbench-sweep-pins/1","source":"x","entries":[{{"idx":0,"masked_sha256":"{}","source":" "}}]}}"#, "a".repeat(64))).is_err());
}
