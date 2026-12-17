// SPDX-License-Identifier: GPL-3.0-or-later
//! Config-baseline pins (SECV11-3, PV11-3): per allowlisted file index, the
//! sha256 of the masked file (`ini::masked_sha256`). The production pins are
//! reached only through `include_str!` of `pins/config-baseline.json`; no
//! flag, env or file overrides them and no code path writes that file
//! (gate). Zero entries is the "unpinned" state: `run`/`resume` refuse
//! `CONFIG_BASELINE_UNPINNED` for every allowlisted index without an entry.

use crate::{codes, refuse, Res};
use serde::Deserialize;
use std::sync::LazyLock;

pub const SCHEMA: &str = "lbench-sweep-pins/1";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinEntry {
    pub idx: usize,
    pub masked_sha256: String,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pins {
    pub schema: String,
    pub source: String,
    pub entries: Vec<PinEntry>,
}

impl Pins {
    /// Parse and validate: schema, a non-empty `source` per entry, a known
    /// index, 64 lower-case hex digits, no duplicate index.
    pub fn parse(text: &str) -> Res<Pins> {
        let p: Pins = serde_json::from_str(text).map_err(|_| crate::Refusal::new(codes::CONFIG_BASELINE_UNPINNED, "the pins file does not parse"))?;
        if p.schema != SCHEMA || p.source.trim().is_empty() {
            return refuse(codes::CONFIG_BASELINE_UNPINNED, "the pins file has a wrong schema or no source");
        }
        for (i, e) in p.entries.iter().enumerate() {
            let hex_ok = e.masked_sha256.len() == 64 && e.masked_sha256.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
            if e.source.trim().is_empty() || e.idx >= crate::paths::ALLOWLIST.len() || !hex_ok || p.entries[..i].iter().any(|x| x.idx == e.idx) {
                return refuse(codes::CONFIG_BASELINE_UNPINNED, "a pin entry is invalid");
            }
        }
        Ok(p)
    }

    /// The pinned masked hash of index `idx`, or `CONFIG_BASELINE_UNPINNED`.
    pub fn get(&self, idx: usize) -> Res<&str> {
        match self.entries.iter().find(|e| e.idx == idx) {
            Some(e) => Ok(e.masked_sha256.as_str()),
            None => refuse(codes::CONFIG_BASELINE_UNPINNED, format!("no config-baseline pin for allowlist index {idx}")),
        }
    }
}

/// The shipped pins text.
pub const PRODUCTION_TEXT: &str = include_str!("../pins/config-baseline.json");

static PRODUCTION: LazyLock<Pins> = LazyLock::new(|| Pins::parse(PRODUCTION_TEXT).expect("the shipped config-baseline pins parse"));

/// The production pins.
pub fn production() -> &'static Pins {
    &PRODUCTION
}
