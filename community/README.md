# Medusa Bench community setup

**Going live after the move to the public repository: start with `community/HANDOFF.md`** (what changed, the link values to fill, the safe order).

`server.toml` is the full design of the Fluxer server (roles, permission profiles, categories, channels, tags, reaction roles, welcome/rules/guide/release text, role-gated visibility, auto-mod notes). `plan_server.py` prints it and, when you choose, applies it with a bot. Nothing in this folder stores a token.

Links in the messages and in this folder are placeholders until the clean public repo exists: `<SITE_URL>`, `<PUBLIC_REPO_URL>`, `<RELEASES_URL>`, `<CHANGELOG_URL>` and `<FLUXER_INVITE_URL>`. The owner fills them once at migration (see section 6, "Moving the live deployment"); the config parses and validates with the placeholders in place. The plan output lists the placeholders still left to fill.

## 1. Look at the plan (offline, safe)

    python community/plan_server.py            # same as: plan

Read the structure, the role-gated visibility summary, the permission matrix and the texts. Edit `server.toml` until you like it.

## 2. Create the bot (you, in the Fluxer client)

1. Create an empty server named "Medusa Bench" (you are the Owner). Turn on 2FA on your account: Fluxer requires it for channel and role changes.
2. Open the Fluxer developer/application settings, create an application, add a bot to it, copy the bot token (shown once).
3. Invite the bot to your server with these permissions: Manage Roles, Manage Channels, Manage Webhooks, View Channel, Send Messages, Read Message History, Add Reactions, Embed Links, Attach Files, Pin Messages.
4. In Server settings > Roles, drag the bot's role above the roles it will manage.
5. Find the server id (enable developer mode, right-click the server, copy ID).

## 3. Set the environment (token stays in your shell, never in git)

PowerShell, in the shell you will run the script from:

    $env:FLUXER_BOT_TOKEN = "<paste token>"
    $env:FLUXER_INSTANCE  = "fluxer.com"       # host of your instance
    $env:FLUXER_GUILD_ID  = "<server id>"

The script never prints the token and redacts it from error output. Close the shell afterwards.

## 4. Dry run, then apply

    python community/plan_server.py apply --dry-run             # offline: lists every API call
    python community/plan_server.py apply --dry-run --online    # also reads what already exists (GET only)
    python community/plan_server.py apply --execute             # asks you to type: Medusa Bench

Behaviour: creates missing roles, categories and channels (matched by name), never edits or deletes anything that exists, so you can re-run after adding a channel to `server.toml`. Welcome/rules/guide/release/help messages, pins and the reaction-role message are posted only into channels created in the same run. For an existing server use `sync` (section 5): it creates what is missing and updates topics, slowmode and permission overwrites, including role-gated channels. Channel creation is paced (Fluxer allows 10 per minute), so a full run takes about 5 minutes. If emoji in channel names are rejected, add `--plain-channel-names`.

## What you still do by hand

- Fill the `<...>` link placeholders in `server.toml` (and `[site] base_url = "<SITE_URL>"` when the bridge is on) at migration, before `sync --post --execute`.
- Role order and `@everyone`'s base permissions (Server settings > Roles). The script does not change existing roles' order reliably; drag roles in the client if the API refuses.
- The `#releases` webhook (Channel settings > Webhooks). Keep the URL in your own secret store.
- Grant **Tester** by hand; it is never self-assignable.
- Reaction roles, the rules gate and the Live Stats counters are handled by the bot (section 6). Join-to-create voice rooms are not built yet.
- Auto-mod (spoiler and leak links, executable attachments from non-staff): Fluxer's auto-mod API is not confirmed; do it manually or in the bot. Rules are in `[moderation]`.

## Status of the API shape

Taken from the public Fluxer developer docs (docs.fluxer.com: authentication `Authorization: Bot <token>`, guild channels, roles, permissions, forums, messages, webhooks; base URL from `/.well-known/fluxer`). It has not been run against a real server yet: the first real use is `--dry-run --online`, then `--execute`; read any error text before retrying.

## 5. Keep the server in step with server.toml: `sync` (round 2)

    python community/plan_server.py sync              # dry-run (default): reads the live server (GET only), prints the plan
    python community/plan_server.py sync --execute    # asks you to type: Medusa Bench

Needs the same env as above. It creates missing roles/channels, updates `@everyone`/role permissions, channel topics, slowmode, category and channel permission overwrites (overwrites for roles/members not in server.toml are kept), and tries to set the role order. It only DELETES things marked `remove = true` in server.toml (shown with `!` in the plan); deletion is permanent. To rename a channel, add `was = "old name"` to its entry. Role reorder uses an unverified endpoint: if the API refuses, sync says so and continues; drag the roles in the client instead. Channel creation is paced, so a big run takes minutes. The Member gate is OFF by default (see "The rules gate switch" below). Role-gated visibility is applied in both gate states (see "Role-gated channels" below). `sync` never posts messages: use `sync --post` for that.

### Role-gated channels

`role_gate = "Role"` (or a list of roles) on a category or channel hides it from `@everyone` and gives the listed role(s) the profile `@everyone` would have had; staff and bot entries from the preset stay. A channel `role_gate` overrides the category one; `role_gate = []` opts out. Role gates work whether `rules_gate` is on or off.

- Visible by default: `#welcome`, `#rules`, `#roles`, `#announcements`, `#releases`, `#general`, `#off-topic`, `#help`, `#leaderboard`, `#guides`, `#share-results`, `#settings-by-spec`, `#evidence`, `#open-a-ticket`, `#compatibility`, `#help-forum`, `#bug-reports`, `#suggestions`, `#dev-log`, Media, Voice and Live Stats.
- Vendor/launcher support channels are hidden until the matching self-assigned role from `#roles` is picked: `#nvidia` (NVIDIA), `#amd` (AMD), `#intel` (Intel), `#larpcity` (LarpCity), `#vodka` (VODKA). Members who pick the role see the channel; removing the role hides it again.
- Tester channels (`#testers`, `#testers-announcements`, `#tester-log-files-only`) stay Tester-only (staff-assigned, never self-assigned). Staff channels stay staff-only. The Archive category is hidden from regular members and read-only for Moderator/Maintainer/bot.

`sync` writes these as normal channel/category permission overwrites (dry-run shows the `UPDATE ... overwrites for ...` lines and the body includes the matching role allow plus the `@everyone` VIEW deny). With `rules_gate = true`, `Member` is also explicitly denied VIEW on role-gated channels so the category's Member access cannot leak them.

### Posting and updating the messages: `sync --post`

    python community/plan_server.py sync --post              # dry-run (default): reads channel messages (GET only), prints what it would post/edit/pin
    python community/plan_server.py sync --post --execute    # asks you to type: Medusa Bench

Run `sync --execute` first so the channels exist (channels not on the server are skipped with a note). For each configured message (#welcome, #rules, #guides, #releases `release_guide`, #release-prep `release_template`, #share-results `testing_rule`, #help `help_line`, #open-a-ticket `ticket`, #staff-chat `staff_ladder`, and the #roles reaction-role message) it reads the last 100 messages of the channel via `GET /channels/{id}/messages` and looks for the bot's OWN message: first by the message id remembered from earlier `--execute` runs (`community/bot/posted_messages.json`, or `--post-state <file>`), then by the same first line. The dry-run prints one review line per message: `would post new`, `would edit message <id> (matched by stored id|first line)` or `in step`; a `would post new` in a channel where the bot already has messages says so, so a duplicate can be caught before `--execute`. Missing: it posts and pins it. Present but different text: it edits it in place (`PATCH`), so changing `server.toml` and re-running updates the live text. Messages written by people, or by anyone other than the bot, are never touched. #guides folds the how-scoring summary and the verify block too (`fold = ["how_scoring", "hashes_verify"]`); the staff release template lives in #release-prep while #releases shows the public `release_guide` pin. Fill the link placeholders before `--execute`: a message that still contains `<SITE_URL>` or another placeholder is refused (the dry-run lists each message and placeholder, `--execute` exits non-zero before sending anything; `apply` does the same). `sync` leaves channel topics that still have a placeholder unchanged and says so. The bot's user id comes from `GET /users/@me`; if that cannot be read, nothing is posted. Reactions (rules check mark, ticket, roles) are added by the bot when it starts.

### The rules gate switch

`[rules_gate] rules_gate` in `server.toml` is the master switch. The repo ships `rules_gate = false`: `sync` keeps every non-staff category visible to `@everyone` (no Member role needed to read or chat) and the bot neither shows the rules check mark nor grants Member. Set `true` to turn the gate on: every category without `public = true` is hidden from `@everyone` and shown to the `Member` role, and the bot grants Member to whoever reacts on #rules. After flipping it, run `sync` (dry-run, then `--execute`) to rewrite the category permissions and restart the bot with the same config file.

Reconciling the live server: the live deployment may have a different gate state than this repo (the old live `server.toml` had no `rules_gate = true` line, so it was off unless edited there). Decide the wanted state once in this `server.toml`, run `sync` dry-run to see the permission changes, then `--execute`, and make sure the bot process reads that same `server.toml`. Existing Member overwrites are left in place when you switch off; a stale Member VIEW allow overwrite on a role-gated channel or category is reported as a warning in `sync` dry-run (remove it in the client if Members should not see that channel). Role-gated channels stay hidden from `@everyone` either way.

## 6. The bot (`community/bot/medusa_bot.py`)

Always-on Gateway client. It carries the full feature set (reaction roles, rules gate, tickets, welcome, live counters,
results inbox, forum automation) plus the results-site bridge. It must keep running: nothing happens while it is stopped.
Deploy this copy as the live bot; keep the existing `bot_state.json` when replacing the process.

- **Reaction roles** on the #roles message; **rules gate** (only when `[rules_gate] rules_gate = true`: ✅ on #rules grants Member).
- **Tickets**: 🎫 on #open-a-ticket or `!ticket` creates a private channel for you and the staff roles. @everyone and every
  `deny_roles` role (Member) get an explicit VIEW deny so category access never leaks. Staff are pinged via `{staff}`, and a
  duplicate request gets a DM. `!close` locks the channel, it is deleted 24 h later, and events go to #mod-log.
- **Welcome** (`[bot] welcome_on_join`), **live counters** (`👥・Members`, `📈・Results`, each renamed at most once per 10 min and only
  when the number changed). Config text with an unfilled link placeholder is never posted (log code `MB_PLACEHOLDER`).
- **Gate drift**: with `rules_gate = false` the bot still checks, at every start and reconnect, whether the live server hides
  member categories from `@everyone`. If it does, it keeps granting Member on #rules and logs `MB_GATE_DRIFT` until `sync` has
  opened them (or the switch is set to true), so a mismatch never locks new members out.
- Gateway events run off the read loop (ordered per channel, bounded backlog, counter work dropped first: `MB_QUEUE_DROP`),
  start-up retries the instance lookup forever (`MB_DISCOVER_RETRY`), missing roles/channels are skipped and logged once, and
  text from the results site cannot ping (`@everyone`, `@here`, `<@…>` are neutralised).
- **Results inbox**: drop result JSON into `results_inbox/` (next to `bot_state.json`) to post it to #share-results
  and #leaderboard. This is the manual path, used when no site is configured. Local/inbox embeds use the same coral
  (`0xFF7A45`) title (`GPU — score`) and field order (Score, Avg / 1% low, Preset · resolution · FG, Pack, Standing,
  Validity) as the site event embeds; the title/field/color/footer are shared.
- **Forum automation** (`[forums.*]`): bug reports missing a version or bundle get **Needs info**, a reply, and are closed after
  7 days; #settings-by-spec posts are auto-tagged; `!solved` in #help-forum; staff `!tag` / `!untag`.

### Results-site bridge (`[site]` in server.toml, off while `base_url = ""`; set `base_url = "<SITE_URL>"` at migration)
- **Events**: every `poll_seconds` (30) the bot pulls `GET {base_url}/api/v1/bot/events` with `Authorization: Bot $MBENCH_BOT_TOKEN`.
  The cursor (`events_since`), the last 500 event ids and the announcement map live in `bot_state.json`. Delivery is at-least-once:
  a failing event is retried on the next poll and skipped (with a #mod-log note) after 5 failures. Site errors back off up to 10 min
  and never stop the gateway. On first start, `backfill = false` skips events already on the site.
  - `result.accepted` → a coral `0xFF7A45` embed in #share-results with title `GPU — score` and fields Score (`60 fps = 100`),
    Avg / 1% low, Preset · resolution · FG, Pack + hash prefix, Standing (`#rank of n (top X%)` or `not enough data (n/min_n)`),
    Validity + verification tier, ⚠ if flagged; footer `Medusa Bench · self-reported, unverified`; link `<base_url>/r/<id>`.
    Personal runs are never posted.
  - `result.flagged` → ⚠ reaction + #mod-log; `result.deleted` → the post is deleted; `verification.updated` → embed edited +
    #mod-log; `result.claimed` → #mod-log; `leaderboard.updated` → the #leaderboard message is rebuilt from
    `/api/v1/leaderboard` (at most once per 60 s; fixed group via `leaderboard_query`, otherwise the group of the latest change;
    falls back to the local list if the site is down).
- **Results counter** reads `runs_valid` from `/api/v1/stats` (local count if the site is unreachable).
- **Commands** (`!mb <cmd>` or `!<cmd>`): `help`/`commands`, `leaderboard [pack] [gpu] [preset] [fg on|off]` (alias `lb`), `top [n]`,
  `gpu <name>`, `result <id>`, `stats`, `packs`, `link` (one-time link sent by DM only; "open within 10 minutes, works once"),
  `claim <upload_id> <delete_token>` (**DM only**: the bot deletes the message wherever it was posted and never echoes the token),
  `me`, `flag <id> [reason]` (to #mod-log, one per 5 min),
  `verify <id> <self-reported|validated|evidence-attached|staff-reviewed> [note]` (staff roles from `[tickets] staff_roles`),
  plus `!ticket`, `!close`, `!solved`, `!tag`/`!untag`. `help` shows the sample threshold from `[site] min_n` (not a hard-coded
  number) and the site link from `[site] base_url`. Every site-backed command says "not configured" (base_url empty) or
  "unreachable" (site down) instead of failing, and links are built only from `[site] base_url`.

### Run it
Operating the bot on its own computer (fresh clone, state files, restarts, log codes, go-live order): **`community/bot/RUNBOOK.md`**.

    pip install -r community/bot/requirements.txt      # websockets (bounded range), once; Python 3.11 or newer
    $env:FLUXER_BOT_TOKEN = "<token>"; $env:FLUXER_INSTANCE = "fluxer.com"; $env:FLUXER_GUILD_ID = "<server id>"
    $env:MBENCH_BOT_TOKEN = "<site bot token>"         # only when [site] base_url is set; the site stores its SHA-256
    python community/bot/medusa_bot.py [--config community/server.toml] [--log-file community/bot/medusa_bot.log]

State: `bot_state.json` next to the log file. Tokens are read from the environment only and are redacted from logs (both
the Fluxer and the site token). Run `sync --execute` and `sync --post --execute` first so the channels and messages exist.

**Moving the live deployment to this copy** (step by step in `community/bot/RUNBOOK.md`): fill the `<SITE_URL>`, `<PUBLIC_REPO_URL>`,
`<RELEASES_URL>`, `<CHANGELOG_URL>` and `<FLUXER_INVITE_URL>` placeholders once in the bot computer's copy of `server.toml` (and
`[site] base_url = "<SITE_URL>"` when the site bridge is on). Reconcile `rules_gate`: the repo ships `rules_gate = false`, while
the live server was built with the gate (member categories hidden from `@everyone`); until `sync` opens them the bot keeps
granting Member and logs `MB_GATE_DRIFT`. Decide the wanted state, run `plan_server.py sync` dry-run then `--execute` to apply permissions/role-gated channels, and start
the bot with that same config. Copy over `staff_roles`/template only if they differ from the repo, and keep the existing
`bot_state.json` (old keys are read as-is). Replace the bot process with this copy; verify reaction roles, tickets, counters,
`!mb help/leaderboard/link/claim/me/flag/verify`, the site event bridge and token redaction. The live server state was not
inspected from the repo; check drift with `plan_server.py sync` dry-run before applying.

To keep it running on Windows (scheduled task + `community/bot/run_bot.ps1` restart loop, secrets only in the user
environment, state in a data folder outside the clone) follow `community/bot/RUNBOOK.md`.

Tests (offline, fake HTTP/gateway/site): `python community/bot/test_community.py` and `python community/bot/tests/test_bot.py`.

## If your token was ever shared, reset it

Anyone who has seen the bot token (chat, screenshot, logs, a commit) can control the bot. Go to the application's bot settings in Fluxer, reset/regenerate the token, and set the new value only in your shell or user environment. Never paste it in chat or into files in this repo.
