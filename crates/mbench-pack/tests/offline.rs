// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A2/A3 fixtures for the offline-config check and the profile's
//! `online` field (SECV13-6). Fixtures live in temp dirs; the real test
//! copy is never read.

use mbench_pack::offline::{offline_config_check, OfflineInputs};
use mbench_pack::Code;
use mbench_runtime::{larp, ProfileError, RuntimeProfile, LARP_PROFILE_JSON};
use mbench_testkit as tk;
use serde_json::{json, Value};

fn profile_with(online: Value) -> Result<RuntimeProfile, ProfileError> {
    let mut v: Value = serde_json::from_str(LARP_PROFILE_JSON).unwrap();
    v["online"] = online;
    RuntimeProfile::parse(&v.to_string())
}

fn synthetic() -> RuntimeProfile {
    profile_with(json!({
        "value": {
            "env_names": ["LARP_TEST_ONLINE"],
            "settings_keys": [{ "file": "data\\x\\settings.ini", "section": "net", "key": "mode", "online_values": ["online", "lobby"] }]
        },
        "source": "synthetic test profile"
    }))
    .unwrap()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn check(p: &RuntimeProfile, root: &std::path::Path, env: &[&str], v11: &[&str]) -> Result<u8, Code> {
    let env = s(env);
    let v11 = s(v11);
    let base = s(&["LARP_DATA_DIR", "LARP_NO_MODS"]);
    offline_config_check(&OfflineInputs { env_names: &env, v11_allowlist: &v11, tool_base_env: &base, profile: p, package_root: root }).map(|o| o.offline_asserted).map_err(|e| e.code)
}

#[test]
fn embedded_online_field_is_empty_with_a_source() {
    let o = &larp().online;
    assert!(o.env_names.is_empty() && o.settings_keys.is_empty());
    assert!(o.source.contains("d61fde2"));
}

#[test]
fn online_field_with_empty_source_or_bad_names_is_refused() {
    assert!(matches!(profile_with(json!({ "value": { "env_names": [], "settings_keys": [] }, "source": "" })), Err(ProfileError::Invalid(_))));
    assert!(matches!(profile_with(json!({ "value": { "env_names": [], "settings_keys": [] } })), Err(ProfileError::Parse(_))));
    assert!(matches!(profile_with(json!({ "value": { "env_names": ["OTHER_X"], "settings_keys": [] }, "source": "s" })), Err(ProfileError::Invalid(_))));
    assert!(matches!(profile_with(json!({ "value": { "env_names": [], "settings_keys": [], "extra": 1 }, "source": "s" })), Err(ProfileError::Parse(_))));
    let bad_key = json!({ "value": { "env_names": [], "settings_keys": [{ "file": "a.ini", "section": "s", "key": "k=", "online_values": ["x"] }] }, "source": "s" });
    assert!(matches!(profile_with(bad_key), Err(ProfileError::Invalid(_))));
}

#[test]
fn env_side_is_an_allowlist_union() {
    let d = tk::temp();
    let p = profile_with(json!({ "value": { "env_names": [], "settings_keys": [] }, "source": "s" })).unwrap();
    let default = p.env.launch_defaults[0].name.as_str().to_string();
    // Empty online lists and an allowlisted env: passes, offline_asserted = 1.
    assert_eq!(check(&p, d.path(), &[&default, "LARP_DATA_DIR", "LBENCH_PLAN_NONCE", "LBENCH_PLAN_SHA256"], &[]), Ok(1));
    // A name outside the union (LARP_HOST_NAME is not online, but not allowlisted either).
    assert_eq!(check(&p, d.path(), &["LARP_HOST_NAME"], &[]), Err(Code::OfflineConfigRefused));
    // The V1-1 allowlist extends the union; empty means fail closed.
    assert_eq!(check(&p, d.path(), &["LARP_V11_X"], &["LARP_V11_X"]), Ok(1));
    assert_eq!(check(&p, d.path(), &["LARP_V11_X"], &[]), Err(Code::OfflineConfigRefused));
}

#[test]
fn online_names_and_settings_refuse() {
    let d = tk::temp();
    let p = synthetic();
    tk::put(d.path(), "data/x/settings.ini", "[net]\nmode = offline\n[other]\nmode = online\n");
    assert_eq!(check(&p, d.path(), &["LARP_DATA_DIR"], &[]), Ok(1));
    // A name on online.env_names that is also allowlisted.
    assert_eq!(check(&p, d.path(), &["LARP_TEST_ONLINE"], &["LARP_TEST_ONLINE"]), Err(Code::OfflineConfigRefused));
    // An online value.
    tk::put(d.path(), "data/x/settings.ini", "[net]\nmode = Lobby\n");
    assert_eq!(check(&p, d.path(), &[], &[]), Err(Code::OfflineConfigRefused));
    // The key duplicated.
    tk::put(d.path(), "data/x/settings.ini", "[net]\nmode = offline\nmode = offline\n");
    assert_eq!(check(&p, d.path(), &[], &[]), Err(Code::OfflineConfigRefused));
    // The key missing, and the file missing.
    tk::put(d.path(), "data/x/settings.ini", "[net]\nother = 1\n");
    assert_eq!(check(&p, d.path(), &[], &[]), Err(Code::OfflineConfigRefused));
    let e = tk::temp();
    assert_eq!(check(&p, e.path(), &[], &[]), Err(Code::OfflineConfigRefused));
}
