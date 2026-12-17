// SPDX-License-Identifier: GPL-3.0-or-later
//! S5b helper executables (crate `mbench-testkit-helpers`): locating them,
//! the sleeping helper, the fake PresentMon runner and (R5-3) the frame
//! presenting helper.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

/// The helper executables, by file stem.
pub const HELPERS: &[&str] = &["spawn-probe", "mbench-sleeper", "fake-presentmon", "present-probe", "fake-sweep-tool"];

/// The fake runner's default CSV (a header line only, like a self-test that
/// saw no frame). Tests that need PresentMon 2.6.1's exact header or data
/// rows pass their own bytes to [`fake_presentmon`].
pub const FAKE_PM_DEFAULT_CSV: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime\n";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// Path of a built helper (`name` from [`HELPERS`]). The first call in a
/// process builds `mbench-testkit-helpers` (`--locked --offline`) into its own
/// target dir, `target\testkit-helpers`, the way the A#12 canary is built.
pub fn helper_exe(name: &str) -> PathBuf {
    assert!(HELPERS.contains(&name), "unknown helper {name}");
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let target = workspace().join("target").join("testkit-helpers");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let st = Command::new(cargo)
            .current_dir(workspace())
            .args(["build", "--locked", "--offline", "-q", "-p", "mbench-testkit-helpers", "--bins", "--target-dir"])
            .arg(&target)
            .status()
            .expect("cargo build mbench-testkit-helpers");
        assert!(st.success(), "building mbench-testkit-helpers failed");
        target.join("debug")
    });
    let p = dir.join(format!("{name}.exe"));
    assert!(p.is_file(), "{} missing", p.display());
    p
}

/// A running sleeping helper (no window, no frames). Killed and reaped on drop.
pub struct Sleeper(Child);

impl Sleeper {
    /// Start it sleeping for `secs` seconds (the helper caps this at 3600).
    pub fn start(secs: u64) -> Sleeper {
        let c = Command::new(helper_exe("mbench-sleeper"))
            .arg(secs.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleeper");
        Sleeper(c)
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// Kill it now and wait for it to exit (idempotent).
    pub fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }

    /// True while the process has not exited.
    pub fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        self.kill();
    }
}

/// R5-3 frame source: a running `present-probe` (one small window shown
/// without activation, a flip-model D3D11 swap chain, `Present(1, 0)` in a
/// loop). The only frame-presenting `pm capture` target a test may use; it is
/// started by the test itself. Killed and reaped on drop.
pub struct Presenter(Child);

impl Presenter {
    /// Start it presenting for `secs` seconds (the helper caps this at 120).
    pub fn start(secs: u64) -> Presenter {
        let c = Command::new(helper_exe("present-probe"))
            .arg(secs.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn present-probe");
        Presenter(c)
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// True while the process has not exited.
    pub fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    /// Kill it now and wait for it to exit (idempotent).
    pub fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Behaviour of the fake PresentMon runner (see `fake-presentmon.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakePmMode {
    /// Sleep `--timed` (cap 30 s), write the CSV, exit 0.
    Normal,
    /// Never exits (S5-12 timeout).
    NeverExits,
    /// PresentMon's access-denied text on stderr, exit 1, no CSV.
    AccessDenied,
    /// As `Normal`, plus `extra.bin` beside the CSV (`PM_STAGING_UNEXPECTED`).
    Extra,
    /// Write the CSV, then exit 3 (nothing may reach the out dir).
    CsvThenFail,
    /// Hold a real ETW session named `--session_name` for `--timed`.
    Session,
}

impl FakePmMode {
    fn word(self) -> &'static str {
        match self {
            FakePmMode::Normal => "normal",
            FakePmMode::NeverExits => "never-exits",
            FakePmMode::AccessDenied => "access-denied",
            FakePmMode::Extra => "extra",
            FakePmMode::CsvThenFail => "csv-then-fail",
            FakePmMode::Session => "session",
        }
    }
}

/// Copy the fake runner into `dir` as `fake-presentmon.exe` with its sidecar
/// files (`.mode`, and `.csv` when `csv` is given; else the runner writes
/// [`FAKE_PM_DEFAULT_CSV`]). Returns the exe path. `dir` must be a test dir.
pub fn fake_presentmon(dir: &Path, mode: FakePmMode, csv: Option<&[u8]>) -> PathBuf {
    let exe = dir.join("fake-presentmon.exe");
    std::fs::copy(helper_exe("fake-presentmon"), &exe).expect("copy fake-presentmon");
    std::fs::write(exe.with_extension("mode"), mode.word()).expect("write mode");
    if let Some(c) = csv {
        std::fs::write(exe.with_extension("csv"), c).expect("write csv");
    }
    exe
}
