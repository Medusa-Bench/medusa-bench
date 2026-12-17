// SPDX-License-Identifier: GPL-3.0-or-later
//! A2 (body, R1 SECV1-3, SECV11-3/-5/-11, PV11-2): every refusal has a
//! named code and happens in the pure spec check, before any write.

use super::*;
use crate::spec;
use crate::table::{self, Canary, EnvEntry, IniEntry, Table};
use serde_json::json;

fn code(bytes: &[u8], t: &Table) -> &'static str {
    spec::check(bytes, t).err().map(|e| e.code).unwrap_or("OK")
}

fn opti(section: &str, key: &str, value: &str) -> &'static str {
    code(&spec_with_edit(json!({ "kind": "optiscaler_ini", "section": section, "key": key, "value": value })), &table::production())
}

fn sett(section: &str, key: &str, value: &str) -> &'static str {
    code(&spec_with_edit(json!({ "kind": "larp_settings_ini", "section": section, "key": key, "value": value })), &table::production())
}

fn env(name: &str, value: &str, t: &Table) -> &'static str {
    code(&spec_with_edit(json!({ "kind": "env", "name": name, "value": value })), t)
}

/// A test-only table: one env entry and one settings key whose override
/// is in the tool's base env (the production table has neither; PV11-2).
fn test_table() -> Table {
    let mut t = table::production();
    t.env.push(EnvEntry { suffix: "UPSCALER", domain: &["fsr", "off"], canary: "test", source: "test-only" });
    t.ini.push(IniEntry { file: table::SETTINGS, section: "picture", key: "test_cap_key", domain: &["a", "b"], override_suffix: Some("FRAME_RATE"), canary: Canary::LarpOptionsSet, source: "test-only" });
    t
}

#[test]
fn valid_spec_and_production_table() {
    assert_eq!(code(&spec(&[("v1", "xess"), ("v2", "fsr22")], 3, 100), &table::production()), "OK");
    let t = table::production();
    assert_eq!(t.ini.len(), 3);
    assert!(t.env.is_empty(), "PV11-2: the env allowlist is empty");
}

#[test]
fn a2_kind_key_value_domain() {
    assert_eq!(code(&spec_with_edit(json!({ "kind": "registry", "section": "a", "key": "b", "value": "c" })), &table::production()), "VARIANT_KIND_UNKNOWN");
    assert_eq!(opti("Upscalers", "Dx11Upscaler", "xess"), "KEY_NOT_ALLOWLISTED");
    assert_eq!(opti("Upscalers", "Dx12Upscaler", "dlss"), "VALUE_OUT_OF_DOMAIN");
    assert_eq!(opti("Upscalers", "Dx12Upscaler", "auto"), "VALUE_OUT_OF_DOMAIN");
    assert_eq!(opti("Upscalers", "Dx12Upscaler", ".."), "VALUE_OUT_OF_DOMAIN");
    for bad in ["xe;ss", "xess\r\n[Plugins]", "x=y", "[x]", "#x", " xess", "xess ", "x\u{e9}"] {
        assert_eq!(opti("Upscalers", "Dx12Upscaler", bad), "VALUE_BAD_CHARS", "{bad:?}");
    }
    assert_eq!(sett("picture", "upscaler", "fsr"), "OK");
    assert_eq!(sett("picture", "upscaler", "default"), "VALUE_OUT_OF_DOMAIN");
}

#[test]
fn a2_never_allowlisted_classes() {
    for (s, k) in [("Update", "CheckForUpdate"), ("Plugins", "LoadAsiPlugins"), ("Hooks", "x"), ("ProcessFilter", "x"), ("NvApi", "x"), ("Spoofing", "x"), ("Libraries", "x"), ("Log", "LogLevel"), ("Framerate", "FramerateLimit"), ("V-Sync", "x"), ("Paths", "OptiDllPath"), ("Upscalers", "XeSSPath"), ("FrameGen", "x"), ("Menu", "x")] {
        assert_eq!(opti(s, k, "auto"), "KEY_NEVER_ALLOWLISTED", "[{s}] {k}");
    }
    for k in ["frame_rate", "sync_interval", "keep_graphics_pipelines", "pipeline_cache_dir"] {
        assert_eq!(sett("picture", k, "60"), "KEY_NEVER_ALLOWLISTED", "{k}");
    }
    assert_eq!(sett("picture", "upscaler", "dittosr"), "VALUE_NEVER_ALLOWLISTED");
    assert_eq!(code(&spec_with_edit(json!({ "kind": "game_preset", "name": "high" })), &table::production()), "PRESET_UNSUPPORTED");
}

#[test]
fn a2_env_rules() {
    let p = table::production();
    assert_eq!(env("LARP_NO_MODS", "0", &p), "ENV_DENYLISTED");
    assert_eq!(env("LARP_MFG_UNLOCKER", "1", &p), "ENV_DENYLISTED");
    assert_eq!(env("LARP_X_PATH", "x", &p), "ENV_NAME_REFUSED");
    assert_eq!(env("LARP_X_DIR", "x", &p), "ENV_NAME_REFUSED");
    assert_eq!(env("LARP_INPUT_SCRIPT", "x", &p), "ENV_NAME_REFUSED");
    assert_eq!(env("LARP_FRAME_RATE", "120", &p), "ENV_BASE_OVERRIDE");
    assert_eq!(env("LARP_BVH_FENCES", "1", &p), "ENV_NOT_ALLOWLISTED");
    assert_eq!(env("PATH", "x", &p), "ENV_NAME_REFUSED");
    let t = test_table();
    assert_eq!(env("LARP_UPSCALER", "fsr", &t), "OK");
    assert_eq!(env("LARP_UPSCALER", ".x", &t), "ENV_VALUE_REFUSED");
    assert_eq!(env("LARP_UPSCALER", "dlss", &t), "VALUE_OUT_OF_DOMAIN");
}

#[test]
fn a2_setting_overridden_and_preset_conflict() {
    let t = test_table();
    // A settings key whose override is in the base env.
    assert_eq!(code(&spec_with_edit(json!({ "kind": "larp_settings_ini", "section": "picture", "key": "test_cap_key", "value": "a" })), &t), "SETTING_OVERRIDDEN");
    // A settings key whose override the spec's own env sets (another arm).
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["variants"][0]["edits"] = json!([{ "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" }]);
    v["variants"].as_array_mut().unwrap().push(json!({ "id": "w", "edits": [{ "kind": "env", "name": "LARP_UPSCALER", "value": "off" }] }));
    assert_eq!(code(&serde_json::to_vec(&v).unwrap(), &t), "SETTING_OVERRIDDEN");
    // Two values for one (file, section, key) inside a preset.
    let pc = spec_with_edit(json!({ "kind": "preset", "name": "p", "edits": [
        { "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "xess" },
        { "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "fsr22" } ] }));
    assert_eq!(code(&pc, &table::production()), "PRESET_CONFLICT");
    // An env name and a settings key that set the same knob in one arm.
    let pe = spec_with_edit(json!({ "kind": "preset", "name": "p", "edits": [
        { "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" },
        { "kind": "env", "name": "LARP_UPSCALER", "value": "fsr" } ] }));
    assert_eq!(code(&pe, &t), "PRESET_CONFLICT");
}

#[test]
fn a2_spec_level_rules() {
    let p = table::production();
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["scene"] = json!("t0-hold");
    assert_eq!(code(&serde_json::to_vec(&v).unwrap(), &p), "SPEC_INVALID", "SECV11-6: no scene field");
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["frame_cap"] = json!(120);
    assert_eq!(code(&serde_json::to_vec(&v).unwrap(), &p), "FRAME_CAP_UNSUPPORTED");
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["presentmon"] = json!(true);
    assert_eq!(code(&serde_json::to_vec(&v).unwrap(), &p), "SPEC_INVALID", "V1-1F.1: presentmon needs window_minutes >= 2 (this spec has 1)");
    v["window_minutes"] = json!(2);
    assert_eq!(code(&serde_json::to_vec(&v).unwrap(), &p), "OK", "V1-1F.1: presentmon with window_minutes 2 is accepted");
    assert_eq!(code(&vec![b' '; spec::MAX_BYTES + 1], &p), "SPEC_INVALID");
}

/// F-A4 (V1-1F.1): `presentmon: true` is accepted with `window_minutes` 2
/// and refused `SPEC_INVALID` with 1; the capture plan per window.
#[test]
fn f4_presentmon_spec_and_capture_plan() {
    let p = table::production();
    let with = |w: u32| {
        let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
        v["presentmon"] = json!(true);
        v["window_minutes"] = json!(w);
        serde_json::to_vec(&v).unwrap()
    };
    let c = spec::check(&with(2), &p).unwrap();
    assert!(c.spec.presentmon);
    let e = spec::check(&with(1), &p).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), ("SPEC_INVALID", "presentmon needs window_minutes >= 2"));
    assert_eq!(code(&with(120), &p), "OK");
    for (w, plan) in [(2, (30, 60)), (15, (30, 840)), (16, (30, 900)), (120, (30, 900))] {
        assert_eq!(crate::pmcap::capture_plan(w), plan, "W = {w}");
    }
    // The launch tool knows nothing about PresentMon: identity and arguments
    // do not depend on the switch.
    let a = spec::check(&with(2), &p).unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&with(2)).unwrap();
    v["presentmon"] = json!(false);
    let b = spec::check(&serde_json::to_vec(&v).unwrap(), &p).unwrap();
    for i in 0..a.arms.len() {
        assert_eq!(crate::plan::identity(&a.arms[i], 60), crate::plan::identity(&b.arms[i], 60));
    }
    let run = crate::RunId::parse(RUN).unwrap();
    for s in crate::plan::schedule(&a) {
        assert_eq!(crate::plan::tool_args(&a, &run, &s, 0), crate::plan::tool_args(&b, &run, &s, 0));
    }
}
