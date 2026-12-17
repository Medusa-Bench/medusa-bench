// SPDX-License-Identifier: GPL-3.0-or-later
//! G8 wizard gaps: adopt an existing copy (W0), the build verdict (W1),
//! deleting the copy itself behind a confirm step (W2 undo), the PresentMon
//! provisioning check and the Ready summary (W5). Same rules as the rest of
//! the crate: the play install is only read, nothing is deleted recursively,
//! every refusal is a fixed code and a plain sentence without a path.

use crate::{chain_plain, local_appdata, refuse, store, unix_secs, InstallPins, Marker, Refusal, Res};
use mbench_detect::config::{self, Config};
use mbench_detect::fsread::{self, ATTR_SKIP};
use mbench_detect::scan::{self, HostEnv};
use serde::Serialize;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The verdict on a game build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Supported,
    /// A game exe was found and is not the pinned build.
    UnsupportedBuild,
    /// No game exe could be reached (`game-dir.txt` missing or wrong).
    Unverified,
}

/// The build verdict for a larp package folder. Read-only.
pub fn build_verdict(pkg: &Path) -> Verdict {
    match mbench_detect::runners::package_build(pkg).as_deref() {
        Some("1.0.2.1") => Verdict::Supported,
        Some(_) => Verdict::UnsupportedBuild,
        None => Verdict::Unverified,
    }
}

/// Refuse a package whose game build is not the pinned one.
pub fn require_supported(pkg: &Path) -> Res<Verdict> {
    match build_verdict(pkg) {
        Verdict::UnsupportedBuild => refuse("UNSUPPORTED_BUILD", "This game build is not one Medusa Bench supports yet, so it cannot be benchmarked."),
        v => Ok(v),
    }
}

fn save_config(env: &HostEnv, cfg: &Config) -> Res<()> {
    let la = local_appdata(env)?;
    let text = config::render(cfg);
    if config::parse(&text, Some(la), &mut mbench_detect::sys::drive_is_fixed).is_err() {
        return refuse("CONFIG_NOT_SAVED", "The setup file could not be saved (a path was not accepted).");
    }
    let sd = config::store_dir(la);
    store::make_dirs(&sd).and_then(|()| store::write_atomic(&config::config_path(la), text.as_bytes())).or_else(|_| refuse("CONFIG_NOT_SAVED", "The setup file could not be saved."))
}

/// Adopt an existing larp package folder as the benchmark copy: it must be a
/// package, a plain path and disjoint from the play install. A folder without
/// mbench's marker is only marked when the play install is known (or it is
/// already marked): with no play install on file an unmarked package could be
/// the user's own game install, so it is refused instead of being written into.
/// The play install is never touched. A copy with an unsupported game build is
/// refused.
pub fn adopt(env: &HostEnv, copy: &Path) -> Res<String> {
    let existing = config::load().ok().filter(|_| config::status().config_present);
    adopt_with(env, copy, existing)
}

pub fn adopt_with(env: &HostEnv, copy: &Path, existing: Option<Config>) -> Res<String> {
    let la = local_appdata(env)?.to_path_buf();
    let cfg_present = existing.is_some();
    let existing = existing.unwrap_or_else(|| config::defaults_for(&la));
    let ok_path = copy.to_str().is_some_and(|s| config::check_path(s, &mut mbench_detect::sys::drive_is_fixed).is_ok());
    if ok_path && copy.components().count() >= 3 && fsread::cloud_sync_root(copy).is_some() {
        return refuse("CLOUD_SYNC_PATH", fsread::CLOUD_SYNC_MESSAGE);
    }
    if !ok_path || !chain_plain(copy) || copy.components().count() < 3 {
        return refuse("PATH_INVALID", "That folder is not a plain path on a local drive.");
    }
    if !(scan::is_package(copy) || scan::is_generic_package(copy)) {
        return refuse("NOT_A_PACKAGE", "That folder does not look like a larp package (bin\\larp.exe and game-dir.txt or BUILD.txt).");
    }
    if let Some(p) = &existing.play_install {
        if !config::disjoint(copy, p) {
            return refuse("TARGET_IS_PLAY_INSTALL", "The benchmark copy must be a separate folder from your own game install.");
        }
    }
    let marked = config::read_marker(copy);
    if existing.play_install.is_none() && marked.is_none() {
        return refuse("ADOPT_PLAY_INSTALL_UNSET", "Medusa Bench cannot tell whether that folder is your own game install, so it was left untouched. Finish the first-time setup (so your game install is known) or make a benchmark copy instead.");
    }
    require_supported(copy)?;
    // d8: probe writability before the first write (marker and setup file).
    if marked.is_none() && !crate::probe_target_writable(copy) {
        return refuse("TARGET_NOT_WRITABLE", "That folder is not writable. Pick a folder you can write to, or check its permissions, then try again.");
    }
    let sd = config::store_dir(&la);
    if !crate::probe_target_writable(&sd) {
        return refuse("TARGET_NOT_WRITABLE", "Your mbench data folder is not writable, so the setup file cannot be saved.");
    }
    let id = match marked {
        Some(id) => id,
        None => {
            let id = crate::new_copy_id()?;
            let m = Marker { schema: "mbench-benchcopy/1".into(), created_by: config::MARKER_CREATED_BY.into(), copy_id: id.clone(), created: unix_secs(), files: 0 };
            let text = serde_json::to_string_pretty(&m).map_err(|_| Refusal { code: "COPY_FAILED", text: "The marker could not be made.".into() })?;
            store::write_atomic(&copy.join(config::MARKER_NAME), text.as_bytes()).or_else(|_| refuse("COPY_FAILED", "The marker could not be written."))?;
            id
        }
    };
    let cfg = Config {
        play_install: existing.play_install.clone(),
        bench_root: copy.to_path_buf(),
        runs_root: if cfg_present { existing.runs_root } else { sd.join("runs") },
        presentmon: if cfg_present { existing.presentmon } else { sd.join("presentmon").join(mbench_presentmon::pin::PM_ASSET) },
    };
    save_config(env, &cfg)?;
    Ok(id)
}

/// The confirm word for deleting the copy: the first 8 characters of its copy id.
pub fn confirm_word(copy_id: &str) -> String {
    copy_id.chars().take(8).collect()
}

/// What deleting the copy did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CopyRemoved {
    pub files: u64,
    pub folders: u64,
}

/// Delete the benchmark copy folder itself. Two steps: without `confirm` it
/// refuses with `CONFIRM_NEEDED` and the word to type; with the right word it
/// removes files one at a time and empty folders bottom-up (no recursive delete),
/// and only when the folder carries mbench's marker, is not the developer's copy,
/// is disjoint from the play install, and holds no link or junction.
pub fn uninstall_copy(env: &HostEnv, cfg: &Config, confirm: Option<&str>) -> Res<CopyRemoved> {
    let la = local_appdata(env)?.to_path_buf();
    let root = &cfg.bench_root;
    let Some(id) = config::read_marker(root) else { return refuse("NO_MARKER", "That folder was not made or adopted by Medusa Bench, so it is left alone.") };
    if let Some(p) = &cfg.play_install {
        if !config::disjoint(root, p) {
            return refuse("TARGET_IS_PLAY_INSTALL", "The benchmark copy must be a separate folder from your own game install.");
        }
    }
    if root.components().count() < 3 || !chain_plain(root) {
        return refuse("PATH_INVALID", "That folder is not a plain path on a local drive.");
    }
    if confirm != Some(confirm_word(&id).as_str()) {
        return refuse("CONFIRM_NEEDED", &format!("This deletes the benchmark copy and its saves. Run it again with the confirm word {} to go ahead.", confirm_word(&id)));
    }
    // Walk first (refuse on any link), then delete files, then folders deepest first.
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = vec![root.clone()];
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { return refuse("COPY_UNREADABLE", "The benchmark copy could not be read, so nothing was deleted.") };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { return refuse("COPY_UNREADABLE", "The benchmark copy could not be read, so nothing was deleted.") };
            if m.file_attributes() & ATTR_SKIP != 0 {
                return refuse("REPARSE_IN_PATH", "The copy holds a link or junction, so nothing was deleted.");
            }
            if m.is_dir() {
                dirs.push(e.path());
                stack.push(e.path());
            } else {
                files.push(e.path());
            }
        }
    }
    let mut done = CopyRemoved::default();
    // The marker (new name, or the old one from before the rename) goes last.
    let markers: Vec<PathBuf> = [config::MARKER_NAME, config::LEGACY_MARKER_NAME].iter().map(|n| root.join(n)).filter(|p| fsread::exists_nofollow(p)).collect();
    for f in files.iter().filter(|f| !markers.contains(f)) {
        store::delete_file(f).or_else(|_| refuse("DELETE_FAILED", "A file could not be deleted; the rest was kept."))?;
        done.files += 1;
    }
    // The marker goes last among files so a half-deleted copy is still recognised.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs.iter().filter(|d| *d != root) {
        store::delete_empty_dir(d).or_else(|_| refuse("DELETE_FAILED", "A folder could not be deleted; the rest was kept."))?;
        done.folders += 1;
    }
    for marker in &markers {
        store::delete_file(marker).or_else(|_| refuse("DELETE_FAILED", "The marker could not be deleted."))?;
    }
    store::delete_empty_dir(root).or_else(|_| refuse("DELETE_FAILED", "The copy folder could not be deleted."))?;
    done.files += 1;
    done.folders += 1;
    // The setup file must not keep naming the deleted copy: when it does, reset
    // it so the status reads as a clean PC again (runs and results are kept).
    let cfg_path = config::config_path(&la);
    if fsread::exists_nofollow(&cfg_path) {
        let same = config::load_from(Some(&la), &mut mbench_detect::sys::drive_is_fixed).ok().is_some_and(|c| {
            mbench_detect::paths::cmp_form(&c.bench_root.to_string_lossy()) == mbench_detect::paths::cmp_form(&root.to_string_lossy())
        });
        if same {
            if !chain_plain(&cfg_path) || !fsread::is_plain_file(&cfg_path) {
                return refuse("CONFIG_NOT_SAVED", "The benchmark copy was deleted, but the setup file is not a plain file and was left in place.");
            }
            store::delete_file(&cfg_path).map_err(|_| Refusal { code: "CONFIG_NOT_SAVED", text: "The benchmark copy was deleted, but the setup file could not be reset.".into() })?;
        }
    }
    Ok(done)
}

/// d8: remove the unfinished `<to>.partial` folder left by an interrupted
/// make-copy. Only a plain folder on a fixed local drive, with no link or
/// junction inside, and no finished copy marker; files are deleted one at a
/// time and folders deepest first (no recursive delete). Returns the number of
/// files removed.
pub fn discard_partial(env: &HostEnv, to: &Path) -> Res<u64> {
    let _ = local_appdata(env)?;
    let s = to.to_str().ok_or(Refusal { code: "PATH_INVALID", text: "That folder is not a plain path on a local drive.".into() })?;
    let to = config::check_path(s, &mut mbench_detect::sys::drive_is_fixed).map_err(|_| Refusal { code: "PATH_INVALID", text: "That folder is not a plain path on a local drive.".into() })?;
    let partial = crate::partial_of(&to);
    if !fsread::exists_nofollow(&partial) {
        return refuse("NO_PARTIAL", "There is no unfinished copy to remove.");
    }
    if !chain_plain(&partial) || !fsread::is_plain_dir(&partial) {
        return refuse("PARTIAL_REFUSED", "The unfinished copy goes through a link or is not a plain folder, so nothing was removed.");
    }
    if config::read_marker(&partial).is_some() {
        return refuse("PARTIAL_REFUSED", "That folder looks like a finished copy, not a leftover, so it was not removed.");
    }
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = vec![partial.clone()];
    let mut stack = vec![partial.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { return refuse("COPY_UNREADABLE", "The unfinished copy could not be read, so nothing was removed.") };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { return refuse("COPY_UNREADABLE", "The unfinished copy could not be read, so nothing was removed.") };
            if m.file_attributes() & ATTR_SKIP != 0 {
                return refuse("REPARSE_IN_PATH", "The unfinished copy holds a link or junction, so nothing was removed.");
            }
            if m.is_dir() {
                dirs.push(e.path());
                stack.push(e.path());
            } else {
                files.push(e.path());
            }
        }
    }
    let n = files.len() as u64;
    for f in &files {
        store::delete_file(f).or_else(|_| refuse("DELETE_FAILED", "A file could not be deleted; the rest was kept."))?;
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in &dirs {
        store::delete_empty_dir(d).or_else(|_| refuse("DELETE_FAILED", "A folder could not be deleted; the rest was kept."))?;
    }
    Ok(n)
}

/// PresentMon provisioning with an explicit size and sha256 pin.
fn presentmon_check_pin(cfg: &Config, size: u64, sha: Option<[u8; 32]>) -> Res<()> {
    if !fsread::is_plain_file(&cfg.presentmon) || !chain_plain(&cfg.presentmon) {
        return refuse("PRESENTMON_MISSING", "PresentMon (the frame-time recorder) is not in place. Put the pinned PresentMon 2.6.1 in your mbench folder.");
    }
    let Some(want) = sha else {
        return refuse("PRESENTMON_WRONG", "The PresentMon file is not the pinned version, so it will not be used.");
    };
    match fsread::sha256_file(&cfg.presentmon, Some(size)) {
        Ok((h, n)) if n == size && h.eq_ignore_ascii_case(&fsread::hex(&want)) => Ok(()),
        _ => refuse("PRESENTMON_WRONG", "The PresentMon file is not the pinned version, so it will not be used."),
    }
}

/// PresentMon provisioning: the file at the configured path must be the pinned
/// size and sha256. (The signature is checked by `mbench presentmon verify`.)
pub fn presentmon_check(cfg: &Config) -> Res<()> {
    use mbench_presentmon::pin::{PM_SHA256, PM_SIZE};
    presentmon_check_pin(cfg, PM_SIZE, Some(PM_SHA256))
}

/// The Ready summary lines (GPU, driver, preset). Plain text, no paths.
pub fn ready_lines(preset: &str) -> Vec<String> {
    let mut v = Vec::new();
    match mbench_detect::sys::real_gpu() {
        Ok(g) => {
            let vendor = match g.vendor_id {
                0x1002 => "AMD (tested)",
                0x10de => "NVIDIA (untested)",
                0x8086 => "Intel (untested)",
                _ => "unknown vendor (untested)",
            };
            v.push(format!("GPU: {} - {} MB - {vendor}", g.name, g.dedicated_vram_mb));
            v.push(format!("Driver: {}", g.umd_version.as_deref().unwrap_or("unknown")));
        }
        Err(_) => {
            v.push("GPU: not detected".into());
            v.push("Driver: unknown".into());
        }
    }
    v.push(format!("Preset: {preset}"));
    v
}

// ---------------------------------------------------------------------------
// read-only setup status query
// ---------------------------------------------------------------------------

/// The state of the configured benchmark copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyStatus {
    Missing,
    NotMarked,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CopyState {
    pub status: CopyStatus,
    /// The configured benchmark copy path (None when there is no data folder).
    pub path: Option<PathBuf>,
    pub reason: String,
}

/// The state of the staged tools (ViceHook and Director).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolsStatus {
    /// Installed and matching both the setup record and the pins.
    Installed,
    Missing,
    Tampered,
    Foreign,
    /// A11: exactly what setup added (matches the setup record), but not this
    /// version's pins: left over from before an update. Reinstall fixes it.
    OutOfDate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolsState {
    pub status: ToolsStatus,
    /// True only when every staged tool matches its setup record and pin.
    pub verified: bool,
    pub reason: String,
    /// Tool files that failed their check, relative to the tool store.
    pub problems: Vec<String>,
}

/// The state of the configured PresentMon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentmonStatus {
    Ok,
    Missing,
    Wrong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PresentmonState {
    pub status: PresentmonStatus,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlayInstallState {
    /// The play install chosen in the setup file, if any.
    pub chosen: Option<PathBuf>,
    /// Other larp packages the usual scan finds (excluding the benchmark copy).
    pub detected: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeState {
    /// Detected runtimes (packages and portable runner folders).
    pub runtimes: Vec<mbench_detect::runtimes::RuntimeInfo>,
    /// The saved default runtime: valid, stale or missing.
    pub default: mbench_detect::runtimes::DefaultRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupIssue {
    pub code: &'static str,
    pub text: String,
}

/// The read-only setup report for the launcher: one structured, truthful state
/// per setup item with plain reasons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupState {
    pub first_run: bool,
    pub config_present: bool,
    pub config_error: Option<SetupIssue>,
    pub benchmark_copy: CopyState,
    /// P1-9: the copy is ready but has no game-created saves/settings yet, so
    /// starting the benchmark copy once is still a to-do.
    pub first_start_todo: bool,
    /// Save import: the copy is ready but its saves folder holds no save (or
    /// that cannot be told), so copying a save into it is still a to-do
    /// (`COPY_NO_SAVE`, action `mbench setup import-save`).
    pub no_save_todo: bool,
    /// F3: plain line when an interrupted save import left folders beside the
    /// copy's saves folder (then the to-do is the import, never the first start).
    pub import_leftover: Option<String>,
    /// D: an import leftover is a link or junction: the to-do is the manual
    /// step of the `import_leftover` line, never `mbench setup import-save`.
    pub import_blocked: bool,
    /// g10: the copy has its files but its first start was not confirmed (the game closed or
    /// crashed by itself; the runs folder's note names this copy). `first_start_todo` is then
    /// true as well, so the first-start action is offered again.
    pub first_start_unconfirmed: bool,
    pub tools: ToolsState,
    pub presentmon: PresentmonState,
    pub play_install: PlayInstallState,
    pub runtime: RuntimeState,
}

/// True when the copy holds a data folder with both a `saves` folder and
/// `settings.ini` (what the game writes on its first start).
pub(crate) fn copy_saves_ready(root: &Path) -> bool {
    let data = root.join("data");
    if !fsread::is_plain_dir(&data) {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(&data) else { return false };
    rd.flatten().any(|e| {
        let d = e.path();
        fsread::is_plain_dir(&d) && fsread::is_plain_dir(&d.join("saves")) && fsread::is_plain_file(&d.join("settings.ini"))
    })
}

fn copy_state(cfg: &Config) -> CopyState {
    let path = cfg.bench_root.clone();
    if path.as_os_str().is_empty() || !fsread::exists_nofollow(&path) {
        return CopyState { status: CopyStatus::Missing, path: (!path.as_os_str().is_empty()).then_some(path), reason: "No benchmark copy has been made yet.".into() };
    }
    if fsread::cloud_sync_root(&path).is_some() {
        return CopyState { status: CopyStatus::Missing, path: Some(path), reason: fsread::CLOUD_SYNC_MESSAGE.into() };
    }
    if !chain_plain(&path) || !fsread::is_plain_dir(&path) {
        return CopyState { status: CopyStatus::Missing, path: Some(path), reason: "The benchmark copy folder is missing or goes through a link.".into() };
    }
    if config::read_marker(&path).is_some() {
        if scan::is_package(&path) || scan::is_generic_package(&path) {
            return CopyState { status: CopyStatus::Ready, path: Some(path), reason: "The benchmark copy is ready.".into() };
        }
        return CopyState { status: CopyStatus::NotMarked, path: Some(path), reason: "The benchmark copy folder is not a larp package any more.".into() };
    }
    CopyState { status: CopyStatus::NotMarked, path: Some(path), reason: "That folder is not marked as a benchmark copy; make or adopt one first.".into() }
}

fn tools_state(store_dir: &Path, pins: &InstallPins) -> ToolsState {
    let tool_rels = [crate::VH_REL, crate::DIRECTOR_REL];
    let m = match crate::read_manifest(store_dir) {
        Ok(Some(m)) => m,
        Ok(None) => {
            let present = tool_rels.iter().any(|r| fsread::exists_nofollow(&store_dir.join(r)));
            return if present {
                ToolsState { status: ToolsStatus::Foreign, verified: false, reason: "Tool files are present that setup did not add.".into(), problems: Vec::new() }
            } else {
                ToolsState { status: ToolsStatus::Missing, verified: false, reason: "The benchmark tools have not been added yet.".into(), problems: Vec::new() }
            };
        }
        Err(r) => return ToolsState { status: ToolsStatus::Foreign, verified: false, reason: r.text, problems: Vec::new() },
    };
    let (mut foreign, mut tampered, mut missing, mut old) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for rel in tool_rels {
        let Some(entry) = m.files.iter().find(|f| f.rel == rel) else {
            missing.push(rel.to_string());
            continue;
        };
        let dest = store_dir.join(rel);
        if !fsread::exists_nofollow(&dest) {
            missing.push(rel.to_string());
            continue;
        }
        if !chain_plain(&dest) || !fsread::is_plain_file(&dest) {
            foreign.push(rel.to_string());
            continue;
        }
        let Ok((actual, n)) = fsread::sha256_file(&dest, Some(entry.size)) else {
            tampered.push(rel.to_string());
            continue;
        };
        if n != entry.size || !actual.eq_ignore_ascii_case(&entry.sha256) {
            tampered.push(rel.to_string());
            continue;
        }
        let pin_ok = if rel == crate::VH_REL {
            (pins.verify_vicehook)(&dest).is_ok_and(|vh| vh.eq_ignore_ascii_case(&actual))
        } else {
            pins.director_sha256.is_some_and(|w| actual.eq_ignore_ascii_case(&fsread::hex(&w)))
        };
        if !pin_ok {
            old.push(rel.to_string());
        }
    }
    if !foreign.is_empty() {
        ToolsState { status: ToolsStatus::Foreign, verified: false, reason: "Something that is not a plain file is where a benchmark tool belongs.".into(), problems: foreign }
    } else if !tampered.is_empty() {
        ToolsState { status: ToolsStatus::Tampered, verified: false, reason: "A benchmark tool file was changed by something else after setup added it. Run mbench setup install.".into(), problems: tampered }
    } else if !old.is_empty() {
        ToolsState { status: ToolsStatus::OutOfDate, verified: false, reason: "These tools are not the version this build uses. Reinstall them.".into(), problems: old }
    } else if !missing.is_empty() {
        ToolsState { status: ToolsStatus::Missing, verified: false, reason: "A benchmark tool file is missing; add the tools again.".into(), problems: missing }
    } else {
        ToolsState { status: ToolsStatus::Installed, verified: true, reason: "The benchmark tools are installed and match their pins.".into(), problems: Vec::new() }
    }
}

fn presentmon_state(cfg: &Config, pins: &InstallPins) -> PresentmonState {
    let path = cfg.presentmon.clone();
    match presentmon_check_pin(cfg, pins.presentmon_size, pins.presentmon_sha256) {
        Ok(()) => PresentmonState { status: PresentmonStatus::Ok, path, reason: "PresentMon is in place and matches the pinned build.".into() },
        Err(r) if r.code == "PRESENTMON_MISSING" => PresentmonState { status: PresentmonStatus::Missing, path, reason: r.text },
        Err(r) => PresentmonState { status: PresentmonStatus::Wrong, path, reason: r.text },
    }
}

/// The read-only setup state of this PC, using the compiled-in pins. Nothing
/// is created, written or deleted.
pub fn setup_state(env: &HostEnv) -> SetupState {
    setup_state_with(env, &InstallPins::real())
}

/// [`setup_state`] with explicit pins (tests and callers that pin separately).
pub fn setup_state_with(env: &HostEnv, pins: &InstallPins) -> SetupState {
    let mut drive_ok = mbench_detect::sys::drive_is_fixed;
    let la = env.local_appdata.as_deref();
    let config_present = la.is_some_and(|l| fsread::exists_nofollow(&config::config_path(l)));
    let (cfg, config_error) = match config::load_from(la, &mut drive_ok) {
        Ok(c) => (c, None),
        Err(e) => {
            let fallback = match la {
                Some(l) => config::defaults_for(l),
                None => Config { play_install: None, bench_root: PathBuf::new(), runs_root: PathBuf::new(), presentmon: PathBuf::new() },
            };
            (fallback, Some(SetupIssue { code: e.code(), text: e.plain().to_string() }))
        }
    };
    let store = la.map(config::store_dir).unwrap_or_default();
    let benchmark_copy = copy_state(&cfg);
    let ready = benchmark_copy.status == CopyStatus::Ready;
    let ready_copy = benchmark_copy.path.as_deref().filter(|_| ready);
    let leftovers = ready_copy.map(mbench_detect::savepaths::import_leftovers).unwrap_or_default();
    let import_leftover = benchmark_copy.path.as_deref().and_then(|p| mbench_detect::savepaths::import_leftover_line(p, &leftovers));
    let import_blocked = benchmark_copy.path.as_deref().is_some_and(|p| mbench_detect::savepaths::import_blocked(p, &leftovers));
    // g10: files there but the first start was not confirmed: the first start is offered again.
    let first_start_unconfirmed = ready_copy.is_some_and(|p| copy_saves_ready(p) && config::first_start_unconfirmed(&cfg.runs_root, p));
    // F3: with an interrupted import's folders beside the saves the to-do is the import.
    let first_start_todo = (import_leftover.is_none() && ready_copy.is_some_and(|p| !copy_saves_ready(p))) || first_start_unconfirmed;
    // N4: a copy that holds a save is no to-do, even with an interrupted import's folders beside it.
    let no_save_todo = ready_copy.is_some_and(|p| mbench_detect::savepaths::package_has_save(p) != Some(true));
    let tools = tools_state(&store, pins);
    let presentmon = presentmon_state(&cfg, pins);
    let found = crate::detect(env, &[]);
    let detected = crate::play_candidates(&found, &cfg);
    let runtimes = mbench_detect::runtimes::list_scan(env, &found);
    let default = match la {
        Some(l) => mbench_detect::runtimes::read_default_validated(&config::store_dir(l), &runtimes),
        None => mbench_detect::runtimes::DefaultRuntime::Missing,
    };
    let first_run = !config_present && benchmark_copy.status != CopyStatus::Ready;
    SetupState {
        first_run,
        config_present,
        config_error,
        benchmark_copy,
        first_start_todo,
        no_save_todo,
        import_leftover,
        import_blocked,
        first_start_unconfirmed,
        tools,
        presentmon,
        play_install: PlayInstallState { chosen: cfg.play_install.clone(), detected },
        runtime: RuntimeState { runtimes, default },
    }
}
