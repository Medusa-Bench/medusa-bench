// SPDX-License-Identifier: GPL-3.0-or-later
//! The only file access of mbench-detect. Every open is `File::open`, which is
//! read-only (GENERIC_READ). Nothing here can create, write, rename or delete
//! (constraint 1, A#4 / SR11 grep gate). Files are checked with
//! `symlink_metadata` first, so reparse points are never followed for reads.
//! SEC5-2: the two handle-based opens below (`open_read_deny_write`,
//! `open_dir_query`) are the only place in mbench outside the output module
//! that names the std open-options builder; the gate allows it here only and
//! checks that this file never asks for any write, append, create, truncate,
//! DACL or owner access.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_FLAG_SEQUENTIAL_SCAN, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL};

/// SR7: size cap for ini / txt / ps1 / env / Config files.
pub const TEXT_CAP: u64 = 1024 * 1024;

pub const ATTR_REPARSE_POINT: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x40000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
/// SR6: entries carrying any of these are never followed or read.
pub const ATTR_SKIP: u32 = ATTR_REPARSE_POINT | ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS;

/// Cloud Files API reparse tags (`IO_REPARSE_TAG_CLOUD` .. `_F`, used by
/// OneDrive, iCloud Drive, Google Drive and Dropbox placeholders) and
/// OneDrive's own placeholder tag.
pub const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
pub const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0x0000_F000;
pub const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;

/// Plain words shown when a user-chosen folder is inside or under a
/// cloud-synced root (OneDrive or another Cloud Files provider).
pub const CLOUD_SYNC_MESSAGE: &str = "This folder is managed by OneDrive or another cloud sync. Move it to a local folder such as C:\\Games and try again.";

/// True when `tag` is a cloud-sync reparse tag (`IO_REPARSE_TAG_CLOUD*` with
/// the variant nibble masked, or `IO_REPARSE_TAG_ONEDRIVE`). Junctions
/// (`0xA0000003`) and symlinks (`0xA000000C`) are not cloud tags.
pub fn is_cloud_reparse_tag(tag: u32) -> bool {
    (tag & !IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD || tag == IO_REPARSE_TAG_ONEDRIVE
}

/// Reparse tag of `p` itself (never follows the last component), or `None`
/// when `p` is missing, unreadable or not a reparse point. `FindFirstFileW`
/// is a metadata query only (no handle with data access is opened).
pub fn reparse_tag(p: &Path) -> Option<u32> {
    let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
    if w.is_empty() {
        return None;
    }
    // FindFirstFileW does not accept a trailing separator (except the drive root).
    while w.len() > 1 && matches!(w.last(), Some(&c) if c == b'\\' as u16 || c == b'/' as u16) {
        if w.len() == 3 && w[1] == b':' as u16 {
            break;
        }
        w.pop();
    }
    w.push(0);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let h = FindFirstFileW(PCWSTR(w.as_ptr()), &mut data).ok()?;
        let _ = FindClose(h);
        (data.dwFileAttributes & ATTR_REPARSE_POINT != 0).then_some(data.dwReserved0)
    }
}

/// True when `p` itself is a cloud-sync reparse point or carries a cloud
/// recall / offline attribute (dehydrated cloud entry). Metadata only; never
/// follows a link.
pub fn is_cloud_sync_entry(p: &Path) -> bool {
    let Some(m) = meta(p) else { return false };
    let a = m.file_attributes();
    if a & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 {
        return true;
    }
    a & ATTR_REPARSE_POINT != 0 && reparse_tag(p).is_some_and(is_cloud_reparse_tag)
}

/// The first existing component of `p` (below the drive root) that is a
/// cloud-sync reparse point or cloud-managed entry, if any. Reads metadata
/// only and never follows a link; stops at the first missing component.
pub fn cloud_sync_root(p: &Path) -> Option<PathBuf> {
    let mut cur = PathBuf::new();
    for c in p.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        meta(&cur)?;
        if is_cloud_sync_entry(&cur) {
            return Some(cur);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadErr {
    Missing,
    /// Not a plain regular file (directory, reparse point, offline / cloud entry).
    NotRegular,
    TooLarge,
    Io,
}

/// Metadata of `p` without following reparse points.
pub fn meta(p: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(p).ok()
}

/// True when `p` is a regular file that is not a reparse / offline / recall entry.
pub fn is_plain_file(p: &Path) -> bool {
    meta(p).is_some_and(|m| m.is_file() && m.file_attributes() & ATTR_SKIP == 0)
}

/// True when `p` is a directory that is not a reparse / offline / recall entry.
pub fn is_plain_dir(p: &Path) -> bool {
    meta(p).is_some_and(|m| m.is_dir() && m.file_attributes() & ATTR_SKIP == 0)
}

/// Existence only (census): anything is there, never followed.
pub fn exists_nofollow(p: &Path) -> bool {
    meta(p).is_some()
}

fn open_plain(p: &Path) -> Result<(File, u64), ReadErr> {
    let m = fs::symlink_metadata(p).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            ReadErr::Missing
        } else {
            ReadErr::Io
        }
    })?;
    if !m.is_file() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(ReadErr::NotRegular);
    }
    // Read-only open.
    let f = File::open(p).map_err(|_| ReadErr::Io)?;
    Ok((f, m.len()))
}

fn io_err(e: io::Error) -> ReadErr {
    if e.kind() == io::ErrorKind::NotFound {
        ReadErr::Missing
    } else {
        ReadErr::Io
    }
}

/// SEC5-2: open a plain file for reading and deny every other writer while
/// the handle lives: share mode is read only (no write, no delete sharing),
/// so the file cannot be written, replaced, renamed or deleted, and its
/// parent folders cannot be renamed. Reparse points are opened as
/// themselves (never followed) and refused. The handle is not inheritable
/// (std opens without `bInheritHandle`).
pub fn open_read_deny_write(p: &Path) -> Result<File, ReadErr> {
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(p)
        .map_err(io_err)?;
    let m = f.metadata().map_err(|_| ReadErr::Io)?;
    if !m.is_file() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(ReadErr::NotRegular);
    }
    Ok(f)
}

/// Save import (F2): open a plain file for reading only, sharing read, write
/// and delete with everyone else, so a game that writes or replaces its save
/// meanwhile is never blocked by this reader. Consistency is the caller's job
/// (fingerprint before and after). Reparse points are opened as themselves
/// (never followed) and refused. The handle is not inheritable.
pub fn open_read_shared(p: &Path) -> Result<File, ReadErr> {
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(p)
        .map_err(io_err)?;
    let m = f.metadata().map_err(|_| ReadErr::Io)?;
    if !m.is_file() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(ReadErr::NotRegular);
    }
    Ok(f)
}

/// N1: [`open_read_shared`] with `FILE_FLAG_OVERLAPPED`, for the save import's
/// oplocked source reader (`srcread`) only. Never read such a handle through
/// std (`Read` on an overlapped handle is not supported); `srcread` issues
/// its own overlapped reads.
pub(crate) fn open_read_shared_overlapped(p: &Path) -> Result<File, ReadErr> {
    open_read_shared_overlapped_flags(p, 0)
}

/// Save import A: [`open_read_shared_overlapped`] with
/// `FILE_FLAG_OPEN_REQUIRING_OPLOCK`: the open and the oplock request the
/// caller makes next are one atomic step (the caller must request it at once).
pub(crate) fn open_read_shared_overlapped_requiring_oplock(p: &Path) -> Result<File, ReadErr> {
    /// `FILE_FLAG_OPEN_REQUIRING_OPLOCK` (fileapi.h, Windows 8 and later).
    const OPEN_REQUIRING_OPLOCK: u32 = 0x0004_0000;
    open_read_shared_overlapped_flags(p, OPEN_REQUIRING_OPLOCK)
}

fn open_read_shared_overlapped_flags(p: &Path, extra: u32) -> Result<File, ReadErr> {
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0 | FILE_FLAG_OVERLAPPED.0 | extra)
        .open(p)
        .map_err(io_err)?;
    let m = f.metadata().map_err(|_| ReadErr::Io)?;
    if !m.is_file() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(ReadErr::NotRegular);
    }
    Ok(f)
}

/// SEC5-2 / SEC5-3 d2: open a folder for querying its security descriptor
/// only (`READ_CONTROL | FILE_LIST_DIRECTORY`), never following a reparse
/// point. A reparse folder is refused.
pub fn open_dir_query(p: &Path) -> Result<File, ReadErr> {
    let f = fs::OpenOptions::new()
        .access_mode(READ_CONTROL.0 | FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(p)
        .map_err(io_err)?;
    let m = f.metadata().map_err(|_| ReadErr::Io)?;
    if !m.is_dir() || m.file_attributes() & ATTR_SKIP != 0 {
        return Err(ReadErr::NotRegular);
    }
    Ok(f)
}

/// Read a whole file of at most `cap` bytes into a buffer (SR9: the same
/// buffer is then hashed and parsed).
pub fn read_capped(p: &Path, cap: u64) -> Result<Vec<u8>, ReadErr> {
    let (f, len) = open_plain(p)?;
    if len > cap {
        return Err(ReadErr::TooLarge);
    }
    let mut buf = Vec::with_capacity(len as usize);
    f.take(cap + 1).read_to_end(&mut buf).map_err(|_| ReadErr::Io)?;
    if buf.len() as u64 > cap {
        return Err(ReadErr::TooLarge);
    }
    Ok(buf)
}

/// Open a plain file read-only for streaming (logs, PE parsing).
pub fn open_stream(p: &Path) -> Result<(File, u64), ReadErr> {
    open_plain(p)
}

/// SR7: streamed SHA-256 of a plain file, with its size. `expect_size`, when
/// given, is checked before a single byte is hashed.
pub fn sha256_file(p: &Path, expect_size: Option<u64>) -> Result<(String, u64), ReadErr> {
    let (mut f, len) = open_plain(p)?;
    if let Some(s) = expect_size {
        if s != len {
            return Err(ReadErr::TooLarge);
        }
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut n_total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|_| ReadErr::Io)?;
        if n == 0 {
            break;
        }
        n_total += n as u64;
        h.update(&buf[..n]);
    }
    Ok((hex(&h.finalize()), n_total))
}

pub fn sha256_bytes(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SR7: decode text with BOM handling (UTF-8, UTF-16 LE/BE). Without a BOM the
/// bytes must be valid UTF-8. `None` = undecodable (fail closed).
pub fn decode_text(b: &[u8]) -> Option<String> {
    if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(r.to_vec()).ok();
    }
    let utf16 = |r: &[u8], le: bool| -> Option<String> {
        if !r.len().is_multiple_of(2) {
            return None;
        }
        let u: Vec<u16> = r
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) })
            .collect();
        String::from_utf16(&u).ok()
    };
    if let Some(r) = b.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(r, true);
    }
    if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(r, false);
    }
    String::from_utf8(b.to_vec()).ok()
}

/// Read a capped text file and decode it.
pub fn read_text(p: &Path) -> Result<(Vec<u8>, Option<String>), ReadErr> {
    let b = read_capped(p, TEXT_CAP)?;
    let t = decode_text(&b);
    Ok((b, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a6 (S5): cloud-sync reparse tags are told apart from junctions and
    /// symlinks; a junction is a link, never a cloud entry.
    #[test]
    fn cloud_reparse_tags_are_distinguished_from_links() {
        for tag in [IO_REPARSE_TAG_CLOUD, 0x9000_101A, 0x9000_A01A, 0x9000_F01A, IO_REPARSE_TAG_ONEDRIVE] {
            assert!(is_cloud_reparse_tag(tag), "{tag:#x}");
        }
        for tag in [0xA000_0003, 0xA000_000C, 0x8000_0003, 0x8000_0017, 0x9000_001C, 0x9000_001B, 0] {
            assert!(!is_cloud_reparse_tag(tag), "{tag:#x}");
        }
        let t = mbench_testkit::temp();
        let target = mbench_testkit::mkdir(t.path(), "target");
        let link = t.path().join("link");
        if !mbench_testkit::try_junction(&link, &target) {
            eprintln!("skipped cloud-tag link fixture: this OS refused to create a junction");
            return;
        }
        assert_eq!(reparse_tag(&link), Some(0xA000_0003), "a junction reads as a mount-point reparse tag");
        assert!(!is_cloud_sync_entry(&link), "a junction is not a cloud entry");
        assert_eq!(cloud_sync_root(&link.join("child")), None);
        assert!(cloud_sync_root(&link).is_none());
        // An offline attribute is a cloud-managed entry (cleanly removable).
        let offline = mbench_testkit::mkdir(t.path(), "offline");
        if mbench_testkit::try_set_offline(&offline) {
            assert!(is_cloud_sync_entry(&offline), "OFFLINE attribute reads as cloud-managed");
            assert_eq!(cloud_sync_root(&offline.join("child")), Some(offline.clone()));
            assert_eq!(cloud_sync_root(&offline), Some(offline));
        } else {
            eprintln!("skipped offline-attribute fixture: this OS refused to set it");
        }
    }

    #[test]
    fn decode_boms() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFab").unwrap(), "ab");
        assert_eq!(decode_text(b"\xFF\xFEa\x00b\x00").unwrap(), "ab");
        assert_eq!(decode_text(b"\xFE\xFF\x00a\x00b").unwrap(), "ab");
        assert!(decode_text(b"\xFF\xFEa").is_none());
        assert!(decode_text(b"a\xC0b").is_none());
    }
}
