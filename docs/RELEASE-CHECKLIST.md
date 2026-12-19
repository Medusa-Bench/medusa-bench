# Release checklist

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

For Medusa Bench (program `mbench`; formerly `lbench`). Work top to bottom. Do not push a release tag,
publish or sign anything without the maintainer's go-ahead. No game, launcher or runtime binaries are
ever attached to a release; the only third-party binaries are the pinned tools in `bundle\` (ViceHook,
Director, PresentMon).

## Release naming and publishing rules

These rules are short on purpose. Every release follows them; the release job and the release tools
check them where they can.

- **Tag.** A real release is `vX.Y.Z` (for example `v0.1.0`). A test build is `vX.Y.Z-rcN` (for
  example `v0.1.0-rc6`). No other tag form. Never reuse a tag.
- **Test builds.** `-rcN` is only for test builds. A test build is always a pre-release. A plain
  `vX.Y.Z` is a normal release.
- **Title.** `Medusa Bench X.Y.Z`: the tag without the leading `v`, nothing else (for example
  `Medusa Bench 0.1.0` or `Medusa Bench 0.1.0-rc6`).
- **Files.** A release has exactly two files: `MedusaBench-<version>-windows.zip` and `SHA256SUMS`.
  `<version>` is the tag without the leading `v` (for example `MedusaBench-0.1.0-windows.zip`,
  `MedusaBench-0.1.0-rc6-windows.zip`). The folder inside the zip is `MedusaBench\`.
- **Who makes it.** Only the release job (`.github/workflows/release-draft.yml`, started by pushing
  the tag) makes a release, always as a draft. Never make a release by hand, so the tagged commit
  shows only green checks. If the job fails before it makes the release (for example missing bundle
  inputs), fix the cause and run the job again for the same tag; a code fix needs a new tag.
- **Who publishes.** The owner reviews the draft and clicks **Publish release**. Automation never
  publishes.
- **Update manifest.** The website's `latest.json` changes only after the release is published. Build
  it with `tools\release\make-manifest.ps1` from the exact zip downloaded from the published release.
- **No changes after publishing.** Never replace or delete the files of a published release. Fix a
  mistake with a new version.
- **New version.** To bump the version, change:
  - `[workspace.package] version` in `Cargo.toml`;
  - `DEFAULT_BUILD_TAG` in `crates/mbench/build.rs` and `crates/mbench-ui/build.rs` (only when the
    `X.Y.Z` part changes, not for a new `-rcN`);
  - `Cargo.lock` (its path-package entries follow the workspace version; the lock gate in
    `crates/mbench/tests/gates.rs` compares them at the workspace version); for a MINOR or MAJOR bump also the
    `version = "0.1.0"` of the path dependencies in the crates' `Cargo.toml` files;
  - `CHANGELOG.md`: a `## <version>` entry (written at release time).

## 1. Version

- [ ] Pick the tag `vX.Y.Z` (test build `vX.Y.Z-rcN`; see the rules above). MAJOR: score formula,
      share schema or comparability break. MINOR: new launcher, scene or feature. PATCH: fix.
- [ ] Workspace version: `[workspace.package] version` in `Cargo.toml` and `Cargo.lock` (for example
      `0.1.2`). The tag base (`v0.1.2-rc1` -> `0.1.2`) must equal that version; bumping it changes only the
      path-package entries in `Cargo.lock` (refresh them offline with `cargo update -w --offline`). Release builds are distinguished by
      the compile-time tag: set `$env:MBENCH_BUILD_TAG = 'v0.1.0-rc1'` before building (CI sets it).
- [ ] Check that pack ids and versions are unchanged unless the pack data changed.
- [ ] Update `CHANGELOG.md`: add a `## <tag without v>` entry (for example `## 0.1.0-rc1`) with Added /
      Changed / Fixed / Known issues. The release workflow refuses a tag without this heading.
- [ ] Spoiler check on all release text (no story, mission or map details).

## 2. Build and test

- [ ] Clean tree on the release commit. `Cargo.lock` unchanged unless intended.
- [ ] `cargo build --release --locked -j 4` (Rust 1.100.1; `CARGO_INCREMENTAL=0`; `MBENCH_BUILD_TAG` set).
- [ ] `cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings`.
- [ ] `cargo test --workspace --no-fail-fast --exclude mbench-sweep --locked -j 4` (the long sweep test
      runs on the owner's machine, not in CI).
- [ ] `tools\run-test-probes.ps1`.
- [ ] `tools\clean-profile-e2e.ps1 -Synthetic -ReleaseDir target\release` (fake-profile cases, no real
      game binary; CI also runs this on `windows-latest`), and with `-GameSource` against a small package
      fixture when a real package is available.
- [ ] Director (when `director/` changed): reproducible double build (`tools\director\build.cmd`,
      byte-identical), pinned hash matches, AddressSanitizer suite via `tools\director\test.cmd` passes
      (owner-local pinned toolchain only).
- [ ] Privacy self-test and `idscan` pass on a sample report and bug bundle.
- [ ] Smoke run on the supported setup, in a test copy only. Never on the main install; run
      `mbench recover` afterwards.

## 3. Package, hashes and signing

- [ ] Prepare the pinned bundle inputs (`ViceHook.dll`, `lbench-director.asi`,
      `PresentMon-2.6.1-x64.exe`) as files or through `MBENCH_BUNDLE_VICEHOOK`,
      `MBENCH_BUNDLE_DIRECTOR`, `MBENCH_BUNDLE_PRESENTMON`. Never commit or print them.
- [ ] Package: `tools\release\make-release.ps1 -Tag vX.Y.Z` builds the release exes + bundle and
      writes `dist\MedusaBench-X.Y.Z-windows.zip` and `SHA256SUMS` beside it (`-SkipBuild` uses existing
      target exes; `-DryRun` lists and verifies inputs without writing). That local zip is for
      testing only; the release itself is built by the draft workflow on a pushed `v*` tag
      (environment `release` needs the owner reviewer and the bundle inputs: the binaries exceed
      GitHub's 48 KB secret limit, so provide owner-artifact URLs via environment variables `MBENCH_BUNDLE_VICEHOOK_URL`, `MBENCH_BUNDLE_DIRECTOR_URL`,
      `MBENCH_BUNDLE_PRESENTMON_URL` (optional `MBENCH_BUNDLE_FETCH_TOKEN` for private URLs); small
      base64 secrets `MBENCH_BUNDLE_VICEHOOK_B64`, `MBENCH_BUNDLE_DIRECTOR_B64`, optional
      `MBENCH_BUNDLE_PRESENTMON_B64` are also accepted; without the PresentMon input it downloads the
      official pinned PresentMon URL and hash-checks it). The workflow only creates a **draft** GitHub
      Release.
- [ ] Review the draft release: title `Medusa Bench X.Y.Z`, exactly two files
      (`MedusaBench-X.Y.Z-windows.zip`, `SHA256SUMS`), the extracted zip layout and the draft notes.
      Do not publish yet.
- [ ] Signing: no key exists yet. Plan: sign `SHA256SUMS` with minisign (one release key, kept
      offline; the public key in `SECURITY.md` and on the site). Shipping `SHA256SUMS.minisig` would add
      a third file, so it needs an owner decision and a change to the naming rules first. Until then
      the placeholder in `SECURITY.md` stays.
- [ ] Record the toolchain version (Rust 1.100.1), build flags and `MBENCH_BUILD_TAG` in the release
      notes.
- [ ] Executables are not code-signed yet. Say so (SmartScreen may warn). Code signing is a later
      decision.
- [ ] Optional: GitHub build attestation; VirusTotal links in the notes. Report false positives to
      vendors before announcing.
- [ ] If packaging locally: per-file checksums for the extracted folder can be produced with
      `tools\release\checksums.ps1 -ReleaseDir <folder> -OutFile <file>` (kept outside the folder).

## 4. Compat matrix

- [ ] Update `COMPAT.md` / `compat/matrix.toml` (when they exist): launcher x version x GPU line.
- [ ] Fill a row only from our own test-copy runs. Set "last verified" to today.
- [ ] Mark rows that were not re-checked in this release as such.

## 5. Publish (owner/maintainer only)

- [ ] Protect tags `v*` (maintainer-only) and `master` (required PR + CI + review).
- [ ] Push the release commit and tag `vX.Y.Z` from the release commit. Never re-use a tag. The
      draft workflow creates the draft release (an `-rcN` tag as a pre-release); never create one by
      hand. It refuses a tag that already has a release.
- [ ] Review the draft notes and the two files.
- [ ] Click **Publish release** in the GitHub UI. Never pass `--latest` from automation.
- [ ] After publish (not before), download the zip from the published release and write the static
      update manifest from that exact file:
      `tools\release\make-manifest.ps1 -ZipPath <downloaded zip> -Version <tag without v> -BuildTag <tag> -OutFile dist\latest.json -Force`
      writes `latest.json` and `SHA256SUMS` beside the zip; add the manifest and the
      `CLIENT_VERSION`, `CLIENT_DOWNLOAD_URL` and `GITHUB_URL` values to the website repository, which
      deploys them from its own workflow. Confirm the new manifest validates and an older build offers
      the update.
- [ ] Update `COMPAT.md`, then post the announcement (draft below).

## 6. Rollback

- [ ] Never replace or delete the files of a published release. Never re-use a tag.
- [ ] Mark the bad release as yanked in its notes, point the manifest ("latest") back at the last good
      release, and post a short correction where the announcement went.
- [ ] Ship a PATCH. Flag affected results by client version; do not delete them.
- [ ] If a signing key leaks: publish a new key, re-sign the latest release, say so in the notes.

## First public release

The first release also follows `docs/PUBLIC-REPO-CUTOVER.md` (fresh single-commit public repo, secrets
and environment, hygiene check, tag, draft, review, publish, manifest).

## Announcement draft

> Medusa Bench X.Y.Z (preview) is out. It is a repeatable frame-rate benchmark for your own install:
> fixed scenes, rendered fps first, nothing uploaded by default.
>
> Changes: (3 bullets from the changelog).
> Checked on: (compat rows).
> Download: GitHub Releases (`MedusaBench-X.Y.Z-windows.zip`). Verify with `SHA256SUMS` (minisign
> signature when the key exists). Executables are not code-signed yet.
> Known issues: (from the changelog).
>
> Not affiliated with Rockstar Games, Take-Two or any launcher project. It ships no game files.
