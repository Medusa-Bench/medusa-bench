// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading a pack folder (R1 §5 pack trust boundary, SECV13-8, SECV13-9).
//!
//! Every file is opened once through `mbench_detect::fsread::
//! open_read_deny_write` (read only, deny write sharing, reparse points
//! opened as themselves and refused). On that same handle this module asks
//! `GetFileInformationByHandle` (no reparse attribute, exactly one link, the
//! size) and `GetFinalPathNameByHandleW` (inside the pack root's final path),
//! then reads from the same handle. A path is never re-opened. Listing never
//! descends into a reparse point.

use crate::error::{err, Code, PackErr};
use mbench_detect::fsread::{self, ReadErr};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_NAME_NORMALIZED};

/// Per-file cap, checked from the handle before any byte is parsed.
pub const FILE_CAP: u64 = 256 * 1024;
/// Per-pack cap (sum of all files).
pub const PACK_CAP: u64 = 4 * 1024 * 1024;
/// Most files in one pack.
pub const MAX_FILES: usize = 256;
/// Most components in a pack-relative name.
pub const MAX_COMPONENTS: usize = 3;

const ATTR_REPARSE: u32 = 0x400;

/// The files of one pack, keyed by pack-relative name with `/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackFiles {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl PackFiles {
    /// In-memory pack (the embedded synthetic packs, tests). Every name and
    /// size passes the same rules as a folder on disk.
    pub fn from_memory(files: &[(&str, &[u8])]) -> Result<PackFiles, PackErr> {
        let mut out = PackFiles::default();
        let mut total = 0u64;
        if files.len() > MAX_FILES {
            return err(Code::PackSize, "too many files");
        }
        for (name, data) in files {
            check_ref(name)?;
            check_layout(name)?;
            let n = data.len() as u64;
            if n > FILE_CAP {
                return err(Code::PackSize, format!("{name}: file over 256 KiB"));
            }
            total = total.checked_add(n).ok_or_else(|| PackErr::new(Code::PackSize, "pack size"))?;
            if total > PACK_CAP {
                return err(Code::PackSize, "pack over 4 MiB");
            }
            out.files.insert(name.to_string(), data.to_vec());
        }
        Ok(out)
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }
}

const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

/// One component: `^[a-z0-9][a-z0-9_-]{0,63}(\.toml)?$`, stem not a device
/// name (`con`, `prn`, `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`).
pub fn component_ok(c: &str) -> bool {
    let stem = c.strip_suffix(".toml").unwrap_or(c);
    let b = stem.as_bytes();
    let first = |x: u8| x.is_ascii_lowercase() || x.is_ascii_digit();
    let ok = (1..=64).contains(&b.len()) && first(b[0]) && b.iter().all(|&x| first(x) || x == b'_' || x == b'-');
    let low = stem.to_ascii_lowercase();
    let dev = DEVICES.contains(&low.as_str()) || ((low.starts_with("com") || low.starts_with("lpt")) && low.len() == 4 && low.as_bytes()[3].is_ascii_digit());
    ok && !dev
}

/// A pack-relative reference: `/` only, no `\`, `//`, leading `/`, drive or
/// ADS (`PACK_PATH`), no `.`/`..` (`PACK_PATH`), at most 3 components
/// (`PACK_PATH`), each component valid (`PACK_NAME`).
pub fn check_ref(r: &str) -> Result<(), PackErr> {
    if r.is_empty() || r.contains('\\') || r.contains("//") || r.starts_with('/') || r.ends_with('/') || r.contains(':') {
        return err(Code::PackPath, format!("{r}: not a pack-relative path"));
    }
    let comps: Vec<&str> = r.split('/').collect();
    if comps.iter().any(|c| *c == "." || *c == "..") {
        return err(Code::PackPath, format!("{r}: dot component"));
    }
    if comps.len() > MAX_COMPONENTS {
        return err(Code::PackPath, format!("{r}: more than {MAX_COMPONENTS} components"));
    }
    if let Some(c) = comps.iter().find(|c| !component_ok(c)) {
        return err(Code::PackName, format!("{c:?}: bad name"));
    }
    Ok(())
}

/// The allowed layout: `pack.toml`, `anchors.toml`, `license`, `paths/<name>.toml`.
fn check_layout(rel: &str) -> Result<(), PackErr> {
    let ok = matches!(rel, "pack.toml" | "anchors.toml" | "license") || rel.strip_prefix("paths/").is_some_and(|n| !n.contains('/') && n.ends_with(".toml"));
    if ok {
        Ok(())
    } else {
        err(Code::PackName, format!("{rel}: unexpected file"))
    }
}

fn final_path(h: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    String::from_utf16(&buf[..n]).ok()
}

fn handle_of(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}

fn read_err(e: ReadErr, rel: &str) -> PackErr {
    match e {
        ReadErr::Missing => PackErr::new(Code::PackMissing, rel),
        ReadErr::NotRegular => PackErr::new(Code::PackPath, format!("{rel}: not a plain file")),
        ReadErr::TooLarge => PackErr::new(Code::PackSize, rel),
        ReadErr::Io => PackErr::new(Code::PackIo, rel),
    }
}

/// List a pack folder: entries of the root and of `paths/`, names checked,
/// reparse points refused and never descended into.
fn list(root: &Path) -> Result<Vec<String>, PackErr> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let rd = std::fs::read_dir(&dir).map_err(|_| PackErr::new(Code::PackIo, "cannot list the pack folder"))?;
        for e in rd {
            let e = e.map_err(|_| PackErr::new(Code::PackIo, "cannot list the pack folder"))?;
            let name = e.file_name();
            let Some(name) = name.to_str() else { return err(Code::PackName, "non-UTF-8 name") };
            if !component_ok(name) {
                return err(Code::PackName, format!("{prefix}{name}: bad name"));
            }
            let m = e.metadata().map_err(|_| PackErr::new(Code::PackIo, name.to_string()))?;
            let rel = format!("{prefix}{name}");
            if m.file_attributes() & ATTR_REPARSE != 0 {
                return err(Code::PackPath, format!("{rel}: reparse point"));
            }
            if m.is_dir() {
                if rel != "paths" {
                    return err(Code::PackName, format!("{rel}: unexpected folder"));
                }
                if rel.split('/').count() >= MAX_COMPONENTS {
                    return err(Code::PackPath, format!("{rel}: too deep"));
                }
                stack.push((e.path(), format!("{rel}/")));
            } else {
                check_layout(&rel)?;
                out.push(rel);
            }
            if out.len() > MAX_FILES {
                return err(Code::PackSize, "too many files");
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Read a pack folder.
pub fn load_dir(root: &Path) -> Result<PackFiles, PackErr> {
    let rootf = fsread::open_dir_query(root).map_err(|e| read_err(e, "pack folder"))?;
    let root_final = final_path(handle_of(&rootf)).ok_or_else(|| PackErr::new(Code::PackIo, "pack folder final path"))?.to_lowercase();
    drop(rootf);
    let prefix = format!("{}\\", root_final.trim_end_matches('\\'));
    let names = list(root)?;
    let mut opened = Vec::new();
    let mut total = 0u64;
    for rel in names {
        let p = rel.split('/').fold(root.to_path_buf(), |a, c| a.join(c));
        let f = fsread::open_read_deny_write(&p).map_err(|e| read_err(e, &rel))?;
        let h = handle_of(&f);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(h, &mut info) }.map_err(|_| PackErr::new(Code::PackIo, rel.clone()))?;
        if info.dwFileAttributes & ATTR_REPARSE != 0 {
            return err(Code::PackPath, format!("{rel}: reparse point"));
        }
        if info.nNumberOfLinks != 1 {
            return err(Code::PackPath, format!("{rel}: more than one hard link"));
        }
        let fp = final_path(h).ok_or_else(|| PackErr::new(Code::PackIo, rel.clone()))?.to_lowercase();
        if !fp.starts_with(&prefix) {
            return err(Code::PackPath, format!("{rel}: resolves outside the pack folder"));
        }
        let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        if size > FILE_CAP {
            return err(Code::PackSize, format!("{rel}: file over 256 KiB"));
        }
        total = total.checked_add(size).ok_or_else(|| PackErr::new(Code::PackSize, "pack size"))?;
        if total > PACK_CAP {
            return err(Code::PackSize, "pack over 4 MiB");
        }
        opened.push((rel, f, size));
    }
    let mut out = PackFiles::default();
    for (rel, f, size) in opened {
        let mut buf = Vec::with_capacity(size as usize);
        (&f).take(FILE_CAP + 1).read_to_end(&mut buf).map_err(|_| PackErr::new(Code::PackIo, rel.clone()))?;
        if buf.len() as u64 != size {
            return err(Code::PackIo, format!("{rel}: size changed while reading"));
        }
        out.files.insert(rel, buf);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_refs() {
        for ok in ["pack.toml", "a", "a-b_c.toml", "com10.toml", "console.toml"] {
            assert!(component_ok(ok), "{ok}");
        }
        for bad in ["NUL.toml", "nul.toml", "com1.toml", "lpt9", "anchors.toml.", "anchors.toml ", "ANCHORS.toml", "ancho~1.toml", "", "-a", "a.txt", "a..toml"] {
            assert!(!component_ok(bad), "{bad}");
        }
        assert_eq!(check_ref("paths\\a.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("paths//a.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("/paths/a.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("c:/a.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("a.toml:x").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("../a.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("a/b/c/d.toml").unwrap_err().code, Code::PackPath);
        assert_eq!(check_ref("paths/NUL.toml").unwrap_err().code, Code::PackName);
        assert!(check_ref("paths/a.toml").is_ok());
    }
}
