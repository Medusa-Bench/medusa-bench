// SPDX-License-Identifier: GPL-3.0-or-later
//! §6 `mbench pm self-test` as amended by R4-1, SEC5-1a, SEC5-5 and SEC5-6:
//!
//! 1. permission state (injected: `perm::check()` in the CLI);
//! 2. `locate::verify` result (injected); a refusal ends the run (exit 2/3);
//! 3. `NEEDS_PERMISSION`: nothing is started, exit 6;
//! 4. `cmd::prepare_out(Default)` (pm out dir rule, protected staging), a free
//!    `lbench-<pid>-<nonce>` session name ([`etw::draw_free`]), the self-test
//!    vector, spawn and wait (budget `2 + 15` s), querying our session every
//!    100 ms while PresentMon runs;
//! 5. result mapping (§4.4); access-denied text although the token said
//!    permitted → `NEEDS_PERMISSION` + `PM_PERM_DISAGREE`;
//! 6. if `capture.csv` exists its first line (one leading UTF-8 BOM
//!    removed, R6-4a) must equal
//!    [`cmd::PM261_HEADER_MBENCH`] (`PM_CSV_HEADER_DRIFT`, exit 5); further
//!    non-empty lines flag `PM_SELFTEST_UNEXPECTED_ROWS` (no CSV parser here);
//! 7. our session must be gone; if not, it is stopped and `PM_SESSION_LEAKED`
//!    is flagged;
//! 8. the staging folder is always discarded (self-test never promotes).
//!
//! `OK` also needs at least one query that saw our session running
//! (`PM_SESSION_UNSEEN`, exit 7). Child output is private: only fixed
//! substrings are matched, nothing of it is printed.

use crate::cmd::{self, Mode, OutChoice, Req, CSV_NAME, PM261_HEADER_MBENCH, SELFTEST_SECONDS};
use crate::etw::{self, NonceSource, SessionName, SessionState};
use crate::locate::{PmRefuse, VerifiedExe};
use crate::perm::PermState;
use crate::spawn::{self, Outcome, SpawnErr};
use crate::stream::Sink;
use mbench_detect::fsread;
use mbench_detect::scan::HostEnv;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// PresentMon's text on a failed `StartTrace` for lack of permission (plan
/// §4.4: "failed to start trace session: access denied"; not observable on a
/// permitted account); matched as this fixed lowercase substring of stdout or
/// stderr, never a regex.
pub const ACCESS_DENIED: &str = "access denied";
/// Extra seconds over `--timed` before the job is terminated (§4.4).
pub const WAIT_SLACK_SECONDS: u32 = 15;
/// At most this much of the self-test CSV is read (it should hold a header only).
pub const CSV_READ_CAP: u64 = 1024 * 1024;
/// The success sentence (§6 step 8).
pub const OK_SENTENCE: &str = "PresentMon 2.6.1 verified (Intel signature), trace started and stopped";

/// Starts the exe and waits. The real one is [`RealRunner`]; tests count calls.
pub trait Runner {
    fn run(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut()) -> Result<Outcome, SpawnErr>;

    /// Stdout mode (`cmd::build_stdout` args): the child's stdout goes to
    /// `sink`, which writes `capture.csv`. The default is for stand-ins that
    /// write the file themselves: it ignores the sink and calls [`Runner::run`];
    /// its `Outcome::sink` is then `None`, which `pm capture` refuses in
    /// stdout mode.
    #[allow(clippy::too_many_arguments)]
    fn run_streaming(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut(), sink: Sink) -> Result<Outcome, SpawnErr> {
        let _ = sink;
        self.run(exe, args, staging, session, budget, poll)
    }

    /// SEC5-11 test hook: `pm capture` calls it after the target process was
    /// opened and before its exited-check right before the spawn. Absent from
    /// release builds (no `testkit` feature in the normal tree, SEC5-12).
    #[cfg(any(test, feature = "testkit"))]
    fn before_spawn(&mut self) {}
}

/// [`spawn::spawn`] then [`spawn::Child::wait`].
#[derive(Debug, Default)]
pub struct RealRunner;

impl Runner for RealRunner {
    fn run(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
        Ok(spawn::spawn(exe, args, staging, Some(session))?.wait(budget, poll))
    }

    fn run_streaming(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut(), sink: Sink) -> Result<Outcome, SpawnErr> {
        Ok(spawn::spawn_streaming(exe, args, staging, Some(session), sink)?.wait(budget, poll))
    }
}

/// What step 6 found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsvFinding {
    /// PresentMon did not run to completion.
    NotChecked,
    /// No `capture.csv` (not a failure: 2.6.1 may write none without frames).
    Absent,
    /// Header equal to [`PM261_HEADER_MBENCH`]; `rows` further non-empty lines.
    HeaderOk { rows: u64 },
    HeaderDrift,
    /// Present but unreadable as a plain file.
    Unreadable,
}

/// The self-test result. Carries no path, no child output, no account.
#[derive(Debug, Clone)]
pub struct Report {
    pub perm: PermState,
    /// `OK`, `NEEDS_PERMISSION`, `PM_FAILED`, `PM_TIMEOUT` or a refusal code.
    pub state: &'static str,
    pub exit: u8,
    pub flags: Vec<&'static str>,
    pub message: String,
    /// `(version, sha256 hex, signer O)` when the exe verified.
    pub verified: Option<(&'static str, String, String)>,
    pub pm_exit_code: Option<u32>,
    pub session_seen: bool,
    pub csv: CsvFinding,
    /// `Some(true)` if the staging folder was removed again.
    pub staging_removed: Option<bool>,
    /// `pm capture` only: `capture.csv` was moved into the pm out dir.
    pub kept_csv: bool,
}

/// Inputs fixed by the caller.
pub struct Input<'a> {
    pub perm: PermState,
    pub exe: Result<VerifiedExe, PmRefuse>,
    pub host: &'a HostEnv,
    pub roots: &'a [PathBuf],
    pub own_pid: u32,
}

impl Report {
    /// R6-4b: a PresentMon child ran (the step-7 condition).
    pub fn pm_ran(&self) -> bool {
        self.session_seen || self.pm_exit_code.is_some() || self.state == "PM_TIMEOUT"
    }
}

pub(crate) fn report(perm: PermState, state: &'static str, exit: u8, message: String) -> Report {
    Report { perm, state, exit, flags: Vec::new(), message, verified: None, pm_exit_code: None, session_seen: false, csv: CsvFinding::NotChecked, staging_removed: None, kept_csv: false }
}

/// Step 6 on `<staging>\capture.csv` (deny-write, no reparse, bounded read).
pub(crate) fn check_csv(csv: &Path) -> CsvFinding {
    if !csv.exists() {
        return CsvFinding::Absent;
    }
    let Ok(f) = fsread::open_read_deny_write(csv) else { return CsvFinding::Unreadable };
    let mut bytes = Vec::new();
    if f.take(CSV_READ_CAP).read_to_end(&mut bytes).is_err() {
        return CsvFinding::Unreadable;
    }
    let mut lines = bytes.split(|&b| b == b'\n');
    let first = lines.next().unwrap_or_default();
    // R6-4a: exactly one leading UTF-8 BOM, as the `csv.rs` first-line rule.
    let first = first.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(first);
    let first = first.strip_suffix(b"\r").unwrap_or(first);
    if first != PM261_HEADER_MBENCH.as_bytes() {
        return CsvFinding::HeaderDrift;
    }
    let rows = lines.filter(|l| l.iter().any(|b| !b.is_ascii_whitespace())).count() as u64;
    CsvFinding::HeaderOk { rows }
}

/// §6, steps 1-8.
pub fn run(input: Input, nonce: &mut dyn NonceSource, runner: &mut dyn Runner) -> Report {
    let perm = input.perm;
    let exe = match input.exe {
        Ok(e) => e,
        Err(e) => return report(perm, e.code(), e.exit(), e.message()),
    };
    let verified = Some((exe.version(), exe.sha256_hex(), exe.signer_o().to_string()));
    if !perm.permitted() {
        let mut r = report(perm, perm.code(), 6, perm.message().unwrap_or_default().to_string());
        r.verified = verified;
        return r;
    }
    let prep = match cmd::prepare_out(OutChoice::Default, input.roots, input.host) {
        Ok(p) => p,
        Err(e) => {
            let mut r = report(perm, e.code(), e.exit(), e.message());
            r.verified = verified;
            return r;
        }
    };
    let finish = |mut r: Report, prep: cmd::PreparedOut| -> Report {
        r.staging_removed = Some(prep.staging.discard());
        r.verified = verified.clone();
        r
    };
    let session = match etw::draw_free(input.own_pid, nonce, &etw::query) {
        Ok(s) => s,
        Err(e) => return finish(report(perm, e.code(), 7, "no free mbench ETW session name could be drawn".into()), prep),
    };
    let args = match cmd::build(&Req { mode: Mode::SelfTest, own_pid: input.own_pid, csv: &prep.csv, session: &session }) {
        Ok(a) => a,
        Err(e) => return finish(report(perm, e.code(), e.exit(), e.message()), prep),
    };
    let staging_dir = prep.staging.staging_dir().to_path_buf();
    let mut seen = false;
    let budget = Duration::from_secs(u64::from(SELFTEST_SECONDS + WAIT_SLACK_SECONDS));
    let res = runner.run(&exe, &args, &staging_dir, &session, budget, &mut || {
        if !seen && etw::query(&session) == SessionState::Running {
            seen = true;
        }
    });
    let mut r = match res {
        Err(e) => report(perm, e.code(), e.exit(), e.message()),
        Ok(o) => {
            let mut r = map_outcome(perm, &o);
            r.pm_exit_code = o.exit_code;
            if o.timed_out() {
                // §4.4: our own session only (absent before PresentMon started).
                etw::stop(&session);
            }
            r
        }
    };
    r.session_seen = seen;
    if r.state == "OK" && !seen {
        r.state = "PM_FAILED";
        r.exit = 7;
        r.flags.push("PM_SESSION_UNSEEN");
        r.message = "PresentMon exited normally, but its trace session was never seen running.".into();
    }
    if r.state == "OK" {
        if let Err(e) = prep.staging.seal_check() {
            r.state = e.pm_code().unwrap_or("PM_STAGING_UNEXPECTED");
            r.exit = 3;
            r.message = "the staging folder held files other than PresentMon's capture file; they were left in place for you to look at".into();
        } else {
            r.csv = check_csv(&prep.staging.staging_dir().join(CSV_NAME));
            match r.csv {
                CsvFinding::HeaderDrift | CsvFinding::Unreadable => {
                    r.state = "PM_CSV_HEADER_DRIFT";
                    r.exit = 5;
                    r.message = "PresentMon's CSV header differs from the pinned 2.6.1 header".into();
                }
                CsvFinding::HeaderOk { rows } if rows > 0 => r.flags.push("PM_SELFTEST_UNEXPECTED_ROWS"),
                _ => {}
            }
        }
    }
    // Step 7: our session must be gone.
    // Only after a child ran under this name, which was absent before it started.
    if (seen || r.pm_exit_code.is_some() || r.state == "PM_TIMEOUT") && etw::query(&session) == SessionState::Running {
        etw::stop(&session);
        r.flags.push("PM_SESSION_LEAKED");
    }
    finish(r, prep)
}

/// §4.4 table for a finished (or overrun) child.
pub(crate) fn map_outcome(perm: PermState, o: &Outcome) -> Report {
    if o.timed_out() {
        return report(perm, "PM_TIMEOUT", 7, "PresentMon did not finish in time; it was stopped together with its trace session".into());
    }
    if o.stdout.contains_lower(ACCESS_DENIED) || o.stderr.contains_lower(ACCESS_DENIED) {
        let mut r = report(perm, "NEEDS_PERMISSION", 6, crate::perm::NEEDS_PERMISSION_MESSAGE.into());
        if perm.permitted() {
            r.flags.push("PM_PERM_DISAGREE");
        }
        return r;
    }
    match o.exit_code {
        Some(0) => report(perm, "OK", 0, OK_SENTENCE.into()),
        Some(c) => report(perm, "PM_FAILED", 7, format!("PresentMon exited with code {c}")),
        None => report(perm, "PM_FAILED", 7, "PresentMon's exit code could not be read".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::etw::OsNonce;
    use mbench_testkit::{fake_presentmon, protected_local_temp, FakePmMode};

    struct Counting<R: Runner>(R, usize);
    impl<R: Runner> Runner for Counting<R> {
        fn run(&mut self, exe: &VerifiedExe, args: &[OsString], staging: &Path, session: &SessionName, budget: Duration, poll: &mut dyn FnMut()) -> Result<Outcome, SpawnErr> {
            self.1 += 1;
            self.0.run(exe, args, staging, session, budget, poll)
        }
    }

    fn host(local: &Path) -> HostEnv {
        HostEnv { local_appdata: Some(local.to_path_buf()), ..mbench_detect::sys::host_env() }
    }

    fn fake(dir: &Path, mode: FakePmMode) -> VerifiedExe {
        VerifiedExe::for_test(&fake_presentmon(dir, mode, None), None).unwrap()
    }

    /// S5-11: no permission → exit 6, the message, and no process started.
    #[test]
    fn s5_11_needs_permission_starts_nothing() {
        let t = protected_local_temp();
        let la = mbench_testkit::mkdir(t.path(), "la");
        let h = host(&la);
        let mut runner = Counting(RealRunner, 0);
        let r = run(Input { perm: PermState::NeedsPermission, exe: Ok(fake(t.path(), FakePmMode::Normal)), host: &h, roots: &[], own_pid: std::process::id() }, &mut OsNonce, &mut runner);
        assert_eq!((r.state, r.exit, runner.1), ("NEEDS_PERMISSION", 6, 0));
        assert_eq!(r.message, crate::perm::NEEDS_PERMISSION_MESSAGE);
        assert!(!la.join("mbench").exists(), "nothing created before the permission gate");
    }

    /// S5-11: PresentMon's access-denied text although the token said
    /// permitted → NEEDS_PERMISSION + PM_PERM_DISAGREE, exit 6; staging gone.
    #[test]
    fn s5_11_access_denied_disagree() {
        let t = protected_local_temp();
        let la = mbench_testkit::mkdir(t.path(), "la");
        let h = host(&la);
        let mut runner = Counting(RealRunner, 0);
        let r = run(Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(fake(t.path(), FakePmMode::AccessDenied)), host: &h, roots: &[], own_pid: std::process::id() }, &mut OsNonce, &mut runner);
        assert_eq!((r.state, r.exit, runner.1), ("NEEDS_PERMISSION", 6, 1));
        assert!(r.flags.contains(&"PM_PERM_DISAGREE"));
        assert_eq!(r.staging_removed, Some(true));
        assert_eq!(std::fs::read_dir(la.join("mbench").join("pm")).unwrap().count(), 0, "no staging left");
    }

    /// SEC5-5: a fake that exits 0 without a session is not OK.
    #[test]
    fn session_unseen_is_failure() {
        let t = protected_local_temp();
        let la = mbench_testkit::mkdir(t.path(), "la");
        let h = host(&la);
        let r = run(Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(fake(t.path(), FakePmMode::Normal)), host: &h, roots: &[], own_pid: std::process::id() }, &mut OsNonce, &mut RealRunner);
        assert_eq!((r.state, r.exit), ("PM_FAILED", 7));
        assert!(r.flags.contains(&"PM_SESSION_UNSEEN"));
        assert_eq!(r.staging_removed, Some(true));
    }

    /// R4-A6: a planted `.staging-x` in the pm out dir stand-in refuses the
    /// run before any spawn (`PM_STAGING_LEFTOVER`).
    #[test]
    fn planted_staging_leftover_refuses() {
        let t = protected_local_temp();
        let la = mbench_testkit::mkdir(t.path(), "la");
        let h = host(&la);
        mbench_detect::out::ensure_out_dir(&la.join("mbench").join("pm"), &[], &h).unwrap();
        mbench_testkit::mkdir(&la, r"mbench\pm\.staging-x");
        let mut runner = Counting(RealRunner, 0);
        let r = run(Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(fake(t.path(), FakePmMode::Normal)), host: &h, roots: &[], own_pid: std::process::id() }, &mut OsNonce, &mut runner);
        assert_eq!((r.state, r.exit, runner.1), ("PM_STAGING_LEFTOVER", 3, 0));
    }

    /// R4-A2 / R4-A3 at the self-test level: a weak pre-existing `lbench\pm`
    /// (AU add-subdirectory; AU delete) or a weak `mbench` parent (AU
    /// delete-child) → exit 3 `PM_OUT_DIR_WEAK_ACL`, spawn counter 0, no
    /// `.staging-*` created.
    #[test]
    fn r4_a2_a3_weak_out_dir_self_test() {
        use mbench_testkit::AuRight;
        for (folder, right) in [("mbench\\pm", AuRight::AddSubdirectory), ("mbench\\pm", AuRight::Delete), ("mbench", AuRight::DeleteChild)] {
            let t = protected_local_temp();
            let la = mbench_testkit::mkdir(t.path(), "la");
            let pm = mbench_testkit::mkdir_user_owned(&la, "mbench\\pm");
            mbench_testkit::grant_authenticated_users(&la.join(folder), right);
            let h = host(&la);
            let mut runner = Counting(RealRunner, 0);
            let r = run(Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(fake(t.path(), FakePmMode::Normal)), host: &h, roots: &[], own_pid: std::process::id() }, &mut OsNonce, &mut runner);
            assert_eq!((r.state, r.exit, runner.1), ("PM_OUT_DIR_WEAK_ACL", 3, 0), "{folder} {right:?}");
            assert!(!r.pm_ran(), "{folder} {right:?}");
            assert_eq!(std::fs::read_dir(&pm).unwrap().count(), 0, "{folder} {right:?}: staging created");
        }
    }

    struct Seq(Vec<u32>);
    impl NonceSource for Seq {
        fn next_nonce(&mut self) -> u32 {
            self.0.remove(0)
        }
    }

    /// SEC5-5 (real ETW, no elevation; skipped if this account may not start
    /// sessions): a session already holding the first-drawn name is left
    /// running, a different name is used, the fake holds a real session under
    /// it (seen by the 100 ms query), and afterwards no session of ours remains.
    #[test]
    fn sec5_5_busy_name_untouched_and_session_seen() {
        let pid = std::process::id();
        let first = SessionName::new_mbench(pid, 0x5ec5_0001);
        let pre = match mbench_testkit::EtwSession::start(first.as_str()) {
            Ok(s) => s,
            Err(5) => {
                eprintln!("skipped: starting an ETW session was denied");
                return;
            }
            Err(e) => panic!("EtwSession::start: Windows error {e}"),
        };
        let t = protected_local_temp();
        let la = mbench_testkit::mkdir(t.path(), "la");
        let h = host(&la);
        let mut nonces = Seq(vec![0x5ec5_0001, 0x5ec5_0002]);
        let csv = format!("{PM261_HEADER_MBENCH}\r\n");
        let exe = VerifiedExe::for_test(&fake_presentmon(t.path(), FakePmMode::Session, Some(csv.as_bytes())), None).unwrap();
        let r = run(Input { perm: PermState::PermittedPerfLogUsers, exe: Ok(exe), host: &h, roots: &[], own_pid: pid }, &mut nonces, &mut RealRunner);
        assert_eq!(mbench_testkit::EtwSession::query(first.as_str()), 0, "pre-existing session still running");
        assert!(r.session_seen, "{r:?}");
        assert_eq!((r.state, r.exit), ("OK", 0), "{r:?}");
        assert_eq!(r.csv, CsvFinding::HeaderOk { rows: 0 }, "pinned header");
        assert!(!r.flags.contains(&"PM_SESSION_LEAKED"));
        assert_eq!(etw::query(&SessionName::new_mbench(pid, 0x5ec5_0002)), SessionState::Absent);
        assert_eq!(r.staging_removed, Some(true));
        assert_eq!(pre.stop(), 0);
    }

    #[test]
    fn csv_check() {
        let t = protected_local_temp();
        let p = mbench_testkit::put(t.path(), "capture.csv", format!("{PM261_HEADER_MBENCH}\r\n"));
        assert_eq!(check_csv(&p), CsvFinding::HeaderOk { rows: 0 });
        mbench_testkit::put(t.path(), "capture.csv", format!("{PM261_HEADER_MBENCH}\nx,1\n\n"));
        assert_eq!(check_csv(&p), CsvFinding::HeaderOk { rows: 1 });
        mbench_testkit::put(t.path(), "capture.csv", "Application,ProcessID\n");
        assert_eq!(check_csv(&p), CsvFinding::HeaderDrift);
        assert_eq!(check_csv(&t.path().join("none.csv")), CsvFinding::Absent);
        // R6-A6: one leading BOM is not a difference; two are.
        mbench_testkit::put(t.path(), "capture.csv", format!("\u{FEFF}{PM261_HEADER_MBENCH}\r\n"));
        assert_eq!(check_csv(&p), CsvFinding::HeaderOk { rows: 0 });
        mbench_testkit::put(t.path(), "capture.csv", format!("\u{FEFF}{PM261_HEADER_MBENCH}\r\nx,1\r\n"));
        assert_eq!(check_csv(&p), CsvFinding::HeaderOk { rows: 1 });
        mbench_testkit::put(t.path(), "capture.csv", format!("\u{FEFF}\u{FEFF}{PM261_HEADER_MBENCH}\r\n"));
        assert_eq!(check_csv(&p), CsvFinding::HeaderDrift);
    }

    /// R6-A6: `pm_ran` is "a PresentMon child ran".
    #[test]
    fn r6_a6_pm_ran() {
        let mut r = report(PermState::PermittedPerfLogUsers, "PM_SPAWN_FAILED", 7, String::new());
        r.verified = Some(("2.6.1", "0".repeat(64), "Intel Corporation".into()));
        assert!(!r.pm_ran(), "a refusal with verified set");
        let mut x = r.clone();
        x.pm_exit_code = Some(0);
        assert!(x.pm_ran());
        let mut x = r.clone();
        x.state = "PM_TIMEOUT";
        assert!(x.pm_ran());
        let mut x = r.clone();
        x.session_seen = true;
        assert!(x.pm_ran());
    }
}
