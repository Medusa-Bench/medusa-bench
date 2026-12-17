// SPDX-License-Identifier: GPL-3.0-or-later
//! The one module of mbench-setup that writes, copies, renames or deletes
//! (SR11 gate). Everything here works on paths the caller already checked;
//! none of it follows a link or removes a folder that is not empty.

use mbench_detect::fsread::{self, ATTR_SKIP};
use std::fs;
use std::io::{self, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Windows sharing-violation (32), lock-violation (33) or access-denied (5)
/// errors that a short retry can clear (an antivirus scanner or another
/// program briefly holding the file open).
fn transient(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
}

/// Small backoff between retries: 15 + 40 + 100 + 200 ms (four retries, about
/// 355 ms total), so a held-handle lock released shortly after is survived
/// without hiding a real permission refusal.
const RETRY_DELAYS_MS: [u64; 4] = [15, 40, 100, 200];

/// Retry a short file operation on a sharing-violation / access-denied error
/// with a small backoff. Other errors fail immediately.
pub fn retry_io<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut attempt = 0;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if transient(&e) && attempt < RETRY_DELAYS_MS.len() => {
                std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// d8 preflight: create and delete a tiny probe file in `dir` (an existing
/// plain folder) to prove it is writable before a long copy or install starts.
/// Returns the OS error when the folder refuses creation or deletion.
pub fn probe_writable(dir: &Path) -> io::Result<()> {
    let pid = std::process::id();
    for n in 0u32..64 {
        let p = dir.join(format!(".mbench-write-probe-{pid}-{n}"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => {
                drop(f);
                return retry_io(|| fs::remove_file(&p));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free probe name"))
}

/// `path` with a leading dot and a `.tmp` suffix, beside it.
fn tmp_beside(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.setup-tmp"))
}

fn write_atomic_once(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = tmp_beside(path);
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Write `bytes` to a temp file beside `path`, flush it to disk, rename it over
/// `path`. A leftover temp from an earlier crash is replaced. Sharing-violation
/// and access-denied failures are retried with a small backoff; the destination
/// itself is never replaced by anything other than the complete temp file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    retry_io(|| {
        let _ = fs::remove_file(tmp_beside(path));
        write_atomic_once(path, bytes)
    })
}

pub fn make_dirs(p: &Path) -> io::Result<()> {
    retry_io(|| fs::create_dir_all(p))
}

/// Create one folder; fails when it exists (so a folder we create is ours).
pub fn make_dir_new(p: &Path) -> io::Result<()> {
    retry_io(|| fs::create_dir(p))
}

/// F7: create one tool folder (`vicehook`, `director` and their `out`) with
/// the protected DACL the legacy-store migration gives them (owner and full
/// control for the current user and SYSTEM only, no inheritance), through
/// the same `create_protected_dir`; fails when it exists or the current
/// user's SID cannot be read (never a plain folder instead).
pub fn make_dir_protected(p: &Path) -> io::Result<()> {
    let user = mbench_detect::out::current_user_sid().ok_or_else(|| io::Error::other("no user SID"))?;
    mbench_detect::out::create_protected_dir(p, &user).map_err(|_| io::Error::other("protected folder not created"))
}

fn copy_new_once(src: &Path, dst: &Path) -> io::Result<u64> {
    let mut r = fs::File::open(src)?;
    let mut w = fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
    let n = io::copy(&mut r, &mut w)?;
    w.sync_all()?;
    Ok(n)
}

/// A real byte copy into a new file (`dst` must not exist). Sharing-violation
/// and access-denied failures are retried with a small backoff; a partial
/// destination from a failed attempt is removed before the retry.
pub fn copy_new(src: &Path, dst: &Path) -> io::Result<u64> {
    retry_io(|| {
        let _ = fs::remove_file(dst);
        copy_new_once(src, dst)
    })
}

pub fn move_into_place(from: &Path, to: &Path) -> io::Result<()> {
    retry_io(|| fs::rename(from, to))
}

pub fn delete_file(p: &Path) -> io::Result<()> {
    retry_io(|| fs::remove_file(p))
}

/// Remove a folder only when it is empty (the OS refuses otherwise).
pub fn delete_empty_dir(p: &Path) -> io::Result<()> {
    retry_io(|| fs::remove_dir(p))
}

/// Move `from` to `to` without ever replacing `to`: a hard link is created in
/// one atomic step (it fails with `AlreadyExists` when `to` exists) and the
/// old name is removed afterwards. There is no copy fallback (same volume
/// only), so a cross-volume move is refused rather than risking a replace.
/// `from` must already be complete: `to` never points at a partial file.
/// A sharing-violation on removing the old name is retried with a small
/// backoff without touching an existing `to`.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    retry_io(|| fs::hard_link(from, to))?;
    loop {
        match fs::remove_file(from) {
            Ok(()) => return Ok(()),
            Err(e) if transient(&e) && attempts < RETRY_DELAYS_MS.len() => {
                std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempts]));
                attempts += 1;
            }
            Err(e) => {
                let _ = fs::remove_file(to);
                return Err(e);
            }
        }
    }
}

/// RB12: create missing plain folders from `root` (which must already exist as
/// a plain folder) down to `dir` (inclusive). `dir` must be `root` or below it.
/// Existing components must be plain folders; missing ones are created one at
/// a time. Links, junctions and reparse points are refused, never followed.
pub fn ensure_plain_dirs_under(root: &Path, dir: &Path) -> io::Result<()> {
    let rc: Vec<_> = root.components().collect();
    let dc: Vec<_> = dir.components().collect();
    // Only Prefix, RootDir and Normal are plain: `.` and `..` (or any other
    // component) would let a path walk out of the root.
    let plain_comp = |c: &Component| matches!(c, Component::Prefix(_) | Component::RootDir | Component::Normal(_));
    if !rc.iter().all(plain_comp) || !dc.iter().all(plain_comp) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain path"));
    }
    let same = |a: &Component, b: &Component| a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy());
    if dc.len() < rc.len() || !rc.iter().zip(&dc).all(|(a, b)| same(a, b)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not under root"));
    }
    if !fsread::is_plain_dir(root) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "root is not a plain folder"));
    }
    let mut cur = root.to_path_buf();
    for c in &dc[rc.len()..] {
        cur.push(c.as_os_str());
        match fsread::meta(&cur) {
            Some(m) if m.is_dir() && m.file_attributes() & ATTR_SKIP == 0 => {}
            Some(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, "not a plain folder")),
            None => fs::create_dir(&cur)?,
        }
    }
    Ok(())
}

/// RB12: place already-verified bytes at a new file `dest`. The bytes go to a
/// fresh temp file beside it (CREATE_NEW, flushed to disk) and are then renamed
/// into place. An existing destination is never replaced (`AlreadyExists`); on
/// any failure the temp file is removed.
pub fn place_new_file(dest: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = dest.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent"))?;
    if !fsread::is_plain_dir(parent) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "parent is not a plain folder"));
    }
    let pid = std::process::id();
    let mut chosen = None;
    for n in 0u32..64 {
        let candidate = parent.join(format!(".mbench-fetch-tmp-{pid}-{n}"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(f) => {
                chosen = Some((candidate, f));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp, mut f)) = chosen else { return Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free temp name")) };
    let wrote = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = wrote {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = rename_new(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}
