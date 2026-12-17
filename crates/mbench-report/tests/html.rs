// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 acceptance 8 (offline HTML: CSP, no network, no script) and 9
//! (escaping: hostile imports rejected, escape helper inert, sentinel in every
//! string field rendered only escaped, (tag, attribute) set = committed golden).
//!
//! V1-7a (PV17a-2): the live page is a v2 run with an `LB2.` code; the
//! hostile-import and framed-render tests are kept on a v1 document through
//! the v1 reader (labelled "legacy v1 import") and have v2 copies.

mod common;
use common::*;
use mbench_core::{LogEventKind, Vram};
use mbench_report::cli::{parse_run, ImportedRun};
use mbench_report::html::{csp, document, escape_html, CSS};
use mbench_report::run::{Arm, FgConf, RunDoc, RunDoc2};
use mbench_report::share::{decode, encode, from_run2, Decoded};
use mbench_report::view::{View, LEGACY_SHARE_LABEL, LEGACY_V1_LABEL};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// A view with every feature: A/B comparison, series, setup, share code, gates.
fn full_view() -> View {
    let rows = [(50.0, Arm::A, 1), (51.5, Arm::B, 1), (52.0, Arm::B, 1), (50.5, Arm::A, 1), (49.5, Arm::A, 2), (51.0, Arm::B, 2), (51.5, Arm::B, 2), (50.0, Arm::A, 2)];
    let ls = rows
        .iter()
        .enumerate()
        .map(|(i, (f, a, b))| {
            let mut d = doc(*f);
            d.windows[2].vram = Some(Vram { local_used_mb: 9000, local_budget_mb: 15419, shared_used_mb: 1, shared_total_mb: 2 });
            d.windows[4].in_break = true;
            if i == 0 {
                d.events.push(ev(LogEventKind::FrameInterval { requested_ms: 20.0, selected_ms: 20.0 }, 0));
            }
            launch(&format!("l{i}"), *a, *b, d, FgConf::On, false)
        })
        .collect();
    let mut i = input(ls);
    i.setup = Some(setup());
    let ev = eval(&i);
    let d2 = local2(&ev.doc);
    let j = serde_json::to_string_pretty(&d2).unwrap();
    let code = encode(&from_run2(&d2, false)).ok();
    View::from_run2(&d2, &ev.series, j, code, false)
}

/// The same run as a v1 document (the legacy tests' input).
fn full_v1_doc() -> RunDoc {
    let v = full_view();
    serde_json::from_value::<RunDoc2>(serde_json::from_str(&v.json_data).unwrap()).unwrap().body()
}

fn page(v: &View) -> String {
    document(&v.body(), &v.json_data)
}

/// (tag, attribute) pairs of every start tag. The JSON block and the style
/// block hold no `<` (escaped / constant), so a plain scan is exact.
fn tag_attrs(html: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = html.as_bytes();
    let mut i = 0;
    while let Some(k) = html[i..].find('<') {
        let s = i + k + 1;
        i = s;
        if s >= b.len() || !b[s].is_ascii_alphabetic() {
            continue;
        }
        let end = html[s..].find('>').map(|e| s + e).unwrap();
        let inner = &html[s..end];
        let tag: String = inner.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        out.insert(tag.clone());
        let mut rest = &inner[tag.len()..];
        while let Some(eq) = rest.find("=\"") {
            let name = rest[..eq].trim();
            out.insert(format!("{tag} {name}"));
            let close = rest[eq + 2..].find('"').unwrap();
            rest = &rest[eq + 2 + close + 1..];
        }
        assert!(rest.trim().is_empty(), "unquoted attribute in <{inner}>");
    }
    out
}

fn attr_value<'a>(html: &'a str, tag_start: &str, attr: &str) -> &'a str {
    let s = html.find(tag_start).unwrap();
    let t = &html[s..s + html[s..].find('>').unwrap()];
    let a = t.find(&format!("{attr}=\"")).unwrap() + attr.len() + 2;
    &t[a..a + t[a..].find('"').unwrap()]
}

/// Acceptance 8 (+ SEC-F5).
#[test]
fn offline_csp_and_no_script() {
    let html = page(&full_view());
    let head_start = html.find("<head>").unwrap() + "<head>".len();
    let policy = "default-src 'none'; style-src 'sha256-HASH'; img-src 'none'; base-uri 'none'; form-action 'none'";
    // The style hash equals the SHA-256 of the actual <style> text.
    let st = html.find("<style>").unwrap() + 7;
    let style = &html[st..st + html[st..].find("</style>").unwrap()];
    assert_eq!(style, CSS);
    let mut b64 = String::new();
    {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let h = Sha256::digest(style.as_bytes());
        for c in h.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for k in 0..4 {
                if k <= c.len() {
                    b64.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    b64.push('=');
                }
            }
        }
    }
    let want = policy.replace("HASH", &b64);
    assert_eq!(csp(), want);
    let first = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{want}\">");
    assert!(html[head_start..].starts_with(&first), "the CSP meta is the first child of <head>");
    let charset = html.find("<meta charset=\"utf-8\">").unwrap();
    assert!(charset == head_start + first.len() && charset + 22 <= 1024, "charset meta right after the CSP, within 1024 bytes");
    assert_eq!(html.matches("http-equiv").count(), 1);
    assert!(!html.to_lowercase().contains("refresh"));
    // No network: no scheme, no protocol-relative URL, no url() outside the CSP.
    let outside = html.replacen(&want, "", 1).to_lowercase();
    assert!(!outside.contains("http:") && !outside.contains("https:") && !outside.contains("url("));
    let ob = outside.as_bytes();
    for w in ob.windows(3) {
        assert!(!(w[0] == b'/' && w[1] == b'/' && w[2].is_ascii_alphanumeric()), "protocol-relative URL");
    }
    for bad in ["<link", "<iframe", "<object", "<embed", "<base", "<img", " src=", "innerhtml", "eval(", "function(", "javascript:"] {
        assert!(!outside.contains(bad), "{bad}");
    }
    // The only <script> is the JSON data block.
    assert_eq!(html.matches("<script").count(), 1);
    assert!(html.contains("<script type=\"application/json\" id=\"d\">"));
    // No on*= attributes and no style= attributes.
    for a in tag_attrs(&html) {
        let name = a.split(' ').nth(1).unwrap_or("");
        assert!(!(name.starts_with("on") && name.len() > 2), "{a}");
        assert_ne!(name, "style", "{a}");
    }
}

/// Acceptance 9 (a): hostile strings in an imported run.json are rejected.
/// Kept on a v1 document through the v1 reader (exact-schema dispatch).
#[test]
fn hostile_import_strings_rejected() {
    let mut v1 = full_v1_doc();
    v1.setup_effective.as_mut().unwrap().package.exe_sha256 = mbench_core::SafeHex::new(&"a".repeat(64));
    let base = serde_json::to_value(&v1).unwrap();
    assert!(matches!(parse_run(&serde_json::to_vec(&base).unwrap()), Ok(ImportedRun::Legacy(..))));
    let mut paths = Vec::new();
    leaves(&base, &mut vec![], &mut paths);
    assert!(paths.len() > 30, "{}", paths.len());
    for p in &paths {
        for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "</script>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)"] {
            let mut x = base.clone();
            *p.iter().fold(&mut x, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] }) = serde_json::json!(bad);
            let ok = serde_json::from_value::<RunDoc>(x.clone()).ok().filter(|d| d.validate().is_ok());
            assert!(ok.is_none(), "{p:?} accepted {bad:?}");
            assert!(parse_run(&serde_json::to_vec(&x).unwrap()).is_err(), "{p:?} imported {bad:?}");
        }
    }
}

/// v2 copy: every string leaf of a v2 run.json (incl. every new header field).
#[test]
fn hostile_import_strings_rejected_v2() {
    let v = full_view();
    let base: serde_json::Value = serde_json::from_str(&v.json_data).unwrap();
    assert!(matches!(parse_run(&serde_json::to_vec(&base).unwrap()), Ok(ImportedRun::V2(_))));
    let mut paths = Vec::new();
    leaves(&base, &mut vec![], &mut paths);
    assert!(paths.len() > 40, "{}", paths.len());
    for p in &paths {
        for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "</script>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)", "C:\\Users\\a"] {
            let mut x = base.clone();
            *p.iter().fold(&mut x, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] }) = serde_json::json!(bad);
            assert!(parse_run(&serde_json::to_vec(&x).unwrap()).is_err(), "{p:?} imported {bad:?}");
        }
    }
    // SECV17-6: the new SafeStr fields also refuse `Users` in any case and
    // any path separator.
    for p in [vec!["runtime", "id"], vec!["runtime", "profile_id", "present"], vec!["gpu", "driver", "present"]] {
        assert!(base.pointer(&format!("/{}", p.join("/"))).is_some(), "{p:?}");
        for bad in ["Users", "users", "xUSERSx", "Users/a", "a\\b", "a/b"] {
            let mut x = base.clone();
            *p.iter().fold(&mut x, |c, k| &mut c[*k]) = serde_json::json!(bad);
            assert!(parse_run(&serde_json::to_vec(&x).unwrap()).is_err(), "{p:?} imported {bad:?}");
        }
    }
}

fn leaves(v: &serde_json::Value, cur: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        serde_json::Value::String(_) => out.push(cur.clone()),
        serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| {
            cur.push(i.to_string());
            leaves(x, cur, out);
            cur.pop();
        }),
        serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| {
            cur.push(k.clone());
            leaves(x, cur, out);
            cur.pop();
        }),
        _ => {}
    }
}

/// Acceptance 9 (b): the escape helper renders every payload inert.
#[test]
fn escape_helper_forced_raw() {
    for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "</script>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)", "'onmouseover='x"] {
        let e = escape_html(bad);
        assert!(!e.contains('<') && !e.contains('>') && !e.contains('"') && !e.contains('\''), "{e}");
    }
}

const SENTINEL: &str = "<x\"'&>";
const SENTINEL_ESCAPED: &str = "&lt;x&quot;&#39;&amp;&gt;";

/// Acceptance 9 (c), SEC-F6: a sentinel in every string field appears only
/// escaped, and the (tag, attribute) set equals the committed golden.
#[test]
fn sentinel_in_every_string_and_golden_tag_set() {
    let mut v = full_view();
    let n = v.strings_mut().len();
    assert!(n > 40, "{n} strings");
    for s in v.strings_mut() {
        *s = SENTINEL.to_string();
    }
    let html = page(&v);
    assert!(!html.contains(SENTINEL), "raw sentinel in the page");
    assert!(!html.contains("<x"), "an injected tag");
    // Every string field except the JSON block is rendered as escaped text.
    assert!(html.matches(SENTINEL_ESCAPED).count() >= n - 1, "{} < {}", html.matches(SENTINEL_ESCAPED).count(), n - 1);
    // The JSON block carries it JSON-escaped, never as markup.
    let open = "<script type=\"application/json\" id=\"d\">";
    let js = html.find(open).unwrap() + open.len();
    let block = &html[js..js + html[js..].find("</script>").unwrap()];
    assert!(!block.contains('<') && !block.contains('>') && !block.contains('&'));
    // Golden (tag, attribute) set, also unchanged by the sentinel.
    let got = tag_attrs(&html);
    assert_eq!(got, tag_attrs(&page(&full_view())));
    let golden: BTreeSet<String> = include_str!("golden/html_tag_attrs.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
    assert_eq!(got, golden, "\nactual set:\n{}", got.iter().cloned().collect::<Vec<_>>().join("\n"));
    // The only data-bearing href is the share fragment: `#LB2.` on the live
    // page, `#LB1.` on a legacy LB1 import, with the same character set.
    let href = attr_value(&html, "<a ", "href");
    assert!(href.starts_with("#LB2.") && href[5..].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
    let code = String::from_utf8(common::golden("v1-run-ab8-setup.lb1.txt")).unwrap();
    let Ok(Decoded::Legacy(d, c)) = decode(&code) else { panic!("golden LB1 code") };
    let legacy = page(&View::from_share_legacy(&d, c, serde_json::to_string(&d).unwrap()));
    let href = attr_value(&legacy, "<a ", "href");
    assert!(href.starts_with("#LB1.") && href[5..].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
    assert!(legacy.contains(LEGACY_SHARE_LABEL));
    assert!(tag_attrs(&legacy).is_subset(&golden));
}

/// The imported render has the banner, says "claimed verdict" and has no
/// "your files". Kept on a v1 document through the v1 reader, which also
/// prints "legacy v1 import".
#[test]
fn imported_render_is_framed() {
    let v = full_view();
    let doc = full_v1_doc();
    let imp = View::from_legacy_v1(&doc, serde_json::to_string(&doc).unwrap());
    let html = page(&imp);
    assert!(html.contains("Imported: not measured on this PC; values unverified"));
    assert!(html.contains("Claimed verdict"));
    assert!(html.contains(LEGACY_V1_LABEL));
    assert!(!html.to_lowercase().contains("your files"));
    let live = page(&v);
    assert!(live.contains("Your files: not checked.") && !live.contains("Imported:") && !live.contains(LEGACY_V1_LABEL));
}

/// v2 copy: an imported v2 run is framed the same way and shows the fixed
/// attestation text, never a legacy label.
#[test]
fn imported_render_is_framed_v2() {
    let v = full_view();
    let doc: RunDoc2 = serde_json::from_str(&v.json_data).unwrap();
    let imp = View::from_run2(&doc, &[], v.json_data.clone(), None, true);
    let html = page(&imp);
    assert!(html.contains("Imported: not measured on this PC; values unverified"));
    assert!(html.contains("Claimed verdict"));
    assert!(html.contains("self-reported, unverified"));
    assert!(!html.contains(LEGACY_V1_LABEL));
    assert!(!html.to_lowercase().contains("your files"));
    // A v2 document read through the v1 reader keeps the legacy label.
    let legacy = RunDoc2::from_legacy_v1(full_v1_doc());
    let html = page(&View::from_run2(&legacy, &[], serde_json::to_string(&legacy).unwrap(), None, true));
    assert!(html.contains(LEGACY_V1_LABEL));
}
