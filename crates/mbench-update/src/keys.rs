// SPDX-License-Identifier: GPL-3.0-or-later
//! The compiled-in update public keys (ECDSA P-256, SubjectPublicKeyInfo PEM)
//! and their parsing. A key id is the first 16 hex digits of the SHA-256 of
//! the key's DER (SubjectPublicKeyInfo) bytes. The private halves never enter
//! this repository; `tools\release\make-update-manifest.ps1` reads one from a
//! file the maintainer names.

/// The main update key (key id `334e6c093ffc49a4`).
pub const MAIN_PEM: &str = "-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAENIeye+yJgYle9LxDlKRWL7zneCpa
IAiUb+Fm3gKiSuI/ceyEmaR9r67Bgm5zPhTUeMsDw1OO/T7a6XWcjpyfaQ==
-----END PUBLIC KEY-----
";

/// The backup update key (key id `54d84af3e6c92634`), kept offline.
pub const BACKUP_PEM: &str = "-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEEv9xngIqMwlWCFLKmrdvNaTCuSXX
+qDEsvVpFlwZdnJg+s5QEC92MdOMwJx+ddsO9sa1j7PNe/qvrEq/l0SO7A==
-----END PUBLIC KEY-----
";

/// The fixed DER prefix of a P-256 SubjectPublicKeyInfo with an uncompressed
/// point: SEQUENCE { SEQUENCE { id-ecPublicKey, prime256v1 }, BIT STRING (66
/// bytes, 0 unused bits) }. Anything else is refused.
const SPKI_P256_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// One ECDSA P-256 public key: the raw X and Y coordinates and its key id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub x: [u8; 32],
    pub y: [u8; 32],
    /// First 16 hex digits of SHA-256(DER SubjectPublicKeyInfo).
    pub id: String,
}

/// Strict standard base64 (RFC 4648 alphabet, `=` padding, length a multiple
/// of 4). Anything else is `None`.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.is_empty() || !b.len().is_multiple_of(4) {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    let chunks = b.len() / 4;
    for (i, q) in b.chunks(4).enumerate() {
        let last = i + 1 == chunks;
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) || q[..4 - pad].contains(&b'=') {
            return None;
        }
        let mut n = 0u32;
        for (k, &c) in q.iter().enumerate() {
            let v = if k >= 4 - pad { 0 } else { val(c)? };
            n = (n << 6) | v;
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        // Non-canonical padding bits (bits that the padding drops must be 0).
        if (pad == 1 && bytes[2] != 0) || (pad == 2 && (bytes[1] != 0 || bytes[2] != 0)) {
            return None;
        }
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

/// Standard base64 with padding (used by the tests and the fixtures).
pub fn base64_encode(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Parse a `PUBLIC KEY` PEM holding exactly a P-256 SubjectPublicKeyInfo with
/// an uncompressed point. Line ends may be LF or CRLF.
pub fn parse_pem(pem: &str) -> Option<PublicKey> {
    if pem.len() > 1024 || !pem.is_ascii() {
        return None;
    }
    let mut lines = pem.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty());
    if lines.next()? != "-----BEGIN PUBLIC KEY-----" {
        return None;
    }
    let mut body = String::new();
    let mut ended = false;
    for l in lines.by_ref() {
        if l == "-----END PUBLIC KEY-----" {
            ended = true;
            break;
        }
        body.push_str(l);
    }
    if !ended || lines.next().is_some() {
        return None;
    }
    from_der(&base64_decode(&body)?)
}

/// A P-256 SubjectPublicKeyInfo DER to a key (strict fixed shape).
pub fn from_der(der: &[u8]) -> Option<PublicKey> {
    if der.len() != SPKI_P256_PREFIX.len() + 65 || der[..SPKI_P256_PREFIX.len()] != SPKI_P256_PREFIX || der[SPKI_P256_PREFIX.len()] != 0x04 {
        return None;
    }
    let p = &der[SPKI_P256_PREFIX.len() + 1..];
    let mut x = [0u8; 32];
    let mut y = [0u8; 32];
    x.copy_from_slice(&p[..32]);
    y.copy_from_slice(&p[32..]);
    let id = crate::hex(&crate::sha256(der)[..8]);
    Some(PublicKey { x, y, id })
}

/// The DER SubjectPublicKeyInfo of raw X/Y coordinates.
pub fn to_der(x: &[u8; 32], y: &[u8; 32]) -> Vec<u8> {
    let mut der = SPKI_P256_PREFIX.to_vec();
    der.push(0x04);
    der.extend_from_slice(x);
    der.extend_from_slice(y);
    der
}

/// The two compiled-in update keys (main first). A key that fails to parse is
/// left out (the tests prove both parse).
pub fn trusted() -> Vec<PublicKey> {
    [MAIN_PEM, BACKUP_PEM].iter().filter_map(|p| parse_pem(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_in_keys_parse_and_have_the_published_key_ids() {
        let k = trusted();
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].id, "334e6c093ffc49a4");
        assert_eq!(k[1].id, "54d84af3e6c92634");
        assert_ne!(k[0].x, k[1].x);
        // Round trip through the DER form keeps the id.
        assert_eq!(from_der(&to_der(&k[0].x, &k[0].y)).unwrap(), k[0]);
    }

    #[test]
    fn pem_parser_refuses_other_shapes() {
        assert!(parse_pem(&MAIN_PEM.replace('\n', "\r\n")).is_some());
        assert!(parse_pem(&MAIN_PEM.replace("PUBLIC KEY", "PRIVATE KEY")).is_none());
        assert!(parse_pem(&MAIN_PEM.replace("MFkw", "MFkx")).is_none());
        assert!(parse_pem(&format!("{MAIN_PEM}{BACKUP_PEM}")).is_none());
        assert!(parse_pem(&MAIN_PEM.replace("-----END PUBLIC KEY-----\n", "")).is_none());
        assert!(parse_pem("").is_none());
        // A compressed point (0x02 prefix) is refused.
        let k = trusted().remove(0);
        let mut der = to_der(&k.x, &k.y);
        der[26] = 0x02;
        assert!(from_der(&der).is_none());
        assert!(from_der(&der[..90]).is_none());
    }

    #[test]
    fn base64_is_strict_and_round_trips() {
        for n in 0..70usize {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            if n == 0 {
                assert!(base64_decode(&base64_encode(&b)).is_none());
                continue;
            }
            assert_eq!(base64_decode(&base64_encode(&b)).unwrap(), b, "{n}");
        }
        assert!(base64_decode("QQ").is_none());
        assert!(base64_decode("QQ==QQ==").is_none());
        assert!(base64_decode("QR==").is_none(), "non-canonical padding bits");
        assert!(base64_decode("Q===").is_none());
        assert!(base64_decode("QQ-=").is_none());
        assert!(base64_decode("QUJD\n").is_none());
        assert_eq!(base64_decode("QUJD").unwrap(), b"ABC");
    }
}
