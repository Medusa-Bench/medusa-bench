// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 acceptance 1-5 (hand-computed goldens; 1e-6 relative unless stated),
//! formula 1 gates, and SEC-F8 numeric cases at the stats level.

use mbench_core::{Intervals, LogEvent, LogEventKind, MeterWindow, Vram};
use mbench_stats::model::claim;
use mbench_stats::tdist::t_quantile;
use mbench_stats::*;

fn rel(a: f64, b: f64, tol: f64) {
    assert!(((a - b) / b).abs() <= tol, "{a} vs {b}");
}

fn win(seq: u32, n: u32, fps: f64, t_end_s: f64) -> MeterWindow {
    MeterWindow {
        seq,
        t_end_ms: (t_end_s * 1000.0) as i64,
        n_frames: Some(n),
        fps,
        ms_per_frame: 1000.0 / fps,
        draws: Some(1000),
        busy_pct: None,
        dropped: None,
        being_made: None,
        indirect: None,
        iv: None,
        vram: None,
        segment: 0,
        in_world: true,
        in_break: false,
    }
}

/// Acceptance 1 (G1): single arm, rfps 50, 51, 49, 50.
#[test]
fn g1_single_arm() {
    let r = [50.0, 51.0, 49.0, 50.0];
    let mean = r.iter().map(|x: &f64| x.ln()).sum::<f64>() / 4.0;
    rel(mean, 3.9119230, 1e-6);
    let a = single_arm(&r).unwrap();
    rel(a.gm, 49.994999, 1e-6);
    rel(a.cv_pct.unwrap() / 100.0, 0.01633252, 1e-6);
    assert_eq!(a.df, Some(3));
    rel(t_quantile(0.975, 3.0).unwrap(), 3.182446, 1e-6);
    let (lo, hi) = a.ci95.unwrap();
    rel(lo, 48.71243, 1e-6);
    rel(hi, 51.31133, 1e-6);
    assert!(a.codes.is_empty());
}

fn g2() -> Vec<Obs> {
    let o = |rfps, b, block| Obs { rfps, arm_b: b, block };
    vec![o(50.0, false, 1), o(51.5, true, 1), o(52.0, true, 1), o(50.5, false, 1), o(49.5, false, 2), o(51.0, true, 2), o(51.5, true, 2), o(50.0, false, 2)]
}

/// Acceptance 2 (G2): A/B in 2 ABBA blocks.
#[test]
fn g2_ab_two_blocks() {
    let c = compare(&g2());
    rel(c.delta.unwrap(), 0.02956024, 1e-6);
    rel(c.effect_pct.unwrap(), 3.000148, 1e-6);
    rel(c.s.unwrap(), 0.00623409, 1e-6);
    rel(c.se.unwrap(), 0.00440817, 1e-6);
    assert_eq!((c.df, c.blocks, c.n), (5, 2, 8));
    rel(t_quantile(0.975, 5.0).unwrap(), 2.570582, 1e-6);
    rel(t_quantile(0.80, 5.0).unwrap(), 0.919544, 1e-6);
    let (lo, hi) = c.ci95_pct.unwrap();
    rel(lo, 1.839584, 1e-6);
    rel(hi, 4.173937, 1e-6);
    rel(c.mde_pct.unwrap(), 1.550402, 1e-6);
    assert!(c.codes.is_empty());
    assert_eq!(claim(&c, false), Claim::BFaster);
    assert_eq!(claim(&c, true), Claim::NotCompared);
}

/// Acceptance 3 (G3): MDE formula, σ = 0.01, N = 8 (4 A, 4 B), 2 blocks.
#[test]
fn g3_mde() {
    let se = 0.01 * (0.25f64 + 0.25).sqrt();
    let m = mde_pct(se, 8 - 2 - 1).unwrap();
    assert!((m - 2.4986).abs() <= 0.001, "{m}");
}

/// Acceptance 4 (G4): Tier-0 overlap weights.
#[test]
fn g4_tier0_overlap() {
    let ws = [win(0, 300, 60.0, 5.0), win(1, 250, 50.0, 10.0), win(2, 120, 40.0, 13.0)];
    let m = measure(&ws, 2500.0, 11500.0, None);
    rel(m.rfps.unwrap(), 460.0 / 9.0, 1e-9);
    rel(m.coverage, 1.0, 1e-12);
    rel(m.frames, 460.0, 1e-12);
    rel(m.seconds, 9.0, 1e-12);
    assert_eq!((m.windows, m.fully_inside, m.excluded_in_break), (3, 1, 0));
    assert!(m.codes.contains(&Code::ShortWindow), "9 s < 45 s");
    assert!(!m.codes.contains(&Code::TimeCoverage) && !m.codes.contains(&Code::Frames300));
}

/// Acceptance 5: t quantiles to 1e-5.
#[test]
fn t_quantiles() {
    for (df, t) in [(1.0, 12.706205), (2.0, 4.302653), (3.0, 3.182446), (5.0, 2.570582), (10.0, 2.228139), (30.0, 2.042272), (120.0, 1.979930)] {
        assert!((t_quantile(0.975, df).unwrap() - t).abs() <= 1e-5, "df {df}");
    }
    assert!((t_quantile(0.80, 5.0).unwrap() - 0.919544).abs() <= 1e-5);
    // The plan lists 0.853727, a transposed digit: t(0.80, 30) = 0.8537673
    // (standard tables: 0.854; checked independently by Simpson integration of
    // the t density). The correct value is asserted.
    assert!((t_quantile(0.80, 30.0).unwrap() - 0.853767).abs() <= 1e-5);
}

/// PV3-S3-2: in-world windows in a break are left out of every sum and counted.
#[test]
fn in_break_windows_are_excluded_and_counted() {
    let mut ws: Vec<MeterWindow> = (0..12).map(|i| win(i, 300, 60.0, 5.0 * f64::from(i + 1))).collect();
    ws[4].in_break = true;
    ws[4].fps = 30.0;
    ws[4].n_frames = Some(150);
    ws[7].in_world = false; // out of the world: neither counted nor "excluded"
    let m = measure(&ws, 0.0, 60_000.0, None);
    assert_eq!((m.windows, m.excluded_in_break), (10, 1));
    rel(m.rfps.unwrap(), 60.0, 1e-12);
    rel(m.coverage, 50.0 / 60.0, 1e-12);
    assert!(m.codes.contains(&Code::TimeCoverage));
}

#[test]
fn gates_frames_no_count_frame10s_capped_and_vram() {
    let mut ws: Vec<MeterWindow> = (0..10).map(|i| win(i, 300, 60.0, 5.0 * f64::from(i + 1))).collect();
    ws[2].iv = Some(Intervals { shortest: 1.0, p50: 16.0, p95: 17.0, p99: 18.0, longest: 10_000.0, step_p50: 0.1, step_p95: 0.2, step_max: 9_000.0 });
    ws[3].vram = Some(Vram { local_used_mb: 9000, local_budget_mb: 14000, shared_used_mb: 1, shared_total_mb: 2 });
    ws[5].vram = Some(Vram { local_used_mb: 9500, local_budget_mb: 13000, shared_used_mb: 1, shared_total_mb: 2 });
    ws[6].n_frames = None;
    let m = measure(&ws, 0.0, 50_000.0, Some(1000.0 / 60.0));
    for c in [Code::NoFrameCount, Code::Frame10s, Code::Capped] {
        assert!(m.codes.contains(&c), "{c:?}");
    }
    assert_eq!((m.min_budget_mb, m.peak_used_mb), (Some(13000), Some(9500)));
    // A short sliver: under 300 weighted frames.
    let m = measure(&ws, 0.0, 1000.0, None);
    assert!(m.codes.contains(&Code::Frames300));
    // Nothing overlaps: rfps None (no ln of 0 later), FRAMES_300.
    let m = measure(&ws, 100_000.0, 200_000.0, None);
    assert_eq!(m.rfps, None);
    assert!(m.codes.contains(&Code::Frames300) && m.codes.contains(&Code::TimeCoverage));
}

#[test]
fn event_codes_use_the_scene_range() {
    let ev = |kind, t_ms| LogEvent { kind, after_seq: None, t_ms };
    let evs = [ev(LogEventKind::BudgetDrop { from_mb: 2, to_mb: 1 }, 500), ev(LogEventKind::PipelineWait { ms: 99, frame: 1 }, 1500), ev(LogEventKind::PipelineWait { ms: 100, frame: 2 }, 2500)];
    assert_eq!(event_codes(&evs, 0.0, 1000.0), vec![Code::VramBudgetDropped]);
    assert_eq!(event_codes(&evs, 1000.0, 2000.0), Vec::<Code>::new());
    assert_eq!(event_codes(&evs, 2000.0, 3000.0), vec![Code::ShaderCompile]);
}

/// SEC-F8: overlapping windows and a backwards t_end; contiguous windows with
/// sub-1 % reconstruction error pass.
#[test]
fn windows_overlap_rule() {
    let ok = [win(0, 300, 60.0, 5.0), win(1, 250, 50.0, 10.0)];
    assert!(!windows_overlap(&ok));
    let jitter = [win(0, 300, 60.0, 5.0), win(1, 250, 50.1, 10.0)]; // 10 ms overlap of 4990 ms
    assert!(!windows_overlap(&jitter));
    let dup = [win(0, 300, 60.0, 5.0), win(1, 300, 60.0, 5.5)];
    assert!(windows_overlap(&dup));
    let back = [win(0, 300, 60.0, 10.0), win(1, 300, 60.0, 5.0)];
    assert!(windows_overlap(&back));
    // A window without a frame count between two duplicates does not hide them.
    let mut gap = win(1, 300, 60.0, 5.0);
    gap.n_frames = None;
    let hidden = [win(0, 300, 60.0, 5.0), gap, win(2, 300, 60.0, 5.0)];
    assert!(windows_overlap(&hidden));
}

/// Coverage above MAX_COVERAGE (Σ o > e − s) means the spans overlap: the
/// scene gets WINDOWS_OVERLAP even when each step is within the tolerance.
#[test]
fn coverage_above_max_is_windows_overlap() {
    // 100 windows of 1 ms (10 frames at 10000 fps) all ending at 10 s: each
    // pair overlaps by 1 ms, inside the 1 ms tolerance.
    let ws: Vec<MeterWindow> = (0..100).map(|i| win(i, 10, 10_000.0, 10.0)).collect();
    assert!(!windows_overlap(&ws));
    let m = measure(&ws, 9999.0, 10_000.0, None);
    assert!(m.coverage > MAX_COVERAGE, "{}", m.coverage);
    assert!(m.codes.contains(&Code::WindowsOverlap), "{:?}", m.codes);
    // Contiguous windows stay below it.
    let ok: Vec<MeterWindow> = (0..12).map(|i| win(i, 250, 50.0, 5.0 * f64::from(i + 1))).collect();
    let m = measure(&ok, 0.0, 60_000.0, None);
    assert!(m.coverage <= MAX_COVERAGE && !m.codes.contains(&Code::WindowsOverlap));
}

/// SEC-F8 / acceptance 6: identical rfps → ZERO_VARIANCE, no CI; N = 2 in one
/// block → DF_TOO_SMALL, no CI; all B in one block with 2 blocks → DESIGN_SINGULAR.
#[test]
fn degenerate_models() {
    let a = single_arm(&[50.0, 50.0, 50.0]).unwrap();
    assert_eq!((a.ci95, a.codes.clone()), (None, vec![Code::ZeroVariance]));
    let s = single_arm(&[42.0]).unwrap();
    assert_eq!((s.ci95, s.df, s.codes.clone()), (None, None, vec![Code::SingleLaunch]));
    let o = |rfps, b, block| Obs { rfps, arm_b: b, block };
    let c = compare(&[o(50.0, false, 1), o(51.0, true, 1)]);
    assert_eq!((c.df, c.ci95_pct, c.mde_pct), (0, None, None));
    assert!(c.codes.contains(&Code::DfTooSmall));
    assert_eq!(claim(&c, false), Claim::NotCompared);
    let c = compare(&[o(50.0, false, 1), o(50.5, false, 1), o(51.0, true, 2), o(51.5, true, 2)]);
    assert_eq!(c.codes, vec![Code::DesignSingular]);
    assert_eq!(claim(&c, false), Claim::NotCompared);
    let c = compare(&[o(50.0, false, 1), o(51.0, true, 1), o(50.0, false, 1), o(51.0, true, 1)]);
    assert!(c.codes.contains(&Code::ZeroVariance), "{c:?}");
    assert_eq!(claim(&c, false), Claim::NotCompared);
}

#[test]
fn claim_rule_needs_ci_excluding_zero_and_min_effect() {
    let base = Comparison { n: 8, blocks: 2, df: 5, delta: None, se: None, s: None, effect_pct: Some(1.5), ci95_pct: Some((0.5, 2.5)), mde_pct: Some(1.0), codes: vec![] };
    assert_eq!(claim(&base, false), Claim::NoDifference, "below 2 %");
    let c = Comparison { effect_pct: Some(-3.0), ci95_pct: Some((-4.0, -2.0)), ..base.clone() };
    assert_eq!(claim(&c, false), Claim::BSlower);
    let c = Comparison { effect_pct: Some(3.0), ci95_pct: Some((-1.0, 7.0)), ..base.clone() };
    assert_eq!(claim(&c, false), Claim::NoDifference, "CI spans 0");
    let c = Comparison { effect_pct: Some(3.0), ci95_pct: Some((2.5, 3.5)), mde_pct: Some(4.0), ..base };
    assert_eq!(claim(&c, false), Claim::NoDifference, "below the MDE");
}

#[test]
fn ladder_rows() {
    let r = |c: Code| c.reason();
    assert_eq!(ladder(&[]), Verdict::Certified);
    assert_eq!(ladder(&[r(Code::Capped)]), Verdict::Certified);
    assert_eq!(ladder(&[r(Code::T0)]), Verdict::Partial);
    assert_eq!(ladder(&[r(Code::DeviceRemoved), r(Code::ColdManifest)]), Verdict::Invalid);
    assert_eq!(ladder(&[r(Code::ColdManifest), r(Code::T0)]), Verdict::Inconclusive);
    // fg_unmeasured(fg_off): FG on/unknown → S, FG off → P.
    assert_eq!(ladder(&[Reason::fg_unmeasured(false)]), Verdict::Inconclusive);
    assert_eq!(ladder(&[Reason::fg_unmeasured(true)]), Verdict::Partial);
    assert_eq!(ladder(&[Reason::fg_unmeasured(true), r(Code::T0)]), Verdict::Partial);
    assert_eq!(ladder(&[Reason { code: Code::FgUnmeasured, sev: Sev::S }]), Verdict::Inconclusive);
    for c in Code::ALL {
        for s in c.allowed() {
            let v = ladder(&[Reason { code: c, sev: *s }]);
            let want = match s {
                Sev::H => Verdict::Invalid,
                Sev::S => Verdict::Inconclusive,
                Sev::P => Verdict::Partial,
                Sev::I => Verdict::Certified,
            };
            assert_eq!(v, want, "{c:?}");
        }
    }
}
