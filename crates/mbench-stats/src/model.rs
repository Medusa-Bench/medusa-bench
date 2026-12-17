// SPDX-License-Identifier: GPL-3.0-or-later
//! Formulas 2-4: one launch-level model on `y = ln(rfps)`.
//!
//! - Single configuration: mean, s, df = N − 1, CI95 on the geometric mean.
//! - Comparison: OLS `y = μ + δ·[arm=B] + Σ β_j·[block=j]` (lowest block id is
//!   the reference), df = N − blocks − 1, SE(δ) from `s²·[(XᵀX)⁻¹]_δδ`,
//!   effect, CI and the realised MDE (α = 0.05 two-sided, power 0.80).
//! - Claim rule: a direction only when the CI excludes 0 and |E| ≥ max(2, MDE).

use crate::reason::Code;
use crate::tdist::t_quantile;
use serde::{Deserialize, Serialize};

/// s or SE at or below this gives ZERO_VARIANCE (SEC-F8).
pub const ZERO_VAR: f64 = 1e-12;
/// The smallest effect (%) ever claimed.
pub const MIN_CLAIM_PCT: f64 = 2.0;
/// Most distinct blocks in one comparison (p = blocks + 1 ≤ 34).
pub const MAX_BLOCKS: usize = 33;

/// One arm's measured launches over one scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ArmStat {
    pub n: u32,
    /// Geometric mean of rfps.
    pub gm: f64,
    /// `exp(ȳ ± t(0.975, df)·s/√N)`; `None` for N = 1 or zero variance.
    pub ci95: Option<(f64, f64)>,
    pub df: Option<u32>,
    /// `s` of ln(rfps), reported as cv %.
    pub cv_pct: Option<f64>,
    /// SINGLE_LAUNCH, ZERO_VARIANCE.
    pub codes: Vec<Code>,
}

/// Formula 2. `None` for an empty slice.
pub fn single_arm(rfps: &[f64]) -> Option<ArmStat> {
    if rfps.is_empty() {
        return None;
    }
    let n = rfps.len();
    let y: Vec<f64> = rfps.iter().map(|r| r.ln()).collect();
    let mean = y.iter().fold(0.0, |a, b| a + b) / n as f64;
    let gm = mean.exp();
    if n == 1 {
        return Some(ArmStat { n: 1, gm, ci95: None, df: None, cv_pct: None, codes: vec![Code::SingleLaunch] });
    }
    let df = n - 1;
    let s = (y.iter().map(|v| (v - mean) * (v - mean)).fold(0.0, |a, b| a + b) / df as f64).sqrt();
    if s <= ZERO_VAR {
        return Some(ArmStat { n: n as u32, gm, ci95: None, df: Some(df as u32), cv_pct: Some(0.0), codes: vec![Code::ZeroVariance] });
    }
    let t = t_quantile(0.975, df as f64)?;
    let h = t * s / (n as f64).sqrt();
    Some(ArmStat { n: n as u32, gm, ci95: Some(((mean - h).exp(), (mean + h).exp())), df: Some(df as u32), cv_pct: Some(100.0 * s), codes: Vec::new() })
}

/// One measured launch in a comparison.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obs {
    pub rfps: f64,
    pub arm_b: bool,
    pub block: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Claim {
    BFaster,
    BSlower,
    NoDifference,
    NotCompared,
}

/// Formula 3 result.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub n: u32,
    pub blocks: u32,
    /// `N − blocks − 1` (may be < 1).
    pub df: i64,
    pub delta: Option<f64>,
    pub se: Option<f64>,
    pub s: Option<f64>,
    /// `100·(e^δ − 1)`.
    pub effect_pct: Option<f64>,
    pub ci95_pct: Option<(f64, f64)>,
    pub mde_pct: Option<f64>,
    /// DESIGN_SINGULAR, DF_TOO_SMALL, ZERO_VARIANCE.
    pub codes: Vec<Code>,
}

/// Realised MDE (%) for a given SE and df: `100·(e^{(t(.975) + t(.80))·SE} − 1)`.
pub fn mde_pct(se: f64, df: u32) -> Option<f64> {
    let t = t_quantile(0.975, f64::from(df))? + t_quantile(0.80, f64::from(df))?;
    Some(100.0 * ((t * se).exp() - 1.0))
}

/// Invert a symmetric p×p matrix by Gauss-Jordan with partial pivoting.
/// `None` when singular.
fn invert(mut a: Vec<Vec<f64>>) -> Option<Vec<Vec<f64>>> {
    let p = a.len();
    let scale = (0..p).map(|i| a[i][i].abs()).fold(0.0, f64::max).max(1.0);
    let mut inv: Vec<Vec<f64>> = (0..p).map(|i| (0..p).map(|j| if i == j { 1.0 } else { 0.0 }).collect()).collect();
    for c in 0..p {
        let piv = (c..p).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[piv][c].abs() <= 1e-9 * scale {
            return None;
        }
        a.swap(c, piv);
        inv.swap(c, piv);
        let d = a[c][c];
        for j in 0..p {
            a[c][j] /= d;
            inv[c][j] /= d;
        }
        for r in 0..p {
            if r != c {
                let f = a[r][c];
                if f != 0.0 {
                    for j in 0..p {
                        a[r][j] -= f * a[c][j];
                        inv[r][j] -= f * inv[c][j];
                    }
                }
            }
        }
    }
    Some(inv)
}

/// Formula 3 over measured launches of arms A and B.
pub fn compare(obs: &[Obs]) -> Comparison {
    let mut blocks: Vec<u32> = obs.iter().map(|o| o.block).collect();
    blocks.sort_unstable();
    blocks.dedup();
    let n = obs.len();
    let df = n as i64 - blocks.len() as i64 - 1;
    let mut out = Comparison { n: n as u32, blocks: blocks.len() as u32, df, delta: None, se: None, s: None, effect_pct: None, ci95_pct: None, mde_pct: None, codes: Vec::new() };
    if blocks.is_empty() || blocks.len() > MAX_BLOCKS {
        out.codes.push(Code::DesignSingular);
        return out;
    }
    // Columns: intercept, arm B, one dummy per non-reference block.
    let p = 1 + blocks.len();
    let row = |o: &Obs| -> Vec<f64> {
        let mut x = vec![0.0; p];
        x[0] = 1.0;
        x[1] = if o.arm_b { 1.0 } else { 0.0 };
        if let Some(j) = blocks.iter().position(|&b| b == o.block) {
            if j > 0 {
                x[1 + j] = 1.0;
            }
        }
        x
    };
    let mut xtx = vec![vec![0.0; p]; p];
    let mut xty = vec![0.0; p];
    for o in obs {
        let x = row(o);
        let y = o.rfps.ln();
        for i in 0..p {
            xty[i] += x[i] * y;
            for j in 0..p {
                xtx[i][j] += x[i] * x[j];
            }
        }
    }
    let Some(inv) = invert(xtx) else {
        out.codes.push(Code::DesignSingular);
        return out;
    };
    let beta: Vec<f64> = (0..p).map(|i| (0..p).map(|j| inv[i][j] * xty[j]).fold(0.0, |a, b| a + b)).collect();
    let delta = beta[1];
    out.delta = Some(delta);
    out.effect_pct = Some(100.0 * (delta.exp() - 1.0));
    if df < 1 {
        out.codes.push(Code::DfTooSmall);
        return out;
    }
    let rss = obs
        .iter()
        .map(|o| {
            let x = row(o);
            let fit = (0..p).map(|i| x[i] * beta[i]).fold(0.0, |a, b| a + b);
            let r = o.rfps.ln() - fit;
            r * r
        })
        .fold(0.0, |a, b| a + b);
    let s2 = rss / df as f64;
    let se = (s2 * inv[1][1]).sqrt();
    out.s = Some(s2.sqrt());
    out.se = Some(se);
    if se <= ZERO_VAR || s2.sqrt() <= ZERO_VAR {
        out.codes.push(Code::ZeroVariance);
        return out;
    }
    let dfu = df as u32;
    if let Some(t) = t_quantile(0.975, f64::from(dfu)) {
        out.ci95_pct = Some((100.0 * ((delta - t * se).exp() - 1.0), 100.0 * ((delta + t * se).exp() - 1.0)));
    }
    out.mde_pct = mde_pct(se, dfu);
    out
}

/// Formula 4. `suppressed`: either arm carries an H or S reason, CAPPED, or
/// FG_UNMEASURED with FG configured on.
pub fn claim(c: &Comparison, suppressed: bool) -> Claim {
    if suppressed {
        return Claim::NotCompared;
    }
    let (Some(e), Some((lo, hi)), Some(mde)) = (c.effect_pct, c.ci95_pct, c.mde_pct) else {
        return Claim::NotCompared;
    };
    let excludes_zero = lo > 0.0 || hi < 0.0;
    if excludes_zero && e.abs() >= MIN_CLAIM_PCT.max(mde) {
        if e > 0.0 {
            Claim::BFaster
        } else {
            Claim::BSlower
        }
    } else {
        Claim::NoDifference
    }
}
