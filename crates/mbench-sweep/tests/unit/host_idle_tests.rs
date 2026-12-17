// SPDX-License-Identifier: GPL-3.0-or-later
//! PLAN-V1 V1-2b (rev 2) build acceptance C1-C5: the `host_idle` arm (R13
//! arm B, the pinned ViceHook alone) on the merged V1-2a overhead gate. The
//! spec rule O2, the plan, the host-idle rule (a)-(g) per launch folder,
//! the verdict and its table, and whole B-vs-A sweeps through the runner
//! and the fake tool on a fake package tree (fake hook files, fake runs
//! folder). Console logs are synthesized, never copied from a real run.
//! Nothing here reads or writes the real test copy, `runs\`,
//! `%LOCALAPPDATA%` or `%TEMP%\ViceHook`, and no test reaches the
//! production gate (the one `#[ignore]` replay below is read-only and runs
//! only when asked for by name).

use super::overhead_tests::{
    argvs, cert, checked, code, code_v, codes_of, counting, env_table, fake_hooks, golden_line, golden_specs, hooked_fx, journal_of, meter_busy_lines, mf, pair, pass_all, smoke, started_finished, sweep_dir_of, table_of, A4, A5, A8, B4, B4N, B8, B8N, GOLDEN_MASTER, NA,
};
use super::*;
use crate::measure::{self, FgMode};
use crate::plan::{self, HookPaths};
use crate::report::{self, Measured};
use crate::runner::{self, Ctx};
use crate::spec::{self, Bound, Overhead, OverheadArm};
use crate::{table, RunId};
use serde_json::json;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// ===================================================================== helpers

/// A host-idle overhead spec: [`overhead_spec_value`] with the variant
/// `b-host-idle` (overhead_arm `host_idle`); every other field unchanged.
fn hi_value(grade: &str, bound: &str, repeats: u32) -> serde_json::Value {
    let mut v = overhead_spec_value(grade, bound, repeats);
    v["variants"][0]["id"] = json!("b-host-idle");
    v["variants"][0]["edits"][0]["value"] = json!("host_idle");
    v
}

fn hi_spec(grade: &str, bound: &str, repeats: u32) -> Vec<u8> {
    serde_json::to_vec(&hi_value(grade, bound, repeats)).unwrap()
}

fn hi() -> serde_json::Value {
    hi_value("smoke", "gpu", 4)
}

fn test_paths() -> crate::paths::Paths {
    crate::paths::Paths::for_test(Path::new(r"C:\T"), Path::new(r"C:\R"), Path::new(r"C:\x\t.exe"), vec![], "x")
}

/// The V1-2a overhead spec lines captured from a master (`86ded02`)
/// worktree before any V1-2b edit (`planned_env_for` and
/// `overhead_tool_args` with fixed hook paths): sha256, arm identities,
/// the planned env of both arms, every launch's argv, the launch count.
const OV_GOLDEN_MASTER: &str = "\
OVGOLDEN smoke-gpu-4 sha=e40bed673263ff442947cd7b56527748f44c485095d7e6a7a9b75ca3144b4644 ids=b9825bbffbc39cc21c113fc71c1d3f210b66ba7ee3c155682e0b33dcb65cee3d,3e0da6ab93ccf24469ab3039cb22b0852af9a2ce66ed4d9ba696c8b2f0fb304a env=1ae9e67ab1d77ba234900242678014b0dac7280e8781481ce9b1ef5c0954b637 args=8bee446f711326ac39351aabd5603c96396d1330752d255ce73867b751370db4 slots=18
OVGOLDEN smoke-cpu-4 sha=cc07f859c11648028fa57bb0477487b8ef321272d7ab26135d03fd6dea11831d ids=b9825bbffbc39cc21c113fc71c1d3f210b66ba7ee3c155682e0b33dcb65cee3d,3e0da6ab93ccf24469ab3039cb22b0852af9a2ce66ed4d9ba696c8b2f0fb304a env=1ae9e67ab1d77ba234900242678014b0dac7280e8781481ce9b1ef5c0954b637 args=8bee446f711326ac39351aabd5603c96396d1330752d255ce73867b751370db4 slots=18
OVGOLDEN certificate-gpu-8 sha=957629753cfcd76a4564b4f57be40e90badf4ad7591b750000954637a1228a7d ids=b9825bbffbc39cc21c113fc71c1d3f210b66ba7ee3c155682e0b33dcb65cee3d,3e0da6ab93ccf24469ab3039cb22b0852af9a2ce66ed4d9ba696c8b2f0fb304a env=1ae9e67ab1d77ba234900242678014b0dac7280e8781481ce9b1ef5c0954b637 args=91960725218226e06a247e4d60d7368bcce8f4c3357d57e6d297f94061278da8 slots=34
OVGOLDEN certificate-cpu-8 sha=a7337c0fa81d98018ac77d6d86eb2d5209a4acfc93bdeff0e798bc82cd1517dc ids=b9825bbffbc39cc21c113fc71c1d3f210b66ba7ee3c155682e0b33dcb65cee3d,3e0da6ab93ccf24469ab3039cb22b0852af9a2ce66ed4d9ba696c8b2f0fb304a env=1ae9e67ab1d77ba234900242678014b0dac7280e8781481ce9b1ef5c0954b637 args=91960725218226e06a247e4d60d7368bcce8f4c3357d57e6d297f94061278da8 slots=34
OVGOLDEN smoke-gpu-4-cap120 sha=b654af66ab38ffe60c0710902968c1bc3997997fcd3aa7c787a3fb802c523195 ids=460a88124fca75cc190442c2265b3f060f5c980e31513b321eed76df23ae57b3,e42929d47844d7df7037bb656737d10a6aae8e9beb199b49f8abf96e560c5582 env=e2fd9e1aff82a25394c1e7f0a8d9a48edda00fd881b3c6e66987638716cde0e5 args=ba6656516987fd3f8abdc0e5de03add5690f698ab89b3522d8d65e3745eedcb6 slots=18
OVGOLDEN smoke-gpu-4-cap240 sha=104176589a3813bdfb12c252a4778652b331846b1231d293f9b23b20f5d93474 ids=5ce3b5fc3ffb16590ecf85d4fbb323489cba0f80d2683025879644beb3f4fa71,cb28b98269a075fce062081f8a86df584a106cb741cb985850575d545ad1c89b env=4f0b095523d158d99671b7d7d375a5f95ef6eb3867347aced2b15eb3867c3b6d args=0c66989dde98d42b3ffe276caa1c78e5d2a54081fa6602041ca750b1b05bb1ff slots=18
";

/// The V1-2a overhead table and page hashes captured from the same master
/// worktree (`report::build_overhead` + `report::html`, pretty JSON + "\n").
// R2/R3 rename (2026-12-14): regenerated. R2: "lbench" -> "mbench" in the published line and the page title (html hash).
// R3: the table schema id is `mbench-sweep-table/3,4` now (json hash; the html hash is unchanged by it).
const TAB_GOLDEN_MASTER: &str = "\
TABGOLDEN smoke-eq pm=false json=e17cf715067caf119d478019cd8585fec006ab81acd769a14d4be5e670b13eb6 html=37c121331d1f45557f8ba51840fd8fd3ae9cafb28905bf13969dc308dc35d826
TABGOLDEN smoke-eq pm=true json=f5675b8988787d6fa92c372c2deaab43e3c71d088741c82d75336a68aa82585b html=ce3e9937163cbeea07fdd5309e8f5175fe36ad648a3159afd0979fee11cb6a78
TABGOLDEN smoke-neq pm=false json=034f55cfb82b59a0c59d176849dbf5cdeec6c968561da8664de7a596e82b17b5 html=332a1afe274f78da44cd5e0956deaa503664554a74f948a55cc2190463a9e303
TABGOLDEN smoke-neq pm=true json=a9008bd7b870a48a67e9dfb15a54519db5ca4c51da963e52f5f9147a5d1c595e html=3d1b0ffa429938076a3565435691e355616596b3a05152756249ffd468d6f8f8
TABGOLDEN cert-eq pm=false json=f4f3ce28cd0f19b4f7a2d3a22da33ecf5e61cd7593f73bcb58add6b15453f2db html=11592762c375c15c4d41ada130c25f32be34d2156907a56ef78478254676ee18
TABGOLDEN cert-eq pm=true json=231aee63d069207a501b8a3253558415a744be16bbac4cb2b5d7b5b2cbcc2264 html=961a906e6d91b80244fabae0db8993661ef08ad7d77c2db35dbd2160fe3074c7
TABGOLDEN cert-neq pm=false json=66b1797c4477a81b6d033801a8ead0b8f8a0b866902bed3e122eaeb9d71da7ad html=dec9c3cfebd44c6d75f163ddabb102d40ca5b76d3685642242605905fd462237
TABGOLDEN cert-neq pm=true json=c3601c984feadef03ead2c800ee82317f61d1a409b438be6f9b797b46d06b8e7 html=eea9931bc2528dd8f183727c3cec10fd3f760382487e8d478a65d34c0632e83c
TABGOLDEN insufficient pm=false json=71e31d6e6685dd37b5118b6f7785f673a2ed8e76a69559816390a088c793d5c7 html=bd610bb5cab2d9f78251755fdffde0701613c15898aa4f972287bc3f5e18f423
TABGOLDEN insufficient pm=true json=b29650dac3b18277ff83586539450922a393049c075965cd8d25550317fbcc1d html=58b60f5bda53f5a89b1798027afae429d00fdba17fc7a5719066c3f16d48e817
TABGOLDEN undefined pm=false json=3f97626effe64c1cace4431aacb39d2b6e64f0f1f757e01b7b007c290ef566c9 html=3f4a0cb2e7656c07cae1243f36c7351dd45b45596dc6e9b7daceed0c74e7c1a9
TABGOLDEN undefined pm=true json=198c77d6166b7e0923d9184cb10b5300a895111ba948fce176a771a1b91b2319 html=c130fc2233aa769b42cd869d86619606a5c771f92f5fe628c7557a275b09075b
TABGOLDEN none pm=false json=f1877b8b4c8b85479f357a10ad090da1a83aaea7d71be61bcb6d7937b254706f html=914b78265491b6ccdd9f43a14f529e0e4b1359f9a260ee628c9d5e9f3291da14
TABGOLDEN none pm=true json=a1c7eebcdaf1533f741b7d08502f4901aeb6f2136c8842907c2068527974c26f html=0061f055fd33b5fa0f7e7ec86bfb2ad9a86a07c48c37d96742cefb7774bce37b
";

/// The master capture's line for one overhead spec (same format).
fn ov_line(n: &str, b: &[u8]) -> String {
    let paths = test_paths();
    let run = RunId::parse(RUN).unwrap();
    let hooks = HookPaths { vicehook_dll: PathBuf::from(r"C:\h\ViceHook.dll"), director_asi: PathBuf::from(r"C:\h\lbench-director.asi") };
    let c = spec::check(b, &table::production()).unwrap();
    let ids: Vec<String> = c.arms.iter().map(|a| crate::hex(&plan::identity(a, c.spec.frame_cap))).collect();
    let mut env_s = String::new();
    for a in &c.arms {
        for (k, v) in plan::planned_env_for(&paths, a, c.spec.frame_cap) {
            env_s.push_str(&format!("{k}={v}\n"));
        }
        env_s.push('|');
    }
    let mut args_s = String::new();
    for s in plan::schedule(&c) {
        args_s.push_str(&plan::overhead_tool_args(&c, &run, &s, 0, &hooks).join(" "));
        args_s.push('\n');
    }
    format!("OVGOLDEN {n} sha={} ids={} env={} args={} slots={}", crate::hex(&c.sha256), ids.join(","), crate::hex(&crate::sha256(env_s.as_bytes())), crate::hex(&crate::sha256(args_s.as_bytes())), plan::schedule(&c).len())
}

/// The V1-2a overhead specs the master lines were captured from.
fn v1_2a_overhead_specs() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (grade, bound, r) in [("smoke", "gpu", 4u32), ("smoke", "cpu", 4), ("certificate", "gpu", 8), ("certificate", "cpu", 8)] {
        out.push((format!("{grade}-{bound}-{r}"), overhead_spec(grade, bound, r)));
    }
    for cap in [120u32, 240] {
        let mut v = overhead_spec_value("smoke", "gpu", 4);
        v["frame_cap"] = json!(cap);
        out.push((format!("smoke-gpu-4-cap{cap}"), serde_json::to_vec(&v).unwrap()));
    }
    out
}

/// The B5 measured sets the table goldens were captured from.
fn tab_sets() -> Vec<(&'static str, Overhead, Vec<Measured>)> {
    vec![
        ("smoke-eq", smoke(Bound::Gpu), pair(&A4, &B4, 60)),
        ("smoke-neq", smoke(Bound::Gpu), pair(&A5, &B4N, 60)),
        ("cert-eq", cert(Bound::Cpu), pair(&A8, &B8, 60)),
        ("cert-neq", cert(Bound::Gpu), pair(&A8, &B8N, 60)),
        ("insufficient", smoke(Bound::Gpu), pair(&A4, &B4[..3], 60)),
        ("undefined", smoke(Bound::Gpu), pair(&[40.0; 4], &[40.0; 4], 60)),
        ("none", smoke(Bound::Gpu), vec![]),
    ]
}

// ===================================================================== C1 spec

#[test]
fn c1_host_idle_pair_accepted() {
    for (grade, bound, r) in [("smoke", "gpu", 4u32), ("smoke", "cpu", 4), ("certificate", "gpu", 8), ("certificate", "cpu", 8)] {
        let c = spec::check(&hi_spec(grade, bound, r), &table::production()).unwrap_or_else(|e| panic!("{grade} {bound}: {e:?}"));
        assert_eq!((c.arms[0].overhead, c.arms[1].overhead), (Some(OverheadArm::Plain), Some(OverheadArm::HostIdle)), "{grade} {bound}");
        assert!(c.spec.overhead.is_some());
    }
    // Without settings edits too.
    let mut v = hi();
    v["baseline"]["edits"] = json!([{ "kind": "overhead_arm", "value": "plain" }]);
    v["variants"][0]["edits"] = json!([{ "kind": "overhead_arm", "value": "host_idle" }]);
    assert_eq!(code_v(&v), "OK");
    // The enum value and the helpers.
    assert_eq!(OverheadArm::HostIdle.as_str(), "host_idle");
    assert!(OverheadArm::HostIdle.loads_hook() && OverheadArm::HookedDormant.loads_hook() && !OverheadArm::Plain.loads_hook());
    let e: spec::Edit = serde_json::from_value(json!({ "kind": "overhead_arm", "value": "host_idle" })).unwrap();
    assert!(matches!(e, spec::Edit::OverheadArm { value: OverheadArm::HostIdle }));
    // Near-miss spellings stay refused by the closed enum.
    for bad in ["HostIdle", "host-idle", "hostidle", "host_idle ", "vicehook_only"] {
        let mut v = hi();
        v["variants"][0]["edits"][0]["value"] = json!(bad);
        assert_eq!(code_v(&v), "SPEC_INVALID", "{bad}");
    }
}

#[test]
fn c1_o2_host_idle_placements_refused() {
    let refuse = |v: &serde_json::Value, what: &str| {
        let e = spec::check(&serde_json::to_vec(v).unwrap(), &table::production()).unwrap_err();
        assert_eq!(e.code, "OVERHEAD_SPEC_INVALID", "{what}: {e:?}");
        e
    };
    // host_idle as the baseline, with a plain and with a hooked_dormant variant.
    let mut v = hi();
    v["baseline"]["edits"][0]["value"] = json!("host_idle");
    v["variants"][0]["edits"][0]["value"] = json!("plain");
    let e = refuse(&v, "host_idle baseline, plain variant");
    assert_eq!(e.detail, "O2: the baseline is overhead_arm plain and the variant overhead_arm hooked_dormant or host_idle");
    let mut v = hi();
    v["baseline"]["edits"][0]["value"] = json!("host_idle");
    v["variants"][0]["edits"][0]["value"] = json!("hooked_dormant");
    refuse(&v, "host_idle baseline, hooked_dormant variant");
    let mut v = hi();
    v["baseline"]["edits"][0]["value"] = json!("host_idle");
    refuse(&v, "host_idle baseline and variant");
    // Two variants (hooked_dormant and host_idle), in both orders.
    for order in [["hooked_dormant", "host_idle"], ["host_idle", "hooked_dormant"]] {
        let mut v = hi();
        let mut w = v["variants"][0].clone();
        v["variants"][0]["edits"][0]["value"] = json!(order[0]);
        w["id"] = json!("c-second");
        w["edits"][0]["value"] = json!(order[1]);
        v["variants"].as_array_mut().unwrap().push(w);
        let e = refuse(&v, "two variants");
        assert_eq!(e.detail, "O2: an overhead spec has exactly one variant");
    }
    // host_idle inside a preset.
    let mut v = hi();
    v["variants"][0]["edits"] = json!([{ "kind": "preset", "name": "p", "edits": [{ "kind": "overhead_arm", "value": "host_idle" }] }, { "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" }]);
    refuse(&v, "host_idle inside a preset");
    let mut v = hi();
    v["variants"][0]["edits"].as_array_mut().unwrap().push(json!({ "kind": "preset", "name": "p", "edits": [{ "kind": "overhead_arm", "value": "host_idle" }] }));
    refuse(&v, "host_idle top level and inside a preset");
    // Two overhead_arm edits in one arm.
    for second in ["host_idle", "hooked_dormant", "plain"] {
        let mut v = hi();
        v["variants"][0]["edits"].as_array_mut().unwrap().push(json!({ "kind": "overhead_arm", "value": second }));
        refuse(&v, &format!("two overhead_arm edits (host_idle, {second})"));
    }
}

#[test]
fn c1_o3_o4_o6_o8_apply_to_host_idle() {
    // O3: an env edit (through a table that admits it), an OptiScaler.ini
    // edit, unequal settings edits.
    let mut v = hi();
    v["baseline"]["edits"] = json!([{ "kind": "overhead_arm", "value": "plain" }, { "kind": "env", "name": "LARP_UPSCALER", "value": "fsr" }]);
    v["variants"][0]["edits"] = json!([{ "kind": "overhead_arm", "value": "host_idle" }, { "kind": "env", "name": "LARP_UPSCALER", "value": "fsr" }]);
    let b = serde_json::to_vec(&v).unwrap();
    assert_eq!(spec::check(&b, &env_table()).unwrap_err().code, "OVERHEAD_SPEC_INVALID", "an env edit");
    let mut v = hi();
    v["variants"][0]["edits"].as_array_mut().unwrap().push(json!({ "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "xess" }));
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "an OptiScaler.ini edit");
    let mut v = hi();
    v["variants"][0]["edits"][1]["value"] = json!("off");
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "unequal settings edits");
    // O4: repeats 3 at smoke (7 at certificate).
    assert_eq!(code(&hi_spec("smoke", "gpu", 3)), "OVERHEAD_SPEC_INVALID");
    assert_eq!(code(&hi_spec("certificate", "gpu", 7)), "OVERHEAD_SPEC_INVALID");
    // O6: window_minutes 1.
    let mut v = hi();
    v["window_minutes"] = json!(1);
    v["timeouts"]["launch_minutes"] = json!(17);
    assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "window 1");
    // O8: world + window + K - 1 refused; exactly + K accepted.
    let k = spec::OVERHEAD_LAUNCH_SLACK_MINUTES;
    for (world, window) in [(1u32, 2u32), (25, 5), (45, 120)] {
        let mut v = hi();
        v["timeouts"]["world_minutes"] = json!(world);
        v["window_minutes"] = json!(window);
        v["timeouts"]["launch_minutes"] = json!(world + window + k - 1);
        assert_eq!(code_v(&v), "OVERHEAD_SPEC_INVALID", "K-1 ({world}, {window})");
        v["timeouts"]["launch_minutes"] = json!(world + window + k);
        assert_eq!(code_v(&v), "OK", "exactly K ({world}, {window})");
    }
}

#[test]
fn c1_existing_specs_unchanged() {
    // The ordinary spec fixtures: V1-2a's goldens (master `4841a95`,
    // unchanged at `86ded02`).
    let want: Vec<&str> = GOLDEN_MASTER.lines().collect();
    let specs = golden_specs();
    assert_eq!(want.len(), specs.len());
    for ((n, b), w) in specs.iter().zip(&want) {
        assert_eq!(golden_line(n, b, |c, r, s| plan::tool_args(c, r, s, 0)), *w, "{n}");
    }
    // The V1-2a overhead specs: master `86ded02`.
    let want: Vec<&str> = OV_GOLDEN_MASTER.lines().collect();
    let specs = v1_2a_overhead_specs();
    assert_eq!(want.len(), specs.len());
    for ((n, b), w) in specs.iter().zip(&want) {
        assert_eq!(ov_line(n, b), *w, "{n}");
    }
}

#[test]
fn c1_identity_host_idle_differs() {
    for cap in [60u32, 120, 240] {
        let mut h = hi();
        h["frame_cap"] = json!(cap);
        let mut d = overhead_spec_value("smoke", "gpu", 4);
        d["frame_cap"] = json!(cap);
        let (h, d) = (checked(&h), checked(&d));
        let (plain, idle, hooked) = (plan::identity(&h.arms[0], cap), plan::identity(&h.arms[1], cap), plan::identity(&d.arms[1], cap));
        assert_ne!(idle, plain, "cap {cap}");
        assert_ne!(idle, hooked, "cap {cap}");
        // The plain arm is the same arm in both specs.
        assert_eq!(plain, plan::identity(&d.arms[0], cap), "cap {cap}");
    }
}

// ===================================================================== C2 plan

#[test]
fn c2_planned_env_host_idle() {
    let p = test_paths();
    for cap in [60u32, 120, 240] {
        let mut v = hi();
        v["frame_cap"] = json!(cap);
        let c = checked(&v);
        let mut d = overhead_spec_value("smoke", "gpu", 4);
        d["frame_cap"] = json!(cap);
        let d = checked(&d);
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
        let idle = plan::planned_env_for(&p, &c.arms[1], cap);
        assert_eq!(idle, base, "host_idle = base + FRAME_RATE={cap}, without NO_MODS");
        assert!(!idle.iter().any(|(n, _)| *n == table::full("NO_MODS")));
        // Plain and hooked_dormant are unchanged (also pinned by the master
        // goldens in c1_existing_specs_unchanged).
        let mut want_plain = base.clone();
        want_plain.push((table::full("NO_MODS"), "1".into()));
        assert_eq!(plan::planned_env_for(&p, &c.arms[0], cap), want_plain);
        assert_eq!(plan::planned_env_for(&p, &d.arms[0], cap), want_plain);
        assert_eq!(plan::planned_env_for(&p, &d.arms[1], cap), base);
    }
    // An ordinary arm keeps NO_MODS.
    let o = spec::check(&spec(&[("v", "xess")], 1, 10), &table::production()).unwrap();
    for a in &o.arms {
        assert_eq!(plan::planned_env_for(&p, a, 60), plan::planned_env(&p, a));
        assert_eq!(plan::planned_env(&p, a).last().unwrap(), &(table::full("NO_MODS"), "1".to_string()));
    }
}

#[test]
fn c2_overhead_tool_args_host_idle() {
    let run = RunId::parse(RUN).unwrap();
    let hooks = HookPaths { vicehook_dll: PathBuf::from(r"C:\la\mbench\vicehook\out\ViceHook.dll"), director_asi: PathBuf::from(r"C:\la\mbench\director\out\lbench-director.asi") };
    let forbidden = ["-Director", "-OverheadHooked", "-Plan", "-PlanNonce", "-PlanSha256", "-OmitEnvNonce", "-ConsoleScript", "-ExtraEnv"];
    for cap in [60u32, 120, 240] {
        let mut v = hi();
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
                want.extend(["-OverheadHostIdle", "-ViceHook", r"C:\la\mbench\vicehook\out\ViceHook.dll"].map(String::from));
            }
            assert_eq!(got, want, "cap {cap} slot {s:?}");
            for f in forbidden {
                assert!(!got.iter().any(|a| a == f), "{f} in {got:?}");
            }
            assert!(!got.iter().any(|a| a.contains("lbench-director")), "{got:?}");
            assert_eq!(&got[..base.len()], &base[..], "tool_args unchanged first");
            if s.arm == 0 {
                assert!(!got.iter().any(|a| a == "-OverheadHostIdle" || a == "-ViceHook"), "plain: {got:?}");
            }
        }
    }
    // The hooked_dormant argv equals its V1-2a golden (the args hash of the
    // master lines in c1_existing_specs_unchanged) and its exact tail.
    let d = checked(&overhead_spec_value("smoke", "gpu", 4));
    for s in plan::schedule(&d).into_iter().filter(|s| s.arm == 1) {
        let got = plan::overhead_tool_args(&d, &run, &s, 0, &hooks);
        assert_eq!(got[got.len() - 5..], ["-OverheadHooked", "-ViceHook", r"C:\la\mbench\vicehook\out\ViceHook.dll", "-Director", r"C:\la\mbench\director\out\lbench-director.asi"].map(String::from));
    }
}

#[test]
fn c2_schedule_host_idle() {
    for (grade, r, n) in [("smoke", 4, 18usize), ("certificate", 8, 34)] {
        let c = checked(&hi_value(grade, "gpu", r));
        let s = plan::schedule(&c);
        assert_eq!(s.len(), n, "{grade}");
        assert_eq!(s.iter().filter(|x| !x.warmup).count(), n / 2);
        for (i, x) in s.iter().enumerate() {
            if !x.warmup {
                assert!(i > 0 && s[i - 1].warmup && s[i - 1].arm == x.arm, "{grade}: measured {i} follows a same-arm warm-up");
            }
        }
        // The same schedule as the hooked_dormant pair.
        assert_eq!(s, plan::schedule(&checked(&overhead_spec_value(grade, "gpu", r))), "{grade}");
    }
}

// ===================================================================== C3 measure

const OK_SUMMARY: &str = include_str!("../fixtures/overhead_b/ok/summary.json");
const OK_PLAY: &str = include_str!("../fixtures/overhead_b/ok/play.log.fixture");
const OK_HOOK: &str = include_str!("../fixtures/overhead_b/ok/ViceHook.log.fixture");
const OK_CONSOLE: &str = include_str!("../fixtures/overhead_b/ok/ViceConsole.log.fixture");
const BANNER: &str = "[2026-12-09 10:00:00] ViceHook console: type help. ` toggles the console\n";

/// What stands at `<dir>\vh`.
#[derive(Clone, Copy, PartialEq)]
enum Vh {
    Dir,
    File,
    Missing,
}

/// One host-idle launch folder's parts.
#[derive(Clone)]
struct HiFx {
    summary: serde_json::Value,
    play: String,
    err: String,
    vh: Vh,
    hook: Option<Vec<u8>>,
    console: Option<Vec<u8>>,
    director: Option<Vec<u8>>,
}

/// The `tests/fixtures/overhead_b/ok` folder (the scope 7 / G-7 shape).
fn hi_fx() -> HiFx {
    HiFx {
        summary: serde_json::from_str(OK_SUMMARY).unwrap(),
        play: OK_PLAY.to_string(),
        err: meter_busy_lines(40.0, &[Some(50); 4]),
        vh: Vh::Dir,
        hook: Some(OK_HOOK.as_bytes().to_vec()),
        console: Some(OK_CONSOLE.as_bytes().to_vec()),
        director: None,
    }
}

fn write_hi(fx: &HiFx) -> (mbench_testkit::TempDir, PathBuf) {
    let t = mbench_testkit::temp();
    let d = t.path().join("2026-12-11").join("x-1-0");
    mbench_testkit::put(&d, "summary.json", serde_json::to_vec(&fx.summary).unwrap());
    mbench_testkit::put(&d, r"logs\play.log", &fx.play);
    mbench_testkit::put(&d, r"logs\play.log.err", &fx.err);
    match fx.vh {
        Vh::Dir => {
            mbench_testkit::mkdir(&d, "vh");
            if let Some(h) = &fx.hook {
                mbench_testkit::put(&d, r"vh\ViceHook.log", h);
            }
            if let Some(c) = &fx.console {
                mbench_testkit::put(&d, r"vh\ViceConsole.log", c);
            }
            if let Some(l) = &fx.director {
                mbench_testkit::put(&d, r"vh\lbench-director.log", l);
            }
        }
        Vh::File => {
            mbench_testkit::put(&d, "vh", "a file");
        }
        Vh::Missing => {}
    }
    (t, d)
}

fn hi_codes(fx: &HiFx, arm: OverheadArm, measured: bool) -> Vec<&'static str> {
    let (_t, d) = write_hi(fx);
    measure::overhead_codes(&d, arm, measured)
}

fn hook_facts(b: &[u8]) -> mbench_vicehook::log::HookFacts {
    mbench_vicehook::log::parse_hook(&mbench_vicehook::log::decode(b).unwrap())
}

#[test]
fn c3_host_idle_ok_folder_no_code() {
    assert_eq!(hi_codes(&hi_fx(), OverheadArm::HostIdle, false), Vec::<&str>::new());
    assert_eq!(hi_codes(&hi_fx(), OverheadArm::HostIdle, true), Vec::<&str>::new());
    // The fixture is the G-7 shape: the facts the rule reads.
    let h = hook_facts(OK_HOOK.as_bytes());
    assert!(h.ready && h.no_asi_plugins && h.build_known == Some(true) && h.faults == 0 && h.stays_off == 0 && h.plugin_lines == 0 && h.unparsed == 0, "{h:?}");
    let c = mbench_vicehook::log::parse_console(&mbench_vicehook::log::decode(OK_CONSOLE.as_bytes()).unwrap());
    assert_eq!((c.lines, c.sessions, c.segments.len(), c.typed_lines, c.unparsed), (1, 1, 0, 0, 0));
    assert_eq!(measure::mod_loaded_names(OK_PLAY), (vec!["ViceHook".to_string()], vec!["ViceHook".to_string()]));
    let s: serde_json::Value = serde_json::from_str(OK_SUMMARY).unwrap();
    assert!(s.get("director").is_none());
}

#[test]
fn c3_host_idle_each_clause() {
    let set = |f: &dyn Fn(&mut HiFx)| {
        let mut fx = hi_fx();
        f(&mut fx);
        hi_codes(&fx, OverheadArm::HostIdle, false)
    };
    let hook_with = |extra: &str| format!("{OK_HOOK}{extra}").into_bytes();
    let hook_without = |line: &str| {
        assert!(OK_HOOK.contains(line), "{line}");
        OK_HOOK.replace(line, "").into_bytes()
    };
    type Change = Box<dyn Fn(&mut HiFx)>;
    let tracing_line = "2026-12-09T10:00:00.500000Z  INFO larp::mods: mod loaded mod_name=ViceHook path=C:\\x\\mods\\ViceHook.dll\n";
    let stderr_line = "Mod ViceHook loaded (C:\\x\\mods\\ViceHook.dll).\n";
    assert!(OK_PLAY.contains(tracing_line) && OK_PLAY.contains(stderr_line));
    let no_image = "[10:00:00.200] game image at 00007FF850530000 (larp-image-0.dll), build 1794606036 (Xbox Series 1.0.2.1)\n";
    let unknown = OK_HOOK.replace("build 1794606036 (Xbox Series 1.0.2.1)", "build 1 (UNKNOWN build, natives stay unbound)");
    assert_eq!(hook_facts(&hook_without(no_image)).build_known, None);
    assert_eq!(hook_facts(unknown.as_bytes()).build_known, Some(false));
    let cases: Vec<(&str, Change)> = vec![
        // (a)
        ("vh missing", Box::new(|fx| fx.vh = Vh::Missing)),
        ("vh a file", Box::new(|fx| fx.vh = Vh::File)),
        // (b)
        ("a valid DORMANT NO_PLAN Director log", Box::new(|fx| fx.director = Some(super::overhead_tests::DIR_OK.as_bytes().to_vec()))),
        ("a refused Director log", Box::new(|fx| fx.director = Some(b"hello\x00world\n".to_vec()))),
        ("an empty Director log", Box::new(|fx| fx.director = Some(Vec::new()))),
        ("a director object", Box::new(|fx| fx.summary["director"] = json!({ "plan_sha256": null, "console_run_seen": false }))),
        ("a director null", Box::new(|fx| fx.summary["director"] = json!(null))),
        ("summary not an object", Box::new(|fx| fx.summary = json!([1]))),
        // (c)
        ("ViceHook.log missing", Box::new(|fx| fx.hook = None)),
        ("ViceHook.log over the cap", Box::new(|fx| fx.hook = Some(OK_HOOK.repeat((mbench_vicehook::log::LOG_CAP as usize) / OK_HOOK.len() + 1).into_bytes()))),
        ("ViceHook.log UTF-16", Box::new(|fx| fx.hook = Some([&[0xFF, 0xFE][..], &OK_HOOK.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()].concat()))),
        ("a plugins unloaded line", Box::new(move |fx| fx.hook = Some(hook_with("[10:00:01.000] plugins unloaded (1), loading them again\n")))),
        ("a faulted line", Box::new(move |fx| fx.hook = Some(hook_with("[10:00:01.000] native 0x0000000000000001: faulted (0xC0000005)\n")))),
        // (d)
        ("no ready", Box::new(move |fx| fx.hook = Some(hook_without("[10:00:00.500] ready: ` opens the console, Insert reloads the plugins\n")))),
        ("a stays-off line", Box::new(move |fx| fx.hook = Some(hook_with("[10:00:00.600] the game build is unknown: ViceHook stays off\n")))),
        ("no no-.asi line", Box::new(move |fx| fx.hook = Some(hook_without("[10:00:00.400] no .asi plugins in C:\\x\\mods (ViceMenu.asi and other plugins go beside ViceHook.dll)\n")))),
        ("one plugin x loaded line", Box::new(move |fx| fx.hook = Some(hook_with("[10:00:00.450] plugin x.asi loaded\n")))),
        ("build_known None", Box::new(move |fx| fx.hook = Some(hook_without(no_image)))),
        ("build_known Some(false)", Box::new(move |fx| fx.hook = Some(unknown.clone().into_bytes()))),
        // (e)
        ("vh_state_after INSTALLED", Box::new(|fx| fx.summary["vicehook"]["vh_state_after"] = json!("INSTALLED"))),
        ("vh_state_after missing", Box::new(|fx| drop(fx.summary["vicehook"].as_object_mut().unwrap().remove("vh_state_after")))),
        ("vh_state_after null", Box::new(|fx| fx.summary["vicehook"]["vh_state_after"] = json!(null))),
        ("vh_uninstall_failed true", Box::new(|fx| fx.summary["vicehook"]["vh_uninstall_failed"] = json!(true))),
        ("vh_uninstall_failed null", Box::new(|fx| fx.summary["vicehook"]["vh_uninstall_failed"] = json!(null))),
        ("vh_uninstall_failed missing", Box::new(|fx| drop(fx.summary["vicehook"].as_object_mut().unwrap().remove("vh_uninstall_failed")))),
        ("vh_uninstall_failed a string", Box::new(|fx| fx.summary["vicehook"]["vh_uninstall_failed"] = json!("false"))),
        ("vicehook key missing", Box::new(|fx| drop(fx.summary.as_object_mut().unwrap().remove("vicehook")))),
        ("vicehook null", Box::new(|fx| fx.summary["vicehook"] = json!(null))),
        ("scripts non-empty", Box::new(|fx| fx.summary["vicehook"]["scripts"] = json!(["a.txt"]))),
        ("scripts missing", Box::new(|fx| drop(fx.summary["vicehook"].as_object_mut().unwrap().remove("scripts")))),
        ("scripts null", Box::new(|fx| fx.summary["vicehook"]["scripts"] = json!(null))),
        ("scripts an object", Box::new(|fx| fx.summary["vicehook"]["scripts"] = json!({}))),
        ("segments non-empty", Box::new(|fx| fx.summary["vicehook"]["segments"] = json!([{ "lines": 1 }]))),
        ("segments missing", Box::new(|fx| drop(fx.summary["vicehook"].as_object_mut().unwrap().remove("segments")))),
        ("segments null", Box::new(|fx| fx.summary["vicehook"]["segments"] = json!(null))),
        ("codes non-empty", Box::new(|fx| fx.summary["vicehook"]["codes"] = json!(["VH_SCRIPT_INDEX_SHIFT"]))),
        ("codes missing", Box::new(|fx| drop(fx.summary["vicehook"].as_object_mut().unwrap().remove("codes")))),
        ("codes null", Box::new(|fx| fx.summary["vicehook"]["codes"] = json!(null))),
        ("codes a string", Box::new(|fx| fx.summary["vicehook"]["codes"] = json!(""))),
        // (f)
        ("an extra tracing mod loaded name", Box::new(|fx| fx.play.push_str("2026-12-09T10:00:00.700000Z  INFO larp::mods: mod loaded mod_name=evil path=C:\\x\\mods\\evil.dll\n"))),
        ("an extra stderr mod loaded name", Box::new(|fx| fx.play.push_str("Mod evil loaded (C:\\x\\mods\\evil.dll).\n"))),
        ("the tracing mod loaded line missing", Box::new(move |fx| fx.play = fx.play.replace(tracing_line, ""))),
        ("the stderr mod loaded line missing", Box::new(move |fx| fx.play = fx.play.replace(stderr_line, ""))),
        ("the Director left to its plugin host", Box::new(|fx| fx.play.push_str("2026-12-09T10:00:00.600000Z  INFO larp::mods: mod left to its plugin host mod_name=lbench-director path=C:\\x\\mods\\lbench-director.asi host=C:\\x\\mods\\ViceHook.dll\nMod lbench-director: left to ViceHook.dll, which loads the .asi files beside it.\nMod lbench-director loaded (C:\\x\\mods\\lbench-director.asi).\n"))),
    ];
    for (what, f) in cases {
        assert_eq!(set(&*f), vec![NA], "{what}");
    }
    // An unparseable summary file.
    let (_t, d) = write_hi(&hi_fx());
    mbench_testkit::put(&d, "summary.json", "{ not json");
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HostIdle, false), vec![NA], "summary not JSON");
    // A junction in place of the vh folder (its target holds the ok logs).
    let mut fx = hi_fx();
    fx.vh = Vh::Missing;
    let (t, d) = write_hi(&fx);
    let target = mbench_testkit::mkdir(t.path(), "elsewhere");
    mbench_testkit::put(&target, "ViceHook.log", OK_HOOK);
    mbench_testkit::put(&target, "ViceConsole.log", OK_CONSOLE);
    mbench_testkit::junction(&d.join("vh"), &target);
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HostIdle, false), vec![NA], "vh is a junction");
    // A folder in place of ViceHook.log.
    let mut fx = hi_fx();
    fx.hook = None;
    let (_t, d) = write_hi(&fx);
    mbench_testkit::mkdir(&d.join("vh"), "ViceHook.log");
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HostIdle, false), vec![NA], "ViceHook.log a folder");
}

#[test]
fn c3_host_idle_console_clause() {
    let with_console = |c: Option<Vec<u8>>| {
        let mut fx = hi_fx();
        fx.console = c;
        hi_codes(&fx, OverheadArm::HostIdle, false)
    };
    let lines = |extra: &str| Some(format!("{BANNER}{extra}").into_bytes());
    let parse = |b: &[u8]| mbench_vicehook::log::parse_console(&mbench_vicehook::log::decode(b).unwrap());
    // Each synthesized log hits the count it targets.
    let typed = "[2026-12-09 10:00:01] > GET_GAME_TIMER\n";
    let segment = "[2026-12-09 10:00:01] ViceConsole.run changed: 1 lines\n[2026-12-09 10:00:01] > GET_GAME_TIMER\n";
    let result = "[2026-12-09 10:00:01] $0 = 12345\n";
    let error = "[2026-12-09 10:00:01] no native or command FOO\n";
    let unparsed = "not a console line\n";
    assert_eq!(parse(lines(typed).unwrap().as_slice()).typed_lines, 1);
    assert_eq!(parse(lines(segment).unwrap().as_slice()).segments.len(), 1);
    assert_eq!(parse(lines(result).unwrap().as_slice()).results_outside_segments, 1);
    assert_eq!(parse(lines(error).unwrap().as_slice()).errors_outside_segments, 1);
    assert_eq!(parse(lines(unparsed).unwrap().as_slice()).unparsed, 1);
    for (what, extra) in [("a typed line", typed), ("a segment", segment), ("a result outside a segment", result), ("an error outside a segment", error), ("an unparsed line", unparsed)] {
        assert_eq!(with_console(lines(extra)), vec![NA], "{what}");
    }
    // A segment with no echo, and a segment after a second banner.
    assert_eq!(with_console(lines("[2026-12-09 10:00:01] ViceConsole.run changed: 0 lines\n")), vec![NA], "an empty segment");
    assert_eq!(with_console(lines(&format!("{BANNER}{segment}"))), vec![NA], "a segment in the second session");
    // Refused reads fail closed.
    let big = BANNER.repeat((mbench_vicehook::log::LOG_CAP as usize) / BANNER.len() + 1);
    assert!(big.len() as u64 > mbench_vicehook::log::LOG_CAP);
    assert_eq!(with_console(Some(big.into_bytes())), vec![NA], "over the size cap");
    let utf16: Vec<u8> = [&[0xFF, 0xFE][..], &BANNER.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()].concat();
    assert_eq!(mbench_vicehook::log::decode(&utf16).unwrap_err(), mbench_vicehook::log::FileStatus::Encoding);
    assert_eq!(with_console(Some(utf16)), vec![NA], "UTF-16 (BOM)");
    assert_eq!(with_console(Some(b"[2026-12-09 10:00:00] ViceHook\x00\n".to_vec())), vec![NA], "a NUL byte");
    assert_eq!(with_console(Some(vec![0xC3, 0x28, b'\n'])), vec![NA], "invalid UTF-8");
    let long = format!("{BANNER}[2026-12-09 10:00:01] {}\n", "x".repeat(mbench_vicehook::log::LINE_CAP + 1));
    assert_eq!(with_console(Some(long.into_bytes())), vec![NA], "a line over the line cap");
    let mut fx = hi_fx();
    fx.console = None;
    let (_t, d) = write_hi(&fx);
    mbench_testkit::mkdir(&d.join("vh"), "ViceConsole.log");
    assert_eq!(measure::overhead_codes(&d, OverheadArm::HostIdle, false), vec![NA], "a folder (Unreadable)");
    // No code: banner only (the G-7 shape), two banners, known no-number
    // lines, a CRLF banner, missing.
    assert_eq!(with_console(Some(BANNER.as_bytes().to_vec())), Vec::<&str>::new(), "banner only");
    assert_eq!(with_console(lines(BANNER)), Vec::<&str>::new(), "two banners");
    assert_eq!(with_console(lines("[2026-12-09 10:00:01] done\n[2026-12-09 10:00:01] noted in ViceConsole.log\n")), Vec::<&str>::new(), "known no-number lines");
    assert_eq!(with_console(Some(BANNER.replace('\n', "\r\n").into_bytes())), Vec::<&str>::new(), "CRLF");
    assert_eq!(with_console(None), Vec::<&str>::new(), "missing");
    assert_eq!(with_console(Some(Vec::new())), Vec::<&str>::new(), "empty");
}

#[test]
fn c3_cross_arm_folders_refused() {
    // V1-2a's ok hooked folder read as host_idle.
    assert_eq!(codes_of(&hooked_fx(), OverheadArm::HookedDormant, false), Vec::<&str>::new());
    assert_eq!(codes_of(&hooked_fx(), OverheadArm::HostIdle, false), vec![NA]);
    // The ok host-idle folder read as hooked_dormant and as plain.
    assert_eq!(hi_codes(&hi_fx(), OverheadArm::HookedDormant, false), vec![NA]);
    assert_eq!(hi_codes(&hi_fx(), OverheadArm::Plain, false), vec![NA]);
    // A plain-looking folder read as host_idle.
    let plain = HiFx { summary: json!({ "name": "x", "world_reached_s": 42, "env": [] }), play: "start\n".into(), vh: Vh::Missing, hook: None, console: None, ..hi_fx() };
    assert_eq!(hi_codes(&plain, OverheadArm::Plain, false), Vec::<&str>::new());
    assert_eq!(hi_codes(&plain, OverheadArm::HostIdle, false), vec![NA]);
}

#[test]
fn c3_host_idle_cold_manifest_measured_only() {
    let mut fx = hi_fx();
    fx.err = format!("2026-12-09T10:00:00.400000Z  INFO larp_gpu::pipeline::manifest: pipeline warm manifest: not read (no file)\n{}", fx.err);
    assert_eq!(hi_codes(&fx, OverheadArm::HostIdle, true), vec!["COLD_MANIFEST"], "measured");
    assert_eq!(hi_codes(&fx, OverheadArm::HostIdle, false), Vec::<&str>::new(), "warm-up");
    // Not applied and cold: both codes.
    fx.hook = None;
    assert_eq!(hi_codes(&fx, OverheadArm::HostIdle, true), vec![NA, "COLD_MANIFEST"]);
}

#[test]
fn c3_host_idle_env_mismatch() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    for cap in [60u32, 120] {
        let mut v = hi();
        v["frame_cap"] = json!(cap);
        let c = checked(&v);
        let envs = |arm: usize| -> Vec<String> { plan::planned_env_for(&p, &c.arms[arm], cap).into_iter().map(|(n, v)| format!("{n}={v}")).collect() };
        let opts = "2026-12-09T10:00:01.000000Z  INFO larp_hle::settings: settings       C:\\x\\settings.ini: 2 of 114 options set: upscaler=fsr, upscaler_mode=balanced\n";
        let mk = |arm: usize, e: Vec<String>| {
            let fx = HiFx { summary: json!({ "env": e, "world_reached_s": 40 }), play: opts.into(), err: meter_busy_lines(40.0, &[Some(40); 4]), ..hi_fx() };
            let (t, d) = write_hi(&fx);
            let f = measure::evaluate(&p, &c, &table::production(), &c.arms[arm], &d, Some(0));
            drop(t);
            f
        };
        let f = mk(1, envs(1));
        assert!(f.ok(), "{:?}", f.codes);
        // A host-idle launch recording NO_MODS=1 (the plain env).
        assert_eq!(mk(1, envs(0)).codes, vec!["ENV_MISMATCH"], "cap {cap}");
        let mut with_no_mods = envs(1);
        with_no_mods.push(format!("{}=1", table::full("NO_MODS")));
        assert_eq!(mk(1, with_no_mods).codes, vec!["ENV_MISMATCH"], "cap {cap}");
    }
}

/// Verifier replay (read-only, run by name with `--ignored`): the host-idle
/// rule on the S6 ViceHook-only launch folder, printed as the code list
/// only (R1-15: no log or summary value).
#[test]
#[ignore]
fn c3_verifier_replay_s6_l2_vh() {
    let d = mbench_detect::config::load_or_default().runs_root.join("2026-12-11").join("s6-l2-vh");
    println!("host_idle codes (warm-up): {:?}", measure::overhead_codes(&d, OverheadArm::HostIdle, false));
    println!("host_idle codes (measured): {:?}", measure::overhead_codes(&d, OverheadArm::HostIdle, true));
}

// ===================================================================== C4 verdict

const HI_PHRASE: &str = "ViceHook host idle vs plain (mods loader off)";
const HD_PHRASE: &str = "hooked dormant vs plain (mods loader off)";

#[test]
fn c4_host_idle_published_line_goldens() {
    let vac = {
        let mut m = pair(&A4, &B4, 60);
        m[3].facts = mf(55.0, 60, Some(50.0), FgMode::Off);
        m
    };
    let inv = {
        let mut m = pair(&A4, &B4, 60);
        m[4].facts.gpu_busy_pct = Some(95.0);
        m
    };
    type Case = (&'static str, Overhead, Vec<Measured>, &'static str, Vec<&'static str>, &'static str);
    let cases: Vec<Case> = vec![
        ("eq", smoke(Bound::Gpu), pair(&A4, &B4, 60), "EQUIVALENT", vec![], "mbench overhead (smoke, gpu-bound, frame cap 60): ViceHook host idle vs plain (mods loader off) +0.06% [-0.92, +1.06] (90% CI, 4+4 launches): equivalent within ±2%"),
        ("neq", smoke(Bound::Gpu), pair(&A5, &B4N, 60), "NOT_EQUIVALENT", vec![], "mbench overhead (smoke, gpu-bound, frame cap 60): ViceHook host idle vs plain (mods loader off) -4.81% [-5.94, -3.67] (90% CI, 4+5 launches): not shown equivalent within ±2%"),
        ("vacuous", smoke(Bound::Gpu), vac, "GATE_VACUOUS", vec!["CAPPED"], "mbench overhead (smoke, gpu-bound, frame cap 60): ViceHook host idle vs plain (mods loader off) +8.42% [-9.91, +30.49] (90% CI, 4+4 launches): vacuous (capped)"),
        ("invalid", smoke(Bound::Cpu), inv, "GATE_INVALID", vec!["GPU_BOUND"], "mbench overhead (smoke, cpu-bound, frame cap 60): ViceHook host idle vs plain (mods loader off) +0.06% [-0.92, +1.06] (90% CI, 4+4 launches): invalid (GPU_BOUND)"),
        ("insufficient", smoke(Bound::Gpu), pair(&A4, &B4[..3], 60), "INSUFFICIENT", vec!["TOO_FEW_LAUNCHES"], "mbench overhead (smoke, gpu-bound, frame cap 60): ViceHook host idle vs plain (mods loader off) +0.13% [-0.91, +1.18] (90% CI, 3+4 launches): insufficient launches"),
    ];
    for (what, ov, m, result, reasons, line) in cases {
        let v = report::overhead_verdict_for(ov, OverheadArm::HostIdle, 60, &m);
        assert_eq!(v.result, result, "{what}: {v:?}");
        assert_eq!(v.reasons, reasons, "{what}");
        assert_eq!(v.published_line, line, "{what}");
        assert_eq!(v.variant, "host_idle");
        // The same verdict as the hooked_dormant pair on the same data; only
        // the phrase and the variant differ.
        let h = report::overhead_verdict(ov, 60, &m);
        assert_eq!(v.published_line, h.published_line.replacen(HD_PHRASE, HI_PHRASE, 1), "{what}");
        assert_eq!(report::OverheadVerdict { variant: "hooked_dormant", published_line: h.published_line.clone(), ..v.clone() }, h, "{what}");
    }
}

#[test]
fn c4_hooked_dormant_verdict_unchanged() {
    let mut sets: Vec<(Overhead, u32, Vec<Measured>)> = tab_sets().into_iter().map(|(_, ov, m)| (ov, 60, m)).collect();
    // The B5 vacuous / invalid fixtures too.
    let mut m = pair(&A4, &B4, 60);
    m[3].facts = mf(55.0, 60, Some(50.0), FgMode::Off);
    sets.push((smoke(Bound::Gpu), 60, m));
    let mut m = pair(&A4, &B4, 120);
    m[2].facts = mf(70.0, 120, Some(50.0), FgMode::Off);
    sets.push((smoke(Bound::Gpu), 120, m));
    let mut m = pair(&A4, &B4, 60);
    m[1].facts.effective_cap = Some(120);
    sets.push((smoke(Bound::Gpu), 60, m));
    let mut m = pair(&A4, &B4, 60);
    m[4].facts.gpu_busy_pct = Some(95.0);
    sets.push((smoke(Bound::Cpu), 60, m));
    let mut m = pair(&A4, &B4, 60);
    m[2].facts.gpu_busy_pct = None;
    sets.push((smoke(Bound::Cpu), 60, m));
    let mut m = pair(&A4, &B4, 60);
    m[1].facts.fg = FgMode::On;
    sets.push((smoke(Bound::Gpu), 60, m));
    for (i, (ov, cap, m)) in sets.iter().enumerate() {
        assert_eq!(report::overhead_verdict_for(*ov, OverheadArm::HookedDormant, *cap, m), report::overhead_verdict(*ov, *cap, m), "set {i}");
    }
    // Table and page bytes equal master's for build_overhead and for
    // build_overhead_for(.., HookedDormant, ..).
    let ids = vec!["a-plain".to_string(), "b-hooked".to_string()];
    let want: Vec<&str> = TAB_GOLDEN_MASTER.lines().collect();
    let mut got = Vec::new();
    for (n, ov, m) in tab_sets() {
        for pm in [false, true] {
            let t = report::build_overhead(&ids, 60, pm, ov, &m);
            assert_eq!(report::build_overhead_for(&ids, 60, pm, ov, OverheadArm::HookedDormant, &m), t, "{n} pm={pm}");
            let j = serde_json::to_string_pretty(&t).unwrap() + "\n";
            let h = report::html(&t, "SWEEP COMPLETE launches=18 failed=0 codes=none\n");
            let jv: serde_json::Value = serde_json::from_str(&j).unwrap();
            assert!(jv["overhead"].get("variant").is_none(), "{n}");
            got.push(format!("TABGOLDEN {n} pm={pm} json={} html={}", crate::hex(&crate::sha256(j.as_bytes())), crate::hex(&crate::sha256(h.as_bytes()))));
        }
    }
    assert_eq!(got, want);
}

#[test]
fn c4_variant_plain_fails_closed() {
    for (ov, m) in [(smoke(Bound::Gpu), pair(&A4, &B4, 60)), (cert(Bound::Cpu), pair(&A8, &B8, 60)), (smoke(Bound::Gpu), vec![])] {
        // The same data is equivalent for a real variant (or insufficient).
        let v = report::overhead_verdict_for(ov, OverheadArm::Plain, 60, &m);
        assert_eq!((v.result, v.reasons.clone()), ("GATE_INVALID", vec![report::ARM_INVALID]), "{v:?}");
        assert_eq!(v.variant, "plain");
        assert!(v.published_line.contains("): plain vs plain "), "{}", v.published_line);
        assert!(v.published_line.ends_with("invalid (ARM_INVALID)"), "{}", v.published_line);
    }
    assert_eq!(report::overhead_verdict_for(smoke(Bound::Gpu), OverheadArm::HostIdle, 60, &pair(&A4, &B4, 60)).result, "EQUIVALENT");
    assert_eq!(report::ARM_INVALID, "ARM_INVALID");
    // Ahead of every other rule: capped data is still ARM_INVALID.
    let mut m = pair(&A4, &B4, 60);
    m[3].facts = mf(55.0, 60, Some(50.0), FgMode::Off);
    let v = report::overhead_verdict_for(smoke(Bound::Gpu), OverheadArm::Plain, 60, &m);
    assert_eq!((v.result, v.reasons), ("GATE_INVALID", vec!["ARM_INVALID"]));
    // Through the table, and serialized.
    let ids = vec!["a-plain".to_string(), "b-plain".to_string()];
    let t = report::build_overhead_for(&ids, 60, false, smoke(Bound::Gpu), OverheadArm::Plain, &pair(&A4, &B4, 60));
    let j: serde_json::Value = serde_json::to_value(&t).unwrap();
    assert_eq!((j["overhead"]["result"].as_str(), j["overhead"]["variant"].as_str()), (Some("GATE_INVALID"), Some("plain")));
}

#[test]
fn c4_table_variant_field() {
    let m = pair(&A4, &B4, 60);
    let ids = vec!["a-plain".to_string(), "b-host-idle".to_string()];
    let t = report::build_overhead_for(&ids, 60, false, smoke(Bound::Gpu), OverheadArm::HostIdle, &m);
    assert_eq!(t.schema, "mbench-sweep-table/4");
    let j: serde_json::Value = serde_json::from_str(&serde_json::to_string_pretty(&t).unwrap()).unwrap();
    assert_eq!(j["overhead"]["variant"], "host_idle");
    assert_eq!(j["overhead"]["result"], "EQUIVALENT");
    assert_eq!(j["overhead"].as_object().unwrap().len(), 15, "V1-2a's 14 keys plus variant");
    assert!(j["overhead"]["published_line"].as_str().unwrap().contains(HI_PHRASE));
    // The /3 part is the same as for hooked_dormant.
    let h = report::build_overhead(&ids, 60, false, smoke(Bound::Gpu), &m);
    let mut a = t.clone();
    a.overhead = None;
    let mut b = h.clone();
    b.overhead = None;
    assert_eq!(a, b);
    // A hooked_dormant table: no variant key, bytes equal build_overhead's.
    let hd = report::build_overhead_for(&ids, 60, false, smoke(Bound::Gpu), OverheadArm::HookedDormant, &m);
    let hd_json = serde_json::to_string_pretty(&hd).unwrap();
    assert_eq!(hd_json, serde_json::to_string_pretty(&h).unwrap());
    assert_eq!(serde_json::from_str::<serde_json::Value>(&hd_json).unwrap()["overhead"].as_object().unwrap().len(), 14);
    // The page shows the published line.
    let page = report::html(&t, "SWEEP COMPLETE\n");
    assert!(page.contains(HI_PHRASE) && page.contains("<h2>overhead gate</h2>"), "{page}");
    // A non-overhead table stays /3.
    let plain = report::build_pm(&ids, 60, false, &m);
    assert_eq!(plain.schema, "mbench-sweep-table/3");
    assert!(!serde_json::to_string_pretty(&plain).unwrap().contains("overhead"));
}

// ===================================================================== C5 run

/// A host-idle sweep context: the fake tool in mode `ok` plus exactly
/// `extra`, fake hooks under `hooks_dir`, the given seam.
fn hi_ctx<'a>(env: &Env, extra: &[&str], hooks_dir: &Path, seam: crate::armgate::ArmGateSeam<'a>) -> Ctx<'a> {
    let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
    let mut c = env.ctx(env.paths("ok", &extra), &NotElevated, fixture_pins(), None);
    c.gate = Some(seam);
    c.hooks = fake_hooks(hooks_dir);
    c
}

#[test]
fn c5_host_idle_smoke_pair_equivalent_and_argv() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let n = Rc::new(Cell::new(0));
    let ctx = hi_ctx(&env, &["--hooked-fps-pct", "0", "--jitter-pct", "0.3"], side.path(), pass_all(n.clone()));
    let before = mbench_testkit::snapshot(env.root.path());
    let s = hi_spec("smoke", "gpu", 4);
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.launches, o.failed), ("COMPLETE", 18, 0), "{o:?}");
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "restored byte-identical");
    let t = table_of(&o);
    assert_eq!(t["schema"], "mbench-sweep-table/4");
    assert_eq!(t["overhead"]["result"], "EQUIVALENT", "{t}");
    assert_eq!(t["overhead"]["variant"], "host_idle");
    assert_eq!((t["overhead"]["n_plain"].as_u64(), t["overhead"]["n_hooked"].as_u64()), (Some(5), Some(4)));
    assert!(t["overhead"]["published_line"].as_str().unwrap().starts_with(&format!("mbench overhead (smoke, gpu-bound, frame cap 60): {HI_PHRASE} ")), "{t}");
    assert_eq!(n.get(), 2 + 3 * 18);
    let c = spec::check(&s, &table::production()).unwrap();
    let slots = plan::schedule(&c);
    let a = argvs(&env);
    assert_eq!(a.len(), 18);
    for (name, x) in a {
        let idx: usize = name.split('-').nth(1).unwrap().parse().unwrap();
        let lines: Vec<&str> = x.lines().collect();
        let idle = slots[idx].arm == 1;
        let sid = lines.iter().position(|l| *l == "-SweepId").unwrap();
        assert_eq!(lines[sid + 1], o.run.hex());
        for f in ["-OverheadHostIdle", "-ViceHook"] {
            assert_eq!(lines.contains(&f), idle, "{name}: {f}");
        }
        for f in ["-Director", "-OverheadHooked", "-Plan", "-PlanNonce", "-PlanSha256", "-OmitEnvNonce", "-ConsoleScript", "-ExtraEnv", "-FrameCap"] {
            assert!(!lines.contains(&f), "{name}: {f}");
        }
        assert!(!x.contains("lbench-director"), "{name}");
        if idle {
            assert!(sid < lines.len() - 3);
            assert_eq!(lines[lines.len() - 3..], ["-OverheadHostIdle", "-ViceHook", ctx.hooks.vicehook_dll.to_str().unwrap()]);
        }
    }
    // `sweep report` rebuilds the same verdict from the folders.
    let (d, _) = runner::report(&ctx, &s, &o.run).unwrap();
    let t2: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("table.json")).unwrap()).unwrap();
    assert_eq!(t2["overhead"], t["overhead"]);
    // The page carries the host-idle line.
    let page = std::fs::read_to_string(o.report_dir.as_ref().unwrap().join("report.html")).unwrap();
    assert!(page.contains(HI_PHRASE));
}

#[test]
fn c5_host_idle_minus_5_not_equivalent() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = hi_ctx(&env, &["--hooked-fps-pct", "-5", "--jitter-pct", "0.3"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &hi_spec("smoke", "gpu", 4), true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    let t = table_of(&o);
    assert_eq!((t["overhead"]["result"].as_str(), t["overhead"]["variant"].as_str()), (Some("NOT_EQUIVALENT"), Some("host_idle")), "{t}");
    let r = t["overhead"]["ratio_pct"].as_f64().unwrap();
    assert!((r + 5.0).abs() < 0.5, "{r}");
}

#[test]
fn c5_host_idle_cpu_bound() {
    let _g = shared();
    for (busy, want) in [("97", "GATE_INVALID"), ("50", "EQUIVALENT")] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = hi_ctx(&env, &["--busy", busy, "--jitter-pct", "0.3"], side.path(), pass_all(Rc::new(Cell::new(0))));
        let o = runner::run(&ctx, &hi_spec("smoke", "cpu", 4), true).unwrap();
        assert_eq!(o.state, "COMPLETE", "{o:?}");
        let t = table_of(&o);
        assert_eq!(t["overhead"]["result"], want, "busy {busy}: {t}");
        assert_eq!(t["overhead"]["gpu_busy_max_pct"].as_f64(), Some(busy.parse::<f64>().unwrap()));
        assert!(t["overhead"]["published_line"].as_str().unwrap().contains(HI_PHRASE));
    }
}

#[test]
fn c5_host_idle_cold_manifest_retried() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    // Slot 3 is a measured host-idle launch (slots: 0 A warm, 1 A, 2 B warm, 3 B, ...).
    let s = hi_spec("smoke", "gpu", 4);
    let slots = plan::schedule(&spec::check(&s, &table::production()).unwrap());
    assert!(!slots[3].warmup && slots[3].arm == 1, "{:?}", slots[3]);
    let ctx = hi_ctx(&env, &["--cold-on", "3", "--jitter-pct", "0.3"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.failed), ("COMPLETE", 1), "{o:?}");
    assert!(o.codes.contains(&"COLD_MANIFEST"), "{o:?}");
    let j = journal_of(&env, &o.run);
    let fails: Vec<(usize, Option<String>)> = j.iter().filter_map(|r| if let crate::durable::Record::Finished { idx, ok: false, code, .. } = r { Some((*idx, code.clone())) } else { None }).collect();
    assert_eq!(fails, vec![(3, Some("COLD_MANIFEST".to_string()))]);
    assert!(j.iter().any(|r| matches!(r, crate::durable::Record::Finished { idx: 3, warmup: false, ok: true, attempt: 2, .. })), "the slot is retried");
    assert_eq!(table_of(&o)["overhead"]["n_hooked"], 4);
}

#[test]
fn c5_host_idle_no_hook_logs_not_applied_and_stops() {
    let _g = shared();
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = hi_ctx(&env, &["--no-hook-logs", "--jitter-pct", "0.3"], side.path(), pass_all(Rc::new(Cell::new(0))));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &hi_spec("smoke", "gpu", 4), true).unwrap();
    // V1-1's stop rules: the host-idle arm fails twice in a row and is stopped.
    assert!(o.codes.contains(&"OVERHEAD_ARM_NOT_APPLIED") && o.codes.contains(&"VARIANT_STOPPED"), "{o:?}");
    assert_eq!(o.failed, 2, "{o:?}");
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before);
    let t = table_of(&o);
    assert_eq!((t["overhead"]["result"].as_str(), t["overhead"]["n_hooked"].as_u64(), t["overhead"]["variant"].as_str()), (Some("INSUFFICIENT"), Some(0), Some("host_idle")));
}

#[test]
fn c5_host_idle_gates() {
    let _g = shared();
    let s = hi_spec("smoke", "gpu", 4);
    // The counting seam: `sweep` + `none` at preflight and before each
    // spawn, `none` after it (2 + 3 per launch), in that order.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let n = Rc::new(Cell::new(0));
    let spawns_at: Rc<std::cell::RefCell<Vec<(usize, usize)>>> = Rc::default();
    let (n2, sa) = (n.clone(), spawns_at.clone());
    let runs = env.runs.path().to_path_buf();
    let seam: crate::armgate::ArmGateSeam<'_> = Box::new(move || {
        n2.set(n2.get() + 1);
        sa.borrow_mut().push((n2.get(), argvs_in(&runs)));
        Ok(())
    });
    let ctx = hi_ctx(&env, &[], side.path(), seam);
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    assert_eq!(n.get(), 2 + 3 * 18);
    // Calls 1-2 before any launch; for launch k (1-based) calls 3k and 3k+1
    // see k-1 launches, call 3k+2 sees k.
    for (call, seen) in spawns_at.borrow().iter() {
        let want = if *call <= 2 { 0 } else if (call - 3) % 3 < 2 { (call - 3) / 3 } else { (call - 3) / 3 + 1 };
        assert_eq!(*seen, want, "call {call}");
    }
    // A failing post-exit call (5: after launch 1): the sentence, restore,
    // `Finished { ok: false }` for that launch.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = hi_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), |k| if k == 5 { Err("failed clause a") } else { Ok(()) }));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 1), "{o:?}");
    assert!(o.codes.contains(&"ARM_GATE_REFUSED"), "{o:?}");
    assert_eq!(o.notes[0], format!("ARM_GATE_REFUSED: failed clause a (after the launch); {}", runner::VH_MAY_BE_INSTALLED));
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "restored byte-identical");
    assert!(!env.runs.path().join("sweep-armed.json").exists());
    let j = journal_of(&env, &o.run);
    assert!(matches!(&j[..], [crate::durable::Record::Started { idx: 0, attempt: 0, .. }, crate::durable::Record::Finished { idx: 0, attempt: 0, ok: false, code: Some(c), .. }] if c == "ARM_GATE_REFUSED"), "{j:?}");
    // A post-exit refusal after a host-idle launch (launch 3 = slot 2, call 2 + 3*3).
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = hi_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), |k| if k == 2 + 3 * 3 { Err("failed clause f") } else { Ok(()) }));
    let before = mbench_testkit::snapshot(env.root.path());
    let o = runner::run(&ctx, &s, true).unwrap();
    assert_eq!((o.state, o.launches), ("STOPPED", 3), "{o:?}");
    assert!(o.notes[0].ends_with(runner::VH_MAY_BE_INSTALLED), "{:?}", o.notes);
    assert_eq!(started_finished(&journal_of(&env, &o.run)), (3, 3));
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before);
    // A failing pre-spawn call (`sweep` 3 or 9, `none` 4 or 10): no orphan
    // Started record (9 and 10 are before launch 3, the first host-idle one).
    for k in [3usize, 4, 9, 10] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = hi_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), move |c| if c == k { Err("failed clause b") } else { Ok(()) }));
        let before = mbench_testkit::snapshot(env.root.path());
        let o = runner::run(&ctx, &s, true).unwrap();
        assert_eq!(o.state, "STOPPED", "call {k}");
        assert_eq!(o.notes[0], "ARM_GATE_REFUSED: failed clause b", "call {k}: a pre-spawn refusal keeps its message");
        let (st, fi) = started_finished(&journal_of(&env, &o.run));
        assert_eq!((st, fi), if k <= 4 { (0, 0) } else { (2, 2) }, "call {k}: no orphan Started");
        assert_eq!(ctx.counters.spawns.get(), if k <= 4 { 0 } else { 2 }, "call {k}");
        assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "call {k}");
    }
}

/// The number of `args.txt` files under `runs` (launches the fake tool ran).
fn argvs_in(runs: &Path) -> usize {
    mbench_testkit::walk(runs).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "args.txt")).count()
}

#[test]
fn c5_host_idle_hooks_and_marker() {
    let _g = shared();
    fn paths(side: &Path) -> HookPaths {
        HookPaths { vicehook_dll: side.join("vicehook").join("out").join("ViceHook.dll"), director_asi: side.join("director").join("out").join("lbench-director.asi") }
    }
    fn file(p: &Path) {
        mbench_testkit::put(p.parent().unwrap(), &p.file_name().unwrap().to_string_lossy(), "fake");
    }
    type Make = fn(&Path) -> HookPaths;
    let cases: [(&str, Make); 4] = [
        ("dll missing", |side| {
            let h = paths(side);
            file(&h.director_asi);
            h
        }),
        ("dll is a junction", |side| {
            let h = paths(side);
            let real = mbench_testkit::mkdir(side, "real-dll");
            mbench_testkit::mkdir(h.vicehook_dll.parent().unwrap(), ".");
            mbench_testkit::junction(&h.vicehook_dll, &real);
            file(&h.director_asi);
            h
        }),
        ("dll is a folder", |side| {
            let h = paths(side);
            mbench_testkit::mkdir(&h.vicehook_dll, ".");
            file(&h.director_asi);
            h
        }),
        // N3-B: the Director .asi is still required for a host_idle spec.
        ("asi missing", |side| {
            let h = paths(side);
            file(&h.vicehook_dll);
            h
        }),
    ];
    let s = hi_spec("smoke", "gpu", 4);
    for (what, make) in cases {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), Some(mbench_testkit::sweep::passing_arm_gate));
        ctx.hooks = make(side.path());
        let before = env.snapshot();
        assert_eq!(runner::run(&ctx, &s, true).unwrap_err().code, "OVERHEAD_HOOKS_MISSING", "{what}");
        assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), true).unwrap_err().code, "OVERHEAD_HOOKS_MISSING", "{what}");
        assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: OVERHEAD_HOOKS_MISSING\n"), "{what}");
        assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0), "{what}");
        assert_eq!(env.snapshot(), before, "{what}");
    }
    // `vh-armed.json` present at preflight.
    let env = Env::new();
    let side = mbench_testkit::temp();
    let ctx = hi_ctx(&env, &[], side.path(), pass_all(Rc::new(Cell::new(0))));
    mbench_testkit::put(env.runs.path(), "vh-armed.json", "{}");
    let before = env.snapshot();
    assert_eq!(runner::run(&ctx, &s, true).unwrap_err().code, "VH_MARKER_PRESENT");
    assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), true).unwrap_err().code, "VH_MARKER_PRESENT");
    assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: VH_MARKER_PRESENT\n"));
    assert_eq!((ctx.counters.writes.get(), ctx.counters.spawns.get()), (0, 0));
    assert_eq!(env.snapshot(), before);
}

/// SECV12b-r2-2, the partial-stop case (DLL removed, marker left): the
/// marker appears after launch 1's post-exit arm `none` call has passed and
/// before launch 2's pre-spawn marker check.
#[test]
fn c5_host_idle_marker_between_launches() {
    let _g = shared();
    let s = hi_spec("smoke", "gpu", 4);
    // The reference: the same stop point through a pre-spawn gate refusal
    // (call 6 = launch 2's arm `sweep` gate), one launch, restore.
    let one_launch_writes = {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let ctx = hi_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), |k| if k == 6 { Err("stop") } else { Ok(()) }));
        let o = runner::run(&ctx, &s, true).unwrap();
        assert_eq!((o.state, o.launches), ("STOPPED", 1), "{o:?}");
        assert_eq!(ctx.counters.spawns.get(), 1);
        ctx.counters.writes.get()
    };
    // The seam creates the marker at call 6 (launch 2's arm `sweep` gate)
    // or call 7 (its arm `none` gate): both after call 5 passed, both
    // before the marker check.
    for at in [6usize, 7] {
        let env = Env::new();
        let side = mbench_testkit::temp();
        let runs = env.runs.path().to_path_buf();
        let ctx = hi_ctx(&env, &[], side.path(), counting(Rc::new(Cell::new(0)), move |k| {
            if k == at {
                mbench_testkit::put(&runs, "vh-armed.json", "{}");
            }
            Ok(())
        }));
        let before = mbench_testkit::snapshot(env.root.path());
        let o = runner::run(&ctx, &s, true).unwrap();
        assert_eq!((o.state, o.launches), ("STOPPED", 1), "at {at}: {o:?}");
        assert!(o.codes.contains(&"VH_MARKER_PRESENT"), "at {at}: {o:?}");
        assert_eq!(o.notes[0], "VH_MARKER_PRESENT: the launch tool's ViceHook marker exists; run the V1-4 manual rollback first", "at {at}");
        assert_eq!(ctx.counters.spawns.get(), 1, "at {at}: no second spawn");
        assert_eq!(started_finished(&journal_of(&env, &o.run)), (1, 1), "at {at}: no orphan Started for launch 2");
        assert_eq!(mbench_testkit::snapshot(env.root.path()), before, "at {at}: the fake tree restored byte-identical");
        assert!(!env.runs.path().join("sweep-armed.json").exists(), "at {at}: the sweep marker removed after the restore");
        assert!(env.runs.path().join("vh-armed.json").is_file(), "at {at}: the runner never deletes the ViceHook marker");
        assert_eq!(ctx.counters.writes.get(), one_launch_writes, "at {at}: the one-launch write count");
    }
}

#[test]
fn c5_host_idle_privacy_needle() {
    let _g = shared();
    let needle = "zedidleneedle";
    let env = Env::new();
    let side = mbench_testkit::temp();
    let hooks_dir = mbench_testkit::mkdir(side.path(), needle);
    let mut ctx = hi_ctx(&env, &["--jitter-pct", "0.3"], &hooks_dir, pass_all(Rc::new(Cell::new(0))));
    ctx.needles.add(mbench_core::privacy::NeedleKind::Username, needle);
    assert!(ctx.hooks.vicehook_dll.to_string_lossy().contains(needle));
    let s = hi_spec("smoke", "gpu", 4);
    let plan_out = runner::plan(&ctx, &s).unwrap();
    assert!(plan_out.contains("launch decision: PROCEED"), "{plan_out}");
    assert!(plan_out.contains("overhead arm a-plain (plain): tool args added: none\n"), "{plan_out}");
    assert!(plan_out.contains("overhead arm b-host-idle (host_idle): tool args added: -OverheadHostIdle -ViceHook <vicehook_out>\\ViceHook.dll\n"), "{plan_out}");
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
