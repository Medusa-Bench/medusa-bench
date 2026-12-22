# Medusa Bench developer notes

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

The program is `mbench` (formerly `lbench`). Older logs, files, markers and schemas may still say
`lbench` and are still read; those internal compatibility formats are unchanged on purpose (see
`CHANGELOG.md`). `mbench.exe` is the host tool/CLI, `mbench-launcher.exe` is the Win32 launcher (shipped
as `MedusaBench.exe` in the release zip), and
`mbench-fetch.exe` is the only network helper (`crates/mbench/src/bin/mbench_fetch.rs`). `mbench --help`
lists the current commands; `mbench detect [--package <dir>] [--json] [--include-private]` is the
read-only setup summary (share-safe default output, schema `mbench-detect/1`, privacy self-test before
printing; paths and raw file text only with `--include-private`).

## Developer play install (`MBENCH_DEV_MAIN_ROOT`)

No personal folder is compiled into the programs. Next to the play install configured in the setup
file (`play_install`), one more folder is refused by every run, write and launch only when a
developer build names it at compile time:

    $env:MBENCH_DEV_MAIN_ROOT = 'D:\Games\Test\main'   # your own game install folder
    cargo build --release --locked

Unset (normal builds and releases), no folder is refused by that rule. `tools\run-test.ps1` reads
the same variable from its environment (`$env:MBENCH_DEV_MAIN_ROOT`).

## Crate layout

- `mbench-core`: share-safe types (`SafeStr`), sanitizer, privacy self-test.
- `mbench-detect`: read-only detection (parsers, PE reader, scan, census, DXGI), plus `guard` (where output may go) and `out` (the staging API, the one non-test module allowed to write).
- `mbench-stats`: scene fps statistics, the launch-level log model with block dummies, MDE, the claim rule, reason codes and the verdict ladder. No I/O.
- `mbench-report`: `mbench report <run-input.json> --out <dir> [--range <a>..<b>]` and `mbench report --import <file> [--evidence <evidence.json>] --out <dir>`. Writes `run.json` (`mbench-run/2`; `mbench-run/1` is still read as a legacy import), `evidence.json`, an offline `report.html` (CSP `default-src 'none'`, hashed inline style, no executable script) and the share code, through the `out` staging API; every file is read back and privacy self-tested before it is promoted, and nothing in `--out` is ever replaced. Exit codes: 0 ok, 2 usage / input file missing, not plain, or a path field rejected, 3 invalid input, setup or import, 4 privacy self-test failed (nothing written), 6 output refused (protected root, package folder, existing file, missing folder).
- `mbench-logs`: `mbench analyze-log <play.log> [--json] [--include-private]`: meter windows, events, segments, flags (`mbench-windows/1`). Exit codes: 0 ok, 2 not a plain file, 4 privacy self-test failed, 5 no meter windows.
- `mbench-presentmon`: the pinned PresentMon 2.6.1 console exe (see DEPENDENCIES.md). `mbench pm verify-exe`, `pm check` (permission, verification, leftover ETW sessions; starts nothing), `pm self-test`, `pm capture` and `pm ingest`. Frame capture requires Windows "Performance Log Users" membership (or an elevated token); the launcher shows the permission state up front and offers to untick Record frame times, and refuses non-ASCII PresentMon/out paths during readiness (`PM_PATH_NOT_ASCII`). The launcher never elevates or changes groups.
- `mbench-vicehook`: the pinned ViceHook build (`pin`), `mbench vh verify|state|script`, and `mbench analyze-vh`.
- `mbench-pack`: the scene-pack format (`lbench-scenepack/1`), its compiler, the `lbench-plan/2` encoder and reference decoder, the mutation corpus, the host side of the one-launch binding (arm event, nonce) and the offline-config check; `mbench pack check|compile|show|corpus`.
- `mbench-runtime`: runtime profiles (`crates/mbench-runtime/profiles/*.json`), compiled in with `include_str!`. `larp.json` is the default and is shared by larpcity, larp-amd, VODKA, cnf and delusion; forks that differ in runtime exe name, mods/mfg folders, env prefix or meter grammar have their own profile (`larp_neo`, `larpslop`, `vespera`, `kestrel`, `kestrel_next`, `thanos`, `clancy`, `darner`, `jaxe`, `victory` (shared by victory/revictory/sandbar), `bogdy`, `minixs`), selected through `launch_block.runtime_profile` + `mbench_runtime::runtime_profile_for`. All P1-P3 fork rows stay `launch: detect` (not launchable, no pins) until a binary is pinned and live-tested.
- `mbench-score`: score and results card (`mbench-score/1`), the share document (`mbench-share/2`) and its validator.
- `mbench-setup`: the install wizard's host side: find installs (read-only), make a separate benchmark copy, stage the pinned ViceHook/Director/PresentMon files and undo exactly that.
- `mbench-sweep`: the T0 sweep runner (`mbench sweep plan|run|resume|recover|report`); long, excluded from the default test run (`--exclude mbench-sweep`).
- `mbench-submit`: `mbench submit --prepare`, a local, privacy-checked submission bundle; no network code.
- `mbench-ui`: the Win32 launcher (`mbench-launcher.exe`) and overlay logic.
- `mbench`: the CLI (`mbench.exe`) and the `mbench-fetch.exe` network helper.
- `mbench-testkit` (+ `canary`, `helpers`): test-only fake-tree builder, DLL canary and test helper executables (never shipped in the release zip).

The JSON schemas live with the crate that produces them. `mbench-testkit` is the one dev-only crate whose
test helpers may write (temp dirs only).

## `mbench report` input (`mbench-runinput/1`)

```json
{"schema": "mbench-runinput/1",
 "launches": [{"id": "a1", "arm": "A", "block": 1, "role": "measured",
               "windows": {"kind": "path", "path": "D:\\bench\\a1.windows.json"},
               "fg_configured": "off", "presentmon": false}],
 "scenes": [{"sid": "city", "class": "controlled", "t_start_ms": 600000, "t_end_ms": 900000}],
 "setup": "D:\\bench\\detect.json"}
```

- `windows` is `{"kind": "path", "path": ...}` (the output of `mbench analyze-log --json`) or
  `{"kind": "embedded", "doc": {...}}`. Path fields must be absolute paths on a fixed drive and plain files
  (no UNC, `\\.\`, device names, relative paths, junctions or symlinks); they are checked before any open.
  `analyze-log --include-private` output is refused.
- `scenes` is optional (default: one scene `whole` per launch); `setup` is optional (the output of
  `mbench detect --json`; `--include-private` output is refused).
- Scene rule: a scene's statistics use only in-world windows outside reported scene breaks (`in_break`
  windows are excluded and counted as `excluded_in_break`); `report.html` and `run.json`
  (`stats_definitions.scene_windows`) state this.

- Director pack-run folders (`pack run` output: `pack-run.json`, no `run.json`) are not a `report` or
  `submit --prepare` input yet (that conversion is V1-7b, deferred). `mbench report <run folder>` refuses
  `REPORT_DIRECTOR_RUN_NOT_YET` and `mbench submit --prepare --run <run folder>` refuses
  `SUBMIT_DIRECTOR_RUN_NOT_YET` (or `SUBMIT_UNTESTED_RUNTIME` for a recorded or inferred tier, checked
  first); both exit 3 and write nothing. For a Director run use `mbench score <run folder>` (card and
  verdict) and `mbench share export <run folder> --out <name>.lbshare` (offline).

## Tests that use real files

`MBENCH_PRIVATE_FIXTURES=<dir>` (a dir holding a copy of `launch.ps1`) enables the pinned-hash test;
the same folder may also hold a copy of `play.log` (the 12-09 log), which enables the S2 real-log number
checks and the S3 report checks (numbers only). `MBENCH_REAL_PACKAGE=<package dir>` enables the
real-install self-test run and detect checks; for a specific pinned install set
`MBENCH_REAL_PACKAGE_COMMIT=<prefix>` and `MBENCH_REAL_PACKAGE_FLAGS=<A,B,...>` (codes that must all be
present; extra or repeated codes are allowed). Both are read-only; unset, the tests skip.

## Release packaging and one-click dependency install (P5b)

### Bundle beside `mbench.exe`

`mbench setup install` stages three pinned files from a `bundle` folder (default: the `bundle` folder
beside `mbench.exe`, or `--bundle <dir>`):

- `ViceHook.dll` — size 1,039,872, SHA-256 `8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c`
- `lbench-director.asi` — size 178,688, SHA-256 `2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69`
- `PresentMon-2.6.1-x64.exe` — size 980,320, SHA-256 `809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a`

The Rust constants live in `crates/mbench-vicehook/src/pin.rs` and `crates/mbench-presentmon/src/pin.rs`.
The release scripts duplicate the expected values and must be kept in sync with them and `DEPENDENCIES.md`.
When the bundle holds only `ViceHook.dll` and `lbench-director.asi`, `mbench setup install` accepts a
PresentMon that is already at its store destination (`<store_dir>\presentmon\PresentMon-2.6.1-x64.exe`)
if it is a plain file whose size and SHA-256 equal the pins; it is counted as already in place and
recorded as not created by setup (uninstall keeps it). A different file at that destination is refused
`PRESENTMON_HASH_MISMATCH` and never overwritten; with neither bundle nor destination file the refusal
is `BUNDLE_PRESENTMON_MISSING`.

Scripts in `tools\release\`:

- `make-bundle.ps1 [-TargetDir <dir>] [-ViceHook <file>] [-Director <file>] [-PresentMon <file>]`:
  sources fall back to `MBENCH_BUNDLE_VICEHOOK`, `MBENCH_BUNDLE_DIRECTOR` and
  `MBENCH_BUNDLE_PRESENTMON`; `-TargetDir` defaults to `<repo>\target\release`. Missing sources give a
  usage error (exit 2). Every source must be a plain file with the exact pinned size and SHA-256, and
  all three are verified before `<TargetDir>\bundle` is created or written. The bundle folder must be a
  plain folder; reparse points are refused. An existing destination file with identical bytes is kept;
  a different file is refused and never overwritten. Success prints one `OK:` line with the bundle path
  and the three hashes (exit 0); refusals exit 1.
- `build-release.ps1 [-TargetDir <dir>] [-ViceHook <file>] [-Director <file>] [-PresentMon <file>]`:
  runs `cargo build --release --locked -j 4 -p mbench -p mbench-ui` from the repository root (with
  `CARGO_INCREMENTAL=0`) and then `make-bundle.ps1` with the same arguments/environment, so the build
  leaves `target\release\bundle` beside `mbench.exe`.
- `make-manifest.ps1 -ZipPath <zip> -Version <X.Y.Z> [-BuildTag vX.Y.Z[-suffix]] [-MinVersion <v>]
  [-Summary <text> | -NotesFile <file>] [-NotesUrl <url>] [-OutFile <json>] [-SumsFile <file>]
  [-PublishedAt <iso-utc>] [-Unpublished] [-Force]`: hashes a release zip and writes the static update
  manifest `mbench-update/1` (default `site\public\downloads\latest.json`) plus a `SHA256SUMS` file
  beside the zip (`<sha256> *<zip name>`, same format as `checksums.ps1`). The zip name must be plain
  ASCII `*.zip`, 1 byte..256 MiB; the zip URL is fixed to
  `https://github.com/Medusa-Bench/medusa-bench/releases/download/<BuildTag>/<zip name>` when published.
  Existing output files are refused unless `-Force` is given. No network, no process, nothing uploaded.

### Build tag (`MBENCH_BUILD_TAG`)

The workspace version stays `0.1.0` (the lock gate pins it). Release builds are distinguished by a
compile-time build tag: `crates/mbench/build.rs` and `crates/mbench-ui/build.rs` read
`MBENCH_BUILD_TAG` (validated as `vX.Y.Z` or `vX.Y.Z-<suffix>`, ASCII letters/digits/dots/dashes, max 64)
and emit `cargo:rustc-env=MBENCH_BUILD_TAG=...`; unset uses the default `v0.1.0-rc1` (matches
`CHANGELOG.md`). Set it for a release build, for example `$env:MBENCH_BUILD_TAG = 'v0.1.0-rc2'`, before
`cargo build --release --locked -j 4`. `mbench-fetch` and the launcher compile the tag in and use it for
update comparison and display.

### Online fallback: `mbench-fetch`

`mbench-fetch` is a second binary target in the `mbench` crate (`crates/mbench/src/bin/mbench_fetch.rs`),
built beside `mbench.exe`. All networking code stays in that separate crate root and `winhttp.dll` is
loaded at run time from System32 only (`LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32` +
`GetProcAddress`, the module handle kept alive for the process), never statically imported. Neither
binary imports `winhttp.dll`, `wininet.dll` or `ws2_32.dll` (gates `a11_import_table_allowlist` and the
fetch import-table test). See `DEPENDENCIES.md`.

Usage:

```
mbench-fetch presentmon [--out <file>]
mbench-fetch update check [--json]
mbench-fetch update download [--out <dir/file>]
mbench-fetch --help
```

- Closed asset list: only `presentmon` ->
  `https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe`
  (size and SHA-256 from `mbench_presentmon::pin`). There is no arbitrary URL, no URL/proxy environment
  override, no credentials or cookies, and no shell.
- Default output: `<store_dir(LOCALAPPDATA)>\presentmon\PresentMon-2.6.1-x64.exe`. `--out` is validated
  as a plain fixed-drive file path (`validate_fixed_path`, dot/trailing-dot/reserved-name checks) and
  with a plain-chain check (no links/junctions/offline entries); `mbench_detect::guard` refuses
  protected launcher/package roots. Existing parent folders must be plain; missing parent folders may
  be created only at or below the user store (`mbench setup` store helpers
  `ensure_plain_dirs_under`).
- Existing destination: exact pinned size + SHA-256 -> detail line, `OK:` and exit 0. Different bytes
  -> `REFUSED FETCH_ALREADY_DIFFERENT` (exit 3), untouched.
- Download: WinHTTP session with timeouts, redirect policy `DISALLOW_HTTPS_TO_HTTP`, high logon policy,
  generic User-Agent `mbench-fetch/0.1`, HTTPS request (`WINHTTP_FLAG_SECURE`), HTTP 200 required,
  final URL (when reported) must still be HTTPS, Content-Length and stream capped at the pinned size +
  4 KiB slack (`FETCH_TOO_LARGE`), final bytes must equal the pinned size (`FETCH_SIZE_MISMATCH`) and
  SHA-256 (`FETCH_HASH_MISMATCH`). Verification happens in memory before any folder is created or any
  file is written. The verified bytes go through `mbench_setup::place_new_file`: a fresh temp file
  beside the destination (CREATE_NEW), flush/sync, then an atomic hard link to the final name (it
  fails rather than replace an existing destination, and no partial file ever appears under the final
  name) followed by removal of the temp name. Temp-name exhaustion is `FETCH_WRITE_FAILED`; a
  destination that appeared is `FETCH_ALREADY_DIFFERENT`.
- Output contract (same as `mbench setup`): detail lines, then exactly one last line, `OK: <plain
  sentence>` (exit 0) or `REFUSED <CODE>: <plain sentence>` (exit 3). Codes: `FETCH_USAGE`,
  `FETCH_ASSET_UNKNOWN`, `FETCH_OUT_INVALID`, `FETCH_HTTP_FAILED`, `FETCH_TOO_LARGE`,
  `FETCH_SIZE_MISMATCH`, `FETCH_HASH_MISMATCH`, `FETCH_WRITE_FAILED`, `FETCH_ALREADY_DIFFERENT`.

Update commands (R31; first safe increment, no self-replace):

- The manifest is a closed URL, compiled in:
  `https://medusabench.com/downloads/latest.json` (served by the website repository, which is not part
  of this repository; schema `mbench-update/1`; rules in `docs/SITE-API.md`). There is no URL, proxy or environment
  override; `--current` is not accepted. The response is capped at 64 KiB, must be readable ASCII JSON
  with only the documented fields, and is validated strictly: semver `version`, matching `build_tag`,
  UTC `published_at`, optional `summary`/`notes_url`/`min_version`, `published` (default true) and
  `files.zip` (`url`, `size` 1..=256 MiB, 64 lower-case hex `sha256`). The zip URL must be HTTPS on
  `github.com/Medusa-Bench/medusa-bench/releases/download/<build_tag>/<name>.zip` or on
  `medusabench.com/downloads/<name>.zip`. A published manifest without a zip is refused.
- `update check [--json]` fetches the manifest over HTTPS (System32-only WinHTTP loader, same session
  options as PresentMon: HTTPS redirects only, no cookies/auth, timeouts; final URL host must stay
  `medusabench.com`), compares `build_tag` with this build's `MBENCH_BUILD_TAG` using semver ordering
  (numeric parts, prerelease, natural order inside identifiers so `rc2 < rc10`), and prints
  `current:`, `latest:`, `available: yes|no`, `manual: yes|no`, `zip_url:`, `zip_size:`,
  `zip_sha256:`, `notes:`, `notes_url:` then `OK: Update <tag> is available.` or
  `OK: You are up to date.`. `--json` prints one `mbench-update-check/1` JSON detail line instead of
  those detail lines, before the same final `OK:`/`REFUSED` line. `available` is `yes` only when the
  manifest tag is newer, `published` is true and a zip is present. `manual` is `yes` when this build's
  version is below the manifest's optional `min_version` (then the launcher offers no assisted
  download). New refusals: `UPDATE_MANIFEST_INVALID`, `UPDATE_CURRENT_INVALID`.
- `update download [--out <dir/file>]` re-fetches and validates the manifest, refuses when no newer
  published update exists (`UPDATE_NOT_AVAILABLE`) or when `min_version` requires a manual download
  (`UPDATE_MANUAL`), downloads the zip with the pinned-size rules (Content-Length and stream capped at
  size + 4 KiB slack, exact size and SHA-256 checked in memory before any folder or file is created;
  `FETCH_TOO_LARGE`, `FETCH_SIZE_MISMATCH`, `FETCH_HASH_MISMATCH`), and places it with
  `place_new_file` (atomic, never overwrites a different file; an identical existing zip is
  `already in place:`). Only HTTPS is used and the final URL after redirects must be HTTPS on
  `github.com`, `release-assets.githubusercontent.com` or `objects.githubusercontent.com`. Default
  output: `<store_dir>\updates\medusa-bench-<build_tag>.zip`. `--out` naming an existing plain folder
  (or ending with a separator) places that file name inside it; otherwise it is a file path validated
  like PresentMon's `--out` (fixed drive, plain chain, protected roots refused, missing folders only
  under the user store). Detail lines: `current:`, `latest:`, `size:`, `sha256:`, `saved:` or
  `already in place:`, then `OK: Update <tag> is saved as a zip...`. It never executes or extracts the
  zip and never touches `mbench.exe`, the launcher (`MedusaBench.exe` / `mbench-launcher.exe`) or any
  program folder. The saved zip is installed by hand into a new, empty folder (or after deleting the old
  folder), never over the old folder.

Launcher update surface (System -> This PC -> Data card): one background `mbench-fetch update check`
at startup (disabled by `MBENCH_NO_UPDATE_CHECK=1`, read in `mbench-ui/src/spawn.rs`), running through
a worker slot; the card shows "Checking for updates...", "Up to date (<tag>)", "Update available:
<latest> (this build is <current>)", "Could not check for updates." or, for a manual-only update,
"Download the new zip from the release page". A "Check for updates" action is always present; when an
assisted update is available a "Download update" action runs `mbench-fetch update download` and, on
success, shows the saved path (friendly form), the close/extract/restart instruction, and an
"Open folder" action (`spawn::open_folder`). Nothing is replaced or launched. The card's App version
row shows binary version and build tag. UI tests cover parsing (`spawn.rs`), slot/collect wiring,
rendering and the three-size audit.

One-click install flow (backend contract used by the launcher): try the `bundle` folder beside
`mbench.exe` first (`mbench setup install --bundle <app>\bundle`); if it refuses with
`BUNDLE_PRESENTMON_MISSING` (the bundle is absent or lacks PresentMon), run `mbench-fetch presentmon`
(with `--out` set to the configured PresentMon path if the store path is not the default), then run
`mbench setup install --bundle <app>\bundle` again: the verified PresentMon now at the store
destination is accepted as already in place. Never copy files by hand.

### EXE icon resource

`mbench.exe`, `mbench-fetch.exe` and `mbench-launcher.exe` embed the Medusa icon from
`crates/mbench-ui/assets/app-icon.ico` (the same file the launcher loads at run time) through the shared
`crates/mbench-ui/assets/app-icon.rc` (`1 ICON "app-icon.ico"`). On Windows builds the package-root
build scripts `crates/mbench/build.rs` (`mbench`, `mbench-fetch`) and `crates/mbench-ui/build.rs`
(`mbench-launcher`) compile that resource with the Windows SDK `rc.exe` into `OUT_DIR/app-icon.res` and
pass the `.res` to the linker with `cargo:rustc-link-arg-bin`; no Cargo dependency, `Cargo.toml` line or
`Cargo.lock` entry is involved. `rc.exe` is the only writer; the build scripts write nothing into the
checkout. Non-Windows targets skip the resource step.

`rc.exe` is located without using `PATH`, in this order:

1. `MBENCH_RC`: an absolute path to an existing file; lets a release pin the exact tool;
2. `%WindowsSdkDir%` + `%WindowsSDKVersion%` (`<dir>\bin\<version>\x64\rc.exe`);
3. the SDK version derived from `%LIB%` / `%INCLUDE%` segments under
   `Windows Kits\10\{lib,include}\<version>`;
4. a scan of `%ProgramFiles(x86)%\Windows Kits\10\bin\*\x64\rc.exe`, then
   `%ProgramFiles%\Windows Kits\10\bin\*\x64\rc.exe`, preferring `10.0.19041.0` (the Director SDK pin in
   `tools\director\build.cmd`) and otherwise the highest version.

If `MBENCH_RC` is set to anything other than an existing absolute file, or no `rc.exe` is found, the
build fails with a plain message; there is no icon-less fallback (MSVC linking needs the Windows SDK
anyway). Install the Windows 10/11 SDK, or set `MBENCH_RC` to the full path of `rc.exe`. The resource is
rebuilt when the `.rc`, the `.ico` or the lookup environment changes.

### Release zip layout

Since 0.1.1 the zip holds one program. Its top folder `MedusaBench\` contains only:

- `MedusaBench.exe`: the launcher (`make-release.ps1` copies the built `mbench-launcher.exe` under this
  name; the cargo binary keeps its name, so a build folder still has `mbench-launcher.exe`)
- `README.txt`: start `MedusaBench.exe`; where the licences and docs are
- `app\`: everything below

The mapping and the layout check are in `tools\release\release-layout.ps1`. Every program finds its
app root by one rule (`mbench_sweep::paths::resolve_app_root`) that accepts exactly three shapes and
never looks in a parent folder: (a) `app\` beside the launcher when `app` is a plain folder holding a
plain `mbench.exe`, `packs\` and `tools\run-test.ps1` (this wins over a stale flat folder around it;
an `app` folder that lacks its files is refused, never mixed with another layout); (b) the program's
own folder when it holds `packs\` and `tools\run-test.ps1` (the runner and helper inside `app\`, or a
flat 0.1.0 folder); (c) a source checkout: the exe sits in `<checkout>\target\release` or
`target\debug`, and `<checkout>` holds `packs\`, `tools\run-test.ps1` and a `Cargo.toml` with a
`[workspace]` table. A drive or share root is never a root. The launcher's runner
(`args::mbench_exe_in`) follows the shape: `app\mbench.exe`, the `mbench.exe` beside it, or for a
checkout only the build beside the launcher or `target\release\mbench.exe`. `tools\run-test.ps1`
uses the same marker (`Get-MbenchExeDecision`): the checkout's `target\release\mbench.exe` only when
the folder above `tools\` has that `Cargo.toml`, else `mbench.exe` beside `tools\`. `mbench.exe` and
`mbench-fetch.exe` in `app\` find packs, tools, the
bundle and each other beside their own image. `app\` holds, beside each other:

- `mbench.exe`, `mbench-fetch.exe` (test helpers such as `mbench-sleeper.exe` are never included)
- `bundle\` (the three pinned tools: `ViceHook.dll`, `lbench-director.asi`, `PresentMon-2.6.1-x64.exe`,
  each verified against its pinned size and SHA-256 before packaging)
- `packs\`: only the entries `packs\ship-list.txt` names (the packs the launcher can start and the pack data
  licence; read by `tools\release\ship-packs.ps1`, tested by `mbench-ui` and `crates\mbench\tests\release_dlls.rs`),
  `tools\run-test.ps1`
- `crates\mbench-runtime\profiles\*.json` (all runtime profile JSON files)
- `README.md`, `LICENSE`, `NOTICE`, `THIRD-PARTY-LICENSES.md`, `CHANGELOG.md`, `DEPENDENCIES.md`,
  `docs\METHOD.md`
- `licenses\` (licence texts of the bundled tools and of the projects scene pack positions come from, from
  `tools\release\notices\` and `director\LICENSE`;
  `make-release.ps1` refuses to build without them)

`tools\release\make-release.ps1 -Tag vX.Y.Z` builds `dist\MedusaBench-<version>-windows.zip` (the tag without the `v`, for example `MedusaBench-0.1.0-windows.zip`) with an
outer `MedusaBench\` folder and writes `SHA256SUMS` (`<zip sha256> *<zip name>`) beside the zip, outside
the staged release folder. `-SkipBuild` uses the exes/bundle already in `-TargetDir`/`-BundleDir`;
`-DryRun` verifies the inputs and prints the planned file list without writing. Its build step
(`build-release.ps1`) remaps the user profile, `CARGO_HOME`, `RUSTUP_HOME` and checkout paths with
`--remap-path-prefix`, and `make-release.ps1` refuses exes that still hold the Windows user name or
profile path (so `-SkipBuild` needs exes from `build-release.ps1`, not from a plain `cargo build`). The tag must match the
workspace version in `Cargo.toml` (suffix allowed, for example `v0.1.0-rc1`) and `CHANGELOG.md` must have
a `## <tag without v>` entry. `tools\release\checksums.ps1` still produces a per-file list of a local
release folder if needed.

`tools\run-test.ps1` looks for `mbench.exe` at `..\target\release\mbench.exe` (checkout) and falls back to
`..\mbench.exe` (flat release). Nothing in a release depends on the build machine's paths.

### CI, release and public-repo tooling

- `.github/workflows/ci.yml` (push/pull request to `master`, `permissions: contents: read`,
  `windows-latest`): installs Rust 1.100.1 with clippy, sets `CARGO_INCREMENTAL=0`, runs
  `cargo build --release --locked -j 4`, `cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings`,
  `cargo test --workspace --no-fail-fast --exclude mbench-sweep --locked -j 4`,
  `tools\run-test-probes.ps1` and `tools\clean-profile-e2e.ps1 -Synthetic -ReleaseDir target\release`
  (fake-profile end-to-end cases, no real game binary or bundle needed). A cheap `ubuntu-latest` hygiene job runs
  `tools\release\check-diff-hygiene.ps1` (tracked binary/log/env guard plus secrets and personal paths in
  the added lines of the diff). The Director suite (`tools\director\test.cmd`) needs the owner-local
  pinned MSVC 2019 BuildTools, SDK 10.0.19041.0, `C:\lbench-build` (ViceHook source tree) and an offline
  double build; CI cannot run it and prints an explicit warning when `director/` changes.
- There is no `rust-toolchain.toml`: the local rustup toolchain is named `stable` (version 1.100.1), so a
  pinned file naming `1.100.1` would trigger a rustup download on every local cargo invocation; CI and
  the release workflow install 1.100.1 explicitly instead.
- `.github/workflows/release-draft.yml` (push tag `v*` or `workflow_dispatch` with `tag`): job
  `draft-release` in `environment: release` with job-scoped `permissions: contents: write`; verifies the
  tag matches `Cargo.toml` + `CHANGELOG.md`, runs the gates with `MBENCH_BUILD_TAG` set, obtains the
  pinned bundle inputs, runs `make-release.ps1` and creates a **draft** GitHub Release with the zip and
  `SHA256SUMS` via the `gh` CLI. It never publishes; the owner reviews, signs offline if a minisign key
  exists, and clicks Publish. Bundle inputs are fail-closed and can come from environment variables
  `MBENCH_BUNDLE_VICEHOOK_URL`, `MBENCH_BUNDLE_DIRECTOR_URL` and `MBENCH_BUNDLE_PRESENTMON_URL` (owner
  artifact https URLs; optional secret `MBENCH_BUNDLE_FETCH_TOKEN` for private URLs) or, for small
  payloads under GitHub's 48 KB secret limit, base64 environment secrets
  `MBENCH_BUNDLE_VICEHOOK_B64`, `MBENCH_BUNDLE_DIRECTOR_B64`, `MBENCH_BUNDLE_PRESENTMON_B64`. When no
  PresentMon input is set the workflow downloads the official pinned
  `https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe`.
  `make-bundle.ps1` verifies all three pins. Secret values are never printed (only env var names).
- `tools\release\make-manifest.ps1 -OutFile <json>` writes the update manifest `latest.json` (for the
  website repository) and `SHA256SUMS` after a release is published;
  `tools\release\make-release.ps1 -ManifestOutFile <json>` can call it on a built zip (optional).
- `tools\release\check-public-tree.ps1 [-Path <checkout>]` scans a git tree for public-release problems:
  excluded internal paths, tracked binary/log/env files, secret-looking strings, personal paths/handles,
  and old names in user-facing files (warnings). `docs\PUBLIC-REPO-CUTOVER.md` is the maintainer's
  cutover procedure.

### Clean-profile end-to-end check (RB10)

`tools\clean-profile-e2e.ps1 -GameSource <larp package folder> [-ReleaseDir <dir>] [-Keep]`
`tools\clean-profile-e2e.ps1 -Synthetic [-ReleaseDir <dir>] [-SkipInstall] [-Keep]`

Creates a fresh temp user profile (`LOCALAPPDATA`, `USERPROFILE`, `APPDATA`, `HOME`, `TEMP`), copies
the release exes, `bundle` (when present), `packs`, `tools\run-test.ps1` and the runtime profiles into
a temp app folder, and checks in order (the source may be `target\release` or an extracted release
folder):

1. `mbench setup status --json`: `first_run` true, defaults under the clean store.
2. `mbench setup make-copy --from <GameSource>`: creates `<clean store>\bench-copy`.
3. `mbench setup install --bundle <app>\bundle`.
4. `mbench setup status --json`: copy `ready`, tools `installed` + `verified`, PresentMon `ok`.
5. Installed tool files on disk match the pinned sizes and SHA-256 values.

`-Synthetic` needs no real game binary: the script builds a minimal larp package fixture
(`bin\larp.exe`, `BUILD.txt`, `game-dir.txt`, dummy title exe, settings/saves) and runs the
fake-profile cases: S1 absent config -> store defaults and clean-profile `mbench recover` no-op; S2
fresh marked copy without saves -> status shows copy `ready` and `first_start_todo: true`, recover exits
0 before and after simulated first-start saves/settings; S3 missing bundle -> plain `REFUSED` line and
nothing installed, plus the pinned install/hash flow when a complete bundle is staged; S4 profile root
with spaces, an apostrophe and a non-ASCII character; S5 persisted `scan-roots.txt` finds a stub
portable runner (never launched). In synthetic mode steps 3-5 run only when the release folder carries
a complete pinned `bundle` (CI runs synthetic mode without one and tests the missing-bundle refusal).

It refuses main-install style `-GameSource` paths, never writes outside its temp folder (and never to
the game source), and removes the temp folder unless `-Keep` is given. Exit codes: 0 ok, 1 check failed,
2 usage/bad arguments. CI runs the `-Synthetic` flow on the `windows-latest` job. The
`no_dev_assumptions` gate in `crates/mbench/tests/gates.rs` locks the shipped source and
`tools/run-test.ps1` against dev-PC paths, including split PowerShell string pieces (any spacing or
backtick/`+` continuation), nested `concat!`/array literals and comment/blank lines inside
`env!("CARGO_MANIFEST_DIR")`.
