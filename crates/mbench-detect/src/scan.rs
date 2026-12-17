// SPDX-License-Identifier: GPL-3.0-or-later
//! Package resolution (H03 §9 Stage 4, SR1, SR6) and the Stage 2 launcher
//! census. Metadata only: no file is opened until one package is chosen.
//! Reparse points, offline and recall-on-access entries are never followed.

use crate::fsread::{exists_nofollow, is_plain_dir, is_plain_file, meta, ATTR_SKIP};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Host locations, injected (SR11: tests never call `set_var`).
#[derive(Debug, Clone, Default)]
pub struct HostEnv {
    pub local_appdata: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    /// Fixed drive letters (`GetDriveTypeW == DRIVE_FIXED`).
    pub fixed_drives: Vec<char>,
    /// Optional launcher env overrides.
    pub minivi_home: Option<PathBuf>,
    pub xsemu_runners: Option<PathBuf>,
    pub darner_home: Option<PathBuf>,
}

pub const SKIP_NAMES: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "$recycle.bin",
    "system volume information",
    "node_modules",
    ".git",
    "shader-replace",
    "windowsapps",
    "appdata",
    "cache",
];

pub const MAX_DEPTH: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub entries: u64,
    pub time: Duration,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { entries: 200_000, time: Duration::from_secs(20) }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub packages: Vec<PathBuf>,
    /// Portable runner folders that are not larp packages (a VODKA folder with `vodka-portable.txt`).
    pub portables: Vec<PathBuf>,
    pub truncated: bool,
    pub entries: u64,
}

impl ScanResult {
    /// Every folder runner discovery should look in: the packages, then the portable runner folders.
    pub fn runner_roots(&self) -> Vec<PathBuf> {
        self.packages.iter().chain(self.portables.iter()).cloned().collect()
    }
}

/// The marker file of a portable VODKA folder (also the profile's portable flag).
pub const PORTABLE_MARKER: &str = "vodka-portable.txt";

/// Every portable flag file name the embedded launcher profiles declare, plus
/// the built-in VODKA marker (fail-safe if a profile row is missing it).
fn portable_markers() -> Vec<String> {
    let mut v = vec![PORTABLE_MARKER.to_string()];
    for f in mbench_runtime::compat::portable_markers(&mbench_runtime::compat::launcher_profiles()) {
        if !v.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
            v.push(f);
        }
    }
    v
}

/// The runtime exe names a larp package may use in `bin\`: the embedded runtime
/// profile's `exe_names`, plus the fixed `larp.exe` name (S1 package
/// recognition; the literal stays for the repo literal gate).
fn package_exe_names_for(profiles: &[mbench_runtime::compat::LauncherProfile], runtime_names: &[String]) -> Vec<String> {
    let mut names = vec!["larp.exe".to_string()];
    for n in runtime_names {
        if !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            names.push(n.clone());
        }
    }
    for p in profiles {
        if let Some(b) = &p.launch_block {
            for n in &b.exe_names {
                if !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                    names.push(n.clone());
                }
            }
        }
    }
    names
}

fn package_exe_names() -> Vec<String> {
    let runtime_names: Vec<String> = mbench_runtime::larp().exe_names.iter().map(|n| n.as_str().to_string()).collect();
    package_exe_names_for(&mbench_runtime::compat::launcher_profiles(), &runtime_names)
}

/// PLAN S1 package test: `bin\<runtime exe>` plus `BUILD.txt` or `game-dir.txt`.
pub fn is_package(dir: &Path) -> bool {
    is_plain_dir(&dir.join("bin"))
        && package_exe_names().iter().any(|n| is_plain_file(&dir.join("bin").join(n)))
        && (is_plain_file(&dir.join("BUILD.txt")) || is_plain_file(&dir.join("game-dir.txt")))
}

/// S-GENERIC (rule 12, G2): a bin-layout package whose engine exe is not
/// `larp.exe`: `bin\` a plain folder, `BUILD.txt` or `game-dir.txt` a plain
/// file (BUILD.txt alone may be absent: the version label is then
/// `unknown`), and at least one plain top-level `bin\*.exe` whose lower-case
/// name is a generic engine name. This only lets make-copy / adopt take the
/// folder; whether it is a supported engine is decided once, by inference
/// at record time, and a run needs the consented record.
pub fn is_generic_package(dir: &Path) -> bool {
    let bin = dir.join("bin");
    is_plain_dir(&bin)
        && (is_plain_file(&dir.join("BUILD.txt")) || is_plain_file(&dir.join("game-dir.txt")))
        && std::fs::read_dir(&bin).is_ok_and(|rd| {
            rd.take(4096).flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                mbench_runtime::compat::generic_exe_shape_ok(&n) && is_plain_file(&e.path())
            })
        })
}

/// P1-10: the configured benchmark copy when it is an existing plain marked
/// larp package. The default copy lives under the per-user store
/// (`%LOCALAPPDATA%\mbench\bench-copy`), which the usual scan roots never
/// reach, so callers add it explicitly to the scan roots and runtime list.
pub fn configured_bench_copy(env: &HostEnv) -> Option<PathBuf> {
    let la = env.local_appdata.as_deref()?;
    let cfg = crate::config::load_from(Some(la), &mut crate::sys::drive_is_fixed).unwrap_or_else(|_| crate::config::defaults_for(la));
    let root = cfg.bench_root;
    let marked = crate::config::read_marker(&root).is_some();
    (marked && is_plain_dir(&root) && is_package(&root)).then_some(root)
}

/// Stage 4 roots (SR1: never our own exe's parent or grandparent). The
/// configured benchmark copy under the per-user store is included when it is
/// a plain marked package, so it is found by every scan. A cloud-redirected
/// shell folder (for example Documents moved into OneDrive) is scanned only
/// when that root is itself a plain folder; a reparse-point root is still
/// skipped (SR6), never followed.
pub fn roots(env: &HostEnv) -> Vec<PathBuf> {
    let mut r: Vec<PathBuf> = [&env.desktop, &env.documents, &env.downloads].iter().filter_map(|p| (*p).clone()).collect();
    if let Some(up) = &env.user_profile {
        r.push(up.join("Games"));
    }
    for d in &env.fixed_drives {
        r.push(PathBuf::from(format!("{d}:\\Games")));
        r.push(PathBuf::from(format!("{d}:\\XboxGames")));
    }
    if let Some(b) = configured_bench_copy(env) {
        r.push(b);
    }
    let mut seen = Vec::new();
    r.retain(|p| {
        let k = p.to_string_lossy().to_lowercase();
        if seen.contains(&k) {
            false
        } else {
            seen.push(k);
            true
        }
    });
    r
}

/// The per-user state file holding the extra scan roots the user picked (`<store>\scan-roots.txt`).
pub const CUSTOM_ROOTS_FILE: &str = "scan-roots.txt";
/// Cap on stored custom roots (a short list, never a machine scan; the state-file cap is 4 KiB).
pub const MAX_CUSTOM_ROOTS: usize = 16;
const CUSTOM_ROOTS_CAP: u64 = 4096;

/// Read the persisted custom scan roots from the store folder, each validated with
/// [`validate_custom_root`] (invalid or vanished folders are skipped, never scanned).
pub fn read_custom_roots(state_dir: &Path) -> Vec<PathBuf> {
    let Ok(b) = crate::fsread::read_capped(&state_dir.join(CUSTOM_ROOTS_FILE), CUSTOM_ROOTS_CAP) else { return Vec::new() };
    let Some(t) = crate::fsread::decode_text(&b) else { return Vec::new() };
    let mut out: Vec<PathBuf> = Vec::new();
    for line in t.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Some(p) = validate_custom_root(Path::new(l), &mut crate::sys::drive_is_fixed) {
            if !out.iter().any(|x| x.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
                out.push(p);
                if out.len() >= MAX_CUSTOM_ROOTS {
                    break;
                }
            }
        }
    }
    out
}

/// Persist the validated custom scan roots in the store folder (sorted input order, duplicates dropped).
pub fn write_custom_roots(state_dir: &Path, roots: &[PathBuf]) -> Result<(), crate::out::OutErr> {
    let mut lines = String::new();
    let mut seen: Vec<String> = Vec::new();
    for r in roots {
        let Some(p) = validate_custom_root(r, &mut crate::sys::drive_is_fixed) else { continue };
        let k = p.to_string_lossy().to_lowercase();
        let line = format!("{}\n", p.display());
        if !seen.contains(&k) && seen.len() < MAX_CUSTOM_ROOTS && lines.len() + line.len() <= (CUSTOM_ROOTS_CAP as usize - 128) {
            lines.push_str(&line);
            seen.push(k);
        }
    }
    crate::out::put_state_file(state_dir, CUSTOM_ROOTS_FILE, lines.as_bytes())
}

/// The custom scan roots saved in the host's store folder for a host env.
pub fn stored_custom_roots(env: &HostEnv) -> Vec<PathBuf> {
    env.local_appdata.as_deref().map(|la| read_custom_roots(&crate::config::store_dir(la))).unwrap_or_default()
}

/// The usual roots plus the persisted custom roots of the host env.
pub fn roots_with_persisted(env: &HostEnv) -> Vec<PathBuf> {
    roots_with_custom(env, &stored_custom_roots(env), &mut crate::sys::drive_is_fixed)
}

/// A custom scan root as the scanner accepts it: the same plain-path rules as a
/// setup path (fixed-drive absolute, no dot or trailing dot/space component,
/// no device, UNC or reserved name), an existing folder whose whole path chain
/// is plain (no reparse, offline or cloud entry). `None` when refused.
pub fn validate_custom_root(root: &Path, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Option<PathBuf> {
    let s = root.to_str()?;
    let p = crate::config::check_path(s, drive_is_fixed).ok()?;
    if p.file_name().is_none() || !is_plain_dir(&p) {
        return None;
    }
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match meta(&cur) {
            Some(m) if m.file_attributes() & ATTR_SKIP == 0 => {}
            _ => return None,
        }
    }
    Some(p)
}

/// The usual scan roots plus any explicit custom roots the user picked. A
/// custom root that fails [`validate_custom_root`] is skipped (never scanned);
/// duplicates are dropped (case-insensitive).
pub fn roots_with_custom(env: &HostEnv, custom: &[PathBuf], drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Vec<PathBuf> {
    let mut r = roots(env);
    let mut seen: Vec<String> = r.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
    for c in custom {
        if let Some(p) = validate_custom_root(c, drive_is_fixed) {
            let k = p.to_string_lossy().to_lowercase();
            if !seen.contains(&k) {
                seen.push(k);
                r.push(p);
            }
        }
    }
    r
}

/// Bounded breadth-first scan for packages under `roots`.
pub fn scan(roots: &[PathBuf], budget: Budget) -> ScanResult {
    let start = Instant::now();
    let markers = portable_markers();
    let mut res = ScanResult::default();
    let mut queue: std::collections::VecDeque<(PathBuf, u32)> = roots.iter().filter(|r| is_plain_dir(r)).map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = queue.pop_front() {
        if is_package(&dir) {
            if !res.packages.contains(&dir) {
                res.packages.push(dir.clone());
            }
            continue; // a package's own folders are not searched further
        }
        if markers.iter().any(|m| is_plain_file(&dir.join(m))) {
            if !res.portables.contains(&dir) {
                res.portables.push(dir.clone());
            }
            continue;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            res.entries += 1;
            if res.entries > budget.entries || start.elapsed() > budget.time {
                res.truncated = true;
                return res;
            }
            // DirEntry::metadata does not follow reparse points on Windows.
            let Ok(m) = e.metadata() else { continue };
            if !m.is_dir() || m.file_attributes() & ATTR_SKIP != 0 {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            if SKIP_NAMES.contains(&name.as_str()) {
                continue;
            }
            queue.push_back((e.path(), depth + 1));
        }
    }
    res
}

/// Where a census probe lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    LocalAppData,
    AppData,
    MiniviHome,
    XsemuRunners,
    DarnerHome,
}

/// H03 §9 Stage 2 probes: (launcher id, base, relative path).
pub const CENSUS: &[(&str, Base, &str)] = &[
    ("americas-launcher", Base::LocalAppData, "AmericasLauncher\\config.json"),
    ("minixs", Base::MiniviHome, "config.json"),
    ("minixs", Base::LocalAppData, "minivi-launcher\\config.json"),
    ("minixs", Base::LocalAppData, "MiniXS Launcher"),
    ("victory-launcher", Base::LocalAppData, "VIctory-Launcher\\launcher.json"),
    ("victory-launcher", Base::LocalAppData, "Palmline-Launcher\\launcher.json"),
    ("victory-launcher", Base::LocalAppData, "VIctory-7900XTX"),
    ("kira", Base::LocalAppData, "kira\\launcher.json"),
    ("tz-vi", Base::LocalAppData, "tzvi-launcher\\launcher.json"),
    ("ember", Base::LocalAppData, "Programs\\Ember"),
    ("ignition", Base::LocalAppData, "Ignition"),
    ("xsemu", Base::XsemuRunners, ""),
    ("xsemu", Base::LocalAppData, "XSEmu\\runners"),
    ("xsemu", Base::LocalAppData, "XSEmu\\XSEmuLauncher"),
    ("vilauncher", Base::LocalAppData, "VILauncher"),
    ("darner", Base::DarnerHome, "darner-settings.txt"),
    ("darner", Base::LocalAppData, "darner\\darner-settings.txt"),
    ("jaxe", Base::LocalAppData, "jaxe\\cache"),
    ("vodka", Base::AppData, "app.skuza.vodka\\data"),
    ("gimzzy", Base::AppData, "GimzzyLarp\\data"),
    ("gimzzy", Base::AppData, "GimzzyLarp\\cache-dir.txt"),
    ("lasvegas", Base::LocalAppData, "lasvegas-launcher"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CensusHit {
    pub launcher: &'static str,
    pub present: bool,
}

/// Existence-only census, one row per launcher (present if any probe hits).
pub fn census(env: &HostEnv) -> Vec<CensusHit> {
    let mut out: Vec<CensusHit> = Vec::new();
    for (id, base, rel) in CENSUS {
        let b = match base {
            Base::LocalAppData => &env.local_appdata,
            Base::AppData => &env.appdata,
            Base::MiniviHome => &env.minivi_home,
            Base::XsemuRunners => &env.xsemu_runners,
            Base::DarnerHome => &env.darner_home,
        };
        let hit = b.as_ref().is_some_and(|b| exists_nofollow(&if rel.is_empty() { b.clone() } else { b.join(rel) }));
        match out.iter_mut().find(|h| h.launcher == *id) {
            Some(h) => h.present |= hit,
            None => out.push(CensusHit { launcher: id, present: hit }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn custom_roots_persist_validate_and_join_the_scan_roots() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        let store = crate::config::store_dir(env.local_appdata.as_deref().unwrap());
        let custom = tk::mkdir(t.path(), "Outside/Games/My Runner");
        let other = tk::mkdir(t.path(), "Outside/Games/Second");
        // Nothing saved yet.
        assert!(read_custom_roots(&store).is_empty());
        assert!(stored_custom_roots(&env).is_empty());
        // Saved and read back, in order, duplicates dropped.
        write_custom_roots(&store, &[custom.clone(), other.clone(), custom.clone()]).unwrap();
        assert_eq!(read_custom_roots(&store), vec![custom.clone(), other.clone()]);
        assert_eq!(stored_custom_roots(&env), vec![custom.clone(), other.clone()]);
        // A missing folder in the state file is skipped, never scanned.
        tk::put(t.path(), "la/mbench/scan-roots.txt", format!("{}\n{}\n{}\n", custom.display(), t.path().join("Outside/Missing").display(), other.display()));
        assert_eq!(read_custom_roots(&store), vec![custom.clone(), other.clone()]);
        // Both roots are in the persisted root list; no default root is duplicated.
        let roots = roots_with_persisted(&env);
        assert!(roots.contains(&custom) && roots.contains(&other));
        for r in &roots {
            assert!(!(r.to_string_lossy().contains("Missing")), "a stale entry was scanned");
        }
    }

    #[test]
    fn portable_markers_come_from_profiles_with_vodka_fallback() {
        let m = portable_markers();
        assert!(m.iter().any(|x| x == PORTABLE_MARKER), "{m:?}");
        assert!(m.iter().all(|x| !x.contains('\\') && !x.contains('/')), "{m:?}");
        let t = tk::temp();
        let dir = tk::mkdir(t.path(), "portable-fork");
        tk::put(&dir, "ry", b"MZ");
        tk::mkdir(&dir, "data");
        tk::put(&dir, PORTABLE_MARKER, b"");
        let r = scan(std::slice::from_ref(&dir), Budget::default());
        assert_eq!(r.portables, vec![dir]);
    }
}
