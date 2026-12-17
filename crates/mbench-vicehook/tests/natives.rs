// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-7 (PLAN-S6 §5.1): the committed native subset equals the pinned
//! `src/native_table.inc`. Needs `MBENCH_VICEHOOK_SRC` (the kept S6-0
//! checkout, `C:\lbench-build\src1\vicehook` per R1-8; the verifier sets
//! it) and skips without it; the skip path and the comparison's negative
//! probes run always.
//!
//! The file is identified twice: by its git blob id (SHA-1 over
//! `blob <len>\0<bytes>`, computed below because no SHA-1 crate may be added,
//! §9 item 4; checked against known answers) and by its SHA-256 from the
//! S6-0 build record (the `sha2` crate).

use mbench_vicehook::natives::{NativeRow, NATIVES, NATIVE_TABLE_SHA256};
use mbench_vicehook::pin::{hex, NATIVE_TABLE_BLOB};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Plain SHA-1 (FIPS 180-4), for git object ids only.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, wi) in w.iter_mut().take(16).enumerate() {
            *wi = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

fn git_blob_id(data: &[u8]) -> String {
    let mut v = format!("blob {}\0", data.len()).into_bytes();
    v.extend_from_slice(data);
    hex(&sha1(&v))
}

#[test]
fn sha1_known_answers() {
    assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(hex(&sha1(&[b'a'; 1_000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    // `git hash-object` of "hello\n".
    assert_eq!(git_blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
}

/// Every committed row equals the table's row for that name (exactly one).
fn rows_match(table: &str, rows: &[NativeRow]) -> Result<(), String> {
    for r in rows {
        let key = format!(", \"{}\", ", r.name);
        let hits: Vec<&str> = table.lines().filter(|l| l.starts_with("{0x") && l.contains(&key)).collect();
        match hits.as_slice() {
            [one] if *one == r.table_line() => {}
            [one] => return Err(format!("{}: table row differs: {one}", r.name)),
            _ => return Err(format!("{}: {} table rows", r.name, hits.len())),
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Skipped,
    Matched,
}

fn pinned_table_check(src: Option<&Path>) -> Result<Outcome, String> {
    let Some(src) = src else { return Ok(Outcome::Skipped) };
    let b = std::fs::read(src.join("src").join("native_table.inc")).map_err(|e| format!("read: {e}"))?;
    if git_blob_id(&b) != NATIVE_TABLE_BLOB {
        return Err("git blob id differs from NATIVE_TABLE_BLOB".into());
    }
    if hex(&Sha256::digest(&b)) != NATIVE_TABLE_SHA256 {
        return Err("SHA-256 differs from the S6-0 build record".into());
    }
    let text = std::str::from_utf8(&b).map_err(|_| "not UTF-8".to_string())?;
    rows_match(text, NATIVES)?;
    Ok(Outcome::Matched)
}

fn src_env() -> Option<PathBuf> {
    std::env::var_os("MBENCH_VICEHOOK_SRC").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// S6-7.
#[test]
fn natives_match_pinned_table() {
    let src = src_env();
    let r = pinned_table_check(src.as_deref());
    match src {
        None => {
            assert_eq!(r, Ok(Outcome::Skipped));
            eprintln!("skipped: MBENCH_VICEHOOK_SRC unset");
        }
        Some(_) => assert_eq!(r, Ok(Outcome::Matched)),
    }
}

/// S6-7 skip path and negative probes (always run).
#[test]
fn natives_check_skip_path_and_probes() {
    assert_eq!(pinned_table_check(None), Ok(Outcome::Skipped));
    let synthetic: String = std::iter::once("// header".to_string()).chain(NATIVES.iter().map(|r| r.table_line())).collect::<Vec<_>>().join("\n");
    assert_eq!(rows_match(&synthetic, NATIVES), Ok(()));
    // A changed param string, a missing row and a duplicated row each fail.
    let changed = synthetic.replace("\"SET_CLOCK_TIME\", \"iiib\"", "\"SET_CLOCK_TIME\", \"iii\"");
    assert!(rows_match(&changed, NATIVES).is_err());
    let missing: String = synthetic.lines().filter(|l| !l.contains("\"GET_FRAME_COUNT\"")).collect::<Vec<_>>().join("\n");
    assert!(rows_match(&missing, NATIVES).is_err());
    let dup = format!("{synthetic}\n{}", NATIVES[0].table_line());
    assert!(rows_match(&dup, NATIVES).is_err());
    // A row that is not in the table at all (a CALL-style addition) fails.
    let extra = [NativeRow { id: 1, name: "CALL", params: "", ret: "", confidence: "corroborated" }];
    assert!(rows_match(&synthetic, &extra).is_err());
    // A wrong source folder is an error, not a skip.
    assert!(pinned_table_check(Some(Path::new("C:\\nonexistent-lbench-src"))).is_err());
}
