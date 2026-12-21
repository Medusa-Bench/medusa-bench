// SPDX-License-Identifier: GPL-3.0-or-later
//! A run folder turned into what the screens show: scores, per-scene rows,
//! plain-word warnings, the frame-time series and the fingerprint fields.
//! Read through `mbench-score` as a library; only numbers, codes and names
//! survive (no path, no user name ever enters a [`Report`]).

use mbench_score::metrics::{LightDelta, MotionMeta, PipelineStats, VramHeadroom};
use mbench_score::pm::PmWindow;
use mbench_score::still::StillStats;
use mbench_score::{Card, GpuInfo};
use std::path::Path;

/// Which basis the headline [`Report::overall_fps`] and score use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FpsBasis {
    /// Real rendered frames from PresentMon (the base frames, without frame generation).
    Rendered,
    /// The game's own fps meter behind the score (may count generated frames).
    Meter,
}

impl FpsBasis {
    pub fn key(self) -> &'static str {
        match self {
            FpsBasis::Rendered => "rendered",
            FpsBasis::Meter => "meter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FpsBasis::Rendered => "rendered frames",
            FpsBasis::Meter => "game fps meter",
        }
    }
}

/// Where the GPU/driver shown for a run came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuSource {
    /// Read from the run's own artifacts (`lbench.log.jsonl` adapter record or play.log banner).
    Recorded,
    /// The run recorded no adapter; the current PC's DXGI adapter was used for local viewing.
    CurrentMachine,
    /// No GPU information was available.
    Unknown,
}

/// One GPU/driver record as shown on a report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuCard {
    pub name: String,
    pub vendor_id: String,
    pub device_id: String,
    pub driver: Option<String>,
}

fn gpu_card(g: &GpuInfo) -> GpuCard {
    GpuCard { name: g.name.clone(), vendor_id: g.vendor_id.clone(), device_id: g.device_id.clone(), driver: g.driver.clone() }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneRow {
    /// 0-based, as the score card numbers them.
    pub scene: u32,
    pub name: String,
    pub fps_median: f64,
    pub fps_min: f64,
    pub cv_pct: Option<f64>,
    pub noise: String,
    pub low1_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    /// smallfix item 12: the scene's 0.1 % low (fps) and longest frame (ms), when recorded.
    pub low01_fps: Option<f64>,
    pub longest_ms: Option<f64>,
    /// Rendered (base) fps of the scene and the displayed fps with generated frames, when recorded.
    pub rendered_fps: Option<f64>,
    pub displayed_fps: Option<f64>,
    /// Frames over 50 ms per minute (stutters), when recorded.
    pub hitches_per_min: Option<f64>,
    /// Percent of the scene's frames that were GPU-bound, when recorded.
    pub gpu_bound_pct: Option<f64>,
    /// R26 S8: how busy the scene was (median peds, median vehicles near the player), when recorded.
    pub crowd: Option<(u32, u32)>,
    /// R32 M1/M2: frame-time percentile bands, min-frame fps, over-threshold shares and 1 s low.
    pub p50_ms: Option<f64>,
    pub p90_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p999_ms: Option<f64>,
    pub min_frame_fps: Option<f64>,
    pub pct_gt_33ms: Option<f64>,
    pub pct_gt_50ms: Option<f64>,
    pub low_1s_fps: Option<f64>,
    /// R32 M3/M8: luma statistics of the scene's mid-window still and its frame-generation tag.
    pub still: Option<StillStats>,
    /// R32 M6: camera motion coverage metadata of the scene's path.
    pub motion: Option<MotionMeta>,
    /// R32 M3/M4/M5: warning codes (warning-only).
    pub warnings: Vec<String>,
    /// R32 M7: VRAM headroom over the scene's included windows.
    pub vram_headroom: Option<VramHeadroom>,
    /// R32 M8: displayed / rendered average fps ratio of the scene.
    pub frame_gen_ratio: Option<f64>,
}

impl SceneRow {
    /// Any R32 metric recorded for this scene (bands, still, motion, VRAM, FG ratio or warnings).
    pub fn has_metrics(&self) -> bool {
        self.p50_ms.is_some()
            || self.p90_ms.is_some()
            || self.p95_ms.is_some()
            || self.p999_ms.is_some()
            || self.min_frame_fps.is_some()
            || self.pct_gt_33ms.is_some()
            || self.pct_gt_50ms.is_some()
            || self.low_1s_fps.is_some()
            || self.still.is_some()
            || self.motion.is_some()
            || !self.warnings.is_empty()
            || self.vram_headroom.is_some()
            || self.frame_gen_ratio.is_some()
    }

    /// L3: the same crowd note, shorter, for a row that is out of room.
    pub fn busy_short(&self) -> Option<String> {
        self.crowd.map(|(p, v)| format!("{p} peds, {v} veh"))
    }

    /// R26 S8: "Busy: N peds, M vehicles" when the run recorded the crowd.
    pub fn busy_text(&self) -> Option<String> {
        self.crowd.map(|(p, v)| format!("Busy: {p} {}, {v} {}", if p == 1 { "ped" } else { "peds" }, if v == 1 { "vehicle" } else { "vehicles" }))
    }
}

/// One PresentMon window of the run, in order: the stutter timeline's bars.
#[derive(Debug, Clone, PartialEq)]
pub struct WinRow {
    pub scene: u32,
    pub secs: f64,
    pub hitches: u64,
}

impl WinRow {
    /// Stutters per minute inside this window.
    pub fn per_min(&self) -> f64 {
        if self.secs > 0.0 { self.hitches as f64 * 60.0 / self.secs } else { 0.0 }
    }
}

/// Fields that tell whether two runs are comparable. `None` = not recorded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fingerprint {
    pub pack: Option<String>,
    pub game_build: Option<String>,
    pub driver: Option<String>,
    pub frame_gen: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub pack_id: String,
    pub score: Option<f64>,
    pub partial: bool,
    /// Frame generation was on: on-screen fps is higher than the real frames.
    pub frame_gen_on: bool,
    /// The headline: rendered fps (PresentMon) when known, else the meter fps behind the score.
    pub overall_fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub scenes: Vec<SceneRow>,
    pub warnings: Vec<String>,
    /// Per PresentMon window `(scene, p99 ms, 1 % low as ms)`, in order.
    pub series: Vec<(u32, f64, f64)>,
    pub fp: Fingerprint,
    pub no_score: Option<String>,
    /// The stutter timeline: every window that recorded its length and stutter count.
    pub windows: Vec<WinRow>,
    /// Hardware and settings summary as (label, value) lines; only recorded facts, no paths.
    pub setup: Vec<(String, String)>,
    /// What the end of the run most likely was, when it did not end well.
    pub crash: Option<mbench_detect::crash::Record>,
    /// The GPU record the score was made with (recorded in the run, else this PC's).
    pub gpu: Option<GpuCard>,
    /// Where `gpu` came from.
    pub gpu_source: GpuSource,
    /// A shortened quick run.
    pub quick: bool,
    /// S-TESTER-UI: the run's pack-run.json says `trust_tier: recorded` (the
    /// player's own accepted copy): shown as "untested runtime".
    pub untested_runtime: bool,
    /// A "My settings" (personal, never comparable) run.
    pub personal: bool,
    /// The detected in-game settings of a personal run, sorted by key.
    pub my_settings: Vec<(String, String)>,
    /// The score card's basis string: "rendered" or "meter".
    pub score_basis: &'static str,
    /// Which basis `overall_fps` uses (rendered vs meter).
    pub fps_basis: FpsBasis,
    /// Rendered (base) headline fps from PresentMon, when every scored scene had a cut.
    pub rendered_fps: Option<f64>,
    /// Displayed headline fps with frame generation, when recorded.
    pub frame_gen_fps: Option<f64>,
    /// Console profile recorded by the run (`series-x`, `series-s`).
    pub console: Option<String>,
    /// Requested resolution recorded by the run.
    pub resolution: Option<String>,
    /// Recorded preset id (`None` for a personal run or an older run).
    pub preset: Option<String>,
    /// Display-ready preset text ("My settings", "1440p balanced fg off", or "").
    pub preset_text: String,
    /// The card's comparability key, when the run has one.
    pub comparability: Option<String>,
    /// Structured runtime/title build records.
    pub builds: Vec<mbench_score::build::BuildId>,
    /// Runtime labels (`larp v1.3.1-amd-rc.3 (amd) d61fde2856d0`).
    pub runtime: Vec<String>,
    /// Launcher name/version when the record carried one.
    pub launcher: Option<String>,
    /// Hand-off layer the Director used (e.g. `vicehook`), when recorded.
    pub backend: Option<String>,
    /// Scenes the card expected for its run length.
    pub expected_scenes: u32,
    /// Scenes with no valid measurement (0-based positions).
    pub missing_scenes: Vec<u32>,
    /// small item 4: measured scenes outside the score: unscored "does it render" check
    /// scenes and stress scenes.
    pub check_scenes: usize,
    pub stress_scenes: usize,
    /// small item 6: the codes of the run log's `RUN_END` line (notes from the run), in order.
    pub run_end_codes: Vec<String>,
    /// Missing scenes that were measured and then left out by a check, with the plain reason.
    pub left_out: Vec<(u32, String)>,
    /// Save completion bucket (`<30`, `30-70`, `70-100`).
    pub save_bucket: Option<String>,
    /// Progress overlay state: `Some(true)` shown, `Some(false)` not shown, `None` unrecorded/mixed.
    pub overlay: Option<bool>,
    /// `GAME_CRASHED` exception words recorded for the run.
    pub game_crashed: Vec<String>,
    /// Number of scene screenshots saved during the run (count only).
    pub screenshots: u32,
    /// R32 M8: card-level displayed / rendered fps ratio.
    pub frame_gen_ratio: Option<f64>,
    /// R32 M4: day/night still deltas on paired anchor/path pairs.
    pub light_deltas: Vec<LightDelta>,
    /// R32 M7: card-level VRAM headroom over every measured window's memory samples.
    pub vram_headroom: Option<VramHeadroom>,
    /// HUD round 1: render config recorded at run end (`None` on old runs).
    pub render_config: Option<mbench_score::render::RenderConfig>,
    /// HUD card: 0.1 % low fps, longest single frame (ms) and worst 1 s fps of the run.
    pub low01_fps: Option<f64>,
    pub longest_ms: Option<f64>,
    pub worst_1s_fps: Option<f64>,
    /// HUD card: shader pipelines made at load, waited for in play, and the longest wait.
    pub pipelines: Option<PipelineStats>,
    /// HUD card: OptiScaler's own FPS counter was on during the run (warn only).
    pub optiscaler_fps: bool,
    /// smallfix item 7: why the run has no comparability key (the CLI's own words); `None` with a key.
    pub key_na: Option<String>,
    /// 0.1.2: the card's one verdict ([`mbench_score::Card::verdict`]): the
    /// results page, the share file and the upload button all read this.
    pub verdict: mbench_score::Verdict,
}

/// The plain dash shown where a run has no source for a number.
pub const NO_VALUE: &str = "-";

/// HUD card: one Details group (title and label/value rows; "-" where unrecorded).
pub struct HudGroup {
    pub title: &'static str,
    pub rows: Vec<(&'static str, String)>,
    /// Video memory: peak share of the budget (0..1) for the bar, when recorded.
    pub bar: Option<f64>,
}

fn fps_or_dash(v: Option<f64>) -> String {
    v.map_or_else(|| NO_VALUE.to_string(), |x| format!("{x:.1} fps"))
}

fn ms_or_dash(v: Option<f64>) -> String {
    v.map_or_else(|| NO_VALUE.to_string(), |x| format!("{x:.1} ms"))
}

/// "10,274" for a whole number.
fn thousands(v: u64) -> String {
    let d = v.to_string();
    let mut o = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    o
}

/// HUD card: the three Details groups, frame pacing, video memory and shader pipelines.
pub fn hud_groups(r: &Report) -> Vec<HudGroup> {
    let pacing = HudGroup {
        title: "Frame pacing",
        rows: vec![("1% low", fps_or_dash(r.low1_fps)), ("0.1% low", fps_or_dash(r.low01_fps)), ("Longest frame", ms_or_dash(r.longest_ms)), ("Worst 1 s", fps_or_dash(r.worst_1s_fps))],
        bar: None,
    };
    let v = r.vram_headroom.as_ref();
    let memory = HudGroup {
        title: "Video memory",
        rows: vec![
            ("Peak used", v.map_or_else(|| NO_VALUE.to_string(), |v| format!("{} MB", thousands(u64::from(v.peak_used_mb))))),
            ("Budget", v.filter(|v| v.min_budget_mb > 0).map_or_else(|| NO_VALUE.to_string(), |v| format!("{} MB", thousands(u64::from(v.min_budget_mb))))),
            ("Peak of budget", v.map_or_else(|| NO_VALUE.to_string(), |v| format!("{:.0} %", v.peak_pct))),
        ],
        bar: v.map(|v| v.peak_pct / 100.0),
    };
    let p = r.pipelines.as_ref();
    let shaders = HudGroup {
        title: "Shader pipelines",
        rows: vec![
            ("Made while loading", p.and_then(|p| p.made).map_or_else(|| NO_VALUE.to_string(), thousands)),
            ("Made the game wait", p.and_then(|p| p.waits).map_or_else(|| NO_VALUE.to_string(), |n| n.to_string())),
            ("Longest wait", p.and_then(|p| p.longest_wait_ms).map_or_else(|| NO_VALUE.to_string(), |m| format!("{m} ms"))),
        ],
        bar: None,
    };
    vec![pacing, memory, shaders]
}

/// HUD card: the Summary's compact frame pacing line ("0.1% low ..., longest frame ..."); `None` without either.
pub fn pacing_line(r: &Report) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = r.low01_fps {
        parts.push(format!("0.1% low {v:.1} fps"));
    }
    if let Some(v) = r.longest_ms {
        parts.push(format!("longest frame {v:.1} ms"));
    }
    (!parts.is_empty()).then(|| format!("Frame pacing: {}", parts.join(", ")))
}

// ---------- R32 metric wording (shared by Details, Summary and the copy text) ----------

/// "Frame times: p50 ... ms, ...; worst 1 s ... fps". `None` when no band value was recorded.
pub fn frame_bands_line(s: &SceneRow) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = s.p50_ms {
        parts.push(format!("p50 {v:.2} ms"));
    }
    if let Some(v) = s.p90_ms {
        parts.push(format!("p90 {v:.2} ms"));
    }
    if let Some(v) = s.p95_ms {
        parts.push(format!("p95 {v:.2} ms"));
    }
    if let Some(v) = s.p999_ms {
        parts.push(format!("p99.9 {v:.2} ms"));
    }
    if let Some(v) = s.min_frame_fps {
        parts.push(format!("min frame {v:.1} fps"));
    }
    if let Some(v) = s.pct_gt_33ms {
        parts.push(format!("over 33 ms {v:.1} %"));
    }
    if let Some(v) = s.pct_gt_50ms {
        parts.push(format!("over 50 ms {v:.1} %"));
    }
    if let Some(v) = s.low_1s_fps {
        parts.push(format!("worst 1 s {v:.1} fps"));
    }
    (!parts.is_empty()).then(|| format!("Frame times: {}", parts.join(", ")))
}

/// "Still luma: mean ..., dark <8 ... %, bright >250 ... %, saturated-bright ... %" plus the FG tag.
pub fn still_line(st: &StillStats) -> String {
    let mut t = format!(
        "Still luma: mean {:.1}, dark <8 {:.1} %, bright >250 {:.1} %, saturated-bright {:.1} %",
        st.mean_luma,
        st.frac_lt8 * 100.0,
        st.frac_gt250 * 100.0,
        st.frac_saturated_bright * 100.0
    );
    if let Some(fg) = st.frame_gen_on {
        t.push_str(if fg { ", frame generation tag on" } else { ", frame generation tag off" });
    }
    t
}

/// Camera motion coverage: yaw span, rates, translation, FOV range and path/window seconds.
pub fn motion_line(m: &MotionMeta) -> String {
    format!(
        "Camera motion: yaw span {:.1} deg, angular rate {:.2} deg/s mean, {:.2} deg/s max, translation {:.2} m/s mean, {:.2} m/s max, FOV {:.1}-{:.1} deg, path {:.1} s in a {} s measured stretch",
        m.yaw_span_deg, m.angular_rate_mean_deg_s, m.angular_rate_max_deg_s, m.translation_mean_mps, m.translation_max_mps, m.fov_min_deg, m.fov_max_deg, m.path_s, m.window_s
    )
}

/// Detailed VRAM headroom wording for Details and the copy text.
pub fn vram_detail_body(v: &VramHeadroom) -> String {
    format!(
        "peak {:.1} % of budget ({} of {} MB), {:.1} s above 90 % ({:.1} % of {:.1} s), budget drops {}",
        v.peak_pct, v.peak_used_mb, v.min_budget_mb, v.above_90_s, v.over_90_pct, v.total_s, v.drops
    )
}

/// Compact VRAM headroom wording for the Summary card.
pub fn vram_compact_body(v: &VramHeadroom) -> String {
    format!("peak {:.1} % of budget, {:.1} % of time above 90 % ({:.1} s), budget drops {}", v.peak_pct, v.over_90_pct, v.above_90_s, v.drops)
}

/// Displayed / rendered average fps ratio wording.
pub fn fg_ratio_line(r: f64) -> String {
    format!("Frame generation ratio (displayed / rendered): {r:.2}x")
}

/// One day/night still delta line (scene numbers are 1-based like the screens).
pub fn light_delta_line(d: &LightDelta) -> String {
    format!(
        "Day/night pair {}: night scene {} luma {:.1} vs day scene {} luma {:.1}, ratio {:.2}, bright pixels {:+.3}",
        d.pair,
        d.night_scene + 1,
        d.night_mean_luma,
        d.day_scene + 1,
        d.day_mean_luma,
        d.mean_luma_ratio,
        d.bright_pixel_delta
    )
}

/// Plain meaning of an R32 metric warning code (empty for an unknown code).
pub fn metric_warning_plain(code: &str) -> &'static str {
    match code {
        mbench_score::metrics::NIGHT_BLIND => "night still is nearly black",
        mbench_score::metrics::NIGHT_CLIPPED => "night still has too much bright area",
        mbench_score::metrics::DAY_TOO_DARK => "day still is too dark",
        mbench_score::metrics::LIGHT_DELTA_LOW => "night and day stills are too close in luma",
        mbench_score::metrics::CROWD_IN_BAND => "crowd is in the expected band",
        mbench_score::metrics::CROWD_LOW => "crowd is below the expected band",
        mbench_score::metrics::CROWD_HIGH => "crowd is above the expected band",
        _ => "",
    }
}

/// 0.1.3: a render-config token in plain words: `on`/`off`/`auto` capitalised,
/// known upscaler and frame generator names in their usual spelling, anything
/// else as recorded; "Not reported" when the run did not record it.
fn rc_word(t: Option<&str>) -> String {
    let Some(t) = t else { return "Not reported".into() };
    match t {
        "on" => "On".into(),
        "off" => "Off".into(),
        "auto" => "Auto".into(),
        "native" => "Native".into(),
        "quality" => "Quality".into(),
        "balanced" => "Balanced".into(),
        "performance" => "Performance".into(),
        "dlss" => "DLSS".into(),
        "fsr" => "FSR".into(),
        "fsr31" => "FSR 3.1".into(),
        "xess" => "XeSS".into(),
        "xefg" => "XeFG".into(),
        "mvfg" => "MVFG".into(),
        "dittosr" => "DittoSR".into(),
        "ditto" => "Ditto".into(),
        _ => t.to_string(),
    }
}

/// 0.1.3: the frame generation state in plain words: "Off" when it was off
/// (a generator chosen in the settings is not used then, so it is not shown),
/// "On", with the factor and generator when recorded ("On (2x, XeFG)"), and
/// "Not reported" when the run did not record the state.
pub fn frame_gen_plain(rc: &mbench_score::render::RenderConfig) -> String {
    match rc.frame_gen_on {
        None => "Not reported".into(),
        Some(false) => "Off".into(),
        Some(true) => {
            let extra: Vec<String> = [rc.frame_gen_factor.clone(), rc.frame_gen_generator.as_deref().map(|g| rc_word(Some(g)))].into_iter().flatten().collect();
            if extra.is_empty() {
                "On".into()
            } else {
                format!("On ({})", extra.join(", "))
            }
        }
    }
}

/// 0.1.3: the Render config rows in plain words, for the Details card and the
/// copied text. The render size is shown only when the run recorded it; with
/// only the output size the row says so in words (it used to read
/// `- > 2560x1440`), and frame generation reads `Off` instead of `off, xess`.
pub fn render_config_rows(rc: &mbench_score::render::RenderConfig) -> Vec<(String, String)> {
    let mut up = rc_word(rc.upscaler.as_deref());
    if let Some(v) = &rc.upscaler_version {
        up = if rc.upscaler.is_some() { format!("{up} {v}") } else { format!("version {v}") };
    }
    if let Some(o) = &rc.optiscaler_version {
        up.push_str(&format!(" (OptiScaler {o})"));
    }
    let mut mode = rc_word(rc.mode.as_deref());
    if let Some(r) = &rc.ratio {
        mode.push_str(&format!(" (scale {r})"));
    }
    let res = match (&rc.internal, &rc.output) {
        (Some(i), Some(o)) => format!("{i}, shown at {o}"),
        (None, Some(o)) => format!("{o} output; render size not reported"),
        (Some(i), None) => format!("{i}; output size not reported"),
        (None, None) => "Not reported".into(),
    };
    vec![
        ("Ray tracing".into(), rc_word(rc.rt.as_deref())),
        ("Upscaler".into(), up),
        ("Upscaler mode".into(), mode),
        ("Render resolution".into(), res),
        ("Frame generation".into(), frame_gen_plain(rc)),
        ("Anti-Lag 2".into(), rc_word(rc.anti_lag.as_deref())),
    ]
}

/// The Fixed-preset vs measured render config warning, when the observed render config
/// contradicts the preset; `None` for old runs without a render config or when they match.
pub fn preset_mismatch_text(preset: Option<&str>, rc: Option<&mbench_score::render::RenderConfig>) -> Option<String> {
    let (p, rc) = (preset?, rc?);
    let diff = mbench_score::render::preset_mismatch(p, rc);
    if diff.is_empty() {
        return None;
    }
    Some(format!(
        "{}: preset {p} but measured {}; not counted in the Fixed comparability class",
        mbench_score::render::PRESET_RENDER_MISMATCH,
        diff.join("; ")
    ))
}

/// "Warnings: CODE (plain meaning), ..." or "Warnings: none".
pub fn metric_warnings_line(codes: &[String]) -> String {
    if codes.is_empty() {
        return "Warnings: none".into();
    }
    let items: Vec<String> = codes
        .iter()
        .map(|c| {
            let plain = metric_warning_plain(c);
            if plain.is_empty() {
                c.clone()
            } else {
                format!("{c} ({plain})")
            }
        })
        .collect();
    format!("Warnings: {}", items.join(", "))
}

/// True for the informational in-band crowd note (not an issue warning).
pub fn crowd_in_band(code: &str) -> bool {
    code == mbench_score::metrics::CROWD_IN_BAND
}

/// Scene label from the pack table: "vista static"; "" when unknown.
pub fn scene_label(pack_id: &str, scene: u32) -> String {
    crate::args::EVERY.iter().find(|p| p.pack_id() == pack_id).and_then(|p| p.scene_names().get(scene as usize)).map(|n| n.replace('-', " ")).unwrap_or_default()
}

/// Table key of a scene label ("vista static" -> "vista-static").
pub fn scene_key(label: &str) -> String {
    label.replace(' ', "-")
}

/// One exclusion / warning code in plain words.
pub fn plain_code(code: &str) -> String {
    match code {
        "WEATHER_UNVERIFIED" => "weather not verified".into(),
        // smallfix item 10: the catalogue's note codes in short words (does the result count?).
        "DIRECTOR_DRIFT" => "the scene script ran a little slow; the result still counts".into(),
        "DIRECTOR_STALL" | "LONG_FRAMES" => "the game paused briefly; the result still counts".into(),
        "COUNTER_DISAGREE" => "the game's timer and the PC clock disagreed, so this measurement is left out".into(),
        "WINDOW_STALL" => "the game stalled during the measurement".into(),
        "DIRECTOR_REFUSED" => "the scripted run was refused a step".into(),
        "RUN_STOPPED" => "you stopped the run early; the scenes measured are kept".into(),
        "NO_METER" => "no frame-rate data was recorded".into(),
        "NO_WINDOWS" => "no measured stretch was found".into(),
        "ANCHOR_UNREACHED" => "the scene location could not be reached on this save; the scene was skipped".into(),
        c => c.to_lowercase().replace('_', " "),
    }
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// Plain warnings, deduplicated, in the order found.
/// 0.1.2: why a part cannot be shared, in plain words (`None` when its verdict
/// is valid). `part` names the part ("Standard", "Drive"...) when the run has
/// several; scenes are counted from 1 as on the results page.
pub fn not_valid_text(v: &mbench_score::Verdict, part: Option<&str>) -> Option<String> {
    use mbench_score::NotValid;
    let who = part.map_or_else(|| "This result".to_string(), |p| format!("The {p} part"));
    let why = match v.why.as_ref() {
        None if v.valid => return None,
        None => "it was not a valid run".to_string(),
        Some(NotValid::NoScore) => "it has no score".to_string(),
        Some(NotValid::Partial(m)) => match m.as_slice() {
            [] => "not every scene was measured".to_string(),
            [s] => format!("scene {} was not measured", s + 1),
            m => format!("scenes {} were not measured", m.iter().map(|s| (s + 1).to_string()).collect::<Vec<_>>().join(", ")),
        },
        Some(NotValid::Crashed) => "the game crashed during the run".to_string(),
        Some(NotValid::Excluded { scene: Some(s), code }) => format!("scene {} was left out ({})", s + 1, plain_code(code)),
        Some(NotValid::Excluded { scene: None, code }) => format!("a check failed ({})", plain_code(code)),
    };
    Some(format!("{who} cannot be uploaded: {why}. Run the test again to get a result you can upload."))
}

/// Missing scenes (0-based) that a check left out after they were measured, with the plain reason.
fn left_out(c: &Card) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = Vec::new();
    for e in c.launches.iter().flat_map(|l| l.excluded.iter()) {
        let Some((head, codes)) = e.split_once(": ") else { continue };
        let Some(n) = head.strip_prefix("scene ").and_then(|n| n.parse::<u32>().ok()) else { continue };
        if !c.missing_scenes.contains(&n) || out.iter().any(|(m, _)| *m == n) {
            continue;
        }
        let why: Vec<String> = codes.split(", ").filter(|c| !c.is_empty()).map(plain_code).collect();
        out.push((n, why.join("; ")));
    }
    out
}

/// Plain words for missing scenes: "left out" with the reason when a check dropped a measured
/// scene, "not reached" when the run never measured it.
pub fn missing_text(missing: &[u32], left_out: &[(u32, String)]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let not_reached: Vec<String> = missing.iter().filter(|m| !left_out.iter().any(|(n, _)| n == *m)).map(|m| (m + 1).to_string()).collect();
    for (n, why) in left_out {
        parts.push(if why.is_empty() { format!("scene {} left out by a check", n + 1) } else { format!("scene {} left out ({why})", n + 1) });
    }
    if !not_reached.is_empty() {
        parts.push(format!("scene {} not reached", not_reached.join(", ")));
    }
    if parts.is_empty() { "some scenes are missing".to_string() } else { parts.join("; ") }
}

/// A scene as the notes name it: "Scene 2 (Flight 1)" with its plain label (0.1.3:
/// was the table id, "Scene 2 (flight hwy)"), the unscored check scene "Check scene",
/// "Scene N" when the pack table does not name it.
fn note_scene(pack_id: &str, n: u32) -> String {
    let label = scene_label(pack_id, n);
    if label.is_empty() {
        return format!("Scene {}", n + 1);
    }
    match crate::args::scene_plain(&scene_key(&label), n) {
        p if p == "Check" => "Check scene".into(),
        p => format!("Scene {} ({p})", n + 1),
    }
}

fn warnings(c: &Card, pack_id: &str, have_pm: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    // A-3: the game logged a crash during the run.
    if !c.game_crashed.is_empty() {
        add("GAME_CRASHED: the game crashed during this run (its own crash log has an entry inside the run); the scenes measured before it are kept, but the run is incomplete".into());
    }
    // A-4: the card's memory budget fell inside a window.
    for s in c.scenes.iter().filter(|s| s.vram_drop) {
        let who = note_scene(pack_id, s.scene);
        let who = who.strip_prefix("Scene ").map_or_else(|| who.replacen("Check", "check", 1), |r| format!("scene {r}"));
        add(format!("VRAM drop in {who}: the card's memory budget fell 5 % or more during a measured stretch, so its fps may be lower for that reason"));
    }
    for l in &c.launches {
        for e in &l.excluded {
            let Some((head, codes)) = e.split_once(": ") else { continue };
            let who = match head.strip_prefix("scene ").and_then(|n| n.parse::<u32>().ok()) {
                Some(n) => note_scene(pack_id, n),
                None => "Run".to_string(),
            };
            for code in codes.split(", ").filter(|c| !c.is_empty()) {
                // 0.1.3: the same plain sentence as the "Notes from the run" card;
                // the short phrase only for a code that card does not know
                // (it used to print `director budget`).
                add(format!("{who}: {}", run_end_note(code).unwrap_or_else(|| plain_code(code))));
            }
        }
    }
    if c.partial {
        add(format!("Partial result: {}", missing_text(&c.missing_scenes, &left_out(c))));
    }
    if let (None, Some(r)) = (c.score, c.no_score_reason) {
        add(format!("No score: {}", plain_code(r)));
    }
    if c.frame_gen_on {
        add("Frame generation was on: fps may count generated frames".into());
    }
    if let Some(w) = preset_mismatch_text(c.preset.first().map(String::as_str), c.render_config.as_ref()) {
        add(w);
    }
    let capped: Vec<String> = c.scenes.iter().filter(|s| s.cap_limited).map(|s| (s.scene + 1).to_string()).collect();
    if !capped.is_empty() {
        add(format!("Capped: scene {} sits at a frame cap (within 5 % of it, with steady frame times), so it may measure the cap, not the GPU (CAP_LIMITED)", capped.join(", ")));
    }
    if c.pack_sha256.len() > 1 {
        add("The launches used different pack contents".into());
    }
    if c.personal {
        add("My settings run: your own in-game settings were used, so this result is personal and not comparable with fixed-preset runs or leaderboards".into());
    }
    if !have_pm {
        add("No frame-time capture for this run (1 % low unavailable)".into());
    }
    if c.optiscaler_fps {
        add(mbench_score::forkoverlay::WARNING.into());
    }
    // smallfix item 6: the run log's adapter check disagreed with the game's own GPU line.
    if c.adapter_mismatch {
        add(format!("Graphics card mismatch (ADAPTER_MISMATCH): {}", mbench_score::ADAPTER_MISMATCH_TEXT));
    }
    out
}

/// smallfix item 6: the setup row naming the program the game ran as.
pub const GAME_PROGRAM: &str = "Game program";

/// The hardware and settings block: only what the card recorded, one (label, value) per line.
/// Graphics and driver lines appear only when the run itself recorded them (a
/// current-machine fallback GPU is for local viewing, not this run's hardware).
fn setup_lines(c: &Card, gpu_source: GpuSource) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, val: Option<String>| {
        if let Some(x) = val.filter(|x| !x.is_empty()) {
            v.push((k.to_string(), x));
        }
    };
    if gpu_source == GpuSource::Recorded {
        add("Graphics", c.gpu.as_ref().map(|g| g.name.clone()));
        add("Driver", c.gpu.as_ref().and_then(|g| g.driver.clone()));
    }
    if let Some(h) = &c.hardware {
        add("CPU", h.cpu_model.as_ref().map(|m| h.cpu_threads.map_or(m.clone(), |t| format!("{m} ({t} threads)"))));
        add("Memory", h.ram_gb.map(|g| format!("{g} GB")));
        add("Windows build", h.os_build.map(|b| b.to_string()));
    }
    if let Some(d) = &c.pdh {
        add("CPU load", d.cpu_avg_pct.map(|a| d.cpu_busiest_core_avg_pct.map_or(format!("{a:.0} % average"), |b| format!("{a:.0} % avg, busiest core {b:.0} %"))));
        let gb = |mb: f64| format!("{:.1} GB", mb / 1024.0);
        // 0.1.5: the installed size with the one memory rule (the share file's bucket).
        let ram = d.ram_used_peak_mb.map(|r| d.ram_total_mb.map_or(format!("RAM {}", gb(r)), |t| format!("RAM {} of {}", gb(r).trim_end_matches(" GB"), crate::pages::ram_text(t))));
        let both = [ram, d.vram_peak_mb.map(|v| format!("GPU memory {}", gb(v)))].into_iter().flatten().collect::<Vec<_>>().join(", ");
        add("Peak memory", Some(both));
    }
    add("Progress overlay", match c.overlay.as_slice() {
        [] => None,
        [true] => Some("shown during the run".into()),
        [false] => Some("not shown".into()),
        _ => Some("mixed (overlay on and off)".into()),
    });
    add("Console profile", c.console.first().cloned());
    add("Resolution", c.resolution.first().cloned());
    add("Game window", c.display.first().cloned());
    if c.personal {
        add(SETTINGS_MODE, Some("My settings (personal, not comparable)".into()));
        for (k, v) in &c.my_settings {
            add(&format!("In-game {}", k.replace('_', " ")), Some(v.clone()));
        }
    }
    add("Preset", c.preset.first().cloned());
    // smallfix item 6: the program the game ran as (a runtime's own engine exe).
    add(GAME_PROGRAM, (!c.engine_exe.is_empty()).then(|| c.engine_exe.join(", ")));
    // cardfix: the render config's phrase (0.1.3: in plain words, `Off`), as the card's `Frame generation:` line;
    // the layer's FGOutput label (a generator name, never on/off) only for a run without one.
    let fg_row = match &c.render_config {
        Some(rc) => Some(frame_gen_plain(rc)),
        None => c.frame_gen.clone().or_else(|| c.frame_gen_on.then(|| "on".to_string())),
    };
    add("Frame generation", fg_row);
    add("Game build", c.runtime_builds.first().cloned());
    add("Runtime", c.runtime.first().cloned());
    add("Test", c.pack_id.first().cloned());
    v
}

/// A-22: the PresentMode mix of one scene as text (`Independent Flip 98 %, Composed Flip 2 %`):
/// the windows' shares averaged, largest first; `None` without the data.
pub fn present_mix(pm: &[PmWindow], scene: u32) -> Option<String> {
    let w: Vec<&PmWindow> = pm.iter().filter(|w| w.scene == scene && !w.present_modes.is_empty()).collect();
    if w.is_empty() {
        return None;
    }
    let mut acc: Vec<(String, f64)> = Vec::new();
    for (k, p) in w.iter().flat_map(|w| w.present_modes.iter()) {
        match acc.iter_mut().find(|(l, _)| l == k) {
            Some(a) => a.1 += p,
            None => acc.push((k.clone(), *p)),
        }
    }
    acc.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Some(acc.iter().map(|(k, p)| format!("{k} {:.0} %", p / w.len() as f64)).collect::<Vec<_>>().join(", "))
}

// ---------- tiny JSON helpers (serde_json is not a direct dependency of this crate) ----------

fn skip_ws(s: &str, mut pos: usize) -> usize {
    let b = s.as_bytes();
    while pos < b.len() && b[pos].is_ascii_whitespace() {
        pos += 1;
    }
    pos
}

/// Byte index just after `"key" :` when `key` is a member of the object text `s`.
/// Only a key at the start of an object or after a comma matches (not a string value).
pub(crate) fn json_member_start(s: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let b = s.as_bytes();
    let mut from = 0;
    while let Some(rel) = s[from..].find(&needle) {
        let i = from + rel;
        let prev = s[..i].bytes().rev().find(|c| !c.is_ascii_whitespace());
        if matches!(prev, Some(b'{') | Some(b',')) {
            let mut j = i + needle.len();
            j = skip_ws(s, j);
            if b.get(j) == Some(&b':') {
                return Some(j + 1);
            }
        }
        from = i + needle.len();
    }
    None
}

/// Parse a JSON string starting at or after `pos`; returns the unescaped value and the
/// byte index after its closing quote.
pub(crate) fn json_string_at(s: &str, pos: usize) -> Option<(String, usize)> {
    let mut it = s[pos..].char_indices().peekable();
    while let Some(&(_, c)) = it.peek() {
        if c.is_whitespace() {
            it.next();
        } else {
            break;
        }
    }
    match it.next()? {
        (_, '"') => {}
        _ => return None,
    }
    let mut out = String::new();
    while let Some((idx, c)) = it.next() {
        match c {
            '"' => return Some((out, pos + idx + 1)),
            '\\' => {
                let (_, e) = it.next()?;
                match e {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'u' => {
                        let mut v = 0u32;
                        for _ in 0..4 {
                            let (_, h) = it.next()?;
                            v = v * 16 + h.to_digit(16)?;
                        }
                        out.push(char::from_u32(v).unwrap_or('?'));
                    }
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
    }
    None
}

/// The balanced `{...}` or `[...]` starting at or after `pos` (strings respected).
pub(crate) fn json_span_at(s: &str, pos: usize) -> Option<(&str, usize)> {
    let b = s.as_bytes();
    let start = skip_ws(s, pos);
    let open = *b.get(start)?;
    let close = match open {
        b'{' => b'}',
        b'[' => b']',
        _ => return None,
    };
    let mut i = start;
    let mut depth = 0i32;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            c if c == open => {
                depth += 1;
                i += 1;
            }
            c if c == close => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some((&s[start..i], i));
                }
            }
            _ => i += 1,
        }
    }
    None
}

pub(crate) fn json_field_str(s: &str, key: &str) -> Option<String> {
    let pos = json_member_start(s, key)?;
    json_string_at(s, pos).map(|(v, _)| v)
}

pub(crate) fn json_field_u64(s: &str, key: &str) -> Option<u64> {
    let mut pos = skip_ws(s, json_member_start(s, key)?);
    let b = s.as_bytes();
    let start = pos;
    while pos < b.len() && b[pos].is_ascii_digit() {
        pos += 1;
    }
    (pos > start).then(|| s[start..pos].parse::<u64>().ok()).flatten()
}

/// Every `{...}` object directly inside a JSON array starting at `pos`.
pub(crate) fn json_array_objects_at(s: &str, pos: usize) -> Option<Vec<&str>> {
    let (arr, _) = json_span_at(s, pos)?;
    if !arr.starts_with('[') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 1;
    let b = arr.as_bytes();
    while i < b.len() - 1 {
        i = skip_ws(arr, i);
        if i >= b.len() - 1 {
            break;
        }
        match b[i] {
            b'{' => {
                let (obj, next) = json_span_at(arr, i)?;
                out.push(obj);
                i = next;
            }
            b',' => i += 1,
            _ => return None,
        }
    }
    Some(out)
}

// ---------- GPU detection: recorded adapter first, current PC fallback for local viewing ----------

fn strip_ansi(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d == 'm' {
                    break;
                }
            }
            continue;
        }
        o.push(c);
    }
    o
}

fn clean_gpu_name(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(c, '\\' | '/')).take(80).collect::<String>().trim().to_string()
}

fn clean_driver(s: &str) -> Option<String> {
    let t: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | '(' | ')' | ' ')).take(40).collect();
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

fn hex_id(v: Option<u64>) -> String {
    v.map(|x| format!("0x{:04x}", x & 0xffff)).unwrap_or_default()
}

fn make_gpu(name: &str, vendor: Option<u64>, device: Option<u64>, driver: Option<String>) -> Option<GpuInfo> {
    let name = clean_gpu_name(name);
    if name.is_empty() {
        return None;
    }
    Some(GpuInfo { name, vendor_id: hex_id(vendor), device_id: hex_id(device), driver: driver.and_then(|d| clean_driver(&d)) })
}

fn hex_after(s: &str, key: &str) -> Option<u64> {
    let i = s.find(key)? + key.len();
    let h: String = s[i..].chars().take_while(|c| c.is_ascii_hexdigit()).take(4).collect();
    u64::from_str_radix(&h, 16).ok()
}

/// The real adapter mbench recorded at launch: `lbench.log.jsonl`
/// `RUN_START` `attrs.adapter`, preferring the `ADAPTER_CHECK` adapter chosen
/// after the run against the runtime banner (the adapter the game ran on).
pub fn gpu_from_adapter_log(text: &str) -> Option<GpuInfo> {
    let parse = |line: &str| -> Option<GpuInfo> {
        let attrs_pos = json_member_start(line, "attrs")?;
        let (attrs, _) = json_span_at(line, attrs_pos)?;
        let adapter_pos = json_member_start(attrs, "adapter")?;
        let (ad, _) = json_span_at(attrs, adapter_pos)?;
        let name = json_field_str(ad, "name")?;
        let vendor = json_field_u64(ad, "vendor_id");
        let device = json_field_u64(ad, "device_id");
        let driver = json_field_str(ad, "umd_version");
        make_gpu(&name, vendor, device, driver)
    };
    let mut start: Option<GpuInfo> = None;
    let mut chosen: Option<GpuInfo> = None;
    for line in text.lines() {
        if !line.contains("adapter") {
            continue;
        }
        match json_field_str(line, "code").as_deref() {
            Some("RUN_START") => {
                if start.is_none() {
                    start = parse(line);
                }
            }
            Some("ADAPTER_CHECK") => {
                if let Some(g) = parse(line) {
                    chosen = Some(g);
                }
            }
            _ => {}
        }
    }
    chosen.or(start)
}

/// The launcher banner's `gpu  NAME (vendor 0x...., device 0x....), driver VERSION` line.
pub fn gpu_from_play_log(text: &str) -> Option<GpuInfo> {
    for raw in text.lines() {
        let line = strip_ansi(raw.trim_end_matches('\r'));
        let Some(rest) = line.strip_prefix("gpu") else { continue };
        if !rest.starts_with("  ") {
            continue;
        }
        let rest = rest.trim();
        let name_end = rest.find(" (vendor").or_else(|| rest.find(',')).unwrap_or(rest.len());
        let vendor = hex_after(rest, "vendor 0x");
        let device = hex_after(rest, "device 0x");
        let driver = rest.find(", driver ").and_then(|i| {
            let tail = &rest[i + ", driver ".len()..];
            tail.split(|c: char| c.is_whitespace() || c == ',' || c == '(').next().filter(|d| !d.is_empty()).map(str::to_string)
        });
        if let Some(g) = make_gpu(&rest[..name_end], vendor, device, driver) {
            return Some(g);
        }
    }
    None
}

fn system_gpu() -> Option<GpuInfo> {
    let g = mbench_detect::sys::real_gpu().ok()?;
    make_gpu(&g.name, Some(u64::from(g.vendor_id)), Some(u64::from(g.device_id)), g.umd_version)
}

fn read_capped_text(path: &Path, cap: u64) -> Option<String> {
    let b = mbench_detect::fsread::read_capped(path, cap).ok()?;
    String::from_utf8(b).ok()
}

/// A session part folder can read the adapter record its launch folder kept (`session-part.json`).
fn session_launch_dir(dir: &Path) -> Option<std::path::PathBuf> {
    let text = read_capped_text(&dir.join("session-part.json"), 4096)?;
    let name = json_field_str(&text, "launch_folder")?;
    let ok = name.starts_with("director-") && name.len() <= 40 && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    if !ok {
        return None;
    }
    let base = dir.parent()?.join(name);
    (mbench_vicehook::verify::check_path(&base).is_ok() && mbench_detect::fsread::is_plain_dir(&base)).then_some(base)
}

fn adapter_gpu_from_dir(dir: &Path) -> Option<GpuInfo> {
    let text = read_capped_text(&dir.join("lbench.log.jsonl"), 16 * 1024 * 1024)?;
    gpu_from_adapter_log(&text)
}

/// small item 6: the codes of the last `RUN_END` line of a run log (`attrs.codes`, comma
/// separated). Only code-shaped words (A-Z, 0-9, `_`, at most 48 long) are kept.
pub fn run_end_codes_of(text: &str) -> Vec<String> {
    let Some(line) = text.lines().rev().find(|l| l.contains("\"code\":\"RUN_END\"")) else { return Vec::new() };
    let codes = json_member_start(line, "attrs").and_then(|p| json_span_at(line, p)).and_then(|(attrs, _)| json_field_str(attrs, "codes")).unwrap_or_default();
    note_codes(codes.split(','))
}

/// Code tokens only (upper case, digits, `_`, at most 48 bytes), first of each kept.
fn note_codes<'a>(codes: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in codes.map(str::trim) {
        let ok = !c.is_empty() && c.len() <= 48 && c.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if ok && !out.iter().any(|x| x == c) {
            out.push(c.to_string());
        }
    }
    out
}

/// The run's note codes for a run folder: a part of a one-launch run uses its own
/// `pack-run.json` codes (0.1.3: only its own scenes' codes plus the launch's; its
/// copied run log lists the whole launch's, which showed DIRECTOR_STALL on every
/// part); else the `RUN_END` codes of its own run log, else its launch folder's.
fn run_end_codes_for_dir(dir: &Path) -> Vec<String> {
    if dir.join("session-part.json").is_file() {
        if let Some(rec) = read_capped_text(&dir.join(mbench_score::record::FILE), 4 * 1024 * 1024).and_then(|t| mbench_score::record::PackRunRecord::parse(&t)) {
            return note_codes(rec.codes.iter().map(String::as_str));
        }
    }
    let read = |d: &Path| read_capped_text(&d.join("lbench.log.jsonl"), 16 * 1024 * 1024);
    read(dir).or_else(|| session_launch_dir(dir).and_then(|b| read(&b))).map(|t| run_end_codes_of(&t)).unwrap_or_default()
}

/// small item 6: one plain sentence for a run note code; `None` for a code the launcher
/// does not know (shown by its code only).
pub fn run_end_note(code: &str) -> Option<String> {
    let own = match code {
        "DIRECTOR_SPIKE" => Some("The benchmark plugin took one unusually long step during a scene. The result still counts."),
        "DIRECTOR_BUDGET" => Some("The benchmark plugin used more time than allowed during a measurement, so that measurement is not counted."),
        _ => None,
    };
    if let Some(t) = own {
        return Some(t.to_string());
    }
    let e = crate::errors::lookup(code);
    (e.known && !e.what.is_empty()).then(|| e.what.to_string())
}

fn play_log_gpu_from_dir(dir: &Path) -> Option<GpuInfo> {
    let text = read_capped_text(&dir.join("logs").join("play.log"), 64 * 1024 * 1024)?;
    gpu_from_play_log(&text)
}

/// The GPU/driver for a run folder: the adapter the run's own artifacts recorded
/// (`lbench.log.jsonl`, else the play.log banner), else this PC's real GPU for local
/// viewing. Nothing here leaves the machine.
pub fn gpu_for_dir(dir: &Path) -> (Option<GpuInfo>, GpuSource) {
    if let Some(g) = adapter_gpu_from_dir(dir).or_else(|| session_launch_dir(dir).and_then(|b| adapter_gpu_from_dir(&b))) {
        return (Some(g), GpuSource::Recorded);
    }
    if let Some(g) = play_log_gpu_from_dir(dir) {
        return (Some(g), GpuSource::Recorded);
    }
    match system_gpu() {
        Some(g) => (Some(g), GpuSource::CurrentMachine),
        None => (None, GpuSource::Unknown),
    }
}

/// Load one run folder's score card and PresentMon windows with its GPU filled
/// (recorded in the run when available, else this PC's adapter).
pub fn load_card(dir: &Path, tz_min: Option<i32>) -> (Card, Vec<PmWindow>) {
    let input = mbench_score::load::load_run(dir, tz_min);
    let pm = input.meta.pm_windows.clone();
    let (gpu, _) = gpu_for_dir(dir);
    (mbench_score::build_card(&[input], gpu), pm)
}

fn from_card_with(c: &Card, pm: &[PmWindow], gpu_source: GpuSource) -> Report {
    let pack_id = c.pack_id.first().cloned().unwrap_or_default();
    let scenes: Vec<SceneRow> = c
        .scenes
        .iter()
        .map(|s| SceneRow {
            scene: s.scene,
            name: scene_label(&pack_id, s.scene),
            fps_median: s.fps_median,
            fps_min: s.fps_min,
            cv_pct: s.cv_pct,
            noise: s.noise.to_string(),
            low1_fps: s.low1_fps,
            p99_ms: s.p99_ms,
            low01_fps: s.low01_fps,
            longest_ms: s.longest_ms,
            rendered_fps: s.rendered_fps,
            displayed_fps: median(pm.iter().filter(|w| w.scene == s.scene).filter_map(|w| w.displayed_avg_fps).collect()),
            hitches_per_min: s.hitches_per_min,
            gpu_bound_pct: s.gpu_bound_pct,
            crowd: s.crowd.map(|c| (c.peds, c.vehicles)),
            p50_ms: s.p50_ms,
            p90_ms: s.p90_ms,
            p95_ms: s.p95_ms,
            p999_ms: s.p999_ms,
            min_frame_fps: s.min_frame_fps,
            pct_gt_33ms: s.pct_gt_33ms,
            pct_gt_50ms: s.pct_gt_50ms,
            low_1s_fps: s.low_1s_fps,
            still: s.still.clone(),
            motion: s.motion.clone(),
            warnings: s.warnings.iter().map(|w| (*w).to_string()).collect(),
            vram_headroom: s.vram_headroom.clone(),
            frame_gen_ratio: s.frame_gen_ratio,
        })
        .collect();
    let short = |v: &[String]| v.first().map(|s| s.chars().take(12).collect::<String>());
    let overlay = match c.overlay.as_slice() {
        [true] => Some(true),
        [false] => Some(false),
        _ => None,
    };
    let preset_text = if c.personal {
        "My settings".to_string()
    } else {
        c.preset.first().map(|p| p.replace('-', " ")).unwrap_or_default()
    };
    let fps_basis = if c.rendered_fps.is_some() { FpsBasis::Rendered } else { FpsBasis::Meter };
    Report {
        pack_id: pack_id.clone(),
        score: c.score,
        partial: c.partial,
        frame_gen_on: c.frame_gen_on,
        overall_fps: c.rendered_fps.or_else(|| c.score.map(|s| s * c.reference_fps / 100.0)),
        low1_fps: c.low1_fps,
        p99_ms: median(scenes.iter().filter_map(|s| s.p99_ms).collect()),
        warnings: warnings(c, &pack_id, !pm.is_empty()),
        series: pm.iter().map(|w| (w.scene, w.p99_ms, 1000.0 / w.low1_fps)).collect(),
        fp: Fingerprint { pack: short(&c.pack_sha256), game_build: c.runtime_builds.first().cloned(), driver: c.gpu.as_ref().and_then(|g| g.driver.clone()), frame_gen: c.frame_gen.clone() },
        no_score: c.no_score_reason.map(plain_code),
        windows: pm.iter().filter_map(|w| Some(WinRow { scene: w.scene, secs: w.secs?, hitches: w.hitch_50? })).collect(),
        setup: {
            let mut v = setup_lines(c, gpu_source);
            // A-22: how the frames reached the screen, per scene.
            for s in &c.scenes {
                if let Some(t) = present_mix(pm, s.scene) {
                    v.push((format!("Present mode, scene {}", s.scene + 1), t));
                }
            }
            v
        },
        crash: mbench_detect::crash::classify(&card_evidence(c)),
        scenes,
        gpu: c.gpu.as_ref().map(gpu_card),
        gpu_source,
        quick: c.quick,
        untested_runtime: false,
        personal: c.personal,
        my_settings: c.my_settings.clone(),
        score_basis: c.score_basis,
        fps_basis,
        rendered_fps: c.rendered_fps,
        frame_gen_fps: c.frame_gen_fps,
        console: c.console.first().cloned(),
        resolution: c.resolution.first().cloned(),
        preset: c.preset.first().cloned(),
        preset_text,
        comparability: c.comparability.first().cloned(),
        builds: c.builds.clone(),
        runtime: c.runtime.clone(),
        launcher: c.builds.iter().find_map(|b| b.launcher.clone()),
        backend: c.builds.iter().find_map(|b| b.backend.clone()),
        expected_scenes: c.expected_scenes,
        missing_scenes: c.missing_scenes.clone(),
        check_scenes: c.unscored_scenes.len(),
        stress_scenes: c.stress_scenes.len(),
        run_end_codes: Vec::new(),
        left_out: left_out(c),
        save_bucket: c.save_bucket.first().cloned(),
        overlay,
        game_crashed: c.game_crashed.clone(),
        screenshots: c.screenshots,
        frame_gen_ratio: c.frame_gen_ratio,
        light_deltas: c.light_deltas.clone(),
        vram_headroom: c.vram_headroom.clone(),
        render_config: c.render_config.clone(),
        low01_fps: c.low01_fps,
        longest_ms: c.longest_ms,
        worst_1s_fps: c.worst_1s_fps,
        pipelines: c.pipelines,
        optiscaler_fps: c.optiscaler_fps,
        key_na: mbench_score::key_na_reason(c),
        verdict: c.verdict(),
    }
}

pub fn from_card(c: &Card, pm: &[PmWindow]) -> Report {
    let source = if c.gpu.is_some() { GpuSource::Recorded } else { GpuSource::Unknown };
    from_card_with(c, pm, source)
}

/// What the score card already knows about how the run ended.
pub fn card_evidence(c: &Card) -> mbench_detect::crash::Evidence {
    use mbench_detect::crash::Evidence;
    // A crash entry reads like `0xc0000005` or `module+0x1 ...`; only a leading hex word is an exception code.
    let codes = c.game_crashed.iter().filter_map(|g| g.split_whitespace().next()).filter(|w| w.trim_start_matches("0x").len() == 8 && w.trim_start_matches("0x").bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string).collect();
    Evidence { tdr_events: 0, exception_codes: codes, device_removed_logged: false, vram_drop: c.scenes.iter().any(|s| s.vram_drop), run_codes: c.crashes.iter().map(|k| k.code.to_string()).collect(), game_crashed: !c.game_crashed.is_empty() }
}

/// The setup line that marks a "My settings" run (M2).
pub const SETTINGS_MODE: &str = "Settings mode";

impl Report {
    /// M2: a "My settings" (personal) run.
    pub fn personal(&self) -> bool {
        self.personal || self.setup.iter().any(|(k, _)| k == SETTINGS_MODE)
    }

    /// The setup line of `key`, when present.
    pub fn setup_value(&self, key: &str) -> Option<String> {
        self.setup.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    /// Any R32 metric recorded at run level or on any scene (old runs have none).
    pub fn has_extra_metrics(&self) -> bool {
        self.frame_gen_ratio.is_some() || self.vram_headroom.is_some() || !self.light_deltas.is_empty() || self.scenes.iter().any(SceneRow::has_metrics)
    }

    /// A report with nothing in it (placeholder while a run loads).
    pub fn empty() -> Report {
        Report {
            pack_id: String::new(),
            score: None,
            partial: false,
            frame_gen_on: false,
            overall_fps: None,
            low1_fps: None,
            p99_ms: None,
            scenes: vec![],
            warnings: vec![],
            series: vec![],
            fp: Fingerprint::default(),
            no_score: None,
            windows: vec![],
            setup: vec![],
            crash: None,
            gpu: None,
            gpu_source: GpuSource::Unknown,
            quick: false,
            untested_runtime: false,
            personal: false,
            my_settings: vec![],
            score_basis: "meter",
            fps_basis: FpsBasis::Meter,
            rendered_fps: None,
            frame_gen_fps: None,
            console: None,
            resolution: None,
            preset: None,
            preset_text: String::new(),
            comparability: None,
            builds: vec![],
            runtime: vec![],
            launcher: None,
            backend: None,
            expected_scenes: 0,
            missing_scenes: vec![],
            check_scenes: 0,
            stress_scenes: 0,
            run_end_codes: Vec::new(),
            left_out: vec![],
            save_bucket: None,
            overlay: None,
            game_crashed: vec![],
            screenshots: 0,
            frame_gen_ratio: None,
            light_deltas: vec![],
            vram_headroom: None,
            render_config: None,
            low01_fps: None,
            longest_ms: None,
            worst_1s_fps: None,
            pipelines: None,
            optiscaler_fps: false,
            key_na: None,
            verdict: mbench_score::Verdict::default(),
        }
    }

    /// smallfix item 7: the "Since your last run" line when nothing compares:
    /// a personal run, a run without a comparability key (with the reason), or
    /// simply no earlier match.
    pub fn no_compare_text(&self) -> String {
        if self.personal() {
            "My settings runs are personal and are not compared with other runs.".to_string()
        } else if let Some(why) = &self.key_na {
            format!("This run has no comparability key, so it is compared with nothing: {why}.")
        } else {
            "No earlier run with the same test, length and settings was found.".to_string()
        }
    }

    /// Plain copyable summary (no paths, no names, no coordinates).
    pub fn summary_text(&self, title: &str) -> String {
        let mut o = format!("Medusa Bench - {title}\n");
        match self.score {
            Some(s) => o.push_str(&format!("Score {s:.1}{}\n", if self.partial { " (partial)" } else { "" })),
            None => o.push_str("Score: none\n"),
        }
        if let Some(r) = self.rendered_fps {
            o.push_str(&format!("Rendered fps {r:.1}\n"));
        } else if let Some(f) = self.overall_fps {
            o.push_str(&format!("Game meter fps {f:.1} (rendered fps not recorded)\n"));
        } else {
            o.push_str("Rendered fps: not recorded\n");
        }
        if let Some(g) = self.frame_gen_fps {
            if self.rendered_fps.is_none_or(|r| (g - r).abs() > 0.5) {
                o.push_str(&format!("With frame generation {g:.1} fps\n"));
            }
        }
        if let Some(l) = self.low1_fps {
            o.push_str(&format!("1 % low {l:.1} fps\n"));
        }
        if let Some(l) = self.low01_fps {
            o.push_str(&format!("0.1 % low {l:.1} fps\n"));
        }
        if let Some(p) = self.p99_ms {
            o.push_str(&format!("p99 frame time {p:.1} ms\n"));
        }
        if let Some(m) = self.longest_ms {
            o.push_str(&format!("Longest frame {m:.1} ms\n"));
        }
        if let Some(w) = self.worst_1s_fps {
            o.push_str(&format!("Worst 1 s {w:.1} fps\n"));
        }
        if self.pipelines.is_some() {
            if let Some(g) = hud_groups(self).into_iter().find(|g| g.title == "Shader pipelines") {
                let rows: Vec<String> = g.rows.iter().map(|(k, v)| format!("{} {v}", k.to_lowercase())).collect();
                o.push_str(&format!("Shader pipelines: {}\n", rows.join(", ")));
            }
        }
        if let Some(r) = self.frame_gen_ratio {
            o.push_str(&format!("{}\n", fg_ratio_line(r)));
        }
        if let Some(v) = &self.vram_headroom {
            o.push_str(&format!("VRAM headroom: {}\n", vram_detail_body(v)));
        }
        for d in &self.light_deltas {
            o.push_str(&format!("{}\n", light_delta_line(d)));
        }
        if self.gpu_source == GpuSource::Recorded {
            let graphics = self.setup_value("Graphics").or_else(|| self.setup_value("GPU"));
            if let Some(x) = graphics {
                o.push_str(&format!("Graphics {x}\n"));
            }
            if let Some(x) = self.setup_value("Driver").or_else(|| self.fp.driver.clone()) {
                o.push_str(&format!("Driver {x}\n"));
            }
        } else {
            o.push_str("Graphics: not recorded in this run\n");
        }
        if let Some(x) = self.setup_value("CPU") {
            o.push_str(&format!("CPU {x}\n"));
        }
        if let Some(x) = self.setup_value("Memory") {
            o.push_str(&format!("Memory {x}\n"));
        }
        if let Some(x) = self.fp.game_build.clone().or_else(|| self.setup_value("Game build")) {
            o.push_str(&format!("Game build {x}\n"));
        }
        if let Some(x) = self.setup_value("Runtime") {
            o.push_str(&format!("Runtime {x}\n"));
        }
        if let Some(x) = self.setup_value(GAME_PROGRAM) {
            o.push_str(&format!("{GAME_PROGRAM} {x}\n"));
        }
        if let Some(why) = &self.key_na {
            o.push_str(&format!("Comparability key: n/a ({why})\n"));
        }
        let preset = if self.preset_text.is_empty() { self.setup_value("Preset").unwrap_or_default() } else { self.preset_text.clone() };
        if !preset.is_empty() {
            o.push_str(&format!("Preset {preset}\n"));
        }
        if let Some(rc) = &self.render_config {
            let rows: Vec<String> = render_config_rows(rc).into_iter().map(|(k, v)| format!("{k} {v}")).collect();
            o.push_str(&format!("Render config: {}\n", rows.join("; ")));
        }
        if self.quick {
            o.push_str("Run length: Standard benchmark (shortened)\n");
        }
        if self.personal() {
            o.push_str("Settings mode: My settings (personal, not comparable)\n");
        }
        for s in &self.scenes {
            let mut line = format!("Scene {} {}: {:.1} fps (min {:.1}, {})", s.scene + 1, s.name, s.fps_median, s.fps_min, s.noise);
            if let Some(r) = s.rendered_fps {
                if (r - s.fps_median).abs() >= 0.05 {
                    line.push_str(&format!(", rendered {r:.1} fps"));
                }
            }
            if let Some(l) = s.low1_fps {
                line.push_str(&format!(", 1% low {l:.1} fps"));
            }
            if let Some(p) = s.p99_ms {
                line.push_str(&format!(", p99 {p:.1} ms"));
            }
            if let Some(h) = s.hitches_per_min {
                line.push_str(&format!(", {h:.1} stutters/min"));
            }
            o.push_str(&line);
            o.push('\n');
            if let Some(l) = frame_bands_line(s) {
                o.push_str(&format!("  {l}\n"));
            }
            if let Some(st) = &s.still {
                o.push_str(&format!("  {}\n", still_line(st)));
            }
            if let Some(m) = &s.motion {
                o.push_str(&format!("  {}\n", motion_line(m)));
            }
            if let Some(v) = &s.vram_headroom {
                o.push_str(&format!("  VRAM headroom: {}\n", vram_detail_body(v)));
            }
            if let Some(r) = s.frame_gen_ratio {
                o.push_str(&format!("  {}\n", fg_ratio_line(r)));
            }
            // Copied text keeps only real warnings; "Warnings: none" is left to Details.
            if s.has_metrics() && !s.warnings.is_empty() {
                o.push_str(&format!("  {}\n", metric_warnings_line(&s.warnings)));
            }
        }
        for w in &self.warnings {
            o.push_str(&format!("Note: {w}\n"));
        }
        o
    }
}

/// Read one run folder (plain files, capped reads, inside `mbench-score`).
pub fn load(dir: &Path, tz_min: Option<i32>) -> Report {
    let input = mbench_score::load::load_run(dir, tz_min);
    let pm = input.meta.pm_windows.clone();
    let recorded = input.meta.recorded_runtime;
    let (gpu, gpu_source) = gpu_for_dir(dir);
    let card = mbench_score::build_card(&[input], gpu);
    let mut r = from_card_with(&card, &pm, gpu_source);
    if recorded {
        r.untested_runtime = true;
        r.setup.push((RUNTIME_KEY.to_string(), UNTESTED_RUNTIME.to_string()));
    }
    // The run folder adds what Windows saw (driver resets, error reports).
    let mut ev = card_evidence(&card);
    let os = mbench_detect::crash::evidence_from_dir(dir);
    ev.tdr_events = os.tdr_events;
    ev.exception_codes.extend(os.exception_codes);
    r.crash = mbench_detect::crash::classify(&ev);
    if let Some(l) = crate::warmup::setup_line(dir) {
        r.setup.push(l);
    }
    r.run_end_codes = run_end_codes_for_dir(dir);
    let rec = std::fs::read_to_string(dir.join(mbench_score::display::FILE)).ok().and_then(|t| mbench_score::display::DisplayRecord::parse(&t));
    if let Some(v) = rec.as_ref().map(focus_text) {
        r.setup.push(("Focus keeper".to_string(), v));
    }
    if let Some(v) = rec.as_ref().and_then(elevated_text) {
        r.setup.push(("Administrator window".to_string(), v));
    }
    r
}

/// S-TESTER-UI: the setup line of a run on the player's own accepted copy.
pub const RUNTIME_KEY: &str = "Runtime";
pub const UNTESTED_RUNTIME: &str = "untested runtime (your own accepted copy; cannot be submitted yet)";

/// uiwire item 3b: the advisory line when an administrator window kept the game
/// from the front (counted under FOCUS_BLOCKED_ELEVATED, never a program name).
pub fn elevated_text(d: &mbench_score::display::DisplayRecord) -> Option<String> {
    let n = *d.focus_thieves.get(ELEVATED_KEY)?;
    (n > 0).then(|| format!("in front of the game {n} time{}; minimise administrator windows before a run", if n == 1 { "" } else { "s" }))
}

/// The display.json key of the administrator-window count (focuskeep's code).
const ELEVATED_KEY: &str = mbench_sweep::focuskeep::FOCUS_BLOCKED_ELEVATED;

/// G6: what the focus keeper saw in display.json: who held the foreground, and how often it acted.
pub fn focus_text(d: &mbench_score::display::DisplayRecord) -> String {
    let rescues = d.focus_rescues.unwrap_or(0);
    // uiwire item 3b: the administrator-window count is its own advisory line, never a program.
    let mut who: Vec<(&String, &u32)> = d.focus_thieves.iter().filter(|(k, _)| k.as_str() != ELEVATED_KEY).collect();
    if who.is_empty() && rescues == 0 {
        return "game kept focus".to_string();
    }
    who.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let who: Vec<String> = who.iter().take(2).map(|(k, n)| format!("{k} x{n}")).collect();
    let mut t = format!("{rescues} rescue{}", if rescues == 1 { "" } else { "s" });
    if !who.is_empty() {
        t.push_str(&format!(", stolen by {}", who.join(", ")));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_score::{LaunchRow, SceneScore};

    pub fn card() -> Card {
        let sc = |scene, med, min, cv: Option<f64>, noise| SceneScore { scene, windows: 3, fps_median: med, fps_min: min, cv_pct: cv, noise, low1_fps: Some(40.0), p99_ms: Some(30.0), cap_limited: false, rendered_fps: None, hitches_per_min: None, gpu_bound_pct: None, crowd: None, vram_drop: false, p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, still: None, motion: None, warnings: vec![], vram_headroom: None, frame_gen_ratio: None, low01_fps: None, longest_ms: None };
        Card {
            schema: "mbench-score/2",
            reference_fps: 60.0,
            score: Some(90.0),
            low1_fps: Some(40.0),
            partial: true,
            no_score_reason: None,
            expected_scenes: 3,
            missing_scenes: vec![2],
            scenes: vec![sc(0, 60.0, 55.0, Some(0.5), "tight"), sc(1, 54.0, 50.0, Some(4.0), "noisy")],
            launches: vec![LaunchRow { run: "director-1".into(), windows_used: 2, excluded: vec!["scene 1: WEATHER_UNVERIFIED, WINDOW_STALL".into(), "run: DIRECTOR_REFUSED".into()] }],
            frame_gen: None,
            frame_gen_on: false,
            gpu: None,
            runtime_builds: vec!["b3407".into()],
            runtime: vec![],
            hardware: None,
            pdh: None,
            builds: vec![],
            director_sha: vec![],
            plan_sha: vec![],
            pack_id: vec!["v01".into()],
            pack_sha256: vec!["ab".repeat(32)],
            dates: vec![],
            preset: vec![],
            game_exe_sha12: vec![],
            save_bucket: vec![],
            comparability: vec![],
            comparability_na: vec![],
            personal: false,
            my_settings: vec![],
            display: vec![],
            screenshots: 0,
            stress_score: None,
            stress_scenes: vec![],
            unscored_scenes: vec![],
            score_basis: "meter",
            rendered_fps: None,
            frame_gen_fps: None,
            console: vec![],
            resolution: vec![],
            crashes: vec![],
            off_score_positions: vec![],
            overlay: vec![],
            quick: false,
            game_crashed: vec![],
            game_exe_name: vec![],
            crash_before_start: vec![],
            route_sha256: vec![],
            frame_gen_ratio: None,
            light_deltas: vec![],
            vram_headroom: None,
            render_config: None,
            low01_fps: None,
            longest_ms: None,
            worst_1s_fps: None,
            pipelines: None,
            optiscaler_fps: false,
            engine_exe: vec![],
            adapter_mismatch: false,
            record_unreadable: false,
            engine_family: vec![],
        }
    }

    /// smallfix items 6 and 7: the program the game ran as, a recorded adapter
    /// mismatch and the reason for a missing comparability key reach the report.
    #[test]
    fn smallfix_report_names_program_mismatch_and_key_reason() {
        let mut c = card();
        c.engine_exe = vec!["vodka.exe".into()];
        c.adapter_mismatch = true;
        c.comparability = vec![];
        let r = from_card(&c, &[]);
        assert!(r.setup.iter().any(|(k, v)| k == GAME_PROGRAM && v == "vodka.exe"), "{:?}", r.setup);
        assert!(r.warnings.iter().any(|w| w.contains("ADAPTER_MISMATCH") && w.contains("graphics card")), "{:?}", r.warnings);
        let why = r.key_na.clone().expect("a reason without a key");
        assert_eq!(Some(why.clone()), mbench_score::key_na_reason(&c), "the CLI's own words");
        assert!(r.no_compare_text().contains("no comparability key") && r.no_compare_text().contains(&why));
        let t = r.summary_text("x");
        assert!(t.contains("Game program vodka.exe") && t.contains(&format!("Comparability key: n/a ({why})")), "{t}");
        let plain = from_card(&card(), &[]);
        assert!(!plain.setup.iter().any(|(k, _)| k == GAME_PROGRAM) && !plain.warnings.iter().any(|w| w.contains("ADAPTER_MISMATCH")));
    }

    /// 0.1.3 fault: the Summary note read "Scene 1 (sanity spin): director
    /// budget". It now uses the "Notes from the run" sentence and the label
    /// "Check scene".
    #[test]
    fn excluded_scene_notes_use_the_run_note_sentence_and_check_label() {
        let mut c = card();
        c.pack_id = vec!["v02".into()];
        c.launches[0].excluded = vec!["scene 0: DIRECTOR_BUDGET".into(), "scene 1: SOME_NEW_CODE".into()];
        let r = from_card(&c, &[]);
        let want = format!("Check scene: {}", run_end_note("DIRECTOR_BUDGET").unwrap());
        assert!(r.warnings.contains(&want), "{:?}", r.warnings);
        assert!(r.warnings.contains(&"Scene 2 (Flight 1): some new code".to_string()), "{:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains("sanity spin") || w.contains("director budget")), "{:?}", r.warnings);
    }

    /// 0.1.3 fault: every part of a one-launch run showed the launch's whole code
    /// list under "Notes from the run". A part reads its own record's codes.
    #[test]
    fn a_session_part_shows_only_its_own_run_notes() {
        let t = mbench_testkit::temp();
        let line = r#"{"t_ms":9,"attrs":{"codes":"DIRECTOR_STALL,PM_NOT_CAPTURED","status":"ok","valid":true},"code":"RUN_END","level":"INFO"}"#;
        let rec = |codes: &[&str]| mbench_score::record::PackRunRecord::new("v02-drive", &"0".repeat(64), 1797255638490, Some(0)).with_codes(codes).to_json();
        let part = mbench_testkit::mkdir(t.path(), "director-1797255638490-p2");
        mbench_testkit::put(&part, "lbench.log.jsonl", format!("{line}\n"));
        mbench_testkit::put(&part, "session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-1797255638490","part":2,"of":2}"#);
        mbench_testkit::put(&part, mbench_score::record::FILE, rec(&["PM_NOT_CAPTURED"]));
        assert_eq!(run_end_codes_for_dir(&part), ["PM_NOT_CAPTURED"]);
        // A single run keeps reading its run log.
        let single = mbench_testkit::mkdir(t.path(), "director-1797255638491");
        mbench_testkit::put(&single, "lbench.log.jsonl", format!("{line}\n"));
        mbench_testkit::put(&single, mbench_score::record::FILE, rec(&["PM_NOT_CAPTURED"]));
        assert_eq!(run_end_codes_for_dir(&single), ["DIRECTOR_STALL", "PM_NOT_CAPTURED"]);
    }

    /// 0.1.3 fault: summary notes named scenes by their table ids in brackets
    /// ("Scene 2 (flight hwy)", "VRAM drop in scene 3 (flight city entry)").
    #[test]
    fn notes_name_scenes_by_plain_labels() {
        let mut c = card();
        c.pack_id = vec!["v02".into()];
        c.launches[0].excluded = vec!["scene 1: WEATHER_UNVERIFIED".into()];
        c.scenes[1].vram_drop = true;
        c.scenes[0].vram_drop = true;
        let r = from_card(&c, &[]);
        assert!(r.warnings.iter().any(|w| w.starts_with("Scene 2 (Flight 1): ")), "{:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.starts_with("VRAM drop in scene 2 (Flight 1): ")), "{:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.starts_with("VRAM drop in check scene: ")), "{:?}", r.warnings);
        for w in &r.warnings {
            assert!(!w.contains("flight hwy") && !w.contains("sanity spin") && !w.contains("flight-"), "{w}");
        }
        assert_eq!(note_scene("nope", 4), "Scene 5");
    }

    #[test]
    fn card_becomes_plain_report() {
        let pm = vec![PmWindow { scene: 0, low1_fps: 50.0, p99_ms: 25.0, avg_fps: None, displayed_avg_fps: None, hitch_50: None, secs: None, gpu_bound_pct: None, present_modes: vec![], p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, low01_fps: None, longest_ms: None }];
        let r = from_card(&card(), &pm);
        assert_eq!(r.overall_fps, Some(54.0));
        assert_eq!(r.scenes[0].name, "vista static");
        assert_eq!(r.scenes[1].name, "vista spin");
        assert_eq!(r.p99_ms, Some(30.0));
        assert_eq!(r.series, vec![(0, 25.0, 20.0)]);
        assert_eq!(r.fp.pack.as_deref(), Some("abababababab"));
        assert_eq!(r.fp.game_build.as_deref(), Some("b3407"));
        assert!(r.warnings.contains(&"Scene 2 (Spin): The game did not confirm the weather the scene asked for. The result still counts.".to_string()), "{:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.starts_with("Run: the scripted run was refused")));
        assert!(r.warnings.iter().any(|w| w.contains("Partial result: scene 3 ")));
        assert!(!r.warnings.iter().any(|w| w.contains("No frame-time")), "pm present");
        assert!(from_card(&card(), &[]).warnings.iter().any(|w| w.contains("No frame-time")));
    }

    #[test]
    fn focus_text_reads_thieves_and_rescues() {
        let mut d = mbench_score::display::DisplayRecord::new();
        assert_eq!(focus_text(&d), "game kept focus");
        d.focus_thieves.insert("explorer_shell".into(), 10);
        d.focus_thieves.insert("other".into(), 2);
        d.focus_rescues = Some(6);
        assert_eq!(focus_text(&d), "6 rescues, stolen by explorer_shell x10, other x2");
        d.focus_rescues = Some(1);
        d.focus_thieves.clear();
        assert_eq!(focus_text(&d), "1 rescue");
    }

    #[test]
    fn stutters_displayed_fps_and_setup_come_from_the_card_and_windows() {
        let mut c = card();
        c.scenes[0].hitches_per_min = Some(3.0);
        c.scenes[0].rendered_fps = Some(58.0);
        c.console = vec!["series-x".into()];
        c.hardware = Some(mbench_score::hw::Hardware { cpu_model: Some("Test CPU".into()), cpu_threads: Some(16), ram_gb: Some(32), os_build: Some(26200) });
        let w = |scene, shown, h, secs| PmWindow { scene, low1_fps: 50.0, p99_ms: 25.0, avg_fps: Some(60.0), displayed_avg_fps: shown, hitch_50: h, secs, gpu_bound_pct: None, present_modes: vec![], p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, low01_fps: None, longest_ms: None };
        let pm = vec![w(0, Some(118.0), Some(2), Some(30.0)), w(0, Some(122.0), Some(0), Some(30.0)), w(1, None, None, None)];
        let r = from_card(&c, &pm);
        assert_eq!(r.scenes[0].displayed_fps, Some(120.0));
        assert_eq!(r.scenes[1].displayed_fps, None);
        assert_eq!(r.scenes[0].hitches_per_min, Some(3.0));
        assert_eq!(r.windows.len(), 2, "a window without its length is not on the timeline");
        assert_eq!(r.windows[0].per_min(), 4.0);
        assert!(r.setup.contains(&("CPU".to_string(), "Test CPU (16 threads)".to_string())));
        assert!(!r.setup.iter().any(|(k, _)| k == "CPU load"), "no PDH data, no PDH lines");
        assert!(r.setup.contains(&("Console profile".to_string(), "series-x".to_string())));
        assert!(r.setup.iter().all(|(_, v)| !v.contains('\\')));
    }

    #[test]
    fn crowd_reaches_the_report_as_busy_text() {
        let mut c = card();
        c.scenes[0].crowd = Some(mbench_score::SceneCrowd { peds: 14, vehicles: 1, peds_max: 20, vehicles_max: 3, windows: 2 });
        let r = from_card(&c, &[]);
        assert_eq!(r.scenes[0].crowd, Some((14, 1)));
        assert_eq!(r.scenes[0].busy_text().as_deref(), Some("Busy: 14 peds, 1 vehicle"));
        assert_eq!(r.scenes[1].crowd, None);
        assert_eq!(r.scenes[1].busy_text(), None);
    }

    #[test]
    fn pdh_and_gpu_bound_reach_the_report() {
        let mut c = card();
        c.scenes[0].gpu_bound_pct = Some(87.5);
        c.pdh = Some(mbench_score::pdh::PdhSummary { samples: 90, cpu_avg_pct: Some(41.2), cpu_busiest_core_avg_pct: Some(88.0), cpu_peak_core_pct: Some(99.0), ram_used_peak_mb: Some(12595.0), ram_total_mb: Some(32768), vram_peak_mb: Some(10035.0) });
        let r = from_card(&c, &[]);
        assert_eq!(r.scenes[0].gpu_bound_pct, Some(87.5));
        assert_eq!(r.scenes[1].gpu_bound_pct, None);
        let get = |k: &str| r.setup.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("CPU load").as_deref(), Some("41 % avg, busiest core 88 %"));
        assert_eq!(get("Peak memory").as_deref(), Some("RAM 12.3 of 32 GB, GPU memory 9.8 GB"));
    }

    #[test]
    fn unknown_codes_are_lowercased_words() {
        assert_eq!(plain_code("SOME_NEW_CODE"), "some new code");
        assert_eq!(scene_label("nope", 0), "");
        assert_eq!(scene_label("v01", 99), "");
    }

    /// M2: a My settings run shows its mode and recorded settings on Details, a warning, and
    /// compares as personal; a fixed-preset report shows none of it.
    #[test]
    fn flags_show_on_details() {
        let mut c = card();
        c.overlay = vec![true];
        c.game_crashed = vec!["0xc0000005".into()];
        c.scenes[1].vram_drop = true;
        let mk = |scene, modes: Vec<(&str, f64)>| PmWindow { scene, low1_fps: 50.0, p99_ms: 25.0, avg_fps: Some(60.0), displayed_avg_fps: None, hitch_50: None, secs: None, gpu_bound_pct: None, present_modes: modes.into_iter().map(|(k, p)| (k.to_string(), p)).collect(), p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, low01_fps: None, longest_ms: None };
        let pm = vec![mk(0, vec![("Independent Flip", 100.0)]), mk(1, vec![("Independent Flip", 90.0), ("Composed Flip", 10.0)]), mk(1, vec![("Independent Flip", 70.0), ("Composed Flip", 30.0)])];
        let r = from_card(&c, &pm);
        let get = |k: &str| r.setup.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        assert_eq!(get("Progress overlay").as_deref(), Some("shown during the run"));
        assert_eq!(get("Present mode, scene 1").as_deref(), Some("Independent Flip 100 %"));
        assert_eq!(get("Present mode, scene 2").as_deref(), Some("Independent Flip 80 %, Composed Flip 20 %"));
        assert!(r.warnings.iter().any(|w| w.starts_with("GAME_CRASHED")));
        assert!(r.warnings.iter().any(|w| w.starts_with("VRAM drop in scene 2")));
        let plain = from_card(&card(), &[]);
        assert!(!plain.warnings.iter().any(|w| w.contains("GAME_CRASHED") || w.contains("VRAM drop")));
        assert!(plain.setup.iter().all(|(k, _)| !k.starts_with("Present mode") && k != "Progress overlay"));
    }

    #[test]
    fn my_settings_run_is_tagged_in_the_report() {
        let plain = from_card(&card(), &[]);
        assert!(!plain.personal() && !plain.warnings.iter().any(|w| w.contains("My settings")));
        let mut c = card();
        c.personal = true;
        c.my_settings = vec![("resolution".into(), "2560x1440".into()), ("upscaler_mode".into(), "quality".into())];
        let r = from_card(&c, &[]);
        assert!(r.personal());
        let get = |k: &str| r.setup.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("Settings mode").as_deref(), Some("My settings (personal, not comparable)"));
        assert_eq!(get("In-game resolution").as_deref(), Some("2560x1440"));
        assert_eq!(get("In-game upscaler mode").as_deref(), Some("quality"));
        assert!(r.warnings.iter().any(|w| w.contains("My settings run") && w.contains("not comparable")));
    }

    #[test]
    fn no_report_text_holds_a_path() {
        let r = from_card(&card(), &[]);
        let mut all = r.warnings.clone();
        all.extend(r.scenes.iter().map(|s| s.name.clone()));
        for t in all {
            assert!(!t.contains(":\\") && !t.contains('\\') && !t.contains('/'), "{t}");
        }
    }

    #[test]
    fn a_run_folder_with_a_driver_reset_and_a_warm_mark_shows_both() {
        let t = mbench_testkit::temp();
        mbench_testkit::put(t.path(), "os-events.json", r#"{"schema":"mbench-os-events/1","display_tdr_4101":1,"events":[]}"#);
        crate::warmup::write(t.path(), crate::warmup::Mark::Cold);
        let r = load(t.path(), Some(0));
        assert_eq!(r.crash.as_ref().map(|c| c.kind), Some(mbench_detect::crash::Kind::DeviceRemoved));
        assert!(r.setup.iter().any(|(k, v)| k == "Shader warm-up" && v.starts_with("cold")));
        let clean = mbench_testkit::temp();
        assert!(load(clean.path(), Some(0)).crash.is_none());
    }

    const ADAPTER_LINE: &str = r#"{"attrs":{"adapter":{"device_id":30032,"name":"AMD Radeon RX 9070","umd_version":"32.0.21025.1024","vendor_id":4098,"vram_mb":16191},"comparable":true,"schema":"mbench-log/1"},"code":"RUN_START","level":"INFO"}"#;
    const BANNER: &str = "larp           build v1.3.1-amd-rc.3 (AMD build), commit d61fde2856d0\ngpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684), driver 32.0.32029.2010 (NVIDIA 920.10), 16191 MB\n";

    #[test]
    fn gpu_is_read_from_the_recorded_adapter_or_banner() {
        let g = gpu_from_adapter_log(ADAPTER_LINE).expect("adapter record");
        assert_eq!(g.name, "AMD Radeon RX 9070");
        assert_eq!((g.vendor_id.as_str(), g.device_id.as_str()), ("0x1002", "0x7550"));
        assert_eq!(g.driver.as_deref(), Some("32.0.21025.1024"));
        assert!(gpu_from_adapter_log("nope\n").is_none());
        // A later ADAPTER_CHECK records the adapter the game ran on (banner match, e.g. the Intel iGPU on a hybrid laptop).
        let log = format!(
            "{ADAPTER_LINE}\n{}\n",
            r#"{"attrs":{"adapter":{"device_id":39497,"name":"Intel UHD","umd_version":"31.0.1","vendor_id":32902,"vram_mb":128},"adapter_mismatch":false,"banner":{"device_id":39497,"vendor_id":32902}},"code":"ADAPTER_CHECK","level":"INFO"}"#
        );
        let g = gpu_from_adapter_log(&log).expect("chosen adapter");
        assert_eq!((g.name.as_str(), g.vendor_id.as_str(), g.device_id.as_str()), ("Intel UHD", "0x8086", "0x9a49"));
        assert!(gpu_from_adapter_log(r#"{"code":"RUN_START","attrs":{}}"#).is_none());

        let b = gpu_from_play_log(BANNER).expect("banner");
        assert_eq!(b.name, "NVIDIA GeForce RTX 4090");
        assert_eq!((b.vendor_id.as_str(), b.device_id.as_str()), ("0x10de", "0x2684"));
        assert_eq!(b.driver.as_deref(), Some("32.0.32029.2010"));
        assert!(gpu_from_play_log("gpu_memory 4\nnothing\n").is_none());
    }

    #[test]
    fn report_load_fills_graphics_and_driver_from_the_run_artifacts() {
        let t = mbench_testkit::temp();
        let r = t.path();
        mbench_testkit::put(r, "lbench.log.jsonl", ADAPTER_LINE);
        mbench_testkit::put(r, "logs/play.log", BANNER);
        let rep = load(r, Some(0));
        assert_eq!(rep.gpu_source, GpuSource::Recorded);
        assert_eq!(rep.gpu.as_ref().map(|g| g.name.as_str()), Some("AMD Radeon RX 9070"), "adapter log wins over the banner");
        assert_eq!(rep.fp.driver.as_deref(), Some("32.0.21025.1024"));
        assert_eq!(rep.setup_value("Graphics").as_deref(), Some("AMD Radeon RX 9070"));
        assert_eq!(rep.setup_value("Driver").as_deref(), Some("32.0.21025.1024"));
        let (card, _) = load_card(r, Some(0));
        assert_eq!(card.gpu.as_ref().map(|g| g.name.as_str()), Some("AMD Radeon RX 9070"), "history card helper fills it too");
    }

    #[test]
    fn gpu_falls_back_to_the_banner_then_the_current_pc() {
        let t = mbench_testkit::temp();
        let r = t.path();
        mbench_testkit::put(r, "logs/play.log", BANNER);
        let rep = load(r, Some(0));
        assert_eq!(rep.gpu_source, GpuSource::Recorded);
        assert_eq!(rep.gpu.as_ref().map(|g| g.name.as_str()), Some("NVIDIA GeForce RTX 4090"));
        assert_eq!(rep.fp.driver.as_deref(), Some("32.0.32029.2010"));

        let empty = mbench_testkit::temp();
        let rep = load(empty.path(), Some(0));
        match mbench_detect::sys::real_gpu() {
            Ok(g) => {
                assert_eq!(rep.gpu_source, GpuSource::CurrentMachine);
                assert_eq!(rep.gpu.as_ref().map(|x| x.name.as_str()), Some(clean_gpu_name(&g.name).as_str()));
                assert_eq!(rep.fp.driver.as_deref(), g.umd_version.and_then(|d| clean_driver(&d)).as_deref());
            }
            Err(_) => {
                assert_eq!(rep.gpu_source, GpuSource::Unknown);
                assert!(rep.gpu.is_none());
            }
        }
        assert!(rep.setup.iter().all(|(_, v)| !v.contains('\\') && !v.contains('/')));
    }

    #[test]
    fn unrecorded_gpu_is_not_reported_as_the_runs_hardware() {
        let mut c = card();
        c.gpu = Some(GpuInfo { name: "AMD Radeon RX 9070".into(), vendor_id: "0x1002".into(), device_id: "0x7550".into(), driver: Some("32.0.21025.1024".into()) });
        let recorded = from_card(&c, &[]);
        assert_eq!(recorded.gpu_source, GpuSource::Recorded);
        let s = recorded.summary_text("t");
        assert!(s.contains("Graphics AMD Radeon RX 9070"), "{s}");
        assert!(s.contains("Driver 32.0.21025.1024"), "{s}");

        // Even with the leaked fields still on the report (setup lines, fp.driver,
        // gpu card), a non-recorded source must not be shown in the share summary.
        let mut current = recorded.clone();
        current.gpu_source = GpuSource::CurrentMachine;
        let s = current.summary_text("t");
        assert!(!s.contains("AMD Radeon RX 9070"), "{s}");
        assert!(!s.contains("32.0.21025.1024"), "{s}");
        assert!(s.contains("Graphics: not recorded in this run"), "{s}");
        let mut unknown = recorded.clone();
        unknown.gpu_source = GpuSource::Unknown;
        let s = unknown.summary_text("t");
        assert!(!s.contains("AMD Radeon RX 9070") && !s.contains("32.0.21025.1024"), "{s}");
        assert!(s.contains("Graphics: not recorded in this run"), "{s}");

        // A loaded folder with no recorded adapter (current-PC fallback) has no
        // Graphics/Driver setup lines and no fallback name or driver in the summary.
        let empty = mbench_testkit::temp();
        let rep = load(empty.path(), Some(0));
        assert_ne!(rep.gpu_source, GpuSource::Recorded);
        assert!(rep.setup_value("Graphics").is_none() && rep.setup_value("Driver").is_none());
        let s = rep.summary_text("t");
        assert!(s.contains("Graphics: not recorded in this run"), "{s}");
        if let Some(g) = &rep.gpu {
            assert!(!s.contains(&g.name), "{s}");
            if let Some(d) = &g.driver {
                assert!(!s.contains(d), "{s}");
            }
        }
    }

    #[test]
    fn a_session_part_reads_the_adapter_log_of_its_launch_folder() {
        let t = mbench_testkit::temp();
        let r = t.path();
        mbench_testkit::put(r, "2026-12-15/director-1000/lbench.log.jsonl", ADAPTER_LINE);
        mbench_testkit::put(r, "2026-12-15/director-1000-p1/session-part.json", r#"{"launch_folder":"director-1000","part":1}"#);
        let (g, src) = gpu_for_dir(&r.join("2026-12-15/director-1000-p1"));
        assert_eq!(src, GpuSource::Recorded);
        assert_eq!(g.map(|x| x.name).as_deref(), Some("AMD Radeon RX 9070"));
    }

    #[test]
    fn report_exposes_the_card_fields_the_new_screens_need() {
        let mut c = card();
        c.quick = true;
        c.personal = true;
        c.my_settings = vec![("resolution".into(), "2560x1440".into())];
        c.score_basis = "rendered";
        c.rendered_fps = Some(44.5);
        c.frame_gen_fps = Some(61.0);
        c.console = vec!["series-x".into()];
        c.resolution = vec!["2560x1440".into()];
        c.preset = vec!["1440p-balanced-fg-off".into()];
        c.comparability = vec!["series-x|1440p-balanced-fg-off|b3407|abc123def456|30-70|quick".into()];
        c.save_bucket = vec!["30-70".into()];
        c.overlay = vec![true];
        c.game_crashed = vec!["0xc0000005".into()];
        c.screenshots = 5;
        let b = mbench_score::build::BuildId { runtime_family: Some("larp".into()), runtime_version: Some("v1.3.1-amd-rc.3".into()), gpu_line: Some("amd".into()), backend: Some("vicehook".into()), launcher: Some("larp-amd 1.3.1".into()), ..Default::default() };
        c.builds = vec![b];
        c.runtime = vec!["larp v1.3.1-amd-rc.3 (amd) d61fde2856d0".into()];
        let r = from_card(&c, &[]);
        assert!(r.quick && r.personal && r.personal());
        assert_eq!(r.my_settings, [("resolution".to_string(), "2560x1440".to_string())]);
        assert_eq!(r.score_basis, "rendered");
        assert_eq!(r.fps_basis, FpsBasis::Rendered);
        assert_eq!((r.rendered_fps, r.frame_gen_fps), (Some(44.5), Some(61.0)));
        assert_eq!(r.console.as_deref(), Some("series-x"));
        assert_eq!(r.resolution.as_deref(), Some("2560x1440"));
        assert_eq!(r.preset.as_deref(), Some("1440p-balanced-fg-off"));
        assert_eq!(r.preset_text, "My settings", "a personal run shows My settings, not a preset");
        assert_eq!(r.comparability.as_deref(), Some("series-x|1440p-balanced-fg-off|b3407|abc123def456|30-70|quick"));
        assert_eq!(r.launcher.as_deref(), Some("larp-amd 1.3.1"));
        assert_eq!(r.backend.as_deref(), Some("vicehook"));
        assert_eq!((r.expected_scenes, r.missing_scenes.clone()), (3, vec![2]));
        assert_eq!(r.save_bucket.as_deref(), Some("30-70"));
        assert_eq!(r.overlay, Some(true));
        assert_eq!(r.game_crashed, ["0xc0000005"]);
        assert_eq!(r.screenshots, 5);
        assert_eq!(r.fps_basis, FpsBasis::Rendered);

        let meter = from_card(&card(), &[]);
        assert_eq!(meter.fps_basis, FpsBasis::Meter);
        assert_eq!(meter.score_basis, "meter");
        assert_eq!(meter.rendered_fps, None);
        assert_eq!(meter.preset_text, "");
    }

    #[test]
    fn summary_text_is_richer_and_share_safe() {
        let mut c = card();
        c.quick = true;
        c.score_basis = "rendered";
        c.rendered_fps = Some(43.6);
        c.frame_gen_fps = Some(68.0);
        c.low1_fps = Some(34.8);
        c.scenes[0].rendered_fps = Some(61.2);
        c.scenes[0].low1_fps = Some(47.9);
        c.scenes[0].hitches_per_min = Some(0.4);
        c.preset = vec!["1440p-balanced-fg-off".into()];
        c.runtime_builds = vec!["b3407".into()];
        c.console = vec!["series-x".into()];
        c.hardware = Some(mbench_score::hw::Hardware { cpu_model: Some("Test CPU".into()), cpu_threads: Some(16), ram_gb: Some(32), os_build: Some(26200) });
        c.gpu = Some(GpuInfo { name: "AMD Radeon RX 9070".into(), vendor_id: "0x1002".into(), device_id: "0x7550".into(), driver: Some("32.0.21025.1024".into()) });
        c.runtime = vec!["larp v1.3.1-amd-rc.3 (amd) d61fde2856d0".into()];
        let r = from_card(&c, &[]);
        let s = r.summary_text("Standard benchmark");
        for want in ["Medusa Bench - Standard benchmark", "Score 90.0 (partial)", "Rendered fps 43.6", "With frame generation 68.0 fps", "1 % low 34.8 fps", "p99 frame time 30.0 ms", "Graphics AMD Radeon RX 9070", "Driver 32.0.21025.1024", "CPU Test CPU (16 threads)", "Memory 32 GB", "Game build b3407", "Runtime larp v1.3.1-amd-rc.3 (amd) d61fde2856d0", "Preset 1440p balanced fg off", "Run length: Standard benchmark", "Scene 1 vista static:", "rendered 61.2 fps", "1% low 47.9 fps", "p99 30.0 ms", "0.4 stutters/min"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert!(!s.contains('\\') && !s.contains(":/") && !s.contains("Users"), "{s}");
    }

    #[test]
    fn new_metrics_reach_the_report_and_copy_text_while_old_cards_stay_clean() {
        use mbench_score::metrics::{LightDelta, MotionMeta, VramHeadroom};
        use mbench_score::still::StillStats;

        // Old cards: no new fields, no new lines anywhere.
        let old = from_card(&card(), &[]);
        assert!(!old.has_extra_metrics());
        assert!(!old.scenes.iter().any(SceneRow::has_metrics));
        let s_old = old.summary_text("Old");
        for needle in ["Frame times:", "Still luma:", "Camera motion:", "VRAM headroom", "Frame generation ratio", "Warnings:", "Day/night pair"] {
            assert!(!s_old.contains(needle), "old run mentioned {needle:?}:\n{s_old}");
        }

        let mut c = card();
        let sc = &mut c.scenes[0];
        sc.p50_ms = Some(12.34);
        sc.p90_ms = Some(18.44);
        sc.p95_ms = Some(21.04);
        sc.p999_ms = Some(40.24);
        sc.min_frame_fps = Some(21.3);
        sc.pct_gt_33ms = Some(2.1);
        sc.pct_gt_50ms = Some(0.4);
        sc.low_1s_fps = Some(28.4);
        sc.still = Some(StillStats { mean_luma: 42.26, frac_lt8: 0.125, frac_gt250: 0.008, frac_saturated_bright: 0.031, frame_gen_on: Some(true) });
        sc.motion = Some(MotionMeta { yaw_span_deg: 180.0, angular_rate_mean_deg_s: 12.3, angular_rate_max_deg_s: 45.0, translation_mean_mps: 3.2, translation_max_mps: 8.9, fov_min_deg: 75.0, fov_max_deg: 110.0, path_s: 30.0, window_s: 30 });
        sc.warnings = vec!["NIGHT_BLIND", "CROWD_HIGH"];
        sc.vram_headroom = Some(VramHeadroom { peak_used_mb: 12400, min_budget_mb: 16384, peak_pct: 88.5, over_90_pct: 17.3, above_90_s: 5.2, total_s: 30.0, drops: 1, samples: 120 });
        sc.frame_gen_ratio = Some(1.42);
        c.frame_gen_ratio = Some(1.42);
        c.vram_headroom = Some(VramHeadroom { peak_used_mb: 10000, min_budget_mb: 16384, peak_pct: 61.0, over_90_pct: 0.0, above_90_s: 0.0, total_s: 60.0, drops: 0, samples: 200 });
        c.light_deltas = vec![LightDelta { pair: "abcd1234".into(), night_scene: 1, day_scene: 0, night_mean_luma: 18.0, day_mean_luma: 42.3, mean_luma_ratio: 0.426, bright_pixel_delta: -0.0123 }];
        let r = from_card(&c, &[]);
        assert!(r.has_extra_metrics());
        let row = &r.scenes[0];
        assert_eq!((row.p50_ms, row.p90_ms, row.p95_ms, row.p999_ms), (Some(12.34), Some(18.44), Some(21.04), Some(40.24)));
        assert_eq!((row.min_frame_fps, row.pct_gt_33ms, row.pct_gt_50ms, row.low_1s_fps), (Some(21.3), Some(2.1), Some(0.4), Some(28.4)));
        assert_eq!(row.still.as_ref().map(|s| s.mean_luma), Some(42.26));
        assert_eq!(row.motion.as_ref().map(|m| m.window_s), Some(30));
        assert_eq!(row.warnings, ["NIGHT_BLIND", "CROWD_HIGH"]);
        assert_eq!(row.vram_headroom.as_ref().map(|v| v.drops), Some(1));
        assert_eq!(row.frame_gen_ratio, Some(1.42));
        assert_eq!(r.frame_gen_ratio, Some(1.42));
        assert_eq!(r.light_deltas.len(), 1);
        assert_eq!(r.vram_headroom.as_ref().map(|v| v.peak_pct), Some(61.0));
        assert!(!r.scenes[1].has_metrics());

        let s = r.summary_text("New");
        for want in [
            "Frame times: p50 12.34 ms, p90 18.44 ms, p95 21.04 ms, p99.9 40.24 ms, min frame 21.3 fps, over 33 ms 2.1 %, over 50 ms 0.4 %, worst 1 s 28.4 fps",
            "Still luma: mean 42.3, dark <8 12.5 %, bright >250 0.8 %, saturated-bright 3.1 %, frame generation tag on",
            "Camera motion: yaw span 180.0 deg, angular rate 12.30 deg/s mean, 45.00 deg/s max, translation 3.20 m/s mean, 8.90 m/s max, FOV 75.0-110.0 deg, path 30.0 s in a 30 s measured stretch",
            "VRAM headroom: peak 88.5 % of budget (12400 of 16384 MB), 5.2 s above 90 % (17.3 % of 30.0 s), budget drops 1",
            "VRAM headroom: peak 61.0 % of budget (10000 of 16384 MB), 0.0 s above 90 % (0.0 % of 60.0 s), budget drops 0",
            "Frame generation ratio (displayed / rendered): 1.42x",
            "Warnings: NIGHT_BLIND (night still is nearly black), CROWD_HIGH (crowd is above the expected band)",
            "Day/night pair abcd1234: night scene 2 luma 18.0 vs day scene 1 luma 42.3, ratio 0.43, bright pixels -0.012",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }

        // Partial data: only some band fields present; no invented values and no FG tag when unrecorded.
        let mut partial = card();
        partial.scenes[0].p90_ms = Some(20.0);
        partial.scenes[0].p999_ms = Some(44.0);
        partial.scenes[0].still = Some(StillStats { mean_luma: 50.0, frac_lt8: 0.0, frac_gt250: 0.0, frac_saturated_bright: 0.0, frame_gen_on: None });
        partial.scenes[0].warnings = vec!["CROWD_IN_BAND"];
        let rp = from_card(&partial, &[]);
        let bands = frame_bands_line(&rp.scenes[0]).unwrap();
        assert_eq!(bands, "Frame times: p90 20.00 ms, p99.9 44.00 ms");
        let st = still_line(rp.scenes[0].still.as_ref().unwrap());
        assert!(!st.contains("frame generation tag"), "{st}");
        assert_eq!(metric_warnings_line(&rp.scenes[0].warnings), "Warnings: CROWD_IN_BAND (crowd is in the expected band)");
        assert_eq!(metric_warnings_line(&[]), "Warnings: none");
        assert!(crowd_in_band("CROWD_IN_BAND") && !crowd_in_band("CROWD_HIGH"));
        let sp = rp.summary_text("Partial");
        assert!(sp.contains("Frame times: p90 20.00 ms, p99.9 44.00 ms"), "{sp}");
        assert!(!sp.contains("p50") && !sp.contains("p95"), "{sp}");
        // Copied text omits the "Warnings: none" noise line (Details keeps it).
        let mut clean = card();
        clean.scenes[0].p50_ms = Some(12.0);
        clean.scenes[0].warnings.clear();
        let rc = from_card(&clean, &[]);
        let sc = rc.summary_text("Clean");
        assert!(!sc.contains("Warnings: none"), "{sc}");
        assert_eq!(metric_warnings_line(&[]), "Warnings: none");
    }

    /// 0.1.3 fault: Details showed "Render resolution - > 2560x1440" and
    /// "Frame generation off, xess". The rows are plain words now.
    #[test]
    fn render_config_rows_are_plain_words() {
        use mbench_score::render::RenderConfig;
        let rc = RenderConfig { output: Some("2560x1440".into()), frame_gen_on: Some(false), frame_gen_generator: Some("xess".into()), ..Default::default() };
        let rows = render_config_rows(&rc);
        let get = |k: &str| rows.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("Render resolution"), "2560x1440 output; render size not reported");
        assert_eq!(get("Frame generation"), "Off");
        assert_eq!(get("Ray tracing"), "Not reported");
        for (_, v) in &rows {
            assert!(!v.contains("- >") && !v.contains("off,") && v != "-", "{v}");
        }
        let both = RenderConfig { internal: Some("1707x960".into()), output: Some("2560x1440".into()), frame_gen_on: Some(true), frame_gen_factor: Some("2x".into()), frame_gen_generator: Some("xefg".into()), ..Default::default() };
        let rows = render_config_rows(&both);
        assert!(rows.contains(&("Render resolution".into(), "1707x960, shown at 2560x1440".into())), "{rows:?}");
        assert!(rows.contains(&("Frame generation".into(), "On (2x, XeFG)".into())), "{rows:?}");
        assert_eq!(frame_gen_plain(&RenderConfig { frame_gen_on: Some(true), ..Default::default() }), "On");
        assert_eq!(frame_gen_plain(&RenderConfig::default()), "Not reported");
    }

    #[test]
    fn render_config_reaches_the_report_and_copy_text_while_old_reports_stay_clean() {
        let old = from_card(&card(), &[]);
        assert!(old.render_config.is_none());
        let s_old = old.summary_text("Old");
        assert!(!s_old.contains("Render config"), "{s_old}");
        assert_eq!(Report::empty().render_config, None);

        let mut c = card();
        c.render_config = Some(mbench_score::render::RenderConfig {
            rt: Some("on".into()),
            upscaler: Some("fsr31".into()),
            upscaler_version: Some("4.1.2".into()),
            optiscaler_version: Some("0.9.5-final".into()),
            mode: Some("balanced".into()),
            ratio: None,
            internal: None,
            output: Some("2560x1440".into()),
            frame_gen_on: Some(true),
            frame_gen_factor: Some("2x".into()),
            frame_gen_generator: Some("xefg".into()),
            anti_lag: Some("off".into()),
        });
        let r = from_card(&c, &[]);
        assert_eq!(r.render_config, c.render_config);
        let s = r.summary_text("New");
        assert!(s.contains("Render config: Ray tracing On; Upscaler FSR 3.1 4.1.2 (OptiScaler 0.9.5-final); Upscaler mode Balanced; Render resolution 2560x1440 output; render size not reported; Frame generation On (2x, XeFG); Anti-Lag 2 Off"), "{s}");
        assert!(!s.contains('\\') && !s.contains(":/") && !s.contains("Users"), "{s}");
    }

    #[test]
    fn fixed_preset_render_mismatch_warns_in_report_and_copy_text() {
        let rc = |fg_on: bool| mbench_score::render::RenderConfig {
            rt: None,
            upscaler: Some("fsr31".into()),
            upscaler_version: Some("4.1.2".into()),
            optiscaler_version: None,
            mode: Some("balanced".into()),
            ratio: None,
            internal: None,
            output: Some("2560x1440".into()),
            frame_gen_on: Some(fg_on),
            frame_gen_factor: Some("2x".into()),
            frame_gen_generator: Some("xefg".into()),
            anti_lag: None,
        };
        let mut c = card();
        c.preset = vec!["1440p-balanced-fg-off".into()];
        c.render_config = Some(rc(true));
        let r = from_card(&c, &[]);
        assert!(
            r.warnings.iter().any(|w| w.starts_with("PRESET_RENDER_MISMATCH:")
                && w.contains("preset 1440p-balanced-fg-off")
                && w.contains("frame generation on (preset says off)")
                && w.contains("not counted in the Fixed comparability class")),
            "{:?}",
            r.warnings
        );
        let s = r.summary_text("Mismatch");
        assert!(s.contains("Note: PRESET_RENDER_MISMATCH:"), "{s}");
        assert!(s.contains("not counted in the Fixed comparability class"), "{s}");
        // A matching observed config adds no mismatch warning; an old run (no render config) stays clean.
        c.render_config = Some(rc(false));
        let ok = from_card(&c, &[]);
        assert!(!ok.warnings.iter().any(|w| w.contains("PRESET_RENDER_MISMATCH")), "{:?}", ok.warnings);
        c.render_config = None;
        let old = from_card(&c, &[]);
        assert!(!old.warnings.iter().any(|w| w.contains("PRESET_RENDER_MISMATCH")), "{:?}", old.warnings);
    }

    /// HUD card: the new numbers reach the report, Details groups and copy text;
    /// an old card shows dashes and no counter warning.
    #[test]
    fn hud_numbers_and_the_counter_warning_reach_the_report() {
        let mut c = card();
        c.low01_fps = Some(24.5);
        c.longest_ms = Some(80.0);
        c.worst_1s_fps = Some(33.0);
        c.pipelines = Some(PipelineStats { made: Some(84069), waits: Some(2), longest_wait_ms: Some(1012) });
        c.vram_headroom = Some(VramHeadroom { peak_used_mb: 10274, min_budget_mb: 11765, peak_pct: 87.3, over_90_pct: 0.0, above_90_s: 0.0, total_s: 60.0, drops: 0, samples: 12 });
        c.optiscaler_fps = true;
        let r = from_card(&c, &[]);
        assert_eq!((r.low01_fps, r.longest_ms, r.worst_1s_fps), (Some(24.5), Some(80.0), Some(33.0)));
        assert!(r.warnings.iter().any(|w| w == mbench_score::forkoverlay::WARNING), "{:?}", r.warnings);
        let g = hud_groups(&r);
        let titles: Vec<&str> = g.iter().map(|g| g.title).collect();
        assert_eq!(titles, ["Frame pacing", "Video memory", "Shader pipelines"]);
        assert_eq!(g[0].rows, vec![("1% low", "40.0 fps".to_string()), ("0.1% low", "24.5 fps".to_string()), ("Longest frame", "80.0 ms".to_string()), ("Worst 1 s", "33.0 fps".to_string())]);
        assert_eq!(g[1].rows, vec![("Peak used", "10,274 MB".to_string()), ("Budget", "11,765 MB".to_string()), ("Peak of budget", "87 %".to_string())]);
        assert!(g[1].bar.is_some_and(|f| (f - 0.873).abs() < 1e-9));
        assert_eq!(g[2].rows, vec![("Made while loading", "84,069".to_string()), ("Made the game wait", "2".to_string()), ("Longest wait", "1012 ms".to_string())]);
        assert_eq!(pacing_line(&r).as_deref(), Some("Frame pacing: 0.1% low 24.5 fps, longest frame 80.0 ms"));
        let t = r.summary_text("Standard benchmark");
        for want in ["0.1 % low 24.5 fps", "Longest frame 80.0 ms", "Worst 1 s 33.0 fps", "Shader pipelines: made while loading 84,069, made the game wait 2, longest wait 1012 ms", "Note: OptiScaler's FPS counter was on"] {
            assert!(t.contains(want), "{want}: {t}");
        }

        // An old run: no source for any new number, so plain dashes and no warning.
        let old = from_card(&card(), &[]);
        assert!(!old.optiscaler_fps && !old.warnings.iter().any(|w| w.contains("OptiScaler")));
        assert!(pacing_line(&old).is_none());
        let g = hud_groups(&old);
        assert_eq!(g[0].rows[0].1, "40.0 fps", "the 1 % low the old card has");
        assert!(g[0].rows[1..].iter().chain(g[1].rows.iter()).chain(g[2].rows.iter()).all(|(_, v)| v == NO_VALUE), "{:?}", g.iter().map(|g| &g.rows).collect::<Vec<_>>());
        assert!(g[1].bar.is_none());
        let t = old.summary_text("Standard benchmark");
        assert!(!t.contains("0.1 %") && !t.contains("Longest frame") && !t.contains("Shader pipelines") && !t.contains("OptiScaler"), "{t}");
    }
}
