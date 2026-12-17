// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 C1 `BuildId`: which title build and which runtime (family, version,
//! commit, GPU line) a run used, read from the banner at the top of the game's
//! `play.log`. Strings only (ASCII alphanumerics and `-._:`), no paths.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildId {
    /// `larp` for the larp lineage (the only family detected so far).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_family: Option<String>,
    /// Release tag as the runtime prints it (`v1.3.1-amd-rc.3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_version: Option<String>,
    /// Runtime commit (first 12 hex) from the banner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_commit: Option<String>,
    /// `amd`, `nvidia`, `arc`, `linux` from the banner's `(AMD build)` or the tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_line: Option<String>,
    /// Title build label (`master`) and the first 12 hex of its hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_sha12: Option<String>,
    /// Hand-off layer the Director used (`vicehook`); set by the launcher, not the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Launcher name and version when the launcher said so (`MBENCH_LAUNCHER`); never detected by guessing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    /// T3: set (true) only when the run used a runtime exe that is not on the pin list because the user passed `--allow-unpinned`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_unpinned: Option<bool>,
    /// G2: a benchmark-copy run's runtime as its `BUILD.txt` names it (product
    /// name and version; strict allow-list, see [`copy_name_ok`] /
    /// [`copy_version_ok`]). Its own fields: never `runtime_family`, which also
    /// selects the log banner prefix; no comparability key reads them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_runtime_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_runtime_version: Option<String>,
    /// G2: true only when that runtime is a known-tested one (compat matrix "supported").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_runtime_tested: Option<bool>,
}

/// G2: a copy runtime name: 1 to 32 of `A-Z a-z 0-9 . _ -`, starting with a letter or digit.
pub fn copy_name_ok(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.as_bytes()[0].is_ascii_alphanumeric() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// G2: a copy runtime version: `v` (optional) then a digit, then up to 40 in
/// total of `A-Z a-z 0-9 . _ - +`.
pub fn copy_version_ok(s: &str) -> bool {
    let d = s.strip_prefix('v').unwrap_or(s);
    s.len() <= 40 && d.as_bytes().first().is_some_and(u8::is_ascii_digit) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

fn clean(s: &str, max: usize) -> Option<String> {
    let t: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':')).take(max).collect();
    (!t.is_empty()).then_some(t)
}

fn hexn(s: &str, n: usize) -> Option<String> {
    let t: String = s.chars().take_while(char::is_ascii_hexdigit).take(n).collect::<String>().to_lowercase();
    (t.len() == n).then_some(t)
}

impl BuildId {
    pub fn is_empty(&self) -> bool {
        *self == BuildId::default()
    }

    /// Parse the banner (only the first 400 lines are looked at).
    pub fn from_play_log(play: &str) -> BuildId {
        Self::from_play_log_with(play, "larp")
    }

    /// Parse the banner using a launcher profile's banner/name prefix
    /// (`larp`, `victory`, ...). Unrecognised prefixes yield an empty BuildId.
    pub fn from_play_log_with(play: &str, banner: &str) -> BuildId {
        let mut b = BuildId::default();
        let prefix = format!("{banner} ");
        for l in play.lines().take(400) {
            if let Some(r) = l.strip_prefix(&prefix).map(str::trim_start).and_then(|r| r.strip_prefix("build ")) {
                // `v1.3.1-amd-rc.3 (AMD build), commit d61fde2856d0`
                b.runtime_family = Some(banner.to_string());
                b.runtime_version = r.split_whitespace().next().and_then(|v| clean(v, 40));
                // `(Clancy)` names the build itself, not a GPU line.
                b.gpu_line = r.split_once('(').and_then(|(_, t)| t.split_whitespace().next()).and_then(|g| clean(&g.to_ascii_lowercase(), 12)).filter(|g| g.trim_end_matches(')') != banner).or_else(|| {
                    let v = b.runtime_version.as_deref()?;
                    ["amd", "arc", "linux", "nvidia"].iter().find(|g| v.split('-').any(|p| p == **g)).map(|g| g.to_string())
                });
                b.runtime_commit = r.split_once("commit ").and_then(|(_, c)| hexn(c.trim(), 12));
            } else if let Some(r) = l.strip_prefix("build ").map(str::trim_start) {
                // `Xbox Series master (b99f876b...)`
                if let Some((label, h)) = r.rsplit_once('(') {
                    b.title_build = label.split_whitespace().last().and_then(|w| clean(w, 24));
                    b.title_sha12 = hexn(h, 12);
                }
            }
        }
        b
    }

    /// Card label: `larp v1.3.1-amd-rc.3 (amd) d61fde2856d0`.
    pub fn runtime_label(&self) -> Option<String> {
        let v = self.runtime_version.as_deref()?;
        let mut s = format!("{} {v}", self.runtime_family.as_deref().unwrap_or("runtime"));
        if let Some(g) = &self.gpu_line {
            s.push_str(&format!(" ({g})"));
        }
        if let Some(c) = &self.runtime_commit {
            s.push_str(&format!(" {c}"));
        }
        Some(s)
    }

    /// G2: the card label of a benchmark-copy run's runtime:
    /// `LarpCity v1.3.1-amd-rc.3 (untested runtime)` (no suffix when known-tested).
    pub fn copy_runtime_label(&self) -> Option<String> {
        let n = self.copy_runtime_name.as_deref()?;
        let mut s = match self.copy_runtime_version.as_deref() {
            Some(v) => format!("{n} {v}"),
            None => format!("{n} (version unknown)"),
        };
        if self.copy_runtime_tested != Some(true) {
            s.push_str(" (untested runtime)");
        }
        Some(s)
    }

    /// Parse a stored `build` object strictly: only clean strings survive.
    pub fn sanitized(mut self) -> BuildId {
        let f = |o: &mut Option<String>, n: usize| *o = o.take().and_then(|s| clean(&s, n));
        f(&mut self.runtime_family, 16);
        f(&mut self.runtime_version, 40);
        f(&mut self.gpu_line, 12);
        f(&mut self.title_build, 24);
        f(&mut self.backend, 24);
        f(&mut self.launcher, 40);
        self.runtime_commit = self.runtime_commit.take().and_then(|c| hexn(&c, 12)).filter(|c| c.len() == 12);
        self.title_sha12 = self.title_sha12.take().and_then(|c| hexn(&c, 12)).filter(|c| c.len() == 12);
        self.copy_runtime_name = self.copy_runtime_name.take().filter(|s| copy_name_ok(s));
        self.copy_runtime_version = self.copy_runtime_version.take().filter(|s| copy_version_ok(s));
        if self.copy_runtime_name.is_none() {
            (self.copy_runtime_version, self.copy_runtime_tested) = (None, None);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BANNER: &str = "larp           build v1.3.1-amd-rc.3 (AMD build), commit d61fde2856d0\nos             Windows 10.0 build 26200\nbuild          Xbox Series master (b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93)\n";

    /// G2: the copy runtime fields: strict allow-list on load (a bad name drops
    /// all three), their own label, and they never touch `runtime_family`.
    #[test]
    fn g2_copy_runtime_fields() {
        let b = BuildId { copy_runtime_name: Some("LarpCity".into()), copy_runtime_version: Some("v1.3.1-amd-rc.3".into()), ..Default::default() }.sanitized();
        assert_eq!(b.copy_runtime_label().as_deref(), Some("LarpCity v1.3.1-amd-rc.3 (untested runtime)"));
        assert!(b.runtime_family.is_none() && b.runtime_label().is_none());
        let t = BuildId { copy_runtime_tested: Some(true), ..b.clone() };
        assert_eq!(t.copy_runtime_label().as_deref(), Some("LarpCity v1.3.1-amd-rc.3"));
        let v = BuildId { copy_runtime_version: Some("v1.0 $(x)".into()), ..b.clone() }.sanitized();
        assert_eq!(v.copy_runtime_label().as_deref(), Some("LarpCity (version unknown) (untested runtime)"));
        for bad in ["", "Larp City", "Larp<x>", "-larp", "C:\\Games", &"a".repeat(33)] {
            let x = BuildId { copy_runtime_name: Some(bad.into()), copy_runtime_version: Some("v1".into()), copy_runtime_tested: Some(true), ..Default::default() }.sanitized();
            assert!(x.copy_runtime_name.is_none() && x.copy_runtime_version.is_none() && x.copy_runtime_tested.is_none(), "{bad:?}");
        }
        assert!(copy_version_ok("1.2.3+b") && copy_version_ok("v0.7.1") && !copy_version_ok("vx") && !copy_version_ok(&format!("v{}", "1".repeat(40))));
        // Old records without the fields read as before.
        let old: BuildId = serde_json::from_str(r#"{"runtime_family":"larp","runtime_version":"v1.3.1"}"#).unwrap();
        assert!(old.copy_runtime_name.is_none());
        assert!(!serde_json::to_string(&old).unwrap().contains("copy_runtime"));
    }

    #[test]
    fn banner_parses() {
        let b = BuildId::from_play_log(BANNER);
        assert_eq!(b.runtime_version.as_deref(), Some("v1.3.1-amd-rc.3"));
        assert_eq!(b.gpu_line.as_deref(), Some("amd"));
        assert_eq!(b.runtime_commit.as_deref(), Some("d61fde2856d0"));
        assert_eq!(b.title_build.as_deref(), Some("master"));
        assert_eq!(b.title_sha12.as_deref(), Some("b99f876b74d4"));
        assert_eq!(b.runtime_label().unwrap(), "larp v1.3.1-amd-rc.3 (amd) d61fde2856d0");
    }

    #[test]
    fn banner_prefix_is_profile_driven() {
        let text = "victory        build v0.9.0 (AMD build), commit 0123456789ab\nbuild          Xbox Series master (b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93)\n";
        let b = BuildId::from_play_log_with(text, "victory");
        assert_eq!(b.runtime_family.as_deref(), Some("victory"));
        assert_eq!(b.runtime_version.as_deref(), Some("v0.9.0"));
        assert_eq!(b.runtime_commit.as_deref(), Some("0123456789ab"));
        let other = BuildId::from_play_log_with("victory        build v0.9.0 (AMD build), commit 0123456789ab\n", "darner");
        assert!(other.runtime_version.is_none() && other.runtime_family.is_none());
        let c = BuildId::from_play_log_with("clancy         build v1.3.0-amd (AMD build), commit 0123456789ab\n", "clancy");
        assert_eq!(c.runtime_family.as_deref(), Some("clancy"));
        assert_eq!(c.runtime_version.as_deref(), Some("v1.3.0-amd"));
        // sgv2e item 2: a banner whose bracket names the family itself has no GPU line.
        let own = BuildId::from_play_log_with("clancy         build v1.9.3 (Clancy), commit b1d47523482b\n", "clancy");
        assert_eq!(own.runtime_label().as_deref(), Some("clancy v1.9.3 b1d47523482b"));
        let d = BuildId::from_play_log_with("darner         build v1.3.0 (release), commit 0123456789ab\n", "darner");
        assert_eq!((d.runtime_family.as_deref(), d.runtime_version.as_deref()), (Some("darner"), Some("v1.3.0")));
        // Default larp parsing is unchanged.
        let l = BuildId::from_play_log(BANNER);
        assert_eq!(l.runtime_family.as_deref(), Some("larp"));
    }

    #[test]
    fn unknown_log_is_empty() {
        assert!(BuildId::from_play_log("nothing here\n").is_empty());
    }
}
