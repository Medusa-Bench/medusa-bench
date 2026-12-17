// SPDX-License-Identifier: GPL-3.0-or-later
//! The few `logs\play.log` facts S1 needs. Streamed, ANSI-stripped, 64 KiB
//! per-line cap, 256 MiB total cap (SR7). Paths found in the log are only
//! compared as strings, never opened (SR5). Unknown layouts give nothing.

use regex::Regex;
use std::io::{BufRead, BufReader, Read};
use std::sync::OnceLock;

pub const LINE_CAP: usize = 64 * 1024;
pub const TOTAL_CAP: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFacts {
    /// The package folder larp ran from (private: a path).
    pub package_path: Option<String>,
    /// larp's `gpu` line vendor id.
    pub gpu_vendor: Option<u16>,
    pub amd_gpu_detected: bool,
    /// `LARP_FRAME_RATE` larp was started with.
    pub frame_rate: Option<u32>,
    pub lines: u64,
    pub long_lines: u64,
    pub truncated: bool,
}

struct Res {
    ansi: Regex,
    settings: Regex,
    shader: Regex,
    gpu: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        ansi: Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap(),
        settings: Regex::new(r"^settings\s+(.+?)\\data\\[0-9A-Fa-f]{8}\\settings\.ini:").unwrap(),
        shader: Regex::new(r"shader replacements: the folder taken folder=(.+?)\\bin\\shader-replace\s*$").unwrap(),
        gpu: Regex::new(r"^gpu\s+.*\(vendor 0x([0-9a-fA-F]{4}), device 0x[0-9a-fA-F]{4}\)").unwrap(),
    })
}

/// Per-profile play.log scan facts (P0): the frame-rate env name and whether
/// the banner has a `gpu` line.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub frame_rate_var: Option<String>,
    pub gpu_banner: bool,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self::from_block(&mbench_runtime::compat::default_direct_launch_block())
    }
}

impl ScanConfig {
    pub fn from_block(b: &mbench_runtime::compat::LaunchBlock) -> ScanConfig {
        ScanConfig { frame_rate_var: b.env.frame_rate.clone(), gpu_banner: b.log.gpu_banner }
    }

    pub fn for_profile_id(id: &str) -> Option<ScanConfig> {
        let profiles = mbench_runtime::compat::launcher_profiles();
        let p = profiles.iter().find(|p| p.id == id)?;
        let b = mbench_runtime::compat::effective_launch_block(p)?;
        Some(ScanConfig::from_block(&b))
    }
}

/// Read one line of at most LINE_CAP bytes; longer lines are skipped to their
/// end (`long` is set, `buf` is empty). Returns the bytes consumed, 0 at EOF.
pub fn next_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, long: &mut bool) -> std::io::Result<usize> {
    buf.clear();
    *long = false;
    let mut consumed = 0;
    loop {
        let avail = r.fill_buf()?;
        if avail.is_empty() {
            return Ok(consumed);
        }
        let (take, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (avail.len(), false),
        };
        if !*long {
            if buf.len() + take > LINE_CAP {
                *long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&avail[..take]);
            }
        }
        r.consume(take);
        consumed += take;
        if done {
            return Ok(consumed);
        }
    }
}

pub fn scan<R: Read>(src: R) -> LogFacts {
    scan_with(src, &ScanConfig::default())
}

/// Scan with the scan facts of a launcher profile id (unknown id: default).
pub fn scan_for_profile<R: Read>(src: R, profile_id: &str) -> LogFacts {
    scan_with(src, &ScanConfig::for_profile_id(profile_id).unwrap_or_default())
}

pub fn scan_with<R: Read>(src: R, cfg: &ScanConfig) -> LogFacts {
    let rx = res();
    let fr = cfg.frame_rate_var.as_deref().map(|var| Regex::new(&format!(r"^launch\s.*\b{}=([0-9]{{1,4}})\b", regex::escape(var))).unwrap());
    let mut f = LogFacts::default();
    let mut r = BufReader::with_capacity(1 << 16, src.take(TOTAL_CAP + 1));
    let mut buf = Vec::new();
    let mut long = false;
    let mut total = 0u64;
    while let Ok(n) = next_line(&mut r, &mut buf, &mut long) {
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > TOTAL_CAP {
            f.truncated = true;
            break;
        }
        f.lines += 1;
        if long {
            f.long_lines += 1;
            continue;
        }
        let raw = String::from_utf8_lossy(&buf);
        let line = rx.ansi.replace_all(raw.trim_end_matches(['\r', '\n']), "");
        if line.contains("AMD GPU detected") {
            f.amd_gpu_detected = true;
        }
        if f.package_path.is_none() {
            if let Some(c) = rx.settings.captures(&line) {
                f.package_path = Some(c[1].to_string());
            }
        }
        if let Some(c) = rx.shader.captures(&line) {
            f.package_path.get_or_insert_with(|| c[1].to_string());
        }
        if f.gpu_vendor.is_none() && cfg.gpu_banner {
            if let Some(c) = rx.gpu.captures(&line) {
                f.gpu_vendor = u16::from_str_radix(&c[1], 16).ok();
            }
        }
        if f.frame_rate.is_none() {
            if let Some(re) = &fr {
                if let Some(c) = re.captures(&line) {
                    f.frame_rate = c[1].parse().ok();
                }
            }
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_log() {
        let log = "\x1b[32mlarp           build v1\x1b[0m\n\
launch         no --console --execute 1 arguments; LARP_CACHE_DIR=<path> LARP_FRAME_RATE=60 LARP_PROMPTS=keys\n\
settings       D:\\Some\\Pkg\\Larp\\data\\7952987A\\settings.ini: 6 of 114 options set\n\
gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 1\n";
        let f = scan(log.as_bytes());
        assert_eq!(f.package_path.as_deref(), Some("D:\\Some\\Pkg\\Larp"));
        assert_eq!(f.gpu_vendor, Some(0x10de));
        assert_eq!(f.frame_rate, Some(60));
        assert!(!f.amd_gpu_detected);
    }


    #[test]
    fn scan_config_uses_profile_frame_rate_var_and_gpu_banner_switch() {
        let log = "victory        build v1\nlaunch         VICTORY_FRAME_RATE=120\ngpu            NVIDIA (vendor 0x10de, device 0x2684), driver 1\n";
        let cfg = ScanConfig { frame_rate_var: Some("VICTORY_FRAME_RATE".into()), gpu_banner: true };
        let f = scan_with(log.as_bytes(), &cfg);
        assert_eq!(f.frame_rate, Some(120));
        assert_eq!(f.gpu_vendor, Some(0x10de));
        // The default scan does not read another fork's env name; gpu_banner=false skips the banner line.
        assert_eq!(scan(log.as_bytes()).frame_rate, None);
        let off = ScanConfig { frame_rate_var: Some("VICTORY_FRAME_RATE".into()), gpu_banner: false };
        let f = scan_with(log.as_bytes(), &off);
        assert_eq!(f.gpu_vendor, None);
        // Embedded profile lookup (larpcity) keeps the default LARP_ frame-rate variable.
        let larp = scan_for_profile(&b"launch x LARP_FRAME_RATE=60\n"[..], "larpcity");
        assert_eq!(larp.frame_rate, Some(60));
    }

    #[test]
    fn unknown_layout_gives_nothing() {
        let f = scan("gpu: something else\nrandom\n".as_bytes());
        assert_eq!((f.package_path, f.gpu_vendor, f.frame_rate), (None, None, None));
        assert_eq!(f.lines, 2);
    }

    /// A#18: a 10 MB single line is skipped, not buffered.
    #[test]
    fn a18_ten_mb_single_line() {
        let mut big = vec![b'x'; 10 * 1024 * 1024];
        big.extend_from_slice(b"\ngpu            X (vendor 0x1002, device 0x7550), d\n");
        let f = scan(&big[..]);
        assert_eq!(f.long_lines, 1);
        assert_eq!(f.gpu_vendor, Some(0x1002));
    }
}
