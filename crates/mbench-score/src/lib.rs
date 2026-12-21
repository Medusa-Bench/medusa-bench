// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench-score/1` (SC-1): score and results card for Director runs.
//!
//! Per scene: median meter fps over the valid windows of all launches, min,
//! spread (CV) and a noise tag. Overall score = geometric mean of the per-scene
//! fps x 100 / [`REFERENCE_FPS`]. The card carries counts, codes, hashes and
//! names only: no coordinates, no paths, no user names.

pub mod build;
pub mod crash;
pub mod crashlog;
pub mod display;
pub mod forkoverlay;
pub mod hw;
pub mod launcher_id;
pub mod load;
pub mod metrics;
pub mod pdh;
pub mod pm;
pub mod render;
pub mod timeline;
pub mod timelinelog;
pub mod record;
pub mod save;
pub mod session;
pub mod share;
pub mod still;
pub mod upload;
pub mod validate;
pub mod window;

use serde::Serialize;
use window::RunWindows;

/// `mbench-score/2`: /1 plus `hardware`, per-scene `rendered_fps` and `hitches_per_min` (and, R26 S8,
/// the optional per-scene `crowd`). All additions are optional; /1 cards (no such fields) still read.
pub const SCHEMA: &str = "mbench-score/2";
pub const SCHEMA_V1: &str = "mbench-score/1";
/// Score 100 = this many fps in every scene. Versioned with [`SCHEMA`].
pub const REFERENCE_FPS: f64 = 60.0;
pub const NOISE_TIGHT_PCT: f64 = 1.0;
pub const NOISE_OK_PCT: f64 = 3.0;

/// One launch's analysis (or why there is none).
#[derive(Debug, Clone)]
pub struct RunInput {
    /// Folder name of the run (a timestamp id, never a path).
    pub label: String,
    pub result: Result<RunWindows, String>,
    pub meta: RunMeta,
}

/// Facts a run folder records about itself (all already sanitised).
#[derive(Debug, Clone, Default)]
pub struct RunMeta {
    /// smallfix item 6: the program the game ran as (`pack-run.json` `engine_exe`).
    pub engine_exe: Option<String>,
    /// smallfix item 6: the run log recorded `ADAPTER_MISMATCH` (the game named a
    /// graphics card that is not the one the run's adapter check found).
    pub adapter_mismatch: bool,
    /// scorefix item 1: `pack-run.json` exists but could not be read or parsed
    /// ([`RUN_RECORD_UNREADABLE`]). Frame generation is then unknown (never the
    /// layer label's guess) and the run has no comparability key.
    pub record_unreadable: bool,
    /// S-TESTER (R4): the run's `pack-run.json` says `trust_tier: recorded`
    /// (an untested runtime under its own record). Adds `|rt=rec` to the key.
    pub recorded_runtime: bool,
    /// S-GENERIC (G7): `pack-run.json` says `launch_facts: inferred`. Adds
    /// `|lf=inf` after `|rt=rec` (an inferred run is never pinned).
    pub launch_inferred: bool,
    /// S-GENERIC v2: `pack-run.json` `engine_family` (never `larp`). Adds
    /// `|fam=<stem>` after `|lf=inf`.
    pub engine_family: Option<String>,
    pub date: Option<String>,
    pub director_sha: Option<String>,
    pub plan_sha: Option<String>,
    /// `FrameGen.FGOutput` of the frame-generation layer, when logged.
    pub frame_gen_output: Option<String>,
    /// From `pack-run.json` (written by `pack run`), when present.
    pub pack_id: Option<String>,
    pub pack_sha256: Option<String>,
    /// From `pm-windows.json` (written by `pack run --presentmon`), when present.
    pub pm_windows: Vec<pm::PmWindow>,
    /// Phase 1: from `pack-run.json`, when recorded.
    pub preset: Option<String>,
    pub game_exe_sha12: Option<String>,
    pub save_bucket: Option<String>,
    /// M2: a "My settings" run (personal, never comparable), from `pack-run.json`.
    pub personal: bool,
    /// M2: the player's own settings as detected before the launch.
    pub my_settings: std::collections::BTreeMap<String, String>,
    /// DM-1: from `display.json` (written by `pack run`), when present.
    pub display: Option<display::DisplayRecord>,
    /// R20 S1 (SECST-12): stress positions from `pack-run.json`; never in the main score.
    pub stress_positions: Vec<u32>,
    /// R20 S1: the stress scenes' canonical route hashes (hex), in position order.
    pub route_sha256: Vec<String>,
    /// v0.2: positions of unscored scenes ("does it render"); never in the score.
    pub unscored_positions: Vec<u32>,
    /// v0.2: the console profile and requested resolution, from `pack-run.json`.
    pub console: Option<String>,
    pub resolution: Option<String>,
    /// v0.2: the crash class found in the game's merged log, if any.
    pub crash: Option<crash::Crash>,
    /// A-22: the progress overlay was on (`Some(true)`) or off at launch; `None` when not recorded.
    pub overlay: Option<bool>,
    /// Quick mode: a shortened run; compares only with other quick runs.
    pub quick: bool,
    /// A-3: exception code word of a crash entry of the game's `crashes.log` inside the run window.
    pub game_crashed: Option<String>,
    /// `GAME_CRASHED_BEFORE_START` facts, from `pack-run.json`.
    pub crash_before_start: Option<record::CrashBeforeStart>,
    /// R24 C1: runtime and title build (play.log banner, then the record's `build`).
    pub build: Option<build::BuildId>,
    /// S5: CPU, RAM and OS from the play.log banner.
    pub hardware: Option<hw::Hardware>,
    /// S5: the PDH sampler's summary from `pdh.json`, when present.
    pub pdh: Option<pdh::PdhSummary>,
    /// R32 M4/M5/M6: per-scene metadata from `pack-run.json` (`scenes`), when present.
    pub scene_meta: Vec<record::SceneMeta>,
    /// R32 M3/M4/M8: decoded mid-window still statistics by scene position (`scene-<n>.png`).
    pub stills: std::collections::BTreeMap<u32, still::StillStats>,
    /// HUD round 1: render config recorded at run end, from `pack-run.json` (`None` on old records).
    pub render_config: Option<record::RenderConfig>,
    /// HUD card: OptiScaler's FPS counter on (`Some(true)`), off, or unknown (`None`).
    pub optiscaler_fps: Option<bool>,
    /// HUD card: shader pipeline facts from the play.log (`None` without a source).
    pub pipelines: Option<metrics::PipelineStats>,
}

impl RunMeta {
    /// cardfix item 1: the frame-generation state a still of this run is tagged with.
    /// One source of truth with the card's `Frame generation:` line: a run with a
    /// render config uses its observed state (`None` = unknown, never guessed); only
    /// an older run without one falls back to the layer's `FrameGen.FGOutput`.
    /// (`FGOutput` names the generator, e.g. `fsr`, also when frame generation is off.)
    /// scorefix item 1: an unreadable `pack-run.json` makes it unknown (the fallback is only
    /// for a run that has no `pack-run.json` at all).
    pub fn still_frame_gen_on(&self) -> Option<bool> {
        if self.record_unreadable {
            return None;
        }
        match &self.render_config {
            Some(rc) => rc.frame_gen_on,
            None => self.frame_gen_output.as_deref().map(fg_on),
        }
    }

    /// A still's tag for this run: the render config overrides any stored tag; without
    /// one, a stored tag stays and an untagged still gets the layer fallback.
    fn tag_still(&self, st: &still::StillStats) -> still::StillStats {
        let mut t = st.clone();
        if self.render_config.is_some() || t.frame_gen_on.is_none() {
            t.frame_gen_on = self.still_frame_gen_on();
        }
        t
    }
}

/// The machine the card was made on (not the play.log adapter name).
#[derive(Debug, Clone, Default, Serialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor_id: String,
    pub device_id: String,
    pub driver: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneScore {
    pub scene: u32,
    pub windows: usize,
    pub fps_median: f64,
    pub fps_min: f64,
    pub cv_pct: Option<f64>,
    /// tight / ok / noisy / n/a
    pub noise: &'static str,
    /// Base (rendered) 1 % low fps, median over the scene's PresentMon windows (MO-2).
    pub low1_fps: Option<f64>,
    /// Base frame time p99 in ms, median over the same windows.
    pub p99_ms: Option<f64>,
    /// G9: the scene's median fps (rendered when known) is within 5 % of a frame cap and its frame
    /// times are cap-like tight, so the number may measure the cap and not the GPU (`CAP_LIMITED`).
    pub cap_limited: bool,
    /// S5: median rendered (base) average fps over the scene's PresentMon windows.
    pub rendered_fps: Option<f64>,
    /// S5: rendered frames over 50 ms per minute, over the scene's PresentMon windows.
    pub hitches_per_min: Option<f64>,
    /// S5 (optional in /2): percent of the scene's rendered frames that were GPU-bound
    /// (GPU busy >= ~95 % of frame time), mean over the scene's PresentMon windows weighted by their seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_bound_pct: Option<f64>,
    /// R26 S8 (optional in /2): how busy the scene was, from the Director's `CROWD` lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crowd: Option<SceneCrowd>,
    /// A-4: the card's video memory budget fell at least 5 % inside one of the scene's windows
    /// (the system took memory away; the fps of that window may be lower for that reason).
    #[serde(skip_serializing_if = "is_false")]
    pub vram_drop: bool,
    /// R32 M1: median frame-time percentile bands over the scene's PresentMon windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p50_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p90_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p999_ms: Option<f64>,
    /// R32 M1: fps of the slowest single frame (median of the windows' min-frame fps).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_frame_fps: Option<f64>,
    /// R32 M1: share (percent) of rendered frames over 33 ms and over 50 ms, median over windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pct_gt_33ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pct_gt_50ms: Option<f64>,
    /// R32 M2: worst 1-second average fps, median over the scene's PresentMon windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_1s_fps: Option<f64>,
    /// R32 M3/M8: luma statistics of the scene's mid-window still and its FG tag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still: Option<still::StillStats>,
    /// R32 M6: camera motion coverage metadata of the scene's path, from `pack-run.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<metrics::MotionMeta>,
    /// R32 M3/M4/M5: warning codes (warning-only; never exclusions).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<&'static str>,
    /// R32 M7: VRAM headroom over the scene's included windows, from the play.log memory lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_headroom: Option<metrics::VramHeadroom>,
    /// R32 M8: displayed / rendered average fps ratio of the scene's PresentMon windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_gen_ratio: Option<f64>,
    /// HUD card: 0.1 % low fps (`1000 / p99.9`), median over the scene's PresentMon windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low01_fps: Option<f64>,
    /// HUD card: the longest single frame (ms) in any of the scene's PresentMon windows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longest_ms: Option<f64>,
}

/// R26 S8: peds and vehicles within 50 m of the player in a scene: the median of
/// the included windows' medians, and the largest window maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SceneCrowd {
    pub peds: u32,
    pub vehicles: u32,
    pub peds_max: u32,
    pub vehicles_max: u32,
    /// Windows that carried a crowd readback.
    pub windows: usize,
}

/// R26 S8: the scene crowd over windows' readbacks (the lower median of the
/// medians, the largest maximum); `None` without any.
pub fn scene_crowd(w: &[window::WindowCrowd]) -> Option<SceneCrowd> {
    if w.is_empty() {
        return None;
    }
    let med = |pick: &dyn Fn(&window::WindowCrowd) -> u32| {
        let mut v: Vec<u32> = w.iter().map(pick).collect();
        v.sort_unstable();
        v[(v.len() - 1) / 2]
    };
    Some(SceneCrowd {
        peds: med(&|c| c.peds[1]),
        vehicles: med(&|c| c.vehicles[1]),
        peds_max: w.iter().map(|c| c.peds[2]).max().unwrap_or(0),
        vehicles_max: w.iter().map(|c| c.vehicles[2]).max().unwrap_or(0),
        windows: w.len(),
    })
}

/// Frame caps a run is likely to sit on (fallback when the active refresh rate
/// is unknown: common display refresh rates and the game's own limiter steps).
pub const FRAME_CAPS: [f64; 17] = [30.0, 48.0, 50.0, 60.0, 72.0, 75.0, 90.0, 100.0, 120.0, 144.0, 165.0, 170.0, 180.0, 200.0, 240.0, 300.0, 360.0];
/// How close to a cap counts as capped.
pub const CAP_TOLERANCE: f64 = 0.05;

/// Largest p95 / p50 frame-time ratio that still looks like a frame cap: at a cap the
/// frames pile up on the cap's interval, so the slow 5 % sit close to the median frame.
pub const CAP_SPREAD_MAX: f64 = 1.10;

/// `fps` is within [`CAP_TOLERANCE`] of a frame cap: the run's active display refresh
/// rate or one of its v-sync steps (rate / 2, / 3, / 4) when recorded, or one of
/// [`FRAME_CAPS`]. Being near a cap alone is not enough for `CAP_LIMITED`; see
/// [`cap_limited_scene`].
pub fn cap_limited(fps: f64, refresh_hz: impl Into<Option<f64>>) -> bool {
    if !fps.is_finite() || fps <= 0.0 {
        return false;
    }
    let refresh_hz: Option<f64> = refresh_hz.into();
    let within = |c: f64| c.is_finite() && c > 0.0 && (fps - c).abs() <= c * CAP_TOLERANCE;
    refresh_hz.is_some_and(|hz| (1..=4).any(|k| within(hz / k as f64))) || FRAME_CAPS.iter().any(|&c| within(c))
}

/// The frame times are as tight as a cap makes them: p95 / p50 at most [`CAP_SPREAD_MAX`].
/// `None` without both percentiles.
pub fn cap_like_spread(p50_ms: Option<f64>, p95_ms: Option<f64>) -> Option<bool> {
    match (p50_ms, p95_ms) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() && a > 0.0 => Some(b / a <= CAP_SPREAD_MAX),
        _ => None,
    }
}

/// `CAP_LIMITED` for a scene: its fps is near a frame cap ([`cap_limited`]) AND its
/// frame times are cap-like tight ([`cap_like_spread`]). A scene that only happens to
/// average near a cap value (e.g. 47 fps with frames spread from 21 to 26 ms) is not
/// capped. Without frame-time percentiles (no PresentMon) the fps test alone decides.
pub fn cap_limited_scene(fps: f64, refresh_hz: Option<f64>, p50_ms: Option<f64>, p95_ms: Option<f64>) -> bool {
    cap_limited(fps, refresh_hz) && cap_like_spread(p50_ms, p95_ms).unwrap_or(true)
}

#[derive(Debug, Clone, Serialize)]
pub struct LaunchRow {
    pub run: String,
    pub windows_used: usize,
    /// "scene N: CODE, CODE" or "run: CODE".
    pub excluded: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Card {
    pub schema: &'static str,
    pub reference_fps: f64,
    pub score: Option<f64>,
    /// Geometric-mean of the per-scene base 1 % low; null without a PresentMon cut (MO-2).
    pub low1_fps: Option<f64>,
    pub partial: bool,
    pub no_score_reason: Option<&'static str>,
    pub expected_scenes: u32,
    pub missing_scenes: Vec<u32>,
    pub scenes: Vec<SceneScore>,
    pub launches: Vec<LaunchRow>,
    /// The frame-generation layer's `FGOutput` label(s) (the generator, e.g. `xefg`; never on/off).
    pub frame_gen: Option<String>,
    /// Frame generation was on in this run: [`Card::frame_gen_state`] is `Some(true)`.
    pub frame_gen_on: bool,
    pub gpu: Option<GpuInfo>,
    /// The game's title build number from the log (not the runtime; see `runtime`).
    pub runtime_builds: Vec<String>,
    /// R24 C1: the runtime (`larp v1.3.1-amd-rc.3 (amd) d61fde2856d0`) per distinct build.
    pub runtime: Vec<String>,
    /// S5: coarse hardware summary of the first run that logged one.
    pub hardware: Option<hw::Hardware>,
    /// S5 (optional in /2): CPU, RAM and GPU memory use while the benchmark windows were open (first run that has it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdh: Option<pdh::PdhSummary>,
    /// R24 C1: structured builds, one per distinct runtime/title combination.
    pub builds: Vec<build::BuildId>,
    pub director_sha: Vec<String>,
    pub plan_sha: Vec<String>,
    /// Pack identity: id and content hash (stable across launches of one pack).
    pub pack_id: Vec<String>,
    pub pack_sha256: Vec<String>,
    pub dates: Vec<String>,
    /// Phase 1: preset ids, game exe hashes (first 12 hex), save buckets and
    /// comparability keys (preset | title build | larp.exe sha12 | bucket).
    pub preset: Vec<String>,
    pub game_exe_sha12: Vec<String>,
    pub save_bucket: Vec<String>,
    pub comparability: Vec<String>,
    /// Why a render-config run has no comparability key (no render config
    /// observed). Absent from the JSON when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comparability_na: Vec<String>,
    /// M2: a "My settings" run (the player's own in-game settings, no preset applied):
    /// personal, never comparable. Absent from the JSON when false.
    #[serde(skip_serializing_if = "is_false")]
    pub personal: bool,
    /// M2: the detected settings of a personal run (key, value), sorted by key.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub my_settings: Vec<(String, String)>,
    /// DM-1: the game window's `WxH mode` at go and window opens (no position).
    pub display: Vec<String>,
    /// D3: the number of scene screenshots saved during the run(s) (count only).
    pub screenshots: u32,
    /// R20 S1 (SECST-12): the stress sub-score (geometric mean of the stress
    /// scenes' median fps, same reference). Stress scenes are never in
    /// `score`, `scenes`, `low1_fps` or `missing_scenes` (so never in a
    /// compare or A/B gate built from them).
    pub stress_score: Option<f64>,
    pub stress_scenes: Vec<SceneScore>,
    pub route_sha256: Vec<String>,
    /// v0.2: unscored scenes (the "does it render" check): measured and shown,
    /// never in `score`, `scenes`, `low1_fps` or `missing_scenes`.
    pub unscored_scenes: Vec<SceneScore>,
    /// v0.2: `rendered` when the score is the geometric mean of the rendered
    /// (base, PresentMon) average fps of the scored scenes, else `meter` (the
    /// game's own meter; it counts generated frames when frame generation is on).
    pub score_basis: &'static str,
    /// v0.2: the headline, the geometric mean of the scored scenes' rendered
    /// average fps (needs a PresentMon cut of every scored scene).
    pub rendered_fps: Option<f64>,
    /// v0.2: second number: the same mean over displayed frames (frame generation).
    pub frame_gen_fps: Option<f64>,
    /// v0.2: the console profile(s) the runs started with.
    pub console: Vec<String>,
    /// v0.2: the resolution(s) requested by the run profile.
    pub resolution: Vec<String>,
    /// v0.2: crash classes found in the runs' logs (a crash keeps the scenes measured before it).
    pub crashes: Vec<crash::Crash>,
    /// 0.1.2: positions that never count for the score (unscored "does it render"
    /// scenes and stress scenes). A window exclusion there never changes the
    /// verdict ([`Card::verdict`]). Not part of the card's JSON.
    #[serde(skip)]
    pub off_score_positions: Vec<u32>,
    /// A-22: the overlay state(s) of the runs (`true` = shown); empty when not recorded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlay: Vec<bool>,
    /// Quick mode: any run of the card was a shortened (quick) one. Absent from the JSON when false.
    #[serde(skip_serializing_if = "is_false")]
    pub quick: bool,
    /// A-3: `GAME_CRASHED` exception words of the runs (a crash entry fell inside a run window).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub game_crashed: Vec<String>,
    /// The engine file names of the runs whose engine is not `larp.exe` (allow-listed names).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub game_exe_name: Vec<String>,
    /// `GAME_CRASHED_BEFORE_START` facts of the runs that died in a graphics driver before the
    /// scene armed (no plugin frame on the crash stack).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub crash_before_start: Vec<record::CrashBeforeStart>,
    /// R32 M8: card-level displayed / rendered fps ratio (`frame_gen_fps / rendered_fps`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_gen_ratio: Option<f64>,
    /// R32 M4: day/night still deltas on paired anchor/path pairs across the runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub light_deltas: Vec<metrics::LightDelta>,
    /// R32 M7: card-level VRAM headroom over every measured window's memory samples.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_headroom: Option<metrics::VramHeadroom>,
    /// HUD round 1: render config recorded at run end (absent on old runs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_config: Option<record::RenderConfig>,
    /// HUD card: geometric mean of the scored scenes' 0.1 % low (every scored scene needs one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low01_fps: Option<f64>,
    /// HUD card: the longest single frame (ms) of any scored scene's PresentMon window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longest_ms: Option<f64>,
    /// HUD card: the worst 1-second average fps of any scored scene's PresentMon window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_1s_fps: Option<f64>,
    /// HUD card: shader pipelines made at load, waited for in play and the longest wait (summed over launches).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipelines: Option<metrics::PipelineStats>,
    /// HUD card: OptiScaler's own FPS counter was on in a run of the card (warn only). Absent when false.
    #[serde(skip_serializing_if = "is_false")]
    pub optiscaler_fps: bool,
    /// smallfix item 6: the program(s) the game ran as (`larp.exe`, a runtime's engine exe). Absent when not recorded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub engine_exe: Vec<String>,
    /// smallfix item 6: a run of the card logged `ADAPTER_MISMATCH`. Absent when false.
    #[serde(skip_serializing_if = "is_false")]
    pub adapter_mismatch: bool,
    /// scorefix item 1: a run of the card has a `pack-run.json` that could not be read
    /// ([`RUN_RECORD_UNREADABLE`]). Absent when false.
    #[serde(skip_serializing_if = "is_false")]
    pub record_unreadable: bool,
    /// sgv2e: the renamed engine family (`clancy`) of the card's runs (`pack-run.json`
    /// `engine_family`). Absent for larp runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub engine_family: Vec<String>,
}

/// sgv2e: the card's Runtime label of one run. A renamed family's run names its
/// family and, when its banner line under the family's name gave one, its own
/// version (`clancy v1.9.3 b1d47523482b`), else `clancy (version unknown)`; never
/// another family's label (a copy's `BUILD.txt` runtime included).
fn runtime_label_of(r: &RunInput) -> Option<String> {
    let b = r.meta.build.as_ref();
    match r.meta.engine_family.as_deref().filter(|f| record::family_ok(f)) {
        Some(f) => Some(b.filter(|b| b.runtime_family.as_deref() == Some(f)).and_then(build::BuildId::runtime_label).unwrap_or_else(|| format!("{f} (version unknown)"))),
        // G2: a copy run without a banner runtime shows its BUILD.txt runtime.
        None => b.and_then(|b| b.runtime_label().or_else(|| b.copy_runtime_label())),
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn cv_pct(v: &[f64]) -> Option<f64> {
    if v.len() < 2 {
        return None;
    }
    let n = v.len() as f64;
    let m = v.iter().sum::<f64>() / n;
    if m <= 0.0 {
        return None;
    }
    let s = (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0)).sqrt();
    Some(100.0 * s / m)
}

pub fn noise_tag(cv: Option<f64>) -> &'static str {
    match cv {
        None => "n/a",
        Some(c) if c < NOISE_TIGHT_PCT => "tight",
        Some(c) if c < NOISE_OK_PCT => "ok",
        Some(_) => "noisy",
    }
}

fn uniq(it: impl Iterator<Item = Option<String>>) -> Vec<String> {
    let mut v: Vec<String> = it.flatten().collect();
    v.sort();
    v.dedup();
    v
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// cardfix: whether frame generation was on: the render config's observed state when the
/// card has one (`None` = unknown, never guessed); without one, the old fallback over the
/// layer's FGOutput labels (`None` when nothing was logged).
fn frame_gen_state(rc: Option<&record::RenderConfig>, fg_outputs: &[String]) -> Option<bool> {
    match rc {
        Some(rc) => rc.frame_gen_on,
        None => (!fg_outputs.is_empty()).then(|| fg_outputs.iter().any(|o| fg_on(o))),
    }
}

/// 0.1.2: why a card is not a valid run (see [`Card::verdict`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotValid {
    /// No score was made (no scored scene was measured).
    NoScore,
    /// A scored scene was not measured (the card is partial); the 0-based positions.
    Partial(Vec<u32>),
    /// The game crashed during the run.
    Crashed,
    /// A check left out a window of a scored scene (`scene` = `None` for a whole-run code).
    Excluded { scene: Option<u32>, code: String },
}

/// 0.1.2: the one verdict of a card. The results page, the share file's
/// `validity` and the upload button all use this, so they never disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub valid: bool,
    pub partial: bool,
    /// Exclusion and crash codes that count against the run (`UPPER_SNAKE`,
    /// sorted, deduplicated). Codes of unscored or stress scenes are not here.
    pub codes: Vec<String>,
    /// The first reason the run is not valid; `None` when valid.
    pub why: Option<NotValid>,
}

impl Default for Verdict {
    fn default() -> Self {
        Verdict { valid: false, partial: false, codes: Vec::new(), why: Some(NotValid::NoScore) }
    }
}

/// 0.1.2: the code that stands for an exclusion entry of a scored scene or
/// of the whole run that is not a readable code (fail closed).
pub const EXCLUSION_UNREADABLE: &str = "EXCLUSION_UNREADABLE";

fn code_token(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

impl Card {
    /// 0.1.2: the verdict of this card. Valid = a score, not partial, no crash
    /// and no exclusion code of a scored scene or of the whole run. A window
    /// excluded in an unscored or stress scene (for example `DIRECTOR_BUDGET`
    /// on the unscored check scene) never changes it.
    pub fn verdict(&self) -> Verdict {
        let mut counted: Vec<(Option<u32>, String)> = Vec::new();
        for e in self.launches.iter().flat_map(|l| l.excluded.iter()) {
            let (head, list) = e.split_once(": ").unwrap_or(("run", e.as_str()));
            let scene = head.strip_prefix("scene ").and_then(|n| n.parse::<u32>().ok());
            if scene.is_some_and(|n| self.off_score_positions.contains(&n)) {
                continue;
            }
            // Fail closed: a non-empty exclusion token that is not a code still
            // makes the run not valid (it is never silently skipped).
            counted.extend(list.split(", ").filter(|t| !t.trim().is_empty()).map(|t| (scene, if code_token(t) { t.to_string() } else { EXCLUSION_UNREADABLE.to_string() })));
        }
        let mut codes: Vec<String> = counted.iter().map(|x| x.1.clone()).chain(self.crashes.iter().map(|x| x.code.to_string()).filter(|t| code_token(t))).collect();
        codes.sort();
        codes.dedup();
        let why = if self.score.is_none() {
            Some(NotValid::NoScore)
        } else if self.partial {
            Some(NotValid::Partial(self.missing_scenes.clone()))
        } else if !self.crashes.is_empty() || !self.game_crashed.is_empty() {
            Some(NotValid::Crashed)
        } else {
            counted.first().map(|(scene, code)| NotValid::Excluded { scene: *scene, code: code.clone() })
        };
        Verdict { valid: why.is_none() && codes.is_empty(), partial: self.partial, codes, why }
    }

    /// cardfix: whether frame generation was on (`None` = unknown). The render config decides
    /// when the card has one (the source of the `Frame generation:` line and the k3 `fg=` token);
    /// an older card without one keeps the FGOutput fallback (`frame_gen_on`, `frame_gen`).
    /// scorefix item 1: unknown when a run's `pack-run.json` was unreadable.
    pub fn frame_gen_state(&self) -> Option<bool> {
        if self.record_unreadable {
            return None;
        }
        match &self.render_config {
            Some(rc) => rc.frame_gen_on,
            None => self.frame_gen.is_some().then_some(self.frame_gen_on),
        }
    }
}

pub(crate) fn fg_on(o: &str) -> bool {
    !matches!(o.to_ascii_lowercase().as_str(), "nofg" | "none" | "off" | "disabled")
}

fn med_window<F: Fn(&pm::PmWindow) -> Option<f64>>(pm_wins: &[&pm::PmWindow], scene: u32, pick: F, round: fn(f64) -> f64) -> Option<f64> {
    let mut v: Vec<f64> = pm_wins.iter().filter(|w| w.scene == scene).filter_map(|w| pick(w)).collect();
    (!v.is_empty()).then(|| round(median(&mut v)))
}

pub fn build_card(runs: &[RunInput], gpu: Option<GpuInfo>) -> Card {
    let mut by_scene: std::collections::BTreeMap<u32, Vec<f64>> = Default::default();
    let mut crowds: std::collections::BTreeMap<u32, Vec<window::WindowCrowd>> = Default::default();
    let mut vram_wins: std::collections::BTreeMap<u32, Vec<metrics::VramHeadroom>> = Default::default();
    let mut seen: std::collections::BTreeSet<u32> = Default::default();
    let mut vram_drops: std::collections::BTreeSet<u32> = Default::default();
    let mut armed = 0u32;
    let pm_wins: Vec<&pm::PmWindow> = runs.iter().filter(|r| r.result.is_ok()).flat_map(|r| r.meta.pm_windows.iter()).collect();
    // The real display refresh rate recorded by the run (fallback list when absent).
    let refresh_hz: Option<f64> = runs.iter().find_map(|r| r.meta.display.as_ref().and_then(|d| d.refresh_hz));
    // R32 M4/M5/M6: per-scene metadata and R32 M3/M8 still stats (first run that has one).
    let mut scene_metas: std::collections::BTreeMap<u32, record::SceneMeta> = Default::default();
    let mut stills: std::collections::BTreeMap<u32, still::StillStats> = Default::default();
    for r in runs {
        for m in &r.meta.scene_meta {
            scene_metas.entry(m.scene).or_insert_with(|| m.clone());
        }
        for (&sc, st) in &r.meta.stills {
            stills.entry(sc).or_insert_with(|| r.meta.tag_still(st));
        }
    }
    // R32 M4: pair day and night stills across the runs by their anchor+path hash.
    let mut pair_day: std::collections::BTreeMap<String, (u32, still::StillStats)> = Default::default();
    let mut pair_night: std::collections::BTreeMap<String, (u32, still::StillStats)> = Default::default();
    for r in runs {
        for m in &r.meta.scene_meta {
            let (Some(pair), Some(t)) = (m.pair.as_ref(), m.time_min) else { continue };
            let Some(period) = metrics::period_of_minute(t) else { continue };
            let Some(st) = r.meta.stills.get(&m.scene) else { continue };
            let tagged = r.meta.tag_still(st);
            match period {
                metrics::Period::Day => {
                    pair_day.entry(pair.clone()).or_insert((m.scene, tagged));
                }
                metrics::Period::Night => {
                    pair_night.entry(pair.clone()).or_insert((m.scene, tagged));
                }
            }
        }
    }
    let mut light_deltas: Vec<metrics::LightDelta> = Vec::new();
    let mut light_low_scenes: std::collections::BTreeSet<u32> = Default::default();
    for (pair, (day_scene, day_st)) in &pair_day {
        if let Some((night_scene, night_st)) = pair_night.get(pair) {
            if let Some(d) = metrics::day_night_delta(pair, *day_scene, *night_scene, day_st, night_st) {
                // P4: compare the raw (unrounded) ratio; the stored ratio is rounded for display/share.
                let raw_ratio = night_st.mean_luma / day_st.mean_luma;
                if metrics::light_delta_low(raw_ratio) {
                    light_low_scenes.insert(*night_scene);
                }
                light_deltas.push(d);
            }
        }
    }
    let mut launches = Vec::new();
    for r in runs {
        let mut row = LaunchRow { run: r.label.clone(), windows_used: 0, excluded: Vec::new() };
        match &r.result {
            Err(code) => row.excluded.push(format!("run: {code}")),
            Ok(rw) => {
                armed = armed.max(rw.armed_scenes.unwrap_or(0));
                for w in &rw.windows {
                    seen.insert(w.scene);
                    if w.vram_drop {
                        vram_drops.insert(w.scene);
                    }
                    match (w.included, w.fps_mean) {
                        (true, Some(f)) => {
                            by_scene.entry(w.scene).or_default().push(f);
                            crowds.entry(w.scene).or_default().extend(w.crowd);
                            if let Some(vh) = &w.vram_headroom {
                                vram_wins.entry(w.scene).or_default().push(vh.clone());
                            }
                            row.windows_used += 1;
                        }
                        _ => row.excluded.push(format!("scene {}: {}", w.scene, w.exclusions.join(", "))),
                    }
                }
                // R31: a scene the Director skipped has no window; flag it on the
                // launch row (the missing scene keeps the card partial).
                for s in &rw.skipped {
                    if !rw.windows.iter().any(|w| w.scene == s.scene) {
                        row.excluded.push(format!("scene {}: {}", s.scene, s.reason));
                    }
                }
                if rw.windows.is_empty() {
                    row.excluded.push("run: NO_WINDOWS".into());
                }
            }
        }
        launches.push(row);
    }
    let expected = armed.max(seen.iter().next_back().map_or(0, |m| m + 1));
    // R20 S1 (SECST-12): stress positions leave the main score entirely.
    let stress: std::collections::BTreeSet<u32> = runs.iter().flat_map(|r| r.meta.stress_positions.iter().copied()).collect();
    let unscored: std::collections::BTreeSet<u32> = runs.iter().flat_map(|r| r.meta.unscored_positions.iter().copied()).collect();
    let missing: Vec<u32> = (0..expected).filter(|s| !stress.contains(s) && !unscored.contains(s) && !by_scene.contains_key(s)).collect();
    let all_scenes: Vec<SceneScore> = by_scene
        .iter_mut()
        .map(|(s, v)| {
            let cv = cv_pct(v);
            let min = v.iter().cloned().fold(f64::INFINITY, f64::min);
            let n = v.len();
            let mut lows: Vec<f64> = pm_wins.iter().filter(|w| w.scene == *s).map(|w| w.low1_fps).collect();
            let mut p99s: Vec<f64> = pm_wins.iter().filter(|w| w.scene == *s).map(|w| w.p99_ms).collect();
            let (low1_fps, p99_ms) = if lows.is_empty() { (None, None) } else { (Some(r1(median(&mut lows))), Some(r2(median(&mut p99s)))) };
            let med = r1(median(v));
            let mut rend: Vec<f64> = pm_wins.iter().filter(|w| w.scene == *s).filter_map(|w| w.avg_fps).collect();
            let basis = if rend.is_empty() { med } else { median(&mut rend) };
            let crowd_val = crowds.get(s).and_then(|c| scene_crowd(c));
            let meta = scene_metas.get(s);
            let mut warnings: Vec<&'static str> = Vec::new();
            if let Some(st) = stills.get(s) {
                let period = meta.and_then(|m| m.time_min).and_then(metrics::period_of_minute);
                warnings.extend(metrics::still_warnings(st, period));
            }
            if light_low_scenes.contains(s) {
                warnings.push(metrics::LIGHT_DELTA_LOW);
            }
            if let (Some(cw), Some(exp)) = (crowd_val.as_ref(), meta.and_then(|m| m.population)) {
                warnings.push(metrics::crowd_band_warning(exp, cw));
            }
            warnings.sort_unstable();
            warnings.dedup();
            let mut fg_ratios: Vec<f64> = pm_wins
                .iter()
                .filter(|w| w.scene == *s)
                .filter_map(|w| {
                    let (a, d) = (w.avg_fps?, w.displayed_avg_fps?);
                    (a > 0.0 && d > 0.0).then_some(d / a)
                })
                .collect();
            let frame_gen_ratio = (!fg_ratios.is_empty()).then(|| r2(median(&mut fg_ratios)));
            SceneScore {
                scene: *s,
                windows: n,
                fps_median: med,
                fps_min: r1(min),
                cv_pct: cv.map(r1),
                noise: noise_tag(cv),
                low1_fps,
                p99_ms,
                cap_limited: cap_limited_scene(basis, refresh_hz, med_window(&pm_wins, *s, |w| w.p50_ms, r2), med_window(&pm_wins, *s, |w| w.p95_ms, r2)),
                rendered_fps: (!rend.is_empty()).then(|| r1(basis)),
                hitches_per_min: {
                    let w: Vec<&&pm::PmWindow> = pm_wins.iter().filter(|w| w.scene == *s).collect();
                    let (h, t): (u64, f64) = w.iter().filter_map(|w| Some((w.hitch_50?, w.secs?))).fold((0, 0.0), |a, x| (a.0 + x.0, a.1 + x.1));
                    (t > 0.0).then(|| r1(h as f64 * 60.0 / t))
                },
                gpu_bound_pct: {
                    let w: Vec<(f64, f64)> = pm_wins.iter().filter(|w| w.scene == *s).filter_map(|w| Some((w.gpu_bound_pct?, w.secs.unwrap_or(1.0)))).collect();
                    let t: f64 = w.iter().map(|x| x.1).sum();
                    (t > 0.0).then(|| r1(w.iter().map(|x| x.0 * x.1).sum::<f64>() / t))
                },
                crowd: crowd_val,
                vram_drop: vram_drops.contains(s),
                p50_ms: med_window(&pm_wins, *s, |w| w.p50_ms, r2),
                p90_ms: med_window(&pm_wins, *s, |w| w.p90_ms, r2),
                p95_ms: med_window(&pm_wins, *s, |w| w.p95_ms, r2),
                p999_ms: med_window(&pm_wins, *s, |w| w.p999_ms, r2),
                min_frame_fps: med_window(&pm_wins, *s, |w| w.min_frame_fps, r1),
                pct_gt_33ms: med_window(&pm_wins, *s, |w| w.pct_gt_33ms, r1),
                pct_gt_50ms: med_window(&pm_wins, *s, |w| w.pct_gt_50ms, r1),
                low_1s_fps: med_window(&pm_wins, *s, |w| w.low_1s_fps, r1),
                still: stills.get(s).cloned(),
                motion: meta.and_then(|m| m.motion.clone()),
                warnings,
                vram_headroom: vram_wins.get(s).and_then(|v| metrics::merge_vram(v.iter())),
                frame_gen_ratio,
                low01_fps: med_window(&pm_wins, *s, |w| w.low01_fps, r1),
                longest_ms: pm_wins.iter().filter(|w| w.scene == *s).filter_map(|w| w.longest_ms).reduce(f64::max).map(r2),
            }
        })
        .collect();
    let vram_headroom = metrics::merge_vram(all_scenes.iter().filter_map(|s| s.vram_headroom.as_ref()));
    let (unscored_scenes, all_scenes): (Vec<SceneScore>, Vec<SceneScore>) = all_scenes.into_iter().partition(|s| unscored.contains(&s.scene));
    let (stress_scenes, scenes): (Vec<SceneScore>, Vec<SceneScore>) = all_scenes.into_iter().partition(|s| stress.contains(&s.scene));
    // v0.2: the headline is the rendered average fps (needs a PresentMon cut of every scored scene).
    let per_scene = |s: u32, pick: &dyn Fn(&pm::PmWindow) -> Option<f64>| -> Option<f64> {
        let mut v: Vec<f64> = pm_wins.iter().filter(|w| w.scene == s).filter_map(|w| pick(w)).collect();
        (!v.is_empty()).then(|| median(&mut v))
    };
    let geo = |v: &[f64]| r1((v.iter().map(|f| f.max(0.001).ln()).sum::<f64>() / v.len() as f64).exp());
    let rendered: Vec<Option<f64>> = scenes.iter().map(|s| per_scene(s.scene, &|w| w.avg_fps)).collect();
    let shown: Vec<Option<f64>> = scenes.iter().map(|s| per_scene(s.scene, &|w| w.displayed_avg_fps)).collect();
    let rendered_fps = (!scenes.is_empty() && rendered.iter().all(Option::is_some)).then(|| geo(&rendered.iter().flatten().copied().collect::<Vec<_>>()));
    let frame_gen_fps = (!scenes.is_empty() && shown.iter().all(Option::is_some)).then(|| geo(&shown.iter().flatten().copied().collect::<Vec<_>>()));
    let frame_gen_ratio = match (rendered_fps, frame_gen_fps) {
        (Some(r), Some(g)) if r > 0.0 => Some(r2(g / r)),
        _ => None,
    };
    let stress_score = (!stress_scenes.is_empty()).then(|| {
        let ln: f64 = stress_scenes.iter().map(|s| s.fps_median.max(0.001).ln()).sum::<f64>() / stress_scenes.len() as f64;
        r1(ln.exp() * 100.0 / REFERENCE_FPS)
    });
    // The 1 % low needs every scored scene to have a PresentMon cut (no half card).
    let low1_fps = (!scenes.is_empty() && scenes.iter().all(|s| s.low1_fps.is_some())).then(|| {
        let ln = scenes.iter().filter_map(|s| s.low1_fps).map(|f| f.max(0.001).ln()).sum::<f64>() / scenes.len() as f64;
        r1(ln.exp())
    });
    // HUD card: 0.1 % low like the 1 % low (every scored scene needs one); the longest frame
    // and the worst second are the extremes over the scored scenes' windows.
    let low01_fps = (!scenes.is_empty() && scenes.iter().all(|s| s.low01_fps.is_some())).then(|| geo(&scenes.iter().filter_map(|s| s.low01_fps).collect::<Vec<_>>()));
    let scored = |w: &&&pm::PmWindow| scenes.iter().any(|s| s.scene == w.scene);
    let longest_ms = pm_wins.iter().filter(scored).filter_map(|w| w.longest_ms).reduce(f64::max).map(r2);
    let worst_1s_fps = pm_wins.iter().filter(scored).filter_map(|w| w.low_1s_fps).reduce(f64::min).map(r1);
    let pipelines = runs.iter().filter_map(|r| r.meta.pipelines).reduce(|mut a, b| {
        a.merge(&b);
        a
    });
    let (score, why) = if scenes.is_empty() {
        (None, Some(if expected as usize <= stress.len() + unscored.len() { "NO_SCENES" } else { "NO_VALID_WINDOWS" }))
    } else {
        let basis: Vec<f64> = match rendered_fps {
            Some(_) => rendered.iter().flatten().copied().collect(),
            None => scenes.iter().map(|s| s.fps_median).collect(),
        };
        let ln: f64 = basis.iter().map(|f| f.max(0.001).ln()).sum::<f64>() / basis.len() as f64;
        (Some(r1(ln.exp() * 100.0 / REFERENCE_FPS)), None)
    };
    // scorefix item 1: a run whose pack-run.json is unreadable gives no layer label (unknown, not guessed).
    let fg = uniq(runs.iter().filter(|r| !r.meta.record_unreadable).map(|r| r.meta.frame_gen_output.clone()));
    let builds = uniq(runs.iter().map(|r| r.result.as_ref().ok().and_then(|w| w.game_build).map(|b| b.to_string())));
    Card {
        schema: SCHEMA,
        reference_fps: REFERENCE_FPS,
        score,
        low1_fps,
        partial: !missing.is_empty() && score.is_some(),
        no_score_reason: why,
        expected_scenes: expected,
        missing_scenes: missing,
        scenes,
        launches,
        // cardfix: one source of truth (the render config, as the `Frame generation:` line and the
        // k3 `fg=` token); the layer's FGOutput label decides only for a run without one.
        frame_gen_on: frame_gen_state(runs.iter().find_map(|r| r.meta.render_config.as_ref()), &fg) == Some(true),
        frame_gen: if fg.is_empty() { None } else { Some(fg.join(", ")) },
        gpu,
        runtime_builds: builds,
        hardware: runs.iter().find_map(|r| r.meta.hardware.clone()),
        pdh: runs.iter().find_map(|r| r.meta.pdh.clone()),
        runtime: uniq(runs.iter().map(runtime_label_of)),
        builds: {
            let mut v: Vec<build::BuildId> = Vec::new();
            for b in runs.iter().filter_map(|r| r.meta.build.clone()) {
                if !v.contains(&b) {
                    v.push(b);
                }
            }
            v
        },
        director_sha: uniq(runs.iter().map(|r| r.meta.director_sha.clone())),
        plan_sha: uniq(runs.iter().map(|r| r.meta.plan_sha.clone())),
        pack_id: uniq(runs.iter().map(|r| r.meta.pack_id.clone())),
        pack_sha256: uniq(runs.iter().map(|r| r.meta.pack_sha256.clone())),
        dates: uniq(runs.iter().map(|r| r.meta.date.clone())),
        preset: uniq(runs.iter().map(|r| r.meta.preset.clone())),
        game_exe_sha12: uniq(runs.iter().map(|r| r.meta.game_exe_sha12.clone())),
        save_bucket: uniq(runs.iter().map(|r| r.meta.save_bucket.clone())),
        comparability: uniq(runs.iter().map(comparability_key)),
        comparability_na: uniq(runs.iter().map(|r| key_unavailable(r).map(str::to_string))),
        personal: runs.iter().any(|r| r.meta.personal),
        my_settings: runs.iter().find(|r| r.meta.personal).map(|r| r.meta.my_settings.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(),
        display: {
            let mut v: Vec<String> = Vec::new();
            for l in runs.iter().filter_map(|r| r.meta.display.as_ref()).flat_map(|d| d.labels()) {
                if !v.contains(&l) {
                    v.push(l);
                }
            }
            v
        },
        screenshots: runs.iter().filter_map(|r| r.meta.display.as_ref()).filter_map(|d| d.screenshots).sum(),
        stress_score,
        stress_scenes,
        unscored_scenes,
        score_basis: if rendered_fps.is_some() { "rendered" } else { "meter" },
        rendered_fps,
        frame_gen_fps,
        console: uniq(runs.iter().map(|r| r.meta.console.clone())),
        resolution: uniq(runs.iter().map(|r| r.meta.resolution.clone())),
        crashes: {
            let mut v: Vec<crash::Crash> = Vec::new();
            for c in runs.iter().filter_map(|r| r.meta.crash.clone()) {
                if !v.contains(&c) {
                    v.push(c);
                }
            }
            v
        },
        off_score_positions: stress.iter().chain(unscored.iter()).copied().collect(),
        quick: runs.iter().any(|r| r.meta.quick),
        overlay: {
            let mut v: Vec<bool> = Vec::new();
            for o in runs.iter().filter_map(|r| r.meta.overlay) {
                if !v.contains(&o) {
                    v.push(o);
                }
            }
            v
        },
        game_crashed: {
            let mut v: Vec<String> = Vec::new();
            for c in runs.iter().filter_map(|r| r.meta.game_crashed.clone()) {
                if !v.contains(&c) {
                    v.push(c);
                }
            }
            v
        },
        game_exe_name: {
            let mut v: Vec<String> = Vec::new();
            // Derived from the record's one exe-name field (`engine_exe`): only a generic
            // (inferred) run hashes its engine exe instead of larp.exe.
            for n in runs.iter().filter(|r| r.meta.launch_inferred).filter_map(|r| r.meta.engine_exe.clone()).filter(|n| record::exe_name_ok(n)) {
                if !v.contains(&n) {
                    v.push(n);
                }
            }
            v
        },
        crash_before_start: {
            let mut v: Vec<record::CrashBeforeStart> = Vec::new();
            for c in runs.iter().filter_map(|r| r.meta.crash_before_start.clone()).filter(record::CrashBeforeStart::valid) {
                if !v.contains(&c) {
                    v.push(c);
                }
            }
            v
        },
        route_sha256: {
            let mut v: Vec<String> = Vec::new();
            for h in runs.iter().flat_map(|r| r.meta.route_sha256.iter()) {
                if !v.contains(h) {
                    v.push(h.clone());
                }
            }
            v
        },
        frame_gen_ratio,
        light_deltas,
        vram_headroom,
        render_config: runs.iter().find_map(|r| r.meta.render_config.clone()),
        low01_fps,
        longest_ms,
        worst_1s_fps,
        pipelines,
        optiscaler_fps: runs.iter().any(|r| r.meta.optiscaler_fps == Some(true)),
        engine_exe: uniq(runs.iter().map(|r| r.meta.engine_exe.clone())),
        adapter_mismatch: runs.iter().any(|r| r.meta.adapter_mismatch),
        record_unreadable: runs.iter().any(|r| r.meta.record_unreadable),
        engine_family: uniq(runs.iter().map(|r| r.meta.engine_family.clone().filter(|f| record::family_ok(f)))),
    }
}

/// scorefix item 1: the code and plain line of a run whose `pack-run.json` exists but could not be read.
pub const RUN_RECORD_UNREADABLE: &str = "RUN_RECORD_UNREADABLE";
pub const RUN_RECORD_UNREADABLE_TEXT: &str = "the run record (pack-run.json) could not be read, so frame generation is unknown and the run compares with nothing";

/// scorefix item 2: runs made with different frame generation settings (on, off, unknown).
pub const SCORE_FG_MIXED: &str = "SCORE_FG_MIXED";
pub const SCORE_FG_MIXED_TEXT: &str = "these runs were made with different frame generation settings; score them separately";
/// scorefix item 2: scored runs with different comparability keys, one of them a `k3` key.
pub const SCORE_RUNS_MIXED: &str = "SCORE_RUNS_MIXED";
pub const SCORE_RUNS_MIXED_TEXT: &str = "these runs were made with different settings, builds, save buckets or render configs (different comparability keys); score them separately";

/// scorefix item 2: why run folders must not be scored together as one card, as `(code,
/// plain sentence)`; `None` when they may. The card takes several fields from the first
/// folder that has them (render config, frame generation state, hardware), so a mix would
/// make the result depend on the folder order. Refused: the runs' frame-generation states
/// differ ([`RunMeta::still_frame_gen_on`]; unknown differs from on and off), or the runs
/// that produced windows have different comparability keys and one of them is a `k3` key
/// (older keys and runs without any key keep today's behaviour). One folder is never refused.
pub fn runs_not_poolable(runs: &[RunInput]) -> Option<(&'static str, &'static str)> {
    let fg = runs.first()?.meta.still_frame_gen_on();
    if runs.iter().any(|r| r.meta.still_frame_gen_on() != fg) {
        return Some((SCORE_FG_MIXED, SCORE_FG_MIXED_TEXT));
    }
    let keys: Vec<Option<String>> = runs.iter().filter(|r| r.result.is_ok()).map(comparability_key).collect();
    let k3 = keys.iter().flatten().any(|k| k.starts_with(&format!("{KEY_RENDER_VERSION}|")));
    if k3 && keys.iter().any(|k| *k != keys[0]) {
        return Some((SCORE_RUNS_MIXED, SCORE_RUNS_MIXED_TEXT));
    }
    None
}

/// smallfix item 6: the plain line of `ADAPTER_MISMATCH` (card text and launcher).
pub const ADAPTER_MISMATCH_TEXT: &str = "the game reported a different graphics card from the one Windows used for its window, so check that the game runs on the card you want to measure";

/// smallfix item 7: why the card has no comparability key (the words the CLI
/// prints after `Comparability key: n/a`); `None` when it has one.
pub fn key_na_reason(c: &Card) -> Option<String> {
    if !c.comparability.is_empty() {
        return None;
    }
    let mismatch_key = match (c.preset.first(), &c.render_config) {
        (Some(p), Some(rc)) => !render::preset_mismatch(p, rc).is_empty(),
        _ => false,
    };
    Some(if c.record_unreadable {
        "run record (pack-run.json) unreadable: compare with nothing".to_string()
    } else if c.personal {
        "My settings run: personal, compare with nothing".to_string()
    } else if mismatch_key {
        "measured render config does not match the preset: not in the Fixed comparability class".to_string()
    } else if !c.comparability_na.is_empty() {
        c.comparability_na.join("; ")
    } else {
        "preset, build, exe hash or save bucket missing: compare with nothing".to_string()
    })
}

/// smallfix item 4: the numbers of every part of one session launch pooled the
/// way one card pools its scenes (geometric means over every scored scene,
/// the longest frame of all); `Err` names why the parts cannot be pooled.
#[derive(Debug, Clone, PartialEq)]
pub struct Combined {
    pub parts: usize,
    pub scenes: usize,
    pub score: Option<f64>,
    pub rendered_fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub low01_fps: Option<f64>,
    pub longest_ms: Option<f64>,
    /// A part has missing scenes, no score or ended early.
    pub partial: bool,
}

fn geo_of(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| r1((v.iter().map(|f| f.max(0.001).ln()).sum::<f64>() / v.len() as f64).exp()))
}

/// The one comparability rule for pooling session parts, used by [`combine`]
/// (the CLI combined block) and the launcher's combined card. Each part gives
/// its comparability key (the card's first key) and, without one, the reason it
/// has none ([`key_na_reason`]). `None` when the parts may be pooled: every part
/// has the same key, or no part has one and all for the same reason. Otherwise
/// `Some` with the plain reason the combined numbers are withheld.
pub fn parts_key_mismatch(parts: &[(Option<&str>, Option<&str>)]) -> Option<&'static str> {
    let first = parts.first()?;
    if parts.iter().all(|p| p == first) {
        return None;
    }
    Some(if parts.iter().all(|p| p.0.is_some()) {
        "different comparability keys"
    } else if parts.iter().all(|p| p.0.is_none()) {
        "the parts have no comparability key for different reasons"
    } else {
        "a part has no comparability key"
    })
}

/// [`parts_key_mismatch`] for cards: the first key and [`key_na_reason`] of each part.
fn cards_key_mismatch(parts: &[&Card]) -> Option<&'static str> {
    let reasons: Vec<Option<String>> = parts.iter().map(|c| key_na_reason(c)).collect();
    let keys: Vec<(Option<&str>, Option<&str>)> = parts.iter().zip(&reasons).map(|(c, r)| (c.comparability.first().map(String::as_str), r.as_deref())).collect();
    parts_key_mismatch(&keys)
}

/// smallfix item 4: pool the parts' cards (see [`Combined`]).
pub fn combine(parts: &[&Card]) -> Result<Combined, String> {
    let mut why: Vec<&str> = Vec::new();
    for w in parts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut note = |s: &'static str| {
            if !why.contains(&s) {
                why.push(s);
            }
        };
        if a.quick != b.quick {
            note("shortened and full-length parts were mixed");
        }
        if a.preset != b.preset {
            note("different settings presets were used");
        }
        if a.score_basis != b.score_basis {
            note("different score bases");
        }
        if a.personal != b.personal {
            note("a mix of My settings and fixed-preset parts");
        }
    }
    if let Some(k) = cards_key_mismatch(parts) {
        why.push(k);
    }
    if !why.is_empty() {
        return Err(why.join("; "));
    }
    let scenes: Vec<&SceneScore> = parts.iter().flat_map(|c| c.scenes.iter()).collect();
    let rendered = parts.iter().all(|c| c.score_basis == "rendered");
    let basis: Vec<f64> = scenes.iter().map(|s| if rendered { s.rendered_fps.unwrap_or(s.fps_median) } else { s.fps_median }).collect();
    let all = |f: &dyn Fn(&SceneScore) -> Option<f64>| -> Option<f64> {
        let v: Vec<f64> = scenes.iter().filter_map(|s| f(s)).collect();
        (v.len() == scenes.len()).then(|| geo_of(&v)).flatten()
    };
    Ok(Combined {
        parts: parts.len(),
        scenes: scenes.len(),
        score: geo_of(&basis).map(|g| r1(g * 100.0 / REFERENCE_FPS)),
        rendered_fps: if rendered { geo_of(&basis) } else { None },
        low1_fps: all(&|s| s.low1_fps),
        low01_fps: all(&|s| s.low01_fps),
        longest_ms: parts.iter().filter_map(|c| c.longest_ms).reduce(f64::max).map(r2),
        partial: parts.iter().any(|c| c.partial || c.score.is_none() || !c.crashes.is_empty() || !c.game_crashed.is_empty()),
    })
}

/// smallfix item 4: the printed result of a session launch: one labelled card
/// per part ("PART 1 of 2: v02"), then the labelled combined block. A single
/// card prints exactly as [`render_text`].
pub fn render_session_text(parts: &[&Card]) -> String {
    if parts.len() < 2 {
        return parts.first().map(|c| render_text(c)).unwrap_or_default();
    }
    let n = parts.len();
    let name = |c: &Card| if c.pack_id.is_empty() { "pack not recorded".to_string() } else { c.pack_id.join(", ") };
    let mut o = String::new();
    for (i, c) in parts.iter().enumerate() {
        o.push_str(&format!("=== PART {} of {n}: {} (this part only) ===\n", i + 1, name(c)));
        o.push_str(&render_text(c));
        o.push('\n');
    }
    let names: Vec<String> = parts.iter().map(|c| name(c)).collect();
    o.push_str(&format!("=== COMBINED: all {n} parts ({}) ===\n", names.join(", ")));
    match combine(parts) {
        Ok(c) => {
            let f1 = |v: Option<f64>, unit: &str| v.map_or_else(|| "n/a".to_string(), |x| format!("{x:.1}{unit}"));
            o.push_str(&format!("MBENCH SCORE (combined) {}{}\n", f1(c.score, ""), if c.partial { "  (PARTIAL)" } else { "" }));
            o.push_str(&format!("Scenes: {} over {} parts\n", c.scenes, c.parts));
            o.push_str(&format!("Rendered fps: {}\n", f1(c.rendered_fps, " fps")));
            o.push_str(&format!("1% low: {}\n", f1(c.low1_fps, " fps")));
            o.push_str(&format!("0.1% low: {}\n", f1(c.low01_fps, " fps")));
            o.push_str(&format!("Longest frame: {}\n", c.longest_ms.map_or_else(|| "n/a".to_string(), |m| format!("{m:.2} ms"))));
        }
        Err(why) => o.push_str(&format!("COMBINED: not shown (the parts are not directly comparable: {why}); each part above keeps its own result\n")),
    }
    o
}

/// HUD round 1: version prefix of a comparability key that carries the render config.
/// Old keys have no prefix and stay readable; old runs keep their old key.
pub const KEY_RENDER_VERSION: &str = "k3";

fn render_key_part(rc: &record::RenderConfig) -> String {
    fn s(o: &Option<String>) -> &str {
        o.as_deref().unwrap_or("")
    }
    let fg = match rc.frame_gen_on {
        Some(true) => "on",
        Some(false) => "off",
        None => "",
    };
    format!(
        "rt={}|up={}|upv={}|osv={}|mode={}|ratio={}|res={}>{}|fg={}|fgx={}|fgg={}|al={}",
        s(&rc.rt),
        s(&rc.upscaler),
        s(&rc.upscaler_version),
        s(&rc.optiscaler_version),
        s(&rc.mode),
        s(&rc.ratio),
        s(&rc.internal),
        s(&rc.output),
        fg,
        s(&rc.frame_gen_factor),
        s(&rc.frame_gen_generator),
        s(&rc.anti_lag)
    )
}

/// Phase 1: results compare only within one key: preset | title build (the
/// log's build number) | larp.exe sha256 (first 12) | save completion bucket.
/// `None` when any part is missing (the run is then comparable to nothing) or
/// the run used the player's own settings (M2). HUD round 1: a record with a
/// render config gets the versioned `k3|...` key (fail-closed: an absent field
/// is an empty token, distinct from any present value); old records keep their
/// old key so old comparisons stay within the old version.
pub fn comparability_key(r: &RunInput) -> Option<String> {
    // M2: a "My settings" run compares with nothing (the settings are the player's own).
    if r.meta.personal {
        return None;
    }
    // scorefix item 1: no key from the guessed inputs of an unreadable run record.
    if r.meta.record_unreadable {
        return None;
    }
    // Fixed preset vs measured render config: a run whose observed render config contradicts
    // its preset is not in the Fixed comparability class (old runs without a render config keep
    // their old key; absent fields never mismatch).
    if let (Some(p), Some(rc)) = (r.meta.preset.as_deref(), r.meta.render_config.as_ref()) {
        if !render::preset_mismatch(p, rc).is_empty() {
            return None;
        }
    }
    if key_unavailable(r).is_some() {
        return None;
    }
    let build = r.result.as_ref().ok().and_then(|w| w.game_build)?;
    let key = format!("{}|{}|{}|{}", r.meta.preset.as_ref()?, build, r.meta.game_exe_sha12.as_ref()?, r.meta.save_bucket.as_ref()?);
    // A-22: the overlay state is part of the key when the run recorded it (overlay on and off never mix).
    let key = match r.meta.overlay {
        Some(o) => format!("{key}|ov{}", u8::from(o)),
        None => key,
    };
    // Quick mode: a shortened run only ever compares with other quick runs.
    let key = if r.meta.quick { format!("{key}|quick") } else { key };
    // v0.2: the console profile is part of the key when the run recorded it.
    let key = match &r.meta.console {
        Some(c) => format!("{c}|{key}"),
        None => key,
    };
    let key = match &r.meta.render_config {
        Some(rc) => format!("{KEY_RENDER_VERSION}|{key}|{}", render_key_part(rc)),
        None => key,
    };
    // S-TESTER (R4): a recorded (untested) runtime never shares a key with a
    // pinned one: one token appended at the end; pinned keys are unchanged.
    // S-GENERIC (G7): inferred launch settings add one more token after it.
    // S-GENERIC v2: a renamed engine family adds `|fam=<stem>` after it (larp keys are unchanged).
    Some(match (r.meta.recorded_runtime || r.meta.launch_inferred, r.meta.launch_inferred) {
        (true, true) => match r.meta.engine_family.as_deref().filter(|f| record::family_ok(f)) {
            Some(f) => format!("{key}{RECORDED_KEY_TOKEN}{INFERRED_KEY_TOKEN}{FAMILY_KEY_TOKEN}{f}"),
            None => format!("{key}{RECORDED_KEY_TOKEN}{INFERRED_KEY_TOKEN}"),
        },
        (true, false) => format!("{key}{RECORDED_KEY_TOKEN}"),
        _ => key,
    })
}

/// Why a render-config (`k3`) run gets no comparability key, beyond a missing
/// preset/build/hash/bucket: no render config observed (upscaler, render and
/// output resolution all empty). F3: a run without PresentMon frame statistics
/// keeps its key (a player who cannot or will not grant PresentMon permission
/// stays comparable). Old records without a render config keep their old key;
/// a complete run is unaffected.
pub fn key_unavailable(r: &RunInput) -> Option<&'static str> {
    let rc = r.meta.render_config.as_ref()?;
    if r.meta.personal {
        return None;
    }
    // F2: a run already missing preset, build, exe hash or save bucket keeps
    // that original reason.
    let build = r.result.as_ref().ok().and_then(|w| w.game_build);
    if r.meta.preset.is_none() || build.is_none() || r.meta.game_exe_sha12.is_none() || r.meta.save_bucket.is_none() {
        return None;
    }
    if rc.upscaler.is_none() && rc.internal.is_none() && rc.output.is_none() {
        return Some(KEY_NA_NO_RENDER);
    }
    None
}

/// The plain reasons of [`key_unavailable`].
pub const KEY_NA_NO_RENDER: &str = "render config not observed (upscaler and resolutions empty): compare with nothing";

/// S-TESTER (R4): the token a recorded runtime's comparability key ends with.
pub const RECORDED_KEY_TOKEN: &str = "|rt=rec";
/// S-GENERIC (G7): the key token of a run with inferred launch settings.
pub const INFERRED_KEY_TOKEN: &str = "|lf=inf";
/// S-GENERIC v2: the key token naming a renamed engine family (`|fam=clancy`).
pub const FAMILY_KEY_TOKEN: &str = "|fam=";

fn or_unknown(v: &[String]) -> String {
    if v.is_empty() {
        "unknown".into()
    } else {
        v.join(", ")
    }
}

/// The plain reason a card has no score (its `no_score_reason` code).
pub fn no_score_text(code: Option<&str>) -> &'static str {
    match code {
        Some("NO_VALID_WINDOWS") => "no scene had a usable measurement, so there is nothing to score",
        Some("NO_SCENES") => "the pack has no scored scenes, only check or stress scenes",
        _ => "no scene could be scored",
    }
}

/// Copyable plain text. No line starts with "#" (it pastes cleanly into chat).
pub fn render_text(c: &Card) -> String {
    let mut o = String::new();
    match c.score {
        Some(s) => o.push_str(&format!("MBENCH SCORE {s:.1}{}\n", if c.partial { "  (PARTIAL)" } else { "" })),
        None => o.push_str(&format!("MBENCH SCORE none ({}): {}\n", c.no_score_reason.unwrap_or("NO_SCORE"), no_score_text(c.no_score_reason))),
    }
    o.push_str(&format!("100 = {:.0} fps in every scene (geometric mean of per-scene median fps; {})\n", c.reference_fps, c.schema));
    match (c.rendered_fps, c.frame_gen_fps) {
        // cardfix: never for an FG-off run; an unknown state keeps the old displayed-vs-rendered test.
        (Some(r), Some(g)) if c.frame_gen_state() == Some(true) || (c.frame_gen_state().is_none() && (g - r).abs() > 0.5) => o.push_str(&format!("Rendered fps {r:.1} (the score's basis) | with frame generation {g:.1} fps\n")),
        (Some(r), _) => o.push_str(&format!("Rendered fps {r:.1} (the score's basis)\n")),
        _ => o.push_str("Rendered fps: n/a (no PresentMon cut of every scored scene; the score uses the game's meter fps)\n"),
    }
    match c.low1_fps {
        Some(l) => o.push_str(&format!("1% low: {l:.1} fps (base, PresentMon rendered frames; geometric mean of per-scene median)\n")),
        None => o.push_str("1% low: n/a (no frame-time data yet)\n"),
    }
    if let Some(l) = c.low01_fps {
        o.push_str(&format!("0.1% low: {l:.1} fps (geometric mean of per-scene median)\n"));
    }
    if let Some(m) = c.longest_ms {
        o.push_str(&format!("Longest frame: {m:.2} ms\n"));
    }
    if let Some(w) = c.worst_1s_fps {
        o.push_str(&format!("Worst 1 s: {w:.1} fps\n"));
    }
    if let Some(p) = &c.pipelines {
        let n = |v: Option<u64>| v.map_or_else(|| "n/a".to_string(), |x| x.to_string());
        o.push_str(&format!("Shader pipelines: {} made at load, {} made the game wait, longest wait {}\n", n(p.made), n(p.waits.map(u64::from)), p.longest_wait_ms.map_or_else(|| "n/a".to_string(), |m| format!("{m} ms"))));
    }
    if c.optiscaler_fps {
        o.push_str(&format!("OPTISCALER_FPS_ON: {}\n", forkoverlay::WARNING));
    }
    if c.adapter_mismatch {
        o.push_str(&format!("ADAPTER_MISMATCH: {ADAPTER_MISMATCH_TEXT}\n"));
    }
    if c.record_unreadable {
        o.push_str(&format!("{RUN_RECORD_UNREADABLE}: {RUN_RECORD_UNREADABLE_TEXT}\n"));
    }
    if c.partial {
        let m: Vec<String> = c.missing_scenes.iter().map(|s| s.to_string()).collect();
        o.push_str(&format!("PARTIAL: no valid window for scene {} of {}\n", m.join(", "), c.expected_scenes));
    }
    // GAME_CRASHED_BEFORE_START: one plain headline instead of the crash lines when nothing was
    // measured (every code stays in the JSON).
    let measured_any = !(c.scenes.is_empty() && c.stress_scenes.is_empty() && c.unscored_scenes.is_empty());
    for b in &c.crash_before_start {
        o.push_str(&b.headline());
        o.push('\n');
    }
    let before_start_only = !c.crash_before_start.is_empty() && !measured_any;
    for cr in c.crashes.iter().filter(|_| !before_start_only) {
        let stall = match (cr.stall_s, &cr.stall_at) {
            (Some(s), Some(t)) => format!(", stalled {s} s at {t} UTC"),
            _ => String::new(),
        };
        let measured = c.scenes.len() + c.stress_scenes.len() + c.unscored_scenes.len();
        o.push_str(&format!("RUN ENDED EARLY: {}{} ({measured} of {} scenes measured; the measured scenes are kept)\n", cr.code, stall, c.expected_scenes));
    }
    for code in c.game_crashed.iter().filter(|_| !before_start_only) {
        o.push_str(&format!("GAME_CRASHED: the game logged an unhandled exception ({code}) during the run; the scenes measured before it are kept\n"));
    }
    let dropped: Vec<String> = c.scenes.iter().filter(|s| s.vram_drop).map(|s| s.scene.to_string()).collect();
    if !dropped.is_empty() {
        o.push_str(&format!("VRAM_DROP: scene {} (the card's memory budget fell 5% or more inside a window; fps there may be lower for that reason)\n", dropped.join(", ")));
    }
    let capped: Vec<String> = c.scenes.iter().filter(|s| s.cap_limited).map(|s| s.scene.to_string()).collect();
    if !capped.is_empty() {
        o.push_str(&format!("CAP_LIMITED: scene {} (fps within 5% of a frame cap with steady frame times, so it may measure the cap, not the GPU)\n", capped.join(", ")));
    }
    for s in c.scenes.iter().chain(c.stress_scenes.iter()).chain(c.unscored_scenes.iter()) {
        if !s.warnings.is_empty() {
            o.push_str(&format!("WARNINGS: scene {}: {}\n", s.scene, s.warnings.join(", ")));
        }
    }
    // Scene numbers are 1-based here, matching the launcher screens and the
    // launcher's light-delta wording.
    for d in &c.light_deltas {
        o.push_str(&format!(
            "DAY/NIGHT still delta {}: night scene {} / day scene {}: mean-luma ratio {:.2} (night {:.1} / day {:.1}), bright-pixel delta {:+.3}{}\n",
            d.pair,
            d.night_scene + 1,
            d.day_scene + 1,
            d.mean_luma_ratio,
            d.night_mean_luma,
            d.day_mean_luma,
            d.bright_pixel_delta,
            if metrics::light_delta_low(d.mean_luma_ratio) { " LIGHT_DELTA_LOW" } else { "" }
        ));
    }
    if let Some(v) = &c.vram_headroom {
        o.push_str(&format!("VRAM headroom: peak {:.1}% of budget ({:.1} MB of {:.1} MB), {:.1}% of time above 90% ({:.1} s), {} drop(s)\n", v.peak_pct, f64::from(v.peak_used_mb), f64::from(v.min_budget_mb), v.over_90_pct, v.above_90_s, v.drops));
    }
    if let Some(r) = c.frame_gen_ratio {
        o.push_str(&format!("Frame generation ratio (displayed/rendered): {:.2}x\n", r));
    }
    if let Some(rc) = &c.render_config {
        o.push_str(&format!("Render config: {}\n", rc.summary()));
    }
    if let (Some(p), Some(rc)) = (c.preset.first(), &c.render_config) {
        let diff = render::preset_mismatch(p, rc);
        if !diff.is_empty() {
            o.push_str(&format!("{}: preset {p} but measured {}; not counted in the Fixed comparability class\n", render::PRESET_RENDER_MISMATCH, diff.join("; ")));
        }
    }
    if !c.unscored_scenes.is_empty() {
        let l: Vec<String> = c.unscored_scenes.iter().map(|s| format!("{} ({:.1} fps)", s.scene, s.fps_median)).collect();
        o.push_str(&format!("UNSCORED check scenes (never in the score): {}\n", l.join(", ")));
    }
    if let Some(x) = c.stress_score {
        o.push_str(&format!("STRESS SUB-SCORE {x:.1} (stress scenes {}; never in the main score)\n", c.stress_scenes.iter().map(|s| s.scene.to_string()).collect::<Vec<_>>().join(", ")));
    }
    for h in &c.route_sha256 {
        o.push_str(&format!("route_sha256 {h}\n"));
    }
    if !c.scenes.is_empty() {
        o.push_str("\nscene  fps(med)  min(win) spread  noise  windows 1%low   p99(ms)\n");
        for s in &c.scenes {
            let cv = s.cv_pct.map_or("n/a".to_string(), |v| format!("{v:.1}%"));
            let low = s.low1_fps.map_or("n/a".to_string(), |v| format!("{v:.1}"));
            let p99 = s.p99_ms.map_or("n/a".to_string(), |v| format!("{v:.2}"));
            o.push_str(&format!("{:<6} {:<9.1} {:<8.1} {:<7} {:<6} {:<8} {:<7} {}\n", s.scene, s.fps_median, s.fps_min, cv, s.noise, s.windows, low, p99));
        }
    }
    let fopt = |v: Option<f64>, d: usize| v.map_or_else(|| "n/a".to_string(), |x| format!("{:.*}", d, x));
    for s in c.scenes.iter().chain(c.stress_scenes.iter()).chain(c.unscored_scenes.iter()) {
        let has_bands = s.p50_ms.is_some() || s.p90_ms.is_some() || s.p95_ms.is_some() || s.p999_ms.is_some() || s.min_frame_fps.is_some() || s.pct_gt_33ms.is_some() || s.pct_gt_50ms.is_some() || s.low_1s_fps.is_some();
        if has_bands {
            o.push_str(&format!(
                "scene {} frame times: p50 {} ms, p90 {} ms, p95 {} ms, p99.9 {} ms, min-frame {} fps, >33 ms {}%, >50 ms {}%, 1 s low {} fps\n",
                s.scene,
                fopt(s.p50_ms, 2),
                fopt(s.p90_ms, 2),
                fopt(s.p95_ms, 2),
                fopt(s.p999_ms, 2),
                fopt(s.min_frame_fps, 1),
                fopt(s.pct_gt_33ms, 1),
                fopt(s.pct_gt_50ms, 1),
                fopt(s.low_1s_fps, 1)
            ));
        }
        if let Some(st) = &s.still {
            let fg = match st.frame_gen_on {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            };
            o.push_str(&format!("scene {} still: mean luma {:.1}, dark {:.3}, bright {:.3}, saturated-bright {:.3}, FG {}\n", s.scene, st.mean_luma, st.frac_lt8, st.frac_gt250, st.frac_saturated_bright, fg));
        }
        if let Some(m) = &s.motion {
            o.push_str(&format!(
                "scene {} motion: yaw span {:.1} deg, angular rate mean/max {:.2}/{:.2} deg/s, translation mean/max {:.2}/{:.2} m/s, FOV {:.1}-{:.1} deg, path {:.1} s / window {} s\n",
                s.scene, m.yaw_span_deg, m.angular_rate_mean_deg_s, m.angular_rate_max_deg_s, m.translation_mean_mps, m.translation_max_mps, m.fov_min_deg, m.fov_max_deg, m.path_s, m.window_s
            ));
        }
        if let Some(v) = &s.vram_headroom {
            o.push_str(&format!("scene {} VRAM headroom: peak {:.1}% of budget, {:.1}% of time above 90% ({:.1} s), {} drop(s)\n", s.scene, v.peak_pct, v.over_90_pct, v.above_90_s, v.drops));
        }
    }
    o.push_str("\nlaunches\n");
    for l in &c.launches {
        o.push_str(&format!("{}: {} window(s) used\n", l.run, l.windows_used));
        for e in &l.excluded {
            o.push_str(&format!("  excluded {e}\n"));
        }
    }
    o.push('\n');
    match &c.gpu {
        Some(g) => o.push_str(&format!("GPU: {} (vendor {} device {}), driver {}\n", g.name, g.vendor_id, g.device_id, g.driver.as_deref().unwrap_or("unknown"))),
        None => o.push_str("GPU: unknown\n"),
    }
    // S-OPTI: one source of truth and one wording. A run with a render config states frame
    // generation from it (the same phrase as its Render config row); only an older run
    // without one keeps the layer-log line.
    match (&c.render_config, &c.frame_gen, c.frame_gen_on) {
        _ if c.record_unreadable => o.push_str("Frame generation: unknown (run record unreadable)\n"),
        (Some(rc), _, _) => match (rc.frame_gen_text(), rc.frame_gen_on) {
            (Some(t), Some(true)) => o.push_str(&format!("Frame generation: {t}; meter fps may be output fps, base fps not separated\n")),
            (Some(t), _) => o.push_str(&format!("Frame generation: {t}\n")),
            (None, _) => o.push_str("Frame generation: unknown\n"),
        },
        (None, Some(f), true) => o.push_str(&format!("Frame generation: ON ({f}); meter fps may be output fps, base fps not separated\n")),
        (None, Some(f), false) => o.push_str(&format!("Frame generation: off ({f})\n")),
        (None, None, _) => o.push_str("Frame generation: unknown\n"),
    }
    o.push_str(&format!("Runtime: {}\n", or_unknown(&c.runtime)));
    if !c.engine_family.is_empty() {
        o.push_str(&format!("Engine family: {}\n", c.engine_family.join(", ")));
    }
    o.push_str(&format!("Title build: {}\n", or_unknown(&c.runtime_builds)));
    o.push_str(&format!("Director sha256: {}\n", or_unknown(&c.director_sha)));
    let plans: Vec<String> = c.plan_sha.iter().map(|p| p.chars().take(12).collect()).collect();
    o.push_str(&format!("Pack: {}\n", if c.pack_id.is_empty() { "not recorded (run predates pack-run.json)".to_string() } else { c.pack_id.join(", ") }));
    o.push_str(&format!("Pack sha256: {}\n", if c.pack_sha256.is_empty() { "not recorded".to_string() } else { c.pack_sha256.join(", ") }));
    if c.pack_sha256.len() > 1 {
        o.push_str("WARNING: launches are from different pack contents; the score pools them\n");
    }
    o.push_str(&format!("Plan sha256 (first 12, differs per launch): {}\n", or_unknown(&plans)));
    o.push_str(&format!("Console profile: {}\n", or_unknown(&c.console)));
    o.push_str(&format!("Requested resolution: {}\n", or_unknown(&c.resolution)));
    if c.quick {
        o.push_str("Run length: QUICK (shortened: fewer scenes, shorter windows); compares only with other quick runs\n");
    }
    if c.personal {
        o.push_str("Settings mode: My settings (personal, not comparable): no preset was applied\n");
        o.push_str(&format!("My settings: {}\n", if c.my_settings.is_empty() { "not detected".to_string() } else { c.my_settings.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ") }));
    }
    o.push_str(&format!("Preset: {}\n", if c.preset.is_empty() { "none (the game's own settings)".to_string() } else { c.preset.join(", ") }));
    // The file the sha256 is of: the recorded engine exe of a generic (inferred) run; else
    // larp.exe (a launcher runtime's run hashes the copy's larp.exe, its engine exe is the
    // "Game program" row below).
    if c.game_exe_name.is_empty() {
        o.push_str(&format!("Game exe (larp.exe) sha256, first 12: {}\n", or_unknown(&c.game_exe_sha12)));
    } else {
        o.push_str(&format!("Game exe ({}) sha256, first 12: {}\n", c.game_exe_name.join(", "), or_unknown(&c.game_exe_sha12)));
    }
    if !c.engine_exe.is_empty() {
        o.push_str(&format!("Game program: {}\n", c.engine_exe.join(", ")));
    }
    o.push_str(&format!("Save completion bucket: {}\n", if c.save_bucket.is_empty() { "unknown".to_string() } else { c.save_bucket.iter().map(|b| format!("{b} %")).collect::<Vec<_>>().join(", ") }));
    o.push_str(&format!("Comparability key: {}\n", match key_na_reason(c) {
        Some(why) => format!("n/a ({why})"),
        None => c.comparability.join(", "),
    }));
    if c.comparability.len() > 1 {
        o.push_str("WARNING: launches have different comparability keys; the score pools them\n");
    }
    o.push_str(&format!("Display: {}\n", if c.display.is_empty() { "not recorded".to_string() } else { c.display.join(", ") }));
    if c.screenshots > 0 {
        o.push_str(&format!("Screenshots: {}\n", c.screenshots));
    }
    if c.display.len() > 1 {
        o.push_str("WARNING: the game window's size or mode changed between samples\n");
    }
    o.push_str("Save id: not recorded\n");
    o.push_str(&format!("Date: {}\n", or_unknown(&c.dates)));
    o
}

pub fn render_json(c: &Card) -> String {
    serde_json::to_string_pretty(c).expect("serialize") + "\n"
}

/// R3: does the document's `found` id name `current` (an `mbench-` id) in the new
/// or the old (`lbench-`) spelling? Same rule as `mbench_core::schema::is`
/// (this crate does not depend on `mbench-core`).
pub(crate) fn schema_is(found: &str, current: &str) -> bool {
    match current.strip_prefix("mbench-") {
        Some(rest) => found == current || found.strip_prefix("lbench-") == Some(rest),
        None => found == current,
    }
}

#[cfg(test)]
mod g9_tests {
    use super::*;

    #[test]
    fn cap_limited_is_within_five_percent_of_a_cap() {
        assert!(cap_limited(60.0, None) && cap_limited(57.2, None) && cap_limited(62.9, None) && cap_limited(143.0, None));
        assert!(!cap_limited(56.0, None) && !cap_limited(130.0, None) && !cap_limited(f64::NAN, None));
        // The real active refresh rate passed in counts as a cap (even a rate
        // outside the fallback list), and the fallback list covers common panels.
        assert!(cap_limited(133.0, Some(133.0)) && cap_limited(134.0, Some(133.0)) && cap_limited(134.0, 133.0));
        assert!(!cap_limited(133.0, None) && !cap_limited(134.0, None));
        for hz in [75.0, 100.0, 170.0, 180.0, 200.0, 360.0] {
            assert!(cap_limited(hz, Some(hz)), "rate {hz}");
            assert!(cap_limited(hz, None), "fallback {hz}");
        }
        assert!(cap_limited(180.0 * 1.04, Some(180.0)) && cap_limited(180.0 * 0.96, Some(180.0)));
        assert!(!cap_limited(155.0, Some(133.0)));
        assert!(cap_limited(360.0 * 1.05, Some(360.0)));
        // v-sync steps of the recorded rate count as caps.
        assert!(cap_limited(72.0, Some(144.0)) && cap_limited(36.0, Some(144.0)) && !cap_limited(41.0, Some(144.0)));
    }

    /// The 2026-12-18/19 evidence: scenes averaging 29.6, 47.1, 48.3 and 52.4 fps sat near
    /// the 30 / 48 / 50 fallback caps and were flagged although their frame times were
    /// spread (p95 / p50 1.22 to 1.40). Only the 60 fps scene on the 60 Hz, 60 fps-limited
    /// run (p50 16.70 ms, p95 17.78 ms) is really capped.
    #[test]
    fn cap_limited_needs_cap_like_tight_frame_times() {
        assert!(!cap_limited_scene(29.6, Some(60.0), Some(33.11), Some(44.09)));
        assert!(!cap_limited_scene(46.9, Some(60.0), Some(21.18), Some(25.77)));
        assert!(!cap_limited_scene(48.3, Some(60.0), Some(20.63), Some(25.59)));
        assert!(!cap_limited_scene(52.4, Some(60.0), Some(18.49), Some(25.86)));
        assert!(cap_limited_scene(59.9, Some(60.0), Some(16.70), Some(17.78)));
        // Tight but nowhere near a cap: not capped.
        assert!(!cap_limited_scene(55.9, Some(60.0), Some(17.75), Some(19.70)));
        // No frame-time percentiles: the fps test alone decides (as before).
        assert!(cap_limited_scene(59.9, Some(60.0), None, None) && !cap_limited_scene(55.9, Some(60.0), None, None));
        assert_eq!(cap_like_spread(Some(0.0), Some(1.0)), None);
    }
}
