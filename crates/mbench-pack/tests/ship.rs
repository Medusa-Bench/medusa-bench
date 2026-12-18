// SPDX-License-Identifier: GPL-3.0-or-later
//! Item I (0.1.1): every pack folder in `packs/ship-list.txt` (what the release zip ships) is a
//! valid pack that compiles under the probe step and `--fx` / `--spawn` modes the launcher
//! passes for it: an fx opt-in pack under vs-combat with both, a pack with a drive route under
//! vs-drive with `--spawn`, every other pack under v01 (the same rule the launcher's own test
//! checks against its argument table, `mbench-ui` args.rs).

use mbench_pack::manifest;
use mbench_pack::pack::{compile_modes, probe_step_from_cli, FxMode, ProbeMode, SpawnMode};
use mbench_pack::vocab;
use std::path::PathBuf;

fn packs() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("packs")
}

#[test]
fn every_shipped_pack_compiles_under_its_launcher_mode() {
    let list = std::fs::read_to_string(packs().join("ship-list.txt")).expect("packs/ship-list.txt");
    let mut n = 0;
    for name in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let dir = packs().join(name);
        if dir.is_file() {
            continue;
        }
        let toml = std::fs::read_to_string(dir.join("pack.toml")).unwrap_or_else(|e| panic!("{name}: {e}"));
        let fx = toml.lines().any(|l| l.trim() == "fx_opt_in = true");
        let drive = toml.lines().any(|l| l.starts_with("route = "));
        let (step, fx_mode, spawn) = if fx {
            ("vs-combat", FxMode::On, SpawnMode::On)
        } else if drive {
            ("vs-drive", FxMode::Off, SpawnMode::On)
        } else {
            ("v01", FxMode::Off, SpawnMode::Off)
        };
        let files = mbench_pack::fsio::load_dir(&dir).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let c = compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step: probe_step_from_cli(step).unwrap() }, fx_mode, spawn).unwrap_or_else(|e| panic!("{name} under {step}: {e:?}"));
        assert_eq!(c.pack_id, name, "the pack id is its folder name");
        assert!(!c.scenes.is_empty(), "{name}");
        n += 1;
    }
    assert_eq!(n, 11, "the eleven packs the launcher can start");
}

/// 0.1.1: `v02-explosions` is the day pack: no night tag, a 14:00 clock (the light-delta pairing reads
/// the clock pin, not the tags: 06:00..18:00 is day), and otherwise the same scene as the night pack
/// `v02-fx-combat-cam`, which keeps its night tags and 22:00 clock.
#[test]
fn the_day_explosions_pack_is_day_and_the_night_pack_is_unchanged() {
    let compile = |name: &str| {
        let files = mbench_pack::fsio::load_dir(&packs().join(name)).unwrap();
        compile_modes(&files, manifest::builtin(), vocab::builtin(), &ProbeMode::On { step: probe_step_from_cli("vs-combat").unwrap() }, FxMode::On, SpawnMode::On).unwrap()
    };
    let (day, night) = (compile("v02-explosions"), compile("v02-fx-combat-cam"));
    assert_eq!(day.scenes[0].meta.time_min, Some(14 * 60));
    assert_eq!(night.scenes[0].meta.time_min, Some(22 * 60));
    assert_eq!(day.scenes[0].meta.pair_sha12, night.scenes[0].meta.pair_sha12, "same anchor and camera path");
    assert_eq!(day.records.len(), night.records.len());
    let text = |name: &str| std::fs::read_to_string(packs().join(name).join("pack.toml")).unwrap();
    let (d, n) = (text("v02-explosions"), text("v02-fx-combat-cam"));
    assert!(!d.to_ascii_lowercase().lines().filter(|l| !l.starts_with('#')).any(|l| l.contains("night")), "no night in the day pack outside comments");
    assert!(d.contains("tags = [\"explosions\", \"particles\", \"smoke\", \"fire\", \"gunfire\"]"));
    assert!(n.contains("tags = [\"night\", \"local-lights\", \"explosions\", \"particles\", \"smoke\", \"fire\", \"gunfire\"]"));
    assert!(n.contains("time = \"22:00\"") && d.contains("time = \"14:00\""));
    // Every non-comment line outside the id, titles, tags and clock pin is the same in both packs.
    let rest = |t: &str| -> Vec<String> {
        t.lines().filter(|l| !l.starts_with('#') && !l.starts_with("id = ") && !l.starts_with("title = ") && !l.starts_with("tags = ")).map(|l| l.replace("\"22:00\"", "\"14:00\"")).collect()
    };
    assert_eq!(rest(&d), rest(&n));
    for f in ["anchors.toml", "paths/cam-combat.toml", "license"] {
        assert_eq!(std::fs::read(packs().join("v02-explosions").join(f)).unwrap(), std::fs::read(packs().join("v02-fx-combat-cam").join(f)).unwrap(), "{f}");
    }
}
