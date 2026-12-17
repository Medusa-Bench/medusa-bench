// SPDX-License-Identifier: GPL-3.0-or-later
//! Launcher preferences remembered between starts, in a small text file in the
//! tool's state folder (`ui-prefs.txt`: `hud=off|strip|advanced|full`). Same
//! storage pattern as `winstate` (the window place): plain text, a missing or
//! odd file falls back to the defaults. Only `out::put_state_file` writes it.
//!
//! Older launchers wrote `advanced_overlay=0|1`; such a file is read as the
//! HUD level Advanced (1) or Strip (0). Unknown keys are skipped, so an old or
//! newer file never fails to load.

use crate::overlay::HudLevel;
use std::path::Path;

/// State file name beside `ui-window.txt` and `default-runtime.txt`.
pub const FILE: &str = "ui-prefs.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Prefs {
    /// The HUD level over the game (Strip by default).
    pub hud: HudLevel,
}

/// Text form: one `key=value` line.
pub fn render(p: &Prefs) -> String {
    format!("hud={}\n", p.hud.word())
}

/// Parse the file text: `hud=` wins; else the old `advanced_overlay=0|1`
/// migrates; lines that are not `key=value`, unknown keys and odd values are
/// skipped. `None` when nothing usable is there (defaults apply).
pub fn parse(text: &str) -> Option<Prefs> {
    let (mut hud, mut old) = (None, None);
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match (k.trim(), v.trim()) {
            ("hud", v) => hud = hud.or(HudLevel::from_word(v)),
            ("advanced_overlay", "1") => old = old.or(Some(HudLevel::Advanced)),
            ("advanced_overlay", "0") => old = old.or(Some(HudLevel::Strip)),
            _ => {}
        }
    }
    hud.or(old).map(|hud| Prefs { hud })
}

/// Read the preferences from an explicit state folder (`dir`); missing or odd
/// files give the defaults (standard overlay).
pub fn load_from(dir: &Path) -> Prefs {
    let Ok(bytes) = mbench_detect::fsread::read_capped(&dir.join(FILE), 1024) else { return Prefs::default() };
    let Ok(text) = std::str::from_utf8(&bytes) else { return Prefs::default() };
    parse(text).unwrap_or_default()
}

/// Write the preferences to `dir` (best effort: a failure only means the next
/// start uses the defaults).
pub fn save_to(dir: &Path, p: &Prefs) {
    let _ = mbench_detect::out::put_state_file(dir, FILE, render(p).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_and_skips_junk() {
        for hud in HudLevel::ALL {
            let p = Prefs { hud };
            assert_eq!(parse(&render(&p)), Some(p));
        }
        assert_eq!(parse(""), None);
        assert_eq!(parse("hud=loud\n"), None);
        assert_eq!(parse("other=1\njunk\n"), None);
        assert_eq!(parse("junk\nhud=full\nother=1\n"), Some(Prefs { hud: HudLevel::Full }));
        assert_eq!(parse("hud=off\nhud=full\n"), Some(Prefs { hud: HudLevel::Off }), "the first good value stays");
    }

    #[test]
    fn the_old_advanced_overlay_file_migrates() {
        assert_eq!(parse("advanced_overlay=1\n"), Some(Prefs { hud: HudLevel::Advanced }));
        assert_eq!(parse("advanced_overlay=0\n"), Some(Prefs { hud: HudLevel::Strip }));
        assert_eq!(parse("advanced_overlay=yes\n"), None, "an odd old value gives the default (Strip)");
        assert_eq!(parse("advanced_overlay=1\nhud=off\n"), Some(Prefs { hud: HudLevel::Off }), "the new key wins");
    }

    #[test]
    fn missing_or_odd_file_defaults_to_strip_and_save_load_round_trips() {
        let t = mbench_testkit::temp();
        assert_eq!(load_from(t.path()).hud, HudLevel::Strip);
        let dir = t.path().join("state");
        save_to(&dir, &Prefs { hud: HudLevel::Full });
        assert_eq!(load_from(&dir), Prefs { hud: HudLevel::Full });
        save_to(&dir, &Prefs { hud: HudLevel::Off });
        assert_eq!(load_from(&dir), Prefs { hud: HudLevel::Off });
        // An old launcher's file loads as Advanced; a damaged one as the default.
        mbench_testkit::put(t.path(), "state/ui-prefs.txt", "advanced_overlay=1\n");
        assert_eq!(load_from(&dir).hud, HudLevel::Advanced);
        mbench_testkit::put(t.path(), "state/ui-prefs.txt", "\u{0}\u{1}garbage");
        assert_eq!(load_from(&dir), Prefs::default());
    }
}
