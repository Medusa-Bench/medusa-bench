# Medusa Bench

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

[![CI](https://github.com/Medusa-Bench/medusa-bench/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/Medusa-Bench/medusa-bench/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Medusa-Bench/medusa-bench?include_prereleases)](https://github.com/Medusa-Bench/medusa-bench/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/github/license/Medusa-Bench/medusa-bench)](LICENSE)

Website: [medusabench.com](https://medusabench.com) | Releases: [GitHub](https://github.com/Medusa-Bench/medusa-bench/releases) | Community server: [fluxer.gg/kppkPHaG](https://fluxer.gg/kppkPHaG)

**Status: preview release (0.1).** Validated on one machine and one game build so far. Expect rough edges.
Hi Koko :)
## What it is

A frame-rate benchmark for an existing, unofficial build of a Windows game. It sends the game's camera
through a fixed list of scenes, measures how many frames your PC renders in each, and gives you one
score card you can compare with your own earlier runs.

It measures your own install. It does not contain, patch, download or describe the game or any launcher.
This project is not affiliated with Rockstar Games, Take-Two, the authors of the game runtime, the authors
of ViceHook, or Intel. It needs your own existing install of the game.

## Download

Official builds are on the [GitHub Releases page](https://github.com/Medusa-Bench/medusa-bench/releases).
The project website is [medusabench.com](https://medusabench.com); it links to the same releases. The
website's own code lives in a separate repository and is not part of this one; `docs/SITE-API.md`
describes the public results API it serves.

| File | What it is |
|---|---|
| `MedusaBench-X.Y.Z-windows.zip` | The portable release (`-rcN` after the version for test builds, which are pre-releases). Unzip it into a new, empty folder and start `MedusaBench.exe` in its `MedusaBench` folder: that is the only program there. Everything else is in `app\`: the benchmark tool `mbench.exe`, the online helper `mbench-fetch.exe`, the pinned `bundle\`, `licenses\`, scene packs, runtime profiles, `tools\run-test.ps1` and the docs; `README.txt` beside the program says where. |
| `SHA256SUMS` | The SHA-256 of the zip file. |

Verify the download before running it:

```powershell
Get-FileHash .\MedusaBench-X.Y.Z-windows.zip -Algorithm SHA256
# compare with the lower-case hex in SHA256SUMS
```

The executables are not code-signed yet, so Windows SmartScreen may warn on first run. SHA-256 proves the
file matches the published asset; official builds come only from this repository's Releases page. Do not
download builds from mirrors or repacks. See `SECURITY.md`.

From 0.1.2 the launcher updates itself. It checks for a new version when it starts and again every six
hours while it stays open (never during a benchmark run; set `MBENCH_NO_UPDATE_CHECK=1` to turn the
checks off). When one exists, the bottom left of the window says so ("Update 0.1.3 available") with an
**Update now** button: the launcher downloads the release zip from this repository's GitHub Releases,
checks it against the signed update information, closes, swaps in the new version and opens again. Your
results, settings and the benchmark copy are not touched, and the previous version is kept in the
`.update\previous` folder inside the program folder. If Windows does not let your account change the
program folder, the notice offers the releases page instead (nothing ever asks for administrator
rights). How the update is verified: `SECURITY.md`. Launchers 0.1.1 and older update once by hand.

## Real gameplay, not a static spin

Most quick checks spin a camera around a parked scene. This one plays the game: the camera flies and drives through
busy areas with traffic and crowds, and every scene gets a settle time before its measured window. A frame-time log
(PresentMon) is cut into one window per scene, so the numbers come from what you would actually see while playing.
Compare two runs, with a verdict on whether the gap is real or just noise, or export a PortWatch Lab evidence line with
`mbench export portwatch <run folder>` (`--preset portwatch` runs 1440p internal upscaled to 4K, frame generation off).

## How it works

1. You pick a test (Standard, Extended, Night, City skyline or Explosions only) and a setup (console, resolution,
   upscaler).
2. Medusa Bench starts a separate benchmark copy of the game with a small in-game scene driver (the
   Director, in `director\`).
3. The Director moves the camera through a pinned scene pack. Each scene gets a settle time, then a
   measure window.
4. Frame times come from PresentMon. They are cut into one window per scene.
5. You get a score card, a history and an offline HTML report. The method is in `docs/METHOD.md`.

## Screenshots

Screenshots show the Medusa Bench UI only. No game scenes.

| | |
|---|---|
| ![Launcher: pick a test and a setup](docs/img/launcher-home.png) | ![Progress strip while a run is going](docs/img/progress-strip.png) |
| ![Compare two runs, with the "is the gap real" verdict](docs/img/compare-runs.png) | ![Share a result as a file you control](docs/img/share-result.png) |

## What it never does

- It never touches your main install. It runs only in a separate benchmark copy of the game.
- It never touches your saves or settings without a verified backup first. It restores them after the
  run, also after a crash or an interrupted run.
- Nothing is uploaded by default. The benchmark itself makes no network connection: no account, no
  telemetry. The launcher asks `https://medusabench.com/downloads/update.json` at startup and every six
  hours whether a newer version exists (set `MBENCH_NO_UPDATE_CHECK=1` to turn this off); you can also
  check from System -> This PC. It installs an update only when you press Update now, and only after the
  update information's signature, the zip's size and SHA-256 and every file in it match. A result is sent only when you choose Share and then
  approve it in your browser (`mbench-fetch upload`, below); set `MBENCH_NO_UPLOAD=1` to turn that off.
  Sharing as a text code or a file stays offline. The other download is the pinned PresentMon 2.6.1 helper when you install missing tools
  without a local bundle (or run `mbench-fetch` yourself).
- It needs no administrator rights.
- It never changes your graphics driver or Windows settings. It only asks Windows to keep the screen awake
  while a run is in progress.
- Anything that fails validation is reported as invalid; its numbers are not shown as a result.

## Requirements

- Windows 11 (64 bit), a GPU that runs the game, and a separate copy of the game for benchmarking.
- Game build 1.0.2.1 on the larp runtime (the only combination checked so far).
- The release zip's `bundle\` folder holds the pinned tools: ViceHook 0.6.0, the Director plugin and
  PresentMon 2.6.1. Each file is checked against its pinned size and SHA-256 before use. The source
  repository does not contain these binaries. Without a bundle, `mbench-fetch` can download the pinned
  PresentMon 2.6.1 from its official release and check its hash and Intel signature.
- Close other heavy programs. A run takes the whole screen; do not use the PC while it runs.

## Setup

The launcher's first-run setup finds your larp install, makes a separate benchmark copy, and stages the
pinned tools (ViceHook, the Director plugin and PresentMon) in one click. Your own game install is only
read, never changed. The same steps exist on the command line:

```powershell
mbench setup status --json
mbench setup make-copy --from <your larp package folder>
mbench setup install
```

`mbench setup install` reads the `bundle` folder beside `mbench.exe`: it checks the exact pinned size
and SHA-256 of every file before staging it. A bundle may hold only `ViceHook.dll` and
`lbench-director.asi`; in that case `mbench setup install` refuses with `BUNDLE_PRESENTMON_MISSING`,
and the one-click flow is:

```powershell
mbench setup install --bundle <bundle folder>   # refuses BUNDLE_PRESENTMON_MISSING if the bundle lacks PresentMon
mbench-fetch presentmon                         # downloads the pinned PresentMon to the store destination
mbench setup install --bundle <bundle folder>   # now succeeds: the verified PresentMon at the store is kept
```

`mbench-fetch presentmon` downloads only the pinned PresentMon 2.6.1 from its official release, verifies
its size and SHA-256 and writes it to `%LOCALAPPDATA%\mbench\presentmon\PresentMon-2.6.1-x64.exe` (or
`--out <file>`). On the second `mbench setup install`, a PresentMon already at that store destination is
accepted only when it matches the pins: that is reported as already in place (tools installed and
verified, PresentMon ok) and uninstall leaves the pre-existing file alone. A different file at the
destination is refused with `PRESENTMON_HASH_MISMATCH` and is never overwritten; if neither the bundle
nor the destination has a valid PresentMon, the refusal is `BUNDLE_PRESENTMON_MISSING`.

Manual setup is still possible: make a separate copy of the game folder for benchmarking (never point
the tool at your main install), put the pinned tools in that copy as their own instructions describe, and
run `mbench detect` (read-only) to see what is found. `mbench pm verify-exe` checks a PresentMon file, and `mbench pm check` reports whether the current Windows
account has the capture permission (`PERMITTED_PERF_LOG_USERS`, `PERMITTED_ADMIN` or `NEEDS_PERMISSION`).
Without that permission, untick "Record frame times"; adding the account to "Performance Log Users" is a
change only an administrator makes, and it takes effect after signing out and back in.

## Running a test

1. Close the game and anything else that uses the GPU.
2. Unzip the release zip into a new, empty folder and start `MedusaBench.exe` in its `MedusaBench` folder
   (keep the `app` folder beside it). Later versions install themselves from the launcher (Update now,
   bottom left). To update by hand, unzip the new version into a new folder, or delete the old folder
   first; do not unzip it over the old folder.
3. Step 1: pick a test card and, under the benchmark card, Standard, Extended, Night or City skyline.
   Every test runs in one game launch: the game starts once and the parts follow each other. Standard (the
   default, every flight and a drive) is about 15 minutes, Extended (every flight and three drives) about 20,
   Night (flights and two drives at night) about 15, City skyline (slow camera moves over the city, day and
   night) about 18, and Explosions only about 5 (estimates, with the explosions part; without it Standard,
   Extended and Night take about 2 minutes less). The explosions part is opt-in (tick Include Explosions in step 3; City skyline has none)
   and may crash some game builds. Each test compares only with runs of the same test. If a test cannot share
   one launch on your setup, the launcher says so and runs its parts one launch each.
4. Step 2: pick the setup (console, resolution, upscaler). The default is Series X, 1440p.
5. Step 3: leave "Record frame times (PresentMon)" ticked and press Start benchmark. Frame-time capture
   needs Windows permission to read graphics timing events: your account must be in the built-in group
   "Performance Log Users". Normal Windows accounts are not in that group by default, and the launcher
   never asks for or uses administrator rights itself (it refuses to run as administrator). If the
   launcher shows the frame-time permission card, either untick "Record frame times" (the run still works,
   without 1 % lows and stutter counts) or ask an administrator to add your account to "Performance Log
   Users" in Computer Management (Local Users and Groups -> Groups), then sign out of Windows and back in.
   PresentMon 2.6.1 only accepts plain ASCII paths: keep the app data folder and the PresentMon file on a
   path without non-English characters.
6. The game starts by itself, loads the world and runs the scenes. A small progress strip shows the scene
   number, percent and time left. Do not touch the keyboard or mouse. When it ends, the results screen opens.

If a run is interrupted (crash, power cut, you closed the window), press "Recover after an interrupted run"
in the launcher (or run `mbench recover`) before the next start. It restores your saves and settings from
the verified backup. Never clean up by hand. On a fresh profile with no copy yet, or a fresh copy that
has not been started once, `mbench recover` exits 0 as a no-op.

`mbench setup status --json` reports `first_start_todo: true` for a ready benchmark copy that still has
no game-created saves and settings; the launcher shows that as the clickable "Start the benchmark copy
once" to-do.

## What the score means

- The headline number is the geometric mean of the average rendered frames per second over the scored
  scenes. Rendered means real frames the GPU drew, not frames added by frame generation.
- The second number is the same mean over displayed frames. It only differs when frame generation is on.
- Each scene also shows its minimum, its 1 % low and a noise tag (tight, ok or noisy). A noisy scene is
  less trustworthy; repeat the run.
- The overall score is the mean fps x 100 / 60: 100 means 60 fps in every scored scene.
- A short "does it render" check is measured and shown but is in no score.
- Compare results only when preset, game build, runtime, pack hash and save completion bucket all match.
  The card prints this comparison key. Different keys are not comparable.

## Privacy

Everything stays on your PC. The results card and the share text (`LB1.` code) contain scores, counts,
codes, hashes and names only: no folder paths, no user name, no coordinates. They do include your GPU
name, driver version and the settings you picked. Scene screenshots are saved into the run folder on your
disk only; look at them before you share any.

In the launcher, Share result has Save share file and Save picture. Both open the normal Windows "Save as"
dialog (Downloads the first time, then the last folder you chose) with a name such as
`MedusaBench-2026-12-19-1431-Standard.lbshare`; nothing is saved anywhere else you did not pick. "Open run
data folder" on the results page opens the raw run data under `%LOCALAPPDATA%\mbench\runs`. Upload sends
every part of a run together, and is offered only when every part is a valid run; otherwise the share
window says which part and why.

One thing is outside this project: the game itself may prepare a crash report after a crash. That is the
game's own behaviour and Medusa Bench cannot turn it off.

## Reporting bugs

Run "Create bug bundle" in the launcher (or `mbench bugbundle <run folder>`) and open the zip first: check
it holds no personal data, saves or game files before attaching it to an issue. Do not include story
spoilers. Use the GitHub issue templates; for security problems read `SECURITY.md` and report privately.
For questions and help, join the community server: [fluxer.gg/kppkPHaG](https://fluxer.gg/kppkPHaG).

## Building from source

You need Windows 11, a recent stable Rust toolchain (MSVC target; CI uses Rust 1.100.1), and a C compiler
for the Director (see `director/README.md`).

```
cargo build --release --locked
cargo test --locked
```

`Cargo.lock` is committed; always build with `--locked`. Close `mbench-launcher.exe` before rebuilding
(Windows locks the running exe).

On Windows the build embeds the Medusa icon into `mbench.exe`, `mbench-fetch.exe` and
`mbench-launcher.exe` with the Windows SDK `rc.exe`. If the SDK is in a non-standard place, set
`MBENCH_RC` to the full path of `rc.exe` (lookup order and failure behaviour are in
`docs/DEVELOPMENT.md`).

### Release build with the tool bundle

A release that can install its tools in one click needs a `bundle` folder beside `mbench.exe` holding
the exact pinned files `ViceHook.dll`, `lbench-director.asi` and `PresentMon-2.6.1-x64.exe`:

```powershell
tools\release\build-release.ps1
```

This runs `cargo build --release --locked -j 4 -p mbench -p mbench-ui` and then
`tools\release\make-bundle.ps1`, producing `target\release\bundle`. The sources default to the
`MBENCH_BUNDLE_VICEHOOK`, `MBENCH_BUNDLE_DIRECTOR` and `MBENCH_BUNDLE_PRESENTMON` environment variables
or `-ViceHook` / `-Director` / `-PresentMon` parameters. `make-bundle.ps1` checks each source against its
pinned size and SHA-256 before creating anything, refuses links and mismatches, and never overwrites a
different existing destination file (identical existing files are kept):

| File | Size (bytes) | SHA-256 |
|---|---:|---|
| `ViceHook.dll` | 1,039,872 | `8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c` |
| `lbench-director.asi` | 178,688 | `2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69` |
| `PresentMon-2.6.1-x64.exe` | 980,320 | `809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a` |

When no bundle is shipped, `mbench-fetch.exe` (built from the same crate as `mbench.exe`) can fetch the
pinned PresentMon online:

```powershell
mbench-fetch presentmon [--out <file>]
```

It accepts only the closed asset list (`presentmon`), uses HTTPS only with HTTPS-only redirects,
verifies exact size and SHA-256 before writing, and never overwrites a different file. Neither
`mbench.exe` nor `mbench-fetch.exe` statically imports networking DLLs: `mbench-fetch.exe` loads
`winhttp.dll` at run time from System32 only.

Updates use the same helper:

```powershell
mbench-fetch update check [--json]
mbench-fetch update prepare
mbench-fetch update download [--out <dir/file>]     # legacy: save the zip only
```

`update check` reads the signed manifest `https://medusabench.com/downloads/update.json`
(`mbench-signed-update/1`) and its detached signature `update.json.sig`, verifies the signature over the
exact bytes with one of the two release public keys compiled into the program, then compares the
manifest's `version` with this build's. Only when the site has no signed manifest (HTTP 404) does it read
the older `latest.json`, and then offers the update as a manual download only. `update prepare`
downloads the zip named by the signed manifest (only a GitHub release asset of this repository for that
tag), checks its signed size and SHA-256, checks every entry against the signed file list and extracts
it into `.update\staged` inside the program folder; nothing in use is replaced. The launcher then starts
`update apply` from a private copy of the new, hash-checked helper; it waits until the launcher and
every program of the folder has exited (and no game runs), re-checks every file and swaps the folders
with a journal, so an interrupted swap is finished or undone at the next start. The design and its
checks: `SECURITY.md` ("How updates are verified").

Sharing a result online uses the same helper, and only on request:

```powershell
mbench-fetch upload --file <result.lbshare> [--file <result.lbshare> ...]   # 1 to 6 files
```

Each file must be a plain `.lbshare` in your runs folder (no links), at most 65,536 bytes, and must pass
the share checker (valid, not partial) and the privacy self-test. "Valid" is the same verdict the results
page shows: a check that leaves out a window of the unscored scene does not count against it. The helper asks `medusabench.com` for
an upload session that lists the SHA-256 of each file, prints `CODE <code> <seconds>`, and sends nothing
until you approve that code at `https://medusabench.com/device?code=<code>`. Then it sends each file
once and prints `RESULT <n> <new|existing> <link>`. Delete tokens are saved in
`%LOCALAPPDATA%\mbench\upload-tokens\` (user and SYSTEM only) and never printed. `MBENCH_NO_UPLOAD=1`
refuses every upload. The exact output is in `docs/SITE-API.md`. Release builds set the tag, for example
`$env:MBENCH_BUILD_TAG = 'v0.1.0-rc2'` before `cargo build --release --locked`.

To package a release and write the static manifest after the code is built:

```powershell
tools\release\make-release.ps1 -Tag v0.2.0-rc1
tools\release\make-manifest.ps1 -ZipPath dist\MedusaBench-0.2.0-rc1-windows.zip -Version 0.2.0-rc1 -BuildTag v0.2.0-rc1
pwsh tools\release\make-update-manifest.ps1 -ZipPath dist\MedusaBench-0.2.0-windows.zip -Sequence 2 -Version 0.2.0 -KeyFile <private key PEM> -OutDir <folder>
```

`make-update-manifest.ps1` (PowerShell 7) writes the signed `update.json` and `update.json.sig` for the
self-update: the zip's URL, size and SHA-256, every file inside it, and a `-Sequence` number that must be
higher than every one published before. It reads the private key file once and never prints it; it
shows only the public key id.

`make-release.ps1` assembles the one-program release layout into `MedusaBench-<version>-windows.zip` (the tag without the `v`, e.g. `MedusaBench-0.1.0-windows.zip`) and writes
`SHA256SUMS` beside it. `make-manifest.ps1` writes the update manifest `latest.json` (pass `-OutFile`;
the default path matches the website repository layout) and a `SHA256SUMS` file beside the zip. The
manifest URL rules allow only GitHub release assets of `Medusa-Bench/medusa-bench` for the same build
tag, or `https://medusabench.com/downloads/`. An unpublished manifest (`-Unpublished`: `"published":
false` with `files.zip: null`) keeps the update check showing "up to date" and points at no missing
asset until a release is published. The draft release workflow (`.github/workflows/release-draft.yml`)
packages a pushed `v*` tag and creates a **draft** GitHub Release only; the owner reviews and publishes
it. Run `make-manifest.ps1` for the website only after publishing, on the zip downloaded from that
release. Naming and publishing rules: `docs/RELEASE-CHECKLIST.md`.

The repeatable clean-profile setup check is `tools\clean-profile-e2e.ps1 -GameSource <package folder>`
(it creates a temp profile and installs from the bundle), or `tools\clean-profile-e2e.ps1 -Synthetic`
which needs no real game binary and runs the fake-profile cases (clean recover, fresh copy without saves,
missing bundle, apostrophe/space/non-ASCII profile, persisted scan roots with a stub runner) in CI.
Developer details are in `docs/DEVELOPMENT.md`, build/branch rules in `CONTRIBUTING.md`, and pins in
`DEPENDENCIES.md`.

A release zip unzips to one `MedusaBench\` folder holding only `MedusaBench.exe` (the launcher, built as
`mbench-launcher.exe`), `README.txt` and `app\`. `app\` holds `mbench.exe`, `mbench-fetch.exe`,
`bundle\`, `packs\` (except `test` and experimental `v02-exp-*`), `crates\mbench-runtime\profiles\`,
`tools\run-test.ps1`, `docs\METHOD.md`, `README.md`, `LICENSE`, `NOTICE`, `THIRD-PARTY-LICENSES.md`,
`CHANGELOG.md`, `DEPENDENCIES.md` and `licenses\` (the licence texts of the bundled tools and crates).
The launcher starts only `app\mbench.exe` beside its own exe (else, for a build folder or an older flat
folder, `mbench.exe` beside it); the programs in `app\` locate their files from their own exe path, so
the same build works from the checkout and from any extracted folder.

## Documentation hub

| Guide | What it covers |
|---|---|
| `docs/METHOD.md` | What is measured and how the score is computed |
| `docs/DEVELOPMENT.md` | Developer notes: crates, CLI, release layout, CI and release tooling |
| `docs/RELEASE-CHECKLIST.md` | Release process (maintainer) |
| `docs/PUBLIC-REPO-CUTOVER.md` | Moving to the public repository (maintainer) |
| `docs/ORG-SETUP.md` | Setting up the GitHub organisation (maintainer) |
| `docs/SITE-API.md` | Results site API, events and deploy |
| `docs/UI-DESIGN-RULES.md` | UI look and rules |
| `CONTRIBUTING.md` | Hard rules, build, tests and PR expectations |
| `SECURITY.md` | Private vulnerability reporting and verifying downloads |
| `DEPENDENCIES.md` | Rust dependencies and pinned tool hashes |
| `THIRD-PARTY-LICENSES.md` | Component licence notices |
| `CHANGELOG.md` | What changed in each release |

## Licences

- Client (all crates): GPL-3.0-or-later (`LICENSE`).
- Director (`director\`): MIT (`director/LICENSE`).
- Scene packs (`packs\`): CC BY 4.0 (`packs/LICENSE`).
- Published results data: CC0 (`docs/DATA-LICENSE.md`).
