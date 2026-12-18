// SPDX-License-Identifier: GPL-3.0-or-later
//! S5b binary tests for `mbench pm check` and `mbench pm self-test` against
//! the real pinned exe (skipped when `MBENCH_PRESENTMON` is unset): S5-6,
//! S5-10, SEC5-5 (CTRL_BREAK leaves no `mbench-` session), S5-25b. The child's
//! `%LOCALAPPDATA%` is a protected stand-in, so nothing is created in the
//! user's real local app data. The only attach target is mbench itself.

use mbench_presentmon::etw;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn real_exe() -> Option<PathBuf> {
    std::env::var_os("MBENCH_PRESENTMON").map(PathBuf::from)
}

fn cmd(args: &[&str], local: Option<&Path>) -> Command {
    let mut c = Command::new(exe());
    c.args(["pm"]).args(args);
    if let Some(l) = local {
        c.env("LOCALAPPDATA", l);
    }
    c
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&o.stdout)))
}

fn ours(pid: u32) -> Vec<String> {
    // The prefix the product creates (`mbench-`; `lbench-` is only the legacy listing prefix).
    let p = format!("{}{pid}-", etw::SESSION_PREFIX);
    etw::list_mbench().unwrap_or_default().into_iter().filter(|n| n.starts_with(&p)).collect()
}

#[test]
fn pm_check_without_exe_is_exit_2() {
    let o = cmd(&["check", "--json"], None).env_remove("MBENCH_PRESENTMON").output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(json(&o)["verify"]["code"], "PM_EXE_NOT_CONFIGURED");
}

/// S5-6: this PC's non-elevated token is permitted through Performance Log
/// Users; `pm check` starts no process and lists sessions read-only.
#[test]
fn s5_6_pm_check_real() {
    let Some(pm) = real_exe() else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let o = cmd(&["check", "--json"], None).env("MBENCH_PRESENTMON", &pm).output().unwrap();
    let j = json(&o);
    assert_eq!(o.status.code(), Some(0), "{j}");
    assert_eq!(j["perm"], "PERMITTED_PERF_LOG_USERS", "{j}");
    assert_eq!(j["elevated"], false);
    assert_eq!(j["verify"]["ok"], true);
    assert!(j["stale_sessions"].is_array());
}

/// S5-10: the real self-test exits 0 within 20 s, saw its session, leaves no
/// `mbench-<pid>-` session and no staging folder in the pm out dir stand-in.
#[test]
fn s5_10_self_test_real() {
    let Some(pm) = real_exe() else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let t = mbench_testkit::protected_local_temp();
    let start = Instant::now();
    let child = cmd(&["self-test", "--json"], Some(t.path())).env("MBENCH_PRESENTMON", &pm).stdout(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    let o = child.wait_with_output().unwrap();
    let j = json(&o);
    assert_eq!(o.status.code(), Some(0), "{j}");
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(j["state"], "OK");
    assert_eq!(j["session_seen"], true);
    assert_eq!(j["staging_removed"], true);
    assert!(ours(pid).is_empty(), "session left: {:?}", ours(pid));
    let pmdir = t.path().join("mbench").join("pm");
    assert_eq!(std::fs::read_dir(&pmdir).unwrap().count(), 0, "staging left in the pm out dir");
}

/// SEC5-5: `pm self-test` in its own process group gets CTRL_BREAK once its
/// session is running; the handler terminates the job and stops the session,
/// so afterwards no `mbench-<pid>-` session exists.
#[test]
fn sec5_5_ctrl_break_cleans_session() {
    use windows::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
    let Some(pm) = real_exe() else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let t = mbench_testkit::protected_local_temp();
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    let mut child = cmd(&["self-test"], Some(t.path()))
        .env("MBENCH_PRESENTMON", &pm)
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(10);
    while ours(pid).is_empty() && Instant::now() < deadline && child.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    if ours(pid).is_empty() {
        let _ = child.kill();
        panic!("the self-test's session was never seen running");
    }
    // SAFETY: plain call; the group id is the child's pid (its own group).
    if let Err(e) = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) } {
        let _ = child.wait();
        return eprintln!("skipped: no console for GenerateConsoleCtrlEvent ({e})");
    }
    let status = child.wait().unwrap();
    assert_ne!(status.code(), Some(0), "the self-test was interrupted");
    std::thread::sleep(Duration::from_millis(300));
    assert!(ours(pid).is_empty(), "session left after CTRL_BREAK: {:?}", ours(pid));
}

/// Read-only listing + contents of `root`, skipping `skip` (top-level names).
fn tree(root: &Path, skip: &[&str]) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn rec(d: &Path, root: &Path, skip: &[&str], out: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if d == root && skip.iter().any(|s| e.file_name() == *s) {
                continue;
            }
            let ft = e.file_type().unwrap();
            if ft.is_dir() && !ft.is_symlink() {
                out.push((p.clone(), None));
                rec(&p, root, skip, out);
            } else {
                out.push((p.clone(), std::fs::read(&p).ok()));
            }
        }
    }
    let mut v = Vec::new();
    rec(root, root, skip, &mut v);
    v.sort();
    v
}

/// S5-25b (R4-3): the before/after listing (with contents) of the repo tree
/// (without `target`), `tools\presentmon\`, a fake larp package and the
/// child's `%TEMP%` stand-in is identical across `pm check` and
/// `pm self-test`. Only the `%LOCALAPPDATA%\mbench\` stand-in may change, and
/// it ends holding exactly `lbench\pm`, empty. SEC5-1a / R4-A6: a planted
/// `.staging-x` in the child's `%TEMP%` does not block the self-test.
#[test]
fn s5_25b_no_writes_outside_pm_out_dir() {
    let Some(pm) = real_exe() else { return eprintln!("skipped: MBENCH_PRESENTMON unset") };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let tools = pm.parent().unwrap().to_path_buf();
    let t = mbench_testkit::protected_local_temp();
    let la = mbench_testkit::mkdir(t.path(), "la");
    let tmp = mbench_testkit::mkdir(t.path(), "tmp");
    mbench_testkit::mkdir(&tmp, ".staging-x");
    let pkg = mbench_testkit::mkdir(t.path(), "pkg");
    mbench_testkit::put(&pkg, "bin\\larp.exe", b"MZ fake");
    mbench_testkit::put(&pkg, "game-dir.txt", b"x");
    let snap = || (tree(&repo, &["target"]), tree(&tools, &[]), tree(&pkg, &[]), tree(&tmp, &[]));
    let before = snap();
    for args in [&["check", "--json"][..], &["self-test", "--json"][..]] {
        let o = cmd(args, Some(&la)).env("MBENCH_PRESENTMON", &pm).env("TEMP", &tmp).env("TMP", &tmp).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&o.stdout));
        let after = snap();
        assert!(before.0 == after.0, "repo tree changed by {args:?}");
        assert!(before.1 == after.1, "tools\\presentmon changed by {args:?}");
        assert!(before.2 == after.2, "fake package changed by {args:?}");
        assert!(before.3 == after.3, "%TEMP% stand-in changed by {args:?}");
    }
    let rel: Vec<String> = mbench_testkit::walk(&la).iter().map(|p| p.strip_prefix(&la).unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(rel, ["mbench", "mbench\\pm"]);
}
