// SPDX-License-Identifier: GPL-3.0-or-later
//! S4 acceptance on fake trees only (R3-8): the ordered plan, rule selection,
//! preflight, dstorage baseline, disk, seeds and the lab-root rules.

mod common;
use common::*;
use mbench_lab::cli::Args;
use mbench_lab::plan::DstorageMode;
use mbench_testkit as tk;
use serde_json::Value;

const SC: &str = "7952987A\\saves\\0009000000000001\\00000000-0000-0000-0000-00007952987a";

fn s(x: &str) -> String {
    x.to_string()
}

fn exp(op: &str, src: &str, dst: &str) -> (String, String, String) {
    (s(op), s(src), s(dst))
}

fn flags(v: &Value) -> Vec<String> {
    v["flags"].as_array().unwrap().iter().map(|f| f["code"].as_str().unwrap().to_string()).collect()
}

/// Acceptance 1: the complete ordered op list, dispositions and which ops carry a sha256.
#[test]
fn fake_tree_complete_ordered_plan() {
    let f = fake("cd23ba3");
    let v = plan_json(&f, &args(&f));
    assert_eq!(v["schema"], "mbench-labplan/1");
    let key = v["identity"]["identity_key"].as_str().unwrap().to_string();
    assert_eq!(key.len(), 16);
    let sarc = format!("{SC}\\{}\\v2", container("SARC0016"));
    let player = format!("{SC}\\{}\\v1", container("Player"));
    let sps = format!("{SC}\\{}\\v1", container("SettingsProfileSettings"));
    let mut want = vec![
        exp("MKDIR", "", "R:slot"),
        exp("COPY", "package:bin\\D3D12\\d3d12.dll", "R:slot\\bin\\D3D12\\d3d12.dll"),
        exp("COPY", "package:bin\\D3D12\\D3D12Core.dll", "R:slot\\bin\\D3D12\\D3D12Core.dll"),
        exp("COPY", "package:bin\\dxgi.dll", "R:slot\\bin\\dxgi.dll"),
        exp("EXCLUDE", "package:bin\\fakenvapi.log", ""),
        exp("COPY", "package:bin\\larp.exe", "R:slot\\bin\\larp.exe"),
        exp("COPY", "package:bin\\OptiScaler.ini", "R:slot\\bin\\OptiScaler.ini"),
        exp("EXCLUDE", "package:bin\\version.dll", ""),
        exp("EXCLUDE", "package:bin\\winmm.dll", ""),
        exp("COPY", "package:BUILD.txt", "R:slot\\BUILD.txt"),
        exp("EXCLUDE", "package:cache", ""),
        exp("EXCLUDE", "package:data", ""),
        exp("EXCLUDE", "package:logs", ""),
        exp("EXCLUDE", "package:mods", ""),
        exp("COPY", "package:user.ps1", "R:slot\\user.ps1"),
    ];
    for rel in [&sarc, &player, &sps, "7952987A\\settings.ini", "7952987A\\storage\\settings\\settings.xml"] {
        want.push(exp("SEED_COPY", &format!("package:data\\{rel}"), &format!("R:seeds\\{rel}")));
    }
    want.push(exp("WIPE_IF_EXISTS", "", "R:lab\\data"));
    for rel in [&sarc, &player, &sps, "7952987A\\settings.ini", "7952987A\\storage\\settings\\settings.xml"] {
        want.push(exp("SEED", &format!("R:seeds\\{rel}"), &format!("R:lab\\data\\{rel}")));
    }
    want.extend([
        exp("MKDIR", "", "R:caches\\shared"),
        exp("SNAPSHOT_SEED", "package:cache\\dstorage\\data.bin", "R:caches\\shared.snapshot\\dstorage\\data.bin"),
        exp("SNAPSHOT_SEED", "package:cache\\dstorage\\index.bin", "R:caches\\shared.snapshot\\dstorage\\index.bin"),
        exp("SNAPSHOT_SEED", "package:cache\\images", "R:caches\\shared.snapshot\\images"),
        exp("MKDIR", "", &format!("R:caches\\{key}")),
        exp("COPY", "package:cache\\pipelines", &format!("R:caches\\{key}\\pipelines")),
        exp("COPY", "package:cache\\shaders", &format!("R:caches\\{key}\\shaders")),
        exp("WRITE_FIXED", "", "R:input\\menu.txt"),
        exp("MKDIR", "", "R:runs"),
    ]);
    assert_eq!(ops(&v), want);
    // Dispositions of the excluded entries.
    let reasons: Vec<(String, String)> = v["excluded"].as_array().unwrap().iter().map(|e| (e["path"].as_str().unwrap().to_string(), e["reason"].as_str().unwrap().to_string())).collect();
    let r = |p: &str, why: &str| (format!("package:{p}"), s(why));
    assert_eq!(
        reasons,
        [r("bin\\fakenvapi.log", "LOG"), r("bin\\version.dll", "FOREIGN_PROXY"), r("bin\\winmm.dll", "FOREIGN_PROXY"), r("cache", "CACHED"), r("data", "SEEDED"), r("logs", "LOG"), r("mods", "FOREIGN_MODS")]
    );
    // sha256: every COPY under bin\ and the pinned files; nothing else.
    for o in v["ops"].as_array().unwrap() {
        let src = o["src"].as_str().unwrap_or("");
        let hashed = o["op"] == "COPY" && (src.starts_with("package:bin\\") || src == "package:BUILD.txt" || src == "package:user.ps1");
        assert_eq!(!o["sha256"].is_null(), hashed, "{o}");
        if hashed {
            assert_eq!(o["sha256"].as_str().unwrap().len(), 64);
        }
    }
    // Exactly one lab\data, one caches\shared and one caches\<identity_key> root path.
    let dsts: Vec<String> = ops(&v).into_iter().map(|o| o.2).collect();
    assert_eq!(dsts.iter().filter(|d| *d == "R:lab\\data").count(), 1);
    assert_eq!(dsts.iter().filter(|d| *d == "R:caches\\shared").count(), 1);
    assert_eq!(dsts.iter().filter(|d| **d == format!("R:caches\\{key}")).count(), 1);
    assert!(dsts.iter().any(|d| d == "R:input\\menu.txt"));
    assert_eq!(flags(&v), ["IDENTITY_DIFFERS_FROM_PLAYER", "SEED_SELECTED_NEWEST", "SEED_FREEROAM_UNCHECKED"]);
    // WRITE_FIXED shows its content in full.
    let w = v["ops"].as_array().unwrap().iter().find(|o| o["op"] == "WRITE_FIXED").unwrap();
    assert_eq!(w["content"], mbench_lab::plan::MENU_TXT);
    assert_eq!(w["size"], mbench_lab::plan::MENU_TXT.len());
    // Only the kept OptiScaler proxy and the Agility folder are copied.
    let copied: Vec<&str> = v["ops"].as_array().unwrap().iter().filter(|o| o["op"] == "COPY").filter_map(|o| o["src"].as_str()).collect();
    assert!(copied.contains(&"package:bin\\dxgi.dll") && copied.contains(&"package:bin\\D3D12\\D3D12Core.dll"));
    assert!(!copied.iter().any(|c| c.ends_with("version.dll") || c.ends_with("winmm.dll") || c.contains("mods")));
}

/// 6' + 6: rule selection from a fake BUILD.txt.
#[test]
fn rule_selection_from_build_txt() {
    for (commit, rule, assumed) in [("cd23ba3", "rc.1", false), ("d61fde2", "rc.1", true), ("0000000", "rc.1", true), ("491a9eb2", "head", false)] {
        let f = fake(commit);
        let v = plan_json(&f, &args(&f));
        assert_eq!(v["rule_version"], rule, "{commit}");
        assert_eq!(flags(&v).contains(&s("MANIFEST_RULE_ASSUMED")), assumed, "{commit}");
    }
    let f = fake("cd23ba3");
    tk::put(&f.pkg, "BUILD.txt", "larp v0.0.1 - Windows x64\r\n");
    let v = plan_json(&f, &args(&f));
    assert_eq!((v["rule_version"].as_str().unwrap(), flags(&v).contains(&s("MANIFEST_RULE_ASSUMED"))), ("rc.1", true));
    // Under the HEAD rule the places are not part of the identity and not "different".
    let f = fake("491a9eb2");
    let v = plan_json(&f, &args(&f));
    let keys: Vec<&str> = v["preflight"]["player_vs_lab"].as_array().unwrap().iter().map(|d| d["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["LARP_PIPELINE_CACHE_DIR"], "the places are exempt; the per-identity cache dir is not");
}

/// 7': preflight on a fake tree.
#[test]
fn preflight() {
    let f = fake("cd23ba3");
    let v = plan_json(&f, &args(&f));
    assert_eq!(v["rule_version"], "rc.1");
    assert!(!flags(&v).contains(&s("MANIFEST_RULE_ASSUMED")));
    let keys: Vec<&str> = v["preflight"]["player_vs_lab"].as_array().unwrap().iter().map(|d| d["key"].as_str().unwrap()).collect();
    for k in ["LARP_DATA_DIR", "LARP_CACHE_DIR", "LARP_INPUT_SCRIPT", "LARP_PIPELINE_CACHE_DIR"] {
        assert!(keys.contains(&k), "{k} in {keys:?}");
    }
    assert!(flags(&v).contains(&s("IDENTITY_DIFFERS_FROM_PLAYER")));
    assert_eq!(v["preflight"]["stable_across_launches"], true);
    let blobs: Vec<(&str, &str)> = v["identity"]["affects_blobs"].as_array().unwrap().iter().map(|p| (p[0].as_str().unwrap(), p[1].as_str().unwrap())).collect();
    assert!(blobs.contains(&("LARP_PROMPTS", "keys")), "{blobs:?}");
    // Lab paths are placeholders, never raw paths; the pipeline dir is not circular.
    assert!(blobs.contains(&("LARP_PIPELINE_CACHE_DIR", "<R>\\caches\\<IDENTITY>")));
    assert!(blobs.contains(&("LARP_DATA_DIR", "<R>\\lab\\data")));
    assert_eq!(v["preflight"]["parity_unknown"], false);
    // A user.ps1 line the grammar cannot reproduce gives PARITY_UNKNOWN.
    tk::put(&f.pkg, "user.ps1", "$env:LARP_PROMPTS = 'keys'\r\n$env:LARP_X = \"$(Get-Date)\"\r\n");
    let v = plan_json(&f, &args(&f));
    assert!(flags(&v).contains(&s("PARITY_UNKNOWN")));
    assert_eq!(v["preflight"]["parity_unknown"], true);
}

/// S4-11: two lab roots, one identity key; the key never reads its own output.
#[test]
fn identity_key_does_not_depend_on_lab_root() {
    let f = fake("cd23ba3");
    let a = plan_json(&f, &args(&f));
    let mut a2 = args(&f);
    a2.lab_root = Some(f.root().join("elsewhere").join("deeper"));
    let b = plan_json(&f, &a2);
    assert_eq!(a["identity"]["identity_key"], b["identity"]["identity_key"]);
    assert_eq!(a["identity"], b["identity"]);
    // The key changes with the identity (a different larp.exe).
    tk::put(&f.pkg, "bin/larp.exe", b"another build");
    let c = plan_json(&f, &args(&f));
    assert_ne!(a["identity"]["identity_key"], c["identity"]["identity_key"]);
    // The key function is a private fn over a tuple with no key field.
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/plan.rs")).unwrap();
    let from = src.find("struct KeyTuple").unwrap();
    let tuple = &src[from..from + src[from..].find("\n}").unwrap()];
    assert!(!tuple.contains("identity_key") && !tuple.contains("key:"));
}

fn log_line(msg: &str) -> String {
    format!("2026-12-09T10:00:00.000000Z  INFO larp_hle::modules::dstorage::store: {msg}\n")
}

/// 7'': the dstorage baseline comes from a synthetic S2 line, through mbench_logs.
#[test]
fn dstorage_baseline_from_synthetic_log() {
    let f = fake("cd23ba3");
    let v = plan_json(&f, &args(&f));
    assert!(v["dstorage_baseline"].is_null(), "empty log");
    tk::put(&f.pkg, "logs/play.log", log_line("dstorage store: read dir=D:\\Synthetic\\place entries=12345 mb=1 cap_gb=1 bad_records=0"));
    let o = run(&f, &args(&f), u64::MAX / 2);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["dstorage_baseline"], 12345);
    assert!(!o.stdout.contains("Synthetic"), "the dir= value never appears");
    let human = run(&f, &Args { json: false, ..args(&f) }, u64::MAX / 2).stdout;
    assert!(human.contains("baseline entries 12345") && !human.contains("Synthetic"));
    let private = run(&f, &Args { include_private: true, ..args(&f) }, u64::MAX / 2).stdout;
    assert!(!private.contains("Synthetic"));
    // Other lines only, and no log at all.
    tk::put(&f.pkg, "logs/play.log", log_line("something else entirely"));
    assert!(plan_json(&f, &args(&f))["dstorage_baseline"].is_null());
    gone(&f, &f.pkg.join("logs").join("play.log"));
    assert!(plan_json(&f, &args(&f))["dstorage_baseline"].is_null());
}

/// 8': required bytes are within 5% of the explicit sum x 1.10; cold drops the dstorage terms.
#[test]
fn required_bytes() {
    let f = fake("cd23ba3");
    let v = plan_json(&f, &args(&f));
    let sum_of = |op: &str, under: &str| -> u64 { v["ops"].as_array().unwrap().iter().filter(|o| o["op"] == op && o["src"].as_str().unwrap_or("").starts_with(under)).map(|o| o["size"].as_u64().unwrap()).sum() };
    let slot = sum_of("COPY", "package:bin") + sum_of("COPY", "package:BUILD") + sum_of("COPY", "package:user");
    let cache_copy = 2_000_000 + 1_500_000;
    let snapshot = 3_000_000 + 1_000_000 + 100_000;
    let seeds: u64 = ["blob of SARC0016", "blob of Player", "blob of SettingsProfileSettings", "[Graphics]\r\nupscaler=dlss\r\n", "<settings/>"].iter().map(|x| x.len() as u64).sum();
    let near = |got: u64, expect: f64| assert!((got as f64 - expect).abs() <= expect * 0.05, "{got} vs {expect}");
    near(v["disk"]["required_bytes"].as_u64().unwrap(), (slot + seeds + cache_copy + snapshot * 2) as f64 * 1.10);
    let mut cold = args(&f);
    cold.dstorage = DstorageMode::Cold;
    let c = plan_json(&f, &cold);
    near(c["disk"]["required_bytes"].as_u64().unwrap(), (slot + seeds + cache_copy) as f64 * 1.10);
    assert_eq!(c["dstorage_policy"], "cold");
    let names: Vec<String> = ops(&c).into_iter().map(|o| o.0).collect();
    assert!(!names.iter().any(|n| n == "SNAPSHOT_SEED" || n == "RESTORE"));
    assert!(c["per_launch"].as_array().unwrap().iter().all(|l| !l.as_str().unwrap().contains("RESTORE")));
    let human = run(&f, &Args { json: false, ..cold }, u64::MAX / 2).stdout;
    assert!(human.contains("DSTORAGE_POLICY=cold"));
    assert_eq!(v["dstorage_policy"], "snapshot");
}

/// 8a: a fake free-space provider below the requirement gives DISK_SPACE_LOW and exit 5, plan still printed.
#[test]
fn disk_space_low_exit_5() {
    let f = fake("cd23ba3");
    let o = run(&f, &args(&f), 1_000);
    assert_eq!(o.code, 5, "{}", o.stderr);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["disk"]["verdict"], "DISK_SPACE_LOW");
    assert_eq!(v["disk"]["free_bytes"], 1_000);
    assert!(!v["ops"].as_array().unwrap().is_empty());
    let need = v["disk"]["required_bytes"].as_u64().unwrap();
    assert_eq!(run(&f, &args(&f), need).code, 0);
    assert_eq!(run(&f, &args(&f), need - 1).code, 5);
}

/// 5 and S4-13: lab-root rules.
#[test]
fn root_rules() {
    let f = fake("cd23ba3");
    let code = |root: &std::path::Path| {
        let mut a = args(&f);
        a.lab_root = Some(root.to_path_buf());
        let o = run(&f, &a, u64::MAX / 2);
        (o.code, o.stderr.trim().to_string(), o.stdout)
    };
    let refused = |root: &std::path::Path, why: &str| {
        let (c, e, out) = code(root);
        assert_eq!((c, e.as_str()), (3, format!("error: {why}").as_str()), "{root:?}");
        assert!(out.is_empty(), "nothing is planned");
    };
    let r = f.root();
    for p in ["larpbench", "Larp\\x", "LARP-lab"] {
        refused(&r.join(p), "LAB_ROOT_HAS_LARP");
    }
    refused(&f.la.join("larp"), "LAB_ROOT_HAS_LARP");
    refused(&f.pkg.join("lab"), "LAB_ROOT_PROTECTED");
    refused(&f.pkg, "LAB_ROOT_PROTECTED");
    refused(r, "LAB_ROOT_PROTECTED");
    // R that would contain a protected %LOCALAPPDATA%\larp* folder.
    tk::mkdir(&f.la, "larp-data");
    refused(&f.la, "LAB_ROOT_PROTECTED");
    // UNC and device paths: the path validator.
    refused(std::path::Path::new("\\\\server\\share\\lab"), "LAB_ROOT_INVALID");
    refused(std::path::Path::new("\\\\?\\C:\\lab"), "LAB_ROOT_INVALID");
    refused(std::path::Path::new("relative\\lab"), "LAB_ROOT_INVALID");
    // R under a junction.
    let real = tk::mkdir(r, "realdir");
    let link = r.join("link");
    tk::junction(&link, &real);
    refused(&link.join("lab"), "LAB_ROOT_REPARSE");
    // A junction that points inside the package: still REPARSE (the local check runs first).
    let inside = r.join("injunction");
    tk::junction(&inside, &f.pkg);
    refused(&inside.join("lab"), "LAB_ROOT_REPARSE");
    // S4-13: an ancestor that holds a package is protected even when not listed.
    let copy = tk::mkdir(r, "pkgcopy");
    tk::put(&copy, "bin/larp.exe", "x");
    refused(&copy.join("sub").join("R"), "LAB_ROOT_PROTECTED");
    gone(&f, &copy.join("bin").join("larp.exe"));
    assert_eq!(code(&copy.join("sub").join("R")).0, 0, "no longer a package");
    tk::put(&copy, "game-dir.txt", "x");
    refused(&copy.join("sub").join("R"), "LAB_ROOT_PROTECTED");
    // An ordinary root is accepted and is not created.
    let ok = r.join("fine").join("lbench-lab-test");
    assert_eq!(code(&ok).0, 0);
    assert!(!ok.exists() && !r.join("fine").exists());
}

/// The package is not a package; no package to find.
#[test]
fn package_not_found_exit_2() {
    let f = fake("cd23ba3");
    let mut a = args(&f);
    a.package = Some(f.root().join("nothing-here"));
    let o = run(&f, &a, 1 << 40);
    assert_eq!((o.code, o.stderr.as_str()), (2, "error: PACKAGE_NOT_FOUND\n"));
}

/// PV-S4-1: seed refusals and the missing-file flag.
#[test]
fn seed_rules() {
    let f = fake("cd23ba3");
    let fail = |f: &Fake, why: &str| {
        let o = run(f, &args(f), 1 << 40);
        assert_eq!((o.code, o.stderr.trim()), (3, format!("error: {why}").as_str()));
        assert!(o.stdout.is_empty());
    };
    // Tie: the two story containers have the same mtime.
    tk::set_mtime(&save_dir(&f.pkg, "SARC0015", 1), at(T0 + 60));
    fail(&f, "SEED_AMBIGUOUS");
    // A higher version folder wins inside a container: v3 is used, not v2.
    tk::set_mtime(&save_dir(&f.pkg, "SARC0015", 1), at(T0));
    tk::put(&save_dir(&f.pkg, "SARC0016", 3), "0", "newer blob");
    tk::set_mtime(&save_dir(&f.pkg, "SARC0016", 3), at(T0 + 90));
    let v = plan_json(&f, &args(&f));
    assert!(ops(&v).iter().any(|o| o.0 == "SEED_COPY" && o.1.ends_with(&format!("{}\\v3", container("SARC0016")))));
    assert!(!ops(&v).iter().any(|o| o.1.ends_with("\\v2")));
    // A wrong FNV suffix: the container is skipped and flagged.
    let wrong = save_dir(&f.pkg, "SARC0016", 3).parent().unwrap().to_path_buf();
    tk::mv(&wrong, &wrong.with_file_name("SARC0016~0000000000000000"));
    let v = plan_json(&f, &args(&f));
    assert!(flags(&v).contains(&s("SEED_CONTAINER_UNKNOWN")));
    assert!(!flags(&v).contains(&s("SEED_SELECTED_NEWEST")), "one candidate left");
    // No story container at all.
    tk::mv(save_dir(&f.pkg, "SARC0015", 1).parent().unwrap(), &f.root().join("moved-away"));
    fail(&f, "SEED_NONE");
    // A second service-config folder: the layout is unknown.
    let f = fake("cd23ba3");
    tk::mkdir(&f.pkg.join("data").join("7952987A").join("saves").join("0009000000000001"), "another-scid");
    fail(&f, "SEED_LAYOUT_UNKNOWN");
    // Missing settings files and Player: flagged, not a refusal.
    let f = fake("cd23ba3");
    gone(&f, &f.pkg.join("data/7952987A/storage/settings/settings.xml"));
    gone(&f, &f.pkg.join("data/7952987A/settings.ini"));
    let v = plan_json(&f, &args(&f));
    assert!(flags(&v).contains(&s("SEED_FILE_MISSING")));
    assert_eq!(ops(&v).iter().filter(|o| o.0 == "SEED_COPY").count(), 3);
}

/// Acceptance 3: mbench-lab never refers to the output module (`mbench_detect::out`) and has no `out::` path.
#[test]
fn no_out_module_reference() {
    // Needles are assembled so this file does not contain them literally.
    let a = ["mbench_detect", "::", "out"].concat();
    let b = ["mbench_core", "::", "out"].concat();
    let bare = ["out", "::"].concat();
    let mut files = Vec::new();
    fn walk(d: &std::path::Path, v: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, v);
            } else if p.extension().is_some_and(|x| x == "rs") {
                v.push(p);
            }
        }
    }
    walk(std::path::Path::new(env!("CARGO_MANIFEST_DIR")), &mut files);
    assert!(files.len() >= 6);
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap();
        for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
            assert!(!l.contains(&a) && !l.contains(&b), "{}:{}", p.display(), i + 1);
            let mut from = 0;
            while let Some(k) = l[from..].find(&bare) {
                let at = from + k;
                let prev = l[..at].chars().next_back();
                assert!(prev.is_some_and(|c| c.is_alphanumeric() || c == '_'), "{}:{}: bare out path", p.display(), i + 1);
                from = at + 1;
            }
        }
    }
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    assert!(!toml.contains("tempfile"));
}

/// 9' at library level: the fake tree's paths appear in neither output, including the private-only block.
#[test]
fn outputs_hold_no_paths() {
    let f = fake("cd23ba3");
    for json in [true, false] {
        let o = run(&f, &Args { json, ..args(&f) }, 1 << 40);
        assert_eq!(o.code, 0, "{}", o.stderr);
        let low = o.stdout.to_lowercase().replace('/', "\\");
        for p in [f.root(), &f.la, &f.pkg] {
            let p = p.to_string_lossy().to_lowercase();
            assert!(!low.contains(&p), "path {p} in output");
        }
        let tmp = f.root().file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(!low.contains(&tmp));
        assert!(!low.contains("c:\\users"));
        let o = run(&f, &Args { json, include_private: true, ..args(&f) }, 1 << 40);
        assert!(o.stdout.to_lowercase().replace("\\\\", "\\").contains(&f.pkg.to_string_lossy().to_lowercase()), "--include-private adds the package path");
    }
    assert_eq!(DstorageMode::Snapshot as u8, 0);
}

/// The FNV-1a-64 reference vectors (the tests above build container names with the crate's own hash).
#[test]
fn fnv1a64_reference_vectors() {
    assert_eq!(mbench_lab::plan::fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(mbench_lab::plan::fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    // A real container folder of the install.
    assert_eq!(mbench_lab::plan::container_name("SARC0015~f3ad35e1a05a7da0").as_deref(), Some("SARC0015"));
}

/// A junction at `data` or `cache` (or below) is refused, never followed out of the package.
#[test]
fn junctions_in_seed_and_cache_paths_are_refused() {
    for rel in ["data", "cache", "cache/dstorage", "data/7952987A/saves"] {
        let f = fake("cd23ba3");
        let target = f.root().join("ext");
        let p = f.pkg.join(rel.replace('/', "\\"));
        tk::mv(&p, &target);
        tk::junction(&p, &target);
        let o = run(&f, &args(&f), 1 << 40);
        assert_eq!(o.code, 3, "{rel}: {}", o.stderr);
        assert!(o.stdout.is_empty(), "{rel}: nothing is planned");
    }
}

/// A junction at ANY intermediate level of a planned source path is refused with PACKAGE_REPARSE (exit 3),
/// no op references anything outside the package, and the fake tree is byte-identical afterwards.
#[test]
fn junction_at_every_intermediate_level_is_refused() {
    let scid = format!("data/7952987A/saves/0009000000000001/{SCID}");
    let sarc = format!("{scid}/{}", container("SARC0016"));
    let levels = [
        "data/7952987A".to_string(),
        "data/7952987A/storage".to_string(),
        "data/7952987A/storage/settings".to_string(),
        "data/7952987A/saves/0009000000000001".to_string(),
        scid.clone(),
        sarc.clone(),
        format!("{sarc}/v2"),
        format!("{scid}/{}", container("Player")),
        format!("{scid}/{}/v1", container("Player")),
        "cache".to_string(),
        "cache/dstorage".to_string(),
        "cache/images".to_string(),
        "cache/pipelines".to_string(),
        "cache/shaders".to_string(),
    ];
    for rel in &levels {
        let f = fake("cd23ba3");
        let ext = f.root().join("ext");
        let p = f.pkg.join(rel.replace('/', "\\"));
        tk::mv(&p, &ext);
        tk::junction(&p, &ext);
        let before = (tk::snapshot(&f.pkg), tk::snapshot(&ext));
        let o = run(&f, &args(&f), 1 << 40);
        assert_eq!(o.code, 3, "{rel}: {}", o.stderr);
        assert!(o.stderr.contains("PACKAGE_REPARSE"), "{rel}: {}", o.stderr);
        assert!(o.stdout.is_empty(), "{rel}: nothing is planned, so no op names a path outside the package");
        assert_eq!((tk::snapshot(&f.pkg), tk::snapshot(&ext)), before, "{rel}: tree untouched");
    }
}

/// The identity key includes the in-slot d3d12 candidates' mtimes (whole seconds). Fakes built a
/// second apart would differ in the key, so keys compared across fakes pin them.
fn pinned_d3d12_mtimes(f: Fake) -> Fake {
    for rel in ["bin/D3D12/D3D12Core.dll", "bin/D3D12/d3d12.dll"] {
        tk::set_mtime(&f.pkg.join(rel), at(T0));
    }
    f
}

/// S4 carry-over (§11, S5-24): identity sources behind a junction inside the package are never read.
#[test]
fn s4_carry_over_identity_sources_behind_junctions() {
    // (a) bin\D3D12 is a junction to an outside folder holding D3D12Core.dll.
    let f = fake("cd23ba3");
    let ext = f.root().join("ext-d3d12");
    tk::put(&ext, "D3D12Core.dll", vec![9u8; 4321]);
    tk::put(&ext, "d3d12.dll", vec![9u8; 4321]);
    let slot = f.pkg.join("bin").join("D3D12");
    tk::mv(&slot, &f.root().join("old-d3d12"));
    tk::junction(&slot, &ext);
    // The slot walk does not refuse this junction, so the identity read itself must not follow it.
    let o = run(&f, &args(&f), u64::MAX / 2);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    for c in v["identity"]["d3d12"].as_array().unwrap() {
        assert_eq!(c["path_class"], "not-in-slot", "{c}");
        assert!(c["size"].is_null() && c["mtime"].is_null(), "{c}");
    }
    assert!(flags(&v).contains(&s("IDENTITY_SOURCE_REPARSE")));
    assert!(!o.stdout.contains("4321"));

    // (b) logs is a junction to an outside folder whose play.log holds a DstorageStore line.
    let f = pinned_d3d12_mtimes(fake("cd23ba3"));
    let ext = f.root().join("ext-logs");
    tk::put(&ext, "play.log", log_line("dstorage store: read dir=D:\\Synthetic\\place entries=777 mb=1 cap_gb=1 bad_records=0"));
    let logs = f.pkg.join("logs");
    tk::mv(&logs, &f.root().join("old-logs"));
    tk::junction(&logs, &ext);
    let v = plan_json(&f, &args(&f));
    assert!(v["dstorage_baseline"].is_null(), "baseline read through a junction");
    assert!(flags(&v).contains(&s("IDENTITY_SOURCE_REPARSE")));

    // (d) the identity key with the logs junction equals the key with that source absent, and does
    // not change with the junction target's contents.
    let key_junction = v["identity"]["identity_key"].clone();
    tk::put(&ext, "play.log", log_line("dstorage store: read dir=D:\\Other entries=999 mb=1 cap_gb=1 bad_records=0"));
    assert_eq!(plan_json(&f, &args(&f))["identity"]["identity_key"], key_junction);
    let g = pinned_d3d12_mtimes(fake("cd23ba3"));
    gone(&g, &g.pkg.join("logs").join("play.log"));
    let vg = plan_json(&g, &args(&g));
    assert_eq!(vg["identity"]["identity_key"], key_junction);
    assert!(!flags(&vg).contains(&s("IDENTITY_SOURCE_REPARSE")), "absent is not reparse");
}
