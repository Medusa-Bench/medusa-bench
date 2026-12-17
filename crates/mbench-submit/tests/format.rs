// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-7a format acceptance: A1 (v0 goldens through the v1 reader), A2 (a
//! 1,080-window run: LB2 ≤ 4 KiB, summary only; evidence holds the series),
//! A5/A6 (comparability key), A7 (SECV17-12 limits), the T0 round trip with
//! exactly the listed `absent` fields, and the SECV17-5/-13 parse refusals
//! on run.json.

mod common;
use common::*;
use mbench_core::run2::{AbsentOnly, EvidenceDoc, EvidenceLaunch, EvidenceWindow, LaunchMode, Opt, Origin, ProfileState, Vendor};
use mbench_core::{SafeProfileId, SafeToken};
use mbench_report::cli::{import, parse_run, Ctx, ImportedRun};
use mbench_report::evaluate::EvalOpts;
use mbench_report::evidence::{self, EvidenceErr, EVIDENCE_CAP};
use mbench_report::key::{group, key_of_run, key_of_share, key_with_tier, mergeable};
use mbench_report::run::{RunDoc2, Tier};
use mbench_report::runinput::{RealFs, MAX_WINDOWS_PER_LAUNCH, MAX_WINDOWS_TOTAL};
use mbench_report::share::{decode, from_run2, Decoded, ShareKey, MAX_CODE};
use mbench_testkit as tk;

const GOLDENS: [&str; 4] = ["single4", "ab8-setup", "dup", "range"];

/// The A1 "report numbers" (same extraction as mbench-report's tests).
fn report_numbers(html: &str) -> String {
    let html = html.replace(mbench_report::view::LEGACY_V1_LABEL, "");
    let s = html.find("<body>").unwrap();
    let e = html.find("<h2>Share code</h2>").unwrap();
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in html[s..e].chars() {
        if c.is_ascii_digit() || c == '.' || c == '-' {
            cur.push(c);
        } else {
            if cur.chars().any(|c| c.is_ascii_digit()) {
                out.push(cur.clone());
            }
            cur.clear();
        }
    }
    out.join("\n") + "\n"
}

/// A1 + SECV17-1: every v0 golden loads through the v1 reader (labelled
/// legacy, nothing filled in) and re-renders the same report numbers; the
/// only added output is the "legacy v1 import" label.
#[test]
fn a1_v0_goldens_load_and_render_the_same_numbers() {
    let t = tk::temp();
    let n = needles();
    for g in GOLDENS {
        let bytes = report_golden(&format!("v1-run-{g}.json"));
        let Ok(ImportedRun::Legacy(v1, v2)) = parse_run(&bytes) else { panic!("{g}: not read as legacy") };
        assert_eq!(v2.origin, Origin::LegacyV1);
        assert_eq!(v2.runtime.profile_state, ProfileState::LegacyUnverified);
        assert!(!v2.runtime.profile_id.is_present() && !v2.runtime.profile_version.is_present());
        assert!(!v2.launcher.is_present() && !v2.hook.is_present() && !v2.evidence_ref.is_present());
        assert_eq!((v2.gpu.fg, v2.gpu.latency_path, v2.overhead, v2.pack), (AbsentOnly::Absent, AbsentOnly::Absent, AbsentOnly::Absent, AbsentOnly::Absent));
        assert_eq!(v2.internal_tier(), Tier::T0);
        assert_eq!(v2.body().scenes, v1.scenes, "{g}: numbers carried unchanged");
        // The exe hash is kept only as a full SHA-256.
        let v1_exe = v1.setup_effective.as_ref().and_then(|s| s.package.exe_sha256.as_ref()).map(|h| h.as_str().to_string());
        assert_eq!(v2.runtime.exe_sha256.as_option().map(|h| h.as_str().to_string()), v1_exe.filter(|h| h.len() == 64), "{g}");
        let f = tk::put(t.path(), &format!("{g}.json"), &bytes);
        let o = tk::mkdir(t.path(), &format!("imp-{g}"));
        import(&f, &o, &mut Ctx { roots: &[], needles: &n, fs: &mut RealFs, opts: EvalOpts::default(), view_hook: None }).unwrap();
        let html = std::fs::read_to_string(o.join("report.html")).unwrap();
        assert_eq!(html.matches(mbench_report::view::LEGACY_V1_LABEL).count(), 1, "{g}");
        let want = String::from_utf8(report_golden(&format!("v1-run-{g}.import-numbers.txt"))).unwrap();
        assert_eq!(report_numbers(&html), want, "{g}: the re-rendered report numbers differ from the v0 golden");
    }
    // A v1 exe hash that is not a full SHA-256 is dropped (never padded or guessed).
    let mut v: serde_json::Value = serde_json::from_slice(&report_golden("v1-run-ab8-setup.json")).unwrap();
    v["setup_effective"]["package"]["larp_exe_sha256"] = serde_json::json!("aaaaaaaa");
    let Ok(ImportedRun::Legacy(_, v2)) = parse_run(&serde_json::to_vec(&v).unwrap()) else { panic!() };
    assert!(!v2.runtime.exe_sha256.is_present());
}

/// A2: a synthetic 90-minute run (1,080 windows) through the V1-7a writer
/// gives an LB2 code ≤ 4 KiB that is summary only; evidence.json holds the
/// whole series.
#[test]
fn a2_soak_run_share_code_is_small_and_evidence_holds_the_series() {
    let t = tk::temp();
    let d = doc_k(1080, 48.0);
    let run = make_run_with(t.path(), "soak", true, serde_json::json!([launch_json("soak", "A", 1, &d, "off")]));
    let code = std::fs::read_to_string(run.join("share.txt")).unwrap();
    assert!(code.starts_with("LB2.") && code.len() <= MAX_CODE, "{}", code.len());
    let Ok(Decoded::V2(s, _)) = decode(&code) else { panic!("LB2") };
    let j = serde_json::to_string(&s).unwrap();
    assert!(!j.contains("windows") && !j.contains("t_end_ms") && j.len() < 2048, "summary only: {}", j.len());
    let e: EvidenceDoc = serde_json::from_slice(&std::fs::read(run.join("evidence.json")).unwrap()).unwrap();
    assert_eq!(e.launches.len(), 1);
    assert_eq!(e.launches[0].windows.len(), 1080);
    assert_eq!(e.launches[0].windows[1079].t_end_ms, 1080 * 5000);
}

/// The T0 run written by the existing `report` verb round-trips as v2 with
/// exactly the V1-7a `absent` fields.
#[test]
fn t0_report_run_round_trips_with_the_listed_absent_fields() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    let text = std::fs::read_to_string(run.join("run.json")).unwrap();
    let d: RunDoc2 = serde_json::from_str(&text).unwrap();
    d.validate().unwrap();
    assert_eq!(serde_json::to_string_pretty(&d).unwrap(), text);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let absent = serde_json::json!("absent");
    for p in [
        "/launcher/present/env_variant_hash",
        "/pack",
        "/overhead",
        "/gpu/fg",
        "/gpu/latency_path",
        "/gpu/seen_vendor",
        "/evidence_ref/present/nonce_chain_digest",
        "/scenes/0/pack_class",
        "/scenes/0/report_class",
        "/files_verified_unchanged",
    ] {
        assert_eq!(v.pointer(p), Some(&absent), "{p}");
    }
    assert_eq!(v["hook"], serde_json::json!({"present": {"backend": "none"}}));
    assert_eq!(v["launcher"]["present"]["mode"], "lab");
    assert_eq!(v["tier"], "T0");
    assert_eq!(v["origin"], "local");
    assert_eq!(v["attestation"], "self-reported-unverified");
    assert_eq!(v["runtime"]["profile_state"], "unknown_hash");
    assert_eq!(v["runtime"]["exe_sha256"]["present"], "aa".repeat(32));
    assert_eq!(v["gpu"]["real_vendor"]["present"], "amd");
    assert_eq!(v["gpu"]["spoofed"]["present"], true);
    assert!(v["setup_effective"]["present"]["package"].get("larp_exe_sha256").is_none(), "the v1 wire key is gone");
    let e: serde_json::Value = serde_json::from_slice(&std::fs::read(run.join("evidence.json")).unwrap()).unwrap();
    assert_eq!((&e["director_counts"], &e["nonce_chain_digest"]), (&absent, &absent));
    assert_eq!(e["threat_model"], mbench_report::evidence::THREAT_MODEL_TEXT);
    // No setup: no exe hash, profile state no_exe_hash, GPU labels absent.
    let bare = make_run(t.path(), "bare", false);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(bare.join("run.json")).unwrap()).unwrap();
    assert_eq!((&v["runtime"]["exe_sha256"], &v["runtime"]["profile_state"]), (&absent, &serde_json::json!("no_exe_hash")));
    assert_eq!((&v["gpu"]["real_vendor"], &v["gpu"]["spoofed"], &v["machine"]), (&absent, &absent, &absent));
}

fn base_run() -> RunDoc2 {
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    serde_json::from_slice(&std::fs::read(run.join("run.json")).unwrap()).unwrap()
}

/// A5: the key differs when any V1-7a key field differs; A6 (V1-7a part):
/// T0, T1 and T1-partial stay apart at key level and a legacy v1 document
/// never merges with a local v2 run.
#[test]
fn a5_a6_comparability_key() {
    let base = base_run();
    let k0 = key_of_run(&base);
    assert!(mergeable(&k0, &key_of_run(&base.clone())));
    let variants: Vec<(&str, RunDoc2)> = vec![
        ("profile id", {
            let mut d = base.clone();
            d.runtime.profile_id = Opt::Present(SafeProfileId::new("other").unwrap());
            d
        }),
        ("profile version", {
            let mut d = base.clone();
            d.runtime.profile_version = Opt::Present(2);
            d
        }),
        ("profile id absent", {
            let mut d = base.clone();
            d.runtime.profile_id = Opt::Absent;
            d
        }),
        ("launch mode absent", {
            let mut d = base.clone();
            d.launcher = Opt::Absent;
            d
        }),
        ("hook absent", {
            let mut d = base.clone();
            d.hook = Opt::Absent;
            d
        }),
        ("origin", {
            let mut d = base.clone();
            d.origin = Origin::LegacyV1;
            d
        }),
        ("evidence absent", {
            let mut d = base.clone();
            d.evidence_ref = Opt::Absent;
            d
        }),
        ("real vendor", {
            let mut d = base.clone();
            d.gpu.real_vendor = Opt::Present(Vendor::Nvidia);
            d
        }),
        ("real vendor absent", {
            let mut d = base.clone();
            d.gpu.real_vendor = Opt::Absent;
            d
        }),
        ("seen vendor", {
            let mut d = base.clone();
            d.gpu.seen_vendor = Opt::Present(Vendor::Amd);
            d
        }),
        ("spoofed", {
            let mut d = base.clone();
            d.gpu.spoofed = Opt::Present(false);
            d
        }),
    ];
    for (what, d) in &variants {
        assert!(!mergeable(&k0, &key_of_run(d)), "{what}: same key");
    }
    // Launch mode is part of the key through its value too.
    assert_eq!(base.launcher.as_option().unwrap().mode, LaunchMode::Lab);
    // Tier at key-function level.
    let sk = ShareKey::of(&base);
    let tiers = [key_with_tier(&sk, Tier::T0), key_with_tier(&sk, Tier::T1), key_with_tier(&sk, Tier::T1Partial)];
    assert!(!mergeable(&tiers[0], &tiers[1]) && !mergeable(&tiers[0], &tiers[2]) && !mergeable(&tiers[1], &tiers[2]));
    assert_eq!(group(tiers.iter().cloned().map(|k| (k, ()))).len(), 3);
    // The LB2 key gives the same key as the document.
    assert_eq!(key_of_share(&from_run2(&base, false).key), k0);
    // A6: a hand-made v1 file and a v2 T0 run with the same runtime are never merged.
    let Ok(ImportedRun::Legacy(_, legacy)) = parse_run(&report_golden("v1-run-ab8-setup.json")) else { panic!() };
    assert_eq!(legacy.runtime.exe_sha256, base.runtime.exe_sha256, "same runtime exe");
    let g = group([(key_of_run(&legacy), "legacy"), (key_of_run(&base), "local"), (key_of_run(&base), "local2")]);
    assert_eq!(g.len(), 2);
    assert!(g.values().all(|v| v.iter().all(|x| x.starts_with("local")) || v == &vec!["legacy"]));
}

/// SECV17-5 (on `runtime.exe_sha256` and `evidence_ref.file_sha256`),
/// SECV17-13 (attestation) and SECV17-6 (`absent` only) on run.json: each
/// is refused at parse.
#[test]
fn a5_run_json_parse_refusals() {
    let base = serde_json::to_value(base_run()).unwrap();
    let ok = serde_json::to_vec(&base).unwrap();
    assert!(matches!(parse_run(&ok), Ok(ImportedRun::V2(_))));
    let mut cases: Vec<(String, serde_json::Value)> = Vec::new();
    for bad in ["aaaa".to_string(), "a".repeat(63), "A".repeat(64)] {
        let mut v = base.clone();
        v["runtime"]["exe_sha256"]["present"] = serde_json::json!(bad);
        cases.push((format!("exe_sha256 {bad}"), v));
        let mut v = base.clone();
        v["evidence_ref"]["present"]["file_sha256"] = serde_json::json!(bad);
        cases.push((format!("file_sha256 {bad}"), v));
    }
    for (what, path, val) in [
        ("attestation verified", "/attestation", serde_json::json!("verified")),
        ("pack present", "/pack", serde_json::json!({"present": {"id": "x"}})),
        ("overhead present", "/overhead", serde_json::json!({"present": 1})),
        ("hook vicehook", "/hook", serde_json::json!({"present": {"backend": "vicehook"}})),
        ("tier T1", "/tier", serde_json::json!("T1")),
        ("null instead of absent", "/pack", serde_json::Value::Null),
        ("origin unknown", "/origin", serde_json::json!("remote")),
    ] {
        let mut v = base.clone();
        *v.pointer_mut(path).unwrap() = val;
        cases.push((what.to_string(), v));
    }
    for (what, v) in cases {
        let r = parse_run(&serde_json::to_vec(&v).unwrap());
        assert!(matches!(&r, Err(c) if c == "IMPORT_JSON"), "{what}: {:?}", r.as_ref().err());
    }
    // Diagnostics: the tool hash is a full SHA-256 too.
    let diag = mbench_submit::diag::diagnostics(&fixture_pins(&[]), mbench_core::Sha256Hex::new(&hex('7')).unwrap(), mbench_core::run2::HwDetail::CoarseGb).unwrap();
    let mut v = serde_json::to_value(&diag).unwrap();
    assert!(serde_json::from_value::<mbench_submit::diag::Diagnostics>(v.clone()).is_ok());
    for bad in ["7777".to_string(), "7".repeat(63), "F".repeat(64)] {
        v["tool_sha256"] = serde_json::json!(bad);
        assert!(serde_json::from_value::<mbench_submit::diag::Diagnostics>(v.clone()).is_err(), "{bad}");
    }
}

fn win(t: i64) -> EvidenceWindow {
    EvidenceWindow { t_end_ms: t, n_frames: Opt::Present(250), fps: 50.0, ms_per_frame: 20.0, in_world: true, in_break: false }
}

fn ev_doc(launches: Vec<EvidenceLaunch>) -> EvidenceDoc {
    EvidenceDoc {
        schema: mbench_core::SafeSchema::new(mbench_core::EVIDENCE_SCHEMA).unwrap(),
        attestation: mbench_core::run2::Attestation::SelfReportedUnverified,
        threat_model: mbench_core::run2::ThreatModel::PartialEditOnly,
        launches,
        director_counts: AbsentOnly::Absent,
        nonce_chain_digest: AbsentOnly::Absent,
    }
}

/// A7 (SECV17-12, V1-7a part): over-depth v2, evidence and v1 inputs are
/// refused before the typed parse; a series one past the cap is refused (and
/// that file fits under the evidence cap, so the count check is reached);
/// non-finite, negative and out-of-range numbers are refused; a run with and
/// one without evidence get different keys (in A5).
#[test]
fn a7_limits() {
    // Depth.
    let deep = br#"{"schema":"mbench-evidence/1","x":[[[[[[[[1]]]]]]]]}"#;
    assert_eq!(evidence::parse(deep).unwrap_err(), EvidenceErr::TooDeep);
    for g in ["mbench-run/1", "mbench-run/2"] {
        let doc = format!(r#"{{"schema":"{g}","x":[[[[[[[[1]]]]]]]]}}"#);
        assert_eq!(parse_run(doc.as_bytes()).err().as_deref(), Some("IMPORT_TOO_DEEP"), "{g}");
    }
    // Ranges.
    let good = ev_doc(vec![EvidenceLaunch { launch: SafeToken::new("l0").unwrap(), windows: vec![win(5000)] }]);
    assert!(evidence::check(&good).is_ok());
    let text = serde_json::to_string(&good).unwrap();
    for (what, from, to) in [
        ("fps 0", "\"fps\":50.0", "\"fps\":0.0"),
        ("fps negative", "\"fps\":50.0", "\"fps\":-1.0"),
        ("fps too high", "\"fps\":50.0", "\"fps\":10001.0"),
        ("fps inf", "\"fps\":50.0", "\"fps\":1e309"),
        ("fps NaN", "\"fps\":50.0", "\"fps\":NaN"),
        ("ms negative", "\"ms_per_frame\":20.0", "\"ms_per_frame\":-0.5"),
        ("t negative", "\"t_end_ms\":5000", "\"t_end_ms\":-1"),
        ("t too late", "\"t_end_ms\":5000", "\"t_end_ms\":172800001"),
        ("n_frames 0", "{\"present\":250}", "{\"present\":0}"),
        ("n_frames null", "{\"present\":250}", "null"),
        ("position readback", "\"in_break\":false", "\"in_break\":false,\"pos\":[1.0,2.0,3.0]"),
    ] {
        let bad = text.replacen(from, to, 1);
        assert_ne!(bad, text, "{what}");
        assert!(evidence::parse(bad.as_bytes()).is_err(), "{what}");
    }
    // Series cap: exactly MAX_WINDOWS_TOTAL passes the count, one more is refused.
    let full: Vec<EvidenceLaunch> = (0..MAX_WINDOWS_TOTAL / MAX_WINDOWS_PER_LAUNCH)
        .map(|i| EvidenceLaunch { launch: SafeToken::new(&format!("l{i}")).unwrap(), windows: (0..MAX_WINDOWS_PER_LAUNCH as i64).map(|k| win(k * 5)).collect() })
        .collect();
    assert!(evidence::check(&ev_doc(full.clone())).is_ok());
    let mut over = full;
    over.push(EvidenceLaunch { launch: SafeToken::new("extra").unwrap(), windows: vec![win(5)] });
    let over = ev_doc(over);
    assert_eq!(evidence::check(&over).unwrap_err(), EvidenceErr::TooManyWindows);
    let bytes = evidence::to_bytes(&over);
    assert!((bytes.len() as u64) < EVIDENCE_CAP, "a cap+1 evidence file must fit under the evidence cap ({} bytes)", bytes.len());
    assert_eq!(evidence::parse(&bytes).unwrap_err(), EvidenceErr::TooManyWindows);
    // One launch over the per-launch cap.
    let one = ev_doc(vec![EvidenceLaunch { launch: SafeToken::new("l").unwrap(), windows: (0..=MAX_WINDOWS_PER_LAUNCH as i64).map(win).collect() }]);
    assert_eq!(evidence::check(&one).unwrap_err(), EvidenceErr::TooManyWindows);
}
