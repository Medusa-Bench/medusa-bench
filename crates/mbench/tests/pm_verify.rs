// SPDX-License-Identifier: GPL-3.0-or-later
//! S5a binary tests for `mbench pm verify-exe`: S5-3 (real exe, skipped when
//! `MBENCH_PRESENTMON` is unset), exit codes 2 / 3, no path in any output,
//! SEC5-9 module check, S5-25a zero writes.

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EXE: &str = "PresentMon-2.6.1-x64.exe";

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn real_exe() -> Option<PathBuf> {
    std::env::var_os("MBENCH_PRESENTMON").map(PathBuf::from)
}

fn pm(args: &[&str], presentmon: Option<&Path>) -> Output {
    let mut c = Command::new(exe());
    c.env_remove("MBENCH_PRESENTMON").args(["pm", "verify-exe"]).args(args);
    if let Some(p) = presentmon {
        c.arg("--presentmon").arg(p);
    }
    c.output().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// S5-3: the real exe verifies; version, "hash OK", "signed by Intel Corporation".
#[test]
fn s5_3_verify_exe_real() {
    let Some(p) = real_exe() else {
        eprintln!("skipped: MBENCH_PRESENTMON is not set");
        return;
    };
    let o = pm(&[], Some(&p));
    let t = text(&o);
    assert_eq!(o.status.code(), Some(0), "{t}");
    for s in ["2.6.1", "hash OK", "signed by Intel Corporation"] {
        assert!(t.contains(s), "missing {s}: {t}");
    }
    assert!(!t.to_lowercase().contains(&p.to_string_lossy().to_lowercase()), "path printed");
    // Through the environment variable as well.
    let o = Command::new(exe()).env("MBENCH_PRESENTMON", &p).args(["pm", "verify-exe", "--json"]).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["sha256"], "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a");
    assert_eq!(v["signer_o"], "Intel Corporation");
}

/// SEC5-9: after `pm verify-exe` on the real exe no network client module is
/// loaded into mbench (cryptnet.dll may be, and is flagged).
#[test]
fn sec5_9_no_network_modules_after_verify() {
    let Some(p) = real_exe() else {
        eprintln!("skipped: MBENCH_PRESENTMON is not set");
        return;
    };
    let o = pm(&["--json", "--list-modules"], Some(&p));
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let mods: Vec<String> = v["modules"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_string()).collect();
    assert!(mods.iter().any(|m| m == "wintrust.dll"), "{mods:?}");
    for bad in ["winhttp.dll", "wininet.dll", "ws2_32.dll"] {
        assert!(!mods.iter().any(|m| m == bad), "{bad} loaded: {mods:?}");
    }
    let cryptnet = mods.iter().any(|m| m == "cryptnet.dll");
    assert_eq!(v["flags"].as_array().unwrap().iter().any(|f| f == "PM_CRYPTNET_LOADED"), cryptnet);
    eprintln!("observed: cryptnet.dll loaded = {cryptnet}");
}

#[test]
fn exit_codes_and_no_path_in_output() {
    let o = pm(&[], None);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("PM_EXE_NOT_CONFIGURED"));
    let t = tk::protected_temp();
    let p = tk::put(t.path(), &format!("pm\\{EXE}"), b"MZ too small");
    let o = pm(&[], Some(&p));
    assert_eq!(o.status.code(), Some(3));
    assert!(text(&o).contains("PM_SIZE_MISMATCH"));
    assert!(!text(&o).to_lowercase().contains(&t.path().to_string_lossy().to_lowercase()));
    let o = pm(&["--json"], Some(Path::new("\\\\server\\share\\PresentMon.exe")));
    assert_eq!(o.status.code(), Some(3));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((v["ok"].as_bool(), v["code"].as_str()), (Some(false), Some("PM_PATH_REJECTED")));
    assert!(!String::from_utf8_lossy(&o.stdout).contains("server"));
    let o = pm(&[], Some(&t.path().join("missing").join(EXE)));
    assert_eq!(o.status.code(), Some(3));
    assert!(text(&o).contains("PM_EXE_NOT_FOUND"));
}

/// S5-25a: the repo tree, tools\presentmon\, a fake package and the private folders the
/// command runs with (working folder, TEMP, TMP, LOCALAPPDATA, APPDATA, USERPROFILE) are
/// byte-identical before and after `pm verify-exe`.
///
/// 0.1.6: it failed once while other tests ran at the same time and passed alone; the likely cause: the repo
/// snapshot read cargo build folders not named `target` (a `CARGO_TARGET_DIR` such as
/// `target-b` inside the repo, compiled into while it ran) and `.git` (rewritten by the `git`
/// commands of other tests). Those two are left out; the command now runs in private folders,
/// which are watched as well (before, its working folder was the crate and its temp and data
/// folders were the user's, unwatched).
#[test]
fn s5_25a_zero_writes() {
    let t = tk::temp();
    let pkg = t.path().join("Larp");
    tk::put(&pkg, "bin\\larp.exe", "x");
    tk::put(&pkg, "BUILD.txt", "LarpCity v9.9.9 - Windows AMD (FULL)\n");
    let home = tk::mkdir(t.path(), "home");
    for d in ["cwd", "temp", "local", "roaming", "profile"] {
        tk::mkdir(&home, d);
    }
    let repo_parts: Vec<PathBuf> = std::fs::read_dir(workspace()).unwrap().flatten().map(|e| e.path()).filter(|p| !is_build_or_git(p)).collect();
    let snap = || {
        let mut v = Vec::new();
        for p in &repo_parts {
            if p.is_dir() {
                v.extend(tk::snapshot(p));
            } else {
                v.push((p.clone(), Some(std::fs::read(p).unwrap()), false));
            }
        }
        if let Some(r) = real_exe() {
            v.extend(tk::snapshot(r.parent().unwrap()));
        }
        v.extend(tk::snapshot(&pkg));
        v.extend(tk::snapshot(&home));
        v
    };
    let before = snap();
    let o = pm_private(&["--json"], real_exe().as_deref(), &home);
    let o2 = pm_private(&[], Some(&pkg.join("bin").join("larp.exe")), &home);
    assert_eq!(o2.status.code(), Some(3));
    assert!(text(&o2).contains("PM_PATH_PROTECTED") || text(&o2).contains("PM_DIR_UNSAFE"), "{}", text(&o2));
    let after = snap();
    assert!(before == after, "files changed across pm verify-exe (exit {:?})", o.status.code());
}

/// `pm verify-exe` with its working folder and every per-user folder in `home`.
fn pm_private(args: &[&str], presentmon: Option<&Path>, home: &Path) -> Output {
    let mut c = Command::new(exe());
    c.env_remove("MBENCH_PRESENTMON").current_dir(home.join("cwd")).args(["pm", "verify-exe"]).args(args);
    for (k, d) in [("TEMP", "temp"), ("TMP", "temp"), ("LOCALAPPDATA", "local"), ("APPDATA", "roaming"), ("USERPROFILE", "profile")] {
        c.env(k, home.join(d));
    }
    if let Some(p) = presentmon {
        c.arg("--presentmon").arg(p);
    }
    c.output().unwrap()
}

/// A top-level cargo build folder (`target`, or any folder whose `CACHEDIR.TAG` carries
/// cargo's signature, as a `CARGO_TARGET_DIR` inside the repo does) or git's own folder.
fn is_build_or_git(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    name == "target" || name == ".git" || (p.is_dir() && std::fs::read(p.join("CACHEDIR.TAG")).is_ok_and(|b| b.starts_with(b"Signature: 8a477f597d28d172789f06886806bc55")))
}
