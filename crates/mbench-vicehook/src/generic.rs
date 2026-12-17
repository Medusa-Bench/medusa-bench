// SPDX-License-Identifier: GPL-3.0-or-later
//! S-GENERIC (PLAN-TRUST, revision 2, G3): engine inference for a copy whose
//! runtime exe is not `bin\larp.exe`.
//!
//! Inference is never a trust input. It runs only while a record is taken
//! (`setup record-copy`, make-copy, adopt); its result (exe name, size,
//! SHA-256, the slots found) goes into the consented record, and a run only
//! compares the recorded hash. Nothing here runs on a run path.
//!
//! Read-only: every `*.exe` directly in `bin\` is streamed once (size cap
//! [`EXE_CAP`]) while it is hashed; the PE headers must say x64 console. The
//! marker search is a bounded ASCII scan (chunk overlap longer than the
//! longest pattern, at most [`HIT_CAP`] hits counted per marker). Nothing
//! but the stem and the presence of the fixed `LARP_<SUFFIX>` names is taken
//! from the exe: no value, argument or other name.
//!
//! S-GENERIC v2: the engine family stem comes from the build (R1 shape, R3
//! deny list, R2 agreement). For a stem other than `larp` a second read of
//! the same exe (its SHA-256 must equal the first read's) looks for the
//! closed slot names under `UPPER(stem)_`; the exe must then carry no
//! `LARP_<SUFFIX>` name and be named `<stem>.exe`.

use mbench_detect::fsread;
use mbench_detect::pe;
use mbench_runtime::compat::{self, GENERIC_ENV_PREFIX, GENERIC_REQUIRED_SLOTS, GENERIC_STEM};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

/// G3: the engine exe size cap (512 MiB).
pub const EXE_CAP: u64 = 512 * 1024 * 1024;
/// G3: hits counted per marker (the scan stops counting there).
pub const HIT_CAP: usize = 64;
/// G3: stems that never qualify (tool and plugin names).
pub const STEM_DENY: &[&str] = &["lbench", "mbench", "vh", "vicehook", "director", "presentmon", "optiscaler"];
const CHUNK: usize = 1 << 20;
/// Longer than the longest pattern (`set <P>_CACHE_DIR and <P>_DATA_DIR`
/// with a 16-character prefix is 60 bytes).
const OVERLAP: usize = 96;
const MAX_STEM: usize = 16;
const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;
const IMAGE_FILE_DLL: u16 = 0x2000;

/// What the marker scan found in one exe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Markers {
    /// Distinct `crates\<stem>-gpu\src` stems (raw directory prefix).
    pub gpu_stems: Vec<String>,
    /// Distinct `apps\<stem>\src\mods.rs` stems.
    pub mods_stems: Vec<String>,
    /// Distinct `<P>` of `set <P>_CACHE_DIR and <P>_DATA_DIR`.
    pub dir_prefixes: Vec<String>,
    /// Suffixes of the closed slot list whose `LARP_<SUFFIX>` name occurs.
    pub slots: Vec<String>,
    /// Hits per marker kind, capped at [`HIT_CAP`].
    pub hits: [usize; 3],
}

/// One scanned exe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExeScan {
    pub sha256: String,
    pub size: u64,
    pub console_x64: bool,
    pub markers: Markers,
}

/// The inference result stored in a v2 record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inferred {
    /// Lower-case file name (`vespera.exe`).
    pub name: String,
    pub sha256: String,
    pub size: u64,
    /// Sorted subset of the closed slot list.
    pub slots_present: Vec<String>,
    /// S-GENERIC v2: the engine family stem (`larp`, `clancy`).
    pub stem: String,
}

fn push_distinct(v: &mut Vec<String>, s: &str) {
    if !v.iter().any(|x| x == s) && v.len() < HIT_CAP {
        v.push(s.to_string());
    }
}

fn token(b: &[u8], upper: bool) -> usize {
    b.iter().take(MAX_STEM + 8).take_while(|c| if upper { c.is_ascii_uppercase() || c.is_ascii_digit() } else { c.is_ascii_lowercase() || c.is_ascii_digit() || **c == b'-' || **c == b'_' }).count()
}

fn find_all(hay: &[u8], needle: &[u8], mut f: impl FnMut(usize)) {
    if hay.len() < needle.len() {
        return;
    }
    let first = needle[0];
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i] == first && &hay[i..i + needle.len()] == needle {
            f(i);
        }
        i += 1;
    }
}

/// Scan one window. Only matches that start before `limit` are counted (the
/// rest are seen again in the next window).
fn scan_window(w: &[u8], limit: usize, m: &mut Markers, slot_names: &[(&'static str, String)]) {
    find_all(w, b"crates\\", |i| {
        if i >= limit || m.hits[0] >= HIT_CAP {
            return;
        }
        let rest = &w[i + 7..];
        let n = token(rest, false);
        if n > 4 && n <= MAX_STEM + 4 && rest.get(n..n + 5) == Some(b"\\src\\") && rest[..n].ends_with(b"-gpu") {
            m.hits[0] += 1;
            push_distinct(&mut m.gpu_stems, std::str::from_utf8(&rest[..n - 4]).unwrap_or("?"));
        }
    });
    find_all(w, b"apps\\", |i| {
        if i >= limit || m.hits[1] >= HIT_CAP {
            return;
        }
        let rest = &w[i + 5..];
        let n = token(rest, false);
        if n > 0 && n <= MAX_STEM && rest.get(n..n + 12) == Some(b"\\src\\mods.rs") {
            m.hits[1] += 1;
            push_distinct(&mut m.mods_stems, std::str::from_utf8(&rest[..n]).unwrap_or("?"));
        }
    });
    find_all(w, b"set ", |i| {
        if i >= limit || m.hits[2] >= HIT_CAP {
            return;
        }
        let rest = &w[i + 4..];
        let n = token(rest, true);
        if n == 0 || n > MAX_STEM {
            return;
        }
        let p = &rest[..n];
        let mut want = Vec::with_capacity(2 * n + 24);
        want.extend_from_slice(p);
        want.extend_from_slice(b"_CACHE_DIR and ");
        want.extend_from_slice(p);
        want.extend_from_slice(b"_DATA_DIR");
        if rest.get(..want.len()) == Some(want.as_slice()) {
            m.hits[2] += 1;
            push_distinct(&mut m.dir_prefixes, std::str::from_utf8(p).unwrap_or("?"));
        }
    });
    for (s, name) in slot_names {
        if m.slots.iter().any(|x| x == s) {
            continue;
        }
        let mut hit = false;
        find_all(w, name.as_bytes(), |i| hit |= i < limit);
        if hit {
            m.slots.push(s.to_string());
        }
    }
}

/// Stream `r` (at most `cap` bytes; more is `Err`), hashing and scanning.
pub fn scan_stream(r: &mut dyn Read, cap: u64) -> Result<(String, u64, Vec<u8>, Markers), &'static str> {
    scan_stream_with(r, cap, GENERIC_ENV_PREFIX)
}

/// [`scan_stream`] with the slot names under `prefix` (`CLANCY_`): the
/// second read of S-GENERIC v2.
pub fn scan_stream_with(r: &mut dyn Read, cap: u64, prefix: &str) -> Result<(String, u64, Vec<u8>, Markers), &'static str> {
    let slot_names = compat::generic_slot_names_with(prefix);
    let mut h = Sha256::new();
    let mut m = Markers::default();
    let mut head: Vec<u8> = Vec::new();
    let mut win: Vec<u8> = Vec::with_capacity(CHUNK + OVERLAP);
    let mut buf = vec![0u8; CHUNK];
    let mut total: u64 = 0;
    loop {
        let n = r.read(&mut buf).map_err(|_| "GENERIC_EXE_UNREADABLE")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > cap {
            return Err("GENERIC_EXE_UNREADABLE");
        }
        h.update(&buf[..n]);
        if head.len() < 64 * 1024 {
            let take = (64 * 1024 - head.len()).min(n);
            head.extend_from_slice(&buf[..take]);
        }
        win.extend_from_slice(&buf[..n]);
        if win.len() > OVERLAP {
            let limit = win.len() - OVERLAP;
            scan_window(&win, limit, &mut m, &slot_names);
            win.drain(..limit);
        }
    }
    let l = win.len();
    scan_window(&win, l, &mut m, &slot_names);
    m.slots.sort();
    Ok((fsread::hex(&h.finalize()), total, head, m))
}

/// x64 console image (PE32+, AMD64, not a DLL, subsystem console) from the
/// header bytes, through `pe::image_facts` for the header walk.
pub fn console_x64(head: &[u8]) -> bool {
    let Ok(f) = pe::image_facts(head) else { return false };
    if f.machine != pe::MACHINE_AMD64 || f.magic != pe::MAGIC_PE32_PLUS || f.characteristics & IMAGE_FILE_DLL != 0 {
        return false;
    }
    let Some(lf) = head.get(0x3c..0x40).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize) else { return false };
    let at = lf + 4 + 20 + 68;
    head.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])) == Some(IMAGE_SUBSYSTEM_WINDOWS_CUI)
}

/// Scan one exe file (plain file only, read once).
pub fn scan_exe(p: &Path) -> Result<ExeScan, &'static str> {
    scan_exe_with(p, GENERIC_ENV_PREFIX)
}

/// [`scan_exe`] with the slot names under `prefix`.
pub fn scan_exe_with(p: &Path, prefix: &str) -> Result<ExeScan, &'static str> {
    if !fsread::is_plain_file(p) {
        return Err("GENERIC_EXE_UNREADABLE");
    }
    let (mut f, len) = fsread::open_stream(p).map_err(|_| "GENERIC_EXE_UNREADABLE")?;
    if len > EXE_CAP {
        return Err("GENERIC_EXE_UNREADABLE");
    }
    let (sha256, size, head, markers) = scan_stream_with(&mut f, EXE_CAP, prefix)?;
    Ok(ExeScan { sha256, size, console_x64: console_x64(&head), markers })
}

/// S-GENERIC v2 (R1 + R3): the old inference list and the one engine-family rule.
fn stem_ok(s: &str) -> bool {
    !STEM_DENY.contains(&s) && compat::engine_stem_ok(s)
}

/// The single engine family stem of a scan, when the gpu marker names exactly one.
pub fn family_stem(s: &ExeScan) -> Option<&str> {
    match s.markers.gpu_stems.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    }
}

/// The decision for one engine candidate (an exe with at least one stem
/// marker) of the `larp` family. Pure; the codes are the G6 codes.
pub fn decide(name: &str, s: &ExeScan) -> Result<Inferred, &'static str> {
    decide_with(name, s, None)
}

/// S-GENERIC v2: [`decide`] with the second read's slots for a stem other
/// than `larp` (`family`: the scan under `UPPER(stem)_`; its hash must be the
/// first scan's). Without it such a stem refuses `GENERIC_SLOT_MISSING`.
pub fn decide_with(name: &str, s: &ExeScan, family: Option<&ExeScan>) -> Result<Inferred, &'static str> {
    // N4: a stem that would make a system or shared folder a watched root.
    if compat::generic_exe_shape_ok(name) && compat::generic_exe_stem_reserved(name) {
        return Err("GENERIC_NOT_INFERABLE");
    }
    if !s.console_x64 || s.size > EXE_CAP {
        return Err("GENERIC_EXE_UNREADABLE");
    }
    let m = &s.markers;
    if m.gpu_stems.len() != 1 {
        return Err(if m.gpu_stems.is_empty() { "GENERIC_NO_ENGINE" } else { "GENERIC_MARKERS_DISAGREE" });
    }
    let stem = m.gpu_stems[0].as_str();
    if !stem_ok(stem) {
        return Err("GENERIC_STEM_REFUSED");
    }
    if m.mods_stems.iter().any(|x| x != stem) || m.dir_prefixes.iter().any(|p| *p != stem.to_ascii_uppercase()) {
        return Err("GENERIC_MARKERS_DISAGREE");
    }
    // S-GENERIC v2 (R2): another family carries no LARP_<SUFFIX> name, is named <stem>.exe, and its
    // slots are the second read's (the same bytes: equal hash and size).
    let slots: &Vec<String> = if stem == GENERIC_STEM {
        &m.slots
    } else {
        if !m.slots.is_empty() || name.strip_suffix(".exe") != Some(stem) {
            return Err("GENERIC_MARKERS_DISAGREE");
        }
        match family {
            Some(f) if f.sha256 == s.sha256 && f.size == s.size && f.console_x64 == s.console_x64 => &f.markers.slots,
            Some(_) => return Err("GENERIC_EXE_UNREADABLE"),
            None => return Err("GENERIC_SLOT_MISSING"),
        }
    };
    if m.mods_stems.is_empty() || !slots.iter().any(|x| x == "NO_MODS") {
        return Err("GENERIC_NO_MOD_LOADER");
    }
    if m.dir_prefixes.is_empty() {
        return Err("GENERIC_MARKERS_DISAGREE");
    }
    if GENERIC_REQUIRED_SLOTS.iter().any(|r| !slots.iter().any(|x| x == r)) {
        return Err("GENERIC_SLOT_MISSING");
    }
    if !compat::generic_exe_name_ok(name) {
        return Err("GENERIC_EXE_UNREADABLE");
    }
    if compat::generic_block_for(stem, name, slots).is_none() {
        return Err("GENERIC_BLOCK_INVALID");
    }
    Ok(Inferred { name: name.to_string(), sha256: s.sha256.clone(), size: s.size, slots_present: slots.clone(), stem: stem.to_string() })
}

fn has_any_marker(m: &Markers) -> bool {
    !m.gpu_stems.is_empty() || !m.mods_stems.is_empty() || !m.dir_prefixes.is_empty()
}

/// G3: infer the engine of `root` (bin layout only): exactly one exe in
/// `bin\` (top level) carries engine markers, and it must pass [`decide`].
/// An exe without any marker (a GUI launcher, a helper) is not a candidate;
/// an exe that cannot be read is a refusal (fail closed).
pub fn infer(root: &Path) -> Result<Inferred, &'static str> {
    let bin = root.join("bin");
    if !fsread::is_plain_dir(&bin) {
        return Err("GENERIC_NOT_BIN_LAYOUT");
    }
    let rd = std::fs::read_dir(&bin).map_err(|_| "GENERIC_NOT_BIN_LAYOUT")?;
    let mut cands: Vec<(String, ExeScan, std::path::PathBuf)> = Vec::new();
    let mut n_exe = 0usize;
    for e in rd {
        let e = e.map_err(|_| "GENERIC_EXE_UNREADABLE")?;
        let raw = e.file_name().to_string_lossy().into_owned();
        let name = raw.to_ascii_lowercase();
        if !name.ends_with(".exe") {
            continue;
        }
        n_exe += 1;
        if n_exe > 64 {
            return Err("GENERIC_MANY_ENGINES");
        }
        let s = scan_exe(&e.path())?;
        if has_any_marker(&s.markers) {
            cands.push((name, s, e.path()));
        }
    }
    match cands.len() {
        0 => Err("GENERIC_NO_ENGINE"),
        1 => {
            let (name, s, path) = cands.pop().expect("one");
            // S-GENERIC v2: the second read under the family prefix, only for a stem that may be one.
            let family = match family_stem(&s) {
                Some(st) if st != GENERIC_STEM && stem_ok(st) => Some(scan_exe_with(&path, &compat::engine_env_prefix(st))?),
                _ => None,
            };
            decide_with(&name, &s, family.as_ref())
        }
        _ => Err("GENERIC_MANY_ENGINES"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal AMD64 PE32+ header with `subsystem`, then `payload`.
    pub fn exe(subsystem: u16, payload: &[u8]) -> Vec<u8> {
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
        b[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(payload);
        b
    }

    pub const FULL: &[u8] = b"\0crates\\larp-gpu\\src\\rt.rs\0apps\\larp\\src\\mods.rs\0set LARP_CACHE_DIR and LARP_DATA_DIRlarp\0LARP_NO_MODSLARP_INPUT_SCRIPTLARP_DATA_DIRLARP_CACHE_DIRLARP_FRAME_RATE\0LARP_DLSS_PATHLARP_FSR_PATHLARP_DS_TRIGGERSLARP_PROMPTSLARP_TRAINER\0";

    fn scan(b: &[u8]) -> ExeScan {
        let (sha256, size, head, markers) = scan_stream(&mut &b[..], EXE_CAP).unwrap();
        ExeScan { sha256, size, console_x64: console_x64(&head), markers }
    }

    /// N4: a stem that would make a system or shared folder (Windows, the GPU
    /// drivers, this tool, the AppData folders themselves) a watched root is
    /// refused GENERIC_NOT_INFERABLE, also behind a trailing dot or as a device
    /// name; inference over a copy with such an engine refuses the same way.
    #[test]
    fn n4_reserved_stems_are_not_inferable() {
        for n in ["temp.exe", "mbench.exe", "lbench.exe", "microsoft.exe", "packages.exe", "programs.exe", "nvidia.exe", "d3dscache.exe", "crashdumps.exe", "roaming.exe", "temp..exe", "con.exe", "nul.x.exe", "com1.exe", "lpt9.exe"] {
            assert_eq!(decide(n, &scan(&exe(3, FULL))).unwrap_err(), "GENERIC_NOT_INFERABLE", "{n}");
        }
        assert!(decide("vespera.exe", &scan(&exe(3, FULL))).is_ok());
        assert!(decide("tempest.exe", &scan(&exe(3, FULL))).is_ok(), "only whole stems are reserved");
        let t = mbench_testkit::temp();
        let bin = mbench_testkit::mkdir(t.path(), "bin");
        mbench_testkit::put(&bin, "Temp.exe", exe(3, FULL));
        assert_eq!(infer(t.path()).unwrap_err(), "GENERIC_NOT_INFERABLE");
    }

    #[test]
    fn full_exe_infers_all_slots() {
        let i = decide("vespera.exe", &scan(&exe(3, FULL))).unwrap();
        let mut want: Vec<String> = compat::GENERIC_SLOTS.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(i.slots_present, want);
        assert_eq!(i.size, exe(3, FULL).len() as u64);
        assert_eq!(i.sha256, fsread::sha256_bytes(&exe(3, FULL)));
    }

    #[test]
    fn marker_split_across_chunks_is_found() {
        for pad in [CHUNK - 10, CHUNK - 3, CHUNK + 1, 2 * CHUNK - 40] {
            let mut p = vec![b'x'; pad];
            p.extend_from_slice(FULL);
            assert!(decide("vespera.exe", &scan(&exe(3, &p))).is_ok(), "{pad}");
        }
    }

    #[test]
    fn hits_are_capped_not_refused() {
        let mut p = Vec::new();
        for _ in 0..200 {
            p.extend_from_slice(b"crates\\larp-gpu\\src\\x.rs\0");
        }
        p.extend_from_slice(FULL);
        let s = scan(&exe(3, &p));
        assert_eq!(s.markers.hits[0], HIT_CAP);
        assert!(decide("vespera.exe", &s).is_ok());
    }

    #[test]
    fn refusal_codes() {
        let gui = scan(&exe(2, FULL));
        assert_eq!(decide("vespera.exe", &gui).unwrap_err(), "GENERIC_EXE_UNREADABLE");
        let zero = scan(&exe(3, b"apps\\larp\\src\\mods.rs\0LARP_NO_MODS"));
        assert_eq!(decide("vespera.exe", &zero).unwrap_err(), "GENERIC_NO_ENGINE");
        let mut two = FULL.to_vec();
        two.extend_from_slice(b"crates\\victory-gpu\\src\\a.rs");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, &two))).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        let mut mods = FULL.to_vec();
        mods.extend_from_slice(b"apps\\victory\\src\\mods.rs");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, &mods))).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        let mut pre = FULL.to_vec();
        pre.extend_from_slice(b"set VICTORY_CACHE_DIR and VICTORY_DATA_DIR");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, &pre))).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        let hy = String::from_utf8(FULL.to_vec()).unwrap().replace("larp-gpu", "larp-amd-gpu");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, hy.as_bytes()))).unwrap_err(), "GENERIC_STEM_REFUSED");
        // S-GENERIC v2: another stem whose `set` marker still names LARP_ disagrees (was STEM_REFUSED in v1).
        let other = String::from_utf8(FULL.to_vec()).unwrap().replace("larp-gpu", "victory-gpu").replace("apps\\larp", "apps\\victory");
        assert_eq!(decide("victory.exe", &scan(&exe(3, other.as_bytes()))).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        for d in ["mbench", "director", "presentmon", "vicehook", "optiscaler"] {
            let t = String::from_utf8(FULL.to_vec()).unwrap().replace("larp-gpu", &format!("{d}-gpu"));
            assert_eq!(decide("vespera.exe", &scan(&exe(3, t.as_bytes()))).unwrap_err(), "GENERIC_STEM_REFUSED", "{d}");
        }
        let nomods = String::from_utf8(FULL.to_vec()).unwrap().replace("apps\\larp\\src\\mods.rs", "");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, nomods.as_bytes()))).unwrap_err(), "GENERIC_NO_MOD_LOADER");
        let noflag = String::from_utf8(FULL.to_vec()).unwrap().replace("LARP_NO_MODS", "");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, noflag.as_bytes()))).unwrap_err(), "GENERIC_NO_MOD_LOADER");
        let nodata = String::from_utf8(FULL.to_vec()).unwrap().replace("LARP_INPUT_SCRIPT", "");
        assert_eq!(decide("vespera.exe", &scan(&exe(3, nodata.as_bytes()))).unwrap_err(), "GENERIC_SLOT_MISSING");
        assert_eq!(decide("larp.exe", &scan(&exe(3, FULL))).unwrap_err(), "GENERIC_EXE_UNREADABLE");
        assert_eq!(decide("Vespera Launcher.exe", &scan(&exe(3, FULL))).unwrap_err(), "GENERIC_EXE_UNREADABLE");
        assert!(scan_stream(&mut &exe(3, FULL)[..], 100).is_err(), "oversize refuses");
    }

    /// S-GENERIC v2: a renamed family (`clancy`): every marker and slot under CLANCY_.
    pub fn family_full(stem: &str) -> Vec<u8> {
        let up = stem.to_ascii_uppercase();
        String::from_utf8(FULL.to_vec()).unwrap().replace("larp-gpu", &format!("{stem}-gpu")).replace("apps\\larp", &format!("apps\\{stem}")).replace("LARP_", &format!("{up}_")).into_bytes()
    }

    fn infer_bytes(name: &str, b: &[u8]) -> Result<Inferred, &'static str> {
        let first = scan(b);
        let family = match family_stem(&first) {
            Some(st) if st != GENERIC_STEM && stem_ok(st) => {
                let (sha256, size, head, markers) = scan_stream_with(&mut &b[..], EXE_CAP, &compat::engine_env_prefix(st)).unwrap();
                Some(ExeScan { sha256, size, console_x64: console_x64(&head), markers })
            }
            _ => None,
        };
        decide_with(name, &first, family.as_ref())
    }

    /// S-GENERIC v2 (R1-R3): the stem is taken from the build under the shape,
    /// deny-list and agreement rules.
    #[test]
    fn v2_renamed_family_is_inferred_under_the_rules() {
        let c = exe(3, &family_full("clancy"));
        let i = infer_bytes("clancy.exe", &c).unwrap();
        assert_eq!((i.stem.as_str(), i.name.as_str(), i.slots_present.len()), ("clancy", "clancy.exe", compat::GENERIC_SLOTS.len()));
        assert_eq!(infer_bytes("vespera.exe", &exe(3, FULL)).unwrap().stem, "larp", "larp stays larp");
        // The exe's file stem must equal the marker stem.
        assert_eq!(infer_bytes("vespera.exe", &c).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        // No LARP_<SUFFIX> literal in another family's exe.
        let mut mixed = family_full("clancy");
        mixed.extend_from_slice(b"\0LARP_TRAINER\0");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, &mixed)).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        // Two gpu stems, a mods marker or `set` marker of another stem.
        let mut two = family_full("clancy");
        two.extend_from_slice(b"crates\\larp-gpu\\src\\a.rs");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, &two)).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        let mut mods = family_full("clancy");
        mods.extend_from_slice(b"apps\\larp\\src\\mods.rs");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, &mods)).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        let mut set = family_full("clancy");
        set.extend_from_slice(b"set LARP_CACHE_DIR and LARP_DATA_DIR");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, &set)).unwrap_err(), "GENERIC_MARKERS_DISAGREE");
        // A required slot missing under the family prefix; the no-mods slot missing.
        let nodata = String::from_utf8(family_full("clancy")).unwrap().replace("CLANCY_INPUT_SCRIPT", "");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, nodata.as_bytes())).unwrap_err(), "GENERIC_SLOT_MISSING");
        let nomods = String::from_utf8(family_full("clancy")).unwrap().replace("CLANCY_NO_MODS", "");
        assert_eq!(infer_bytes("clancy.exe", &exe(3, nomods.as_bytes())).unwrap_err(), "GENERIC_NO_MOD_LOADER");
        // Without the second read, or with a second read of other bytes: refused.
        let first = scan(&c);
        assert_eq!(decide("clancy.exe", &first).unwrap_err(), "GENERIC_SLOT_MISSING");
        let other = scan(&exe(3, &family_full("clancy")[1..]));
        assert_eq!(decide_with("clancy.exe", &first, Some(&other)).unwrap_err(), "GENERIC_EXE_UNREADABLE");
    }

    /// S-GENERIC v2 (R1, R3): the hostile-stem table: shape and every denied entry.
    #[test]
    fn v2_hostile_stems_are_refused() {
        for st in ["abc", "a2345678901234567", "1abc", "Clancy"] {
            let b = exe(3, &family_full(st));
            let e = infer_bytes(&format!("{}.exe", st.to_ascii_lowercase()), &b).unwrap_err();
            assert!(matches!(e, "GENERIC_STEM_REFUSED" | "GENERIC_NO_ENGINE" | "GENERIC_NOT_INFERABLE"), "{st}: {e}");
        }
        for d in compat::ENGINE_STEM_DENY.iter().chain(STEM_DENY.iter()) {
            if !compat::engine_stem_shape_ok(d) {
                continue;
            }
            let e = infer_bytes(&format!("{d}.exe"), &exe(3, &family_full(d))).unwrap_err();
            assert!(matches!(e, "GENERIC_STEM_REFUSED" | "GENERIC_NOT_INFERABLE"), "{d}: {e}");
        }
        for d in STEM_DENY.iter().chain(compat::GENERIC_STEM_DENY.iter()) {
            assert!(compat::ENGINE_STEM_DENY.contains(d), "{d} is missing from the one deny list");
        }
    }

    #[test]
    fn two_optional_slots_missing() {
        let t = String::from_utf8(FULL.to_vec()).unwrap().replace("LARP_TRAINER", "").replace("LARP_PROMPTS", "");
        let i = decide("vespera.exe", &scan(&exe(3, t.as_bytes()))).unwrap();
        assert!(!i.slots_present.iter().any(|s| s == "TRAINER" || s == "PROMPTS"));
        assert_eq!(i.slots_present.len(), compat::GENERIC_SLOTS.len() - 2);
    }

    #[test]
    fn infer_over_a_folder() {
        let t = mbench_testkit::temp();
        assert_eq!(infer(t.path()).unwrap_err(), "GENERIC_NOT_BIN_LAYOUT");
        mbench_testkit::put(t.path(), "bin\\SDL3.dll", "x");
        mbench_testkit::put(t.path(), "bin\\helper.exe", exe(2, b"no markers"));
        assert_eq!(infer(t.path()).unwrap_err(), "GENERIC_NO_ENGINE");
        mbench_testkit::put(t.path(), "bin\\Vespera.exe", exe(3, FULL));
        let i = infer(t.path()).unwrap();
        assert_eq!(i.name, "vespera.exe");
        mbench_testkit::put(t.path(), "bin\\second.exe", exe(3, FULL));
        assert_eq!(infer(t.path()).unwrap_err(), "GENERIC_MANY_ENGINES");
    }
}
