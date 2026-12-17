// SPDX-License-Identifier: GPL-3.0-or-later
//! S6-5 and S6-6 (PLAN-S6 §5.2, §5.3, R1-10, R1-11, R1-20, R1-23) at the
//! library level: the generator's output, the golden copies under
//! `fixtures/vh/scripts/`, the checker's negative table (code and line
//! number) and the predecessor rules. The CLI (exit 2, line-only stderr) is
//! covered by `crates/mbench/tests/vh_script.rs`.

use mbench_vicehook::script::{self, check, check_test, generate, Checked, Code, Kind, ScriptErr, C2LITE_MAX_BYTES, C2LITE_STEPS};
use std::path::PathBuf;

#[path = "common/cases.rs"]
mod cases;
use cases::*;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("vh").join("scripts")
}

fn golden(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn refused(buf: &[u8]) -> ScriptErr {
    match check_test(buf) {
        Ok(c) => panic!("accepted: {}", c.summary()),
        Err(e) => e,
    }
}

fn count(b: &[u8], native: &str) -> usize {
    String::from_utf8_lossy(b).lines().filter(|l| l.split(' ').next() == Some(native)).count()
}

/// S6-5: every kind generates, passes its own check, and equals its golden
/// copy; every restore passes with its test file as `--pred` and ends with
/// the `GET_GAME_TIMER` sentinel (R1-11); the per-kind size bounds of
/// R1-23 A hold.
#[test]
fn s6_5_generated_scripts_and_goldens() {
    for k in Kind::ALL {
        let ((t, tc), (r, rc)) = generate(k, 1).unwrap_or_else(|e| panic!("{}: {}", k.id(), e.render()));
        let (tn, rn) = script::file_names(k);
        assert_eq!(t, golden(&tn), "{tn} differs from its golden copy");
        assert_eq!(r, golden(&rn), "{rn} differs from its golden copy");
        assert_eq!(check_test(&t).unwrap(), tc);
        assert_eq!(check(&r, None, Some((&t, None))).unwrap(), rc);
        assert_eq!(check_test(&r).unwrap_err(), at(Code::PredMissing, 1), "a restore needs its predecessor");
        assert_eq!(tc.header.results_from, 1);
        assert_eq!(rc.header.results_from, tc.next_index(), "restore results-from = the test's next index");
        assert_eq!(rc.header.pred.as_ref().map(|(p, h)| (p.clone(), *h)), Some((k.id().to_string(), tc.sha256)));
        assert_eq!(rc.pred, Some((k.id().to_string(), 1, tc.results())));
        let rs = String::from_utf8(r.clone()).unwrap();
        assert_eq!(rs.lines().last(), Some("GET_GAME_TIMER"), "R1-11 sentinel");
        assert!(rc.lines < 15, "{rn}: {} lines", rc.lines);
        assert!(t.ends_with(b"\n") && !t.contains(&b'\r') && !r.contains(&b'\r'), "\\n line ends only");
        match k {
            Kind::X10C1 => assert!(tc.lines < 200),
            Kind::X10Expl => assert!(tc.lines < 50),
            Kind::X10Storm => assert!(tc.lines < 30),
            Kind::X10C2Lite => {}
        }
        if k != Kind::X10C2Lite {
            assert!(tc.native_counts.values().all(|n| *n <= 40), "{tn}: a native more than 40 times");
        }
    }
}

/// S6-5 / R1-23 A: the C2-lite shape, counts and byte bound.
#[test]
fn s6_5_c2lite_counts_and_bound() {
    assert_eq!(C2LITE_STEPS, 240);
    let ((t, tc), (r, rc)) = generate(Kind::X10C2Lite, 1).unwrap();
    let n = C2LITE_STEPS;
    assert_eq!(count(&t, "GET_FRAME_COUNT"), n);
    assert_eq!(count(&t, "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"), n);
    assert_eq!(count(&t, "SET_CAM_COORD"), n);
    assert_eq!(count(&t, "wait"), n);
    assert_eq!(count(&t, "CREATE_CAMERA"), 1);
    assert_eq!((tc.lines, tc.results()), (4 * n + 4, 2 * n as u32 + 1));
    assert_eq!((tc.lines, tc.results()), (964, 481));
    assert!(t.len() <= C2LITE_MAX_BYTES, "{} bytes", t.len());
    assert_eq!(rc.header.results_from, 482);
    assert_eq!(rc.header.pred.as_ref().unwrap().1, script::sha256(&t));
    assert_eq!(tc.total_wait_ms, 0);
    // Step 1 is the six-line shape; every later step four lines.
    let lines: Vec<&str> = std::str::from_utf8(&t).unwrap().lines().collect();
    assert_eq!(lines[1], "CREATE_CAMERA \"DEFAULT_SCRIPTED_CAMERA\" false");
    assert!(lines[2].starts_with("GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me "));
    assert_eq!(&lines[3..8], ["SET_CAM_COORD $1 $2 true", "SET_CAM_ACTIVE $1 true", "RENDER_SCRIPT_CAMS true false 0 true false 0", "GET_FRAME_COUNT", "wait 0"]);
    assert_eq!(&lines[9..12], ["SET_CAM_COORD $1 $4 true", "GET_FRAME_COUNT", "wait 0"]);
    // Every offset component has at most 3 decimals and |c| <= 200.
    for l in lines.iter().filter(|l| l.starts_with("GET_OFFSET")) {
        for c in l.split(' ').skip(2) {
            assert!(c.split('.').nth(1).is_none_or(|d| d.len() <= 3) && c.len() <= 8, "{l}");
            assert!(c.parse::<f64>().unwrap().abs() <= 200.0);
        }
    }
    let _ = r;
    // --results-from shifts every index; the restore follows.
    let ((_, tc5), (_, rc5)) = generate(Kind::X10C2Lite, 5).unwrap();
    assert_eq!((tc5.header.results_from, rc5.header.results_from), (5, 486));
    // A results-from whose restore would pass the header bound is refused.
    assert_eq!(generate(Kind::X10C2Lite, 99_999).unwrap_err(), at(Code::Header, 1));
    assert_eq!(generate(Kind::X10C1, 0).unwrap_err(), at(Code::Header, 1));
}

/// S6-6: every case refuses with its code and line number only.
#[test]
fn s6_6_negative_table() {
    for (name, b, want) in negative_table() {
        assert_eq!(refused(&b), want, "{name}");
    }
}

/// R1-23 A positive edges: 1,024 lines, exactly 65,536 bytes and 240 lines
/// of one native are accepted; one more of each is refused.
#[test]
fn s6_6_cap_edges() {
    let l1023 = vec!["wait 0"; 1023];
    let c = check_test(&body(&l1023)).unwrap();
    assert_eq!(c.lines, 1024);
    let (exact, plus) = byte_cap_files();
    let lines = exact.iter().filter(|c| **c == b'\n').count();
    assert!(lines <= 1024);
    assert_eq!(check_test(&exact).unwrap().lines, lines);
    assert_eq!(refused(&plus), at(Code::TooLarge, lines));
    let gfc = vec!["GET_FRAME_COUNT"; 240];
    assert_eq!(check_test(&body(&gfc)).unwrap().results(), 240);
    // A 1000-byte comment-free line is the longest accepted (no native line
    // gets there, so test the cap with an over-long literal instead).
    let long = format!("SET_MAX_WANTED_LEVEL {}", "1".repeat(1000 - 21));
    assert_eq!(long.len(), 1000);
    assert_eq!(refused(&body(&[&long])), at(Code::Arg, 2));
    // \r\n line ends are accepted; a final line without \n too.
    let crlf = format!("{H}\r\nGET_GAME_TIMER\r\nwait 10");
    let c = check_test(crlf.as_bytes()).unwrap();
    assert_eq!((c.lines, c.results(), c.total_wait_ms), (3, 1, 10));
    // Exactly 15 min of waits is accepted.
    assert_eq!(check_test(&body(&["wait 600000", "wait 300000"])).unwrap().total_wait_ms, 900_000);
    // Exactly 64 explosions are accepted.
    let mut big = String::new();
    for i in 0..64 {
        big.push_str(&format!("GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 30 {i} 0\nADD_EXPLOSION ${} 0 1.0 true false 0.5\n", i + 1));
    }
    let expl = [format!("{H}\nSET_MAX_WANTED_LEVEL 0\nSET_ENTITY_INVINCIBLE me true\n").as_bytes(), big.as_bytes()].concat();
    assert_eq!(check_test(&expl).unwrap().results(), 64);
}

fn chk(file: &[u8], pred: Option<&[u8]>) -> Result<Checked, ScriptErr> {
    check(file, None, pred.map(|p| (p, None)))
}

/// R1-23 B positive: a hand restore that uses a predecessor result and an
/// own earlier result; the output line names both ranges.
#[test]
fn r1_23_pred_positive() {
    let p = hand_pred("p", 1);
    let r = hand_restore("p", "p", 3, &p, &["GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS me 1 1 1", "SET_CAM_COORD $1 $3 true", "DESTROY_CAM $1 false", "GET_GAME_TIMER"]);
    let c = chk(&r, Some(&p)).unwrap();
    assert_eq!(c.summary(), "OK p.restore, 5 lines, 2 results ($3..$4), pred p ($1..$2), total wait 0.0 s");
    // Hashes: both expected values given and right.
    let c2 = check(&r, Some(script::sha256(&r)), Some((&p, Some(script::sha256(&p))))).unwrap();
    assert_eq!(c2, c);
    assert_eq!(check_test(&p).unwrap().summary(), "OK p, 3 lines, 2 results ($1..$2), total wait 0.0 s");
}

/// R1-23 B negative cases (each at FILE line 1 unless stated).
#[test]
fn r1_23_pred_negative() {
    let p = hand_pred("p", 5);
    let ok_body = ["DESTROY_CAM $5 false", "GET_GAME_TIMER"];
    let r = hand_restore("p", "p", 7, &p, &ok_body);
    assert!(chk(&r, Some(&p)).is_ok());
    // Wrong-type predecessor reference: a C2-lite offset (`v`) as a camera.
    let ((c2, _), _) = generate(Kind::X10C2Lite, 1).unwrap();
    let wt = hand_restore("x10-c2lite", "x10-c2lite", 482, &c2, &["DESTROY_CAM $2 false"]);
    assert_eq!(chk(&wt, Some(&c2)).unwrap_err(), at(Code::RefType, 2));
    // A reference the declared predecessor did not produce: k = P.rf - 1.
    let rr = hand_restore("p", "p", 7, &p, &["DESTROY_CAM $4 false"]);
    assert_eq!(chk(&rr, Some(&p)).unwrap_err(), at(Code::RefRange, 2));
    // A reference at FILE's next index.
    let rf = hand_restore("p", "p", 7, &p, &["DESTROY_CAM $7 false"]);
    assert_eq!(chk(&rf, Some(&p)).unwrap_err(), at(Code::RefForward, 2));
    // pred= but no --pred.
    assert_eq!(chk(&r, None).unwrap_err(), at(Code::PredMissing, 1));
    // A mismatched predecessor.
    let mut flipped = p.clone();
    let i = flipped.len() - 3;
    flipped[i] ^= 1;
    assert_eq!(chk(&r, Some(&flipped)).unwrap_err(), at(Code::PredMismatch, 1), "one byte flipped");
    let q = hand_pred("q", 5);
    let wrong_id = hand_restore("p", "p", 7, &q, &ok_body);
    assert_eq!(chk(&wrong_id, Some(&q)).unwrap_err(), at(Code::PredMismatch, 1), "pred-sha256 of another valid script, pred= the original id");
    for off in [8, 6] {
        let r_off = hand_restore("p", "p", off, &p, &ok_body);
        assert_eq!(chk(&r_off, Some(&p)).unwrap_err(), at(Code::PredMismatch, 1), "results-from {off}");
    }
    assert_eq!(chk(&p, Some(&p)).unwrap_err(), at(Code::PredMismatch, 1), "--pred for a test script");
    // --pred-expect-sha256 wrong; --expect-sha256 wrong (R1-10).
    assert_eq!(check(&r, None, Some((&p, Some([0u8; 32])))).unwrap_err(), at(Code::HashMismatch, 1));
    assert_eq!(check(&r, Some([0u8; 32]), Some((&p, None))).unwrap_err(), at(Code::HashMismatch, 1));
    assert_eq!(check(&p, Some([7u8; 32]), None).unwrap_err(), at(Code::HashMismatch, 1));
    // A predecessor that carries pred= itself, and one that fails §5.2.
    let chained = hand_restore("p", "p", 7, &p, &ok_body);
    let r2 = hand_restore("p", "p", 9, &chained, &["GET_GAME_TIMER"]);
    assert_eq!(chk(&r2, Some(&chained)).unwrap_err(), at(Code::PredInvalid, 1));
    let bad_p = [p.as_slice(), b"call 0x1\n"].concat();
    let r3 = hand_restore("p", "p", 7, &bad_p, &ok_body);
    assert_eq!(chk(&r3, Some(&bad_p)).unwrap_err(), at(Code::PredInvalid, 1));
    // The generated restores fail against any other generated test file.
    let ((c1, _), (c1r, _)) = generate(Kind::X10C1, 1).unwrap();
    assert_eq!(chk(&c1r, Some(&c2)).unwrap_err(), at(Code::PredMismatch, 1));
    assert!(chk(&c1r, Some(&c1)).is_ok());
}

/// R1-20 finding 4 / S6-6: one negative case per refused console command,
/// also with the console's own case folding and argument shapes.
#[test]
fn r1_20_refused_commands() {
    let shapes = [
        "peek 0x1000 64",
        "pin $1",
        "unpin 0",
        "tasktypes",
        "flow",
        "cash",
        "spawn vehicle 0x1",
        "call 0x4F1ED7B7E7660CD7 me",
        "trace count 10",
        "untrace",
        "reload",
        "overlayshot",
        "Trace",
        "OVERLAYSHOT",
        "help",
        "?",
        "clear",
        "find CAM",
        "info GET_GAME_TIMER",
    ];
    for s in shapes {
        assert_eq!(refused(&body(&[s])), at(Code::CmdRefused, 2), "{s}");
    }
    for c in ["peek", "pin", "unpin", "tasktypes", "flow", "cash", "spawn", "call", "trace", "untrace", "reload", "overlayshot"] {
        assert!(script::REFUSED_COMMANDS.contains(&c), "{c}");
    }
}
