// SPDX-License-Identifier: GPL-3.0-or-later
//! PLAN-V1 V1-2a: the two one-sided tests (TOST) for equivalence of two
//! arms, as a Welch 90% confidence interval on the difference of mean
//! ln(fps), the launch as the unit. Pure computation (no I/O); every
//! degenerate input gives `None` (fail closed).
//!
//! - d = mean(ln b) − mean(ln a); se = √(s²ₐ/nₐ + s²ᵦ/nᵦ) (sample variances);
//! - Welch–Satterthwaite df = (s²ₐ/nₐ + s²ᵦ/nᵦ)² / ((s²ₐ/nₐ)²/(nₐ−1) + (s²ᵦ/nᵦ)²/(nᵦ−1));
//! - t = `tdist::t_quantile(0.95, df)`; CI90 = d ± t·se.
//!
//! Equivalence within a relative margin m holds iff the whole interval, as
//! a ratio, lies inside (−m, +m): (e^lo − 1) > −m and (e^hi − 1) < +m.

use crate::tdist::t_quantile;

/// A defined Welch interval on ln(fps): B (arm 1) relative to A (arm 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tost {
    /// mean(ln b) − mean(ln a).
    pub d: f64,
    pub se: f64,
    pub df: f64,
    /// The 0.95 quantile of Student t at `df`.
    pub t: f64,
    /// d − t·se and d + t·se.
    pub lo: f64,
    pub hi: f64,
}

/// Mean and sample variance of ln(x); `None` below two values or for a
/// value that is not finite or not > 0.
fn ln_stats(x: &[f64]) -> Option<(f64, f64, f64)> {
    if x.len() < 2 || x.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    let l: Vec<f64> = x.iter().map(|v| v.ln()).collect();
    let n = l.len() as f64;
    let m = l.iter().sum::<f64>() / n;
    let var = l.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1.0);
    Some((n, m, var))
}

/// The Welch 90% interval of mean(ln b) − mean(ln a), with `a` the launch
/// fps of arm A and `b` those of arm B. `None` (fail closed) when either arm
/// has fewer than two values, any value is not finite or ≤ 0, or se or df is
/// not finite or is 0 (both arms without variance included).
pub fn welch_ci90_ln(a: &[f64], b: &[f64]) -> Option<Tost> {
    let (na, ma, va) = ln_stats(a)?;
    let (nb, mb, vb) = ln_stats(b)?;
    let (qa, qb) = (va / na, vb / nb);
    let se = (qa + qb).sqrt();
    let df = (qa + qb).powi(2) / (qa.powi(2) / (na - 1.0) + qb.powi(2) / (nb - 1.0));
    if !se.is_finite() || se == 0.0 || !df.is_finite() || df == 0.0 {
        return None;
    }
    let t = t_quantile(0.95, df)?;
    let d = mb - ma;
    let (lo, hi) = (d - t * se, d + t * se);
    (lo.is_finite() && hi.is_finite()).then_some(Tost { d, se, df, t, lo, hi })
}

/// Equivalence within the relative margin `m` (0.02 = ±2%): the interval,
/// as a ratio, lies strictly inside (−m, +m).
pub fn equivalent(t: &Tost, m: f64) -> bool {
    (t.lo.exp() - 1.0) > -m && (t.hi.exp() - 1.0) < m
}
