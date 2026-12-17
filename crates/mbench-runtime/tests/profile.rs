// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 A4 (R2, SECV1-0-7/-8/-9; R2.4 PV-2): the embedded profile parses,
//! validates and round-trips; every role field removed is a parse error and
//! set to `[]` is a validation error; bad role paths are validation errors;
//! the two PV-2 fields refuse unknown keys, kinds and misplaced `when`.

use mbench_runtime::{larp, ProfileError, RuntimeProfile, LARP_PROFILE_JSON};
use serde_json::{json, Value};

/// Every R2.2 role field, as a JSON pointer to its `value`.
const ROLES: [&str; 11] = [
    "/proxy_slots",
    "/mods/package_dirs",
    "/mods/per_user_load_dirs",
    "/mods/mfg_dirs",
    "/lab/root_refused_segment",
    "/lab/pinned_files",
    "/lab/slot_exclusions",
    "/env/runtime_only_rc1",
    "/env/runtime_only_head_extra",
    "/env/places_head",
    "/env/runtime_only_prefixes",
];

fn base() -> Value {
    serde_json::from_str(LARP_PROFILE_JSON).unwrap()
}

fn parse(v: &Value) -> Result<RuntimeProfile, ProfileError> {
    RuntimeProfile::parse(&v.to_string())
}

fn is_parse(r: Result<RuntimeProfile, ProfileError>) -> bool {
    matches!(r, Err(ProfileError::Parse(_)))
}

fn is_invalid(r: Result<RuntimeProfile, ProfileError>) -> bool {
    matches!(r, Err(ProfileError::Invalid(_)))
}

/// Remove `key` from the object at `parent`.
fn remove(v: &mut Value, ptr: &str) {
    let (parent, key) = ptr.rsplit_once('/').unwrap();
    let obj = if parent.is_empty() { v.as_object_mut() } else { v.pointer_mut(parent).unwrap().as_object_mut() };
    assert!(obj.unwrap().remove(key).is_some(), "{ptr}");
}

#[test]
fn embedded_profile_parses_validates_and_round_trips() {
    let p = RuntimeProfile::parse(LARP_PROFILE_JSON).unwrap();
    assert_eq!(&p, larp());
    let again = RuntimeProfile::parse(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(p, again);
    assert_eq!(larp().id.as_str(), "larp");
}

#[test]
fn unknown_field_and_missing_source_are_refused() {
    let mut v = base();
    v["extra"] = json!({"value": 1, "source": "x"});
    assert!(is_parse(parse(&v)));
    let mut v = base();
    v["env"]["prefix"]["note"] = json!("x");
    assert!(is_parse(parse(&v)));
    let mut v = base();
    v["proxy_slots"].as_object_mut().unwrap().remove("source");
    assert!(is_parse(parse(&v)));
    let mut v = base();
    v["proxy_slots"]["source"] = json!("  ");
    assert!(is_invalid(parse(&v)));
}

#[test]
fn every_role_removed_is_a_parse_error_and_empty_is_a_validation_error() {
    for r in ROLES {
        let mut v = base();
        remove(&mut v, r);
        assert!(is_parse(parse(&v)), "{r} removed");
        let mut v = base();
        *v.pointer_mut(&format!("{r}/value")).unwrap() = json!([]);
        assert!(is_invalid(parse(&v)), "{r} empty");
    }
}

#[test]
fn role_paths_refuse_globs_drives_ads_dots_roots_and_empty_components() {
    let bad = ["mods*", "mod?", "C:\\x", "mods:ads", "..\\mods", "mods\\..", ".\\mods", "mods\\.", "\\mods", "\\\\server\\share", "\\\\?\\C:\\mods", "bin\\\\mods", "mods\\", "", "bin/mods", "mods."];
    for p in bad {
        for (ptr, entry) in [
            ("/mods/package_dirs/value/0", json!({"label": "root_mods", "path": p})),
            ("/mods/per_user_load_dirs/value/0", json!({"label": "localappdata_larp_mods", "path": p})),
            ("/mods/mfg_dirs/value/0", json!({"label": "root_bin_mfg", "base": "package", "path": p})),
        ] {
            let mut v = base();
            *v.pointer_mut(ptr).unwrap() = entry;
            assert!(is_invalid(parse(&v)), "{ptr} {p:?}");
        }
        // Single-name roles refuse the same, and any separator.
        for ptr in ["/proxy_slots/value/0", "/lab/pinned_files/value/0"] {
            let mut v = base();
            *v.pointer_mut(ptr).unwrap() = json!(p);
            assert!(is_invalid(parse(&v)), "{ptr} {p:?}");
        }
    }
    let mut v = base();
    v["proxy_slots"]["value"][0] = json!("bin\\dxgi.dll");
    assert!(is_invalid(parse(&v)));
    let mut v = base();
    v["proxy_slots"]["value"][0] = json!("DXGI.dll");
    assert!(is_invalid(parse(&v)), "upper case");
    let mut v = base();
    v["lab"]["slot_exclusions"]["value"][0]["dir"] = json!("da*ta");
    assert!(is_invalid(parse(&v)));
}

#[test]
fn launch_defaults_and_env_redirects_are_strict() {
    // Field removed.
    for f in ["/env/launch_defaults", "/lab/env_redirects"] {
        let mut v = base();
        remove(&mut v, f);
        assert!(is_parse(parse(&v)), "{f}");
    }
    // Unknown key in an entry.
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["extra"] = json!(1);
    assert!(is_parse(parse(&v)));
    let mut v = base();
    v["lab"]["env_redirects"]["value"][0]["extra"] = json!(1);
    assert!(is_parse(parse(&v)));
    // Unknown kind / when.
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["kind"] = json!("command");
    assert!(is_parse(parse(&v)));
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["when"] = json!("sometimes");
    assert!(is_parse(parse(&v)));
    // option_not_default on a non-option entry.
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["when"] = json!("option_not_default");
    assert!(is_invalid(parse(&v)));
    // An option outside the closed set; a bad pkg_path; a name without the prefix; a duplicate name.
    let mut v = base();
    v["env"]["launch_defaults"]["value"][2]["value"] = json!("stream_budget");
    assert!(is_invalid(parse(&v)));
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["value"] = json!("..\\cache");
    assert!(is_invalid(parse(&v)));
    let mut v = base();
    v["env"]["launch_defaults"]["value"][0]["name"] = json!("OTHER_CACHE_DIR");
    assert!(is_invalid(parse(&v)));
    let mut v = base();
    v["env"]["launch_defaults"]["value"][1]["name"] = json!("LARP_CACHE_DIR");
    assert!(is_invalid(parse(&v)));
    // Redirect values: <R>\ prefix, no .., only <R> and <IDENTITY>, declared names only.
    for (i, bad) in ["C:\\lab\\data", "<R>\\..\\data", "<R>\\caches\\<SLOT>", "<R>\\a>b", "<R>\\"].into_iter().enumerate() {
        let mut v = base();
        v["lab"]["env_redirects"]["value"][i % 4]["value"] = json!(bad);
        assert!(is_invalid(parse(&v)), "{bad}");
    }
    let mut v = base();
    v["lab"]["env_redirects"]["value"][0]["name"] = json!("LARP_TRAINER");
    assert!(is_invalid(parse(&v)), "undeclared redirect name");
    // The declared names hold the pipeline cache var (R2.4 PV-2).
    assert!(larp().cache_dir_vars.iter().any(|n| n.as_str() == "LARP_PIPELINE_CACHE_DIR"));
}

#[test]
fn mfg_dirs_are_six_exact_names() {
    let m = &larp().mods.mfg_dirs;
    assert_eq!(m.len(), 6);
    assert!(m.iter().all(|d| !d.path.contains('*') && !d.path.contains('?')));
}
