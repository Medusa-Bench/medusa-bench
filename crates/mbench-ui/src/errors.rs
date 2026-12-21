// SPDX-License-Identifier: GPL-3.0-or-later
//! The error catalogue: every refusal code `mbench` can print becomes plain
//! words, a suggested fix and, where it applies, the one-click recovery.
//! The window shows only these constants; the child's own text is never shown
//! (SECUI-7). Nothing here names a path.

/// What the window shows for one code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub title: &'static str,
    pub what: &'static str,
    pub fix: &'static str,
    /// Offer the "Recover after an interrupted run" button.
    pub recover: bool,
    /// `false` only for the fallback of a code the table does not know.
    pub known: bool,
}

const fn e(title: &'static str, what: &'static str, fix: &'static str, recover: bool) -> Entry {
    Entry { title, what, fix, recover, known: true }
}

const UNKNOWN: Entry = Entry { title: "The run stopped", what: "The benchmark tool refused to continue and gave a code this launcher does not know.", fix: "Close the game if it is open, press Recover, then try again. If it repeats, report the code.", recover: true, known: false };

const INTERNAL: Entry = e("Test setup problem", "A built-in test file or setting was refused. This is a problem in the tool, not in your PC.", "Nothing to fix on your side. Report the code so it can be corrected.", false);

const PACK_FILE: Entry = e("This test is not valid in this build", "The test's script was refused by the safety checks before anything started.", "Pick another test, or update the benchmark. Nothing was changed on your PC.", false);

const SWEEP_STATE: Entry = e("A previous run was interrupted", "The tool found it left your test copy in a changed state and will not run on top of it.", "Close the game, press Recover, then press Start again.", true);

/// A damaged or unexpected setup file (mbench-detect `ConfigErr` codes).
const SETUP_FILE: Entry = e("The setup file needs a look", "The setup file that names the benchmark copy and the runs folder is damaged or has an unexpected setting, so nothing was started.", "Open the setup steps and run the first-time setup again.", false);

/// Codes of the pack compiler (mbench-pack `Code`).
const PACK_CODES: &[&str] = &[
    "PACK_IO", "PACK_SIZE", "PACK_PATH", "PACK_NAME", "TOML_PARSE", "TOML_DEPTH", "UNKNOWN_KEY", "SCHEMA", "UNKNOWN_ACTION", "ACTION_UNSUPPORTED", "RAW_ID", "UNKNOWN_CLASS", "BAD_ID", "PACK_TEXT", "SPOILER", "UNKNOWN_TAG", "UNKNOWN_CAP", "CAP_UNION", "CAP_MISSING",
    "CAMERA_UNSUPPORTED", "PACK_COORDS", "ANCHOR_UNKNOWN", "ANCHOR_ORDER", "ORDER", "CLASS_RULE", "BUDGET", "TIMING", "PATH_BOUNDS", "ARG_DOMAIN", "UNKNOWN_NAME", "PROOF_TOO_LOW", "PROOF_DISPUTED", "PROBE_NOT_ENABLED", "PROBE_UNUSED", "PROBE_STEP_SET", "PROBE_STEP_UNKNOWN",
    "FX_NOT_ENABLED", "FX_RULE", "SPAWN_NOT_ENABLED", "SPAWN_RULE", "PRESET_UNKNOWN", "PLAN_TIME", "PLAN_COUNT", "NONCE_ZERO", "NONCE_SOURCE", "ARM_EVENT_EXISTS", "ARM_EVENT_FAILED", "OFFLINE_CONFIG_REFUSED", "CORPUS_DIGEST", "CORPUS_OUT", "MANIFEST", "VOCAB", "BUFFER_DISABLED",
    "SPAWN_DISABLED", "FX_SCENE", "SPAWN_SCENE", "HANDLE_ORDER", "CAM_COUNT", "INTERNAL", "PACK_RUN_ARGS", "PACK_RUN_OUT", "SESSION_CHAIN",
];

/// Prefixes of the sweep runner's own set-up codes (specs, ini keys, env).
const INTERNAL_PREFIXES: &[&str] = &["INI_", "ENV_", "KEY_", "VALUE_", "SPEC_", "VARIANT_", "PRESET_", "FRAME_CAP_", "SETTING_", "CONFIG_BASELINE_", "OVERHEAD_", "COLD_", "VH_", "SWEEP_MASK_", "SWEEP_CAPTURE_", "SWEEP_SPEC_", "SWEEP_TOOLCHAIN_", "SWEEP_RUNID_", "SWEEP_PRIVACY", "SWEEP_STOPPED_", "SWEEP_OUTPUT_", "SWEEP_NOT_FOUND", "SWEEP_IO", "PARSE_UNKNOWN", "SUMMARY_INVALID", "ENV_MISMATCH", "FG_CONFIG_MISMATCH"];

/// C1: the FOCUS_LOST card body. cardfix: pack runs emit FOCUS_LOST too
/// (director_run.rs, per scene), so one wording fits both a run and attach.
pub const FOCUS_LOST_WHAT: &str = "Frames were captured, but the game window was not in front during the measurement. Click the game window, do not touch other windows, and run or attach again.";
/// C1: the SAVES_GAME_RUNNING card body (the CLI sentence above it names which case).
pub const SAVES_GAME_RUNNING_WHAT: &str = "A game from this install, or a program with the same name, is running, or the install's program folder is too large to check. The line above names which, so nothing was copied or put back.";

/// The catalogue entry of `code`. Total: an unknown code gets a generic entry
/// with `known == false`.
pub fn lookup(code: &str) -> Entry {
    if let Some(en) = smallfix_entry(code) {
        return en;
    }
    if let Some(en) = first_start_entry(code) {
        return en;
    }
    if let Some(en) = save_import_entry(code) {
        return en;
    }
    if let Some(en) = uiwire_entry(code) {
        return en;
    }
    if let Some(en) = generic_lookup(code) {
        return en;
    }
    match code {
        // N2: `mbench recover` (also the Recover button) while a run, or another
        // recover (N1: after its short wait), holds the run locks.
        "RECOVER_RUN_ACTIVE" => e("A run or clean-up is in progress", "A benchmark run or another clean-up is in progress. Wait for it to end, then try again. Recover changed nothing.", "Wait for it to end, then press Recover again.", true),
        "PLAN_TEMP_LEFTOVER" => e("A leftover from an earlier run", "A temporary file of an earlier, interrupted run is still there, so a new run will not start.", "Press Recover. It cleans up through the tool, then you can press Start again.", true),
        "ARM_GATE_REFUSED" => e("The test copy is not ready", "The safety check found the test copy of the game or its add-ons in an unexpected state, so nothing was started.", "Close the game, press Recover, then press Start again.", true),
        "GAME_BUILD" => e("This game version is not supported", "The game in the test copy is a different version from the one this test was made for.", "Update the benchmark, or put the supported game version in the test copy.", false),
        "PINS_EMPTY" => e("This build is incomplete", "The build has no safety pins compiled in, so it will not touch the game.", "Install a complete build of the benchmark.", false),
        "PRESENTMON_UNAVAILABLE" => e("Frame-time capture is not available", "PresentMon, which records frame times, could not be used. Your Windows account may not have permission for frame capture, or the PresentMon program or its folder path may contain characters it cannot read.", "Untick Record frame times and run again. To use frame times, ask an administrator to add your account to the built-in group Performance Log Users (Computer Management -> Local Users and Groups -> Groups), then sign out and back in; or keep PresentMon and your user data folder on a path with plain English letters only.", false),
        "NEEDS_PERMISSION" => e("Frame-time capture needs permission", "Frame capture needs Windows permission to read graphics timing events. Your account is not in the built-in group Performance Log Users.", "Untick Record frame times and run again. To use frame times, ask an administrator to add your account to Performance Log Users (Computer Management -> Local Users and Groups -> Groups), then sign out and back in. mbench never asks for administrator rights itself.", false),
        "PM_PATH_NOT_ASCII" => e("PresentMon cannot read this folder path", "Frame-time capture was refused because the PresentMon program path or its output folder contains characters PresentMon cannot read (only plain English letters, digits and common punctuation are allowed).", "Untick Record frame times and run again, or move PresentMon and your user data folder to a path with plain English characters only.", false),
        "TOOL_TIMEOUT" => e("The step took too long", "A setup or check step did not finish in time and was stopped. Nothing is left running.", "Close other programs that may be busy with the game folder, then try again.", false),
        "FETCH_TIMEOUT" => e("The online step took too long", "The online helper did not finish in time and was stopped. Nothing was changed.", "Check your internet connection, then try again.", false),
        "TARGET_NOT_WRITABLE" => e("That folder is not writable", "That folder is not writable: it is read-only or your account cannot write to it, so nothing was copied.", "Pick a folder you can write to (for example under your user folder), or ask an administrator to give your account write access, then try again.", false),
        // sgv2d A2: the staged Director is not the build this mbench pins (for example the tools
        // of an older or newer version); the launch tool would refuse it after copying, so the
        // pack run refuses first, before anything is written.
        "TOOLS_OUT_OF_DATE" => e("The benchmark tools are from another version", "The scene script file (lbench-director.asi) in your mbench data folder is not the exact build this version of Medusa Bench uses, so nothing was started. Your benchmark copy was not changed.", "Open the setup steps and add the benchmark tools again (mbench setup install), then press Start again.", false),
        "TOOLS_NOT_WRITABLE" => e("The tools folder is not writable", "The tools folder is not writable: your mbench data folder is read-only or your account cannot write to it, so the benchmark tools were not installed.", "Check the permissions of your user data folder, then install the tools again.", false),
        "COPY_PARTIAL_LEFTOVER" => e("An earlier copy did not finish", "A temporary folder from an earlier, unfinished benchmark copy is still there.", "Use Remove the unfinished copy in the setup steps, then press Make the benchmark copy again.", false),
        "RUN_STOPPED" => e("You stopped the run", "The run ended early after the current scene because you pressed Stop. The game was closed and your saves were put back.", "Press Start to run the full test again when you are ready.", false),
        "SESSION_LOCKED" => e("Windows is locked or disconnected", "Windows is locked or disconnected: unlock the PC and keep it unlocked during the run", "Unlock the PC (press any key and sign in if asked) and keep it unlocked during the run, then press Start again.", false),
        "PRESET_RENDER_MISMATCH" => e("The measured render settings do not match the preset", "The run finished with a measured render configuration that differs from the Fixed preset (frame generation, upscaler mode or output resolution), so it is not counted in the Fixed comparability class.", "Close other overlays or frame-generation tools, run the benchmark again, and check that the game settings were not changed during the run.", false),
        "KEEP_AWAKE_FAILED" => e("Could not keep the screen awake", "Windows would not let mbench hold the display awake, so the screen may have slept during the run.", "Turn off screen sleep in Windows power settings, then run again.", false),
        "PM_SESSION_LEFT" => e("A capture session was left behind", "The frame-time capture did not shut down cleanly, so this run is not valid.", "Wait a minute, then run again. If it repeats, restart Windows.", false),
        "DRIVE_RULE" => e("This driving pack breaks a safety rule", "The pack asks for a car or route the benchmark does not allow (for example a car outside the last scene, a route that is too long, or driving without the drive option).", "Use a driving pack that ships with the benchmark, or turn on the driving option for it.", false),
        "PM_NOT_CAPTURED" => e("No frame times were recorded", "The run finished without a readable frame-time capture.", "Run again with PresentMon ticked and the game window visible.", false),
        "PM_TARGET_AMBIGUOUS" => e("More than one game found", "Frame-time capture needs exactly one game running from the test copy.", "Close every copy of the game, then press Start again.", false),
        "PM_TARGET_NOT_PRESENTING" => e("The game window was not drawing", "The game was running but no visible game window was presenting frames.", "Do not minimise the game during a run. Press Start again.", false),
        "LAUNCH_BUDGET_REACHED" | "LAUNCH_BUDGET_EXCEEDED" => e("Launch limit reached", "This run is allowed a fixed number of game launches and none are left.", "Press Start again for a fresh run.", false),
        "TOOL_FAILED" | "TOOL_EXIT" => e("The launch step failed", "The tool that starts the game stopped with an error.", "Close the game if it is open, press Recover, then try again.", true),
        "VICEHOOK_FAULT" => e("The game add-on reported a fault", "The helper loaded into the game reported a fault, so the run is not valid.", "Press Recover, then run again. If it repeats, report the code.", true),
        "PLUGINS_UNLOADED" => e("The game add-on did not load", "The helper that drives the scenes was not loaded by the game.", "Close the game, press Recover, then run again.", true),
        "MANY_PACKAGES_FOUND" => e("Pick your game install", "More than one larp install was found, so none was picked for you.", "Click the one you play with in the list in step 1, then press Make the copy.", false),
        "NO_PACKAGE_FOUND" => e("No game install found", "No larp install was found in the usual places.", "Press Look again, or use More to choose a folder you already have.", false),
        "NOT_A_PACKAGE" => e("That is not a game install", "The picked entry is a runner or folder without the larp program files, so it cannot be copied.", "Pick a larp install in step 1, then press Make the copy.", false),
        "SOURCE_IS_BENCH_COPY" => e("That is already a benchmark copy", "The picked entry is a benchmark copy, so there is nothing to copy.", "Press Use this copy, or pick your own game install.", false),
        "RUN_EXE_NOT_FOUND" => e("That runner was not found", "The runner picked in Run with is not one the tool detects on this PC.", "Pick another runner, or use the first-time setup.", false),
        "RUN_EXE_NOT_ALLOWED" => e("That runner is not checked", "The runner's program is not one this build knows, so it is not started.", "Pick a runner marked supported, or ask the maintainers to add it.", false),
        "RUN_EXE_UNUSABLE" => e("That runner cannot be used for a run", "The tool refused the runner picked in Run with: it may have no portable data folder beside it, be inside your game install, be a build this version does not know, or not say where the game is.", "Pick a different runner, or make a benchmark copy in the first-time setup.", false),
        "APP_FILES_MISSING" => e("The benchmark files are missing", "The launcher could not find the benchmark's packs and tools in its app folder, so nothing was started.", "Extract the whole Medusa Bench zip again into a new, empty folder, keep the app folder beside MedusaBench.exe, and start MedusaBench.exe from there.", false),
        "PACK_RUN_PACKAGE" | "PACK_MISSING" => e("The test copy was not found", "The tool could not find a valid test copy of the game.", "Check that the test copy of the game is installed, then try again.", false),
        "WORLD_NOT_REACHED" => e("The game did not reach the world", "The game started but never got in-world within the time limit.", "Close the game, press Recover, then try again. Do not touch the game while it loads.", true),
        "LAUNCH_TIMEOUT" => e("The game took too long to start", "The game did not start within the time limit.", "Close the game, press Recover, then try again.", true),
        "DEVICE_LOST" => e("The graphics driver reset", "The graphics device was lost during the run, so the result is not valid.", "Update or reinstall the graphics driver, lower the overclock if any, then try again.", true),
        "DISK_FREE_FLOOR" => e("Not enough free disk space", "The drive has too little free space to record a run safely.", "Free some space on the drive, then try again.", false),
        "SWEEP_BUSY" => e("Another run is in progress", "Another benchmark run holds the lock.", "Wait for it to finish, or close the other launcher.", false),
        "SWEEP_ELEVATED" => e("Started as administrator", "The tool refuses to run with administrator rights.", "Start the launcher normally, not as administrator.", false),
        "SWEEP_NOT_ARMED" => e("The run was not armed", "The launch step did not find the approval it needs.", "Press Recover, then press Start again.", true),
        "SWEEP_DRIFT" | "SWEEP_DRIFT_NO_MARKER" | "SWEEP_RECOVERY_REFUSED" | "SWEEP_BACKUP_UNVERIFIED" | "SWEEP_JOURNAL_CORRUPT" | "SWEEP_MARKER_INVALID" => SWEEP_STATE,
        "ARM_GATE" => SWEEP_STATE,
        "SAVES_NOT_RESTORED" | "SAVES_RESTORE_MISMATCH" => e("Your test copy's saves were not put back yet", "The run ended, but the tool could not put the test copy's saves and settings back and check them. Its copy from before the run is kept safe.", "Close the game, then press Recover. It puts the saves back from that copy and checks them.", true),
        // C1: the CLI sentence (shown with the card) names which of the three it is.
        "SAVES_GAME_RUNNING" => e("A game is running, or the install cannot be checked", SAVES_GAME_RUNNING_WHAT, "Close the game or the program with that name, then press Recover or Start again.", true),
        "SAVES_BUSY" => e("Another run is in progress", "Another benchmark run or recovery is using the test copy's saves.", "Wait for it to finish, or close the other launcher.", false),
        "SAVES_MAIN_REFUSED" | "SAVES_TARGET_REFUSED" => e("Not the benchmark copy of the game", "The tool only ever runs on and restores the separate benchmark copy of the game, never your main install. That copy was not found, or it has no saves and settings yet.", "Make the benchmark copy in the setup steps if needed, then press Start the benchmark copy once. mbench starts the game, waits until it has made its saves and settings, and closes it again. Then try again.", false),
        "SAVES_REPARSE" | "SAVES_LIMIT" => e("The test copy's saves look unusual", "The saves folder of the test copy holds a link, a very large or deep tree, or a name the tool cannot copy back exactly, so nothing was touched.", "Remove the link or the odd file from the test copy's saves folder by hand, then try again.", false),
        "SAVES_CLOUD_SYNC" => e("The test copy is in a cloud-synced folder", "The test copy or its saves folder is managed by OneDrive or another cloud sync, so the saves guard will not touch it.", "Move the benchmark copy to a folder on a local drive, then run the setup again.", false),
        "CLOUD_SYNC_PATH" => e("That folder is in a cloud sync", "OneDrive or another cloud sync manages that folder, so it cannot be used as the benchmark copy or picked as a search folder.", "Move it to a folder on a local drive, then choose it again.", false),
        "SAVES_BACKUP_CORRUPT" | "SAVES_BACKUP_AMBIGUOUS" => e("The saved copy of your saves needs a look", "The copy of the test copy's saves taken before a run does not check out, or there is more than one, so nothing was put back automatically.", "Look in the saves-backup folder of the runs folder; each copy has a manifest. Report the code if unsure.", false),
        "SAVES_IO" => e("The test copy's saves could not be copied", "Reading or writing the test copy's saves or their copy failed, so the run did not go on.", "Close the game and anything using the test copy, press Recover, then try again.", true),
        "NO_MBENCH" => e("mbench.exe is missing", "The benchmark tool that runs a test (mbench.exe) was not found in the app folder next to the launcher.", "Extract the whole Medusa Bench zip again into a new, empty folder, keep the app folder beside MedusaBench.exe, and start MedusaBench.exe from there.", false),
        "SWEEP_PATH_REFUSED" => e("The benchmark copy or setup is missing or damaged", "The benchmark copy or the setup folder it uses is missing, damaged or not allowed, so nothing was started.", "Run the first-time setup again from the Setup page, then try again.", false),
        "CONFIG_UNREADABLE" | "CONFIG_SYNTAX" | "CONFIG_UNKNOWN_KEY" | "CONFIG_DUPLICATE_KEY" | "CONFIG_BAD_PATH" | "CONFIG_NO_BENCH_ROOT" => SETUP_FILE,
        "TARGET_IS_PLAY_INSTALL" => e("The benchmark copy is not a separate folder", "The benchmark copy must be a separate folder from your own game install, so nothing was changed.", "Open the setup steps and make or pick a separate benchmark copy.", false),
        "RUNTIME_PINS_UNREADABLE" => e("The runner check list is missing or damaged", "The list of known runner programs that comes with the benchmark could not be read, so no runner was started.", "Extract the full Medusa Bench folder again, then try again.", false),
        "GO_FOCUS_TIMEOUT" => e("The game was not in front", "The game window was not in front when the first scene was due, so the run stopped before any scene was measured.", "Keep the game window in front during a run and do not switch to other windows, then press Start again.", false),
        "NO_LOCALAPPDATA" => e("Your Windows user folder was not found", "Windows did not say where your user data folder is, so the setup file could not be read.", "Sign in to Windows normally, then try again.", false),
        // --- S-TESTER (PLAN-TRUST rule 7) begin ---
        "COPY_RECORD_UNTRUSTED" => e("The runtime record cannot be trusted", "The stored record of your benchmark copy was changed outside mbench, is not protected, or belongs to another copy, so nothing was started.", "Remove the copy-records folder in your mbench data folder, run  mbench setup record-copy , accept the code it shows, then press Start again.", false),
        "GAME_BUILD_DIFFERS" => e("This game version is not supported", "The game your benchmark copy points at is a different build from the one mbench supports. No record or consent can change that.", "Update the game to the supported build (or point the copy at a supported install), then press Start again.", false),
        "BIN_BASELINE_STALE" => e("An old check file no longer matches", "An old bin-baseline.json file from an earlier setup does not match your benchmark copy, so nothing was started.", "Delete bin-baseline.json in your mbench data folder (or write it again with the tool), then press Start again.", false),
        // cardfix item 2: a Director pack-run folder given to submit or report (V1-7b, not available yet).
        "SUBMIT_DIRECTOR_RUN_NOT_YET" => e("Benchmark runs cannot be submitted yet", "This folder holds a benchmark run. Submitting benchmark runs is not available yet, so nothing was written.", "Keep the result for yourself: the results page shows its card, and Share result writes a share file (nothing is sent).", false),
        "REPORT_DIRECTOR_RUN_NOT_YET" => e("This report does not read benchmark runs yet", "This folder holds a benchmark run. The report tool only reads measured log input for now, so nothing was written.", "Open the run on the results page to see its card and verdict.", false),
        "SUBMIT_UNTESTED_RUNTIME" => e("Untested runtimes cannot be submitted yet", "This run used an untested runtime (your own recorded copy). Verified submission of those comes later.", "Keep the result for yourself, or run on the tested runtime to submit.", false),
        "COPY_RECORD_WEAK_ACL" => e("The record folder is not protected", "The folder that keeps your copy's record is open to other accounts, so nothing was saved.", "Remove the copy-records folder in your mbench data folder, then run  mbench setup record-copy  again.", false),
        // --- S-TESTER end ---
        _ if PACK_CODES.contains(&code) => PACK_FILE,
        _ if INTERNAL_PREFIXES.iter().any(|p| code.starts_with(p)) => INTERNAL,
        _ => UNKNOWN,
    }
}

/// The refusal texts of the launcher's own pre-checks stay in `precheck`.
/// This is the text for a run that ended without a code and with exit `code`.
pub fn ended_without_code(exit: u32) -> &'static str {
    match exit {
        0 => "The run finished.",
        u32::MAX => "The run ended unexpectedly. Open the results folder to see what was recorded.",
        _ => "The run stopped before it finished. Open the results folder to see what was recorded, or press Recover and try again.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn read(rel: &str) -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
    }

    /// Quoted all-caps words (codes) on lines of `text` that pass `keep`.
    fn quoted_codes(text: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        for line in text.lines().filter(|l| keep(l)) {
            let mut rest = line;
            while let Some(i) = rest.find('"') {
                let after = &rest[i + 1..];
                let Some(j) = after.find('"') else { break };
                let w = &after[..j];
                if w.len() >= 3 && w.as_bytes()[0].is_ascii_uppercase() && w.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_') && !out.iter().any(|o| o == w) {
                    out.push(w.to_string());
                }
                rest = &after[j + 1..];
            }
        }
        out
    }

    #[test]
    fn every_emitted_refusal_code_has_a_catalogue_entry() {
        let mut codes = quoted_codes(&read("../mbench-pack/src/error.rs"), |l| l.contains(" = \"") && l.trim_end().ends_with(','));
        let sweep = read("../mbench-sweep/src/lib.rs");
        let from = sweep.find("pub mod codes").unwrap();
        codes.extend(quoted_codes(&sweep[from..], |l| l.contains("pub const")));
        let dir = read("../mbench/src/director_run.rs");
        let from = dir.find("pub mod codes").unwrap();
        let to = from + dir[from..].find("\n}\n").unwrap();
        codes.extend(quoted_codes(&dir[from..to], |l| l.contains("pub const")));
        // Shown on the result card and in the launcher warnings (logged by director_run's adapter check).
        assert!(dir.contains("\"ADAPTER_MISMATCH\""), "the adapter check still logs ADAPTER_MISMATCH");
        codes.push("ADAPTER_MISMATCH".to_string());
        assert!(codes.len() > 100, "scanned {} codes", codes.len());
        let missing: Vec<&String> = codes.iter().filter(|c| !lookup(c).known).collect();
        assert!(missing.is_empty(), "no catalogue entry for {missing:?}");
    }

    #[test]
    fn entries_are_plain_words_without_paths() {
        let mut all: Vec<Entry> = ["PLAN_TEMP_LEFTOVER", "ARM_GATE_REFUSED", "TOOL_FAILED", "SWEEP_DRIFT", "PACK_IO", "INI_AMBIGUOUS", "NOPE", "NO_MBENCH", "SWEEP_PATH_REFUSED", "SAVES_TARGET_REFUSED", "SAVES_CLOUD_SYNC", "CLOUD_SYNC_PATH", "CONFIG_SYNTAX", "TARGET_IS_PLAY_INSTALL", "NO_LOCALAPPDATA", "PRESENTMON_UNAVAILABLE", "NEEDS_PERMISSION", "PM_PATH_NOT_ASCII", "TOOL_TIMEOUT", "FETCH_TIMEOUT", "TARGET_NOT_WRITABLE", "TOOLS_NOT_WRITABLE", "COPY_PARTIAL_LEFTOVER", "SESSION_LOCKED", "PRESET_RENDER_MISMATCH", "RUNTIME_PINS_UNREADABLE", "GO_FOCUS_TIMEOUT"].iter().map(|c| lookup(c)).collect();
        all.extend(PACK_CODES.iter().map(|c| lookup(c)));
        for en in all {
            for t in [en.title, en.what, en.fix] {
                assert!(!t.is_empty() && t.is_ascii());
                assert!(!t.contains('\\') && !t.contains('/') && !t.contains(":\\") && !t.contains("%LOCALAPPDATA%"), "{t}");
            }
        }
    }

    #[test]
    fn session_locked_and_preset_render_mismatch_entries_are_known_and_plain() {
        let s = lookup("SESSION_LOCKED");
        assert!(s.known && !s.recover);
        assert_eq!(s.what, "Windows is locked or disconnected: unlock the PC and keep it unlocked during the run");
        assert!(!s.fix.is_empty() && s.fix.contains("Unlock"));
        let m = lookup("PRESET_RENDER_MISMATCH");
        assert!(m.known && !m.recover);
        assert!(m.what.contains("Fixed preset") && m.fix.contains("run the benchmark again"));
        assert_ne!(s, INTERNAL);
        assert_ne!(m, INTERNAL);
    }

    #[test]
    fn leftover_and_gate_codes_offer_recovery_and_unknown_does_not_claim_known() {
        assert!(lookup("PLAN_TEMP_LEFTOVER").recover);
        assert!(lookup("ARM_GATE_REFUSED").recover);
        assert!(!lookup("PACK_IO").recover);
        assert!(!lookup("SOMETHING_NEW").known);
        assert!(lookup("SOMETHING_NEW").recover, "an unknown stop still offers Recover");
    }

    /// P1-1 part / g8 / g9 / f5: the missing tool, the path refusal and a
    /// damaged setup file are known, plain entries and never offer Recover or
    /// read as an internal tool bug.
    #[test]
    fn missing_tool_path_setup_and_config_codes_are_plain_and_never_recover() {
        let no_mbench = lookup("NO_MBENCH");
        assert!(no_mbench.known && !no_mbench.recover);
        assert_eq!(no_mbench.title, "mbench.exe is missing");
        assert!(no_mbench.fix.contains("Extract") && no_mbench.fix.contains("folder"));
        let path = lookup("SWEEP_PATH_REFUSED");
        assert!(path.known && !path.recover);
        assert_ne!(path, INTERNAL, "a missing setup or copy is not an internal tool bug");
        assert!(path.title.contains("missing or damaged") && path.fix.contains("first-time setup"));
        assert!(!lookup("SWEEP_PATH_OTHER").known, "the SWEEP_PATH_ prefix no longer marks internal tool bugs");
        for c in ["CONFIG_UNREADABLE", "CONFIG_SYNTAX", "CONFIG_UNKNOWN_KEY", "CONFIG_DUPLICATE_KEY", "CONFIG_BAD_PATH", "CONFIG_NO_BENCH_ROOT", "TARGET_IS_PLAY_INSTALL", "NO_LOCALAPPDATA", "CLOUD_SYNC_PATH", "SAVES_CLOUD_SYNC"] {
            let en = lookup(c);
            assert!(en.known && !en.recover, "{c}");
            assert_ne!(en, INTERNAL, "{c}");
            assert_ne!(en, PACK_FILE, "{c}");
        }
        assert_eq!(lookup("CONFIG_UNKNOWN_KEY"), SETUP_FILE);
    }

    /// P1-6 / d4: the PresentMon permission and non-ASCII path refusals are
    /// plain, known entries naming the group, the Windows tool path and the
    /// sign-out/back-in step (no elevation and no path).
    #[test]
    fn presentmon_permission_and_ascii_entries_are_plain_and_actionable() {
        for c in ["PRESENTMON_UNAVAILABLE", "NEEDS_PERMISSION"] {
            let en = lookup(c);
            assert!(en.known && !en.recover, "{c}");
            assert!(en.fix.contains("Performance Log Users") && en.fix.contains("sign out and back in"), "{c}: {}", en.fix);
            assert!(en.fix.contains("Computer Management -> Local Users and Groups -> Groups"), "{c}: {}", en.fix);
            assert!(en.fix.contains("administrator") && en.fix.contains("Untick Record frame times"), "{c}: {}", en.fix);
            assert!(!en.fix.to_lowercase().contains("elevat") && !en.fix.to_lowercase().contains("restart"), "{c}");
        }
        let a = lookup("PM_PATH_NOT_ASCII");
        assert!(a.known && !a.recover);
        assert!(a.fix.contains("Untick Record frame times") && a.fix.contains("plain English characters"), "{}", a.fix);
        for c in ["TARGET_NOT_WRITABLE", "TOOLS_NOT_WRITABLE"] {
            let en = lookup(c);
            assert!(en.known && !en.recover && en.title.contains("not writable"), "{c}");
        }
        // sgv2d A2: a staged Director that is not this build's names the file and the setup step.
        let en = lookup("TOOLS_OUT_OF_DATE");
        assert!(en.known && !en.recover && en.what.contains("lbench-director.asi") && en.fix.contains("mbench setup install"), "{en:?}");
        let p = lookup("COPY_PARTIAL_LEFTOVER");
        assert!(p.known && !p.recover && p.fix.contains("Remove the unfinished copy") && !p.fix.contains("by hand"), "{}", p.fix);
        // N2: the recover refusal while a run is in progress, through lookup().
        let en = lookup("RECOVER_RUN_ACTIVE");
        assert!(en.known && en.recover && en.what.starts_with("A benchmark run or another clean-up is in progress. Wait for it to end, then try again."), "{en:?}");
    }
}

// --- S-TESTER-UI / uiwire (launcher consent card, run codes, attach codes) begin ---
// Entries this block owns. `lookup` asks here first, so the consent codes'
// fixes name the card's own button instead of a command line, and the
// validator refusals say what to do without the child's text (SECUI-7).

/// The consent card's own entries and the run / attach codes added by uiwire.
fn uiwire_entry(code: &str) -> Option<Entry> {
    Some(match code {
        "COPY_RECORD_MISSING" => e("This copy's runtime is not accepted yet", "Your benchmark copy is not the one Medusa Bench was tested on, so nothing was started.", "Look at the code on this card and press Use this runtime, then press Start again.", false),
        "COPY_CONSENT_MISSING" => e("This copy's runtime is waiting for your OK", "Your benchmark copy is recorded, but you have not accepted it yet, so nothing was started.", "Look at the code on this card and press Use this runtime, then press Start again.", false),
        "COPY_RECORD_CHANGED" => e("Your benchmark copy changed", "Files in your benchmark copy are different from when you accepted it (for example after an update), so nothing was started.", "Check the changes on this card. If they are yours, press Use this runtime, then press Start again.", false),
        "COPY_CONSENT_PREFIX" => e("The copy changed after the code was shown", "The code on the card no longer matches the copy, so nothing was accepted.", "Check the new code on the card and press Use this runtime again.", false),
        "RECORD_NOT_CLEAN" => e("The copy has mods in it", "A mods folder of the benchmark copy has files in it, so its runtime cannot be used.", "Empty the mods folders of the benchmark copy (or make a fresh copy), then press Check again.", false),
        "RECORD_MFG_FOLDER" => e("The copy has a frame-generation unlocker", "An unlocker folder in the benchmark copy loads extra code into the game, so its runtime cannot be used.", "Remove the unlocker folder from the benchmark copy (or make a fresh copy), then press Check again.", false),
        "RECORD_PROXY_SLOT" => e("The copy has a loader DLL that is not allowed", "A DLL in the copy's bin folder loads into the game and is not one Medusa Bench allows, so its runtime cannot be used.", "Remove the extra loader DLL from the copy's bin folder (or make a fresh copy), then press Check again.", false),
        "RECORD_ASI_IN_BIN" => e("The copy has .asi plugins", "Plugins in the copy's bin folder load into the game, so its runtime cannot be used.", "Remove the .asi files from the copy's bin folder (or make a fresh copy), then press Check again.", false),
        "RECORD_OPTI_POLICY" => e("OptiScaler is set to load extra code", "A key in the copy's OptiScaler.ini loads plugins or changes where code comes from, so its runtime cannot be used.", "Set the plugin and library keys in OptiScaler.ini back to auto (or make a fresh copy), then press Check again.", false),
        "RECORD_WALK" => e("The copy's bin or top folder has an odd entry", "The copy's bin folder or its top folder holds a link, an unreadable entry, two names that differ only by case, or too many files, so its runtime cannot be used.", "Make a fresh benchmark copy in the setup steps, then press Check again.", false),
        "RECORD_GAME_DIR_MISSING" => e("The copy does not know where the game is", "The benchmark copy has no game-dir.txt, or the game is not where it says.", "Press Start the benchmark copy once in the setup steps (mbench starts the game and closes it again by itself), then press Check again.", false),
        "RECORD_GAME_RUNNING" => e("The game is running", "The copy cannot be checked while the game runs.", "Close the game, then press Check again.", false),
        "RECORD_RUN_LEFTOVER" => e("An earlier run did not finish cleaning up", "A leftover from an interrupted run is still there, so the copy was not checked.", "Press Recover, then press Check again.", true),
        // Item 3a: tool refusals and the go-focus stop, surfaced as run codes.
        "GO_FOCUS_PROBE" => e("The game-window check could not start", "The check that keeps the game window in front could not be set up, so the run was not started.", "Press Start again. If it repeats, restart Windows and try once more, then report the code.", false),
        "RUNNER_CACHE_PATH" => e("The runner's folder is not a plain path", "The runner's folder is not a plain folder on a drive, so its cache could not be checked and nothing was started.", "Move the runner to a plain folder on a local drive, pick it again, then press Start.", false),
        "RUNNER_CACHE_NOT_PLAIN" => e("The runner's cache folder is a link", "The runner's cache folder, or its images folder, is a link or not a normal folder, so nothing was started.", "Rename the runner's cache folder so the runner makes a fresh one, then press Start again.", false),
        "RUNNER_CACHE_OVERLAP" => e("The runner's cache is inside another game folder", "The runner's cache folder overlaps your game install, the mods folder or the benchmark copy, so nothing was started.", "Move the runner to its own folder, outside your game install and the benchmark copy, pick it again, then press Start.", false),
        // g9c: the game build died in the graphics driver before the scene armed (no plugin frame).
        "GAME_CRASHED_BEFORE_START" => e("The game build crashed before the benchmark started", "The game crashed inside the graphics driver before the benchmark started; this is inside the game build, not the benchmark. No benchmark add-on was on the crash stack and nothing was measured.", "Try this game build without the benchmark once. If it crashes there too, use a build made for your graphics card (for example its AMD or NVIDIA release) or update the graphics driver, then run again.", false),
        // Item 3b: an administrator window kept the game from the front (advisory).
        "FOCUS_BLOCKED_ELEVATED" => e("An administrator window was in front", "A window running as administrator was in front of the game, and the launcher cannot move it aside.", "Minimise or close administrator windows before a run, then run again.", false),
        "FOCUS_LOST" => e("The game lost focus", FOCUS_LOST_WHAT, "Click the game window, do not touch other windows, and run or attach again.", false),
        // Item 3c: attach mode (the `what` is attach::sentence() word for word).
        "ATTACH_ARGS" => e("The measuring options are out of range", "The options are out of range: windows 1 to 20 of 5 to 600 s, ready 0 to 600 s, settle 0 to 120 s, at most one hour in all.", "Use values inside those ranges, then try again.", false),
        "ATTACH_PID_REFUSED" => e("That process cannot be measured", "This process cannot be measured: it is part of Windows, Medusa Bench or PresentMon.", "Pick the game's own process, then try again.", false),
        "ATTACH_OTHER_SESSION" => e("The game runs in another Windows session", "This process runs in another Windows session; only games in your own session can be measured.", "Start the game in your own Windows session, then try again.", false),
        "ATTACH_NO_PROCESS" => e("The game process was not found", "No running process with this id could be read. Start the game, then check the id in Task Manager.", "Start the game, pick it again, then try again.", false),
        "ATTACH_TARGET_AMBIGUOUS" => e("More than one copy of the game is running", "More than one process runs this same program, so mbench cannot tell which one to measure. Close the others and try again.", "Close the other copies of the game, then try again.", false),
        "ATTACH_NO_WINDOW" => e("That process shows no game window", "This process shows no game window. Pick the process that shows the game.", "Pick the process that shows the game, then try again.", false),
        "ATTACH_WINDOW_AMBIGUOUS" => e("Two windows look like the game", "This process has two game-sized windows of the same size, so mbench cannot tell which one is the game.", "Close the extra window, then try again.", false),
        "ATTACH_WINDOW_QUERY_FAILED" => e("The game's windows could not be read", "The windows of this process could not be read.", "Restart the game, then try again.", false),
        "ATTACH_RUN_ACTIVE" => e("A benchmark run is in progress", "A benchmark run or a clean-up is in progress, so nothing was measured. Wait for it to end, then try again.", "Wait for the run to end, then try again.", false),
        "ATTACH_RESULTS_FOLDER" => e("The results folder cannot be used", "The results folder cannot be used (check the setup file); nothing was measured.", "Open the setup steps and run the first-time setup again, then try again.", false),
        "ATTACH_READY_INPUT_UNAVAILABLE" => e("There is no input to wait for", "There is no console input to wait for (it is closed or unreadable); use --ready-after instead.", "Use a fixed start delay instead of waiting for a key, then try again.", false),
        "ATTACH_GAME_EXITED" => e("The game closed before measuring", "The game closed or changed before measuring started.", "Start the game again and keep it open, then try again.", false),
        "ATTACH_PRIVACY_HIT" => e("The result held private names", "The result holds this PC's user or host name, so nothing was written.", "Nothing to fix on your side. Report the code so it can be corrected.", false),
        "ATTACH_WRITE_FAILED" => e("The run folder could not be written", "The run folder could not be written; the numbers are printed only.", "Check free space and the results folder, then try again.", false),
        "ATTACH_NO_VALID_WINDOW" => e("No window was valid", "No window was valid, so there is no result.", "Keep the game in front and running while it is measured, then try again.", false),
        "ATTACH_TARGET_LOST" => e("The game closed during measuring", "The game closed, or another copy of it started, during measuring; the run ended early.", "Keep one copy of the game open until measuring ends, then try again.", false),
        "ATTACH_CAPTURE_SHORT" => e("The capture was too short", "The capture does not cover this whole window.", "Try again. If it repeats, use shorter windows.", false),
        "ATTACH_CAPTURE_FAILED" => e("Frame capture failed", "The PresentMon capture failed, so this window has no frames.", "Check frame-time capture on the System page, then try again.", false),
        "ATTACH_TOO_FEW_FRAMES" => e("Too few frames", "The game showed too few frames in the window. The usual reasons: the game window is minimised or covered, or the game is paused in a state that draws nothing.", "Keep the game window in front (not minimised or covered) and the game drawing (not paused), then attach again.", false),
        "ATTACH_NO_FRAMES" => e("No frames were seen", "No frames were seen in this window.", "Keep the game in front and drawing while it is measured, then try again.", false),
        _ => return None,
    })
}

// --- S-GENERIC (G6) begin: appended block; `lookup()` asks here after `uiwire_entry`. ---

/// S-GENERIC (G6): the catalogue entries of the generic-runtime codes
/// (record time, gate, tool and run), each with a plain sentence and an action.
pub fn generic_lookup(code: &str) -> Option<Entry> {
    const RECORD_AGAIN: &str = "Run  mbench setup record-copy  to see why, then  mbench setup record-copy --accept <code>  to record it again, and press Start again.";
    const NOT_SUPPORTED: &str = "Make the benchmark copy from a supported runtime (one with the larp engine and its mod loader), then record it again.";
    Some(match code {
        "GENERIC_NO_ENGINE" => e("This runtime is not from a supported engine family", "No program in the copy's bin folder looks like the larp engine, so the copy was not recorded.", NOT_SUPPORTED, false),
        "GENERIC_MANY_ENGINES" => e("This runtime has more than one engine program", "More than one program in the copy's bin folder looks like a game engine, so mbench cannot tell which one to start.", "Keep only the runtime's own engine program in the bin folder (remove extra copies), then run  mbench setup record-copy  again.", false),
        "GENERIC_MARKERS_DISAGREE" => e("This runtime's engine could not be identified", "The engine program names more than one engine family, so mbench will not guess which settings it uses.", NOT_SUPPORTED, false),
        "GENERIC_NO_MOD_LOADER" => e("This runtime has no mod loader", "The engine program has no mod loader, which the benchmark needs to run its scenes.", NOT_SUPPORTED, false),
        "GENERIC_NOT_BIN_LAYOUT" => e("This runtime's folder layout is not supported", "The copy does not keep its engine program in a plain bin folder, which is the only layout mbench runs.", NOT_SUPPORTED, false),
        "GENERIC_EXE_UNREADABLE" => e("The engine program could not be checked", "A program in the copy's bin folder could not be read, is too large, or is not a 64-bit console program, so the copy was not recorded.", "Close anything that uses the copy, make the benchmark copy again from your runtime, then run  mbench setup record-copy  again.", false),
        "GENERIC_STEM_REFUSED" => e("This engine family is not supported yet", "The engine program belongs to a family mbench does not run yet, or uses a reserved name.", NOT_SUPPORTED, false),
        "GENERIC_SLOT_MISSING" => e("This engine lacks a setting the benchmark needs", "The engine program does not support one of the settings the benchmark must set (data folder, cache folder, input script or mods switch).", NOT_SUPPORTED, false),
        "GENERIC_PROFILED_ROW" => e("This runtime has its own launch settings", "mbench already knows this runtime's launch settings, so it is not recorded as an untested one.", "Pick this runtime in the runtime list instead, then press Start again.", false),
        "GENERIC_BLOCK_INVALID" => e("This runtime's launch settings are not usable", "The launch settings mbench worked out for this runtime did not pass its own checks, so nothing was started.", RECORD_AGAIN, false),
        "GENERIC_STATE_FIELD" => e("The launch check gave an unexpected answer", "The benchmark tool did not get the same launch facts at every step of the start, so it stopped before the game started.", "Press Start again. If it repeats, run  mbench setup record-copy  and report the code.", false),
        "GENERIC_BLOCK_MISMATCH" => e("The launch settings do not match this copy", "The launch settings given to the tool are not the ones recorded for this copy, so nothing was started.", "Start the run from the launcher without picking another runtime. If it repeats, run  mbench setup record-copy  again.", false),
        "GENERIC_EXTRA_ENV" => e("Extra settings are not allowed for this runtime", "This runtime's launch settings were worked out by mbench, so no extra environment settings may be added.", "Start the run again without extra environment settings.", false),
        "GENERIC_ROOT_NOT_GAME" => e("A folder this runtime would use belongs to something else", "This runtime's engine family has its own folder in your AppData, and that folder holds files that are not this game's data (or too many of them), so it may belong to another program. Nothing was started.", "Check that folder in your AppData folders (Local and Roaming): if it is not this game's, keep it and use another runtime; if it is, move the other files out, then press Start again.", false),
        "GENERIC_WATCH_TOO_BIG" => e("A data folder is too large to watch", "On this runtime mbench checks your own game data folders and the benchmark copy's data folder before and after a run. One of them holds more than 50,000 entries (or a save over 64 MiB, or folders nested too deep to copy). Before a run nothing was started; after a run the run is invalid and this copy is blocked.", "Move old files out of the larp folders in your AppData folders (Local and Roaming) or out of the benchmark copy's data folder, then press Start again. If this copy is blocked, record it again and accept first (mbench setup record-copy).", false),
        "OPTI_PRESET_GAME_CHANGED" => e("The game changed its OptiScaler file", "The game changed its OptiScaler file during the run. The file was put back as it was before the run.", "Nothing to do. If you changed OptiScaler settings in the game during the run, change them again.", false),
        "OPTI_PRESET_PENDING" => e("A setting from an earlier run is still in the benchmark copy", "An earlier run set frame generation off in the copy's OptiScaler.ini for that run, and it could not be put back yet, so nothing was started.", "Close the game if it is still open, press Recover, then press Start again.", false),
        "GENERIC_DATA_ESCAPED" => e("This runtime wrote outside the benchmark copy", "During the run something changed files in your own game data folders, so the run was stopped, marked invalid and this copy is blocked. mbench has not changed those folders; a copy of your saves from before the run is in the generic-saves folder of your runs folder.", RECORD_AGAIN, false),
        "GENERIC_NO_COPY_PROOF" => e("No proof the run stayed in the benchmark copy", "The game did not write anything into the benchmark copy's own data folder, so mbench cannot show its data stayed there. The run is invalid and this copy is blocked.", RECORD_AGAIN, false),
        "GENERIC_RUN_UNFINISHED" => e("An earlier run on an untested runtime did not finish", "An earlier run on an untested runtime did not finish, so mbench has not checked your own game data folders since, and nothing was started.", "Press Recover. It compares your folders with how they were before that run and changes nothing in them; then press Start again.", false),
        "GENERIC_ENV_REDIRECTED" => e("Your AppData folders are redirected", "LOCALAPPDATA or APPDATA name other folders than your own AppData folders, so mbench could not watch where the game writes, and nothing was started.", "Start mbench from a normal Windows session (without changed LOCALAPPDATA or APPDATA settings), then press Start again.", false),
        "GENERIC_WATCH_LINK" => e("A link in your game data folders", "One of the larp folders in your AppData folders holds a link or junction, and a write through it would not be seen, so nothing was started.", "Replace the link in the larp folders of your AppData folders (Local and Roaming) with a normal folder, then press Start again.", false),
        "GENERIC_BLOCKED" => e("This runtime is blocked", "The last run on this copy showed game data outside the benchmark copy (or no proof it stayed inside), so runs on it are stopped.", RECORD_AGAIN, false),
        // N5: an entry inside a watched folder that cannot be listed or read.
        "GENERIC_WATCH_UNREADABLE" => e("Part of your game data folders cannot be read", "A folder or file in the larp folders of your AppData folders cannot be read, so mbench could not see a change in it, and nothing was started.", "Give your Windows account access to everything in the larp folders of your AppData folders (Local and Roaming), or move the unreadable item out of them, then press Start again.", false),
        // N4: an engine exe whose name would make a system or shared folder a watched folder.
        "GENERIC_NOT_INFERABLE" => e("This runtime's engine name is not supported", "The engine program has the name of a Windows, driver or mbench folder, so mbench cannot watch its data folders safely, and the copy was not recorded.", NOT_SUPPORTED, false),
        // S-GENERIC with first start (`mbench setup first-start` on a copy whose game program is not larp.exe).
        "GENERIC_FIRST_START" => e("The first start cannot start this runtime", "This copy's game program is not larp.exe and its launch settings could not be inferred from its record, so nothing was started.", "Record the benchmark copy again (it shows whether its launch settings can be inferred), accept it, then press Start the benchmark copy once.", false),
        // Item 2: a folder deeper than the watch reaches inside a watched folder (or a saves folder).
        "GENERIC_WATCH_TOO_DEEP" => e("Your game data folders are nested too deep", "A folder inside the larp folders of your AppData folders is nested deeper than mbench watches, so a change in it would not be seen, and nothing was started.", "Move or remove the deeply nested folder inside the larp folders of your AppData folders, then try again.", false),
        _ => return None,
    })
}

#[cfg(test)]
mod uiwire_tests {
    use super::*;

    /// The attach codes and their sentences, read from `crates\mbench\src\attach.rs`
    /// (mbench-ui does not link the mbench binary crate): `(code, sentence)`.
    fn attach_codes() -> Vec<(String, Option<String>)> {
        let src = include_str!("../../mbench/src/attach.rs");
        let consts: std::collections::HashMap<String, String> = src
            .lines()
            .filter_map(|l| {
                let (name, rest) = l.trim().strip_prefix("pub const ")?.split_once(": &str = ")?;
                let v = rest.trim_end_matches(';');
                let v = match v.strip_prefix('"') {
                    Some(s) => s.trim_end_matches('"').to_string(),
                    None if v.ends_with("::SESSION_LOCKED") => "SESSION_LOCKED".to_string(),
                    None if v.ends_with("::DISPLAY_OFF") => "DISPLAY_OFF".to_string(),
                    None if v.ends_with("::REMOTE_DESKTOP") => "REMOTE_DESKTOP".to_string(),
                    None if v == "mbench_score::display::FOCUS_LOST" => mbench_score::display::FOCUS_LOST.to_string(),
                    None => panic!("attach.rs: unresolved code constant {name} = {v}; teach this test the alias"),
                };
                Some((name.to_string(), v))
            })
            .collect();
        let all = src.split_once("pub const ALL_CODES").expect("ALL_CODES").1;
        let all = &all[all.find('[').unwrap() + 1..];
        let all = &all[all.find('[').unwrap() + 1..all.find("];").unwrap()];
        // `"OK"` is the success word of a run, not a refusal code: no card.
        let names: Vec<&str> = all.split(',').map(|s| s.trim().trim_start_matches("codes::")).filter(|s| !s.is_empty() && *s != "\"OK\"").collect();
        let sentence_of = |name: &str| -> Option<String> {
            let arm = format!("codes::{name} => \"");
            let at = src.find(&arm)? + arm.len();
            Some(src[at..at + src[at..].find("\",\n").unwrap()].to_string())
        };
        names.iter().map(|n| (consts.get(*n).unwrap_or_else(|| panic!("attach.rs: no constant {n}")).clone(), sentence_of(n))).collect()
    }

    /// C1: FOCUS_LOST and SAVES_GAME_RUNNING carry the current sentences, not the old ones.
    #[test]
    fn c1_focus_lost_and_saves_game_running_cards() {
        let f = lookup("FOCUS_LOST");
        assert!(f.known);
        assert_eq!(f.what, "Frames were captured, but the game window was not in front during the measurement. Click the game window, do not touch other windows, and run or attach again.");
        // cardfix: pack runs emit FOCUS_LOST too (director_run.rs), so the card fits a run and attach.
        assert_eq!(f.fix, "Click the game window, do not touch other windows, and run or attach again.");
        let dir = include_str!("../../mbench/src/director_run.rs");
        assert!(dir.contains("codes_out.push(mbench_score::display::FOCUS_LOST)"), "pack runs still emit FOCUS_LOST");
        assert!(!f.what.ends_with("and attach again.") && !f.fix.ends_with("and attach again."));
        assert!(!f.what.contains("foreground window during part of the run"));
        let s = lookup("SAVES_GAME_RUNNING");
        assert!(s.known && s.recover);
        assert!(s.what.contains("A game from this install, or a program with the same name, is running"), "{}", s.what);
        assert!(s.what.contains("the install's program folder is too large to check"), "{}", s.what);
        assert!(s.what.contains("The line above names which"), "{}", s.what);
        assert!(!s.what.contains("while the game is running"));
    }

    /// cardfix item 2: the Director-run refusals of submit and report have their
    /// own plain cards (no path), and the trust-tier card is unchanged.
    #[test]
    fn director_run_refusals_have_plain_cards() {
        let sub = include_str!("../../mbench-submit/src/lib.rs");
        let rep = include_str!("../../mbench-report/src/cli.rs");
        for (code, src) in [("SUBMIT_DIRECTOR_RUN_NOT_YET", sub), ("REPORT_DIRECTOR_RUN_NOT_YET", rep)] {
            assert!(src.contains(&format!("\"{code}\"")), "{code} is still emitted");
            let en = lookup(code);
            assert!(en.known && !en.recover, "{code}");
            assert!(en.what.contains("benchmark run") && en.what.contains("nothing was written"), "{code}: {}", en.what);
            for t in [en.title, en.what, en.fix] {
                assert!(t.is_ascii() && !t.contains('\\') && !t.contains('/') && !t.contains("%LOCALAPPDATA%"), "{t}");
            }
        }
        assert_eq!(lookup("SUBMIT_UNTESTED_RUNTIME").title, "Untested runtimes cannot be submitted yet");
    }

    /// cardfix: no code is defined in two tables (a later copy is unreachable and
    /// drifts). The one deliberate override: GAME_CRASHED_BEFORE_START in
    /// `first_start_card` (first-start wording) over its run card in `uiwire_entry`.
    #[test]
    fn no_code_is_defined_in_two_tables() {
        let src = include_str!("errors.rs");
        // The needle is built at run time, so this test's own text never matches it.
        let body = |head: &str, ret: &str| -> &str {
            let needle = format!("{head} -> {ret} {{\n");
            let at = src.find(&needle).unwrap_or_else(|| panic!("no {head}"));
            let rest = &src[at..];
            &rest[..rest.find("\n}\n").unwrap()]
        };
        const OPT: &str = "Option<Entry>";
        let tables = [("pub fn lookup(code: &str)", "Entry"), ("fn uiwire_entry(code: &str)", OPT), ("pub fn generic_lookup(code: &str)", OPT), ("pub fn first_start_entry(code: &str)", OPT), ("pub fn save_import_entry(code: &str)", OPT), ("pub fn smallfix_entry(code: &str)", OPT), ("pub fn first_start_card(code: &str)", "Entry")];
        let mut seen: std::collections::BTreeMap<String, Vec<&str>> = Default::default();
        for (t, ret) in tables {
            let b = body(t, ret);
            let mut n = 0;
            for line in b.lines().map(str::trim).filter(|l| l.starts_with('"')) {
                let Some((arms, _)) = line.split_once("=>") else { continue };
                for code in arms.split('|').map(|a| a.trim().trim_matches('"')).filter(|c| !c.is_empty()) {
                    seen.entry(code.to_string()).or_default().push(t);
                    n += 1;
                }
            }
            assert!(n > 0, "{t}: no arms parsed");
        }
        let dup: Vec<(&String, &Vec<&str>)> = seen.iter().filter(|(c, ts)| ts.len() > 1 && c.as_str() != "GAME_CRASHED_BEFORE_START").collect();
        assert!(dup.is_empty(), "codes defined in two tables: {dup:?}");
        assert_eq!(seen["GAME_CRASHED_BEFORE_START"].len(), 2, "the first-start override is still there");
        assert!(seen.len() > 150, "parsed {} codes", seen.len());
        // The removed main-match copies: lookup still finds each through uiwire_entry.
        for c in ["COPY_RECORD_MISSING", "COPY_RECORD_CHANGED", "COPY_CONSENT_MISSING", "COPY_CONSENT_PREFIX", "RECORD_NOT_CLEAN", "RECORD_MFG_FOLDER", "RECORD_PROXY_SLOT", "RECORD_ASI_IN_BIN", "RECORD_OPTI_POLICY", "RECORD_WALK", "RECORD_GAME_DIR_MISSING", "RECORD_GAME_RUNNING", "RECORD_RUN_LEFTOVER"] {
            assert_eq!(Some(lookup(c)), uiwire_entry(c), "{c}");
        }
    }

    /// G-2: DISPLAY_OFF is a known card with the refusal sentence word for word.
    #[test]
    fn display_off_has_its_card() {
        let e = lookup("DISPLAY_OFF");
        assert!(e.known && !e.recover);
        assert_eq!(e.what, "The screen is off, so no frames can be measured. Turn the screen on and start again.");
        assert!(include_str!("../../mbench/src/director_run.rs").contains(&format!("DISPLAY_OFF_MESSAGE: &str = \"{}\";", e.what)));
    }

    /// REMOTE_DESKTOP is a known card with the pack run's refusal sentence word for word.
    #[test]
    fn remote_desktop_has_its_card() {
        let e = lookup("REMOTE_DESKTOP");
        assert!(e.known && !e.recover);
        assert!(include_str!("../../mbench/src/director_run.rs").contains(&format!("REMOTE_DESKTOP_MESSAGE: &str = \"{}\";", e.what)));
    }

    /// Item 3c: every code of attach::ALL_CODES has a known catalogue entry, and
    /// every ATTACH_* entry says attach::sentence() word for word.
    #[test]
    fn every_attach_code_has_a_catalogue_entry_with_its_sentence() {
        let codes = attach_codes();
        assert!(codes.len() >= 20, "{codes:?}");
        for (code, sentence) in &codes {
            let en = lookup(code);
            assert!(en.known, "{code} has no catalogue entry");
            assert!(!en.fix.is_empty() && !en.title.is_empty(), "{code}");
            if code.starts_with("ATTACH_") {
                assert_eq!(Some(en.what), sentence.as_deref(), "{code}: the card must use attach::sentence()");
            }
        }
    }

    /// Item 3a/3b: the run codes surfaced from the tool have their own card with an action.
    #[test]
    fn run_codes_from_the_tool_have_entries() {
        for c in ["GO_FOCUS_TIMEOUT", "WORLD_NOT_REACHED", "GO_FOCUS_PROBE", "RUNNER_CACHE_PATH", "RUNNER_CACHE_NOT_PLAIN", "RUNNER_CACHE_OVERLAP", "FOCUS_BLOCKED_ELEVATED", "GAME_CRASHED_BEFORE_START"] {
            let en = lookup(c);
            assert!(en.known && !en.fix.is_empty(), "{c}");
            assert!(!en.fix.contains("mbench "), "{c}: the fix names no command line");
        }
    }

    /// Item 1: the consent codes point at the card's button, never at a command line.
    #[test]
    fn consent_entries_name_the_card_button() {
        for c in ["COPY_RECORD_MISSING", "COPY_CONSENT_MISSING", "COPY_RECORD_CHANGED", "COPY_CONSENT_PREFIX"] {
            let en = lookup(c);
            assert!(en.known && en.fix.contains("Use this runtime") && !en.fix.contains("record-copy"), "{c}: {}", en.fix);
        }
        for c in ["RECORD_NOT_CLEAN", "RECORD_MFG_FOLDER", "RECORD_PROXY_SLOT", "RECORD_ASI_IN_BIN", "RECORD_OPTI_POLICY", "RECORD_WALK", "RECORD_GAME_DIR_MISSING", "RECORD_GAME_RUNNING", "RECORD_RUN_LEFTOVER"] {
            let en = lookup(c);
            assert!(en.known && !en.fix.contains("Use this runtime") && !en.fix.contains("in the message"), "{c}: {}", en.fix);
        }
    }
}
// --- S-TESTER-UI / uiwire end ---

#[cfg(test)]
mod generic_tests {
    use super::*;

    /// G6: every GENERIC_* code has a plain entry with an action.
    #[test]
    fn every_generic_code_has_a_card_with_an_action() {
        for c in [
            "GENERIC_NO_ENGINE", "GENERIC_MANY_ENGINES", "GENERIC_MARKERS_DISAGREE", "GENERIC_NO_MOD_LOADER", "GENERIC_NOT_BIN_LAYOUT", "GENERIC_EXE_UNREADABLE", "GENERIC_STEM_REFUSED", "GENERIC_SLOT_MISSING", "GENERIC_PROFILED_ROW",
            "GENERIC_BLOCK_INVALID", "GENERIC_STATE_FIELD", "GENERIC_BLOCK_MISMATCH", "GENERIC_EXTRA_ENV", "GENERIC_WATCH_TOO_BIG", "GENERIC_DATA_ESCAPED", "GENERIC_NO_COPY_PROOF", "GENERIC_BLOCKED",
            "GENERIC_RUN_UNFINISHED", "GENERIC_ENV_REDIRECTED", "GENERIC_WATCH_LINK", "GENERIC_NOT_INFERABLE", "GENERIC_FIRST_START", "GENERIC_WATCH_UNREADABLE", "GENERIC_WATCH_TOO_DEEP",
            "GENERIC_ROOT_NOT_GAME",
        ] {
            let en = generic_lookup(c).unwrap_or_else(|| panic!("{c} has no card"));
            assert!(en.known && !en.title.is_empty() && en.what.ends_with('.') && !en.fix.is_empty(), "{c}");
            assert!(!en.fix.contains("Recover, then"), "{c}: a card that only says Recover cannot help");
        }
        assert!(generic_lookup("ARM_GATE_REFUSED").is_none());
        let en = lookup("GENERIC_FIRST_START");
        assert!(en.known && en.what.contains("nothing was started") && !en.fix.contains('\\'), "{en:?}");
        // N2: the recover refusal while a run is in progress, through lookup().
        let en = lookup("RECOVER_RUN_ACTIVE");
        assert!(en.known && en.recover && en.what.starts_with("A benchmark run or another clean-up is in progress. Wait for it to end, then try again."), "{en:?}");
        assert!(generic_lookup("RECOVER_RUN_ACTIVE").is_none(), "merge: one entry, master's (the gate is master's)");
        assert!(generic_lookup("GENERIC_RUN_NOT_BUILT").is_none(), "the stand-in code is gone");
    }

    /// G6 merge: `lookup()` itself finds every GENERIC_* card, with the same text.
    #[test]
    fn every_generic_code_is_known_through_lookup() {
        for c in [
            "GENERIC_NO_ENGINE", "GENERIC_MANY_ENGINES", "GENERIC_MARKERS_DISAGREE", "GENERIC_NO_MOD_LOADER", "GENERIC_NOT_BIN_LAYOUT", "GENERIC_EXE_UNREADABLE", "GENERIC_STEM_REFUSED", "GENERIC_SLOT_MISSING", "GENERIC_PROFILED_ROW",
            "GENERIC_BLOCK_INVALID", "GENERIC_STATE_FIELD", "GENERIC_BLOCK_MISMATCH", "GENERIC_EXTRA_ENV", "GENERIC_WATCH_TOO_BIG", "GENERIC_DATA_ESCAPED", "GENERIC_NO_COPY_PROOF", "GENERIC_BLOCKED",
            "GENERIC_RUN_UNFINISHED", "GENERIC_ENV_REDIRECTED", "GENERIC_WATCH_LINK", "GENERIC_NOT_INFERABLE", "GENERIC_FIRST_START", "GENERIC_WATCH_UNREADABLE", "GENERIC_WATCH_TOO_DEEP",
            "GENERIC_ROOT_NOT_GAME",
        ] {
            let en = lookup(c);
            assert!(en.known, "{c} is not known through lookup()");
            assert_eq!(Some(en), generic_lookup(c), "{c}");
        }
    }
}
// --- S-GENERIC end ---

// --- FIRST START (mbench setup first-start) -------------------------------------------------
// One appended block: the never-started copy and the first-start verb's own codes. `lookup()`
// asks this block first, so every view knows these codes; `entry()` is kept for its callers.

/// The first-start codes this block knows.
pub const FIRST_START_CODES: &[&str] = &["COPY_NOT_STARTED", "FIRST_START_DONE", "FIRST_START_TIMEOUT", "FIRST_START_INCOMPLETE", "FIRST_START_FAILED", "FIRST_START_ARGS", "FIRST_START_GAME_CLOSED", "FIRST_START_STILL_PREPARING"];

/// The catalogue entry of a first-start code (`None` for any other code).
pub fn first_start_entry(code: &str) -> Option<Entry> {
    Some(match code {
        "COPY_NOT_STARTED" => e("This copy has not been started yet", "The benchmark copy has never been started, so the game has not made its saves and settings yet.", "Press Start the benchmark copy once. mbench starts the game, waits until those files exist, then closes it. A first start can take long while the game prepares shaders.", false),
        "FIRST_START_DONE" => e("The first start is already done", "The benchmark copy already has its saves and settings, so nothing was started.", "Nothing to do. Press Start benchmark.", false),
        "FIRST_START_TIMEOUT" => e("The first start did not finish in time", "The game did not make its saves and settings within the time limit and was closed.", "Press Start the benchmark copy once again. A first start can take long while the game prepares shaders.", false),
        "FIRST_START_INCOMPLETE" => e("The game closed too early", "The game ended before it made its saves and settings.", "Press Start the benchmark copy once again.", false),
        "FIRST_START_FAILED" => e("The first start did not work", "The benchmark copy could not be started, or the game did not close afterwards.", "Close the game if it is open, press Recover, then press Start the benchmark copy once again.", true),
        "FIRST_START_GAME_CLOSED" => e("The game closed by itself", "The game closed by itself during the first start, before mbench closed it, so the first start is not done. The copy is not blocked.", "Press Start the benchmark copy once again; Recover is not needed. Some game builds need a few starts before they keep running.", false),
        "FIRST_START_STILL_PREPARING" => e("The game was still preparing its shaders", "The game build was still preparing its shaders when the time limit was reached, so it was closed and the first start is not done. The copy is not blocked.", "Press Start the benchmark copy once again; it continues where it stopped. Recover is not needed.", false),
        "FIRST_START_ARGS" => e("The first start was refused", "The first-start step was given a setting it does not take, so nothing was started.", "Press Start the benchmark copy once from the setup steps.", false),
        _ => return None,
    })
}

/// The catalogue entry for any code: the first-start block first, then [`lookup`].
pub fn entry(code: &str) -> Entry {
    first_start_entry(code).unwrap_or_else(|| lookup(code))
}

/// g10 leftover: the card of a code that came from a first start, when it differs from
/// [`entry`]: a game build that crashed by itself before the first start finished says so
/// plainly and offers the first-start action (as [`FIRST_START_GAME_CLOSED`](FIRST_START_CODES) does).
pub fn first_start_card(code: &str) -> Entry {
    match code {
        "GAME_CRASHED_BEFORE_START" => e("The game build crashed by itself", "The game build crashed by itself inside the graphics driver during the first start, before mbench closed it. This is inside the game build, not the benchmark: no benchmark add-on was on the crash stack. The first start is not done and the copy is not blocked.", "Press Start the benchmark copy once to try again; Recover is not needed. If it crashes again, try this game build without the benchmark, or use a build made for your graphics card or update the graphics driver.", false),
        _ => entry(code),
    }
}

/// [`offers_first_start`] for a card that came from a first start: a game build that crashed
/// by itself there offers the same action as a game that closed by itself.
pub fn first_start_card_offers_first_start(code: &str) -> bool {
    offers_first_start(code) || code == "GAME_CRASHED_BEFORE_START"
}

/// Whether the error card for `code` offers the "Start the benchmark copy once" button
/// (the first-start action) as its action.
pub fn offers_first_start(code: &str) -> bool {
    matches!(code, "COPY_NOT_STARTED" | "FIRST_START_TIMEOUT" | "FIRST_START_INCOMPLETE" | "FIRST_START_GAME_CLOSED" | "FIRST_START_STILL_PREPARING" | "SAVES_TARGET_REFUSED")
}

#[cfg(test)]
mod first_start_tests {
    use super::*;

    #[test]
    fn first_start_codes_are_known_plain_and_actionable() {
        for c in FIRST_START_CODES {
            let en = entry(c);
            assert!(en.known, "{c}");
            for t in [en.title, en.what, en.fix] {
                assert!(!t.is_empty() && t.is_ascii() && !t.contains('\\') && !t.contains('/') && !t.contains(":\\"), "{c}: {t}");
            }
        }
        assert!(offers_first_start("COPY_NOT_STARTED"));
        assert!(entry("COPY_NOT_STARTED").fix.contains("Start the benchmark copy once"));
        assert!(!offers_first_start("RECORD_RUN_LEFTOVER") && lookup("RECORD_RUN_LEFTOVER").recover, "a real leftover keeps Recover");
        assert_eq!(entry("PLAN_TEMP_LEFTOVER"), lookup("PLAN_TEMP_LEFTOVER"), "other codes are unchanged");
        assert!(first_start_entry("SAVES_TARGET_REFUSED").is_none());
        // sgv2c F2: still preparing shaders at the limit offers the first start again, never Recover.
        let en = entry("FIRST_START_STILL_PREPARING");
        assert!(offers_first_start("FIRST_START_STILL_PREPARING") && !en.recover && en.fix.contains("Start the benchmark copy once again") && en.what.contains("shaders"), "{en:?}");
        // sgv2c F1: the cap card names the copy's data folder and the block after a run.
        let en = lookup("GENERIC_WATCH_TOO_BIG");
        assert!(en.what.contains("the benchmark copy's data folder") && en.what.contains("after a run the run is invalid and this copy is blocked"), "{en:?}");
    }

    /// g10 leftover: GAME_CRASHED_BEFORE_START from a first start offers "Start the benchmark
    /// copy once" (as FIRST_START_GAME_CLOSED does) and says plainly that the game build crashed
    /// by itself; from a run it keeps its own card and no first-start action.
    #[test]
    fn first_start_crash_before_start_card_offers_the_first_start() {
        let c = "GAME_CRASHED_BEFORE_START";
        let en = first_start_card(c);
        assert!(en.known && !en.recover && en.title.contains("crashed by itself") && en.what.contains("crashed by itself") && en.what.contains("not the benchmark"), "{en:?}");
        assert!(en.fix.contains("Start the benchmark copy once") && !en.what.contains('\\'), "{en:?}");
        assert!(first_start_card_offers_first_start(c) && first_start_card_offers_first_start("FIRST_START_GAME_CLOSED"));
        assert!(!offers_first_start(c) && entry(c) == lookup(c) && entry(c) != en, "a run's card is unchanged");
        assert_eq!(first_start_card("FIRST_START_GAME_CLOSED"), entry("FIRST_START_GAME_CLOSED"));
        // W1: both first-start cards send the user to the first start directly, never to Recover.
        for card in [first_start_card(c), first_start_card("FIRST_START_GAME_CLOSED")] {
            assert!(!card.recover && card.fix.contains("Start the benchmark copy once") && card.fix.contains("Recover is not needed"), "{card:?}");
        }
    }

    /// Every first-start code the tools emit (saveguard, the verb, the setup
    /// record) has an entry here.
    #[test]
    fn every_emitted_first_start_code_is_catalogued() {
        let read = |rel: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap();
        let mut text = read("../mbench/src/first_start.rs");
        text.push_str(&read("../mbench-sweep/src/saveguard.rs"));
        text.push_str(&read("../mbench-setup/src/record.rs"));
        let mut seen = 0;
        for w in text.split('"') {
            if (w.starts_with("FIRST_START_") || w == "COPY_NOT_STARTED") && w.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
                seen += 1;
                assert!(first_start_entry(w).is_some(), "no entry for {w}");
            }
        }
        assert!(seen >= 6, "scanned {seen}");
    }
}
// --- FIRST START end ------------------------------------------------------------------------

// --- SAVE IMPORT (mbench setup import-save) -------------------------------------------------
// One appended block: the copy-has-no-save preflight code and the import verb's own codes.
// `lookup()` asks this block right after the first-start block, so every view knows these codes.

/// The save-import codes this block knows.
pub const SAVE_IMPORT_CODES: &[&str] = &["COPY_NO_SAVE", "IMPORT_SOURCE_INVALID", "IMPORT_SOURCE_IS_COPY", "IMPORT_SOURCE_NO_SAVE", "IMPORT_SOURCE_CHANGED", "IMPORT_TARGET_HAS_SAVE", "IMPORT_RUN_LEFTOVER", "IMPORT_FAILED", "RUNNER_NO_SAVE"];

/// The catalogue entry of a save-import code (`None` for any other code).
pub fn save_import_entry(code: &str) -> Option<Entry> {
    Some(match code {
        "COPY_NO_SAVE" => e("This copy has no save yet", "The benchmark copy has no save, so the game cannot reach the place the test plays in. Nothing was started.", "Press Copy your save. mbench copies the save of your own game install into the benchmark copy; your own save is only read.", false),
        "IMPORT_SOURCE_INVALID" => e("That folder has no save to copy", "The folder is not a game install a save can be copied from, so nothing was copied.", "Pick your own larp install in the setup steps, then press Copy your save again.", false),
        "IMPORT_SOURCE_IS_COPY" => e("That folder is the benchmark copy", "A save cannot be copied from the benchmark copy into itself, so nothing was copied.", "Pick your own game install in the setup steps, then press Copy your save again.", false),
        "IMPORT_SOURCE_NO_SAVE" => e("Your game install has no save yet", "Your own game install has not saved a game yet, so there was nothing to copy.", "Play in your own install until the game has saved once, then press Copy your save again.", false),
        "IMPORT_SOURCE_CHANGED" => e("Your save changed during the copy", "Your own save changed while it was being copied, so nothing was copied and the benchmark copy is as it was.", "Close the game, then press Copy your save again.", false),
        "IMPORT_TARGET_HAS_SAVE" => e("The copy already has a save", "The benchmark copy already holds a save, so nothing was copied or replaced.", "Nothing to do. Press Start benchmark.", false),
        "IMPORT_RUN_LEFTOVER" => e("An earlier run is not cleaned up", "An interrupted run still has to put the benchmark copy's saves back, so no save was copied.", "Press Recover, then press Copy your save again.", true),
        "IMPORT_FAILED" => e("The save could not be copied", "Copying the save stopped, and everything was put back as it was. Your own save was not changed.", "Press Copy your save again. If it repeats, check free space on the drive.", false),
        "RUNNER_NO_SAVE" => e("This game folder has no save yet", "The launcher's own game folder has no save, so the game cannot reach the place the test plays in. Nothing was started.", "Start that launcher once yourself and play until you are in the game, then start the benchmark again. mbench does not copy saves into a launcher's own folder.", false),
        _ => return None,
    })
}

// --- SMALLFIX -------------------------------------------------------------------------------
// smallfix items 5 and 10: run codes seen in real runs. A note code (the result still counts,
// or counts without one window) has no action: its `fix` is empty and the cards leave the
// "What to do" line out.

/// The codes of this block whose result note needs no action.
pub const NOTE_CODES: &[&str] = &["DIRECTOR_DRIFT", "DIRECTOR_STALL", "COUNTER_DISAGREE", "LONG_FRAMES", "WEATHER_UNVERIFIED"];

/// smallfix catalogue entries (reached through [`lookup`] and [`entry`]).
pub fn smallfix_entry(code: &str) -> Option<Entry> {
    Some(match code {
        "DEVICE_REMOVED_LOADING" => e("The graphics driver reset while the game was loading", "The graphics driver reset while the game was loading, so nothing was measured.", "Start the run again.", false),
        "DIRECTOR_DRIFT" => e("The scene script ran a little slow", "The scene script took longer than usual on some steps. The result still counts.", "", false),
        "DIRECTOR_STALL" => e("The game paused briefly", "The game stopped drawing for a short moment during the run. The result still counts.", "", false),
        // 0.1.1: a window whose long frames explain the timer gap is kept; the same words as
        // the DIRECTOR_STALL note (the game stopped drawing for a moment), no new wording.
        "LONG_FRAMES" => e("The game paused briefly", "The game stopped drawing for a short moment during the run. The result still counts.", "", false),
        "COUNTER_DISAGREE" => e("A timing check disagreed", "The game's timer and the PC's clock disagreed during a measurement, so that one scene is left out. The rest of the result still counts.", "", false),
        "WEATHER_UNVERIFIED" => e("The weather could not be confirmed", "The game did not confirm the weather the scene asked for. The result still counts.", "", false),
        // G-2: the screen is off (pack run and attach refuse before the launch or the
        // countdown; a no-frame capture with the screen off leads with it).
        "DISPLAY_OFF" => e("The screen is off", "The screen is off, so no frames can be measured. Turn the screen on and start again.", "Turn the screen on (move the mouse or press a key), keep it on during the run, then press Start again.", false),
        // The pack run refuses before the launch when started from a Remote Desktop (RDP) session.
        "REMOTE_DESKTOP" => e("Remote Desktop is connected", "Remote Desktop is connected, so the game cannot be measured on this PC's graphics card. Use a remote tool that shows the real screen, or run it at the PC.", "Disconnect Remote Desktop and start the run at the PC, or connect with a remote tool that shows the real screen, then press Start again.", false),
        // Review fix 5: a warning only (the run log's adapter check); the score and validity are unchanged.
        "ADAPTER_MISMATCH" => e("The game used a different graphics card", "The game rendered on a different graphics adapter than the one recorded for this PC. The result still counts.", "Check that the game runs on the graphics card you want to measure, then run the benchmark again.", false),
        _ => return None,
    })
}

/// Whether the error card for `code` offers the "Copy your save" button (the save-import action).
pub fn offers_import_save(code: &str) -> bool {
    matches!(code, "COPY_NO_SAVE" | "IMPORT_SOURCE_CHANGED" | "IMPORT_FAILED")
}

#[cfg(test)]
mod save_import_tests {
    use super::*;

    #[test]
    fn save_import_codes_are_known_plain_and_actionable() {
        for c in SAVE_IMPORT_CODES {
            let en = lookup(c);
            assert!(en.known, "{c}");
            assert_eq!(Some(en), save_import_entry(c), "{c}: lookup asks the block");
            for t in [en.title, en.what, en.fix] {
                assert!(!t.is_empty() && t.is_ascii() && !t.contains('\\') && !t.contains('/') && !t.contains("mbench setup"), "{c}: {t}");
            }
        }
        assert!(offers_import_save("COPY_NO_SAVE") && lookup("COPY_NO_SAVE").fix.contains("Copy your save"));
        assert!(!offers_import_save("COPY_NOT_STARTED") && offers_first_start("COPY_NOT_STARTED"));
        assert!(save_import_entry("SAVES_BUSY").is_none());
        assert_eq!(entry("PLAN_TEMP_LEFTOVER"), lookup("PLAN_TEMP_LEFTOVER"), "other codes are unchanged");
    }

    /// Every save-import code the tools emit (codes module, the verb, the preflight) has an entry here.
    #[test]
    fn every_emitted_save_import_code_is_catalogued() {
        let read = |rel: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap();
        let mut text = read("../mbench-sweep/src/lib.rs");
        text.push_str(&read("../mbench/src/import_save.rs"));
        text.push_str(&read("../mbench-detect/src/savepaths.rs"));
        let mut seen = 0;
        for w in text.split('"') {
            if (w.starts_with("IMPORT_") || w == "COPY_NO_SAVE") && w.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
                seen += 1;
                assert!(save_import_entry(w).is_some(), "no entry for {w}");
            }
        }
        assert!(seen >= 8, "scanned {seen}");
    }
}
// --- SAVE IMPORT end ------------------------------------------------------------------------

/// True when the card has a "What to do" line for this entry (note codes have none).
pub fn has_fix(en: &Entry) -> bool {
    !en.fix.is_empty()
}

#[cfg(test)]
mod smallfix_tests {
    use super::*;

    #[test]
    fn device_removed_while_loading_is_one_plain_code() {
        let en = lookup("DEVICE_REMOVED_LOADING");
        assert!(en.known && !en.recover);
        assert!(en.what.contains("graphics driver reset while the game was loading"), "{}", en.what);
        assert_eq!(en.fix, "Start the run again.");
        assert_eq!(entry("DEVICE_REMOVED_LOADING"), en);
        assert_eq!(mbench_score::crash::DEVICE_REMOVED_LOADING, "DEVICE_REMOVED_LOADING");
        assert!(crate::parse::CARD_RUN_CODES.contains(&"DEVICE_REMOVED_LOADING"), "the code reaches the launcher card");
    }

    /// smallfix item 9: the first start is automatic now; no text asks the
    /// player to close the game at a certain screen.
    #[test]
    fn no_text_asks_to_close_the_game_by_hand() {
        let needle = ["title", "screen"].join(" ");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<std::path::PathBuf> = ["errors.rs", "views_setup.rs", "views_start.rs", "ui.rs", "pages.rs", "spawn.rs"].iter().map(|f| dir.join("src").join(f)).collect();
        let root = dir.join("..").join("..");
        files.push(root.join("README.md"));
        if let Ok(rd) = std::fs::read_dir(root.join("docs")) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")));
        }
        for f in &files {
            let t = std::fs::read_to_string(f).unwrap_or_default().to_lowercase();
            assert!(!t.contains(&needle), "{} still asks to close the game at that screen", f.display());
        }
        assert!(entry("SAVES_TARGET_REFUSED").fix.contains("Start the benchmark copy once"));
    }

    #[test]
    fn note_codes_say_whether_the_result_counts_and_ask_nothing() {
        for c in NOTE_CODES {
            let en = lookup(c);
            assert!(en.known && !en.recover && !has_fix(&en), "{c}");
            let counts = en.what.contains("The result still counts.") || en.what.contains("The rest of the result still counts.");
            assert!(counts, "{c}: {}", en.what);
            assert_eq!(en.what.matches(". ").count() + 1, en.what.matches('.').count(), "{c}: plain sentences");
            for t in [en.title, en.what] {
                assert!(t.is_ascii() && !t.contains('\\') && !t.contains('/') && !t.contains('_'), "{c}: {t}");
            }
        }
        assert!(has_fix(&lookup("PLAN_TEMP_LEFTOVER")), "error codes keep their action");
    }
}
