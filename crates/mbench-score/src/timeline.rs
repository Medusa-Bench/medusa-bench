// SPDX-License-Identifier: GPL-3.0-or-later
//! T6 overlay timeline: what the launcher's progress strip showed, and when.
//! The strip is a separate topmost window, so a game-window capture (OBS game
//! capture, most recorders) never contains it. The launcher therefore logs every
//! change of the strip as one JSON line (UTC epoch ms, text, percent), and
//! `mbench overlay-burn` draws the strip into a recording afterwards from that
//! log (ASS subtitles through ffmpeg). Pure: no file, no ffmpeg here.

use serde::{Deserialize, Serialize};

/// One state of the strip. An empty `line` means the strip was hidden.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub t: u64,
    pub line: String,
    pub pct: u32,
}

const LINE_MAX: usize = 200;
const ENTRIES_MAX: usize = 200_000;

/// Remembers the last state so only changes are logged.
#[derive(Default)]
pub struct Recorder {
    last: Option<(String, u32)>,
}

impl Recorder {
    /// The JSON line to append for this state, or `None` when it equals the last one.
    pub fn note(&mut self, t_ms: u64, line: &str, pct: u32) -> Option<String> {
        let line: String = line.chars().filter(|c| !c.is_control()).take(LINE_MAX).collect();
        let pct = pct.min(100);
        if self.last.as_ref().is_some_and(|(l, p)| *l == line && *p == pct) {
            return None;
        }
        self.last = Some((line.clone(), pct));
        Some(serde_json::to_string(&Entry { t: t_ms, line, pct }).expect("serialize") + "\n")
    }

    /// The strip went away (a hide is an entry with no text).
    pub fn hidden(&mut self, t_ms: u64) -> Option<String> {
        if self.last.as_ref().is_none_or(|(l, _)| l.is_empty()) {
            return None;
        }
        self.note(t_ms, "", 0)
    }
}

/// Parse a timeline file: bad lines are skipped, entries sorted by time and capped.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut v: Vec<Entry> = text.lines().filter_map(|l| serde_json::from_str::<Entry>(l.trim_start_matches('\u{feff}')).ok()).take(ENTRIES_MAX).collect();
    for e in &mut v {
        e.pct = e.pct.min(100);
        e.line = e.line.chars().filter(|c| !c.is_control()).take(LINE_MAX).collect();
    }
    v.sort_by_key(|e| e.t);
    v
}

fn ass_time(s: f64) -> String {
    let cs = (s.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

/// ASS escapes: braces would open an override block, a backslash starts one.
fn ass_text(s: &str) -> String {
    s.replace('\\', "/").replace('{', "(").replace('}', ")")
}

/// The live strip dimensions in logical px (kept in step with the launcher
/// overlay: `WIDTH` 580, `HEIGHT` 60, 16 px text, 42 px logo, 6 px bar).
const LIVE_W: f64 = 580.0;
const LIVE_H: f64 = 60.0;
const LIVE_FONT: f64 = 16.0;
const LIVE_BAR_X: f64 = 12.0;
const LIVE_BAR_H: f64 = 6.0;
/// The launcher's strip is drawn at 125 % of its logical size in recordings.
const LIVE_SCALE: f64 = 1.25;

/// Layout of the burned strip in video pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BurnLayout {
    x0: f64,
    y0: f64,
    bw: f64,
    bh: f64,
    font: f64,
    pad: f64,
    bar_inset: f64,
    bar_h: f64,
}

/// Conservative text width in em units for Segoe UI semibold: the burn has no
/// font metrics, so this over-estimates a line rather than letting it overflow.
fn text_em(s: &str) -> f64 {
    let mut em = 0.0f64;
    for c in s.chars() {
        em += match c {
            ' ' => 0.32,
            'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => 0.32,
            'm' | 'w' | 'M' | 'W' => 0.86,
            '0'..='9' | 'A'..='Z' | '%' | '~' | '#' | '@' | '&' => 0.66,
            'a'..='z' => 0.54,
            _ => 0.60,
        };
    }
    em
}

/// Fits the burned strip to the longest line (`max_em` em units): it widens to
/// the live strip's 580 x 60 logical size (scaled 1.25 against 1080p), widens
/// further for a long line, and shrinks the font only when the video is too
/// narrow, keeping the box inside the frame.
fn burn_layout(max_em: f64, w: u32, h: u32) -> BurnLayout {
    let k = f64::from(h.max(1)) / 1080.0;
    let s = LIVE_SCALE * k;
    let pad = (14.0 * s).ceil().max(2.0);
    let margin = (12.0 * k).round().max(0.0);
    let max_bw = (f64::from(w) - 2.0 * margin).max(1.0);
    let default_bw = (LIVE_W * s).round().max(pad * 2.0 + 8.0);
    let base_font = (LIVE_FONT * s).round().max(8.0);
    let needed = (max_em * base_font + 2.0 * pad).ceil();
    let bw = default_bw.max(needed).min(max_bw).max(1.0);
    let avail = (bw - 2.0 * pad).max(1.0);
    let mut font = base_font;
    if max_em * font > avail {
        font = (avail / max_em).floor().clamp(8.0, base_font);
    }
    let bh = (LIVE_H * s).round().max(font + 4.0);
    let bar_h = (LIVE_BAR_H * s).round().max(2.0).min(bh / 2.0);
    let bar_inset = (LIVE_BAR_X * s).round().min(bw / 4.0);
    let x0 = ((f64::from(w) - bw) / 2.0).max(0.0);
    let y0 = (10.0 * k).round();
    BurnLayout { x0, y0, bw, bh, font, pad, bar_inset, bar_h }
}

/// The strip as subtitles for a `w` x `h` video that starts at `video_start_ms`
/// (UTC epoch ms) and lasts `video_len_s`. Layout follows the live strip: a
/// dark bar at the top centre sized from the live 580 x 60 logical strip
/// (scaled against 1080p), widened or font-shrunk to fit the longest line so
/// the new longer line never overflows it, one line of text and a thin
/// progress bar inset along its bottom edge. Each state is shown until the
/// next one (at most 3 s when nothing follows).
pub fn to_ass(entries: &[Entry], video_start_ms: u64, video_len_s: f64, w: u32, h: u32) -> String {
    let max_em = entries.iter().filter(|e| !e.line.is_empty()).map(|e| text_em(&e.line)).fold(0.0f64, f64::max);
    let l = burn_layout(max_em, w, h);
    let font = l.font;
    let mut o = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Txt,Segoe UI,{font:.0},&H00F0F0F0,&H00F0F0F0,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,5,0,0,0,1\nStyle: Box,Segoe UI,10,&H00101214,&H00101214,&H00101214,&H00101214,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );
    let rect = |l: f64, t: f64, r: f64, b: f64| format!("m {l:.0} {t:.0} l {r:.0} {t:.0} {r:.0} {b:.0} {l:.0} {b:.0}");
    let bar_w = (l.bw - 2.0 * l.bar_inset).max(1.0);
    let bar_x = l.x0 + l.bar_inset;
    for (i, e) in entries.iter().enumerate() {
        if e.line.is_empty() || e.t < video_start_ms.saturating_sub(5_000) {
            continue;
        }
        let start = (e.t as f64 - video_start_ms as f64) / 1000.0;
        let end = entries.get(i + 1).map_or(start + 3.0, |n| ((n.t as f64 - video_start_ms as f64) / 1000.0).min(start + 30.0));
        let (start, end) = (start.max(0.0), end.min(video_len_s));
        if end <= start {
            continue;
        }
        let (s, t) = (ass_time(start), ass_time(end));
        let fill = bar_w * f64::from(e.pct.min(100)) / 100.0;
        // Background (alpha 0x38 = ~78 % opaque, like the strip's 200/255).
        o.push_str(&format!("Dialogue: 0,{s},{t},Box,,0,0,0,,{{\\pos(0,0)\\1a&H38&\\p1}}{}{{\\p0}}\n", rect(l.x0, l.y0, l.x0 + l.bw, l.y0 + l.bh)));
        // Progress along the bottom edge, inset like the live strip.
        o.push_str(&format!(
            "Dialogue: 1,{s},{t},Box,,0,0,0,,{{\\pos(0,0)\\1c&H5AC83C&\\1a&H00&\\p1}}{}{{\\p0}}\n",
            rect(bar_x, l.y0 + l.bh - l.bar_h, bar_x + fill, l.y0 + l.bh)
        ));
        // The text, centred in the bar above the progress line.
        o.push_str(&format!("Dialogue: 2,{s},{t},Txt,,0,0,0,,{{\\pos({:.0},{:.0})}}{}\n", l.x0 + l.bw / 2.0, l.y0 + (l.bh - l.bar_h) / 2.0, ass_text(&e.line)));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_logs_changes_only() {
        let mut r = Recorder::default();
        let a = r.note(1000, "Scene 1/4   10%   ETA 5:00   elapsed 0:10", 10).unwrap();
        assert!(a.ends_with('\n') && a.contains("\"t\":1000"));
        assert!(r.note(1500, "Scene 1/4   10%   ETA 5:00   elapsed 0:10", 10).is_none(), "same state, no line");
        assert!(r.note(2000, "Scene 1/4   11%   ETA 5:00   elapsed 0:11", 11).is_some());
        assert!(r.hidden(3000).is_some() && r.hidden(3100).is_none(), "one hide entry");
        assert!(r.note(4000, "x", 500).unwrap().contains("\"pct\":100"), "percent clamped");
    }

    #[test]
    fn parse_skips_junk_and_sorts() {
        let t = "{\"t\":2000,\"line\":\"b\",\"pct\":5}\nnot json\n{\"t\":1000,\"line\":\"a\\u0007\",\"pct\":900}\n";
        let v = parse(t);
        assert_eq!(v, vec![Entry { t: 1000, line: "a".into(), pct: 100 }, Entry { t: 2000, line: "b".into(), pct: 5 }]);
    }

    /// Parses the first `m l t l r t r b l b` rectangle of an ASS Dialogue line.
    fn dialogue_rect(ass: &str, layer: &str) -> (f64, f64, f64, f64) {
        let line = ass.lines().find(|l| l.starts_with(&format!("Dialogue: {layer},"))).expect("dialogue layer");
        let after = line.split("}m ").nth(1).expect("rectangle");
        let nums: Vec<f64> = after.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
        (nums[0], nums[1], nums[2], nums[5])
    }

    #[test]
    fn ass_has_bar_text_and_timing() {
        let e = vec![Entry { t: 11_000, line: "Scene 2/4 {x} 50%".into(), pct: 50 }, Entry { t: 12_500, line: String::new(), pct: 0 }, Entry { t: 4_000, line: "before the video".into(), pct: 1 }];
        let mut e = e;
        e.sort_by_key(|x| x.t);
        let a = to_ass(&e, 10_000, 60.0, 1920, 1080);
        assert!(a.contains("PlayResX: 1920") && a.contains("PlayResY: 1080"));
        // Shown from 1.00 s to the hide at 2.50 s.
        assert!(a.contains("Dialogue: 2,0:00:01.00,0:00:02.50,Txt"), "{a}");
        assert!(a.contains("Scene 2/4 (x) 50%"), "braces cannot open an override");
        assert!(!a.contains("before the video"), "entries before the recording are dropped");
        // The box is centred, inside the frame, and 50 % fills half the inset bar.
        let max_em = text_em("Scene 2/4 {x} 50%");
        let l = burn_layout(max_em, 1920, 1080);
        let (bl, bt, br, bb) = dialogue_rect(&a, "0");
        assert!(((bl + br) / 2.0 - 960.0).abs() <= 1.0, "box centred: {a}");
        assert!(bl >= 0.0 && br <= 1920.0 && bt >= 0.0 && bb <= 1080.0, "box inside frame: {a}");
        let (pl, pt, pr, pb) = dialogue_rect(&a, "1");
        let bar_x = l.x0 + l.bar_inset;
        let bar_w = l.bw - 2.0 * l.bar_inset;
        assert!((pl - bar_x).abs() <= 1.0, "bar starts at the inset: {pl} vs {bar_x}");
        assert!((pr - (bar_x + bar_w * 0.5)).abs() <= 1.0, "50 % fills half the bar");
        assert!((pb - bb).abs() <= 1.0 && ((bb - pt) - l.bar_h).abs() <= 1.0, "progress sits along the bottom edge");
        // A state after the video's end is cut; a last state lasts 3 s.
        let b = to_ass(&[Entry { t: 69_000, line: "late".into(), pct: 0 }, Entry { t: 20_000, line: "mid".into(), pct: 0 }], 10_000, 60.0, 1280, 720);
        assert!(!b.contains("late") || b.contains("0:00:59"), "clamped to the video length");
        assert_eq!(ass_time(3661.5), "1:01:01.50");
    }

    #[test]
    fn burn_layout_fits_the_new_longer_strip_line() {
        let new_line = "Part 1/4   Scene 3/6   Waiting for world   ETA ~12:34   elapsed 7:12";
        for (w, h) in [(1920u32, 1080u32), (2560, 1440), (1280, 720)] {
            let e = vec![Entry { t: 1_000, line: new_line.into(), pct: 42 }];
            let a = to_ass(&e, 0, 10.0, w, h);
            assert!(a.contains(new_line), "text kept intact: {a}");
            let l = burn_layout(text_em(new_line), w, h);
            assert!(l.x0 >= 0.0 && l.x0 + l.bw <= f64::from(w) + 1.0, "box inside {w}x{h}: {l:?}");
            assert!(text_em(new_line) * l.font <= l.bw - 2.0 * l.pad + 0.5, "new line fits its box at {w}x{h}: {l:?}");
            assert!(l.font >= 8.0);
            // The live 580 logical strip at 1.25 is 725 px at 1080p, wider than the old 600 px box.
            if h == 1080 {
                assert!(l.bw >= 700.0, "box widened from 600 px: {l:?}");
                assert!(l.bh >= 74.0, "box matches the taller strip: {l:?}");
            }
        }
        // A worst-case 200-character line (the parser cap) still fits inside a 1080p frame.
        let long: String = "Part 1/4   Scene 3/6   Measuring   99%   ETA ~59:59   elapsed 59:59   ".chars().cycle().take(200).collect();
        let l = burn_layout(text_em(&long), 1920, 1080);
        let base = burn_layout(0.0, 1920, 1080);
        assert!(l.x0 >= 0.0 && l.x0 + l.bw <= 1920.0, "long line box inside frame: {l:?}");
        assert!(text_em(&long) * l.font <= l.bw - 2.0 * l.pad + 0.5, "long line fits by shrinking the font: {l:?}");
        assert!(l.font >= 8.0 && l.font <= base.font, "font shrinks, never grows: {l:?}");
        let a = to_ass(&[Entry { t: 0, line: long.clone(), pct: 99 }], 0, 10.0, 1920, 1080);
        assert!(a.contains(&long) && a.contains(&format!("Style: Txt,Segoe UI,{:.0}", l.font)));
    }
}
