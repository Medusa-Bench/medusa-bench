# Method (v0.2, draft)

<!-- SPDX-License-Identifier: CC-BY-4.0 -->

How Medusa Bench measures. This is a draft for score v1. A change that moves any number is a major
version. The program is `mbench` (older logs and files may still say `lbench`; both are read).

Changes since v0.1: Full run 6 results (section 8), the crowd count (section 6), "My settings" runs (section 10),
the `MBENCH SCORE` line (section 7), and share file `mbench-share/4` (section 11).

## 1. What is measured

Frame rate of a game on your PC, in fixed camera scenes. The scene driver (the Director) places the camera
and the game state. PresentMon records frame times. Nothing is measured while the game loads or while a
scene settles.

The measured unit is a scene window: one fixed stretch of time in one scene. Each window gives an average
fps, a minimum, a 1 % low, and a few frame-time facts (longest frame, hitches over 50 ms and 100 ms).

## 2. Rendered versus displayed fps

- **Rendered fps** counts frames the game drew. This is the headline.
- **Displayed fps** counts frames shown on screen. With frame generation on, it is higher.
- Both are reported. Only rendered fps is scored. Without PresentMon the card falls back to the game's
  own meter and says so: that number may include generated frames.

## 3. Frame generation

Frame generation adds frames the game did not render. They make motion look smoother, but they say little
about how fast the PC runs the game. So the score ignores them. They are still shown as the second number,
because they matter to how it feels. Results with frame generation on and off are not comparable.

## 4. Scene packs and hash pinning

A scene pack is a set of data files: scene list, anchors and camera paths. Packs are licensed CC BY 4.0.

- Each pack has an id and a version (for example `v02` 0.2.0).
- The pack is hashed. The card prints the pack hash. Two results compare only with the same hash.
- A changed pack gets a new version and a new hash. Old results are never mixed into the new pack.
- The Director and PresentMon are pinned by hash and checked before every run. A failed check stops
  the run.
- Coordinates live in pack data only. They are never printed in logs, cards or share codes.

Comparison key: preset (console, resolution, upscaler), game build, runtime, pack hash, save completion
bucket. Different keys are not comparable.

## 5. Settle and measure windows

Each scene has two timed parts.

- **Settle:** the Director moves the camera and lets the world stream in. It ends when streaming looks
  ready, but not before a minimum time and not after a maximum time (pack-defined, for example 10 to 45 s).
- **Measure window:** a fixed time (for example 50 s or 60 s). Only frames inside it count.

Windows that overlap a reported scene break (loading, a pause, a teleport) are excluded and counted. The
report states how many were excluded. A scene with no valid window is shown as invalid, not as a number.

## 6. Exclusions and tags

Excluded from the score:

- scenes marked `unscored` (a quick "does it render" check is shown but in no score);
- windows with a scene break;
- runs that fail validation (hash mismatch, adapter mismatch, a crash before any scene finishes).
  Scenes measured before a crash are kept, and the run is marked partial or invalid.

Tags are labels on a scene or window. They explain a number. They do not change it.

| Tag | Meaning |
|---|---|
| capped | The scene's rendered fps (median over its windows) is within 5 % of a common frame cap (30, 60, 90, 120, 144, 165 or 240 fps). It may measure the cap, not the GPU. The label is a guess from the number; no cap is read from the game. |
| GPU-bound | At least 95 % of the frame time was GPU busy time, for a share of frames. Shown as a percent. |
| hitches | Count of frames over 50 ms and over 100 ms in the window. |
| crowd ("Busy") | The Director counts people and vehicles within 50 m of the player in each window (`CROWD` line). The card shows the scene's median counts as "Busy: N peds, M vehicles" (the largest seen is kept too). It is shown for information only: there is no threshold, and it is absent when no window carried a readback. |
| unscouted | The scene spot is not yet approved by hand. Check the screenshots. |
| noise (tight, ok, noisy) | How much repeat runs of this scene differ (see section 8). |

## 7. Score

- Per scene: average rendered fps over the valid windows.
- Overall: the geometric mean over the scored scenes.
- The score card number is `mean fps x 100 / 60`. **100 means 60 fps in every scored scene.**
- The geometric mean is used so one very fast scene cannot hide a slow one.
- The run prints one line, `MBENCH SCORE <n>` (older logs: `LBENCH SCORE`; readers accept both). A run with no
  valid window prints `none` and the reason (for example `NO_VALID_WINDOWS`) instead of a number.

## 8. Repeatability (2026-12-14)

From six back-to-back runs on one machine (Windows 11, RX 9070, game build 1.0.2.1, larp runtime,
frame generation on, so these are meter output fps). Spread is the coefficient of variation (CV) of each
run's median fps. Verdict: tight up to 2 %, ok up to 5 %, noisy above. Only runs with the same hash,
build and preset are grouped.

| Pack | Scene | Runs | Median fps | Range | CV | Verdict |
|---|---|---|---|---|---|---|
| v02 flights | 0 | 6 | 41.0 | 40.6 - 41.1 | 0.43 % | tight |
| v02 flights | 1 | 6 | 37.2 | 36.7 - 38.0 | 1.27 % | tight |
| v02 flights | 2 | 6 | 29.2 | 28.9 - 29.4 | 0.73 % | tight |
| v02 flights | 3 | 6 | 40.2 | 39.4 - 40.5 | 1.01 % | tight |
| v02-drive | 0 | 6 | 43.3 | 42.0 - 44.4 | 1.94 % | tight (just) |
| v02-drive-city | 0 | 3 | 32.1 | 31.5 - 33.3 | 2.84 % | ok |
| v02-drive-fast | 0 | 4 | 41.8 | 41.4 - 43.0 | 1.75 % | tight |
| v02-combat | 0 | 1 each | - | - | n/a | cannot say |

### Full run 6 (2026-12-14)

One recorded full session on the same machine, game build and preset as above: flights, then three drives,
then combat, one launch per part, with PresentMon. Part scores (`MBENCH SCORE`, 100 = 60 fps):

| Pack part | Score | Earlier sessions that day |
|---|---|---|
| flights (v02) | 59.2 | 58.8 |
| drive | 72.3 | 70.0, 74.0 |
| drive-city | 52.5 | 53.5, 55.5 |
| drive-fast | 69.6 | 69.0, 71.7 |
| combat | 56.3 | none (no valid window) twice |

Reading: all parts were valid. Combat is the first valid busy-street combat run, but it is one run at this
spot, so it has no repeatability number yet. Drive-city is the busiest and lowest scoring part. Scores are for
this machine only.

Caveats:

- One machine, one day. All runs were back to back, so a cold machine is not covered.
- Meter fps, not rendered fps (one run had no PresentMon capture). Frame generation was on.
- Drive-city has three runs that fall in order (33.3, 32.1, 31.5). Three points cannot tell drift from chance.
- Combat changed location between runs, so there is no repeatability number yet.
- In practice: on flights, a 2 % difference is a real signal. On driving, treat a change under about 3 % as
  unproven.

## 9. Known limits

- One machine, one GPU, one game build, one runtime profile so far.
- Repeatability is measured on moving scenes only, with few runs per pack.
- Some flight spots are still `unscouted`.
- Streaming, traffic and crowds are live. They add noise that no setting removes.
- The method needs PresentMon for rendered fps. Without it the headline is weaker.
- Scene packs are real locations. Other game builds may move or break them, so packs are pinned to a build.
- No second implementation of the score exists yet, and nobody outside the project has reviewed this method.

## 10. My settings (personal runs)

`--my-settings` runs the pack at the settings the player already has: nothing is changed in the settings
file and no preset backup is made. The run is tagged personal. The record keeps the detected settings, the
preset shows as `my-settings`, the card says so, and the share file sets `personal = true`. A personal run
is never compared with a fixed-preset run and never enters a leaderboard group. Saves are still backed up and
restored.

## 11. Share file (`mbench-share/4`)

The share file is a small JSON file made on the player's PC. By default nothing leaves the PC. Version 4 is what
is written; it is version 3 plus one top-level key `session`: null for a run that is not part of a benchmark (a
plain command-line run), else `{"id", "test", "explosions", "part", "of"}`, where `id` is a random 32-character
lowercase hex id shared by every part of one benchmark, `test` is `standard`, `extended`, `night`, `skyline`,
`explosions` or `custom`, `explosions` says whether the benchmark included its explosions part, and
`1 <= part <= of <= 8` is the part's place. The site shows the parts of one benchmark as one result. Version 3
adds frame-time bands, a minimum-frame fps, over-threshold frame shares and a 1 s low per scene
(`p50_ms`, `p90_ms`, `p95_ms`, `p999_ms`, `min_frame_fps`, `pct_gt_33ms`, `pct_gt_50ms`, `low_1s_fps`, `still`,
`motion`, `warnings`, `vram_headroom`, `frame_gen_ratio`) and `frame_gen_ratio`, `vram_headroom`, `light_deltas`
on the result. Version 2 adds, per scene, `gpu_bound_pct` (share of frames that were GPU bound) and `crowd`
(median and largest people and vehicle counts near the player), and an explicit `personal` flag. Version 1 files
are still read. The file never holds paths, user names, coordinates or save contents. The site validator and the
viewer accept every version.

`validity.valid` and `validity.codes` come from the card's one verdict (`Card::verdict`, also used by the results
page and the launcher's Upload button): valid means a score, not partial, no crash, and no exclusion code on a
scored scene or on the whole run. Exclusions of unscored or stress scenes (for example `DIRECTOR_BUDGET` on the
"does it render" scene) are not listed and never make a file invalid; a scored scene that loses its window makes
the part partial.
