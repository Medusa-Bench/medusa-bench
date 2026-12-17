// SPDX-License-Identifier: GPL-3.0-or-later
//! Self-tests of the S5b test helpers (R4-2 + the S5b helper executables):
//! each helper does what the S5b tests will rely on.

use mbench_testkit::*;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn icacls(dir: &Path) -> String {
    let o = Command::new("icacls").arg(dir).output().unwrap();
    assert!(o.status.success());
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn run_fake(mode: FakePmMode, csv: Option<&[u8]>, extra_args: &[&str]) -> (tempfile::TempDir, std::process::Output) {
    let t = temp();
    let exe = fake_presentmon(t.path(), mode, csv);
    let stage = mkdir(t.path(), "stage");
    let o = Command::new(exe).arg("--output_file").arg(stage.join("capture.csv")).args(["--timed", "0"]).args(extra_args).output().unwrap();
    (t, o)
}

fn stage_names(t: &tempfile::TempDir) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(t.path().join("stage")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn helpers_build_and_exist() {
    for h in HELPERS {
        assert!(helper_exe(h).is_file());
    }
}

#[test]
fn sleeper_runs_until_killed() {
    let mut s = Sleeper::start(600);
    assert!(s.pid() > 0);
    std::thread::sleep(Duration::from_millis(300));
    assert!(s.running());
    s.kill();
    assert!(!s.running());
}

#[test]
fn fake_pm_normal_writes_default_csv() {
    let (t, o) = run_fake(FakePmMode::Normal, None, &["--session_name", "lbench-1-00000000", "--unknown_flag"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stage_names(&t), ["capture.csv"]);
    assert_eq!(std::fs::read_to_string(t.path().join("stage/capture.csv")).unwrap(), FAKE_PM_DEFAULT_CSV);
}

#[test]
fn fake_pm_custom_csv_is_written_verbatim() {
    let body = b"A,B\r\n1,2\r\n";
    let (t, o) = run_fake(FakePmMode::Normal, Some(body), &[]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(std::fs::read(t.path().join("stage/capture.csv")).unwrap(), body);
}

#[test]
fn fake_pm_extra_writes_extra_bin() {
    let (t, o) = run_fake(FakePmMode::Extra, None, &[]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stage_names(&t), ["capture.csv", "extra.bin"]);
}

#[test]
fn fake_pm_csv_then_fail_exits_nonzero() {
    let (t, o) = run_fake(FakePmMode::CsvThenFail, None, &[]);
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(stage_names(&t), ["capture.csv"]);
}

#[test]
fn fake_pm_access_denied_text() {
    let (t, o) = run_fake(FakePmMode::AccessDenied, None, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).to_lowercase().contains("access denied"));
    assert!(stage_names(&t).is_empty());
}

#[test]
fn fake_pm_never_exits() {
    let t = temp();
    let exe = fake_presentmon(t.path(), FakePmMode::NeverExits, None);
    let mut c = Command::new(exe).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(c.try_wait().unwrap().is_none(), "fake runner exited");
    c.kill().unwrap();
    c.wait().unwrap();
}

/// The session mode refuses a session name outside the `lbench-` rule
/// before any ETW call (never touches another tool's session).
#[test]
fn fake_pm_session_refuses_foreign_name() {
    let (t, o) = run_fake(FakePmMode::Session, None, &["--session_name", "PresentMon"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains(&format!("({ETW_ERR_INVALID_NAME})")), "{err}");
    assert!(stage_names(&t).is_empty());
}

/// The probe reports cwd, env, marker, child spawn, and handle inheritance;
/// positive control: a handle made inheritable IS reported as inherited.
#[test]
fn spawn_probe_reports() {
    use windows::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
    let t = temp();
    let f = std::fs::File::create(t.path().join("sentinel")).unwrap();
    let h = HANDLE(f.as_raw_handle());
    // SAFETY: a handle we own, for the life of `f`.
    unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.unwrap();
    let marker = t.path().join("marker.txt");
    let sysroot = std::env::var_os("SystemRoot").unwrap();
    let run = |sentinel: u64| {
        let o = Command::new(helper_exe("spawn-probe"))
            .current_dir(t.path())
            .env_clear()
            .env("SystemRoot", &sysroot)
            .env("TEMP", t.path())
            .arg("--sentinel")
            .arg(sentinel.to_string())
            .arg("--marker")
            .arg(&marker)
            .arg("--ignored")
            .output()
            .unwrap();
        assert!(o.status.success());
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()
    };
    let v = run(h.0 as usize as u64);
    assert_eq!(v["probe"], "lbench-spawn-probe/1");
    assert_eq!(v["sentinel_inherited"], true, "positive control: {v}");
    assert_eq!(v["marker_written"], true);
    assert!(marker.is_file());
    assert_eq!(v["child_spawn_ok"], true);
    assert_eq!(v["image_load_ok"], true);
    assert_eq!(v["in_job_ok"], true);
    assert_eq!(v["env_names"], serde_json::json!(["SystemRoot", "TEMP"]));
    let cwd = std::fs::canonicalize(v["cwd"].as_str().unwrap()).unwrap();
    assert_eq!(cwd, std::fs::canonicalize(t.path()).unwrap());
    // A handle value that is not open in the probe is reported as not inherited.
    let v = run(0x7FFF_FFF0);
    assert_eq!(v["sentinel_inherited"], false);
    drop(f);
}

#[test]
fn protected_local_temp_is_under_localappdata_without_inheritance() {
    let t = protected_local_temp();
    let la = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    assert!(t.path().starts_with(la.join("lbench-test")));
    let l = icacls(t.path());
    assert!(!l.contains("(I)"), "inherited ACE on protected_local_temp: {l}");
    let p = t.path().to_path_buf();
    drop(t);
    assert!(!p.exists());
}

#[test]
fn grant_authenticated_users_adds_one_uninherited_ace() {
    let t = protected_local_temp();
    for (i, (r, tok)) in [
        (AuRight::AddFile, "(W"),
        (AuRight::AddSubdirectory, "(AD)"),
        (AuRight::DeleteChild, "(DC)"),
        (AuRight::Delete, "(DE)"),
        (AuRight::WriteDac, "(WDAC)"),
        (AuRight::WriteOwner, "(WO)"),
    ]
    .into_iter()
    .enumerate()
    {
        let d = mkdir(t.path(), &format!("d{i}"));
        let before = icacls(&d);
        grant_authenticated_users(&d, r);
        let after = icacls(&d);
        let new: Vec<&str> = after.lines().filter(|l| !before.contains(l.trim())).collect();
        assert_eq!(new.len(), 1, "{r:?}: {after}");
        assert!(new[0].contains(tok) && !new[0].contains("(OI)") && !new[0].contains("(CI)") && !new[0].contains("(I)"), "{r:?}: {}", new[0]);
    }
}

/// Real ETW session (needs admin or Performance Log Users): gated on
/// `MBENCH_PRESENTMON`, and access denied is a recorded skip.
#[test]
fn etw_session_start_query_stop() {
    let r = EtwSession::query(&EtwSession::test_name());
    assert!(r == ETW_ERR_NOT_FOUND || r == 5, "query of an absent session: {r}");
    if std::env::var_os("MBENCH_PRESENTMON").is_none() {
        eprintln!("SKIP etw_session_start_query_stop: MBENCH_PRESENTMON not set");
        return;
    }
    let name = EtwSession::test_name();
    let s = match EtwSession::start(&name) {
        Ok(s) => s,
        Err(5) => {
            eprintln!("SKIP etw_session_start_query_stop: access denied (not admin / Performance Log Users)");
            return;
        }
        Err(e) => panic!("StartTraceW: {e}"),
    };
    assert_eq!(EtwSession::query(&name), 0);
    assert_eq!(EtwSession::start(&name).unwrap_err(), 183);
    assert_eq!(s.stop(), 0);
    assert_eq!(EtwSession::query(&name), ETW_ERR_NOT_FOUND);
}
