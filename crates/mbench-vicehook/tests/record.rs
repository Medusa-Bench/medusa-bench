// SPDX-License-Identifier: GPL-3.0-or-later
//! S-TESTER (PLAN-TRUST contract + revision 2): path B of the arm gate, the
//! one validator and the OptiScaler policy. Fixture trees under a temp root;
//! the record folders are made with the protected DACL through
//! `mbench_detect::out` (as `mbench setup record-copy` does).

use mbench_detect::config::{self, Config};
use mbench_detect::out;
use mbench_detect::scan::HostEnv;
use mbench_runtime::TestCopyPins;
use mbench_testkit as tk;
use mbench_vicehook::manifest;
use mbench_vicehook::pin::{Pin, VH_KNOWN_BUILD};
use mbench_vicehook::record::{self, Leftovers, RecordState, TrustTier};
use mbench_vicehook::state::{self, check_package, Arm, GateResult, VhEnv};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const ID: &str = "0123456789abcdef0123456789abcdef";

struct T {
    t: tk::TempDir,
    pkg: PathBuf,
    env: VhEnv,
    pin: Pin,
}

fn la(f: &T) -> &Path {
    f.env.host.local_appdata.as_deref().unwrap()
}

fn configure(f: &T, bench: &Path) {
    let cfg = Config { bench_root: bench.to_path_buf(), ..config::defaults_for(la(f)) };
    tk::put(la(f), &config::config_path(la(f)).strip_prefix(la(f)).unwrap().to_string_lossy(), config::render(&cfg));
}

/// A tester's copy: the developer's layout, then marked and configured.
fn copy_at(sub: &str, ts: u32) -> T {
    copy_with(sub, ts, true)
}

fn copy_with(sub: &str, ts: u32, opti: bool) -> T {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(&t.path().join(sub), Some(ts));
    let p = &pkg;
    tk::put(p, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(p, "bin\\fakenvapi.dll", "fakenvapi");
    tk::put(p, "bin\\libxess.dll", "xess");
    tk::put(p, "bin\\fsr\\amd_fidelityfx_dx12.dll", "ffx");
    if opti {
        tk::put(p, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n[Hotfix]\r\nCheckForUpdate=false\r\n");
    }
    tk::put(p, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
    tk::put(p, "bin\\OptiScaler.log", "log");
    tk::put(p, config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{ID}","created":1,"files":1}}"#));
    let lad = tk::mkdir(t.path(), "LocalAppData");
    tk::mkdir(&lad, "mbench");
    let temp = tk::mkdir(t.path(), "Temp");
    let env = VhEnv { host: HostEnv { local_appdata: Some(lad), ..HostEnv::default() }, temp: Some(temp) };
    let b = tk::vh::vh_like_dll();
    let pin = Pin { size: b.len() as u64, sha256: Sha256::digest(&b).into(), ..Pin::VICEHOOK };
    let f = T { t, pkg, env, pin };
    configure(&f, &f.pkg.clone());
    f
}

fn copy() -> T {
    copy_at("a", VH_KNOWN_BUILD)
}

/// The developer's compiled capture: the same layout with another dxgi.dll.
fn dev_pins() -> TestCopyPins {
    let d = copy_at("dev", VH_KNOWN_BUILD);
    tk::put(&d.pkg, "bin\\dxgi.dll", "the developer's own dxgi build");
    let title = d.t.path().join("dev").join("Game").join("game_scarlett_master.exe");
    TestCopyPins::parse(&manifest::capture(&d.pkg, Some(&title)).unwrap()).unwrap()
}

fn ctx(f: &T) -> record::CopyContext {
    record::context(&check_package(&f.pkg).unwrap(), Some(la(f))).expect("context")
}

/// What `mbench setup record-copy` writes: the record, and the consent when asked.
fn record_now(f: &T, consent: bool) -> String {
    let c = ctx(f);
    let rec = record::capture(&check_package(&f.pkg).unwrap(), &f.env, &f.pin, &c, Leftovers::default()).expect("validator");
    let bytes = rec.to_bytes();
    let user = out::current_user_sid().unwrap();
    for d in [&c.records_dir, &c.dir] {
        if !d.exists() {
            out::create_protected_dir(d, &user).unwrap();
        }
    }
    out::write_new_file_in(&c.dir, record::RECORD_NAME, &bytes).unwrap();
    let dg = record::digest(&bytes);
    if consent {
        out::write_new_file_in(&c.dir, record::CONSENT_NAME, &record::consent_bytes(ID, &dg)).unwrap();
    }
    dg
}

fn gate(f: &T, arm: Arm, pins: &TestCopyPins) -> state::Report {
    state::state_with_gate(&check_package(&f.pkg).unwrap(), &f.env, &f.pin, None, arm, pins, "digest")
}

fn validate(f: &T) -> Result<record::CopyRecord, record::Refused> {
    record::capture(&check_package(&f.pkg).unwrap(), &f.env, &f.pin, &ctx(f), Leftovers::default())
}

#[test]
fn unknown_dxgi_hash_runs_recorded_with_consent() {
    let f = copy();
    let pins = dev_pins();
    // No record yet: path A refuses, path B says the record is missing.
    let r = gate(&f, Arm::None, &pins);
    assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
    assert_eq!((r.arm_gate.trust_tier, r.arm_gate.copy_record), (Some(TrustTier::None), Some(RecordState::Missing)));
    assert_eq!(r.arm_gate.record_codes, ["COPY_RECORD_MISSING"]);
    let dg = record_now(&f, true);
    let r = gate(&f, Arm::None, &pins);
    assert_eq!(r.arm_gate.result, GateResult::Proceed, "{:?}", r.arm_gate);
    assert_eq!((r.arm_gate.trust_tier, r.arm_gate.copy_record), (Some(TrustTier::Recorded), Some(RecordState::Equal)));
    assert_eq!(r.arm_gate.record_digest12.as_deref(), Some(&dg[..12]));
    let j = serde_json::to_value(&r.arm_gate).unwrap();
    assert_eq!((j["trust_tier"].as_str(), j["copy_record"].as_str()), (Some("recorded"), Some("MATCH")));
    // The digest prefix is shareable; the record diff and paths are not in the shareable JSON.
    assert!(!serde_json::to_string(&r).unwrap().contains(&*f.pkg.to_string_lossy().replace('\\', "\\\\")));
}

#[test]
fn a_copy_equal_to_the_capture_stays_pinned_and_never_reads_the_record() {
    let f = copy();
    let title = f.t.path().join("a").join("Game").join("game_scarlett_master.exe");
    let pins = TestCopyPins::parse(&manifest::capture(&f.pkg, Some(&title)).unwrap()).unwrap();
    // A broken record beside it changes nothing on path A.
    let c = ctx(&f);
    tk::put(&c.dir, record::RECORD_NAME, "not json");
    let r = gate(&f, Arm::None, &pins);
    assert_eq!((r.arm_gate.result, r.arm_gate.trust_tier, r.arm_gate.copy_record), (GateResult::Proceed, Some(TrustTier::Pinned), Some(RecordState::NotApplicable)));
    assert!(r.arm_gate.record_codes.is_empty() && r.arm_gate.record_digest12.is_none());
}

#[test]
fn consent_missing_refuses_with_its_own_code() {
    let f = copy();
    record_now(&f, false);
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::ArmGateRefused, Some(RecordState::NoConsent)));
    assert_eq!(r.arm_gate.record_codes, ["COPY_CONSENT_MISSING"]);
    // A consent for another digest is no consent.
    out::write_new_file_in(&ctx(&f).dir, record::CONSENT_NAME, &record::consent_bytes(ID, &"0".repeat(64))).unwrap();
    assert_eq!(gate(&f, Arm::None, &dev_pins()).arm_gate.copy_record, Some(RecordState::NoConsent));
}

#[test]
fn record_changed_after_an_update_names_the_files() {
    let f = copy();
    record_now(&f, true);
    tk::put(&f.pkg, "bin\\libxess.dll", "xess 2");
    tk::put(&f.pkg, "bin\\new.dll", "new");
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::ArmGateRefused, Some(RecordState::Changed)));
    assert_eq!(r.arm_gate.record_codes, ["COPY_RECORD_CHANGED"]);
    assert!(r.arm_gate.record_diff.contains(&"changed: libxess.dll".to_string()) && r.arm_gate.record_diff.contains(&"extra: new.dll".to_string()), "{:?}", r.arm_gate.record_diff);
    let p = state::private_json(&f.pkg, &r);
    assert!(p["copy_record_diff"].as_array().is_some_and(|a| !a.is_empty()));
    // An ini change is a change too (whole-file).
    let g = copy();
    record_now(&g, true);
    tk::put(&g.pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=1\r\n");
    assert_eq!(gate(&g, Arm::None, &dev_pins()).arm_gate.copy_record, Some(RecordState::Changed));
}

/// Task-5 usability check: a copy recorded before its first launch has no
/// `fakenvapi.log`; the first launch writes one into `bin\`. The compiled path
/// skips that exact name (its mutable list), so the record path must too, and
/// no more: any other new log is still a change.
#[test]
fn a_log_the_first_launch_writes_is_tolerated_like_the_compiled_path_and_no_other() {
    let compiled = mbench_runtime::larp_testcopy_pins().mutable;
    assert!(compiled.iter().any(|n| n == "fakenvapi.log"), "{compiled:?}");
    let f = copy();
    assert!(!f.pkg.join("bin\\fakenvapi.log").exists());
    let rec = validate(&f).unwrap();
    assert!(rec.mutable.iter().any(|n| n == "fakenvapi.log") && rec.mutable.iter().any(|n| n == "OptiScaler.log"), "{:?}", rec.mutable);
    assert!(rec.manifest.iter().all(|m| !m.name.to_ascii_lowercase().ends_with(".log")));
    record_now(&f, true);
    // First launch: fakenvapi.log appears, OptiScaler.log (found at record time) is rewritten.
    tk::put(&f.pkg, "bin\\fakenvapi.log", "first launch");
    tk::put(&f.pkg, "bin\\OptiScaler.log", "rewritten");
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::Proceed, Some(RecordState::Equal)), "{:?}", r.arm_gate);
    // Any other new log is not tolerated (the compiled path would call it MANIFEST_EXTRA too).
    tk::put(&f.pkg, "bin\\other.log", "x");
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::ArmGateRefused, Some(RecordState::Changed)));
    assert!(r.arm_gate.record_diff.contains(&"extra: other.log".to_string()), "{:?}", r.arm_gate.record_diff);
}

#[test]
fn extra_proxy_slot_is_refused_by_the_validator_and_changes_the_record() {
    let f = copy();
    record_now(&f, true);
    tk::put(&f.pkg, "bin\\d3d11.dll", "proxy");
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
    assert!(r.arm_gate.record_codes.contains(&"COPY_RECORD_CHANGED"));
    let e = validate(&f).unwrap_err();
    assert_eq!((e.code, e.names.clone()), ("RECORD_PROXY_SLOT", vec!["d3d11.dll".to_string()]));
}

/// A changed proxy-slot DLL (in the manifest and the proxy list) is named once
/// in the record-again diff.
#[test]
fn a_changed_proxy_is_named_once_in_the_diff() {
    let f = copy();
    let old = validate(&f).unwrap();
    tk::put(&f.pkg, "bin\\dxgi.dll", "an updated dxgi build");
    let new = validate(&f).unwrap();
    assert_eq!(record::diff(&old, &new).lines(), ["changed: dxgi.dll"]);
    // The gate's own diff (clauses b and d both see it) names it once too.
    let g = copy();
    record_now(&g, true);
    tk::put(&g.pkg, "bin\\dxgi.dll", "an updated dxgi build");
    let r = gate(&g, Arm::None, &dev_pins());
    assert_eq!(r.arm_gate.record_diff, ["changed: dxgi.dll"]);
}

#[test]
fn validator_refusals() {
    // .asi under bin\ (any depth).
    let f = copy();
    tk::put(&f.pkg, "bin\\fsr\\x.asi", "asi");
    assert_eq!(validate(&f).unwrap_err().code, "RECORD_ASI_IN_BIN");
    // A non-empty bin\mods (copied from an install) names the folder.
    let f = copy();
    tk::put(&f.pkg, "bin\\mods\\m.dll", "mod");
    let e = validate(&f).unwrap_err();
    assert_eq!(e.code, "RECORD_NOT_CLEAN");
    assert!(e.names.iter().any(|n| n.contains("bin_mods")), "{:?}", e.names);
    // A code-loading key set.
    let f = copy();
    tk::put(&f.pkg, "bin\\OptiScaler.ini", "[Plugins]\r\nLoadAsiPlugins=true\r\n");
    assert_eq!(validate(&f).unwrap_err(), record::Refused { code: "RECORD_OPTI_POLICY", names: vec!["plugins.loadasiplugins".into()] });
    // A run leftover or a running game.
    let f = copy();
    let c = ctx(&f);
    let root = check_package(&f.pkg).unwrap();
    assert_eq!(record::capture(&root, &f.env, &f.pin, &c, Leftovers { armed_marker: true, ..Leftovers::default() }).unwrap_err().code, "RECORD_RUN_LEFTOVER");
    assert_eq!(record::capture(&root, &f.env, &f.pin, &c, Leftovers { saves_snapshot: true, ..Leftovers::default() }).unwrap_err().code, "RECORD_RUN_LEFTOVER");
    assert_eq!(record::capture(&root, &f.env, &f.pin, &c, Leftovers { game_running: true, ..Leftovers::default() }).unwrap_err().code, "RECORD_GAME_RUNNING");
    // A missing OptiScaler.ini is fine.
    let f = copy_with("a", VH_KNOWN_BUILD, false);
    assert!(validate(&f).unwrap().optiscaler_ini.is_none());
}

#[test]
fn another_game_build_is_a_hard_refusal_without_record_or_consent() {
    let f = copy_at("a", VH_KNOWN_BUILD + 1);
    assert_eq!(validate(&f).unwrap_err().code, "GAME_BUILD_DIFFERS");
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.trust_tier), (GateResult::ArmGateRefused, Some(TrustTier::None)));
    assert_eq!(r.arm_gate.record_codes, ["GAME_BUILD_DIFFERS"]);
}

#[test]
fn a_cloned_marker_does_not_inherit_the_record() {
    let f = copy();
    record_now(&f, true);
    // The same files and marker in another folder, configured as the copy.
    let clone = tk::vh::vh_package(&f.t.path().join("b"), Some(VH_KNOWN_BUILD));
    for e in walk(&f.pkg) {
        let rel = e.strip_prefix(&f.pkg).unwrap().to_string_lossy().into_owned();
        tk::put(&clone, &rel, std::fs::read(&e).unwrap());
    }
    tk::put(&clone, "game-dir.txt", std::fs::read(f.pkg.join("game-dir.txt")).unwrap());
    configure(&f, &clone);
    let r = state::state_with_gate(&check_package(&clone).unwrap(), &f.env, &f.pin, None, Arm::None, &dev_pins(), "digest");
    assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::ArmGateRefused, Some(RecordState::Missing)));
    assert_eq!(r.arm_gate.record_codes, ["COPY_RECORD_NOT_THIS_COPY"]);
}

fn walk(d: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            v.extend(walk(&p));
        } else {
            v.push(p);
        }
    }
    v
}

#[test]
fn a_weak_acl_or_a_reparse_point_makes_the_record_untrusted() {
    // Weak ACL: plain folders (inherited ACEs).
    let f = copy();
    let dg = {
        let c = ctx(&f);
        let rec = record::capture(&check_package(&f.pkg).unwrap(), &f.env, &f.pin, &c, Leftovers::default()).unwrap();
        tk::put(&c.dir, record::RECORD_NAME, rec.to_bytes());
        record::digest(&rec.to_bytes())
    };
    tk::put(&ctx(&f).dir, record::CONSENT_NAME, record::consent_bytes(ID, &dg));
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.record_codes.clone()), (GateResult::ArmGateRefused, vec!["COPY_RECORD_WEAK_ACL"]));
    // Reparse: copy-records is a junction to a protected folder holding a good record.
    let g = copy();
    let c = ctx(&g);
    let elsewhere = g.t.path().join("elsewhere");
    let user = out::current_user_sid().unwrap();
    out::create_protected_dir(&elsewhere, &user).unwrap();
    tk::junction(&c.records_dir, &elsewhere);
    let r = gate(&g, Arm::None, &dev_pins());
    assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
    assert!(r.arm_gate.record_codes == ["COPY_RECORD_REPARSE"], "{:?}", r.arm_gate.record_codes);
    // Unknown field in the record.
    let h = copy();
    let dg = record_now(&h, true);
    let _ = dg;
    let p = ctx(&h).dir.join(record::RECORD_NAME);
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    v["extra"] = serde_json::json!(1);
    assert!(serde_json::from_value::<record::CopyRecord>(v).is_err());
}

#[test]
fn sweep_and_empty_pins_never_take_path_b() {
    let f = copy();
    record_now(&f, true);
    let r = gate(&f, Arm::Sweep, &dev_pins());
    assert_eq!((r.arm_gate.result, r.arm_gate.trust_tier), (GateResult::ArmGateRefused, Some(TrustTier::None)));
    assert!(r.arm_gate.record_codes.is_empty());
    let empty = TestCopyPins::parse(r#"{"schema":"lbench-testcopy-pins/1","source":"t","larp_exe":null,"title_exe":null,"optiscaler_ini":null,"fakenvapi_ini":null,"optiscaler_ini_sweep_masked":null,"manifest":[],"mutable":[]}"#).unwrap();
    let r = gate(&f, Arm::None, &empty);
    assert_eq!((r.arm_gate.failed_clause, r.arm_gate.trust_tier), (Some("pins"), Some(TrustTier::None)));
    assert!(r.arm_gate.record_codes.is_empty());
}

/// R1: the test copy's real OptiScaler.ini passes; one changed key in each
/// policed section refuses with a code naming section and key.
#[test]
fn optiscaler_policy_accepts_the_test_copy_ini_and_refuses_one_key_per_section() {
    let ini = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/optiscaler-testcopy.ini")).unwrap();
    assert_eq!(record::optiscaler_policy(&ini), Ok(()));
    let text = String::from_utf8_lossy(&ini).into_owned();
    let cases = [
        ("[Libraries]", "OptiDllPath", "C:\\x\\a.dll", "libraries.optidllpath"),
        ("[Plugins]", "Path", "plugins", "plugins.path"),
        ("[Log]", "LogFileName", "x.log", "log.logfilename"),
        ("[Hotfix]", "CheckForUpdate", "true", "hotfix.checkforupdate"),
        ("[ProcessFilter]", "TargetProcessName", "other.exe", "processfilter.targetprocessname"),
        ("[NvApi]", "OverrideNvapiDll", "C:\\nvapi64.dll", "nvapi.overridenvapidll"),
        ("[Hooks]", "EarlyHooking", "x.dll", "hooks.earlyhooking"),
        ("[Inputs]", "Fsr2Pattern", "a.dll", "inputs.fsr2pattern"),
        ("[Spoofing]", "SpoofedGPUName", "x\\y.dll", "spoofing.spoofedgpuname"),
    ];
    for (sec, key, val, code) in cases {
        let at = text.find(&format!("\n{sec}")).unwrap_or_else(|| panic!("{sec}"));
        let k = at + text[at..].find(&format!("\n{key}")).unwrap_or_else(|| panic!("{key}")) + 1;
        let end = k + text[k..].find('\n').unwrap();
        let changed = format!("{}{key} = {val}\r{}", &text[..k], &text[end..]);
        assert_eq!(record::optiscaler_policy(changed.as_bytes()), Err(code.to_string()), "{sec} {key}");
    }
    // Allowed values per the table.
    assert_eq!(record::optiscaler_policy(b"[Spoofing]\nSpoofedGPUName=AMD Radeon RX 9070 (XT)\nSpoofedVendorId=0x1002\n[Plugins]\nLateAsiPluginsDelay=500\nLoadReshade=false\n"), Ok(()));
}

fn icacls(p: &Path, args: &[&str]) {
    assert!(tk::icacls(p, args), "icacls {args:?}");
}

/// Item 3: the record file and the consent file get the same owner / DACL
/// rule as their folders. What our writer leaves (a new file in the
/// protected folder: the user's own, the folder's two inherited ACEs for
/// SYSTEM and the user) passes; an extra explicit grant to another principal
/// refuses with COPY_RECORD_WEAK_ACL, never trusted.
#[test]
fn record_and_consent_files_need_the_protected_file_acl() {
    let f = copy();
    let dg = record_now(&f, true);
    let c = ctx(&f);
    let user = out::current_user_sid().unwrap();
    let title = f.t.path().join("a").join("Game").join("game_scarlett_master.exe");
    for name in [record::RECORD_NAME, record::CONSENT_NAME] {
        let h = mbench_detect::fsread::open_read_deny_write(&c.dir.join(name)).unwrap();
        let a = out::read_handle_acl(&h).unwrap();
        drop(h);
        // The shape our writer leaves (documented here, checked by the rule).
        assert!(a.owner.as_deref() == Some(user.as_str()) || a.owner.as_deref() == Some("S-1-5-32-544"), "{name}: {a:?}");
        assert!(!a.dacl_protected && !a.null_dacl && a.other_aces == 0, "{name}: {a:?}");
        assert_eq!(a.inherited_aces, 2, "{name}: {a:?}");
        assert_eq!(a.allow_sids, ["S-1-5-18".to_string(), user.clone()], "{name}: {a:?}");
        assert!(record::protected_file_acl_ok(&a, &user));
    }
    assert_eq!(record::read_record(&c, Some(&title)).map(|r| r.1), Ok(dg.clone()));
    assert!(record::consented(&c, &dg));
    assert_eq!(gate(&f, Arm::None, &dev_pins()).arm_gate.result, GateResult::Proceed);
    // An extra explicit write grant for Everyone on the consent file: no consent.
    icacls(&c.dir.join(record::CONSENT_NAME), &["/grant", "*S-1-1-0:(W)"]);
    assert!(!record::consented(&c, &dg));
    assert_eq!(gate(&f, Arm::None, &dev_pins()).arm_gate.result, GateResult::ArmGateRefused);
    // The same grant on the record file (Users this time): the record is refused.
    icacls(&c.dir.join(record::RECORD_NAME), &["/grant", "*S-1-5-32-545:(M)"]);
    assert_eq!(record::read_record(&c, Some(&title)).unwrap_err(), record::ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"));
    let r = gate(&f, Arm::None, &dev_pins());
    assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
    assert!(r.arm_gate.record_codes.contains(&"COPY_RECORD_WEAK_ACL"), "{:?}", r.arm_gate.record_codes);
    // Inheritance cut and only the user left: still the user's own, still passes.
    let f = copy();
    record_now(&f, false);
    let c = ctx(&f);
    icacls(&c.dir.join(record::RECORD_NAME), &["/inheritance:r", "/grant:r", &format!("*{user}:(F)")]);
    assert!(record::read_record(&c, Some(&title_of(&f))).is_ok());
}

fn title_of(f: &T) -> PathBuf {
    f.t.path().join("a").join("Game").join("game_scarlett_master.exe")
}

/// Item 3: the file rule itself (owners that icacls cannot set without a
/// privilege are checked on the read-back shape).
#[test]
fn protected_file_acl_rule() {
    let u = "S-1-5-21-1-2-3-1001";
    let ok = out::DirAcl { owner: Some(u.into()), dacl_protected: false, null_dacl: false, allow_sids: vec!["S-1-5-18".into(), u.into()], inherited_aces: 2, other_aces: 0 };
    assert!(record::protected_file_acl_ok(&ok, u));
    assert!(record::protected_file_acl_ok(&out::DirAcl { owner: Some("S-1-5-32-544".into()), ..ok.clone() }, u));
    for bad in [
        out::DirAcl { owner: Some("S-1-5-21-1-2-3-1002".into()), ..ok.clone() },
        out::DirAcl { owner: Some("S-1-5-18".into()), ..ok.clone() },
        out::DirAcl { owner: None, ..ok.clone() },
        out::DirAcl { null_dacl: true, allow_sids: vec![], ..ok.clone() },
        out::DirAcl { allow_sids: vec![], ..ok.clone() },
        out::DirAcl { allow_sids: vec!["S-1-5-18".into(), u.into(), "S-1-1-0".into()], ..ok.clone() },
        out::DirAcl { allow_sids: vec!["S-1-5-21-1-2-3-1002".into()], ..ok.clone() },
        out::DirAcl { other_aces: 1, ..ok.clone() },
    ] {
        assert!(!record::protected_file_acl_ok(&bad, u), "{bad:?}");
    }
}

/// R1 parser hardening: OptiScaler reads the file with SimpleIni (a section
/// name ends at the first `]`, the rest of that line is ignored; no inline
/// comments). Every shape where our reading and SimpleIni's could differ on a
/// policed key is refused with the policy code, never passed.
#[test]
fn optiscaler_policy_refuses_simpleini_reading_differences() {
    let ini = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/optiscaler-testcopy.ini")).unwrap();
    let text = String::from_utf8_lossy(&ini).into_owned();
    // (a) `[Menu] / [Libraries] x`: SimpleIni files the next key under [Libraries].
    let a = format!("{text}\n[Menu] / [Libraries] x\nNvngxDlssPath=C:\\elsewhere\\x.dll\n");
    assert_eq!(record::optiscaler_policy(a.as_bytes()), Err("INI_AMBIGUOUS".to_string()));
    assert_eq!(record::optiscaler_policy(b"[Menu] / [Libraries] x\nNvngxDlssPath=C:\\elsewhere\\x.dll\n"), Err("INI_AMBIGUOUS".to_string()));
    // (b) `Path=auto#...`: SimpleIni reads the whole value as a path.
    assert_eq!(record::optiscaler_policy(b"[Plugins]\nPath=auto#\\..\\..\\evil\n"), Err("plugins.path".to_string()));
    assert_eq!(record::optiscaler_policy(b"[Plugins]\nPath = auto ;x\n"), Err("plugins.path".to_string()));
    assert_eq!(record::optiscaler_policy(b"[Libraries]\nOptiDllPath=auto;C:\\x.dll\n"), Err("libraries.optidllpath".to_string()));
    assert_eq!(record::optiscaler_policy(b"[Log]\nLogFileName=auto#x.log\n"), Err("log.logfilename".to_string()));
    // A header with text after `]`, a lone `[`, an empty or nested header.
    for h in ["[Plugins] x", "[Plugins];c", "[Plugins]]", "[", "[ ", "[]", "[[Plugins]]", "[Plug]ins]", "[ Plugins]"] {
        let b = format!("{h}\nPath=auto\n");
        assert_eq!(record::optiscaler_policy(b.as_bytes()), Err("INI_AMBIGUOUS".to_string()), "{h:?}");
        let inside = format!("{text}\n{h}\n");
        assert_eq!(record::optiscaler_policy(inside.as_bytes()), Err("INI_AMBIGUOUS".to_string()), "{h:?} in the full file");
    }
    // [Menu] TTFFontPath: absent, empty or auto only.
    assert_eq!(record::optiscaler_policy(b"[Menu]\nTTFFontPath=auto\n"), Ok(()));
    assert_eq!(record::optiscaler_policy(b"[Menu]\nTTFFontPath=\n"), Ok(()));
    assert_eq!(record::optiscaler_policy(b"[Menu]\nScale=1.0\n"), Ok(()));
    assert_eq!(record::optiscaler_policy(b"[Menu]\nTTFFontPath=C:\\fonts\\x.ttf\n"), Err("menu.ttffontpath".to_string()));
    assert_eq!(record::optiscaler_policy(b"[Menu]\nTTFFontPath=auto#C:\\x.ttf\n"), Err("menu.ttffontpath".to_string()));
    // Unchanged: clean values and comment lines (also `;`/`#` comment lines
    // inside policed sections) still pass; the fixture still passes.
    assert_eq!(record::optiscaler_policy(b"[Plugins]\n; Path=C:\\x\n# Path=y\nPath = auto\r\n"), Ok(()));
    assert_eq!(record::optiscaler_policy(&ini), Ok(()));
}

/// The record validator maps every hardened refusal to RECORD_OPTI_POLICY.
#[test]
fn record_validator_refuses_the_two_simpleini_bypasses() {
    for tail in ["\n[Menu] / [Libraries] x\nNvngxDlssPath=C:\\elsewhere\\x.dll\n", "\n[Menu]\nTTFFontPath=C:\\f.ttf\n"] {
        let f = copy();
        let p = f.pkg.join("bin").join("OptiScaler.ini");
        let mut b = std::fs::read(&p).unwrap();
        b.extend_from_slice(tail.as_bytes());
        tk::overwrite(&p, &b);
        assert_eq!(validate(&f).unwrap_err().code, "RECORD_OPTI_POLICY", "{tail:?}");
    }
}

// --- S-GENERIC (G1/G2) begin ---

/// A tester's copy whose engine exe is renamed (`bin\<exe>`), no BUILD.txt.
fn generic_copy(exe: &str) -> T {
    let f = copy();
    tk::vh::make_generic(&f.pkg, exe);
    f
}

#[test]
fn a_detect_only_row_does_not_win_and_the_copy_goes_generic_with_its_row_id() {
    for (exe, row) in [("vespera.exe", "vespera"), ("port-gellhorn.exe", "port-gellhorn")] {
        // vespera: a detect-only row with a launch block; port-gellhorn: a row with no block.
        let f = generic_copy(exe);
        let rec = validate(&f).expect("a stem-larp renamed exe records as generic");
        let l = rec.launch.as_ref().expect("v2 record");
        assert_eq!((rec.schema.as_str(), rec.profile_id.as_str()), (record::RECORD_SCHEMA_V2, mbench_runtime::compat::GENERIC_PROFILE_ID));
        assert_eq!((l.facts.as_str(), l.engine_exe.as_str(), l.detected_as.as_deref()), ("inferred", format!("bin\\{exe}").as_str(), Some(row)));
        // Recorded and consented: the gate PROCEEDs with the launch facts and the compiled block.
        let pins = dev_pins();
        record_now(&f, true);
        let r = gate(&f, Arm::Director, &pins);
        assert_eq!(r.arm_gate.result, GateResult::Proceed, "{:?}", r.arm_gate);
        assert_eq!((r.arm_gate.launch_facts, r.arm_gate.engine_exe.as_deref()), (Some("inferred"), Some(exe)));
        let block = r.arm_gate.generic_block_json.as_deref().expect("block");
        assert_eq!(block, mbench_runtime::compat::generic_block_json(exe, &l.slots_present).unwrap());
    }
}

#[test]
fn no_build_txt_is_never_a_refusal_on_the_generic_path() {
    let f = generic_copy("vespera.exe");
    assert!(!f.pkg.join("BUILD.txt").exists());
    assert!(mbench_detect::scan::is_generic_package(&f.pkg));
    assert!(mbench_detect::config::is_ready_copy(&f.pkg));
    assert!(check_package(&f.pkg).is_ok());
    assert!(validate(&f).is_ok());
}

#[test]
fn a_generic_copy_with_bin_mfg_is_refused_by_the_validator() {
    let f = generic_copy("vespera.exe");
    tk::put(&f.pkg, "bin\\mfg\\dlssg_to_fsr3_amd_is_better.dll", "mfg");
    assert_eq!(validate(&f).unwrap_err().code, "RECORD_MFG_FOLDER");
}

// --- S-GENERIC end ---

/// S-OPTI (R1 note): the OptiScaler keys R1's record-time policy does not police
/// ([Menu] TTFFontPath, [FSR] FsrAgilitySDKUpgrade / Fsr4Update / Fsr4DoNotLoadAmdxc64,
/// [FrameGen] FGInput / FGOutput, [Upscalers]) are covered at the gate: the recorded tier
/// compares OptiScaler.ini whole-file, so a change of any of them refuses COPY_RECORD_CHANGED
/// (the preset edit never touches them: mbench-sweep `optipreset` closed key list).
#[test]
fn r1_gap_keys_are_covered_by_the_whole_file_compare() {
    let ini = "[FrameGen]\r\nEnabled=false\r\nFGInput=upscaler\r\nFGOutput=xefg\r\n[Upscalers]\r\nDx12Upscaler=fsr31\r\n[FSR]\r\nFsrAgilitySDKUpgrade=auto\r\nFsr4Update=auto\r\nFsr4DoNotLoadAmdxc64=auto\r\n[Menu]\r\nTTFFontPath=auto\r\nShowFps=false\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n[Hotfix]\r\nCheckForUpdate=false\r\n";
    let changes = [
        ("TTFFontPath=auto", "TTFFontPath=C:\\fonts\\x.ttf"),
        ("FsrAgilitySDKUpgrade=auto", "FsrAgilitySDKUpgrade=true"),
        ("Fsr4Update=auto", "Fsr4Update=true"),
        ("Fsr4DoNotLoadAmdxc64=auto", "Fsr4DoNotLoadAmdxc64=true"),
        ("FGInput=upscaler", "FGInput=nofg"),
        ("FGOutput=xefg", "FGOutput=fsrfg"),
        ("Dx12Upscaler=fsr31", "Dx12Upscaler=xess"),
    ];
    for (from, to) in changes {
        let f = copy();
        tk::put(&f.pkg, "bin\\OptiScaler.ini", ini);
        record_now(&f, true);
        assert_eq!(gate(&f, Arm::None, &dev_pins()).arm_gate.result, GateResult::Proceed, "{from}: the recorded copy runs");
        tk::put(&f.pkg, "bin\\OptiScaler.ini", ini.replace(from, to));
        let r = gate(&f, Arm::None, &dev_pins());
        assert_eq!((r.arm_gate.result, r.arm_gate.copy_record), (GateResult::ArmGateRefused, Some(RecordState::Changed)), "{from}");
        assert_eq!(r.arm_gate.record_codes, ["COPY_RECORD_CHANGED"], "{from}");
        assert!(r.arm_gate.record_diff.contains(&"changed: OptiScaler.ini".to_string()), "{from}: {:?}", r.arm_gate.record_diff);
    }
}

/// S-OPTI (F4): while a run's preset edit of bin\OptiScaler.ini is pending (its marker or
/// backup in the protected record folder), the gate reports OPTI_PRESET_PENDING (press
/// Recover), never COPY_RECORD_CHANGED for the edited file; once restored, a difference that
/// remains (another file) is still COPY_RECORD_CHANGED, and a clean copy runs again.
#[test]
fn f4_a_pending_preset_edit_reports_pending_not_record_changed() {
    for other_change in [false, true] {
        let f = copy();
        record_now(&f, true);
        assert_eq!(gate(&f, Arm::None, &dev_pins()).arm_gate.result, GateResult::Proceed);
        let ini = std::fs::read(f.pkg.join("bin\\OptiScaler.ini")).unwrap();
        // A pending edit: backup + marker in the protected folder, the edited bytes in bin.
        let c = ctx(&f);
        out::write_new_file_in(&c.dir, record::OPTI_PRESET_BACKUP, &ini).unwrap();
        out::write_new_file_in(&c.dir, record::OPTI_PRESET_MARKER, b"{}").unwrap();
        tk::put(&f.pkg, "bin\\OptiScaler.ini", [&ini[..], b"[FrameGen]\r\nEnabled=false\r\n"].concat());
        if other_change {
            tk::put(&f.pkg, "bin\\libxess.dll", "xess 2");
        }
        let r = gate(&f, Arm::None, &dev_pins());
        assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused, "{other_change}");
        assert_eq!(r.arm_gate.record_codes, ["OPTI_PRESET_PENDING"], "{other_change}");
        assert!(r.arm_gate.record_diff.iter().any(|l| l.contains("Recover")) && !r.arm_gate.record_diff.iter().any(|l| l.starts_with("changed:")), "{:?}", r.arm_gate.record_diff);
        // Recover (simulated here: the user's bytes back, both files gone).
        tk::put(&f.pkg, "bin\\OptiScaler.ini", &ini[..]);
        assert!(out::drop_state_file(&c.dir, record::OPTI_PRESET_BACKUP) && out::drop_state_file(&c.dir, record::OPTI_PRESET_MARKER));
        let r = gate(&f, Arm::None, &dev_pins());
        if other_change {
            assert_eq!(r.arm_gate.record_codes, ["COPY_RECORD_CHANGED"], "the other change is not hidden after the restore");
            assert!(r.arm_gate.record_diff.contains(&"changed: libxess.dll".to_string()) && !r.arm_gate.record_diff.contains(&"changed: OptiScaler.ini".to_string()), "{:?}", r.arm_gate.record_diff);
        } else {
            assert_eq!(r.arm_gate.result, GateResult::Proceed, "after recover the copy runs again");
        }
    }
}
