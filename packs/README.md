# Scene packs

Data for `lbench-scenepack/1` (PLAN-V1 V1-5a). Test-only packs live in
`packs/test/`; the controlled vocabularies live in `packs/vocab/`.

| Pack | Positions | Scored |
|---|---|---|
| `quick` | `base-01`, `city-01`, `fx-01`, `base-01` | 4 of 4 |
| `standard` | `base-01`, `fx-01-first`, `city-01`, `city-03`, `wat-01`, `fol-01`, `fx-01`, `ngt-01`, `str-02`, `base-02`, `base-01` | 9 of 11 |

## What the launcher runs (0.1.1)

The release zip ships only the packs listed in `ship-list.txt` (plus `LICENSE`); everything else in this
folder stays in the repository for the command line, tests and older results.

| Choice | Parts, in order | Launches |
|---|---|---|
| Standard (default) | `v02`, `v02-drive`, `v02-explosions` (if Include Explosions) | one (`--probe vs-full`) |
| Extended | `v02`, `v02-drive`, `v02-drive-fast`, `v02-drive-city`, `v02-explosions` (if Include Explosions) | one per part |
| Night | `v02-night-flight`, `v02-night-highway-drive`, `v02-night-city-drive`, `v02-fx-combat-cam` (if Include Explosions) | one per part |
| City skyline | `v02-sky-day-core`, `v02-sky-night-core` | one per part |
| Explosions only | `v02-explosions` | one |

`v02-explosions` 0.1.0 is the 14:00 day twin of `v02-fx-combat-cam` (only the clock pin, id and title differ);
`--probe vs-combat --fx --spawn`. `v02-combat` (the 0.1.0 explosions pack) is no longer started by the launcher.

## Placeholder rule

Every `anchors.toml` and `paths/*.toml` of both packs starts with the exact
line

    # PLACEHOLDER (V1-5a): synthetic numbers, not game locations. V1-5b replaces this file.

The numbers are synthetic, not game locations. While any marker remains the
pack version is `0.x`, and the real manifest and vocabulary refuse the packs
(`PROOF_TOO_LOW` or `CAP_MISSING`): every native is `table_only` and the
`per_frame_tick` cap is `static`. Tests compile the packs with a promoted
manifest and vocabulary only. Shared anchors and path files are identical in
the two packs. Coordinates appear only in `anchors.toml` and `paths/`.

## v0.2 night packs

Five optional night-time (22:00, clear, wanted 0) packs cloned from the
shipped scenes. Four are verbatim clones (anchors, paths and setup; only the
clock pin changes). `v02-night-city-drive` 0.2.0 keeps its anchors, spawn and
timeline but has a reworked 96-point route (20 m spacing, 1.9 km, 17 m/s) with
a smooth lateral pre-compensation through the grade climb so the car stays on
the lane; see its `pack.toml` and `paths/city-downtown.toml`. Each has its own
pack id, version and hash, and none modifies an existing pack.

| Pack | Cloned scene(s) | Probe |
|---|---|---|
| `v02-night-city-drive` | `v02-drive-city` (`drive-city`), route reworked in 0.2.0 | `--probe vs-drive --spawn` |
| `v02-night-highway-drive` | `v02-drive` (`drive`) | `--probe vs-drive --spawn` |
| `v02-night-flight` | `v02` (`sanity-spin`, `flight-hwy`, `flight-city-entry`) | `--probe v01` |
| `v02-night-coast` | `v01` (`town-dolly`, already 22:00) with the `v02` unscored anchor spin | `--probe v01` |
| `v02-night-fx` | `v02-combat` (`combat`, fx opt-in) | `--probe vs-combat --fx --spawn` |

## v0.2 experimental packs (pack-lab)

Experimental pack-only scenes for overnight validation. They are not wired
into the launcher or site. Each is its own pack folder (`v02-exp-*`) with its
own id, version `0.1.0` and hash; anchors and paths are copied verbatim from
the source pack except for the new camera paths (telephoto, slow vista
semi-pan, coast yaw-dolly), and only clock/weather/tags/camera differ. The
existing packs are unchanged.

| Pack | Cloned from | Probe | Changes |
|---|---|---|---|
| `v02-exp-night-city-pan-1` | `v01` `city-traffic` (`pan-city`) | `--probe v01` | 22:00 clear; night tags; populated 1.0 |
| `v02-exp-night-city-pan-3` | `v01` `city-heavy` (`pan-city-r1`) | `--probe v01` | 22:00 clear; night tags; populated 3.0 |
| `v02-exp-day-coast` | `v02-night-coast` `town-dolly` | `--probe v01` | day twin: 12:00 clear; day tags |
| `v02-exp-night-flight-low-square` | `v02` `flight-low-square` | `--probe v01` | 22:00 clear; night tags; populated 1.0 |
| `v02-exp-night-fast-drive` | `v02-drive-fast` | `--probe vs-drive --spawn` | 22:00 clear; night tags; same route |
| `v02-exp-night-fx-close` | `v02-fx-close` | `--probe vs-fx --fx` | 22:00 clear; night tags; fx block unchanged |
| `v02-exp-day-vista-telephoto` | `v01` `vista-static` | `--probe v01` | 12:00 clear; FOV 60 -> 20 -> 60 over 120 s |
| `v02-exp-night-vista-telephoto` | `v01` `vista-static` | `--probe v01` | 22:00 clear; FOV 60 -> 20 -> 60 over 120 s |
| `v02-exp-day-vista-pan` | `v01` `vista-static` | `--probe v01` | 12:00 clear; yaw -60..+60 at 2 deg/s across the window |
| `v02-exp-night-vista-pan` | `v01` `vista-static` | `--probe v01` | 22:00 clear; yaw -60..+60 at 2 deg/s across the window |
| `v02-exp-night-highway-3` | `v02-night-highway-drive` | `--probe vs-drive --spawn` | 22:00 clear; populated 3.0 density slope |
| `v02-exp-night-coast-yaw-dolly` | `v02-night-coast` `town-dolly` | `--probe v01` | 22:00 clear; dolly with +/-25 deg yaw drift |

## v0.2 skyline core and flat explosion packs

Small product-shaped packs built from the R33 slate: each is its own folder
with its own id, version `0.1.0`, CC-BY-4.0 license file and hash; anchors and
copied paths are verbatim from the source packs, and new paths are c2lite only.
Each sky pack opens with the short unscored `sanity-spin` anchor scene (the
compiler requires an anchor scene) followed by its three scored scenes.

| Pack | Scenes (scored) | Probe | Notes |
|---|---|---|---|
| `v02-sky-day-core` | `city-pan-1` (1.0), `city-pan-3` (3.0), `city-telephoto` (1.0, FOV 60->20->60) | `--probe v01` | 14:30 clear, wanted 0; day twin of `v02-sky-night-core`; ~9-10 min |
| `v02-sky-night-core` | `night-pan-1` (1.0), `night-pan-3` (3.0), `night-city-telephoto` (1.0, FOV 60->20->60) | `--probe v01` | 22:00 clear, wanted 0; night city pans + new telephoto path; ~9-10 min |
| `v02-fx-night-combat-nowalk` | `combat` | `--probe vs-combat --fx --spawn` | 22:00; night combat clone with walk fields removed (no pushback); fx opt-in last/separate |
| `v02-fx-combat-nowalk` | `combat` | `--probe vs-combat --fx --spawn` | 14:00 day twin of the no-walk combat pack |
| `v02-fx-combat-cam` | `combat` | `--probe vs-combat --fx --spawn` | 22:00; night combat, no walk, fixed elevated c2lite camera 6 m behind / 7 m up / pitch -13 deg, FOV 60 |
| `v02-fx-night-flat` | `fx-port` | `--probe vs-fx --fx` | 22:00; night clone of the v01-fx wide static camera (14 m up, pitch -12, ring 66-86 m away), 1 fire + 8 blasts; fx opt-in last/separate |

## Decisions

- **D5a-1** `fx-01-first` (first-hit detector) and `base-02` (overhead check)
  join `standard`. `fx-01-first` is position 1, so it precedes every warm fx
  pass; `base-02` sits before the closing anchor. V1-5b may drop either with a
  recorded reason.
- **D5a-2** `city-01` has no spawns: `freeze` is unsupported in v1, spawns are
  capped at 16 per scene and unfrozen spawns add variance. V1-5b may add a
  spawn set after the spawn natives are `in_game` and its A/A variation holds
  the class.
- **D5a-3** Neither fx scene carries a script fire: a `fire` record needs the
  disputed `fire_stop`, so the plan would never arm.
- **D5a-4** `ngt-01` has no light events (`light` is unsupported in v1); it
  measures the world's own night lighting. Its class stays `controlled` until
  V1-5b's variation data says otherwise.
- **D5a-5** No `entities` secondary anywhere (it reads back nearby peds, a
  Director buffer user the V1-4 Director refuses). `ENTITY_BAND` stays a V1-5b
  item.

## V1-5b hand-off

Replace every placeholder `anchors.toml` and `paths/*.toml` with real data,
remove every marker line, correct `region_class`, and set both packs to
`1.0.0` only when no marker remains (the `v1_5a_placeholder_marker_and_version_agree`
gate holds this). Promote natives and list keys to `in_game` only with
evidence from a named launch step, as a reviewed manifest or vocabulary edit.
