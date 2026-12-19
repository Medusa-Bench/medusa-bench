// SPDX-License-Identifier: GPL-3.0-or-later
//! `lbench-plan/2` (SECV13-4; V1-8 SECMO-3 adds the record `kind` byte and
//! the camera-path records): the encoder, the Rust reference decoder and
//! the reference environment checks. `FORMAT.md` is the normative text; the
//! numeric refusal codes and the record layout are generated into the C
//! header from this module and the manifest.
//!
//! All length and offset arithmetic is checked (`checked_*`), and the
//! workspace never turns overflow checks off for `dev`/`test` (gate).

use crate::error::{Code, PackErr};
use crate::manifest::{cell_count, cell_layout, ArgShape, Budget, CellShape, Manifest, Proof, RAD_BOUND_BITS, V3_DOMAINS, V3_ROT, V3_ROTKEY};
use sha2::{Digest, Sha256};

pub const MAGIC: [u8; 8] = *b"LBPLAN\0\0";
/// V1-8 (SECMO-3): `lbench-plan/2`; a version-1 plan is `PLAN_VERSION`.
pub const VERSION: u16 = 2;
pub const HEADER_SIZE: usize = 128;
/// S-GENERIC v2: `lbench-plan/3` is version 2 plus a 16-byte engine family
/// stem after the header (bytes 128..144); used only for a family other
/// than `larp` (a `larp` plan stays version 2, byte for byte).
pub const VERSION_FAMILY: u16 = 3;
pub const HEADER_SIZE_FAMILY: usize = 144;
/// The stem field's size (the stem, `^[a-z][a-z0-9]{3,15}$`, then zero bytes).
pub const STEM_FIELD: usize = 16;
/// T5 session mode: 128 KiB (was 64 KiB) so the full `v02` flights chain with
/// `v02-combat` in one launch; the Director reads it into a static buffer.
pub const MAX_FILE: usize = 131_072;
/// Fixed part of a record before the arg cells.
pub const RECORD_PREFIX: usize = 24;
pub const CELL_SIZE: usize = 8;
/// `expiry_ms - issued_at_ms` cap (6 h).
pub const EXPIRY_CAP_MS: u64 = 21_600_000;
/// E4: a plan issued up to this far in the future is accepted.
pub const CLOCK_SKEW_MS: u64 = 60_000;
/// Default expiry margin after the longest run (10 min).
pub const EXPIRY_MARGIN_MS: u64 = 600_000;
/// Record field limits.
pub const MAX_SCENE: u16 = 64;
/// OL2 (every launcher test in one launch): seat records (seated-vehicle
/// scenes) per plan, each in its own scene with exactly one vehicle spawn.
/// The Director (`LB_PLAN_MAX_SEATS`) and the host policy refuse more.
pub const MAX_SEATS: usize = 4;
pub const MAX_FRAME: u32 = 216_000;
pub const MAX_AT_MS: u32 = 3_600_000;
pub const MAX_EVERY_FRAMES: u16 = 1;
/// V1-8 (SECMO-3): record byte 3, the record kind.
pub const KIND_ACTION: u8 = 0;
pub const KIND_PATH_KEY: u8 = 1;
pub const KIND_PATH_HEADER: u8 = 2;
/// v0.3: a scene's settle bounds (never issued as a native). Index is the
/// `teleport` entry ([`SETTLE_ACTION`]); cell 0 byte 0 `settle_min_s`, byte 1
/// `settle_max_s`, `min <= max <= SETTLE_MAX_S`; every other byte and cell
/// zero; at most one per scene. A scene without one settles `LB_SETTLE_MS`.
pub const KIND_SETTLE: u8 = 3;
/// The action a settle record names (every scene has a teleport).
pub const SETTLE_ACTION: &str = "teleport";
/// The settle bound cap in a settle record (s); equals the compiler's cap.
pub const SETTLE_MAX_S: u8 = 60;
/// The plan-native actions of a path key, in their order inside one key.
pub const KEY_ACTIONS: [&str; 3] = ["cam_coord", "cam_rot", "cam_fov"];
/// The plan-native action a path header names (the camera it drives).
pub const HEADER_ACTION: &str = "cam_create";
/// Keys per path (SECMO-3 `N_MAX`; SECMO-19).
pub const PATH_MIN_KEYS: u16 = 2;
pub const PATH_MAX_KEYS: u16 = 48;
/// Path interpolation (header cell 0 byte 0).
pub const INTERP_LINEAR: u8 = 0;
pub const INTERP_CENTRIPETAL: u8 = 1;
/// SECMO-8: the knot cell of a `cam_coord` key is an f32 in
/// `[0, PATH_KNOT_MAX]` (bits); consecutive centripetal knots differ by at
/// least `PATH_KNOT_MIN_DELTA` (f32 subtraction); the first knot is +0.0.
pub const PATH_KNOT_MAX_BITS: u32 = 0x4680_0000; // 16384.0
pub const PATH_KNOT_MIN_DELTA_BITS: u32 = 0x3C23_D70A; // 0.01
/// Budgets (R12 §7.6 4), simulated per scene with a conservative frame
/// rate of 240 fps: an explosion lives 10 s, spawns are 3 s apart.
pub const BUDGET_FPS: u32 = 240;
pub const EXPLOSION_LIFETIME_FRAMES: u32 = 10 * BUDGET_FPS;
pub const MAX_LIVE_EXPLOSIONS: usize = 8;
pub const MAX_EXPLOSIONS_PER_FRAME: usize = 4;
pub const SPAWN_GAP_FRAMES: u32 = 3 * BUDGET_FPS;
pub const MAX_SPAWNS: usize = 460;
/// Fire records per scene (one record = one `START_SCRIPT_FIRE`;
/// `max_children` does not count). Source: mbench budget (not from R12;
/// tunable after V1-5 data). PV14-4: R12 §5.3 scenes use at most one script
/// fire each; 2 leaves one spare.
pub const MAX_FIRES_PER_SCENE: usize = 2;
/// Fire records per plan. Source: mbench budget (not from R12; tunable
/// after V1-5 data). PV14-4: fires persist until teardown and
/// `FIRE_LEFTOVER` is a known failure, so cumulative use per launch stays
/// on the order of the live-explosion cap.
pub const MAX_FIRES_PER_PLAN: usize = 8;
/// Spawn records per scene, all live until that scene's teardown. Source:
/// mbench budget (not from R12; tunable after V1-5 data). PV14-4: about
/// twice the at most 7 staged spawns a 20 s settle allows at 3 s apart.
pub const MAX_LIVE_SPAWNS: usize = 16;
/// MO-4 (SECMO4-2, R15 4.2): an explosion or fire record is timed by `at_ms`
/// only (`at_frame` 0), 1 <= `at_ms` <= this (a 120 s combat window minus the
/// 10 s tail; D6: was 50 s), else `PLAN_RECORD`.
pub const FX_MAX_AT_MS: u32 = 110_000;
/// MO-4 (SECMO4-2): explosion records per plan (static) and explosion issues
/// since arming (run time).
pub const MAX_EXPLOSIONS_PER_PLAN: usize = 48;
/// MO-4 (SECMO4-2): run time, at most one explosion per Director step and at
/// least this many `GET_GAME_TIMER` ms between two explosion issues.
pub const RT_MAX_EXPLOSIONS_PER_STEP: u32 = 1;
/// R23 combat: 1.5 s (was 3 s), so a combat scene's 2 s spacing keeps a 0.5 s
/// margin for step jitter; the compiler's spacing stays the real limit.
pub const RT_EXPLOSION_GAP_MS: u32 = 1_500;
/// MO-4 (SECMO4-1): the teardown `STOP_FIRE_IN_RANGE` / count radius (m), R15 4.1.
pub const FX_STOP_RADIUS_M: u32 = 60;
/// Run-time explosion lifetime in `GET_GAME_TIMER` ms. Source: R12 §7.6 4
/// (10 s lifetime).
pub const EXPLOSION_LIFETIME_MS: u32 = 10_000;
/// Run-time minimum gap between two spawn issues in `GET_GAME_TIMER` ms.
/// Source: R12 §7.6 4 (spawns at least 3 s apart).
pub const SPAWN_GAP_MS: u32 = 3_000;

/// Record size `R` for a manifest.
pub fn record_size(m: &Manifest) -> usize {
    RECORD_PREFIX + CELL_SIZE * m.k
}

/// `MAX_RECORDS = floor((131,072 - 128) / R)`.
pub fn max_records(m: &Manifest) -> usize {
    (MAX_FILE - HEADER_SIZE) / record_size(m)
}

macro_rules! plan_codes {
    ($($v:ident = $n:literal $s:literal,)*) => {
        /// Plan refusal codes with stable numeric values (`LB_PLAN_E_*`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum PlanCode { $($v = $n,)* }
        impl PlanCode {
            pub const ALL: &'static [PlanCode] = &[$(PlanCode::$v,)*];
            pub fn as_str(self) -> &'static str {
                match self { $(PlanCode::$v => $s,)* }
            }
            pub fn from_u16(n: u16) -> Option<PlanCode> {
                PlanCode::ALL.iter().copied().find(|c| *c as u16 == n)
            }
        }
    };
}

plan_codes! {
    Ok = 0 "OK",
    PlanSize = 1 "PLAN_SIZE",
    PlanMagic = 2 "PLAN_MAGIC",
    PlanVersion = 3 "PLAN_VERSION",
    PlanHeader = 4 "PLAN_HEADER",
    PlanFlag = 5 "PLAN_FLAG",
    PlanCount = 6 "PLAN_COUNT",
    PlanLength = 7 "PLAN_LENGTH",
    PlanCrc = 8 "PLAN_CRC",
    PlanTime = 9 "PLAN_TIME",
    PlanNonceZero = 10 "PLAN_NONCE_ZERO",
    PlanIndex = 11 "PLAN_INDEX",
    PlanRecord = 12 "PLAN_RECORD",
    PlanPad = 13 "PLAN_PAD",
    PlanIndexId = 14 "PLAN_INDEX_ID",
    ArgDomain = 15 "ARG_DOMAIN",
    PathShape = 16 "PATH_SHAPE",
    PlanDigest = 32 "PLAN_DIGEST",
    NonceMismatch = 33 "NONCE_MISMATCH",
    HostLost = 34 "HOST_LOST",
    PlanExpired = 35 "PLAN_EXPIRED",
    PlanNotYet = 36 "PLAN_NOT_YET",
    WrongBuild = 37 "WRONG_BUILD",
    WrongManifest = 38 "WRONG_MANIFEST",
    ProofTooLow = 39 "PROOF_TOO_LOW",
    OfflineUnasserted = 40 "OFFLINE_UNASSERTED",
    EffectBudget = 41 "EFFECT_BUDGET",
}

impl PlanCode {
    /// The structural refusal codes (check order 1-16; V1-8 adds
    /// `PATH_SHAPE`), each of which the corpus must hit at least 50 times.
    pub const STRUCTURAL: [PlanCode; 16] = [
        PlanCode::PlanSize,
        PlanCode::PlanMagic,
        PlanCode::PlanVersion,
        PlanCode::PlanHeader,
        PlanCode::PlanFlag,
        PlanCode::PlanCount,
        PlanCode::PlanLength,
        PlanCode::PlanCrc,
        PlanCode::PlanTime,
        PlanCode::PlanNonceZero,
        PlanCode::PlanIndex,
        PlanCode::PlanRecord,
        PlanCode::PlanPad,
        PlanCode::PlanIndexId,
        PlanCode::ArgDomain,
        PlanCode::PathShape,
    ];
}

/// One plan record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub index: u16,
    pub budget: u8,
    /// V1-8 (SECMO-3): [`KIND_ACTION`], [`KIND_PATH_KEY`] or [`KIND_PATH_HEADER`];
    /// v0.3: or [`KIND_SETTLE`].
    pub kind: u8,
    pub scene: u16,
    pub every_frames: u16,
    pub native_id: u64,
    pub at_frame: u32,
    pub at_ms: u32,
    /// Exactly `K` cells.
    pub cells: Vec<u64>,
}

/// A decoded (structurally valid) plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub offline_asserted: u8,
    pub probe_enabled: u8,
    pub game_build_ts: u64,
    pub issued_at_ms: u64,
    pub expiry_ms: u64,
    pub nonce: [u8; 16],
    pub manifest_hash: [u8; 32],
    pub pack_sha256: [u8; 32],
    /// S-GENERIC v2: the engine family stem of a version-3 plan (never `larp`);
    /// `None` for a version-2 plan (the `larp` family).
    pub engine_stem: Option<String>,
    pub records: Vec<Record>,
}

/// S-GENERIC v2 (R1 shape): a stem a version-3 plan may carry: `^[a-z][a-z0-9]{3,15}$`, not `larp`.
pub fn plan_stem_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (4..=STEM_FIELD).contains(&b.len()) && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) && s != "larp"
}

/// S-GENERIC v2: the stem field (16 bytes): the stem, then only zero bytes.
fn stem_field(f: &[u8]) -> Option<String> {
    let n = f.iter().position(|&c| c == 0).unwrap_or(f.len());
    if f[n..].iter().any(|&c| c != 0) {
        return None;
    }
    let s = std::str::from_utf8(&f[..n]).ok()?;
    plan_stem_ok(s).then(|| s.to_string())
}

/// The header size of a plan (version 2: 128, version 3: 144).
pub fn header_size_of(p: &Plan) -> usize {
    if p.engine_stem.is_some() { HEADER_SIZE_FAMILY } else { HEADER_SIZE }
}

// ------------------------------------------------------------------ CRC

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC_TABLE: [u32; 256] = crc_table();

/// CRC-32/ISO-HDLC (poly 0x04C11DB7 reflected, init and xorout 0xFFFFFFFF).
pub fn crc32(b: &[u8]) -> u32 {
    !b.iter().fold(0xFFFF_FFFFu32, |c, &x| CRC_TABLE[((c ^ x as u32) & 0xFF) as usize] ^ (c >> 8))
}

/// The plan CRC: over the whole file with bytes 20..24 taken as zero.
pub fn plan_crc(b: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for (i, &x) in b.iter().enumerate() {
        let x = if (20..24).contains(&i) { 0 } else { x };
        c = CRC_TABLE[((c ^ x as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// Recompute and store the CRC (corpus classes b-d, fixtures).
pub fn fix_crc(b: &mut [u8]) {
    if b.len() >= 24 {
        let c = plan_crc(b);
        b[20..24].copy_from_slice(&c.to_le_bytes());
    }
}

// ------------------------------------------------------------------ encode

/// Serialise a plan (no checks; the reference for "re-encodes identically").
pub fn encode_raw(p: &Plan, m: &Manifest) -> Vec<u8> {
    let r = record_size(m);
    let hdr = header_size_of(p);
    let mut b = Vec::with_capacity(hdr + r * p.records.len());
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&(if p.engine_stem.is_some() { VERSION_FAMILY } else { VERSION }).to_le_bytes());
    b.extend_from_slice(&(hdr as u16).to_le_bytes());
    b.extend_from_slice(&(r as u16).to_le_bytes());
    b.push(p.offline_asserted);
    b.push(p.probe_enabled);
    b.extend_from_slice(&(p.records.len() as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&p.game_build_ts.to_le_bytes());
    b.extend_from_slice(&p.issued_at_ms.to_le_bytes());
    b.extend_from_slice(&p.expiry_ms.to_le_bytes());
    b.extend_from_slice(&p.nonce);
    b.extend_from_slice(&p.manifest_hash);
    b.extend_from_slice(&p.pack_sha256);
    if let Some(st) = &p.engine_stem {
        let mut f = [0u8; STEM_FIELD];
        let n = st.len().min(STEM_FIELD);
        f[..n].copy_from_slice(&st.as_bytes()[..n]);
        b.extend_from_slice(&f);
    }
    for rec in &p.records {
        b.extend_from_slice(&rec.index.to_le_bytes());
        b.push(rec.budget);
        b.push(rec.kind);
        b.extend_from_slice(&rec.scene.to_le_bytes());
        b.extend_from_slice(&rec.every_frames.to_le_bytes());
        b.extend_from_slice(&rec.native_id.to_le_bytes());
        b.extend_from_slice(&rec.at_frame.to_le_bytes());
        b.extend_from_slice(&rec.at_ms.to_le_bytes());
        for i in 0..m.k {
            b.extend_from_slice(&rec.cells.get(i).copied().unwrap_or(0).to_le_bytes());
        }
    }
    fix_crc(&mut b);
    b
}

/// Host parameters of one encode. The nonce comes from [`crate::nonce`].
#[derive(Debug, Clone)]
pub struct EncodeParams {
    pub nonce: [u8; 16],
    pub issued_at_ms: u64,
    pub offline_asserted: bool,
}

/// The encoded plan bytes and their sha256 (the host-side `-PlanSha256`
/// value, SECV13-5). V1-3 writes no file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
    pub expiry_ms: u64,
}

/// Encode a compiled pack. Refuses `NONCE_ZERO`, `PLAN_TIME` (expiry over
/// the 6 h cap; never clamped) and `PLAN_COUNT`; the output always decodes.
pub fn encode(c: &crate::pack::Compiled, m: &Manifest, p: &EncodeParams) -> Result<Encoded, PackErr> {
    encode_for(c, m, p, None)
}

/// S-GENERIC v2: [`encode`] for an engine family. `None` or `larp` gives the
/// version-2 plan [`encode`] gives; another stem (R1 shape, else refused as an encoder
/// failure, `PLAN_COUNT`) gives a version-3 plan carrying it.
pub fn encode_for(c: &crate::pack::Compiled, m: &Manifest, p: &EncodeParams, stem: Option<&str>) -> Result<Encoded, PackErr> {
    let engine_stem = match stem {
        None | Some("larp") => None,
        Some(s) if plan_stem_ok(s) => Some(s.to_string()),
        Some(_) => return Err(PackErr::new(Code::PlanCount, "encoder: the engine family stem is not usable")),
    };
    if p.nonce == [0; 16] {
        return Err(PackErr::new(Code::NonceZero, "nonce is all zero"));
    }
    if c.records.is_empty() || c.records.len() > max_records(m) {
        return Err(PackErr::new(Code::PlanCount, format!("{} records (1..={})", c.records.len(), max_records(m))));
    }
    // SECVS-8: expiry from the worst-case run length, never the expected one.
    let span = c.worst_run_ms.checked_add(EXPIRY_MARGIN_MS).filter(|s| *s <= EXPIRY_CAP_MS).ok_or_else(|| PackErr::new(Code::PlanTime, "run length + 10 min exceeds the 6 h expiry cap"))?;
    let expiry_ms = p.issued_at_ms.checked_add(span).ok_or_else(|| PackErr::new(Code::PlanTime, "expiry overflow"))?;
    if p.issued_at_ms == 0 {
        return Err(PackErr::new(Code::PlanTime, "issued_at is zero"));
    }
    // SECV14-5: re-apply the probe step's set; no bytes on a hit.
    if let Some(step) = c.probe_step {
        step.check_records(m, &c.records)?;
    }
    let plan = Plan {
        offline_asserted: p.offline_asserted as u8,
        probe_enabled: c.probe_enabled as u8,
        game_build_ts: m.pe_timestamp,
        issued_at_ms: p.issued_at_ms,
        expiry_ms,
        nonce: p.nonce,
        manifest_hash: m.sha256,
        pack_sha256: c.pack_sha256,
        engine_stem,
        records: c.records.clone(),
    };
    let bytes = encode_raw(&plan, m);
    match decode(&bytes, m) {
        Ok(back) if back == plan => {}
        Ok(_) | Err(_) => return Err(PackErr::new(Code::PlanCount, "encoder self-check failed")),
    }
    let sha256 = Sha256::digest(&bytes).into();
    Ok(Encoded { bytes, sha256, expiry_ms })
}

// ------------------------------------------------------------------ decode

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

/// V1-5b.1: f32 bits finite, not subnormal (0.0 and -0.0 allowed) and in
/// `[lo, hi]` (bounds as f32 bits). The C `f32_in` is the same rule.
pub fn f32_bits_in(bits: u32, lo: u32, hi: u32) -> bool {
    let f = f32::from_bits(bits);
    f.is_finite() && !f.is_subnormal() && f >= f32::from_bits(lo) && f <= f32::from_bits(hi)
}

/// Check one plan cell against its cell shape: value bytes first
/// (`ARG_DOMAIN`), then the unused high bytes (`PLAN_PAD`), in offset order.
/// V1-5b.1 (SECV15B1-9): an entity cell that is not zero is `ARG_DOMAIN`;
/// either bad half of a `V3_XY` cell is `ARG_DOMAIN`; `V3_Z` and `RAD`: the
/// value first (`ARG_DOMAIN`), then the high bytes (`PLAN_PAD`).
pub fn check_cell(m: &Manifest, shape: CellShape, cell: u64) -> Result<(), PlanCode> {
    let lo32 = cell as u32;
    let high_zero = cell >> 32 == 0;
    let shape = match shape {
        CellShape::EntityLo(_) | CellShape::EntityHi(_) => return if cell == 0 { Ok(()) } else { Err(PlanCode::ArgDomain) },
        CellShape::V3Xy(d) => {
            let Some(dom) = V3_DOMAINS.get(d as usize) else { return Err(PlanCode::ArgDomain) };
            let ok = f32_bits_in(lo32, dom.lo[0], dom.hi[0]) && f32_bits_in((cell >> 32) as u32, dom.lo[1], dom.hi[1]);
            return if ok { Ok(()) } else { Err(PlanCode::ArgDomain) };
        }
        CellShape::V3Z(d) => {
            let Some(dom) = V3_DOMAINS.get(d as usize) else { return Err(PlanCode::ArgDomain) };
            if !f32_bits_in(lo32, dom.lo[2], dom.hi[2]) {
                return Err(PlanCode::ArgDomain);
            }
            return if high_zero { Ok(()) } else { Err(PlanCode::PlanPad) };
        }
        CellShape::One(a) => a,
    };
    match shape {
        ArgShape::I32 { lo, hi } => {
            let v = lo32 as i32;
            if v < lo || v > hi {
                return Err(PlanCode::ArgDomain);
            }
        }
        ArgShape::F32 { lo, hi } => {
            let f = f32::from_bits(lo32);
            if !f.is_finite() || f.is_subnormal() || f < lo as f32 || f > hi as f32 {
                return Err(PlanCode::ArgDomain);
            }
        }
        ArgShape::Bool => {
            if cell & 0xFF > 1 {
                return Err(PlanCode::ArgDomain);
            }
            return if cell >> 8 == 0 { Ok(()) } else { Err(PlanCode::PlanPad) };
        }
        ArgShape::Enum(l) | ArgShape::Model(l) => {
            if lo32 as usize >= m.lists[l as usize].values.len() {
                return Err(PlanCode::ArgDomain);
            }
        }
        ArgShape::Handle(_) | ArgShape::Buffer(_) => {
            return if cell == 0 { Ok(()) } else { Err(PlanCode::ArgDomain) };
        }
        ArgShape::Rad => {
            if !f32_bits_in(lo32, RAD_BOUND_BITS | 0x8000_0000, RAD_BOUND_BITS) {
                return Err(PlanCode::ArgDomain);
            }
        }
        // 2-cell kinds never reach here (expanded by `cell_layout`).
        ArgShape::Entity(_) | ArgShape::V3(_) => return Err(PlanCode::ArgDomain),
    }
    if high_zero {
        Ok(())
    } else {
        Err(PlanCode::PlanPad)
    }
}

/// V1-8: the cell shapes of a record of `kind` (a path key's `cam_rot` v3
/// is in `rotkey` instead of `rot`). The header's cells have their own rule.
pub fn record_layout(args: &[ArgShape], kind: u8, key_slot: Option<usize>) -> Vec<CellShape> {
    let mut l = cell_layout(args);
    if kind == KIND_PATH_KEY && key_slot == Some(1) {
        for s in &mut l {
            *s = match *s {
                CellShape::V3Xy(V3_ROT) => CellShape::V3Xy(V3_ROTKEY),
                CellShape::V3Z(V3_ROT) => CellShape::V3Z(V3_ROTKEY),
                x => x,
            };
        }
    }
    l
}

/// V1-8: the cell index of a `cam_coord` key's knot (the first cell after
/// the entry's own cells).
pub fn knot_cell(m: &Manifest) -> Option<usize> {
    m.entry(KEY_ACTIONS[0]).map(|e| cell_count(&e.args))
}

/// V1-8 (SECMO-3): a path header's cell 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathHeader {
    pub interp: u8,
    pub focus: bool,
    pub count: u16,
}

impl PathHeader {
    /// Cell 0 of a header record: byte 0 interp, byte 1 focus, bytes 2..4 count.
    pub fn cell(self) -> u64 {
        u64::from(self.interp) | (u64::from(self.focus as u8) << 8) | (u64::from(self.count) << 16)
    }
}

/// V1-8: the header fields of cell 0 when they are in domain, else `None`.
pub fn header_fields(cell: u64) -> Option<PathHeader> {
    let interp = cell as u8;
    let focus = (cell >> 8) as u8;
    let count = (cell >> 16) as u16;
    (interp <= INTERP_CENTRIPETAL && focus <= 1 && (PATH_MIN_KEYS..=PATH_MAX_KEYS).contains(&count) && cell >> 32 == 0).then_some(PathHeader { interp, focus: focus == 1, count })
}

/// v0.3: a settle record's cell 0 (byte 0 min, byte 1 max, in seconds).
pub fn settle_cell(min_s: u8, max_s: u8) -> u64 {
    u64::from(min_s) | (u64::from(max_s) << 8)
}

/// v0.3: `(min_s, max_s)` of a settle cell 0 when in domain, else `None`.
pub fn settle_fields(cell: u64) -> Option<(u8, u8)> {
    let (min, max) = (cell as u8, (cell >> 8) as u8);
    (min <= max && max <= SETTLE_MAX_S && cell >> 16 == 0).then_some((min, max))
}

/// v0.3: settle cell 0: bytes 0..2 in domain (`ARG_DOMAIN`), then bytes
/// 2..8 zero (`PLAN_PAD`).
fn check_settle_cell(cell: u64) -> Result<(), PlanCode> {
    if settle_fields(cell & 0xFFFF).is_none() {
        return Err(PlanCode::ArgDomain);
    }
    if cell >> 16 != 0 {
        return Err(PlanCode::PlanPad);
    }
    Ok(())
}

/// V1-8: header cell 0: the value bytes 0..4 (`ARG_DOMAIN`), then bytes
/// 4..8 zero (`PLAN_PAD`).
fn check_header_cell(cell: u64) -> Result<(), PlanCode> {
    if header_fields(cell & 0xFFFF_FFFF).is_none() {
        return Err(PlanCode::ArgDomain);
    }
    if cell >> 32 != 0 {
        return Err(PlanCode::PlanPad);
    }
    Ok(())
}

/// V1-8 (SECMO-8): a knot cell: an f32 in `[0, PATH_KNOT_MAX]`, finite, not
/// subnormal (`ARG_DOMAIN`), then bytes 4..8 zero (`PLAN_PAD`).
fn check_knot_cell(cell: u64) -> Result<(), PlanCode> {
    if !f32_bits_in(cell as u32, 0, PATH_KNOT_MAX_BITS) {
        return Err(PlanCode::ArgDomain);
    }
    if cell >> 32 != 0 {
        return Err(PlanCode::PlanPad);
    }
    Ok(())
}

/// V1-8 (SECMO-3): the path-structure rules, checked per record in record
/// order after its field and cell checks (`PATH_SHAPE`):
/// - a header needs exactly one earlier `kind 0` `cam_create` in its scene,
///   no earlier header and no earlier `kind 0` `cam_coord`/`cam_rot`/`cam_fov`
///   in that scene;
/// - right after a header with `count = n` come exactly `3 n` key records of
///   the same scene, key `i` as `cam_coord`, `cam_rot`, `cam_fov` with one
///   `at_ms`: key 0 at 0, then strictly increasing;
/// - knots: linear, every knot cell is 0; centripetal, the first is +0.0 and
///   each next one exceeds the last by at least `PATH_KNOT_MIN_DELTA` (f32);
/// - a key record outside such a block, a `kind 0` `cam_create`, `cam_coord`,
///   `cam_rot` or `cam_fov` in a scene after its header, and a block still
///   open after the last record are refused.
struct PathCheck {
    creates: [u16; MAX_SCENE as usize],
    oneshot: [u16; MAX_SCENE as usize],
    header: [bool; MAX_SCENE as usize],
    settle: [bool; MAX_SCENE as usize],
    block: Option<Block>,
}

struct Block {
    scene: u16,
    n: u16,
    interp: u8,
    i: u16,
    j: usize,
    key_ms: u32,
    prev_ms: u32,
    prev_knot: u32,
}

impl PathCheck {
    fn new() -> PathCheck {
        PathCheck { creates: [0; MAX_SCENE as usize], oneshot: [0; MAX_SCENE as usize], header: [false; MAX_SCENE as usize], settle: [false; MAX_SCENE as usize], block: None }
    }

    fn step(&mut self, action: &str, key_slot: Option<usize>, r: &Record) -> Result<(), PlanCode> {
        let s = r.scene as usize;
        if let Some(bk) = &mut self.block {
            if r.kind != KIND_PATH_KEY || r.scene != bk.scene || key_slot != Some(bk.j) {
                return Err(PlanCode::PathShape);
            }
            if bk.j == 0 {
                let time_ok = if bk.i == 0 { r.at_ms == 0 } else { r.at_ms > bk.prev_ms };
                let knot = r.cells.get(PATH_KNOT_CELL_OF_COORD).copied().unwrap_or(0) as u32;
                let knot_ok = if bk.interp == INTERP_LINEAR || bk.i == 0 { knot == 0 } else { f32::from_bits(knot) - f32::from_bits(bk.prev_knot) >= f32::from_bits(PATH_KNOT_MIN_DELTA_BITS) };
                if !time_ok || !knot_ok {
                    return Err(PlanCode::PathShape);
                }
                bk.key_ms = r.at_ms;
                bk.prev_knot = knot;
            } else if r.at_ms != bk.key_ms {
                return Err(PlanCode::PathShape);
            }
            bk.j += 1;
            if bk.j == KEY_ACTIONS.len() {
                bk.j = 0;
                bk.prev_ms = bk.key_ms;
                bk.i += 1;
                if bk.i == bk.n {
                    self.block = None;
                }
            }
            return Ok(());
        }
        match r.kind {
            KIND_PATH_KEY => Err(PlanCode::PathShape),
            KIND_SETTLE => {
                // v0.3: at most one settle record per scene.
                if self.settle[s] {
                    return Err(PlanCode::PlanRecord);
                }
                self.settle[s] = true;
                Ok(())
            }
            KIND_PATH_HEADER => {
                let h = header_fields(r.cells[0]).ok_or(PlanCode::PathShape)?;
                if self.header[s] || self.creates[s] != 1 || self.oneshot[s] != 0 {
                    return Err(PlanCode::PathShape);
                }
                self.header[s] = true;
                self.block = Some(Block { scene: r.scene, n: h.count, interp: h.interp, i: 0, j: 0, key_ms: 0, prev_ms: 0, prev_knot: 0 });
                Ok(())
            }
            _ => {
                let cam = action == HEADER_ACTION;
                if (cam || key_slot.is_some()) && self.header[s] {
                    return Err(PlanCode::PathShape);
                }
                if cam {
                    self.creates[s] += 1;
                } else if key_slot.is_some() {
                    self.oneshot[s] += 1;
                }
                Ok(())
            }
        }
    }

    fn finish(&self) -> Result<(), PlanCode> {
        if self.block.is_some() {
            Err(PlanCode::PathShape)
        } else {
            Ok(())
        }
    }
}

/// V1-8: the knot cell index of a `cam_coord` key with the 1.0.2.1 layout
/// (`handle camera`, `v3 world`, `bool`: 4 cells). A test pins it to
/// [`knot_cell`].
pub const PATH_KNOT_CELL_OF_COORD: usize = 4;

/// The Rust reference decoder: structural checks in the normative order;
/// the first failing check's code is returned.
pub fn decode(b: &[u8], m: &Manifest) -> Result<Plan, PlanCode> {
    use PlanCode::{PlanCount, PlanCrc, PlanFlag, PlanHeader, PlanIndex, PlanIndexId, PlanLength, PlanMagic, PlanNonceZero, PlanPad, PlanRecord, PlanSize, PlanTime, PlanVersion};
    let len = b.len();
    if !(HEADER_SIZE..=MAX_FILE).contains(&len) {
        return Err(PlanSize);
    }
    if b[0..8] != MAGIC {
        return Err(PlanMagic);
    }
    // S-GENERIC v2: version 2 (header 128) or version 3 (header 144, the engine family stem).
    let version = u16_at(b, 8);
    if version != VERSION && version != VERSION_FAMILY {
        return Err(PlanVersion);
    }
    let hdr = if version == VERSION_FAMILY { HEADER_SIZE_FAMILY } else { HEADER_SIZE };
    if u16_at(b, 10) as usize != hdr {
        return Err(PlanHeader);
    }
    let r = record_size(m);
    if u16_at(b, 12) as usize != r {
        return Err(PlanHeader);
    }
    if b[14] > 1 || b[15] > 1 {
        return Err(PlanFlag);
    }
    let count = u32_at(b, 16) as usize;
    if count == 0 || count > max_records(m) {
        return Err(PlanCount);
    }
    let want = count.checked_mul(r).and_then(|x| x.checked_add(hdr)).ok_or(PlanLength)?;
    if want != len {
        return Err(PlanLength);
    }
    if u32_at(b, 20) != plan_crc(b) {
        return Err(PlanCrc);
    }
    let game_build_ts = u64_at(b, 24);
    if game_build_ts == 0 {
        return Err(PlanHeader);
    }
    let issued_at_ms = u64_at(b, 32);
    if issued_at_ms == 0 {
        return Err(PlanTime);
    }
    let expiry_ms = u64_at(b, 40);
    let cap = issued_at_ms.checked_add(EXPIRY_CAP_MS).ok_or(PlanTime)?;
    if expiry_ms <= issued_at_ms || expiry_ms > cap {
        return Err(PlanTime);
    }
    let nonce: [u8; 16] = b[48..64].try_into().expect("16 bytes");
    if nonce == [0; 16] {
        return Err(PlanNonceZero);
    }
    // S-GENERIC v2: the stem field of a version-3 plan (R1 shape, not larp, zero after it).
    let engine_stem = if hdr == HEADER_SIZE_FAMILY {
        match stem_field(&b[HEADER_SIZE..HEADER_SIZE_FAMILY]) {
            Some(st) => Some(st),
            None => return Err(PlanHeader),
        }
    } else {
        None
    };
    let mut records = Vec::with_capacity(count);
    let mut path = PathCheck::new();
    for i in 0..count {
        let o = i.checked_mul(r).and_then(|x| x.checked_add(hdr)).ok_or(PlanLength)?;
        let rec = &b[o..o.checked_add(r).ok_or(PlanLength)?];
        let index = u16_at(rec, 0);
        let Some(e) = m.exec(index as usize) else { return Err(PlanIndex) };
        let budget = rec[2];
        if Budget::from_u8(budget) != Some(e.budget) {
            return Err(PlanRecord);
        }
        // V1-8 (SECMO-3): byte 3 is the record kind (v1: pad).
        let kind = rec[3];
        if kind > KIND_SETTLE {
            return Err(PlanRecord);
        }
        let scene = u16_at(rec, 4);
        if scene >= MAX_SCENE {
            return Err(PlanRecord);
        }
        let every_frames = u16_at(rec, 6);
        if every_frames > MAX_EVERY_FRAMES || (e.budget != Budget::None && every_frames != 0) {
            return Err(PlanRecord);
        }
        let native_id = u64_at(rec, 8);
        if native_id != e.native_id {
            return Err(PlanIndexId);
        }
        let at_frame = u32_at(rec, 16);
        if at_frame > MAX_FRAME {
            return Err(PlanRecord);
        }
        let at_ms = u32_at(rec, 20);
        if at_ms > MAX_AT_MS {
            return Err(PlanRecord);
        }
        // MO-3 (SECMO3-10): an every-frame record runs from STAGE on; it never
        // carries a trigger time (the Director would drop it silently).
        if every_frames == 1 && (at_frame != 0 || at_ms != 0) {
            return Err(PlanRecord);
        }
        // MO-4 (SECMO4-2): an explosion or fire record is timed in the window
        // by at_ms only (never at PIN, never stretching the window).
        if fx_budget(budget) && (at_frame != 0 || at_ms == 0 || at_ms > FX_MAX_AT_MS) {
            return Err(PlanRecord);
        }
        // V1-8: the kind's own field rules.
        let key_slot = KEY_ACTIONS.iter().position(|a| *a == e.action);
        match kind {
            KIND_PATH_KEY if key_slot.is_none() || every_frames != 0 || at_frame != 0 => return Err(PlanRecord),
            KIND_PATH_HEADER if e.action != HEADER_ACTION || every_frames != 0 || at_frame != 0 || at_ms != 0 => return Err(PlanRecord),
            KIND_SETTLE if e.action != SETTLE_ACTION || every_frames != 0 || at_frame != 0 || at_ms != 0 => return Err(PlanRecord),
            _ => {}
        }
        let mut cells = Vec::with_capacity(m.k);
        // V1-5b.1: one shape per cell (the cell cursor). V1-8: a path key's
        // `cam_rot` v3 is in `rotkey`, and a `cam_coord` key carries its knot
        // in the first cell after the entry's cells.
        let layout = record_layout(&e.args, kind, key_slot);
        for c in 0..m.k {
            let cell = u64_at(rec, RECORD_PREFIX + c * CELL_SIZE);
            if kind == KIND_PATH_HEADER || kind == KIND_SETTLE {
                if c == 0 {
                    if kind == KIND_SETTLE {
                        check_settle_cell(cell)?;
                    } else {
                        check_header_cell(cell)?;
                    }
                } else if cell != 0 {
                    return Err(PlanPad);
                }
            } else {
                match layout.get(c) {
                    Some(shape) => check_cell(m, *shape, cell)?,
                    None if kind == KIND_PATH_KEY && key_slot == Some(0) && c == layout.len() => check_knot_cell(cell)?,
                    None if cell != 0 => return Err(PlanPad),
                    None => {}
                }
            }
            cells.push(cell);
        }
        let rec = Record { index, budget, kind, scene, every_frames, native_id, at_frame, at_ms, cells };
        path.step(e.action.as_str(), key_slot, &rec)?;
        records.push(rec);
    }
    path.finish()?;
    Ok(Plan {
        offline_asserted: b[14],
        probe_enabled: b[15],
        game_build_ts,
        issued_at_ms,
        expiry_ms,
        nonce,
        manifest_hash: b[64..96].try_into().expect("32"),
        pack_sha256: b[96..128].try_into().expect("32"),
        engine_stem,
        records,
    })
}

/// MO-4: the budget classes timed by `at_ms` (explosion, fire).
pub fn fx_budget(budget: u8) -> bool {
    budget == Budget::Explosion as u8 || budget == Budget::Fire as u8
}

/// MO-4 (SECMO4-2): a record's E8 time in frames at [`BUDGET_FPS`]:
/// `at_frame`, plus `at_ms * 240 / 1000` for an explosion or fire record.
pub fn budget_frame(r: &Record) -> u64 {
    u64::from(r.at_frame) + if fx_budget(r.budget) { u64::from(r.at_ms) * u64::from(BUDGET_FPS) / 1000 } else { 0 }
}

/// Budgets (R12 §7.6 4 plus the PV14-4 mbench budgets; FORMAT.md E8) over
/// a record list, in frames at 240 fps:
/// - per scene: at most 4 explosions per frame, at most 2 fire records, at
///   most 16 spawn records (all live until the scene's teardown), spawns at
///   least 720 frames apart;
/// - per plan: at most 8 fire records and 460 spawn records;
/// - explosions: at most 8 live, each living 2,400 frames, on the plan
///   timeline (scene `s+1` frame 0 sits at scene `s`'s largest `at_frame`
///   over all its records; never reset at a scene boundary).
///
/// The C Director re-simulates exactly these rules (V4-3 parity).
pub fn budget_ok(records: &[Record]) -> bool {
    let mut spawns_total = 0usize;
    let mut fires_total = 0usize;
    let mut scenes: Vec<u16> = records.iter().map(|r| r.scene).collect();
    scenes.sort_unstable();
    scenes.dedup();
    // Explosion timeline frames over the whole plan.
    let mut timeline: Vec<u64> = Vec::new();
    let mut offset = 0u64;
    for s in scenes {
        let mut ex: Vec<u64> = records.iter().filter(|r| r.scene == s && r.budget == Budget::Explosion as u8).map(budget_frame).collect();
        let mut sp: Vec<u32> = records.iter().filter(|r| r.scene == s && r.budget == Budget::Spawn as u8).map(|r| r.at_frame).collect();
        let fires = records.iter().filter(|r| r.scene == s && r.budget == Budget::Fire as u8).count();
        ex.sort_unstable();
        sp.sort_unstable();
        if ex.iter().any(|&f| ex.iter().filter(|&&g| g == f).count() > MAX_EXPLOSIONS_PER_FRAME) {
            return false;
        }
        if fires > MAX_FIRES_PER_SCENE || sp.len() > MAX_LIVE_SPAWNS {
            return false;
        }
        if sp.windows(2).any(|w| w[1] - w[0] < SPAWN_GAP_FRAMES) {
            return false;
        }
        timeline.extend(ex.iter().map(|&f| offset + f));
        offset += records.iter().filter(|r| r.scene == s).map(budget_frame).max().unwrap_or(0);
        spawns_total += sp.len();
        fires_total += fires;
    }
    for (i, &f) in timeline.iter().enumerate() {
        let live = timeline[..=i].iter().filter(|&&g| f - g < u64::from(EXPLOSION_LIFETIME_FRAMES)).count();
        if live > MAX_LIVE_EXPLOSIONS {
            return false;
        }
    }
    spawns_total <= MAX_SPAWNS && fires_total <= MAX_FIRES_PER_PLAN && timeline.len() <= MAX_EXPLOSIONS_PER_PLAN
}

/// Injected environment of the reference environment checks (SECV13-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvInputs {
    /// `LBENCH_PLAN_SHA256` as set by the tool.
    pub plan_sha256: [u8; 32],
    /// `LBENCH_PLAN_NONCE`; `None` when absent.
    pub env_nonce: Option<[u8; 16]>,
    pub event_exists: bool,
    pub now_ms: u64,
    pub build_ts: u64,
    pub manifest_hash: [u8; 32],
}

/// The raw environment as the Director reads it (SECV14-14): the two
/// `MBENCH_*` values are text (`None` = absent), parsed by
/// [`parse_env_hex`] exactly as the C Director parses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRaw {
    pub plan_sha256: Option<String>,
    pub env_nonce: Option<String>,
    pub event_exists: bool,
    pub now_ms: u64,
    pub build_ts: u64,
    pub manifest_hash: [u8; 32],
}

/// Most characters the Director reads from one `MBENCH_*` value; a longer
/// value is oversize and refused (the C reader's buffer is this size).
pub const ENV_VALUE_MAX: usize = 80;

/// Parse an `MBENCH_*` hex value: exactly `2 * N` characters, each one of
/// `0-9a-f` (lowercase only; no whitespace, no NUL, no prefix). Anything
/// else (absent, wrong length, uppercase, non-hex, oversize, embedded NUL)
/// is `None`.
pub fn parse_env_hex<const N: usize>(raw: Option<&str>) -> Option<[u8; N]> {
    let s = raw?;
    if s.len() > ENV_VALUE_MAX || s.len() != 2 * N || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The environment checks from the raw env text (SECV14-14): an
/// unparseable `LBENCH_PLAN_SHA256` is `PLAN_DIGEST` (E1), an unparseable
/// nonce is treated as absent (`NONCE_MISMATCH`, E2); then [`check_env`].
pub fn check_env_raw(bytes: &[u8], p: &Plan, m: &Manifest, e: &EnvRaw) -> Result<(), PlanCode> {
    let Some(plan_sha256) = parse_env_hex::<32>(e.plan_sha256.as_deref()) else {
        return Err(PlanCode::PlanDigest);
    };
    let env_nonce = parse_env_hex::<16>(e.env_nonce.as_deref());
    check_env(bytes, p, m, &EnvInputs { plan_sha256, env_nonce, event_exists: e.event_exists, now_ms: e.now_ms, build_ts: e.build_ts, manifest_hash: e.manifest_hash })
}

/// A record's effective proof (SECV13-1 with SECV14-2 keys): the lowest of
/// its native's effective proof and the proof of every list key its enum
/// and model cells select.
pub fn record_proof(m: &Manifest, r: &Record) -> Option<Proof> {
    let e = m.exec(r.index as usize)?;
    let mut p = m.effective_proof(e);
    // V1-8: path cells are never list indices (the header's cell 0 is not
    // `cam_create`'s enum); a path record's proof is its native's.
    if r.kind != KIND_ACTION {
        return Some(p);
    }
    // V1-5b.1 (SECV15B1-11): bound by cell, not by arg (a 2-cell arg shifts
    // every later cell).
    for (shape, cell) in cell_layout(&e.args).iter().zip(&r.cells) {
        if let CellShape::One(ArgShape::Enum(l) | ArgShape::Model(l)) = shape {
            p = p.min(m.lists[*l as usize].keys.get(*cell as u32 as usize)?.proof);
        }
    }
    Some(p)
}

/// The environment checks E1-E8, in order, after the structural checks
/// passed. `bytes` are exactly the bytes the plan was decoded from.
pub fn check_env(bytes: &[u8], p: &Plan, m: &Manifest, e: &EnvInputs) -> Result<(), PlanCode> {
    use PlanCode::{EffectBudget, HostLost, NonceMismatch, OfflineUnasserted, PlanDigest, PlanExpired, PlanIndex, PlanNotYet, ProofTooLow, WrongBuild, WrongManifest};
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    if digest != e.plan_sha256 {
        return Err(PlanDigest);
    }
    if e.env_nonce != Some(p.nonce) {
        return Err(NonceMismatch);
    }
    if !e.event_exists {
        return Err(HostLost);
    }
    if e.now_ms < p.issued_at_ms.saturating_sub(CLOCK_SKEW_MS) {
        return Err(PlanNotYet);
    }
    if e.now_ms >= p.expiry_ms {
        return Err(PlanExpired);
    }
    if p.game_build_ts != e.build_ts {
        return Err(WrongBuild);
    }
    if p.manifest_hash != e.manifest_hash {
        return Err(WrongManifest);
    }
    if p.probe_enabled == 0 {
        for r in &p.records {
            if record_proof(m, r).ok_or(PlanIndex)? != Proof::InGame {
                return Err(ProofTooLow);
            }
        }
    }
    if !m.has_online_native() && p.offline_asserted != 1 {
        return Err(OfflineUnasserted);
    }
    if !budget_ok(&p.records) {
        return Err(EffectBudget);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    /// PV14-4: the budget constants, with their values fixed by the plan.
    #[test]
    fn v1_4_budget_constants() {
        assert_eq!(MAX_FIRES_PER_SCENE, 2);
        assert_eq!(MAX_FIRES_PER_PLAN, 8);
        assert_eq!(MAX_LIVE_SPAWNS, 16);
        assert_eq!(EXPLOSION_LIFETIME_MS, 10_000);
        assert_eq!(SPAWN_GAP_MS, 3_000);
    }

    #[test]
    fn env_hex_parse_is_exact() {
        let ok = "00112233445566778899aabbccddeeff";
        assert_eq!(parse_env_hex::<16>(Some(ok)).unwrap()[15], 0xff);
        for bad in ["", "0011", "00112233445566778899AABBCCDDEEFF", "00112233445566778899aabbccddeefg", " 0112233445566778899aabbccddeeff", "0011223344556677\08899aabbccddeef"] {
            assert_eq!(parse_env_hex::<16>(Some(bad)), None, "{bad:?}");
        }
        assert_eq!(parse_env_hex::<16>(Some(&"0".repeat(100))), None);
        assert_eq!(parse_env_hex::<16>(None), None);
    }
}
