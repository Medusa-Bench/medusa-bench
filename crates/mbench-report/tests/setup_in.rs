// SPDX-License-Identifier: GPL-3.0-or-later
//! S3-15 (b)-(d) and the R3-6 read contract on a detect-shaped document.
//! (a) and (e) run the real binary: `crates/mbench/tests/report.rs`.

mod common;
use common::*;
use mbench_report::setup_in::{GameExe, SetupErr, SetupIn, FIELD_PATHS, MAX_FLAGS};
use serde_json::Value;

fn parse(v: &Value) -> Result<SetupIn, SetupErr> {
    SetupIn::parse(&serde_json::to_vec(v).unwrap())
}

fn set(v: &mut Value, path: &str, x: Value) {
    let mut cur = v;
    let parts: Vec<&str> = path.split('.').collect();
    for p in &parts[..parts.len() - 1] {
        cur = if let Ok(i) = p.parse::<usize>() { &mut cur[i] } else { &mut cur[*p] };
    }
    let last = parts[parts.len() - 1];
    if let Ok(i) = last.parse::<usize>() {
        cur[i] = x;
    } else {
        cur[last] = x;
    }
}

#[test]
fn reads_every_mapped_field() {
    let s = setup();
    assert_eq!(s.package.channel.as_ref().unwrap().as_str(), "AMD");
    assert!(s.package.commit.as_ref().unwrap().as_str().starts_with("cd23ba3"));
    assert_eq!(s.game.exe, Some(GameExe::Known1021));
    assert_eq!(s.game.exe_sha256_prefix.as_ref().unwrap().as_str(), "e95020b2");
    assert!(s.optiscaler.present && s.optiscaler.ini_present);
    assert_eq!(s.optiscaler.ini.len(), 4);
    assert_eq!(s.options_frame_rate.as_ref().unwrap().as_str(), "60");
    assert_eq!(s.log_frame_rate, Some(60));
    let g = s.gpu.as_ref().unwrap();
    assert_eq!((g.vendor_id, g.dedicated_vram_mb), (0x1002, 16304));
    assert!(s.cpu.as_ref().unwrap().as_str().contains('@'), "detect CPU names with @ are read as SafeModel");
    assert_eq!(s.ram_mb, Some(32684));
    assert_eq!(s.os_build.as_ref().unwrap().as_str(), "10.0.26200");
    for f in ["ENV_NOT_REPRODUCED", "SPOOFED_VENDOR", "AMD_WORKAROUNDS_OFF", "PACKAGE_PATH_MISMATCH"] {
        assert!(s.has_flag(f), "{f}");
    }
}

/// Every package field and many others are optional: null and missing both read as None.
#[test]
fn optional_fields_accept_null_and_missing() {
    let mut v = detect_json();
    for p in ["version", "channel", "branch", "commit", "larp_exe_sha256"] {
        v["shareable"]["package"][p] = Value::Null;
    }
    v["shareable"]["options"] = Value::Null;
    v["shareable"]["hardware"]["gpu"] = Value::Null;
    v["shareable"]["game"].as_object_mut().unwrap().remove("exe");
    let s = parse(&v).unwrap();
    assert!(s.package.version.is_none() && s.package.commit.is_none() && s.gpu.is_none() && s.options_frame_rate.is_none() && s.game.exe.is_none());
}

/// (b) every read string field rejects `<x>`, `C:\Users\a`, U+202E and 200 chars.
#[test]
fn s3_15_b_hostile_strings_rejected() {
    let long = "a".repeat(200);
    let fields = [
        "schema",
        "shareable.package.version",
        "shareable.package.channel",
        "shareable.package.branch",
        "shareable.package.commit",
        "shareable.package.larp_exe_sha256",
        "shareable.game.version",
        "shareable.game.exe",
        "shareable.game.exe_sha256_prefix",
        "shareable.optiscaler.version",
        "shareable.optiscaler.ini.0.section",
        "shareable.optiscaler.ini.0.key",
        "shareable.optiscaler.ini.0.value",
        "shareable.options.frame_rate",
        "shareable.hardware.gpu.name",
        "shareable.hardware.gpu.vendor_id",
        "shareable.hardware.gpu.umd_driver_version",
        "shareable.hardware.cpu",
        "shareable.hardware.os_build",
        "shareable.flags.0.code",
    ];
    for f in fields {
        for bad in ["<x>", "C:\\Users\\a", "a\u{202e}b", long.as_str()] {
            let mut v = detect_json();
            set(&mut v, f, Value::String(bad.into()));
            assert_eq!(parse(&v).err(), Some(SetupErr::Invalid), "{f} accepted {bad:?}");
        }
    }
    // vendor_id: only ^0x[0-9a-f]{4}$.
    for bad in ["0x10DE", "10de", "0x10de0", "0x1g00"] {
        let mut v = detect_json();
        set(&mut v, "shareable.hardware.gpu.vendor_id", Value::String(bad.into()));
        assert!(parse(&v).is_err(), "vendor_id {bad}");
    }
}

/// (c) output of `--include-private` (a `private` key at any level) is rejected.
#[test]
fn s3_15_c_private_rejected() {
    let mut v = detect_json();
    v["private"] = serde_json::json!({"package_dir": "C:\\Users\\a\\Larp"});
    assert_eq!(parse(&v).err(), Some(SetupErr::HasPrivate));
    let mut v = detect_json();
    v["shareable"]["hardware"]["private"] = serde_json::json!(1);
    assert_eq!(parse(&v).err(), Some(SetupErr::HasPrivate));
    assert_eq!(SetupErr::HasPrivate.code(), "SETUP_HAS_PRIVATE");
}

/// (d) an extra unknown numeric field is ignored.
#[test]
fn s3_15_d_unknown_fields_ignored() {
    let mut v = detect_json();
    v["shareable"]["future_metric"] = serde_json::json!(42);
    v["shareable"]["hardware"]["gpu"]["future_clock_mhz"] = serde_json::json!(2400);
    v["extra_root"] = serde_json::json!(7);
    assert_eq!(parse(&v).unwrap(), setup());
}

#[test]
fn schema_and_caps() {
    let mut v = detect_json();
    v["schema"] = Value::String("mbench-detect/2".into());
    assert_eq!(parse(&v).err(), Some(SetupErr::Schema));
    let mut v = detect_json();
    v["shareable"]["flags"] = Value::Array(vec![serde_json::json!({"code": "ENV_NOT_REPRODUCED", "line": 1}); MAX_FLAGS + 1]);
    assert_eq!(parse(&v).err(), Some(SetupErr::TooMany));
    let mut v = detect_json();
    v["shareable"]["flags"] = Value::Array(vec![serde_json::json!({"code": "ENV_NOT_REPRODUCED", "line": 1}); MAX_FLAGS]);
    assert!(parse(&v).is_ok(), "1024 flags (one per user.ps1 line) are fine");
}

/// Every SetupIn field has a row in FIELD_PATHS and the row's path exists in
/// this detect-shaped document (the real binary's output is checked in S3-15(e)).
#[test]
fn field_table_matches_setup_in() {
    let mut fields = leaf_fields(&serde_json::to_value(setup()).unwrap(), "");
    fields.sort();
    let mut rows: Vec<&str> = FIELD_PATHS.iter().map(|r| r.0).collect();
    rows.sort();
    assert_eq!(fields, rows, "SetupIn fields and the R3-6 table differ");
    let doc = detect_json();
    for (_, path) in FIELD_PATHS {
        assert!(path_exists(&doc, path), "{path} missing");
    }
}

/// Dotted names of every leaf of a serialized SetupIn (arrays are leaves).
pub fn leaf_fields(v: &Value, prefix: &str) -> Vec<String> {
    match v {
        Value::Object(m) => m
            .iter()
            .flat_map(|(k, x)| {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                if x.is_object() {
                    leaf_fields(x, &p)
                } else {
                    vec![p]
                }
            })
            .collect(),
        _ => vec![prefix.to_string()],
    }
}

fn path_exists(v: &Value, path: &str) -> bool {
    let mut cur = v;
    for p in path.split('.') {
        match cur.get(p) {
            Some(x) => cur = x,
            None => return false,
        }
    }
    true
}
