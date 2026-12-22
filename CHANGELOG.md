# Changelog

Changes to Medusa Bench. The program is `mbench`; older logs, files and identifiers may
still say `lbench` and are still read. Format follows Keep a Changelog; versions follow SemVer. A change
that moves a score is a major version.

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

## 0.1.7

Build tag `v0.1.7`, binary version `0.1.7`. Nothing is uploaded by default. Changes since 0.1.6.
Credits and licence texts only: the program, the scenes and the scores are the same as in 0.1.6.

Fixed

- Licence notices for scene pack positions. Releases 0.1.0 to 0.1.6 did not carry the copyright and permission
  notices of VIrage and VISE (both MIT), whose positions most packs use, and the `license` file of several packs,
  `v02` among them, wrongly said that no third-party data was used. The pack `license` files,
  `THIRD-PARTY-LICENSES.md` and `licenses\` now name every source and hold the licence texts. No scene changed and
  pack hashes are the same.

## 0.1.6

Build tag `v0.1.6`, binary version `0.1.6`. Nothing is uploaded by default. Changes since 0.1.5.

Changed

- Uploads are shown in the launcher. After an upload each part's run folder keeps a small
  `upload-link.json` (the result id and its address, never the delete key). The Results page shows
  "On medusabench.com" with Open, or "Incomplete on medusabench.com: 1 of 3 parts" in the warning colour
  with Upload the rest; History has a Website column with the same two states.
- Remove from medusabench.com: on a result that is on the site the launcher asks in its own window
  ("Remove this benchmark from medusabench.com? Its page and its place on the boards go away. This cannot
  be undone.", Remove / Keep) and then removes it with the delete key saved on this PC when it was
  uploaded. It says plainly what happened: removed, could not reach the site, or the delete key is missing
  on this PC. When the site has no result for the saved key (removed already, or the key does not match)
  it says so in the warning colour with "Open its page" to check. Remove sends the ids that were on the site
  when the question was asked; if a part's link changed since (for example by a new upload), it sends
  nothing and closes the question. Remove is not offered while an upload is sending or another remove
  runs; closing the launcher during a remove lets it finish (at most 2 minutes), and the update restart
  waits for it.
- The online helper has a new command, `mbench-fetch delete --id <id>` (1 to 6 ids), with the same
  hardening as upload: the saved key file is read only from the protected key folder, redirects are never
  followed, the answer is capped and checked, nothing is retried, and the key is never printed. Its lines
  and codes are in `docs/SITE-API.md`.
- History: the Settings column shows the runtime under the settings and gets the width it needs; Status
  and Website are only as wide as their labels, and a long test name wraps onto two lines.
- A refusal during the upload names its part ("Part 2: ...") whenever the site was already sending parts.
  A lost connection says which parts were not sent: "Part 2 was not sent: no connection to medusabench.com.
  Check your internet connection, then press Upload the rest."

Fixed

- Closing the launcher no longer leaves an application crash record in the Windows event log (event 1000,
  KERNELBASE.dll, exception 0x87a). After a run, or when the window closed itself (after a run or an
  upload, or for an update), drawing objects were released while the process was already ending, which
  the graphics system refuses. They are now released before the launcher exits.
- A test of `mbench pm verify-exe` (it writes nothing) could fail when other tests ran at the same time.

Known limits

- Uploads made before 0.1.6 have no link file, so the launcher does not show them and has no Remove
  button for them. Their delete keys are still on this PC: `mbench-fetch delete --id <id>` (the id is the
  end of the result's address) removes one.
- If the launcher is closed during an upload, it waits up to 2 minutes for the helper; parts that finish
  after that are on the site but not marked in the launcher.
- The remove request was tried on medusabench.com with a made-up result id (the site answered as
  expected: no such result). Removing a real result has not been tried yet.

## 0.1.5

Build tag `v0.1.5`, binary version `0.1.5`. Nothing is uploaded by default. Changes since 0.1.4.

Changed

- One benchmark is one result. A test started in the launcher (Standard, Extended, Night, City skyline or
  Explosions only) gets a random benchmark id; it is kept beside the results (`session.json` and each part's
  `session-part.json`, new keys `session_id`, `test`, `explosions`) and passed to the tool as
  `mbench pack run --bench <test> [--bench-explosions] --bench-id <id> [--bench-part <n> --bench-of <m>]`.
- Share files are now `mbench-share/4`: `/3` plus one top-level key `session`, either null (a plain
  command-line run) or `{"id", "test", "explosions", "part", "of"}` so the website can show the parts of one
  benchmark as one result. The id is random and says nothing about the PC, the folders or the time. `/3`,
  `/2` and `/1` files are still read.
- A benchmark saved before 0.1.4 gets its id the first time one of its parts is shared, once for all its
  parts (recorded in its `session.json`); a part's older share file is rebuilt once with the same
  submission id.
- Upload wording: the consent, progress and finish lines count one benchmark, for example "1 benchmark
  (4 parts)", instead of counting each part as a result. After the upload the window shows one result link.
- Workspace version 0.1.5 (default build tag `v0.1.5-rc1`), so a development build no longer stamps 0.1.4
  on what it uploads.
- The online helper prints one refusal code per reason the site gives for a part that cannot join its
  benchmark (`UPLOAD_CONFLICT_TEST`, `_PART_COUNT`, `_PACK`, `_PART`, `_SETUP`, `_FULL`, `_EXPIRED`, and
  `UPLOAD_CONFLICT` for a reason it does not know) instead of `UPLOAD_REJECTED`. The launcher still never
  shows the helper's words; it shows its own sentence per code. Older helpers keep working.
- Standard takes about 12 minutes with explosions (11 without), measured on a live run; it showed
  Extended's 15/13.
- Memory has one rounding rule everywhere (the share file's size bucket): the System page, the peak memory
  line and the card no longer show 31 GB and 32 GB for the same PC.
- History shows a benchmark of several parts with its combined score, FPS and 1% low (as the Results page
  does) instead of "3 parts", and the date column fits "yyyy-mm-dd hh:mm".
- Plain words on the details page: "6 frames over 50 ms in 2 measured stretches" (it said "in 1 windows"),
  and the scene cards say "0.4 stutters/min" instead of a bare "0.4/min".

Fixed

- Uploading a benchmark of several parts no longer ends with "The online helper sent an answer this launcher
  does not understand": the window now expects one result line per part sent.
- A refused part now shows why ("The parts were measured with different settings or on different hardware,
  so the site will not join them into one benchmark."), not only "medusabench.com refused this result".
- A benchmark that is only partly on the site (a refused part, a delete key not saved, a lost connection
  after the first part) is shown as such, in the warning colour: "1 of 3 parts is on medusabench.com. Parts
  2 and 3 were not sent, so the site shows this benchmark as incomplete and does not rank it." It never says
  "Uploading" after the helper stopped, and an "Upload the rest" button sends the benchmark again (parts
  already on the site are not stored twice). The retry button used to be hidden in exactly this case.
- VODKA results had no CPU, memory or Windows build in the share file (its game log has no hardware banner).
  The run record now keeps the tool's own reading of the PC at run time, with the same filters and the same
  memory bucket, and fills what the banner lacks.
- The overall percent no longer freezes while a scene is measured (the game holds its log lines during the
  measuring window); an Explosions only run sat at 44 % until the game closed.
- The time left and the percent are worked out from the known length of each stage of the benchmark (the
  game start, then each scene's load, settle, measured stretch and the car put away), counted to the end of
  the whole benchmark, every launch included. Before, every scene was given the length of the short first
  scene: the percent ran ahead (68 % after 4 minutes of 12), a scene sat at 99 % for its whole measured
  stretch, and the time left jumped about and read under 3 minutes with 8 still to go. "Left", the footer
  and the HUD strip now show the same time. The running heading numbers the scenes across the whole launch
  (Scene 2/6), as the HUD does, and the run's messages say "measured stretch" instead of "window".
- The HUD follows the real game window when a runtime hides its splash window instead of closing it: a held
  window must stay visible, and the windows of the game program are ranked again every 2 seconds (the job
  and exact-program rules are unchanged).
- A graphics card that Windows lists twice is shown once on the System page, without a false "2 graphics
  cards found".
- First start and attach name Remote Desktop with its own sentence (they said "The screen is off").
- The frame-time chart's p99 line is drawn dashed, as its note says; the "Part x/y" label reads the
  benchmark fixed at Start on every path; Save share file and Save picture wait while an upload runs; the
  missing-helper sentence no longer gives PresentMon advice.

Known limits

- During a slow game start (more than about 2 minutes to the first scene) the time left holds still
  instead of counting down and the percent runs ahead; both are right again from the first scene on. The
  console view (`mbench watch`) still uses the older percent.
- Old runs of 0.1.0 that used the older explosions pack (`v02-combat`), or any quick part, share as one
  `custom` benchmark: the site shows them together but never ranks them on a test board.

## 0.1.4

Build tag `v0.1.4`, binary version `0.1.4`. Nothing is uploaded by default. Changes since 0.1.3.

Fixed

- The HUD over the game was never shown when the chosen runtime's game program is not the benchmark
  copy's `bin\larp.exe` (for example VODKA). The launcher now follows the window of the program it
  started. The rule is unchanged: the process must belong to the run and have that exact program path.

## 0.1.3

Build tag `v0.1.3`, binary version `0.1.3`. Nothing is uploaded by default. Changes since 0.1.2.

Changed

- Time estimates follow the live runs: Extended about 15 minutes with explosions (13 without, was 20/18),
  Night about 12 (10 without, was 15/13), City skyline about 17 (was 18); Standard stays 15/13.
- The times shown come from live runs of 0.1.2 (Extended about 15 minutes, Night about 12, City skyline
  about 17).
- The upload consent now says exactly what is sent: one result file per part, counted and named ("3 result
  files, one per part of this run (Flights, Driving, Explosions)"), instead of "this result file only".
- Details, Render config: plain words. "Render resolution" shows the output size with "render size not
  reported" when the render size is unknown (was `- > 2560x1440`); "Frame generation" reads "Off" (was
  `off, xess`) or "On (2x, XeFG)".
- Scenes are named by their plain labels everywhere:
  - the stutter chart uses the part's own scene labels; the unscored check scene is "Check" (was "Scene 1"
    next to "Flight 1");
  - summary notes about a left-out scene use the same plain sentence as "Notes from the run" and call the
    check scene "Check scene" (was "Scene 1 (sanity spin): director budget");
  - the running screen says for example "Scene 1/1 Close explosions" (was "Scene 1/1 combat");
  - results notes say for example "Scene 2 (Flight 1)" and "VRAM drop in check scene" (was "Scene 2 (flight
    hwy)").
- "Include Explosions" is shown unticked and disabled for City skyline, which has no explosions part, in the
  same place (no layout jump).

Fixed

- "Approve in browser" opens the approval page in the default browser again; it used to open the Documents
  folder because the address was handed to `explorer.exe`, which splits it at `=`. Every web link of the
  launcher now goes through the shell's "open" verb on a checked address of the project's own hosts.
- The Save-as dialog fills "Save as type" (Medusa Bench share file (*.lbshare) or PNG picture (*.png), the
  kind being saved) and keeps the default extension.
- Cancel in the Save-as dialog after an earlier save keeps that file listed as "Saved earlier: <path>" with
  the line "Save cancelled. Nothing new was saved."; a cancel with no earlier save still changes nothing.
- The running screen's "Run:" shows the test name for every test (Night and City skyline showed their first
  part, "Night flights" or "Skyline day").
- The running heading starts with "Starting the game" for every test (City skyline read "Starting:" while no
  progress line had arrived yet).
- The overlay and the running screen show a time left from the start of a run, from the test's planned
  length, until progress gives a measured rate (it read "ETA --" for the whole first scene).
- In a one-launch run each part's `pack-run.json` keeps the launch-wide codes but only the scene codes of its
  own scenes (`DIRECTOR_STALL` was on all five Extended parts); the launch folder's run log keeps the full
  list. "Notes from the run" of a part reads its own list. Validity is unchanged (the verdict still comes
  from the score).
- The launcher's open-folder buttons (for example "Open run data folder") also open a folder whose path holds
  `,` or `=`: the path now goes to Explorer in quotes, so Explorer no longer splits it there.

## 0.1.2

Build tag `v0.1.2`, binary version `0.1.2`. Nothing is uploaded by default. Changes since 0.1.1.

Added

- **One-click self-update.** The launcher checks for a new version at start and every six hours while
  it stays open (never during a benchmark run; `MBENCH_NO_UPDATE_CHECK=1` turns the checks off). A notice
  at the bottom left of the window, beside the version, says "Update X.Y.Z available" with an **Update
  now** button; the launcher downloads and checks the update, closes, swaps in the new version and opens
  again. The notice also shows downloading, ready to restart, failed (with the next step) and installed.
  Results, settings and the benchmark copy are never touched; the previous version is kept one step back
  in `.update\previous` inside the program folder. Without write access to the program folder the notice
  offers the releases page; nothing asks for administrator rights.
- An interrupted update is recovered in every state, and the launcher file is never missing during an
  update.
- An install on a network share is not updated in place; the notice offers the manual update instead.
- Signed update information: `update.json` with the detached ECDSA P-256 signature `update.json.sig`,
  verified with Windows' own cryptography against two compiled-in public keys before it is read; a
  growing sequence number refuses replays and downgrades; the zip is accepted only from this
  repository's GitHub Releases and must match its signed size, SHA-256 and the signed list of every file.
- `tools\release\make-update-manifest.ps1` writes and signs `update.json` for a release zip. It refuses a
  signing key that is not one of the launcher's trusted keys.
- `mbench-fetch update prepare` and `update apply` (the switch helper the launcher starts).
- Save picture on the results page: saves the result as a PNG picture.
- Run record: `summary.json` gains `ended_by_tool`. It is `true` when the game was still running at the end and the
  launch script closed it; the `exit_code` of 1 such a run carries comes from that forced close, not from a game
  failure. The "crashed before the start" headline no longer quotes that exit code.
- Results: Details has a short "Notes from the run" list with the run's end codes (for example `DIRECTOR_DRIFT`,
  `DIRECTOR_SPIKE`, `WEATHER_UNVERIFIED`), one plain sentence each; a code the launcher does not know is shown by
  its code only.

Changed

- Every launcher test now runs in one game launch: Extended (every flight, three drives and, when included,
  explosions), Night (flights, two drives and, when included, explosions) and City skyline (day and night) join
  Standard. The game starts once instead of once per part, so Extended takes about 20 minutes (was about 30), Night
  about 15 (was about 22) and City skyline about 18 (was about 20); these are estimates until live runs confirm them.
  Each part still gets its own run folder, pack hash, scene numbers and validity, so results compare with earlier runs
  of the same pack. If a test cannot share one launch, the launcher says so and runs its parts one launch each.
- The plugin allows up to four drive scenes in one launch, each with the same stop, exit, vehicle removal and reset
  the single drive already had; a fifth is refused. New plugin build: `lbench-director.asi` SHA-256
  `2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69`.
- `mbench-fetch update check` reads the signed `update.json`; `latest.json` is read only when the site has
  no signed manifest, and then the update is offered as a manual download. Launchers 0.1.1 and older keep
  reading `latest.json` and update once by hand.
- The update notice moved from the Benchmark page and System card to the bottom left of the window; the
  System card shows the same state and button. The zip download into the updates folder is gone from the
  launcher (`mbench-fetch update download` still exists).
- Saving: Save share file and Save picture open the normal Windows "Save as" dialog, owned by the launcher
  window. It starts in Downloads the first time and in the last folder you chose afterwards, with a readable
  name such as `MedusaBench-2026-12-19-1431-Standard.lbshare` (date, time, test; no user name or path parts).
  Cancel changes nothing; it is not offered while a benchmark runs. After saving, the full path is shown and
  Open folder opens it with the file selected. The run folders under `%LOCALAPPDATA%\mbench\runs` stay as
  they are (the upload helper reads the share file there).
- Upload: when a run cannot be uploaded, the Upload button is disabled and one plain line says which part
  and why, and to run the test again, before any click. The `UPLOAD_NOT_VALID` and `UPLOAD_PARTIAL` texts
  name the part and the reason when the launcher knows them.
- The results page's folder button is now labelled "Open run data folder" (it opens the raw run data).
- The overlay over the game now shows in screen recordings and remote-desktop tools (it was hidden from all
  screen capture). It can now also show in the corner of the benchmark's own scene pictures.

Fixed

- Sharing: the share file's `validity` is now the same verdict the results page shows, made by one function
  (`Card::verdict`). A check that leaves out a window of the unscored "does it render" scene (or a stress scene),
  for example `DIRECTOR_BUDGET`, no longer marks the share file "not valid"; before, such a run showed as valid
  but its upload was refused with `UPLOAD_NOT_VALID`. A share file saved by an older build whose validity
  differs is rebuilt once (same submission id). A check that leaves out a scored scene still makes the part
  partial or not valid, and the results page now says so too ("Not a valid run: scene N was left out ...").
- An exclusion the score code cannot read makes the result not valid.
- Upload: a one-launch run with several parts uploads every part in one go (`--file` per part, up to six),
  not only the part shown.
- A run started from a Windows Remote Desktop session is refused with its own plain message instead of
  "The screen is off".
- Results: the "Capped" note (`CAP_LIMITED`) no longer fires on scenes that only average near a cap value. Before, a
  scene's fps within 5 % of any fallback cap (30, 48, 50, 60 ... fps) was enough, so scenes at 29.6, 47 or 52 fps were
  flagged. Now the fps must sit near the recorded refresh rate, one of its v-sync steps (rate / 2, / 3, / 4) or a
  common cap, AND the frame times must be cap-like tight (p95 at most 1.10 x the median frame time). Without
  frame-time data the fps test alone decides, as before.
- Results: the header of a run with several parts names the test you started (for example "Standard benchmark")
  instead of its first part ("Flights"). A single-part run keeps its part name.
- Results: the valid-run line counts scenes exactly, for example "All 3 parts finished: 5 scored scenes and 1 check
  scene measured." Before, the unscored check scene was left out of the count.
- Setup: step 3 (Install the tools) shows one state, not "Out of date" and "Installed" side by side: "Installed"
  when the benchmark tools and PresentMon both are, else the state of the one that needs attention.

## 0.1.1 (2026-12-18)

Build tag `v0.1.1`, binary version `0.1.1`. Nothing is uploaded by default. Changes since 0.1.0.

Changed

- One program: unzip the release into a new, empty folder and start `MedusaBench.exe`; everything else it
  needs is in the `app` folder beside it. To update, unzip the new version into a new, empty folder, or
  delete the old folder first; do not unzip it over the old folder.
- Launcher choices: Standard now runs all four flight positions, the drive and the explosions part in one
  game launch (about 15 minutes). Its results go on a new board, separate from 0.1.0's shortened Standard,
  which History shows as "Standard benchmark (shortened)". Extended adds the city drive. New choices: Night
  and City skyline.
- The explosions part uses a new daytime pack with a high camera (`v02-explosions`). Runs made with
  `v02-combat` stay readable in History.
- The optional warm-up is always a shortened run that is not measured.
- The release zip ships only the packs the launcher can start.

Fixed

- A scene with heavy stutter could be left out as a timing fault, which raised the combined result. The
  plugin now records each measured window's long-frame time, and such a window is kept with a note. New
  plugin build: `lbench-director.asi` SHA-256
  `bfa66432060662451eb461ca559fe290c49f91ce645d5c2f987187ec0d5ee0ee`. Runs made with the older plugin are
  scored as before.
- Upload: once approved, the helper finishes sending and keeps the delete keys even if the launcher closes
  or crashes; before the approval it stops at once. It always ends itself within 38 minutes (a result that
  is being sent at the 35-minute mark is finished and its delete key kept first, and nothing new is sent),
  and it waits longer between checks when the site asks it to slow down. `mbench-fetch upload` accepts up
  to 6 files.
- `mbench attach` refuses the launcher under its release name (`MedusaBench.exe`) too.
- The programs only use files inside their own folder: the `app` folder beside `MedusaBench.exe`, an old
  flat folder, or a source checkout. They no longer look in parent folders, so files left in a folder above
  them are never started. If `app` is missing or incomplete, the launcher asks you to extract the whole zip
  again and keep `app` beside `MedusaBench.exe`.

Known issues

- On saves where the plugin cannot count frames exactly, the old timing rule still applies.

## 0.1.0 (2026-12-18)

First release (build tag `v0.1.0`, binary version `0.1.0`). Nothing is uploaded by default.
Changes since 0.1.0-rc5.

Added

- Launcher: scrolling is smooth (painting no longer reads the disk), and the launcher opens on Setup until
  setup is done; "Finish setup" replaces "First-time setup" after the first run and finished steps say Done.
- Launcher update notice: when the startup check finds an update, the Benchmark view shows one calm line whose
  button opens the Data card; the install sentence names the folder to extract into. Update zips come only
  from the GitHub release.
- Overlay: every level shows one calm line, "Benchmark running. Don't touch the mouse or keyboard.", under
  the progress bar and numbers.
- Launcher: a Community and links card on the System page (community server, website, GitHub); the README
  links the community server.
- New results page that fits one screen: the whole-run verdict, a parts table with each part's own fps and
  status, notes one line each, Share result and Copy at the top; full notes and scene cards stay on Details.
- Share window: one `result.lbshare` per part, reused; Copy path, Open folder and Open upload page. The file
  is rebuilt once (same id) when its graphics card or driver differs from the run's record.
- Upload from the launcher: "Upload to medusabench.com" in the share window, after a plain consent; approve
  in the browser, then the window shows the result link. Once approved, the upload is never cut off.
  `mbench-fetch upload --file <path>` does the same from the command line.
- Live overlay numbers: the frame-rate numbers show during a run again (the recorder now streams to mbench,
  which writes the capture file itself); when the overlay has no frame source it says why.
- Release naming: releases are `MedusaBench-<version>-windows.zip` titled "Medusa Bench X.Y.Z"; written
  release rules. Releases are built from the tagged commit with the release script; until the release
  job's settings are complete the maintainer runs that script on their own PC.

Fixed

- Session runs: each part's folder holds only its own scenes' pictures, so parts 2 and up no longer show the
  first part's pictures and their share files carry their own picture values. A picture that cannot be saved
  is now a note in the run output and the part's `session-part.json` instead of being skipped silently.
- Graphics card check: a runtime that reports another card's name while the video memory and driver match
  the real adapter no longer flags a graphics card mismatch; the run gets a plain note that the real adapter
  is used for the result. A different memory size or driver still flags the mismatch.
- Result files name the launcher: when the launcher does not name itself, `runtime.launcher` is the launcher
  the website shows, from the runtime family and the build channel in its version (for example `larp-amd`
  for larp v1.3.1-amd-rc.3). An unknown runtime stays empty. The file's fields are unchanged.
- Command line: a valid run without a score now says why in plain words ("VALID run, no score: ...") and the
  score line gives the reason, instead of only "VALID" next to "SCORE none".

## 0.1.0-rc4 (2026-12-16)

Private tester build (build tag `v0.1.0-rc4`, binary version `0.1.0`). Nothing is uploaded by default.
Compatibility groundwork, render-config recording and hosted-CI fixes.

Added

- Launch foundation driven by profiles: per-profile launch blocks (exe names, environment prefix/vars, run
  args, log targets/grammar, banner/crash prefixes, mods folders, settings path, console flag) with strict
  validation in Rust and in `tools\run-test.ps1`; explicit blocks for larpcity, larp-amd and vodka keep the
  previous behaviour.
- Launch blocks and runtime profiles for 16 fork profiles (larpcity-neo, cnf, delusion, larpslop, vespera,
  kestrel, kestrel-next, thanos, clancy, darner, jaxe, victory, bogdy, revictory, sandbar, MiniXS play
  template); log console prefixes accept clancy/darner/jaxe/victory logs; `bin\larp.exe` tie-break by folder
  name; `larp-donpollo` added as detect-only (no official source found). All new rows stay detect-only until
  live verification; pins and promotion come after live runs.
- Every new run records `render_config` in `pack-run.json` (ray tracing, upscaler + version, OptiScaler layer
  version, upscaler mode, ratio, internal>output resolution, frame generation on/off + factor + generator,
  Anti-Lag 2) from the run's `play.log` options-set line and `settings.ini`; the launcher Details view shows a
  "Render config" block and copy text. Missing values stay blank, never guessed.
- Versioned comparability key `k3|…`: runs that differ in any render-config field do not compare; old results
  keep their old key and stay readable; the share key bumps from `c2|` to `c3|` for new cards.
- Site: `site/seed/packs.sql` regenerated for all current packs (packs endpoint test and site deploy fixed).
- CI fixes for hosted Windows runners: `.gitattributes` LF checkouts (exact bytes for pinned CRLF fixtures),
  test-only principal seam for the elevation guard in `director_run` tests, canonicalized short-path
  assertions, ACL fixtures that work under an elevated token, GPU-optional guards, isolated FakeProfile in
  sweep CLI tests, clean-profile e2e handles elevated/UTF-8/short paths.
- PortWatch VI detect-only profile rows (victory-nvidia, port-gellhorn, dexnom, kelvaroq, nvictory, zettrox,
  sixth-star, revive, victory-gta6, vitoriabr, tequesta, xcl, lnx-victory) with their verified official sources
  in the profile notes; the launcher compatibility matrix and the site launcher list carry the new rows.
- Launcher copy cleanups: Standard/Extended descriptions only name explosions when they are included; the
  run-length labels are "Standard benchmark"/"Extended benchmark" everywhere (history, report, copy); the
  Include Explosions toggle is hidden for Explosions only and never drops the active card; README and
  session-mode docs show the current run lengths.

Fixed

- Windows PowerShell 5.1 launch failure: the launch arguments template returned a nested array, so
  `Start-Process -ArgumentList` threw "Specified method is not supported." and no run could start.
- Clean profiles: the run input script (`<runs_root>\input\menu.txt`) is now created from the canonical
  default when missing (an existing plain file is never overwritten; non-plain files are refused).
- Locked or disconnected Windows session: a run now refuses before launch with a plain message ("Windows is
  locked or disconnected: unlock the PC and keep it unlocked during the run") instead of losing the game
  window (every scene would be excluded).
- Fixed-preset runs whose measured render config differs from the preset (frame generation, mode or output
  resolution) now show a clear warning and are not counted in the Fixed comparability class.
- Runner runtimes with a sparse `settings.ini` (e.g. VODKA with only a few `[picture]` keys) get the missing
  preset keys inserted into the existing section (bytes and line endings preserved; duplicate keys or a
  missing section still refuse).

## 0.1.0-rc3 (2026-12-16)

Private tester build (build tag `v0.1.0-rc3`, binary version `0.1.0`). Nothing is uploaded by default.
Robustness/"not the dev PC" release: behaviour that only worked on the development machine is fixed and
guarded by a fake-profile harness, gates and CI.

Added

- "Not the dev PC" test harness: `FakeProfile` fixtures (temp profile, non-dev paths, space/apostrophe/
  non-ASCII variants, other-drive/long-path shapes), injectable launcher host, PowerShell environment
  test, and the `no_dev_assumptions` gate over shipped source and `tools\run-test.ps1` (exact allowlist;
  split PowerShell pieces with any spacing or backtick/`+` continuation, nested `concat!`/array literals
  and comment/blank lines before `env!("CARGO_MANIFEST_DIR")` are caught).
- Extended `tools\clean-profile-e2e.ps1`: existing real-package flow kept, plus `-Synthetic` fake-profile
  cases needing no real game binary (absent config/store defaults, clean-profile recover no-op, fresh
  marked copy without saves with first-start to-do and recover exit 0, missing bundle plain refusal,
  apostrophe/space/non-ASCII profile root, persisted scan roots with a stub runner). Wired into the
  `windows-latest` CI job. `mbench setup status --json` now reports `first_start_todo`.
- `mbench recover` on a fresh configured copy with no saves/settings and no backup folder is a calm
  exit-0 no-op (previously `SAVES_TARGET_REFUSED`).
- PresentMon frame-time capture for runner runtimes (VODKA and other portable runners): runner launches
  can be scored with rendered frame times.

Changed

- Process/environment hardening: forced PowerShell children no longer inherit `PSModulePath` (RB13);
  `-ExecutionPolicy Bypass` is scoped to our own `tools\run-test.ps1` after a script-identity check;
  PresentMon permission ("Performance Log Users") is checked up front with plain guidance and a
  one-click "Start without frame times"; non-ASCII PresentMon paths are refused before launch; the busy
  process precheck matches by image path and ignores our own helper children, with a Run anyway option;
  single-instance mutex is re-acquired/keeps mutating actions disabled; helper children have timeouts and
  job kill-on-close (recover 180 s); writability preflight, sharing-violation retry and partial-copy
  cleanup.
- Runtime/launch path: runner runtimes never get `--runtime` together with `--presentmon`; runner-only
  clean profiles can launch without a marked benchmark copy; launchability labels for non-portable and
  unpinned builds; direct-install "Use for runs" is forwarded consistently; custom scan roots persist
  (`scan-roots.txt`) and reach `pack run`; saved default runner is honoured on reload; CLI detect-only
  defaults are rejected; `play_install` is enforced outside setup; adopt guard; component-wise main
  checks in Rust and PowerShell; dev fallbacks removed.
- Clean-profile/setup: recover works on a clean configured profile and creates the missing runs folder;
  fresh copy first-start is a clickable step (and the saves error offers it); the default
  `%LOCALAPPDATA%\mbench\bench-copy` is discovered as a runtime; config errors get their own cards and
  keep `CONFIG_*` codes; `lbench` migration rewrites paths, ignores `stage-*` leftovers and handles
  cross-volume staging moves; snapshot is bound to copy identity; `last-tool-error.txt` uses the store.
- Display/hardware: launcher window fits the work area and clamps restored size at the destination DPI;
  per-monitor-v2 DPI with `WM_DPICHANGED` and overlay sized for the game monitor; GPU adapter selection
  across all adapters and hybrid laptop handling; overlay excluded from screen captures; preset vs
  monitor resolution warning; `CAP_LIMITED` records the real game-monitor refresh rate; focus keeper
  handles unreadable foreground and overlay hosts with re-armed launch grab; game window ranking;
  borderless coverage tolerance; S4b display advisories.
- Path formats: apostrophe paths are quoted/parsed consistently in the config and PowerShell; cloud-sync
  (OneDrive) paths are refused with a plain message; `longPathAware` + `asInvoker` manifests embedded in
  the three release executables.
- UI states/error catalogue: stale error cards cleared on Start; Results/Logs error card with Recover;
  crash without score shown as ended early with its reason; `NO_MBENCH`/`SWEEP_PATH_REFUSED` catalogued;
  Compare/Summary loading states; onboarding scanning state; History skipped-run warning (in-progress
  run folders are no longer counted; open-folder failures show on History and Compare too); RECORD_CAP
  raised to 64 KiB; async load request identity; clearer update/manual links.
- Website/site and metrics changes from rc2 remain; no schema change in this build.

Fixed

- `SAVES_TARGET_REFUSED` ("Not the benchmark copy of the game") on launcher-made benchmark copies.
- Receiving a refusal on History/Compare's "Open results folder" is visible instead of silent.
- False "run folder could not be read" notice while a run is still in progress.

## 0.1.0-rc2 (2026-12-16)

Private tester build (build tag `v0.1.0-rc2`, binary version `0.1.0`). Nothing is uploaded by default.

Added

- Opt-in Advanced overlay: a larger live panel with stage, scene, part, overall progress, scene
  timings and the last event (the standard strip stays the default).
- Real dropdowns for console, resolution and upscaler; detections for 36 launcher/fork profiles with a
  fail-closed compatibility matrix; detect-only runtimes are clearly marked and cannot be launched.
- App icon embedded in all three executables.
- Auto-update helper: `mbench-fetch update check` and `update download` verify size and SHA-256 of a
  downloaded zip; the launcher shows an Updates card in System (no silent self-replace).
- Night packs: city drive, highway drive, flight, coast and remote explosions (22:00, clear).
- Skyline day/night core packs (city pans 1.0/3.0 + telephoto) and flat/no-walk night explosion
  variants, plus 12 experimental `v02-exp-*` packs for validation (not wired into the launcher).
- New metrics on scored runs and share files (`mbench-share/3`): frame-time percentile bands
  (p50/p90/p95/p99.9, min frame, % >33 ms / >50 ms), worst 1-second fps, screenshot luma stats with
  `NIGHT_BLIND`/`NIGHT_CLIPPED`/`DAY_TOO_DARK` warnings, day/night light delta, crowd density band
  warnings, camera motion metadata, VRAM headroom and frame-generation ratio.
- Release tooling and public-repo preparation: `make-release.ps1`, `check-public-tree.ps1`,
  `check-diff-hygiene.ps1`, CI and draft-release workflows, issue/PR templates, CODEOWNERS and the
  public-repo cutover guide.

Changed

- Standard is the default (quick); Extended is offered as the longer option; legacy test cards are
  gone. Results combine parts into one overall score.
- The in-game overlay strip has the Medusa logo and a monotonic, more accurate ETA and scene progress.
- Remote explosions moved to sterile port-industrial ground (v02-combat 0.7.0).
- Night city drive 0.2.0: faster (17 m/s) 96-waypoint route, smoother steering and lane alignment
  through the grade curve.
- Save handling: a non-anchor scene that cannot be reached is skipped and shown as partial (the anchor
  scene and all-skipped runs stay invalid); the launcher shows the save bucket and a visible save
  check, blocking a pre-tutorial save while an unknown save state warns and continues.
- New metrics are shown in the launcher Results Summary (compact Run metrics card) and Details
  (Detailed metrics card); older result files render cleanly without them.
- Tick-coverage floors follow ViceHook's script-fiber tick semantics (exclude below 0.4, warn below
  0.6; zero ticks/frames still fail closed); crowd density warning bands calibrated to observed day
  and night traffic (warning-only).
- Website: save completion buckets are never pooled on official boards; the site accepts
  `mbench-share/3`, `/2` and `/1`; refreshed launcher/pack metadata and seed packs.
- Fluxer/Discord server and bot: role-gated vendor/launcher channels and Archive, updated pinned
  messages and placeholders, unified coral result embeds, dynamic `min_n` in help, corrected
  `.lbshare` references.

Fixed

- A launcher-made benchmark copy on a clean profile could be refused with "Not the benchmark copy of
  the game" (`SAVES_TARGET_REFUSED`): the saves guard now pins the configured benchmark copy and
  creates a missing runs folder safely before the check.
- Non-play-save headers (settings/profile slots) no longer affect the save bucket or trigger a false
  tutorial warning.
- Portable VODKA runtime resolution and its own save folder as the saves target.
- Combined Results non-comparable header includes the partial count; result status validates
  scene-partial/crash cases even when the stored status is Valid; held Enter/Space no longer toggles.
- Removed hardcoded local paths from the public tree; docs aligned with the enforced combat camera
  distance, share schema `/3` and board identity.

Known issues

- Executables are not code-signed; Windows SmartScreen may warn.
- Start the benchmark copy once by hand before the first benchmark so it has saves and settings.
- Drive teardown can still exit into adjacent traffic (Director behaviour, not controlled by the pack).
- Experimental `v02-exp-*` packs are for validation and are not wired into the launcher or site.
- Validated on one machine only: Windows 11, AMD RX 9070, game build 1.0.2.1, larp runtime profile.

## 0.1.0-rc5 (2026-12-17)

First public build (build tag `v0.1.0-rc5`, binary version `0.1.0`). Nothing is uploaded by default.
Universal attach mode, save import, the generic path for third-party runtimes, the OptiScaler preset
edit for comparable runs, release hygiene and the community setup.

Added

- Universal attach mode (no in-game plugin): start the game yourself or let mbench start it, attach to its
  process and capture on a fixed timeline with PresentMon; results are a separate comparability class, and
  screen-off (`DISPLAY_OFF`), locked-session and focus-lost cases are refused or named.
- Save import for benchmark copies (`mbench import-save`; making a copy imports the save by default; a running
  game and set-aside links are refused with plain reasons).
- Generic path for recorded third-party builds: a runtime is recorded from its own files (record v2), its
  launch facts are read from the engine exe, renamed engine families are supported (first live result:
  Clancy 1.9.3 VALID and scored, key `fam=clancy`), and results carry the engine family line.
- OptiScaler preset edit for comparable runs: a run-scoped edit of the gated copy's `bin\OptiScaler.ini`
  turns frame generation off and pins the preset's upscaler fields; the file is restored afterwards
  (byte-identical), pending edits self-heal, and runs whose measured render config differs from the preset
  are excluded from the Fixed comparability class with a plain warning.
- Release packaging: reproducible zip, deterministic link (`/Brepro`), licence texts of the bundled tools and
  crate licences inside the zip, user-profile paths remapped out of the exes and checked, public-tree check.
- Community: hardened Fluxer bot (rules-gate drift check, placeholder guard, id-matched message sync, paced
  counters), bot computer runbook and go-live handoff; org docs, contributor/agent rules (`AGENTS.md`),
  wider `.gitignore`.
- Public repository preparation: update and release addresses name `Medusa-Bench/medusa-bench`; the website
  is its own repository (no `site/` or site deploy workflow in the public snapshot); taken-down fork entries
  in the compatibility table are neutralised (detection rows and labels stay, owner/repo names and legal
  notes are removed).
- GitHub Actions CI (`.github/workflows/ci.yml`): release build, clippy, workspace tests, run-test
  probes and a hygiene job (no tracked binaries/logs/env, secrets or personal paths in the diff).
- Draft release workflow (`.github/workflows/release-draft.yml`): on pushed `v*` tags it checks the tag
  against `Cargo.toml` and `CHANGELOG.md`, runs the gates, packages the zip and creates a **draft**
  GitHub Release with the zip and `SHA256SUMS`. It never publishes.
- `tools\release\make-release.ps1` assembles `mbench-v<TAG>-windows-x64.zip` (three exes, pinned
  `bundle\`, packs without `test` or experimental `v02-exp-*`, runtime profiles, `tools\run-test.ps1`,
  docs) and writes `SHA256SUMS` beside it; `-SkipBuild` and `-DryRun` modes.
- `tools\release\check-public-tree.ps1` and `tools\release\check-diff-hygiene.ps1` hygiene checks.
- Public repository files: `.github/PULL_REQUEST_TEMPLATE.md`, issue forms, `.github/CODEOWNERS`,
  `docs/PUBLIC-REPO-CUTOVER.md`; finalized `SECURITY.md` and `CONTRIBUTING.md`, README download/docs hub.

Changed

- `tools\run-test-probes.ps1`: neutral fixture paths in the larp-fixture probe instead of a personal
  user folder name (probe logic and expected results unchanged).
- The main-install folder is no longer compiled into the programs: it is a developer build variable
  (`MBENCH_DEV_MAIN_ROOT`, empty in normal builds and releases); the play install configured in the setup
  file is always refused by the general rule.
- Frame generation on/off on cards, share text, share key and share image now comes from one source (the
  recorded render config), so a frame-generation-off run never prints "with frame generation".
- OptiScaler settings policy check follows OptiScaler's real parser rules (header rule, no `;`/`#` inside
  policed values, `TTFFontPath` policed), and every stored record file is checked for its own permissions.

Fixed

- GitHub Actions on elevated Windows runners: the generic-run fixtures create the fake store folder
  user-owned like production does (seven `generic_run` tests failed with `OutDirNotOwned` there).
- `record-copy` replaces a stored record file that is refused for its own permissions when both folders are
  protected, and asks for a fresh accept, instead of sending the user to delete the copy-records folder.
- `score`: an unreadable `pack-run.json` makes frame generation unknown with no comparability key
  (`RUN_RECORD_UNREADABLE`); scoring run folders with different frame generation or comparability keys is
  refused (`SCORE_FG_MIXED`, `SCORE_RUNS_MIXED`).
- Engine-family stems: Windows program names (explorer, svchost, lsass, winlogon, conhost, rundll32,
  taskmgr, notepad, psmodule, complus, browser and system names) are on the deny list.
- Launcher wording and refusals: plain `report` / `submit` refusals on a Director run folder, consent card on
  Setup, HUD feed only on a real pipe, faster log analysis, truthful focus-lost and save-import texts.

## 0.1.0-rc1 (2026-12-15)

Private tester build (build tag `v0.1.0-rc1`, binary version `0.1.0`). Nothing is uploaded by default.

Added

- New launcher: four destinations (Benchmark, Results, Setup, System), a resizable window with keyboard
  navigation, first-run onboarding, and real in-game captures on the benchmark cards. Warm light/dark
  theme with the bundled Inter font (SIL OFL).
- Results: Summary, Details (all setup rows, per-scene frame chart, stutters, screenshots), History
  (sessions and chained parts, filter, compare selected), Compare (verdict, gap vs spread, incomparable
  reasons, picture slider) and Sweep.
- System: This PC, Game settings (read-only view of the runtime's settings) and Logs (filter, crash record,
  copy diagnostics, copy report info).
- Setup: detected installs and runners (VODKA and others; a runner starts the game itself, so no copy is
  needed), benchmark copy creation, one-click tool install from the pinned `bundle` folder beside the
  launcher or from the online fetch helper, runtime list with saved default, uninstall.
- One-click dependencies: `mbench-fetch` downloads only the pinned PresentMon 2.6.1 over HTTPS, checks size
  and SHA-256, and never overwrites a different file (networking DLL loaded from System32 at run time).
- Portable release zip: flat app folder with `mbench.exe`, `mbench-launcher.exe`, `mbench-fetch.exe`,
  `bundle\`, `packs\`, `tools\run-test.ps1`, runtime profiles and docs. The programs locate that folder
  from their own exe path, so the same build works from a checkout or any extracted folder.
- Clean-profile end-to-end check (`tools\clean-profile-e2e.ps1`) stages the release layout in a temp
  profile and verifies setup status, copy creation, tool install and installed hashes.
- Site: compare page, player page (`/p/<id>`), per-scene distribution, dynamic social/OG meta, canonical
  domain `medusabench.com`, `contact@medusabench.com` forwarding.

Changed

- Setup install no longer requires the benchmark copy first (tools live in the per-user store; a runner
  setup can install them without a copy).
- The benchmark copy runs as the default path (no `--runtime`); `--runtime` is used only for external
  runners. The launcher never preselects a runner when a copy or install is available.
- The `ui-shell` rewrite replaces all launcher screens: consistent empty states, clickable to-dos,
  error cards with the refusal code, and busy-process detection named with a "Check again" action.

Fixed

- Runner-only first-run no longer dead-ends at "Install the tools".
- Setup management shows the active runtime ("In use") and lets a saved runner default be activated.
- Logs scrolling moves one pane at a time; History selection resets on filter/reload; share modal copy
  reports back; sweep footer matches the table; compare "since your last run" finds a part inside an older
  chained session.
- Release exes no longer depend on the build machine's source path for packs or the run script.

Known issues

- Executables are not code-signed; Windows SmartScreen may warn.
- Validated on one machine only: Windows 11, AMD RX 9070, game build 1.0.2.1, larp runtime profile.
- Explosions can crash some builds; a crash marks that run invalid.
- Site uploads for evidence and device-approval sessions are not built yet.

## 0.1-preview (unreleased)

- Wednesday items (W2-W4): a **tutorial-finished check** before a pack run (read from the newest save header's completion; a save still at the start
  says "Finish the opening tutorial first", an unreadable save says it could not tell; a warning, never a block); the **PortWatch Lab preset**
  (`mbench pack run --preset portwatch` = 1440p internal upscaled to 4K output, frame generation off) and `mbench export portwatch <run folder>`
  (the evidence line `launcher + version | GPU | CPU | RAM | profile | RT/FG`, average and 1 % low, and the run's frame-time log path); a
  **picture-compare slider** in Compare ("Compare pictures": the per-scene screenshots of run A and run B with a draggable divider); a sweep
  **repeat choice** (run once, twice A A B B, or twice A B A B so drift hits every setup alike); and a README with UI screenshots.
- Launcher refinements (T9, T11): a **Runtimes** page (every detected runtime with version, Pinned or Untested, open folder, set
  default; `mbench runtimes --set-default <id or exe>`), a read-only **Game** page (resolution, upscaler, frame generation, ray tracing,
  quality preset from the runtime's `settings.ini`, against the benchmark preset; `mbench game-settings`), an unmeasured **warm-up run**
  before the first timed run (option "Warm up first"; the timed runs are marked warm or cold in `warm-state.txt` and the Details setup
  lines, the warm-up run is hidden from History), an **"is the gap real" verdict** on Compare (overall gap against the runs' own
  spread; it refuses to guess without a spread), a **before-you-start check** (disk space: refuse below 5 GB; busy CPU or GPU: a
  note with "Start anyway"; `mbench preflight`), **crash records** (driver reset or device removed = likely out of video memory, access
  violation, out of memory, fail-fast, timeout; plain explanation on Results and Logs; `mbench crash-record <run folder>`), consistent
  empty states, hover texts on the numbers, and keyboard navigation (Tab, arrows, Enter, Esc, Page Up/Down). Nothing here writes to
  the game; the fixed preset still goes in through the existing run script, for the test copy only.
- Session mode (T5): `mbench pack run --session <pack> <pack> ...` runs several packs in one game launch (no restart between parts) when
  they share the probe step and preset and only the last carries an fx or vehicle-spawn scene; each pack still gets its own run folder, hash
  and score. Packs that cannot chain are refused (`SESSION_CHAIN`); see `docs\SESSION-MODE.md` for which combinations work.
- Overlay in recordings (T6): the launcher logs what its progress strip showed; `mbench overlay-burn <recording>` draws it into the video.
- Run through any detected launcher (T3): `mbench pack run --runtime <exe> [--allow-unpinned]` and `tools\run-test.ps1 -Runtime <exe>`
  start the game through another runtime (VODKA first: `vodka.exe run "<game>" --execute --console <profile>`, our plugin staged into
  the mods folder beside `vodka.exe` for the run only and removed after, the runtime's own portable data folder for settings and saves).
  The runtime exe must be on the pin list (`runtime-exe-pins.json`: LarpCity larp.exe, VODKA 0.7.3) or `--allow-unpinned` is given;
  that choice is recorded in the run record (`build.runtime_unpinned`). The launcher's "Run with" line cycles the detected runtimes.
  Without `--runtime` nothing changes. Not yet: `--presentmon` with another runtime.
- "My settings" mode (M2): `mbench pack run --my-settings` (launcher toggle "My settings (personal)" next to "Fixed preset (comparable)")
  measures the player's own in-game settings. The test copy's `settings.ini` is only read (never written, no preset backup); the
  whitelisted values are recorded in `pack-run.json` (`personal`, `my_settings`). The card, the Details setup lines, the share file
  (`settings.preset` = `my-settings`, null comparability key), the share card and Compare mark the run personal and not
  comparable; `mbench repeat` leaves it out. The save and settings snapshot (SECST-9) is unchanged.
- Renamed to Medusa Bench (formerly Leonida Bench): visible text only; crate, binary, env and schema names are unchanged until a later phase.
- Rename to `mbench` (R2/R3): crates and binaries are `mbench*` (`mbench.exe`, `mbench-launcher.exe`); host knobs are
  `MBENCH_*` (the old `LBENCH_*` names still work and print one note; the Director pair `LBENCH_PLAN_SHA256` / `LBENCH_PLAN_NONCE`
  is unchanged); the data folder is `%LOCALAPPDATA%\mbench` (the old `lbench` folder is copied once, never deleted, and not
  copied while a save backup or sweep marker is pending: run `mbench recover` first); new documents carry `mbench-*` schema ids and
  old `lbench-*` documents, markers, backups (`.pre-lbench.bak`), stage leftovers (`.lbench-stage-*`) and ETW sessions
  (`lbench-*`) are still read, restored and cleaned up. Unchanged on purpose: the scene-pack, manifest, vocabulary, plan and
  pin formats and ids (`lbench-scenepack/1`, `LBPLAN`, `LB1.`), the Director and its `lbench-director.*` names, the ViceHook
  build, the save-backup and sweep marker / journal ids, and the lock and kernel object names.

First preview for testers. Validated on one machine only: Windows 11, an AMD RX 9070, game build 1.0.2.1,
larp runtime profile.

Added

- Structured run log `lbench.log.jsonl` (`lbench-log/1`, levels TRACE..FATAL, INFO default) in every pack-run folder,
  with the real DXGI adapter checked against the launcher banner (`adapter_mismatch`) and read-only Windows event
  evidence in `os-events.json` (Display 4101, Application Error 1000, WER 1001).
- `mbench bugbundle <run folder>`: a local, redacted, opt-in ZIP (`lbench-bugbundle/1`, 24 MiB cap) for bug reports;
  the launcher log is included only with `--include-launcher-tail`. Nothing is uploaded.
- `mbench` command line and `mbench-launcher` (cards: Quick, Full, Smoothness tests, opt-in Explosions;
  setup chips; results screen with history and compare; "Copy results"; "Recover after an interrupted run").
- A progress strip over the game during a run (scene n of N, percent, time left, elapsed).
- Scene packs: `v01` (full), `v01-quick`, `v01-fx` (opt-in explosions), and `v02` (fast populated flights
  plus an unscored "does it render" check). `v02` is started from the command line; the launcher does not
  list it yet.
- Global setup profile: Series X or Series S, 1080p / 1440p / 4K, default Series X 1440p.
- Score: rendered fps is the headline, displayed (frame generation) fps second, per-scene noise tag.
  Only gameplay-like scenes are scored.
- Frame times from the pinned PresentMon (hash and signature checked), per scene window.
- Per-scene screenshots in the run folder, so the scene spots can be approved.
- Saves and settings backed up before a run and restored after it (also after a crash); `mbench recover`.
- Run robustness: the screen is kept awake during a run; a dying game does not lose the logs; crash classes
  are recorded and the scenes measured before a crash are kept.
- Director: the in-game scene driver (C, reproducible build, pinned hash, AddressSanitizer test suite).
- Offline share code (`LB1.`) and an offline HTML report.
- Licence files (GPL-3.0-or-later client, MIT Director, CC BY 4.0 packs, CC0 results data notice), README,
  `docs/METHOD.md` (v0.1) and `docs/RELEASE-CHECKLIST.md`.

Compat

- Game build 1.0.2.1, larp runtime profile, Windows 11, AMD RX 9070 (one machine). No compat matrix yet.

Comparability

- Score v1 (first). Results compare only when preset, game build, runtime, pack hash and save completion
  bucket match.

Known issues

- No install wizard (`mbench setup` is not built). The benchmark copy and tool paths are fixed in the build.
- Only one runtime profile (larp) and one game build (1.0.2.1).
- Some v02 flight spots are still marked "unscouted": check the screenshots before trusting them.
- Explosions may crash some game builds; a crash marks that run invalid.
- Windows may show a SmartScreen warning: the executables are not signed.
