// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S5: coarse hardware summary from the banner at the top of `play.log`
//! (`cpu`, `memory`, `os` lines). Buckets and model strings only; no names, no paths.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hardware {
    pub cpu_model: Option<String>,
    pub cpu_threads: Option<u32>,
    /// RAM rounded up to a whole GB bucket (8, 16, 24, 32, 48, 64, 96, 128, ...).
    pub ram_gb: Option<u32>,
    /// Windows build number (`26200`).
    pub os_build: Option<u32>,
}

impl Hardware {
    pub fn is_empty(&self) -> bool {
        *self == Hardware::default()
    }

    pub fn from_play_log(play: &str) -> Hardware {
        Self::from_play_log_with(play, "larp")
    }

    /// Hardware banner lines are shared by the launcher family; `banner` names
    /// the profile whose play.log this is (kept for profile-driven call sites).
    pub fn from_play_log_with(play: &str, _banner: &str) -> Hardware {
        let mut h = Hardware::default();
        for l in play.lines().take(400) {
            if let Some(r) = l.strip_prefix("cpu ").map(str::trim) {
                // `AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors`
                let (m, t) = r.split_once(',').unwrap_or((r, ""));
                let model: String = m.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.' | '(' | ')')).take(64).collect();
                h.cpu_model = (!model.trim().is_empty()).then(|| model.trim().to_string());
                h.cpu_threads = t.split_whitespace().next().and_then(|n| n.parse().ok()).filter(|n| (1..=1024).contains(n));
            } else if let Some(r) = l.strip_prefix("memory ").map(str::trim) {
                let mb: Option<u32> = r.split_whitespace().next().and_then(|n| n.parse().ok());
                h.ram_gb = mb.filter(|m| *m > 0 && *m < 4_000_000).map(bucket_gb);
            } else if let Some(r) = l.strip_prefix("os ").map(str::trim) {
                h.os_build = r.rsplit_once("build ").and_then(|(_, b)| b.split_whitespace().next()?.parse().ok());
            }
        }
        h
    }
}

/// Installed RAM reports a little under the nominal size (31801 MB = 32 GB): round to the next common size.
fn bucket_gb(mb: u32) -> u32 {
    let gb = (mb as f64 / 1024.0).ceil() as u32;
    [4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256, 512].into_iter().find(|b| *b >= gb).unwrap_or(gb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_with_profile_name() {
        let text = "victory        build v0.9.0\ncpu            AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors\nmemory         31801 MB of RAM; commit limit 1 MB\nos             Windows 10.0 build 26200\n";
        let h = Hardware::from_play_log_with(text, "victory");
        assert_eq!((h.cpu_threads, h.ram_gb, h.os_build), (Some(16), Some(32), Some(26200)));
        let c = Hardware::from_play_log_with("clancy         build v1.3.0\ncpu            AMD Ryzen 7 7800X3D, 16 logical processors\nmemory         32768 MB of RAM; commit limit 40960 MB\nos             Windows 10.0 build 26100\n", "clancy");
        assert_eq!((c.cpu_threads, c.ram_gb, c.os_build), (Some(16), Some(32), Some(26100)));
    }

    #[test]
    fn banner() {
        let h = Hardware::from_play_log("cpu            AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors\nmemory         31801 MB of RAM; commit limit 1 MB\nos             Windows 10.0 build 26200\n");
        assert_eq!(h.cpu_model.as_deref(), Some("AMD Ryzen 7 7800X3D 8-Core Processor"));
        assert_eq!((h.cpu_threads, h.ram_gb, h.os_build), (Some(16), Some(32), Some(26200)));
    }
}
