<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Security policy

## Supported versions

Only the newest release and the current `master` get security fixes. Medusa Bench is an early preview;
older builds are not supported.

## Reporting a problem privately

Please do **not** open a public issue for a security problem.

1. Use GitHub private vulnerability reporting: repository **Security** tab -> **Report a vulnerability**
   (`https://github.com/Medusa-Bench/medusa-bench/security/advisories/new`). If that is not available to
   you, you can reach the project through the contact address `contact@medusabench.com`.
2. Include: the version and build tag (`mbench --version`, or System -> This PC in the launcher), what
   you did, what happened and what you expected. Attach a bug bundle from `mbench bugbundle <run folder>`
   if you have one; it holds no coordinates and no user names.
3. Do not include save files, game files, tokens or anything that is not yours to share.

## What to expect

- An answer within 7 days (best effort; this is a volunteer project).
- A fix or a clear decision, then a note in the changelog. Reporters are credited unless they ask not to be.
- Please give us reasonable time to fix a problem before you tell others.

## Verifying a download

- Official builds come only from the GitHub Releases page of this repository
  (`https://github.com/Medusa-Bench/medusa-bench/releases`; the website `https://medusabench.com` links
  there). Do not trust mirrors, repacks or builds published by other accounts.
- Each release attaches the portable zip and `SHA256SUMS`, which holds the SHA-256 of the zip. Verify
  before running:

  ```powershell
  Get-FileHash .\mbench-vX.Y.Z-windows-x64.zip -Algorithm SHA256
  # compare with the lower-case hash in SHA256SUMS
  ```

  On other shells use `sha256sum <file>` or `certutil -hashfile <file> SHA256`. GitHub also shows a digest
  for each release asset.
- A matching SHA-256 proves the download is byte-identical to the published asset (it catches corruption
  or truncation); it is not proof that the build has no defect.
- The executables are **not code-signed yet**, so Windows SmartScreen may warn on first run. Code signing
  is a later decision. Each executable embeds an `asInvoker` manifest (it never asks for elevation) with
  `longPathAware` enabled; the launcher's bundled `tools\run-test.ps1` is run with a scoped
  `-ExecutionPolicy Bypass` only after its fixed path/identity check inside the app folder, never on an
  arbitrary script path, and Windows policy itself is not changed.
- Signing plan (placeholder): once an offline minisign key exists, `SHA256SUMS` will also be published as
  `SHA256SUMS.minisig` and the public key and key id will be listed here and in the release notes. No
  minisign signature is published yet; do not trust a key claiming to be ours unless it is listed here.

## In scope

The `mbench` program and launcher, the installer and uninstaller (ViceHook and Director files), save and
settings backup and restore, the share file, the results site code, and the release files and their checksums.

## Out of scope

- The game, its launchers and their servers, and anything the game itself does.
- Problems that need an attacker who already controls your PC or the test copy.
- Findings that only show benchmark numbers can be changed on the machine that makes them (results are
  labelled by trust level, not guaranteed).
- Automated scanner output with no working example.

## No bounty

There is no bug bounty and no payment. Thanks and credit are what we can offer.

## Testing rules

Test only on your own PC and your own test copy. Never test against other people's machines, accounts or
servers, and do not touch the real game install.
