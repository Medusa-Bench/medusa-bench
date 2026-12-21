// SPDX-License-Identifier: GPL-3.0-or-later
//! Read one run folder (`vh/lbench-director.log`, `vh/ViceHook.log`,
//! `logs/play.log`, `summary.json`) into a [`RunInput`]. Capped plain-file reads.

use crate::{pm, record, window, RunInput, RunMeta};
use mbench_detect::fsread::read_capped;
use std::path::Path;

const CAP: u64 = 64 * 1024 * 1024;
/// R32 M3: cap of one still read (the launcher's downscaled PNG is ~3 MB).
const STILL_CAP: u64 = 32 * 1024 * 1024;

fn text(p: &Path) -> Result<String, String> {
    let b = read_capped(p, CAP).map_err(|e| format!("INPUT_{e:?}").to_uppercase())?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Keep only characters that cannot carry a path or a name.
fn clean(s: &str, max: usize) -> Option<String> {
    let t: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '.' | '_')).take(max).collect();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn frame_gen_output(play: &str) -> Option<String> {
    let k = "FrameGen.FGOutput: ";
    play.lines().find_map(|l| l.find(k).and_then(|i| clean(l[i + k.len()..].split_whitespace().next()?, 16)))
}

fn meta(dir: &Path, play: Option<&str>) -> RunMeta {
    let mut m = RunMeta { frame_gen_output: play.and_then(frame_gen_output), ..RunMeta::default() };
    if let Ok(t) = text(&dir.join("summary.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')) {
            let s = |p: &[&str]| p.iter().try_fold(&v, |a, k| a.get(*k)).and_then(|x| x.as_str()).and_then(|x| clean(x, 64));
            m.date = s(&["started"]);
            m.director_sha = s(&["director", "asi_sha256"]);
            m.plan_sha = s(&["director", "plan_sha256"]);
        }
    }
    m
}

/// The run log of `pack run` (mbench-logs `runlog::FILE`).
const RUN_LOG: &str = "lbench.log.jsonl";

/// A session part's launch folder (`session-part.json` `launch_folder`, a
/// `director-...` sibling that is a plain folder), where the run log is kept.
pub(crate) fn launch_dir_of_part(dir: &Path) -> Option<std::path::PathBuf> {
    let t = String::from_utf8(read_capped(&dir.join("session-part.json"), 4096).ok()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()?;
    let name = v.get("launch_folder")?.as_str()?;
    let ok = name.starts_with("director-") && name.len() <= 40 && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    let base = dir.parent()?.join(name);
    (ok && mbench_detect::fsread::is_plain_dir(&base)).then_some(base)
}

/// smallfix item 6: the run log has an `ADAPTER_MISMATCH` event (its own folder,
/// else a session part's launch folder). Each line is one JSON object.
fn adapter_mismatch(dir: &Path) -> bool {
    let read = |d: &Path| read_capped(&d.join(RUN_LOG), 16 * 1024 * 1024).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    let Some(text) = read(dir).or_else(|| launch_dir_of_part(dir).and_then(|d| read(&d))) else { return false };
    text.lines().filter(|l| l.contains("ADAPTER_MISMATCH")).any(|l| serde_json::from_str::<serde_json::Value>(l).ok().is_some_and(|v| v.get("code").and_then(|c| c.as_str()) == Some("ADAPTER_MISMATCH")))
}

/// R32 M3: `scene-<n>.png` files in a run folder (plain files, scene numbers under 64), sorted.
fn still_files(dir: &Path) -> Vec<(u32, std::path::PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(u32, std::path::PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n: u32 = name.strip_prefix("scene-")?.strip_suffix(".png")?.parse().ok()?;
            (n < 64).then(|| (n, e.path()))
        })
        .collect();
    v.sort();
    v
}

/// Epoch ms inside a run folder id `<name>-<epoch ms>` (the launch time `pack run` chose).
fn id_anchor_ms(label: &str) -> Option<i64> {
    let d = label.rsplit_once('-')?.1;
    if d.len() < 12 || !d.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    d.parse().ok()
}

/// S-GENERIC v2: the engine family whose names the run's logs carry (meter,
/// pipeline, crash and banner lines): the record's own `engine_family` (shape,
/// not `larp` and an inferred launch are checked on parse; the deny list here),
/// else the default family. Never a wildcard: one stem, matched exactly.
pub fn family_of(rec: Option<&record::PackRunRecord>) -> String {
    rec.and_then(|r| r.engine_family.as_deref()).filter(|f| record::family_ok(f) && mbench_detect::compat::engine_stem_ok(f)).unwrap_or(window::DEFAULT_FAMILY).to_string()
}

/// Time zone precedence: `tz_min` (the explicit option) > the offset the run
/// recorded > inference anchored on the recorded launch time (or the folder id).
pub fn load_run(dir: &Path, tz_min: Option<i32>) -> RunInput {
    let label = dir.file_name().and_then(|n| n.to_str()).and_then(|n| clean(n, 64)).unwrap_or_else(|| "run".into());
    let play = text(&dir.join("logs").join("play.log"));
    let mut m = meta(dir, play.as_ref().ok().map(String::as_str));
    let rec_path = dir.join(record::FILE);
    let rec = text(&rec_path).ok().and_then(|t| record::PackRunRecord::parse(&t));
    // scorefix item 1: a record that exists but cannot be read or parsed is not an old run.
    m.record_unreadable = rec.is_none() && std::fs::symlink_metadata(&rec_path).is_ok();
    let family = family_of(rec.as_ref());
    if let Some(r) = &rec {
        m.pack_id = Some(r.pack_id.clone());
        m.pack_sha256 = Some(r.pack_sha256.clone());
        m.preset = r.preset.clone();
        m.game_exe_sha12 = r.game_exe_sha12.clone();
        m.save_bucket = r.save_bucket.clone();
        m.stress_positions = r.stress_positions.clone();
        m.route_sha256 = r.route_sha256.clone();
        m.unscored_positions = r.unscored_positions.clone();
        m.console = r.console.clone();
        m.resolution = r.resolution.clone();
        m.personal = r.personal == Some(true);
        m.my_settings = r.my_settings.clone();
        m.overlay = r.overlay;
        m.quick = r.quick == Some(true);
        m.game_crashed = r.game_crashed.clone();
        m.crash_before_start = r.crash_before_start.clone();
        m.scene_meta = r.scenes.clone();
        m.render_config = r.render_config.clone();
        m.optiscaler_fps = r.optiscaler_fps;
        m.recorded_runtime = r.trust_tier.as_deref() == Some("recorded");
        m.launch_inferred = r.launch_facts.as_deref() == Some("inferred");
        m.engine_family = r.engine_family.clone();
        // One exe-name field; a record of the generic branch's test runs has only `game_exe_name`.
        m.engine_exe = r.engine_exe_name().map(str::to_ascii_lowercase);
    }
    m.adapter_mismatch = adapter_mismatch(dir);
    // HUD card: older records have no counter field; the game log still tells.
    if m.optiscaler_fps.is_none() {
        m.optiscaler_fps = play.as_ref().ok().and_then(|t| crate::forkoverlay::from_log(t));
    }
    m.pipelines = play.as_ref().ok().and_then(|t| window::parse_pipelines_for(t, &family));
    // R24 C1: the banner is the source of truth; the record adds what only the launcher knows.
    // P1-P3: the banner prefix is the selected profile's (record runtime family = profile id).
    // S-GENERIC v2: a renamed family's banner line is `<stem>          build ...`.
    let banner = if family != window::DEFAULT_FAMILY {
        family.clone()
    } else {
        rec.as_ref().and_then(|r| r.build.as_ref()).and_then(|b| b.runtime_family.as_deref()).map(mbench_detect::compat::launch_banner).unwrap_or_else(|| window::DEFAULT_FAMILY.to_string())
    };
    let mut b = play.as_ref().ok().map(|t| crate::build::BuildId::from_play_log_with(t, &banner)).unwrap_or_default();
    if let Some(rb) = rec.as_ref().and_then(|r| r.build.as_ref()) {
        b.backend = b.backend.or_else(|| rb.backend.clone());
        b.launcher = b.launcher.or_else(|| rb.launcher.clone());
        b.runtime_family = b.runtime_family.or_else(|| rb.runtime_family.clone());
        b.runtime_version = b.runtime_version.or_else(|| rb.runtime_version.clone());
        b.gpu_line = b.gpu_line.or_else(|| rb.gpu_line.clone());
        // G2: the copy runtime fields come only from the record.
        (b.copy_runtime_name, b.copy_runtime_version, b.copy_runtime_tested) = (rb.copy_runtime_name.clone(), rb.copy_runtime_version.clone(), rb.copy_runtime_tested);
    }
    // 0.1.5: a field the banner lacks (VODKA's play.log has none) comes from the tool's own
    // reading of this PC at run time, kept in the record with the same filters.
    let detected = rec.as_ref().and_then(|r| r.hardware.clone()).unwrap_or_default();
    m.hardware = Some(play.as_ref().ok().map(|t| crate::hw::Hardware::from_play_log_with(t, &banner)).unwrap_or_default().or_fill(&detected)).filter(|h| !h.is_empty());
    m.build = (!b.is_empty()).then_some(b);
    m.pm_windows = text(&dir.join(pm::FILE)).ok().and_then(|t| pm::parse(&t)).unwrap_or_default();
    m.pdh = text(&dir.join(crate::pdh::FILE)).ok().and_then(|t| crate::pdh::parse(&t));
    m.display = text(&dir.join(crate::display::FILE)).ok().and_then(|t| crate::display::DisplayRecord::parse(&t));
    m.crash = play.as_ref().ok().and_then(|t| crate::crash::classify_for(t, &family));
    // R32 M3/M8: mid-window stills (`scene-<n>.png`), luma stats and FG tag.
    // cardfix item 1: the same state as the card's `Frame generation:` line.
    let fg = m.still_frame_gen_on();
    for (scene, p) in still_files(dir) {
        if let Ok(b) = read_capped(&p, STILL_CAP) {
            if let Some(mut st) = crate::still::stats_from_png(&b) {
                st.frame_gen_on = fg;
                m.stills.insert(scene, st);
            }
        }
    }
    let tz_min = tz_min.or(rec.as_ref().and_then(|r| r.tz_offset_min));
    let anchor = rec.as_ref().map(|r| r.launch_utc_ms as i64).or_else(|| id_anchor_ms(&label));
    let result = (|| {
        let d = text(&dir.join("vh").join("lbench-director.log"))?;
        let v = text(&dir.join("vh").join("ViceHook.log"))?;
        window::analyze_for(&d, &v, play.as_ref().map_err(|e| e.clone())?, tz_min, anchor, &family).map_err(String::from)
    })();
    RunInput { label, result, meta: m }
}
