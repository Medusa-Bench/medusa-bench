// SPDX-License-Identifier: GPL-3.0-or-later
//! P0: synthetic play.log corpora for profile-driven log parsing (no real fork logs).

use mbench_core::Variant;
use mbench_logs::adapter::{banner_gpu_for_profile, banner_gpu_with};
use mbench_logs::analyze::variant_with;
use mbench_logs::grammar::LogConfig;
use mbench_logs::{parse_reader, parse_reader_for_profile, parse_reader_with};

fn ts(s: i64) -> String {
    format!("2026-12-09T10:00:{s:02}.000000Z")
}

fn canonical_window(target: &str, draws: u32) -> String {
    format!(
        "{}  INFO {target}::host: 400 frames: shortest 1.0 ms, median 16.7, 95th percentile 17.0, 99th 17.5, longest 20.0; change from one to the next: median 0.1 ms, 95th percentile 0.2, largest 0.5\n{}  INFO {target}::host: 60.0 fps, 16.7 ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), {draws} draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; the card about 50% busy\n",
        ts(0),
        ts(0)
    )
}

#[test]
fn fork_gpu_targets_with_canonical_meter_are_parsed() {
    for target in ["clancy_gpu", "darner_gpu", "jaxe_gpu", "larp_gpu", "victory_gpu"] {
        let log = canonical_window(target, 900);
        let p = parse_reader(log.as_bytes());
        assert_eq!(p.doc.windows.len(), 1, "{target}");
        assert_eq!(p.doc.unparsed.foreign_target, 0, "{target}");
        assert_eq!(p.doc.windows[0].draws, Some(900), "{target}");
        assert_eq!(p.doc.variant, Variant::LarpCanonical, "{target}");
    }
    // An undeclared target still counts as foreign (fail-closed whitelist).
    let p = parse_reader(canonical_window("unknown_gpu", 900).as_bytes());
    assert_eq!(p.doc.windows.len(), 0);
    assert!(p.doc.unparsed.foreign_target >= 1);
}

#[test]
fn configured_target_prefix_and_grammar_order_come_from_the_block() {
    let mut block = mbench_runtime::compat::default_direct_launch_block();
    block.log.meter_targets = vec!["fork_gpu".into()];
    block.log.grammar = vec!["fork-victory".into(), "larp-canonical".into()];
    block.banner = "victory".into();
    let cfg = LogConfig::from_block(&block);
    assert_eq!(cfg.banner, "victory");
    // Configured prefix matches fork_gpu_extra; larp_gpu is no longer whitelisted.
    let p = parse_reader_with(canonical_window("fork_gpu_extra", 800).as_bytes(), &cfg);
    assert_eq!(p.doc.windows.len(), 1);
    let p = parse_reader_with(canonical_window("larp_gpu", 800).as_bytes(), &cfg);
    assert_eq!(p.doc.windows.len(), 0);
    // Profile id lookup (larpcity) uses the embedded block; unknown id falls back to default.
    let p = parse_reader_for_profile(canonical_window("clancy_gpu", 700).as_bytes(), "larpcity");
    assert_eq!(p.doc.windows.len(), 1);
    let p = parse_reader_for_profile(canonical_window("clancy_gpu", 700).as_bytes(), "no-such-profile");
    assert_eq!(p.doc.windows.len(), 1);
    // Grammar precedence is taken from the configured list.
    let ids: Vec<String> = vec!["fork-victory".into(), "larp-canonical".into()];
    assert_eq!(variant_with(1, 1, &ids), Variant::ForkVictory);
}

#[test]
fn crash_detection_uses_the_profile_crash_prefixes() {
    let msg = "device removed: 0x887A0005";
    let line = format!("{}  ERROR clancy_gpu::host: {msg}\n", ts(0));
    // Default prefixes (larp/victory) do not treat clancy as crash evidence.
    let p = parse_reader(line.as_bytes());
    assert!(!p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)));
    let mut block = mbench_runtime::compat::default_direct_launch_block();
    block.log.crash_prefixes = vec!["clancy".into()];
    let cfg = LogConfig::from_block(&block);
    let p = parse_reader_with(line.as_bytes(), &cfg);
    assert!(p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)));
}

#[test]
fn banner_gpu_parsing_is_profile_controlled() {
    let banner = "larp            v1.3.1\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0\n";
    assert!(banner_gpu_with(banner, true).is_some());
    assert!(banner_gpu_with(banner, false).is_none());
    assert!(banner_gpu_for_profile(banner, "larpcity").is_some());
    assert_eq!(banner_gpu_for_profile(banner, "unknown").map(|b| b.vendor_id), Some(Some(0x10de)));
    let mut block = mbench_runtime::compat::default_direct_launch_block();
    block.log.gpu_banner = false;
    assert!(banner_gpu_with(banner, block.log.gpu_banner).is_none());
}

fn canonical_log(target: &str, draws: u32) -> String {
    format!(
        "clancy         build v1.3.0-amd (AMD build), commit 0123456789ab\ncpu            AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors\nlaunch         --console series-s --execute; CLANCY_NO_MODS=1\n{}",
        canonical_window(target, draws)
    )
}

#[test]
fn p2_clancy_darner_jaxe_corpora_parse_meter_banner_hw_and_crash() {
    for (profile, target, banner_word, gpu_banner, frame_var) in [
        ("clancy", "clancy_gpu", "clancy", true, "CLANCY_FRAME_RATE"),
        ("darner", "darner_gpu", "darner", true, "DARNER_FRAME_RATE"),
        ("jaxe", "jaxe_gpu", "jaxe", false, "JAXE_FRAME_RATE"),
    ] {
        let log = canonical_log(target, 900);
        // Banner line + crash line for the fork target.
        let banner_log = format!("{banner_word}         build v1.3.0-amd (AMD build), commit 0123456789ab\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0\nlaunch         {frame_var}=60\n");
        let gpu = banner_gpu_for_profile(&banner_log, profile);
        if gpu_banner {
            assert_eq!(gpu.as_ref().map(|b| (b.vendor_id, b.device_id)), Some((Some(0x10de), Some(0x2684))), "{profile}");
        } else {
            assert!(gpu.is_none(), "{profile}: no gpu banner line");
        }
        // BuildId/banner prefix parses for the banner-printing forks; jaxe has no header.
        let cfg = LogConfig::for_profile_id(profile).expect(profile);
        assert_eq!(cfg.banner, banner_word);
        assert_eq!(cfg.gpu_banner, gpu_banner);
        // Frame-rate env var comes from the profile block.
        let scan = mbench_detect::playlog::scan_for_profile(format!("launch         {frame_var}=60\n").as_bytes(), profile);
        assert_eq!(scan.frame_rate, Some(60), "{profile}");
        // Canonical meter under the fork target.
        let p = parse_reader_for_profile(log.as_bytes(), profile);
        assert_eq!(p.doc.windows.len(), 1, "{profile}");
        assert_eq!(p.doc.windows[0].draws, Some(900), "{profile}");
        assert_eq!(p.doc.unparsed.foreign_target, 0, "{profile}");
        assert_eq!(p.doc.variant, Variant::LarpCanonical, "{profile}");
        // Crash line: only the fork's own crash prefix counts as device-removed evidence.
        let crash = format!("{}  ERROR {target}::host: device removed: 0x887A0005\n", ts(0));
        let p = parse_reader_for_profile(crash.as_bytes(), profile);
        assert!(p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)), "{profile}");
        // Another fork's crash prefix does not match this profile's block.
        let other = if profile == "clancy" { "darner_gpu" } else { "clancy_gpu" };
        let p = parse_reader_for_profile(format!("{}  ERROR {other}::host: device removed: 0x887A0005\n", ts(0)).as_bytes(), profile);
        assert!(!p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)), "{profile}");
    }
}

#[test]
fn p3_victory_family_fork_victory_meter_and_no_banner_crash() {
    let victory_line = "60.0 fps, 16.7 ms/frame (1.0 preparing: copies 0.1 ms), 900 draws/frame, dropped 0 without a host pipeline (0 being made) and 0 indirect; the card gpu 55% busy ram 4096 MB";
    let log = format!("{}  INFO victory_gpu::host: {victory_line}\n", ts(0));
    for profile in ["victory", "bogdy", "revictory", "sandbar"] {
        let p = parse_reader_for_profile(log.as_bytes(), profile);
        assert_eq!(p.doc.windows.len(), 1, "{profile}");
        assert_eq!(p.doc.windows[0].draws, Some(900), "{profile}");
        assert_eq!(p.doc.windows[0].busy_pct, Some(55), "{profile}");
        assert_eq!(p.doc.variant, Variant::ForkVictory, "{profile}");
        let cfg = LogConfig::for_profile_id(profile).expect(profile);
        assert!(!cfg.gpu_banner, "{profile}");
        assert!(cfg.crash_prefixes.is_empty(), "{profile}");
        assert_eq!(cfg.world_layout, "comma", "{profile}");
        // No gpu banner line is read for the victory family.
        let banner = "gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0\n";
        assert!(banner_gpu_for_profile(banner, profile).is_none(), "{profile}");
        // Empty crash prefixes: an ERROR line is not device-removed evidence.
        let crash = format!("{}  ERROR victory_gpu::host: device removed: 0x887A0005\n", ts(0));
        let p = parse_reader_for_profile(crash.as_bytes(), profile);
        assert!(!p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)), "{profile}");
    }
    // A canonical larp meter line is foreign under a fork-victory-only profile.
    let p = parse_reader_for_profile(canonical_window("larp_gpu", 900).as_bytes(), "victory");
    assert_eq!(p.doc.windows.len(), 0);
    assert!(p.doc.unparsed.foreign_target >= 1);
}

#[test]
fn p3_minixs_keeps_larp_canonical_log_config() {
    let p = parse_reader_for_profile(canonical_window("larp_gpu", 800).as_bytes(), "minixs");
    assert_eq!(p.doc.windows.len(), 1);
    assert_eq!(p.doc.variant, Variant::LarpCanonical);
    let cfg = LogConfig::for_profile_id("minixs").unwrap();
    assert_eq!(cfg.banner, "larp");
    assert!(cfg.meter_targets.contains(&"larp_gpu".to_string()));
}

#[test]
fn p1_larp_package_forks_parse_canonical_larp_corpora() {
    for profile in ["larpcity-neo", "cnf", "delusion", "larpslop", "vespera", "kestrel", "kestrel-next", "thanos"] {
        let cfg = LogConfig::for_profile_id(profile).expect(profile);
        assert_eq!(cfg.banner, "larp", "{profile}");
        assert!(cfg.gpu_banner, "{profile}");
        assert_eq!(cfg.world_layout, "semicolon", "{profile}");
        let log = canonical_window("larp_gpu", 900);
        let p = parse_reader_for_profile(log.as_bytes(), profile);
        assert_eq!(p.doc.windows.len(), 1, "{profile}");
        assert_eq!(p.doc.windows[0].draws, Some(900), "{profile}");
        assert_eq!(p.doc.variant, Variant::LarpCanonical, "{profile}");
        let crash = format!("{}  ERROR larp_gpu::host: device removed: 0x887A0005\n", ts(0));
        let p = parse_reader_for_profile(crash.as_bytes(), profile);
        assert!(p.doc.events.iter().any(|e| matches!(e.kind, mbench_core::LogEventKind::DeviceRemoved)), "{profile}");
        let banner = "larp            v1.3.1\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0\n";
        assert_eq!(banner_gpu_for_profile(banner, profile).map(|b| b.vendor_id), Some(Some(0x10de)), "{profile}");
    }
}
