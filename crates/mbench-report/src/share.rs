// SPDX-License-Identifier: GPL-3.0-or-later
//! Share codes over a reduced, summary-only document.
//!
//! - `LB1.<base64url-nopad(raw-deflate(json))>` over `mbench-share/1`: the v0
//!   code. Decoded as **legacy** only (rendered "legacy share code (no tier,
//!   runtime or hook)"); never written by a new run.
//! - `LB2.…` over `mbench-share/2` (V1-7a, SECV17-3): the code every new run
//!   writes. It adds the compact comparability key ([`ShareKey`]) and carries
//!   RAM/VRAM only as GB buckets (SECV17-10; no `_mb` field).
//!
//! No code path re-encodes an LB1 document as LB2 or the reverse: an LB1
//! document is only re-encoded as LB1 (the decode-side reproducibility check).
//!
//! Encode: compact JSON, raw deflate (level 9), base64url; ≤ 4096 chars or
//! `SHARE_TOO_LARGE` (no code).
//!
//! Decode (untrusted, data only): ≤ 4096 chars, prefix exactly `LB1.` or
//! `LB2.`, alphabet `[A-Za-z0-9_-]`, canonical base64url tail, inflate capped
//! at 64 KiB that must consume the whole input, JSON depth ≤ 8, the inner
//! `schema` must be the prefix's (`SHARE_VERSION_MISMATCH`),
//! `deny_unknown_fields`, typed re-validation, and decode → encode must give
//! the same code byte-for-byte (SEC-F7).

use crate::b64;
use crate::run::{coarse_gb, fine_gb, Arm, RunDoc, RunDoc2, RunTier, SceneId, GB_BUCKETS, MAX_SCENES};
use crate::setup_in::GameExe;
use mbench_core::run2::{AbsentOnly, Attestation, HookBackendV2, HwDetail, LaunchMode, Opt, Origin, Vendor};
use mbench_core::{SafeProfileId, SafeSchema, Sha256Hex};
use mbench_stats::{Claim, Finite, Reason, Verdict};
use miniz_oxide::inflate::core::{decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;
use serde::{Deserialize, Serialize};

pub const SHARE_SCHEMA: &str = "mbench-share/1";
pub const PREFIX: &str = "LB1.";
pub const SHARE_SCHEMA_V2: &str = "mbench-share/2";
pub const PREFIX_V2: &str = "LB2.";
pub const MAX_CODE: usize = 4096;
pub const MAX_INFLATE: usize = 64 * 1024;
pub const MAX_DEPTH: usize = 8;
const LEVEL: u8 = 9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareArm {
    pub arm: Arm,
    pub gm: Finite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci95: Option<[Finite; 2]>,
    pub n: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareScene {
    pub sid: SceneId,
    pub rfps: Vec<ShareArm>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareCmp {
    pub scene: SceneId,
    pub n: u32,
    pub blocks: u32,
    pub df: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_pct: Option<Finite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci95_pct: Option<[Finite; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mde_pct: Option<Finite>,
    pub claim: Claim,
}

/// The setup's enum and number fields only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ShareSetup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_vendor_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_exe: Option<GameExe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optiscaler: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareDoc {
    pub schema: SafeSchema,
    pub verdict: Verdict,
    pub reasons: Vec<Reason>,
    pub scenes: Vec<ShareScene>,
    pub comparisons: Vec<ShareCmp>,
    pub setup: ShareSetup,
}

/// A share code that was produced by an encoder or passed every [`decode`]
/// check: `LB1.` or `LB2.` plus `[A-Za-z0-9_-]` only. The only data allowed
/// in an `href`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareCode(String);

impl ShareCode {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareErr {
    TooLong,
    BadPrefix,
    BadAlphabet,
    NonCanonical,
    InflateTooLarge,
    InflateCorrupt,
    TrailingBytes,
    TooDeep,
    Json,
    Invalid,
    NotReproducible,
    TooLarge,
    /// The prefix and the inner `schema` name different versions (SECV17-3).
    VersionMismatch,
}

impl ShareErr {
    pub fn code(self) -> &'static str {
        match self {
            ShareErr::TooLong => "SHARE_TOO_LONG",
            ShareErr::BadPrefix => "SHARE_BAD_PREFIX",
            ShareErr::BadAlphabet => "SHARE_BAD_ALPHABET",
            ShareErr::NonCanonical => "SHARE_NON_CANONICAL",
            ShareErr::InflateTooLarge => "SHARE_INFLATE_TOO_LARGE",
            ShareErr::InflateCorrupt => "SHARE_INFLATE_CORRUPT",
            ShareErr::TrailingBytes => "SHARE_TRAILING_BYTES",
            ShareErr::TooDeep => "SHARE_TOO_DEEP",
            ShareErr::Json => "SHARE_JSON",
            ShareErr::Invalid => "SHARE_INVALID",
            ShareErr::NotReproducible => "SHARE_NOT_REPRODUCIBLE",
            ShareErr::TooLarge => "SHARE_TOO_LARGE",
            ShareErr::VersionMismatch => "SHARE_VERSION_MISMATCH",
        }
    }
}

/// Six significant digits. Keeps the code short and, more importantly, makes
/// the decode-side `re-encode == code` check exact: serde_json's default float
/// parser is only guaranteed to round-trip short decimals (mantissa < 2^53,
/// power of ten <= 22), which every value written here is.
fn sig6(f: Finite) -> Finite {
    format!("{:.5e}", f.get()).parse::<f64>().ok().and_then(Finite::new).filter(|g| g.get() != 0.0 || f.get() == 0.0).unwrap_or(f)
}

fn sig6_pair(p: Option<[Finite; 2]>) -> Option<[Finite; 2]> {
    p.map(|[a, b]| [sig6(a), sig6(b)])
}

/// The reduced `mbench-share/1` document of a v1 run (legacy only: used to
/// check that a committed LB1 code still re-encodes byte for byte).
pub fn from_run_v1(r: &RunDoc) -> ShareDoc {
    let m = r.machine.as_ref();
    let s = r.setup_effective.as_ref();
    ShareDoc {
        schema: SafeSchema::new(SHARE_SCHEMA).expect("schema id"),
        verdict: r.verdict,
        reasons: r.reasons.clone(),
        scenes: share_scenes(r),
        comparisons: share_cmps(r),
        setup: ShareSetup {
            gpu_vendor_id: m.and_then(|m| m.gpu.as_ref()).map(|g| g.vendor_id),
            vram_mb: m.and_then(|m| m.gpu.as_ref()).map(|g| g.dedicated_vram_mb),
            ram_mb: m.and_then(|m| m.ram_mb),
            frame_rate: s.and_then(|s| s.log_frame_rate),
            game_exe: s.and_then(|s| s.game.exe),
            optiscaler: s.map(|s| s.optiscaler.present),
        },
    }
}

fn share_scenes(r: &RunDoc) -> Vec<ShareScene> {
    r.scenes.iter().map(|sc| ShareScene { sid: sc.sid.clone(), rfps: sc.rfps.iter().map(|a| ShareArm { arm: a.arm, gm: sig6(a.gm), ci95: sig6_pair(a.ci95), n: a.n }).collect() }).collect()
}

fn share_cmps(r: &RunDoc) -> Vec<ShareCmp> {
    r.comparisons
        .iter()
        .map(|c| ShareCmp { scene: c.scene.clone(), n: c.n, blocks: c.blocks, df: c.df, effect_pct: c.effect_pct.map(sig6), ci95_pct: sig6_pair(c.ci95_pct), mde_pct: c.mde_pct.map(sig6), claim: c.claim })
        .collect()
}

fn pack(prefix: &str, json: &[u8]) -> Result<ShareCode, ShareErr> {
    let z = miniz_oxide::deflate::compress_to_vec(json, LEVEL);
    let code = format!("{prefix}{}", b64::encode_url(&z));
    if code.len() > MAX_CODE {
        return Err(ShareErr::TooLarge);
    }
    Ok(ShareCode(code))
}

/// Encode an `mbench-share/1` document as `LB1.` (legacy; decode-side
/// reproducibility and the committed-golden regression only).
pub fn encode_v1(d: &ShareDoc) -> Result<ShareCode, ShareErr> {
    pack(PREFIX, &serde_json::to_vec(d).map_err(|_| ShareErr::Invalid)?)
}

// ---------------------------------------------------------------- LB2

/// Whether the run behind a share code had an evidence file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidencePresence {
    Absent,
    Present,
}

/// SECV17-3: the compact comparability key carried by an LB2 code. Every
/// field is a closed enum, a validated newtype or a number; the fields whose
/// present form is V1-7b are `absent`-only here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareKey {
    pub tier: RunTier,
    pub origin: Origin,
    pub attestation: Attestation,
    pub runtime_profile_id: Opt<SafeProfileId>,
    pub runtime_profile_version: Opt<u32>,
    pub launch_mode: Opt<LaunchMode>,
    pub hook_backend: Opt<HookBackendV2>,
    pub hook_version: AbsentOnly,
    pub pack_sha256: AbsentOnly,
    pub real_vendor: Opt<Vendor>,
    pub seen_vendor: Opt<Vendor>,
    pub spoofed: Opt<bool>,
    pub fg: AbsentOnly,
    pub env_variant_hash: AbsentOnly,
    pub evidence: EvidencePresence,
}

impl ShareKey {
    pub fn of(d: &RunDoc2) -> ShareKey {
        ShareKey {
            tier: d.tier,
            origin: d.origin,
            attestation: d.attestation,
            runtime_profile_id: d.runtime.profile_id.clone(),
            runtime_profile_version: d.runtime.profile_version,
            launch_mode: Opt::from_option(d.launcher.as_option().map(|l| l.mode)),
            hook_backend: Opt::from_option(d.hook.as_option().map(|h| h.backend)),
            hook_version: AbsentOnly::Absent,
            pack_sha256: AbsentOnly::Absent,
            real_vendor: d.gpu.real_vendor,
            seen_vendor: d.gpu.seen_vendor,
            spoofed: d.gpu.spoofed,
            fg: AbsentOnly::Absent,
            env_variant_hash: AbsentOnly::Absent,
            evidence: if d.evidence_ref.is_present() { EvidencePresence::Present } else { EvidencePresence::Absent },
        }
    }

    /// The same shape rules as [`RunDoc2::validate`]'s header check.
    fn shape_ok(&self) -> bool {
        match self.origin {
            Origin::LegacyV1 => !self.runtime_profile_id.is_present() && !self.runtime_profile_version.is_present() && !self.launch_mode.is_present() && !self.hook_backend.is_present() && self.evidence == EvidencePresence::Absent,
            Origin::Local => self.runtime_profile_id.is_present() && self.runtime_profile_version.is_present() && self.launch_mode.is_present() && self.hook_backend.is_present(),
        }
    }
}

/// SECV17-10: the setup's enum and number fields, sizes as GB buckets only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareSetup2 {
    pub gpu_vendor_id: Opt<u16>,
    /// `coarse_gb` (default) or `fine_gb` (explicit opt-in); never `exact`.
    pub hardware_detail: HwDetail,
    pub vram_gb: Opt<u32>,
    pub ram_gb: Opt<u32>,
    pub frame_rate: Opt<u32>,
    pub game_exe: Opt<GameExe>,
    pub optiscaler: Opt<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareDoc2 {
    pub schema: SafeSchema,
    pub key: ShareKey,
    /// The run's `evidence_ref.file_sha256` (links the code to one evidence
    /// file only; never to other runs).
    pub evidence_sha256: Opt<Sha256Hex>,
    pub verdict: Verdict,
    pub reasons: Vec<Reason>,
    pub scenes: Vec<ShareScene>,
    pub comparisons: Vec<ShareCmp>,
    pub setup: ShareSetup2,
}

/// The reduced `mbench-share/2` document of a v2 run. Sizes are coarse GB
/// buckets unless `fine_hardware` (the explicit opt-in) is set.
pub fn from_run2(d: &RunDoc2, fine_hardware: bool) -> ShareDoc2 {
    let body = d.body();
    let m = d.machine.as_option();
    let s = d.setup_effective.as_option();
    let gb = |mb: u64| if fine_hardware { fine_gb(mb) } else { coarse_gb(mb) };
    ShareDoc2 {
        schema: SafeSchema::new(SHARE_SCHEMA_V2).expect("schema id"),
        key: ShareKey::of(d),
        evidence_sha256: Opt::from_option(d.evidence_ref.as_option().map(|r| r.file_sha256.clone())),
        verdict: d.verdict,
        reasons: d.reasons.clone(),
        scenes: share_scenes(&body),
        comparisons: share_cmps(&body),
        setup: ShareSetup2 {
            gpu_vendor_id: Opt::from_option(m.and_then(|m| m.gpu.as_ref()).map(|g| g.vendor_id)),
            hardware_detail: if fine_hardware { HwDetail::FineGb } else { HwDetail::CoarseGb },
            vram_gb: Opt::from_option(m.and_then(|m| m.gpu.as_ref()).map(|g| gb(g.dedicated_vram_mb))),
            ram_gb: Opt::from_option(m.and_then(|m| m.ram_mb).map(gb)),
            frame_rate: Opt::from_option(s.and_then(|s| s.log_frame_rate)),
            game_exe: Opt::from_option(s.and_then(|s| s.game.exe)),
            optiscaler: Opt::from_option(s.map(|s| s.optiscaler.present)),
        },
    }
}

/// Encode an `mbench-share/2` document as `LB2.` (every new write).
pub fn encode(d: &ShareDoc2) -> Result<ShareCode, ShareErr> {
    pack(PREFIX_V2, &serde_json::to_vec(d).map_err(|_| ShareErr::Invalid)?)
}

/// Raw inflate with an output cap; the stream must end exactly at the input's end.
pub fn inflate_capped(z: &[u8], cap: usize) -> Result<Vec<u8>, ShareErr> {
    let mut r = Box::<DecompressorOxide>::default();
    let mut out = vec![0u8; cap + 1];
    let (status, consumed, written) = decompress(&mut r, z, &mut out, 0, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
    match status {
        TINFLStatus::Done => {
            if written > cap {
                return Err(ShareErr::InflateTooLarge);
            }
            if consumed != z.len() {
                return Err(ShareErr::TrailingBytes);
            }
            out.truncate(written);
            Ok(out)
        }
        TINFLStatus::HasMoreOutput => Err(ShareErr::InflateTooLarge),
        _ => Err(ShareErr::InflateCorrupt),
    }
}

/// Nesting depth of a JSON text (strings and escapes respected). Counts `[`/`{`.
pub fn json_depth(b: &[u8]) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for &c in b {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'[' | b'{' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

fn fps_ok(v: Finite) -> bool {
    v.get() > 0.0 && v.get() <= crate::run::MAX_RFPS
}

fn pct_ok(v: Finite) -> bool {
    (crate::run::MIN_PCT..=crate::run::MAX_PCT).contains(&v.get())
}

/// The numeric checks shared by both versions (SEC-F7).
fn numbers_ok(scenes: &[ShareScene], comparisons: &[ShareCmp], reasons: &[Reason], verdict: Verdict) -> bool {
    scenes.len() <= MAX_SCENES
        && comparisons.len() <= MAX_SCENES
        && crate::run::check_reasons(reasons, verdict).is_ok()
        && scenes.iter().all(|s| {
            s.rfps.len() <= 2
                && s.rfps.iter().all(|a| {
                    fps_ok(a.gm) && (1..=256).contains(&a.n) && a.ci95.is_none_or(|[lo, hi]| fps_ok(lo) && fps_ok(hi) && lo.get() <= a.gm.get() && a.gm.get() <= hi.get() && a.n >= 2)
                })
        })
        && comparisons.iter().all(|c| {
            (1..=256).contains(&c.n)
                && c.blocks >= 1
                && c.blocks <= c.n
                && c.df == i64::from(c.n) - i64::from(c.blocks) - 1
                && (c.effect_pct.is_none() || c.df >= 0)
                && c.effect_pct.is_none_or(pct_ok)
                && c.mde_pct.is_none_or(|m| pct_ok(m) && m.get() >= 0.0)
                && c.ci95_pct.is_none_or(|[lo, hi]| c.effect_pct.is_some_and(|e| pct_ok(lo) && pct_ok(hi) && lo.get() <= e.get() && e.get() <= hi.get()) && c.df >= 1)
                && (!matches!(c.claim, Claim::BFaster | Claim::BSlower) || (c.ci95_pct.is_some() && c.mde_pct.is_some()))
                && (c.claim == Claim::NotCompared || (c.effect_pct.is_some() && c.ci95_pct.is_some() && c.mde_pct.is_some()))
        })
}

impl ShareDoc {
    /// Typed re-validation: schema, caps, ranges, verdict = ladder(reasons).
    pub fn validate(&self) -> Result<(), ShareErr> {
        if mbench_core::schema::is(self.schema.as_str(), SHARE_SCHEMA) && numbers_ok(&self.scenes, &self.comparisons, &self.reasons, self.verdict) {
            Ok(())
        } else {
            Err(ShareErr::Invalid)
        }
    }
}

impl ShareDoc2 {
    /// SECV17-3: what [`RunDoc2::validate`] checks that a share document can
    /// carry: the numbers, unique scene ids, every comparison naming an
    /// existing scene, the key's legacy/local shape, evidence presence equal
    /// to the evidence hash's, and sizes that are GB buckets (or whole GB with
    /// `fine_gb`).
    pub fn validate(&self) -> Result<(), ShareErr> {
        let mut sids: Vec<&str> = self.scenes.iter().map(|s| s.sid.as_str()).collect();
        sids.sort_unstable();
        let unique = sids.windows(2).all(|p| p[0] != p[1]);
        let cmp_ok = self.comparisons.iter().all(|c| self.scenes.iter().any(|s| s.sid == c.scene));
        let ev_ok = (self.key.evidence == EvidencePresence::Present) == self.evidence_sha256.is_present();
        let sizes = [self.setup.vram_gb, self.setup.ram_gb];
        let hw_ok = match self.setup.hardware_detail {
            HwDetail::Exact => false,
            HwDetail::FineGb => true,
            HwDetail::CoarseGb => sizes.iter().all(|g| g.as_option().is_none_or(|g| GB_BUCKETS.contains(g))),
        };
        if mbench_core::schema::is(self.schema.as_str(), SHARE_SCHEMA_V2) && unique && cmp_ok && ev_ok && hw_ok && self.key.shape_ok() && numbers_ok(&self.scenes, &self.comparisons, &self.reasons, self.verdict) {
            Ok(())
        } else {
            Err(ShareErr::Invalid)
        }
    }
}

/// A decoded share code of either version.
#[derive(Debug, Clone, PartialEq)]
pub enum Decoded {
    /// An `LB1.` code: legacy, rendered with the legacy label.
    Legacy(ShareDoc, ShareCode),
    V2(ShareDoc2, ShareCode),
}

#[derive(Deserialize)]
struct SchemaProbe {
    schema: String,
}

/// The checks before the typed parse: length, prefix, alphabet, canonical
/// base64url, capped inflate, depth, and the inner schema against the prefix.
fn open(code: &str) -> Result<(bool, Vec<u8>), ShareErr> {
    if code.len() > MAX_CODE {
        return Err(ShareErr::TooLong);
    }
    let (v2, body) = match (code.strip_prefix(PREFIX), code.strip_prefix(PREFIX_V2)) {
        (Some(b), _) => (false, b),
        (_, Some(b)) => (true, b),
        _ => return Err(ShareErr::BadPrefix),
    };
    if !body.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        return Err(ShareErr::BadAlphabet);
    }
    let z = b64::decode_url_canonical(body).ok_or(ShareErr::NonCanonical)?;
    let json = inflate_capped(&z, MAX_INFLATE)?;
    if json_depth(&json) > MAX_DEPTH {
        return Err(ShareErr::TooDeep);
    }
    let probe: SchemaProbe = serde_json::from_slice(&json).map_err(|_| ShareErr::Json)?;
    if !mbench_core::schema::is(&probe.schema, if v2 { SHARE_SCHEMA_V2 } else { SHARE_SCHEMA }) {
        return Err(ShareErr::VersionMismatch);
    }
    Ok((v2, json))
}

/// Decode an untrusted share code of either version (see the module docs).
pub fn decode(code: &str) -> Result<Decoded, ShareErr> {
    let (v2, json) = open(code)?;
    if v2 {
        let doc: ShareDoc2 = serde_json::from_slice(&json).map_err(|_| ShareErr::Json)?;
        doc.validate()?;
        let again = encode(&doc).map_err(|_| ShareErr::NotReproducible)?;
        if again.0 != code {
            return Err(ShareErr::NotReproducible);
        }
        Ok(Decoded::V2(doc, again))
    } else {
        let doc: ShareDoc = serde_json::from_slice(&json).map_err(|_| ShareErr::Json)?;
        doc.validate()?;
        let again = encode_v1(&doc).map_err(|_| ShareErr::NotReproducible)?;
        if again.0 != code {
            return Err(ShareErr::NotReproducible);
        }
        Ok(Decoded::Legacy(doc, again))
    }
}
