# Organisation setup: Medusa-Bench on GitHub

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

The organisation is `Medusa-Bench` (https://github.com/Medusa-Bench). This is the ordered checklist for
setting it up and moving the public code there. Nothing in this repository or its CI does these steps.
Steps marked **(owner)** can only be done by an organisation owner. Repository commands are in
`docs/PUBLIC-REPO-CUTOVER.md`; this file says what has to exist and in which order.

Values are named, never written down: secrets and tokens are referred to by name only.

## 1. Organisation settings (owner)

1. **(owner)** Require two-factor authentication for all members.
2. **(owner)** Base member permission: Read. Give write access per repository, only to maintainers.
3. **(owner)** Actions: allow GitHub-owned actions and the actions the workflows use
   (`actions/checkout`); default workflow permissions read-only; do not let Actions create or approve
   pull requests.
4. **(owner)** Profile: name "Medusa Bench", website `https://medusabench.com`, contact
   `contact@medusabench.com`. Use the Medusa logo from `brand\`.

## 2. Repositories

| Repository | Visibility | What it holds |
|---|---|---|
| `Medusa-Bench/medusa-bench` | public | The code: one curated snapshot of this repository (cutover doc, section 2), then normal history. Releases are published here. |
| `Medusa-Bench/.github` | public | The organisation profile: `profile/README.md`, copied from `docs/org/PROFILE-README.md`. |

1. **(owner)** Create `Medusa-Bench/.github` (public) and add `profile/README.md` from
   `docs/org/PROFILE-README.md`.
2. Fix the old-path blockers in section 9 on the private `master` (one reviewed change) before the
   snapshot is taken.
3. **(owner)** Create `Medusa-Bench/medusa-bench` from the curated snapshot (cutover doc, sections 2
   and 3). Push only `master`; never push old branches or tags; never force-push.

What stays private:

- The private development repository, with its history, branches and tags.
- The internal paths kept out of the snapshot: `docs/ecosystem/`, `docs/BRIEF.md`, `docs/OPEN-QUESTIONS.md`,
  `docs/PITCH-DRAFT.md` (no longer tracked on `master`; the owner keeps them outside the repository), the
  website (`site/` and `.github/workflows/site-deploy.yml`), and the workspace-only `research/`,
  `feedback/` and `runs/`.
- The pinned bundle inputs (`ViceHook.dll`, `lbench-director.asi`) where the release workflow fetches
  them from, if that host is private.
- Every secret below, the Fluxer bot token, the `releases` webhook URL and the minisign private key.

## 3. Public repository settings (owner)

1. Branch protection (or a ruleset) on `master`: pull request required, the `CI` checks
   (`hygiene`, `windows-build-test`) must pass, code owner review, no force-push, no deletion.
2. Tag ruleset on `v*`: only organisation owners can create, update or delete these tags.
3. Security: turn on **Private vulnerability reporting** (it is what `SECURITY.md` asks reporters to
   use), Dependabot alerts and secret scanning with push protection.
4. Features: Issues on; Wiki off; Pages off (the website is deployed from its own repository).
   Discussions only if wanted.
5. Labels used by the issue templates and triage (cutover doc, section 4).
6. `.github/CODEOWNERS` names the maintainer by handle; it needs no change for the move. A team
   (for example `@Medusa-Bench/maintainers`) can replace it later.

## 4. Release workflow (`.github/workflows/release-draft.yml`)

The workflow runs on a pushed `v*` tag, waits for approval, builds, and creates a **draft** release.
It never publishes.

1. **(owner)** Create the environment `release` with a **required reviewer** (the owner), and limit
   it to tags matching `v*`.
2. Environment variables (not secret), one per bundle input:
   - `MBENCH_BUNDLE_VICEHOOK_URL` (required): https URL of the pinned `ViceHook.dll`.
   - `MBENCH_BUNDLE_DIRECTOR_URL` (required): https URL of the pinned `lbench-director.asi`.
   - `MBENCH_BUNDLE_PRESENTMON_URL` (optional): when unset, the official pinned PresentMon 2.6.1 URL.
3. Environment secrets, by name only:
   - `MBENCH_BUNDLE_FETCH_TOKEN` (optional): read-only token for the bundle URLs above, if they need one.
   - `MBENCH_BUNDLE_VICEHOOK_B64`, `MBENCH_BUNDLE_DIRECTOR_B64`, `MBENCH_BUNDLE_PRESENTMON_B64`
     (optional): only for inputs under GitHub's 48 KB secret limit.
4. The website's Cloudflare secrets are not set here: the website has its own repository.

`make-bundle.ps1` and `make-release.ps1` check every bundle input against its pinned size and SHA-256,
add the licence texts of the bundled tools (`licenses\`), and refuse exes that contain a user profile
path. A wrong or missing input stops the job.

## 5. How the launcher's update check finds a release

1. The launcher runs `mbench-fetch update check`, which reads only
   `https://medusabench.com/downloads/latest.json` (schema `mbench-update/1`).
2. That manifest names the version, the build tag, the zip's size and SHA-256, a `zip_url` and a
   `notes_url`. A `zip_url` is accepted only as
   `https://github.com/<repo path>/releases/download/<build tag>/<zip name>` or
   `https://medusabench.com/downloads/<zip name>`; a `notes_url` only under `<repo path>/releases` or
   `https://medusabench.com/downloads`. The `<repo path>` is compiled into the launcher (section 9) and
   compared with exact case, so the manifest must write `Medusa-Bench/medusa-bench` exactly.
3. The zip is downloaded only when size and SHA-256 match; it is never run or extracted.
4. After the owner publishes a release, `tools\release\make-manifest.ps1 -OutFile <file>` writes the
   update manifest `latest.json`; it is added to the website repository, which serves it at
   `https://medusabench.com/downloads/latest.json`.

## 6. How the site links to a release

In the website repository, `wrangler.toml` `[vars]`, committed there after the release is published
(cutover doc, section 5):

- `CLIENT_VERSION`: the released version.
- `CLIENT_DOWNLOAD_URL`: `https://github.com/Medusa-Bench/medusa-bench/releases/latest` or the exact
  asset URL.
- `GITHUB_URL`: `https://github.com/Medusa-Bench/medusa-bench`.

Never point these at an asset that is not published yet.

## 7. How the Fluxer server announces a release

Posting is manual (`community/RELEASE-PIPELINE.md`):

1. Fill the link placeholders once: `<PUBLIC_REPO_URL>` = `https://github.com/Medusa-Bench/medusa-bench`,
   `<RELEASES_URL>` = `<PUBLIC_REPO_URL>/releases`, `<CHANGELOG_URL>`, `<SITE_URL>` =
   `https://medusabench.com`, and `[site] base_url` in `community/server.toml`.
2. After the owner publishes, a maintainer posts the staff template to `#releases` through the
   `releases` webhook (its URL stays in the maintainer's own secret store), with the download link
   `<RELEASES_URL>/tag/vX.Y.Z` and one SHA-256 line per file, then pins it and pings `Release Pings`
   once. Pre-releases go to `#testers-announcements`.

## 8. Owner-only steps, in order

1. Organisation settings (section 1).
2. Create `Medusa-Bench/.github` with the profile README.
3. Approve the change that fixes the section 9 blockers.
4. Create `Medusa-Bench/medusa-bench` from the snapshot and push `master`.
5. Branch and tag rules, private vulnerability reporting (section 3).
6. Environment `release` with the required reviewer, its variables and secrets; the Cloudflare
   secrets (section 4).
7. Disable the site deploy in the private repository once the public one deploys.
8. Push the first `v*` tag, approve the release job, review the draft, sign `SHA256SUMS` if a minisign
   key exists, and click **Publish**.
9. Hand the update manifest and the links (sections 5 and 6) to the website repository, then announce
   (section 7).

## 9. References to the old repository path

Changed on 2026-12-17 in one reviewed change: the update trust checks (`UPDATE_RELEASES_PATH` in
`crates/mbench/src/bin/mbench_fetch.rs` and `crates/mbench-ui/src/spawn.rs`), `tools/release/make-manifest.ps1`
(`$RepoReleases`), their tests, the `a9_repo_hygiene` remote allow-list, `README.md`, `SECURITY.md`,
`.github/ISSUE_TEMPLATE/config.yml`, `docs/DEVELOPMENT.md` and `docs/SITE-API.md` now name
`Medusa-Bench/medusa-bench` (exact case). A launcher built from this change refuses release links to the
old personal repository.

Still open, owned by the website repository: the update manifest `latest.json` (written by
`make-manifest.ps1` at the first release) and the `wrangler.toml` `[vars]` (section 6).

`.github/CODEOWNERS` names the maintainer by `@` handle, not the repository path; a team such as
`@Medusa-Bench/maintainers` can replace it later.
