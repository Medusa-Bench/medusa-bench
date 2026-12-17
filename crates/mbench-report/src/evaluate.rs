// SPDX-License-Identifier: GPL-3.0-or-later
//! Build the `mbench-run/1` document from a validated run input: per-launch
//! and per-scene gates, Tier-0 measures, the per-arm model, the A/B
//! comparison and the verdict ladder (S3 formulas 1-4, gate table).

use crate::run::*;
use crate::runinput::{Launch, RunInput, SceneIn};
use crate::setup_in::SetupIn;
use mbench_core::{Flag, LogEventKind, MeterWindow, SafeKey, SafeSchema, SafeVersion, IN_WORLD_DRAWS, RUN_SCHEMA};
use mbench_stats::model::claim;
use mbench_stats::reason::normalize;
use mbench_stats::{compare, event_codes, ladder, measure, single_arm, windows_overlap, Claim, Code, Finite, Obs, Reason, SceneMeasure, Sev};
use std::collections::BTreeSet;

/// Evaluation switches. `t0` is always on in v0 (meter-window headline); the
/// verdict-ladder tests turn it off to reach CERTIFIED.
#[derive(Debug, Clone, Copy)]
pub struct EvalOpts {
    pub t0: bool,
}

impl Default for EvalOpts {
    fn default() -> Self {
        EvalOpts { t0: true }
    }
}

/// The time-graph series of one launch over one scene (not part of run.json).
#[derive(Debug, Clone)]
pub struct Series {
    pub launch: String,
    pub arm: Arm,
    /// (t_end in s, window fps) of the scene's counted windows.
    pub points: Vec<(f64, f64)>,
}

/// The run document plus the data the HTML draws but run.json does not carry.
#[derive(Debug, Clone)]
pub struct Evaluated {
    pub doc: RunDoc,
    /// Per scene (same order as `doc.scenes`), per measured launch.
    pub series: Vec<Vec<Series>>,
}

/// A scene as evaluated: an explicit range, or `whole` (per launch).
struct SceneSpec {
    sid: SceneId,
    class: SceneClass,
    range: Option<(i64, i64)>,
}

fn dt_ms(w: &MeterWindow) -> Option<f64> {
    w.n_frames.map(|n| f64::from(n) * 1000.0 / w.fps)
}

/// `whole`: from the start of the first in-world window to the end of the last.
pub(crate) fn whole_range(ws: &[MeterWindow]) -> Option<(f64, f64)> {
    let iw: Vec<&MeterWindow> = ws.iter().filter(|w| w.in_world).collect();
    let s = iw.iter().filter_map(|w| dt_ms(w).map(|d| w.t_end_ms as f64 - d)).fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.min(b))))?;
    let e = iw.iter().map(|w| w.t_end_ms as f64).fold(f64::MIN, f64::max);
    (e > s).then_some((s, e))
}

/// The selected frame interval: the last G-FI event, else the play.log frame cap.
fn selected_interval(l: &Launch, setup: Option<&SetupIn>) -> Option<f64> {
    let fi = l.doc.events.iter().rev().find_map(|e| if let LogEventKind::FrameInterval { selected_ms, .. } = e.kind { Some(selected_ms) } else { None });
    fi.filter(|v| v.is_finite() && *v > 0.0).or_else(|| setup.and_then(|s| s.log_frame_rate).filter(|r| *r > 0).map(|r| 1000.0 / f64::from(r)))
}

fn launch_gates(l: &Launch) -> Vec<Reason> {
    let mut g = Vec::new();
    if l.role != Role::Measured {
        return g;
    }
    if l.doc.flags.contains(&Flag::DeviceRemoved) || l.doc.events.iter().any(|e| matches!(e.kind, LogEventKind::DeviceRemoved)) {
        g.push(Code::DeviceRemoved.reason());
    }
    if l.doc.flags.contains(&Flag::ColdManifest) {
        g.push(Code::ColdManifest.reason());
    }
    if windows_overlap(&l.doc.windows) {
        g.push(Code::WindowsOverlap.reason());
    }
    if !l.presentmon {
        g.push(Reason::fg_unmeasured(l.fg_configured == FgConf::Off));
    }
    if let Some(c) = l.pm_reason {
        g.push(c.reason());
    }
    normalize(&mut g);
    g
}

fn finite(v: f64) -> Option<Finite> {
    Finite::new(v)
}

/// An fps value inside the SEC-F7 range. Values are averages of window fps,
/// each ≤ MAX_RFPS, so anything above it is rounding error and is clamped.
fn fps_val(v: f64) -> Option<Finite> {
    finite(v.min(MAX_RFPS)).filter(|f| fps_ok(*f))
}

/// A percentage inside the SEC-F7 range, else `None`.
/// Mean of a PresentMon fps over an arm's measured launches; `None` unless the arm
/// has at least one measured launch and every one has a counting capture.
fn pm_mean(of: &[&Launch], pick: impl Fn(&crate::runinput::PmFps) -> f64) -> Option<Finite> {
    let ms: Vec<&&Launch> = of.iter().filter(|l| l.role == Role::Measured).collect();
    let vals: Option<Vec<f64>> = ms.iter().map(|l| l.pm_fps.as_ref().map(&pick)).collect();
    let vals = vals.filter(|v| !v.is_empty())?;
    finite(vals.iter().sum::<f64>() / vals.len() as f64).filter(|f| fps_ok(*f))
}

fn pct_val(v: f64) -> Option<Finite> {
    finite(v).filter(|f| pct_ok(*f))
}

/// The comparison as written to run.json: every number inside the SEC-F7
/// ranges (an effect, CI or MDE outside them is left out rather than
/// clamped), and a claim only when the numbers it rests on are all present.
pub(crate) fn comparison_out(scene: &SceneId, c: &mbench_stats::Comparison, claim: Claim) -> ComparisonOut {
    let effect_pct = c.effect_pct.and_then(pct_val).filter(|_| c.df >= 0);
    let ci95_pct = c.ci95_pct.and_then(|(lo, hi)| {
        let (e, lo, hi) = (effect_pct?, pct_val(lo)?, pct_val(hi)?);
        (lo.get() <= e.get() && e.get() <= hi.get() && c.df >= 1).then_some([lo, hi])
    });
    let mde_pct = c.mde_pct.and_then(pct_val).filter(|m| m.get() >= 0.0);
    let claim = match claim {
        Claim::NotCompared => Claim::NotCompared,
        _ if effect_pct.is_none() || ci95_pct.is_none() || mde_pct.is_none() => Claim::NotCompared,
        other => other,
    };
    ComparisonOut { scene: scene.clone(), a: Arm::A, b: Arm::B, n: c.n, blocks: c.blocks, df: c.df, effect_pct, ci95_pct, mde_pct, claim }
}

pub(crate) fn empty_measure() -> SceneMeasure {
    SceneMeasure {
        rfps: None,
        coverage: 0.0,
        median_window_fps: None,
        frames: 0.0,
        seconds: 0.0,
        windows: 0,
        fully_inside: 0,
        excluded_in_break: 0,
        min_budget_mb: None,
        peak_used_mb: None,
        codes: vec![Code::Frames300, Code::TimeCoverage, Code::ShortWindow],
    }
}

fn setup_effective(s: &SetupIn) -> SetupEffective {
    let flags: BTreeSet<SafeKey> = s.flags.iter().cloned().collect();
    SetupEffective {
        package: SetupPackage {
            version: s.package.version.clone(),
            channel: s.package.channel.clone(),
            branch: s.package.branch.clone(),
            commit: s.package.commit.clone(),
            exe_sha256: s.package.exe_sha256.clone(),
        },
        game: SetupGame { version: s.game.version.clone(), exe: s.game.exe, exe_sha256_prefix: s.game.exe_sha256_prefix.clone() },
        optiscaler: SetupOpti {
            present: s.optiscaler.present,
            version: s.optiscaler.version.clone(),
            ini_present: s.optiscaler.ini_present,
            ini: s.optiscaler.ini.iter().map(|i| SetupIni { section: i.section.clone(), key: i.key.clone(), value: i.value.clone() }).collect(),
        },
        options_frame_rate: s.options_frame_rate.clone(),
        log_frame_rate: s.log_frame_rate,
        flags: flags.into_iter().collect(),
    }
}

fn machine(s: &SetupIn) -> Machine {
    Machine {
        gpu: s.gpu.as_ref().map(|g| MachineGpu {
            name: g.name.as_ref().and_then(|n| import_model(n.as_str())),
            vendor_id: g.vendor_id,
            dedicated_vram_mb: g.dedicated_vram_mb,
            umd_driver_version: g.umd_driver_version.clone(),
        }),
        cpu: s.cpu.as_ref().and_then(|c| import_model(c.as_str())),
        ram_mb: s.ram_mb,
        os_build: s.os_build.clone(),
    }
}

/// The run-level reasons (also part of every scene's gates): `T0`, and the
/// setup flags' reasons. `has_flag` answers for the setup's flag keys.
pub(crate) fn run_reasons(t0: bool, has_flag: &dyn Fn(&str) -> bool) -> Vec<Reason> {
    let mut v: Vec<Reason> = Vec::new();
    if t0 {
        v.push(Code::T0.reason());
    }
    if has_flag("ENV_NOT_REPRODUCED") {
        v.push(Code::ParityUnknown.reason());
    }
    if has_flag("SPOOFED_VENDOR") {
        v.push(Code::SpoofedVendor.reason());
    }
    if has_flag("AMD_WORKAROUNDS_OFF") {
        v.push(Code::AmdWorkaroundsOff.reason());
    }
    v
}

/// One arm over one scene: its codes (`SINGLE_LAUNCH`, `LAUNCHES_BELOW_MIN`,
/// formula 2's) and its rendered-fps statistic. `ys` are the scene rfps of
/// the arm's measured launches, in launch order.
pub(crate) fn arm_stat(arm: Arm, class: SceneClass, launches_in_arm: usize, ys: &[f64]) -> (Vec<Code>, Option<ArmRfps>) {
    let mut codes: Vec<Code> = Vec::new();
    if launches_in_arm == 1 {
        codes.push(Code::SingleLaunch);
    }
    if launches_in_arm < class.min_launches() {
        codes.push(Code::LaunchesBelowMin);
    }
    let mut out = None;
    if let Some(st) = single_arm(ys) {
        codes.extend(st.codes.iter().copied().filter(|c| *c != Code::SingleLaunch));
        if let Some(gm) = fps_val(st.gm) {
            // A CI reaching outside (0, 10000] fps is left out, not clamped.
            let ci95 = st.ci95.and_then(|(lo, hi)| {
                let (lo, hi) = (finite(lo).filter(|v| fps_ok(*v))?, finite(hi).filter(|v| fps_ok(*v))?);
                (lo.get() <= gm.get() && gm.get() <= hi.get()).then_some([lo, hi])
            });
            out = Some(ArmRfps { arm, gm, ci95, n: st.n, df: st.df, cv_pct: st.cv_pct.and_then(finite).filter(|c| (0.0..=MAX_PCT).contains(&c.get())) });
        }
    }
    (codes, out)
}

/// Formula 4: an arm reason that suppresses the claim (H or S, CAPPED, or
/// FG_UNMEASURED with FG configured on or unknown).
pub(crate) fn suppresses(r: &Reason) -> bool {
    matches!(r.sev, Sev::H | Sev::S) || r.code == Code::Capped || (r.code == Code::FgUnmeasured && r.sev == Sev::S)
}

/// Most time-graph points drawn per launch and scene.
pub const MAX_POINTS: usize = 2000;

/// Evaluate a validated run input. `range_ms` (from `--range`) replaces the
/// scene list with one controlled scene `range`.
pub fn evaluate(inp: &RunInput, range_ms: Option<(i64, i64)>, opts: EvalOpts) -> Evaluated {
    let setup = inp.setup.as_ref();
    let specs: Vec<SceneSpec> = match (range_ms, &inp.scenes) {
        (Some((s, e)), _) => vec![SceneSpec { sid: SceneId::new("range").expect("valid id"), class: SceneClass::Controlled, range: Some((s, e)) }],
        (None, Some(sc)) => sc.iter().map(|s: &SceneIn| SceneSpec { sid: s.sid.clone(), class: s.class, range: Some((s.t_start_ms, s.t_end_ms)) }).collect(),
        (None, None) => vec![SceneSpec { sid: SceneId::new("whole").expect("valid id"), class: SceneClass::Controlled, range: None }],
    };

    // Run-level reasons.
    let run_reasons = run_reasons(opts.t0, &|k| setup.is_some_and(|s| s.has_flag(k)));

    let lgates: Vec<Vec<Reason>> = inp.launches.iter().map(launch_gates).collect();
    let measured: Vec<usize> = (0..inp.launches.len()).filter(|&i| inp.launches[i].role == Role::Measured).collect();
    let arms: Vec<Arm> = [Arm::A, Arm::B].into_iter().filter(|a| measured.iter().any(|&i| inp.launches[i].arm == *a)).collect();

    let mut scenes = Vec::new();
    let mut series_all = Vec::new();
    let mut comparisons = Vec::new();
    let mut all_reasons: Vec<Reason> = run_reasons.clone();
    for &i in &measured {
        all_reasons.extend(lgates[i].iter().copied());
    }
    for spec in &specs {
        let mut per_launch = Vec::new();
        let mut series = Vec::new();
        let mut gates: Vec<Reason> = run_reasons.clone();
        let mut arm_gates: Vec<(Arm, Vec<Reason>)> = arms.iter().map(|a| (*a, Vec::new())).collect();
        let mut rf: Vec<(Arm, u32, f64)> = Vec::new();
        let (mut min_budget, mut peak_used, mut excluded) = (None::<u32>, None::<u32>, 0u32);
        for &i in &measured {
            let l = &inp.launches[i];
            let range = match spec.range {
                Some((s, e)) => Some((s as f64, e as f64)),
                None => whole_range(&l.doc.windows),
            };
            let m = match range {
                Some((s, e)) => {
                    let mut m = measure(&l.doc.windows, s, e, selected_interval(l, setup));
                    m.codes.extend(event_codes(&l.doc.events, s, e));
                    let mut pts: Vec<(f64, f64)> = l
                        .doc
                        .windows
                        .iter()
                        .filter(|w| w.in_world && !w.in_break && w.n_frames.is_some())
                        .filter(|w| {
                            let t = w.t_end_ms as f64;
                            t - dt_ms(w).unwrap_or(0.0) < e && t > s
                        })
                        .map(|w| (w.t_end_ms as f64 / 1000.0, w.fps))
                        .collect();
                    if pts.len() > MAX_POINTS {
                        let step = pts.len().div_ceil(MAX_POINTS);
                        pts = pts.into_iter().step_by(step).collect();
                    }
                    series.push(Series { launch: l.id.as_str().to_string(), arm: l.arm, points: pts });
                    m
                }
                None => empty_measure(),
            };
            let mut lg: Vec<Reason> = lgates[i].clone();
            lg.extend(m.codes.iter().map(|c| c.reason()));
            gates.extend(lg.iter().copied());
            if let Some(ag) = arm_gates.iter_mut().find(|(a, _)| *a == l.arm) {
                ag.1.extend(lg);
            }
            if let Some(r) = m.rfps.filter(|r| r.is_finite() && *r > 0.0) {
                rf.push((l.arm, l.block, r));
            }
            excluded += m.excluded_in_break;
            if let Some(b) = m.min_budget_mb {
                min_budget = Some(min_budget.map_or(b, |x| x.min(b)));
            }
            if let Some(u) = m.peak_used_mb {
                peak_used = Some(peak_used.map_or(u, |x| x.max(u)));
            }
            per_launch.push(PerLaunch {
                launch: l.id.clone(),
                arm: l.arm,
                rfps: m.rfps.and_then(fps_val),
                coverage: finite(m.coverage).filter(|c| c.get() >= 0.0).unwrap_or(Finite::new(0.0).expect("finite")),
                median_window_fps: m.median_window_fps.and_then(fps_val),
                windows: m.windows,
                excluded_in_break: m.excluded_in_break,
            });
        }
        // Per arm.
        let mut rfps_out = Vec::new();
        let mut fg = Vec::new();
        for (arm, ag) in arm_gates.iter_mut() {
            let launches_in_arm = measured.iter().filter(|&&i| inp.launches[i].arm == *arm).count();
            let ys: Vec<f64> = rf.iter().filter(|x| x.0 == *arm).map(|x| x.2).collect();
            let (codes, stat) = arm_stat(*arm, spec.class, launches_in_arm, &ys);
            rfps_out.extend(stat);
            ag.extend(codes.iter().map(|c| c.reason()));
            gates.extend(codes.iter().map(|c| c.reason()));
            let confs: BTreeSet<&str> = measured
                .iter()
                .filter(|&&i| inp.launches[i].arm == *arm)
                .map(|&i| match inp.launches[i].fg_configured {
                    FgConf::Off => "off",
                    FgConf::On => "on",
                    FgConf::Unknown => "unknown",
                })
                .collect();
            let configured = match (confs.len(), confs.iter().next().copied()) {
                (1, Some("off")) => FgConf::Off,
                (1, Some("on")) => FgConf::On,
                _ => FgConf::Unknown,
            };
            fg.push(ArmFg { arm: *arm, configured, measured: FgMeasured::Unmeasured });
        }
        // Comparison (none when no launch of either arm has a scene rfps; the
        // gates still carry DESIGN_SINGULAR and the measure codes).
        if arms.len() == 2 {
            let obs: Vec<Obs> = rf.iter().map(|&(a, b, r)| Obs { rfps: r, arm_b: a == Arm::B, block: b }).collect();
            let c = compare(&obs);
            let cmp_reasons: Vec<Reason> = c.codes.iter().map(|c| c.reason()).collect();
            gates.extend(cmp_reasons.iter().copied());
            let suppressed = arm_gates.iter().any(|(_, g)| g.iter().any(suppresses)) || cmp_reasons.iter().any(|r| matches!(r.sev, Sev::H | Sev::S));
            if c.n >= 1 {
                comparisons.push(comparison_out(&spec.sid, &c, claim(&c, suppressed)));
            }
        }
        normalize(&mut gates);
        all_reasons.extend(gates.iter().copied());
        scenes.push(SceneOut {
            sid: spec.sid.clone(),
            class: spec.class,
            range: spec.range.map(|(s, e)| SceneRange { t_start_ms: s, t_end_ms: e }),
            per_launch,
            rfps: rfps_out,
            displayed: Displayed::NotMeasured,
            fg,
            vram: SceneVram { min_budget_mb: min_budget, peak_used_mb: peak_used },
            excluded_in_break: excluded,
            verdict: ladder(&gates),
            gates,
        });
        series_all.push(series);
    }
    normalize(&mut all_reasons);

    let launches = inp
        .launches
        .iter()
        .zip(&lgates)
        .map(|(l, g)| LaunchOut { id: l.id.clone(), arm: l.arm, block: l.block, role: l.role, date: l.doc.session_date.clone(), gates: g.clone() })
        .collect();
    let arm_info: Vec<ArmInfo> = arms
        .iter()
        .map(|a| {
            let of: Vec<&Launch> = inp.launches.iter().filter(|l| l.arm == *a).collect();
            let fgs: BTreeSet<u8> = of.iter().filter(|l| l.role == Role::Measured).map(|l| l.fg_configured as u8).collect();
            ArmInfo {
                arm: *a,
                measured: of.iter().filter(|l| l.role == Role::Measured).count() as u32,
                warmup: of.iter().filter(|l| l.role == Role::Warmup).count() as u32,
                fg_configured: if fgs.len() == 1 { of.iter().find(|l| l.role == Role::Measured).map_or(FgConf::Unknown, |l| l.fg_configured) } else { FgConf::Unknown },
                presentmon: of.iter().filter(|l| l.role == Role::Measured).all(|l| l.presentmon),
                displayed_fps: pm_mean(&of, |p| p.displayed),
                pm_rendered_fps: pm_mean(&of, |p| p.app),
            }
        })
        .collect();
    let mut limitations = vec![Limitation::MeterWindowsOnly];
    if arm_info.iter().any(|a| a.displayed_fps.is_none()) {
        limitations.push(Limitation::DisplayedNotMeasured);
    }
    if arm_info.iter().any(|a| a.displayed_fps.is_some()) {
        limitations.push(Limitation::DisplayedWholeCapture);
    }
    limitations.extend([Limitation::IntervalsProvisional, Limitation::Report01Unavailable, Limitation::FilesNotChecked]);
    if setup.is_none() {
        limitations.push(Limitation::SetupNotGiven);
    }
    let doc = RunDoc {
        schema: SafeSchema::new(RUN_SCHEMA).expect("schema id"),
        stats_definitions: StatsDefinitions {
            def: StatsDef::V1,
            basis: Basis::RWin,
            source: Source::LarpMeter,
            intervals: IntervalLabel::Provisional,
            scene_windows: SceneWindows::InWorldOutsideBreaks,
            in_world_draws: IN_WORLD_DRAWS,
        },
        tool: Tool { version: SafeVersion::new(env!("CARGO_PKG_VERSION")).expect("version"), commit: None },
        tier: RunTier::T0,
        machine: setup.map(machine),
        setup_effective: setup.map(setup_effective),
        arms: arm_info,
        launches,
        scenes,
        comparisons,
        limitations,
        files_verified_unchanged: None,
        verdict: ladder(&all_reasons),
        reasons: all_reasons,
    };
    Evaluated { doc, series: series_all }
}
