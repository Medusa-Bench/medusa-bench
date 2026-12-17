// SPDX-License-Identifier: GPL-3.0-or-later
//! `pdh.json` (`mbench-pdh/1`, written by `pack run` from the 1 Hz PDH sampler): only the
//! summary is read, numbers only. A missing or odd file gives `None`.

use serde::{Deserialize, Serialize};

pub const FILE: &str = "pdh.json";
pub const SCHEMA: &str = "mbench-pdh/1";

/// What the card shows of the sampler: CPU, RAM and GPU memory use during the benchmark windows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PdhSummary {
    pub samples: u32,
    pub cpu_avg_pct: Option<f64>,
    pub cpu_busiest_core_avg_pct: Option<f64>,
    pub cpu_peak_core_pct: Option<f64>,
    pub ram_used_peak_mb: Option<f64>,
    pub ram_total_mb: Option<u64>,
    pub vram_peak_mb: Option<f64>,
}

#[derive(Deserialize)]
struct Doc {
    schema: String,
    summary: PdhSummary,
}

/// Strict parse of the summary; wrong schema, no samples or out-of-range numbers give `None`.
pub fn parse(text: &str) -> Option<PdhSummary> {
    let d: Doc = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let s = d.summary;
    let pct = |v: Option<f64>| v.is_none_or(|x| x.is_finite() && (0.0..=100.0).contains(&x));
    let mb = |v: Option<f64>| v.is_none_or(|x| x.is_finite() && (0.0..=16.0e6).contains(&x));
    (crate::schema_is(&d.schema, SCHEMA) && s.samples > 0 && pct(s.cpu_avg_pct) && pct(s.cpu_busiest_core_avg_pct) && pct(s.cpu_peak_core_pct) && mb(s.ram_used_peak_mb) && mb(s.vram_peak_mb)).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rejects() {
        let ok = r#"{"schema":"mbench-pdh/1","interval_s":1.0,"summary":{"samples":3,"cpu_avg_pct":40.5,"cpu_busiest_core_avg_pct":80.0,"cpu_peak_core_pct":99.0,"ram_used_peak_mb":9000.0,"ram_total_mb":32768,"vram_peak_mb":10000.0},"samples":[]}"#;
        let s = parse(ok).unwrap();
        assert_eq!((s.samples, s.cpu_avg_pct, s.ram_total_mb, s.vram_peak_mb), (3, Some(40.5), Some(32768), Some(10000.0)));
        assert!(parse(&ok.replace("mbench-pdh/1", "x")).is_none());
        assert!(parse(&ok.replace("\"samples\":3", "\"samples\":0")).is_none());
        assert!(parse(&ok.replace("40.5", "140.5")).is_none());
        assert!(parse("{").is_none());
    }
}
