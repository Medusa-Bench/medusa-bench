# Medusa Bench results site: API, events and deploy

The site is a Cloudflare Worker (`site/src/index.ts`) with D1 and plain static pages (`site/public/`).
Deployment and data resets are the owner's job (`site/README.md`).

## Ranking rules (apply to every number the site publishes)
- **Group** = `validity.comparability_key` (stored as `runs.cmp_key`). Runs from different groups are never pooled:
  different preset/console, resolution, frame-gen state, pack hash, game build, runtime or save bucket = different group.
- **Board identity** (`board_key`) = pack id, console/preset, resolution, frame-gen state and save bucket (`?` for a
  missing field). `?grouping=broad` groups the GPU view by board instead of `cmp_key`.
- **Ranked runs** = `valid = 1 AND personal = 0 AND cmp_key IS NOT NULL`. The site only stores valid runs, and a valid
  run is never partial (`PARTIAL_BUT_VALID` is a hard error).
- **Personal ("My settings") runs** are stored and linkable at `/r/<id>`, stored with `personal = 1` and `cmp_key = NULL`,
  and never ranked, aggregated, counted in `runs_valid` or exported. For `mbench-share/1` documents (which have no
  `personal` field) the site treats preset `my-settings` as personal.
- **MIN_N_PUBLIC** (env var; falls back to 20 when unset or invalid): below it, no median, percentile or rank is
  published, only `n` and `enough:false`. `wrangler.toml` sets it to `"1"` so every GPU/group is published; the
  pages still label n < 20 as "low sample". `GET /api/v1/results/:id` and `/results/:id/scenes/:pos` return `min_n`.
- **Standing** of a run within its group: `rank = 1 + count(score > mine)` (ties share the best rank) and
  `percentile = 100 × count(score ≤ mine) / n`, rounded to one decimal. Both are given only when `n ≥ MIN_N_PUBLIC`.
  "Top X%" in the bot is `ceil(rank × 100 / n)`.
- **Outliers**: `SCORE_MAD_OUTLIER` (K = 6 against the same GPU + group, last 500 runs) is a warning flag only. The run
  stays ranked and is shown with a flag marker.
- **Verification tiers**: `self-reported` (the default, used when there is no row) → `validated` → `evidence-attached` → `staff-reviewed`.
  Staff set the `verification` row through the bot (`POST /api/v1/bot/verify`) and a staff-set row always wins. Without a
  row, a run with an attached evidence bundle (T2, `POST /api/v1/results/:id/evidence`) is reported as
  `evidence-attached` everywhere: `GET /api/v1/results/:id`, leaderboard `view=runs`, GPU `recent`, player results and
  the CSV/JSON exports. `evidence_attached` is a separate boolean that stays true whatever the staff tier says.

## Public endpoints
| Method / path | Notes |
|---|---|
| `POST /api/v1/results` | Body: `.lbshare` JSON (`mbench-share/3`, `/2`, `/1`, legacy `lbench-share/1`; `/3` is what is written, older ids are still accepted), ≤ `MAX_BODY_BYTES`. Auth: header `X-Turnstile-Token`, or `X-Upload-Session-Ticket` (alias `X-Mbench-Upload-Ticket`) carrying an approved upload-session ticket instead of Turnstile. A legacy session (created without `payloads`) carries one upload: the ticket is consumed atomically and set to `used` with its `run_id`. A session created with `payloads` carries one upload per listed SHA-256 (up to 6) and accepts only a body whose SHA-256 is listed (403 `payload_not_listed`; a listed payload sent twice: 403 `payload_used`); it becomes `used` when every listed payload is in. For such a session, a body whose exact bytes are already stored answers **200** `{duplicate:true, upload_id, url}` (the existing result, no delete token) instead of 409. Response 201: `{upload_id, delete_token, flags, url, accepted_day, attestation, personal, standing, receipt}`. The first four keys are unchanged from v1. Errors: 400 `bad_schema`, 403 `turnstile` / `invalid_ticket` / `session_pending` / `session_used` / `expired` / `payload_not_listed` / `payload_used`, 409 `duplicate`, 413 `too_large`, 422 `invalid` (`codes`) / `not_valid_run`, 429 `rate_limited` (when the `UPLOAD_LIMIT` binding is present). |
| `GET /api/v1/results/:id` | `{id, accepted_day, accepted_at, flags, attestation, personal, ranked, standing, min_n, group, verification:{tier, decided_at}, evidence_attached, evidence:{sha256, size, created_at}\|null, profile:{id, display, provider}\|null, result:<doc>}` |
| `DELETE /api/v1/results/:id` | `Authorization: Bearer <delete_token>`. Removes the run, its scenes, evidence, party rows, claims, verification and announcement rows, and emits `result.deleted` (+ `leaderboard.updated` if the run was ranked). |
| `POST /api/v1/results/:id/evidence` | Attach an evidence bundle (T2) to an existing run. Auth: `Authorization: Bearer <delete_token>` of that run, or `X-Upload-Session-Ticket` (alias `X-Mbench-Upload-Ticket`) of the upload session that created it. Body: evidence JSON, ≤ 256 KiB (65,536-byte share limit does not apply here). Response 201 on first attach / 200 on idempotent repeat or replace: `{upload_id, attached:true, sha256, size, created_at, via:"delete_token"\|"upload_session"}`. Errors: 400 `bad_schema`, 401 `token_required`, 404 `not_found_or_bad_token`, 413 `too_large`, 422 `evidence_mismatch`, 429 `rate_limited` (`UPLOAD_LIMIT`, key prefix `evidence:`). |
| `GET /api/v1/results/:id/evidence` | Public metadata only: `{upload_id, attached, sha256, size, created_at}` (nulls when nothing is attached; 404 if the run is unknown). With `?include=body` and `Authorization: Bot <token>` (staff/bot only) the parsed stored bundle is added as `body`. Never returns the raw contents publicly. |
| `POST /api/v1/upload-sessions` | Create a pending device-approval session (rate-limited by `SESSION_LIMIT`, key prefix `session:`). Optional body `{payloads:[<sha256 hex>, …]}` (1 to 6 distinct lower-case hex digests of the exact files to be sent; anything else: 400 `bad_request`). Without a body: response 201 `{code, ticket, url:"<site>/device?code=<code>", expires_at}` (unchanged). With `payloads`: 201 `{code, ticket, url, expires_at, expires_in, results}` (`expires_in` seconds, `results` = number of listed payloads). `code` is 8 base32 chars (5 bytes); `ticket` is 52 base32 chars (32 bytes, secret to the creating client); both hashed with SHA-256 before storage; TTL 10 minutes. Bot/CLI friendly: no body needed. |
| `GET /api/v1/upload-sessions/:code` | Poll one session. Needs the matching ticket in `X-Upload-Session-Ticket` (alias `X-Mbench-Upload-Ticket`) or `Authorization: Bearer <ticket>`; missing ticket 401 `ticket_required`, unknown code or mismatched ticket 404 `not_found` (no oracle). Returns `{status:"pending"\|"approved"\|"used"\|"expired", expires_at, approved_at, used_at, upload_id}`; lazily marks past-expiry pending/approved sessions `expired`. Rate-limited before any lookup (same answer whether or not the code exists) by `POLL_LIMIT` (60/60 s per address and code, key `poll:<code>:<ip>`) and `POLL_IP_LIMIT` (300/60 s per address, key `pollip:<ip>`): 429 `rate_limited` with `Retry-After: 60`. |
| `GET /api/v1/upload-sessions/:code/info` | For the approval page, no ticket: `{status, expires_at, results}` (`results` = listed payloads, 1 for a legacy session). Unknown code 404 `not_found`. Rate-limited by `SESSION_LIMIT` (key prefix `sessioninfo:`). |
| `POST /api/v1/upload-sessions/:code/approve` | Browser approval after Turnstile. Body `{turnstile_token, results?}` or header `X-Turnstile-Token`. When `results` is given it must equal the session's count (else 409 `count_mismatch`), so the person approves the number the page showed. Returns 200 `{status:"approved", expires_at}` (idempotent when already approved); 403 `turnstile`, 403 `expired`, 404 `not_found`, 409 `used`. |
| `POST /api/v1/parties` | Body `{results:[{upload_id, delete_token}, …]}` (2 to 10 distinct runs, each proven with its delete token; rate-limited by `SESSION_LIMIT`, key prefix `party:`). Response 201: `{code, url:"<site>/party?code=<code>", expires_day, results:[upload_id…]}`. `code` is 8 base32 chars shown once; only its SHA-256 is stored in `party`. `expires_day` = created UTC day + 7; valid while `today < expires_day`. Errors: 400 `bad_request`, 404 `not_found_or_bad_token`, 429 `rate_limited`. |
| `GET /api/v1/parties/:code` | Public views of the linked runs (same shape as `GET /api/v1/results/:id`, sorted by score descending): `{expires_day, runs:[…]}`. Unknown, malformed or expired code -> 404 `not_found_or_expired`. |
| `GET /api/v1/results/:id/scenes/:pos` | `:pos` is the 0-based scene id (the `scene` field in the share file, matching the pack's scene array order). Returns `{upload_id, pos, group_key, scene:<full v2 scene>, distribution:{metric:"rendered_fps", n, median, p10, p90, enough}\|null, min_n}` |
| `GET /api/v1/leaderboard` | Query: `group_key`, `pack_sha256`, `pack_id`, `preset`, `console`, `resolution` (`1080p`/`1440p`/`4k` aliases), `frame_gen=0\|1`, `gpu` (substring), `vendor=nvidia\|amd\|intel`, `launcher` (profile id, exact), `launcher_version` (exact), `gpu_exact` (full GPU name, for one GPU's runs), `cpu` (short CPU name, exact; any other text is a case-insensitive substring of the short or raw name), `ram` (GB, exact), `view=gpus\|cpus\|runs`, `sort=score\|date` (plus `best`/`n` for gpus), `limit` ≤ 200, `offset`. The gpus view also returns `histogram` (`{lo, step, counts[]}` of every score in the board). Launcher filters narrow both the board choice and the rows. GPU rows carry `launcher` (most common profile id) and `launchers_n` (distinct launchers); runs rows carry `launcher`, `launcher_version`, `launcher_family`, `title_build` and the PC: `cpu` (raw), `cpu_name` (short), `cpu_vendor` (`amd`/`intel`/null), `cpu_threads`, `ram_gb`. Every response has `boards` (all boards, unfiltered, for the board picker), `facets.launchers` (`[{launcher, n, versions:[{version, n}]}]`) and, for the chosen board, `facets.cpus` (`[{cpu, vendor, n}]`, short names, busiest first) and `facets.rams` (`[{ram_gb, n}]`, ascending). See below. |
| `GET /api/v1/config` | `{turnstile_site_key, turnstile_stub, demo, client_version, download_url, github_url, fluxer_url, community_url, kofi_url}`. `demo` is true when `DEMO_DATA = "1"` (the database holds `seed/demo.sql` sample runs); pages then show a "Sample data" pill. Links come from `[vars]` (`CLIENT_DOWNLOAD_URL`, `GITHUB_URL`, `FLUXER_INVITE_URL`, `KOFI_URL`); empty, placeholder or non-http(s) values are `null` and the pages show that button disabled with a "Coming soon" tooltip. `community_url` is the old name of `fluxer_url` and always has the same value (`COMMUNITY_URL` is still read when `FLUXER_INVITE_URL` is empty). |
| `GET /api/v1/gpus/:slug` | Slug (`nvidia-geforce-rtx-4070`) or name, case-insensitive. Returns `{gpu, slug, vendor, min_n, groups:[group + n, enough, median, p10.., best, best_upload_id, rank, n_gpus_ranked, histogram], recent:[…30], best}`. Groups are strict `cmp_key`s; `?grouping=broad` groups by board instead. `histogram` = `{lo, step, counts[]}` of this GPU's scores. Optional `launcher` and `launcher_version` filter groups, ranks and `recent` (30 runs, with launcher fields and `board_key`); `launchers` is this GPU's unfiltered launcher facet. `recent` rows carry `cpu`, `cpu_name`, `cpu_vendor`, `cpu_threads`, `ram_gb`; `cpus` is the top 5 CPUs paired with this GPU (`[{cpu, vendor, n}]`, ranked runs, launcher filters applied) and `n_runs` their total. |
| `GET /api/v1/packs` | `{packs:[{pack_id, version, title, pack_sha256\|null, license, current, n_runs, scenes:[{id, title, class, tags, unscouted}]}]}` |
| `GET /api/v1/stats` | `{runs_total, runs_valid (non-personal), runs_ranked, runs_today, gpus, packs, latest_accepted_at, daily:{since, runs:[{day,n}], new_gpus:[{day,n}]}}` (daily: last 90 days, public runs; GPUs by first-seen day) |
| `GET /api/v1/players/:profile_id` | Claimed profile with its results and best run per group (used by the `/p/<id>` player page). `provider_user_id` is never returned. |
| `GET /api/v1/export/results.csv` / `.json` | CC0 dump of the latest 5,000 valid non-personal runs, with `source_url` and `added_to_database`. CSV cells are guarded against formula injection. |
| `GET /api/v1/health` | `{ok, db:"ok"\|"error", time}`. Returns 503 when D1 fails. |
| `GET /api/v1/link/:code`, `POST /api/v1/link` | Used by the `/link?code=` page. POST `{code, results:[{upload_id, delete_token}]}` claims runs whose delete tokens this browser holds (at most 50 results per code). The code is single-use and expires after 10 minutes. |
| `GET /api/v1/aggregates/gpu`, `/aggregates/launchers` | Legacy shape is kept. Rows are now per (GPU or launcher version) × `group_key` and include a `group_key` field. `/aggregates/launchers`: `launchers` rows are per (board, launcher profile id, version) with `launcher`, `family`, `version`, `board_key`, `group_key`, `first_day`, `n`, `median`, `p10`, `p90`, `cv`, `regression`; regression compares each version with the previous one of the same launcher on the same board (5+ runs each). `profiles` rows are per (board, launcher): `n`, `median`, `p10`, `p90`, `latest_version`, `last_day`. |
| `GET /data/launchers.json` | Static. Launcher profiles generated from `crates/mbench-runtime/profiles/launchers.json` and `compat-matrix.json` by `site/scripts/sync-launchers.mjs` (`npm run sync:launchers`; `npm run deploy` runs it first). `{schema: "mbench-site-launchers/1", profiles:[{id, display, order, tier, family, vicehook, status: supported\|untested, supported_versions, last_verified, matrix:[{version, game_build, status, last_verified, note}]}]}`. Pages map `runtime.launcher` to `display`; an id not in the file shows raw with "unlisted". Status per run: first matrix row whose version and game build patterns match; no row is untested. |

### Evidence bundles (T2)
`POST /api/v1/results/:id/evidence` accepts one JSON document up to **256 KiB** (`EVIDENCE_MAX_BYTES`, depth ≤ 32):
- **Bare `mbench-evidence/1`** (the `evidence.json` from a run): `{schema:"mbench-evidence/1", attestation, threat_model, launches:[{launch, windows:[{t_end_ms, n_frames, fps, ms_per_frame, in_world, in_break}]}], director_counts, nonce_chain_digest}`. `launches` is 1..256, windows total 0..20000, tokens `[A-Za-z0-9._-]{1,64}`; the evidence hash is SHA-256 over the exact request text.
- **Wrapper `mbench-evidence-bundle/1`**: only these top-level keys: `schema, evidence, run?, diagnostics?, manifest?, evidence_sha256?`. `evidence` is an `mbench-evidence/1` object; the evidence hash is SHA-256 over its compact JSON (`JSON.stringify(evidence)`). Note: a raw `evidence.json` written by Rust may serialize some numbers differently (e.g. `60.0` vs `60`), so its file SHA-256 can differ from the compact-JSON hash; clients wrapping an authentic `run.json` must either send the compact-JSON hash as the claim or omit the raw `evidence_ref` claim. `run` (if present) is an object with a string `schema` (e.g. `mbench-run/2`) and may carry `evidence_ref.present.file_sha256` or `evidence_sha256`; `diagnostics` is an object; `manifest` is a string or object; `evidence_sha256` is 64 lowercase hex.

Every hash claim — the wrapper's `evidence_sha256`, the wrapper `run`'s evidence hash, and any `evidence_sha256` / `evidence_ref` claim in the stored run document — must equal the evidence hash, otherwise the upload is rejected with 422 `evidence_mismatch`. The validated text is stored in the `evidence` table (`run_id` PK with `ON DELETE CASCADE`, `sha256`, `size`, `body`, `via`, `created_at`). The bundle is never executed or rendered as HTML; public routes expose metadata only, and `?include=body` requires the bot token. Re-posting the same hash is an idempotent 200; a different valid bundle replaces the row (200). The `/r/<id>` page shows an "Evidence attached" badge (and the T2 tier) plus a small attach form; uploads from this browser prefill the stored delete token.

### Device-approval upload sessions
1. Client/launcher: `POST /api/v1/upload-sessions` (rate-limited; optional body `{payloads:[sha256…]}`) -> `{code, ticket, url, expires_at}` (+ `expires_in`, `results` with payloads; 10 minutes; only SHA-256 of code and ticket stored in `upload_sessions`, the listed digests in `payloads`, each upload in `upload_session_items`).
2. User opens `url` (`/device?code=<code>`) in a browser, sees how many results will be published and the same consent disclosure as `/upload`, passes Turnstile and approves: `POST /api/v1/upload-sessions/:code/approve`.
3. Client polls `GET /api/v1/upload-sessions/:code` with the ticket until `status` is `approved` (or `expired`).
4. Client sends the `.lbshare` to `POST /api/v1/results` with `X-Upload-Session-Ticket: <ticket>` (or `X-Mbench-Upload-Ticket`) instead of `X-Turnstile-Token`. The ticket is consumed atomically (`status='used'`, `used_at`, `run_id`); replay returns 403 `session_used`, a pending session 403 `session_pending`, and an expired one 403 `expired`. The same ticket can later attach evidence to its own run (`via:"upload_session"`).

### Launcher upload: `mbench-fetch upload`
`mbench-fetch upload --file <path> [--file <path> …]` (1 to 6 `.lbshare` files, each a plain file in the
runs folder, at most 65,536 bytes, valid, not partial, privacy self-test clean) runs the flow above with
`payloads`. It is the only sender; `MBENCH_NO_UPLOAD` (any value but empty or `0`) refuses every upload.
Its stdout, one line each, in this order:

| Line | Meaning |
|---|---|
| `CODE <code> <seconds>` | `<code>` is exactly 8 characters `[a-z2-7]`, `<seconds>` 60..=900. The launcher opens `https://medusabench.com/device?code=<code>` itself. |
| `APPROVED` | The person approved; sending starts. |
| `RESULT <n> <new\|existing> https://medusabench.com/r/<id>` | File `<n>` (1-based, `--file` order) is on the site; `<id>` is 26 characters `[a-z2-7]`. `existing`: the site already held these exact bytes. |
| `OK: <sentence>` | Last line, exit 0. |
| `REFUSED <CODE>: <sentence>` | Last line, exit 3. RESULT lines printed before it are published. |

Refusal codes: `FETCH_USAGE`, `UPLOAD_DISABLED`, `UPLOAD_FILE_INVALID`, `UPLOAD_FILE_TOO_LARGE`,
`UPLOAD_NOT_A_RESULT`, `UPLOAD_PARTIAL`, `UPLOAD_NOT_VALID`, `UPLOAD_PRIVACY`, `UPLOAD_SAME_FILE`,
`UPLOAD_TOKEN_FOLDER`, `UPLOAD_NETWORK`, `UPLOAD_SESSION_FAILED`, `UPLOAD_RATE_LIMITED`, `UPLOAD_BAD_ANSWER`,
`UPLOAD_REDIRECT`, `UPLOAD_SESSION_LOST`, `UPLOAD_EXPIRED`, `UPLOAD_TIMEOUT`, `UPLOAD_REJECTED`,
`UPLOAD_TOKEN_NOT_SAVED`, and (0.1.5) one code per reason the site gives for a part that cannot join its
benchmark (409 `session_conflict`): `UPLOAD_CONFLICT_TEST`, `UPLOAD_CONFLICT_PART_COUNT`,
`UPLOAD_CONFLICT_PACK`, `UPLOAD_CONFLICT_PART`, `UPLOAD_CONFLICT_SETUP`, `UPLOAD_CONFLICT_FULL`,
`UPLOAD_CONFLICT_EXPIRED`, and `UPLOAD_CONFLICT` for a reason this helper does not know (the site's word is
never echoed). Before 0.1.5 the helper printed the general rejection code for all of them.

The sentence after the code is for a person reading the helper's output by hand. The launcher never shows
it: it keeps only the code and shows its own fixed sentence for it (a code it does not know, for example
from a newer helper, gets a general sentence; any other `UPLOAD_CONFLICT_*` code gets the general sentence
for a part that cannot join). So a new reason needs a new code here and a sentence in the launcher
(`crates/mbench-ui/src/upload.rs`); `crates/mbench-ui/testdata/helper-upload-conflict.txt` holds the helper's
real output for each reason, and tests on both sides check it. Nothing goes to stderr. The ticket stays in memory; a new result's delete token is
written to `%LOCALAPPDATA%\mbench\upload-tokens\<id>.json` (`mbench-upload-token/1`, protected folder) and
never printed. Redirects are never followed (any 3xx is a refusal), a POST is never retried, polling stops
at the code's lifetime, and every answer is capped (4 KiB session/poll, 32 KiB upload) and parsed strictly.
A 429 while polling is not a failure: the next poll waits 20 s instead of 3 s (the code's lifetime still
bounds the wait).

The launcher starts the helper with stdin a pipe it holds open and never writes to, in a job without
kill-on-close. When that pipe ends (the launcher closed or crashed) before the approval, the helper exits
at once with exit code 4 and no last line; nothing is sent. Once the approval is accepted it no longer
depends on the launcher: it sends every file, saves each delete token before printing that file's
`RESULT` line, and ignores a broken stdout. It always ends itself 35 minutes after it started (exit code
5, no last line), past the longest legitimate upload.

0.1.6: after each `RESULT` line the launcher writes `upload-link.json` into that part's run folder
(`mbench-upload-link/1`: `schema`, `upload_id`, `url`, nothing else; never a delete key). History and the
Results page read it to show "On medusabench.com" or "Incomplete on medusabench.com: k of n parts"; a file
that does not pass the same checks as a `RESULT` line is ignored. The share file itself is not used to find
an upload: the launcher can rebuild it later (another verdict, a newer format), which changes its SHA-256.
Uploads made before 0.1.6 have no such file and are not shown.

### Launcher delete: `mbench-fetch delete`
`mbench-fetch delete --id <id> [--id <id> …]` (1 to 6 distinct result ids, each 26 characters `[a-z2-7]`;
no other option) removes uploaded results with the delete keys `upload` saved. For each id in order it reads
`%LOCALAPPDATA%\mbench\upload-tokens\<id>.json` (the folder must be a plain folder with the protected DACL
it was made with; the file a plain file of at most 4 KiB with exactly the five `mbench-upload-token/1`
keys, this id and its result address), then sends `DELETE /api/v1/results/<id>` with
`Authorization: Bearer <key>`. Same hardening as `upload`: HTTPS to the site only, redirects never followed
(any 3xx is a refusal), the answer capped at 4 KiB and parsed strictly, never retried. An id the site
already reported (it removes every part of the benchmark that came from the same upload) is not sent again.
`MBENCH_NO_UPLOAD` does not apply: removing sends nothing of the PC's.
Its stdout, one line each:

| Line | Meaning |
|---|---|
| `DELETED <id>` | The site removed this result (one line for every id its answer lists). Its key file is then removed. |
| `GONE <id>` | The site has no result with this id for this key (404 `not_found_or_bad_token`): already removed, or the key does not match. The key file stays. |
| `DONE` | Last line, exit 0. |
| `REFUSED <CODE>: <sentence>` | Last line, exit 3. Lines printed before it stay true. |

Refusal codes: `FETCH_USAGE`, `DELETE_KEY_MISSING` (no key for that id on this PC), `DELETE_KEY_FOLDER` (the
key folder is a link or not protected), `DELETE_KEY_INVALID` (the key file is not one the helper wrote),
`DELETE_NETWORK`, `DELETE_RATE_LIMITED`, `DELETE_REDIRECT`, `DELETE_BAD_ANSWER` (garbled, oversized or
unexpected answer: the result may or may not be removed), `DELETE_FAILED` (any other status). At most 48
`DELETED`/`GONE` lines are printed. The key is never printed. The launcher asks in its own window first
("Remove this benchmark from medusabench.com? ..." with Remove / Keep), passes the ids read from the part
folders' `upload-link.json` files when it asked (if a link changed before Remove, for example by a new upload,
it sends nothing and closes the question), reads only these closed lines and codes, shows its own
sentence, and removes the link file of every part reported `DELETED` or `GONE`. `GONE` is never shown as a
sure removal: the launcher says in the warning colour that the site has no result for the delete key on
this PC (removed already, or the key does not match) and offers that part's page to check.

```sh
S=$(curl -s -X POST https://medusabench.com/api/v1/upload-sessions)
# open the url field in a browser; then:
curl -s -H "X-Upload-Session-Ticket: <ticket>" https://medusabench.com/api/v1/upload-sessions/<code>
curl -s -X POST -H "X-Upload-Session-Ticket: <ticket>" --data-binary @result.lbshare https://medusabench.com/api/v1/results
```

Pages `/device` and `/party` are served by the Worker with CSP/security headers like `/r`, `/gpu`, `/p`.

### Party codes
`POST /api/v1/parties` links 2 to 10 runs after checking each run's delete token (no partial writes; one bad token fails the whole request with 404 `not_found_or_bad_token`). The returned 8-character code is shown once and stored only as SHA-256 in `party (code_hash, run_id, expires_day)`; `expires_day` is the created UTC day + 7 and the code is valid while `today < expires_day`. `GET /api/v1/parties/:code` returns `{expires_day, runs:[…]}` with each run as the public result view (sorted by score). Deleting a run removes its party rows. `/party?code=<code>` or `/party/<code>` renders the linked runs side by side with the same-setup guard and score deltas from `compare-core.js`.

### Leaderboard resolution
1. If `group_key` is given, that group is used. Otherwise the column filters (pack, preset, console, resolution, frame_gen)
   select the matching ranked runs, and the **busiest** `cmp_key` among them becomes the group. The response always echoes
   `group_key`, a readable `group` and the alternatives in `groups`.
2. `gpu`, `vendor`, `cpu` and `ram` narrow the **rows** inside the group, never the group itself.
3. `view=gpus` returns one row per GPU: `{rank, gpu, slug, vendor, n, median, p10, p25, p75, p90, best, best_upload_id, enough:true}`.
   **Ghost rows** follow (this is the documented choice): GPUs with `n < min_n` appear after the ranked rows as
   `{gpu, slug, vendor, rank:null, n, enough:false}` with no numbers. The response also carries `n_ranked` and `n_pending`.
   `view=cpus` has the same shape, one row per CPU short name (raw names that differ only in "(R)", "CPU", "8-Core Processor"
   and so on merge): `{rank, cpu, slug, cpu_vendor, cpu_raw, cpu_threads, gpus_n, n, median, ..., enough}`. It is the median of every
   run with that CPU on the board, whatever the GPU, so it mixes GPUs; read it next to the GPU ranking.
4. `view=runs` returns individual runs `{rank, upload_id, score, gpu, vendor, cpu, cpu_name, cpu_vendor, cpu_threads, ram_gb, preset, console,
   resolution, frame_gen_on, pack_id, date, accepted_day, flags, verification}`, sorted by score (`rank` is null with `sort=date`).
   CPU short names: `site/src/lib.ts` `cpuInfo` strips "(R)", "(TM)", "CPU", "@ x.xGHz", "n-Core Processor", "nth Gen", the
   vendor word and "with Radeon Graphics" ("AMD Ryzen 7 9800X3D 8-Core Processor" is "Ryzen 7 9800X3D").
5. Every response includes `{min_n, n_groups, n_runs, filters, facets:{packs, presets, resolutions, vendors, launchers, cpus, rams}}`.
   It is cached with `public, max-age=60, stale-while-revalidate=300`.

### Receipt
`{schema:"mbench-receipt/1", upload_id, payload_sha256, accepted_at, sig?}`. `sig` = hex HMAC-SHA256 with `RECEIPT_KEY` over
`schema + "\n" + upload_id + "\n" + payload_sha256 + "\n" + accepted_at`. It is omitted when `RECEIPT_KEY` is unset.
The receipt only proves that the site accepted the upload. It does not prove the measurement.

## Bot API
Every bot route needs `Authorization: Bot <MBENCH_BOT_TOKEN>`. The Worker compares `sha256(token)` to the secret
`BOT_TOKEN_SHA256` in constant time. If the secret is unset, these routes return **503** `bot_api_disabled`; a wrong
token returns 401.

| Route | Body / query | Result |
|---|---|---|
| `GET /api/v1/bot/events?since=<event id>&limit=≤100` | `since` empty means from the start. `since=latest` returns the head only. An unknown or pruned id returns `{events:[], next:<head>, reset:true}`. | `{events:[envelope…], next}` in insertion order. Increments `attempts` and sets `delivered_at`. |
| `POST /api/v1/claims` | `{upload_id, delete_token, provider, provider_user_id, display}` | Checks `sha256(delete_token)` against `runs.del_hash`, upserts the profile and claims the run. Returns 200, 404 for a bad token, or 409 if another profile already claimed it. Emits `result.claimed`. |
| `POST /api/v1/bot/link` | `{provider, provider_user_id, display}` | `{code, url:"<site>/link?code=…", expires_at, profile_id}`. One-time, 10-minute code; only its hash is stored. |
| `POST /api/v1/bot/verify` | `{upload_id, tier, by, note}` | Upserts the `verification` row and emits `verification.updated`. |
| `GET /api/v1/bot/profile?provider=&provider_user_id=` | | Profile, its results and best per group (used by `!mb me`). 404 if not linked. |

Display names are sanitized: no control characters, no `<>@`, backticks or markdown, at most 64 characters.
`provider_user_id` is never returned by public routes.

### Event envelope `mbench-event/1`
```json
{ "schema": "mbench-event/1", "id": "evt_…", "type": "result.accepted", "created_at": "2026-12-14T15:49:00Z",
  "site": "https://bench.example", "data": { } }
```
| type | data |
|---|---|
| `result.accepted` | `upload_id, url, accepted_day, score, score_basis, partial, personal, rendered_fps, frame_gen_fps, low1_fps, gpu, gpu_vendor, driver, cpu, ram_gb, preset, console, resolution, frame_gen_on, pack_id, pack_sha256, runtime{family,version}, launcher, game{title_build}, date, validity{valid,codes,comparability_key}, flags, standing, verification, scenes[{scene,fps_median,rendered_fps,low1_fps}]`. Also emitted for personal runs, with `personal:true`; the bot does not post those. |
| `result.flagged` | `{upload_id, flags, reason}`. Emitted as a **separate** event alongside `result.accepted` when the upload carries flags. |
| `result.deleted` | `{upload_id, by:"owner"}` |
| `leaderboard.updated` | `{group_key, pack_id, pack_sha256, preset, console, resolution, frame_gen_on, changed, upload_id}`. Emitted only when a ranked run is added or deleted. There is no `top` list; the bot reads `/api/v1/leaderboard`. |
| `verification.updated` | `{upload_id, tier, by, note}` |
| `result.claimed` | `{upload_id, profile_id, display, via:"bot"\|"link"}` |

Delivery is **at-least-once**. The bot dedupes by `id` and its handlers are idempotent.

## Scheduled maintenance (cron)
`wrangler.toml` has `[triggers] crons = ["0 * * * *"]` (hourly) and the Worker default export's `scheduled` handler calls
`runMaintenance(env, now)`. Each invocation is idempotent and bounded (at most 500 rows — or 500 party codes — per statement):
- `upload_sessions`: pending/approved rows past `expires_at` become `status='expired'`; expired/used rows whose `expires_at` is more than 30 days old are deleted.
- `link_codes`: rows past `expires_at` are deleted.
- `party`: rows for codes whose `expires_day <= today` (UTC) are deleted (all runs of that code).
- `events`: rows older than 30 days (`created_at`) are deleted; the bot's unknown/pruned cursor handling still applies.
- `daily_stats` (migration 0005): upserts the last 7 UTC days with `day, runs_valid` (valid non-personal runs accepted that day), `runs_uploaded` (every accepted run that day, including personal), `gpus` (valid non-personal GPUs first seen that day), `updated_at`.

Runs, scenes, claims, verification, evidence, packs, profiles and announcements are never pruned by the cron. `GET /api/v1/stats` and `GET /api/v1/health` are unchanged.

## Static update manifest (`GET /downloads/latest.json`)
The launcher's update check reads a static asset, `site/public/downloads/latest.json`, served by the Worker's
`env.ASSETS.fetch` fallthrough at `https://medusabench.com/downloads/latest.json` (no Worker code, D1 table or
CORS change). `site/public/_headers` adds `Cache-Control: public, max-age=300` for `/downloads/*`. Schema
`mbench-update/1`:
```json
{
  "schema": "mbench-update/1",
  "version": "0.2.0",
  "build_tag": "v0.2.0-rc1",
  "published_at": "2026-12-20T12:00:00Z",
  "summary": "Short plain-text line (300 chars cap)",
  "notes_url": "https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0-rc1",
  "min_version": "0.1.0",
  "published": true,
  "files": {
    "zip": {
      "url": "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.2.0-rc1/medusa-bench-v0.2.0-rc1.zip",
      "size": 12345678,
      "sha256": "<64 lower-case hex>"
    }
  }
}
```
Rules enforced by `mbench-fetch` and the committed-manifest test: response max 64 KiB; closed fields and
printable ASCII only; `version` semver and `build_tag` = `v` + version (+ optional `-suffix`); `published_at`
UTC `YYYY-MM-DDTHH:MM:SSZ`; optional `summary` (max 300 chars), `notes_url` and `min_version`; `published`
defaults to true and requires `files.zip` (`files.zip: null` is allowed only while unpublished); `files.zip`
has exactly `url`, `size` (1..=256 MiB) and lower-case `sha256`; `zip.url` is HTTPS on
`github.com/Medusa-Bench/medusa-bench/releases/download/<build_tag>/<name>.zip` only (the site is not a
zip host, so the site alone cannot deliver an update). The repo copy is `"published": false` with `files.zip: null`, so it
never advertises a missing asset until a release exists. Generate it with
`tools\release\make-manifest.ps1` (writes the manifest and `SHA256SUMS`); publishing is a separate owner step.

## Environment
| Name | Kind | Purpose |
|---|---|---|
| `MAX_BODY_BYTES`, `MIN_N_PUBLIC`, `SCREENSHOTS_ENABLED` | var | as before |
| `TURNSTILE_STUB` | var | `"1"` = any token passes (local and staging only). **Production: `"0"`** plus the real widget on `/upload` and `/device`. |
| `TURNSTILE_SITE_KEY` / `TURNSTILE_SECRET` | var / secret | Turnstile |
| `SITE_URL` | var (optional) | Canonical origin for event, link, device, party and export URLs |
| `RECEIPT_KEY` | secret (optional) | Receipt HMAC |
| `BOT_TOKEN_SHA256` | secret | hex SHA-256 of the bot's `MBENCH_BOT_TOKEN`. Unset = bot API off (also off for `GET /api/v1/results/:id/evidence?include=body`). |
| `UPLOAD_LIMIT`, `SESSION_LIMIT`, `POLL_LIMIT`, `POLL_IP_LIMIT` | Workers rate-limit bindings (`wrangler.toml`) | `UPLOAD_LIMIT` guards `POST /api/v1/results` (5/60 s per IP) and evidence uploads (key prefix `evidence:`); `SESSION_LIMIT` guards session creation (`session:`) and party creation (`party:`) 10/60 s per IP; `POLL_LIMIT` (60/60 s per IP and code, `poll:<code>:`) and `POLL_IP_LIMIT` (300/60 s per IP, `pollip:`) guard session polling. Keys use the connecting IP transiently and are never stored. |
| `[triggers] crons` | Worker trigger (`wrangler.toml`) | `["0 * * * *"]` hourly maintenance/rollups (registered on deploy). |
| `IP_SALT` | secret | reserved. IP hashing is **not** implemented, and the privacy page says so. |

## Deploy (owner runs these; the build agent never did)
```
cd site
npm install
npx wrangler login
npx wrangler d1 create lbench                     # paste database_id into wrangler.toml
npx wrangler d1 migrations apply lbench --remote  # 0001 to 0005
node scripts/seed-packs.mjs --out seed/packs.sql [--hashes hashes.json]   # hashes from `mbench pack check`
npx wrangler d1 execute lbench --remote --file seed/packs.sql
npx wrangler secret put TURNSTILE_SECRET
npx wrangler secret put RECEIPT_KEY
npx wrangler secret put BOT_TOKEN_SHA256          # value = sha256 hex of the bot token, e.g.
#   python -c "import hashlib,os;print(hashlib.sha256(os.environ['MBENCH_BOT_TOKEN'].encode()).hexdigest())"
# set TURNSTILE_STUB = "0" in wrangler.toml for production, then:
npx wrangler deploy
```
Then add a WAF rate-limit rule on `POST /api/v1/results` (for example 5 per 10 minutes per IP) and point a watchdog at `/api/v1/health`.
Static pages get their CSP from `public/_headers`. Worker-served HTML (`/r/*`, `/gpu/*`, `/p/*`) gets the same
headers in code; `/r/<id>` and `/gpu/<slug>` also get their title, description and og/twitter tags replaced
from the D1 row (escaped; unknown ids keep the static tags). Every page's default social image is the 1200x630
`/img/og-default.png`.

## Tests
`cd site && npm test` runs the Worker against the real migrations on `node:sqlite` (`tests/helpers.ts` provides a D1
stand-in), the validator parity tests (TS vs `public/validate.js`), lib unit tests, the pack-seed test and the pass 3
suite (`tests/pass3.test.ts`: evidence, upload sessions, party codes, scheduled pruning/rollups, helper units).
`npx tsc --noEmit` typechecks `src/`.
