// SPDX-License-Identifier: GPL-3.0-or-later
//! `SetupIn`: S3's read contract for `mbench detect --json` output (R3-3 as
//! rewritten by R3-6 / PV3-S3-1). Only the shareable part is read, every read
//! field is validated through its newtype, unknown fields are ignored, and a
//! `private` key at any level rejects the document (`SETUP_HAS_PRIVATE`; the
//! check runs on the raw JSON before the typed parse).

use mbench_core::{SafeBranch, SafeHex, SafeKey, SafeModel, SafeSchema, SafeToken, SafeVersion, DETECT_SCHEMA};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

/// Most `optiscaler.ini[]` entries read (detect knows 12 keys).
pub const MAX_INI: usize = 16;
/// Most flags read (detect emits one ENV_NOT_REPRODUCED per user.ps1 line).
pub const MAX_FLAGS: usize = 1024;

/// Every `SetupIn` field (dotted, as serialized) and the detect JSON path it
/// is read from (R3-6 table). S3-15(e) checks both directions.
pub const FIELD_PATHS: &[(&str, &str)] = &[
    ("schema", "schema"),
    ("package.version", "shareable.package.version"),
    ("package.channel", "shareable.package.channel"),
    ("package.branch", "shareable.package.branch"),
    ("package.commit", "shareable.package.commit"),
    ("package.larp_exe_sha256", "shareable.package.larp_exe_sha256"),
    ("game.version", "shareable.game.version"),
    ("game.exe", "shareable.game.exe"),
    ("game.exe_sha256_prefix", "shareable.game.exe_sha256_prefix"),
    ("optiscaler.present", "shareable.optiscaler.present"),
    ("optiscaler.version", "shareable.optiscaler.version"),
    ("optiscaler.ini_present", "shareable.optiscaler.ini_present"),
    ("optiscaler.ini", "shareable.optiscaler.ini"),
    ("options_frame_rate", "shareable.options.frame_rate"),
    ("log_frame_rate", "shareable.log.frame_rate"),
    ("gpu.name", "shareable.hardware.gpu.name"),
    ("gpu.vendor_id", "shareable.hardware.gpu.vendor_id"),
    ("gpu.dedicated_vram_mb", "shareable.hardware.gpu.dedicated_vram_mb"),
    ("gpu.umd_driver_version", "shareable.hardware.gpu.umd_driver_version"),
    ("cpu", "shareable.hardware.cpu"),
    ("ram_mb", "shareable.hardware.ram_mb"),
    ("os_build", "shareable.hardware.os_build"),
    ("flags", "shareable.flags"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameExe {
    Known1021,
    Unknown,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PackageIn {
    pub version: Option<SafeVersion>,
    pub channel: Option<SafeToken>,
    pub branch: Option<SafeBranch>,
    pub commit: Option<SafeHex>,
    /// The runtime exe hash. Wire key unchanged until V1-7.
    #[serde(rename = "larp_exe_sha256")]
    pub exe_sha256: Option<SafeHex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GameIn {
    pub version: Option<SafeVersion>,
    pub exe: Option<GameExe>,
    /// Display only.
    pub exe_sha256_prefix: Option<SafeHex>,
}

/// One `optiscaler.ini[]` entry (values are a token, a path class or "withheld").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IniIn {
    pub section: SafeKey,
    pub key: SafeKey,
    pub value: SafeToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OptiIn {
    pub present: bool,
    pub version: Option<SafeVersion>,
    pub ini_present: bool,
    pub ini: Vec<IniIn>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuIn {
    pub name: Option<SafeModel>,
    #[serde(deserialize_with = "vendor_id")]
    pub vendor_id: u16,
    pub dedicated_vram_mb: u64,
    pub umd_driver_version: Option<SafeVersion>,
}

/// The read contract. Field names follow the R3-6 table (left column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupIn {
    pub schema: SafeSchema,
    pub package: PackageIn,
    pub game: GameIn,
    pub optiscaler: OptiIn,
    /// Display only (`options.ini`'s string).
    pub options_frame_rate: Option<SafeToken>,
    /// The frame-rate cap larp reported in play.log.
    pub log_frame_rate: Option<u32>,
    pub gpu: Option<GpuIn>,
    pub cpu: Option<SafeModel>,
    pub ram_mb: Option<u64>,
    pub os_build: Option<SafeVersion>,
    /// Each element's `code`; `file` and `line` are not read.
    pub flags: Vec<SafeKey>,
}

/// `vendor_id` is written as `"0x%04x"`; anything else is rejected.
fn vendor_id<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let s = String::deserialize(d)?;
    let b = s.as_bytes();
    if b.len() == 6 && b.starts_with(b"0x") && b[2..].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)) {
        u16::from_str_radix(&s[2..], 16).map_err(|_| D::Error::custom("vendor_id"))
    } else {
        Err(D::Error::custom("vendor_id must match ^0x[0-9a-f]{4}$"))
    }
}

// ---- raw mirror of the detect JSON (unknown fields ignored) ----

#[derive(Deserialize)]
struct RawDoc {
    schema: SafeSchema,
    shareable: RawShare,
}

#[derive(Deserialize)]
struct RawShare {
    package: PackageIn,
    game: GameIn,
    optiscaler: OptiIn,
    options: Option<RawOptions>,
    log: RawLog,
    hardware: RawHardware,
    flags: Vec<RawFlag>,
}

#[derive(Deserialize)]
struct RawOptions {
    frame_rate: Option<SafeToken>,
}

#[derive(Deserialize)]
struct RawLog {
    frame_rate: Option<u32>,
}

#[derive(Deserialize)]
struct RawHardware {
    gpu: Option<GpuIn>,
    cpu: Option<SafeModel>,
    ram_mb: Option<u64>,
    os_build: Option<SafeVersion>,
}

#[derive(Deserialize)]
struct RawFlag {
    code: SafeKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupErr {
    /// A `private` key somewhere (output of `--include-private`).
    HasPrivate,
    /// Not JSON, or a read field failed its validator / type.
    Invalid,
    /// `schema` is not `mbench-detect/1`.
    Schema,
    /// More than MAX_INI ini entries or MAX_FLAGS flags.
    TooMany,
}

impl SetupErr {
    pub fn code(&self) -> &'static str {
        match self {
            SetupErr::HasPrivate => "SETUP_HAS_PRIVATE",
            SetupErr::Invalid => "SETUP_INVALID",
            SetupErr::Schema => "SETUP_SCHEMA",
            SetupErr::TooMany => "SETUP_TOO_MANY",
        }
    }
}

fn has_private(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(o) => o.iter().any(|(k, x)| k == "private" || has_private(x)),
        serde_json::Value::Array(a) => a.iter().any(has_private),
        _ => false,
    }
}

impl SetupIn {
    /// Parse and validate detect output bytes.
    pub fn parse(bytes: &[u8]) -> Result<SetupIn, SetupErr> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| SetupErr::Invalid)?;
        if has_private(&v) {
            return Err(SetupErr::HasPrivate);
        }
        let raw: RawDoc = serde_json::from_value(v).map_err(|_| SetupErr::Invalid)?;
        if !mbench_core::schema::is(raw.schema.as_str(), DETECT_SCHEMA) {
            return Err(SetupErr::Schema);
        }
        let s = raw.shareable;
        if s.optiscaler.ini.len() > MAX_INI || s.flags.len() > MAX_FLAGS {
            return Err(SetupErr::TooMany);
        }
        Ok(SetupIn {
            schema: raw.schema,
            package: s.package,
            game: s.game,
            optiscaler: s.optiscaler,
            options_frame_rate: s.options.and_then(|o| o.frame_rate),
            log_frame_rate: s.log.frame_rate,
            gpu: s.hardware.gpu,
            cpu: s.hardware.cpu,
            ram_mb: s.hardware.ram_mb,
            os_build: s.hardware.os_build,
            flags: s.flags.into_iter().map(|f| f.code).collect(),
        })
    }

    pub fn has_flag(&self, code: &str) -> bool {
        self.flags.iter().any(|f| f.as_str() == code)
    }
}
