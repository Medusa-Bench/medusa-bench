// SPDX-License-Identifier: GPL-3.0-or-later
//! W3: `mbench export portwatch <run>`: the PortWatch Lab evidence line
//! (`launcher + version | GPU | CPU | RAM | profile | RT/FG`), a frame-time
//! summary (average, 1 % low) and the path of the run's frame-time log.
//! Read-only; prints text, sends nothing.

use mbench_score::share::ShareDoc;
use std::path::{Path, PathBuf};

fn or_na(v: Option<&str>) -> String {
    v.filter(|s| !s.trim().is_empty()).map_or_else(|| "n/a".to_string(), |s| s.trim().to_string())
}

/// The one evidence line. RT is not recorded by the benchmark, so it reads `RT n/a`.
pub fn evidence_line(d: &ShareDoc) -> String {
    let launcher = match (d.runtime.launcher.as_deref().or(d.runtime.family.as_deref()), d.runtime.version.as_deref()) {
        (Some(l), Some(v)) => format!("{l} {v}"),
        (Some(l), None) => l.to_string(),
        (None, Some(v)) => v.to_string(),
        (None, None) => "n/a".to_string(),
    };
    let ram = d.hw.ram_gb.map_or_else(|| "n/a".to_string(), |g| format!("{g} GB"));
    let profile = match (d.settings.preset.as_deref(), d.settings.resolution.as_deref()) {
        (Some(p), Some(r)) => format!("{p} ({r})"),
        (Some(p), None) => p.to_string(),
        _ => "n/a".to_string(),
    };
    let fg = if d.settings.frame_gen_on { "FG on" } else { "FG off" };
    format!("{launcher} | {} | {} | {ram} | {profile} | RT n/a / {fg}", or_na(d.hw.gpu_name.as_deref()), or_na(d.hw.cpu_model.as_deref()))
}

/// Average fps (geometric mean of the rendered scene rates when known, else of the
/// scene medians) and the run's 1 % low.
pub fn frame_summary(d: &ShareDoc) -> String {
    let avg = d.result.rendered_fps.or_else(|| {
        let v: Vec<f64> = d.result.scenes.iter().map(|s| s.fps_median).filter(|x| *x > 0.0).collect();
        (!v.is_empty()).then(|| (v.iter().map(|x| x.ln()).sum::<f64>() / v.len() as f64).exp())
    });
    let f = |x: Option<f64>| x.map_or_else(|| "n/a".to_string(), |v| format!("{v:.1} fps"));
    format!("frame times: avg {} | 1% low {}", f(avg), f(d.result.low1_fps))
}

/// The run's raw frame-time log (PresentMon `capture.csv`, kept only with `--keep-csv`),
/// else the per-window summary `pm-windows.json`; `None` when the run has neither.
pub fn frame_time_log(run: &Path) -> Option<PathBuf> {
    let mut stack = vec![(run.to_path_buf(), 0u8)];
    let (mut csv, mut win) = (None, None);
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if ft.is_dir() && depth < 2 {
                stack.push((e.path(), depth + 1));
            } else if ft.is_file() && name == "capture.csv" {
                csv = Some(e.path());
            } else if ft.is_file() && name == "pm-windows.json" && win.is_none() {
                win = Some(e.path());
            }
        }
    }
    pick_log(csv, win)
}

/// The raw csv wins over the window summary (pure).
fn pick_log(csv: Option<PathBuf>, win: Option<PathBuf>) -> Option<PathBuf> {
    csv.or(win)
}

pub fn render(d: &ShareDoc, log: Option<&Path>) -> String {
    let path = log.map_or_else(|| "none (run with --presentmon to record one)".to_string(), |p| p.display().to_string());
    format!("{}\n{}\nframe-time log: {path}\n", evidence_line(d), frame_summary(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> ShareDoc {
        let j = r#"{"schema":"mbench-share/2","client":{"tool_version":"0.1.0"},"submission_id":"a","pack":{"pack_id":"v02","pack_sha256":null,"route_sha256":[]},"game":{"title_build":null,"game_exe_sha12":null,"save_bucket":null},
"runtime":{"family":"larp","version":"v1.3.1-amd-rc.3","commit":null,"gpu_line":"amd","backend":null,"launcher":"larp"},
"hw":{"gpu_name":"AMD Radeon RX 9070","gpu_vendor_id":"0x1002","driver":null,"cpu_model":"AMD Ryzen 7 7800X3D","cpu_threads":16,"ram_gb":32,"os_build":26200},
"settings":{"preset":"4k-quality-fg-off","console":"series-x","resolution":"3840x2160","frame_gen":null,"frame_gen_on":false},
"result":{"score":50.0,"score_basis":"x","reference_fps":30.0,"rendered_fps":61.234,"frame_gen_fps":null,"low1_fps":48.26,"partial":false,"scenes":[]},
"validity":{"valid":true,"codes":[],"comparability_key":null,"attestation":"self-reported-unverified"},"date":"2026-12-15","personal":false}"#;
        mbench_score::share::parse(j).expect("fixture parses")
    }

    #[test]
    fn line_has_the_six_fields_in_order() {
        let l = evidence_line(&doc());
        assert_eq!(l, "larp v1.3.1-amd-rc.3 | AMD Radeon RX 9070 | AMD Ryzen 7 7800X3D | 32 GB | 4k-quality-fg-off (3840x2160) | RT n/a / FG off");
        assert_eq!(l.split(" | ").count(), 6);
    }

    #[test]
    fn summary_and_missing_pieces() {
        let d = doc();
        assert_eq!(frame_summary(&d), "frame times: avg 61.2 fps | 1% low 48.3 fps");
        let mut e = d.clone();
        e.result.rendered_fps = None;
        e.result.low1_fps = None;
        e.hw.gpu_name = None;
        e.runtime.launcher = None;
        e.runtime.family = None;
        assert_eq!(frame_summary(&e), "frame times: avg n/a | 1% low n/a");
        assert!(evidence_line(&e).starts_with("v1.3.1-amd-rc.3 | n/a | "));
        assert!(render(&e, None).contains("frame-time log: none"));
    }

    #[test]
    fn log_path_prefers_the_raw_csv() {
        let (c, w) = (PathBuf::from("pm/capture.csv"), PathBuf::from("pm-windows.json"));
        assert_eq!(pick_log(Some(c.clone()), Some(w.clone())), Some(c));
        assert_eq!(pick_log(None, Some(w.clone())), Some(w));
        assert_eq!(pick_log(None, None), None);
        assert_eq!(frame_time_log(Path::new("C:\\no\\such\\run\\folder")), None);
    }
}
