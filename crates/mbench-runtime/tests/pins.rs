// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-P A10: the test-copy pins loader. Unknown fields (a masked
//! `OptiScaler.ini` field included), bad hex, duplicate case-folded names,
//! `..` and absolute names are refused; a `larp_exe` pin that differs from
//! the manifest's `larp.exe` entry, and a non-empty file with no `larp.exe`
//! entry, are `PINS_INCONSISTENT`; the embedded file loads (and ships
//! empty until the user-confirmed capture), and once non-empty its title pin
//! starts with `e95020b2` (E2-5).

use mbench_runtime::pins::{larp_testcopy_pins, PinsError, TestCopyPins, LARP_TESTCOPY_PINS_JSON, TITLE_SHA256_PREFIX};
use serde_json::json;

const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const H2: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const HT: &str = "e95020b2aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn pin(h: &str) -> serde_json::Value {
    json!({ "sha256": h, "source": "test" })
}

/// A valid, non-empty document.
fn good() -> serde_json::Value {
    json!({
        "schema": "lbench-testcopy-pins/1",
        "source": "test",
        "larp_exe": pin(H1),
        "title_exe": pin(HT),
        "optiscaler_ini": pin(H2),
        "fakenvapi_ini": pin(H2),
        "manifest": [
            { "name": "larp.exe", "sha256": H1, "source": "test" },
            { "name": "fsr\\amd_fidelityfx_dx12.dll", "sha256": H2, "source": "test" }
        ],
        "mutable": [
            { "name": "OptiScaler.ini", "reason": "f" },
            { "name": "fakenvapi.ini", "reason": "f" },
            { "name": "OptiScaler.log", "reason": "log" }
        ]
    })
}

fn parse(v: &serde_json::Value) -> Result<TestCopyPins, PinsError> {
    TestCopyPins::parse(&v.to_string())
}

fn code(v: &serde_json::Value) -> &'static str {
    match parse(v) {
        Ok(_) => "OK",
        Err(e) => e.code(),
    }
}

#[test]
fn a10_good_document_loads() {
    let p = parse(&good()).unwrap();
    assert_eq!(p.manifest.len(), 2);
    assert_eq!(p.manifest[1].folded, "fsr\\amd_fidelityfx_dx12.dll");
    assert_eq!(p.mutable, ["optiscaler.ini", "fakenvapi.ini", "optiscaler.log"]);
    assert!(!p.is_empty());
    assert!(TestCopyPins::parse_embedded(&good().to_string()).is_ok());
}

#[test]
fn a10_unknown_fields_refused() {
    let mut v = good();
    v["extra"] = json!(1);
    assert_eq!(code(&v), "PINS_PARSE");
    // V1-P A10 as amended by V1-1G: the only masked field is
    // `optiscaler_ini_sweep_masked`; any other masked shape or name is refused.
    let mut v = good();
    v["optiscaler_ini"]["mask"] = json!(["[Plugins]"]);
    assert_eq!(code(&v), "PINS_PARSE");
    let mut v = good();
    v["optiscaler_ini_masked"] = pin(H2);
    assert_eq!(code(&v), "PINS_PARSE");
    let mut v = good();
    v["manifest"][0]["mtime"] = json!(0);
    assert_eq!(code(&v), "PINS_PARSE");
}

#[test]
fn a10_bad_hex_refused() {
    for bad in ["ABCD", &H1.replace('1', "A"), &H1[..63], &format!("{}g", &H1[..63])] {
        let mut v = good();
        v["manifest"][1]["sha256"] = json!(bad);
        assert_eq!(code(&v), "PINS_INVALID", "{bad}");
        let mut v = good();
        v["optiscaler_ini"]["sha256"] = json!(bad);
        assert_eq!(code(&v), "PINS_INVALID", "{bad}");
    }
}

#[test]
fn a10_names_refused() {
    for bad in ["..\\x.dll", "fsr\\..\\x.dll", ".\\x.dll", "C:\\x.dll", "\\x.dll", "fsr/x.dll", "x.dll:ads", "fsr\\\\x.dll", "", "x.dll.", "x.dll "] {
        let mut v = good();
        v["manifest"][1]["name"] = json!(bad);
        assert_eq!(code(&v), "PINS_INVALID", "{bad:?}");
    }
    // Duplicate case-folded names: in the manifest, and across manifest/mutable.
    let mut v = good();
    v["manifest"][1]["name"] = json!("LARP.EXE");
    assert_eq!(code(&v), "PINS_INVALID");
    let mut v = good();
    v["mutable"][2]["name"] = json!("optiscaler.INI");
    assert_eq!(code(&v), "PINS_INVALID");
    let mut v = good();
    v["mutable"][2]["name"] = json!("FSR\\AMD_FIDELITYFX_DX12.DLL");
    assert_eq!(code(&v), "PINS_INVALID");
}

/// The mutable list holds only the two INI files and `.log` names; any other
/// `.dll`, `.asi`, `.exe` or `.ini` is refused.
#[test]
fn a10_mutable_list_is_closed() {
    for bad in ["x.dll", "x.asi", "x.exe", "other.ini", "fsr\\x.dll", "notes.txt"] {
        let mut v = good();
        v["mutable"][2]["name"] = json!(bad);
        assert_eq!(code(&v), "PINS_INVALID", "{bad}");
    }
    let mut v = good();
    v["mutable"][2]["reason"] = json!(" ");
    assert_eq!(code(&v), "PINS_INVALID");
}

#[test]
fn a10_cross_field_rules() {
    // larp_exe differs from the manifest's larp.exe entry.
    let mut v = good();
    v["larp_exe"] = pin(H2);
    assert_eq!(code(&v), "PINS_INCONSISTENT");
    // Non-empty with no larp.exe manifest entry.
    let mut v = good();
    v["manifest"].as_array_mut().unwrap().remove(0);
    assert_eq!(code(&v), "PINS_INCONSISTENT");
    // Non-empty with a hash missing.
    for k in ["larp_exe", "title_exe", "optiscaler_ini", "fakenvapi_ini"] {
        let mut v = good();
        v[k] = json!(null);
        assert_eq!(code(&v), "PINS_INCONSISTENT", "{k}");
    }
    // The embedded form needs the E2-5 title prefix; plain parse (fixtures) does not.
    let mut v = good();
    v["title_exe"] = pin(H2);
    assert_eq!(code(&v), "OK");
    assert_eq!(TestCopyPins::parse_embedded(&v.to_string()).map_err(|e| e.code()), Err("PINS_INCONSISTENT"));
}

/// The embedded file loads with no fallback; until the capture is committed
/// it is empty; once non-empty its title pin carries the E2-5 prefix.
#[test]
fn a10_embedded_pins() {
    let p = larp_testcopy_pins();
    assert_eq!(TestCopyPins::parse_embedded(LARP_TESTCOPY_PINS_JSON).as_ref(), Ok(&p));
    if p.is_empty() {
        assert!(p.manifest.is_empty() && p.larp_exe.is_none() && p.title_exe.is_none());
    } else {
        assert!(p.title_exe.as_deref().unwrap().starts_with(TITLE_SHA256_PREFIX));
    }
    assert_eq!(TITLE_SHA256_PREFIX, "e95020b2");
    // The shipped mutable list is exactly the two INI files (plus logs once captured).
    assert!(p.mutable.starts_with(&["optiscaler.ini".to_string(), "fakenvapi.ini".to_string()]));
    assert!(p.mutable[2..].iter().all(|m| m.ends_with(".log")));
}

// ---------------------------------------------------------------------------
// V1-1G G-A6: the one optional field `optiscaler_ini_sweep_masked`.
// ---------------------------------------------------------------------------

#[test]
fn v1_1g_g_a6_masked_field_optional_and_validated() {
    // Absent: loads, None (the committed pins keep loading).
    let p = parse(&good()).unwrap();
    assert_eq!(p.optiscaler_ini_sweep_masked, None);
    // Present and valid: loads, carried as-is.
    let mut v = good();
    v["optiscaler_ini_sweep_masked"] = pin(H1);
    assert_eq!(parse(&v).unwrap().optiscaler_ini_sweep_masked.as_deref(), Some(H1));
    assert!(TestCopyPins::parse_embedded(&v.to_string()).is_ok());
    // Bad hex, upper-case hex, empty or blank source, an extra sub-field, a wrong type.
    for bad in [
        json!({ "sha256": "xyz", "source": "t" }),
        json!({ "sha256": "A".repeat(64), "source": "t" }),
        json!({ "sha256": H1, "source": "" }),
        json!({ "sha256": H1, "source": "  " }),
    ] {
        let mut v = good();
        v["optiscaler_ini_sweep_masked"] = bad.clone();
        assert_eq!(code(&v), "PINS_INVALID", "{bad}");
    }
    for bad in [json!({ "sha256": H1, "source": "t", "mask": ["Upscalers"] }), json!(H1), json!({ "sha256": H1 })] {
        let mut v = good();
        v["optiscaler_ini_sweep_masked"] = bad.clone();
        assert_eq!(code(&v), "PINS_PARSE", "{bad}");
    }
    // Another unknown top-level field is still refused.
    let mut v = good();
    v["optiscaler_ini_sweep_masked"] = pin(H1);
    v["optiscaler_ini_sweep_mask"] = json!([["Upscalers", "Dx12Upscaler"]]);
    assert_eq!(code(&v), "PINS_PARSE");
    // A document holding only the masked field is not empty, and is inconsistent.
    let v = json!({ "schema": "lbench-testcopy-pins/1", "source": "t", "larp_exe": null, "title_exe": null, "optiscaler_ini": null, "fakenvapi_ini": null, "optiscaler_ini_sweep_masked": pin(H1), "manifest": [], "mutable": [] });
    assert_eq!(code(&v), "PINS_INCONSISTENT");
}

#[test]
fn v1_1g_mask_constants_shape() {
    use mbench_runtime::pins::{OPTISCALER_SWEEP_MASK, OPTISCALER_SWEEP_MASK_DOMAIN};
    assert_eq!(OPTISCALER_SWEEP_MASK, &[("Upscalers", "Dx12Upscaler")]);
    assert_eq!(OPTISCALER_SWEEP_MASK.len(), OPTISCALER_SWEEP_MASK_DOMAIN.len());
    assert!(OPTISCALER_SWEEP_MASK_DOMAIN.iter().all(|d| !d.is_empty() && d.iter().all(|v| mbench_runtime::ini::value_ok(v.as_bytes()))));
}

#[test]
fn v1_1g_checked_masked_rules() {
    use mbench_runtime::ini::{checked_masked, unsafe_bytes, value_ok, MaskError, MASK};
    let keys: &[(&str, &str)] = &[("Upscalers", "Dx12Upscaler")];
    let dom: &[&[&str]] = &[&["fsr31", "xess", "fsr22"]];
    let ok = b"[Upscalers]\r\nDx12Upscaler = xess ; comment\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n";
    let m = checked_masked(ok, keys, dom).unwrap();
    assert_eq!(m, [&b"[Upscalers]\r\nDx12Upscaler = "[..], MASK, &b" ; comment\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n"[..]].concat());
    let cases: [(&[u8], MaskError); 9] = [
        (b"[Upscalers]\r\nDx12Upscaler = xess\r[Libraries]\rXeSSPath=C:\\x\\evil.dll\r\n", MaskError::UnsafeBytes),
        (b"[Upscalers]\r\nDx12Upscaler = xess\0more\r\n", MaskError::UnsafeBytes),
        (b"[Upscalers]\r\nDx12Upscaler = xess\r\n[Plugins]\rX=1\r\n", MaskError::UnsafeBytes),
        (b"[Upscalers]\r\nDx12Upscaler = xess\r\nDx12Upscaler = fsr31\r\n", MaskError::Ambiguous),
        (b"[Upscalers]\r\nDx12Upscaler = xess\r\n[Upscalers]\r\nX=1\r\n", MaskError::Ambiguous),
        (b"[Upscalers]\r\nOther = xess\r\n", MaskError::KeyMissing),
        (b"[Upscalers]\r\nDx12Upscaler = dlss\r\n", MaskError::Value),
        (b"[Upscalers]\r\nDx12Upscaler = xe ss\r\n", MaskError::Value),
        (b"[Upscalers]\r\nDx12Upscaler = xess=1\r\n", MaskError::Value),
    ];
    for (b, want) in cases {
        assert_eq!(checked_masked(b, keys, dom), Err(want), "{}", String::from_utf8_lossy(b));
    }
    let long = format!("[Upscalers]\r\nDx12Upscaler = {}\r\n", "a".repeat(65));
    assert_eq!(checked_masked(long.as_bytes(), keys, dom), Err(MaskError::Value));
    assert!(unsafe_bytes(b"a\rb") && unsafe_bytes(b"a\0") && unsafe_bytes(b"a\r") && !unsafe_bytes(b"a\r\nb\n"));
    assert!(value_ok(b"fsr31") && !value_ok(b"") && !value_ok(&[b'a'; 65]) && value_ok(&[b'a'; 64]) && !value_ok(b"a b") && !value_ok(b"a;"));
}
