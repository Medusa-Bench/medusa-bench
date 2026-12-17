// SPDX-License-Identifier: GPL-3.0-or-later
//! The comparison table (body §3, §6, SECV11-5) and the outputs
//! `table.json`, `report.html` and the one-line `status.txt`
//! (SECV11-12): built from typed fields only (arm ids, counts, numbers,
//! codes), never from `summary.json` or log text; all three pass the
//! privacy needle scan before promote and fail closed on a hit.
//!
//! V1-1F.1 (`mbench-sweep-table/3`): `mean_fps` is `mean_meter_fps`; rows
//! add the FG sources and flags and, with PresentMon, the rendered and
//! displayed means; the table adds `presentmon` and the rendered-fps
//! comparisons. Without PresentMon every value, label, limitation and the
//! HTML are V1-1F.0's.
//!
//! V1-2a (`mbench-sweep-table/4`, overhead specs only): the table adds the
//! `overhead` object ([`overhead_verdict`]: TOST on ln meter fps over the
//! valid measured launches, A = plain, B = hooked dormant) and the page one
//! section with its published line. Every other table, page and status line
//! is byte-identical to `/3`.
//!
//! V1-2b: the verdict of a `host_idle` pair ([`overhead_verdict_for`]) names
//! "ViceHook host idle vs plain" and its table adds `overhead.variant`; a
//! `hooked_dormant` table stays byte-identical to V1-2a's.

use crate::measure::Facts;
use crate::plan::Slot;
use crate::spec::OverheadArm;
use crate::{codes, refuse, Refusal, Res};
use mbench_core::privacy::Needles;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const TABLE_SCHEMA: &str = "mbench-sweep-table/3";
/// V1-2a: the schema of a table with the `overhead` object.
pub const TABLE_SCHEMA_OVERHEAD: &str = "mbench-sweep-table/4";

/// One measured launch result (the valid attempt of a measured slot).
#[derive(Debug, Clone)]
pub struct Measured {
    pub slot: Slot,
    pub facts: Facts,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ArmRow {
    pub id: String,
    pub launches: usize,
    /// The mean larp meter fps (V1-1F.1: renamed from `mean_fps`; same value).
    pub mean_meter_fps: Option<f64>,
    pub capped: bool,
    /// "≥" when any launch of the arm was capped (the number is a floor).
    pub display: String,
    /// Frame-generation mode of the arm's measured launches: `off`, `on`,
    /// `unknown`, or `mixed` when they differ (V1-1F.0; V1-1F.1: of the
    /// combined per-launch mode).
    pub fg_mode: &'static str,
    /// V1-1F.1: the distinct FG sources of the measured launches, sorted.
    pub fg_sources: Vec<&'static str>,
    /// V1-1F.1: the distinct FG row flags, sorted.
    pub fg_flags: Vec<&'static str>,
    /// V1-1F.1: measured launches with a PresentMon rendered fps.
    pub pm_launches: usize,
    /// V1-1F.1: only with PresentMon and every measured launch counted.
    pub mean_rendered_fps: Option<f64>,
    pub mean_displayed_fps: Option<f64>,
    /// V1-1F.1: the launches' common meter basis, else `unknown`.
    pub meter_basis: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Comparison {
    pub variant: String,
    /// Rounds with a valid V and both adjacent A launches.
    pub rounds: usize,
    pub ratio_pct: Option<f64>,
    pub ci_low_pct: Option<f64>,
    pub ci_high_pct: Option<f64>,
    pub vacuous: bool,
    /// `different`, `no_difference`, `insufficient` or `vacuous`.
    pub verdict: &'static str,
    pub display: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Table {
    pub schema: &'static str,
    pub frame_cap: u32,
    pub proven_ceiling: u32,
    /// The fps the cap check uses: `meter_fps`, or (V1-1F.1, PresentMon on)
    /// `meter_fps,rendered_fps`. Displayed fps is never cap-checked.
    pub cap_applies_to: &'static str,
    /// V1-1F.1: the sweep captured PresentMon on every measured launch.
    pub presentmon: bool,
    pub arms: Vec<ArmRow>,
    pub comparisons: Vec<Comparison>,
    /// V1-1F.1: the same A/B/A comparisons over PresentMon rendered fps
    /// (only with PresentMon).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_comparisons: Option<Vec<Comparison>>,
    /// A-vs-A spread: coefficient of variation of the A launches, percent.
    pub a_spread_pct: Option<f64>,
    pub limitations: Vec<&'static str>,
    /// V1-2a: the overhead gate's verdict (overhead specs only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overhead: Option<OverheadVerdict>,
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Build the table from the measured launches (sequence order), without
/// PresentMon: `build_pm(.., false, ..)`.
pub fn build(arm_ids: &[String], frame_cap: u32, measured: &[Measured]) -> Table {
    build_pm(arm_ids, frame_cap, false, measured)
}

/// The sorted distinct values.
fn distinct(mut v: Vec<&'static str>) -> Vec<&'static str> {
    v.sort_unstable();
    v.dedup();
    v
}

/// The A/B/A comparisons of every variant against A over `fps` (a launch
/// without that number is skipped). Meter and rendered share this loop.
fn comparisons_of(arm_ids: &[String], measured: &[Measured], fps: impl Fn(&Facts) -> Option<f64>) -> Vec<Comparison> {
    let mut comparisons = Vec::new();
    for (v, vid) in arm_ids.iter().enumerate().skip(1) {
        let mut logs = Vec::new();
        let mut vacuous = false;
        for (k, m) in measured.iter().enumerate() {
            if m.slot.arm != v {
                continue;
            }
            let prev = measured[..k].iter().rev().find(|x| x.slot.arm == 0);
            let next = measured[k + 1..].iter().find(|x| x.slot.arm == 0);
            let (Some(p), Some(n), Some(fv)) = (prev, next, fps(&m.facts)) else { continue };
            let (Some(fp), Some(fne)) = (fps(&p.facts), fps(&n.facts)) else { continue };
            // SECV11-5: vacuous if the variant or either adjacent A is
            // capped, or their effective caps differ.
            if m.facts.capped || p.facts.capped || n.facts.capped || m.facts.effective_cap != p.facts.effective_cap || m.facts.effective_cap != n.facts.effective_cap {
                vacuous = true;
            }
            logs.push((fv / ((fp + fne) / 2.0)).ln());
        }
        let n = logs.len();
        let (mut ratio, mut lo, mut hi, mut verdict) = (None, None, None, "insufficient");
        if let Some(mu) = mean(&logs) {
            ratio = Some(r2((mu.exp() - 1.0) * 100.0));
            if n >= 2 {
                let var = logs.iter().map(|x| (x - mu).powi(2)).sum::<f64>() / (n - 1) as f64;
                let se = (var / n as f64).sqrt();
                if let Some(t) = mbench_stats::tdist::t_quantile(0.975, (n - 1) as f64) {
                    let (a, b) = (mu - t * se, mu + t * se);
                    lo = Some(r2((a.exp() - 1.0) * 100.0));
                    hi = Some(r2((b.exp() - 1.0) * 100.0));
                    verdict = if a > 0.0 || b < 0.0 { "different" } else { "no_difference" };
                }
            }
        }
        if vacuous {
            verdict = "vacuous";
        }
        let display = match ratio {
            Some(r) if vacuous => format!("≥ {r:+.2}% (vacuous)"),
            Some(r) => format!("{r:+.2}%"),
            None => "n/a".into(),
        };
        comparisons.push(Comparison { variant: vid.clone(), rounds: n, ratio_pct: ratio, ci_low_pct: lo, ci_high_pct: hi, vacuous, verdict, display });
    }
    comparisons
}

/// L4 without PresentMon (V1-1F.0's text).
pub const L4_NO_PM: &str = "frame generation is on or unknown for at least one row: larp's meter fps there may count generated frames, and rendered fps is unknown (sweeps run no PresentMon)";
/// L4 with PresentMon (V1-1F.1 rewording; same text up to the colon).
pub const L4_PM: &str = "frame generation is on or unknown for at least one row: larp's meter fps there may count generated frames; rendered fps is shown only for arms whose every measured launch has a counting PresentMon capture";
/// L7 (V1-1F.1, PresentMon on; always last).
pub const L7_PM: &str = "with PresentMon on, the frame cap is also checked against PresentMon rendered fps where captured; displayed fps is never cap-checked, and what the in-game cap limits under frame generation is not established";

/// Build the table from the measured launches (sequence order); `presentmon`
/// is the spec's sweep-level switch (V1-1F.1).
pub fn build_pm(arm_ids: &[String], frame_cap: u32, presentmon: bool, measured: &[Measured]) -> Table {
    let mut arms = Vec::new();
    for (i, id) in arm_ids.iter().enumerate() {
        let ls: Vec<&Measured> = measured.iter().filter(|m| m.slot.arm == i).collect();
        let fps: Vec<f64> = ls.iter().filter_map(|m| m.facts.fps).collect();
        let capped = ls.iter().any(|m| m.facts.capped);
        let mf = mean(&fps).map(r2);
        let fg_mode = match ls.split_first() {
            None => "unknown",
            Some((first, rest)) if rest.iter().all(|m| m.facts.fg == first.facts.fg) => first.facts.fg.as_str(),
            Some(_) => "mixed",
        };
        // Some only with PresentMon, at least one launch, and every launch counted.
        let all = |get: fn(&Facts) -> Option<f64>| -> Option<f64> {
            if !presentmon || ls.is_empty() {
                return None;
            }
            let v: Option<Vec<f64>> = ls.iter().map(|m| get(&m.facts)).collect();
            v.and_then(|v| mean(&v)).map(r2)
        };
        let mean_rendered_fps = all(|f| f.rendered_fps);
        let mean_displayed_fps = all(|f| f.displayed_fps);
        let pre = if capped { "≥" } else { "" };
        let display = match (mean_rendered_fps, mean_displayed_fps, mf) {
            (Some(r), Some(d), _) => format!("{pre}{r:.2} rendered / {d:.2} displayed (PresentMon)"),
            (_, _, Some(f)) if fg_mode == "off" => format!("{pre}{f:.2}"),
            (_, _, Some(f)) => format!("{pre}{f:.2} meter fps (displayed incl. generated; rendered unknown)"),
            (_, _, None) => "n/a".into(),
        };
        let meter_basis = match ls.split_first() {
            Some((first, rest)) if rest.iter().all(|m| m.facts.meter_basis == first.facts.meter_basis) => first.facts.meter_basis.as_str(),
            _ => "unknown",
        };
        arms.push(ArmRow {
            id: id.clone(),
            launches: ls.len(),
            mean_meter_fps: mf,
            capped,
            display,
            fg_mode,
            fg_sources: distinct(ls.iter().map(|m| m.facts.fg_source.as_str()).collect()),
            fg_flags: distinct(ls.iter().filter_map(|m| m.facts.fg_flag).collect()),
            pm_launches: ls.iter().filter(|m| m.facts.rendered_fps.is_some()).count(),
            mean_rendered_fps,
            mean_displayed_fps,
            meter_basis,
        });
    }
    let comparisons = comparisons_of(arm_ids, measured, |f| f.fps);
    let rendered_comparisons = presentmon.then(|| comparisons_of(arm_ids, measured, |f| f.rendered_fps));
    let a: Vec<f64> = measured.iter().filter(|m| m.slot.arm == 0).filter_map(|m| m.facts.fps).collect();
    let a_spread_pct = mean(&a).filter(|_| a.len() >= 2).map(|mu| {
        let sd = (a.iter().map(|x| (x - mu).powi(2)).sum::<f64>() / (a.len() - 1) as f64).sqrt();
        r2(sd / mu * 100.0)
    });
    let mut limitations = vec![
        "T0 sweeps measure the post-load view reached by the fixed script; identical in all arms",
        "T0 sweeps on this PC are vacuous whenever a row reaches 60",
        "canaries show a value was loaded and set, not a measured effect",
    ];
    if arms.iter().any(|a| a.fg_mode != "off") {
        limitations.push(if presentmon { L4_PM } else { L4_NO_PM });
        limitations.push("the frame cap is checked against larp's meter fps; what the in-game cap limits under frame generation is not established");
    }
    if arms.iter().any(|a| a.fg_mode != arms[0].fg_mode) {
        limitations.push("the frame-generation mode differs between arms, so a comparison may mix rendered and generated frames");
    }
    if presentmon {
        limitations.push(L7_PM);
    }
    Table {
        schema: TABLE_SCHEMA,
        frame_cap,
        proven_ceiling: crate::measure::PROVEN_CEILING,
        cap_applies_to: if presentmon { "meter_fps,rendered_fps" } else { "meter_fps" },
        presentmon,
        arms,
        comparisons,
        rendered_comparisons,
        a_spread_pct,
        limitations,
        overhead: None,
    }
}

// ---------------------------------------------------------------- V1-2a

pub const EQUIVALENT: &str = "EQUIVALENT";
pub const NOT_EQUIVALENT: &str = "NOT_EQUIVALENT";
pub const GATE_VACUOUS: &str = "GATE_VACUOUS";
pub const GATE_INVALID: &str = "GATE_INVALID";
pub const INSUFFICIENT: &str = "INSUFFICIENT";
/// Reasons: a measured launch was capped; the effective caps differ.
pub const CAPPED: &str = "CAPPED";
pub const CAP_DIFFERS: &str = "CAP_DIFFERS";
/// The A and B launches do not all share one frame-generation mode.
pub const FG_DIFFERS: &str = "FG_DIFFERS";
/// CPU-bound: a launch without a GPU busy share, or one at or above 95%.
pub const GPU_BUSY_UNKNOWN: &str = "GPU_BUSY_UNKNOWN";
pub const GPU_BOUND: &str = "GPU_BOUND";
/// Fewer than N (4 smoke, 8 certificate) valid measured launches in an arm.
pub const TOO_FEW_LAUNCHES: &str = "TOO_FEW_LAUNCHES";
/// The Welch interval is undefined (fail closed).
pub const TOST_UNDEFINED: &str = "TOST_UNDEFINED";
/// A CPU-bound launch must show GPU busy below this (percent).
pub const GPU_BUSY_CPU_BOUND_MAX: f64 = 95.0;

/// V1-2b: the comparison is not a valid overhead pair (the variant arm is
/// `plain`; unreachable after spec rule O2). Always `GATE_INVALID`.
pub const ARM_INVALID: &str = "ARM_INVALID";

/// The overhead gate's verdict (`table.json` `overhead`, schema `/4`).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OverheadVerdict {
    pub bound: &'static str,
    pub grade: &'static str,
    /// V1-2b: the variant arm's `overhead_arm` value. Not serialized when it
    /// is `hooked_dormant`, so every V1-2a table is byte-identical: a reader
    /// of `mbench-sweep-table/4` takes a missing `variant` key as
    /// `hooked_dormant`, and must branch on it before labelling the arm
    /// (SECV12b-r2-3).
    #[serde(skip_serializing_if = "is_hooked_dormant")]
    pub variant: &'static str,
    pub margin_pct: f64,
    pub frame_cap: u32,
    pub proven_ceiling: u32,
    pub n_plain: usize,
    /// The variant arm's valid measured launches: the hooked dormant arm's
    /// (arm C) in a `hooked_dormant` table, the ViceHook host-idle arm's
    /// (arm B) in a `host_idle` table (`variant`); the name is V1-2a's and is
    /// kept so V1-2a tables stay byte-identical (SECV12b-r2-3).
    pub n_hooked: usize,
    pub ratio_pct: Option<f64>,
    pub ci90_low_pct: Option<f64>,
    pub ci90_high_pct: Option<f64>,
    pub gpu_busy_max_pct: Option<f64>,
    pub result: &'static str,
    pub reasons: Vec<&'static str>,
    pub published_line: String,
}

/// The pure verdict over the valid measured launches (arm 0 = A plain, arm
/// 1 = B hooked dormant), in order: `GATE_VACUOUS` (a capped launch, or the
/// effective caps differ), `GATE_INVALID` (FG modes differ; CPU-bound: a
/// GPU busy share unknown or ≥ 95%), `INSUFFICIENT` (fewer than N launches
/// in an arm, or Welch undefined), else `EQUIVALENT` / `NOT_EQUIVALENT`.
/// Ratio and CI are shown whenever Welch is defined.
pub fn overhead_verdict(ov: crate::spec::Overhead, frame_cap: u32, measured: &[Measured]) -> OverheadVerdict {
    overhead_verdict_for(ov, OverheadArm::HookedDormant, frame_cap, measured)
}

/// `serde` skip test of [`OverheadVerdict::variant`].
fn is_hooked_dormant(v: &&'static str) -> bool {
    *v == OverheadArm::HookedDormant.as_str()
}

/// V1-2b: [`overhead_verdict`] for the pair "`variant` vs plain" (arm 1 =
/// `variant`). The published line names the comparison from `variant`
/// (`hooked_dormant`: V1-2a's line byte for byte; `host_idle`: "ViceHook
/// host idle vs plain"). A `plain` variant (unreachable after O2) is
/// `GATE_INVALID` with `ARM_INVALID`, ahead of every other rule.
pub fn overhead_verdict_for(ov: crate::spec::Overhead, variant: OverheadArm, frame_cap: u32, measured: &[Measured]) -> OverheadVerdict {
    let phrase = match variant {
        OverheadArm::HookedDormant => "hooked dormant vs plain (mods loader off)",
        OverheadArm::HostIdle => "ViceHook host idle vs plain (mods loader off)",
        OverheadArm::Plain => "plain vs plain",
    };
    let ls: Vec<&Measured> = measured.iter().filter(|m| m.slot.arm <= 1 && !m.slot.warmup).collect();
    let fps = |arm: usize| -> Vec<f64> { ls.iter().filter(|m| m.slot.arm == arm).map(|m| m.facts.fps.unwrap_or(f64::NAN)).collect() };
    let (a, b) = (fps(0), fps(1));
    let w = mbench_stats::tost::welch_ci90_ln(&a, &b);
    let m = ov.grade.margin();
    let n_min = ov.grade.min_launches() as usize;
    let mut reasons: Vec<&'static str> = Vec::new();
    let result;
    let capped = ls.iter().any(|x| x.facts.capped);
    let caps_differ = ls.split_first().is_some_and(|(f, rest)| rest.iter().any(|x| x.facts.effective_cap != f.facts.effective_cap));
    if variant == OverheadArm::Plain {
        reasons.push(ARM_INVALID);
        result = GATE_INVALID;
    } else if capped || caps_differ {
        if capped {
            reasons.push(CAPPED);
        }
        if caps_differ {
            reasons.push(CAP_DIFFERS);
        }
        result = GATE_VACUOUS;
    } else {
        let fg_differs = ls.split_first().is_some_and(|(f, rest)| rest.iter().any(|x| x.facts.fg != f.facts.fg));
        if fg_differs {
            reasons.push(FG_DIFFERS);
        }
        if ov.bound == crate::spec::Bound::Cpu {
            if ls.iter().any(|x| x.facts.gpu_busy_pct.is_none()) {
                reasons.push(GPU_BUSY_UNKNOWN);
            }
            if ls.iter().any(|x| x.facts.gpu_busy_pct.is_some_and(|g| g >= GPU_BUSY_CPU_BOUND_MAX)) {
                reasons.push(GPU_BOUND);
            }
        }
        if !reasons.is_empty() {
            result = GATE_INVALID;
        } else if a.len() < n_min || b.len() < n_min {
            reasons.push(TOO_FEW_LAUNCHES);
            if w.is_none() {
                reasons.push(TOST_UNDEFINED);
            }
            result = INSUFFICIENT;
        } else {
            match &w {
                None => {
                    reasons.push(TOST_UNDEFINED);
                    result = INSUFFICIENT;
                }
                Some(t) if mbench_stats::tost::equivalent(t, m) => result = EQUIVALENT,
                Some(_) => result = NOT_EQUIVALENT,
            }
        }
    }
    // `+ 0.0` turns a rounded -0.0 into 0.0 (no "-0.00" in the line).
    let pct = |x: f64| r2((x.exp() - 1.0) * 100.0) + 0.0;
    let (ratio_pct, ci90_low_pct, ci90_high_pct) = match &w {
        Some(t) => (Some(pct(t.d)), Some(pct(t.lo)), Some(pct(t.hi))),
        None => (None, None, None),
    };
    let gpu_busy_max_pct = ls.iter().filter_map(|x| x.facts.gpu_busy_pct).fold(None, |acc: Option<f64>, g| Some(acc.map_or(g, |a| a.max(g)))).map(r2);
    let margin_pct = r2(m * 100.0);
    let wording = match result {
        EQUIVALENT => format!("equivalent within ±{margin_pct}%"),
        NOT_EQUIVALENT => format!("not shown equivalent within ±{margin_pct}%"),
        GATE_VACUOUS => "vacuous (capped)".to_string(),
        GATE_INVALID => format!("invalid ({})", reasons.join(", ")),
        _ => "insufficient launches".to_string(),
    };
    let num = |v: Option<f64>| v.map_or_else(|| "n/a".to_string(), |x| format!("{x:+.2}"));
    let ratio = ratio_pct.map_or_else(|| "n/a".to_string(), |x| format!("{x:+.2}%"));
    let published_line = format!(
        "mbench overhead ({}, {}-bound, frame cap {frame_cap}): {phrase} {ratio} [{}, {}] (90% CI, {}+{} launches): {wording}",
        ov.grade.as_str(),
        ov.bound.as_str(),
        num(ci90_low_pct),
        num(ci90_high_pct),
        b.len(),
        a.len()
    );
    OverheadVerdict {
        bound: ov.bound.as_str(),
        grade: ov.grade.as_str(),
        variant: variant.as_str(),
        margin_pct,
        frame_cap,
        proven_ceiling: crate::measure::PROVEN_CEILING,
        n_plain: a.len(),
        n_hooked: b.len(),
        ratio_pct,
        ci90_low_pct,
        ci90_high_pct,
        gpu_busy_max_pct,
        result,
        reasons,
        published_line,
    }
}

/// V1-2a: [`build_pm`] plus the overhead verdict, schema `/4`
/// (`build_overhead_for(.., HookedDormant, ..)`).
pub fn build_overhead(arm_ids: &[String], frame_cap: u32, presentmon: bool, ov: crate::spec::Overhead, measured: &[Measured]) -> Table {
    build_overhead_for(arm_ids, frame_cap, presentmon, ov, OverheadArm::HookedDormant, measured)
}

/// V1-2b: [`build_pm`] plus [`overhead_verdict_for`] of `variant`, schema `/4`.
pub fn build_overhead_for(arm_ids: &[String], frame_cap: u32, presentmon: bool, ov: crate::spec::Overhead, variant: OverheadArm, measured: &[Measured]) -> Table {
    let mut t = build_pm(arm_ids, frame_cap, presentmon, measured);
    t.schema = TABLE_SCHEMA_OVERHEAD;
    t.overhead = Some(overhead_verdict_for(ov, variant, frame_cap, measured));
    t
}

/// The one-line status (codes and counts only).
pub fn status_line(state: &str, launches: usize, failed: usize, codes_: &[&str]) -> String {
    let mut c: Vec<&str> = codes_.to_vec();
    c.sort_unstable();
    c.dedup();
    format!("SWEEP {state} launches={launches} failed={failed} codes={}\n", if c.is_empty() { "none".to_string() } else { c.join(",") })
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The comparison table rows (`variant vs A` layout).
fn comparison_rows(h: &mut String, cs: &[Comparison]) {
    for c in cs {
        let ci = match (c.ci_low_pct, c.ci_high_pct) {
            (Some(a), Some(b)) => format!("{a:+.2}% .. {b:+.2}%"),
            _ => "n/a".into(),
        };
        h.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n", esc(&c.variant), c.rounds, esc(&c.display), esc(&ci), c.verdict));
    }
}

fn num(v: Option<f64>) -> String {
    v.map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}"))
}

/// `report.html` (offline, no script, no external reference). Without
/// PresentMon it is V1-1F.0's page for the same rows.
pub fn html(t: &Table, status: &str) -> String {
    let mut h = String::from("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>mbench sweep</title></head><body>\n<h1>mbench sweep (T0)</h1>\n");
    if t.presentmon {
        h.push_str(&format!("<p>{}</p>\n<p>frame cap {} (proven ceiling {}), checked against larp meter fps and PresentMon rendered fps</p>\n<table border=\"1\"><tr><th>arm</th><th>launches</th><th>mean fps</th><th>rendered fps</th><th>displayed fps</th><th>FG</th></tr>\n", esc(status.trim()), t.frame_cap, t.proven_ceiling));
        for a in &t.arms {
            h.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n", esc(&a.id), a.launches, esc(&a.display), num(a.mean_rendered_fps), num(a.mean_displayed_fps), a.fg_mode));
        }
    } else {
        h.push_str(&format!("<p>{}</p>\n<p>frame cap {} (proven ceiling {}), checked against larp meter fps</p>\n<table border=\"1\"><tr><th>arm</th><th>launches</th><th>mean fps</th><th>FG</th></tr>\n", esc(status.trim()), t.frame_cap, t.proven_ceiling));
        for a in &t.arms {
            h.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n", esc(&a.id), a.launches, esc(&a.display), a.fg_mode));
        }
    }
    h.push_str("</table>\n<table border=\"1\"><tr><th>variant vs A</th><th>rounds</th><th>change</th><th>95% CI</th><th>verdict</th></tr>\n");
    comparison_rows(&mut h, &t.comparisons);
    if let Some(rc) = &t.rendered_comparisons {
        h.push_str("</table>\n<p>rendered fps: variant vs A</p>\n<table border=\"1\"><tr><th>variant vs A</th><th>rounds</th><th>change</th><th>95% CI</th><th>verdict</th></tr>\n");
        comparison_rows(&mut h, rc);
    }
    if let Some(o) = &t.overhead {
        let n = |v: Option<f64>| v.map_or_else(|| "n/a".to_string(), |x| format!("{x:+.2}%"));
        h.push_str(&format!(
            "</table>\n<h2>overhead gate</h2>\n<p>{}</p>\n<table border=\"1\"><tr><th>result</th><th>reasons</th><th>hooked vs plain</th><th>90% CI</th><th>launches (hooked+plain)</th><th>max GPU busy</th></tr>\n<tr><td>{}</td><td>{}</td><td>{}</td><td>{} .. {}</td><td>{}+{}</td><td>{}</td></tr>\n",
            esc(&o.published_line),
            o.result,
            esc(&o.reasons.join(", ")),
            n(o.ratio_pct),
            n(o.ci90_low_pct),
            n(o.ci90_high_pct),
            o.n_hooked,
            o.n_plain,
            o.gpu_busy_max_pct.map_or_else(|| "n/a".to_string(), |x| format!("{x:.2}%"))
        ));
    }
    h.push_str("</table>\n<ul>\n");
    for l in &t.limitations {
        h.push_str(&format!("<li>{}</li>\n", esc(l)));
    }
    h.push_str("</ul>\n</body></html>\n");
    h
}

/// The three outputs, needle-scanned, then promoted into `dir` (a new,
/// empty folder) through `mbench_detect::out`. A needle hit discards
/// everything (`SWEEP_PRIVACY`).
/// smallfix item 11: what `mbench sweep report` prints: the report folder by its
/// sweep folder and own name only (never an absolute path, which the privacy
/// self-test of the output would refuse), then the recovery decision.
pub fn cli_text(report_dir: &Path, rec: &str) -> String {
    let plain = |p: Option<&std::ffi::OsStr>| p.and_then(|n| n.to_str()).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).map(String::from);
    let name = plain(report_dir.file_name());
    let sweep = plain(report_dir.parent().and_then(Path::file_name));
    let place = match (sweep, name) {
        (Some(s), Some(n)) => format!("{s}\\{n} in the runs folder"),
        _ => "written in the runs folder".to_string(),
    };
    format!("report: {place}\n{rec}\n")
}

pub fn write(dir: &Path, roots: &[PathBuf], needles: &Needles, t: &Table, status: &str) -> Res<()> {
    let json = serde_json::to_string_pretty(t).map_err(|_| Refusal::new(codes::SWEEP_IO, "serialize"))? + "\n";
    let page = html(t, status);
    for b in [json.as_bytes(), page.as_bytes(), status.as_bytes()] {
        if !needles.self_test(b).is_empty() {
            return refuse(codes::SWEEP_PRIVACY, "the privacy needle scan hit an output; nothing written");
        }
    }
    let mut st = mbench_detect::out::create_staging(dir, roots).map_err(|_| Refusal::new(codes::SWEEP_IO, "report staging"))?;
    for (n, b) in [("table.json", json.as_bytes()), ("report.html", page.as_bytes()), ("status.txt", status.as_bytes())] {
        if st.write(n, b).is_err() {
            st.discard();
            return refuse(codes::SWEEP_IO, "report write");
        }
    }
    st.promote().map(|_| ()).map_err(|_| Refusal::new(codes::SWEEP_IO, "report promote"))
}
