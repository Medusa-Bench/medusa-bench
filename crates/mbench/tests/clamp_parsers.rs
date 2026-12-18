// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.1 security check, item 3: the two Director log parsers (the score parser
//! `mbench_score::window` and the log mirror `mbench_vicehook::director_log`)
//! accept and refuse the same WINDOW lines with a `clamp_ms` field. One table,
//! run against both, on a real Director log with its first WINDOW line replaced.

use mbench_vicehook::director_log::{self, HostFacts, LogStatus};

const FIXTURE: &str = "../mbench-vicehook/fixtures/director/v01-a-director.txt";
const WINDOW0: &str = "WINDOW 0 game_ms=60207 qpc_ms=60012 qpc0_ms=199644736\n";

/// The fixture log with its first WINDOW line's fields (after `WINDOW 0 `) replaced.
fn log_with(fields: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let text = String::from_utf8(std::fs::read(path).unwrap()).unwrap().replace("\r\n", "\n");
    assert_eq!(text.matches(WINDOW0).count(), 1, "the fixture's first WINDOW line");
    text.replace(WINDOW0, &format!("WINDOW 0 {fields}\n"))
}

/// The mirror: the log is accepted (its parse is Ok).
fn mirror_accepts(log: &str) -> bool {
    director_log::parse(log.as_bytes()).is_ok()
}

/// The score parser: the log's lines are accepted (the Director line check of
/// `analyze`; a `clamp_ms` fault there is `DIRECTOR_LINE`).
fn score_accepts(log: &str) -> bool {
    let r = mbench_score::window::check_director_lines(log);
    assert!(matches!(r, Ok(()) | Err("DIRECTOR_LINE")), "{r:?}");
    r.is_ok()
}

const TABLE: &[(&str, &str, bool)] = &[
    ("no clamp, no qpc0", "game_ms=60207 qpc_ms=60012", true),
    ("no clamp", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736", true),
    ("clamp zero after qpc0", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=0", true),
    ("clamp after qpc0", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=150", true),
    ("clamp equal to qpc_ms", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=60012", true),
    ("clamp without qpc0", "game_ms=60207 qpc_ms=60012 clamp_ms=150", false),
    ("clamp before qpc0", "game_ms=60207 qpc_ms=60012 clamp_ms=150 qpc0_ms=199644736", false),
    ("clamp twice", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=150 clamp_ms=150", false),
    ("clamp then another field", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=150 x=1", false),
    ("clamp first", "clamp_ms=150 game_ms=60207 qpc_ms=60012 qpc0_ms=199644736", false),
    ("clamp with timers swapped", "qpc_ms=60012 game_ms=60207 qpc0_ms=199644736 clamp_ms=150", false),
    ("clamp leading zero", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=0150", false),
    ("clamp empty", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=", false),
    ("clamp negative", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=-1", false),
    ("clamp not a number", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=1e3", false),
    ("clamp over qpc_ms", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=60013", false),
    ("clamp eleven digits", "game_ms=60207 qpc_ms=60012 qpc0_ms=199644736 clamp_ms=12345678901", false),
];

#[test]
fn both_parsers_accept_and_refuse_the_same_clamp_lines() {
    for (name, fields, want) in TABLE {
        let log = log_with(fields);
        assert_eq!(mirror_accepts(&log), *want, "mirror: {name}: {fields}");
        assert_eq!(score_accepts(&log), *want, "score: {name}: {fields}");
    }
}

/// A log the mirror refuses makes the run invalid whatever the score parser
/// says: `analyze` lists `DIRECTOR_LOG_REFUSED` and is not valid (the run's
/// validity is `analysis.valid()` and its codes, crates/mbench/src/director_run.rs).
#[test]
fn a_log_the_mirror_refuses_is_an_invalid_run() {
    for (name, fields, want) in TABLE {
        let log = log_with(fields);
        let a = director_log::analyze(Ok(log.into_bytes()), Ok(vec![]), HostFacts { marker_held: true });
        if *want {
            assert!(!a.invalid.contains(&"DIRECTOR_LOG_REFUSED"), "{name}: {a:?}");
        } else {
            assert!(!a.valid() && a.invalid.contains(&"DIRECTOR_LOG_REFUSED"), "{name}: {a:?}");
        }
    }
    let a = director_log::analyze(Err(LogStatus::ForeignLine), Ok(vec![]), HostFacts { marker_held: true });
    assert!(!a.valid() && a.invalid.contains(&"DIRECTOR_LOG_REFUSED"));
}
