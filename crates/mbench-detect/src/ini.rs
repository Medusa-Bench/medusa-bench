// SPDX-License-Identifier: GPL-3.0-or-later
//! Generic `[section]` / `Key = value` / `Key=value` ini reader (OptiScaler.ini,
//! settings.ini), plus the share-safe reduction of their values (SR4).

use mbench_core::{Kind, SafeStr};

use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Shared by every entry under one header line: a section name is stored
    /// once per header, never copied per entry, so memory stays linear in the
    /// input even for one huge header followed by many short lines.
    pub section: Arc<str>,
    pub key: String,
    pub value: String,
}

/// Parse ini text. `;` and `#` start comment lines; a trailing `; comment`
/// after a value is stripped too (OptiScaler and larp both write that form).
/// Keys before any header have the section `""`. A `[` line without `]` is
/// ignored (the current section stays). No line is ever dropped for size:
/// time and memory are linear in the input. A leading UTF-8 BOM is not
/// stripped here (the readers' `decode_text` strips it); left in, it stays
/// part of the first line, so a first `[header]` there is not recognised.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut section: Arc<str> = Arc::from("");
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') {
            if let Some(end) = t.find(']') {
                section = Arc::from(t[1..end].trim());
            }
            continue;
        }
        let Some(eq) = t.find('=') else { continue };
        let key = t[..eq].trim().to_string();
        let mut value = t[eq + 1..].trim();
        if let Some(c) = value.find(" ;") {
            value = value[..c].trim();
        }
        out.push(Entry { section: Arc::clone(&section), key, value: value.to_string() });
    }
    out
}

/// One run of entries under one header line: (section, [(key, value)]).
pub type Group = (String, Vec<(String, String)>);

/// The entries grouped into runs that share one header line, each section name
/// copied once per run (linear in the input, unlike one copy per entry).
pub fn grouped(entries: Vec<Entry>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut last: Option<Arc<str>> = None;
    for e in entries {
        match (&last, out.last_mut()) {
            (Some(s), Some((_, kv))) if Arc::ptr_eq(s, &e.section) => kv.push((e.key, e.value)),
            _ => {
                out.push((e.section.to_string(), vec![(e.key, e.value)]));
                last = Some(e.section);
            }
        }
    }
    out
}

pub fn get<'a>(e: &'a [Entry], section: &str, key: &str) -> Option<&'a str> {
    e.iter()
        .rev()
        .find(|x| x.section.eq_ignore_ascii_case(section) && x.key.eq_ignore_ascii_case(key))
        .map(|x| x.value.as_str())
}

/// SR4: a path-valued key is reduced to one of four classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PathClass {
    Default,
    Auto,
    InPackage,
    Elsewhere,
}

/// Classify a path value. `pkg` is the package dir; relative paths resolve
/// against the DLL's folder, which is inside the package.
pub fn path_class(value: &str, pkg: &str) -> PathClass {
    let v = value.trim().trim_matches('"');
    if v.is_empty() || v.eq_ignore_ascii_case("default") {
        return PathClass::Default;
    }
    if v.eq_ignore_ascii_case("auto") {
        return PathClass::Auto;
    }
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let b = v.as_bytes();
    let absolute = v.starts_with('\\') || v.starts_with('/') || (b.len() >= 2 && b[1] == b':');
    if !absolute {
        if v.split(['\\', '/']).any(|c| c == "..") {
            return PathClass::Elsewhere;
        }
        return PathClass::InPackage;
    }
    let (nv, np) = (norm(v), norm(pkg));
    if !np.is_empty() && (nv == np || nv.starts_with(&format!("{np}\\"))) && !nv.split('\\').any(|c| c == "..") {
        PathClass::InPackage
    } else {
        PathClass::Elsewhere
    }
}

/// A share-safe ini value: a validated token, a path class, or "invalid".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub enum SafeValue {
    Token(SafeStr),
    Path(PathClass),
    Invalid(Invalid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Invalid {
    /// The value failed its validator and is withheld.
    Withheld,
}

pub fn safe_value(key: &str, value: &str, pkg: &str) -> SafeValue {
    if key.to_ascii_lowercase().ends_with("path") || key.to_ascii_lowercase().ends_with("dir") {
        return SafeValue::Path(path_class(value, pkg));
    }
    match SafeStr::new(Kind::Token, value) {
        Some(s) => SafeValue::Token(s),
        None => SafeValue::Invalid(Invalid::Withheld),
    }
}

/// The OptiScaler.ini keys that matter (section, key), PLAN S1.
pub const OPTISCALER_KEYS: &[(&str, &str)] = &[
    ("Upscalers", "Dx12Upscaler"),
    ("FrameGen", "Enabled"),
    ("FrameGen", "FGInput"),
    ("FrameGen", "FGOutput"),
    ("XeFG", "InterpolationCount"),
    ("Spoofing", "Dxgi"),
    ("Spoofing", "StreamlineSpoofing"),
    ("Menu", "ShortcutKey"),
    ("Menu", "ShowFps"),
    ("Menu", "FpsOverlayType"),
    ("Log", "LogToFile"),
    ("Libraries", "XeFGPath"),
    ("Libraries", "FfxDx12Path"),
    ("Plugins", "Path"),
];

/// settings.ini keys shared by default (values validated as tokens).
pub const SETTINGS_KEYS: &[&str] = &[
    "language",
    "resolution",
    "upscaler",
    "upscaler_mode",
    "sharpness",
    "frame_generation",
    "frame_generator",
    "frame_rate",
    "reflex",
    "motion_blur_limit",
    "vsync",
    "hdr",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A#3: both "Key=value" and "Key = value" forms.
    #[test]
    fn both_key_value_forms() {
        let a = parse("[FrameGen]\nEnabled=true\nFGOutput=xefg\n[Spoofing]\nDxgi=auto\n");
        let b = parse("[FrameGen]\r\nEnabled = true\r\nFGOutput = xefg ; out\r\n[Spoofing]\r\nDxgi = auto\r\n");
        for e in [&a, &b] {
            assert_eq!(get(e, "FrameGen", "enabled"), Some("true"));
            assert_eq!(get(e, "framegen", "FGOutput"), Some("xefg"));
            assert_eq!(get(e, "Spoofing", "Dxgi"), Some("auto"));
        }
    }

    /// The original parser (one section copy per entry), kept as the oracle.
    fn parse_original(text: &str) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        let mut section = String::new();
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
                continue;
            }
            if t.starts_with('[') {
                if let Some(end) = t.find(']') {
                    section = t[1..end].trim().to_string();
                }
                continue;
            }
            let Some(eq) = t.find('=') else { continue };
            let key = t[..eq].trim().to_string();
            let mut value = t[eq + 1..].trim();
            if let Some(c) = value.find(" ;") {
                value = value[..c].trim();
            }
            out.push((section.clone(), key, value.to_string()));
        }
        out
    }

    fn owned(e: &[Entry]) -> Vec<(String, String, String)> {
        e.iter().map(|x| (x.section.to_string(), x.key.clone(), x.value.clone())).collect()
    }

    fn triples(e: &[Entry]) -> Vec<(&str, &str, &str)> {
        e.iter().map(|x| (&*x.section, x.key.as_str(), x.value.as_str())).collect()
    }

    /// Identical results to the original parser on the repo fixtures and edge cases.
    #[test]
    fn parse_matches_the_original_parser_on_fixtures_and_edge_cases() {
        let opti = include_str!("../../mbench-sweep/tests/fixtures/pkg/bin/OptiScaler.ini.fixture");
        let settings = include_str!("../../mbench-sweep/tests/fixtures/pkg/data/7952987A/settings.ini.fixture");
        let long = format!("[{}]\nk=v\n[x]\n", "s".repeat(5000));
        let cases: &[&str] = &[
            opti,
            settings,
            "",
            "[empty]\n[next]\nk=v\n",
            "[]\nk=v\n",
            "[a]\nx=1\n[b]\ny=2\n[a]\nx=3\n",
            "top=1\nother = 2\n[s]\nk=v\n",
            "; c\n# c\n[s]\n  ; indented\nk = v ; trailing\nq=a;b\nh=#x\n",
            "[s]\r\nk = v\r\n\r\nj=w\r\n",
            "\u{FEFF}[s]\nk=v\n",
            "\u{FEFF}k=v\n",
            "[open\nk=v\n[ spaced ] tail\nj=w\n",
            "noeq\n=v\nk=\n",
            &long,
        ];
        for c in cases {
            assert_eq!(owned(&parse(c)), parse_original(c), "{c:?}");
        }
        assert_eq!(parse(opti).len(), 7);
        assert!(get(&parse(opti), "Upscalers", "Dx12Upscaler").is_some());
        assert_eq!(triples(&parse("[empty]\n[next]\nk=v\n")), [("next", "k", "v")]);
        assert_eq!(get(&parse("[a]\nx=1\n[a]\nx=3\n"), "a", "x"), Some("3"), "the last duplicate wins");
        assert_eq!(triples(&parse("top=1\n[s]\nk=v\n")), [("", "top", "1"), ("s", "k", "v")]);
        assert_eq!(triples(&parse("[s]\r\nk = v\r\n")), [("s", "k", "v")]);
        // BOM as it behaves today (not stripped by `parse`).
        assert_eq!(triples(&parse("\u{FEFF}[s]\nk=v\n")), [("", "k", "v")]);
        assert_eq!(triples(&parse("\u{FEFF}k=v\n")), [("", "\u{FEFF}k", "v")]);
    }

    /// Differential test against the original parser on generated inputs
    /// (headers of any length, odd bytes, CRLF, BOM, comments; no size filter).
    #[test]
    fn parse_matches_the_original_parser_on_generated_inputs() {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rnd = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let atoms = ["[", "]", "=", ";", " ;", "#", " ", "\t", "\r\n", "\n", "\r", "a", "K", "\u{FEFF}", "\u{e9}", "[s]", "[ S ]", "k=v", "x = 1 ; c", "[]", "=="];
        for _ in 0..20_000 {
            let mut t = String::new();
            for _ in 0..rnd(40) {
                if rnd(50) == 0 {
                    t.push('[');
                    t.push_str(&"h".repeat(rnd(4000) as usize));
                    t.push_str("]\n");
                } else {
                    t.push_str(atoms[rnd(atoms.len() as u64) as usize]);
                }
            }
            let e = parse(&t);
            assert_eq!(owned(&e), parse_original(&t), "{t:?}");
            let g = grouped(e);
            let flat: Vec<_> = g.iter().flat_map(|(s, kv)| kv.iter().map(move |(k, v)| (s.clone(), k.clone(), v.clone()))).collect();
            assert_eq!(flat, parse_original(&t));
        }
    }

    /// The crafted input (one long header, then many `a=` lines): at 78 KB the
    /// original parser allocated over 500 MB, at the 1 MiB read cap tens of GB.
    /// Every entry is kept and the section is stored once.
    #[test]
    fn crafted_long_header_input_is_linear() {
        for total in [78 * 1024, 1024 * 1024] {
            let mut t = format!("[{}]\n", "h".repeat(total / 2));
            let n = (total - t.len()) / 3;
            t.push_str(&"a=\n".repeat(n - 1));
            t.push_str("a=last\n");
            let e = parse(&t);
            assert_eq!(e.len(), n, "no entry is dropped");
            assert!(e.iter().all(|x| Arc::ptr_eq(&x.section, &e[0].section)), "one shared section");
            assert_eq!(e[0].section.len(), total / 2);
            assert_eq!(e[n - 1].value, "last");
            assert_eq!(get(&e, "h", "a"), None, "a short name never matches the long section");
            let g = grouped(e);
            assert_eq!(g.len(), 1);
            assert_eq!(g[0].1.len(), n);
        }
    }

    /// A#15: an absolute user path shows as `elsewhere`.
    #[test]
    fn a15_xefgpath_elsewhere() {
        let pkg = "D:\\Pkg\\Larp";
        assert_eq!(safe_value("XeFGPath", "C:\\Users\\X\\libxess_fg.dll", pkg), SafeValue::Path(PathClass::Elsewhere));
        assert_eq!(safe_value("XeFGPath", "auto", pkg), SafeValue::Path(PathClass::Auto));
        assert_eq!(safe_value("XeFGPath", "", pkg), SafeValue::Path(PathClass::Default));
        assert_eq!(safe_value("XeFGPath", "d:/pkg/larp/bin/x.dll", pkg), SafeValue::Path(PathClass::InPackage));
        assert_eq!(safe_value("XeFGPath", "..\\..\\x.dll", pkg), SafeValue::Path(PathClass::Elsewhere));
        assert_eq!(safe_value("Dxgi", "C:\\Users\\X", pkg), SafeValue::Invalid(Invalid::Withheld));
    }
}
