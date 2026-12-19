// SPDX-License-Identifier: GPL-3.0-or-later
//! Self-update end to end with a local fake release in a temp folder (no
//! network, throwaway keys): stage a signed release into a dummy install,
//! copy the staged helper (the REAL built `mbench-fetch.exe`) into a private
//! folder, start it hash-checked with `update apply` while a stand-in
//! launcher is still running, and check the switch: the new files in place,
//! the old release kept one step back, no journal or staging left, the
//! sequence recorded, the result line written. A second run of the same
//! manifest is refused (rollback) and changes nothing.

use mbench_testkit as tk;
use mbench_update::sig::testkey::TestKey;
use mbench_update::stage::{self, Install};
use mbench_update::zipread::testzip::{build, Spec};
use std::path::{Path, PathBuf};
use std::time::Duration;

const OLD: [(&str, &[u8]); 5] = [
    ("MedusaBench.exe", b"MZ old launcher"),
    ("README.txt", b"old readme\r\n"),
    ("app/mbench.exe", b"MZ old runner"),
    ("app/mbench-fetch.exe", b"MZ old helper"),
    ("app/old-only.txt", b"only in the old release"),
];

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = tk::walk(dir).into_iter().filter(|p| p.is_file()).map(|p| (p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap())).collect();
    v.sort();
    v
}

fn live(root: &Path) -> Vec<(String, Vec<u8>)> {
    snapshot(root).into_iter().filter(|(p, _)| !p.starts_with(".update/")).collect()
}

fn signed_release(key: &TestKey, sequence: u64, version: &str, files: &[(String, Vec<u8>)]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let zip = build(&files.iter().map(|(p, d)| Spec::file(&format!("MedusaBench/{p}"), d)).collect::<Vec<_>>());
    let list: Vec<serde_json::Value> = files.iter().map(|(p, d)| serde_json::json!({"path": p, "size": d.len(), "sha256": mbench_update::hex(&mbench_update::sha256(d))})).collect();
    let v = serde_json::json!({
        "schema": "mbench-signed-update/1",
        "sequence": sequence,
        "version": version,
        "build_tag": format!("v{version}"),
        "published_at": "2026-12-20T12:00:00Z",
        "zip": {"url": format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/v{version}/MedusaBench-{version}-windows.zip"), "size": zip.len(), "sha256": mbench_update::hex(&mbench_update::sha256(&zip))},
        "root": "MedusaBench",
        "files": list,
    });
    let manifest = serde_json::to_vec_pretty(&v).unwrap();
    let sig = key.sign_file(&manifest);
    (manifest, sig, zip)
}

/// Start the private helper copy with `update apply` and wait for it.
fn run_helper(helper: &Path, sha: &[u8; 32], root: &Path, record: &Path, manifest_sha: &[u8; 32], launcher_sha: &str, wait_pid: u32) -> u32 {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let args = vec![
        "update".into(),
        "apply".into(),
        "--install".into(),
        s(root),
        "--record".into(),
        s(record),
        "--manifest-sha256".into(),
        mbench_update::hex(manifest_sha),
        "--launcher-sha256".into(),
        launcher_sha.to_string(),
        "--wait-pid".into(),
        wait_pid.to_string(),
    ];
    let pid = mbench_update::launch::start_verified(helper, &args, helper.parent().unwrap(), sha, false).expect("helper started");
    assert!(mbench_update::procs::wait_for_pid(pid, Duration::from_secs(300)), "helper finished");
    pid
}

#[test]
fn a_real_switch_of_a_dummy_install_with_the_built_helper() {
    let t = tk::temp();
    let root = t.path().join("Tools").join("MedusaBench");
    for (p, d) in OLD {
        tk::put(&root, p, d);
    }
    let record: PathBuf = tk::mkdir(t.path(), "la").join("mbench").join("update");
    let helper_bytes = std::fs::read(env!("CARGO_BIN_EXE_mbench-fetch")).expect("built mbench-fetch.exe");
    let mut new: Vec<(String, Vec<u8>)> = vec![
        ("MedusaBench.exe".into(), b"MZ new launcher".to_vec()),
        ("README.txt".into(), b"new readme\r\n".to_vec()),
        ("app/mbench.exe".into(), b"MZ new runner".to_vec()),
        ("app/mbench-fetch.exe".into(), helper_bytes),
        ("app/packs/v02/scene.toml".into(), vec![b'p'; 4096]),
        ("app/licenses/LICENSE.txt".into(), b"licence text".to_vec()),
    ];
    new.sort();
    let key = TestKey::generate();
    let (manifest, sig, zip) = signed_release(&key, 7, "9.9.9", &new);
    let inst = Install::at(&root).unwrap();

    // The launcher's side: stage (signature, rollback, zip and every file checked).
    let staged = stage::prepare(&inst, &manifest, &sig, &zip, std::slice::from_ref(&key.public), env!("CARGO_PKG_VERSION"), &record).expect("staged");
    let old_sorted: Vec<(String, Vec<u8>)> = {
        let mut v: Vec<(String, Vec<u8>)> = OLD.iter().map(|(p, d)| (p.to_string(), d.to_vec())).collect();
        v.sort();
        v
    };
    assert_eq!(live(&root), old_sorted, "staging never touches live files");
    let (helper, helper_sha) = stage::private_helper(&staged, &record).expect("private helper copy");
    assert!(Install::of_helper(&helper).is_err(), "the private copy is outside the install folder");
    let (launcher_sha, _) = mbench_detect::fsread::sha256_file(&root.join("MedusaBench.exe"), None).unwrap();

    // A stand-in launcher still running when the helper starts: it must wait for it.
    let mut sleeper = std::process::Command::new(r"C:\Windows\System32\ping.exe").args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().expect("stand-in launcher");
    let started = std::time::Instant::now();
    run_helper(&helper, &helper_sha, &root, &record, &staged.manifest_sha256, &launcher_sha, sleeper.id());
    let _ = sleeper.wait();
    assert!(started.elapsed() >= Duration::from_millis(1500), "the helper waited for the stand-in launcher");

    // The switch happened.
    assert_eq!(live(&root), new, "the new release is in place, exactly the signed list");
    let previous = inst.previous_dir();
    assert_eq!(snapshot(&previous), old_sorted, "the old release is kept one step back");
    for p in [inst.journal(), inst.aside_dir(), inst.staged_dir(), inst.staged_manifest(), inst.staged_sig()] {
        assert!(!p.exists(), "{} left behind", p.display());
    }
    let st = mbench_update::state::load(&record).unwrap();
    assert_eq!(st.installed.get(&mbench_update::state::install_key(&root)), Some(&7));
    assert_eq!(mbench_update::state::take_result(&record).as_deref(), Some("OK 9.9.9"));

    // Replaying the same signed update into the same folder is refused (rollback).
    let again = stage::prepare(&inst, &manifest, &sig, &zip, std::slice::from_ref(&key.public), env!("CARGO_PKG_VERSION"), &record).unwrap_err();
    assert_eq!(again.code, "UPDATE_ROLLBACK");
    assert_eq!(live(&root), new);
}

#[test]
fn the_helper_refuses_a_staging_that_changed_after_the_launcher_checked_it() {
    let t = tk::temp();
    let root = t.path().join("MedusaBench");
    for (p, d) in OLD {
        tk::put(&root, p, d);
    }
    let record: PathBuf = tk::mkdir(t.path(), "la").join("mbench").join("update");
    let helper_bytes = std::fs::read(env!("CARGO_BIN_EXE_mbench-fetch")).unwrap();
    let new: Vec<(String, Vec<u8>)> = vec![
        ("MedusaBench.exe".into(), b"MZ new launcher".to_vec()),
        ("app/mbench.exe".into(), b"MZ new runner".to_vec()),
        ("app/mbench-fetch.exe".into(), helper_bytes),
    ];
    let key = TestKey::generate();
    let (manifest, sig, zip) = signed_release(&key, 1, "9.9.9", &new);
    let inst = Install::at(&root).unwrap();
    let staged = stage::prepare(&inst, &manifest, &sig, &zip, std::slice::from_ref(&key.public), env!("CARGO_PKG_VERSION"), &record).unwrap();
    let (helper, helper_sha) = stage::private_helper(&staged, &record).unwrap();
    // A file planted into the staging folder after the launcher's check.
    tk::put(&staged.dir, "app/evil.dll", "MZ");
    // Wait on a pid that has already ended (this test's helper wait returns at once).
    let mut done = std::process::Command::new(r"C:\Windows\System32\ping.exe").args(["-n", "1", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
    let _ = done.wait();
    run_helper(&helper, &helper_sha, &root, &record, &staged.manifest_sha256, &"0".repeat(64), done.id());
    let line = mbench_update::state::take_result(&record).unwrap();
    assert!(line.starts_with("REFUSED UPDATE_FILE_MISMATCH"), "{line}");
    let mut old_sorted: Vec<(String, Vec<u8>)> = OLD.iter().map(|(p, d)| (p.to_string(), d.to_vec())).collect();
    old_sorted.sort();
    assert_eq!(live(&root), old_sorted, "nothing was switched");
    // A wrong manifest hash is refused too.
    tk::rmfile(&staged.dir.join("app").join("evil.dll"));
    run_helper(&helper, &helper_sha, &root, &record, &[0u8; 32], &"0".repeat(64), done.id());
    assert!(mbench_update::state::take_result(&record).unwrap().starts_with("REFUSED UPDATE_FILE_MISMATCH"));
    assert_eq!(live(&root), old_sorted);
}

/// F1, helper side: a folder whose earlier switch stopped right after the old
/// `app\` was moved aside (no `app\` left, so it is not in the release shape)
/// is recovered by the built helper, which then does the switch.
#[test]
fn the_helper_recovers_a_folder_left_without_its_app_folder_then_switches() {
    let t = tk::temp();
    let root = t.path().join("MedusaBench");
    for (p, d) in OLD {
        tk::put(&root, p, d);
    }
    let record: PathBuf = tk::mkdir(t.path(), "la").join("mbench").join("update");
    let helper_bytes = std::fs::read(env!("CARGO_BIN_EXE_mbench-fetch")).unwrap();
    let mut new: Vec<(String, Vec<u8>)> = vec![
        ("MedusaBench.exe".into(), b"MZ new launcher".to_vec()),
        ("README.txt".into(), b"new readme\r\n".to_vec()),
        ("app/mbench.exe".into(), b"MZ new runner".to_vec()),
        ("app/mbench-fetch.exe".into(), helper_bytes),
    ];
    new.sort();
    let key = TestKey::generate();
    let (manifest, sig, zip) = signed_release(&key, 1, "9.9.9", &new);
    let inst = Install::at(&root).unwrap();
    let staged = stage::prepare(&inst, &manifest, &sig, &zip, std::slice::from_ref(&key.public), env!("CARGO_PKG_VERSION"), &record).unwrap();
    let (helper, helper_sha) = stage::private_helper(&staged, &record).unwrap();
    let stop = mbench_update::switch::Point::Aside("app".into());
    assert_eq!(mbench_update::switch::switch(&inst, &staged.manifest, &mut |p| *p != stop).unwrap_err().code, "UPDATE_INTERRUPTED");
    assert!(Install::at(&root).is_err() && root.join("MedusaBench.exe").is_file(), "no app folder, the launcher name is there");
    let mut done = std::process::Command::new(r"C:\Windows\System32\ping.exe").args(["-n", "1", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
    let _ = done.wait();
    run_helper(&helper, &helper_sha, &root, &record, &staged.manifest_sha256, &"0".repeat(64), done.id());
    assert_eq!(mbench_update::state::take_result(&record).as_deref(), Some("OK 9.9.9"));
    assert_eq!(live(&root), new);
    assert!(!inst.journal().exists());
}
