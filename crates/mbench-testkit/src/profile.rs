// SPDX-License-Identifier: GPL-3.0-or-later
//! "Not the dev PC" profile fixture: a temp profile root that holds fake user
//! folders and nothing under the developer checkout. Every path helper points
//! only inside that root, and `host_env()` returns fixed drives that cannot
//! scan the real machine's `\Games` folders.

use mbench_detect::config::{self, Config};
use mbench_detect::scan::HostEnv;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// The synthetic copy id written into every marked benchmark copy the fixture
/// makes (32 lower-case hex digits, the shape `config::read_marker` accepts).
pub const BENCH_COPY_ID: &str = "0123456789abcdef0123456789abcdef";

/// A temp profile with `LocalAppData`, `RoamingAppData`, `UserProfile`,
/// `Desktop`, `Documents`, `Downloads` and `Temp` subfolders.
pub struct FakeProfile {
    root: TempDir,
}

impl FakeProfile {
    /// A fresh profile whose temp folder starts with `mbench-profile-`.
    pub fn new() -> FakeProfile {
        Self::with_prefix("mbench-profile-")
    }

    /// A fresh profile whose temp folder starts with `prefix` (tests use this
    /// for space, non-ASCII and apostrophe profile roots).
    pub fn with_prefix(prefix: &str) -> FakeProfile {
        let root = tempfile::Builder::new().prefix(prefix).tempdir().expect("profile tempdir");
        for d in ["LocalAppData", "RoamingAppData", "UserProfile", "Desktop", "Documents", "Downloads", "Temp"] {
            fs::create_dir_all(root.path().join(d)).expect("profile folder");
        }
        FakeProfile { root }
    }

    /// The profile root.
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// `<root>\LocalAppData`.
    pub fn local_appdata(&self) -> PathBuf {
        self.root.path().join("LocalAppData")
    }

    /// `<root>\UserProfile`.
    pub fn user_profile(&self) -> PathBuf {
        self.root.path().join("UserProfile")
    }

    /// `<root>\Temp`.
    pub fn temp_dir(&self) -> PathBuf {
        self.root.path().join("Temp")
    }

    /// The injected host locations: only the fake profile folders and no fixed
    /// drives (so the real `C:\Games` and other drives are never scanned).
    pub fn host_env(&self) -> HostEnv {
        let r = self.root.path();
        HostEnv {
            local_appdata: Some(r.join("LocalAppData")),
            appdata: Some(r.join("RoamingAppData")),
            user_profile: Some(r.join("UserProfile")),
            desktop: Some(r.join("Desktop")),
            documents: Some(r.join("Documents")),
            downloads: Some(r.join("Downloads")),
            fixed_drives: Vec::new(),
            ..Default::default()
        }
    }

    /// The store folder under the fake `%LOCALAPPDATA%` (`config::store_dir`).
    pub fn store_dir(&self) -> PathBuf {
        config::store_dir(&self.local_appdata())
    }

    /// `<store>\config.toml`.
    pub fn config_path(&self) -> PathBuf {
        config::config_path(&self.local_appdata())
    }

    /// The default runs folder under the fake store (`config::defaults_for`).
    pub fn runs_root(&self) -> PathBuf {
        config::defaults_for(&self.local_appdata()).runs_root
    }

    /// Create the default benchmark copy (`<store>\bench-copy`) as a minimal
    /// marked larp package: `game-dir.txt`, `data\1\saves`, `data\1\settings.ini`,
    /// `bin\larp.exe` stub and the marker `config::read_marker` expects.
    pub fn make_bench_copy(&self) -> PathBuf {
        let copy = config::defaults_for(&self.local_appdata()).bench_root;
        for d in ["bin", "data/1/saves"] {
            fs::create_dir_all(copy.join(d)).expect("bench copy folder");
        }
        fs::write(copy.join("game-dir.txt"), "data/1\n").expect("game-dir.txt");
        fs::write(copy.join("data/1/settings.ini"), "[Graphics]\r\n").expect("settings.ini");
        fs::write(copy.join("bin").join("larp.exe"), b"MZ").expect("larp.exe stub");
        let marker = format!(
            r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{BENCH_COPY_ID}","created":1,"files":0}}"#
        );
        fs::write(copy.join(config::MARKER_NAME), marker).expect("bench copy marker");
        copy
    }

    /// Write `c` with `config::render` at [`Self::config_path`]; returns the path.
    pub fn write_config(&self, c: &Config) -> PathBuf {
        let p = self.config_path();
        fs::create_dir_all(p.parent().expect("config parent")).expect("store folder");
        fs::write(&p, config::render(c)).expect("config.toml");
        p
    }

    /// Assert that `p` is inside this fake profile root and not under the
    /// developer checkout.
    pub fn assert_under(&self, p: &Path) {
        assert!(leads_to(p, self.root()), "{} is not under the fake profile {}", p.display(), self.root().display());
        let dev = Path::new(concat!("C:\\Games\\", "Larp"));
        assert!(!leads_to(p, dev), "{} is under the developer checkout", p.display());
    }
}

/// True when `p` equals `root` or lies below it (component-wise, case-insensitive).
fn leads_to(p: &Path, root: &Path) -> bool {
    let norm = |x: &Path| x.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    let (p, r) = (norm(p), norm(root));
    p == r || p.starts_with(&format!("{r}\\"))
}

impl Default for FakeProfile {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_env_points_only_at_the_fake_folders_and_copies_are_ready() {
        let fake = FakeProfile::new();
        let root = fake.root().to_path_buf();
        let env = fake.host_env();
        for p in [&env.local_appdata, &env.appdata, &env.user_profile, &env.desktop, &env.documents, &env.downloads] {
            let p = p.as_ref().expect("folder");
            fake.assert_under(p);
            assert!(p.is_dir(), "{}", p.display());
        }
        assert!(env.fixed_drives.is_empty(), "no real drive is scanned");
        assert_eq!(fake.store_dir(), root.join("LocalAppData").join("mbench"));
        assert_eq!(fake.config_path(), fake.store_dir().join("config.toml"));
        assert_eq!(fake.runs_root(), fake.store_dir().join("runs"));
        assert_eq!(fake.temp_dir(), root.join("Temp"));
        let copy = fake.make_bench_copy();
        fake.assert_under(&copy);
        assert!(mbench_detect::config::is_ready_copy(&copy));
        assert_eq!(mbench_detect::config::read_marker(&copy).as_deref(), Some(BENCH_COPY_ID));
        assert!(copy.join("game-dir.txt").is_file() && copy.join("data/1/settings.ini").is_file());
        let cfg = Config { play_install: None, bench_root: copy.clone(), runs_root: fake.runs_root(), presentmon: fake.store_dir().join("pm.exe") };
        let cfg_path = fake.write_config(&cfg);
        fake.assert_under(&cfg_path);
        let loaded = mbench_detect::config::load_from(Some(fake.local_appdata().as_path()), &mut |_| true).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn shaped_profile_roots_stay_under_the_profile() {
        for prefix in ["mbench profile ", "mbench-\u{e9}t\u{e9}-", "mbench-o'brien-"] {
            let fake = FakeProfile::with_prefix(prefix);
            fake.assert_under(&fake.local_appdata());
            fake.assert_under(&fake.make_bench_copy());
            assert!(fake.root().to_string_lossy().contains(prefix.trim_end_matches('-')));
        }
    }
}
