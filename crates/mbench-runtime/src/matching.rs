// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime identity rule (PLAN-V1 V1-0 scope 2, C1 #6): a runtime is matched
//! by lineage feature probes (exe name and the meter layout seen in a log).
//! The exe sha256 is an identity **label**: an unknown hash whose probes pass
//! keeps its match with `RUNTIME_UNPINNED`.
//!
//! SECV1-0-11 (a): this is a pure function over facts. It is not wired into
//! any verb in V1-0, and a [`Match`] never becomes a launch-trust, verdict or
//! arm value (there is no conversion to any other type).

use crate::RuntimeProfile;

/// Matched by probes, but the exe hash is not a known one.
pub const RUNTIME_UNPINNED: &str = "RUNTIME_UNPINNED";
/// The meter layout is not one any profile knows.
pub const PARSE_UNKNOWN: &str = "PARSE_UNKNOWN";
/// The layout is known but no profile has this exe name with it.
pub const RUNTIME_UNKNOWN: &str = "RUNTIME_UNKNOWN";

/// What was observed about one runtime.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeFacts<'a> {
    pub exe_name: &'a str,
    pub exe_sha256: Option<&'a str>,
    /// The meter grammar id seen in a log, if any.
    pub meter_grammar: Option<&'a str>,
}

/// The result of [`match_runtime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    Runtime { profile_id: &'static str, pinned: bool },
    NoMatch { code: &'static str },
}

impl Match {
    /// The label this match carries, if any.
    pub fn label(&self) -> Option<&'static str> {
        match self {
            Match::Runtime { pinned: true, .. } => None,
            Match::Runtime { pinned: false, .. } => Some(RUNTIME_UNPINNED),
            Match::NoMatch { code } => Some(code),
        }
    }
}

/// Match `facts` against `profiles` (first match in order wins).
pub fn match_runtime(profiles: &[&'static RuntimeProfile], facts: &RuntimeFacts<'_>) -> Match {
    let Some(layout) = facts.meter_grammar else { return Match::NoMatch { code: PARSE_UNKNOWN } };
    if !profiles.iter().any(|p| p.meter.iter().any(|g| g.as_str() == layout)) {
        return Match::NoMatch { code: PARSE_UNKNOWN };
    }
    let exe = facts.exe_name.to_ascii_lowercase();
    for p in profiles {
        if p.exe_names.has(&exe) && p.meter.iter().any(|g| g.as_str() == layout) {
            let pinned = facts.exe_sha256.is_some_and(|h| p.exe_sha256_known.iter().any(|k| k.as_str() == h.to_ascii_lowercase()));
            return Match::Runtime { profile_id: p.id.as_str(), pinned };
        }
    }
    Match::NoMatch { code: RUNTIME_UNKNOWN }
}
