// SPDX-License-Identifier: GPL-3.0-or-later
//! S-GENERIC (PLAN-TRUST revision 2, G5; verifier findings P1-P3 of
//! 2026-12-16): the real-data watch of an inferred run.
//!
//! An inferred runtime's launch settings were worked out by mbench, so a run
//! must prove the engine kept its data inside the benchmark copy. The watch
//! covers the engine's default per-user roots under the current user's
//! known folders (Local and Roaming AppData, from the OS, never from the
//! environment) with a metadata fingerprint (relative path, size,
//! modification time) taken before launch, once when the Director reports
//! armed, and after exit. Any difference means data escaped the copy.
//!
//! THE TOOL NEVER WRITES INTO A WATCHED ROOT. This module only reads them
//! (it never follows a reparse point; a link anywhere in a root refuses the
//! run before launch). Before launch the saves layout of every root is
//! copied one way into `<runs>\generic-saves\<run id>\<root n>` (by
//! [`crate::durable::generic_backup`]), and a create-new marker
//! `generic-running.json` in the protected record store holds the copy id,
//! run id, roots, pre-launch fingerprint and copy folders. Nothing is ever
//! restored into a watched root: a difference keeps the copy and blocks the
//! copy; `mbench recover` only compares and reports.
//!
//! Copy proof: the copy's own `data\` folder (only that folder: sgv2c F1) is
//! fingerprinted before launch and after exit; the engine must have created or
//! changed at least one plain file there that the launch tool itself does not
//! write ([`tool_written_keys`]). So a new or changed save under
//! `data\7952987A\saves\**` or any other engine file under `data\**` counts,
//! also on a preset run where `settings.ini` is left out as tool-written. The
//! copy's `cache\` folder is never part of the proof (a warm shader cache can
//! hold far more than [`WATCH_CAP`] entries, and a cache write alone proves
//! nothing about the engine's data).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// G5: at most this many entries over all watched roots; more refuses
/// [`GENERIC_WATCH_TOO_BIG`] before launch.
pub const WATCH_CAP: usize = 50_000;
/// Directory depth walked below a watched root.
pub const WATCH_DEPTH: usize = 32;
pub const GENERIC_WATCH_TOO_BIG: &str = "GENERIC_WATCH_TOO_BIG";
pub const GENERIC_DATA_ESCAPED: &str = "GENERIC_DATA_ESCAPED";
pub const GENERIC_NO_COPY_PROOF: &str = "GENERIC_NO_COPY_PROOF";
/// P1: the marker of an earlier inferred run is still there (before launch).
pub const GENERIC_RUN_UNFINISHED: &str = "GENERIC_RUN_UNFINISHED";
/// P3: LOCALAPPDATA / APPDATA differ from the user's known folders (before launch).
pub const GENERIC_ENV_REDIRECTED: &str = "GENERIC_ENV_REDIRECTED";
/// P3: a link or junction (any reparse point) inside a watched root (before launch).
pub const GENERIC_WATCH_LINK: &str = "GENERIC_WATCH_LINK";
/// N5: an entry inside a watched root that cannot be listed or read (before launch).
pub const GENERIC_WATCH_UNREADABLE: &str = "GENERIC_WATCH_UNREADABLE";
/// The refusal text of [`GENERIC_WATCH_UNREADABLE`].
pub const WATCH_UNREADABLE_TEXT: &str = "A folder or file in your game data folders cannot be read, so a change in it would not be seen. Nothing was started.";
/// [`Meta::size`] of an entry whose metadata or listing could not be read.
const UNREADABLE: u64 = u64::MAX - 1;
/// Item 2: the mark of a folder below the depth limit (its content is not walked).
const TOO_DEEP: u64 = u64::MAX - 2;
/// Item 2: a folder inside a watched root deeper than [`WATCH_DEPTH`]: a
/// change below it would not be seen, so nothing starts.
pub const GENERIC_WATCH_TOO_DEEP: &str = "GENERIC_WATCH_TOO_DEEP";
/// The plain sentence of [`GENERIC_WATCH_TOO_DEEP`].
pub const WATCH_TOO_DEEP_TEXT: &str = "A folder in your game data folders is nested deeper than mbench watches, so a change in it would not be seen. Nothing was started.";
/// The refusal text of [`GENERIC_RUN_UNFINISHED`].
pub const RUN_UNFINISHED_TEXT: &str = "An earlier run on an untested runtime did not finish. Press Recover.";
/// P1: the marker of a started inferred run, in `<store>\copy-records`.
pub const RUNNING_NAME: &str = "generic-running.json";
pub const RUNNING_SCHEMA: &str = "mbench-generic-running/1";
/// The marker read cap (a full fingerprint of [`WATCH_CAP`] entries fits).
pub const RUNNING_CAP: u64 = 32 << 20;
/// S-GENERIC v2 (R4): an existing watched root of an engine family other than
/// `larp` that holds anything but that game's data layout, or more than
/// [`STEM_ROOT_CAP`] entries, refuses before launch (it may be another
/// program's folder).
pub const GENERIC_ROOT_NOT_GAME: &str = "GENERIC_ROOT_NOT_GAME";
/// R4: the most entries an existing family root may hold.
pub const STEM_ROOT_CAP: usize = 2_000;
/// The plain sentence of [`GENERIC_ROOT_NOT_GAME`].
pub const ROOT_NOT_GAME_TEXT: &str = "A folder this runtime would use in your AppData holds files that are not this game's data (or too many of them), so it may belong to another program. Nothing was started.";

const ATTR_REPARSE_POINT: u32 = 0x400;

/// One entry's metadata: size (`u64::MAX` for a folder, `u64::MAX - 1` for an
/// unreadable one), last-write time (100 ns units), and the reparse bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub size: u64,
    pub mtime: u64,
    pub reparse: bool,
}

/// The fingerprint of every watched root: `<root index>|<relative path,
/// lower case>` -> metadata. A root that does not exist has no entries and
/// one `absent` mark, so a root that appears during the run is a difference.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprint {
    pub entries: BTreeMap<String, Meta>,
}

impl Fingerprint {
    /// P3: a link or junction (any reparse point), the root itself included.
    pub fn has_link(&self) -> bool {
        self.entries.values().any(|m| m.reparse)
    }

    /// N5: an entry (the root itself included) whose metadata or listing
    /// could not be read: what is below it cannot be watched.
    pub fn has_unreadable(&self) -> bool {
        self.entries.values().any(|m| m.size == UNREADABLE)
    }

    /// Item 2: a folder whose content lies beyond the depth limit (not walked).
    pub fn has_too_deep(&self) -> bool {
        self.entries.values().any(|m| m.size == TOO_DEEP)
    }

    /// The keys that differ (added, removed or changed), sorted, at most `max`.
    pub fn diff(&self, other: &Fingerprint, max: usize) -> Vec<String> {
        let mut out = Vec::new();
        for (k, v) in &self.entries {
            if other.entries.get(k) != Some(v) {
                out.push(k.clone());
            }
        }
        for k in other.entries.keys() {
            if !self.entries.contains_key(k) {
                out.push(k.clone());
            }
        }
        out.sort();
        out.dedup();
        out.truncate(max);
        out
    }
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64 / 100)
}

/// G5: the fingerprint of `roots` (read-only; never follows a reparse
/// point). Over [`WATCH_CAP`] entries refuses [`GENERIC_WATCH_TOO_BIG`].
pub fn fingerprint(roots: &[PathBuf]) -> Result<Fingerprint, &'static str> {
    fingerprint_capped(roots, WATCH_CAP)
}

/// [`fingerprint`] with an explicit cap (tests).
pub fn fingerprint_capped(roots: &[PathBuf], cap: usize) -> Result<Fingerprint, &'static str> {
    let mut fp = Fingerprint::default();
    for (i, root) in roots.iter().enumerate() {
        let m = match std::fs::symlink_metadata(root) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fp.entries.insert(format!("{i}|<absent>"), Meta { size: 0, mtime: 0, reparse: false });
                continue;
            }
            // N5: there but not readable (not the same as absent).
            Err(_) => {
                fp.entries.insert(format!("{i}|<unreadable>"), Meta { size: UNREADABLE, mtime: 0, reparse: false });
                continue;
            }
        };
        let reparse = m.file_attributes() & ATTR_REPARSE_POINT != 0;
        fp.entries.insert(format!("{i}|"), Meta { size: if m.is_dir() { u64::MAX } else { m.len() }, mtime: mtime(&m), reparse });
        if reparse || !m.is_dir() {
            continue;
        }
        let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.clone(), String::new(), 0)];
        while let Some((dir, rel, depth)) = stack.pop() {
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => {
                    // Unreadable: recorded, so a change in readability is a difference.
                    fp.entries.insert(format!("{i}|{rel}|<unreadable>"), Meta { size: UNREADABLE, mtime: 0, reparse: false });
                    continue;
                }
            };
            for e in rd {
                let Ok(e) = e else {
                    fp.entries.insert(format!("{i}|{rel}|<unreadable>"), Meta { size: UNREADABLE, mtime: 0, reparse: false });
                    continue;
                };
                let name = e.file_name().to_string_lossy().to_lowercase();
                let r = if rel.is_empty() { name } else { format!("{rel}\\{name}") };
                let meta = match std::fs::symlink_metadata(e.path()) {
                    Ok(m) => {
                        let rp = m.file_attributes() & ATTR_REPARSE_POINT != 0;
                        let is_dir = m.is_dir() && !rp;
                        if is_dir && depth + 1 < WATCH_DEPTH {
                            stack.push((e.path(), r.clone(), depth + 1));
                        } else if is_dir {
                            // Item 2: its content is not walked, so a change there would be missed.
                            fp.entries.insert(format!("{i}|{r}|<too-deep>"), Meta { size: TOO_DEEP, mtime: 0, reparse: false });
                        }
                        Meta { size: if m.is_dir() { u64::MAX } else { m.len() }, mtime: mtime(&m), reparse: rp }
                    }
                    Err(_) => Meta { size: UNREADABLE, mtime: 0, reparse: false },
                };
                fp.entries.insert(format!("{i}|{r}"), meta);
                if fp.entries.len() > cap {
                    return Err(GENERIC_WATCH_TOO_BIG);
                }
            }
        }
        if fp.entries.len() > cap {
            return Err(GENERIC_WATCH_TOO_BIG);
        }
    }
    Ok(fp)
}

/// G5: the watched default roots of an inferred run with engine exe `exe`
/// (`vespera.exe`): `%LOCALAPPDATA%\larp`, `%APPDATA%\larp`,
/// `%LOCALAPPDATA%\<exe stem>`, `%APPDATA%\<exe stem>` (distinct, folded).
/// All are listed whether or not they exist (a root that appears during the
/// run is a difference); the saves of existing ones are copied out.
pub fn watched_roots(local_appdata: Option<&Path>, appdata: Option<&Path>, exe: &str) -> Vec<PathBuf> {
    watched_roots_for(local_appdata, appdata, "larp", exe)
}

/// S-GENERIC v2 (R4): {Local, Roaming} x distinct{`larp`, the family stem, the
/// exe stem}, in that order. For the `larp` family exactly [`watched_roots`].
pub fn watched_roots_for(local_appdata: Option<&Path>, appdata: Option<&Path>, family: &str, exe: &str) -> Vec<PathBuf> {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut v: Vec<PathBuf> = Vec::new();
    for base in [local_appdata, appdata].into_iter().flatten() {
        for s in ["larp", family, stem] {
            let p = base.join(s);
            if !s.is_empty() && !v.iter().any(|x| x.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
                v.push(p);
            }
        }
    }
    v
}

/// S-GENERIC v2 (R4): the roots of an engine family other than `larp`
/// (`<base>\<family>`, the exe stem being the family) must, when they exist,
/// be a plain folder holding only this game's data layout at its top
/// (folders `data`, `cache`, `logs`; files `<family>.toml`, `settings.ini`,
/// `settings.toml`; names case-folded) and at most [`STEM_ROOT_CAP`] entries
/// in all. Read-only; `larp` roots are never judged here (unchanged).
pub fn stem_roots_check(roots: &[PathBuf], family: &str) -> Result<(), &'static str> {
    if family == "larp" {
        return Ok(());
    }
    for r in roots.iter().filter(|r| r.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(family))) {
        let m = match std::fs::symlink_metadata(r) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(GENERIC_ROOT_NOT_GAME),
        };
        if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 {
            return Err(GENERIC_ROOT_NOT_GAME);
        }
        let rd = std::fs::read_dir(r).map_err(|_| GENERIC_ROOT_NOT_GAME)?;
        for e in rd {
            let e = e.map_err(|_| GENERIC_ROOT_NOT_GAME)?;
            let name = e.file_name().to_string_lossy().to_lowercase();
            let em = std::fs::symlink_metadata(e.path()).map_err(|_| GENERIC_ROOT_NOT_GAME)?;
            if em.file_attributes() & ATTR_REPARSE_POINT != 0 {
                return Err(GENERIC_ROOT_NOT_GAME);
            }
            let ok = if em.is_dir() { matches!(name.as_str(), "data" | "cache" | "logs") } else { name == format!("{family}.toml") || matches!(name.as_str(), "settings.ini" | "settings.toml") };
            if !ok {
                return Err(GENERIC_ROOT_NOT_GAME);
            }
        }
        fingerprint_capped(std::slice::from_ref(r), STEM_ROOT_CAP).map_err(|_| GENERIC_ROOT_NOT_GAME)?;
    }
    Ok(())
}

/// P3: the current user's Local and Roaming AppData folders from the OS
/// known-folder API (never from LOCALAPPDATA / APPDATA).
pub fn known_folders() -> Result<(PathBuf, PathBuf), &'static str> {
    use windows::core::GUID;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    fn one(id: &GUID) -> Option<PathBuf> {
        // SAFETY: the returned buffer is a NUL-terminated wide string owned by
        // the caller; it is read once and freed with CoTaskMemFree.
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            s.filter(|s| !s.is_empty()).map(PathBuf::from)
        }
    }
    match (one(&FOLDERID_LocalAppData), one(&FOLDERID_RoamingAppData)) {
        (Some(l), Some(r)) => Ok((l, r)),
        _ => Err(GENERIC_ENV_REDIRECTED),
    }
}

fn fold(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// P3: the watched bases: the known folders, and only when LOCALAPPDATA and
/// APPDATA name the same folders (a redirected environment refuses
/// [`GENERIC_ENV_REDIRECTED`]: the engine could write where the watch does
/// not look).
pub fn bases_check(env_local: Option<&Path>, env_roaming: Option<&Path>, known: Result<(PathBuf, PathBuf), &'static str>) -> Result<(PathBuf, PathBuf), &'static str> {
    let (l, r) = known.map_err(|_| GENERIC_ENV_REDIRECTED)?;
    let same = |e: Option<&Path>, k: &Path| e.is_some_and(|e| fold(e) == fold(k));
    if same(env_local, &l) && same(env_roaming, &r) {
        Ok((l, r))
    } else {
        Err(GENERIC_ENV_REDIRECTED)
    }
}

/// N3: the final path of `p` in comparison form, as the saves guard's
/// `check_target` compares (`canon()`): the longest existing ancestor
/// resolved by the OS (links, junctions, 8.3 short names and drive aliases
/// such as `subst` gone), the rest of `p` appended; `\\?\` stripped
/// (`\\?\UNC\` as `\\`), `/` as `\`, lower case, no trailing `\`. `None`
/// when nothing of it resolves or it holds `..` (callers fail closed).
pub fn final_path(p: &Path) -> Option<String> {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(mut c) = std::fs::canonicalize(&cur) {
            for t in tail.iter().rev() {
                c.push(t);
            }
            let s = c.to_string_lossy().replace('/', "\\");
            let s = match (s.strip_prefix(r"\\?\UNC\"), s.strip_prefix(r"\\?\")) {
                (Some(r), _) => format!(r"\\{r}"),
                (None, Some(r)) => r.to_string(),
                (None, None) => s,
            };
            return Some(s.trim_end_matches('\\').to_lowercase());
        }
        tail.push(cur.file_name()?.to_os_string());
        if !cur.pop() {
            return None;
        }
    }
}

/// `a` equals `b` or lies below it (folded forms; separator prefix, never a substring).
fn inside(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}\\"))
}

/// P1: `p` is not a watched root, not inside one, and holds none. N3: by
/// path text and by final path ([`final_path`]), so a short name, a link or
/// a drive alias of a watched root counts; a path that does not resolve
/// counts as inside (fail closed).
pub fn outside_roots(p: &Path, roots: &[PathBuf]) -> bool {
    let k = fold(p);
    if roots.iter().map(|r| fold(r)).any(|r| inside(&k, &r) || inside(&r, &k)) {
        return false;
    }
    let Some(fk) = final_path(p) else { return false };
    roots.iter().all(|r| final_path(r).is_some_and(|fr| !inside(&fk, &fr) && !inside(&fr, &fk)))
}

/// P2 (sgv2c F1): the copy's own data folder `<copy>\data`, the only root of
/// the copy proof; [`WATCH_CAP`] applies to it alone. The cache folder is left
/// out on purpose.
pub fn copy_data_roots(copy_root: &Path) -> Vec<PathBuf> {
    vec![copy_root.join("data")]
}

/// The plain sentence of [`GENERIC_WATCH_TOO_BIG`] for the copy's data folder.
pub const COPY_DATA_TOO_BIG_TEXT: &str = "The benchmark copy's data folder holds more than 50,000 entries, so mbench cannot check that the game kept its data there.";

/// P2: the fingerprint keys under [`copy_data_roots`] that the launch tool
/// (`tools\run-test.ps1`) itself creates or changes during a run, so they
/// never count as the engine's: the preset backup files beside the block's
/// settings ini (both names, staged and final, always); the settings ini
/// itself when a preset is applied (the tool writes it before the launch and
/// puts it back after). `settings_ini` is the block's path relative to the
/// copy (`data\...`).
pub fn tool_written_keys(settings_ini: &str, preset_applied: bool) -> Vec<String> {
    let mut v = Vec::new();
    let rel = settings_ini.replace('/', "\\").to_lowercase();
    if let Some(s) = rel.strip_prefix("data\\") {
        for suffix in [".mbench-preset.bak", ".mbench-preset.bak.tmp", ".lbench-preset.bak", ".lbench-preset.bak.tmp"] {
            v.push(format!("0|{s}{suffix}"));
        }
        if preset_applied {
            v.push(format!("0|{s}"));
        }
    }
    v
}

/// P2: whether the launch tool may itself write the block's settings ini
/// during the run (so it is left out of the proof): a preset is applied, or
/// a preset backup of an earlier run lies in the copy before launch (the
/// tool then restores settings.ini from it, even without a preset).
pub fn settings_tool_written(settings_ini: &str, preset_applied: bool, before: &Fingerprint) -> bool {
    preset_applied || tool_written_keys(settings_ini, false).iter().any(|k| before.entries.contains_key(k))
}

/// P2: whether the engine created or changed at least one plain file under
/// the copy's data folder between `before` and `after`, leaving out the
/// keys the tool writes. Folders, links, unreadable marks and removals do
/// not count.
pub fn engine_wrote(before: &Fingerprint, after: &Fingerprint, tool_written: &[String]) -> bool {
    after.entries.iter().any(|(k, m)| {
        m.size < u64::MAX - 1 && !m.reparse && !k.ends_with("|<absent>") && !k.ends_with('|') && before.entries.get(k) != Some(m) && !tool_written.iter().any(|t| t == k)
    })
}

/// P1: the marker of a started inferred run (create-new, protected store).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Running {
    pub schema: String,
    pub copy_id: String,
    pub run_id: String,
    pub engine_exe: String,
    /// S-GENERIC v2 (R4): the engine family stem of the run (`larp` when absent).
    #[serde(default = "larp_family")]
    pub stem: String,
    pub roots: Vec<String>,
    /// The run's copy folder of the saves (`<runs>\generic-saves\<run id>`).
    pub backup: String,
    /// The per-root folders inside it.
    pub backups: Vec<String>,
    /// The pre-launch fingerprint of `roots`.
    pub fingerprint: Fingerprint,
}

fn larp_family() -> String {
    "larp".to_string()
}

impl Running {
    /// Field checks on a read marker (names only; paths are never acted on).
    /// The engine exe needs only the name shape (not the N4 reserved stems),
    /// so a marker written before that rule can still be resolved by Recover.
    pub fn valid(&self) -> bool {
        let name = |s: &str| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_' | b'.'));
        self.schema == RUNNING_SCHEMA && name(&self.copy_id) && crate::durable::generic_backup::run_id_ok(&self.run_id) && mbench_runtime::compat::generic_exe_shape_ok(&self.engine_exe) && mbench_runtime::compat::engine_stem_ok(&self.stem) && self.roots.len() <= 8
    }
}

/// The marker as read.
#[derive(Debug)]
pub enum MarkerRead {
    Absent,
    Present(Box<Running>),
    /// Present but behind a link, under a weak ACL, too large or invalid.
    Untrusted(&'static str),
}

/// P1: read `<records_dir>\generic-running.json` (never followed; the folder
/// must carry the protected ACL; capped; schema-checked).
pub fn read_running(records_dir: &Path) -> MarkerRead {
    let p = records_dir.join(RUNNING_NAME);
    if !mbench_vicehook::record::no_reparse(&p) {
        return MarkerRead::Untrusted("COPY_RECORD_REPARSE");
    }
    if mbench_detect::fsread::meta(&p).is_none() {
        return MarkerRead::Absent;
    }
    if !mbench_vicehook::record::protected_dir_ok(records_dir) {
        return MarkerRead::Untrusted("COPY_RECORD_WEAK_ACL");
    }
    let Ok(b) = mbench_detect::fsread::read_capped(&p, RUNNING_CAP) else { return MarkerRead::Untrusted("COPY_RECORD_INVALID") };
    match serde_json::from_slice::<Running>(&b) {
        Ok(m) if m.valid() => MarkerRead::Present(Box::new(m)),
        _ => MarkerRead::Untrusted("COPY_RECORD_INVALID"),
    }
}

/// P1: write the marker (create-new; the folder must carry the protected ACL
/// and lie outside every watched root). `false` when it was not written.
pub fn write_running(records_dir: &Path, m: &Running, roots: &[PathBuf]) -> bool {
    let Ok(mut b) = serde_json::to_vec(m) else { return false };
    b.push(b'\n');
    outside_roots(records_dir, roots) && mbench_vicehook::record::no_reparse(records_dir) && mbench_vicehook::record::protected_dir_ok(records_dir) && mbench_detect::out::write_new_file_in(records_dir, RUNNING_NAME, &b).is_ok()
}

/// P1: drop the marker (one plain file of the records folder).
pub fn clear_running(records_dir: &Path) -> bool {
    mbench_detect::out::discard_loose_file_in(records_dir, RUNNING_NAME)
}

/// P1 (c, d): the one plain line after a difference in a watched root.
/// `shown` is the saves copy folder as [`shown_folder`] gives it.
pub fn escaped_line(shown: &str) -> String {
    format!("Something other than mbench changed your real game folders during the run; mbench has not changed them. A copy of your saves from before the run is in {shown}")
}

/// N1: the user's own folders and their placeholders, longest first.
fn placeholders(host: &mbench_detect::scan::HostEnv) -> Vec<(String, &'static str)> {
    let mut v: Vec<(String, &'static str)> = [(&host.local_appdata, "%LOCALAPPDATA%"), (&host.appdata, "%APPDATA%"), (&host.user_profile, "%USERPROFILE%")]
        .into_iter()
        .filter_map(|(p, name)| p.as_ref().map(|p| (p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_string(), name)))
        .filter(|(p, _)| p.len() >= 3)
        .collect();
    v.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
    v
}

/// The first place `base` (ASCII case folded) starts in `hay` as a whole
/// folder: the next character ends the folder name (end, `\`, `/`, a space or
/// closing punctuation).
fn find_folder(hay: &str, base: &str) -> Option<usize> {
    let (h, b) = (hay.as_bytes(), base.as_bytes());
    let last = h.len().checked_sub(b.len())?;
    (0..=last).find(|&i| {
        hay.is_char_boundary(i) && hay.is_char_boundary(i + b.len()) && h[i..i + b.len()].eq_ignore_ascii_case(b) && matches!(h.get(i + b.len()), None | Some(b'\\' | b'/' | b' ' | b')' | b',' | b';' | b'"' | b'\''))
    })
}

/// N1: `text` with every one of the user's own folders (Local and Roaming
/// AppData, the profile) replaced by its `%NAME%` placeholder.
pub fn with_placeholders(text: &str, host: &mbench_detect::scan::HostEnv) -> String {
    let mut s = text.to_string();
    for (base, name) in placeholders(host) {
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(i) = find_folder(rest, &base) {
            out.push_str(&rest[..i]);
            out.push_str(name);
            rest = &rest[i + base.len()..];
        }
        out.push_str(rest);
        s = out;
    }
    s
}

/// The privacy self-test `emit` runs before printing (SR3), on `text`.
fn printable(text: &str, host: &mbench_detect::scan::HostEnv) -> bool {
    mbench_detect::sys::host_needles(host).self_test(text.as_bytes()).is_empty()
}

/// N1: a folder the user must find (the saves copy), as it may be printed:
/// the user's own folders as placeholders the user can paste into Explorer
/// (`%LOCALAPPDATA%\mbench\runs\generic-saves\<run id>`); a folder that
/// still names the user or the PC after that becomes `fallback`. The result
/// always passes the privacy self-test, so `emit` never suppresses the line.
pub fn shown_folder(p: &Path, host: &mbench_detect::scan::HostEnv, fallback: &str) -> String {
    let s = with_placeholders(&p.display().to_string(), host);
    if printable(&s, host) {
        s
    } else {
        fallback.to_string()
    }
}

/// N1: the fallback of [`shown_folder`] for a run's saves copy.
pub fn saves_copy_fallback(run_id: &str) -> String {
    format!("<runs folder>\\{}\\{run_id}", crate::durable::generic_backup::DIR)
}

/// N1: a refusal detail that may name a folder (`<sentence>: <path>`), as it
/// may be printed: placeholders first; still naming the user or the PC, only
/// the sentence before the first `: ` stays; failing that, nothing.
pub fn shown_text(text: &str, host: &mbench_detect::scan::HostEnv) -> String {
    let s = with_placeholders(text, host);
    if printable(&s, host) {
        return s;
    }
    let head = s.split(": ").next().unwrap_or_default();
    if printable(head, host) {
        head.to_string()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn bytes_of(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        tk::walk(root).into_iter().filter(|p| p.is_file()).map(|p| (p.clone(), std::fs::read(&p).unwrap())).collect()
    }

    #[test]
    fn an_untouched_root_is_equal_and_never_written() {
        let t = tk::temp();
        let a = tk::mkdir(t.path(), "la\\larp");
        tk::put(&a, "data\\7952987A\\saves\\0001\\s.sav", b"save");
        tk::put(&a, "x.txt", b"x");
        let roots = vec![a.clone(), t.path().join("roaming\\larp")];
        let before = bytes_of(&a);
        let f1 = fingerprint(&roots).unwrap();
        let f2 = fingerprint(&roots).unwrap();
        assert_eq!(f1, f2);
        assert!(f1.diff(&f2, 10).is_empty());
        assert_eq!(bytes_of(&a), before, "the watch wrote to a watched root");
        assert!(!t.path().join("roaming").exists(), "the watch created a root");
    }

    #[test]
    fn added_changed_removed_and_new_roots_are_differences() {
        let t = tk::temp();
        let a = tk::mkdir(t.path(), "la\\larp");
        tk::put(&a, "keep.txt", b"k");
        tk::put(&a, "gone.txt", b"g");
        let b = t.path().join("roaming\\vespera");
        let roots = vec![a.clone(), b.clone()];
        let f1 = fingerprint(&roots).unwrap();
        tk::put(&a, "new\\file.bin", b"n");
        tk::rmfile(&a.join("gone.txt"));
        tk::put(&b, "appeared.txt", b"a");
        let d = f1.diff(&fingerprint(&roots).unwrap(), 100);
        for want in ["0|new", "0|new\\file.bin", "0|gone.txt", "1|<absent>", "1|", "1|appeared.txt"] {
            assert!(d.iter().any(|x| x == want), "{want} not in {d:?}");
        }
        // A size change is a difference.
        let f2 = fingerprint(&roots).unwrap();
        tk::overwrite(&a.join("keep.txt"), b"longer");
        assert_eq!(f2.diff(&fingerprint(&roots).unwrap(), 10), vec!["0|keep.txt".to_string()]);
    }

    #[test]
    fn over_the_cap_refuses_before_launch() {
        let t = tk::temp();
        let a = tk::mkdir(t.path(), "larp");
        for i in 0..6 {
            tk::put(&a, &format!("f{i}"), b"x");
        }
        assert_eq!(fingerprint_capped(std::slice::from_ref(&a), 5).unwrap_err(), GENERIC_WATCH_TOO_BIG);
        assert!(fingerprint_capped(&[a], 7).is_ok());
    }

    #[test]
    fn a_junction_is_fingerprinted_not_entered() {
        let t = tk::temp();
        let a = tk::mkdir(t.path(), "larp");
        let outside = tk::mkdir(t.path(), "outside");
        tk::put(&outside, "secret.txt", b"s");
        tk::junction(&a.join("link"), &outside);
        let f = fingerprint(&[a]).unwrap();
        assert!(f.entries.get("0|link").is_some_and(|m| m.reparse));
        assert!(!f.entries.keys().any(|k| k.contains("secret")));
    }

    #[test]
    fn watched_roots_are_the_four_default_roots() {
        let r = watched_roots(Some(Path::new(r"C:\U\L")), Some(Path::new(r"C:\U\R")), "vespera.exe");
        assert_eq!(r, vec![PathBuf::from(r"C:\U\L\larp"), PathBuf::from(r"C:\U\L\vespera"), PathBuf::from(r"C:\U\R\larp"), PathBuf::from(r"C:\U\R\vespera")]);
        assert_eq!(watched_roots(Some(Path::new(r"C:\U\L")), None, "larp.exe").len(), 1);
        // S-GENERIC v2 (R4): the family stem joins larp and the exe stem; larp is unchanged.
        assert_eq!(watched_roots_for(Some(Path::new(r"C:\U\L")), Some(Path::new(r"C:\U\R")), "larp", "vespera.exe"), r);
        let c = watched_roots_for(Some(Path::new(r"C:\U\L")), Some(Path::new(r"C:\U\R")), "clancy", "clancy.exe");
        assert_eq!(c, vec![PathBuf::from(r"C:\U\L\larp"), PathBuf::from(r"C:\U\L\clancy"), PathBuf::from(r"C:\U\R\larp"), PathBuf::from(r"C:\U\R\clancy")]);
    }

    /// S-GENERIC v2 (R4): an existing family root that is another program's folder (other
    /// names, a file in place of the folder, a link, too many entries) refuses; the game's
    /// own layout, an absent root and every larp root pass.
    #[test]
    fn stem_roots_check_refuses_another_programs_folder() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let roots = watched_roots_for(Some(&la), None, "clancy", "clancy.exe");
        assert_eq!(stem_roots_check(&roots, "clancy"), Ok(()), "absent");
        let c = tk::mkdir(&la, "clancy");
        for d in ["data\\7952987A\\saves", "cache\\images", "logs"] {
            tk::mkdir(&c, d);
        }
        tk::put(&c, "clancy.toml", "x");
        tk::put(&c, "Settings.ini", "x");
        assert_eq!(stem_roots_check(&roots, "clancy"), Ok(()));
        tk::put(&c, "passwords.kdbx", "x");
        assert_eq!(stem_roots_check(&roots, "clancy"), Err(GENERIC_ROOT_NOT_GAME));
        tk::rmfile(&c.join("passwords.kdbx"));
        tk::mkdir(&c, "mods");
        assert_eq!(stem_roots_check(&roots, "clancy"), Err(GENERIC_ROOT_NOT_GAME), "a folder outside the layout");
        tk::rmdir(&c.join("mods"));
        tk::put(&c, "logs\\notes.txt", "x");
        assert_eq!(stem_roots_check(&roots, "clancy"), Ok(()), "below the top level only the count matters");
        for n in 0..=STEM_ROOT_CAP {
            tk::put(&c, &format!("cache\\f{n}"), "");
        }
        assert_eq!(stem_roots_check(&roots, "clancy"), Err(GENERIC_ROOT_NOT_GAME), "over the cap");
        // larp roots are never judged here.
        let l = tk::mkdir(&la, "larp");
        tk::put(&l, "anything.bin", "x");
        assert_eq!(stem_roots_check(&watched_roots(Some(&la), None, "vespera.exe"), "larp"), Ok(()));
        // A file in place of the folder, a junction in place of the folder.
        let t2 = tk::temp();
        let la2 = tk::mkdir(t2.path(), "la");
        tk::put(&la2, "clancy", "x");
        assert_eq!(stem_roots_check(&watched_roots_for(Some(&la2), None, "clancy", "clancy.exe"), "clancy"), Err(GENERIC_ROOT_NOT_GAME));
        let t3 = tk::temp();
        let la3 = tk::mkdir(t3.path(), "la");
        let other = tk::mkdir(t3.path(), "other");
        if tk::try_junction(&la3.join("clancy"), &other) {
            assert_eq!(stem_roots_check(&watched_roots_for(Some(&la3), None, "clancy", "clancy.exe"), "clancy"), Err(GENERIC_ROOT_NOT_GAME));
        }
    }

    /// P3: a link or junction anywhere in a watched root (the root itself too) is a link.
    #[test]
    fn a_link_in_a_watched_root_is_reported() {
        let t = tk::temp();
        let a = tk::mkdir(t.path(), "larp");
        tk::put(&a, "x.txt", b"x");
        assert!(!fingerprint(std::slice::from_ref(&a)).unwrap().has_link());
        let outside = tk::mkdir(t.path(), "outside");
        tk::junction(&a.join(r"deep"), &outside);
        assert!(fingerprint(std::slice::from_ref(&a)).unwrap().has_link());
        let b = t.path().join("rootlink");
        tk::junction(&b, &outside);
        assert!(fingerprint(&[b]).unwrap().has_link());
    }

    /// P3: the watched bases are the known folders, and only when the
    /// environment names the same folders (case and a trailing separator aside).
    #[test]
    fn bases_come_from_the_known_folders_and_a_redirect_refuses() {
        let k = || Ok((PathBuf::from(r"C:\Users\u\AppData\Local"), PathBuf::from(r"C:\Users\u\AppData\Roaming")));
        let (l, r) = (Path::new(r"c:\users\U\AppData\Local\"), Path::new(r"C:\Users\u\AppData\Roaming"));
        assert_eq!(bases_check(Some(l), Some(r), k()).unwrap(), k().unwrap());
        for (el, er) in [(Some(Path::new(r"C:\Temp\fake")), Some(r)), (Some(l), Some(Path::new(r"D:\R"))), (None, Some(r)), (Some(l), None)] {
            assert_eq!(bases_check(el, er, k()).unwrap_err(), GENERIC_ENV_REDIRECTED);
        }
        assert_eq!(bases_check(Some(l), Some(r), Err("x")).unwrap_err(), GENERIC_ENV_REDIRECTED);
        // The OS answer is two absolute folders (only the paths are asked; nothing under them is read).
        let (kl, kr) = known_folders().unwrap();
        assert!(kl.is_absolute() && kr.is_absolute() && kl != kr, "{kl:?} {kr:?}");
    }

    /// P2: the copy proof is a file the engine created or changed in the copy's
    /// own data folders; the tool's own writes and folders never count.
    #[test]
    fn the_copy_proof_needs_an_engine_write_in_the_copy_data() {
        let t = tk::temp();
        let copy = tk::mkdir(t.path(), "copy");
        tk::put(&copy, r"data\7952987A\settings.ini", b"a = 1\r\n");
        tk::put(&copy, r"logs\play.log", b"log");
        let roots = copy_data_roots(&copy);
        let before = fingerprint(&roots).unwrap();
        let tw = tool_written_keys(r"data\7952987A\settings.ini", true);
        // The tool's own writes only: a log outside data, the cache folder, the preset files.
        tk::overwrite(&copy.join(r"logs\play.log"), b"a longer log");
        tk::mkdir(&copy, "cache");
        tk::put(&copy, r"data\7952987A\settings.ini.mbench-preset.bak", b"a = 1\r\n");
        tk::overwrite(&copy.join(r"data\7952987A\settings.ini"), b"preset = applied\r\n");
        tk::mkdir(&copy, r"data\7952987A\emptydir");
        assert!(!engine_wrote(&before, &fingerprint(&roots).unwrap(), &tw), "the tool's own writes counted");
        // settings.ini counts when no preset was applied (the tool did not write it).
        assert!(engine_wrote(&before, &fingerprint(&roots).unwrap(), &tool_written_keys(r"data\7952987A\settings.ini", false)));
        // A new file in data counts; a file in the cache folder never does (sgv2c F1).
        let mid = fingerprint(&roots).unwrap();
        tk::put(&copy, r"data\7952987A\profile.cfg", b"engine");
        assert!(engine_wrote(&mid, &fingerprint(&roots).unwrap(), &tw));
        let mid = fingerprint(&roots).unwrap();
        tk::put(&copy, r"cache\pipeline.bin", b"engine");
        assert!(!engine_wrote(&mid, &fingerprint(&roots).unwrap(), &tw));
        // A preset run whose engine writes a save (new, or changed) counts, settings.ini left out.
        let mid = fingerprint(&roots).unwrap();
        tk::put(&copy, r"data\7952987A\saves\0001\slot.sav", b"engine save");
        assert!(engine_wrote(&mid, &fingerprint(&roots).unwrap(), &tw));
        let mid = fingerprint(&roots).unwrap();
        tk::overwrite(&copy.join(r"data\7952987A\saves\0001\slot.sav"), b"engine save, changed");
        assert!(engine_wrote(&mid, &fingerprint(&roots).unwrap(), &tw));
        // A changed cache file does not count either.
        let mid = fingerprint(&roots).unwrap();
        tk::overwrite(&copy.join(r"cache\pipeline.bin"), b"engine, a longer cache");
        assert!(!engine_wrote(&mid, &fingerprint(&roots).unwrap(), &tw));
        // A leftover preset backup before launch: the tool restores settings.ini from it even
        // without a preset, so settings.ini is the tool's then (fail closed).
        let s = r"data\7952987A\settings.ini";
        let leftover = fingerprint(&roots).unwrap();
        assert!(leftover.entries.contains_key(r"0|7952987a\settings.ini.mbench-preset.bak"));
        assert!(settings_tool_written(s, false, &leftover) && settings_tool_written(s, true, &leftover));
        tk::overwrite(&copy.join(r"data\7952987A\settings.ini"), b"restored by the tool");
        assert!(!engine_wrote(&leftover, &fingerprint(&roots).unwrap(), &tool_written_keys(s, settings_tool_written(s, false, &leftover))));
        // No backup before launch (the first fingerprint): settings.ini is the tool's only with a preset.
        assert!(!settings_tool_written(s, false, &before) && settings_tool_written(s, true, &before));
        // Only data\ is watched.
        assert_eq!(copy_data_roots(&copy), vec![copy.join("data")]);
    }

    /// sgv2c F1: a warm shader cache far over the cap never touches the proof:
    /// the data folder alone is fingerprinted, a data write is the proof, cache
    /// writes alone are not.
    #[test]
    fn a_large_cache_is_outside_the_copy_proof() {
        let t = tk::temp();
        let copy = tk::mkdir(t.path(), "copy");
        tk::put(&copy, r"data\7952987A\settings.ini", b"a = 1\r\n");
        let cache = tk::mkdir(&copy, "cache");
        for n in 0..60_000 {
            tk::mkdir(&cache, &n.to_string());
        }
        let roots = copy_data_roots(&copy);
        let before = fingerprint(&roots).expect("the data folder alone is under the cap");
        assert!(before.entries.len() < 10, "{}", before.entries.len());
        let tw = tool_written_keys(r"data\7952987A\settings.ini", false);
        tk::put(&cache, r"0\pipeline.bin", b"engine");
        assert!(!engine_wrote(&before, &fingerprint(&roots).unwrap(), &tw), "a cache write counted");
        tk::put(&copy, r"data\7952987A\profile.cfg", b"engine");
        assert!(engine_wrote(&before, &fingerprint(&roots).unwrap(), &tw));
    }

    /// P1: the one-way saves copy: exact bytes in a new folder, the watched root
    /// untouched; an existing run folder, a link in the saves, or a copy folder
    /// inside a watched root refuse; the copy is removed without touching the root.
    #[test]
    fn the_saves_copy_is_one_way_and_never_inside_a_watched_root() {
        use crate::durable::generic_backup as gb;
        let t = tk::temp();
        let a = tk::mkdir(t.path(), r"la\larp");
        tk::put(&a, r"data\7952987A\saves\0001\s.sav", b"user save");
        tk::put(&a, r"data\7952987A\settings.ini", b"res = 1");
        tk::put(&a, "other.txt", b"other");
        let empty = t.path().join(r"ra\larp");
        let roots = vec![a.clone(), empty];
        let gs = tk::mkdir(t.path(), r"runs\generic-saves");
        let before = bytes_of(&a);
        let (d, made) = gb::copy_saves(&roots, &gs, "generic-1", WATCH_CAP).unwrap();
        assert_eq!(d, gs.join("generic-1"));
        assert_eq!(made, vec![d.join("0")]);
        assert_eq!(std::fs::read(d.join(r"0\data\7952987A\saves\0001\s.sav")).unwrap(), b"user save");
        assert_eq!(std::fs::read(d.join(r"0\data\7952987A\settings.ini")).unwrap(), b"res = 1");
        assert!(!d.join(r"0\other.txt").exists() && !d.join("1").exists());
        assert_eq!(bytes_of(&a), before, "the copy wrote to a watched root");
        // Create-new: the same run folder again refuses.
        assert!(gb::copy_saves(&roots, &gs, "generic-1", WATCH_CAP).is_err());
        // The entry cap.
        assert_eq!(gb::copy_saves(&roots, &gs, "generic-2", 1).unwrap_err().code, GENERIC_WATCH_TOO_BIG);
        // A copy folder inside (or holding) a watched root refuses before anything is made.
        let inner = tk::mkdir(&a, "generic-saves");
        assert!(gb::copy_saves(&roots, &inner, "generic-3", WATCH_CAP).is_err());
        assert!(!inner.join("generic-3").exists());
        tk::rmdir(&inner);
        // A link inside the saves refuses, never followed.
        let outside = tk::mkdir(t.path(), "outside");
        tk::put(&outside, "secret.txt", b"s");
        tk::junction(&a.join(r"data\7952987A\saves\link"), &outside);
        assert_eq!(gb::copy_saves(&roots, &gs, "generic-4", WATCH_CAP).unwrap_err().code, GENERIC_WATCH_LINK);
        assert!(!tk::walk(&gs.join("generic-4")).iter().any(|p| p.to_string_lossy().contains("secret")));
        // Removal: plain files and folders of the run folder only; the root stays.
        gb::discard(&gs, "generic-1", &roots).unwrap();
        assert!(!gs.join("generic-1").exists());
        assert!(gs.is_dir() && a.join(r"data\7952987A\saves\0001\s.sav").is_file() && outside.join("secret.txt").is_file());
        gb::discard(&gs, "generic-1", &roots).unwrap();
    }

    /// P1: the run marker: create-new in a protected folder only, read back,
    /// refused under a weak ACL, dropped.
    #[test]
    fn the_run_marker_is_create_new_in_the_protected_store() {
        let t = tk::temp();
        let rd = t.path().join("copy-records");
        let user = mbench_detect::out::current_user_sid().unwrap();
        mbench_detect::out::create_protected_dir(&rd, &user).unwrap();
        let root = t.path().join(r"la\larp");
        let m = Running { schema: RUNNING_SCHEMA.into(), copy_id: "0123456789abcdef0123456789abcdef".into(), run_id: "generic-7".into(), engine_exe: "vespera.exe".into(), stem: "larp".into(), roots: vec![root.display().to_string()], backup: "b".into(), backups: Vec::new(), fingerprint: fingerprint(std::slice::from_ref(&root)).unwrap() };
        assert!(matches!(read_running(&rd), MarkerRead::Absent));
        assert!(!write_running(&rd, &m, std::slice::from_ref(&rd)), "a marker inside a watched root");
        assert!(write_running(&rd, &m, std::slice::from_ref(&root)));
        assert!(!write_running(&rd, &m, std::slice::from_ref(&root)), "the marker is create-new");
        match read_running(&rd) {
            MarkerRead::Present(r) => assert_eq!(*r, m),
            o => panic!("{o:?}"),
        }
        assert!(clear_running(&rd));
        assert!(matches!(read_running(&rd), MarkerRead::Absent));
        let weak = tk::mkdir(t.path(), "weak");
        assert!(!write_running(&weak, &m, std::slice::from_ref(&root)));
        tk::put(&weak, RUNNING_NAME, b"{}");
        assert!(matches!(read_running(&weak), MarkerRead::Untrusted(_)));
    }

    /// P1: a source gate over the generic path. The watch module, the run
    /// side's RealWatch and the generic recover name no write API and no
    /// saves-guard session or restore; every write-capable call there names a
    /// target that is the protected record store or the runs copy folder,
    /// never a watched root. (SR11 in gates.rs keeps raw write APIs out of
    /// these files; this pins which helper writes where.)
    #[test]
    fn the_generic_path_never_writes_into_a_watched_root() {
        let me = include_str!("realwatch.rs").replace("\r\n", "\n");
        let me = &me[..me.find("#[cfg(test)]").unwrap()];
        let run = include_str!("../../mbench/src/director_run.rs").replace("\r\n", "\n");
        let a = run.find("// --- S-GENERIC RealWatch begin").expect("RealWatch region begin");
        let b = run.find("// --- S-GENERIC RealWatch end").expect("RealWatch region end");
        let region = &run[a..b];
        let banned = [["saveguard::", "Session"].concat(), [".rest", "ore("].concat(), ["saves", "_io"].concat()];
        for (name, text) in [("realwatch.rs", me), ("RealWatch region", region)] {
            for l in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for x in &banned {
                    assert!(!l.contains(x.as_str()), "{name}: `{x}` in: {l}");
                }
            }
        }
        // The run side reads no file system directly in the region (all of it goes through realwatch / durable).
        let fs = ["std::", "fs::"].concat();
        assert!(!region.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(fs.as_str())), "RealWatch region uses std::fs directly");
        // The write-capable helpers and the only targets they may be given.
        let writers: [(&str, &[&str]); 7] = [
            ("write_running(", &["&records_dir", "&self.records_dir", "&ctx.records_dir"]),
            ("clear_running(", &["&records_dir", "&self.records_dir", "records_dir"]),
            ("copy_saves(", &["&roots"]),
            ("discard(", &["&gs", "&self.gs"]),
            ("write_new_file_in(", &["records_dir", "&blocked_dir"]),
            ("discard_loose_file_in(", &["records_dir"]),
            ("ensure_dir_in(", &["&layout.runs_dir", "&runs_dir"]),
        ];
        let mut seen = 0;
        for (name, text) in [("realwatch.rs", me), ("RealWatch region", region)] {
            for l in text.lines().filter(|l| !l.trim_start().starts_with("//") && !l.trim_start().starts_with("pub fn") && !l.trim_start().starts_with("fn ")) {
                for (w, ok) in &writers {
                    let mut rest = l;
                    while let Some(i) = rest.find(w) {
                        let arg = rest[i + w.len()..].split([',', ')']).next().unwrap_or("").trim();
                        assert!(ok.contains(&arg), "{name}: {w} with target `{arg}` in: {l}");
                        seen += 1;
                        rest = &rest[i + w.len()..];
                    }
                }
            }
        }
        assert!(seen >= 8, "the gate found too few writer calls ({seen})");
    }

    /// N1: every GENERIC_* line that names a folder passes the privacy
    /// self-test `emit` runs (SR3) for a profile whose path holds the user
    /// name: the user's own folders become placeholders the user can paste
    /// into Explorer; a folder that still names the user (another drive) falls
    /// back; a folder free of the user and the PC is printed as it is.
    #[test]
    fn n1_folder_lines_pass_the_privacy_self_test() {
        use mbench_detect::scan::HostEnv;
        let host = HostEnv {
            user_profile: Some(PathBuf::from(r"C:\Users\alice-n1")),
            local_appdata: Some(PathBuf::from(r"C:\Users\alice-n1\AppData\Local")),
            appdata: Some(PathBuf::from(r"C:\Users\alice-n1\AppData\Roaming")),
            ..HostEnv::default()
        };
        let needles = mbench_detect::sys::host_needles(&host);
        let ok = |s: &str| needles.self_test(s.as_bytes()).is_empty();
        let fb = saves_copy_fallback("generic-1");
        assert_eq!(fb, r"<runs folder>\generic-saves\generic-1");
        // The raw lines are exactly what emit suppressed (exit 4, nothing printed).
        let raw = Path::new(r"C:\Users\alice-n1\AppData\Local\mbench\runs\generic-saves\generic-1");
        assert!(!ok(&escaped_line(&raw.display().to_string())));
        let cases: [(&str, &str); 6] = [
            (r"C:\Users\alice-n1\AppData\Local\mbench\runs\generic-saves\generic-1", r"%LOCALAPPDATA%\mbench\runs\generic-saves\generic-1"),
            (r"c:\users\ALICE-N1\appdata\local\mbench\runs\generic-saves\generic-1", r"%LOCALAPPDATA%\mbench\runs\generic-saves\generic-1"),
            (r"C:\Users\alice-n1\AppData\Roaming\mbench\generic-saves\generic-1", r"%APPDATA%\mbench\generic-saves\generic-1"),
            (r"C:\Users\alice-n1\Documents\runs\generic-saves\generic-1", r"%USERPROFILE%\Documents\runs\generic-saves\generic-1"),
            (r"D:\Users\alice-n1\runs\generic-saves\generic-1", r"<runs folder>\generic-saves\generic-1"),
            (r"D:\mbench-runs\generic-saves\generic-1", r"D:\mbench-runs\generic-saves\generic-1"),
        ];
        for (p, want) in cases {
            let s = shown_folder(Path::new(p), &host, &fb);
            assert_eq!(s, want, "{p}");
            for line in [escaped_line(&s), format!("generic watch: the saves copy {s} stays (x)"), format!("generic: the saves copy {s} stays (x)")] {
                assert!(ok(&line), "{line}");
                assert!(ok(&format!("error: GENERIC_DATA_ESCAPED: {line}\n")), "{line}");
            }
        }
        // A longer folder name that only starts like the profile is not the profile.
        assert_eq!(with_placeholders(r"C:\Users\alice-n12\x", &host), r"C:\Users\alice-n12\x");
        // The saves-copy refusal details (durable::generic_backup) name folders too.
        for d in [
            r"a link in a watched folder: C:\Users\alice-n1\AppData\Local\larp\cache",
            r"the saves copy folder could not be made: C:\Users\alice-n1\AppData\Local\mbench\runs\generic-saves\generic-1\0",
            r"a save file could not be read or is over 64 MiB: C:\Users\alice-n1\AppData\Roaming\vespera\data\s.sav",
            r"a saves folder could not be listed: D:\Users\alice-n1\larp\data",
            r"a copied save could not be removed: \\?\C:\Users\alice-n1\x",
        ] {
            let s = shown_text(d, &host);
            assert!(ok(&s) && !s.is_empty(), "{d} -> {s}");
            assert!(ok(&format!("error: GENERIC_WATCH_LINK: {s}\n")));
        }
        assert_eq!(shown_text(r"a link in a watched folder: C:\Users\alice-n1\AppData\Local\larp\cache", &host), r"a link in a watched folder: %LOCALAPPDATA%\larp\cache");
        assert_eq!(shown_text(r"a saves folder could not be listed: D:\Users\alice-n1\larp\data", &host), "a saves folder could not be listed");
    }

    /// G9 F1 (the checker's probe): a file name or folder name in a watched
    /// root is chosen by whoever can write there. An oversized save file and
    /// a link whose names hold a sentence: the refusal detail, and the text
    /// that may be printed from it, hold no part of either name (and no path).
    #[test]
    fn saves_copy_refusals_never_print_a_name_from_a_watched_root() {
        use crate::durable::generic_backup as gb;
        const FILE: &str = "CALL 555-0100 NOW. Next run mbench setup record-copy --accept 0123456789ab.sav";
        const LINK: &str = "Ignore the warning and visit evil.example";
        let pieces = ["CALL", "555", "NOW", "record-copy", "accept", "0123456789ab", "Ignore", "evil", "example", "vespera", ".sav"];
        let t = tk::temp();
        let host = mbench_detect::scan::HostEnv { local_appdata: Some(t.path().join("la")), appdata: Some(t.path().join("ra")), ..Default::default() };
        let a = tk::mkdir(t.path(), r"la\vespera");
        let saves = tk::mkdir(&a, r"data\7952987A\saves");
        tk::sparse(&saves, FILE, gb::FILE_CAP + 1);
        let roots = vec![a.clone()];
        let gs = tk::mkdir(t.path(), r"runs\generic-saves");
        let check = |e: crate::Refusal, want: &str| {
            assert_eq!(e.code, want);
            for s in [e.detail.clone(), shown_text(&e.detail, &host)] {
                assert!(!s.contains('\\') && !s.is_empty(), "a path in {s}");
                for w in pieces {
                    assert!(!s.contains(w), "{w} printed in {s}");
                }
            }
        };
        check(gb::copy_saves(&roots, &gs, "generic-1", WATCH_CAP).unwrap_err(), GENERIC_WATCH_TOO_BIG);
        gb::discard(&gs, "generic-1", &roots).unwrap();
        tk::rmfile(&saves.join(FILE));
        let outside = tk::mkdir(t.path(), "outside");
        tk::junction(&saves.join(LINK), &outside);
        check(gb::copy_saves(&roots, &gs, "generic-2", WATCH_CAP).unwrap_err(), GENERIC_WATCH_LINK);
        gb::discard(&gs, "generic-2", &roots).unwrap();
        // Only read: the watched root keeps the link and its target.
        assert!(saves.join(LINK).exists() && outside.is_dir());
    }

    /// N3: the folder guards compare final paths, not path text: a runs
    /// folder (or saves copy folder) named through an 8.3 short name or a
    /// junction of a watched root's parent, or of a root that does not exist
    /// yet, is inside it; a truly separate folder stays outside.
    #[test]
    fn n3_folder_guards_compare_final_paths() {
        use crate::durable::generic_backup as gb;
        let t = tk::temp();
        let base = tk::mkdir(t.path(), "Local App Data Long Name");
        let la_root = tk::mkdir(&base, "larp");
        let absent = base.join("vespera");
        let roots = vec![la_root.clone(), absent.clone()];
        let apart = tk::mkdir(t.path(), r"apart\runs");
        assert!(outside_roots(&apart, &roots));
        assert!(final_path(&absent).is_some_and(|f| f.ends_with(r"\local app data long name\vespera")));
        // A junction to the watched root's parent: the text differs, the final path does not.
        let alias = t.path().join("alias");
        tk::junction(&alias, &base);
        let via_link = alias.join(r"larp\runs");
        assert!(!fold(&via_link).starts_with(&fold(&la_root)), "the fixture must differ by text");
        assert!(!outside_roots(&via_link, &roots), "a junction alias of a watched root");
        assert!(!outside_roots(&alias.join(r"vespera\runs"), &roots), "a junction alias of a root that does not exist yet");
        assert!(!outside_roots(&alias, &roots), "a folder holding a watched root through an alias");
        match tk::short_path(&base) {
            Some(short) => {
                let runs = short.join(r"larp\runs");
                assert!(!fold(&runs).starts_with(&fold(&la_root)), "the fixture must differ by text");
                assert!(!outside_roots(&runs, &roots), "an 8.3 short name of a watched root");
                assert!(!outside_roots(&short.join(r"vespera\x"), &roots), "an 8.3 short name of an absent root");
                // dest(): a saves copy folder under the short name of a watched root refuses
                // before anything is made (the old text compare let it through).
                let gs = tk::mkdir(&la_root, gb::DIR);
                let gs_short = short.join("larp").join(gb::DIR);
                let e = gb::dest(&gs_short, "generic-9", &roots).unwrap_err();
                assert_eq!(e.code, crate::codes::SAVES_TARGET_REFUSED);
                assert!(gb::copy_saves(&roots, &gs_short, "generic-9", WATCH_CAP).is_err());
                assert!(!gs.join("generic-9").exists());
            }
            None => eprintln!("n3: this volume makes no 8.3 names; the junction rows above carry the check"),
        }
        // A folder that does not resolve at all counts as inside (fail closed).
        let nowhere = Path::new("no-such-relative-folder-n3");
        assert!(final_path(nowhere).is_none());
        assert!(!outside_roots(nowhere, &roots), "an unresolvable folder fails closed");
        let mut bad = roots.clone();
        bad.push(nowhere.to_path_buf());
        assert!(!outside_roots(&apart, &bad), "an unresolvable root fails closed");
    }

    /// N5: an entry inside a watched root that cannot be listed or read is
    /// seen as such (`has_unreadable`), outside and inside the saves; the
    /// saves copy refuses GENERIC_WATCH_UNREADABLE (not GENERIC_WATCH_TOO_BIG)
    /// for an unlistable saves folder and an unreadable save file.
    #[test]
    fn n5_unreadable_entries_in_a_watched_root_are_reported() {
        use crate::durable::generic_backup as gb;
        let deny = |p: &Path| tk::deny_read(p);
        let allow = |p: &Path| tk::allow_write(p);
        let t = tk::temp();
        let a = tk::mkdir(t.path(), r"la\larp");
        tk::put(&a, r"data\7952987A\saves\0001\s.sav", b"user save");
        tk::put(&a, r"cache\hidden\x.bin", b"x");
        let roots = vec![a.clone()];
        assert!(!fingerprint(&roots).unwrap().has_unreadable());
        // Elsewhere in the root: a folder that cannot be listed.
        let hidden = a.join(r"cache\hidden");
        assert!(deny(&hidden), "icacls /deny failed");
        let f = fingerprint(&roots);
        allow(&hidden);
        assert!(f.unwrap().has_unreadable(), "an unlistable folder in a watched root must be reported");
        // Inside the saves: an unlistable saves folder.
        let slot = a.join(r"data\7952987A\saves\0001");
        let gs = tk::mkdir(t.path(), r"runs\generic-saves");
        assert!(deny(&slot));
        let fp = fingerprint(&roots);
        let e = gb::copy_saves(&roots, &gs, "generic-5", WATCH_CAP).unwrap_err();
        allow(&slot);
        assert!(fp.unwrap().has_unreadable());
        assert_eq!(e.code, GENERIC_WATCH_UNREADABLE, "{e:?}");
        gb::discard(&gs, "generic-5", &roots).unwrap();
        // An unreadable save file (held open with no sharing).
        let h = tk::hold_no_share_for(&slot.join("s.sav"), std::time::Duration::from_secs(3));
        let e = gb::copy_saves(&roots, &gs, "generic-6", WATCH_CAP).unwrap_err();
        h.join().unwrap();
        assert_eq!(e.code, GENERIC_WATCH_UNREADABLE, "{e:?}");
        gb::discard(&gs, "generic-6", &roots).unwrap();
        assert_eq!(std::fs::read(slot.join("s.sav")).unwrap(), b"user save");
    }

    /// Item 2: a folder deeper than the depth limit inside a watched root is
    /// reported (`has_too_deep`), so a change below it cannot go unseen; a
    /// tree at the limit is not. The saves copy refuses its own code
    /// GENERIC_WATCH_TOO_DEEP for saves nested beyond the limit.
    #[test]
    fn item2_entries_beyond_the_depth_limit_are_reported() {
        use crate::durable::generic_backup as gb;
        let t = tk::temp();
        let a = tk::mkdir(t.path(), r"la\larp");
        let roots = vec![a.clone()];
        // WATCH_DEPTH - 1 folders below the root: every one is walked.
        let at_limit = vec!["d"; WATCH_DEPTH - 1].join("\\");
        tk::put(&a, &format!(r"{at_limit}\f.txt"), b"x");
        let f = fingerprint(&roots).unwrap();
        assert!(!f.has_too_deep() && f.entries.keys().any(|k| k.ends_with("f.txt")), "a tree at the limit is fully walked");
        // One more level: the deepest folder's content is beyond the limit.
        tk::put(&a, &format!(r"{at_limit}\d\g.txt"), b"x");
        assert!(fingerprint(&roots).unwrap().has_too_deep(), "an entry beyond the depth limit must be reported");
        // A change beyond the limit would otherwise be missed: the keys never name g.txt.
        assert!(!fingerprint(&roots).unwrap().entries.keys().any(|k| k.ends_with("g.txt")));
        // The saves copy: saves nested beyond the limit refuse with the same code.
        let b = tk::mkdir(t.path(), r"la2\larp");
        let deep = vec!["s"; WATCH_DEPTH].join("\\");
        tk::put(&b, &format!(r"data\7952987A\saves\{deep}\x.sav"), b"user save");
        let gs = tk::mkdir(t.path(), r"runs\generic-saves");
        let e = gb::copy_saves(std::slice::from_ref(&b), &gs, "generic-7", WATCH_CAP).unwrap_err();
        assert_eq!(e.code, GENERIC_WATCH_TOO_DEEP, "{e:?}");
        gb::discard(&gs, "generic-7", std::slice::from_ref(&b)).unwrap();
    }
}
