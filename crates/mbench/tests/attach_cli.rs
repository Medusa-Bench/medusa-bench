// SPDX-License-Identifier: GPL-3.0-or-later
//! U1: `mbench attach` argument handling end to end. Only refusals that
//! happen before any process query: nothing is measured or written.

use std::path::PathBuf;
use std::process::Command;

fn run(args: &[&str]) -> (i32, String) {
    let o = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_mbench"))).arg("attach").args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout))
}

#[test]
fn attach_refuses_bad_options_and_system_pids() {
    let (code, text) = run(&["--pid", "100", "--window-s", "4"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("ATTACH_ARGS"), "{text}");
    let (code, text) = run(&["--pid", "100", "--windows", "10", "--window-s", "600"]);
    assert_eq!(code, 2, "{text}");
    for pid in ["0", "4"] {
        let (code, text) = run(&["--pid", pid]);
        assert_eq!(code, 3, "{text}");
        assert!(text.contains("ATTACH_PID_REFUSED"), "{text}");
    }
    // A countdown and Enter together are refused by the parser.
    let (code, text) = run(&["--pid", "100", "--ready-after", "5", "--ready-enter"]);
    assert_eq!(code, 2, "{text}");
    // There is no --out and no --exe.
    assert_ne!(run(&["--pid", "100", "--out", "x"]).0, 0);
    assert_ne!(run(&["--exe", "x.exe"]).0, 0);
}
