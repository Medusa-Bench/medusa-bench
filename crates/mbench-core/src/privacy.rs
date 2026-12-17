// SPDX-License-Identifier: GPL-3.0-or-later
//! Privacy self-test (constraint 4, SR3). Every shareable export is scanned,
//! both as raw bytes and as decoded JSON string values, after normalising:
//! JSON / URL / HTML escapes are decoded, case is folded, `/` becomes `\`,
//! and runs of `\` collapse to one (this also covers `file:///`, `\\?\` and
//! UNC forms). Path needles are also matched without their drive letter, so
//! the same path on another drive is caught.

use serde::Serialize;

/// What a needle stands for. Hits report the kind only, never the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedleKind {
    UsersDir,
    Username,
    ComputerName,
    UserProfile,
    LocalAppData,
    AppData,
    Downloads,
    Documents,
    Desktop,
    ShortPath,
    UserSid,
}

#[derive(Debug, Clone)]
pub struct Needle {
    pub kind: NeedleKind,
    canon: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrivacyHit {
    pub kind: NeedleKind,
    /// Which view of the export matched: `raw` or `value`.
    pub view: &'static str,
}

/// The set of strings that must never appear in a shareable export.
#[derive(Debug, Clone, Default)]
pub struct Needles {
    list: Vec<Needle>,
}

/// Needles shorter than this are ignored: a one- or two-letter user name would
/// match almost any text. Documented assumption in the S1 report.
pub const MIN_NEEDLE_LEN: usize = 3;

impl Needles {
    /// Needles that are always present: the `C:\Users` folder itself.
    pub fn base() -> Needles {
        let mut n = Needles::default();
        n.add(NeedleKind::UsersDir, "C:\\Users\\");
        n
    }

    /// Add a needle. Path needles are added with and without the drive letter.
    pub fn add(&mut self, kind: NeedleKind, value: &str) {
        let c = canon(value);
        let c = c.trim_end_matches('\\').to_string();
        let c = if kind == NeedleKind::UsersDir { format!("{c}\\") } else { c };
        let stripped = strip_drive(&c);
        for v in [Some(c.clone()), stripped] {
            let Some(v) = v else { continue };
            if v.chars().count() < MIN_NEEDLE_LEN || self.list.iter().any(|n| n.canon == v) {
                continue;
            }
            self.list.push(Needle { kind, canon: v });
        }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// True when a needle of this kind was built.
    pub fn has_kind(&self, kind: NeedleKind) -> bool {
        self.list.iter().any(|n| n.kind == kind)
    }

    /// Fail closed (S0 revision 2): a self-test is only meaningful when at
    /// least the user name or the profile folder needle could be built.
    pub fn identity_complete(&self) -> bool {
        self.has_kind(NeedleKind::Username) || self.has_kind(NeedleKind::UserProfile)
    }

    /// Scan one text (raw bytes of an export, or a decoded value). `html` is
    /// the HTML-entity decoder; production always passes `html_decode` (the
    /// parameter is a test seam, R3-9).
    fn scan_text(&self, text: &str, view: &'static str, hits: &mut Vec<PrivacyHit>, html: HtmlDecode) {
        for hay in views(text, html) {
            for n in &self.list {
                if hay.contains(&n.canon) && !hits.iter().any(|h| h.kind == n.kind && h.view == view) {
                    hits.push(PrivacyHit { kind: n.kind, view });
                }
            }
        }
    }

    /// Run the self-test over an export: its raw bytes and, when it parses as
    /// JSON, every decoded string value and key. Empty result = pass.
    pub fn self_test(&self, export: &[u8]) -> Vec<PrivacyHit> {
        self.self_test_with(export, html_decode)
    }

    /// `self_test` with the HTML-entity decoder as a parameter (R3-9 test
    /// seam: tests pass an identity stub to prove a hit needs the decode).
    fn self_test_with(&self, export: &[u8], html: HtmlDecode) -> Vec<PrivacyHit> {
        let mut hits = Vec::new();
        let raw = String::from_utf8_lossy(export);
        self.scan_text(&raw, "raw", &mut hits, html);
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(export) {
            let mut strings = Vec::new();
            collect_strings(&v, &mut strings);
            for s in strings {
                self.scan_text(&s, "value", &mut hits, html);
            }
        }
        hits
    }
}

fn collect_strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        serde_json::Value::Object(o) => {
            for (k, x) in o {
                out.push(k.clone());
                collect_strings(x, out);
            }
        }
        _ => {}
    }
}

fn strip_drive(c: &str) -> Option<String> {
    let b = c.as_bytes();
    if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        Some(c[2..].to_string())
    } else {
        None
    }
}

/// Canonical form: lowercase, `/` → `\`, runs of `\` collapsed.
pub fn canon(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_bs = false;
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        let ch = if ch == '/' { '\\' } else { ch };
        if ch == '\\' {
            if last_bs {
                continue;
            }
            last_bs = true;
        } else {
            last_bs = false;
        }
        out.push(ch);
    }
    out
}

type HtmlDecode = fn(&str) -> String;

/// Every decoded view of a text, canonicalised.
fn views(text: &str, html: HtmlDecode) -> Vec<String> {
    let j = json_unescape(text);
    let mut v = vec![
        text.to_string(),
        j.clone(),
        url_decode(text),
        html(text),
        url_decode(&j),
        html(&j),
        json_unescape(&url_decode(text)),
        url_decode(&html(text)),
    ];
    v.sort();
    v.dedup();
    v.into_iter().map(|s| canon(&s)).collect()
}

fn json_unescape(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && i + 1 < c.len() {
            match c[i + 1] {
                '\\' | '/' | '"' => {
                    out.push(c[i + 1]);
                    i += 2;
                    continue;
                }
                'u' if i + 6 <= c.len() => {
                    let hex: String = c[i + 2..i + 6].iter().collect();
                    if let Ok(n) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(n) {
                            out.push(ch);
                            i += 6;
                            continue;
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            if let (Some(h), Some(l)) = (hexval(b[i + 1]), hexval(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        if b[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hexval(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// The `;` that ends an HTML entity is looked for only in the first
/// `HTML_ENTITY_WINDOW` bytes from the `&`.
const HTML_ENTITY_WINDOW: usize = 12;

/// The largest char boundary of `s` that is `<= i` (R3-9). Index 0 is always
/// a boundary, so the loop ends.
fn floor_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn html_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let tail = &rest[p..];
        // R3-9: the window ends on a char boundary, so a multi-byte character
        // across byte 12 cannot panic. The bytes left out belong to that
        // non-ASCII character and are never `;`, so the result equals the
        // plain 12-byte window's.
        let Some(end) = tail[..floor_char_boundary(tail, HTML_ENTITY_WINDOW)].find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "sol" => Some('/'),
            "bsol" => Some('\\'),
            "colon" => Some(':'),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_only() -> Needles {
        // No username needle: proves the path normalisation itself catches each form.
        let mut n = Needles::default();
        n.add(NeedleKind::UserProfile, "C:\\Users\\SomeName");
        n.add(NeedleKind::ShortPath, "C:\\Users\\SOMENA~1");
        n
    }

    /// A#14 / A#5: each injected variant of a fake `C:\Users\SomeName` path is caught.
    #[test]
    fn a14_every_variant_caught() {
        let cases: &[(&str, &str)] = &[
            ("plain", r#"{"x":"C:\Users\SomeName\AppData"}"#),
            ("json-escaped", r#"{"x":"C:\\Users\\SomeName\\AppData"}"#),
            ("json-unicode", r#"{"x":"C:\u005cUsers\u005cSomeName"}"#),
            ("lowercase", r#"{"x":"c:\\users\\somename"}"#),
            ("forward-slash", r#"{"x":"C:/Users/SomeName/x"}"#),
            ("file-url", r#"{"x":"file:///C:/Users/SomeName/x"}"#),
            ("verbatim", r#"{"x":"\\\\?\\C:\\Users\\SomeName"}"#),
            ("unc", r#"{"x":"\\\\host\\c$\\Users\\SomeName\\x"}"#),
            ("8.3", r#"{"x":"C:\\Users\\SOMENA~1\\x"}"#),
            ("url-encoded", "C%3A%5CUsers%5CSomeName%5Cx"),
            ("url-encoded-lower", "c%3a%5cusers%5csomename"),
            ("html", "C:&#92;Users&#x5C;SomeName"),
            ("other-drive", r#"{"x":"D:\\Users\\SomeName"}"#),
        ];
        let n = profile_only();
        for (name, text) in cases {
            let hits = n.self_test(text.as_bytes());
            assert!(!hits.is_empty(), "variant {name} not caught");
        }
    }

    #[test]
    fn users_dir_base_needle_and_clean_pass() {
        let n = Needles::base();
        assert!(!n.self_test(br#"{"p":"C:\\Users\\Anyone"}"#).is_empty());
        assert!(n.self_test(br#"{"gpu":"AMD Radeon RX 9070","pkg":"<LARP_DIR>\\cache"}"#).is_empty());
    }

    #[test]
    fn username_and_sid_needles() {
        let mut n = Needles::default();
        n.add(NeedleKind::Username, "SomeName");
        n.add(NeedleKind::UserSid, "S-1-5-21-1-2-3-1001");
        assert_eq!(n.self_test(b"hello SOMENAME").len(), 1);
        assert_eq!(n.self_test(b"s-1-5-21-1-2-3-1001")[0].kind, NeedleKind::UserSid);
        // too-short needles are ignored
        let mut m = Needles::default();
        m.add(NeedleKind::Username, "ab");
        assert!(m.is_empty());
    }

    // ---- R3-9 (FIX-1): multi-byte character across the entity window ----

    /// One straddling character per UTF-8 width: 2, 3 and 4 bytes.
    const STRADDLE: [char; 3] = ['\u{e9}', '\u{20ac}', '\u{1f600}'];

    /// True when the pre-fix window `tail[..tail.len().min(12)]`, taken after
    /// some `&` in `s`, does not end on a char boundary (that slice panics).
    fn pre_fix_straddles(s: &str) -> bool {
        s.match_indices('&').any(|(p, _)| {
            let tail = &s[p..];
            !tail.is_char_boundary(tail.len().min(12))
        })
    }

    /// Runs the pre-fix slice expression itself after every `&` and reports
    /// whether it panicked (the R3-9 defect).
    fn pre_fix_window_panics(s: &str) -> bool {
        s.match_indices('&').any(|(p, _)| {
            let tail = &s[p..];
            std::panic::catch_unwind(|| tail[..tail.len().min(12)].len()).is_err()
        })
    }

    fn identity(s: &str) -> String {
        s.to_string()
    }

    /// A#1 (R3-9): a 2-, 3- and 4-byte character straddling byte 12 after a
    /// `&`. No panic, and the output equals a literal built by the rule: the
    /// character replaced by `x` run through the pre-fix (ASCII) window logic
    /// by hand, then the character put back.
    #[test]
    fn r3_9_straddle_matches_ascii_substitute() {
        let cases: [(&str, &str); 3] = [
            // `&abcdefghij` is 11 bytes: the 2-byte char covers bytes 11-12.
            ("a&lt;b&abcdefghij\u{e9}k&amp;", "a<b&abcdefghij\u{e9}k&"),
            // `&abcdefghi` is 10 bytes: the 3-byte char covers bytes 10-12.
            ("&#92;&abcdefghi\u{20ac}z&gt;", "\\&abcdefghi\u{20ac}z>"),
            // `&abcdefgh` is 9 bytes: the 4-byte char covers bytes 9-12.
            ("&quot;&abcdefgh\u{1f600}&#47;", "\"&abcdefgh\u{1f600}/"),
        ];
        for ((input, expected), ch) in cases.into_iter().zip(STRADDLE) {
            assert!(pre_fix_straddles(input), "{input:?} does not straddle");
            assert!(pre_fix_window_panics(input), "pre-fix code did not panic on {input:?}");
            assert_eq!(html_decode(input), expected, "input {input:?}");
            // Cross-check of the hand-built literal: the ASCII substitute
            // (ASCII behaviour is unchanged by the fix) gives the same text.
            let run = "x".repeat(ch.len_utf8());
            assert!(!input.contains('x'));
            let ascii = input.replace(ch, &run);
            assert!(!pre_fix_straddles(&ascii));
            assert_eq!(html_decode(&ascii).replacen(&run, &ch.to_string(), 1), expected, "input {input:?}");
            let _ = Needles::base().self_test(input.as_bytes());
        }
    }

    /// A#2 (R3-9): an entity whose `;` comes before the straddling character
    /// is still decoded; the `UserProfile` needle forms only after decoding.
    #[test]
    fn r3_9_entity_before_straddle_decoded() {
        let mut n = Needles::default();
        n.add(NeedleKind::UserProfile, "C:\\Users\\Alice");
        let profile = |hits: &[PrivacyHit]| hits.iter().any(|h| h.kind == NeedleKind::UserProfile);
        for ch in STRADDLE {
            let input = format!("C:&#92;Users&#x5C;Alice{ch}");
            // `&#x5C;Alice` is 11 bytes: the character starts at byte 11
            // after the last `&` and straddles byte 12 for every width.
            assert_eq!(input.rfind('&').map(|p| input.len() - p - ch.len_utf8()), Some(11));
            assert!(pre_fix_window_panics(&input), "pre-fix code did not panic (width {})", ch.len_utf8());
            let w = ch.len_utf8();
            assert!(profile(&n.self_test(input.as_bytes())), "positive: no UserProfile hit (width {w})");
            // (a) identity HTML decoder: every undecoded view, no hit.
            assert!(!profile(&n.self_test_with(input.as_bytes(), identity)), "negative (a) hit (width {w})");
            // (b) `;` -> `_`: same byte layout, entities cannot decode.
            let broken = input.replace(';', "_");
            assert_eq!(broken.len(), input.len());
            assert!(pre_fix_straddles(&broken));
            assert!(!profile(&n.self_test(broken.as_bytes())), "negative (b) hit (width {w})");
        }
    }

    /// A#3 (R3-9): when the only `;` lies past the straddling character, the
    /// `&...` text is left as is.
    #[test]
    fn r3_9_semicolon_past_straddle_not_decoded() {
        for input in [
            "&abcdefghij\u{e9};",
            "&abcdefghi\u{20ac};",
            "&abcdefgh\u{1f600};",
            "&#000000009\u{e9};",
            "&#00000009\u{20ac};",
            "&#0000009\u{1f600};",
            "q&#x0000005C\u{e9};r",
        ] {
            assert!(pre_fix_straddles(input), "{input:?} does not straddle");
            assert_eq!(html_decode(input), input);
        }
    }

    /// Fixed-seed linear congruential generator (no `rand` dependency).
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % n as u64) as usize
        }
    }

    /// A#5 (R3-9): 10,000 generated UTF-8 strings containing `&` go through
    /// `self_test` with no panic. Every string puts a 2-, 3- or 4-byte
    /// character at byte offset 9, 10, 11 or 12 after a `&` (all twelve
    /// combinations are covered), among random text.
    #[test]
    fn r3_9_fuzz_no_panic() {
        const PIECES: &[&str] = &[
            "a", "Z", "0", "9", "#", "x", ";", "&", "\\", "/", "%", "+", ":", " ", "\"",
            "&#92;", "&#x5C;", "&amp;", "&lt;", "&bsol;", "&#", "&#x", "%5C", "\\u005c",
            "Users", "SomeName", "\u{e9}", "\u{20ac}", "\u{1f600}", "\u{7f}", "\u{80}",
        ];
        const FILL: &[u8] = b"#x0123456789abcdefABCDEFlmopqtu";
        let mut n = Needles::base();
        n.add(NeedleKind::Username, "SomeName");
        n.add(NeedleKind::UserProfile, "C:\\Users\\SomeName");
        let mut rng = Lcg(0x5EED_0F1C_0000_0009);
        let mut seen = [[0usize; 4]; 3];
        let mut straddles = 0usize;
        for i in 0..10_000usize {
            let mut s = String::new();
            for _ in 0..rng.below(16) {
                s.push_str(PIECES[rng.below(PIECES.len())]);
            }
            let off = 9 + i % 4;
            let wi = (i / 4) % 3;
            s.push('&');
            for _ in 1..off {
                // Mostly entity-like filler; a `;` now and then.
                if rng.below(16) == 0 {
                    s.push(';');
                } else {
                    s.push(FILL[rng.below(FILL.len())] as char);
                }
            }
            s.push(STRADDLE[wi]);
            seen[wi][off - 9] += 1;
            for _ in 0..rng.below(8) {
                s.push_str(PIECES[rng.below(PIECES.len())]);
            }
            straddles += usize::from(pre_fix_straddles(&s));
            let export = if i % 3 == 0 { serde_json::to_vec(&serde_json::json!({ "v": &s, (s.clone()): 1 })).expect("json") } else { s.into_bytes() };
            let _ = n.self_test(&export);
        }
        assert!(seen.iter().flatten().all(|&c| c > 0), "coverage {seen:?}");
        assert!(straddles > 4_000, "only {straddles} straddling inputs");
    }
}
