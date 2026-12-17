// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 acceptance 1 and 2 (run level), 6 (verdict ladder table, one case per
//! gate-table row plus combinations), and SEC-F8's numeric cases, each also
//! checked for `null` / `NaN` text in run.json and the HTML.

mod common;
use common::*;
use mbench_core::{Flag, Intervals, LogEventKind, MeterWindow, Vram};
use mbench_report::evaluate::{evaluate, EvalOpts, Evaluated};
use mbench_report::run::{Arm, FgConf, RunDoc};
use mbench_report::runinput::{check_windows_doc, InputErr};
use mbench_report::view::View;
use mbench_stats::{Claim, Code, Reason, Sev, Verdict};

fn codes(r: &[Reason]) -> Vec<(Code, Sev)> {
    r.iter().map(|x| (x.code, x.sev)).collect()
}

fn has(doc: &RunDoc, c: Code) -> bool {
    doc.reasons.iter().any(|r| r.code == c)
}

/// No `null`, `NaN` or `inf` text anywhere in run.json (as written:
/// `mbench-run/2`) or the HTML. (V1-7a, PV17a-2: the run.json `report`
/// writes parses as the v2 type; every assertion is kept on it.)
fn no_null_text(ev: &Evaluated) {
    let d2 = local2(&ev.doc);
    let j = serde_json::to_string_pretty(&d2).unwrap();
    let html = mbench_report::html::document(&View::from_run2(&d2, &ev.series, j.clone(), None, false).body(), &j);
    for t in [&j, &html] {
        for tok in t.split(|c: char| !c.is_ascii_alphanumeric()) {
            assert!(!["null", "nan", "inf", "infinity"].contains(&tok.to_ascii_lowercase().as_str()), "{tok} in output");
        }
    }
    ev.doc.validate().expect("the produced run validates as an import would");
    let back: mbench_report::run::RunDoc2 = serde_json::from_str(&j).expect("run.json parses as mbench-run/2");
    back.validate().expect("the produced v2 run validates as an import would");
    assert_eq!(back, d2);
}

fn single(fps: &[f64], fg: FgConf) -> Evaluated {
    let ls = fps.iter().enumerate().map(|(i, f)| launch(&format!("l{i}"), Arm::A, 1, doc(*f), fg, false)).collect();
    eval(&input(ls))
}

/// Acceptance 1 (G1) at run level: verdict PARTIAL with T0 and FG_UNMEASURED(P).
#[test]
fn g1_verdict_partial() {
    let ev = single(&[50.0, 51.0, 49.0, 50.0], FgConf::Off);
    let d = &ev.doc;
    assert_eq!(d.verdict, Verdict::Partial);
    let c = codes(&d.reasons);
    assert!(c.contains(&(Code::T0, Sev::P)) && c.contains(&(Code::FgUnmeasured, Sev::P)), "{c:?}");
    let r = &d.scenes[0].rfps[0];
    assert!((r.gm.get() - 49.994999).abs() / 49.994999 < 1e-6);
    let [lo, hi] = r.ci95.unwrap();
    assert!((lo.get() - 48.71243).abs() / 48.71243 < 1e-6 && (hi.get() - 51.31133).abs() / 51.31133 < 1e-6);
    no_null_text(&ev);
}

fn ab(rows: &[(f64, Arm, u32)], fg: FgConf) -> Evaluated {
    let ls = rows.iter().enumerate().map(|(i, (f, a, b))| launch(&format!("l{i}"), *a, *b, doc(*f), fg, false)).collect();
    eval(&input(ls))
}

fn g2_rows() -> Vec<(f64, Arm, u32)> {
    use Arm::*;
    vec![(50.0, A, 1), (51.5, B, 1), (52.0, B, 1), (50.5, A, 1), (49.5, A, 2), (51.0, B, 2), (51.5, B, 2), (50.0, A, 2)]
}

/// Acceptance 2 (G2) at run level: claim "B faster" (FG off: FG_UNMEASURED is P only).
#[test]
fn g2_claim_b_faster() {
    let ev = ab(&g2_rows(), FgConf::Off);
    let c = &ev.doc.comparisons[0];
    assert_eq!(c.claim, Claim::BFaster);
    assert!((c.effect_pct.unwrap().get() - 3.000148).abs() < 1e-5);
    assert!((c.mde_pct.unwrap().get() - 1.550402).abs() < 1e-5);
    assert_eq!(c.df, 5);
    assert_eq!(ev.doc.verdict, Verdict::Partial);
    no_null_text(&ev);
}

/// FG configured on and unmeasured → INCONCLUSIVE and NOT_COMPARED.
#[test]
fn fg_on_unmeasured_is_inconclusive_and_not_compared() {
    let ev = ab(&g2_rows(), FgConf::On);
    assert_eq!(ev.doc.verdict, Verdict::Inconclusive);
    assert!(codes(&ev.doc.reasons).contains(&(Code::FgUnmeasured, Sev::S)));
    assert_eq!(ev.doc.comparisons[0].claim, Claim::NotCompared);
    let ev = single(&[50.0, 51.0, 49.0, 50.0], FgConf::Unknown);
    assert_eq!(ev.doc.verdict, Verdict::Inconclusive, "unknown counts as on");
}

/// SINGLE_LAUNCH → PARTIAL with no CI.
#[test]
fn single_launch_partial_no_ci() {
    let ev = single(&[50.0], FgConf::Off);
    assert_eq!(ev.doc.verdict, Verdict::Partial);
    assert!(has(&ev.doc, Code::SingleLaunch) && has(&ev.doc, Code::LaunchesBelowMin));
    assert!(ev.doc.scenes[0].rfps[0].ci95.is_none());
    no_null_text(&ev);
}

fn clean(fps: f64, arm: Arm, block: u32, i: usize) -> mbench_report::runinput::Launch {
    launch(&format!("c{i}"), arm, block, doc(fps), FgConf::Off, true)
}

/// 4 clean launches per arm, no P gates (T0 off as a test override) → CERTIFIED.
#[test]
fn clean_ab_is_certified() {
    let rows = g2_rows();
    let ls = rows.iter().enumerate().map(|(i, (f, a, b))| clean(*f, *a, *b, i)).collect();
    let ev = evaluate(&input(ls), None, EvalOpts { t0: false });
    assert_eq!(ev.doc.verdict, Verdict::Certified, "{:?}", ev.doc.reasons);
    assert!(ev.doc.reasons.is_empty());
    assert_eq!(ev.doc.comparisons[0].claim, Claim::BFaster);
    // The same with T0 on (always in v0): PARTIAL.
    let ls = rows.iter().enumerate().map(|(i, (f, a, b))| clean(*f, *a, *b, i)).collect();
    assert_eq!(eval(&input(ls)).doc.verdict, Verdict::Partial);
}

/// Three clean launches per arm: LAUNCHES_BELOW_MIN (P).
#[test]
fn launches_below_min() {
    let ls = (0..6).map(|i| clean(50.0 + i as f64 * 0.3, if i % 2 == 0 { Arm::A } else { Arm::B }, 1 + (i / 2) as u32, i)).collect();
    let ev = evaluate(&input(ls), None, EvalOpts { t0: false });
    assert_eq!(codes(&ev.doc.reasons), vec![(Code::LaunchesBelowMin, Sev::P)]);
    assert_eq!(ev.doc.verdict, Verdict::Partial);
}

/// One measured launch per gate-table row: the expected code, severity and verdict.
#[test]
fn ladder_table_one_case_per_row() {
    type Case = (&'static str, Box<dyn Fn() -> Evaluated>, Code, Sev, Verdict);
    let one = |d: mbench_core::WindowsDoc| -> Evaluated { evaluate(&input(vec![launch("x", Arm::A, 1, d, FgConf::Off, true)]), None, EvalOpts { t0: false }) };
    let with_scene = |d: mbench_core::WindowsDoc, s: i64, e: i64| -> Evaluated {
        let mut i = input(vec![launch("x", Arm::A, 1, d, FgConf::Off, true)]);
        i.scenes = Some(vec![scene("s1", s, e)]);
        evaluate(&i, None, EvalOpts { t0: false })
    };
    let cases: Vec<Case> = vec![
        ("device removed", Box::new(move || one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::DeviceRemoved, 30_000)], vec![Flag::DeviceRemoved]))), Code::DeviceRemoved, Sev::H, Verdict::Invalid),
        ("frames 300", Box::new(move || with_scene(doc(50.0), 10_000, 11_000)), Code::Frames300, Sev::H, Verdict::Invalid),
        (
            "frame 10 s",
            Box::new(move || {
                let mut ws = windows(12, 50.0);
                ws[3].iv = Some(Intervals { shortest: 1.0, p50: 20.0, p95: 21.0, p99: 22.0, longest: 10_000.0, step_p50: 0.1, step_p95: 0.2, step_max: 9_000.0 });
                one(doc_with(ws, vec![], vec![]))
            }),
            Code::Frame10s,
            Sev::H,
            Verdict::Invalid,
        ),
        (
            "windows overlap",
            Box::new(move || {
                let mut ws = windows(12, 50.0);
                ws[5].t_end_ms = ws[4].t_end_ms + 100;
                one(doc_with(ws, vec![], vec![]))
            }),
            Code::WindowsOverlap,
            Sev::H,
            Verdict::Invalid,
        ),
        ("cold manifest", Box::new(move || one(doc_with(windows(12, 50.0), vec![], vec![Flag::ColdManifest]))), Code::ColdManifest, Sev::S, Verdict::Inconclusive),
        (
            "budget drop",
            Box::new(move || one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::BudgetDrop { from_mb: 15419, to_mb: 14110 }, 20_000)], vec![]))),
            Code::VramBudgetDropped,
            Sev::S,
            Verdict::Inconclusive,
        ),
        (
            "shader compile",
            Box::new(move || one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::PipelineWait { ms: 965, frame: 74079 }, 20_000)], vec![]))),
            Code::ShaderCompile,
            Sev::S,
            Verdict::Inconclusive,
        ),
        ("time coverage", Box::new(move || with_scene(doc(50.0), 0, 120_000)), Code::TimeCoverage, Sev::S, Verdict::Inconclusive),
        ("short window", Box::new(move || with_scene(doc(50.0), 5_000, 35_000)), Code::ShortWindow, Sev::S, Verdict::Inconclusive),
        (
            "no frame count",
            Box::new(move || {
                let mut ws = windows(12, 50.0);
                ws[6].n_frames = None;
                one(doc_with(ws, vec![], vec![]))
            }),
            Code::NoFrameCount,
            Sev::S,
            Verdict::Inconclusive,
        ),
        (
            "capped (info only)",
            Box::new(move || {
                let mut d = doc(60.0);
                d.events.push(ev(LogEventKind::FrameInterval { requested_ms: 16.667, selected_ms: 16.667 }, 0));
                one(d)
            }),
            Code::Capped,
            Sev::I,
            Verdict::Partial, // SINGLE_LAUNCH / LAUNCHES_BELOW_MIN; CAPPED itself does not move the ladder
        ),
    ];
    for (what, mk, code, sev, verdict) in cases {
        let e = mk();
        let c = codes(&e.doc.reasons);
        assert!(c.contains(&(code, sev)), "{what}: {c:?}");
        assert_eq!(e.doc.verdict, verdict, "{what}: {c:?}");
        no_null_text(&e);
    }
}

/// FG_UNMEASURED with FG off only → PARTIAL; T0 → P; PARITY_UNKNOWN, SPOOFED_VENDOR,
/// AMD_WORKAROUNDS_OFF from the setup; S+P → INCONCLUSIVE; H+S → INVALID.
#[test]
fn ladder_setup_reasons_and_combinations() {
    let mut i = input((0..4).map(|k| launch(&format!("l{k}"), Arm::A, 1, doc(50.0 + k as f64), FgConf::Off, false)).collect());
    assert_eq!(eval(&i).doc.verdict, Verdict::Partial);
    i.setup = Some(setup());
    let d = eval(&i).doc;
    let c = codes(&d.reasons);
    for x in [(Code::ParityUnknown, Sev::P), (Code::SpoofedVendor, Sev::I), (Code::AmdWorkaroundsOff, Sev::I), (Code::T0, Sev::P), (Code::FgUnmeasured, Sev::P)] {
        assert!(c.contains(&x), "{x:?} in {c:?}");
    }
    assert_eq!(d.verdict, Verdict::Partial);
    // S + P → INCONCLUSIVE.
    i.launches[0].doc.flags.push(Flag::ColdManifest);
    assert_eq!(eval(&i).doc.verdict, Verdict::Inconclusive);
    // H + S → INVALID.
    i.launches[1].doc.flags.push(Flag::DeviceRemoved);
    assert_eq!(eval(&i).doc.verdict, Verdict::Invalid);
}

/// CAPPED alone: verdict unaffected, claim NOT_COMPARED.
#[test]
fn capped_alone_suppresses_the_claim_only() {
    let mk = |capped: bool| {
        let ls = g2_rows()
            .iter()
            .enumerate()
            .map(|(i, (f, a, b))| {
                let mut d = doc(*f);
                if capped {
                    d.events.push(ev(LogEventKind::FrameInterval { requested_ms: 1000.0 / f, selected_ms: 1000.0 / f }, 0));
                }
                launch(&format!("l{i}"), *a, *b, d, FgConf::Off, true)
            })
            .collect();
        evaluate(&input(ls), None, EvalOpts { t0: false })
    };
    let (plain, capped) = (mk(false), mk(true));
    assert!(has(&capped.doc, Code::Capped));
    assert_eq!(plain.doc.verdict, capped.doc.verdict);
    assert_eq!(plain.doc.comparisons[0].claim, Claim::BFaster);
    assert_eq!(capped.doc.comparisons[0].claim, Claim::NotCompared);
}

/// DESIGN_SINGULAR: all B launches in one block, all A in the other.
#[test]
fn design_singular() {
    let ev = ab(&[(50.0, Arm::A, 1), (50.5, Arm::A, 1), (51.0, Arm::B, 2), (51.5, Arm::B, 2)], FgConf::Off);
    assert!(codes(&ev.doc.reasons).contains(&(Code::DesignSingular, Sev::H)));
    assert_eq!(ev.doc.verdict, Verdict::Invalid);
    assert_eq!(ev.doc.comparisons[0].claim, Claim::NotCompared);
    no_null_text(&ev);
}

/// S3 repair (verifier finding 1): inputs that pass input validation always
/// give a run document that passes the import validation, with the typed gate
/// instead of an internal failure. Each case was an `internal:` exit 3 before.
#[test]
fn produced_documents_always_validate() {
    let one = |fps: f64, arm: Arm, block: u32, id: &str| launch(id, arm, block, doc(fps), FgConf::Off, false);
    // One A launch in block 1, one B launch in block 2: arm confounded with block.
    let ev = eval(&input(vec![one(50.0, Arm::A, 1, "a1"), one(52.0, Arm::B, 2, "b1")]));
    no_null_text(&ev);
    assert!(codes(&ev.doc.reasons).contains(&(Code::DesignSingular, Sev::H)));
    let c = &ev.doc.comparisons[0];
    assert_eq!((c.n, c.blocks, c.df, c.claim), (2, 2, -1, Claim::NotCompared));
    assert!(c.effect_pct.is_none() && c.ci95_pct.is_none() && c.mde_pct.is_none());
    // B's only launch has no windows in the scene: n = 1.
    let mut far = doc(52.0);
    for w in &mut far.windows {
        w.t_end_ms += 10_000_000;
    }
    let mut inp = input(vec![one(50.0, Arm::A, 1, "a1"), launch("b1", Arm::B, 1, far.clone(), FgConf::Off, false)]);
    inp.scenes = Some(vec![scene("s1", 0, 60_000)]);
    let ev = eval(&inp);
    no_null_text(&ev);
    assert_eq!(ev.doc.verdict, Verdict::Invalid);
    assert!(has(&ev.doc, Code::DesignSingular) && has(&ev.doc, Code::Frames300));
    assert_eq!((ev.doc.comparisons[0].n, ev.doc.comparisons[0].claim), (1, Claim::NotCompared));
    // Neither arm has windows in the scene: no comparison row, gates still raised.
    let mut inp = input(vec![launch("a1", Arm::A, 1, far.clone(), FgConf::Off, false), launch("b1", Arm::B, 1, far, FgConf::Off, false)]);
    inp.scenes = Some(vec![scene("s1", 0, 60_000)]);
    let ev = eval(&inp);
    no_null_text(&ev);
    assert!(ev.doc.comparisons.is_empty() && has(&ev.doc, Code::DesignSingular));
    // Every window duplicated: coverage 2.0 with WINDOWS_OVERLAP (H) (SEC-F8).
    let ws: Vec<MeterWindow> = windows(12, 50.0).into_iter().flat_map(|w| [w.clone(), MeterWindow { seq: w.seq + 1000, ..w }]).collect();
    let ev = eval(&input(vec![launch("x", Arm::A, 1, doc_with(ws, vec![], vec![]), FgConf::Off, false)]));
    no_null_text(&ev);
    assert!((ev.doc.scenes[0].per_launch[0].coverage.get() - 2.0).abs() < 1e-9);
    assert!(codes(&ev.doc.scenes[0].gates).contains(&(Code::WindowsOverlap, Sev::H)));
    assert_eq!(ev.doc.verdict, Verdict::Invalid);
    // A at ~1 fps, B at ~9000 fps: the effect is outside [−100, 10000] %, so it
    // is left out (never clamped) and nothing is claimed.
    let mut ls: Vec<_> = (0..3).map(|i| one(1.0 + 0.01 * f64::from(i), Arm::A, 1, &format!("a{i}"))).collect();
    ls.extend((0..3).map(|i| one(9000.0 - f64::from(i), Arm::B, 1, &format!("b{i}"))));
    let ev = eval(&input(ls));
    no_null_text(&ev);
    assert!(has(&ev.doc, Code::Frames300) && ev.doc.verdict == Verdict::Invalid);
    let c = &ev.doc.comparisons[0];
    assert!(c.effect_pct.is_none() && c.ci95_pct.is_none());
    assert_eq!(c.claim, Claim::NotCompared);
    // An arm CI reaching above 10000 fps is left out; gm stays.
    let ev = eval(&input(vec![one(9000.0, Arm::A, 1, "a1"), one(9999.0, Arm::A, 2, "a2")]));
    no_null_text(&ev);
    let r = &ev.doc.scenes[0].rfps[0];
    assert!(r.ci95.is_none() && r.gm.get() > 9000.0 && r.gm.get() < 10_000.0);
    // A comparison CI above 10000 % (df = 1, very noisy A): CI and MDE left out,
    // and the claim falls back to NOT_COMPARED instead of "no difference".
    let ev = eval(&input(vec![one(50.0, Arm::A, 1, "a1"), one(150.0, Arm::A, 1, "a2"), one(60.0, Arm::B, 1, "b1")]));
    no_null_text(&ev);
    let c = &ev.doc.comparisons[0];
    assert!(c.effect_pct.is_some() && c.ci95_pct.is_none() && c.mde_pct.is_none());
    assert_eq!(c.claim, Claim::NotCompared);
}

/// SEC-F8 additions to acceptance 6.
#[test]
fn sec_f8_numeric_cases() {
    // Identical rfps per arm: ZERO_VARIANCE, no CI, no claim.
    let ev = ab(&[(50.0, Arm::A, 1), (51.0, Arm::B, 1), (50.0, Arm::A, 2), (51.0, Arm::B, 2), (50.0, Arm::A, 3), (51.0, Arm::B, 3)], FgConf::Off);
    assert!(has(&ev.doc, Code::ZeroVariance));
    assert!(ev.doc.scenes[0].rfps.iter().all(|r| r.ci95.is_none()));
    assert_eq!(ev.doc.comparisons[0].claim, Claim::NotCompared);
    no_null_text(&ev);
    // N = 2 in one block: df < 1 → DF_TOO_SMALL, no CI.
    let ev = ab(&[(50.0, Arm::A, 1), (51.0, Arm::B, 1)], FgConf::Off);
    assert!(has(&ev.doc, Code::DfTooSmall));
    assert!(ev.doc.comparisons[0].ci95_pct.is_none() && ev.doc.comparisons[0].mde_pct.is_none());
    no_null_text(&ev);
    // Overlapping windows: WINDOWS_OVERLAP (H).
    let mut ws = windows(12, 50.0);
    ws[2].t_end_ms -= 2500;
    let ev = eval(&input(vec![launch("x", Arm::A, 1, doc_with(ws, vec![], vec![]), FgConf::Off, false)]));
    assert!(codes(&ev.doc.reasons).contains(&(Code::WindowsOverlap, Sev::H)));
    no_null_text(&ev);
    // fps = 0: a typed input rejection (named range fps in (0, 10000]).
    let mut ws: Vec<MeterWindow> = windows(12, 50.0);
    ws[1].fps = 0.0;
    assert_eq!(check_windows_doc(&doc_with(ws, vec![], vec![])), Err(InputErr::WindowRange("fps")));
    // t_start == t_end: a typed input rejection.
    let t = mbench_testkit::temp();
    let p = write_input(t.path(), "in.json", serde_json::json!([launch_json("x", "A", 1, &doc(50.0), "off")]), serde_json::json!({"scenes": [{"sid": "s", "class": "controlled", "t_start_ms": 5000, "t_end_ms": 5000}]}));
    let err = mbench_report::runinput::load(&std::fs::read(p).unwrap(), &mut CountingFs::default()).unwrap_err();
    assert_eq!(err, InputErr::SceneEmpty);
    assert_eq!(err.code(), "SCENE_EMPTY");
}

/// PV3-S3-2: in-break windows are excluded from the scene sums and reported.
#[test]
fn excluded_in_break_is_reported() {
    let mut ws = windows(12, 50.0);
    ws[4].in_break = true;
    ws[4].fps = 20.0;
    ws[4].n_frames = Some(100);
    let ev = eval(&input(vec![launch("x", Arm::A, 1, doc_with(ws, vec![], vec![]), FgConf::Off, false)]));
    let s = &ev.doc.scenes[0];
    assert_eq!(s.excluded_in_break, 1);
    assert_eq!(s.per_launch[0].excluded_in_break, 1);
    assert!((s.per_launch[0].rfps.unwrap().get() - 50.0).abs() < 1e-9);
    let j = serde_json::to_string(&ev.doc).unwrap();
    assert!(j.contains("in-world windows outside reported scene breaks"));
}

/// VRAM figures are carried into the scene.
#[test]
fn vram_figures() {
    let mut ws = windows(12, 50.0);
    ws[2].vram = Some(Vram { local_used_mb: 9000, local_budget_mb: 15419, shared_used_mb: 1, shared_total_mb: 2 });
    ws[3].vram = Some(Vram { local_used_mb: 9500, local_budget_mb: 14110, shared_used_mb: 1, shared_total_mb: 2 });
    let ev = eval(&input(vec![launch("x", Arm::A, 1, doc_with(ws, vec![], vec![]), FgConf::Off, false)]));
    assert_eq!((ev.doc.scenes[0].vram.min_budget_mb, ev.doc.scenes[0].vram.peak_used_mb), (Some(14110), Some(9500)));
}

/// V1-7a repair (verifier F1, SECV17-4): for every gate-table case (T0 on, as
/// `report` runs) the run's own evidence recomputes the whole document; and
/// dropping any one run reason, or any one scene gate the series reproduces
/// (verdicts relabelled by the ladder so the document stays valid), or
/// flipping a claim, is `EVIDENCE_MISMATCH`.
#[test]
fn evidence_recomputes_every_gate_case() {
    use mbench_report::evidence::{build, sha256_hex, to_bytes, verify, EvidenceErr, NOT_IN_EVIDENCE};
    use mbench_report::run::{RunDoc2, Role};
    use mbench_report::runinput::RunInput;
    use mbench_stats::ladder;
    let one = |d: mbench_core::WindowsDoc| input(vec![launch("x", Arm::A, 1, d, FgConf::Off, true)]);
    let ab_with = |f: &dyn Fn(usize, &mut mbench_core::WindowsDoc), fg: FgConf| -> RunInput {
        input(
            g2_rows()
                .iter()
                .enumerate()
                .map(|(i, (fps, a, b))| {
                    let mut d = doc(*fps);
                    f(i, &mut d);
                    launch(&format!("l{i}"), *a, *b, d, fg, false)
                })
                .collect(),
        )
    };
    let iv = Intervals { shortest: 1.0, p50: 20.0, p95: 21.0, p99: 22.0, longest: 10_000.0, step_p50: 0.1, step_p95: 0.2, step_max: 9_000.0 };
    let mut cases: Vec<(&str, RunInput)> = vec![
        ("device removed", one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::DeviceRemoved, 30_000)], vec![Flag::DeviceRemoved]))),
        ("frame 10 s", {
            let mut ws = windows(12, 50.0);
            ws[3].iv = Some(iv.clone());
            one(doc_with(ws, vec![], vec![]))
        }),
        ("windows overlap", {
            let mut ws = windows(12, 50.0);
            ws[5].t_end_ms = ws[4].t_end_ms + 100;
            one(doc_with(ws, vec![], vec![]))
        }),
        ("cold manifest", one(doc_with(windows(12, 50.0), vec![], vec![Flag::ColdManifest]))),
        ("budget drop", one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::BudgetDrop { from_mb: 15419, to_mb: 14110 }, 20_000)], vec![]))),
        ("shader compile", one(doc_with(windows(12, 50.0), vec![ev(LogEventKind::PipelineWait { ms: 965, frame: 74079 }, 20_000)], vec![]))),
        ("no frame count", {
            let mut ws = windows(12, 50.0);
            ws[6].n_frames = None;
            one(doc_with(ws, vec![], vec![]))
        }),
        ("g2 fg off", ab_with(&|_, _| {}, FgConf::Off)),
        ("g2 fg on", ab_with(&|_, _| {}, FgConf::On)),
        ("g2 capped", ab_with(&|i, d| d.events.push(ev(LogEventKind::FrameInterval { requested_ms: 1000.0 / g2_rows()[i].0, selected_ms: 1000.0 / g2_rows()[i].0 }, 0)), FgConf::Off)),
        ("g2 one budget drop", ab_with(&|i, d| if i == 0 { d.events.push(ev(LogEventKind::BudgetDrop { from_mb: 15419, to_mb: 14110 }, 20_000)) }, FgConf::Off)),
        ("g2 one frame 10 s", ab_with(&|i, d| if i == 5 { d.windows[2].iv = Some(iv.clone()) }, FgConf::Off)),
        ("design singular", input(vec![launch("a1", Arm::A, 1, doc(50.0), FgConf::Off, false), launch("b1", Arm::B, 2, doc(52.0), FgConf::Off, false)])),
    ];
    let mut i = ab_with(&|_, _| {}, FgConf::Off);
    i.setup = Some(setup());
    i.launches[2].role = Role::Warmup;
    i.launches[1].presentmon = true;
    i.launches[1].pm_reason = Some(Code::PmCaptureInvalid);
    i.scenes = Some(vec![scene("s1", 0, 60_000), scene("s2", 5_000, 35_000), scene("s3", 0, 120_000)]);
    cases.push(("setup, warm-up, pm reason, three scenes", i));
    let mut fs_cases = 0;
    for (what, inp) in &cases {
        let e = eval(inp);
        let evid = build(inp);
        let bytes = to_bytes(&evid);
        let d = RunDoc2::local(e.doc.clone(), Some(sha256_hex(&bytes)));
        d.validate().unwrap();
        verify(&d, &bytes, &evid).unwrap_or_else(|x| panic!("{what}: own evidence refused ({})", x.code()));
        let refused = |d: &RunDoc2, tag: String| {
            d.validate().unwrap_or_else(|x| panic!("{tag}: {}", x.0));
            assert_eq!(verify(d, &bytes, &evid), Err(EvidenceErr::Mismatch), "{tag}");
        };
        for k in 0..d.reasons.len() {
            let mut m = d.clone();
            m.reasons.remove(k);
            m.verdict = ladder(&m.reasons);
            refused(&m, format!("{what}: run reason {:?} dropped", d.reasons[k].code));
            fs_cases += 1;
        }
        for (si, s) in d.scenes.iter().enumerate() {
            for (k, g) in s.gates.iter().enumerate() {
                if NOT_IN_EVIDENCE.contains(&g.code) {
                    continue;
                }
                let mut m = d.clone();
                m.scenes[si].gates.remove(k);
                m.scenes[si].verdict = ladder(&m.scenes[si].gates);
                refused(&m, format!("{what}: scene {si} gate {:?} dropped", g.code));
                fs_cases += 1;
            }
        }
        for (ci, c) in d.comparisons.iter().enumerate() {
            if c.effect_pct.is_some() && c.ci95_pct.is_some() && c.mde_pct.is_some() {
                for other in [Claim::NotCompared, Claim::NoDifference, Claim::BFaster, Claim::BSlower] {
                    if other != c.claim {
                        let mut m = d.clone();
                        m.comparisons[ci].claim = other;
                        refused(&m, format!("{what}: claim {:?} -> {other:?}", c.claim));
                        fs_cases += 1;
                    }
                }
            }
        }
    }
    assert!(fs_cases > 100, "{fs_cases}");
}
