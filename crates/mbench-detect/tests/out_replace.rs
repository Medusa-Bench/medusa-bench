// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.4: `replace_loose_file_in` replaces an existing plain file through a staged
//! copy, never makes a new file, never follows a link and leaves no stage behind.

use mbench_detect::out::{replace_loose_file_in, OutErr};
use mbench_testkit as tk;

#[test]
fn replaces_an_existing_plain_file_and_leaves_no_stage() {
    let t = tk::temp();
    let d = t.path();
    tk::put(d, "session.json", "old\n");
    replace_loose_file_in(d, "session.json", "session.next.json", b"new\n").expect("replaced");
    assert_eq!(std::fs::read(d.join("session.json")).unwrap(), b"new\n");
    assert!(!d.join("session.next.json").exists());
    // A stage leftover of an interrupted earlier call is replaced, not refused.
    tk::put(d, "session.next.json", "half");
    replace_loose_file_in(d, "session.json", "session.next.json", b"newer\n").expect("replaced");
    assert_eq!(std::fs::read(d.join("session.json")).unwrap(), b"newer\n");
    assert!(!d.join("session.next.json").exists());
}

#[test]
fn refuses_a_missing_file_a_folder_and_bad_names() {
    let t = tk::temp();
    let d = t.path();
    assert_eq!(replace_loose_file_in(d, "session.json", "session.next.json", b"x"), Err(OutErr::BadName), "never a new file");
    assert!(!d.join("session.json").exists() && !d.join("session.next.json").exists());
    tk::mkdir(d, "session.json");
    assert_eq!(replace_loose_file_in(d, "session.json", "session.next.json", b"x"), Err(OutErr::BadName), "never a folder");
    tk::put(d, "a.json", "a");
    for (name, stage) in [("a.json", "a.json"), ("a.json", ".x"), ("..", "s.json"), ("a.json", "a/b")] {
        assert_eq!(replace_loose_file_in(d, name, stage, b"x"), Err(OutErr::BadName), "{name} {stage}");
    }
    assert_eq!(std::fs::read(d.join("a.json")).unwrap(), b"a");
    // A folder at the stage name is never removed.
    tk::mkdir(d, "a.next");
    assert_eq!(replace_loose_file_in(d, "a.json", "a.next", b"x"), Err(OutErr::BadName));
    assert!(d.join("a.next").is_dir());
    assert_eq!(std::fs::read(d.join("a.json")).unwrap(), b"a");
}
