// SPDX-License-Identifier: GPL-3.0-or-later
//! S5b step 1 (SEC5-1a out side, SEC5-3b, R4-1, R4-A1, R4-A6): the pm out dir,
//! protected staging and child-written files. Stand-ins live under
//! `%LOCALAPPDATA%\lbench-test\` (testkit `protected_local_temp`), never `%TEMP%`.

use mbench_detect::guard::protected_roots;
use mbench_detect::out::{create_staging, create_staging_protected, current_user_sid, ensure_out_dir, read_dir_acl, OutErr};
use mbench_detect::scan::HostEnv;
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

const SYSTEM: &str = "S-1-5-18";

fn rels(root: &Path) -> Vec<String> {
    tk::walk(root).iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned()).collect()
}

/// A `%LOCALAPPDATA%` stand-in, its env struct, the default pm out dir path and roots.
fn standin() -> (tk::TempDir, HostEnv, PathBuf, Vec<PathBuf>) {
    let t = tk::protected_local_temp();
    let env = HostEnv { local_appdata: Some(t.path().to_path_buf()), ..HostEnv::default() };
    let dir = t.path().join("mbench").join("pm");
    let roots = protected_roots(&env, None);
    (t, env, dir, roots)
}

/// SEC5-3b / R4-A1 read-back conditions.
fn assert_protected(p: &Path, user: &str) {
    let a = read_dir_acl(p).unwrap_or_else(|| panic!("acl of {}", p.display()));
    assert!(a.dacl_protected, "SE_DACL_PROTECTED on {}", p.display());
    assert_eq!(a.inherited_aces, 0, "no INHERITED_ACE on {}", p.display());
    assert_eq!(a.other_aces, 0);
    assert!(!a.null_dacl);
    let mut sids = a.allow_sids.clone();
    sids.sort();
    let mut want = vec![user.to_string(), SYSTEM.to_string()];
    want.sort();
    assert_eq!(sids, want, "allow ACEs on {}", p.display());
    assert_eq!(a.owner.as_deref(), Some(user), "owner of {}", p.display());
}

/// R4-A1 (and the SEC5-1a "creates exactly lbench\pm" check).
#[test]
fn ensure_out_dir_creates_exactly_mbench_pm_protected() {
    let (t, env, dir, roots) = standin();
    let user = current_user_sid().unwrap();
    let got = ensure_out_dir(&dir, &roots, &env).unwrap();
    assert_eq!(got.file_name().unwrap(), "pm");
    assert_eq!(rels(t.path()), vec!["mbench".to_string(), "mbench\\pm".to_string()]);
    assert_protected(&t.path().join("mbench"), &user);
    assert_protected(&dir, &user);
    // Second run: existing, owned, plain; nothing re-permissioned or added.
    let before = (read_dir_acl(&dir), read_dir_acl(&t.path().join("mbench")));
    ensure_out_dir(&dir, &roots, &env).unwrap();
    assert_eq!(rels(t.path()).len(), 2);
    assert_eq!((read_dir_acl(&dir), read_dir_acl(&t.path().join("mbench"))), before);
}

#[test]
fn ensure_out_dir_creates_nothing_else() {
    let (t, env, _dir, roots) = standin();
    for other in [t.path().join("mbench").join("other"), t.path().join("x").join("pm"), t.path().join("mbench"), t.path().join("mbench").join("pm").join("sub")] {
        assert_eq!(ensure_out_dir(&other, &roots, &env), Err(OutErr::NotDefaultOutDir), "{}", other.display());
    }
    // %LOCALAPPDATA% itself is never created.
    let gone = HostEnv { local_appdata: Some(t.path().join("nope")), ..HostEnv::default() };
    assert_eq!(ensure_out_dir(&t.path().join("nope").join("mbench").join("pm"), &roots, &gone), Err(OutErr::OutDirMissing));
    assert_eq!(ensure_out_dir(&t.path().join("pm"), &roots, &HostEnv::default()), Err(OutErr::OutDirMissing));
    assert!(rels(t.path()).is_empty());
}

#[test]
fn existing_component_must_be_a_plain_folder() {
    // `mbench` is a file.
    let (t, env, dir, roots) = standin();
    tk::put(t.path(), "mbench", b"x");
    assert_eq!(ensure_out_dir(&dir, &roots, &env), Err(OutErr::OutDirNotOwned));
    assert_eq!(rels(t.path()), vec!["mbench".to_string()]);
    // `pm` is a junction to another folder: refused, nothing made behind it.
    let (t, env, dir, roots) = standin();
    let elsewhere = tk::mkdir(t.path(), "elsewhere");
    tk::mkdir(t.path(), "mbench");
    tk::junction(&dir, &elsewhere);
    assert!(ensure_out_dir(&dir, &roots, &env).is_err());
    assert!(rels(&elsewhere).is_empty());
}

/// SEC5-3b: the protected staging folder reads back protected; an ordinary
/// (report) staging folder is unchanged.
#[test]
fn protected_staging_dacl() {
    let (_t, env, dir, roots) = standin();
    let user = current_user_sid().unwrap();
    let out = ensure_out_dir(&dir, &roots, &env).unwrap();
    let st = create_staging_protected(&out, &roots).unwrap();
    assert_protected(st.staging_dir(), &user);
    assert!(st.discard());
    let st = create_staging(&out, &roots).unwrap();
    assert!(!read_dir_acl(st.staging_dir()).unwrap().dacl_protected, "report staging keeps inheritance");
    assert!(st.discard());
    assert!(rels(&out).is_empty());
}

/// R4-A6: a planted `.staging-x` in the pm out dir gives PM_STAGING_LEFTOVER
/// and is never deleted.
#[test]
fn leftover_is_refused_and_kept() {
    let (_t, env, dir, roots) = standin();
    let out = ensure_out_dir(&dir, &roots, &env).unwrap();
    let planted = tk::put(&out, ".staging-x\\a.txt", b"x");
    let e = create_staging_protected(&out, &roots).err().unwrap();
    assert_eq!(e, OutErr::StagingLeftover(".staging-x".into()));
    assert_eq!(e.pm_code(), Some("PM_STAGING_LEFTOVER"));
    assert!(!e.cleanup_sentence().unwrap().contains(&*out.to_string_lossy()));
    assert!(planted.exists());
    assert_eq!(rels(&out), vec![".staging-x".to_string(), ".staging-x\\a.txt".to_string()]);
}

fn pm_out() -> (tk::TempDir, PathBuf, Vec<PathBuf>) {
    let (t, env, dir, roots) = standin();
    let out = ensure_out_dir(&dir, &roots, &env).unwrap();
    (t, out, roots)
}

/// SEC5-1a: `--keep-csv` promotes exactly `capture.csv`.
#[test]
fn kept_external_reaches_out_alone() {
    let (_t, out, roots) = pm_out();
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"Application,ProcessID\n"); // the child
    st.seal_check().unwrap();
    let p = st.promote_with(&["capture.csv"]).unwrap();
    assert!(p.staging_removed);
    assert_eq!(rels(&out), vec!["capture.csv".to_string()]);
    assert_eq!(std::fs::read(out.join("capture.csv")).unwrap(), b"Application,ProcessID\n");
}

/// SEC5-1a: without `--keep-csv` (or on discard) the CSV and the staging go.
#[test]
fn unkept_external_is_deleted() {
    let (_t, out, roots) = pm_out();
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"x");
    st.seal_check().unwrap();
    assert!(st.promote_with(&[]).unwrap().staging_removed);
    assert!(rels(&out).is_empty());

    // A child that wrote capture.csv then failed: the caller discards.
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"x");
    assert!(st.discard());
    assert!(rels(&out).is_empty());

    // A child that wrote nothing: seal passes, discard is clean.
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    st.seal_check().unwrap();
    assert!(st.discard());
    assert!(rels(&out).is_empty());
}

/// SEC5-1a: `extra.bin` gives PM_STAGING_UNEXPECTED; it survives discard.
#[test]
fn unexpected_entries_are_counted_not_deleted() {
    let (_t, out, roots) = pm_out();
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"x");
    tk::put(st.staging_dir(), "extra.bin", b"y");
    tk::mkdir(st.staging_dir(), "sub");
    let e = st.seal_check().unwrap_err();
    assert_eq!(e, OutErr::StagingUnexpected { count: 2 });
    assert_eq!(e.pm_code(), Some("PM_STAGING_UNEXPECTED"));
    let dir = st.staging_dir().to_path_buf();
    assert!(!st.discard());
    assert!(dir.join("extra.bin").exists() && dir.join("sub").exists());
    assert!(!dir.join("capture.csv").exists());

    // A folder named like the expected file is not a plain file.
    let (_t, out, roots) = pm_out();
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::mkdir(st.staging_dir(), "capture.csv");
    assert_eq!(st.seal_check().unwrap_err(), OutErr::StagingUnexpected { count: 1 });
    assert_eq!(st.promote_with(&["capture.csv"]).unwrap_err(), OutErr::ExternalMissing("capture.csv".into()));
}

#[test]
fn expect_external_names_and_promote_errors() {
    let (_t, out, roots) = pm_out();
    let mut st = create_staging_protected(&out, &roots).unwrap();
    for bad in ["other.csv", "summary.json", "Capture.csv", "capture.csv/x", "nul"] {
        assert_eq!(st.expect_external(bad).unwrap_err(), OutErr::BadName, "{bad}");
    }
    st.expect_external("capture.csv").unwrap();
    assert_eq!(st.expect_external("capture.csv").unwrap_err(), OutErr::BadName, "twice");
    assert_eq!(st.write("capture.csv", b"x").unwrap_err(), OutErr::BadName, "written over an external name");
    // Kept but never written: refused, staging discarded, nothing in --out.
    assert_eq!(st.promote_with(&["capture.csv"]).unwrap_err(), OutErr::ExternalMissing("capture.csv".into()));
    assert!(rels(&out).is_empty());

    // Present before the child runs: refused.
    let mut st = create_staging_protected(&out, &roots).unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"planted");
    assert_eq!(st.expect_external("capture.csv").unwrap_err(), OutErr::StagingTampered);

    // An existing destination: nothing moved, staging discarded.
    let (_t, out, roots) = pm_out();
    tk::put(&out, "capture.csv", b"old");
    let mut st = create_staging_protected(&out, &roots).unwrap();
    st.expect_external("capture.csv").unwrap();
    tk::put(st.staging_dir(), "capture.csv", b"new");
    assert_eq!(st.promote_with(&["capture.csv"]).unwrap_err(), OutErr::DestinationExists("capture.csv".into()));
    assert_eq!(rels(&out), vec!["capture.csv".to_string()]);
    assert_eq!(std::fs::read(out.join("capture.csv")).unwrap(), b"old");

    // Keeping a name that was never recorded.
    let st = create_staging_protected(&out, &roots).unwrap();
    assert_eq!(st.promote_with(&["capture.csv"]).unwrap_err(), OutErr::BadName);
    assert_eq!(rels(&out), vec!["capture.csv".to_string()]);
}

/// R4-A6 first bullet, out side: a planted `%TEMP%\.staging-x` is irrelevant,
/// because the pm out dir is never under `%TEMP%`.
#[test]
fn temp_leftover_does_not_block() {
    let tmp = tk::temp();
    tk::mkdir(tmp.path(), ".staging-x");
    let (_t, out, roots) = pm_out();
    assert!(!out.starts_with(tmp.path().parent().unwrap()));
    let st = create_staging_protected(&out, &roots).unwrap();
    assert!(st.discard());
}
