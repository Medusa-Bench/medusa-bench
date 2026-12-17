# mbench-pack formats (normative)

PLAN-V1 slice V1-3. This file is normative for `lbench-plan/2` (V1-8; was
`lbench-plan/1`), the `.lbcorpus` container, the `env-cases` table and (V1-8)
the `motion-cases` table and the camera path evaluation. The numeric values and the
record layout are generated from `src/plan.rs` and `manifest/1.0.2.1.toml`
into `director/gen/manifest_1_0_2_1.h` (A5 keeps them byte-equal).

## Scene pack `lbench-scenepack/1` (v1 subset of R12 §7)

A pack folder holds exactly: `pack.toml`, `anchors.toml`, optional `license`,
and `paths/<name>.toml`. Every name matches
`^[a-z0-9][a-z0-9_-]{0,63}(\.toml)?$`, the stem is no device name, at most 3
components, `/` only. Files are opened by handle through
`mbench_detect::fsread::open_read_deny_write`; the handle must show no
reparse attribute, exactly one link, and a final path inside the pack root.
Caps: 256 KiB per file, 4 MiB per pack, 256 files, checked from the handles
before any byte is parsed. TOML nesting depth <= 16 (root = 1), checked on the
parsed tree; the parser's own recursion limit stays on.

- Coordinates appear only in `anchors.toml` (`[[anchor]] id, pos, heading_deg,
  region_class`) and `paths/*.toml` (`interp`, `[[key]] t_s, pos, rot_deg,
  fov`). `pack.toml` refuses any coordinate key and any array of 2 or more
  numbers (`PACK_COORDS`). Events are positioned with `at = "<anchor id>"`.
- Classes: `gate`, `controlled`, `spectacle`, `detector`, `flight`, `probe`,
  `stress` (closed; anything else `UNKNOWN_CLASS`).
- R20 S1 stress scenes (SECST-12): a `stress` scene names `route =
  "paths/<name>.toml"` (only a stress scene does; `CLASS_RULE`), uses the
  `gameplay` camera, has no fx block and no pack spawn event (`CLASS_RULE`), is
  never the anchor scene (`CLASS_RULE`), and runs after every other scene: once a
  stress position is reached only stress scenes follow, then the closing anchor
  and an fx scene (`ORDER`). Its natives need `in_game` proofs like any non-probe
  class (`PROOF_TOO_LOW`). A route file is a `paths/*.toml` with
  `kind = "route"`, `bucket` (`all` | `below-30` | `30-70` | `70-100`),
  `repeat` 1..=4 and 2..=256 `[[point]] pos, speed_mps`; positions in the `world`
  domain and not zero (`ARG_DOMAIN`), speed 2..=20 m/s (SECST-5 `carvel`,
  `ARG_DOMAIN`), segments 1..=200 m, one lap <= 5 km (`PATH_BOUNDS`). A camera
  path can never name a route file (`PACK_MISSING`). The route hash is the
  SHA-256 of the route's canonical JSON (file name excluded); it is recorded per
  stress position with the compiled scene, in `pack-run.json`
  (`stress_positions`, `route_sha256`) and on the score card. Stress positions
  are never in the main score, its partial check, its 1 % low or a compare; they
  form the card's `stress_score` sub-score. Routes join the canonical JSON
  (`routes`) only when present, so older packs keep their `pack_sha256`.
- Event actions: the R12 §7.4 vocabulary; v1 compiles `explosion`, `smoke`,
  `fire`, `spawn-ped`, `spawn-vehicle`, `density`, `clear-area`, `time-step`,
  `weather-set`, `fov-set`; the rest are `ACTION_UNSUPPORTED`.
- Camera: `gameplay` (no path), `static` (a path with one key), `c2lite`
  (two or more keys; needs cap `per_frame_tick` in game, else `CAP_MISSING`;
  V1-8 SECMO-18 exemption: under the `VsMotion` probe step only, `c2lite`
  compiles while the cap is not `in_game`, for the L-M1 evidence run; every
  other step and probe-off stay `CAP_MISSING`),
  `engine-interp` (`CAMERA_UNSUPPORTED` until X10).
- V1-8 camera paths (`c2lite`; SECMO-8, -9, -10, -19), compile rules:
  `interp` is `linear` or `catmull-rom` (centripetal); optional
  `focus = "camera"` (only on a `c2lite` path, else `PATH_BOUNDS`; skipped in
  the canonical JSON when absent). Keys: 2..=48 (`PATH_BOUNDS`); `t_s` from 0,
  in 0..=600 s, at least 100 ms apart after rounding to ms (`TIMING`); the
  last key at or after `max(LB_SETTLE_MS + LB_WINDOW_MS, (settle_max_s +
  window_s) * 1000)` = 120 s with the fixed Director timings (`TIMING`:
  motion starts at SETTLE start, so the window sees path time
  [settle, settle + window]); each rotation component changes by less than
  180 degrees between keys (`PATH_BOUNDS`); speed (chord, and for
  centripetal paths also >= 128 samples per segment) at most 5 m/s, 30 m/s in
  a `flight` scene; angular rate per component at most 3 deg/s, 20 deg/s in a
  `flight` scene (`PATH_BOUNDS`; V1-8 MO-1c: a `probe` scene tagged
  `fast-traversal` also gets the flight caps, since non-probe classes need
  `in_game` proofs the camera natives do not have yet); centripetal keys at least 0.1 m apart and
  knots in bounds (`PATH_BOUNDS`); the sampled curve (overshoot included) in
  the `world` domain (`PATH_BOUNDS`); key positions in `world`, rotations in
  `rotkey` (degrees converted to radians, yaw unwrapped), FOV in 5..130
  (`ARG_DOMAIN`). A `fov-set` event in a `c2lite` scene is `CLASS_RULE`.
- MO-3 scene class (SECMO3-9, -10, -12), `setup` keys (both skipped in the
  canonical JSON when absent): `population = "sterile" | "populated"` and, only
  for `populated`, `population_level` in the closed set {1.0, 3.0} (else
  `ARG_DOMAIN`; a level without `populated`, or `sterile` with a level, is
  `SCHEMA`). A classed scene names its `weather` (`SCHEMA`; no default weather
  has proof yet), pins the clock (`setup.time`, default 12:00 compiled into a
  `clock` record), carries no `setup.density` and no `time-step`,
  `weather-set` or `density` event (`CLASS_RULE`). `sterile` needs
  `clear_area_m` (`CLASS_RULE`) and compiles to the six density natives
  (`density_peds`, `density_vehicles`, `density_random_vehicles`,
  `density_parked`, `density_scenario`, `density_ambient_peds`) at 0.0 with
  `every_frames` 1; `populated` compiles to `density_peds` and
  `density_vehicles` at the level with `every_frames` 1, plus one `density_cap`
  record at the level only when the level is above 1.0. A `density` event
  with `at_frame` != 0 is `TIMING` (any scene). Under the `VsWorld` and `V01`
  steps a legacy `setup.density` or `density` event is `PROBE_STEP_SET`.
- MO-4 fx block (SECMO4-2, -4, -5, -6, -7). `[pack] fx_opt_in = true` and one scene
  with `fx = { kind = "explosions" | "fire" | "both", start_s, rate_s, max_events,
  points = [anchor ids], tags = ["grenade" | "car" | "bullet", ...], fire_points =
  [anchor ids] }` (explosions need points, tags, max_events, rate_s; fire needs
  fire_points; nothing else). The pack compiles only with the host `--fx`
  (`FX_NOT_ENABLED`), under `--probe vs-fx` (else `PROBE_STEP_SET`); `fx_opt_in`
  or `--fx` without an fx scene is `FX_RULE`. `order` = [anchor, ..., anchor, fx]
  (v0.3 also: [fx] with no `anchor_scene`, or [staging, fx], see below):
  the fx scene once, last, not the anchor scene; sterile with `wanted_max = 0` and
  a static camera. Explosion i fires at `start_s + i * rate_s` s after
  `MEASURE_OPEN` at `points[i % n]` with `tags[i % n]`; fires at `start_s`.
  Limits: `rate_s` >= 5, `max_events` 1..=24, at most 2 explosions in any 10 s,
  `start_s` >= 1, the last event at least 10 s before the window end (and <= 50 s),
  fire points 1..=2; every point at least 30 m from the scene anchor (the carrier)
  and 40 m from every camera key. Refusals name the scene, the point index and the
  rule, never a value. Cells are pinned: tag = the `explosion_tag` enum index,
  damage 1.0, audible and invisible false, shake 0; fire max_children 0, sound
  pointer 0, scale 1.0. Legacy `explosion`, `smoke` and `fire` events are
  `FX_RULE` (under a probe step `PROBE_STEP_SET`); only the test corpus step
  compiles them (timed by `at_ms`). E8 counts `at_ms` (frames at 240 fps) and
  caps explosions at 24 per plan.
- R20 S3a vehicle spawn probe (SECST-1, -2, -3, -10, -13): one `spawn-vehicle`
  event (`at` = an anchor id, `model` = a `vehicles` list value) compiles to one
  `spawn_vehicle` record: cell 0 the model index, cell 1 a pinned false, cells 2..3
  the anchor position (`v3 world`), cell 4 its heading (`rad`). The record is never
  issued as a native (its `REQUEST_MODEL` id is the plan carrier only; parity
  covers args 0..1): the Director spawns through the pinned ViceHook `spawnVehicle`
  export (`lb_hook_v1` minor 1 `spawn_vehicle`, `caps.spawn = 1`, else `DORMANT
  SPAWN_DISABLED`). The pack compiles only with the host `--spawn`
  (`SPAWN_NOT_ENABLED`) under `--probe vs-spawn` (else `PROBE_STEP_SET`; the corpus
  step needs neither); `--spawn` without a spawn is `SPAWN_RULE`. Rules
  (`SPAWN_RULE`, no numbers in the detail): exactly one `spawn-vehicle` event per
  pack, `at_frame = 0`, in the scene that is the last position (once, not the
  anchor scene; `order` = [anchor, ..., anchor, spawn], v0.3 also [spawn] with no
  `anchor_scene`, or [staging, spawn]: the staging anchor scene is tagged `unscored`,
  gameplay camera with no path, no route, events or fx, `window_s = 1` and
  `settle_max_s <= 5`, else `ANCHOR_ORDER`), no fx scene in the same
  pack, a proven model key (`in_game`, non-zero: `sedan-a`), the spawn anchor 6..=30
  m (3D, inclusive) from the scene's anchor. A stress scene still takes no pack
  spawn event (`CLASS_RULE`). Director (C) and host (Rust) policy: the
  `spawn_vehicle` records in the highest scene (up to 3), plus (OL1, one launch)
  exactly one in the scene of the plan's one `seat_vehicle` record when that scene
  is lower (a drive before combat), else `SPAWN_SCENE`; every other spawn record
  stays `SPAWN_DISABLED`.
- Not in v1: `[defaults]`, `variants`, `gates`, `variance`, `detects`,
  `teardown`, `t0_fallback`, `spawns/*.toml` (an unknown key is refused).

Compile error codes: see `src/error.rs` (`Code`). The canonical JSON (sorted
keys, floats with exactly 3 decimals, LF) is an in-memory hash input only;
`pack_sha256` is its SHA-256. Probe mode (`ProbeMode::On { step }`) is a host
parameter, never a pack field.

## Plan `lbench-plan/2`

V1-8 (SECMO-3): version 2 adds the record `kind` byte (v1 byte 3, pad) and the
camera-path records; a version-1 plan is `PLAN_VERSION`, and the new cell
rules and domains are also bound by `manifest_hash` (E5). Little-endian, no
implicit padding. Length is exactly `128 + count * R` and
at most 131,072 (T5 session mode; was 65,536). `K` is the most **cells** of any executable entry (V1-5b.1:
`entity` and `v3` args take 2 cells each). With the 1.0.2.1 manifest:
`K = 12` (G1: `gunfire` SHOOT_SINGLE_BULLET_BETWEEN_COORDS and `walk`
TASK_GO_STRAIGHT_TO_COORD, 12 cells each; was 9, `teleport`), `R = 24 + 8 * K = 120`,
`MAX_RECORDS = floor((131,072 - 128) / R) = 1091`. K stays below 14 (`PLAN_K_LIMIT`).

| Off | Size | Field | Rule | Code | Order |
|---|---|---|---|---|---|
| - | - | file length | 128 <= len <= 131,072 | `PLAN_SIZE` (1) | 1 |
| 0 | 8 | magic | `4C 42 50 4C 41 4E 00 00` | `PLAN_MAGIC` (2) | 2 |
| 8 | 2 | version | 2 | `PLAN_VERSION` (3) | 3 |
| 10 | 2 | header_size | 128 | `PLAN_HEADER` (4) | 4 |
| 12 | 2 | record_size | `R` | `PLAN_HEADER` (4) | 5 |
| 14 | 1 | offline_asserted | 0 or 1 | `PLAN_FLAG` (5) | 6 |
| 15 | 1 | probe_enabled | 0 or 1 | `PLAN_FLAG` (5) | 7 |
| 16 | 4 | record_count | 1 <= count <= `MAX_RECORDS` | `PLAN_COUNT` (6) | 8 |
| - | - | exact length | len == 128 + count * R (checked) | `PLAN_LENGTH` (7) | 9 |
| 20 | 4 | crc32 | CRC-32/ISO-HDLC over the whole file, bytes 20..24 as zero | `PLAN_CRC` (8) | 10 |
| 24 | 8 | game_build_ts | non-zero | `PLAN_HEADER` (4) | 11 |
| 32 | 8 | issued_at_ms | non-zero | `PLAN_TIME` (9) | 12 |
| 40 | 8 | expiry_ms | issued < expiry <= issued + 21,600,000 | `PLAN_TIME` (9) | 13 |
| 48 | 16 | nonce | not all zero | `PLAN_NONCE_ZERO` (10) | 14 |
| 64 | 32 | manifest_hash | SHA-256 of `lbench-manifest-table/1` | env E5 | - |
| 96 | 32 | pack_sha256 | SHA-256 of the canonical JSON | - | - |
| 128 | R * n | records | below | per field | 15 |

Record (records in order, fields in offset order; the first failure wins):

| Off | Size | Field | Rule | Code |
|---|---|---|---|---|
| 0 | 2 | manifest_index | < executable-table length | `PLAN_INDEX` (11) |
| 2 | 1 | budget_class | 0 none, 1 explosion, 2 fire, 3 spawn; must equal the entry's | `PLAN_RECORD` (12) |
| 3 | 1 | kind (V1-8) | 0 action, 1 path_key, 2 path_header, 3 settle (v0.3); else | `PLAN_RECORD` (12) |
| 4 | 2 | scene | < 64 (position in `order`) | `PLAN_RECORD` (12) |
| 6 | 2 | every_frames | 0 (once) or 1 (every frame); 0 for any budgeted entry | `PLAN_RECORD` (12) |
| - | - | every-frame trigger (MO-3, SECMO3-10) | `every_frames` 1 needs `at_frame` 0 and `at_ms` 0 (checked after `at_ms`) | `PLAN_RECORD` (12) |
| 8 | 8 | native_id | == the entry's id | `PLAN_INDEX_ID` (14) |
| 16 | 4 | at_frame | <= 216,000 (frames after stage_done) | `PLAN_RECORD` (12) |
| 20 | 4 | at_ms | <= 3,600,000 (camera key time) | `PLAN_RECORD` (12) |
| - | - | kind rules (V1-8) | path_key: index is `cam_coord`, `cam_rot` or `cam_fov`, `every_frames` 0, `at_frame` 0; path_header: index is `cam_create`, `every_frames`, `at_frame`, `at_ms` 0; settle (v0.3): index is `teleport`, `every_frames`, `at_frame`, `at_ms` 0 | `PLAN_RECORD` (12) |
| 24 | 8 * K | cells | per the entry's arg shape (V1-8: per kind, below); unused cells all zero | `ARG_DOMAIN` (15) / `PLAN_PAD` (13) |
| - | - | path structure (V1-8) | below, per record after its cells, then once after the last record | `PATH_SHAPE` (16) |

Cell rules (value bytes first, then the cell's unused bytes):

- `i32 lo hi`: bytes 0..4 an i32 in [lo, hi] else `ARG_DOMAIN`; bytes 4..8 zero else `PLAN_PAD`.
- `f32 lo hi`: bytes 0..4 an f32, finite, not subnormal, in [lo, hi] else `ARG_DOMAIN`; bytes 4..8 zero else `PLAN_PAD`.
- `bool`: byte 0 is 0 or 1 else `ARG_DOMAIN`; bytes 1..8 zero else `PLAN_PAD`.
- `enum L` / `model L`: bytes 0..4 a u32 index < len(L) else `ARG_DOMAIN`; bytes 4..8 zero else `PLAN_PAD`.
- `handle K` / `buffer K`: all 8 bytes zero else `ARG_DOMAIN` (the plan never supplies one).
- V1-5b.1 `entity K` (2 cells, lo then hi): each cell all zero else `ARG_DOMAIN` (the
  Director pushes its own two cells).
- V1-5b.1 `v3 D` (2 cells): cell a = x f32 bits | y f32 bits << 32, cell b = z f32 bits.
  Each component finite, not subnormal (0.0 and -0.0 allowed) and in domain `D`'s bounds.
  Cell a: either half bad -> `ARG_DOMAIN` (no pad check: all 8 bytes are value). Cell b:
  z first (`ARG_DOMAIN`), then bytes 4..8 zero (`PLAN_PAD`). Domains (compiled in, in the
  hashed table): `world` x, y in [-20000, 20000], z in [-2000, 5000]; `rot` each in
  [-2 pi, 2 pi] radians. The C Director refuses a domain id it does not know
  (`ARG_DOMAIN`).
- V1-5b.1 `rad`: bytes 0..4 an f32 in [-2 pi, 2 pi] (bound bits `0x40c90fdb`), finite, not
  subnormal, else `ARG_DOMAIN`; then bytes 4..8 zero else `PLAN_PAD`.
- A cell past the entry's cell count: all zero else `PLAN_PAD`.
- V1-5b.1 residual (SECV15B1-12, accepted): the decoder accepts explosion tags 0..14
  (`i32 0 14`); the closed set {0, 5, 12, 14} is enforced by the compiler only.
  Binding V1-5b.2 prerequisite: a decoder-side tag-set check (Rust and C,
  `ARG_DOMAIN`) before any `FxProbe` step exists.
- V1-5b.1 (D8): the format version stays `lbench-plan/1`; the new cell rules are bound by
  `manifest_hash` (every older plan is refused `WRONG_MANIFEST`, E5). V1-8 then moves to
  `lbench-plan/2` (record kinds).
- V1-8 domains (in the hashed table): `vel` (id 2, SECMO-1) each component in
  [-100, 100] m/s (`0x42c80000`), the Director-computed focus velocity (no plan native
  takes it); `rotkey` (id 3, SECMO-9) x and y in [-2 pi, 2 pi], z (the unwrapped yaw) in
  [-8 pi, 8 pi] (`0x41c90fdb`), only for a path key's `cam_rot` v3 (no manifest arg takes
  it).

### Version 3: the engine family stem (S-GENERIC v2)

A plan for a runtime of another engine family than `larp` (a build whose game image
modules are named `<stem>-image-<16 hex>.dll`) is version 3: the version-2 layout with
`header_size` 144 and one more header field. A `larp` plan stays version 2, byte for byte.

| Off | Size | Field | Rule | Code | Order |
|---|---|---|---|---|---|
| 8 | 2 | version | 2 or 3 (else) | `PLAN_VERSION` (3) | 3 |
| 10 | 2 | header_size | 128 for version 2, 144 for version 3 | `PLAN_HEADER` (4) | 4 |
| - | - | exact length | len == header_size + count * R | `PLAN_LENGTH` (7) | 9 |
| 128 | 16 | engine_stem (version 3 only) | the stem `^[a-z][a-z0-9]{3,15}$`, then only zero bytes; never `larp`; checked after the nonce | `PLAN_HEADER` (4) | 14b |
| 144 | R * n | records (version 3) | as in version 2 | per field | 15 |

The Director selects the loaded game image module `<root>\cache\images\<stem>-image-<16 hex>.dll`
with the plan's stem (`larp` for version 2) and checks the stem's shape again itself.

### Record kinds and camera paths (V1-8, SECMO-3)

- kind 0 `action`: every rule above, as in v1.
- kind 1 `path_key`: one key of a camera path. Cells per the entry, except: a `cam_rot`
  key's v3 cells are checked in `rotkey` (not `rot`); a `cam_coord` key's cell
  `LB_PATH_KNOT_CELL` (4, the first cell after `handle camera, v3 world, bool`) is its
  knot: an f32 in [0, 16384] (`0x46800000`), finite, not subnormal (`ARG_DOMAIN`), then
  bytes 4..8 zero (`PLAN_PAD`). Every other unused cell is zero (`PLAN_PAD`).
- kind 2 `path_header`: one per path. Cell 0: byte 0 `interp` (0 linear, 1 centripetal),
  byte 1 `focus` (0 or 1), bytes 2..4 the key count `n` (u16, 2..=48), each else
  `ARG_DOMAIN`; bytes 4..8 zero, then cells 1..K zero (`PLAN_PAD`).
- kind 3 `settle` (v0.3): the scene's settle bounds; never issued as a native. Index is
  `teleport` (every scene has one). Cell 0: byte 0 `settle_min_s`, byte 1 `settle_max_s`,
  `min <= max <= 60` (`LB_PLAN_SETTLE_MAX_S`), else `ARG_DOMAIN`; bytes 2..8 zero, then
  cells 1..K zero (`PLAN_PAD`). At most one per scene (a second: `PLAN_RECORD`, checked
  in record order with the path structure). Any step may carry it (`PROBE_STEP_SET` exempts
  it from the path-record rule). The compiler emits one per scene right after `heading`
  from the scene's `timeline`. The Director settles a scene with one for `settle_max_s`,
  or ends the settle from `settle_min_s` on once `HAS_COLLISION_LOADED_AROUND_ENTITY`
  (player) is 1 on 3 consecutive 1 Hz polls (the ARRIVE check; polled only when
  min < max); a scene without one settles the fixed `LB_SETTLE_MS`.
- Path structure, per record in record order, after its field and cell checks
  (`PATH_SHAPE`; reference `plan::PathCheck`):
  - a header needs exactly one earlier kind-0 `cam_create` in its scene, no earlier
    header in that scene and no earlier kind-0 `cam_coord`/`cam_rot`/`cam_fov` there;
  - right after a header come exactly `3 n` key records of the same scene: key `i` is
    `cam_coord`, `cam_rot`, `cam_fov` (in that order) with one `at_ms`; key 0 at 0, every
    next key strictly later;
  - knots: linear, every knot cell is 0; centripetal, the first knot is +0.0 (bits 0) and
    each next knot minus the last (f32 subtraction) is at least 0.01 (`0x3c23d70a`);
  - a key record outside such a block, a kind-0 `cam_create`, `cam_coord`, `cam_rot` or
    `cam_fov` in a scene after its header, and a block still open after the last record
    are refused.
- E6 (proof) of a path record is its native's effective proof (no list-key lookup); E8
  budgets are unchanged (path records have budget class 0 and `at_frame` 0).
- The C Director decodes and checks plan/2 exactly as above (MO-1a). MO-1b runs the
  paths: path records are never issued as records (one-shot, per-frame or window
  stretch; SECMO-5); the pose of a scene's path is evaluated every tick (below) from
  its CAMERA (t = 0) through SETTLE and the window (`director/README.md`, "Camera
  paths").

### Camera path evaluation (V1-8, SECMO-8, -9, -10; reference `path::eval`)

Normative for the MO-1b Director (`director/motion.c`; f32, `+ - * /` only, no `<math.h>`,
no square root; `director/tests` compares it with `tests/corpus/motion-poses`, generated
from `path::eval` by `tests/motion.rs`).
Keys `i = 0..n-1`: time `T_i` (ms, `T_0 = 0`), position `P_i`, rotation `R_i` (radians;
x pitch, y roll, z unwrapped yaw), FOV `F_i`, knot `k_i`. Input: `t` in microseconds since
motion start (motion starts at SETTLE start and restarts with it, SECMO-10).

- `t >= T_{n-1} * 1000`: the last key's pose is held and the window is excluded
  (`MOTION ... exhausted=1`; the analyzer excludes it as `PATH_EXHAUSTED`).
- Else segment `i` = the last key with `T_i * 1000 <= t`; `s = (f32)(t - T_i * 1000) /
  (f32)((T_{i+1} - T_i) * 1000)`.
- `lerp(a, b, s) = a + (b - a) * s`. Rotation and FOV are always linear; position is
  linear when `interp = 0`.
- Centripetal (`interp = 1`, Barry-Goldman): `P_{-1} = P_0 + (P_0 - P_1)`, `k_{-1} = k_0 -
  (k_1 - k_0)`, `P_n = P_{n-1} + (P_{n-1} - P_{n-2})`, `k_n = k_{n-1} + (k_{n-1} -
  k_{n-2})`; `u = lerp(k_i, k_{i+1}, s)`; with `(p0, p1, p2, p3)` and `(k0, k1, k2, k3)` the
  points and knots `i-1 .. i+2`, per component:
  `A1 = (p0 (k1 - u) + p1 (u - k0)) / (k1 - k0)`, `A2 = (p1 (k2 - u) + p2 (u - k1)) / (k2 -
  k1)`, `A3 = (p2 (k3 - u) + p3 (u - k2)) / (k3 - k2)`, `B1 = (A1 (k2 - u) + A2 (u - k0)) /
  (k2 - k0)`, `B2 = (A2 (k3 - u) + A3 (u - k1)) / (k3 - k1)`, `C = (B1 (k2 - u) + B2 (u -
  k1)) / (k2 - k1)`. Every divisor `<= 0` or not finite, and every non-finite result, is
  an error (the Director stops with `ARG_DOMAIN`; SECMO-1/-8).
- The yaw is wrapped into (-pi, pi] before its cell check: subtract 2 pi (`0x40c90fdb`)
  while above pi (`0x40490fdb`), add it while at or below -pi, at most 8 steps (else an
  error). Pitch and roll are already within `rot`.
- Knots (compiler): `k_0 = 0`, `k_{j+1} = k_j + |P_{j+1} - P_j|^0.5`, summed in f64 over
  the f32 key positions and rounded to f32 once per knot.

Environment checks after all structural checks, in order (reference
`plan::check_env`, injected inputs): E1 SHA-256 of the exact bytes ==
`LBENCH_PLAN_SHA256` (`PLAN_DIGEST` 32); E2 nonce == `LBENCH_PLAN_NONCE`
(`NONCE_MISMATCH` 33); E3 arm event exists (`HOST_LOST` 34); E4
`issued_at_ms - 60,000 <= now_ms` (`PLAN_NOT_YET` 36) and `now_ms <
expiry_ms` (`PLAN_EXPIRED` 35); E5 build timestamp (`WRONG_BUILD` 37) and
manifest hash (`WRONG_MANIFEST` 38); E6 every record's effective proof is
`in_game` unless `probe_enabled == 1` (`PROOF_TOO_LOW` 39); E7 without an
`in_game` online-state native, `offline_asserted == 1` (`OFFLINE_UNASSERTED`
40); E8 budgets (`EFFECT_BUDGET` 41), table below. E6 counts, besides the
native and its buffer kinds, the proof of every list key an enum or model
cell selects (SECV14-2).

### E8 budgets (SECV14-9, PV14-4)

Static values are in frames at `BUDGET_FPS = 240` (reference
`plan::budget_ok`; the C Director re-simulates the same rules before
arming). Run-time values are in `GET_GAME_TIMER` ms and are enforced by the
Director before every budgeted native (`EFFECT_BUDGET_RT`).

| Rule | Static (plan check) | Run-time (`EFFECT_BUDGET_RT`) | Source |
|---|---|---|---|
| Explosions per frame | <=4 records with the same `at_frame` in a scene | <=4 issued within one Director step | R12 §7.6 4 |
| Live explosions | <=8 live; each lives 2,400 frames, on the plan timeline | <=8 issued within any 10,000 ms, never reset at a scene boundary | R12 §7.6 4 |
| Spawn gap | >=720 frames between spawn records of one scene | >=3,000 ms between two spawn issues, never reset | R12 §7.6 4 |
| Spawns per plan | <=460 spawn records | <=460 spawn issues since arming | R12 §7.6 4 |
| Fires per scene | <=2 fire records per scene (`MAX_FIRES_PER_SCENE`) | <=2 fire issues since the last completed teardown | lbench budget (not from R12; tunable after V1-5 data) |
| Fires per plan | <=8 fire records (`MAX_FIRES_PER_PLAN`) | <=8 fire issues since arming | lbench budget (not from R12; tunable after V1-5 data) |
| Live spawned entities | <=16 spawn records per scene (`MAX_LIVE_SPAWNS`) | <=16 spawn issues since the last completed teardown | lbench budget (not from R12; tunable after V1-5 data) |

What counts: one fire = one record with budget class 2 (`max_children` does
not count; it is bounded by its `f32 0 25` domain, V1-5b.1). One spawned entity = one
record with budget class 3, live until its scene's teardown. Explosion plan
timeline: scene `s+1` frame 0 sits at scene `s`'s largest `at_frame` over all
its records; an explosion at timeline frame `f` is live at `g` when
`0 <= g - f < 2,400`. The per-frame cap stays per scene.

### Probe steps (SECV14-5, PV14-5; V1-8 SECMO-2 adds `VsMotion`; MO-3 adds `VsWorld` and `V01`)

`ProbeMode::On` takes the closed `ProbeStep` enum. `LD3Smoke`: plan records
whose action is `teleport`, `heading` (V1-5b.1: issued right after every
teleport), `clock`, `weather` or `wanted_max`, and the
Director-internal natives `player_ped_id`, `game_timer`, `entity_coords`,
`clock_hours`. The corpus step: every plan-native index, no Director-internal
native (corpus and test code only). `compile` and `encode` refuse a record
outside the step's set (`PROBE_STEP_SET`); the step itself is never encoded.
`VsBase` (V1-5b.VS): LD3Smoke's actions plus `clear_area`, `cam_create`,
`cam_active`, `cam_coord`, `cam_rot`, `cam_fov`, `render_cams`; Director natives
LD3Smoke's plus `cam_render_off`, `cam_destroy`. `VsMotion` (V1-8): exactly
`VsBase`'s plan actions; Director natives `VsBase`'s plus `cam_rendering`,
`final_cam_coord`, `frame_count`, `focus_set`, `focus_clear`. Only `VsMotion` (and
the corpus step) may carry path records (`kind != 0`); any other step refuses
them (`PROBE_STEP_SET`), and only `VsMotion` exempts `c2lite` from `CAP_MISSING`.
`VsWorld` (MO-3, SECMO3-1): `VsBase`'s actions plus the six density natives and
`density_cap`; Director natives `VsBase`'s plus `frame_count` and
`density_cap_restore`; no path, no explosion, fire or spawn (`PROBE_STEP_SET`).
`V01` (the v0.1 pack step): `VsWorld`'s actions; Director natives `VsWorld`'s united
with `VsMotion`'s; path records allowed and the `c2lite` exemption extended to it
(SECMO-18 as extended for v0.1); no fx native. MO-3 (SECMO3-1): every step whose plans
carry `clock` and `weather` also names `clock_minutes`, `weather_next` and
`weather_clear_persist` (LD3Smoke, VsBase, VsMotion included).
`VsSpawn` (R20 S3a, SECST-10): `VsWorld`'s actions plus `spawn_vehicle`; Director
natives `VsWorld`'s plus `veh_mission`, `veh_exists`, `veh_delete`,
`veh_delete_entity`; no path, no fx.
The CLI accepts exactly `--probe ld3-smoke`, `--probe vs-base`, `--probe
vs-motion`, `--probe vs-world`, `--probe v01`, `--probe vs-fx` and `--probe
vs-spawn`; any other value is `PROBE_STEP_UNKNOWN` (nothing loaded, compiled or
written).

### Director call set (SECV14-2)

The Director-internal natives a plan needs: always `player_ped_id`,
`game_timer` and `entity_coords`; `clock_hours` when any record's action is
`clock`; `cam_render_off` and `cam_destroy` when any is `cam_create`;
`freeze`, `request_collision` and `has_collision` when any is `teleport`
(V1-5b.VS, SECVS-1); `fire_stop` when any is `fire` (`fire_stop` is `disputed`, so such a plan
never arms; V1-5b.1 keeps it disputed: the Director has no `fire_stop` call
site). V1-8 (SECMO-2): the action rules read kind-0 records only; any `path_header`
adds `cam_rendering` (IS_CAM_RENDERING), `final_cam_coord`
(GET_FINAL_RENDERED_CAM_COORD) and `frame_count` (GET_FRAME_COUNT); a header with
`focus = 1` adds `focus_set` (SET_FOCUS_POS_AND_VEL) and `focus_clear` (CLEAR_FOCUS).
MO-3 (SECMO3-1, -7, -8, -11, -12): `clock` also adds `clock_minutes`
(GET_CLOCK_MINUTES); any `weather` adds `weather_next` (GET_NEXT_WEATHER_TYPE_HASH_NAME,
returns `hash`) and `weather_clear_persist` (CLEAR_WEATHER_TYPE_PERSIST, the teardown
release); any `density_cap` adds `density_cap_restore` (the same native as the cap, arg
`f32 1 1`: teardown restores the default cap 1.0); any kind-0 record with `every_frames`
1 adds `frame_count` (the DENSITY tick coverage). PAUSE_CLOCK,
_SET_MILLISECONDS_PER_GAME_MINUTE, SET_TIME_SCALE and _SET_WEATHER_TYPE_FROZEN are
outside MO-3 (no row). The clear-population natives and observed population counts are
deferred (SECMO3-2, -3): no row, no buffer path.
R20 S3a (SECST-3): any `spawn_vehicle` record adds `veh_mission`
(SET_ENTITY_AS_MISSION_ENTITY), `veh_exists` (DOES_ENTITY_EXIST), `veh_delete`
(DELETE_VEHICLE) and `veh_delete_entity` (DELETE_ENTITY); the two deletes take
`buffer vehicle_ref` (16 bytes, Director-only, the only buffer a Director native
may take, as its sole arg). The manifest refuses any row whose id is a raw
`VI_CREATE_*_ASYNC` id (`DENIED_IDS`).
R21 S4a (SECDR-4, -9): any `seat_vehicle` record (a carrier, never issued: cell 0
is the vehicle mode) adds `veh_seat` (SET_PED_INTO_VEHICLE), `veh_in`
(IS_PED_IN_VEHICLE), `on_foot` (IS_PED_ON_FOOT) and `unseat`
(CLEAR_PED_TASKS_IMMEDIATELY); with a `wanted_max` record it also adds
`wanted_get_max` (GET_MAX_WANTED_LEVEL), `wanted_restore` (SET_MAX_WANTED_LEVEL) and
`wanted_level` (GET_PLAYER_WANTED_LEVEL). Their args are compiled in (player and
vehicle cells from the Director, seat -1); no plan cell supplies an entity or a seat.
F7: the seat record also adds `veh_ground` (SET_VEHICLE_ON_GROUND_PROPERLY, pinned
`ebib -> b`, args compiled in as vehicle, 0, 0, 0), issued once after the confirmed seat;
the Director then holds the camera and the window until the vehicle's z speed (from
GET_ENTITY_COORDS samples, the `entity_coords` id every call set holds) stays under
0.2 m/s for 0.5 s, at most 3 s.
R21 S4b/S5/S6 (SECDR-7, -8): `drive_point` records (carriers, never issued: v3 world,
target speed `f32 2 20`, candidate `i32 0 7`; only with the seat record, in its scene,
at most 96 per plan) add `veh_coords` (GET_ENTITY_COORDS on the vehicle), `veh_velocity`
(SET_ENTITY_VELOCITY, `v3 carvel`: x and y within +-20 m/s, z within +-5),
`veh_heading` (SET_ENTITY_HEADING on the vehicle, rad), `veh_stop`
(SET_VEHICLE_FORWARD_SPEED, speed pinned 0) and `veh_freeze` (FREEZE_ENTITY_POSITION on
the vehicle). A scene's `vehicle = { mode = "drive" | "probe", fallback = [...] }` with
its `route` emits them (candidate 0 = the route, then each fallback; every candidate
starts within 60 m of the spawn point); `--probe vs-drive` with `--spawn` only.
R23 find 1/2 (car exit fix): a `seat_vehicle` record also adds `ped_in_any`
(IS_PED_IN_ANY_VEHICLE), `ped_collision` (SET_ENTITY_COLLISION), `ped_place`
(SET_ENTITY_COORDS_NO_OFFSET), `ped_heading` (SET_ENTITY_HEADING on the player) and
`freeze`; a `spawn_vehicle` record adds `seat_ped` (GET_PED_IN_VEHICLE_SEAT, seats -1..2).
The unseat is confirmed by DOES_ENTITY_EXIST(vehicle) == 1, IS_PED_IN_ANY_VEHICLE == 0 and
a driver seat that does not hold the player (IS_PED_ON_FOOT is only the seat's
precondition); while not confirmed, the forced-out fallback of VISE (unfreeze, collision
on, CLEAR_PED_TASKS_IMMEDIATELY, place 2.5 m to the driver side +0.05 z, heading) runs
every 2 steps up to step 12, never on a step whose player changed.
R23 find 2 (teardown order): the spawned vehicle becomes a mission entity first (before
the stop, the unseat and the delete; only when DOES_ENTITY_EXIST reads 1); before the
delete the seats -1..2 must be empty (the player: UNSEAT_FAILED; another ped: the Director
deletes no ped) or the vehicle is a leftover; the delete is still confirmed on a later step.
R23 combat (`combat = true` in the fx block; packs/v02-combat): the fx scene uses the gameplay
camera (the player on foot is the subject), every explosion and fire point is 8..=25 m from the
carrier, explosions are at least 2 s apart and at most 5 in any 10 s, and tags may add `gas`
(tag 14); the per-plan cap (24), the fire caps, the tail and `--fx` are unchanged; `close` and
`combat` exclude each other. The run-time explosion gap is 1.5 s. Any explosion or fire record
adds `player_invincible` (SET_ENTITY_INVINCIBLE): the player is invincible from the scene's
first fx native to its teardown. With no scripted camera the Director's live distance guard is
6 m (else 25 m).
G1-G3 (BUILD-LOOP-2, `--probe vs-combat`, needs `--fx` and `--spawn`): `VsFx`'s combat block
plus, in the same (last, only) scene: 1..=3 `spawn-vehicle` events at frames 0, 720, 1440 (3 s apart;
the first spawns at STAGE, the others in SETTLE once the run-time 3 s gap has passed; the settle waits
for them up to its max; a later spawn with no vehicle back is no skip); `population = "populated"`
allowed (wanted 0 stays); a `c2lite` camera allowed (every key at least 2.5 m from every explosion, fire, shot and
vehicle point and from the walk). New fx fields: `shots`, `shot_every_ms` (>= 250), `shot_from`,
`shot_to` compile to `gunfire` records (SHOOT_SINGLE_BULLET_BETWEEN_COORDS: from, to, damage 0, true,
`weapon` pistol, owner the `nobody` handle (both cells zero, the Director pushes zeros), audible, speed
-1, false) at `start_s + i * shot_every_ms`; origins 8..=40 m from the carrier, targets within 40 m and
4+ m from the walk, every bullet line 3+ m from it; at most 96. `walk_to`, `walk_start_s`,
`walk_every_s` (>= 8) compile to `walk` records (TASK_GO_STRAIGHT_TO_COORD on the player to the point,
speed 1.0, timeout 30 s); 1..=4 points within 20 m of the carrier; every explosion, fire and vehicle
point 8+ m from the walk polyline (carrier, then each point). Both budget `none`, issued at their window
time. Director: a `gunfire` or `walk` record marks the combat scene: an explosion within 6 m of the live
player, or a bullet line within 3 m of it, is skipped (counted), not a stop; the walk undoes the
Director's freeze first (the teardown then has none to undo); one `COMBAT <s> shots= shot_skips= blasts=
blast_skips= cars= cars_alive=` line per window (cars_alive: DOES_ENTITY_EXIST == 1 of the spawned
vehicles); at the teardown every spawned vehicle gets the delete sequence in turn (mission entity, seats
-1..2 empty, DELETE_VEHICLE, the confirmed wait, the DELETE_ENTITY fallback). Host and C policy: up to 3
spawns per plan when there is no seat record (a seated plan keeps one). The analyzer accepts up to 3
`SPAWN_GATE <s>` lines for the spawn scene.
R26 S8 (crowd readback): under `--probe v01`, `vs-drive` and `vs-combat` the compiler appends one
`crowd` record to every probe scene (a carrier, never issued: no cells, at 0/0, every 0; the C
Director and the host refuse a second one in a scene or a timed one with `INTERNAL`). It adds
`crowd_set_new` (CREATE_ITEMSET), `crowd_near` (_GET_ENTITIES_NEAR_POINT: the player's position,
`f32 50 50`, `handle itemset`, type `i32 1 2`), `crowd_size` (GET_ITEMSET_SIZE) and
`crowd_set_free` (DESTROY_ITEMSET); the Director counts the peds and vehicles within 50 m of the
player at 1 Hz in the window (one `CROWD <s>` line per window, see director/README.md). The
`itemset` handle is Director-owned (1 cell) and lives within one step.
R23 find 3 (world restore): any `weather` record also adds `weather_override_clear`
(CLEAR_OVERRIDE_WEATHER), `weather_unfreeze` (_SET_WEATHER_TYPE_FROZEN 0), `wind_reset`
(SET_WIND_SPEED -1), `time_scale_reset` (SET_TIME_SCALE 1) and `clock_unpause`
(PAUSE_CLOCK 0, 0); every probe step but the corpus allows them. They run once at the
teardown of a scene whose weather record was issued (override before the persist release,
the rest after it). LOD lights (DISABLE_LODLIGHTS) have no pinned row and are not restored.
R21 player guard: any `teleport` record also adds `player_dead` (IS_ENTITY_DEAD),
`player_health` (GET_ENTITY_HEALTH) and `player_water` (IS_ENTITY_IN_WATER); every probe
step but the corpus allows them. The Director checks them at each window open and at
1 Hz in the window (with a fall over 20 m) and logs one `PLAYER <s> <u>` per window.
`cam_set_active` (SET_CAM_ACTIVE) and `cam_exists` (DOES_CAM_EXIST) are pinned and
hashed but in no call set. GET_RENDERING_CAM is not in the pinned ViceHook table, so it
has no row (IDLE_CAMERA deferred). `cam_active` is a plan native and a camera consumer (`HANDLE_ORDER`
before `cam_create`). Reference `Manifest::director_call_set`.

The CRC detects corruption only. Contents are bound by the tool's copy-time
hash check and by E1.

## `lbench-manifest-table/1`

UTF-8; one line per executable entry in index order,
`index \t native_id (16 lowercase hex) \t action \t proof \t arg-shape \t returns \n`
(arg shapes comma-joined: `i32 lo hi`, `f32 lo hi`, `bool`, `enum L`,
`model L`, `handle K`, `buffer K`, and since V1-5b.1 `entity K`, `v3 D`, `rad`;
`returns` as for `dn` lines, `none` when a `[[native]]` declares none), then
one line per buffer kind, `buf \t name \t size_bytes \t proof \n`. Disputed
entries are excluded. Then (V1-5b.1, SECV15B1-10) one line per handle kind,
`hnd \t name \t cells \n`; one line per v3 domain,
`v3 \t id \t name \t xlo \t xhi \t ylo \t yhi \t zlo \t zhi \n` (f32 bits, 8
lowercase hex each; V1-8: ids 0 world, 1 rot, 2 vel, 3 rotkey); and `rad \t lo \t hi \n` (f32 bits).
Then (SECV14-2) one line per list value key,
`key \t list \t value \t key (16 lowercase hex) \t proof \n`, and one line
per Director-internal native (every entry, disputed included),
`dn \t index \t native_id \t action \t proof \t arg-shape \t returns \n`
(`returns`: `none`, `i32`, `bool`, `v3`, `handle K` or, since V1-5b.1,
`entity K`; MO-3: `hash`, a 32-bit hash the Director compares with an enum key). `handle K` is allowed only for a 1-cell kind and `entity K` only
for a 2-cell kind.

## Corpus container `.lbcorpus`

`LBCORPUS` (8 bytes), u32 version 1, u8 class (`a`..`d`), 3 zero bytes, u32
count, then per input: u32 length, u16 expected code (the `PLAN_E` value; 0 =
accepted), u16 zero, the input bytes. Files are `corpus-a.lbcorpus` ..
`corpus-d.lbcorpus`. `tests/corpus/corpus.sha256` is the SHA-256 of the four
files concatenated in class order. Seeds: `tests/corpus/seeds`.

## `env-cases`

`tests/corpus/env-cases` (`lbench env-cases/2`, SECV14-14): a `#` header
line, then one case per line, tab separated: name, plan bytes (hex),
`LBENCH_PLAN_SHA256` and `LBENCH_PLAN_NONCE` as the raw env text
(percent-encoded: `0-9a-zA-Z` as is, every other byte `%XX`, NUL included;
`absent` = unset), event exists (0/1), now_ms, build_ts, manifest_hash
(hex), expected code name. Each env value must be exactly 64 (sha) or 32
(nonce) characters of `0-9a-f`; anything else (wrong length, uppercase,
non-hex, oversize over 80 characters, an embedded NUL) is unparseable:
`PLAN_DIGEST` for the sha, `NONCE_MISMATCH` for the nonce (reference
`plan::check_env_raw`). The table also holds the E8 budget boundary cases.

New compile codes (V1-4): `PROBE_STEP_SET`, `PROBE_STEP_UNKNOWN`. (V1-8):
`PATH_BOUNDS`. New plan code (V1-8): `PATH_SHAPE` (16, structural).

## `motion-cases` (V1-8, SECMO-3)

`tests/corpus/motion-cases`: one LF line per vector, `name \t plan hex \t
expected code name`, each the valid `motion-a` plan (`packs/test/motion-a`, FAKE
coordinates, compiled under `VsMotion`) with one targeted change: kinds 3..255,
path-key field rules, non-camera index, unsorted / duplicate / mismatched key
times, header without camera, two headers, header counts (0, 1, over 48, short,
long), knot rules (equal, decreasing, NaN, infinities, negative, subnormal, over
max, min-delta edge +-1 ulp, first not +0.0), rotkey edges, a version-1 plan.
The expected code is the Rust decoder's; the C Director replays the file
(`director/tests/test_main.c`, argv 5). The corpus base plans include the
`motion-a` plan and its two path scenes (`PATH_SHAPE` is a structural code with
its own histogram floor).

## Legacy `lbench` names (2026-12 rename)

The product was renamed `lbench` -> `mbench`. The names below are **format identifiers, not branding**, and stay as
written because they are hashed into packs, plans, the corpus or the pinned Director, or read by pinned scripts:
`lbench-scenepack/1`, `lbench-manifest/1`, `lbench-manifest-table/1`, `lbench-vocab-tags/1`, `lbench-vocab-caps/1`,
`lbench-plan/1,2` (layout name; the bytes use the `LBPLAN` magic), `lbench env-cases/2` and `lbench director-fixtures/1`
(corpus headers), `LBENCH_PLAN_SHA256` / `LBENCH_PLAN_NONCE`, `LB_*`, `LBCORPUS`, `LB1.` / `LB2.`, the `lbench-director.*`
file names, `lbench-vh-*` and `lbench-testcopy-pins/1` / `lbench-sweep-pins/1`. Read "lb" as the legacy prefix.
Documents *written* by the tool (run, score, share, evidence, windows, ...) carry `mbench-*` ids and readers accept both.
