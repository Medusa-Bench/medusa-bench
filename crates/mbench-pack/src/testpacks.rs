// SPDX-License-Identifier: GPL-3.0-or-later
//! The synthetic test packs (`packs/test/**`, fake anchors and paths),
//! embedded so the corpus is reproducible from the binary alone.

use crate::error::PackErr;
use crate::fsio::PackFiles;

pub const PROBE_A: [(&str, &str); 3] = [
    ("pack.toml", include_str!("../../../packs/test/probe-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/probe-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/probe-a/paths/cam-a.toml")),
];

pub const BASIC: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/basic/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/basic/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/basic/paths/cam-a.toml")),
    ("paths/fly-a.toml", include_str!("../../../packs/test/basic/paths/fly-a.toml")),
];

/// V1-4 (PV14-5): the L-D3 smoke pack; compiles under `LD3Smoke` to
/// records whose actions are exactly teleport, heading (V1-5b.1),
/// clock, weather and wanted_max.
pub const LD3_SMOKE: [(&str, &str); 2] = [
    ("pack.toml", include_str!("../../../packs/test/ld3-smoke/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/ld3-smoke/anchors.toml")),
];

/// V1-8 (MO-1a): the synthetic motion pack; compiles under `VsMotion` to a
/// static anchor scene, a linear pan and a centripetal dolly with focus.
pub const MOTION_A: [(&str, &str); 5] = [
    ("pack.toml", include_str!("../../../packs/test/motion-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/motion-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/motion-a/paths/cam-a.toml")),
    ("paths/dolly-a.toml", include_str!("../../../packs/test/motion-a/paths/dolly-a.toml")),
    ("paths/pan-a.toml", include_str!("../../../packs/test/motion-a/paths/pan-a.toml")),
];

/// MO-3: the synthetic world pack; compiles under `VsWorld` (and `V01`) to
/// an unclassed anchor scene, a sterile scene and a populated scene at 3.0.
pub const WORLD_A: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/world-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/world-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/world-a/paths/cam-a.toml")),
    ("paths/cam-b.toml", include_str!("../../../packs/test/world-a/paths/cam-b.toml")),
];

/// MO-4: the synthetic fx pack; compiles under `VsFx` with `FxMode::On` to
/// [anchor, anchor, fx]: one fire at 3 s, eight explosions 5 s apart.
pub const FX_A: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/fx-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/fx-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/fx-a/paths/cam-a.toml")),
    ("paths/cam-fx.toml", include_str!("../../../packs/test/fx-a/paths/cam-fx.toml")),
];

/// R20 S1: a stress scene with a route (synthetic coordinates).
pub const STRESS_A: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/stress-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/stress-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/stress-a/paths/cam-a.toml")),
    ("paths/route-a.toml", include_str!("../../../packs/test/stress-a/paths/route-a.toml")),
];

/// R20 S3a: the synthetic spawn probe pack; compiles under `VsSpawn` with
/// `SpawnMode::On` to [anchor, anchor, spawn]: one vehicle of the proven key
/// 12 m from the spawn scene's anchor.
pub const SPAWN_A: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/spawn-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/spawn-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/spawn-a/paths/cam-a.toml")),
    ("paths/cam-car.toml", include_str!("../../../packs/test/spawn-a/paths/cam-car.toml")),
];

/// R21 S4a: the synthetic seat probe pack (spawn-a with vehicle mode seat);
/// compiles under `VsSeat` with `SpawnMode::On`.
pub const SEAT_A: [(&str, &str); 4] = [
    ("pack.toml", include_str!("../../../packs/test/seat-a/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/seat-a/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/seat-a/paths/cam-a.toml")),
    ("paths/cam-car.toml", include_str!("../../../packs/test/seat-a/paths/cam-car.toml")),
];

/// R21 S4b/S5: the synthetic drive pack (mode drive, a loop route and an
/// out-and-back fallback); compiles under `VsDrive` with `SpawnMode::On`.
pub const DRIVE_SYN: [(&str, &str); 5] = [
    ("pack.toml", include_str!("../../../packs/test/drive-syn/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/drive-syn/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/drive-syn/paths/cam-a.toml")),
    ("paths/route-main.toml", include_str!("../../../packs/test/drive-syn/paths/route-main.toml")),
    ("paths/route-back.toml", include_str!("../../../packs/test/drive-syn/paths/route-back.toml")),
];

/// R21 S6: the synthetic route probe pack (mode probe, two open routes).
pub const PROBE_SYN: [(&str, &str); 5] = [
    ("pack.toml", include_str!("../../../packs/test/probe-syn/pack.toml")),
    ("anchors.toml", include_str!("../../../packs/test/probe-syn/anchors.toml")),
    ("paths/cam-a.toml", include_str!("../../../packs/test/probe-syn/paths/cam-a.toml")),
    ("paths/route-east.toml", include_str!("../../../packs/test/probe-syn/paths/route-east.toml")),
    ("paths/route-west.toml", include_str!("../../../packs/test/probe-syn/paths/route-west.toml")),
];

pub fn files(set: &[(&str, &str)]) -> Result<PackFiles, PackErr> {
    let v: Vec<(&str, &[u8])> = set.iter().map(|(n, t)| (*n, t.as_bytes())).collect();
    PackFiles::from_memory(&v)
}
