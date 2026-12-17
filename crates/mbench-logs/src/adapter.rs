// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher banner's GPU line against the adapter DXGI reports (R25 §2.1
//! item 2). Launcher logs can be wrong about hardware (a layer stack can make
//! the banner name another vendor), so mbench records the real adapter itself
//! and flags `adapter_mismatch` when the two disagree. Pure text in, facts out.

/// What the launcher banner says: `gpu  NAME (vendor 0x10de, device 0x2684), driver ...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerGpu {
    pub name: String,
    pub vendor_id: Option<u16>,
    pub device_id: Option<u16>,
}

fn strip_ansi(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d == 'm' {
                    break;
                }
            }
            continue;
        }
        o.push(c);
    }
    o
}

fn hex_after(s: &str, key: &str) -> Option<u16> {
    let i = s.find(key)? + key.len();
    let h: String = s[i..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u16::from_str_radix(&h, 16).ok()
}

/// The first banner `gpu` line of a launcher play.log.
pub fn banner_gpu(log: &str) -> Option<BannerGpu> {
    banner_gpu_with(log, true)
}

/// The first banner `gpu` line, when the profile declares a GPU banner line.
pub fn banner_gpu_with(log: &str, enabled: bool) -> Option<BannerGpu> {
    if !enabled {
        return None;
    }
    for raw in log.lines() {
        let line = strip_ansi(raw.trim_end_matches('\r'));
        let Some(rest) = line.strip_prefix("gpu") else { continue };
        if !rest.starts_with("  ") {
            continue;
        }
        let rest = rest.trim();
        let name_end = rest.find(" (vendor").or_else(|| rest.find(',')).unwrap_or(rest.len());
        let name: String = rest[..name_end].chars().filter(|c| !c.is_control()).take(80).collect();
        return Some(BannerGpu { name: name.trim().to_string(), vendor_id: hex_after(rest, "vendor 0x"), device_id: hex_after(rest, "device 0x") });
    }
    None
}

/// The banner GPU line using a launcher profile's log config (unknown id:
/// default larp config).
pub fn banner_gpu_for_profile(log: &str, profile_id: &str) -> Option<BannerGpu> {
    let cfg = crate::grammar::LogConfig::for_profile_id(profile_id).unwrap_or_default();
    banner_gpu_with(log, cfg.gpu_banner)
}

/// True when the banner's vendor (or, when both are given, device) id differs
/// from the real adapter's. A banner without ids cannot disagree.
pub fn adapter_mismatch(real_vendor: u16, real_device: u16, b: &BannerGpu) -> bool {
    b.vendor_id.is_some_and(|v| v != real_vendor) || b.device_id.is_some_and(|d| d != real_device)
}

/// True when the banner matches none of the enumerated adapters. Matching any
/// adapter (its vendor, and its device when both ids are given) is enough on a
/// hybrid laptop. A banner without ids cannot disagree.
pub fn adapter_mismatch_any(adapters: &[(u16, u16)], b: &BannerGpu) -> bool {
    if b.vendor_id.is_none() && b.device_id.is_none() {
        return false;
    }
    !adapters.iter().any(|&(v, d)| b.vendor_id.is_none_or(|bv| bv == v) && b.device_id.is_none_or(|bd| bd == d))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BANNER: &str = "larp            v1.3.1\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0.32029.2010 (NVIDIA 920.10), 16191 MB\nresolution 2560x1440\n";

    #[test]
    fn parses_the_banner() {
        let b = banner_gpu(BANNER).unwrap();
        assert_eq!(b, BannerGpu { name: "NVIDIA GeForce RTX 4090".into(), vendor_id: Some(0x10de), device_id: Some(0x2684) });
        assert!(banner_gpu("gpu_memory  4\nnothing\n").is_none());
    }

    #[test]
    fn mismatch_flag() {
        let b = banner_gpu(BANNER).unwrap();
        assert!(adapter_mismatch(0x1002, 0x7550, &b));
        assert!(!adapter_mismatch(0x10de, 0x2684, &b));
        let no_ids = BannerGpu { name: "x".into(), vendor_id: None, device_id: None };
        assert!(!adapter_mismatch(0x1002, 1, &no_ids));
    }

    #[test]
    fn any_adapter_match_clears_the_flag() {
        let hybrid = [(0x8086, 0x9a49), (0x10de, 0x28e0)];
        let intel = BannerGpu { name: "Intel".into(), vendor_id: Some(0x8086), device_id: Some(0x9a49) };
        let nvidia = BannerGpu { name: "NVIDIA".into(), vendor_id: Some(0x10de), device_id: Some(0x28e0) };
        let neither = BannerGpu { name: "Other".into(), vendor_id: Some(0x1002), device_id: Some(0x7550) };
        assert!(!adapter_mismatch_any(&hybrid, &intel));
        assert!(!adapter_mismatch_any(&hybrid, &nvidia));
        assert!(adapter_mismatch_any(&hybrid, &neither));
        assert!(!adapter_mismatch_any(&hybrid, &BannerGpu { name: "x".into(), vendor_id: None, device_id: None }));
        assert!(adapter_mismatch_any(&[], &intel));
    }
}
