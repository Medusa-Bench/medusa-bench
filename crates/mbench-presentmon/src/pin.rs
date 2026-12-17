// SPDX-License-Identifier: GPL-3.0-or-later
//! The pinned PresentMon console exe (S5 step 0, SEC5-14).
//! PresentMon 2.6.1, https://github.com/GameTechDev/PresentMon/releases/tag/v2.6.1
//! Asset `PresentMon-2.6.1-x64.exe`; size and SHA-256 equal the GitHub
//! release digest and were recomputed after download (2026-12-11). Signer
//! leaf: subject `CN=Intel Corporation, O=Intel Corporation, S=California,
//! C=US`, SHA-1 thumbprint below; Authenticode status Valid, timestamped.

pub const PM_VERSION: &str = "2.6.1";
pub const PM_ASSET: &str = "PresentMon-2.6.1-x64.exe";
pub const PM_SIZE: u64 = 980_320;
pub const PM_SHA256: [u8; 32] = hex32("809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a");
pub const PM_SIGNER_O: &str = "Intel Corporation";
pub const PM_SIGNER_THUMBPRINT: [u8; 20] = hex20("bf07af4995effdb3caa3466d6ab616136a1762cc");

const fn nib(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("pin: lowercase hex only"),
    }
}

const fn hexn<const N: usize>(s: &str) -> [u8; N] {
    let b = s.as_bytes();
    assert!(b.len() == 2 * N, "pin: wrong hex length");
    let mut out = [0u8; N];
    let mut i = 0;
    while i < N {
        out[i] = nib(b[2 * i]) << 4 | nib(b[2 * i + 1]);
        i += 1;
    }
    out
}

/// Local `hex!` (no new crate): evaluated at compile time.
pub const fn hex32(s: &str) -> [u8; 32] {
    hexn::<32>(s)
}

pub const fn hex20(s: &str) -> [u8; 20] {
    hexn::<20>(s)
}

/// What `verify` checks a file against. The real pin is [`Pin::PRESENTMON`];
/// tests build their own for stub files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub size: u64,
    pub sha256: [u8; 32],
    pub signer_o: &'static str,
    pub thumbprint: [u8; 20],
}

impl Pin {
    pub const PRESENTMON: Pin = Pin { size: PM_SIZE, sha256: PM_SHA256, signer_o: PM_SIGNER_O, thumbprint: PM_SIGNER_THUMBPRINT };
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S5-2: the pin equals the GitHub release digest.
    #[test]
    fn s5_2_pin_values() {
        assert_eq!(PM_VERSION, "2.6.1");
        assert_eq!(PM_ASSET, "PresentMon-2.6.1-x64.exe");
        assert_eq!(PM_SIZE, 980_320);
        assert_eq!(hex(&PM_SHA256), "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a");
        assert_eq!(hex(&PM_SIGNER_THUMBPRINT), "bf07af4995effdb3caa3466d6ab616136a1762cc");
        assert_eq!(PM_SIGNER_O, "Intel Corporation");
    }
}
