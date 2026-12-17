// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 acceptance 10: share code round trip and every decode-side rejection,
//! plus a 10,000-input fuzz run with no panic.
//!
//! V1-7a (PV17a-2): every LB1 test is kept as a legacy test (the round trip
//! now runs on the committed golden LB1 codes, A1), and each has an LB2 copy.
//! SECV17-3/-5/-10/-13: version mismatch, duplicate scenes, dangling
//! comparisons, short or upper-case hashes, `ram_mb` and a raised attestation
//! are refused.

mod common;
use common::*;
use mbench_report::b64;
use mbench_report::run::{Arm, RunDoc};
use mbench_report::share::{decode, encode, encode_v1, from_run2, from_run_v1, inflate_capped, Decoded, ShareDoc, ShareDoc2, ShareErr, MAX_CODE};
use mbench_report::run::FgConf;

fn sample_doc() -> RunDoc {
    let rows = [(50.0, Arm::A, 1), (51.5, Arm::B, 1), (52.0, Arm::B, 1), (50.5, Arm::A, 1), (49.5, Arm::A, 2), (51.0, Arm::B, 2), (51.5, Arm::B, 2), (50.0, Arm::A, 2)];
    let ls = rows.iter().enumerate().map(|(i, (f, a, b))| launch(&format!("l{i}"), *a, *b, doc(*f), FgConf::Off, false)).collect();
    let mut i = input(ls);
    i.setup = Some(setup());
    eval(&i).doc
}

/// A legacy `mbench-share/1` document (LB1 tests only).
fn sample() -> ShareDoc {
    from_run_v1(&sample_doc())
}

/// The `mbench-share/2` document a new run writes.
fn sample2() -> ShareDoc2 {
    from_run2(&local2(&sample_doc()), false)
}

fn v1(code: &str) -> Result<(ShareDoc, mbench_report::share::ShareCode), ShareErr> {
    match decode(code)? {
        Decoded::Legacy(d, c) => Ok((d, c)),
        Decoded::V2(..) => panic!("an LB2 code decoded as v2 where LB1 was expected"),
    }
}

fn v2(code: &str) -> Result<(ShareDoc2, mbench_report::share::ShareCode), ShareErr> {
    match decode(code)? {
        Decoded::V2(d, c) => Ok((d, c)),
        Decoded::Legacy(..) => panic!("an LB1 code decoded as legacy where LB2 was expected"),
    }
}

/// Encode arbitrary JSON bytes as a code (bypassing the typed encoder).
fn code_of_json(json: &[u8]) -> String {
    format!("LB1.{}", b64::encode_url(&miniz_oxide::deflate::compress_to_vec(json, 9)))
}

/// The code plus `A`s until the base64 body length is 1 mod 4 (never canonical).
fn tail_mod_4_is_1(g: &str) -> String {
    let mut s = format!("{g}A");
    while (s.len() - 4) % 4 != 1 {
        s.push('A');
    }
    s
}

fn code_of_deflate(z: &[u8]) -> String {
    format!("LB1.{}", b64::encode_url(z))
}

fn code2_of_json(json: &[u8]) -> String {
    format!("LB2.{}", b64::encode_url(&miniz_oxide::deflate::compress_to_vec(json, 9)))
}

fn code2_of_deflate(z: &[u8]) -> String {
    format!("LB2.{}", b64::encode_url(z))
}

/// Kept as the LB1 decode and byte-exact re-encode test on the committed
/// golden LB1 codes (SECV17-3 A1): each decodes as legacy, re-encodes to the
/// same bytes, and equals the LB1 encoding of its committed v1 run document.
#[test]
fn round_trip_and_alphabet() {
    for name in V1_GOLDENS {
        let code = String::from_utf8(golden(&format!("v1-run-{name}.lb1.txt"))).unwrap();
        assert!(code.starts_with("LB1."), "{name}");
        assert!(code[4..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert!(code.len() <= MAX_CODE);
        let (back, again) = v1(&code).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(again.as_str(), code, "{name}: decode -> encode is byte-exact");
        assert_eq!(encode_v1(&back).unwrap().as_str(), code, "{name}");
        let run: RunDoc = serde_json::from_slice(&golden(&format!("v1-run-{name}.json"))).unwrap();
        // R3: the committed codes are old (`lbench-share/1`) and stay readable; a new encode of the same
        // run differs from them only in the schema id (`mbench-share/1`).
        assert_eq!(back.schema.as_str(), "lbench-share/1", "{name}");
        let (new_back, _) = v1(encode_v1(&from_run_v1(&run)).unwrap().as_str()).unwrap();
        assert_eq!(new_back.schema.as_str(), "mbench-share/1", "{name}");
        let mut same = new_back.clone();
        same.schema = back.schema.clone();
        assert_eq!(same, back, "{name}: nothing but the schema id differs");
    }
    // The in-memory LB1 round trip still holds.
    let d = sample();
    let c = encode_v1(&d).unwrap();
    let (back, again) = v1(c.as_str()).unwrap();
    assert_eq!((back, again), (d, c));
}

/// LB2 copy: `encode` (every new write) emits `LB2.`; the round trip holds.
#[test]
fn round_trip_and_alphabet_lb2() {
    let d = sample2();
    let c = encode(&d).unwrap();
    assert!(c.as_str().starts_with("LB2."));
    assert!(c.as_str()[4..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    assert!(c.as_str().len() <= MAX_CODE);
    let (back, again) = v2(c.as_str()).unwrap();
    assert_eq!(back, d);
    assert_eq!(again, c);
}

#[test]
fn rejections_are_typed() {
    let good = encode_v1(&sample()).unwrap();
    let g = good.as_str();
    let json = serde_json::to_vec(&sample()).unwrap();
    let cases: Vec<(&str, String, ShareErr)> = vec![
        // SECV17-3: an LB1 body under `LB2.` (was BadPrefix before V1-7a).
        ("wrong prefix", g.replacen("LB1.", "LB2.", 1), ShareErr::VersionMismatch),
        ("lower-case prefix", g.replacen("LB1.", "lb1.", 1), ShareErr::BadPrefix),
        ("lower-case lb2 prefix", g.replacen("LB1.", "lb2.", 1), ShareErr::BadPrefix),
        ("LB3 prefix", g.replacen("LB1.", "LB3.", 1), ShareErr::BadPrefix),
        ("plus", format!("{g}+"), ShareErr::BadAlphabet),
        ("slash", format!("{}/{}", &g[..10], &g[10..]), ShareErr::BadAlphabet),
        ("equals", format!("{g}="), ShareErr::BadAlphabet),
        ("4097 chars", format!("LB1.{}", "A".repeat(4093)), ShareErr::TooLong),
        ("bomb", code_of_deflate(&miniz_oxide::deflate::compress_to_vec(&vec![b' '; 70 * 1024], 9)), ShareErr::InflateTooLarge),
        ("truncated deflate", code_of_deflate(&miniz_oxide::deflate::compress_to_vec(&json, 9)[..20]), ShareErr::InflateCorrupt),
        (
            "trailing bytes",
            {
                let mut z = miniz_oxide::deflate::compress_to_vec(&json, 9);
                z.extend_from_slice(b"junk");
                code_of_deflate(&z)
            },
            ShareErr::TrailingBytes,
        ),
        ("depth 9", code_of_json(br#"{"a":[[[[[[[[1]]]]]]]]}"#), ShareErr::TooDeep),
        ("unknown field", code_of_json(&String::from_utf8(json.clone()).unwrap().replacen("{\"schema\"", "{\"x\":1,\"schema\"", 1).into_bytes()), ShareErr::Json),
        ("1e309", code_of_json(&String::from_utf8(json.clone()).unwrap().replacen("\"gm\":", "\"gm\":1e309,\"_\":", 1).into_bytes()), ShareErr::Json),
        ("NaN", code_of_json(&String::from_utf8(json.clone()).unwrap().replacen("\"gm\":", "\"gm\":NaN,\"_\":", 1).into_bytes()), ShareErr::Json),
        ("non-canonical tail (len mod 4 = 1)", tail_mod_4_is_1(g), ShareErr::NonCanonical),
        ("different compressor (level 1)", format!("LB1.{}", b64::encode_url(&miniz_oxide::deflate::compress_to_vec(&json, 1))), ShareErr::NotReproducible),
    ];
    for (what, code, want) in cases {
        let got = decode(&code).err();
        assert_eq!(got, Some(want), "{what}");
    }
    // Non-zero pad bits: find a sample whose base64 body length is not a
    // multiple of 4, then set the lowest (unused) bit of its last character.
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut d = sample();
    let mut code = good.as_str().to_string();
    for fr in 0..64u32 {
        if !(code.len() - 4).is_multiple_of(4) {
            break;
        }
        d.setup.frame_rate = Some(fr);
        code = encode_v1(&d).unwrap().as_str().to_string();
    }
    assert_ne!((code.len() - 4) % 4, 0);
    let last = ALPHA.iter().position(|&c| c == *code.as_bytes().last().unwrap()).unwrap();
    let flipped = format!("{}{}", &code[..code.len() - 1], ALPHA[last | 1] as char);
    assert_ne!(flipped, code, "the pad bits of a canonical code are zero");
    assert_eq!(decode(&flipped).err(), Some(ShareErr::NonCanonical));
}

/// LB2 copy of the table, plus an `LB1.` prefix over an LB2 body.
#[test]
fn rejections_are_typed_lb2() {
    let good = encode(&sample2()).unwrap();
    let g = good.as_str();
    let json = serde_json::to_vec(&sample2()).unwrap();
    let js = String::from_utf8(json.clone()).unwrap();
    let cases: Vec<(&str, String, ShareErr)> = vec![
        ("LB1 prefix over an LB2 body", g.replacen("LB2.", "LB1.", 1), ShareErr::VersionMismatch),
        ("lower-case prefix", g.replacen("LB2.", "lb2.", 1), ShareErr::BadPrefix),
        ("lb1 prefix", g.replacen("LB2.", "lb1.", 1), ShareErr::BadPrefix),
        ("LB3 prefix", g.replacen("LB2.", "LB3.", 1), ShareErr::BadPrefix),
        ("plus", format!("{g}+"), ShareErr::BadAlphabet),
        ("slash", format!("{}/{}", &g[..10], &g[10..]), ShareErr::BadAlphabet),
        ("equals", format!("{g}="), ShareErr::BadAlphabet),
        ("4097 chars", format!("LB2.{}", "A".repeat(4093)), ShareErr::TooLong),
        ("bomb", code2_of_deflate(&miniz_oxide::deflate::compress_to_vec(&vec![b' '; 70 * 1024], 9)), ShareErr::InflateTooLarge),
        ("truncated deflate", code2_of_deflate(&miniz_oxide::deflate::compress_to_vec(&json, 9)[..20]), ShareErr::InflateCorrupt),
        (
            "trailing bytes",
            {
                let mut z = miniz_oxide::deflate::compress_to_vec(&json, 9);
                z.extend_from_slice(b"junk");
                code2_of_deflate(&z)
            },
            ShareErr::TrailingBytes,
        ),
        ("depth 9", code2_of_json(br#"{"a":[[[[[[[[1]]]]]]]]}"#), ShareErr::TooDeep),
        ("inner schema mbench-share/1", code2_of_json(js.replacen("mbench-share/2", "mbench-share/1", 1).as_bytes()), ShareErr::VersionMismatch),
        ("unknown field", code2_of_json(js.replacen("{\"schema\"", "{\"x\":1,\"schema\"", 1).as_bytes()), ShareErr::Json),
        ("ram_mb (SECV17-10)", code2_of_json(js.replacen("\"ram_gb\":", "\"ram_mb\":32684,\"ram_gb\":", 1).as_bytes()), ShareErr::Json),
        ("attestation verified (SECV17-13)", code2_of_json(js.replacen("self-reported-unverified", "verified", 1).as_bytes()), ShareErr::Json),
        ("1e309", code2_of_json(js.replacen("\"gm\":", "\"gm\":1e309,\"_\":", 1).as_bytes()), ShareErr::Json),
        ("NaN", code2_of_json(js.replacen("\"gm\":", "\"gm\":NaN,\"_\":", 1).as_bytes()), ShareErr::Json),
        ("non-canonical tail (len mod 4 = 1)", tail_mod_4_is_1(g), ShareErr::NonCanonical),
        ("different compressor (level 1)", format!("LB2.{}", b64::encode_url(&miniz_oxide::deflate::compress_to_vec(&json, 1))), ShareErr::NotReproducible),
    ];
    for (what, code, want) in cases {
        assert_eq!(decode(&code).err(), Some(want), "{what}");
    }
    // SECV17-5: a 4-hex, a 63-hex and an upper-case hash are refused at parse.
    let h = "e".repeat(64);
    assert!(js.contains(&h));
    for bad in ["eeee".to_string(), "e".repeat(63), "E".repeat(64)] {
        assert_eq!(decode(&code2_of_json(js.replacen(&h, &bad, 1).as_bytes())).err(), Some(ShareErr::Json), "{bad}");
    }
}

/// Semantic rejections (SEC-F7): out-of-range rfps, a 65-scene array, and a
/// verdict that is not the ladder of its reasons.
#[test]
fn semantic_rejections() {
    let base = serde_json::to_value(sample()).unwrap();
    let enc = |v: &serde_json::Value| code_of_json(&serde_json::to_vec(v).unwrap());
    for bad in [-1.0, 1e308, 0.0] {
        let mut v = base.clone();
        v["scenes"][0]["rfps"][0]["gm"] = serde_json::json!(bad);
        v["scenes"][0]["rfps"][0].as_object_mut().unwrap().remove("ci95");
        assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "rfps {bad}");
    }
    let mut v = base.clone();
    let sc = v["scenes"][0].clone();
    v["scenes"] = serde_json::Value::Array((0..65).map(|i| {
        let mut s = sc.clone();
        s["sid"] = serde_json::json!(format!("s{i}"));
        s
    }).collect());
    let r = decode(&enc(&v)).err();
    assert!(matches!(r, Some(ShareErr::Invalid) | Some(ShareErr::TooLong)), "65 scenes: {r:?}");
    // The same check without the length limit: validate() alone.
    let d: ShareDoc = serde_json::from_value(v).unwrap();
    assert_eq!(d.validate(), Err(ShareErr::Invalid));
    // CERTIFIED together with DEVICE_REMOVED.
    let mut v = base.clone();
    v["verdict"] = serde_json::json!("CERTIFIED");
    v["reasons"] = serde_json::json!([{"sev": "H", "code": "DEVICE_REMOVED"}]);
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid));
    // A severity the code does not allow.
    let mut v = base.clone();
    v["reasons"] = serde_json::json!([{"sev": "I", "code": "DEVICE_REMOVED"}]);
    v["verdict"] = serde_json::json!("CERTIFIED");
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid));
}

/// LB2 copy, plus SECV17-3: duplicate scene ids, a dangling comparison, a
/// coarse size that is not a bucket edge and an inconsistent evidence flag
/// are refused.
#[test]
fn semantic_rejections_lb2() {
    let base = serde_json::to_value(sample2()).unwrap();
    let enc = |v: &serde_json::Value| code2_of_json(&serde_json::to_vec(v).unwrap());
    serde_json::from_value::<ShareDoc2>(base.clone()).unwrap().validate().unwrap();
    for bad in [-1.0, 1e308, 0.0] {
        let mut v = base.clone();
        v["scenes"][0]["rfps"][0]["gm"] = serde_json::json!(bad);
        v["scenes"][0]["rfps"][0].as_object_mut().unwrap().remove("ci95");
        assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "rfps {bad}");
    }
    let mut v = base.clone();
    let sc = v["scenes"][0].clone();
    v["scenes"] = serde_json::Value::Array((0..65).map(|i| {
        let mut s = sc.clone();
        s["sid"] = serde_json::json!(format!("s{i}"));
        s
    }).collect());
    let d: ShareDoc2 = serde_json::from_value(v).unwrap();
    assert_eq!(d.validate(), Err(ShareErr::Invalid));
    let mut v = base.clone();
    v["verdict"] = serde_json::json!("CERTIFIED");
    v["reasons"] = serde_json::json!([{"sev": "H", "code": "DEVICE_REMOVED"}]);
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid));
    // Duplicate scene ids.
    let mut v = base.clone();
    let sc = v["scenes"][0].clone();
    v["scenes"].as_array_mut().unwrap().push(sc);
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "duplicate scene id");
    // A comparison naming no scene.
    let mut v = base.clone();
    assert!(!v["comparisons"].as_array().unwrap().is_empty());
    v["comparisons"][0]["scene"] = serde_json::json!("nowhere");
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "dangling comparison");
    // A coarse size that is not a bucket edge; exact sizes in a share code.
    let mut v = base.clone();
    v["setup"]["ram_gb"] = serde_json::json!({"present": 31});
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "31 GB is no bucket");
    let mut v = base.clone();
    v["setup"]["hardware_detail"] = serde_json::json!("exact");
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "exact sizes");
    // Evidence presence must match the evidence hash.
    let mut v = base.clone();
    v["evidence_sha256"] = serde_json::json!("absent");
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "evidence flag");
    // A legacy key cannot carry local-only fields.
    let mut v = base.clone();
    v["key"]["origin"] = serde_json::json!("legacy-v1");
    assert_eq!(decode(&enc(&v)).err(), Some(ShareErr::Invalid), "legacy shape");
}

/// SECV17-10: an odd RAM/VRAM size travels only as its bucket.
#[test]
fn lb2_carries_only_buckets() {
    let mut d = local2(&sample_doc());
    if let mbench_core::run2::Opt::Present(m) = &mut d.machine {
        m.ram_mb = Some(13_000);
        m.gpu.as_mut().unwrap().dedicated_vram_mb = 11_111;
    }
    let s = from_run2(&d, false);
    let j = serde_json::to_string(&s).unwrap();
    assert!(j.contains("\"ram_gb\":{\"present\":12}") && j.contains("\"vram_gb\":{\"present\":8}"), "{j}");
    assert!(!j.contains("13000") && !j.contains("11111") && !j.contains("_mb"));
    let c = encode(&s).unwrap();
    assert!(v2(c.as_str()).is_ok());
}

/// Injection payloads in any string field of the share JSON are rejected.
#[test]
fn hostile_strings_rejected() {
    let base = serde_json::to_value(sample()).unwrap();
    let mut paths = Vec::new();
    string_leaves(&base, &mut vec![], &mut paths);
    assert!(paths.len() > 10);
    for p in &paths {
        for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "</script>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)"] {
            let mut v = base.clone();
            *at(&mut v, p) = serde_json::json!(bad);
            let r = decode(&code_of_json(&serde_json::to_vec(&v).unwrap()));
            assert!(r.is_err(), "{p:?} accepted {bad:?}");
        }
    }
}

/// LB2 copy.
#[test]
fn hostile_strings_rejected_lb2() {
    let base = serde_json::to_value(sample2()).unwrap();
    let mut paths = Vec::new();
    string_leaves(&base, &mut vec![], &mut paths);
    assert!(paths.len() > 20);
    for p in &paths {
        for bad in ["<script>alert(1)</script>", "\"><img src=x onerror=alert(1)>", "</script>", "a\u{2028}b", "a\u{202e}b", "javascript:alert(1)", "C:\\Users\\a"] {
            let mut v = base.clone();
            *at(&mut v, p) = serde_json::json!(bad);
            let r = decode(&code2_of_json(&serde_json::to_vec(&v).unwrap()));
            assert!(r.is_err(), "{p:?} accepted {bad:?}");
            // Refused by the typed parse or the validation, not only by the
            // reproducibility check.
            assert!(serde_json::from_value::<ShareDoc2>(v).ok().filter(|d| d.validate().is_ok()).is_none(), "{p:?} parsed {bad:?}");
        }
    }
}

pub fn string_leaves(v: &serde_json::Value, cur: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        serde_json::Value::String(_) => out.push(cur.clone()),
        serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| {
            cur.push(i.to_string());
            string_leaves(x, cur, out);
            cur.pop();
        }),
        serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| {
            cur.push(k.clone());
            string_leaves(x, cur, out);
            cur.pop();
        }),
        _ => {}
    }
}

pub fn at<'a>(v: &'a mut serde_json::Value, p: &[String]) -> &'a mut serde_json::Value {
    p.iter().fold(v, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] })
}

#[test]
fn inflate_cap_is_exact() {
    let z = miniz_oxide::deflate::compress_to_vec(&vec![7u8; 64 * 1024], 9);
    assert_eq!(inflate_capped(&z, 64 * 1024).unwrap().len(), 64 * 1024);
    let z = miniz_oxide::deflate::compress_to_vec(&vec![7u8; 64 * 1024 + 1], 9);
    assert_eq!(inflate_capped(&z, 64 * 1024).err(), Some(ShareErr::InflateTooLarge));
}

/// LB2 copy of the exact inflate cap (the cap is shared).
#[test]
fn inflate_cap_is_exact_lb2() {
    let z = miniz_oxide::deflate::compress_to_vec(&vec![7u8; 64 * 1024 + 1], 9);
    assert_eq!(decode(&code2_of_deflate(&z)).err(), Some(ShareErr::InflateTooLarge));
    let z = miniz_oxide::deflate::compress_to_vec(&vec![b' '; 64 * 1024], 9);
    assert_eq!(decode(&code2_of_deflate(&z)).err(), Some(ShareErr::Json));
}

/// 10,000 random inputs: decode never panics.
#[test]
fn fuzz_no_panic() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let good = encode_v1(&sample()).unwrap();
    for i in 0..10_000 {
        let len = (next() % 600) as usize;
        let s: String = if i % 3 == 0 {
            // Mutate a valid code: random byte flips inside the alphabet.
            let mut b = good.as_str().as_bytes().to_vec();
            for _ in 0..(1 + next() % 4) {
                let k = 4 + (next() as usize) % (b.len() - 4);
                b[k] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[(next() % 64) as usize];
            }
            String::from_utf8(b).unwrap()
        } else if i % 3 == 1 {
            let body: String = (0..len).map(|_| b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[(next() % 64) as usize] as char).collect();
            format!("LB1.{body}")
        } else {
            let bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let _ = std::panic::catch_unwind(|| decode(&s)).expect("decode panicked");
    }
}

/// LB2 copy: 10,000 random inputs around a valid LB2 code.
#[test]
fn fuzz_no_panic_lb2() {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let good = encode(&sample2()).unwrap();
    for i in 0..10_000 {
        let len = (next() % 600) as usize;
        let s: String = if i % 2 == 0 {
            let mut b = good.as_str().as_bytes().to_vec();
            for _ in 0..(1 + next() % 4) {
                let k = 4 + (next() as usize) % (b.len() - 4);
                b[k] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[(next() % 64) as usize];
            }
            String::from_utf8(b).unwrap()
        } else {
            let body: String = (0..len).map(|_| b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"[(next() % 64) as usize] as char).collect();
            format!("LB2.{body}")
        };
        let _ = std::panic::catch_unwind(|| decode(&s)).expect("decode panicked");
    }
}
