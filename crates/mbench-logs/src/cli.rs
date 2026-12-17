// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench analyze-log <file> [--json] [--include-private]`.
//!
//! Exit codes: 0 ok; 2 the file is missing or not a plain regular file; 4 the
//! privacy self-test failed (nothing printed); 5 no meter windows were parsed
//! (the unparsed counts are still printed).

use crate::parse::{parse_reader, parse_reader_for_profile, Parsed, PrivateLogFacts};
use crate::render::{render_human, render_private};
use mbench_core::WindowsDoc;
use mbench_detect::fsread::{is_plain_file, open_stream};
use mbench_detect::sys;
use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::ExitCode;

/// Crate-owned arguments (PV-S0-1).
#[derive(clap::Args, Debug)]
pub struct Args {
    /// The play.log to analyse (read only).
    pub file: PathBuf,
    /// JSON output (schema mbench-windows/1).
    #[arg(long)]
    pub json: bool,
    /// Also print personal data (first/last timestamps, the dstorage folder). Not share-safe.
    #[arg(long)]
    pub include_private: bool,
    /// Launcher profile id whose log block is used (default: the built-in larp block).
    #[arg(long)]
    pub profile: Option<String>,
}

/// `--include-private --json` output: a wrapper, so S3 (which reads a bare
/// `WindowsDoc` with `deny_unknown_fields`) rejects it (SEC-F9).
#[derive(Serialize)]
pub struct PrivateWindowsOut<'a> {
    pub doc: &'a WindowsDoc,
    pub private: &'a PrivateLogFacts,
}

pub fn run(args: Args) -> ExitCode {
    if !is_plain_file(&args.file) {
        eprintln!("error: the log file was not found or is not a plain regular file");
        return ExitCode::from(2);
    }
    let Ok((file, _)) = open_stream(&args.file) else {
        eprintln!("error: the log file could not be opened");
        return ExitCode::from(2);
    };
    let profile = args.profile.clone();
    let parsed = match catch_unwind(AssertUnwindSafe(|| match profile.as_deref() {
        Some(id) => parse_reader_for_profile(file, id),
        None => parse_reader(file),
    })) {
        Ok(p) => p,
        Err(_) => {
            eprintln!("error: the parser panicked on this file; no data produced");
            return ExitCode::from(5);
        }
    };
    let Parsed { doc, private } = parsed;

    // Privacy self-test over the share-safe output, before anything is printed.
    let env = sys::host_env();
    let needles = sys::host_needles(&env);
    if !needles.identity_complete() {
        eprintln!("error: privacy self-test needles incomplete (no user name or profile folder); nothing printed");
        return ExitCode::from(4);
    }
    let json = serde_json::to_string(&doc).expect("serialize");
    let human = render_human(&doc);
    let mut hits = needles.self_test(json.as_bytes());
    hits.extend(needles.self_test(human.as_bytes()));
    if !hits.is_empty() {
        let mut kinds: Vec<String> = hits.iter().map(|h| format!("{:?}", h.kind)).collect();
        kinds.dedup();
        eprintln!("error: privacy self-test failed ({}); nothing printed", kinds.join(", "));
        return ExitCode::from(4);
    }

    if args.json {
        if args.include_private {
            println!("{}", serde_json::to_string(&PrivateWindowsOut { doc: &doc, private: &private }).expect("serialize"));
        } else {
            println!("{json}");
        }
    } else {
        print!("{human}");
        if args.include_private {
            print!("{}", render_private(&private));
        }
    }
    if doc.windows.is_empty() {
        eprintln!("note: no meter windows were parsed from this file");
        return ExitCode::from(5);
    }
    ExitCode::SUCCESS
}
