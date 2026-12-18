// SPDX-License-Identifier: GPL-3.0-or-later
//! §4.2 argument vector and the pm output location (R4-1).
//!
//! [`build`] is a pure function: typed values in, an exact argument vector out
//! (tested as golden vectors). Never a shell string, never `cmd /c`, never
//! PowerShell. Only the flags in [`FLAGS`] can ever be emitted; the session
//! name is a [`SessionName`], so it always reads `mbench-<own pid>-<nonce>`.
//!
//! SEC5-7: every element, argv[0] included, must be printable ASCII
//! (`0x20..=0x7E`) without `"`, else `PM_PATH_NOT_ASCII` (exit 2). PresentMon
//! 2.6.1's console app is `wmain(int argc, wchar_t** argv)` (`PresentMon/MainThread.cpp`
//! L220, tag v2.6.1; R6-4c): printable ASCII without `"` makes every view of each
//! argument identical (the command-line quoting, the wide `argv`, and any narrow
//! conversion PresentMon may make internally).
//!
//! [`build_stdout`] is the same vector with `--output_file <csv>` replaced by
//! `--output_stdout` (live overlay numbers; chosen by [`stdout_mode`]); mbench
//! then writes `<staging>\capture.csv` itself (`crate::stream`).
//!
//! [`prepare_out`] resolves the pm out dir, runs `acl::check_pm_out_dir` on it
//! before any staging folder exists, then creates the protected staging folder
//! and records `capture.csv` as the one file the child may write.

use crate::acl::{self, OutDirFail, OutDirKind};
use crate::etw::SessionName;
use mbench_detect::guard;
use mbench_detect::out::{self, OutErr, Staging};
use mbench_detect::scan::HostEnv;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The only flags [`build`] emits, in order (§4.2).
pub const FLAGS: [&str; 11] = [
    "--process_id",
    "--output_file",
    "--session_name",
    "--no_console_stats",
    "--qpc_time",
    "--track_frame_type",
    "--no_track_input",
    "--write_display_time",
    "--timed",
    "--terminate_after_timed",
    "--terminate_on_proc_exit",
];

/// §0.4: the CSV header PresentMon 2.6.1 writes for exactly the [`FLAGS`]
/// vector (default metrics, not the v2 metric set; `--qpc_time` gives `TimeInQPC`
/// and `CPUStartQPC`; `--track_frame_type` gives `FrameType`;
/// `--write_display_time` gives `DisplayTimeAbs`; display and GPU tracking on;
/// `--no_track_input` drops the input columns). Derived from 2.6.1's
/// `WriteCsvHeader<FrameMetrics>`; it is a function of the argument vector, so
/// it lives beside [`build`]. Self-test step 6 compares the CSV's first line
/// (one trailing `\r` removed) byte for byte.
pub const PM261_HEADER_MBENCH: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,AllowsTearing,PresentMode,\
FrameType,TimeInQPC,MsBetweenSimulationStart,MsBetweenPresents,MsBetweenDisplayChange,MsInPresentAPI,\
MsRenderPresentLatency,MsUntilDisplayed,CPUStartQPC,MsBetweenAppStart,MsCPUBusy,MsCPUWait,MsGPULatency,\
MsGPUTime,MsGPUBusy,MsGPUWait,MsAnimationError,AnimationTime,MsFlipDelay,DisplayTimeAbs";

/// The file PresentMon writes inside the staging folder.
pub const CSV_NAME: &str = "capture.csv";
/// `--timed` for the self-test.
pub const SELFTEST_SECONDS: u32 = 2;
/// Upper bound of `pm capture --seconds`. FIX2: 3600 (was 900) so one
/// capture covers a Director pack run of up to 60 min (the v0.1 run lasted
/// ~19 min). At the 256 MiB / 2,000,000-row CSV caps this still leaves
/// room for over 500 rows/s for the full hour; past them ingest refuses.
pub const MAX_SECONDS: u32 = 3600;
/// The System process; never an attach target.
pub const SYSTEM_PID: u32 = 4;

/// What PresentMon is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `pm capture --pid <pid> --seconds <seconds>`.
    Capture { pid: u32, seconds: u32 },
    /// `pm self-test`: attach to mbench's own pid for [`SELFTEST_SECONDS`].
    SelfTest,
}

/// Input of [`build`].
#[derive(Debug, Clone, Copy)]
pub struct Req<'a> {
    pub mode: Mode,
    /// mbench's own pid (`std::process::id()`; a parameter so `build` stays pure).
    pub own_pid: u32,
    /// `<staging>\capture.csv`, from [`PreparedOut::csv`].
    pub csv: &'a Path,
    pub session: &'a SessionName,
}

/// Why [`build`] or [`command_line`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmdErr {
    /// pid 0, 4 (System) or mbench's own pid.
    PidRefused,
    /// `--seconds` outside `1..=MAX_SECONDS` (3600).
    SecondsOutOfRange,
    /// The CSV path is not an absolute `<dir>\capture.csv`.
    CsvPathRejected,
    /// SEC5-7: an argument (or argv[0]) is not printable ASCII without `"`.
    PathNotAscii,
}

impl CmdErr {
    pub fn code(&self) -> &'static str {
        match self {
            CmdErr::PidRefused => "PM_PID_REFUSED",
            CmdErr::SecondsOutOfRange => "PM_SECONDS_OUT_OF_RANGE",
            CmdErr::CsvPathRejected => "PM_CSV_PATH_REJECTED",
            CmdErr::PathNotAscii => "PM_PATH_NOT_ASCII",
        }
    }

    pub fn exit(&self) -> u8 {
        2
    }

    /// Plain English, no path.
    pub fn message(&self) -> String {
        match self {
            CmdErr::PidRefused => "lbench does not attach to process 0, the System process (4) or itself".into(),
            CmdErr::SecondsOutOfRange => format!("--seconds must be between 1 and {MAX_SECONDS}"),
            CmdErr::CsvPathRejected => "internal: the capture file path is not an absolute path inside the staging folder".into(),
            CmdErr::PathNotAscii => "PresentMon is only given plain ASCII paths: the PresentMon exe path or the out folder contains other characters (or a double quote). Move the exe, or pass --out with a folder whose path is plain ASCII.".into(),
        }
    }
}

/// SEC5-7: printable ASCII (`0x20..=0x7E`) without `"`.
pub fn ascii_ok(s: &OsStr) -> bool {
    s.to_str().is_some_and(|t| t.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b'"'))
}

fn csv_ok(p: &Path) -> bool {
    let Some(s) = p.to_str() else { return false };
    let b = s.as_bytes();
    let abs = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    abs && !s.contains('/') && p.file_name() == Some(OsStr::new(CSV_NAME)) && p.parent().is_some_and(|d| d.file_name().is_some())
}

/// §4.2 / §7: a capture target is never pid 0, the System process (4) or
/// mbench itself, and `--seconds` is `1..=MAX_SECONDS` (3600). Pure; [`build`] applies it
/// again, `pm capture` applies it before opening the target process.
pub fn validate_capture(pid: u32, seconds: u32, own_pid: u32) -> Result<(), CmdErr> {
    if pid == 0 || pid == SYSTEM_PID || pid == own_pid {
        return Err(CmdErr::PidRefused);
    }
    if !(1..=MAX_SECONDS).contains(&seconds) {
        return Err(CmdErr::SecondsOutOfRange);
    }
    Ok(())
}

/// Live overlay numbers: the one output flag besides [`FLAGS`]. It replaces
/// `--output_file <csv>`; it is emitted only by [`build_stdout`], and gate
/// S5-14 allows it in this file only.
pub const OUTPUT_STDOUT: &str = "--output_stdout";

/// Whether a capture may run in stdout mode (mbench writes `capture.csv`
/// itself from the recorder's stdout, so the overlay can read it live). Only
/// when BOTH hold: the recorder is the pinned exe (`exe_sha256_hex` equals
/// [`crate::pin::PM_SHA256`]; its stdout format was checked against file mode
/// for this exact build), and the target's image file name is printable ASCII
/// (2.6.1 writes the name to stdout in the ANSI code page, which the ingest
/// refuses for anything else). Any other case: file mode, exactly as before.
pub fn stdout_mode(exe_sha256_hex: &str, target_image: Option<&str>) -> bool {
    let pinned = exe_sha256_hex == crate::pin::hex(&crate::pin::PM_SHA256);
    let name = target_image.and_then(|p| p.rsplit(['\\', '/']).next()).filter(|n| !n.is_empty());
    pinned && name.is_some_and(|n| n.bytes().all(|b| (0x20..=0x7E).contains(&b)))
}

/// [`build`] in stdout mode: the same validated vector (the CSV path is still
/// checked: it is where mbench writes the file), with `--output_file <csv>`
/// replaced by [`OUTPUT_STDOUT`]. Nothing else differs.
pub fn build_stdout(req: &Req) -> Result<Vec<OsString>, CmdErr> {
    let mut v = build(req)?;
    match v.iter().position(|a| a == FLAGS[1]) {
        Some(i) if i + 1 < v.len() && v[i + 1] == req.csv.as_os_str() => {
            v.splice(i..i + 2, [OsString::from(OUTPUT_STDOUT)]);
            Ok(v)
        }
        _ => Err(CmdErr::CsvPathRejected),
    }
}

/// §4.2: the exact argument vector (without argv[0]).
pub fn build(req: &Req) -> Result<Vec<OsString>, CmdErr> {
    let (pid, seconds) = match req.mode {
        Mode::Capture { pid, seconds } => {
            validate_capture(pid, seconds, req.own_pid)?;
            (pid, seconds)
        }
        Mode::SelfTest => (req.own_pid, SELFTEST_SECONDS),
    };
    if !ascii_ok(req.csv.as_os_str()) {
        return Err(CmdErr::PathNotAscii);
    }
    if !csv_ok(req.csv) {
        return Err(CmdErr::CsvPathRejected);
    }
    let [f_pid, f_out, f_sess, f_ncs, f_qpc, f_ft, f_nti, f_wdt, f_timed, f_tat, f_tope] = FLAGS;
    let v: Vec<OsString> = vec![
        f_pid.into(),
        pid.to_string().into(),
        f_out.into(),
        req.csv.as_os_str().to_owned(),
        f_sess.into(),
        req.session.as_str().into(),
        f_ncs.into(),
        f_qpc.into(),
        f_ft.into(),
        f_nti.into(),
        f_wdt.into(),
        f_timed.into(),
        seconds.to_string().into(),
        f_tat.into(),
        f_tope.into(),
    ];
    if !v.iter().all(|a| ascii_ok(a)) {
        return Err(CmdErr::PathNotAscii);
    }
    Ok(v)
}

/// `lpCommandLine` for `CreateProcessW`: `"<argv0>" <args...>` with MSVCRT
/// quoting (an argument holding a space or tab, or an empty one, is quoted; the
/// backslashes before its closing quote are doubled). argv[0] is always quoted
/// and is parsed by the CRT up to the next `"`, so its backslashes stay as
/// they are; it must not end in `\`. Every element must pass [`ascii_ok`], so no
/// element holds `"`.
pub fn command_line(argv0: &Path, args: &[OsString]) -> Result<String, CmdErr> {
    let a0 = argv0.to_str().filter(|_| ascii_ok(argv0.as_os_str())).ok_or(CmdErr::PathNotAscii)?;
    if a0.is_empty() || a0.ends_with('\\') {
        return Err(CmdErr::PathNotAscii);
    }
    let mut s = format!("\"{a0}\"");
    for a in args {
        let t = a.to_str().filter(|_| ascii_ok(a)).ok_or(CmdErr::PathNotAscii)?;
        s.push(' ');
        if t.is_empty() || t.contains([' ', '\t']) {
            let trailing = t.len() - t.trim_end_matches('\\').len();
            s.push('"');
            s.push_str(t);
            s.push_str(&"\\".repeat(trailing));
            s.push('"');
        } else {
            s.push_str(t);
        }
    }
    Ok(s)
}

/// Which pm out dir a run uses (R4-1).
#[derive(Debug, Clone, Copy)]
pub enum OutChoice<'a> {
    /// `%LOCALAPPDATA%\mbench\pm\`, from the env struct; created if absent.
    Default,
    /// `--out DIR`: must already exist.
    Explicit(&'a Path),
}

/// A staging folder ready for PresentMon: protected, empty, inside a pm out
/// dir that passed `acl::check_pm_out_dir`, with `capture.csv` recorded as the
/// one child-written file.
pub struct PreparedOut {
    pub out_dir: PathBuf,
    pub staging: Staging,
    /// `<staging>\capture.csv`, checked with `guard::check_target`.
    pub csv: PathBuf,
}

impl std::fmt::Debug for PreparedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedOut").field("out_dir", &self.out_dir).field("csv", &self.csv).finish_non_exhaustive()
    }
}

/// Why [`prepare_out`] refused. Messages carry no path, SID or account.
#[derive(Debug, PartialEq, Eq)]
pub enum StageErr {
    /// `--out` does not exist or is not a plain folder, or `%LOCALAPPDATA%` is unknown.
    OutDirMissing,
    /// SEC5-7 on the out dir, before any staging folder is made.
    PathNotAscii,
    /// R4-1 rule 1 (default kind) or `ensure_out_dir`'s owner rule.
    OutDirNotOwned,
    /// R4-1 rules 1-3: `level` 0 = the out folder, N = N levels above it.
    OutDirWeakAcl { level: usize },
    /// Any other output refusal from `out` / `guard`.
    Out(OutErr),
}

impl StageErr {
    pub fn code(&self) -> &'static str {
        match self {
            StageErr::OutDirMissing => "PM_OUT_DIR_MISSING",
            StageErr::PathNotAscii => "PM_PATH_NOT_ASCII",
            StageErr::OutDirNotOwned => "PM_OUT_DIR_NOT_OWNED",
            StageErr::OutDirWeakAcl { .. } => "PM_OUT_DIR_WEAK_ACL",
            StageErr::Out(e) => e.pm_code().unwrap_or("PM_OUT_REFUSED"),
        }
    }

    pub fn exit(&self) -> u8 {
        match self {
            StageErr::OutDirMissing | StageErr::PathNotAscii => 2,
            _ => 3,
        }
    }

    pub fn message(&self) -> String {
        match self {
            StageErr::OutDirMissing => "the out folder does not exist or is not a plain folder (mbench creates only its default out folder)".into(),
            StageErr::PathNotAscii => CmdErr::PathNotAscii.message(),
            StageErr::OutDirNotOwned => "the out folder is not a plain folder owned by you; mbench does not change its permissions. Look at it, then delete it by hand so mbench can create it again.".into(),
            StageErr::OutDirWeakAcl { level } => {
                let at = if *level == 0 { "the out folder".to_string() } else { format!("the folder {level} levels above it") };
                format!("{at} can be renamed, deleted or re-permissioned by accounts other than you, SYSTEM and Administrators, so PresentMon's file could be swapped. Leave out --out to use the default folder under your local app data.")
            }
            StageErr::Out(e) => e.cleanup_sentence().unwrap_or_else(|| format!("output refused: {}", out_err_label(e))),
        }
    }
}

/// A path-free label for an `OutErr` (its Debug form can carry names).
fn out_err_label(e: &OutErr) -> &'static str {
    match e {
        OutErr::Guard(_) => "the out folder is a protected, package, junction or otherwise refused location",
        OutErr::StagingExists | OutErr::StagingLeftover(_) => "a staging folder is already present",
        OutErr::StagingTampered => "the staging folder changed while in use",
        OutErr::NotDefaultOutDir => "internal: not the default out folder",
        _ => "the staging folder could not be prepared",
    }
}

impl From<OutDirFail> for StageErr {
    fn from(f: OutDirFail) -> Self {
        match f {
            OutDirFail::NotOwned => StageErr::OutDirNotOwned,
            OutDirFail::WeakAcl { level, .. } => StageErr::OutDirWeakAcl { level },
        }
    }
}

impl From<OutErr> for StageErr {
    fn from(e: OutErr) -> Self {
        match e {
            OutErr::OutDirMissing => StageErr::OutDirMissing,
            OutErr::OutDirNotOwned => StageErr::OutDirNotOwned,
            e => StageErr::Out(e),
        }
    }
}

/// The default pm out dir: `%LOCALAPPDATA%\mbench\pm`.
pub fn default_out_dir(env: &HostEnv) -> Option<PathBuf> {
    env.local_appdata.as_ref().map(|la| mbench_detect::config::store_dir(la).join("pm"))
}

/// R4-1, in this order, before any spawn:
/// 1. resolve the pm out dir: the default via `out::ensure_out_dir` (creates at
///    most `mbench\pm`, protected), or an explicit `--out` via
///    `guard::check_target` plus an existence check (never created);
/// 2. SEC5-7 on the resolved dir (nothing is created for a non-ASCII `--out`);
/// 3. `acl::check_pm_out_dir` (rule 1 on the dir, rule 2 on every ancestor);
/// 4. only then `out::create_staging_protected`, `capture.csv` re-checked with
///    `guard::check_target` and recorded with `expect_external`.
///
/// A failure after step 4 discards the staging folder.
pub fn prepare_out(choice: OutChoice, roots: &[PathBuf], env: &HostEnv) -> Result<PreparedOut, StageErr> {
    let (dir, kind) = match choice {
        OutChoice::Default => {
            let d = default_out_dir(env).ok_or(StageErr::OutDirMissing)?;
            if !ascii_ok(d.as_os_str()) {
                return Err(StageErr::PathNotAscii);
            }
            (out::ensure_out_dir(&d, roots, env)?, OutDirKind::Default)
        }
        OutChoice::Explicit(p) => {
            let r = guard::check_target(p, roots).map_err(OutErr::from)?;
            let d = r.as_path().to_path_buf();
            if !mbench_detect::fsread::is_plain_dir(&d) {
                return Err(StageErr::OutDirMissing);
            }
            (d, OutDirKind::Explicit)
        }
    };
    if !ascii_ok(dir.as_os_str()) {
        return Err(StageErr::PathNotAscii);
    }
    acl::check_pm_out_dir(&dir, kind)?;
    let mut staging = out::create_staging_protected(&dir, roots)?;
    let csv = staging.staging_dir().join(CSV_NAME);
    let checked = guard::check_target(&csv, roots).map_err(OutErr::from).and_then(|_| staging.expect_external(CSV_NAME));
    match checked {
        Ok(()) if ascii_ok(csv.as_os_str()) => Ok(PreparedOut { out_dir: dir, staging, csv }),
        Ok(()) => {
            staging.discard();
            Err(StageErr::PathNotAscii)
        }
        Err(e) => {
            staging.discard();
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s() -> SessionName {
        SessionName::new_mbench(4321, 0x0badf00d)
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn golden_capture() {
        let csv = Path::new(r"C:\Users\x\AppData\Local\mbench\pm\.staging-abc\capture.csv");
        let v = build(&Req { mode: Mode::Capture { pid: 1234, seconds: 30 }, own_pid: 4321, csv, session: &s() }).unwrap();
        assert_eq!(
            v,
            os(&[
                "--process_id",
                "1234",
                "--output_file",
                r"C:\Users\x\AppData\Local\mbench\pm\.staging-abc\capture.csv",
                "--session_name",
                "mbench-4321-0badf00d",
                "--no_console_stats",
                "--qpc_time",
                "--track_frame_type",
                "--no_track_input",
                "--write_display_time",
                "--timed",
                "30",
                "--terminate_after_timed",
                "--terminate_on_proc_exit",
            ])
        );
    }

    #[test]
    fn golden_selftest() {
        let csv = Path::new(r"D:\pm out\.staging-1\capture.csv");
        let v = build(&Req { mode: Mode::SelfTest, own_pid: 77, csv, session: &SessionName::new_mbench(77, 1) }).unwrap();
        assert_eq!(
            v,
            os(&[
                "--process_id",
                "77",
                "--output_file",
                r"D:\pm out\.staging-1\capture.csv",
                "--session_name",
                "mbench-77-00000001",
                "--no_console_stats",
                "--qpc_time",
                "--track_frame_type",
                "--no_track_input",
                "--write_display_time",
                "--timed",
                "2",
                "--terminate_after_timed",
                "--terminate_on_proc_exit",
            ])
        );
    }

    /// Stdout mode: the file-mode vector with `--output_file <csv>` replaced by
    /// `--output_stdout`; the same refusals apply (the CSV path is still checked).
    #[test]
    fn golden_capture_stdout() {
        let csv = Path::new(r"C:\Users\x\AppData\Local\mbench\pm\.staging-abc\capture.csv");
        let v = build_stdout(&Req { mode: Mode::Capture { pid: 1234, seconds: 30 }, own_pid: 4321, csv, session: &s() }).unwrap();
        assert_eq!(
            v,
            os(&[
                "--process_id",
                "1234",
                "--output_stdout",
                "--session_name",
                "mbench-4321-0badf00d",
                "--no_console_stats",
                "--qpc_time",
                "--track_frame_type",
                "--no_track_input",
                "--write_display_time",
                "--timed",
                "30",
                "--terminate_after_timed",
                "--terminate_on_proc_exit",
            ])
        );
        let r = |pid, csv: &str| build_stdout(&Req { mode: Mode::Capture { pid, seconds: 3 }, own_pid: 9, csv: Path::new(csv), session: &s() });
        assert_eq!(r(9, r"C:\o\.staging-1\capture.csv"), Err(CmdErr::PidRefused));
        assert_eq!(r(10, r"C:\o\.staging-1\other.csv"), Err(CmdErr::CsvPathRejected));
        assert_eq!(r(10, "C:\\caf\u{e9}\\.staging-1\\capture.csv"), Err(CmdErr::PathNotAscii));
    }

    /// Stdout mode only for the pinned exe AND a printable-ASCII target name;
    /// every other case is file mode.
    #[test]
    fn stdout_mode_needs_the_pin_and_an_ascii_name() {
        let pin = crate::pin::hex(&crate::pin::PM_SHA256);
        let other = "0".repeat(64);
        assert!(stdout_mode(&pin, Some(r"C:\g\t\bin\larp.exe")));
        assert!(stdout_mode(&pin, Some("C:\\Spiele\\caf\u{e9}\\vodka.exe")), "only the file name counts");
        assert!(stdout_mode(&pin, Some(r"C:\g\My Game (x64).exe")));
        assert!(!stdout_mode(&other, Some(r"C:\g\t\bin\larp.exe")), "not the pinned recorder");
        assert!(!stdout_mode(&pin.to_uppercase(), Some(r"C:\g\larp.exe")), "the hash compares exactly");
        assert!(!stdout_mode(&pin, Some("C:\\g\\caf\u{e9}.exe")), "non-ASCII name");
        assert!(!stdout_mode(&pin, Some("C:\\g\\\u{30b2}\u{30fc}\u{30e0}.exe")), "non-ASCII name");
        assert!(!stdout_mode(&pin, Some("C:\\g\\a\tb.exe")), "control character");
        assert!(!stdout_mode(&pin, None), "image unknown");
        assert!(!stdout_mode(&pin, Some(r"C:\g\")), "no file name");
    }

    #[test]
    fn only_allowlisted_flags_and_own_session() {
        let csv = Path::new(r"C:\o\.staging-1\capture.csv");
        for mode in [Mode::SelfTest, Mode::Capture { pid: 5, seconds: 1 }, Mode::Capture { pid: u32::MAX, seconds: MAX_SECONDS }] {
            let v = build(&Req { mode, own_pid: 9, csv, session: &s() }).unwrap();
            let flags: Vec<&str> = v.iter().filter_map(|a| a.to_str()).filter(|a| a.starts_with("--")).collect();
            assert_eq!(flags, FLAGS.to_vec());
            assert_eq!(v.len(), 15);
            let i = v.iter().position(|a| a == "--session_name").unwrap();
            assert!(v[i + 1].to_str().unwrap().starts_with("mbench-"));
            assert!(v.iter().all(|a| ascii_ok(a)));
        }
    }

    #[test]
    fn refusals() {
        let csv = Path::new(r"C:\o\.staging-1\capture.csv");
        let r = |mode| build(&Req { mode, own_pid: 9, csv, session: &s() });
        for pid in [0, SYSTEM_PID, 9] {
            assert_eq!(r(Mode::Capture { pid, seconds: 3 }), Err(CmdErr::PidRefused), "{pid}");
        }
        for seconds in [0, MAX_SECONDS + 1, u32::MAX] {
            assert_eq!(r(Mode::Capture { pid: 10, seconds }), Err(CmdErr::SecondsOutOfRange), "{seconds}");
        }
        for bad in [r"capture.csv", r"C:\capture.csv", r"C:\o\other.csv", r"\\srv\s\x\capture.csv", r"C:/o/x/capture.csv", r"C:\o\x\"] {
            let e = build(&Req { mode: Mode::SelfTest, own_pid: 9, csv: Path::new(bad), session: &s() });
            assert_eq!(e, Err(CmdErr::CsvPathRejected), "{bad}");
        }
    }

    /// SEC5-7 golden refusals: a staging path with U+FF02 (fullwidth quote,
    /// best-fit maps to `"`) and one with `é`; also `"` and a control char.
    #[test]
    fn sec5_7_not_ascii() {
        for bad in ["C:\\o\u{FF02}x\\.staging-1\\capture.csv", "C:\\caf\u{e9}\\.staging-1\\capture.csv", "C:\\o\"x\\.staging-1\\capture.csv", "C:\\o\tx\\.staging-1\\capture.csv"] {
            let e = build(&Req { mode: Mode::SelfTest, own_pid: 9, csv: Path::new(bad), session: &s() }).unwrap_err();
            assert_eq!(e, CmdErr::PathNotAscii, "{bad:?}");
            assert_eq!((e.code(), e.exit()), ("PM_PATH_NOT_ASCII", 2));
            assert!(e.message().contains("--out"));
            assert_eq!(command_line(Path::new(bad), &[]), Err(CmdErr::PathNotAscii));
        }
        assert_eq!(command_line(Path::new(r"C:\pm\PresentMon.exe"), &os(&["a\u{e9}"])), Err(CmdErr::PathNotAscii));
        assert_eq!(command_line(Path::new(r"C:\pm\"), &[]), Err(CmdErr::PathNotAscii));
    }

    #[test]
    fn command_line_quoting() {
        let a0 = Path::new(r"C:\Program Files\pm\PresentMon-2.6.1-x64.exe");
        let line = command_line(a0, &os(&["--output_file", r"C:\a b\c\", "x", ""])).unwrap();
        assert_eq!(line, r#""C:\Program Files\pm\PresentMon-2.6.1-x64.exe" --output_file "C:\a b\c\\" x """#);
    }

    fn argv_of(line: &str) -> Vec<String> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        let w: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let mut n = 0i32;
        // SAFETY: NUL-terminated wide string; the returned block is freed below.
        let p = unsafe { CommandLineToArgvW(PCWSTR(w.as_ptr()), &mut n) };
        assert!(!p.is_null());
        // SAFETY: `p` points at `n` PWSTRs.
        let v = (0..n as usize).map(|i| unsafe { (*p.add(i)).to_string().unwrap() }).collect();
        // SAFETY: allocated by CommandLineToArgvW.
        unsafe { LocalFree(Some(HLOCAL(p as *mut _))) };
        v
    }

    /// §4.2: round trip through `CommandLineToArgvW` for paths with spaces
    /// and trailing backslashes; no element contains `"`.
    #[test]
    fn command_line_round_trip() {
        let a0 = Path::new(r"C:\Program Files\pm tools\PresentMon-2.6.1-x64.exe");
        for csv in [r"C:\Users\A B\AppData\Local\mbench\pm\.staging-1\capture.csv", r"C:\o\.staging-1\capture.csv"] {
            let args = build(&Req { mode: Mode::Capture { pid: 1234, seconds: 900 }, own_pid: 1, csv: Path::new(csv), session: &s() }).unwrap();
            let line = command_line(a0, &args).unwrap();
            let back = argv_of(&line);
            let mut want = vec![a0.to_str().unwrap().to_string()];
            want.extend(args.iter().map(|a| a.to_str().unwrap().to_string()));
            assert_eq!(back, want);
            assert!(back.iter().all(|a| !a.contains('"')));
        }
        let extra = [r"a b\", r"c\\ d\\", "", "x", r"e\f"];
        let args: Vec<OsString> = extra.iter().map(OsString::from).collect();
        let back = argv_of(&command_line(a0, &args).unwrap());
        assert_eq!(&back[1..], &extra[..]);
    }

    #[test]
    fn stage_err_mapping() {
        assert_eq!(StageErr::from(OutDirFail::NotOwned).code(), "PM_OUT_DIR_NOT_OWNED");
        let w = StageErr::from(OutDirFail::WeakAcl { level: 2, why: acl::AclFail::QueryFailed });
        assert_eq!((w.code(), w.exit()), ("PM_OUT_DIR_WEAK_ACL", 3));
        assert!(w.message().starts_with("the folder 2 levels above it"));
        assert!(StageErr::OutDirWeakAcl { level: 0 }.message().starts_with("the out folder"));
        assert!(w.message().contains("--out"));
        assert_eq!(StageErr::from(OutErr::OutDirNotOwned), StageErr::OutDirNotOwned);
        assert_eq!(StageErr::from(OutErr::OutDirMissing).exit(), 2);
        let l = StageErr::from(OutErr::StagingLeftover(".staging-x".into()));
        assert_eq!((l.code(), l.exit()), ("PM_STAGING_LEFTOVER", 3));
        assert!(l.message().contains(".staging-x"));
        let d = StageErr::from(OutErr::DestinationExists(r"C:\secret\name".into()));
        assert!(!d.message().contains("secret"));
    }
}
