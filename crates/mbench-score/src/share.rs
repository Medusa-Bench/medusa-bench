// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S7: the share schema `mbench-share/4` (writer) and the offline `.lbshare`
//! export. Readers also accept the old exact shapes `mbench-share/3`,
//! `mbench-share/2`, `mbench-share/1` and `lbench-share/1` (strict per version:
//! /1 has no `personal`, `gpu_bound_pct`, `crowd` or R32 metric fields; /2 adds
//! `personal`, `gpu_bound_pct` and `crowd`; /3 adds the R32 metric fields to the
//! result and every scene; /4 is /3 plus the top-level `session`: null, or the
//! benchmark this part belongs to as a random id, the test word, whether the
//! explosions part was included and the part's place). Whitelist only: counts,
//! numbers, hashes, coarse hardware, a day and random ids. Never in it: run
//! folder names, launch time, time zone, paths, coordinates, logs, screenshots,
//! device ids (the session id is random, never derived from a folder or a time).
//! Nothing here touches a network; an `.lbshare` file is the exact JSON that an
//! upload sends.

use crate::metrics::{LightDelta, MotionMeta, VramHeadroom};
use crate::still::StillStats;
use crate::{Card, SceneScore};
use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "mbench-share/4";
pub const SCHEMA_V3: &str = "mbench-share/3";
pub const SCHEMA_V2: &str = "mbench-share/2";
pub const SCHEMA_V1: &str = "mbench-share/1";
pub const EXT: &str = "lbshare";
pub const ATTESTATION: &str = "self-reported-unverified";

/// The whole document. Serialized by hand (below) so the `session` key is written
/// only for `mbench-share/4` and later (older shapes never had it).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ShareDoc {
    pub schema: String,
    pub client: Client,
    /// Fresh random id per export (never derived from the machine).
    pub submission_id: String,
    pub pack: Pack,
    pub game: Game,
    pub runtime: Runtime,
    pub hw: Hw,
    pub settings: Settings,
    pub result: ShareResult,
    pub validity: Validity,
    /// UTC day only (`YYYY-MM-DD`).
    pub date: Option<String>,
    /// /2: a "My settings" run (never comparable). `settings.preset` is still `my-settings` for /1 readers.
    #[serde(default)]
    pub personal: bool,
    /// /4: the benchmark (one game launch or one launcher test) this part belongs to;
    /// `None` = not part of a known benchmark (a plain command-line run, an older run).
    #[serde(default)]
    pub session: Option<ShareSession>,
}

/// The test words of [`ShareSession::test`]: the launcher's tests, and `custom`
/// for any other set of parts (packs chained by hand on the command line).
pub const SESSION_TESTS: [&str; 6] = ["standard", "extended", "night", "skyline", "explosions", "custom"];
/// The most parts one benchmark has (`mbench pack run --session` chains at most 8).
pub const SESSION_MAX_PARTS: u8 = 8;

/// /4: which benchmark a part belongs to. The site groups parts by `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareSession {
    /// 32 lowercase hex characters, random per benchmark (see [`new_submission_id`]).
    pub id: String,
    /// One of [`SESSION_TESTS`].
    pub test: String,
    /// Whether the benchmark included its explosions part.
    pub explosions: bool,
    /// This part's place, 1-based, and the benchmark's part count (`part <= of <= 8`).
    pub part: u8,
    pub of: u8,
}

/// A session id: exactly 32 lowercase hex characters.
pub fn session_id_ok(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A test word of [`SESSION_TESTS`].
pub fn session_test_ok(test: &str) -> bool {
    SESSION_TESTS.contains(&test)
}

impl ShareSession {
    /// The id is 32 lowercase hex, the test word is known and `1 <= part <= of <= 8`.
    pub fn valid(&self) -> bool {
        session_id_ok(&self.id) && session_test_ok(&self.test) && (1..=SESSION_MAX_PARTS).contains(&self.of) && (1..=self.of).contains(&self.part)
    }
}

impl Serialize for ShareDoc {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let with_session = schema_version(&self.schema).is_some_and(|v| v >= 4);
        let mut st = s.serialize_struct("ShareDoc", if with_session { 13 } else { 12 })?;
        st.serialize_field("schema", &self.schema)?;
        st.serialize_field("client", &self.client)?;
        st.serialize_field("submission_id", &self.submission_id)?;
        st.serialize_field("pack", &self.pack)?;
        st.serialize_field("game", &self.game)?;
        st.serialize_field("runtime", &self.runtime)?;
        st.serialize_field("hw", &self.hw)?;
        st.serialize_field("settings", &self.settings)?;
        st.serialize_field("result", &self.result)?;
        st.serialize_field("validity", &self.validity)?;
        st.serialize_field("date", &self.date)?;
        st.serialize_field("personal", &self.personal)?;
        if with_session {
            st.serialize_field("session", &self.session)?;
        }
        st.end()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Client {
    pub tool_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pack {
    pub pack_id: Option<String>,
    pub pack_sha256: Option<String>,
    pub route_sha256: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub title_build: Option<String>,
    pub game_exe_sha12: Option<String>,
    pub save_bucket: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Runtime {
    pub family: Option<String>,
    pub version: Option<String>,
    pub commit: Option<String>,
    pub gpu_line: Option<String>,
    pub backend: Option<String>,
    pub launcher: Option<String>,
}

/// Coarse by default: no device id, no VRAM size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hw {
    pub gpu_name: Option<String>,
    pub gpu_vendor_id: Option<String>,
    pub driver: Option<String>,
    pub cpu_model: Option<String>,
    pub cpu_threads: Option<u32>,
    pub ram_gb: Option<u32>,
    pub os_build: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub preset: Option<String>,
    pub console: Option<String>,
    pub resolution: Option<String>,
    pub frame_gen: Option<String>,
    pub frame_gen_on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareScene {
    pub scene: u32,
    pub windows: u32,
    pub fps_median: f64,
    pub fps_min: f64,
    pub cv_pct: Option<f64>,
    pub low1_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub rendered_fps: Option<f64>,
    pub hitches_per_min: Option<f64>,
    /// /2: percent of the scene's rendered frames that were GPU-bound.
    #[serde(default)]
    pub gpu_bound_pct: Option<f64>,
    /// /2: peds and vehicles near the player (medians and maxima over the scene's windows).
    #[serde(default)]
    pub crowd: Option<ShareCrowd>,
    /// R32 M1/M2: optional frame-time bands, min-frame fps, over-threshold shares and 1 s low.
    #[serde(default)]
    pub p50_ms: Option<f64>,
    #[serde(default)]
    pub p90_ms: Option<f64>,
    #[serde(default)]
    pub p95_ms: Option<f64>,
    #[serde(default)]
    pub p999_ms: Option<f64>,
    #[serde(default)]
    pub min_frame_fps: Option<f64>,
    #[serde(default)]
    pub pct_gt_33ms: Option<f64>,
    #[serde(default)]
    pub pct_gt_50ms: Option<f64>,
    #[serde(default)]
    pub low_1s_fps: Option<f64>,
    /// R32 M3/M8: still luma statistics and FG tag.
    #[serde(default)]
    pub still: Option<StillStats>,
    /// R32 M6: camera motion coverage metadata.
    #[serde(default)]
    pub motion: Option<MotionMeta>,
    /// R32 M3/M4/M5: warning codes (warning-only).
    #[serde(default)]
    pub warnings: Vec<String>,
    /// R32 M7: VRAM headroom of the scene's included windows.
    #[serde(default)]
    pub vram_headroom: Option<VramHeadroom>,
    /// R32 M8: displayed / rendered fps ratio of the scene.
    #[serde(default)]
    pub frame_gen_ratio: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShareCrowd {
    pub peds_median: u32,
    pub peds_max: u32,
    pub vehicles_median: u32,
    pub vehicles_max: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareResult {
    pub score: Option<f64>,
    pub score_basis: String,
    pub reference_fps: f64,
    pub rendered_fps: Option<f64>,
    pub frame_gen_fps: Option<f64>,
    pub low1_fps: Option<f64>,
    pub partial: bool,
    pub scenes: Vec<ShareScene>,
    /// R32 M8: card-level displayed / rendered fps ratio.
    #[serde(default)]
    pub frame_gen_ratio: Option<f64>,
    /// R32 M7: card-level VRAM headroom.
    #[serde(default)]
    pub vram_headroom: Option<VramHeadroom>,
    /// R32 M4: day/night still deltas on paired anchor/path pairs.
    #[serde(default)]
    pub light_deltas: Vec<LightDelta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Validity {
    pub valid: bool,
    pub codes: Vec<String>,
    pub comparability_key: Option<String>,
    pub attestation: String,
}

fn scene(s: &SceneScore) -> ShareScene {
    ShareScene {
        scene: s.scene,
        windows: s.windows as u32,
        fps_median: s.fps_median,
        fps_min: s.fps_min,
        cv_pct: s.cv_pct,
        low1_fps: s.low1_fps,
        p99_ms: s.p99_ms,
        rendered_fps: s.rendered_fps,
        hitches_per_min: s.hitches_per_min,
        gpu_bound_pct: s.gpu_bound_pct,
        crowd: s.crowd.map(|c| ShareCrowd { peds_median: c.peds, peds_max: c.peds_max, vehicles_median: c.vehicles, vehicles_max: c.vehicles_max }),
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
    }
}

fn first(v: &[String]) -> Option<String> {
    v.first().cloned()
}

/// cardfix: the share key's last field. A k3 card key carries the render config's `fg=` token,
/// and the share field says the same: `on` -> `fg`, `off` -> `nofg`, unknown (empty) -> empty.
/// An older key (no render config) keeps the old field from `frame_gen_on`.
pub fn key_fg_field(card_key: &str, frame_gen_on: bool) -> &'static str {
    if card_key.starts_with("k3|") {
        if let Some(t) = card_key.split('|').find_map(|s| s.strip_prefix("fg=")) {
            return match t {
                "on" => "fg",
                "off" => "nofg",
                _ => "",
            };
        }
    }
    if frame_gen_on {
        "fg"
    } else {
        "nofg"
    }
}

/// cardfix: whether a share document says frame generation was on (`None` = unknown): a
/// c3 key's last field when the document has one, else `settings.frame_gen_on`.
pub fn doc_frame_gen_state(d: &ShareDoc) -> Option<bool> {
    match d.validity.comparability_key.as_deref() {
        Some(k) if k.starts_with("c3|") => match k.rsplit('|').next() {
            Some("fg") => Some(true),
            Some("nofg") => Some(false),
            _ => None,
        },
        _ => Some(d.settings.frame_gen_on),
    }
}

/// Build the share document from a card. `submission_id` is passed in (see [`new_submission_id`]).
/// The document has no session; the caller sets `session` when the run folder names one.
pub fn from_card(c: &Card, submission_id: &str) -> ShareDoc {
    let b = c.builds.first();
    let hw = c.hardware.clone().unwrap_or_default();
    // 0.1.2: the card's own verdict (the same one the results page shows).
    let verdict = c.verdict();
    let key = c.comparability.first().filter(|_| !c.personal).map(|k| {
        // v2 key: the card's key plus pack, resolution, runtime version and frame generation.
        // HUD round 1: a render-config card key (`k3|...`) bumps the share key to c3; old keys stay c2.
        let ver = if k.starts_with("k3|") { "c3" } else { "c2" };
        let pack12: String = c.pack_sha256.first().map(|p| p.chars().take(12).collect()).unwrap_or_default();
        format!("{ver}|{k}|{pack12}|{}|{}|{}", c.resolution.first().map_or("", |s| s), b.and_then(|b| b.runtime_version.as_deref()).unwrap_or(""), key_fg_field(k, c.frame_gen_on))
    });
    ShareDoc {
        schema: SCHEMA.into(),
        client: Client { tool_version: env!("CARGO_PKG_VERSION").into() },
        submission_id: submission_id.into(),
        pack: Pack { pack_id: first(&c.pack_id), pack_sha256: first(&c.pack_sha256), route_sha256: c.route_sha256.clone() },
        game: Game { title_build: first(&c.runtime_builds), game_exe_sha12: first(&c.game_exe_sha12), save_bucket: first(&c.save_bucket) },
        runtime: Runtime {
            family: b.and_then(|b| b.runtime_family.clone()),
            version: b.and_then(|b| b.runtime_version.clone()),
            commit: b.and_then(|b| b.runtime_commit.clone()),
            gpu_line: b.and_then(|b| b.gpu_line.clone()),
            backend: b.and_then(|b| b.backend.clone()),
            // The launcher's own name (`MBENCH_LAUNCHER`) when it gave one, else the
            // profile id the website derives from the family and version.
            launcher: b.and_then(|b| b.launcher.clone()).or_else(|| crate::launcher_id::from_family(b.and_then(|b| b.runtime_family.as_deref()), b.and_then(|b| b.runtime_version.as_deref()))),
        },
        hw: Hw {
            gpu_name: c.gpu.as_ref().map(|g| g.name.clone()),
            gpu_vendor_id: c.gpu.as_ref().map(|g| g.vendor_id.clone()),
            driver: c.gpu.as_ref().and_then(|g| g.driver.clone()),
            cpu_model: hw.cpu_model,
            cpu_threads: hw.cpu_threads,
            ram_gb: hw.ram_gb,
            os_build: hw.os_build,
        },
        // A personal run sets `personal` and, for /1 readers, the preset `my-settings`; its
        // comparability key is null (never in a leaderboard group).
        settings: Settings { preset: if c.personal { Some(crate::record::PERSONAL_PRESET.into()) } else { first(&c.preset) }, console: first(&c.console), resolution: first(&c.resolution), frame_gen: c.frame_gen.clone(), frame_gen_on: c.frame_gen_on },
        result: ShareResult { score: c.score, score_basis: c.score_basis.into(), reference_fps: c.reference_fps, rendered_fps: c.rendered_fps, frame_gen_fps: c.frame_gen_fps, low1_fps: c.low1_fps, partial: c.partial, scenes: c.scenes.iter().map(scene).collect(), frame_gen_ratio: c.frame_gen_ratio, vram_headroom: c.vram_headroom.clone(), light_deltas: c.light_deltas.clone() },
        validity: Validity { valid: verdict.valid, codes: verdict.codes, comparability_key: key, attestation: ATTESTATION.into() },
        date: c.dates.first().map(|d| d.chars().take(10).collect()),
        personal: c.personal,
        session: None,
    }
}

/// 32 hex chars from the process-random hasher keys and the clock; carries nothing about the machine.
pub fn new_submission_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut out = String::new();
    for salt in 0u8..2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write(&ns.to_le_bytes());
        h.write_u8(salt);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

pub fn to_json(d: &ShareDoc) -> String {
    serde_json::to_string_pretty(d).expect("serialize") + "\n"
}

/// Schema version of an id: 1 for `mbench-share/1` / `lbench-share/1`, 2 for
/// `mbench-share/2`, 3 for `mbench-share/3`, 4 for `mbench-share/4`.
pub fn schema_version(id: &str) -> Option<u8> {
    match id {
        "mbench-share/1" | "lbench-share/1" => Some(1),
        "mbench-share/2" => Some(2),
        "mbench-share/3" => Some(3),
        "mbench-share/4" => Some(4),
        _ => None,
    }
}

// Exact key sets per schema version (the site mirrors them in validate.ts /
// validate.js). Any unknown or missing key fails the strict parse.
const DOC_V1: [&str; 11] = ["schema", "client", "submission_id", "pack", "game", "runtime", "hw", "settings", "result", "validity", "date"];
const DOC_V2: [&str; 12] = ["schema", "client", "submission_id", "pack", "game", "runtime", "hw", "settings", "result", "validity", "date", "personal"];
const DOC_V4: [&str; 13] = ["schema", "client", "submission_id", "pack", "game", "runtime", "hw", "settings", "result", "validity", "date", "personal", "session"];
const SESSION_KEYS: [&str; 5] = ["id", "test", "explosions", "part", "of"];
const CLIENT_KEYS: [&str; 1] = ["tool_version"];
const PACK_KEYS: [&str; 3] = ["pack_id", "pack_sha256", "route_sha256"];
const GAME_KEYS: [&str; 3] = ["title_build", "game_exe_sha12", "save_bucket"];
const RUNTIME_KEYS: [&str; 6] = ["family", "version", "commit", "gpu_line", "backend", "launcher"];
const HW_KEYS: [&str; 7] = ["gpu_name", "gpu_vendor_id", "driver", "cpu_model", "cpu_threads", "ram_gb", "os_build"];
const SETTINGS_KEYS: [&str; 5] = ["preset", "console", "resolution", "frame_gen", "frame_gen_on"];
const VALIDITY_KEYS: [&str; 4] = ["valid", "codes", "comparability_key", "attestation"];
const RESULT_KEYS: [&str; 8] = ["score", "score_basis", "reference_fps", "rendered_fps", "frame_gen_fps", "low1_fps", "partial", "scenes"];
const RESULT_V3_KEYS: [&str; 11] = ["score", "score_basis", "reference_fps", "rendered_fps", "frame_gen_fps", "low1_fps", "partial", "scenes", "frame_gen_ratio", "vram_headroom", "light_deltas"];
const SCENE_V1_KEYS: [&str; 9] = ["scene", "windows", "fps_median", "fps_min", "cv_pct", "low1_fps", "p99_ms", "rendered_fps", "hitches_per_min"];
const SCENE_V2_KEYS: [&str; 11] = ["scene", "windows", "fps_median", "fps_min", "cv_pct", "low1_fps", "p99_ms", "rendered_fps", "hitches_per_min", "gpu_bound_pct", "crowd"];
const SCENE_V3_KEYS: [&str; 24] = [
    "scene",
    "windows",
    "fps_median",
    "fps_min",
    "cv_pct",
    "low1_fps",
    "p99_ms",
    "rendered_fps",
    "hitches_per_min",
    "gpu_bound_pct",
    "crowd",
    "p50_ms",
    "p90_ms",
    "p95_ms",
    "p999_ms",
    "min_frame_fps",
    "pct_gt_33ms",
    "pct_gt_50ms",
    "low_1s_fps",
    "still",
    "motion",
    "warnings",
    "vram_headroom",
    "frame_gen_ratio",
];
const CROWD_KEYS: [&str; 4] = ["peds_median", "peds_max", "vehicles_median", "vehicles_max"];
const STILL_KEYS: [&str; 5] = ["mean_luma", "frac_lt8", "frac_gt250", "frac_saturated_bright", "frame_gen_on"];
const MOTION_KEYS: [&str; 9] = ["yaw_span_deg", "angular_rate_mean_deg_s", "angular_rate_max_deg_s", "translation_mean_mps", "translation_max_mps", "fov_min_deg", "fov_max_deg", "path_s", "window_s"];
const VRAM_KEYS: [&str; 8] = ["peak_used_mb", "min_budget_mb", "peak_pct", "over_90_pct", "above_90_s", "total_s", "drops", "samples"];
const LIGHT_DELTA_KEYS: [&str; 7] = ["pair", "night_scene", "day_scene", "night_mean_luma", "day_mean_luma", "mean_luma_ratio", "bright_pixel_delta"];

fn exact_keys(v: &serde_json::Value, keys: &[&str]) -> bool {
    v.as_object().is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}

fn exact_or_null(v: Option<&serde_json::Value>, keys: &[&str]) -> bool {
    match v {
        Some(serde_json::Value::Null) => true,
        Some(x) => exact_keys(x, keys),
        None => false,
    }
}

fn shape_ok(v: &serde_json::Value, ver: u8) -> bool {
    let Some(d) = v.as_object() else { return false };
    let doc_keys: &[&str] = match ver {
        1 => &DOC_V1,
        2 | 3 => &DOC_V2,
        _ => &DOC_V4,
    };
    if !exact_keys(v, doc_keys) {
        return false;
    }
    if ver >= 4 && !exact_or_null(d.get("session"), &SESSION_KEYS) {
        return false;
    }
    let sections: [(&str, &[&str]); 7] = [
        ("client", &CLIENT_KEYS),
        ("pack", &PACK_KEYS),
        ("game", &GAME_KEYS),
        ("runtime", &RUNTIME_KEYS),
        ("hw", &HW_KEYS),
        ("settings", &SETTINGS_KEYS),
        ("validity", &VALIDITY_KEYS),
    ];
    for (name, keys) in sections {
        if !d.get(name).is_some_and(|x| exact_keys(x, keys)) {
            return false;
        }
    }
    let Some(result) = d.get("result") else { return false };
    if !exact_keys(result, if ver >= 3 { &RESULT_V3_KEYS } else { &RESULT_KEYS }) {
        return false;
    }
    let Some(scenes) = result.get("scenes").and_then(serde_json::Value::as_array) else { return false };
    let scene_keys: &[&str] = match ver {
        1 => &SCENE_V1_KEYS,
        2 => &SCENE_V2_KEYS,
        _ => &SCENE_V3_KEYS,
    };
    for s in scenes {
        if !exact_keys(s, scene_keys) {
            return false;
        }
        if ver >= 2 && !s.get("crowd").is_some_and(|x| exact_or_null(Some(x), &CROWD_KEYS)) {
            return false;
        }
        if ver >= 3
            && (!s.get("still").is_some_and(|x| exact_or_null(Some(x), &STILL_KEYS))
                || !s.get("motion").is_some_and(|x| exact_or_null(Some(x), &MOTION_KEYS))
                || !s.get("vram_headroom").is_some_and(|x| exact_or_null(Some(x), &VRAM_KEYS))
                || !s.get("warnings").is_some_and(serde_json::Value::is_array))
        {
            return false;
        }
    }
    if ver >= 3 {
        if !result.get("vram_headroom").is_some_and(|x| exact_or_null(Some(x), &VRAM_KEYS)) {
            return false;
        }
        let Some(ld) = result.get("light_deltas").and_then(serde_json::Value::as_array) else { return false };
        if ld.iter().any(|x| !exact_keys(x, &LIGHT_DELTA_KEYS)) {
            return false;
        }
    }
    true
}

/// Strict parse of an `.lbshare` file: unknown schema, a document with unknown
/// or missing keys for its version (a /1 document carrying /2 fields, a /2
/// document carrying R32 /3 fields, a /3 document carrying `session`, etc.), a
/// /4 session that is not [`ShareSession::valid`] (wrong types are refused by the
/// typed parse), or a document over 64 KB give `None`.
pub fn parse(text: &str) -> Option<ShareDoc> {
    if text.len() > 64 * 1024 {
        return None;
    }
    let text = text.trim_start_matches('\u{feff}');
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let schema = v.get("schema").and_then(serde_json::Value::as_str)?;
    let ver = schema_version(schema)?;
    if !shape_ok(&v, ver) {
        return None;
    }
    let doc: ShareDoc = serde_json::from_str(text).ok()?;
    if doc.session.as_ref().is_some_and(|s| !s.valid()) {
        return None;
    }
    Some(doc)
}
