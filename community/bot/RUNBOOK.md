# Medusa Bench community bot: runbook

For whoever runs the bot on its own Windows computer. Commands are PowerShell, run from the root of a clone of this
repository unless a step says otherwise. Placeholders in angle brackets (`<repo URL>`) are values the owner gives you.
Never paste a token into a command line, a file in the clone, a chat or a log.

## 1. What the bot does

`community/bot/medusa_bot.py` is an always-on client for the Medusa Bench server on Fluxer (a Discord-like chat service).
Nothing happens while it is stopped. It:

- grants and removes self-assigned roles from reactions on the #roles message;
- runs the rules gate when it is on (react ✅ on #rules to get Member), and keeps it on by itself while the live server still
  hides member categories (see `MB_GATE_DRIFT` below);
- opens private tickets (🎫 on #open-a-ticket or `!ticket`), locks them on `!close` and deletes them 24 h later;
- renames the two Live Stats counter channels (members, results), at most once per 10 minutes each;
- tags bug reports that lack a version or bundle, closes them after 7 days, auto-tags #settings-by-spec posts;
- posts results to #share-results and keeps the #leaderboard message current (from the results site when `[site] base_url`
  is set, otherwise from JSON files dropped in the results inbox);
- answers `!mb` commands (`!mb help` lists them).

`community/plan_server.py` is the companion tool: `plan` prints the layout, `sync` brings roles, channels and permissions
in line with `server.toml`, `sync --post` posts or edits the bot's pinned messages.

## 2. Requirements

- Windows with PowerShell 5.1 or newer, git.
- Python 3.11 or newer (the tools use `tomllib`; tested with 3.12). Check with `python --version`.
- The packages in `community/bot/requirements.txt` (only `websockets`, in a bounded range).
- Outbound HTTPS to the Fluxer instance (and to the results site when it is switched on). No inbound ports.

## 3. Fresh clone and install

    git clone <repo URL> medusa-bench
    cd medusa-bench
    python --version
    $data = "$env:LOCALAPPDATA\MedusaBot"
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    python -m venv "$data\venv"
    $py = "$data\venv\Scripts\python.exe"
    & $py -m pip install -r community\bot\requirements.txt
    & $py community\bot\test_community.py
    & $py community\bot\tests\test_bot.py

Both test files must end with `OK`. They are offline: fake server, fake gateway, fake site; they need no token.

The data folder (`$data`) is outside the clone, so pulling or re-cloning never touches the bot's state. Everything the bot
writes goes there. Use the same `$data` in every later step (set `$data` and `$py` again in each new shell).

Config: copy the repo's layout into the data folder and work on that copy only. The repo copy keeps its placeholders.

    Copy-Item community\server.toml "$data\server.toml"

After a `git pull` that changed `community\server.toml`, compare and carry the change over by hand:
`git diff HEAD@{1} -- community/server.toml`.

## 4. Environment variables

The bot and `plan_server.py` read these from the process environment only. Neither reads `.env` files or any other
secret file, and neither prints or logs a token (both tokens are redacted from log lines).

| Name | Needed | What |
|---|---|---|
| `FLUXER_BOT_TOKEN` | yes | the bot's token (owner gives it) |
| `FLUXER_INSTANCE` | yes | host of the Fluxer instance, for example `fluxer.com` |
| `FLUXER_GUILD_ID` | yes | the server id |
| `MBENCH_BOT_TOKEN` | only when `[site] base_url` is set | results-site bot token; the name comes from `[site] token_env` |

Store them as user environment variables (kept in the user's registry profile, not in any file of the clone). Typed input
is hidden:

    $s = Read-Host "Fluxer bot token" -AsSecureString
    [Environment]::SetEnvironmentVariable("FLUXER_BOT_TOKEN", [System.Net.NetworkCredential]::new("", $s).Password, "User")
    [Environment]::SetEnvironmentVariable("FLUXER_INSTANCE", "<instance host>", "User")
    [Environment]::SetEnvironmentVariable("FLUXER_GUILD_ID", "<server id>", "User")
    # only with the results site:
    $s = Read-Host "Site bot token" -AsSecureString
    [Environment]::SetEnvironmentVariable("MBENCH_BOT_TOKEN", [System.Net.NetworkCredential]::new("", $s).Password, "User")

Open a new PowerShell window afterwards: only new processes see them. To check that a name is set without showing the
value: `[bool]$env:FLUXER_BOT_TOKEN` (prints `True` or `False`).

## 5. State files: keep them when replacing the old bot

All of these live in the folder of the bot's log file (`--log-file`). With `run_bot.ps1` that is `$data`. An old bot
started without `--log-file` kept them in `community\bot\` of its own checkout.

| File | What | Keep? |
|---|---|---|
| `bot_state.json` | open tickets, bug-report watch list, site event cursor, seen events, result announcements | yes, required |
| `tickets.json` | state of very old versions | copy it as `bot_state.json` only if there is no `bot_state.json` |
| `results_inbox\` with `done\` and `failed\` | manual results inbox | yes (whole folder) |
| `posted_messages.json` | which live message is which configured message (written by `sync --post --execute`) | yes if it exists |
| `medusa_bot.log`, `.log.1` to `.log.3` | log, rotated at 1 MB | optional (history) |
| `runner.log`, `bot_stderr.txt`, `bot_stdout.txt` | written by `run_bot.ps1` | optional |

Losing `bot_state.json` means: open tickets are no longer closed or deleted by the bot, the site cursor restarts at the
current head (no old results re-posted, but recent ones may be missed), and result posts can no longer be edited or removed.

## 6. Keep it running (Windows)

`community\bot\run_bot.ps1` starts the bot with the data folder and starts it again whenever it stops (30 s later, or
5 minutes later when it stopped within a minute of starting). It reads no secrets; the bot gets them from the user
environment. Register it as a scheduled task that starts at logon of the user who owns the environment variables:

    $script = (Resolve-Path community\bot\run_bot.ps1).Path
    $arg = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`" -DataDir `"$data`" -Python `"$py`""
    $act = New-ScheduledTaskAction -Execute "powershell.exe" -Argument $arg
    $trg = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
    $set = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 `
           -RestartInterval (New-TimeSpan -Minutes 1) -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName "MedusaBot" -Action $act -Trigger $trg -Settings $set

`-ExecutionTimeLimit 0` matters: the default limit (72 h) would stop the bot. Do not register the task before step 7
says so. Manage it with:

    Start-ScheduledTask -TaskName MedusaBot
    Stop-ScheduledTask -TaskName MedusaBot          # stops the runner; then also stop the bot process (below)
    Get-ScheduledTaskInfo -TaskName MedusaBot       # LastTaskResult 267009 = running

Find or stop a running bot process (any copy):

    Get-CimInstance Win32_Process -Filter "Name like 'python%'" | Where-Object CommandLine -like "*medusa_bot.py*" | Select-Object ProcessId, CommandLine
    Get-CimInstance Win32_Process -Filter "Name like 'python%'" | Where-Object CommandLine -like "*medusa_bot.py*" | ForEach-Object { Stop-Process -Id $_.ProcessId }

## 7. Going live: safe order

Every `--execute` changes the live server: do each one only with the owner's go-ahead. Dry-runs only read.

1. **Fill the links.** In `$data\server.toml` replace `<SITE_URL>`, `<PUBLIC_REPO_URL>`, `<RELEASES_URL>`,
   `<CHANGELOG_URL>` and `<FLUXER_INVITE_URL>` with the owner's URLs (and set `[site] base_url` if the site is on).
   Check: `& $py community\plan_server.py --config "$data\server.toml" plan | Select-String "placeholders"` prints nothing.
2. **Sync dry-run.**
   `& $py community\plan_server.py --config "$data\server.toml" sync`
3. **Review it with the owner.** Lines starting with `!` are permanent deletions (channels or roles marked `remove = true`;
   their messages are lost). Then the gate: `rules_gate = false` opens the member categories to `@everyone`
   (`UPDATE category ... overwrites for @everyone`); `rules_gate = true` keeps them for Member only. The owner decides;
   change the switch only in `$data\server.toml`. Notes about stale Member overwrites or unwritten topics are listed too.
4. **Sync.** `& $py community\plan_server.py --config "$data\server.toml" sync --execute` (asks you to type the server name).
5. **Post dry-run.**
   `& $py community\plan_server.py --config "$data\server.toml" sync --post --post-state "$data\posted_messages.json"`
   Each message gets one line: `would post new`, `would edit message <id>` or `in step`. A `would post new` in a channel
   where the bot already has messages is flagged: the old copy was not matched (its first line differs). Decide with the
   owner whether to delete the old copy by hand afterwards. A `REFUSED` block means a link is still a placeholder: go back to 1.
6. **Post.** The same command with `--execute`. It records the message ids in `$data\posted_messages.json`, so later
   runs edit these messages even after their first line changes.
7. **Replace the old process.** Stop the old bot (section 6, find and stop). Copy its state files (section 5) into `$data`.
   Then register the task (section 6) and start it: `Start-ScheduledTask -TaskName MedusaBot`.
8. **Smoke checks.**
   - `Select-String -Path "$data\medusa_bot.log" -Pattern "MB_"` shows `MB_START`, then `MB_READY` within a minute, and
     the gate state (`MB_GATE_OFF` or `MB_GATE_ON`). Any `MB_GATE_DRIFT`, `MB_GATE_BROKEN`, `*_MISSING` or `MB_PLACEHOLDER`
     line: see section 8.
   - `Select-String -Path "$data\medusa_bot.log*" -SimpleMatch -Pattern $env:FLUXER_BOT_TOKEN -Quiet` prints `False`.
   - In Fluxer, with a test account: react on #roles (role appears), remove the reaction (role goes); `!mb help` answers;
     `!ticket` opens a private channel, `!close` in it locks it. With the gate on: react ✅ on #rules gives Member.
   - Counters show the current numbers within 10 minutes.
   - With the site on: `!mb stats` shows site numbers, not "bot cache".
   - `Get-Content "$data\runner.log"` has no restart lines.

## 8. Log codes

Every line the operator needs to act on starts with a stable code. Search: `Select-String -Path "$data\medusa_bot.log*" -Pattern "MB_"`.

| Code | Level | Meaning and what to do |
|---|---|---|
| `MB_START` | info | process started (config and state file names). |
| `MB_DISCOVER_RETRY` | warning | the instance could not be reached at start-up; retried forever, waits 2 s doubling to 60 s. Check the network and `FLUXER_INSTANCE`. |
| `MB_READY` | info | setup done after (re)connecting: number of reaction roles, gate on/off, forums, site on/off. |
| `MB_GATE_OFF` | info | `rules_gate = false` and the live server agrees (member categories visible to `@everyone`). |
| `MB_GATE_ON` | info | rules gate active; new members get Member by reacting ✅ on #rules. |
| `MB_GATE_DRIFT` | warning | `rules_gate = false`, but the server still hides the named categories from `@everyone`. The bot keeps the gate on so nobody is locked out. Fix with the owner: run `sync` (dry-run, then `--execute`) to open them, or set `rules_gate = true`. Checked again at every reconnect. |
| `MB_GATE_BROKEN` | warning | the gate is needed but the rules message or the Member role is missing: new members cannot unlock. Run `sync --post` (message) or `sync` (role). |
| `MB_ROLE_MISSING` | warning | a role in `server.toml` is not on the server; its reaction, ticket entry or gate is skipped (logged once per run). `sync` creates it. |
| `MB_CHANNEL_MISSING` | warning | a channel the bot needs is not on the server; that feature is off (logged once per run). |
| `MB_MESSAGE_MISSING` | warning | the #roles reaction message or the ticket message was not found; post it with `sync --post`. |
| `MB_PLACEHOLDER` | warning | `[bot] welcome_text` or `[tickets] template` still has a `<LINK>` placeholder: welcomes are not posted, tickets use a short built-in text. Fill the link. |
| `MB_QUEUE_DROP` | warning | more than 1000 gateway events were waiting; the lowest-value one (counter updates first) was dropped. Rare; repeated lines mean the bot cannot keep up (network or rate limits). |
| `MB_GATEWAY_FATAL` | error | the server refused the connection for good (bad token, version or shard). The bot exits and the runner restarts it every 5 minutes; get a fixed token from the owner. |
| `MB_RUNNER` | (runner.log) | the bot process stopped with this exit code and is restarted. `bot_stderr.txt` holds that run's error output. |

Other lines (`gateway closed`, `site poll failed`, `counter rename failed`) are transient and retried by the bot.

## 9. Owner-only

Ask the owner; do not decide these yourself:

- the bot token, the site token and the #releases webhook: creating, resetting, handing them over;
- the real link values for the placeholders, and switching on the results site (`[site] base_url`);
- the gate decision (`rules_gate`), and approving any `--execute`, above all the `!` deletions in a sync plan;
- deleting old duplicate messages, role order and `@everyone` base permissions in the Fluxer client, granting Tester;
- committing or pushing anything to the repository (the repo copy of `server.toml` keeps its placeholders).
