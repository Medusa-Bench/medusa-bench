// SPDX-License-Identifier: GPL-3.0-or-later
//! G10 `mbench clip`: an automatic highlight clip from a recorded run. The
//! recording (ffmpeg gdigrab, one video per session) is cut at each scene's
//! "Measuring" window, found in the part console logs (`[m:ss] ... Measuring`)
//! and placed on the video clock with the part start times in `night.log`.
//! Planning is pure; ffmpeg is spawned (found on PATH, never bundled) behind
//! the `Clipper` trait.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

/// One scene's measuring window, seconds on the part's console clock.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub start: f64,
    pub end: f64,
}

/// A part: when it started on the video clock and its measuring windows.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: String,
    pub video_offset: f64,
    pub windows: Vec<Window>,
    /// The part's MBENCH SCORE (or the older LBENCH SCORE), when the run reported one.
    pub score: Option<f64>,
}

/// A slice of the video to keep.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub len: f64,
    /// Friendly scene name for the trailer lower third (empty when unknown).
    pub label: String,
    pub score: Option<f64>,
}

/// What the trailer's outro lists: one row per part plus the overall score.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrailerInfo {
    pub rows: Vec<(String, Option<f64>)>,
    pub overall: Option<f64>,
}

const MIN_SEG: f64 = 2.0;
const MAX_SEG: f64 = 10.0;
/// Window length used for a final Measuring line with nothing after it.
const DEFAULT_WINDOW: f64 = 30.0;

fn parse_stamp(line: &str) -> Option<(f64, &str)> {
    let rest = line.strip_prefix('[')?;
    let (stamp, tail) = rest.split_once(']')?;
    let (m, s) = stamp.split_once(':')?;
    Some((m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?, tail))
}

/// Measuring windows from a part console log: each run of consecutive
/// "Measuring" progress lines starts a window that ends at the next progress line.
pub fn parse_windows(console: &str) -> Vec<Window> {
    let mut out = Vec::new();
    let mut open: Option<f64> = None;
    let mut last = 0.0;
    for (t, tail) in console.lines().filter_map(parse_stamp) {
        last = t;
        let measuring = tail.contains(" Measuring ");
        match (open, measuring) {
            (None, true) => open = Some(t),
            (Some(s), false) => {
                out.push(Window { start: s, end: t });
                open = None;
            }
            _ => {}
        }
    }
    if let Some(s) = open {
        out.push(Window { start: s, end: (s + DEFAULT_WINDOW).max(last) });
    }
    out
}

/// "HH:MM:SS" at the start of a night.log line to seconds of day.
fn parse_clock(s: &str) -> Option<f64> {
    let mut it = s.split(':');
    let (h, m, sec): (f64, f64, f64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Part start times (seconds of day) from `night.log` lines "HH:MM:SS [full] tag start".
pub fn parse_part_starts(night_log: &str) -> Vec<(String, f64)> {
    night_log
        .lines()
        .filter_map(|l| {
            let (clock, rest) = l.split_once(' ')?;
            let rest = rest.strip_prefix("[full] ")?;
            let tag = rest.strip_suffix(" start")?;
            Some((tag.trim().to_string(), parse_clock(clock)?))
        })
        .collect()
}

/// Place parts on the video clock: the recording starts just before the first part.
pub fn place_parts(starts: &[(String, f64)], windows: &[(String, Vec<Window>)], lead: f64) -> Vec<Part> {
    let Some(first) = starts.first().map(|s| s.1) else {
        return Vec::new();
    };
    starts
        .iter()
        .filter_map(|(tag, t)| {
            let w = windows.iter().find(|(n, _)| n == tag)?;
            let off = (t - first).rem_euclid(86400.0) + lead;
            Some(Part { name: tag.clone(), video_offset: off, windows: w.1.clone(), score: None })
        })
        .collect()
}

/// Friendly scene name from a part tag like "m3-drivecity": the text after the
/// first '-', mapped to a plain name. Never story, mission or map names.
pub fn friendly_name(tag: &str) -> String {
    let key = tag.split_once('-').map_or(tag, |x| x.1).to_lowercase();
    match key.as_str() {
        "flights" | "flight" => "Flights".into(),
        "drive" => "Drive".into(),
        "drivecity" => "City drive".into(),
        "drivefast" => "Highway".into(),
        "combat" => "Combat".into(),
        "console" | "" => "Run".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// Per-part scores from `night.log` exit lines: "... [full] TAG exit=0 ... | MBENCH SCORE 58.8" (older logs: LBENCH).
pub fn parse_part_scores(night_log: &str) -> Vec<(String, Option<f64>)> {
    night_log
        .lines()
        .filter_map(|l| {
            let rest = l.split_once(' ')?.1.strip_prefix("[full] ")?;
            let (tag, tail) = rest.split_once(" exit=")?;
            let score = tail.split_once("MBENCH SCORE ").or_else(|| tail.split_once("LBENCH SCORE ")).and_then(|x| x.1.split_whitespace().next()?.parse::<f64>().ok());
            Some((tag.trim().to_string(), score))
        })
        .collect()
}

/// The score from a part console log ("MBENCH SCORE 70.0"; the older LBENCH prefix reads too), the fallback when night.log has none.
pub fn console_score(console: &str) -> Option<f64> {
    console.lines().find_map(|l| l.trim().strip_prefix("MBENCH SCORE ").or_else(|| l.trim().strip_prefix("LBENCH SCORE "))?.split_whitespace().next()?.parse().ok())
}

/// Geometric mean of the scores that exist (the score scale is geometric: 100 = 60 fps).
pub fn overall_score(scores: &[Option<f64>]) -> Option<f64> {
    let v: Vec<f64> = scores.iter().flatten().copied().filter(|x| *x > 0.0).collect();
    if v.is_empty() {
        return None;
    }
    Some((v.iter().map(|x| x.ln()).sum::<f64>() / v.len() as f64).exp())
}

/// Pick a few seconds from the middle of each measuring window so the clip is
/// about `total` seconds. Windows beyond the video end are dropped; when there
/// are more windows than fit, an even sample is kept.
pub fn plan_segments(parts: &[Part], video_len: f64, total: f64) -> Vec<Segment> {
    let mut wins: Vec<(f64, f64, &Part)> = parts
        .iter()
        .flat_map(|p| p.windows.iter().map(move |w| (p.video_offset + w.start, p.video_offset + w.end, p)))
        .filter(|(s, e, _)| e > s && *s < video_len)
        .map(|(s, e, p)| (s, e.min(video_len), p))
        .collect();
    wins.sort_by(|a, b| a.0.total_cmp(&b.0));
    let fit = ((total / MIN_SEG).floor() as usize).max(1);
    if wins.len() > fit {
        wins = (0..fit).map(|i| wins[i * wins.len() / fit]).collect();
    }
    if wins.is_empty() {
        return Vec::new();
    }
    let per = (total / wins.len() as f64).clamp(MIN_SEG, MAX_SEG);
    wins.iter()
        .map(|(s, e, p)| {
            let len = per.min(e - s);
            Segment { start: s + (e - s - len) / 2.0, len, label: friendly_name(&p.name), score: p.score }
        })
        .collect()
}

/// The ffmpeg filter graph: trim + concat the segments, scale to 720p, logo and title.
pub fn filter_graph(segs: &[Segment], with_logo: bool) -> String {
    let mut g = String::new();
    for (i, s) in segs.iter().enumerate() {
        g.push_str(&format!("[0:v]trim=start={:.2}:end={:.2},setpts=PTS-STARTPTS[v{i}];", s.start, s.start + s.len));
    }
    for i in 0..segs.len() {
        g.push_str(&format!("[v{i}]"));
    }
    g.push_str(&format!("concat=n={}:v=1:a=0,scale=-2:720,format=yuv420p[base];", segs.len()));
    let text = "drawtext=fontfile='C\\:/Windows/Fonts/segoeuib.ttf':text='MEDUSA BENCH':fontsize=30:fontcolor=0xF4EFE6:x=w-tw-230:y=85";
    if with_logo {
        g.push_str("[1:v]crop=iw*0.84:ih*0.84,scale=190:190,colorkey=0x0B0C14:0.22:0.08[lg];[base][lg]overlay=W-w-20:20[ov];");
        g.push_str(&format!("[ov]{text}"));
    } else {
        g.push_str(&format!("[base]{text}"));
    }
    g
}

const FONT_BOLD: &str = "C\\:/Windows/Fonts/segoeuib.ttf";
const FONT_REG: &str = "C\\:/Windows/Fonts/segoeui.ttf";
const INTRO_LEN: f64 = 3.0;
const OUTRO_LEN: f64 = 4.0;
const XFADE: f64 = 0.8;
const MAX_ROWS: usize = 8;

/// Text safe inside a single-quoted drawtext value.
fn esc(t: &str) -> String {
    t.chars().map(|c| if matches!(c, '\'' | ':' | '\\' | '%' | ',' | ';') { ' ' } else { c }).collect()
}

fn fmt_score(s: Option<f64>) -> String {
    s.map_or_else(|| "n/a".to_string(), |v| format!("{v:.1}"))
}

fn text(font: &str, t: &str, size: u32, color: &str, x: &str, y: &str) -> String {
    format!("drawtext=fontfile='{font}':text='{}':fontsize={size}:fontcolor={color}:x={x}:y={y}", esc(t))
}

/// Trailer graph: 3 s intro card, the segments with lower-third labels, a 4 s
/// results card, joined by cross-fades; the output is labelled `[vout]`.
pub fn trailer_graph(segs: &[Segment], with_logo: bool, info: &TrailerInfo) -> String {
    let mut g = String::new();
    for (i, s) in segs.iter().enumerate() {
        g.push_str(&format!("[0:v]trim=start={:.2}:end={:.2},setpts=PTS-STARTPTS,scale=1280:720,fps=30,format=yuv420p", s.start, s.start + s.len));
        if !s.label.is_empty() {
            let line = match s.score {
                Some(v) => format!("{}   -   Score {v:.1}", s.label),
                None => s.label.clone(),
            };
            let end = (s.len - 0.4).max(0.5);
            g.push_str(&format!(
                ",{}:box=1:boxcolor=0x0B0C14@0.62:boxborderw=12:enable='between(t,0.4,{end:.2})'",
                text(FONT_BOLD, &line, 26, "0xF4EFE6", "36", "h-84")
            ));
        }
        g.push_str(&format!("[v{i}];"));
    }
    for i in 0..segs.len() {
        g.push_str(&format!("[v{i}]"));
    }
    let main_len: f64 = segs.iter().map(|s| s.len).sum();
    g.push_str(&format!("concat=n={}:v=1:a=0[m0];", segs.len()));
    let brand = text(FONT_BOLD, "MEDUSA BENCH", 30, "0xF4EFE6", "w-tw-230", "85");
    if with_logo {
        let key = "colorkey=0x0B0C14:0.22:0.08";
        g.push_str(&format!("[1:v]crop=iw*0.84:ih*0.84,split=2[lc1][lc2];[lc1]scale=190:190,{key}[lg];[lc2]scale=300:300,{key}[lgb];"));
        g.push_str(&format!("[m0][lg]overlay=W-w-20:20[m1];[m1]{brand}[main];"));
    } else {
        g.push_str(&format!("[m0]{brand}[main];"));
    }
    // intro card
    g.push_str(&format!("color=c=0x0B0C14:s=1280x720:d={INTRO_LEN}:r=30,format=yuv420p[ib];"));
    let intro_src = if with_logo {
        g.push_str("[ib][lgb]overlay=(W-w)/2:90[ibl];");
        "[ibl]"
    } else {
        "[ib]"
    };
    g.push_str(&format!(
        "{intro_src}{},{},fade=t=in:st=0:d=1[intro];",
        text(FONT_BOLD, "MEDUSA BENCH", 64, "0xF4EFE6", "(w-tw)/2", "420"),
        text(FONT_REG, "Automated GTA VI PC benchmark", 28, "0xB8B4A8", "(w-tw)/2", "510"),
    ));
    // outro card
    g.push_str(&format!("color=c=0x0B0C14:s=1280x720:d={OUTRO_LEN}:r=30,format=yuv420p,"));
    g.push_str(&text(FONT_BOLD, "RESULTS", 40, "0xE8C26A", "(w-tw)/2", "70"));
    let mut y = 150;
    for (name, score) in info.rows.iter().take(MAX_ROWS) {
        g.push_str(&format!(",{}", text(FONT_REG, name, 30, "0xF4EFE6", "400", &y.to_string())));
        g.push_str(&format!(",{}", text(FONT_BOLD, &fmt_score(*score), 30, "0xF4EFE6", "880-tw", &y.to_string())));
        y += 44;
    }
    if let Some(o) = info.overall {
        y += 20;
        g.push_str(&format!(",{}", text(FONT_BOLD, "Overall", 38, "0xE8C26A", "400", &y.to_string())));
        g.push_str(&format!(",{}", text(FONT_BOLD, &fmt_score(Some(o)), 38, "0xE8C26A", "880-tw", &y.to_string())));
    }
    g.push_str(&format!(",{}", text(FONT_REG, "100 = 60 fps", 28, "0xB8B4A8", "(w-tw)/2", "h-100")));
    g.push_str(&format!(",fade=t=out:st={:.2}:d=1.2[outro];", OUTRO_LEN - 1.2));
    let off1 = INTRO_LEN - XFADE;
    let off2 = INTRO_LEN + main_len - 2.0 * XFADE;
    g.push_str("[intro]settb=1/30[ti];[main]settb=1/30[tm];[outro]settb=1/30[to];");
    g.push_str(&format!(
        "[ti][tm]xfade=transition=fade:duration={XFADE}:offset={off1:.2}[a];[a][to]xfade=transition=fade:duration={XFADE}:offset={off2:.2}[vout]"
    ));
    g
}

pub struct RenderJob<'a> {
    pub video: &'a Path,
    pub logo: Option<&'a Path>,
    pub out: &'a Path,
    pub segments: &'a [Segment],
    /// Present for `--trailer`: intro/outro cards and lower thirds.
    pub trailer: Option<&'a TrailerInfo>,
}

/// The video tool behind a trait so planning is testable without ffmpeg.
pub trait Clipper {
    fn duration(&self, video: &Path) -> Result<f64, String>;
    fn render(&self, job: &RenderJob) -> Result<(), String>;
}

pub struct Ffmpeg;

fn parse_duration(stderr: &str) -> Option<f64> {
    let d = stderr.split("Duration:").nth(1)?.trim_start().split(',').next()?;
    parse_clock(d.trim())
}

impl Clipper for Ffmpeg {
    fn duration(&self, video: &Path) -> Result<f64, String> {
        let o = Command::new("ffmpeg")
            .args(["-hide_banner", "-i"])
            .arg(video)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run ffmpeg (is it on PATH?): {e}"))?;
        parse_duration(&String::from_utf8_lossy(&o.stderr)).ok_or_else(|| "ffmpeg did not report a video duration".to_string())
    }

    fn render(&self, job: &RenderJob) -> Result<(), String> {
        let mut c = Command::new("ffmpeg");
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(job.video);
        if let Some(l) = job.logo {
            c.arg("-i").arg(l);
        }
        match job.trailer {
            Some(info) => c.args(["-filter_complex", &trailer_graph(job.segments, job.logo.is_some(), info), "-map", "[vout]"]),
            None => c.args(["-filter_complex", &filter_graph(job.segments, job.logo.is_some())]),
        };
        c.args(["-c:v", "libx264", "-crf", "26", "-preset", "medium", "-pix_fmt", "yuv420p", "-color_range", "tv", "-profile:v", "high", "-an", "-movflags", "+faststart"]).arg(job.out).stdin(Stdio::null());
        let st = c.status().map_err(|e| format!("cannot run ffmpeg (is it on PATH?): {e}"))?;
        if st.success() {
            Ok(())
        } else {
            Err(format!("ffmpeg failed ({st})"))
        }
    }
}

pub struct Args {
    pub dir: PathBuf,
    pub out: Option<PathBuf>,
    pub len: f64,
    pub video: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    /// Add the intro card, scene lower thirds and the results outro.
    pub trailer: bool,
}

fn newest_video(dir: &Path) -> Option<PathBuf> {
    [dir.join("rec"), dir.to_path_buf()]
        .iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("mkv" | "mp4")))
        .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().contains("clip")))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .max()
        .map(|x| x.1)
}

fn default_logo() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().take(7).flat_map(|a| [a.join("brand").join("logo-trinacria-v1.jpg"), a.join("logo-trinacria-v1.jpg")]).find(|p| p.is_file())
}

/// The plan from the folder's texts: night.log, (tag, console text) pairs, the video length;
/// also the per-part scores for the trailer's outro.
pub fn plan_clip(night: &str, consoles: &[(String, String)], video_len: f64, len: f64) -> Result<(Vec<Segment>, TrailerInfo), String> {
    let mut starts = parse_part_starts(night);
    let windows: Vec<(String, Vec<Window>)> = consoles.iter().map(|(t, c)| (t.clone(), parse_windows(c))).collect();
    if starts.is_empty() {
        if let Some((t, _)) = consoles.iter().find(|(t, _)| t == "console") {
            starts.push((t.clone(), 0.0));
        }
    }
    // Several sessions can share one night.log: keep the last session (same tag letter as the last part).
    if let Some(letter) = starts.last().and_then(|s| s.0.chars().next()) {
        let from = starts.iter().rposition(|s| !s.0.starts_with(letter)).map_or(0, |i| i + 1);
        starts.drain(..from);
    }
    let mut parts = place_parts(&starts, &windows, 1.0);
    let night_scores = parse_part_scores(night);
    for p in &mut parts {
        p.score = night_scores
            .iter()
            .rev()
            .find(|(t, _)| *t == p.name)
            .and_then(|x| x.1)
            .or_else(|| consoles.iter().find(|(t, _)| *t == p.name).and_then(|(_, c)| console_score(c)));
    }
    let info = TrailerInfo {
        rows: parts.iter().map(|p| (friendly_name(&p.name), p.score)).collect(),
        overall: overall_score(&parts.iter().map(|p| p.score).collect::<Vec<_>>()),
    };
    if parts.is_empty() {
        return Err("no part console logs matched night.log part starts".into());
    }
    let segs = plan_segments(&parts, video_len, len);
    if segs.is_empty() {
        return Err("no measuring windows fall inside the recording".into());
    }
    Ok((segs, info))
}

/// Read the folder, plan and render. Returns the output path and the segments used.
pub fn make_clip(args: &Args, tool: &dyn Clipper) -> Result<(PathBuf, Vec<Segment>), String> {
    let dir = &args.dir;
    let video = args.video.clone().or_else(|| newest_video(dir)).ok_or("no .mkv/.mp4 recording found (looked in the folder and its rec\\ subfolder)")?;
    let night = fs::read_to_string(dir.join("night.log")).unwrap_or_default();
    let mut consoles: Vec<(String, String)> = Vec::new();
    for e in fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(tag) = name.strip_suffix(".console.txt") {
            consoles.push((tag.to_string(), fs::read_to_string(e.path()).map_err(|e| e.to_string())?));
        }
    }
    if let Ok(text) = fs::read_to_string(dir.join("console.txt")) {
        consoles.push(("console".into(), text));
    }
    let (segs, info) = plan_clip(&night, &consoles, tool.duration(&video)?, args.len)?;
    let out =
        args.out.clone().unwrap_or_else(|| video.with_file_name(format!("{}-clip.mp4", video.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default())));
    let logo = args.logo.clone().or_else(default_logo);
    tool.render(&RenderJob { video: &video, logo: logo.as_deref(), out: &out, segments: &segs, trailer: args.trailer.then_some(&info) })?;
    Ok((out, segs))
}

pub fn run(args: Args) -> ExitCode {
    match make_clip(&args, &Ffmpeg) {
        Ok((out, segs)) => {
            let total: f64 = segs.iter().map(|s| s.len).sum();
            println!("clip: {} ({} segments, {:.0}s)", out.display(), segs.len(), total);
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

    const CONSOLE: &str = "warning: x\n[3:00] launch 1/1 scene 1/2 Settling 10%\n[3:03] launch 1/1 scene 1/2 Measuring 15%\n[4:03] launch 1/1 scene 2/2 Loading scene 40% | window 1 measured\n[4:56] launch 1/1 scene 2/2 Measuring 54% | window 1 measured\n";

    #[test]
    fn windows_from_console() {
        let w = parse_windows(CONSOLE);
        assert_eq!(w[0], Window { start: 183.0, end: 243.0 });
        assert_eq!(w[1].start, 296.0);
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn part_starts_and_placement() {
        let log = "16:06:52 [full] k1-a start\n16:17:55 [full] k1-a exit=0\n16:18:11 [full] k2-b start\n";
        let s = parse_part_starts(log);
        assert_eq!(s.len(), 2);
        let p = place_parts(&s, &[("k2-b".into(), vec![]), ("k1-a".into(), vec![])], 1.0);
        assert_eq!(p[0].video_offset, 1.0);
        assert_eq!(p[1].video_offset, 1.0 + 11.0 * 60.0 + 19.0);
    }

    fn part(off: f64, ws: &[(f64, f64)]) -> Part {
        Part { name: "p".into(), video_offset: off, windows: ws.iter().map(|&(start, end)| Window { start, end }).collect(), score: None }
    }

    #[test]
    fn segments_centered_and_sized() {
        let s = plan_segments(&[part(100.0, &[(10.0, 70.0), (100.0, 160.0)])], 1000.0, 20.0);
        assert_eq!((s[0].start, s[0].len, s[1].start, s[1].len, s.len()), (135.0, 10.0, 225.0, 10.0, 2));
    }

    #[test]
    fn segments_clamped_dropped_and_sampled() {
        // second window starts past the video end and is dropped
        let s = plan_segments(&[part(0.0, &[(10.0, 20.0), (500.0, 560.0)])], 100.0, 60.0);
        assert_eq!((s.len(), s[0].start, s[0].len), (1, 10.0, 10.0));
        // short window shorter than the share
        let s = plan_segments(&[part(0.0, &[(0.0, 3.0)])], 100.0, 60.0);
        assert_eq!(s[0].len, 3.0);
        // many windows: even sample of total/2 = 5 windows
        let ws: Vec<(f64, f64)> = (0..20).map(|i| (i as f64 * 20.0, i as f64 * 20.0 + 10.0)).collect();
        assert_eq!(plan_segments(&[part(0.0, &ws)], 1000.0, 10.0).len(), 5);
        assert!(plan_segments(&[], 100.0, 60.0).is_empty());
    }

    #[test]
    fn graph_has_all_pieces() {
        let g = filter_graph(&[seg(1.0, 2.0, "Drive", None), seg(5.0, 2.0, "", None)], true);
        assert!(g.contains("concat=n=2"));
        assert!(g.contains("colorkey=0x0B0C14:0.22:0.08"));
        assert!(g.contains("MEDUSA BENCH"));
        assert!(g.contains("trim=start=5.00:end=7.00"));
        assert!(!filter_graph(&[seg(0.0, 1.0, "", None)], false).contains("colorkey"));
    }

    fn seg(start: f64, len: f64, label: &str, score: Option<f64>) -> Segment {
        Segment { start, len, label: label.into(), score }
    }

    #[test]
    fn friendly_names_are_plain() {
        assert_eq!(friendly_name("m1-flights"), "Flights");
        assert_eq!(friendly_name("m3-drivecity"), "City drive");
        assert_eq!(friendly_name("m4-drivefast"), "Highway");
        assert_eq!(friendly_name("k5-combat"), "Combat");
        assert_eq!(friendly_name("console"), "Run");
        assert_eq!(friendly_name("x1-hills"), "Hills");
    }

    #[test]
    fn scores_from_night_log_and_console() {
        let log = "17:14:18 [full] m1-flights exit=0 pack run: VALID | LBENCH SCORE 58.8\n17:36:26 [full] m5-combat exit=0 pack run: VALID | LBENCH SCORE none (NO_VALID_WINDOWS)\n17:03:25 [full] m1-flights start\n";
        assert_eq!(parse_part_scores(log), vec![("m1-flights".to_string(), Some(58.8)), ("m5-combat".to_string(), None)]);
        assert_eq!(console_score("x\nLBENCH SCORE 70.0\n100 = 60 fps"), Some(70.0));
        assert_eq!(console_score("x\nMBENCH SCORE 71.5\n100 = 60 fps"), Some(71.5));
        let mixed = "17:14:18 [full] m1-flights exit=0 x | MBENCH SCORE 60.1\n17:20:00 [full] m2-drivecity exit=0 x | LBENCH SCORE 55.0\n";
        assert_eq!(parse_part_scores(mixed), vec![("m1-flights".to_string(), Some(60.1)), ("m2-drivecity".to_string(), Some(55.0))]);
        assert_eq!(console_score("nothing"), None);
        let o = overall_score(&[Some(50.0), None, Some(200.0)]).unwrap();
        assert!((o - 100.0).abs() < 1e-9);
        assert_eq!(overall_score(&[None]), None);
    }

    #[test]
    fn trailer_plan_carries_labels_and_scores() {
        let night = "10:00:00 [full] m1-flights start\n10:05:00 [full] m1-flights exit=0 x | LBENCH SCORE 58.8\n10:05:10 [full] m2-drivecity start\n";
        let consoles = vec![("m1-flights".to_string(), CONSOLE.to_string()), ("m2-drivecity".to_string(), format!("{CONSOLE}LBENCH SCORE 53.5\n"))];
        let (segs, info) = plan_clip(night, &consoles, 2000.0, 40.0).unwrap();
        assert_eq!((segs[0].label.as_str(), segs[0].score), ("Flights", Some(58.8)));
        assert_eq!(segs.last().unwrap().label, "City drive");
        assert_eq!(info.rows, vec![("Flights".to_string(), Some(58.8)), ("City drive".to_string(), Some(53.5))]);
        assert!(info.overall.unwrap() > 53.5 && info.overall.unwrap() < 58.8);
    }

    #[test]
    fn trailer_graph_has_cards_labels_and_fades() {
        let info = TrailerInfo { rows: vec![("Flights".into(), Some(58.8)), ("Combat".into(), None)], overall: Some(58.8) };
        let g = trailer_graph(&[seg(1.0, 5.0, "City drive", Some(53.5)), seg(9.0, 5.0, "Combat", None)], true, &info);
        assert!(g.contains("text='City drive   -   Score 53.5'"));
        assert!(g.contains("text='Combat'") && g.contains("enable='between(t,0.4,4.60)'"));
        assert!(g.contains("text='Automated GTA VI PC benchmark'") && g.contains("fade=t=in:st=0:d=1[intro]"));
        assert!(g.contains("text='100 = 60 fps'") && g.contains("fade=t=out:st=2.80:d=1.2[outro]"));
        assert!(g.contains("text='58.8'") && g.contains("text='n/a'") && g.contains("text='Overall'"));
        assert!(g.contains("colorkey=0x0B0C14:0.22:0.08") && g.contains("segoeui.ttf") && g.contains("segoeuib.ttf"));
        // 3 s intro, 10 s of gameplay, 0.8 s cross-fades
        assert!(g.contains("offset=2.20[a]") && g.contains("offset=11.40[vout]"));
        assert!(g.ends_with("[vout]"));
        assert!(!trailer_graph(&[seg(0.0, 2.0, "", None)], false, &info).contains("colorkey"));
        assert_eq!(esc("a:b,c'd"), "a b c d");
    }

    #[test]
    fn duration_parse() {
        assert_eq!(parse_duration("  Duration: 00:10:05.40, start: 0.0"), Some(605.4));
    }

    #[test]
    fn plan_clip_uses_the_last_session_only() {
        let night = "10:00:00 [full] a1-x start\n10:10:00 [full] a1-x exit=0\n11:00:00 [full] k1-x start\n11:05:00 [full] k2-y start\n";
        let consoles = vec![("a1-x".to_string(), CONSOLE.to_string()), ("k1-x".to_string(), CONSOLE.to_string()), ("k2-y".to_string(), CONSOLE.to_string())];
        let segs = plan_clip(night, &consoles, 2000.0, 40.0).unwrap().0;
        assert_eq!(segs.len(), 4, "k1 and k2 give two windows each; a1 is another session");
        assert!(segs[0].start > 180.0 && segs[2].start > 300.0 + 180.0);
        assert!(plan_clip(night, &consoles, 100.0, 40.0).is_err(), "windows start after the recording ends");
        assert!(plan_clip("", &[], 100.0, 40.0).is_err());
        let single = plan_clip("", &[("console".to_string(), CONSOLE.to_string())], 2000.0, 40.0).unwrap().0;
        assert_eq!(single.len(), 2);
    }
}
