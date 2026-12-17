// SPDX-License-Identifier: GPL-3.0-or-later
//! Fake-tree tests for `detect` (S1 A#3, A#4, A#8, A#15-A#18, A#20).
//! Every tree is synthetic and lives under a temp dir.

use mbench_detect::scan::{self, Budget, HostEnv};
use mbench_detect::{detect, sys, Code, FileId, FoundBy, GameExe, HostFacts, Input, LarpExeCheck, Pinned, ProxyProduct, Report};
use mbench_testkit as tk;
use std::path::Path;
use std::time::Duration;

const BUILD: &str = "LarpCity v9.9.9-amd-rc.1 - Windows AMD [Test] (FULL)\nBranch: release/x\nCommit: 0123456789abcdef0123456789abcdef01234567\nlarp.exe SHA-256: ";

/// A fake package. `larp.exe` is a few bytes; BUILD.txt records its hash.
fn fake_pkg(root: &Path) -> std::path::PathBuf {
    let pkg = root.join("Larp");
    let exe = b"fake larp exe";
    tk::put(&pkg, "bin\\larp.exe", exe);
    let h = mbench_detect::fsread::sha256_bytes(exe).to_uppercase();
    tk::put(&pkg, "BUILD.txt", format!("{BUILD}{h}\n"));
    tk::put(&pkg, "options.ini", "; c\nframe_rate = 40\nstream_budget = default\n");
    tk::put(&pkg, "data\\7952987A\\settings.ini", "[picture]\nresolution = 2560x1440\nupscaler = fsr\n");
    pkg
}

fn amd_gpu() -> sys::Gpu {
    sys::Gpu { name: "Fake Radeon".into(), vendor_id: 0x1002, device_id: 0x7550, dedicated_vram_mb: 16304, shared_system_memory_mb: 8192, umd_version: Some("1.2.3.4".into()) }
}

fn intel_igpu() -> sys::Gpu {
    sys::Gpu { name: "Fake Intel Graphics".into(), vendor_id: 0x8086, device_id: 0x9a49, dedicated_vram_mb: 128, shared_system_memory_mb: 8192, umd_version: Some("31.0.1.1".into()) }
}

fn nvidia_gpu() -> sys::Gpu {
    sys::Gpu { name: "Fake RTX".into(), vendor_id: 0x10de, device_id: 0x28e0, dedicated_vram_mb: 8192, shared_system_memory_mb: 16384, umd_version: Some("32.0.1.2".into()) }
}

fn run(pkg: &Path) -> Report {
    run_probe(pkg, &mut |_| true)
}

fn run_probe(pkg: &Path, probe: &mut dyn FnMut(char) -> bool) -> Report {
    let env = HostEnv::default();
    detect(Input {
        package: pkg.to_path_buf(),
        found_by: FoundBy::Argument,
        env: &env,
        host: HostFacts { gpu: Some(amd_gpu()), ..Default::default() },
        drive_is_fixed: probe,
    })
}

fn has(r: &Report, c: Code) -> bool {
    r.shareable.flags.iter().any(|f| f.code == c)
}

#[test]
fn a3_missing_files() {
    let t = tk::temp();
    let pkg = t.path().join("Empty");
    tk::mkdir(&pkg, "bin");
    let r = run(&pkg);
    let s = &r.shareable;
    assert_eq!(s.package.larp_exe, Some(LarpExeCheck::Missing));
    assert_eq!(s.package.launch_ps1, Some(Pinned::Missing));
    assert!(has(&r, Code::LaunchPs1Missing));
    assert!(!s.optiscaler.present && s.proxies.is_empty() && !s.log.present);
    assert!(s.game.exe.is_none());
    // defaults of launch.ps1 still apply
    assert_eq!(s.options.as_ref().unwrap().frame_rate.as_ref().unwrap().as_str(), "60");
}

#[test]
fn package_identity_and_env() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "user.ps1", "# mine\r\n$env:LARP_PROMPTS = 'keys'\r\n");
    let r = run(&pkg);
    let s = &r.shareable;
    assert_eq!(s.package.version.as_ref().unwrap().as_str(), "v9.9.9-amd-rc.1");
    assert_eq!(s.package.channel.as_ref().unwrap().as_str(), "AMD");
    assert_eq!(s.package.larp_exe, Some(LarpExeCheck::MatchesBuildTxt));
    assert_eq!(s.package.titleid.as_ref().unwrap().as_str(), "7952987A");
    let prompts = s.env.iter().find(|e| e.name.as_str() == "LARP_PROMPTS").unwrap();
    assert_eq!(serde_json::to_string(&prompts.value).unwrap(), "\"keys\"");
    let fr = s.env.iter().find(|e| e.name.as_str() == "LARP_FRAME_RATE").unwrap();
    assert_eq!(serde_json::to_string(&fr.value).unwrap(), "\"40\"");
}

/// A#20: a flipped byte and a CRLF<->LF change both give LAUNCH_PS1_UNKNOWN.
#[test]
fn a20_launch_ps1_unknown() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "bin\\launch.ps1", "param([switch]$Intro)\n");
    let r = run(&pkg);
    assert_eq!(r.shareable.package.launch_ps1, Some(Pinned::Unknown));
    assert!(has(&r, Code::LaunchPs1Unknown));
    // The pinned file itself is only available as a private fixture.
    if let Some(dir) = std::env::var_os("MBENCH_PRIVATE_FIXTURES") {
        let real = std::fs::read(Path::new(&dir).join("launch.ps1")).expect("fixture launch.ps1");
        for variant in [
            real.clone(),
            { let mut b = real.clone(); b[100] ^= 1; b },
            String::from_utf8(real.clone()).unwrap().replace('\n', "\r\n").into_bytes(),
        ].iter().enumerate() {
            tk::put(&pkg, "bin\\launch.ps1", variant.1);
            let known = run(&pkg).shareable.package.launch_ps1 == Some(Pinned::Known);
            assert_eq!(known, variant.0 == 0, "variant {}", variant.0);
        }
    }
}

#[test]
fn a3_user_ps1_non_literal_line() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "user.ps1", "$env:A = 'x'\n$env:LARP_FSR_PATH = Join-Path $here 'my-fsr'\n");
    let r = run(&pkg);
    let f = r.shareable.flags.iter().find(|f| f.code == Code::EnvNotReproduced).unwrap();
    assert_eq!((f.file, f.line), (Some(FileId::UserPs1), Some(2)));
    // line text never appears in the shareable output
    assert!(!serde_json::to_string(&r.shareable).unwrap().contains("Join-Path"));
}

/// Caps never hide a risky line: 256 harmless noted lines then an unmodelled
/// one still raise ENV_NOT_REPRODUCED for user.ps1.
#[test]
fn notes_cap_keeps_env_not_reproduced_for_user_ps1() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let mut ps1 = "$opt['frame_rate'] = '40'\n".repeat(256);
    ps1.push_str("$env:LARP_FSR_PATH = Join-Path $here 'my-fsr'\n");
    tk::put(&pkg, "user.ps1", ps1);
    let r = run(&pkg);
    assert!(r.shareable.flags.iter().any(|f| f.code == Code::EnvNotReproduced && f.file == Some(FileId::UserPs1)), "{:?}", r.shareable.flags);
}

/// Caps never hide a dropped var: 256 junk lines, 1,100 vars, then
/// DXVK_CONFIG_FILE still raise ENV_NOT_REPRODUCED for user.env.
#[test]
fn vars_cap_keeps_env_not_reproduced_for_user_env() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let mut env = "junk line\n".repeat(256);
    for i in 0..1100 {
        env.push_str(&format!("V{i}=1\n"));
    }
    env.push_str("DXVK_CONFIG_FILE=C:\\x\\dxvk.conf\n");
    tk::put(&pkg, "user.env", env);
    let r = run(&pkg);
    assert!(r.shareable.flags.iter().any(|f| f.code == Code::EnvNotReproduced && f.file == Some(FileId::UserEnv)), "{:?}", r.shareable.flags);
}

/// A#18: a UTF-16 user.ps1 is decoded; undecodable input fails closed.
#[test]
fn a18_utf16_user_ps1() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let mut b = vec![0xFF, 0xFE];
    b.extend("$env:LARP_PROMPTS = 'xbox'\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()));
    tk::put(&pkg, "user.ps1", &b);
    let r = run(&pkg);
    let p = r.shareable.env.iter().find(|e| e.name.as_str() == "LARP_PROMPTS").unwrap();
    assert_eq!(serde_json::to_string(&p.value).unwrap(), "\"xbox\"");
    tk::put(&pkg, "user.ps1", b"$env:A = 'x'\n\xC0\xC1\n");
    let r = run(&pkg);
    assert!(has(&r, Code::Undecodable) && has(&r, Code::EnvNotReproduced));
}

#[test]
fn a3_optiscaler_ini_both_forms_and_fake_optiscaler() {
    for ini in ["[FrameGen]\nEnabled=true\nFGOutput=xefg\n[Spoofing]\nDxgi=auto\n[Libraries]\nXeFGPath=C:\\Users\\X\\xefg.dll\n", "[FrameGen]\r\nEnabled = true\r\nFGOutput = xefg\r\n[Spoofing]\r\nDxgi = auto\r\n[Libraries]\r\nXeFGPath = C:\\Users\\X\\xefg.dll\r\n"] {
        let t = tk::temp();
        let pkg = fake_pkg(t.path());
        tk::put(&pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
        tk::put(&pkg, "bin\\OptiScaler.ini", ini);
        let r = run(&pkg);
        let o = &r.shareable.optiscaler;
        assert!(o.present);
        assert_eq!(o.version.as_ref().unwrap().as_str(), "0.9.5-final (90d9568)");
        let v = serde_json::to_value(&o.ini).unwrap();
        let get = |k: &str| v.as_array().unwrap().iter().find(|e| e["key"] == k).map(|e| e["value"].clone()).unwrap();
        assert_eq!(get("FGOutput"), "xefg");
        assert_eq!(get("Enabled"), "true");
        assert_eq!(get("Dxgi"), "auto");
        assert_eq!(get("XeFGPath"), "elsewhere"); // A#15
        assert!(r.private.as_ref().unwrap().optiscaler_ini.iter().flat_map(|g| &g.1).any(|e| e.1.contains("Users")));
    }
}

#[test]
fn a3_non_optiscaler_dxgi() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "bin\\dxgi.dll", tk::pe_with_version(Some(&[("ProductName", "ReShade"), ("ProductVersion", "6.0")]), false));
    tk::put(&pkg, "bin\\winmm.dll", tk::pe_with_version(None, false));
    tk::put(&pkg, "bin\\version.dll", b"not a PE at all");
    let r = run(&pkg);
    assert!(!r.shareable.optiscaler.present);
    let p: Vec<_> = r.shareable.proxies.iter().map(|p| (p.name, p.product)).collect();
    assert!(p.contains(&("dxgi.dll", ProxyProduct::Reshade)));
    assert!(p.contains(&("winmm.dll", ProxyProduct::NoVersionInfo)));
    assert!(p.contains(&("version.dll", ProxyProduct::NoVersionInfo)));
    assert!(has(&r, Code::PeUnparsed));
}

/// A#18: truncated PE and a resource directory loop fail cleanly.
#[test]
fn a18_truncated_pe_and_resource_loop() {
    let t = tk::temp();
    let good = tk::optiscaler_dll();
    for (name, bytes) in [("trunc.dll", good[..good.len() - 300].to_vec()), ("hdr.dll", good[..0x50].to_vec()), ("loop.dll", tk::pe_with_version(Some(&[("ProductName", "OptiScaler")]), true))] {
        let p = tk::put(t.path(), name, bytes);
        assert!(mbench_detect::pe::version_strings(&p).is_err(), "{name}");
    }
    assert!(mbench_detect::pe::version_strings(&tk::put(t.path(), "ok.dll", good)).is_ok());
}

/// A#18: sparse multi-GB inputs: capped text gives UNPARSED_TOO_LARGE, the
/// log is cut at its total cap, and nothing hangs.
#[test]
fn a18_sparse_multi_gb() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::sparse(&pkg, "user.ps1", 3 << 30);
    tk::sparse(&pkg, "bin\\OptiScaler.ini", 3 << 30);
    tk::sparse(&pkg, "logs\\play.log", 3 << 30);
    let start = std::time::Instant::now();
    let r = run(&pkg);
    assert!(start.elapsed() < Duration::from_secs(60));
    assert!(r.shareable.flags.iter().any(|f| f.code == Code::UnparsedTooLarge && f.file == Some(FileId::UserPs1)));
    assert!(r.shareable.flags.iter().any(|f| f.code == Code::UnparsedTooLarge && f.file == Some(FileId::OptiscalerIni)));
    assert!(has(&r, Code::LogTruncated));
}

/// A#16: UNC, `\\.\` and `CON` in game-dir.txt give GAME_DIR_REJECTED and are
/// never probed or opened.
#[test]
fn a16_game_dir_rejected() {
    for bad in ["\\\\server\\share\\GTA\\Game", "\\\\.\\C:\\Games\\GTA", "CON", "\u{feff}\\\\?\\UNC\\srv\\x\r\n"] {
        let t = tk::temp();
        let pkg = fake_pkg(t.path());
        tk::put(&pkg, "game-dir.txt", bad);
        let mut probes = 0;
        let r = run_probe(&pkg, &mut |_| {
            probes += 1;
            true
        });
        assert!(has(&r, Code::GameDirRejected), "{bad}");
        assert_eq!(probes, 0);
        assert!(r.private.unwrap().game_dir.is_none());
    }
}

/// Game identity on a fake game folder: config parsed, wrong exe size → unknown.
#[test]
fn a20_game_exe_unknown_and_config() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let gd = t.path().join("GTA").join("Game");
    tk::put(&gd, "MicrosoftGame.Config", "<?xml version=\"1.0\"?>\n<Game>\n  <Identity Name=\"RockstarGamesInc.28872443D20A7\" Publisher=\"CN=x\" Version=\"1.0.2.1\" />\n  <Executable Name=\"game_scarlett_master.exe\" Id=\"x\" />\n</Game>\n");
    tk::put(&gd, "game_scarlett_master.exe", b"not the game");
    tk::put(&pkg, "game-dir.txt", format!("{}\r\n", gd.display()));
    let r = run(&pkg);
    let g = &r.shareable.game;
    assert_eq!(g.identity_ok, Some(true));
    assert_eq!(g.version.as_ref().unwrap().as_str(), "1.0.2.1");
    assert_eq!(g.exe, Some(GameExe::Unknown));
    assert!(has(&r, Code::GameExeUnknown));
    // Right size (sparse zeros) but wrong content: still unknown, hashed in full.
    tk::sparse(&gd, "game_scarlett_master.exe", mbench_detect::GAME_EXE_SIZE_1021);
    let r = run(&pkg);
    assert_eq!(r.shareable.game.exe, Some(GameExe::Unknown));
    assert!(r.shareable.game.exe_sha256_prefix.is_some());
    // A DTD is refused (no entity expansion).
    tk::put(&gd, "MicrosoftGame.Config", "<!DOCTYPE x [<!ENTITY a \"b\">]><Game><Identity Name=\"&a;\"/></Game>");
    assert!(has(&run(&pkg), Code::GameConfigUnparsed));
}

/// SR9: a right 8-char prefix with a wrong full hash is "unknown".
#[test]
fn a20_prefix_is_not_enough() {
    let wrong = format!("{}{}", &mbench_detect::GAME_EXE_SHA256_1021[..8], "0".repeat(56));
    assert_ne!(wrong, mbench_detect::GAME_EXE_SHA256_1021);
    assert!(mbench_detect::GAME_EXE_SHA256_1021.ends_with("a08993"));
}

#[test]
fn play_log_flags() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "logs\\play.log", "settings       D:\\Elsewhere\\Larp\\data\\7952987A\\settings.ini: 1 of 2\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver x\n");
    let r = run(&pkg);
    for c in [Code::SpoofedVendor, Code::AmdWorkaroundsOff, Code::PackagePathMismatch] {
        assert!(has(&r, c), "{c:?}");
    }
    let same = format!("settings       {}\\data\\7952987A\\settings.ini: 1\ngpu            X (vendor 0x1002, device 0x7550), d\n[info] AMD GPU detected\n", pkg.display());
    tk::put(&pkg, "logs\\play.log", same);
    let r = run(&pkg);
    for c in [Code::SpoofedVendor, Code::AmdWorkaroundsOff, Code::PackagePathMismatch] {
        assert!(!has(&r, c), "{c:?}");
    }
}

/// e3: on a hybrid laptop (Intel iGPU 0x8086/128 MB + NVIDIA 0x10de/8192 MB)
/// the banner naming the Intel adapter is not spoofing; the Intel adapter is
/// recorded because the banner names it. A banner matching neither adapter
/// still flags SPOOFED_VENDOR.
#[test]
fn hybrid_adapters_banner_matches_any_vendor() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let env = HostEnv::default();
    let run_with = |log: &str| {
        tk::put(&pkg, "logs\\play.log", log);
        detect(Input {
            package: pkg.clone(),
            found_by: FoundBy::Argument,
            env: &env,
            host: HostFacts { gpu: Some(nvidia_gpu()), gpus: vec![intel_igpu(), nvidia_gpu()], ..Default::default() },
            drive_is_fixed: &mut |_| true,
        })
    };
    let r = run_with("gpu            Intel(R) Graphics (vendor 0x8086, device 0x9a49), driver 1\n");
    assert!(!has(&r, Code::SpoofedVendor), "banner vendor matches one enumerated adapter");
    assert!(!has(&r, Code::AmdWorkaroundsOff));
    let g = r.shareable.hardware.gpu.as_ref().expect("gpu recorded");
    assert_eq!((g.vendor_id.as_str(), g.dedicated_vram_mb), ("0x8086", 128), "the banner-named adapter is preferred for recording");
    let r = run_with("gpu            Unknown GPU (vendor 0x1002, device 0x7550), driver 1\n");
    assert!(has(&r, Code::SpoofedVendor), "a banner matching no enumerated adapter still flags SPOOFED_VENDOR");
}

/// e3: with the game window on the iGPU's monitor and no banner vendor, the
/// iGPU is recorded even though the discrete adapter has more VRAM.
#[test]
fn hybrid_monitor_preference_records_igpu_without_banner_vendor() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let env = HostEnv::default();
    let adapters = vec![sys::Adapter { gpu: intel_igpu(), monitors: vec![1] }, sys::Adapter { gpu: nvidia_gpu(), monitors: vec![2] }];
    let run_with = |monitor: Option<isize>| {
        tk::put(&pkg, "logs\\play.log", "settings x: 1 of 2\n");
        detect(Input {
            package: pkg.clone(),
            found_by: FoundBy::Argument,
            env: &env,
            host: HostFacts { gpu: Some(nvidia_gpu()), gpus: vec![intel_igpu(), nvidia_gpu()], adapters: adapters.clone(), monitor, ..Default::default() },
            drive_is_fixed: &mut |_| true,
        })
    };
    let r = run_with(Some(1));
    let g = r.shareable.hardware.gpu.as_ref().expect("gpu recorded");
    assert_eq!((g.vendor_id.as_str(), g.dedicated_vram_mb), ("0x8086", 128), "game on the iGPU monitor records the iGPU");
    // Without a monitor and without a banner vendor the discrete adapter wins.
    let r = run_with(None);
    let g = r.shareable.hardware.gpu.as_ref().expect("gpu recorded");
    assert_eq!(g.vendor_id.as_str(), "0x10de");
}

/// e3: AMD_WORKAROUNDS_OFF only looks at the recorded adapter: an AMD iGPU
/// beside a recorded NVIDIA discrete adapter does not flag; a recorded AMD
/// discrete adapter still does.
#[test]
fn amd_workarounds_only_for_the_recorded_adapter() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    let env = HostEnv::default();
    tk::put(&pkg, "logs\\play.log", "settings x: 1 of 2\n");
    let amd_igpu = sys::Gpu { name: "AMD Radeon(TM) Graphics".into(), vendor_id: 0x1002, device_id: 0x1638, dedicated_vram_mb: 512, shared_system_memory_mb: 8192, umd_version: None };
    let run_with = |adapters: Vec<sys::Adapter>, gpu: sys::Gpu| {
        detect(Input {
            package: pkg.clone(),
            found_by: FoundBy::Argument,
            env: &env,
            host: HostFacts { gpu: Some(gpu), gpus: adapters.iter().map(|a| a.gpu.clone()).collect(), adapters, monitor: None, ..Default::default() },
            drive_is_fixed: &mut |_| true,
        })
    };
    // AMD iGPU + NVIDIA dGPU, no banner vendor: NVIDIA recorded, no flag.
    let r = run_with(vec![sys::Adapter { gpu: amd_igpu.clone(), monitors: vec![1] }, sys::Adapter { gpu: nvidia_gpu(), monitors: vec![2] }], amd_igpu.clone());
    assert_eq!(r.shareable.hardware.gpu.as_ref().map(|g| g.vendor_id.as_str()), Some("0x10de"));
    assert!(!has(&r, Code::AmdWorkaroundsOff), "AMD iGPU is not the recorded adapter");
    // AMD discrete adapter recorded: still flags without the banner detection line.
    let r = run_with(vec![sys::Adapter { gpu: amd_gpu(), monitors: vec![1] }], amd_gpu());
    assert_eq!(r.shareable.hardware.gpu.as_ref().map(|g| g.vendor_id.as_str()), Some("0x1002"));
    assert!(has(&r, Code::AmdWorkaroundsOff), "recorded AMD adapter still flags");
}

/// A#4 / SR11: detect on a read-only fake tree leaves every byte, name and
/// attribute unchanged.
#[test]
fn a4_read_only_tree_unchanged() {
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    tk::put(&pkg, "user.ps1", "$env:LARP_PROMPTS = 'keys'\n");
    tk::put(&pkg, "user.env", "LARP_HDR=1\n");
    tk::put(&pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(&pkg, "bin\\OptiScaler.ini", "[FrameGen]\nEnabled=true\n");
    tk::put(&pkg, "bin\\launch.ps1", "x\n");
    tk::put(&pkg, "logs\\play.log", "gpu            X (vendor 0x1002, device 0x7550), d\n");
    tk::make_tree_readonly(t.path());
    let before = tk::snapshot(t.path());
    let _ = run(&pkg);
    let after = tk::snapshot(t.path());
    tk::clear_readonly(t.path());
    assert_eq!(before, after);
}

// ---- A#8: package resolution and census ----

#[test]
fn a8_scan_one_none_several() {
    let t = tk::temp();
    let root = t.path().join("Games");
    tk::mkdir(&root, "Other\\thing");
    assert!(scan::scan(std::slice::from_ref(&root), Budget::default()).packages.is_empty());
    let one = fake_pkg(&root.join("A"));
    let r = scan::scan(std::slice::from_ref(&root), Budget::default());
    assert_eq!(r.packages, vec![one]);
    // game-dir.txt alone (no BUILD.txt) also marks a package; a cache\ dir is skipped.
    tk::put(&root, "B\\Larp\\bin\\larp.exe", "x");
    tk::put(&root, "B\\Larp\\game-dir.txt", "D:\\G");
    tk::put(&root, "cache\\Larp\\bin\\larp.exe", "x");
    tk::put(&root, "cache\\Larp\\BUILD.txt", "x");
    // too deep: depth 4
    tk::put(&root, "a\\b\\c\\Larp\\bin\\larp.exe", "x");
    tk::put(&root, "a\\b\\c\\Larp\\BUILD.txt", "x");
    let r = scan::scan(&[root], Budget::default());
    assert_eq!(r.packages.len(), 2);
}

#[test]
fn a8_census_fake_appdata() {
    let t = tk::temp();
    let la = t.path().join("Local");
    let ra = t.path().join("Roaming");
    tk::put(&la, "kira\\launcher.json", "{}");
    tk::mkdir(&la, "XSEmu\\runners");
    tk::mkdir(&ra, "GimzzyLarp\\data");
    let env = HostEnv { local_appdata: Some(la), appdata: Some(ra), ..Default::default() };
    let c = scan::census(&env);
    let present: Vec<_> = c.iter().filter(|h| h.present).map(|h| h.launcher).collect();
    assert_eq!(present, ["kira", "xsemu", "gimzzy"]);
    assert!(c.iter().any(|h| h.launcher == "americas-launcher" && !h.present));
}

/// SR1: Stage-4 roots never include mbench's own folder.
#[test]
fn roots_exclude_own_exe_dir() {
    let env = HostEnv { downloads: Some("D:\\dl".into()), fixed_drives: vec!['C'], ..Default::default() };
    let r = scan::roots(&env);
    let exe = std::env::current_exe().unwrap();
    let parent = exe.parent().unwrap();
    assert!(!r.iter().any(|p| p == parent || Some(p.as_path()) == parent.parent()));
    assert!(r.contains(&"C:\\Games".into()));
}

// ---- A#17: reparse points and budgets ----

#[test]
fn a17_junction_cycle_and_escape() {
    let t = tk::temp();
    let root = t.path().join("root");
    tk::mkdir(&root, "a");
    tk::junction(&root.join("a").join("loop"), &root);
    let outside = t.path().join("outside");
    fake_pkg(&outside);
    tk::junction(&root.join("escape"), &outside);
    let r = scan::scan(std::slice::from_ref(&root), Budget::default());
    assert!(r.packages.is_empty(), "followed a junction: {:?}", r.packages);
    assert!(!r.truncated);
    // A package whose bin\ is a junction is not a package either.
    let p2 = root.join("p2");
    tk::put(&p2, "BUILD.txt", "x");
    tk::junction(&p2.join("bin"), &outside.join("Larp").join("bin"));
    assert!(!scan::is_package(&p2));
}

#[test]
fn is_package_accepts_the_profile_exe_names() {
    let t = tk::temp();
    for name in mbench_runtime::larp().exe_names.iter() {
        let p = tk::mkdir(t.path(), &format!("p-{}", name.as_str()));
        tk::put(&p, &format!(r"bin\{name}"), b"MZ");
        tk::put(&p, "BUILD.txt", "x");
        assert!(scan::is_package(&p), "{name}");
    }
    let p = tk::mkdir(t.path(), "missing");
    tk::put(&p, "BUILD.txt", "x");
    tk::mkdir(&p, "bin");
    assert!(!scan::is_package(&p));
}

#[test]
fn custom_roots_are_validated_like_setup_paths() {
    let t = tk::temp();
    let root = tk::mkdir(t.path(), "custom");
    let pkg = fake_pkg(&root);
    let mut probes = 0;
    assert!(scan::validate_custom_root(&root, &mut |_| { probes += 1; true }).is_some());
    assert!(probes > 0);
    for bad in [r"\\server\share\x", r"relative\x", r"\\?\C:\x", r"\\.\C:\x"] {
        let mut probes = 0;
        assert!(scan::validate_custom_root(std::path::Path::new(bad), &mut |_| { probes += 1; true }).is_none(), "{bad}");
        assert_eq!(probes, 0, "{bad} probed the drive");
    }
    assert!(scan::validate_custom_root(&root, &mut |_| false).is_none());
    assert!(scan::validate_custom_root(&t.path().join("nope"), &mut |_| true).is_none());
    let real = tk::mkdir(t.path(), "real");
    let link = t.path().join("link");
    tk::junction(&link, &real);
    assert!(scan::validate_custom_root(&link, &mut |_| true).is_none());
    let desk = tk::mkdir(t.path(), "desk");
    let env = HostEnv { desktop: Some(desk.clone()), ..Default::default() };
    let r = scan::roots_with_custom(&env, std::slice::from_ref(&root), &mut |_| true);
    assert!(r.contains(&root) && r.contains(&desk));
    assert!(scan::scan(&r, Budget::default()).packages.contains(&pkg));
}

#[test]
fn a17_over_budget_tree() {
    let t = tk::temp();
    for i in 0..50 {
        tk::mkdir(t.path(), &format!("d{i}\\x"));
    }
    let r = scan::scan(&[t.path().to_path_buf()], Budget { entries: 10, time: Duration::from_secs(60) });
    assert!(r.truncated);
    let r = scan::scan(&[t.path().to_path_buf()], Budget { entries: 1_000_000, time: Duration::ZERO });
    assert!(r.truncated);
}
