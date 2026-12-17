// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-7 (`mbench-run/2`, V1-7a part): the new wire blocks of the v2 run
//! document and the `mbench-evidence/1` file.
//!
//! Rules (SECV17-5, -6, -11, -13):
//! - every struct is `deny_unknown_fields`; there is no `flatten` and no
//!   `untagged`, and no `serde(default)` on any field here;
//! - an optional field is the explicit enum [`Opt`] (`"absent"` or
//!   `{"present": …}`); a field whose present form is not built yet (V1-7b:
//!   hook versions, pack, FG, overhead, nonce chain, Director counts, env
//!   variant hash) is [`AbsentOnly`], whose only wire value is `"absent"`;
//! - every string is a closed enum or a validated newtype; every hash is a
//!   full [`Sha256Hex`];
//! - [`Attestation`] has one variant, so a document can never claim more;
//! - no type here has a position, coordinate or rotation field (gate
//!   `v1_7_no_position_fields_in_outputs`).
//!
//! Evidence threat model (SECV17-4): see [`THREAT_MODEL_TEXT`].

use crate::safe::{SafeDriver, SafeProfileId, SafeSchema, SafeToken, SafeVersion, Sha256Hex};
use serde::{Deserialize, Serialize};

/// An explicit optional value: `"absent"` or `{"present": value}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Opt<T> {
    Absent,
    Present(T),
}

impl<T> Opt<T> {
    pub fn from_option(o: Option<T>) -> Opt<T> {
        match o {
            Some(v) => Opt::Present(v),
            None => Opt::Absent,
        }
    }
    pub fn as_option(&self) -> Option<&T> {
        match self {
            Opt::Present(v) => Some(v),
            Opt::Absent => None,
        }
    }
    pub fn is_present(&self) -> bool {
        matches!(self, Opt::Present(_))
    }
}

/// A field that is always absent in V1-7a; V1-7b adds its present variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AbsentOnly {
    #[serde(rename = "absent")]
    Absent,
}

/// Where a run document came from (SECV17-1). Part of the comparability key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Origin {
    /// Written by this tool's `report` verb on this PC.
    #[serde(rename = "local")]
    Local,
    /// A `mbench-run/1` document read through the v1 reader.
    #[serde(rename = "legacy-v1")]
    LegacyV1,
}

/// SECV17-13 (R1 SECV1-11): the only attestation a document can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Attestation {
    #[serde(rename = "self-reported-unverified")]
    SelfReportedUnverified,
}

/// The fixed text every renderer prints for [`Attestation`] (never the input).
pub const ATTESTATION_TEXT: &str = "self-reported, unverified";

/// SECV17-4: what the evidence link proves, stated in the evidence file itself
/// and on every card that shows evidence.
pub const THREAT_MODEL_TEXT: &str =
    "self-reported, unverified: detects a mismatch or partial edit between run.json and evidence.json; does not detect a submitter who forges both files";

/// [`THREAT_MODEL_TEXT`] as a single-variant wire enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreatModel {
    #[serde(
        rename = "self-reported, unverified: detects a mismatch or partial edit between run.json and evidence.json; does not detect a submitter who forges both files"
    )]
    PartialEditOnly,
}

/// Runtime lineage (closed; R14 2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Lineage {
    #[serde(rename = "larp")]
    Larp,
}

impl Lineage {
    /// The lineage named by a profile label, if it is a known one.
    pub fn from_label(s: &str) -> Option<Lineage> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).ok()
    }
}

/// How the runtime's identity was established for this document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileState {
    /// The exe hash is on the profile's compiled-in known list.
    KnownHash,
    /// The exe hash is not on the profile's known list (self-built or new).
    UnknownHash,
    /// No exe hash was recorded (no detect output given).
    NoExeHash,
    /// A `mbench-run/1` document: nothing was checked (SECV17-1).
    LegacyUnverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub id: SafeProfileId,
    pub lineage: Opt<Lineage>,
    pub version: Opt<SafeVersion>,
    pub exe_sha256: Opt<Sha256Hex>,
    pub profile_id: Opt<SafeProfileId>,
    pub profile_version: Opt<u32>,
    pub profile_state: ProfileState,
}

/// Launch mode; v1 has only `lab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LaunchMode {
    #[serde(rename = "lab")]
    Lab,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    pub mode: LaunchMode,
    pub env_variant_hash: AbsentOnly,
}

/// Hook backend; V1-7a has only "no hook" (the `vicehook` variant is V1-7b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HookBackendV2 {
    #[serde(rename = "none")]
    NoHook,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub backend: HookBackendV2,
}

/// GPU vendor label from a PCI vendor id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Other,
}

impl Vendor {
    pub fn from_pci(id: u16) -> Vendor {
        match id {
            0x1002 => Vendor::Amd,
            0x10de => Vendor::Nvidia,
            0x8086 => Vendor::Intel,
            _ => Vendor::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gpu {
    /// The adapter's vendor as mbench detect read it (DXGI), when recorded.
    pub real_vendor: Opt<Vendor>,
    /// The vendor the runtime saw; not recorded by any V1-7a source.
    pub seen_vendor: Opt<Vendor>,
    /// Detect's `SPOOFED_VENDOR` flag, when a detect output was given.
    pub spoofed: Opt<bool>,
    pub driver: Opt<SafeDriver>,
    pub fg: AbsentOnly,
    pub latency_path: AbsentOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRef {
    /// SHA-256 of the exact bytes of the evidence.json written with the run.
    pub file_sha256: Sha256Hex,
    pub nonce_chain_digest: AbsentOnly,
}

/// How RAM and VRAM sizes in a document are rounded (SECV17-10, R13 §3.1-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HwDetail {
    /// Exact MB as detect read them (local run.json only; never shared).
    Exact,
    /// The coarse GB buckets (the default for anything shared).
    CoarseGb,
    /// Whole GB, by the explicit finer-hardware opt-in.
    FineGb,
}

/// One meter window of the evidence series: parsed numbers only, log-relative
/// time, no hardware field (SECV17-4 coarsening decision, R1 SECV1-11).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceWindow {
    /// End of the window, ms since the log's first timestamp.
    pub t_end_ms: i64,
    pub n_frames: Opt<u32>,
    pub fps: f64,
    pub ms_per_frame: f64,
    pub in_world: bool,
    pub in_break: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceLaunch {
    pub launch: SafeToken,
    pub windows: Vec<EvidenceWindow>,
}

/// `evidence.json` (`mbench-evidence/1`): the per-window meter series of
/// every measured launch. Written once in its final form; the submission
/// bundle copies it byte for byte.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceDoc {
    pub schema: SafeSchema,
    pub attestation: Attestation,
    pub threat_model: ThreatModel,
    pub launches: Vec<EvidenceLaunch>,
    /// V1-7b (V1-4): per-launch Director counts.
    pub director_counts: AbsentOnly,
    /// V1-7b (V1-3/V1-4): the nonce chain digest.
    pub nonce_chain_digest: AbsentOnly,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_forms() {
        assert_eq!(serde_json::to_value(Opt::<u32>::Absent).unwrap(), "absent");
        assert_eq!(serde_json::to_value(Opt::Present(3u32)).unwrap(), serde_json::json!({"present": 3}));
        assert!(serde_json::from_value::<Opt<u32>>(serde_json::json!(null)).is_err());
        assert!(serde_json::from_value::<Opt<u32>>(serde_json::json!({"present": 1, "x": 2})).is_err());
        assert_eq!(serde_json::to_value(AbsentOnly::Absent).unwrap(), "absent");
        assert!(serde_json::from_value::<AbsentOnly>(serde_json::json!({"present": 1})).is_err());
        assert_eq!(serde_json::to_value(ThreatModel::PartialEditOnly).unwrap(), THREAT_MODEL_TEXT);
        assert_eq!(serde_json::to_value(Attestation::SelfReportedUnverified).unwrap(), "self-reported-unverified");
        assert!(serde_json::from_value::<Attestation>(serde_json::json!("verified")).is_err());
        assert_eq!(serde_json::to_value(Origin::LegacyV1).unwrap(), "legacy-v1");
        assert_eq!(Lineage::from_label("larp"), Some(Lineage::Larp));
        assert_eq!(Lineage::from_label("other"), None);
        assert_eq!(Vendor::from_pci(0x1002), Vendor::Amd);
    }
}
