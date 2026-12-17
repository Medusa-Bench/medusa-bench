// SPDX-License-Identifier: GPL-3.0-or-later
//! S-GENERIC (G3): the generic launch block is a pure compiled function;
//! goldens for `vespera.exe` with all slots and with two optional slots
//! missing, both validators, and the refusals.

use mbench_runtime::compat::{self, GENERIC_SLOTS};

fn all() -> Vec<String> {
    let mut v: Vec<String> = GENERIC_SLOTS.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

fn golden(name: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join(name);
    std::fs::read_to_string(&p).expect("golden file").replace("\r\n", "\n").trim_end().to_string()
}

#[test]
fn golden_all_slots() {
    let j = compat::generic_block_json("vespera.exe", &all()).unwrap();
    if std::env::var_os("MBENCH_PRINT_GOLDEN").is_some() {
        println!("ALL={j}");
    }
    assert_eq!(j, golden("generic-vespera-all.json"));
}

#[test]
fn golden_two_slots_missing() {
    let s: Vec<String> = all().into_iter().filter(|s| s != "PROMPTS" && s != "TRAINER").collect();
    let j = compat::generic_block_json("vespera.exe", &s).unwrap();
    if std::env::var_os("MBENCH_PRINT_GOLDEN").is_some() {
        println!("TWO={j}");
    }
    assert_eq!(j, golden("generic-vespera-two-missing.json"));
}

/// Everything but exe, exe_names, runtime_profile and absent slots equals
/// the larpcity block; both blocks pass the standalone validator.
#[test]
fn only_the_named_fields_differ_from_larpcity() {
    let rows = compat::launcher_profiles();
    let base = compat::effective_launch_block(rows.iter().find(|p| p.id == "larpcity").unwrap()).unwrap();
    let mut g = compat::generic_block("vespera.exe", &all()).unwrap();
    compat::validate_standalone_block(&g).unwrap();
    compat::validate_standalone_block(&base).unwrap();
    assert_eq!(g.exe, "bin\\vespera.exe");
    assert_eq!(g.exe_names, vec!["vespera.exe".to_string()]);
    assert_eq!(g.runtime_profile, "generic-larp");
    g.exe = base.exe.clone();
    g.exe_names = base.exe_names.clone();
    g.runtime_profile = base.runtime_profile.clone();
    assert_eq!(g, base);
    assert_eq!(mbench_runtime::runtime_profile_for("generic-larp").unwrap().id.as_str(), "larp");
}

#[test]
fn refusals() {
    let req: Vec<String> = ["CACHE_DIR", "DATA_DIR", "INPUT_SCRIPT", "NO_MODS"].iter().map(|s| s.to_string()).collect();
    assert!(compat::generic_block("vespera.exe", &req).is_some());
    for r in ["CACHE_DIR", "DATA_DIR", "INPUT_SCRIPT", "NO_MODS"] {
        let s: Vec<String> = req.iter().filter(|x| *x != r).cloned().collect();
        assert!(compat::generic_block("vespera.exe", &s).is_none(), "{r}");
    }
    let mut dup = req.clone();
    dup.push("DATA_DIR".into());
    assert!(compat::generic_block("vespera.exe", &dup).is_none());
    let mut unk = req.clone();
    unk.push("GAME_DIR".into());
    assert!(compat::generic_block("vespera.exe", &unk).is_none());
    for n in ["larp.exe", "Vespera.exe", "vespera", "a b.exe", "..\\x.exe", "x/y.exe", ".exe", &format!("{}.exe", "a".repeat(45))] {
        assert!(compat::generic_block(n, &req).is_none(), "{n}");
    }
}

/// S-GENERIC v2: the block of a renamed family (`clancy`) is a pure function of (stem, exe,
/// slots); larp's block is unchanged; the R2 exe rule and the R1/R3 stem rule refuse.
#[test]
fn golden_clancy_family() {
    let j = compat::generic_block_json_for("clancy", "clancy.exe", &all()).unwrap();
    if std::env::var_os("MBENCH_PRINT_GOLDEN").is_some() {
        println!("CLANCY={j}");
    }
    assert_eq!(j, golden("generic-clancy-all.json"));
    assert_eq!(compat::generic_block_json_for("larp", "vespera.exe", &all()), compat::generic_block_json("vespera.exe", &all()), "larp unchanged");
    let b = compat::generic_block_for("clancy", "clancy.exe", &all()).unwrap();
    compat::validate_standalone_block(&b).unwrap();
    assert_eq!((b.env_prefix.as_str(), b.env.no_mods.as_deref(), b.banner.as_str()), ("CLANCY_", Some("CLANCY_NO_MODS"), "clancy"));
    assert_eq!(b.log.meter_targets, ["clancy_gpu", "clancy_hle"]);
    assert_eq!(b.log.crash_prefixes, ["clancy"]);
    assert!(compat::generic_block_for("clancy", "vespera.exe", &all()).is_none(), "R2: the exe is named after the family");
    for st in ["processor", "dotnet", "steam", "Clancy", "abc", "a23456789012345678", "con", "larpcity", "generic"] {
        assert!(compat::generic_block_for(st, &format!("{}.exe", st.to_ascii_lowercase()), &all()).is_none(), "{st}");
    }
    for d in compat::GENERIC_STEM_DENY {
        assert!(compat::ENGINE_STEM_DENY.contains(d), "{d}");
        assert!(!compat::engine_stem_ok(d), "{d}");
    }
    assert!(compat::engine_stem_ok("larp") && compat::engine_stem_ok("clancy") && compat::engine_stem_ok("vodka2"));
}
