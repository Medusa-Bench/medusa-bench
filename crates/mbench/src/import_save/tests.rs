// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench setup import-save` over temp trees (a marked copy, a fake play install).

use super::*;
use mbench_testkit as tk;
use std::time::Duration;

struct T {
    t: tk::TempDir,
    root: PathBuf,
    src: PathBuf,
}

const SV: &str = r"data\7952987A\saves";

/// `layout`: `larpcity` (copy and install side by side) or `different-pc`
/// (folders with spaces under another parent).
fn tree(layout: &str) -> T {
    let t = tk::protected_local_temp();
    let parent = if layout == "different-pc" { tk::mkdir(t.path(), "Bench Copies\\Tester PC") } else { t.path().to_path_buf() };
    let root = tk::vh::vh_package(&parent, Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    tk::put(&root, mbench_detect::config::MARKER_NAME, r#"{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"00112233445566778899aabbccddeeff","created":1,"files":1}"#);
    tk::mkdir(&root, &format!(r"{SV}\0009"));
    tk::put(&root, r"data\7952987A\settings.ini", "[picture]\r\n");
    let src = parent.join("My Larp Install");
    tk::put(&src, r"bin\larp.exe", "x");
    tk::put(&src, "BUILD.txt", "b");
    tk::put(&src, &format!(r"{SV}\0009\slot~a\v1\0"), "a save");
    tk::put(&src, &format!(r"{SV}\0009\slot~a\v1\manifest"), "its manifest");
    tk::mkdir(t.path(), "runs");
    T { t, root, src }
}

impl T {
    fn inputs(&self, play: Option<PathBuf>) -> Inputs {
        let base = self.t.path();
        Inputs {
            root: self.root.clone(),
            layout: saveguard::Layout { pinned_root: self.root.clone(), extra_roots: Vec::new(), main_root: base.join("main-install"), play_install: play.clone(), runs_dir: base.join("runs"), lock_name: format!(r"Local\mbench-import-save-test-{}-{}", std::process::id(), base.file_name().unwrap().to_string_lossy()), game_wait: Duration::from_secs(1) },
            play_install: play,
        }
    }
}

const NONE: saveguard::ImportChecks<'static> = saveguard::ImportChecks { game_running: &|_| false, after_stage: &|| {}, source_held: &|_| {} };

#[test]
fn default_source_is_the_recorded_play_install() {
    for layout in ["larpcity", "different-pc"] {
        let t = tree(layout);
        let src_before = tk::snapshot(&t.src);
        let r = run_with(&t.inputs(Some(t.src.clone())), None, &NONE).unwrap();
        assert_eq!(r.files, 2, "{layout}");
        assert_eq!(done_line(&r), "Copied 2 save files into the benchmark copy. Your own save was not changed.");
        assert_eq!(tk::snapshot(&t.src), src_before, "{layout}: the install is only read");
        assert_eq!(std::fs::read(t.root.join(SV).join(r"0009\slot~a\v1\0")).unwrap(), b"a save");
        // Once there is a save: refused plainly, nothing replaced.
        let e = run_with(&t.inputs(Some(t.src.clone())), None, &NONE).unwrap_err();
        assert_eq!(e.code, codes::IMPORT_TARGET_HAS_SAVE);
        assert!(!e.text.contains(":\\"), "{}", e.text);
    }
}

#[test]
fn from_names_another_install_and_no_source_is_plain() {
    let t = tree("larpcity");
    let other = t.t.path().join("Other Install");
    tk::put(&other, r"bin\larp.exe", "x");
    tk::put(&other, "game-dir.txt", "E:\\g");
    tk::put(&other, &format!(r"{SV}\s"), "other save");
    let r = run_with(&t.inputs(None), Some(&other), &NONE).unwrap();
    assert_eq!(r.files, 1);
    assert_eq!(done_line(&r), "Copied 1 save file into the benchmark copy. Your own save was not changed.");
    let u = tree("larpcity");
    let e = run_with(&u.inputs(None), None, &NONE).unwrap_err();
    assert_eq!(e.code, codes::IMPORT_SOURCE_INVALID);
    let e = run_with(&u.inputs(None), Some(Path::new(r"relative\folder")), &NONE).unwrap_err();
    assert_eq!(e.code, codes::IMPORT_SOURCE_INVALID);
    let e = run_with(&u.inputs(None), Some(&u.root), &NONE).unwrap_err();
    assert_eq!(e.code, codes::IMPORT_SOURCE_IS_COPY);
}

#[test]
fn an_unmarked_copy_is_refused_before_any_read() {
    let t = tree("larpcity");
    tk::rmfile(&t.root.join(mbench_detect::config::MARKER_NAME));
    let e = run_with(&t.inputs(Some(t.src.clone())), None, &NONE).unwrap_err();
    assert_eq!(e.code, "COPY_MARKER_MISSING");
    assert_eq!(std::fs::read_dir(t.root.join(SV).join("0009")).unwrap().count(), 0);
}

#[test]
fn refusals_map_to_plain_sentences_and_known_codes() {
    for (raw, want) in [
        (codes::SWEEP_BUSY, codes::SAVES_BUSY),
        (codes::SAVES_IO, codes::IMPORT_FAILED),
        (codes::IMPORT_SOURCE_CHANGED, codes::IMPORT_SOURCE_CHANGED),
        (codes::SAVES_GAME_RUNNING, codes::SAVES_GAME_RUNNING),
        (codes::SAVES_REPARSE, codes::SAVES_REPARSE),
    ] {
        let f = plain(&mbench_sweep::Refusal::new(raw, "detail with C:\\path"), None);
        assert_eq!(f.code, want);
        assert!(!f.text.contains('\\') && !f.text.is_empty(), "{raw}: {}", f.text);
    }
}

/// Item 4: the running-game refusal names its reason: an incomplete listing
/// (the install's program folder is too large to check, with the folder kind),
/// a same-named program whose details cannot be read (its safe name, else "a
/// program"), or a game running from the install. Which cases refuse is the
/// check's own answer; the copy is untouched each time.
#[test]
fn the_running_game_refusal_says_why() {
    use saveguard::{Incomplete, RunningReason, ShallowFolder};
    let name_text = |n: &str| format!("A program named {n} is running and this install holds a program with the same name, so it cannot be told apart from the game. Close it, or move that file out of the install, then try again.");
    type Why = fn(&Path) -> Option<RunningReason>;
    let cases: [(Why, String); 8] = [
        (|_| Some(RunningReason::Path), "A game is running. Close it, then try again.".into()),
        (|_| Some(RunningReason::NoProcessList), "A game is running. Close it, then try again.".into()),
        (|_| Some(RunningReason::NameMatch("Engine-x64.exe".into())), name_text("Engine-x64.exe")),
        (|_| Some(RunningReason::NameMatch("bad name!.exe".into())), "A program is running and this install holds a program with the same name, so it cannot be told apart from the game. Close it, or move that file out of the install, then try again.".into()),
        (|_| Some(RunningReason::ListingIncomplete(Incomplete::TooManyEntries(ShallowFolder::Root))), "The install's program folder is too large to check for a running game (the install folder holds more than 20,000 entries), so nothing was copied. Close the game, then try again.".into()),
        (|_| Some(RunningReason::ListingIncomplete(Incomplete::TooManyEntries(ShallowFolder::BinSub))), "The install's program folder is too large to check for a running game (a folder inside its bin folder holds more than 20,000 entries), so nothing was copied. Close the game, then try again.".into()),
        (|_| Some(RunningReason::ListingIncomplete(Incomplete::TooManyBinSubfolders)), "The install's program folder is too large to check for a running game (its bin folder holds more than 2,000 folders), so nothing was copied. Close the game, then try again.".into()),
        // Only the source is "running": the copy's own check said nothing.
        (|p| p.ends_with("My Larp Install").then_some(RunningReason::ListingIncomplete(Incomplete::TooManyEntries(ShallowFolder::Bin))), "The install's program folder is too large to check for a running game (its bin folder holds more than 20,000 entries), so nothing was copied. Close the game, then try again.".into()),
    ];
    let t = tree("larpcity");
    for (why, want) in cases {
        let e = run_why(&t.inputs(Some(t.src.clone())), None, &why).unwrap_err();
        assert_eq!((e.code, e.text.as_str()), (codes::SAVES_GAME_RUNNING, want.as_str()));
        assert!(!e.text.contains("A game is running") || want.starts_with("A game is running"));
        assert_eq!(std::fs::read_dir(t.root.join(SV).join("0009")).unwrap().count(), 0, "nothing copied");
    }
    // The longest name the filter prints, and one over it.
    let n48 = format!("{}.exe", "a".repeat(44));
    assert_eq!(game_running_sentence(Some(&RunningReason::NameMatch(n48.clone()))), name_text(&n48));
    assert!(game_running_sentence(Some(&RunningReason::NameMatch(format!("a{n48}")))).starts_with("A program is running"));
    // Nothing running: the import goes on.
    assert_eq!(run_why(&t.inputs(Some(t.src.clone())), None, &|_| None).unwrap().files, 2);
}

/// make-copy's hook: an install without a save is no error (`Ok(None)` path).
#[test]
fn a_source_without_saves_maps_to_nothing_to_copy() {
    let t = tree("larpcity");
    for f in [r"0009\slot~a\v1\0", r"0009\slot~a\v1\manifest"] {
        tk::rmfile(&t.src.join(SV).join(f));
    }
    let e = run_with(&t.inputs(Some(t.src.clone())), None, &NONE).unwrap_err();
    assert_eq!(e.code, codes::IMPORT_SOURCE_NO_SAVE);
}

/// F6: the main install is refused by its text before anything under it is
/// touched. The main root here is on a drive letter that is not mounted: if
/// the path checks (drive type, cloud folder) ran first, the answer would be
/// "not a plain path on a local drive"; it is the main-install sentence.
#[test]
fn the_main_install_is_refused_before_it_is_touched() {
    let t = tree("larpcity");
    let Some(letter) = ('Q'..='Z').find(|c| !Path::new(&format!(r"{c}:\")).exists()) else { return };
    let main = PathBuf::from(format!(r"{letter}:\Games\Larp\main"));
    let mut i = t.inputs(None);
    i.layout.main_root = main.clone();
    for from in [main.clone(), main.join("data")] {
        let e = run_with(&i, Some(&from), &NONE).unwrap_err();
        assert_eq!(e.code, codes::IMPORT_SOURCE_INVALID);
        assert!(e.text.contains("main game install"), "{}", e.text);
    }
    // The recorded play install pointing at the main install: the same, before the cloud check.
    i.play_install = Some(main.join("sub"));
    let e = run_with(&i, None, &NONE).unwrap_err();
    assert!(e.text.contains("main game install"), "{}", e.text);
}
