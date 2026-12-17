// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-7a `evidence.json` (`mbench-evidence/1`): built from the run input's
//! measured launches, read back under caps, and checked against a v2 run.
//!
//! What the check proves (SECV17-4, also [`THREAT_MODEL_TEXT`]): the file's
//! SHA-256 equals the run's `evidence_ref.file_sha256`, and the run's summary
//! statistics recompute from the series with `mbench-stats`. That detects a
//! mismatch or a partial edit between the two files. It does not detect a
//! submitter who forges both.
//!
//! Recomputed and compared exactly (same code path as `evaluate`), with the
//! run's own design (launch ids, arms, blocks, roles, scene classes and
//! ranges, setup flags) as the inputs:
//! - per scene and measured launch: `rfps`, `coverage`, `median_window_fps`,
//!   `windows`, `excluded_in_break` (and the launch order and arm);
//! - per scene: `excluded_in_break`, every arm's full `rfps` entry (`gm`,
//!   `ci95`, `n`, `df`, `cv_pct`), the `gates` and the `verdict`;
//! - the `comparisons` (`n`, `blocks`, `df`, `effect_pct`, `ci95_pct`,
//!   `mde_pct`, `claim`), the run `reasons` and `verdict`, and the per-arm
//!   measured/warm-up launch counts;
//! - each launch's `WINDOWS_OVERLAP` gate, and no gates on warm-up launches.
//!
//! Not recomputable from the series, so taken from run.json as written: the
//! launch gates other than `WINDOWS_OVERLAP` (device removed, cold manifest,
//! FG/PresentMon), and the scene codes that rest on log events or per-frame
//! interval data the evidence does not carry ([`NOT_IN_EVIDENCE`]). A scene
//! code of that set still counts towards the gates, the verdict and the
//! claim's suppression exactly as `evaluate` counts it, so adding one is
//! checked for consistency; removing one together with every trace of it is
//! not detectable. VRAM figures are not in the evidence (no hardware field)
//! and are not recomputed.
//!
//! Limits on this untrusted input (SECV17-12): the file is read through
//! [`read_input_path`] under [`EVIDENCE_CAP`], its JSON depth is checked
//! before the typed parse, and the series is capped at
//! [`MAX_WINDOWS_PER_LAUNCH`] per launch and [`MAX_WINDOWS_TOTAL`] in all;
//! every number is finite and inside the run input's named ranges.

use crate::evaluate::{arm_stat, comparison_out, empty_measure, run_reasons, suppresses, whole_range};
use crate::run::{fps_ok, Arm, LaunchOut, Role, RunDoc2, MAX_LAUNCHES, MAX_RFPS};
use crate::runinput::{read_input_path, InputErr, InputFs, RunInput, MAX_FPS, MAX_N_FRAMES, MAX_T_MS, MAX_WINDOWS_PER_LAUNCH, MAX_WINDOWS_TOTAL};
use crate::share::{json_depth, MAX_DEPTH};
use mbench_core::run2::{AbsentOnly, Attestation, EvidenceDoc, EvidenceLaunch, EvidenceWindow, Opt, ThreatModel};
use mbench_core::{MeterWindow, SafeSchema, Sha256Hex, EVIDENCE_SCHEMA};
use mbench_stats::model::claim;
use mbench_stats::reason::normalize;
use mbench_stats::{compare, ladder, measure, windows_overlap, Code, Finite, Obs, Reason, Sev};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub use mbench_core::run2::THREAT_MODEL_TEXT;

/// SECV17-12: the evidence file cap. A minimal evidence file with
/// `MAX_WINDOWS_TOTAL + 1` windows (about 110 MB) fits under it, so the
/// series-count refusal is reachable.
pub const EVIDENCE_CAP: u64 = 256 * 1024 * 1024;
/// SECV17-12: the depth pre-check limit for v2 run.json, evidence.json and v1
/// documents (equal to the share decoder's).
pub const DOC_MAX_DEPTH: usize = MAX_DEPTH;

/// Why an evidence file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceErr {
    Input(InputErr),
    TooDeep,
    Json,
    /// A number outside its named range, or a structural limit.
    Range(&'static str),
    TooManyWindows,
    /// The hash or a recomputed statistic differs (`EVIDENCE_MISMATCH`).
    Mismatch,
}

impl EvidenceErr {
    pub fn code(&self) -> String {
        match self {
            EvidenceErr::Input(e) => e.code(),
            EvidenceErr::TooDeep => "EVIDENCE_TOO_DEEP".into(),
            EvidenceErr::Json => "EVIDENCE_JSON".into(),
            EvidenceErr::Range(f) => format!("EVIDENCE_RANGE_{}", f.to_uppercase()),
            EvidenceErr::TooManyWindows => "EVIDENCE_TOO_MANY_WINDOWS".into(),
            EvidenceErr::Mismatch => "EVIDENCE_MISMATCH".into(),
        }
    }
    pub fn exit_code(&self) -> u8 {
        match self {
            EvidenceErr::Input(e) => e.exit_code(),
            _ => 3,
        }
    }
}

/// Lower-case hex SHA-256 of `b`.
pub fn sha256_hex(b: &[u8]) -> Sha256Hex {
    let hex: String = Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect();
    Sha256Hex::new(&hex).expect("a SHA-256 digest is 64 lower-case hex digits")
}

fn window(w: &MeterWindow) -> EvidenceWindow {
    EvidenceWindow { t_end_ms: w.t_end_ms, n_frames: Opt::from_option(w.n_frames), fps: w.fps, ms_per_frame: w.ms_per_frame, in_world: w.in_world, in_break: w.in_break }
}

/// The evidence of a validated run input: every measured launch's windows.
pub fn build(inp: &RunInput) -> EvidenceDoc {
    EvidenceDoc {
        schema: SafeSchema::new(EVIDENCE_SCHEMA).expect("schema id"),
        attestation: Attestation::SelfReportedUnverified,
        threat_model: ThreatModel::PartialEditOnly,
        launches: inp
            .launches
            .iter()
            .filter(|l| l.role == crate::run::Role::Measured)
            .map(|l| EvidenceLaunch { launch: l.id.clone(), windows: l.doc.windows.iter().map(window).collect() })
            .collect(),
        director_counts: AbsentOnly::Absent,
        nonce_chain_digest: AbsentOnly::Absent,
    }
}

/// The evidence file bytes (compact JSON; written once, copied byte-exact).
pub fn to_bytes(e: &EvidenceDoc) -> Vec<u8> {
    serde_json::to_vec(e).expect("evidence serializes")
}

/// Named ranges and caps (SECV17-12).
pub fn check(e: &EvidenceDoc) -> Result<(), EvidenceErr> {
    if !mbench_core::schema::is(e.schema.as_str(), EVIDENCE_SCHEMA) {
        return Err(EvidenceErr::Range("schema"));
    }
    if e.launches.is_empty() || e.launches.len() > MAX_LAUNCHES {
        return Err(EvidenceErr::Range("launches"));
    }
    let mut ids = BTreeSet::new();
    let mut total = 0usize;
    for l in &e.launches {
        if !ids.insert(l.launch.as_str()) {
            return Err(EvidenceErr::Range("duplicate_launch"));
        }
        if l.windows.len() > MAX_WINDOWS_PER_LAUNCH {
            return Err(EvidenceErr::TooManyWindows);
        }
        total += l.windows.len();
        if total > MAX_WINDOWS_TOTAL {
            return Err(EvidenceErr::TooManyWindows);
        }
        for w in &l.windows {
            if !(0..=MAX_T_MS).contains(&w.t_end_ms) {
                return Err(EvidenceErr::Range("t_end_ms"));
            }
            if !(w.fps.is_finite() && w.fps > 0.0 && w.fps <= MAX_FPS) {
                return Err(EvidenceErr::Range("fps"));
            }
            if !(w.ms_per_frame.is_finite() && w.ms_per_frame >= 0.0) {
                return Err(EvidenceErr::Range("ms_per_frame"));
            }
            if let Opt::Present(n) = w.n_frames {
                if !(1..=MAX_N_FRAMES).contains(&n) {
                    return Err(EvidenceErr::Range("n_frames"));
                }
            }
        }
    }
    Ok(())
}

/// Depth pre-check, typed parse and range check of evidence bytes.
pub fn parse(bytes: &[u8]) -> Result<EvidenceDoc, EvidenceErr> {
    if json_depth(bytes) > DOC_MAX_DEPTH {
        return Err(EvidenceErr::TooDeep);
    }
    let e: EvidenceDoc = serde_json::from_slice(bytes).map_err(|_| EvidenceErr::Json)?;
    check(&e)?;
    Ok(e)
}

/// Read a companion evidence file (path rules of SEC-F4, [`EVIDENCE_CAP`]),
/// then [`parse`] it. Returns the exact bytes too.
pub fn load(fs: &mut dyn InputFs, path: &str) -> Result<(Vec<u8>, EvidenceDoc), EvidenceErr> {
    let b = read_input_path(fs, path, EVIDENCE_CAP).map_err(EvidenceErr::Input)?;
    let e = parse(&b)?;
    Ok((b, e))
}

fn to_meter(w: &EvidenceWindow, seq: u32) -> MeterWindow {
    MeterWindow {
        seq,
        t_end_ms: w.t_end_ms,
        n_frames: w.n_frames.as_option().copied(),
        fps: w.fps,
        ms_per_frame: w.ms_per_frame,
        draws: None,
        busy_pct: None,
        dropped: None,
        being_made: None,
        indirect: None,
        iv: None,
        vram: None,
        segment: 0,
        in_world: w.in_world,
        in_break: w.in_break,
    }
}

fn fps_val(v: f64) -> Option<Finite> {
    Finite::new(v.min(MAX_RFPS)).filter(|f| fps_ok(*f))
}

/// Scene codes `evaluate` raises from data the evidence does not carry: the
/// selected frame interval (CAPPED), per-window frame-interval statistics
/// (FRAME_10S) and log events (VRAM_BUDGET_DROPPED, SHADER_COMPILE). Each one
/// suppresses the claim (CAPPED explicitly, the others by severity).
pub const NOT_IN_EVIDENCE: [Code; 4] = [Code::Capped, Code::Frame10s, Code::VramBudgetDropped, Code::ShaderCompile];

/// SECV17-4: recompute the run's summary statistics, gates, comparisons and
/// verdicts from the series (see the module docs for the exact list); `true`
/// when every compared value is exactly equal.
pub fn recompute_matches(doc: &RunDoc2, e: &EvidenceDoc) -> bool {
    recompute(doc, e).is_some()
}

fn same<T: PartialEq>(a: &T, b: &T) -> Option<()> {
    (a == b).then_some(())
}

fn recompute(doc: &RunDoc2, e: &EvidenceDoc) -> Option<()> {
    let series: BTreeMap<&str, Vec<MeterWindow>> = e.launches.iter().map(|l| (l.launch.as_str(), l.windows.iter().enumerate().map(|(i, w)| to_meter(w, i as u32)).collect())).collect();
    // The evidence holds exactly the run's measured launches (ids unique).
    let measured: Vec<&LaunchOut> = doc.launches.iter().filter(|l| l.role == Role::Measured).collect();
    let ids: BTreeSet<&str> = measured.iter().map(|l| l.id.as_str()).collect();
    same(&ids.len(), &measured.len())?;
    same(&ids, &series.keys().copied().collect::<BTreeSet<&str>>())?;
    // Launch gates: none on a warm-up launch; WINDOWS_OVERLAP exactly when the
    // launch's series overlaps (SEC-F8, as `evaluate`'s launch gates).
    for l in &doc.launches {
        match l.role {
            Role::Warmup => same(&l.gates.is_empty(), &true)?,
            Role::Measured => same(&l.gates.iter().any(|g| g.code == Code::WindowsOverlap), &windows_overlap(&series[l.id.as_str()]))?,
        }
    }
    // Arms: those with a measured launch, with their launch counts.
    let arms: Vec<Arm> = [Arm::A, Arm::B].into_iter().filter(|a| measured.iter().any(|l| l.arm == *a)).collect();
    let count = |a: Arm, r: Role| doc.launches.iter().filter(|l| l.arm == a && l.role == r).count() as u32;
    let want_arms: Vec<(Arm, u32, u32)> = arms.iter().map(|a| (*a, count(*a, Role::Measured), count(*a, Role::Warmup))).collect();
    same(&doc.arms.iter().map(|a| (a.arm, a.measured, a.warmup)).collect::<Vec<_>>(), &want_arms)?;
    let flags: Vec<&str> = doc.setup_effective.as_option().map(|s| s.flags.iter().map(|f| f.as_str()).collect()).unwrap_or_default();
    // The v1/v2 wire tier is T0 only, so `T0` is always a run reason.
    let run_r = run_reasons(true, &|k| flags.contains(&k));
    let mut all: Vec<Reason> = run_r.clone();
    for l in &measured {
        all.extend(l.gates.iter().copied());
    }
    let mut comparisons = Vec::new();
    for s in &doc.scenes {
        // One entry per measured launch, in launch order.
        same(&s.per_launch.len(), &measured.len())?;
        let mut gates: Vec<Reason> = run_r.clone();
        let mut arm_gates: Vec<(Arm, Vec<Reason>)> = arms.iter().map(|a| (*a, Vec::new())).collect();
        let mut rf: Vec<(Arm, u32, f64)> = Vec::new();
        let mut excluded = 0u32;
        for (l, p) in measured.iter().zip(&s.per_launch) {
            same(&(p.launch.as_str(), p.arm), &(l.id.as_str(), l.arm))?;
            let ws = &series[l.id.as_str()];
            let range = match &s.range {
                Some(r) => Some((r.t_start_ms as f64, r.t_end_ms as f64)),
                None => whole_range(ws),
            };
            // No selected interval: CAPPED is not recomputable (NOT_IN_EVIDENCE).
            let m = match range {
                Some((a, b)) => measure(ws, a, b, None),
                None => empty_measure(),
            };
            let coverage = Finite::new(m.coverage).filter(|c| c.get() >= 0.0).unwrap_or(Finite::new(0.0).expect("finite"));
            same(&(m.rfps.and_then(fps_val), coverage, m.median_window_fps.and_then(fps_val), m.windows, m.excluded_in_break), &(p.rfps, p.coverage, p.median_window_fps, p.windows, p.excluded_in_break))?;
            let mut lg: Vec<Reason> = l.gates.clone();
            lg.extend(m.codes.iter().map(|c| c.reason()));
            gates.extend(lg.iter().copied());
            if let Some(ag) = arm_gates.iter_mut().find(|(a, _)| *a == l.arm) {
                ag.1.extend(lg);
            }
            if let Some(r) = m.rfps.filter(|r| r.is_finite() && *r > 0.0) {
                rf.push((l.arm, l.block, r));
            }
            excluded += m.excluded_in_break;
        }
        same(&excluded, &s.excluded_in_break)?;
        let mut rfps_out = Vec::new();
        for (arm, ag) in arm_gates.iter_mut() {
            let launches_in_arm = measured.iter().filter(|l| l.arm == *arm).count();
            let ys: Vec<f64> = rf.iter().filter(|x| x.0 == *arm).map(|x| x.2).collect();
            let (codes, stat) = arm_stat(*arm, s.class, launches_in_arm, &ys);
            rfps_out.extend(stat);
            ag.extend(codes.iter().map(|c| c.reason()));
            gates.extend(codes.iter().map(|c| c.reason()));
        }
        same(&rfps_out, &s.rfps)?;
        // The codes the series cannot reproduce, as run.json states them. Each
        // came from one launch's measure, so it is in that arm's gates and
        // suppresses the claim.
        let unseen: Vec<Reason> = s.gates.iter().filter(|g| NOT_IN_EVIDENCE.contains(&g.code)).copied().collect();
        if arms.len() == 2 {
            let obs: Vec<Obs> = rf.iter().map(|&(a, b, r)| Obs { rfps: r, arm_b: a == Arm::B, block: b }).collect();
            let c = compare(&obs);
            let cmp_reasons: Vec<Reason> = c.codes.iter().map(|c| c.reason()).collect();
            gates.extend(cmp_reasons.iter().copied());
            let suppressed = arm_gates.iter().any(|(_, g)| g.iter().any(suppresses)) || unseen.iter().any(suppresses) || cmp_reasons.iter().any(|r| matches!(r.sev, Sev::H | Sev::S));
            if c.n >= 1 {
                comparisons.push(comparison_out(&s.sid, &c, claim(&c, suppressed)));
            }
        }
        gates.extend(unseen);
        normalize(&mut gates);
        same(&gates, &s.gates)?;
        same(&ladder(&gates), &s.verdict)?;
        all.extend(gates);
    }
    same(&comparisons, &doc.comparisons)?;
    normalize(&mut all);
    same(&all, &doc.reasons)?;
    same(&ladder(&all), &doc.verdict)
}

/// The full import/submit check: hash first, then the recompute.
pub fn verify(doc: &RunDoc2, bytes: &[u8], e: &EvidenceDoc) -> Result<(), EvidenceErr> {
    let Some(r) = doc.evidence_ref.as_option() else { return Err(EvidenceErr::Mismatch) };
    if sha256_hex(bytes) != r.file_sha256 || !recompute_matches(doc, e) {
        return Err(EvidenceErr::Mismatch);
    }
    Ok(())
}
