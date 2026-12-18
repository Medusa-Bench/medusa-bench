# Public repository cutover

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

**These are manual owner actions. Nothing in this repository or its CI performs them.** The scripts
(`tools\release\check-public-tree.ps1`, `tools\release\make-release.ps1`) and the workflows only check
and draft; the owner runs the commands below, creates the public repository, grants permissions and
clicks Publish.

The public repository is `github.com/Medusa-Bench/medusa-bench`, in the `Medusa-Bench` organisation
(organisation setup, owner-only steps and the full list of old repo paths: `docs/ORG-SETUP.md`). The
private development repository stays private; its history, branches and tags are never pushed to the
public repository.

The update trust checks (`crates/mbench/src/bin/mbench_fetch.rs`, `crates/mbench-ui/src/spawn.rs`,
`tools\release\make-manifest.ps1`) accept GitHub release URLs only under `/Medusa-Bench/medusa-bench/releases/`
(exact case). A launcher built before that change accepts only the old personal repo path, so releases
for the public repository must be built from a commit that has it. Placeholders in commands: `<private-checkout>` is a local
checkout of the private repository to clone from; `<clean-dir>` is a new folder outside any existing
worktree.

## 0. Before the cutover

- All release slices are merged on the private `master`; the release commit is green (CI and local
  gates: build, clippy, tests, `tools\run-test-probes.ps1`, Director suite if `director/` changed).
- The release zip has been smoke-tested on a test copy (never the main install); `mbench recover` was
  run after every launch/crash.
- Owner decisions recorded: release tag (`v0.1.0-rc1` or next), minisign key status (placeholder until
  created), Fluxer invite / site links.
- Run the public-tree check on the candidate snapshot (step 2). Fix every `ERROR`. Review every `WARN`:
  legacy format names (`lbench-director.asi`, `lbench-*` schemas, `LB1.` codes) are expected; other hits (generic user-folder fixtures, old names in
  user-facing docs, the owner handle outside the repo path) should be resolved or consciously accepted.

## 1. The website stays in the private repository

The public repository lives in the organisation, so the private repository keeps its name and stays
private. The website code (`site/`), its deploy workflow (`.github/workflows/site-deploy.yml`) and its
Cloudflare secrets stay in the private repository; the public snapshot removes both paths (section 2)
and contains no workflow that deploys anything. Do not make the private repository public and do not
delete it.

## 2. Curate a single-commit snapshot in a fresh clone

Old checkouts and worktrees must not reach the new remote. Clone fresh, build one orphan commit, remove
the internal paths from disk, and verify the tree before pushing.

```powershell
git clone <private-checkout> <clean-dir>
Set-Location <clean-dir>
git checkout --orphan public-main
# The private master no longer tracks these paths; both lines are no-ops then and stay as a guard.
git rm -r --cached --ignore-unmatch docs/ecosystem docs/BRIEF.md docs/OPEN-QUESTIONS.md docs/PITCH-DRAFT.md site
git rm --cached --ignore-unmatch .github/workflows/site-deploy.yml
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue docs\ecosystem, docs\BRIEF.md, docs\OPEN-QUESTIONS.md, docs\PITCH-DRAFT.md, site
Remove-Item -Force -ErrorAction SilentlyContinue .github\workflows\site-deploy.yml
git add -A
git commit -m "Medusa Bench 0.1.0"
# Use `git checkout --orphan` (not `git switch --orphan`): on Git 2.43 `switch --orphan` empties
# the working tree too, so `git rm` fails and there is nothing to commit.
```

The excluded internal paths are `docs/ecosystem/`, `docs/BRIEF.md`, `docs/OPEN-QUESTIONS.md`,
`docs/PITCH-DRAFT.md` and the website (`site/`, `.github/workflows/site-deploy.yml`), plus the
workspace-only `research/`, `feedback/` and `runs/` (not in the git tree; they must never be copied
in). Run the hygiene checks on the snapshot:

```powershell
git ls-files | Select-String -Pattern '\.exe$|\.dll$|\.log$|\.env|\.zip$|\.asi$|fixtures-private|node_modules|__pycache__'  # must be empty
git ls-files .github/workflows   # must list only ci.yml and release-draft.yml
pwsh tools/release/check-public-tree.ps1
git branch -M master
```

`check-public-tree.ps1` enforces the excluded paths, tracked binary/log/env guard, secret patterns and
personal paths/handles. Expected result: `PUBLIC TREE OK` (warnings may remain only for intentional
legacy names). Any `ERROR` blocks the push; inspect every `WARN` and fix or
consciously accept it before pushing.

## 3. Create the repository private, push only `master`, then flip it when the owner says so

```powershell
gh repo create Medusa-Bench/medusa-bench --private --source . --remote public --push
```

Only the single `master` commit is pushed. Never push old branches, old tags or `--mirror`; never
force-push. The repository description can be set with `gh repo edit -R Medusa-Bench/medusa-bench`.
After the push, CI (`.github/workflows/ci.yml`) runs on `master`: the Windows job installs Rust 1.100.1
and runs build, clippy, tests and probes; the hygiene job runs `check-diff-hygiene.ps1`. Confirm both
are green, apply the settings in section 4, let the owner look at the repository, and only then make
it public (owner's explicit word):

```powershell
gh repo edit Medusa-Bench/medusa-bench --visibility public --accept-visibility-change-consequences
```

## 4. Repository settings, secrets and environments (new repo; old secrets are not inherited)

The website's Cloudflare secrets stay in the private repository; do not set them here.

```powershell
# Release environment: create it, then add the owner as a required reviewer in
# Settings -> Environments -> release -> Required reviewers (the UI is the simplest way).
gh api --method PUT repos/Medusa-Bench/medusa-bench/environments/release -F wait_timer=0
```

Pinned bundle inputs for `.github/workflows/release-draft.yml` (fail-closed; `make-bundle.ps1` and
`make-release.ps1` verify exact size + SHA-256 of all three). Environment secrets are limited to 48 KB
each, so the ~1 MB binaries do not fit as base64. Use one of:

**A. Owner artifact URLs (recommended).** Host the three pinned files somewhere the workflow can
download them (for example release assets in the private repo) and set environment variables:

```powershell
gh variable set MBENCH_BUNDLE_VICEHOOK_URL  --env release -R Medusa-Bench/medusa-bench --body "<https url>"
gh variable set MBENCH_BUNDLE_DIRECTOR_URL  --env release -R Medusa-Bench/medusa-bench --body "<https url>"
# Optional: PresentMon defaults to the official pinned release URL when unset:
gh variable set MBENCH_BUNDLE_PRESENTMON_URL --env release -R Medusa-Bench/medusa-bench --body "<https url>"
# Only if the URLs need authentication (e.g. private repo release assets): a fine-grained token with
# read access to that repository. The value is read as a secret and never printed.
gh secret set MBENCH_BUNDLE_FETCH_TOKEN -R Medusa-Bench/medusa-bench --env release
```

**B. Base64 environment secrets** (only usable below GitHub's 48 KB secret size limit; kept for small
inputs and for testing the path):
`MBENCH_BUNDLE_VICEHOOK_B64`, `MBENCH_BUNDLE_DIRECTOR_B64`, `MBENCH_BUNDLE_PRESENTMON_B64`.

**C. Missing inputs.** If neither is configured the release workflow stops with a clear error. Set
the inputs, then start the workflow again for the same tag (Actions -> Draft release -> Run workflow).
A release is never created by hand (`docs/RELEASE-CHECKLIST.md`, "Release naming and publishing
rules"). `tools\release\make-release.ps1 -Tag <tag>` with `MBENCH_BUNDLE_*` file paths still builds
the zip locally for testing; that zip is not uploaded.

Additional repo settings (owner, via UI or API):

- Protect `master`: require a pull request and green `ci` checks, no force-push, no direct pushes.
- Protect tags `v*`: maintainer-only (release tags stay admin-only).
- Enable **Private vulnerability reporting** (Security -> Settings), matching `SECURITY.md`.
- Enable Issues (and Discussions if wanted); disable the Wiki and Pages if not used.
- Labels used by the templates and triage: `bug`, `enhancement`, `triage`, `needs-bugbundle`,
  `needs-info`, `security`, `director`, `release`, `site`, `bot`, `pack`, `documentation`,
  `good first issue`, `help wanted` (create with `gh label create <name> -R Medusa-Bench/medusa-bench`).
- `.github/CODEOWNERS` requests review from the maintainer; enforce it through branch protection.

## 5. Website variables (after the first release exists)

In the website repository, update `wrangler.toml` `[vars]` and commit there; its own deploy workflow
publishes the site. The public repository has no website code and no deploy workflow:

- `CLIENT_VERSION` = the release version (for example `0.1.0` or `0.1.0-rc1`).
- `CLIENT_DOWNLOAD_URL` = `https://github.com/Medusa-Bench/medusa-bench/releases/latest` (or the exact
  asset URL once published).
- `GITHUB_URL` = `https://github.com/Medusa-Bench/medusa-bench`.
- Fill `FLUXER_INVITE_URL` / `KOFI_URL` only if those links exist (empty shows "Coming soon").

Do not point these at a missing asset before the release is published.

## 6. First release (draft, review, publish, manifest)

```powershell
git -C <clean-dir> tag -a <tag> -m "Medusa Bench <tag>"
git -C <clean-dir> push public <tag>
```

Pushing the tag triggers `.github/workflows/release-draft.yml`. The `release` environment pauses the
job for the required owner reviewer. The approved job verifies the tag against `Cargo.toml` and
`CHANGELOG.md`, runs the gates, packages `MedusaBench-<version>-windows.zip` + `SHA256SUMS` and creates a
**draft** GitHub Release titled `Medusa Bench <version>` with those two assets (`<version>` is the tag
without the `v`; an `-rcN` tag is marked pre-release). It never publishes.

Owner review before publishing:

1. Open the draft release; check the notes (from the CHANGELOG), the two assets and the zip contents
   (top folder `MedusaBench\` with only `MedusaBench.exe`, `README.txt` and `app\`; in `app\`:
   `mbench.exe`, `mbench-fetch.exe`, `bundle\`, `packs\` without `test` or `v02-exp-*`,
   `crates\mbench-runtime\profiles\`, `tools\run-test.ps1`, licences and docs).
2. No signing key exists yet, so `SECURITY.md`'s placeholder stays. Shipping a signature file later
   changes the two-file rule and is an owner decision.
3. Click **Publish release**. Never publish from automation; never reuse a tag; never replace or
   delete the files of a published release.

After publish, download the zip from the published release and build the static update manifest from
that exact file, then hand it to the website repository:

```powershell
tools\release\make-manifest.ps1 -ZipPath <zip> -Version <tag without v> -BuildTag <tag> `
  -OutFile dist\latest.json -Force
```

Add `latest.json` (published: true with the zip URL/size/SHA-256) and the `wrangler.toml` `[vars]`
values from section 5 to the website repository; its deploy publishes them. Check that
`https://medusabench.com/downloads/latest.json` validates and an older installed build offers
"Update available".

## What NOT to do

- Do not make the old private repository public or push its history/branches/tags; do not delete it
  until the public repo and release are verified.
- Do not push anything except the single `master` commit and release tags; never force-push.
- Do not commit secrets, tokens, webhooks, `.env` files, logs, saves, game/launcher/runtime binaries,
  dumps, `fixtures-private/`, or the excluded internal docs/research/feedback/runs.
- Do not print or log secret values; workflow logs only name environment variables.
- Do not add `packs/test`, experimental `packs/v02-exp-*` packs or test helpers (`mbench-sleeper.exe`)
  to a release zip.
- Do not let automation publish a release or pass `--latest`; the owner clicks Publish.
- Do not reuse a tag or delete old release assets; roll back per `docs/RELEASE-CHECKLIST.md`.
- Do not widen workflow permissions; keep `contents: read` by default and `contents: write` only on the
  `draft-release` job behind the `release` environment reviewer.
- Do not skip `check-public-tree.ps1` or leave personal paths/handles in the public snapshot.
- Do not merge or publish with a red CI run or an untested bundle (missing/wrong hash inputs fail
  closed; never bypass the pin check).
