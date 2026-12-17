// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-7 comparability key (scope 3; SECV17-1, -3, -12): two results are
//! merged into one score only when their keys are equal.
//!
//! The key holds the internal [`Tier`] (so T0, T1 and T1-partial are kept
//! apart even though the V1-7a wire tier is T0 only), the origin
//! (`local` / `legacy-v1`), the attestation, the runtime profile id and
//! version, the launch mode, the hook backend and version, the pack sha256,
//! the GPU vendor and FG labels, the env variant hash and whether evidence
//! exists. `absent` is its own value of every field, so an absent field never
//! matches a present one.

use crate::run::{RunDoc2, Tier};
use crate::share::{EvidencePresence, ShareKey};
use mbench_core::run2::{AbsentOnly, Attestation, HookBackendV2, LaunchMode, Opt, Origin, Vendor};
use mbench_core::SafeProfileId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompKey {
    pub tier: Tier,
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

/// The key of a share key with the given internal tier (the key function;
/// tests use it to keep T0 and T1 apart before T1 has a wire form).
pub fn key_with_tier(k: &ShareKey, tier: Tier) -> CompKey {
    CompKey {
        tier,
        origin: k.origin,
        attestation: k.attestation,
        runtime_profile_id: k.runtime_profile_id.clone(),
        runtime_profile_version: k.runtime_profile_version,
        launch_mode: k.launch_mode,
        hook_backend: k.hook_backend,
        hook_version: k.hook_version,
        pack_sha256: k.pack_sha256,
        real_vendor: k.real_vendor,
        seen_vendor: k.seen_vendor,
        spoofed: k.spoofed,
        fg: k.fg,
        env_variant_hash: k.env_variant_hash,
        evidence: k.evidence,
    }
}

/// The key of a decoded LB2 code.
pub fn key_of_share(k: &ShareKey) -> CompKey {
    key_with_tier(k, Tier::from(k.tier))
}

/// The key of a v2 run document (local or read through the v1 reader).
pub fn key_of_run(d: &RunDoc2) -> CompKey {
    key_with_tier(&ShareKey::of(d), d.internal_tier())
}

/// Whether two results may be merged into one score.
pub fn mergeable(a: &CompKey, b: &CompKey) -> bool {
    a == b
}

/// Group items by key: each group is one score; different keys never merge.
pub fn group<T>(items: impl IntoIterator<Item = (CompKey, T)>) -> BTreeMap<CompKey, Vec<T>> {
    let mut m: BTreeMap<CompKey, Vec<T>> = BTreeMap::new();
    for (k, v) in items {
        m.entry(k).or_default().push(v);
    }
    m
}
