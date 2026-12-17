// SPDX-License-Identifier: GPL-3.0-or-later
//! T6 `mbench overlay-burn`: draw the launcher's progress strip into a recording.
//! The strip is a separate topmost window, which game-window capture (OBS game
//! capture and most recorders) never sees; the launcher logs what it showed
//! (`mbench_score::timeline`) and this command renders that log as subtitles over
//! the video with ffmpeg (on PATH, never bundled). Reads the recording and the log,
//! writes only the new video.

use mbench_score::timeline::{self, Entry};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

pub struct Args {
    pub video: PathBuf,
    /// The overlay log (default: the newest in the launcher's overlay folder).
    pub timeline: Option<PathBuf>,
    pub out: Option<PathBuf>,
    /// Seconds to move the strip later (positive) or earlier (negative).
    pub shift_s: f64,
    /// UTC epoch ms the recording started at (default: its file time minus its length).
    pub video_start_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub len_s: f64,
    pub w: u32,
    pub h: u32,
}

/// The video tool behind a trait so the planning is testable without ffmpeg.
pub trait Burner {
    fn probe(&self, video: &Path) -> Result<Probe, String>;
    fn render(&self, video: &Path, ass: &str, out: &Path) -> Result<(), String>;
}

pub struct Ffmpeg;

fn parse_clock(s: &str) -> Option<f64> {
    let mut p = s.split(':');
    let (h, m, sec) = (p.next()?.parse::<f64>().ok()?, p.next()?.parse::<f64>().ok()?, p.next()?.parse::<f64>().ok()?);
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// `Duration: 00:10:05.40,` and the first video stream's `1920x1080` from `ffmpeg -i` text.
pub fn parse_probe(stderr: &str) -> Option<Probe> {
    let len_s = parse_clock(stderr.split("Duration:").nth(1)?.trim_start().split(',').next()?.trim())?;
    let line = stderr.lines().find(|l| l.contains("Video:"))?;
    let (w, h) = line.split(|c: char| c == ',' || c.is_whitespace()).find_map(|t| {
        let (a, b) = t.split_once('x')?;
        let (w, h) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
        (w >= 64 && h >= 64).then_some((w, h))
    })?;
    Some(Probe { len_s, w, h })
}

impl Burner for Ffmpeg {
    fn probe(&self, video: &Path) -> Result<Probe, String> {
        let o = Command::new("ffmpeg").args(["-hide_banner", "-i"]).arg(video).stdin(Stdio::null()).output().map_err(|e| format!("cannot run ffmpeg (is it on PATH?): {e}"))?;
        parse_probe(&String::from_utf8_lossy(&o.stderr)).ok_or_else(|| "ffmpeg did not report a video length and size".to_string())
    }

    fn render(&self, video: &Path, ass: &str, out: &Path) -> Result<(), String> {
        // The subtitle file goes in a private temp folder and is named relatively: no drive-letter escaping in the filter.
        let tmp = mbench_detect::out::ensure_dir_in(&std::env::temp_dir(), &format!("mbench-overlay-{}", std::process::id())).map_err(|e| format!("cannot make a temp folder: {e:?}"))?;
        let res = (|| {
            mbench_detect::out::write_new_loose_in(&tmp, "overlay.ass", ass.as_bytes()).map_err(|e| format!("cannot write the subtitle file: {e:?}"))?;
            let st = Command::new("ffmpeg")
                .current_dir(&tmp)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(video)
                .args(["-vf", "ass=overlay.ass", "-c:v", "libx264", "-crf", "18", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "copy", "-movflags", "+faststart"])
                .arg(out)
                .stdin(Stdio::null())
                .status()
                .map_err(|e| format!("cannot run ffmpeg (is it on PATH?): {e}"))?;
            if st.success() {
                Ok(())
            } else {
                Err(format!("ffmpeg failed ({st}); the ass filter needs an ffmpeg build with libass"))
            }
        })();
        let _ = mbench_detect::out::discard_flat_dir(&tmp);
        res
    }
}

fn newest_timeline() -> Option<PathBuf> {
    let dir = mbench_detect::out::state_dir()?.join("overlay");
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jsonl")).filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p))).max().map(|x| x.1)
}

fn file_ms(p: &Path) -> Option<u64> {
    fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// Where the recording started on the log's clock.
pub fn video_start_ms(explicit: Option<u64>, file_end_ms: Option<u64>, len_s: f64, shift_s: f64) -> Option<u64> {
    let base = explicit.or_else(|| file_end_ms.map(|e| e.saturating_sub((len_s * 1000.0) as u64)))?;
    Some((base as f64 - shift_s * 1000.0).max(0.0) as u64)
}

/// The subtitles for a recording; an error when the log shows nothing inside it.
pub fn plan(entries: &[Entry], probe: &Probe, start_ms: u64) -> Result<String, String> {
    let end_ms = start_ms + (probe.len_s * 1000.0) as u64;
    if !entries.iter().any(|e| !e.line.is_empty() && e.t <= end_ms && e.t + 60_000 >= start_ms) {
        return Err("the overlay log has no entry inside the recording (wrong log, or use --shift / --video-start-ms to align the clocks)".into());
    }
    Ok(timeline::to_ass(entries, start_ms, probe.len_s, probe.w, probe.h))
}

pub fn burn(args: &Args, tool: &dyn Burner) -> Result<PathBuf, String> {
    let tl = args.timeline.clone().or_else(newest_timeline).ok_or("no overlay log found (run the launcher with the overlay on, or pass --timeline)")?;
    let text = fs::read_to_string(&tl).map_err(|e| format!("cannot read {}: {e}", tl.display()))?;
    let entries = timeline::parse(&text);
    let probe = tool.probe(&args.video)?;
    let start = video_start_ms(args.video_start_ms, file_ms(&args.video), probe.len_s, args.shift_s).ok_or("cannot tell when the recording started; pass --video-start-ms")?;
    let ass = plan(&entries, &probe, start)?;
    let out = args.out.clone().unwrap_or_else(|| args.video.with_file_name(format!("{}-overlay.mp4", args.video.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default())));
    if out == args.video {
        return Err("the output must not be the input recording".into());
    }
    tool.render(&args.video, &ass, &out)?;
    Ok(out)
}

pub fn run(args: Args) -> ExitCode {
    match burn(&args, &Ffmpeg) {
        Ok(out) => {
            println!("overlay burned in: {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const PROBE: &str = "  Duration: 00:10:05.40, start: 0.000000, bitrate: 20000 kb/s\n  Stream #0:0: Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv), 2560x1440 [SAR 1:1 DAR 16:9], 60 fps\n  Stream #0:1: Audio: aac, 48000 Hz\n";

    #[test]
    fn probe_reads_length_and_size_not_the_fourcc() {
        assert_eq!(parse_probe(PROBE), Some(Probe { len_s: 605.4, w: 2560, h: 1440 }));
        assert_eq!(parse_probe("nothing"), None);
    }

    #[test]
    fn start_is_file_end_minus_length_plus_shift() {
        assert_eq!(video_start_ms(None, Some(1_000_000), 100.0, 0.0), Some(900_000));
        assert_eq!(video_start_ms(Some(500), Some(1_000_000), 100.0, 2.0), Some(0), "explicit wins; clamps at 0");
        assert_eq!(video_start_ms(None, Some(1_000_000), 100.0, -1.5), Some(901_500));
        assert_eq!(video_start_ms(None, None, 100.0, 0.0), None);
    }

    struct Fake {
        got: RefCell<Option<(String, PathBuf)>>,
    }
    impl Burner for Fake {
        fn probe(&self, _: &Path) -> Result<Probe, String> {
            Ok(Probe { len_s: 60.0, w: 1920, h: 1080 })
        }
        fn render(&self, _: &Path, ass: &str, out: &Path) -> Result<(), String> {
            *self.got.borrow_mut() = Some((ass.to_string(), out.to_path_buf()));
            Ok(())
        }
    }

    #[test]
    fn burn_renders_the_logged_strip_and_refuses_a_misaligned_log() {
        let td = mbench_testkit::temp();
        let tmp = td.path().to_path_buf();
        let tl = mbench_testkit::put(&tmp, "overlay-1.jsonl", "{\"t\":105000,\"line\":\"Scene 1/4   20%   ETA 3:00   elapsed 0:05\",\"pct\":20}\n{\"t\":108000,\"line\":\"\",\"pct\":0}\n");
        let args = Args { video: tmp.join("rec.mp4"), timeline: Some(tl.clone()), out: None, shift_s: 0.0, video_start_ms: Some(100_000) };
        let f = Fake { got: RefCell::new(None) };
        let out = burn(&args, &f).unwrap();
        assert_eq!(out, tmp.join("rec-overlay.mp4"));
        let (ass, o) = f.got.borrow().clone().unwrap();
        assert_eq!(o, out);
        assert!(ass.contains("Dialogue: 2,0:00:05.00,0:00:08.00,Txt") && ass.contains("Scene 1/4   20%"));
        // The log is hours away from the recording: refused, with the way out named.
        let far = Args { video_start_ms: Some(9_000_000_000), ..Args { video: args.video.clone(), timeline: Some(tl.clone()), out: None, shift_s: 0.0, video_start_ms: None } };
        assert!(burn(&far, &f).unwrap_err().contains("--shift"));
        let same = Args { out: Some(args.video.clone()), ..Args { video: args.video.clone(), timeline: Some(tl), out: None, shift_s: 0.0, video_start_ms: Some(100_000) } };
        assert!(burn(&same, &f).unwrap_err().contains("must not be"));
    }
}
