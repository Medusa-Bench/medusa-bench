// SPDX-License-Identifier: GPL-3.0-or-later
//! UI-1: `mbench watch` on a copied real Director log (non-TTY: plain lines).

use mbench_testkit as tk;
use std::path::PathBuf;
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

/// Build the real run-folder layout (`vh/lbench-director.log`, optional
/// `summary.json`) in a temp dir from the committed `.log.txt` fixtures (a
/// literal `*.log` cannot be committed: the repo gate bans it).
fn run_dir(name: &str) -> tk::TempDir {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("progress").join(name);
    let t = tk::temp();
    tk::put(t.path(), "vh/lbench-director.log", std::fs::read(src.join("lbench-director.log.txt")).unwrap());
    if let Ok(s) = std::fs::read(src.join("summary.json")) {
        tk::put(t.path(), "summary.json", s);
    }
    t
}

#[test]
fn watch_finished_run_prints_done_and_exits_0() {
    let d = run_dir("done");
    let o = Command::new(exe()).arg("watch").arg(d.path()).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("Done 100%") && !err.contains('\x1b'), "{err}");
    assert!(o.stdout.is_empty());
}

#[test]
fn watch_refused_run_exits_3_with_the_code() {
    let d = run_dir("refused");
    let o = Command::new(exe()).args(["watch", "--launch", "2/3"]).arg(d.path()).output().unwrap();
    assert_eq!(o.status.code(), Some(3));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("launch 2/3") && err.contains("Refused") && err.contains("refused: THREAD_LOST"), "{err}");
}

#[test]
fn watch_once_on_a_run_in_progress() {
    let d = run_dir("live");
    let o = Command::new(exe()).args(["watch", "--once"]).arg(d.path()).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn watch_rejects_bad_arguments() {
    let d = run_dir("done");
    for a in [vec!["--launch", "0/1"], vec!["--launch", "x"]] {
        let o = Command::new(exe()).arg("watch").arg(d.path()).args(a).output().unwrap();
        assert_eq!(o.status.code(), Some(2));
    }
    let o = Command::new(exe()).args(["watch", "Z:\\no\\such\\dir"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
}
