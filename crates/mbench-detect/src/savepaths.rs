// SPDX-License-Identifier: GPL-3.0-or-later
//! G7: per-runner save locations. Read-only: path arithmetic plus plain-folder checks.
//! The data-folder list follows the README of "GTA 6 Save to Anything" by Noamb15
//! (MIT, https://github.com/Noamb15/gta6-save-to-anything, read 2026-12-14).
//!
//! A *save root* is the folder that holds `data\<title id>\saves` (so the data
//! folder's parent). That is the shape the saves guard works on.

use crate::fsread::{is_plain_dir, is_plain_file};
use crate::runners::RunnerInstall;
use crate::scan::HostEnv;
use mbench_runtime::compat as rc;
use std::path::{Path, PathBuf};

/// Where a runner keeps its data folder, apart from "next to the exe".
#[derive(Clone, Copy)]
enum Base {
    Local,
    Roaming,
}

/// (launcher or exe-stem hint, base, folder below base). The folder is the one
/// that CONTAINS `data`.
const KNOWN: &[(&str, Base, &str)] = &[
    ("victory", Base::Local, "victory"),
    ("mandy", Base::Local, r"Leonida\d3d12"),
    ("vodka", Base::Roaming, "app.skuza.vodka"),
    ("larp", Base::Local, "larp"),
    ("minixs", Base::Local, "larp"),
    ("victory-bogdy", Base::Local, "VIctoryBogdy"),
    ("justcity", Base::Local, "JustCity"),
    ("darner", Base::Local, "darner"),
    ("revictory", Base::Local, "revictory"),
    ("kestrel-next", Base::Local, "kestrel-next"),
    ("leila", Base::Local, "Leila"),
    ("revive", Base::Local, r"VictoryX\game"),
];

/// Does the KNOWN hint describe this runner (launcher name or exe stem)?
fn hint_matches(hint: &str, runner: &RunnerInstall) -> bool {
    let launcher = runner.launcher.to_lowercase();
    let stem = runner.exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    launcher.contains(hint) || stem.starts_with(hint)
}

/// A portable runner keeps its data beside its exe: a profile's portable flag
/// file is present in the exe folder.
fn is_portable(exe_dir: &Path) -> bool {
    let profiles = rc::launcher_profiles();
    rc::portable_markers(&profiles).iter().any(|f| is_plain_file(&exe_dir.join(f)))
}

/// Roots from the matched launcher profile's `data_roots` (`local:` / `roaming:`;
/// `exe:` roots are already beside the exe). Profile order puts the exact fork first.
fn profile_roots(env: &HostEnv, runner: &RunnerInstall) -> Vec<PathBuf> {
    let stem = runner.exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let profiles = rc::launcher_profiles();
    let Some(p) = rc::identify(&profiles, &runner.launcher, &stem, None) else { return Vec::new() };
    let mut out = Vec::new();
    for spec in &p.data_roots {
        let Some((base, rel)) = spec.split_once(':') else { continue };
        let root = match base {
            "local" if !rel.is_empty() => env.local_appdata.as_ref().map(|b| b.join(rel)),
            "roaming" if !rel.is_empty() => env.appdata.as_ref().map(|b| b.join(rel)),
            "exe" if !rel.is_empty() => runner.exe.parent().map(|d| d.join(rel)),
            _ => None,
        };
        if let Some(r) = root {
            out.push(r);
        }
    }
    out
}

/// Save roots worth offering for one runner copy: the folders next to its exe
/// (exe folder, its parent) when they hold a `data` folder, then the matched
/// profile's declared data roots, then the known per-user folders for this
/// runner's hint first (the most specific hint first), then the other known
/// folders as fallback. A portable runner (portable flag file beside the exe)
/// is exe-local only. Only roots whose `data` folder exists are returned.
pub fn save_roots(env: &HostEnv, runner: &RunnerInstall) -> Vec<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let portable = runner.exe.parent().is_some_and(is_portable);
    if let Some(d) = runner.exe.parent() {
        cands.push(d.to_path_buf());
        if let Some(p) = d.parent() {
            cands.push(p.to_path_buf());
        }
    }
    if !portable {
        cands.extend(profile_roots(env, runner));
        let mut matching: Vec<(usize, PathBuf)> = Vec::new();
        let mut others: Vec<PathBuf> = Vec::new();
        for (hint, b, rel) in KNOWN {
            let base = match b {
                Base::Local => env.local_appdata.as_ref(),
                Base::Roaming => env.appdata.as_ref(),
            };
            let Some(base) = base else { continue };
            let p = base.join(rel);
            if hint_matches(hint, runner) {
                matching.push((hint.len(), p));
            } else {
                others.push(p);
            }
        }
        matching.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        cands.extend(matching.into_iter().map(|(_, p)| p));
        cands.extend(others);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for c in cands {
        let key = c.to_string_lossy().to_lowercase();
        if is_plain_dir(&c.join("data")) && !out.iter().any(|o| o.to_string_lossy().to_lowercase() == key) {
            out.push(c);
        }
    }
    out
}

/// Every save root of every runner found (de-duplicated).
pub fn all_save_roots(env: &HostEnv, runners: &[RunnerInstall]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for r in runners {
        for p in save_roots(env, r) {
            let key = p.to_string_lossy().to_lowercase();
            if !out.iter().any(|o| o.to_string_lossy().to_lowercase() == key) {
                out.push(p);
            }
        }
    }
    out
}

/// The saves folder of a larp package (a benchmark copy or an install), relative to its root.
pub const PACKAGE_SAVES_REL: &str = r"data\7952987A\saves";
/// Save import: the benchmark copy has no save yet.
pub const COPY_NO_SAVE: &str = "COPY_NO_SAVE";
/// The plain sentence of [`COPY_NO_SAVE`] (pack run preflight, `setup status`).
pub const COPY_NO_SAVE_TEXT: &str = "This benchmark copy has no save yet. Copy your save into it from here.";

/// Save import: the stage folder beside the saves folder (`data\7952987A`).
pub const IMPORT_STAGE_PREFIX: &str = "saves.mbench-import-";
/// Save import: where an empty saves folder is set aside while the stage takes its name.
pub const IMPORT_ASIDE_PREFIX: &str = "saves.mbench-empty-";

/// G: the note mbench writes inside a folder it sets aside; it holds the
/// copy's id. Only a set-aside folder carrying it is ever adopted.
pub const ASIDE_MARKER: &str = "mbench-set-aside.txt";

/// G / D: what one `saves.mbench-empty-<id>` folder is, read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsideKind {
    /// A plain folder carrying this copy's marker.
    Mine,
    /// A plain folder without a valid marker (not made by mbench for this copy).
    NotMine,
    /// A link, junction, cloud entry or not a folder at all.
    Link,
}

/// G / D: the kind of the set-aside folder `name` in the package at `root`.
pub fn aside_kind(root: &Path, name: &str) -> AsideKind {
    use std::os::windows::fs::MetadataExt;
    let dir = root.join(r"data\7952987A").join(name);
    let plain_dir = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & crate::fsread::ATTR_SKIP == 0);
    if !plain_dir {
        return AsideKind::Link;
    }
    let p = dir.join(ASIDE_MARKER);
    let ok = is_plain_file(&p) && crate::fsread::read_capped(&p, 256).is_ok_and(|b| b == copy_identity(root).as_bytes());
    if ok {
        AsideKind::Mine
    } else {
        AsideKind::NotMine
    }
}

/// The identity of one benchmark copy (the saves guard's, byte for byte): its
/// marker copy_id when it carries one, else the SHA-256 of its normalised path.
pub fn copy_identity(root: &Path) -> String {
    use sha2::Digest;
    match crate::config::read_marker(root) {
        Some(id) => id,
        None => crate::fsread::hex(&sha2::Sha256::digest(norm_root(&root.to_string_lossy()).unwrap_or_default().as_bytes())),
    }
}

/// The saves guard's path normalisation (`mbench_sweep::paths::norm`, same rules).
fn norm_root(p: &str) -> Option<String> {
    let s = p.replace('/', "\\");
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => rest.to_string(),
        Some(_) => return None,
        None if s.starts_with(r"\\") => return None,
        None => s,
    };
    let s = s.trim_end_matches('\\').to_ascii_lowercase();
    if s.len() < 2 || s.as_bytes()[1] != b':' {
        return None;
    }
    Some(if s.len() == 2 { format!("{s}\\") } else { s })
}

/// D: an import leftover is a link or junction: nothing can tidy it and the
/// import would refuse, so the to-do is the manual step, never the import.
pub fn import_blocked(root: &Path, v: &[ImportLeftover]) -> bool {
    use std::os::windows::fs::MetadataExt;
    let data = root.join(r"data\7952987A");
    v.iter().any(|l| match l {
        ImportLeftover::Aside(n) => aside_kind(root, n) == AsideKind::Link,
        ImportLeftover::Stage(n) => !std::fs::symlink_metadata(data.join(n)).is_ok_and(|m| m.is_dir() && m.file_attributes() & crate::fsread::ATTR_SKIP == 0),
    })
}

/// One folder an interrupted save import left beside the saves folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportLeftover {
    /// A stage folder (`saves.mbench-import-<id>`): only a copy of the source's save.
    Stage(String),
    /// The copy's own saves folder, set aside (`saves.mbench-empty-<id>`).
    Aside(String),
}

/// F3, read-only: the import stage / set-aside folders in the package's data
/// folder (exact names: prefix plus a 32-digit hex id), sorted by name.
pub fn import_leftovers(root: &Path) -> Vec<ImportLeftover> {
    let data = root.join(r"data\7952987A");
    let Ok(rd) = std::fs::read_dir(&data) else { return Vec::new() };
    let id_ok = |h: &str| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit());
    let mut v: Vec<ImportLeftover> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter_map(|n| match (n.strip_prefix(IMPORT_STAGE_PREFIX), n.strip_prefix(IMPORT_ASIDE_PREFIX)) {
            (Some(h), _) if id_ok(h) => Some(ImportLeftover::Stage(n)),
            (_, Some(h)) if id_ok(h) => Some(ImportLeftover::Aside(n)),
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    v
}

/// The plain status line for import leftovers of the package at `root`
/// (`None` when there are none). Read-only. N3: a set-aside saves folder
/// that holds files gets its own true line: copying the save puts it back
/// when the copy's saves folder holds no file; when the copy has a save of
/// its own, both are kept and the one manual step names the folder (as a
/// placeholder path inside the copy).
pub fn import_leftover_line(root: &Path, v: &[ImportLeftover]) -> Option<String> {
    if v.is_empty() {
        return None;
    }
    let data = root.join(r"data\7952987A");
    let place = |n: &str| format!(r"<benchmark copy>\data\7952987A\{n}");
    // D: a link or junction is never tidied; the one manual step names it.
    if let Some(n) = v.iter().find_map(|l| match l {
        ImportLeftover::Aside(n) | ImportLeftover::Stage(n) if import_blocked(root, std::slice::from_ref(l)) => Some(n.as_str()),
        _ => None,
    }) {
        return Some(format!("a folder an interrupted save import left beside the saves folder is a link or junction, so mbench changes nothing there and cannot copy the save. To finish, look at {}: remove that link by hand (your files stay where the link points), then try again.", place(n)));
    }
    // G: a look-alike folder mbench did not set aside is left alone.
    if let Some(n) = v.iter().find_map(|l| match l {
        ImportLeftover::Aside(n) if aside_kind(root, n) == AsideKind::NotMine => Some(n.as_str()),
        _ => None,
    }) {
        return Some(format!("a folder named like a save import's set-aside folder was not set aside by mbench for this copy (it carries no mbench note), so mbench leaves it alone. To finish, look in {}: move out any file you want to keep, then delete or rename that folder.", place(n)));
    }
    let with_files = v.iter().find_map(|l| match l {
        ImportLeftover::Aside(n) if aside_has_save(&data.join(n)) != Some(false) => Some(n.as_str()),
        _ => None,
    });
    if let Some(n) = with_files {
        let place = place(n);
        return Some(if package_has_save(root) == Some(true) {
            format!("an interrupted save import set aside a saves folder that still holds files, and the copy has a save of its own, so mbench keeps both and changes neither. To finish, look in {place}: move out any file you want to keep, then delete that folder.")
        } else {
            format!("an interrupted save import set the copy's own saves folder aside, and it holds files. Copying the save (mbench setup import-save) puts it back in place; nothing is deleted. The folder is {place}.")
        });
    }
    let aside = v.iter().any(|l| matches!(l, ImportLeftover::Aside(_)));
    Some(format!(
        "an earlier save import was interrupted ({} unfinished folder{} beside the saves folder{}). Copying the save again, or mbench recover, tidies this up; your own save is not touched.",
        v.len(),
        if v.len() == 1 { "" } else { "s" },
        if aside { ", one is the copy's own saves folder set aside" } else { "" }
    ))
}

/// Read-only, bounded, never following a link: `Some(true)` when the
/// package's saves folder holds at least one plain file, `Some(false)` when
/// it holds none or does not exist, `None` when it cannot be told (a link,
/// junction or cloud entry on the way, an unreadable folder, or the walk cap).
pub fn package_has_save(root: &Path) -> Option<bool> {
    package_has_save_at(&root.join(PACKAGE_SAVES_REL))
}

/// [`package_has_save`] for one saves-like folder (`saves` itself or a
/// set-aside one).
pub fn package_has_save_at(saves: &Path) -> Option<bool> {
    has_file_at(saves, None)
}

/// G: [`package_has_save_at`] for a set-aside folder: its marker is no save.
pub fn aside_has_save(dir: &Path) -> Option<bool> {
    has_file_at(dir, Some(ASIDE_MARKER))
}

fn has_file_at(saves: &Path, skip_top: Option<&str>) -> Option<bool> {
    use std::os::windows::fs::MetadataExt;
    let saves = saves.to_path_buf();
    let m = match std::fs::symlink_metadata(&saves) {
        Ok(m) => m,
        Err(_) => return Some(false),
    };
    if !m.is_dir() || m.file_attributes() & crate::fsread::ATTR_SKIP != 0 {
        return None;
    }
    let (mut stack, mut seen) = (vec![(saves, 0usize)], 0usize);
    while let Some((dir, d)) = stack.pop() {
        for e in std::fs::read_dir(&dir).ok()? {
            let e = e.ok()?;
            seen += 1;
            if seen > 20_000 {
                return None;
            }
            let m = std::fs::symlink_metadata(e.path()).ok()?;
            if m.file_attributes() & crate::fsread::ATTR_SKIP != 0 {
                return None;
            }
            if m.is_file() && !(d == 0 && skip_top.is_some_and(|n| e.file_name().to_str() == Some(n))) {
                return Some(true);
            }
            if m.is_dir() && d < 16 {
                stack.push((e.path(), d + 1));
            }
        }
    }
    Some(false)
}

/// Number of known per-user runner folders (for the notes and tests).
pub fn known_count() -> usize {
    KNOWN.len()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_roots_next_to_the_exe_and_in_known_folders() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        mbench_testkit::mkdir(&la, r"victory\data");
        mbench_testkit::mkdir(t.path(), r"pkg\bin");
        mbench_testkit::mkdir(t.path(), r"pkg\data");
        let env = HostEnv { local_appdata: Some(la.clone()), ..HostEnv::default() };
        let r = RunnerInstall { launcher: "x".into(), exe: t.path().join(r"pkg\bin\larp.exe"), game_build: None };
        let roots = save_roots(&env, &r);
        assert_eq!(roots, vec![t.path().join("pkg"), la.join("victory")]);
        assert_eq!(all_save_roots(&env, &[r.clone(), r]).len(), 2);
    }

    #[test]
    fn vodka_roaming_home_and_portable_data_are_found() {
        let t = mbench_testkit::temp();
        let ad = t.path().join("ad");
        mbench_testkit::mkdir(&ad, r"app.skuza.vodka\data");
        mbench_testkit::mkdir(t.path(), r"v\data");
        let env = HostEnv { appdata: Some(ad.clone()), ..HostEnv::default() };
        let r = RunnerInstall { launcher: "VODKA Launcher".into(), exe: t.path().join(r"v\vodka.exe"), game_build: None };
        assert_eq!(save_roots(&env, &r), vec![t.path().join("v"), ad.join("app.skuza.vodka")]);
    }

    #[test]
    fn missing_data_folder_gives_nothing() {
        let t = mbench_testkit::temp();
        let env = HostEnv { local_appdata: Some(t.path().join("none")), ..HostEnv::default() };
        let r = RunnerInstall { launcher: "x".into(), exe: t.path().join(r"p\bin\larp.exe"), game_build: None };
        assert!(save_roots(&env, &r).is_empty());
        assert!(known_count() >= 12);
    }

    #[test]
    fn relevant_hint_roots_come_before_unrelated_launcher_folders() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        mbench_testkit::mkdir(&la, r"larp\data");
        mbench_testkit::mkdir(&la, r"victory\data");
        mbench_testkit::mkdir(&la, r"darner\data");
        mbench_testkit::mkdir(t.path(), r"pkg\bin");
        mbench_testkit::mkdir(t.path(), r"pkg\data");
        let env = HostEnv { local_appdata: Some(la.clone()), ..HostEnv::default() };
        let r = RunnerInstall { launcher: "larp".into(), exe: t.path().join(r"pkg\bin\larp.exe"), game_build: None };
        let roots = save_roots(&env, &r);
        assert_eq!(roots[0], t.path().join("pkg"));
        assert_eq!(roots[1], la.join("larp"));
        let victory = roots.iter().position(|p| *p == la.join("victory"));
        let darner = roots.iter().position(|p| *p == la.join("darner"));
        assert!(victory.is_some_and(|i| i >= 2) && darner.is_some_and(|i| i >= 2), "{roots:?}");
    }

    #[test]
    fn portable_vodka_is_exe_local_only_and_normal_vodka_prefers_roaming() {
        let t = mbench_testkit::temp();
        let ad = t.path().join("ad");
        let la = t.path().join("la");
        mbench_testkit::mkdir(&ad, r"app.skuza.vodka\data");
        mbench_testkit::mkdir(&la, r"larp\data");
        mbench_testkit::mkdir(&la, r"victory\data");
        let env = HostEnv { local_appdata: Some(la.clone()), appdata: Some(ad.clone()), ..HostEnv::default() };
        mbench_testkit::mkdir(t.path(), r"v\data");
        let normal = RunnerInstall { launcher: "VODKA Launcher".into(), exe: t.path().join(r"v\vodka.exe"), game_build: None };
        let roots = save_roots(&env, &normal);
        assert_eq!(roots[0], t.path().join("v"));
        assert_eq!(roots[1], ad.join("app.skuza.vodka"));
        assert!(!roots[..2].contains(&la.join("victory")));
        // Portable flag beside the exe: only the exe-local root is offered.
        mbench_testkit::put(t.path(), r"v\vodka-portable.txt", b"");
        let roots = save_roots(&env, &normal);
        assert_eq!(roots, vec![t.path().join("v")]);
    }

    #[test]
    fn profile_data_roots_cover_new_forks() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        let ad = t.path().join("ad");
        for rel in [
            r"Leila\data",
            r"JustCity\data",
            r"kestrel-next\data",
            r"CNF-Larp\data",
            r"revictory\data",
            r"victory\data",
            r"VIctoryBogdy\data",
        ] {
            mbench_testkit::mkdir(&la, rel);
        }
        mbench_testkit::mkdir(&ad, r"GimzzyLarp\data");
        let env = HostEnv { local_appdata: Some(la.clone()), appdata: Some(ad.clone()), ..HostEnv::default() };
        let roots_for = |launcher: &str, file: &str| {
            let r = RunnerInstall { launcher: launcher.into(), exe: t.path().join(r"Games\g").join(file), game_build: None };
            save_roots(&env, &r)
        };
        assert!(roots_for("x", "leila.exe").contains(&la.join("Leila")));
        assert!(roots_for("JustCity", "JustCity.exe").contains(&la.join("JustCity")));
        assert!(roots_for("x", "kestrel-next.exe").contains(&la.join("kestrel-next")));
        assert!(roots_for("CNF", "larp.exe").contains(&la.join("CNF-Larp")));
        assert!(roots_for("ReVIctory", "victory.exe").contains(&la.join("revictory")));
        assert!(roots_for("VIctory", "victory.exe").contains(&la.join("victory")));
        assert!(roots_for("x", "victory-amd.exe").contains(&la.join("VIctoryBogdy")));
        assert!(roots_for("Gimzzy", "gimzzy-larp.exe").contains(&ad.join("GimzzyLarp")));
    }

    #[test]
    fn different_pc_without_per_user_folders_offers_exe_local_only() {
        let t = mbench_testkit::temp();
        let env = HostEnv { local_appdata: Some(t.path().join("la")), appdata: Some(t.path().join("ad")), ..HostEnv::default() };
        mbench_testkit::mkdir(t.path(), r"Games2\x\LarpCity\data");
        let r = RunnerInstall { launcher: "larp".into(), exe: t.path().join(r"Games2\x\LarpCity\bin\larp.exe"), game_build: None };
        assert_eq!(save_roots(&env, &r), vec![t.path().join(r"Games2\x\LarpCity")]);
    }
}
