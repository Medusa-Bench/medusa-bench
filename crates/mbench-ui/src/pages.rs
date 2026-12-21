// SPDX-License-Identifier: GPL-3.0-or-later
//! Logic of the Logs, System and Installs pages, the setup checklist and the
//! bottom bar. Plain functions over values and folders handed in by the caller:
//! no hard-coded paths or launcher names (compatibility contract), unknown
//! versions or missing files give a plain "untested" / "not found" line.

use crate::report::Report;
use mbench_detect::config::Status;
use std::path::{Path, PathBuf};

/// Names the run log may have (current first; the older name stays readable).
pub const LOG_NAMES: [&str; 2] = ["lbench.log.jsonl", "mbench.log.jsonl"];
/// Most bytes read from the end of a log file.
pub const TAIL_BYTES: u64 = 512 * 1024;
/// Most lines kept for the page.
pub const MAX_LINES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Game,
    Plugin,
    Problems,
}

pub const FILTERS: [(Filter, &str); 4] = [(Filter::All, "All"), (Filter::Game, "Game"), (Filter::Plugin, "Plugin"), (Filter::Problems, "Problems")];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub t_ms: u64,
    pub level: String,
    pub src: String,
    pub code: String,
    pub detail: String,
}

impl LogLine {
    pub fn is_problem(&self) -> bool {
        matches!(self.level.to_ascii_uppercase().as_str(), "WARN" | "WARNING" | "ERROR" | "FATAL")
    }
    pub fn is_plugin(&self) -> bool {
        let s = self.src.to_ascii_lowercase();
        s == "director" || s == "vicehook" || s == "plugin" || s.starts_with("vh")
    }
    /// One display line: `m:ss  LEVEL  src  CODE  detail`.
    pub fn text(&self) -> String {
        let s = self.t_ms / 1000;
        format!("{}:{:02}  {:<5}  {}  {}  {}", s / 60, s % 60, self.level, self.src, self.code, self.detail).trim_end().to_string()
    }
}

/// Parse a JSON-lines log. Bad lines and unknown fields are skipped, so a log
/// from another version or tool still shows what it can.
pub fn parse_log(text: &str) -> Vec<LogLine> {
    text.lines()
        .filter_map(|l| {
            let v: serde_json_lite::Obj = serde_json_lite::parse_flat(l)?;
            Some(LogLine { t_ms: v.num("t_ms"), level: v.str("level"), src: v.str("src"), code: v.str("code"), detail: v.str("stage") })
        })
        .collect()
}

/// Console lines of the running tool count as "Game" lines.
pub fn console_lines(text: &str) -> Vec<LogLine> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| LogLine { t_ms: 0, level: "INFO".into(), src: "console".into(), code: String::new(), detail: l.chars().filter(|c| !c.is_control()).take(200).collect() }).collect()
}

pub fn keep(f: Filter, l: &LogLine) -> bool {
    match f {
        Filter::All => true,
        Filter::Game => !l.is_plugin() && !l.is_problem() && l.src != "lbench",
        Filter::Plugin => l.is_plugin(),
        Filter::Problems => l.is_problem(),
    }
}

/// The log file inside a run folder, if there is one.
pub fn log_in(dir: &Path) -> Option<PathBuf> {
    LOG_NAMES.iter().map(|n| dir.join(n)).find(|p| mbench_detect::fsread::is_plain_file(p))
}

/// The last `TAIL_BYTES` of a plain file as text (empty when unreadable).
pub fn read_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    if !mbench_detect::fsread::is_plain_file(path) {
        return String::new();
    }
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map_or(0, |m| m.len());
    let start = len.saturating_sub(TAIL_BYTES);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut b = Vec::new();
    let _ = f.take(TAIL_BYTES).read_to_end(&mut b);
    let s = String::from_utf8_lossy(&b).into_owned();
    // A cut first line is dropped.
    if start > 0 { s.split_once('\n').map_or(String::new(), |x| x.1.to_string()) } else { s }
}

/// Newest lines first-to-last after filtering, at most `MAX_LINES`.
pub fn visible(lines: &[LogLine], f: Filter) -> Vec<&LogLine> {
    let v: Vec<&LogLine> = lines.iter().filter(|l| keep(f, l)).collect();
    let n = v.len();
    v[n.saturating_sub(MAX_LINES)..].to_vec()
}

/// A bug-bundle file name that does not exist yet in `dir` (the tool never overwrites).
pub fn bundle_name(dir: &Path) -> String {
    for n in 0..1000u32 {
        let name = if n == 0 { "lbench-bugbundle.zip".to_string() } else { format!("lbench-bugbundle-{n}.zip") };
        if !dir.join(&name).exists() {
            return name;
        }
    }
    "lbench-bugbundle-x.zip".into()
}

// ------------------------------------------------------------------ system

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuLine {
    pub name: String,
    pub vram_mb: u64,
    pub driver: String,
    pub vendor_id: u16,
    pub shared_mb: u64,
}

impl GpuLine {
    /// Integrated / UMA adapter (vendor and shared memory, never the name).
    pub fn integrated(&self) -> bool {
        mbench_detect::sys::is_integrated_gpu(self.vendor_id, self.vram_mb, self.shared_mb)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SysInfo {
    pub gpus: Vec<GpuLine>,
    pub cpu: String,
    pub ram_mb: Option<u64>,
    pub os: String,
    /// Free bytes on the drive of the results folder.
    pub free_bytes: Option<u64>,
}

/// Read the machine with the existing detect code. Nothing here is assumed: a missing value stays "unknown".
pub fn gather(runs_root: &Path) -> SysInfo {
    let gpus = mbench_detect::sys::all_gpus().unwrap_or_default().into_iter().map(|g| GpuLine { name: g.name, vram_mb: g.dedicated_vram_mb, driver: g.umd_version.unwrap_or_else(|| "unknown".into()), vendor_id: g.vendor_id, shared_mb: g.shared_system_memory_mb }).collect();
    SysInfo { gpus, cpu: mbench_detect::sys::cpu_name().unwrap_or_else(|| "unknown".into()), ram_mb: mbench_detect::sys::ram_mb(), os: mbench_detect::sys::os_build().unwrap_or_else(|| "unknown".into()), free_bytes: mbench_detect::preflight::free_bytes(runs_root) }
}

/// More than one real GPU: Windows decides which one the game uses.
pub fn gpu_warning(gpus: &[GpuLine]) -> Option<String> {
    (gpus.len() > 1).then(|| format!("{} graphics cards found. Windows picks the one the game uses; the benchmark records the one the game runs on ({} here). Set the game to High performance in Windows Settings > Display > Graphics if that is not the one you want.", gpus.len(), gpus[0].name))
}

/// 0.1.5: installed memory, the one way every surface shows it: the share file's bucket
/// (31.1 GB of usable memory is a 32 GB PC), so the same PC never reads 31 and 32 GB.
pub fn ram_text(mb: u64) -> String {
    mbench_score::hw::ram_bucket_gb(mb).map_or_else(|| format!("{mb} MB"), |g| format!("{g} GB"))
}

pub fn vram_text(mb: u64) -> String {
    if mb >= 1024 { format!("{:.0} GB", mb as f64 / 1024.0) } else { format!("{mb} MB") }
}

/// The one-line help format of the community server: "GPU + VRAM | driver | Medusa version | resolution | launcher".
/// Fields that are unknown say so; nothing is guessed.
pub fn report_line(sys: Option<&SysInfo>, version: &str, resolution: Option<(i32, i32)>, launcher: Option<&str>) -> String {
    let (gpu, driver) = match sys.and_then(|s| s.gpus.iter().max_by_key(|g| (!g.integrated(), g.vram_mb))) {
        Some(g) => (format!("{} {}", g.name, vram_text(g.vram_mb)), g.driver.clone()),
        None => ("GPU unknown".to_string(), "driver unknown".to_string()),
    };
    let res = resolution.map_or("resolution unknown".to_string(), |(w, h)| format!("{w}x{h}"));
    format!("{gpu} | {driver} | Medusa Bench {version} | {res} | {}", launcher.unwrap_or("launcher unknown"))
}

/// Measured game-window resolution from a label like `2560x1440 borderless`.
pub fn parse_display_label(label: &str) -> Option<(i32, i32)> {
    let tok = label.split_whitespace().next()?;
    let (w, h) = tok.split_once('x')?;
    let w: i32 = w.parse().ok()?;
    let h: i32 = h.parse().ok()?;
    (w > 0 && h > 0 && w <= 16384 && h <= 16384).then_some((w, h))
}

/// Measured game-window resolution from a `display.json` record (go sample,
/// else the first found window sample).
pub fn resolution_from_display(d: &mbench_score::display::DisplayRecord) -> Option<(i32, i32)> {
    let pick = |s: &mbench_score::display::Sample| (s.found && s.client_w > 0 && s.client_h > 0 && s.client_w <= 16384 && s.client_h <= 16384).then_some((s.client_w as i32, s.client_h as i32));
    d.at_go.as_ref().and_then(pick).or_else(|| d.windows.iter().find_map(|w| pick(&w.at_open)))
}

fn monitor_for_rect(rect: (i32, i32, i32, i32), monitors: &[(i32, i32, i32, i32)]) -> Option<(i32, i32, i32, i32)> {
    let overlap = |m: &(i32, i32, i32, i32)| {
        let ox = rect.2.min(m.2) - rect.0.max(m.0);
        let oy = rect.3.min(m.3) - rect.1.max(m.1);
        i64::from(ox.max(0)) * i64::from(oy.max(0))
    };
    monitors.iter().copied().max_by_key(|m| overlap(m)).filter(|m| overlap(m) > 0)
}

/// e7: the resolution "Copy report info" prints: the measured game window
/// (report display fields), else the run's display.json record, else the
/// monitor holding the game/launcher window, else the primary monitor.
pub fn copy_report_resolution(
    report: Option<&Report>,
    display: Option<&mbench_score::display::DisplayRecord>,
    window: Option<(i32, i32, i32, i32)>,
    monitors: &[(i32, i32, i32, i32)],
    primary: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    if let Some(res) = report.and_then(|r| r.setup_value("Game window")).as_deref().and_then(parse_display_label) {
        return Some(res);
    }
    if let Some(res) = display.and_then(resolution_from_display) {
        return Some(res);
    }
    if let Some(m) = window.and_then(|w| monitor_for_rect(w, monitors)) {
        return Some((m.2 - m.0, m.3 - m.1));
    }
    primary.filter(|(w, h)| *w > 0 && *h > 0)
}

/// Show a folder without the user's name: the home folder becomes `%USERPROFILE%`.
pub fn friendly_path(p: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => format!("%USERPROFILE%\\{}", rest.display()).trim_end_matches('\\').to_string(),
        None => p.display().to_string(),
    }
}

// ------------------------------------------------------------------ tooltips

/// The hover text of a number (or column) by key: what it is and how to read it. Plain words, no paths.
pub fn tip(key: &str) -> &'static str {
    match key {
        "hero_fps" => "Frames per second over the whole run: the middle value of each scene, combined. Higher is smoother. With frame generation on, this counts only the frames the GPU rendered.",
        "score_line" => "Score is a single number from the scene results (100 = the reference). 1 % low is the speed of the slowest 1 % of frames. p99 is the frame time that 99 % of frames beat; lower is better.",
        "scene_fps" => "The middle fps of this scene's measured stretches.",
        "scene_delta" => "How much this scene moved against your last run of the same test. Marked noise when the change is inside the run's own spread.",
        "low_stutter" => "1 % low: the speed of the slowest 1 % of frames. Stutters per minute: frames that took longer than 50 ms.",
        "since_last" => "The overall change against your last run of the same test, and whether it is bigger than the run-to-run spread.",
        "scene" => "The scene number and name. Scenes are matched by number.",
        "fps" => "Middle frames per second of the run or scene.",
        "change" => "A against B: the gap in fps and in percent of B.",
        "noise" => "Within noise: the gap is smaller than how much the runs vary between repeats. Beyond noise: it is bigger.",
        "low" => "1 % low fps of A and B: the speed of the slowest 1 % of frames.",
        "stutters" => "Frames over 50 ms per minute, A and B.",
        "score_col" => "The run's score: 100 equals the reference, higher is better.",
        _ => "",
    }
}

// --------------------------------------------------------------- checklist

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Todo,
    /// Not checked yet or cannot be told: shown as untested, never as a failure.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub state: State,
    pub note: &'static str,
}

/// `pm`: the PresentMon check answer (None = not checked yet). `build`: the game-build check likewise.
pub fn checklist(st: &Status, pm: Option<bool>, build: Option<bool>) -> Vec<Item> {
    let tri = |o: Option<bool>| match o {
        Some(true) => State::Ok,
        Some(false) => State::Todo,
        None => State::Unknown,
    };
    let b = |v: bool| if v { State::Ok } else { State::Todo };
    vec![
        Item { name: "Game folder found", state: b(st.play_chosen || st.config_present || st.copy_marked), note: "First-time setup, step 1" },
        Item { name: "Benchmark copy ready", state: b(st.copy_marked), note: "First-time setup, step 2" },
        Item { name: "Game build supported", state: tri(build), note: "Unknown builds show as untested" },
        Item { name: "Benchmark tools added", state: b(st.tools_installed), note: "First-time setup, step 3" },
        Item { name: "Frame-time recorder (optional)", state: tri(pm), note: "Without it there are no 1 % lows" },
    ]
}

/// The required items are done (the optional recorder never blocks).
pub fn setup_complete(items: &[Item]) -> bool {
    items.iter().filter(|i| !i.name.contains("optional")).all(|i| i.state != State::Todo)
}

// ---------------------------------------------------------------- installs

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub name: &'static str,
    pub state: State,
    pub get: &'static str,
}

/// The recommended list. Verify only: nothing is downloaded; each row says where to get it.
pub fn installs(st: &Status, pm: Option<bool>, build: Option<bool>, gpu_known: bool) -> Vec<Install> {
    let c = checklist(st, pm, build);
    vec![
        Install { name: "Benchmark copy of the game", state: c[1].state, get: "Made by First-time setup from your own install; nothing is downloaded." },
        Install { name: "Benchmark tools (two checked helper files)", state: c[3].state, get: "Added by First-time setup, step 3, from files shipped with this program." },
        Install { name: "PresentMon (frame times, 1 % lows)", state: c[4].state, get: "Optional. Get the pinned release from the PresentMon project page and put it in the tools folder; it is checked by hash." },
        Install { name: "Graphics driver", state: if gpu_known { State::Ok } else { State::Unknown }, get: "From your graphics card maker (AMD, NVIDIA or Intel). Keep it current." },
    ]
}

// --------------------------------------------------------------- bottom bar

/// "About 3:20 left" from the view's estimate (`~3:20`); plain words when unknown.
pub fn about_left(eta: &str) -> String {
    match eta.trim_start_matches('~') {
        "--" | "" => "Estimating time left...".into(),
        "0:00" => "Finishing...".into(),
        t => format!("About {t} left"),
    }
}

/// Segoe UI Variable when the system has it, else Segoe UI.
pub fn font_face(variable_present: bool) -> &'static str {
    if variable_present { "Segoe UI Variable Text" } else { "Segoe UI" }
}

pub fn variable_font_present(fonts_dir: Option<&Path>) -> bool {
    fonts_dir.is_some_and(|d| mbench_detect::fsread::is_plain_file(&d.join("SegUIVar.ttf")))
}

// A tiny flat-JSON reader: the log lines are one object each with string and number values; nested
// values (attrs) are skipped. Avoids a new dependency (serde_json is not a dependency of this crate).
mod serde_json_lite {
    use std::collections::HashMap;

    pub struct Obj(HashMap<String, String>);

    impl Obj {
        pub fn str(&self, k: &str) -> String {
            self.0.get(k).cloned().unwrap_or_default()
        }
        pub fn num(&self, k: &str) -> u64 {
            self.0.get(k).and_then(|v| v.parse().ok()).unwrap_or(0)
        }
    }

    pub fn parse_flat(line: &str) -> Option<Obj> {
        let b: Vec<char> = line.trim().chars().collect();
        if b.first() != Some(&'{') || b.last() != Some(&'}') {
            return None;
        }
        let mut i = 1;
        let mut m = HashMap::new();
        while i < b.len() - 1 {
            while i < b.len() && (b[i] == ',' || b[i].is_whitespace()) {
                i += 1;
            }
            if i >= b.len() - 1 {
                break;
            }
            let (k, ni) = string(&b, i)?;
            i = ni;
            while i < b.len() && (b[i] == ':' || b[i].is_whitespace()) {
                i += 1;
            }
            match b.get(i)? {
                '"' => {
                    let (v, ni) = string(&b, i)?;
                    m.insert(k, v);
                    i = ni;
                }
                '{' | '[' => i = skip(&b, i)?,
                _ => {
                    let s = i;
                    while i < b.len() - 1 && b[i] != ',' {
                        i += 1;
                    }
                    m.insert(k, b[s..i].iter().collect::<String>().trim().to_string());
                }
            }
        }
        Some(Obj(m))
    }

    fn string(b: &[char], mut i: usize) -> Option<(String, usize)> {
        if *b.get(i)? != '"' {
            return None;
        }
        i += 1;
        let mut s = String::new();
        while i < b.len() {
            match b[i] {
                '\\' => {
                    i += 1;
                    s.push(match *b.get(i)? { 'n' => ' ', 't' => ' ', c => c });
                }
                '"' => return Some((s, i + 1)),
                c => s.push(c),
            }
            i += 1;
        }
        None
    }

    /// Skip a nested object or array (strings respected).
    fn skip(b: &[char], mut i: usize) -> Option<usize> {
        let mut depth = 0i32;
        while i < b.len() {
            match b[i] {
                '"' => i = string(b, i)?.1 - 1,
                '{' | '[' => depth += 1,
                '}' | ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_line_fills_and_never_guesses() {
        let sys = SysInfo { gpus: vec![GpuLine { name: "Small iGPU".into(), vram_mb: 512, driver: "1".into(), vendor_id: 0x8086, shared_mb: 8192 }, GpuLine { name: "Big GPU".into(), vram_mb: 16384, driver: "2.0".into(), vendor_id: 0x1002, shared_mb: 8192 }], cpu: String::new(), ram_mb: None, os: String::new(), free_bytes: None };
        assert_eq!(report_line(Some(&sys), "0.1.0", Some((2560, 1440)), Some("VODKA")), "Big GPU 16 GB | 2.0 | Medusa Bench 0.1.0 | 2560x1440 | VODKA");
        assert_eq!(report_line(None, "0.1.0", None, None), "GPU unknown | driver unknown | Medusa Bench 0.1.0 | resolution unknown | launcher unknown");
    }

    const LINES: &str = concat!(
        r#"{"t_ms":0,"run_id":"a","level":"INFO","src":"lbench","stage":"start","scene":null,"code":"RUN_START","attrs":{"x":{"y":"}"},"z":[1,2]}}"#, "\n",
        "not json\n",
        r#"{"t_ms":61500,"level":"ERROR","src":"vicehook","stage":"measure","code":"FAULT_SEEN","attrs":{},"future_field":7}"#, "\n",
        r#"{"t_ms":2000,"level":"WARN","src":"director","stage":"drive","code":"SLOW","attrs":{}}"#, "\n",
        r#"{"t_ms":3000,"level":"INFO","src":"game","stage":"load","code":"LOADED","attrs":{}}"#, "\n",
    );

    #[test]
    fn parses_tolerantly_and_filters() {
        let v = parse_log(LINES);
        assert_eq!(v.len(), 4, "the bad line is skipped, unknown fields ignored");
        assert_eq!(v[0].code, "RUN_START");
        assert_eq!(v[1].t_ms, 61500);
        assert_eq!(v[1].text(), "1:01  ERROR  vicehook  FAULT_SEEN  measure");
        assert_eq!(visible(&v, Filter::All).len(), 4);
        assert_eq!(visible(&v, Filter::Problems).len(), 2);
        assert_eq!(visible(&v, Filter::Plugin).len(), 2);
        assert_eq!(visible(&v, Filter::Game).len(), 1);
        assert!(parse_log("").is_empty());
    }

    #[test]
    fn finds_logs_in_larpcity_vodka_and_other_pc_layouts() {
        // LarpCity-style: <runs>/<date>/run-<n>/lbench.log.jsonl, any drive, a user name with a space.
        let a = mbench_testkit::tree(&[("Users X/runs/2026-12-14/run-3/lbench.log.jsonl", LINES)]);
        let da = a.path().join("Users X/runs/2026-12-14/run-3");
        assert_eq!(parse_log(&read_tail(&log_in(&da).unwrap())).len(), 4);
        // VODKA-style: a differently named folder with the older log name.
        let b = mbench_testkit::tree(&[("vodka-data/2026-12-14/run-1/mbench.log.jsonl", LINES)]);
        assert!(log_in(&b.path().join("vodka-data/2026-12-14/run-1")).is_some());
        // Another PC: a run folder without any log, and a folder that does not exist.
        let c = mbench_testkit::tree(&[("empty-run/notes.txt", "x")]);
        let dc = c.path().join("empty-run");
        assert!(log_in(&dc).is_none());
        assert!(log_in(&dc.join("missing")).is_none());
        assert_eq!(read_tail(&dc.join("missing.jsonl")), "");
        assert_eq!(bundle_name(&dc), "lbench-bugbundle.zip");
        let d = mbench_testkit::tree(&[("r/lbench-bugbundle.zip", "x")]);
        assert_eq!(bundle_name(&d.path().join("r")), "lbench-bugbundle-1.zip");
    }

    #[test]
    fn tail_cuts_to_whole_lines() {
        let big = format!("{}\n", r#"{"t_ms":1,"level":"INFO","src":"a","code":"B","stage":"c"}"#).repeat(20_000);
        let d = mbench_testkit::tree(&[("lbench.log.jsonl", big.as_str())]);
        let t = read_tail(&d.path().join("lbench.log.jsonl"));
        assert!(t.len() as u64 <= TAIL_BYTES);
        assert!(parse_log(&t).len() > 1000 && t.lines().all(|l| l.starts_with('{')));
    }

    #[test]
    fn copy_report_resolution_uses_the_measured_display_or_game_monitor() {
        // Multi-monitor fixture: primary 1920x1080, secondary 2560x1440 at x=1920.
        let monitors = [(0, 0, 1920, 1080), (1920, 0, 4480, 1440)];
        let primary = Some((1920, 1080));
        // The report's measured game-window line wins (2560x1440 on the secondary).
        let mut rep = Report::empty();
        rep.setup.push(("Game window".into(), "2560x1440 borderless".into()));
        assert_eq!(copy_report_resolution(Some(&rep), None, Some((100, 100, 900, 700)), &monitors, primary), Some((2560, 1440)));
        // Else display.json's game-window sample.
        let mut d = mbench_score::display::DisplayRecord::new();
        d.at_go = Some(mbench_score::display::Sample { found: true, mode: "borderless".into(), client_w: 3840, client_h: 2160, foreground: true });
        assert_eq!(copy_report_resolution(None, Some(&d), None, &monitors, primary), Some((3840, 2160)));
        // Else the monitor under the game window (secondary), never the primary SM_CXSCREEN size.
        assert_eq!(copy_report_resolution(None, None, Some((2000, 50, 3000, 700)), &monitors, primary), Some((2560, 1440)));
        assert_eq!(copy_report_resolution(None, None, Some((100, 50, 900, 700)), &monitors, primary), Some((1920, 1080)));
        // No window at all: the primary monitor.
        assert_eq!(copy_report_resolution(None, None, None, &monitors, primary), Some((1920, 1080)));
        assert_eq!(copy_report_resolution(None, None, Some((-9000, -9000, -8000, -8000)), &monitors, primary), Some((1920, 1080)));
        assert_eq!(parse_display_label("2560x1440 borderless"), Some((2560, 1440)));
        assert_eq!(parse_display_label("unknown"), None);
    }

    #[test]
    fn multi_gpu_warns_and_single_does_not() {
        let g = |n: &str, v| GpuLine { name: n.into(), vram_mb: v, driver: "1".into(), vendor_id: 0x1002, shared_mb: 8192 };
        assert!(gpu_warning(&[g("A", 16384)]).is_none());
        assert!(gpu_warning(&[]).is_none());
        let w = gpu_warning(&[g("A", 16384), g("B", 2048)]).unwrap();
        assert!(w.contains("2 graphics cards") && w.contains('A'));
        assert_eq!(vram_text(16384), "16 GB");
        assert_eq!(vram_text(512), "512 MB");
        // 0.1.5: memory follows the share file's bucket (31801 MB usable is a 32 GB PC).
        assert_eq!(ram_text(31801), "32 GB");
        assert_eq!(ram_text(32768), "32 GB");
        assert_eq!(ram_text(16000), "16 GB");
    }

    #[test]
    fn paths_hide_the_user_name() {
        let home = Path::new(r"D:\Users\Someone");
        assert_eq!(friendly_path(&home.join("AppData").join("x"), Some(home)), r"%USERPROFILE%\AppData\x");
        assert_eq!(friendly_path(Path::new(r"E:\data"), Some(home)), r"E:\data");
        assert_eq!(friendly_path(Path::new(r"E:\data"), None), r"E:\data");
    }

    #[test]
    fn checklist_never_fails_on_unknowns_and_optional_pm_does_not_block() {
        let none = Status::default();
        let c = checklist(&none, None, None);
        assert!(!setup_complete(&c));
        let done = Status { config_present: true, play_chosen: true, copy_marked: true, tools_installed: true, first_run: false };
        let c = checklist(&done, Some(false), None);
        assert!(setup_complete(&c), "no PresentMon and an unchecked build do not block");
        assert_eq!(c[2].state, State::Unknown);
        let i = installs(&done, None, None, false);
        assert!(i.iter().all(|x| !x.get.is_empty()));
        assert_eq!(i[3].state, State::Unknown);
    }

    #[test]
    fn bar_text_and_font_choice() {
        assert_eq!(about_left("~3:20"), "About 3:20 left");
        assert_eq!(about_left("--"), "Estimating time left...");
        assert_eq!(about_left("0:00"), "Finishing...");
        assert_eq!(font_face(true), "Segoe UI Variable Text");
        assert_eq!(font_face(false), "Segoe UI");
        assert!(!variable_font_present(None));
        assert!(!variable_font_present(Some(&std::env::temp_dir().join("nope"))));
    }

    #[test]
    fn console_lines_count_as_game_output() {
        let v = console_lines("hello\n\nworld\u{7}\n");
        assert_eq!(v.len(), 2);
        assert_eq!(visible(&v, Filter::Game).len(), 2);
    }
}
