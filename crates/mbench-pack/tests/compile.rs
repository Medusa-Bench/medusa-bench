// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A1 (stable pack_sha256) and A2 (one failing fixture per compile
//! rule, R1 trust boundary, SECV13-1/-8/-9/-10).

use mbench_pack::fsio::{load_dir, PackFiles};
use mbench_pack::manifest::{self, Manifest};
use mbench_pack::pack::{compile, Compiled, ProbeMode, ProbeStep};
use mbench_pack::testpacks::{BASIC, PROBE_A};
use mbench_pack::{vocab, Code, PackErr};
use mbench_testkit as tk;
use std::path::Path;

/// The builtin manifest with every native (not the buffer kinds, not the
/// disputed entries) promoted to `in_game`, for tests only.
fn test_manifest() -> Manifest {
    let t = manifest::MANIFEST_TOML;
    let cut = t.find("[[buffer]]").unwrap();
    let (natives, rest) = t.split_at(cut);
    let promoted = natives.replace("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"synthetic test promotion (tests only)\"");
    Manifest::parse(&format!("{promoted}{rest}")).unwrap()
}

fn files_with(set: &[(&str, &str)], name: &str, f: impl Fn(&str) -> String) -> PackFiles {
    let owned: Vec<(String, String)> = set.iter().map(|(n, t)| (n.to_string(), if *n == name { f(t) } else { t.to_string() })).collect();
    let v: Vec<(&str, &[u8])> = owned.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect();
    PackFiles::from_memory(&v).unwrap()
}

fn basic_with(f: impl Fn(&str) -> String) -> PackFiles {
    files_with(&BASIC, "pack.toml", f)
}

fn run(files: &PackFiles, m: &Manifest, probe: &ProbeMode) -> Result<Compiled, PackErr> {
    compile(files, m, vocab::builtin(), probe)
}

fn code(files: &PackFiles, m: &Manifest, probe: &ProbeMode) -> Code {
    match run(files, m, probe) {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e.code,
    }
}

fn off() -> ProbeMode {
    ProbeMode::Off
}

fn on() -> ProbeMode {
    ProbeMode::On { step: ProbeStep::Corpus }
}

fn basic_code(f: impl Fn(&str) -> String) -> Code {
    code(&basic_with(f), &test_manifest(), &off())
}

fn rep(from: &'static str, to: &'static str) -> impl Fn(&str) -> String {
    move |t: &str| {
        assert!(t.contains(from), "fixture text not found: {from}");
        t.replacen(from, to, 1)
    }
}

// ------------------------------------------------------------------ A1

#[test]
fn a1_basic_compiles_to_a_stable_sha_independent_of_key_order() {
    let m = test_manifest();
    let a = run(&basic_with(|t| t.to_string()), &m, &off()).unwrap();
    let b = run(&basic_with(|t| t.to_string()), &m, &off()).unwrap();
    assert_eq!(a.pack_sha256, b.pack_sha256);
    assert_eq!(a.scenes.len(), 4);
    // Key order inside tables and scene array order do not change the hash.
    let reordered = basic_with(|t| {
        let t = t.replacen("version = \"1.0.0\"\ntitle = \"Synthetic pack with gate, controlled and spectacle scenes\"\n", "title = \"Synthetic pack with gate, controlled and spectacle scenes\"\nversion = \"1.0.0\"\n", 1);
        let t = t.replace("bottleneck_hint = \"cpu\"\nanchor = \"a02\"\n", "anchor = \"a02\"\nbottleneck_hint = \"cpu\"\n");
        let first = t.find("[[scene]]\nid = \"base-01\"").unwrap();
        let second = t.find("[[scene]]\nid = \"ent-01\"").unwrap();
        format!("{}{}\n{}", &t[..first], &t[second..], &t[first..second])
    });
    let c = run(&reordered, &m, &off()).unwrap();
    assert_eq!(a.pack_sha256, c.pack_sha256);
    // A content change changes it.
    let d = run(&basic_with(rep("time = \"09:15\"", "time = \"09:16\"")), &m, &off()).unwrap();
    assert_ne!(a.pack_sha256, d.pack_sha256);
}

#[test]
fn a1_probe_pack_compiles_with_the_real_manifest_only_in_probe_mode() {
    let f = mbench_pack::testpacks::files(&PROBE_A).unwrap();
    let c = run(&f, manifest::builtin(), &on()).unwrap();
    assert!(c.probe_enabled);
    assert_eq!(code(&f, manifest::builtin(), &off()), Code::ProbeNotEnabled);
}

// ------------------------------------------------------------------ A2: body list

#[test]
fn a2_unknown_key() {
    assert_eq!(basic_code(rep("bottleneck_hint = \"cpu\"", "bottleneck_hint = \"cpu\"\ncolour = \"red\"")), Code::UnknownKey);
}

#[test]
fn a2_unknown_and_unsupported_action() {
    assert_eq!(basic_code(rep("action = \"clear-area\", at = \"a02\"", "action = \"teleport-spin\", at = \"a02\"")), Code::UnknownAction);
    assert_eq!(basic_code(rep("{ at_frame = 100, action = \"clear-area\", at = \"a02\", radius_m = 50.0 }", "{ at_frame = 100, action = \"bullet\" }")), Code::ActionUnsupported);
}

#[test]
fn a2_raw_ids_hex_decimal_and_in_args() {
    // SECV13-10: an action as a decimal id, as "0x..." in a string; a hex
    // and a decimal id where a model or enum name is expected.
    assert_eq!(basic_code(rep("action = \"clear-area\", at = \"a02\"", "action = 7090, at = \"a02\"")), Code::RawId);
    assert_eq!(basic_code(rep("action = \"clear-area\", at = \"a02\"", "action = \"0x6256DACF8290A709\", at = \"a02\"")), Code::RawId);
    assert_eq!(basic_code(rep("action = \"clear-area\", at = \"a02\"", "action = \"12345\", at = \"a02\"")), Code::RawId);
    assert_eq!(basic_code(rep("model = \"ped-a\"", "model = \"0x9DB903CF05D701C5\"")), Code::RawId);
    assert_eq!(basic_code(rep("model = \"ped-a\"", "model = 1234")), Code::RawId);
    assert_eq!(basic_code(rep("weather = \"clear\"", "weather = \"0x1F\"")), Code::RawId);
    assert_eq!(basic_code(rep("weather = \"clear\"", "weather = 3")), Code::RawId);
    assert_eq!(basic_code(rep("Two frozen spawns", "Two frozen spawns 0x6256DACF8290A709")), Code::RawId);
    // A name that is not on the list.
    assert_eq!(basic_code(rep("model = \"ped-a\"", "model = \"ped-z\"")), Code::UnknownName);
}

#[test]
fn a2_budget_overflow() {
    // MO-4: a legacy explosion event outside the corpus step is FX_RULE (the
    // explosion budgets are covered by the E8 vectors and the fx block rules).
    assert_eq!(basic_code(rep("{ at_frame = 100, action = \"clear-area\", at = \"a02\", radius_m = 50.0 },", "{ at_frame = 100, action = \"explosion\", at = \"a02\", tag = 0, size = 1.0 },")), Code::FxRule);
    assert_eq!(basic_code(rep("at_frame = 720, action = \"spawn-ped\"", "at_frame = 100, action = \"spawn-ped\"")), Code::Budget);
}

#[test]
fn a2_engine_interp_camera() {
    assert_eq!(basic_code(rep("camera = { type = \"static\", path = \"paths/cam-a.toml\" }", "camera = { type = \"engine-interp\", path = \"paths/fly-a.toml\" }")), Code::CameraUnsupported);
}

#[test]
fn a2_c2lite_needs_per_frame_tick_in_game() {
    assert_eq!(basic_code(rep("camera = { type = \"static\", path = \"paths/cam-a.toml\" }", "camera = { type = \"c2lite\", path = \"paths/fly-a.toml\" }")), Code::CapMissing);
    // With a vocabulary where the cap is proven, the same scene compiles.
    let caps = vocab::CAPS_TOML.replace("name = \"per_frame_tick\"\nstatus = \"static\"", "name = \"per_frame_tick\"\nstatus = \"in_game\"");
    let v = vocab::Vocab::parse(vocab::TAGS_TOML, &caps, vocab::DENYLIST_TXT).unwrap();
    let f = basic_with(rep("camera = { type = \"static\", path = \"paths/cam-a.toml\" }", "camera = { type = \"c2lite\", path = \"paths/fly-a.toml\" }"));
    assert!(compile(&f, &test_manifest(), &v, &off()).is_ok());
}

#[test]
fn a2_coordinates_outside_anchor_files() {
    assert_eq!(basic_code(rep("at = \"a02\", model = \"ped-a\"", "at = \"a02\", model = \"ped-a\", pos = [1.0, 2.0, 3.0]")), Code::PackCoords);
    assert_eq!(basic_code(rep("time = \"09:15\"", "time = \"09:15\", offset = [5, 6]")), Code::PackCoords);
    assert_eq!(basic_code(rep("tags = [\"crowd\", \"entities-static\"]", "tags = [\"crowd\", \"entities-static\"]\nnums = [1.5, 2.5, 3.5]")), Code::PackCoords);
    // A zero anchor position is refused.
    let f = files_with(&BASIC, "anchors.toml", |t| t.replacen("pos = [1111.125, -2222.25, 33.5]", "pos = [0.0, 0.0, 0.0]", 1));
    assert_eq!(code(&f, &test_manifest(), &off()), Code::PackCoords);
}

#[test]
fn a2_spoiler_denylist() {
    assert_eq!(basic_code(rep("title = \"Four explosions\"", "title = \"Four explosions zz-Spoiler-Probe\"")), Code::Spoiler);
    let mut v: Vec<(&str, &str)> = BASIC.to_vec();
    v.push(("paths/zz-spoiler-probe.toml", BASIC[2].1));
    let f = PackFiles::from_memory(&v.iter().map(|(n, t)| (*n, t.as_bytes())).collect::<Vec<_>>()).unwrap();
    assert_eq!(code(&f, &test_manifest(), &off()), Code::Spoiler);
}

#[test]
fn a2_anchor_scene_not_first_or_last() {
    assert_eq!(basic_code(rep("order = [\"base-01\", \"ent-01\", \"fx-01\", \"base-01\"]", "order = [\"base-01\", \"ent-01\", \"fx-01\"]")), Code::AnchorOrder);
    assert_eq!(basic_code(rep("order = [\"base-01\", \"ent-01\", \"fx-01\", \"base-01\"]", "order = [\"ent-01\", \"base-01\", \"fx-01\", \"base-01\"]")), Code::AnchorOrder);
}

#[test]
fn a2_class_and_timing_rules() {
    // gate: no events; controlled: no explosions.
    assert_eq!(basic_code(rep("class = \"spectacle\"", "class = \"gate\"")), Code::ClassRule);
    // MO-4: "controlled: no explosions" now holds by construction (legacy fx
    // events are FX_RULE; an fx block needs an fx pack); see tests/fx.rs.
    // settle cap, camera window cap, first-hit order.
    // V1-5b.VS (SECVS-7): the settle cap is 60 s (was 20 s).
    assert_eq!(basic_code(rep("settle_min_s = 10, settle_max_s = 20, window_s = 30", "settle_min_s = 10, settle_max_s = 61, window_s = 30")), Code::Timing);
    assert!(run(&basic_with(rep("settle_min_s = 10, settle_max_s = 20, window_s = 30", "settle_min_s = 10, settle_max_s = 60, window_s = 30")), &test_manifest(), &off()).is_ok());
    // SECVS-7: settle + window + POSITION_OVERHEAD_S below the Director's
    // prestream + ARRIVE cap + settle + window + margin is refused. v0.3: the
    // Director settles the scene's own settle_max_s (60 s: 252 s), so a short
    // settle compiles too.
    assert_eq!(mbench_pack::pack::director_scene_ms(60, 30), 252_000);
    assert_eq!(mbench_pack::pack::director_scene_ms(11, 30), 203_000);
    assert!(run(&basic_with(rep("settle_min_s = 10, settle_max_s = 20, window_s = 30", "settle_min_s = 5, settle_max_s = 11, window_s = 30")), &test_manifest(), &off()).is_ok());
    assert!(run(&basic_with(rep("settle_min_s = 10, settle_max_s = 20, window_s = 30", "settle_min_s = 5, settle_max_s = 12, window_s = 30")), &test_manifest(), &off()).is_ok());
    assert_eq!(basic_code(rep("settle_min_s = 10, settle_max_s = 20, window_s = 30", "settle_min_s = 10, settle_max_s = 20, window_s = 61")), Code::Timing);
    assert_eq!(basic_code(rep("window_s = 45, warm = true", "window_s = 45, warm = false")), Code::Timing);
    // Order names only known scenes, and every scene.
    assert_eq!(basic_code(rep("order = [\"base-01\", \"ent-01\", \"fx-01\", \"base-01\"]", "order = [\"base-01\", \"ent-01\", \"base-01\"]")), Code::Order);
}

#[test]
fn a2_caps_and_tags() {
    assert_eq!(basic_code(rep("requires = { backend = [\"spawn-ped\"] }", "requires = { backend = [\"warp-drive\"] }")), Code::UnknownCap);
    assert_eq!(basic_code(rep("requires = { backend = [\"spawn-ped\"] }", "requires = { backend = [\"fire\"] }")), Code::CapUnion);
    assert_eq!(basic_code(rep("tags = [\"crowd\", \"entities-static\"]", "tags = [\"crowd\", \"story\"]")), Code::UnknownTag);
}

// ------------------------------------------------------------------ A2: R1 trust boundary (disk)

fn write_basic(root: &Path) {
    for (n, t) in BASIC {
        tk::put(root, n, t);
    }
}

fn disk_code(root: &Path) -> Code {
    match load_dir(root).and_then(|f| run(&f, &test_manifest(), &off())) {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e.code,
    }
}

#[test]
fn a2_disk_basic_loads_and_compiles() {
    let d = tk::temp();
    write_basic(d.path());
    let f = load_dir(d.path()).unwrap();
    assert_eq!(f.files.len(), 4);
    run(&f, &test_manifest(), &off()).unwrap();
}

#[test]
fn a2_oversize_file_and_pack() {
    let d = tk::temp();
    write_basic(d.path());
    tk::sparse(d.path(), "pack.toml", 256 * 1024 + 1);
    assert_eq!(disk_code(d.path()), Code::PackSize);
    let d = tk::temp();
    write_basic(d.path());
    for i in 0..17 {
        tk::sparse(d.path(), &format!("paths/big-{i:02}.toml"), 250 * 1024);
    }
    assert_eq!(disk_code(d.path()), Code::PackSize);
}

#[test]
fn a2_references_dotdot_absolute_ads_backslash() {
    for (to, want) in [
        ("../cam-a.toml", Code::PackPath),
        ("c:/cam-a.toml", Code::PackPath),
        ("/paths/cam-a.toml", Code::PackPath),
        ("paths/cam-a.toml:x", Code::PackPath),
        ("paths\\\\cam-a.toml", Code::PackPath),
        ("paths//cam-a.toml", Code::PackPath),
        ("a/b/c/cam-a.toml", Code::PackPath),
        ("paths/NUL.toml", Code::PackName),
    ] {
        let line = format!("camera = {{ type = \"static\", path = \"{to}\" }}");
        let f = basic_with(move |t| t.replacen("camera = { type = \"static\", path = \"paths/cam-a.toml\" }", &line, 1));
        assert_eq!(code(&f, &test_manifest(), &off()), want, "{to}");
    }
}

#[test]
fn a2_reparse_point_is_refused() {
    let d = tk::temp();
    let other = tk::temp();
    for (n, t) in BASIC.iter().filter(|(n, _)| !n.starts_with("paths/")) {
        tk::put(d.path(), n, t);
    }
    tk::put(other.path(), "cam-a.toml", BASIC[2].1);
    tk::junction(&d.path().join("paths"), other.path());
    assert_eq!(disk_code(d.path()), Code::PackPath);
}

#[test]
fn a2_second_link_is_refused() {
    let d = tk::temp();
    write_basic(d.path());
    tk::extra_link(&d.path().join("paths/fly-a.toml"), &d.path().join("paths/fly-b.toml"));
    assert_eq!(disk_code(d.path()), Code::PackPath);
}

#[test]
fn a2_windows_name_hazards() {
    for name in ["NUL.toml", "nul.toml", "com1.toml", "anchors.toml.", "anchors.toml ", "ancho~1.toml"] {
        let d = tk::temp();
        write_basic(d.path());
        tk::put_verbatim(d.path(), name, "x = 1\n");
        assert_eq!(disk_code(d.path()), Code::PackName, "{name:?}");
    }
    // Upper case: ANCHORS.toml is refused, never merged with anchors.toml.
    let d = tk::temp();
    for (n, t) in BASIC {
        tk::put(d.path(), if n == "anchors.toml" { "ANCHORS.toml" } else { n }, t);
    }
    assert_eq!(disk_code(d.path()), Code::PackName);
    // Four components on disk.
    let d = tk::temp();
    write_basic(d.path());
    tk::put(d.path(), "paths/a/b/c.toml", "x = 1\n");
    assert!(matches!(disk_code(d.path()), Code::PackName | Code::PackPath));
}

// ------------------------------------------------------------------ A2: depth (SECV13-8)

fn nested_inline(n: usize) -> String {
    format!("deep = {}1{}\n", "{ a = ".repeat(n), " }".repeat(n))
}

fn nested_array(n: usize) -> String {
    format!("deep = {}1{}\n", "[".repeat(n), "]".repeat(n))
}

#[test]
fn a2_depth_limits() {
    // Root = 1, so 15 nested containers below a root key reach depth 16 (allowed by the walk).
    let ok15 = nested_inline(15);
    let f = basic_with(move |t| t.replacen("schema = ", &format!("{ok15}schema = "), 1));
    assert_eq!(code(&f, &test_manifest(), &off()), Code::UnknownKey, "15 deep passes the walk and then fails as an unknown key");
    for text in [nested_inline(17), nested_array(17), format!("deep = {}[1]{}\n", "{ a = [".repeat(9), "] }".repeat(9))] {
        let f = basic_with(move |t| t.replacen("schema = ", &format!("{text}schema = "), 1));
        assert_eq!(code(&f, &test_manifest(), &off()), Code::TomlDepth);
    }
    // Deep enough for the parser's own limit: refused, no panic, no stack overflow.
    for text in [nested_inline(5000), nested_array(5000)] {
        let f = basic_with(move |t| t.replacen("schema = ", &format!("{text}schema = "), 1));
        assert_eq!(code(&f, &test_manifest(), &off()), Code::TomlParse);
    }
    // Brackets inside strings and comments are not nesting.
    let f = basic_with(rep("title = \"Four explosions\"", "title = \"Four [[{{ explosions }}]]\" # [[[[{{{{\n# {{{{[[[[[[[[[[[[[[[[[[[[[[[[\nnotes = \"[[[[[[[[[[[[[[[[[[[[[{{{{{{{{{{{{{{{{{{{\""));
    run(&f, &test_manifest(), &off()).unwrap();
}

// ------------------------------------------------------------------ A2: arg domain

#[test]
fn a2_arg_out_of_domain() {
    let f = files_with(&BASIC, "anchors.toml", |t| t.replacen("pos = [1111.125, -2222.25, 33.5]", "pos = [30000.0, -2222.25, 33.5]", 1));
    assert_eq!(code(&f, &test_manifest(), &off()), Code::ArgDomain);
    assert_eq!(basic_code(rep("time = \"09:15\"", "time = \"09:15\", wanted_max = 9")), Code::ArgDomain);
    assert_eq!(basic_code(rep("time = \"09:15\"", "time = \"25:00\"")), Code::ArgDomain);
    assert_eq!(basic_code(rep("radius_m = 50.0 }", "radius_m = 5000.0 }")), Code::ArgDomain);
}

// ------------------------------------------------------------------ A2: SECV13-1 proof

#[test]
fn a2_proof_rules() {
    let m = test_manifest();
    let real = manifest::builtin();
    // A disputed id in a detector scene.
    let f = basic_with(rep("class = \"spectacle\"", "class = \"detector\"")).files;
    let det = PackFiles { files: f };
    assert!(run(&det, &m, &off()).is_ok());
    let f = basic_with(|t| t.replacen("class = \"spectacle\"", "class = \"detector\"", 1).replacen("setup = { time = \"14:00\" }", "setup = { time = \"14:00\", hud = \"try-hide\" }", 1));
    assert_eq!(code(&f, &m, &off()), Code::ProofDisputed);
    // A disputed id in a probe scene with probe mode on.
    let f = basic_with(|t| t.replacen("class = \"spectacle\"", "class = \"probe\"", 1).replacen("setup = { time = \"14:00\" }", "setup = { time = \"14:00\", wanted_clear = true }", 1));
    assert_eq!(code(&f, &m, &on()), Code::ProofDisputed);
    // A table_only id in a detector scene (real manifest: all table_only).
    assert_eq!(code(&det, real, &off()), Code::ProofTooLow);
    // A table_only id in a probe scene without probe mode.
    let probe = basic_with(rep("class = \"spectacle\"", "class = \"probe\""));
    assert_eq!(code(&probe, real, &off()), Code::ProbeNotEnabled);
    // A table_only buffer kind used by an in_game id in a gate scene.
    let f = basic_with(rep("measure = { primary = \"rendered_fps\" }\n\n[[scene]]\nid = \"ent-01\"", "measure = { primary = \"rendered_fps\", secondary = [\"entities\"] }\n\n[[scene]]\nid = \"ent-01\""));
    assert_eq!(code(&f, &m, &off()), Code::ProofTooLow);
    // Class names are a closed, case-sensitive enum.
    assert_eq!(basic_code(rep("class = \"gate\"", "class = \"Gate\"")), Code::UnknownClass);
    assert_eq!(basic_code(rep("class = \"gate\"", "class = \"x\"")), Code::UnknownClass);
    assert_eq!(basic_code(rep("class = \"gate\"", "class = \"live\"")), Code::UnknownClass);
    // Probe mode with no probe scene.
    assert_eq!(code(&basic_with(|t| t.to_string()), &m, &on()), Code::ProbeUnused);
    // Probe mode is never a pack field.
    assert_eq!(basic_code(rep("warmup = \"pass\"", "warmup = \"pass\"\nprobe = true")), Code::UnknownKey);
}

// ------------------------------------------------------------------ A2: SECV13-10 text

#[test]
fn a2_text_control_and_bidi() {
    assert_eq!(basic_code(rep("title = \"Four explosions\"", "title = \"Four \u{202E}explosions\"")), Code::PackText);
    assert_eq!(basic_code(rep("title = \"Four explosions\"", "title = \"Four explosions\"\nnotes = \"bell \\u0007 here\"")), Code::PackText);
    assert_eq!(basic_code(rep("title = \"Four explosions\"", "title = \"Four explosions, and far too long a title for the sixty character limit\"")), Code::PackText);
}

// ------------------------------------------------------------------ Phase 1 presets

/// Phase 1: `preset` names one id of the closed table; an unknown id is
/// refused; a pack without one keeps its old content hash (the field is
/// skipped in the canonical JSON).
#[test]
fn phase1_preset_closed_table() {
    let m = test_manifest();
    let none = run(&basic_with(|t| t.to_string()), &m, &off()).unwrap();
    assert_eq!(none.preset, None);
    for id in mbench_pack::pack::PRESETS {
        let c = run(&basic_with(|t| t.replacen("warmup = \"pass\"", &format!("warmup = \"pass\"\npreset = \"{id}\""), 1)), &m, &off()).unwrap();
        assert_eq!(c.preset.as_deref(), Some(*id));
        assert_ne!(c.pack_sha256, none.pack_sha256, "the preset is part of the pack's content hash");
    }
    assert_eq!(basic_code(rep("warmup = \"pass\"", "warmup = \"pass\"\npreset = \"4k-ultra\"")), Code::PresetUnknown);
    assert_eq!(basic_code(rep("warmup = \"pass\"", "warmup = \"pass\"\npreset = \"1440P-native-fg-off\"")), Code::PresetUnknown);
    assert_eq!(mbench_pack::pack::PRESETS.len(), 24);
    assert_eq!(&mbench_pack::pack::PRESETS[..3], ["1440p-native-fg-off", "1440p-quality-fg-on", "1080p-quality-fg-off"]);
}
