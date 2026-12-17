// SPDX-License-Identifier: GPL-3.0-or-later
//! The only writer into the test copy besides the launch tool (R1 SECV1-1,
//! SECV11-2/-7/-10). `guard.rs` and `out.rs` are not used for these writes
//! and are not changed.
//!
//! - Targets come only from the compiled-in allowlist (`paths::ALLOWLIST`)
//!   under the compiled-in test root; a path in the main install is refused.
//! - Before each read or write the target is opened by handle without
//!   following a reparse point; it must be a plain file with exactly one
//!   link whose final path (`GetFinalPathNameByHandleW`, normalised, DOS
//!   form, `\\?\` stripped) equals the expected path, and no ancestor may be
//!   a reparse point.
//! - A write stages `<name>.mbench-stage-<runid>` in the same folder with
//!   `CREATE_NEW`, flushes it, and replaces the target with
//!   `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`; the
//!   result is re-read and re-hashed.
//!
//! Write-capable calls appear only in [`write_allowlisted`], [`sync_backup`]
//! and [`clear_stage_leftover`] (A7 gate); [`open_verified`] opens for
//! reading only. S-OPTI (O2) reuses this writer, unchanged, for the run's
//! preset edit of the gated copy's `bin\OptiScaler.ini` (allowlist index 0)
//! through `optipreset` ([`CopyRoot`] for a root path).

use crate::paths::{self, Paths};
use crate::{codes, refuse, Refusal, Res, RunId};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, GetFinalPathNameByHandleW, MoveFileExW, BY_HANDLE_FILE_INFORMATION, GETFINALPATHNAMEBYHANDLE_FLAGS, FILE_NAME_NORMALIZED, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, VOLUME_NAME_DOS,
};

const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE_POINT: u32 = 0x400;
const FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SHARE_READ: u32 = 0x1;
const SHARE_WRITE: u32 = 0x2;
const SHARE_DELETE: u32 = 0x4;
/// Cap on an allowlisted file or a backup (OptiScaler.ini is ~60 KiB).
pub const FILE_CAP: u64 = 4 * 1024 * 1024;
/// The stage-name infix (SECV11-7 exact-name rule).
pub const STAGE_INFIX: &str = ".mbench-stage-";
/// The infix before the 2026-12 rename: a leftover of an interrupted old run
/// is still found, by the same exact-name rule, and cleaned up. Never written.
pub const LEGACY_STAGE_INFIX: &str = ".lbench-stage-";

fn io(what: &str) -> Refusal {
    Refusal::new(codes::SWEEP_IO, what.to_string())
}

/// The exact stage name of `name` for `run`.
pub fn stage_name(name: &str, run: &RunId) -> String {
    format!("{name}{STAGE_INFIX}{}", run.hex())
}

/// The exact stage name an old (pre-rename) build used for `name` and `run`.
pub fn legacy_stage_name(name: &str, run: &RunId) -> String {
    format!("{name}{LEGACY_STAGE_INFIX}{}", run.hex())
}

/// No component of `p` (below the drive root) is a reparse point.
fn no_reparse_ancestor(p: &Path) -> Res<()> {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if let Ok(m) = fs::symlink_metadata(&cur) {
            if m.file_attributes() & ATTR_REPARSE_POINT != 0 {
                return refuse(codes::SWEEP_PATH_REFUSED, "a reparse point on the path");
            }
        }
    }
    Ok(())
}

/// The handle's final path in comparison form.
pub fn final_path(f: &File) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid handle; sized buffer.
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut buf, GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0)) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    paths::norm(&String::from_utf16_lossy(&buf[..n]))
}

fn handle_info(f: &File) -> Option<BY_HANDLE_FILE_INFORMATION> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: valid handle; out-struct.
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut i) }.ok()?;
    Some(i)
}

/// SECV11-10 checks on an open handle: a plain file (no reparse point, not
/// a folder), exactly one link, final path == `expected`.
pub fn check_handle(f: &File, expected: &Path) -> Res<()> {
    let info = handle_info(f).ok_or_else(|| io("file information"))?;
    if info.dwFileAttributes & (ATTR_REPARSE_POINT | ATTR_DIRECTORY) != 0 {
        return refuse(codes::SWEEP_PATH_REFUSED, "not a plain file");
    }
    if info.nNumberOfLinks != 1 {
        return refuse(codes::SWEEP_PATH_REFUSED, "NumberOfLinks != 1 (a hard link to another tree)");
    }
    match (final_path(f), paths::norm(&expected.to_string_lossy())) {
        (Some(a), Some(b)) if a == b => Ok(()),
        _ => refuse(codes::SWEEP_PATH_REFUSED, "the final path differs from the allowlisted path"),
    }
}

/// Open `p` for reading only, without following a reparse point, after the
/// ancestor check; then the handle checks against `p` itself.
pub fn open_verified(p: &Path) -> Res<File> {
    no_reparse_ancestor(p)?;
    let f = fs::OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE).custom_flags(FLAG_OPEN_REPARSE_POINT).open(p).map_err(|_| Refusal::new(codes::SWEEP_NOT_FOUND, "an allowlisted file could not be opened"))?;
    check_handle(&f, p)?;
    Ok(f)
}

fn read_all(mut f: &File) -> Res<Vec<u8>> {
    let mut v = Vec::new();
    Read::by_ref(&mut f).take(FILE_CAP + 1).read_to_end(&mut v).map_err(|_| io("read"))?;
    if v.len() as u64 > FILE_CAP {
        return refuse(codes::SWEEP_IO, "a file is larger than the cap");
    }
    Ok(v)
}

/// The copy an allowlisted path is under: the sweep's [`Paths`], or (S-OPTI
/// O2) the root of the gated benchmark copy the caller derived from the setup
/// file. The allowlist, the path rules and the writer are the same for both.
pub trait CopyRoot {
    fn copy_root(&self) -> &Path;
}

impl CopyRoot for Paths {
    fn copy_root(&self) -> &Path {
        &self.test_root
    }
}

impl CopyRoot for Path {
    fn copy_root(&self) -> &Path {
        self
    }
}

/// Absolute path of allowlist index `idx` under `root` (== `Paths::target`).
fn target_of(root: &(impl CopyRoot + ?Sized), idx: usize) -> PathBuf {
    root.copy_root().join(paths::ALLOWLIST[idx])
}

/// Read allowlist index `idx` (path rules above; nothing written).
pub fn read_allowlisted(paths: &(impl CopyRoot + ?Sized), idx: usize) -> Res<Vec<u8>> {
    let t = target_of(paths, idx);
    paths::check_writable(&t, paths.copy_root())?;
    let f = open_verified(&t)?;
    read_all(&f)
}

/// S-OPTI (O2): read a file outside the copy (a backup) by handle with the
/// same checks as [`open_verified`] (no reparse ancestor, plain file, one
/// link, final path == `p`) and the same cap. Nothing written.
pub fn read_verified(p: &Path) -> Res<Vec<u8>> {
    let f = open_verified(p)?;
    read_all(&f)
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// Replace allowlist index `idx` with `bytes` (stage + flush + replace +
/// re-hash). Returns the sha256 written.
pub fn write_allowlisted(paths: &(impl CopyRoot + ?Sized), idx: usize, run: &RunId, bytes: &[u8]) -> Res<[u8; 32]> {
    let target = target_of(paths, idx);
    paths::check_writable(&target, paths.copy_root())?;
    drop(open_verified(&target)?);
    let dir = target.parent().ok_or_else(|| io("no parent"))?;
    let name = target.file_name().and_then(|n| n.to_str()).ok_or_else(|| io("name"))?;
    let stage = dir.join(stage_name(name, run));
    paths::check_writable(&stage, paths.copy_root())?;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(FLAG_OPEN_REPARSE_POINT).open(&stage).map_err(|_| Refusal::new(codes::SWEEP_PATH_REFUSED, "the stage file exists or cannot be created (CREATE_NEW); recovery is the only cleaner"))?;
    if check_handle(&f, &stage).is_err() || f.write_all(bytes).is_err() || f.sync_all().is_err() {
        drop(f);
        let _ = fs::remove_file(&stage);
        return refuse(codes::SWEEP_IO, "staging failed");
    }
    drop(f);
    let (sw, tw) = (wide(&stage), wide(&target));
    // SAFETY: NUL-terminated wide strings that outlive the call.
    if unsafe { MoveFileExW(PCWSTR(sw.as_ptr()), PCWSTR(tw.as_ptr()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.is_err() {
        let _ = fs::remove_file(&stage);
        return refuse(codes::SWEEP_IO, "replace failed");
    }
    let want = crate::sha256(bytes);
    let got = crate::sha256(&read_allowlisted(paths, idx)?);
    if got != want {
        return refuse(codes::SWEEP_IO, "the re-hash after the write differs");
    }
    Ok(want)
}

/// SECV11-2: open an existing backup by handle (no create, no truncate;
/// write access only because `FlushFileBuffers` needs it), require the
/// pre-edit hash, then `sync_all`.
pub fn sync_backup(p: &Path, expected: &[u8; 32]) -> Res<()> {
    no_reparse_ancestor(p)?;
    let f = fs::OpenOptions::new().read(true).write(true).share_mode(SHARE_READ).custom_flags(FLAG_OPEN_REPARSE_POINT).open(p).map_err(|_| Refusal::new(codes::SWEEP_BACKUP_UNVERIFIED, "a backup could not be opened"))?;
    check_handle(&f, p).map_err(|_| Refusal::new(codes::SWEEP_BACKUP_UNVERIFIED, "a backup failed the path checks"))?;
    let b = read_all(&f).map_err(|_| Refusal::new(codes::SWEEP_BACKUP_UNVERIFIED, "a backup could not be read"))?;
    if crate::sha256(&b) != *expected {
        return refuse(codes::SWEEP_BACKUP_UNVERIFIED, "a backup does not have the pre-edit hash; no edit");
    }
    f.sync_all().map_err(|_| Refusal::new(codes::SWEEP_BACKUP_UNVERIFIED, "a backup could not be flushed"))
}

/// SECV11-7: delete a stage leftover only when its name equals
/// `<allowlisted name>.mbench-stage-<runid>` (or the old `.lbench-stage-<runid>`)
/// in that file's allowlisted folder. Returns whether a file was removed.
pub fn clear_stage_leftover(paths: &(impl CopyRoot + ?Sized), idx: usize, run: &RunId) -> Res<bool> {
    let target = target_of(paths, idx);
    let dir = target.parent().ok_or_else(|| io("no parent"))?;
    let name = target.file_name().and_then(|n| n.to_str()).ok_or_else(|| io("name"))?;
    let mut removed = false;
    for n in [stage_name(name, run), legacy_stage_name(name, run)] {
        let stage = dir.join(n);
        paths::check_writable(&stage, paths.copy_root())?;
        match fs::symlink_metadata(&stage) {
            Err(_) => {}
            Ok(m) if m.file_attributes() & (ATTR_REPARSE_POINT | ATTR_DIRECTORY) != 0 => return refuse(codes::SWEEP_PATH_REFUSED, "a stage leftover is not a plain file"),
            Ok(_) => {
                fs::remove_file(&stage).map_err(|_| io("stage removal"))?;
                removed = true;
            }
        }
    }
    Ok(removed)
}

/// Stage-like names in the allowlisted folders that are not the exact
/// leftover of `run` (reported, never deleted).
pub fn stage_lookalikes(paths: &Paths, run: Option<&RunId>) -> Vec<String> {
    let mut out = Vec::new();
    for idx in 0..paths::ALLOWLIST.len() {
        let target = paths.target(idx);
        let (Some(dir), Some(name)) = (target.parent(), target.file_name().and_then(|n| n.to_str())) else { continue };
        let exact: Vec<String> = run.map(|r| vec![stage_name(name, r).to_ascii_lowercase(), legacy_stage_name(name, r).to_ascii_lowercase()]).unwrap_or_default();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if (n.contains(".lbench-stage") || n.contains(".mbench-stage")) && !exact.contains(&n) {
                    out.push(format!("index {idx}: a stage-like name"));
                }
            }
        }
    }
    out
}
