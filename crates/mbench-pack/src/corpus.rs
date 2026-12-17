// SPDX-License-Identifier: GPL-3.0-or-later
//! The plan mutation corpus (SECV13-3), deterministic from the committed
//! seeds. The PRNG here is for test input only and is never used for the
//! nonce (source gate).
//!
//! Four classes of at least 10,000 inputs each, built from valid plans of
//! the synthetic test packs `probe-a` and (V1-8) `motion-a` (fake anchors):
//! (a) raw byte mutations, CRC left as is; (b) the same with the CRC
//! recomputed; (c) typed-field mutations with the CRC recomputed (header
//! fields, record fields, pad bytes, arg-domain mutations, and benign
//! in-domain changes); (d) length mutations with the CRC recomputed.
//!
//! Container `.lbcorpus` (FORMAT.md): `LBCORPUS`, u32 version 1, u8 class
//! (`a`..`d`), 3 zero bytes, u32 count, then per input: u32 length, u16
//! expected code (`PlanCode`), u16 zero, the bytes. `corpus.sha256` is the
//! SHA-256 of the four files' bytes concatenated in class order, so it can
//! be recomputed from the written files alone.

use crate::error::{err, Code, PackErr};
use crate::manifest::{cell_layout, ArgShape, CellShape, Manifest, RAD_BOUND_BITS, V3_DOMAINS};
use crate::pack::{compile, ProbeMode, ProbeStep};
use crate::plan::{self, decode, encode, encode_raw, fix_crc, EncodeParams, Plan, PlanCode};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SEEDS: &str = include_str!("../tests/corpus/seeds");
pub const COMMITTED_SHA256: &str = include_str!("../tests/corpus/corpus.sha256");
pub const CLASS_SIZE: usize = 10_000;
pub const CLASSES: [char; 4] = ['a', 'b', 'c', 'd'];
pub const MAGIC: &[u8; 8] = b"LBCORPUS";
/// Fixed issue time and nonce of the corpus base plans (test data only).
pub const BASE_ISSUED_AT_MS: u64 = 1_800_000_000_000;
pub const BASE_NONCE: [u8; 16] = [0x5A; 16];
pub const HISTOGRAM_FLOOR: usize = 50;

/// SplitMix64: deterministic test-input generator.
pub struct Prng(u64);

impl Prng {
    pub fn new(seed: u64) -> Prng {
        Prng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
    fn byte(&mut self) -> u8 {
        self.next_u64() as u8
    }
}

/// The seed of each class, from the committed `seeds` file (`<class> <u64>`).
pub fn seeds() -> BTreeMap<char, u64> {
    SEEDS
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let c = it.next()?.chars().next()?;
            let s = it.next()?.parse().ok()?;
            Some((c, s))
        })
        .collect()
}

/// A generated corpus.
pub struct Corpus {
    /// One container per class, in class order.
    pub files: Vec<(char, Vec<u8>)>,
    /// Inputs per expected code, over all classes.
    pub histogram: BTreeMap<PlanCode, usize>,
    /// Accepted inputs whose re-encoding differs (must be 0).
    pub reencode_failures: usize,
    pub digest: [u8; 32],
}

impl Corpus {
    pub fn digest_hex(&self) -> String {
        crate::manifest::hex(&self.digest)
    }
    pub fn file_name(class: char) -> String {
        format!("corpus-{class}.lbcorpus")
    }
}

/// V1-8: the valid `motion-a` plan (compiled under `VsMotion`), decoded.
pub fn motion_base(m: &Manifest) -> Plan {
    let files = crate::testpacks::files(&crate::testpacks::MOTION_A).expect("motion-a files");
    let c = compile(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsMotion }).expect("motion-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("motion-a encodes");
    decode(&e.bytes, m).expect("motion-a decodes")
}

/// MO-3: the valid `world-a` plan (compiled under `VsWorld`), decoded:
/// scene 0 an unclassed anchor, scene 1 sterile, scene 2 populated at 3.0.
pub fn world_base(m: &Manifest) -> Plan {
    let files = crate::testpacks::files(&crate::testpacks::WORLD_A).expect("world-a files");
    let c = compile(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsWorld }).expect("world-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("world-a encodes");
    decode(&e.bytes, m).expect("world-a decodes")
}

/// MO-4: the valid `fx-a` plan (compiled under `VsFx` with `FxMode::On`), decoded.
pub fn fx_base(m: &Manifest) -> Plan {
    let files = crate::testpacks::files(&crate::testpacks::FX_A).expect("fx-a files");
    let c = crate::pack::compile_fx(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsFx }, crate::pack::FxMode::On).expect("fx-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("fx-a encodes");
    decode(&e.bytes, m).expect("fx-a decodes")
}

/// R20 S3a: the valid `spawn-a` plan (compiled under `VsSpawn` with
/// `SpawnMode::On`), decoded.
pub fn spawn_base(m: &Manifest) -> Plan {
    let files = crate::testpacks::files(&crate::testpacks::SPAWN_A).expect("spawn-a files");
    let c = crate::pack::compile_modes(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsSpawn }, crate::pack::FxMode::Off, crate::pack::SpawnMode::On).expect("spawn-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("spawn-a encodes");
    decode(&e.bytes, m).expect("spawn-a decodes")
}

/// R21 S4a: the seat-a plan (VsSeat, SpawnMode::On).
pub fn seat_base(m: &Manifest) -> Plan {
    let files = crate::testpacks::files(&crate::testpacks::SEAT_A).expect("seat-a files");
    let c = crate::pack::compile_modes(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsSeat }, crate::pack::FxMode::Off, crate::pack::SpawnMode::On).expect("seat-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("seat-a encodes");
    decode(&e.bytes, m).expect("seat-a decodes")
}

/// R21 S4b: the drive-syn plan (VsDrive, SpawnMode::On).
pub fn drive_base(m: &Manifest) -> Plan {
    vs_drive_plan(m, &crate::testpacks::DRIVE_SYN, "drive-syn")
}

/// R21 S6: the probe-syn plan (VsDrive, SpawnMode::On).
pub fn probe_base(m: &Manifest) -> Plan {
    vs_drive_plan(m, &crate::testpacks::PROBE_SYN, "probe-syn")
}

fn vs_drive_plan(m: &Manifest, set: &[(&str, &str)], what: &str) -> Plan {
    let files = crate::testpacks::files(set).unwrap_or_else(|e| panic!("{what} files: {e:?}"));
    let c = crate::pack::compile_modes(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::VsDrive }, crate::pack::FxMode::Off, crate::pack::SpawnMode::On).unwrap_or_else(|e| panic!("{what} compiles: {e:?}"));
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("encodes");
    decode(&e.bytes, m).expect("decodes")
}

/// The valid base plans: the full `probe-a` plan, slices of it, (V1-8) the
/// full `motion-a` plan and its two path scenes alone, and a plan of exactly
/// `MAX_RECORDS` records.
pub fn base_plans(m: &Manifest) -> Vec<Vec<u8>> {
    let files = crate::testpacks::files(&crate::testpacks::PROBE_A).expect("probe-a files");
    let c = compile(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).expect("probe-a compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("probe-a encodes");
    let full = decode(&e.bytes, m).expect("probe-a decodes");
    let with = |recs: Vec<plan::Record>| encode_raw(&Plan { records: recs, ..full.clone() }, m);
    let n = full.records.len();
    let mut v = vec![e.bytes.clone()];
    for (a, b) in [(0, 1), (0, 3), (2, 6), (n - 8, n - 3), (n / 2, n / 2 + 4)] {
        v.push(with(full.records[a..b].to_vec()));
    }
    let mo = motion_base(m);
    v.push(encode_raw(&mo, m));
    for s in [1u16, 2] {
        v.push(encode_raw(&Plan { records: mo.records.iter().filter(|r| r.scene == s).cloned().collect(), ..mo.clone() }, m));
    }
    let max = plan::max_records(m);
    v.push(with((0..max).map(|i| full.records[i % n].clone()).collect()));
    v
}

const HEADER_BOUNDARIES: [usize; 15] = [0, 8, 10, 12, 14, 15, 16, 20, 24, 32, 40, 48, 64, 96, 128];

fn pick_small(r: &mut Prng, bases: &[Vec<u8>]) -> Vec<u8> {
    // The last base is the max-size plan; use it only rarely.
    if r.below(500) == 0 {
        bases[bases.len() - 1].clone()
    } else {
        bases[r.below(bases.len() - 1)].clone()
    }
}

fn raw_mutate(r: &mut Prng, b: &mut Vec<u8>) {
    for _ in 0..1 + r.below(3) {
        let len = b.len();
        match r.below(4) {
            0 if len > 0 => {
                let i = r.below(len);
                b[i] ^= 1 << r.below(8);
            }
            1 if len > 0 => {
                // Bias toward the header so every header check is reached.
                let i = if r.below(2) == 0 { r.below(len.min(plan::HEADER_SIZE)) } else { r.below(len) };
                b[i] = r.byte();
            }
            2 => {
                let i = r.below(len + 1);
                let x = r.byte();
                b.insert(i, x);
            }
            _ if len > 0 => {
                let i = r.below(len);
                b.remove(i);
            }
            _ => {}
        }
    }
}

fn put_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn get_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn get_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8"))
}

/// A bad f32 for a domain with this upper bound (V1-5b.1: also used per v3 half).
fn bad_f32(r: &mut Prng, hi: f32) -> u32 {
    let f = match r.below(5) {
        0 => f32::NAN,
        1 => f32::INFINITY,
        2 => f32::NEG_INFINITY,
        3 => f32::from_bits(1 + r.below(0x7F_FFFF) as u32),
        _ => hi * 2.0 + 1.0,
    };
    f.to_bits()
}

/// A good f32 in `[lo, hi]` (bounds as f32 bits).
fn good_f32(r: &mut Prng, lo: u32, hi: u32) -> u32 {
    let (lo, hi) = (f32::from_bits(lo), f32::from_bits(hi));
    (lo + (hi - lo) * (r.below(1001) as f32 / 1000.0)).clamp(lo, hi).to_bits()
}

/// A cell value outside (or at the edge of) a cell shape's domain.
fn bad_cell(r: &mut Prng, m: &Manifest, shape: CellShape) -> u64 {
    let shape = match shape {
        CellShape::EntityLo(_) | CellShape::EntityHi(_) => return (1 + r.below(1 << 20) as u64) << (32 * r.below(2) as u64),
        CellShape::V3Xy(d) => {
            let dm = &V3_DOMAINS[d as usize];
            let (x, y) = (good_f32(r, dm.lo[0], dm.hi[0]), good_f32(r, dm.lo[1], dm.hi[1]));
            return if r.below(2) == 0 { u64::from(bad_f32(r, f32::from_bits(dm.hi[0]))) | (u64::from(y) << 32) } else { u64::from(x) | (u64::from(bad_f32(r, f32::from_bits(dm.hi[1]))) << 32) };
        }
        CellShape::V3Z(d) => return u64::from(bad_f32(r, f32::from_bits(V3_DOMAINS[d as usize].hi[2]))),
        CellShape::One(a) => a,
    };
    match shape {
        ArgShape::I32 { lo, hi } => {
            let v = if r.below(2) == 0 { (hi as i64 + 1 + r.below(1000) as i64) as i32 } else { (lo as i64 - 1 - r.below(1000) as i64) as i32 };
            v as u32 as u64
        }
        ArgShape::F32 { hi, .. } => {
            let f = match r.below(5) {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => f32::NEG_INFINITY,
                3 => f32::from_bits(1 + r.below(0x7F_FFFF) as u32),
                _ => hi as f32 * 2.0 + 1.0,
            };
            f.to_bits() as u64
        }
        ArgShape::Bool => 2 + r.below(254) as u64,
        ArgShape::Enum(l) | ArgShape::Model(l) => (m.lists[l as usize].values.len() + r.below(10)) as u64,
        ArgShape::Handle(_) | ArgShape::Buffer(_) | ArgShape::Entity(_) => 1 + r.below(1 << 20) as u64,
        ArgShape::Rad | ArgShape::V3(_) => u64::from(bad_f32(r, f32::from_bits(RAD_BOUND_BITS))),
    }
}

/// An in-domain cell value.
fn good_cell(r: &mut Prng, m: &Manifest, shape: CellShape) -> u64 {
    let shape = match shape {
        CellShape::EntityLo(_) | CellShape::EntityHi(_) => return 0,
        CellShape::V3Xy(d) => {
            let dm = &V3_DOMAINS[d as usize];
            return u64::from(good_f32(r, dm.lo[0], dm.hi[0])) | (u64::from(good_f32(r, dm.lo[1], dm.hi[1])) << 32);
        }
        CellShape::V3Z(d) => return u64::from(good_f32(r, V3_DOMAINS[d as usize].lo[2], V3_DOMAINS[d as usize].hi[2])),
        CellShape::One(a) => a,
    };
    match shape {
        ArgShape::I32 { lo, hi } => (lo as i64 + r.below((hi as i64 - lo as i64 + 1) as usize) as i64) as i32 as u32 as u64,
        ArgShape::F32 { lo, hi } => ((lo as f32 + (hi - lo) as f32 * (r.below(1001) as f32 / 1000.0)).clamp(lo as f32, hi as f32)).to_bits() as u64,
        ArgShape::Bool => r.below(2) as u64,
        ArgShape::Enum(l) | ArgShape::Model(l) => r.below(m.lists[l as usize].values.len()) as u64,
        ArgShape::Handle(_) | ArgShape::Buffer(_) | ArgShape::Entity(_) => 0,
        ArgShape::Rad | ArgShape::V3(_) => u64::from(good_f32(r, RAD_BOUND_BITS | 0x8000_0000, RAD_BOUND_BITS)),
    }
}

const TYPED_KINDS: usize = 42;

fn typed_mutate(r: &mut Prng, m: &Manifest, b: &mut [u8]) {
    let rs = plan::record_size(m);
    let count = (b.len() - plan::HEADER_SIZE) / rs;
    let ri = r.below(count);
    let ro = plan::HEADER_SIZE + ri * rs;
    let idx = get_u16(b, ro) as usize;
    let entry = m.exec(idx).expect("base plans are valid").clone();
    // V1-5b.1: mutations address cells (2-cell args expanded).
    let cells = cell_layout(&entry.args);
    let issued = get_u64(b, 32);
    match r.below(TYPED_KINDS) {
        0 => b[r.below(8)] ^= 1 + r.below(255) as u8,
        1 => put_u16(b, 8, [0, 2, 3, 0xFFFF][r.below(4)]),
        2 => put_u16(b, 10, [0, 64, 127, 129, 0xFFFF][r.below(5)]),
        3 => put_u16(b, 12, [rs as u16 - 1, rs as u16 + 1, 0, 0xFFFF][r.below(4)]),
        4 => b[14] = 2 + r.below(254) as u8,
        5 => b[15] = 2 + r.below(254) as u8,
        6 => put_u32(b, 16, [0, plan::max_records(m) as u32, plan::max_records(m) as u32 + 1, u32::MAX, count as u32 + 1, count as u32 - 1][r.below(6)]),
        7 => b[48..64].fill(0),
        8 => put_u64(b, 40, issued),
        9 => put_u64(b, 40, issued - 1 - r.below(1000) as u64),
        10 => put_u64(b, 40, issued + plan::EXPIRY_CAP_MS + 1 + r.below(1000) as u64),
        11 => put_u64(b, 32, 0),
        12 => put_u64(b, 24, 0),
        13 => put_u16(b, ro, (m.table.len() + r.below(1000)) as u16),
        14 => {
            // Another valid index: the id then mismatches (or the budget does).
            let other = (idx + 1 + r.below(m.table.len() - 1)) % m.table.len();
            put_u16(b, ro, other as u16);
        }
        15 => b[ro + 2] = 4 + r.below(252) as u8,
        16 => b[ro + 3] = 1 + r.below(255) as u8,
        17 => put_u16(b, ro + 4, plan::MAX_SCENE + r.below(1000) as u16),
        18 => put_u16(b, ro + 6, 2 + r.below(1000) as u16),
        19 => {
            let id = get_u64(b, ro + 8) ^ (1 + r.below(1 << 30) as u64);
            put_u64(b, ro + 8, id);
        }
        20 => put_u32(b, ro + 16, plan::MAX_FRAME + 1 + r.below(1000) as u32),
        21 => put_u32(b, ro + 20, plan::MAX_AT_MS + 1 + r.below(1000) as u32),
        22..=25 if !cells.is_empty() => {
            // Arg-domain mutation on a used cell.
            let c = r.below(cells.len());
            let v = bad_cell(r, m, cells[c]);
            put_u64(b, ro + plan::RECORD_PREFIX + c * plan::CELL_SIZE, v);
        }
        26 if !cells.is_empty() => {
            // Non-zero high bytes of a used 4-byte cell.
            let c = r.below(cells.len());
            let o = ro + plan::RECORD_PREFIX + c * plan::CELL_SIZE;
            match cells[c] {
                CellShape::One(ArgShape::Handle(_) | ArgShape::Buffer(_)) | CellShape::EntityLo(_) | CellShape::EntityHi(_) => b[o] = 1,
                CellShape::One(ArgShape::Bool) => b[o + 1 + r.below(7)] = 1 + r.below(255) as u8,
                _ => b[o + 4 + r.below(4)] = 1 + r.below(255) as u8,
            }
        }
        27 if cells.len() < m.k => {
            // A non-zero byte in an unused cell.
            let c = cells.len() + r.below(m.k - cells.len());
            b[ro + plan::RECORD_PREFIX + c * plan::CELL_SIZE + r.below(8)] = 1 + r.below(255) as u8;
        }
        // Benign, in-domain mutations (the accept path).
        28 => {
            for x in &mut b[48..64] {
                *x = r.byte() | 1;
            }
        }
        29 => b[14] ^= 1,
        30 => b[15] ^= 1,
        31 => {
            let shift = r.below(1_000_000) as u64;
            let span = get_u64(b, 40) - issued;
            put_u64(b, 32, issued + shift);
            put_u64(b, 40, issued + shift + span);
        }
        32 => put_u32(b, ro + 16, r.below(plan::MAX_FRAME as usize + 1) as u32),
        33 => put_u32(b, ro + 20, r.below(plan::MAX_AT_MS as usize + 1) as u32),
        34 | 35 if !cells.is_empty() => {
            let c = r.below(cells.len());
            let v = good_cell(r, m, cells[c]);
            put_u64(b, ro + plan::RECORD_PREFIX + c * plan::CELL_SIZE, v);
        }
        // V1-8 (SECMO-3): path-record mutations.
        36 => b[ro + 3] = 1 + r.below(2) as u8,
        37 if ri + 1 < count => {
            let (x, y) = (ro, ro + rs);
            let tmp = b[x..x + rs].to_vec();
            b.copy_within(y..y + rs, x);
            b[y..y + rs].copy_from_slice(&tmp);
        }
        38 if b[ro + 3] == plan::KIND_PATH_KEY => {
            let t = u32::from_le_bytes(b[ro + 20..ro + 24].try_into().expect("4"));
            put_u32(b, ro + 20, if r.below(2) == 0 { t.wrapping_add(1 + r.below(40_000) as u32) } else { t.saturating_sub(1 + r.below(40_000) as u32) });
        }
        39 if b[ro + 3] == plan::KIND_PATH_KEY => {
            let o = ro + plan::RECORD_PREFIX + plan::PATH_KNOT_CELL_OF_COORD * plan::CELL_SIZE;
            put_u64(b, o, u64::from((r.below(200_000) as f32 / 1000.0).to_bits()));
        }
        40 if b[ro + 3] == plan::KIND_PATH_HEADER => put_u16(b, ro + plan::RECORD_PREFIX + 2, r.below(60) as u16),
        41 if b[ro + 3] == plan::KIND_PATH_HEADER => b[ro + plan::RECORD_PREFIX + r.below(2)] = r.below(4) as u8,
        _ => put_u16(b, ro + 4, r.below(plan::MAX_SCENE as usize) as u16),
    }
}

fn length_mutate(r: &mut Prng, m: &Manifest, bases: &[Vec<u8>], i: usize) -> Vec<u8> {
    let rs = plan::record_size(m);
    let maxp = &bases[bases.len() - 1];
    let k = i % 250;
    if k < 2 {
        // Around the 128 KiB cap: the max plan plus 0..=R+1 trailing bytes.
        let mut b = maxp.clone();
        let extra = r.below(plan::MAX_FILE - b.len() + rs + 2);
        b.extend((0..extra).map(|_| r.byte()));
        b
    } else if k < 3 {
        // Exactly at / one over / far over the cap.
        let mut b = maxp.clone();
        let target = [plan::MAX_FILE, plan::MAX_FILE + 1, plan::MAX_FILE + 1 + r.below(4096)][r.below(3)];
        b.resize(target, 0);
        b
    } else if k < 28 {
        let mut b = pick_small(r, bases);
        b.truncate(HEADER_BOUNDARIES[r.below(HEADER_BOUNDARIES.len())]);
        b
    } else if k < 78 {
        let mut b = pick_small(r, bases);
        let n = 1 + r.below(b.len() - 1);
        b.truncate(n);
        b
    } else if k < 128 {
        let mut b = pick_small(r, bases);
        for _ in 0..1 + r.below(rs + 1) {
            b.push(r.byte());
        }
        b
    } else if k < 168 {
        // Drop whole records and fix the count (accepted when count >= 1).
        let mut b = pick_small(r, bases);
        let count = (b.len() - plan::HEADER_SIZE) / rs;
        let drop = r.below(count + 1);
        b.truncate(b.len() - drop * rs);
        put_u32(&mut b, 16, (count - drop) as u32);
        b
    } else if k < 208 {
        // Duplicate a record and fix the count (accepted while <= MAX_RECORDS).
        let mut b = pick_small(r, bases);
        let count = (b.len() - plan::HEADER_SIZE) / rs;
        let j = r.below(count);
        let rec = b[plan::HEADER_SIZE + j * rs..plan::HEADER_SIZE + (j + 1) * rs].to_vec();
        b.extend_from_slice(&rec);
        put_u32(&mut b, 16, (count + 1) as u32);
        b
    } else {
        let mut b = pick_small(r, bases);
        let n = r.below(plan::HEADER_SIZE);
        b.truncate(n);
        b
    }
}

fn container(class: char, inputs: &[(PlanCode, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.push(class as u8);
    out.extend_from_slice(&[0; 3]);
    out.extend_from_slice(&(inputs.len() as u32).to_le_bytes());
    for (code, b) in inputs {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&(*code as u16).to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(b);
    }
    out
}

/// One stored corpus input: `(expected code, bytes)`.
pub type Input = (u16, Vec<u8>);

/// Parse a container back: `(class, [(code, input)])`.
pub fn parse_container(b: &[u8]) -> Option<(char, Vec<Input>)> {
    if b.len() < 20 || &b[0..8] != MAGIC || b[8..12] != 1u32.to_le_bytes() || b[13..16] != [0; 3] {
        return None;
    }
    let class = b[12] as char;
    let count = u32::from_le_bytes(b[16..20].try_into().ok()?) as usize;
    let mut o = 20usize;
    let mut v = Vec::with_capacity(count);
    for _ in 0..count {
        let len = u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize;
        let code = u16::from_le_bytes(b.get(o + 4..o + 6)?.try_into().ok()?);
        let data = b.get(o + 8..o.checked_add(8)?.checked_add(len)?)?.to_vec();
        o += 8 + len;
        v.push((code, data));
    }
    (o == b.len()).then_some((class, v))
}

/// Generate the corpus (deterministic).
pub fn generate(m: &Manifest) -> Corpus {
    let bases = base_plans(m);
    let seeds = seeds();
    let mut files = Vec::new();
    let mut histogram: BTreeMap<PlanCode, usize> = BTreeMap::new();
    let mut reencode_failures = 0;
    let mut h = Sha256::new();
    for class in CLASSES {
        let mut r = Prng::new(*seeds.get(&class).expect("a seed per class"));
        let mut inputs = Vec::with_capacity(CLASS_SIZE);
        for i in 0..CLASS_SIZE {
            let b = match class {
                'a' => {
                    let mut b = pick_small(&mut r, &bases);
                    raw_mutate(&mut r, &mut b);
                    b
                }
                'b' => {
                    let mut b = pick_small(&mut r, &bases);
                    raw_mutate(&mut r, &mut b);
                    fix_crc(&mut b);
                    b
                }
                'c' => {
                    let mut b = pick_small(&mut r, &bases);
                    typed_mutate(&mut r, m, &mut b);
                    fix_crc(&mut b);
                    b
                }
                _ => {
                    let mut b = length_mutate(&mut r, m, &bases, i);
                    fix_crc(&mut b);
                    b
                }
            };
            let code = match decode(&b, m) {
                Ok(p) => {
                    if encode_raw(&p, m) != b {
                        reencode_failures += 1;
                    }
                    PlanCode::Ok
                }
                Err(c) => c,
            };
            *histogram.entry(code).or_default() += 1;
            inputs.push((code, b));
        }
        let f = container(class, &inputs);
        h.update(&f);
        files.push((class, f));
    }
    Corpus { files, histogram, reencode_failures, digest: h.finalize().into() }
}

/// Refuse `CORPUS_DIGEST` unless the corpus digest equals `expected_hex`.
pub fn verify_digest(c: &Corpus, expected_hex: &str) -> Result<(), PackErr> {
    if c.digest_hex() != expected_hex.trim() {
        return err(Code::CorpusDigest, "the generated corpus does not match corpus.sha256");
    }
    Ok(())
}

/// `pack corpus --out`: generate, check the digest against `expected_hex`
/// **before** any staging folder is made, then write the four `.lbcorpus`
/// files through `mbench_detect::out` (guarded; never into a package tree).
pub fn write_out(out_dir: &Path, roots: &[PathBuf], m: &Manifest, expected_hex: &str) -> Result<Vec<PathBuf>, PackErr> {
    let c = generate(m);
    verify_digest(&c, expected_hex)?;
    let mut st = mbench_detect::out::create_staging(out_dir, roots).map_err(|e| PackErr::new(Code::CorpusOut, format!("{e:?}")))?;
    for (class, bytes) in &c.files {
        if let Err(e) = st.write(&Corpus::file_name(*class), bytes) {
            st.discard();
            return err(Code::CorpusOut, format!("{e:?}"));
        }
    }
    st.promote().map(|p| p.files).map_err(|e| PackErr::new(Code::CorpusOut, format!("{e:?}")))
}

/// Percent-encoding of one raw env value in `env-cases`: `0-9a-zA-Z` stay,
/// every other byte (NUL included) is `%XX`; `absent` for no value.
pub fn env_cell(v: Option<&str>) -> String {
    match v {
        None => "absent".into(),
        Some(s) => s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect(),
    }
}

/// The `env-cases` table (SECV13-4, SECV14-14): one case per line,
/// `name \t plan hex \t LBENCH_PLAN_SHA256 \t LBENCH_PLAN_NONCE \t event 0|1 \t now_ms \t build_ts \t manifest_hash hex \t expected code`,
/// the two env values as raw text ([`env_cell`]), parsed by the reference
/// [`crate::plan::check_env_raw`] exactly as the C Director parses them.
pub fn env_cases(m: &Manifest) -> String {
    use crate::plan::{check_env_raw, EnvRaw};
    let bases = base_plans(m);
    let good = bases[2].clone();
    let p = decode(&good, m).expect("base");
    let hex = crate::manifest::hex;
    let sha = |b: &[u8]| -> String { hex(&Sha256::digest(b)) };
    let base_env = EnvRaw { plan_sha256: Some(sha(&good)), env_nonce: Some(hex(&p.nonce)), event_exists: true, now_ms: p.issued_at_ms + 1000, build_ts: m.pe_timestamp, manifest_hash: m.sha256 };
    let variant = |f: &dyn Fn(&mut Plan)| -> Vec<u8> {
        let mut q = p.clone();
        f(&mut q);
        encode_raw(&q, m)
    };
    let mut cases: Vec<(String, Vec<u8>, EnvRaw)> = Vec::new();
    let mut add = |name: &str, b: Vec<u8>, e: EnvRaw| cases.push((name.to_string(), b, e));
    add("pass", good.clone(), base_env.clone());
    add("e1-digest-mismatch", good.clone(), EnvRaw { plan_sha256: Some("11".repeat(32)), ..base_env.clone() });
    let flipped = variant(&|q| q.offline_asserted ^= 1);
    add("e1-offline-flag-flipped", flipped, base_env.clone());
    add("e2-nonce-absent", good.clone(), EnvRaw { env_nonce: None, ..base_env.clone() });
    add("e2-nonce-other", good.clone(), EnvRaw { env_nonce: Some("33".repeat(16)), ..base_env.clone() });
    add("e3-event-missing", good.clone(), EnvRaw { event_exists: false, ..base_env.clone() });
    add("e4-not-yet", good.clone(), EnvRaw { now_ms: p.issued_at_ms - plan::CLOCK_SKEW_MS - 1, ..base_env.clone() });
    add("e4-skew-edge-pass", good.clone(), EnvRaw { now_ms: p.issued_at_ms - plan::CLOCK_SKEW_MS, ..base_env.clone() });
    add("e4-expired", good.clone(), EnvRaw { now_ms: p.expiry_ms, ..base_env.clone() });
    add("e4-last-ms-pass", good.clone(), EnvRaw { now_ms: p.expiry_ms - 1, ..base_env.clone() });
    add("e5-wrong-build", good.clone(), EnvRaw { build_ts: m.pe_timestamp + 1, ..base_env.clone() });
    add("e5-wrong-manifest", good.clone(), EnvRaw { manifest_hash: [0x22; 32], ..base_env.clone() });
    let no_probe = variant(&|q| q.probe_enabled = 0);
    add("e6-proof-too-low", no_probe.clone(), EnvRaw { plan_sha256: Some(sha(&no_probe)), ..base_env.clone() });
    let offline0 = variant(&|q| q.offline_asserted = 0);
    add("e7-offline-unasserted", offline0.clone(), EnvRaw { plan_sha256: Some(sha(&offline0)), ..base_env.clone() });
    // E8: nine explosions on one frame (structurally valid, over budget).
    let full = decode(&bases[0], m).expect("base");
    let ex = full.records.iter().find(|r| r.budget == crate::manifest::Budget::Explosion as u8).expect("probe-a has an explosion").clone();
    let over = variant(&|q| q.records = vec![ex.clone(); 9]);
    add("e8-effect-budget", over.clone(), EnvRaw { plan_sha256: Some(sha(&over)), ..base_env.clone() });
    let four = variant(&|q| q.records = vec![ex.clone(); 4]);
    add("e8-budget-edge-pass", four.clone(), EnvRaw { plan_sha256: Some(sha(&four)), ..base_env.clone() });
    // SECV14-14: malformed env values, each with its exact code.
    let s = sha(&good);
    let n = hex(&p.nonce);
    let nul = |v: &str| format!("{}\0{}", &v[..v.len() / 2], &v[v.len() / 2 + 1..]);
    add("e1-sha-absent", good.clone(), EnvRaw { plan_sha256: None, ..base_env.clone() });
    add("e1-sha-short", good.clone(), EnvRaw { plan_sha256: Some(s[..63].to_string()), ..base_env.clone() });
    add("e1-sha-long", good.clone(), EnvRaw { plan_sha256: Some(format!("{s}0")), ..base_env.clone() });
    add("e1-sha-uppercase", good.clone(), EnvRaw { plan_sha256: Some(s.to_uppercase()), ..base_env.clone() });
    add("e1-sha-nonhex", good.clone(), EnvRaw { plan_sha256: Some(format!("{}g", &s[..63])), ..base_env.clone() });
    add("e1-sha-oversize", good.clone(), EnvRaw { plan_sha256: Some(format!("{s}{s}")), ..base_env.clone() });
    add("e1-sha-embedded-nul", good.clone(), EnvRaw { plan_sha256: Some(nul(&s)), ..base_env.clone() });
    add("e2-nonce-short", good.clone(), EnvRaw { env_nonce: Some(n[..31].to_string()), ..base_env.clone() });
    add("e2-nonce-long", good.clone(), EnvRaw { env_nonce: Some(format!("{n}0")), ..base_env.clone() });
    add("e2-nonce-uppercase", good.clone(), EnvRaw { env_nonce: Some(n.to_uppercase()), ..base_env.clone() });
    add("e2-nonce-nonhex", good.clone(), EnvRaw { env_nonce: Some(format!("{} ", &n[..31])), ..base_env.clone() });
    add("e2-nonce-oversize", good.clone(), EnvRaw { env_nonce: Some(n.repeat(6)), ..base_env.clone() });
    add("e2-nonce-embedded-nul", good.clone(), EnvRaw { env_nonce: Some(nul(&n)), ..base_env.clone() });
    // SECV14-9 (PV14-4): exact budget boundaries, each through check_env.
    for (name, recs) in budget_fixtures(m) {
        let b = variant(&|q| q.records = recs.clone());
        add(&name, b.clone(), EnvRaw { plan_sha256: Some(sha(&b)), ..base_env.clone() });
    }
    let mut s = String::from("# lbench env-cases/2: name\\tplan\\tLBENCH_PLAN_SHA256\\tLBENCH_PLAN_NONCE\\tevent\\tnow_ms\\tbuild_ts\\tmanifest_hash\\texpected (env values percent-encoded; absent = unset)\n");
    for (name, b, e) in cases {
        let p = decode(&b, m).expect("env cases are structurally valid");
        let code = match check_env_raw(&b, &p, m, &e) {
            Ok(()) => PlanCode::Ok,
            Err(c) => c,
        };
        s.push_str(&format!("{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", hex(&b), env_cell(e.plan_sha256.as_deref()), env_cell(e.env_nonce.as_deref()), e.event_exists as u8, e.now_ms, e.build_ts, hex(&e.manifest_hash), code.as_str()));
    }
    s
}

/// The SECV14-9 static budget boundary fixtures (PV14-4), as record lists
/// cut from the `probe-a` corpus base plan: `(name, records)`. Names end in
/// `-pass` when the plan is within budget, else in `-over`.
pub fn budget_fixtures(m: &Manifest) -> Vec<(String, Vec<plan::Record>)> {
    use crate::manifest::Budget;
    let full = decode(&base_plans(m)[0], m).expect("base");
    let pick = |b: Budget| full.records.iter().find(|r| r.budget == b as u8).expect("probe-a has one of each budget class").clone();
    let (ex, fire, spawn) = (pick(Budget::Explosion), pick(Budget::Fire), pick(Budget::Spawn));
    let plain = full.records.iter().find(|r| r.budget == Budget::None as u8 && r.every_frames == 0).expect("a non-budget record").clone();
    // MO-4 (SECMO4-2): an explosion or fire record is timed by at_ms (frames at
    // BUDGET_FPS rounded up, at least 1 ms), at_frame 0; others by at_frame.
    let at = |r: &plan::Record, scene: u16, frame: u32| {
        if plan::fx_budget(r.budget) {
            plan::Record { scene, at_frame: 0, at_ms: ((u64::from(frame) * 1000).div_ceil(u64::from(plan::BUDGET_FPS)).max(1)) as u32, ..r.clone() }
        } else {
            plan::Record { scene, at_frame: frame, ..r.clone() }
        }
    };
    let fires = |per_scene: &[usize]| -> Vec<plan::Record> { per_scene.iter().enumerate().flat_map(|(s, &n)| (0..n).map(move |i| (s, i))).map(|(s, i)| at(&fire, s as u16, i as u32 * 10)).collect() };
    let spawns = |per_scene: &[usize]| -> Vec<plan::Record> { per_scene.iter().enumerate().flat_map(|(s, &n)| (0..n).map(move |i| (s, i))).map(|(s, i)| at(&spawn, s as u16, i as u32 * plan::SPAWN_GAP_FRAMES)).collect() };
    let mut v: Vec<(String, Vec<plan::Record>)> = vec![
        ("e8-fires-scene-2-pass".into(), fires(&[2])),
        ("e8-fires-scene-3-over".into(), fires(&[3])),
        ("e8-fires-plan-8-pass".into(), fires(&[2, 2, 2, 2])),
        ("e8-fires-plan-9-over".into(), fires(&[2, 2, 2, 2, 1])),
        // MO-4 (SECMO4-5): max_children is pinned to 0 (f32 0 0).
        ("e8-fires-max-children-0-pass".into(), vec![at(&fire, 0, 0), at(&fire, 0, 10)]),
        ("e8-spawns-scene-16-pass".into(), spawns(&[16])),
        ("e8-spawns-scene-17-over".into(), spawns(&[17])),
        ("e8-spawns-plan-460-pass".into(), spawns(&[[16; 28].as_slice(), &[12]].concat())),
        ("e8-spawns-plan-461-over".into(), spawns(&[[16; 28].as_slice(), &[13]].concat())),
    ];
    let mut cross: Vec<plan::Record> = (0..4).map(|_| at(&ex, 0, 0)).chain((0..4).map(|_| at(&ex, 0, 1))).collect();
    cross.push(at(&plain, 0, 100));
    let mut over = cross.clone();
    over.push(at(&ex, 1, 0));
    let mut pass = cross;
    pass.push(at(&ex, 1, 2_301));
    v.push(("e8-explosions-cross-scene-over".into(), over));
    v.push(("e8-explosions-cross-scene-pass".into(), pass));
    // MO-4 (SECMO4-2), D6: at most 48 explosions per plan (300 frames apart: <= 8 live).
    let spaced = |n: u32| -> Vec<plan::Record> { (0..n).map(|i| at(&ex, 0, i * 300)).collect() };
    v.push(("e8-explosions-plan-48-pass".into(), spaced(48)));
    v.push(("e8-explosions-plan-49-over".into(), spaced(49)));
    v
}

/// V1-5b.1 (SECV15B1-4): the `v15b1-cases` edge vectors. One LF-terminated
/// ASCII line per vector, `name \t plan hex \t expected code name`; each plan
/// is the valid `ld3-smoke` base plan (plus one valid `cam_rot` record in
/// scene 0, the only `v3 rot` cell; BUILD-DECISION-2) with exactly one cell,
/// or one half of a `V3_XY` cell, changed. The expected code is the Rust
/// decoder's (`OK` or a `PlanCode` name). The C Director replays the file
/// (`director/tests/test_main.c`).
pub fn v15b1_cases(m: &Manifest) -> String {
    let files = crate::testpacks::files(&crate::testpacks::LD3_SMOKE).expect("ld3-smoke files");
    let c = compile(&files, m, crate::vocab::builtin(), &ProbeMode::On { step: ProbeStep::LD3Smoke }).expect("ld3-smoke compiles");
    let e = encode(&c, m, &EncodeParams { nonce: BASE_NONCE, issued_at_ms: BASE_ISSUED_AT_MS, offline_asserted: true }).expect("ld3-smoke encodes");
    let mut base = decode(&e.bytes, m).expect("ld3-smoke decodes");
    let rot = m.entry("cam_rot").expect("cam_rot");
    let mut rot_cells = vec![0u64; m.k];
    rot_cells[1] = u64::from(0.5f32.to_bits()) | (u64::from((-0.25f32).to_bits()) << 32);
    rot_cells[2] = u64::from(1.0f32.to_bits());
    rot_cells[3] = 2;
    base.records.push(plan::Record { index: rot.index.expect("cam_rot is executable"), budget: rot.budget as u8, kind: plan::KIND_ACTION, scene: 0, every_frames: 0, native_id: rot.native_id, at_frame: 0, at_ms: 0, cells: rot_cells });
    assert_eq!(decode(&encode_raw(&base, m), m), Ok(base.clone()), "the v15b1 base plan decodes");
    let rec = |action: &str| base.records.iter().position(|r| m.exec(r.index as usize).is_some_and(|x| x.action == action)).expect("record");
    let (tp, hd, cr) = (rec("teleport"), rec("heading"), rec("cam_rot"));
    let mut out = String::new();
    let mut add = |name: String, ri: usize, cell: usize, v: u64| {
        let mut p = base.clone();
        p.records[ri].cells[cell] = v;
        let b = encode_raw(&p, m);
        let code = match decode(&b, m) {
            Ok(_) => PlanCode::Ok,
            Err(c) => c,
        };
        out.push_str(&format!("{name}\t{}\t{}\n", crate::manifest::hex(&b), code.as_str()));
    };
    // f32 edge values for bounds [lo, hi] (bits; lo negative, hi positive).
    let edges = |lo: u32, hi: u32| -> Vec<(&'static str, u32)> {
        vec![
            ("nan", 0x7FC0_0000),
            ("pinf", 0x7F80_0000),
            ("ninf", 0xFF80_0000),
            ("subnormal", 0x0000_0001),
            ("neg-subnormal", 0x8000_0001),
            ("pzero", 0x0000_0000),
            ("nzero", 0x8000_0000),
            ("lo", lo),
            ("lo-out-1ulp", lo + 1),
            ("lo-in-1ulp", lo - 1),
            ("hi", hi),
            ("hi-out-1ulp", hi + 1),
            ("hi-in-1ulp", hi - 1),
        ]
    };
    let cur = |ri: usize, c: usize| base.records[ri].cells[c];
    for (dname, ri, xy) in [("world", tp, 2usize), ("rot", cr, 1usize)] {
        let d = &V3_DOMAINS[if dname == "world" { 0 } else { 1 }];
        let v = cur(ri, xy);
        for (en, bits) in edges(d.lo[0], d.hi[0]) {
            add(format!("v3xy-{dname}-x-{en}"), ri, xy, (v & 0xFFFF_FFFF_0000_0000) | u64::from(bits));
        }
        for (en, bits) in edges(d.lo[1], d.hi[1]) {
            add(format!("v3xy-{dname}-y-{en}"), ri, xy, (v & 0xFFFF_FFFF) | (u64::from(bits) << 32));
        }
        for (en, bits) in edges(d.lo[2], d.hi[2]) {
            add(format!("v3z-{dname}-{en}"), ri, xy + 1, u64::from(bits));
        }
        let z = cur(ri, xy + 1);
        add(format!("v3z-{dname}-high-bytes"), ri, xy + 1, z | (1u64 << 40));
        add(format!("v3z-{dname}-bad-and-high-bytes"), ri, xy + 1, 0x7FC0_0000u64 | (1u64 << 40));
    }
    for (en, bits) in edges(RAD_BOUND_BITS | 0x8000_0000, RAD_BOUND_BITS) {
        add(format!("rad-{en}"), hd, 2, u64::from(bits));
    }
    let h = cur(hd, 2);
    add("rad-high-bytes".into(), hd, 2, h | (1u64 << 56));
    add("rad-bad-and-high-bytes".into(), hd, 2, 0x7F80_0000u64 | (1u64 << 56));
    for (rname, ri) in [("teleport", tp), ("heading", hd)] {
        add(format!("entity-lo-{rname}-low"), ri, 0, 1);
        add(format!("entity-lo-{rname}-high"), ri, 0, 1u64 << 32);
        add(format!("entity-hi-{rname}-low"), ri, 1, 1);
        add(format!("entity-hi-{rname}-high"), ri, 1, 1u64 << 63);
    }
    add("base-ok".into(), tp, 0, 0);
    out.push_str(&world_cases(m));
    out
}

/// MO-3 (SECMO3-9, -10): the density domain and every-frame vectors, on the
/// valid `world-a` plan: per density native and the cap, the f32 edges of its
/// own domain (one ulp out on each side, NaN, infinities, subnormals, -0.0
/// plus 1 ulp); an every-frame record with a trigger frame or time
/// (`PLAN_RECORD`). Names start with `mo3-`.
fn world_cases(m: &Manifest) -> String {
    let base = world_base(m);
    let mut out = String::new();
    let mut add = |name: String, p: &Plan| {
        let b = encode_raw(p, m);
        let code = match decode(&b, m) {
            Ok(_) => PlanCode::Ok,
            Err(c) => c,
        };
        out.push_str(&format!("{name}\t{}\t{}\n", crate::manifest::hex(&b), code.as_str()));
    };
    let find = |a: &str| base.records.iter().position(|r| m.exec(r.index as usize).is_some_and(|x| x.action == a)).expect("world-a record");
    for a in ["density_peds", "density_vehicles", "density_random_vehicles", "density_parked", "density_scenario", "density_ambient_peds", "density_cap"] {
        let ri = find(a);
        let (lo, hi) = match m.entry(a).expect("entry").args[0] {
            crate::manifest::ArgShape::F32 { lo, hi } => ((lo as f32).to_bits(), (hi as f32).to_bits()),
            _ => unreachable!("density natives are f32"),
        };
        let lo_out = if lo == 0 { 0x8000_0001 } else { lo - 1 };
        for (en, bits) in [("nan", 0x7FC0_0000u32), ("pinf", 0x7F80_0000), ("ninf", 0xFF80_0000), ("subnormal", 0x0000_0001), ("nzero", 0x8000_0000), ("lo", lo), ("lo-out-1ulp", lo_out), ("hi", hi), ("hi-out-1ulp", hi + 1)] {
            let mut p = base.clone();
            p.records[ri].cells[0] = u64::from(bits);
            add(format!("mo3-{a}-{en}"), &p);
        }
        let mut p = base.clone();
        p.records[ri].cells[0] |= 1u64 << 40;
        add(format!("mo3-{a}-high-bytes"), &p);
    }
    let ri = find("density_peds");
    for (en, f, ms) in [("at-frame", 1u32, 0u32), ("at-ms", 0, 1), ("both", 7, 7)] {
        let mut p = base.clone();
        p.records[ri].at_frame = f;
        p.records[ri].at_ms = ms;
        add(format!("mo3-every-{en}"), &p);
    }
    add("mo3-base-ok".into(), &base);
    out.push_str(&fx_cases(m));
    out
}

/// MO-4 (SECMO4-2, -5): decoder vectors from the valid `fx-a` plan: the fx
/// trigger rule (at_ms 0, at_frame set, at_ms past the window cap), the tag
/// enum (index 3 and up: grenade/car/bullet only), the pinned damage, shake,
/// fire scale and max_children cells, the fire's null string cell. Names
/// start with `mo4-`.
fn fx_cases(m: &Manifest) -> String {
    let base = fx_base(m);
    let mut out = String::new();
    let mut add = |name: &str, p: &Plan| {
        let b = encode_raw(p, m);
        let code = match decode(&b, m) {
            Ok(_) => PlanCode::Ok,
            Err(c) => c,
        };
        out.push_str(&format!("mo4-{name}\t{}\t{}\n", crate::manifest::hex(&b), code.as_str()));
    };
    let find = |a: &str| base.records.iter().position(|r| m.exec(r.index as usize).is_some_and(|x| x.action == a)).expect("fx-a record");
    let (ex, fi) = (find("explosion"), find("fire"));
    let mut cell = |name: &str, ri: usize, c: usize, v: u64| {
        let mut p = base.clone();
        p.records[ri].cells[c] = v;
        add(name, &p);
    };
    // The tag cell is the `explosion_tag` enum index (0 grenade, 1 car, 2 bullet);
    // raw tag numbers never reach the plan, so tags 1, 13, 14 are unrepresentable
    // and every index past 2 is refused.
    for v in [1u64, 2, 3, 13, 14] {
        cell(&format!("explosion-tag-index-{v}"), ex, 2, v);
    }
    for (n, v) in [("damage-0.5", 0.5f32), ("damage-2", 2.0), ("damage-0", 0.0)] {
        cell(&format!("explosion-{n}"), ex, 3, u64::from(v.to_bits()));
    }
    cell("explosion-damage-1", ex, 3, u64::from(1.0f32.to_bits()));
    cell("explosion-shake-1", ex, 6, u64::from(1.0f32.to_bits()));
    cell("fire-max-children-1", fi, 2, u64::from(1.0f32.to_bits()));
    cell("fire-max-children-25", fi, 2, u64::from(25.0f32.to_bits()));
    cell("fire-string-cell", fi, 3, 1);
    cell("fire-scale-2", fi, 4, u64::from(2.0f32.to_bits()));
    let mut when = |name: &str, ri: usize, f: u32, ms: u32| {
        let mut p = base.clone();
        p.records[ri].at_frame = f;
        p.records[ri].at_ms = ms;
        add(name, &p);
    };
    for (who, ri) in [("explosion", ex), ("fire", fi)] {
        when(&format!("{who}-at-ms-0"), ri, 0, 0);
        when(&format!("{who}-at-frame"), ri, 240, 3000);
        when(&format!("{who}-at-ms-1"), ri, 0, 1);
        when(&format!("{who}-at-ms-max"), ri, 0, plan::FX_MAX_AT_MS);
        when(&format!("{who}-at-ms-over"), ri, 0, plan::FX_MAX_AT_MS + 1);
    }
    let mut p = base.clone();
    p.records[ex].every_frames = 1;
    add("explosion-every", &p);
    add("base-ok", &base);
    out.push_str(&spawn_cases(m));
    out
}

/// R20 S3a (SECST-10): decoder vectors from the valid `spawn-a` plan's vehicle
/// spawn record: the model index (past the list), the pinned bool, the
/// Director-owned pose (v3 world x/z, rad heading, high bytes), a cell past the
/// pose, an every-frame spawn. Names start with `s3a-`.
fn spawn_cases(m: &Manifest) -> String {
    let base = spawn_base(m);
    let mut out = String::new();
    let ri = base.records.iter().position(|r| m.exec(r.index as usize).is_some_and(|x| x.action == "spawn_vehicle")).expect("spawn-a spawn record");
    let mut add = |name: &str, f: &dyn Fn(&mut plan::Record)| {
        let mut p = base.clone();
        f(&mut p.records[ri]);
        let b = encode_raw(&p, m);
        let code = match decode(&b, m) {
            Ok(_) => PlanCode::Ok,
            Err(c) => c,
        };
        out.push_str(&format!("s3a-{name}\t{}\t{}\n", crate::manifest::hex(&b), code.as_str()));
    };
    add("model-index-3", &|r| r.cells[0] = 3);
    add("model-index-1", &|r| r.cells[0] = 1);
    add("model-high-bytes", &|r| r.cells[0] |= 1u64 << 40);
    add("bool-2", &|r| r.cells[1] = 2);
    add("pose-x-nan", &|r| r.cells[2] = (r.cells[2] & 0xFFFF_FFFF_0000_0000) | 0x7FC0_0000);
    add("pose-x-out", &|r| r.cells[2] = (r.cells[2] & 0xFFFF_FFFF_0000_0000) | u64::from(20001.0f32.to_bits()));
    add("pose-z-high-bytes", &|r| r.cells[3] |= 1u64 << 40);
    add("pose-z-zero", &|r| r.cells[3] = 0);
    add("heading-over", &|r| r.cells[4] = u64::from(7.0f32.to_bits()));
    add("heading-high-bytes", &|r| r.cells[4] |= 1u64 << 56);
    add("cell-5", &|r| r.cells[5] = 1);
    add("every", &|r| r.every_frames = 1);
    add("base-ok", &|_| {});
    out
}

/// V1-8 (SECMO-3): one `motion-cases` vector: `(name, plan bytes, Rust code)`.
pub type MotionCase = (String, Vec<u8>, PlanCode);

/// V1-8 (SECMO-3, -8, -9): the `motion-cases` edge vectors, built from the
/// valid `motion-a` plan (scene 1: a linear pan, scene 2: a centripetal
/// dolly with focus), each with one targeted change. The expected code is
/// the Rust decoder's. The C Director replays the file
/// (`director/tests/test_main.c`).
pub fn motion_case_list(m: &Manifest) -> Vec<MotionCase> {
    let base = motion_base(m);
    let hdr = |s: u16| base.records.iter().position(|r| r.scene == s && r.kind == plan::KIND_PATH_HEADER).expect("a path header");
    let (hp, hd) = (hdr(1), hdr(2));
    let key = |h: usize, i: usize, j: usize| h + 1 + 3 * i + j;
    let idx = |a: &str| base.records.iter().position(|r| r.kind == plan::KIND_ACTION && r.scene == 2 && m.exec(r.index as usize).is_some_and(|e| e.action == a)).expect("record");
    let entry = |a: &str| m.entry(a).expect("entry").clone();
    let as_action = |r: &plan::Record, a: &str| {
        let e = entry(a);
        plan::Record { index: e.index.expect("executable"), budget: e.budget as u8, native_id: e.native_id, ..r.clone() }
    };
    let mut out: Vec<MotionCase> = Vec::new();
    let mut add = |name: &str, p: &Plan| {
        let b = encode_raw(p, m);
        let code = match decode(&b, m) {
            Ok(_) => PlanCode::Ok,
            Err(c) => c,
        };
        out.push((name.to_string(), b, code));
    };
    let with = |f: &dyn Fn(&mut Vec<plan::Record>)| -> Plan {
        let mut p = base.clone();
        f(&mut p.records);
        p
    };
    let knot = |c: u64| f32::from_bits(c as u32);
    let kc = plan::PATH_KNOT_CELL_OF_COORD;
    add("base-ok", &base);
    for k in [3u8, 4, 127, 255] {
        add(&format!("kind-{k}-on-key"), &with(&|r| r[key(hd, 1, 0)].kind = k));
        add(&format!("kind-{k}-on-action"), &with(&|r| r[0].kind = k));
    }
    add("kind-1-on-action", &with(&|r| r[0].kind = plan::KIND_PATH_KEY));
    add("kind-2-on-action", &with(&|r| r[0].kind = plan::KIND_PATH_HEADER));
    // v0.3: the settle record (kind 3, names teleport, cell 0 = min | max << 8).
    let sd = base.records.iter().position(|r| r.scene == 2 && r.kind == plan::KIND_SETTLE).expect("a settle record");
    add("settle-not-teleport", &with(&|r| r[sd] = as_action(&r[sd], "heading")));
    add("settle-at-ms-1", &with(&|r| r[sd].at_ms = 1));
    add("settle-at-frame-1", &with(&|r| r[sd].at_frame = 1));
    add("settle-every-frames-1", &with(&|r| r[sd].every_frames = 1));
    add("settle-min-over-max", &with(&|r| r[sd].cells[0] = plan::settle_cell(21, 20)));
    add("settle-max-61", &with(&|r| r[sd].cells[0] = plan::settle_cell(10, 61)));
    add("settle-max-60", &with(&|r| r[sd].cells[0] = plan::settle_cell(0, 60)));
    add("settle-cell0-pad", &with(&|r| r[sd].cells[0] |= 1 << 16));
    add("settle-cell1-pad", &with(&|r| r[sd].cells[1] = 1));
    add("settle-twice", &with(&|r| {
        let d = r[sd].clone();
        r.insert(sd + 1, d);
    }));
    add("settle-none", &with(&|r| {
        r.remove(sd);
    }));
    add("key-every-frames-1", &with(&|r| r[key(hd, 1, 2)].every_frames = 1));
    add("key-at-frame-1", &with(&|r| r[key(hd, 1, 1)].at_frame = 1));
    add("key-non-camera-index", &with(&|r| r[key(hd, 1, 0)] = as_action(&r[key(hd, 1, 0)], "teleport")));
    add("key-cam-active-index", &with(&|r| r[key(hd, 1, 2)] = as_action(&r[key(hd, 1, 2)], "cam_active")));
    add("header-not-cam-create", &with(&|r| r[hd] = as_action(&r[hd], "cam_coord")));
    add("header-at-ms-1", &with(&|r| r[hd].at_ms = 1));
    add("header-every-frames-1", &with(&|r| r[hd].every_frames = 1));
    add("header-at-frame-1", &with(&|r| r[hd].at_frame = 1));
    add("keys-unsorted", &with(&|r| {
        for j in 0..3 {
            let (a, b) = (r[key(hd, 1, j)].at_ms, r[key(hd, 2, j)].at_ms);
            r[key(hd, 1, j)].at_ms = b;
            r[key(hd, 2, j)].at_ms = a;
        }
    }));
    add("keys-duplicate-time", &with(&|r| {
        for j in 0..3 {
            r[key(hd, 2, j)].at_ms = r[key(hd, 1, j)].at_ms;
        }
    }));
    add("key-first-not-zero", &with(&|r| {
        for j in 0..3 {
            r[key(hd, 0, j)].at_ms = 1;
        }
    }));
    add("key-time-mismatch-rot", &with(&|r| r[key(hd, 1, 1)].at_ms += 1));
    add("key-time-mismatch-fov", &with(&|r| r[key(hd, 3, 2)].at_ms -= 1));
    add("key-order-swapped", &with(&|r| r.swap(key(hd, 1, 0), key(hd, 1, 1))));
    add("header-without-camera", &with(&|r| {
        r.remove(idx("cam_create"));
    }));
    add("two-headers", &with(&|r| {
        let h = r[hd].clone();
        r.insert(key(hd, 5, 0), h);
    }));
    add("header-before-camera", &with(&|r| {
        let h = r.remove(hd);
        let c = idx("cam_create");
        r.insert(c, h);
    }));
    let cnt = |n: u64| move |r: &mut Vec<plan::Record>| r[hd].cells[0] = (r[hd].cells[0] & 0xFFFF) | (n << 16);
    add("header-count-0", &with(&cnt(0)));
    add("header-count-1", &with(&cnt(1)));
    add("header-count-max-plus-1", &with(&cnt(u64::from(plan::PATH_MAX_KEYS) + 1)));
    add("header-count-short", &with(&cnt(4)));
    add("header-count-long", &with(&cnt(6)));
    add("header-interp-2", &with(&|r| r[hd].cells[0] = (r[hd].cells[0] & !0xFF) | 2));
    add("header-focus-2", &with(&|r| r[hd].cells[0] = (r[hd].cells[0] & !0xFF00) | (2 << 8)));
    add("header-high-bytes", &with(&|r| r[hd].cells[0] |= 1 << 40));
    add("header-cell1-nonzero", &with(&|r| r[hd].cells[1] = 1));
    add("header-cell8-nonzero", &with(&|r| r[hd].cells[m.k - 1] = 1 << 63));
    add("key-outside-block", &with(&|r| {
        let k = r.remove(key(hd, 4, 2));
        r.push(k);
    }));
    add("block-open-at-end", &with(&|r| r.truncate(key(hd, 3, 0))));
    add("block-cut-by-action", &with(&|r| {
        r.remove(key(hd, 2, 2));
    }));
    add("key-in-other-scene", &with(&|r| r[key(hd, 2, 1)].scene = 3));
    add("oneshot-fov-after-header", &with(&|r| {
        let mut f = r[key(hd, 0, 2)].clone();
        f.kind = plan::KIND_ACTION;
        r.insert(key(hd, 5, 0), f);
    }));
    add("cam-create-after-header", &with(&|r| {
        let c = r[idx("cam_create")].clone();
        r.insert(key(hd, 5, 0), c);
    }));
    add("oneshot-coord-before-header", &with(&|r| {
        let mut f = r[key(hd, 0, 0)].clone();
        f.kind = plan::KIND_ACTION;
        f.cells[kc] = 0;
        r.insert(hd, f);
    }));
    // SECMO-8: knots (scene 2 is centripetal, scene 1 linear).
    add("knot-equal", &with(&|r| r[key(hd, 2, 0)].cells[kc] = r[key(hd, 1, 0)].cells[kc]));
    add("knot-decreasing", &with(&|r| r[key(hd, 2, 0)].cells[kc] = u64::from((knot(r[key(hd, 1, 0)].cells[kc]) - 1.0).to_bits())));
    let k1 = knot(base.records[key(hd, 1, 0)].cells[kc]);
    let min = f32::from_bits(plan::PATH_KNOT_MIN_DELTA_BITS);
    let edge = k1 + min;
    add("knot-min-delta-edge", &with(&|r| r[key(hd, 2, 0)].cells[kc] = u64::from(edge.to_bits())));
    add("knot-min-delta-edge-minus-1ulp", &with(&|r| r[key(hd, 2, 0)].cells[kc] = u64::from(edge.to_bits() - 1)));
    add("knot-min-delta-edge-plus-1ulp", &with(&|r| r[key(hd, 2, 0)].cells[kc] = u64::from(edge.to_bits() + 1)));
    for (n, bits) in [("nan", 0x7FC0_0000u32), ("pinf", 0x7F80_0000), ("ninf", 0xFF80_0000), ("negative", (-1.0f32).to_bits()), ("subnormal", 1), ("over-max", plan::PATH_KNOT_MAX_BITS + 1)] {
        add(&format!("knot-{n}"), &with(&|r| r[key(hd, 3, 0)].cells[kc] = u64::from(bits)));
    }
    add("knot-max-last", &with(&|r| r[key(hd, 4, 0)].cells[kc] = u64::from(plan::PATH_KNOT_MAX_BITS)));
    add("knot-first-nonzero", &with(&|r| r[key(hd, 0, 0)].cells[kc] = u64::from(0.5f32.to_bits())));
    add("knot-first-neg-zero", &with(&|r| r[key(hd, 0, 0)].cells[kc] = 0x8000_0000));
    add("knot-high-bytes", &with(&|r| r[key(hd, 1, 0)].cells[kc] |= 1 << 33));
    add("linear-knot-nonzero", &with(&|r| r[key(hp, 1, 0)].cells[kc] = u64::from(1.0f32.to_bits())));
    add("knot-on-rot-key", &with(&|r| r[key(hd, 1, 1)].cells[kc] = u64::from(1.0f32.to_bits())));
    add("knot-on-oneshot-coord", &with(&|r| {
        let i = r.iter().position(|x| x.kind == plan::KIND_ACTION && m.exec(x.index as usize).is_some_and(|e| e.action == "cam_coord")).expect("static cam_coord");
        r[i].cells[kc] = u64::from(1.0f32.to_bits());
    }));
    // SECMO-9: the key-only rotkey domain (pan keys, unwrapped yaw).
    let yaw_hi = crate::manifest::ROTKEY_YAW_BOUND_BITS;
    for (n, bits) in [("hi", yaw_hi), ("hi-out-1ulp", yaw_hi + 1), ("lo", yaw_hi | 0x8000_0000), ("lo-out-1ulp", (yaw_hi | 0x8000_0000) + 1), ("3pi", (3.0f32 * std::f32::consts::PI).to_bits()), ("nan", 0x7FC0_0000)] {
        add(&format!("rotkey-yaw-{n}"), &with(&|r| r[key(hp, 2, 1)].cells[2] = u64::from(bits)));
    }
    add("rotkey-pitch-out-1ulp", &with(&|r| r[key(hp, 2, 1)].cells[1] = (r[key(hp, 2, 1)].cells[1] & 0xFFFF_FFFF_0000_0000) | u64::from(RAD_BOUND_BITS + 1)));
    add("rotkey-roll-out-1ulp", &with(&|r| r[key(hp, 2, 1)].cells[1] = (r[key(hp, 2, 1)].cells[1] & 0xFFFF_FFFF) | (u64::from(RAD_BOUND_BITS + 1) << 32)));
    add("action-rot-yaw-3pi", &with(&|r| {
        let i = r.iter().position(|x| x.kind == plan::KIND_ACTION && m.exec(x.index as usize).is_some_and(|e| e.action == "cam_rot")).expect("static cam_rot");
        r[i].cells[2] = u64::from((3.0f32 * std::f32::consts::PI).to_bits());
    }));
    add("key-coord-world-out", &with(&|r| r[key(hd, 1, 0)].cells[2] = u64::from(6000.0f32.to_bits())));
    add("key-fov-out", &with(&|r| r[key(hd, 1, 2)].cells[1] = u64::from(131.0f32.to_bits())));
    add("key-fov-cell2-pad", &with(&|r| r[key(hd, 1, 2)].cells[2] = 1));
    add("key-rot-cell5-pad", &with(&|r| r[key(hd, 1, 1)].cells[5] = 1));
    add("key-coord-cell5-pad", &with(&|r| r[key(hd, 1, 0)].cells[5] = 1));
    add("key-handle-nonzero", &with(&|r| r[key(hd, 1, 0)].cells[0] = 1));
    // The version byte: a v1 plan is refused before any record.
    let mut v1 = encode_raw(&base, m);
    v1[8..10].copy_from_slice(&1u16.to_le_bytes());
    fix_crc(&mut v1);
    let c = decode(&v1, m).err().unwrap_or(PlanCode::Ok);
    out.push(("version-1".into(), v1, c));
    out
}

/// V1-8: the `motion-cases` file text: one LF line per vector,
/// `name \t plan hex \t expected code name`.
pub fn motion_cases(m: &Manifest) -> String {
    motion_case_list(m).iter().map(|(n, b, c)| format!("{n}\t{}\t{}\n", crate::manifest::hex(b), c.as_str())).collect()
}
