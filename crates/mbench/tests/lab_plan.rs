// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench lab plan` through the real binary, on fake trees only (R3-8):
//! zero writes with both root forms (4'), exit codes, shareable output without
//! paths (9') and the optional read-only real-package check.

#[path = "../../mbench-lab/tests/common/mod.rs"]
mod common;

use common::*;
use mbench_testkit as tk;
use std::path::Path;
use std::process::{Command, Output};

fn exe() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

/// Run `mbench lab plan` with `%LOCALAPPDATA%` set to the fake folder (child process env only).
fn lab(f: &Fake, extra: &[&str]) -> Output {
    Command::new(exe()).env("LOCALAPPDATA", &f.la).args(["lab", "plan", "--package"]).arg(&f.pkg).args(extra).output().unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// 4': nothing the plan reads is written, with an explicit and with the default root.
#[test]
fn zero_writes_both_root_forms() {
    let f = fake("cd23ba3");
    let before = (listing(&f.pkg), listing(&f.la), listing(f.root()));
    let r = f.lab_root();
    let explicit = lab(&f, &["--lab-root", r.to_str().unwrap(), "--json"]);
    assert_eq!(explicit.status.code(), Some(0), "{}", String::from_utf8_lossy(&explicit.stderr));
    let default = lab(&f, &["--json"]);
    assert_eq!(default.status.code(), Some(0), "{}", String::from_utf8_lossy(&default.stderr));
    let after = (listing(&f.pkg), listing(&f.la), listing(f.root()));
    assert_eq!(before.0, after.0, "package");
    assert_eq!(before.1, after.1, "fake %LOCALAPPDATA%");
    assert_eq!(before.2, after.2, "lab-root parent");
    assert!(!r.exists() && !f.la.join("mbench").exists());
    // Both runs plan the same thing (R differs only as a placeholder).
    let (a, b): (serde_json::Value, serde_json::Value) = (serde_json::from_str(&text(&explicit)).unwrap(), serde_json::from_str(&text(&default)).unwrap());
    let mask = |mut v: serde_json::Value| {
        // live-disk fields differ between runs
        v["disk"]["free_bytes"] = serde_json::Value::Null;
        v["disk"]["verdict"] = serde_json::Value::Null;
        v
    };
    assert_eq!(mask(a), mask(b));
    // The root parent snapshot also covers logs\ (play.log is part of the package listing).
    assert!(before.0.iter().any(|l| l.starts_with("logs\\play.log|")));
}

/// S4-12: `--dstorage cold`, default output without absolute paths, `--include-private` with them.
#[test]
fn cold_and_private_modes() {
    let f = fake("cd23ba3");
    let r = f.lab_root();
    let r = r.to_str().unwrap();
    let cold = lab(&f, &["--lab-root", r, "--json", "--dstorage", "cold"]);
    let v: serde_json::Value = serde_json::from_str(&text(&cold)).unwrap();
    assert_eq!(v["dstorage_policy"], "cold");
    let names: Vec<String> = ops(&v).into_iter().map(|o| o.0).collect();
    assert!(!names.iter().any(|n| n == "SNAPSHOT_SEED" || n == "RESTORE"));
    let pkg = f.pkg.to_string_lossy().to_lowercase();
    for json in [true, false] {
        let mut a = vec!["--lab-root", r];
        if json {
            a.push("--json");
        }
        let plain = text(&lab(&f, &a)).to_lowercase().replace("\\\\", "\\");
        assert!(!plain.contains(&pkg) && !plain.contains(&r.to_lowercase()) && !plain.contains(&f.la.to_string_lossy().to_lowercase()), "default output holds no absolute path");
        a.push("--include-private");
        let private = text(&lab(&f, &a)).to_lowercase().replace("\\\\", "\\");
        assert!(private.contains(&pkg) && private.contains(&r.to_lowercase()), "--include-private adds them");
    }
}

/// Exit codes through the binary: 2 no package, 3 refused root and seed, 5 disk (the fake provider is in-process).
#[test]
fn exit_codes() {
    let f = fake("cd23ba3");
    let o = Command::new(exe()).env("LOCALAPPDATA", &f.la).args(["lab", "plan", "--package"]).arg(f.root().join("none")).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    let larp = f.root().join("larp-lab");
    let o = lab(&f, &["--lab-root", larp.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stderr).contains("LAB_ROOT_HAS_LARP") && o.stdout.is_empty());
    assert!(!larp.exists());
    assert_eq!(Command::new(exe()).args(["lab", "plan", "--bogus"]).output().unwrap().status.code(), Some(2));
}

/// 9': the self-test passes on default human and JSON output for a fake tree under the temp dir.
#[test]
fn privacy_on_fake_tree() {
    let f = fake("cd23ba3");
    let root = f.lab_root();
    for extra in [vec![], vec!["--json"]] {
        let mut a = vec!["--lab-root", root.to_str().unwrap()];
        a.extend(extra);
        let o = lab(&f, &a);
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let t = text(&o).to_lowercase();
        for p in [f.root(), &f.la, &f.pkg] {
            assert!(!t.replace("\\\\", "\\").contains(&p.to_string_lossy().to_lowercase()));
        }
        assert!(!t.contains("c:\\users") && !t.contains("c:\\\\users"));
    }
}

fn read_only_listing(root: &Path) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    tk::walk(root)
        .into_iter()
        .filter_map(|p| {
            let m = std::fs::symlink_metadata(&p).ok()?;
            let secs = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
            Some(format!("{}|{}|{:?}|{}", p.strip_prefix(root).unwrap().display(), m.len(), secs, m.file_attributes()))
        })
        .collect()
}

/// Optional (R3-8, R3-7): only when `MBENCH_REAL_PACKAGE` is set; read only on the pinned rc.3 install.
#[test]
fn optional_real_package_read_only() {
    let Some(real) = std::env::var_os("MBENCH_REAL_PACKAGE") else {
        eprintln!("skipped: MBENCH_REAL_PACKAGE is not set");
        return;
    };
    let real = std::path::PathBuf::from(real);
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "localappdata");
    let root = t.path().join("lbench-lab-test");
    let pinned = ["BUILD.txt", "user.ps1", "options.ini", "game-dir.txt"];
    let hashes = |r: &Path| -> Vec<(String, Option<String>)> {
        let mut v: Vec<(String, Option<String>)> = tk::walk(&r.join("bin")).into_iter().filter(|p| p.is_file()).map(|p| (p.display().to_string(), mbench_detect::fsread::sha256_file(&p, None).ok().map(|x| x.0))).collect();
        v.extend(pinned.iter().map(|n| (n.to_string(), mbench_detect::fsread::sha256_file(&r.join(n), None).ok().map(|x| x.0))));
        v
    };
    // The before/after comparison is only meaningful while no larp.exe runs in the package
    // (a running game rewrites logs and OptiScaler.ini); otherwise it is skipped with a note.
    let running = Command::new("tasklist").args(["/FI", "IMAGENAME eq larp.exe", "/NH"]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("larp.exe"));
    if running {
        eprintln!("note: larp.exe is running; the before/after package comparison is skipped");
    }
    let (l0, h0) = if running { (vec![], vec![]) } else { (read_only_listing(&real), hashes(&real)) };
    let run = |extra: &[&str]| Command::new(exe()).env("LOCALAPPDATA", &la).args(["lab", "plan", "--package"]).arg(&real).arg("--lab-root").arg(&root).args(extra).output().unwrap();
    let json = run(&["--json"]);
    let human = run(&[]);
    // The real install has story saves (SARC0015 etc.): the plan must be printed.
    let code = json.status.code();
    assert_eq!(code, human.status.code());
    assert_eq!(code, Some(0), "{}", String::from_utf8_lossy(&json.stderr));
    if !running {
        assert_eq!(l0, read_only_listing(&real), "package listing");
        assert_eq!(h0, hashes(&real), "package hashes");
    }
    assert!(!root.exists() && read_only_listing(&la).is_empty());
    // The identity: the commit comes from `detect` (read only); the rule from the plan when it was made.
    let want = std::env::var("MBENCH_REAL_PACKAGE_COMMIT").unwrap_or_else(|_| "d61fde2".into());
    let d = Command::new(exe()).args(["detect", "--json", "--package"]).arg(&real).output().unwrap();
    let d: serde_json::Value = serde_json::from_slice(&d.stdout).unwrap();
    assert!(d["shareable"]["package"]["commit"].as_str().unwrap().starts_with(&want), "{}", d["shareable"]["package"]["commit"]);
    let v: serde_json::Value = serde_json::from_str(&text(&json)).unwrap();
    assert!(v["identity"]["package_commit"].as_str().unwrap().starts_with(&want));
    assert_eq!(v["rule_version"], "rc.1");
    assert!(v["flags"].as_array().unwrap().iter().any(|f| f["code"] == "MANIFEST_RULE_ASSUMED"));
    // Privacy self-test passed on both when a plan was printed; nothing absolute in the output.
    for o in [&json, &human] {
        let t = text(o).to_lowercase().replace("\\\\", "\\");
        assert!(!t.contains(&real.to_string_lossy().to_lowercase()) && !t.contains("c:\\users"));
    }
}

/// V1-P A3 (named `lab plan` change): `d3dcompiler_47.dll` is a proxy slot,
/// so a planted `bin\d3dcompiler_47.dll` or top-level one is excluded as
/// `FOREIGN_PROXY` and never copied into the slot.
#[test]
fn v1p_d3dcompiler_47_is_foreign_proxy() {
    let f = fake("cd23ba3");
    tk::put(&f.pkg, "bin/d3dcompiler_47.dll", b"fake compiler dll");
    tk::put(&f.pkg, "d3dcompiler_47.dll", b"fake compiler dll");
    let r = f.lab_root();
    let o = lab(&f, &["--lab-root", r.to_str().unwrap(), "--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_str(&text(&o)).unwrap();
    let ex: Vec<(String, String)> = v["excluded"].as_array().unwrap().iter().map(|e| (e["path"].as_str().unwrap().to_string(), e["reason"].as_str().unwrap().to_string())).collect();
    for p in ["package:bin\\d3dcompiler_47.dll", "package:d3dcompiler_47.dll"] {
        assert!(ex.contains(&(p.to_string(), "FOREIGN_PROXY".to_string())), "{p}: {ex:?}");
    }
    assert!(!ops(&v).iter().any(|o| o.0 == "COPY" && o.1.to_lowercase().contains("d3dcompiler_47")));
}
