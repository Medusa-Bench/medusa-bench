// SPDX-License-Identifier: GPL-3.0-or-later
//! S6a test helpers: a synthetic PE fixture builder (exports, static and
//! delay imports, machine, magic, characteristics, TimeDateStamp) and fake
//! larp package / mods trees for `vh verify` and `vh state`. Everything is
//! written under a test temp dir.

use std::path::{Path, PathBuf};

/// What [`pe_image`] builds. The default is an AMD64 PE32+ DLL with no
/// exports and no imports.
#[derive(Debug, Clone)]
pub struct PeSpec<'a> {
    pub machine: u16,
    /// 0x20b = PE32+, 0x10b = PE32.
    pub magic: u16,
    pub characteristics: u16,
    pub time_date_stamp: u32,
    pub exports: &'a [&'a str],
    pub imports: &'a [&'a str],
    pub delay_imports: &'a [&'a str],
    /// Extra bytes appended to the single section (e.g. a planted string).
    pub payload: &'a [u8],
}

impl Default for PeSpec<'_> {
    fn default() -> Self {
        PeSpec { machine: 0x8664, magic: 0x20b, characteristics: 0x2022, time_date_stamp: 0, exports: &[], imports: &[], delay_imports: &[], payload: &[] }
    }
}

const SEC_VA: u32 = 0x1000;
const RAW: usize = 0x400;

fn put32(v: &mut [u8], o: usize, x: u32) {
    v[o..o + 4].copy_from_slice(&x.to_le_bytes());
}

fn put16(v: &mut [u8], o: usize, x: u16) {
    v[o..o + 2].copy_from_slice(&x.to_le_bytes());
}

fn align(v: &mut Vec<u8>, n: usize) {
    while !v.len().is_multiple_of(n) {
        v.push(0);
    }
}

/// Append a NUL-terminated string; return its RVA.
fn string(s: &mut Vec<u8>, text: &str) -> u32 {
    let rva = SEC_VA + s.len() as u32;
    s.extend_from_slice(text.as_bytes());
    s.push(0);
    rva
}

/// A minimal PE image (header + one `.data` section) built from `spec`. Not
/// loadable: only the tables mbench's parser reads are filled in.
pub fn pe_image(spec: &PeSpec<'_>) -> Vec<u8> {
    let mut s: Vec<u8> = Vec::new();
    let mut dirs: Vec<(usize, u32, u32)> = Vec::new();
    // Export directory (40 bytes), then the name pointer array, then names.
    if !spec.exports.is_empty() {
        let dir = s.len();
        s.resize(dir + 40, 0);
        let arr = s.len();
        s.resize(arr + 4 * spec.exports.len(), 0);
        let ords = s.len();
        s.resize(ords + 2 * spec.exports.len(), 0);
        align(&mut s, 4);
        let funcs = s.len();
        s.resize(funcs + 4 * spec.exports.len(), 0);
        let dll_name = string(&mut s, "fixture.dll");
        for (i, e) in spec.exports.iter().enumerate() {
            let r = string(&mut s, e);
            put32(&mut s, arr + 4 * i, r);
            put16(&mut s, ords + 2 * i, i as u16);
            put32(&mut s, funcs + 4 * i, SEC_VA);
        }
        let n = spec.exports.len() as u32;
        put32(&mut s, dir + 12, dll_name);
        put32(&mut s, dir + 16, 1);
        put32(&mut s, dir + 20, n);
        put32(&mut s, dir + 24, n);
        put32(&mut s, dir + 28, SEC_VA + funcs as u32);
        put32(&mut s, dir + 32, SEC_VA + arr as u32);
        put32(&mut s, dir + 36, SEC_VA + ords as u32);
        dirs.push((0, SEC_VA + dir as u32, 40));
        align(&mut s, 4);
    }
    // Import (20-byte) and delay-import (32-byte) descriptor tables.
    for (idx, size, name_at, list) in [(1usize, 20usize, 12usize, spec.imports), (13, 32, 4, spec.delay_imports)] {
        if list.is_empty() {
            continue;
        }
        let at = s.len();
        s.resize(at + size * (list.len() + 1), 0);
        for (i, d) in list.iter().enumerate() {
            let r = string(&mut s, d);
            put32(&mut s, at + size * i + name_at, r);
        }
        dirs.push((idx, SEC_VA + at as u32, (size * (list.len() + 1)) as u32));
        align(&mut s, 4);
    }
    s.extend_from_slice(spec.payload);
    align(&mut s, 0x200);
    if s.is_empty() {
        s.resize(0x200, 0);
    }

    let mut b = vec![0u8; RAW];
    b[0..2].copy_from_slice(b"MZ");
    put32(&mut b, 0x3c, 0x80);
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    let coff = 0x84;
    put16(&mut b, coff, spec.machine);
    put16(&mut b, coff + 2, 1);
    put32(&mut b, coff + 4, spec.time_date_stamp);
    let (opt_size, n_dirs_off, dd_off) = if spec.magic == 0x10b { (224u16, 92usize, 96usize) } else { (240, 108, 112) };
    put16(&mut b, coff + 16, opt_size);
    put16(&mut b, coff + 18, spec.characteristics);
    let opt = coff + 20;
    put16(&mut b, opt, spec.magic);
    put32(&mut b, opt + n_dirs_off, 16);
    for (i, rva, size) in dirs {
        put32(&mut b, opt + dd_off + 8 * i, rva);
        put32(&mut b, opt + dd_off + 8 * i + 4, size);
    }
    let sh = opt + opt_size as usize;
    b[sh..sh + 5].copy_from_slice(b".data");
    put32(&mut b, sh + 8, s.len() as u32);
    put32(&mut b, sh + 12, SEC_VA);
    put32(&mut b, sh + 16, s.len() as u32);
    put32(&mut b, sh + 20, RAW as u32);
    b.extend(s);
    b
}

/// The exports ViceHook.dll must have (plan §4).
pub const VH_EXPORTS: &[&str] = &["getGameVersion", "getHookVersion", "nativeCall", "nativeInit", "nativePush64", "scriptRegister"];

/// The pinned ViceHook import set (S6-0 build record), for a look-alike fixture.
pub const VH_IMPORTS: &[&str] = &["d2d1.dll", "dwrite.dll", "gdi32.dll", "kernel32.dll", "ole32.dll", "user32.dll"];

/// A ViceHook look-alike: an AMD64 PE32+ DLL with the required exports and
/// the pinned import set. Tests pin its own size and hash.
pub fn vh_like_dll() -> Vec<u8> {
    pe_image(&PeSpec { exports: VH_EXPORTS, imports: VH_IMPORTS, ..PeSpec::default() })
}

/// A game exe stand-in (AMD64 PE32+, not a DLL) with this TimeDateStamp.
pub fn game_exe(time_date_stamp: u32) -> Vec<u8> {
    pe_image(&PeSpec { characteristics: 0x0022, time_date_stamp, ..PeSpec::default() })
}

/// A fake larp package `root\Larp` (`bin\larp.exe`, `BUILD.txt`). With
/// `game_ts`, a game folder `root\Game` holding a `game_scarlett_master.exe`
/// stand-in with that TimeDateStamp is created, and `game-dir.txt` names it.
pub fn vh_package(root: &Path, game_ts: Option<u32>) -> PathBuf {
    let pkg = root.join("Larp");
    crate::put(&pkg, "bin\\larp.exe", "x");
    crate::put(&pkg, "BUILD.txt", "LarpCity v9.9.9 - Windows AMD [Test] (FULL)\n");
    if let Some(ts) = game_ts {
        let game = root.join("Game");
        crate::put(&game, "game_scarlett_master.exe", game_exe(ts));
        crate::put(&pkg, "game-dir.txt", format!("{}\r\n", game.display()));
    }
    pkg
}

/// Put `bytes` as `name` into `dir` (created if needed); returns the path.
pub fn mods_file(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
    crate::mkdir(dir, "");
    crate::put(dir, name, bytes)
}

/// S-GENERIC: a synthetic engine exe of the `larp` family (x64 console PE
/// header plus the five stem markers and every closed slot name). Contains
/// no code; it is only scanned, never started.
pub fn generic_engine_exe() -> Vec<u8> {
    let mut b = vec![0u8; 0x400];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    b[0x40..0x44].copy_from_slice(b"PE\0\0");
    let coff = 0x44;
    b[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
    b[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
    b[coff + 18..coff + 20].copy_from_slice(&0x0022u16.to_le_bytes());
    let opt = coff + 20;
    b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    b[opt + 68..opt + 70].copy_from_slice(&3u16.to_le_bytes());
    b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(b"\0crates\\larp-gpu\\src\\rt.rs\0apps\\larp\\src\\mods.rs\0set LARP_CACHE_DIR and LARP_DATA_DIRlarp\0LARP_NO_MODSLARP_INPUT_SCRIPTLARP_DATA_DIRLARP_CACHE_DIRLARP_FRAME_RATE\0LARP_DLSS_PATHLARP_FSR_PATHLARP_DS_TRIGGERSLARP_PROMPTSLARP_TRAINER\0");
    b
}

/// S-GENERIC v2: [`generic_engine_exe`] of another engine family: every marker
/// and slot name under `stem` / `UPPER(stem)_`.
pub fn generic_family_exe(stem: &str) -> Vec<u8> {
    let up = stem.to_ascii_uppercase();
    let b = generic_engine_exe();
    let (head, tail) = b.split_at(0x400);
    let t = String::from_utf8(tail.to_vec()).unwrap().replace("larp-gpu", &format!("{stem}-gpu")).replace("apps\\larp", &format!("apps\\{stem}")).replace("LARP_", &format!("{up}_"));
    [head, t.as_bytes()].concat()
}

/// S-GENERIC v2: [`make_generic`] for a renamed engine family: `bin\<stem>.exe`.
pub fn make_generic_family(pkg: &Path, stem: &str) {
    std::fs::remove_file(pkg.join("bin").join("larp.exe")).expect("remove larp.exe");
    let _ = std::fs::remove_file(pkg.join("BUILD.txt"));
    crate::put(pkg, &format!("bin\\{stem}.exe"), generic_family_exe(stem));
}

/// S-GENERIC: turn a [`vh_package`] into a renamed-engine package: the
/// `bin\larp.exe` replaced by `bin\<exe>` (a [`generic_engine_exe`]) and
/// `BUILD.txt` removed (the version label is then `unknown`).
pub fn make_generic(pkg: &Path, exe: &str) {
    std::fs::remove_file(pkg.join("bin").join("larp.exe")).expect("remove larp.exe");
    let _ = std::fs::remove_file(pkg.join("BUILD.txt"));
    crate::put(pkg, &format!("bin\\{exe}"), generic_engine_exe());
}
