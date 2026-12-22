# Synthetic test packs

Test data only (PLAN-V1 V1-3). Every anchor and path point here is a FAKE
number, not a game location. `probe-a` is compiled with the real manifest
under the host probe mode (it feeds the mutation corpus); `basic` is
compiled with a test copy of the manifest whose entries are promoted to
`in_game` inside the tests only.

`motion-a` (V1-8, MO-1a) is compiled with the real manifest under the
`VsMotion` probe step: a static anchor scene, a linear yaw pan and a
centripetal dolly with `focus = "camera"`. It feeds the `lbench-plan/2`
corpus, the `motion-cases` vectors and the Director motion fixtures. Its
numbers are FAKE too.

`vs-base`, `motion-pan`, `motion-dolly` and `motion-flight` hold REAL
coordinates (from `research/R15/anchors-candidates.toml` only) in their
`anchors.toml` and `paths/` files; never log, print or copy them anywhere
else (E5, SECMO-16; `gates.rs` `mo1c_secmo16_no_real_coordinates_outside_packs`
scans the repo outside `packs/`). The motion packs (V1-8 MO-1c, launches
L-M1..L-M3) compile under `--probe vs-motion` only: `motion-pan` (R15
base-01 rank 1, linear yaw ping-pong over the candidate's 100-degree pan,
1.6 deg/s), `motion-dolly` (R15 ngt-01 rank 1, the 225 m scouted straight at
1.8 m/s, centripetal, focus on the camera) and `motion-flight` (R15 str-02
rank 1 waypoints stretched to about 24 m/s at street level, centripetal,
focus on the camera; provisional until a scouting launch). Each runs its
one scene twice; every path covers the 60 s settle and the 60 s window.

`world-a` (MO-3) is compiled with the real manifest under the `VsWorld` probe
step (and `V01`): an unclassed static anchor scene, a `sterile` scene (the six
density multipliers at 0 every tick, `CLEAR_AREA` at STAGE, the default
12:00 clock) and a `populated` scene at level 3.0 (peds and vehicles at 3.0
every tick, the density cap once). It feeds the MO-3 decoder vectors
(`v15b1-cases`, `mo3-*`) and the Director world fixtures. Its numbers are
FAKE.

`fx-a` (MO-4) compiles only under `--probe vs-fx` with `--fx` (host
`FxMode::On`): [anchor, anchor, fx], the fx scene sterile with one fire at
3 s and eight explosions 5 s apart at three named fx anchors (tags
grenade/car/bullet). It feeds the `mo4-*` decoder vectors and the Director
fx fixtures. Its numbers are FAKE.

`spawn-a` (R20 S3a) compiles only under `--probe vs-spawn` with `--spawn` (host
`SpawnMode::On`): [anchor, anchor, spawn], the spawn scene sterile with one
`spawn-vehicle` event of the proven model key `sedan-a` at the anchor `car-p1`,
12 m from the scene anchor. It feeds the Director spawn fixtures (stop paths,
delete sequence, leftover, caps). Its numbers are FAKE.

`seat-a` (R21 S4a) compiles only under `--probe vs-seat` with `--spawn`: `spawn-a`
plus `vehicle = { mode = "seat" }` in the spawn scene and `wanted_max = 0`. The
Director seats the player in the driver seat 2 s or more after the spawn, holds,
and in teardown unseats (positive on-foot check) before the delete. It feeds the
Director seat fixtures (`seat-veh*`). Its numbers are FAKE.

`drive-syn` and `probe-syn` (R21 S4b/S6) compile only under `--probe vs-drive` with
`--spawn`: `seat-a` with a route and `vehicle = { mode = "drive" }` (a loop route and an
out-and-back fallback) or `mode = "probe"` (two open routes probed in order). They feed
the Director drive fixtures (`drive-veh*`, `probe-veh-scene`). Their numbers are FAKE.

`drive-a` (R21 S4b, P-D3) is the in-game drive-control probe: the player drives a
spawned sedan 600 m along a highway and back with no traffic (sterile). Its road points
come from the VIrage fast-drive recording (MIT) and are UNSCOUTED until approved with
screenshots; `str-02-r1` and `base-01-r1` are the v01 anchors.

`city-probe` (R21 S6) is the in-game city-route probe, one run per save completion bucket
(<30, 30-70, 100): from a start on the recorded road before the city, the Director drives
`city-in` (into the city core) and then `coast-back` (away from it) once each and logs one
`ROUTE <s> <k> <code>` per candidate; lbench writes `routes.json` (codes, bucket, route
hashes). Its start, spawn and road points are UNSCOUTED (VIrage fast-drive recording, MIT).

Third-party positions in the packs here (details in `THIRD-PARTY-LICENSES.md`, section 2): `drive-a`,
`city-probe`, `motion-dolly` and `motion-flight` use VIrage (MIT, Copyright (c) 2026 The VIrage Team);
`base-01-r1` in `drive-a`, `city-probe`, `motion-pan` and `vs-base` is from VISE (MIT, Copyright (c) 2026
letilav0). The numbers in the other packs are made up.
