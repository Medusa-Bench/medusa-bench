// SPDX-License-Identifier: GPL-3.0-or-later
//! mbench: Medusa Bench host tool. v0: `mbench detect` (S1), `mbench
//! analyze-log` (S2), `mbench report` (S3), `mbench lab plan` (S4), `mbench pm
//! verify-exe` (S5a), `mbench pm check`, `mbench pm self-test` (S5b),
//! `mbench pm capture` and `mbench pm ingest` (S5c), `mbench vh verify` and
//! `mbench vh state` (S6a), `mbench vh script gen|check` and `mbench
//! analyze-vh` (S6b), `mbench pack check|compile|show|corpus` (V1-3),
//! `mbench sweep plan|run|resume|recover|report` (V1-1), `mbench submit
//! --prepare` (V1-7a).

mod attach;
mod clip;
mod director_run;
mod first_start;
mod import_save;
mod display_watch;
mod fullscreen;
mod fingerprint;
mod leftovers;
mod overlay_burn;
mod package_mod;
mod portwatch;
mod hudfeed;
mod progress;
mod session_run;
mod repeat;
mod stop;

use clap::{Parser, Subcommand};
use mbench_detect::{detect, render_human, scan, sys, FoundBy, HostFacts, Input};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "mbench", version, about = "Medusa Bench: read-only larp setup detection")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the effective setup of a larp install (read-only).
    Detect {
        /// The larp package folder (the one holding bin\larp.exe).
        #[arg(long)]
        package: Option<PathBuf>,
        /// JSON output (schema mbench-detect/1).
        #[arg(long)]
        json: bool,
        /// Also print personal data (paths, raw ini text). Not share-safe.
        #[arg(long)]
        include_private: bool,
        /// Test hook: scan these roots instead of the standard ones.
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
    },
    /// List the VIctory-family runtimes found on this PC with status, mods folder and data root. Read-only,
    /// except `--set-default`, which saves the default runtime in the small state folder.
    Runtimes {
        /// JSON output (schema mbench-runtimes/1).
        #[arg(long)]
        json: bool,
        /// Make this runtime (its id, or its exe path) the default of the launcher.
        #[arg(long)]
        set_default: Option<String>,
        /// Test hook: scan these roots instead of the standard ones.
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
    },
    /// Before a run: free disk space on the results drive and how busy the PC is (read-only). Exit 2 when the
    /// disk is too full to run.
    Preflight {
        /// JSON output (schema mbench-preflight/1).
        #[arg(long)]
        json: bool,
    },
    /// The game settings that change results, read from a runtime's settings.ini (read-only).
    GameSettings {
        /// JSON output (schema mbench-game-settings/1).
        #[arg(long)]
        json: bool,
        /// The runtime id or exe path; default is the saved default, else the first found.
        #[arg(long)]
        runtime: Option<String>,
        /// Test hook: scan these roots instead of the standard ones.
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
    },
    /// What a finished run's folder says about how the game ended: a plain crash record, or "no crash seen" (read-only).
    CrashRecord {
        /// A run folder.
        dir: PathBuf,
        /// JSON output (schema mbench-crash/1).
        #[arg(long)]
        json: bool,
    },
    /// Build a zip with the pinned Director plugin to drop into a VIctory-family runtime's mods folder.
    /// The plugin stays dormant until Medusa Bench arms it for a run.
    PackageMod {
        /// Folder to write `mbench-mod-<version>.zip` into.
        #[arg(long)]
        out: PathBuf,
        /// The Director file to package (default: the installed one). Must be the exact pinned build.
        #[arg(long)]
        director: Option<PathBuf>,
    },
    /// Print the launcher compatibility matrix and the verdict for each detected install (read-only).
    Compat {
        /// JSON output (schema mbench-compat/1).
        #[arg(long)]
        json: bool,
        /// Test hook: scan these roots instead of the standard ones.
        #[arg(long, hide = true)]
        scan_root: Vec<PathBuf>,
    },
    /// Parse a larp play.log into meter windows and events (S2).
    AnalyzeLog(mbench_logs::cli::Args),
    /// Turn meter windows into run.json, an offline report.html and a share code (S3).
    Report(mbench_report::cli::Args),
    /// Build a local, privacy-checked submission bundle from a run folder and
    /// print its exact bytes (V1-7a). Nothing is uploaded.
    Submit(mbench_submit::cli::Args),
    /// Write a local, redacted, opt-in ZIP of a run folder for a bug report
    /// (mbench-bugbundle/1). Previews the file list first; nothing is uploaded.
    Bugbundle(mbench_submit::cli::BugbundleArgs),
    /// Lab operations. v0: `lab plan`, a dry run that writes nothing (S4).
    Lab {
        #[command(subcommand)]
        cmd: mbench_lab::cli::LabCmd,
    },
    /// First-time setup (install wizard): `setup detect`, `setup make-copy`,
    /// `setup install`, `setup uninstall`. Never writes in your game install.
    Setup {
        #[command(subcommand)]
        cmd: mbench_setup::cli::SetupCmd,
    },
    /// PresentMon operations: `pm verify-exe`, `pm check` (start nothing),
    /// `pm self-test` (starts PresentMon on mbench itself for 2 s), `pm capture`
    /// and `pm ingest`.
    Pm {
        #[command(subcommand)]
        cmd: PmCmd,
    },
    /// ViceHook operations: `vh verify` (is a file exactly the pinned build;
    /// bytes only, never loaded), `vh state` (read-only check of a larp
    /// package and its three mods search folders) and `vh script gen|check`
    /// (the console test scripts).
    Vh {
        #[command(subcommand)]
        cmd: VhCmd,
    },
    /// Turn copies of ViceHook.log / ViceConsole.log from a run folder into
    /// typed results (S6b). Prints derived numbers, counts and codes only.
    AnalyzeVh {
        /// The folder holding ViceHook.log and/or ViceConsole.log.
        #[arg(long)]
        dir: PathBuf,
        /// JSON output (schema lbench-vh-analyze/1).
        #[arg(long)]
        json: bool,
    },
    /// Score + results card for one or more Director run folders (SC-1).
    Score {
        /// Run folders (each holds vh/, logs/play.log and summary.json).
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// JSON card instead of the text card.
        #[arg(long)]
        json: bool,
        /// Local minus UTC in minutes; inferred from the logs when omitted.
        #[arg(long, allow_hyphen_values = true)]
        tz_offset_minutes: Option<i32>,
    },
    /// Repeatability report (R26 S7): groups comparable pack runs under a runs
    /// folder and reports per-scene spread. Read-only.
    Repeat {
        /// A runs folder (searched a few levels down for pack-run.json folders).
        dir: PathBuf,
        /// JSON report instead of the text report.
        #[arg(long)]
        json: bool,
    },
    /// Offline sharing (R24 S7): export a result as a `.lbshare` file. Sends nothing anywhere.
    Share {
        #[command(subcommand)]
        cmd: ShareCmd,
    },
    /// W3: print a run's evidence for a community lab. Read-only; sends nothing.
    Export {
        #[command(subcommand)]
        cmd: ExportCmd,
    },
    /// Turn a run folder's copied lbench-director.log and ViceHook.log into
    /// typed results (V1-4 §8). Counts, codes and timings only; fail closed.
    AnalyzeDirector {
        /// The folder holding lbench-director.log (and ViceHook.log).
        #[arg(long)]
        dir: PathBuf,
        /// The run verb held the consumed-arm marker (its recorded fact).
        #[arg(long)]
        marker_held: bool,
        /// JSON output (schema lbench-director-analyze/1).
        #[arg(long)]
        json: bool,
    },
    /// Live progress of a Director run folder (UI-1): stage, bars, ETA and the
    /// last event, read-only from its lbench-director.log. Starts nothing.
    Watch {
        /// The run folder (holds vh\\lbench-director.log, or the log itself).
        dir: PathBuf,
        /// Launch i of N, shown in the header.
        #[arg(long, default_value = "1/1")]
        launch: String,
        /// Print one frame and exit.
        #[arg(long)]
        once: bool,
    },
    /// Scene packs (V1-3): validate and compile a pack; nothing is launched
    /// and no plan or canonical JSON is written. Never prints coordinates.
    Pack {
        #[command(subcommand)]
        cmd: PackCmd,
    },
    /// T0 sweeps on the test copy (V1-1, V1-1G). The test root, marker
    /// path, pins and allowlist are compiled in; nothing here overrides them.
    /// `run` and `resume` run the V1-P arm gate for arm `sweep` at preflight
    /// and before every launch.
    Sweep {
        #[command(subcommand)]
        cmd: SweepCmd,
    },
    /// Recover after an interrupted run (SECST-9): restore a saves +
    /// settings.ini snapshot a `pack run` left in the test copy, then the
    /// sweep's own marker recovery. Only the tool's own recovery paths:
    /// never launches, never deletes by hand.
    Recover,
    /// S-OPTI (O2): the run's preset edit of the benchmark copy's `bin\OptiScaler.ini`
    /// (frame generation and the FPS counter off for a frame-generation-off preset), called
    /// by the launch tool after the arm gate; `restore` puts the user's bytes back (also a
    /// part of `mbench recover`). Never touches a launcher runtime's folder.
    #[command(name = "opti-preset", hide = true)]
    OptiPreset {
        #[command(subcommand)]
        cmd: OptiPresetCmd,
    },
    /// Universal mode (U1): measure a game you started yourself, by its process id. No plugin, no profile:
    /// waits for ready (a countdown, or Enter here), then measures K windows of L seconds with PresentMon.
    /// Starts nothing, takes no focus, sends no input, writes only a new run folder `attach-<ms>`.
    /// Content is not controlled, so results are not comparable with standard runs.
    Attach {
        /// The game's process id (Task Manager, Details tab).
        #[arg(long)]
        pid: u32,
        /// Start measuring after this many seconds (switch to the game meanwhile). Default 10.
        #[arg(long, conflicts_with = "ready_enter")]
        ready_after: Option<u32>,
        /// Start measuring after Enter is pressed in this console.
        #[arg(long)]
        ready_enter: bool,
        /// Seconds to wait after ready before the first window.
        #[arg(long, default_value_t = attach::DEFAULT_SETTLE_S)]
        settle: u32,
        /// Number of windows (1 to 20).
        #[arg(long, default_value_t = attach::DEFAULT_WINDOWS)]
        windows: u32,
        /// Seconds per window (5 to 600).
        #[arg(long = "window-s", default_value_t = attach::DEFAULT_WINDOW_S)]
        window_s: u32,
        /// Print attach.json (schema mbench-attach/1) instead of the summary.
        #[arg(long)]
        json: bool,
    },
    /// Make a highlight clip from a recorded run (G10): cuts a few seconds of each
    /// scene's measuring window out of the recording (ffmpeg on PATH), 720p, with
    /// the Medusa Bench logo. Reads the folder, writes only the clip.
    Clip {
        /// Run folder: the recording (.mkv/.mp4, also in rec\), part *.console.txt, night.log.
        dir: PathBuf,
        /// Output file (default: <recording>-clip.mp4 next to the recording).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Target clip length in seconds.
        #[arg(long, default_value_t = 60.0)]
        len: f64,
        /// The recording, when not the newest one in the folder.
        #[arg(long)]
        video: Option<PathBuf>,
        /// Logo image (default: brand\logo-trinacria-v1.jpg found above mbench.exe).
        #[arg(long)]
        logo: Option<PathBuf>,
        /// Trailer cut: fade-in intro card, scene lower thirds with scores, results outro.
        #[arg(long)]
        trailer: bool,
    },
    /// Draw the launcher's progress strip into a recording (T6). The strip is a separate
    /// window that game-window capture does not see; the launcher logs what it showed and
    /// this renders that log over the video (ffmpeg on PATH, built with libass). Writes
    /// only the new video.
    OverlayBurn {
        /// The recording (.mkv/.mp4).
        video: PathBuf,
        /// The launcher's overlay log (default: the newest one in its overlay folder).
        #[arg(long)]
        timeline: Option<PathBuf>,
        /// Output file (default: <recording>-overlay.mp4 next to the recording).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Move the strip later (positive) or earlier (negative) by this many seconds.
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        shift: f64,
        /// UTC epoch ms the recording started at (default: its file time minus its length).
        #[arg(long)]
        video_start_ms: Option<u64>,
    },
}

#[derive(Subcommand)]
enum OptiPresetCmd {
    /// Set the closed keys off for this run (after the arm gate passed on the same bytes).
    Apply {
        /// The preset id (`<res>-<mode>-fg-<off|on>`); a frame-generation-on preset writes nothing.
        #[arg(long)]
        preset: String,
        /// The arm the launch tool's last gate used (`vicehook` or `director-installed`).
        #[arg(long)]
        arm: String,
        /// The root the launch tool's gate evaluated; must be the configured benchmark copy.
        #[arg(long)]
        expect_root: PathBuf,
    },
    /// Put the user's OptiScaler.ini back from a pending preset backup (nothing pending: no-op).
    Restore,
}

#[derive(Subcommand)]
enum ExportCmd {
    /// PortWatch Lab: the evidence line `launcher + version | GPU | CPU | RAM | profile | RT/FG`,
    /// the frame-time summary (avg, 1% low) and the run's frame-time log path.
    Portwatch {
        /// The run folder.
        run: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        tz_offset_minutes: Option<i32>,
    },
}

#[derive(Subcommand)]
enum ShareCmd {
    /// Write the `mbench-share/4` document of one or more run folders (one result) to a file, or print it.
    Export {
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// Output file (`.lbshare`); must not exist yet. Printed when omitted.
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, allow_hyphen_values = true)]
        tz_offset_minutes: Option<i32>,
    },
    /// Check an `.lbshare` file with the plausibility validator (exit 0 ok, 3 findings).
    Validate { file: PathBuf },
}

#[derive(Subcommand)]
enum SweepCmd {
    /// Print the launch list (warm-ups included), the files and keys it
    /// would touch, the planned env and the launch decision. Writes nothing.
    Plan {
        /// The sweep spec (mbench-sweep/1 JSON).
        spec: PathBuf,
    },
    /// Run a sweep (lock, arm gate, recovery, baseline pins, backups,
    /// marker, journal, launches, restore, report).
    Run {
        spec: PathBuf,
        /// Unattended mode: nothing waits for input; recorded in the status line.
        #[arg(long)]
        unattended: bool,
    },
    /// Continue a sweep from its journal (never re-runs a finished launch).
    Resume {
        spec: PathBuf,
        /// The sweep's run id (32 lower-case hex digits).
        #[arg(long)]
        run_id: String,
        #[arg(long)]
        unattended: bool,
    },
    /// Restore the test copy from a leftover sweep marker. Never launches.
    Recover,
    /// Print the candidate config-baseline pins (JSON) for both allowlisted
    /// test-copy files to stdout. Read-only; writes nothing. The main
    /// session reviews and commits the result.
    PinsCapture,
    /// Rebuild table.json, report.html and status.txt for a sweep into a
    /// new report folder. Never touches the test copy, marker or journal.
    Report {
        spec: PathBuf,
        #[arg(long)]
        run_id: String,
    },
}

#[derive(Subcommand)]
enum PackCmd {
    /// Ask the running `pack run` to stop after the current scene: it ends the
    /// game cleanly, restores the saves and records the run as partial. Writes
    /// one small request file; nothing happens when no run is going.
    Stop,
    /// Validate a pack folder (schema, lint, class, budget, timing, proof rules).
    Check {
        /// The pack folder (holding pack.toml and anchors.toml).
        #[arg(long)]
        pack: PathBuf,
        /// Validate a probe pack: the approved probe step it is for
        /// (`ld3-smoke`, `vs-base`, `vs-motion`, `vs-world` or `v01`;
        /// anything else is PROBE_STEP_UNKNOWN).
        #[arg(long, value_name = "STEP")]
        probe: Option<String>,
    },
    /// Check, then encode the plan in memory: prints its record count and
    /// size. Writes no file.
    Compile {
        #[arg(long)]
        pack: PathBuf,
        #[arg(long, value_name = "STEP")]
        probe: Option<String>,
    },
    /// Print ids, classes, durations and hashes of a pack (no coordinates).
    Show {
        #[arg(long)]
        pack: PathBuf,
        #[arg(long, value_name = "STEP")]
        probe: Option<String>,
    },
    /// Write the plan mutation corpus (.lbcorpus files) for V1-4 into an
    /// existing folder, after checking its digest.
    Corpus {
        #[arg(long)]
        out: PathBuf,
    },
    /// V1-4: run one Director launch of the test copy (gate, nonce, arm
    /// event, temp plan, one launch-tool run). Launches the game: run it
    /// only in an approved launch step with its launch and wall-time budget.
    Run {
        #[arg(long, required_unless_present = "session", conflicts_with = "session")]
        pack: Option<PathBuf>,
        /// T5 session mode: chain these packs into ONE game launch (no restart between parts);
        /// each pack still gets its own run folder, hash and score. They must share the probe
        /// step and preset; an fx or vehicle-spawn pack goes last and `--fx` / `--spawn` apply to
        /// it. OL1: under `--probe vs-full` drive packs (OL2: up to 4) may come before the last pack
        /// (`--session v02 v02-drive v02-drive-fast v02-combat --probe vs-full --fx --spawn`); the
        /// Director resets after each drive. A pack or a list that cannot chain is refused (SESSION_CHAIN): run those
        /// one launch each. A bare name (`v02-combat`) is looked up in the repo's `packs` folder.
        #[arg(long, num_args = 2.., value_name = "PACK")]
        session: Vec<PathBuf>,
        /// The approved probe step (`ld3-smoke`, `vs-base`, `vs-motion`,
        /// `vs-world`, `v01`, `vs-fx`, `vs-spawn`, `vs-seat`, `vs-drive`,
        /// `vs-combat` or `vs-full`: flights, drive and combat in one launch).
        #[arg(long, value_name = "STEP")]
        probe: Option<String>,
        /// Launches this approval allows (SECV1-15).
        #[arg(long)]
        max_launches: u32,
        /// Wall time of the launch in minutes (SECV1-15).
        #[arg(long)]
        max_wall_minutes: u32,
        /// L-D2 dormant knob (SECV14-13).
        #[arg(long, hide = true, value_enum)]
        dormant_knob: Option<DormantKnobArg>,
        /// V1-8 MO-2: capture the game's frame times with the pinned PresentMon
        /// (MBENCH_PRESENTMON) and print per-window statistics (numbers only).
        #[arg(long)]
        presentmon: bool,
        /// MO-4: allow a pack with an fx scene (explosions/fire; `--probe
        /// vs-fx` and `fx_opt_in` too). Without it an fx pack is refused.
        #[arg(long)]
        fx: bool,
        /// R20 S3a: allow a pack with the one vehicle spawn (`--probe
        /// vs-spawn`, R21 `vs-seat` or `vs-drive` too; G2 `vs-combat`: up to 3
        /// vehicles in the combat scene). Without it a spawn
        /// pack is refused.
        #[arg(long)]
        spawn: bool,
        /// v0.2: the console profile the game starts with: series-x (default) or series-s.
        #[arg(long = "profile")]
        profile: Option<String>,
        /// v0.2: render resolution: 1080p, 1440p (2k, the default) or 4k.
        #[arg(long)]
        resolution: Option<String>,
        /// v0.2: upscaler mode: native, quality, balanced (default) or performance.
        #[arg(long)]
        upscaler: Option<String>,
        /// v0.2: switch the title's own frame generation on.
        #[arg(long)]
        frame_gen: bool,
        /// v0.2: one id of the closed preset table (replaces --resolution, --upscaler, --frame-gen).
        #[arg(long)]
        preset: Option<String>,
        /// M2: use your own in-game settings (read, never changed); no preset is applied and the
        /// run is tagged personal and not comparable. Replaces the preset options.
        #[arg(long)]
        my_settings: bool,
        /// A-22: whether the progress overlay is shown over the game (`true`/`false`, passed by the
        /// window); recorded in the run record and part of the comparability key.
        #[arg(long)]
        overlay: Option<bool>,
        /// Quick mode: a shortened run (first three positions, half-length flight and drive windows).
        /// Labelled quick in the record and card; compares only with other quick runs.
        #[arg(long)]
        quick: bool,
        /// T3: run with this detected runtime's exe (see `mbench runtimes`); default is the current
        /// LarpCity test copy. Its exe SHA-256 must be pinned (runtime-exe-pins.json) or `--allow-unpinned` given.
        #[arg(long)]
        runtime: Option<PathBuf>,
        /// T3: run with an unpinned runtime exe anyway; recorded in the run record. Needs `--runtime`.
        #[arg(long, requires = "runtime")]
        allow_unpinned: bool,
        /// 0.1.4: the benchmark this launch belongs to (the launcher passes it): standard,
        /// extended, night, skyline, explosions or custom. Kept beside the results and in the
        /// share files, so the parts of one benchmark count as one result. Without it a
        /// `--session` launch is a custom benchmark and a plain launch is none.
        #[arg(long, value_enum, value_name = "TEST")]
        bench: Option<BenchTestArg>,
        /// 0.1.4: the benchmark includes its explosions part.
        #[arg(long, requires = "bench")]
        bench_explosions: bool,
        /// 0.1.4: the benchmark's id (32 lowercase hex), so all its launches share it; default a new random one.
        #[arg(long, requires = "bench", value_name = "HEX")]
        bench_id: Option<Box<str>>,
        /// 0.1.4: this launch is part N of a benchmark run one launch per part (with `--bench-of`).
        #[arg(long, requires_all = ["bench", "bench_of"], conflicts_with = "session", value_name = "N")]
        bench_part: Option<u8>,
        /// 0.1.4: the part count of that benchmark (with `--bench-part`, at most 8).
        #[arg(long, requires = "bench_part", value_name = "N")]
        bench_of: Option<u8>,
    },
}

/// 0.1.4: the closed test words of `pack run --bench` (`mbench_score::share::SESSION_TESTS`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
enum BenchTestArg {
    Standard,
    Extended,
    Night,
    Skyline,
    Explosions,
    Custom,
}

impl BenchTestArg {
    fn word(self) -> &'static str {
        match self {
            BenchTestArg::Standard => "standard",
            BenchTestArg::Extended => "extended",
            BenchTestArg::Night => "night",
            BenchTestArg::Skyline => "skyline",
            BenchTestArg::Explosions => "explosions",
            BenchTestArg::Custom => "custom",
        }
    }
}

/// SECV14-13: the closed dormant-knob enum of `pack run`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum DormantKnobArg {
    OmitEvent,
    OmitEnvNonce,
    PastExpiry,
}

#[derive(Subcommand)]
enum ScriptCmd {
    /// Write <kind>.run and <kind>.restore.run into an existing protected
    /// folder (never replaces a file). Kinds: x10-c1, x10-c2lite, x10-expl,
    /// x10-storm.
    Gen {
        #[arg(long)]
        kind: String,
        /// The out folder (recommended %LOCALAPPDATA%\mbench\vicehook\scripts).
        #[arg(long)]
        out: PathBuf,
        /// The first result index ($k) of the test script (1 for the first
        /// result-producing input of a game session).
        #[arg(long, default_value_t = 1)]
        results_from: u32,
    },
    /// Fail-closed grammar check of a console script. Exit 0 OK, 2 refused
    /// (a code and a line number only).
    Check {
        /// The script file.
        file: PathBuf,
        /// Refuse unless the checked bytes have this SHA-256 (R1-10).
        #[arg(long)]
        expect_sha256: Option<String>,
        /// The test script a restore script declares as its predecessor.
        #[arg(long)]
        pred: Option<PathBuf>,
        /// Refuse unless the predecessor bytes have this SHA-256.
        #[arg(long, requires = "pred")]
        pred_expect_sha256: Option<String>,
        /// JSON output (schema lbench-vh-script-check/1).
        #[arg(long)]
        json: bool,
    },
}

/// `vh state --arm` (closed enum; V1-1G adds `sweep`; V1-4 (PV14-8) adds
/// `director` (pre-copy, wants CLEAN) and `director-installed` (the tool's
/// post-copy re-check, wants PINNED_DIRECTOR)).
#[derive(Clone, Copy, clap::ValueEnum)]
enum ArmArg {
    None,
    Vicehook,
    Sweep,
    Director,
    DirectorInstalled,
}

#[derive(Subcommand)]
enum VhCmd {
    /// Check that a file is exactly the pinned ViceHook build: size, SHA-256,
    /// then PE32+ AMD64 DLL, required exports, imports within the pin and no
    /// network import. Reads bytes only; never loads the file.
    Verify {
        /// The ViceHook.dll to check (an absolute path on a fixed drive).
        #[arg(long)]
        dll: PathBuf,
        /// JSON output (schema lbench-vh-verify/1).
        #[arg(long)]
        json: bool,
    },
    /// Read-only report: are <package>\mods, <package>\bin\mods and
    /// %LOCALAPPDATA%\larp\mods clean, the pinned install, or foreign?
    /// Also the bin\ proxy loaders, the MFG unlocker folders, %TEMP%\ViceHook
    /// and the game build. Exit 0 CLEAN or INSTALLED, 3 FOREIGN.
    State {
        /// The larp package folder (the one holding bin\larp.exe).
        #[arg(long)]
        package: PathBuf,
        /// Compare bin\ against this baseline file (R1-13). Reported as
        /// bin_baseline; it does not change the exit code.
        #[arg(long)]
        bin_baseline: Option<PathBuf>,
        /// Write bin-baseline.json for the current bin\ into --out (an
        /// existing protected folder outside the package); never replaces.
        #[arg(long, requires = "out")]
        write_bin_baseline: bool,
        /// The folder for --write-bin-baseline.
        #[arg(long, requires = "write_bin_baseline")]
        out: Option<PathBuf>,
        /// Also print paths and foreign entry names. Not share-safe.
        #[arg(long)]
        include_private: bool,
        /// Evaluate the V1-P arm gate for this arm against the compiled-in
        /// test-copy pins (reported as arm_gate; the exit code is unchanged).
        #[arg(long, value_enum)]
        arm: Option<ArmArg>,
        /// JSON output (schema lbench-vh-state/1).
        #[arg(long)]
        json: bool,
    },
    /// Print candidate test-copy pins (JSON) for a CLEAN package to stdout.
    /// Writes nothing; the main session reviews and commits the result.
    PinsCapture {
        /// The larp package folder (the one holding bin\larp.exe).
        #[arg(long)]
        package: PathBuf,
    },
    /// Console test scripts: `gen` writes them, `check` checks one.
    Script {
        #[command(subcommand)]
        cmd: ScriptCmd,
    },
}

#[derive(Subcommand)]
enum PmCmd {
    /// V1-8 MO-2: cut a private capture.json to the measured windows of one
    /// Director run, on QPC time, and print per-window frame-time statistics
    /// (numbers only; avg fps, 1% and 0.1% low as 1000/p99 and 1000/p99.9,
    /// p50, p99, longest frame, hitches over 50 and 100 ms, frames; rendered
    /// and displayed bases apart). Reads only capture.json (never a CSV);
    /// starts no process. A window the capture does not cover is
    /// PM_WINDOW_UNCOVERED with no statistics.
    Windows {
        /// capture.json written by `pm capture` / `pm ingest --out` (private).
        #[arg(long)]
        capture: PathBuf,
        /// The run folder holding the raw lbench-director.log (its WINDOW
        /// lines carry the absolute QPC times).
        #[arg(long)]
        director_dir: PathBuf,
        /// vs-window-fps.py JSON of the same run: flags a window whose meter
        /// fps differs from the PresentMon rendered fps by more than 1 %.
        #[arg(long)]
        meter: Option<PathBuf>,
        /// JSON output (schema mbench-pmwindows/1).
        #[arg(long)]
        json: bool,
    },
    /// Locate and verify the pinned PresentMon 2.6.1 exe (path rules, folder
    /// rules, size, SHA-256, Authenticode signer). Starts no process.
    VerifyExe {
        /// The PresentMon-2.6.1-x64.exe to verify (else MBENCH_PRESENTMON).
        #[arg(long)]
        presentmon: Option<PathBuf>,
        /// JSON output (schema mbench-pmverify/1).
        #[arg(long)]
        json: bool,
        /// Test hook (SEC5-9): include this process's loaded module names.
        #[arg(long, hide = true)]
        list_modules: bool,
    },
    /// Permission check, exe verification and a report of leftover mbench ETW
    /// sessions. Starts no process and stops nothing.
    Check {
        /// The PresentMon-2.6.1-x64.exe to verify (else MBENCH_PRESENTMON).
        #[arg(long)]
        presentmon: Option<PathBuf>,
        /// JSON output (schema mbench-pmcheck/1).
        #[arg(long)]
        json: bool,
    },
    /// Run the verified PresentMon for 2 s on mbench itself: the trace session
    /// must start and stop. Stages under %LOCALAPPDATA%\mbench\pm and keeps nothing.
    SelfTest {
        /// The PresentMon-2.6.1-x64.exe to verify (else MBENCH_PRESENTMON).
        #[arg(long)]
        presentmon: Option<PathBuf>,
        /// JSON output (schema mbench-pmselftest/1).
        #[arg(long)]
        json: bool,
    },
    /// Attach the verified PresentMon to a running process (never the System
    /// process or mbench itself) for 1..=900 s and ingest the result:
    /// summary.json (shareable) and capture.json (private) land in the out
    /// folder only when the capture is valid.
    Capture {
        /// The process id to attach to. mbench never starts the target itself.
        #[arg(long)]
        pid: u32,
        /// Capture length in seconds, 1..=3600.
        #[arg(long)]
        seconds: u32,
        /// An existing out folder (default %LOCALAPPDATA%\mbench\pm, created
        /// if absent). Its permissions and those of every folder above it are checked.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also keep the raw capture.csv (private: it holds the process name and id).
        #[arg(long)]
        keep_csv: bool,
        /// The PresentMon-2.6.1-x64.exe to verify (else MBENCH_PRESENTMON).
        #[arg(long)]
        presentmon: Option<PathBuf>,
        /// JSON output (schema mbench-pmcapturerun/1).
        #[arg(long)]
        json: bool,
        /// Bind summary.json to this run-input launch id (1 to 32 characters
        /// from A-Z a-z 0-9 . _ + -); only a bound summary can clear
        /// FG_UNMEASURED, and only for that launch. Give an id that starts
        /// with `-` as `--launch-id=-m1`.
        #[arg(long)]
        launch_id: Option<OsString>,
    },
    /// Read a PresentMon 2.6.1 CSV (default metrics layout) and print its
    /// summary. Starts no process. A file not written by `pm capture` can
    /// never clear FG_UNMEASURED in a report.
    Ingest {
        /// The CSV file (an absolute path on a fixed drive).
        csv: PathBuf,
        /// The process whose frames to keep (needed when the file holds several).
        #[arg(long)]
        pid: Option<u32>,
        /// The QPC frequency (Hz) of the machine that wrote a TimeInQPC file
        /// (default: this machine's, flagged PM_QPC_FREQ_ASSUMED).
        #[arg(long)]
        qpc_freq: Option<u64>,
        /// An existing folder to write summary.json and capture.json into
        /// (valid captures only; its permissions and those above it are checked).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also print the private frame series. Not share-safe.
        #[arg(long)]
        include_private: bool,
        /// JSON output (schema mbench-pmingest/1).
        #[arg(long)]
        json: bool,
    },
}

/// SR1: warn when mbench sits beside DLLs or inside a larp package.
fn own_dir_warning() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) else { return };
    let dlls = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().ends_with(".dll")))
        .unwrap_or(false);
    if dlls {
        eprintln!("warning: mbench's own folder holds .dll files; mbench loads none of them, but keep it in a folder of its own");
    }
    if mbench_detect::fsread::is_plain_file(&dir.join("bin").join("larp.exe")) {
        eprintln!("warning: mbench is inside a larp package folder; keep it in a folder of its own");
    }
}

fn main() -> ExitCode {
    // Constraint 8: before anything else, DLL search = System32 only.
    if !sys::harden_dll_search() {
        eprintln!("error: SetDefaultDllDirectories failed; refusing to continue");
        return ExitCode::from(1);
    }
    own_dir_warning();
    let cli = Cli::parse();
    // R3: the one-time copy of the old data folder, except for the read-only reports.
    if !matches!(cli.cmd, Cmd::Detect { .. } | Cmd::Compat { .. }) {
        mbench_detect::config::migrate_legacy_store_on_start();
    }
    match cli.cmd {
        Cmd::Detect { package, json, include_private, scan_root } => run_detect(package, json, include_private, scan_root),
        Cmd::Compat { json, scan_root } => run_compat(json, scan_root),
        Cmd::Runtimes { json, scan_root, set_default } => run_runtimes(json, scan_root, set_default),
        Cmd::Preflight { json } => run_preflight(json),
        Cmd::GameSettings { json, runtime, scan_root } => run_game_settings(json, runtime, scan_root),
        Cmd::CrashRecord { dir, json } => run_crash_record(&dir, json),
        Cmd::AnalyzeLog(args) => mbench_logs::cli::run(args),
        Cmd::Report(args) => mbench_report::cli::run(args),
        Cmd::Submit(args) => mbench_submit::cli::run(args),
        Cmd::PackageMod { out, director } => package_mod::run(&out, director),
        Cmd::Bugbundle(args) => mbench_submit::cli::run_bugbundle(args),
        Cmd::Lab { cmd: mbench_lab::cli::LabCmd::Plan(args) } => mbench_lab::cli::run(args),
        Cmd::Setup { cmd: mbench_setup::cli::SetupCmd::FirstStart { max_minutes } } => run_first_start(max_minutes),
        Cmd::Setup { cmd: mbench_setup::cli::SetupCmd::ImportSave { from } } => run_import_save(from),
        Cmd::Setup { cmd } => {
            // S-TESTER rule 4: the runtime record refuses while a game runs (or
            // cannot be ruled out) in the configured benchmark copy.
            let running = || {
                let root = mbench_detect::config::load_or_default().bench_root;
                mbench_sweep::spawn::game_pids(&root, &mbench_sweep::spawn::game_exe_names()).is_none_or(|v| !v.is_empty())
            };
            mbench_setup::cli::run_with(cmd, &mbench_setup::record::Checks { game_running: &running, import_save: &import_save::after_make_copy })
        }
        Cmd::Pm { cmd: PmCmd::VerifyExe { presentmon, json, list_modules } } => run_pm_verify(presentmon, json, list_modules),
        Cmd::Pm { cmd: PmCmd::Check { presentmon, json } } => run_pm_check(presentmon, json),
        Cmd::Pm { cmd: PmCmd::SelfTest { presentmon, json } } => run_pm_selftest(presentmon, json),
        Cmd::Pm { cmd: PmCmd::Capture { pid, seconds, out, keep_csv, presentmon, json, launch_id } } => run_pm_capture(pid, seconds, out, keep_csv, presentmon, json, launch_id),
        Cmd::Pm { cmd: PmCmd::Windows { capture, director_dir, meter, json } } => run_pm_windows(&capture, &director_dir, meter.as_deref(), json),
        Cmd::Pm { cmd: PmCmd::Ingest { csv, pid, qpc_freq, out, include_private, json } } => run_pm_ingest(&csv, pid, qpc_freq, out, include_private, json),
        Cmd::Vh { cmd: VhCmd::Verify { dll, json } } => run_vh_verify(&dll, json),
        Cmd::Vh { cmd: VhCmd::PinsCapture { package } } => run_vh_pins_capture(&package),
        Cmd::Vh { cmd: VhCmd::State { package, bin_baseline, write_bin_baseline, out, include_private, arm, json } } => {
            run_vh_state(&package, bin_baseline.as_deref(), if write_bin_baseline { out.as_deref() } else { None }, include_private, arm, json)
        }
        Cmd::Vh { cmd: VhCmd::Script { cmd: ScriptCmd::Gen { kind, out, results_from } } } => run_vh_script_gen(&kind, &out, results_from),
        Cmd::Vh { cmd: VhCmd::Script { cmd: ScriptCmd::Check { file, expect_sha256, pred, pred_expect_sha256, json } } } => run_vh_script_check(&file, expect_sha256.as_deref(), pred.as_deref(), pred_expect_sha256.as_deref(), json),
        Cmd::AnalyzeVh { dir, json } => run_analyze_vh(&dir, json),
        Cmd::Share { cmd } => run_share(cmd),
        Cmd::Score { dirs, json, tz_offset_minutes } => run_score(&dirs, json, tz_offset_minutes),
        Cmd::Export { cmd: ExportCmd::Portwatch { run, tz_offset_minutes } } => run_export_portwatch(&run, tz_offset_minutes),
        Cmd::Repeat { dir, json } => run_repeat(&dir, json),
        Cmd::AnalyzeDirector { dir, marker_held, json } => run_analyze_director(&dir, marker_held, json),
        Cmd::Watch { dir, launch, once } => run_watch(&dir, &launch, once),
        Cmd::Pack { cmd: PackCmd::Run { pack, session, probe, max_launches, max_wall_minutes, dormant_knob, presentmon, fx, spawn, profile, resolution, upscaler, frame_gen, preset, my_settings, overlay, quick, runtime, allow_unpinned, bench, bench_explosions, bench_id, bench_part, bench_of } } => {
            let bench = bench.map(|test| director_run::BenchArg { test: test.word().to_string(), explosions: bench_explosions, id: bench_id.map(String::from), part: bench_part.zip(bench_of) });
            let runtime = runtime.map(|exe| director_run::RuntimeSel { exe, allow_unpinned });
            run_pack_run(pack, session, probe, max_launches, max_wall_minutes, dormant_knob, presentmon, fx, spawn, director_run::ProfileOpts { console: profile, resolution, upscaler, frame_gen, preset, my_settings, overlay, quick }, runtime, bench)
        }
        Cmd::Pack { cmd } => run_pack(cmd),
        Cmd::Sweep { cmd } => run_sweep(cmd),
        Cmd::Recover => run_recover(),
        Cmd::OptiPreset { cmd } => run_opti_preset(cmd),
        Cmd::Attach { pid, ready_after, ready_enter, settle, windows, window_s, json } => {
            let ready = if ready_enter { attach::Ready::Enter } else { attach::Ready::Countdown(ready_after.unwrap_or(attach::DEFAULT_READY_S)) };
            let (code, o, e) = attach::run_cli(attach::Args { pid, ready, settle_s: settle, windows, window_s }, json);
            emit(&sys::host_env(), code, o, e)
        }
        Cmd::Clip { dir, out, len, video, logo, trailer } => clip::run(clip::Args { dir, out, len, video, logo, trailer }),
        Cmd::OverlayBurn { video, timeline, out, shift, video_start_ms } => overlay_burn::run(overlay_burn::Args { video, timeline, out, shift_s: shift, video_start_ms }),
    }
}

/// `mbench recover` (SECST-9): the saves guard's leftover restore, then
/// `sweep recover`. Exit 0 both done (or nothing to do), 2 a part refused
/// (its snapshot or marker stays). N2: while a benchmark run (or another
/// recover) is in progress nothing at all is done: exit 2 with
/// RECOVER_RUN_ACTIVE and one plain line, after N1's short wait for the locks.
fn run_recover() -> ExitCode {
    let host = sys::host_env();
    let (code, out, err) = recover_body();
    emit(&host, code, out, err)
}

/// `mbench setup first-start`: the first start (see `first_start`), then the
/// same clean-up as `mbench recover`. Output contract of `mbench setup`: plain
/// lines (no path; a line that fails the privacy self-test is dropped), then
/// one `OK: ...` (exit 0) or `REFUSED CODE: ...` (exit 3) line.
fn run_first_start(max_minutes: Option<u32>) -> ExitCode {
    use std::io::Write;
    let host = sys::host_env();
    let needles = sys::host_needles(&host);
    let mut say = |l: &str| {
        if needles.self_test(l.as_bytes()).is_empty() {
            println!("{l}");
            let _ = std::io::stdout().flush();
        }
    };
    let report = match first_start::production(max_minutes) {
        Ok(i) => first_start::run(&i, &mut say),
        Err(f) => first_start::Report { result: Err(f), launched: false },
    };
    if report.launched {
        say("first start: cleaning up as after a run");
        let (code, out, err) = recover_body();
        for l in out.lines().chain(err.lines()) {
            say(&format!("clean-up: {l}"));
        }
        if code != 0 {
            say("first start: the clean-up reported a problem; press Recover");
        }
    }
    let (ok, code, text) = match report.result {
        Ok(first_start::Outcome::AlreadyDone) => (true, "", "The first start is already done: this copy has its saves and settings. Nothing was started.".to_string()),
        Ok(first_start::Outcome::Done { .. }) => (true, "", "The first start is done: the game created its saves and settings and was closed. Next: mbench setup record-copy.".to_string()),
        Ok(first_start::Outcome::DoneGeneric { .. }) => (true, "", "The first start is done: the game created its saves and settings inside the benchmark copy and was closed, and your own game data did not change. The runtime record is unchanged, so the copy can run.".to_string()),
        // S-GENERIC (c): nothing proceeds on a CHANGED record; the code opens the launcher's consent card.
        Ok(first_start::Outcome::DoneRecordChanged { .. }) => (false, "COPY_RECORD_CHANGED", format!("The first start is done, but the game wrote into files the runtime record covers. {}", first_start::GENERIC_RECORD_AGAIN_TEXT)),
        Err(f) => (false, f.code, f.text),
    };
    if ok {
        say(&format!("OK: {text}"));
        ExitCode::SUCCESS
    } else {
        say(&format!("REFUSED {code}: {text}"));
        ExitCode::from(3)
    }
}

/// `mbench setup import-save`: copy the save into the benchmark copy (see
/// `import_save`). Output contract of `mbench setup`: one `OK: ...` (exit 0)
/// or `REFUSED CODE: ...` (exit 3) line, no path.
fn run_import_save(from: Option<std::path::PathBuf>) -> ExitCode {
    let r = import_save::production().and_then(|i| import_save::run(&i, from.as_deref()));
    match r {
        Ok(rep) => {
            println!("OK: {}", import_save::done_line(&rep));
            ExitCode::SUCCESS
        }
        Err(f) => {
            println!("REFUSED {}: {}", f.code, f.text);
            ExitCode::from(3)
        }
    }
}

/// S-OPTI (O2): `mbench opti-preset apply|restore`. Exit 0 done or nothing to do,
/// 2 refused (nothing written by this call; a pending edit stays for `mbench recover`).
fn run_opti_preset(cmd: OptiPresetCmd) -> ExitCode {
    use mbench_sweep::optipreset;
    let host = sys::host_env();
    if let Err(e) = mbench_sweep::spawn::elevation_check(&mbench_sweep::spawn::ProcessToken) {
        return emit(&host, 2, String::new(), format!("error: {e}\n"));
    }
    match cmd {
        OptiPresetCmd::Apply { preset, arm, expect_root } => match optipreset::apply(&preset, &arm, &expect_root) {
            Ok(a) if a.wrote => emit(&host, 0, format!("opti-preset: applied ({}); {}\n", a.keys.join(", "), a.note), String::new()),
            Ok(a) => emit(&host, 0, format!("opti-preset: nothing written: {}{}\n", a.note, if a.skipped.is_empty() { String::new() } else { format!(" ({})", a.skipped.join(", ")) }), String::new()),
            Err(e) => emit(&host, 2, String::new(), format!("error: {e}\n")),
        },
        OptiPresetCmd::Restore => match optipreset::restore() {
            Ok(r) => emit(&host, 0, format!("opti-preset: {}\n", restored_line(&r)), String::new()),
            Err(e) => emit(&host, 2, String::new(), format!("error: {e}\n")),
        },
    }
}

/// F3: the restore line when the game changed the file during the run.
const GAME_CHANGED_LINE: &str = "OPTI_PRESET_GAME_CHANGED: The game changed its OptiScaler file during the run. The file was put back as it was before the run.";

/// The plain line for a restore result.
fn restored_line(r: &mbench_sweep::optipreset::Restored) -> &'static str {
    match r {
        mbench_sweep::optipreset::Restored::Nothing => "nothing to restore",
        // F3: its own code and sentence (the file is still put back as it was before the run).
        mbench_sweep::optipreset::Restored::Done { game_changed: true, .. } => GAME_CHANGED_LINE,
        mbench_sweep::optipreset::Restored::Done { wrote: true, .. } => "restored the copy's OptiScaler.ini from the preset backup",
        mbench_sweep::optipreset::Restored::Done { wrote: false, .. } => "the copy's OptiScaler.ini was already the user's file; the preset backup was removed",
    }
}

/// `mbench recover`'s work: (exit code, stdout, stderr). N2: every part
/// (the generic-path recover and the save-import tidy included) runs under
/// [`director_run::recover_when_idle`]; a run in progress: nothing done.
fn recover_body() -> (u8, String, String) {
    use mbench_sweep::spawn::ProcessToken;
    if let Err(e) = mbench_sweep::spawn::elevation_check(&ProcessToken) {
        return (2, String::new(), format!("error: {e}\n"));
    }
    match director_run::recover_when_idle(&director_run::run_lock_names(), director_run::RECOVER_LOCK_WAIT, recover_parts) {
        Ok(r) => r,
        Err(e) => (2, String::new(), format!("error: {e}\n")),
    }
}

/// Every part of `mbench recover`, run under [`director_run::recover_when_idle`]:
/// `(exit code, stdout, stderr)`.
fn recover_parts() -> (u8, String, String) {
    use mbench_sweep::{runner, spawn::ProcessToken};
    let (mut out, mut err, mut code) = (String::new(), String::new(), 0u8);
    // P1-1: with no marked benchmark copy yet (a clean profile before setup) there is
    // nothing to recover: a calm no-op. A damaged setup file keeps its CONFIG_* code.
    match mbench_sweep::paths::configured() {
        Err(e) if mbench_sweep::paths::unconfigured(&e) => {
            out.push_str("recover: nothing to recover (no benchmark copy is set up yet)\n");
            return (0, out, err);
        }
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            return (2, String::new(), err);
        }
        Ok(_) => {}
    }
    match director_run::recover_saves() {
        Ok(lines) => lines.iter().for_each(|l| out.push_str(&format!("{l}\n"))),
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            code = 2;
        }
    }
    // S-OPTI (O2): a preset edit of the copy's OptiScaler.ini a run left: the user's bytes back.
    match mbench_sweep::optipreset::restore() {
        Ok(r) => {
            out.push_str(&format!("opti-preset: {}\n", restored_line(&r)));
            // F3: a note an earlier restore left (no run took it): said once, here.
            let said = matches!(r, mbench_sweep::optipreset::Restored::Done { game_changed: true, .. });
            if mbench_sweep::optipreset::take_game_changed() && !said {
                out.push_str(&format!("opti-preset: {GAME_CHANGED_LINE}\n"));
            }
        }
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            code = 2;
        }
    }
    // S-GENERIC (P1 d): an unfinished run on an untested runtime: compare the real
    // folders with the values before that launch (read only), never restore into them.
    match director_run::recover_generic() {
        Ok(lines) => lines.iter().for_each(|l| out.push_str(&format!("{l}\n"))),
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            code = 2;
        }
    }
    let token = ProcessToken;
    match runner::Ctx::production(&token).and_then(|ctx| runner::recover(&ctx)) {
        Ok(r) => r.lines.iter().for_each(|l| out.push_str(&format!("sweep: {l}\n"))),
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            code = 2;
        }
    }
    // G4: the remaining leftovers (vh marker and files, staging folders, leaked ETW sessions).
    match leftovers::run_production() {
        Ok((lines, ok)) => {
            lines.iter().for_each(|l| out.push_str(&format!("{l}\n")));
            if !ok {
                code = 2;
            }
        }
        Err(e) => {
            err.push_str(&format!("error: {e}\n"));
            code = 2;
        }
    }
    (code, out, err)
}

/// `mbench sweep ...` (V1-1). Exit 0 ok / complete, 2 refused (nothing
/// launched), 3 stopped after launches (see the status line), 4 privacy.
fn run_sweep(cmd: SweepCmd) -> ExitCode {
    use mbench_sweep::{runner, spawn::ProcessToken, RunId};
    let host = sys::host_env();
    let refuse = |e: mbench_sweep::Refusal| emit(&host, 2, String::new(), format!("error: {e}\n"));
    let token = ProcessToken;
    let ctx = match runner::Ctx::production(&token) {
        Ok(c) => c,
        Err(e) => return refuse(e),
    };
    let read_spec = |p: &std::path::Path| {
        mbench_detect::fsread::read_capped(p, mbench_sweep::spec::MAX_BYTES as u64).map_err(|_| mbench_sweep::Refusal::new(mbench_sweep::codes::SPEC_INVALID, "the spec file cannot be read or is larger than 64 KiB"))
    };
    let run_id = |s: &str| RunId::parse(s).ok_or_else(|| mbench_sweep::Refusal::new(mbench_sweep::codes::SPEC_INVALID, "--run-id must be 32 lower-case hex digits"));
    let outcome = |o: runner::Outcome| {
        let mut s = format!("sweep {}: {} launches started, {} failed; codes: {}\n", o.state, o.launches, o.failed, if o.codes.is_empty() { "none".to_string() } else { o.codes.join(", ") });
        s.push_str(&format!("run id {}\n", o.run.hex()));
        if let Some(d) = &o.report_dir {
            s.push_str(&report_line(d, &host));
        }
        for n in &o.notes {
            s.push_str(&note_line(n, &host));
        }
        emit(&host, if o.state == "COMPLETE" { 0 } else { 3 }, s, String::new())
    };
    match cmd {
        SweepCmd::Plan { spec } => match read_spec(&spec).and_then(|b| runner::plan(&ctx, &b)) {
            Ok(o) => emit(&host, 0, o, String::new()),
            Err(e) => refuse(e),
        },
        SweepCmd::Run { spec, unattended } => match read_spec(&spec).and_then(|b| runner::run(&ctx, &b, unattended)) {
            Ok(o) => outcome(o),
            Err(e) => refuse(e),
        },
        SweepCmd::Resume { spec, run_id: id, unattended } => match run_id(&id).and_then(|r| read_spec(&spec).and_then(|b| runner::resume(&ctx, &b, &r, unattended))) {
            Ok(o) => outcome(o),
            Err(e) => refuse(e),
        },
        SweepCmd::PinsCapture => match mbench_sweep::capture::capture(&ctx) {
            Ok(c) => emit(&host, 0, c.stdout, c.stderr),
            Err(e) => refuse(e),
        },
        SweepCmd::Recover => match runner::recover(&ctx) {
            Ok(r) => emit(&host, 0, r.lines.iter().map(|l| format!("{l}\n")).collect(), String::new()),
            Err(e) => refuse(e),
        },
        SweepCmd::Report { spec, run_id: id } => match run_id(&id).and_then(|r| read_spec(&spec).and_then(|b| runner::report(&ctx, &b, &r))) {
            Ok((d, rec)) => emit(&host, 0, mbench_sweep::report::cli_text(&d, &rec), String::new()),
            Err(e) => refuse(e),
        },
    }
}

/// `mbench pack ...` (V1-3). Output carries ids, classes, durations, counts
/// and hashes only: never a coordinate, a nonce or the canonical JSON.
fn run_pack(cmd: PackCmd) -> ExitCode {
    use mbench_pack::pack::{compile, probe_step_from_cli, ProbeMode};
    use mbench_pack::{corpus, fsio, manifest, nonce, plan, vocab};
    let host = sys::host_env();
    let refuse = |e: mbench_pack::PackErr| emit(&host, 2, String::new(), format!("error: {e}\n"));
    // SECV14-5 (PV14-5): `--probe` maps through the one CLI function before
    // the pack is loaded; only `ld3-smoke`, `vs-base`, `vs-motion`, `vs-world` and `v01` are accepted.
    let probe_mode = |p: Option<String>| -> Result<ProbeMode, mbench_pack::PackErr> {
        match p {
            Some(s) => Ok(ProbeMode::On { step: probe_step_from_cli(&s)? }),
            None => Ok(ProbeMode::Off),
        }
    };
    let m = manifest::builtin();
    let load = |pack: &std::path::Path, probe: Option<String>| probe_mode(probe).and_then(|pm| fsio::load_dir(pack).and_then(|f| compile(&f, m, vocab::builtin(), &pm)));
    match cmd {
        PackCmd::Check { pack, probe } => match load(&pack, probe) {
            Ok(c) => emit(&host, 0, format!("ok: pack {} {}: {} positions, {} records, pack_sha256 {}\n", c.pack_id, c.version, c.scenes.len(), c.records.len(), manifest::hex(&c.pack_sha256)), String::new()),
            Err(e) => refuse(e),
        },
        PackCmd::Compile { pack, probe } => {
            let c = match load(&pack, probe) {
                Ok(c) => c,
                Err(e) => return refuse(e),
            };
            let n = match nonce::new_nonce() {
                Ok(n) => n,
                Err(e) => return refuse(e),
            };
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(1);
            match plan::encode(&c, m, &plan::EncodeParams { nonce: n, issued_at_ms: now, offline_asserted: false }) {
                Ok(e) => emit(
                    &host,
                    0,
                    format!("ok: pack {} {}: plan {} records, {} bytes (limit {}), expiry after {} min; nothing written\n", c.pack_id, c.version, c.records.len(), e.bytes.len(), plan::MAX_FILE, (e.expiry_ms - now) / 60_000),
                    String::new(),
                ),
                Err(e) => refuse(e),
            }
        }
        PackCmd::Show { pack, probe } => match load(&pack, probe) {
            Ok(c) => {
                let mut out = format!("pack {} {}\npack_sha256 {}\nmanifest_sha256 {}\nprobe {}\n", c.pack_id, c.version, manifest::hex(&c.pack_sha256), manifest::hex(&m.sha256), if c.probe_enabled { "on" } else { "off" });
                for s in &c.scenes {
                    out.push_str(&format!("pos {} scene {} class {} duration {} s records {} {}\n", s.position, s.id, s.class, s.duration_s, s.records, if s.warm { "warm" } else { "first-hit" }));
                }
                out.push_str(&format!("run length up to {} min\n", c.max_run_ms / 60_000));
                emit(&host, 0, out, String::new())
            }
            Err(e) => refuse(e),
        },
        PackCmd::Corpus { out } => {
            let roots = mbench_detect::guard::protected_roots(&host, None);
            match corpus::write_out(&out, &roots, m, corpus::COMMITTED_SHA256) {
                Ok(files) => emit(&host, 0, format!("ok: wrote {} corpus files, digest {}\n", files.len(), corpus::COMMITTED_SHA256.trim()), String::new()),
                Err(e) => refuse(e),
            }
        }
        // Dispatched to run_pack_run before run_pack is called.
        PackCmd::Stop => match mbench_detect::out::state_dir() {
            Some(d) => match mbench_detect::out::put_state_file(&d, mbench_detect::out::STOP_FILE, b"stop after the current scene\n") {
                Ok(()) => emit(&host, 0, "ok: stop requested; a running pack run ends after its current scene\n".to_string(), String::new()),
                Err(_) => emit(&host, 2, String::new(), "error: STOP_REQUEST_FAILED: the request file could not be written\n".into()),
            },
            None => emit(&host, 2, String::new(), "error: STOP_REQUEST_FAILED: LOCALAPPDATA is unknown\n".into()),
        },
        PackCmd::Run { .. } => emit(&host, 2, String::new(), "error: PACK_RUN_ARGS: internal dispatch\n".into()),
    }
}

/// Read a script file once (path rules of `vh verify`: fixed drive, no
/// reparse point on any component; a plain file; at most `READ_CAP` bytes).
fn read_script(p: &std::path::Path) -> Result<Vec<u8>, mbench_vicehook::script::ScriptErr> {
    use mbench_detect::fsread::{self, ReadErr};
    use mbench_vicehook::script::{Code, ScriptErr, READ_CAP};
    mbench_vicehook::verify::check_path(p).map_err(|_| ScriptErr::file(Code::ReadFailed))?;
    fsread::read_capped(p, READ_CAP).map_err(|e| ScriptErr::file(if e == ReadErr::TooLarge { Code::TooLarge } else { Code::ReadFailed }))
}

/// `vh script check` (S6b, §5.2, R1-10, R1-23). FILE and PFILE are each read
/// once; the hashes and the check run over those buffers.
fn run_vh_script_check(file: &std::path::Path, expect: Option<&str>, pred: Option<&std::path::Path>, pred_expect: Option<&str>, json: bool) -> ExitCode {
    use mbench_vicehook::script;
    const SCHEMA: &str = "lbench-vh-script-check/1";
    let host = sys::host_env();
    let bad_arg = |what: &str| emit(&host, 2, String::new(), format!("error: VH_ARG_INVALID: {what} must be 64 hex digits\n"));
    let expect = match expect.map(script::parse_sha256_arg) {
        Some(None) => return bad_arg("--expect-sha256"),
        Some(Some(h)) => Some(h),
        None => None,
    };
    let pred_expect = match pred_expect.map(script::parse_sha256_arg) {
        Some(None) => return bad_arg("--pred-expect-sha256"),
        Some(Some(h)) => Some(h),
        None => None,
    };
    let res = read_script(file).and_then(|fb| match pred {
        Some(pp) => {
            // A predecessor that cannot be read is not a valid test script.
            let pb = read_script(pp).map_err(|_| script::ScriptErr { code: script::Code::PredInvalid, line: Some(1) })?;
            script::check(&fb, expect, Some((&pb, pred_expect)))
        }
        None => script::check(&fb, expect, None),
    });
    match res {
        Ok(c) => {
            let out = if json {
                let pred = c.pred.as_ref().map(|(id, rf, n)| serde_json::json!({ "id": id, "results_from": rf, "results": n }));
                serde_json::to_string_pretty(&serde_json::json!({
                    "schema": SCHEMA, "ok": true, "id": c.id(), "lines": c.lines, "results": c.results(),
                    "results_from": c.header.results_from, "pred": pred, "total_wait_ms": c.total_wait_ms,
                    "sha256": mbench_vicehook::pin::hex(&c.sha256),
                }))
                .expect("serialize")
                    + "\n"
            } else {
                c.summary() + "\n"
            };
            emit(&host, 0, out, String::new())
        }
        Err(e) => {
            let out = if json { serde_json::to_string_pretty(&serde_json::json!({ "schema": SCHEMA, "ok": false, "code": e.code.as_str(), "line": e.line })).expect("serialize") + "\n" } else { String::new() };
            emit(&host, 2, out, format!("error: {}\n", e.render()))
        }
    }
}

/// `vh script gen` (S6b, §5.3, R1-11, R1-23): writes through `out.rs` only.
fn run_vh_script_gen(kind: &str, out: &std::path::Path, results_from: u32) -> ExitCode {
    use mbench_vicehook::script::{self, Kind};
    let host = sys::host_env();
    let Some(k) = Kind::parse(kind) else {
        return emit(&host, 2, String::new(), "error: VH_ARG_INVALID: --kind must be one of x10-c1, x10-c2lite, x10-expl, x10-storm\n".into());
    };
    // Read once here and injected (R1-22 short-name rule for generated text).
    let computer_name = std::env::var("COMPUTERNAME").ok();
    match script::write_scripts(out, &host, computer_name.as_deref(), k, results_from) {
        Ok((t, r)) => {
            let line = |c: &script::Checked| format!("wrote {}.run: {} lines, {} results, total wait {} ms, sha256 {}\n", c.id(), c.lines, c.results(), c.total_wait_ms, mbench_vicehook::pin::hex(&c.sha256));
            emit(&host, 0, line(&t) + &line(&r), String::new())
        }
        Err(e) => {
            let detail = match &e {
                script::GenErr::Check(se) => format!(" ({})", se.render()),
                _ => String::new(),
            };
            emit(&host, e.exit(), String::new(), format!("error: {}: nothing written{detail}\n", e.code()))
        }
    }
}

/// `analyze-vh` (S6b, §7, R1-15). Exit 0 analysed, 2 bad --dir or no log,
/// 3 a log refused (fail closed), 4 privacy, 5 parser panic.
fn run_analyze_vh(dir: &std::path::Path, json: bool) -> ExitCode {
    use mbench_vicehook::log;
    let host = sys::host_env();
    if mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return emit(&host, 2, String::new(), "error: VH_LOG_DIR_INVALID: --dir must be an existing folder on a fixed drive, not through a junction or link\n".into());
    }
    let a = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| log::analyze_dir(dir))) {
        Ok(a) => a,
        Err(_) => return emit(&host, 5, String::new(), "error: VH_LOG_PANIC: the parser panicked; no data produced\n".into()),
    };
    let code = a.exit();
    let out = if json { serde_json::to_string_pretty(&a).expect("serialize") + "\n" } else { log::human(&a) };
    let err = if code == 2 { "error: VH_LOG_MISSING: neither ViceHook.log nor ViceConsole.log is in --dir\n".to_string() } else { String::new() };
    emit(&host, code, out, err)
}

/// MO-3 (SECMO3-8; SECMO-11: the Rust analyzer is the one source of window
/// verdicts): the analyzer's per-window exclusions (MOTION, DENSITY, clock and
/// weather drift) applied to a run's meter cut; a Director log the analyzer
/// refuses makes the run unusable (fail closed).
fn apply_window_verdicts(r: &mut mbench_score::RunInput, dir: &std::path::Path) {
    use mbench_vicehook::director_log::{self, HostFacts, LogStatus};
    if r.result.is_err() {
        return;
    }
    let vh = dir.join("vh");
    let a = director_log::analyze(director_log::read_director_log(&vh), mbench_vicehook::log::read_log(&vh, mbench_vicehook::log::HOOK_LOG), HostFacts { marker_held: true });
    if a.director_log != LogStatus::Ok {
        r.result = Err("DIRECTOR_LOG_REFUSED".into());
        return;
    }
    // DM-1: a window during which the game lost foreground (display.json).
    let focus: Vec<director_log::WindowExclusion> = r.meta.display.as_ref().map_or_else(Vec::new, |d| d.focus_lost_scenes().into_iter().map(|scene| director_log::WindowExclusion { scene, codes: vec![mbench_score::display::FOCUS_LOST] }).collect());
    if let Ok(rw) = r.result.as_mut() {
        for x in a.window_exclusions.iter().chain(&focus) {
            for w in rw.windows.iter_mut().filter(|w| w.scene == x.scene) {
                for c in &x.codes {
                    if !w.exclusions.iter().any(|e| e == c) {
                        w.exclusions.push((*c).to_string());
                    }
                }
                w.included = false;
            }
        }
    }
}

/// The analysed runs of run folders (window verdicts applied).
fn score_runs(dirs: &[PathBuf], tz: Option<i32>) -> Vec<mbench_score::RunInput> {
    dirs.iter()
        .map(|d| {
            let mut r = mbench_score::load::load_run(d, tz);
            apply_window_verdicts(&mut r, d);
            r
        })
        .collect()
}

/// The SC-1 card of run folders (the real GPU from the detect crate).
fn score_card(dirs: &[PathBuf], tz: Option<i32>) -> mbench_score::Card {
    card_of(&score_runs(dirs, tz))
}

/// The SC-1 card of analysed runs (the real GPU from the detect crate).
fn card_of(runs: &[mbench_score::RunInput]) -> mbench_score::Card {
    let gpu = sys::real_gpu().ok().map(|g| mbench_score::GpuInfo {
        name: g.name,
        vendor_id: format!("0x{:04x}", g.vendor_id),
        device_id: format!("0x{:04x}", g.device_id),
        driver: g.umd_version,
    });
    mbench_score::build_card(runs, gpu)
}

/// `score` (SC-1). Exit 0 scored (PARTIAL still prints a score), 2 bad
/// folder or timezone, 3 no score (nothing valid to score, or scorefix item 2:
/// folders that must be scored separately, nothing printed).
fn run_score(dirs: &[PathBuf], json: bool, tz: Option<i32>) -> ExitCode {
    let host = sys::host_env();
    if tz.is_some_and(|t| !(-14 * 60..=14 * 60).contains(&t)) {
        return emit(&host, 2, String::new(), "error: SCORE_TZ_OFFSET: --tz-offset-minutes must be within +-840\n".into());
    }
    if let Some(d) = dirs.iter().find(|d| mbench_vicehook::verify::check_path(d).is_err() || !mbench_detect::fsread::is_plain_dir(d)) {
        let _ = d;
        return emit(&host, 2, String::new(), "error: SCORE_DIR_INVALID: each run folder must exist on a fixed drive, not through a junction or link\n".into());
    }
    let runs = score_runs(dirs, tz);
    if let Some((code, why)) = mbench_score::runs_not_poolable(&runs) {
        return emit(&host, 3, String::new(), format!("error: {code}: {why}; nothing scored\n"));
    }
    let card = card_of(&runs);
    let out = if json { mbench_score::render_json(&card) } else { mbench_score::render_text(&card) };
    emit(&host, if card.score.is_some() { 0 } else { 3 }, out, String::new())
}

/// `export portwatch` (W3). Exit 0 printed, 2 bad folder, 3 nothing scored in the folder.
fn run_export_portwatch(run: &std::path::Path, tz: Option<i32>) -> ExitCode {
    let host = sys::host_env();
    if mbench_vicehook::verify::check_path(run).is_err() || !mbench_detect::fsread::is_plain_dir(run) {
        return emit(&host, 2, String::new(), "error: EXPORT_DIR_INVALID: the run folder must exist on a fixed drive, not through a junction or link\n".into());
    }
    let card = score_card(&[run.to_path_buf()], tz);
    let doc = mbench_score::share::from_card(&card, "portwatch");
    let out = portwatch::render(&doc, portwatch::frame_time_log(run).as_deref());
    emit(&host, if card.score.is_some() { 0 } else { 3 }, out, String::new())
}

/// `repeat` (R26 S7). Exit 0 a report, 2 bad folder, 3 no comparable valid run.
fn run_repeat(dir: &std::path::Path, json: bool) -> ExitCode {
    let host = sys::host_env();
    if mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return emit(&host, 2, String::new(), "error: REPEAT_DIR_INVALID: the runs folder must exist on a fixed drive, not through a junction or link\n".into());
    }
    let (mut points, mut skipped) = (Vec::new(), Vec::new());
    for d in repeat::find_run_dirs(dir) {
        let mut r = mbench_score::load::load_run(&d, None);
        apply_window_verdicts(&mut r, &d);
        let name = d.strip_prefix(dir).unwrap_or(&d).display().to_string();
        match repeat::point_from(&r) {
            Ok(p) => points.push(p),
            Err(why) => skipped.push((name, why)),
        }
    }
    let rep = repeat::build_report(points, skipped);
    let out = if json { repeat::render_json(&rep) } else { repeat::render_text(&rep) };
    emit(&host, if rep.groups.is_empty() { 3 } else { 0 }, out, String::new())
}

/// `share export` / `share validate` (R24 S7/S8): offline only.
fn run_share(cmd: ShareCmd) -> ExitCode {
    let host = sys::host_env();
    match cmd {
        ShareCmd::Export { dirs, out, tz_offset_minutes } => {
            if let Some(d) = dirs.iter().find(|d| mbench_vicehook::verify::check_path(d).is_err() || !mbench_detect::fsread::is_plain_dir(d)) {
                let _ = d;
                return emit(&host, 2, String::new(), "error: SHARE_DIR_INVALID: each run folder must exist on a fixed drive, not through a junction or link\n".into());
            }
            let runs = score_runs(&dirs, tz_offset_minutes);
            if let Some((code, why)) = mbench_score::runs_not_poolable(&runs) {
                return emit(&host, 3, String::new(), format!("error: {code}: {why}; nothing exported\n"));
            }
            let card = card_of(&runs);
            let mut doc = mbench_score::share::from_card(&card, &mbench_score::share::new_submission_id());
            // 0.1.4: one run folder that is (a part of) a benchmark names it (read only here).
            if let [d] = dirs.as_slice() {
                doc.session = mbench_score::session::of_dir(d);
            }
            let json = mbench_score::share::to_json(&doc);
            let findings = mbench_score::validate::validate(&doc);
            if !mbench_score::validate::is_ok(&findings) {
                let codes: Vec<&str> = findings.iter().map(|f| f.code).collect();
                return emit(&host, 3, String::new(), format!("error: SHARE_NOT_PLAUSIBLE: {}; nothing exported\n", codes.join(", ")));
            }
            let Some(out) = out else { return emit(&host, 0, json, String::new()) };
            // Privacy self-test before anything is written (same needles as every other output).
            if !sys::host_needles(&host).self_test(json.as_bytes()).is_empty() {
                eprintln!("error: privacy self-test failed; nothing written");
                return ExitCode::from(4);
            }
            if out.extension().and_then(|e| e.to_str()) != Some(mbench_score::share::EXT) {
                return emit(&host, 2, String::new(), "error: SHARE_OUT_EXT: the output file must end in .lbshare\n".into());
            }
            let (Some(parent), Some(name)) = (out.parent().filter(|p| !p.as_os_str().is_empty()).or(Some(std::path::Path::new("."))), out.file_name().and_then(|n| n.to_str())) else {
                return emit(&host, 2, String::new(), "error: SHARE_OUT_WRITE: bad output file name\n".into());
            };
            match mbench_detect::out::write_new_file_in(parent, name, json.as_bytes()) {
                Ok(()) => emit(&host, 0, "exported 1 result (mbench-share/4); nothing was sent anywhere\n".into(), String::new()),
                Err(_) => emit(&host, 2, String::new(), "error: SHARE_OUT_WRITE: could not create the file (lowercase letters, digits, . _ - only; it must not exist yet)\n".into()),
            }
        }
        ShareCmd::Validate { file } => {
            let doc = mbench_detect::fsread::read_capped(&file, 64 * 1024).ok().and_then(|b| mbench_score::share::parse(&String::from_utf8_lossy(&b)));
            let Some(doc) = doc else { return emit(&host, 3, String::new(), "error: SHARE_PARSE: not a valid mbench-share file (mbench-share/1, /2, /3 or /4)\n".into()) };
            let f = mbench_score::validate::validate(&doc);
            let line = if f.is_empty() { "ok\n".to_string() } else { f.iter().map(|x| format!("{}{}\n", if x.error { "ERROR " } else { "warn " }, x.code)).collect() };
            emit(&host, if mbench_score::validate::is_ok(&f) { 0 } else { 3 }, line, String::new())
        }
    }
}

/// `analyze-director` (V1-4 §8, SECV14-11). Exit 0 valid, 2 bad --dir,
/// 3 invalid or refused (fail closed), 4 privacy, 5 parser panic.
fn run_analyze_director(dir: &std::path::Path, marker_held: bool, json: bool) -> ExitCode {
    use mbench_vicehook::director_log;
    let host = sys::host_env();
    if mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return emit(&host, 2, String::new(), "error: DIRECTOR_LOG_DIR_INVALID: --dir must be an existing folder on a fixed drive, not through a junction or link\n".into());
    }
    let a = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| director_log::analyze_dir(dir, director_log::HostFacts { marker_held }))) {
        Ok(a) => a,
        Err(_) => return emit(&host, 5, String::new(), "error: DIRECTOR_LOG_PANIC: the parser panicked; no data produced\n".into()),
    };
    let out = if json {
        serde_json::to_string_pretty(&a).expect("serialize") + "\n"
    } else {
        format!("director log: {:?}; valid {}; invalid [{}]; codes [{}]\n", a.director_log, a.valid(), a.invalid.join(", "), a.codes.join(", "))
    };
    emit(&host, a.exit(), out, String::new())
}

/// `watch` (UI-1). Exit 0 run done (or `--once`), 2 bad arguments, 3 the
/// Director refused.
fn run_watch(dir: &std::path::Path, launch: &str, once: bool) -> ExitCode {
    use mbench_vicehook::director_log;
    let host = sys::host_env();
    let bad = |m: &str| emit(&host, 2, String::new(), format!("error: {m}\n"));
    let launch = match launch.split_once('/').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))) {
        Some((i, n)) if i >= 1 && i <= n => (i, n),
        _ => return bad("--launch must be i/N with 1 <= i <= N"),
    };
    if mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return bad("WATCH_DIR_INVALID: the run folder must exist on a fixed drive, not through a junction or link");
    }
    let read = || director_log::read_director_log(&dir.join("vh")).or_else(|_| director_log::read_director_log(dir)).unwrap_or_default();
    let complete = || mbench_detect::fsread::exists_nofollow(&dir.join("summary.json"));
    let mut live = progress::Live::new(launch, None, progress::stderr_is_tty(), false);
    loop {
        let log = read();
        if once || complete() {
            live.finish(&log);
            break;
        }
        live.update(&log);
        if live.stage().finished() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    ExitCode::from(if live.stage() == progress::Stage::Refused { 3 } else { 0 })
}

/// T5: a bare pack name (no separator, not an existing path) is a folder of the app root's
/// `packs` (only when the app root was found; never `packs` relative to the working directory).
fn resolve_pack_dir(p: PathBuf) -> PathBuf {
    let bare = p.components().count() == 1 && !p.exists();
    if bare {
        if let Some(root) = mbench_sweep::paths::try_repo_root() {
            let c = root.join("packs").join(&p);
            if c.is_dir() {
                return c;
            }
        }
    }
    p
}

/// `pack run` (V1-4). Exit 0 valid run, 2 refused before any launch, 3 the
/// run happened and is invalid.
#[allow(clippy::too_many_arguments)]
fn run_pack_run(pack: Option<PathBuf>, session: Vec<PathBuf>, probe: Option<String>, max_launches: u32, max_wall_minutes: u32, knob: Option<DormantKnobArg>, presentmon: bool, fx: bool, spawn: bool, profile: director_run::ProfileOpts, runtime: Option<director_run::RuntimeSel>, bench: Option<director_run::BenchArg>) -> ExitCode {
    let host = sys::host_env();
    let knob = knob.map(|k| match k {
        DormantKnobArg::OmitEvent => director_run::DormantKnob::OmitEvent,
        DormantKnobArg::OmitEnvNonce => director_run::DormantKnob::OmitEnvNonce,
        DormantKnobArg::PastExpiry => director_run::DormantKnob::PastExpiry,
    });
    let mut all: Vec<PathBuf> = pack.into_iter().chain(session).map(resolve_pack_dir).collect();
    let pack = all.remove(0);
    let args = director_run::PackRunArgs { pack, session: all, probe, max_launches, max_wall_minutes, knob, presentmon, fx, spawn, profile, runtime, bench };
    match director_run::pack_run(args) {
        Ok(o) => {
            let mut out = o.human();
            // SC-1: the results card of this launch (exit code stays the run's).
            // T5: a session launch gives one card per pack; smallfix item 4: each is
            // labelled with its part and pack, then the labelled combined block.
            let cards: Vec<mbench_score::Card> = o.run_dir.iter().chain(o.part_dirs.iter()).filter(|d| mbench_detect::fsread::is_plain_dir(d)).map(|d| score_card(std::slice::from_ref(d), None)).collect();
            if let Some(l) = no_score_line(o.valid, &cards) {
                insert_after_pack_line(&mut out, &l);
            }
            if !cards.is_empty() {
                out.push('\n');
                out.push_str(&mbench_score::render_session_text(&cards.iter().collect::<Vec<_>>()));
            }
            emit(&host, if o.valid { 0 } else { 3 }, out, String::new())
        }
        Err(e) => emit(&host, 2, String::new(), format!("error: {e}\n")),
    }
}

/// A valid run that has no score says why in plain words (one line), instead of
/// leaving "VALID" next to "MBENCH SCORE none". Mixed parts keep their own card lines.
fn no_score_line(valid: bool, cards: &[mbench_score::Card]) -> Option<String> {
    (valid && !cards.is_empty() && cards.iter().all(|c| c.score.is_none())).then(|| format!("VALID run, no score: {}\n", mbench_score::no_score_text(cards.iter().find_map(|c| c.no_score_reason))))
}

/// Put `line` right under the `pack run:` line (the lines before and after are unchanged).
fn insert_after_pack_line(out: &mut String, line: &str) {
    let at = out.find("pack run: ").map_or(0, |i| out[i..].find('\n').map_or(out.len(), |j| i + j + 1));
    out.insert_str(at, line);
}

/// `vh verify` (S6a, §4). Output carries no path; privacy self-test first.
fn run_vh_verify(dll: &std::path::Path, json: bool) -> ExitCode {
    use mbench_vicehook::verify;
    let host = sys::host_env();
    let res = verify::verify(dll);
    let (code, out, err) = match &res {
        Ok(v) => (0u8, if json { serde_json::to_string_pretty(&verify::json(&res)).expect("serialize") + "\n" } else { verify::human(v) }, String::new()),
        Err(e) => {
            let out = if json { serde_json::to_string_pretty(&verify::json(&res)).expect("serialize") + "\n" } else { String::new() };
            (e.exit(), out, format!("error: {}: {}\n", e.code(), e.message()))
        }
    };
    emit(&host, code, out, err)
}

/// `vh pins-capture` (V1-P, SECV1P-13, PV1P-3): print candidate pins for a
/// CLEAN package to stdout. Writes nothing. Exit 0 printed, 2 bad
/// `--package`, 3 not CLEAN or not capturable, 4 privacy self-test.
fn run_vh_pins_capture(package: &std::path::Path) -> ExitCode {
    use mbench_vicehook::state::{self, VhEnv, Verdict};
    let env = VhEnv::from_process();
    let root = match state::check_package(package) {
        Ok(r) => r,
        Err(e) => return emit(&env.host, e.exit(), String::new(), format!("error: {}: {}\n", e.code(), e.message())),
    };
    let report = state::state(&root, &env, &mbench_vicehook::Pin::VICEHOOK, None);
    if report.verdict != Verdict::Clean {
        return emit(&env.host, 3, String::new(), "error: VH_CAPTURE_NOT_CLEAN: vh state is not CLEAN; nothing captured\n".to_string());
    }
    match mbench_vicehook::manifest::capture(&root, report.title_path.as_deref()) {
        Ok(text) => emit(&env.host, 0, text, String::new()),
        Err(e) => emit(&env.host, 3, String::new(), format!("error: {}: nothing captured\n", e.code())),
    }
}

/// `vh state` (S6a, §6.1, R1-2, R1-3, R1-13). Read-only, except the
/// optional `--write-bin-baseline`, which goes through `out.rs`.
fn run_vh_state(package: &std::path::Path, bin_baseline: Option<&std::path::Path>, write_out: Option<&std::path::Path>, include_private: bool, arm: Option<ArmArg>, json: bool) -> ExitCode {
    use mbench_vicehook::state::{self, VhEnv};
    let env = VhEnv::from_process();
    let root = match state::check_package(package) {
        Ok(r) => r,
        Err(e) => {
            let out = if json { serde_json::to_string_pretty(&serde_json::json!({ "schema": state::STATE_SCHEMA, "ok": false, "code": e.code(), "message": e.message() })).expect("serialize") + "\n" } else { String::new() };
            return emit(&env.host, e.exit(), out, format!("error: {}: {}\n", e.code(), e.message()));
        }
    };
    let report = match arm {
        None => state::state(&root, &env, &mbench_vicehook::Pin::VICEHOOK, bin_baseline),
        Some(a) => {
            let arm = match a {
                ArmArg::None => state::Arm::None,
                ArmArg::Vicehook => state::Arm::Vicehook,
                ArmArg::Sweep => state::Arm::Sweep,
                ArmArg::Director => state::Arm::Director,
                ArmArg::DirectorInstalled => state::Arm::DirectorInstalled,
            };
            state::state_with_embedded_gate(&root, &env, &mbench_vicehook::Pin::VICEHOOK, bin_baseline, arm)
        }
    };
    let mut code = report.verdict.exit();
    let mut err = String::new();
    let mut written = false;
    if let Some(dir) = write_out {
        match state::write_baseline(dir, &root, &env, &state::baseline_bytes(&report.bin_dlls)) {
            Ok(()) => written = true,
            Err(e) => {
                err.push_str(&format!("error: {}: bin baseline not written\n", e.code()));
                code = code.max(e.exit());
            }
        }
    }
    let mut doc = serde_json::to_value(&report).expect("serialize");
    if write_out.is_some() {
        doc["bin_baseline_written"] = serde_json::json!(written);
    }
    let mut out = if json { serde_json::to_string_pretty(&doc).expect("serialize") + "\n" } else { state::human(&report) };
    if written && !json {
        out.push_str(&format!("  bin baseline written: {}\n", state::BASELINE_NAME));
    }
    // Privacy self-test over the shareable part, before anything is printed.
    let needles = sys::host_needles(&env.host);
    let mut hits = needles.self_test(out.as_bytes());
    hits.extend(needles.self_test(err.as_bytes()));
    if !hits.is_empty() {
        eprintln!("error: privacy self-test failed; nothing printed");
        return ExitCode::from(4);
    }
    if include_private {
        let p = state::private_json(&root, &report);
        if json {
            doc["private"] = p;
            out = serde_json::to_string_pretty(&doc).expect("serialize") + "\n";
        } else {
            out.push_str("--- private (not share-safe) ---\n");
            out.push_str(&mbench_core::sanitize_display(&serde_json::to_string(&p).unwrap_or_default()));
            out.push('\n');
        }
    }
    print!("{out}");
    eprint!("{err}");
    ExitCode::from(code)
}

/// The PresentMon env: `MBENCH_PRESENTMON` is read here, once, and injected.
fn pm_env() -> mbench_presentmon::PmEnv {
    mbench_presentmon::PmEnv { presentmon: sys::env_knob("MBENCH_PRESENTMON").filter(|v| !v.is_empty()).map(PathBuf::from), host: sys::host_env() }
}

/// Privacy self-test (SR3) over everything about to be printed, then print.
/// Item 3: a folder in a printed line. The user's own folders become their
/// placeholders (`%LOCALAPPDATA%\\mbench\\runs\\...`); a folder that still
/// names the user or the PC becomes `<runs folder>\\<its own name>` (or
/// `<runs folder>`), so `emit`'s privacy self-test never blanks the output.
fn shown_dir(d: &std::path::Path, host: &mbench_detect::scan::HostEnv) -> String {
    use mbench_sweep::realwatch as rw;
    let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let fb = rw::shown_text(&format!("<runs folder>\\{name}"), host);
    rw::shown_folder(d, host, if fb.is_empty() { "<runs folder>" } else { &fb })
}

/// Item 3: the sweep's `report: <dir>` line (always printable).
fn report_line(d: &std::path::Path, host: &mbench_detect::scan::HostEnv) -> String {
    format!("report: {}\n", shown_dir(d, host))
}

/// Item 3: a sweep note that may name a folder (placeholders first; failing
/// that only its sentence; failing that a plain stand-in).
fn note_line(n: &str, host: &mbench_detect::scan::HostEnv) -> String {
    let t = mbench_sweep::realwatch::shown_text(n, host);
    format!("note: {}\n", if t.is_empty() { "a note naming one of your folders was left out" } else { &t })
}

fn emit(host: &mbench_detect::scan::HostEnv, code: u8, out: String, err: String) -> ExitCode {
    let needles = sys::host_needles(host);
    let mut hits = needles.self_test(out.as_bytes());
    hits.extend(needles.self_test(err.as_bytes()));
    if !hits.is_empty() {
        eprintln!("error: privacy self-test failed; nothing printed");
        return ExitCode::from(4);
    }
    print!("{out}");
    eprint!("{err}");
    ExitCode::from(code)
}

fn verify_json(v: &Result<mbench_presentmon::VerifiedExe, mbench_presentmon::PmRefuse>) -> serde_json::Value {
    match v {
        Ok(v) => serde_json::json!({ "ok": true, "version": v.version(), "sha256": v.sha256_hex(), "hash_ok": true, "signer_o": v.signer_o(), "flags": v.flags() }),
        Err(e) => serde_json::json!({ "ok": false, "code": e.code(), "message": e.message() }),
    }
}

fn verify_human(v: &mbench_presentmon::VerifiedExe) -> String {
    format!("PresentMon {} ({})\nhash OK (sha256 {})\nsigned by {}\n", v.version(), mbench_presentmon::pin::PM_ASSET, v.sha256_hex(), v.signer_o())
}

/// S5b §6 `mbench pm check`: steps 1-2 plus the stale-session report (SEC5-5).
/// Starts no process and stops no session. Exit 0 / 2 / 3 / 6.
fn run_pm_check(presentmon: Option<PathBuf>, json: bool) -> ExitCode {
    use mbench_presentmon::perm::{self, TokenFacts};
    use mbench_presentmon::{etw, locate, verify};
    let env = pm_env();
    let state = perm::check();
    let elevated = perm::ProcessToken.elevated();
    let v = locate(presentmon.as_deref(), &env).and_then(|p| verify(&p, &env));
    // F6: a session of a living owner (a run in progress, a test) is not stale.
    let stale = etw::list_leftover(None);
    let code = match &v {
        Err(e) => e.exit(),
        Ok(_) => state.exit(),
    };
    let (stale_names, stale_err) = match &stale {
        Ok(n) => (n.clone(), None),
        Err(e) => (Vec::new(), Some(*e)),
    };
    let stale_cmds: Vec<String> = stale_names.iter().map(|n| format!("logman stop {n} -ets")).collect();
    let (out, err) = if json {
        let doc = serde_json::json!({
            "schema": "mbench-pmcheck/1",
            "perm": state.code(),
            "elevated": elevated,
            "perm_message": state.message(),
            "verify": verify_json(&v),
            "stale_sessions": stale_names,
            "stale_stop_commands": stale_cmds,
            "stale_query_error": stale_err,
        });
        (serde_json::to_string_pretty(&doc).expect("serialize") + "\n", String::new())
    } else {
        let mut o = format!("permission: {} (elevated: {elevated})\n", state.code());
        if let Some(m) = state.message() {
            o.push_str(m);
            o.push('\n');
        }
        let mut e = String::new();
        match &v {
            Ok(v) => o.push_str(&verify_human(v)),
            Err(r) => e.push_str(&format!("error: {}: {}\n", r.code(), r.message())),
        }
        match stale_err {
            Some(c) => o.push_str(&format!("mbench ETW sessions: could not be listed (Windows error {c})\n")),
            None if stale_names.is_empty() => o.push_str("mbench ETW sessions: none left over\n"),
            None => {
                o.push_str("mbench ETW sessions left over (mbench does not stop them; to stop one, run):\n");
                for c in &stale_cmds {
                    o.push_str(&format!("  {c}\n"));
                }
            }
        }
        (o, e)
    };
    emit(&env.host, code, out, err)
}

/// S5b §6 `mbench pm self-test`. Exit 0 OK, 2/3 refused, 5 CSV header drift,
/// 6 needs permission, 7 PresentMon failed / timed out.
fn run_pm_selftest(presentmon: Option<PathBuf>, json: bool) -> ExitCode {
    use mbench_presentmon::selftest::{self, CsvFinding, Input, RealRunner};
    use mbench_presentmon::{etw::OsNonce, locate, perm, verify};
    let env = pm_env();
    let state = perm::check();
    let v = locate(presentmon.as_deref(), &env).and_then(|p| verify(&p, &env));
    let roots = mbench_detect::guard::protected_roots(&env.host, None);
    let r = selftest::run(Input { perm: state, exe: v, host: &env.host, roots: &roots, own_pid: std::process::id() }, &mut OsNonce, &mut RealRunner);
    let csv = csv_word(r.csv);
    let (out, err) = if json {
        let doc = serde_json::json!({
            "schema": "mbench-pmselftest/1",
            "ok": r.exit == 0,
            "state": r.state,
            "perm": r.perm.code(),
            "flags": r.flags,
            "message": r.message,
            "version": r.verified.as_ref().map(|v| v.0),
            "sha256": r.verified.as_ref().map(|v| v.1.clone()),
            "signer_o": r.verified.as_ref().map(|v| v.2.clone()),
            "pm_exit_code": r.pm_exit_code,
            "session_seen": r.session_seen,
            "csv": csv,
            "csv_rows": match r.csv { CsvFinding::HeaderOk { rows } => Some(rows), _ => None },
            "staging_removed": r.staging_removed,
        });
        (serde_json::to_string_pretty(&doc).expect("serialize") + "\n", String::new())
    } else {
        let mut o = format!("permission: {}\n", r.perm.code());
        if let Some((ver, sha, signer)) = &r.verified {
            o.push_str(&format!("PresentMon {ver}: hash OK (sha256 {sha}), signed by {signer}\n"));
        }
        if r.verified.is_some() && r.pm_ran() {
            o.push_str(&format!("trace session seen: {}; CSV: {csv}\n", if r.session_seen { "yes" } else { "no" }));
        }
        for f in &r.flags {
            o.push_str(&format!("note: {f}\n"));
        }
        if r.exit == 0 {
            o.push_str(&r.message);
            o.push('\n');
            (o, String::new())
        } else {
            (o, format!("error: {}: {}\n", r.state, r.message))
        }
    };
    emit(&env.host, r.exit, out, err)
}

fn csv_word(c: mbench_presentmon::selftest::CsvFinding) -> &'static str {
    use mbench_presentmon::selftest::CsvFinding;
    match c {
        CsvFinding::NotChecked => "not checked",
        CsvFinding::Absent => "absent",
        CsvFinding::HeaderOk { .. } => "header ok",
        CsvFinding::HeaderDrift => "header drift",
        CsvFinding::Unreadable => "unreadable",
    }
}

/// Human lines for a capture summary (numbers and codes only).
fn summary_human(s: &mbench_core::pm::PmSummary) -> String {
    use mbench_core::pm::{PmProvenance, PmValidity};
    let fps = |v: Option<f64>| v.map_or("n/a".to_string(), |f| format!("{f:.2}"));
    let origin = match s.provenance {
        PmProvenance::MbenchCapture { .. } => "mbench capture",
        PmProvenance::External => "external file: never clears FG_UNMEASURED",
    };
    let validity = match &s.validity {
        PmValidity::Valid => "valid".to_string(),
        PmValidity::Invalid { codes } => format!("INVALID ({})", codes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")),
    };
    let mut o = format!("PresentMon {} capture ({origin}): {validity}\n", s.pm_version.as_str());
    if let PmProvenance::MbenchCapture { .. } = s.provenance {
        match &s.launch_id {
            Some(id) => o.push_str(&format!("launch: {}\n", id.as_str())),
            None => o.push_str("launch: none (this summary cannot clear FG_UNMEASURED; capture again with --launch-id)\n"),
        }
    }
    o.push_str(&format!("duration {:.3} s, application fps {}, displayed fps {}\n", s.duration_ms / 1000.0, fps(s.app_fps), fps(s.displayed_fps)));
    o.push_str(&format!(
        "frames: {} application, {} Intel XeSS-FG, {} AMD AFMF, {} AMD FSR-FG, {} unknown; {} displayed, {} dropped; frame types tracked: {}\n",
        s.n_application, s.n_intel_xefg, s.n_amd_afmf, s.n_amd_fsr_fg, s.n_unknown, s.n_displayed, s.n_dropped, s.frame_type_tracked
    ));
    o.push_str(&format!("rows: {} ({} unparsed, {} other process, {} other swap chain); csv sha256 {}\n", s.n_rows, s.n_unparsed, s.n_other_pid, s.n_other_swapchain, s.csv_sha256.as_str()));
    for f in &s.flags {
        o.push_str(&format!("note: {}\n", f.as_str()));
    }
    o
}

/// R6-2 / SEC-R6-1: the fixed `--launch-id` refusal text; it never holds the value.
const LAUNCH_ID_INVALID: &str = "the launch id must be 1 to 32 characters from A-Z a-z 0-9 . _ + -; nothing was started";

/// R6-2: `PM_LAUNCH_ID_INVALID` (exit 2) before any exe lookup or process.
fn refuse_bad_launch(json: bool) -> ExitCode {
    let state = "PM_LAUNCH_ID_INVALID";
    let (o, e) = if json {
        let doc = serde_json::json!({
            "schema": "mbench-pmcapturerun/1",
            "ok": false,
            "state": state,
            "perm": null,
            "flags": [],
            "message": LAUNCH_ID_INVALID,
            "version": null,
            "sha256": null,
            "signer_o": null,
            "pm_exit_code": null,
            "session_seen": false,
            "csv": "not checked",
            "csv_rows": null,
            "header_cols": null,
            "header_first_diff": null,
            "summary": null,
            "written": [],
            "kept_csv": false,
            "staging_removed": null,
        });
        (serde_json::to_string_pretty(&doc).expect("serialize") + "\n", String::new())
    } else {
        (String::new(), format!("error: {state}: {LAUNCH_ID_INVALID}\n"))
    };
    emit(&sys::host_env(), 2, o, e)
}

/// S5c §7 `mbench pm capture`. Exit 0 ingested (valid), 2 refused (launch
/// id, pid, seconds, out folder missing, not ASCII), 3 refused
/// (verification, out folder rule, staging, files already present), 4
/// privacy self-test, 5 no frames / CSV refused / capture not valid, 6 needs
/// permission, 7 PresentMon failed / timed out. Prints no path, pid, launch
/// id value (on refusal) or child output.
fn run_pm_capture(pid: u32, seconds: u32, out: Option<PathBuf>, keep_csv: bool, presentmon: Option<PathBuf>, json: bool, launch_id: Option<OsString>) -> ExitCode {
    use mbench_presentmon::capture::{self, Input, DEFAULT_SLACK};
    use mbench_presentmon::selftest::{CsvFinding, RealRunner};
    use mbench_presentmon::{etw::OsNonce, locate, perm, verify};
    // R6-2: validated first (not UTF-8, empty, or not a SafeToken → refused).
    let launch_id = match launch_id {
        None => None,
        Some(v) => match v.to_str().filter(|t| !t.is_empty()).and_then(mbench_core::SafeToken::new) {
            Some(t) => Some(t),
            None => return refuse_bad_launch(json),
        },
    };
    let env = pm_env();
    let state = perm::check();
    let v = locate(presentmon.as_deref(), &env).and_then(|p| verify(&p, &env));
    let roots = mbench_detect::guard::protected_roots(&env.host, None);
    let input = Input { perm: state, exe: v, host: &env.host, roots: &roots, own_pid: std::process::id(), pid, seconds, out: out.as_deref(), keep_csv, slack: DEFAULT_SLACK, launch_id, cancel: None };
    let c = capture::run(input, &mut OsNonce, &mut RealRunner);
    let r = &c.report;
    let csv = csv_word(r.csv);
    let place = if out.is_some() { "the --out folder" } else { "%LOCALAPPDATA%\\mbench\\pm" };
    let (o, e) = if json {
        let doc = serde_json::json!({
            "schema": "mbench-pmcapturerun/1",
            "ok": r.exit == 0,
            "state": r.state,
            "perm": r.perm.code(),
            "flags": r.flags,
            "message": r.message,
            "version": r.verified.as_ref().map(|v| v.0),
            "sha256": r.verified.as_ref().map(|v| v.1.clone()),
            "signer_o": r.verified.as_ref().map(|v| v.2.clone()),
            "pm_exit_code": r.pm_exit_code,
            "session_seen": r.session_seen,
            "csv": csv,
            "csv_rows": match r.csv { CsvFinding::HeaderOk { rows } => Some(rows), _ => None },
            "header_cols": c.header_drift.map(|d| d.0),
            "header_first_diff": c.header_drift.map(|d| d.1),
            "summary": c.summary,
            "written": c.written,
            "kept_csv": r.kept_csv,
            "staging_removed": r.staging_removed,
        });
        (serde_json::to_string_pretty(&doc).expect("serialize") + "\n", String::new())
    } else {
        let mut o = format!("permission: {}\n", r.perm.code());
        if let Some((ver, sha, signer)) = &r.verified {
            o.push_str(&format!("PresentMon {ver}: hash OK (sha256 {sha}), signed by {signer}\n"));
        }
        if r.pm_exit_code.is_some() {
            o.push_str(&format!("trace session seen: {}; CSV: {csv}\n", if r.session_seen { "yes" } else { "no" }));
        }
        if let Some((cols, first)) = c.header_drift {
            o.push_str(&format!("header: {cols} columns, first difference at index {first}\n"));
        }
        if let Some(s) = &c.summary {
            o.push_str(&summary_human(s));
        }
        for f in &r.flags {
            o.push_str(&format!("note: {f}\n"));
        }
        if r.exit == 0 {
            o.push_str(&format!("{}: {} in {place} (summary.json is shareable; capture.json holds the private frame series)\n", r.message, c.written.join(", ")));
            if r.kept_csv {
                o.push_str("capture.csv is private: it holds the process name and id; do not share it\n");
            }
            (o, String::new())
        } else {
            (o, format!("error: {}: {}\n", r.state, r.message))
        }
    };
    emit(&env.host, r.exit, o, e)
}

/// S5c §5.3 `mbench pm ingest <csv>`. Exit 0 valid, 2 refused input (path,
/// missing file, QPC frequency), 3 not a plain file / out folder refused /
/// files already present, 4 privacy self-test, 5 CSV refused or capture not
/// valid. Without `--out` it writes nothing (S5-25c).
/// `pm windows` (V1-8 MO-2). Exit 0 cut printed, 2 unusable input, 5 the
/// capture is not valid / cannot be aligned.
fn run_pm_windows(capture: &std::path::Path, dir: &std::path::Path, meter: Option<&std::path::Path>, json: bool) -> ExitCode {
    use mbench_core::pm::{PmCapture, PmCode, PmValidity};
    use mbench_core::pmwin::{self, WindowSpec};
    let host = sys::host_env();
    let fail = |code: u8, c: &str| emit(&host, code, String::new(), format!("error: {c}\n"));
    if mbench_vicehook::verify::check_path(dir).is_err() || !mbench_detect::fsread::is_plain_dir(dir) {
        return fail(2, "DIRECTOR_LOG_DIR_INVALID");
    }
    let Ok(cap_bytes) = mbench_detect::fsread::read_capped(capture, 256 << 20) else { return fail(2, "PM_CAPTURE_UNREADABLE") };
    let Ok(cap) = serde_json::from_slice::<PmCapture>(&cap_bytes) else { return fail(2, "PM_CAPTURE_UNREADABLE") };
    if cap.summary.check_invariants().is_err() {
        return fail(5, "PM_SUMMARY_INCONSISTENT");
    }
    if cap.summary.validity != PmValidity::Valid {
        return fail(5, "PM_CAPTURE_INVALID");
    }
    let Ok(log) = mbench_vicehook::director_log::read_director_log(dir) else { return fail(2, "DIRECTOR_LOG_UNREADABLE") };
    let Ok(facts) = mbench_vicehook::director_log::parse(&log) else { return fail(2, "DIRECTOR_LOG_UNREADABLE") };
    let specs: Vec<WindowSpec> = facts.windows.iter().map(|w| WindowSpec { scene: w.scene, qpc0_ms: w.qpc0_ms, qpc_ms: w.qpc_ms }).collect();
    let mut report = match pmwin::cut(&cap.private.series, &specs) {
        Ok(r) => r,
        Err(c) => return fail(5, c),
    };
    if cap.summary.flags.contains(&PmCode::PmQpcFreqAssumed) {
        report.flags.push("PM_QPC_FREQ_ASSUMED");
    }
    if let Some(m) = meter {
        let Ok(b) = mbench_detect::fsread::read_capped(m, 8 << 20) else { return fail(2, "METER_UNREADABLE") };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b) else { return fail(2, "METER_UNREADABLE") };
        let Some(ws) = v.get("windows").and_then(|w| w.as_array()) else { return fail(2, "METER_UNREADABLE") };
        let mut vals = Vec::new();
        for w in ws {
            if let (Some(s), Some(f)) = (w.get("scene").and_then(|s| s.as_u64()).and_then(|s| u32::try_from(s).ok()), w.get("fps_mean").and_then(|f| f.as_f64())) {
                vals.push((s, f));
            }
        }
        report.apply_meter(&vals);
    }
    let out = if json { serde_json::to_string_pretty(&report).expect("serialize") + "\n" } else { format!("frame-time basis: {}\n{}", report.low_method, report.human()) };
    emit(&host, 0, out, String::new())
}

fn run_pm_ingest(csv: &std::path::Path, pid: Option<u32>, qpc_freq: Option<u64>, out: Option<PathBuf>, include_private: bool, json: bool) -> ExitCode {
    use mbench_core::pm::{PmProvenance, PmValidity};
    use mbench_presentmon::ingest::{self, IngestErr, QpcFreq, Req};
    let host = sys::host_env();
    let qpc = match qpc_freq {
        Some(hz) => Some(QpcFreq { hz, assumed: false }),
        None => ingest::qpc_frequency().map(|hz| QpcFreq { hz, assumed: true }),
    };
    let res = match qpc {
        Some(qpc) => ingest::ingest_file(csv, &Req { provenance: PmProvenance::External, pinned_header: None, pid, qpc, launch_id: None }),
        None => Err(IngestErr::QpcFreq),
    };
    let (state, code, message, cap, written) = match res {
        Err(e) => (e.code(), e.exit(), e.message(), None, Vec::new()),
        Ok(c) => match &c.summary.validity {
            PmValidity::Invalid { codes } => {
                let first = codes.first().map_or("PM_CAPTURE_INVALID", |x| x.as_str());
                let msg = if out.is_some() { "the capture is not valid; nothing was written" } else { "the capture is not valid" };
                (first, 5, msg.to_string(), Some(c), Vec::new())
            }
            PmValidity::Valid => match &out {
                None => ("OK", 0, "capture ingested".to_string(), Some(c), Vec::new()),
                Some(dir) => {
                    let roots = mbench_detect::guard::protected_roots(&host, None);
                    let needles = sys::host_needles(&host);
                    match ingest::out_files(&c, &needles).and_then(|f| ingest::write_out(dir, &roots, &f)) {
                        Ok(_) => ("OK", 0, "capture ingested".to_string(), Some(c), vec![ingest::SUMMARY_NAME, ingest::CAPTURE_JSON_NAME]),
                        Err(e) => (e.code(), e.exit(), e.message(), Some(c), Vec::new()),
                    }
                }
            },
        },
    };
    let (o, e) = if json {
        let mut doc = serde_json::json!({
            "schema": "mbench-pmingest/1",
            "ok": code == 0,
            "state": state,
            "message": message,
            "summary": cap.as_ref().map(|c| &c.summary),
            "written": written,
        });
        if include_private {
            doc["private"] = serde_json::json!(cap.as_ref().map(|c| &c.private));
        }
        (serde_json::to_string_pretty(&doc).expect("serialize") + "\n", String::new())
    } else {
        let mut o = String::new();
        if let Some(c) = &cap {
            o.push_str(&summary_human(&c.summary));
            if include_private {
                o.push_str("private frame series (not share-safe):\n");
                o.push_str(&serde_json::to_string(&c.private).expect("serialize"));
                o.push('\n');
            }
        }
        if code == 0 {
            if written.is_empty() {
                o.push_str(&format!("{message}\n"));
            } else {
                o.push_str(&format!("{message}: {} in the --out folder (summary.json is shareable; capture.json holds the private frame series)\n", written.join(", ")));
            }
            (o, String::new())
        } else {
            (o, format!("error: {state}: {message}\n"))
        }
    };
    emit(&host, code, o, e)
}

/// S5a: `mbench pm verify-exe`. Exit 0 verified, 2 not configured, 3 refused,
/// 4 privacy self-test hit. Output never carries the exe path.
fn run_pm_verify(presentmon: Option<PathBuf>, json: bool, list_modules: bool) -> ExitCode {
    use mbench_presentmon::{locate, verify, PmEnv};
    let host = sys::host_env();
    // MBENCH_PRESENTMON is read here, once, and injected (never set).
    let env = PmEnv { presentmon: sys::env_knob("MBENCH_PRESENTMON").filter(|v| !v.is_empty()).map(PathBuf::from), host };
    let res = locate(presentmon.as_deref(), &env).and_then(|p| verify(&p, &env));
    let modules = if list_modules { Some(mbench_presentmon::trust::loaded_modules()) } else { None };
    let (code, out, err) = match &res {
        Ok(v) => {
            let mut doc = serde_json::json!({
                "schema": "mbench-pmverify/1",
                "ok": true,
                "version": v.version(),
                "asset": mbench_presentmon::pin::PM_ASSET,
                "sha256": v.sha256_hex(),
                "hash_ok": true,
                "signer_o": v.signer_o(),
                "flags": v.flags(),
            });
            if let Some(m) = &modules {
                doc["modules"] = serde_json::json!(m);
            }
            let human = format!(
                "PresentMon {} ({})\nhash OK (sha256 {})\nsigned by {}\n{}",
                v.version(),
                mbench_presentmon::pin::PM_ASSET,
                v.sha256_hex(),
                v.signer_o(),
                v.flags().iter().map(|f| format!("note: {f} (cryptnet.dll was loaded by the signature check; network retrieval was not allowed)\n")).collect::<String>()
            );
            (0u8, if json { serde_json::to_string_pretty(&doc).expect("serialize") + "\n" } else { human }, String::new())
        }
        Err(e) => {
            let mut doc = serde_json::json!({ "schema": "mbench-pmverify/1", "ok": false, "code": e.code(), "message": e.message() });
            if let Some(m) = &modules {
                doc["modules"] = serde_json::json!(m);
            }
            let out = if json { serde_json::to_string_pretty(&doc).expect("serialize") + "\n" } else { String::new() };
            (e.exit(), out, format!("error: {}: {}\n", e.code(), e.message()))
        }
    };
    // Privacy self-test over everything printed (SR3).
    let needles = sys::host_needles(&env.host);
    let mut hits = needles.self_test(out.as_bytes());
    hits.extend(needles.self_test(err.as_bytes()));
    if !hits.is_empty() {
        eprintln!("error: privacy self-test failed; nothing printed");
        return ExitCode::from(4);
    }
    print!("{out}");
    eprint!("{err}");
    ExitCode::from(code)
}

/// The scan roots of a CLI verb: explicit `--scan-root` values replace the usual
/// roots; otherwise the usual roots plus the persisted custom roots (scan-roots.txt)
/// are used, exactly like the launcher and `pack run`.
fn cli_scan_roots(env: &scan::HostEnv, scan_root: &[PathBuf]) -> Vec<PathBuf> {
    if scan_root.is_empty() {
        scan::roots_with_persisted(env)
    } else {
        scan_root.to_vec()
    }
}

/// The runtime named by `want` (an id or an exe path, case-insensitive); the saved default when `want` is `None`.
fn pick_runtime<'a>(found: &'a [mbench_detect::runtimes::RuntimeInfo], want: Option<&str>) -> Option<&'a mbench_detect::runtimes::RuntimeInfo> {
    match want {
        Some(w) => found.iter().find(|r| r.id.eq_ignore_ascii_case(w) || r.exe.to_string_lossy().eq_ignore_ascii_case(w)),
        None => mbench_detect::out::state_dir().and_then(|d| mbench_detect::runtimes::read_default(&d)).and_then(|e| mbench_detect::runtimes::index_of(found, &e)).and_then(|i| found.get(i)).or_else(|| found.first()),
    }
}

/// b9: why `r` may not be saved as the default runtime (None when it may).
fn set_default_refusal(r: &mbench_detect::runtimes::RuntimeInfo, pins: &[mbench_runtime::exe_pins::ExePin]) -> Option<String> {
    if mbench_detect::runtimes::default_allowed(r, pins) {
        return None;
    }
    let why = match mbench_detect::runtimes::runner_block(r, pins) {
        Err(b) => b.plain(),
        Ok(()) => "Detected - not launchable with this launcher",
    };
    Some(format!("That runtime cannot be saved as the default: {} {}", mbench_core::sanitize_display(&r.display), why))
}

fn run_runtimes(json: bool, scan_root: Vec<PathBuf>, set_default: Option<String>) -> ExitCode {
    let env = sys::host_env();
    let roots = cli_scan_roots(&env, &scan_root);
    let found = mbench_detect::runtimes::list(&env, &scan::scan(&roots, scan::Budget::default()).runner_roots());
    let pins = mbench_runtime::exe_pins::pins();
    if let Some(w) = set_default {
        let Some(r) = pick_runtime(&found, Some(&w)) else {
            eprintln!("No detected runtime matches that id or exe path. Run `mbench runtimes` to see the list.");
            return ExitCode::from(2);
        };
        if let Some(why) = set_default_refusal(r, &pins) {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
        let Some(dir) = mbench_detect::out::state_dir() else {
            eprintln!("No state folder is available on this PC.");
            return ExitCode::from(2);
        };
        return match mbench_detect::runtimes::write_default(&dir, &r.exe) {
            Ok(()) => {
                println!("Default runtime: {} {}", mbench_core::sanitize_display(&r.display), r.version.as_deref().unwrap_or("version unknown"));
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!("Could not save the default runtime.");
                ExitCode::from(2)
            }
        };
    }
    let default = mbench_detect::out::state_dir().and_then(|d| match mbench_detect::runtimes::read_default_validated_with(&d, &found, &pins) {
        mbench_detect::runtimes::DefaultRuntime::Valid { index, .. } => Some(index),
        _ => None,
    });
    if json {
        let v = serde_json::json!({ "schema": "mbench-runtimes/1", "runtimes": found, "default": default });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("Runtimes (Pinned = verified by a live run; Untested = detected, not yet verified; detect only = no verified launch path yet):");
    if found.is_empty() {
        println!("  none found");
    }
    for (i, r) in found.iter().enumerate() {
        println!("  {}{}", mbench_core::sanitize_display(&mbench_detect::runtimes::line(r)), if default == Some(i) { "  (default)" } else { "" });
    }
    ExitCode::SUCCESS
}

fn run_preflight(json: bool) -> ExitCode {
    let facts = mbench_detect::preflight::gather(&mbench_detect::config::load_or_default().runs_root);
    let v = mbench_detect::preflight::judge(&facts);
    if json {
        let j = serde_json::json!({ "schema": "mbench-preflight/1", "free_bytes": facts.free_bytes, "cpu_pct": facts.load.cpu_pct, "gpu_pct": facts.load.gpu_pct, "refuse": v.refuse, "warn": v.warn });
        println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
    } else {
        let pc = |o: Option<f64>| o.map_or("unknown".to_string(), |x| format!("{x:.0} %"));
        println!("Free space for results: {}", facts.free_bytes.map_or("unknown".to_string(), mbench_detect::preflight::gb_text));
        println!("Processor use: {}   Graphics card use: {}", pc(facts.load.cpu_pct), pc(facts.load.gpu_pct));
        match &v.refuse {
            Some(r) => println!("REFUSED: {r}"),
            None if v.warn.is_empty() => println!("Ready: nothing in the way."),
            None => {}
        }
        for w in &v.warn {
            println!("Note: {w}");
        }
    }
    if v.refuse.is_some() { ExitCode::from(2) } else { ExitCode::SUCCESS }
}

fn run_game_settings(json: bool, runtime: Option<String>, scan_root: Vec<PathBuf>) -> ExitCode {
    let env = sys::host_env();
    let roots = cli_scan_roots(&env, &scan_root);
    let found = mbench_detect::runtimes::list(&env, &scan::scan(&roots, scan::Budget::default()).runner_roots());
    let Some(r) = pick_runtime(&found, runtime.as_deref()) else {
        eprintln!("No runtime found (or none matches --runtime).");
        return ExitCode::from(2);
    };
    let s = r.data_root.as_deref().map(mbench_detect::gamesettings::read).unwrap_or_default();
    if json {
        let rows: Vec<_> = s.rows.iter().map(|x| serde_json::json!({ "setting": x.label, "value": x.value })).collect();
        let j = serde_json::json!({ "schema": "mbench-game-settings/1", "runtime": r.id, "found": s.found, "settings": rows });
        println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("{} {} - settings that change results (read-only):", mbench_core::sanitize_display(&r.display), r.version.as_deref().unwrap_or("version unknown"));
    if !s.found {
        println!("  no settings.ini found yet (start the game once so it writes one)");
    }
    for x in &s.rows {
        println!("  {:<18} {}", x.label, mbench_core::sanitize_display(&x.value));
    }
    ExitCode::SUCCESS
}

fn run_crash_record(dir: &std::path::Path, json: bool) -> ExitCode {
    let rec = mbench_detect::crash::classify(&mbench_detect::crash::evidence_from_dir(dir));
    match (&rec, json) {
        (Some(r), true) => println!("{}", serde_json::json!({ "schema": "mbench-crash/1", "crash": true, "kind": format!("{:?}", r.kind), "title": r.title, "plain": r.plain, "hint": r.hint, "vram_pressure": r.vram_pressure })),
        (None, true) => println!("{}", serde_json::json!({ "schema": "mbench-crash/1", "crash": false })),
        (Some(r), false) => println!("{}: {}\nTry: {}", r.title, r.plain, r.hint),
        (None, false) => println!("No crash seen in this run folder."),
    }
    ExitCode::SUCCESS
}

fn run_compat(json: bool, scan_root: Vec<PathBuf>) -> ExitCode {
    let env = sys::host_env();
    let roots = cli_scan_roots(&env, &scan_root);
    let found = mbench_detect::compat::detect_all(&env, &scan::scan(&roots, scan::Budget::default()).runner_roots());
    if json {
        let v = serde_json::json!({ "schema": "mbench-compat/1", "matrix": mbench_runtime::compat::matrix().iter().map(|r| serde_json::json!({"profile": r.profile, "version": r.version, "game_build": r.game_build, "status": r.status, "pins": r.pins, "native_table": r.native_table, "director": r.director, "last_verified": r.last_verified, "note": r.note})).collect::<Vec<_>>(), "installs": found });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("Compatibility matrix (first matching row wins; no row = untested, T0, no pins):");
    for l in mbench_detect::compat::matrix_lines() {
        println!("  {l}");
    }
    println!("\nDetected installs:");
    if found.is_empty() {
        println!("  none");
    }
    for e in &found {
        println!("  {}", mbench_core::sanitize_display(&mbench_detect::compat::entry_line(e)));
    }
    ExitCode::SUCCESS
}

fn run_detect(package: Option<PathBuf>, json: bool, include_private: bool, scan_root: Vec<PathBuf>) -> ExitCode {
    let env = sys::host_env();
    let (pkg, found_by) = match package {
        Some(p) => {
            if !scan::is_package(&p) {
                eprintln!("warning: --package does not look like a larp package (no bin\\larp.exe with BUILD.txt or game-dir.txt)");
            }
            (p, FoundBy::Argument)
        }
        None => {
            let roots = cli_scan_roots(&env, &scan_root);
            let res = scan::scan(&roots, scan::Budget::default());
            if res.truncated {
                eprintln!("warning: scan truncated after {} entries; pass --package", res.entries);
            }
            match res.packages.len() {
                0 => {
                    eprintln!("error: no larp package found; pass --package <dir>");
                    return ExitCode::from(2);
                }
                1 => (res.packages[0].clone(), FoundBy::Scan),
                _ => {
                    eprintln!("error: several larp packages found; pass --package <dir> with one of:");
                    for p in &res.packages {
                        eprintln!("  {}", mbench_core::sanitize_display(&p.to_string_lossy()));
                    }
                    return ExitCode::from(3);
                }
            }
        }
    };
    let adapters = sys::all_adapters().unwrap_or_default();
    let gpus: Vec<sys::Gpu> = adapters.iter().map(|a| a.gpu.clone()).collect();
    let gpu_failed = gpus.is_empty();
    let gpu = gpus.first().cloned();
    // Offline detect has no game window, so no game-monitor HMONITOR is known:
    // the banner vendor and VRAM order pick the adapter (e3 fallback).
    let host = HostFacts { gpu, gpus, adapters, monitor: None, gpu_failed, cpu: sys::cpu_name(), ram_mb: sys::ram_mb(), os_build: sys::os_build() };
    let mut fixed = sys::drive_is_fixed;
    let mut report = detect(Input { package: pkg, found_by, env: &env, host, drive_is_fixed: &mut fixed });
    let private = report.private.take();

    // Privacy self-test over the shareable export, before anything is printed.
    let needles = sys::host_needles(&env);
    let share_json = serde_json::to_vec_pretty(&report).expect("serialize");
    let human = render_human(&report.shareable);
    let mut hits = needles.self_test(&share_json);
    hits.extend(needles.self_test(human.as_bytes()));
    if !hits.is_empty() {
        let mut kinds: Vec<String> = hits.iter().map(|h| format!("{:?}", h.kind)).collect();
        kinds.dedup();
        eprintln!("error: privacy self-test failed ({}); nothing printed", kinds.join(", "));
        return ExitCode::from(4);
    }

    if include_private {
        report.private = private;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&report).expect("serialize"));
    } else {
        print!("{human}");
        if let Some(p) = &report.private {
            println!("--- private (not share-safe) ---");
            println!("{}", mbench_core::sanitize_display(&serde_json::to_string(p).unwrap_or_default()));
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    /// 0.1.4: `pack run --bench` takes exactly the share file's test words, and the
    /// part flags parse only together and never with `--session`.
    #[test]
    fn bench_flags_parse_the_fixed_words_only() {
        use clap::{Parser, ValueEnum};
        let words: Vec<&str> = super::BenchTestArg::value_variants().iter().map(|v| v.word()).collect();
        assert_eq!(words, mbench_score::share::SESSION_TESTS);
        for v in super::BenchTestArg::value_variants() {
            assert_eq!(v.to_possible_value().unwrap().get_name(), v.word());
        }
        let base = ["mbench", "pack", "run", "--pack", "v02", "--max-launches", "1", "--max-wall-minutes", "30"];
        let parse = |extra: &[&str]| super::Cli::try_parse_from(base.iter().chain(extra.iter()));
        let got = |extra: &[&str]| match parse(extra).expect("parses").cmd {
            super::Cmd::Pack { cmd: super::PackCmd::Run { bench, bench_explosions, bench_id, bench_part, bench_of, .. } } => (bench.map(|b| b.word()), bench_explosions, bench_id.map(String::from), bench_part, bench_of),
            _ => panic!("not pack run"),
        };
        assert_eq!(got(&[]), (None, false, None, None, None));
        assert_eq!(got(&["--bench", "explosions", "--bench-explosions"]), (Some("explosions"), true, None, None, None));
        assert_eq!(got(&["--bench", "night", "--bench-id", "0123456789abcdef0123456789abcdef", "--bench-part", "2", "--bench-of", "3"]), (Some("night"), false, Some("0123456789abcdef0123456789abcdef".into()), Some(2), Some(3)));
        for bad in [&["--bench", "full"][..], &["--bench-explosions"], &["--bench-id", "ab"], &["--bench", "standard", "--bench-part", "1"], &["--bench", "standard", "--bench-of", "2"], &["--bench", "standard", "--bench-part", "1", "--bench-of", "300"]] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        let session = super::Cli::try_parse_from(["mbench", "pack", "run", "--session", "v02", "v02-drive", "--max-launches", "1", "--max-wall-minutes", "30", "--bench", "standard", "--bench-part", "1", "--bench-of", "2"]);
        assert!(session.is_err(), "--bench-part never with --session");
    }

    /// A valid run without a score prints a plain reason under its `pack run: VALID` line;
    /// a scored or invalid run prints no such line, and the machine-read prefixes stay.
    #[test]
    fn a_valid_run_without_a_score_says_why() {
        use mbench_score::window::{RunWindows, WindowFps};
        // One armed scene whose only window was left out: valid run, no score.
        let left_out = WindowFps { scene: 0, lines: 10, crowd: None, fps_mean: Some(60.0), fps_min: Some(60.0), ms_per_frame_mean: Some(16.7), exclusions: vec!["FOCUS_LOST".into()], included: false, vram_drop: false, vram_headroom: None };
        let none = || mbench_score::build_card(&[mbench_score::RunInput { label: "r".into(), result: Ok(RunWindows { windows: vec![left_out.clone()], run_exclusions: vec![], armed_scenes: Some(1), game_build: None, skipped: Vec::new() }), meta: mbench_score::RunMeta::default() }], None);
        let c = none();
        assert_eq!((c.score, c.no_score_reason), (None, Some("NO_VALID_WINDOWS")));
        let line = super::no_score_line(true, &[none(), none()]).expect("a line");
        assert_eq!(line, "VALID run, no score: no scene had a usable measurement, so there is nothing to score\n");
        assert!(super::no_score_line(false, &[none()]).is_none(), "an invalid run says so already");
        assert!(super::no_score_line(true, &[]).is_none());
        let mut out = "pack run: VALID; tool exit 0; marker held true; plan 3 records, 3 positions, sha256 ab\ncodes: X\n".to_string();
        super::insert_after_pack_line(&mut out, &line);
        assert_eq!(out, format!("pack run: VALID; tool exit 0; marker held true; plan 3 records, 3 positions, sha256 ab\n{line}codes: X\n"));
        let card = mbench_score::render_text(&c);
        assert!(card.starts_with("MBENCH SCORE none (NO_VALID_WINDOWS): no scene had a usable measurement"), "{card}");
    }

    /// Item 3: the sweep's `report: <dir>` line, its notes and the "saves:
    /// NOT restored" note, with folders in a profile that holds the real user
    /// name, pass the real `host_needles` self-test (so `emit` never blanks the
    /// whole output); the raw lines would not.
    #[test]
    fn item3_printed_folders_pass_the_real_privacy_self_test() {
        let user = std::env::var("USERNAME").unwrap_or_default();
        assert!(user.len() >= 3, "this test needs the real user name");
        let prof = std::path::PathBuf::from(format!(r"C:\Users\{user}"));
        let host = mbench_detect::scan::HostEnv { user_profile: Some(prof.clone()), local_appdata: Some(prof.join(r"AppData\Local")), appdata: Some(prof.join(r"AppData\Roaming")), ..Default::default() };
        let needles = sys::host_needles(&host);
        let clean = |t: &str| needles.self_test(t.as_bytes()).is_empty();
        let d = prof.join(r"AppData\Local\mbench\runs\sweeps\0123abcd");
        assert!(!clean(&format!("report: {}\n", d.display())), "the trap: the raw line names the user");
        let l = report_line(&d, &host);
        assert!(clean(&l), "{l}");
        assert_eq!(l, "report: %LOCALAPPDATA%\\mbench\\runs\\sweeps\\0123abcd\n");
        // A folder outside the user's own folders that still names the user: the stand-in.
        let other = std::path::PathBuf::from(format!(r"D:\{user}-bench\runs\0123abcd"));
        assert_eq!(report_line(&other, &host), "report: <runs folder>\\0123abcd\n");
        let named = std::path::PathBuf::from(format!(r"D:\runs\{user}"));
        assert_eq!(report_line(&named, &host), "report: <runs folder>\n");
        let n = note_line(&format!("kept the partial report: {}", d.display()), &host);
        assert!(clean(&n) && n.contains("%LOCALAPPDATA%"), "{n}");
        let n = note_line(&format!("{}", other.display()), &host);
        assert!(clean(&n), "{n}");
        let raw = format!("saves: NOT restored (SAVES_RESTORE_FAILED: could not write: {}); the snapshot stays", other.display());
        assert!(!clean(&raw));
        let sn = director_run::saves_not_restored_note("SAVES_RESTORE_FAILED", &format!("could not write: {}", other.display()), &host);
        assert!(clean(&sn) && sn.starts_with("saves: NOT restored (SAVES_RESTORE_FAILED: could not write)"), "{sn}");
        let sn = director_run::saves_not_restored_note("SAVES_RESTORE_FAILED", &format!("could not write: {}", d.display()), &host);
        assert!(clean(&sn) && sn.contains("%LOCALAPPDATA%\\mbench"), "{sn}");
    }

    use super::*;

    fn rt(id: &str, launch: &str, portable: bool, data_root: Option<PathBuf>) -> mbench_detect::runtimes::RuntimeInfo {
        mbench_detect::runtimes::RuntimeInfo {
            id: id.into(),
            display: id.to_uppercase(),
            exe: PathBuf::from(r"E:\fixture\program.exe"),
            version: None,
            game_build: None,
            status: "untested".into(),
            launch: launch.into(),
            mods_dir: PathBuf::from(r"E:\fixture\mods"),
            portable,
            data_root,
            vicehook: "untested".into(),
        }
    }

    /// P4: CLI detect/compat use the persisted custom scan roots (scan-roots.txt)
    /// when no --scan-root is given, with the same validation as the launcher.
    #[test]
    fn cli_scan_roots_include_persisted_custom_roots() {
        use mbench_testkit as tk;
        let fake = tk::FakeProfile::new();
        let custom = tk::mkdir(fake.root(), "CustomRoots/My Larp");
        tk::put(&custom, r"bin\larp.exe", b"MZ");
        tk::put(&custom, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
        mbench_detect::scan::write_custom_roots(&fake.store_dir(), std::slice::from_ref(&custom)).unwrap();
        let env = fake.host_env();
        let roots = cli_scan_roots(&env, &[]);
        assert!(roots.iter().any(|r| r == &custom), "persisted custom root missing from CLI scan roots: {roots:?}");
        assert!(mbench_detect::scan::scan(&roots, mbench_detect::scan::Budget::default()).packages.contains(&custom));
        // An explicit --scan-root replaces the usual and persisted roots.
        let explicit = tk::mkdir(fake.root(), "Explicit");
        let roots = cli_scan_roots(&env, std::slice::from_ref(&explicit));
        assert_eq!(roots, vec![explicit]);
    }

    #[test]
    fn b9_set_default_refuses_detect_only_and_blocked_runners_and_allows_a_bench_copy_profile() {
        let pins = mbench_runtime::exe_pins::pins();
        let detect = rt("leila", "detect", false, None);
        let msg = set_default_refusal(&detect, &pins).expect("detect-only refused");
        assert!(msg.contains("Detected - not launchable"), "{msg}");
        let nonportable = rt("vodka", "run", false, Some(PathBuf::from(r"E:\fixture\other-data")));
        let msg = set_default_refusal(&nonportable, &pins).expect("non-portable runner refused");
        assert!(msg.contains("no portable data folder"), "{msg}");
        // A direct profile (a benchmark copy) stays a valid default.
        let direct = rt("larpcity", "direct", false, Some(PathBuf::from(r"E:\fixture")));
        assert!(set_default_refusal(&direct, &pins).is_none());
    }
}
