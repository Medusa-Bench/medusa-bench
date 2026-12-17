// SPDX-License-Identifier: GPL-3.0-or-later
//! SR5: validator for every path read from a file (game-dir.txt and similar).
//! Pure string checks first; the drive-type probe is injected so tests can
//! prove that a rejected path is never even probed, let alone opened.

/// Why a path read from a file was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathReject {
    NotAbsoluteDrive,
    DevicePrefix,
    Unc,
    ReservedName,
    BadChar,
    NotFixedDrive,
}

const RESERVED: &[&str] = &["con", "prn", "aux", "nul", "conin$", "conout$", "clock$"];

/// True when `comp` is a reserved device name (any extension).
pub fn is_reserved_name(comp: &str) -> bool {
    reserved(comp)
}

fn reserved(comp: &str) -> bool {
    let base = comp.split('.').next().unwrap_or("").trim_end_matches([' ', '.']).to_ascii_lowercase();
    if RESERVED.contains(&base.as_str()) {
        return true;
    }
    let b = base.as_bytes();
    // COM0-9 / LPT0-9, plus the superscript-digit forms Windows also reserves.
    (base.starts_with("com") || base.starts_with("lpt"))
        && (b.len() == 4 && b[3].is_ascii_digit() || matches!(&base[3..], "¹" | "²" | "³"))
}

/// Validate `s` as an absolute drive-letter path on a fixed volume.
/// `drive_is_fixed` gets the drive letter only after every string check passed.
pub fn validate_fixed_path(s: &str, drive_is_fixed: &mut dyn FnMut(char) -> bool) -> Result<String, PathReject> {
    let s = s.trim();
    // Device/verbatim prefixes (`\\?\`, `\\.\`, `\??\`) are refused at the
    // user-input boundary on purpose: the built exes' application manifests
    // set longPathAware, so ordinary drive paths over 260 characters work
    // without the prefix, and accepting a prefix here would bypass the
    // component checks below (`..`, trailing dots/spaces, reserved names).
    if s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") || s.starts_with("\\??\\") || s.starts_with("//?/") || s.starts_with("//./") {
        return Err(PathReject::DevicePrefix);
    }
    if s.starts_with("\\\\") || s.starts_with("//") {
        return Err(PathReject::Unc);
    }
    let b = s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !(b[2] == b'\\' || b[2] == b'/') {
        return Err(PathReject::NotAbsoluteDrive);
    }
    if s.chars().any(|c| (c as u32) < 0x20 || "<>\"|?*".contains(c)) || s[2..].contains(':') {
        return Err(PathReject::BadChar);
    }
    for comp in s[3..].split(['\\', '/']) {
        if comp == ".." {
            return Err(PathReject::BadChar);
        }
        if reserved(comp) {
            return Err(PathReject::ReservedName);
        }
    }
    if !drive_is_fixed(b[0] as char) {
        return Err(PathReject::NotFixedDrive);
    }
    Ok(s.to_string())
}

/// Canonical string form for comparisons of paths that are never opened
/// (play.log paths, SR5).
pub fn cmp_form(s: &str) -> String {
    s.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A#16: UNC, `\\.\`, `CON` are rejected without the drive probe.
    #[test]
    fn a16_rejects_without_probe() {
        for s in ["\\\\server\\share\\GTA", "\\\\.\\C:\\Games", "CON", "\\\\?\\UNC\\srv\\x", "\\??\\C:\\x", "C:\\Games\\CON", "C:\\Games\\nul.txt", "C:\\Games\\COM1", "relative\\x", "C:\\a\\..\\b"] {
            let mut probes = 0;
            let r = validate_fixed_path(s, &mut |_| {
                probes += 1;
                true
            });
            assert!(r.is_err(), "{s} accepted");
            assert_eq!(probes, 0, "{s} probed");
        }
    }

    #[test]
    fn accepts_fixed_drive_path() {
        assert!(validate_fixed_path("D:\\Games\\Grand Theft Auto VI\\Game", &mut |_| true).is_ok());
        assert_eq!(validate_fixed_path("E:\\G", &mut |_| false), Err(PathReject::NotFixedDrive));
        assert!(validate_fixed_path("C:\\Games\\Console", &mut |_| true).is_ok());
    }
}
