# Release pipeline and community intake

Release posting is manual: the owner approves the release, then a maintainer posts it. Server layout and setup script: `server.toml`, `plan_server.py`, `README.md` (`plan` prints, `apply` creates missing roles/channels, `sync` diffs and updates; the bot token comes from `FLUXER_BOT_TOKEN`; no tokens are stored in the repo).

Links in the server messages and in this file are placeholders until the clean public repo exists. The owner fills them once at migration: `<PUBLIC_REPO_URL>`, `<SITE_URL>`, `<RELEASES_URL>` (= `<PUBLIC_REPO_URL>/releases`), `<CHANGELOG_URL>` (= `<PUBLIC_REPO_URL>/blob/main/CHANGELOG.md>`) and `<FLUXER_INVITE_URL>`. Also set `[site] base_url = "<SITE_URL>"` in `server.toml` and the matching site variables. Keep placeholders in the repo until then; never commit real links or tokens.

Current repo server state: `[rules_gate] rules_gate = false` (Member gate off; decide the wanted state and reconcile the live server with `plan_server.py sync` dry-run, then `--execute`). Role-gated visibility: `#nvidia`, `#amd`, `#intel`, `#larpcity` and `#vodka` are hidden from `@everyone` and visible to the matching self-assigned role (staff and bot keep access); the Archive category is staff read-only; essential channels (`#welcome`, `#rules`, `#roles`, `#announcements`, `#releases`, `#general`, `#help`, `#leaderboard`, `#share-results`) stay visible by default. See `README.md` for the full list and sync details.

## Flow

1. **Release:** follow `docs/RELEASE-CHECKLIST.md` top to bottom (version, build and test, hashes and signing, spoiler check). Nothing is pushed or published without the owner's go-ahead.
2. **Changelog:** the `CHANGELOG.md` entry for the version (Added / Changed / Fixed / Compat / Comparability / Known issues) is the single source of truth.
3. **Announcement draft:** use the staff release template pinned in `#release-prep` (`release_template` in `server.toml`). Include the version, status line (`stable`, `rc` or `test`; "For normal use stay on the last stable version"), at most three New/Changed/Fixes bullets, Known issues, **Download:** `<RELEASES_URL>/tag/vX.Y.Z`, **SHA-256:** one line per file directly under the download, and the changelog link `<CHANGELOG_URL>`. End with "Official downloads only from <RELEASES_URL>. Not affiliated with Rockstar Games, Take-Two or any launcher project." Check the draft for spoilers and personal data.
4. **Webhook post:** after the owner approves the release, post the draft to `#releases` through the `releases` webhook (created once by a Maintainer; URL kept in the maintainer's own secret store, never in git). Attach `card-release-1200x630.png` to the post. For project news, a Maintainer posts to `#announcements`. Posting stays manual; the bot does not auto-post releases until a release event/endpoint exists.
5. **Hashes:** paste the SHA-256 of every release file inline in the `#releases` post, one line per file directly under the download. Publish `SHA256SUMS` with the release as well. There is no separate `#file-hashes` channel (removed; hashes live in each post and the verify command is in the `#guides` pin).
6. **Testers first:** pre-release builds go to `#testers-announcements` (Tester role only); testers send logs only in `#tester-log-files-only`.
7. **After:** pin the post, ping `Release Pings` at most once, update the site, and watch `#help`, the vendor/launcher channels and `#bug-reports` for the first day. The public pins are `release_guide` in `#releases`, `testing_rule` in `#share-results` and `help_line` in `#help`; `#nvidia`, `#amd`, `#intel`, `#larpcity` and `#vodka` are visible only to the matching self-assigned role (see `README.md`).

## Support and bug-bundle intake

- Users run the in-app "Create bug bundle" action; it is built locally and scanned by the privacy check before it is shown.
- The user reviews the bundle and attaches it in `#help` (or a new post in the `#bug-reports` forum, which requires version and bundle) with: version, GPU and driver, what they expected, what happened.
- Triage by a Maintainer: reproduce (test copy only), label (bug, compat, question), reply with the next step. Duplicates link to the first report.
- If a bundle still contains personal paths or names, a moderator removes the message and asks for a fresh bundle.
- Confirmed bugs become issues; fixes are noted in the next changelog under Fixed.

## Checklist for each announcement

- [ ] Link placeholders filled for the release (or the post is not sent yet)
- [ ] Release checklist (`docs/RELEASE-CHECKLIST.md`) complete and owner approved
- [ ] Changelog entry final
- [ ] Announcement text spoiler-checked and follows the staff template
- [ ] Version, status line (`stable` / `rc` / `test`), download link `<RELEASES_URL>/tag/vX.Y.Z`, changelog link `<CHANGELOG_URL>` and inline SHA-256 lines (one per file, directly under the download) included
- [ ] `SHA256SUMS` published with the release
- [ ] Release card image attached
- [ ] Posted to `#releases` via the `releases` webhook and pinned
- [ ] `Release Pings` pinged at most once
- [ ] Site updated and links checked
