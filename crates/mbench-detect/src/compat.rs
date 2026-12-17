// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S6: which launcher/fork a runner is, its version, and what the
//! compatibility matrix says about it. Read-only: BUILD.txt and the exe's
//! VERSIONINFO are read through the same capped readers as the rest of detect.

use crate::fsread::{self, is_plain_file};
use crate::pe;
use crate::runners::{self, RunnerInstall};
use crate::scan::HostEnv;
use mbench_runtime::compat as rc;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct CompatEntry {
    pub launcher: String,
    pub exe: PathBuf,
    pub profile: Option<String>,
    pub version: Option<String>,
    pub game_build: Option<String>,
    pub verdict: rc::Verdict,
}

/// (version, channel) from the first line of BUILD.txt: `<Product> v<ver> - Windows <channel> ...`.
pub fn parse_build_line(text: &str) -> (Option<String>, Option<String>) {
    let line = text.lines().next().unwrap_or("").trim();
    let version = line.split_whitespace().find(|t| t.len() > 1 && t.starts_with('v') && t.as_bytes()[1].is_ascii_digit()).map(|t| t[1..].to_string());
    let channel = line.split_once("- Windows ").and_then(|(_, r)| r.split_whitespace().next()).map(str::to_string);
    (version, channel)
}

fn build_txt(exe: &Path) -> Option<String> {
    let dir = exe.parent()?;
    let p = [Some(dir), dir.parent()].into_iter().flatten().map(|d| d.join("BUILD.txt")).find(|p| is_plain_file(p))?;
    let (bytes, text) = fsread::read_text(&p).ok()?;
    text.or_else(|| String::from_utf8(bytes).ok())
}

fn pe_version(exe: &Path) -> Option<String> {
    let v = pe::version_strings(exe).ok()?;
    ["ProductVersion", "FileVersion"].iter().find_map(|k| v.iter().find(|(n, _)| n == k).map(|(_, s)| s.trim().to_string())).filter(|s| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_graphic()))
}

/// A runtime exe may carry no VERSIONINFO; its GUI launcher sits beside it.
/// The launcher file name comes from the profile (`launcher_exe`), never a hard-coded name.
fn pe_launcher_version(exe: &Path, profile: &rc::LauncherProfile) -> Option<String> {
    let name = profile.launcher_exe.as_deref()?;
    let l = exe.parent()?.join(name);
    is_plain_file(&l).then(|| pe_version(&l)).flatten()
}

/// Banner/name prefix of a launcher profile id (P1-P3), for BuildId/Hardware
/// parsing. Unknown ids and rows without an effective block fall back to `larp`.
pub fn launch_banner(profile_id: &str) -> String {
    let profiles = rc::launcher_profiles();
    match profiles.iter().find(|p| p.id == profile_id).and_then(rc::effective_launch_block) {
        Some(b) => b.banner,
        None => "larp".to_string(),
    }
}

/// S-GENERIC v2: a stem that may name an engine family (shape and deny list;
/// `larp`, the default family, passes). The runtime crate's rule, for crates
/// that read run records without depending on it.
pub fn engine_stem_ok(s: &str) -> bool {
    rc::engine_stem_ok(s)
}

/// Classify one runner against the given profiles and matrix.
pub fn entry_for(r: &RunnerInstall, profiles: &[rc::LauncherProfile], matrix: &[rc::MatrixRow]) -> CompatEntry {
    let stem = r.exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (bver, channel) = build_txt(&r.exe).map(|t| parse_build_line(&t)).unwrap_or((None, None));
    let profile = rc::identify(profiles, &r.launcher, &stem, channel.as_deref());
    let version = match profile {
        Some(p) => p.version_sources.iter().find_map(|s| match s.as_str() {
            "build_txt" => bver.clone(),
            "pe" => pe_version(&r.exe),
            "pe_launcher" => pe_launcher_version(&r.exe, p),
            _ => None,
        }),
        None => bver,
    };
    let id = profile.map(|p| p.id.clone());
    let verdict = rc::classify(matrix, id.as_deref(), version.as_deref(), r.game_build.as_deref());
    CompatEntry { launcher: r.launcher.clone(), exe: r.exe.clone(), profile: id, version, game_build: r.game_build.clone(), verdict }
}

/// Every detected runner with its verdict, using the embedded profiles and matrix.
pub fn detect_all(env: &HostEnv, packages: &[PathBuf]) -> Vec<CompatEntry> {
    runners::discover(env, packages).iter().map(|r| entry_for(r, &rc::launcher_profiles(), &rc::matrix())).collect()
}

/// The matrix as aligned text rows (one per matrix row), for `mbench compat`.
pub fn matrix_lines() -> Vec<String> {
    rc::matrix().iter().map(|r| format!("{:<10} {:<16} build {:<8} {:<11} pins={} native={} director={}{}", r.profile, r.version, r.game_build, r.status.text(), r.pins, r.native_table, r.director, if r.last_verified.is_empty() { String::new() } else { format!(" verified {}", r.last_verified) })).collect()
}

/// One line per detected install.
pub fn entry_line(e: &CompatEntry) -> String {
    format!(
        "{} [{}] version {} game build {}: {} (pins={}, native={}, director={}) - {}",
        e.launcher,
        e.profile.as_deref().unwrap_or("unknown"),
        e.version.as_deref().unwrap_or("unknown"),
        e.game_build.as_deref().unwrap_or("unknown"),
        e.verdict.status.text(),
        e.verdict.pins,
        e.verdict.native_table,
        e.verdict.director,
        e.verdict.note
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn build_line_parses() {
        let (v, c) = parse_build_line("LarpCity v1.3.1-amd-rc.1 - Windows AMD [Test] (FULL)\nx");
        assert_eq!((v.as_deref(), c.as_deref()), (Some("1.3.1-amd-rc.1"), Some("AMD")));
        assert_eq!(parse_build_line("garbage"), (None, None));
    }

    #[test]
    fn amd_package_is_supported_and_unknown_fails_closed() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        let pkg = tk::mkdir(t.path(), "pkg");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        tk::put(&pkg, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD [Test] (FULL)\n");
        let mut found = detect_all(&env, std::slice::from_ref(&pkg));
        assert_eq!(found.len(), 1);
        let e = found.remove(0);
        assert_eq!((e.profile.as_deref(), e.version.as_deref()), (Some("larp-amd"), Some("1.3.1-amd-rc.1")));
        // game build unknown (no game-dir.txt) -> fails closed even for a known version
        assert_eq!(e.verdict.status, rc::Status::Untested);
        assert_eq!(e.verdict.pins, "none");

        // an unknown launcher exe is reported with no profile
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"Ignition\x\aura.exe", b"MZ");
        let found = detect_all(&env, &[]);
        assert_eq!(found[0].profile, None);
        assert_eq!(found[0].verdict.director, "T0");
    }

    #[test]
    fn vodka_is_identified_and_untested_without_version_info() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        tk::put(&la, r"VODKA\vodka-launcher.exe", b"MZ");
        let found = detect_all(&env, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].profile.as_deref(), Some("vodka"));
        assert_eq!(found[0].version, None);
        assert_eq!((found[0].verdict.status, found[0].verdict.director.as_str()), (rc::Status::Untested, "T0"));
    }

    #[test]
    fn new_fork_profiles_are_identified_and_fail_closed() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        let la = env.local_appdata.clone().unwrap();
        let ad = env.appdata.clone().unwrap();
        tk::put(&la, r"Leila\leila.exe", b"MZ");
        tk::put(&la, r"CNF-Larp\bin\larp.exe", b"MZ");
        tk::put(&ad, r"GimzzyLarp\bin\larp.exe", b"MZ");
        let mut found = detect_all(&env, &[]);
        found.sort_by(|a, b| a.exe.to_string_lossy().cmp(&b.exe.to_string_lossy()));
        let got: Vec<(Option<&str>, &str)> = found.iter().map(|e| (e.profile.as_deref(), e.verdict.status.text())).collect();
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got.contains(&(Some("leila"), "untested")), "{got:?}");
        assert!(got.contains(&(Some("cnf"), "untested")), "{got:?}");
        assert!(got.contains(&(Some("gimzzy"), "untested")), "{got:?}");
        for e in &found {
            assert_eq!((e.verdict.pins.as_str(), e.verdict.director.as_str()), ("none", "T0"));
        }
    }

    #[test]
    fn nothing_is_written() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), ..Default::default() };
        tk::put(t.path(), r"pkg\bin\larp.exe", b"MZ");
        tk::put(t.path(), r"pkg\BUILD.txt", "LarpCity v1.0 - Windows NVIDIA\n");
        let before = tk::snapshot(t.path());
        let _ = detect_all(&env, &[t.path().join("pkg")]);
        assert_eq!(tk::snapshot(t.path()), before);
        assert!(!matrix_lines().is_empty());
    }
    #[test]
    fn launch_banner_comes_from_the_profile_block() {
        assert_eq!(launch_banner("clancy"), "clancy");
        assert_eq!(launch_banner("darner"), "darner");
        assert_eq!(launch_banner("jaxe"), "jaxe");
        assert_eq!(launch_banner("victory"), "victory");
        assert_eq!(launch_banner("larpcity"), "larp");
        assert_eq!(launch_banner("unknown-profile"), "larp");
    }

}
