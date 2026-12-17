// SPDX-License-Identifier: GPL-3.0-or-later
//! A3/A4 writer and path checks (R1 SECV1-1, SECV11-2/-10) on a fake tree.

use super::*;
use crate::{apply, paths, RunId};

fn run_id() -> RunId {
    RunId::parse(RUN).unwrap()
}

#[test]
fn a3_apply_then_restore_is_byte_identical() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let pre = apply::read_allowlisted(&p, 0).unwrap();
    assert_eq!(pre, OPTI.as_bytes());
    let v = opti_with("xess");
    assert_eq!(apply::write_allowlisted(&p, 0, &run_id(), &v).unwrap(), crate::sha256(&v));
    assert_eq!(env.opti(), v);
    apply::write_allowlisted(&p, 0, &run_id(), &pre).unwrap();
    assert_eq!(env.opti(), OPTI.as_bytes());
    assert!(apply::stage_lookalikes(&p, None).is_empty(), "no stage file left");
}

#[test]
fn a4_hardlinked_target_refused() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    let other = mbench_testkit::temp();
    mbench_testkit::extra_link(&p.target(0), &other.path().join("elsewhere.ini"));
    let before = env.opti();
    let e = apply::write_allowlisted(&p, 0, &run_id(), &opti_with("xess")).unwrap_err();
    assert_eq!(e.code, "SWEEP_PATH_REFUSED");
    assert!(e.detail.contains("NumberOfLinks"), "{e}");
    assert_eq!(env.opti(), before);
}

#[test]
fn a4_existing_stage_file_refused_create_new() {
    let env = Env::new();
    let p = env.paths("ok", &[]);
    mbench_testkit::put(env.root.path(), &format!(r"bin\OptiScaler.ini.mbench-stage-{RUN}"), b"x");
    let e = apply::write_allowlisted(&p, 0, &run_id(), &opti_with("xess")).unwrap_err();
    assert_eq!(e.code, "SWEEP_PATH_REFUSED");
    assert!(e.detail.contains("CREATE_NEW"));
    assert_eq!(env.opti(), OPTI.as_bytes());
}

#[test]
fn a4_junction_ancestor_refused() {
    let env = Env::new();
    let real = mbench_testkit::temp();
    let moved = real.path().join("realbin");
    mbench_testkit::mv(&env.root.path().join("bin"), &moved);
    mbench_testkit::junction(&env.root.path().join("bin"), &moved);
    let p = env.paths("ok", &[]);
    assert_eq!(apply::read_allowlisted(&p, 0).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(apply::write_allowlisted(&p, 0, &run_id(), &opti_with("xess")).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(std::fs::read(moved.join("OptiScaler.ini")).unwrap(), OPTI.as_bytes());
}

#[test]
fn a4_main_check_and_path_forms() {
    // The main-install rule against an explicit root. The developer root (MBENCH_DEV_MAIN_ROOT)
    // is empty in normal builds (see the paths.rs unit test for that case).
    let main = r"C:\MedusaBenchTest\Games\main";
    let mainx = format!("{main}x");
    assert!(!paths::is_main_in(&mainx, main), "mainx is not main");
    assert!(paths::is_main_in(&format!("{main}\\x"), main));
    assert!(paths::is_main_in(&main.to_uppercase(), main));
    assert!(paths::is_main_in(&main.replace("Games", "gAMES").replace(concat!("ma", "in"), "MAIN"), main));
    assert!(paths::is_main_in(&format!(r"\\?\{main}\bin\x.ini"), main));
    assert!(paths::is_main_in(r"\\server\share\x", main), "unnormalisable counts as main");
    assert_eq!(paths::norm(r"\\?\C:\Games\X\"), Some(r"c:\games\x".to_string()));
    assert!(paths::is_under_or_eq(r"C:\GAMES\demogame\TEST\Larp\bin\x", r"C:\Games\DemoGame\test\Larp"));
    assert!(!paths::is_under_or_eq(r"C:\Games\DemoGame\test\Larp2\x", r"C:\Games\DemoGame\test\Larp"));
    // A target equal to the test root or outside it is refused before any open.
    let p = paths::Paths::for_test(std::path::Path::new(main), std::path::Path::new(r"C:\x"), std::path::Path::new(r"C:\x\t.exe"), vec![], "x");
    assert_eq!(paths::check_writable(std::path::Path::new(main), &p.test_root).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(paths::check_writable(std::path::Path::new(r"C:\elsewhere\x.ini"), &p.test_root).unwrap_err().code, "SWEEP_PATH_REFUSED");
}

#[test]
fn a4_case_variant_path_matches_final_path() {
    let env = Env::new();
    let mut p = env.paths("ok", &[]);
    p.test_root = std::path::PathBuf::from(env.root.path().display().to_string().to_uppercase());
    assert_eq!(apply::read_allowlisted(&p, 0).unwrap(), OPTI.as_bytes());
}

#[test]
fn a3_backup_rehash_fails_closed() {
    let env = Env::new();
    let f = mbench_testkit::put(env.runs.path(), "file-0", b"tampered");
    let e = apply::sync_backup(&f, &crate::sha256(OPTI.as_bytes())).unwrap_err();
    assert_eq!(e.code, "SWEEP_BACKUP_UNVERIFIED");
    let g = mbench_testkit::put(env.runs.path(), "file-1", OPTI);
    apply::sync_backup(&g, &crate::sha256(OPTI.as_bytes())).unwrap();
}

#[test]
fn a4_elevation_refused_with_canned_principal() {
    struct Elevated;
    impl crate::spawn::Principal for Elevated {
        fn elevated(&self) -> Option<bool> {
            Some(true)
        }
    }
    struct Unknown;
    impl crate::spawn::Principal for Unknown {
        fn elevated(&self) -> Option<bool> {
            None
        }
    }
    assert_eq!(crate::spawn::elevation_check(&Elevated).unwrap_err().code, "SWEEP_ELEVATED");
    assert_eq!(crate::spawn::elevation_check(&Unknown).unwrap_err().code, "SWEEP_ELEVATED");
    assert!(crate::spawn::elevation_check(&NotElevated).is_ok());
}

#[test]
fn r1_2a_powershell_path_from_system_directory() {
    let p = crate::spawn::powershell_path().unwrap();
    let s = p.to_string_lossy().to_ascii_lowercase();
    assert!(s.ends_with(r"\system32\windowspowershell\v1.0\powershell.exe"), "{s}");
    // The source never reads SystemRoot, windir or PATH.
    let src: String = include_str!("../../src/spawn.rs").lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    for bad in [concat!("System", "Root"), concat!("win", "dir"), concat!("var_os(\"PA", "TH\")")] {
        assert!(!src.contains(bad), "{bad}");
    }
}
