// SPDX-License-Identifier: GPL-3.0-or-later
//! PLAN-V1 V1-2a (rev 2) build acceptance B1-B3, B5-B7 and B9: the overhead
//! spec rules, the plan, the per-launch overhead codes, the verdict and its
//! table, and whole overhead sweeps through the runner and the fake tool
//! on a fake package tree (fake hook files, fake runs folder). Nothing here
//! reads or writes the real test copy, `runs\`, `%LOCALAPPDATA%` or
//! `%TEMP%\ViceHook`, and no test reaches the production gate.

use super::*;
use crate::measure::{self, Facts, FgMode};
use crate::plan::{self, HookPaths, Slot};
use crate::report::{self, Measured};
use crate::runner::{self, Ctx};
use crate::spec::{self, Bound, Grade, Overhead, OverheadArm};
use crate::{durable, table, RunId};
use serde_json::json;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) fn code(bytes: &[u8]) -> &'static str {
    spec::check(bytes, &table::production()).err().map(|e| e.code).unwrap_or("OK")
}

pub(super) fn code_v(v: &serde_json::Value) -> &'static str {
    code(&serde_json::to_vec(v).unwrap())
}

fn ov() -> serde_json::Value {
    overhead_spec_value("smoke", "gpu", 4)
}

// ===================================================================== B1 spec

#[test]
fn b1_valid_smoke_and_certificate_pairs() {
    assert_eq!(code(&overhead_spec("smoke", "gpu", 4)), "OK");
    assert_eq!(code(&overhead_spec("smoke", "cpu", 4)), "OK");
    assert_eq!(code(&overhead_spec("certificate", "gpu", 8)), "OK");
    let c = spec::check(&overhead_spec("certificate", "cpu", 8), &table::production()).unwrap();
    assert_eq!(c.spec.overhead, Some(Overhead { bound: Bound::Cpu, grade: Grade::Certificate }));
    assert_eq!((c.arms[0].overhead, c.arms[1].overhead), (Some(OverheadArm::Plain), Some(OverheadArm::HookedDormant)));
    // Without settings edits too.
    let mut v = ov();
    v["baseline"]["edits"] = json!([{ "kind": "overhead_arm", "value": "plain" }]);
    v["variants"][0]["edits"] = json!([{ "kind": "overhead_arm", "value": "hooked_dormant" }]);
    assert_eq!(code_v(&v), "OK");
    // Unknown values and fields stay refused by the closed types.
    let mut v = ov();
    v["variants"][0]["edits"][0]["value"] = json!("hooked_armed");
    assert_eq!(code_v(&v), "SPEC_INVALID");
    let mut v = ov();
    v["overhead"]["extra"] = json!(1);
    assert_eq!(code_v(&v), "SPEC_INVALID");
    let mut v = ov();
    v["overhead"]["bound"] = json!("io");
    assert_eq!(code_v(&v), "SPEC_INVALID");
    let mut v = ov();
    v["variants"][0]["edits"][0]["extra"] = json!(1);
    assert_eq!(code_v(&v), "SPEC_INVALID");
}

#[test]
fn b1_o1_overhead_iff_an_overhead_arm_edit() {
    let mut v = ov();
    v.as_object_mut().unwrap().remove("overhead");
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "edits without the field");
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["overhead"] = json!({ "bound": "gpu", "grade": "smoke" });
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "the field without edits");
}

#[test]
fn b1_o2_one_variant_plain_then_hooked_one_top_level_edit() {
    let mut v = ov();
    let extra = v["variants"][0].clone();
    let mut w = extra.clone();
    w["id"] = json!("c-hooked");
    v["variants"].as_array_mut().unwrap().push(w);
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "two variants");
    let mut v = ov();
    v["baseline"]["edits"][0]["value"] = json!("hooked_dormant");
    v["variants"][0]["edits"][0]["value"] = json!("plain");
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "arms swapped");
    let mut v = ov();
    v["variants"][0]["edits"][0]["value"] = json!("plain");
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "two plain arms");
    let mut v = ov();
    v["variants"][0]["edits"] = json!([{ "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" }]);
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "a variant without an overhead_arm edit");
    let mut v = ov();
    v["variants"][0]["edits"].as_array_mut().unwrap().push(json!({ "kind": "overhead_arm", "value": "hooked_dormant" }));
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "two overhead_arm edits in one arm");
    let mut v = ov();
    v["variants"][0]["edits"] = json!([{ "kind": "preset", "name": "p", "edits": [{ "kind": "overhead_arm", "value": "hooked_dormant" }] }, { "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" }]);
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "an overhead_arm edit inside a preset");
    // The typed walk refuses it as well (not only the kind pre-check).
    let e: spec::Edit = serde_json::from_value(json!({ "kind": "preset", "name": "p", "edits": [{ "kind": "overhead_arm", "value": "plain" }] })).unwrap();
    assert!(matches!(e, spec::Edit::Preset { .. }));
}

/// A test table with one env entry (the production env allowlist is
/// empty, so an env edit there is refused before O3).
pub(super) fn env_table() -> table::Table {
    let mut t = table::production();
    t.env.push(table::EnvEntry { suffix: "UPSCALER", domain: &["fsr", "off"], canary: "test", source: "test-only" });
    t
}

#[test]
fn b1_o3_no_env_no_optiscaler_equal_settings() {
    let mut v = ov();
    v["variants"][0]["edits"].as_array_mut().unwrap().push(json!({ "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "xess" }));
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "an OptiScaler.ini edit");
    let mut v = ov();
    v["baseline"]["edits"].as_array_mut().unwrap().push(json!({ "kind": "preset", "name": "p", "edits": [{ "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "fsr31" }] }));
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "an OptiScaler.ini edit through a preset");
    let mut v = ov();
    v["baseline"]["edits"] = json!([{ "kind": "overhead_arm", "value": "plain" }, { "kind": "env", "name": "LARP_UPSCALER", "value": "fsr" }]);
    v["variants"][0]["edits"] = json!([{ "kind": "overhead_arm", "value": "hooked_dormant" }, { "kind": "env", "name": "LARP_UPSCALER", "value": "fsr" }]);
    let b = serde_json::to_vec(&v).unwrap();
    assert_eq!(spec::check(&b, &table::production()).unwrap_err().code, "ENV_NOT_ALLOWLISTED");
    assert_eq!(spec::check(&b, &env_table()).unwrap_err().code, "OVERHEAD_SPEC_INVALID", "an env edit");
    let mut v = ov();
    v["variants"][0]["edits"][1]["value"] = json!("off");
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "unequal settings edits");
}

#[test]
fn b1_o4_o5_o6_repeats_cap_window() {
    assert_eq!(code(&overhead_spec("smoke", "gpu", 3)), "OVERHEAD_SPEC_INVALID");
    assert_eq!(code(&overhead_spec("certificate", "gpu", 7)), "OVERHEAD_SPEC_INVALID");
    assert_eq!(code(&overhead_spec("certificate", "gpu", 8)), "OK");
    for cap in [60, 120, 240] {
        let mut v = ov();
        v["frame_cap"] = json!(cap);
        assert_eq!(code_v(&v), "OK", "frame_cap {cap}");
    }
    for cap in [90, 0, 30, 59, 61, 480] {
        let mut v = ov();
        v["frame_cap"] = json!(cap);
        assert_eq!(code_v(&v), "FRAME_CAP_UNSUPPORTED", "frame_cap {cap}");
    }
    let mut v = ov();
    v["window_minutes"] = json!(1);
    v["timeouts"]["launch_minutes"] = json!(17);
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "window 1");
    // Ordinary specs keep {60} (the existing a2 test refuses 120 as well).
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["frame_cap"] = json!(120);
    assert_eq!(code_v(&v), "FRAME_CAP_UNSUPPORTED");
}

#[test]
fn b1_o8_launch_minutes_boundary() {
    let k = spec::OVERHEAD_LAUNCH_SLACK_MINUTES;
    assert_eq!(k, 15);
    for (world, window) in [(1u32, 2u32), (25, 5), (45, 120)] {
        let mut v = ov();
        v["timeouts"]["world_minutes"] = json!(world);
        v["window_minutes"] = json!(window);
        v["timeouts"]["launch_minutes"] = json!(world + window + k - 1);
        assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "K-1 ({world}, {window})");
        v["timeouts"]["launch_minutes"] = json!(world + window + k);
        assert_eq!(code_v(&v), "OK", "exactly K ({world}, {window})");
    }
    // An ordinary spec with the same small launch_minutes is accepted.
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["window_minutes"] = json!(2);
    v["timeouts"]["world_minutes"] = json!(1);
    v["timeouts"]["launch_minutes"] = json!(1 + 2 + k - 1);
    assert_eq!(code_v(&v), "OK");
    v["timeouts"]["launch_minutes"] = json!(1);
    assert_eq!(code_v(&v), "OK");
}

/// The goldens of the existing spec shapes, captured from a master
/// (`4841a95`) worktree before any V1-2a edit: sha256, every arm identity,
/// the planned env of every arm and every launch's tool args, and the
/// launch count. Unchanged after V1-2a.
pub(super) const GOLDEN_MASTER: &str = "\
GOLDEN cli sha=dc9e986b51661be05c5f50a66438f149f0cea749668d2c91ee39e3c9b971eb48 ids=753c9006f0b19b5f08b6bc60ab092c596c74016856b1247ac3b9b31a751f525b,b5936c565697a204875802ebed292e57e3a26240c1469efb119642e99e7a4817,b622829d52c5263534b467fc335c95347e5c837281569e7de7c50bce47c91147 env=2d46fcb11c642b804d7a026ac3e15edb689f6ea46d7eb48385d818d0c01ab977 args=86284a7cb48d3d60d22bb93a1bb461289648c0ac48fefea0cd65d00d10a16e2f slots=26
GOLDEN sweep1 sha=c88d24dd4795284918504e94757b14da001c0152d399cbdd4ad5cd4f3baa8699 ids=753c9006f0b19b5f08b6bc60ab092c596c74016856b1247ac3b9b31a751f525b,b5936c565697a204875802ebed292e57e3a26240c1469efb119642e99e7a4817 env=35ac642d42340b7b2f4b988049a9f6b7954de4d871fe305e00c41d0a6436dc0a args=2628f226b2ac05150fdec21642f2b5b250c7ddb0d0d34fb0d1acc2f3b5d0db7f slots=10
GOLDEN sweep1-pm sha=1ecb9145bbd09325873198675ff1dfa0c1a50918e37485482abbaf5dd7e44896 ids=753c9006f0b19b5f08b6bc60ab092c596c74016856b1247ac3b9b31a751f525b,b5936c565697a204875802ebed292e57e3a26240c1469efb119642e99e7a4817 env=35ac642d42340b7b2f4b988049a9f6b7954de4d871fe305e00c41d0a6436dc0a args=2628f226b2ac05150fdec21642f2b5b250c7ddb0d0d34fb0d1acc2f3b5d0db7f slots=10
GOLDEN settings sha=c5fd743fc12c02a4f30e2139138903aa4b28ea199702878fb25efecbb245454a ids=3d6957d338623a22d9cc63b8cabfe69eafa5a1affd1123d5540021be1775ad2f,7f0847d487099bdc4aed7ebfe8d4498f202911cc5b7a8a6e803f178065a07708,07afd945b7475b6f5fbee0dd1baa02f93138f6f3eab35cd6b3f43b73553720e2 env=2d46fcb11c642b804d7a026ac3e15edb689f6ea46d7eb48385d818d0c01ab977 args=0fd09825c440638f407893eec699580dfe5a8b9421e3f320a1aa37609c70df60 slots=26
GOLDEN helper-2 sha=575a02c1d03d2e904b188ea9ff5a2343f1c68e35b3719f8e3b3ecfa6791b808d ids=753c9006f0b19b5f08b6bc60ab092c596c74016856b1247ac3b9b31a751f525b,b5936c565697a204875802ebed292e57e3a26240c1469efb119642e99e7a4817,b622829d52c5263534b467fc335c95347e5c837281569e7de7c50bce47c91147 env=2d46fcb11c642b804d7a026ac3e15edb689f6ea46d7eb48385d818d0c01ab977 args=cf81b1bd4034e2f73aaa4f6f9ef3c95167983b59459fa9a899234b4947e4516c slots=18
GOLDEN helper-1 sha=e0d7d39cc502f77fb564700cf7ed981716e03edd0c486151c66821a9e28893b2 ids=753c9006f0b19b5f08b6bc60ab092c596c74016856b1247ac3b9b31a751f525b,b5936c565697a204875802ebed292e57e3a26240c1469efb119642e99e7a4817 env=35ac642d42340b7b2f4b988049a9f6b7954de4d871fe305e00c41d0a6436dc0a args=5c0b2e05a6d948294bc6ae78d5426a2ab13881b87346e28b0bc0d3fb9b45b630 slots=6
";

pub(super) fn golden_specs() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("cli", include_bytes!("../fixtures/overhead/golden-cli.json").to_vec()),
        ("sweep1", include_bytes!("../fixtures/overhead/golden-sweep1.json").to_vec()),
        ("sweep1-pm", include_bytes!("../fixtures/overhead/golden-sweep1-pm.json").to_vec()),
        ("settings", include_bytes!("../fixtures/overhead/golden-settings.json").to_vec()),
        ("helper-2", spec(&[("v", "xess"), ("w", "fsr22")], 2, 50)),
        ("helper-1", spec(&[("v", "xess")], 1, 20)),
    ]
}

/// The same line format the master capture printed.
pub(super) fn golden_line(n: &str, b: &[u8], args_of: impl Fn(&spec::Checked, &RunId, &Slot) -> Vec<String>) -> String {
    let paths = crate::paths::Paths::for_test(Path::new(r"C:\T"), Path::new(r"C:\R"), Path::new(r"C:\x\t.exe"), vec![], "x");
    let run = RunId::parse(RUN).unwrap();
    let c = spec::check(b, &table::production()).unwrap();
    let ids: Vec<String> = c.arms.iter().map(|a| crate::hex(&plan::identity(a, c.spec.frame_cap))).collect();
    let mut env_s = String::new();
    for a in &c.arms {
        for (k, v) in plan::planned_env(&paths, a) {
            env_s.push_str(&format!("{k}={v}\n"));
        }
        env_s.push('|');
    }
    let mut args_s = String::new();
    for s in plan::schedule(&c) {
        args_s.push_str(&args_of(&c, &run, &s).join(" "));
        args_s.push('\n');
    }
    format!("GOLDEN {n} sha={} ids={} env={} args={} slots={}", crate::hex(&c.sha256), ids.join(","), crate::hex(&crate::sha256(env_s.as_bytes())), crate::hex(&crate::sha256(args_s.as_bytes())), plan::schedule(&c).len())
}

#[test]
fn b1_existing_specs_check_to_the_master_goldens() {
    let want: Vec<&str> = GOLDEN_MASTER.lines().collect();
    let specs = golden_specs();
    assert_eq!(want.len(), specs.len());
    let hooks = HookPaths { vicehook_dll: PathBuf::from(r"C:\h\ViceHook.dll"), director_asi: PathBuf::from(r"C:\h\lbench-director.asi") };
    for ((n, b), w) in specs.iter().zip(&want) {
        assert_eq!(golden_line(n, b, |c, r, s| plan::tool_args(c, r, s, 0)), *w, "{n}");
        // B2: an ordinary spec's overhead argv equals tool_args, and its
        // planned_env_for at 60 equals planned_env.
        assert_eq!(golden_line(n, b, |c, r, s| plan::overhead_tool_args(c, r, s, 0, &hooks)), *w, "{n} (overhead_tool_args)");
        let c = spec::check(b, &table::production()).unwrap();
        assert!(c.spec.overhead.is_none() && c.arms.iter().all(|a| a.overhead.is_none()));
        let p = crate::paths::Paths::for_test(Path::new(r"C:\T"), Path::new(r"C:\R"), Path::new(r"C:\x\t.exe"), vec![], "x");
        for a in &c.arms {
            assert_eq!(plan::planned_env_for(&p, a, 60), plan::planned_env(&p, a));
        }
    }
}

// ===================================================================== B2 plan

pub(super) fn checked(v: &serde_json::Value) -> spec::Checked {
    spec::check(&serde_json::to_vec(v).unwrap(), &table::production()).unwrap()
}

#[test]
fn b2_planned_env_for() {
    let p = crate::paths::Paths::for_test(Path::new(r"C:\T"), Path::new(r"C:\R"), Path::new(r"C:\x\t.exe"), vec![], "x");
    let c = checked(&ov());
    let names = |e: &[(String, String)]| e.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    for cap in [60u32, 120, 240] {
        let plain = plan::planned_env_for(&p, &c.arms[0], cap);
        let hooked = plan::planned_env_for(&p, &c.arms[1], cap);
        let base: Vec<(String, String)> = vec![
            (table::full("CACHE_DIR"), r"C:\T\cache".into()),
            (table::full("DATA_DIR"), r"C:\T\data".into()),
            (table::full("FRAME_RATE"), cap.to_string()),
            (table::full("DLSS_PATH"), r"C:\T\bin\dlss".into()),
            (table::full("FSR_PATH"), r"C:\T\bin\fsr".into()),
            (table::full("DS_TRIGGERS"), "1".into()),
            (table::full("PROMPTS"), "keys".into()),
            (table::full("TRAINER"), "1".into()),
            (table::full("INPUT_SCRIPT"), r"C:\R\input\menu.txt".into()),
        ];
        let mut want_plain = base.clone();
        want_plain.push((table::full("NO_MODS"), "1".into()));
        assert_eq!(plain, want_plain, "plain = base + FRAME_RATE={cap} + NO_MODS=1 last");
        assert_eq!(hooked, base, "hooked = the same without NO_MODS");
        assert!(!names(&hooked).contains(&table::full("NO_MODS")));
    }
    assert_eq!(plan::planned_env(&p, &c.arms[0]), plan::planned_env_for(&p, &c.arms[0], 60));
}

#[test]
fn b2_overhead_tool_args() {
    let run = RunId::parse(RUN).unwrap();
    let hooks = HookPaths { vicehook_dll: PathBuf::from(r"C:\la\mbench\vicehook\out\ViceHook.dll"), director_asi: PathBuf::from(r"C:\la\mbench\director\out\lbench-director.asi") };
    let forbidden = ["-Plan", "-PlanNonce", "-PlanSha256", "-OmitEnvNonce", "-ConsoleScript", "-ExtraEnv"];
    for cap in [60u32, 120, 240] {
        let mut v = ov();
        v["frame_cap"] = json!(cap);
        let c = checked(&v);
        for s in plan::schedule(&c) {
            let base = plan::tool_args(&c, &run, &s, 0);
            let got = plan::overhead_tool_args(&c, &run, &s, 0, &hooks);
            let mut want = base.clone();
            if cap != 60 {
                want.extend(["-FrameCap".to_string(), cap.to_string()]);
            }
            if s.arm == 1 {
                want.extend(["-OverheadHooked", "-ViceHook", r"C:\la\mbench\vicehook\out\ViceHook.dll", "-Director", r"C:\la\mbench\director\out\lbench-director.asi"].map(String::from));
            }
            assert_eq!(got, want, "cap {cap} slot {s:?}");
            for f in forbidden {
                assert!(!got.iter().any(|a| a == f), "{f} in {got:?}");
            }
            assert_eq!(&got[..base.len()], &base[..], "tool_args unchanged first");
        }
    }
}

#[test]
fn b2_schedule_smoke_18_certificate_34_each_measured_after_a_same_arm_warmup() {
    for (grade, r, n) in [("smoke", 4, 18usize), ("certificate", 8, 34)] {
        let c = checked(&overhead_spec_value(grade, "gpu", r));
        let s = plan::schedule(&c);
        assert_eq!(s.len(), n, "{grade}");
        assert_eq!(s.iter().filter(|x| !x.warmup).count(), n / 2);
        for (i, x) in s.iter().enumerate() {
            if !x.warmup {
                assert!(i > 0 && s[i - 1].warmup && s[i - 1].arm == x.arm, "{grade}: measured {i} follows a same-arm warm-up");
            }
        }
        assert_ne!(plan::identity(&c.arms[0], 60), plan::identity(&c.arms[1], 60));
    }
}

// ===================================================================== B3 measure

const HOOK_OK: &str = "[10:00:00.100] ViceHook 0.6.0 in C:\\x\\mods\n[10:00:00.200] game image at 00007FF850530000 (larp-image-0.dll), build 1794606036 (Xbox Series 1.0.2.1)\n[10:00:00.300] natives bound: 6820\n[10:00:00.400] plugin lbench-director.asi loaded\n[10:00:00.500] ready: ` opens the console, Insert reloads the plugins\n";
pub(super) const DIR_OK: &str = "LBDIRECTOR 1\n5 START hook=000600 build=1794606036\n6 DORMANT NO_PLAN\n90000 END\n";
const MODS_OK: &str = "2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=ViceHook path=C:\\x\\mods\\ViceHook.dll\nMod ViceHook loaded (C:\\x\\mods\\ViceHook.dll).\n2026-12-09T10:00:00.600000Z  INFO larp::mods: mod left to its plugin host mod_name=lbench-director path=C:\\x\\mods\\lbench-director.asi host=C:\\x\\mods\\ViceHook.dll\nMod lbench-director: left to ViceHook.dll, which loads the .asi files beside it.\n";
/// The real larp line form (ANSI-coloured tracing, from a copied S6 log,
/// path replaced).
const MODS_ANSI: &str = "\u{1b}[2m2026-12-11T13:15:56.955257Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp::mods\u{1b}[0m\u{1b}[2m:\u{1b}[0m mod loaded \u{1b}[3mmod_name\u{1b}[0m\u{1b}[2m=\u{1b}[0mViceHook \u{1b}[3mpath\u{1b}[0m\u{1b}[2m=\u{1b}[0mC:\\x\\mods\\ViceHook.dll\nMod ViceHook loaded (C:\\x\\mods\\ViceHook.dll).\n";

pub(super) fn meter_busy_lines(fps: f64, busy: &[Option<u8>]) -> String {
    let mut s = String::from("2026-12-09T10:00:00.000000Z  INFO larp_gpu::frame: frame interval: requested and selected interval=16.667ms selected=16.667ms\n");
    for (k, b) in busy.iter().enumerate() {
        let tail = match b {
            Some(n) => format!("the card about {n}% busy"),
            None => "the card's busy share unknown (no card clock)".to_string(),
        };
        s.push_str(&format!("2026-12-09T10:00:{:02}.000100Z  INFO larp_gpu::host: {fps:.1} fps, {:.1} ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), 1200 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; {tail}\n", 5 * (k + 1), 1000.0 / fps));
    }
    s
}

/// One launch folder's parts.
#[derive(Clone)]
pub(super) struct Fx {
    summary: serde_json::Value,
    play: String,
    err: String,
    hook: Option<Vec<u8>>,
    director: Option<String>,
    vh_dir: bool,
}

pub(super) fn hooked_fx() -> Fx {
    Fx {
        summary: json!({ "name": "x", "world_reached_s": 42, "env": [], "vicehook": { "vh_state_after": "CLEAN", "vh_uninstall_failed": false, "codes": [] }, "director": { "asi_sha256": "ab", "plan_sha256": null, "omit_env_nonce": false, "console_run_seen": false } }),
        play: format!("2026-12-09T10:00:00.000000Z  INFO larp: start\n{MODS_OK}"),
        err: meter_busy_lines(40.0, &[Some(50); 4]),
        hook: Some(HOOK_OK.as_bytes().to_vec()),
        director: Some(DIR_OK.to_string()),
        vh_dir: true,
    }
}

fn plain_fx() -> Fx {
    Fx { summary: json!({ "name": "x", "world_reached_s": 42, "env": [] }), play: "2026-12-09T10:00:00.000000Z  INFO larp: start\n".into(), err: meter_busy_lines(40.0, &[Some(50); 4]), hook: None, director: None, vh_dir: false }
}

fn write_fx(fx: &Fx) -> (mbench_testkit::TempDir, PathBuf) {
    let t = mbench_testkit::temp();
    let d = t.path().join("2026-12-11").join("x-1-0");
    mbench_testkit::put(&d, "summary.json", serde_json::to_vec(&fx.summary).unwrap());
    mbench_testkit::put(&d, r"logs\play.log", &fx.play);
    mbench_testkit::put(&d, r"logs\play.log.err", &fx.err);
    if fx.vh_dir {
        mbench_testkit::mkdir(&d, "vh");
    }
    if let Some(h) = &fx.hook {
        mbench_testkit::put(&d, r"vh\ViceHook.log", h);
    }
    if let Some(l) = &fx.director {
        mbench_testkit::put(&d, r"vh\lbench-director.log", l);
    }
    (t, d)
}

pub(super) fn codes_of(fx: &Fx, arm: OverheadArm, measured: bool) -> Vec<&'static str> {
    let (_t, d) = write_fx(fx);
    measure::overhead_codes(&d, arm, measured)
}

pub(super) const NA: &str = "OVERHEAD_ARM_NOT_APPLIED";

#[test]
fn b3_ok_folders_give_no_code() {
    assert_eq!(codes_of(&hooked_fx(), OverheadArm::HookedDormant, true), Vec::<&str>::new());
    assert_eq!(codes_of(&plain_fx(), OverheadArm::Plain, true), Vec::<&str>::new());
    // The real (ANSI-coloured) larp line form.
    let mut fx = hooked_fx();
    fx.play = format!("start\n{MODS_ANSI}");
    assert_eq!(codes_of(&fx, OverheadArm::HookedDormant, true), Vec::<&str>::new());
    assert_eq!(measure::mod_loaded_names(MODS_ANSI), (vec!["ViceHook".to_string()], vec!["ViceHook".to_string()]));
    // A folder of one arm is not the other.
    assert_eq!(codes_of(&hooked_fx(), OverheadArm::Plain, false), vec![NA]);
    assert_eq!(codes_of(&plain_fx(), OverheadArm::HookedDormant, false), vec![NA]);
}

#[test]
fn b3_plain_arm_rules() {
    let mut fx = plain_fx();
    fx.play.push_str("2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=x path=C:\\x\\mods\\x.dll\n");
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "a tracing mod loaded line");
    let mut fx = plain_fx();
    fx.err.push_str("Mod x loaded (C:\\x\\mods\\x.dll).\n");
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "a stderr mod loaded line");
    let mut fx = plain_fx();
    fx.vh_dir = true;
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "<out>\\vh exists");
    let mut fx = plain_fx();
    fx.summary["vicehook"] = json!({ "vh_state_after": "CLEAN" });
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "a vicehook summary key");
    let mut fx = plain_fx();
    fx.summary["vicehook"] = json!(null);
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "a null vicehook key");
    let mut fx = plain_fx();
    fx.summary = json!("not an object");
    assert_eq!(codes_of(&fx, OverheadArm::Plain, false), vec![NA], "an unreadable summary fails closed");
}

/// The analyzer's invalid code a fixture targets (sanity: each fixture
/// below hits its own clause).
fn analyze_invalid(fx: &Fx) -> Vec<&'static str> {
    let (_t, d) = write_fx(fx);
    mbench_vicehook::director_log::analyze_dir(&d.join("vh"), mbench_vicehook::director_log::HostFacts { marker_held: false }).invalid
}

#[test]
fn b3_hooked_each_analyze_invalid_code() {
    let dir_with = |extra: &str| DIR_OK.replace("90000 END\n", &format!("{extra}90000 END\n"));
    let hook_with = |extra: &str| format!("{HOOK_OK}{extra}").into_bytes();
    let cases: Vec<(&str, Fx)> = vec![
        ("DIRECTOR_LOG_REFUSED", Fx { director: Some(dir_with("hello world\n")), ..hooked_fx() }),
        ("VH_LOG_REFUSED", Fx { hook: Some(b"[10:00:00.100] ViceHook\x00\n".to_vec()), ..hooked_fx() }),
        ("PLUGINS_UNLOADED", Fx { hook: Some(hook_with("[10:00:01.000] plugins unloaded (1), loading them again\n")), ..hooked_fx() }),
        ("VICEHOOK_FAULT", Fx { hook: Some(hook_with("[10:00:01.000] native 0x0000000000000001: faulted (0xC0000005)\n")), ..hooked_fx() }),
        ("LOG_CAP", Fx { director: Some(format!("{DIR_OK}LOG_CAP\n")), ..hooked_fx() }),
        ("DIRECTOR_REFUSED", Fx { director: Some(dir_with("7 REFUSE PLAN_READ\n")), ..hooked_fx() }),
        ("THREAD_LOST", Fx { director: Some(dir_with("7 GAP 5000\n")), ..hooked_fx() }),
        ("TEARDOWN_INCOMPLETE", Fx { director: Some(dir_with("7 TEARDOWN 0 0\n")), ..hooked_fx() }),
        ("ARM_MARKER_MISSED", Fx { director: Some(dir_with("7 ARMED records=8 scenes=2 probe=1\n")), ..hooked_fx() }),
        ("DIRECTOR_LOG_REFUSED", Fx { director: None, ..hooked_fx() }),
    ];
    for (want, fx) in cases {
        assert!(analyze_invalid(&fx).contains(&want), "{want}: the fixture hits its clause ({:?})", analyze_invalid(&fx));
        assert_eq!(codes_of(&fx, OverheadArm::HookedDormant, false), vec![NA], "{want}");
    }
    assert!(analyze_invalid(&hooked_fx()).is_empty());
}

#[test]
fn b3_hooked_director_and_hook_facts() {
    let set = |f: &dyn Fn(&mut Fx)| {
        let mut fx = hooked_fx();
        f(&mut fx);
        codes_of(&fx, OverheadArm::HookedDormant, false)
    };
    // No hook logs at all.
    assert_eq!(set(&|fx| {
        fx.hook = None;
        fx.director = None;
        fx.vh_dir = false;
    }), vec![NA]);
    assert_eq!(set(&|fx| fx.hook = None), vec![NA], "ViceHook.log missing");
    // armed 1 (also ARM_MARKER_MISSED above); DORMANT other than NO_PLAN.
    assert_eq!(set(&|fx| fx.director = Some(DIR_OK.replace("6 DORMANT NO_PLAN\n", "6 DORMANT NO_PLAN\n7 ARMED records=8 scenes=2 probe=1\n"))), vec![NA]);
    assert_eq!(set(&|fx| fx.director = Some(DIR_OK.replace("DORMANT NO_PLAN", "DORMANT PLAN_READ"))), vec![NA]);
    assert_eq!(set(&|fx| fx.director = Some(DIR_OK.replace("6 DORMANT NO_PLAN\n", "6 DORMANT NO_PLAN\n7 DORMANT PLAN_READ\n"))), vec![NA]);
    assert_eq!(set(&|fx| fx.director = Some(DIR_OK.replace("6 DORMANT NO_PLAN\n", ""))), vec![NA], "no DORMANT line");
    // parse_hook facts.
    assert_eq!(set(&|fx| fx.hook = Some(HOOK_OK.replace("[10:00:00.500] ready: ` opens the console, Insert reloads the plugins\n", "").into_bytes())), vec![NA], "not ready");
    assert_eq!(set(&|fx| fx.hook = Some(format!("{HOOK_OK}[10:00:00.600] the game build is unknown: ViceHook stays off\n").into_bytes())), vec![NA], "stays_off 1");
    assert_eq!(set(&|fx| fx.hook = Some(format!("{HOOK_OK}[10:00:00.600] no .asi plugins in C:\\x\\mods (ViceMenu.asi and other plugins go beside ViceHook.dll)\n").into_bytes())), vec![NA], "no_asi_plugins");
    let no_image = HOOK_OK.replace("[10:00:00.200] game image at 00007FF850530000 (larp-image-0.dll), build 1794606036 (Xbox Series 1.0.2.1)\n", "");
    assert_eq!(mbench_vicehook::log::parse_hook(&mbench_vicehook::log::decode(no_image.as_bytes()).unwrap()).build_known, None);
    assert_eq!(set(&|fx| fx.hook = Some(no_image.clone().into_bytes())), vec![NA], "build_known None");
    let unknown = HOOK_OK.replace("build 1794606036 (Xbox Series 1.0.2.1)", "build 1 (UNKNOWN build, natives stay unbound)");
    assert_eq!(mbench_vicehook::log::parse_hook(&mbench_vicehook::log::decode(unknown.as_bytes()).unwrap()).build_known, Some(false));
    assert_eq!(set(&|fx| fx.hook = Some(unknown.clone().into_bytes())), vec![NA], "build_known Some(false)");
    // A junction or file in place of the vh folder.
    let mut fx = hooked_fx();
    fx.vh_dir = false;
    fx.hook = None;
    fx.director = None;
    let (_t, d) = write_fx(&fx);
    mbench_testkit::put(&d, "vh", "a file");
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HookedDormant, false), vec![NA], "vh is a file");
    let (t2, d2) = write_fx(&plain_fx());
    let target = mbench_testkit::mkdir(t2.path(), "elsewhere");
    mbench_testkit::put(&target, "ViceHook.log", HOOK_OK);
    mbench_testkit::put(&target, "lbench-director.log", DIR_OK);
    mbench_testkit::junction(&d2.join("vh"), &target);
    mbench_testkit::put(&d2, "summary.json", serde_json::to_vec(&hooked_fx().summary).unwrap());
    mbench_testkit::put(&d2, r"logs\play.log", &hooked_fx().play);
    assert_eq!(measure::overhead_codes(&d2, OverheadArm::HookedDormant, false), vec![NA], "vh is a junction");
}

#[test]
fn b3_hooked_summary_fields() {
    let set = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut fx = hooked_fx();
        f(&mut fx.summary);
        codes_of(&fx, OverheadArm::HookedDormant, false)
    };
    type Change = Box<dyn Fn(&mut serde_json::Value)>;
    let cases: Vec<(&str, Change)> = vec![
        ("vh_state_after INSTALLED", Box::new(|v| v["vicehook"]["vh_state_after"] = json!("INSTALLED"))),
        ("vh_state_after FOREIGN", Box::new(|v| v["vicehook"]["vh_state_after"] = json!("FOREIGN"))),
        ("vh_state_after null", Box::new(|v| v["vicehook"]["vh_state_after"] = json!(null))),
        ("vh_state_after missing", Box::new(|v| drop(v["vicehook"].as_object_mut().unwrap().remove("vh_state_after")))),
        ("vh_state_after not a string", Box::new(|v| v["vicehook"]["vh_state_after"] = json!(["CLEAN"]))),
        ("vh_uninstall_failed true", Box::new(|v| v["vicehook"]["vh_uninstall_failed"] = json!(true))),
        ("vh_uninstall_failed null", Box::new(|v| v["vicehook"]["vh_uninstall_failed"] = json!(null))),
        ("vh_uninstall_failed missing", Box::new(|v| drop(v["vicehook"].as_object_mut().unwrap().remove("vh_uninstall_failed")))),
        ("vh_uninstall_failed a string", Box::new(|v| v["vicehook"]["vh_uninstall_failed"] = json!("false"))),
        ("plan_sha256 set", Box::new(|v| v["director"]["plan_sha256"] = json!("ab".repeat(32)))),
        ("plan_sha256 missing", Box::new(|v| drop(v["director"].as_object_mut().unwrap().remove("plan_sha256")))),
        ("console_run_seen true", Box::new(|v| v["director"]["console_run_seen"] = json!(true))),
        ("console_run_seen null", Box::new(|v| v["director"]["console_run_seen"] = json!(null))),
        ("console_run_seen missing", Box::new(|v| drop(v["director"].as_object_mut().unwrap().remove("console_run_seen")))),
        ("vicehook key missing", Box::new(|v| drop(v.as_object_mut().unwrap().remove("vicehook")))),
        ("vicehook null", Box::new(|v| v["vicehook"] = json!(null))),
        ("director key missing", Box::new(|v| drop(v.as_object_mut().unwrap().remove("director")))),
        ("summary not an object", Box::new(|v| *v = json!([1]))),
    ];
    for (what, f) in cases {
        assert_eq!(set(&*f), vec![NA], "{what}");
    }
    // An unparseable summary file.
    let fx = hooked_fx();
    let (_t, d) = write_fx(&fx);
    mbench_testkit::put(&d, "summary.json", "{ not json");
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HookedDormant, false), vec![NA]);
}

#[test]
fn b3_hooked_mod_loaded_set_exact() {
    assert_eq!(measure::MOD_LOADED_EXPECTED, ["ViceHook"]);
    let mut extra = hooked_fx();
    extra.play.push_str("2026-12-09T10:00:00.700000Z  INFO larp::mods: mod loaded mod_name=evil path=C:\\x\\mods\\evil.dll\nMod evil loaded (C:\\x\\mods\\evil.dll).\n");
    assert_eq!(codes_of(&extra, OverheadArm::HookedDormant, false), vec![NA], "one extra mod loaded");
    let mut missing = hooked_fx();
    missing.play = "start\n".into();
    assert_eq!(codes_of(&missing, OverheadArm::HookedDormant, false), vec![NA], "the expected mod loaded line missing");
    // One form alone (an extra or a missing line in one form) also fails.
    let mut one = hooked_fx();
    one.play.push_str("Mod evil loaded (C:\\x\\mods\\evil.dll).\n");
    assert_eq!(codes_of(&one, OverheadArm::HookedDormant, false), vec![NA], "an extra stderr line");
    let mut dup = hooked_fx();
    dup.play.push_str("2026-12-09T10:00:00.700000Z  INFO larp::mods: mod loaded mod_name=ViceHook path=C:\\y\\ViceHook.dll\n");
    assert_eq!(codes_of(&dup, OverheadArm::HookedDormant, false), vec![NA], "the host loaded twice");
    // The Director loaded by larp itself (host not loaded) is a mismatch.
    let mut asi = hooked_fx();
    asi.play = "2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=lbench-director path=C:\\x\\mods\\lbench-director.asi\nMod lbench-director loaded (C:\\x\\mods\\lbench-director.asi).\n".into();
    assert_eq!(codes_of(&asi, OverheadArm::HookedDormant, false), vec![NA]);
}

#[test]
fn b3_cold_manifest_measured_only() {
    for arm in [OverheadArm::Plain, OverheadArm::HookedDormant] {
        let mut fx = if arm == OverheadArm::Plain { plain_fx() } else { hooked_fx() };
        fx.err = format!("2026-12-09T10:00:00.400000Z  INFO larp_gpu::pipeline::manifest: pipeline warm manifest: not read (no file)\n{}", fx.err);
        assert_eq!(codes_of(&fx, arm, true), vec!["COLD_MANIFEST"], "{arm:?} measured");
        assert_eq!(codes_of(&fx, arm, false), Vec::<&str>::new(), "{arm:?} warm-up");
        // In the other stream as well.
        let mut fx2 = if arm == OverheadArm::Plain { plain_fx() } else { hooked_fx() };
        fx2.play.push_str("2026-12-09T10:00:00.400000Z  INFO larp_gpu::pipeline::manifest: pipeline warm manifest: off\n");
        assert_eq!(codes_of(&fx2, arm, true), vec!["COLD_MANIFEST"], "{arm:?} play.log");
        // A loaded manifest is warm.
        let mut fx3 = if arm == OverheadArm::Plain { plain_fx() } else { hooked_fx() };
        fx3.err = format!("2026-12-09T10:00:00.400000Z  INFO larp_gpu::pipeline::manifest: pipeline warm manifest: loaded 12 entries\n{}", fx3.err);
        assert_eq!(codes_of(&fx3, arm, true), Vec::<&str>::new(), "{arm:?} warm");
    }
}

#[test]
fn b3_gpu_busy_from_the_meter() {
    let b = measure::meter_busy(meter_busy_lines(40.0, &[Some(40); 4]).as_bytes()).unwrap();
    assert!((b - 40.0).abs() < 1e-12, "{b}");
    let b = measure::meter_busy(meter_busy_lines(40.0, &[Some(40), Some(50), Some(60), Some(70)]).as_bytes()).unwrap();
    assert!((b - 55.0).abs() < 1e-12, "{b}");
    assert_eq!(measure::meter_busy(meter_busy_lines(40.0, &[Some(40), None, Some(40)]).as_bytes()), None, "one window's busy share unknown");
    assert_eq!(measure::meter_busy(b"no meter here\n"), None);
}

#[test]
fn b3_evaluate_env_and_busy() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    for cap in [60u32, 120] {
        let mut v = ov();
        v["frame_cap"] = json!(cap);
        let c = checked(&v);
        let envs = |arm: usize| -> Vec<String> { plan::planned_env_for(&p, &c.arms[arm], cap).into_iter().map(|(n, v)| format!("{n}={v}")).collect() };
        let opts = "2026-12-09T10:00:01.000000Z  INFO larp_hle::settings: settings       C:\\x\\settings.ini: 2 of 114 options set: upscaler=fsr, upscaler_mode=balanced\n";
        let mk = |arm: usize, e: Vec<String>| {
            let fx = Fx { summary: json!({ "env": e, "world_reached_s": 40 }), play: opts.into(), err: meter_busy_lines(40.0, &[Some(40); 4]), ..plain_fx() };
            let (t, d) = write_fx(&fx);
            let f = measure::evaluate(&p, &c, &table::production(), &c.arms[arm], &d, Some(0));
            drop(t);
            f
        };
        let f = mk(1, envs(1));
        assert!(f.ok(), "{:?}", f.codes);
        assert_eq!((f.gpu_busy_pct, f.effective_cap), (Some(40.0), Some(cap)));
        // A hooked launch recording NO_MODS=1.
        let f = mk(1, envs(0));
        assert_eq!(f.codes, vec!["ENV_MISMATCH"]);
        // A plain launch without NO_MODS, and one at another cap.
        assert_eq!(mk(0, envs(1)).codes, vec!["ENV_MISMATCH"]);
        let other: Vec<String> = envs(0).into_iter().map(|s| if s.contains("FRAME_RATE=") { format!("{}=30", table::full("FRAME_RATE")) } else { s }).collect();
        assert_eq!(mk(0, other).codes, vec!["ENV_MISMATCH"]);
        assert!(mk(0, envs(0)).ok());
    }
}

// ===================================================================== B5 verdict

pub(super) fn mf(fps: f64, cap: u32, busy: Option<f64>, fg: FgMode) -> Facts {
    Facts {
        fps: Some(fps),
        effective_cap: Some(cap),
        capped: measure::is_capped(fps, Some(cap)),
        fg,
        codes: vec![],
        fg_config: fg,
        fg_source: measure::FgSource::Config,
        fg_flag: None,
        pm_code: None,
        rendered_fps: None,
        displayed_fps: None,
        capped_meter: measure::is_capped(fps, Some(cap)),
        capped_rendered: None,
        meter_basis: measure::MeterBasis::Unknown,
        gpu_busy_pct: busy,
    }
}

/// Measured launches: A (arm 0) then B (arm 1), interleaved as the schedule
/// would, all at `cap`, busy 50%, FG off.
pub(super) fn pair(a: &[f64], b: &[f64], cap: u32) -> Vec<Measured> {
    let mut out = Vec::new();
    let (mut ia, mut ib) = (a.iter(), b.iter());
    loop {
        let (x, y) = (ia.next(), ib.next());
        if x.is_none() && y.is_none() {
            break;
        }
        for (arm, v) in [(0usize, x), (1, y)] {
            if let Some(f) = v {
                out.push(Measured { slot: Slot { idx: 2 * out.len() + 1, arm, warmup: false, round: 0 }, facts: mf(*f, cap, Some(50.0), FgMode::Off) });
            }
        }
    }
    out
}

pub(super) const A4: [f64; 4] = [40.0, 40.4, 39.6, 40.2];
pub(super) const B4: [f64; 4] = [40.1, 39.9, 40.3, 40.0];
pub(super) const A5: [f64; 5] = [40.0, 40.4, 39.6, 40.2, 39.8];
pub(super) const B4N: [f64; 4] = [38.0, 38.5, 37.6, 38.2];
pub(super) const A8: [f64; 8] = [40.0, 40.1, 39.9, 40.05, 39.95, 40.02, 39.98, 40.0];
pub(super) const B8: [f64; 8] = [40.01, 40.03, 39.97, 40.0, 40.02, 39.99, 40.0, 39.98];
pub(super) const B8N: [f64; 8] = [39.6, 39.7, 39.5, 39.65, 39.55, 39.62, 39.58, 39.6];

pub(super) fn smoke(bound: Bound) -> Overhead {
    Overhead { bound, grade: Grade::Smoke }
}

pub(super) fn cert(bound: Bound) -> Overhead {
    Overhead { bound, grade: Grade::Certificate }
}

/// The numbers in the goldens below are an independent computation
/// (Python 3 + SciPy `stats.t.ppf(0.95, df)`, Welch on ln fps), rounded to
/// two decimals: smoke equivalent +0.06 [-0.92, +1.06]; smoke not
/// equivalent -4.81 [-5.94, -3.67]; certificate equivalent +0.00 [-0.10,
/// +0.10]; certificate not equivalent -1.00 [-1.13, -0.87]; 4 A + 3 B
/// +0.13 [-0.91, +1.18].
#[test]
fn b5_verdicts_and_published_line_goldens() {
    type Case = (&'static str, Overhead, u32, Vec<Measured>, &'static str, Vec<&'static str>, &'static str);
    let cases: Vec<Case> = vec![
        ("smoke eq", smoke(Bound::Gpu), 60, pair(&A4, &B4, 60), "EQUIVALENT", vec![], "mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) +0.06% [-0.92, +1.06] (90% CI, 4+4 launches): equivalent within ±2%"),
        ("smoke neq", smoke(Bound::Gpu), 60, pair(&A5, &B4N, 60), "NOT_EQUIVALENT", vec![], "mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) -4.81% [-5.94, -3.67] (90% CI, 4+5 launches): not shown equivalent within ±2%"),
        ("cert eq", cert(Bound::Cpu), 60, pair(&A8, &B8, 60), "EQUIVALENT", vec![], "mbench overhead (certificate, cpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) +0.00% [-0.10, +0.10] (90% CI, 8+8 launches): equivalent within ±1%"),
        ("cert neq", cert(Bound::Gpu), 60, pair(&A8, &B8N, 60), "NOT_EQUIVALENT", vec![], "mbench overhead (certificate, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) -1.00% [-1.13, -0.87] (90% CI, 8+8 launches): not shown equivalent within ±1%"),
        ("insufficient", smoke(Bound::Gpu), 60, pair(&A4, &B4[..3], 60), "INSUFFICIENT", vec!["TOO_FEW_LAUNCHES"], "mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) +0.13% [-0.91, +1.18] (90% CI, 3+4 launches): insufficient launches"),
        ("undefined", smoke(Bound::Gpu), 60, pair(&[40.0; 4], &[40.0; 4], 60), "INSUFFICIENT", vec!["TOST_UNDEFINED"], "mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) n/a [n/a, n/a] (90% CI, 4+4 launches): insufficient launches"),
        ("none", smoke(Bound::Gpu), 60, vec![], "INSUFFICIENT", vec!["TOO_FEW_LAUNCHES", "TOST_UNDEFINED"], "mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) n/a [n/a, n/a] (90% CI, 0+0 launches): insufficient launches"),
    ];
    for (what, ov, cap, m, result, reasons, line) in cases {
        let v = report::overhead_verdict(ov, cap, &m);
        assert_eq!(v.result, result, "{what}: {v:?}");
        assert_eq!(v.reasons, reasons, "{what}");
        if !line.is_empty() {
            assert_eq!(v.published_line, line, "{what}");
        }
        assert_eq!((v.frame_cap, v.proven_ceiling), (cap, 60));
    }
}

#[test]
fn b5_vacuous_beats_equivalent_data() {
    // One launch at 55.0 fps with cap 60.
    let mut m = pair(&A4, &B4, 60);
    m[3].facts = mf(55.0, 60, Some(50.0), FgMode::Off);
    let v = report::overhead_verdict(smoke(Bound::Gpu), 60, &m);
    assert_eq!((v.result, v.reasons.clone()), ("GATE_VACUOUS", vec!["CAPPED"]));
    assert!(v.published_line.ends_with("launches): vacuous (capped)") && v.ratio_pct.is_some(), "{}", v.published_line);
    // One launch at 70 fps with frame_cap 120 (judged against the ceiling 60).
    let mut m = pair(&A4, &B4, 120);
    m[2].facts = mf(70.0, 120, Some(50.0), FgMode::Off);
    assert!(m[2].facts.capped);
    let v = report::overhead_verdict(smoke(Bound::Gpu), 120, &m);
    assert_eq!((v.result, v.reasons.clone()), ("GATE_VACUOUS", vec!["CAPPED"]));
    assert!(v.published_line.starts_with("mbench overhead (smoke, gpu-bound, frame cap 120): "), "{}", v.published_line);
    // Effective caps differ.
    let mut m = pair(&A4, &B4, 60);
    m[1].facts.effective_cap = Some(120);
    let v = report::overhead_verdict(smoke(Bound::Gpu), 60, &m);
    assert_eq!((v.result, v.reasons), ("GATE_VACUOUS", vec!["CAP_DIFFERS"]));
    // Vacuous beats invalid too.
    let mut m = pair(&A4, &B4, 60);
    m[0].facts = mf(56.0, 60, Some(99.0), FgMode::On);
    assert_eq!(report::overhead_verdict(smoke(Bound::Cpu), 60, &m).result, "GATE_VACUOUS");
}

#[test]
fn b5_invalid_cpu_bound_and_fg() {
    let mut m = pair(&A4, &B4, 60);
    m[4].facts.gpu_busy_pct = Some(95.0);
    let v = report::overhead_verdict(smoke(Bound::Cpu), 60, &m);
    assert_eq!((v.result, v.reasons.clone(), v.gpu_busy_max_pct), ("GATE_INVALID", vec!["GPU_BOUND"], Some(95.0)));
    assert!(v.published_line.ends_with("launches): invalid (GPU_BOUND)"), "{}", v.published_line);
    // The same data GPU-bound is a TOST result.
    assert_eq!(report::overhead_verdict(smoke(Bound::Gpu), 60, &m).result, "EQUIVALENT");
    let mut m = pair(&A4, &B4, 60);
    m[5].facts.gpu_busy_pct = Some(94.99);
    assert_eq!(report::overhead_verdict(smoke(Bound::Cpu), 60, &m).result, "EQUIVALENT", "94.99 is below 95");
    let mut m = pair(&A4, &B4, 60);
    m[2].facts.gpu_busy_pct = None;
    let v = report::overhead_verdict(smoke(Bound::Cpu), 60, &m);
    assert_eq!((v.result, v.reasons), ("GATE_INVALID", vec!["GPU_BUSY_UNKNOWN"]));
    let mut m = pair(&A4, &B4, 60);
    m[1].facts.fg = FgMode::On;
    let v = report::overhead_verdict(smoke(Bound::Gpu), 60, &m);
    assert_eq!((v.result, v.reasons.clone()), ("GATE_INVALID", vec!["FG_DIFFERS"]));
    assert!(v.published_line.ends_with("invalid (FG_DIFFERS)"));
    // Shared FG on is not a mismatch.
    let mut m = pair(&A4, &B4, 60);
    for x in &mut m {
        x.facts.fg = FgMode::On;
    }
    assert_eq!(report::overhead_verdict(smoke(Bound::Gpu), 60, &m).result, "EQUIVALENT");
}

// ===================================================================== B6 report

#[test]
fn b6_overhead_table_and_page() {
    let ids = vec!["a-plain".to_string(), "b-hooked".to_string()];
    let m = pair(&A4, &B4, 60);
    let plain = report::build_pm(&ids, 60, false, &m);
    let json_plain = serde_json::to_string_pretty(&plain).unwrap();
    assert!(!json_plain.contains("overhead") && plain.schema == "mbench-sweep-table/3");
    assert!(!report::html(&plain, "SWEEP COMPLETE\n").contains("overhead"));
    assert_eq!(report::build(&ids, 60, &m), plain, "build is build_pm(.., false, ..)");
    let t = report::build_overhead(&ids, 60, false, smoke(Bound::Gpu), &m);
    assert_eq!(t.schema, "mbench-sweep-table/4");
    let mut without = t.clone();
    without.overhead = None;
    without.schema = report::TABLE_SCHEMA;
    assert_eq!(without, plain, "the /3 part is unchanged");
    let j: serde_json::Value = serde_json::from_str(&serde_json::to_string_pretty(&t).unwrap()).unwrap();
    assert_eq!(j["overhead"]["result"], "EQUIVALENT");
    assert_eq!(j["overhead"]["n_plain"], 4);
    for k in ["bound", "grade", "margin_pct", "frame_cap", "proven_ceiling", "n_plain", "n_hooked", "ratio_pct", "ci90_low_pct", "ci90_high_pct", "gpu_busy_max_pct", "result", "reasons", "published_line"] {
        assert!(j["overhead"].get(k).is_some(), "{k}");
    }
    assert_eq!(j["overhead"].as_object().unwrap().len(), 14);
    let page = report::html(&t, "SWEEP COMPLETE\n");
    assert!(page.contains(&t.overhead.as_ref().unwrap().published_line.replace('&', "&amp;")), "{page}");
    assert!(page.contains("<h2>overhead gate</h2>"));
}

// ===================================================================== B7 runner

/// Fake hook files under `dir` (two plain files).
pub(super) fn fake_hooks(dir: &Path) -> HookPaths {
    let h = HookPaths { vicehook_dll: dir.join("vicehook").join("out").join("ViceHook.dll"), director_asi: dir.join("director").join("out").join("lbench-director.asi") };
    mbench_testkit::put(h.vicehook_dll.parent().unwrap(), "ViceHook.dll", "fake dll");
    mbench_testkit::put(h.director_asi.parent().unwrap(), "lbench-director.asi", "fake asi");
    h
}

/// A counting seam: call `n` (1-based) runs `f(n)`.
pub(super) fn counting<'a>(n: Rc<Cell<usize>>, f: impl Fn(usize) -> Result<(), &'static str> + 'a) -> crate::armgate::ArmGateSeam<'a> {
    Box::new(move || {
        n.set(n.get() + 1);
        f(n.get()).map_err(|w| crate::Refusal::new(crate::codes::ARM_GATE_REFUSED, w))
    })
}

/// An overhead context: the fake tool in mode `ok` plus `extra`, fake hooks
/// under `hooks_dir`, the given seam.
fn ov_ctx<'a>(env: &Env, extra: &[&str], hooks_dir: &Path, seam: crate::armgate::ArmGateSeam<'a>) -> Ctx<'a> {
    // Per-launch variation, so the Welch interval is defined.
    let extra: Vec<String> = ["--jitter-pct", "0.5"].iter().chain(extra.iter()).map(|s| s.to_string()).collect();
    let mut c = env.ctx(env.paths("ok", &extra), &NotElevated, fixture_pins(), None);
    c.gate = Some(seam);
    c.hooks = fake_hooks(hooks_dir);
    c
}

pub(super) fn sweep_dir_of(env: &Env, run: &RunId) -> PathBuf {
    for e in std::fs::read_dir(env.runs.path()).unwrap().flatten() {
        let d = e.path().join(format!("sweep-{}", run.hex()));
        if d.is_dir() {
            return d;
        }
    }
    panic!("no sweep dir")
}

pub(super) fn journal_of(env: &Env, run: &RunId) -> Vec<durable::Record> {
    durable::parse_journal(&std::fs::read(sweep_dir_of(env, run).join("journal.jsonl")).unwrap(), 1000).unwrap().records
}

pub(super) fn table_of(o: &runner::Outcome) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(o.report_dir.as_ref().unwrap().join("table.json")).unwrap()).unwrap()
}

/// Every `args.txt` the fake tool wrote, with its launch name.
pub(super) fn argvs(env: &Env) -> Vec<(String, String)> {
    mbench_testkit::walk(env.runs.path()).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "args.txt")).map(|p| (p.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(p).unwrap())).collect()
}

pub(super) fn started_finished(j: &[durable::Record]) -> (usize, usize) {
    (j.iter().filter(|r| matches!(r, durable::Record::Started { .. })).count(), j.iter().filter(|r| matches!(r, durable::Record::Finished { .. })).count())
}

pub(super) fn pass_all(n: Rc<Cell<usize>>) -> crate::armgate::ArmGateSeam<'static> {
    counting(n, |_| Ok(()))
}

#[test]
fn b7_smoke_pair_equivalent_and_argv() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let n = Rc::new(Cell::new(0));
    let ctx = ov_ctx(&env, &["--hooked-fps-pct", "0"], side.path(), pass_all(n.clone()));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.launches, o.failed), ("COMPLETE", 18, 0), "{o:?}");
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "restored byte-identical");
    let t = table_of(&o);
    assert_eq!(t["schema"], "mbench-sweep-table/4");
    assert_eq!(t["overhead"]["result"], "EQUIVALENT", "{t}");
    assert_eq!((t["overhead"]["n_plain"].as_u64(), t["overhead"]["n_hooked"].as_u64()), (Some(5), Some(4)));
    assert!(t["overhead"]["published_line"].as_str().unwrap().starts_with("mbench overhead (smoke, gpu-bound, frame cap 60): hooked dormant vs plain (mods loader off) "));
    // Gate calls: 2 at preflight, 3 per overhead spawn.
    assert_eq!(n.get(), 2 + 3 * 18);
    // Argv: the hooked arm carries exactly the three hook arguments after -SweepId; plain none.
    let c = spec::check(&overhead_spec("smoke", "gpu", 4), &table::production()).unwrap();
    let slots = plan::schedule(&c);
    let a = argvs(&env);
    assert_eq!(a.len(), 18);
    for (name, x) in a {
        let idx: usize = name.split('-').nth(1).unwrap().parse().unwrap();
        let lines: Vec<&str> = x.lines().collect();
        let hooked = slots[idx].arm == 1;
        let sid = lines.iter().position(|l| *l == "-SweepId").unwrap();
        assert_eq!(lines[sid + 1], o.run.hex());
        for f in ["-OverheadHooked", "-ViceHook", "-Director"] {
            assert_eq!(lines.contains(&f), hooked, "{name}: {f}");
        }
        assert!(!lines.contains(&"-FrameCap"));
        if hooked {
            let tail: Vec<&str> = lines[lines.len() - 5..].to_vec();
            assert_eq!(tail, ["-OverheadHooked", "-ViceHook", ctx.hooks.vicehook_dll.to_str().unwrap(), "-Director", ctx.hooks.director_asi.to_str().unwrap()]);
        }
    }
    // `sweep report` rebuilds the same verdict from the folders.
    let (d, _) = runner::report(&ctx, &overhead_spec("smoke", "gpu", 4), &o.run).unwrap();
    let t2: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("table.json")).unwrap()).unwrap();
    assert_eq!(t2["overhead"], t["overhead"]);
}

#[test]
fn b7_smoke_pair_minus_5_not_equivalent() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &["--hooked-fps-pct", "-5"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    let t = table_of(&o);
    assert_eq!(t["overhead"]["result"], "NOT_EQUIVALENT", "{t}");
    let r = t["overhead"]["ratio_pct"].as_f64().unwrap();
    assert!((r + 5.0).abs() < 0.5, "{r}");
}

#[test]
fn b7_cpu_bound_pairs() {
    let _g = shared();
    for (busy, want) in [("97", "GATE_INVALID"), ("50", "EQUIVALENT")] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = ov_ctx(&env, &["--busy", busy], side.path(), pass_all(Rc::new(Cell::new(0))));
        let o = runner::run(&ctx, &overhead_spec("smoke", "cpu", 4), true).unwrap();
        assert_eq!(o.state, "COMPLETE", "{o:?}");
        let t = table_of(&o);
        assert_eq!(t["overhead"]["result"], want, "busy {busy}: {t}");
        assert_eq!(t["overhead"]["gpu_busy_max_pct"].as_f64(), Some(busy.parse::<f64>().unwrap()));
    }
    // Busy share unknown: CPU-bound invalid.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &["--busy-unknown"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let t = table_of(&runner::run(&ctx, &overhead_spec("smoke", "cpu", 4), true).unwrap());
    assert_eq!((t["overhead"]["result"].as_str(), t["overhead"]["reasons"][0].as_str()), (Some("GATE_INVALID"), Some("GPU_BUSY_UNKNOWN")));
}

#[test]
fn b7_cold_manifest_launch_fails_and_is_retried() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    // Slot 3 is a measured launch (each measured follows its warm-up).
    let ctx = ov_ctx(&env, &["--cold-on", "3"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.failed), ("COMPLETE", 1), "{o:?}");
    assert!(o.codes.contains(&"COLD_MANIFEST"), "{o:?}");
    let j = journal_of(&env, &o.run);
    let fails: Vec<(usize, Option<String>)> = j.iter().filter_map(|r| if let durable::Record::Finished { idx, ok: false, code, .. } = r { Some((*idx, code.clone())) } else { None }).collect();
    assert_eq!(fails, vec![(3, Some("COLD_MANIFEST".to_string()))]);
    assert!(j.iter().any(|r| matches!(r, durable::Record::Finished { idx: 3, warmup: false, ok: true, attempt: 2, .. })), "the slot is retried (a warm-up, then the measured launch)");
    assert_eq!(table_of(&o)["overhead"]["n_hooked"], 4);
    // A cold warm-up is not a failure.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &["--cold-on", "2"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.failed), ("COMPLETE", 0), "{o:?}");
}

#[test]
fn b7_no_hook_logs_is_not_applied_and_stops() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &["--no-hook-logs"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    // V1-1's stop rules: the hooked arm fails twice in a row and is stopped.
    assert!(o.codes.contains(&"OVERHEAD_ARM_NOT_APPLIED") && o.codes.contains(&"VARIANT_STOPPED"), "{o:?}");
    assert_eq!(o.failed, 2, "{o:?}");
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before);
    let t = table_of(&o);
    assert_eq!((t["overhead"]["result"].as_str(), t["overhead"]["n_hooked"].as_u64()), (Some("INSUFFICIENT"), Some(0)));
    // A plain launch with a mod loaded line.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &["--plain-mod-line"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!(o.state, "STOPPED", "{o:?}");
    assert!(o.codes.contains(&"OVERHEAD_ARM_NOT_APPLIED") && o.codes.contains(&"SWEEP_STOPPED_FAILURES"), "{o:?}");
}

#[test]
fn b7_gate_calls_ordinary_sweep_unchanged() {
    let _g = shared();
    let env = Env::new();
    let n = Rc::new(Cell::new(0));
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    ctx.gate = Some(pass_all(n.clone()));
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), true).unwrap();
    assert_eq!((o.state, o.launches), ("COMPLETE", 6));
    assert_eq!(n.get(), 1 + 6, "one at preflight, one per spawn");
    let t = table_of(&o);
    assert!(t.get("overhead").is_none() && t["schema"] == "mbench-sweep-table/3");
    // An ordinary sweep's gate refusal message is unchanged (no sentence).
    let env = Env::new();
    let n = Rc::new(Cell::new(0));
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    ctx.gate = Some(counting(n.clone(), |k| if k == 3 { Err("failed clause a") } else { Ok(()) }));
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), true).unwrap();
    assert_eq!(o.state, "STOPPED");
    assert_eq!(o.notes[0], "ARM_GATE_REFUSED: failed clause a");
    assert!(!o.notes.iter().any(|x| x.contains("ViceHook")));
    let j = journal_of(&env, &o.run);
    assert_eq!(started_finished(&j), (1, 1), "no orphan Started");
}

#[test]
fn b7_failing_gates() {
    let _g = shared();
    // Post-exit (call 5: preflight 1-2, spawn 1 at 3-4, after it 5).
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), |k| if k == 5 { Err("failed clause a") } else { Ok(()) }));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 1), "{o:?}");
    assert!(o.codes.contains(&"ARM_GATE_REFUSED"), "{o:?}");
    assert_eq!(o.notes[0], format!("ARM_GATE_REFUSED: failed clause a (after the launch); {}", runner::VH_MAY_BE_INSTALLED));
    assert!(o.notes[0].contains("ViceHook may still be installed in the test copy; do not launch it until the V1-4 manual rollback has run."));
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "restored byte-identical");
    assert!(!env.runs.path().join("sweep-armed.json").exists(), "marker removed after the restore");
    let j = journal_of(&env, &o.run);
    assert!(matches!(&j[..], [durable::Record::Started { idx: 0, attempt: 0, .. }, durable::Record::Finished { idx: 0, attempt: 0, ok: false, code: Some(c), .. }] if c == "ARM_GATE_REFUSED"), "{j:?}");
    // A post-exit refusal after a later launch.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), |k| if k == 2 + 3 * 6 { Err("failed clause f") } else { Ok(()) }));
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 6), "{o:?}");
    let j = journal_of(&env, &o.run);
    assert_eq!(started_finished(&j), (6, 6));
    // A pre-spawn arm `none` failure (call 4): no Started record at all.
    for k in [3usize, 4, 7] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = ov_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), move |c| if c == k { Err("failed clause b") } else { Ok(()) }));
        let before = mbench_testkit::snapshot(env.root.path());
        let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
        assert_eq!(o.state, "STOPPED");
        assert_eq!(o.notes[0], "ARM_GATE_REFUSED: failed clause b", "call {k}: a pre-spawn refusal keeps its message");
        let j = journal_of(&env, &o.run);
        let (s, f) = started_finished(&j);
        assert_eq!(s, f, "call {k}: no orphan Started");
        assert_eq!(s, if k == 7 { 1 } else { 0 });
        assert_eq!(mbench_testkit::snapshot(env.root.path()), before);
    }
    // Preflight refusals (calls 1 and 2): zero writes and spawns.
    for k in [1usize, 2] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = ov_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), move |c| if c == k { Err("failed clause c") } else { Ok(()) }));
        let before = env.snapshot();
        assert_eq!(runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap_err().code, "ARM_GATE_REFUSED");
        assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0));
        assert_eq!(env.snapshot(), before);
    }
}

#[test]
fn b7_missing_or_reparse_hooks_refuse_before_any_write() {
    let _g = shared();
    /// Which hook files exist and as what (`file`, `dir`, `junction`, absent).
    type Make = fn(&Path) -> HookPaths;
    fn paths(side: &Path) -> HookPaths {
        HookPaths { vicehook_dll: side.join("vicehook").join("out").join("ViceHook.dll"), director_asi: side.join("director").join("out").join("lbench-director.asi") }
    }
    fn file(p: &Path) {
        mbench_testkit::put(p.parent().unwrap(), &p.file_name().unwrap().to_string_lossy(), "fake");
    }
    fn junction_at(p: &Path, side: &Path) {
        let real = mbench_testkit::mkdir(side, &format!("real-{}", p.file_name().unwrap().to_string_lossy()));
        mbench_testkit::mkdir(p.parent().unwrap(), ".");
        mbench_testkit::junction(p, &real);
    }
    let cases: [(&str, Make); 5] = [
        ("dll missing", |side| {
            let h = paths(side);
            file(&h.director_asi);
            h
        }),
        ("asi missing", |side| {
            let h = paths(side);
            file(&h.vicehook_dll);
            h
        }),
        ("dll is a folder", |side| {
            let h = paths(side);
            mbench_testkit::mkdir(&h.vicehook_dll, ".");
            file(&h.director_asi);
            h
        }),
        ("asi is a junction", |side| {
            let h = paths(side);
            file(&h.vicehook_dll);
            junction_at(&h.director_asi, side);
            h
        }),
        ("dll is a junction", |side| {
            let h = paths(side);
            junction_at(&h.vicehook_dll, side);
            file(&h.director_asi);
            h
        }),
    ];
    for (what, make) in cases {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
        ctx.hooks = make(side.path());
        let before = env.snapshot();
        let s = overhead_spec("smoke", "gpu", 4);
        assert_eq!(runner::run(&ctx, &s, true).unwrap_err().code, "OVERHEAD_HOOKS_MISSING", "{what}");
        assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), true).unwrap_err().code, "OVERHEAD_HOOKS_MISSING", "{what}");
        assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: OVERHEAD_HOOKS_MISSING\n"), "{what}");
        assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0), "{what}");
        assert_eq!(env.snapshot(), before, "{what}");
    }
    // Both plain files: the same context passes the hook check.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
    ctx.hooks = fake_hooks(side.path());
    assert!(runner::plan(&ctx, &overhead_spec("smoke", "gpu", 4)).unwrap().contains("launch decision: PROCEED\n"));
    // The test context's default hook paths do not exist; production derives them.
    let env = Env::new();
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
    assert!(!ctx.hooks.vicehook_dll.exists() && !ctx.hooks.director_asi.exists());
    assert_eq!(runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap_err().code, "OVERHEAD_HOOKS_MISSING");
    let h = runner::production_hooks(Some(Path::new(r"C:\LA")));
    assert_eq!((h.vicehook_dll, h.director_asi), (PathBuf::from(r"C:\LA\mbench\vicehook\out\ViceHook.dll"), PathBuf::from(r"C:\LA\mbench\director\out\lbench-director.asi")));
    let h = runner::production_hooks(None);
    assert!(h.vicehook_dll.as_os_str().is_empty() && !mbench_detect::fsread::is_plain_file(&h.vicehook_dll));
}

#[test]
fn b7_vh_marker() {
    let _g = shared();
    // Present at preflight: refused, zero writes and spawns.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = ov_ctx(&env, &[], side.path(), pass_all(Rc::new(Cell::new(0))));
    mbench_testkit::put(env.runs.path(), "vh-armed.json", "{}");
    let before = env.snapshot();
    let s = overhead_spec("smoke", "gpu", 4);
    assert_eq!(runner::run(&ctx, &s, true).unwrap_err().code, "VH_MARKER_PRESENT");
    assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), true).unwrap_err().code, "VH_MARKER_PRESENT");
    assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: VH_MARKER_PRESENT\n"));
    assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0));
    assert_eq!(env.snapshot(), before);
    // Created by a gate seam before the second spawn (call 6 = spawn 2's arm
    // `sweep` gate): stop with restore, no orphan Started.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let runs = env.runs.path().to_path_buf();
    let ctx = ov_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), move |k| {
        if k == 6 {
            mbench_testkit::put(&runs, "vh-armed.json", "{}");
        }
        Ok(())
    }));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 1), "{o:?}");
    assert!(o.codes.contains(&"VH_MARKER_PRESENT"), "{o:?}");
    assert_eq!(started_finished(&journal_of(&env, &o.run)), (1, 1));
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before);
    // An ordinary sweep with the file present is unaffected.
    let env = Env::new();
    mbench_testkit::put(env.runs.path(), "vh-armed.json", "{}");
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
}

/// SECV12a-7 / -6 with the real V1-P gate over a fake package: a file
/// appearing in the `%LOCALAPPDATA%\larp\mods` stand-in during the first
/// launch makes the post-exit arm `none` gate refuse (`CLEAN` covers it).
#[test]
fn b7_real_gate_non_empty_loader_folder_after_a_launch() {
    use mbench_testkit as tk;
    use mbench_vicehook::state::{self, Arm, VhEnv};
    use mbench_vicehook::{manifest, Pin};
    let _g = shared();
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
    let venv = VhEnv { host: mbench_detect::scan::HostEnv { local_appdata: Some(la.clone()), ..Default::default() }, temp: Some(temp) };
    let vpins = mbench_runtime::TestCopyPins::parse(&manifest::capture(root, Some(&game.join("game_scarlett_master.exe"))).expect("capture")).expect("pins");
    let n = Rc::new(Cell::new(0usize));
    let (n2, root2, la2, vp2) = (n.clone(), root.to_path_buf(), la.clone(), vpins.clone());
    let seam: crate::armgate::ArmGateSeam<'_> = Box::new(move || {
        n2.set(n2.get() + 1);
        if n2.get() == 5 {
            tk::vh::mods_file(&la2.join("larp").join("mods"), "left.asi", "x");
        }
        let pkg = state::check_package(&root2).expect("package");
        let r = state::state_with_gate(&pkg, &venv, &Pin::VICEHOOK, None, Arm::None, &vp2, "digest");
        crate::armgate::decide_for(&r.arm_gate, Arm::None)
    });
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    ctx.gate = Some(seam);
    ctx.vp_optiscaler_ini = vpins.optiscaler_ini.clone();
    ctx.hooks = fake_hooks(side.path());
    let before = tk::snapshot(root);
    let o = runner::run(&ctx, &overhead_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 1), "{o:?}");
    assert!(o.notes[0].starts_with("ARM_GATE_REFUSED: ") && o.notes[0].ends_with(runner::VH_MAY_BE_INSTALLED), "{:?}", o.notes);
    assert_eq!(tk::snapshot(root), before);
    assert_eq!(n.get(), 5);
}

#[test]
fn b7_presentmon_pair_through_pmlive() {
    use crate::pmcap::{CaptureOut, PmTiming};
    use std::time::Duration;
    let _g = exclusive();
    let env = Env::new();
    let side = mbench_testkit::temp();
    mbench_testkit::sweep::FakeLarp::exe(env.root.path());
    let mut ctx = env.ctx(env.paths("pmlive", &["--hold-ms".into(), "2000".into(), "--jitter-pct".into(), "0.5".into()]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
    ctx.hooks = fake_hooks(side.path());
    ctx.pm_timing = Some(PmTiming { settle: Duration::from_millis(500), poll: Duration::from_millis(100) });
    ctx.pm_ready = Some(Box::new(|| Ok(())));
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c2 = calls.clone();
    ctx.pm_capture = Some(Box::new(move |r| {
        c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        CaptureOut { code: "OK", summary: Some(super::fg_tests::pm_summary(r.launch_id, 41.0, 82.0, 2500)), series: None, diag: None }
    }));
    let mut v = overhead_spec_value("smoke", "gpu", 4);
    v["presentmon"] = json!(true);
    let s = serde_json::to_vec(&v).unwrap();
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.launches, o.failed), ("COMPLETE", 18, 0), "{o:?}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 9, "one capture per measured launch");
    let t = table_of(&o);
    assert!(t["rendered_comparisons"].is_array(), "{t}");
    assert_eq!(t["presentmon"], true);
    assert_eq!(t["overhead"]["result"], "EQUIVALENT", "the verdict is on meter fps: {t}");
}

// ===================================================================== B9 privacy

#[test]
fn b9_hook_paths_never_reach_outputs() {
    let _g = shared();
    let needle = "zedhookneedle";
    let env = Env::new();
    let side = mbench_testkit::temp();
    let hooks_dir = mbench_testkit::mkdir(side.path(), needle);
    let mut ctx = ov_ctx(&env, &[], &hooks_dir, pass_all(Rc::new(Cell::new(0))));
    ctx.needles.add(mbench_core::privacy::NeedleKind::Username, needle);
    assert!(ctx.hooks.vicehook_dll.to_string_lossy().contains(needle));
    let s = overhead_spec("smoke", "gpu", 4);
    let plan_out = runner::plan(&ctx, &s).unwrap();
    assert!(plan_out.contains("launch decision: PROCEED"), "{plan_out}");
    assert!(plan_out.contains(r"tool args added: -OverheadHooked -ViceHook <vicehook_out>\ViceHook.dll -Director <director_out>\lbench-director.asi"), "{plan_out}");
    assert!(!plan_out.contains(needle), "sweep plan");
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    let rd = o.report_dir.clone().unwrap();
    for f in [rd.join("table.json"), rd.join("report.html"), rd.join("status.txt"), sweep_dir_of(&env, &o.run).join("journal.jsonl")] {
        let b = std::fs::read_to_string(&f).unwrap();
        assert!(!b.contains(needle), "{}", f.display());
    }
    assert!(!format!("{o:?}").contains(needle));
    // The tool argv (the only place) does carry it.
    assert!(argvs(&env).iter().any(|(_, a)| a.contains(needle)));
    let (d, _) = runner::report(&ctx, &s, &o.run).unwrap();
    for n in ["table.json", "report.html", "status.txt"] {
        assert!(!std::fs::read_to_string(d.join(n)).unwrap().contains(needle), "{n}");
    }
}
