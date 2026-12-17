// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-5a build acceptance B1-B8: the Quick and Standard pack data compile
//! under test-promoted proofs, are refused by the real ones while any
//! placeholder remains, keep the E8 budgets and the static E6 proxies, agree
//! with each other, and feed a coordinate-free card. No coordinate literal
//! lives here: placeholder numbers are read from the pack files at test time.

use mbench_pack::card;
use mbench_pack::fsio::{load_dir, PackFiles};
use mbench_pack::manifest::{self, Budget, Manifest, Proof};
use mbench_pack::pack::{compile, Compiled, ProbeMode};
use mbench_pack::plan::{self, EncodeParams, Record};
use mbench_pack::vocab::{self, Vocab};
use mbench_pack::Code;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MARKER: &str = "# PLACEHOLDER (V1-5a): synthetic numbers, not game locations. V1-5b replaces this file.";

const QUICK_ORDER: [&str; 4] = ["base-01", "city-01", "fx-01", "base-01"];
// MO-4: the placeholder fx scenes lost their legacy explosion events (moved to
// the scene fx block of a final fx scene) and are detectors until re-authored.
const QUICK_CLASS: [&str; 4] = ["gate", "controlled", "detector", "gate"];
const STD_ORDER: [&str; 11] = ["base-01", "fx-01-first", "city-01", "city-03", "wat-01", "fol-01", "fx-01", "ngt-01", "str-02", "base-02", "base-01"];
const STD_CLASS: [&str; 11] = ["gate", "detector", "controlled", "detector", "gate", "gate", "detector", "controlled", "flight", "gate", "gate"];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn pack_dir(name: &str) -> PathBuf {
    workspace().join("packs").join(name)
}

fn load(name: &str) -> PackFiles {
    load_dir(&pack_dir(name)).unwrap()
}

/// The same text promotion as `tests/compile.rs::test_manifest` (natives only).
fn promoted_manifest() -> Manifest {
    let t = manifest::MANIFEST_TOML;
    let cut = t.find("[[buffer]]").unwrap();
    let (natives, rest) = t.split_at(cut);
    let promoted = natives.replace("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"synthetic test promotion (tests only)\"");
    Manifest::parse(&format!("{promoted}{rest}")).unwrap()
}

/// `per_frame_tick` promoted to `in_game`, as `a2_c2lite_needs_per_frame_tick_in_game`.
fn promoted_vocab() -> Vocab {
    let caps = vocab::CAPS_TOML.replace("name = \"per_frame_tick\"\nstatus = \"static\"", "name = \"per_frame_tick\"\nstatus = \"in_game\"");
    Vocab::parse(vocab::TAGS_TOML, &caps, vocab::DENYLIST_TXT).unwrap()
}

/// V1-8 (SECMO-10): the V1-5a placeholder `c2lite` paths predate the motion
/// time base (their keys end within the window, the new rule needs the last
/// key at or after the Director's settle + window, 120 s). For the B checks
/// (order, classes, budgets, proofs, card), which do not depend on key times,
/// each path's key times are stretched in memory so its last key is at 125 s.
/// The committed Quick/Standard files are unchanged;
/// `v1_8_unstretched_placeholder_paths_are_refused` pins the refusal.
fn stretched(files: &PackFiles) -> PackFiles {
    let mut o = files.clone();
    for (name, bytes) in files.files.iter().filter(|(n, _)| n.starts_with("paths/")) {
        let t = String::from_utf8(bytes.clone()).unwrap();
        let ts: Vec<f64> = t.lines().filter_map(|l| l.strip_prefix("t_s = ")).map(|v| v.parse().unwrap()).collect();
        let last = ts.iter().copied().fold(0.0f64, f64::max);
        if last <= 0.0 {
            continue;
        }
        let s: String = t.lines().map(|l| match l.strip_prefix("t_s = ") { Some(v) => format!("t_s = {:.3}\n", v.parse::<f64>().unwrap() * 125.0 / last), None => format!("{l}\n") }).collect();
        o.files.insert(name.clone(), s.into_bytes());
    }
    o
}

fn build(files: &PackFiles) -> Result<Compiled, mbench_pack::PackErr> {
    compile(&stretched(files), &promoted_manifest(), &promoted_vocab(), &ProbeMode::Off)
}

/// V1-8: unstretched, the placeholder c2lite paths are refused under the
/// promoted proofs (TIMING: the path does not cover settle + window); with
/// the real proofs and vocabulary they are still refused as before (B2).
#[test]
fn v1_8_unstretched_placeholder_paths_are_refused() {
    for name in ["quick", "standard"] {
        let e = compile(&load(name), &promoted_manifest(), &promoted_vocab(), &ProbeMode::Off).unwrap_err();
        assert_eq!(e.code, Code::Timing, "{name}: {e}");
        assert!(build(&load(name)).is_ok(), "{name}");
    }
}

fn compiled(name: &str) -> Compiled {
    build(&load(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn text(f: &PackFiles, name: &str) -> String {
    String::from_utf8(f.files.get(name).unwrap_or_else(|| panic!("{name} missing")).clone()).unwrap()
}

fn table(s: &str) -> toml::Table {
    toml::from_str(s).unwrap()
}

fn scenes_of(pack_toml: &str) -> BTreeMap<String, toml::Table> {
    let t = table(pack_toml);
    t["scene"].as_array().unwrap().iter().map(|s| (s["id"].as_str().unwrap().to_string(), s.as_table().unwrap().clone())).collect()
}

// ------------------------------------------------------------------ B1

#[test]
fn v1_5a_b1_packs_compile_under_promoted_proofs() {
    for (name, order, class) in [("quick", &QUICK_ORDER[..], &QUICK_CLASS[..]), ("standard", &STD_ORDER[..], &STD_CLASS[..])] {
        let c = compiled(name);
        assert_eq!(c.pack_id, name);
        assert_eq!(c.version, "0.1.0");
        let ids: Vec<&str> = c.scenes.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, order, "{name}: order");
        let classes: Vec<&str> = c.scenes.iter().map(|s| s.class).collect();
        assert_eq!(classes, class, "{name}: classes");
        for s in &c.scenes {
            assert_eq!(!s.warm, s.id == "fx-01-first", "{name}: {}", s.id);
        }
        // pack_sha256 is stable across two loads.
        assert_eq!(c.pack_sha256, compiled(name).pack_sha256);
    }
}

// ------------------------------------------------------------------ B2

fn marker_files(name: &str) -> Vec<String> {
    load(name).files.keys().filter(|k| *k == "anchors.toml" || k.starts_with("paths/")).cloned().collect()
}

#[test]
fn v1_5a_b2_real_proofs_refuse_placeholder_packs() {
    for name in ["quick", "standard"] {
        let f = load(name);
        let names = marker_files(name);
        assert!(names.len() >= 2, "{name}: no anchors/paths");
        for n in &names {
            assert_eq!(text(&f, n).lines().next(), Some(MARKER), "{name}/{n}: first line");
        }
        match compile(&f, manifest::builtin(), vocab::builtin(), &ProbeMode::Off) {
            Ok(_) => panic!("{name}: the real proofs must refuse a placeholder pack"),
            Err(e) => assert!(matches!(e.code, Code::ProofTooLow | Code::CapMissing), "{name}: {:?}", e.code),
        }
    }
}

// ------------------------------------------------------------------ B3

fn max_world_minutes(f: &PackFiles) -> u64 {
    table(&text(f, "pack.toml"))["pack"]["max_world_minutes"].as_integer().unwrap() as u64
}

/// B3's checks on one compiled pack; every violation is a string.
fn b3_violations(name: &str, f: &PackFiles, c: &Compiled, m: &Manifest) -> Vec<String> {
    let mut bad = Vec::new();
    let rec = &c.records;
    if !plan::budget_ok(rec) {
        bad.push(format!("{name}: budget_ok is false"));
    }
    for s in &c.scenes {
        if !s.id.starts_with("fx-01") {
            continue;
        }
        let mut ex: Vec<u32> = rec.iter().filter(|r| r.scene as usize == s.position && r.budget == Budget::Explosion as u8).map(|r| r.at_frame).collect();
        ex.sort_unstable();
        // MO-4: no legacy explosion records (the fx block lives in a final fx scene).
        if !ex.is_empty() {
            bad.push(format!("{name}: {} has {} explosion-class records", s.id, ex.len()));
        }
        if ex.windows(2).any(|w| w[1] < w[0] + 360) {
            bad.push(format!("{name}: {} explosion records closer than 360 frames", s.id));
        }
    }
    if rec.iter().any(|r| r.budget == Budget::Fire as u8) {
        bad.push(format!("{name}: a fire-class record"));
    }
    if rec.iter().any(|r| r.budget == Budget::Spawn as u8) {
        bad.push(format!("{name}: a spawn-class record"));
    }
    if rec.iter().any(|r| r.every_frames == 1) {
        bad.push(format!("{name}: an every_frames == 1 record"));
    }
    if rec.iter().any(|r| m.exec(r.index as usize).is_some_and(|e| e.action == "nearby_peds")) {
        bad.push(format!("{name}: a nearby_peds record"));
    }
    if c.max_run_ms > max_world_minutes(f) * 60_000 {
        bad.push(format!("{name}: run length over max_world_minutes"));
    }
    match plan::encode(c, m, &EncodeParams { nonce: [7; 16], issued_at_ms: 1_000_000, offline_asserted: true }) {
        Ok(e) => {
            if e.bytes.len() > plan::MAX_FILE {
                bad.push(format!("{name}: plan over MAX_FILE"));
            }
            if e.expiry_ms - 1_000_000 > plan::EXPIRY_CAP_MS {
                bad.push(format!("{name}: expiry over the cap"));
            }
        }
        Err(e) => bad.push(format!("{name}: encode refused {:?}", e.code)),
    }
    bad
}

#[test]
fn v1_5a_b3_budgets() {
    let m = promoted_manifest();
    for (name, max_min) in [("quick", 7u64), ("standard", 18)] {
        let f = load(name);
        let c = build(&f).unwrap();
        assert_eq!(max_world_minutes(&f), max_min);
        assert!(c.max_run_ms <= max_min * 60_000, "{name}");
        let bad = b3_violations(name, &f, &c, &m);
        assert!(bad.is_empty(), "{bad:?}");
    }
    // Probe: the check reports an over-long run.
    let f = load("quick");
    let mut c = build(&f).unwrap();
    c.max_run_ms = 8 * 60_000;
    assert!(!b3_violations("quick", &f, &c, &m).is_empty());
}

// ------------------------------------------------------------------ B4

/// B4's checks on records under the real manifest.
fn b4_violations(records: &[Record], m: &Manifest) -> Vec<String> {
    let mut bad = Vec::new();
    for r in records {
        match plan::record_proof(m, r) {
            Some(Proof::TableOnly) => {}
            other => bad.push(format!("record index {}: proof {other:?}", r.index)),
        }
        if let Some(e) = m.exec(r.index as usize) {
            if ["hud_hide", "wanted_clear", "load_scene_stop", "ocean_scale"].contains(&e.action.as_str()) {
                bad.push(format!("record action {}", e.action));
            }
            // V1-5b.1 (D10): the cell shape, not only the proof.
            let a = e.action.as_str();
            let player = |k: &u16| m.handles[*k as usize].name == "player";
            if ["teleport", "clear_area", "explosion", "fire", "cam_coord"].contains(&a) && !e.args.iter().any(|x| matches!(x, manifest::ArgShape::V3(_))) {
                bad.push(format!("record action {a}: position not a v3"));
            }
            if e.args.iter().any(|x| matches!(x, manifest::ArgShape::Handle(k) if player(k))) {
                bad.push(format!("record action {a}: player arg is not an entity"));
            }
            if ["teleport", "heading", "nearby_peds"].contains(&a) && !e.args.iter().any(|x| matches!(x, manifest::ArgShape::Entity(k) if player(k))) {
                bad.push(format!("record action {a}: no entity player arg"));
            }
            if a == "explosion" && ![0, 5, 12, 14].contains(&r.cells[2]) {
                bad.push(format!("explosion tag {} outside {{0, 5, 12, 14}}", r.cells[2]));
            }
            if a == "weather" && (r.cells[1] != 1 || r.cells[2] != 1) {
                bad.push("weather cells 1-2 are not true".into());
            }
        }
    }
    for i in m.director_call_set(records) {
        let d = &m.director[i as usize];
        if d.proof == Proof::Disputed {
            bad.push(format!("director native {} is disputed", d.action));
        }
    }
    bad
}

#[test]
fn v1_5a_b4_promotion_is_the_only_gap() {
    let real = manifest::builtin();
    for name in ["quick", "standard"] {
        let c = compiled(name);
        let bad = b4_violations(&c.records, real);
        assert!(bad.is_empty(), "{name}: {bad:?}");
    }
}

// ------------------------------------------------------------------ B5

fn anchor_table(f: &PackFiles) -> BTreeMap<String, (Vec<String>, String, String)> {
    let t = table(&text(f, "anchors.toml"));
    t["anchor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let pos = a["pos"].as_array().unwrap().iter().map(|x| format!("{x:?}")).collect();
            (a["id"].as_str().unwrap().to_string(), (pos, format!("{:?}", a["heading_deg"]), a["region_class"].as_str().unwrap().to_string()))
        })
        .collect()
}

/// B5's checks across the two packs.
fn b5_violations(quick: &PackFiles, standard: &PackFiles) -> Vec<String> {
    let mut bad = Vec::new();
    let (qs, ss) = (scenes_of(&text(quick, "pack.toml")), scenes_of(&text(standard, "pack.toml")));
    for (id, q) in &qs {
        if let Some(s) = ss.get(id) {
            if q != s {
                bad.push(format!("scene {id} differs"));
            }
        }
    }
    let (qa, sa) = (anchor_table(quick), anchor_table(standard));
    for (id, q) in &qa {
        if let Some(s) = sa.get(id) {
            if q != s {
                bad.push(format!("anchor {id} differs"));
            }
        }
    }
    for (name, bytes) in &quick.files {
        if name.starts_with("paths/") {
            if let Some(o) = standard.files.get(name) {
                if o != bytes {
                    bad.push(format!("{name} differs"));
                }
            }
        }
    }
    for (label, f, scenes, anchors) in [("quick", quick, &qs, &qa), ("standard", standard, &ss, &sa)] {
        let mut used = BTreeSet::new();
        let mut referenced = BTreeSet::new();
        for s in scenes.values() {
            used.insert(s["anchor"].as_str().unwrap().to_string());
            referenced.insert(s["camera"]["path"].as_str().unwrap().to_string());
            for e in s.get("events").and_then(|e| e.as_array()).into_iter().flatten() {
                used.insert(e["at"].as_str().unwrap().to_string());
            }
        }
        let have: BTreeSet<String> = anchors.keys().cloned().collect();
        if have != used {
            bad.push(format!("{label}: anchor set differs from the used set"));
        }
        let files: BTreeSet<String> = f.files.keys().filter(|k| k.starts_with("paths/")).cloned().collect();
        if files != referenced {
            bad.push(format!("{label}: paths/ differs from the referenced set"));
        }
    }
    bad
}

#[test]
fn v1_5a_b5_packs_agree() {
    let (q, s) = (load("quick"), load("standard"));
    let bad = b5_violations(&q, &s);
    assert!(bad.is_empty(), "{bad:?}");
}

// ------------------------------------------------------------------ B6

const QUICK_TITLE: &str = "Quick pack, placeholder anchors";
const STD_TITLE: &str = "Standard pack, placeholder anchors";
const SCENE_TITLES: [(&str, &str); 10] = [
    ("base-01", "Anchor, slow pan"),
    ("city-01", "Dense draw calls, ground move"),
    ("city-03", "FOV sweep, VRAM detector"),
    ("wat-01", "Water reflections, lateral move"),
    ("fol-01", "Near foliage, slow pan"),
    ("fx-01", "Explosions and smoke, static wide"),
    ("ngt-01", "Night local lights, slow move"),
    ("str-02", "Fast traversal flight path"),
    ("base-02", "Overhead check, static"),
    ("fx-01-first", "First-hit explosions, cold"),
];

/// B6's checks on one pack.toml text.
fn b6_violations(want_title: &str, pack_toml: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let t = table(pack_toml);
    let h = t["pack"].as_table().unwrap();
    if h["title"].as_str() != Some(want_title) {
        bad.push("pack title".to_string());
    }
    if h.contains_key("notes") {
        bad.push("pack notes".to_string());
    }
    if h["license"].as_str() != Some("CC-BY-4.0") {
        bad.push("license id".to_string());
    }
    for (id, s) in scenes_of(pack_toml) {
        let want = SCENE_TITLES.iter().find(|(i, _)| *i == id).map(|(_, t)| *t);
        if s["title"].as_str() != want {
            bad.push(format!("scene {id} title"));
        }
        if s.contains_key("notes") {
            bad.push(format!("scene {id} notes"));
        }
    }
    bad
}

/// Every number in `text`.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter_map(|t| t.trim_matches('.').parse::<f64>().ok()).collect()
}

/// The placeholder points (anchor and path-key positions) of both packs.
fn placeholder_points() -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for name in ["quick", "standard"] {
        let f = load(name);
        for n in marker_files(name) {
            for l in text(&f, &n).lines() {
                if let Some(rest) = l.strip_prefix("pos = [") {
                    let v: Vec<f64> = rest.trim_end_matches(']').split(',').map(|x| x.trim().parse().unwrap()).collect();
                    out.push([v[0], v[1], v[2]]);
                }
            }
        }
    }
    assert!(out.len() >= 20, "placeholder points not found");
    out
}

/// No placeholder number (|n| >= 100), no coordinate triple and no 32-hex
/// token in `t`; 64-hex hashes are not numbers.
fn leak_violations(t: &str, points: &[[f64; 3]]) -> Vec<String> {
    let mut bad = Vec::new();
    let no_hashes: String = t.split_whitespace().map(|w| if w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()) { "#" } else { w }).collect::<Vec<_>>().join(" ");
    let nums = numbers(&no_hashes);
    for p in points {
        for c in p.iter().copied().filter(|c| c.abs() >= 100.0) {
            if nums.contains(&c) || nums.contains(&c.abs()) {
                bad.push("a placeholder coordinate value".to_string());
            }
        }
        if nums.windows(3).any(|w| w == p) {
            bad.push("a coordinate triple".to_string());
        }
    }
    for tok in t.split(|c: char| !c.is_ascii_hexdigit()) {
        if tok.len() == 32 {
            bad.push("a 32-hex token".to_string());
        }
    }
    let host = mbench_detect::sys::host_env();
    if !mbench_detect::sys::host_needles(&host).self_test(t.as_bytes()).is_empty() {
        bad.push("a host needle".to_string());
    }
    bad
}

#[test]
fn v1_5a_b6_text_is_exact() {
    let points = placeholder_points();
    for (name, title) in [("quick", QUICK_TITLE), ("standard", STD_TITLE)] {
        let f = load(name);
        let bad = b6_violations(title, &text(&f, "pack.toml"));
        assert!(bad.is_empty(), "{name}: {bad:?}");
        assert!(text(&f, "license").contains("CC BY 4.0"), "{name}: license file");
    }
    let readme = std::fs::read_to_string(pack_dir("README.md")).unwrap();
    assert!(leak_violations(&readme, &points).is_empty(), "README");
    // Probes: the checks fire.
    let q = text(&load("quick"), "pack.toml");
    assert!(!b6_violations(QUICK_TITLE, &q.replacen(QUICK_TITLE, "Quick pack", 1)).is_empty());
    assert!(!b6_violations(QUICK_TITLE, &q.replacen("title = \"Anchor, slow pan\"", "title = \"Anchor\"", 1)).is_empty());
    assert!(!b6_violations(QUICK_TITLE, &q.replacen("license = \"CC-BY-4.0\"", "notes = \"x\"\nlicense = \"CC-BY-4.0\"", 1)).is_empty());
    let p = points[0];
    assert!(!leak_violations(&format!("see {}", p.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" ")), &points).is_empty());
}

// ------------------------------------------------------------------ B7

#[test]
fn v1_5a_b7_card() {
    let points = placeholder_points();
    for (name, order, class) in [("quick", &QUICK_ORDER[..], &QUICK_CLASS[..]), ("standard", &STD_ORDER[..], &STD_CLASS[..])] {
        let c = compiled(name);
        let k = card::card(&c);
        assert_eq!(k.rows.len(), order.len());
        for (i, r) in k.rows.iter().enumerate() {
            assert_eq!(r.scene, order[i]);
            assert_eq!(r.class, class[i]);
            assert_eq!(r.scored, !matches!(r.scene.as_str(), "city-03" | "fx-01-first" | "fx-01"), "{name}: {}", r.scene);
            assert_eq!(r.first_hit, r.scene == "fx-01-first");
        }
        let out = card::render(&k);
        let lines: Vec<&str> = out.lines().collect();
        assert!(!out.contains('\r') && out.ends_with('\n'));
        assert_eq!(lines[0], format!("pack {name} 0.1.0"));
        assert!(lines[1].starts_with("pack_sha256 ") && lines[1].len() == "pack_sha256 ".len() + 64);
        for (i, r) in k.rows.iter().enumerate() {
            let s = if r.scored { "scored" } else { "unscored" };
            let w = if r.first_hit { "first-hit" } else { "warm" };
            assert_eq!(lines[2 + i], format!("pos {i} scene {} class {} {s} duration {} s {w}", r.scene, r.class, r.duration_s));
        }
        let n = k.rows.len();
        let scored = k.rows.iter().filter(|r| r.scored).count();
        assert_eq!(lines[2 + n], format!("scored {scored} of {n} positions"));
        assert_eq!(lines[3 + n], format!("run length up to {} min", k.run_minutes_max));
        assert_eq!(lines[4 + n], "calibration uncalibrated");
        assert_eq!(lines[5 + n], "overhead unproven");
        assert_eq!(lines.len(), 6 + n);
        assert_eq!(k.run_minutes_max, c.max_run_ms.div_ceil(60_000));
        assert_eq!(leak_violations(&out, &points), Vec::<String>::new(), "{name}");
    }
}

// ------------------------------------------------------------------ B8

fn edit(f: &PackFiles, name: &str, g: impl Fn(&str) -> String) -> PackFiles {
    let mut o = f.clone();
    let t = g(&text(f, name));
    o.files.insert(name.to_string(), t.into_bytes());
    o
}

fn add_events(t: &str, scene_id: &str, events: &str) -> String {
    // A new `events = [` ... `]` block after the scene's `measure` line.
    let start = t.find(&format!("id = \"{scene_id}\"")).unwrap();
    let m = start + t[start..].find("measure = ").unwrap();
    let eol = m + t[m..].find('\n').unwrap() + 1;
    format!("{}events = [\n{}\n]\n{}", &t[..eol], events, &t[eol..])
}

#[test]
fn v1_5a_b8_negative_fixtures() {
    // (a), (b) MO-4: a legacy explosion or fire event is FX_RULE (the fx block
    // of a final fx scene replaces them).
    let quick = load("quick");
    let a = edit(&quick, "pack.toml", |t| add_events(t, "fx-01", "  { at_frame = 2160, action = \"explosion\", at = \"fx-01-home\", tag = 0, size = 1.0 },"));
    assert_eq!(build(&a).unwrap_err().code, Code::FxRule);
    let b = edit(&quick, "pack.toml", |t| add_events(t, "fx-01", "  { at_frame = 100, action = \"fire\", at = \"fx-01-home\", max_children = 0 },"));
    assert_eq!(build(&b).unwrap_err().code, Code::FxRule);
    // (c) one shared scene changed in Quick only: B5's check reports it.
    let standard = load("standard");
    let c = edit(&quick, "pack.toml", |t| t.replacen("window_s = 60, warm = true", "window_s = 59, warm = true", 1));
    assert!(b5_violations(&quick, &standard).is_empty());
    let bad = b5_violations(&c, &standard);
    assert!(bad.iter().any(|s| s.contains("city-01")), "{bad:?}");
    // (d) a title outside the exact set: B6's check reports it.
    let d = text(&quick, "pack.toml").replacen("Dense draw calls, ground move", "Dense draw calls", 1);
    assert!(!b6_violations(QUICK_TITLE, &d).is_empty());
    // (e) a light event is unsupported in v1.
    let e = edit(&quick, "pack.toml", |t| add_events(t, "fx-01", "  { at_frame = 100, action = \"light\" },"));
    assert_eq!(build(&e).unwrap_err().code, Code::ActionUnsupported);
}
