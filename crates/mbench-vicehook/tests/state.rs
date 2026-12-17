// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-4 (+ R1-2, R1-3, R1-13): `vh state` on fake trees built by the test kit,
//! with an injected environment (`%LOCALAPPDATA%` and `%TEMP%` stand-ins).
//! The pinned DLL is a copy of the built DLL when `MBENCH_VICEHOOK_DLL` is
//! set, else the look-alike fixture with its own injected pin.

use mbench_detect::scan::HostEnv;
use mbench_testkit as tk;
use mbench_vicehook::pin::{Pin, VH_KNOWN_BUILD};
use mbench_vicehook::state::{
    self, check_package, compare_baseline, read_baseline, BaselineStatus, BinBaseline, BinEntry, Build, FolderState, StateRefuse, TempState, Verdict, VhEnv, BASELINE_NAME,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

struct Fake {
    t: tk::TempDir,
    pkg: PathBuf,
    env: VhEnv,
    dll: Vec<u8>,
    pin: Pin,
}

fn dll_and_pin() -> (Vec<u8>, Pin) {
    match std::env::var_os("MBENCH_VICEHOOK_DLL").filter(|v| !v.is_empty()) {
        Some(p) => (std::fs::read(p).expect("read MBENCH_VICEHOOK_DLL"), Pin::VICEHOOK),
        None => {
            let b = tk::vh::vh_like_dll();
            let pin = Pin { size: b.len() as u64, sha256: Sha256::digest(&b).into(), ..Pin::VICEHOOK };
            (b, pin)
        }
    }
}

/// A fake package with a known-build game exe, an empty `%LOCALAPPDATA%`
/// stand-in and an empty `%TEMP%` stand-in.
fn fake() -> Fake {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(t.path(), Some(VH_KNOWN_BUILD));
    let la = tk::mkdir(t.path(), "LocalAppData");
    let temp = tk::mkdir(t.path(), "Temp");
    let env = VhEnv { host: HostEnv { local_appdata: Some(la), ..HostEnv::default() }, temp: Some(temp) };
    let (dll, pin) = dll_and_pin();
    Fake { t, pkg, env, dll, pin }
}

impl Fake {
    fn run(&self) -> state::Report {
        state::state(&check_package(&self.pkg).expect("package"), &self.env, &self.pin, None)
    }
    fn mods(&self) -> PathBuf {
        self.pkg.join("mods")
    }
    fn la(&self) -> &Path {
        self.env.host.local_appdata.as_deref().unwrap()
    }
    fn install(&self) {
        tk::vh::mods_file(&self.mods(), "ViceHook.dll", &self.dll);
    }
}

fn root(r: &state::Report) -> &state::Folder {
    &r.folders[0]
}

#[test]
fn s6_4_clean() {
    let f = fake();
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Clean);
    assert_eq!(r.verdict.exit(), 0);
    assert!(r.folders.iter().all(|x| x.state == FolderState::Absent));
    assert_eq!([r.folders[0].label, r.folders[1].label, r.folders[2].label], ["root_mods", "root_bin_mods", "localappdata_larp_mods"]);
    assert_eq!(r.temp_vicehook, TempState::Absent);
    assert_eq!(r.build, Build::BuildKnown);
    assert!(r.foreign_loaders.is_empty() && r.flags.is_empty());
    // Empty folders are still clean.
    tk::mkdir(&f.pkg, "mods");
    tk::mkdir(&f.pkg, "bin\\mods");
    tk::mkdir(f.la(), "larp\\mods");
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Clean);
    assert!(r.folders.iter().all(|x| x.state == FolderState::Empty));
}

#[test]
fn s6_4_installed_armed_and_outputs() {
    let f = fake();
    f.install();
    let r = f.run();
    assert_eq!((r.verdict, root(&r).state), (Verdict::Installed, FolderState::Pinned));
    assert!(!r.script_armed && r.script_sha256.is_none());
    let run = b"# lbench vh-script/1 id=x pin=61ea9b7 results-from=1\nGET_GAME_TIMER\n";
    tk::vh::mods_file(&f.mods(), "ViceConsole.run", run);
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Installed);
    assert!(r.script_armed && root(&r).flags.contains(&"SCRIPT_ARMED"));
    assert_eq!(r.script_sha256.as_deref(), Some(mbench_detect::fsread::sha256_bytes(run).as_str()));
    tk::vh::mods_file(&f.mods(), "ViceHook.log", "x");
    tk::vh::mods_file(&f.mods(), "ViceConsole.log", "x");
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Installed);
    assert!(root(&r).flags.contains(&"LOGS_PRESENT") && !root(&r).flags.contains(&"VH_EXTRA_OUTPUT"));
    // R1-2: ViceTrace.log / ViceOverlay.png are ViceHook outputs, flagged.
    for name in ["ViceTrace.log", "ViceOverlay.png"] {
        let p = tk::vh::mods_file(&f.mods(), name, "x");
        let r = f.run();
        assert_eq!(r.verdict, Verdict::Installed, "{name}");
        assert!(root(&r).flags.contains(&"VH_EXTRA_OUTPUT"), "{name}");
        tk::try_delete(&p).unwrap();
    }
}

#[test]
fn s6_4_foreign_cases_exit_3() {
    // A foreign .dll in the %LOCALAPPDATA%\larp\mods stand-in.
    let f = fake();
    f.install();
    tk::vh::mods_file(&f.la().join("larp").join("mods"), "other.dll", "x");
    let r = f.run();
    assert_eq!((r.verdict, r.verdict.exit()), (Verdict::Foreign, 3));
    assert_eq!(r.folders[2].state, FolderState::Foreign);
    assert!(r.folders[2].reasons.contains(&"LOADABLE_FILE"));

    // An .asi beside ours.
    let f = fake();
    f.install();
    tk::vh::mods_file(&f.mods(), "plugin.asi", "x");
    let r = f.run();
    assert_eq!((r.verdict, root(&r).state), (Verdict::Foreign, FolderState::Foreign));
    assert!(root(&r).reasons.contains(&"LOADABLE_FILE"));

    // A file in bin\mods.
    let f = fake();
    tk::vh::mods_file(&f.pkg.join("bin").join("mods"), "readme.txt", "x");
    let r = f.run();
    assert_eq!((r.verdict, r.folders[1].state), (Verdict::Foreign, FolderState::Foreign));
    assert!(r.folders[1].reasons.contains(&"FOREIGN_FILE"));

    // A junction as mods.
    let f = fake();
    let target = tk::mkdir(f.t.path(), "elsewhere");
    tk::junction(&f.mods(), &target);
    let r = f.run();
    assert_eq!((r.verdict, root(&r).state), (Verdict::Foreign, FolderState::Foreign));
    assert!(root(&r).reasons.contains(&"NOT_A_PLAIN_FOLDER"));

    // A junction as %LOCALAPPDATA%\larp.
    let f = fake();
    let target = tk::mkdir(f.t.path(), "elsewhere\\mods");
    tk::junction(&f.la().join("larp"), target.parent().unwrap());
    assert_eq!(f.run().verdict, Verdict::Foreign);

    // A subfolder, a file that is not ours, a DLL that is not the pin.
    for (what, reason) in [("sub", "SUBFOLDER"), ("notes.txt", "FOREIGN_FILE"), ("bad-dll", "DLL_HASH_MISMATCH")] {
        let f = fake();
        match what {
            "sub" => {
                f.install();
                tk::mkdir(&f.mods(), "sub");
            }
            "notes.txt" => {
                f.install();
                tk::vh::mods_file(&f.mods(), "notes.txt", "x");
            }
            _ => {
                let mut b = f.dll.clone();
                let i = b.len() / 2;
                b[i] ^= 1;
                tk::vh::mods_file(&f.mods(), "ViceHook.dll", b);
            }
        }
        let r = f.run();
        assert_eq!(r.verdict, Verdict::Foreign, "{what}");
        assert!(root(&r).reasons.contains(&reason), "{what}: {:?}", root(&r).reasons);
        assert!(!root(&r).foreign_names.is_empty(), "{what}");
    }

    // ViceHook outputs without the DLL.
    let f = fake();
    tk::vh::mods_file(&f.mods(), "ViceConsole.log", "x");
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Foreign);
    assert!(root(&r).reasons.contains(&"NO_PINNED_DLL"));
}

#[test]
fn s6_4_temp_vicehook() {
    let f = fake();
    let tv = tk::mkdir(f.env.temp.as_deref().unwrap(), "ViceHook");
    let r = f.run();
    assert_eq!((r.verdict, r.temp_vicehook), (Verdict::Foreign, TempState::Empty));
    assert!(r.flags.contains(&"TEMP_VICEHOOK_EMPTY"));
    tk::put(&tv, "1-0\\x.asi", "x");
    let r = f.run();
    assert_eq!((r.verdict, r.temp_vicehook), (Verdict::Foreign, TempState::Present));
    // Unknown temp folder: fail closed.
    let mut f2 = fake();
    f2.env.temp = None;
    let r = f2.run();
    assert_eq!((r.verdict, r.temp_vicehook), (Verdict::Foreign, TempState::Unknown));
    // Unknown %LOCALAPPDATA%: fail closed.
    let mut f3 = fake();
    f3.env.host.local_appdata = None;
    let r = f3.run();
    assert_eq!(r.verdict, Verdict::Foreign);
    assert!(r.folders[2].reasons.contains(&"LOCATION_UNKNOWN"));
}

#[test]
fn s6_4_foreign_loaders_do_not_change_the_verdict() {
    let f = fake();
    tk::put(&f.pkg, "bin\\winmm.dll", "x");
    tk::put(&f.pkg, "bin\\xinput1_4.dll", "y");
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(&f.pkg, "bin\\unrelated.dll", "z");
    let r = f.run();
    assert_eq!(r.verdict, Verdict::Clean);
    assert!(r.flags.contains(&"FOREIGN_LOADER"));
    let names: Vec<&str> = r.foreign_loaders.iter().filter(|l| l.what == "bin_proxy").map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["dxgi.dll", "winmm.dll", "xinput1_4.dll"]);
    // R1-3: every MFG folder holding a file.
    let la = f.la().to_path_buf();
    for (base, rel, label) in [
        (&f.pkg, "bin\\mfg\\a.dll", "root_bin_mfg"),
        (&f.pkg, "mfg\\a.dll", "root_mfg"),
        (&la, "larp\\mfg\\a.dll", "localappdata_larp_mfg"),
        (&la, "larp\\mfg-unlocker\\a.dll", "localappdata_larp_mfg_unlocker"),
        (&la, "darner\\mfg\\a.dll", "localappdata_darner_mfg"),
        (&la, "darner\\mfg-unlocker\\a.dll", "localappdata_darner_mfg_unlocker"),
    ] {
        tk::put(base, rel, "x");
        let r = f.run();
        assert!(r.foreign_loaders.iter().any(|l| l.what == "mfg_folder" && l.name == label), "{label}");
    }
    // An empty MFG folder is not flagged.
    let g = fake();
    tk::mkdir(&g.pkg, "mfg");
    assert!(g.run().foreign_loaders.is_empty());
}

#[test]
fn s6_4_build_known_and_unknown() {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(t.path(), Some(VH_KNOWN_BUILD - 1));
    let env = VhEnv { host: HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), ..HostEnv::default() }, temp: Some(tk::mkdir(t.path(), "tmp")) };
    let r = state::state(&pkg, &env, &Pin::VICEHOOK, None);
    assert_eq!((r.build, r.build_reason, r.game_time_date_stamp), (Build::BuildUnknown, Some("TIMESTAMP_DIFFERS"), Some(VH_KNOWN_BUILD - 1)));
    let t2 = tk::temp();
    let pkg2 = tk::vh::vh_package(t2.path(), None);
    let r = state::state(&pkg2, &env, &Pin::VICEHOOK, None);
    assert_eq!((r.build, r.build_reason), (Build::BuildUnknown, Some("GAME_DIR_MISSING")));
    assert_eq!(fake().run().build, Build::BuildKnown);
    // game-dir.txt naming a junction to a known-build game folder: not followed.
    let t3 = tk::temp();
    let pkg3 = tk::vh::vh_package(t3.path(), Some(VH_KNOWN_BUILD));
    let link = t3.path().join("GameLink");
    tk::junction(&link, &t3.path().join("Game"));
    tk::put(&pkg3, "game-dir.txt", format!("{}\r\n", link.display()));
    let r = state::state(&pkg3, &env, &Pin::VICEHOOK, None);
    assert_eq!((r.build, r.build_reason), (Build::BuildUnknown, Some("GAME_DIR_MISSING")));
}

#[test]
fn s6_4_package_rules() {
    let t = tk::temp();
    let not_pkg = tk::mkdir(t.path(), "plain");
    assert_eq!(check_package(&not_pkg).unwrap_err(), StateRefuse::PackageInvalid);
    assert_eq!(check_package(Path::new("relative\\Larp")).unwrap_err().exit(), 2);
    let pkg = tk::vh::vh_package(t.path(), None);
    let j = t.path().join("j");
    tk::junction(&j, &pkg);
    let e = check_package(&j).unwrap_err();
    assert_eq!((e.exit(), e), (3, StateRefuse::PackageReparse));
    assert!(check_package(&pkg).is_ok());
}

/// Read-only: the fake tree is byte-identical before and after; the
/// shareable report holds no path, the private part does.
#[test]
fn s6_4_read_only_and_no_path_in_shareable() {
    let f = fake();
    f.install();
    tk::vh::mods_file(&f.mods(), "ViceConsole.run", "GET_GAME_TIMER\n");
    tk::vh::mods_file(&f.la().join("larp").join("mods"), "secret-name.asi", "x");
    let before = tk::snapshot(f.t.path());
    let r = f.run();
    assert_eq!(tk::snapshot(f.t.path()), before);
    let share = serde_json::to_string(&r).unwrap().to_lowercase();
    let root = f.t.path().to_string_lossy().to_lowercase().replace('\\', "\\\\");
    assert!(!share.contains(&root), "a path in the shareable report");
    assert!(!share.contains("secret-name"), "a foreign name in the shareable report");
    let private = state::private_json(&f.pkg, &r).to_string().to_lowercase();
    assert!(private.contains(&root) && private.contains("secret-name.asi"));
}

#[test]
fn r1_13_proxy_denylist_is_s4s() {
    // V1-0 G3: one accessor (the profile's proxy_slots role) serves vh state and the lab plan; it equals the V1_0_BASE set
    // plus d3dcompiler_47.dll (V1-P named edit, SECV1-2: 15 names).
    let slots: Vec<&str> = mbench_runtime::larp().proxy_slots.iter().map(|s| s.as_str()).collect();
    assert_eq!(slots, ["dxgi.dll", "d3d11.dll", "d3d12.dll", "dinput8.dll", "version.dll", "winmm.dll", "wininet.dll", "winhttp.dll", "dbghelp.dll", "xinput1_3.dll", "xinput1_4.dll", "nvngx.dll", "opengl32.dll", "d3d9.dll", "d3dcompiler_47.dll"]);
    assert_eq!(slots.len(), 15);
    assert!(slots.contains(&"xinput1_4.dll") && slots.contains(&"winmm.dll"));
}

/// R1-13: a baseline matches the bin\ it was made from; an added
/// xinput1_4.dll or a changed dxgi.dll is a mismatch; missing and invalid
/// files are reported as such.
#[test]
fn r1_13_bin_baseline_match_and_mismatch() {
    let f = fake();
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    let now = state::bin_dlls(&f.pkg);
    assert_eq!(now.len(), 1);
    let base = tk::put(f.t.path(), "baseline\\bin-baseline.json", state::baseline_bytes(&now));
    let bl = read_baseline(&base).unwrap();
    assert_eq!(compare_baseline(&bl, &now), BaselineStatus::BinBaselineMatch);
    let run = |b: &Path| state::state(&f.pkg, &f.env, &f.pin, Some(b)).bin_baseline;
    assert_eq!(run(&base), BaselineStatus::BinBaselineMatch);
    // Added xinput1_4.dll.
    let x = tk::put(&f.pkg, "bin\\xinput1_4.dll", "x");
    assert_eq!(run(&base), BaselineStatus::BinBaselineMismatch);
    tk::try_delete(&x).unwrap();
    assert_eq!(run(&base), BaselineStatus::BinBaselineMatch);
    // Changed dxgi.dll.
    let mut other = tk::optiscaler_dll();
    other.push(0);
    tk::try_delete(&f.pkg.join("bin").join("dxgi.dll")).unwrap();
    tk::put(&f.pkg, "bin\\dxgi.dll", other);
    assert_eq!(run(&base), BaselineStatus::BinBaselineMismatch);
    // Missing and invalid baselines.
    assert_eq!(run(&f.t.path().join("none.json")), BaselineStatus::BinBaselineMissing);
    for bad in [
        "not json".to_string(),
        r#"{"schema":"lbench-vh-binbaseline/1","files":[],"extra":1}"#.to_string(),
        r#"{"schema":"other/1","files":[]}"#.to_string(),
        r#"{"schema":"lbench-vh-binbaseline/1","files":[{"name":"evil.dll","sha256":null}]}"#.to_string(),
        r#"{"schema":"lbench-vh-binbaseline/1","files":[{"name":"dxgi.dll","sha256":"XYZ"}]}"#.to_string(),
        r#"{"schema":"lbench-vh-binbaseline/1","files":[{"name":"dxgi.dll","sha256":null},{"name":"dxgi.dll","sha256":null}]}"#.to_string(),
    ] {
        let p = tk::put(f.t.path(), "bad\\b.json", &bad);
        assert_eq!(run(&p), BaselineStatus::BinBaselineInvalid, "{bad}");
        tk::try_delete(&p).unwrap();
    }
    // A non-regular denylist entry is recorded without a hash, and a
    // hashless entry never matches, not even a baseline that also has none.
    let g = fake();
    tk::mkdir(&g.pkg, "bin\\winmm.dll");
    let now = state::bin_dlls(&g.pkg);
    assert_eq!(now, [BinEntry { name: "winmm.dll".into(), sha256: None }]);
    let same = BinBaseline { schema: state::BASELINE_SCHEMA.into(), files: now.clone() };
    assert_eq!(compare_baseline(&same, &now), BaselineStatus::BinBaselineMismatch);
    let p = tk::put(g.t.path(), "bl\\b.json", state::baseline_bytes(&now));
    assert_eq!(read_baseline(&p).map(|b| compare_baseline(&b, &now)), Ok(BaselineStatus::BinBaselineMismatch));
}

/// R1-13 `--write-bin-baseline`: written through out.rs into a protected
/// folder; never replaces; refused inside the package.
#[test]
fn r1_13_write_baseline() {
    let f = fake();
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    let bytes = state::baseline_bytes(&state::bin_dlls(&f.pkg));
    let out = tk::protected_local_temp();
    state::write_baseline(out.path(), &f.pkg, &f.env, &bytes).expect("written");
    let written = out.path().join(BASELINE_NAME);
    assert_eq!(std::fs::read(&written).unwrap(), bytes);
    assert_eq!(read_baseline(&written).map(|b| compare_baseline(&b, &state::bin_dlls(&f.pkg))), Ok(BaselineStatus::BinBaselineMatch));
    // Only the file: no staging folder left.
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
    // Never replaced.
    let other = state::baseline_bytes(&[]);
    let e = state::write_baseline(out.path(), &f.pkg, &f.env, &other).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("VH_BASELINE_EXISTS", 3));
    assert_eq!(std::fs::read(&written).unwrap(), bytes);
    // A hashless (non-regular) denylist entry: never written, it could never match.
    let unhashable = state::baseline_bytes(&[BinEntry { name: "winmm.dll".into(), sha256: None }]);
    let out2 = tk::protected_local_temp();
    let e = state::write_baseline(out2.path(), &f.pkg, &f.env, &unhashable).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("VH_BASELINE_UNHASHABLE", 3));
    assert_eq!(std::fs::read_dir(out2.path()).unwrap().count(), 0);
    // Inside the package: refused by the guard.
    let inside = tk::mkdir(&f.pkg, "logs");
    assert_eq!(state::write_baseline(&inside, &f.pkg, &f.env, &bytes).unwrap_err().code(), "VH_OUT_DIR_REFUSED");
    // A weak-ACL folder (plain temp dir under %TEMP%): refused, nothing written.
    let weak = tk::temp();
    tk::grant_authenticated_users(weak.path(), tk::AuRight::DeleteChild);
    assert_eq!(state::write_baseline(weak.path(), &f.pkg, &f.env, &bytes).unwrap_err().code(), "VH_OUT_DIR_WEAK_ACL");
    assert_eq!(std::fs::read_dir(weak.path()).unwrap().count(), 0);
    // Missing out folder.
    assert_eq!(state::write_baseline(&f.t.path().join("absent"), &f.pkg, &f.env, &bytes).unwrap_err().exit(), 2);
}

// ---------------------------------------------------------------------------
// V1-P: the arm gate (A2, A4-A7). Fake test-copy trees only; the pins are
// captured from the fixture itself with the read-only capture, then the tree
// is changed one way per case.
// ---------------------------------------------------------------------------

mod armgate {
    use super::*;
    use mbench_runtime::TestCopyPins;
    use mbench_vicehook::manifest::{self, Caps};
    use mbench_vicehook::state::{Arm, ArmGate, ForeignLoader, GateResult};

    /// A full test-copy `bin\`: the OptiScaler proxy and companions,
    /// subfolders, the two pinned INI files and a mutable log.
    fn full() -> Fake {
        let f = fake();
        let p = &f.pkg;
        tk::put(p, "bin\\dxgi.dll", tk::optiscaler_dll());
        tk::put(p, "bin\\fakenvapi.dll", "fakenvapi");
        tk::put(p, "bin\\libxess.dll", "xess");
        tk::put(p, "bin\\dlssg_to_fsr3_amd_is_better.dll", "fg");
        tk::put(p, "bin\\fsr\\amd_fidelityfx_dx12.dll", "ffx");
        tk::put(p, "bin\\D3D12\\D3D12Core.dll", "core");
        tk::put(p, "bin\\shader-replace\\a.dxil", "dxil");
        tk::put(p, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
        tk::put(p, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
        tk::put(p, "bin\\OptiScaler.log", "log");
        f
    }

    fn title(f: &Fake) -> PathBuf {
        f.t.path().join("Game").join("game_scarlett_master.exe")
    }

    /// Pins captured from the fixture as it is now (read-only).
    fn pins_of(f: &Fake) -> TestCopyPins {
        let text = manifest::capture(&f.pkg, Some(&title(f))).expect("capture");
        TestCopyPins::parse(&text).expect("captured pins load")
    }

    fn gate(f: &Fake, arm: Arm, pins: &TestCopyPins) -> state::Report {
        state::state_with_gate(&check_package(&f.pkg).unwrap(), &f.env, &f.pin, None, arm, pins, "digest")
    }

    fn clauses(r: &state::Report) -> Vec<&'static str> {
        r.arm_gate.failed_clauses.clone()
    }

    /// A named tree change.
    type Case = (&'static str, fn(&Fake));

    /// One case: build the full tree, pin it, apply `change`, evaluate.
    fn case(arm: Arm, change: impl FnOnce(&Fake)) -> state::Report {
        let f = full();
        let pins = pins_of(&f);
        change(&f);
        gate(&f, arm, &pins)
    }

    #[test]
    fn a2_full_match_proceeds() {
        let r = case(Arm::None, |_| {});
        assert_eq!(r.arm_gate, ArmGate { trust_tier: Some(mbench_vicehook::record::TrustTier::Pinned), copy_record: Some(mbench_vicehook::record::RecordState::NotApplicable), launch_facts: Some("profiled"), engine_exe: Some("larp.exe".into()), engine_stem: Some("larp".into()), ..ArmGate::new(Some(Arm::None), GateResult::Proceed, vec![], vec![]) });
        // bin\dxgi.dll is a pinned bin_proxy loader (SECV1P-1): FOREIGN_LOADER is a flag, not a refusal.
        assert!(r.flags.contains(&"FOREIGN_LOADER") && r.foreign_loaders.iter().any(|l| l.what == "bin_proxy" && l.name == "dxgi.dll"));
        let m = r.bin_manifest.as_ref().unwrap();
        assert_eq!((m.pinned, m.matched, m.extra, m.missing, m.changed, m.mutable_skipped), (m.pinned, m.pinned, 0, 0, 0, 3));
        assert!(m.codes.is_empty(), "{:?}", m.codes);
        // ViceHook installed: PROCEED for vicehook, (a) for none.
        let f = full();
        let pins = pins_of(&f);
        f.install();
        assert_eq!(gate(&f, Arm::Vicehook, &pins).arm_gate.result, GateResult::Proceed);
        assert_eq!(clauses(&gate(&f, Arm::None, &pins)), ["a"]);
    }

    #[test]
    fn a2_clause_a() {
        assert_eq!(clauses(&case(Arm::Vicehook, |_| {})), ["a"]);
        let r = case(Arm::None, |f| f.install());
        assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("a"), vec!["a"]));
    }

    #[test]
    fn a2_clause_b_changed_proxy() {
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "bin\\dxgi.dll", b"changed".as_slice());
        });
        assert_eq!(r.arm_gate.failed_clause, Some("b"));
        assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
    }

    #[test]
    fn a2_clause_c() {
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "mfg\\unlocker.bin", "x");
        });
        assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("c"), vec!["c"]));
        // An unknown loader kind (library-level fixture).
        let f = full();
        let pins = pins_of(&f);
        let mut r = gate(&f, Arm::None, &pins);
        assert_eq!(r.arm_gate.result, GateResult::Proceed);
        r.foreign_loaders.push(ForeignLoader { what: "injected_kind", name: "x".into() });
        let (g, _) = state::evaluate_gate(&r, &f.pkg, Arm::None, &pins, "digest");
        assert_eq!(g.failed_clauses, ["c"]);
    }

    #[test]
    fn a2_clause_d() {
        let cases: [Case; 5] = [
            ("extra DLL in bin\\fsr", |f| {
                tk::put(&f.pkg, "bin\\fsr\\extra.dll", "x");
            }),
            ("changed fakenvapi.dll", |f| {
                tk::put(&f.pkg, "bin\\fakenvapi.dll", "changed");
            }),
            ("missing companion", |f| tk::try_delete(&f.pkg.join("bin\\libxess.dll")).unwrap()),
            ("extra .dxil in shader-replace", |f| {
                tk::put(&f.pkg, "bin\\shader-replace\\b.dxil", "x");
            }),
            ("a DLL at the test-root top level", |f| {
                tk::put(&f.pkg, "version.dll", "x");
            }),
        ];
        for (what, change) in cases {
            let r = case(Arm::None, change);
            assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("d"), vec!["d"]), "{what}");
        }
    }

    #[test]
    fn a2_clause_e_title() {
        // A wrong title timestamp.
        let r = case(Arm::None, |f| {
            tk::put(f.t.path(), "Game\\game_scarlett_master.exe", tk::vh::game_exe(VH_KNOWN_BUILD + 1));
        });
        assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("e"), vec!["e"]));
        // The right timestamp, a wrong sha256.
        let r = case(Arm::None, |f| {
            let mut b = tk::vh::game_exe(VH_KNOWN_BUILD);
            b.extend_from_slice(b"other bytes");
            tk::put(f.t.path(), "Game\\game_scarlett_master.exe", b);
        });
        assert_eq!(r.game_time_date_stamp, Some(VH_KNOWN_BUILD));
        assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("e"), vec!["e"]));
    }

    /// A changed bin\larp.exe with consistent pins fails (d) and (e), exactly.
    #[test]
    fn a2_changed_larp_exe_fails_d_and_e() {
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "bin\\larp.exe", "changed");
        });
        assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("d"), vec!["d", "e"]));
    }

    #[test]
    fn a2_clause_f() {
        let cases: [Case; 3] = [
            ("[Plugins] line", |f| {
                tk::put(&f.pkg, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=true\r\n");
            }),
            ("another OptiScaler.ini line", |f| {
                tk::put(&f.pkg, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
            }),
            ("fakenvapi.ini", |f| {
                tk::put(&f.pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=1\r\n");
            }),
        ];
        for (what, change) in cases {
            let r = case(Arm::None, change);
            assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("f"), vec!["f"]), "{what}");
        }
        // A changed log (mutable) is not a refusal.
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "bin\\OptiScaler.log", "more log");
        });
        assert_eq!(r.arm_gate.result, GateResult::Proceed);
    }

    /// A fixture empty pins document (the shape V1-P shipped before the
    /// user-confirmed capture): no manifest entry, no hash, the two INI
    /// files mutable. Independent of the production (embedded) pins.
    const EMPTY_PINS_FIXTURE: &str = r#"{
  "schema": "lbench-testcopy-pins/1",
  "source": "test fixture: empty pins",
  "larp_exe": null,
  "title_exe": null,
  "optiscaler_ini": null,
  "fakenvapi_ini": null,
  "manifest": [],
  "mutable": [
    { "name": "OptiScaler.ini", "reason": "pinned whole-file by clause (f) instead of the manifest" },
    { "name": "fakenvapi.ini", "reason": "pinned whole-file by clause (f) instead of the manifest" }
  ]
}"#;

    #[test]
    fn a2_empty_pins_refuse_first() {
        let f = full();
        f.install(); // (a) would also fail for none; pins come first and alone.
        let empty = TestCopyPins::parse(EMPTY_PINS_FIXTURE).unwrap();
        assert!(empty.is_empty(), "the fixture is empty pins");
        // Empty pins also pass the embedded-pins loader (they are a valid shipped state).
        assert_eq!(TestCopyPins::parse_embedded(EMPTY_PINS_FIXTURE).as_ref(), Ok(&empty));
        for arm in [Arm::None, Arm::Vicehook] {
            let r = gate(&f, arm, &empty);
            assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("pins"), vec!["pins"]), "{arm:?}");
            assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused, "{arm:?}");
            assert_eq!(r.bin_manifest.unwrap().codes, ["PINS_EMPTY"], "{arm:?}");
        }
        // The binary's embedded pins refuse this fake tree whatever they hold:
        // empty pins refuse first (`pins`, PINS_EMPTY); the user-confirmed
        // capture of the real test copy can never match a fake tree, and is
        // never reported as empty.
        let embedded = mbench_runtime::larp_testcopy_pins();
        let r = state::state_with_embedded_gate(&f.pkg, &f.env, &f.pin, None, Arm::Vicehook);
        assert_eq!(r.arm_gate.result, GateResult::ArmGateRefused);
        let m = r.bin_manifest.as_ref().unwrap();
        assert_eq!(m.pins_digest, state::pins_digest(mbench_runtime::pins::LARP_TESTCOPY_PINS_JSON));
        assert_eq!(m.pinned, embedded.manifest.len());
        if embedded.is_empty() {
            assert_eq!((r.arm_gate.failed_clause, clauses(&r)), (Some("pins"), vec!["pins"]));
            assert_eq!(m.codes, ["PINS_EMPTY"]);
        } else {
            assert!(!clauses(&r).contains(&"pins") && !m.codes.contains(&"PINS_EMPTY"), "{:?} {:?}", clauses(&r), m.codes);
            assert!(clauses(&r).contains(&"d"), "a fake bin\\ never matches the real capture: {:?}", clauses(&r));
        }
    }

    /// A planted bin\d3dcompiler_47.dll (now a proxy slot) fails (b), (c), (d).
    #[test]
    fn a2_planted_d3dcompiler_47() {
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "bin\\d3dcompiler_47.dll", "x");
        });
        assert_eq!(clauses(&r), ["b", "c", "d"]);
    }

    fn walk_codes(r: &state::Report) -> Vec<&'static str> {
        r.bin_manifest.as_ref().unwrap().codes.clone()
    }

    /// A5: walk fixtures, each failing (d) with its code.
    #[test]
    fn a5_walk_fixtures() {
        let r = case(Arm::None, |f| {
            let elsewhere = tk::mkdir(f.t.path(), "elsewhere");
            tk::put(&elsewhere, "y.dll", "y");
            tk::junction(&f.pkg.join("bin\\fsr\\j"), &elsewhere);
        });
        assert_eq!(clauses(&r), ["d"]);
        assert!(walk_codes(&r).contains(&"MANIFEST_NOT_PLAIN"), "{:?}", walk_codes(&r));
        let r = case(Arm::None, |f| {
            tk::mkdir(&f.pkg, "bin\\x.dll");
        });
        assert_eq!(clauses(&r), ["d"]);
        assert!(walk_codes(&r).contains(&"MANIFEST_NOT_PLAIN"));
        // Over the depth cap (9 nested folders).
        let r = case(Arm::None, |f| {
            tk::put(&f.pkg, "bin\\1\\2\\3\\4\\5\\6\\7\\8\\9\\deep.txt", "x");
        });
        assert!(clauses(&r).contains(&"d") && walk_codes(&r).contains(&"MANIFEST_TRUNCATED"), "{:?}", walk_codes(&r));
        // Over the file cap (MANIFEST_MAX_FILES + 1 files).
        let r = case(Arm::None, |f| {
            for i in 0..manifest::MANIFEST_MAX_FILES {
                tk::put(&f.pkg, &format!("bin\\many\\{i}.txt"), "");
            }
        });
        assert!(clauses(&r).contains(&"d") && walk_codes(&r).contains(&"MANIFEST_TRUNCATED"));
        // The same with a lowered cap through the library form.
        let f = full();
        let w = manifest::walk_bin_with(&f.pkg, Caps { max_files: 3, max_depth: 8 });
        assert!(w.codes.contains(&"MANIFEST_TRUNCATED"));
        // Case duplicates (NTFS folders are case-insensitive, so the pair is a mock listing).
        assert_eq!(manifest::case_dups(["fsr\\A.dll", "fsr\\b.dll", "FSR\\a.DLL"]), ["FSR\\a.DLL"]);
        assert!(manifest::case_dups(["a.dll", "b.dll"]).is_empty());
    }

    /// A6: without --arm, NOT_EVALUATED, bin_manifest null, nothing hashed: a
    /// tree whose title exe and one bin\ entry cannot be read still reports.
    #[test]
    fn a6_not_evaluated_without_arm() {
        let f = full();
        tk::try_delete(&title(&f)).unwrap();
        tk::mkdir(f.t.path(), "Game\\game_scarlett_master.exe");
        let elsewhere = tk::mkdir(f.t.path(), "elsewhere");
        tk::junction(&f.pkg.join("bin\\fsr\\j"), &elsewhere);
        let r = f.run();
        assert_eq!(r.arm_gate, ArmGate::not_evaluated());
        assert!(r.bin_manifest.is_none());
        assert_eq!(r.verdict, Verdict::Clean);
        let j = serde_json::to_value(&r).unwrap();
        assert_eq!(j["arm_gate"], serde_json::json!({ "arm": null, "result": "NOT_EVALUATED", "failed_clause": null, "failed_clauses": [] }));
        assert!(j["bin_manifest"].is_null());
    }

    /// A7: extra, missing and changed names appear only in the private part.
    #[test]
    fn a7_manifest_names_are_private() {
        let f = full();
        let pins = pins_of(&f);
        tk::put(&f.pkg, "bin\\fsr\\secret-needle-name.dll", "x");
        tk::put(&f.pkg, "bin\\libxess.dll", "changed-needle");
        let r = gate(&f, Arm::None, &pins);
        let m = r.bin_manifest.as_ref().unwrap();
        assert_eq!((m.extra, m.changed), (1, 1));
        let share = serde_json::to_string(&r).unwrap().to_lowercase();
        assert!(!share.contains("secret-needle-name") && !share.contains("libxess"), "{share}");
        let root = f.t.path().to_string_lossy().to_lowercase().replace('\\', "\\\\");
        assert!(!share.contains(&root));
        let private = state::private_json(&f.pkg, &r).to_string().to_lowercase();
        assert!(private.contains("secret-needle-name.dll") && private.contains("libxess.dll"));
        assert!(private.contains("game_scarlett_master.exe"), "title_path is private");
    }

    // -----------------------------------------------------------------------
    // V1-1G G-A1-mask: arm `sweep`, clause (f) in the masked form.
    // -----------------------------------------------------------------------

    const OPTI_FSR31: &str = "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n";

    fn opti(f: &Fake, text: &[u8]) {
        tk::put(&f.pkg, "bin\\OptiScaler.ini", text);
    }

    /// The masked hash of `bytes` with the mask applied directly (no value
    /// checks), so a hostile file's refusal is proven to come from the new
    /// checks and not from the hash.
    fn raw_masked_pin(bytes: &[u8]) -> String {
        let m = mbench_runtime::ini::parse(bytes).expect("parses").masked(mbench_runtime::pins::OPTISCALER_SWEEP_MASK);
        mbench_detect::fsread::sha256_bytes(&m)
    }

    #[test]
    fn g_a1_mask_capture_prints_the_masked_pin() {
        let f = full();
        let pins = pins_of(&f);
        let masked = pins.optiscaler_ini_sweep_masked.clone().expect("capture prints the masked pin");
        assert_eq!(masked, raw_masked_pin(OPTI_FSR31.as_bytes()));
        assert_ne!(Some(masked), pins.optiscaler_ini, "masked differs from whole-file");
        let r = gate(&f, Arm::Sweep, &pins);
        assert_eq!(r.arm_gate, ArmGate { trust_tier: Some(mbench_vicehook::record::TrustTier::Pinned), copy_record: Some(mbench_vicehook::record::RecordState::NotApplicable), ..ArmGate::new(Some(Arm::Sweep), GateResult::Proceed, vec![], vec![]) });
        // The shareable JSON of a passing sweep gate carries no `codes` member; a refusal carries codes only.
        let j = serde_json::to_value(&r.arm_gate).unwrap();
        // S-TESTER (R3): the arm-gated JSON always carries the closed tier and record state.
        assert_eq!(j, serde_json::json!({ "arm": "sweep", "result": "PROCEED", "failed_clause": null, "failed_clauses": [], "trust_tier": "pinned", "copy_record": "NOT_APPLICABLE" }));
    }

    #[test]
    fn g_a1_mask_cases() {
        // In-domain masked value: PROCEED for sweep; whole-file (f) for none and vicehook (unchanged).
        let r = case(Arm::Sweep, |f| opti(f, b"[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n"));
        assert_eq!(r.arm_gate.result, GateResult::Proceed, "{:?}", r.arm_gate);
        let r = case(Arm::None, |f| opti(f, b"[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n"));
        assert_eq!((clauses(&r), r.arm_gate.codes.clone()), (vec!["f"], vec![]));
        let f = full();
        let pins = pins_of(&f);
        f.install();
        opti(&f, b"[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
        assert_eq!(clauses(&gate(&f, Arm::Vicehook, &pins)), ["f"]);
        // D1-4: arm sweep passes (a) on CLEAN only (INSTALLED refuses (a)).
        assert_eq!(clauses(&gate(&f, Arm::Sweep, &pins)), ["a"]);
        type C = (&'static str, &'static [u8], &'static str);
        let cases: [C; 6] = [
            ("[Plugins] line changed", b"[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=true\r\n", "SWEEP_MASK_MISMATCH"),
            ("a non-masked byte changed", b"[Upscalers]\r\nDx12Upscaler=xess \r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "SWEEP_MASK_MISMATCH"),
            ("an added key", b"[Upscalers]\r\nDx12Upscaler=xess\r\nDx11Upscaler=fsr22\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "SWEEP_MASK_MISMATCH"),
            ("Dx12Upscaler duplicated", b"[Upscalers]\r\nDx12Upscaler=xess\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "INI_AMBIGUOUS"),
            ("[Upscalers] duplicated", b"[Upscalers]\r\nDx12Upscaler=xess\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n[Upscalers]\r\n", "INI_AMBIGUOUS"),
            ("Dx12Upscaler removed", b"[Upscalers]\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "INI_KEY_MISSING"),
        ];
        for (what, text, code) in cases {
            let r = case(Arm::Sweep, |f| opti(f, text));
            assert_eq!((r.arm_gate.failed_clause, clauses(&r), r.arm_gate.codes.clone()), (Some("f"), vec!["f"], vec![code]), "{what}");
        }
        // A changed fakenvapi.ini (whole-file) refuses (f) with no mask code.
        let r = case(Arm::Sweep, |f| {
            tk::put(&f.pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=1\r\n");
        });
        assert_eq!((clauses(&r), r.arm_gate.codes.clone()), (vec!["f"], vec![]));
        // The masked field absent from the pins: SWEEP_MASK_UNPINNED (fail closed); none still proceeds.
        let f = full();
        let mut pins = pins_of(&f);
        pins.optiscaler_ini_sweep_masked = None;
        let r = gate(&f, Arm::Sweep, &pins);
        assert_eq!((clauses(&r), r.arm_gate.codes.clone()), (vec!["f"], vec!["SWEEP_MASK_UNPINNED"]));
        assert_eq!(gate(&f, Arm::None, &pins).arm_gate.result, GateResult::Proceed);
        // Empty pins still refuse first for sweep.
        let empty = TestCopyPins::parse(EMPTY_PINS_FIXTURE).unwrap();
        assert_eq!(clauses(&gate(&f, Arm::Sweep, &empty)), ["pins"]);
    }

    /// SECV1G-1: hostile files, each with the masked pin recomputed over the
    /// hostile file itself, so only the new checks can refuse them.
    #[test]
    fn g_a1_mask_secv1g_1_hostile_files() {
        let cases: [(&str, &[u8], &str); 7] = [
            ("bare CR smuggling a [Libraries] line", b"[Upscalers]\r\nDx12Upscaler = xess\r[Libraries]\rXeSSPath=C:\\x\\evil.dll\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "INI_UNSAFE_BYTES"),
            ("NUL after the value", b"[Upscalers]\r\nDx12Upscaler = xess\0[Libraries]\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "INI_UNSAFE_BYTES"),
            ("a bare CR elsewhere", b"[Upscalers]\r\nDx12Upscaler = xess\r\n[Plugins]\r\nLoadAsiPlugins=false\rX=1\r\n", "INI_UNSAFE_BYTES"),
            ("out of domain (dlss)", b"[Upscalers]\r\nDx12Upscaler = dlss\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "SWEEP_MASK_VALUE"),
            ("whitespace inside", b"[Upscalers]\r\nDx12Upscaler = xe ss\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "SWEEP_MASK_VALUE"),
            ("= inside", b"[Upscalers]\r\nDx12Upscaler = xess=1\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "SWEEP_MASK_VALUE"),
            ("65-byte value", b"", "SWEEP_MASK_VALUE"),
        ];
        let long = format!("[Upscalers]\r\nDx12Upscaler = {}\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n", "a".repeat(65)).into_bytes();
        for (what, text, code) in cases {
            let text: &[u8] = if text.is_empty() { &long } else { text };
            let f = full();
            let mut pins = pins_of(&f);
            opti(&f, text);
            pins.optiscaler_ini_sweep_masked = Some(raw_masked_pin(text));
            let r = gate(&f, Arm::Sweep, &pins);
            assert_eq!((clauses(&r), r.arm_gate.codes.clone()), (vec!["f"], vec![code]), "{what}");
            // The capture refuses the same file with no output.
            assert!(matches!(manifest::capture(&f.pkg, Some(&title(&f))), Err(manifest::CaptureErr::Ini(c)) if c == code), "{what}");
        }
    }

    /// A4: the capture reads only (the whole temp tree is unchanged).
    #[test]
    fn a4_capture_writes_nothing() {
        let f = full();
        let before = tk::snapshot(f.t.path());
        let text = manifest::capture(&f.pkg, Some(&title(&f))).unwrap();
        assert_eq!(tk::snapshot(f.t.path()), before);
        assert!(!text.to_lowercase().contains(&f.t.path().to_string_lossy().to_lowercase().replace('\\', "\\\\")), "no absolute path in the capture");
        // A tree the walk refuses is not captured.
        tk::put(&f.pkg, "version.dll", "x");
        assert!(matches!(manifest::capture(&f.pkg, Some(&title(&f))), Err(manifest::CaptureErr::Walk(_))));
    }

    // -----------------------------------------------------------------
    // V1-4 (PV14-8): the Director arms, the PINNED_DIRECTOR verdict and the
    // Director pin. The `.asi` is arbitrary fixture bytes (never the real
    // Director); its hash is injected through the existing `pin` field.
    // -----------------------------------------------------------------

    const ASI: &[u8] = b"MZ fixture director asi (test bytes only)";

    fn with_director_pin(f: &mut Fake, asi: Option<&[u8]>) {
        f.pin = Pin { director_sha256: asi.map(|b| Sha256::digest(b).into()), ..f.pin };
    }

    /// (f1)/(f2) tree: pinned ViceHook, the fixture `.asi`, optionally a plan.
    fn director_tree(plan: bool) -> (Fake, TestCopyPins) {
        let mut f = full();
        let pins = pins_of(&f);
        with_director_pin(&mut f, Some(ASI));
        f.install();
        tk::vh::mods_file(&f.mods(), "lbench-director.asi", ASI);
        if plan {
            tk::vh::mods_file(&f.mods(), "lbench-director.lbplan", b"plan bytes");
        }
        (f, pins)
    }

    #[test]
    fn v1_4_f1_f2_pinned_director() {
        for plan in [true, false] {
            let (f, pins) = director_tree(plan);
            let r = gate(&f, Arm::DirectorInstalled, &pins);
            assert_eq!(r.verdict, Verdict::PinnedDirector, "plan {plan}");
            assert_eq!(r.verdict.exit(), 0);
            assert_eq!(r.arm_gate.result, GateResult::Proceed, "plan {plan}: {:?}", r.arm_gate);
            assert_eq!(clauses(&gate(&f, Arm::Director, &pins)), ["a"]);
            assert_eq!(clauses(&gate(&f, Arm::Vicehook, &pins)), ["a"]);
            assert_eq!(clauses(&gate(&f, Arm::None, &pins)), ["a"]);
        }
    }

    #[test]
    fn v1_4_f3_director_with_console_script() {
        let (f, pins) = director_tree(true);
        tk::vh::mods_file(&f.mods(), "ViceConsole.run", b"");
        for arm in [Arm::None, Arm::Vicehook, Arm::Sweep, Arm::Director, Arm::DirectorInstalled] {
            let r = gate(&f, arm, &pins);
            assert_eq!(r.verdict, Verdict::Foreign);
            assert_ne!(r.arm_gate.result, GateResult::Proceed, "{arm:?}");
            assert!(root(&r).reasons.contains(&"DIRECTOR_WITH_SCRIPT"), "{:?}", root(&r).reasons);
            assert!(root(&r).flags.contains(&"SCRIPT_ARMED"));
        }
    }

    #[test]
    fn v1_4_f4_foreign_director_cases() {
        // One byte changed.
        let (f, _) = director_tree(true);
        let mut bad = ASI.to_vec();
        bad[3] ^= 1;
        tk::vh::mods_file(&f.mods(), "lbench-director.asi", &bad);
        let r = f.run();
        assert_eq!((r.verdict, r.verdict.exit()), (Verdict::Foreign, 3));
        assert!(root(&r).reasons.contains(&"DIRECTOR_HASH_MISMATCH"));
        // Unpinned.
        let (mut f, _) = director_tree(true);
        with_director_pin(&mut f, None);
        let r = f.run();
        assert_eq!((r.verdict, r.verdict.exit()), (Verdict::Foreign, 3));
        assert!(root(&r).reasons.contains(&"DIRECTOR_UNPINNED"));
        // A plan (or a log) without the .asi.
        for name in ["lbench-director.lbplan", "lbench-director.log"] {
            let mut f = full();
            with_director_pin(&mut f, Some(ASI));
            f.install();
            tk::vh::mods_file(&f.mods(), name, b"x");
            let r = f.run();
            assert_eq!((r.verdict, r.verdict.exit()), (Verdict::Foreign, 3), "{name}");
            assert!(root(&r).reasons.contains(&"DIRECTOR_MISSING"), "{name}");
        }
        // The .asi without the pinned ViceHook DLL is never PINNED_DIRECTOR.
        let mut f = full();
        with_director_pin(&mut f, Some(ASI));
        tk::vh::mods_file(&f.mods(), "lbench-director.asi", ASI);
        assert_eq!(f.run().verdict, Verdict::Foreign);
    }

    #[test]
    fn v1_4_f5_empty_mods_and_the_two_arms() {
        let f = full();
        let pins = pins_of(&f);
        assert_eq!(gate(&f, Arm::Director, &pins).arm_gate.result, GateResult::Proceed);
        assert_eq!(clauses(&gate(&f, Arm::DirectorInstalled, &pins)), ["a"]);
        tk::mkdir(&f.mods(), "");
        assert_eq!(gate(&f, Arm::Director, &pins).arm_gate.result, GateResult::Proceed);
        assert_eq!(clauses(&gate(&f, Arm::DirectorInstalled, &pins)), ["a"]);
        // Any leftover Director name, a .run or the DLL: --arm director fails (a).
        for name in ["ViceConsole.run", "lbench-director.lbplan", "lbench-director.asi", "lbench-director.log", "ViceHook.dll"] {
            let f = full();
            let pins = pins_of(&f);
            tk::vh::mods_file(&f.mods(), name, b"x");
            assert!(clauses(&gate(&f, Arm::Director, &pins)).contains(&"a"), "{name}");
        }
    }

    #[test]
    fn v1_4_f6_serialisation() {
        assert_eq!(serde_json::to_value(Verdict::PinnedDirector).unwrap(), "PINNED_DIRECTOR");
        assert_eq!(serde_json::to_value(Arm::Director).unwrap(), "director");
        assert_eq!(serde_json::to_value(Arm::DirectorInstalled).unwrap(), "director-installed");
        let (f, _) = director_tree(true);
        assert!(state::human(&f.run()).starts_with("ViceHook state: PINNED_DIRECTOR\n"));
    }

    /// SECV14-11: the three names are known; with the `.asi` and pin they
    /// are PINNED_DIRECTOR, and the log only flags LOGS_PRESENT.
    #[test]
    fn v1_4_three_names_and_the_log_flag() {
        let (f, pins) = director_tree(true);
        tk::vh::mods_file(&f.mods(), "lbench-director.log", b"log");
        let r = gate(&f, Arm::DirectorInstalled, &pins);
        assert_eq!(r.verdict, Verdict::PinnedDirector);
        assert!(root(&r).flags.contains(&"LOGS_PRESENT"));
        assert!(root(&r).reasons.is_empty());
        // After removal of the three names and the DLL: CLEAN.
        for n in ["lbench-director.asi", "lbench-director.lbplan", "lbench-director.log", "ViceHook.dll"] {
            tk::try_delete(&f.mods().join(n)).unwrap();
        }
        assert_eq!(f.run().verdict, Verdict::Clean);
    }
}
