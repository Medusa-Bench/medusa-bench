// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench sweep pins-capture` (PLAN-V1 V1-1G scope 4): print the candidate
//! `pins/config-baseline.json` for both allowlisted files. Read-only: it
//! returns text for stdout and stderr and writes nothing (SR11; the write
//! APIs stay in `apply`/`durable`/`out`). The main session commits the
//! output as a reviewed change; no code writes the pins file.
//!
//! Paths come only from the compiled constants through [`Ctx`] (tests use
//! the test-only path set, fixture pins and the seam, like `run`).
//! Refusals, in order, each with stdout empty: elevated; the sweep mutex
//! held; a sweep marker present; a test-copy game alive (fail closed); the
//! capture gate (V1-P arm `none`, whole-file (f)) not `PROCEED`; a file not
//! readable through `apply::read_allowlisted`; the idx-0 buffer not at the
//! V1-P whole-file pin (SECV1G-6: one read, one buffer for every later check
//! and hash); a NUL or bare CR, an unsafe or out-of-domain current value, an
//! ambiguous file, or an allowlisted key missing or present twice
//! (SECV1G-1); the idx-0 masked hash differing from the embedded V1-P
//! masked pin, when that pin exists.

use crate::pins::{Pins, SCHEMA};
use crate::runner::Ctx;
use crate::{apply, codes, hex, ini, paths, refuse, spawn, Refusal, Res};
use mbench_runtime::ini::MaskError;

/// The `source` of every printed entry.
pub const SOURCE: &str = "lbench sweep pins-capture (user-confirmed capture, V1-1G)";

/// What the verb prints: the candidate pins (stdout) and the whole-file
/// sha256 prefixes (stderr, 16 hex per file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub stdout: String,
    pub stderr: String,
}

fn refused<T>(detail: impl Into<String>) -> Res<T> {
    refuse(codes::SWEEP_CAPTURE_REFUSED, detail)
}

/// The SECV1G-1 checks of one allowlisted file against the table's keys
/// and domains for that file.
fn checked(ctx: &Ctx, idx: usize, bytes: &[u8]) -> Res<()> {
    let entries: Vec<_> = ctx.table.ini.iter().filter(|e| e.file == idx).collect();
    let keys: Vec<(&str, &str)> = entries.iter().map(|e| (e.section, e.key)).collect();
    let domains: Vec<&[&str]> = entries.iter().map(|e| e.domain).collect();
    match mbench_runtime::ini::checked_masked(bytes, &keys, &domains) {
        Ok(_) => Ok(()),
        Err(MaskError::Ambiguous) => refuse(codes::INI_AMBIGUOUS, format!("allowlist index {idx}: a duplicate section or (section, key)")),
        Err(e) => refused(format!("allowlist index {idx}: {}", e.code())),
    }
}

/// The verb. Never writes; holds the sweep lock while it reads.
pub fn capture(ctx: &Ctx) -> Res<Captured> {
    spawn::elevation_check(ctx.principal)?;
    let _lock = spawn::acquire(&ctx.paths.mutex_name)?;
    if std::fs::symlink_metadata(ctx.paths.marker()).is_ok() {
        return refused("a sweep marker is present; run `mbench sweep recover` first");
    }
    if spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names()) > 0 {
        return refused("a test-copy game is running (or a process image is unreadable)");
    }
    ctx.capture_gate()?;
    // SECV1G-6: each file read once; every check and hash below uses that buffer.
    let mut bufs = Vec::new();
    for idx in 0..paths::ALLOWLIST.len() {
        let b = apply::read_allowlisted(&ctx.paths, idx).map_err(|_| Refusal::new(codes::SWEEP_CAPTURE_REFUSED, format!("allowlist index {idx} cannot be read")))?;
        bufs.push(b);
    }
    match ctx.vp_optiscaler_ini.as_deref() {
        Some(pin) if hex(&crate::sha256(&bufs[crate::table::OPTISCALER])) == pin => {}
        _ => return refused("allowlist index 0 is not at the V1-P whole-file pin"),
    }
    let mut entries = Vec::new();
    for (idx, b) in bufs.iter().enumerate() {
        checked(ctx, idx, b)?;
        // The same function `baseline_ok` uses.
        entries.push(serde_json::json!({ "idx": idx, "masked_sha256": hex(&ini::masked_sha256(b, &ctx.table, idx)?), "source": SOURCE }));
    }
    let doc = serde_json::json!({ "schema": SCHEMA, "source": SOURCE, "entries": entries });
    let text = serde_json::to_string_pretty(&doc).map_err(|_| Refusal::new(codes::SWEEP_CAPTURE_REFUSED, "serialise"))? + "\n";
    let parsed = Pins::parse(&text).map_err(|_| Refusal::new(codes::SWEEP_CAPTURE_REFUSED, "the candidate does not load as pins"))?;
    if let Some(m) = ctx.vp_optiscaler_ini_sweep_masked.as_deref() {
        if parsed.get(crate::table::OPTISCALER)? != m {
            return refused("allowlist index 0: the masked hash differs from the V1-P masked pin");
        }
    }
    let stderr = bufs.iter().enumerate().map(|(idx, b)| format!("index {idx} whole-file sha256 prefix {}\n", &hex(&crate::sha256(b))[..16])).collect();
    Ok(Captured { stdout: text, stderr })
}
