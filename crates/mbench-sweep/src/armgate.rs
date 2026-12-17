// SPDX-License-Identifier: GPL-3.0-or-later
//! The sweep arm gate (PLAN-V1 V1-1G; replaces V1-1's fail-closed stub).
//!
//! [`arm_gate_check`] runs the V1-P arm gate (`vh state` in library form,
//! against the compiled-in test root and the embedded test-copy pins) for
//! the closed arm `sweep`: verdict `CLEAN` only (SECV11-D1-4), clauses
//! (b)-(e) as arm `none`, clause (f) with `OptiScaler.ini` in the compiled
//! masked form. [`capture_gate_check`] runs it for arm `none` (whole-file
//! (f)) for `sweep pins-capture`. Both take no argument: the root, the pins
//! and the mask are compiled in; no flag, env or file selects others.
//!
//! [`decide`] maps a gate result to the runner's decision; production and
//! tests go through it. Refusals carry clause letters and codes only, never
//! a file name or path (SECV11-12, G-A9).
//!
//! The production entry points (`runner::run`, `runner::resume`) take no
//! gate argument. A non-production gate reaches the library only through
//! the injection seam below, which exists only under `cfg(test)` or the
//! `testkit` feature (SECV11-D1-1, A10a).

use crate::{codes, paths, Refusal, Res};
use mbench_vicehook::record::TrustTier;
use mbench_vicehook::state::{self, Arm, ArmGate, GateResult, VhEnv};

/// The sweep arm gate: the V1-P gate for arm `sweep` on the test copy.
pub fn arm_gate_check() -> Res<()> {
    evaluate(Arm::Sweep)
}

/// The capture gate: the V1-P gate for arm `none` (whole-file (f)) on the
/// test copy, so the config baseline and the V1-P pin come from one file
/// state (Q-SECV11-3).
pub fn capture_gate_check() -> Res<()> {
    evaluate(Arm::None)
}

fn evaluate(arm: Arm) -> Res<()> {
    let cfg = paths::configured()?;
    let root = state::check_package(&cfg.bench_root).map_err(|e| Refusal::new(codes::ARM_GATE_REFUSED, format!("the test root is not a valid package ({})", e.code())))?;
    let r = state::state_with_embedded_gate(&root, &VhEnv::from_process(), &mbench_vicehook::Pin::VICEHOOK, None, arm);
    decide_for(&r.arm_gate, arm)
}

/// The runner's decision for a gate result: `PROCEED` with arm `sweep` →
/// `Ok`; anything else (`NOT_EVALUATED`, a refusal, another arm, an
/// inconsistent result) → `ARM_GATE_REFUSED`.
pub fn decide(g: &ArmGate) -> Res<()> {
    decide_for(g, Arm::Sweep)
}

/// [`decide`] for an expected arm (`capture_gate_check` expects `none`).
///
/// S-TESTER rule 10 (the sweep stays compiled-only): only tier `pinned`
/// passes, for both arms. A `recorded` copy (path B, possible for arm
/// `none`) or a result without a tier refuses, so `sweep pins-capture`
/// never accepts a consented recorded copy.
pub fn decide_for(g: &ArmGate, want: Arm) -> Res<()> {
    let pinned = g.trust_tier == Some(TrustTier::Pinned);
    if pinned && g.result == GateResult::Proceed && g.arm == Some(want) && g.failed_clauses.is_empty() && g.failed_clause.is_none() {
        return Ok(());
    }
    let mut d = match (g.result, g.arm) {
        (GateResult::NotEvaluated, _) | (_, None) => "the gate was not evaluated".to_string(),
        (_, Some(a)) if a != want => "the gate was evaluated for another arm".to_string(),
        (GateResult::Proceed, _) if !pinned => "the copy is not the pinned copy (the sweep accepts tier pinned only)".to_string(),
        _ if g.failed_clauses.is_empty() => "the gate result is inconsistent".to_string(),
        _ => format!("failed clause {}", g.failed_clauses.join(", ")),
    };
    if !g.codes.is_empty() {
        d.push_str(&format!(" ({})", g.codes.join(", ")));
    }
    Err(Refusal::new(codes::ARM_GATE_REFUSED, d))
}

/// The injection seam: a non-production gate (tests only). Fixture tests
/// run the real `state_with_gate` over a fake root and feed [`decide`].
#[cfg(any(test, feature = "testkit"))]
pub type ArmGateSeam<'a> = Box<dyn Fn() -> Res<()> + 'a>;
