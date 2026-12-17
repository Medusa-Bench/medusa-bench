// SPDX-License-Identifier: GPL-3.0-or-later
//! The sweep's INI API (SECV11-11), as thin delegates to the one parser and
//! masker in `mbench_runtime::ini` (PLAN-V1 V1-1G, G-A5: no second masker).
//! Every edit is keyed by (section, key), compared ASCII case-insensitively.
//! A duplicate section header or a duplicate (section, key) anywhere in the
//! file is `INI_AMBIGUOUS`. An edit replaces only the value bytes of the one
//! matched line; every other byte (line endings, BOM, comments, whitespace)
//! is kept.

use crate::codes;
use crate::table::Table;
use crate::{refuse, Res};
use mbench_runtime::ini as rt;

/// The fixed placeholder of the config-baseline mask (SECV11-3); the
/// runtime's one constant.
pub use mbench_runtime::ini::MASK;

/// A parsed view of one file's bytes.
#[derive(Debug)]
pub struct Ini<'a> {
    inner: rt::Ini<'a>,
    bytes: &'a [u8],
}

/// Parse; refuses `INI_AMBIGUOUS` on any duplicate section or key.
pub fn parse(bytes: &[u8]) -> Res<Ini<'_>> {
    match rt::parse(bytes) {
        Ok(inner) => Ok(Ini { inner, bytes }),
        Err(e) => refuse(codes::INI_AMBIGUOUS, e.detail()),
    }
}

/// The (section, key) list of `table`'s entries for allowlist file `file`.
pub fn table_keys(table: &Table, file: usize) -> Vec<(&'static str, &'static str)> {
    table.ini.iter().filter(|e| e.file == file).map(|e| (e.section, e.key)).collect()
}

impl<'a> Ini<'a> {
    /// The value bytes of (section, key).
    pub fn get(&self, section: &str, key: &str) -> Option<&'a [u8]> {
        self.inner.get(section, key)
    }

    /// The file with the value bytes of (section, key) replaced by `value`.
    /// Never adds a line, section or key (`INI_KEY_MISSING`).
    pub fn replaced(&self, section: &str, key: &str, value: &str) -> Res<Vec<u8>> {
        let Some(r) = self.inner.value_range(section, key) else {
            return refuse(codes::INI_KEY_MISSING, format!("[{section}] {key} is not in the file; a key is never added"));
        };
        let mut out = Vec::with_capacity(self.bytes.len() + value.len());
        out.extend_from_slice(&self.bytes[..r.start]);
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(&self.bytes[r.end..]);
        Ok(out)
    }

    /// The masked form: the value bytes of every allowlisted (section, key)
    /// line of `file` replaced by [`MASK`]; every other byte as is.
    pub fn masked(&self, table: &Table, file: usize) -> Vec<u8> {
        self.inner.masked(&table_keys(table, file))
    }
}

/// Apply `edits` ((section, key, value)) to `bytes` one by one.
pub fn apply_edits(bytes: &[u8], edits: &[(&str, &str, &str)]) -> Res<Vec<u8>> {
    let mut cur = bytes.to_vec();
    for (s, k, v) in edits {
        let next = parse(&cur)?.replaced(s, k, v)?;
        cur = next;
    }
    Ok(cur)
}

/// SHA-256 of the masked form (the config-baseline value).
pub fn masked_sha256(bytes: &[u8], table: &Table, file: usize) -> Res<[u8; 32]> {
    Ok(crate::sha256(&parse(bytes)?.masked(table, file)))
}
