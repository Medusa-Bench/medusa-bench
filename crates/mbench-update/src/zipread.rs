// SPDX-License-Identifier: GPL-3.0-or-later
//! A small, strict reader for the release zip (the layout `make-release.ps1`
//! writes with .NET's ZipArchive: one `MedusaBench/` top folder, stored or
//! deflated entries). It reads from memory only and writes nothing.
//!
//! Requirement 4: every entry is checked against the signed file list before
//! a single file is extracted: only `MedusaBench/<listed path>` (plus empty
//! folder entries that lead to listed files) may appear; no absolute path,
//! drive, `..`, backslash, alternate data stream name, device name or link;
//! no case-insensitive duplicate; no encryption, ZIP64 or other compression
//! method; every listed file exactly once with exactly its listed size. The
//! extracted bytes are then checked against the listed SHA-256 by the caller.

use crate::manifest::{self, Manifest};
use crate::Refusal;
use std::collections::HashSet;
use std::ops::Range;

/// Most entries a release zip may hold (files plus folder entries).
pub const ENTRIES_MAX: usize = 20_000;

/// One validated file entry: its relative path (inside `MedusaBench/`), the
/// compression method (0 stored, 8 deflate), the compressed data range and
/// the exact uncompressed size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub rel: String,
    pub method: u16,
    pub data: Range<usize>,
    pub size: u64,
}

fn bad<T>(what: &str) -> Result<T, Refusal> {
    Err(Refusal::new("UPDATE_ZIP_INVALID", format!("The update zip is not a valid release ({what}), so nothing was extracted.")))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
/// Unix mode bits in the high 16 bits of the external attributes.
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;
const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;
/// FILE_ATTRIBUTE_REPARSE_POINT in the low byte(s) of the DOS attributes.
const DOS_REPARSE: u32 = 0x400;

fn find_eocd(z: &[u8]) -> Option<usize> {
    if z.len() < 22 {
        return None;
    }
    let lowest = z.len().saturating_sub(22 + 0xFFFF);
    let mut i = z.len() - 22;
    loop {
        if u32_at(z, i) == Some(EOCD_SIG) {
            let comment = u16_at(z, i + 20)? as usize;
            // The record must end exactly at the end of the file.
            if i + 22 + comment == z.len() {
                return Some(i);
            }
        }
        if i == lowest {
            return None;
        }
        i -= 1;
    }
}

/// Validate the whole zip against the signed list; one [`Entry`] per listed
/// file (in central directory order). Nothing is inflated or written.
pub fn plan(z: &[u8], m: &Manifest) -> Result<Vec<Entry>, Refusal> {
    let Some(eocd) = find_eocd(z) else { return bad("no end record") };
    if eocd >= 20 && u32_at(z, eocd - 20) == Some(ZIP64_LOCATOR_SIG) {
        return bad("ZIP64 is not used by releases");
    }
    let (disk, cd_disk) = (u16_at(z, eocd + 4).unwrap_or(1), u16_at(z, eocd + 6).unwrap_or(1));
    let (n_disk, n_total) = (u16_at(z, eocd + 8).unwrap_or(0) as usize, u16_at(z, eocd + 10).unwrap_or(1) as usize);
    let cd_size = u32_at(z, eocd + 12).unwrap_or(u32::MAX) as usize;
    let cd_off = u32_at(z, eocd + 16).unwrap_or(u32::MAX) as usize;
    if disk != 0 || cd_disk != 0 || n_disk != n_total {
        return bad("split archive");
    }
    if n_total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_off == 0xFFFF_FFFF {
        return bad("ZIP64 is not used by releases");
    }
    if n_total == 0 || n_total > ENTRIES_MAX {
        return bad("entry count");
    }
    if cd_off.checked_add(cd_size) != Some(eocd) {
        return bad("central directory position");
    }
    let root = format!("{}/", manifest::ROOT);
    // Folders implied by the listed files (lower case), e.g. "app", "app/packs".
    let mut implied: HashSet<String> = HashSet::new();
    for f in &m.files {
        let lower = f.path.to_ascii_lowercase();
        let mut acc = String::new();
        let parts: Vec<&str> = lower.split('/').collect();
        for p in &parts[..parts.len() - 1] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(p);
            implied.insert(acc.clone());
        }
    }
    let mut names_seen: HashSet<String> = HashSet::new();
    let mut entries = Vec::new();
    let mut found: HashSet<String> = HashSet::new();
    let mut p = cd_off;
    for _ in 0..n_total {
        if u32_at(z, p) != Some(CD_SIG) {
            return bad("central directory record");
        }
        let made_by = u16_at(z, p + 4).unwrap_or(0);
        let flags = u16_at(z, p + 8).unwrap_or(0);
        let method = u16_at(z, p + 10).unwrap_or(0xFFFF);
        let csize = u32_at(z, p + 20).unwrap_or(u32::MAX) as u64;
        let usize_ = u32_at(z, p + 24).unwrap_or(u32::MAX) as u64;
        let nlen = u16_at(z, p + 28).unwrap_or(0) as usize;
        let elen = u16_at(z, p + 30).unwrap_or(0) as usize;
        let clen = u16_at(z, p + 32).unwrap_or(0) as usize;
        let disk_start = u16_at(z, p + 34).unwrap_or(1);
        let ext_attr = u32_at(z, p + 38).unwrap_or(0);
        let local = u32_at(z, p + 42).unwrap_or(u32::MAX) as usize;
        let Some(name_bytes) = z.get(p + 46..p + 46 + nlen) else { return bad("central directory record") };
        let next = p + 46 + nlen + elen + clen;
        if next > eocd {
            return bad("central directory record");
        }
        if flags & 0x0001 != 0 || flags & 0x0040 != 0 || flags & 0x2000 != 0 {
            return bad("encrypted entry");
        }
        if disk_start != 0 {
            return bad("split archive");
        }
        if csize == 0xFFFF_FFFF || usize_ == 0xFFFF_FFFF || local == 0xFFFF_FFFF {
            return bad("ZIP64 is not used by releases");
        }
        // Names: printable ASCII only (no UTF-8 tricks), forward slashes.
        if name_bytes.is_empty() || !name_bytes.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return bad("entry name");
        }
        let name = std::str::from_utf8(name_bytes).unwrap_or("");
        // Links: a Unix symlink mode, or a Windows reparse-point attribute.
        let host = made_by >> 8;
        let unix_mode = ext_attr >> 16;
        if host == 3 && unix_mode & S_IFMT == S_IFLNK {
            return bad("link entry");
        }
        if ext_attr & DOS_REPARSE != 0 {
            return bad("link entry");
        }
        if !names_seen.insert(name.trim_end_matches('/').to_ascii_lowercase()) {
            return bad("duplicate entry name");
        }
        let Some(rel) = name.strip_prefix(&root) else { return bad("entry outside the release folder") };
        if let Some(dir) = rel.strip_suffix('/') {
            // A folder entry: only one that leads to listed files, empty.
            if !(dir.is_empty() || implied.contains(&dir.to_ascii_lowercase())) || usize_ != 0 || csize > 2 || (host == 3 && unix_mode != 0 && unix_mode & S_IFMT != S_IFDIR) {
                return bad("unexpected folder entry");
            }
            p = next;
            continue;
        }
        if host == 3 && unix_mode != 0 && unix_mode & S_IFMT != S_IFREG {
            return bad("special file entry");
        }
        if !manifest::valid_rel_path(rel) {
            return bad("entry path");
        }
        let Some(want) = m.file(rel) else { return bad("a file that is not in the signed list") };
        if want.path != rel {
            return bad("entry name case differs from the signed list");
        }
        if usize_ != want.size {
            return bad("entry size differs from the signed list");
        }
        match method {
            0 if csize == usize_ => {}
            8 => {}
            0 => return bad("stored entry size"),
            _ => return bad("compression method"),
        }
        // Local header: same name, data inside the file and before the central directory.
        if u32_at(z, local) != Some(LOCAL_SIG) {
            return bad("local header");
        }
        let lnlen = u16_at(z, local + 26).unwrap_or(0) as usize;
        let lelen = u16_at(z, local + 28).unwrap_or(0) as usize;
        if z.get(local + 30..local + 30 + lnlen) != Some(name_bytes) {
            return bad("local header name");
        }
        let start = local + 30 + lnlen + lelen;
        let Some(end) = start.checked_add(csize as usize) else { return bad("entry data") };
        if end > cd_off {
            return bad("entry data");
        }
        found.insert(rel.to_ascii_lowercase());
        entries.push(Entry { rel: rel.to_string(), method, data: start..end, size: usize_ });
        p = next;
    }
    if p != eocd {
        return bad("central directory size");
    }
    if found.len() != m.files.len() {
        return bad("a signed file is missing from the zip");
    }
    Ok(entries)
}

/// The uncompressed bytes of one planned entry, at most its listed size.
pub fn inflate(z: &[u8], e: &Entry) -> Result<Vec<u8>, Refusal> {
    let Some(data) = z.get(e.data.clone()) else { return bad("entry data") };
    let out = match e.method {
        0 => data.to_vec(),
        8 => match miniz_oxide::inflate::decompress_to_vec_with_limit(data, e.size as usize) {
            Ok(v) => v,
            Err(_) => return bad("compressed data"),
        },
        _ => return bad("compression method"),
    };
    if out.len() as u64 != e.size {
        return bad("entry size after extraction");
    }
    Ok(out)
}

/// Test-only zip writer (in memory): stored or deflated entries with any
/// name, made-by host and external attributes, so the reader's refusals can
/// be exercised.
#[cfg(any(test, feature = "testkit"))]
pub mod testzip {
    pub struct Spec {
        pub name: String,
        pub data: Vec<u8>,
        pub deflate: bool,
        pub made_by: u16,
        pub ext_attr: u32,
        pub flags: u16,
        pub method_override: Option<u16>,
    }

    impl Spec {
        pub fn file(name: &str, data: &[u8]) -> Spec {
            Spec { name: name.to_string(), data: data.to_vec(), deflate: true, made_by: 20, ext_attr: 0, flags: 0, method_override: None }
        }
    }

    fn crc32(b: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &x in b {
            c ^= u32::from(x);
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    pub fn build(specs: &[Spec]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for s in specs {
            let comp = if s.deflate { miniz_oxide::deflate::compress_to_vec(&s.data, 6) } else { s.data.clone() };
            let method: u16 = s.method_override.unwrap_or(if s.deflate { 8 } else { 0 });
            let off = out.len() as u32;
            let crc = crc32(&s.data);
            let n = s.name.as_bytes();
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&s.flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0, 0, 0x21, 0]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(s.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(n.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(n);
            out.extend_from_slice(&comp);
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&s.made_by.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&s.flags.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&[0, 0, 0x21, 0]);
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(s.data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(n.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&s.ext_attr.to_le_bytes());
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(n);
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
        out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testzip::{build, Spec};
    use super::*;
    use crate::manifest::{FileEntry, Manifest, ZipRef};

    fn files() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("MedusaBench.exe", b"MZ launcher".to_vec()),
            ("README.txt", b"readme\r\n".to_vec()),
            ("app/mbench.exe", b"MZ runner".to_vec()),
            ("app/mbench-fetch.exe", b"MZ helper".to_vec()),
            ("app/packs/a.toml", vec![b'x'; 5000]),
            ("app/empty.txt", Vec::new()),
        ]
    }

    fn manifest_for(fs: &[(&str, Vec<u8>)]) -> Manifest {
        Manifest {
            sequence: 1,
            version: "0.1.2".into(),
            build_tag: "v0.1.2".into(),
            published_at: "2026-12-20T12:00:00Z".into(),
            summary: None,
            notes_url: None,
            zip: ZipRef { url: String::new(), size: 1, sha256: [0; 32] },
            files: fs.iter().map(|(p, d)| FileEntry { path: p.to_string(), size: d.len() as u64, sha256: crate::sha256(d) }).collect(),
        }
    }

    fn specs(fs: &[(&str, Vec<u8>)]) -> Vec<Spec> {
        fs.iter().map(|(p, d)| Spec::file(&format!("MedusaBench/{p}"), d)).collect()
    }

    fn code_of(z: &[u8], m: &Manifest) -> String {
        match plan(z, m) {
            Ok(_) => "OK".into(),
            Err(e) => e.text,
        }
    }

    #[test]
    fn a_good_zip_plans_and_inflates_every_listed_file() {
        let fs = files();
        let m = manifest_for(&fs);
        let mut sp = specs(&fs);
        sp[1].deflate = false;
        sp.insert(0, Spec { data: Vec::new(), deflate: false, ..Spec::file("MedusaBench/app/", b"") });
        let z = build(&sp);
        let plan = plan(&z, &m).unwrap();
        assert_eq!(plan.len(), fs.len());
        for e in &plan {
            let want = &fs.iter().find(|(p, _)| *p == e.rel).unwrap().1;
            assert_eq!(&inflate(&z, e).unwrap(), want, "{}", e.rel);
        }
    }

    #[test]
    fn every_entry_refusal() {
        let fs = files();
        let m = manifest_for(&fs);
        let refused = |mutate: &dyn Fn(&mut Vec<Spec>), needle: &str| {
            let mut sp = specs(&fs);
            mutate(&mut sp);
            let got = code_of(&build(&sp), &m);
            assert!(got.contains(needle), "wanted {needle:?}, got {got:?}");
        };
        // A file not in the signed list (outside the list is never extracted).
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/extra.dll", b"MZ")), "not in the signed list");
        // Path traversal, absolute paths, drive letters, backslashes, ADS names.
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/../evil.exe", b"MZ")), "entry path");
        refused(&|sp| sp.push(Spec::file("MedusaBench/../evil.exe", b"MZ")), "entry path");
        refused(&|sp| sp.push(Spec::file("/MedusaBench/app/x", b"MZ")), "outside the release folder");
        refused(&|sp| sp.push(Spec::file("C:/Windows/evil.exe", b"MZ")), "outside the release folder");
        refused(&|sp| sp.push(Spec::file("MedusaBench\\app\\x.exe", b"MZ")), "outside the release folder");
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/mbench.exe:evil", b"MZ")), "entry path");
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/NUL", b"MZ")), "entry path");
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/\u{7f}x", b"MZ")), "entry name");
        refused(&|sp| sp.push(Spec::file("Other/app/x", b"MZ")), "outside the release folder");
        // Links: a Unix symlink entry and a Windows reparse-point attribute.
        refused(&|sp| sp[2] = Spec { made_by: 0x0314, ext_attr: (S_IFLNK | 0o777) << 16, ..Spec::file("MedusaBench/app/mbench.exe", b"MZ runner") }, "link entry");
        refused(&|sp| sp[2] = Spec { ext_attr: 0x400 | 0x20, ..Spec::file("MedusaBench/app/mbench.exe", b"MZ runner") }, "link entry");
        refused(&|sp| sp[2] = Spec { made_by: 0x0314, ext_attr: (0o010000 | 0o644) << 16, ..Spec::file("MedusaBench/app/mbench.exe", b"MZ runner") }, "special file entry");
        // Case-insensitive duplicates (same file twice, differing case).
        refused(&|sp| sp.push(Spec::file("MedusaBench/APP/MBENCH.EXE", b"MZ runner")), "duplicate entry name");
        refused(&|sp| sp.push(Spec::file("MedusaBench/app/mbench.exe", b"MZ runner")), "duplicate entry name");
        // Name case differs from the list (Windows would merge them).
        refused(&|sp| sp[2] = Spec::file("MedusaBench/app/MBENCH.exe", b"MZ runner"), "case differs");
        // Sizes: a different size than listed, and a stored entry whose sizes disagree.
        refused(&|sp| sp[4] = Spec::file("MedusaBench/app/packs/a.toml", &[b'x'; 5001]), "size differs");
        // A missing listed file.
        refused(&|sp| { sp.remove(3); }, "missing from the zip");
        // Encryption and unknown compression methods.
        refused(&|sp| sp[1].flags = 1, "encrypted");
        refused(&|sp| sp[1].method_override = Some(14), "compression method");
        // An unexpected folder entry and a folder entry with content.
        refused(&|sp| sp.push(Spec { deflate: false, ..Spec::file("MedusaBench/app/other/", b"") }), "unexpected folder entry");
        refused(&|sp| sp.push(Spec { deflate: false, ..Spec::file("MedusaBench/app/packs/", b"xyz") }), "unexpected folder entry");
        // Size caps: a manifest-listed size is the cap for inflation.
        let mut sp = specs(&fs);
        sp[4] = Spec::file("MedusaBench/app/packs/a.toml", &[b'y'; 5000]);
        let z = build(&sp);
        let e = plan(&z, &m).unwrap().into_iter().find(|e| e.rel == "app/packs/a.toml").unwrap();
        // Same size, other bytes: the plan passes, the caller's SHA-256 check refuses (stage.rs).
        assert_ne!(crate::sha256(&inflate(&z, &e).unwrap()), m.file("app/packs/a.toml").unwrap().sha256);
    }

    #[test]
    fn structure_refusals() {
        let fs = files();
        let m = manifest_for(&fs);
        let z = build(&specs(&fs));
        assert!(code_of(&z[..z.len() - 1], &m).contains("no end record"));
        assert!(code_of(&[], &m).contains("no end record"));
        let mut cut = z.clone();
        let n = cut.len();
        cut[n - 6] ^= 0x01; // central directory offset
        assert_ne!(code_of(&cut, &m), "OK");
        let mut z64 = z.clone();
        let n = z64.len();
        z64[n - 6..n - 2].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(code_of(&z64, &m).contains("ZIP64"));
        // A bomb: a deflate stream that inflates past the listed size is cut at the limit and refused.
        let big = vec![0u8; 1 << 20];
        let mut fs2 = files();
        fs2[4] = ("app/packs/a.toml", vec![0u8; 100]);
        let m2 = manifest_for(&fs2);
        let comp = miniz_oxide::deflate::compress_to_vec(&big, 6);
        let e = Entry { rel: "app/packs/a.toml".into(), method: 8, data: 0..comp.len(), size: 100 };
        assert!(inflate(&comp, &e).is_err());
        assert!(m2.file("app/packs/a.toml").is_some());
    }
}
