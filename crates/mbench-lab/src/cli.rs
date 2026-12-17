// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench lab plan [--package <dir>] [--lab-root <dir>] [--json] [--include-private] [--dstorage snapshot|cold]`.
//!
//! Exit codes: 0 ok; 2 package not found; 3 lab root or seed refused (a reason
//! code is printed, nothing is planned); 4 privacy self-test failed (nothing
//! printed); 5 disk space low (the plan is still printed).

use crate::plan::{build, DstorageMode, Host, Options, Plan};
use crate::render::render_human;
use mbench_core::Needles;
use mbench_detect::sys;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(clap::Subcommand, Debug)]
pub enum LabCmd {
    /// Print the complete ordered list of operations a lab build would perform (dry run).
    Plan(Args),
}

/// Crate-owned arguments (PV-S0-1, PV-S4-4).
#[derive(clap::Args, Debug, Clone)]
pub struct Args {
    /// The larp package folder (the one holding bin\larp.exe).
    #[arg(long)]
    pub package: Option<PathBuf>,
    /// The lab root R (default %LOCALAPPDATA%\lbench). It is never created by `plan`.
    #[arg(long)]
    pub lab_root: Option<PathBuf>,
    /// JSON output (schema mbench-labplan/1).
    #[arg(long)]
    pub json: bool,
    /// Also print absolute paths. Not share-safe.
    #[arg(long)]
    pub include_private: bool,
    /// dstorage policy: `snapshot` (default) or `cold` (no snapshot, cold store every launch).
    #[arg(long, value_enum, default_value = "snapshot")]
    pub dstorage: DstorageMode,
}

/// What `plan` produced, before anything is printed.
#[derive(Debug)]
pub struct Outcome {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

/// The whole command with an injected host and needles (tests use fakes).
pub fn execute(args: &Args, host: &mut Host<'_>, needles: &Needles) -> Outcome {
    let opts = Options { package: args.package.clone(), lab_root: args.lab_root.clone(), dstorage: args.dstorage };
    let plan: Plan = match build(&opts, host, args.include_private) {
        Ok(p) => p,
        Err(r) => return Outcome { code: r.exit, stdout: String::new(), stderr: format!("error: {}\n", r.code) },
    };
    // Privacy self-test over the share-safe output, before anything is printed.
    if !needles.identity_complete() {
        return Outcome { code: 4, stdout: String::new(), stderr: "error: privacy self-test needles incomplete (no user name or profile folder); nothing printed\n".into() };
    }
    let mut shareable = plan.clone();
    shareable.private = None;
    let json = serde_json::to_string_pretty(&plan).expect("serialize");
    let human = render_human(&plan);
    let mut hits = needles.self_test(serde_json::to_string(&shareable).expect("serialize").as_bytes());
    hits.extend(needles.self_test(render_human(&shareable).as_bytes()));
    if !hits.is_empty() {
        let mut kinds: Vec<String> = hits.iter().map(|h| format!("{:?}", h.kind)).collect();
        kinds.dedup();
        return Outcome { code: 4, stdout: String::new(), stderr: format!("error: privacy self-test failed ({}); nothing printed\n", kinds.join(", ")) };
    }
    let code = if plan.disk.verdict == "DISK_SPACE_LOW" { 5 } else { 0 };
    Outcome { code, stdout: if args.json { format!("{json}\n") } else { human }, stderr: String::new() }
}

pub fn run(args: Args) -> ExitCode {
    let env = sys::host_env();
    let system32 = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("System32");
    let needles = sys::host_needles(&env);
    let mut fixed = sys::drive_is_fixed;
    let mut free = |p: &std::path::Path| crate::disk::free_bytes(p);
    let mut host = Host { env, system32, gpu: sys::real_gpu().ok(), drive_is_fixed: &mut fixed, free_bytes: &mut free, budget: mbench_detect::scan::Budget { entries: 2_000_000, time: std::time::Duration::from_secs(120) } };
    let out = execute(&args, &mut host, &needles);
    eprint!("{}", out.stderr);
    print!("{}", out.stdout);
    ExitCode::from(out.code)
}
