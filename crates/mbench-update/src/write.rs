// SPDX-License-Identifier: GPL-3.0-or-later
//! The one module of mbench-update that creates, writes, moves or deletes
//! anything (SR11 gate, named edit). Callers pass paths they already checked
//! (inside the install folder's `.update\`, the install folder's three
//! release items, or this module's own record folder in the user store).
//! Nothing here follows a link: a reparse point is never written through,
//! and a tree delete refuses one at its top and never descends into one.

use mbench_detect::fsread;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS};

/// Sharing violation (32), lock violation (33) or access denied (5): an
/// antivirus scanner or the indexer may hold a file for a moment right after
/// a program exits, so short retries clear it.
fn transient(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
}

/// Backoff for moves and deletes: about 3.7 s in total.
const RETRY_MS: [u64; 7] = [20, 50, 100, 250, 500, 1000, 1800];

fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut i = 0;
    loop {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if transient(&e) && i < RETRY_MS.len() => {
                std::thread::sleep(std::time::Duration::from_millis(RETRY_MS[i]));
                i += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// Create one new folder (fails when anything is already there).
pub fn make_dir(p: &Path) -> io::Result<()> {
    retry(|| fs::create_dir(p))
}

/// `FILE_FLAG_OPEN_REPARSE_POINT`: open a link itself, never what it points to.
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// `FILE_FLAG_BACKUP_SEMANTICS`: needed to open a folder handle.
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
/// `FILE_READ_ATTRIBUTES`.
const READ_ATTRIBUTES: u32 = 0x0080;
/// Read, write and delete sharing.
const SHARE_ALL: u32 = 0x7;

/// The opened handle is a plain file (`dir == false`) or a plain folder
/// (`dir == true`), not a reparse point of any kind. Decided from the handle
/// itself (opened with [`OPEN_REPARSE_POINT`]), so a link put there between a
/// path check and the open is caught.
fn handle_is_plain(f: &fs::File, dir: bool) -> bool {
    f.metadata().is_ok_and(|m| !m.file_attributes_is_reparse() && if dir { m.is_dir() } else { m.is_file() })
}

/// A plain folder at `p`: kept when it is one, created when missing, an error
/// when something else (a file, a link) is there. The answer comes from a
/// handle opened on the entry itself without following a link.
pub fn ensure_dir(p: &Path) -> io::Result<()> {
    match make_dir(p) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let f = fs::OpenOptions::new().access_mode(READ_ATTRIBUTES).share_mode(SHARE_ALL).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT).open(p)?;
    if handle_is_plain(&f, true) {
        Ok(())
    } else {
        Err(io::Error::other("not a plain folder"))
    }
}

/// A folder with the protected ACL (owner and SYSTEM only), for the private
/// helper copy. Fails when it exists.
pub fn make_private_dir(p: &Path) -> io::Result<()> {
    let user = mbench_detect::out::current_user_sid().ok_or_else(|| io::Error::other("no user SID"))?;
    mbench_detect::out::create_protected_dir(p, &user).map_err(|_| io::Error::other("protected folder not created"))
}

/// Write `bytes` into a NEW file (never replaces anything, never writes
/// through a link: a link already at `p`, dangling or not, makes it fail),
/// flushed to disk.
pub fn put_new_file(p: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).create_new(true).custom_flags(OPEN_REPARSE_POINT).open(p)?;
    if !handle_is_plain(&f, false) {
        return Err(io::Error::other("not a plain file"));
    }
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(p);
        return Err(e);
    }
    Ok(())
}

/// Write `bytes` to a temp file beside `p`, flush it, then move it over `p`
/// (journal and record files: the old content or the new one, never half).
pub fn put_atomic(p: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| io::Error::other("no file name"))?;
    let tmp = p.with_file_name(format!(".{name}.tmp"));
    if fsread::is_plain_file(&tmp) {
        let _ = fs::remove_file(&tmp);
    }
    put_new_file(&tmp, bytes)?;
    let (a, b) = (wide(&tmp), wide(p));
    // SAFETY: two NUL-terminated paths alive for the call.
    let r = retry(|| unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0)) }.map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF)));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Move a file or folder to a path where nothing is (never replaces), on the
/// same volume, written through.
pub fn move_entry(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated paths alive for the call.
    retry(|| unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(MOVEFILE_WRITE_THROUGH.0)) }.map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF)))
}

/// Move the file `from` over the file `to` in one rename (`to` is replaced
/// when it exists), on the same volume, written through. On NTFS the name
/// `to` names the old file or the new one at every moment, never nothing
/// (the launcher swap relies on this). Only plain files: a folder or a link
/// at either end is refused.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    if !fsread::is_plain_file(from) || (fsread::exists_nofollow(to) && !fsread::is_plain_file(to)) {
        return Err(io::Error::other("not a plain file"));
    }
    let (a, b) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated paths alive for the call.
    retry(|| unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(MOVEFILE_REPLACE_EXISTING.0 | MOVEFILE_WRITE_THROUGH.0)) }.map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF)))
}

/// Copy the plain file `from` to `to`, where nothing may be yet. The bytes go
/// to a temp file beside `to` first (flushed) and are then moved to `to`
/// (never replacing), so `to` exists only complete. `from` is opened without
/// following a link and must be a plain file of at most `cap` bytes.
pub fn copy_new_file(from: &Path, to: &Path, cap: u64) -> io::Result<()> {
    use std::io::Read;
    let mut f = retry(|| fs::OpenOptions::new().read(true).share_mode(0x1).custom_flags(OPEN_REPARSE_POINT).open(from))?;
    if !handle_is_plain(&f, false) {
        return Err(io::Error::other("not a plain file"));
    }
    let mut bytes = Vec::new();
    (&mut f).take(cap + 1).read_to_end(&mut bytes)?;
    drop(f);
    if bytes.len() as u64 > cap {
        return Err(io::Error::other("file too large"));
    }
    if fsread::exists_nofollow(to) {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| io::Error::other("no file name"))?;
    let tmp = to.with_file_name(format!(".{name}.tmp"));
    drop_file(&tmp)?;
    put_new_file(&tmp, &bytes)?;
    let r = move_entry(&tmp, to);
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Delete one plain file (a missing file is fine).
pub fn drop_file(p: &Path) -> io::Result<()> {
    if !fsread::exists_nofollow(p) {
        return Ok(());
    }
    if !fsread::is_plain_file(p) {
        return Err(io::Error::other("not a plain file"));
    }
    retry(|| fs::remove_file(p))
}

/// Delete a folder and everything in it. A link at the top is removed as a
/// link (never followed); links inside are removed without being followed
/// (std's tree delete opens every entry without following reparse points).
/// A missing folder is fine.
pub fn drop_tree(p: &Path) -> io::Result<()> {
    let Some(m) = fsread::meta(p) else { return Ok(()) };
    if m.file_attributes_is_reparse() {
        return retry(|| fs::remove_dir(p).or_else(|_| fs::remove_file(p)));
    }
    if !m.is_dir() {
        return Err(io::Error::other("not a folder"));
    }
    retry(|| fs::remove_dir_all(p))
}

trait ReparseAttr {
    fn file_attributes_is_reparse(&self) -> bool;
}

impl ReparseAttr for fs::Metadata {
    fn file_attributes_is_reparse(&self) -> bool {
        use std::os::windows::fs::MetadataExt;
        self.file_attributes() & fsread::ATTR_REPARSE_POINT != 0
    }
}

/// Create and delete a tiny probe file in `dir`: proves this account may
/// create files there (requirement 8: an unwritable install folder is
/// reported plainly, never elevated).
pub fn probe_writable(dir: &Path) -> io::Result<()> {
    let pid = std::process::id();
    for n in 0u32..64 {
        let p = dir.join(format!(".mbench-update-probe-{pid}-{n}"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => {
                drop(f);
                return retry(|| fs::remove_file(&p));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no free probe name"))
}

/// A held lock file: opened with no sharing and deleted when the handle
/// closes (also when the process dies). `None` when another holder has it.
pub struct Lock(#[allow(dead_code)] fs::File);

/// `FILE_FLAG_DELETE_ON_CLOSE`.
const DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// The lock file is opened without following a link (a link at `p` is opened
/// as itself and refused from the handle, so nothing outside `.update` is
/// ever created, opened or deleted through it).
pub fn hold_lock(p: &Path) -> Option<Lock> {
    let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).custom_flags(DELETE_ON_CLOSE | OPEN_REPARSE_POINT).open(p).ok()?;
    handle_is_plain(&f, false).then_some(Lock(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    #[test]
    fn writer_basics() {
        let t = tk::temp();
        let d = t.path().join("d");
        make_dir(&d).unwrap();
        assert!(make_dir(&d).is_err(), "never reuses a folder");
        ensure_dir(&d).unwrap();
        let f = d.join("a.txt");
        put_new_file(&f, b"one").unwrap();
        assert!(put_new_file(&f, b"two").is_err(), "never replaces a file");
        assert!(ensure_dir(&f).is_err());
        put_atomic(&f, b"three").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"three");
        let g = d.join("b.txt");
        move_entry(&f, &g).unwrap();
        put_new_file(&f, b"x").unwrap();
        assert!(move_entry(&f, &g).is_err(), "never replaces on move");
        drop_file(&f).unwrap();
        drop_file(&f).unwrap();
        probe_writable(&d).unwrap();
        let l = hold_lock(&d.join("lock")).unwrap();
        assert!(hold_lock(&d.join("lock")).is_none());
        drop(l);
        assert!(!d.join("lock").exists(), "deleted on close");
        assert!(hold_lock(&d.join("lock")).is_some());
        drop_tree(&d).unwrap();
        assert!(!d.exists());
        drop_tree(&d).unwrap();
    }

    #[test]
    fn tree_delete_never_follows_a_junction() {
        let t = tk::temp();
        let outside = tk::mkdir(t.path(), "outside");
        tk::put(&outside, "keep.txt", "keep");
        let tree = tk::mkdir(t.path(), "tree");
        tk::put(&tree, "x.txt", "x");
        if !tk::try_junction(&tree.join("link"), &outside) {
            tk::skipped("tree_delete_never_follows_a_junction: mklink /J failed");
            return;
        }
        drop_tree(&tree).unwrap();
        assert!(outside.join("keep.txt").exists());
        // A junction at the top is removed as a link only.
        let top = t.path().join("top");
        assert!(tk::try_junction(&top, &outside));
        drop_tree(&top).unwrap();
        assert!(!top.exists() && outside.join("keep.txt").exists());
    }

    /// F3: the lock, a new file and a folder are never created, opened or
    /// written through a junction or a symbolic link (dangling ones included).
    #[test]
    fn links_are_never_followed_for_the_lock_new_files_and_folders() {
        let t = tk::temp();
        let outside = tk::mkdir(t.path(), "outside");
        let d = tk::mkdir(t.path(), "d");
        let empty = |p: &Path| fs::read_dir(p).unwrap().count() == 0;
        if tk::try_junction(&d.join("lock"), &outside) {
            assert!(hold_lock(&d.join("lock")).is_none(), "a junction at the lock path is refused");
            assert!(ensure_dir(&d.join("lock")).is_err(), "a junction is not a plain folder");
            assert!(put_new_file(&d.join("lock"), b"x").is_err());
            assert!(fsread::exists_nofollow(&d.join("lock")) && empty(&outside), "nothing written through it");
        } else {
            tk::skipped("links_are_never_followed: mklink /J failed, the junction part did not run");
        }
        let planted = outside.join("planted.txt");
        match std::os::windows::fs::symlink_file(&planted, d.join("new.bin")) {
            Ok(()) => {
                assert!(put_new_file(&d.join("new.bin"), b"x").is_err(), "a dangling symlink is never written through");
                assert!(copy_new_file(&d.join("new.bin"), &d.join("copy.bin"), 64).is_err(), "a link is never copied from");
                std::os::windows::fs::symlink_file(&planted, d.join("lock2")).unwrap();
                assert!(hold_lock(&d.join("lock2")).is_none(), "a symlink at the lock path is refused");
                std::os::windows::fs::symlink_dir(outside.join("nodir"), d.join("sub")).unwrap();
                assert!(ensure_dir(&d.join("sub")).is_err(), "a folder symlink is not a plain folder");
                assert!(!planted.exists() && !outside.join("nodir").exists() && empty(&outside), "no link target was created");
            }
            Err(e) => tk::skipped(&format!("links_are_never_followed: this account cannot create symbolic links ({e}), the symlink part did not run")),
        }
    }

    #[test]
    fn replace_and_copy_keep_a_name_in_place() {
        let t = tk::temp();
        let d = tk::mkdir(t.path(), "d");
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        put_new_file(&a, b"new").unwrap();
        put_new_file(&b, b"old").unwrap();
        copy_new_file(&b, &c, 16).unwrap();
        assert_eq!(fs::read(&c).unwrap(), b"old");
        assert!(copy_new_file(&b, &c, 16).is_err(), "never replaces");
        assert!(copy_new_file(&a, &d.join("big"), 2).is_err(), "cap");
        replace_file(&a, &b).unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"new");
        assert!(!a.exists());
        assert!(replace_file(&c, &d).is_err(), "never over a folder");
        let names: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "no temp file left: {names:?}");
    }
}
