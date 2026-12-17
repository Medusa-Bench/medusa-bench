// SPDX-License-Identifier: GPL-3.0-or-later
//! SECV17-7 second line of defence for the bundle: a scan for device
//! identifier shapes and file paths over every staged file and the preview,
//! next to the privacy needle self-test. mbench never reads any of these
//! (detect's shareable part, the pins and the meter series hold none), so a
//! hit means one was typed into a free token field of the run; the bundle is
//! then refused (`SUBMIT_DEVICE_ID`, exit 4, nothing written).
//!
//! Shapes (case-insensitive, over the raw text and every decoded JSON string
//! value): a GUID/UUID (`8-4-4-4-12` hex, also NVIDIA's `GPU-…` form), a MAC
//! address (six hex octets joined by `:` or `-`), PCI hardware-id parts
//! (`VEN_xxxx`, `DEV_xxxx`, `SUBSYS_xxxxxxxx`), an adapter LUID printed as
//! `0xhhhhhhhh:0xhhhhhhhh`, and a drive path (`X:\` or `X:/`).
//! A free-form serial number has no shape and is not detectable here; it can
//! only enter a run by hand-editing a token field (stated limitation).

use regex::Regex;
use std::sync::OnceLock;

/// The five shapes (lowercase text). Shared by the scan and by [`redact`].
const SHAPES: [&str; 5] = [
    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
    r"(?:[0-9a-f]{2}:){5}[0-9a-f]{2}|(?:[0-9a-f]{2}-){5}[0-9a-f]{2}",
    r"ven_[0-9a-f]{4}|dev_[0-9a-f]{4}|subsys_[0-9a-f]{8}",
    r"0x[0-9a-f]{8}:0x[0-9a-f]{8}",
    r"(?:^|[^a-z0-9])[a-z]:[\\/]",
];

/// A whole path starting at a drive letter (plain or JSON-escaped).
const PATH: &str = r#"(?i)[a-z]:[\\/][^\s"',;)\]}>|*?<]*"#;

fn patterns() -> &'static [Regex; 5] {
    static P: OnceLock<[Regex; 5]> = OnceLock::new();
    P.get_or_init(|| SHAPES.map(|s| Regex::new(s).unwrap()))
}

/// Replace every drive path with `<path>` and every GUID, MAC, PCI id and LUID
/// with `<id>` (case-insensitive). Returns the text and the replacement count.
/// The bug bundle redacts with this, then re-checks with [`has_device_id`].
pub fn redact(text: &str) -> (String, usize) {
    static R: OnceLock<(Regex, [Regex; 4])> = OnceLock::new();
    let (path, ids) = R.get_or_init(|| (Regex::new(PATH).unwrap(), [0, 1, 2, 3].map(|i| Regex::new(&format!("(?i){}", SHAPES[i])).unwrap())));
    let mut n = 0;
    let mut t = text.to_string();
    let m = path.find_iter(&t).count();
    if m > 0 {
        n += m;
        t = path.replace_all(&t, "<path>").into_owned();
    }
    for r in ids {
        let m = r.find_iter(&t).count();
        if m > 0 {
            n += m;
            t = r.replace_all(&t, "<id>").into_owned();
        }
    }
    (t, n)
}

fn hit(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    patterns().iter().any(|r| r.is_match(&t))
}

fn strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        serde_json::Value::Object(o) => {
            for (k, x) in o {
                out.push(k.clone());
                strings(x, out);
            }
        }
        _ => {}
    }
}

/// True when `bytes` (raw, or any decoded JSON string) holds a device
/// identifier shape or a path.
pub fn has_device_id(bytes: &[u8]) -> bool {
    if hit(&String::from_utf8_lossy(bytes)) {
        return true;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return false };
    let mut s = Vec::new();
    strings(&v, &mut s);
    s.iter().any(|x| hit(x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_removes_every_shape() {
        let src = r#"{"p":"C:\\Users\\bob\\x.log","q":"d:/games/a b","g":"3F2504E0-4F89-11D3-9A0C-0305E82C3301","m":"00:1A:2B:3C:4D:5E","pci":"PCI\\VEN_1002&DEV_7550","l":"0x00000000:0x0000D3A2"} at E:\\x\\y.txt end"#;
        let (r, n) = redact(src);
        assert!(n >= 6, "{n}: {r}");
        assert!(!has_device_id(r.as_bytes()), "{r}");
        assert!(serde_json::from_str::<serde_json::Value>(r.split(" at ").next().unwrap()).is_ok(), "{r}");
        assert_eq!(redact("AMD Radeon RX 9070 32.0.21025.1024").1, 0);
    }

    #[test]
    fn shapes() {
        for bad in [
            "{3F2504E0-4F89-11D3-9A0C-0305E82C3301}",
            "GPU-8f3a2b1c-4d5e-6f70-8192-a3b4c5d6e7f8",
            "00-1A-2B-3C-4D-5E",
            "00:1a:2b:3c:4d:5e",
            "PCI\\VEN_1002&DEV_7550",
            "SUBSYS_E4111DA2",
            "0x00000000:0x0000D3A2",
            "C:\\Users\\x",
            "d:/games",
            r#"{"a":"C:\\x"}"#,
        ] {
            assert!(has_device_id(bad.as_bytes()), "{bad}");
        }
        for ok in [
            "2026-12-09",
            "32.0.21025.1024",
            "v1.3.1-amd-rc.1",
            "e95020b2e95020b2e95020b2e95020b2e95020b2e95020b2e95020b2e95020b2",
            "AMD Radeon RX 9070",
            "Intel(R) Core(TM) i7-8700K CPU at 3.70GHz",
            "attestation: self-reported, unverified",
            "mbench-run/2",
        ] {
            assert!(!has_device_id(ok.as_bytes()), "{ok}");
        }
    }
}
