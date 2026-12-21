// SPDX-License-Identifier: GPL-3.0-or-later
//! Build script (R31 S1): embeds the Medusa app icon resource into
//! `mbench.exe` and `mbench-fetch.exe` on Windows builds without adding
//! crates.
//!
//! The shared `../mbench-ui/assets/app-icon.rc` is compiled by the Windows
//! SDK `rc.exe` into a `.res` under `OUT_DIR`; `rc.exe` does the only file
//! write. The `.res` path is passed to the linker through
//! `cargo:rustc-link-arg-bin` for each binary.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

const PREFERRED_SDK_VERSION: &str = "10.0.19041.0";
/// The build tag compiled into a plain (non-release) build: `v` + the workspace version
/// with an `-rc1` suffix (a test of mbench-fetch checks the prefix), so it is never taken for
/// the release itself; release builds set `MBENCH_BUILD_TAG`.
const DEFAULT_BUILD_TAG: &str = "v0.1.5-rc1";

fn main() {
    emit_build_tag();
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => {}
        _ => return,
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let assets = manifest_dir.parent().expect("crate dir is under crates/").join("mbench-ui").join("assets");
    let rc_file = assets.join("app-icon.rc");
    let ico_file = assets.join("app-icon.ico");
    let manifest_file = assets.join("app.manifest");

    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!("cargo:rerun-if-changed={}", ico_file.display());
    println!("cargo:rerun-if-changed={}", manifest_file.display());
    for key in ["MBENCH_RC", "WindowsSdkDir", "WindowsSDKVersion", "LIB", "INCLUDE", "ProgramFiles(x86)", "ProgramFiles"] {
        println!("cargo:rerun-if-env-changed={key}");
    }

    if !rc_file.is_file() {
        fail(&format!("icon resource source not found: {}", rc_file.display()));
    }
    if !ico_file.is_file() {
        fail(&format!("icon file not found: {}", ico_file.display()));
    }
    if !manifest_file.is_file() {
        fail(&format!("application manifest not found: {}", manifest_file.display()));
    }

    let rc = find_rc();
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let res = out_dir.join("app-icon.res");
    let status = Command::new(&rc).current_dir(&assets).arg("/nologo").arg("/fo").arg(&res).arg(&rc_file).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => fail(&format!("rc.exe failed ({s}): {}", rc.display())),
        Err(e) => fail(&format!("could not run rc.exe {}: {e}", rc.display())),
    }
    if !res.is_file() {
        fail(&format!("rc.exe did not produce {}", res.display()));
    }

    for bin in ["mbench", "mbench-fetch"] {
        println!("cargo:rustc-link-arg-bin={bin}={}", res.display());
    }
}

/// R31: expose the release build tag to the code as `env!("MBENCH_BUILD_TAG")`.
/// Release builds set `MBENCH_BUILD_TAG` (for example `v0.1.0-rc2`); a plain
/// build uses [`DEFAULT_BUILD_TAG`].
fn emit_build_tag() {
    println!("cargo:rerun-if-env-changed=MBENCH_BUILD_TAG");
    let tag = match env::var_os("MBENCH_BUILD_TAG") {
        Some(v) => match v.into_string() {
            Ok(s) => s,
            Err(_) => fail("MBENCH_BUILD_TAG must be ASCII text (for example v0.1.0-rc2)."),
        },
        None => DEFAULT_BUILD_TAG.to_string(),
    };
    if !valid_build_tag(&tag) {
        fail(&format!("MBENCH_BUILD_TAG is not a valid build tag: {tag}. Use vX.Y.Z or vX.Y.Z-suffix (ASCII letters, digits, dots and dashes, at most 64 characters)."));
    }
    println!("cargo:rustc-env=MBENCH_BUILD_TAG={tag}");
}

fn valid_build_tag(tag: &str) -> bool {
    if tag.is_empty() || tag.len() > 64 || !tag.is_ascii() {
        return false;
    }
    let Some(rest) = tag.strip_prefix('v') else { return false };
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    if let Some(p) = pre {
        if p.is_empty() || p.len() > 32 || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return false;
        }
        if p.starts_with('.') || p.ends_with('.') || p.contains("..") {
            return false;
        }
    }
    true
}

fn find_rc() -> PathBuf {
    if let Some(value) = env::var_os("MBENCH_RC") {
        let p = PathBuf::from(&value);
        if !p.is_absolute() || !p.is_file() {
            fail(&format!(
                "MBENCH_RC is set but is not an existing absolute file: {}. Set it to the full path of rc.exe or unset it.",
                p.display()
            ));
        }
        return p;
    }

    if let (Some(dir), Some(ver)) = (env::var_os("WindowsSdkDir"), env::var_os("WindowsSDKVersion")) {
        let ver = ver.to_string_lossy();
        let ver = ver.trim().trim_end_matches(['\\', '/']);
        if !ver.is_empty() {
            let cand = PathBuf::from(&dir).join("bin").join(ver).join("x64").join("rc.exe");
            if cand.is_file() {
                return cand;
            }
        }
    }

    for key in ["LIB", "INCLUDE"] {
        let Some(value) = env::var_os(key) else { continue };
        for segment in env::split_paths(&value) {
            if let Some((root, ver)) = sdk_version_from_segment(segment.as_os_str()) {
                let cand = root.join("bin").join(&ver).join("x64").join("rc.exe");
                if cand.is_file() {
                    return cand;
                }
            }
        }
    }

    let mut candidates = Vec::new();
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(base) = env::var_os(key) {
            let root = PathBuf::from(base).join("Windows Kits").join("10");
            candidates.extend(scan_sdk_bin(&root));
        }
    }
    if let Some(p) = pick_rc(&candidates) {
        return p;
    }

    fail("Windows SDK rc.exe was not found. Install the Windows 10/11 SDK, or set MBENCH_RC to the full path of rc.exe. Looked in WindowsSdkDir, LIB, INCLUDE and the standard Windows Kits folders (PATH is not used).");
}

fn sdk_version_from_segment(segment: &OsStr) -> Option<(PathBuf, String)> {
    let path = Path::new(segment);
    let parts: Vec<_> = path.components().collect();
    for i in 0..parts.len().saturating_sub(1) {
        if parts[i].as_os_str().to_string_lossy().eq_ignore_ascii_case("Windows Kits")
            && parts[i + 1].as_os_str().to_string_lossy() == "10"
        {
            if parts.len() <= i + 3 {
                return None;
            }
            let kind = parts[i + 2].as_os_str().to_string_lossy();
            if !kind.eq_ignore_ascii_case("lib") && !kind.eq_ignore_ascii_case("include") {
                return None;
            }
            let ver = parts[i + 3].as_os_str().to_string_lossy().into_owned();
            if ver.is_empty() {
                return None;
            }
            let mut root = PathBuf::new();
            for part in &parts[..=i + 1] {
                root.push(part.as_os_str());
            }
            return Some((root, ver));
        }
    }
    None
}

fn scan_sdk_bin(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join("bin")) else { return out };
    for entry in rd.flatten() {
        let cand = entry.path().join("x64").join("rc.exe");
        if cand.is_file() {
            out.push((entry.file_name().to_string_lossy().into_owned(), cand));
        }
    }
    out
}

fn pick_rc(candidates: &[(String, PathBuf)]) -> Option<PathBuf> {
    if let Some((_, p)) = candidates.iter().find(|(v, _)| v.as_str() == PREFERRED_SDK_VERSION) {
        return Some(p.clone());
    }
    let mut best: Option<(Vec<u64>, &PathBuf)> = None;
    for (v, p) in candidates {
        let key = version_key(v);
        let better = match &best {
            Some((best_key, _)) => key > *best_key,
            None => true,
        };
        if better {
            best = Some((key, p));
        }
    }
    best.map(|(_, p)| p.clone())
}

fn version_key(v: &str) -> Vec<u64> {
    v.split('.').map(|part| part.parse().unwrap_or(0)).collect()
}

fn fail(msg: &str) -> ! {
    eprintln!("error: mbench icon: {msg}");
    std::process::exit(1);
}
