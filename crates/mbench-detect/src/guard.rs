// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC-F2: where mbench may write. Pure, read-only checks that decide whether
//! an output directory is safe: it must never be (inside, equal to, or a parent
//! of) a larp package, game folder, cache, launcher or `%LOCALAPPDATA%\larp*`
//! folder, and it must not sit under any folder that looks like a package.
//! Nothing here creates, writes or deletes.

use crate::fsread::{exists_nofollow, meta, ATTR_REPARSE_POINT};
use crate::paths::{validate_fixed_path, PathReject};
use crate::scan::{Base, HostEnv, CENSUS};
use crate::sys;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Why a target directory was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardErr {
    NotUtf8,
    /// Failed the S1 validator (drive-letter path on a fixed volume, no device names).
    Invalid(PathReject),
    /// A `.` component.
    DotComponent,
    /// A component ending in a dot or a space (Windows strips them: aliasing).
    TrailingDotOrSpace,
    /// Equal to, inside or a parent of a protected root.
    Protected,
    /// An existing ancestor holds `bin\larp.exe` or `game-dir.txt`.
    HoldsPackage,
    /// The target or an existing ancestor is a reparse point.
    Reparse,
    /// A cloud-sync reparse point or cloud-managed entry (OneDrive, iCloud
    /// Drive, ...) is on the path; callers show a plain "move to a local
    /// folder" message instead of the generic link/junction one.
    CloudSync,
}

/// A target that passed [`check_target`]: the resolved (canonical, case kept)
/// path to use for all later work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPath(PathBuf);

impl ResolvedPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// Drop the `\\?\` prefix `canonicalize` adds (drive paths only).
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix("\\\\?\\") {
        Some(r) if !r.starts_with("UNC\\") => PathBuf::from(r),
        _ => p,
    }
}

/// Resolve read-only: canonicalize the nearest existing ancestor (which
/// expands 8.3 names and fixes case) and append the components that do not
/// exist yet.
pub fn resolve(p: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(c) = std::fs::canonicalize(&cur) {
            let mut out = strip_verbatim(c);
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent().map(Path::to_path_buf)) {
            (Some(n), Some(par)) if par != cur => {
                tail.push(n);
                cur = par;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Lower-cased components for whole-component comparison.
fn comps(p: &Path) -> Vec<String> {
    p.components()
        .filter_map(|c| match c {
            Component::Prefix(x) => Some(x.as_os_str().to_string_lossy().to_lowercase()),
            Component::Normal(x) => Some(x.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect()
}

fn is_prefix_of(a: &[String], b: &[String]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// The folders mbench must never write into or over. All resolved read-only.
/// `pkg` is the detected package, when there is one.
pub fn protected_roots(env: &HostEnv, pkg: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(p) = pkg {
        v.push(p.to_path_buf());
        v.push(p.join("data"));
        v.push(p.join("cache"));
        // game-dir.txt target, validated like any path read from a file (SR5).
        if let Ok(b) = crate::fsread::read_capped(&p.join("game-dir.txt"), crate::fsread::TEXT_CAP) {
            if let Some(t) = crate::fsread::decode_text(&b) {
                let line = t.lines().next().unwrap_or("").trim().to_string();
                if let Ok(g) = validate_fixed_path(&line, &mut |d| env.fixed_drives.iter().any(|x| x.eq_ignore_ascii_case(&d))) {
                    v.push(PathBuf::from(g));
                }
            }
        }
    }
    // %LOCALAPPDATA%\larp*
    if let Some(la) = &env.local_appdata {
        if let Ok(rd) = std::fs::read_dir(la) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_lowercase().starts_with("larp") {
                    v.push(e.path());
                }
            }
        }
    }
    // Every H03 launcher root (existing or not: a launcher may create it later).
    for (_, base, rel) in CENSUS {
        let b = match base {
            Base::LocalAppData => &env.local_appdata,
            Base::AppData => &env.appdata,
            Base::MiniviHome => &env.minivi_home,
            Base::XsemuRunners => &env.xsemu_runners,
            Base::DarnerHome => &env.darner_home,
        };
        if let Some(b) = b {
            v.push(if rel.is_empty() { b.clone() } else { b.join(rel) });
        }
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for p in v {
        let r = resolve(&p);
        if !out.iter().any(|o| comps(o) == comps(&r)) {
            out.push(r);
        }
    }
    out
}

/// SEC-F2: may mbench write below `target`? Read-only.
pub fn check_target(target: &Path, roots: &[PathBuf]) -> Result<ResolvedPath, GuardErr> {
    let s = target.to_str().ok_or(GuardErr::NotUtf8)?;
    validate_fixed_path(s, &mut sys::drive_is_fixed).map_err(GuardErr::Invalid)?;
    for c in s[3..].split(['\\', '/']) {
        if c == "." {
            return Err(GuardErr::DotComponent);
        }
        if c.ends_with('.') || c.ends_with(' ') {
            // `..` was already refused by the validator.
            return Err(GuardErr::TrailingDotOrSpace);
        }
    }
    let resolved = resolve(target);
    let rc = comps(&resolved);
    for r in roots {
        let root = comps(&resolve(r));
        if is_prefix_of(&root, &rc) || is_prefix_of(&rc, &root) {
            return Err(GuardErr::Protected);
        }
    }
    // Fail closed regardless of detection: any existing ancestor (or the
    // target itself) that looks like a package.
    let mut anc: Option<&Path> = Some(resolved.as_path());
    while let Some(a) = anc {
        // S-GENERIC (G4): a renamed-engine copy has no bin\larp.exe; its marker (and its
        // game-dir.txt) still make it a package here.
        if exists_nofollow(&a.join("bin").join("larp.exe")) || exists_nofollow(&a.join("game-dir.txt")) || crate::config::marker_file_present(a) {
            return Err(GuardErr::HoldsPackage);
        }
        anc = a.parent();
    }
    // Reparse points on the path as given: canonicalize would hide them.
    let mut cur = PathBuf::new();
    for c in target.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if let Some(m) = meta(&cur) {
            if crate::fsread::is_cloud_sync_entry(&cur) {
                return Err(GuardErr::CloudSync);
            }
            if m.file_attributes() & ATTR_REPARSE_POINT != 0 {
                return Err(GuardErr::Reparse);
            }
        }
    }
    Ok(ResolvedPath(resolved))
}
