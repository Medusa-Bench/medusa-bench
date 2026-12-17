# Handoff: go live with the community bot and server

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

For the agent or person who runs the bot computer. Read `community/README.md` (design and tools) and
`community/bot/RUNBOOK.md` (every command, state files, log codes) first. This file only says what is
new since the live server was built and which link values to use now.

## Where things live

- Code and configuration: this repository, `https://github.com/Medusa-Bench/medusa-bench` (branch
  `master`). `community/server.toml` is the server layout, `community/plan_server.py` plans and applies
  it, `community/bot/medusa_bot.py` is the bot.
- The website (medusabench.com) is **not** in this repository; it has its own repository.
  `docs/SITE-API.md` describes the results API the bot can read when the site bridge is switched on.

## What changed on `master` since the live server was built (v3: 15 roles, 53 channels)

- `server.toml` is now 17 roles, 10 categories, 44 channels: reworked messages, role-gated visibility, a
  results/leaderboard section, forum automation. Nothing has been applied to the live server yet;
  `sync` shows the difference (read-only).
- Bot hardening (`community/bot/medusa_bot.py`); offline tests pass, never run against the live server:
  - rules-gate drift check: with `rules_gate = false` the bot checks the live category permissions at
    start and on reconnect. If `@everyone` still cannot see the member categories it keeps granting
    Member and logs `MB_GATE_DRIFT`, so a mismatch never locks people out;
  - placeholder guard: `apply` and `sync --post` refuse any message that still holds a `<...>`
    placeholder; `sync` leaves such topics unchanged; the bot never posts config text with one
    (`MB_PLACEHOLDER`);
  - `sync --post` matches the bot's messages by stored id (`--post-state posted_messages.json`), then
    by first line, and prints `would post new` / `would edit` / `in step` per message;
  - counter channels are renamed at most once per 10 minutes, only when the text changed; member events
    no longer call REST; gateway events run through a bounded per-channel dispatcher; REST calls are
    off the gateway loop;
  - start-up retry (`MB_DISCOVER_RETRY`), missing-role/channel reporting, token redaction, pinned
    `websockets`, `run_bot.ps1` restart loop, `RUNBOOK.md`;
  - tests (offline, fake server/gateway/site): `python community\bot\test_community.py` and
    `python community\bot\tests\test_bot.py`.

## Link values to fill in `$data\server.toml`

Fill these in the bot computer's copy (`$data\server.toml`) only. The repository copy of
`server.toml` keeps the placeholders; never commit tokens or the filled copy.

| Placeholder | Value |
|---|---|
| `<SITE_URL>` | `https://medusabench.com` |
| `<PUBLIC_REPO_URL>` | `https://github.com/Medusa-Bench/medusa-bench` |
| `<RELEASES_URL>` | `https://github.com/Medusa-Bench/medusa-bench/releases` |
| `<CHANGELOG_URL>` | `https://github.com/Medusa-Bench/medusa-bench/blob/master/CHANGELOG.md` |
| `<FLUXER_INVITE_URL>` | the server's own invite link (the owner provides it or approves the bot creating one) |

- `[site] base_url`: leave empty for now. The results site is still on sample data and has no site bot
  token configured. Switch it on only when the owner says the site is live.
- The links above work as soon as the repository is public.

## Safe order (details: `community/bot/RUNBOOK.md`, section 7)

1. Clone or pull `https://github.com/Medusa-Bench/medusa-bench`; create `$data` and the venv; run both
   test files (`OK`).
2. Copy `community\server.toml` to `$data\server.toml` and fill the table above. Check:
   `& $py community\plan_server.py --config "$data\server.toml" plan | Select-String "placeholders"`
   prints nothing.
3. Dry-run: `& $py community\plan_server.py --config "$data\server.toml" sync` (read-only). Send the
   owner the lines starting with `!` (permanent deletions: channels or roles marked `remove = true`),
   the gate lines and the stale-topic notes. Do not execute without the owner's OK.
4. Gate decision (owner): the repo ships `rules_gate = false`, while the live server hides the member
   categories from `@everyone`. Either let `sync` open them (`rules_gate = false`) or keep them gated
   (`rules_gate = true` in `$data\server.toml` only).
5. `sync --execute` (asks you to type the server name), then `sync --post --post-state
   "$data\posted_messages.json"` as a dry-run, then the same with `--execute`.
6. Replace the old bot process (RUNBOOK sections 5 and 6): keep `bot_state.json`, `results_inbox\` and
   `posted_messages.json`; start the new copy with `run_bot.ps1` (scheduled task).
7. Smoke checks: RUNBOOK section 7, step 8 (log codes `MB_START`, `MB_READY`, gate state; token
   redaction check; reaction roles; `!mb help`; `!ticket` and `!close`; counters within 10 minutes).

## Rules for the bot computer

- Never commit tokens, environment values or `$data` files; never paste a token into a command line,
  chat or log.
- `--execute` changes the live server: only with the owner's OK, above all the `!` deletions.
- Changes to `community/` in this repository go through a pull request against `master`.
- Ask the owner for: the bot token and any reset; the gate decision; deleting old duplicate messages;
  role order and `@everyone` permissions in the Fluxer client; granting Tester; switching on the
  results site.
