// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime profiles (PLAN-V1 V1-0): every larp-specific name the host code
//! uses comes from a compiled-in profile. Profiles are embedded with
//! `include_str!` and never loaded from a file at run time (E3-8).
//!
//! The embedded profile is reached through exactly one `LazyLock`
//! ([`larp`]) that parses **and** validates it and `expect`s success: there
//! is no default, no fallback and no empty list (SECV1-8, SECV1-0-7/-8).
//!
//! Security-relevant fields are typed by role (R2.2): each is a
//! [`NonEmpty`] list of a validated newtype, with a required `source`.

pub mod compat;
pub mod exe_pins;
pub mod ini;
mod matching;
pub mod pins;
mod types;

pub use matching::{match_runtime, Match, RuntimeFacts, PARSE_UNKNOWN, RUNTIME_UNKNOWN, RUNTIME_UNPINNED};
pub use pins::{larp_testcopy_pins, TestCopyPins};
pub use types::*;

use std::sync::LazyLock;

/// The `larp` profile as embedded in the binary.
pub const LARP_PROFILE_JSON: &str = include_str!("../profiles/larp.json");

/// Fork runtime profiles (P1-P3), embedded and validated with the larp profile.
/// Forks whose runtime exe names, mods/mfg paths, env prefix or meter differ from
/// larp.json get their own file; forks sharing larp.json stay on `"larp"` in
/// `launch_block.runtime_profile` (larpcity, larp-amd, vodka, cnf, delusion).
const FORK_PROFILE_JSON: [(&str, &str); 12] = [
    ("larp_neo", include_str!("../profiles/larp_neo.json")),
    ("larpslop", include_str!("../profiles/larpslop.json")),
    ("vespera", include_str!("../profiles/vespera.json")),
    ("kestrel", include_str!("../profiles/kestrel.json")),
    ("kestrel_next", include_str!("../profiles/kestrel_next.json")),
    ("thanos", include_str!("../profiles/thanos.json")),
    ("clancy", include_str!("../profiles/clancy.json")),
    ("darner", include_str!("../profiles/darner.json")),
    ("jaxe", include_str!("../profiles/jaxe.json")),
    ("victory", include_str!("../profiles/victory.json")),
    ("bogdy", include_str!("../profiles/bogdy.json")),
    ("minixs", include_str!("../profiles/minixs.json")),
];

struct RuntimeProfiles {
    larp: RuntimeProfile,
    forks: Vec<RuntimeProfile>,
}

impl RuntimeProfiles {
    fn load() -> Result<RuntimeProfiles, String> {
        let larp = RuntimeProfile::parse(LARP_PROFILE_JSON).map_err(|e| format!("larp: {e}"))?;
        let mut forks = Vec::new();
        for (name, json) in FORK_PROFILE_JSON {
            let p = RuntimeProfile::parse(json).map_err(|e| format!("{name}: {e}"))?;
            forks.push(p);
        }
        Ok(RuntimeProfiles { larp, forks })
    }
}

static PROFILES: LazyLock<RuntimeProfiles> = LazyLock::new(|| RuntimeProfiles::load().expect("LARP_PROFILE_JSON and fork runtime profiles must parse and validate"));

/// The runtime exe of a test copy using an explicit runtime profile's first
/// `exe_names` entry (`<root>\bin\larp.exe` for the larp profile).
pub fn test_copy_exe_with(root: &std::path::Path, profile: &RuntimeProfile) -> std::path::PathBuf {
    root.join("bin").join(profile.exe_names[0].as_str())
}

/// The runtime exe of a test copy (`<root>\bin\larp.exe`): the default runtime of a run.
pub fn test_copy_exe(root: &std::path::Path) -> std::path::PathBuf {
    test_copy_exe_with(root, larp())
}

/// The one accessor of the embedded `larp` profile.
pub fn larp() -> &'static RuntimeProfile {
    &PROFILES.larp
}

/// Every embedded runtime profile (larp first, then the P1-P3 fork profiles).
pub fn runtime_profiles() -> impl Iterator<Item = &'static RuntimeProfile> {
    std::iter::once(larp()).chain(PROFILES.forks.iter())
}

/// Runtime profile selection for a launcher profile id (P0-P3). The larp lineage
/// (larp, larpcity, larp-amd, VODKA, cnf, delusion) maps to the embedded larp
/// runtime profile; forks map through `launch_block.runtime_profile` to their
/// embedded fork profile; unknown ids and detect-only rows without a block have
/// none (fail closed). The one static above stays the only profile cache
/// (`v1_0_a4_runtime_has_no_fallback`).
pub fn runtime_profile_for(launcher_id: &str) -> Option<&'static RuntimeProfile> {
    // S-GENERIC (G3): `generic-larp` resolves to the larp runtime profile
    // itself. The runtime profile id type forbids '-', so no profile carries
    // that id; the generic label lives in the record and the gate output.
    if launcher_id == "larp" || launcher_id == compat::GENERIC_PROFILE_ID {
        return Some(larp());
    }
    let profiles = compat::launcher_profiles();
    let p = profiles.iter().find(|p| p.id == launcher_id)?;
    let block = compat::effective_launch_block(p)?;
    if block.runtime_profile == "larp" {
        return Some(larp());
    }
    runtime_profiles().find(|rp| rp.id.as_str() == block.runtime_profile.as_str())
}

/// Internal runtime identity (V1-0 scope 5). The wire formats keep the JSON
/// key `larp_exe_sha256` until V1-7.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeIdentity {
    pub profile_id: &'static str,
    pub exe_sha256: Option<String>,
}

impl RuntimeIdentity {
    pub fn new(profile: &'static RuntimeProfile, exe_sha256: Option<String>) -> RuntimeIdentity {
        RuntimeIdentity { profile_id: profile.id.as_str(), exe_sha256 }
    }
}
