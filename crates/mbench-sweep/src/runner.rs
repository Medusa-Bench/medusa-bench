// SPDX-License-Identifier: GPL-3.0-or-later
//! The verbs (`plan`, `run`, `resume`, `recover`, `report`) as library
//! calls. Order in `run`/`resume` (PV11-1, SECV11-D1-2, PV11-3, V1-1G): spec
//! check (pure) → elevation → lock → arm gate (arm `sweep`) → startup
//! recovery → `CONFIG_BASELINE_UNPINNED` → pre-edit reads and baseline check
//! → SECV1G-2 whole-file pre-edit pin → … ; and before every spawn, after
//! that launch's apply, config-baseline and output-folder checks, the arm
//! gate again, immediately before the journal `Started` record.
//! `plan` and `report` never recover and never write the test copy, the
//! marker or the journal (SECV11-1).
//!
//! V1-1F.1: with spec `presentmon: true` the read-only PresentMon readiness
//! check (`pmcap::pm_readiness`) runs last in preflight and on the `plan`
//! decision line, and each measured launch runs the watcher on a scoped
//! thread beside the unchanged `run_tool` call. Order after the tool
//! returns (SR-1F-11): stop flag → explicit `join` → persist (this thread,
//! counted) → `wait_no_game` → `measure::evaluate_with_pm`.
//!
//! V1-2a (overhead specs only; an ordinary sweep is unchanged): preflight
//! (`run`, `resume`, the `plan` decision line) adds, after the arm `sweep`
//! gate, the arm `none` gate (`capture_gate`), the hook-file check
//! (`OVERHEAD_HOOKS_MISSING`) and the `vh-armed.json` absence check
//! (`VH_MARKER_PRESENT`), all before any write; each spawn adds the arm
//! `none` gate and the marker check after the arm `sweep` gate and before the
//! `Started` record; after `wait_no_game` the arm `none` gate runs again and
//! a refusal stops the sweep with restore (SECV12a-6, SECV12a-r2-1).

use crate::apply;
use crate::durable::{self, Header, Marker, MarkerFile, Record};
use crate::ini;
use crate::measure::{self, Facts};
use crate::paths::{self, Paths};
use crate::pins::{self, Pins};
use crate::plan::{self, HookPaths, Slot};
use crate::pmcap;
use crate::report::{self, Measured};
use crate::spawn::{self, Principal};
use crate::spec::{self, Checked};
use crate::table::{self, Table};
use crate::{codes, date, hex, refuse, Refusal, Res, RunId};
use mbench_core::privacy::Needles;
use mbench_presentmon::PmEnv;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Counters the tests read (zero writes, zero spawns).
#[derive(Debug, Default)]
pub struct Counters {
    pub writes: Cell<usize>,
    pub spawns: Cell<usize>,
}

/// Everything a verb needs.
pub struct Ctx<'a> {
    pub paths: Paths,
    pub table: Table,
    pub pins: Pins,
    pub principal: &'a dyn Principal,
    pub roots: Vec<PathBuf>,
    pub needles: Needles,
    pub counters: Counters,
    /// V1-1G (SECV1G-2): the V1-P whole-file `OptiScaler.ini` pin (the
    /// embedded pins in production; fixture pins in tests). `None` refuses.
    pub vp_optiscaler_ini: Option<String>,
    /// V1-1G: the V1-P masked `OptiScaler.ini` pin, for the
    /// `sweep pins-capture` cross-check (embedded in production).
    pub vp_optiscaler_ini_sweep_masked: Option<String>,
    /// V1-2a: the hooked arm's hook files (production: the compiled-in
    /// `%LOCALAPPDATA%` derivations of `director_run.rs`; tests set them).
    /// Outputs never show them (SECV12a-9).
    pub hooks: HookPaths,
    #[cfg(any(test, feature = "testkit"))]
    pub gate: Option<crate::armgate::ArmGateSeam<'a>>,
    /// Test hook: simulate a host kill right after the apply of the launch
    /// that would be started as number `n + 1` (`n` already started).
    #[cfg(any(test, feature = "testkit"))]
    pub kill_after_apply: Option<usize>,
    /// Test hook: simulate a host kill after `n` launches finished.
    #[cfg(any(test, feature = "testkit"))]
    pub kill_after_launch: Option<usize>,
    /// V1-1F.1 test seam: replaces `pmcap::pm_readiness` (a PM code on failure).
    #[cfg(any(test, feature = "testkit"))]
    pub pm_ready: Option<pmcap::PmReadySeam<'a>>,
    /// V1-1F.1 test seam: replaces `pmcap::capture_production` (`Send + Sync`).
    #[cfg(any(test, feature = "testkit"))]
    pub pm_capture: Option<pmcap::PmCaptureSeam<'a>>,
    /// V1-1F.1 test seam (PV round 5): short settle and poll for the watcher.
    #[cfg(any(test, feature = "testkit"))]
    pub pm_timing: Option<pmcap::PmTiming>,
}

/// The simulated host kill of the test hooks (nothing after it runs).
pub const TEST_KILLED: &str = "TEST_KILLED";

/// V1-2a (SECV12a-r2-1): the fixed sentence of an overhead sweep's post-exit
/// `ARM_GATE_REFUSED` stop.
pub const VH_MAY_BE_INSTALLED: &str = "ViceHook may still be installed in the test copy; do not launch it until the V1-4 manual rollback has run.";

/// V1-2a (SECV12a-r2-7): the hook files from `%LOCALAPPDATA%` as read once
/// by `mbench_detect::sys::host_env` (no env read in this crate), with the
/// joins of `director_run.rs`. A missing `LOCALAPPDATA` gives empty paths,
/// which the hook check refuses.
pub(crate) fn production_hooks(local_appdata: Option<&Path>) -> HookPaths {
    match local_appdata {
        Some(la) => HookPaths {
            vicehook_dll: mbench_detect::config::store_dir(la).join("vicehook").join("out").join("ViceHook.dll"),
            director_asi: mbench_detect::config::store_dir(la).join("director").join("out").join(mbench_vicehook::state::DIRECTOR_ASI),
        },
        None => HookPaths { vicehook_dll: PathBuf::new(), director_asi: PathBuf::new() },
    }
}

impl<'a> Ctx<'a> {
    /// The production context: compiled-in paths, table and pins, this
    /// process's token, the real protected roots and needles.
    pub fn production(principal: &'a dyn Principal) -> Res<Ctx<'a>> {
        let paths = Paths::production()?;
        let host = mbench_detect::sys::host_env();
        let roots = mbench_detect::guard::protected_roots(&host, Some(&paths.test_root));
        let vp = mbench_runtime::larp_testcopy_pins();
        Ok(Ctx {
            hooks: production_hooks(host.local_appdata.as_deref()),
            vp_optiscaler_ini: vp.optiscaler_ini,
            vp_optiscaler_ini_sweep_masked: vp.optiscaler_ini_sweep_masked,
            needles: mbench_detect::sys::host_needles(&host),
            roots,
            paths,
            table: table::production(),
            pins: pins::production().clone(),
            principal,
            counters: Counters::default(),
            #[cfg(any(test, feature = "testkit"))]
            gate: None,
            #[cfg(any(test, feature = "testkit"))]
            kill_after_apply: None,
            #[cfg(any(test, feature = "testkit"))]
            kill_after_launch: None,
            #[cfg(any(test, feature = "testkit"))]
            pm_ready: None,
            #[cfg(any(test, feature = "testkit"))]
            pm_capture: None,
            #[cfg(any(test, feature = "testkit"))]
            pm_timing: None,
        })
    }

    fn wrote(&self) {
        self.counters.writes.set(self.counters.writes.get() + 1);
    }

    /// The arm gate (arm `sweep`), or the test seam.
    fn arm_gate(&self) -> Res<()> {
        #[cfg(any(test, feature = "testkit"))]
        if let Some(g) = &self.gate {
            return g();
        }
        crate::armgate::arm_gate_check()
    }

    /// The capture gate (arm `none`), or the test seam.
    pub(crate) fn capture_gate(&self) -> Res<()> {
        #[cfg(any(test, feature = "testkit"))]
        if let Some(g) = &self.gate {
            return g();
        }
        crate::armgate::capture_gate_check()
    }

    /// V1-2a (SECV12a-r2-6): the launch tool's ViceHook marker must not
    /// exist (read-only, never followed).
    fn vh_marker_absent(&self) -> Res<()> {
        if mbench_detect::fsread::exists_nofollow(&self.paths.runs_dir.join("vh-armed.json")) {
            return refuse(codes::VH_MARKER_PRESENT, "the launch tool's ViceHook marker exists; run the V1-4 manual rollback first");
        }
        Ok(())
    }

    /// V1-2a: the overhead preflight, after the arm `sweep` gate and before
    /// any write: the arm `none` gate, both hook files plain files
    /// (`fsread::is_plain_file`: regular, not a reparse, offline or recall
    /// entry), then no `vh-armed.json`. The tool checks the pins.
    fn overhead_preflight(&self) -> Res<()> {
        self.capture_gate()?;
        if !mbench_detect::fsread::is_plain_file(&self.hooks.vicehook_dll) || !mbench_detect::fsread::is_plain_file(&self.hooks.director_asi) {
            return refuse(codes::OVERHEAD_HOOKS_MISSING, "a hook file (vicehook_out ViceHook.dll or director_out lbench-director.asi) is not a plain file");
        }
        self.vh_marker_absent()
    }

    /// V1-1F.1 scope 1.4: the PresentMon readiness check (production:
    /// `pmcap::pm_readiness`), or the test seam. A failure refuses
    /// `PRESENTMON_UNAVAILABLE` with the PM code only.
    fn pm_readiness_check(&self, pm: &PmEnv) -> Res<()> {
        let unavailable = |code: &'static str| Refusal::new(codes::PRESENTMON_UNAVAILABLE, code);
        #[cfg(any(test, feature = "testkit"))]
        if let Some(f) = &self.pm_ready {
            return f().map_err(unavailable);
        }
        pmcap::pm_readiness(pm, &pm.host).map_err(unavailable)
    }

    /// V1-1F.1: the capture the watcher calls (production:
    /// `pmcap::capture_production`), or the test seam.
    fn pm_capture_fn(&self) -> &pmcap::CaptureFn<'_> {
        #[cfg(any(test, feature = "testkit"))]
        if let Some(f) = &self.pm_capture {
            return f.as_ref();
        }
        &pmcap::capture_production
    }

    /// V1-1F.1: the watcher's settle and poll (production: `settle_s` and
    /// `pmcap::PM_POLL`), or the test timing seam.
    fn pm_watch_timing(&self, settle_s: u32) -> (Duration, Duration) {
        #[cfg(any(test, feature = "testkit"))]
        if let Some(t) = self.pm_timing {
            return (t.settle, t.poll);
        }
        (Duration::from_secs(u64::from(settle_s)), pmcap::PM_POLL)
    }

    /// Phase 0: the watcher's window query (production: `gamewin::facts_of`).
    /// Under the test timing seam the fixture sleepers own no window, so the
    /// seam answers one candidate window (the rule itself is tested in
    /// `pmcap`'s watcher tests).
    fn pm_window_query(&self) -> pmcap::WindowQuery {
        #[cfg(any(test, feature = "testkit"))]
        if self.pm_timing.is_some() {
            return pmcap::one_window_fixture;
        }
        crate::gamewin::facts_of
    }
}

#[cfg(any(test, feature = "testkit"))]
impl<'a> Ctx<'a> {
    /// The test-only context (fake tree, given table/pins, optional gate).
    /// The V1-P pins (`vp_*`) start unset (fail closed); tests set them.
    pub fn for_test(paths: Paths, table: Table, pins: Pins, principal: &'a dyn Principal, needles: Needles, gate: Option<crate::armgate::ArmGateSeam<'a>>) -> Ctx<'a> {
        let roots = vec![paths.test_root.clone()];
        // V1-2a: hook paths that do not exist (tests set the field).
        let none = paths.runs_dir.join(".no-hooks");
        let hooks = HookPaths { vicehook_dll: none.join("ViceHook.dll"), director_asi: none.join("lbench-director.asi") };
        Ctx { paths, table, pins, principal, roots, needles, counters: Counters::default(), vp_optiscaler_ini: None, vp_optiscaler_ini_sweep_masked: None, hooks, gate, kill_after_apply: None, kill_after_launch: None, pm_ready: None, pm_capture: None, pm_timing: None }
    }
}

/// How a `run` / `resume` ended (after at least the preflight passed).
#[derive(Debug, Clone)]
pub struct Outcome {
    pub state: &'static str,
    pub codes: Vec<&'static str>,
    pub launches: usize,
    pub failed: usize,
    pub run: RunId,
    pub report_dir: Option<PathBuf>,
    pub notes: Vec<String>,
}

fn sha_hex(b: &[u8]) -> String {
    hex(&crate::sha256(b))
}

/// Self-reported toolchain hashes (SECV11-8): the running image, the tool
/// script and the table.
fn toolchain(ctx: &Ctx) -> (String, String, String) {
    let exe = std::env::current_exe().ok().and_then(|p| mbench_detect::fsread::read_capped(&p, 256 * 1024 * 1024).ok()).map(|b| sha_hex(&b)).unwrap_or_default();
    let tool = mbench_detect::fsread::read_capped(&ctx.paths.tool.script, 16 * 1024 * 1024).map(|b| sha_hex(&b)).unwrap_or_default();
    (exe, tool, hex(&ctx.table.sha256()))
}

/// Pre-edit bytes and every arm's content per touched index.
struct Contents {
    touched: Vec<usize>,
    pre: BTreeMap<usize, Vec<u8>>,
    /// arm -> idx -> bytes
    arm: Vec<BTreeMap<usize, Vec<u8>>>,
}

/// Read the touched files (verified handles), check the INI shape, build
/// every arm's bytes, and check the config baseline. Writes nothing.
fn contents(ctx: &Ctx, c: &Checked) -> Res<Contents> {
    let touched = c.touched();
    let mut pre = BTreeMap::new();
    for &idx in &touched {
        let b = apply::read_allowlisted(&ctx.paths, idx)?;
        baseline_ok(ctx, idx, &b)?;
        pre.insert(idx, b);
    }
    let mut arm = Vec::new();
    for a in &c.arms {
        let mut m = BTreeMap::new();
        for &idx in &touched {
            let edits: Vec<(&str, &str, &str)> = a.ini.iter().filter(|e| e.file == idx).map(|e| (e.section, e.key, e.value.as_str())).collect();
            m.insert(idx, ini::apply_edits(&pre[&idx], &edits)?);
        }
        arm.push(m);
    }
    Ok(Contents { touched, pre, arm })
}

/// SECV11-3: the masked hash of `bytes` equals the compiled-in pin.
fn baseline_ok(ctx: &Ctx, idx: usize, bytes: &[u8]) -> Res<()> {
    let pin = ctx.pins.get(idx)?;
    if hex(&ini::masked_sha256(bytes, &ctx.table, idx)?) != pin {
        return refuse(codes::CONFIG_BASELINE_MISMATCH, format!("allowlist index {idx}: a non-allowlisted byte differs from the pinned baseline"));
    }
    Ok(())
}

/// SECV1G-2: the recorded (and backed-up) pre-edit `OptiScaler.ini` bytes
/// equal the V1-P whole-file pin, so every byte a sweep launches is the
/// pinned file plus compiled domain values. A missing pin refuses (fail
/// closed). Runs before any write.
fn pre_edit_pinned(ctx: &Ctx, cont: &Contents) -> Res<()> {
    let refused = || refuse(codes::ARM_GATE_REFUSED, "failed clause f (the pre-edit OptiScaler.ini is not the V1-P whole-file pin)");
    let Some(pin) = ctx.vp_optiscaler_ini.as_deref() else {
        return refused();
    };
    match cont.pre.get(&table::OPTISCALER) {
        Some(b) if sha_hex(b) != pin => refused(),
        _ => Ok(()),
    }
}

fn pins_present(ctx: &Ctx, c: &Checked) -> Res<()> {
    for idx in c.touched() {
        ctx.pins.get(idx)?;
    }
    Ok(())
}

fn find_sweep_dir(ctx: &Ctx, run: &RunId) -> Res<(PathBuf, String)> {
    let name = format!("sweep-{}", run.hex());
    let mut hits = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&ctx.paths.runs_dir) {
        for e in rd.flatten() {
            let d = e.file_name().to_string_lossy().into_owned();
            if date::is_date(&d) && std::fs::symlink_metadata(e.path().join(&name)).is_ok_and(|m| m.is_dir()) {
                hits.push((e.path().join(&name), d));
            }
        }
    }
    match hits.len() {
        1 => Ok(hits.pop().expect("one")),
        0 => refuse(codes::SWEEP_NOT_FOUND, "no sweep folder with this run id"),
        _ => refuse(codes::SWEEP_OUTPUT_AMBIGUOUS, "several sweep folders with this run id"),
    }
}

fn backup_path(ctx: &Ctx, day: &str, run: &RunId, idx: usize) -> PathBuf {
    ctx.paths.sweep_dir(day, run).join("backup").join(format!("file-{idx}"))
}

// ---------------------------------------------------------------- recovery

/// What recovery would do or did, file by file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub lines: Vec<String>,
    pub restored: usize,
    pub drift: usize,
}

/// The read-only recovery decision (printed by `plan` and `report`).
pub fn recovery_decision(ctx: &Ctx) -> String {
    match durable::read_marker(&ctx.paths) {
        Ok(None) => "recovery decision: no marker; nothing to recover".into(),
        Err(e) => format!("recovery decision: {e}; recovery would refuse and touch nothing"),
        Ok(Some(m)) => {
            let live = spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names());
            if live > 0 {
                return format!("recovery decision: {} (a test-copy game is running); nothing would be written", codes::SWEEP_RECOVERY_REFUSED);
            }
            let mut s = format!("recovery decision: marker of run {} present; `mbench sweep recover` would:", m.run().short());
            for f in &m.files {
                let cur = apply::read_allowlisted(&ctx.paths, f.idx).map(|b| sha_hex(&b));
                let what = match cur {
                    Ok(h) if h == f.pre_edit_sha256 => "already at its pre-edit hash; nothing written",
                    Ok(h) if f.written_sha256.contains(&h) => "restore it from its backup (current hash is a runner-written one)",
                    Ok(_) => "SWEEP_DRIFT: unknown hash; no write, the marker stays, restore the backup by hand",
                    Err(_) => "refuse: the file cannot be read",
                };
                s.push_str(&format!("\n  index {}: {what}", f.idx));
            }
            s
        }
    }
}

/// SECV11-1/-7, R1 SECV1-9: recovery from the marker. The caller holds the lock.
fn recover_locked(ctx: &Ctx) -> Res<RecoveryReport> {
    let mut rep = RecoveryReport { lines: Vec::new(), restored: 0, drift: 0 };
    let Some(m) = durable::read_marker(&ctx.paths)? else {
        rep.lines.push("no marker; nothing to recover (recovery never overwrites without a marker)".into());
        rep.lines.extend(apply::stage_lookalikes(&ctx.paths, None).into_iter().map(|l| format!("reported, not deleted: {l}")));
        return Ok(rep);
    };
    let run = m.run();
    let live = spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names());
    if live > 0 {
        return refuse(codes::SWEEP_RECOVERY_REFUSED, format!("{live} test-copy game process(es) alive; nothing written, the marker stays"));
    }
    // Every backup must verify before anything is written.
    let mut backups = BTreeMap::new();
    for f in &m.files {
        let p = backup_path(ctx, &m.date, &run, f.idx);
        let b = mbench_detect::fsread::read_capped(&p, apply::FILE_CAP).map_err(|_| Refusal::new(codes::SWEEP_RECOVERY_REFUSED, format!("index {}: the backup cannot be read; nothing written", f.idx)))?;
        if sha_hex(&b) != f.pre_edit_sha256 {
            return refuse(codes::SWEEP_RECOVERY_REFUSED, format!("index {}: the backup does not have the pre-edit hash; nothing written", f.idx));
        }
        backups.insert(f.idx, b);
    }
    if let Ok(rd) = std::fs::read_dir(ctx.paths.sweep_dir(&m.date, &run).join("backup")) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !m.files.iter().any(|f| n == format!("file-{}", f.idx)) {
                rep.lines.push("reported, not deleted: an extra entry in the backup folder".into());
            }
        }
    }
    let mut writes = Vec::new();
    for f in &m.files {
        let cur = sha_hex(&apply::read_allowlisted(&ctx.paths, f.idx)?);
        if cur == f.pre_edit_sha256 {
            rep.lines.push(format!("index {}: at its pre-edit hash; nothing written", f.idx));
        } else if f.written_sha256.contains(&cur) {
            writes.push(f.idx);
        } else {
            rep.drift += 1;
            rep.lines.push(format!("index {}: {}: an unknown hash; no write; restore backup\\file-{} by hand", f.idx, codes::SWEEP_DRIFT, f.idx));
        }
    }
    for idx in writes {
        ctx.wrote();
        apply::write_allowlisted(&ctx.paths, idx, &run, &backups[&idx])?;
        rep.restored += 1;
        rep.lines.push(format!("index {idx}: restored from its backup and verified"));
    }
    for idx in 0..paths::ALLOWLIST.len() {
        if apply::clear_stage_leftover(&ctx.paths, idx, &run)? {
            ctx.wrote();
            rep.lines.push(format!("index {idx}: removed its exact stage leftover"));
        }
    }
    if durable::clear_marker_stage(&ctx.paths, &run)? {
        ctx.wrote();
    }
    rep.lines.extend(apply::stage_lookalikes(&ctx.paths, Some(&run)).into_iter().map(|l| format!("reported, not deleted: {l}")));
    if rep.drift > 0 {
        return refuse(codes::SWEEP_DRIFT, format!("{} file(s) with an unknown hash; the marker stays\n{}", rep.drift, rep.lines.join("\n")));
    }
    ctx.wrote();
    durable::clear_marker(&ctx.paths, &run)?;
    rep.lines.push("marker removed after a verified restore".into());
    Ok(rep)
}

/// `sweep recover`: lock, then recovery. Never launches; no arm gate.
pub fn recover(ctx: &Ctx) -> Res<RecoveryReport> {
    spawn::elevation_check(ctx.principal)?;
    let _lock = spawn::acquire(&ctx.paths.mutex_name)?;
    recover_locked(ctx)
}

// ---------------------------------------------------------------- plan

/// A planned env value with the benchmark copy or runs folder replaced by a
/// label, so a per-user path (which carries the user name) never reaches the
/// plan output and its privacy self-test.
fn plan_display_value(v: &str, root: &str, runs: &str) -> String {
    for (prefix, label) in [(root, "<bench>"), (runs, "<runs>")] {
        if prefix.is_empty() {
            continue;
        }
        if let Some(head) = v.get(..prefix.len()) {
            if head.eq_ignore_ascii_case(prefix) {
                let rest = &v[prefix.len()..];
                if rest.is_empty() || rest.starts_with(['\\', '/']) {
                    return format!("{label}{rest}");
                }
            }
        }
    }
    v.to_string()
}

/// `sweep plan`: the launch list, files and keys, planned env, launch
/// decision. Writes nothing (also with a marker present).
pub fn plan(ctx: &Ctx, spec_bytes: &[u8]) -> Res<String> {
    let c = spec::check(spec_bytes, &ctx.table)?;
    let slots = plan::schedule(&c);
    plan::check_budget(&c, &slots)?;
    let mut o = format!("sweep plan: {} arms, {} rounds, {} launches ({} warm-ups, discarded), budget {} launches / {} min\n", c.arms.len(), c.spec.repeats, slots.len(), slots.iter().filter(|s| s.warmup).count(), c.spec.budget.launches, c.spec.budget.wall_minutes);
    for s in &slots {
        o.push_str(&format!("  launch {:>3}: arm {} {} (round {})\n", s.idx, c.arms[s.arm].id, if s.warmup { "warm-up" } else { "measured" }, s.round));
    }
    o.push_str("files and keys it would touch (test-copy relative):\n");
    for idx in c.touched() {
        o.push_str(&format!("  index {idx}: {}\n", paths::ALLOWLIST[idx]));
        for a in &c.arms {
            for e in a.ini.iter().filter(|e| e.file == idx) {
                o.push_str(&format!("    arm {}: [{}] {} = {}\n", a.id, e.section, e.key, e.value));
            }
        }
    }
    let root = ctx.paths.test_root.to_string_lossy().into_owned();
    let runs = ctx.paths.runs_dir.to_string_lossy().into_owned();
    for a in &c.arms {
        o.push_str(&format!("planned env, arm {} (every other {}* is removed by the tool):\n", a.id, table::prefix()));
        for (n, v) in plan::planned_env_for(&ctx.paths, a, c.spec.frame_cap) {
            o.push_str(&format!("  {n}={}\n", plan_display_value(&v, &root, &runs)));
        }
    }
    o.push_str(&format!("launch tool: {}", spawn::quote_arg(&ctx.paths.tool.exe.to_string_lossy())));
    for a in &ctx.paths.tool.args {
        o.push_str(&format!(" {}", spawn::quote_arg(a)));
    }
    o.push_str(" -Name <sweepid8>-<idx>-<attempt> -SweepId <runid> ...\n");
    // V1-2a: the overhead arguments per arm, with the two labels only.
    if c.spec.overhead.is_some() {
        let run = RunId::parse("00000000000000000000000000000001").expect("a fixed placeholder id");
        for (i, a) in c.arms.iter().enumerate() {
            let s = Slot { idx: 0, arm: i, warmup: false, round: 0 };
            let extra = plan::overhead_tool_args(&c, &run, &s, 0, &HookPaths::labels()).split_off(plan::tool_args(&c, &run, &s, 0).len());
            o.push_str(&format!("overhead arm {} ({}): tool args added:{}\n", a.id, a.overhead.map_or("none", |x| x.as_str()), if extra.is_empty() { " none".to_string() } else { extra.iter().map(|x| format!(" {x}")).collect::<String>() }));
        }
    }
    o.push_str(&recovery_decision(ctx));
    o.push('\n');
    let decision = spawn::elevation_check(ctx.principal)
        .and_then(|_| ctx.arm_gate())
        .and_then(|_| if c.spec.overhead.is_some() { ctx.overhead_preflight() } else { Ok(()) })
        .and_then(|_| pins_present(ctx, &c))
        .and_then(|_| contents(ctx, &c).and_then(|cont| pre_edit_pinned(ctx, &cont)))
        .and_then(|_| if c.spec.presentmon { ctx.pm_readiness_check(&mbench_presentmon::capture::sweep_pm_env()) } else { Ok(()) });
    match decision {
        Ok(()) => o.push_str("launch decision: PROCEED\n"),
        Err(e) => o.push_str(&format!("launch decision: {}\n", e.code)),
    }
    o.push_str("plan only: nothing written, no process started\n");
    Ok(o)
}

// ---------------------------------------------------------------- run

struct LoopState {
    started: usize,
    failed: usize,
    consecutive: Vec<u32>,
    stopped_arm: Vec<bool>,
    done: Vec<bool>,
    attempts: Vec<u32>,
    need_warmup: bool,
    codes: Vec<&'static str>,
}

impl LoopState {
    fn from_journal(n_slots: usize, n_arms: usize, slots: &[Slot], j: Option<&durable::Journal>) -> LoopState {
        let mut s = LoopState { started: 0, failed: 0, consecutive: vec![0; n_arms], stopped_arm: vec![false; n_arms], done: vec![false; n_slots], attempts: vec![0; n_slots], need_warmup: true, codes: Vec::new() };
        let Some(j) = j else { return s };
        s.started = j.started();
        for r in &j.records {
            match r {
                Record::Started { idx, attempt, .. } if *idx < n_slots => s.attempts[*idx] = s.attempts[*idx].max(attempt + 1),
                Record::Finished { idx, warmup, ok, .. } if *idx < n_slots => {
                    let arm = slots[*idx].arm;
                    if *ok {
                        s.consecutive[arm] = 0;
                        if *warmup == slots[*idx].warmup {
                            s.done[*idx] = true;
                        }
                    } else {
                        s.failed += 1;
                        s.consecutive[arm] += 1;
                    }
                }
                _ => {}
            }
        }
        if let Some((idx, attempt)) = j.torn_started {
            if idx < n_slots {
                s.attempts[idx] = s.attempts[idx].max(attempt + 1);
            }
        }
        s
    }
}

/// A stop: a code, and whether the test copy may be restored.
struct Stop {
    refusal: Refusal,
    restore: bool,
}

impl From<Refusal> for Stop {
    fn from(r: Refusal) -> Stop {
        Stop { refusal: r, restore: true }
    }
}

struct Sweep<'c> {
    c: &'c Checked,
    slots: Vec<Slot>,
    run: RunId,
    dir: PathBuf,
    cont: Contents,
    marker: Marker,
    deadline_ms: u64,
    /// V1-1F.1: the `pm` env built once at preflight (`presentmon: true`).
    pm: Option<PmEnv>,
}

fn launch_once(ctx: &Ctx, sw: &mut Sweep, st: &mut LoopState, slot: &Slot, warmup: bool) -> Result<Facts, Stop> {
    let c = sw.c;
    if st.started >= c.spec.budget.launches as usize || date::now_ms() >= sw.deadline_ms {
        return Err(Refusal::new(codes::LAUNCH_BUDGET_REACHED, "the approved launch count or wall time is reached").into());
    }
    if spawn::disk_free(&ctx.paths.runs_dir).is_none_or(|f| f / (1024 * 1024) < c.spec.stop.disk_free_floor_mb) {
        return Err(Refusal::new(codes::DISK_FREE_FLOOR, "free disk space is below the floor").into());
    }
    let live = spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names());
    if live > 0 {
        return Err(Stop { refusal: Refusal::new(codes::SWEEP_BUSY, "a test-copy game is running before an apply"), restore: false });
    }
    for &idx in &sw.cont.touched {
        let want = sw.cont.arm[slot.arm][&idx].clone();
        let want_h = sha_hex(&want);
        let cur_b = apply::read_allowlisted(&ctx.paths, idx)?;
        let cur = sha_hex(&cur_b);
        let f = sw.marker.files.iter_mut().find(|f| f.idx == idx).expect("marker entry");
        // SECV11-3/-7: a mid-sweep rewrite (runtime, user) is caught before
        // the apply could overwrite it; only known hashes are ever replaced.
        baseline_ok(ctx, idx, &cur_b)?;
        if cur != f.pre_edit_sha256 && !f.written_sha256.contains(&cur) {
            return Err(Refusal::new(codes::CONFIG_BASELINE_MISMATCH, format!("index {idx} has a hash the runner did not write")).into());
        }
        if cur == want_h {
            continue;
        }
        if !f.written_sha256.contains(&want_h) && f.pre_edit_sha256 != want_h {
            f.written_sha256.push(want_h);
            ctx.wrote();
            durable::write_marker(&ctx.paths, &sw.marker)?;
        }
        ctx.wrote();
        apply::write_allowlisted(&ctx.paths, idx, &sw.run, &want)?;
    }
    #[cfg(any(test, feature = "testkit"))]
    if ctx.kill_after_apply == Some(st.started) {
        return Err(Stop { refusal: Refusal::new(TEST_KILLED, "simulated host kill after an apply"), restore: false });
    }
    // SECV11-3: the config baseline before every launch.
    for &idx in &sw.cont.touched {
        let b = apply::read_allowlisted(&ctx.paths, idx)?;
        baseline_ok(ctx, idx, &b)?;
        if b != sw.cont.arm[slot.arm][&idx] {
            return Err(Refusal::new(codes::CONFIG_BASELINE_MISMATCH, format!("index {idx} changed after the apply")).into());
        }
    }
    let attempt = st.attempts[slot.idx];
    let name = plan::launch_name(&sw.run, slot.idx, attempt);
    if measure::find_launch_dir(&ctx.paths, &name)?.is_some() {
        return Err(Refusal::new(codes::SWEEP_OUTPUT_EXISTS, format!("an output folder {name} exists")).into());
    }
    // V1-1F.1 (before the arm gate and the `Started` record): a measured
    // `presentmon: true` launch runs the watcher on a scoped thread; warm-ups
    // are never captured. The thread gets owned `Send` values and the
    // `Send + Sync` capture only (never `&Ctx`).
    let watch_in = match (&sw.pm, c.spec.presentmon && !warmup) {
        (Some(pm), true) => {
            let (settle_s, seconds) = pmcap::capture_plan(c.spec.window_minutes);
            let (settle, poll) = ctx.pm_watch_timing(settle_s);
            Some(pmcap::WatchInput { test_root: ctx.paths.test_root.clone(), target_root: ctx.paths.test_root.clone(), exe_names: spawn::game_exe_names().into_iter().map(str::to_string).collect(), exact_images: Vec::new(), settle, poll, seconds, launch: name.clone(), pm: pm.clone(), roots: ctx.roots.clone(), stop_at_tool_exit: false, windows: ctx.pm_window_query() })
        }
        (None, true) => return Err(Refusal::new(codes::PRESENTMON_UNAVAILABLE, "PM_ENV_MISSING").into()),
        _ => None,
    };
    // V1-1G: the arm gate before every spawn, immediately before the
    // `Started` record (SECV1G-8: a refusal leaves no orphan record); a
    // refusal restores under the SECV11-7 rules and stops.
    ctx.arm_gate()?;
    // V1-2a: an overhead spawn also needs arm `none` and no `vh-armed.json`,
    // still before the `Started` record.
    if c.spec.overhead.is_some() {
        ctx.capture_gate()?;
        ctx.vh_marker_absent()?;
    }
    ctx.wrote();
    durable::append(&ctx.paths, &sw.dir, &Record::Started { idx: slot.idx, attempt, warmup })?;
    st.started += 1;
    st.attempts[slot.idx] = attempt + 1;
    let s = Slot { warmup, ..*slot };
    let capture_fn = ctx.pm_capture_fn();
    let stop = AtomicBool::new(false);
    ctx.counters.spawns.set(ctx.counters.spawns.get() + 1);
    let (exit, pm_out) = std::thread::scope(|scope| {
        let watcher = watch_in.as_ref().map(|w| scope.spawn(|| pmcap::watch(w, &stop, capture_fn)));
        // V1-2a: `overhead_tool_args` equals `tool_args` for an ordinary spec.
        let exit = spawn::run_tool(&ctx.paths.tool, &plan::overhead_tool_args(c, &sw.run, &s, attempt, &ctx.hooks), ctx.paths.minute * c.spec.timeouts.launch_minutes);
        // SR-1F-11: stop flag, then an explicit join; a watcher panic is
        // `PM_NOT_CAPTURED` for this launch, never a re-panic.
        stop.store(true, Ordering::SeqCst);
        let pm_out = watcher.map(|h| h.join().unwrap_or_else(|_| pmcap::CaptureOut::not_captured()));
        (exit, pm_out)
    });
    // SR-1F-9 / SR-1F-10: persist on this thread (counted), or classify the code.
    let mut pm_stop: Option<Refusal> = None;
    let pm_code = pm_out.as_ref().map(|o| o.code);
    if let Some(out) = pm_out {
        match out.summary {
            Some(sum) if out.code == "OK" => {
                ctx.wrote();
                if let Err(e) = pmcap::persist(&ctx.paths, &ctx.roots, &ctx.needles, &sw.dir, &name, &sum) {
                    pm_stop = Some(e);
                }
            }
            _ if pmcap::machine_wide(out.code) => pm_stop = Some(Refusal::new(codes::PRESENTMON_UNAVAILABLE, out.code)),
            _ => {}
        }
    }
    // SECV11-1: the runner itself checks that no game is left.
    let left = spawn::wait_no_game(&ctx.paths.test_root, ctx.paths.post_exit_wait);
    if left > 0 {
        return Err(Stop { refusal: Refusal::new(codes::SWEEP_BUSY, format!("{left} test-copy game process(es) alive after the tool exit; no restore, the marker stays")), restore: false });
    }
    // V1-2a (SECV12a-6, precondition (d) "after"): arm `none` after every
    // overhead launch. A refusal records the launch as failed and stops the
    // sweep with restore; the stop note says ViceHook may still be installed.
    if c.spec.overhead.is_some() {
        if let Err(e) = ctx.capture_gate() {
            ctx.wrote();
            durable::append(&ctx.paths, &sw.dir, &Record::Finished { idx: slot.idx, attempt, warmup, ok: false, code: Some(codes::ARM_GATE_REFUSED.to_string()) })?;
            return Err(Refusal::new(codes::ARM_GATE_REFUSED, format!("{} (after the launch); {VH_MAY_BE_INSTALLED}", e.detail)).into());
        }
    }
    let mut facts = match (&exit, measure::find_launch_dir(&ctx.paths, &name)?) {
        (Ok(e), Some(d)) => launch_facts(ctx, c, slot.arm, &d, e.code, &sw.dir, &name, warmup),
        _ => Facts {
            fps: None,
            effective_cap: None,
            capped: false,
            fg: measure::FgMode::Unknown,
            codes: vec![codes::TOOL_FAILED],
            fg_config: measure::FgMode::Unknown,
            fg_source: measure::FgSource::Config,
            fg_flag: None,
            pm_code: None,
            rendered_fps: None,
            displayed_fps: None,
            capped_meter: false,
            capped_rendered: None,
            meter_basis: measure::MeterBasis::Unknown,
            gpu_busy_pct: None,
        },
    };
    facts.pm_code = pm_code;
    if exit.as_ref().is_ok_and(|e| e.timed_out) {
        facts.codes.insert(0, codes::LAUNCH_TIMEOUT);
    }
    ctx.wrote();
    durable::append(&ctx.paths, &sw.dir, &Record::Finished { idx: slot.idx, attempt, warmup, ok: facts.ok(), code: facts.codes.first().map(|c| c.to_string()) })?;
    #[cfg(any(test, feature = "testkit"))]
    if ctx.kill_after_launch == Some(st.started) {
        return Err(Stop { refusal: Refusal::new(TEST_KILLED, "simulated host kill after a launch"), restore: false });
    }
    // SR-1F-10: a machine-wide capture code (or a persist refusal) stops the
    // sweep after this launch, with restore.
    if let Some(r) = pm_stop {
        return Err(r.into());
    }
    Ok(facts)
}

/// One launch's `Facts` through `measure::evaluate_with_pm`. Warm-ups are
/// never captured (scope 1.3, Z8), so a warm-up is read as in a sweep
/// without PresentMon: no `pm\` read and no `PM_NOT_CAPTURED`.
#[allow(clippy::too_many_arguments)]
fn launch_facts(ctx: &Ctx, c: &Checked, arm: usize, d: &Path, code: Option<u32>, sweep_dir: &Path, name: &str, warmup: bool) -> Facts {
    let mut f = if warmup && c.spec.presentmon {
        let mut nc = c.clone();
        nc.spec.presentmon = false;
        measure::evaluate_with_pm(&ctx.paths, &nc, &ctx.table, &nc.arms[arm], d, code, sweep_dir, name)
    } else {
        measure::evaluate_with_pm(&ctx.paths, c, &ctx.table, &c.arms[arm], d, code, sweep_dir, name)
    };
    add_overhead_codes(c, arm, d, !warmup, &mut f);
    f
}

/// V1-2a: an overhead launch's `measure::overhead_codes` appended to its
/// codes (nothing for an ordinary spec).
fn add_overhead_codes(c: &Checked, arm: usize, d: &Path, measured: bool, f: &mut Facts) {
    if c.spec.overhead.is_none() {
        return;
    }
    if let Some(a) = c.arms[arm].overhead {
        for code in measure::overhead_codes(d, a, measured) {
            if !f.codes.contains(&code) {
                f.codes.push(code);
            }
        }
    }
}


fn execute(ctx: &Ctx, sw: &mut Sweep, st: &mut LoopState) -> Result<(), Stop> {
    let spec = sw.c.spec.clone();
    let slots = sw.slots.clone();
    for slot in &slots {
        loop {
            if st.done[slot.idx] || st.stopped_arm[slot.arm] {
                break;
            }
            let warmup = slot.warmup || st.need_warmup;
            let facts = launch_once(ctx, sw, st, slot, warmup)?;
            if facts.ok() {
                st.consecutive[slot.arm] = 0;
                if warmup {
                    st.need_warmup = false;
                }
                if warmup == slot.warmup {
                    st.done[slot.idx] = true;
                }
                continue;
            }
            st.codes.extend(facts.codes.iter().copied());
            st.failed += 1;
            st.consecutive[slot.arm] += 1;
            st.need_warmup = true;
            if st.failed >= spec.stop.total_failures as usize {
                return Err(Refusal::new("SWEEP_STOPPED_FAILURES", format!("{} failed launches in total", st.failed)).into());
            }
            if st.consecutive[slot.arm] >= spec.stop.variant_consecutive_failures {
                if slot.arm == 0 {
                    return Err(Refusal::new("SWEEP_STOPPED_FAILURES", "the baseline arm failed twice in a row").into());
                }
                st.stopped_arm[slot.arm] = true;
                st.codes.push("VARIANT_STOPPED");
            }
        }
    }
    Ok(())
}

/// Restore every touched file to its pre-edit bytes (SECV11-1/-7): only
/// with no live game, only from a known hash; then remove the marker.
fn restore(ctx: &Ctx, sw: &Sweep) -> Res<()> {
    let live = spawn::wait_no_game(&ctx.paths.test_root, ctx.paths.post_exit_wait);
    if live > 0 {
        return refuse(codes::SWEEP_RECOVERY_REFUSED, "a test-copy game is running; no restore, the marker stays");
    }
    let mut drift = 0;
    for &idx in &sw.cont.touched {
        let pre = &sw.cont.pre[&idx];
        let cur = sha_hex(&apply::read_allowlisted(&ctx.paths, idx)?);
        let f = sw.marker.files.iter().find(|f| f.idx == idx).expect("marker entry");
        if cur == f.pre_edit_sha256 {
            continue;
        }
        if !f.written_sha256.contains(&cur) {
            drift += 1;
            continue;
        }
        ctx.wrote();
        apply::write_allowlisted(&ctx.paths, idx, &sw.run, pre)?;
    }
    if drift > 0 {
        return refuse(codes::SWEEP_DRIFT, format!("{drift} file(s) with an unknown hash; no write to them, the marker stays; restore from backup by hand"));
    }
    ctx.wrote();
    durable::clear_marker(&ctx.paths, &sw.run)
}

/// The measured launches recorded in the journal, re-read from their folders.
fn collect_measured(ctx: &Ctx, c: &Checked, run: &RunId, slots: &[Slot], j: &durable::Journal, sweep_dir: &Path) -> Vec<Measured> {
    let mut last: BTreeMap<usize, u32> = BTreeMap::new();
    for r in &j.records {
        if let Record::Finished { idx, attempt, warmup: false, ok: true, .. } = r {
            if *idx < slots.len() && !slots[*idx].warmup {
                last.insert(*idx, *attempt);
            }
        }
    }
    let mut out = Vec::new();
    for (idx, attempt) in last {
        let s = slots[idx];
        let name = plan::launch_name(run, idx, attempt);
        let Ok(Some(d)) = measure::find_launch_dir(&ctx.paths, &name) else { continue };
        let mut facts = measure::evaluate_with_pm(&ctx.paths, c, &ctx.table, &c.arms[s.arm], &d, Some(0), sweep_dir, &name);
        add_overhead_codes(c, s.arm, &d, true, &mut facts);
        if facts.ok() {
            out.push(Measured { slot: s, facts });
        }
    }
    out
}

fn finish(ctx: &Ctx, sw: &Sweep, st: &LoopState, res: Result<(), Stop>, unattended: bool) -> Res<Outcome> {
    let mut codes_ = st.codes.clone();
    let mut notes = Vec::new();
    let mut state = "COMPLETE";
    let restore_allowed = match &res {
        Ok(()) => true,
        Err(s) => {
            state = "STOPPED";
            codes_.push(s.refusal.code);
            notes.push(s.refusal.to_string());
            s.restore
        }
    };
    if restore_allowed {
        if let Err(e) = restore(ctx, sw) {
            state = "STOPPED";
            codes_.push(e.code);
            notes.push(e.to_string());
        }
    } else {
        notes.push("no restore: the marker stays; run `mbench sweep recover` once no test-copy game runs".into());
    }
    let max = 2 * sw.c.spec.budget.launches as usize + 2;
    let measured = durable::read_journal(&ctx.paths, &sw.dir, max).map(|j| collect_measured(ctx, sw.c, &sw.run, &sw.slots, &j, &sw.dir)).unwrap_or_default();
    let ids: Vec<String> = sw.c.arms.iter().map(|a| a.id.clone()).collect();
    // V1-2a: the overhead table (schema /4) for an overhead spec.
    let t = match sw.c.spec.overhead {
        Some(ov) => report::build_overhead_for(&ids, sw.c.spec.frame_cap, sw.c.spec.presentmon, ov, sw.c.arms.get(1).and_then(|a| a.overhead).unwrap_or(crate::spec::OverheadArm::Plain), &measured),
        None => report::build_pm(&ids, sw.c.spec.frame_cap, sw.c.spec.presentmon, &measured),
    };
    let label = if unattended { format!("{state} UNATTENDED") } else { state.to_string() };
    let status = report::status_line(&label, st.started, st.failed, &codes_);
    let mut report_dir = None;
    match durable::create_report_dir(&ctx.paths, &sw.dir) {
        Ok(d) => {
            ctx.wrote();
            match report::write(&d, &ctx.roots, &ctx.needles, &t, &status) {
                Ok(()) => report_dir = Some(d),
                Err(e) => notes.push(e.to_string()),
            }
        }
        Err(e) => notes.push(e.to_string()),
    }
    Ok(Outcome { state, codes: codes_, launches: st.started, failed: st.failed, run: sw.run, report_dir, notes })
}

/// Common preflight of `run` and `resume`: spec, elevation, lock, arm
/// gate, startup recovery, pins, and (V1-1F.1, `presentmon: true`) last the
/// PresentMon readiness check with the `pm` env built here, once. Returns
/// the lock (held until exit).
fn preflight(ctx: &Ctx, spec_bytes: &[u8]) -> Res<(Checked, spawn::Lock, Vec<String>, Option<PmEnv>)> {
    let c = spec::check(spec_bytes, &ctx.table)?;
    spawn::elevation_check(ctx.principal)?;
    let lock = spawn::acquire(&ctx.paths.mutex_name)?;
    ctx.arm_gate()?;
    // V1-2a: before startup recovery, the first possible write.
    if c.spec.overhead.is_some() {
        ctx.overhead_preflight()?;
    }
    let mut notes = Vec::new();
    if durable::read_marker(&ctx.paths)?.is_some() {
        let r = recover_locked(ctx)?;
        notes.push("startup recovery ran".to_string());
        notes.extend(r.lines);
    }
    // F4 / C: the same preflight as a pack run: an interrupted save import is tidied
    //     first; a copy that still has no save never reaches the world, so nothing is
    //     launched (a tidy refusal is the answer then). A copy that has its save runs,
    //     with the `setup status` line for anything still left beside it.
    let root = &ctx.paths.test_root;
    let tidy = if mbench_detect::savepaths::import_leftovers(root).is_empty() { Ok(Vec::new()) } else { crate::saveguard::recover_import(&crate::saveguard::layout_for_root(root, &ctx.paths.runs_dir), root) };
    if mbench_detect::savepaths::package_has_save(root) != Some(true) {
        if !mbench_detect::savepaths::import_leftovers(root).is_empty() {
            tidy?;
        }
        return refuse(codes::COPY_NO_SAVE, mbench_detect::savepaths::COPY_NO_SAVE_TEXT);
    }
    if let Some(l) = mbench_detect::savepaths::import_leftover_line(root, &mbench_detect::savepaths::import_leftovers(root)) {
        notes.push(format!("save import: {l}"));
    }
    pins_present(ctx, &c)?;
    let pm = if c.spec.presentmon {
        let pm = mbench_presentmon::capture::sweep_pm_env();
        ctx.pm_readiness_check(&pm)?;
        Some(pm)
    } else {
        None
    };
    Ok((c, lock, notes, pm))
}

/// `sweep run`.
pub fn run(ctx: &Ctx, spec_bytes: &[u8], unattended: bool) -> Res<Outcome> {
    let (c, _lock, notes, pm) = preflight(ctx, spec_bytes)?;
    let slots = plan::schedule(&c);
    plan::check_budget(&c, &slots)?;
    let cont = contents(ctx, &c)?;
    pre_edit_pinned(ctx, &cont)?;
    if spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names()) > 0 {
        return refuse(codes::SWEEP_BUSY, "a test-copy game is running; nothing written");
    }
    let run = RunId::new()?;
    let day = date::today();
    let now = date::now_ms();
    let deadline_ms = now + (ctx.paths.minute * c.spec.budget.wall_minutes).as_millis() as u64;
    ctx.wrote();
    let dir = durable::create_sweep_dir(&ctx.paths, &day, &run)?;
    // Backups through the out module (never replaces), then each re-hashed
    // and synced before the first edit (SECV11-2).
    let bdir = dir.join("backup");
    let mut stg = mbench_detect::out::create_staging(&bdir, &ctx.roots).map_err(|_| Refusal::new(codes::SWEEP_IO, "backup staging"))?;
    for (idx, b) in &cont.pre {
        stg.write(&format!("file-{idx}"), b).map_err(|_| Refusal::new(codes::SWEEP_IO, "backup write"))?;
    }
    ctx.wrote();
    stg.promote().map_err(|_| Refusal::new(codes::SWEEP_IO, "backup promote"))?;
    for (idx, b) in &cont.pre {
        ctx.wrote();
        apply::sync_backup(&backup_path(ctx, &day, &run, *idx), &crate::sha256(b))?;
    }
    let (lb, tool, tab) = toolchain(ctx);
    let header = Header { schema: durable::JOURNAL_SCHEMA.into(), run_id: run.hex(), date: day.clone(), spec_sha256: hex(&c.sha256), budget_launches: c.spec.budget.launches, deadline_unix_ms: deadline_ms, lbench_sha256: lb, tool_sha256: tool, table_sha256: tab };
    ctx.wrote();
    durable::create_journal(&ctx.paths, &dir, &header)?;
    let marker = Marker { schema: durable::MARKER_SCHEMA.into(), run_id: run.hex(), date: day.clone(), files: cont.pre.iter().map(|(idx, b)| MarkerFile { idx: *idx, pre_edit_sha256: sha_hex(b), written_sha256: Vec::new() }).collect() };
    ctx.wrote();
    durable::write_marker(&ctx.paths, &marker)?;
    let mut sw = Sweep { c: &c, slots, run, dir, cont, marker, deadline_ms, pm };
    let mut st = LoopState::from_journal(sw.slots.len(), c.arms.len(), &sw.slots, None);
    let res = execute(ctx, &mut sw, &mut st);
    if let Err(s) = &res {
        if s.refusal.code == TEST_KILLED {
            return Err(s.refusal.clone());
        }
    }
    let mut out = finish(ctx, &sw, &st, res, unattended)?;
    out.notes.splice(0..0, notes);
    Ok(out)
}

/// `sweep resume --run-id`: continue from the journal without re-running a
/// finished launch; the next launch is a warm-up (SECV11-5).
pub fn resume(ctx: &Ctx, spec_bytes: &[u8], run: &RunId, unattended: bool) -> Res<Outcome> {
    let (c, _lock, notes, pm) = preflight(ctx, spec_bytes)?;
    let slots = plan::schedule(&c);
    plan::check_budget(&c, &slots)?;
    let (dir, day) = find_sweep_dir(ctx, run)?;
    let j = durable::read_journal(&ctx.paths, &dir, 2 * c.spec.budget.launches as usize + 2)?;
    if j.header.run_id != run.hex() || j.header.date != day {
        return refuse(codes::SWEEP_JOURNAL_CORRUPT, "the journal header does not match its folder");
    }
    if j.header.spec_sha256 != hex(&c.sha256) || j.header.budget_launches != c.spec.budget.launches {
        return refuse(codes::SWEEP_SPEC_CHANGED, "the spec differs from the journal header");
    }
    let (lb, tool, tab) = toolchain(ctx);
    if j.header.lbench_sha256 != lb || j.header.tool_sha256 != tool || j.header.table_sha256 != tab {
        return refuse(codes::SWEEP_TOOLCHAIN_CHANGED, "mbench.exe, the tool script or the allowlist table changed since the run started");
    }
    if j.started() >= c.spec.budget.launches as usize || date::now_ms() >= j.header.deadline_unix_ms {
        return refuse(codes::LAUNCH_BUDGET_REACHED, format!("{} started launches against a budget of {}, or the deadline has passed", j.started(), c.spec.budget.launches));
    }
    let cont = contents(ctx, &c)?;
    pre_edit_pinned(ctx, &cont)?;
    for (idx, b) in &cont.pre {
        let bk = mbench_detect::fsread::read_capped(&backup_path(ctx, &day, run, *idx), apply::FILE_CAP).map_err(|_| Refusal::new(codes::SWEEP_BACKUP_UNVERIFIED, "a backup cannot be read"))?;
        if bk != *b {
            return refuse(codes::SWEEP_DRIFT, format!("index {idx} differs from the run's backup; no write"));
        }
    }
    if spawn::live_game_count(&ctx.paths.test_root, &spawn::game_exe_names()) > 0 {
        return refuse(codes::SWEEP_BUSY, "a test-copy game is running; nothing written");
    }
    let marker = Marker { schema: durable::MARKER_SCHEMA.into(), run_id: run.hex(), date: day.clone(), files: cont.pre.iter().map(|(idx, b)| MarkerFile { idx: *idx, pre_edit_sha256: sha_hex(b), written_sha256: Vec::new() }).collect() };
    ctx.wrote();
    durable::write_marker(&ctx.paths, &marker)?;
    let mut st = LoopState::from_journal(slots.len(), c.arms.len(), &slots, Some(&j));
    st.need_warmup = true;
    let mut sw = Sweep { c: &c, slots, run: *run, dir, cont, marker, deadline_ms: j.header.deadline_unix_ms, pm };
    let res = execute(ctx, &mut sw, &mut st);
    if let Err(s) = &res {
        if s.refusal.code == TEST_KILLED {
            return Err(s.refusal.clone());
        }
    }
    let mut out = finish(ctx, &sw, &st, res, unattended)?;
    out.notes.splice(0..0, notes);
    Ok(out)
}

/// `sweep report --run-id`: re-read the journal and the launch folders and
/// write a new `report-<k>`. Never touches the test copy, marker or journal.
pub fn report(ctx: &Ctx, spec_bytes: &[u8], run: &RunId) -> Res<(PathBuf, String)> {
    let c = spec::check(spec_bytes, &ctx.table)?;
    let slots = plan::schedule(&c);
    let (dir, _) = find_sweep_dir(ctx, run)?;
    let j = durable::read_journal(&ctx.paths, &dir, 2 * c.spec.budget.launches as usize + 2)?;
    if j.header.spec_sha256 != hex(&c.sha256) {
        return refuse(codes::SWEEP_SPEC_CHANGED, "the spec differs from the journal header");
    }
    let measured = collect_measured(ctx, &c, run, &slots, &j, &dir);
    let ids: Vec<String> = c.arms.iter().map(|a| a.id.clone()).collect();
    // V1-2a: the overhead table (schema /4) for an overhead spec.
    let t = match c.spec.overhead {
        Some(ov) => report::build_overhead_for(&ids, c.spec.frame_cap, c.spec.presentmon, ov, c.arms.get(1).and_then(|a| a.overhead).unwrap_or(crate::spec::OverheadArm::Plain), &measured),
        None => report::build_pm(&ids, c.spec.frame_cap, c.spec.presentmon, &measured),
    };
    let failed = j.records.iter().filter(|r| matches!(r, Record::Finished { ok: false, .. })).count();
    let status = report::status_line("REPORT", j.started(), failed, &[]);
    let d = durable::create_report_dir(&ctx.paths, &dir)?;
    ctx.wrote();
    report::write(&d, &ctx.roots, &ctx.needles, &t, &status)?;
    Ok((d, recovery_decision(ctx)))
}
