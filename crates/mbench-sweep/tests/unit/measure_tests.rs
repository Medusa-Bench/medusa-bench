// SPDX-License-Identifier: GPL-3.0-or-later
//! A6 (comparison and canaries) and A9 (privacy of outputs).

use super::*;
use crate::measure::{self, Facts};
use crate::plan::Slot;
use crate::report::{self, Measured};
use crate::{spec, table};
use mbench_core::privacy::NeedleKind;

fn meter(fps: &[f64]) -> String {
    let mut s = String::from("2026-12-09T10:00:00.000000Z  INFO larp_gpu::frame: frame interval: requested and selected interval=16.667ms selected=16.667ms\n");
    for (k, f) in fps.iter().enumerate() {
        s.push_str(&format!("2026-12-09T10:00:{:02}.000100Z  INFO larp_gpu::host: {f:.1} fps, {:.1} ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), 1200 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; the card about 50% busy\n", 5 * (k + 1), 1000.0 / f));
    }
    s
}

fn f(fps: f64, capped: bool, cap: u32) -> Facts {
    Facts { fps: Some(fps), effective_cap: Some(cap), capped, fg: measure::FgMode::Off, codes: vec![], fg_config: measure::FgMode::Off, fg_source: measure::FgSource::Config, fg_flag: None, pm_code: None, rendered_fps: None, displayed_fps: None, capped_meter: capped, capped_rendered: None, meter_basis: measure::MeterBasis::Unknown, gpu_busy_pct: None }
}

/// A, V, A, V, A ... measured launches with the given fps triples.
fn seq(rounds: &[(f64, f64)], a_capped: bool, v_capped: bool, v_cap: u32) -> Vec<Measured> {
    let mut out = vec![Measured { slot: Slot { idx: 0, arm: 0, warmup: false, round: 0 }, facts: f(40.0, a_capped, 60) }];
    for (r, (a, v)) in rounds.iter().enumerate() {
        out.push(Measured { slot: Slot { idx: out.len(), arm: 1, warmup: false, round: r as u32 + 1 }, facts: f(*v, v_capped, v_cap) });
        out.push(Measured { slot: Slot { idx: out.len(), arm: 0, warmup: false, round: r as u32 + 1 }, facts: f(*a, a_capped, 60) });
    }
    out
}

fn ids() -> Vec<String> {
    vec!["a".into(), "v".into()]
}

#[test]
fn a6_meter_and_capped() {
    assert!((measure::meter_fps(meter(&[40.0, 40.0, 40.0]).as_bytes()).unwrap() - 40.0).abs() < 0.2);
    assert!(measure::meter_fps(b"no meter here\n").is_none(), "PARSE_UNKNOWN");
    assert!(measure::is_capped(59.5, Some(60)));
    assert!(measure::is_capped(55.0, Some(60)));
    assert!(!measure::is_capped(40.0, Some(60)));
    assert!(measure::is_capped(59.5, Some(120)), "judged against min(effective cap, proven ceiling 60)");
}

#[test]
fn a6_vacuous_rules() {
    let base = [(40.0, 41.0), (40.2, 41.1), (39.9, 41.2)];
    let t = report::build(&ids(), 60, &seq(&base, true, false, 60));
    assert!(t.comparisons[0].vacuous && t.comparisons[0].verdict == "vacuous", "A capped, V not");
    assert!(t.arms[0].display.starts_with('≥'), "capped rows print ≥");
    let t = report::build(&ids(), 60, &seq(&base, false, true, 60));
    assert!(t.comparisons[0].vacuous, "V capped");
    assert!(t.comparisons[0].display.starts_with('≥'));
    let t = report::build(&ids(), 60, &seq(&base, false, false, 30));
    assert!(t.comparisons[0].vacuous, "effective caps differ");
}

#[test]
fn a6_detects_3pct_with_1pct_noise_and_aa_shows_none() {
    let noise = [0.010, -0.008, 0.004, -0.010, 0.007, -0.003, 0.009, -0.006];
    let rounds: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * 1.03 * (1.0 + n))).collect();
    let t = report::build(&ids(), 60, &seq(&rounds, false, false, 60));
    let c = &t.comparisons[0];
    assert_eq!(c.verdict, "different", "{c:?}");
    assert!((c.ratio_pct.unwrap() - 3.0).abs() < 1.0, "{c:?}");
    let aa: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * (1.0 + n))).collect();
    let t = report::build(&ids(), 60, &seq(&aa, false, false, 60));
    assert_eq!(t.comparisons[0].verdict, "no_difference", "{:?}", t.comparisons[0]);
}

fn launch_dir(env: &Env, summary: serde_json::Value, play: &str, err: &str) -> std::path::PathBuf {
    let d = env.runs.path().join("2026-12-11").join("x-1-0");
    mbench_testkit::put(&d, "summary.json", serde_json::to_vec(&summary).unwrap());
    mbench_testkit::put(&d, r"logs\play.log", play);
    mbench_testkit::put(&d, r"logs\play.log.err", err);
    d
}

fn planned(env: &Env, c: &spec::Checked, arm: usize) -> Vec<String> {
    crate::plan::planned_env(&env.paths("ok", &[]), &c.arms[arm]).into_iter().map(|(n, v)| format!("{n}={v}")).collect()
}

#[test]
fn a6_env_mismatch_and_variant_not_applied() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let c = spec::check(&spec(&[("v", "xess")], 1, 10), &table::production()).unwrap();
    let t = table::production();
    let good_play = "[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: xess\n";
    // Valid variant launch.
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), good_play, &meter(&[40.0; 4]));
    assert!(measure::evaluate(&p, &c, &t, &c.arms[1], &d, Some(0)).ok());
    // ENV_MISMATCH: the recorded env differs from the planned env.
    let mut e = planned(&env, &c, 1);
    e[2] = "LARP_FRAME_RATE=120".into();
    let d = launch_dir(&env, serde_json::json!({ "env": e, "world_reached_s": 40 }), good_play, &meter(&[40.0; 4]));
    let fx = measure::evaluate(&p, &c, &t, &c.arms[1], &d, Some(0));
    assert!(fx.codes.contains(&"ENV_MISMATCH"));
    assert_eq!(fx.effective_cap, Some(120));
    // VARIANT_NOT_APPLIED: no canary, or the canary with larp's unknown-value line.
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), "[info] Config parameters:\n", &meter(&[40.0; 4]));
    assert!(measure::evaluate(&p, &c, &t, &c.arms[1], &d, Some(0)).codes.contains(&"VARIANT_NOT_APPLIED"));
    assert!(measure::canary_seen("x settings: 2 of 114 options set: upscaler=fsr, upscaler_mode=balanced\n", table::Canary::LarpOptionsSet, "picture", "upscaler", "fsr"));
    assert!(!measure::canary_seen("x settings: options set: upscaler=fsr\nsettings: `fsr` is not a value of upscaler (dlss, off), ignored\n", table::Canary::LarpOptionsSet, "picture", "upscaler", "fsr"));
    assert!(!measure::canary_seen("x options set: upscaler_mode=fsr\n", table::Canary::LarpOptionsSet, "picture", "upscaler", "fsr"));
    // Device lost and world not reached.
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 0), "world_reached_s": null }), "DXGI_ERROR_DEVICE_HUNG 0x887A0006\n", &meter(&[40.0; 4]));
    let fx = measure::evaluate(&p, &c, &t, &c.arms[0], &d, Some(0));
    assert!(fx.codes.contains(&"DEVICE_LOST") && fx.codes.contains(&"WORLD_NOT_REACHED"), "{fx:?}");
}

#[test]
fn a9_needles_never_reach_outputs() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let c = spec::check(&spec(&[("v", "xess")], 1, 10), &table::production()).unwrap();
    let mut needles = mbench_core::privacy::Needles::base();
    needles.add(NeedleKind::Username, "zedneedleuser");
    let mut e = planned(&env, &c, 0);
    e.push(r"LARP_EXTRA=C:\Users\zedneedleuser\secret".into());
    let d = launch_dir(&env, serde_json::json!({ "env": e, "world_reached_s": 40, "name": "zedneedleuser" }), "", &meter(&[40.0; 4]));
    let fx = measure::evaluate(&p, &c, &table::production(), &c.arms[0], &d, Some(0));
    let m = vec![Measured { slot: Slot { idx: 1, arm: 0, warmup: false, round: 0 }, facts: fx }];
    let t = report::build(&ids(), 60, &m);
    let out = mbench_testkit::temp();
    report::write(out.path(), &[], &needles, &t, &report::status_line("COMPLETE", 1, 0, &["ENV_MISMATCH"])).unwrap();
    for n in ["table.json", "report.html", "status.txt"] {
        let b = std::fs::read_to_string(out.path().join(n)).unwrap();
        assert!(!b.to_lowercase().contains("zedneedleuser") && !b.contains(r"C:\Users"), "{n}");
    }
    // A needle in a typed field (an arm id) fails the export closed.
    let t = report::build(&["a".into(), "zedneedleuser".into()], 60, &m);
    let out2 = mbench_testkit::temp();
    assert_eq!(report::write(out2.path(), &[], &needles, &t, "SWEEP COMPLETE\n").unwrap_err().code, "SWEEP_PRIVACY");
    assert_eq!(std::fs::read_dir(out2.path()).unwrap().count(), 0, "nothing written");
}

// ---- V1-1F.0: frame-generation mode ----

use crate::measure::FgMode;

fn fg_lines(vals: &[(&str, &str)]) -> String {
    vals.iter().map(|(k, v)| format!("[2026-12-11 18:34:43.283] [info] FrameGen.{k}: {v}\n")).collect()
}

const ON: [(&str, &str); 3] = [("Enabled", "true"), ("FGInput", "upscaler"), ("FGOutput", "xefg")];

#[test]
fn f0_fg_config_table() {
    let m = |t: &str| measure::fg_mode(t.as_bytes(), None);
    assert_eq!(m(&fg_lines(&ON)), FgMode::On);
    assert_eq!(m(&fg_lines(&[("Enabled", "True"), ("FGInput", "Upscaler"), ("FGOutput", "XeFG")])), FgMode::On);
    assert_eq!(m(&fg_lines(&[("Enabled", "false")])), FgMode::Off);
    assert_eq!(m(&fg_lines(&[("Enabled", "true"), ("FGInput", "nofg")])), FgMode::Off);
    assert_eq!(m(&fg_lines(&[("Enabled", "true"), ("FGInput", "upscaler"), ("FGOutput", "NoFG")])), FgMode::Off);
    assert_eq!(m(&fg_lines(&[("Enabled", "auto"), ("FGInput", "upscaler"), ("FGOutput", "xefg")])), FgMode::Unknown);
    assert_eq!(m(&fg_lines(&[("Enabled", "true"), ("FGInput", "upscaler")])), FgMode::Unknown);
    let two = format!("{}{}", fg_lines(&[("Enabled", "true")]), fg_lines(&[("Enabled", "false")]));
    assert_eq!(m(&two), FgMode::Unknown);
    assert_eq!(m("[2026-12-11 18:34:43.283] [info] nothing here\n"), FgMode::Unknown);
    let (on, off) = (fg_lines(&ON), fg_lines(&[("Enabled", "false")]));
    assert_eq!(measure::fg_mode(on.as_bytes(), Some(off.as_bytes())), FgMode::Unknown);
    assert_eq!(measure::fg_mode(b"x\n", Some(on.as_bytes())), FgMode::On);
    assert_eq!(measure::fg_mode(on.as_bytes(), None), FgMode::On);
    assert_eq!(measure::fg_mode(on.as_bytes(), Some(b"")), FgMode::On);
    assert_eq!(measure::fg_mode(on.as_bytes(), Some(on.as_bytes())), FgMode::On);
}

#[test]
fn f0_evaluate_records_fg() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let c = spec::check(&spec(&[("v", "xess")], 1, 10), &table::production()).unwrap();
    let t = table::production();
    let canary = "[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: xess\n";
    let with = format!("{canary}{}", fg_lines(&ON));
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), &with, &meter(&[40.0; 4]));
    let a = measure::evaluate(&p, &c, &t, &c.arms[1], &d, Some(0));
    assert_eq!(a.fg, FgMode::On);
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), canary, &meter(&[40.0; 4]));
    let b = measure::evaluate(&p, &c, &t, &c.arms[1], &d, Some(0));
    assert_eq!(b.fg, FgMode::Unknown);
    assert_eq!((a.fps, a.effective_cap, a.capped, &a.codes), (b.fps, b.effective_cap, b.capped, &b.codes));
}

fn fm(fps: f64, capped: bool, fg: FgMode) -> Facts {
    Facts { fg, ..f(fps, capped, 60) }
}

fn one_arm(facts: Vec<Facts>) -> report::Table {
    let m: Vec<Measured> = facts.into_iter().enumerate().map(|(i, f)| Measured { slot: Slot { idx: i, arm: 0, warmup: false, round: i as u32 }, facts: f }).collect();
    report::build(&["a".into()], 60, &m)
}

#[test]
fn f0_rows_and_labels() {
    let lab = "40.00 meter fps (displayed incl. generated; rendered unknown)";
    let t = one_arm(vec![fm(40.0, false, FgMode::On)]);
    assert_eq!((t.arms[0].fg_mode, t.arms[0].display.as_str()), ("on", lab));
    assert!(one_arm(vec![fm(40.0, true, FgMode::On)]).arms[0].display.starts_with("≥40.00 meter fps ("));
    let t = one_arm(vec![fm(40.0, false, FgMode::Off)]);
    assert_eq!((t.arms[0].fg_mode, t.arms[0].display.as_str()), ("off", "40.00"));
    assert_eq!(one_arm(vec![fm(40.0, false, FgMode::Unknown)]).arms[0].display, lab);
    let t = one_arm(vec![fm(40.0, false, FgMode::On), fm(40.0, false, FgMode::Off)]);
    assert_eq!((t.arms[0].fg_mode, t.arms[0].display.as_str()), ("mixed", lab));
    let t = one_arm(vec![]);
    assert_eq!((t.arms[0].fg_mode, t.arms[0].display.as_str()), ("unknown", "n/a"));
    for fg in [FgMode::On, FgMode::Unknown] {
        assert!(one_arm(vec![fm(40.0, false, fg)]).arms[0].display.parse::<f64>().is_err());
    }
}

#[test]
fn f0_numbers_unchanged() {
    let base = [(40.0, 41.0), (40.2, 41.1), (39.9, 41.2)];
    let noise = [0.010, -0.008, 0.004, -0.010, 0.007, -0.003, 0.009, -0.006];
    let r2: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * 1.03 * (1.0 + n))).collect();
    for (rounds, ac, vc) in [(&base[..], true, false), (&base[..], false, true), (&r2[..], false, false)] {
        let build = |fg: FgMode| {
            let mut m = seq(rounds, ac, vc, 60);
            for x in &mut m {
                x.facts.fg = fg;
            }
            report::build(&ids(), 60, &m)
        };
        let off = build(FgMode::Off);
        assert_eq!(off.schema, "mbench-sweep-table/3");
        for fg in [FgMode::On, FgMode::Unknown] {
            let t = build(fg);
            for (x, y) in off.arms.iter().zip(&t.arms) {
                assert_eq!((x.mean_meter_fps, x.capped, x.launches), (y.mean_meter_fps, y.capped, y.launches));
            }
            assert_eq!(off.comparisons, t.comparisons);
            assert_eq!(off.a_spread_pct, t.a_spread_pct);
        }
    }
}

#[test]
fn f0_cap_basis_and_limitations() {
    let two = |a: FgMode, b: FgMode| {
        let mut m = seq(&[(40.0, 41.0)], false, false, 60);
        for x in &mut m {
            x.facts.fg = if x.slot.arm == 0 { a } else { b };
        }
        report::build(&ids(), 60, &m)
    };
    let fg1 = "frame generation is on or unknown for at least one row";
    let fg2 = "the frame cap is checked against larp's meter fps";
    let fg3 = "the frame-generation mode differs between arms";
    let off = two(FgMode::Off, FgMode::Off);
    assert_eq!(off.cap_applies_to, "meter_fps");
    assert_eq!(off.limitations.len(), 3);
    let on = two(FgMode::On, FgMode::On);
    assert_eq!(on.cap_applies_to, "meter_fps");
    assert_eq!(on.limitations.len(), 5);
    assert!(on.limitations[3].starts_with(fg1) && on.limitations[4].starts_with(fg2));
    let mix = two(FgMode::On, FgMode::Off);
    assert_eq!(mix.limitations.len(), 6);
    assert!(mix.limitations[5].starts_with(fg3));
    let h = report::html(&on, "SWEEP COMPLETE");
    assert!(h.contains("checked against larp meter fps") && h.contains("<th>FG</th>"));
}

#[test]
fn f0_fg_value_never_copied() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let c = spec::check(&spec(&[("v", "xess")], 1, 10), &table::production()).unwrap();
    let mut needles = mbench_core::privacy::Needles::base();
    needles.add(NeedleKind::Username, "zedneedleuser");
    let play = "[2026-12-11 18:34:43.283] [info] FrameGen.Enabled: true\n[2026-12-11 18:34:43.283] [info] FrameGen.FGInput: upscaler\n[2026-12-11 18:34:43.283] [info] FrameGen.FGOutput: zedneedleuser\n";
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 0), "world_reached_s": 40 }), play, &meter(&[40.0; 4]));
    let fx = measure::evaluate(&p, &c, &table::production(), &c.arms[0], &d, Some(0));
    assert_eq!(fx.fg, FgMode::On);
    let m = vec![Measured { slot: Slot { idx: 1, arm: 0, warmup: false, round: 0 }, facts: fx }];
    let t = report::build(&ids(), 60, &m);
    let out = mbench_testkit::temp();
    report::write(out.path(), &[], &needles, &t, &report::status_line("COMPLETE", 1, 0, &[])).unwrap();
    for n in ["table.json", "report.html", "status.txt"] {
        let b = std::fs::read_to_string(out.path().join(n)).unwrap();
        assert!(!b.to_lowercase().contains("zedneedleuser"), "{n}");
    }
}

// ---- V1-1F.1: PresentMon evidence and the /3 table ----

use super::fg_tests::{pm_spec, pm_summary};
use crate::measure::{FgSource, MeterBasis};

/// The sweep folder and launch name the evidence tests use.
fn pm_place(env: &Env) -> (std::path::PathBuf, &'static str) {
    (env.runs.path().join("2026-12-11").join("sweep-x"), "x-1-0")
}

fn put_summary(sweep: &std::path::Path, name: &str, bytes: &[u8]) {
    mbench_testkit::put(&sweep.join("pm").join(name), "summary.json", bytes);
}

/// F-A8 (`f8_rows`), scope 6 option (a): `evaluate_with_pm` on a
/// `presentmon: true` spec gives the combined mode and the config mode; on a
/// `presentmon: false` spec it equals `evaluate` in every field and reads no
/// `pm\` path (a junk summary is planted).
#[test]
fn f8_rows() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let t = table::production();
    let canary = "[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: xess\n";
    let play = format!("{canary}{}", fg_lines(&ON));
    let (sweep, name) = pm_place(&env);
    let cp = spec::check(&pm_spec(&[("v", "xess")], 1, 10, true), &t).unwrap();
    let cn = spec::check(&pm_spec(&[("v", "xess")], 1, 10, false), &t).unwrap();
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &cp, 1), "world_reached_s": 40 }), &play, &meter(&[40.0; 4]));
    // With PresentMon: 2500 generated rows, config on → on, config+presentmon.
    put_summary(&sweep, name, &serde_json::to_vec(&pm_summary(name, 41.0, 82.0, 2500)).unwrap());
    let fx = measure::evaluate_with_pm(&p, &cp, &t, &cp.arms[1], &d, Some(0), &sweep, name);
    assert!(fx.ok(), "{fx:?}");
    let cfg = measure::fg_mode(play.as_bytes(), Some(meter(&[40.0; 4]).as_bytes()));
    assert_eq!(fx.fg_config, cfg);
    let obs = mbench_presentmon::fg::observed_fg(&pm_summary(name, 41.0, 82.0, 2500), name);
    assert_eq!((fx.fg, fx.fg_source, fx.fg_flag), measure::fg_combined(cfg, Some(obs)));
    assert_eq!((fx.fg, fx.fg_source), (FgMode::On, FgSource::ConfigPresentmon));
    assert_eq!((fx.rendered_fps, fx.displayed_fps), (Some(41.0), Some(82.0)));
    assert_eq!((fx.capped_meter, fx.capped_rendered, fx.capped), (false, Some(false), false));
    assert_eq!(fx.meter_basis, MeterBasis::Rendered);
    assert_eq!(fx.pm_code, None, "the runner sets pm_code");
    // Its meter fields equal evaluate's.
    let base = measure::evaluate(&p, &cp, &t, &cp.arms[1], &d, Some(0));
    assert_eq!((fx.fps, fx.effective_cap, fx.capped_meter, &fx.codes), (base.fps, base.effective_cap, base.capped, &base.codes));
    // Without PresentMon: equal to evaluate in every field, junk summary ignored.
    put_summary(&sweep, "x-1-1", b"{ not json");
    for nm in [name, "x-1-1"] {
        let a = measure::evaluate_with_pm(&p, &cn, &t, &cn.arms[1], &d, Some(0), &sweep, nm);
        assert_eq!(a, measure::evaluate(&p, &cn, &t, &cn.arms[1], &d, Some(0)));
        assert_eq!((a.fg_source, a.fg_flag, a.rendered_fps, a.meter_basis), (FgSource::Config, None, None, MeterBasis::Unknown));
    }
    // With PresentMon but no summary: PM_NOT_CAPTURED, config mode kept.
    let miss = measure::evaluate_with_pm(&p, &cp, &t, &cp.arms[1], &d, Some(0), &sweep, "x-9-0");
    assert_eq!(miss.codes, vec!["PM_NOT_CAPTURED"]);
    assert_eq!((miss.fg, miss.fg_source, miss.rendered_fps), (cfg, FgSource::Config, None));
    // A bound summary whose frame types do not count keeps the launch, flagged.
    let mut nft = pm_summary(name, 41.0, 41.0, 0);
    nft.frame_type_tracked = false;
    put_summary(&sweep, name, &serde_json::to_vec(&nft).unwrap());
    let f2 = measure::evaluate_with_pm(&p, &cp, &t, &cp.arms[1], &d, Some(0), &sweep, name);
    assert!(f2.ok(), "{f2:?}");
    assert_eq!((f2.fg, f2.fg_source, f2.fg_flag, f2.rendered_fps), (cfg, FgSource::Config, Some("PM_NO_FRAMETYPE"), None));
}

fn pmf(meter: f64, r: Option<f64>, dsp: Option<f64>, capped: bool, fg: FgMode, basis: MeterBasis) -> Facts {
    let capped_rendered = r.map(|x| measure::is_capped(x, Some(60)));
    Facts { fg, rendered_fps: r, displayed_fps: dsp, capped_rendered, capped: capped || capped_rendered == Some(true), capped_meter: capped, meter_basis: basis, fg_source: if r.is_some() { FgSource::Presentmon } else { FgSource::Config }, ..f(meter, capped, 60) }
}

fn arm_of(facts: Vec<Facts>, pm: bool) -> report::Table {
    let m: Vec<Measured> = facts.into_iter().enumerate().map(|(i, f)| Measured { slot: Slot { idx: i, arm: 0, warmup: false, round: i as u32 }, facts: f }).collect();
    report::build_pm(&["a".into()], 60, pm, &m)
}

/// F-A8: the table without and with PresentMon.
#[test]
fn f8_table_without_and_with_presentmon() {
    // Without PresentMon (`build` and `build_pm(.., false, ..)` equal).
    let m = seq(&[(40.0, 41.0)], false, false, 60);
    let mut on = m.clone();
    for x in &mut on {
        x.facts.fg = FgMode::On;
    }
    let b = report::build(&ids(), 60, &on);
    assert_eq!(b, report::build_pm(&ids(), 60, false, &on));
    assert_eq!(b.schema, "mbench-sweep-table/3");
    assert!(!b.presentmon && b.rendered_comparisons.is_none());
    assert_eq!(b.arms[0].display, "40.00 meter fps (displayed incl. generated; rendered unknown)");
    assert_eq!(report::build(&ids(), 60, &m).arms[0].display, "40.00");
    assert!(b.limitations[3].ends_with("(sweeps run no PresentMon)"));
    let j: serde_json::Value = serde_json::to_value(&b).unwrap();
    assert!(j.get("rendered_comparisons").is_none(), "absent from table.json");
    assert_eq!(j["presentmon"], false);
    let h = report::html(&b, "SWEEP COMPLETE");
    assert!(h.contains("checked against larp meter fps</p>") && h.contains("<th>mean fps</th><th>FG</th>") && !h.contains("<th>rendered fps</th>") && !h.contains("rendered fps: variant vs A"));
    // No duplicate FG field; the exact row keys.
    let mut keys: Vec<String> = j["arms"][0].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    let mut want = vec!["id", "launches", "mean_meter_fps", "capped", "display", "fg_mode", "fg_sources", "fg_flags", "pm_launches", "mean_rendered_fps", "mean_displayed_fps", "meter_basis"];
    want.sort();
    assert_eq!(keys, want);
    // With PresentMon.
    let t = arm_of(vec![pmf(40.0, Some(41.0), Some(82.0), false, FgMode::On, MeterBasis::Rendered), pmf(40.4, Some(41.0), Some(82.0), false, FgMode::On, MeterBasis::Rendered)], true);
    let a = &t.arms[0];
    assert_eq!((a.mean_rendered_fps, a.mean_displayed_fps, a.pm_launches), (Some(41.0), Some(82.0), 2));
    assert_eq!(a.display, "41.00 rendered / 82.00 displayed (PresentMon)");
    assert_eq!((a.meter_basis, a.fg_sources.clone()), ("rendered", vec!["presentmon"]));
    let t = arm_of(vec![pmf(40.0, Some(41.0), Some(82.0), true, FgMode::On, MeterBasis::Rendered), pmf(40.0, Some(41.0), Some(82.0), false, FgMode::On, MeterBasis::Rendered)], true);
    assert_eq!(t.arms[0].display, "≥41.00 rendered / 82.00 displayed (PresentMon)");
    // One launch without a capture: no PresentMon means, the kept label.
    let t = arm_of(vec![pmf(40.0, Some(41.0), Some(82.0), false, FgMode::On, MeterBasis::Rendered), pmf(40.0, None, None, false, FgMode::On, MeterBasis::Unknown)], true);
    let a = &t.arms[0];
    assert_eq!((a.mean_rendered_fps, a.mean_displayed_fps, a.pm_launches, a.meter_basis), (None, None, 1, "unknown"));
    assert_eq!(a.display, "40.00 meter fps (displayed incl. generated; rendered unknown)");
    assert_eq!(a.fg_sources, vec!["config", "presentmon"]);
    // Limitation counts 4 / 6 / 7 and their texts.
    let two = |x: FgMode, y: FgMode| {
        let mut m = seq(&[(40.0, 41.0)], false, false, 60);
        for k in &mut m {
            k.facts.fg = if k.slot.arm == 0 { x } else { y };
        }
        (report::build_pm(&ids(), 60, true, &m), report::build(&ids(), 60, &m))
    };
    let (off_p, off_n) = two(FgMode::Off, FgMode::Off);
    let (on_p, on_n) = two(FgMode::On, FgMode::On);
    let (mix_p, mix_n) = two(FgMode::On, FgMode::Off);
    assert_eq!((off_p.limitations.len(), on_p.limitations.len(), mix_p.limitations.len()), (4, 6, 7));
    assert_eq!((off_n.limitations.len(), on_n.limitations.len(), mix_n.limitations.len()), (3, 5, 6));
    let l4 = "frame generation is on or unknown for at least one row: larp's meter fps there may count generated frames; rendered fps is shown only for arms whose every measured launch has a counting PresentMon capture";
    assert_eq!(on_p.limitations[3], l4);
    assert_eq!(on_p.limitations[3][..on_p.limitations[3].find(':').unwrap()], on_n.limitations[3][..on_n.limitations[3].find(':').unwrap()]);
    for t in [&off_p, &on_p, &mix_p] {
        assert!(!t.limitations.iter().any(|l| l.contains("sweeps run no PresentMon")));
        assert_eq!(*t.limitations.last().unwrap(), report::L7_PM, "L7 last");
        assert_eq!(t.cap_applies_to, "meter_fps,rendered_fps");
    }
    assert_eq!(&off_p.limitations[..3], &off_n.limitations[..3], "L1-L3");
    assert_eq!(on_p.limitations[4], on_n.limitations[4], "L5");
    assert_eq!((&mix_p.limitations[4], &mix_p.limitations[5]), (&mix_n.limitations[4], &mix_n.limitations[5]), "L5, L6");
    let h = report::html(&on_p, "SWEEP COMPLETE");
    assert!(h.contains("checked against larp meter fps and PresentMon rendered fps"));
    assert!(h.contains("<th>mean fps</th><th>rendered fps</th><th>displayed fps</th><th>FG</th>"));
    assert!(h.contains("<p>rendered fps: variant vs A</p>"));
    // meter_basis cases.
    assert_eq!(measure::meter_basis(Some(40.0), Some(41.0), Some(82.0)), MeterBasis::Rendered);
    assert_eq!(measure::meter_basis(Some(80.0), Some(41.0), Some(82.0)), MeterBasis::Displayed);
    assert_eq!(measure::meter_basis(Some(40.0), Some(40.5), Some(41.0)), MeterBasis::Indistinct);
    assert_eq!(measure::meter_basis(Some(60.0), Some(41.0), Some(82.0)), MeterBasis::Neither);
    assert_eq!(measure::meter_basis(None, Some(41.0), Some(82.0)), MeterBasis::Unknown);
    assert_eq!(measure::meter_basis(Some(40.0), None, Some(82.0)), MeterBasis::Unknown);
    assert_eq!(measure::meter_basis(Some(40.0), Some(f64::NAN), Some(40.5)), MeterBasis::Displayed, "a NaN never matches");
}

/// F-A8: on the V1-1 `a6_*` fixtures every numeric value is unchanged
/// through `build` and `build_pm(.., true, ..)`.
#[test]
fn f8_a6_numbers_unchanged_with_presentmon() {
    let base = [(40.0, 41.0), (40.2, 41.1), (39.9, 41.2)];
    let noise = [0.010, -0.008, 0.004, -0.010, 0.007, -0.003, 0.009, -0.006];
    let r2: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * 1.03 * (1.0 + n))).collect();
    for (rounds, ac, vc, vcap) in [(&base[..], true, false, 60), (&base[..], false, true, 60), (&base[..], false, false, 30), (&r2[..], false, false, 60)] {
        let m = seq(rounds, ac, vc, vcap);
        let (a, b) = (report::build(&ids(), 60, &m), report::build_pm(&ids(), 60, true, &m));
        for (x, y) in a.arms.iter().zip(&b.arms) {
            assert_eq!((x.mean_meter_fps, x.capped, x.launches), (y.mean_meter_fps, y.capped, y.launches));
        }
        assert_eq!(a.comparisons, b.comparisons);
        assert_eq!(a.a_spread_pct, b.a_spread_pct);
        assert_eq!(b.schema, "mbench-sweep-table/3");
    }
}

/// F-A9 (`f9_cap_basis`).
#[test]
fn f9_cap_basis() {
    let m = seq(&[(40.0, 41.0)], false, false, 60);
    assert_eq!(report::build(&ids(), 60, &m).cap_applies_to, "meter_fps");
    assert_eq!(report::build_pm(&ids(), 60, true, &m).cap_applies_to, "meter_fps,rendered_fps");
    // Through the evidence step: meter 50 / rendered 58 is capped (rendered);
    // meter 58 / rendered 40 is capped (meter).
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let t = table::production();
    let c = spec::check(&pm_spec(&[("v", "xess")], 1, 10, true), &t).unwrap();
    let canary = "[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: xess\n";
    let (sweep, name) = pm_place(&env);
    for (mf, rf, why) in [(50.0, 58.0, "rendered"), (58.0, 40.0, "meter")] {
        let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), canary, &meter(&[mf; 4]));
        put_summary(&sweep, name, &serde_json::to_vec(&pm_summary(name, rf, rf, 2500)).unwrap());
        let fx = measure::evaluate_with_pm(&p, &c, &t, &c.arms[1], &d, Some(0), &sweep, name);
        assert!(fx.capped, "{why}: {fx:?}");
        assert_eq!((fx.capped_meter, fx.capped_rendered), if why == "rendered" { (false, Some(true)) } else { (true, Some(false)) });
    }
    // Rendered comparisons: a 3% effect with 1% noise; none on A/A.
    let noise = [0.010, -0.008, 0.004, -0.010, 0.007, -0.003, 0.009, -0.006];
    let with_r = |rounds: &[(f64, f64)]| {
        let mut m = seq(rounds, false, false, 60);
        for x in &mut m {
            let v = x.facts.fps.unwrap();
            x.facts.rendered_fps = Some(v);
            x.facts.displayed_fps = Some(2.0 * v);
            x.facts.fps = Some(40.0);
        }
        report::build_pm(&ids(), 60, true, &m)
    };
    let r3: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * 1.03 * (1.0 + n))).collect();
    let t = with_r(&r3);
    let rc = &t.rendered_comparisons.as_ref().unwrap()[0];
    assert_eq!(rc.verdict, "different", "{rc:?}");
    assert!((rc.ratio_pct.unwrap() - 3.0).abs() < 1.0, "{rc:?}");
    assert_eq!(t.comparisons[0].ratio_pct, Some(0.0), "the meter numbers are flat here");
    let aa: Vec<(f64, f64)> = noise.iter().enumerate().map(|(i, n)| (40.0 * (1.0 + noise[(i + 3) % 8]), 40.0 * (1.0 + n))).collect();
    assert_eq!(with_r(&aa).rendered_comparisons.unwrap()[0].verdict, "no_difference");
    assert!(report::html(&t, "SWEEP COMPLETE").contains("checked against"));
}

/// F-A10 (SR-1F-5a): the launch fails `PM_NOT_CAPTURED` when the summary
/// (the final component) is a reparse point, is 256 KiB + 1 bytes, has an
/// unknown field, another launch id, or `External` provenance.
#[test]
fn f10_untrusted_summary_cases() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let t = table::production();
    let c = spec::check(&pm_spec(&[("v", "xess")], 1, 10, true), &t).unwrap();
    let canary = "[info] Config parameters:\n[info] Upscalers.Dx12Upscaler: xess\n";
    let d = launch_dir(&env, serde_json::json!({ "env": planned(&env, &c, 1), "world_reached_s": 40 }), canary, &meter(&[40.0; 4]));
    let (sweep, name) = pm_place(&env);
    let good = serde_json::to_vec(&pm_summary(name, 41.0, 82.0, 2500)).unwrap();
    let eval = || measure::evaluate_with_pm(&p, &c, &t, &c.arms[1], &d, Some(0), &sweep, name);
    put_summary(&sweep, name, &good);
    assert!(eval().ok(), "the good summary counts");
    // 256 KiB + 1 bytes (valid JSON padded with spaces).
    let mut big = good.clone();
    big.resize(256 * 1024 + 1, b' ');
    put_summary(&sweep, name, &big);
    assert_eq!(eval().codes, vec!["PM_NOT_CAPTURED"], "oversize");
    let mut exact = good.clone();
    exact.resize(256 * 1024, b' ');
    put_summary(&sweep, name, &exact);
    assert!(eval().ok(), "exactly 256 KiB is read");
    // An unknown field.
    let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
    v["path"] = serde_json::json!("x");
    put_summary(&sweep, name, &serde_json::to_vec(&v).unwrap());
    assert_eq!(eval().codes, vec!["PM_NOT_CAPTURED"], "unknown field");
    // Another launch id; External provenance; an inconsistent summary.
    put_summary(&sweep, name, &serde_json::to_vec(&pm_summary("x-2-0", 41.0, 82.0, 2500)).unwrap());
    let fx = eval();
    assert_eq!((fx.codes.clone(), fx.fg_flag), (vec!["PM_NOT_CAPTURED"], Some("PM_LAUNCH_MISMATCH")), "launch id");
    let mut ext = pm_summary(name, 41.0, 82.0, 2500);
    ext.provenance = mbench_core::pm::PmProvenance::External;
    put_summary(&sweep, name, &serde_json::to_vec(&ext).unwrap());
    assert_eq!(eval().codes, vec!["PM_NOT_CAPTURED"], "External");
    let mut bad = pm_summary(name, 41.0, 82.0, 2500);
    bad.n_rows += 1;
    put_summary(&sweep, name, &serde_json::to_vec(&bad).unwrap());
    assert_eq!(eval().codes, vec!["PM_NOT_CAPTURED"], "check_invariants");
    // A reparse point as the final component: a directory junction (no
    // privilege needed) and, where this account may create one, a file
    // symbolic link to the good summary.
    let other = mbench_testkit::temp();
    mbench_testkit::put(other.path(), "summary.json", &good);
    let jname = "x-3-0";
    mbench_testkit::mkdir(&sweep.join("pm"), jname);
    mbench_testkit::junction(&sweep.join("pm").join(jname).join("summary.json"), other.path());
    assert_eq!(measure::evaluate_with_pm(&p, &c, &t, &c.arms[1], &d, Some(0), &sweep, jname).codes, vec!["PM_NOT_CAPTURED"], "junction");
    let sname = "x-4-0";
    let sdir = mbench_testkit::mkdir(&sweep.join("pm"), sname);
    let mut good4 = pm_summary(sname, 41.0, 82.0, 2500);
    good4.launch_id = mbench_core::SafeToken::new(sname);
    mbench_testkit::put(other.path(), "s4.json", serde_json::to_vec(&good4).unwrap());
    let st = std::process::Command::new("cmd").arg("/c").arg("mklink").arg(sdir.join("summary.json")).arg(other.path().join("s4.json")).output().unwrap();
    if st.status.success() {
        assert_eq!(measure::evaluate_with_pm(&p, &c, &t, &c.arms[1], &d, Some(0), &sweep, sname).codes, vec!["PM_NOT_CAPTURED"], "file symlink");
    } else {
        eprintln!("skipped (file symlink case): this account may not create symbolic links (no symbolic-link privilege / Developer Mode); the junction case covers the reparse refusal");
    }
}

/// F-A10 (`f10_create_pm_dir_vectors`, SR-1F-9): `durable::create_pm_dir`
/// over path vectors in a temp runs root; `check_pm_dir` refuses a junction
/// swapped in after creation.
#[test]
fn f10_create_pm_dir_vectors() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let sweep = mbench_testkit::mkdir(env.runs.path(), r"2026-12-11\sweep-x");
    let d = crate::durable::create_pm_dir(&p, &sweep, "abcd1234-1-0").unwrap();
    assert_eq!(d, sweep.join("pm").join("abcd1234-1-0"));
    assert!(d.is_dir());
    crate::durable::check_pm_dir(&p, &d).unwrap();
    assert_eq!(crate::durable::create_pm_dir(&p, &sweep, "abcd1234-1-0").unwrap_err().code, "SWEEP_OUTPUT_EXISTS");
    assert!(crate::durable::create_pm_dir(&p, &sweep, "abcd1234-2-0").is_ok(), "pm\\ already present (resume)");
    let outside = mbench_testkit::temp();
    let refused: Vec<(&str, std::path::PathBuf)> = vec![
        ("the test root", env.root.path().to_path_buf()),
        ("under the test root", env.root.path().join("bin")),
        ("outside the test copy", std::path::PathBuf::from(r"C:\MedusaBenchTest\Games\main\x")),
        ("unnormalisable", std::path::PathBuf::from(r"\\srv\share\runs\x")),
        ("outside runs", outside.path().join("sweep-y")),
    ];
    for (what, s) in refused {
        let before = mbench_testkit::snapshot(env.root.path());
        assert_eq!(crate::durable::create_pm_dir(&p, &s, "abcd1234-1-0").unwrap_err().code, "SWEEP_PATH_REFUSED", "{what}");
        assert!(!s.join("pm").exists(), "{what}: nothing created");
        assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "{what}");
    }
    assert!(mbench_testkit::walk(outside.path()).is_empty());
    for bad in ["", "..", r"a\b", "a/b", "A-1-0"] {
        assert_eq!(crate::durable::create_pm_dir(&p, &sweep, bad).unwrap_err().code, "SWEEP_PATH_REFUSED", "{bad:?}");
    }
    // A junction swapped in at pm\<name> after creation.
    let swapped = sweep.join("pm").join("abcd1234-5-0");
    let target = mbench_testkit::temp();
    mbench_testkit::junction(&swapped, target.path());
    assert_eq!(crate::durable::check_pm_dir(&p, &swapped).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(crate::durable::create_pm_dir(&p, &sweep, "abcd1234-5-0").unwrap_err().code, "SWEEP_OUTPUT_EXISTS");
    assert!(mbench_testkit::walk(target.path()).is_empty());
}

/// F-A10: `a9_needles_never_reach_outputs` extended with PresentMon fields
/// (a separate case, so the V1-1 test stays byte-identical): the /3 table
/// with PresentMon carries codes, ids and numbers only.
#[test]
fn a9_needles_never_reach_outputs_with_presentmon() {
    let mut needles = mbench_core::privacy::Needles::base();
    needles.add(NeedleKind::Username, "zedneedleuser");
    let mut fx = pmf(40.0, Some(41.0), Some(82.0), false, FgMode::On, MeterBasis::Rendered);
    fx.fg_flag = Some("FG_CONFIG_MISMATCH");
    fx.pm_code = Some("OK");
    let m = vec![Measured { slot: Slot { idx: 1, arm: 0, warmup: false, round: 0 }, facts: fx }];
    let t = report::build_pm(&ids(), 60, true, &m);
    let out = mbench_testkit::temp();
    report::write(out.path(), &[], &needles, &t, &report::status_line("COMPLETE", 1, 0, &["PM_NOT_CAPTURED"])).unwrap();
    for n in ["table.json", "report.html", "status.txt"] {
        let b = std::fs::read_to_string(out.path().join(n)).unwrap();
        assert!(!b.to_lowercase().contains("zedneedleuser") && !b.contains(r"C:\Users") && !b.contains(":\\"), "{n}");
    }
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.path().join("table.json")).unwrap()).unwrap();
    assert_eq!(j["arms"][0]["mean_rendered_fps"], 41.0);
    assert_eq!(j["arms"][0]["fg_flags"], serde_json::json!(["FG_CONFIG_MISMATCH"]));
    // A needle in a typed field still fails closed.
    let t = report::build_pm(&["a".into(), "zedneedleuser".into()], 60, true, &m);
    let out2 = mbench_testkit::temp();
    assert_eq!(report::write(out2.path(), &[], &needles, &t, "SWEEP COMPLETE\n").unwrap_err().code, "SWEEP_PRIVACY");
}
