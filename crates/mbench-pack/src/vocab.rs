// SPDX-License-Identifier: GPL-3.0-or-later
//! Controlled vocabularies (R12 §7.4): tags, backend caps with their status
//! for the pinned backend, and the spoiler-lint denylist. They are fixed repo
//! files embedded at build time, never pack input (SECV13-9).

use crate::error::{err, Code, PackErr};
use serde::Deserialize;
use std::sync::LazyLock;

pub const TAGS_TOML: &str = include_str!("../../../packs/vocab/tags.toml");
pub const CAPS_TOML: &str = include_str!("../../../packs/vocab/caps.toml");
pub const DENYLIST_TXT: &str = include_str!("../../../packs/vocab/denylist.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapStatus {
    InGame,
    Static,
    Unproven,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vocab {
    pub tags: Vec<String>,
    pub backend: String,
    pub caps: Vec<(String, CapStatus)>,
    pub denylist: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTags {
    schema: String,
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCaps {
    schema: String,
    backend: String,
    cap: Vec<RawCap>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCap {
    name: String,
    status: CapStatus,
}

fn word(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '.')
}

impl Vocab {
    pub fn parse(tags: &str, caps: &str, denylist: &str) -> Result<Vocab, PackErr> {
        let t: RawTags = toml::from_str(tags).map_err(|e| PackErr::new(Code::Vocab, e.message().to_string()))?;
        let c: RawCaps = toml::from_str(caps).map_err(|e| PackErr::new(Code::Vocab, e.message().to_string()))?;
        if t.schema != "lbench-vocab-tags/1" || c.schema != "lbench-vocab-caps/1" || !word(&c.backend) {
            return err(Code::Vocab, "schema");
        }
        if t.tags.iter().any(|x| !word(x)) || c.cap.iter().any(|x| !word(&x.name)) {
            return err(Code::Vocab, "name");
        }
        let denylist: Vec<String> = denylist.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_lowercase).collect();
        Ok(Vocab { tags: t.tags, backend: c.backend, caps: c.cap.into_iter().map(|x| (x.name, x.status)).collect(), denylist })
    }

    pub fn cap(&self, name: &str) -> Option<CapStatus> {
        self.caps.iter().find(|(n, _)| n == name).map(|(_, s)| *s)
    }

    /// The first denylist term found in `text` (case-insensitive substring).
    pub fn spoiler_hit(&self, text: &str) -> Option<&str> {
        let t = text.to_lowercase();
        self.denylist.iter().find(|d| t.contains(d.as_str())).map(String::as_str)
    }
}

static BUILTIN: LazyLock<Vocab> = LazyLock::new(|| Vocab::parse(TAGS_TOML, CAPS_TOML, DENYLIST_TXT).expect("the embedded vocabularies must parse"));

pub fn builtin() -> &'static Vocab {
    &BUILTIN
}
