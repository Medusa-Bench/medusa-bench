// SPDX-License-Identifier: GPL-3.0-or-later
//! Hand-written base64 (no crate, per the plan): base64url without padding for
//! share codes (strict, canonical decode) and standard base64 with padding for
//! the CSP style hash.

const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn encode(b: &[u8], alpha: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        let chars = c.len() + 1;
        for i in 0..4 {
            if i < chars {
                out.push(alpha[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else if pad {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with `=` padding.
pub fn encode_std(b: &[u8]) -> String {
    encode(b, STD, true)
}

/// base64url without padding.
pub fn encode_url(b: &[u8]) -> String {
    encode(b, URL, false)
}

fn url_value(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Strict, canonical base64url-nopad decode: alphabet `[A-Za-z0-9_-]` only, no
/// padding, length mod 4 ≠ 1, and the unused low bits of the last character
/// must be zero (SEC-F7). `None` otherwise.
pub fn decode_url_canonical(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() * 3 / 4);
    for c in b.chunks(4) {
        let mut n = 0u32;
        for (i, &ch) in c.iter().enumerate() {
            n |= url_value(ch)? << (18 - 6 * i);
        }
        match c.len() {
            4 => out.extend([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            3 => {
                if n & 0xff != 0 {
                    return None;
                }
                out.extend([(n >> 16) as u8, (n >> 8) as u8]);
            }
            2 => {
                if n & 0xffff != 0 {
                    return None;
                }
                out.push((n >> 16) as u8);
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648_vectors() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(encode_std(i.as_bytes()), o);
            let u = o.trim_end_matches('=');
            assert_eq!(encode_url(i.as_bytes()), u);
            assert_eq!(decode_url_canonical(u).unwrap(), i.as_bytes());
        }
        assert_eq!(encode_url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn non_canonical_and_bad_alphabet_rejected() {
        assert!(decode_url_canonical("Zh").is_none(), "non-zero pad bits");
        assert!(decode_url_canonical("Zm9").is_none(), "non-zero pad bits (2 bytes)");
        assert!(decode_url_canonical("Zm9vY").is_none(), "length mod 4 = 1");
        for bad in ["Zm9v+", "Zm9v/", "Zm9v=", "Zm 9", "Zm9\u{e9}"] {
            assert!(decode_url_canonical(bad).is_none(), "{bad}");
        }
    }
}
