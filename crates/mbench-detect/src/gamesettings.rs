// SPDX-License-Identifier: GPL-3.0-or-later
//! The game settings that change results (resolution, upscaler, frame generation,
//! ray tracing, quality preset), read from a runtime's own `settings.ini`. Read-only
//! and share-safe: only short token values of known keys leave this module. The
//! folder holding `data` comes from the runtime profile, never from a fixed name;
//! the game's id folder inside `data` is found by looking, not by a hard-coded id.

use crate::fsread::{is_plain_dir, is_plain_file, read_text};
use std::path::{Path, PathBuf};

/// (label, ini keys that mean it). The first key present wins.
const KEYS: &[(&str, &[&str])] = &[
    ("Resolution", &["resolution"]),
    ("Upscaler", &["upscaler_mode", "upscaler"]),
    ("Sharpness", &["sharpness"]),
    ("Frame generation", &["frame_generation", "frame_generator"]),
    ("Ray tracing", &["ray_tracing", "raytracing", "rt", "rt_mode"]),
    ("Quality preset", &["preset", "graphics_preset", "quality_preset", "quality"]),
    ("Frame cap", &["frame_rate"]),
    ("Reflex", &["reflex"]),
    ("V-sync", &["vsync"]),
    ("HDR", &["hdr"]),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameSettings {
    /// A `settings.ini` was found and read.
    pub found: bool,
    pub rows: Vec<Row>,
}

impl GameSettings {
    pub fn get(&self, label: &str) -> Option<&str> {
        self.rows.iter().find(|r| r.label == label).map(|r| r.value.as_str())
    }
}

/// `<data_root>\data\<any id>\settings.ini`: the first id folder (by name) that has one.
pub fn find_settings_ini(data_root: &Path) -> Option<PathBuf> {
    let data = data_root.join("data");
    if !is_plain_dir(&data) {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&data).ok()?.filter_map(Result::ok).map(|e| e.path()).filter(|p| is_plain_dir(p)).collect();
    dirs.sort();
    dirs.into_iter().map(|d| d.join("settings.ini")).find(|p| is_plain_file(p))
}

pub fn parse(text: &str) -> GameSettings {
    let entries = crate::ini::parse(text);
    let mut rows = Vec::new();
    for (label, keys) in KEYS {
        for k in *keys {
            // The last occurrence wins, like the game's own reader.
            let Some(e) = entries.iter().rev().find(|e| e.key.eq_ignore_ascii_case(k)) else { continue };
            let v = e.value.trim().trim_matches('"').to_ascii_lowercase();
            if (1..=24).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
                rows.push(Row { label, value: v });
                break;
            }
        }
    }
    GameSettings { found: true, rows }
}

pub fn read(data_root: &Path) -> GameSettings {
    let Some(p) = find_settings_ini(data_root) else { return GameSettings::default() };
    match read_text(&p) {
        Ok((_, Some(t))) => parse(&t),
        _ => GameSettings::default(),
    }
}

/// The raw `settings.ini` text (same lookup as [`read`]), when found and readable.
pub fn read_raw(data_root: &Path) -> Option<String> {
    let p = find_settings_ini(data_root)?;
    match read_text(&p) {
        Ok((_, Some(t))) => Some(t),
        _ => None,
    }
}

/// What a benchmark preset sets, as the ini spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub resolution: String,
    pub upscaler: String,
    pub frame_generation_on: bool,
}

/// "default" and "auto" mean the game picks the value itself: not a difference.
fn is_unset(v: &str) -> bool {
    matches!(v, "default" | "auto")
}

/// Settings that differ from `w`: (label, what the runtime has, what the preset wants). A setting the file
/// does not have is not a difference (it cannot be told).
pub fn differences(s: &GameSettings, w: &Wanted) -> Vec<(&'static str, String, String)> {
    let mut d = Vec::new();
    let mut chk = |label: &'static str, want: &str| {
        if let Some(have) = s.get(label).filter(|h| !h.eq_ignore_ascii_case(want) && !is_unset(h)) {
            d.push((label, have.to_string(), want.to_string()));
        }
    };
    chk("Resolution", &w.resolution);
    chk("Upscaler", &w.upscaler);
    if let Some(have) = s.get("Frame generation").filter(|h| !is_unset(h)) {
        let on = !matches!(have, "off" | "false" | "0" | "none");
        if on != w.frame_generation_on {
            d.push(("Frame generation", have.to_string(), if w.frame_generation_on { "2x" } else { "off" }.to_string()));
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    const INI: &str = "[Graphics]\nresolution=2560x1440\nupscaler_mode=Balanced ; fsr\nframe_generation=2x\nray_tracing=on\npreset=high\nlanguage=en\nsavepath=C:\\Users\\someone\\x\n";

    /// Padding never hides a later value (the last occurrence wins): after
    /// 20,000 filler lines, or after a 129-byte header, `on` is still read.
    #[test]
    fn padding_never_hides_the_last_value() {
        let w = Wanted { resolution: "2560x1440".into(), upscaler: "fsr".into(), frame_generation_on: false };
        let pads = (0..20_000).map(|i| format!("pad{i}=1\n")).collect::<String>();
        for mid in [pads, format!("[{}]\n", "h".repeat(129))] {
            let s = parse(&format!("[video]\nframe_generation=off\n{mid}frame_generation=on\n"));
            assert_eq!(s.get("Frame generation"), Some("on"));
            assert!(differences(&s, &w).iter().any(|d| d.0 == "Frame generation"), "{:?}", differences(&s, &w));
        }
    }

    #[test]
    fn known_keys_show_with_labels_and_paths_never_do() {
        let s = parse(INI);
        assert_eq!(s.get("Resolution"), Some("2560x1440"));
        assert_eq!(s.get("Upscaler"), Some("balanced"));
        assert_eq!(s.get("Frame generation"), Some("2x"));
        assert_eq!(s.get("Ray tracing"), Some("on"));
        assert_eq!(s.get("Quality preset"), Some("high"));
        assert!(!s.rows.iter().any(|r| r.value.contains('\\')));
    }

    #[test]
    fn odd_values_are_dropped() {
        let s = parse("resolution=C:\\x\\y\nupscaler_mode=\nhdr=on\n");
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.get("HDR"), Some("on"));
    }

    #[test]
    fn differences_against_a_preset() {
        let s = parse(INI);
        let same = Wanted { resolution: "2560x1440".into(), upscaler: "balanced".into(), frame_generation_on: true };
        assert!(differences(&s, &same).is_empty());
        let w = Wanted { resolution: "3840x2160".into(), upscaler: "balanced".into(), frame_generation_on: false };
        let d = differences(&s, &w);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0], ("Resolution", "2560x1440".to_string(), "3840x2160".to_string()));
        assert_eq!(d[1].0, "Frame generation");
        assert!(differences(&GameSettings::default(), &w).is_empty(), "nothing read, nothing claimed");
        assert!(differences(&parse("resolution=default\nupscaler_mode=auto\nframe_generation=default\n"), &w).is_empty(), "the game's own default is not a difference");
    }

    #[test]
    fn finds_the_id_folder_whatever_its_name_in_larpcity_and_vodka_layouts() {
        let t = tk::temp();
        // LarpCity-style package: data beside bin.
        tk::put(t.path(), r"pkg\data\ABCD1234\settings.ini", INI);
        assert!(read(&t.path().join("pkg")).found);
        // VODKA-style: the root is a different folder with a different id.
        tk::put(t.path(), r"vodka\data\ffee0011\settings.ini", "resolution=1920x1080\n");
        let v = read(&t.path().join("vodka"));
        assert_eq!(v.get("Resolution"), Some("1920x1080"));
        // A different PC: no data folder at all.
        assert_eq!(read(&t.path().join("elsewhere")), GameSettings::default());
        // A data folder without a settings file.
        tk::mkdir(t.path(), r"empty\data\x");
        assert!(!read(&t.path().join("empty")).found);
    }
}
