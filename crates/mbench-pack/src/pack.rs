// SPDX-License-Identifier: GPL-3.0-or-later
//! `lbench-scenepack/1` (R12 §7 with the R14 §2.6 reconciliations and the
//! V1-3 dispositions): typed schema, compile rules and records.
//!
//! Schema property (SECV13-10, normative): actions are a closed vocabulary;
//! models, enums and buffer kinds are names compiled to list indices. No
//! integer or string field of a pack ever flows into a native id, a model
//! hash or a handle: native ids come only from the manifest table.

use crate::error::{err, Code, PackErr};
use crate::fsio::{check_ref, PackFiles};
use crate::manifest::{cell_count, ArgShape, Manifest, Proof, RAD_BOUND_BITS, V3_DOMAINS, V3_ROT, V3_ROTKEY, V3_WORLD};
use crate::path;
use crate::plan::{self, Record};
use crate::route::{self, RouteToml};
use crate::tree;
use crate::vocab::{CapStatus, Vocab};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const SCHEMA: &str = "lbench-scenepack/1";
/// Most positions in `order`.
pub const MAX_POSITIONS: usize = plan::MAX_SCENE as usize;
pub const TITLE_MAX: usize = 60;
pub const NOTES_MAX: usize = 200;
/// V1-5b.VS (SECVS-7): the Director's fixed load-sequence timings, mirrored
/// from `director/director.h` (`LB_SETTLE_MS`, `LB_WINDOW_MS`,
/// `LB_PRESTREAM_MS`, `LB_ARRIVE_CAP_MS`, `LB_ARRIVE_RADIUS_M`; the mirror is
/// tested against the header text). v0.3: `LB_SETTLE_MS` is the settle of a
/// scene without a settle record (`plan::KIND_SETTLE`); a compiled scene
/// always carries one and settles `settle_min_s..=settle_max_s`.
pub const DIRECTOR_SETTLE_MS: u64 = 60_000;
pub const DIRECTOR_WINDOW_MS: u64 = 60_000;
pub const DIRECTOR_PRESTREAM_MS: u64 = 2_000;
pub const DIRECTOR_ARRIVE_CAP_MS: u64 = 120_000;
pub const DIRECTOR_ARRIVE_RADIUS_M: f32 = 2.0;
/// Per-scene slack (readbacks, staging, teardown) the compiler keeps on top
/// of the Director's timings.
pub const DIRECTOR_MARGIN_MS: u64 = 10_000;
/// Expected per-position overhead (teleport, stream, teardown): the V1-5a
/// formula, used for the expected run length (V1-5a caps, the card).
pub const POSITION_EXPECTED_OVERHEAD_S: u64 = 30;
/// Worst-case per-position overhead (SECVS-7/-8): the expected overhead plus
/// the ARRIVE cap plus the Director's fixed settle, used for plan expiry and
/// the soak.
pub const POSITION_OVERHEAD_S: u64 = POSITION_EXPECTED_OVERHEAD_S + DIRECTOR_ARRIVE_CAP_MS / 1000 + DIRECTOR_SETTLE_MS / 1000;
/// The compiler's `settle_max_s` cap (SECVS-7: raised from 20 to 60).
pub const SETTLE_MAX_CAP_S: u32 = 60;
const _: () = assert!(POSITION_OVERHEAD_S == 210);
const _: () = assert!(POSITION_EXPECTED_OVERHEAD_S * 1000 >= DIRECTOR_PRESTREAM_MS + DIRECTOR_MARGIN_MS);
const _: () = assert!(DIRECTOR_ARRIVE_CAP_MS.is_multiple_of(1000) && DIRECTOR_SETTLE_MS.is_multiple_of(1000));

/// MO-4 (SECMO4-4): host-set fx mode (`pack run --fx`). Never a pack field.
/// Explosion and fire records compile only with `On`, a pack-level
/// `fx_opt_in = true` and the `VsFx` probe step (or the corpus step).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxMode {
    Off,
    On,
}

/// R20 S3a (SECST-10): host-set spawn mode (`pack run --spawn`). Never a
/// pack field. A `spawn-vehicle` event compiles only with `On` and the
/// `VsSpawn` probe step (or the corpus step); `On` without one is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnMode {
    Off,
    On,
}

/// R20 S3a (SECST-10): the spawn point lies this far (m, 3D, inclusive) from
/// the spawn scene's anchor (the player's teleport target); the Director
/// checks the same band against the player's live position before the spawn.
pub const SPAWN_MIN_M: u32 = 6;
pub const SPAWN_MAX_M: u32 = 30;

/// Host-set probe mode (SECV13-1). Never a pack field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeMode {
    Off,
    /// `step` is the approved probe step (SECV14-5): a closed enum with a
    /// compiled-in id set; never a string.
    On { step: ProbeStep },
}

/// The approved probe steps (SECV14-5, PV14-5): a closed enum with exactly
/// seven variants (V1-5b.VS SECVS-6 adds `VsBase`; V1-8 SECMO-2 adds `VsMotion`;
/// MO-3 SECMO3-1 adds `VsWorld` and the v0.1 step `V01`; MO-4 SECMO4-4 adds `VsFx`). Each maps to a compiled-in set of plan-native indices and
/// Director-internal natives; the compiler, the encoder and the run verb
/// refuse anything outside the set (`PROBE_STEP_SET`).
///
/// `LD3Smoke` is the Director run path's step (L-D3); `VsBase` is the
/// vertical-slice scene step (static script camera at a real anchor);
/// `VsMotion` (V1-8) is `VsBase` plus one camera path per scene (the only
/// step whose records may have `kind != 0`, and the only place `c2lite`
/// compiles while `per_frame_tick` is not `in_game`, SECMO-18). `VsWorld`
/// (MO-3) is `VsBase` plus the scene-class density natives, the cap and their
/// readbacks/releases (no path, no explosion, fire or spawn); `V01` is
/// `VsWorld`'s sets united with `VsMotion`'s (paths and the `c2lite`
/// exemption included, no fx). `VsFx` (MO-4, SECMO4-7) is `VsBase` plus the
/// sterile density natives, `explosion` and `fire` (Director: `fire_stop`,
/// `fire_count`); no cap, no path. The
/// `Corpus` variant is for the mutation corpus and test code only (gate 8): no CLI path, env
/// value or file can produce it. No string or integer constructor exists in
/// this impl; the CLI maps through [`probe_step_from_cli`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeStep {
    LD3Smoke,
    VsBase,
    VsMotion,
    VsWorld,
    V01,
    VsFx,
    VsSpawn,
    /// R21 S4a (SECDR-4): `VsSpawn` plus the seat (`vehicle = { mode = "seat" }`).
    VsSeat,
    /// R21 S4b/S5/S6 (SECDR-7, -8): `VsSeat` plus the closed-loop drive along
    /// the stress scene's route candidates (`vehicle = { mode = "drive" }` or
    /// the route probe `mode = "probe"`).
    VsDrive,
    /// G1-G3 (BUILD-LOOP-2): the combat scene: `VsFx`'s combat block plus up
    /// to [`FX_COMBAT_SPAWNS_MAX`] spawned vehicles in the fx scene, ownerless
    /// gunfire, the player's walk, a `populated` class and a `c2lite` camera.
    VsCombat,
    /// OL1 (ONE LAUNCH): flights, then the drive, then combat in one game
    /// launch: the union of `V01`'s, `VsDrive`'s and `VsCombat`'s sets. Each
    /// pack compiled under it keeps its own step's rules (a vehicle block
    /// needs mode drive or probe as under `VsDrive`; an fx scene is a combat
    /// scene as under `VsCombat`), and the Director keeps every per-action
    /// guard; the chained plan may hold seated-vehicle scenes (OL2: up to
    /// `plan::MAX_SEATS`) before the last (combat) scene, with a reset after each.
    VsFull,
    Corpus,
}

/// `LD3Smoke`'s plan-native actions (resolved against the manifest; no
/// hard-coded index). V1-5b.1 (SECV15B1-5): `heading` rides with every
/// teleport (benign, player-only, `table_only`).
pub const LD3_SMOKE_ACTIONS: [&str; 5] = ["teleport", "heading", "clock", "weather", "wanted_max"];

/// MO-4 (SECMO4-5): the explosion tag names an fx block may use (the
/// manifest enum `explosion_tag`: grenade 0, car 5, bullet 12; the decoder
/// checks the enum index, SECV15B1-12 closed). Tag 14 (gas) is out until its probe.
pub const EXPLOSION_TAGS: [&str; 3] = ["grenade", "car", "bullet"];
/// R23 combat (`combat = true` in the fx block): the player on foot is the
/// camera subject (gameplay camera, no path); every explosion and fire point
/// [`FX_COMBAT_MIN_M`]..=[`FX_COMBAT_MAX_M`] from the carrier (the player's
/// spot); explosions at least [`FX_COMBAT_MIN_SPACING_S`] apart, at most
/// [`FX_COMBAT_MAX_LIVE_10S`] in any 10 s, tags from [`COMBAT_TAGS`] (gas
/// added). The per-plan cap (24), the fire cap, the tail and `--fx` stay.
/// The Director makes the player invincible for the fx scene and, with no
/// scripted camera, issues an explosion only while the player is at least
/// its compiled-in combat distance (6 m) from the point.
pub const COMBAT_TAGS: [&str; 4] = ["grenade", "car", "bullet", "gas"];
pub const FX_COMBAT_MIN_M: f64 = 8.0;
pub const FX_COMBAT_MAX_M: f64 = 25.0;
pub const FX_COMBAT_MIN_SPACING_S: u32 = 2;
pub const FX_COMBAT_MAX_LIVE_10S: usize = 5;
/// G1-G3 (BUILD-LOOP-2, `--probe vs-combat` only): the combat extras.
/// Gunfire: at most [`FX_SHOTS_MAX`] ownerless bullets (damage 0), at least
/// [`FX_SHOT_MIN_GAP_MS`] apart, from `shot_from` points
/// [`FX_SHOT_FROM_MIN_M`]..=[`FX_SHOT_MAX_M`] m from the carrier to `shot_to`
/// points at most [`FX_SHOT_MAX_M`] m from it; every target at least
/// [`FX_SHOT_TARGET_MIN_M`] and every bullet line at least
/// [`FX_SHOT_LINE_MIN_M`] from the player's whole walk (the carrier and every
/// walk segment): shots go at the ground near the player, never at it.
pub const FX_SHOTS_MAX: u32 = 96;
pub const FX_SHOT_MIN_GAP_MS: u32 = 250;
pub const FX_SHOT_FROM_MIN_M: f64 = 8.0;
pub const FX_SHOT_MAX_M: f64 = 40.0;
pub const FX_SHOT_TARGET_MIN_M: f64 = 4.0;
pub const FX_SHOT_LINE_MIN_M: f64 = 3.0;
/// The player's walk: 1..=[`FX_WALK_MAX`] points, each at most
/// [`FX_WALK_MAX_M`] m from the carrier; every walk segment (from the carrier
/// through each point in order) at least [`FX_COMBAT_MIN_M`] from every
/// explosion and fire point; [`WALK_TIMEOUT_MS`] per leg; legs at least
/// [`FX_WALK_MIN_GAP_S`] apart.
pub const FX_WALK_MAX: usize = 4;
pub const FX_WALK_MAX_M: f64 = 20.0;
pub const FX_WALK_MIN_GAP_S: u32 = 8;
pub const WALK_TIMEOUT_MS: i64 = 30_000;
/// Spawned vehicles in a combat scene (each 6..=30 m from the carrier, spawn
/// events at frames 0, 720, 1440: 3 s apart, as the run-time spawn gap).
pub const FX_COMBAT_SPAWNS_MAX: usize = 3;
/// A combat scene's `c2lite` camera: every key at least this far from every
/// explosion, fire and shot point and from the player's walk.
pub const FX_COMBAT_CAMERA_MIN_M: f64 = 2.5;
/// N13 (combat camera v2, `--probe vs-combat` only): the `shoulder` camera.
/// A scripted camera attached to the player (ATTACH_CAM_TO_ENTITY, relative
/// offset in m: x right, y forward, z up) from the closed `rig` set
/// [`SHOULDER_RIGS`] (pack.toml carries no numbers for it, R1/E5), every rig
/// within the closed bounds below (always behind the player; the manifest
/// `camoff` domain is the same box, checked again at emit and decode),
/// looking at the `look_at` anchor (POINT_CAM_AT_COORD), which is
/// [`SHOULDER_LOOK_MIN_M`]..=[`SHOULDER_LOOK_MAX_M`] from the carrier; the
/// player equips the pistol ([`SHOULDER_WEAPON_AT_MS`] into the window). The
/// camera rides at most about 4 m from the player, who stays 8+ m from every
/// fx point (combat rules), so the camera keeps 3.5+ m from them.
pub const SHOULDER_OFFSET_X_MAX_M: f64 = 1.5;
pub const SHOULDER_OFFSET_Y_MIN_M: f64 = -5.0;
pub const SHOULDER_OFFSET_Y_MAX_M: f64 = -2.0;
pub const SHOULDER_OFFSET_Z_MIN_M: f64 = 0.0;
pub const SHOULDER_OFFSET_Z_MAX_M: f64 = 2.5;
pub const SHOULDER_LOOK_MIN_M: f64 = 8.0;
pub const SHOULDER_LOOK_MAX_M: f64 = 40.0;
pub const SHOULDER_FOV: f64 = 55.0;
/// N13: the closed shoulder rigs (name, offset x right / y forward / z up, m).
pub const SHOULDER_RIGS: [(&str, [f64; 3]); 3] = [("close-right", [0.8, -3.5, 1.2]), ("close-left", [-0.8, -3.5, 1.2]), ("wide-right", [1.2, -4.5, 1.6])];

/// N13: the offset of a shoulder rig name, only if it lies inside the bounds
/// (NaN fails closed: "inside" only when every comparison holds).
pub fn shoulder_offset(rig: &str) -> Option<[f64; 3]> {
    let inside = |v: f64, lo: f64, hi: f64| v >= lo && v <= hi;
    SHOULDER_RIGS.iter().find(|(n, _)| *n == rig).map(|(_, o)| *o).filter(|o| {
        inside(o[0], -SHOULDER_OFFSET_X_MAX_M, SHOULDER_OFFSET_X_MAX_M) && inside(o[1], SHOULDER_OFFSET_Y_MIN_M, SHOULDER_OFFSET_Y_MAX_M) && inside(o[2], SHOULDER_OFFSET_Z_MIN_M, SHOULDER_OFFSET_Z_MAX_M)
    })
}
pub const SHOULDER_WEAPON_AT_MS: u32 = 1000;
/// MO-4 (SECMO4-2, R15 4.2): fx limits. Spacing between explosions in a scene
/// (compiler), explosions per plan, fires per scene, the tail after the last
/// event, the least distance of an fx point from every camera key and from the
/// carrier (the scene anchor), and the first event time.
pub const FX_MIN_SPACING_S: u32 = 5;
pub const FX_MAX_EXPLOSIONS: u32 = plan::MAX_EXPLOSIONS_PER_PLAN as u32;
pub const FX_MAX_FIRES: usize = 2;
pub const FX_TAIL_S: u32 = 10;
pub const FX_CAMERA_MIN_M: f64 = 40.0;
pub const FX_CARRIER_MIN_M: f64 = 30.0;
/// R21 S7 (close explosions, `close = true` in the fx block): every point at
/// least [`FX_CLOSE_CAMERA_MIN_M`] from every camera key and at most
/// [`FX_CLOSE_MAX_M`] from the carrier and from every camera key (the carrier
/// minimum stays [`FX_CARRIER_MIN_M`]). 25 m is the closest camera distance
/// on record without a fault: the test-copy console run fired 8 tag-0
/// explosions 30 m around the player with the gameplay camera a few metres
/// behind it (R15 effects 55). The other limits (spacing, live per 10 s,
/// per plan, tail) are unchanged.
pub const FX_CLOSE_CAMERA_MIN_M: f64 = 25.0;
pub const FX_CLOSE_MAX_M: f64 = 60.0;
/// MO-4 (SECMO4-2): at most this many explosions live in any 10 s (compiler).
pub const FX_MAX_LIVE_10S: usize = 2;
/// `LD3Smoke`'s Director-internal natives: the readbacks, `PLAYER_PED_ID`,
/// and the game timer of the streaming wait. LD3Smoke has no camera, fire
/// or spawn, so it needs no camera teardown native. V1-5b.VS (SECVS-6): its
/// teleport implies the load sequence's freeze and collision natives.
/// MO-3 (SECMO3-1): a clock record adds `clock_minutes`, a weather record
/// `weather_next` and `weather_clear_persist` (every step with clock and weather).
pub const LD3_SMOKE_DIRECTOR: [&str; 10] = ["player_ped_id", "game_timer", "entity_coords", "clock_hours", "freeze", "request_collision", "has_collision", "clock_minutes", "weather_next", "weather_clear_persist"];

/// V1-5b.VS (SECVS-6): `VsBase`'s plan-native actions.
pub const VS_BASE_ACTIONS: [&str; 12] = ["teleport", "heading", "clock", "weather", "wanted_max", "clear_area", "cam_create", "cam_active", "cam_coord", "cam_rot", "cam_fov", "render_cams"];
/// V1-5b.VS (SECVS-6): `VsBase`'s Director-internal natives (LD3Smoke's set
/// plus the camera teardown natives).
pub const VS_BASE_DIRECTOR: [&str; 12] = ["player_ped_id", "game_timer", "entity_coords", "clock_hours", "cam_render_off", "cam_destroy", "freeze", "request_collision", "has_collision", "clock_minutes", "weather_next", "weather_clear_persist"];
/// V1-8 (SECMO-2): `VsMotion`'s plan-native actions (exactly `VsBase`'s).
pub const VS_MOTION_ACTIONS: [&str; 12] = VS_BASE_ACTIONS;
/// V1-8 (SECMO-2): `VsMotion`'s Director-internal natives: `VsBase`'s plus
/// the camera-path readiness/readback natives and the focus pair.
pub const VS_MOTION_DIRECTOR: [&str; 17] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "cam_rendering",
    "final_cam_coord",
    "frame_count",
    "focus_set",
    "focus_clear",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
];
/// MO-3 (SECMO3-1): the six scene-class density natives (sterile: all at 0
/// every tick; populated: peds and vehicles at the level every tick).
pub const DENSITY_ACTIONS: [&str; 6] = ["density_peds", "density_vehicles", "density_random_vehicles", "density_parked", "density_scenario", "density_ambient_peds"];
/// MO-3 (SECMO3-1): `VsWorld`'s plan-native actions: `VsBase`'s, the six
/// density natives and the cap (no explosion, fire or spawn).
pub const VS_WORLD_ACTIONS: [&str; 19] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
];
/// MO-3 (SECMO3-1): `VsWorld`'s Director-internal natives: `VsBase`'s plus
/// the DENSITY tick coverage (`frame_count`) and the cap restore.
pub const VS_WORLD_DIRECTOR: [&str; 14] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "density_cap_restore",
];
/// MO-4 (SECMO4-7): `VsFx`'s plan-native actions: `VsBase`'s, the six sterile
/// density natives, `explosion` and `fire` (no cap: an fx scene is sterile).
pub const VS_FX_ACTIONS: [&str; 20] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "explosion",
    "fire",
];
/// MO-4 (SECMO4-1, -7): `VsFx`'s Director-internal natives: `VsBase`'s, the
/// DENSITY tick coverage, the fire stop and the fire count.
pub const VS_FX_DIRECTOR: [&str; 16] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "fire_stop",
    "fire_count",
    "player_invincible",
];
/// G1-G3: `VsCombat`'s plan-native actions: `VsFx`'s plus the density cap,
/// the vehicle spawn, the gunfire and the walk.
pub const VS_COMBAT_ACTIONS: [&str; 28] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
    "explosion",
    "fire",
    "spawn_vehicle",
    "gunfire",
    "walk",
    // R26 S8: the crowd readback carrier (never issued).
    "crowd",
    // N13: the over-the-shoulder camera (attach, look-at) and the visible weapon.
    "cam_attach",
    "cam_point",
    "weapon",
];
/// G1-G3: `VsCombat`'s Director-internal natives: `VsFx`'s plus the cap
/// restore, the vehicle teardown and seat scan (`VsSpawn`'s) and the camera
/// path's readiness, readback and focus (`VsMotion`'s).
pub const VS_COMBAT_DIRECTOR: [&str; 30] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "fire_stop",
    "fire_count",
    "player_invincible",
    "density_cap_restore",
    "veh_mission",
    "veh_exists",
    "veh_delete",
    "veh_delete_entity",
    "seat_ped",
    "cam_rendering",
    "final_cam_coord",
    "focus_set",
    "focus_clear",
    // R26 S8: the crowd count.
    "crowd_set_new",
    "crowd_near",
    "crowd_size",
    "crowd_set_free",
];
/// R20 S3a (SECST-10): `VsSpawn`'s plan-native actions: `VsWorld`'s plus the
/// one `spawn_vehicle` record (never issued as a native; the Director spawns
/// through the pinned ViceHook `spawnVehicle` export).
pub const VS_SPAWN_ACTIONS: [&str; 20] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
    "spawn_vehicle",
];
/// R20 S3a (SECST-3): `VsSpawn`'s Director-internal natives: `VsWorld`'s plus
/// the vehicle teardown (mission entity, exists readback, the two deletes).
pub const VS_SPAWN_DIRECTOR: [&str; 19] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "density_cap_restore",
    "veh_mission",
    "veh_exists",
    "veh_delete",
    "veh_delete_entity",
    "seat_ped",
];
/// R21 S4a (SECDR-4): `VsSeat`'s plan-native actions: `VsSpawn`'s plus the
/// one `seat_vehicle` carrier (never issued as a native).
pub const VS_SEAT_ACTIONS: [&str; 21] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
    "spawn_vehicle",
    "seat_vehicle",
];
/// R21 S4a (SECDR-4, -9): `VsSeat`'s Director-internal natives: `VsSpawn`'s
/// plus the seat set and the wanted cap read/restore/readback.
pub const VS_SEAT_DIRECTOR: [&str; 33] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "density_cap_restore",
    "veh_mission",
    "veh_exists",
    "veh_delete",
    "veh_delete_entity",
    "veh_seat",
    "veh_in",
    "on_foot",
    "unseat",
    "leave",
    // F7: the one ground placement of the seated vehicle.
    "veh_ground",
    "wanted_get_max",
    "wanted_restore",
    "wanted_level",
    "seat_ped",
    "ped_in_any",
    "ped_collision",
    "ped_place",
    "ped_heading",
    // H2: the player invincible while seated.
    "player_invincible",
];
/// R21 S4b/S5/S6: `VsDrive`'s plan-native actions: `VsSeat`'s plus the
/// `drive_point` carrier (never issued as a native).
pub const VS_DRIVE_ACTIONS: [&str; 23] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
    "spawn_vehicle",
    "seat_vehicle",
    "drive_point",
    // R26 S8: the crowd readback carrier (never issued).
    "crowd",
];
/// R21 S4b/S5/S6 (SECDR-7, -8): `VsDrive`'s Director-internal natives:
/// `VsSeat`'s plus the drive writes, the vehicle readback and the stop.
pub const VS_DRIVE_DIRECTOR: [&str; 42] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "frame_count",
    "density_cap_restore",
    "veh_mission",
    "veh_exists",
    "veh_delete",
    "veh_delete_entity",
    "veh_seat",
    "veh_in",
    "on_foot",
    "unseat",
    "leave",
    // F7: the one ground placement of the seated vehicle.
    "veh_ground",
    "wanted_get_max",
    "wanted_restore",
    "wanted_level",
    "veh_coords",
    "veh_velocity",
    "veh_heading",
    "veh_stop",
    "veh_freeze",
    "seat_ped",
    "ped_in_any",
    "ped_collision",
    "ped_place",
    "ped_heading",
    // H2: the player invincible while seated.
    "player_invincible",
    // R26 S8: the crowd count.
    "crowd_set_new",
    "crowd_near",
    "crowd_size",
    "crowd_set_free",
];
/// MO-3 (N4, the v0.1 step): `V01`'s plan-native actions: `VsWorld`'s plus
/// (R26 S8) the never-issued crowd readback carrier.
pub const V01_ACTIONS: [&str; 20] = [
    "teleport",
    "heading",
    "clock",
    "weather",
    "wanted_max",
    "clear_area",
    "cam_create",
    "cam_active",
    "cam_coord",
    "cam_rot",
    "cam_fov",
    "render_cams",
    "density_peds",
    "density_vehicles",
    "density_random_vehicles",
    "density_parked",
    "density_scenario",
    "density_ambient_peds",
    "density_cap",
    "crowd",
];
/// MO-3 (N4): `V01`'s Director-internal natives: `VsWorld`'s united with
/// `VsMotion`'s (no fx native).
pub const V01_DIRECTOR: [&str; 22] = [
    "player_ped_id",
    "game_timer",
    "entity_coords",
    "clock_hours",
    "cam_render_off",
    "cam_destroy",
    "freeze",
    "request_collision",
    "has_collision",
    "cam_rendering",
    "final_cam_coord",
    "frame_count",
    "focus_set",
    "focus_clear",
    "clock_minutes",
    "weather_next",
    "weather_clear_persist",
    "density_cap_restore",
    // R26 S8: the crowd count.
    "crowd_set_new",
    "crowd_near",
    "crowd_size",
    "crowd_set_free",
];

fn action_set(m: &Manifest, actions: &[&str]) -> Vec<u16> {
    (0..m.table.len()).filter(|&i| m.exec(i).is_some_and(|e| actions.contains(&e.action.as_str()))).map(|i| i as u16).collect()
}

/// OL1: the sorted, deduplicated union of index sets.
fn union(sets: &[Vec<u16>]) -> Vec<u16> {
    let mut v: Vec<u16> = sets.iter().flatten().copied().collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn director_names(m: &Manifest, names: &[&str]) -> Vec<u16> {
    let mut v: Vec<u16> = names.iter().filter_map(|a| m.director_native(a).map(|(i, _)| i)).collect();
    v.sort_unstable();
    v
}

impl ProbeStep {
    /// Plan-native table indices this step allows, ascending.
    pub fn plan_set(self, m: &Manifest) -> Vec<u16> {
        match self {
            Self::LD3Smoke => action_set(m, &LD3_SMOKE_ACTIONS),
            Self::VsBase => action_set(m, &VS_BASE_ACTIONS),
            Self::VsMotion => action_set(m, &VS_MOTION_ACTIONS),
            Self::VsWorld => action_set(m, &VS_WORLD_ACTIONS),
            Self::V01 => action_set(m, &V01_ACTIONS),
            Self::VsFx => action_set(m, &VS_FX_ACTIONS),
            Self::VsSpawn => action_set(m, &VS_SPAWN_ACTIONS),
            Self::VsSeat => action_set(m, &VS_SEAT_ACTIONS),
            Self::VsDrive => action_set(m, &VS_DRIVE_ACTIONS),
            Self::VsCombat => action_set(m, &VS_COMBAT_ACTIONS),
            Self::VsFull => union(&[action_set(m, &V01_ACTIONS), action_set(m, &VS_DRIVE_ACTIONS), action_set(m, &VS_COMBAT_ACTIONS)]),
            Self::Corpus => (0..m.table.len()).map(|i| i as u16).collect(),
        }
    }

    /// Director-internal native indices this step allows, ascending. R21:
    /// every step but the corpus also allows the player guard's readbacks
    /// (a teleport adds them to the call set).
    pub fn director_set(self, m: &Manifest) -> Vec<u16> {
        let mut v = self.director_set_own(m);
        if self != Self::Corpus {
            v.extend(director_names(m, &crate::manifest::DIRECTOR_GUARD));
            // R23 find 3: the world restore (a weather record adds it).
            v.extend(director_names(m, &crate::manifest::DIRECTOR_WORLD));
            v.sort_unstable();
            v.dedup();
        }
        v
    }

    fn director_set_own(self, m: &Manifest) -> Vec<u16> {
        match self {
            Self::LD3Smoke => director_names(m, &LD3_SMOKE_DIRECTOR),
            Self::VsBase => director_names(m, &VS_BASE_DIRECTOR),
            Self::VsMotion => director_names(m, &VS_MOTION_DIRECTOR),
            Self::VsWorld => director_names(m, &VS_WORLD_DIRECTOR),
            Self::V01 => director_names(m, &V01_DIRECTOR),
            Self::VsFx => director_names(m, &VS_FX_DIRECTOR),
            Self::VsSpawn => director_names(m, &VS_SPAWN_DIRECTOR),
            Self::VsSeat => director_names(m, &VS_SEAT_DIRECTOR),
            Self::VsDrive => director_names(m, &VS_DRIVE_DIRECTOR),
            Self::VsCombat => director_names(m, &VS_COMBAT_DIRECTOR),
            Self::VsFull => union(&[director_names(m, &V01_DIRECTOR), director_names(m, &VS_DRIVE_DIRECTOR), director_names(m, &VS_COMBAT_DIRECTOR)]),
            Self::Corpus => Vec::new(),
        }
    }

    /// R26 S8: the steps whose probe scenes carry the crowd readback (one
    /// never-issued `crowd` record per probe scene; the Director counts peds
    /// and vehicles near the player at 1 Hz in the window).
    pub fn crowd(self) -> bool {
        matches!(self, Self::V01 | Self::VsDrive | Self::VsCombat | Self::VsFull)
    }

    /// OL1: the steps whose fx scene is a combat scene (gunfire, the walk,
    /// up to three spawns, the shoulder camera): `VsCombat` and `VsFull`.
    pub fn combat(self) -> bool {
        matches!(self, Self::VsCombat | Self::VsFull)
    }

    /// V1-8: true when this step's records may be path records
    /// (`kind != 0`). MO-3: `V01` carries the motion scenes of the v0.1 pack.
    pub fn allows_paths(self) -> bool {
        matches!(self, Self::VsMotion | Self::V01 | Self::VsCombat | Self::VsFull | Self::Corpus)
    }

    /// V1-8 (SECMO-18) as extended by MO-3 (N4): the steps under which `c2lite`
    /// compiles while `per_frame_tick` is not `in_game`.
    pub fn c2lite_exempt(self) -> bool {
        matches!(self, Self::VsMotion | Self::V01 | Self::VsCombat | Self::VsFull)
    }

    /// MO-3 (SECMO3-9, -10): the steps whose density records come only from a
    /// scene class (`setup.population`); a legacy `setup.density` or `density`
    /// event is refused under them.
    /// MO-4: the test-only step that still compiles legacy explosion, smoke
    /// and fire events (and any fx pack without `--fx`).
    pub fn legacy_fx(self) -> bool {
        matches!(self, Self::Corpus)
    }

    pub fn class_density_only(self) -> bool {
        matches!(self, Self::VsWorld | Self::V01 | Self::VsFx | Self::VsSpawn | Self::VsSeat | Self::VsDrive | Self::VsCombat | Self::VsFull)
    }

    /// `PROBE_STEP_SET` unless every record's index is in this step's set
    /// and (V1-8) every path record (`kind != 0`) is in a step that allows
    /// paths.
    pub fn check_records(self, m: &Manifest, records: &[Record]) -> Result<(), PackErr> {
        let set = self.plan_set(m);
        if let Some(r) = records.iter().find(|r| !set.contains(&r.index)) {
            return err(Code::ProbeStepSet, format!("plan index {} is outside the probe step's set", r.index));
        }
        // v0.3: a settle record (never issued) is allowed in every step.
        if !self.allows_paths() && records.iter().any(|r| r.kind != plan::KIND_ACTION && r.kind != plan::KIND_SETTLE) {
            return err(Code::ProbeStepSet, "a camera path is outside the probe step's set");
        }
        Ok(())
    }
}

const PROBE_STEP_UNKNOWN_DETAIL: &str = "--probe accepts only the approved step name";

/// The only map from CLI text to a probe step (SECV14-5, PV14-5; SECVS-6;
/// V1-8 SECMO-2; MO-3 SECMO3-1): exactly `ld3-smoke` (byte-exact) is
/// `LD3Smoke`, exactly `vs-base` is `VsBase`, exactly `vs-motion` is
/// `VsMotion`, exactly `vs-world` is `VsWorld`, exactly `v01` is `V01`,
/// (MO-4, SECMO4-4) exactly `vs-fx` is `VsFx` and (R20 S3a, SECST-10)
/// exactly `vs-spawn` is `VsSpawn`, (R21 S4a) exactly `vs-seat` is
/// `VsSeat`, (R21 S4b) exactly `vs-drive` is `VsDrive`, (G1-G3) exactly
/// `vs-combat` is `VsCombat`, (OL1) exactly `vs-full` is `VsFull`; anything else is
/// `PROBE_STEP_UNKNOWN`.
pub fn probe_step_from_cli(s: &str) -> Result<ProbeStep, PackErr> {
    match s {
        "ld3-smoke" => Ok(ProbeStep::LD3Smoke),
        "vs-base" => Ok(ProbeStep::VsBase),
        "vs-motion" => Ok(ProbeStep::VsMotion),
        "vs-world" => Ok(ProbeStep::VsWorld),
        "v01" => Ok(ProbeStep::V01),
        "vs-fx" => Ok(ProbeStep::VsFx),
        "vs-spawn" => Ok(ProbeStep::VsSpawn),
        "vs-seat" => Ok(ProbeStep::VsSeat),
        "vs-drive" => Ok(ProbeStep::VsDrive),
        "vs-combat" => Ok(ProbeStep::VsCombat),
        "vs-full" => Ok(ProbeStep::VsFull),
        _ => err(Code::ProbeStepUnknown, PROBE_STEP_UNKNOWN_DETAIL),
    }
}

/// Scene class (SECV13-1: a closed enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Gate,
    Controlled,
    Spectacle,
    Detector,
    Flight,
    Probe,
    /// R20 S1 (SECST-12): a stress scene. Scored only in its own sub-score,
    /// never in the main score or an A/B gate set; carries a route.
    Stress,
}

impl Class {
    pub fn parse(s: &str) -> Option<Class> {
        Some(match s {
            "gate" => Class::Gate,
            "controlled" => Class::Controlled,
            "spectacle" => Class::Spectacle,
            "detector" => Class::Detector,
            "flight" => Class::Flight,
            "probe" => Class::Probe,
            "stress" => Class::Stress,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Gate => "gate",
            Class::Controlled => "controlled",
            Class::Spectacle => "spectacle",
            Class::Detector => "detector",
            Class::Flight => "flight",
            Class::Probe => "probe",
            Class::Stress => "stress",
        }
    }
}

// ------------------------------------------------------------------ schema

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PackToml {
    schema: String,
    pack: PackHdr,
    scene: Vec<Scene>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PackHdr {
    id: String,
    version: String,
    title: String,
    notes: Option<String>,
    license: String,
    game_build: GameBuild,
    requires_backend: Vec<String>,
    order: Vec<String>,
    /// Required in a plain pack; v0.3: optional in an fx or spawn pack (an
    /// unscored staging step only). Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor_scene: Option<String>,
    warmup: Warmup,
    max_world_minutes: Option<u32>,
    /// MO-4 (SECMO4-4): the pack's explicit fx opt-in (needed with an fx
    /// scene, refused without one). Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fx_opt_in: Option<bool>,
    /// Phase 1: a preset id of [`PRESETS`] (run-test.ps1 applies it to the
    /// test copy's settings.ini). Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
}

/// Phase 1: the closed preset table (ids only; the settings keys and values
/// live in tools\run-test.ps1 `Get-PresetValues`, the one writer).
pub const UNSCORED_TAG: &str = "unscored";

pub const PRESETS: &[&str] = &[
    "1440p-native-fg-off", "1440p-quality-fg-on", "1080p-quality-fg-off", "1080p-native-fg-off", "1080p-native-fg-on", "1080p-quality-fg-on", "1080p-balanced-fg-off",
    "1080p-balanced-fg-on", "1080p-performance-fg-off", "1080p-performance-fg-on", "1440p-native-fg-on", "1440p-quality-fg-off", "1440p-balanced-fg-off", "1440p-balanced-fg-on",
    "1440p-performance-fg-off", "1440p-performance-fg-on", "4k-native-fg-off", "4k-native-fg-on", "4k-quality-fg-off", "4k-quality-fg-on", "4k-balanced-fg-off", "4k-balanced-fg-on",
    "4k-performance-fg-off", "4k-performance-fg-on",
];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct GameBuild {
    version: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Warmup {
    Pass,
    Launch,
    None,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Hint {
    Cpu,
    Gpu,
    Vram,
    Stream,
    Mixed,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    id: String,
    title: String,
    notes: Option<String>,
    class: String,
    tags: Vec<String>,
    bottleneck_hint: Hint,
    anchor: String,
    requires: Requires,
    setup: Setup,
    camera: Camera,
    events: Option<Vec<Event>>,
    timeline: Timeline,
    measure: Measure,
    /// MO-4 (SECMO4-2, -6): the scene's fx block (the last scene of an fx
    /// pack only). Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fx: Option<Fx>,
    /// R20 S1: a stress scene's route, `paths/<name>.toml` with
    /// `kind = "route"`. Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
    /// R21 S4a (SECDR-4): the spawn scene's vehicle mode (the player is seated
    /// in the spawned vehicle). Skipped in the canonical JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vehicle: Option<Vehicle>,
}

/// R21 S4a: what the Director does with the spawned vehicle (a closed enum;
/// the `seat_vehicle` record's cell 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum VehicleMode {
    /// Seat the player in the driver seat and hold (no input, no writes).
    Seat,
    /// R21 S4b/S5: seat, then the Director's closed-loop drive along the
    /// scene's route (laps or out-and-back), the fallback routes after a block.
    Drive,
    /// R21 S6: seat, then drive every route candidate once in order and
    /// record its reachability (`ROUTE <s> <k> <code>`).
    Probe,
}

impl VehicleMode {
    fn cell(self) -> i64 {
        match self {
            VehicleMode::Seat => 0,
            VehicleMode::Drive => 1,
            VehicleMode::Probe => 2,
        }
    }
}

/// R21 S4b: route candidates per scene (the route plus at most 7 fallbacks),
/// route points per plan, and the largest distance from the spawn point to a
/// candidate's first point (the controller never crosses the map in a
/// straight line to reach its start).
pub const DRIVE_CANDIDATES_MAX: usize = 8;
pub const DRIVE_POINTS_MAX: usize = 96;
pub const DRIVE_START_MAX_M: f64 = 60.0;

/// R21 S4a (SECDR-4): the vehicle block of the spawn scene. R21 S4b:
/// `fallback` names further route files (`paths/<name>.toml`, kind route),
/// tried in order after the scene's route is blocked (mode drive), or probed
/// after it (mode probe).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Vehicle {
    mode: VehicleMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback: Option<Vec<String>>,
}

/// MO-4: what an fx block runs (a closed enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum FxKind {
    Explosions,
    Fire,
    Both,
}

/// MO-4 (SECMO4-2, -5, -6): the fx block. Points are anchor ids from
/// `anchors.toml` (never coordinates); tags are names; every number is a
/// count or whole seconds. Explosion `i` fires at `start_s + i * rate_s` s
/// after `MEASURE_OPEN` at `points[i % len]` with `tags[i % len]`; fires
/// start at `start_s` at `fire_points`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Fx {
    kind: FxKind,
    start_s: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_events: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    points: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fire_points: Option<Vec<String>>,
    /// R21 S7: the close variant (points 25..=60 m from the camera keys,
    /// 30..=60 m from the carrier). Absent = the default distances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    close: Option<bool>,
    /// R23: the combat variant (gameplay camera, points 8..=25 m from the
    /// carrier, 2 s spacing, gas allowed). Absent = not combat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    combat: Option<bool>,
    /// G1 (`vs-combat`): ownerless bullets: `shots` of them from `start_s`,
    /// `shot_every_ms` apart, bullet i from `shot_from[i % n]` to
    /// `shot_to[i % m]`. Absent = no gunfire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shots: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shot_every_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shot_from: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shot_to: Option<Vec<String>>,
    /// G3 (`vs-combat`): the player walks to `walk_to[i]` at `walk_start_s +
    /// i * walk_every_s`. Absent = the player stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    walk_to: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    walk_start_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    walk_every_s: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Requires {
    backend: Vec<String>,
    runner_caps: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
enum Hud {
    #[serde(rename = "try-hide")]
    TryHide,
    #[serde(rename = "keep")]
    Keep,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    time: Option<String>,
    weather: Option<String>,
    wanted_max: Option<i64>,
    wanted_clear: Option<bool>,
    hud: Option<Hud>,
    clear_area_m: Option<f64>,
    density: Option<Density>,
    /// MO-3 (SECMO3-9): the scene class, `sterile` or `populated`. Skipped in
    /// the canonical JSON when absent, so every older pack keeps its hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    population: Option<Population>,
    /// MO-3 (SECMO3-9): a `populated` scene's multiplier, one of
    /// [`POPULATED_LEVELS`]; absent for `sterile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    population_level: Option<f64>,
}

/// MO-3 (SECMO3-9): the scene class (a closed enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Population {
    Sterile,
    Populated,
}

/// MO-3 (SECMO3-9): the closed set of `populated` levels (peds and vehicles
/// multipliers); the cap is emitted only for a level above 1.0.
pub const POPULATED_LEVELS: [f64; 2] = [1.0, 3.0];
/// MO-3 (SECMO3-12): the clock a classed scene pins when `setup.time` is
/// absent (compiled into a record, so it is in the plan and the pack hash).
pub const DEFAULT_CLOCK: (i64, i64) = (12, 0);

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Density {
    peds: f64,
    vehicles: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Camera {
    #[serde(rename = "type")]
    kind: String,
    path: Option<String>,
    /// N13 (`shoulder` only): the anchor the camera looks at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look_at: Option<String>,
    /// N13 (`shoulder` only): the rig name (one of [`SHOULDER_RIGS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rig: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Event {
    at_frame: u32,
    action: String,
    at: Option<String>,
    tag: Option<i64>,
    size: Option<f64>,
    audible: Option<bool>,
    invisible: Option<bool>,
    max_children: Option<i64>,
    model: Option<String>,
    value: Option<f64>,
    radius_m: Option<f64>,
    time: Option<String>,
    weather: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Timeline {
    settle_min_s: u32,
    settle_max_s: u32,
    window_s: u32,
    warm: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Primary {
    RenderedFps,
    Lowest5sWindow,
    StallRate,
    TimeToReadyS,
    SlopePer10min,
    PerEntityMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Secondary {
    Entities,
    DrawsMedian,
    GpuBusy,
    VramPeakVsBudget,
    StallRate,
    PipelineCreations,
    RefusalsPerMin,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Measure {
    primary: Primary,
    secondary: Option<Vec<Secondary>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AnchorsToml {
    anchor: Vec<Anchor>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Region {
    CityCore,
    CityCoast,
    PortIndustrial,
    BeachStrip,
    Wetland,
    InlandVista,
    InlandTown,
    OpenWater,
    Highway,
    Interior,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    id: String,
    pos: [f64; 3],
    heading_deg: f64,
    region_class: Region,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Interp {
    Linear,
    CatmullRom,
}

/// V1-8 (M2): the streaming focus of a camera path (`focus = "camera"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Focus {
    Camera,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PathToml {
    interp: Interp,
    /// V1-8: absent = no streaming focus. Skipped in the canonical JSON when
    /// absent, so every older pack keeps its `pack_sha256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    focus: Option<Focus>,
    key: Vec<Key>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Key {
    t_s: f64,
    pos: [f64; 3],
    rot_deg: [f64; 3],
    fov: f64,
}

// ------------------------------------------------------------------ output

/// R32 M5: expected crowd band of a scene (pack metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CrowdBand {
    #[serde(rename = "sterile")]
    Sterile,
    #[serde(rename = "populated-1")]
    Populated1,
    #[serde(rename = "populated-3")]
    Populated3,
}

impl CrowdBand {
    pub fn token(self) -> &'static str {
        match self {
            CrowdBand::Sterile => "sterile",
            CrowdBand::Populated1 => "populated-1",
            CrowdBand::Populated3 => "populated-3",
        }
    }
}

/// R32 M6: camera motion coverage of one scene's path (numbers only).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MotionMeta {
    pub yaw_span_deg: f64,
    pub angular_rate_mean_deg_s: f64,
    pub angular_rate_max_deg_s: f64,
    pub translation_mean_mps: f64,
    pub translation_max_mps: f64,
    pub fov_min_deg: f64,
    pub fov_max_deg: f64,
    pub path_s: f64,
    pub window_s: u32,
}

/// R32 M4/M5/M6: per-scene metadata emitted at compile (never in the pack hash).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneMeta {
    pub time_min: Option<u16>,
    pub population: Option<CrowdBand>,
    /// First 12 hex of SHA-256(anchor + 0 + path); never the names or coordinates.
    pub pair_sha12: String,
    pub motion: Option<MotionMeta>,
}

/// One position of the compiled run order.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneSummary {
    pub position: usize,
    pub id: String,
    pub class: &'static str,
    pub duration_s: u32,
    /// D3: the measuring window length (screenshots are taken mid-window).
    pub window_s: u32,
    pub records: usize,
    pub warm: bool,
    /// R20 S1: a stress scene's canonical route hash ([`route::route_sha256`]).
    pub route_sha256: Option<[u8; 32]>,
    /// v0.2: the scene carries the tag `unscored` (a "does it render" check):
    /// it is measured and shown but is in no score.
    pub unscored: bool,
    /// R21 S4b/S6: a drive or probe scene's route candidates in order (the
    /// route, then the fallbacks): their canonical hashes; empty otherwise.
    pub candidates_sha256: Vec<[u8; 32]>,
    /// R32 M4/M5/M6: clock, expected crowd band, pair hash and motion metadata.
    pub meta: SceneMeta,
}

/// A compiled pack: records plus derived facts. Holds no canonical JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Compiled {
    pub pack_id: String,
    /// Phase 1: the pack's preset id (one of [`PRESETS`]), when it names one.
    pub preset: Option<String>,
    pub version: String,
    pub pack_sha256: [u8; 32],
    pub probe_enabled: bool,
    /// The probe step the records were checked against (SECV14-5); the
    /// encoder re-applies the check. Never encoded into the plan.
    pub probe_step: Option<ProbeStep>,
    pub records: Vec<Record>,
    pub scenes: Vec<SceneSummary>,
    /// The expected run length (SECVS-8): per position settle_max + window +
    /// [`POSITION_EXPECTED_OVERHEAD_S`]. Feeds the V1-5a caps and the card
    /// only; never expiry, soak or wall.
    pub max_run_ms: u64,
    /// The worst-case run length (SECVS-8): per position settle_max + window
    /// + [`POSITION_OVERHEAD_S`]. Feeds plan expiry and the soak.
    pub worst_run_ms: u64,
    /// MO-4 (SECMO4-3): the position of the fx scene (always the last), if any.
    pub fx_scene: Option<u16>,
    /// R20 S3a (SECST-10): the position of the vehicle spawn scene (always the
    /// last), if any.
    pub spawn_scene: Option<u16>,
}

// ------------------------------------------------------------------ helpers

fn id_ok(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// SECV13-10: no control character (C0, DEL, C1) and no bidi override or
/// isolate; length capped; spoiler denylist.
fn text(what: &str, s: &str, max: usize, v: &Vocab) -> Result<(), PackErr> {
    let bad = |c: char| {
        let u = c as u32;
        u <= 0x1F || (0x7F..=0x9F).contains(&u) || (0x202A..=0x202E).contains(&u) || (0x2066..=0x2069).contains(&u)
    };
    if s.chars().any(bad) {
        return err(Code::PackText, format!("{what}: control or bidi character"));
    }
    if s.chars().count() > max || s.trim().is_empty() {
        return err(Code::PackText, format!("{what}: length must be 1..={max}"));
    }
    if v.spoiler_hit(s).is_some() {
        return err(Code::Spoiler, format!("{what}: spoiler-denylist hit"));
    }
    Ok(())
}

/// A value for one arg cell, before its domain check.
#[derive(Debug, Clone)]
enum Val {
    I(i64),
    F(f64),
    B(bool),
    Name(String),
    /// Director-owned handle, entity or buffer: the cell(s) stay zero.
    Slot,
    /// V1-5b.1: one Vector3 (2 cells); radians already applied for `rot`.
    V3([f64; 3]),
}

/// V1-5b.1 (D4): degrees to radians in f64 (rounded to f32 by `cell`).
fn rad(deg: f64) -> f64 {
    deg * std::f64::consts::PI / 180.0
}

/// One f64 as f32 bits when finite, not subnormal and in `[lo, hi]` (bits).
fn f32_in(x: f64, lo: u32, hi: u32) -> Option<u32> {
    let f = x as f32;
    (x.is_finite() && plan::f32_bits_in(f.to_bits(), lo, hi)).then_some(f.to_bits())
}

/// The cells of one arg (1 or 2, V1-5b.1).
fn cell(m: &Manifest, what: &str, shape: ArgShape, v: &Val) -> Result<Vec<u64>, PackErr> {
    let dom = || PackErr::new(Code::ArgDomain, format!("{what}: value outside its domain"));
    match (shape, v) {
        (ArgShape::Entity(_), Val::Slot) => Ok(vec![0, 0]),
        (ArgShape::V3(d), Val::V3(p)) => {
            let dm = V3_DOMAINS.get(d as usize).ok_or_else(dom)?;
            let x = f32_in(p[0], dm.lo[0], dm.hi[0]).ok_or_else(dom)?;
            let y = f32_in(p[1], dm.lo[1], dm.hi[1]).ok_or_else(dom)?;
            let z = f32_in(p[2], dm.lo[2], dm.hi[2]).ok_or_else(dom)?;
            Ok(vec![u64::from(x) | (u64::from(y) << 32), u64::from(z)])
        }
        (ArgShape::Rad, Val::F(x)) => Ok(vec![u64::from(f32_in(*x, RAD_BOUND_BITS | 0x8000_0000, RAD_BOUND_BITS).ok_or_else(dom)?)]),
        _ => cell1(m, what, shape, v).map(|c| vec![c]),
    }
}

fn cell1(m: &Manifest, what: &str, shape: ArgShape, v: &Val) -> Result<u64, PackErr> {
    let dom = || PackErr::new(Code::ArgDomain, format!("{what}: value outside its domain"));
    match (shape, v) {
        (ArgShape::I32 { lo, hi }, Val::I(x)) => {
            if *x < lo as i64 || *x > hi as i64 {
                return Err(dom());
            }
            Ok((*x as i32) as u32 as u64)
        }
        (ArgShape::F32 { lo, hi }, Val::F(x)) => {
            let f = *x as f32;
            if !x.is_finite() || !f.is_finite() || f.is_subnormal() || f < lo as f32 || f > hi as f32 {
                return Err(dom());
            }
            Ok(f.to_bits() as u64)
        }
        (ArgShape::Bool, Val::B(b)) => Ok(*b as u64),
        (ArgShape::Enum(l) | ArgShape::Model(l), Val::Name(n)) => {
            let list = &m.lists[l as usize];
            list.values.iter().position(|x| x == n).map(|i| i as u64).ok_or_else(|| PackErr::new(Code::UnknownName, format!("{what}: {n:?} is not in list {}", list.name)))
        }
        (ArgShape::Handle(_) | ArgShape::Buffer(_), Val::Slot) => Ok(0),
        _ => err(Code::Manifest, format!("{what}: value does not fit the manifest arg shape")),
    }
}

struct Ctx<'a> {
    m: &'a Manifest,
    class: Class,
    position: u16,
    out: Vec<Record>,
}

#[derive(Clone, Copy, Default)]
struct At {
    frame: u32,
    ms: u32,
    every: u16,
}

impl Ctx<'_> {
    /// Emit one action record (`kind 0`) for `action` with proof and domain checks.
    fn emit(&mut self, action: &str, vals: &[Val], at: At) -> Result<(), PackErr> {
        self.emit_kind(action, vals, at, plan::KIND_ACTION, None)
    }

    /// V1-8: emit one record of `kind`. A path key's `cam_rot` v3 is checked
    /// in `rotkey`; `knot` (a `cam_coord` key) goes to the cell after the
    /// entry's cells.
    fn emit_kind(&mut self, action: &str, vals: &[Val], at: At, kind: u8, knot: Option<f32>) -> Result<(), PackErr> {
        let m = self.m;
        let Some(e) = m.entry(action) else { return err(Code::ActionUnsupported, format!("{action}: not in the manifest")) };
        if e.proof == Proof::Disputed {
            return err(Code::ProofDisputed, format!("{action}: the native is disputed"));
        }
        if self.class != Class::Probe && m.effective_proof(e) != Proof::InGame {
            return err(Code::ProofTooLow, format!("{action}: proof below in_game in a {} scene", self.class.as_str()));
        }
        if vals.len() != e.args.len() {
            return err(Code::Manifest, format!("{action}: arg count"));
        }
        // V1-5b.1 (SECV15B1-11): a cell cursor (2-cell args shift later cells).
        let mut cells = vec![0u64; m.k];
        if cell_count(&e.args) > m.k {
            return err(Code::Manifest, format!("{action}: more cells than K"));
        }
        let mut c = 0usize;
        for (shape, v) in e.args.iter().zip(vals) {
            let shape = match *shape {
                ArgShape::V3(V3_ROT) if kind == plan::KIND_PATH_KEY => ArgShape::V3(V3_ROTKEY),
                s => s,
            };
            for x in cell(m, action, shape, v)? {
                cells[c] = x;
                c += 1;
            }
        }
        if let Some(k) = knot {
            let kc = cells.get_mut(c).ok_or_else(|| PackErr::new(Code::Manifest, format!("{action}: no cell for the knot")))?;
            *kc = u64::from(f32_in(f64::from(k), 0, plan::PATH_KNOT_MAX_BITS).ok_or_else(|| PackErr::new(Code::PathBounds, format!("{action}: knot outside [0, 16384]")))?);
        }
        let index = e.index.ok_or_else(|| PackErr::new(Code::ProofDisputed, action.to_string()))?;
        self.out.push(Record { index, budget: e.budget as u8, kind, scene: self.position, every_frames: at.every, native_id: e.native_id, at_frame: at.frame, at_ms: at.ms, cells });
        Ok(())
    }

    /// v0.3: the scene's settle record, right after `heading`; it names the
    /// `teleport` entry and is never issued (the Director reads its bounds).
    fn emit_settle(&mut self, min_s: u32, max_s: u32) -> Result<(), PackErr> {
        let m = self.m;
        let e = m.entry(plan::SETTLE_ACTION).ok_or_else(|| PackErr::new(Code::Manifest, "teleport"))?;
        let index = e.index.ok_or_else(|| PackErr::new(Code::ProofDisputed, "teleport"))?;
        let (Ok(lo), Ok(hi)) = (u8::try_from(min_s), u8::try_from(max_s)) else { return err(Code::Timing, "settle out of range") };
        if plan::settle_fields(plan::settle_cell(lo, hi)).is_none() {
            return err(Code::Timing, "settle out of range");
        }
        let mut cells = vec![0u64; m.k];
        cells[0] = plan::settle_cell(lo, hi);
        self.out.push(Record { index, budget: e.budget as u8, kind: plan::KIND_SETTLE, scene: self.position, every_frames: 0, native_id: e.native_id, at_frame: 0, at_ms: 0, cells });
        Ok(())
    }

    /// V1-8 (SECMO-3): the path header, right after `render_cams`; it names
    /// the scene's `cam_create` entry.
    fn emit_header(&mut self, h: plan::PathHeader) -> Result<(), PackErr> {
        let m = self.m;
        let e = m.entry(plan::HEADER_ACTION).ok_or_else(|| PackErr::new(Code::Manifest, "cam_create"))?;
        if self.class != Class::Probe && m.effective_proof(e) != Proof::InGame {
            return err(Code::ProofTooLow, format!("path header: proof below in_game in a {} scene", self.class.as_str()));
        }
        let index = e.index.ok_or_else(|| PackErr::new(Code::ProofDisputed, "cam_create"))?;
        let mut cells = vec![0u64; m.k];
        cells[0] = h.cell();
        self.out.push(Record { index, budget: e.budget as u8, kind: plan::KIND_PATH_HEADER, scene: self.position, every_frames: 0, native_id: e.native_id, at_frame: 0, at_ms: 0, cells });
        Ok(())
    }
}

fn hhmm(s: &str) -> Result<(i64, i64), PackErr> {
    let bad = || PackErr::new(Code::Schema, "time must be HH:MM");
    let (h, mm) = s.split_once(':').ok_or_else(bad)?;
    if h.len() != 2 || mm.len() != 2 || !h.chars().chain(mm.chars()).all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    Ok((h.parse().map_err(|_| bad())?, mm.parse().map_err(|_| bad())?))
}

/// V1-5b.1 (D4): a position is one `v3` value.
fn xyz(p: [f64; 3]) -> Val {
    Val::V3(p)
}

/// R12 §7.4: the only things events may do.
pub const R12_ACTIONS: [&str; 16] = ["explosion", "smoke", "fire", "bullet", "light", "lightning", "spawn-ped", "spawn-vehicle", "freeze", "density", "clear-area", "time-step", "weather-set", "blackout", "fov-set", "input"];

/// The fields an event action needs and may carry (v1 subset of R12).
fn event_fields(action: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    Some(match action {
        "explosion" | "smoke" => (&["at", "tag", "size"], &["audible", "invisible"]),
        "fire" => (&["at", "max_children"], &[]),
        "spawn-ped" | "spawn-vehicle" => (&["at", "model"], &[]),
        "density" => (&["value"], &[]),
        "clear-area" => (&["at", "radius_m"], &[]),
        "time-step" => (&["time"], &[]),
        "weather-set" => (&["weather"], &[]),
        "fov-set" => (&["value"], &[]),
        _ => return None,
    })
}

fn present(e: &Event) -> Vec<&'static str> {
    let flags = [
        (e.at.is_some(), "at"),
        (e.tag.is_some(), "tag"),
        (e.size.is_some(), "size"),
        (e.audible.is_some(), "audible"),
        (e.invisible.is_some(), "invisible"),
        (e.max_children.is_some(), "max_children"),
        (e.model.is_some(), "model"),
        (e.value.is_some(), "value"),
        (e.radius_m.is_some(), "radius_m"),
        (e.time.is_some(), "time"),
        (e.weather.is_some(), "weather"),
    ];
    flags.into_iter().filter(|(b, _)| *b).map(|(_, n)| n).collect()
}

// ------------------------------------------------------------------ compile

/// Compile a pack with fx off (every caller but `pack run --fx` and the fx
/// tests). Refusals are named (A2); see `FORMAT.md` for the rules.
pub fn compile(files: &PackFiles, m: &Manifest, v: &Vocab, probe: &ProbeMode) -> Result<Compiled, PackErr> {
    compile_fx(files, m, v, probe, FxMode::Off)
}

/// Compile a pack with the host fx mode (MO-4, SECMO4-4).
pub fn compile_fx(files: &PackFiles, m: &Manifest, v: &Vocab, probe: &ProbeMode, fx: FxMode) -> Result<Compiled, PackErr> {
    compile_modes(files, m, v, probe, fx, SpawnMode::Off)
}

/// Compile a pack with the host fx mode (MO-4, SECMO4-4) and the host spawn
/// mode (R20 S3a, SECST-10).
pub fn compile_modes(files: &PackFiles, m: &Manifest, v: &Vocab, probe: &ProbeMode, fx: FxMode, spawn: SpawnMode) -> Result<Compiled, PackErr> {
    for name in files.files.keys() {
        check_ref(name)?;
        if v.spoiler_hit(name).is_some() {
            return err(Code::Spoiler, "a file name hits the spoiler denylist");
        }
    }
    let pack_bytes = files.get("pack.toml").ok_or_else(|| PackErr::new(Code::PackMissing, "pack.toml"))?;
    let anchors_bytes = files.get("anchors.toml").ok_or_else(|| PackErr::new(Code::PackMissing, "anchors.toml"))?;
    let pt = tree::parse("pack.toml", pack_bytes)?;
    tree::no_coords("pack.toml", &pt)?;
    let at = tree::parse("anchors.toml", anchors_bytes)?;
    let mut paths: BTreeMap<String, PathToml> = BTreeMap::new();
    let mut routes: BTreeMap<String, RouteToml> = BTreeMap::new();
    for (name, bytes) in &files.files {
        if name.starts_with("paths/") {
            let t = tree::parse(name, bytes)?;
            // R20 S1: a `kind = "route"` file is a stress route, never a camera path.
            if route::is_route(&t) {
                let r: RouteToml = tree::typed(name, t)?;
                route::check(name, &r)?;
                routes.insert(name.clone(), r);
            } else {
                paths.insert(name.clone(), tree::typed(name, t)?);
            }
        }
    }
    check_actions(&pt)?;
    let pack: PackToml = tree::typed("pack.toml", pt)?;
    let anchors: AnchorsToml = tree::typed("anchors.toml", at)?;

    // Pack header.
    if pack.schema != SCHEMA {
        return err(Code::Schema, "schema must be lbench-scenepack/1");
    }
    let h = &pack.pack;
    if !id_ok(&h.id) {
        return err(Code::BadId, "pack.id");
    }
    let semver = h.version.split('.').collect::<Vec<_>>();
    if semver.len() != 3 || semver.iter().any(|p| p.is_empty() || p.len() > 6 || !p.chars().all(|c| c.is_ascii_digit())) {
        return err(Code::Schema, "pack.version must be MAJOR.MINOR.PATCH");
    }
    text("pack.title", &h.title, TITLE_MAX, v)?;
    if let Some(n) = &h.notes {
        text("pack.notes", n, NOTES_MAX, v)?;
    }
    if h.license.is_empty() || h.license.len() > 64 || !h.license.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')) {
        return err(Code::Schema, "pack.license must be an SPDX id");
    }
    if h.game_build.version != m.version {
        return err(Code::GameBuild, format!("pack is for game build {}, the manifest is {}", h.game_build.version, m.version));
    }
    if h.max_world_minutes.is_some_and(|x| !(1..=240).contains(&x)) {
        return err(Code::Schema, "pack.max_world_minutes must be 1..=240");
    }
    for c in &h.requires_backend {
        if v.cap(c).is_none() {
            return err(Code::UnknownCap, format!("pack.requires_backend: {c}"));
        }
    }

    // Anchors.
    // V1-5b.1 (D4): the anchor map keeps heading_deg (for the `heading` record).
    let mut anchor_pos: BTreeMap<&str, ([f64; 3], f64)> = BTreeMap::new();
    for a in &anchors.anchor {
        if !id_ok(&a.id) || anchor_pos.contains_key(a.id.as_str()) {
            return err(Code::BadId, "anchor id");
        }
        if a.pos == [0.0; 3] {
            return err(Code::PackCoords, format!("anchor {}: zero position", a.id));
        }
        if !(0.0..360.0).contains(&a.heading_deg) {
            return err(Code::Schema, format!("anchor {}: heading_deg must be 0..360", a.id));
        }
        anchor_pos.insert(a.id.as_str(), (a.pos, a.heading_deg));
    }

    // Scenes.
    let mut by_id: BTreeMap<&str, (&Scene, Class)> = BTreeMap::new();
    for s in &pack.scene {
        if !id_ok(&s.id) || by_id.contains_key(s.id.as_str()) {
            return err(Code::BadId, format!("scene id {:?}", s.id));
        }
        let class = Class::parse(&s.class).ok_or_else(|| PackErr::new(Code::UnknownClass, format!("scene {}: class {:?}", s.id, s.class)))?;
        text(&format!("scene {}: title", s.id), &s.title, TITLE_MAX, v)?;
        if let Some(n) = &s.notes {
            text(&format!("scene {}: notes", s.id), n, NOTES_MAX, v)?;
        }
        if s.tags.is_empty() {
            return err(Code::UnknownTag, format!("scene {}: at least one tag", s.id));
        }
        if let Some(t) = s.tags.iter().find(|t| !v.tags.contains(t)) {
            return err(Code::UnknownTag, format!("scene {}: {t}", s.id));
        }
        for c in &s.requires.backend {
            if v.cap(c).is_none() {
                return err(Code::UnknownCap, format!("scene {}: {c}", s.id));
            }
            if !h.requires_backend.contains(c) {
                return err(Code::CapUnion, format!("scene {}: {c} is missing from pack.requires_backend", s.id));
            }
        }
        if let Some(rc) = &s.requires.runner_caps {
            if rc.iter().any(|c| !(1..=32).contains(&c.len()) || !c.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_')) {
                return err(Code::Schema, format!("scene {}: runner_caps", s.id));
            }
        }
        if !anchor_pos.contains_key(s.anchor.as_str()) {
            return err(Code::AnchorUnknown, format!("scene {}: anchor {}", s.id, s.anchor));
        }
        scene_rules(s, class, &paths, v, probe)?;
        stress_rules(s, class, &routes)?;
        by_id.insert(s.id.as_str(), (s, class));
    }
    // D2: no two scored scenes may share both the anchor and the camera path (or route): a copy with only the density changed measures the same spot twice. No path (gameplay camera) is not compared.
    // Applies to the release packs (id `v<digits>[-suffix]`); test fixtures and placeholder packs repeat spots on purpose.
    let release = h.id.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if release {
        let mut seen: BTreeMap<(&str, &str), &str> = BTreeMap::new();
        for s in pack.scene.iter().filter(|s| !s.tags.iter().any(|t| t == UNSCORED_TAG)) {
            let Some(route) = s.route.as_deref().or(s.camera.path.as_deref()) else { continue };
            if let Some(first) = seen.insert((s.anchor.as_str(), route), s.id.as_str()) {
                return err(Code::Schema, format!("scenes {first} and {} share the same anchor and path", s.id));
            }
        }
    }

    // Order.
    // MO-4 (SECMO4-4) / R20 S3a (SECST-10): an fx or spawn scene is the last position (fx_pack_rules,
    // spawn_pack_rules). v0.3: such a pack is that scene alone, or one unscored staging anchor scene
    // (`staging_rules`) then that scene; every other pack opens with its anchor scene.
    let fx_ids: Vec<&str> = pack.scene.iter().filter(|s| s.fx.is_some()).map(|s| s.id.as_str()).collect();
    let spawn_ids: Vec<&str> = pack.scene.iter().filter(|s| s.events.as_deref().unwrap_or(&[]).iter().any(|e| e.action == "spawn-vehicle")).map(|s| s.id.as_str()).collect();
    let special = !fx_ids.is_empty() || !spawn_ids.is_empty();
    let min_len = if special { 1 } else { 2 };
    if h.order.len() < min_len || h.order.len() > MAX_POSITIONS {
        return err(Code::Order, format!("order must have {min_len}..={MAX_POSITIONS} positions"));
    }
    if let Some(x) = h.order.iter().find(|x| !by_id.contains_key(x.as_str())) {
        return err(Code::Order, format!("order names an unknown scene {x:?}"));
    }
    if let Some(s) = pack.scene.iter().find(|s| !h.order.contains(&s.id)) {
        return err(Code::Order, format!("scene {} is not in order", s.id));
    }
    let anchor = h.anchor_scene.as_deref();
    if anchor.is_some_and(|a| !by_id.contains_key(a)) {
        return err(Code::Order, "anchor_scene is not a scene");
    }
    let tail = h.order.len() - 1;
    if special {
        // v0.3 shapes: [X] (no anchor scene) or [staging, X] (an unscored anchor scene, `staging_rules`);
        // the scored-anchor shape (first and just before the last scene) stays valid.
        let ok = match anchor {
            None => h.order.len() == 1,
            Some(a) if by_id[a].0.tags.iter().any(|t| t == UNSCORED_TAG) => {
                h.order.len() == 2 && h.order[0] == a && staging_rules(by_id[a].0).is_ok()
            }
            Some(a) => h.order.len() >= 2 && h.order.first().map(String::as_str) == Some(a) && h.order.get(h.order.len() - 2).map(String::as_str) == Some(a),
        };
        if !ok {
            if let Some(a) = anchor.filter(|a| by_id[*a].0.tags.iter().any(|t| t == UNSCORED_TAG)) {
                staging_rules(by_id[a].0)?;
            }
            return err(Code::AnchorOrder, "an fx or spawn pack is its last scene alone, one unscored staging anchor scene and then it, or the anchor scene first and just before the last scene");
        }
    } else {
        let Some(a) = anchor else { return err(Code::Order, "anchor_scene is required (an fx or spawn pack may omit it)") };
        // v0.2: a plain pack whose unscored anchor scene (a quick "does it render" spin) runs once, first,
        // needs no closing repeat: every other scene is a moving one.
        let opening_only = h.order.iter().filter(|x| x.as_str() == a).count() == 1 && by_id[a].0.tags.iter().any(|t| t == UNSCORED_TAG);
        if h.order.first().map(String::as_str) != Some(a) || (!opening_only && h.order.get(tail).map(String::as_str) != Some(a)) {
            return err(Code::AnchorOrder, "the anchor scene must be first and last (or, unscored, first only)");
        }
    }
    let spawn_scene = spawn_pack_rules(m, h, &spawn_ids, &fx_ids, &by_id, &anchor_pos, probe, spawn)?;
    vehicle_rules(&pack.scene, &spawn_ids, probe, &routes, &anchor_pos)?;
    let fx_scene = fx_pack_rules(h, &fx_ids, &by_id, &anchor_pos, &paths, probe, fx)?;
    stress_order(&h.order, tail, anchor.unwrap_or(""), &by_id)?;
    let mut seen_warm = false;
    for (i, id) in h.order.iter().enumerate() {
        let warm = by_id[id.as_str()].0.timeline.warm;
        if i > 0 && warm {
            seen_warm = true;
        }
        if !warm && seen_warm {
            return err(Code::Timing, format!("first-hit scene {id} must come before the warm pass"));
        }
    }

    // Probe mode.
    let any_probe = by_id.values().any(|(_, c)| *c == Class::Probe);
    match probe {
        ProbeMode::Off if any_probe => return err(Code::ProbeNotEnabled, "a probe scene needs the host probe mode"),
        ProbeMode::On { .. } if !any_probe => return err(Code::ProbeUnused, "probe mode without a probe scene"),
        _ => {}
    }

    // Records.
    let mut records = Vec::new();
    let mut scenes = Vec::new();
    let mut max_run_ms = 0u64;
    let mut worst_run_ms = 0u64;
    for (pos, id) in h.order.iter().enumerate() {
        let (s, class) = by_id[id.as_str()];
        let mut cx = Ctx { m, class, position: pos as u16, out: Vec::new() };
        // MO-4: legacy explosion/smoke/fire events compile only under the corpus
        // step; under any other probe step they are outside its set, else FX_RULE.
        let legacy_fx = match probe {
            ProbeMode::On { step } if step.legacy_fx() => None,
            ProbeMode::On { .. } => Some(Code::ProbeStepSet),
            ProbeMode::Off => Some(Code::FxRule),
        };
        scene_records(&mut cx, s, &anchor_pos, &paths, &routes, legacy_fx)?;
        // R26 S8: the crowd readback carrier, last in each probe scene of a crowd step.
        if class == Class::Probe && matches!(probe, ProbeMode::On { step } if step.crowd()) {
            cx.emit("crowd", &[], At::default())?;
        }
        if !plan::budget_ok(&cx.out) {
            return err(Code::Budget, format!("scene {id}: explosions over 4 per frame, 8 live or 24, fires over 2, spawns over 16 or under 3 s apart"));
        }
        let t = &s.timeline;
        max_run_ms += (u64::from(t.settle_max_s) + u64::from(t.window_s) + POSITION_EXPECTED_OVERHEAD_S) * 1000;
        worst_run_ms += scene_worst_ms(t);
        let route_sha256 = s.route.as_ref().map(|r| route::route_sha256(&routes[r]));
        let candidates_sha256 = match &s.vehicle {
            Some(v) if matches!(v.mode, VehicleMode::Drive | VehicleMode::Probe) => s.route.iter().chain(v.fallback.iter().flatten()).map(|r| route::route_sha256(&routes[r])).collect(),
            _ => Vec::new(),
        };
        scenes.push(SceneSummary { position: pos, id: id.clone(), class: class.as_str(), duration_s: t.settle_max_s + t.window_s, window_s: t.window_s, records: cx.out.len(), warm: t.warm, route_sha256, unscored: s.tags.iter().any(|t| t == UNSCORED_TAG), candidates_sha256, meta: scene_meta_of(s, &paths) });
        records.extend(cx.out);
    }
    if !plan::budget_ok(&records) {
        return err(Code::Budget, format!("more than {} spawns or {} fires in the pack, or over 8 live explosions across scenes", plan::MAX_SPAWNS, plan::MAX_FIRES_PER_PLAN));
    }
    if records.is_empty() || records.len() > plan::max_records(m) {
        return err(Code::PlanCount, format!("{} records (1..={})", records.len(), plan::max_records(m)));
    }
    // SECV14-5: every record inside the probe step's compiled-in set.
    let probe_step = match probe {
        ProbeMode::On { step } => {
            step.check_records(m, &records)?;
            Some(*step)
        }
        ProbeMode::Off => None,
    };

    // Canonical JSON (in memory only) and pack_sha256.
    let mut scene_sorted = pack.scene.clone();
    scene_sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut anchor_sorted = anchors.anchor.clone();
    anchor_sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut doc = serde_json::json!({
        "schema": pack.schema,
        "pack": serde_json::to_value(&pack.pack).expect("json"),
        "scene": serde_json::to_value(&scene_sorted).expect("json"),
        "anchor": serde_json::to_value(&anchor_sorted).expect("json"),
        "paths": serde_json::to_value(&paths).expect("json"),
    });
    // R20 S1: routes join the hash only when present, so every older pack keeps its pack_sha256.
    if !routes.is_empty() {
        doc["routes"] = serde_json::to_value(&routes).expect("json");
    }
    let pack_sha256 = Sha256::digest(crate::canon::to_bytes(&doc)).into();
    if h.preset.as_deref().is_some_and(|p| !PRESETS.contains(&p)) {
        return err(Code::PresetUnknown, "preset is not in the closed preset table");
    }
    Ok(Compiled { pack_id: h.id.clone(), preset: h.preset.clone(), version: h.version.clone(), pack_sha256, probe_enabled: matches!(probe, ProbeMode::On { .. }), probe_step, records, scenes, max_run_ms, worst_run_ms, fx_scene, spawn_scene })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// R32 M4: first 12 hex of SHA-256(anchor + NUL + path); no names or coordinates.
fn pair_sha12(anchor: &str, path: Option<&str>) -> String {
    let mut h = Sha256::new();
    h.update(anchor.as_bytes());
    h.update(b"\0");
    h.update(path.unwrap_or("").as_bytes());
    let d = h.finalize();
    d.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// R32 M6: yaw span, angular rate, translation, FOV range and path/window seconds.
fn motion_meta(p: &PathToml, window_s: u32) -> MotionMeta {
    let keys = &p.key;
    let keys_ms: Vec<f64> = keys.iter().map(|k| (k.t_s * 1000.0).round()).collect();
    let path_s = keys_ms.last().copied().unwrap_or(0.0) / 1000.0;
    let (mut yaw_min, mut yaw_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut fov_min, mut fov_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for k in keys {
        yaw_min = yaw_min.min(k.rot_deg[2]);
        yaw_max = yaw_max.max(k.rot_deg[2]);
        fov_min = fov_min.min(k.fov);
        fov_max = fov_max.max(k.fov);
    }
    if keys.is_empty() {
        yaw_min = 0.0;
        yaw_max = 0.0;
        fov_min = 0.0;
        fov_max = 0.0;
    }
    let (mut ang_total, mut ang_max, mut dist_total, mut dist_max) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for (i, w) in keys.windows(2).enumerate() {
        let dt = (keys_ms[i + 1] - keys_ms[i]) / 1000.0;
        if dt <= 0.0 {
            continue;
        }
        let dr = [0, 1, 2].map(|c| w[1].rot_deg[c] - w[0].rot_deg[c]);
        let ang = (dr[0] * dr[0] + dr[1] * dr[1] + dr[2] * dr[2]).sqrt();
        ang_total += ang;
        ang_max = ang_max.max(ang / dt);
        let dist = ((w[1].pos[0] - w[0].pos[0]).powi(2) + (w[1].pos[1] - w[0].pos[1]).powi(2) + (w[1].pos[2] - w[0].pos[2]).powi(2)).sqrt();
        dist_total += dist;
        dist_max = dist_max.max(dist / dt);
    }
    let (ang_mean, dist_mean) = if path_s > 0.0 { (ang_total / path_s, dist_total / path_s) } else { (0.0, 0.0) };
    MotionMeta {
        yaw_span_deg: round2(if keys.len() >= 2 { yaw_max - yaw_min } else { 0.0 }),
        angular_rate_mean_deg_s: round2(ang_mean),
        angular_rate_max_deg_s: round2(ang_max),
        translation_mean_mps: round2(dist_mean),
        translation_max_mps: round2(dist_max),
        fov_min_deg: round2(fov_min),
        fov_max_deg: round2(fov_max),
        path_s: round2(path_s),
        window_s,
    }
}

/// R32 M4/M5/M6: the scene metadata computed at compile, where the path keys are parsed.
fn scene_meta_of(s: &Scene, paths: &BTreeMap<String, PathToml>) -> SceneMeta {
    let time_min = match (&s.setup.time, s.setup.population) {
        (Some(t), _) => hhmm(t).ok().filter(|(h, m)| (0..24).contains(h) && (0..60).contains(m)).map(|(h, m)| (h * 60 + m) as u16),
        (None, Some(_)) => Some((DEFAULT_CLOCK.0 * 60 + DEFAULT_CLOCK.1) as u16),
        (None, None) => None,
    };
    let population = match s.setup.population {
        Some(Population::Sterile) => Some(CrowdBand::Sterile),
        Some(Population::Populated) => Some(if s.setup.population_level.unwrap_or(1.0) > 2.0 { CrowdBand::Populated3 } else { CrowdBand::Populated1 }),
        None => None,
    };
    let route_or_path = s.camera.path.as_deref().or(s.route.as_deref());
    let motion = s.camera.path.as_ref().and_then(|p| paths.get(p)).map(|p| motion_meta(p, s.timeline.window_s));
    SceneMeta { time_min, population, pair_sha12: pair_sha12(&s.anchor, route_or_path), motion }
}

/// A scene's worst-case budget (ms): settle_max + window + [`POSITION_OVERHEAD_S`].
fn scene_worst_ms(t: &Timeline) -> u64 {
    (u64::from(t.settle_max_s) + u64::from(t.window_s) + POSITION_OVERHEAD_S) * 1000
}

/// SECVS-7: the longest a scene can take in the Director for a pack settle
/// cap `settle_max_s` (v0.3) and window of `window_s` (the Director's window is `max(LB_WINDOW_MS, last key + 1 s)`,
/// the last key <= `window_s`), plus [`DIRECTOR_MARGIN_MS`].
pub fn director_scene_ms(settle_max_s: u32, window_s: u32) -> u64 {
    DIRECTOR_PRESTREAM_MS + DIRECTOR_ARRIVE_CAP_MS + u64::from(settle_max_s) * 1000 + DIRECTOR_WINDOW_MS.max(u64::from(window_s) * 1000 + 1000) + DIRECTOR_MARGIN_MS
}

/// UNKNOWN_ACTION on the parsed tree (numeric actions are RAW_ID already).
fn check_actions(t: &toml::Table) -> Result<(), PackErr> {
    let Some(toml::Value::Array(scenes)) = t.get("scene") else { return Ok(()) };
    for s in scenes {
        let Some(toml::Value::Array(evs)) = s.get("events") else { continue };
        for e in evs {
            if let Some(toml::Value::String(a)) = e.get("action") {
                if !R12_ACTIONS.contains(&a.as_str()) {
                    return err(Code::UnknownAction, format!("action {a:?}"));
                }
            }
        }
    }
    Ok(())
}

fn scene_rules(s: &Scene, class: Class, paths: &BTreeMap<String, PathToml>, v: &Vocab, probe: &ProbeMode) -> Result<(), PackErr> {
    let t = &s.timeline;
    let id = &s.id;
    let events = s.events.as_deref().unwrap_or(&[]);
    // Camera.
    let keys = match s.camera.kind.as_str() {
        "engine-interp" => return err(Code::CameraUnsupported, format!("scene {id}: engine-interp is refused in v1 (until X10)")),
        "gameplay" => {
            if s.camera.path.is_some() {
                return err(Code::Schema, format!("scene {id}: a gameplay camera takes no path"));
            }
            0
        }
        // N13: the over-the-shoulder camera of a combat scene (vs-combat only).
        "shoulder" => {
            shoulder_rules(s, probe)?;
            0
        }
        "static" | "c2lite" => {
            let p = s.camera.path.as_deref().ok_or_else(|| PackErr::new(Code::Schema, format!("scene {id}: camera.path is required")))?;
            check_ref(p)?;
            if !p.starts_with("paths/") || p.matches('/').count() != 1 {
                return err(Code::PackPath, format!("scene {id}: camera.path must be paths/<name>.toml"));
            }
            let path = paths.get(p).ok_or_else(|| PackErr::new(Code::PackMissing, p.to_string()))?;
            let n = path.key.len();
            if s.camera.kind == "static" && n != 1 {
                return err(Code::Schema, format!("scene {id}: a static camera has exactly one key"));
            }
            if s.camera.kind == "static" && path.focus.is_some() {
                return err(Code::PathBounds, format!("scene {id}: focus needs a c2lite camera"));
            }
            if s.camera.kind == "c2lite" {
                if n < 2 {
                    return err(Code::Schema, format!("scene {id}: a c2lite path has at least two keys"));
                }
                // SECMO-18 (V1-8 revision, plan-verifier REVISE 2): c2lite compiles
                // with per_frame_tick in game, or under the `VsMotion` probe step
                // (the L-M1 evidence run) and (MO-3, N4) the v0.1 step `V01`;
                // everywhere else CAP_MISSING.
                let exempt = matches!(probe, ProbeMode::On { step } if step.c2lite_exempt());
                if v.cap("per_frame_tick") != Some(CapStatus::InGame) && !exempt {
                    return err(Code::CapMissing, format!("scene {id}: c2lite needs per_frame_tick in game on {} (or the vs-motion probe step)", v.backend));
                }
                path_rules(id, flight_caps(class, &s.tags), t, path)?;
            } else {
                let mut last = -1.0f64;
                for (i, k) in path.key.iter().enumerate() {
                    if (i == 0 && k.t_s != 0.0) || k.t_s <= last || k.t_s > f64::from(t.window_s) {
                        return err(Code::Timing, format!("scene {id}: path keys start at 0, increase and end within the window"));
                    }
                    last = k.t_s;
                }
            }
            n
        }
        other => return err(Code::Schema, format!("scene {id}: camera type {other:?}")),
    };
    if s.camera.kind != "shoulder" && (s.camera.look_at.is_some() || s.camera.rig.is_some()) {
        return err(Code::Schema, format!("scene {id}: look_at and rig need a shoulder camera"));
    }
    // Timing.
    if t.settle_max_s > SETTLE_MAX_CAP_S || t.settle_min_s > t.settle_max_s {
        return err(Code::Timing, format!("scene {id}: settle must be min <= max <= {SETTLE_MAX_CAP_S} s"));
    }
    let window_cap = if keys > 0 { 60 } else { 600 };
    if t.window_s == 0 || t.window_s > window_cap {
        return err(Code::Timing, format!("scene {id}: window must be 1..={window_cap} s"));
    }
    // SECVS-7: the scene's worst-case budget covers the Director's fixed
    // load sequence (prestream, ARRIVE cap, settle, window) plus slack.
    if scene_worst_ms(t) < director_scene_ms(t.settle_max_s, t.window_s) {
        return err(Code::Timing, format!("scene {id}: settle + window + {POSITION_OVERHEAD_S} s is below the Director's load sequence"));
    }
    // Events.
    for e in events {
        if e.at_frame > plan::MAX_FRAME {
            return err(Code::Timing, format!("scene {id}: at_frame over {}", plan::MAX_FRAME));
        }
        let Some((need, may)) = event_fields(&e.action) else {
            return err(Code::ActionUnsupported, format!("scene {id}: action {} is not in v1", e.action));
        };
        let have = present(e);
        if let Some(f) = need.iter().find(|f| !have.contains(f)) {
            return err(Code::Schema, format!("scene {id}: {} needs {f}", e.action));
        }
        if let Some(f) = have.iter().find(|f| !need.contains(f) && !may.contains(f)) {
            return err(Code::Schema, format!("scene {id}: {} takes no {f}", e.action));
        }
        if e.action == "fov-set" && keys == 0 {
            return err(Code::ClassRule, format!("scene {id}: fov-set needs a scripted camera"));
        }
        // V1-8: a camera path sets the FOV every tick; a one-shot FOV in the
        // same scene is refused (the decoder refuses it too, PATH_SHAPE).
        if e.action == "fov-set" && s.camera.kind == "c2lite" {
            return err(Code::ClassRule, format!("scene {id}: fov-set conflicts with the camera path"));
        }
    }
    world_rules(s, probe)?;
    // Class rules (R12 §7.6 3).
    let fx = s.fx.is_some() || events.iter().any(|e| matches!(e.action.as_str(), "explosion" | "smoke" | "fire"));
    let spawns = events.iter().any(|e| e.action.starts_with("spawn-"));
    let ok = match class {
        Class::Gate => events.is_empty() && !spawns,
        Class::Controlled => !fx,
        Class::Spectacle => !events.is_empty() || s.fx.is_some(),
        Class::Flight => s.camera.kind == "c2lite",
        Class::Detector | Class::Probe => true,
        // R20 S1: no fx and no pack spawn event (a stress spawn is a Director action, S3).
        // R21 S4b: except the one vehicle spawn of a drive or probe scene
        // (spawn_pack_rules and vehicle_rules still apply: --spawn, vs-drive).
        Class::Stress => {
            let drives = s.vehicle.as_ref().is_some_and(|v| matches!(v.mode, VehicleMode::Drive | VehicleMode::Probe));
            !fx && (!spawns || (drives && events.iter().filter(|e| e.action.starts_with("spawn-")).all(|e| e.action == "spawn-vehicle")))
        }
    };
    if !ok {
        return err(Code::ClassRule, format!("scene {id}: breaks the {} class rule", class.as_str()));
    }
    Ok(())
}

/// N13: the `shoulder` camera's own rules: only under `--probe vs-combat` in
/// a combat fx scene, no path, a `look_at` anchor (its distance is checked
/// with the combat rules) and a `rig` from the closed set, inside the bounds.
fn shoulder_rules(s: &Scene, probe: &ProbeMode) -> Result<(), PackErr> {
    let id = &s.id;
    if !matches!(probe, ProbeMode::On { step } if step.combat()) {
        return err(Code::ProbeStepSet, format!("scene {id}: a shoulder camera compiles only under --probe vs-combat or vs-full"));
    }
    if s.camera.path.is_some() {
        return err(Code::Schema, format!("scene {id}: a shoulder camera takes no path"));
    }
    if !s.fx.as_ref().is_some_and(|f| f.combat == Some(true)) {
        return err(Code::FxRule, format!("scene {id}: a shoulder camera needs a combat fx block"));
    }
    let (Some(_), Some(rig)) = (&s.camera.look_at, &s.camera.rig) else {
        return err(Code::Schema, format!("scene {id}: a shoulder camera needs look_at and rig"));
    };
    if shoulder_offset(rig).is_none() {
        return err(Code::UnknownName, format!("scene {id}: the shoulder rig is not one of the closed rigs"));
    }
    Ok(())
}

/// R20 S1 (SECST-12): a stress scene carries a route (and only a stress
/// scene does), uses the gameplay camera and no fx block.
fn stress_rules(s: &Scene, class: Class, routes: &BTreeMap<String, RouteToml>) -> Result<(), PackErr> {
    let id = &s.id;
    // R21 S4b: a probe-class scene with a drive or probe vehicle block also
    // names a route (the in-game drive probes: their natives are table_only,
    // which only a probe scene may use); the same route rules apply.
    let drive_probe = class == Class::Probe && s.vehicle.as_ref().is_some_and(|v| matches!(v.mode, VehicleMode::Drive | VehicleMode::Probe));
    match (class, &s.route) {
        (Class::Stress, None) => err(Code::ClassRule, format!("scene {id}: a stress scene names a route")),
        (Class::Probe, None) if drive_probe => err(Code::ClassRule, format!("scene {id}: a drive scene names a route")),
        (Class::Stress | Class::Probe, Some(r)) if class == Class::Stress || drive_probe => {
            if !r.starts_with("paths/") || r.matches('/').count() != 1 {
                return err(Code::PackPath, format!("scene {id}: route must be paths/<name>.toml"));
            }
            if !routes.contains_key(r) {
                return err(Code::PackMissing, format!("scene {id}: route {r} is not a route file"));
            }
            if s.camera.kind != "gameplay" {
                return err(Code::ClassRule, format!("scene {id}: a stress scene uses the gameplay camera"));
            }
            if s.fx.is_some() {
                return err(Code::ClassRule, format!("scene {id}: a stress scene has no fx block"));
            }
            Ok(())
        }
        (_, Some(_)) => err(Code::ClassRule, format!("scene {id}: only a stress scene names a route")),
        (_, None) => Ok(()),
    }
}

/// v0.3: the longest settle of a staging anchor scene (s).
pub const STAGING_SETTLE_MAX_S: u32 = 5;

/// v0.3: the optional anchor scene of an fx or spawn pack is a teleport and
/// streaming staging step only: tagged `unscored` (never scored or shown as a
/// scene), gameplay camera (no camera path, no motion), no route, events or
/// fx, the minimum window (1 s) and a settle of at most
/// [`STAGING_SETTLE_MAX_S`].
fn staging_rules(s: &Scene) -> Result<(), PackErr> {
    let id = &s.id;
    let ok = s.tags.iter().any(|t| t == UNSCORED_TAG)
        && s.camera.kind == "gameplay"
        && s.camera.path.is_none()
        && s.route.is_none()
        && s.events.as_deref().unwrap_or(&[]).is_empty()
        && s.fx.is_none()
        && s.timeline.window_s == 1
        && s.timeline.settle_max_s <= STAGING_SETTLE_MAX_S;
    if !ok {
        return err(Code::AnchorOrder, format!("scene {id}: the staging anchor scene of an fx or spawn pack is unscored, gameplay camera, no route, events or fx, window 1 s, settle at most {STAGING_SETTLE_MAX_S} s"));
    }
    Ok(())
}

/// R20 S1 (design rule 2): stress scenes run after every other scene: once
/// a stress position is reached, only stress scenes follow, then the closing
/// anchor scene (`tail`) and an fx scene. The anchor scene is never stress.
fn stress_order(order: &[String], tail: usize, anchor: &str, by_id: &BTreeMap<&str, (&Scene, Class)>) -> Result<(), PackErr> {
    if by_id.get(anchor).is_some_and(|(_, c)| *c == Class::Stress) {
        return err(Code::ClassRule, "the anchor scene is never a stress scene");
    }
    let Some(first) = order.iter().position(|x| by_id[x.as_str()].1 == Class::Stress) else { return Ok(()) };
    for (i, x) in order.iter().enumerate().skip(first) {
        if i < tail && by_id[x.as_str()].1 != Class::Stress {
            return err(Code::Order, format!("scene {x} comes after a stress scene; stress scenes run last"));
        }
    }
    Ok(())
}

/// R20 S3a (SECST-10, -2): the spawn-pack rules; the spawn scene's position.
/// A `spawn-vehicle` event needs `--spawn` (host [`SpawnMode::On`]) and the
/// `VsSpawn` probe step (the corpus step needs neither); `--spawn` without
/// one is refused. Exactly one `spawn-vehicle` event in the pack (one per
/// plan), at frame 0 (the Director spawns at STAGE), in the scene that is the
/// last position, once, not the anchor scene; no fx scene in the same pack;
/// its model is a proven key (`in_game`, non-zero); its anchor lies
/// [`SPAWN_MIN_M`]..=[`SPAWN_MAX_M`] m from the scene's anchor. Refusals name
/// the scene and the rule, never a value.
#[allow(clippy::too_many_arguments)]
fn spawn_pack_rules(m: &Manifest, h: &PackHdr, spawn_ids: &[&str], fx_ids: &[&str], by_id: &BTreeMap<&str, (&Scene, Class)>, anchors: &BTreeMap<&str, ([f64; 3], f64)>, probe: &ProbeMode, spawn: SpawnMode) -> Result<Option<u16>, PackErr> {
    let corpus = matches!(probe, ProbeMode::On { step } if step.legacy_fx());
    if spawn_ids.is_empty() {
        if spawn == SpawnMode::On {
            return err(Code::SpawnRule, "--spawn without a spawn-vehicle event");
        }
        return Ok(None);
    }
    if spawn != SpawnMode::On && !corpus {
        return err(Code::SpawnNotEnabled, "a spawn pack runs only with --spawn");
    }
    let combat_step = matches!(probe, ProbeMode::On { step } if step.combat());
    if !corpus && !matches!(probe, ProbeMode::On { step: ProbeStep::VsSpawn | ProbeStep::VsSeat | ProbeStep::VsDrive | ProbeStep::VsCombat | ProbeStep::VsFull }) {
        return err(Code::ProbeStepSet, "a spawn pack compiles only under --probe vs-spawn, vs-seat, vs-drive, vs-combat or vs-full");
    }
    // G2: under vs-combat the spawns are in the (one) fx scene; else a spawn pack has none.
    if !fx_ids.is_empty() && !(combat_step && fx_ids == spawn_ids) {
        return err(Code::SpawnRule, "a spawn pack has no fx scene (vs-combat: the spawns are in the fx scene)");
    }
    let [id] = spawn_ids else { return err(Code::SpawnRule, "one vehicle spawn per plan") };
    let (s, _) = by_id[*id];
    let mut evs: Vec<&Event> = s.events.as_deref().unwrap_or(&[]).iter().filter(|e| e.action == "spawn-vehicle").collect();
    evs.sort_by_key(|e| e.at_frame);
    // OL1: under vs-full the extra spawns belong to the combat (fx) scene only;
    // a drive pack keeps the one spawn of vs-drive.
    let full_no_fx = matches!(probe, ProbeMode::On { step: ProbeStep::VsFull }) && fx_ids.is_empty();
    let max = if combat_step && !full_no_fx { FX_COMBAT_SPAWNS_MAX } else { 1 };
    if evs.is_empty() || evs.len() > max {
        return err(Code::SpawnRule, format!("scene {id}: one vehicle spawn per plan (vs-combat: 1..={FX_COMBAT_SPAWNS_MAX})"));
    }
    if h.order.last().map(String::as_str) != Some(*id) || h.order.iter().filter(|x| x.as_str() == *id).count() != 1 || h.anchor_scene.as_deref() == Some(*id) {
        return err(Code::SpawnRule, format!("scene {id}: the spawn scene must be the last position, once, and not the anchor scene"));
    }
    for (k, e) in evs.iter().enumerate() {
        // G2: spawn k at frame k * 720 (3 s apart: the run-time spawn gap); the first at STAGE.
        if e.at_frame != k as u32 * plan::SPAWN_GAP_FRAMES {
            return err(Code::SpawnRule, format!("scene {id}: the vehicle spawn is at frame 0 (the Director spawns at STAGE; vs-combat: spawn k at frame k * {})", plan::SPAWN_GAP_FRAMES));
        }
        let model = e.model.as_deref().unwrap_or("");
        let proven = m.lists.iter().find(|l| l.name == "vehicles").and_then(|l| l.values.iter().position(|x| x == model).map(|i| &l.keys[i])).is_some_and(|k| k.key != 0 && k.proof == Proof::InGame);
        if !proven {
            return err(Code::SpawnRule, format!("scene {id}: the spawn model is not a proven vehicle key"));
        }
        let Some((p, _)) = e.at.as_deref().and_then(|a| anchors.get(a)) else { return err(Code::AnchorUnknown, format!("scene {id}: the spawn names no anchor")) };
        let home = anchors[s.anchor.as_str()].0;
        let d = ((p[0] - home[0]).powi(2) + (p[1] - home[1]).powi(2) + (p[2] - home[2]).powi(2)).sqrt();
        // Fail closed on NaN: in band only when both comparisons hold.
        if !(d >= f64::from(SPAWN_MIN_M) && d <= f64::from(SPAWN_MAX_M)) {
            return err(Code::SpawnRule, format!("scene {id}: the spawn point must be {SPAWN_MIN_M}..={SPAWN_MAX_M} m from the scene anchor"));
        }
    }
    Ok(Some((h.order.len() - 1) as u16))
}

/// R21 S4a (SECDR-4): the vehicle block rules (`DRIVE_RULE`; refusals name the
/// scene and the rule, never a value). A vehicle block only in the spawn scene
/// (so: one per plan, in the last scene); `VsSeat` needs mode `seat` in the
/// spawn scene, `VsDrive` mode `drive` or `probe`, `VsSpawn` none (the corpus
/// step needs none of this). R21 S4b: a drive or probe block needs a stress
/// scene (its route is candidate 0); fallbacks only with drive or probe, each
/// a route file, at most [`DRIVE_CANDIDATES_MAX`] candidates and
/// [`DRIVE_POINTS_MAX`] points; every candidate's first point within
/// [`DRIVE_START_MAX_M`] m of the spawn point.
fn vehicle_rules(scenes: &[Scene], spawn_ids: &[&str], probe: &ProbeMode, routes: &BTreeMap<String, RouteToml>, anchors: &BTreeMap<&str, ([f64; 3], f64)>) -> Result<(), PackErr> {
    let corpus = matches!(probe, ProbeMode::On { step } if step.legacy_fx());
    let mut modes = Vec::new();
    for s in scenes.iter().filter(|s| s.vehicle.is_some()) {
        let id = &s.id;
        if !spawn_ids.contains(&id.as_str()) {
            return err(Code::DriveRule, format!("scene {id}: a vehicle block needs the scene's spawn-vehicle event"));
        }
        let v = s.vehicle.as_ref().expect("filtered");
        modes.push(Some(v.mode));
        let drives = matches!(v.mode, VehicleMode::Drive | VehicleMode::Probe);
        if !drives {
            if v.fallback.is_some() {
                return err(Code::DriveRule, format!("scene {id}: fallback routes need vehicle mode drive or probe"));
            }
            continue;
        }
        let Some(main) = &s.route else { return err(Code::DriveRule, format!("scene {id}: vehicle mode drive or probe needs a stress scene with a route")) };
        let mut cands = vec![main.clone()];
        cands.extend(v.fallback.iter().flatten().cloned());
        if cands.len() > DRIVE_CANDIDATES_MAX {
            return err(Code::DriveRule, format!("scene {id}: at most {DRIVE_CANDIDATES_MAX} route candidates"));
        }
        let spawn_at = s.events.as_deref().unwrap_or(&[]).iter().find(|e| e.action == "spawn-vehicle").and_then(|e| e.at.as_deref()).and_then(|a| anchors.get(a)).map(|a| a.0);
        let Some(sp) = spawn_at else { return err(Code::AnchorUnknown, format!("scene {id}: the spawn names no anchor")) };
        let mut points = 0usize;
        for (k, c) in cands.iter().enumerate() {
            if !c.starts_with("paths/") || c.matches('/').count() != 1 {
                return err(Code::PackPath, format!("scene {id}: route candidate {k} must be paths/<name>.toml"));
            }
            if cands[..k].contains(c) {
                return err(Code::DriveRule, format!("scene {id}: route candidate {k} repeats an earlier one"));
            }
            let Some(r) = routes.get(c) else { return err(Code::PackMissing, format!("scene {id}: route candidate {k} is not a route file")) };
            points += r.point.len();
            let p = r.point[0].pos;
            let d = ((p[0] - sp[0]).powi(2) + (p[1] - sp[1]).powi(2) + (p[2] - sp[2]).powi(2)).sqrt();
            // Fail closed on NaN: in band only when the comparison holds.
            if d.is_nan() || d > DRIVE_START_MAX_M {
                return err(Code::DriveRule, format!("scene {id}: route candidate {k} must start within {DRIVE_START_MAX_M} m of the spawn point"));
            }
        }
        if points > DRIVE_POINTS_MAX {
            return err(Code::DriveRule, format!("scene {id}: at most {DRIVE_POINTS_MAX} route points over all candidates"));
        }
    }
    if corpus {
        return Ok(());
    }
    match probe {
        ProbeMode::On { step: ProbeStep::VsSeat } if modes != [Some(VehicleMode::Seat)] => err(Code::DriveRule, "--probe vs-seat needs vehicle mode seat in the spawn scene"),
        ProbeMode::On { step: ProbeStep::VsDrive } if !matches!(modes.as_slice(), [Some(VehicleMode::Drive | VehicleMode::Probe)]) => err(Code::DriveRule, "--probe vs-drive needs vehicle mode drive or probe in the spawn scene"),
        // OL1: under vs-full a vehicle block is the drive's (vs-drive's rule); a pack without one is flights or combat.
        ProbeMode::On { step: ProbeStep::VsFull } if !modes.is_empty() && !matches!(modes.as_slice(), [Some(VehicleMode::Drive | VehicleMode::Probe)]) => err(Code::DriveRule, "--probe vs-full needs vehicle mode drive or probe in the spawn scene"),
        ProbeMode::On { step: ProbeStep::VsSpawn } if !modes.is_empty() => err(Code::ProbeStepSet, "a vehicle block compiles only under --probe vs-seat or vs-drive"),
        _ => Ok(()),
    }
}

/// MO-4 (SECMO4-2, -4, -5, -6, -7): the fx-pack rules; the fx scene's position.
/// An fx block needs `--fx` (host [`FxMode::On`]) and `fx_opt_in = true`;
/// exactly one fx scene, last in `order`, not the anchor scene; it is
/// sterile with `wanted_max = 0` and a static camera; its points are anchor
/// ids at least [`FX_CAMERA_MIN_M`] from every camera key and
/// [`FX_CARRIER_MIN_M`] from the scene's anchor (the carrier); explosions are
/// at least [`FX_MIN_SPACING_S`] apart, at most [`FX_MAX_EXPLOSIONS`], at most
/// [`FX_MAX_LIVE_10S`] in any 10 s, the last [`FX_TAIL_S`] before the window
/// end; fires at most [`FX_MAX_FIRES`]. Refusals name the scene, the point
/// index and the rule, never a value.
fn fx_pack_rules(h: &PackHdr, fx_ids: &[&str], by_id: &BTreeMap<&str, (&Scene, Class)>, anchors: &BTreeMap<&str, ([f64; 3], f64)>, paths: &BTreeMap<String, PathToml>, probe: &ProbeMode, fx: FxMode) -> Result<Option<u16>, PackErr> {
    let corpus = matches!(probe, ProbeMode::On { step } if step.legacy_fx());
    if fx_ids.is_empty() {
        if h.fx_opt_in == Some(true) {
            return err(Code::FxRule, "fx_opt_in without an fx scene");
        }
        if fx == FxMode::On {
            return err(Code::FxRule, "--fx without an fx scene");
        }
        return Ok(None);
    }
    if fx != FxMode::On && !corpus {
        return err(Code::FxNotEnabled, "an fx pack runs only with --fx");
    }
    if h.fx_opt_in != Some(true) {
        return err(Code::FxRule, "an fx pack needs fx_opt_in = true");
    }
    if matches!(probe, ProbeMode::On { step } if *step != ProbeStep::VsFx && !step.combat() && !step.legacy_fx()) {
        return err(Code::ProbeStepSet, "an fx pack compiles only under --probe vs-fx, vs-combat or vs-full");
    }
    let combat_step = matches!(probe, ProbeMode::On { step } if step.combat());
    let [id] = fx_ids else { return err(Code::FxRule, "more than one fx scene") };
    let n = h.order.len();
    if h.order.last().map(String::as_str) != Some(*id) || h.order.iter().filter(|x| x.as_str() == *id).count() != 1 || h.anchor_scene.as_deref() == Some(*id) {
        return err(Code::FxRule, format!("scene {id}: the fx scene must be the last position, once, and not the anchor scene"));
    }
    let (s, _) = by_id[*id];
    let f = s.fx.as_ref().expect("fx scene");
    let combat = f.combat == Some(true);
    if combat_step && !combat {
        return err(Code::FxRule, format!("scene {id}: vs-combat needs a combat fx block"));
    }
    // G3: a vs-combat scene may be populated (crowds near the fight); wanted 0 always.
    let pop_ok = s.setup.population == Some(Population::Sterile) || (combat_step && s.setup.population == Some(Population::Populated));
    if !pop_ok || s.setup.wanted_max != Some(0) {
        return err(Code::FxRule, format!("scene {id}: the fx scene is sterile (vs-combat: or populated) with wanted_max = 0"));
    }
    if combat && f.close == Some(true) {
        return err(Code::FxRule, format!("scene {id}: an fx block is close or combat, not both"));
    }
    if combat && !(s.camera.kind == "gameplay" || (combat_step && (s.camera.kind == "c2lite" || s.camera.kind == "shoulder"))) {
        return err(Code::FxRule, format!("scene {id}: a combat fx scene uses the gameplay camera (vs-combat: or a c2lite path or the shoulder camera)"));
    }
    let extras = f.shots.is_some() || f.shot_every_ms.is_some() || f.shot_from.is_some() || f.shot_to.is_some() || f.walk_to.is_some() || f.walk_start_s.is_some() || f.walk_every_s.is_some();
    if extras && !combat_step {
        return err(Code::FxRule, format!("scene {id}: gunfire and the walk only under --probe vs-combat"));
    }
    if !combat && s.camera.kind != "static" {
        return err(Code::FxRule, format!("scene {id}: the fx scene has a static camera"));
    }
    if s.events.as_deref().unwrap_or(&[]).iter().any(|e| matches!(e.action.as_str(), "explosion" | "smoke" | "fire")) {
        return err(Code::FxRule, format!("scene {id}: explosion, smoke and fire events are replaced by the fx block"));
    }
    let exp = matches!(f.kind, FxKind::Explosions | FxKind::Both);
    let fire = matches!(f.kind, FxKind::Fire | FxKind::Both);
    if exp != (f.points.is_some() && f.tags.is_some() && f.max_events.is_some() && f.rate_s.is_some()) {
        return err(Code::FxRule, format!("scene {id}: explosions need points, tags, max_events and rate_s (and only explosions take them)"));
    }
    if fire != f.fire_points.is_some() {
        return err(Code::FxRule, format!("scene {id}: fire needs fire_points (and only fire takes them)"));
    }
    // D6 (run-6 review: combat far too short): effects may run up to
    // FX_MAX_AT_MS + the tail (the Director stretches the window to the last
    // effect + 1 s), not only within the fixed 60 s window.
    let window_ms = u64::from(s.timeline.window_s.min(((DIRECTOR_WINDOW_MS / 1000) as u32).max(plan::FX_MAX_AT_MS / 1000 + FX_TAIL_S))) * 1000;
    let last_ok = |ms: u64| ms >= 1000 && ms + u64::from(FX_TAIL_S) * 1000 <= window_ms && ms <= u64::from(plan::FX_MAX_AT_MS);
    if !last_ok(u64::from(f.start_s) * 1000) {
        return err(Code::FxRule, format!("scene {id}: start_s must be >= 1 and leave the {FX_TAIL_S} s tail"));
    }
    let mut pts: Vec<(&str, &str)> = Vec::new();
    if exp {
        let (count, rate) = (f.max_events.unwrap_or(0), f.rate_s.unwrap_or(0));
        if !(1..=FX_MAX_EXPLOSIONS).contains(&count) {
            return err(Code::FxRule, format!("scene {id}: max_events must be 1..={FX_MAX_EXPLOSIONS}"));
        }
        let min_rate = if combat { FX_COMBAT_MIN_SPACING_S } else { FX_MIN_SPACING_S };
        if rate < min_rate {
            return err(Code::FxRule, format!("scene {id}: rate_s must be at least {min_rate}"));
        }
        let times: Vec<u64> = (0..u64::from(count)).map(|i| (u64::from(f.start_s) + i * u64::from(rate)) * 1000).collect();
        if !times.last().is_some_and(|&l| last_ok(l)) {
            return err(Code::FxRule, format!("scene {id}: the last explosion must leave the {FX_TAIL_S} s tail of the window"));
        }
        let max_live = if combat { FX_COMBAT_MAX_LIVE_10S } else { FX_MAX_LIVE_10S };
        if times.iter().any(|&t| times.iter().filter(|&&u| u <= t && t - u < 10_000).count() > max_live) {
            return err(Code::FxRule, format!("scene {id}: more than {max_live} explosions in 10 s"));
        }
        let tags = f.tags.as_deref().unwrap_or(&[]);
        let allowed: &[&str] = if combat { &COMBAT_TAGS } else { &EXPLOSION_TAGS };
        if tags.is_empty() || tags.iter().any(|t| !allowed.contains(&t.as_str())) {
            return err(Code::FxRule, format!("scene {id}: tags are grenade, car or bullet (combat: also gas)"));
        }
        let p = f.points.as_deref().unwrap_or(&[]);
        if p.is_empty() || p.len() > FX_MAX_EXPLOSIONS as usize {
            return err(Code::FxRule, format!("scene {id}: points must be 1..={FX_MAX_EXPLOSIONS} anchor ids"));
        }
        pts.extend(p.iter().map(|x| ("point", x.as_str())));
    }
    if fire {
        let p = f.fire_points.as_deref().unwrap_or(&[]);
        if p.is_empty() || p.len() > FX_MAX_FIRES {
            return err(Code::FxRule, format!("scene {id}: fire_points must be 1..={FX_MAX_FIRES} anchor ids"));
        }
        pts.extend(p.iter().map(|x| ("fire point", x.as_str())));
    }
    // SECMO4-6: named anchors only; distances checked here, never logged.
    let carrier = anchors[s.anchor.as_str()].0;
    let cams: Vec<[f64; 3]> = s.camera.path.as_ref().and_then(|p| paths.get(p)).map(|p| p.key.iter().map(|k| k.pos).collect()).unwrap_or_default();
    let d = |a: [f64; 3], b: [f64; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    for (i, (what, name)) in pts.iter().enumerate() {
        let Some((p, _)) = anchors.get(name) else { return err(Code::AnchorUnknown, format!("scene {id}: fx {what} {i} names no anchor")) };
        // Fail closed on NaN (anchors are finite already): "far" only when the
        // distance compares greater or equal.
        let far = |a: [f64; 3], b: [f64; 3], min: f64| matches!(d(a, b).partial_cmp(&min), Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal));
        let close = f.close == Some(true);
        let cam_min = if close { FX_CLOSE_CAMERA_MIN_M } else { FX_CAMERA_MIN_M };
        // R21 S7: "near" only when the distance compares less or equal (NaN is not near).
        let near = |a: [f64; 3], b: [f64; 3], max: f64| matches!(d(a, b).partial_cmp(&max), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal));
        // R23 combat: the player (the carrier) is the subject; no camera keys.
        if combat {
            if !far(*p, carrier, FX_COMBAT_MIN_M) || !near(*p, carrier, FX_COMBAT_MAX_M) {
                return err(Code::FxRule, format!("scene {id}: fx {what} {i} must be {FX_COMBAT_MIN_M}..={FX_COMBAT_MAX_M} m from the carrier (combat)"));
            }
            continue;
        }
        if !far(*p, carrier, FX_CARRIER_MIN_M) {
            return err(Code::FxRule, format!("scene {id}: fx {what} {i} is closer than {FX_CARRIER_MIN_M} m to the carrier"));
        }
        if cams.is_empty() || cams.iter().any(|c| !far(*p, *c, cam_min)) {
            return err(Code::FxRule, format!("scene {id}: fx {what} {i} is closer than {cam_min} m to a camera key"));
        }
        if close && (!near(*p, carrier, FX_CLOSE_MAX_M) || cams.iter().any(|c| !near(*p, *c, FX_CLOSE_MAX_M))) {
            return err(Code::FxRule, format!("scene {id}: fx {what} {i} is farther than {FX_CLOSE_MAX_M} m from the carrier or a camera key (close variant)"));
        }
    }
    if combat_step {
        let fxp: Vec<[f64; 3]> = pts.iter().map(|(_, name)| anchors[name].0).collect();
        combat_extras(s, f, carrier, &fxp, &cams, anchors, last_ok)?;
    }
    Ok(Some((n - 1) as u16))
}

/// Distance from `p` to the segment `a`..`b` (a point when `a == b`).
fn seg_dist(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if l2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let q = [a[0] + ab[0] * t - p[0], a[1] + ab[1] * t - p[1], a[2] + ab[2] * t - p[2]];
    (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt()
}

/// The least distance between two segments, conservatively: 256 samples on
/// `a0`..`a1`, each against the segment `b0`..`b1`, minus half the sample step.
fn seg_seg_dist(a0: [f64; 3], a1: [f64; 3], b0: [f64; 3], b1: [f64; 3]) -> f64 {
    const N: u32 = 256;
    let len = ((a1[0] - a0[0]).powi(2) + (a1[1] - a0[1]).powi(2) + (a1[2] - a0[2]).powi(2)).sqrt();
    let min = (0..=N)
        .map(|i| {
            let t = f64::from(i) / f64::from(N);
            seg_dist([a0[0] + (a1[0] - a0[0]) * t, a0[1] + (a1[1] - a0[1]) * t, a0[2] + (a1[2] - a0[2]) * t], b0, b1)
        })
        .fold(f64::INFINITY, f64::min);
    min - len / f64::from(N) / 2.0
}

/// G1-G3 (`--probe vs-combat`): the walk, gunfire and camera rules of a
/// combat block (`FX_RULE`; refusals name the scene and the rule, never a
/// value). NaN compares false everywhere, so every "at least" fails closed.
fn combat_extras(s: &Scene, f: &Fx, carrier: [f64; 3], fxp: &[[f64; 3]], cams: &[[f64; 3]], anchors: &BTreeMap<&str, ([f64; 3], f64)>, last_ok: impl Fn(u64) -> bool) -> Result<(), PackErr> {
    let id = &s.id;
    let at = |name: &str, what: &str| anchors.get(name).map(|a| a.0).ok_or_else(|| PackErr::new(Code::AnchorUnknown, format!("scene {id}: {what} names no anchor")));
    let ge = |d: f64, min: f64| matches!(d.partial_cmp(&min), Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal));
    let le = |d: f64, max: f64| matches!(d.partial_cmp(&max), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal));
    let dist = |a: [f64; 3], b: [f64; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    // The walk polyline: the carrier, then every walk point in order.
    let mut walk = vec![carrier];
    if let Some(w) = &f.walk_to {
        let (Some(start), Some(every)) = (f.walk_start_s, f.walk_every_s) else { return err(Code::FxRule, format!("scene {id}: walk_to needs walk_start_s and walk_every_s")) };
        if w.is_empty() || w.len() > FX_WALK_MAX {
            return err(Code::FxRule, format!("scene {id}: walk_to must be 1..={FX_WALK_MAX} anchor ids"));
        }
        if w.len() > 1 && every < FX_WALK_MIN_GAP_S {
            return err(Code::FxRule, format!("scene {id}: walk_every_s must be at least {FX_WALK_MIN_GAP_S}"));
        }
        let last = (u64::from(start) + (w.len() as u64 - 1) * u64::from(every)) * 1000;
        if start < 1 || !last_ok(last) {
            return err(Code::FxRule, format!("scene {id}: the walk starts at 1 s or later and its last leg leaves the tail"));
        }
        for name in w {
            let p = at(name, "a walk point")?;
            if !le(dist(p, carrier), FX_WALK_MAX_M) {
                return err(Code::FxRule, format!("scene {id}: every walk point is at most {FX_WALK_MAX_M} m from the carrier"));
            }
            walk.push(p);
        }
    } else if f.walk_start_s.is_some() || f.walk_every_s.is_some() {
        return err(Code::FxRule, format!("scene {id}: walk_start_s and walk_every_s need walk_to"));
    }
    let segs: Vec<([f64; 3], [f64; 3])> = if walk.len() == 1 { vec![(carrier, carrier)] } else { walk.windows(2).map(|w| (w[0], w[1])).collect() };
    let walk_dist = |p: [f64; 3]| segs.iter().map(|(a, b)| seg_dist(p, *a, *b)).fold(f64::INFINITY, f64::min);
    // Explosions, fires and spawned vehicles stay off the walk.
    let spawns: Vec<[f64; 3]> = s.events.iter().flatten().filter(|e| e.action == "spawn-vehicle").filter_map(|e| e.at.as_deref().and_then(|a| anchors.get(a)).map(|a| a.0)).collect();
    if fxp.iter().chain(&spawns).any(|p| !ge(walk_dist(*p), FX_COMBAT_MIN_M)) {
        return err(Code::FxRule, format!("scene {id}: every explosion, fire and vehicle point is at least {FX_COMBAT_MIN_M} m from the walk"));
    }
    // Gunfire.
    let mut shot_pts = Vec::new();
    let any_shot = f.shots.is_some() || f.shot_every_ms.is_some() || f.shot_from.is_some() || f.shot_to.is_some();
    if any_shot {
        let (Some(count), Some(every), Some(from), Some(to)) = (f.shots, f.shot_every_ms, &f.shot_from, &f.shot_to) else {
            return err(Code::FxRule, format!("scene {id}: gunfire needs shots, shot_every_ms, shot_from and shot_to"));
        };
        if !(1..=FX_SHOTS_MAX).contains(&count) {
            return err(Code::FxRule, format!("scene {id}: shots must be 1..={FX_SHOTS_MAX}"));
        }
        if every < FX_SHOT_MIN_GAP_MS {
            return err(Code::FxRule, format!("scene {id}: shot_every_ms must be at least {FX_SHOT_MIN_GAP_MS}"));
        }
        if !last_ok(u64::from(f.start_s) * 1000 + u64::from(count - 1) * u64::from(every)) {
            return err(Code::FxRule, format!("scene {id}: the last shot must leave the {FX_TAIL_S} s tail of the window"));
        }
        if from.is_empty() || to.is_empty() || from.len() > FX_SHOTS_MAX as usize || to.len() > FX_SHOTS_MAX as usize {
            return err(Code::FxRule, format!("scene {id}: shot_from and shot_to must be 1..={FX_SHOTS_MAX} anchor ids"));
        }
        let fp: Vec<[f64; 3]> = from.iter().map(|n| at(n, "a shot origin")).collect::<Result<_, _>>()?;
        let tp: Vec<[f64; 3]> = to.iter().map(|n| at(n, "a shot target")).collect::<Result<_, _>>()?;
        if fp.iter().any(|p| !ge(dist(*p, carrier), FX_SHOT_FROM_MIN_M) || !le(dist(*p, carrier), FX_SHOT_MAX_M)) {
            return err(Code::FxRule, format!("scene {id}: every shot origin is {FX_SHOT_FROM_MIN_M}..={FX_SHOT_MAX_M} m from the carrier"));
        }
        if tp.iter().any(|p| !le(dist(*p, carrier), FX_SHOT_MAX_M) || !ge(walk_dist(*p), FX_SHOT_TARGET_MIN_M)) {
            return err(Code::FxRule, format!("scene {id}: every shot target is at most {FX_SHOT_MAX_M} m from the carrier and at least {FX_SHOT_TARGET_MIN_M} m from the walk"));
        }
        for i in 0..count as usize {
            let (a, b) = (fp[i % fp.len()], tp[i % tp.len()]);
            if segs.iter().any(|(w0, w1)| !ge(seg_seg_dist(a, b, *w0, *w1), FX_SHOT_LINE_MIN_M)) {
                return err(Code::FxRule, format!("scene {id}: shot {i}'s bullet line passes within {FX_SHOT_LINE_MIN_M} m of the walk"));
            }
        }
        shot_pts.extend(fp);
        shot_pts.extend(tp);
    }
    // N13: the shoulder camera looks at an anchor near the fight.
    if s.camera.kind == "shoulder" {
        let la = at(s.camera.look_at.as_deref().unwrap_or(""), "the shoulder look_at")?;
        if !ge(dist(la, carrier), SHOULDER_LOOK_MIN_M) || !le(dist(la, carrier), SHOULDER_LOOK_MAX_M) {
            return err(Code::FxRule, format!("scene {id}: the shoulder look_at is {SHOULDER_LOOK_MIN_M}..={SHOULDER_LOOK_MAX_M} m from the carrier"));
        }
    }
    // A c2lite camera keeps off the fight and the walk.
    for c in cams {
        if fxp.iter().chain(&shot_pts).chain(&spawns).any(|p| !ge(dist(*c, *p), FX_COMBAT_CAMERA_MIN_M)) || !ge(walk_dist(*c), FX_COMBAT_CAMERA_MIN_M) {
            return err(Code::FxRule, format!("scene {id}: every camera key is at least {FX_COMBAT_CAMERA_MIN_M} m from the fx, shot and vehicle points and the walk"));
        }
    }
    Ok(())
}

/// MO-3 (SECMO3-9, -10, -12): the scene-class rules. A classed scene
/// (`setup.population`) names its weather (no default has proof yet), pins
/// the clock (default [`DEFAULT_CLOCK`]), carries no in-window world event
/// (`time-step`, `weather-set`, `density`) and no `setup.density`; a sterile
/// scene has `clear_area_m` and no level; a populated scene's level is one of
/// [`POPULATED_LEVELS`]. A `density` event never carries a frame (SECMO3-10:
/// an every-frame record has no trigger time). Under a class-only step a
/// legacy density is `PROBE_STEP_SET`.
fn world_rules(s: &Scene, probe: &ProbeMode) -> Result<(), PackErr> {
    let id = &s.id;
    let su = &s.setup;
    let events = s.events.as_deref().unwrap_or(&[]);
    if let Some(e) = events.iter().find(|e| e.action == "density" && e.at_frame != 0) {
        return err(Code::Timing, format!("scene {id}: a density event runs every frame from the stage on; at_frame must be 0 (was {})", e.at_frame));
    }
    let legacy_density = su.density.is_some() || events.iter().any(|e| e.action == "density");
    if legacy_density && matches!(probe, ProbeMode::On { step } if step.class_density_only()) {
        return err(Code::ProbeStepSet, format!("scene {id}: density comes only from setup.population under this probe step"));
    }
    let Some(pop) = su.population else {
        if su.population_level.is_some() {
            return err(Code::Schema, format!("scene {id}: population_level needs population = \"populated\""));
        }
        return Ok(());
    };
    if su.weather.is_none() {
        return err(Code::Schema, format!("scene {id}: a classed scene names its weather"));
    }
    if legacy_density {
        return err(Code::ClassRule, format!("scene {id}: setup.density or a density event conflicts with the scene class"));
    }
    if let Some(e) = events.iter().find(|e| matches!(e.action.as_str(), "time-step" | "weather-set" | "density")) {
        return err(Code::ClassRule, format!("scene {id}: a {} event would change the pinned world inside the window", e.action));
    }
    match pop {
        Population::Sterile => {
            if su.population_level.is_some() {
                return err(Code::Schema, format!("scene {id}: a sterile scene takes no population_level"));
            }
            if su.clear_area_m.is_none() {
                return err(Code::ClassRule, format!("scene {id}: a sterile scene needs setup.clear_area_m"));
            }
        }
        Population::Populated => {
            let l = su.population_level.ok_or_else(|| PackErr::new(Code::Schema, format!("scene {id}: a populated scene needs population_level")))?;
            if !POPULATED_LEVELS.contains(&l) {
                return err(Code::ArgDomain, format!("scene {id}: population_level must be one of 1.0, 3.0"));
            }
        }
    }
    Ok(())
}

/// V1-8 (SECMO-10): key spacing in time, the longest path, and the path
/// coverage: motion starts at SETTLE start (t = 0), so the last key must
/// reach the end of the Director's settle plus window.
pub const PATH_MIN_KEY_GAP_MS: u32 = 100;
pub const PATH_MAX_MS: u32 = 600_000;
/// V1-8 (SECMO-8): the least distance between two centripetal keys (m).
pub const PATH_MIN_SPACING_M: f64 = 0.1;
/// V1-8 (SECMO-19): speed caps (m/s) and angular-rate caps (deg/s, each
/// rotation component) by scene class: `flight` scenes, every other class.
pub const PATH_SPEED_CAP_MPS: f64 = 5.0;
pub const PATH_FLIGHT_SPEED_CAP_MPS: f64 = 65.0;
pub const PATH_ANG_RATE_CAP_DEG_S: f64 = 3.0;
pub const PATH_FLIGHT_ANG_RATE_CAP_DEG_S: f64 = 20.0;
/// V1-8 (SECMO-9): consecutive keys differ by less than this in each
/// rotation component (degrees; pi radians).
pub const PATH_ROT_STEP_MAX_DEG: f64 = 180.0;
/// V1-8 (SECMO-19): samples per segment of the curve check (>= 100).
pub const PATH_SAMPLES_PER_SEGMENT: u64 = 128;

/// V1-8 MO-1c (BD-MO1c-2): the flight caps ([`PATH_FLIGHT_SPEED_CAP_MPS`],
/// [`PATH_FLIGHT_ANG_RATE_CAP_DEG_S`]) apply to a `flight` scene and to a
/// `probe` scene tagged `fast-traversal` (a probe-step flight: a non-probe
/// scene needs `in_game` proofs that the camera natives do not have yet).
/// Every other scene keeps [`PATH_SPEED_CAP_MPS`] / [`PATH_ANG_RATE_CAP_DEG_S`].
pub fn flight_caps(class: Class, tags: &[String]) -> bool {
    class == Class::Flight || (class == Class::Probe && tags.iter().any(|t| t == "fast-traversal"))
}

/// V1-8 (SECMO-10): the least last-key time of a camera path:
/// `max(settle_max_s * 1000 + LB_WINDOW_MS, (settle_max_s + window_s) * 1000)`
/// (v0.3: the Director settles at most the scene's `settle_max_s`).
pub fn path_cover_ms(settle_max_s: u32, window_s: u32) -> u64 {
    (u64::from(settle_max_s) * 1000 + DIRECTOR_WINDOW_MS).max((u64::from(settle_max_s) + u64::from(window_s)) * 1000)
}

/// The keys of a pack path as the plan carries them (f32 values, radians,
/// ms; centripetal knots for `catmull-rom`, else 0). Times must already be
/// checked (`path_rules`).
fn path_keys(p: &PathToml) -> path::Path {
    let pos: Vec<[f32; 3]> = p.key.iter().map(|k| k.pos.map(|x| x as f32)).collect();
    let knots = if p.interp == Interp::CatmullRom { path::centripetal_knots(&pos) } else { vec![0.0; pos.len()] };
    let keys = p
        .key
        .iter()
        .zip(pos.iter().zip(&knots))
        .map(|(k, (pos, knot))| path::Key { t_ms: (k.t_s * 1000.0).round() as u32, pos: *pos, rot: k.rot_deg.map(|d| rad(d) as f32), fov: k.fov as f32, knot: *knot })
        .collect();
    path::Path { interp: if p.interp == Interp::CatmullRom { plan::INTERP_CENTRIPETAL } else { plan::INTERP_LINEAR }, focus: p.focus == Some(Focus::Camera), keys }
}

/// V1-8 (SECMO-8, -9, -10, -19): the compiler's camera-path rules for a
/// `c2lite` scene. Key domains (`world`, `rotkey`, FOV) are checked when the
/// records are emitted (`ARG_DOMAIN`).
fn path_rules(id: &str, flight: bool, t: &Timeline, p: &PathToml) -> Result<(), PackErr> {
    let n = p.key.len();
    if n > plan::PATH_MAX_KEYS as usize {
        return err(Code::PathBounds, format!("scene {id}: a path has at most {} keys", plan::PATH_MAX_KEYS));
    }
    let mut last_ms = 0u32;
    for (i, k) in p.key.iter().enumerate() {
        if !k.t_s.is_finite() || k.t_s < 0.0 || k.t_s * 1000.0 > f64::from(PATH_MAX_MS) {
            return err(Code::Timing, format!("scene {id}: path key times must be in 0..={} s", PATH_MAX_MS / 1000));
        }
        let ms = (k.t_s * 1000.0).round() as u32;
        if (i == 0 && k.t_s != 0.0) || (i > 0 && ms < last_ms.saturating_add(PATH_MIN_KEY_GAP_MS)) {
            return err(Code::Timing, format!("scene {id}: path keys start at 0 and are at least {PATH_MIN_KEY_GAP_MS} ms apart"));
        }
        last_ms = ms;
    }
    if u64::from(last_ms) < path_cover_ms(t.settle_max_s, t.window_s) {
        return err(Code::Timing, format!("scene {id}: the path must cover the settle and the window ({} s)", path_cover_ms(t.settle_max_s, t.window_s) / 1000));
    }
    let (vcap, acap) = if flight { (PATH_FLIGHT_SPEED_CAP_MPS, PATH_FLIGHT_ANG_RATE_CAP_DEG_S) } else { (PATH_SPEED_CAP_MPS, PATH_ANG_RATE_CAP_DEG_S) };
    for w in p.key.windows(2) {
        let dt_s = ((w[1].t_s * 1000.0).round() - (w[0].t_s * 1000.0).round()) / 1000.0;
        for (a, b) in w[0].rot_deg.iter().zip(&w[1].rot_deg) {
            let d = (b - a).abs();
            if !d.is_finite() || d >= PATH_ROT_STEP_MAX_DEG {
                return err(Code::PathBounds, format!("scene {id}: a rotation step between keys must be under 180 degrees"));
            }
            if d / dt_s > acap {
                return err(Code::PathBounds, format!("scene {id}: angular rate over {acap} deg/s"));
            }
        }
    }
    let pk = path_keys(p);
    for w in pk.keys.windows(2) {
        let d = path::dist(&w[0].pos, &w[1].pos);
        let dt_s = f64::from(w[1].t_ms - w[0].t_ms) / 1000.0;
        if !d.is_finite() || d / dt_s > vcap {
            return err(Code::PathBounds, format!("scene {id}: speed over {vcap} m/s"));
        }
        if p.interp == Interp::CatmullRom && d < PATH_MIN_SPACING_M {
            return err(Code::PathBounds, format!("scene {id}: centripetal keys closer than {PATH_MIN_SPACING_M} m"));
        }
    }
    if p.interp == Interp::CatmullRom {
        let min = f32::from_bits(plan::PATH_KNOT_MIN_DELTA_BITS);
        if pk.keys.windows(2).any(|w| (w[1].knot - w[0].knot).is_nan() || w[1].knot - w[0].knot < min) || pk.keys.last().is_some_and(|k| !plan::f32_bits_in(k.knot.to_bits(), 0, plan::PATH_KNOT_MAX_BITS)) {
            return err(Code::PathBounds, format!("scene {id}: centripetal knots out of bounds"));
        }
    }
    // SECMO-19: the sampled curve (CR overshoot included) stays in the
    // `world` domain and, for a centripetal path, under the speed cap.
    let world = &V3_DOMAINS[V3_WORLD as usize];
    let bad = || PackErr::new(Code::PathBounds, format!("scene {id}: the sampled path leaves the world domain or the speed cap"));
    for w in pk.keys.windows(2) {
        let (t0, t1) = (u64::from(w[0].t_ms) * 1000, u64::from(w[1].t_ms) * 1000);
        let mut prev: Option<(u64, [f32; 3])> = None;
        for j in 0..=PATH_SAMPLES_PER_SEGMENT {
            let tu = t0 + (t1 - t0) * j / PATH_SAMPLES_PER_SEGMENT;
            let pose = path::eval(&pk, tu).map_err(|_| bad())?;
            if (0..3).any(|c| !plan::f32_bits_in(pose.pos[c].to_bits(), world.lo[c], world.hi[c])) {
                return Err(bad());
            }
            if let Some((tp, pp)) = prev {
                if pk.interp == plan::INTERP_CENTRIPETAL && tu > tp && path::dist(&pp, &pose.pos) / ((tu - tp) as f64 / 1e6) > vcap {
                    return Err(bad());
                }
            }
            prev = Some((tu, pose.pos));
        }
    }
    Ok(())
}

fn scene_records(cx: &mut Ctx, s: &Scene, anchors: &BTreeMap<&str, ([f64; 3], f64)>, paths: &BTreeMap<String, PathToml>, routes: &BTreeMap<String, RouteToml>, legacy_fx: Option<Code>) -> Result<(), PackErr> {
    let a0 = At::default();
    let (home, heading_deg) = anchors[s.anchor.as_str()];
    let f = || Val::B(false);
    // V1-5b.1 (D3/D4): entity, v3, flags F,F,F,F and -1.0 pinned (R15-00 C8);
    // the heading record right after it, in radians.
    cx.emit("teleport", &[Val::Slot, xyz(home), f(), f(), f(), f(), Val::F(-1.0)], a0)?;
    cx.emit("heading", &[Val::Slot, Val::F(rad(heading_deg))], a0)?;
    // v0.3: the per-scene settle bounds (the Director ends the settle once streaming is ready after min, at max at the latest).
    cx.emit_settle(s.timeline.settle_min_s, s.timeline.settle_max_s)?;
    let su = &s.setup;
    if let Some(t) = &su.time {
        let (hh, mm) = hhmm(t)?;
        cx.emit("clock", &[Val::I(hh), Val::I(mm), Val::I(0), f()], a0)?;
    } else if su.population.is_some() {
        // MO-3 (SECMO3-12): the default clock is a record, never a Director constant.
        cx.emit("clock", &[Val::I(DEFAULT_CLOCK.0), Val::I(DEFAULT_CLOCK.1), Val::I(0), f()], a0)?;
    }
    if let Some(w) = &su.weather {
        cx.emit("weather", &weather_vals(w), a0)?;
    }
    if let Some(w) = su.wanted_max {
        cx.emit("wanted_max", &[Val::I(w)], a0)?;
    }
    if su.wanted_clear == Some(true) {
        cx.emit("wanted_clear", &[Val::Slot], a0)?;
    }
    if matches!(su.hud, Some(Hud::TryHide)) {
        cx.emit("hud_hide", &[Val::B(true)], a0)?;
    }
    if let Some(r) = su.clear_area_m {
        cx.emit("clear_area", &[xyz(home), Val::F(r), Val::I(0)], a0)?;
    }
    if let Some(d) = &su.density {
        let every = At { every: 1, ..a0 };
        cx.emit("density_peds", &[Val::F(d.peds)], every)?;
        cx.emit("density_vehicles", &[Val::F(d.vehicles)], every)?;
    }
    // MO-3 (SECMO3-4, -9): the class's every-tick multipliers (from the end of
    // STAGE through MEASURE_CLOSE), then the cap (once, at STAGE) only for a
    // level above 1.0. Values come only from the closed class, never a number
    // of the pack beyond `population_level`'s closed set.
    match su.population {
        Some(Population::Sterile) => {
            for a in DENSITY_ACTIONS {
                cx.emit(a, &[Val::F(0.0)], At { every: 1, ..a0 })?;
            }
        }
        Some(Population::Populated) => {
            let l = su.population_level.unwrap_or(1.0);
            cx.emit("density_peds", &[Val::F(l)], At { every: 1, ..a0 })?;
            cx.emit("density_vehicles", &[Val::F(l)], At { every: 1, ..a0 })?;
            if l > 1.0 {
                cx.emit("density_cap", &[Val::F(l)], a0)?;
            }
        }
        None => {}
    }
    if let Some(p) = &s.camera.path {
        let path = &paths[p];
        // V1-5b.1 (D4): cam_create, cam_active(cam, true), render_cams.
        cx.emit("cam_create", &[Val::Name("default-scripted".into()), f()], a0)?;
        cx.emit("cam_active", &[Val::Slot, Val::B(true)], a0)?;
        cx.emit("render_cams", &[Val::B(true), f(), Val::I(0), Val::B(true), f(), Val::I(0)], a0)?;
        if s.camera.kind == "c2lite" {
            // V1-8 (SECMO-3): one header, then per key cam_coord (with its
            // knot), cam_rot (rotkey, unwrapped yaw) and cam_fov, all kind 1.
            let pk = path_keys(path);
            let interp = if path.interp == Interp::CatmullRom { plan::INTERP_CENTRIPETAL } else { plan::INTERP_LINEAR };
            cx.emit_header(plan::PathHeader { interp, focus: path.focus == Some(Focus::Camera), count: path.key.len() as u16 })?;
            for (k, x) in path.key.iter().zip(&pk.keys) {
                let at = At { ms: x.t_ms, ..a0 };
                let knot = if interp == plan::INTERP_CENTRIPETAL { x.knot } else { 0.0 };
                cx.emit_kind("cam_coord", &[Val::Slot, xyz(k.pos), f()], at, plan::KIND_PATH_KEY, Some(knot))?;
                let r = k.rot_deg;
                cx.emit_kind("cam_rot", &[Val::Slot, Val::V3([rad(r[0]), rad(r[1]), rad(r[2])]), Val::I(2), f()], at, plan::KIND_PATH_KEY, None)?;
                cx.emit_kind("cam_fov", &[Val::Slot, Val::F(k.fov)], at, plan::KIND_PATH_KEY, None)?;
            }
        } else {
            for k in &path.key {
                let at = At { ms: (k.t_s * 1000.0).round() as u32, ..a0 };
                cx.emit("cam_coord", &[Val::Slot, xyz(k.pos), f()], at)?;
                let r = k.rot_deg;
                cx.emit("cam_rot", &[Val::Slot, Val::V3([rad(r[0]), rad(r[1]), rad(r[2])]), Val::I(2), f()], at)?;
                cx.emit("cam_fov", &[Val::Slot, Val::F(k.fov)], at)?;
            }
        }
    }
    // N13 (checked by shoulder_rules and combat_extras): the scripted camera,
    // attached to the player at the offset (relative), looking at the look_at
    // anchor, FOV pinned; the pistol in the player's hand 1 s into the window.
    if s.camera.kind == "shoulder" {
        let la = s.camera.look_at.as_deref().and_then(|a| anchors.get(a)).map(|a| a.0).ok_or_else(|| PackErr::new(Code::AnchorUnknown, "shoulder look_at"))?;
        let o = s.camera.rig.as_deref().and_then(shoulder_offset).ok_or_else(|| PackErr::new(Code::UnknownName, "shoulder rig"))?;
        cx.emit("cam_create", &[Val::Name("default-scripted".into()), f()], a0)?;
        cx.emit("cam_active", &[Val::Slot, Val::B(true)], a0)?;
        cx.emit("render_cams", &[Val::B(true), f(), Val::I(0), Val::B(true), f(), Val::I(0)], a0)?;
        cx.emit("cam_fov", &[Val::Slot, Val::F(SHOULDER_FOV)], a0)?;
        cx.emit("cam_attach", &[Val::Slot, Val::Slot, Val::V3(o), Val::B(true)], a0)?;
        cx.emit("cam_point", &[Val::Slot, xyz(la)], a0)?;
        cx.emit("weapon", &[Val::Slot, Val::Name("pistol".into()), Val::B(true), Val::I(0), f(), f(), Val::I(0)], At { ms: SHOULDER_WEAPON_AT_MS, ..a0 })?;
    }
    let mut events: Vec<&Event> = s.events.iter().flatten().collect();
    events.sort_by_key(|e| e.at_frame);
    let pos = |id: &Option<String>| -> Result<[f64; 3], PackErr> {
        let id = id.as_deref().unwrap_or("");
        anchors.get(id).map(|a| a.0).ok_or_else(|| PackErr::new(Code::AnchorUnknown, format!("event at {id:?}")))
    };
    for e in events {
        let at = At { frame: e.at_frame, ..a0 };
        // MO-4 (SECMO4-2, -4, -5): explosion, smoke and fire events are replaced by
        // the fx block; only the test-only corpus step still compiles them, timed
        // by at_ms (frames at BUDGET_FPS rounded up, at least 1 ms) with the
        // pinned values.
        let fx_at = || -> Result<At, PackErr> {
            let ms = (u64::from(e.at_frame) * 1000).div_ceil(u64::from(plan::BUDGET_FPS)).max(1);
            if let Some(code) = legacy_fx {
                return err(code, "explosion, smoke and fire events are replaced by the scene fx block");
            }
            if ms > u64::from(plan::FX_MAX_AT_MS) {
                return err(Code::FxRule, "an explosion, smoke or fire event past the fx window limit");
            }
            Ok(At { ms: ms as u32, ..a0 })
        };
        match e.action.as_str() {
            "explosion" | "smoke" => {
                let at = fx_at()?;
                let p = pos(&e.at)?;
                let tag = match e.tag.unwrap_or(0) {
                    0 => "grenade",
                    5 => "car",
                    12 => "bullet",
                    _ => return err(Code::ArgDomain, "explosion: tag outside the set {0, 5, 12}"),
                };
                cx.emit("explosion", &[xyz(p), Val::Name(tag.into()), Val::F(1.0), Val::B(false), Val::B(false), Val::F(0.0)], at)?;
            }
            "fire" => {
                let at = fx_at()?;
                let p = pos(&e.at)?;
                cx.emit("fire", &[xyz(p), Val::F(0.0), Val::I(0), Val::F(1.0), Val::I(0)], at)?;
            }
            "spawn-ped" => {
                pos(&e.at)?;
                cx.emit("spawn_ped", &[Val::Name(e.model.clone().unwrap_or_default()), f()], at)?;
            }
            // R20 S3a (SECST-10): the model, a pinned false, then the
            // Director-owned spawn pose: the event anchor's position and
            // heading (checked by spawn_pack_rules; never pushed to a native).
            "spawn-vehicle" => {
                let p = pos(&e.at)?;
                let hd = e.at.as_deref().and_then(|a| anchors.get(a)).map(|a| a.1).ok_or_else(|| PackErr::new(Code::AnchorUnknown, "spawn-vehicle"))?;
                cx.emit("spawn_vehicle", &[Val::Name(e.model.clone().unwrap_or_default()), f(), xyz(p), Val::F(rad(hd))], at)?;
            }
            "density" => cx.emit("density_peds", &[Val::F(e.value.unwrap_or(0.0))], At { every: 1, ..at })?,
            "clear-area" => {
                let p = pos(&e.at)?;
                cx.emit("clear_area", &[xyz(p), Val::F(e.radius_m.unwrap_or(0.0)), Val::I(0)], at)?;
            }
            "time-step" => {
                let (hh, mm) = hhmm(e.time.as_deref().unwrap_or(""))?;
                cx.emit("clock", &[Val::I(hh), Val::I(mm), Val::I(0), f()], at)?;
            }
            "weather-set" => cx.emit("weather", &weather_vals(e.weather.as_deref().unwrap_or_default()), at)?,
            "fov-set" => cx.emit("cam_fov", &[Val::Slot, Val::F(e.value.unwrap_or(0.0))], at)?,
            other => return err(Code::ActionUnsupported, format!("action {other} is not in v1")),
        }
    }
    // MO-4 (SECMO4-2, -5): the fx block (checked by fx_pack_rules): fires at
    // start_s, explosion i at start_s + i * rate_s, pinned damage 1.0, audible
    // and invisible false, shake 0, max_children 0.
    if let Some(f) = &s.fx {
        let ap = |name: &str| anchors.get(name).map(|a| a.0).ok_or_else(|| PackErr::new(Code::AnchorUnknown, "fx point"));
        for name in f.fire_points.iter().flatten() {
            cx.emit("fire", &[xyz(ap(name)?), Val::F(0.0), Val::I(0), Val::F(1.0), Val::I(0)], At { ms: f.start_s * 1000, ..a0 })?;
        }
        if let (Some(points), Some(tags), Some(count), Some(rate)) = (&f.points, &f.tags, f.max_events, f.rate_s) {
            for i in 0..count as usize {
                let ms = (f.start_s + i as u32 * rate) * 1000;
                cx.emit("explosion", &[xyz(ap(&points[i % points.len()])?), Val::Name(tags[i % tags.len()].clone()), Val::F(1.0), Val::B(false), Val::B(false), Val::F(0.0)], At { ms, ..a0 })?;
            }
        }
        // G1 (checked by combat_extras): bullet i at start_s + i * shot_every_ms,
        // damage 0, the pistol, no owner, audible, speed -1 (default).
        if let (Some(count), Some(every), Some(from), Some(to)) = (f.shots, f.shot_every_ms, &f.shot_from, &f.shot_to) {
            for i in 0..count as usize {
                let ms = f.start_s * 1000 + i as u32 * every;
                cx.emit("gunfire", &[xyz(ap(&from[i % from.len()])?), xyz(ap(&to[i % to.len()])?), Val::I(0), Val::B(true), Val::Name("pistol".into()), Val::Slot, Val::B(true), Val::F(-1.0), Val::B(false)], At { ms, ..a0 })?;
            }
        }
        // G3 (checked by combat_extras): walk leg i at walk_start_s + i * walk_every_s, speed 1.0 (walk).
        if let (Some(w), Some(start), Some(every)) = (&f.walk_to, f.walk_start_s, f.walk_every_s) {
            for (i, name) in w.iter().enumerate() {
                let p = ap(name)?;
                let ms = (start + i as u32 * every) * 1000;
                cx.emit("walk", &[Val::Slot, Val::F(p[0]), Val::F(p[1]), Val::F(p[2]), Val::F(1.0), Val::I(WALK_TIMEOUT_MS), Val::I(0), Val::I(0), Val::F(0.5), Val::F(0.0), Val::I(0)], At { ms, ..a0 })?;
            }
        }
    }
    // R21 S4a (SECDR-4): the vehicle mode carrier (checked by vehicle_rules;
    // never issued: the Director seats the player through veh_seat).
    if let Some(v) = &s.vehicle {
        cx.emit("seat_vehicle", &[Val::I(v.mode.cell())], a0)?;
        // R21 S4b (SECDR-8): one never-issued drive_point carrier per route
        // point, candidate 0 = the scene's route, then the fallbacks in order
        // (checked by vehicle_rules).
        if matches!(v.mode, VehicleMode::Drive | VehicleMode::Probe) {
            let cands = s.route.iter().chain(v.fallback.iter().flatten());
            for (k, c) in cands.enumerate() {
                let r = routes.get(c).ok_or_else(|| PackErr::new(Code::PackMissing, "route candidate"))?;
                for p in &r.point {
                    cx.emit("drive_point", &[xyz(p.pos), Val::F(p.speed_mps), Val::I(k as i64)], a0)?;
                }
            }
        }
    }
    if s.measure.secondary.iter().flatten().any(|x| *x == Secondary::Entities) {
        cx.emit("nearby_peds", &[Val::Slot, Val::Slot, Val::I(-1)], a0)?;
    }
    Ok(())
}

/// V1-5b.1 (D3): weather pinned `[name, true, true, false, 0.0, false, false]`
/// (now + persist; R15-movement K17).
fn weather_vals(name: &str) -> [Val; 7] {
    [Val::Name(name.to_string()), Val::B(true), Val::B(true), Val::B(false), Val::F(0.0), Val::B(false), Val::B(false)]
}

#[cfg(test)]
mod meta_tests {
    use super::*;

    fn key(t_s: f64, pos: [f64; 3], yaw: f64, fov: f64) -> Key {
        Key { t_s, pos, rot_deg: [0.0, 0.0, yaw], fov }
    }

    fn path(keys: Vec<Key>) -> PathToml {
        PathToml { interp: Interp::Linear, focus: None, key: keys }
    }

    #[test]
    fn r32_m6_motion_meta_measures_span_rate_translation_and_fov() {
        let p = path(vec![key(0.0, [0.0, 0.0, 0.0], 0.0, 60.0), key(60.0, [30.0, 0.0, 0.0], 0.0, 60.0), key(120.0, [30.0, 0.0, 0.0], 90.0, 30.0)]);
        let m = motion_meta(&p, 60);
        assert_eq!(m.yaw_span_deg, 90.0);
        assert_eq!(m.angular_rate_max_deg_s, 1.5);
        assert_eq!(m.angular_rate_mean_deg_s, 0.75);
        assert_eq!(m.translation_max_mps, 0.5);
        assert_eq!(m.translation_mean_mps, 0.25);
        assert_eq!((m.fov_min_deg, m.fov_max_deg), (30.0, 60.0));
        assert_eq!((m.path_s, m.window_s), (120.0, 60));
        // Static one-key path: all rates and spans zero, not NaN.
        let s = motion_meta(&path(vec![key(0.0, [1.0, 2.0, 3.0], 45.0, 50.0)]), 10);
        assert_eq!((s.yaw_span_deg, s.angular_rate_mean_deg_s, s.angular_rate_max_deg_s, s.translation_mean_mps, s.translation_max_mps), (0.0, 0.0, 0.0, 0.0, 0.0));
        assert_eq!((s.fov_min_deg, s.fov_max_deg, s.path_s, s.window_s), (50.0, 50.0, 0.0, 10));
        // Pitch/roll count toward the angular rate, not the yaw span.
        let mut k2 = key(10.0, [0.0, 0.0, 0.0], 0.0, 50.0);
        k2.rot_deg = [30.0, 0.0, 0.0];
        let r = motion_meta(&path(vec![key(0.0, [0.0; 3], 0.0, 50.0), k2]), 10);
        assert_eq!((r.yaw_span_deg, r.angular_rate_max_deg_s), (0.0, 3.0));
    }

    #[test]
    fn r32_m4_pair_hash_is_short_lower_hex_and_path_sensitive() {
        let a = pair_sha12("city-01-r2", Some("paths/pan-city.toml"));
        assert_eq!(a.len(), 12);
        assert!(a.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        assert_eq!(a, pair_sha12("city-01-r2", Some("paths/pan-city.toml")));
        assert_ne!(a, pair_sha12("city-01-r2", Some("paths/pan-city-r1.toml")));
        assert_ne!(a, pair_sha12("city-01-r1", Some("paths/pan-city.toml")));
        assert_ne!(a, pair_sha12("city-01-r2", None));
        assert_eq!(CrowdBand::Sterile.token(), "sterile");
        assert_eq!(CrowdBand::Populated1.token(), "populated-1");
        assert_eq!(CrowdBand::Populated3.token(), "populated-3");
    }
}
