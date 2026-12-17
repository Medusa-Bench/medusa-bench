# Release checklist

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

For Medusa Bench (program `mbench`; formerly `lbench`). Work top to bottom. Do not push a release tag,
publish or sign anything without the maintainer's go-ahead. No game, launcher or runtime binaries are
ever attached to a release; the only third-party binaries are the pinned tools in `bundle\` (ViceHook,
Director, PresentMon).

## 1. Version

- [ ] Pick the tag `vX.Y.Z` (pre-release `vX.Y.Z-rc.N`). MAJOR: score formula, share schema or
      comparability break. MINOR: new launcher, scene or feature. PATCH: fix.
- [ ] Workspace version: the lock gate pins `[workspace.package] version` (`0.1.0`) and `Cargo.lock`.
      The tag base (`v0.1.0-rc1` -> `0.1.0`) must equal that version; bumping it changes path-package
      entries in `Cargo.lock` and needs a reviewed lock/gate update. Release builds are distinguished by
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
      writes `dist\mbench-vX.Y.Z-windows-x64.zip` and `SHA256SUMS` beside it (`-SkipBuild` uses existing
      target exes; `-DryRun` lists and verifies inputs without writing). Alternatively the draft
      workflow does this on a pushed `v*` tag (environment `release` needs the owner reviewer and the
      bundle inputs: the binaries exceed GitHub's 48 KB secret limit, so provide owner-artifact URLs
      via environment variables `MBENCH_BUNDLE_VICEHOOK_URL`, `MBENCH_BUNDLE_DIRECTOR_URL`,
      `MBENCH_BUNDLE_PRESENTMON_URL` (optional `MBENCH_BUNDLE_FETCH_TOKEN` for private URLs); small
      base64 secrets `MBENCH_BUNDLE_VICEHOOK_B64`, `MBENCH_BUNDLE_DIRECTOR_B64`, optional
      `MBENCH_BUNDLE_PRESENTMON_B64` are also accepted; without the PresentMon input it downloads the
      official pinned PresentMon URL and hash-checks it). The workflow only creates a **draft** GitHub
      Release.
- [ ] Review the draft release assets (`mbench-vX.Y.Z-windows-x64.zip`, `SHA256SUMS`), the extracted
      zip layout and the draft notes. Do not publish yet.
- [ ] Sign `SHA256SUMS` with minisign (`SHA256SUMS.minisig`) when the offline key exists. Plan: one
      release key, kept offline; the public key is published in `SECURITY.md` and on the site; the key
      id is printed in the release notes. TODO: create the key (owner decision) and store a backup.
      Until then the placeholder in `SECURITY.md` stays.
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
- [ ] Push the release commit and tag `vX.Y.Z` from the release commit. Never re-use a tag. Let the
      draft workflow (or a local `gh release create --draft --verify-tag`) create the draft release.
- [ ] Review the draft notes and assets; mark pre-releases (`-rc.N`) as pre-release. Sign
      `SHA256SUMS` offline and attach `SHA256SUMS.minisig` when the key exists.
- [ ] Click **Publish release** in the GitHub UI. Never pass `--latest` from automation.
- [ ] After publish, write the static update manifest:
      `tools\release\make-manifest.ps1 -ZipPath <zip> -Version <tag without v> -BuildTag <tag> -OutFile dist\latest.json -Force`
      writes `latest.json` and `SHA256SUMS` beside the zip; add the manifest and the
      `CLIENT_VERSION`, `CLIENT_DOWNLOAD_URL` and `GITHUB_URL` values to the website repository, which
      deploys them from its own workflow. Confirm the new manifest validates and an older build offers
      the update.
- [ ] Update `COMPAT.md`, then post the announcement (draft below).

## 6. Rollback

- [ ] Never delete old assets. Never re-use a tag.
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
> Download: GitHub Releases (`mbench-vX.Y.Z-windows-x64.zip`). Verify with `SHA256SUMS` (minisign
> signature when the key exists). Executables are not code-signed yet.
> Known issues: (from the changelog).
>
> Not affiliated with Rockstar Games, Take-Two or any launcher project. It ships no game files.
