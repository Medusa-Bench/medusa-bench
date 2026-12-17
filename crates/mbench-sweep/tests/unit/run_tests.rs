// SPDX-License-Identifier: GPL-3.0-or-later
//! A1, A3-A5, A11 and the SECV11-D1 cases: `run`, `resume`, `recover`,
//! `plan` and `report` on a fake package tree with the fake tool.

use super::*;
use crate::durable;
use crate::runner::{self, Ctx};
use crate::RunId;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn pass() -> Option<FakeGate> {
    Some(mbench_testkit::sweep::passing_arm_gate)
}

/// A refusing fake gate (V1-1G: replaces V1-1's production stub in the
/// ordering tests, so no unit test reaches the real test copy's gate).
fn refusing() -> Option<FakeGate> {
    Some(|| Err("failed clause a"))
}

fn marker_run(env: &Env) -> RunId {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(env.runs.path().join("sweep-armed.json")).unwrap()).unwrap();
    RunId::parse(v["run_id"].as_str().unwrap()).unwrap()
}

fn marker_exists(env: &Env) -> bool {
    env.runs.path().join("sweep-armed.json").exists()
}

fn sweep_dir(env: &Env, run: &RunId) -> PathBuf {
    for e in std::fs::read_dir(env.runs.path()).unwrap().flatten() {
        let d = e.path().join(format!("sweep-{}", run.hex()));
        if d.is_dir() {
            return d;
        }
    }
    panic!("no sweep dir")
}

fn journal(env: &Env, run: &RunId) -> Vec<durable::Record> {
    durable::parse_journal(&std::fs::read(sweep_dir(env, run).join("journal.jsonl")).unwrap(), 1000).unwrap().records
}

fn zero(ctx: &Ctx) {
    assert_eq!(ctx.counters.writes.get(), 0, "writes");
    assert_eq!(ctx.counters.spawns.get(), 0, "spawns");
}

/// Every `args.txt` the fake tool wrote under the runs folder.
fn argvs(env: &Env) -> Vec<String> {
    mbench_testkit::walk(env.runs.path()).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "args.txt")).map(|p| std::fs::read_to_string(p).unwrap()).collect()
}

// ------------------------------------------------------------- gate refusal order (A4, A11)

#[test]
fn a4_gate_refusal_refuses_run_and_resume_with_zero_writes() {
    let _g = shared();
    let env = Env::new();
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), refusing());
    let before = env.snapshot();
    let s = spec(&[("v", "xess")], 1, 20);
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, "ARM_GATE_REFUSED");
    assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), true).unwrap_err().code, "ARM_GATE_REFUSED");
    zero(&ctx);
    assert_eq!(env.snapshot(), before);
}

#[test]
fn a4_d1_2_gate_comes_before_startup_recovery() {
    let _g = shared();
    let env = Env::new();
    // A valid marker and a touched file whose hash is not the recorded one.
    plant_marker(&env, &[]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), refusing());
    let before = env.snapshot();
    let s = spec(&[("v", "xess")], 1, 20);
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, "ARM_GATE_REFUSED");
    assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), false).unwrap_err().code, "ARM_GATE_REFUSED");
    zero(&ctx);
    assert_eq!(env.snapshot(), before, "no recovery ran; marker and files byte-identical");
}

/// A11 / PV11-3: an unpinned config baseline (fixture pins: zero entries,
/// or the touched index 0 missing) refuses `run`, `resume` and the plan's
/// launch decision `CONFIG_BASELINE_UNPINNED` with zero writes and spawns,
/// past a passing gate. Independent of the production pins.
#[test]
fn a11_unpinned_pins_refuse_with_zero_writes() {
    let _g = shared();
    for pins in [empty_pins(), idx1_only_pins()] {
        let env = Env::new();
        let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, pins, pass());
        let before = env.snapshot();
        let s = spec(&[("v", "xess")], 1, 20);
        assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
        assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), false).unwrap_err().code, "CONFIG_BASELINE_UNPINNED");
        let plan = runner::plan(&ctx, &s).unwrap();
        assert!(plan.contains("launch decision: CONFIG_BASELINE_UNPINNED"), "{plan}");
        zero(&ctx);
        assert_eq!(env.snapshot(), before);
    }
}

/// The production (embedded) pins on the fake tree, past a passing gate,
/// with zero writes and spawns whatever they hold: empty pins refuse
/// `CONFIG_BASELINE_UNPINNED`; the user-confirmed capture of the real test
/// copy passes the pins check (so `resume` reaches its run lookup) and
/// never matches the synthetic fixture files (`CONFIG_BASELINE_MISMATCH`).
#[test]
fn a11_production_pins_on_the_fake_tree_refuse_with_zero_writes() {
    let _g = shared();
    let env = Env::new();
    let p = crate::pins::production().clone();
    let empty = p.entries.is_empty();
    if !empty {
        assert_eq!(p.entries.len(), crate::paths::ALLOWLIST.len());
    }
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, p, pass());
    let before = env.snapshot();
    let s = spec(&[("v", "xess")], 1, 20);
    let (run_code, resume_code) = if empty { ("CONFIG_BASELINE_UNPINNED", "CONFIG_BASELINE_UNPINNED") } else { ("CONFIG_BASELINE_MISMATCH", "SWEEP_NOT_FOUND") };
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, run_code);
    assert_eq!(runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), false).unwrap_err().code, resume_code);
    let plan = runner::plan(&ctx, &s).unwrap();
    assert!(plan.contains(&format!("launch decision: {run_code}\n")), "{plan}");
    zero(&ctx);
    assert_eq!(env.snapshot(), before);
}

// ------------------------------------------------------------- plan (A1)

#[test]
fn a1_plan_writes_nothing_even_with_a_marker() {
    let _g = shared();
    let env = Env::new();
    plant_marker(&env, &[&opti_with("xess")]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), refusing());
    let before = env.snapshot();
    let out = runner::plan(&ctx, &spec(&[("v", "xess"), ("w", "fsr22")], 2, 50)).unwrap();
    assert!(out.contains("warm-up") && out.contains("measured"));
    assert!(out.contains(r"index 0: bin\OptiScaler.ini"));
    assert!(out.contains("restore it from its backup"), "{out}");
    assert!(out.contains("launch decision: ARM_GATE_REFUSED"), "{out}");
    assert_eq!(runner::plan(&ctx, &spec(&[("v", "xess")], 3, 5)).unwrap_err().code, "LAUNCH_BUDGET_EXCEEDED");
    zero(&ctx);
    assert_eq!(env.snapshot(), before);
}

// ------------------------------------------------------------- full run

#[test]
fn full_run_restores_and_reports_and_every_spawn_carries_the_sweep_id() {
    let _g = shared();
    let env = Env::new();
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 2, 20), true).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    assert_eq!(o.launches, 10);
    assert_eq!(env.opti(), OPTI.as_bytes(), "restored byte-identical");
    assert!(!marker_exists(&env), "marker removed after a verified restore");
    let rd = o.report_dir.unwrap();
    let t: serde_json::Value = serde_json::from_slice(&std::fs::read(rd.join("table.json")).unwrap()).unwrap();
    assert_eq!(t["arms"][1]["launches"], 2);
    assert!(std::fs::read_to_string(rd.join("status.txt")).unwrap().starts_with("SWEEP COMPLETE UNATTENDED launches=10"));
    let a = argvs(&env);
    assert_eq!(a.len(), 10);
    for x in a {
        assert!(x.contains(&format!("-SweepId\n{}", o.run.hex())), "{x}");
    }
    assert_eq!(ctx.counters.spawns.get(), 10);
}

// ------------------------------------------------------------- recovery (A3)

#[test]
fn a3_recover_while_the_mutex_is_held_is_busy() {
    let _g = shared();
    let env = Env::new();
    plant_marker(&env, &[]);
    let name = env.mutex.clone();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let h = std::thread::spawn(move || {
        let _l = crate::spawn::acquire(&name).unwrap();
        ready_tx.send(()).unwrap();
        let _ = rx.recv();
    });
    ready_rx.recv().unwrap();
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    assert_eq!(runner::recover(&ctx).unwrap_err().code, "SWEEP_BUSY");
    tx.send(()).unwrap();
    h.join().unwrap();
    zero(&ctx);
}

#[test]
fn a3_live_game_refuses_recover_and_apply() {
    let _g = exclusive();
    let env = Env::new();
    plant_marker(&env, &[&opti_with("xess")]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let mut larp = mbench_testkit::sweep::FakeLarp::start(env.root.path(), 60);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let before = env.snapshot();
    assert_eq!(runner::recover(&ctx).unwrap_err().code, "SWEEP_RECOVERY_REFUSED");
    assert_eq!(runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err().code, "SWEEP_RECOVERY_REFUSED");
    assert_eq!(env.snapshot(), before);
    zero(&ctx);
    larp.kill();
    // No marker: the apply refuses with a live game.
    let env = Env::new();
    let mut larp = mbench_testkit::sweep::FakeLarp::start(env.root.path(), 60);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let before = env.snapshot();
    assert_eq!(runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err().code, "SWEEP_BUSY");
    assert_eq!(env.snapshot(), before);
    zero(&ctx);
    larp.kill();
}

#[test]
fn a3_recover_restores_only_known_hashes() {
    let _g = shared();
    // Known runner-written hash: restored, marker removed; an extra file in
    // the backup folder is reported, not deleted.
    let env = Env::new();
    plant_marker(&env, &[&opti_with("xess")]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    let planted = mbench_testkit::put(env.runs.path(), &format!(r"2026-12-11\sweep-{RUN}\backup\planted.txt"), b"x");
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    let r = runner::recover(&ctx).unwrap();
    assert_eq!(env.opti(), OPTI.as_bytes());
    assert!(!marker_exists(&env));
    assert!(planted.exists());
    assert!(r.lines.iter().any(|l| l.contains("extra entry in the backup folder")), "{r:?}");
    // Unknown hash: SWEEP_DRIFT, no write, marker kept.
    let env = Env::new();
    plant_marker(&env, &[]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("fsr22"));
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    let before = env.snapshot();
    assert_eq!(runner::recover(&ctx).unwrap_err().code, "SWEEP_DRIFT");
    assert_eq!(env.snapshot(), before);
}

#[test]
fn a3_backup_with_a_wrong_hash_refuses_and_changes_nothing() {
    let _g = shared();
    let env = Env::new();
    plant_marker(&env, &[&opti_with("xess")]);
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", opti_with("xess"));
    mbench_testkit::put(env.runs.path(), &format!(r"2026-12-11\sweep-{RUN}\backup\file-0"), b"tampered");
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    let before = env.snapshot();
    assert_eq!(runner::recover(&ctx).unwrap_err().code, "SWEEP_RECOVERY_REFUSED");
    assert_eq!(env.snapshot(), before);
}

#[test]
fn a3_stage_leftovers_exact_name_only() {
    let _g = shared();
    let env = Env::new();
    plant_marker(&env, &[]);
    let exact = mbench_testkit::put(env.root.path(), &format!(r"bin\OptiScaler.ini.mbench-stage-{RUN}"), b"s");
    let look = mbench_testkit::put(env.root.path(), &format!(r"bin\OptiScaler.ini.lbench-stage-{}", "f".repeat(32)), b"s");
    let mstage = mbench_testkit::put(env.runs.path(), &format!("sweep-armed.json.mbench-stage-{RUN}"), b"s");
    // R3: the exact leftovers of an interrupted run of the build before the rename are cleaned up too.
    let legacy = mbench_testkit::put(env.root.path(), &format!(r"bin\OptiScaler.ini.lbench-stage-{RUN}"), b"s");
    let lmstage = mbench_testkit::put(env.runs.path(), &format!("sweep-armed.json.lbench-stage-{RUN}"), b"s");
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    let r = runner::recover(&ctx).unwrap();
    assert!(!exact.exists() && !mstage.exists() && !legacy.exists() && !lmstage.exists());
    assert!(look.exists());
    assert!(r.lines.iter().any(|l| l.contains("reported, not deleted")), "{r:?}");
}

#[test]
fn a3_marker_probes() {
    let _g = shared();
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let good = serde_json::json!({ "schema": "lbench-sweep-marker/1", "run_id": RUN, "date": "2026-12-11", "files": [] });
    let mut extra = good.clone();
    extra["path"] = serde_json::json!(r"C:\x");
    mbench_testkit::put(env.runs.path(), "sweep-armed.json", serde_json::to_vec(&extra).unwrap());
    assert_eq!(durable::read_marker(&p).unwrap_err().code, "SWEEP_MARKER_INVALID");
    let mut big = good.clone();
    big["files"] = serde_json::json!([{ "idx": 0, "pre_edit_sha256": "a".repeat(64), "written_sha256": vec!["b".repeat(64); 300] }]);
    mbench_testkit::put(env.runs.path(), "sweep-armed.json", serde_json::to_vec(&big).unwrap());
    assert_eq!(durable::read_marker(&p).unwrap_err().code, "SWEEP_MARKER_INVALID");
    let mut badidx = good.clone();
    badidx["files"] = serde_json::json!([{ "idx": 7, "pre_edit_sha256": "a".repeat(64), "written_sha256": [] }]);
    mbench_testkit::put(env.runs.path(), "sweep-armed.json", serde_json::to_vec(&badidx).unwrap());
    assert_eq!(durable::read_marker(&p).unwrap_err().code, "SWEEP_MARKER_INVALID");
    mbench_testkit::put(env.runs.path(), "sweep-armed.json", serde_json::to_vec(&good).unwrap());
    assert!(durable::read_marker(&p).unwrap().is_some());
}

#[test]
fn a3_baseline_mismatch_before_the_first_apply_and_between_launches() {
    let _g = shared();
    let env = Env::new();
    mbench_testkit::put(env.root.path(), r"bin\OptiScaler.ini", OPTI.replace("Path = auto", "Path = autx"));
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let before = env.snapshot();
    assert_eq!(runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err().code, "CONFIG_BASELINE_MISMATCH");
    zero(&ctx);
    assert_eq!(env.snapshot(), before);
    // Between launches: the fake tool rewrites a non-allowlisted byte.
    let env = Env::new();
    let ctx = env.ctx(env.paths("mutate", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap();
    assert_eq!(o.state, "STOPPED");
    assert!(o.codes.contains(&"CONFIG_BASELINE_MISMATCH"), "{o:?}");
    assert_eq!(o.launches, 1, "no launch after the mismatch");
    assert!(marker_exists(&env), "an unknown hash is never overwritten (SWEEP_DRIFT); the marker stays");
}

#[test]
fn a3_simulated_kill_after_apply_then_recover() {
    let _g = shared();
    let env = Env::new();
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    ctx.kill_after_apply = Some(2);
    assert_eq!(runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap_err().code, runner::TEST_KILLED);
    assert_eq!(env.opti(), opti_with("xess"), "killed with the variant applied");
    assert!(marker_exists(&env));
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), None);
    runner::recover(&ctx).unwrap();
    assert_eq!(env.opti(), OPTI.as_bytes());
    assert!(!marker_exists(&env));
}

// ------------------------------------------------------------- job (A4)

#[test]
fn a4_hung_tool_with_grandchild_is_killed_by_the_job() {
    let _g = exclusive();
    let env = Env::new();
    let gc = mbench_testkit::sweep::FakeLarp::exe(env.root.path());
    let mut p = env.paths("hang", &["--grandchild".into(), gc.display().to_string()]);
    p.minute = Duration::from_secs(3);
    let ctx = env.ctx(p, &NotElevated, fixture_pins(), pass());
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap();
    assert_eq!(o.state, "STOPPED");
    assert!(o.codes.contains(&"LAUNCH_TIMEOUT"), "{o:?}");
    assert!(!o.codes.contains(&"SWEEP_BUSY"), "the post-exit check passed: {o:?}");
    assert_eq!(crate::spawn::live_game_count(env.root.path(), &["larp.exe"]), 0, "tool and grandchild gone");
    assert_eq!(env.opti(), OPTI.as_bytes());
    assert!(!marker_exists(&env));
}

#[test]
fn a4_grandchild_outside_the_job_stops_without_restore() {
    let _g = exclusive();
    let env = Env::new();
    let runs = env.runs.path().to_path_buf();
    let root = env.root.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let h = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if mbench_testkit::walk(&runs).iter().any(|p| p.file_name().is_some_and(|n| n == "outside.req")) {
                let _l = mbench_testkit::sweep::FakeLarp::start(&root, 60);
                let _ = rx.recv_timeout(Duration::from_secs(60));
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let ctx = env.ctx(env.paths("outside", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::run(&ctx, &spec(&[("v", "xess")], 1, 20), false).unwrap();
    tx.send(()).unwrap();
    h.join().unwrap();
    assert_eq!(o.state, "STOPPED");
    assert!(o.codes.contains(&"SWEEP_BUSY"), "{o:?}");
    assert!(o.notes.iter().any(|n| n.contains("no restore")), "{o:?}");
    assert!(marker_exists(&env), "marker kept");
}

// ------------------------------------------------------------- journal (A5)

fn killed_run(env: &Env, after: usize, launches: u32) -> RunId {
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    ctx.kill_after_launch = Some(after);
    assert_eq!(runner::run(&ctx, &spec(&[("v", "xess")], 1, launches), false).unwrap_err().code, runner::TEST_KILLED);
    marker_run(env)
}

#[test]
fn a5_resume_continues_without_rerunning_and_starts_with_a_warmup() {
    let _g = shared();
    let env = Env::new();
    let run = killed_run(&env, 3, 20);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::resume(&ctx, &spec(&[("v", "xess")], 1, 20), &run, false).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    let recs = journal(&env, &run);
    let started: Vec<(usize, bool)> = recs.iter().filter_map(|r| if let durable::Record::Started { idx, warmup, .. } = r { Some((*idx, *warmup)) } else { None }).collect();
    for i in 0..3 {
        assert_eq!(started.iter().filter(|(x, _)| *x == i).count(), 1, "slot {i} never re-run");
    }
    assert_eq!(started[3], (3, true), "the first launch after resume is a warm-up");
    assert_eq!(env.opti(), OPTI.as_bytes());
    assert!(!marker_exists(&env));
}

#[test]
fn a5_torn_last_line_and_corrupt_middle_line() {
    let _g = shared();
    let env = Env::new();
    let run = killed_run(&env, 3, 20);
    let jp = sweep_dir(&env, &run).join("journal.jsonl");
    let mut b = std::fs::read(&jp).unwrap();
    b.extend_from_slice(br#"{"started":{"idx":3,"attempt":0,"warmup":true}}"#);
    let torn = durable::parse_journal(&b, 100).unwrap();
    assert_eq!(torn.torn_started, Some((3, 0)));
    assert_eq!(torn.started(), 4, "a torn started record counts against the budget");
    mbench_testkit::put(jp.parent().unwrap(), "journal.jsonl", &b);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::resume(&ctx, &spec(&[("v", "xess")], 1, 20), &run, false).unwrap();
    assert_eq!(o.state, "COMPLETE", "{o:?}");
    let s = std::fs::read_to_string(&jp).unwrap();
    assert!(s.contains("\"idx\":3,\"attempt\":1,\"warmup\":true"), "the next attempt of slot 3 is a warm-up:\n{s}");
    // A malformed line before the last one.
    let mut lines: Vec<&str> = s.lines().collect();
    lines.insert(2, "{not json");
    assert_eq!(durable::parse_journal(lines.join("\n").as_bytes(), 100).unwrap_err().code, "SWEEP_JOURNAL_CORRUPT");
    let mut extra: Vec<String> = s.lines().map(String::from).collect();
    extra[1] = extra[1].replace("\"warmup\":true}", "\"warmup\":true,\"cmd\":\"x\"}");
    assert_eq!(durable::parse_journal(format!("{}\n", extra.join("\n")).as_bytes(), 100).unwrap_err().code, "SWEEP_JOURNAL_CORRUPT");
}

#[test]
fn a5_toolchain_spec_budget_deadline_and_output_refusals() {
    let _g = shared();
    // Toolchain: the tool script changes between run and resume.
    let env = Env::new();
    let script = mbench_testkit::put(env.runs.path(), "tool-script.ps1", b"v1");
    let mut p = env.paths("ok", &[]);
    p.tool.script = script.clone();
    let mut ctx = env.ctx(p.clone(), &NotElevated, fixture_pins(), pass());
    ctx.kill_after_launch = Some(3);
    let s = spec(&[("v", "xess")], 1, 20);
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, runner::TEST_KILLED);
    let run = marker_run(&env);
    mbench_testkit::put(env.runs.path(), "tool-script.ps1", b"v2");
    let ctx = env.ctx(p.clone(), &NotElevated, fixture_pins(), pass());
    assert_eq!(runner::resume(&ctx, &s, &run, false).unwrap_err().code, "SWEEP_TOOLCHAIN_CHANGED");
    // A changed spec.
    assert_eq!(runner::resume(&ctx, &spec(&[("v", "fsr22")], 1, 20), &run, false).unwrap_err().code, "SWEEP_SPEC_CHANGED");
    mbench_testkit::put(env.runs.path(), "tool-script.ps1", b"v1");
    // A past deadline.
    let jp = sweep_dir(&env, &run).join("journal.jsonl");
    let orig = std::fs::read_to_string(&jp).unwrap();
    let h: serde_json::Value = serde_json::from_str(orig.lines().next().unwrap()).unwrap();
    let past = orig.replacen(&format!("\"deadline_unix_ms\":{}", h["deadline_unix_ms"]), "\"deadline_unix_ms\":1", 1);
    mbench_testkit::put(jp.parent().unwrap(), "journal.jsonl", past);
    assert_eq!(runner::resume(&ctx, &s, &run, false).unwrap_err().code, "LAUNCH_BUDGET_REACHED");
    mbench_testkit::put(jp.parent().unwrap(), "journal.jsonl", &orig);
    // An existing output folder for the next launch name.
    let today = crate::date::today();
    let clash = mbench_testkit::mkdir(env.runs.path(), &format!(r"{today}\{}", crate::plan::launch_name(&run, 3, 0)));
    let o = runner::resume(&ctx, &s, &run, false).unwrap();
    assert_eq!(o.state, "STOPPED");
    assert!(o.codes.contains(&"SWEEP_OUTPUT_EXISTS"), "{o:?}");
    assert!(clash.exists());
    assert_eq!(env.opti(), OPTI.as_bytes(), "restored after the stop");
}

#[test]
fn a5_repeated_kill_and_resume_stops_at_the_budget() {
    let _g = shared();
    let env = Env::new();
    // 6 planned launches, budget 6: the extra warm-ups after each resume
    // use the budget up before the plan ends.
    let run = killed_run(&env, 3, 6);
    let s = spec(&[("v", "xess")], 1, 6);
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    ctx.kill_after_launch = Some(5);
    assert_eq!(runner::resume(&ctx, &s, &run, false).unwrap_err().code, runner::TEST_KILLED);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let o = runner::resume(&ctx, &s, &run, false).unwrap();
    assert_eq!(o.state, "STOPPED");
    assert!(o.codes.contains(&"LAUNCH_BUDGET_REACHED"), "{o:?}");
    let started = journal(&env, &run).iter().filter(|r| matches!(r, durable::Record::Started { .. })).count();
    assert_eq!(started, 6, "exactly budget.launches started launches");
    assert_eq!(runner::resume(&ctx, &s, &run, false).unwrap_err().code, "LAUNCH_BUDGET_REACHED");
    assert_eq!(env.opti(), OPTI.as_bytes());
}

#[test]
fn a5_report_reads_outputs_split_across_two_date_folders() {
    let _g = shared();
    let env = Env::new();
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let s = spec(&[("v", "xess")], 1, 20);
    let o = runner::run(&ctx, &s, false).unwrap();
    assert_eq!(o.state, "COMPLETE");
    let today = crate::date::today();
    let moved = crate::plan::launch_name(&o.run, 3, 0);
    mbench_testkit::mkdir(env.runs.path(), "2000-01-01");
    mbench_testkit::mv(&env.runs.path().join(&today).join(&moved), &env.runs.path().join("2000-01-01").join(&moved));
    let before_test_copy = mbench_testkit::snapshot(env.root.path());
    let (d, _) = runner::report(&ctx, &s, &o.run).unwrap();
    let t: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("table.json")).unwrap()).unwrap();
    assert_eq!(t["arms"][1]["launches"], 1, "the moved measured launch is still read");
    assert_eq!(t["arms"][0]["launches"], 2);
    assert_eq!(mbench_testkit::snapshot(env.root.path()), before_test_copy);
    // Two folders of one name: ambiguous.
    mbench_testkit::mkdir(env.runs.path(), &format!(r"{today}\{moved}"));
    assert_eq!(crate::measure::find_launch_dir(&ctx.paths, &moved).unwrap_err().code, "SWEEP_OUTPUT_AMBIGUOUS");
    let _ = Path::new("");
}

// ------------------------------------------------------------- V1-1F.1: PresentMon in sweeps

use super::fg_tests::{pm_spec, pm_summary};
use crate::pmcap::{self, CaptureOut, PmTiming};
use std::sync::{Arc, Mutex};

/// One recorded call of the capture seam.
#[derive(Debug, Clone)]
struct Call {
    pid: u32,
    seconds: u32,
    launch: String,
    /// Inside the call, `game_pids` of the fake root was exactly `[pid]`.
    alive_single: bool,
}

type Calls = Arc<Mutex<Vec<Call>>>;
/// Runs inside the first capture call with the launch name.
type Plant = Box<dyn Fn(&str) + Send + Sync>;

/// A capture seam that records each call; call `k` answers `script[k]`
/// (`"OK"` or absent: a fixture summary bound to the launch; `"PANIC"`:
/// panics; any other code: that code, no summary). `plant` runs inside the
/// first call (on the watcher thread, before the runner persists).
fn recording(root: PathBuf, calls: Calls, script: Vec<&'static str>, plant: Option<Plant>) -> pmcap::PmCaptureSeam<'static> {
    Box::new(move |r| {
        let alive_single = crate::spawn::game_pids(&root, &crate::spawn::game_exe_names()) == Some(vec![r.pid]);
        let k = {
            let mut c = calls.lock().unwrap();
            c.push(Call { pid: r.pid, seconds: r.seconds, launch: r.launch_id.to_string(), alive_single });
            c.len() - 1
        };
        if k == 0 {
            if let Some(p) = &plant {
                p(r.launch_id);
            }
        }
        match script.get(k).copied() {
            Some("PANIC") => panic!("test seam panic (expected)"),
            Some(code) if code != "OK" => CaptureOut { code, summary: None, series: None, diag: None },
            _ => CaptureOut { code: "OK", summary: Some(pm_summary(r.launch_id, 41.0, 82.0, 2500)), series: None, diag: None },
        }
    })
}

/// F-A7 setup (PV round 5): `FakeLarp::exe` prepared (none started), the
/// fake tool in mode `pmlive --hold-ms 3000`, the short timing seam, the
/// passing gate, a passing readiness seam and the given capture seam.
fn pm_ctx<'a>(env: &Env, capture: pmcap::PmCaptureSeam<'a>) -> Ctx<'a> {
    mbench_testkit::sweep::FakeLarp::exe(env.root.path());
    let mut ctx = env.ctx(env.paths("pmlive", &["--hold-ms".into(), "3000".into()]), &NotElevated, fixture_pins(), pass());
    ctx.pm_timing = Some(PmTiming { settle: Duration::from_secs(1), poll: Duration::from_millis(250) });
    ctx.pm_ready = Some(Box::new(|| Ok(())));
    ctx.pm_capture = Some(capture);
    ctx
}

fn measured_names(env: &Env, run: &RunId) -> Vec<String> {
    let mut v: Vec<String> = journal(env, run).iter().filter_map(|r| if let durable::Record::Started { idx, attempt, warmup: false } = r { Some(crate::plan::launch_name(run, *idx, *attempt)) } else { None }).collect();
    v.sort();
    v
}

fn table_json(o: &runner::Outcome) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(o.report_dir.as_ref().unwrap().join("table.json")).unwrap()).unwrap()
}

/// F-A5 (`f5_pm_readiness`): with `presentmon: true` a failing readiness
/// refuses `run`, `resume` and the plan's decision `PRESENTMON_UNAVAILABLE`
/// (the PM code only) with zero writes and spawns and no marker; with
/// `presentmon: false` the readiness is never called.
#[test]
fn f5_pm_readiness() {
    let _g = shared();
    for code in ["PM_STAGING_LEFTOVER", "PM_OUT_DIR_WEAK_ACL", "NEEDS_PERMISSION"] {
        let env = Env::new();
        let n = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
        let n2 = n.clone();
        ctx.pm_ready = Some(Box::new(move || {
            n2.set(n2.get() + 1);
            Err(code)
        }));
        let before = env.snapshot();
        let s = pm_spec(&[("v", "xess")], 1, 20, true);
        for e in [runner::run(&ctx, &s, false).unwrap_err(), runner::resume(&ctx, &s, &RunId::parse(RUN).unwrap(), false).unwrap_err()] {
            assert_eq!((e.code, e.detail.as_str()), ("PRESENTMON_UNAVAILABLE", code));
        }
        let plan = runner::plan(&ctx, &s).unwrap();
        assert!(plan.contains("launch decision: PRESENTMON_UNAVAILABLE\n") && plan.contains("plan only: nothing written, no process started"), "{plan}");
        assert_eq!(n.get(), 3, "run, resume and plan each ran the readiness once");
        zero(&ctx);
        assert!(!marker_exists(&env));
        assert_eq!(env.snapshot(), before);
    }
    // presentmon: false → never called (plan and a full run).
    let env = Env::new();
    let n = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let mut ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let n2 = n.clone();
    ctx.pm_ready = Some(Box::new(move || {
        n2.set(n2.get() + 1);
        Err("PM_STAGING_LEFTOVER")
    }));
    let s = pm_spec(&[("v", "xess")], 1, 20, false);
    assert!(runner::plan(&ctx, &s).unwrap().contains("launch decision: PROCEED\n"));
    assert_eq!(runner::run(&ctx, &s, false).unwrap().state, "COMPLETE");
    assert_eq!(n.get(), 0, "the readiness seam is never called without presentmon");
}

/// F-A5 (`f5_pm_dir_ready`, SR-1F-3, PV round 5): `pmcap::pm_dir_ready`
/// directly on temp `HostEnv`s; it never creates or deletes anything.
#[test]
fn f5_pm_dir_ready() {
    let host = |la: Option<PathBuf>| mbench_detect::scan::HostEnv { local_appdata: la, ..mbench_detect::sys::host_env() };
    // A `.staging-*` leftover.
    let t = mbench_testkit::temp();
    let la = mbench_testkit::mkdir(t.path(), "la");
    mbench_testkit::mkdir(&la, r"mbench\pm\.staging-x");
    mbench_testkit::put(&la, r"mbench\pm\.staging-x\capture.csv", b"x");
    let before = mbench_testkit::snapshot(&la);
    assert_eq!(pmcap::pm_dir_ready(&host(Some(la.clone()))), Err("PM_STAGING_LEFTOVER"));
    assert_eq!(mbench_testkit::snapshot(&la), before, "nothing deleted");
    // No pm dir: Ok, and nothing created.
    let t2 = mbench_testkit::temp();
    let la2 = mbench_testkit::mkdir(t2.path(), "la");
    assert_eq!(pmcap::pm_dir_ready(&host(Some(la2.clone()))), Ok(()));
    assert!(!la2.join("mbench").exists() && !la2.join(r"mbench\pm").exists(), "nothing created");
    // No %LOCALAPPDATA%.
    assert_eq!(pmcap::pm_dir_ready(&host(None)), Err("PM_OUT_DIR_MISSING"));
    // A junction at lbench\pm.
    let t3 = mbench_testkit::temp();
    let la3 = mbench_testkit::mkdir(t3.path(), "la");
    mbench_testkit::mkdir(&la3, "mbench");
    let target = mbench_testkit::temp();
    mbench_testkit::put(target.path(), "keep.txt", b"k");
    let tbefore = mbench_testkit::snapshot(target.path());
    mbench_testkit::junction(&la3.join(r"mbench\pm"), target.path());
    assert_eq!(pmcap::pm_dir_ready(&host(Some(la3))), Err("PM_OUT_DIR_WEAK_ACL"));
    assert_eq!(mbench_testkit::snapshot(target.path()), tbefore, "junction target untouched");
    // A protected pm dir owned by this user (made as `pm capture` makes it) passes.
    let pt = mbench_testkit::protected_local_temp();
    let la4 = mbench_testkit::mkdir(pt.path(), "la");
    let h4 = host(Some(la4.clone()));
    let roots = mbench_detect::guard::protected_roots(&h4, None);
    mbench_detect::out::ensure_out_dir(&la4.join(r"mbench\pm"), &roots, &h4).unwrap();
    assert_eq!(pmcap::pm_dir_ready(&h4), Ok(()));
}

/// P1-6 / d4 / a4: PresentMon accepts printable ASCII paths only. Both the
/// default pm out folder (under %LOCALAPPDATA%) and the PresentMon exe path
/// are refused up front in readiness, before any launch and before any
/// file is created; the capture-stage check stays as the last line.
#[test]
fn f5_pm_readiness_refuses_non_ascii_paths_up_front() {
    let host = |la: Option<PathBuf>| mbench_detect::scan::HostEnv { local_appdata: la, ..mbench_detect::sys::host_env() };
    let t = mbench_testkit::temp();
    let bad_la = mbench_testkit::mkdir(t.path(), "us\u{e9}r");
    let h = host(Some(bad_la.clone()));
    let before = mbench_testkit::snapshot(t.path());
    assert_eq!(pmcap::pm_dir_ready(&h), Err("PM_PATH_NOT_ASCII"));
    assert_eq!(mbench_testkit::snapshot(t.path()), before, "nothing created for a non-ASCII out dir");
    assert!(!bad_la.join("mbench").exists());
    // A pure non-ASCII path need not exist: the refusal happens before the
    // filesystem check.
    let absent = host(Some(PathBuf::from("C:\\Users\\caf\u{e9}\\AppData\\Local")));
    assert_eq!(pmcap::pm_dir_ready(&absent), Err("PM_PATH_NOT_ASCII"));
    // The PresentMon exe path is checked right after locate, before verify.
    let la_ok = mbench_testkit::mkdir(t.path(), "la-ok");
    let h2 = host(Some(la_ok));
    let non_ascii_exe = PathBuf::from("C:\\tools\\caf\u{e9}\\PresentMon-2.6.1-x64.exe");
    let env = mbench_presentmon::PmEnv { presentmon: Some(non_ascii_exe), host: h2.clone() };
    assert_eq!(pmcap::pm_readiness(&env, &h2), Err("PM_PATH_NOT_ASCII"));
    // The capture stage itself still refuses the same class (kept test).
    let cmd = mbench_presentmon::cmd::build(&mbench_presentmon::cmd::Req {
        mode: mbench_presentmon::cmd::Mode::SelfTest,
        own_pid: 9,
        csv: Path::new("C:\\caf\u{e9}\\.staging-1\\capture.csv"),
        session: &mbench_presentmon::etw::SessionName::new_mbench(9, 1),
    });
    assert_eq!(cmd.unwrap_err().code(), "PM_PATH_NOT_ASCII");
}

/// F-A7 (`f7_capture_per_measured_launch`): one capture per measured launch
/// (none for warm-ups) with the live `FakeLarp` pid, the launch name and
/// the plan's seconds; each summary at `pm\<name>\summary.json`; no game
/// left; the write counter is the no-PresentMon count plus one per persisted
/// summary; a killed-and-resumed sweep gives the same table values.
#[test]
fn f7_capture_per_measured_launch() {
    let _g = exclusive();
    // 6 launches (3 measured), each about --hold-ms plus the tool start.
    let s = pm_spec(&[("v", "xess")], 1, 20, true);
    let env = Env::new();
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let ctx = pm_ctx(&env, recording(env.root.path().to_path_buf(), calls.clone(), vec![], None));
    let o = runner::run(&ctx, &s, false).unwrap();
    assert_eq!((o.state, o.launches, o.failed), ("COMPLETE", 6, 0), "{o:?}");
    let got = calls.lock().unwrap().clone();
    let mut names: Vec<String> = got.iter().map(|c| c.launch.clone()).collect();
    names.sort();
    assert_eq!(names, measured_names(&env, &o.run), "one capture per measured launch, none for warm-ups");
    assert_eq!(got.len(), 3);
    let (_, seconds) = pmcap::capture_plan(2);
    for c in &got {
        assert!(c.alive_single && c.pid != 0, "the FakeLarp started by the tool was the one live game pid: {c:?}");
        assert_eq!(c.seconds, seconds, "the plan's seconds, not overridden");
        assert!(sweep_dir(&env, &o.run).join("pm").join(&c.launch).join("summary.json").is_file(), "{c:?}");
    }
    assert_eq!(crate::spawn::live_game_count(env.root.path(), &crate::spawn::game_exe_names()), 0, "no larp.exe from the fake root left");
    let t = table_json(&o);
    assert_eq!((t["schema"].as_str(), t["presentmon"].as_bool(), t["cap_applies_to"].as_str()), (Some("mbench-sweep-table/3"), Some(true), Some("meter_fps,rendered_fps")));
    for a in t["arms"].as_array().unwrap() {
        assert_eq!((a["mean_rendered_fps"].as_f64(), a["mean_displayed_fps"].as_f64()), (Some(41.0), Some(82.0)), "{a}");
        assert_eq!(a["display"], "41.00 rendered / 82.00 displayed (PresentMon)");
        assert_eq!((a["fg_mode"].as_str(), a["meter_basis"].as_str()), (Some("on"), Some("rendered")));
    }
    assert_eq!(env.opti(), OPTI.as_bytes());
    let writes_pm = ctx.counters.writes.get();
    // The same sweep without PresentMon (SR-1F-11 write counter).
    let env2 = Env::new();
    mbench_testkit::sweep::FakeLarp::exe(env2.root.path());
    let ctx2 = env2.ctx(env2.paths("pmlive", &["--hold-ms".into(), "3000".into()]), &NotElevated, fixture_pins(), pass());
    let o2 = runner::run(&ctx2, &pm_spec(&[("v", "xess")], 1, 20, false), false).unwrap();
    assert_eq!((o2.state, o2.launches), ("COMPLETE", 6), "{o2:?}");
    assert!(!sweep_dir(&env2, &o2.run).join("pm").exists());
    assert_eq!(writes_pm, ctx2.counters.writes.get() + 3, "one counted write per persisted pm summary");
    // Killed after 3 launches, then resumed: the same table values (the
    // evidence is re-read from disk).
    let env3 = Env::new();
    let calls3: Calls = Arc::new(Mutex::new(Vec::new()));
    let mut ctx3 = pm_ctx(&env3, recording(env3.root.path().to_path_buf(), calls3.clone(), vec![], None));
    ctx3.kill_after_launch = Some(3);
    assert_eq!(runner::run(&ctx3, &s, false).unwrap_err().code, runner::TEST_KILLED);
    let run3 = marker_run(&env3);
    let ctx3b = pm_ctx(&env3, recording(env3.root.path().to_path_buf(), calls3.clone(), vec![], None));
    let o3 = runner::resume(&ctx3b, &s, &run3, false).unwrap();
    assert_eq!(o3.state, "COMPLETE", "{o3:?}");
    let t3 = table_json(&o3);
    for k in ["arms", "comparisons", "rendered_comparisons", "a_spread_pct", "limitations", "cap_applies_to", "presentmon"] {
        assert_eq!(t[k], t3[k], "{k}");
    }
    assert_eq!(calls3.lock().unwrap().len(), 3);
}

/// F-A7: a per-launch code (`PM_PID_EXITED`) and a panicking capture each
/// fail that launch `PM_NOT_CAPTURED` (no re-panic); the launch is retried
/// under V1-1's rules and the sweep completes.
#[test]
fn f7_per_launch_retry_and_panic() {
    let _g = exclusive();
    let env = Env::new();
    let calls: Calls = Arc::new(Mutex::new(Vec::new()));
    let ctx = pm_ctx(&env, recording(env.root.path().to_path_buf(), calls.clone(), vec!["PM_PID_EXITED", "OK", "PANIC"], None));
    // 10 launches: the two failed measured launches each get a warm-up and a retry.
    let o = runner::run(&ctx, &pm_spec(&[("v", "xess")], 1, 20, true), false).unwrap();
    assert_eq!((o.state, o.failed, o.launches), ("COMPLETE", 2, 10), "{o:?}");
    assert!(o.codes.contains(&"PM_NOT_CAPTURED"), "{o:?}");
    assert_eq!(calls.lock().unwrap().len(), 5);
    let fails: Vec<Option<String>> = journal(&env, &o.run).into_iter().filter_map(|r| if let durable::Record::Finished { ok: false, code, .. } = r { Some(code) } else { None }).collect();
    assert_eq!(fails, vec![Some("PM_NOT_CAPTURED".to_string()); 2]);
    assert_eq!(env.opti(), OPTI.as_bytes());
}

/// F-A7 (`f7_machine_wide_stops`, SR-1F-10, SR-1F-4): a machine-wide code
/// on the first measured launch stops the sweep after exactly one capture
/// call with `PRESENTMON_UNAVAILABLE` (the code only), restores, and spawns
/// no further launch; an invented code is machine-wide too (fail closed).
#[test]
fn f7_machine_wide_stops() {
    let _g = exclusive();
    for code in ["PM_STAGING_UNEXPECTED", "NEEDS_PERMISSION", "PM_SOMETHING_NEW"] {
        let env = Env::new();
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let ctx = pm_ctx(&env, recording(env.root.path().to_path_buf(), calls.clone(), vec![code], None));
        let o = runner::run(&ctx, &pm_spec(&[("v", "xess")], 1, 20, true), false).unwrap();
        assert_eq!(o.state, "STOPPED", "{code}: {o:?}");
        assert!(o.codes.contains(&"PRESENTMON_UNAVAILABLE"), "{code}: {o:?}");
        assert!(o.notes.iter().any(|n| n == &format!("PRESENTMON_UNAVAILABLE: {code}")), "{code}: {o:?}");
        assert_eq!(calls.lock().unwrap().len(), 1, "{code}");
        assert_eq!(ctx.counters.spawns.get(), 2, "{code}: the warm-up and the one measured launch");
        assert_eq!(env.opti(), OPTI.as_bytes(), "{code}: restored");
        assert!(!marker_exists(&env), "{code}");
    }
}

/// The sweep folder of the only sweep under `runs` (inside a seam call).
fn only_sweep_dir(runs: &Path) -> PathBuf {
    mbench_testkit::walk(runs).into_iter().find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("sweep-"))).expect("a sweep folder")
}

/// F-A10 (`f10_pm_junction_refused`, SR-1F-9): a junction pre-planted at
/// `<sweep dir>\pm` → `SWEEP_PATH_REFUSED`, stop with restore, the junction
/// target still empty; a plain `pm\<name>` → `SWEEP_OUTPUT_EXISTS`, nothing
/// replaced; a junction at `pm\<name>` → `SWEEP_OUTPUT_EXISTS`, target empty.
#[test]
fn f10_pm_junction_refused() {
    let _g = exclusive();
    for case in 0..3 {
        let env = Env::new();
        let target = mbench_testkit::temp();
        let (runs, tgt) = (env.runs.path().to_path_buf(), target.path().to_path_buf());
        let plant: Plant = Box::new(move |name| {
            let sd = only_sweep_dir(&runs);
            match case {
                0 => mbench_testkit::junction(&sd.join("pm"), &tgt),
                1 => {
                    mbench_testkit::mkdir(&sd, &format!(r"pm\{name}"));
                }
                _ => {
                    mbench_testkit::mkdir(&sd, "pm");
                    mbench_testkit::junction(&sd.join("pm").join(name), &tgt);
                }
            }
        });
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let ctx = pm_ctx(&env, recording(env.root.path().to_path_buf(), calls.clone(), vec![], Some(plant)));
        let o = runner::run(&ctx, &pm_spec(&[("v", "xess")], 1, 20, true), false).unwrap();
        let want = if case == 0 { "SWEEP_PATH_REFUSED" } else { "SWEEP_OUTPUT_EXISTS" };
        assert_eq!(o.state, "STOPPED", "case {case}: {o:?}");
        assert!(o.codes.contains(&want), "case {case}: {o:?}");
        assert_eq!(calls.lock().unwrap().len(), 1, "case {case}");
        assert!(mbench_testkit::walk(target.path()).is_empty(), "case {case}: nothing written outside the sweep folder");
        if case == 1 {
            let name = calls.lock().unwrap()[0].launch.clone();
            assert!(mbench_testkit::walk(&sweep_dir(&env, &o.run).join("pm").join(name)).is_empty(), "nothing replaced");
        }
        assert_eq!(env.opti(), OPTI.as_bytes(), "case {case}: restored");
        assert!(!marker_exists(&env), "case {case}");
    }
}

/// F-A10: a host needle in a capture summary's launch id is refused
/// (`SWEEP_PRIVACY`) before any `pm\` write; the sweep stops with restore.
#[test]
fn f10_needle_refused_before_pm_write() {
    let _g = exclusive();
    let env = Env::new();
    let root = env.root.path().to_path_buf();
    let seam: pmcap::PmCaptureSeam<'static> = Box::new(move |r| {
        let _ = (&root, r.pid);
        CaptureOut { code: "OK", summary: Some(pm_summary("zedneedleuser", 41.0, 82.0, 2500)), series: None, diag: None }
    });
    let mut ctx = pm_ctx(&env, seam);
    ctx.needles.add(mbench_core::privacy::NeedleKind::Username, "zedneedleuser");
    let o = runner::run(&ctx, &pm_spec(&[("v", "xess")], 1, 20, true), false).unwrap();
    assert_eq!(o.state, "STOPPED", "{o:?}");
    assert!(o.codes.contains(&"SWEEP_PRIVACY"), "{o:?}");
    assert!(!sweep_dir(&env, &o.run).join("pm").exists(), "no pm folder written");
    for p in mbench_testkit::walk(env.runs.path()) {
        if p.is_file() {
            assert!(!String::from_utf8_lossy(&std::fs::read(&p).unwrap()).contains("zedneedleuser"), "{}", p.display());
        }
    }
    assert_eq!(env.opti(), OPTI.as_bytes());
}

/// F4: `sweep run` on a copy without a save (or with an interrupted save
/// import beside its saves folder) is refused with COPY_NO_SAVE before any
/// launch or write, like a pack run; with the save back it gets past it.
#[test]
fn f4_a_copy_without_a_save_is_refused_before_launch() {
    let _g = shared();
    let env = Env::new();
    let save = env.root.path().join(r"data\7952987A\saves\0009\slot");
    mbench_testkit::rmfile(&save);
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let before = env.snapshot();
    let s = spec(&[("v", "xess")], 1, 20);
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, crate::codes::COPY_NO_SAVE);
    assert_eq!(ctx.counters.spawns.get(), 0, "nothing launched");
    assert_eq!(env.snapshot(), before, "nothing written");
    // C: a stage folder next to a copy with no save is tidied first; still no save: refused.
    let left = mbench_testkit::mkdir(env.root.path(), r"data\7952987A\saves.mbench-import-0123456789abcdef0123456789abcdef");
    assert_eq!(runner::run(&ctx, &s, false).unwrap_err().code, crate::codes::COPY_NO_SAVE);
    assert!(!left.exists(), "C: the same tidy as a pack run ran first");
    assert_eq!(ctx.counters.spawns.get(), 0, "nothing launched");
    // C: with the save there, a set-aside folder that holds files is kept and the sweep runs.
    mbench_testkit::put(env.root.path(), r"data\7952987A\saves\0009\slot", "a save");
    let aside = env.root.path().join(r"data\7952987A\saves.mbench-empty-0123456789abcdef0123456789abcdef");
    mbench_testkit::put(&aside, r"0009\old.sav", "old");
    mbench_testkit::put(&aside, crate::saveguard::ASIDE_MARKER, crate::saveguard::aside_marker_text(env.root.path()));
    let r = runner::run(&ctx, &s, false);
    assert!(r.as_ref().err().is_none_or(|e| e.code != crate::codes::COPY_NO_SAVE), "past the save check: {:?}", r.as_ref().err());
    assert_eq!(std::fs::read(aside.join(r"0009\old.sav")).unwrap(), b"old", "kept, never deleted");
    if let Ok(o) = &r {
        assert!(o.notes.iter().any(|n| n.starts_with("save import: ") && n.contains("holds files")), "{:?}", o.notes);
    }
    mbench_testkit::rmfile(&aside.join(r"0009\old.sav"));
    mbench_testkit::rmfile(&aside.join(crate::saveguard::ASIDE_MARKER));
    mbench_testkit::rmdir(&aside.join("0009"));
    mbench_testkit::rmdir(&aside);
    let r = runner::run(&ctx, &s, false);
    assert!(r.as_ref().err().is_none_or(|e| e.code != crate::codes::COPY_NO_SAVE), "past the save check: {:?}", r.err());
}

/// smallfix item 11: what `sweep report` prints (the report line and the recovery
/// decision, with and without a marker) and the runner-cache warnings of the launch
/// tool pass the privacy self-test: no user name, no profile or data folder, no
/// absolute path. The old absolute report line would have failed it.
#[test]
fn c11_sweep_report_text_and_runner_cache_warning_pass_the_privacy_self_test() {
    let _g = shared();
    let env = Env::new();
    let mut needles = Needles::base();
    needles.add(mbench_core::privacy::NeedleKind::LocalAppData, &env.runs.path().display().to_string());
    needles.add(mbench_core::privacy::NeedleKind::Username, "smallfixuser");
    let ctx = env.ctx(env.paths("ok", &[]), &NotElevated, fixture_pins(), pass());
    let s = spec(&[("v", "xess")], 1, 20);
    let o = runner::run(&ctx, &s, false).unwrap();
    let (d, rec) = runner::report(&ctx, &s, &o.run).unwrap();
    assert!(!needles.self_test(format!("report: {}\n", d.display()).as_bytes()).is_empty(), "the needle catches the old absolute line");
    let mut texts = vec![crate::report::cli_text(&d, &rec)];
    let killed = killed_run(&env, 3, 6);
    let _ = killed;
    let marker = runner::recovery_decision(&ctx);
    assert!(marker.contains("marker of run"), "{marker}");
    texts.push(crate::report::cli_text(&d, &marker));
    let ps = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/run-test.ps1")).unwrap();
    let at = ps.find("function Get-RunnerCacheAclWarning").unwrap();
    let acl = &ps[at..at + ps[at..].find("\n}").unwrap()];
    let warn = acl.split("return '").nth(1).and_then(|r| r.split('\'').next()).unwrap().to_string();
    assert!(warn.contains("move the runner") && !warn.contains("writable by other users"), "the warning says what to do: {warn}");
    texts.push(format!("warning: {warn}\n"));
    texts.push("warning: the runner cache folder permissions could not be read\n".to_string());
    for t in &texts {
        assert!(needles.self_test(t.as_bytes()).is_empty(), "privacy hit in {t:?}");
        assert!(!t.contains(":\\") && !t.contains(":/") && !t.contains("\\\\"), "absolute path in {t:?}");
    }
    assert!(texts[0].starts_with("report: sweep-") && texts[0].contains("\\report-") && texts[0].lines().next().unwrap().ends_with(" in the runs folder"), "{}", texts[0]);
}
