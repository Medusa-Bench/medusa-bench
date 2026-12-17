// SPDX-License-Identifier: GPL-3.0-or-later
//! PLAN-V1 V1-2a B4: the Welch TOST on ln(fps) (`mbench_stats::tost`).
//! Two hand-computed cases, each checked to 1e-9 against an independent
//! in-test computation (written out below, not calling the module), with
//! the reference numbers from Python 3 + SciPy (`scipy.stats.t.ppf`), and
//! the fail-closed cases.

use mbench_stats::tdist::t_quantile;
use mbench_stats::tost::{equivalent, welch_ci90_ln, Tost};

/// The independent computation: two-pass mean and sample variance of the
/// logs, Welch–Satterthwaite df, the 0.95 t quantile.
fn by_hand(a: &[f64], b: &[f64]) -> (f64, f64, f64, f64, f64, f64) {
    let ln_a: Vec<f64> = a.iter().map(|x| x.ln()).collect();
    let ln_b: Vec<f64> = b.iter().map(|x| x.ln()).collect();
    let (na, nb) = (ln_a.len() as f64, ln_b.len() as f64);
    let mut sa = 0.0;
    for x in &ln_a {
        sa += x;
    }
    let mut sb = 0.0;
    for x in &ln_b {
        sb += x;
    }
    let (ma, mb) = (sa / na, sb / nb);
    let mut ssa = 0.0;
    for x in &ln_a {
        ssa += (x - ma) * (x - ma);
    }
    let mut ssb = 0.0;
    for x in &ln_b {
        ssb += (x - mb) * (x - mb);
    }
    let (va, vb) = (ssa / (na - 1.0), ssb / (nb - 1.0));
    let se = (va / na + vb / nb).sqrt();
    let df = (va / na + vb / nb) * (va / na + vb / nb) / ((va / na) * (va / na) / (na - 1.0) + (vb / nb) * (vb / nb) / (nb - 1.0));
    let t = t_quantile(0.95, df).unwrap();
    let d = mb - ma;
    (d, se, df, t, d - t * se, d + t * se)
}

fn close(a: f64, b: f64, tol: f64, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
}

fn check(got: &Tost, a: &[f64], b: &[f64]) {
    let (d, se, df, t, lo, hi) = by_hand(a, b);
    close(got.d, d, 1e-9, "d");
    close(got.se, se, 1e-9, "se");
    close(got.df, df, 1e-9, "df");
    close(got.t, t, 1e-9, "t");
    close(got.lo, lo, 1e-9, "lo");
    close(got.hi, hi, 1e-9, "hi");
}

/// Case 1 (equivalent within ±2%, not within ±1%).
///
/// a = 40.0, 40.4, 39.6, 40.2; b = 40.1, 39.9, 40.3, 40.0.
/// mean ln a = 3.690101338241613, mean ln b = 3.6907458953187287,
/// s²a = 7.297396729805414e-05, s²b = 1.8132222093644184e-05;
/// d = 0.0006445570771158593;
/// se = √(s²a/4 + s²b/4) = 0.004772478113928296;
/// df = (s²a/4 + s²b/4)² / ((s²a/4)²/3 + (s²b/4)²/3) = 4.404158622727208;
/// t(0.95, df) = 2.076860089910499 (SciPy);
/// CI90 = d ± t·se = [-0.00926721224767315, 0.010556326401904868];
/// as ratios e^lo − 1 = -0.009224403976090811, e^hi − 1 = 0.010612240993146393.
#[test]
fn b4_case_equivalent() {
    let a = [40.0, 40.4, 39.6, 40.2];
    let b = [40.1, 39.9, 40.3, 40.0];
    let t = welch_ci90_ln(&a, &b).unwrap();
    check(&t, &a, &b);
    close(t.d, 0.0006445570771158593, 1e-12, "d (SciPy)");
    close(t.se, 0.004772478113928296, 1e-12, "se (SciPy)");
    close(t.df, 4.404158622727208, 1e-9, "df (SciPy)");
    close(t.t, 2.076860089910499, 1e-8, "t (SciPy)");
    close(t.lo, -0.00926721224767315, 1e-9, "lo (SciPy)");
    close(t.hi, 0.010556326401904868, 1e-9, "hi (SciPy)");
    assert!(equivalent(&t, 0.02), "inside ±2%");
    assert!(!equivalent(&t, 0.01), "e^hi − 1 = 1.06% is not inside ±1%");
}

/// Case 2 (not equivalent within ±2%).
///
/// a = 40.0, 40.4, 39.6, 40.2, 39.8; b = 38.0, 38.5, 37.6, 38.2.
/// mean ln a = 3.6888544530513685, mean ln b = 3.6395209917571254,
/// s²a = 6.250408886179226e-05, s²b = 9.848059721921707e-05;
/// d = -0.0493334612942431; se = 0.006092697848832053;
/// df = 5.714899266500115; t(0.95, df) = 1.9606799368525873 (SciPy);
/// CI90 = [-0.061279291727753024, -0.03738763086073317];
/// as ratios [-0.05943948768162688, -0.03669734287024162]: wholly below −2%.
#[test]
fn b4_case_not_equivalent() {
    let a = [40.0, 40.4, 39.6, 40.2, 39.8];
    let b = [38.0, 38.5, 37.6, 38.2];
    let t = welch_ci90_ln(&a, &b).unwrap();
    check(&t, &a, &b);
    close(t.d, -0.0493334612942431, 1e-12, "d (SciPy)");
    close(t.se, 0.006092697848832053, 1e-12, "se (SciPy)");
    close(t.df, 5.714899266500115, 1e-9, "df (SciPy)");
    close(t.t, 1.9606799368525873, 1e-8, "t (SciPy)");
    close(t.lo, -0.061279291727753024, 1e-9, "lo (SciPy)");
    close(t.hi, -0.03738763086073317, 1e-9, "hi (SciPy)");
    assert!(!equivalent(&t, 0.02));
    assert!(equivalent(&t, 0.10), "the same interval is inside ±10%");
}

#[test]
fn b4_fail_closed() {
    let ok = [40.0, 40.4, 39.6, 40.2];
    // n = 1 in either arm.
    assert_eq!(welch_ci90_ln(&[40.0], &ok), None);
    assert_eq!(welch_ci90_ln(&ok, &[40.0]), None);
    assert_eq!(welch_ci90_ln(&[], &ok), None);
    // A NaN, an infinity, a 0 and a negative value.
    for bad in [f64::NAN, f64::INFINITY, 0.0, -40.0] {
        assert_eq!(welch_ci90_ln(&[40.0, bad, 40.2], &ok), None, "{bad}");
        assert_eq!(welch_ci90_ln(&ok, &[bad, 40.1]), None, "{bad}");
    }
    // Zero variance in both arms (se = 0).
    assert_eq!(welch_ci90_ln(&[40.0; 4], &[41.0; 5]), None);
    assert_eq!(welch_ci90_ln(&[40.0; 4], &[40.0; 4]), None);
    // Zero variance in one arm only is defined (df = n − 1 of the other).
    let t = welch_ci90_ln(&[40.0; 4], &ok).unwrap();
    close(t.df, 3.0, 1e-9, "df");
}
