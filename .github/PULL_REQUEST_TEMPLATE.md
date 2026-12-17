## Summary

<!-- What does this change do, and why? One focused change per PR. -->

## Scope and non-goals

<!-- What is in scope, and what is deliberately left out. -->

## Risk

<!-- LOW / MEDIUM / HIGH. Call out any touch of a security-sensitive surface:
     Director natives, plan format/caps, tools\run-test.ps1, pins/ACLs, tools\release\, .github\,
     mbench-fetch (network), tools\director\. -->

Risk: LOW | MEDIUM | HIGH

## Evidence and verification

<!-- What did you run? Say which checks passed and what was tested only on a test copy, or not at all. -->

- [ ] `cargo build --release --locked -j 4`
- [ ] `cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings`
- [ ] `cargo test --workspace --no-fail-fast --exclude mbench-sweep --locked -j 4`
- [ ] `tools\run-test-probes.ps1` (if `tools/` or run paths changed)
- [ ] `tools\director\test.cmd` (if `director/` changed; owner-local pinned toolchain, test copy only)
- [ ] In-game smoke on a benchmark copy (never the main install; run `mbench recover` afterwards)
- Not verified / reason:

Platform / GPU / driver / game build / runtime (if relevant):

## Score and comparability impact

<!-- Does this change anything that moves a score, the score formula, share schemas, pack hashes,
     save completion buckets or the comparability key? None / explain. -->

## Save-safety and privacy impact

<!-- Does this touch saves/settings backup or restore, the share file, uploads, logs or bug bundles?
     None / explain. -->

## PR hygiene

- [ ] One focused change; no unrelated edits.
- [ ] No game, launcher or runtime binaries, no dumps, no `fixtures-private/`, no logs, no secrets/tokens.
- [ ] No spoilers (no story, mission, map or scene descriptions) and no personal paths or handles.
- [ ] Use a separate benchmark copy only; never the main game install or real saves.
- [ ] `CHANGELOG.md` updated for user-visible changes (if applicable).
- [ ] I read `CONTRIBUTING.md` and kept its hard rules.

By opening this PR I agree my contribution is licensed under GPL-3.0-or-later (Director: MIT; packs: CC BY 4.0).
