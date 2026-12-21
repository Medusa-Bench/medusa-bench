// SPDX-License-Identifier: GPL-3.0-or-later
//! `pack-run.json`: what `mbench pack run` records about a launch next to the
//! run's `summary.json` (pack id + content hash, and the absolute launch time
//! with the local UTC offset at that moment), so `score` never guesses a time
//! zone and shows which pack was run. Strings only; no paths, no names.

use crate::metrics::{CrowdBand, MotionMeta};
pub use crate::render::RenderConfig;
use serde::{Deserialize, Serialize};

pub const FILE: &str = "pack-run.json";
pub const SCHEMA: &str = "mbench-pack-run/2";
/// v1 records (no `build`) still parse.
pub const SCHEMA_V1: &str = "mbench-pack-run/1";

/// R32 M4/M5/M6: per-scene metadata emitted by `pack run` from the compiled
/// pack: its pinned clock, expected crowd band, anchor+path pair hash (no
/// names or coordinates) and camera motion coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneMeta {
    pub scene: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_min: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub population: Option<CrowdBand>,
    /// First 12 hex of SHA-256(anchor + 0 + path), lowercase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionMeta>,
}

fn motion_ok(m: &MotionMeta) -> bool {
    let nonneg = |v: f64| v.is_finite() && v >= 0.0;
    nonneg(m.yaw_span_deg)
        && m.yaw_span_deg <= 3600.0
        && nonneg(m.angular_rate_mean_deg_s)
        && nonneg(m.angular_rate_max_deg_s)
        && m.angular_rate_max_deg_s <= 3600.0
        && nonneg(m.translation_mean_mps)
        && nonneg(m.translation_max_mps)
        && m.translation_max_mps <= 1000.0
        && m.fov_min_deg.is_finite()
        && m.fov_max_deg.is_finite()
        && (1.0..=179.0).contains(&m.fov_min_deg)
        && (1.0..=179.0).contains(&m.fov_max_deg)
        && m.fov_min_deg <= m.fov_max_deg
        && nonneg(m.path_s)
        && m.path_s <= 3600.0
        && (1..=3600).contains(&m.window_s)
}

fn scene_meta_ok(s: &SceneMeta) -> bool {
    s.scene < 64
        && s.time_min.is_none_or(|t| t < 24 * 60)
        && s.pair.as_ref().is_none_or(|p| p.len() == 12 && p.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
        && s.motion.as_ref().is_none_or(motion_ok)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackRunRecord {
    pub schema: String,
    pub pack_id: String,
    /// Content hash of the compiled pack (hex, 64 chars): same pack, same hash.
    pub pack_sha256: String,
    /// UTC epoch ms when `pack run` chose the run (before the game starts).
    pub launch_utc_ms: u64,
    /// Local minus UTC in minutes at launch (DST included), when the OS gave it.
    pub tz_offset_min: Option<i32>,
    /// Phase 1: the pack's preset id, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Phase 1: the first 12 hex of the test copy's `bin\larp.exe` sha256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_exe_sha12: Option<String>,
    /// Phase 1: the save completion bucket (`<30`, `30-70`, `70-100`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_bucket: Option<String>,
    /// R20 S1 (SECST-12): positions of stress scenes (never in the main score).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stress_positions: Vec<u32>,
    /// R20 S1: the stress scenes' canonical route hashes (hex), in position order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub route_sha256: Vec<String>,
    /// v0.2: positions of unscored scenes (the "does it render" check); never in the score.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unscored_positions: Vec<u32>,
    /// v0.2: the console profile the game was started with (`series-s` or `series-x`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<String>,
    /// v0.2: the requested resolution (`2560x1440`), from the run profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// SECST-9: the test copy's saves folder and settings.ini were restored
    /// byte for byte after the run and re-verified (`false`: the snapshot
    /// stays for `mbench recover`). Absent in records written before D1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saves_restored: Option<bool>,
    /// L2: the run was ended on request after a scene (a graceful stop): a partial run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_early: Option<bool>,
    /// R24 C1 (record v2): the runtime/title build the launcher knew at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<crate::build::BuildId>,
    /// M2: a "My settings" run: the preset apply was skipped and the player's
    /// own in-game settings were measured. Personal, never comparable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal: Option<bool>,
    /// M2: the player's own settings as detected (read-only) from the test
    /// copy's settings file before the launch: whitelisted keys, token values.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub my_settings: std::collections::BTreeMap<String, String>,
    /// A-22: whether the progress overlay was shown over the game at launch (`--overlay`);
    /// absent when the caller did not say (a direct CLI run). Part of the comparability key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<bool>,
    /// Quick mode (`--quick`): a shortened run (fewer scenes, shorter windows). Part of the comparability
    /// key, so quick runs compare only with other quick runs; absent for a full run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<bool>,
    /// A-3 (`GAME_CRASHED`): the exception code word of a game crash entry that fell inside the
    /// run window (`0xc0000005` or `unknown`); absent when none did. No paths, no modules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_crashed: Option<String>,
    /// R32 M4/M5/M6: per-scene metadata of the compiled pack, one entry per scene.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<SceneMeta>,
    /// HUD round 1: render config observed at run end (settings.ini + play.log fragments).
    /// Absent in records written before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_config: Option<RenderConfig>,
    /// HUD card: OptiScaler's own FPS counter was on (`true`) or off during the run, from the
    /// game log (ini fallback). Absent when unknown or in records written before this field.
    /// Warn only: never in the score, validity or the comparability key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optiscaler_fps: Option<bool>,
    /// S-TESTER (R4): `recorded` when the copy ran under its own consented
    /// record (an untested runtime), `pinned` for the compiled capture; from
    /// the arm gate's output only. Absent for runner-only runs and older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_tier: Option<String>,
    /// S-GENERIC (G7): `inferred` when the launch settings came from a
    /// generic (v2) record, `profiled` otherwise; from the gate output only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_facts: Option<String>,
    /// S-GENERIC v2: the engine family stem of an inferred run whose family is not
    /// `larp` ([`family_ok`]); absent for `larp` and in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_family: Option<String>,
    /// smallfix item 6 + S-GENERIC: the file name of the program the game ran as (`larp.exe`,
    /// the engine exe of a launcher runtime, or the recorded engine exe of a generic copy such
    /// as `vespera.exe`). A plain allow-listed file name ([`exe_name_ok`], folded to lower case),
    /// never a path; checked on write and on read. Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_exe: Option<String>,
    /// Read only: the earlier name of [`Self::engine_exe`] (`game_exe_name`), written only by
    /// test runs of the generic branch before the merge; [`Self::engine_exe_name`] falls back to
    /// it. Never written.
    #[serde(default, rename = "game_exe_name", skip_serializing)]
    pub legacy_game_exe_name: Option<String>,
    /// `GAME_CRASHED_BEFORE_START`: the game died before the scene armed, inside a graphics
    /// driver, with no plugin frame on the crash stack. Absent otherwise (and in older records).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_before_start: Option<CrashBeforeStart>,
    /// smallfix item 13 (additive, schema unchanged): the run's final codes in order of
    /// detection, exactly as the `codes:` line prints them, so tools need not parse text.
    /// Codes only (`[A-Z0-9_]`, at most 64). Absent when the run had none and in older
    /// records. A session part carries the codes of its whole launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// 0.1.5: this PC as the tool read it at run time (CPU model and threads, RAM bucket,
    /// Windows build), with the banner's filters ([`crate::hw::Hardware::from_detected`]).
    /// The loader fills a field the play.log banner lacks from it (VODKA writes no banner).
    /// Absent in older records; a field that does not pass the filters is dropped on read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<crate::hw::Hardware>,
}

/// The facts of a `GAME_CRASHED_BEFORE_START` run: a crash-module class and the exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashBeforeStart {
    /// Always [`crate::crashlog::CLASS_GRAPHICS_DRIVER`].
    pub class: String,
    /// The game's exit code as the launch tool recorded it, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
}

impl CrashBeforeStart {
    pub fn valid(&self) -> bool {
        self.class == crate::crashlog::CLASS_GRAPHICS_DRIVER && self.exit_code.is_none_or(|c| i64::from(i32::MIN) <= c && c <= i64::from(u32::MAX))
    }

    /// The card's headline sentence (no path, no module name).
    pub fn headline(&self) -> String {
        let exit = self.exit_code.map_or_else(|| "exit code not recorded".to_string(), |c| format!("exit code {c}"));
        format!("{}: {} (crash in the {}, {exit})", crate::crashlog::GAME_CRASHED_BEFORE_START, crate::crashlog::BEFORE_START_TEXT, self.class)
    }
}

/// A plain engine file name (`vespera.exe`): 5 to 48 characters, lower-case letters, digits,
/// `.`, `_` and `-`, ending `.exe`; nothing that could be a path.
pub fn exe_name_ok(n: &str) -> bool {
    (5..=48).contains(&n.len()) && n.ends_with(".exe") && !n.starts_with('.') && n.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
}

/// S-GENERIC v2 (R1 shape): an engine family stem, `^[a-z][a-z0-9]{3,15}$`, never `larp` in a record.
pub fn family_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (4..=16).contains(&b.len()) && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) && s != "larp"
}

/// smallfix item 13: one run code (`A-Z`, `0-9`, `_`, 1 to 40 characters).
pub fn code_ok(c: &str) -> bool {
    (1..=40).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// M2: the id shown as the preset of a personal run (card text, share file, share card).
pub const PERSONAL_PRESET: &str = "my-settings";

impl PackRunRecord {
    /// S-TESTER (R4): the gate's trust tier (closed: `pinned` or `recorded`).
    pub fn with_trust_tier(mut self, tier: Option<&str>) -> PackRunRecord {
        self.trust_tier = tier.filter(|t| matches!(*t, "pinned" | "recorded")).map(String::from);
        self
    }

    /// S-GENERIC v2: the engine family, kept only when it is not `larp` and has the stem shape.
    pub fn with_engine_family(mut self, stem: Option<&str>) -> PackRunRecord {
        self.engine_family = stem.filter(|s| *s != "larp" && family_ok(s)).map(String::from);
        self
    }

    pub fn with_launch_facts(mut self, f: Option<&str>) -> PackRunRecord {
        self.launch_facts = f.filter(|t| matches!(*t, "profiled" | "inferred")).map(String::from);
        self
    }

    /// `GAME_CRASHED_BEFORE_START` facts (dropped unless valid).
    pub fn with_crash_before_start(mut self, c: Option<CrashBeforeStart>) -> PackRunRecord {
        self.crash_before_start = c.filter(CrashBeforeStart::valid);
        self
    }

    pub fn new(pack_id: &str, pack_sha256: &str, launch_utc_ms: u64, tz_offset_min: Option<i32>) -> PackRunRecord {
        PackRunRecord { schema: SCHEMA.into(), pack_id: pack_id.into(), pack_sha256: pack_sha256.into(), launch_utc_ms, tz_offset_min, preset: None, game_exe_sha12: None, save_bucket: None, stress_positions: Vec::new(), route_sha256: Vec::new(), unscored_positions: Vec::new(), console: None, resolution: None, saves_restored: None, stopped_early: None, build: None, personal: None, my_settings: std::collections::BTreeMap::new(), overlay: None, quick: None, game_crashed: None, scenes: Vec::new(), render_config: None, optiscaler_fps: None, trust_tier: None, launch_facts: None, engine_family: None, engine_exe: None, legacy_game_exe_name: None, crash_before_start: None, codes: Vec::new(), hardware: None }
    }

    /// 0.1.5: the tool's own reading of this PC at run time (an empty summary writes nothing).
    pub fn with_hardware(mut self, h: crate::hw::Hardware) -> PackRunRecord {
        self.hardware = h.sanitized();
        self
    }

    /// smallfix item 6: the program the game ran as, folded to lower case and kept only when
    /// [`exe_name_ok`] (a plain file name; a path or an odd name is dropped).
    pub fn with_engine_exe(mut self, name: Option<&str>) -> PackRunRecord {
        self.engine_exe = name.map(str::to_ascii_lowercase).filter(|n| exe_name_ok(n));
        self
    }

    /// The program the game ran as: [`Self::engine_exe`], else the earlier `game_exe_name`.
    pub fn engine_exe_name(&self) -> Option<&str> {
        self.engine_exe.as_deref().or(self.legacy_game_exe_name.as_deref())
    }

    /// smallfix item 13: the run's final codes (deduplicated, in order; odd entries are dropped).
    pub fn with_codes(mut self, codes: &[&str]) -> PackRunRecord {
        self.codes.clear();
        for c in codes.iter().filter(|c| code_ok(c)) {
            if !self.codes.iter().any(|x| x == c) && self.codes.len() < 64 {
                self.codes.push((*c).to_string());
            }
        }
        self
    }

    /// HUD round 1: the render config observed at run end.
    pub fn with_render_config(mut self, rc: RenderConfig) -> PackRunRecord {
        self.render_config = Some(rc);
        self
    }

    /// HUD card: whether OptiScaler's FPS counter was on (`None` = unknown, nothing written).
    pub fn with_optiscaler_fps(mut self, on: Option<bool>) -> PackRunRecord {
        self.optiscaler_fps = on;
        self
    }

    /// Phase 1: the fingerprint fields.
    pub fn with_fingerprint(mut self, preset: Option<&str>, game_exe_sha12: Option<&str>, save_bucket: Option<&str>) -> PackRunRecord {
        self.preset = preset.map(Into::into);
        self.game_exe_sha12 = game_exe_sha12.map(Into::into);
        self.save_bucket = save_bucket.map(Into::into);
        self
    }

    /// R20 S1: the stress positions and their route hashes.
    pub fn with_stress(mut self, stress_positions: Vec<u32>, route_sha256: Vec<String>) -> PackRunRecord {
        self.stress_positions = stress_positions;
        self.route_sha256 = route_sha256;
        self
    }

    /// v0.2: the unscored positions and the run profile (console, requested resolution).
    pub fn with_profile(mut self, unscored_positions: Vec<u32>, console: &str, resolution: &str) -> PackRunRecord {
        self.unscored_positions = unscored_positions;
        self.console = Some(console.into());
        self.resolution = Some(resolution.into());
        self
    }

    /// SECST-9: whether the saves and settings.ini were restored and re-verified.
    pub fn with_stopped_early(mut self, stopped: bool) -> PackRunRecord {
        self.stopped_early = stopped.then_some(true);
        self
    }

    pub fn with_saves_restored(mut self, restored: bool) -> PackRunRecord {
        self.saves_restored = Some(restored);
        self
    }

    /// M2: mark the run personal ("My settings") with the detected settings.
    pub fn with_my_settings(mut self, settings: std::collections::BTreeMap<String, String>) -> PackRunRecord {
        self.personal = Some(true);
        self.my_settings = settings;
        self
    }

    /// R24 C1: what the launcher knows of the build (backend, launcher name).
    pub fn with_build(mut self, build: crate::build::BuildId) -> PackRunRecord {
        self.build = (!build.is_empty()).then_some(build);
        self
    }

    /// A-22: whether the progress overlay was shown during the run.
    pub fn with_overlay(mut self, overlay: Option<bool>) -> PackRunRecord {
        self.overlay = overlay;
        self
    }

    /// Quick mode: mark the run as a shortened one (nothing is written for a full run).
    pub fn with_quick(mut self, quick: bool) -> PackRunRecord {
        self.quick = quick.then_some(true);
        self
    }

    /// A-3: a crash entry of the game fell inside the run window.
    pub fn with_game_crash(mut self, code: Option<String>) -> PackRunRecord {
        self.game_crashed = code;
        self
    }

    /// R32 M4/M5/M6: the compiled pack's per-scene metadata.
    pub fn with_scene_meta(mut self, scenes: Vec<SceneMeta>) -> PackRunRecord {
        self.scenes = scenes;
        self
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialize") + "\n"
    }

    /// Strict parse: wrong schema, odd characters or an implausible offset give `None`.
    pub fn parse(text: &str) -> Option<PackRunRecord> {
        let mut r: PackRunRecord = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        r.build = r.build.take().map(crate::build::BuildId::sanitized);
        r.hardware = r.hardware.take().and_then(crate::hw::Hardware::sanitized);
        let id_ok = (1..=32).contains(&r.pack_id.len()) && r.pack_id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
        let sha_ok = r.pack_sha256.len() == 64 && r.pack_sha256.bytes().all(|c| c.is_ascii_hexdigit());
        let tz_ok = r.tz_offset_min.is_none_or(|t| (-14 * 60..=14 * 60).contains(&t));
        let preset_ok = r.preset.as_ref().is_none_or(|p| (1..=32).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'));
        let exe_ok = r.game_exe_sha12.as_ref().is_none_or(|h| h.len() == 12 && h.bytes().all(|c| c.is_ascii_hexdigit()));
        let bucket_ok = r.save_bucket.as_ref().is_none_or(|b| ["<30", "30-70", "70-100"].contains(&b.as_str()));
        let stress_ok = r.stress_positions.len() <= 64 && r.stress_positions.iter().all(|&p| p < 64);
        let routes_ok = r.route_sha256.len() <= 64 && r.route_sha256.iter().all(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        let unscored_ok = r.unscored_positions.len() <= 64 && r.unscored_positions.iter().all(|&p| p < 64);
        let console_ok = r.console.as_ref().is_none_or(|c| ["series-s", "series-x"].contains(&c.as_str()));
        let res_ok = r.resolution.as_ref().is_none_or(|s| s.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|n| (3..=5).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit()))));
        let settings_ok = r.my_settings.len() <= 16 && r.my_settings.iter().all(|(k, v)| (1..=32).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_lowercase() || c == b'_') && (1..=24).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)));
        let crash_ok = r.game_crashed.as_ref().is_none_or(|c| c == "unknown" || (c.len() <= 12 && c.len() > 2 && c.starts_with("0x") && c[2..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))));
        let scenes_ok = r.scenes.len() <= 64 && r.scenes.iter().all(scene_meta_ok) && {
            let mut v: Vec<u32> = r.scenes.iter().map(|s| s.scene).collect();
            v.sort_unstable();
            v.windows(2).all(|p| p[0] != p[1])
        };
        // A personal run carries no preset (it was never applied); a fixed-preset run carries no settings.
        let personal_ok = if r.personal == Some(true) { r.preset.is_none() } else { r.personal.is_none() && r.my_settings.is_empty() };
        let render_ok = r.render_config.as_ref().is_none_or(RenderConfig::valid);
        // Both exe-name fields: the allow-list (case folded, as written) or the record is refused.
        let exe_name_ok = [&r.engine_exe, &r.legacy_game_exe_name].iter().all(|n| n.as_deref().is_none_or(|n| exe_name_ok(&n.to_ascii_lowercase())));
        let before_ok = r.crash_before_start.as_ref().is_none_or(CrashBeforeStart::valid);
        let family_ok = r.engine_family.as_deref().is_none_or(family_ok) && (r.engine_family.is_none() || r.launch_facts.as_deref() == Some("inferred"));
        let extra_ok = r.codes.len() <= 64 && r.codes.iter().all(|c| code_ok(c));
        ((crate::schema_is(&r.schema, SCHEMA) || (crate::schema_is(&r.schema, SCHEMA_V1) && r.build.is_none())) && extra_ok && unscored_ok && console_ok && res_ok && id_ok && sha_ok && tz_ok && preset_ok && exe_ok && bucket_ok && stress_ok && routes_ok && settings_ok && personal_ok && crash_ok && scenes_ok && render_ok && exe_name_ok && before_ok && family_ok).then_some(r)
    }
}
