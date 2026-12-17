// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-build native manifest (V1-3 §2, SECV1-4, SECV13-1, SECV13-13).
//!
//! `manifest/1.0.2.1.toml` is embedded at build time; it is never read from
//! disk at run time and no verb changes it. The executable table is every
//! non-`disputed` entry in file order; its canonical serialisation
//! `lbench-manifest-table/1` is the one set of hashed bytes shared by the
//! plan header, the Rust table and the generated C header.

use crate::error::{err, Code, PackErr};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

pub const MANIFEST_TOML: &str = include_str!("../../../manifest/1.0.2.1.toml");
pub const SCHEMA: &str = "lbench-manifest/1";
pub const CANON_SCHEMA: &str = "lbench-manifest-table/1";
/// Most arg cells a native may take (V1-5b.1: counted in cells).
pub const MAX_ARGS: usize = 16;
/// V1-5b.1 (D1): the `rad` bound and the `rot` v3 domain bound, as f32 bits:
/// the f32 nearest 2 pi (6.283185307), written once.
pub const RAD_BOUND_BITS: u32 = 0x40C9_0FDB;

/// A named `v3` domain (D1): per component `[lo, hi]` as f32 bits, in the
/// order x, y, z. Compiled in; generated into the C header and hashed into
/// the canonical table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3Domain {
    pub name: &'static str,
    pub lo: [u32; 3],
    pub hi: [u32; 3],
}

const NEG: u32 = 0x8000_0000;
/// `v3` domains by id (the C `a` of a `V3_XY`/`V3_Z` cell): 0 `world`
/// (x, y in [-20000, 20000], z in [-2000, 5000]), 1 `rot` (each component in
/// [-2 pi, 2 pi] radians); V1-8: 2 `vel` (SECMO-1: each component in
/// [-100, 100] m/s, the focus velocity), 3 `rotkey` (SECMO-9: key-only path
/// rotation, x and y in [-2 pi, 2 pi], the unwrapped yaw z in [-8 pi, 8 pi];
/// never a manifest arg, only a `path_key` record's `cam_rot` cells).
pub const V3_DOMAINS: [V3Domain; 6] = [
    V3Domain { name: "world", lo: [NEG | 0x469C_4000, NEG | 0x469C_4000, NEG | 0x44FA_0000], hi: [0x469C_4000, 0x469C_4000, 0x459C_4000] },
    V3Domain { name: "rot", lo: [NEG | RAD_BOUND_BITS; 3], hi: [RAD_BOUND_BITS; 3] },
    V3Domain { name: "vel", lo: [NEG | VEL_BOUND_BITS; 3], hi: [VEL_BOUND_BITS; 3] },
    V3Domain { name: "rotkey", lo: [NEG | RAD_BOUND_BITS, NEG | RAD_BOUND_BITS, NEG | ROTKEY_YAW_BOUND_BITS], hi: [RAD_BOUND_BITS, RAD_BOUND_BITS, ROTKEY_YAW_BOUND_BITS] },
    V3Domain { name: "carvel", lo: [NEG | CARVEL_XY_BITS, NEG | CARVEL_XY_BITS, NEG | CARVEL_Z_BITS], hi: [CARVEL_XY_BITS, CARVEL_XY_BITS, CARVEL_Z_BITS] },
    V3Domain { name: "camoff", lo: [NEG | CAMOFF_X_BITS, NEG | CAMOFF_Y_FAR_BITS, 0], hi: [CAMOFF_X_BITS, NEG | CAMOFF_Y_NEAR_BITS, CAMOFF_Z_BITS] },
];

/// N13 (combat camera v2): the `camoff` domain, the over-the-shoulder camera's
/// offset from the player (ATTACH_CAM_TO_ENTITY, relative: x right, y
/// forward, z up): x in [-1.5, 1.5] m, y in [-5, -2] m (always behind the
/// player), z in [0, 2.5] m. Only the `cam_attach` plan native takes it.
pub const CAMOFF_X_BITS: u32 = 0x3FC0_0000;
pub const CAMOFF_Y_FAR_BITS: u32 = 0x40A0_0000;
pub const CAMOFF_Y_NEAR_BITS: u32 = 0x4000_0000;
pub const CAMOFF_Z_BITS: u32 = 0x4020_0000;

/// R21 S4b (SECST-5, SECDR-8): the `carvel` domain, the drive controller's
/// vehicle velocity: x and y each in [-20, 20] m/s, z in [-5, 5] m/s.
pub const CARVEL_XY_BITS: u32 = 0x41A0_0000;
pub const CARVEL_Z_BITS: u32 = 0x40A0_0000;

/// V1-8 (SECMO-1): the `vel` domain bound (100 m/s per component) as f32 bits.
pub const VEL_BOUND_BITS: u32 = 0x42C8_0000;
/// V1-8 (SECMO-9): the key-only `rotkey` yaw bound, the f32 nearest 8 pi
/// (`RAD_BOUND_BITS` times 4, exactly).
pub const ROTKEY_YAW_BOUND_BITS: u32 = 0x41C9_0FDB;
/// V1-8: the `v3` domain ids by name (indices into [`V3_DOMAINS`]).
pub const V3_WORLD: u8 = 0;
pub const V3_ROT: u8 = 1;
pub const V3_VEL: u8 = 2;
pub const V3_ROTKEY: u8 = 3;
pub const V3_CARVEL: u8 = 4;
pub const V3_CAMOFF: u8 = 5;

/// The `rad` bound as an f32.
pub fn rad_bound() -> f32 {
    f32::from_bits(RAD_BOUND_BITS)
}

/// Proof level; the order is the trust order (`Disputed` lowest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    Disputed,
    TableOnly,
    InGame,
}

impl Proof {
    pub fn as_str(self) -> &'static str {
        match self {
            Proof::Disputed => "disputed",
            Proof::TableOnly => "table_only",
            Proof::InGame => "in_game",
        }
    }
}

/// Budget class of a native (plan record byte 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Budget {
    None = 0,
    Explosion = 1,
    Fire = 2,
    Spawn = 3,
}

impl Budget {
    pub const ALL: [Budget; 4] = [Budget::None, Budget::Explosion, Budget::Fire, Budget::Spawn];
    pub fn from_u8(b: u8) -> Option<Budget> {
        Budget::ALL.into_iter().find(|x| *x as u8 == b)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Budget::None => "none",
            Budget::Explosion => "explosion",
            Budget::Fire => "fire",
            Budget::Spawn => "spawn",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    Enum,
    Model,
}

/// The typed domain of one arg cell (SECV1-4). There is no pointer, string
/// or raw-handle type: a plan can never supply one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgShape {
    I32 { lo: i32, hi: i32 },
    /// Finite, normal-or-zero f32 in `[lo, hi]`.
    F32 { lo: i32, hi: i32 },
    Bool,
    /// Index into an `enum` list.
    Enum(u16),
    /// Index into a `model` list.
    Model(u16),
    /// A slot the Director fills from handles it owns; the plan cell is zero.
    Handle(u16),
    /// A Director-owned buffer; the plan cell is zero.
    Buffer(u16),
    /// V1-5b.1: a Director-owned 2-cell entity of this handle kind (lo, hi);
    /// both plan cells are zero.
    Entity(u16),
    /// V1-5b.1: one Vector3 in 2 cells (x bits | y bits << 32, then z bits)
    /// in the `V3_DOMAINS` entry with this id.
    V3(u8),
    /// V1-5b.1: one f32 in radians in [-2 pi, 2 pi] (`RAD_BOUND_BITS`).
    Rad,
}

/// One plan cell's shape (V1-5b.1 D2: the C header carries one entry per
/// cell; 2-cell args are expanded into two typed cells).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellShape {
    /// A 1-cell arg (never `Entity` or `V3`).
    One(ArgShape),
    EntityLo(u16),
    EntityHi(u16),
    V3Xy(u8),
    V3Z(u8),
}

impl CellShape {
    /// `(type, a, b)` as generated into the C header.
    pub fn c_triple(self, m: &Manifest) -> (u8, i64, i64) {
        match self {
            CellShape::One(a) => a.c_triple(m),
            CellShape::EntityLo(k) => (arg_type::ENTITY_LO, k as i64, 0),
            CellShape::EntityHi(k) => (arg_type::ENTITY_HI, k as i64, 0),
            CellShape::V3Xy(d) => (arg_type::V3_XY, d as i64, 0),
            CellShape::V3Z(d) => (arg_type::V3_Z, d as i64, 0),
        }
    }
}

/// The per-cell layout of an arg list (V1-5b.1: the cell cursor used by the
/// decoder, the record proof, the compiler and the C header).
pub fn cell_layout(args: &[ArgShape]) -> Vec<CellShape> {
    let mut v = Vec::with_capacity(args.len() * 2);
    for a in args {
        match *a {
            ArgShape::Entity(k) => v.extend([CellShape::EntityLo(k), CellShape::EntityHi(k)]),
            ArgShape::V3(d) => v.extend([CellShape::V3Xy(d), CellShape::V3Z(d)]),
            other => v.push(CellShape::One(other)),
        }
    }
    v
}

/// Cells taken by an arg list.
pub fn cell_count(args: &[ArgShape]) -> usize {
    args.iter().map(|a| a.cells()).sum()
}

/// Numeric type tags (generated into the C header).
pub mod arg_type {
    pub const I32: u8 = 1;
    pub const F32: u8 = 2;
    pub const BOOL: u8 = 3;
    pub const ENUM: u8 = 4;
    pub const MODEL: u8 = 5;
    pub const HANDLE: u8 = 6;
    pub const BUFFER: u8 = 7;
    /// V1-5b.1 (D2): per-cell tags of the 2-cell kinds, and `rad`.
    pub const ENTITY_LO: u8 = 8;
    pub const ENTITY_HI: u8 = 9;
    pub const V3_XY: u8 = 10;
    pub const V3_Z: u8 = 11;
    pub const RAD: u8 = 12;
}

impl ArgShape {
    /// Cells this arg takes (V1-5b.1).
    pub fn cells(self) -> usize {
        match self {
            ArgShape::Entity(_) | ArgShape::V3(_) => 2,
            _ => 1,
        }
    }
    /// Tag of a 1-cell arg; the first cell's tag for a 2-cell arg.
    pub fn type_tag(self) -> u8 {
        match self {
            ArgShape::I32 { .. } => arg_type::I32,
            ArgShape::F32 { .. } => arg_type::F32,
            ArgShape::Bool => arg_type::BOOL,
            ArgShape::Enum(_) => arg_type::ENUM,
            ArgShape::Model(_) => arg_type::MODEL,
            ArgShape::Handle(_) => arg_type::HANDLE,
            ArgShape::Buffer(_) => arg_type::BUFFER,
            ArgShape::Entity(_) => arg_type::ENTITY_LO,
            ArgShape::V3(_) => arg_type::V3_XY,
            ArgShape::Rad => arg_type::RAD,
        }
    }
    /// `(type, a, b)` as generated into the C header: bounds for numbers,
    /// the list / kind index (and list length) for the others.
    pub fn c_triple(self, m: &Manifest) -> (u8, i64, i64) {
        match self {
            ArgShape::I32 { lo, hi } | ArgShape::F32 { lo, hi } => (self.type_tag(), lo as i64, hi as i64),
            ArgShape::Bool => (self.type_tag(), 0, 1),
            ArgShape::Enum(l) | ArgShape::Model(l) => (self.type_tag(), l as i64, m.lists[l as usize].values.len() as i64),
            ArgShape::Handle(k) | ArgShape::Buffer(k) | ArgShape::Entity(k) => (self.type_tag(), k as i64, 0),
            ArgShape::V3(d) => (self.type_tag(), d as i64, 0),
            ArgShape::Rad => (self.type_tag(), 0, 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub action: String,
    pub name: String,
    pub native_id: u64,
    pub args: Vec<ArgShape>,
    /// V1-5b.1 (SECV15B1-2): what the native returns (the Director keeps
    /// only `cam_create`'s camera handle).
    pub returns: Returns,
    pub budget: Budget,
    pub proof: Proof,
    pub proof_source: String,
    pub source: String,
    /// Executable-table index; `None` for `disputed` entries.
    pub index: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferKind {
    pub name: String,
    pub size_bytes: u32,
    pub meaning: String,
    pub proof: Proof,
    pub proof_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandleKind {
    pub name: String,
    /// V1-5b.1: cells of this kind (player 2 = entity, camera 1).
    pub cells: u8,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    pub name: String,
    pub kind: ListKind,
    pub values: Vec<String>,
    /// SECV14-2: the exact value passed to the game for each entry of
    /// `values` (same order), with its proof.
    pub keys: Vec<ValueKey>,
}

/// SECV14-2: one list value's game key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueKey {
    pub key: u64,
    pub proof: Proof,
}

/// What a Director-internal native returns (SECV14-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    None,
    I32,
    Bool,
    V3,
    /// A Director-owned 1-cell handle of this kind.
    Handle(u16),
    /// V1-5b.1: a Director-owned 2-cell entity of this kind (both cells kept).
    Entity(u16),
    /// MO-3 (SECMO3-11): a 32-bit hash (ViceHook letter `h`), compared by the
    /// Director to an enum key; never stored or passed on.
    Hash,
}

/// Numeric return tags (generated into the C header as `LB_RET_*`).
pub mod ret_type {
    pub const NONE: u8 = 0;
    pub const I32: u8 = 1;
    pub const BOOL: u8 = 2;
    pub const V3: u8 = 3;
    pub const HANDLE: u8 = 4;
    pub const ENTITY: u8 = 5;
    /// MO-3: a 32-bit hash in the low half of cell 0.
    pub const HASH: u8 = 6;
}

impl Returns {
    pub fn tag(self) -> (u8, u16) {
        match self {
            Returns::None => (ret_type::NONE, 0),
            Returns::I32 => (ret_type::I32, 0),
            Returns::Bool => (ret_type::BOOL, 0),
            Returns::V3 => (ret_type::V3, 0),
            Returns::Handle(k) => (ret_type::HANDLE, k),
            Returns::Entity(k) => (ret_type::ENTITY, k),
            Returns::Hash => (ret_type::HASH, 0),
        }
    }
}

/// A native the Director calls on its own, never from a plan record
/// (SECV14-2). `index` is its position in `Manifest::director` (the
/// `LB_DN_*` table index).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorNative {
    pub action: String,
    pub name: String,
    pub native_id: u64,
    pub args: Vec<ArgShape>,
    pub returns: Returns,
    pub proof: Proof,
    pub proof_source: String,
    pub source: String,
}

/// A parsed, validated manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub pe_timestamp: u64,
    /// Every entry in file order, `disputed` included.
    pub natives: Vec<Entry>,
    pub buffers: Vec<BufferKind>,
    pub handles: Vec<HandleKind>,
    pub lists: Vec<List>,
    /// SECV14-2: Director-internal natives, in file order (every entry,
    /// `disputed` included: the Director refuses to arm a plan whose call
    /// set names a disputed one).
    pub director: Vec<DirectorNative>,
    /// Executable table: indices into `natives`, in table order.
    pub table: Vec<usize>,
    /// `lbench-manifest-table/1` bytes.
    pub canon: Vec<u8>,
    pub sha256: [u8; 32],
    /// Arg cells per plan record (`K`): the most cells in the executable table.
    pub k: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    schema: String,
    game_build: RawBuild,
    native: Vec<RawNative>,
    buffer: Vec<RawBuffer>,
    handle: Vec<RawHandle>,
    list: Vec<RawList>,
    director_native: Vec<RawDirectorNative>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDirectorNative {
    action: String,
    name: String,
    id: String,
    args: Vec<String>,
    returns: String,
    proof: Proof,
    proof_source: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawValue {
    name: String,
    key: String,
    proof: Proof,
    proof_source: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuild {
    version: String,
    pe_timestamp: u64,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNative {
    action: String,
    name: String,
    id: String,
    args: Vec<String>,
    returns: Option<String>,
    budget: Budget,
    proof: Proof,
    proof_source: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuffer {
    name: String,
    size_bytes: u32,
    meaning: String,
    proof: Proof,
    proof_source: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHandle {
    name: String,
    cells: u8,
    meaning: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawList {
    name: String,
    kind: ListKind,
    value: Vec<RawValue>,
    source: String,
}

fn name_ok(s: &str, extra: char) -> bool {
    (1..=32).contains(&s.len()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == extra)
}

fn text_ok(s: &str) -> bool {
    s.len() <= 300 && s.chars().all(|c| (' '..='~').contains(&c) || (c as u32 >= 0xA0 && !(0x202A..=0x202E).contains(&(c as u32)) && !(0x2066..=0x2069).contains(&(c as u32))))
}

fn bad<T>(what: impl Into<String>) -> Result<T, PackErr> {
    err(Code::Manifest, what)
}

impl Manifest {
    /// Parse and validate manifest text.
    pub fn parse(text: &str) -> Result<Manifest, PackErr> {
        let raw: RawManifest = toml::from_str(text).map_err(|e| PackErr::new(Code::Manifest, e.message().to_string()))?;
        if raw.schema != SCHEMA {
            return bad("schema");
        }
        let b = &raw.game_build;
        if b.version.is_empty() || !b.version.chars().all(|c| c.is_ascii_digit() || c == '.') || b.pe_timestamp == 0 || b.source.trim().is_empty() {
            return bad("game_build");
        }
        let mut handles = Vec::new();
        for h in &raw.handle {
            if !name_ok(&h.name, '_') || handles.iter().any(|x: &HandleKind| x.name == h.name) || !text_ok(&h.meaning) || !(1..=2).contains(&h.cells) {
                return bad(format!("handle {}", h.name));
            }
            handles.push(HandleKind { name: h.name.clone(), cells: h.cells, meaning: h.meaning.clone() });
        }
        let mut buffers = Vec::new();
        for x in &raw.buffer {
            if !name_ok(&x.name, '_') || buffers.iter().any(|y: &BufferKind| y.name == x.name) || !(1..=64).contains(&x.size_bytes) || !text_ok(&x.meaning) || !text_ok(&x.source) || x.source.trim().is_empty() {
                return bad(format!("buffer {}", x.name));
            }
            if x.proof == Proof::InGame && x.proof_source.trim().is_empty() {
                return bad(format!("buffer {}: in_game with an empty proof_source", x.name));
            }
            buffers.push(BufferKind { name: x.name.clone(), size_bytes: x.size_bytes, meaning: x.meaning.clone(), proof: x.proof, proof_source: x.proof_source.clone() });
        }
        let mut lists: Vec<List> = Vec::new();
        for l in &raw.list {
            if !name_ok(&l.name, '_') || lists.iter().any(|y| y.name == l.name) || l.value.is_empty() || l.value.len() > 255 || l.source.trim().is_empty() || !text_ok(&l.source) {
                return bad(format!("list {}", l.name));
            }
            let mut values: Vec<String> = Vec::new();
            let mut keys = Vec::new();
            for v in &l.value {
                if !name_ok(&v.name, '-') || values.contains(&v.name) {
                    return bad(format!("list {} value", l.name));
                }
                let key = parse_key(&v.key, l.kind).ok_or_else(|| PackErr::new(Code::Manifest, format!("list {} value {}: key", l.name, v.name)))?;
                // A zero key is only a documented placeholder, never usable;
                // MO-4 (SECMO4-5): except in `explosion_tag`, where 0 is the
                // GRENADE tag (the key is the tag number pushed to the game).
                let zero_ok = l.name == ZERO_KEY_LIST && l.kind == ListKind::Enum && v.key == "0x0" && v.proof != Proof::Disputed;
                if !zero_ok && (key == 0) != (v.proof == Proof::Disputed && v.key == "0x0") {
                    return bad(format!("list {} value {}: a zero key must be the disputed placeholder 0x0", l.name, v.name));
                }
                if v.proof == Proof::InGame && v.proof_source.trim().is_empty() {
                    return bad(format!("list {} value {}: in_game with an empty proof_source", l.name, v.name));
                }
                if v.source.trim().is_empty() || !text_ok(&v.source) || !text_ok(&v.proof_source) {
                    return bad(format!("list {} value {}: source", l.name, v.name));
                }
                values.push(v.name.clone());
                keys.push(ValueKey { key, proof: v.proof });
            }
            lists.push(List { name: l.name.clone(), kind: l.kind, values, keys });
        }
        let mut natives: Vec<Entry> = Vec::new();
        let mut table = Vec::new();
        for n in &raw.native {
            if !name_ok(&n.action, '_') || natives.iter().any(|y| y.action == n.action) {
                return bad(format!("action {}", n.action));
            }
            if n.name.is_empty() || n.name.len() > 64 || !n.name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == 'x') {
                return bad(format!("{}: name", n.action));
            }
            let Some(native_id) = parse_id(&n.id) else {
                return bad(format!("{}: id", n.action));
            };
            if DENIED_IDS.contains(&native_id) {
                return bad(format!("{}: a raw VI_CREATE_* id is never callable (SECST-1)", n.action));
            }
            let mut args = Vec::new();
            for a in &n.args {
                args.push(parse_shape(a, &lists, &handles, &buffers).ok_or_else(|| PackErr::new(Code::Manifest, format!("{}: arg {a:?}", n.action)))?);
            }
            if cell_count(&args) > MAX_ARGS {
                return bad(format!("{}: too many arg cells", n.action));
            }
            // V1-8: `rotkey` is key-only and `vel` is Director-computed; no
            // plan native takes either.
            if args.iter().any(|a| matches!(a, ArgShape::V3(d) if *d == V3_ROTKEY || *d == V3_VEL)) {
                return bad(format!("{}: v3 rotkey/vel is not a plan arg", n.action));
            }
            // N13: `camoff` is only the camera attach offset, and that attach
            // (and the weapon equip) only ever names the player entity.
            if args.iter().any(|a| matches!(a, ArgShape::V3(d) if *d == V3_CAMOFF)) && n.action != CAM_ATTACH_ACTION {
                return bad(format!("{}: v3 camoff is only the {CAM_ATTACH_ACTION} offset", n.action));
            }
            if PLAYER_ONLY_ACTIONS.contains(&n.action.as_str()) {
                let ents: Vec<&str> = n.args.iter().map(String::as_str).filter(|a| a.starts_with("entity ") || a.starts_with("handle ")).collect();
                let want: &[&str] = if n.action == CAM_ATTACH_ACTION { &["handle camera", "entity player"] } else { &["entity player"] };
                if ents != want {
                    return bad(format!("{}: names the camera and the player entity only", n.action));
                }
            }
            let returns = match &n.returns {
                None => Returns::None,
                Some(r) => parse_returns(r, &handles).ok_or_else(|| PackErr::new(Code::Manifest, format!("{}: returns", n.action)))?,
            };
            if n.proof == Proof::InGame && n.proof_source.trim().is_empty() {
                return bad(format!("{}: in_game with an empty proof_source", n.action));
            }
            if n.source.trim().is_empty() || !text_ok(&n.source) || !text_ok(&n.proof_source) {
                return bad(format!("{}: source", n.action));
            }
            let index = if n.proof == Proof::Disputed {
                None
            } else {
                let i = u16::try_from(table.len()).map_err(|_| PackErr::new(Code::Manifest, "table too large"))?;
                table.push(natives.len());
                Some(i)
            };
            natives.push(Entry { action: n.action.clone(), name: n.name.clone(), native_id, args, returns, budget: n.budget, proof: n.proof, proof_source: n.proof_source.clone(), source: n.source.clone(), index });
        }
        if table.is_empty() {
            return bad("empty executable table");
        }
        let mut director: Vec<DirectorNative> = Vec::new();
        for n in &raw.director_native {
            let what = format!("director_native {}", n.action);
            if !name_ok(&n.action, '_') || director.iter().any(|y| y.action == n.action) || director.len() >= 64 {
                return bad(what);
            }
            if n.name.is_empty() || n.name.len() > 64 || !n.name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == 'x') {
                return bad(format!("{what}: name"));
            }
            let Some(native_id) = parse_id(&n.id) else { return bad(format!("{what}: id")) };
            if DENIED_IDS.contains(&native_id) {
                return bad(format!("{what}: a raw VI_CREATE_* id is never callable (SECST-1)"));
            }
            let mut args = Vec::new();
            for a in &n.args {
                let s = parse_shape(a, &lists, &handles, &buffers).ok_or_else(|| PackErr::new(Code::Manifest, format!("{what}: arg {a:?}")))?;
                // SECV14-2: only the closed plan types, and Director-owned
                // handles; no buffer (SECV14-6) and no enum/model (keys
                // come only from plan records). R20 S3a (SECST-3): the one
                // exception is the Director-only vehicle buffer, as the sole
                // arg of a delete native (checked after the loop).
                let vehicle_ref = matches!(s, ArgShape::Buffer(k) if buffers[k as usize].name == DIRECTOR_BUFFER && buffers[k as usize].size_bytes == 16);
                if !vehicle_ref && matches!(s, ArgShape::Buffer(_) | ArgShape::Enum(_) | ArgShape::Model(_) | ArgShape::V3(V3_ROTKEY)) {
                    return bad(format!("{what}: arg kind {a:?} is not allowed for a Director-internal native"));
                }
                args.push(s);
            }
            if args.iter().any(|a| matches!(a, ArgShape::Buffer(_))) && (args.len() != 1 || !DIRECTOR_DELETES.contains(&n.action.as_str())) {
                return bad(format!("{what}: the vehicle buffer is only the sole arg of a delete native"));
            }
            if cell_count(&args) > MAX_ARGS {
                return bad(format!("{what}: too many arg cells"));
            }
            let returns = parse_returns(&n.returns, &handles).ok_or_else(|| PackErr::new(Code::Manifest, format!("{what}: returns")))?;
            if n.proof == Proof::InGame && n.proof_source.trim().is_empty() {
                return bad(format!("{what}: in_game with an empty proof_source"));
            }
            if n.source.trim().is_empty() || !text_ok(&n.source) || !text_ok(&n.proof_source) {
                return bad(format!("{what}: source"));
            }
            director.push(DirectorNative { action: n.action.clone(), name: n.name.clone(), native_id, args, returns, proof: n.proof, proof_source: n.proof_source.clone(), source: n.source.clone() });
        }
        for need in DIRECTOR_REQUIRED {
            if !director.iter().any(|d| d.action == need) {
                return bad(format!("director_native {need} is required"));
            }
        }
        // V1-5b.1 (D1): K counts cells, not args.
        let k = table.iter().map(|&i| cell_count(&natives[i].args)).max().unwrap_or(0).max(1);
        if director.iter().any(|d| cell_count(&d.args) > k) {
            return bad("a director_native takes more cells than K");
        }
        // SECST-12: K stays below 14, so no plan record can carry the 14-cell
        // VI_CREATE_*_ASYNC shape (spawns go only through the pinned ViceHook
        // export, SECST-1); the Director call set is a 64-bit mask.
        if k >= PLAN_K_LIMIT {
            return bad(format!("K = {k} must stay below {PLAN_K_LIMIT} (SECST-12)"));
        }
        if director.len() > DNATIVE_LIMIT {
            return bad(format!("more than {DNATIVE_LIMIT} director_native entries (SECST-12)"));
        }
        let mut m = Manifest { version: b.version.clone(), pe_timestamp: b.pe_timestamp, natives, buffers, handles, lists, director, table, canon: Vec::new(), sha256: [0; 32], k };
        m.canon = m.canonical_table();
        m.sha256 = Sha256::digest(&m.canon).into();
        Ok(m)
    }

    /// The executable entry at plan index `i`.
    pub fn exec(&self, i: usize) -> Option<&Entry> {
        self.table.get(i).map(|&n| &self.natives[n])
    }

    pub fn entry(&self, action: &str) -> Option<&Entry> {
        self.natives.iter().find(|e| e.action == action)
    }

    pub fn list_index(&self, name: &str) -> Option<u16> {
        self.lists.iter().position(|l| l.name == name).map(|i| i as u16)
    }

    pub fn handle_index(&self, name: &str) -> Option<u16> {
        self.handles.iter().position(|l| l.name == name).map(|i| i as u16)
    }

    /// The Director-internal native with this action, and its index.
    pub fn director_native(&self, action: &str) -> Option<(u16, &DirectorNative)> {
        self.director.iter().position(|d| d.action == action).map(|i| (i as u16, &self.director[i]))
    }

    /// The Director's call set of Director-internal natives for a list of
    /// plan records (FORMAT.md "Director call set"; the C Director applies
    /// the same rule). Indices into `director`, ascending. V1-8: the action
    /// rules read only `kind == 0` records; a `path_header` record adds the
    /// readiness/readback natives, and one with `focus = 1` the focus pair.
    pub fn director_call_set(&self, records: &[crate::plan::Record]) -> Vec<u16> {
        let has = |action: &str| records.iter().any(|r| r.kind == crate::plan::KIND_ACTION && self.exec(r.index as usize).is_some_and(|e| e.action == action));
        let headers: Vec<&crate::plan::Record> = records.iter().filter(|r| r.kind == crate::plan::KIND_PATH_HEADER).collect();
        let mut want: Vec<&str> = DIRECTOR_ALWAYS.to_vec();
        // MO-3 (SECMO3-1, -12): a clock record implies the hours and minutes readback.
        if has("clock") {
            want.extend(DIRECTOR_CLOCK);
        }
        // MO-3 (SECMO3-7, -11): a weather record implies its readback and its release.
        if has("weather") {
            want.extend(DIRECTOR_WEATHER);
            want.extend(DIRECTOR_WORLD);
        }
        // MO-3 (SECMO3-7): the persistent cap implies its teardown restore.
        if has("density_cap") {
            want.push("density_cap_restore");
        }
        // MO-3 (SECMO3-8, -13): an every-frame record implies the DENSITY tick coverage.
        if records.iter().any(|r| r.kind == crate::plan::KIND_ACTION && r.every_frames == 1) {
            want.push("frame_count");
        }
        if has("cam_create") {
            want.extend(["cam_render_off", "cam_destroy"]);
        }
        // MO-4 (SECMO4-1): an explosion or a fire implies the teardown fire stop
        // and the fire count readback.
        if has("fire") || has("explosion") {
            want.extend(DIRECTOR_FX);
        }
        // R20 S3a (SECST-3): a vehicle spawn implies its teardown delete sequence.
        if has("spawn_vehicle") {
            want.extend(DIRECTOR_VEHICLE);
            // R23 find 1/2: the teardown seat scan and the driver-seat confirm.
            want.push("seat_ped");
        }
        // R21 S4a (SECDR-4): a seat record implies the seat, its positive
        // readbacks and the unseat; with a wanted cap (SECDR-9, SECST-6) also
        // the cap read, its teardown restore and the 1 Hz level readback.
        if has("seat_vehicle") {
            want.extend(DIRECTOR_SEAT);
            want.extend(DIRECTOR_UNSEAT);
            // H2: the player invincible while seated (restored at the teardown).
            want.push("player_invincible");
            if has("wanted_max") {
                want.extend(DIRECTOR_WANTED);
            }
            // R21 S4b (SECDR-7, -8): route points add the drive writes,
            // the vehicle readback and the teardown stop.
            if has("drive_point") {
                want.extend(DIRECTOR_DRIVE);
            }
        }
        // V1-5b.VS (SECVS-1): a teleport implies the load sequence's natives.
        // R21: and the player guard's readbacks.
        if has("teleport") {
            want.extend(["freeze", "request_collision", "has_collision"]);
            want.extend(DIRECTOR_GUARD);
        }
        // R26 S8: a crowd carrier implies the item-set count natives.
        if has("crowd") {
            want.extend(DIRECTOR_CROWD);
        }
        // V1-8 (SECMO-2): a camera path implies readiness, readback and tick
        // coverage; `focus = camera` implies the focus pair.
        if !headers.is_empty() {
            want.extend(DIRECTOR_MOTION);
        }
        if headers.iter().any(|r| crate::plan::header_fields(r.cells.first().copied().unwrap_or(0)).is_some_and(|h| h.focus)) {
            want.extend(DIRECTOR_FOCUS);
        }
        let mut v: Vec<u16> = want.iter().filter_map(|a| self.director_native(a).map(|(i, _)| i)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// A native's effective proof: the lowest of its own and of every
    /// buffer kind it uses (SECV13-1).
    pub fn effective_proof(&self, e: &Entry) -> Proof {
        e.args
            .iter()
            .filter_map(|a| match a {
                ArgShape::Buffer(k) => Some(self.buffers[*k as usize].proof),
                _ => None,
            })
            .fold(e.proof, Proof::min)
    }

    /// True when the table has an `in_game` native that reports online
    /// state (R1.2a / E7). v1 has none.
    pub fn has_online_native(&self) -> bool {
        self.table.iter().any(|&i| self.natives[i].action == "online_state" && self.natives[i].proof == Proof::InGame)
    }

    /// Canonical arg-shape text of one entry.
    pub fn shape_text(&self, e: &Entry) -> String {
        e.args.iter().map(|a| self.arg_text(*a)).collect::<Vec<_>>().join(",")
    }

    fn arg_text(&self, a: ArgShape) -> String {
        match a {
            ArgShape::I32 { lo, hi } => format!("i32 {lo} {hi}"),
            ArgShape::F32 { lo, hi } => format!("f32 {lo} {hi}"),
            ArgShape::Bool => "bool".into(),
            ArgShape::Enum(l) => format!("enum {}", self.lists[l as usize].name),
            ArgShape::Model(l) => format!("model {}", self.lists[l as usize].name),
            ArgShape::Handle(k) => format!("handle {}", self.handles[k as usize].name),
            ArgShape::Buffer(k) => format!("buffer {}", self.buffers[k as usize].name),
            ArgShape::Entity(k) => format!("entity {}", self.handles[k as usize].name),
            ArgShape::V3(d) => format!("v3 {}", V3_DOMAINS[d as usize].name),
            ArgShape::Rad => "rad".into(),
        }
    }

    /// `lbench-manifest-table/1` (SECV13-13): one line per executable entry,
    /// `index \t native_id \t action \t proof \t arg-shape \t returns \n`
    /// (V1-5b.1: `returns` added), then one line per buffer kind,
    /// `buf \t name \t size_bytes \t proof \n`; then (V1-5b.1,
    /// SECV15B1-10) one line per handle kind, `hnd \t name \t cells \n`, one
    /// line per v3 domain, `v3 \t id \t name \t xlo \t xhi \t ylo \t yhi \t
    /// zlo \t zhi \n` (f32 bits, 8 lowercase hex each), and
    /// `rad \t lo \t hi \n` (f32 bits); then
    /// (SECV14-2) one line per list value key,
    /// `key \t list \t value \t key (16 lowercase hex) \t proof \n`, and one
    /// line per Director-internal native,
    /// `dn \t index \t native_id \t action \t proof \t arg-shape \t returns \n`.
    pub fn canonical_table(&self) -> Vec<u8> {
        let mut s = String::new();
        for (i, &n) in self.table.iter().enumerate() {
            let e = &self.natives[n];
            s.push_str(&format!("{i}\t{:016x}\t{}\t{}\t{}\t{}\n", e.native_id, e.action, e.proof.as_str(), self.shape_text(e), self.returns_text(e.returns)));
        }
        for b in &self.buffers {
            s.push_str(&format!("buf\t{}\t{}\t{}\n", b.name, b.size_bytes, b.proof.as_str()));
        }
        for h in &self.handles {
            s.push_str(&format!("hnd\t{}\t{}\n", h.name, h.cells));
        }
        for (i, d) in V3_DOMAINS.iter().enumerate() {
            s.push_str(&format!("v3\t{i}\t{}\t{:08x}\t{:08x}\t{:08x}\t{:08x}\t{:08x}\t{:08x}\n", d.name, d.lo[0], d.hi[0], d.lo[1], d.hi[1], d.lo[2], d.hi[2]));
        }
        s.push_str(&format!("rad\t{:08x}\t{:08x}\n", RAD_BOUND_BITS | 0x8000_0000, RAD_BOUND_BITS));
        for l in &self.lists {
            for (v, k) in l.values.iter().zip(&l.keys) {
                s.push_str(&format!("key\t{}\t{}\t{:016x}\t{}\n", l.name, v, k.key, k.proof.as_str()));
            }
        }
        for (i, d) in self.director.iter().enumerate() {
            let shape = d.args.iter().map(|a| self.arg_text(*a)).collect::<Vec<_>>().join(",");
            s.push_str(&format!("dn\t{i}\t{:016x}\t{}\t{}\t{}\t{}\n", d.native_id, d.action, d.proof.as_str(), shape, self.returns_text(d.returns)));
        }
        s.into_bytes()
    }

    /// Canonical text of a return kind.
    pub fn returns_text(&self, r: Returns) -> String {
        match r {
            Returns::None => "none".into(),
            Returns::I32 => "i32".into(),
            Returns::Bool => "bool".into(),
            Returns::V3 => "v3".into(),
            Returns::Handle(k) => format!("handle {}", self.handles[k as usize].name),
            Returns::Entity(k) => format!("entity {}", self.handles[k as usize].name),
            Returns::Hash => "hash".into(),
        }
    }
}

/// Director-internal natives every call set holds (FORMAT.md).
pub const DIRECTOR_ALWAYS: [&str; 3] = ["player_ped_id", "game_timer", "entity_coords"];
/// V1-8 (SECMO-2): the Director-internal natives a camera path adds.
pub const DIRECTOR_MOTION: [&str; 3] = ["cam_rendering", "final_cam_coord", "frame_count"];
/// V1-8 (SECMO-2): the Director-internal natives `focus = camera` adds.
pub const DIRECTOR_FOCUS: [&str; 2] = ["focus_set", "focus_clear"];
/// MO-4 (SECMO4-5): the one enum list whose values may carry key 0 (a real
/// tag number, not a placeholder).
pub const ZERO_KEY_LIST: &str = "explosion_tag";
/// MO-4 (SECMO4-1): the Director-internal natives an explosion or fire record adds.
pub const DIRECTOR_FX: [&str; 3] = ["fire_stop", "fire_count", "player_invincible"];
/// MO-3 (SECMO3-1): the Director-internal natives a clock record adds.
pub const DIRECTOR_CLOCK: [&str; 2] = ["clock_hours", "clock_minutes"];
/// MO-3 (SECMO3-1, -7): the Director-internal natives a weather record adds.
pub const DIRECTOR_WEATHER: [&str; 2] = ["weather_next", "weather_clear_persist"];
/// R23 find 3: the world restore a weather record adds (VISE
/// world_director.luau:181-188): weather override and freeze, wind, time
/// scale, clock pause. Every probe step but the corpus allows them.
pub const DIRECTOR_WORLD: [&str; 5] = ["weather_override_clear", "weather_unfreeze", "wind_reset", "time_scale_reset", "clock_unpause"];
/// R20 S3a (SECST-3): the Director-internal natives a `spawn_vehicle` record
/// adds (the teardown delete sequence and its readback).
pub const DIRECTOR_VEHICLE: [&str; 4] = ["veh_mission", "veh_exists", "veh_delete", "veh_delete_entity"];
/// R21 S4a (SECDR-4): the Director-internal natives a `seat_vehicle` record
/// adds (seat, the positive in-vehicle and on-foot readbacks, the unseat).
/// F7: and the one ground placement of the seated vehicle before the settle hold.
pub const DIRECTOR_SEAT: [&str; 6] = ["veh_seat", "veh_in", "on_foot", "unseat", "leave", "veh_ground"];
/// R23 find 1: the unseat confirm (IS_PED_IN_ANY_VEHICLE) and the bounded
/// forced-out fallback (unfreeze, collision on, place +0.05 z, heading) a
/// `seat_vehicle` record adds.
pub const DIRECTOR_UNSEAT: [&str; 5] = ["ped_in_any", "ped_collision", "ped_place", "ped_heading", "freeze"];
/// R21 S4a (SECDR-9, SECST-6): the Director-internal natives a `seat_vehicle`
/// record adds together with a `wanted_max` record (the cap read before the
/// set, its teardown restore, the 1 Hz wanted level readback).
pub const DIRECTOR_WANTED: [&str; 3] = ["wanted_get_max", "wanted_restore", "wanted_level"];
/// R21: the player guard's readbacks (dead, health, in water), added by a
/// `teleport` record (every scene that moves the player has one).
pub const DIRECTOR_GUARD: [&str; 3] = ["player_dead", "player_health", "player_water"];
/// R26 S8: the Director-internal natives a `crowd` carrier adds (one count:
/// create the item set, fill it with the entities near the player, read its
/// size, destroy it, all in one step).
pub const DIRECTOR_CROWD: [&str; 4] = ["crowd_set_new", "crowd_near", "crowd_size", "crowd_set_free"];
/// R21 S4b (SECDR-7, -8): the Director-internal natives a `drive_point`
/// record adds together with a `seat_vehicle` record.
pub const DIRECTOR_DRIVE: [&str; 5] = ["veh_coords", "veh_velocity", "veh_heading", "veh_stop", "veh_freeze"];
/// R20 S3a (SECST-3): the delete natives, the only Director natives that may
/// take a buffer, and only [`DIRECTOR_BUFFER`] as their sole arg.
pub const DIRECTOR_DELETES: [&str; 2] = ["veh_delete", "veh_delete_entity"];
/// R20 S3a (SECST-3): the Director-only 16-byte vehicle buffer kind.
pub const DIRECTOR_BUFFER: &str = "vehicle_ref";
/// R20 S3a (SECST-1): the raw async create natives of the pinned ViceHook
/// table (`VI_CREATE_OBJECT_ASYNC`, `VI_CREATE_PED_ASYNC`,
/// `VI_CREATE_VEHICLE_ASYNC`, `VI_CREATE_WORLD_ITEM_ASYNC`). No manifest row
/// may carry one: spawns go only through the pinned `spawnVehicle` export.
pub const DENIED_IDS: [u64; 4] = [0xB5D9_3148_0F97_5EE7, 0x84FA_C91E_D5FE_7B56, 0xE964_9529_58DE_F7B3, 0x369B_62E9_F091_CA37];
/// N13 (combat camera v2): the over-the-shoulder attach (its offset is the
/// only `camoff` arg) and the plan natives whose one entity is the player.
pub const CAM_ATTACH_ACTION: &str = "cam_attach";
pub const PLAYER_ONLY_ACTIONS: [&str; 2] = ["cam_attach", "weapon"];
/// Director-internal natives the manifest must name.
const DIRECTOR_REQUIRED: [&str; 53] = [
    "crowd_set_new",
    "crowd_near",
    "crowd_size",
    "crowd_set_free",
    "player_invincible",
    "weather_override_clear",
    "weather_unfreeze",
    "wind_reset",
    "time_scale_reset",
    "clock_unpause",
    "ped_in_any",
    "seat_ped",
    "ped_collision",
    "ped_place",
    "ped_heading",
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "fire_stop",
    "cam_rendering",
    "final_cam_coord",
    "frame_count",
    "focus_set",
    "focus_clear",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "density_cap_restore",
    "fire_count",
    "veh_mission",
    "veh_exists",
    "veh_delete",
    "veh_delete_entity",
    "veh_seat",
    "veh_in",
    "on_foot",
    "unseat",
    "leave",
    "veh_ground",
    "wanted_get_max",
    "wanted_restore",
    "wanted_level",
    "veh_coords",
    "veh_velocity",
    "veh_heading",
    "veh_stop",
    "veh_freeze",
    "player_dead",
    "player_health",
    "player_water",
];

fn parse_id(s: &str) -> Option<u64> {
    let hex = s.strip_prefix("0x").filter(|h| h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit()));
    hex.and_then(|h| u64::from_str_radix(h, 16).ok()).filter(|v| *v != 0)
}

/// A list value key: `0x` and 1..=8 hex digits for an enum (a 32-bit
/// JOAAT), 1..=16 for a model (a 64-bit key).
fn parse_key(s: &str, kind: ListKind) -> Option<u64> {
    let max = match kind {
        ListKind::Enum => 8,
        ListKind::Model => 16,
    };
    let h = s.strip_prefix("0x").filter(|h| (1..=max).contains(&h.len()) && h.chars().all(|c| c.is_ascii_hexdigit()))?;
    u64::from_str_radix(h, 16).ok()
}

fn parse_returns(s: &str, handles: &[HandleKind]) -> Option<Returns> {
    match s.split(' ').collect::<Vec<_>>().as_slice() {
        ["none"] => Some(Returns::None),
        ["i32"] => Some(Returns::I32),
        ["bool"] => Some(Returns::Bool),
        ["v3"] => Some(Returns::V3),
        ["hash"] => Some(Returns::Hash),
        ["handle", n] => handles.iter().position(|h| h.name == *n && h.cells == 1).map(|i| Returns::Handle(i as u16)),
        ["entity", n] => handles.iter().position(|h| h.name == *n && h.cells == 2).map(|i| Returns::Entity(i as u16)),
        _ => None,
    }
}

fn parse_shape(s: &str, lists: &[List], handles: &[HandleKind], buffers: &[BufferKind]) -> Option<ArgShape> {
    let parts: Vec<&str> = s.split(' ').collect();
    let num = |t: &str| t.parse::<i32>().ok();
    let find = |name: &str, kind: ListKind| lists.iter().position(|l| l.name == name && l.kind == kind).map(|i| i as u16);
    match parts.as_slice() {
        ["i32", lo, hi] => Some(ArgShape::I32 { lo: num(lo)?, hi: num(hi)? }).filter(|a| matches!(a, ArgShape::I32 { lo, hi } if lo <= hi)),
        ["f32", lo, hi] => {
            let (lo, hi) = (num(lo)?, num(hi)?);
            // Bounds stay exactly representable as f32.
            (lo <= hi && lo.abs() <= 1 << 24 && hi.abs() <= 1 << 24).then_some(ArgShape::F32 { lo, hi })
        }
        ["bool"] => Some(ArgShape::Bool),
        ["enum", n] => find(n, ListKind::Enum).map(ArgShape::Enum),
        ["model", n] => find(n, ListKind::Model).map(ArgShape::Model),
        // V1-5b.1 (D1): `handle` only for 1-cell kinds, `entity` only for 2-cell kinds.
        ["handle", n] => handles.iter().position(|h| h.name == *n && h.cells == 1).map(|i| ArgShape::Handle(i as u16)),
        ["entity", n] => handles.iter().position(|h| h.name == *n && h.cells == 2).map(|i| ArgShape::Entity(i as u16)),
        ["buffer", n] => buffers.iter().position(|h| h.name == *n).map(|i| ArgShape::Buffer(i as u16)),
        ["v3", d] => V3_DOMAINS.iter().position(|x| x.name == *d).map(|i| ArgShape::V3(i as u8)),
        ["rad"] => Some(ArgShape::Rad),
        _ => None,
    }
}

static BUILTIN: LazyLock<Manifest> = LazyLock::new(|| Manifest::parse(MANIFEST_TOML).expect("the embedded manifest must parse and validate"));

/// The compiled-in manifest for game build 1.0.2.1.
pub fn builtin() -> &'static Manifest {
    &BUILTIN
}

/// SECST-12: K (cells per plan record) is always below this.
pub const PLAN_K_LIMIT: usize = 14;
/// SECST-12: at most this many director natives (the C call-set bitmask is 64 bits).
pub const DNATIVE_LIMIT: usize = 64;

/// Lower-case hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_parses_and_excludes_disputed() {
        let m = builtin();
        assert!(m.table.iter().all(|&i| m.natives[i].proof != Proof::Disputed));
        assert!(m.natives.iter().filter(|e| e.proof == Proof::Disputed).all(|e| e.index.is_none()));
        // G1: SHOOT_SINGLE_BULLET_BETWEEN_COORDS and TASK_GO_STRAIGHT_TO_COORD take 12 cells.
        assert_eq!(m.k, 12);
        let keys: usize = m.lists.iter().map(|l| l.keys.len()).sum();
        assert!(std::str::from_utf8(&m.canon).unwrap().lines().count() == m.table.len() + m.buffers.len() + m.handles.len() + V3_DOMAINS.len() + 1 + keys + m.director.len());
    }

    #[test]
    fn secst12_k_and_director_limits() {
        let m = builtin();
        assert!(m.k < PLAN_K_LIMIT, "LB_PLAN_K < 14");
        assert!(m.director.len() <= DNATIVE_LIMIT, "LB_DNATIVE_COUNT <= 64");
        // A 14-cell plan native (the VI_CREATE_*_ASYNC shape) is refused at load.
        let wide = (0..14).map(|_| "\"i32 0 1\"").collect::<Vec<_>>().join(", ");
        let t = MANIFEST_TOML.replacen("args = [\"f32 0 3\"]", &format!("args = [{wide}]"), 1);
        assert_ne!(t, MANIFEST_TOML);
        let e = Manifest::parse(&t).unwrap_err();
        assert_eq!(e.code, Code::Manifest);
        assert!(e.detail.contains("SECST-12"), "{}", e.detail);
    }

    #[test]
    fn in_game_needs_proof_source() {
        let t = MANIFEST_TOML.replacen("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"\"", 1);
        assert_ne!(t, MANIFEST_TOML);
        assert_eq!(Manifest::parse(&t).unwrap_err().code, Code::Manifest);
        let t = MANIFEST_TOML.replacen("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"launch step X\"", 1);
        assert!(Manifest::parse(&t).is_ok());
    }
}
