// SPDX-License-Identifier: GPL-3.0-or-later
//! The pinned ViceHook build (PLAN-S6 §3.4, R1-17: S6-0 recorded these values
//! in `research\S6-vicehook-build-record.md`; S6a commits them).
//!
//! ViceHook v0.6.0 (MIT, https://github.com/0x000NULL/vicehook), built
//! offline on this host from the reviewed tree with the installed MSVC 14.29
//! by `tools/vicehook/build.cmd`, twice from the identical path
//! (same-host double build, R1-8): both `ViceHook.dll` files are
//! byte-identical. Not a release zip, not CI-built (D2). MinHook v1.3.3
//! (BSD-2-Clause) is linked statically.
//!
//! A re-pin is a new review and a new plan item; it is never done by editing
//! these values to match a file (R1-18).

/// Upstream tag (pinned by commit and tree, never by tag).
pub const VH_TAG: &str = "v0.6.0";
pub const VH_VERSION: &str = "0.6.0";
pub const VH_COMMIT: &str = "61ea9b70f4b6ed92b6d3639b09e44f038740b887";
pub const VH_TREE: &str = "2883ce8ecd6434eb5eed93cf9e8ad7b074d06e8a";
pub const MINHOOK_COMMIT: &str = "9fbd087432700d73fc571118d6a9697a36443d88";
pub const MINHOOK_TREE: &str = "d9f995c2ac605378a3a3e379f8cbb6e4ec7c25af";

/// SHA-256 and size of the built `ViceHook.dll` (b1 = b2).
pub const VH_DLL_SHA256: [u8; 32] = hex32("8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c");
pub const VH_DLL_SIZE: u64 = 1_039_872;

/// `kHookVersion` (`src/core.cpp:27` at the pin).
pub const VH_HOOK_VERSION: u32 = 0x0000_0600;
/// `kKnownBuild` (`src/core.cpp:28`): the game exe's PE TimeDateStamp of the
/// build ViceHook knows (1.0.2.1).
pub const VH_KNOWN_BUILD: u32 = 1_794_606_036;

/// Git blob id of `src/native_table.inc` at the pin.
pub const NATIVE_TABLE_BLOB: &str = "89cfd803febe46966c3ea9f2d03be8c18bde5d81";

/// SHA-256 of `tools/vicehook/build.cmd` as committed (CRLF) and used for both builds.
pub const BUILD_CMD_SHA256: [u8; 32] = hex32("ecd3aee1cf3e99a2287082f69140faaf79798b11ff63d7f5f6d1ed07d78190f5");
/// `cl` banner and Windows SDK of both builds.
pub const CL_VERSION: &str = "19.29.30156";
pub const SDK_VERSION: &str = "10.0.19041.0";

/// `selftest.exe` (built from the same tree, run once in S6-0 with no
/// argument): exit code and last output line (build record, appendix J1).
pub const VH_SELFTEST: (i32, &str) = (0, "PASS");

/// Static imports of the built DLL (lowercase, sorted; `dumpbin /imports`
/// in S6-0, `pe::import_dlls` in S6a).
pub const VH_IMPORTS: &[&str] = &["d2d1.dll", "dwrite.dll", "gdi32.dll", "kernel32.dll", "ole32.dll", "user32.dll"];
/// Delay-load imports of the built DLL: none (`dumpbin` delay-import directory `0 [0]`).
pub const VH_DELAY_IMPORTS: &[&str] = &[];

/// Exports the DLL must have (§4; `VH_API` functions of `sdk/inc/main.h`).
pub const VH_EXPORTS: &[&str] = &["scriptRegister", "nativeInit", "nativePush64", "nativeCall", "getHookVersion", "getGameVersion"];

/// Network client DLLs that must never be imported (§4 list plus the R1-18
/// network list). Any `api-ms-win-*` name containing `http`, `net` or `sock`
/// is refused too (see `verify::is_network_dll`).
pub const NET_DLLS: &[&str] = &["winhttp.dll", "wininet.dll", "ws2_32.dll", "wsock32.dll", "urlmon.dll", "dnsapi.dll", "wldap32.dll", "mswsock.dll", "iphlpapi.dll"];

const fn nib(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("pin: lowercase hex only"),
    }
}

/// Local `hex!` (no new crate), evaluated at compile time.
pub const fn hex32(s: &str) -> [u8; 32] {
    let b = s.as_bytes();
    assert!(b.len() == 64, "pin: wrong hex length");
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = (nib(b[2 * i]) << 4) | nib(b[2 * i + 1]);
        i += 1;
    }
    out
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What `verify` checks a file against. The real pin is [`Pin::VICEHOOK`];
/// tests build their own for synthetic fixtures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub size: u64,
    pub sha256: [u8; 32],
    /// Allowed static imports (lowercase).
    pub imports: &'static [&'static str],
    /// Allowed delay-load imports (lowercase).
    pub delay_imports: &'static [&'static str],
    /// Required exports.
    pub exports: &'static [&'static str],
    /// V1-4 (PV14-8): the Director `.asi` sha256; `None` = unpinned (any
    /// Director file is then `FOREIGN`, `DIRECTOR_UNPINNED`).
    pub director_sha256: Option<[u8; 32]>,
}

/// V1-4 (PV14-8): the only Director hash in the repo: the A1 double-build
/// sha256 of `lbench-director.asi`, equal to the Director row of
/// `DEPENDENCIES.md` (S-GENERIC v2: the image module prefix is the plan's engine
/// family, `lbench-plan/3`; 0.1.1: the WINDOW line gains clamp_ms, the window's
/// long-frame excess; previous pin 25445bf2).
pub const DIRECTOR_ASI_SHA256: Option<[u8; 32]> = Some([0x24, 0x95, 0x37, 0x60, 0x89, 0x47, 0x0c, 0x5d, 0x2e, 0x78, 0x0e, 0x95, 0x8b, 0x3a, 0x70, 0x93, 0x3b, 0x61, 0xbd, 0xbe, 0x70, 0x82, 0xea, 0x1c, 0x67, 0xa5, 0x3a, 0x47, 0xeb, 0x38, 0xcc, 0x69]);

impl Pin {
    pub const VICEHOOK: Pin = Pin { size: VH_DLL_SIZE, sha256: VH_DLL_SHA256, imports: VH_IMPORTS, delay_imports: VH_DELAY_IMPORTS, exports: VH_EXPORTS, director_sha256: DIRECTOR_ASI_SHA256 };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §3.4: the committed values equal the S6-0 build record.
    #[test]
    fn pin_values() {
        assert_eq!(hex(&VH_DLL_SHA256), "8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c");
        assert_eq!(VH_DLL_SIZE, 1_039_872);
        assert_eq!(&VH_COMMIT[..7], "61ea9b7");
        assert_eq!(VH_HOOK_VERSION, 0x600);
        assert_eq!(VH_KNOWN_BUILD, 1_794_606_036);
        for h in [VH_COMMIT, VH_TREE, MINHOOK_COMMIT, MINHOOK_TREE, NATIVE_TABLE_BLOB] {
            assert!(h.len() == 40 && h.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{h}");
        }
        let mut sorted = VH_IMPORTS.to_vec();
        sorted.sort();
        assert_eq!(sorted, VH_IMPORTS, "VH_IMPORTS is lowercase and sorted");
        assert!(VH_IMPORTS.iter().all(|d| !NET_DLLS.contains(d)));
        assert!(VH_DELAY_IMPORTS.is_empty());
        assert_eq!(VH_SELFTEST, (0, "PASS"));
        assert_eq!((CL_VERSION, SDK_VERSION, VH_TAG, VH_VERSION), ("19.29.30156", "10.0.19041.0", "v0.6.0", "0.6.0"));
        assert_eq!(VH_EXPORTS.len(), 6);
    }

    /// PV14-8: `DEPENDENCIES.md`'s Director row equals the compiled-in pin
    /// (read-only at test time); with no pin, the row says so.
    #[test]
    fn director_pin_matches_dependencies_md() {
        let md = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../DEPENDENCIES.md")).unwrap();
        let row = md.lines().find(|l| l.starts_with("| lbench-director.asi |")).expect("DEPENDENCIES.md has the Director row");
        match DIRECTOR_ASI_SHA256 {
            Some(h) => assert!(row.contains(&format!("| {} |", hex(&h))), "Director row {row:?} != pin {}", hex(&h)),
            None => assert!(row.contains("| unpinned |"), "Director row {row:?} names a hash but the pin is None"),
        }
        assert_eq!(Pin::VICEHOOK.director_sha256, DIRECTOR_ASI_SHA256);
    }
}
