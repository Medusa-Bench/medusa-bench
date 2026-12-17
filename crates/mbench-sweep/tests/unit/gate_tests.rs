// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1G: the real V1-P arm gate (`state_with_gate`) over a fake test-copy
//! package with fixture pins, fed through the seam into `run`, `resume`,
//! `plan` and `pins-capture` (G-A1, G-A1b/c/d, G-A5, G-A6, G-A7, G-A9).
//! Every file lives under testkit temp dirs; nothing here reads or writes
//! the real test copy, and no test reaches the production gate.

use super::*;
use crate::armgate::{self, ArmGateSeam};
use crate::runner::{self, Ctx};
use crate::{capture, durable, RunId};
use mbench_runtime::TestCopyPins;
use mbench_testkit as tk;
use mbench_vicehook::state::{self, Arm, VhEnv};
use mbench_vicehook::{manifest, Pin};
use std::cell::Cell;
use std::path::PathBuf;

/// A fake test copy that is a larp package: the sweep fixture INI files,
/// `bin\larp.exe`, `fakenvapi.ini`, a known-build title exe outside the
/// root, empty `%LOCALAPPDATA%` / `%TEMP%` stand-ins, and V1-P pins
/// captured from the tree itself (read-only).
struct Gated {
    env: Env,
    side: tk::TempDir,
    venv: VhEnv,
    vpins: TestCopyPins,
}

impl Gated {
    fn new() -> Gated {
        let env = Env::new();
        let side = tk::temp();
        let root = env.root.path();
        tk::put(root, r"bin\larp.exe", "x");
        tk::put(root, r"bin\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
        tk::put(root, "BUILD.txt", "LarpCity v9.9.9 - Windows AMD [Test] (FULL)\n");
        let game = side.path().join("Game");
        tk::put(&game, "game_scarlett_master.exe", tk::vh::game_exe(mbench_vicehook::pin::VH_KNOWN_BUILD));
        tk::put(root, "game-dir.txt", format!("{}\r\n", game.display()));
        let la = tk::mkdir(side.path(), "LocalAppData");
        let temp = tk::mkdir(side.path(), "Temp");
        let venv = VhEnv { host: mbench_detect::scan::HostEnv { local_appdata: Some(la), ..Default::default() }, temp: Some(temp) };
        let vpins = TestCopyPins::parse(&manifest::capture(root, Some(&game.join("game_scarlett_master.exe"))).expect("capture")).expect("pins");
        Gated { env, side, venv, vpins }
    }

    fn la(&self) -> PathBuf {
        self.side.path().join("LocalAppData")
    }

    fn title(&self) -> PathBuf {
        self.side.path().join("Game").join("game_scarlett_master.exe")
    }

    /// The real gate for `arm` with these pins and this ViceHook pin.
    fn report(&self, arm: Arm, pins: &TestCopyPins, pin: &Pin) -> state::Report {
        let root = state::check_package(self.env.root.path()).expect("package");
        state::state_with_gate(&root, &self.venv, pin, None, arm, pins, "digest")
    }

    /// The seam: the real gate (arm `sweep`) through `armgate::decide`.
    fn seam(&self, pins: TestCopyPins) -> ArmGateSeam<'_> {
        Box::new(move || armgate::decide(&self.report(Arm::Sweep, &pins, &Pin::VICEHOOK).arm_gate))
    }

    /// A context with the real gate, the fixture config-baseline pins and
    /// the V1-P pins of this tree.
    fn ctx<'a>(&'a self, seam: ArmGateSeam<'a>) -> Ctx<'a> {
        let mut c = Ctx::for_test(self.env.paths("ok", &[]), crate::table::production(), fixture_pins(), &NotElevated, mbench_core::privacy::Needles::base(), Some(seam));
        c.vp_optiscaler_ini = self.vpins.optiscaler_ini.clone();
        c.vp_optiscaler_ini_sweep_masked = self.vpins.optiscaler_ini_sweep_masked.clone();
        c
    }
}

fn zero(ctx: &Ctx) {
    assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0), "writes, spawns");
}

fn empty_pins() -> TestCopyPins {
    TestCopyPins { manifest: vec![], mutable: vec![], larp_exe: None, title_exe: None, optiscaler_ini: None, fakenvapi_ini: None, optiscaler_ini_sweep_masked: None }
}

fn refused_clause(e: &crate::Refusal) -> String {
    assert_eq!(e.code, "ARM_GATE_REFUSED", "{e}");
    e.detail.clone()
}

// ------------------------------------------------------------- G-A1

#[test]
fn g_a1_full_match_proceeds_to_the_fake_tool() {
    let _g = shared();
    let g = Gated::new();
    assert_eq!(g.report(Arm::Sweep, &g.vpins, &Pin::VICEHOOK).arm_gate.failed_clauses, Vec::<&str>::new());
    let ctx = g.ctx(g.seam(g.vpins.clone()));
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    assert!(ctx.counters.spawns.get() > 0);
    assert_eq!(g.env.opti(), OPTI.as_bytes(), "restored");
    let plan = runner::plan(&ctx, &spec(&[("v", "xess")], 1, 20)).unwrap();
    assert!(plan.contains("launch decision: PROCEED"), "{plan}");
}

/// One fixture per clause, in the fixed order (empty pins, (a)-(f)): each
/// makes `sweep run` refuse `ARM_GATE_REFUSED` with that clause first,
/// before any write and any spawn.
#[test]
fn g_a1_each_clause_refuses_before_any_write() {
    let _g = shared();
    type Change = fn(&Gated, &mut TestCopyPins);
    let cases: [(&str, Change); 7] = [
        ("pins", |_, p| *p = empty_pins()),
        ("a", |g, _| {
            tk::vh::mods_file(&g.env.root.path().join("mods"), "x.asi", "x");
        }),
        ("b", |g, _| {
            tk::put(g.env.root.path(), r"bin\dxgi.dll", tk::optiscaler_dll());
        }),
        ("c", |g, _| {
            tk::put(g.env.root.path(), r"mfg\unlocker.bin", "x");
        }),
        ("d", |g, _| {
            tk::put(g.env.root.path(), r"bin\extra.dat", "x");
        }),
        ("e", |g, _| {
            let mut t = std::fs::read(g.title()).unwrap();
            t.push(0);
            tk::put(&g.side.path().join("Game"), "game_scarlett_master.exe", t);
        }),
        ("f", |g, _| {
            tk::put(g.env.root.path(), r"bin\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=1\r\n");
        }),
    ];
    for (clause, change) in cases {
        let g = Gated::new();
        let mut pins = g.vpins.clone();
        change(&g, &mut pins);
        let first = g.report(Arm::Sweep, &pins, &Pin::VICEHOOK).arm_gate.failed_clause;
        assert_eq!(first, Some(clause), "fixture for {clause}");
        let ctx = g.ctx(g.seam(pins));
        let before = g.env.snapshot();
        let e = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err();
        assert!(refused_clause(&e).starts_with(&format!("failed clause {clause}")), "{clause}: {e}");
        zero(&ctx);
        assert_eq!(g.env.snapshot(), before, "{clause}: nothing written");
        let plan = runner::plan(&ctx, &spec(&[("v", "xess")], 1, 20)).unwrap();
        assert!(plan.contains("launch decision: ARM_GATE_REFUSED"), "{clause}: {plan}");
    }
}

/// D1-4: `INSTALLED` and a `PINNED_DIRECTOR`-shaped mods folder each refuse (a).
#[test]
fn g_a1b_installed_and_director_shaped_refuse_a() {
    let _g = shared();
    let dll = tk::vh::vh_like_dll();
    let pin = Pin { size: dll.len() as u64, sha256: crate::sha256(&dll), ..Pin::VICEHOOK };
    for director in [false, true] {
        let g = Gated::new();
        tk::vh::mods_file(&g.env.root.path().join("mods"), "ViceHook.dll", &dll);
        if director {
            tk::vh::mods_file(&g.env.root.path().join("mods").join("plugins"), "lb_hook_v1.dll", "x");
        }
        let verdict = g.report(Arm::Sweep, &g.vpins, &pin).verdict;
        assert_eq!(verdict == state::Verdict::Installed, !director, "{verdict:?}");
        let pins = g.vpins.clone();
        let gr = &g;
        let seam: ArmGateSeam = Box::new(move || armgate::decide(&gr.report(Arm::Sweep, &pins, &pin).arm_gate));
        let ctx = g.ctx(seam);
        let before = g.env.snapshot();
        let e = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err();
        assert!(refused_clause(&e).starts_with("failed clause a"), "{e}");
        zero(&ctx);
        assert_eq!(g.env.snapshot(), before);
    }
}

/// D1-4 / SECV1G-8: the gate runs on `resume` as well as `run`; a fixture
/// that fails only after the first launch's apply refuses before the second
/// spawn, restores, stops, and leaves no `Started` record for the refused
/// launch; every spawn carries `-SweepId <runid>`.
#[test]
fn g_a1c_resume_and_per_spawn_gate() {
    let _g = shared();
    // resume: a failing fixture refuses before any write.
    let g = Gated::new();
    tk::vh::mods_file(&g.env.root.path().join("mods"), "x.asi", "x");
    let ctx = g.ctx(g.seam(g.vpins.clone()));
    let before = g.env.snapshot();
    let e = runner::resume(&ctx, &spec(&[("v", "xess")], 1, 20), &RunId::parse(RUN).unwrap(), false).unwrap_err();
    assert!(refused_clause(&e).starts_with("failed clause a"), "{e}");
    zero(&ctx);
    assert_eq!(g.env.snapshot(), before);

    // Per spawn: call 1 = preflight, call 2 = before spawn 1, call 3 = before spawn 2.
    let g = Gated::new();
    let calls = Cell::new(0usize);
    let pins = g.vpins.clone();
    let seam: ArmGateSeam = Box::new(|| {
        calls.set(calls.get() + 1);
        if calls.get() == 3 {
            // A foreign per-user mods folder appears (outside the fake root).
            tk::vh::mods_file(&g.la().join("larp").join("mods"), "x.asi", "x");
        }
        armgate::decide(&g.report(Arm::Sweep, &pins, &Pin::VICEHOOK).arm_gate)
    });
    let ctx = g.ctx(seam);
    let pre_root = mbench_testkit::snapshot(g.env.root.path());
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap();
    assert_eq!(o.state, "STOPPED", "{o:?}");
    assert!(o.codes.contains(&"ARM_GATE_REFUSED"), "{o:?}");
    assert_eq!(calls.get(), 3);
    assert_eq!(ctx.counters.spawns.get(), 1, "refused before the second spawn");
    assert_eq!(mbench_testkit::snapshot(g.env.root.path()), pre_root, "fake tree byte-identical to pre-sweep");
    assert!(!g.env.runs.path().join("sweep-armed.json").exists(), "restored; marker removed");
    let dir = mbench_testkit::walk(g.env.runs.path()).into_iter().find(|p| p.file_name().is_some_and(|n| n == "journal.jsonl")).unwrap();
    let j = durable::parse_journal(&std::fs::read(dir).unwrap(), 1000).unwrap();
    let started = j.records.iter().filter(|r| matches!(r, durable::Record::Started { .. })).count();
    assert_eq!(started, 1, "no Started record for the refused launch");
    let argv: Vec<String> = mbench_testkit::walk(g.env.runs.path()).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "args.txt")).map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert_eq!(argv.len(), 1);
    assert!(argv[0].contains(&format!("-SweepId\n{}", o.run.hex())), "{}", argv[0]);
}

/// SECV1G-2: a pre-edit `OptiScaler.ini` that passes arm `sweep` (masked)
/// but is not the V1-P whole-file pin refuses `run` and `resume` (f) with
/// nothing written; an absent pin refuses the same way.
#[test]
fn g_a1d_pre_edit_whole_file_pin() {
    let _g = shared();
    let g = Gated::new();
    let pins = g.vpins.clone();
    tk::put(g.env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    assert_eq!(g.report(Arm::Sweep, &pins, &Pin::VICEHOOK).arm_gate.failed_clauses, Vec::<&str>::new(), "the masked gate passes on xess");
    let ctx = g.ctx(g.seam(pins.clone()));
    let before = g.env.snapshot();
    let s = spec(&[("v", "fsr22")], 1, 20);
    let e = runner::run(&ctx, &s, false).unwrap_err();
    assert!(refused_clause(&e).starts_with("failed clause f"), "{e}");
    zero(&ctx);
    assert_eq!(g.env.snapshot(), before);
    assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: ARM_GATE_REFUSED"));
    // resume on a fixture run: a real run killed after its first launch,
    // recovered (file back at fsr31), then the file changed to xess.
    let g = Gated::new();
    let mut ctx = g.ctx(g.seam(g.vpins.clone()));
    ctx.kill_after_launch = Some(1);
    let s = spec(&[("v", "xess")], 1, 20);
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, runner::TEST_KILLED);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(g.env.runs.path().join("sweep-armed.json")).unwrap()).unwrap();
    let run = RunId::parse(v["run_id"].as_str().unwrap()).unwrap();
    runner::recover(&ctx).unwrap();
    assert_eq!(g.env.opti(), OPTI.as_bytes());
    tk::put(g.env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let ctx = g.ctx(g.seam(g.vpins.clone()));
    let before = g.env.snapshot();
    let e = runner::resume(&ctx, &s, &run, false).unwrap_err();
    assert!(refused_clause(&e).starts_with("failed clause f"), "{e}");
    zero(&ctx);
    assert_eq!(g.env.snapshot(), before);
    // Back at the pinned bytes, the same resume proceeds.
    tk::put(g.env.root.path(), r"bin\OptiScaler.ini", OPTI);
    let o = runner::resume(&ctx, &s, &run, false).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    // An absent V1-P whole-file pin refuses (fail closed), on the matching file too.
    let g = Gated::new();
    let mut ctx = g.ctx(g.seam(g.vpins.clone()));
    ctx.vp_optiscaler_ini = None;
    let before = g.env.snapshot();
    let e = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err();
    assert!(refused_clause(&e).starts_with("failed clause f"), "{e}");
    zero(&ctx);
    assert_eq!(g.env.snapshot(), before);
}

// ------------------------------------------------------------- G-A9

/// Refusals carry clause letters and codes only: a planted extra `bin\`
/// file name appears nowhere in the runner's output.
#[test]
fn g_a9_no_file_name_in_refusals() {
    let _g = shared();
    let g = Gated::new();
    tk::put(g.env.root.path(), r"bin\secret-needle-name.dll", "x");
    let ctx = g.ctx(g.seam(g.vpins.clone()));
    let s = spec(&[("v", "xess")], 1, 20);
    let e = runner::run(&ctx, &s, false).unwrap_err().to_string();
    let plan = runner::plan(&ctx, &s).unwrap();
    for out in [&e, &plan] {
        assert!(!out.to_lowercase().contains("secret-needle"), "{out}");
    }
    // (The plan names the fake root only through the fake tool's fixed args.)
    assert!(!e.contains(&g.env.root.path().display().to_string()), "{e}");
    assert!(e.starts_with("ARM_GATE_REFUSED: failed clause d"), "{e}");
    let mut pins = g.vpins.clone();
    pins.optiscaler_ini_sweep_masked = None;
    let e = armgate::decide(&g.report(Arm::Sweep, &pins, &Pin::VICEHOOK).arm_gate).unwrap_err().to_string();
    assert!(e.contains("SWEEP_MASK_UNPINNED") && !e.to_lowercase().contains("secret-needle"), "{e}");
}

/// `decide` maps only `PROCEED` for arm `sweep` to `Ok`.
#[test]
fn decide_maps_only_sweep_proceed() {
    use mbench_vicehook::state::{ArmGate, GateResult};
    let ok = ArmGate { trust_tier: Some(mbench_vicehook::record::TrustTier::Pinned), ..ArmGate::new(Some(Arm::Sweep), GateResult::Proceed, vec![], vec![]) };
    assert!(armgate::decide(&ok).is_ok());
    for g in [
        ArmGate::not_evaluated(),
        ArmGate { arm: Some(Arm::None), ..ok.clone() },
        ArmGate { arm: Some(Arm::Vicehook), ..ok.clone() },
        ArmGate { arm: None, ..ok.clone() },
        ArmGate { failed_clause: Some("f"), ..ok.clone() },
        ArmGate { failed_clauses: vec!["f"], ..ok.clone() },
        ArmGate { result: GateResult::ArmGateRefused, failed_clause: Some("f"), failed_clauses: vec!["f"], codes: vec!["SWEEP_MASK_VALUE"], ..ok.clone() },
        ArmGate { result: GateResult::ArmGateRefused, ..ok.clone() },
    ] {
        assert_eq!(armgate::decide(&g).unwrap_err().code, "ARM_GATE_REFUSED", "{g:?}");
    }
    assert!(armgate::decide_for(&ArmGate { arm: Some(Arm::None), ..ok }, Arm::None).is_ok());
}

/// Finding (a), S-TESTER rule 10: a consented recorded copy reaches PROCEED
/// for arm `none` on path B; `sweep pins-capture` must still refuse it, and a
/// result without a tier refuses too. Only tier `pinned` passes.
#[test]
fn capture_gate_refuses_recorded_tier() {
    use mbench_vicehook::record::TrustTier;
    use mbench_vicehook::state::{ArmGate, GateResult};
    let base = ArmGate::new(Some(Arm::None), GateResult::Proceed, vec![], vec![]);
    for tier in [None, Some(TrustTier::Recorded), Some(TrustTier::None)] {
        let g = ArmGate { trust_tier: tier, record_digest12: Some("0123456789ab".into()), ..base.clone() };
        let e = armgate::decide_for(&g, Arm::None).unwrap_err();
        assert_eq!(e.code, "ARM_GATE_REFUSED", "{tier:?}");
        let g = ArmGate { arm: Some(Arm::Sweep), ..g };
        assert_eq!(armgate::decide(&g).unwrap_err().code, "ARM_GATE_REFUSED", "{tier:?}");
    }
    assert!(armgate::decide_for(&ArmGate { trust_tier: Some(TrustTier::Pinned), ..base }, Arm::None).is_ok());
}

// ------------------------------------------------------------- G-A7 (sweep pins-capture)

fn cap_ctx<'a>(g: &'a Gated, gate: ArmGateSeam<'a>) -> Ctx<'a> {
    g.ctx(gate)
}

fn none_gate(g: &Gated) -> ArmGateSeam<'_> {
    let pins = g.vpins.clone();
    Box::new(move || armgate::decide_for(&g.report(Arm::None, &pins, &Pin::VICEHOOK).arm_gate, Arm::None))
}

#[test]
fn g_a7_capture_clean_fixture_prints_loadable_pins() {
    let _g = shared();
    let g = Gated::new();
    let ctx = cap_ctx(&g, none_gate(&g));
    let before = g.env.snapshot();
    let c = capture::capture(&ctx).unwrap();
    assert_eq!(g.env.snapshot(), before, "capture writes nothing");
    let p = crate::pins::Pins::parse(&c.stdout).unwrap();
    assert_eq!(p.entries.len(), 2);
    assert!(p.entries.iter().all(|e| e.source == capture::SOURCE));
    // The printed hashes make baseline_ok pass on the same fixture (plan PROCEED with these pins).
    let mut ctx2 = g.ctx(g.seam(g.vpins.clone()));
    ctx2.pins = p.clone();
    let plan = runner::plan(&ctx2, &spec(&[("v", "xess")], 1, 20)).unwrap();
    assert!(plan.contains("launch decision: PROCEED"), "{plan}");
    // And they equal the V1-1 fixture pins (one masker; bytes kept by the move).
    assert_eq!(p.get(0).unwrap(), fixture_pins().get(0).unwrap());
    assert_eq!(p.get(1).unwrap(), fixture_pins().get(1).unwrap());
    // idx 0's masked hash equals the V1-P masked pin; stderr carries 16-hex prefixes only.
    assert_eq!(Some(p.get(0).unwrap()), g.vpins.optiscaler_ini_sweep_masked.as_deref());
    let lines: Vec<&str> = c.stderr.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], format!("index 0 whole-file sha256 prefix {}", &crate::hex(&crate::sha256(OPTI.as_bytes()))[..16]));
    assert_eq!(lines[1], format!("index 1 whole-file sha256 prefix {}", &crate::hex(&crate::sha256(SETTINGS.as_bytes()))[..16]));
}

#[test]
fn g_a7_capture_refusals_print_nothing_and_write_nothing() {
    let _g = shared();
    struct Elevated;
    impl crate::spawn::Principal for Elevated {
        fn elevated(&self) -> Option<bool> {
            Some(true)
        }
    }
    // Elevated.
    let el = Elevated;
    let g = Gated::new();
    let mut ctx = cap_ctx(&g, none_gate(&g));
    ctx.principal = &el;
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_ELEVATED");
    // The sweep mutex held.
    let ctx = cap_ctx(&g, none_gate(&g));
    let name = ctx.paths.mutex_name.clone();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let h = std::thread::spawn(move || {
        let _l = crate::spawn::acquire(&name).unwrap();
        ready_tx.send(()).unwrap();
        let _ = rx.recv();
    });
    ready_rx.recv().unwrap();
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_BUSY");
    tx.send(()).unwrap();
    h.join().unwrap();
    // A sweep marker present.
    let g = Gated::new();
    tk::put(g.env.runs.path(), "sweep-armed.json", "{}");
    let ctx = cap_ctx(&g, none_gate(&g));
    let before = g.env.snapshot();
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_CAPTURE_REFUSED");
    assert_eq!(g.env.snapshot(), before);
    // The capture gate refuses (a changed OptiScaler.ini fails whole-file (f) for arm none).
    let g = Gated::new();
    tk::put(g.env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let ctx = cap_ctx(&g, none_gate(&g));
    let e = capture::capture(&ctx).unwrap_err();
    assert_eq!((e.code, e.detail.as_str()), ("ARM_GATE_REFUSED", "failed clause f"));
    // A file not readable (settings.ini absent).
    let g = Gated::new();
    tk::mv(&g.env.root.path().join(r"data\7952987A\settings.ini"), &g.side.path().join("settings.ini.moved"));
    let ctx = cap_ctx(&g, none_gate(&g));
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_CAPTURE_REFUSED");
    // idx 0 not at the V1-P whole-file pin (gate passing via a fake).
    let g = Gated::new();
    let mut ctx = cap_ctx(&g, Box::new(|| Ok(())));
    ctx.vp_optiscaler_ini = Some("0".repeat(64));
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_CAPTURE_REFUSED");
    ctx.vp_optiscaler_ini = None;
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_CAPTURE_REFUSED");
    // The masked cross-check: a V1-P masked pin that differs refuses.
    let g = Gated::new();
    let mut ctx = cap_ctx(&g, none_gate(&g));
    ctx.vp_optiscaler_ini_sweep_masked = Some("0".repeat(64));
    assert_eq!(capture::capture(&ctx).unwrap_err().code, "SWEEP_CAPTURE_REFUSED");
    ctx.vp_optiscaler_ini_sweep_masked = None;
    assert!(capture::capture(&ctx).is_ok(), "absent masked pin: no cross-check");
}

/// SECV1G-1: hostile or out-of-domain files refuse with stdout empty (the
/// V1-P pins are re-taken over each file so only the new checks refuse).
#[test]
fn g_a7_capture_secv1g_1_hostile_files() {
    let _g = shared();
    let cases: [(usize, Vec<u8>, &str); 8] = [
        (0, OPTI.replace("Dx12Upscaler = fsr31", "Dx12Upscaler = xess\r[Libraries]\rXeSSPath=C:\\x\\evil.dll").into_bytes(), "SWEEP_CAPTURE_REFUSED"),
        (0, OPTI.replace("Dx12Upscaler = fsr31", "Dx12Upscaler = xess\0more").into_bytes(), "SWEEP_CAPTURE_REFUSED"),
        (0, opti_with("dlss"), "SWEEP_CAPTURE_REFUSED"),
        (0, opti_with(&"a".repeat(65)), "SWEEP_CAPTURE_REFUSED"),
        (0, OPTI.replace("[Upscalers]", "[Upscalers]\r\nDx12Upscaler = fsr22").into_bytes(), "INI_AMBIGUOUS"),
        (0, OPTI.replace("Dx12Upscaler = fsr31", "; Dx12Upscaler removed").into_bytes(), "SWEEP_CAPTURE_REFUSED"),
        (1, SETTINGS.replace("upscaler_mode = balanced", "upscaler_mode = ultra").into_bytes(), "SWEEP_CAPTURE_REFUSED"),
        (1, SETTINGS.replace("upscaler_mode = balanced", "upscaler_mode = bal\0anced").into_bytes(), "SWEEP_CAPTURE_REFUSED"),
    ];
    for (idx, bytes, code) in cases {
        let g = Gated::new();
        tk::put(g.env.root.path(), crate::paths::ALLOWLIST[idx], &bytes);
        let mut ctx = cap_ctx(&g, Box::new(|| Ok(())));
        if idx == 0 {
            ctx.vp_optiscaler_ini = Some(crate::hex(&crate::sha256(&bytes)));
        }
        let before = g.env.snapshot();
        let e = capture::capture(&ctx).unwrap_err();
        assert_eq!(e.code, code, "idx {idx}: {e}");
        assert_eq!(g.env.snapshot(), before);
    }
    assert!(SETTINGS.contains("upscaler_mode = balanced"), "fixture shape");
}

/// SECV1G-6: idx 0 swapped between the gate's read and the verb's read
/// (seam-driven) refuses; the printed hashes come from one buffer.
#[test]
fn g_a7_capture_swap_between_gate_and_read_refuses() {
    let _g = shared();
    let g = Gated::new();
    let root = g.env.root.path().to_path_buf();
    let gate = none_gate(&g);
    let swap: ArmGateSeam = Box::new(move || {
        let r = gate();
        tk::put(&root, r"bin\OptiScaler.ini", opti_with("xess"));
        r
    });
    let ctx = cap_ctx(&g, swap);
    let e = capture::capture(&ctx).unwrap_err();
    assert_eq!(e.code, "SWEEP_CAPTURE_REFUSED", "{e}");
    let src = include_str!("../../src/capture.rs");
    assert_eq!(src.matches("read_allowlisted(").count(), 1, "one read per file");
}

// ------------------------------------------------------------- G-A5 / G-A6

/// The 2ca121c value rule body, kept here only as the differential reference.
fn value_rule_2ca121c(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.bytes().all(|c| (0x21..=0x7e).contains(&c) && !b";#[]=".contains(&c))
}

#[test]
fn g_a5_one_masker_and_one_value_rule() {
    let t = crate::table::production();
    let corpus: Vec<Vec<u8>> = vec![
        OPTI.as_bytes().to_vec(),
        SETTINGS.as_bytes().to_vec(),
        opti_with("xess"),
        b"\xEF\xBB\xBF[Upscalers]\r\nDx12Upscaler=fsr31 ;c\r\n".to_vec(),
        b"[upscalers]\nDX12UPSCALER =  xess\t# x\n[Plugins]\nLoadAsiPlugins=false".to_vec(),
        b"[picture]\r\nupscaler = fsr\r\nupscaler_mode = quality\r\n".to_vec(),
        b"no section = 1\r\n[a]\r\n=\r\n".to_vec(),
    ];
    for b in &corpus {
        for file in 0..2 {
            let keys = crate::ini::table_keys(&t, file);
            let via_delegate = crate::ini::parse(b).unwrap().masked(&t, file);
            let via_runtime = mbench_runtime::ini::parse(b).unwrap().masked(&keys);
            assert_eq!(via_delegate, via_runtime);
        }
    }
    assert_eq!(crate::ini::MASK, mbench_runtime::ini::MASK);
    // Fixture pins still match their fixture files.
    let p = fixture_pins();
    assert_eq!(crate::hex(&crate::ini::masked_sha256(OPTI.as_bytes(), &t, 0).unwrap()), p.get(0).unwrap());
    assert_eq!(crate::hex(&crate::ini::masked_sha256(SETTINGS.as_bytes(), &t, 1).unwrap()), p.get(1).unwrap());
    // The value rule: differential over a corpus.
    let mut vals: Vec<String> = ["fsr31", "xess", "", " x", "x ", "a;b", "a#b", "[", "]", "a=b", "\r", "\n", "\0", "é", "~!", "dlss", "\t"].iter().map(|s| s.to_string()).collect();
    vals.push("a".repeat(64));
    vals.push("a".repeat(65));
    for c in 0u8..=255 {
        vals.push(String::from_utf8_lossy(&[b'a', c]).into_owned());
    }
    for v in &vals {
        assert_eq!(crate::table::value_chars_ok(v), value_rule_2ca121c(v), "{v:?}");
    }
}

/// The mask set equals the table's file-0 keys (and domains); SECV1G-5:
/// every mask entry is section `Upscalers`, never-class free, <= 8 entries.
fn mask_ok(mask: &[(&str, &str)], domains: &[&[&str]], t: &crate::table::Table) -> Result<(), String> {
    let mut a: Vec<(String, String)> = mask.iter().map(|(s, k)| (s.to_ascii_lowercase(), k.to_ascii_lowercase())).collect();
    let mut b: Vec<(String, String)> = t.ini.iter().filter(|e| e.file == 0).map(|e| (e.section.to_ascii_lowercase(), e.key.to_ascii_lowercase())).collect();
    a.sort();
    b.sort();
    if a != b {
        return Err("set differs".into());
    }
    if mask.len() != domains.len() || mask.len() > 8 {
        return Err("size".into());
    }
    for ((s, k), d) in mask.iter().zip(domains) {
        if !s.eq_ignore_ascii_case("Upscalers") {
            return Err(format!("section {s}"));
        }
        if crate::table::never_class(0, s, k).is_some() {
            return Err(format!("never-class {s}.{k}"));
        }
        let e = t.find(0, s, k).ok_or("not in table")?;
        if e.domain != *d {
            return Err("domain differs".into());
        }
    }
    Ok(())
}

#[test]
fn g_a5_mask_equals_table_and_secv1g_5_allowlist() {
    use mbench_runtime::pins::{OPTISCALER_SWEEP_MASK, OPTISCALER_SWEEP_MASK_DOMAIN};
    let t = crate::table::production();
    assert_eq!(mask_ok(OPTISCALER_SWEEP_MASK, OPTISCALER_SWEEP_MASK_DOMAIN, &t), Ok(()));
    // Failing probes: each would also need a table entry, so the table is widened with the probe.
    let dom: &[&str] = &["fsr31", "xess", "fsr22"];
    for (s, k, why) in [("FrameGen", "Enabled", "never-class"), ("Menu", "Scale", "section"), ("Upscalers", "LoadX", "never-class"), ("Upscalers", "LogLevel", "never-class")] {
        let mut t2 = t.clone();
        t2.ini.push(crate::table::IniEntry { file: 0, section: s, key: k, domain: dom, override_suffix: None, canary: crate::table::Canary::OptiConfig, source: "probe" });
        let mask = [("Upscalers", "Dx12Upscaler"), (s, k)];
        let e = mask_ok(&mask, &[dom, dom], &t2).unwrap_err();
        assert!(e.contains(why) || e.starts_with("section"), "{s}.{k}: {e}");
    }
    let e = mask_ok(OPTISCALER_SWEEP_MASK, &[&["fsr31", "xess"]], &t).unwrap_err();
    assert_eq!(e, "domain differs");
    let e = mask_ok(&[("Upscalers", "Dx11Upscaler")], &[dom], &t).unwrap_err();
    assert_eq!(e, "set differs");
}

/// G-A6: if both the embedded V1-P masked pin and the config-baseline idx-0
/// entry exist, they are equal (vacuous while either is absent).
#[test]
fn g_a6_embedded_masked_pin_equals_config_baseline_idx0() {
    let vp = mbench_runtime::larp_testcopy_pins().optiscaler_ini_sweep_masked;
    let cb = crate::pins::production().get(0).ok().map(str::to_string);
    match (&vp, &cb) {
        (Some(a), Some(b)) => assert_eq!(a, b, "V1-P masked pin and config-baseline idx 0 differ"),
        _ => eprintln!("G-A6 vacuous: V1-P masked pin present {}, config-baseline idx 0 present {}", vp.is_some(), cb.is_some()),
    }
}
