// SPDX-License-Identifier: GPL-3.0-or-later
//! Canonical JSON (R12 §7.1 rule 2): sorted keys, floats with exactly 3
//! decimals, integers as integers, UTF-8, no whitespace, LF at the end. It
//! is a hash input built in memory only and is never written to disk or
//! printed (SECV13-12).

use serde_json::Value;

/// Canonical bytes of `v`.
pub fn to_bytes(v: &Value) -> Vec<u8> {
    let mut s = String::new();
    write(v, &mut s);
    s.push('\n');
    s.into_bytes()
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else {
                out.push_str(&format!("{:.3}", n.as_f64().unwrap_or(0.0)));
            }
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).expect("string")),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(x, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("key"));
                out.push(':');
                write(&o[k], out);
            }
            out.push('}');
        }
    }
}
