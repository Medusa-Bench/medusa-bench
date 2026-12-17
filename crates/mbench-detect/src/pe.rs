// SPDX-License-Identifier: GPL-3.0-or-later
//! Hand-written, bounds-checked PE reader (constraint 8, SR7). Files are
//! never loaded or mapped: the headers and the resource section are read into
//! a `Vec`, every offset is checked, resource recursion is at most 3 levels and
//! VERSIONINFO at most 64 KiB.

use crate::fsread::{open_stream, ReadErr};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const VERSIONINFO_CAP: usize = 64 * 1024;
const HEADER_CAP: u64 = 64 * 1024;
const RSRC_CAP: u64 = 32 * 1024 * 1024;
const MAX_DIR_ENTRIES: usize = 4096;
const RT_VERSION: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeErr {
    Read(ReadErr),
    NotPe,
    Truncated,
    NoVersionInfo,
    TooLarge,
    Malformed,
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, PeErr> {
    b.get(o..o.checked_add(2).ok_or(PeErr::Truncated)?)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(PeErr::Truncated)
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, PeErr> {
    b.get(o..o.checked_add(4).ok_or(PeErr::Truncated)?)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(PeErr::Truncated)
}

#[derive(Debug, Clone, Copy)]
struct Section {
    va: u32,
    vsize: u32,
    raw_size: u32,
    raw_ptr: u32,
}

struct Headers {
    sections: Vec<Section>,
    dirs: Vec<(u32, u32)>,
}

fn parse_headers(b: &[u8]) -> Result<Headers, PeErr> {
    if b.get(0..2) != Some(b"MZ") {
        return Err(PeErr::NotPe);
    }
    let lfanew = u32_at(b, 0x3c)? as usize;
    if b.get(lfanew..lfanew.checked_add(4).ok_or(PeErr::Malformed)?) != Some(b"PE\0\0") {
        return Err(PeErr::NotPe);
    }
    let coff = lfanew + 4;
    let nsec = u16_at(b, coff + 2)? as usize;
    let size_opt = u16_at(b, coff + 16)? as usize;
    let opt = coff + 20;
    let (n_dirs_off, dd) = match u16_at(b, opt)? {
        0x10b => (opt + 92, opt + 96),
        0x20b => (opt + 108, opt + 112),
        _ => return Err(PeErr::Malformed),
    };
    let n_dirs = (u32_at(b, n_dirs_off)? as usize).min(16);
    let mut dirs = Vec::with_capacity(n_dirs);
    for i in 0..n_dirs {
        dirs.push((u32_at(b, dd + 8 * i)?, u32_at(b, dd + 8 * i + 4)?));
    }
    if nsec > 96 {
        return Err(PeErr::Malformed);
    }
    let st = opt + size_opt;
    let mut sections = Vec::with_capacity(nsec);
    for i in 0..nsec {
        let s = st + 40 * i;
        sections.push(Section {
            vsize: u32_at(b, s + 8)?,
            va: u32_at(b, s + 12)?,
            raw_size: u32_at(b, s + 16)?,
            raw_ptr: u32_at(b, s + 20)?,
        });
    }
    Ok(Headers { sections, dirs })
}

fn section_of(h: &Headers, rva: u32) -> Option<Section> {
    h.sections.iter().copied().find(|s| {
        let span = s.vsize.max(s.raw_size) as u64;
        (rva as u64) >= s.va as u64 && (rva as u64) < s.va as u64 + span
    })
}

/// Resolve the VERSIONINFO data slice from a resource section buffer.
fn find_version(rs: &[u8], dir_base: usize, sec_va: u32) -> Result<&[u8], PeErr> {
    // Level 0: type, level 1: name, level 2: language. Never deeper (SR7).
    let mut dir = dir_base;
    for level in 0..3 {
        let named = u16_at(rs, dir + 12)? as usize;
        let ids = u16_at(rs, dir + 14)? as usize;
        let n = named + ids;
        if n == 0 || n > MAX_DIR_ENTRIES {
            return Err(PeErr::NoVersionInfo);
        }
        let mut pick = None;
        for i in 0..n {
            let e = dir + 16 + 8 * i;
            let name = u32_at(rs, e)?;
            let data = u32_at(rs, e + 4)?;
            match level {
                0 if name == RT_VERSION => {
                    pick = Some(data);
                    break;
                }
                0 => {}
                1 => {
                    pick = Some(data);
                    break;
                }
                _ => {
                    if pick.is_none() || name == 0x409 {
                        pick = Some(data);
                    }
                    if name == 0x409 {
                        break;
                    }
                }
            }
        }
        let data = pick.ok_or(PeErr::NoVersionInfo)?;
        let is_dir = data & 0x8000_0000 != 0;
        let off = dir_base.checked_add((data & 0x7fff_ffff) as usize).ok_or(PeErr::Malformed)?;
        if level < 2 {
            if !is_dir {
                return Err(PeErr::Malformed);
            }
            dir = off;
        } else {
            if is_dir {
                // A directory where a data entry must be: a loop or a malformed tree.
                return Err(PeErr::Malformed);
            }
            let rva = u32_at(rs, off)?;
            let size = u32_at(rs, off + 4)? as usize;
            if size > VERSIONINFO_CAP {
                return Err(PeErr::TooLarge);
            }
            let start = rva.checked_sub(sec_va).ok_or(PeErr::Malformed)? as usize;
            let end = start.checked_add(size).ok_or(PeErr::Malformed)?;
            return rs.get(start..end).ok_or(PeErr::Truncated);
        }
    }
    Err(PeErr::NoVersionInfo)
}

fn align4(x: usize) -> usize {
    (x + 3) & !3
}

fn utf16z(b: &[u8], o: usize, end: usize) -> Result<(String, usize), PeErr> {
    let mut u = Vec::new();
    let mut p = o;
    loop {
        if p + 2 > end {
            return Err(PeErr::Truncated);
        }
        let c = u16_at(b, p)?;
        p += 2;
        if c == 0 {
            break;
        }
        u.push(c);
        if u.len() > 512 {
            return Err(PeErr::Malformed);
        }
    }
    Ok((String::from_utf16_lossy(&u), p))
}

/// Walk a VS_VERSIONINFO block; collect StringFileInfo strings.
fn walk(b: &[u8], off: usize, limit: usize, depth: u32, in_sfi: bool, out: &mut Vec<(String, String)>) -> Result<usize, PeErr> {
    if depth > 4 {
        return Err(PeErr::Malformed);
    }
    let len = u16_at(b, off)? as usize;
    let vlen = u16_at(b, off + 2)? as usize;
    let typ = u16_at(b, off + 4)?;
    let end = off.checked_add(len).ok_or(PeErr::Malformed)?;
    if len < 6 || end > limit {
        return Err(PeErr::Truncated);
    }
    let (key, after_key) = utf16z(b, off + 6, end)?;
    let voff = align4(after_key);
    let vbytes = if typ == 1 { vlen * 2 } else { vlen };
    if depth == 3 && in_sfi {
        // A String entry: the value is UTF-16 text.
        let (val, _) = if vlen == 0 { (String::new(), voff) } else { utf16z(b, voff, end.min(voff + vbytes + 2))? };
        out.push((key, val));
        return Ok(end);
    }
    let mut child = align4(voff + vbytes);
    let sfi = in_sfi || (depth == 1 && key == "StringFileInfo");
    if depth == 1 && !sfi {
        return Ok(end); // VarFileInfo
    }
    while child + 6 <= end {
        let next = walk(b, child, end, depth + 1, sfi, out)?;
        if next <= child {
            return Err(PeErr::Malformed);
        }
        child = align4(next);
    }
    Ok(end)
}

/// Parse VERSIONINFO bytes into (key, value) strings.
pub fn parse_versioninfo(v: &[u8]) -> Result<Vec<(String, String)>, PeErr> {
    let mut out = Vec::new();
    walk(v, 0, v.len(), 0, false, &mut out)?;
    Ok(out)
}

/// Read VERSIONINFO strings from a PE file on disk, without loading it.
pub fn version_strings(p: &Path) -> Result<Vec<(String, String)>, PeErr> {
    let (mut f, len) = open_stream(p).map_err(PeErr::Read)?;
    let mut hdr = Vec::new();
    (&mut f).take(HEADER_CAP.min(len)).read_to_end(&mut hdr).map_err(|_| PeErr::Read(ReadErr::Io))?;
    let h = parse_headers(&hdr)?;
    let (rsrc_rva, _) = *h.dirs.get(2).ok_or(PeErr::NoVersionInfo)?;
    if rsrc_rva == 0 {
        return Err(PeErr::NoVersionInfo);
    }
    let s = section_of(&h, rsrc_rva).ok_or(PeErr::Malformed)?;
    let size = s.raw_size as u64;
    if size > RSRC_CAP {
        return Err(PeErr::TooLarge);
    }
    if s.raw_ptr as u64 + size > len {
        return Err(PeErr::Truncated);
    }
    f.seek(SeekFrom::Start(s.raw_ptr as u64)).map_err(|_| PeErr::Read(ReadErr::Io))?;
    let mut rs = Vec::with_capacity(size as usize);
    f.take(size).read_to_end(&mut rs).map_err(|_| PeErr::Read(ReadErr::Io))?;
    if (rs.len() as u64) < size {
        return Err(PeErr::Truncated);
    }
    let dir_base = (rsrc_rva - s.va) as usize;
    let v = find_version(&rs, dir_base, s.va)?;
    parse_versioninfo(v)
}

/// File offset of `rva` (checked arithmetic: a hostile header cannot overflow).
fn rva_off(h: &Headers, rva: u32) -> Result<usize, PeErr> {
    let s = section_of(h, rva).ok_or(PeErr::Malformed)?;
    let off = (rva as u64) - (s.va as u64) + (s.raw_ptr as u64);
    usize::try_from(off).map_err(|_| PeErr::Malformed)
}

/// NUL-terminated ASCII name of at most `max` bytes at file offset `o`.
fn cstr_at(b: &[u8], o: usize, max: usize) -> Result<String, PeErr> {
    let tail = b.get(o..).ok_or(PeErr::Truncated)?;
    let n = tail.iter().take(max).position(|&c| c == 0).ok_or(PeErr::Malformed)?;
    Ok(String::from_utf8_lossy(&tail[..n]).into_owned())
}

/// Import descriptor tables: (directory index, descriptor size, name field offset).
const IMPORT_TABLE: (usize, usize, usize) = (1, 20, 12);
const DELAY_IMPORT_TABLE: (usize, usize, usize) = (13, 32, 4);

/// DLL names of one import descriptor table (at most 1024 descriptors).
fn table_dlls(b: &[u8], h: &Headers, (idx, desc, name_at): (usize, usize, usize)) -> Result<Vec<String>, PeErr> {
    let mut out = Vec::new();
    let Some(&(rva, _)) = h.dirs.get(idx) else { return Ok(out) };
    if rva == 0 {
        return Ok(out);
    }
    let mut d = rva_off(h, rva)?;
    for _ in 0..1024 {
        let name_rva = u32_at(b, d.checked_add(name_at).ok_or(PeErr::Malformed)?)?;
        if name_rva == 0 {
            break;
        }
        out.push(cstr_at(b, rva_off(h, name_rva)?, 260)?);
        d = d.checked_add(desc).ok_or(PeErr::Malformed)?;
    }
    Ok(out)
}

/// DLL names in the import and delay-import tables of a PE image held in
/// memory (used by the import-table tests, A#7 / A#11 / A#21).
pub fn import_dlls(b: &[u8]) -> Result<Vec<String>, PeErr> {
    let h = parse_headers(b)?;
    let mut out = table_dlls(b, &h, IMPORT_TABLE)?;
    out.extend(table_dlls(b, &h, DELAY_IMPORT_TABLE)?);
    Ok(out)
}

/// S6a: DLL names in the static import table only.
pub fn static_import_dlls(b: &[u8]) -> Result<Vec<String>, PeErr> {
    let h = parse_headers(b)?;
    table_dlls(b, &h, IMPORT_TABLE)
}

/// S6a (R1-18): DLL names in the delay-import table only (empty when the
/// directory is absent).
pub fn delay_import_dlls(b: &[u8]) -> Result<Vec<String>, PeErr> {
    let h = parse_headers(b)?;
    table_dlls(b, &h, DELAY_IMPORT_TABLE)
}

/// S6a: the largest export name table [`export_names`] reads.
pub const MAX_EXPORT_NAMES: usize = 16_384;

/// S6a (§4): the names in the export directory of a PE image held in memory,
/// in table order. An image without an export directory gives an empty list.
/// At most [`MAX_EXPORT_NAMES`] names of at most 512 bytes each.
pub fn export_names(b: &[u8]) -> Result<Vec<String>, PeErr> {
    let h = parse_headers(b)?;
    let Some(&(rva, _)) = h.dirs.first() else { return Ok(Vec::new()) };
    if rva == 0 {
        return Ok(Vec::new());
    }
    let d = rva_off(&h, rva)?;
    let n = u32_at(b, d.checked_add(24).ok_or(PeErr::Malformed)?)? as usize;
    if n > MAX_EXPORT_NAMES {
        return Err(PeErr::TooLarge);
    }
    let names_rva = u32_at(b, d.checked_add(32).ok_or(PeErr::Malformed)?)?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let arr = rva_off(&h, names_rva)?;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let at = arr.checked_add(4 * i).ok_or(PeErr::Malformed)?;
        out.push(cstr_at(b, rva_off(&h, u32_at(b, at)?)?, 512)?);
    }
    Ok(out)
}

/// S6a: COFF / optional-header facts of a PE image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageFacts {
    /// `IMAGE_FILE_HEADER.Machine` (0x8664 = AMD64).
    pub machine: u16,
    /// `IMAGE_FILE_HEADER.Characteristics` (0x2000 = IMAGE_FILE_DLL).
    pub characteristics: u16,
    /// Optional-header magic (0x20b = PE32+).
    pub magic: u16,
    /// `IMAGE_FILE_HEADER.TimeDateStamp`.
    pub time_date_stamp: u32,
}

pub const MACHINE_AMD64: u16 = 0x8664;
pub const MAGIC_PE32_PLUS: u16 = 0x20b;
pub const IMAGE_FILE_DLL: u16 = 0x2000;

/// S6a: machine, characteristics, magic and TimeDateStamp of a PE image held
/// in memory (only the headers are needed).
pub fn image_facts(b: &[u8]) -> Result<ImageFacts, PeErr> {
    parse_headers(b)?;
    let coff = u32_at(b, 0x3c)? as usize + 4;
    Ok(ImageFacts { machine: u16_at(b, coff)?, characteristics: u16_at(b, coff + 18)?, magic: u16_at(b, coff + 20)?, time_date_stamp: u32_at(b, coff + 4)? })
}

/// S6a (`vh state`): [`image_facts`] of a PE file on disk, from its first
/// 64 KiB only (never loaded, never mapped).
pub fn image_facts_file(p: &Path) -> Result<ImageFacts, PeErr> {
    let (f, len) = open_stream(p).map_err(PeErr::Read)?;
    let mut hdr = Vec::new();
    f.take(HEADER_CAP.min(len)).read_to_end(&mut hdr).map_err(|_| PeErr::Read(ReadErr::Io))?;
    image_facts(&hdr)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PE32+ header with one section `.x` (va 0x1000, raw 0x200) holding `sec`.
    fn image(dirs: &[(usize, u32)], sec: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        let coff = 0x44;
        b[coff..coff + 2].copy_from_slice(&MACHINE_AMD64.to_le_bytes());
        b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        b[coff + 4..coff + 8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        b[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
        b[coff + 18..coff + 20].copy_from_slice(&(IMAGE_FILE_DLL | 0x22).to_le_bytes());
        let opt = coff + 20;
        b[opt..opt + 2].copy_from_slice(&MAGIC_PE32_PLUS.to_le_bytes());
        b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        for &(i, rva) in dirs {
            b[opt + 112 + 8 * i..opt + 116 + 8 * i].copy_from_slice(&rva.to_le_bytes());
        }
        let sh = opt + 240;
        let len = sec.len().max(0x200) as u32;
        b[sh..sh + 2].copy_from_slice(b".x");
        b[sh + 8..sh + 12].copy_from_slice(&len.to_le_bytes());
        b[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        b[sh + 16..sh + 20].copy_from_slice(&len.to_le_bytes());
        b[sh + 20..sh + 24].copy_from_slice(&0x200u32.to_le_bytes());
        b.extend_from_slice(sec);
        b.resize(0x200 + len as usize, 0);
        b
    }

    fn put32(v: &mut [u8], o: usize, x: u32) {
        v[o..o + 4].copy_from_slice(&x.to_le_bytes());
    }

    #[test]
    fn facts_of_a_pe32_plus_dll() {
        let f = image_facts(&image(&[], &[])).unwrap();
        assert_eq!(f, ImageFacts { machine: MACHINE_AMD64, characteristics: IMAGE_FILE_DLL | 0x22, magic: MAGIC_PE32_PLUS, time_date_stamp: 0x1234_5678 });
        assert_eq!(image_facts(b"MZ"), Err(PeErr::Truncated));
        assert_eq!(image_facts(b"XX"), Err(PeErr::NotPe));
    }

    #[test]
    fn exports_read_and_bounded() {
        // Export directory at 0x1000; name pointer array at 0x1040; names at 0x1080.
        let mut s = vec![0u8; 0x200];
        put32(&mut s, 24, 2);
        put32(&mut s, 32, 0x1040);
        put32(&mut s, 0x40, 0x1080);
        put32(&mut s, 0x44, 0x1090);
        s[0x80..0x84].copy_from_slice(b"one\0");
        s[0x90..0x94].copy_from_slice(b"two\0");
        let img = image(&[(0, 0x1000)], &s);
        assert_eq!(export_names(&img).unwrap(), ["one", "two"]);
        // No export directory: empty.
        assert!(export_names(&image(&[], &s)).unwrap().is_empty());
        // A name RVA outside every section: malformed, no panic.
        let mut bad = s.clone();
        put32(&mut bad, 0x44, 0xFFFF_FFF0);
        assert_eq!(export_names(&image(&[(0, 0x1000)], &bad)), Err(PeErr::Malformed));
        // A huge name count is refused before anything is read.
        let mut huge = s.clone();
        put32(&mut huge, 24, u32::MAX);
        assert_eq!(export_names(&image(&[(0, 0x1000)], &huge)), Err(PeErr::TooLarge));
        // An unterminated name: malformed.
        let mut unterminated = s;
        for x in &mut unterminated[0x90..] {
            *x = b'a';
        }
        assert_eq!(export_names(&image(&[(0, 0x1000)], &unterminated)), Err(PeErr::Malformed));
    }

    #[test]
    fn static_and_delay_imports_are_separate() {
        // Import descriptors at 0x1000 (one + terminator), delay descriptors at 0x1040.
        let mut s = vec![0u8; 0x200];
        put32(&mut s, 12, 0x1100);
        put32(&mut s, 0x40 + 4, 0x1110);
        s[0x100..0x10d].copy_from_slice(b"kernel32.dll\0");
        s[0x110..0x11b].copy_from_slice(b"winhttp.dl\0");
        let img = image(&[(1, 0x1000), (13, 0x1040)], &s);
        assert_eq!(static_import_dlls(&img).unwrap(), ["kernel32.dll"]);
        assert_eq!(delay_import_dlls(&img).unwrap(), ["winhttp.dl"]);
        assert_eq!(import_dlls(&img).unwrap(), ["kernel32.dll", "winhttp.dl"]);
        assert!(delay_import_dlls(&image(&[(1, 0x1000)], &s)).unwrap().is_empty());
        // A section whose raw pointer would overflow: malformed, no panic.
        let mut img2 = image(&[(1, 0x1000)], &s);
        let sh = 0x44 + 20 + 240;
        img2[sh + 20..sh + 24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(static_import_dlls(&img2).is_err());
    }
}
