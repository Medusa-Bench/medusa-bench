// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench submit --prepare --run <dir> [--out <dir>] [--fine-hardware]`.
//! Prints the preview (the exact bytes of every promoted file) to stdout.
//!
//! Exit codes: 0 ok; 2 an input file is missing, not a plain file, its path
//! was rejected, or the tool's own hash could not be read; 3 an input is
//! refused; 4 privacy needles incomplete or the self-test hit; 6 `--out`
//! refused or the output could not be written.

use crate::{prepare, Ctx};
use mbench_core::sanitize_display;
use mbench_detect::{guard, sys};
use mbench_report::runinput::RealFs;
use std::path::PathBuf;
use std::process::ExitCode;

/// Crate-owned arguments.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// Build the bundle and print its preview (required; the only mode).
    #[arg(long, required = true)]
    pub prepare: bool,
    /// The run folder written by `mbench report` (holds run.json and evidence.json).
    /// A benchmark run folder from `pack run` is refused (SUBMIT_DIRECTOR_RUN_NOT_YET,
    /// or SUBMIT_UNTESTED_RUNTIME for an untested runtime): not available yet.
    #[arg(long)]
    pub run: PathBuf,
    /// The output folder (must exist; nothing in it is replaced).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Opt in to whole-GB RAM and VRAM instead of the coarse buckets.
    #[arg(long)]
    pub fine_hardware: bool,
}

/// CLI entry point.
pub fn run(args: Args) -> ExitCode {
    let env = sys::host_env();
    let needles = sys::host_needles(&env);
    let roots = guard::protected_roots(&env, None);
    let pins = mbench_runtime::larp_testcopy_pins();
    let mut fs = RealFs;
    let mut ctx = Ctx { roots: &roots, needles: &needles, fs: &mut fs, pins: &pins, tool_sha256: crate::own_exe_sha256 };
    let run_dir = std::path::absolute(&args.run).unwrap_or(args.run.clone());
    let out = args.out.clone().unwrap_or_else(|| mbench_detect::config::load_or_default().runs_root.join("submit"));
    match prepare(&run_dir, &out, args.fine_hardware, &mut ctx) {
        Ok(p) => {
            print!("{}", p.preview);
            println!("wrote {}", p.written.join(", "));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: submit refused: {}; nothing was written", sanitize_display(&e.code()));
            if let Some(t) = e.plain() {
                eprintln!("{t}");
            }
            ExitCode::from(e.exit_code())
        }
    }
}

/// `mbench bugbundle <run dir> [--out file.zip] [--include-launcher-tail]`.
/// Exit codes: 0 ok; 2 run folder missing or holds none of our files; 4 the
/// redacted text still held an identifier (nothing written); 5 over the
/// 24 MiB cap; 6 `--out` refused or the file could not be written.
#[derive(clap::Args, Debug)]
pub struct BugbundleArgs {
    /// The run folder (holds mbench.log.jsonl, pack-run.json, ...).
    pub run: PathBuf,
    /// The ZIP to write (a lowercase `name.zip` in an existing folder; never
    /// overwritten). Default: `lbench-bugbundle.zip` inside the run folder.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Also include a redacted tail of the launcher's play.log and matched_lines.json.
    #[arg(long)]
    pub include_launcher_tail: bool,
}

/// CLI entry point for `bugbundle`.
pub fn run_bugbundle(args: BugbundleArgs) -> ExitCode {
    use crate::bugbundle as bb;
    let env = sys::host_env();
    let needles = sys::host_needles(&env);
    let id = bb::Identity::from_host(env.user_profile.as_deref());
    let run = std::path::absolute(&args.run).unwrap_or(args.run.clone());
    let fail = |e: bb::BundleErr| {
        eprintln!("error: bugbundle refused: {}; nothing was written", sanitize_display(e.code()));
        ExitCode::from(e.exit_code())
    };
    let built = match bb::build(&run, args.include_launcher_tail, &id, &needles) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    print!("{}", built.preview());
    match bb::write_out(&built.zip, &run, args.out.as_deref(), &bb::roots()) {
        Ok(p) => {
            println!("wrote {}", p.display());
            println!("mbench uploads nothing: attach this file yourself if you want to report a problem.");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}
