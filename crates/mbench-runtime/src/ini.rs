// SPDX-License-Identifier: GPL-3.0-or-later
//! The one byte-preserving INI reader and masker (moved unchanged from
//! `mbench-sweep/src/ini.rs` by PLAN-V1 V1-1G, G-A1/G-A5), and the one R1 §1
//! value rule (SECV1G-1). Pure: no I/O, no hashing.
//!
//! Every (section, key) is compared ASCII case-insensitively. A duplicate
//! section header or a duplicate (section, key) anywhere in the file is
//! refused (`INI_AMBIGUOUS`). Value bytes of a `key = value` line: after `=`
//! and any spaces or tabs, up to the first `;` or `#` (an inline comment) or
//! the line end, without trailing spaces or tabs. Lines end at `\n` only; a
//! trailing `\r` before it is trimmed.
//!
//! The masked form replaces the value bytes of exactly the given (section,
//! key) lines with [`MASK`]; every other byte is kept. The same function
//! serves the sweep config baseline (keyed by the allowlist table) and the
//! V1-P arm `sweep` clause (f) form (keyed by
//! [`crate::pins::OPTISCALER_SWEEP_MASK`]).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// The fixed placeholder that replaces masked value bytes (SECV11-3).
pub const MASK: &[u8] = b"<lbench-masked>";

/// Why a file was refused by the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IniError {
    /// A duplicate section header.
    DuplicateSection,
    /// A duplicate (section, key).
    DuplicateKey,
}

impl IniError {
    /// The refusal code (both are `INI_AMBIGUOUS`).
    pub fn code(&self) -> &'static str {
        "INI_AMBIGUOUS"
    }

    /// A fixed detail (no value from the file).
    pub fn detail(&self) -> &'static str {
        match self {
            IniError::DuplicateSection => "a duplicate section header",
            IniError::DuplicateKey => "a duplicate (section, key)",
        }
    }
}

#[derive(Debug)]
struct KeyLine {
    /// Index into [`Ini::sections`] (each distinct lowercased name stored once,
    /// so a long header is never copied per key line).
    section: usize,
    key: String,
    value: Range<usize>,
}

/// A parsed view of one file's bytes.
#[derive(Debug)]
pub struct Ini<'a> {
    bytes: &'a [u8],
    /// Distinct lowercased section names; index 0 is `""` (keys before any
    /// header, and an empty `[]` header).
    sections: Vec<String>,
    keys: Vec<KeyLine>,
}

fn trim_ws(b: &[u8], mut s: usize, mut e: usize) -> (usize, usize) {
    while s < e && matches!(b[s], b' ' | b'\t') {
        s += 1;
    }
    while e > s && matches!(b[e - 1], b' ' | b'\t' | b'\r') {
        e -= 1;
    }
    (s, e)
}

fn lower(b: &[u8]) -> String {
    String::from_utf8_lossy(b).to_ascii_lowercase()
}

/// Parse; refuses on any duplicate section or (section, key). Linear in the
/// input: duplicates are found by hash lookups, and each section name is
/// stored once.
pub fn parse(bytes: &[u8]) -> Result<Ini<'_>, IniError> {
    let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let mut sections: Vec<String> = vec![String::new()];
    let mut ids: HashMap<String, usize> = HashMap::from([(String::new(), 0)]);
    let mut headers: HashSet<usize> = HashSet::new();
    let mut seen: HashSet<(usize, String)> = HashSet::new();
    let mut keys: Vec<KeyLine> = Vec::new();
    let mut cur = 0usize;
    let mut pos = start;
    while pos < bytes.len() {
        let eol = bytes[pos..].iter().position(|&c| c == b'\n').map_or(bytes.len(), |i| pos + i);
        let (s, e) = trim_ws(bytes, pos, eol);
        let line = &bytes[s..e];
        if line.is_empty() || line[0] == b';' || line[0] == b'#' {
            // blank or comment
        } else if line[0] == b'[' && line[line.len() - 1] == b']' {
            let name = lower(&line[1..line.len() - 1]).trim().to_string();
            let id = *ids.entry(name).or_insert_with_key(|n| {
                sections.push(n.clone());
                sections.len() - 1
            });
            if !headers.insert(id) {
                return Err(IniError::DuplicateSection);
            }
            cur = id;
        } else if let Some(eq) = line.iter().position(|&c| c == b'=') {
            let (ks, ke) = trim_ws(bytes, s, s + eq);
            let key = lower(&bytes[ks..ke]);
            let vstart = s + eq + 1;
            let vend = bytes[vstart..e].iter().position(|&c| c == b';' || c == b'#').map_or(e, |i| vstart + i);
            let (vs, ve) = trim_ws(bytes, vstart, vend);
            if !seen.insert((cur, key.clone())) {
                return Err(IniError::DuplicateKey);
            }
            keys.push(KeyLine { section: cur, key, value: vs..ve });
        }
        pos = eol + 1;
    }
    Ok(Ini { bytes, sections, keys })
}

impl<'a> Ini<'a> {
    /// The index of a lowercased section name.
    fn section_id(&self, section: &str) -> Option<usize> {
        let s = section.to_ascii_lowercase();
        self.sections.iter().position(|n| *n == s)
    }

    fn line(&self, section: &str, key: &str) -> Option<&KeyLine> {
        let (s, k) = (self.section_id(section)?, key.to_ascii_lowercase());
        self.keys.iter().find(|l| l.section == s && l.key == k)
    }

    /// The byte range of the value of (section, key).
    pub fn value_range(&self, section: &str, key: &str) -> Option<Range<usize>> {
        self.line(section, key).map(|l| l.value.clone())
    }

    /// The value bytes of (section, key).
    pub fn get(&self, section: &str, key: &str) -> Option<&'a [u8]> {
        self.line(section, key).map(|l| &self.bytes[l.value.clone()])
    }

    /// How many lines carry (section, key) (0 or 1 after a successful parse).
    pub fn count(&self, section: &str, key: &str) -> usize {
        let Some(s) = self.section_id(section) else { return 0 };
        let k = key.to_ascii_lowercase();
        self.keys.iter().filter(|l| l.section == s && l.key == k).count()
    }

    /// The masked form: the value bytes of every (section, key) line named in
    /// `keys` replaced by [`MASK`]; every other byte as is.
    pub fn masked(&self, keys: &[(&str, &str)]) -> Vec<u8> {
        let mut ranges: Vec<Range<usize>> = self.keys.iter().filter(|l| keys.iter().any(|(s, k)| s.eq_ignore_ascii_case(&self.sections[l.section]) && k.eq_ignore_ascii_case(&l.key))).map(|l| l.value.clone()).collect();
        ranges.sort_by_key(|r| r.start);
        let mut out = Vec::with_capacity(self.bytes.len());
        let mut at = 0;
        for r in ranges {
            out.extend_from_slice(&self.bytes[at..r.start]);
            out.extend_from_slice(MASK);
            at = r.end;
        }
        out.extend_from_slice(&self.bytes[at..]);
        out
    }
}

/// R1 §1 value rule (the one implementation): 1..=64 bytes, each printable
/// ASCII `0x21..=0x7e` and none of `;#[]=` (so no CR, LF, NUL or whitespace).
pub fn value_ok(v: &[u8]) -> bool {
    !v.is_empty() && v.len() <= 64 && v.iter().all(|c| (0x21..=0x7e).contains(c) && !b";#[]=".contains(c))
}

/// SECV1G-1: any NUL byte, or any CR not immediately followed by LF.
pub fn unsafe_bytes(b: &[u8]) -> bool {
    b.iter().enumerate().any(|(i, &c)| c == 0 || (c == b'\r' && b.get(i + 1) != Some(&b'\n')))
}

/// Only clean `[name]` header lines (the one strict header rule, used by the
/// S-OPTI preset edit and the R1 record policy): a line that starts with `[` (after
/// spaces and tabs) must end with `]`, hold a non-empty name without `[`, `]`,
/// `;`, `#` or `=`, and no space or tab right inside the brackets.
pub fn headers_clean(b: &[u8]) -> bool {
    let start = if b.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    b[start..].split(|&c| c == b'\n').all(|raw| {
        let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\r');
        let s = raw.iter().position(|c| !ws(c)).unwrap_or(raw.len());
        let e = raw.iter().rposition(|c| !ws(c)).map_or(s, |i| i + 1);
        let l = &raw[s..e];
        if l.first() != Some(&b'[') {
            return true;
        }
        if l.len() < 3 || l.last() != Some(&b']') {
            return false;
        }
        let inner = &l[1..l.len() - 1];
        !inner.iter().any(|c| matches!(c, b'[' | b']' | b';' | b'#' | b'=')) && !ws(&inner[0]) && !ws(&inner[inner.len() - 1])
    })
}

/// Why a file failed a checked mask ([`checked_masked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskError {
    /// A NUL or a bare CR somewhere in the file (`INI_UNSAFE_BYTES`).
    UnsafeBytes,
    /// A duplicate section or (section, key) (`INI_AMBIGUOUS`).
    Ambiguous,
    /// A masked (section, key) is not in the file (`INI_KEY_MISSING`).
    KeyMissing,
    /// A masked value fails the value rule or is outside its domain
    /// (`SWEEP_MASK_VALUE`).
    Value,
}

impl MaskError {
    pub fn code(&self) -> &'static str {
        match self {
            MaskError::UnsafeBytes => "INI_UNSAFE_BYTES",
            MaskError::Ambiguous => "INI_AMBIGUOUS",
            MaskError::KeyMissing => "INI_KEY_MISSING",
            MaskError::Value => "SWEEP_MASK_VALUE",
        }
    }
}

/// SECV1G-1: the masked form of `bytes` for `keys`, only if the whole file
/// has no unsafe byte, parses unambiguously, every key appears exactly once,
/// and each key's current value passes [`value_ok`] and is in its closed
/// domain (`domains[i]` for `keys[i]`). Pure; the caller hashes.
pub fn checked_masked(bytes: &[u8], keys: &[(&str, &str)], domains: &[&[&str]]) -> Result<Vec<u8>, MaskError> {
    if unsafe_bytes(bytes) {
        return Err(MaskError::UnsafeBytes);
    }
    let ini = parse(bytes).map_err(|_| MaskError::Ambiguous)?;
    for (i, (s, k)) in keys.iter().enumerate() {
        let (Some(v), 1) = (ini.get(s, k), ini.count(s, k)) else {
            return Err(MaskError::KeyMissing);
        };
        let Some(dom) = domains.get(i) else {
            return Err(MaskError::Value);
        };
        if !value_ok(v) || !dom.iter().any(|d| d.as_bytes() == v) {
            return Err(MaskError::Value);
        }
    }
    Ok(ini.masked(keys))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Flat = Result<Vec<(String, String, Range<usize>)>, IniError>;

    /// The parser before the linear rewrite (section cloned per key, list
    /// scans for duplicates), kept to show results are unchanged.
    fn parse_quadratic(bytes: &[u8]) -> Flat {
        let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
        let mut sections: Vec<String> = Vec::new();
        let mut keys: Vec<(String, String, Range<usize>)> = Vec::new();
        let mut cur = String::new();
        let mut pos = start;
        while pos < bytes.len() {
            let eol = bytes[pos..].iter().position(|&c| c == b'\n').map_or(bytes.len(), |i| pos + i);
            let (s, e) = trim_ws(bytes, pos, eol);
            let line = &bytes[s..e];
            if line.is_empty() || line[0] == b';' || line[0] == b'#' {
            } else if line[0] == b'[' && line[line.len() - 1] == b']' {
                let name = lower(&line[1..line.len() - 1]).trim().to_string();
                if sections.contains(&name) {
                    return Err(IniError::DuplicateSection);
                }
                sections.push(name.clone());
                cur = name;
            } else if let Some(eq) = line.iter().position(|&c| c == b'=') {
                let (ks, ke) = trim_ws(bytes, s, s + eq);
                let key = lower(&bytes[ks..ke]);
                let vstart = s + eq + 1;
                let vend = bytes[vstart..e].iter().position(|&c| c == b';' || c == b'#').map_or(e, |i| vstart + i);
                let (vs, ve) = trim_ws(bytes, vstart, vend);
                if keys.iter().any(|k| k.0 == cur && k.1 == key) {
                    return Err(IniError::DuplicateKey);
                }
                keys.push((cur.clone(), key, vs..ve));
            }
            pos = eol + 1;
        }
        Ok(keys)
    }

    fn flat(bytes: &[u8]) -> Flat {
        parse(bytes).map(|i| i.keys.iter().map(|k| (i.sections[k.section].clone(), k.key.clone(), k.value.clone())).collect())
    }

    /// Unchanged results on the repo's ini fixtures and on edge cases.
    #[test]
    fn linear_parse_matches_the_old_parser() {
        let cases: &[&[u8]] = &[
            include_bytes!("../../mbench-sweep/tests/fixtures/pkg/bin/OptiScaler.ini.fixture"),
            include_bytes!("../../mbench-sweep/tests/fixtures/pkg/data/7952987A/settings.ini.fixture"),
            b"",
            b"[empty]\n[next]\nk=v\n",
            b"k=1\n[]\nk=2\n",
            b"k=1\n[]\nj=2\n[]\n",
            b"[a]\nx=1\n[b]\n[A]\n",
            b"[a]\nx = 1\nX = 2\n",
            b"[a]\nx = 1\n[b]\nx = 2\n",
            b"top=1\n[s]\nk=v\n",
            b"; c\n# c\n[s]\n  ; indented\nk = v ; trailing\nq=a#b\n",
            b"[s]\r\nk = v\r\n\r\nj=w\r\n",
            b"\xEF\xBB\xBF[s]\nk=v\n",
            b"[ Sp Aced ]\nK=v\n[sp aced]\n",
            b"noeq\n=v\nk=\n[open\nz=1\n",
        ];
        for c in cases {
            assert_eq!(flat(c), parse_quadratic(c), "{:?}", String::from_utf8_lossy(c));
        }
        let o = parse(cases[0]).unwrap();
        assert!(o.get("upscalers", "DX12UPSCALER").is_some());
        assert_eq!(o.count("Upscalers", "Dx12Upscaler"), 1);
        assert_eq!(o.count("missing", "Dx12Upscaler"), 0);
        assert_eq!(parse(b"k=1\n[]\nk=2\n").unwrap_err(), IniError::DuplicateKey, "preamble and [] are one section");
        assert_eq!(parse(b"\xEF\xBB\xBF[s]\nk=v\n").unwrap().value_range("S", "K"), Some(9..10), "a UTF-8 BOM is skipped");
    }

    /// One long header then many distinct keys: linear time and memory (the
    /// old parser copied the header per key and scanned all keys per line).
    #[test]
    fn crafted_long_header_input_is_linear() {
        for total in [78 * 1024, 4 * 1024 * 1024] {
            let mut t = format!("[{}]\n", "h".repeat(total / 2)).into_bytes();
            let mut n = 0u32;
            while t.len() + 12 <= total {
                t.extend_from_slice(format!("k{n}=\n").as_bytes());
                n += 1;
            }
            let i = parse(&t).unwrap();
            assert_eq!(i.keys.len(), n as usize);
            assert_eq!(i.sections.len(), 2);
            assert!(i.keys.iter().map(|k| k.key.len()).sum::<usize>() < total);
            assert_eq!(i.masked(&[("x", "k0")]), t, "no masked key, bytes unchanged");
        }
    }
}
