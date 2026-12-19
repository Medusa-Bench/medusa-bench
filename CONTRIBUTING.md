# Contributing to Medusa Bench

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Thanks for helping. This guide is for developers building, testing and releasing the launcher and host
tool. The hard rules below apply to every change. `docs/DEVELOPMENT.md` describes the crates, CLI
commands and release tooling; `DEPENDENCIES.md` lists dependencies and pinned hashes.

## Hard rules

- **Never touch your real game install or real saves.** Game launches and game-tree writes happen only
  in a separate benchmark copy. The setup wizard reads the play install; it never writes in it. Test
  copy only.
- **After every game launch or crash, run `mbench recover`.** Never run `cargo` (build/test) while the
  game is running.
- **No secrets:** never print, store or commit tokens, keys or webhooks. Name environment variables only.
- **No game spoilers:** no story, mission, map or scene descriptions in code, docs, commits or issues.
  Results are numbers only.
- **No untrusted binaries:** use only the pinned artifacts (ViceHook, Director, PresentMon 2.6.1) and
  their recorded hashes in `crates/mbench-vicehook/src/pin.rs`, `crates/mbench-presentmon/src/pin.rs`
  and `DEPENDENCIES.md`. Never add a download from a mutable URL, and never commit game, launcher or
  runtime binaries, dumps, saves, logs or `fixtures-private/`.
- **Security-sensitive surfaces** (Director natives, plan format and caps, the `tools\run-test.ps1`
  launch path, pins and ACLs, `tools\release\`, `.github\`, `mbench-fetch`): keep every bound check;
  after a Director change run the double build (`tools\director\build.cmd`, byte-identical),
  `tools\director\test.cmd`, and update the pin trio (`pin.rs`, `DEPENDENCIES.md`, `$vhDirectorPin` in
  `tools\run-test.ps1`). That suite needs the owner-local pinned MSVC 2019 BuildTools, SDK 10.0.19041.0
  and ViceHook source tree; hosted CI flags `director/` changes but cannot run it.
- **Publishing:** tags, releases and deployments are maintainer-only. Do not publish, release, deploy or
  push a release tag without the maintainer's explicit OK.

## Issues and pull requests

- **Bugs:** use the bug report template. Attach a bug bundle from "Create bug bundle" in the launcher or
  `mbench bugbundle <run folder>` after checking it contains no personal data, paths, saves or game
  files. No story spoilers.
- **Feature requests:** use the feature request template; describe the problem before the proposal.
- **Security problems:** report privately as described in `SECURITY.md`; never open a public issue.
- **Pull requests:** one focused change per PR; fill the PR template; include evidence (which gates
  passed, what was tested in-game on a test copy and what was not verified), score/comparability impact,
  and save-safety/privacy impact. Green CI (`.github/workflows/ci.yml`) and a maintainer review are
  required; master is protected and tags `v*` are maintainer-only. No self-approval. Update
  `CHANGELOG.md` for user-visible changes. Contributions are licensed GPL-3.0-or-later (Director: MIT;
  packs: CC BY 4.0).
- Labels used for triage: `bug`, `enhancement`, `triage`, `needs-bugbundle`, `needs-info`, `security`,
  `director`, `release`, `site`, `bot`, `pack`, `documentation`, `good first issue`, `help wanted`.

## Dev setup

You need Windows 11 (64-bit), a recent stable Rust toolchain (MSVC target; CI installs Rust 1.100.1) and
a C compiler for the Director (see `director/README.md`). Build with the committed lock file:

```powershell
$env:CARGO_INCREMENTAL = '0'
cargo build --release --locked -j 4
```

Always use `--locked -j 4` and `CARGO_INCREMENTAL=0`. `Cargo.lock` is committed and its package set is
frozen for slices unless explicitly agreed: do not add registry crates for ordinary work. Internal
crates are in `crates/mbench-*`; the Director is in `director/`; Windows-only `windows` crate features
must be listed in `DEPENDENCIES.md`.

The Windows build embeds the app icon into the three release exes with the Windows SDK `rc.exe`,
looked up via `MBENCH_RC`, the SDK environment variables and the standard Windows Kits folders (`PATH`
is not used; `Cargo.toml` and `Cargo.lock` are unchanged). An invalid `MBENCH_RC` or a missing
`rc.exe` stops the build with a plain message; set `MBENCH_RC` to pin `rc.exe`. See
`docs/DEVELOPMENT.md`.

## Build and gates

Before merging any change, run from the repository root:

```powershell
$env:CARGO_INCREMENTAL = '0'
cargo build --release --locked -j 4
cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings
cargo test --workspace --no-fail-fast --exclude mbench-sweep --locked -j 4
```

CI runs the same gates on `windows-latest` for every push and pull request to `master`, plus
`tools\run-test-probes.ps1` and a hygiene job (tracked binaries/logs/env, secrets and personal paths in
the diff). Also run locally, when the change touches the relevant area:

- `tools\run-test-probes.ps1` when `tools/` or run paths changed;
- `tools\director\test.cmd` when `director/` changed (owner-local pinned toolchain, test copy only);
- `tools\clean-profile-e2e.ps1 -GameSource <package>` (after building the release and its bundle) for
  the repeatable clean-profile setup check. It uses only a temp profile and never touches a main
  install or real saves.

Close `mbench-launcher.exe` before rebuilding: Windows locks the running exe, so `cargo build` cannot
replace it until the launcher is closed.

## Worktrees, branches and commits

- Put each change on its own branch in its own worktree:

  ```powershell
  git worktree add ..\wt-<name> -b <name> master
  ```

- Keep the main checkout clean; do not edit another worktree. Merge back with `--no-ff`.
- Before pushing, always `git fetch` and merge `origin/master`. Never force-push.
- Write conventional commit messages (`feat(...)`, `fix(...)`, `docs(...)`, ...) and end them with a
  `Co-Authored-By:` line for your model.
- Do not commit logs, saves, personal files or anything matching `.gitignore` (see
  `crates/mbench/tests/gates.rs` repo hygiene).

## Release bundle (F9/RB4)

The setup wizard's `setup install` stages the pinned tools from a `bundle` folder beside `mbench.exe`.
The release build creates it in one command:

```powershell
tools\release\build-release.ps1
```

This runs `cargo build --release --locked -j 4 -p mbench -p mbench-ui` and then
`tools\release\make-bundle.ps1`. `make-bundle.ps1` can also be run alone:

```powershell
tools\release\make-bundle.ps1 [-TargetDir <dir>] -ViceHook <file> -Director <file> -PresentMon <file>
```

Missing source parameters fall back to `MBENCH_BUNDLE_VICEHOOK`, `MBENCH_BUNDLE_DIRECTOR` and
`MBENCH_BUNDLE_PRESENTMON`. The default target is `<repo>\target\release`, so the bundle lands at
`target\release\bundle`. Each source must be a plain file with the exact pinned size and SHA-256:

| File | Size (bytes) | SHA-256 |
|---|---:|---|
| `ViceHook.dll` | 1,039,872 | `8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c` |
| `lbench-director.asi` | 178,688 | `2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69` |
| `PresentMon-2.6.1-x64.exe` | 980,320 | `809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a` |

The script verifies all three sources before creating or writing anything. It refuses on a hash/size
mismatch, refuses reparse points, creates `<TargetDir>\bundle` as a plain folder, never overwrites a
destination that exists with different bytes (identical existing files are fine), and re-hashes the
final bundle files against the pins before printing `OK:`. The pins are duplicated in the script; keep
them in sync with the Rust pin constants and `DEPENDENCIES.md`.

`mbench setup install` (and the launcher's one-click tool install) uses the bundle beside `mbench.exe`
by default. The working one-click flow with a bundle that lacks PresentMon is: run
`mbench setup install --bundle <bundle>` (it refuses `BUNDLE_PRESENTMON_MISSING`), run
`mbench-fetch presentmon` (it writes the verified pinned file to the store destination), then run
`mbench setup install --bundle <bundle>` again. On the second run the pinned PresentMon already at
`<store_dir>\presentmon\PresentMon-2.6.1-x64.exe` is accepted and reported as already in place; a
different file there is refused `PRESENTMON_HASH_MISMATCH` and never overwritten, and with neither
bundle nor destination file the refusal stays `BUNDLE_PRESENTMON_MISSING`. The pre-existing PresentMon
is recorded as not created, so uninstall leaves it in place.

## Online dependency fetch (RB12)

`mbench-fetch` is a separate helper binary (same cargo package as `mbench`) for installing a pinned
dependency from its official source when no bundle is present:

```powershell
mbench-fetch presentmon [--out <file>]
```

- The asset list is closed: only `presentmon` (PresentMon 2.6.1) from
  `https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe`.
  There is no URL, proxy or environment override and no credentials or cookies.
- Default output: `<store_dir(LOCALAPPDATA)>\presentmon\PresentMon-2.6.1-x64.exe`. `--out` must be
  an absolute path on a local fixed drive with plain components; missing parent folders are created
  only under the user's store. Protected launcher/package roots are refused.
- If the destination already exists as the exact pinned file, it prints `OK:` and exits 0. A
  different file is refused (`FETCH_ALREADY_DIFFERENT`) and never overwritten.
- Download uses WinHTTP over HTTPS only: `winhttp.dll` is loaded at run time from System32 only
  (`LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32` + `GetProcAddress`), never statically
  imported. It follows HTTPS redirects only (an HTTPS to HTTP redirect is refused), requires HTTP
  200, has timeouts and a byte cap, verifies exact size and SHA-256 before writing, then writes a
  fresh temp file beside the destination, flushes it, and atomically hard-links it into place under
  the final name (fails if the destination exists) before removing the temp name.
- Output ends with `OK: ...` (exit 0) or `REFUSED <CODE>: ...` (exit 3), for example
  `FETCH_ASSET_UNKNOWN`, `FETCH_OUT_INVALID`, `FETCH_HTTP_FAILED`, `FETCH_TOO_LARGE`,
  `FETCH_SIZE_MISMATCH`, `FETCH_HASH_MISMATCH`, `FETCH_WRITE_FAILED`, `FETCH_ALREADY_DIFFERENT`.
- `mbench-fetch upload --file <path> ...` is the only command that sends anything: 1 to 6 result
  files from the runs folder, to fixed `https://medusabench.com` paths, after browser approval
  (`UPLOAD_*` refusal codes; output contract in `docs/SITE-API.md`). The launcher and
  `crates/mbench-submit` stay free of network code.
- Network code lives only in `crates/mbench/src/bin/mbench_fetch.rs`. Neither `mbench.exe` nor
  `mbench-fetch.exe` may import `winhttp.dll`, `wininet.dll` or `ws2_32.dll` (gate
  `a11_import_table_allowlist` and the fetch import-table test). See `DEPENDENCIES.md`.

## Clean-profile end-to-end check (RB10)

After building the release and bundle, run the headless clean-profile flow against a small package
fixture (not the real multi-gigabyte copy):

```powershell
tools\clean-profile-e2e.ps1 -ReleaseDir target\release -GameSource <package folder> [-Keep]
tools\clean-profile-e2e.ps1 -ReleaseDir target\release -Synthetic [-Keep]   # no real game binary needed
```

It creates a fresh temp `LOCALAPPDATA` / `USERPROFILE` / `APPDATA` / `HOME` / `TEMP`, copies the
release exes and bundle into a temp app folder, then checks `setup status --json` (clean first run),
`setup make-copy --from <source>`, `setup install --bundle`, the Ready status, and the installed
SHA-256 hashes on disk. `-Synthetic` builds a minimal `bin\larp.exe` + `BUILD.txt` fixture and runs the
fake-profile cases: absent config -> store defaults, recover on a clean profile, fresh marked copy
without saves (copy ready, first-start to-do, recover exit 0), missing bundle refusal, a profile root
with spaces/apostrophe/non-ASCII, and a persisted `scan-roots.txt` stub runner (never launched); pinned
tool install/hash steps run when the release folder has a complete `bundle` (skipped with `-SkipInstall`
or when absent, as in CI). CI runs the `-Synthetic` flow on the `windows-latest` job. Use `-Keep` to
inspect the temp folder.

## Packaging and releases

- `tools\release\make-release.ps1 -Tag vX.Y.Z` builds the portable release zip
  (`MedusaBench-<version>-windows.zip`, the tag without the `v`) and `SHA256SUMS`; `-SkipBuild` uses existing exes, `-DryRun` lists
  and verifies inputs without writing.
- `.github/workflows/release-draft.yml` runs on pushed `v*` tags (or manual dispatch), verifies the tag
  against `Cargo.toml` and `CHANGELOG.md`, runs the gates, packages the zip and creates a **draft**
  GitHub Release only. It never publishes; the maintainer reviews and publishes manually.
- `docs/RELEASE-CHECKLIST.md` is the release procedure. `tools\release\check-public-tree.ps1` scans a
  checkout for public-release hygiene problems; `docs/PUBLIC-REPO-CUTOVER.md` lists the maintainer's
  public repository cutover steps.
