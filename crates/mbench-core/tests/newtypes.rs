// SPDX-License-Identifier: GPL-3.0-or-later
//! S0-10 (SEC-F3): every deserializable newtype rejects hostile strings.

use mbench_core::*;

fn rejects<T: serde::de::DeserializeOwned>(name: &str) {
    let long = "a".repeat(200);
    for bad in ["<x>", "C:\\Users\\a", "\u{202e}abc", long.as_str()] {
        let j = serde_json::to_string(bad).unwrap();
        assert!(serde_json::from_str::<T>(&j).is_err(), "{name} accepted {bad:?}");
    }
    assert!(serde_json::from_str::<T>("42").is_err(), "{name} accepted a number");
}

#[test]
fn every_newtype_rejects_hostile_strings() {
    rejects::<SafeVersion>("SafeVersion");
    rejects::<SafeToken>("SafeToken");
    rejects::<SafeHex>("SafeHex");
    rejects::<SafeModel>("SafeModel");
    rejects::<SafeImportModel>("SafeImportModel");
    rejects::<SafeKey>("SafeKey");
    rejects::<SafeBranch>("SafeBranch");
    rejects::<SafeTarget>("SafeTarget");
    rejects::<SafeDate>("SafeDate");
    rejects::<SafeSchema>("SafeSchema");
}

#[test]
fn newtypes_accept_their_own_kind() {
    assert!(serde_json::from_str::<SafeVersion>("\"0.9.5-final\"").is_ok());
    assert!(serde_json::from_str::<SafeTarget>("\"larp_gpu::pipeline::make\"").is_ok());
    assert!(serde_json::from_str::<SafeDate>("\"2026-12-09\"").is_ok());
    assert!(serde_json::from_str::<SafeSchema>("\"mbench-windows/1\"").is_ok());
    assert!(serde_json::from_str::<SafeImportModel>("\"AMD Radeon RX 9070 XT\"").is_ok());
    assert!(serde_json::from_str::<SafeImportModel>("\"a@b\"").is_err());
    assert!(serde_json::from_str::<SafeTarget>(&serde_json::to_string(&"a::".repeat(30).trim_end_matches("::")).unwrap()).is_err(), "over 64 characters");
}

#[test]
fn map_keys_are_validated() {
    let ok: UnparsedCounts = serde_json::from_str(&serde_json::to_string(&UnparsedCounts::default()).unwrap()).unwrap();
    assert_eq!(ok, UnparsedCounts::default());
    let mut v = serde_json::to_value(UnparsedCounts::default()).unwrap();
    v["by_target"] = serde_json::json!({"C:\\Users\\a": 1});
    assert!(serde_json::from_value::<UnparsedCounts>(v).is_err());
}

/// S3 carry-over 3: `\d` in the Rust regex crate matches every Unicode digit;
/// SafeDate must accept ASCII digits only. U+0660..U+0669 are Arabic-Indic digits.
#[test]
fn safe_date_rejects_non_ascii_digits() {
    for bad in ["\u{0662}026-12-09", "2026-12-0\u{0669}", "\u{0660}\u{0661}\u{0662}\u{0663}-\u{0664}\u{0665}-\u{0666}\u{0667}"] {
        assert!(SafeDate::new(bad).is_none(), "SafeDate accepted {bad:?}");
        assert!(serde_json::from_str::<SafeDate>(&serde_json::to_string(bad).unwrap()).is_err());
    }
    assert!(SafeDate::new("2026-12-09").is_some());
}
