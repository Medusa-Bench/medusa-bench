// SPDX-License-Identifier: GPL-3.0-or-later
//! Untrusted child output (SECUI-7). The child is `mbench pack run`; its
//! stderr carries `progress::plain_line` lines and its stdout the run summary
//! and results card. Nothing here trusts the bytes: lines are capped, decoded
//! lossily, matched against an anchored grammar and only re-rendered values
//! are ever shown. Child output is never logged and never written anywhere.

use std::io::Read;

pub const MAX_LINE: usize = 4096;
pub const MAX_STDOUT: usize = 64 * 1024;
pub const MAX_EVENT: usize = 80;

/// The stage words of `mbench`'s progress module (closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    StartingGame,
    LoadingWorld,
    WaitingForWorld,
    LoadingScene,
    MovingToScene,
    Settling,
    Measuring,
    CleaningUp,
    Done,
    Refused,
    Working,
}

/// Every stage with the word the child prints. Longest words first where one
/// is a prefix of another does not occur; matching is exact up to a space.
pub const STAGES: [(Stage, &str); 11] = [
    (Stage::StartingGame, "Starting game"),
    (Stage::LoadingWorld, "Loading world"),
    (Stage::WaitingForWorld, "Waiting for world to settle"),
    (Stage::LoadingScene, "Loading scene"),
    (Stage::MovingToScene, "Moving to scene"),
    (Stage::Settling, "Settling"),
    (Stage::Measuring, "Measuring"),
    (Stage::CleaningUp, "Cleaning up"),
    (Stage::Done, "Done"),
    (Stage::Refused, "Refused"),
    (Stage::Working, "working..."),
];

impl Stage {
    /// Plain words for the window.
    pub fn plain(self) -> &'static str {
        match self {
            Stage::StartingGame => "Starting the game",
            Stage::LoadingWorld => "Loading the world",
            Stage::WaitingForWorld => "Waiting for the world to settle",
            Stage::LoadingScene => "Loading the scene",
            Stage::MovingToScene => "Moving to the scene",
            Stage::Settling => "Settling",
            Stage::Measuring => "Measuring",
            Stage::CleaningUp => "Cleaning up",
            Stage::Done => "Done",
            Stage::Refused => "Refused",
            Stage::Working => "Working",
        }
    }

    /// Known duration of the stage in ms: settle 60 s, window 60 s,
    /// prestream 2 s, arrive cap 120 s; the rest are indeterminate.
    pub fn known_ms(self) -> Option<u64> {
        match self {
            Stage::Settling => Some(60_000),
            Stage::Measuring => Some(60_000),
            Stage::LoadingScene => Some(2_000),
            Stage::MovingToScene => Some(120_000),
            _ => None,
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Stage::Done | Stage::Refused)
    }
}

/// One parsed progress line, every field re-rendered from digits and the
/// closed stage table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub elapsed_s: u32,
    pub launch: (u32, u32),
    pub scene: (Option<u32>, Option<u32>),
    pub stage: Stage,
    pub pct: u32,
    pub event: Option<String>,
}

/// Facts to keep out of anything shown.
#[derive(Debug, Clone, Default)]
pub struct Sensitive {
    /// The user name, lower-cased (only when at least 3 characters).
    pub user: Option<String>,
}

impl Sensitive {
    /// From the process environment (the value is never printed or logged).
    pub fn from_env() -> Sensitive {
        let user = std::env::var("USERNAME").ok().map(|u| u.to_lowercase()).filter(|u| u.len() >= 3);
        Sensitive { user }
    }

    pub fn hits(&self, text: &str) -> bool {
        if text.contains(":\\") || text.contains("\\\\") {
            return true;
        }
        self.user.as_deref().is_some_and(|u| text.to_lowercase().contains(u))
    }
}

fn digits(s: &str, max_len: usize) -> Option<u32> {
    (!s.is_empty() && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

fn opt_num(s: &str) -> Option<Option<u32>> {
    if s == "-" {
        Some(None)
    } else {
        digits(s, 3).map(Some)
    }
}

fn code(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 40 && b[0].is_ascii_uppercase() && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

/// The closed event grammar of `progress.rs`, re-rendered; `None` when the
/// text is not one of them.
fn closed_event(e: &str) -> Option<String> {
    if e == "log capped" || e == "run ended before END" {
        return Some(e.to_string());
    }
    if let Some(r) = e.strip_prefix("readback mismatch (scene ").and_then(|r| r.strip_suffix(')')) {
        return digits(r, 6).map(|n| format!("readback mismatch (scene {n})"));
    }
    // 0.1.5: "scene N measured" (an older mbench says "window N measured": same words shown).
    if let Some(r) = e.strip_prefix("scene ").or_else(|| e.strip_prefix("window ")).and_then(|r| r.strip_suffix(" measured")) {
        return digits(r, 6).map(|n| format!("scene {n} measured"));
    }
    if let Some(r) = e.strip_prefix("gap ").and_then(|r| r.strip_suffix(" ms")) {
        return digits(r, 9).map(|n| format!("gap {n} ms"));
    }
    if let Some(r) = e.strip_prefix("stall ").and_then(|r| r.strip_suffix(')')) {
        let (ms, sc) = r.split_once(" ms (scene ")?;
        return Some(format!("stall {} ms (scene {})", digits(ms, 9)?, digits(sc, 6)?));
    }
    if let Some(r) = e.strip_prefix("scene ") {
        let (n, c) = r.split_once(" skipped: ")?;
        return (code(c) || c == "?").then(|| format!("scene {} skipped: {c}", digits(n, 6).unwrap_or(0))).filter(|_| digits(n, 6).is_some());
    }
    for k in ["refused", "dormant"] {
        if let Some(c) = e.strip_prefix(k).and_then(|r| r.strip_prefix(": ")) {
            return (code(c) || c == "?").then(|| format!("{k}: {c}"));
        }
    }
    None
}

/// An event text to show: the closed grammar, else printable ASCII up to 80
/// characters that holds nothing sensitive, else `-`.
pub fn event_text(e: &str, sens: &Sensitive) -> String {
    if let Some(c) = closed_event(e) {
        return c;
    }
    if e.len() <= MAX_EVENT && e.bytes().all(|b| (0x20..=0x7e).contains(&b)) && !sens.hits(e) {
        e.to_string()
    } else {
        "-".to_string()
    }
}

/// `[m:ss] launch i/N scene j|-/M|- <stage> <0-100>%[ | <event>]`, anchored.
pub fn progress_line(line: &str, sens: &Sensitive) -> Option<Progress> {
    let rest = line.strip_prefix('[')?;
    let (clock, rest) = rest.split_once("] ")?;
    let (m, s) = clock.split_once(':')?;
    if s.len() != 2 {
        return None;
    }
    let (m, s) = (digits(m, 4)?, digits(s, 2)?);
    if s > 59 {
        return None;
    }
    let rest = rest.strip_prefix("launch ")?;
    let (l, rest) = rest.split_once(' ')?;
    let (li, ln) = l.split_once('/')?;
    let launch = (digits(li, 2)?, digits(ln, 2)?);
    let rest = rest.strip_prefix("scene ")?;
    let (sc, rest) = rest.split_once(' ')?;
    let (sj, sm) = sc.split_once('/')?;
    let scene = (opt_num(sj)?, opt_num(sm)?);
    let (stage, rest) = STAGES.iter().find_map(|(st, w)| rest.strip_prefix(w).and_then(|r| r.strip_prefix(' ')).map(|r| (*st, r)))?;
    let (pct_s, event) = match rest.split_once(' ') {
        Some((p, e)) => (p, Some(e)),
        None => (rest, None),
    };
    let pct = digits(pct_s.strip_suffix('%')?, 3)?;
    if pct > 100 {
        return None;
    }
    let event = match event {
        None => None,
        Some(e) => Some(event_text(e.strip_prefix("| ")?, sens)),
    };
    Some(Progress { elapsed_s: m.checked_mul(60)?.checked_add(s)?, launch, scene, stage, pct, event })
}

/// Where the frame numbers of a HUD line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudSrc {
    /// The PresentMon capture.
    Capture,
    /// The game's own 5 s meter lines.
    GameLog,
    /// No frame source yet.
    #[default]
    None,
}

/// One live HUD line of the child (`hud/1 key=value ...`), every value
/// re-parsed as a bounded number; `None` = unknown (shown as a dash).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HudFrame {
    pub src: HudSrc,
    pub fps: Option<f32>,
    pub ms: Option<f32>,
    pub low1: Option<f32>,
    pub low01: Option<f32>,
    pub longest: Option<f32>,
    pub worst1s: Option<f32>,
    pub gpu: Option<f32>,
    pub prep: Option<f32>,
    pub cpu: Option<f32>,
    /// RAM in use / total, MB.
    pub ram: Option<(f32, f32)>,
    /// VRAM in use / budget, MB.
    pub vram: Option<(f32, f32)>,
    pub shared: Option<f32>,
    pub pipe: Option<f32>,
    /// Frame-time graph: seconds per point and up to 60 points in ms.
    pub ft: Option<(u32, Vec<f32>)>,
}

fn hud_num(s: &str, max: f32) -> Option<f32> {
    if s.is_empty() || s.len() > 12 || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0 && *v <= max)
}

fn hud_pair(s: &str, max: f32) -> Option<(f32, f32)> {
    let (a, b) = s.split_once('/')?;
    Some((hud_num(a, max)?, hud_num(b, max)?))
}

/// `hud/1 ...`: a known version gives the frame (unknown keys are skipped, a
/// bad value is unknown); another version or any other line gives `None` and
/// is ignored, never an error.
pub fn hud_line(line: &str) -> Option<HudFrame> {
    let rest = line.strip_prefix("hud/1 ").or_else(|| (line == "hud/1").then_some(""))?;
    let mut h = HudFrame::default();
    for kv in rest.split(' ').filter(|t| !t.is_empty()).take(40) {
        let Some((k, v)) = kv.split_once('=') else { continue };
        let n = |max: f32| hud_num(v, max);
        match k {
            "src" => {
                h.src = match v {
                    "pm" => HudSrc::Capture,
                    "log" => HudSrc::GameLog,
                    _ => HudSrc::None,
                }
            }
            "fps" => h.fps = n(100_000.0),
            "ms" => h.ms = n(60_000.0),
            "low1" => h.low1 = n(100_000.0),
            "low01" => h.low01 = n(100_000.0),
            "longest" => h.longest = n(60_000.0),
            "worst1s" => h.worst1s = n(100_000.0),
            "gpu" => h.gpu = n(100.0),
            "prep" => h.prep = n(60_000.0),
            "cpu" => h.cpu = n(100.0),
            "ram" => h.ram = hud_pair(v, 1.0e8),
            "vram" => h.vram = hud_pair(v, 1.0e8),
            "shared" => h.shared = n(1.0e8),
            "pipe" => h.pipe = n(1.0e7),
            "ft" => {
                h.ft = v.split_once(':').and_then(|(step, pts)| {
                    let step = digits(step, 2).filter(|s| (1..=60).contains(s))?;
                    let p: Option<Vec<f32>> = pts.split(',').take(60).map(|x| hud_num(x, 60_000.0)).collect();
                    p.filter(|p| !p.is_empty()).map(|p| (step, p))
                })
            }
            _ => {}
        }
    }
    Some(h)
}

/// `^error: ([A-Z][A-Z0-9_]{0,39}):` -> the code only.
pub fn error_code(line: &str) -> Option<String> {
    let r = line.strip_prefix("error: ")?;
    let (c, _) = r.split_once(':')?;
    code(c).then(|| c.to_string())
}

/// uiwire item 3a: the codes of a finished run that get their own launcher
/// card, most specific first. They arrive on the run's `codes: A, B` line
/// (not as an `error:` line), so the card would never show otherwise.
/// Merge (d): GAME_CRASHED_BEFORE_START (its conditions hold) comes before
/// DEVICE_REMOVED_LOADING, so a run that has both shows only the first as its card.
pub const CARD_RUN_CODES: [&str; 8] = ["GAME_CRASHED_BEFORE_START", "GO_FOCUS_PROBE", "RUNNER_CACHE_PATH", "RUNNER_CACHE_NOT_PLAIN", "RUNNER_CACHE_OVERLAP", "GO_FOCUS_TIMEOUT", "WORLD_NOT_REACHED", "DEVICE_REMOVED_LOADING"];

/// `codes: A, B, ...` -> the first [`CARD_RUN_CODES`] entry it lists.
pub fn card_code_of_codes_line(line: &str) -> Option<String> {
    let list: Vec<&str> = line.strip_prefix("codes: ")?.split(", ").map(str::trim).collect();
    CARD_RUN_CODES.iter().find(|c| list.contains(c)).map(|c| c.to_string())
}

/// Results card text for display: printable ASCII and newlines (anything else
/// becomes `?`); withheld (`None`) when it holds a path form or the user name.
pub fn card_text(raw: &[u8], sens: &Sensitive) -> Option<String> {
    let t = String::from_utf8_lossy(raw);
    let clean: String = t
        .chars()
        .filter(|c| *c != '\r')
        .map(|c| match c {
            '\n' => '\n',
            '\t' => ' ',
            c if (' '..='~').contains(&c) => c,
            _ => '?',
        })
        .collect();
    if sens.hits(&clean) {
        return None;
    }
    Some(clean)
}

/// Read `r` line by line with a cap per line: bytes past `max_line` of one
/// line are dropped. Errors end the read quietly (a broken pipe never hurts
/// the run: the child owns its end).
pub fn read_lines<R: Read>(mut r: R, max_line: usize, mut on_line: impl FnMut(&str)) {
    let mut buf = [0u8; 4096];
    let mut cur: Vec<u8> = Vec::new();
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                if cur.last() == Some(&b'\r') {
                    cur.pop();
                }
                on_line(&String::from_utf8_lossy(&cur));
                cur.clear();
            } else if cur.len() < max_line {
                cur.push(b);
            }
        }
    }
    if !cur.is_empty() {
        on_line(&String::from_utf8_lossy(&cur));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(l: &str) -> Option<Progress> {
        progress_line(l, &Sensitive::default())
    }

    #[test]
    fn parses_a_real_line() {
        let r = p("[2:05] launch 1/1 scene 1/2 Settling 31% | scene 1 measured").unwrap();
        assert_eq!(r.elapsed_s, 125);
        assert_eq!(r.launch, (1, 1));
        assert_eq!(r.scene, (Some(1), Some(2)));
        assert_eq!(r.stage, Stage::Settling);
        assert_eq!(r.pct, 31);
        assert_eq!(r.event.as_deref(), Some("scene 1 measured"));
        let old = p("[2:05] launch 1/1 scene 1/2 Settling 31% | window 1 measured").unwrap();
        assert_eq!(old.event.as_deref(), Some("scene 1 measured"), "an older mbench's words are shown plain");
        let w = p("[0:00] launch 1/1 scene -/- Starting game 0%").unwrap();
        assert_eq!(w.scene, (None, None));
        assert_eq!(w.event, None);
        assert_eq!(p("[10:00] launch 1/1 scene 2/2 Waiting for world to settle 5%").unwrap().stage, Stage::WaitingForWorld);
        assert_eq!(p("[1:00] launch 1/1 scene 1/2 working... 5%").unwrap().stage, Stage::Working);
    }

    #[test]
    fn grammar_is_anchored_and_bounded() {
        for bad in [
            "",
            "hello",
            "[2:05] launch 1/1 scene 1/2 Settling 101%",
            "[2:5] launch 1/1 scene 1/2 Settling 10%",
            "[2:75] launch 1/1 scene 1/2 Settling 10%",
            "[2:05] launch 100/1 scene 1/2 Settling 10%",
            "[2:05] launch 1/1 scene 1/2 Dancing 10%",
            "[2:05] launch 1/1 scene 1/2 Settling 10",
            "[2:05] launch 1/1 scene 1/2 Settling 10%x",
            "x[2:05] launch 1/1 scene 1/2 Settling 10%",
            "[2:05] launch 1/1 scene 1/2 Settling -3%",
            "[2:05] launch 1/1 scene 1/2 Settling 10% |no space",
            "\x1b[31m[2:05] launch 1/1 scene 1/2 Settling 10%",
            "[99999:05] launch 1/1 scene 1/2 Settling 10%",
        ] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn events_are_closed_or_printable_and_short() {
        let s = Sensitive { user: Some("zed".into()) };
        let line = |e: &str| progress_line(&format!("[0:01] launch 1/1 scene 1/2 Settling 1% | {e}"), &s).unwrap().event.unwrap();
        assert_eq!(line("stall 2166 ms (scene 1)"), "stall 2166 ms (scene 1)");
        assert_eq!(line("scene 2 skipped: NO_ANCHOR"), "scene 2 skipped: NO_ANCHOR");
        assert_eq!(line("refused: PLAN_TEMP_LEFTOVER"), "refused: PLAN_TEMP_LEFTOVER");
        assert_eq!(line("gap 77 ms"), "gap 77 ms");
        assert_eq!(line("some other note"), "some other note");
        assert_eq!(line(&"a".repeat(81)), "-");
        assert_eq!(line("caf\u{e9}"), "-");
        assert_eq!(line(r"see C:\Users\x"), "-");
        assert_eq!(line(r"\\host\share"), "-");
        assert_eq!(line("hello ZED"), "-");
        assert_eq!(line("stall x ms (scene 1)"), "stall x ms (scene 1)");
    }

    #[test]
    fn codes_line_gives_the_card_code() {
        assert_eq!(card_code_of_codes_line("codes: TOOL_EXIT, GO_FOCUS_PROBE"), Some("GO_FOCUS_PROBE".into()));
        assert_eq!(card_code_of_codes_line("codes: FOCUS_LOST, GO_FOCUS_TIMEOUT, RUNNER_CACHE_OVERLAP"), Some("RUNNER_CACHE_OVERLAP".into()));
        assert_eq!(card_code_of_codes_line("codes: GO_FOCUS_TIMEOUT"), Some("GO_FOCUS_TIMEOUT".into()));
        assert_eq!(card_code_of_codes_line("codes: FOCUS_LOST, WORLD_NOT_REACHED"), Some("WORLD_NOT_REACHED".into()));
        assert_eq!(card_code_of_codes_line("codes: TOOL_EXIT, DEVICE_REMOVED_LOADING"), Some("DEVICE_REMOVED_LOADING".into()));
        assert_eq!(card_code_of_codes_line("codes: FOCUS_BLOCKED_ELEVATED, TOOL_EXIT"), None, "advisory only");
        assert_eq!(card_code_of_codes_line("GO_FOCUS_TIMEOUT"), None);
        // g9c: the early driver crash is the headline card, ahead of the codes it keeps.
        assert_eq!(card_code_of_codes_line("codes: GAME_CRASHED_BEFORE_START, GAME_CRASHED, GAME_CRASH, PM_NOT_CAPTURED, DIRECTOR_LOG_REFUSED"), Some("GAME_CRASHED_BEFORE_START".into()));
        assert_eq!(card_code_of_codes_line("codes: GAME_CRASHED, GAME_CRASH, PM_NOT_CAPTURED"), None, "a crash with a plugin frame keeps the old answer");
        assert_eq!(card_code_of_codes_line("codes: GO_FOCUS_TIMEOUTX"), None);
        // Merge (d): both may apply to one run; the before-start crash leads in either order,
        // DEVICE_REMOVED_LOADING alone leads otherwise; never both.
        for l in ["codes: GAME_CRASHED_BEFORE_START, TOOL_EXIT, DEVICE_REMOVED_LOADING, GAME_CRASHED", "codes: TOOL_EXIT, DEVICE_REMOVED_LOADING, GAME_CRASHED, GAME_CRASHED_BEFORE_START"] {
            assert_eq!(card_code_of_codes_line(l), Some("GAME_CRASHED_BEFORE_START".into()), "{l}");
        }
        assert_eq!(card_code_of_codes_line("codes: TOOL_EXIT, DEVICE_REMOVED_LOADING, GAME_CRASHED"), Some("DEVICE_REMOVED_LOADING".into()));
    }

    #[test]
    fn error_code_only() {
        assert_eq!(error_code(r"error: PLAN_TEMP_LEFTOVER: C:\Users\x\plan.bin"), Some("PLAN_TEMP_LEFTOVER".into()));
        assert_eq!(error_code("error: lower: x"), None);
        assert_eq!(error_code("warning: A: x"), None);
        assert_eq!(error_code(&format!("error: {}: x", "A".repeat(41))), None);
        assert_eq!(error_code("error: A"), None);
    }

    #[test]
    fn card_is_ascii_and_withheld_on_paths() {
        let s = Sensitive { user: Some("zed".into()) };
        assert_eq!(card_text(b"Score 100\r\nPack: v01\n", &s).unwrap(), "Score 100\nPack: v01\n");
        assert_eq!(card_text("caf\u{e9}\x1b[0m".as_bytes(), &s).unwrap(), "caf??[0m");
        assert!(card_text(b"x C:\\Users\\a y", &s).is_none());
        assert!(card_text(b"x \\\\srv\\a", &s).is_none());
        assert!(card_text(b"hello Zed here", &s).is_none());
        assert!(card_text(&[0xff, 0xfe, b'a'], &s).is_some());
    }

    #[test]
    fn reader_caps_lines_and_survives_junk() {
        let mut data = Vec::new();
        data.extend_from_slice(&vec![b'x'; 10_000]);
        data.extend_from_slice(b"\nshort\n\xff\xfe\n\x1b[2K");
        let mut got: Vec<usize> = Vec::new();
        read_lines(&data[..], 100, |l| got.push(l.chars().count()));
        assert_eq!(got[0], 100);
        assert_eq!(got[1], 5);
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn hud_line_round_trips_with_unknown_fields_and_versions() {
        let l = "hud/1 src=pm fps=92.4 ms=10.82 low1=68.2 low01=- longest=41.2 worst1s=58.4 gpu=96 prep=0.2 cpu=38 ram=21900/32768 vram=12083/16281 shared=600 pipe=6 ft=1:10.8,11.0 future=7 x";
        let h = hud_line(l).unwrap();
        assert_eq!(h.src, HudSrc::Capture);
        assert_eq!((h.fps, h.ms, h.low1, h.low01, h.longest, h.worst1s), (Some(92.4), Some(10.82), Some(68.2), None, Some(41.2), Some(58.4)));
        assert_eq!((h.gpu, h.prep, h.cpu, h.shared, h.pipe), (Some(96.0), Some(0.2), Some(38.0), Some(600.0), Some(6.0)));
        assert_eq!((h.ram, h.vram), (Some((21900.0, 32768.0)), Some((12083.0, 16281.0))));
        assert_eq!(h.ft, Some((1, vec![10.8, 11.0])));
        let dash = hud_line("hud/1 src=- fps=- ms=- low1=- low01=- longest=- worst1s=- gpu=- prep=- cpu=- ram=- vram=- shared=- pipe=- ft=-").unwrap();
        assert_eq!(dash, HudFrame::default(), "every dash is unknown");
        assert_eq!(hud_line("hud/1 src=log").unwrap().src, HudSrc::GameLog);
        // Bad values are unknown, never clamped into something shown.
        let bad = hud_line("hud/1 fps=-5 gpu=150 cpu=NaN ms=1e3 ram=1/x ft=0:1 low1=99999999999999").unwrap();
        assert_eq!((bad.fps, bad.gpu, bad.cpu, bad.ms, bad.ram, bad.ft, bad.low1), (None, None, None, None, None, None, None));
        for other in ["hud/2 fps=1", "hud/10 fps=1", "hud/ fps=1", "HUD/1 fps=1", "xhud/1 fps=1", "[0:01] launch 1/1 scene 1/2 Settling 1%"] {
            assert_eq!(hud_line(other), None, "{other}");
        }
        // A HUD line is neither a progress line nor an error.
        assert_eq!(p(l), None);
        assert_eq!(error_code(l), None);
    }

    #[test]
    fn junk_never_panics() {
        let s = Sensitive::default();
        let mut seed = 7u32;
        for _ in 0..2000 {
            let mut v = Vec::new();
            for _ in 0..60 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                v.push((seed >> 24) as u8);
            }
            let t = String::from_utf8_lossy(&v).into_owned();
            let _ = progress_line(&t, &s);
            let _ = error_code(&t);
            let _ = card_text(&v, &s);
        }
    }
}
