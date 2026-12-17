// SPDX-License-Identifier: GPL-3.0-or-later
//! mbench-sweep unit tests, compiled into the library under `cfg(test)`
//! (`#[path]` from `src/lib.rs`), so they reach the test-only path set,
//! the injection seam and the fixture pins. Every file they create lives
//! under a `mbench_testkit` temp dir (fake package tree, fake runs folder);
//! nothing here reads or writes the real test copy.

mod apply_tests;
mod fg_tests;
mod gate_tests;
mod host_idle_tests;
mod ini_tests;
mod measure_tests;
mod optipreset_tests;
mod overhead_tests;
mod run_tests;
mod saveguard_tests;
mod saveimport_tests;
mod spawn_tests;
mod spec_tests;

use crate::paths::Paths;
use crate::pins::Pins;
use crate::runner::Ctx;
use crate::spawn::Principal;
use mbench_core::privacy::Needles;
use mbench_testkit::TempDir;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub const OPTI: &str = include_str!("../fixtures/pkg/bin/OptiScaler.ini.fixture");
pub const SETTINGS: &str = include_str!("../fixtures/pkg/data/7952987A/settings.ini.fixture");
pub const FIXTURE_PINS: &str = include_str!("../fixtures/pins/config-baseline.fixture.json");
pub const RUN: &str = "0123456789abcdef0123456789abcdef";

pub struct NotElevated;
impl Principal for NotElevated {
    fn elevated(&self) -> Option<bool> {
        Some(false)
    }
}

/// A plain fake gate (the shape of `mbench_testkit::sweep::passing_arm_gate`).
pub type FakeGate = fn() -> Result<(), &'static str>;

pub fn fixture_pins() -> Pins {
    Pins::parse(FIXTURE_PINS).unwrap()
}

/// A fixture "unpinned" config-baseline (the shape V1-1 shipped before the
/// user-confirmed capture): zero entries. Independent of the production
/// (embedded) pins, so the unpinned refusal stays proven after a capture.
pub const EMPTY_PINS_FIXTURE: &str = r#"{
  "schema": "lbench-sweep-pins/1",
  "source": "test fixture: unpinned config baseline (zero entries)",
  "entries": []
}"#;

pub fn empty_pins() -> Pins {
    let p = Pins::parse(EMPTY_PINS_FIXTURE).unwrap();
    assert!(p.entries.is_empty(), "the fixture is the unpinned state");
    p
}

/// A fixture that pins only allowlist index 1 (settings.ini, the fixture
/// file's masked hash): index 0 (OptiScaler.ini) stays unpinned.
pub fn idx1_only_pins() -> Pins {
    let mut p = fixture_pins();
    p.entries.retain(|e| e.idx == 1);
    assert_eq!(p.entries.len(), 1);
    p
}

/// A testkit tree snapshot.
pub type Snap = Vec<(std::path::PathBuf, Option<Vec<u8>>, bool)>;

/// A fake package tree and a fake runs folder.
pub struct Env {
    pub root: TempDir,
    pub runs: TempDir,
    pub mutex: String,
}

static N: AtomicUsize = AtomicUsize::new(0);

/// The live-game check is fail closed (an unreadable `larp.exe` image
/// counts as live), so a fake `larp.exe` exiting in a parallel test could
/// stop a sweep. Sweep runs hold this for reading; tests that start a fake
/// `larp.exe` hold it for writing.
pub static LARP_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

pub fn shared() -> std::sync::RwLockReadGuard<'static, ()> {
    LARP_LOCK.read().unwrap_or_else(|e| e.into_inner())
}

pub fn exclusive() -> std::sync::RwLockWriteGuard<'static, ()> {
    LARP_LOCK.write().unwrap_or_else(|e| e.into_inner())
}

impl Env {
    pub fn new() -> Env {
        let root = mbench_testkit::temp();
        mbench_testkit::put(root.path(), r"bin\OptiScaler.ini", OPTI);
        mbench_testkit::put(root.path(), r"data\7952987A\settings.ini", SETTINGS);
        // F4: a started copy holds a save (the sweep preflight refuses a copy without one).
        mbench_testkit::put(root.path(), r"data\7952987A\saves\0009\slot", "a save");
        let runs = mbench_testkit::temp();
        let mutex = format!(r"Local\lbench-sweep-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        Env { root, runs, mutex }
    }

    /// The test path set with the fake tool in `mode` (+ extra fixed args).
    pub fn paths(&self, mode: &str, extra: &[String]) -> Paths {
        let mut args = vec!["--root".to_string(), self.root.path().display().to_string(), "--runs".into(), self.runs.path().display().to_string(), "--mode".into(), mode.into()];
        args.extend(extra.iter().cloned());
        let mut p = Paths::for_test(self.root.path(), self.runs.path(), &mbench_testkit::sweep::fake_tool(), args, &self.mutex);
        p.minute = Duration::from_secs(8);
        p
    }

    /// The test context. `gate` is a plain fake gate (the testkit's
    /// passing gate shape), wrapped into the seam; the V1-P whole-file
    /// `OptiScaler.ini` pin is the fixture file's hash (SECV1G-2).
    pub fn ctx<'a>(&self, paths: Paths, principal: &'a dyn Principal, pins: Pins, gate: Option<FakeGate>) -> Ctx<'a> {
        let seam = gate.map(|g| -> crate::armgate::ArmGateSeam<'a> { Box::new(move || g().map_err(|w| crate::Refusal::new(crate::codes::ARM_GATE_REFUSED, w))) });
        let mut c = Ctx::for_test(paths, crate::table::production(), pins, principal, Needles::base(), seam);
        c.vp_optiscaler_ini = Some(crate::hex(&crate::sha256(OPTI.as_bytes())));
        c
    }

    /// Everything under the fake root and the fake runs folder.
    pub fn snapshot(&self) -> (Snap, Snap) {
        (mbench_testkit::snapshot(self.root.path()), mbench_testkit::snapshot(self.runs.path()))
    }

    pub fn opti(&self) -> Vec<u8> {
        std::fs::read(self.root.path().join(r"bin\OptiScaler.ini")).unwrap()
    }
}

/// A spec with OptiScaler `Dx12Upscaler` variants.
pub fn spec(variants: &[(&str, &str)], repeats: u32, launches: u32) -> Vec<u8> {
    let vs: Vec<serde_json::Value> = variants.iter().map(|(id, v)| serde_json::json!({ "id": id, "edits": [ { "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": v } ] })).collect();
    serde_json::to_vec(&serde_json::json!({
        "schema": "mbench-sweep/1",
        "baseline": { "id": "a", "edits": [] },
        "variants": vs,
        "repeats": repeats,
        "window_minutes": 1,
        "presentmon": false,
        "frame_cap": 60,
        "budget": { "launches": launches, "wall_minutes": 600 },
        "stop": { "variant_consecutive_failures": 2, "total_failures": 3, "disk_free_floor_mb": 1024 },
        "timeouts": { "launch_minutes": 1, "world_minutes": 1 }
    }))
    .unwrap()
}

/// A spec with one raw edit object in a variant (for refusal probes).
pub fn spec_with_edit(edit: serde_json::Value) -> Vec<u8> {
    let mut v: serde_json::Value = serde_json::from_slice(&spec(&[("v", "xess")], 1, 10)).unwrap();
    v["variants"][0]["edits"] = serde_json::json!([edit]);
    serde_json::to_vec(&v).unwrap()
}

/// Write a valid marker for `run` with the fixture pre-edit hash.
pub fn plant_marker(env: &Env, written: &[&[u8]]) {
    let m = serde_json::json!({
        "schema": "lbench-sweep-marker/1",
        "run_id": RUN,
        "date": "2026-12-11",
        "files": [ { "idx": 0, "pre_edit_sha256": crate::hex(&crate::sha256(OPTI.as_bytes())), "written_sha256": written.iter().map(|b| crate::hex(&crate::sha256(b))).collect::<Vec<_>>() } ]
    });
    mbench_testkit::put(env.runs.path(), "sweep-armed.json", serde_json::to_vec_pretty(&m).unwrap());
    mbench_testkit::put(env.runs.path(), &format!(r"2026-12-11\sweep-{RUN}\backup\file-0"), OPTI);
}

pub fn opti_with(v: &str) -> Vec<u8> {
    OPTI.replace("Dx12Upscaler = fsr31", &format!("Dx12Upscaler = {v}")).into_bytes()
}

/// V1-2a: an overhead spec (`grade` smoke|certificate, `bound` gpu|cpu):
/// baseline `a-plain` (overhead_arm plain), one variant `b-hooked`
/// (overhead_arm hooked_dormant), both with the same settings edit
/// `[picture] upscaler = fsr`; window 2, frame cap 60, launch_minutes =
/// world + window + 15 (O8), a budget of 60 launches.
pub fn overhead_spec_value(grade: &str, bound: &str, repeats: u32) -> serde_json::Value {
    let set = serde_json::json!({ "kind": "larp_settings_ini", "section": "picture", "key": "upscaler", "value": "fsr" });
    serde_json::json!({
        "schema": "mbench-sweep/1",
        "baseline": { "id": "a-plain", "edits": [ { "kind": "overhead_arm", "value": "plain" }, set.clone() ] },
        "variants": [ { "id": "b-hooked", "edits": [ { "kind": "overhead_arm", "value": "hooked_dormant" }, set ] } ],
        "repeats": repeats,
        "window_minutes": 2,
        "presentmon": false,
        "frame_cap": 60,
        "budget": { "launches": 60, "wall_minutes": 2880 },
        "stop": { "variant_consecutive_failures": 2, "total_failures": 3, "disk_free_floor_mb": 1024 },
        "timeouts": { "launch_minutes": 18, "world_minutes": 1 },
        "overhead": { "bound": bound, "grade": grade }
    })
}

/// V1-2a: [`overhead_spec_value`] as bytes.
pub fn overhead_spec(grade: &str, bound: &str, repeats: u32) -> Vec<u8> {
    serde_json::to_vec(&overhead_spec_value(grade, bound, repeats)).unwrap()
}
