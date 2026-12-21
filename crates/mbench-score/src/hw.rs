// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S5: coarse hardware summary from the banner at the top of `play.log`
//! (`cpu`, `memory`, `os` lines). Buckets and model strings only; no names, no paths.
//!
//! 0.1.5: a runtime whose play.log has no such banner (VODKA) left every field empty in the
//! share file. The run record now also keeps the tool's own reading of this PC at run time
//! ([`Hardware::from_detected`], the same filters and the same RAM bucket), and the loader
//! fills a field the banner lacks from it ([`Hardware::or_fill`]). The banner still wins.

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
                h.cpu_model = clean_model(m);
                h.cpu_threads = t.split_whitespace().next().and_then(|n| n.parse().ok()).filter(threads_ok);
            } else if let Some(r) = l.strip_prefix("memory ").map(str::trim) {
                let mb: Option<u64> = r.split_whitespace().next().and_then(|n| n.parse().ok());
                h.ram_gb = mb.and_then(ram_bucket_gb);
            } else if let Some(r) = l.strip_prefix("os ").map(str::trim) {
                h.os_build = r.rsplit_once("build ").and_then(|(_, b)| b.split_whitespace().next()?.parse().ok());
            }
        }
        h
    }

    /// 0.1.5: this PC as the tool reads it itself at run time (`mbench_detect::sys`: the CPU
    /// brand string, logical processors, installed RAM in MB, the OS build `10.0.<build>.<ubr>`),
    /// through exactly the filters and the RAM bucket of the banner path.
    pub fn from_detected(cpu: Option<&str>, threads: Option<u32>, ram_mb: Option<u64>, os_build: Option<&str>) -> Hardware {
        Hardware {
            cpu_model: cpu.and_then(clean_model),
            cpu_threads: threads.filter(threads_ok),
            ram_gb: ram_mb.and_then(ram_bucket_gb),
            os_build: os_build.and_then(|b| b.split('.').nth(2)).and_then(|b| b.parse().ok()).filter(os_build_ok),
        }
    }

    /// 0.1.5: each field this summary lacks, taken from `other` (the banner's own values stay).
    pub fn or_fill(self, other: &Hardware) -> Hardware {
        Hardware {
            cpu_model: self.cpu_model.or_else(|| other.cpu_model.clone()),
            cpu_threads: self.cpu_threads.or(other.cpu_threads),
            ram_gb: self.ram_gb.or(other.ram_gb),
            os_build: self.os_build.or(other.os_build),
        }
    }

    /// The same summary with every field that would not pass the filters dropped
    /// (a hand-edited record never carries anything else into a share file).
    pub fn sanitized(self) -> Option<Hardware> {
        let h = Hardware {
            cpu_model: self.cpu_model.as_deref().and_then(clean_model).filter(|m| Some(m) == self.cpu_model.as_ref()),
            cpu_threads: self.cpu_threads.filter(threads_ok),
            ram_gb: self.ram_gb.filter(|g| BUCKETS.contains(g) || (*g > 512 && *g <= 4096)),
            os_build: self.os_build.filter(os_build_ok),
        };
        (!h.is_empty()).then_some(h)
    }
}

fn clean_model(m: &str) -> Option<String> {
    let model: String = m.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.' | '(' | ')')).take(64).collect();
    (!model.trim().is_empty()).then(|| model.trim().to_string())
}

fn threads_ok(n: &u32) -> bool {
    (1..=1024).contains(n)
}

fn os_build_ok(b: &u32) -> bool {
    (1000..=1_000_000).contains(b)
}

const BUCKETS: [u32; 14] = [4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256, 512];

/// Installed RAM reports a little under the nominal size (31801 MB = 32 GB): round up to the
/// next common size. 0.1.5: the one memory rule of every surface (System page, peak line, card,
/// share file), so the same PC never reads 31 GB in one place and 32 GB in another.
pub fn ram_bucket_gb(mb: u64) -> Option<u32> {
    if mb == 0 || mb >= 4_000_000 {
        return None;
    }
    let gb = (mb as f64 / 1024.0).ceil() as u32;
    Some(BUCKETS.into_iter().find(|b| *b >= gb).unwrap_or(gb))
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

    /// 0.1.5: VODKA's play.log has no banner; the tool's own reading goes through the same
    /// filters and the same RAM bucket, and only fills what the banner lacks.
    #[test]
    fn detected_values_fill_what_the_banner_lacks() {
        let d = Hardware::from_detected(Some("AMD Ryzen 7 7800X3D 8-Core Processor           "), Some(16), Some(31801), Some("10.0.26200.7462"));
        assert_eq!(d, Hardware { cpu_model: Some("AMD Ryzen 7 7800X3D 8-Core Processor".into()), cpu_threads: Some(16), ram_gb: Some(32), os_build: Some(26200) });
        let banner = Hardware::from_play_log("cpu            AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors\nmemory         31801 MB of RAM; commit limit 1 MB\nos             Windows 10.0 build 26200\n");
        assert_eq!(banner, d, "both paths give the same summary for the same PC");
        // Nothing in the banner: everything from the run-time reading.
        assert_eq!(Hardware::default().or_fill(&d), d);
        // The banner wins where it has a value.
        let partial = Hardware { cpu_model: Some("Banner CPU".into()), ..Hardware::default() };
        let filled = partial.or_fill(&d);
        assert_eq!(filled.cpu_model.as_deref(), Some("Banner CPU"));
        assert_eq!(filled.ram_gb, Some(32));
        // Odd input is dropped, never kept.
        let odd = Hardware::from_detected(Some("C:\\Users\\x <cpu>"), Some(0), Some(0), Some("garbage"));
        assert_eq!(odd.cpu_model.as_deref(), Some("CUsersx cpu"));
        assert_eq!((odd.cpu_threads, odd.ram_gb, odd.os_build), (None, None, None));
        assert_eq!(Hardware::from_detected(None, None, None, None), Hardware::default());
        assert_eq!(Hardware { cpu_model: Some("a/b".into()), cpu_threads: Some(5000), ram_gb: Some(33), os_build: Some(3) }.sanitized(), None);
        assert_eq!(d.clone().sanitized(), Some(d));
        assert_eq!((ram_bucket_gb(31801), ram_bucket_gb(32768), ram_bucket_gb(16000), ram_bucket_gb(0)), (Some(32), Some(32), Some(16), None));
    }

    #[test]
    fn banner() {
        let h = Hardware::from_play_log("cpu            AMD Ryzen 7 7800X3D 8-Core Processor, 16 logical processors\nmemory         31801 MB of RAM; commit limit 1 MB\nos             Windows 10.0 build 26200\n");
        assert_eq!(h.cpu_model.as_deref(), Some("AMD Ryzen 7 7800X3D 8-Core Processor"));
        assert_eq!((h.cpu_threads, h.ram_gb, h.os_build), (Some(16), Some(32), Some(26200)));
    }
}
