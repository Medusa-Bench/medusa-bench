// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed HTML builder (SEC-F5, SEC-F6). Data enters a page only as
//! [`Node::Text`] (always entity-escaped) or a number ([`Node::Num`],
//! formatted by Rust from a [`Finite`]). Tag and attribute names are
//! `&'static str`; attribute values are static strings, numbers, SVG point
//! lists, or the alphabet-checked share code as a `#LB2.` (or, for a legacy
//! import, `#LB1.`) fragment with the same character set. There is
//! no way to put data into `id`, `class`, `style`, `on*` or a URL.
//!
//! The page ships no executable script: the CSP is `default-src 'none'` with
//! a hash for the one `<style>` block, and the only `<script>` is a
//! `type="application/json"` data block, escaped for that context.

use crate::b64;
use crate::share::ShareCode;
use mbench_stats::Finite;
use sha2::{Digest, Sha256};

/// The single stylesheet. No `<`, no `//`, no `url(`.
pub const CSS: &str = "body{font-family:system-ui,sans-serif;margin:2em;max-width:60em;color:#1d1d1f;background:#fff}\
h1{font-size:1.6em}h2{font-size:1.2em;margin-top:1.6em}\
table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:.3em .6em;text-align:left}\
.banner{padding:.6em 1em;border-radius:.3em;font-weight:600}\
.imported{background:#fff3cd;border:1px solid #c9a227}\
.v-invalid{background:#f8d7da}.v-inconclusive{background:#fde2c4}.v-partial{background:#e2ecf8}.v-certified{background:#d4edda}\
.greyed{color:#8a8a8a}.muted{color:#5f5f5f}\
.bar-a{fill:#4a78c2}.bar-b{fill:#d0813c}.whisker{stroke:#1d1d1f;stroke-width:2}\
.axis{stroke:#888;stroke-width:1}.line-a{fill:none;stroke:#4a78c2;stroke-width:1}.line-b{fill:none;stroke:#d0813c;stroke-width:1}\
.label{font-size:12px;fill:#1d1d1f}\
code{word-break:break-all;font-size:.85em}";

/// An attribute value.
#[derive(Debug, Clone)]
pub enum Attr {
    Static(&'static str),
    Num(Finite, usize),
    Points(Vec<(Finite, Finite)>),
    /// `href="#LB2.…"` (or `#LB1.…` for a legacy import): the only
    /// data-bearing href.
    Share(ShareCode),
}

#[derive(Debug, Clone)]
pub enum Node {
    El(&'static str, Vec<(&'static str, Attr)>, Vec<Node>),
    Text(String),
    Num(Finite, usize),
}

pub fn el(tag: &'static str, attrs: Vec<(&'static str, Attr)>, kids: Vec<Node>) -> Node {
    Node::El(tag, attrs, kids)
}

pub fn text(s: impl Into<String>) -> Node {
    Node::Text(s.into())
}

/// A number with `d` decimals; non-finite values cannot reach here.
pub fn num(v: Finite, d: usize) -> Node {
    Node::Num(v, d)
}

/// `& < > " '` → entities.
pub fn escape_html(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// JSON text for a `<script type="application/json">` block: `<`, `>`, `&`,
/// U+2028 and U+2029 become `\u003c` etc., so the block can never close early.
pub fn escape_json_script(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("\\u003c"),
            '>' => o.push_str("\\u003e"),
            '&' => o.push_str("\\u0026"),
            '\u{2028}' => o.push_str("\\u2028"),
            '\u{2029}' => o.push_str("\\u2029"),
            _ => o.push(c),
        }
    }
    o
}

const VOID: &[&str] = &["meta", "br"];

fn fmt_num(v: Finite, d: usize) -> String {
    format!("{:.*}", d, v.get())
}

fn render(n: &Node, out: &mut String) {
    match n {
        Node::Text(s) => out.push_str(&escape_html(s)),
        Node::Num(v, d) => out.push_str(&fmt_num(*v, *d)),
        Node::El(tag, attrs, kids) => {
            out.push('<');
            out.push_str(tag);
            for (name, v) in attrs {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                match v {
                    Attr::Static(s) => out.push_str(&escape_html(s)),
                    Attr::Num(x, d) => out.push_str(&fmt_num(*x, *d)),
                    Attr::Points(p) => {
                        let s: Vec<String> = p.iter().map(|(x, y)| format!("{},{}", fmt_num(*x, 1), fmt_num(*y, 1))).collect();
                        out.push_str(&s.join(" "));
                    }
                    Attr::Share(c) => {
                        out.push('#');
                        out.push_str(&escape_html(c.as_str()));
                    }
                }
                out.push('"');
            }
            out.push('>');
            if VOID.contains(tag) {
                return;
            }
            for k in kids {
                render(k, out);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }
}

/// The CSP: no script, no network, the one style block by hash.
pub fn csp() -> String {
    let h = b64::encode_std(&Sha256::digest(CSS.as_bytes()));
    format!("default-src 'none'; style-src 'sha256-{h}'; img-src 'none'; base-uri 'none'; form-action 'none'")
}

/// A whole page: the CSP meta first in `<head>`, then the charset, the title,
/// the style block; the body; then the JSON data block (never executed).
pub fn document(body: &[Node], json_data: &str) -> String {
    let mut out = String::from("<!DOCTYPE html>\n<html lang=\"en\"><head><meta http-equiv=\"Content-Security-Policy\" content=\"");
    out.push_str(&csp());
    out.push_str("\"><meta charset=\"utf-8\"><title>Medusa Bench report</title><style>");
    out.push_str(CSS);
    out.push_str("</style></head><body>");
    for n in body {
        render(n, &mut out);
    }
    out.push_str("<script type=\"application/json\" id=\"d\">");
    out.push_str(&escape_json_script(json_data));
    out.push_str("</script></body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_is_inert_text() {
        assert!(!CSS.contains('<') && !CSS.contains("//") && !CSS.contains("url("));
    }

    #[test]
    fn escapes() {
        assert_eq!(escape_html("<a href=\"x\">'&'</a>"), "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;");
        assert_eq!(escape_json_script("</script>\u{2028}&"), "\\u003c/script\\u003e\\u2028\\u0026");
    }
}
