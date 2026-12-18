// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher's host and profile context. Every path, state folder, runs
//! folder, repo root and tool exe the launcher reads or writes comes from
//! here. Production fills it from the same OS calls as before (`host_env`,
//! `state_dir`, `load_or_default`, `repo_root`, the runner found by
//! `args::mbench_exe_for` from the same app root: `app\mbench.exe`, the exe
//! beside the launcher in a flat folder, or a checkout's build; never a parent folder);
//! tests build it from `mbench_testkit::FakeProfile`, so a launcher test never
//! reads the real profile, config, runs folder, repo root or dev paths.

use mbench_detect::config::{self, Config};
use mbench_detect::scan::HostEnv;
use std::path::{Path, PathBuf};

/// Everything the launcher needs to know about the machine it runs on.
#[derive(Debug, Clone)]
pub struct Host {
    /// Injected host folders (detection, setup status, tool error tail).
    pub env: HostEnv,
    /// The tool state folder (`%LOCALAPPDATA%\mbench`; prefs, window place,
    /// default runtime, stop request, timeline log).
    pub state_dir: Option<PathBuf>,
    /// The loaded setup file (per-user defaults when it is absent or bad).
    pub config: Config,
    /// The app/checkout root holding `packs\` and `tools\run-test.ps1`.
    pub repo_root: PathBuf,
    /// The `mbench.exe` this launcher starts (and its helper beside it):
    /// `app\mbench.exe` in the release, else the file beside the launcher.
    pub mbench_exe: Option<PathBuf>,
}

impl Host {
    /// The real machine, from the same calls the launcher always made.
    pub fn production() -> Host {
        let env = mbench_detect::sys::host_env();
        let state_dir = mbench_detect::out::state_dir();
        let config = mbench_detect::config::load_or_default();
        let repo_root = mbench_sweep::paths::repo_root();
        let mbench_exe = crate::args::mbench_exe_for();
        Host { env, state_dir, config, repo_root, mbench_exe }
    }

    /// A host rooted at an injected environment (tests use a `FakeProfile`).
    /// Config and state come from the injected `%LOCALAPPDATA%`, never the
    /// real one; the caller passes the fake app root and tool exe.
    pub fn from_env(env: HostEnv, repo_root: PathBuf, mbench_exe: Option<PathBuf>) -> Host {
        let state_dir = env.local_appdata.as_deref().map(config::store_dir);
        let config = config_for(&env);
        Host { env, state_dir, config, repo_root, mbench_exe }
    }

    /// Re-read the setup file from this host's injected `%LOCALAPPDATA%` (the
    /// launcher calls this when the setup status is refreshed, so a copy the
    /// wizard just made is used without a restart; tests stay on their fake
    /// profile).
    pub fn reload_config(&mut self) {
        self.config = config_for(&self.env);
    }

    /// The configured benchmark copy (or per-user default).
    pub fn bench_root(&self) -> &Path {
        &self.config.bench_root
    }

    /// The configured runs folder (or per-user default).
    pub fn runs_root(&self) -> &Path {
        &self.config.runs_root
    }
}

/// The setup file of an injected environment (per-user defaults when absent
/// or refused; the same rule as `config::load_or_default` for the real one).
fn config_for(env: &HostEnv) -> Config {
    match env.local_appdata.as_deref() {
        Some(la) => config::load_from(Some(la), &mut mbench_detect::sys::drive_is_fixed).unwrap_or_else(|_| config::defaults_for(la)),
        None => Config::default(),
    }
}
