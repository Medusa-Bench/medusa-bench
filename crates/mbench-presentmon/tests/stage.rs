// SPDX-License-Identifier: GPL-3.0-or-later
//! S5b step 3: `cmd::prepare_out` runs `acl::check_pm_out_dir` before any
//! staging folder exists (R4-1, R4-A2, R4-A3, R4-A6), SEC5-7 on the out dir,
//! and the S5-7 privacy check of the NEEDS_PERMISSION text.

use mbench_core::privacy::{NeedleKind, Needles};
use mbench_detect::guard::protected_roots;
use mbench_detect::scan::HostEnv;
use mbench_presentmon::cmd::{build, prepare_out, Mode, OutChoice, Req, StageErr, CSV_NAME};
use mbench_presentmon::etw::SessionName;
use mbench_presentmon::perm::NEEDS_PERMISSION_MESSAGE;
use mbench_testkit::{self as tk, AuRight};
use std::path::{Path, PathBuf};

fn standin() -> (tk::TempDir, HostEnv, Vec<PathBuf>) {
    let t = tk::protected_local_temp();
    let env = HostEnv { local_appdata: Some(t.path().to_path_buf()), ..HostEnv::default() };
    let roots = protected_roots(&env, None);
    (t, env, roots)
}

fn staging_entries(dir: &Path) -> usize {
    tk::walk(dir).iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".staging-"))).count()
}

#[test]
fn default_out_dir_success_path() {
    let (t, env, roots) = standin();
    let p = prepare_out(OutChoice::Default, &roots, &env).unwrap_or_else(|e| panic!("{e:?}"));
    let pm = t.path().join("mbench").join("pm");
    assert_eq!(mbench_detect::guard::resolve(&p.out_dir), mbench_detect::guard::resolve(&pm));
    assert_eq!(p.csv.file_name().unwrap(), CSV_NAME);
    assert_eq!(p.csv.parent().unwrap(), p.staging.staging_dir());
    assert!(!p.csv.exists(), "lbench never creates the CSV itself");
    assert_eq!(staging_entries(t.path()), 1);
    // The prepared path feeds the argument vector unchanged.
    let s = SessionName::new_mbench(std::process::id(), 1);
    let v = build(&Req { mode: Mode::SelfTest, own_pid: std::process::id(), csv: &p.csv, session: &s }).unwrap();
    assert_eq!(v[3], p.csv.as_os_str());
    // A second run while the first one's staging is present refuses (R4-1).
    let again = prepare_out(OutChoice::Default, &roots, &env).unwrap_err();
    assert_eq!(again.code(), "PM_STAGING_LEFTOVER");
    assert!(p.staging.discard());
    assert_eq!(staging_entries(t.path()), 0);
}

/// R4-A2: a weak pre-existing `lbench\pm` refuses before staging.
#[test]
fn r4_a2_weak_out_dir_refused_before_staging() {
    for right in [AuRight::AddSubdirectory, AuRight::Delete] {
        let (t, env, roots) = standin();
        let pm = tk::mkdir_user_owned(t.path(), "mbench\\pm");
        tk::grant_authenticated_users(&pm, right);
        let e = prepare_out(OutChoice::Default, &roots, &env).err().unwrap_or_else(|| panic!("{right:?} accepted"));
        assert_eq!(e, StageErr::OutDirWeakAcl { level: 0 }, "{right:?}");
        assert_eq!((e.code(), e.exit()), ("PM_OUT_DIR_WEAK_ACL", 3));
        assert_eq!(staging_entries(t.path()), 0, "{right:?}: staging created");
    }
}

/// R4-A3: weak ancestor (default kind: `mbench` with DELETE_CHILD; explicit
/// kind: the parent of `--out` with DELETE).
#[test]
fn r4_a3_weak_ancestor_refused_before_staging() {
    let (t, env, roots) = standin();
    tk::mkdir_user_owned(t.path(), "mbench\\pm");
    let lb = t.path().join("mbench");
    tk::grant_authenticated_users(&lb, AuRight::DeleteChild);
    let e = prepare_out(OutChoice::Default, &roots, &env).unwrap_err();
    assert_eq!(e, StageErr::OutDirWeakAcl { level: 1 });
    assert!(e.message().starts_with("the folder 1 levels above it"));
    assert_eq!(staging_entries(t.path()), 0);

    let (t, env, roots) = standin();
    let parent = tk::mkdir(t.path(), "parent");
    let out = tk::mkdir(t.path(), "parent\\out");
    tk::grant_authenticated_users(&parent, AuRight::Delete);
    let e = prepare_out(OutChoice::Explicit(&out), &roots, &env).unwrap_err();
    assert_eq!(e, StageErr::OutDirWeakAcl { level: 1 });
    assert_eq!(staging_entries(t.path()), 0);
}

/// R4-A6: a planted `.staging-x` in the `lbench\pm` stand-in.
#[test]
fn r4_a6_planted_staging_leftover() {
    let (t, env, roots) = standin();
    tk::mkdir_user_owned(t.path(), "mbench\\pm");
    tk::mkdir(t.path(), "mbench\\pm\\.staging-x");
    let e = prepare_out(OutChoice::Default, &roots, &env).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_STAGING_LEFTOVER", 3));
    assert!(e.message().contains(".staging-x") && !e.message().contains(":\\"));
    assert!(t.path().join("mbench\\pm\\.staging-x").is_dir(), "never deleted");
    assert_eq!(staging_entries(t.path()), 1);
}

#[test]
fn explicit_out_rules() {
    let (t, env, roots) = standin();
    let e = prepare_out(OutChoice::Explicit(&t.path().join("absent")), &roots, &env).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_OUT_DIR_MISSING", 2));
    assert!(!t.path().join("absent").exists(), "explicit --out is never created");
    let out = tk::mkdir(t.path(), "ok");
    let p = prepare_out(OutChoice::Explicit(&out), &roots, &env).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(p.staging.discard());
    assert!(!t.path().join("mbench").exists(), "explicit --out creates no default folder");
}

/// SEC5-7: a non-ASCII out folder (U+FF02, `é`) is refused before a staging
/// folder exists, so nothing reaches PresentMon.
#[test]
fn sec5_7_non_ascii_out_dir() {
    for name in ["q\u{FF02}x", "caf\u{e9}"] {
        let (t, env, roots) = standin();
        let out = tk::mkdir(t.path(), name);
        let e = prepare_out(OutChoice::Explicit(&out), &roots, &env).unwrap_err();
        assert_eq!(e, StageErr::PathNotAscii, "{name}");
        assert_eq!((e.code(), e.exit()), ("PM_PATH_NOT_ASCII", 2));
        assert_eq!(staging_entries(t.path()), 0);
        let env2 = HostEnv { local_appdata: Some(out.clone()), ..HostEnv::default() };
        let e = prepare_out(OutChoice::Default, &protected_roots(&env2, None), &env2).unwrap_err();
        assert_eq!(e, StageErr::PathNotAscii);
        assert!(!out.join("mbench").exists(), "nothing created under a non-ASCII local app data");
    }
}

/// S5-7: the NEEDS_PERMISSION text passes the privacy self-test with this
/// host's identity needles.
#[test]
fn s5_7_needs_permission_text_is_private() {
    let mut n = Needles::base();
    if let Some(u) = std::env::var_os("USERNAME") {
        n.add(NeedleKind::Username, &u.to_string_lossy());
    }
    if let Some(p) = std::env::var_os("USERPROFILE") {
        n.add(NeedleKind::UserProfile, &p.to_string_lossy());
    }
    if let Some(s) = mbench_presentmon::acl::current_user_sid() {
        n.add(NeedleKind::UserSid, &s);
    }
    assert!(n.identity_complete());
    assert!(n.self_test(NEEDS_PERMISSION_MESSAGE.as_bytes()).is_empty());
}
