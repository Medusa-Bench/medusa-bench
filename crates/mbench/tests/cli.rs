// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI-level tests: import table allowlist (A#7, A#11, A#21), planted DLLs
//! (A#7, A#12), package resolution exit codes (A#8), share-safe default
//! output (A#5, A#13).

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn fetch_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench-fetch"))
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn fake_pkg(root: &Path) -> PathBuf {
    let pkg = root.join("Larp");
    tk::put(&pkg, "bin\\larp.exe", "x");
    tk::put(&pkg, "BUILD.txt", "LarpCity v9.9.9 - Windows AMD (FULL)\n");
    tk::put(&pkg, "user.ps1", "$env:LARP_PROMPTS = 'keys'\n");
    pkg
}

/// KnownDLLs of this PC, read from the registry (reg.exe, read-only query).
fn known_dlls() -> Vec<String> {
    let out = Command::new("reg")
        .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\KnownDLLs"])
        .output()
        .expect("reg query");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().last())
        .filter(|v| v.to_lowercase().ends_with(".dll"))
        .map(|v| v.to_lowercase())
        .collect()
}

/// Import exceptions justified in DEPENDENCIES.md (`- import: name.dll: reason`).
fn justified() -> Vec<String> {
    let t = std::fs::read_to_string(workspace().join("DEPENDENCIES.md")).expect("DEPENDENCIES.md");
    t.lines().filter_map(|l| l.trim().strip_prefix("- import: ")).filter_map(|l| l.split(':').next()).map(|s| s.trim().trim_matches('`').to_lowercase()).collect()
}

/// S5-26 / §3.3 h: wintrust, crypt32 and tdh are loaded at run time from
/// System32 only, never imported.
const BANNED: &[&str] = &["dxgi.dll", "d3d12.dll", "ws2_32.dll", "winhttp.dll", "wininet.dll", "vcruntime140.dll", "version.dll", "winmm.dll", "wintrust.dll", "crypt32.dll", "tdh.dll"];

fn check_imports(path: &Path) -> Vec<String> {
    let b = std::fs::read(path).unwrap();
    let dlls: Vec<String> = mbench_detect::pe::import_dlls(&b).expect("parse imports").into_iter().map(|d| d.to_lowercase()).collect();
    let known = known_dlls();
    assert!(known.contains(&"kernel32.dll".to_string()), "KnownDLLs not read");
    let extra = justified();
    for d in &dlls {
        assert!(!BANNED.contains(&d.as_str()), "{} imports banned {d}", path.display());
        let ok = known.contains(d)
            || ["ntdll.dll", "kernel32.dll", "kernelbase.dll"].contains(&d.as_str())
            || d.starts_with("api-ms-win-")
            || d.starts_with("ext-ms-")
            || extra.contains(d);
        assert!(ok, "{} imports {d}: not KnownDLL / allowlisted / justified", path.display());
    }
    dlls
}

/// A#7 / A#11 / A#21: the import table is an allowlist; never dxgi/d3d12 or networking.
#[test]
fn a11_import_table_allowlist() {
    let dlls = check_imports(&exe());
    assert!(dlls.iter().any(|d| d == "kernel32.dll"));
    let release = workspace().join("target").join("release").join("mbench.exe");
    if release.exists() {
        check_imports(&release);
    }
}

/// RB12: `mbench-fetch.exe` loads winhttp.dll at run time from System32 only,
/// so its import table has no network DLLs and nothing outside the allowlist.
#[test]
fn a11_fetch_import_table_has_no_network_dlls() {
    for path in [fetch_exe(), workspace().join("target").join("release").join("mbench-fetch.exe")] {
        if !path.exists() {
            continue;
        }
        let dlls = check_imports(&path);
        for banned in ["winhttp.dll", "wininet.dll", "ws2_32.dll"] {
            assert!(!dlls.iter().any(|d| d == banned), "{} imports {banned}", path.display());
        }
        assert!(dlls.iter().any(|d| d == "kernel32.dll"), "{}: no kernel32 import", path.display());
    }
}

fn build_canary() -> PathBuf {
    let target = workspace().join("target").join("canary");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let st = Command::new(cargo)
        .current_dir(workspace())
        .args(["build", "--locked", "--offline", "-q", "-p", "mbench-canary", "--target-dir"])
        .arg(&target)
        .status()
        .expect("cargo build canary");
    assert!(st.success());
    target.join("debug").join("mbench_canary.dll")
}

fn run_planted(dir: &Path, cwd: &Path, marker: &Path, pkg: &Path) -> (bool, serde_json::Value) {
    let out = Command::new(dir.join("mbench.exe"))
        .current_dir(cwd)
        .env("MBENCH_CANARY_MARKER", marker)
        .args(["detect", "--json", "--package"])
        .arg(pkg)
        .output()
        .unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.success(), v)
}

/// A#12 (+ A#7): a loadable canary named like a hijackable DLL, beside a copy
/// of mbench.exe and in the CWD, is never loaded; the real GPU is still found.
#[test]
fn a12_planted_canary_never_loads() {
    let has_gpu = mbench_detect::sys::real_gpu().is_ok();
    if !has_gpu {
        eprintln!("note: this host reports no real GPU adapter; the real-GPU assertions are skipped");
    }
    let canary = build_canary();
    let t = tk::temp();
    let pkg = fake_pkg(t.path());
    // Positive control: the canary is loadable and writes its marker.
    let ctl = t.path().join("control-marker");
    let st = Command::new("rundll32.exe").env("MBENCH_CANARY_MARKER", &ctl).arg(format!("{},Probe", canary.display())).status().unwrap();
    assert!(st.success() && ctl.exists(), "positive control failed: canary did not load");

    for name in ["dxgi.dll", "vcruntime140.dll", "version.dll", "winmm.dll", "bcryptprimitives.dll", "d3d12.dll", "dxgidebug.dll"] {
        let d = t.path().join(format!("exe-{name}"));
        let cwd = t.path().join(format!("cwd-{name}"));
        tk::mkdir(&d, "");
        tk::mkdir(&cwd, "");
        tk::copy(&exe(), &d.join("mbench.exe"));
        tk::copy(&canary, &d.join(name));
        tk::copy(&canary, &cwd.join(name));
        let marker = t.path().join(format!("marker-{name}"));
        for c in [&cwd, &d] {
            let (ok, v) = run_planted(&d, c, &marker, &pkg);
            assert!(ok, "{name}: mbench failed");
            assert!(!marker.exists(), "{name}: planted DLL was loaded");
            let gpu = &v["shareable"]["hardware"]["gpu"];
            if has_gpu {
                assert!(gpu.is_object(), "{name}: no real GPU reported");
            } else {
                assert!(v["shareable"]["hardware"].is_object(), "{name}: hardware block missing");
            }
        }
    }
    // A non-loadable dummy dxgi.dll beside the exe and in the CWD (A#7).
    let d = t.path().join("exe-junk");
    tk::put(&d, "dxgi.dll", b"not a dll");
    tk::copy(&exe(), &d.join("mbench.exe"));
    let (ok, v) = run_planted(&d, &d, &t.path().join("m"), &pkg);
    assert!(ok);
    if has_gpu {
        assert!(v["shareable"]["hardware"]["gpu"]["dedicated_vram_mb"].as_u64().unwrap() > 0);
    }
}

/// RB12: a loadable canary named winhttp.dll beside mbench-fetch.exe is never
/// loaded: winhttp.dll is not a static import and is loaded from System32 only.
#[test]
fn a11_fetch_never_loads_a_planted_winhttp() {
    let canary = build_canary();
    let t = tk::temp();
    let d = t.path().join("fetch-dir");
    tk::mkdir(&d, "");
    tk::copy(&fetch_exe(), &d.join("mbench-fetch.exe"));
    tk::copy(&canary, &d.join("winhttp.dll"));
    let marker = t.path().join("marker-fetch");
    let out = Command::new(d.join("mbench-fetch.exe"))
        .current_dir(&d)
        .env("MBENCH_CANARY_MARKER", &marker)
        .args(["--help"])
        .output()
        .unwrap();
    assert!(out.status.success(), "mbench-fetch --help failed beside a planted winhttp.dll: {}", String::from_utf8_lossy(&out.stderr));
    assert!(!marker.exists(), "planted winhttp.dll was loaded");
    assert!(String::from_utf8_lossy(&out.stdout).contains("presentmon"));
}

/// R31: the update commands are closed too: no URL or proxy override, and the
/// help lists them. These checks never touch the network.
#[test]
fn update_commands_have_no_url_override_and_help_lists_them() {
    for args in [
        vec!["update", "check", "--url", "https://example.com/latest.json"],
        vec!["update", "check", "--proxy", "x"],
        vec!["update", "download", "--url", "https://example.com/x.zip"],
        vec!["update", "download", "--current", "v9.9.9"],
    ] {
        let out = Command::new(fetch_exe()).args(&args).env("MBENCH_UPDATE_URL", "https://example.com/latest.json").output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text.lines().last().unwrap_or("");
        assert!(last.starts_with("REFUSED FETCH_USAGE: "), "{args:?}: {text}");
    }
    let help = Command::new(fetch_exe()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let h = String::from_utf8_lossy(&help.stdout);
    for needle in ["update check", "update download", "--json", "medusabench.com/downloads/latest.json", "medusa-bench-<build_tag>.zip"] {
        assert!(h.contains(needle), "help lacks {needle}");
    }
}

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(exe()).args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

/// A#8: none → exit 2, one → used, several → listed + exit 3.
#[test]
fn a8_resolution_exit_codes() {
    let t = tk::temp();
    let root = t.path().join("Games");
    tk::mkdir(&root, "nothing");
    let r = root.to_string_lossy().into_owned();
    assert_eq!(run(&["detect", "--scan-root", &r]).0, 2);
    fake_pkg(&root.join("one"));
    let (code, out, _) = run(&["detect", "--json", "--scan-root", &r]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["shareable"]["package"]["found_by"], "scan");
    assert_eq!(v["shareable"]["package"]["version"], "v9.9.9");
    fake_pkg(&root.join("two"));
    let (code, _, err) = run(&["detect", "--scan-root", &r]);
    assert_eq!(code, 3);
    assert_eq!(err.matches("Larp").count(), 2);
}

/// A#5 / SR2: default outputs carry no private data and pass the self-test
/// (the CLI exits 4 otherwise); the private block appears only on request.
#[test]
fn a5_default_output_share_safe() {
    let t = tk::temp(); // under %TEMP%, i.e. inside the user profile
    let pkg = fake_pkg(t.path());
    let p = pkg.to_string_lossy().into_owned();
    let (c1, json, _) = run(&["detect", "--json", "--package", &p]);
    let (c2, human, _) = run(&["detect", "--package", &p]);
    assert_eq!((c1, c2), (0, 0));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v.get("private").is_none());
    assert_eq!(v["schema"], "mbench-detect/1");
    let needle = mbench_core::privacy::canon(&p);
    for out in [&json, &human] {
        assert!(!mbench_core::privacy::canon(out).contains(&needle));
        assert!(!out.to_lowercase().contains("\\users\\"));
    }
    let (c3, full, _) = run(&["detect", "--json", "--include-private", "--package", &p]);
    assert_eq!(c3, 0);
    let v: serde_json::Value = serde_json::from_str(&full).unwrap();
    assert!(v["private"]["package_dir"].as_str().unwrap().contains("Larp"));
}

/// A#13: both default outputs from a real install pass the self-test.
/// Runs only when MBENCH_REAL_PACKAGE names a package (read-only use).
#[test]
fn a13_real_install_default_outputs() {
    let Some(p) = std::env::var_os("MBENCH_REAL_PACKAGE") else { return };
    let p = p.to_string_lossy().into_owned();
    for args in [vec!["detect", "--package", &p], vec!["detect", "--json", "--package", &p]] {
        let (code, _, _) = run(&args);
        assert_eq!(code, 0);
    }
}
