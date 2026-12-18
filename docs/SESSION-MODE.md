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

`pack-run.json` fields added without a schema change (older records simply lack them): `codes`, the run's final codes
in order (the `codes:` line, so tools need not parse text; a part carries the codes of its whole launch), and
`engine_exe`, the file name of the program the game ran as (`larp.exe`, or a launcher runtime's engine exe).

Rules (a violation is refused with `SESSION_CHAIN` before any launch; run those packs one launch each):

- every pack is compiled under the same `--probe` step, and the same preset;
- `--fx` applies to the LAST pack only; `--spawn` to the last pack and (OL1) to an earlier drive pack. A pack with
  an fx scene (explosions, combat) or a vehicle spawn must be last: the Director allows those only in the plan's
  highest scene, except (OL1) one seated drive scene, which may come earlier;
- at most one pack with the seated vehicle (a drive) per launch;
- the whole plan must fit the Director's plan file: 128 KiB = 1091 records (was 64 KiB = 545), at most 64 scenes.

Which real packs chain today:

| Combination | Chains? | Why |
|---|---|---|
| camera-path packs under one step (e.g. `test\motion-pan` + `test\motion-dolly` under `vs-motion` or `vs-combat`) | yes | same step, no fx/spawn |
| camera-path pack then `v02-combat` under `vs-combat` (`--fx --spawn`) | yes, if it fits | combat is last; the camera pack must be small |
| `v02` (flights) then `v02-combat` under `vs-combat` (`--fx --spawn`) | yes | 544 + 72 = 616 of the 1091 records a plan holds |
| `v02-drive`, `v02-drive-city`, `v02-drive-fast` with each other | no | each owns the plan's single seated-vehicle scene |
| `v02`, then `v02-drive`, then `v02-combat` under `vs-full` (`--fx --spawn`, also `--quick`) | yes (OL1) | 544 + 55 + 72 = 671 records (quick 583); one reset after the drive |
| `v02`, then `v02-drive`, then `v02-explosions` under `vs-full` (`--fx --spawn`) | yes (OL1, the launcher's Standard) | 544 + 55 + 71 = 670 records; one reset after the drive |
| `v02-sky-day-core` then `v02-sky-night-core` under `vs-full` | yes (416 records) | the launcher still runs City skyline one launch per pack, as the packs were recorded |
| `v02-night-flight`, `v02-night-highway-drive`, `v02-night-city-drive` | no | two drives; the launcher runs Night one launch per pack |
| drive pack + `v02` or `v02-combat` under their own steps | no | the drives need `vs-drive`; flights need `v01`, combat `vs-combat`: use `vs-full` |
| two drives in one launch (e.g. `v02-drive` + `v02-drive-fast`) | no | each owns the plan's one seated-vehicle scene |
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
(about 15 minutes, never shortened: `v02`, `v02-drive` and, when included, `v02-explosions`) this way, and one launch
per part for Extended (about 30 minutes: three drives), Night (about 22 minutes: two night drives) and City skyline
(about 20 minutes). Explosions only (`v02-explosions`, about 5 minutes) is one pack and one launch. Only the optional
unmeasured warm-up launch passes `--quick`.
