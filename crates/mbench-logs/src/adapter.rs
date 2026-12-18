// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher banner's GPU line against the adapter DXGI reports (R25 §2.1
//! item 2). Launcher logs can be wrong about hardware (a layer stack can make
//! the banner name another vendor), so mbench records the real adapter itself
//! and flags `adapter_mismatch` when the two disagree. Pure text in, facts out.

/// What the launcher banner says: `gpu  NAME (vendor 0x10de, device 0x2684), driver 32.0.1.2 (...), 16191 MB ...`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BannerGpu {
    pub name: String,
    pub vendor_id: Option<u16>,
    pub device_id: Option<u16>,
    /// The driver version after `driver ` (`32.0.32029.2010`), when given.
    pub driver: Option<String>,
    /// The video memory in MB (the number before the first ` MB` after the ids), when given.
    pub vram_mb: Option<u64>,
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
        let tail = &rest[name_end..];
        let driver = tail.find("driver ").map(|i| tail[i + 7..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>()).filter(|d| !d.is_empty() && d.len() <= 40);
        let vram_mb = tail.find(" MB").and_then(|i| {
            let digits: String = tail[..i].chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
            digits.parse().ok()
        });
        return Some(BannerGpu { name: name.trim().to_string(), vendor_id: hex_after(rest, "vendor 0x"), device_id: hex_after(rest, "device 0x"), driver, vram_mb });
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

/// True when the banner's ids disagree with the adapter but its driver version and
/// video memory both equal the adapter's: a runtime that reports another card's
/// name and ids for the same adapter, not another card. Needs both values on both sides.
pub fn same_adapter_other_name(real_driver: Option<&str>, real_vram_mb: u64, b: &BannerGpu) -> bool {
    match (b.driver.as_deref(), b.vram_mb, real_driver) {
        (Some(d), Some(m), Some(rd)) => d == rd.trim() && m == real_vram_mb,
        _ => false,
    }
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
        assert_eq!(b, BannerGpu { name: "NVIDIA GeForce RTX 4090".into(), vendor_id: Some(0x10de), device_id: Some(0x2684), driver: Some("32.0.32029.2010".into()), vram_mb: Some(16191) });
        assert!(banner_gpu("gpu_memory  4\nnothing\n").is_none());
    }

    #[test]
    fn mismatch_flag() {
        let b = banner_gpu(BANNER).unwrap();
        assert!(adapter_mismatch(0x1002, 0x7550, &b));
        assert!(!adapter_mismatch(0x10de, 0x2684, &b));
        let no_ids = BannerGpu { name: "x".into(), ..Default::default() };
        assert!(!adapter_mismatch(0x1002, 1, &no_ids));
    }

    #[test]
    fn any_adapter_match_clears_the_flag() {
        let hybrid = [(0x8086, 0x9a49), (0x10de, 0x28e0)];
        let intel = BannerGpu { name: "Intel".into(), vendor_id: Some(0x8086), device_id: Some(0x9a49), ..Default::default() };
        let nvidia = BannerGpu { name: "NVIDIA".into(), vendor_id: Some(0x10de), device_id: Some(0x28e0), ..Default::default() };
        let neither = BannerGpu { name: "Other".into(), vendor_id: Some(0x1002), device_id: Some(0x7550), ..Default::default() };
        assert!(!adapter_mismatch_any(&hybrid, &intel));
        assert!(!adapter_mismatch_any(&hybrid, &nvidia));
        assert!(adapter_mismatch_any(&hybrid, &neither));
        assert!(!adapter_mismatch_any(&hybrid, &BannerGpu { name: "x".into(), ..Default::default() }));
        assert!(adapter_mismatch_any(&[], &intel));
    }

    /// The stored runs' banner: another vendor's name and ids, the real adapter's driver and memory.
    #[test]
    fn same_adapter_with_another_name() {
        let line = "gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0.32029.2010 (NVIDIA 920.10), 16191 MB of its own memory, the system's budget for this process 15419 MB\n";
        let b = banner_gpu(line).unwrap();
        assert_eq!((b.driver.as_deref(), b.vram_mb), (Some("32.0.32029.2010"), Some(16191)));
        assert!(same_adapter_other_name(Some("32.0.32029.2010"), 16191, &b));
        assert!(!same_adapter_other_name(Some("32.0.32031.5009"), 16191, &b), "another driver is another card");
        assert!(!same_adapter_other_name(Some("32.0.32029.2010"), 8192, &b), "other memory is another card");
        assert!(!same_adapter_other_name(None, 16191, &b), "an unknown driver never clears the flag");
        let short = banner_gpu("gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 1\n").unwrap();
        assert_eq!((short.driver.as_deref(), short.vram_mb), (Some("1"), None));
        assert!(!same_adapter_other_name(Some("1"), 16191, &short), "no memory in the banner: no match");
    }
}
