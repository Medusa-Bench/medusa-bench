// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench setup detect | make-copy | install | uninstall | discard-partial |
//! record-copy`.
//!
//! Output contract (the launcher reads it): any number of detail lines, then
//! exactly one last line, `OK: <plain sentence>` (exit 0) or
//! `REFUSED <CODE>: <plain sentence>` (exit 3). The sentences hold no paths.

use crate::{InstallPins, Refusal};
use mbench_detect::config::{self, Config};
use mbench_detect::sys;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(clap::Subcommand, Debug)]
pub enum SetupCmd {
    /// Find larp installs on this PC. Reads folder listings only.
    Detect {
        /// One line per install, JSON.
        #[arg(long)]
        json: bool,
        /// Also look in these folders (validated like a setup path, added to the usual places).
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
    },
    /// Make the separate benchmark copy of the larp package (game data is not copied).
    MakeCopy {
        /// Your own larp install (default: the one `detect` finds, when there is exactly one).
        #[arg(long)]
        from: Option<PathBuf>,
        /// Where the copy goes (default: a folder in your mbench data folder).
        #[arg(long)]
        to: Option<PathBuf>,
        /// Also look in these folders (validated like a setup path, added to the usual places).
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
        /// Do not copy your save into the new copy (by default it is copied; your own save is only read).
        #[arg(long)]
        no_save: bool,
    },
    /// Copy your save files into the benchmark copy (your own save is only read; the copy must hold no save yet).
    ImportSave {
        /// The game folder to copy the save from (default: your game install the copy was made from).
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Stage the pinned ViceHook, Director and PresentMon (nothing is put in your game folders).
    Install {
        /// The folder holding ViceHook.dll, lbench-director.asi and PresentMon-2.6.1-x64.exe (default: `bundle` beside mbench.exe).
        #[arg(long)]
        bundle: Option<PathBuf>,
    },
    /// Remove only what `install` put in place.
    Uninstall,
    /// Remove the unfinished `<target>.partial` folder left by an interrupted make-copy.
    DiscardPartial {
        /// The copy target whose `.partial` folder is removed (default: the default copy target).
        #[arg(long)]
        to: Option<PathBuf>,
    },
    /// Use a folder you already have (a larp package) as the benchmark copy.
    Adopt {
        #[arg(long)]
        path: PathBuf,
    },
    /// Is this larp package a game build we support? (UNSUPPORTED_BUILD when not.)
    Verdict {
        #[arg(long)]
        path: PathBuf,
    },
    /// Delete the benchmark copy itself. Asks for a confirm word first.
    UninstallCopy {
        /// The word the first run printed.
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Is the pinned PresentMon in place?
    Presentmon,
    /// The Ready summary: GPU, driver, preset.
    Ready {
        #[arg(long, default_value = "default")]
        preset: String,
    },
    /// Read-only setup report: benchmark copy, tools, PresentMon, play install, runtime.
    Status {
        /// One JSON line for the whole report.
        #[arg(long)]
        json: bool,
    },
    /// Start the benchmark copy once so the game creates its saves and settings, then close it (no plugin).
    FirstStart {
        /// The longest wait for the game, in minutes (1 to 120; default 30, or 45 for a copy whose launch settings are inferred).
        #[arg(long)]
        max_minutes: Option<u32>,
    },
    /// Record this benchmark copy's runtime (untested runtimes) and show its code; with --accept, use it.
    RecordCopy {
        /// The 12 characters the first run printed: you agree to run this runtime as untested.
        #[arg(long)]
        accept: Option<String>,
    },
}

/// S-TESTER: print the record outcome lines (digest prefix, named diff).
/// g10: the `first start:` status value while the "not confirmed" note names the copy.
pub const FIRST_START_UNCONFIRMED_LINE: &str = "not confirmed (the game closed or crashed by itself during the first start, before mbench closed it); start the benchmark copy once again: mbench setup first-start";

fn record_lines(d: &crate::record::Done) {
    // S-GENERIC v2 (R6): the engine family, the names it sets and the folders it watches, before the code.
    for l in d.family.iter().flat_map(crate::record::Family::lines) {
        println!("{l}");
    }
    println!("runtime record: {}", d.prefix());
    for l in &d.diff {
        println!("  {l}");
    }
}

/// S-TESTER rule 4: make-copy and adopt take the record (never a consent).
/// A refusal here does not undo the copy; it is shown as a detail line.
fn record_after_setup(env: &mbench_detect::scan::HostEnv, checks: &crate::record::Checks) {
    let Some(root) = config::load().ok().map(|c| c.bench_root) else { return };
    match crate::record::record_copy(env, &root, None, crate::record::Mode::Setup, checks) {
        Ok(d) if d.differs => {
            record_lines(&d);
            println!("note: this copy changed since its runtime was recorded; run mbench setup record-copy to see and accept the change");
        }
        Ok(d) => println!("runtime record: {}", d.prefix()),
        Err(r) if r.code == "COPY_NOT_STARTED" => println!("note: the runtime is recorded after the first start ({}): {} (mbench setup first-start, then mbench setup record-copy)", r.code, r.text),
        Err(r) => println!("note: the runtime was not recorded ({}): {}", r.code, r.text),
    }
}

fn done(text: &str) -> ExitCode {
    println!("OK: {text}");
    ExitCode::SUCCESS
}

fn refused(r: &Refusal) -> ExitCode {
    println!("REFUSED {}: {}", r.code, r.text);
    ExitCode::from(3)
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn effective() -> Result<Config, Refusal> {
    config::load().map_err(|e| Refusal { code: e.code(), text: e.plain().into() })
}

fn default_bundle() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("bundle")))
}

/// [`run_with`] with no process check: a running game cannot be ruled out,
/// so the runtime record step refuses (fail closed).
pub fn run(cmd: SetupCmd) -> ExitCode {
    run_with(cmd, &crate::record::Checks { game_running: &|| true, import_save: &crate::record::no_import })
}

pub fn run_with(cmd: SetupCmd, checks: &crate::record::Checks) -> ExitCode {
    let env = sys::host_env();
    match cmd {
        SetupCmd::Detect { json, scan_root } => {
            let found = crate::detect(&env, &scan_root);
            let cfg = config::load().unwrap_or_default();
            for p in &found.packages {
                let role = if !config::disjoint(p, &cfg.bench_root) || config::read_marker(p).is_some() { "benchmark-copy" } else { "install" };
                if json {
                    println!("{}", serde_json::json!({ "role": role, "path": p.to_string_lossy() }));
                } else {
                    println!("found ({role}): {}", p.display());
                }
            }
            let runners = mbench_detect::runners::discover(&env, &found.runner_roots());
            for r in &runners {
                let build = r.game_build.as_deref().unwrap_or("unknown");
                if json {
                    println!("{}", serde_json::json!({ "role": "runner", "launcher": r.launcher, "runner_exe": r.exe.to_string_lossy(), "game_build": r.game_build }));
                } else {
                    println!("runner ({}): {} [game build: {build}]", r.launcher, r.exe.display());
                }
            }
            let n = crate::play_candidates(&found, &cfg).len() as u64;
            if found.truncated {
                println!("note: the search stopped early; use the folder button if yours is not listed");
            }
            done(&if n == 0 { "No larp install found. Use the folder button.".to_string() } else { format!("Found {}.", plural(n, "larp install", "larp installs")) })
        }
        SetupCmd::MakeCopy { from, to, scan_root, no_save } => {
            let cfg = match effective() {
                Ok(c) => c,
                Err(r) => return refused(&r),
            };
            let from = match from.or_else(|| cfg.play_install.clone().filter(|_| config::status().config_present)) {
                Some(f) => f,
                None => {
                    let found = crate::detect(&env, &scan_root);
                    let mut c = crate::play_candidates(&found, &cfg);
                    match c.len() {
                        1 => c.remove(0),
                        0 => return refused(&Refusal { code: "NO_PACKAGE_FOUND", text: "No larp install was found. Choose the folder in the setup list.".into() }),
                        _ => return refused(&Refusal { code: "MANY_PACKAGES_FOUND", text: "More than one larp install was found. Pick the one you play with in the list.".into() }),
                    }
                }
            };
            let to = to.or_else(|| env.local_appdata.as_deref().map(|la| config::store_dir(la).join("bench-copy")));
            let Some(to) = to else { return refused(&Refusal { code: "NO_LOCALAPPDATA", text: "Windows did not say where your user data folder is.".into() }) };
            match crate::make_copy(&env, &from, &to) {
                Ok(d) => {
                    if d.mfg_left_out {
                        println!("note: bin\\mfg was left out of the copy (it is never copied)");
                    }
                    if d.root_loadables_left_out > 0 {
                        println!("note: {} in the package's top folder {} left out of the copy (the game starts from bin)", plural(d.root_loadables_left_out, "program file", "program files"), if d.root_loadables_left_out == 1 { "was" } else { "were" });
                    }
                    // Save import: the new copy gets the install's save (the install is only read).
                    // Merge with S-GENERIC: only a play install with bin\larp.exe is a save source.
                    if !no_save && crate::record::engine_is_larp_exe(&from) {
                        match (checks.import_save)() {
                            Ok(Some(line)) => println!("{line}"),
                            Ok(None) => println!("note: your game install has no save yet, so none was copied"),
                            Err(r) => println!("note: the save was not copied ({}): {} The save stays on the to-do list.", r.code, r.text),
                        }
                    }
                    record_after_setup(&env, checks);
                    let skipped = if d.skipped_links > 0 { format!(" ({} skipped)", plural(d.skipped_links, "link", "links")) } else { String::new() };
                    done(&format!("The benchmark copy is ready ({}{skipped}). Your own game install was not changed.", plural(d.files, "file", "files")))
                }
                Err(r) => refused(&r),
            }
        }
        SetupCmd::Install { bundle } => {
            let cfg = match effective() {
                Ok(c) => c,
                Err(r) => return refused(&r),
            };
            let Some(bundle) = bundle.or_else(default_bundle) else { return refused(&Refusal { code: "BUNDLE_MISSING", text: "The tools folder was not found.".into() }) };
            match crate::install(&env, &cfg, &bundle, &InstallPins::real()) {
                Ok(d) => done(&format!("The benchmark tools are ready ({} new, {} already in place). Nothing was put in your game folders.", d.written, d.already_there)),
                Err(r) => refused(&r),
            }
        }
        SetupCmd::DiscardPartial { to } => {
            let Some(to) = to.or_else(|| env.local_appdata.as_deref().map(|la| config::store_dir(la).join("bench-copy"))) else {
                return refused(&Refusal { code: "NO_LOCALAPPDATA", text: "Windows did not say where your user data folder is.".into() });
            };
            match crate::wizard::discard_partial(&env, &to) {
                Ok(n) => done(&format!("Removed the unfinished copy ({}). Press Make the benchmark copy again.", plural(n, "file", "files"))),
                Err(r) => refused(&r),
            }
        }
        SetupCmd::Adopt { path } => match crate::wizard::adopt(&env, &path) {
            Ok(_) => {
                // S-GENERIC (G2): adopt copies nothing; a bin\mfg folder in the adopted
                // folder is left where it is and the record step refuses it.
                if mbench_detect::fsread::exists_nofollow(&path.join("bin").join("mfg")) {
                    println!("note: bin\\mfg was left out (adopt copies nothing; remove the folder, then record the copy again)");
                }
                record_after_setup(&env, checks);
                done("This folder is now your benchmark copy. Your own game install was not changed.")
            }
            Err(r) => refused(&r),
        },
        SetupCmd::Verdict { path } => match crate::wizard::require_supported(&path) {
            Ok(crate::wizard::Verdict::Supported) => done("This game build is supported."),
            Ok(_) => done("The game build could not be checked (game-dir.txt is missing or wrong); it will be checked again before a run."),
            Err(r) => refused(&r),
        },
        SetupCmd::UninstallCopy { confirm } => {
            let cfg = match effective() {
                Ok(c) => c,
                Err(r) => return refused(&r),
            };
            match crate::wizard::uninstall_copy(&env, &cfg, confirm.as_deref()) {
                Ok(d) => done(&format!("The benchmark copy was deleted ({}). Your own game install and your results were not touched.", plural(d.files, "file", "files"))),
                Err(r) => refused(&r),
            }
        }
        SetupCmd::Presentmon => match effective().and_then(|c| crate::wizard::presentmon_check(&c)) {
            Ok(()) => done("PresentMon is in place."),
            Err(r) => refused(&r),
        },
        SetupCmd::Ready { preset } => {
            for l in crate::wizard::ready_lines(&preset) {
                println!("{l}");
            }
            done("Ready check done.")
        }
        SetupCmd::Status { json } => {
            use crate::wizard::{CopyStatus, PresentmonStatus, ToolsStatus};
            let st = crate::wizard::setup_state(&env);
            if json {
                println!("{}", serde_json::to_string(&st).unwrap_or_default());
            } else {
                let yn = |b: bool| if b { "yes" } else { "no" };
                let copy = match st.benchmark_copy.status { CopyStatus::Missing => "missing", CopyStatus::NotMarked => "not-marked", CopyStatus::Ready => "ready" };
                let tools = match st.tools.status { ToolsStatus::Installed => "installed", ToolsStatus::Missing => "missing", ToolsStatus::Tampered => "changed", ToolsStatus::Foreign => "foreign", ToolsStatus::OutOfDate => "out of date" };
                let pm = match st.presentmon.status { PresentmonStatus::Ok => "ok", PresentmonStatus::Missing => "missing", PresentmonStatus::Wrong => "wrong" };
                println!("first run: {}", yn(st.first_run));
                println!("config present: {}", yn(st.config_present));
                if let Some(e) = &st.config_error {
                    println!("config error ({}): {}", e.code, e.text);
                }
                println!("benchmark copy [{copy}]: {}", st.benchmark_copy.reason);
                if let Some(p) = &st.benchmark_copy.path {
                    println!("  path: {}", p.display());
                }
                if st.benchmark_copy.status == CopyStatus::Ready {
                    // S-GENERIC order: a generic copy is recorded and accepted before its first start.
                    let rec = st.benchmark_copy.path.as_deref().map(|p| crate::record::record_state(&env, p));
                    let generic_waits = rec.as_ref().is_some_and(|(r, g)| *g && *r != crate::record::RecState::Accepted);
                    println!("first start: {}", if st.first_start_unconfirmed { FIRST_START_UNCONFIRMED_LINE } else if !st.first_start_todo { "done" } else if generic_waits { "to do (after the runtime is recorded and accepted)" } else { "to do" });
                    if let Some((r, g)) = &rec {
                        println!("runtime record: {}", crate::record::record_state_line(r, *g, !st.first_start_todo));
                    }
                    if let Some(l) = &st.import_leftover {
                        println!("save import: {l}");
                    }
                    if st.no_save_todo && st.import_blocked {
                        // D: the import would refuse; the manual step comes first.
                        println!("save: to do (SAVES_REPARSE): This benchmark copy has no save yet, and the save cannot be copied while a link or junction sits beside its saves folder. Action: the manual step in the save import line above.");
                    } else if st.no_save_todo {
                        println!("save: to do ({}): {} Action: mbench setup import-save", mbench_detect::savepaths::COPY_NO_SAVE, mbench_detect::savepaths::COPY_NO_SAVE_TEXT);
                    } else {
                        println!("save: done");
                    }
                }
                println!("tools [{tools}]: {}", st.tools.reason);
                println!("presentmon [{pm}]: {} ({})", st.presentmon.reason, st.presentmon.path.display());
                match &st.play_install.chosen {
                    Some(p) => println!("play install chosen: {}", p.display()),
                    None => println!("play install chosen: no"),
                }
                for p in &st.play_install.detected {
                    println!("play install detected: {}", p.display());
                }
                println!("runtimes detected: {}", st.runtime.runtimes.len());
                match &st.runtime.default {
                    mbench_detect::runtimes::DefaultRuntime::Missing => println!("default runtime: none"),
                    mbench_detect::runtimes::DefaultRuntime::Valid { exe, .. } => println!("default runtime: {} (ok)", exe.display()),
                    mbench_detect::runtimes::DefaultRuntime::Stale { exe } => println!("default runtime: {} (stale)", exe.display()),
                }
            }
            done("Setup status checked.")
        }
        SetupCmd::RecordCopy { accept } => {
            let cfg = match effective() {
                Ok(c) => c,
                Err(r) => return refused(&r),
            };
            match crate::record::record_copy(&env, &cfg.bench_root, accept.as_deref(), crate::record::Mode::Verb, checks) {
                Ok(d) => {
                    record_lines(&d);
                    if d.consented {
                        done("This runtime is recorded and accepted. Runs on it are labelled untested runtime.")
                    } else if d.differs {
                        done(&format!("This copy changed since it was recorded (see the list above). To use it as it is now, run: mbench setup record-copy --accept {}", d.prefix()))
                    } else {
                        done(&format!("This runtime is recorded but not accepted yet. To run it as an untested runtime, run: mbench setup record-copy --accept {}", d.prefix()))
                    }
                }
                Err(r) => refused(&r),
            }
        }
        // The launch lives in the mbench binary (it intercepts this verb before here).
        SetupCmd::FirstStart { .. } => refused(&Refusal { code: "FIRST_START_FAILED", text: "Run the first start through mbench.exe.".into() }),
        // The save import also lives in the mbench binary (it intercepts this verb).
        SetupCmd::ImportSave { .. } => refused(&Refusal { code: "IMPORT_FAILED", text: "Copy the save through mbench.exe.".into() }),
        SetupCmd::Uninstall => match crate::uninstall(&env) {
            Ok(d) if d.nothing_installed => done("Nothing to remove: the benchmark tools were not set up."),
            Ok(d) if d.kept_changed > 0 => {
                for k in &d.kept {
                    println!("kept (changed since setup): {k}");
                }
                done(&format!("Removed {}. {} left alone because it was changed since setup.", plural(d.removed, "tool file", "tool files"), plural(d.kept_changed, "file was", "files were")))
            }
            Ok(d) if d.restored > 0 => done(&format!("Removed {} and put back {} from backup. The benchmark copy and your results were left in place.", plural(d.removed, "tool file", "tool files"), plural(d.restored, "earlier file", "earlier files"))),
            Ok(d) => done(&format!("Removed {}. The benchmark copy and your results were left in place.", plural(d.removed, "tool file", "tool files"))),
            Err(r) => refused(&r),
        },
    }
}

