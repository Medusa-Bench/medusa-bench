// SPDX-License-Identifier: GPL-3.0-or-later
//! T5 session mode: several packs chained into one Director plan (one game
//! launch). Pure and in-memory: [`chain`] joins already compiled packs and
//! [`slice_director_log`] / [`slice_windows_json`] cut one pack's part back out
//! of the launch's logs, so every part keeps its own pack hash (the comparability
//! key), its own scene numbers and its own validity.
//!
//! What can chain (see `docs/SESSION-MODE.md`): packs compiled under the same probe
//! step and preset, none of them carrying the plan's fx or combat-spawn scene
//! except the LAST one (the Director only allows those in the highest scene).
//! Under `vs-combat` (paths + one last combat scene) that is e.g. camera-path
//! packs followed by `v02-combat`.
//! OL1 (ONE LAUNCH): under `vs-full` (the union of `v01`, `vs-drive` and
//! `vs-combat`) a drive pack may sit before the last pack: `v02`, then
//! `v02-drive`, then `v02-combat` in one launch. OL2: up to [`MAX_SEATED`]
//! drive packs (each with its one seated-vehicle scene and that scene's one
//! vehicle spawn) may share a launch, e.g. `v02`, three drives, then
//! `v02-explosions`. The Director then resets after every seated scene that is
//! not the plan's last (the seated scene's own teardown: stop, unseat, vehicle
//! delete, wanted/density/world restores; then the next scene's `SCENE <s>
//! RESET`, its clock and weather pin and a player z-speed settle before its
//! window). The plan file is capped at 128 KiB (1091 records) and 64 scenes.

use crate::error::{err, Code, PackErr};
use crate::pack::{Compiled, SceneSummary};
use crate::manifest::Manifest;
use crate::plan::{max_records, MAX_SCENE};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Most packs in one session.
pub const MAX_PARTS: usize = 8;
/// OL2: most drive parts (seated-vehicle scenes) in one session: the plan's
/// seat-record cap ([`crate::plan::MAX_SEATS`], the Director's `LB_PLAN_MAX_SEATS`).
pub const MAX_SEATED: usize = crate::plan::MAX_SEATS;

/// Where one pack sits in the chained plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartSpan {
    pub pack_id: String,
    pub pack_sha256: [u8; 32],
    pub first_scene: u16,
    pub scenes: u16,
    /// Pack-local positions (0-based inside this part).
    pub unscored: Vec<u32>,
    pub stress: Vec<u32>,
    pub routes: Vec<[u8; 32]>,
}

/// The chained plan and where each pack went.
#[derive(Debug, Clone, PartialEq)]
pub struct Chained {
    pub compiled: Compiled,
    pub parts: Vec<PartSpan>,
    /// OL1/OL2: the chained scenes the Director starts with a reset (`SCENE <s>
    /// RESET`): the scene right after the seated-vehicle scene of every drive
    /// part that is not last, in order. Empty for every chain without such a part.
    pub resets: Vec<u16>,
}

/// The part's action records of one action.
fn actions<'a>(p: &'a Compiled, m: &'a Manifest, action: &'a str) -> impl Iterator<Item = &'a crate::plan::Record> + 'a {
    p.records.iter().filter(move |r| r.kind == crate::plan::KIND_ACTION && m.exec(r.index as usize).is_some_and(|e| e.action == action))
}

/// OL1: the scene of a part's seat record (the seated-vehicle scene), if any.
fn seat_scene(p: &Compiled, m: &Manifest) -> Option<u16> {
    actions(p, m, "seat_vehicle").next().map(|r| r.scene)
}

fn refuse<T>(detail: impl Into<String>) -> Result<T, PackErr> {
    err(Code::SessionChain, detail)
}

/// Join compiled packs into one plan. Refused (`SESSION_CHAIN`, the caller then
/// falls back to one launch per pack) when the packs cannot share a launch.
pub fn chain(parts: Vec<Compiled>, m: &Manifest) -> Result<Chained, PackErr> {
    if parts.len() < 2 || parts.len() > MAX_PARTS {
        return refuse(format!("a session chains 2..={MAX_PARTS} packs"));
    }
    let first = &parts[0];
    let last = parts.len() - 1;
    for (i, p) in parts.iter().enumerate() {
        if parts[..i].iter().any(|q| q.pack_id == p.pack_id) {
            return refuse(format!("pack {} appears twice", p.pack_id));
        }
        if p.probe_step != first.probe_step || p.probe_enabled != first.probe_enabled {
            return refuse(format!("{} needs a different probe step than {}; run it in its own launch", p.pack_id, first.pack_id));
        }
        if p.preset != first.preset {
            return refuse(format!("{} needs a different preset than {}; run it in its own launch", p.pack_id, first.pack_id));
        }
        // OL1/OL2: a drive part may sit before the last part: exactly one seat
        // record, exactly one vehicle spawn, both in the seated scene, no fx. The
        // Director resets after its seated scene.
        let seats = actions(p, m, "seat_vehicle").count();
        let seat = seat_scene(p, m);
        let seated_only = seats == 1 && p.fx_scene.is_none() && p.spawn_scene == seat && actions(p, m, "spawn_vehicle").count() == 1 && actions(p, m, "spawn_vehicle").all(|r| Some(r.scene) == seat);
        if seats > 1 {
            return refuse(format!("{} has more than one seated-vehicle scene; run it in its own launch", p.pack_id));
        }
        if i != last && (p.fx_scene.is_some() || ((p.spawn_scene.is_some() || seats > 0) && !seated_only)) {
            return refuse(format!("{} has an fx or vehicle-spawn scene, which must be the plan's last scene; put it last or run it in its own launch", p.pack_id));
        }
    }
    let seated: Vec<&Compiled> = parts.iter().filter(|p| seat_scene(p, m).is_some()).collect();
    if seated.len() > MAX_SEATED {
        return refuse(format!("{} drive parts exceed the {MAX_SEATED} seated-vehicle scenes a launch allows; run them in separate launches", seated.len()));
    }
    let total: usize = parts.iter().map(|p| p.scenes.len()).sum();
    if total > MAX_SCENE as usize {
        return refuse(format!("{total} scenes exceed the plan limit of {MAX_SCENE}"));
    }
    let n_records: usize = parts.iter().map(|p| p.records.len()).sum();
    if n_records > max_records(m) {
        return refuse(format!("{n_records} records exceed the {} a plan file holds (128 KiB); run these packs in separate launches", max_records(m)));
    }
    let mut records = Vec::new();
    let mut scenes: Vec<SceneSummary> = Vec::new();
    let mut spans = Vec::new();
    let (mut max_run_ms, mut worst_run_ms) = (0u64, 0u64);
    let mut h = Sha256::new();
    h.update(b"mbench-session/1\0");
    let mut ids = Vec::new();
    let mut resets = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let off = scenes.len() as u16;
        // OL1/OL2: the scene after the seated scene of every part that is not last.
        if i != last {
            if let Some(s) = seat_scene(p, m) {
                resets.push(off + s + 1);
            }
        }
        let n = p.scenes.len() as u16;
        for r in &p.records {
            let mut r = r.clone();
            r.scene += off;
            records.push(r);
        }
        for s in &p.scenes {
            let mut s = s.clone();
            s.position += off as usize;
            scenes.push(s);
        }
        let local = |f: &dyn Fn(&SceneSummary) -> bool| -> Vec<u32> { p.scenes.iter().filter(|s| f(s)).map(|s| s.position as u32).collect() };
        spans.push(PartSpan {
            pack_id: p.pack_id.clone(),
            pack_sha256: p.pack_sha256,
            first_scene: off,
            scenes: n,
            unscored: local(&|s| s.unscored),
            stress: local(&|s| s.class == "stress"),
            routes: p.scenes.iter().filter_map(|s| s.route_sha256).collect(),
        });
        max_run_ms += p.max_run_ms;
        worst_run_ms += p.worst_run_ms;
        h.update(p.pack_sha256);
        ids.push(p.pack_id.clone());
    }
    let tail = &parts[last];
    let off_last = spans[last].first_scene;
    let compiled = Compiled {
        pack_id: ids.join("+"),
        preset: first.preset.clone(),
        version: "session".into(),
        pack_sha256: h.finalize().into(),
        probe_enabled: first.probe_enabled,
        probe_step: first.probe_step,
        records,
        scenes,
        max_run_ms,
        worst_run_ms,
        fx_scene: tail.fx_scene.map(|s| s + off_last),
        spawn_scene: tail.spawn_scene.map(|s| s + off_last),
    };
    Ok(Chained { compiled, parts: spans, resets })
}

/// Director log events whose first argument is not a scene number.
const NO_SCENE: [&str; 8] = ["START", "ARMED", "GO", "END", "HEARTBEAT", "GAP", "DORMANT", "REFUSE"];

/// One part's director log: the lines of scenes `first..first+n`, renumbered
/// from 0; run-level lines kept; `ARMED scenes=` set to `n`. A launch that
/// ended early still gives a complete log to a part whose last scene finished
/// (`END` appended at that scene's `DONE` time).
pub fn slice_director_log(text: &str, first: u16, n: u16) -> String {
    let (lo, hi) = (u32::from(first), u32::from(first) + u32::from(n));
    let mut out = String::new();
    let (mut had_end, mut done_t) = (false, None::<String>);
    for (i, raw) in text.split('\n').enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if i == 0 {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut it = line.splitn(3, ' ');
        let (t, ev, rest) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next());
        if ev == "END" {
            had_end = true;
        }
        if NO_SCENE.contains(&ev) || line == "LOG_CAP" {
            if ev == "ARMED" {
                let fixed: Vec<String> = line.split(' ').map(|w| if w.starts_with("scenes=") { format!("scenes={n}") } else { w.to_string() }).collect();
                out.push_str(&fixed.join(" "));
            } else {
                out.push_str(line);
            }
            out.push('\n');
            continue;
        }
        let rest = rest.unwrap_or("");
        let (sc, tail) = match rest.split_once(' ') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let Ok(s) = sc.parse::<u32>() else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        if s < lo || s >= hi {
            continue;
        }
        if ev == "SCENE" && tail == Some("DONE") && s == hi - 1 {
            done_t = Some(t.to_string());
        }
        out.push_str(&format!("{t} {ev} {}", s - lo));
        if let Some(tl) = tail {
            out.push(' ');
            out.push_str(tl);
        }
        out.push('\n');
    }
    if !had_end {
        if let Some(t) = done_t {
            out.push_str(&format!("{t} END\n"));
        }
    }
    out
}

/// `display.json` / `pm-windows.json`: keep the `windows` entries of scenes
/// `first..first+n`, renumbered from 0. `None` when the text is not such a document.
pub fn slice_windows_json(text: &str, first: u16, n: u16) -> Option<String> {
    let mut v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let (lo, hi) = (u64::from(first), u64::from(first) + u64::from(n));
    let arr = v.get_mut("windows")?.as_array_mut()?;
    arr.retain_mut(|w| match w.get("scene").and_then(Value::as_u64) {
        Some(s) if s >= lo && s < hi => {
            w["scene"] = Value::from(s - lo);
            true
        }
        _ => false,
    });
    Some(serde_json::to_string_pretty(&v).ok()? + "\n")
}
