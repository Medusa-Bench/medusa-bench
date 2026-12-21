<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Session mode and overlay capture (T5, T6)

## Session mode: several packs, one game launch

```
mbench pack run --session v02-combat-prep v02-combat --probe vs-combat --fx --spawn --max-launches 1 --max-wall-minutes 40
```

`--session <PACK> <PACK> ...` (2 to 8 packs, folders or bare names looked up in the repo's `packs\`) joins the packs'
compiled scenes into ONE Director plan: one game start, the Director teleports and resets between scenes exactly as
it already does inside a pack. Afterwards the launch folder is cut into one run folder per pack
(`director-<ms>-p1`, `-p2`, ...), each with its own `pack-run.json`: the pack's own id and pack hash, scenes
renumbered from 0, its own validity and score. The comparability key of every part is the one a single-pack
launch gives. The launch folder keeps the raw logs and a `session.json`; it has no `pack-run.json`, so it is not
scored. `pack run` prints one card per part, each headed `=== PART i of N: <pack> (this part only) ===`, then a
`=== COMBINED: all N parts (...) ===` block (geometric means over every scored scene of every part, the longest frame
of all; not shown when the parts differ in run length, preset, score basis or settings mode).

Since 0.1.4 one launch is one benchmark: `session.json` and every part's `session-part.json` carry the same random
`session_id` (32 lowercase hex), the `test` word and `explosions` (whether the explosions part is included); each
part's share file (`mbench-share/4`) names them with its place, so the website shows the parts as one result. The
launcher passes `--bench <standard|extended|night|skyline|explosions> [--bench-explosions] --bench-id <id>`; a
`--session` launch without `--bench` is a `custom` benchmark with a new id. A benchmark run one launch per part (the
`SESSION_CHAIN` fallback) passes the same id and `--bench-part <n> --bench-of <m>` to each launch, and each run
folder gets a `session-part.json` without a launch folder; so does a one-part benchmark (Explosions only). A plain
launch without `--bench` has no benchmark.

`pack-run.json` fields added without a schema change (older records simply lack them): `codes`, the run's final codes
in order (the `codes:` line, so tools need not parse text; since 0.1.3 a part carries the launch-wide codes and only the scene codes of its own scenes, from its sliced
director log; the full list stays in the launch folder's run log), and
`engine_exe`, the file name of the program the game ran as (`larp.exe`, or a launcher runtime's engine exe).

Rules (a violation is refused with `SESSION_CHAIN` before any launch; run those packs one launch each):

- every pack is compiled under the same `--probe` step, and the same preset;
- `--fx` applies to the LAST pack only; `--spawn` to the last pack and (OL1) to every earlier drive pack. A pack with
  an fx scene (explosions, combat) or a vehicle spawn must be last: the Director allows those only in the plan's
  highest scene, except (OL1, OL2) the seated drive scenes, which may come earlier (each with exactly one seat
  record and exactly one vehicle spawn, both in that scene);
- (OL2) at most 4 packs with the seated vehicle (drives) per launch: the plan's seat cap (`MAX_SEATS` in
  `mbench-pack` `plan.rs`, `LB_PLAN_MAX_SEATS` in the Director's generated header; the host policy, the Director's
  arm-time policy and its run-time seat count all refuse a fifth); at most 96 route points per seated scene;
- the whole plan must fit the Director's plan file: 128 KiB = 1091 records (was 64 KiB = 545), at most 64 scenes.

A launch that is refused for any of these reasons (`SESSION_CHAIN`, always before any nonce, arm event, plan write or
game start; a part that does not compile under the shared step, or a chained plan the host's copy of the Director
policy refuses, is `SESSION_CHAIN` too) makes the launcher run the same parts one launch each and say so ("These parts
cannot share one launch here. Starting them one by one...").

Which real packs chain today:

| Combination | Chains? | Why |
|---|---|---|
| camera-path packs under one step (e.g. `test\motion-pan` + `test\motion-dolly` under `vs-motion` or `vs-combat`) | yes | same step, no fx/spawn |
| camera-path pack then `v02-combat` under `vs-combat` (`--fx --spawn`) | yes, if it fits | combat is last; the camera pack must be small |
| `v02` (flights) then `v02-combat` under `vs-combat` (`--fx --spawn`) | yes | 544 + 72 = 616 of the 1091 records a plan holds |
| `v02-drive`, `v02-drive-fast`, `v02-drive-city` with each other (`vs-drive` or `vs-full`) | yes (OL2) | up to 4 seated scenes; a reset after each that is not last |
| `v02`, then `v02-drive`, then `v02-combat` under `vs-full` (`--fx --spawn`, also `--quick`) | yes (OL1) | 544 + 55 + 72 = 671 records (quick 583); one reset after the drive |
| `v02`, then `v02-drive`, then `v02-explosions` under `vs-full` (`--fx --spawn`) | yes (OL1, the launcher's Standard) | 544 + 55 + 71 = 670 records; one reset after the drive |
| `v02`, `v02-drive`, `v02-drive-fast`, `v02-drive-city`, then `v02-explosions` under `vs-full` (`--fx --spawn`) | yes (OL2, the launcher's Extended) | 544 + 55 + 89 + 105 + 71 = 864 of 1091 records (103,808 of 131,072 bytes), 8 scenes; resets after each of the three drives; without explosions 793 |
| `v02-night-flight`, `v02-night-highway-drive`, `v02-night-city-drive`, then `v02-fx-combat-cam` under `vs-full` (`--fx --spawn`) | yes (OL2, the launcher's Night) | 456 + 55 + 108 + 71 = 690 records, 6 scenes; resets after both drives; without explosions 619 |
| `v02-sky-day-core` then `v02-sky-night-core` under `v01` (or `vs-full`, the same records) | yes (OL2, the launcher's City skyline) | 416 records; no drive, no fx, no reset |
| five drives in one launch | no | over the 4 seated-vehicle scenes a plan allows |
| drive pack + `v02` or `v02-combat` under their own steps | no | the drives need `vs-drive`; flights need `v01`, combat `vs-combat`: use `vs-full` |
| `v02-combat` before another pack | no | the fx scene must be last |

`v02` + `v02-combat` in one launch (`mbench pack run --session v02 v02-combat --probe vs-combat --fx --spawn`) became
possible when the plan cap was raised from 64 KiB to 128 KiB on both sides (the C `LB_PLAN_MAX_FILE` / `LB_PLAN_MAX_RECORDS`
in the generated header and `mbench-pack` `plan::MAX_FILE`), with a rebuilt and re-pinned Director. The Director's plan
buffer and its per-record arrays are static (never on the stack); every length/count check is unchanged.

## Overlay in recordings

The progress strip is its own topmost window of the launcher, so a game-window capture (OBS game capture and most
recorders) does not contain it. The launcher now logs every change of the strip to
`%LOCALAPPDATA%\mbench\overlay\overlay-<ms>.jsonl` (UTC ms, the strip's text, percent; one file per launcher
session, the newest 20 kept). After recording:

```
mbench overlay-burn <recording.mp4> [--timeline <overlay-ms.jsonl>] [--out <file>] [--shift <s>] [--video-start-ms <ms>]
```

draws the strip into the video (ffmpeg on PATH, built with libass: ASS subtitles through the `ass` filter, video
re-encoded x264 crf 18, audio copied). The recording's start is its file time minus its length; `--shift` or
`--video-start-ms` fix a clock offset. A display capture (OBS display capture, ffmpeg gdigrab) of the screen sees
the live strip too and does not need the burn step.

## One launch: flights, drive, combat (OL1)

```
mbench pack run --session v02 v02-drive v02-combat --probe vs-full --fx --spawn --max-launches 1 --max-wall-minutes 90 [--quick]
```

`vs-full` is the union of the `v01`, `vs-drive` and `vs-combat` sets (plan natives and Director natives). Each pack
compiles under it to exactly the records and pack hash of its own step (tested), so every per-action guard (player
entity only, cell domains and bounds, budgets) is unchanged and the comparability key of each part is the one a
separate launch gives. The Director lets the one seated scene (the drive) sit before the last scene. Between the
drive and combat the Director resets: the drive scene's own teardown (vehicle stopped and frozen, the player out
through the normal exit or the unseat, the vehicle deleted and confirmed gone, the wanted cap, density cap and
weather restored, invincibility undone; a leftover vehicle or a failed unseat ends the launch, as before), then the
combat scene logs `SCENE <s> RESET`, pins its own clock and weather, streams and settles as every scene does, and its
window waits until the player's z speed stays under 0.2 m/s for 1 s (at most 10 s). Fires and explosions only
exist in the last scene; per-plan budgets are never reset. Since 0.1.1 the launcher runs the Standard benchmark
(about 12 minutes, never shortened: `v02`, `v02-drive` and, when included, `v02-explosions`) this way. Only the
optional unmeasured warm-up launch passes `--quick`.

## Every launcher test in one launch: several drives (OL2)

Since 0.1.2 every launcher test is ONE game launch (`--max-launches 1`):

```
Standard      mbench pack run --session v02 v02-drive [v02-explosions] --probe vs-full --max-launches 1 --max-wall-minutes 60|90 [--presentmon] [--fx] --spawn
Extended      mbench pack run --session v02 v02-drive v02-drive-fast v02-drive-city [v02-explosions] --probe vs-full --max-launches 1 --max-wall-minutes 120|150 [--presentmon] [--fx] --spawn
Night         mbench pack run --session v02-night-flight v02-night-highway-drive v02-night-city-drive [v02-fx-combat-cam] --probe vs-full --max-launches 1 --max-wall-minutes 90|120 [--presentmon] [--fx] --spawn
City skyline  mbench pack run --session v02-sky-day-core v02-sky-night-core --probe v01 --max-launches 1 --max-wall-minutes 60 [--presentmon]
```

(the launcher passes full pack folders, the setup flags, `--overlay`, the benchmark flags below and, for a runner,
`--runtime`). A session whose
parts all share one probe step runs under that step (City skyline: `v01`, so its plan can hold no spawn or fx native);
otherwise under `vs-full`. Explosions only stays one pack, one launch.

The plan may now hold up to 4 seated-vehicle scenes (OL2). Each gets exactly the teardown and reset the single drive
of OL1 gets: the vehicle stopped and frozen, the player out (normal exit, else the bounded unseat and its fallback),
the vehicle deleted and confirmed gone, the wanted cap, density cap and world restored, invincibility undone; then the
next scene (a drive or the explosions scene) logs `SCENE <s> RESET`, pins its own clock and weather and waits for the
player's z settle (at most 10 s from SETTLE start; every shipped drive and explosions scene has a settle minimum of
10 s, so this wait cannot move its window). A failed seat, a failed unseat or a vehicle left over still ends the whole
launch after that scene's teardown, as before; the parts after it then have no result (run that test again). The
explosions scene stays the plan's last scene. Bound checks (each refuses with `SPAWN_SCENE`, the plan never arms):
at most `LB_PLAN_MAX_SEATS` (4) seat records, never two in one scene, exactly one vehicle spawn in each seat scene,
spawns elsewhere only in the highest scene (at most 3 there), route points only in a seat scene and at most 96 per seat
scene (the Director's per-scene route table; was per plan when a plan held one seat). The Director also counts the
seats it issues and stops with `INTERNAL` (the scene's vehicle deleted) before a fifth. Per-plan budgets (spawns,
fires, explosions) are unchanged and never reset.

