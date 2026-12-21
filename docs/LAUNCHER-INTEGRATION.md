# For the launcher work: what the site and the Fluxer bot expect

Read this if you change the Rust client (`crates/`, `director/`). The results site (a separate repository,
documented in `docs/SITE-API.md`) and the community bot (`community/bot/`) consume the launcher's output.
Nothing here asks you to add network code.

**Live preview:** the deployed Worker URL (workers.dev or a custom domain) — Worker + D1.
API reference: `docs/SITE-API.md`.

## 1. `.lbshare` (`mbench-share/2`) is a shared contract
- The site re-validates every upload with its own `validate.ts`, and the browser uses its own `validate.js`. Both mirror
  `crates/mbench-score/src/{share,validate}.rs`, including the exact key set (any unknown key is rejected) and every finding code.
- **If you add, rename or remove a field, change a tolerance, or add a finding code in Rust, the site must change too.**
  Otherwise every upload from the new build is rejected (400 `bad_schema` or 422). Preferred: bump the schema id
  (`mbench-share/4`) and document the change in the PR and `CHANGELOG.md`. The site keeps accepting `/1`, `/2` and `/3`.
- Parity tests: `cd site && npm test` (`tests/validate.test.ts`). Running them after a Rust change catches drift.

## 2. Fields the site and bot rely on
| Field | Used for |
|---|---|
| `validity.valid` | Only valid runs are accepted (`not_valid_run` otherwise) |
| `validity.comparability_key` | Strict group (`?grouping=strict`) and result-page standing. `null` = never ranked |
| `personal` | `true` = stored and linkable, never ranked, counted or posted by the bot |
| `pack.pack_id`, `settings.console`/`preset`, `settings.resolution`, `settings.frame_gen_on` | **Broad leaderboard board** (default view): `pack_id \| console-or-preset \| resolution \| fg/nofg` |
| `hw.gpu_name`, `hw.gpu_vendor_id` (hex, e.g. `10de`) | GPU rows, slugs, vendor filter |
| `hw.cpu_model`, `hw.cpu_threads`, `hw.ram_gb` | Shown on every results page (CPU short name, "16T", "32 GB"), CPU and RAM filters, CPU ranking |
| `result.score`, `rendered_fps`, `low1_fps`, `scenes[*]` (incl. `gpu_bound_pct`, `crowd`) | Pages, bot embeds, scene distributions |
| `runtime.family/version/launcher` | Launcher trends page |

Keep resolution strings stable (`2560x1440`) and console/preset ids stable (`series-x`): they are leaderboard filters.
Scene ids in `result.scenes[*].scene` are 0-based indices into the pack's `[[scene]]` order (the client starts at
scene 0); the site displays them as index + 1 and maps them to the pack's scene titles.

Always fill `hw.cpu_model` (the name Windows reports, unedited; the site shortens it), `hw.cpu_threads` (logical processors)
and `hw.ram_gb` (installed RAM, whole GB). Results show the whole PC, and runs with these fields empty drop out of the CPU
ranking and the CPU and RAM filters. If the client later adds more hardware fields (RAM speed, CPU clock and so on), the
site has to be updated before they show anywhere.

## 3. Uploading (today and later)
- **Today (no launcher code needed):** the player opens `<site>/upload.html` and drops `result.lbshare`. A button in the launcher
  that opens that URL and reveals the file in Explorer is enough. Turnstile and a per-IP rate limit protect the endpoint.
- **Later (device approval, not built on the site yet):** `POST /api/v1/upload-sessions` → `{code, url}`, the browser approves,
  then the launcher posts the `.lbshare` with `X-Mbench-Upload-Ticket`. The table exists, but the endpoints do not.
- The response to a successful upload is `{upload_id, delete_token, url, standing, receipt, …}`. If the launcher ever uploads,
  store it as `share-upload.json` in the run folder. The **delete token** is the only way to delete or claim the result.
- Players link results to their Fluxer identity with `!mb link` (browser page) or `!mb claim <upload_id> <delete_token>` (DM to the bot).

## 4. Do not
- Put paths, user names, coordinates, logs or timestamps with time zones into the share file. The site's privacy page promises this.
- Reuse `submission_id`: the site rejects duplicates (409).
