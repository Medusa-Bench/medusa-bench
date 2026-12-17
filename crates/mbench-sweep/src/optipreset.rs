// SPDX-License-Identifier: GPL-3.0-or-later
//! S-OPTI (O2; PLAN-TRUST "S-OPTI (2026-12-17)" and its binding revision 2):
//! the run's preset edit of the gated benchmark copy's `bin\OptiScaler.ini`.
//!
//! - Target: ONLY `<copy>\bin\OptiScaler.ini` of the configured benchmark
//!   copy (allowlist index 0), and only when the caller names that same root
//!   (the root the arm gate just evaluated). A launcher runtime run writes no
//!   OptiScaler.ini (the launch tool never calls [`apply`] in runtime mode).
//! - Closed key list: `[FrameGen] Enabled` and `[Menu] ShowFps`. A key whose
//!   value is `true` is set to `false`; `false` stays; any other value, or an
//!   absent key, is left as it is (never a key or section added, never a
//!   value outside true/false written). Frame generation is never turned on:
//!   a preset that asks for it writes nothing.
//! - Strict parsing: no unsafe byte (NUL, bare CR), no duplicate section or
//!   key, only clean `[name]` headers, nothing after the value on an edited
//!   line, 4 MiB cap; anything else refuses and writes nothing.
//! - Order: the copy's own bytes are read by handle, the arm gate is run on
//!   them (the caller's arm), the bytes are read again and must be equal; the
//!   backup and the marker are written into the copy's protected record
//!   folder (`copy-records\<copy id>\`, never inside the walked `bin`), each
//!   as a stage file there, flushed, then renamed into place without replace
//!   (F1: an existing final file refuses; a kill leaves no partial final
//!   file), the backup first, the marker second, both checked with
//!   `apply::sync_backup`, then the edit goes through `apply::write_allowlisted`
//!   (stage + flush + replace with write-through + re-hash).
//! - Restore ([`restore`]): only with no game process under the root; the
//!   marker must re-validate to the same copy (copy id, bench root, target);
//!   the backup must hold the pre-edit hash; the user's bytes are written back
//!   whatever the file holds now (a whole-file rewrite by the game included),
//!   read back, and only a matching read-back deletes the backup, then the
//!   marker. A run that finds a pending edit restores it first or refuses;
//!   [`apply`] never edits on top of one.

use crate::{apply, paths, refuse, Refusal, Res, RunId};
use mbench_detect::{fsread, out};
use mbench_runtime::pins::fold;
use mbench_vicehook::record::{self, CopyContext, ReadErr, OPTI_PRESET_BACKUP, OPTI_PRESET_BACKUP_STAGE, OPTI_PRESET_GAME_CHANGED_NOTE, OPTI_PRESET_MARKER, OPTI_PRESET_MARKER_STAGE};
use mbench_vicehook::state::{self, Arm, ArmGate, GateResult, VhEnv};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The one target, relative to the copy root (== `paths::ALLOWLIST[0]`).
pub const TARGET_REL: &str = r"bin\OptiScaler.ini";
const IDX: usize = 0;
pub const MARKER_SCHEMA: &str = "mbench-opti-preset/1";
/// The closed key list (section, key).
pub const KEYS: [(&str, &str); 2] = [("FrameGen", "Enabled"), ("Menu", "ShowFps")];
const FROM: &[u8] = b"true";
const TO: &[u8] = b"false";

pub mod codes {
    /// The edit was refused; nothing was written.
    pub const OPTI_PRESET_REFUSED: &str = "OPTI_PRESET_REFUSED";
    /// A preset edit of this copy is not restored yet (restore first).
    pub const OPTI_PRESET_PENDING: &str = "OPTI_PRESET_PENDING";
    /// The marker does not re-validate to this copy (kept, nothing written).
    pub const OPTI_PRESET_MARKER_INVALID: &str = "OPTI_PRESET_MARKER_INVALID";
    /// The restore could not finish (backup and marker kept).
    pub const OPTI_PRESET_RESTORE_REFUSED: &str = "OPTI_PRESET_RESTORE_REFUSED";
    /// A game process runs under the copy root.
    pub const OPTI_PRESET_GAME_RUNNING: &str = "OPTI_PRESET_GAME_RUNNING";
    /// The arm gate did not PROCEED on the bytes to edit.
    pub const OPTI_PRESET_GATE: &str = "OPTI_PRESET_GATE";
    /// F3: the game changed the file during the run; it was put back as it
    /// was before the run (a note, not a refusal).
    pub const OPTI_PRESET_GAME_CHANGED: &str = "OPTI_PRESET_GAME_CHANGED";
}

/// The marker beside the backup (deny unknown fields; every field checked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub schema: String,
    pub copy_id: String,
    pub bench_root: String,
    /// The target relative to the copy root: always [`TARGET_REL`].
    pub target: String,
    /// SHA-256 of the user's bytes (the backup).
    pub pre_sha256: String,
    /// SHA-256 of the preset's bytes.
    pub written_sha256: String,
    /// The writer's stage-name run id (32 hex).
    pub run_id: String,
    /// The keys set to `false` (`FrameGen.Enabled`, `Menu.ShowFps`).
    pub keys: Vec<String>,
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sha_hex(b: &[u8]) -> String {
    hex(&crate::sha256(b))
}

fn path_key(p: &Path) -> String {
    fold(p.to_string_lossy().trim_end_matches('\\'))
}

impl Marker {
    fn valid_for(&self, ctx: &CopyContext) -> bool {
        self.schema == MARKER_SCHEMA
            && self.copy_id == ctx.copy_id
            && fold(self.bench_root.trim_end_matches('\\')) == path_key(&ctx.bench_root)
            && self.target == TARGET_REL
            && hex64(&self.pre_sha256)
            && hex64(&self.written_sha256)
            && RunId::parse(&self.run_id).is_some()
            && self.keys.len() <= KEYS.len()
            && self.keys.iter().all(|k| KEYS.iter().any(|(s, n)| *k == format!("{s}.{n}")))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec_pretty(self).expect("serialize");
        v.push(b'\n');
        v
    }
}

/// The planned edit of one buffer (pure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The edited bytes, `None` when no key needs a change.
    pub edited: Option<Vec<u8>>,
    /// The keys set to `false`.
    pub keys: Vec<String>,
    /// Keys left as they are, with the reason (`absent`, `not true or false`).
    pub skipped: Vec<String>,
}

/// The planned edit of `buf` (the closed key list, strict parsing). Pure.
pub fn plan_edit(buf: &[u8]) -> Res<Plan> {
    if buf.len() as u64 > apply::FILE_CAP {
        return refuse(codes::OPTI_PRESET_REFUSED, "OptiScaler.ini is larger than 4 MiB");
    }
    if mbench_runtime::ini::unsafe_bytes(buf) {
        return refuse(crate::codes::INI_UNSAFE_BYTES, "OptiScaler.ini holds a NUL or a bare CR");
    }
    let ini = mbench_runtime::ini::parse(buf).map_err(|_| Refusal::new(crate::codes::INI_AMBIGUOUS, "OptiScaler.ini has a duplicate section or key"))?;
    if !mbench_runtime::ini::headers_clean(buf) {
        return refuse(crate::codes::INI_AMBIGUOUS, "OptiScaler.ini has a section header that is not a clean [name]");
    }
    let mut edits: Vec<std::ops::Range<usize>> = Vec::new();
    let (mut keys, mut skipped) = (Vec::new(), Vec::new());
    for (s, k) in KEYS {
        let name = format!("{s}.{k}");
        let (Some(v), Some(r), 1) = (ini.get(s, k), ini.value_range(s, k), ini.count(s, k)) else {
            skipped.push(format!("{name} absent"));
            continue;
        };
        if v == TO {
            continue;
        }
        if v != FROM {
            skipped.push(format!("{name} not true or false"));
            continue;
        }
        // Nothing after the value on the line (no inline comment, no other text).
        let eol = buf[r.end..].iter().position(|&c| c == b'\n').map_or(buf.len(), |i| r.end + i);
        if !buf[r.end..eol].iter().all(|c| matches!(c, b' ' | b'\t' | b'\r')) {
            return refuse(crate::codes::INI_AMBIGUOUS, format!("OptiScaler.ini has text after the value of {name}"));
        }
        edits.push(r);
        keys.push(name);
    }
    if edits.is_empty() {
        return Ok(Plan { edited: None, keys, skipped });
    }
    edits.sort_by_key(|r| r.start);
    let mut out = Vec::with_capacity(buf.len() + 2);
    let mut at = 0;
    for r in edits {
        out.extend_from_slice(&buf[at..r.start]);
        out.extend_from_slice(TO);
        at = r.end;
    }
    out.extend_from_slice(&buf[at..]);
    // F2: the edited bytes must fit the same cap as every read of the file
    // (else the writer's re-hash and the restore could not read it back).
    if out.len() as u64 > apply::FILE_CAP {
        return refuse(codes::OPTI_PRESET_REFUSED, "OptiScaler.ini would be larger than 4 MiB after the edit; nothing written");
    }
    Ok(Plan { edited: Some(out), keys, skipped })
}

/// `Some(true)` for a closed preset id whose frame generation is off,
/// `Some(false)` when it is on, `None` for anything else (the closed table of
/// `mbench-pack` `PRESETS`: `<1080p|1440p|4k>-<mode>-fg-<off|on>`).
pub fn preset_fg_off(preset: &str) -> Option<bool> {
    let p: Vec<&str> = preset.split('-').collect();
    if p.len() != 4 || !["1080p", "1440p", "4k"].contains(&p[0]) || !["native", "quality", "balanced", "performance"].contains(&p[1]) || p[2] != "fg" {
        return None;
    }
    match p[3] {
        "off" => Some(true),
        "on" => Some(false),
        _ => None,
    }
}

/// What [`apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The preset's bytes were written (a backup and marker are pending).
    pub wrote: bool,
    pub keys: Vec<String>,
    pub skipped: Vec<String>,
    /// A plain sentence of what happened.
    pub note: String,
}

/// What [`restore`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    /// Nothing pending for this copy.
    Nothing,
    /// The pending edit is gone; `wrote` = the user's bytes were written back
    /// (false: the file already held them); `game_changed` (F3) = the file
    /// held neither the user's bytes nor the preset's (the game changed it
    /// during the run): OPTI_PRESET_GAME_CHANGED.
    Done { wrote: bool, game_changed: bool },
}

/// The arm gate result the edit needs: PROCEED, for the asked arm, tier
/// `pinned` or `recorded`, no failed clause.
pub fn gate_ok(g: &ArmGate, arm: Arm) -> Res<()> {
    use mbench_vicehook::record::TrustTier;
    let tier = matches!(g.trust_tier, Some(TrustTier::Pinned) | Some(TrustTier::Recorded));
    if g.result == GateResult::Proceed && g.arm == Some(arm) && tier && g.failed_clauses.is_empty() && g.failed_clause.is_none() {
        return Ok(());
    }
    refuse(codes::OPTI_PRESET_GATE, format!("the arm gate did not pass on the copy's OptiScaler.ini (failed clause {})", g.failed_clauses.join(", ")))
}

/// The arms the edit runs after (the plugin is installed and gated).
pub fn arm_of(s: &str) -> Option<Arm> {
    match s {
        "vicehook" => Some(Arm::Vicehook),
        "director-installed" => Some(Arm::DirectorInstalled),
        _ => None,
    }
}

/// The protected record folder of `ctx` (made with the protected DACL when
/// missing; a link or a weaker ACL refuses).
fn ensure_dirs(ctx: &CopyContext) -> Res<()> {
    let weak = || Refusal::new(codes::OPTI_PRESET_REFUSED, "the copy's protected record folder is missing, a link or not protected");
    let user = out::current_user_sid().ok_or_else(weak)?;
    let store = ctx.records_dir.parent().ok_or_else(weak)?;
    if !fsread::is_plain_dir(store) || !record::no_reparse(store) {
        return Err(weak());
    }
    for d in [&ctx.records_dir, &ctx.dir] {
        if !fsread::exists_nofollow(d) {
            out::create_protected_dir(d, &user).map_err(|_| weak())?;
        }
        if !record::no_reparse(d) || !record::protected_dir_ok(d) {
            return Err(weak());
        }
    }
    Ok(())
}

fn ctx_of(root: &Path, la: &Path) -> Res<CopyContext> {
    record::context(root, Some(la)).map_err(|c| Refusal::new(codes::OPTI_PRESET_REFUSED, format!("not the configured, marked benchmark copy ({c})")))
}

/// Production: the edit for `preset` on the configured benchmark copy, after
/// the arm gate for `arm` passed on the same bytes. `expect_root` must be the
/// configured copy (the root the launch tool's gate evaluated).
pub fn apply(preset: &str, arm: &str, expect_root: &Path) -> Res<Applied> {
    let arm = arm_of(arm).ok_or_else(|| Refusal::new(codes::OPTI_PRESET_REFUSED, "--arm must be vicehook or director-installed"))?;
    let cfg = paths::configured()?;
    let root = state::check_package(&cfg.bench_root).map_err(|e| Refusal::new(codes::OPTI_PRESET_REFUSED, format!("the benchmark copy is not a valid package ({})", e.code())))?;
    if paths::norm(&expect_root.to_string_lossy()).is_none() || paths::norm(&expect_root.to_string_lossy()) != paths::norm(&root.to_string_lossy()) {
        return refuse(codes::OPTI_PRESET_REFUSED, "the named root is not the configured benchmark copy");
    }
    let la = mbench_detect::sys::host_env().local_appdata.ok_or_else(|| Refusal::new(codes::OPTI_PRESET_REFUSED, "LOCALAPPDATA is unknown"))?;
    let gate = || {
        let r = state::state_with_embedded_gate(&root, &VhEnv::from_process(), &mbench_vicehook::Pin::VICEHOOK, None, arm);
        gate_ok(&r.arm_gate, arm)
    };
    apply_for(&root, &la, preset, &gate)
}

/// The production running check of the preset edit and its restore: the
/// saves' rule ([`crate::saveguard::game_below`]) on the gated copy's root.
/// Any process whose image lies under the root counts (any engine family's
/// exe, `clancy.exe` as much as `larp.exe`); an unreadable image counts by
/// the install's exe names (bounded); a failed process snapshot counts.
pub fn game_running(root: &Path) -> bool {
    crate::saveguard::game_below(root)
}

/// [`apply_in`] with the production running check ([`game_running`]).
pub fn apply_for(root: &Path, la: &Path, preset: &str, gate: &dyn Fn() -> Res<()>) -> Res<Applied> {
    apply_in(root, la, preset, gate, &|| game_running(root))
}

/// [`apply`] on `root` with the gate and the running check given (tests
/// pass the real `state_with_gate` over a fixture; production the embedded gate).
pub fn apply_in(root: &Path, la: &Path, preset: &str, gate: &dyn Fn() -> Res<()>, running: &dyn Fn() -> bool) -> Res<Applied> {
    let nothing = |note: &str, skipped: Vec<String>| Ok(Applied { wrote: false, keys: Vec::new(), skipped, note: note.to_string() });
    match preset_fg_off(preset) {
        None => return refuse(codes::OPTI_PRESET_REFUSED, "not a preset id"),
        Some(false) => return nothing("the preset has frame generation on: nothing written (frame generation is never turned on)", Vec::new()),
        Some(true) => {}
    }
    let ctx = ctx_of(root, la)?;
    if record::opti_preset_pending(&ctx) {
        return refuse(codes::OPTI_PRESET_PENDING, "an earlier preset edit is not restored yet; restore it first (mbench recover)");
    }
    if running() {
        return refuse(codes::OPTI_PRESET_GAME_RUNNING, "a game runs under the benchmark copy");
    }
    let target = root.join(TARGET_REL);
    if !fsread::exists_nofollow(&target) {
        return nothing("the copy has no OptiScaler.ini: nothing written", Vec::new());
    }
    if fsread::meta(&target).is_none_or(|m| m.permissions().readonly()) {
        return refuse(codes::OPTI_PRESET_REFUSED, "OptiScaler.ini is read-only (the attribute is never cleared)");
    }
    let before = apply::read_allowlisted(root, IDX)?;
    gate()?;
    if apply::read_allowlisted(root, IDX)? != before {
        return refuse(codes::OPTI_PRESET_REFUSED, "OptiScaler.ini changed while the gate ran");
    }
    let plan = plan_edit(&before)?;
    let Some(edited) = plan.edited else {
        return nothing("OptiScaler.ini already has these keys off (or they are not true/false): nothing written", plan.skipped);
    };
    // F2: never a planned output over the cap (plan_edit refuses it already).
    if edited.len() as u64 > apply::FILE_CAP {
        return refuse(codes::OPTI_PRESET_REFUSED, "the edited OptiScaler.ini would be over the cap; nothing written");
    }
    ensure_dirs(&ctx)?;
    let run = RunId::new()?;
    let pre = crate::sha256(&before);
    let marker = Marker {
        schema: MARKER_SCHEMA.into(),
        copy_id: ctx.copy_id.clone(),
        bench_root: root.to_string_lossy().trim_end_matches('\\').to_string(),
        target: TARGET_REL.into(),
        pre_sha256: hex(&pre),
        written_sha256: sha_hex(&edited),
        run_id: run.hex(),
        keys: plan.keys.clone(),
    };
    let mb = marker.to_bytes();
    // F1: each file is written as a stage in the same protected folder, flushed,
    // then renamed into place (an existing final file refuses). The backup
    // first, the marker second; the marker is durable before the edit. `go` is
    // the fault seam (a simulated kill stops here with no cleanup; tests only).
    let mut dead = false;
    let mut go = |_: out::StagePoint| {
        let a = alive();
        dead |= !a;
        a
    };
    if out::write_new_file_staged_in_with(&ctx.dir, OPTI_PRESET_BACKUP, OPTI_PRESET_BACKUP_STAGE, &before, &mut go).is_err() {
        if dead {
            return Err(killed());
        }
        return refuse(codes::OPTI_PRESET_REFUSED, "the backup exists already or cannot be created; nothing written");
    }
    if !alive() {
        return Err(killed());
    }
    let undo = |e: Refusal| -> Refusal {
        // The copy's file was not written yet or the writer failed: the
        // restore puts the user's bytes back (or finds them there) and removes
        // the pending files; if it cannot, they stay for `mbench recover`.
        let _ = restore_in(root, la, running);
        e
    };
    let mut dead = false;
    let mut go = |_: out::StagePoint| {
        let a = alive();
        dead |= !a;
        a
    };
    if out::write_new_file_staged_in_with(&ctx.dir, OPTI_PRESET_MARKER, OPTI_PRESET_MARKER_STAGE, &mb, &mut go).is_err() {
        if dead {
            return Err(killed());
        }
        let _ = restore_in(root, la, running);
        return refuse(codes::OPTI_PRESET_REFUSED, "the marker could not be created; nothing written");
    }
    if !alive() {
        return Err(killed());
    }
    apply::sync_backup(&ctx.dir.join(OPTI_PRESET_BACKUP), &pre).map_err(undo)?;
    apply::sync_backup(&ctx.dir.join(OPTI_PRESET_MARKER), &crate::sha256(&mb)).map_err(undo)?;
    if !alive() {
        return Err(killed());
    }
    apply::write_allowlisted(root, IDX, &run, &edited).map_err(undo)?;
    if !alive() {
        return Err(killed());
    }
    Ok(Applied { wrote: true, keys: plan.keys, skipped: plan.skipped, note: "set for this run; restored after it".into() })
}

fn alive() -> bool {
    #[cfg(test)]
    {
        fault::go()
    }
    #[cfg(not(test))]
    {
        true
    }
}

fn killed() -> Refusal {
    Refusal::new(codes::OPTI_PRESET_REFUSED, "stopped at a test fault point (a simulated kill)")
}

/// Production: restore a pending edit of the configured benchmark copy.
pub fn restore() -> Res<Restored> {
    let cfg = paths::configured()?;
    let la = mbench_detect::sys::host_env().local_appdata.ok_or_else(|| Refusal::new(codes::OPTI_PRESET_RESTORE_REFUSED, "LOCALAPPDATA is unknown"))?;
    restore_for(&cfg.bench_root, &la)
}

/// Restore a pending edit of the copy at `root` (the gated copy of a run),
/// with the production running check.
pub fn restore_for(root: &Path, la: &Path) -> Res<Restored> {
    restore_in(root, la, &|| game_running(root))
}

fn keep(why: &str) -> Refusal {
    Refusal::new(codes::OPTI_PRESET_RESTORE_REFUSED, format!("{why}; the backup and marker are kept, nothing written"))
}

/// The writer's own stage-name shape in the copy's `bin`:
/// `OptiScaler.ini.mbench-stage-` + 32 lower-case hex (a [`RunId`]).
pub fn is_bin_stage_name(n: &str) -> bool {
    n.strip_prefix("OptiScaler.ini").and_then(|r| r.strip_prefix(apply::STAGE_INFIX)).is_some_and(|h| RunId::parse(h).is_some())
}

/// F6: remove the plain files in the copy's `bin` whose name is exactly the
/// writer's stage shape ([`is_bin_stage_name`]), marker or not. A link, a
/// folder or any other name is never touched. Returns how many went.
pub fn clear_bin_stages(root: &Path) -> Res<usize> {
    const SKIP: u32 = 0x400 | 0x10; // reparse point, directory
    let bin = root.join("bin");
    if !fsread::is_plain_dir(&bin) || !record::no_reparse(&bin) {
        return Ok(0);
    }
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(&bin) else { return Ok(0) };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_bin_stage_name(name) {
            continue;
        }
        let p = bin.join(name);
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if !m.is_file() || std::os::windows::fs::MetadataExt::file_attributes(&m) & SKIP != 0 {
            continue;
        }
        paths::check_writable(&p, root)?;
        if !out::discard_loose_file_in(&bin, name) {
            return Err(keep("a stage leftover in bin could not be removed"));
        }
        n += 1;
    }
    Ok(n)
}

/// F3: take the note a restore left when the game had changed the file
/// during the run (true once; a plain file only).
pub fn take_game_changed_for(root: &Path, la: &Path) -> bool {
    let Ok(ctx) = record::context(root, Some(la)) else { return false };
    let p = ctx.dir.join(OPTI_PRESET_GAME_CHANGED_NOTE);
    fsread::exists_nofollow(&p) && fsread::is_plain_file(&p) && out::drop_state_file(&ctx.dir, OPTI_PRESET_GAME_CHANGED_NOTE)
}

/// Production: [`take_game_changed_for`] on the configured benchmark copy.
pub fn take_game_changed() -> bool {
    let (Ok(cfg), Some(la)) = (paths::configured(), mbench_detect::sys::host_env().local_appdata) else { return false };
    take_game_changed_for(&cfg.bench_root, &la)
}

/// The sentence of OPTI_PRESET_GAME_CHANGED.
pub const GAME_CHANGED_TEXT: &str = "The game changed its OptiScaler file during the run. The file was put back as it was before the run.";

/// [`restore_for`] with the running check given.
///
/// F1 truth table (the game is not running; every read is the protected
/// read; "garbage" = present but empty or not valid JSON; the marker is
/// renamed into place only after the backup, complete and flushed, and both
/// are durable before the ini is edited, so without a valid marker the ini
/// was never edited by this tool):
///
/// | marker            | backup                                   | action                                   |
/// |-------------------|------------------------------------------|------------------------------------------|
/// | absent            | absent                                   | nothing to restore                       |
/// | absent / garbage  | absent                                   | remove leftovers, nothing to restore     |
/// | absent / garbage  | == current ini                           | remove leftovers, nothing to restore     |
/// | absent / garbage  | any other bytes (a prefix, 0 B included) | refuse RESTORE_REFUSED, kept             |
/// | JSON, not a valid marker for this copy | any                 | refuse MARKER_INVALID, kept              |
/// | valid             | absent, ini hash == pre                  | remove marker, done (nothing written)    |
/// | valid             | absent, ini hash != pre                  | refuse RESTORE_REFUSED, kept             |
/// | valid             | hash != pre (partial or tampered)        | refuse RESTORE_REFUSED, kept             |
/// | valid             | hash == pre                              | write the backup back, read back, remove |
/// | unreadable / untrusted (link, weak ACL, over the cap) | any  | refuse MARKER_INVALID, kept              |
///
/// Stage leftovers (`*.stage` in the protected folder, F1; the writer's
/// stage names in `bin`, F6) are removed on every call with no game running.
/// F3: a restore that writes when the file is neither the user's bytes nor
/// the preset's (the game changed it) still writes the user's bytes back and
/// reports `game_changed` (and leaves a note the run takes).
pub fn restore_in(root: &Path, la: &Path, running: &dyn Fn() -> bool) -> Res<Restored> {
    // A root that is not the configured, marked copy has no record folder to look in.
    let Ok(ctx) = record::context(root, Some(la)) else { return Ok(Restored::Nothing) };
    let pending = record::opti_preset_pending(&ctx);
    if running() {
        if pending {
            return refuse(codes::OPTI_PRESET_GAME_RUNNING, "a game runs under the benchmark copy; the preset edit is restored once it is closed (mbench recover)");
        }
        return Ok(Restored::Nothing);
    }
    let remove = |n: &str| if out::drop_state_file(&ctx.dir, n) { Ok(()) } else { Err(keep("a pending file could not be removed")) };
    if fsread::is_plain_dir(&ctx.dir) {
        for n in [OPTI_PRESET_BACKUP_STAGE, OPTI_PRESET_MARKER_STAGE] {
            remove(n)?;
        }
    }
    clear_bin_stages(root)?;
    if !pending {
        return Ok(Restored::Nothing);
    }
    let has = |n: &str| fsread::exists_nofollow(&ctx.dir.join(n));
    let (has_marker, has_backup) = (has(OPTI_PRESET_MARKER), has(OPTI_PRESET_BACKUP));
    let read = |n: &str| match record::read_opti_preset(&ctx, n) {
        Ok(b) => Ok(b),
        Err(ReadErr::Missing) => Err(keep("a pending file vanished")),
        Err(ReadErr::Untrusted(c)) => Err(Refusal::new(codes::OPTI_PRESET_MARKER_INVALID, format!("the pending files cannot be trusted ({c}); kept, nothing written"))),
    };
    let mb = if has_marker { Some(read(OPTI_PRESET_MARKER)?) } else { None };
    let garbage = mb.as_deref().is_some_and(|b| serde_json::from_slice::<serde_json::Value>(b).is_err());
    if mb.is_none() || garbage {
        // Interrupted before the marker was durable: the copy was never edited.
        // F1c: the backup goes only when it is absent or byte-equal to the file
        // now. Staged writes never leave a partial backup under its final name,
        // so a shorter (or 0 B) backup is outside damage that may hide a real
        // edit (marker destroyed after the apply): refused, every file kept.
        if has_backup {
            let b = read(OPTI_PRESET_BACKUP)?;
            let cur = apply::read_allowlisted(root, IDX).map_err(|_| keep("OptiScaler.ini cannot be read"))?;
            if b != cur {
                return Err(keep("a backup without a valid marker differs from OptiScaler.ini"));
            }
            remove(OPTI_PRESET_BACKUP)?;
        }
        if has_marker {
            remove(OPTI_PRESET_MARKER)?;
        }
        return Ok(Restored::Nothing);
    }
    let m: Marker = serde_json::from_slice(mb.as_deref().unwrap_or_default()).map_err(|_| Refusal::new(codes::OPTI_PRESET_MARKER_INVALID, "the marker is not valid; kept, nothing written"))?;
    if !m.valid_for(&ctx) {
        return refuse(codes::OPTI_PRESET_MARKER_INVALID, "the marker points to another copy or file; kept, nothing written");
    }
    let run = RunId::parse(&m.run_id).ok_or_else(|| keep("the marker run id is not valid"))?;
    let cur = apply::read_allowlisted(root, IDX).map_err(|_| keep("OptiScaler.ini cannot be read"))?;
    if !has_backup {
        // Interrupted after the marker, before the backup was confirmed: the
        // copy was never edited when it still holds the pre-edit bytes.
        if sha_hex(&cur) != m.pre_sha256 {
            return Err(keep("the backup is missing and OptiScaler.ini is not the user's file"));
        }
        remove(OPTI_PRESET_MARKER)?;
        return Ok(Restored::Done { wrote: false, game_changed: false });
    }
    let b = read(OPTI_PRESET_BACKUP)?;
    // The same handle checks as the writer (plain file, one link, final path).
    let b2 = apply::read_verified(&ctx.dir.join(OPTI_PRESET_BACKUP)).map_err(|_| keep("the backup failed the path checks"))?;
    if b != b2 || sha_hex(&b) != m.pre_sha256 {
        return Err(keep("the backup does not have the pre-edit hash"));
    }
    apply::clear_stage_leftover(root, IDX, &run).map_err(|_| keep("a stage leftover could not be removed"))?;
    let wrote = sha_hex(&cur) != m.pre_sha256;
    // F3: neither the user's bytes nor the preset's: the game changed the file.
    let game_changed = wrote && sha_hex(&cur) != m.written_sha256;
    if wrote {
        apply::write_allowlisted(root, IDX, &run, &b).map_err(|e| keep(&format!("the write back failed ({})", e.code)))?;
    }
    let back = apply::read_allowlisted(root, IDX).map_err(|_| keep("OptiScaler.ini cannot be read back"))?;
    if sha_hex(&back) != m.pre_sha256 {
        return Err(keep("the read-back differs from the backup"));
    }
    if game_changed && !fsread::exists_nofollow(&ctx.dir.join(OPTI_PRESET_GAME_CHANGED_NOTE)) {
        // Best effort: the run that owns the edit reports it (the restore's own result says it too).
        let _ = out::write_new_file_in(&ctx.dir, OPTI_PRESET_GAME_CHANGED_NOTE, format!("{}\n", m.run_id).as_bytes());
    }
    remove(OPTI_PRESET_BACKUP)?;
    remove(OPTI_PRESET_MARKER)?;
    Ok(Restored::Done { wrote, game_changed })
}

/// The test-only fault seam of [`apply_in`]: every call is one numbered step;
/// the step a test names in `KILL_AT` answers false (a simulated kill).
#[cfg(test)]
pub(crate) mod fault {
    use std::cell::Cell;
    thread_local! {
        pub static KILL_AT: Cell<Option<usize>> = const { Cell::new(None) };
        pub static STEP: Cell<usize> = const { Cell::new(0) };
    }
    pub fn go() -> bool {
        let n = STEP.with(|s| {
            let v = s.get();
            s.set(v + 1);
            v
        });
        KILL_AT.with(|k| k.get() != Some(n))
    }
    /// Kill at step `at` (None: never) and reset the step count.
    pub fn arm(at: Option<usize>) {
        KILL_AT.with(|k| k.set(at));
        STEP.with(|s| s.set(0));
    }
    pub fn steps() -> usize {
        STEP.with(|s| s.get())
    }
}
