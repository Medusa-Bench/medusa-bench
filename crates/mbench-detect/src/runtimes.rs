// SPDX-License-Identifier: GPL-3.0-or-later
//! N14/N5: the VIctory-family runtime view. Turns detected runners plus the
//! launcher profiles into one list ("Run with" picker, `mbench runtimes`) and a
//! launch plan (exe, arguments, mods folder, data root) taken from the profile,
//! never from a hard-coded path. Read-only: path arithmetic and plain-file checks.

use crate::compat::{self, CompatEntry};
use crate::fsread::{is_plain_dir, is_plain_file};
use crate::runners::plain_chain;
use crate::scan::HostEnv;
use mbench_runtime::compat as rc;
use mbench_runtime::exe_pins::{self, ExePin, ExeVerdict};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// One runtime the user can run with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeInfo {
    /// Profile id, or "unknown-family" for a runner no profile names.
    pub id: String,
    pub display: String,
    pub exe: PathBuf,
    pub version: Option<String>,
    pub game_build: Option<String>,
    /// "supported", "untested" or "family-compatible, untested".
    pub status: String,
    pub launch: String,
    pub mods_dir: PathBuf,
    pub portable: bool,
    /// The data root to use (folder holding `data`), when one exists.
    pub data_root: Option<PathBuf>,
    pub vicehook: String,
}

fn status_text(verdict: rc::Status, prof: Option<&rc::LauncherProfile>) -> &'static str {
    match verdict {
        rc::Status::Supported => "supported",
        rc::Status::Unsupported => "unsupported",
        rc::Status::Untested => if prof.is_some() { "untested" } else { "family-compatible, untested" },
    }
}

/// How to start a runtime for one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchPlan {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub mods_dir: PathBuf,
    pub data_root: Option<PathBuf>,
}

fn resolve_root(env: &HostEnv, exe_dir: &Path, spec: &str) -> Option<PathBuf> {
    let (base, rel) = spec.split_once(':')?;
    let b = match base {
        "exe" => exe_dir.to_path_buf(),
        "local" => env.local_appdata.clone()?,
        "roaming" => env.appdata.clone()?,
        _ => return None,
    };
    let p = if rel.is_empty() { b } else { b.join(rel) };
    // A root is the folder that holds `data`; beside the exe that is its folder or its parent (package layout).
    if is_plain_dir(&p.join("data")) {
        return Some(p);
    }
    if base == "exe" {
        return p.parent().filter(|q| is_plain_dir(&q.join("data"))).map(Path::to_path_buf);
    }
    None
}

/// The runtime view of one detected install.
pub fn info_for(env: &HostEnv, e: &CompatEntry, profiles: &[rc::LauncherProfile]) -> RuntimeInfo {
    let prof = e.profile.as_ref().and_then(|id| profiles.iter().find(|p| &p.id == id));
    let exe_dir = e.exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let (display, launch, mods, flag, roots, vh) = match prof {
        Some(p) => (p.display.clone(), p.launch.clone(), p.mods_dir.clone(), p.portable_flag.clone(), p.data_roots.clone(), p.vicehook.clone()),
        None => (e.exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), "detect".into(), "mods".into(), None, vec!["exe:".into()], "untested".into()),
    };
    let portable = flag.as_ref().is_some_and(|f| is_plain_file(&exe_dir.join(f)));
    let mut data_root = None;
    // Portable: only the folder beside the exe counts; otherwise first existing root.
    for spec in &roots {
        if portable && !spec.starts_with("exe:") {
            continue;
        }
        if let Some(r) = resolve_root(env, &exe_dir, spec) {
            data_root = Some(r);
            break;
        }
    }
    let status = status_text(e.verdict.status, prof);
    RuntimeInfo { id: e.profile.clone().unwrap_or_else(|| "unknown-family".into()), display, exe: e.exe.clone(), version: e.version.clone(), game_build: e.game_build.clone(), status: status.into(), launch, mods_dir: exe_dir.join(mods), portable, data_root, vicehook: vh }
}

/// The truthful compatibility status behind a runtime: the matrix verdict,
/// note and director/pins tier. `Unsupported` stays unsupported (never
/// collapsed into "untested").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeStatus {
    /// "supported", "untested", "unsupported" or "family-compatible, untested".
    pub status: String,
    /// The matrix verdict status.
    pub verdict: rc::Status,
    pub pins: String,
    pub native_table: String,
    pub director: String,
    pub last_verified: String,
    pub note: String,
    /// No profile matched; the generic family detection applies.
    pub family_compatible: bool,
}

/// The truthful status and matrix note for a detected runtime.
pub fn status_of(r: &RuntimeInfo) -> RuntimeStatus {
    let profiles = rc::launcher_profiles();
    let prof = profiles.iter().find(|p| p.id == r.id);
    let v = rc::classify(&rc::matrix(), prof.map(|p| p.id.as_str()), r.version.as_deref(), r.game_build.as_deref());
    let status = status_text(v.status, prof);
    RuntimeStatus { status: status.into(), verdict: v.status, pins: v.pins, native_table: v.native_table, director: v.director, last_verified: v.last_verified, note: v.note, family_compatible: status == "family-compatible, untested" }
}

impl RuntimeInfo {
    /// The matrix verdict, note and director/pins tier behind `status`.
    pub fn status_detail(&self) -> RuntimeStatus {
        status_of(self)
    }
}

/// Every detected runtime from a completed scan: packages and portable runner
/// folders (VODKA) alike, plus the configured benchmark copy under the
/// per-user store when it is a plain marked package (P1-10). This is the entry
/// callers with a `ScanResult` use.
pub fn list_scan(env: &HostEnv, res: &crate::scan::ScanResult) -> Vec<RuntimeInfo> {
    let mut roots = res.runner_roots();
    if let Some(b) = crate::scan::configured_bench_copy(env) {
        let key = crate::paths::cmp_form(&b.to_string_lossy());
        if !roots.iter().any(|r| crate::paths::cmp_form(&r.to_string_lossy()) == key) {
            roots.push(b);
        }
    }
    list_roots(env, &roots)
}

/// Every detected runtime from larp packages (old entry; a caller holding a
/// `ScanResult` should use [`list_scan`] so portable runner folders count).
pub fn list(env: &HostEnv, packages: &[PathBuf]) -> Vec<RuntimeInfo> {
    let mut roots = packages.to_vec();
    if let Some(b) = crate::scan::configured_bench_copy(env) {
        let key = crate::paths::cmp_form(&b.to_string_lossy());
        if !roots.iter().any(|r| crate::paths::cmp_form(&r.to_string_lossy()) == key) {
            roots.push(b);
        }
    }
    list_roots(env, &roots)
}

fn list_roots(env: &HostEnv, roots: &[PathBuf]) -> Vec<RuntimeInfo> {
    let profiles = rc::launcher_profiles();
    let mut seen: Vec<String> = Vec::new();
    let unique: Vec<PathBuf> = roots
        .iter()
        .filter(|r| {
            let k = crate::paths::cmp_form(&r.to_string_lossy());
            if seen.contains(&k) {
                false
            } else {
                seen.push(k);
                true
            }
        })
        .cloned()
        .collect();
    compat::detect_all(env, &unique).iter().map(|e| info_for(env, e, &profiles)).collect()
}

/// The launch plan for a runtime and the game exe. `console` is the console profile name.
/// Arguments come from the profile's `run_args` template (never code per launcher).
pub fn launch_plan(info: &RuntimeInfo, game_exe: &Path, console: &str) -> LaunchPlan {
    let profiles = rc::launcher_profiles();
    launch_plan_with(&profiles, info, game_exe, console)
}

/// [`launch_plan`] against an explicit profile list (the embedded one in production).
pub fn launch_plan_with(profiles: &[rc::LauncherProfile], info: &RuntimeInfo, game_exe: &Path, console: &str) -> LaunchPlan {
    let game = game_exe.to_string_lossy();
    let args = match profiles.iter().find(|p| p.id == info.id) {
        Some(p) => rc::launch_args(p, &game, console),
        None => Vec::new(),
    };
    LaunchPlan { exe: info.exe.clone(), args, mods_dir: info.mods_dir.clone(), data_root: info.data_root.clone() }
}


/// Why a detected runtime cannot be started as a forwarded runner (`--runtime`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchBlock {
    /// No verified launch path yet (profile launch kind "detect", or unknown family).
    DetectOnly,
    /// A launch template this harness does not execute yet.
    TemplateUnsupported,
    /// A direct larp-style profile: used through a benchmark copy, never forwarded as a runner.
    NotRunner,
    /// A runner without its own data folder beside the program (portable layout).
    NotPortable,
    /// The runner exe hash is not on the pin list.
    Unpinned,
    /// The runner exe cannot be read/hashed.
    Unreadable,
}

impl LaunchBlock {
    /// One plain sentence for the launcher (no path, no flag).
    pub fn plain(self) -> &'static str {
        match self {
            LaunchBlock::DetectOnly => "Detected - not launchable with this launcher",
            LaunchBlock::TemplateUnsupported => "Runner launch is not wired into this build - not launchable",
            LaunchBlock::NotRunner => "Game install - make a benchmark copy to run with it",
            LaunchBlock::NotPortable => "Runner has no portable data folder beside it - not launchable yet",
            LaunchBlock::Unpinned => "Runner build is not a pinned version - not launchable with this launcher",
            LaunchBlock::Unreadable => "Runner program cannot be read - not launchable",
        }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// The one launchability rule for a forwarded runner (`launch == "run"`), shared by the
/// launcher screens and `resolve_runtime`: a known profile with a wired launch template, its
/// own data folder beside the exe, and an exe hash pinned in `pins` (or `allow_unpinned`).
/// Read-only; hashes the exe. Direct and detect-only profiles are never forwarded runners.
pub fn runner_block_with(r: &RuntimeInfo, pins: &[ExePin], allow_unpinned: bool) -> Result<(), LaunchBlock> {
    if r.launch == "detect" {
        return Err(LaunchBlock::DetectOnly);
    }
    let profiles = rc::launcher_profiles();
    let Some(prof) = profiles.iter().find(|p| p.id == r.id) else { return Err(LaunchBlock::DetectOnly) };
    match prof.launch.as_str() {
        "run" => {}
        "detect" => return Err(LaunchBlock::DetectOnly),
        _ => return Err(LaunchBlock::NotRunner),
    }
    if !rc::launch_supported(prof) {
        return Err(LaunchBlock::TemplateUnsupported);
    }
    if r.data_root.as_deref().is_none_or(|d| !r.exe.parent().is_some_and(|p| same_path(d, p))) {
        return Err(LaunchBlock::NotPortable);
    }
    let Ok((sha, _)) = crate::fsread::sha256_file(&r.exe, None) else { return Err(LaunchBlock::Unreadable) };
    match exe_pins::decide(pins, &sha, allow_unpinned) {
        ExeVerdict::Refused => Err(LaunchBlock::Unpinned),
        _ => Ok(()),
    }
}

/// [`runner_block_with`] without the command-line unpinned override (the launcher never allows it).
pub fn runner_block(r: &RuntimeInfo, pins: &[ExePin]) -> Result<(), LaunchBlock> {
    runner_block_with(r, pins, false)
}

/// May `r` be saved as the default runtime and reported as the active default? Detect-only rows
/// and blocked runners are never valid; direct profiles (a benchmark copy) stay valid.
pub fn default_allowed(r: &RuntimeInfo, pins: &[ExePin]) -> bool {
    if r.launch == "detect" {
        return false;
    }
    match r.launch.as_str() {
        "run" => runner_block(r, pins).is_ok(),
        _ => true,
    }
}

/// The game exe a runner names: `launcher-config.json` beside the exe (portable) or under
/// `%APPDATA%\app.skuza.vodka`, key `paths.gameDir`, else `game-dir.txt` beside the exe or its
/// parent. Every path is validated (fixed drive, plain chain) and the game exe must exist.
pub fn runner_game_exe(exe: &Path, env: &HostEnv) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let mut drive_ok = crate::sys::drive_is_fixed;
    let mut cfg_files: Vec<PathBuf> = vec![dir.join("launcher-config.json")];
    if let Some(ad) = env.appdata.as_ref() {
        cfg_files.push(ad.join(r"app.skuza.vodka\launcher-config.json"));
    }
    for cfg in cfg_files {
        if let Some(gd) = game_dir_from_json(&cfg, &mut drive_ok) {
            if let Some(exe) = game_exe_in(&gd, &mut drive_ok) {
                return Some(exe);
            }
        }
    }
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(parent) = dir.parent() {
        dirs.push(parent.to_path_buf());
    }
    for d in dirs {
        let p = d.join("game-dir.txt");
        let Ok(b) = crate::fsread::read_capped(&p, crate::fsread::TEXT_CAP) else { continue };
        let Some(t) = crate::fsread::decode_text(&b) else { continue };
        let Some(raw) = t.lines().next().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        if let Some(gd) = checked_path(raw, &mut drive_ok) {
            if let Some(exe) = game_exe_in(&gd, &mut drive_ok) {
                return Some(exe);
            }
        }
    }
    None
}

fn checked_path(raw: &str, drive_ok: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    if raw.trim() != raw || raw.contains(['\r', '\n', '\0']) {
        return None;
    }
    // Normalize like run-test.ps1 (Get-BenchConfigPath): trailing separators
    // are trimmed before component validation, so `gameDir` values written
    // with a trailing slash are accepted in both implementations.
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let v = crate::paths::validate_fixed_path(trimmed, drive_ok).ok()?;
    if v[3..].split(['\\', '/']).any(|c| c.is_empty() || c == "." || c.ends_with('.') || c.ends_with(' ')) {
        return None;
    }
    Some(PathBuf::from(v))
}

fn game_dir_from_json(path: &Path, drive_ok: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    if !is_plain_file(path) || !plain_chain(path) {
        return None;
    }
    let b = crate::fsread::read_capped(path, 64 * 1024).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
    let s = v.get("paths")?.get("gameDir")?.as_str()?;
    checked_path(s, drive_ok)
}

fn game_exe_in(game_dir: &Path, _drive_ok: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    let gd = crate::guard::resolve(game_dir);
    if !is_plain_dir(&gd) || !plain_chain(&gd) {
        return None;
    }
    let exe = gd.join(crate::GAME_EXE_NAME);
    (is_plain_file(&exe) && plain_chain(&exe)).then_some(exe)
}

/// The state file that holds the player's default runtime (the exe path, one line).
pub const DEFAULT_FILE: &str = "default-runtime.txt";

/// The word the pages show for a runtime's status: only a live-verified one is "Pinned".
pub fn status_label(r: &RuntimeInfo) -> &'static str {
    match r.status.as_str() {
        "supported" => "Pinned",
        "unsupported" => "Unsupported",
        "family-compatible, untested" => "Family-compatible, untested",
        _ => "Untested",
    }
}

/// The default runtime's exe saved in `state_dir`, if any (a missing or odd file gives `None`).
pub fn read_default(state_dir: &Path) -> Option<PathBuf> {
    let p = state_dir.join(DEFAULT_FILE);
    let b = crate::fsread::read_capped(&p, 4096).ok()?;
    let t = String::from_utf8(b).ok()?;
    let l = t.lines().next()?.trim();
    (!l.is_empty() && !l.contains('\0')).then(|| PathBuf::from(l))
}

/// Remember `exe` as the default runtime (a small state file, replaced atomically).
pub fn write_default(state_dir: &Path, exe: &Path) -> Result<(), crate::out::OutErr> {
    crate::out::put_state_file(state_dir, DEFAULT_FILE, format!("{}\n", exe.display()).as_bytes())
}

/// The result of reading `default-runtime.txt` against the detected runtimes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DefaultRuntime {
    /// No default was saved (or the file holds no usable path).
    Missing,
    /// The saved exe still exists and is one of the detected runtimes.
    Valid { exe: PathBuf, index: usize },
    /// The saved exe is gone or no longer detected: the saved choice is stale.
    Stale { exe: PathBuf },
}

impl DefaultRuntime {
    /// Index into the detected runtime list when the saved choice is valid.
    pub fn index(&self) -> Option<usize> {
        match self {
            DefaultRuntime::Valid { index, .. } => Some(*index),
            _ => None,
        }
    }

    /// The saved exe path, when a default was saved.
    pub fn exe(&self) -> Option<&Path> {
        match self {
            DefaultRuntime::Missing => None,
            DefaultRuntime::Valid { exe, .. } | DefaultRuntime::Stale { exe } => Some(exe.as_path()),
        }
    }

    /// True when a saved default no longer exists or is not detected any more.
    pub fn is_stale(&self) -> bool {
        matches!(self, DefaultRuntime::Stale { .. })
    }
}

/// Read `default-runtime.txt` and check it: the chosen runtime only when the
/// saved exe still exists, matches a detected runtime and is launchable (a
/// detect-only row or a blocked runner is stale, never a valid default). The
/// file format is unchanged.
pub fn read_default_validated_with(state_dir: &Path, runtimes: &[RuntimeInfo], pins: &[ExePin]) -> DefaultRuntime {
    let Some(exe) = read_default(state_dir) else { return DefaultRuntime::Missing };
    if is_plain_file(&exe) {
        if let Some(index) = index_of(runtimes, &exe) {
            if default_allowed(&runtimes[index], pins) {
                return DefaultRuntime::Valid { exe, index };
            }
        }
    }
    DefaultRuntime::Stale { exe }
}

/// [`read_default_validated_with`] using the compiled-in exe pins.
pub fn read_default_validated(state_dir: &Path, runtimes: &[RuntimeInfo]) -> DefaultRuntime {
    let pins = exe_pins::pins();
    read_default_validated_with(state_dir, runtimes, &pins)
}

/// Index of the runtime whose exe is `exe` (case-insensitive, as Windows paths are).
pub fn index_of(list: &[RuntimeInfo], exe: &Path) -> Option<usize> {
    list.iter().position(|r| same_path(&r.exe, exe))
}

/// One line for the picker and `mbench runtimes`.
pub fn line(r: &RuntimeInfo) -> String {
    format!(
        "{} {} [{}] {}{}{} - {}",
        r.display,
        r.version.as_deref().unwrap_or("version unknown"),
        r.status,
        r.exe.display(),
        if r.portable { " (portable)" } else { "" },
        if r.launch == "detect" { " (detect only)" } else { "" },
        r.mods_dir.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn host(t: &Path, tag: &str) -> HostEnv {
        HostEnv { local_appdata: Some(tk::mkdir(t, &format!("{tag}/la"))), appdata: Some(tk::mkdir(t, &format!("{tag}/ad"))), ..Default::default() }
    }

    #[test]
    fn larpcity_package_keeps_its_layout() {
        let t = tk::temp();
        let env = host(t.path(), "a");
        let pkg = tk::mkdir(t.path(), "pkg");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        tk::put(&pkg, "BUILD.txt", "LarpCity v1.3.1 - Windows NVIDIA\n");
        tk::mkdir(&pkg, "data");
        let l = list(&env, std::slice::from_ref(&pkg));
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].id.as_str(), l[0].launch.as_str(), l[0].status.as_str()), ("larpcity", "direct", "untested"));
        assert_eq!(l[0].mods_dir, pkg.join(r"bin\mods"));
        assert_eq!(l[0].data_root, Some(pkg.clone()));
        let p = launch_plan(&l[0], Path::new(r"X:\g\game.exe"), "series-s");
        assert!(p.args.is_empty());
    }

    #[test]
    fn vodka_normal_and_portable() {
        let t = tk::temp();
        let env = host(t.path(), "b");
        let (la, ad) = (env.local_appdata.clone().unwrap(), env.appdata.clone().unwrap());
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        tk::mkdir(&ad, r"app.skuza.vodka\data");
        let l = list(&env, &[]);
        assert_eq!(l.len(), 1);
        assert!(!l[0].portable);
        assert_eq!(l[0].data_root, Some(ad.join("app.skuza.vodka")));
        assert_eq!(l[0].mods_dir, la.join(r"VODKA\mods"));
        let plan = launch_plan(&l[0], Path::new(r"G:\game\game_scarlett_master.exe"), "series-s");
        assert_eq!(plan.args, ["run", r"G:\game\game_scarlett_master.exe", "--execute", "--console", "series-s"]);
        // portable: flag file beside the exe, data beside the exe; roaming data is ignored
        tk::put(&la, r"VODKA\vodka-portable.txt", b"");
        tk::mkdir(&la, r"VODKA\data");
        let l = list(&env, &[]);
        assert!(l[0].portable);
        assert_eq!(l[0].data_root, Some(la.join("VODKA")));
    }

    #[test]
    fn other_forks_and_unknown_runners_fail_closed() {
        let t = tk::temp();
        let env = host(t.path(), "c");
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"Ignition\g\gimzzy-larp.exe", b"MZ");
        tk::put(&la, r"XSEmu\runners\r\darner.exe", b"MZ");
        tk::put(&la, r"Ignition\z\aura.exe", b"MZ");
        let mut l = list(&env, &[]);
        l.sort_by(|a, b| a.id.cmp(&b.id));
        let got: Vec<(&str, &str)> = l.iter().map(|r| (r.id.as_str(), r.status.as_str())).collect();
        assert_eq!(got, [("darner", "untested"), ("gimzzy", "untested"), ("unknown-family", "family-compatible, untested")]);
        assert!(l.iter().all(|r| r.vicehook == "untested"));
    }

    #[test]
    fn different_pc_other_drive_other_user_no_presentmon() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), r"Users\zed\AppData\Local")), appdata: None, ..Default::default() };
        let pkg = tk::mkdir(t.path(), r"Games2\x\LarpCity");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        let l = list(&env, std::slice::from_ref(&pkg));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].exe, pkg.join(r"bin\larp.exe"));
        assert_eq!(l[0].data_root, None);
        assert!(!line(&l[0]).is_empty());
        // read-only: nothing created
        let before = tk::snapshot(t.path());
        let _ = list(&env, std::slice::from_ref(&pkg));
        assert_eq!(tk::snapshot(t.path()), before);
    }

    #[test]
    fn default_runtime_round_trips_and_odd_files_are_ignored() {
        let t = tk::temp();
        let st = tk::mkdir(t.path(), "state");
        assert_eq!(read_default(&st), None);
        write_default(&st, Path::new(r"D:\Games\VODKA\vodka.exe")).unwrap();
        assert_eq!(read_default(&st), Some(PathBuf::from(r"D:\Games\VODKA\vodka.exe")));
        write_default(&st, Path::new(r"E:\x\larp.exe")).unwrap();
        assert_eq!(read_default(&st), Some(PathBuf::from(r"E:\x\larp.exe")), "replaced");
        tk::put(&st, DEFAULT_FILE, "\n");
        assert_eq!(read_default(&st), None);
    }

    #[test]
    fn labels_and_lookup() {
        let t = tk::temp();
        let env = host(t.path(), "d");
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        let l = list(&env, &[]);
        assert_eq!(status_label(&l[0]), "Untested");
        assert_eq!(index_of(&l, Path::new(&l[0].exe.to_string_lossy().to_uppercase())), Some(0));
        assert_eq!(index_of(&l, Path::new(r"C:\none.exe")), None);
    }

    #[test]
    fn list_scan_finds_portable_and_normal_vodka() {
        let t = tk::temp();
        let env = host(t.path(), "ls");
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        let portable = tk::mkdir(t.path(), "portable-vodka");
        tk::put(&portable, "vodka.exe", b"MZ");
        tk::put(&portable, "vodka-portable.txt", b"");
        tk::mkdir(&portable, "data");
        let res = crate::scan::scan(std::slice::from_ref(&portable), crate::scan::Budget::default());
        assert!(res.packages.is_empty());
        assert_eq!(res.portables, vec![portable.clone()]);
        let l = list_scan(&env, &res);
        let mut got: Vec<(String, bool)> = l.iter().map(|r| (r.id.clone(), r.portable)).collect();
        got.sort();
        assert_eq!(got, vec![("vodka".to_string(), false), ("vodka".to_string(), true)]);
        assert_eq!(l.len(), 2);
        assert!(l.iter().any(|r| r.portable && r.data_root.as_deref() == Some(portable.as_path())));
        assert!(l.iter().any(|r| !r.portable && r.exe == la.join(r"VODKA\vodka.exe")));
    }

    #[test]
    fn unsupported_is_not_collapsed_and_status_carries_matrix_detail() {
        let t = tk::temp();
        let env = host(t.path(), "st");
        let profiles = rc::launcher_profiles();
        let exe = t.path().join(r"pkg\bin\larp.exe");
        let mut e = compat::CompatEntry { launcher: "larp".into(), exe: exe.clone(), profile: Some("larp-amd".into()), version: Some("1.3.1-amd-rc.1".into()), game_build: Some("1.0.2.1".into()), verdict: rc::classify(&rc::matrix(), Some("larp-amd"), Some("1.3.1-amd-rc.1"), Some("1.0.2.1")) };
        let info = info_for(&env, &e, &profiles);
        assert_eq!(info.status, "supported");
        assert_eq!(status_label(&info), "Pinned");
        let st = status_of(&info);
        assert_eq!((st.status.as_str(), st.verdict), ("supported", rc::Status::Supported));
        assert_eq!((st.pins.as_str(), st.director.as_str()), ("larp-testcopy-pins", "T2"));
        assert!(!st.note.is_empty() && !st.family_compatible);
        assert_eq!(info.status_detail(), st);
        // An unsupported verdict stays unsupported, never "untested".
        e.verdict = rc::Verdict { status: rc::Status::Unsupported, pins: "none".into(), native_table: "none".into(), director: "T0".into(), last_verified: String::new(), note: "unsupported build".into() };
        let u = info_for(&env, &e, &profiles);
        assert_eq!(u.status, "unsupported");
        assert_eq!(status_label(&u), "Unsupported");
        // An unknown family runner is family-compatible, untested, with its note.
        let unknown = RuntimeInfo { id: "unknown-family".into(), display: "aura".into(), exe: exe.clone(), version: None, game_build: None, status: "family-compatible, untested".into(), launch: "direct".into(), mods_dir: t.path().to_path_buf(), portable: false, data_root: None, vicehook: "untested".into() };
        assert_eq!(status_label(&unknown), "Family-compatible, untested");
        let us = status_of(&unknown);
        assert!(us.family_compatible && us.status == "family-compatible, untested");
        assert_eq!(us.note, "launcher not recognised");
    }

    fn pin_for(path: &Path, id: &str) -> ExePin {
        let (sha, _) = crate::fsread::sha256_file(path, None).unwrap();
        ExePin { id: id.into(), label: format!("{id} fixture"), sha256: sha }
    }

    #[test]
    fn default_runtime_validation_reports_valid_and_stale() {
        let t = tk::temp();
        let env = host(t.path(), "dv");
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        tk::put(&la, r"VODKA\vodka-portable.txt", b"");
        tk::mkdir(&la, r"VODKA\data");
        let l = list(&env, &[]);
        assert_eq!(l.len(), 1);
        let pins = [pin_for(&l[0].exe, "vodka")];
        let st = tk::mkdir(t.path(), "state");
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Missing);
        write_default(&st, &l[0].exe).unwrap();
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Valid { exe: l[0].exe.clone(), index: 0 });
        // Unpinned (the compiled-in pins do not match this fixture): not a valid default.
        assert_eq!(read_default_validated(&st, &l), DefaultRuntime::Stale { exe: l[0].exe.clone() });
        // Saved exe exists but is no longer a detected runtime: stale.
        let other = tk::put(t.path(), r"other\larp.exe", b"MZ");
        write_default(&st, &other).unwrap();
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Stale { exe: other });
        // Saved exe was deleted: stale.
        write_default(&st, &l[0].exe).unwrap();
        tk::rmfile(&l[0].exe);
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Stale { exe: l[0].exe.clone() });
        tk::put(&st, DEFAULT_FILE, "\n");
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Missing);
    }

    #[test]
    fn b9_detect_only_and_blocked_runners_are_never_a_valid_default() {
        let t = tk::temp();
        let env = host(t.path(), "b9");
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"Leila\leila.exe", b"MZ-detect");
        let l = list(&env, &[]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].launch, "detect");
        let pins = [pin_for(&l[0].exe, "leila")];
        assert!(!default_allowed(&l[0], &pins));
        let st = tk::mkdir(t.path(), "state");
        write_default(&st, &l[0].exe).unwrap();
        assert_eq!(read_default_validated_with(&st, &l, &pins), DefaultRuntime::Stale { exe: l[0].exe.clone() });
        // A non-portable runner fixture is never a valid default either.
        tk::put(&la, r"VODKA\vodka.exe", b"MZ-vodka");
        let mut l2 = list(&env, &[]);
        l2.sort_by(|a, b| a.id.cmp(&b.id));
        let v = l2.iter().find(|r| r.id == "vodka").unwrap();
        let vpins = [ExePin { id: "vodka".into(), label: "VODKA fixture".into(), sha256: crate::fsread::sha256_bytes(b"MZ-vodka") }];
        assert!(!v.portable);
        assert_eq!(runner_block(v, &vpins), Err(LaunchBlock::NotPortable));
        write_default(&st, &v.exe).unwrap();
        assert_eq!(read_default_validated_with(&st, &l2, &vpins), DefaultRuntime::Stale { exe: v.exe.clone() });
    }

    #[test]
    fn b4_runner_launchability_is_shared_and_checked_on_real_fixtures() {
        let t = tk::temp();
        let env = host(t.path(), "b4");
        let la = env.local_appdata.clone().unwrap();
        let exe = tk::put(&la, r"VODKA\vodka.exe", b"MZ-vodka");
        tk::put(&la, r"VODKA\vodka-portable.txt", b"");
        tk::mkdir(&la, r"VODKA\data");
        let v = list(&env, &[]).remove(0);
        let pinned = [pin_for(&exe, "vodka")];
        let wrong = [ExePin { id: "vodka".into(), label: "other build".into(), sha256: "0".repeat(64) }];
        assert!(v.portable && v.data_root.as_deref() == Some(la.join("VODKA").as_path()));
        assert_eq!(runner_block(&v, &pinned), Ok(()));
        assert!(default_allowed(&v, &pinned));
        assert_eq!(runner_block(&v, &wrong), Err(LaunchBlock::Unpinned));
        assert!(!default_allowed(&v, &wrong));
        assert_eq!(runner_block_with(&v, &wrong, true), Ok(()), "the CLI override is explicit; the launcher never passes it");
        // Non-portable VODKA (data folder only in %APPDATA%): not launchable even when pinned.
        let t2 = tk::temp();
        let env2 = host(t2.path(), "b4np");
        let la2 = env2.local_appdata.clone().unwrap();
        let ad2 = env2.appdata.clone().unwrap();
        let exe2 = tk::put(&la2, r"VODKA\vodka.exe", b"MZ-vodka");
        tk::mkdir(&ad2, r"app.skuza.vodka\data");
        let v2 = list(&env2, &[]).remove(0);
        assert!(!v2.portable);
        assert_eq!(runner_block(&v2, &[pin_for(&exe2, "vodka")]), Err(LaunchBlock::NotPortable));
        // A direct larp package is not a forwarded runner.
        let t3 = tk::temp();
        let env3 = host(t3.path(), "b4d");
        let pkg = tk::mkdir(t3.path(), "pkg/Larp");
        tk::put(&pkg, r"bin\larp.exe", b"MZ-larp");
        tk::put(&pkg, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
        let d = list(&env3, std::slice::from_ref(&pkg)).remove(0);
        assert_eq!(d.launch, "direct");
        assert_eq!(runner_block(&d, &[]), Err(LaunchBlock::NotRunner));
        // The readable note is plain ASCII and names no path or flag.
        for b in [LaunchBlock::DetectOnly, LaunchBlock::TemplateUnsupported, LaunchBlock::NotRunner, LaunchBlock::NotPortable, LaunchBlock::Unpinned, LaunchBlock::Unreadable] {
            let n = b.plain();
            assert!(n.is_ascii() && !n.contains('\\') && !n.contains('/') && !n.contains("--"), "{n}");
        }
    }

    #[test]
    fn runner_game_exe_comes_from_the_runners_own_config_or_game_dir_txt() {
        let t = tk::temp();
        let env = host(t.path(), "gd");
        let la = env.local_appdata.clone().unwrap();
        let exe = tk::put(&la, r"VODKA\vodka.exe", b"MZ-vodka");
        let game = tk::mkdir(t.path(), "Game/Content");
        let game_exe = tk::put(&game, crate::GAME_EXE_NAME, b"MZ-game");
        assert!(runner_game_exe(&exe, &env).is_none());
        // launcher-config.json beside the exe: paths.gameDir.
        let cfg = format!(r#"{{"paths":{{"gameDir":{}}}}}"#, serde_json::to_string(&game.to_string_lossy()).unwrap());
        tk::put(&la, r"VODKA\launcher-config.json", cfg);
        assert_eq!(runner_game_exe(&exe, &env), Some(crate::guard::resolve(&game_exe)));
        // game-dir.txt beside the exe works too (config first, then game-dir.txt).
        let t2 = tk::temp();
        let env2 = host(t2.path(), "gd2");
        let la2 = env2.local_appdata.clone().unwrap();
        let exe2 = tk::put(&la2, r"VODKA\vodka.exe", b"MZ-vodka");
        let game2 = tk::mkdir(t2.path(), "Game");
        let game_exe2 = tk::put(&game2, crate::GAME_EXE_NAME, b"MZ-game");
        tk::put(&la2, r"VODKA\game-dir.txt", game2.to_string_lossy().as_bytes());
        assert_eq!(runner_game_exe(&exe2, &env2), Some(crate::guard::resolve(&game_exe2)));
        // A missing game exe is not accepted.
        let t3 = tk::temp();
        let env3 = host(t3.path(), "gd3");
        let la3 = env3.local_appdata.clone().unwrap();
        let exe3 = tk::put(&la3, r"VODKA\vodka.exe", b"MZ-vodka");
        let game3 = tk::mkdir(t3.path(), "Game");
        tk::put(&la3, r"VODKA\game-dir.txt", game3.to_string_lossy().as_bytes());
        assert!(runner_game_exe(&exe3, &env3).is_none());
        // P4: a trailing separator is trimmed before validation, like run-test.ps1.
        let t4 = tk::temp();
        let env4 = host(t4.path(), "gd4");
        let la4 = env4.local_appdata.clone().unwrap();
        let exe4 = tk::put(&la4, r"VODKA\vodka.exe", b"MZ-vodka");
        let game4 = tk::mkdir(t4.path(), "Game");
        let game_exe4 = tk::put(&game4, crate::GAME_EXE_NAME, b"MZ-game");
        let with_sep = format!("{}\\", game4.display());
        tk::put(&la4, r"VODKA\game-dir.txt", with_sep.as_bytes());
        let want4 = crate::guard::resolve(&game_exe4);
        assert_eq!(runner_game_exe(&exe4, &env4), Some(want4.clone()), "trailing backslash is trimmed");
        // launcher-config.json gameDir with a trailing separator (forward slash form too).
        let cfg4 = format!(r#"{{"paths":{{"gameDir":{}}}}}"#, serde_json::to_string(&with_sep).unwrap());
        tk::put(&la4, r"VODKA\launcher-config.json", cfg4);
        assert_eq!(runner_game_exe(&exe4, &env4), Some(want4.clone()), "json gameDir trailing backslash is trimmed");
        let fwd = format!("{}/", game4.to_string_lossy().replace('\\', "/"));
        let cfg5 = format!(r#"{{"paths":{{"gameDir":{}}}}}"#, serde_json::to_string(&fwd).unwrap());
        tk::put(&la4, r"VODKA\launcher-config.json", cfg5);
        assert_eq!(runner_game_exe(&exe4, &env4), Some(want4), "json gameDir trailing slash is trimmed");
    }

    #[test]
    fn known_forks_detect_with_profiles_and_stay_detection_only() {
        let t = tk::temp();
        let env = host(t.path(), "kf");
        let la = env.local_appdata.clone().unwrap();
        let ad = env.appdata.clone().unwrap();
        tk::put(&la, r"Clancy\clancy.exe", b"MZ");
        tk::put(&la, r"JustCity\JustCity.exe", b"MZ");
        tk::put(&la, r"Leila\leila.exe", b"MZ");
        tk::put(&la, r"Thanos Larp\bin\thanos larp.exe", b"MZ");
        tk::put(&la, r"CNF-Larp\bin\larp.exe", b"MZ");
        tk::put(&la, r"larp-neo\bin\larp.exe", b"MZ");
        tk::put(&la, r"revictory\victory.exe", b"MZ");
        tk::put(&la, r"victory\victory.exe", b"MZ");
        tk::put(&la, r"VIctoryBogdy\victory-amd.exe", b"MZ");
        tk::put(&ad, r"GimzzyLarp\bin\larp.exe", b"MZ");
        let mut l = list(&env, &[]);
        l.sort_by(|a, b| a.id.cmp(&b.id));
        let got: Vec<(&str, &str, &str, &str)> = l.iter().map(|r| (r.id.as_str(), r.display.as_str(), r.status.as_str(), r.launch.as_str())).collect();
        assert_eq!(
            got,
            [
                ("bogdy", "VIctory-Bogdy", "untested", "detect"),
                ("clancy", "Clancy", "untested", "detect"),
                ("cnf", "CNF", "untested", "detect"),
                ("gimzzy", "Gimzzy", "untested", "detect"),
                ("justcity", "JustCity", "untested", "detect"),
                ("larpcity-neo", "LarpCity Neo", "untested", "detect"),
                ("leila", "Leila", "untested", "detect"),
                ("revictory", "ReVIctory", "untested", "detect"),
                ("thanos", "Thanos Larp", "untested", "detect"),
                ("victory", "VIctory", "untested", "detect"),
            ]
        );
        assert!(l.iter().all(|r| r.vicehook == "untested" && status_label(r) == "Untested"));
        assert!(l.iter().all(|r| line(r).contains("(detect only)") && line(r).contains("[untested]")));
    }

    #[test]
    fn fork_data_roots_come_from_the_profile_not_the_exe_folder() {
        let t = tk::temp();
        let env = host(t.path(), "dr");
        let la = env.local_appdata.clone().unwrap();
        tk::mkdir(&la, r"Leila\data");
        let pkg = tk::mkdir(t.path(), r"Games2\leila");
        tk::put(&pkg, "leila.exe", b"MZ");
        let l = list(&env, std::slice::from_ref(&pkg));
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].id, "leila");
        assert_eq!(l[0].data_root.as_deref(), Some(la.join("Leila").as_path()));
        assert_eq!(l[0].mods_dir, pkg.join("mods"));
    }

    #[test]
    fn a_run_template_profile_plans_its_args_without_code_changes() {
        let raw = r#"{"profiles":[{"id":"runnerx","display":"Runner X","launcher_names":["Runner X"],"exe_stems":["runnerx"],"build_channels":[],"version_sources":["pe"],"tier":"T0","family":true,"launch":"run","mods_dir":"mods","portable_flag":"runnerx-portable.txt","search_roots":[],"data_roots":["exe:"],"vicehook":"untested","run_args":["launch","{game}","--profile","{console}"]}]}"#;
        let profiles = rc::parse_profiles(raw).unwrap();
        let info = RuntimeInfo { id: "runnerx".into(), display: "Runner X".into(), exe: PathBuf::from(r"E:\x\runnerx.exe"), version: None, game_build: None, status: "untested".into(), launch: "run".into(), mods_dir: PathBuf::from(r"E:\x\mods"), portable: true, data_root: Some(PathBuf::from(r"E:\x")), vicehook: "untested".into() };
        let plan = launch_plan_with(&profiles, &info, Path::new(r"G:\game\game_scarlett_master.exe"), "series-s");
        assert_eq!(plan.args, ["launch", r"G:\game\game_scarlett_master.exe", "--profile", "series-s"]);
        assert_eq!(plan.mods_dir, info.mods_dir);
        assert_eq!(plan.data_root, info.data_root);
        assert!(launch_plan_with(&rc::launcher_profiles(), &info, Path::new(r"G:\game\game.exe"), "series-s").args.is_empty(), "not an embedded profile: fail closed");
    }
    #[test]
    fn p1_p3_detect_rows_are_never_launchable_even_with_allow_unpinned() {
        let t = tk::temp();
        let env = host(t.path(), "p13");
        let la = env.local_appdata.clone().unwrap();
        for p in [
            r"Clancy\clancy.exe",
            r"Darner\darner.exe",
            r"jaxe\jaxe.exe",
            r"victory\victory.exe",
            r"larp-neo\bin\larp.exe",
            r"larpslop\bin\larp.exe",
            r"vespera\bin\vespera.exe",
            r"kestrel\kestrel.exe",
            r"kestrel-next\kestrel-next.exe",
            r"Thanos Larp\bin\Thanos Larp.exe",
            r"MiniXS\MiniXS.exe",
            r"CNF-Larp\bin\larp.exe",
            r"delusion\bin\larp.exe",
        ] {
            tk::put(&la, p, b"MZ");
        }
        let l = list(&env, &[]);
        let mut seen = Vec::new();
        for r in &l {
            if matches!(r.id.as_str(), "clancy" | "darner" | "jaxe" | "victory" | "larpcity-neo" | "larpslop" | "vespera" | "kestrel" | "kestrel-next" | "thanos" | "minixs" | "cnf" | "delusion") {
                seen.push(r.id.clone());
                assert_eq!(r.launch, "detect", "{}", r.id);
                assert_eq!(runner_block_with(r, &[], false), Err(LaunchBlock::DetectOnly), "{}", r.id);
                assert_eq!(runner_block_with(r, &[], true), Err(LaunchBlock::DetectOnly), "{}", r.id);
                assert!(!default_allowed(r, &[]), "{}", r.id);
            }
        }
        seen.sort();
        for want in ["clancy", "darner", "jaxe", "victory", "larpcity-neo", "larpslop", "vespera", "kestrel", "kestrel-next", "thanos", "minixs", "cnf", "delusion"] {
            assert!(seen.iter().any(|s| s == want), "{want}: {seen:?}");
        }
    }

    #[test]
    fn portwatch_detect_rows_are_never_launchable() {
        let t = tk::temp();
        let env = host(t.path(), "pw");
        let la = env.local_appdata.clone().unwrap();
        for p in [
            r"VIctory-NVIDIA\victory-nvidia.exe",
            r"Port Gellhorn\port-gellhorn.exe",
            r"DexNom\dexnom.exe",
            r"Kelvaroq\kelvaroq.exe",
            r"NVIctory\nvictory.exe",
            r"ZETTROX\zettrox.exe",
            r"Sixth Star\sixth-star.exe",
            r"VictoryX\revive.exe",
            r"hyphennn\victory-gta6.exe",
            r"VItoriaBr\vitoriabr.exe",
            r"Tequesta\tequesta.exe",
            r"XCL\xcl.exe",
            r"LNX-xsp\lnx-xsp.exe",
        ] {
            tk::put(&la, p, b"MZ");
        }
        let l = list(&env, &[]);
        let mut seen = Vec::new();
        for r in &l {
            if matches!(r.id.as_str(), "victory-nvidia" | "port-gellhorn" | "dexnom" | "kelvaroq" | "nvictory" | "zettrox" | "sixth-star" | "revive" | "victory-gta6" | "vitoriabr" | "tequesta" | "xcl" | "lnx-victory") {
                seen.push(r.id.clone());
                assert_eq!(r.launch, "detect", "{}", r.id);
                assert_eq!(r.status, "untested", "{}", r.id);
                assert_eq!(runner_block_with(r, &[], false), Err(LaunchBlock::DetectOnly), "{}", r.id);
                assert_eq!(runner_block_with(r, &[], true), Err(LaunchBlock::DetectOnly), "{}", r.id);
                assert!(!default_allowed(r, &[]), "{}", r.id);
            }
        }
        seen.sort();
        let want: Vec<String> = ["dexnom", "kelvaroq", "lnx-victory", "nvictory", "port-gellhorn", "revive", "sixth-star", "tequesta", "victory-gta6", "victory-nvidia", "vitoriabr", "xcl", "zettrox"].iter().map(|s| s.to_string()).collect();
        assert_eq!(seen, want);
    }

}
