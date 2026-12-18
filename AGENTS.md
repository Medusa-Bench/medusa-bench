# Rules for contributors and AI agents

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

These rules apply to every human contributor and every AI coding agent working in this repository.
`CONTRIBUTING.md`, `docs/DEVELOPMENT.md`, `docs/RELEASE-CHECKLIST.md`, `DEPENDENCIES.md` and
`SECURITY.md` hold the details; where they are more specific, follow them.

## What the project is

Medusa Bench (program `mbench`) is an open-source, automated PC benchmark for community game runtimes
on Windows. It is a Rust workspace (`crates/mbench-*`: command line `mbench.exe`, launcher
`mbench-launcher.exe` (shipped as `MedusaBench.exe`), update helper `mbench-fetch.exe`), an in-game C plugin called the Director
(`director/`, loaded by ViceHook), scene packs (`packs/`), runtime profiles, release tooling
(`tools/release/`) and the community bot/server configuration (`community/`). Older file, schema and
plugin names may still say `lbench`; those legacy formats are kept on purpose and are still read. The
results website (medusabench.com) is maintained in its own repository and is not part of this one;
`docs/SITE-API.md` describes its public API.

## Hard rules (never break)

1. **Never touch a user's real game install or real saves.** Game tests run only on a disposable test
   copy made for testing. Code must refuse to read from, write to or launch the play install, and must
   keep every existing refusal.
2. **After every game launch or crash, run `mbench recover`.** It restores backed-up saves and settings.
3. **Never compile (`cargo build` / `cargo test`) while a game is running.**
4. **No secrets** in code, logs, fixtures, issues or commits: no tokens, keys, webhook URLs or
   passwords. Refer to secrets by environment variable name only (for example `CLOUDFLARE_API_TOKEN`);
   never print their values.
5. **No game spoilers** in code, docs, commits or reports: no story, map or scene descriptions.
   Results are numbers only.
6. **Legal:** never host, mirror or link game files, third-party runtime or fork build binaries, or
   repositories that were taken down. Point only to developers' own official pages.
7. **No downloading or running untrusted binaries.** Exactly three third-party files are used, each
   pinned by size and SHA-256: ViceHook (`ViceHook.dll`), the Director (`lbench-director.asi`) and
   PresentMon 2.6.1 (`PresentMon-2.6.1-x64.exe`). The pins live in
   `crates/mbench-vicehook/src/pin.rs`, `crates/mbench-presentmon/src/pin.rs`, `DEPENDENCIES.md`,
   `tools/release/make-bundle.ps1` and `$vhDirectorPin` in `tools/run-test.ps1`; keep them in sync.
   Never bypass or weaken a pin check.

## Development method

- **One branch per change**, made from `master` (a git worktree per branch is recommended). Merge into
  `master` with a merge commit (`git merge --no-ff`). Never force-push; never rewrite published history.
- **Cargo:** always `--locked -j 4`, with `CARGO_INCREMENTAL=0`. `Cargo.lock` is committed.
- **Gates before merging** (all must pass):
  - `cargo build --release --locked -j 4`
  - `cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings`
  - `cargo test --workspace --no-fail-fast --exclude mbench-sweep --locked -j 4`
  - `tools\run-test-probes.ps1` under both Windows PowerShell and PowerShell 7 when `tools/` or any run
    or launch path changed
  - `tools\clean-profile-e2e.ps1 -Synthetic` (repeatable clean-profile setup check in a temporary
    profile; `-GameSource <package>` for the full check after building the release and its bundle)
  - when `director/` changes: the double build `tools\director\build.cmd` (both builds byte-identical),
    `tools\director\test.cmd`, and the pin trio update (`pin.rs`, `DEPENDENCIES.md`, `$vhDirectorPin`
    in `tools\run-test.ps1`)
- **Commits:** one logical change per commit, a clear message, and a `Co-Authored-By` line when an AI
  agent wrote the change. Update `CHANGELOG.md` for user-visible changes.
- **Scripted edits:** keep line endings as they are (binary mode in scripts) and check
  `git diff --stat` before committing.
- **Compatibility:** no hard-coded user paths; tolerate unknown versions ("untested" instead of
  failing); fail safe; test with several runtime layouts and a "different PC" layout; stage the plugin
  only for the run that needs it.

## Security-sensitive surfaces

Changes to these need a focused review and the re-checks listed:

- **Director natives, plan format and caps** (`director/`, `crates/mbench-pack/`): keep every bound and
  cap check; Director double build, `test.cmd` and pin trio as above.
- **Launch path** (`tools/run-test.ps1`, run and spawn code): keep the test-copy-only refusals; run the
  probes under both shells.
- **Pins and ACLs** (`pin.rs` files, `manifest/`, bundle scripts): the pin trio stays in sync; a
  missing or wrong file must fail closed.
- **Update helper and launcher update links** (`crates/mbench/src/bin/mbench_fetch.rs`,
  `crates/mbench-ui/src/spawn.rs`, `tools/release/make-manifest.ps1`): HTTPS only, host allow-list,
  exact-case repository release path, size and SHA-256 checks, no redirects outside the allowed hosts;
  the zip is never run or extracted. Change all three together with their tests.
- **Release tooling and CI** (`tools/release/`, `.github/`): no new secrets, no wider permissions, no
  automatic publishing.

## Privacy

- No hard-coded user paths, user names, machine names or personal handles in code, tests or docs.
- Fixtures use neutral synthetic data only (made-up user and folder names); never real logs, saves
  or settings files.
- Before any push to the public repository, `tools\release\check-public-tree.ps1` must report
  **0 errors**; review every warning.
- Internal plans, working notes and run data stay outside the repository (see `.gitignore`).

## Releases

- Only a maintainer publishes a release, by explicit decision. Automation never publishes: the release
  workflow creates a **draft**, the maintainer reviews it and clicks Publish.
- Tag, title, file names and publishing follow "Release naming and publishing rules" in
  `docs/RELEASE-CHECKLIST.md` (in short: tag `vX.Y.Z`, `-rcN` only for test builds; title
  `Medusa Bench X.Y.Z`; exactly `MedusaBench-X.Y.Z-windows.zip` and `SHA256SUMS`). Releases are built
  from the tagged commit with the release script; until the release job's settings are complete the
  maintainer runs that script on their own PC.
- Steps (details in `docs/RELEASE-CHECKLIST.md` and `docs/PUBLIC-REPO-CUTOVER.md`):
  `tools\release\make-release.ps1 -Tag <tag>` builds the portable zip and `SHA256SUMS` with the licence
  texts (`LICENSE`, `THIRD-PARTY-LICENSES.md`, bundled tool and crate licences); after publishing,
  `tools\release\make-manifest.ps1` writes the update manifest `latest.json` (pass `-OutFile`; the
  website repository serves it at `https://medusabench.com/downloads/latest.json`).
- Local candidates (`-LocalCandidate`, a version or zip name with `.local`) are never published;
  `make-manifest.ps1` refuses them.
- Every release asset has a SHA-256 in `SHA256SUMS`; sign it offline when a signing key exists.
- The zip is reproducible (ordinal entry order, fixed entry times); a rebuild from the same commit must
  give the same bytes. The Director build is reproducible too (double build).
- Never reuse a tag, never delete published assets; roll back as `docs/RELEASE-CHECKLIST.md` says.

## CI

- `.github/workflows/ci.yml` (push and pull request to `master`): hygiene guard and the Windows build,
  clippy, tests and probes. Read-only permissions, no secrets.
- `.github/workflows/release-draft.yml` (a pushed `v*` tag or manual start): runs behind the `release`
  environment with a required maintainer reviewer, re-checks the pinned bundle inputs and creates a
  draft release. Only this job gets `contents: write` and the bundle input secrets.
- The website has its own repository and its own deployment; nothing in this repository deploys it.
- Workflows get only the secrets they need, keep `contents: read` by default, and never publish a
  release without a manual approval.

## Reporting

- Say exactly what was tested in-game (on a test copy) and what was checked only by tests or builds.
- Never call something working without a real run; "passes checks" is not "works".
- Results are numbers only. Keep reports short and honest about what is untested.
