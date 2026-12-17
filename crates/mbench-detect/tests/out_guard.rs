// SPDX-License-Identifier: GPL-3.0-or-later
//! S0-8 (`out`) and S0-9 (`guard`, SEC-F2). Fake trees in temp dirs only.

use mbench_detect::fsread::sha256_file;
use mbench_detect::guard::{check_target, protected_roots, GuardErr};
use mbench_detect::out::{create_staging, OutErr};
use mbench_detect::scan::HostEnv;
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

fn listing(root: &Path) -> Vec<(String, String)> {
    fn walk(d: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        let mut es: Vec<_> = std::fs::read_dir(d).unwrap().flatten().collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                out.push((format!("{rel}\\"), String::new()));
                walk(&p, root, out);
            } else {
                out.push((rel, sha256_file(&p, None).unwrap().0));
            }
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v
}

/// A fake package `<tmp>\Larp Package Long\` and an unrelated `<tmp>\out\`.
fn fake() -> (tk::TempDir, PathBuf, PathBuf, Vec<PathBuf>) {
    let t = tk::temp();
    let pkg = tk::mkdir(t.path(), "Larp Package Long");
    tk::put(&pkg, "bin\\larp.exe", b"MZ");
    tk::put(&pkg, "BUILD.txt", b"larp v1\n");
    tk::mkdir(&pkg, "data");
    tk::mkdir(&pkg, "cache");
    let out = tk::mkdir(t.path(), "out");
    let roots = protected_roots(&HostEnv::default(), Some(&pkg));
    (t, pkg, out, roots)
}

#[test]
fn promote_moves_files_and_never_replaces() {
    let (_t, _pkg, out, roots) = fake();
    let mut st = create_staging(&out, &roots).unwrap();
    st.write("run.json", b"{}").unwrap();
    st.write("scenes/a1.json", b"[1]").unwrap();
    let p = st.promote().unwrap();
    assert_eq!(p.files.len(), 2);
    assert!(p.staging_removed);
    assert_eq!(std::fs::read(out.join("run.json")).unwrap(), b"{}");
    assert_eq!(std::fs::read(out.join("scenes").join("a1.json")).unwrap(), b"[1]");
    assert!(!listing(&out).iter().any(|(n, _)| n.contains(".staging")));

    // A destination that exists at promote: error, existing file unchanged.
    let before = sha256_file(&out.join("run.json"), None).unwrap().0;
    let mut st = create_staging(&out, &roots).unwrap();
    st.write("other.json", b"x").unwrap();
    st.write("run.json", b"different").unwrap();
    assert_eq!(st.promote().unwrap_err(), OutErr::DestinationExists("run.json".into()));
    assert_eq!(sha256_file(&out.join("run.json"), None).unwrap().0, before);
    assert!(!out.join("other.json").exists(), "nothing is moved when any destination exists");
}

#[test]
fn bad_names_are_refused() {
    let (_t, _pkg, out, roots) = fake();
    let mut st = create_staging(&out, &roots).unwrap();
    for bad in ["nul", "con.json", "report.", ".x", "../x.json", "a\\b.json", "A.json", "scenes/sub/x.json", "other/x.json", "x"] {
        assert_eq!(st.write(bad, b"x").unwrap_err(), OutErr::BadName, "{bad}");
    }
    st.write("ok.json", b"1").unwrap();
    assert_eq!(st.write("ok.json", b"2").unwrap_err(), OutErr::Io, "create_new: no overwrite in staging");
    assert!(st.discard());
}

#[test]
fn discard_leaves_out_byte_identical_and_spares_planted_files() {
    let (_t, _pkg, out, roots) = fake();
    tk::put(&out, "keep.txt", b"keep");
    let before = listing(&out);
    let mut st = create_staging(&out, &roots).unwrap();
    st.write("run.json", b"{}").unwrap();
    st.write("scenes/a1.json", b"[]").unwrap();
    assert!(st.discard());
    assert_eq!(listing(&out), before);

    let mut st = create_staging(&out, &roots).unwrap();
    st.write("run.json", b"{}").unwrap();
    let planted = tk::put(st.staging_dir(), "planted.txt", b"not ours");
    let dir = st.staging_dir().to_path_buf();
    assert!(!st.discard(), "staging cannot be removed while something else is in it");
    assert!(planted.exists(), "a planted file survives discard");
    assert!(!dir.join("run.json").exists(), "our own file is gone");
}

#[test]
fn leftover_staging_makes_the_next_run_refuse() {
    let (_t, _pkg, out, roots) = fake();
    let st = create_staging(&out, &roots).unwrap();
    let dir = st.staging_dir().to_path_buf();
    drop(st); // a crash: the staging folder stays
    assert!(dir.exists());
    assert_eq!(create_staging(&out, &roots).err(), Some(OutErr::StagingExists));
}

#[test]
fn staging_swapped_for_a_junction_is_refused_before_any_write() {
    let (t, _pkg, out, roots) = fake();
    let elsewhere = tk::mkdir(t.path(), "elsewhere");
    let mut st = create_staging(&out, &roots).unwrap();
    let dir = st.staging_dir().to_path_buf();
    tk::rmdir(&dir);
    tk::junction(&dir, &elsewhere);
    assert_eq!(st.write("run.json", b"{}").unwrap_err(), OutErr::StagingTampered);
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing was written through the junction");
}

#[test]
fn out_dir_must_exist_and_unc_is_refused() {
    let (t, _pkg, _out, roots) = fake();
    assert_eq!(create_staging(&t.path().join("nope"), &roots).err(), Some(OutErr::OutDirMissing));
    assert!(matches!(create_staging(Path::new("\\\\server\\share\\x"), &roots).err(), Some(OutErr::Guard(GuardErr::Invalid(_)))));
}

#[test]
fn s0_9_out_dirs_aliasing_the_package_are_refused() {
    let (t, pkg, out, roots) = fake();
    assert!(check_target(&out, &roots).is_ok(), "an unrelated folder is fine");
    assert!(check_target(&out.join("sub").join("deeper"), &roots).is_ok(), "not-yet-existing children are fine");

    let name = pkg.file_name().unwrap().to_string_lossy().into_owned();
    let parent = pkg.parent().unwrap();
    let mut forms: Vec<(String, PathBuf)> = vec![
        ("<pkg>.\\x".into(), PathBuf::from(format!("{}.\\x", pkg.display()))),
        ("<parent>\\.\\<pkg>\\x".into(), parent.join(".").join(&name).join("x")),
        ("<pkg> (trailing space)".into(), PathBuf::from(format!("{} \\x", pkg.display()))),
        ("<pkg> itself".into(), pkg.clone()),
        ("<pkg>\\data".into(), pkg.join("data")),
        ("<pkg>\\newdir".into(), pkg.join("newdir")),
        ("parent of the pkg".into(), parent.to_path_buf()),
    ];
    // Mixed-case package path.
    let mixed: String = pkg.to_string_lossy().chars().enumerate().map(|(i, c)| if i % 2 == 0 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
    forms.push(("mixed case".into(), PathBuf::from(&mixed).join("x")));
    // 8.3 short form of the package folder (needs 8.3 names on this volume).
    match short_form(&pkg) {
        Some(s) => forms.push(("8.3 short".into(), s.join("x"))),
        None => eprintln!("note: 8.3 names are not enabled on this volume; short-form case skipped"),
    }
    for (what, f) in forms {
        let r = check_target(&f, &roots);
        assert!(r.is_err(), "{what} accepted: {}", f.display());
    }
    let _ = t;
}

fn short_form(p: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: NUL-terminated input, output buffer length passed.
    let n = unsafe { GetShortPathNameW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    let s = std::ffi::OsString::from_wide(&buf[..n]);
    (n > 0 && Path::new(&s) != p).then(|| PathBuf::from(s))
}

#[test]
fn s0_9_a_package_above_out_is_refused_with_no_package_detected() {
    let (t, pkg, _out, _roots) = fake();
    let no_roots: Vec<PathBuf> = protected_roots(&HostEnv::default(), None);
    assert!(no_roots.is_empty());
    let out = pkg.join("deep").join("out");
    assert_eq!(check_target(&out, &no_roots).unwrap_err(), GuardErr::HoldsPackage);
    // game-dir.txt alone is enough too.
    let other = tk::mkdir(t.path(), "g");
    tk::put(&other, "game-dir.txt", b"D:\\x\n");
    assert_eq!(check_target(&other.join("o"), &no_roots).unwrap_err(), GuardErr::HoldsPackage);
}

#[test]
fn reparse_ancestors_and_dot_forms_are_refused() {
    let (t, _pkg, out, roots) = fake();
    let link = t.path().join("link");
    tk::junction(&link, &out);
    assert_eq!(check_target(&link.join("x"), &roots).unwrap_err(), GuardErr::Reparse);
    assert_eq!(check_target(&t.path().join(".").join("out"), &roots).unwrap_err(), GuardErr::DotComponent);
    assert_eq!(check_target(&t.path().join("out."), &roots).unwrap_err(), GuardErr::TrailingDotOrSpace);
    assert!(matches!(check_target(Path::new("relative\\x"), &roots), Err(GuardErr::Invalid(_))));
    assert!(matches!(check_target(&t.path().join("a").join("nul"), &roots), Err(GuardErr::Invalid(_))));
}

#[test]
fn protected_roots_cover_launcher_and_larp_localappdata() {
    let t = tk::temp();
    let local = tk::mkdir(t.path(), "Local");
    tk::mkdir(&local, "LarpStuff");
    let env = HostEnv { local_appdata: Some(local.clone()), ..HostEnv::default() };
    let roots = protected_roots(&env, None);
    assert!(roots.iter().any(|r| r.ends_with("LarpStuff")));
    assert!(roots.iter().any(|r| r.ends_with("VIctory-7900XTX")), "H03 launcher roots are included even when absent");
    assert_eq!(check_target(&local.join("larpstuff").join("x"), &roots).unwrap_err(), GuardErr::Protected);
    assert_eq!(check_target(&local, &roots).unwrap_err(), GuardErr::Protected, "a parent of a protected root");
}

/// S3 carry-over 2: the staging folder is swapped for a junction (its real
/// content moved aside) between `write` and `discard`. `discard` must delete
/// nothing: not the same-named files behind the junction, not the moved files.
#[test]
fn discard_after_staging_swapped_for_a_junction_deletes_nothing() {
    let (t, _pkg, out, roots) = fake();
    let mut st = create_staging(&out, &roots).unwrap();
    st.write("run.json", b"{}").unwrap();
    st.write("scenes/a1.json", b"[]").unwrap();
    let dir = st.staging_dir().to_path_buf();
    let aside = t.path().join("aside");
    tk::mv(&dir, &aside);
    let elsewhere = tk::mkdir(t.path(), "elsewhere");
    tk::put(&elsewhere, "run.json", b"victim");
    tk::put(&elsewhere, "scenes\\a1.json", b"victim too");
    tk::junction(&dir, &elsewhere);
    let (before_else, before_aside) = (tk::snapshot(&elsewhere), tk::snapshot(&aside));
    assert!(!st.discard(), "a tampered staging folder is reported, not removed");
    assert_eq!(tk::snapshot(&elsewhere), before_else, "nothing behind the junction was deleted");
    assert_eq!(tk::snapshot(&aside), before_aside, "nothing was deleted from the moved folder either");
}

/// S3 carry-over 2: `--out` itself is swapped for a junction to a decoy that
/// holds a same-named staging folder. The staging path's last component still
/// looks like a plain folder; only the final-path check catches it.
#[test]
fn discard_after_out_dir_swapped_for_a_junction_deletes_nothing() {
    let (t, _pkg, out, roots) = fake();
    let mut st = create_staging(&out, &roots).unwrap();
    st.write("run.json", b"{}").unwrap();
    let name = st.staging_dir().file_name().unwrap().to_os_string();
    tk::mv(&out, &t.path().join("out-real"));
    let decoy = tk::mkdir(t.path(), "decoy");
    tk::put(&decoy.join(&name), "run.json", b"decoy file");
    tk::junction(&out, &decoy);
    let before = tk::snapshot(&decoy);
    let real_before = tk::snapshot(&t.path().join("out-real"));
    assert!(!st.discard());
    assert_eq!(tk::snapshot(&decoy), before, "the decoy's same-named file survives");
    assert_eq!(tk::snapshot(&t.path().join("out-real")), real_before);
}
