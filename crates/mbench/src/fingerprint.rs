// SPDX-License-Identifier: GPL-3.0-or-later
//! Phase 1 fingerprints for the card (read-only, test copy only):
//!
//! - [`exe_sha12`]: the first 12 hex of the sha256 of `<test root>\bin\larp.exe`.
//! - [`save_state`]: the save completion bucket and tutorial state of the
//!   newest valid play-save header (the shared reader in `mbench_score::save`
//!   is also used by the launcher's pre-run check).
//! - [`my_settings`]: the player's own in-game settings, read-only from the
//!   test copy's `data\7952987A\settings.ini` (the file the preset code writes in
//!   the fixed-preset mode). Only [`mbench_detect::ini::SETTINGS_KEYS`] with a
//!   short token value are kept; anything else (paths, odd text) is dropped.
//!   Empty when the file is missing or unreadable. Never writes.

use std::path::Path;

pub use mbench_score::save::tutorial_message;

/// The first 12 hex of the game exe's sha256, `None` when unreadable.
pub fn exe_sha12(test_root: &Path) -> Option<String> {
    let exe = *mbench_sweep::spawn::game_exe_names().first()?;
    let (hex, _) = mbench_detect::fsread::sha256_file(&test_root.join("bin").join(exe), None).ok()?;
    Some(hex.chars().take(12).collect())
}

/// S-GENERIC (G4): [`exe_sha12`] of the recorded engine exe `bin\<name>`
/// (a plain lower-case file name; anything else gives `None`).
pub fn exe_sha12_named(test_root: &Path, name: &str) -> Option<String> {
    if !mbench_runtime::compat::generic_exe_name_ok(name) {
        return None;
    }
    let (hex, _) = mbench_detect::fsread::sha256_file(&test_root.join("bin").join(name), None).ok()?;
    Some(hex.chars().take(12).collect())
}

/// The save completion bucket and tutorial state of the test copy's newest
/// valid save header (read-only; never the percentage, slot or time).
pub fn save_state(test_root: &Path) -> mbench_score::save::SaveState {
    mbench_score::save::state(test_root)
}

/// M2 "My settings": the player's own in-game settings, read-only from the test
/// copy's `data\7952987A\settings.ini`.
pub fn my_settings(test_root: &Path) -> std::collections::BTreeMap<String, String> {
    let p = test_root.join("data").join("7952987A").join("settings.ini");
    let Ok((_, Some(text))) = mbench_detect::fsread::read_text(&p) else { return Default::default() };
    my_settings_from_text(&text)
}

pub fn my_settings_from_text(text: &str) -> std::collections::BTreeMap<String, String> {
    let entries = mbench_detect::ini::parse(text);
    let mut out = std::collections::BTreeMap::new();
    for k in mbench_detect::ini::SETTINGS_KEYS {
        // The last occurrence wins, like the game's own reader.
        let Some(e) = entries.iter().rev().find(|e| e.key.eq_ignore_ascii_case(k)) else { continue };
        let v = e.value.trim().trim_matches('"').to_ascii_lowercase();
        if (1..=24).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
            out.insert((*k).to_string(), v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M2: only whitelisted keys with token values are kept; paths and unknown keys are dropped.
    #[test]
    fn my_settings_reads_whitelisted_tokens_only() {
        let m = my_settings_from_text("[video]\r\nresolution = 2560x1440\r\nupscaler_mode=Quality ; c\r\nframe_generation=off\r\nscreenshot_dir=C:\\Users\\Bob\r\nvsync=\"on\"\r\nlanguage=this is far too long to be a token ok\r\n");
        let got: Vec<(&str, &str)> = m.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(got, [("frame_generation", "off"), ("resolution", "2560x1440"), ("upscaler_mode", "quality"), ("vsync", "on")]);
        assert!(my_settings_from_text("").is_empty());
    }

    /// M2: the real reader is read-only and returns nothing for a missing file.
    #[test]
    fn my_settings_reads_the_file_without_changing_it() {
        let d = mbench_testkit::temp();
        assert!(my_settings(d.path()).is_empty());
        let f = mbench_testkit::put(d.path(), r"data\7952987A\settings.ini", "resolution=1920x1080\n");
        assert_eq!(my_settings(d.path()).get("resolution").map(String::as_str), Some("1920x1080"));
        assert_eq!(std::fs::read(f).unwrap(), b"resolution=1920x1080\n");
    }

    /// R31: the fingerprint module reads the same shared save state as the launcher.
    #[test]
    fn save_state_reads_the_shared_reader() {
        let d = mbench_testkit::temp();
        assert_eq!(save_state(d.path()), mbench_score::save::SaveState::default());
        assert_eq!(tutorial_message(save_state(d.path()).tutorial), mbench_score::save::tutorial_message(mbench_score::save::Tutorial::Unknown));
    }
}
