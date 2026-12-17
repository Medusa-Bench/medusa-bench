// SPDX-License-Identifier: GPL-3.0-or-later
//! Fake PresentMon runner for S5b tests (started in place of the pinned exe
//! through the test-only `VerifiedExe` constructor).
//!
//! The behaviour comes from sidecar files beside the exe, never from argv or
//! the environment (the code under test controls both): `<stem>.mode` holds
//! one mode word (default `normal`), `<stem>.csv` the exact bytes to write as
//! the CSV (default [`mbench_testkit::FAKE_PM_DEFAULT_CSV`]). It reads
//! `--output_file <path>`, `--timed <s>` (sleep, capped at 30 s) and
//! `--session_name <name>` from its arguments and ignores everything else.
//!
//! Modes: `normal` (sleep `--timed`, write the CSV, exit 0); `never-exits`;
//! `access-denied` (PresentMon's access-denied text on stderr, exit 1, no CSV);
//! `extra` (as normal, plus `extra.bin` beside the CSV); `csv-then-fail`
//! (write the CSV, exit 3); `session` (start a real-time ETW session named
//! `--session_name`, which must start with `lbench-`, hold it for `--timed`,
//! stop it, write the CSV, exit 0; StartTraceW access denied gives the
//! access-denied text and exit 1). The exit codes are this fake's own, not
//! PresentMon 2.6.1's.

use mbench_testkit_helpers::arg_value;
use std::path::PathBuf;
use std::time::Duration;

/// The fixed substring the result mapping matches (plan §4.4).
const ACCESS_DENIED: &str = "error: failed to start trace session: access denied.";

fn main() {
    let exe = std::env::current_exe().expect("current_exe");
    let side = |ext: &str| exe.with_extension(ext);
    let mode = std::fs::read_to_string(side("mode")).map(|s| s.trim().to_owned()).unwrap_or_else(|_| "normal".into());
    let csv_bytes = std::fs::read(side("csv")).unwrap_or_else(|_| mbench_testkit::FAKE_PM_DEFAULT_CSV.as_bytes().to_vec());
    let out = arg_value("--output_file").map(PathBuf::from);
    let timed = arg_value("--timed").and_then(|s| s.to_str()?.parse::<u64>().ok()).unwrap_or(0).min(30);
    let write_csv = || {
        if let Some(o) = &out {
            std::fs::write(o, &csv_bytes).expect("write csv");
        }
    };
    println!("fake-presentmon mode={mode}");
    match mode.as_str() {
        "normal" => {
            std::thread::sleep(Duration::from_secs(timed));
            write_csv();
        }
        "never-exits" => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        "access-denied" => {
            eprintln!("{ACCESS_DENIED}");
            std::process::exit(1);
        }
        "extra" => {
            std::thread::sleep(Duration::from_secs(timed));
            write_csv();
            if let Some(o) = &out {
                std::fs::write(o.with_file_name("extra.bin"), b"extra").expect("write extra");
            }
        }
        "csv-then-fail" => {
            write_csv();
            std::process::exit(3);
        }
        "session" => {
            let name = arg_value("--session_name").and_then(|s| s.into_string().ok()).unwrap_or_default();
            match mbench_testkit::EtwSession::start(&name) {
                Ok(s) => {
                    std::thread::sleep(Duration::from_secs(timed));
                    s.stop();
                    write_csv();
                }
                Err(5) => {
                    eprintln!("{ACCESS_DENIED}");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("error: failed to start trace session ({e}).");
                    std::process::exit(1);
                }
            }
        }
        other => {
            eprintln!("fake-presentmon: unknown mode {other}");
            std::process::exit(2);
        }
    }
}
