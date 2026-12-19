// SPDX-License-Identifier: GPL-3.0-or-later
//! Versions: `MAJOR.MINOR.PATCH[-pre]` (same rules as `mbench-fetch`'s
//! `latest.json` reader), compared with SemVer prerelease ordering and
//! natural ordering inside identifiers (`rc2 < rc10`).

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub core: [u64; 3],
    pub pre: Vec<String>,
}

pub fn parse(s: &str) -> Option<Version> {
    if s.is_empty() || s.len() > 32 || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let (core_s, pre_s) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let parts: Vec<&str> = core_s.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut core = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        core[i] = p.parse().ok()?;
    }
    let mut pre = Vec::new();
    if let Some(p) = pre_s {
        for id in p.split('.') {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return None;
            }
            pre.push(id.to_string());
        }
    }
    Some(Version { core, pre })
}

/// `v` + a version (`v0.1.2`, `v0.1.2-rc1`).
pub fn parse_tag(tag: &str) -> Option<Version> {
    parse(tag.strip_prefix('v')?)
}

fn cmp_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn runs(s: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let digit = bytes[i].is_ascii_digit();
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() == digit {
            i += 1;
        }
        out.push((digit, &s[start..i]));
    }
    out
}

fn cmp_pre_id(x: &str, y: &str) -> Ordering {
    let (rx, ry) = (runs(x), runs(y));
    for ((dx, xr), (dy, yr)) in rx.iter().zip(ry.iter()) {
        let ord = match (dx, dy) {
            (true, true) => cmp_digits(xr, yr),
            (false, false) => xr.cmp(yr),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    rx.len().cmp(&ry.len())
}

pub fn cmp(a: &Version, b: &Version) -> Ordering {
    a.core.cmp(&b.core).then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.pre.iter().zip(b.pre.iter()) {
                let ord = cmp_pre_id(x, y);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.pre.len().cmp(&b.pre.len())
        }
    })
}

/// True when `candidate` is a strictly newer version than `running`. An
/// unparsable version is never newer (fail closed).
pub fn is_newer(candidate: &str, running: &str) -> bool {
    match (parse(candidate), parse(running)) {
        (Some(c), Some(r)) => cmp(&c, &r) == Ordering::Greater,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordering_and_newer() {
        assert!(is_newer("0.1.2", "0.1.1"));
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.1.2", "0.1.2-rc1"));
        assert!(is_newer("0.1.2-rc10", "0.1.2-rc2"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.1.1"));
        assert!(!is_newer("0.1.2-rc1", "0.1.2"));
        assert!(!is_newer("x", "0.1.1"));
        assert!(!is_newer("0.1.2", "garbage"));
        assert!(parse("1.2").is_none() && parse("1.2.3.4").is_none() && parse("01234567.0.0").is_none() && parse("1.2.3-").is_none());
        assert_eq!(parse_tag("v0.1.2").unwrap().core, [0, 1, 2]);
        assert!(parse_tag("0.1.2").is_none());
    }
}
