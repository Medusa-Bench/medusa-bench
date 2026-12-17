// SPDX-License-Identifier: GPL-3.0-or-later
//! S-TESTER (PLAN-TRUST rules 4-6, R5): the per-copy record writer.
//!
//! * make-copy and adopt run the validator and write the record when there
//!   is none, never a consent, never a replacement.
//! * `mbench setup record-copy` (no arguments) runs the validator, writes the
//!   record when there is none, or compares it, and prints the digest prefix
//!   and the named difference. It never consents.
//! * `mbench setup record-copy --accept <12 hex>` writes the consent, and
//!   replaces a different record (record-again) in the same step, only when
//!   the prefix equals the digest it would show now. A wrong or missing
//!   prefix leaves no consent.
//!
//! Every write goes through `mbench_detect::out`: the two folders are made
//! with the protected DACL and checked before any write; files are created
//! new (never overwritten). Replacement drops the old consent first, then the
//! old record, so an interruption leaves less trust, never more.

use crate::{Refusal, Res};
use mbench_detect::config;
use mbench_detect::fsread;
use mbench_detect::out;
use mbench_detect::scan::HostEnv;
use mbench_vicehook::record::{self, CopyContext, Leftovers, ReadErr};
use mbench_vicehook::state::{self, VhEnv};
use mbench_vicehook::Pin;
use std::path::Path;

/// What the caller can check that this crate cannot (a running game).
pub struct Checks<'a> {
    /// `true` = a game runs or cannot be ruled out (fail closed).
    pub game_running: &'a dyn Fn() -> bool,
    /// Save import after make-copy (the mbench binary supplies it): `Ok(Some(line))`
    /// = copied (the plain line), `Ok(None)` = the install has no save to copy.
    pub import_save: &'a dyn Fn() -> Result<Option<String>, Refusal>,
}

/// The import hook when no save import is available (this crate alone).
pub fn no_import() -> Result<Option<String>, Refusal> {
    Err(Refusal { code: "IMPORT_FAILED", text: "Copy your save with mbench setup import-save.".into() })
}

/// Who asks: setup (make-copy, adopt) or the interactive verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Setup,
    Verb,
}

/// What `record_copy` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// The full record digest (the person sees the first 12 hex).
    pub digest: String,
    /// A record was written now.
    pub written: bool,
    /// A different record was replaced now (record-again with consent).
    pub replaced: bool,
    /// The consent for this digest is in place (now or from before).
    pub consented: bool,
    /// The record on file differs from the copy now (not replaced).
    pub differs: bool,
    /// The named difference from the record on file (empty when none).
    pub diff: Vec<String>,
    /// S-GENERIC v2 (R6): the engine family of an inferred record, shown before the code.
    pub family: Option<Family>,
}

/// S-GENERIC v2 (R6): what the consent covers for an inferred record: the
/// engine family, the environment names the launch sets, and the folders the
/// run watches (placeholders, never a user name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Family {
    pub stem: String,
    pub env_names: Vec<String>,
    pub folders: Vec<String>,
}

impl Family {
    pub fn of(l: &record::LaunchFacts) -> Family {
        let prefix = format!("{}_", l.stem.to_ascii_uppercase());
        let env_names = l.slots_present.iter().map(|s| format!("{prefix}{s}")).collect();
        let exe_stem = l.name().strip_suffix(".exe").unwrap_or(l.name()).to_string();
        let mut names: Vec<String> = Vec::new();
        for n in ["larp".to_string(), l.stem.clone(), exe_stem] {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let mut folders = Vec::new();
        for base in ["%LOCALAPPDATA%", "%APPDATA%"] {
            for n in &names {
                folders.push(format!("{base}\\{n}"));
            }
        }
        Family { stem: l.stem.clone(), env_names, folders }
    }

    /// The lines `record-copy` prints before the code: one `Engine family:` line, then the names and folders.
    pub fn lines(&self) -> Vec<String> {
        vec![format!("Engine family: {}", self.stem), format!("  environment names it sets: {}", self.env_names.join(", ")), format!("  folders it watches: {}", self.folders.join(", "))]
    }
}

impl Done {
    pub fn prefix(&self) -> &str {
        &self.digest[..record::PREFIX_LEN]
    }
}

fn r(code: &'static str, text: &str) -> Refusal {
    Refusal { code, text: text.to_string() }
}

/// The refusal for a validator code (rule 7: every card says what to do next).
pub fn validator_refusal(e: &record::Refused) -> Refusal {
    let names = if e.names.is_empty() { String::new() } else { format!(" ({})", e.names.join(", ")) };
    let text = match e.code {
        "RECORD_GAME_RUNNING" => "The game is running. Close it, then try again.".to_string(),
        "COPY_NOT_STARTED" => NOT_STARTED_TEXT.to_string(),
        "RECORD_RUN_LEFTOVER" => "An earlier run did not finish cleaning up. Press Recover (or run mbench recover), then try again.".to_string(),
        "GAME_BUILD_DIFFERS" => "This game build is not the one mbench supports, so the runtime cannot be recorded. Update the game to the supported build, then try again.".to_string(),
        "RECORD_GAME_DIR_MISSING" => "The copy does not say where the game is (game-dir.txt), or the game is not there. Start the copy once with its own launcher, then try again.".to_string(),
        "RECORD_NOT_CLEAN" => format!("The copy has mods folders with files in them{names}. Empty them (or make a fresh copy), then try again."),
        "RECORD_MFG_FOLDER" => format!("The copy has a frame-generation unlocker folder{names}. Remove it, then try again."),
        "RECORD_PROXY_SLOT" => format!("The copy has a loader DLL mbench does not allow in bin{names}. Remove it, then try again."),
        "RECORD_ASI_IN_BIN" => format!("The copy has .asi plugins in bin{names}. Remove them, then try again."),
        "RECORD_OPTI_POLICY" => format!("OptiScaler.ini loads extra code or changes where code comes from{names}. Set that key back to auto, then try again."),
        "RECORD_WALK" => format!("The copy's bin folder or its top folder holds a link, an unreadable entry, two names that differ only by case, or too many files{names}. Fix that or make a fresh copy, then try again."),
        _ => format!("The copy could not be recorded{names}. Make a fresh copy, then try again."),
    };
    Refusal { code: e.code, text }
}

/// The plain sentence for a benchmark copy that was never started (same as the run's).
pub const NOT_STARTED_TEXT: &str = "This copy has not been started yet. Start it once from here.";

/// The record folder state and its protection, made when missing.
fn ensure_dirs(ctx: &CopyContext) -> Res<()> {
    let weak = || r("COPY_RECORD_WEAK_ACL", "The folder that keeps this copy's record is not protected. Remove the copy-records folder in your mbench data folder, then run mbench setup record-copy again.");
    let user = out::current_user_sid().ok_or_else(weak)?;
    let store = ctx.records_dir.parent().ok_or_else(weak)?;
    if !fsread::is_plain_dir(store) || !record::no_reparse(store) {
        return Err(r("NO_STORE", "The mbench data folder is missing or is a link. Run setup again, then try again."));
    }
    for d in [&ctx.records_dir, &ctx.dir] {
        if !fsread::exists_nofollow(d) {
            out::create_protected_dir(d, &user).map_err(|_| weak())?;
        }
        if !record::no_reparse(d) || !record::protected_dir_ok(d) {
            return Err(weak());
        }
    }
    Ok(())
}

fn write_new(ctx: &CopyContext, name: &str, bytes: &[u8]) -> Res<()> {
    out::write_new_file_in(&ctx.dir, name, bytes).map_err(|_| r("COPY_RECORD_WRITE_FAILED", "This copy's record could not be saved. Check free space and try again."))
}

fn drop_file(ctx: &CopyContext, name: &str) -> Res<()> {
    if out::drop_state_file(&ctx.dir, name) {
        Ok(())
    } else {
        Err(r("COPY_RECORD_WRITE_FAILED", "The old record of this copy could not be replaced. Close other mbench windows and try again."))
    }
}

/// The run leftovers the validator refuses on, from the configured runs folder.
fn leftovers(la: &Path, game_running: bool) -> Leftovers {
    let runs = config::load_from(Some(la), &mut mbench_detect::sys::drive_is_fixed).map(|c| c.runs_root).ok();
    let armed = runs.as_deref().is_some_and(|d| fsread::exists_nofollow(&d.join("vh-armed.json")) || fsread::exists_nofollow(&d.join("sweep-armed.json")));
    // A snapshot still to restore is a `pending-*` (or an interrupted `stage-*`)
    // entry; kept `restored-*` folders are finished runs, never a leftover.
    // Anything else, or an unreadable folder, counts (fail closed).
    let saves = runs.as_deref().is_some_and(|d| {
        let b = d.join("saves-backup");
        fsread::exists_nofollow(&b)
            && (!fsread::is_plain_dir(&b) || std::fs::read_dir(&b).map_or(true, |it| it.into_iter().any(|e| e.map_or(true, |e| !e.file_name().to_string_lossy().starts_with("restored-")))))
    });
    Leftovers { game_running, armed_marker: armed, saves_snapshot: saves }
}

/// Whether the copy's engine is `bin\larp.exe` (any entry of that name counts:
/// such a copy keeps the larp.exe rules, COPY_NOT_STARTED included).
pub fn engine_is_larp_exe(root: &Path) -> bool {
    record::engine_is_larp_exe(root)
}

/// S-GENERIC: the copy's runtime record as `setup status` shows it. Read-only:
/// the record is captured and compared, nothing is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecState {
    /// No record yet.
    Missing,
    /// cardfix item 3: no record, and none is needed: the copy passes the arm
    /// gate on the pinned path (the tested build), which never reads a record.
    NotNeeded,
    /// Recorded, the same as now, not accepted.
    NotAccepted,
    /// Recorded, the same as now, accepted.
    Accepted,
    /// The copy differs from its record (the game or someone wrote into recorded files).
    Changed,
    /// A generic run or first start blocked the copy (its reason code).
    Blocked(String),
    /// The record cannot be taken now (its refusal code).
    Unknown(&'static str),
}

/// The copy's record state and whether its launch settings are inferred (generic).
pub fn record_state(env: &HostEnv, root: &Path) -> (RecState, bool) {
    record_state_in(env, VhEnv::from_process().temp, root)
}

/// [`record_state`] with the temp folder given (tests).
pub fn record_state_in(env: &HostEnv, temp: Option<std::path::PathBuf>, root: &Path) -> (RecState, bool) {
    // The same gate `pack run` evaluates (arm director, the compiled-in pins).
    record_state_with(env, temp, root, &|root, venv| state::state_with_embedded_gate(root, venv, &Pin::VICEHOOK, None, state::Arm::Director))
}

/// cardfix item 3: the copy needs no record: the arm gate proceeds on the
/// pinned path (tier `pinned`). Anything else (a refusal, path B) is `false`.
pub fn pinned_by_gate(r: &mbench_vicehook::Report) -> bool {
    r.arm_gate.result == state::GateResult::Proceed && r.arm_gate.trust_tier == Some(record::TrustTier::Pinned)
}

/// [`record_state_in`] with the gate given (tests pass fixture pins). The gate
/// runs only for a non-generic copy with no record, read-only.
pub fn record_state_with(env: &HostEnv, temp: Option<std::path::PathBuf>, root: &Path, gate: &dyn Fn(&Path, &VhEnv) -> mbench_vicehook::Report) -> (RecState, bool) {
    let generic = !engine_is_larp_exe(root);
    let Some(la) = env.local_appdata.as_deref() else { return (RecState::Unknown("NO_LOCALAPPDATA"), generic) };
    let Ok(root) = state::check_package(root) else { return (RecState::Unknown("NOT_A_PACKAGE"), generic) };
    let Ok(ctx) = record::context(&root, Some(la)) else { return (RecState::Unknown("COPY_NOT_CONFIGURED"), generic) };
    if let Some(reason) = record::generic_blocked(&ctx) {
        return (RecState::Blocked(reason), generic);
    }
    let venv = VhEnv { host: env.clone(), temp };
    let rec = match record::capture(&root, &venv, &Pin::VICEHOOK, &ctx, leftovers(la, false)) {
        Ok(r) => r,
        Err(e) => return (RecState::Unknown(e.code), generic),
    };
    let generic = rec.launch.is_some();
    let dg = record::digest(&rec.to_bytes());
    let st = match record::read_record(&ctx, rec_title(&rec)) {
        Err(ReadErr::Missing) if !generic && pinned_by_gate(&gate(&root, &venv)) => RecState::NotNeeded,
        Err(ReadErr::Missing) => RecState::Missing,
        Err(ReadErr::Untrusted(_)) => RecState::Unknown("COPY_RECORD_UNTRUSTED"),
        Ok((_, old)) if old == dg => {
            if record::consented(&ctx, &dg) {
                RecState::Accepted
            } else {
                RecState::NotAccepted
            }
        }
        Ok(_) => RecState::Changed,
    };
    (st, generic)
}

/// The plain `setup status` line for a record state (no path).
pub fn record_state_line(st: &RecState, generic: bool, started: bool) -> String {
    match st {
        RecState::Missing | RecState::NotAccepted if generic => "not accepted. Next: record and accept this runtime (mbench setup record-copy, then mbench setup record-copy --accept with the characters it shows); then the first start".into(),
        RecState::Missing => "not recorded yet. Next: mbench setup record-copy".into(),
        RecState::NotNeeded => "not needed (pinned build)".into(),
        RecState::NotAccepted => "recorded, not accepted. Next: mbench setup record-copy --accept with the characters mbench setup record-copy shows".into(),
        RecState::Accepted if generic && !started => "recorded and accepted. Next: the first start (mbench setup first-start)".into(),
        RecState::Accepted => "recorded and accepted".into(),
        RecState::Changed => "CHANGED: files the record covers were changed (for example by the first start). Nothing runs on it. Next: record again and accept (mbench setup record-copy, then mbench setup record-copy --accept with the characters it shows)".into(),
        RecState::Blocked(r) => format!("blocked ({r}). Nothing runs on it. Next: mbench setup record-copy, then mbench setup record-copy --accept with the characters it shows; that clears the block"),
        RecState::Unknown(c) => format!("cannot be checked now ({c})"),
    }
}

/// Rule 4-6 / R5: validate the configured copy at `root`, then write,
/// compare, replace or consent as described in the module docs.
pub fn record_copy(env: &HostEnv, root: &Path, accept: Option<&str>, mode: Mode, checks: &Checks) -> Res<Done> {
    record_copy_in(env, VhEnv::from_process().temp, root, accept, mode, checks)
}

/// [`record_copy`] with the temp folder given (tests).
pub fn record_copy_in(env: &HostEnv, temp: Option<std::path::PathBuf>, root: &Path, accept: Option<&str>, mode: Mode, checks: &Checks) -> Res<Done> {
    let la = env.local_appdata.as_deref().ok_or_else(|| r("NO_LOCALAPPDATA", "Windows did not say where your user data folder is."))?;
    let root = state::check_package(root).map_err(|_| r("NOT_A_PACKAGE", "The benchmark copy is not a larp package. Make the benchmark copy again."))?;
    let ctx = record::context(&root, Some(la)).map_err(|c| match c {
        "COPY_MARKER_MISSING" => r(c, "This folder is not a benchmark copy made by mbench. Make the copy (or adopt it) first."),
        _ => r("COPY_NOT_CONFIGURED", "This folder is not your configured benchmark copy. Make the copy (or adopt it) first."),
    })?;
    // S-OPTI (O2): while a run's preset edit of OptiScaler.ini is not restored, the
    // copy holds the preset's bytes; they must never become the recorded baseline.
    if record::opti_preset_pending(&ctx) {
        return Err(r("RECORD_PRESET_PENDING", "A benchmark run's settings are still in this copy's OptiScaler.ini. Press Recover (or run mbench recover), then try again."));
    }
    if let Some(p) = accept {
        if !record::prefix_ok(p) {
            return Err(r("COPY_CONSENT_PREFIX", "Type the 12 characters mbench showed for this copy (run mbench setup record-copy to see them)."));
        }
    }
    let venv = VhEnv { host: env.clone(), temp };
    let running = (checks.game_running)();
    // First start: a copy the game never started has no saves and settings yet;
    // it gets its own code (not a run leftover). A running game is refused first.
    // S-GENERIC order (make-copy -> record -> accept -> first start): a copy whose
    // engine is not larp.exe is recorded before its first start (the record covers
    // the runtime files, not the game's data); its first start needs the accepted record.
    if !running && engine_is_larp_exe(&root) && !crate::wizard::copy_saves_ready(&root) {
        return Err(validator_refusal(&record::Refused { code: "COPY_NOT_STARTED", names: Vec::new() }));
    }
    let rec = record::capture(&root, &venv, &Pin::VICEHOOK, &ctx, leftovers(la, running)).map_err(|e| validator_refusal(&e))?;
    let bytes = rec.to_bytes();
    let dg = record::digest(&bytes);
    let accepted = match accept {
        Some(p) if p == &dg[..record::PREFIX_LEN] => true,
        Some(_) => return Err(r("COPY_CONSENT_PREFIX", "Those characters do not match this copy as it is now. Run mbench setup record-copy again and type the characters it shows.")),
        None => false,
    };
    if accepted && mode == Mode::Setup {
        return Err(r("COPY_CONSENT_PREFIX", "Accept the runtime with mbench setup record-copy."));
    }
    ensure_dirs(&ctx)?;
    let mut done = Done { digest: dg.clone(), written: false, replaced: false, consented: false, differs: false, diff: Vec::new(), family: rec.launch.as_ref().map(Family::of) };
    match record::read_record(&ctx, rec_title(&rec)) {
        Err(ReadErr::Missing) => {
            write_new(&ctx, record::RECORD_NAME, &bytes)?;
            done.written = true;
        }
        // P3 fix (independent check): a stored record file that cannot be read back because of
        // its own permissions is replaced by recording again, the same way as record-again with
        // fresh consent, instead of asking the user to delete the copy-records folder by hand.
        // Both folders are protected: ensure_dirs passed above and is checked once more here
        // (read_doc reports COPY_RECORD_WEAK_ACL for the folders too). The new record still
        // needs a fresh accept below (done.consented stays false).
        Err(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL")) => {
            ensure_dirs(&ctx)?;
            if fsread::exists_nofollow(&ctx.dir.join(record::CONSENT_NAME)) {
                drop_file(&ctx, record::CONSENT_NAME)?;
            }
            drop_file(&ctx, record::RECORD_NAME)?;
            write_new(&ctx, record::RECORD_NAME, &bytes)?;
            done.replaced = true;
        }
        Err(ReadErr::Untrusted(_)) => {
            return Err(r("COPY_RECORD_UNTRUSTED", "This copy's stored record cannot be trusted (changed by hand, or a link). Remove the copy-records folder in your mbench data folder, then run mbench setup record-copy again."));
        }
        Ok((_, old_dg)) if old_dg == dg => {
            // Defect D (g9): a blocked copy reads "not accepted" until it is accepted again, so the
            // verb shows the characters to type (the accept below is what clears the block).
            done.consented = record::consented(&ctx, &dg) && !fsread::exists_nofollow(&ctx.dir.join(record::BLOCKED_NAME));
        }
        Ok((old, _)) => {
            done.diff = record::diff(&old, &rec).lines();
            if !accepted {
                done.differs = true;
                return Ok(done);
            }
            // Record-again with fresh consent: drop the old consent, then the
            // old record, then write the new record.
            if fsread::exists_nofollow(&ctx.dir.join(record::CONSENT_NAME)) {
                drop_file(&ctx, record::CONSENT_NAME)?;
            }
            drop_file(&ctx, record::RECORD_NAME)?;
            write_new(&ctx, record::RECORD_NAME, &bytes)?;
            done.replaced = true;
        }
    }
    // S-GENERIC (G1): only an accepted record-copy clears a blocked generic
    // copy (the reason was shown by the refusal that blocked it).
    if accepted && fsread::exists_nofollow(&ctx.dir.join(record::BLOCKED_NAME)) {
        drop_file(&ctx, record::BLOCKED_NAME)?;
    }
    if accepted && !done.consented {
        if fsread::exists_nofollow(&ctx.dir.join(record::CONSENT_NAME)) {
            drop_file(&ctx, record::CONSENT_NAME)?;
        }
        write_new(&ctx, record::CONSENT_NAME, &record::consent_bytes(&ctx.copy_id, &dg))?;
        done.consented = record::consented(&ctx, &dg);
        if !done.consented {
            return Err(r("COPY_RECORD_WRITE_FAILED", "The consent could not be saved. Try again."));
        }
    }
    Ok(done)
}

fn rec_title(rec: &record::CopyRecord) -> Option<&Path> {
    Some(Path::new(rec.title_path.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_detect::config::Config;
    use mbench_testkit as tk;
    use mbench_vicehook::pin::VH_KNOWN_BUILD;
    use std::path::PathBuf;

    const ID: &str = "00112233445566778899aabbccddeeff";

    struct F {
        _t: tk::TempDir,
        pkg: PathBuf,
        env: HostEnv,
        temp: PathBuf,
    }

    fn fixture() -> F {
        let t = tk::temp();
        let pkg = tk::vh::vh_package(t.path(), Some(VH_KNOWN_BUILD));
        tk::put(&pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
        tk::put(&pkg, "bin\\libxess.dll", "xess");
        tk::put(&pkg, "bin\\OptiScaler.ini", "[Plugins]\r\nLoadAsiPlugins=false\r\n");
        tk::put(&pkg, config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{ID}","created":1,"files":1}}"#));
        // Started once: the game made its saves folder and settings.ini.
        tk::mkdir(&pkg, "data\\7952987A\\saves");
        tk::put(&pkg, "data\\7952987A\\settings.ini", "[picture]\r\n");
        let la = tk::mkdir(t.path(), "LocalAppData");
        tk::mkdir(&la, "mbench");
        let cfg = Config { bench_root: pkg.clone(), ..config::defaults_for(&la) };
        tk::put(&la, &config::config_path(&la).strip_prefix(&la).unwrap().to_string_lossy(), config::render(&cfg));
        let temp = tk::mkdir(t.path(), "Temp");
        F { _t: t, pkg, env: HostEnv { local_appdata: Some(la), ..HostEnv::default() }, temp }
    }

    fn run(f: &F, accept: Option<&str>, mode: Mode) -> Res<Done> {
        record_copy_in(&f.env, Some(f.temp.clone()), &f.pkg, accept, mode, &Checks { game_running: &|| false, import_save: &no_import })
    }

    fn ctx(f: &F) -> CopyContext {
        record::context(&f.pkg, f.env.local_appdata.as_deref()).unwrap()
    }

    /// R5: only `--accept <the prefix shown now>` consents; a wrong, malformed
    /// or missing prefix, or setup mode, leaves no consent.
    #[test]
    fn only_the_typed_prefix_consents() {
        let f = fixture();
        let d = run(&f, None, Mode::Verb).unwrap();
        assert!(d.written && !d.consented);
        assert!(!fsread::exists_nofollow(&ctx(&f).dir.join(record::CONSENT_NAME)));
        assert!(record::protected_dir_ok(&ctx(&f).dir) && record::protected_dir_ok(&ctx(&f).records_dir));
        let wrong = if d.prefix().starts_with('0') { "111111111111" } else { "000000000000" };
        assert_eq!(run(&f, Some(wrong), Mode::Verb).unwrap_err().code, "COPY_CONSENT_PREFIX");
        assert_eq!(run(&f, Some(&d.prefix().to_uppercase()), Mode::Verb).unwrap_err().code, "COPY_CONSENT_PREFIX");
        assert_eq!(run(&f, Some(&d.digest[..11]), Mode::Verb).unwrap_err().code, "COPY_CONSENT_PREFIX");
        assert_eq!(run(&f, Some(d.prefix()), Mode::Setup).unwrap_err().code, "COPY_CONSENT_PREFIX");
        assert!(!record::consented(&ctx(&f), &d.digest));
        let ok = run(&f, Some(d.prefix()), Mode::Verb).unwrap();
        assert!(ok.consented && !ok.written);
        assert!(record::consented(&ctx(&f), &d.digest));
        // Idempotent.
        assert!(run(&f, None, Mode::Verb).unwrap().consented);
    }

    /// S-OPTI (O2): while a run's preset edit of OptiScaler.ini is pending (its marker or its
    /// backup in the copy's protected record folder), record-copy refuses: the preset bytes
    /// never become the recorded baseline, and nothing (record or consent) is written.
    #[test]
    fn record_copy_refuses_while_a_preset_edit_is_pending() {
        for name in [record::OPTI_PRESET_MARKER, record::OPTI_PRESET_BACKUP] {
            let f = fixture();
            let c = ctx(&f);
            let user = out::current_user_sid().unwrap();
            for d in [&c.records_dir, &c.dir] {
                out::create_protected_dir(d, &user).unwrap();
            }
            out::write_new_file_in(&c.dir, name, b"x").unwrap();
            assert!(record::opti_preset_pending(&c));
            let e = run(&f, None, Mode::Verb).unwrap_err();
            assert_eq!(e.code, "RECORD_PRESET_PENDING", "{name}");
            assert!(e.text.contains("Recover"));
            assert!(!fsread::exists_nofollow(&c.dir.join(record::RECORD_NAME)) && !fsread::exists_nofollow(&c.dir.join(record::CONSENT_NAME)));
            assert_eq!(run(&f, Some("000000000000"), Mode::Verb).unwrap_err().code, "RECORD_PRESET_PENDING");
            // Once restored (the file gone), record-copy works again.
            assert!(out::drop_state_file(&c.dir, name));
            assert!(run(&f, None, Mode::Verb).unwrap().written);
        }
    }

    /// Rule 6: record-again shows the named diff, replaces nothing without
    /// fresh consent, and replaces the record and consent with it.
    #[test]
    fn record_again_needs_fresh_consent() {
        let f = fixture();
        let d = run(&f, None, Mode::Verb).unwrap();
        run(&f, Some(d.prefix()), Mode::Verb).unwrap();
        tk::put(&f.pkg, "bin\\libxess.dll", "xess 2");
        let again = run(&f, None, Mode::Verb).unwrap();
        assert!(again.differs && !again.consented && !again.replaced);
        assert_eq!(again.diff, ["changed: libxess.dll"]);
        assert_ne!(again.digest, d.digest);
        // Setup mode never replaces.
        assert!(run(&f, None, Mode::Setup).unwrap().differs);
        assert!(record::consented(&ctx(&f), &d.digest), "the old consent stays for the old record");
        // The old prefix does not accept the new state.
        assert_eq!(run(&f, Some(d.prefix()), Mode::Verb).unwrap_err().code, "COPY_CONSENT_PREFIX");
        let r = run(&f, Some(again.prefix()), Mode::Verb).unwrap();
        assert!(r.replaced && r.consented);
        assert!(record::consented(&ctx(&f), &again.digest) && !record::consented(&ctx(&f), &d.digest));
    }

    /// First start: a never-started copy gets COPY_NOT_STARTED (not a run
    /// leftover); kept `restored-*` snapshots are no leftover; a `pending-*` or
    /// `stage-*` snapshot still is RECORD_RUN_LEFTOVER; a running game is refused first.
    #[test]
    fn never_started_copy_and_run_leftovers_get_their_own_codes() {
        let f = fixture();
        tk::rmdir(&f.pkg.join("data\\7952987A\\saves"));
        let e = run(&f, None, Mode::Verb).unwrap_err();
        assert_eq!(e.code, "COPY_NOT_STARTED");
        assert_eq!(e.text, NOT_STARTED_TEXT);
        assert!(!fsread::exists_nofollow(&ctx(&f).dir), "nothing written");
        let e = record_copy_in(&f.env, Some(f.temp.clone()), &f.pkg, None, Mode::Verb, &Checks { game_running: &|| true, import_save: &no_import }).unwrap_err();
        assert_eq!(e.code, "RECORD_GAME_RUNNING");
        tk::mkdir(&f.pkg, "data\\7952987A\\saves");
        let runs = config::load_from(f.env.local_appdata.as_deref(), &mut |_| true).unwrap().runs_root;
        tk::mkdir(&runs, "saves-backup\\restored-0123456789abcdef0123456789abcdef");
        assert!(run(&f, None, Mode::Verb).unwrap().written, "kept restored snapshots are no leftover");
        for leftover in ["pending-0123456789abcdef0123456789abcdee", "stage-0123456789abcdef0123456789abcded"] {
            let d = tk::mkdir(&runs, &format!("saves-backup\\{leftover}"));
            assert_eq!(run(&f, None, Mode::Verb).unwrap_err().code, "RECORD_RUN_LEFTOVER", "{leftover}");
            tk::rmdir(&d);
        }
        tk::put(&runs, "vh-armed.json", "{}");
        assert_eq!(run(&f, None, Mode::Verb).unwrap_err().code, "RECORD_RUN_LEFTOVER");
    }

    /// S-GENERIC order (make-copy -> record -> accept -> first start): a copy
    /// whose engine is not larp.exe is recorded and accepted before its first
    /// start (no COPY_NOT_STARTED); the read-only status follows each step
    /// and reads CHANGED once a recorded location changes.
    #[test]
    fn a_generic_copy_is_recorded_and_accepted_before_its_first_start() {
        let f = fixture();
        tk::rmdir(&f.pkg.join("data\\7952987A\\saves"));
        tk::vh::make_generic(&f.pkg, "vespera.exe");
        assert!(!crate::wizard::copy_saves_ready(&f.pkg) && !engine_is_larp_exe(&f.pkg));
        let st = || record_state_in(&f.env, Some(f.temp.clone()), &f.pkg);
        assert_eq!(st(), (RecState::Missing, true));
        let d = run(&f, None, Mode::Verb).unwrap();
        assert!(d.written && !d.consented);
        assert_eq!(st(), (RecState::NotAccepted, true));
        assert!(record_state_line(&st().0, true, false).contains("record and accept"));
        let a = run(&f, Some(d.prefix()), Mode::Verb).unwrap();
        assert!(a.consented);
        assert_eq!(st(), (RecState::Accepted, true));
        assert!(record_state_line(&st().0, true, false).contains("first start (mbench setup first-start)"));
        tk::put(&f.pkg, "bin\\shader.bin", "written by the engine");
        assert_eq!(st(), (RecState::Changed, true));
        let line = record_state_line(&st().0, true, true);
        assert!(line.starts_with("CHANGED") && line.contains("record again and accept"), "{line}");
    }

    /// Defect D (g9): the product's way back from a blocked generic copy:
    /// `setup status` names it in one line; `record-copy` shows the characters
    /// (a blocked copy reads not accepted); a wrong prefix leaves the block;
    /// `record-copy --accept <characters>` clears it and the copy reads accepted.
    #[test]
    fn a_blocked_generic_copy_is_cleared_only_by_record_and_accept() {
        let f = fixture();
        tk::rmdir(&f.pkg.join("data\\7952987A\\saves"));
        tk::vh::make_generic(&f.pkg, "vespera.exe");
        let st = || record_state_in(&f.env, Some(f.temp.clone()), &f.pkg);
        let d = run(&f, None, Mode::Verb).unwrap();
        assert!(run(&f, Some(d.prefix()), Mode::Verb).unwrap().consented);
        mbench_detect::out::write_new_file_in(&ctx(&f).dir, record::BLOCKED_NAME, &record::blocked_bytes("GENERIC_NO_COPY_PROOF", "1", "r1")).unwrap();
        assert_eq!(st(), (RecState::Blocked("GENERIC_NO_COPY_PROOF".into()), true));
        let line = record_state_line(&st().0, true, true);
        assert!(!line.contains('\n') && line.contains("GENERIC_NO_COPY_PROOF") && line.contains("record-copy --accept") && line.contains("clears the block"), "{line}");
        let again = run(&f, None, Mode::Verb).unwrap();
        assert!(!again.consented && !again.differs && again.prefix() == d.prefix(), "a blocked copy shows its characters");
        assert!(matches!(st().0, RecState::Blocked(_)), "recording alone does not clear the block");
        assert_eq!(run(&f, Some("000000000000"), Mode::Verb).unwrap_err().code, "COPY_CONSENT_PREFIX");
        assert!(matches!(st().0, RecState::Blocked(_)));
        assert!(run(&f, Some(again.prefix()), Mode::Verb).unwrap().consented);
        assert_eq!(st(), (RecState::Accepted, true));
        assert!(!fsread::exists_nofollow(&ctx(&f).dir.join(record::BLOCKED_NAME)));
    }

    /// cardfix item 3: `setup status` on a copy the gate passes on the pinned
    /// path (the tested build) says the record is not needed, not a to-do;
    /// a gate refusal or a recorded tier keeps "not recorded yet"; a record
    /// that exists is reported as before; a generic copy never asks the gate.
    #[test]
    fn cardfix_a_pinned_copy_needs_no_record() {
        use mbench_vicehook::state::{ArmGate, Arm, GateResult};
        let f = fixture();
        let gate = |result: GateResult, tier: Option<record::TrustTier>| {
            move |root: &Path, venv: &VhEnv| {
                let mut r = mbench_vicehook::state(root, venv, &Pin::VICEHOOK, None);
                r.arm_gate = ArmGate::new(Some(Arm::Director), result, Vec::new(), Vec::new());
                r.arm_gate.trust_tier = tier;
                r
            }
        };
        let st = |g: &dyn Fn(&Path, &VhEnv) -> mbench_vicehook::Report| record_state_with(&f.env, Some(f.temp.clone()), &f.pkg, g);
        assert_eq!(st(&gate(GateResult::Proceed, Some(record::TrustTier::Pinned))), (RecState::NotNeeded, false));
        assert_eq!(record_state_line(&RecState::NotNeeded, false, true), "not needed (pinned build)");
        assert!(!record_state_line(&RecState::NotNeeded, false, false).contains("Next"));
        assert_eq!(st(&gate(GateResult::ArmGateRefused, Some(record::TrustTier::Pinned))), (RecState::Missing, false));
        assert_eq!(st(&gate(GateResult::Proceed, Some(record::TrustTier::Recorded))), (RecState::Missing, false));
        assert_eq!(st(&gate(GateResult::ArmGateRefused, Some(record::TrustTier::None))), (RecState::Missing, false));
        assert_eq!(record_state_line(&RecState::Missing, false, true), "not recorded yet. Next: mbench setup record-copy");
        // The real embedded gate refuses this fixture (not the tested build): unchanged line.
        assert_eq!(record_state_in(&f.env, Some(f.temp.clone()), &f.pkg), (RecState::Missing, false));
        // A record that exists is reported as before, even when the gate would pass.
        let d = run(&f, None, Mode::Verb).unwrap();
        assert_eq!(st(&gate(GateResult::Proceed, Some(record::TrustTier::Pinned))), (RecState::NotAccepted, false));
        run(&f, Some(d.prefix()), Mode::Verb).unwrap();
        assert_eq!(st(&gate(GateResult::Proceed, Some(record::TrustTier::Pinned))), (RecState::Accepted, false));
        // A generic copy never asks the gate.
        let g = fixture();
        tk::rmdir(&g.pkg.join("data\\7952987A\\saves"));
        tk::vh::make_generic(&g.pkg, "vespera.exe");
        let never = |_: &Path, _: &VhEnv| -> mbench_vicehook::Report { panic!("the gate must not run for a generic copy") };
        assert_eq!(record_state_with(&g.env, Some(g.temp.clone()), &g.pkg, &never), (RecState::Missing, true));
    }

    #[test]
    fn validator_refusals_say_what_to_do_next() {
        let f = fixture();
        tk::put(&f.pkg, "bin\\x.asi", "asi");
        let e = run(&f, None, Mode::Verb).unwrap_err();
        assert_eq!(e.code, "RECORD_ASI_IN_BIN");
        assert!(e.text.contains("then try again") && e.text.contains("x.asi"));
        let g = fixture();
        let e = record_copy_in(&g.env, Some(g.temp.clone()), &g.pkg, None, Mode::Verb, &Checks { game_running: &|| true, import_save: &no_import }).unwrap_err();
        assert_eq!(e.code, "RECORD_GAME_RUNNING");
        assert!(!fsread::exists_nofollow(&ctx(&g).dir));
    }

    /// P3 fix (independent check): a stored record file whose own permissions were widened so
    /// the read refuses it is replaced by `record-copy` when both folders are protected; the
    /// new record still needs a fresh accept and nothing asks the user to delete the folder.
    #[test]
    fn a_record_file_with_a_weak_acl_is_replaced_by_recording_again() {
        let f = fixture();
        let d0 = run(&f, None, Mode::Verb).unwrap();
        assert!(d0.written && !d0.consented);
        let c = ctx(&f);
        let rp = c.dir.join(record::RECORD_NAME);
        assert!(tk::icacls(&rp, &["/grant", "*S-1-5-11:(R)"]), "icacls grant failed");
        assert!(matches!(record::read_record(&c, None), Err(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"))));
        // Record again: the file is replaced (not refused), the old consent is gone, and a fresh
        // accept is still needed.
        let d1 = run(&f, None, Mode::Verb).unwrap();
        assert!(d1.replaced && !d1.written && !d1.consented, "{d1:?}");
        assert_eq!(d1.digest, d0.digest);
        assert!(!matches!(record::read_record(&c, None), Err(ReadErr::Untrusted("COPY_RECORD_WEAK_ACL"))));
        assert!(!record::consented(&c, &d1.digest));
        let ok = run(&f, Some(d1.prefix()), Mode::Verb).unwrap();
        assert!(ok.consented && !ok.replaced && !ok.written, "{ok:?}");
        assert!(record::consented(&c, &d1.digest));
        // The replaced record itself is protected again (readable up to the copy binding).
        assert!(matches!(record::read_record(&c, None), Ok(_) | Err(ReadErr::Untrusted("COPY_RECORD_NOT_THIS_COPY"))));
    }
}
