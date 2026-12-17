// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 A5 (R2, SECV1-0-4): `mbench-run/1` keeps a T0-only wire tier. A
//! RunDoc whose tier is `T1`, `T1Partial` or `t1` fails the typed parse with
//! `IMPORT_JSON` (exit 3) and nothing is written; the internal `Tier` has the
//! new variants. (The CLI-level byte identity of the T0 import is the A2
//! acceptance script.)
//!
//! V1-7a (PV17a-2): kept as the v1-T0-only-wire-tier test, fed a committed
//! v1 T0 document (which now imports as "legacy v1 import"); a v2 copy
//! asserts the same refusal for the V1-7a v2 wire tier (T0 only).

mod common;
use common::*;
use mbench_report::cli::{import, report, Ctx, Fail};
use mbench_report::evaluate::EvalOpts;
use mbench_report::run::{RunDoc, RunDoc2, RunTier, Tier};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

fn ctx<'a>(roots: &'a [PathBuf], needles: &'a mbench_core::Needles, fs: &'a mut CountingFs) -> Ctx<'a> {
    Ctx { roots, needles, fs, opts: EvalOpts::default(), view_hook: None }
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

fn t1_refused(t: &Path, run: &serde_json::Value, tag: &str, parses: fn(serde_json::Value) -> bool) {
    let n = needles();
    for tier in ["T1", "T1Partial", "t1", "T1-partial"] {
        let mut v = run.clone();
        v["tier"] = serde_json::json!(tier);
        let f = tk::put(t, &format!("run-{tag}-{tier}.json"), serde_json::to_vec(&v).unwrap());
        let o = tk::mkdir(t, &format!("imp-{tag}-{tier}"));
        let mut fs = CountingFs::default();
        let err = import(&f, &o, &mut ctx(&[], &n, &mut fs)).unwrap_err();
        assert!(matches!(&err, Fail::Import(c) if c == "IMPORT_JSON"), "{tag} {tier}: {}", err.message());
        assert_eq!(err.exit_code(), 3, "{tag} {tier}");
        assert_eq!(entries(&o), 0, "{tag} {tier}: something was written");
        assert!(!parses(v), "{tag} {tier}");
    }
}

#[test]
fn a5_t1_run_docs_fail_with_import_json_and_write_nothing() {
    let t = tk::temp();
    let run: serde_json::Value = serde_json::from_slice(&golden("v1-run-single4.json")).unwrap();
    assert_eq!(run["schema"], "lbench-run/1", "an old (pre-rename) run document, still read");
    assert_eq!(run["tier"], "T0");
    let n = needles();

    // The T0 document still imports, labelled as a legacy import.
    let f = tk::put(t.path(), "run-t0.json", serde_json::to_vec(&run).unwrap());
    let ok = tk::mkdir(t.path(), "imp-t0");
    let mut fs = CountingFs::default();
    assert_eq!(import(&f, &ok, &mut ctx(&[], &n, &mut fs)).unwrap().written, ["report.html"]);
    assert!(std::fs::read_to_string(ok.join("report.html")).unwrap().contains(mbench_report::view::LEGACY_V1_LABEL));

    t1_refused(t.path(), &run, "v1", |v| serde_json::from_value::<RunDoc>(v).is_ok());
}

/// v2 copy: the V1-7a v2 wire tier is T0 only too.
#[test]
fn a5_t1_run_docs_fail_v2() {
    let t = tk::temp();
    let out = tk::mkdir(t.path(), "out");
    let ls: Vec<_> = (0..4).map(|i| launch_json(&format!("l{i}"), "A", 1, &doc(50.0 + i as f64), "off")).collect();
    let inp = write_input(t.path(), "in.json", serde_json::Value::Array(ls), serde_json::json!({}));
    let n = needles();
    let mut fs = CountingFs::default();
    report(&inp, &out, None, &mut ctx(&[], &n, &mut fs)).unwrap();
    let run: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    assert_eq!((run["schema"].as_str(), run["tier"].as_str()), (Some("mbench-run/2"), Some("T0")));
    let ok = tk::mkdir(t.path(), "imp-t0");
    let mut fs = CountingFs::default();
    assert_eq!(import(&out.join("run.json"), &ok, &mut ctx(&[], &n, &mut fs)).unwrap().written, ["report.html"]);
    t1_refused(t.path(), &run, "v2", |v| serde_json::from_value::<RunDoc2>(v).is_ok());
}

#[test]
fn internal_tier_has_t1_and_the_wire_tier_converts() {
    assert_eq!(Tier::from(RunTier::T0), Tier::T0);
    assert_ne!(Tier::T1, Tier::T1Partial);
    assert_eq!(serde_json::to_value(RunTier::T0).unwrap(), "T0");
}
