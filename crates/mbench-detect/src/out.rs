// SPDX-License-Identifier: GPL-3.0-or-later
//! The ONE output module (SR11): the only non-test-kit place where write APIs
//! may appear (the grep gate in `crates/mbench/tests/gates.rs` allows exactly
//! this file). Output goes through a staging folder inside `--out`:
//!
//! 1. [`create_staging`] validates `--out` (SEC-F2 guard), refuses when a
//!    `.staging-*` folder is already there, and creates a fresh one;
//! 2. [`Staging::write`] creates files with `create_new` (never overwrites);
//! 3. [`Staging::promote`] moves them into `--out` without replacing anything;
//! 4. [`Staging::discard`] deletes only what this staging wrote.
//!
//! There is no recursive delete anywhere. On a privacy self-test hit the caller
//! calls `discard()`: nothing reaches `--out`.
//!
//! S5b (SEC5-1, R4-1) adds the pm side: [`ensure_out_dir`] creates at most
//! `lbench\pm` under an existing `%LOCALAPPDATA%`; [`create_staging_protected`]
//! makes a staging folder a child process (PresentMon) writes into, with a
//! protected DACL (current user + SYSTEM, no inheritance) and refuses a
//! leftover with [`OutErr::StagingLeftover`]; [`Staging::expect_external`],
//! [`Staging::seal_check`] and [`Staging::promote_with`] handle the
//! child-written file.

use crate::fsread::{exists_nofollow, is_plain_dir, is_plain_file, meta, open_dir_query, ATTR_REPARSE_POINT, ATTR_SKIP};
use crate::guard::{check_target, GuardErr};
use crate::paths::is_reserved_name;
use crate::scan::HostEnv;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, GetFinalPathNameByHandleW, MoveFileExW, FILE_NAME_NORMALIZED, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Debug, PartialEq, Eq)]
pub enum OutErr {
    Guard(GuardErr),
    /// `--out` does not exist or is not a plain folder.
    OutDirMissing,
    /// A `.staging-*` entry is already in `--out` (a leftover; look at it first).
    StagingExists,
    /// The staging folder is not a plain folder any more (swapped for a junction).
    StagingTampered,
    /// `rel` is not `name` or `scenes/name`, or `name` is not allowed.
    BadName,
    /// A destination already exists; nothing was moved.
    DestinationExists(String),
    /// A file could not be created or written.
    Io,
    /// Promotion stopped part-way: `moved` files are already in `--out`.
    PartialPromote { moved: usize },
    /// A moved file's final path is not under `--out`.
    EscapedOutDir(String),
    /// `PM_STAGING_LEFTOVER` (exit 3): a `.staging-*` entry is already in the
    /// pm out dir. Carries its name only (printable ASCII, `?` for anything
    /// else), never a path. Nothing is deleted.
    StagingLeftover(String),
    /// `PM_STAGING_UNEXPECTED` (exit 3): after the child exited the staging
    /// folder held `count` entries nobody recorded. They are not deleted.
    StagingUnexpected { count: usize },
    /// `PM_OUT_DIR_NOT_OWNED` (exit 3): an existing `mbench` / `pm` folder is
    /// not a plain folder owned by the current user.
    OutDirNotOwned,
    /// `ensure_out_dir` was asked for anything but `%LOCALAPPDATA%\mbench\pm`.
    NotDefaultOutDir,
    /// A kept child-written file is absent or not a plain file at promote.
    ExternalMissing(String),
}

impl OutErr {
    /// The S5b refusal code for the pm-only variants (all exit 3).
    pub fn pm_code(&self) -> Option<&'static str> {
        match self {
            OutErr::StagingLeftover(_) => Some("PM_STAGING_LEFTOVER"),
            OutErr::StagingUnexpected { .. } => Some("PM_STAGING_UNEXPECTED"),
            OutErr::OutDirNotOwned => Some("PM_OUT_DIR_NOT_OWNED"),
            _ => None,
        }
    }

    /// The manual-cleanup sentence for `PM_STAGING_LEFTOVER` (folder name
    /// relative to the out dir only).
    pub fn cleanup_sentence(&self) -> Option<String> {
        match self {
            OutErr::StagingLeftover(n) => Some(format!(
                "A folder named {n} is already in the out folder, left by an earlier or a concurrent run. mbench does not delete folders it did not create in this run: make sure no other mbench pm run is active, look at it, then delete it by hand."
            )),
            _ => None,
        }
    }
}

impl From<GuardErr> for OutErr {
    fn from(g: GuardErr) -> Self {
        OutErr::Guard(g)
    }
}

/// What `promote` achieved.
#[derive(Debug, PartialEq, Eq)]
pub struct Promoted {
    pub files: Vec<PathBuf>,
    /// False when the staging folder could not be removed (something else is in it).
    pub staging_removed: bool,
}

pub struct Staging {
    out_dir: PathBuf,
    dir: PathBuf,
    /// The OS's final path of `dir` right after it was created (S3 carry-over 2):
    /// `discard` deletes nothing unless the folder still resolves to it.
    final_dir: PathBuf,
    scenes_made: bool,
    /// (rel name with `/`, staged path)
    files: Vec<(String, PathBuf)>,
    /// Fixed names a child process may create at the top of the staging folder.
    externals: Vec<String>,
}

/// The only names [`Staging::expect_external`] accepts (SEC5-1).
pub const EXTERNAL_NAMES: &[&str] = &["capture.csv"];

static COUNTER: AtomicU32 = AtomicU32::new(0);
const SUB: &str = "scenes";

fn plain_dir_not_reparse(p: &Path) -> bool {
    meta(p).is_some_and(|m| m.is_dir() && m.file_attributes() & ATTR_REPARSE_POINT == 0)
}

/// `name` matches `^[a-z0-9][a-z0-9._-]{0,62}[a-z0-9]$` and is no device name.
fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    let ok = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    (2..=64).contains(&b.len()) && ok(b[0]) && ok(b[b.len() - 1]) && b.iter().all(|&c| ok(c) || matches!(c, b'.' | b'_' | b'-')) && !is_reserved_name(n)
}

fn split_rel(rel: &str) -> Option<(bool, &str)> {
    match rel.split_once('/') {
        None => valid_name(rel).then_some((false, rel)),
        Some((d, n)) if d == SUB && valid_name(n) => Some((true, n)),
        _ => None,
    }
}

/// Validate `out_dir` against `roots` (see [`crate::guard::protected_roots`]) and
/// create a fresh staging folder inside it. `out_dir` must already exist.
pub fn create_staging(out_dir: &Path, roots: &[PathBuf]) -> Result<Staging, OutErr> {
    make_staging(out_dir, roots, false)
}

/// SEC5-1 / SEC5-3: like [`create_staging`], for a staging folder a child
/// process writes into. The folder is created with the protected DACL of
/// [`protected_sddl`] (current user + SYSTEM, full control, no inheritance,
/// owner = current user). A leftover `.staging-*` gives
/// [`OutErr::StagingLeftover`]; nothing is deleted.
pub fn create_staging_protected(out_dir: &Path, roots: &[PathBuf]) -> Result<Staging, OutErr> {
    make_staging(out_dir, roots, true)
}

/// SC-1: add one new file `name` (a valid output name) to a run folder that
/// already exists (a plain folder, not a link). Never overwrites.
pub fn write_new_file_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), OutErr> {
    if !valid_name(name) || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(dir.join(name)).map_err(|_| OutErr::Io)?;
    f.write_all(bytes).map_err(|_| OutErr::Io)?;
    f.flush().map_err(|_| OutErr::Io)
}

/// S-OPTI (F1): the points of [`write_new_file_staged_in_with`] a test may stop
/// at, as if the process were killed there (nothing after it runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagePoint {
    /// The stage file is created, nothing written (0 bytes).
    Created,
    /// The first half of the bytes is written.
    HalfWritten,
    /// All bytes are written and flushed; not renamed yet.
    Flushed,
}

/// S-OPTI (F1): add one new file `name` to the plain folder `dir` so that the
/// final name only ever holds the complete, flushed bytes: `stage` (a valid
/// output name, the caller's own) is created new, written, flushed to disk,
/// then renamed to `name` with `MoveFileExW(MOVEFILE_WRITE_THROUGH)` and NO
/// `MOVEFILE_REPLACE_EXISTING` (an existing final file refuses, create-new
/// semantics kept). A stage leftover of an interrupted earlier call is
/// removed first (a plain file only; a link there refuses). On a failure
/// the stage is removed and the final name is untouched.
pub fn write_new_file_staged_in(dir: &Path, name: &str, stage: &str, bytes: &[u8]) -> Result<(), OutErr> {
    write_new_file_staged_in_with(dir, name, stage, bytes, &mut |_| true)
}

/// [`write_new_file_staged_in`] with a fault seam: `go(point)` returning false
/// stops right there with [`OutErr::Io`] and no cleanup (a simulated kill;
/// production passes `|_| true`).
pub fn write_new_file_staged_in_with(dir: &Path, name: &str, stage: &str, bytes: &[u8], go: &mut dyn FnMut(StagePoint) -> bool) -> Result<(), OutErr> {
    if !valid_name(name) || !valid_name(stage) || name == stage || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let (sp, dp) = (dir.join(stage), dir.join(name));
    if exists_nofollow(&dp) {
        return Err(OutErr::Io);
    }
    if !drop_state_file(dir, stage) {
        return Err(OutErr::BadName);
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(&sp).map_err(|_| OutErr::Io)?;
    let fail = |f: File| {
        drop(f);
        let _ = fs::remove_file(&sp);
        Err(OutErr::Io)
    };
    if !go(StagePoint::Created) {
        return Err(OutErr::Io);
    }
    let half = bytes.len() / 2;
    if f.write_all(&bytes[..half]).is_err() {
        return fail(f);
    }
    if !go(StagePoint::HalfWritten) {
        return Err(OutErr::Io);
    }
    if f.write_all(&bytes[half..]).is_err() || f.sync_all().is_err() {
        return fail(f);
    }
    drop(f);
    if !go(StagePoint::Flushed) {
        return Err(OutErr::Io);
    }
    let (s, t): (Vec<u16>, Vec<u16>) = (sp.as_os_str().encode_wide().chain([0]).collect(), dp.as_os_str().encode_wide().chain([0]).collect());
    // No MOVEFILE_REPLACE_EXISTING: an existing final file is an error.
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(PCWSTR(s.as_ptr()), PCWSTR(t.as_ptr()), MOVE_FILE_FLAGS(MOVEFILE_WRITE_THROUGH.0)) }.is_err() {
        let _ = fs::remove_file(&sp);
        return Err(OutErr::Io);
    }
    Ok(())
}

/// T5/T6: a looser file or folder name than [`valid_name`] for the files of a run folder a
/// session launch is split into (`ViceHook.log`, `director-<ms>-p1`): ASCII letters, digits,
/// `.` `_` `-`, 1 to 64 long, not starting with a dot, no device name.
fn valid_loose_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=64).contains(&b.len()) && b[0] != b'.' && b.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-')) && !is_reserved_name(n)
}

/// T5/T6: make the folder `name` in the plain folder `parent` (an existing plain folder is fine).
pub fn ensure_dir_in(parent: &Path, name: &str) -> Result<PathBuf, OutErr> {
    if !valid_loose_name(name) || !plain_dir_not_reparse(parent) {
        return Err(OutErr::BadName);
    }
    let d = parent.join(name);
    if !plain_dir_not_reparse(&d) {
        if meta(&d).is_some() {
            return Err(OutErr::Io);
        }
        fs::create_dir(&d).map_err(|_| OutErr::Io)?;
    }
    Ok(d)
}

/// T5: add one new file (any [`valid_loose_name`]) to a plain folder; never overwrites.
pub fn write_new_loose_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), OutErr> {
    if !valid_loose_name(name) || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(dir.join(name)).map_err(|_| OutErr::Io)?;
    f.write_all(bytes).map_err(|_| OutErr::Io)?;
    f.flush().map_err(|_| OutErr::Io)
}

/// Live numbers (stdout-mode capture): create one new file `name` (any
/// [`valid_loose_name`]) in the plain folder `dir` and return it open for
/// writing with NO sharing: while the caller holds it, no other open of that
/// file (read, write or delete) succeeds. Create-new (never an existing file,
/// never through a link at `name`); the same name and folder checks as
/// [`write_new_loose_in`]. The caller writes through the handle and drops it.
pub fn create_new_held_in(dir: &Path, name: &str) -> Result<File, OutErr> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    if !valid_loose_name(name) || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(dir.join(name)).map_err(|_| OutErr::Io)
}

/// T6: append to a log file of a plain folder (made when missing).
pub fn append_loose_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), OutErr> {
    if !valid_loose_name(name) || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let mut f = OpenOptions::new().append(true).create(true).open(dir.join(name)).map_err(|_| OutErr::Io)?;
    f.write_all(bytes).map_err(|_| OutErr::Io)
}

/// 0.1.4: replace the existing plain file `name` (any [`valid_loose_name`]) of the plain
/// folder `dir` with `bytes`, so that `name` only ever holds the old or the complete new
/// bytes: `stage` (the caller's own loose name) is created new (a plain-file leftover of
/// an interrupted earlier call is removed first; a link there refuses), written, flushed
/// to disk, then moved over `name` with `MoveFileExW(MOVEFILE_REPLACE_EXISTING |
/// MOVEFILE_WRITE_THROUGH)`. `name` must already be a plain file (never a link, never a
/// new file). On a failure the stage is removed and `name` is untouched.
pub fn replace_loose_file_in(dir: &Path, name: &str, stage: &str, bytes: &[u8]) -> Result<(), OutErr> {
    if !valid_loose_name(name) || !valid_loose_name(stage) || name == stage || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let (sp, dp) = (dir.join(stage), dir.join(name));
    if !is_plain_file(&dp) {
        return Err(OutErr::BadName);
    }
    if exists_nofollow(&sp) && !(is_plain_file(&sp) && fs::remove_file(&sp).is_ok()) {
        return Err(OutErr::BadName);
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(&sp).map_err(|_| OutErr::Io)?;
    if f.write_all(bytes).is_err() || f.sync_all().is_err() {
        drop(f);
        let _ = fs::remove_file(&sp);
        return Err(OutErr::Io);
    }
    drop(f);
    let (s, t): (Vec<u16>, Vec<u16>) = (sp.as_os_str().encode_wide().chain([0]).collect(), dp.as_os_str().encode_wide().chain([0]).collect());
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(PCWSTR(s.as_ptr()), PCWSTR(t.as_ptr()), MOVE_FILE_FLAGS(MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0)) }.is_err() {
        let _ = fs::remove_file(&sp);
        return Err(OutErr::Io);
    }
    Ok(())
}

/// T6: delete one plain file of a plain folder.
pub fn discard_loose_file_in(dir: &Path, name: &str) -> bool {
    valid_loose_name(name) && plain_dir_not_reparse(dir) && is_plain_file(&dir.join(name)) && fs::remove_file(dir.join(name)).is_ok()
}

/// T6: delete a folder that holds only plain files (its files, then the folder).
pub fn discard_flat_dir(dir: &Path) -> bool {
    if !plain_dir_not_reparse(dir) {
        return false;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if is_plain_file(&p) {
                let _ = fs::remove_file(&p);
            }
        }
    }
    fs::remove_dir(dir).is_ok()
}

/// L2: the stop-request file (graceful stop after the current scene).
pub const STOP_FILE: &str = "stop-request.txt";
/// L3: the launcher's remembered window position and size.
pub const WINDOW_FILE: &str = "ui-window.txt";

/// `%LOCALAPPDATA%\mbench` (the old `lbench` while only that exists, see
/// [`crate::config::store_dir`]), where the state files live (not checked to exist).
pub fn state_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|v| crate::config::store_dir(Path::new(&v)))
}

/// L2/L3: a small state file of the tool (`stop-request.txt`, `ui-window.txt`)
/// directly in `dir` (`%LOCALAPPDATA%\lbench`, made when missing; its parent
/// must be a plain folder). `name` is a valid output name. The text is written
/// to a temp file beside it and renamed over any older copy.
pub fn put_state_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), OutErr> {
    if !valid_name(name) || bytes.len() > 4096 {
        return Err(OutErr::BadName);
    }
    if !plain_dir_not_reparse(dir) {
        if exists_nofollow(dir) || !dir.parent().is_some_and(plain_dir_not_reparse) {
            return Err(OutErr::OutDirMissing);
        }
        fs::create_dir(dir).map_err(|_| OutErr::Io)?;
    }
    let (tmp, dst) = (dir.join(format!("{name}.tmp")), dir.join(name));
    if exists_nofollow(&dst) && !is_plain_file(&dst) {
        return Err(OutErr::BadName);
    }
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_| OutErr::Io)?;
    f.write_all(bytes).map_err(|_| OutErr::Io)?;
    f.flush().map_err(|_| OutErr::Io)?;
    drop(f);
    fs::rename(&tmp, &dst).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        OutErr::Io
    })
}

/// 0.1.2: a file the user chose in the launcher's "Save as" dialog (any name the
/// dialog allows, in a plain existing folder; an existing file there must be a
/// plain file, and the dialog already asked before replacing it). The bytes go
/// to a new side file first and are renamed over the final name, so a failure
/// never leaves half a file.
pub fn put_user_file(path: &Path, bytes: &[u8]) -> Result<(), OutErr> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return Err(OutErr::BadName) };
    if name.is_empty() || is_reserved_name(name) || bytes.len() > 16 * 1024 * 1024 || !plain_dir_not_reparse(dir) {
        return Err(OutErr::BadName);
    }
    let (tmp, dst) = (dir.join(format!("{name}.mbench-part")), dir.join(name));
    if exists_nofollow(&dst) && !is_plain_file(&dst) {
        return Err(OutErr::BadName);
    }
    if exists_nofollow(&tmp) {
        if !is_plain_file(&tmp) {
            return Err(OutErr::BadName);
        }
        let _ = fs::remove_file(&tmp);
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_| OutErr::Io)?;
    let written = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(OutErr::Io);
    }
    fs::rename(&tmp, &dst).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        OutErr::Io
    })
}

/// L2: delete one state file made by [`put_state_file`] (a plain file only).
/// True when it is gone afterwards.
pub fn drop_state_file(dir: &Path, name: &str) -> bool {
    let p = dir.join(name);
    if !valid_name(name) {
        return false;
    }
    if !exists_nofollow(&p) {
        return true;
    }
    is_plain_file(&p) && fs::remove_file(&p).is_ok()
}

/// L4: keep the log of a refusal that happened before any run folder existed:
/// `<runs_root>\\<date>\\refusals\\<stamp>-<code>\\<file>`. `runs_root` must be
/// a plain folder already; `date`, `refusals` and `<stamp>-<code>` are created
/// as plain folders when absent (never a reparse point, never an overwrite:
/// the leaf folder must be new). `leaf` and `file` must be valid output names.
/// Returns the leaf folder.
pub fn write_refusal_log(runs_root: &Path, date: &str, leaf: &str, file: &str, bytes: &[u8]) -> Result<PathBuf, OutErr> {
    if !valid_name(date) || !valid_name(leaf) || !plain_dir_not_reparse(runs_root) {
        return Err(OutErr::BadName);
    }
    let mut dir = runs_root.to_path_buf();
    for part in [date, "refusals", leaf] {
        dir.push(part);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(_) if part != leaf && plain_dir_not_reparse(&dir) => {}
            Err(_) => return Err(OutErr::Io),
        }
        if !plain_dir_not_reparse(&dir) {
            return Err(OutErr::BadName);
        }
    }
    write_new_file_in(&dir, file, bytes)?;
    Ok(dir)
}

/// `name` with anything but printable ASCII replaced by `?`, at most 64 chars.
fn printable(name: &str) -> String {
    name.chars().take(64).map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect()
}

fn make_staging(out_dir: &Path, roots: &[PathBuf], protected: bool) -> Result<Staging, OutErr> {
    let resolved = check_target(out_dir, roots)?;
    let out = resolved.as_path().to_path_buf();
    if !is_plain_dir(&out) {
        return Err(OutErr::OutDirMissing);
    }
    let rd = fs::read_dir(&out).map_err(|_| OutErr::Io)?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.to_lowercase().starts_with(".staging-") {
            return Err(if protected { OutErr::StagingLeftover(printable(&name)) } else { OutErr::StagingExists });
        }
    }
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = out.join(format!(".staging-{}-{n}", std::process::id()));
    if protected {
        let user = current_user_sid().ok_or(OutErr::Io)?;
        create_protected_dir(&dir, &user)?;
    } else {
        fs::create_dir(&dir).map_err(|_| OutErr::StagingExists)?;
    }
    if !plain_dir_not_reparse(&dir) {
        return Err(OutErr::StagingTampered);
    }
    let final_dir = fs::canonicalize(&dir).map_err(|_| OutErr::StagingTampered)?;
    Ok(Staging { out_dir: out, dir, final_dir, scenes_made: false, files: Vec::new(), externals: Vec::new() })
}

/// R4-1: make sure the default pm out dir `%LOCALAPPDATA%\mbench\pm` exists.
///
/// `dir` must be exactly `env.local_appdata` + `mbench` + `pm`
/// ([`OutErr::NotDefaultOutDir`] otherwise), `%LOCALAPPDATA%` must already be a
/// plain folder ([`OutErr::OutDirMissing`] otherwise; it is never created) and
/// `dir` must pass [`check_target`]. Then each of the two components:
/// - absent: created with `CreateDirectoryW` and the protected DACL
///   ([`protected_sddl`]), then re-checked as below;
/// - present: never re-permissioned; it must be a plain folder (no reparse
///   point) owned by the current user's SID, else [`OutErr::OutDirNotOwned`].
///
/// Nothing else is created. The ACL rule on the result and its ancestors
/// (`acl::check_pm_out_dir`) is the caller's next step. Returns the resolved dir.
pub fn ensure_out_dir(dir: &Path, roots: &[PathBuf], env: &HostEnv) -> Result<PathBuf, OutErr> {
    let la = env.local_appdata.as_deref().ok_or(OutErr::OutDirMissing)?;
    let store = crate::config::store_dir_name(la);
    if dir != la.join(&store).join("pm") {
        return Err(OutErr::NotDefaultOutDir);
    }
    check_target(dir, roots)?;
    if !is_plain_dir(la) {
        return Err(OutErr::OutDirMissing);
    }
    let user = current_user_sid().ok_or(OutErr::Io)?;
    let mut cur = la.to_path_buf();
    for c in [store.as_str(), "pm"] {
        cur.push(c);
        if meta(&cur).is_none() {
            create_protected_dir(&cur, &user)?;
        }
        check_owned_plain(&cur, &user)?;
    }
    Ok(check_target(dir, roots)?.as_path().to_path_buf())
}

/// V1-4 (PV14-1): make sure the Director temp-plan folder
/// `%LOCALAPPDATA%\mbench\director\plan` exists, with the same rules as
/// [`ensure_out_dir`]: `dir` must be exactly that path
/// ([`OutErr::NotDefaultOutDir`] otherwise), `%LOCALAPPDATA%` must already be a
/// plain folder ([`OutErr::OutDirMissing`]; never created), `dir` must pass
/// [`check_target`] (so it is never under a package root); each absent
/// component is created with the protected DACL, each existing one must be
/// a plain folder owned by the current user ([`OutErr::OutDirNotOwned`]) and
/// is never re-permissioned. Returns the resolved dir.
pub fn ensure_director_plan_dir(dir: &Path, roots: &[PathBuf], env: &HostEnv) -> Result<PathBuf, OutErr> {
    let la = env.local_appdata.as_deref().ok_or(OutErr::OutDirMissing)?;
    let store = crate::config::store_dir_name(la);
    if dir != la.join(&store).join("director").join("plan") {
        return Err(OutErr::NotDefaultOutDir);
    }
    check_target(dir, roots)?;
    if !is_plain_dir(la) {
        return Err(OutErr::OutDirMissing);
    }
    let user = current_user_sid().ok_or(OutErr::Io)?;
    let mut cur = la.to_path_buf();
    for c in [store.as_str(), "director", "plan"] {
        cur.push(c);
        if meta(&cur).is_none() {
            create_protected_dir(&cur, &user)?;
        }
        check_owned_plain(&cur, &user)?;
    }
    Ok(check_target(dir, roots)?.as_path().to_path_buf())
}

/// Outcome of [`migrate_legacy_store`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migrate {
    /// `mbench` exists already, or there is no old folder: nothing to do.
    NotNeeded,
    /// The old folder was copied; this many files.
    Copied { files: u64 },
    /// Not copied, the old folder stays in use: a code naming the pending state.
    Refused(&'static str),
    /// The copy failed; the half copy was removed, the old folder stays in use.
    Failed,
}

/// The file written into the new folder after a migration.
pub const MIGRATION_NOTE: &str = "migrated-from-lbench.txt";
const MIGRATE_MAX_FILES: u64 = 200_000;
const MIGRATE_MAX_DEPTH: usize = 24;

/// R3: the one-time COPY of `%LOCALAPPDATA%\lbench` to `%LOCALAPPDATA%\mbench`.
///
/// - Runs only when `mbench` is absent and `lbench` is a plain folder.
/// - Refuses (old folder stays in use) while a save backup (`saves-backup`
///   with an entry) or a sweep marker (`sweep-armed.json`) is pending in the
///   old runs folder or in any of `runs_dirs` (the configured runs folder):
///   run `mbench recover` first.
/// - Copies into `mbench.migrating-<pid>` and renames it to `mbench` as the
///   last step, so a half copy is never mistaken for the real folder.
/// - Never follows or copies a reparse point; skips `pm` and `director\plan`
///   (protected, transient: created again with their protected ACL on demand)
///   and every `.staging-*` / `*.setup-tmp` leftover.
/// - Never deletes, moves or edits anything in the old folder.
pub fn migrate_legacy_store(la: &Path, runs_dirs: &[PathBuf]) -> Migrate {
    let new = la.join(crate::config::STORE_DIR);
    let old = la.join(crate::config::LEGACY_STORE_DIR);
    if meta(&new).is_some() || !is_plain_dir(&old) || !is_plain_dir(la) {
        return Migrate::NotNeeded;
    }
    let mut runs: Vec<PathBuf> = vec![old.join("runs")];
    runs.extend(runs_dirs.iter().cloned());
    for r in &runs {
        let backup = r.join("saves-backup");
        // Finished restores (`restored-*`) and verified `stage-*` leftovers do not block;
        // any other entry (a `pending-*` snapshot or an unknown one) is pending.
        if backup_pending(&backup) {
            return Migrate::Refused("SAVES_BACKUP_PENDING");
        }
        if meta(&r.join("sweep-armed.json")).is_some() {
            return Migrate::Refused("SWEEP_MARKER_PENDING");
        }
    }
    let tmp = la.join(format!("{}.migrating-{}", crate::config::STORE_DIR, std::process::id()));
    if meta(&tmp).is_some() || fs::create_dir(&tmp).is_err() {
        return Migrate::Failed;
    }
    let mut files = 0u64;
    let user = current_user_sid();
    if !copy_store_tree(&old, &tmp, 0, "", &mut files, user.as_deref(), false) {
        let _ = fs::remove_dir_all(&tmp);
        return Migrate::Failed;
    }
    // f2: absolute paths under the old store folder follow the copy to the new store,
    // re-rendered and re-checked; a setup file that cannot be made valid keeps the old store.
    if !rewrite_migrated_config(&tmp, la, &old, &new) {
        let _ = fs::remove_dir_all(&tmp);
        return Migrate::Refused("CONFIG_NOT_MIGRATED");
    }
    let ok = fs::write(tmp.join(MIGRATION_NOTE), "copied from %LOCALAPPDATA%\\lbench by the rename to mbench; the old folder was left untouched and can be deleted by hand\n").is_ok()
        && fs::rename(&tmp, &new).is_ok();
    if !ok {
        let _ = fs::remove_dir_all(&tmp);
        return Migrate::Failed;
    }
    Migrate::Copied { files }
}

/// An entry in `saves-backup` other than a finished `restored-*` folder or a
/// verified `stage-<id>` snapshot leftover (an interrupted snapshot: never used
/// for a restore) is a pending backup, so migration waits for `mbench recover`.
fn backup_pending(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut d| {
        d.any(|e| {
            e.is_ok_and(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("restored-") {
                    return false;
                }
                !is_stage_snapshot_leftover(&e.path(), &name)
            })
        })
    })
}

/// A `stage-<32 lower hex>` plain folder (a snapshot that was interrupted
/// before it became `pending-<id>`). Never used or deleted by migration.
fn is_stage_snapshot_leftover(path: &Path, name: &str) -> bool {
    let Some(id) = name.strip_prefix("stage-") else { return false };
    let id_ok = id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    id_ok && meta(path).is_some_and(|m| m.is_dir() && m.file_attributes() & ATTR_REPARSE_POINT == 0)
}

/// `p` under `old_root` -> the same relative path under `new_root` (whole
/// components, case-insensitive). `None` when `p` is not under `old_root`.
fn map_under_old_store(p: &Path, old_root: &Path, new_root: &Path) -> Option<PathBuf> {
    let parts = |x: &Path| -> Vec<String> { x.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect() };
    let (pc, oc) = (parts(p), parts(old_root));
    if oc.is_empty() || pc.len() < oc.len() || !pc.iter().zip(&oc).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
        return None;
    }
    let mut out = new_root.to_path_buf();
    for c in &pc[oc.len()..] {
        out.push(c);
    }
    Some(out)
}

/// f2: rewrite `config.toml` in the copied store so `bench_root`, `runs_root`
/// and `presentmon` that pointed inside the old store point inside the new one.
/// Missing file: nothing to do. Unreadable, unparsable or non-round-tripping
/// config: `false` (the caller keeps the old store in use).
fn rewrite_migrated_config(dir: &Path, la: &Path, old_root: &Path, new_root: &Path) -> bool {
    let p = dir.join(crate::config::FILE_NAME);
    if meta(&p).is_none() {
        return true;
    }
    let Ok(bytes) = fs::read(&p) else { return false };
    let Some(text) = crate::fsread::decode_text(&bytes) else { return false };
    let Ok(cfg) = crate::config::parse(&text, Some(la), &mut |_| true) else { return false };
    let remap = |x: &Path| map_under_old_store(x, old_root, new_root).unwrap_or_else(|| x.to_path_buf());
    let new_cfg = crate::config::Config { play_install: cfg.play_install, bench_root: remap(&cfg.bench_root), runs_root: remap(&cfg.runs_root), presentmon: remap(&cfg.presentmon) };
    let rendered = crate::config::render(&new_cfg);
    match crate::config::parse(&rendered, Some(la), &mut |_| true) {
        Ok(round) if round == new_cfg => fs::write(&p, rendered.as_bytes()).is_ok(),
        _ => false,
    }
}

/// `prot`: `dst` is inside the tool folders (`vicehook`, `director`), whose
/// folders get the [`protected_sddl`] DACL the old store's had (the Director
/// install and `run-test.ps1` refuse an unprotected tool folder). A folder
/// that cannot be made protected fails the copy; the old folder stays in use.
fn copy_store_tree(src: &Path, dst: &Path, depth: usize, parent: &str, files: &mut u64, user: Option<&str>, prot: bool) -> bool {
    if depth > MIGRATE_MAX_DEPTH {
        return false;
    }
    let Ok(rd) = fs::read_dir(src) else { return false };
    for e in rd {
        let Ok(e) = e else { return false };
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(m) = e.metadata() else { return false };
        // A reparse point (junction, symlink), offline or recall entry is never followed or copied.
        if m.file_attributes() & ATTR_SKIP != 0 {
            continue;
        }
        let transient = (depth == 0 && name == "pm") || (depth == 1 && parent == "director" && name == "plan") || name.starts_with(".staging-") || name.ends_with(".setup-tmp");
        if transient {
            continue;
        }
        let to = dst.join(&name);
        if m.is_dir() {
            let child_prot = prot || (depth == 0 && (name == "vicehook" || name == "director"));
            let made = if child_prot { user.is_some_and(|u| create_protected_dir(&to, u).is_ok()) } else { fs::create_dir(&to).is_ok() };
            if !made || !copy_store_tree(&e.path(), &to, depth + 1, &name, files, user, child_prot) {
                return false;
            }
        } else if m.is_file() {
            *files += 1;
            if *files > MIGRATE_MAX_FILES || fs::copy(e.path(), &to).is_err() {
                return false;
            }
        }
    }
    true
}

/// An existing pm out dir component: a plain folder (no reparse / offline /
/// recall attribute) whose owner is `user`. Any failure to tell is a refusal.
fn check_owned_plain(p: &Path, user: &str) -> Result<(), OutErr> {
    match meta(p) {
        Some(m) if m.is_dir() && m.file_attributes() & ATTR_SKIP == 0 => {}
        _ => return Err(OutErr::OutDirNotOwned),
    }
    match read_dir_acl(p).and_then(|a| a.owner) {
        Some(o) if o.eq_ignore_ascii_case(user) => Ok(()),
        _ => Err(OutErr::OutDirNotOwned),
    }
}

/// The SDDL of every folder this module creates for child-written files
/// (SEC5-3, R4-1): owner = `user`, DACL protected (`P`), full control
/// `(OI)(CI)` for SYSTEM and `user` only. `None` unless `user` is a plain
/// `S-1-…` string SID (so nothing can be smuggled into the SDDL).
pub fn protected_sddl(user: &str) -> Option<String> {
    let ok = user.len() <= 184 && user.starts_with("S-1-") && user[4..].split('-').all(|p| !p.is_empty() && p.len() <= 10 && p.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| format!("O:{user}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{user})"))
}

/// `CreateDirectoryW` with the [`protected_sddl`] descriptor. Fails when the
/// folder exists (never reuses one). F7: also the tool folders a fresh
/// `mbench setup install` creates (`mbench-setup` `store::make_dir_protected`).
pub fn create_protected_dir(p: &Path, user: &str) -> Result<(), OutErr> {
    let sddl = protected_sddl(user).ok_or(OutErr::Io)?;
    let w: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: NUL-terminated SDDL, revision 1 (SDDL_REVISION_1); the
    // descriptor is freed below.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), 1, &mut sd, None) }.map_err(|_| OutErr::Io)?;
    let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: windows::core::BOOL(0) };
    let pw: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated path; `sa` and the descriptor it points to are
    // alive for the call.
    let r = unsafe { CreateDirectoryW(PCWSTR(pw.as_ptr()), Some(&sa)) };
    // SAFETY: allocated by the converter above.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    r.map_err(|_| OutErr::Io)
}

/// The current user's string SID, from this process's token.
pub fn current_user_sid() -> Option<String> {
    let mut tok = HANDLE::default();
    // SAFETY: pseudo-handle of this process; out-pointer valid.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.ok()?;
    let mut buf = vec![0u8; 256];
    let mut len = 0u32;
    // SAFETY: buffer and length are consistent; token is valid.
    let r = unsafe { GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, &mut len) };
    let out = r.ok().and_then(|_| {
        // SAFETY: GetTokenInformation(TokenUser) filled a TOKEN_USER at the start of buf.
        let tu = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        sid_string(tu.User.Sid)
    });
    // SAFETY: token handle opened above.
    unsafe {
        let _ = CloseHandle(tok);
    }
    out
}

fn sid_string(sid: PSID) -> Option<String> {
    if sid.0.is_null() {
        return None;
    }
    let mut s = PWSTR::null();
    // SAFETY: `sid` points into a live descriptor / token buffer.
    unsafe { ConvertSidToStringSidW(sid, &mut s) }.ok()?;
    // SAFETY: NUL-terminated string from the call above.
    let v = unsafe { s.to_string() }.ok();
    // SAFETY: allocated by ConvertSidToStringSidW.
    unsafe { LocalFree(Some(HLOCAL(s.0 as *mut c_void))) };
    v
}

/// A folder's owner and DACL shape, read back (SEC5-3b, R4-A1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirAcl {
    pub owner: Option<String>,
    /// `SE_DACL_PROTECTED` is set in the descriptor control.
    pub dacl_protected: bool,
    pub null_dacl: bool,
    /// SIDs of ACCESS_ALLOWED ACEs, in order.
    pub allow_sids: Vec<String>,
    /// ACEs carrying `INHERITED_ACE`.
    pub inherited_aces: usize,
    /// ACEs other than ACCESS_ALLOWED / ACCESS_DENIED.
    pub other_aces: usize,
}

/// Read a folder's owner and DACL through a query-only handle
/// (`fsread::open_dir_query`; reparse points are opened, not followed).
/// Read-only. `None` when anything cannot be read.
pub fn read_dir_acl(p: &Path) -> Option<DirAcl> {
    read_handle_acl(&open_dir_query(p).ok()?)
}

/// The owner and DACL shape of an open file or folder handle (opened with
/// `READ_CONTROL`, e.g. a read handle). Read-only; reading the ACL through
/// the same handle that is then read leaves no gap between check and use.
/// `None` when anything cannot be read.
pub fn read_handle_acl(h: &File) -> Option<DirAcl> {
    const SE_DACL_PROTECTED: u16 = 0x1000;
    const INHERITED_ACE: u8 = 0x10;
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid handle opened with READ_CONTROL; the descriptor is freed below.
    let r = unsafe { GetSecurityInfo(HANDLE(h.as_raw_handle()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, None, None, None, None, Some(&mut sd)) };
    if r.0 != 0 || sd.0.is_null() {
        return None;
    }
    let read = || -> Option<DirAcl> {
        let mut out = DirAcl::default();
        let mut control = 0u16;
        let mut rev = 0u32;
        // SAFETY: descriptor from GetSecurityInfo; out-pointers valid.
        unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut rev) }.ok()?;
        out.dacl_protected = control & SE_DACL_PROTECTED != 0;
        let mut owner = PSID::default();
        let mut defaulted = windows::core::BOOL(0);
        // SAFETY: as above.
        unsafe { GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) }.ok()?;
        out.owner = sid_string(owner);
        let mut present = windows::core::BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: as above.
        unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) }.ok()?;
        if !present.as_bool() || dacl.is_null() {
            out.null_dacl = true;
            return Some(out);
        }
        let mut info = ACL_SIZE_INFORMATION::default();
        // SAFETY: valid ACL pointer; buffer is an ACL_SIZE_INFORMATION.
        unsafe { GetAclInformation(dacl, &mut info as *mut _ as *mut c_void, std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) }.ok()?;
        for i in 0..info.AceCount {
            let mut a: *mut c_void = std::ptr::null_mut();
            // SAFETY: index < AceCount.
            unsafe { GetAce(dacl, i, &mut a) }.ok()?;
            // SAFETY: every ACE starts with an ACE_HEADER.
            let hd = unsafe { *(a as *const ACE_HEADER) };
            if hd.AceFlags & INHERITED_ACE != 0 {
                out.inherited_aces += 1;
            }
            match hd.AceType {
                0 => {
                    // SAFETY: an ACCESS_ALLOWED ACE; the SID starts at SidStart.
                    let sid = unsafe { std::ptr::addr_of!((*(a as *const ACCESS_ALLOWED_ACE)).SidStart) } as *mut c_void;
                    out.allow_sids.push(sid_string(PSID(sid))?);
                }
                1 => {}
                _ => out.other_aces += 1,
            }
        }
        Some(out)
    };
    let out = read();
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    out
}

impl Staging {
    pub fn out_dir(&self) -> &Path {
        &self.out_dir
    }

    pub fn staging_dir(&self) -> &Path {
        &self.dir
    }

    /// Stage one file. `rel` is `name` or `scenes/name`. Never overwrites.
    pub fn write(&mut self, rel: &str, bytes: &[u8]) -> Result<(), OutErr> {
        let (sub, name) = split_rel(rel).ok_or(OutErr::BadName)?;
        if !sub && self.externals.iter().any(|e| e.eq_ignore_ascii_case(name)) {
            return Err(OutErr::BadName);
        }
        if !plain_dir_not_reparse(&self.dir) {
            return Err(OutErr::StagingTampered);
        }
        let parent = if sub {
            let d = self.dir.join(SUB);
            if !self.scenes_made {
                fs::create_dir(&d).map_err(|_| OutErr::Io)?;
                self.scenes_made = true;
            }
            if !plain_dir_not_reparse(&d) {
                return Err(OutErr::StagingTampered);
            }
            d
        } else {
            self.dir.clone()
        };
        let path = parent.join(name);
        let mut f = OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_| OutErr::Io)?;
        self.files.push((rel.to_string(), path));
        f.write_all(bytes).map_err(|_| OutErr::Io)?;
        f.flush().map_err(|_| OutErr::Io)?;
        Ok(())
    }

    /// SEC5-1: record a fixed-name file a child process will create at the
    /// top of the staging folder. Only [`EXTERNAL_NAMES`] are accepted (and
    /// `valid_name` applies); a name already recorded or written, or one that
    /// is already present in the staging folder, is refused. [`Staging::discard`]
    /// deletes it if present; it reaches `--out` only through
    /// [`Staging::promote_with`].
    pub fn expect_external(&mut self, name: &str) -> Result<(), OutErr> {
        if !EXTERNAL_NAMES.contains(&name) || !valid_name(name) {
            return Err(OutErr::BadName);
        }
        let taken = |n: &str| n.eq_ignore_ascii_case(name);
        if self.externals.iter().any(|e| taken(e)) || self.files.iter().any(|(r, _)| taken(r)) {
            return Err(OutErr::BadName);
        }
        if !self.intact() {
            return Err(OutErr::StagingTampered);
        }
        if exists_nofollow(&self.dir.join(name)) {
            return Err(OutErr::StagingTampered);
        }
        self.externals.push(name.to_string());
        Ok(())
    }

    /// SEC5-1, after the child exited: the staging folder must hold exactly
    /// the recorded files (written ones, plus expected-external ones that
    /// exist as plain files) and nothing else. Otherwise
    /// [`OutErr::StagingUnexpected`] with the number of other entries (a
    /// recorded name that is not a plain file counts too). Nothing is deleted
    /// here; the caller still runs [`Staging::discard`], which spares them.
    pub fn seal_check(&self) -> Result<(), OutErr> {
        if !self.intact() {
            return Err(OutErr::StagingTampered);
        }
        let lower = |s: &str| s.to_lowercase();
        let top: Vec<String> = self.files.iter().filter(|(r, _)| !r.contains('/')).map(|(r, _)| lower(r)).chain(self.externals.iter().map(|e| lower(e))).collect();
        let scenes: Vec<String> = self.files.iter().filter_map(|(r, _)| r.split_once('/').map(|(_, n)| lower(n))).collect();
        let count = |dir: &Path, allowed: &[String], allow_sub: bool| -> Result<usize, OutErr> {
            let mut bad = 0;
            for e in fs::read_dir(dir).map_err(|_| OutErr::Io)? {
                let e = e.map_err(|_| OutErr::Io)?;
                let n = lower(&e.file_name().to_string_lossy());
                let p = e.path();
                let ok = if allow_sub && n == SUB { true } else { allowed.contains(&n) && is_plain_file(&p) };
                if !ok {
                    bad += 1;
                }
            }
            Ok(bad)
        };
        let mut bad = count(&self.dir, &top, self.scenes_made)?;
        if self.scenes_made {
            bad += count(&self.dir.join(SUB), &scenes, false)?;
        }
        if bad > 0 {
            return Err(OutErr::StagingUnexpected { count: bad });
        }
        Ok(())
    }

    /// SEC5-1: promote, moving the recorded external files named in `keep`
    /// like written files; every other recorded external file is deleted
    /// first. On any failure before the first move (a `keep` name that was not
    /// recorded, a kept file that is absent or not a plain file, an existing
    /// destination, a tampered staging folder) the staging is discarded and
    /// nothing reaches `--out`.
    pub fn promote_with(mut self, keep: &[&str]) -> Result<Promoted, OutErr> {
        let mut err = None;
        for k in keep {
            if !self.externals.iter().any(|e| e == k) {
                err = Some(OutErr::BadName);
            } else if !is_plain_file(&self.dir.join(k)) {
                err = Some(OutErr::ExternalMissing(k.to_string()));
            }
        }
        if err.is_none() && !self.intact() {
            err = Some(OutErr::StagingTampered);
        }
        if err.is_none() {
            let names = self.files.iter().map(|(r, _)| r.as_str()).chain(keep.iter().copied());
            for rel in names {
                if exists_nofollow(&self.out_dir.join(rel.replace('/', "\\"))) {
                    err = Some(OutErr::DestinationExists(rel.to_string()));
                    break;
                }
            }
        }
        if let Some(e) = err {
            self.discard();
            return Err(e);
        }
        let ext = std::mem::take(&mut self.externals);
        for e in ext {
            let p = self.dir.join(&e);
            if keep.contains(&e.as_str()) {
                self.files.push((e, p));
            } else {
                let _ = fs::remove_file(&p);
            }
        }
        self.promote()
    }

    /// Move every staged file into `--out`, replacing nothing. Recorded
    /// external files are deleted first, never promoted (use
    /// [`Staging::promote_with`]).
    pub fn promote(mut self) -> Result<Promoted, OutErr> {
        for e in std::mem::take(&mut self.externals) {
            let _ = fs::remove_file(self.dir.join(e));
        }
        if !plain_dir_not_reparse(&self.dir) {
            return Err(OutErr::StagingTampered);
        }
        let dest = |rel: &str| self.out_dir.join(rel.replace('/', "\\"));
        for (rel, _) in &self.files {
            if exists_nofollow(&dest(rel)) {
                return Err(OutErr::DestinationExists(rel.clone()));
            }
        }
        let sub_dest = self.out_dir.join(SUB);
        if self.scenes_made {
            if exists_nofollow(&sub_dest) {
                if !plain_dir_not_reparse(&sub_dest) {
                    return Err(OutErr::DestinationExists(SUB.to_string()));
                }
            } else {
                fs::create_dir(&sub_dest).map_err(|_| OutErr::Io)?;
            }
        }
        let mut moved: Vec<PathBuf> = Vec::new();
        for (rel, src) in &self.files {
            let d = dest(rel);
            let s: Vec<u16> = src.as_os_str().encode_wide().chain([0]).collect();
            let t: Vec<u16> = d.as_os_str().encode_wide().chain([0]).collect();
            // Flags 0: no MOVEFILE_REPLACE_EXISTING, so an existing file is an error.
            // SAFETY: both buffers are NUL-terminated and outlive the call.
            if unsafe { MoveFileExW(PCWSTR(s.as_ptr()), PCWSTR(t.as_ptr()), MOVE_FILE_FLAGS(0)) }.is_err() {
                return Err(OutErr::PartialPromote { moved: moved.len() });
            }
            moved.push(d.clone());
            if !under(&final_path(&d), &self.out_dir) {
                return Err(OutErr::EscapedOutDir(rel.clone()));
            }
        }
        let mut removed = true;
        if self.scenes_made {
            removed &= fs::remove_dir(self.dir.join(SUB)).is_ok();
        }
        removed &= fs::remove_dir(&self.dir).is_ok();
        Ok(Promoted { files: moved, staging_removed: removed })
    }

    /// True when the staging folder (and `scenes\`, once made) is still a plain
    /// folder, not a reparse point, and still resolves to the final path it had
    /// at creation. A swapped ancestor (say `--out` replaced by a junction)
    /// changes the final path even when the last component looks plain.
    fn intact(&self) -> bool {
        if !plain_dir_not_reparse(&self.dir) || fs::canonicalize(&self.dir).ok().as_deref() != Some(self.final_dir.as_path()) {
            return false;
        }
        if self.scenes_made {
            let d = self.dir.join(SUB);
            if !plain_dir_not_reparse(&d) || fs::canonicalize(&d).ok() != Some(self.final_dir.join(SUB)) {
                return false;
            }
        }
        true
    }

    /// Delete only the files this staging recorded, then the (non-recursive)
    /// empty folders. A file planted by someone else survives. Returns whether
    /// the staging folder is gone.
    ///
    /// S3 carry-over 2: before any delete the staging folder is re-verified
    /// ([`Staging::intact`]). If it was swapped for a junction, or now resolves
    /// anywhere else, nothing is deleted and `false` is returned.
    pub fn discard(self) -> bool {
        if !self.intact() {
            return false;
        }
        for (_, p) in &self.files {
            let _ = fs::remove_file(p);
        }
        for e in &self.externals {
            let _ = fs::remove_file(self.dir.join(e));
        }
        if self.scenes_made {
            let _ = fs::remove_dir(self.dir.join(SUB));
        }
        fs::remove_dir(&self.dir).is_ok()
    }
}

/// G4 (`mbench recover`): move one plain folder (not a reparse point) to
/// `<dest_dir>\<new_name>`, creating `dest_dir`. Never overwrites, never
/// deletes; `false` on any refusal or failure.
pub fn move_plain_dir(from: &Path, dest_dir: &Path, new_name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    let plain = fs::symlink_metadata(from).map(|m| m.is_dir() && m.file_attributes() & 0x400 == 0).unwrap_or(false);
    let target = dest_dir.join(new_name);
    plain && !target.exists() && fs::create_dir_all(dest_dir).is_ok() && fs::rename(from, &target).is_ok()
}

/// The final path of `p` as the OS resolves it (`GetFinalPathNameByHandleW`
/// on a read handle), without the `\\?\` prefix. Empty on failure.
fn final_path(p: &Path) -> PathBuf {
    let Ok(f) = File::open(p) else { return PathBuf::new() };
    let h = HANDLE(f.as_raw_handle());
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid handle owned by `f`; the buffer length is passed.
    let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return PathBuf::new();
    }
    let s = String::from_utf16_lossy(&buf[..n]);
    PathBuf::from(s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string())
}

fn under(p: &Path, dir: &Path) -> bool {
    let lower = |x: &Path| x.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    let (pc, dc) = (lower(p), lower(dir));
    !pc.is_empty() && pc.len() > dc.len() && pc[..dc.len()] == dc[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["run.json", "a1", "x-y_z.txt", "scenes-a.json"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["nul", "con.json", "report.", ".x", "A.json", "a", "a/b", "a\\b", "..", "aux.txt", "com1", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert_eq!(split_rel("scenes/a1.json"), Some((true, "a1.json")));
        assert_eq!(split_rel("other/a1.json"), None);
        assert_eq!(split_rel("scenes/sub/a1.json"), None);
    }

    #[test]
    fn protected_sddl_only_takes_plain_sids() {
        let u = "S-1-5-21-1-2-3-1001";
        assert_eq!(protected_sddl(u).unwrap(), format!("O:{u}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{u})"));
        for bad in ["", "S-1-", "S-1-5-)(A;;FA;;;WD", "S-1-5--1", "WD", "S-1-5-21-x", "s-1-5-18"] {
            assert!(protected_sddl(bad).is_none(), "{bad}");
        }
    }

    /// R4-1: an existing component owned by someone else is refused. Read-only:
    /// `%SystemRoot%` is owned by TrustedInstaller, never by the test user.
    #[test]
    fn foreign_owner_is_not_owned() {
        let user = current_user_sid().unwrap();
        let win = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let a = read_dir_acl(&win).unwrap();
        assert!(!a.owner.as_deref().unwrap().eq_ignore_ascii_case(&user));
        assert_eq!(check_owned_plain(&win, &user), Err(OutErr::OutDirNotOwned));
        assert_eq!(check_owned_plain(&win.join("lbench-no-such-dir"), &user), Err(OutErr::OutDirNotOwned));
    }

    /// V1-4 (PV14-1 (v)): `ensure_director_plan_dir`.
    mod director_plan_dir {
        use super::super::*;
        use mbench_testkit as tk;

        fn standin() -> (tk::TempDir, HostEnv, PathBuf, Vec<PathBuf>) {
            let t = tk::protected_local_temp();
            let env = HostEnv { local_appdata: Some(t.path().to_path_buf()), ..HostEnv::default() };
            let dir = t.path().join("mbench").join("director").join("plan");
            let roots = crate::guard::protected_roots(&env, None);
            (t, env, dir, roots)
        }

        fn rels(root: &Path) -> Vec<String> {
            tk::walk(root).iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned()).collect()
        }

        #[test]
        fn creates_exactly_the_three_components_protected() {
            let (t, env, dir, roots) = standin();
            let user = current_user_sid().unwrap();
            let got = ensure_director_plan_dir(&dir, &roots, &env).unwrap();
            assert_eq!(got.file_name().unwrap(), "plan");
            assert_eq!(rels(t.path()), ["mbench", "mbench\\director", "mbench\\director\\plan"]);
            for p in [t.path().join("mbench"), t.path().join("mbench").join("director"), dir.clone()] {
                let a = read_dir_acl(&p).unwrap();
                assert!(a.dacl_protected && a.inherited_aces == 0 && a.other_aces == 0 && !a.null_dacl, "{}", p.display());
                let mut sids = a.allow_sids.clone();
                sids.sort();
                let mut want = vec![user.clone(), "S-1-5-18".to_string()];
                want.sort();
                assert_eq!(sids, want);
                assert_eq!(a.owner.as_deref(), Some(user.as_str()));
                assert_eq!(protected_sddl(&user).unwrap(), format!("O:{user}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{user})"));
            }
            let before = read_dir_acl(&dir);
            ensure_director_plan_dir(&dir, &roots, &env).unwrap();
            assert_eq!(read_dir_acl(&dir), before, "never re-permissioned");
            assert_eq!(rels(t.path()).len(), 3);
        }

        #[test]
        fn wrong_path_and_missing_localappdata() {
            let (t, env, _dir, roots) = standin();
            for other in [t.path().join("mbench").join("pm"), t.path().join("mbench").join("director"), t.path().join("mbench").join("director").join("plan").join("x"), t.path().join("x").join("director").join("plan")] {
                assert_eq!(ensure_director_plan_dir(&other, &roots, &env), Err(OutErr::NotDefaultOutDir), "{}", other.display());
            }
            let gone = HostEnv { local_appdata: Some(t.path().join("nope")), ..HostEnv::default() };
            assert_eq!(ensure_director_plan_dir(&t.path().join("nope").join("mbench").join("director").join("plan"), &roots, &gone), Err(OutErr::OutDirMissing));
            assert_eq!(ensure_director_plan_dir(&t.path().join("plan"), &roots, &HostEnv::default()), Err(OutErr::OutDirMissing));
            assert!(rels(t.path()).is_empty());
        }

        #[test]
        fn reparse_point_or_file_component_is_not_owned() {
            // `director` is a junction: refused, nothing made behind it.
            let (t, env, dir, roots) = standin();
            let elsewhere = tk::mkdir(t.path(), "elsewhere");
            tk::mkdir(t.path(), "mbench");
            tk::junction(&t.path().join("mbench").join("director"), &elsewhere);
            // check_target runs first (the ensure_out_dir order), so the
            // junction is refused by the guard before the owner check.
            assert_eq!(ensure_director_plan_dir(&dir, &roots, &env), Err(OutErr::Guard(crate::guard::GuardErr::Reparse)));
            assert!(rels(&elsewhere).is_empty());
            // `mbench` is a file.
            let (t, env, dir, roots) = standin();
            tk::put(t.path(), "mbench", b"x");
            assert_eq!(ensure_director_plan_dir(&dir, &roots, &env), Err(OutErr::OutDirNotOwned));
            // A component owned by another SID (TrustedInstaller owns
            // %SystemRoot%; read-only check through the same function).
            let user = current_user_sid().unwrap();
            let win = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            assert_eq!(check_owned_plain(&win, &user), Err(OutErr::OutDirNotOwned));
        }

        #[test]
        fn never_under_a_package_root() {
            let (t, _env, _dir, _roots) = standin();
            // A %LOCALAPPDATA% stand-in inside a fake package tree.
            let pkg = tk::mkdir(t.path(), "pkg");
            tk::put(&pkg, "bin/larp.exe", b"MZ");
            let la = tk::mkdir(&pkg, "la");
            let env = HostEnv { local_appdata: Some(la.clone()), ..HostEnv::default() };
            let roots = crate::guard::protected_roots(&env, None);
            assert!(ensure_director_plan_dir(&la.join("mbench").join("director").join("plan"), &roots, &env).is_err());
            assert!(rels(&la).is_empty());
        }
    }

    /// R3 (b): the one-time COPY of the old data folder.
    mod migrate {
        use super::super::*;
        use crate::config::store_dir;
        use mbench_testkit as tk;

        fn fake_lbench(t: &Path) -> PathBuf {
            tk::put(t, r"lbench\config.toml", "bench_root = 'D:\\Bench'\n");
            tk::put(t, r"lbench\runs\2026-12-01\run-1\pack-run.json", b"{}");
            tk::put(t, r"lbench\vicehook\out\ViceHook.dll", b"vh");
            tk::put(t, r"lbench\director\out\lbench-director.asi", b"dir");
            tk::put(t, r"lbench\director\plan\.staging-a\plan.lbplan", b"transient");
            tk::put(t, r"lbench\pm\.staging-b\f.csv", b"transient");
            t.join("lbench")
        }

        #[test]
        fn copies_once_keeps_the_old_folder_and_skips_the_protected_transient_folders() {
            let t = tk::temp();
            let old = fake_lbench(t.path());
            assert_eq!(store_dir(t.path()), old, "until the copy, the old folder is the store");
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::Copied { files: 4 });
            let new = t.path().join("mbench");
            assert_eq!(store_dir(t.path()), new);
            assert_eq!(std::fs::read(new.join(r"runs\2026-12-01\run-1\pack-run.json")).unwrap(), b"{}");
            assert_eq!(std::fs::read(new.join(r"vicehook\out\ViceHook.dll")).unwrap(), b"vh");
            assert!(new.join("config.toml").is_file() && new.join(MIGRATION_NOTE).is_file());
            assert!(!new.join("pm").exists() && !new.join("director").join("plan").exists(), "protected transient folders are made again on demand");
            // The tool folders get the protected DACL again (the Director install and run-test.ps1 refuse otherwise).
            let user = current_user_sid().unwrap();
            for d in ["vicehook", r"vicehook\out", "director", r"director\out"] {
                let a = read_dir_acl(&new.join(d)).unwrap();
                assert!(a.dacl_protected && a.inherited_aces == 0 && a.other_aces == 0 && !a.null_dacl, "{d}");
                assert!(a.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&user)), "{d}");
            }
            // The old folder is untouched.
            assert!(old.join("pm").join(".staging-b").join("f.csv").is_file() && old.join("config.toml").is_file());
            // Idempotent; no temp folder left behind.
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::NotNeeded);
            assert!(std::fs::read_dir(t.path()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("migrating")));
        }

        #[test]
        fn nothing_to_do_without_an_old_folder_or_when_the_new_one_exists() {
            let t = tk::temp();
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::NotNeeded);
            fake_lbench(t.path());
            tk::mkdir(t.path(), "mbench");
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::NotNeeded);
            assert!(!t.path().join("mbench").join("config.toml").exists(), "an existing mbench is never merged into");
        }

        #[test]
        fn refuses_while_a_save_backup_or_a_sweep_marker_is_pending() {
            let t = tk::temp();
            fake_lbench(t.path());
            tk::put(t.path(), r"lbench\runs\saves-backup\manifest.json", b"{}");
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::Refused("SAVES_BACKUP_PENDING"));
            assert!(!t.path().join("mbench").exists());
            assert_eq!(store_dir(t.path()), t.path().join("lbench"), "the old folder stays in use, so recover finds the backup");
            // A configured runs folder elsewhere counts too.
            let t2 = tk::temp();
            fake_lbench(t2.path());
            let elsewhere = tk::put(t2.path(), r"runs2\sweep-armed.json", b"{}").parent().unwrap().to_path_buf();
            assert_eq!(migrate_legacy_store(t2.path(), &[elsewhere]), Migrate::Refused("SWEEP_MARKER_PENDING"));
            // An empty saves-backup folder (nothing pending) does not block.
            let t3 = tk::temp();
            fake_lbench(t3.path());
            tk::mkdir(t3.path(), r"lbench\runs\saves-backup");
            assert!(matches!(migrate_legacy_store(t3.path(), &[]), Migrate::Copied { .. }));
            // Only finished `restored-*` entries: nothing pending, so it copies.
            let t4 = tk::temp();
            fake_lbench(t4.path());
            tk::put(t4.path(), r"lbench\runs\saves-backup\restored-abc\x.bin", b"x");
            assert!(matches!(migrate_legacy_store(t4.path(), &[]), Migrate::Copied { .. }));
        }

        /// f2: paths under the old store follow the copy; paths elsewhere stay; the
        /// new config round-trips; the old config is untouched.
        #[test]
        fn rewrites_paths_under_the_old_store_when_writing_the_new_config() {
            let t = tk::temp();
            let old = t.path().join(crate::config::LEGACY_STORE_DIR);
            let new = t.path().join(crate::config::STORE_DIR);
            let cfg_text = format!(
                "bench_root = '{}'\nruns_root = '{}'\npresentmon = '{}'\n",
                old.join("bench-copy").display(),
                old.join("runs").display(),
                old.join("presentmon").join("PresentMon-2.6.1-x64.exe").display()
            );
            tk::put(t.path(), r"lbench\config.toml", cfg_text.clone());
            tk::put(t.path(), r"lbench\runs\2026-12-01\run-1\pack-run.json", b"{}");
            assert!(matches!(migrate_legacy_store(t.path(), &[]), Migrate::Copied { files: 2 }));
            let cfg = crate::config::load_from(Some(t.path()), &mut |_| true).unwrap();
            assert_eq!(cfg.bench_root, new.join("bench-copy"));
            assert_eq!(cfg.runs_root, new.join("runs"));
            assert_eq!(cfg.presentmon, new.join("presentmon").join("PresentMon-2.6.1-x64.exe"));
            // The old folder and its setup file were not edited.
            assert_eq!(std::fs::read_to_string(old.join("config.toml")).unwrap(), cfg_text);
            // Paths outside the old store are kept verbatim.
            let t2 = tk::temp();
            tk::put(t2.path(), r"lbench\config.toml", "bench_root = 'D:\\Bench'\nruns_root = 'E:\\Runs'\npresentmon = 'D:\\pm\\PresentMon-2.6.1-x64.exe'\n");
            assert!(matches!(migrate_legacy_store(t2.path(), &[]), Migrate::Copied { .. }));
            let cfg2 = crate::config::load_from(Some(t2.path()), &mut |_| true).unwrap();
            assert_eq!(cfg2.bench_root, PathBuf::from(r"D:\Bench"));
            assert_eq!(cfg2.runs_root, PathBuf::from(r"E:\Runs"));
            assert_eq!(cfg2.presentmon, PathBuf::from(r"D:\pm\PresentMon-2.6.1-x64.exe"));
        }

        /// f2: a setup file that cannot be parsed and re-rendered keeps the old store in use.
        #[test]
        fn a_damaged_config_keeps_the_old_store() {
            let t = tk::temp();
            fake_lbench(t.path());
            tk::put(t.path(), r"lbench\config.toml", "bench_root = 'not a path'\n");
            assert_eq!(migrate_legacy_store(t.path(), &[]), Migrate::Refused("CONFIG_NOT_MIGRATED"));
            assert_eq!(store_dir(t.path()), t.path().join("lbench"), "the old store stays the store");
            assert!(!t.path().join("mbench").exists());
            assert!(std::fs::read_dir(t.path()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("migrating")));
        }

        /// f3: verified `stage-<id>` snapshot leftovers do not block migration;
        /// `pending-*` and unknown non-restored entries still do.
        #[test]
        fn stage_leftovers_do_not_block_migration_but_pending_or_unknown_entries_do() {
            let id = "0123456789abcdef0123456789abcdef";
            let t = tk::temp();
            fake_lbench(t.path());
            tk::put(t.path(), &format!(r"lbench\runs\saves-backup\stage-{id}\saves\f"), b"x");
            assert!(matches!(migrate_legacy_store(t.path(), &[]), Migrate::Copied { .. }), "a verified stage leftover is ignored");
            assert!(t.path().join("mbench").join(r"runs\saves-backup").join(format!("stage-{id}")).is_dir(), "the leftover is copied, never deleted");
            for rel in [
                format!(r"lbench\runs\saves-backup\pending-{id}\manifest.json"),
                r"lbench\runs\saves-backup\unknown.txt".to_string(),
                r"lbench\runs\saves-backup\stage-short\f".to_string(),
                format!(r"lbench\runs\saves-backup\stage-{}", "A".repeat(32)),
            ] {
                let t2 = tk::temp();
                fake_lbench(t2.path());
                tk::put(t2.path(), &rel, b"x");
                assert_eq!(migrate_legacy_store(t2.path(), &[]), Migrate::Refused("SAVES_BACKUP_PENDING"), "{rel}");
            }
            // A plain file named like a stage folder is not a verified leftover.
            let t3 = tk::temp();
            fake_lbench(t3.path());
            tk::put(t3.path(), &format!(r"lbench\runs\saves-backup\stage-{id}"), b"not a folder");
            assert_eq!(migrate_legacy_store(t3.path(), &[]), Migrate::Refused("SAVES_BACKUP_PENDING"));
        }
    }

    #[test]
    fn printable_names() {
        assert_eq!(printable(".staging-1-2"), ".staging-1-2");
        assert_eq!(printable(".staging-\u{e9}\u{ff02}\n"), ".staging-???");
        assert_eq!(printable(&".".repeat(100)).len(), 64);
    }

    #[test]
    fn pm_codes() {
        assert_eq!(OutErr::StagingLeftover(".staging-x".into()).pm_code(), Some("PM_STAGING_LEFTOVER"));
        assert_eq!(OutErr::StagingUnexpected { count: 1 }.pm_code(), Some("PM_STAGING_UNEXPECTED"));
        assert_eq!(OutErr::OutDirNotOwned.pm_code(), Some("PM_OUT_DIR_NOT_OWNED"));
        assert_eq!(OutErr::StagingExists.pm_code(), None);
        let s = OutErr::StagingLeftover(".staging-x".into()).cleanup_sentence().unwrap();
        assert!(s.contains(".staging-x") && !s.contains('\\'));
    }
}
