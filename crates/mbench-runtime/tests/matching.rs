// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 A6: `match_runtime` unit cases (runtime identity rule, C1 #6).

use mbench_runtime::{larp, match_runtime, Match, RuntimeFacts, RuntimeProfile, LARP_PROFILE_JSON, PARSE_UNKNOWN, RUNTIME_UNKNOWN, RUNTIME_UNPINNED};

const KNOWN: &str = "1111111111111111111111111111111111111111111111111111111111111111";

/// The larp profile with one known exe hash (the embedded one has none in
/// V1-0: launch pins are V1-P's).
fn with_known_hash() -> &'static RuntimeProfile {
    let mut v: serde_json::Value = serde_json::from_str(LARP_PROFILE_JSON).unwrap();
    v["exe_sha256_known"]["value"] = serde_json::json!([KNOWN]);
    Box::leak(Box::new(RuntimeProfile::parse(&v.to_string()).unwrap()))
}

#[test]
fn known_exe_and_layout_match_larp() {
    let p = with_known_hash();
    let m = match_runtime(&[p], &RuntimeFacts { exe_name: "larp.exe", exe_sha256: Some(KNOWN), meter_grammar: Some("larp-canonical") });
    assert_eq!(m, Match::Runtime { profile_id: "larp", pinned: true });
    assert_eq!(m.label(), None);
    // Case of the exe name and hash does not matter; the fork layout matches too.
    let m = match_runtime(&[p], &RuntimeFacts { exe_name: "LARP.EXE", exe_sha256: Some(&KNOWN.to_uppercase()), meter_grammar: Some("fork-victory") });
    assert_eq!(m, Match::Runtime { profile_id: "larp", pinned: true });
}

#[test]
fn unknown_hash_with_passing_probes_is_unpinned() {
    let m = match_runtime(&[larp()], &RuntimeFacts { exe_name: "larp.exe", exe_sha256: Some(&"2".repeat(64)), meter_grammar: Some("larp-canonical") });
    assert_eq!(m, Match::Runtime { profile_id: "larp", pinned: false });
    assert_eq!(m.label(), Some(RUNTIME_UNPINNED));
    let m = match_runtime(&[larp()], &RuntimeFacts { exe_name: "larp.exe", exe_sha256: None, meter_grammar: Some("larp-canonical") });
    assert_eq!(m.label(), Some(RUNTIME_UNPINNED));
}

#[test]
fn unknown_layout_is_no_match() {
    for g in [None, Some("darner-fps"), Some("")] {
        let m = match_runtime(&[with_known_hash()], &RuntimeFacts { exe_name: "larp.exe", exe_sha256: Some(KNOWN), meter_grammar: g });
        assert_eq!(m, Match::NoMatch { code: PARSE_UNKNOWN }, "{g:?}");
    }
    let m = match_runtime(&[larp()], &RuntimeFacts { exe_name: "other.exe", exe_sha256: None, meter_grammar: Some("larp-canonical") });
    assert_eq!(m, Match::NoMatch { code: RUNTIME_UNKNOWN });
    assert_eq!(match_runtime(&[], &RuntimeFacts { exe_name: "larp.exe", exe_sha256: None, meter_grammar: Some("larp-canonical") }), Match::NoMatch { code: PARSE_UNKNOWN });
}
