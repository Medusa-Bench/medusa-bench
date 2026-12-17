// SPDX-License-Identifier: GPL-3.0-or-later
//! Named compile / host error codes (V1-3 A2). Plan-format codes are in
//! [`crate::plan::PlanCode`].

use std::fmt;

macro_rules! codes {
    ($($v:ident = $s:literal,)*) => {
        /// A named refusal.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Code { $($v,)* }
        impl Code {
            pub const ALL: &'static [Code] = &[$(Code::$v,)*];
            pub fn as_str(self) -> &'static str {
                match self { $(Code::$v => $s,)* }
            }
        }
    };
}

codes! {
    PackIo = "PACK_IO",
    PackMissing = "PACK_MISSING",
    PackSize = "PACK_SIZE",
    PackPath = "PACK_PATH",
    PackName = "PACK_NAME",
    TomlParse = "TOML_PARSE",
    TomlDepth = "TOML_DEPTH",
    UnknownKey = "UNKNOWN_KEY",
    Schema = "SCHEMA",
    UnknownAction = "UNKNOWN_ACTION",
    ActionUnsupported = "ACTION_UNSUPPORTED",
    RawId = "RAW_ID",
    UnknownClass = "UNKNOWN_CLASS",
    BadId = "BAD_ID",
    PackText = "PACK_TEXT",
    Spoiler = "SPOILER",
    UnknownTag = "UNKNOWN_TAG",
    UnknownCap = "UNKNOWN_CAP",
    CapUnion = "CAP_UNION",
    CapMissing = "CAP_MISSING",
    CameraUnsupported = "CAMERA_UNSUPPORTED",
    PackCoords = "PACK_COORDS",
    AnchorUnknown = "ANCHOR_UNKNOWN",
    AnchorOrder = "ANCHOR_ORDER",
    Order = "ORDER",
    ClassRule = "CLASS_RULE",
    Budget = "BUDGET",
    Timing = "TIMING",
    // V1-8 (SECMO-8/-9/-19): a camera path outside its bounds (key count,
    // spacing, speed, angular rate, yaw step, sampled curve, focus).
    PathBounds = "PATH_BOUNDS",
    ArgDomain = "ARG_DOMAIN",
    UnknownName = "UNKNOWN_NAME",
    ProofTooLow = "PROOF_TOO_LOW",
    ProofDisputed = "PROOF_DISPUTED",
    ProbeNotEnabled = "PROBE_NOT_ENABLED",
    ProbeUnused = "PROBE_UNUSED",
    ProbeStepSet = "PROBE_STEP_SET",
    ProbeStepUnknown = "PROBE_STEP_UNKNOWN",
    SessionChain = "SESSION_CHAIN",
    FxNotEnabled = "FX_NOT_ENABLED",
    FxRule = "FX_RULE",
    SpawnNotEnabled = "SPAWN_NOT_ENABLED",
    SpawnRule = "SPAWN_RULE",
    DriveRule = "DRIVE_RULE",
    PresetUnknown = "PRESET_UNKNOWN",
    GameBuild = "GAME_BUILD",
    PlanTime = "PLAN_TIME",
    PlanCount = "PLAN_COUNT",
    NonceZero = "NONCE_ZERO",
    NonceSource = "NONCE_SOURCE",
    ArmEventExists = "ARM_EVENT_EXISTS",
    ArmEventFailed = "ARM_EVENT_FAILED",
    OfflineConfigRefused = "OFFLINE_CONFIG_REFUSED",
    CorpusDigest = "CORPUS_DIGEST",
    CorpusOut = "CORPUS_OUT",
    Manifest = "MANIFEST",
    Vocab = "VOCAB",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A refusal with a short, printable detail. The detail never carries a
/// coordinate, a nonce or file content; it names a field, a key or a
/// pack-relative file name (already checked against the name regex, or
/// replaced by `?` for unprintable input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackErr {
    pub code: Code,
    pub detail: String,
}

impl PackErr {
    pub fn new(code: Code, detail: impl Into<String>) -> PackErr {
        let d: String = detail.into();
        let detail = d.chars().take(160).map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
        PackErr { code, detail }
    }
}

impl fmt::Display for PackErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            f.write_str(self.code.as_str())
        } else {
            write!(f, "{}: {}", self.code.as_str(), self.detail)
        }
    }
}

pub(crate) fn err<T>(code: Code, detail: impl Into<String>) -> Result<T, PackErr> {
    Err(PackErr::new(code, detail))
}
