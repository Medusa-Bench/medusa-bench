// SPDX-License-Identifier: GPL-3.0-or-later
//! Multi-launcher runner discovery (R23 finding 5). Read-only: folder listings,
//! two small launcher config files, and (only when the size matches) one hash of
//! the game exe to name its build. Nothing is written, opened for write or run.
//!
//! The discovery rules (VODKA `paths.larpExe`, AmericasLauncher
//! `CustomRunnersDir`, the `bin` / `engine` / `target\release` / `target\diag`
//! search folders, the skip rules for setup programs, updaters and crash
//! reporters, and the runner stem and launcher lists) follow the public notes of
//! VISE (https://github.com/letilav0/VISE, docs/launcher-integration.md,
//! README.md, CHANGELOG.md).
//! VISE is MIT licensed: Copyright (c) 2026 letilav0.
//! The stem list below is rebuilt from the names those notes give; VISE does
//! not publish its full list, so it is a starting point, not a copy.

use crate::fsread::{self, is_plain_dir, is_plain_file, ATTR_SKIP};
use crate::scan::HostEnv;
use mbench_runtime::compat as rc;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The launchers VISE names (8). Display names.
pub const LAUNCHERS: [&str; 8] = ["VODKA Launcher", "AmericasLauncher", "Ignition", "XSEmu", "VILauncher", "ViceLauncher", "MiniXS Launcher", "LARP Launcher"];

/// Runner exe stems, lower case, without `.exe`. A trailing `*` = any name that
/// starts with the stem (`larp*` takes `larp-city`, `larpslop`).
pub const RUNNER_STEMS: &[&str] = &[
    "aura*", "dilih*", "jaxe*", "sousa*", "vodka*", "larp*", "minixs*", "minivi*", "gimzzy*", "darner*", "victory*", "revictory*", "vesper*", "oceandrive*", "thanos*", "kittygasm*", "cnf-larp*", "xmem*", "xsemu*", "ignition*", "kira*", "tzvi*", "tz-vi*", "ember*", "ditto*",
    "kestrel*", "clancy*", "leila*", "justcity*", "larpslop*", "wizardslop*", "foxhound*", "sandbar*", "bogdy*", "victory-amd*", "legend*", "frontier*", "bandaid*", "popstar*", "nerr*", "vibox*", "winner*", "sunset*", "lowtide*", "slaktarn*", "delusion*", "larpception*",
    "vice", "vicecity", "vice-city", "scarlett", "runner", "gta6", "gtavi", "gta-vi", "leonida", "lasvegas*", "vilauncher-runner", "americas*", "ludus*", "arcade*", "palmline*", "vi-runner", "vi_runner", "vicecity*", "gta*", "cnf*",
];

/// A file name with one of these parts is never a runner.
const EXCLUDE_PARTS: [&str; 8] = ["setup", "install", "unins", "update", "crash", "report", "launcher", "uninstall"];
/// Folders searched under a candidate folder, in this order (`.` = the folder).
const SEARCH_DIRS: [&str; 5] = [".", "bin", "engine", r"target\release", r"target\diag"];
/// Markers that make a `bin` folder with one unknown exe qualify as a runner.
const BIN_MARKERS: [&str; 3] = ["config.toml", "xinput1_4.dll", "xinput9_1_0.dll"];
const MAX_CHILDREN: usize = 64;
const CFG_CAP: u64 = 256 * 1024;

/// One runner found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerInstall {
    pub launcher: String,
    pub exe: PathBuf,
    /// "1.0.2.1" (the pinned build), "other" (a game exe of a different size or
    /// hash), or `None` when no game exe was reachable.
    pub game_build: Option<String>,
}

/// True when `file_name` (with `.exe`) names a runner by the stem list and is not excluded.
/// The embedded launcher profiles' exe stems also count, so a new fork profile adds its
/// exe names without a code change.
pub fn is_runner_name(file_name: &str) -> bool {
    let profiles = rc::launcher_profiles();
    is_runner_name_with(file_name, &profiles)
}

fn is_runner_name_with(file_name: &str, profiles: &[rc::LauncherProfile]) -> bool {
    let lower = file_name.to_lowercase();
    let Some(stem) = lower.strip_suffix(".exe") else { return false };
    if EXCLUDE_PARTS.iter().any(|x| stem.contains(x)) {
        return false;
    }
    RUNNER_STEMS.iter().any(|s| match s.strip_suffix('*') {
        Some(p) => stem.starts_with(p),
        None => stem == *s,
    }) || rc::profile_stem_matches(profiles, stem)
}

fn is_excluded_name(file_name: &str) -> bool {
    let l = file_name.to_lowercase();
    EXCLUDE_PARTS.iter().any(|x| l.contains(x))
}

fn exes_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.file_attributes() & ATTR_SKIP == 0))
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().ends_with(".exe"))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// Runner exes in `dir` and its search folders. A `bin` folder with a marker file
/// and exactly one eligible exe also counts, whatever the exe is called.
pub fn runners_in(dir: &Path) -> Vec<PathBuf> {
    let profiles = rc::launcher_profiles();
    runners_in_with(dir, &profiles)
}

fn runners_in_with(dir: &Path, profiles: &[rc::LauncherProfile]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for sub in SEARCH_DIRS {
        let d = if sub == "." { dir.to_path_buf() } else { dir.join(sub) };
        if !is_plain_dir(&d) || !plain_chain(&d) {
            continue;
        }
        let exes = exes_in(&d);
        let named: Vec<&PathBuf> = exes.iter().filter(|p| p.file_name().is_some_and(|n| is_runner_name_with(&n.to_string_lossy(), profiles))).collect();
        if !named.is_empty() {
            out.extend(named.into_iter().cloned());
        } else if sub == "bin" && BIN_MARKERS.iter().any(|m| is_plain_file(&d.join(m))) {
            let eligible: Vec<&PathBuf> = exes.iter().filter(|p| p.file_name().is_some_and(|n| !is_excluded_name(&n.to_string_lossy()))).collect();
            if eligible.len() == 1 {
                out.push(eligible[0].clone());
            }
        }
    }
    out
}

/// Every existing component of `p` from the drive root down is plain (no
/// reparse, link, offline or cloud entry).
pub(crate) fn plain_chain(p: &Path) -> bool {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match fsread::meta(&cur) {
            Some(m) if m.file_attributes() & ATTR_SKIP == 0 => {}
            _ => return false,
        }
    }
    true
}

/// A path read from a launcher config or `game-dir.txt`: fixed-drive absolute,
/// no `.` or trailing dot/space component, no UNC/device/reserved name (the
/// same SR5 string rules as `detect`). Existence and plain-chain checks are
/// done by the caller for the file or folder it actually uses.
fn checked_config_path(s: &str, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    if s.trim() != s || s.contains(['\r', '\n', '\0']) {
        return None;
    }
    let v = crate::paths::validate_fixed_path(s, drive_is_fixed).ok()?;
    for c in v[3..].split(['\\', '/']) {
        if c == "." || c.ends_with('.') || c.ends_with(' ') {
            return None;
        }
    }
    let p = PathBuf::from(v.trim_end_matches(['\\', '/']));
    p.file_name().is_some().then_some(p)
}

/// The part of a derived path before its last component, when that folder is
/// an existing plain chain.
fn checked_parent(p: &Path) -> Option<&Path> {
    let d = p.parent()?;
    (is_plain_dir(d) && plain_chain(d)).then_some(d)
}

fn read_json(p: &Path) -> Option<serde_json::Value> {
    if !is_plain_file(p) {
        return None;
    }
    let b = fsread::read_capped(p, CFG_CAP).ok()?;
    serde_json::from_slice(&b).ok()
}

/// VODKA: `paths.larpExe` in `%APPDATA%\app.skuza.vodka\launcher-config.json`.
/// The path string is validated before it is used.
fn vodka_exe(env: &HostEnv, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    let v = read_json(&env.appdata.as_ref()?.join(r"app.skuza.vodka\launcher-config.json"))?;
    let s = v.get("paths")?.get("larpExe")?.as_str()?;
    (!s.is_empty()).then(|| checked_config_path(s, drive_is_fixed)).flatten()
}

/// AmericasLauncher: `CustomRunnersDir` in `%LOCALAPPDATA%\AmericasLauncher\config.json`.
fn americas_custom_dir(env: &HostEnv, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    let v = read_json(&env.local_appdata.as_ref()?.join(r"AmericasLauncher\config.json"))?;
    let s = v.get("CustomRunnersDir")?.as_str()?;
    let p = (!s.is_empty()).then(|| checked_config_path(s, drive_is_fixed)).flatten()?;
    (is_plain_dir(&p) && plain_chain(&p)).then_some(p)
}

/// Launcher folders to look under: (launcher, folder). Each folder is searched
/// itself and one level down (a launcher holds one folder per runner). Profile
/// `search_roots` add the per-user install folders of the known forks.
fn launcher_roots(env: &HostEnv, drive_is_fixed: &mut dyn FnMut(char) -> bool, profiles: &[rc::LauncherProfile]) -> Vec<(String, PathBuf)> {
    let mut r: Vec<(String, PathBuf)> = Vec::new();
    if let Some(la) = &env.local_appdata {
        r.push(("AmericasLauncher".into(), la.join(r"AmericasLauncher\sources")));
        if let Some(d) = americas_custom_dir(env, drive_is_fixed) {
            r.push(("AmericasLauncher".into(), d));
        }
        r.push(("Ignition".into(), la.join("Ignition")));
        r.push(("XSEmu".into(), la.join(r"XSEmu\runners")));
        r.push(("XSEmu".into(), la.join(r"XSEmu\XSEmuLauncher")));
        r.push(("VILauncher".into(), la.join("VILauncher")));
        r.push(("ViceLauncher".into(), la.join("ViceLauncher")));
        r.push(("MiniXS Launcher".into(), la.join("MiniXS Launcher")));
        r.push(("MiniXS Launcher".into(), la.join(r"minivi-launcher")));
        r.push(("LARP Launcher".into(), la.join("LARP Launcher")));
        // VODKA's per-user installer folder is the user's choice; these are the usual spots.
        r.push(("VODKA Launcher".into(), la.join("VODKA")));
        r.push(("VODKA Launcher".into(), la.join(r"Programs\VODKA")));
    }
    if let Some(p) = &env.xsemu_runners {
        r.push(("XSEmu".into(), p.clone()));
    }
    if let Some(p) = &env.minivi_home {
        r.push(("MiniXS Launcher".into(), p.clone()));
    }
    if let Some(p) = &env.darner_home {
        if let Some(p) = p.to_str().and_then(|s| checked_config_path(s, drive_is_fixed)) {
            if is_plain_dir(&p) {
                r.push(("Darner".into(), p));
            }
        }
    }
    for p in profiles {
        for spec in &p.search_roots {
            let Some((base, rel)) = spec.split_once(':') else { continue };
            let b = match base {
                "local" => env.local_appdata.as_ref(),
                "roaming" => env.appdata.as_ref(),
                _ => None,
            };
            let Some(b) = b else { continue };
            let path = if rel.is_empty() { b.clone() } else { b.join(rel) };
            let key = path.to_string_lossy().to_lowercase();
            if !r.iter().any(|(_, q)| q.to_string_lossy().to_lowercase() == key) {
                r.push((p.display.clone(), path));
            }
        }
    }
    r
}

fn child_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().filter(|e| e.metadata().is_ok_and(|m| m.is_dir() && m.file_attributes() & ATTR_SKIP == 0)).map(|e| e.path()).collect();
    v.sort();
    v.truncate(MAX_CHILDREN);
    v
}

/// The game build next to a runner: looks for `game-dir.txt` in the runner's
/// folder or its parent, then for the game exe in the folder it names. The path
/// in `game-dir.txt` is validated (fixed drive, plain chain) before use. The exe
/// is hashed only when its size matches the pinned build.
pub fn game_build(exe: &Path) -> Option<String> {
    game_build_with(exe, &mut crate::sys::drive_is_fixed)
}

fn game_build_with(exe: &Path, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Option<String> {
    let dir = exe.parent()?;
    let gd = [dir, dir.parent()?].iter().map(|d| d.join("game-dir.txt")).find(|p| is_plain_file(p))?;
    let (bytes, text) = fsread::read_text(&gd).ok()?;
    let line = text.or_else(|| String::from_utf8(bytes).ok())?;
    let raw = line.lines().next()?.trim();
    let game_dir = checked_config_path(raw, drive_is_fixed)?;
    if !is_plain_dir(&game_dir) || !plain_chain(&game_dir) {
        return None;
    }
    let game_exe = game_dir.join(crate::GAME_EXE_NAME);
    let m = fsread::meta(&game_exe).filter(|m| m.is_file() && m.file_attributes() & ATTR_SKIP == 0)?;
    if !plain_chain(&game_exe) {
        return None;
    }
    if m.len() != crate::GAME_EXE_SIZE_1021 {
        return Some("other".into());
    }
    match fsread::sha256_file(&game_exe, Some(m.len())) {
        Ok((h, _)) if h == crate::GAME_EXE_SHA256_1021 => Some("1.0.2.1".into()),
        Ok(_) => Some("other".into()),
        Err(_) => None,
    }
}

/// The game build behind a larp package folder (its `bin` runner exe), as [`game_build`].
pub fn package_build(pkg: &Path) -> Option<String> {
    game_build(&pkg.join("bin").join(mbench_runtime::pins::larp_exe_folded()))
}

fn norm_name(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Launcher label for a package folder: its folder name and BUILD.txt product token
/// disambiguate forks that share `bin\larp.exe` (CNF-Larp, LARPSLOP, larp-neo, ...).
/// The LarpCity/LarpCity-amd package keeps the historical `larp` label.
fn package_launcher(pkg: &Path, profiles: &[rc::LauncherProfile]) -> String {
    let mut cands: Vec<String> = Vec::new();
    if let Some(n) = pkg.file_name() {
        let s = n.to_string_lossy().into_owned();
        if !s.is_empty() {
            cands.push(s);
        }
    }
    if let Ok(b) = fsread::read_capped(&pkg.join("BUILD.txt"), CFG_CAP) {
        let t = String::from_utf8_lossy(&b);
        let line = t.lines().next().unwrap_or("");
        let toks: Vec<&str> = line.split_whitespace().collect();
        if let Some(tok) = toks.first() {
            cands.push((*tok).to_string());
        }
        // Product name before the version token (`LarpCity Neo v1.0` -> `LarpCity Neo`).
        let product: Vec<&str> = toks.iter().take_while(|t| !(t.starts_with('v') && t.as_bytes().get(1).is_some_and(u8::is_ascii_digit))).copied().collect();
        if product.len() > 1 {
            cands.push(product.join(" "));
        }
    }
    let mut best: Option<(u8, &rc::LauncherProfile)> = None;
    for c in &cands {
        let cn = norm_name(c);
        if cn.is_empty() || cn == "larp" {
            continue;
        }
        for p in profiles {
            if !p.family {
                continue;
            }
            let score = if p.launcher_names.iter().any(|n| n.eq_ignore_ascii_case(c)) {
                4
            } else if p.display.eq_ignore_ascii_case(c) || p.id.eq_ignore_ascii_case(c) {
                3
            } else if p.launcher_names.iter().any(|n| norm_name(n) == cn) || p.exe_stems.iter().any(|s| s != "larp" && norm_name(s) == cn) {
                2
            } else {
                0
            };
            if score > 0 && best.is_none_or(|(bs, _)| score > bs) {
                best = Some((score, p));
            }
        }
    }
    match best {
        Some((_, p)) if p.id == "larpcity" || p.id == "larp-amd" => "larp".to_string(),
        Some((_, p)) => p.display.clone(),
        None => "larp".to_string(),
    }
}

/// Find runners. `packages` are larp packages the folder scan already found
/// (reported as launcher "larp"); portable runner folders (VODKA) are passed
/// with them. Duplicates (same exe) are dropped.
pub fn discover(env: &HostEnv, packages: &[PathBuf]) -> Vec<RunnerInstall> {
    discover_with_drive(env, packages, &mut crate::sys::drive_is_fixed)
}

fn discover_with_drive(env: &HostEnv, packages: &[PathBuf], drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Vec<RunnerInstall> {
    let profiles = rc::launcher_profiles();
    let roots = launcher_roots(env, drive_is_fixed, &profiles);
    let vodka = vodka_exe(env, drive_is_fixed);
    let mut out: Vec<RunnerInstall> = Vec::new();
    let mut add = |launcher: &str, exe: PathBuf| {
        let key = exe.to_string_lossy().to_lowercase();
        if out.iter().any(|r| r.exe.to_string_lossy().to_lowercase() == key) {
            return;
        }
        let game_build = game_build_with(&exe, &mut *drive_is_fixed);
        out.push(RunnerInstall { launcher: launcher.to_string(), exe, game_build });
    };
    // VODKA names the exe itself.
    if let Some(p) = vodka {
        let ok = p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(".exe") && !is_excluded_name(&n.to_string_lossy()));
        if ok && is_plain_file(&p) && plain_chain(&p) {
            add("VODKA Launcher", p);
        } else if let Some(d) = checked_parent(&p) {
            for e in runners_in_with(d, &profiles) {
                add("VODKA Launcher", e);
            }
        }
    }
    for (launcher, root) in roots {
        // A search root (or any folder on the way to it) that is a link or junction is never followed.
        if !is_plain_dir(&root) || !plain_chain(&root) {
            continue;
        }
        for e in runners_in_with(&root, &profiles) {
            add(&launcher, e);
        }
        for c in child_dirs(&root) {
            if !is_plain_dir(&c) || !plain_chain(&c) {
                continue;
            }
            for e in runners_in_with(&c, &profiles) {
                add(&launcher, e);
            }
        }
    }
    for p in packages {
        let label = package_launcher(p, &profiles);
        for e in runners_in_with(p, &profiles) {
            // A portable VODKA folder is passed beside the packages; its exe names it.
            let vodka = e.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("vodka"));
            if vodka {
                add("VODKA Launcher", e);
            } else {
                add(&label, e);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn env(t: &Path) -> HostEnv {
        HostEnv { local_appdata: Some(tk::mkdir(t, "la")), appdata: Some(tk::mkdir(t, "ad")), ..Default::default() }
    }

    #[test]
    fn stem_list_is_big_and_launchers_are_eight() {
        assert!(RUNNER_STEMS.len() >= 45, "{}", RUNNER_STEMS.len());
        assert_eq!(LAUNCHERS.len(), 8);
    }

    #[test]
    fn names_follow_the_stems_and_skip_rules() {
        for ok in ["larp.exe", "LARP-City.exe", "vodka.exe", "Aura.EXE", "dilih-x64.exe", "revictory.exe", "vice.exe"] {
            assert!(is_runner_name(ok), "{ok}");
        }
        for bad in ["vodka-setup.exe", "unins000.exe", "larp-updater.exe", "larp-crashreporter.exe", "VODKA Launcher.exe", "notepad.exe", "larp.dll", "vicehook.exe"] {
            assert!(!is_runner_name(bad), "{bad}");
        }
    }

    #[test]
    fn vodka_and_americas_config_keys_are_read() {
        let t = tk::temp();
        let e = env(t.path());
        let ad = e.appdata.clone().unwrap();
        let la = e.local_appdata.clone().unwrap();
        let vodka = tk::put(t.path(), r"v\bin\larp-x.exe", b"MZ");
        let cfg = format!(r#"{{"paths":{{"larpExe":{}}}}}"#, serde_json::to_string(&vodka.to_string_lossy()).unwrap());
        tk::put(&ad, r"app.skuza.vodka\launcher-config.json", cfg);
        let custom = tk::mkdir(t.path(), "custom");
        tk::put(&custom, r"forkA\target\release\jaxe.exe", b"MZ");
        tk::put(&custom, r"forkA\target\release\jaxe-updater.exe", b"MZ");
        tk::put(&la, r"AmericasLauncher\config.json", format!(r#"{{"CustomRunnersDir":{}}}"#, serde_json::to_string(&custom.to_string_lossy()).unwrap()));
        let found = discover(&e, &[]);
        let mut got: Vec<(String, String)> = found.iter().map(|r| (r.launcher.clone(), r.exe.file_name().unwrap().to_string_lossy().into_owned())).collect();
        got.sort();
        assert_eq!(got, vec![("AmericasLauncher".to_string(), "jaxe.exe".to_string()), ("VODKA Launcher".to_string(), "larp-x.exe".to_string())]);
        assert!(found.iter().all(|r| r.game_build.is_none()));
    }

    #[test]
    fn vodka_install_folders_are_searched_and_launcher_exe_skipped() {
        let t = tk::temp();
        let e = env(t.path());
        let la = e.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        tk::put(&la, r"VODKA\vodka-launcher.exe", b"MZ");
        tk::put(&la, r"Programs\VODKA\vodka.exe", b"MZ");
        let found = discover(&e, &[]);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|r| r.launcher == "VODKA Launcher" && r.exe.file_name().unwrap() == "vodka.exe"));
    }

    #[test]
    fn search_folders_and_marked_bin_with_one_unknown_exe() {
        let t = tk::temp();
        let e = env(t.path());
        let la = e.local_appdata.clone().unwrap();
        tk::put(&la, r"AmericasLauncher\sources\one\engine\aura.exe", b"MZ");
        tk::put(&la, r"AmericasLauncher\sources\two\target\diag\sousa.exe", b"MZ");
        tk::put(&la, r"Ignition\renamed\bin\weird.exe", b"MZ");
        tk::put(&la, r"Ignition\renamed\bin\config.toml", b"x");
        tk::put(&la, r"Ignition\unmarked\bin\weird.exe", b"MZ");
        tk::put(&la, r"Ignition\raw\bin\setup.exe", b"MZ");
        tk::put(&la, r"Ignition\raw\bin\config.toml", b"x");
        let found = discover(&e, &[]);
        let mut names: Vec<String> = found.iter().map(|r| r.exe.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["aura.exe", "sousa.exe", "weird.exe"]);
        assert_eq!(found.iter().find(|r| r.exe.ends_with("weird.exe")).unwrap().launcher, "Ignition");
    }

    #[test]
    fn game_build_is_named_only_when_known_and_nothing_is_written() {
        let t = tk::temp();
        let e = env(t.path());
        let pkg = tk::mkdir(t.path(), "pkg");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        let game = tk::mkdir(t.path(), "game");
        tk::put(&pkg, "game-dir.txt", format!("{}\r\n", game.display()));
        let before = tk::snapshot(t.path());
        let found = discover(&e, std::slice::from_ref(&pkg));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].launcher, "larp");
        assert_eq!(found[0].game_build, None);
        tk::put(&game, crate::GAME_EXE_NAME, b"not the real exe");
        assert_eq!(discover(&e, std::slice::from_ref(&pkg))[0].game_build.as_deref(), Some("other"));
        tk::rmfile(&game.join(crate::GAME_EXE_NAME));
        assert_eq!(tk::snapshot(t.path()), before);
    }

    #[test]
    fn config_paths_are_validated_before_use() {
        let t = tk::temp();
        let e = env(t.path());
        let ad = e.appdata.clone().unwrap();
        let la = e.local_appdata.clone().unwrap();
        let bads = [r"\\server\share\vodka.exe", r"relative\vodka.exe", r"\\?\C:\Games\vodka.exe", r"\\.\C:\Games\vodka.exe"];
        for bad in bads {
            let cfg = format!(r#"{{"paths":{{"larpExe":{}}}}}"#, serde_json::to_string(bad).unwrap());
            tk::put(&ad, r"app.skuza.vodka\launcher-config.json", cfg);
            let mut probes = 0;
            let found = discover_with_drive(&e, &[], &mut |_| { probes += 1; true });
            assert!(found.is_empty(), "{bad}");
            assert_eq!(probes, 0, "{bad} probed the drive");
        }
        let custom = tk::mkdir(t.path(), "custom");
        tk::put(&custom, r"forkA\target\release\jaxe.exe", b"MZ");
        for bad in bads {
            let cfg = format!(r#"{{"CustomRunnersDir":{}}}"#, serde_json::to_string(bad).unwrap());
            tk::put(&la, r"AmericasLauncher\config.json", cfg);
            assert!(discover_with_drive(&e, &[], &mut |_| true).is_empty(), "{bad}");
        }
        let pkg = tk::mkdir(t.path(), "pkg");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        let game = tk::mkdir(t.path(), "game");
        tk::put(&game, crate::GAME_EXE_NAME, b"not the real exe");
        for bad in bads {
            tk::put(&pkg, "game-dir.txt", bad);
            assert!(game_build_with(&pkg.join(r"bin\larp.exe"), &mut |_| true).is_none(), "{bad}");
        }
        // Accepted fixed paths: VODKA exe, custom runners dir, game-dir target.
        let vodka = tk::put(t.path(), r"v\bin\larp-x.exe", b"MZ");
        let vcfg = format!(r#"{{"paths":{{"larpExe":{}}}}}"#, serde_json::to_string(&vodka.to_string_lossy()).unwrap());
        tk::put(&ad, r"app.skuza.vodka\launcher-config.json", vcfg);
        let acfg = format!(r#"{{"CustomRunnersDir":{}}}"#, serde_json::to_string(&custom.to_string_lossy()).unwrap());
        tk::put(&la, r"AmericasLauncher\config.json", acfg);
        tk::put(&pkg, "game-dir.txt", game.to_string_lossy().as_bytes());
        let found = discover_with_drive(&e, std::slice::from_ref(&pkg), &mut |_| true);
        let exes: Vec<PathBuf> = found.iter().map(|r| r.exe.clone()).collect();
        assert!(exes.contains(&vodka) && exes.contains(&custom.join(r"forkA\target\release\jaxe.exe")) && exes.contains(&pkg.join(r"bin\larp.exe")), "{exes:?}");
        let pkg_runner = found.iter().find(|r| r.exe == pkg.join(r"bin\larp.exe")).unwrap();
        assert_eq!(pkg_runner.game_build.as_deref(), Some("other"));
        // A valid fixed missing exe path still falls back to its validated parent folder.
        let missing_exe = t.path().join(r"v\bin\missing.exe");
        let vcfg = format!(r#"{{"paths":{{"larpExe":{}}}}}"#, serde_json::to_string(&missing_exe.to_string_lossy()).unwrap());
        tk::put(&ad, r"app.skuza.vodka\launcher-config.json", vcfg);
        let found = discover_with_drive(&e, &[], &mut |_| true);
        assert!(found.iter().any(|r| r.exe == vodka), "{:?}", found.iter().map(|r| &r.exe).collect::<Vec<_>>());
    }

    #[test]
    fn junction_search_roots_are_not_followed() {
        let t = tk::temp();
        let e = env(t.path());
        let la = e.local_appdata.clone().unwrap();
        // A fork search root that is a junction to an outside folder.
        let outside = tk::mkdir(t.path(), "outside");
        tk::put(&outside, "leila.exe", b"MZ");
        if !tk::try_junction(&la.join("Leila"), &outside) {
            eprintln!("skipped: this OS refused to create a junction");
            return;
        }
        // A junction one level below a launcher folder.
        let outside2 = tk::mkdir(t.path(), "outside2");
        tk::put(&outside2, "justcity.exe", b"MZ");
        tk::mkdir(&la, "JustCity");
        if !tk::try_junction(&la.join(r"JustCity\linked"), &outside2) {
            return;
        }
        // A junction on an intermediate search-folder path (`target` under a child of Ignition).
        let outside3 = tk::mkdir(t.path(), "outside3");
        tk::put(&outside3, r"release\aura.exe", b"MZ");
        tk::mkdir(&la, r"Ignition\child");
        if !tk::try_junction(&la.join(r"Ignition\child\target"), &outside3) {
            return;
        }
        let found = discover_with_drive(&e, &[], &mut |_| true);
        assert!(found.is_empty(), "{:?}", found.iter().map(|r| &r.exe).collect::<Vec<_>>());
    }

    #[test]
    fn darner_home_is_searched() {
        let t = tk::temp();
        let dh = tk::mkdir(t.path(), "darner-home");
        tk::put(&dh, r"fork\darner-x.exe", b"MZ");
        let e = HostEnv { darner_home: Some(dh.clone()), ..Default::default() };
        let found = discover_with_drive(&e, &[], &mut |_| true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].launcher, "Darner");
        assert_eq!(found[0].exe, dh.join(r"fork\darner-x.exe"));
    }

    #[test]
    fn fork_search_roots_and_exe_names_are_found() {
        let t = tk::temp();
        let e = env(t.path());
        let la = e.local_appdata.clone().unwrap();
        let ad = e.appdata.clone().unwrap();
        tk::put(&la, r"Leila\leila.exe", b"MZ");
        tk::put(&la, r"JustCity\JustCity.exe", b"MZ");
        tk::put(&la, r"clancy\clancy.exe", b"MZ");
        tk::put(&la, r"jaxe\jaxe.exe", b"MZ");
        tk::put(&la, r"kestrel-next\kestrel-next.exe", b"MZ");
        tk::put(&la, r"Thanos Larp\bin\thanos larp.exe", b"MZ");
        tk::put(&la, r"CNF-Larp\bin\larp.exe", b"MZ");
        tk::put(&la, r"larp-neo\bin\larp.exe", b"MZ");
        tk::put(&la, r"revictory\victory.exe", b"MZ");
        tk::put(&la, r"victory\victory.exe", b"MZ");
        tk::put(&la, r"VIctoryBogdy\victory-amd.exe", b"MZ");
        tk::put(&la, r"larpslop\bin\larp.exe", b"MZ");
        tk::put(&ad, r"GimzzyLarp\bin\larp.exe", b"MZ");
        let before = tk::snapshot(t.path());
        let found = discover_with_drive(&e, &[], &mut |_| true);
        assert_eq!(tk::snapshot(t.path()), before, "detection is read-only");
        let mut got: Vec<(String, String)> = found.iter().map(|r| (r.launcher.clone(), r.exe.file_name().unwrap().to_string_lossy().into_owned())).collect();
        got.sort();
        let mut want: Vec<(String, String)> = [
            ("Leila", "leila.exe"),
            ("JustCity", "JustCity.exe"),
            ("Clancy", "clancy.exe"),
            ("Jaxe", "jaxe.exe"),
            ("Kestrel Next", "kestrel-next.exe"),
            ("Thanos Larp", "thanos larp.exe"),
            ("CNF", "larp.exe"),
            ("LarpCity Neo", "larp.exe"),
            ("ReVIctory", "victory.exe"),
            ("VIctory", "victory.exe"),
            ("VIctory-Bogdy", "victory-amd.exe"),
            ("LARPSLOP", "larp.exe"),
            ("Gimzzy", "larp.exe"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        want.sort();
        assert_eq!(got, want);
        for name in ["leila.exe", "JustCity.exe", "kestrel-next.exe", "foxhound.exe", "sandbar.exe", "oceandrive.exe", "xmem.exe", "delusion.exe"] {
            assert!(is_runner_name(name), "{name}");
        }
        assert!(!is_runner_name("not-a-runner.exe"));
        assert!(!is_runner_name("Leila-Launcher.exe"));
    }

    #[test]
    fn different_pc_user_and_drive_detect_new_forks() {
        let t = tk::temp();
        let e = HostEnv {
            local_appdata: Some(tk::mkdir(t.path(), r"Users\other user\AppData\Local")),
            appdata: Some(tk::mkdir(t.path(), r"Users\other user\AppData\Roaming")),
            ..Default::default()
        };
        let la = e.local_appdata.clone().unwrap();
        tk::put(&la, r"kestrel-next\kestrel-next.exe", b"MZ");
        let pkg = tk::mkdir(t.path(), r"Games2\d\LarpCity");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        tk::put(&pkg, "BUILD.txt", "LarpCity v1.3.1 - Windows NVIDIA\n");
        let found = discover_with_drive(&e, std::slice::from_ref(&pkg), &mut |_| true);
        let mut got: Vec<(String, String)> = found.iter().map(|r| (r.launcher.clone(), r.exe.file_name().unwrap().to_string_lossy().into_owned())).collect();
        got.sort();
        assert_eq!(got, vec![("Kestrel Next".to_string(), "kestrel-next.exe".to_string()), ("larp".to_string(), "larp.exe".to_string())]);
    }
    #[test]
    fn package_bin_larp_exe_is_disambiguated_by_folder_and_build_name() {
        let t = tk::temp();
        let e = env(t.path());
        let profiles = rc::launcher_profiles();
        let cases = [
            ("pkg-cnf", "CNF-Larp", "CNF-Larp v1.0 - Windows NVIDIA\n", "cnf", "CNF"),
            ("pkg-slop", "LARPSLOP", "LARPSLOP v1.0\n", "larpslop", "LARPSLOP"),
            ("pkg-neo", "larp-neo", "LarpCity Neo v1.0\n", "larpcity-neo", "LarpCity Neo"),
            ("pkg-delusion", "Delusion", "Delusion v1.0\n", "delusion", "Delusion"),
            ("pkg-gimzzy", "GimzzyLarp", "Gimzzy v1.0\n", "gimzzy", "Gimzzy"),
            ("pkg-larpcity", "LarpCity", "LarpCity v1.3.1 - Windows NVIDIA\n", "larpcity", "larp"),
            ("pkg-plain", "pkg", "something v1\n", "larpcity", "larp"),
        ];
        for (dir, _, build, want_id, want_launcher) in cases {
            let pkg = tk::mkdir(t.path(), dir);
            tk::put(&pkg, r"bin\larp.exe", b"MZ");
            tk::put(&pkg, "BUILD.txt", build);
            let found = discover_with_drive(&e, std::slice::from_ref(&pkg), &mut |_| true);
            assert_eq!(found.len(), 1, "{dir}");
            assert_eq!(found[0].launcher, want_launcher, "{dir}");
            let prof = rc::identify(&profiles, &found[0].launcher, "larp", None);
            assert_eq!(prof.map(|p| p.id.as_str()), Some(want_id), "{dir}");
        }
        // The folder name alone disambiguates when BUILD.txt is absent or generic.
        let pkg = tk::mkdir(t.path(), "pkg-cnf2");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        tk::put(&pkg, "game-dir.txt", "C:\\Games\\g");
        assert_eq!(package_launcher(&pkg, &profiles), "larp");
        let pkg2 = tk::mkdir(t.path(), "CNF-Larp");
        tk::put(&pkg2, r"bin\larp.exe", b"MZ");
        tk::put(&pkg2, "game-dir.txt", "C:\\Games\\g");
        assert_eq!(package_launcher(&pkg2, &profiles), "CNF");
        assert_eq!(rc::identify(&profiles, "CNF", "larp", None).unwrap().id, "cnf");
    }

}
