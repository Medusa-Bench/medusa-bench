// SPDX-License-Identifier: GPL-3.0-or-later
//! Was OptiScaler's own FPS counter on during a run? An in-game counter costs
//! a little performance and shows up in captures, so a run records it and the
//! results warn. Warn only: it never changes the score, validity or the
//! comparability key.
//!
//! Source of truth: OptiScaler writes the settings it loaded into the game log
//! at start (`Config parameters:` then `Menu.ShowFps: true`). It lists only the
//! keys that are set; a key left on `auto` is absent and means the documented
//! default (off). Fallback: the `[Menu] ShowFps` value of `OptiScaler.ini`.
//!
//! What this cannot see: the counter toggled with its hotkey during the run,
//! and the runtime's own overlay (it logs nothing).

/// The settings block header OptiScaler logs before its loaded values.
const CONFIG_BLOCK: &str = "] Config parameters:";
const SHOW_FPS: &str = "] Menu.ShowFps: ";

fn word(v: &str) -> Option<bool> {
    let v = v.trim();
    if v == "1" || v.eq_ignore_ascii_case("true") {
        Some(true)
    } else if v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("auto") {
        Some(false)
    } else {
        None
    }
}

/// From the game log: `Some(true)`/`Some(false)` from the last `Menu.ShowFps`
/// line; `Some(false)` when OptiScaler logged its settings without that key
/// (left on `auto`, default off); `None` when OptiScaler logged no settings.
pub fn from_log(play_log: &str) -> Option<bool> {
    let mut block = false;
    let mut value: Option<bool> = None;
    for line in play_log.lines() {
        if line.contains(CONFIG_BLOCK) {
            block = true;
        } else if let Some(i) = line.find(SHOW_FPS) {
            value = word(&line[i + SHOW_FPS.len()..]).or(value);
        }
    }
    value.or(block.then_some(false))
}

/// From `OptiScaler.ini`: the `[Menu] ShowFps` value (`auto` and a missing key
/// are the default, off); `None` when the value is not a known word.
///
/// One pass with constant extra memory (no parsed map: a crafted file with a
/// huge section header and many keys must not cost header length times key
/// count). Same line rules as `mbench_detect::ini::parse`: trimmed lines,
/// `;`/`#` comment lines, `[section]` headers (case-insensitive), `key = value`
/// with a trailing ` ; comment` stripped; the last `ShowFps` in `[Menu]` wins.
pub fn from_ini(ini: &str) -> Option<bool> {
    let mut in_menu = false;
    let mut value = "auto";
    for line in ini.strip_prefix('\u{feff}').unwrap_or(ini).lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') {
            if let Some(end) = t.find(']') {
                in_menu = t[1..end].trim().eq_ignore_ascii_case("Menu");
            }
            continue;
        }
        if !in_menu {
            continue;
        }
        let Some(eq) = t.find('=') else { continue };
        if !t[..eq].trim().eq_ignore_ascii_case("ShowFps") {
            continue;
        }
        let v = t[eq + 1..].trim();
        value = v.find(" ;").map_or(v, |c| v[..c].trim());
    }
    word(value)
}

/// The log wins; the ini is the fallback. `None` = unknown.
pub fn detect(play_log: Option<&str>, ini: Option<&str>) -> Option<bool> {
    play_log.and_then(from_log).or_else(|| ini.and_then(from_ini))
}

/// The calm warning shown with a run that had the counter on.
pub const WARNING: &str = "OptiScaler's FPS counter was on during this run. It costs a little performance and appears in captures. Turn it off in OptiScaler's menu for cleaner results.";

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "[2026-12-15 10:28:05.298] [warning] OptiScaler v0.9.5-final (90d9568) loaded\n[2026-12-15 10:28:05.299] [info] Config parameters:\n[2026-12-15 10:28:05.299] [info] FrameGen.FGOutput: xefg\n";

    #[test]
    fn log_on_off_and_absent() {
        let on = format!("{HEAD}[2026-12-15 10:28:05.299] [info] Menu.ShowFps: true\n[2026-12-15 10:28:05.299] [info] Menu.FpsOverlayType: 1\n");
        let off = format!("{HEAD}[2026-12-15 10:28:05.299] [info] Menu.ShowFps: false\r\n");
        assert_eq!(from_log(&on), Some(true));
        assert_eq!(from_log(&off), Some(false));
        // Settings logged without the key: left on auto, which is off.
        assert_eq!(from_log(HEAD), Some(false));
        // No OptiScaler settings in the log at all: unknown.
        assert_eq!(from_log("2026-12-15T10:28:06Z  INFO larp_gpu::host: 60.0 fps\n"), None);
        assert_eq!(from_log(""), None);
    }

    #[test]
    fn ini_fallback_and_log_precedence() {
        let ini_on = "[Menu]\r\nShowFps = true\r\nFpsOverlayType = 1\r\n";
        let ini_auto = "[Menu]\nShowFps = auto\n";
        assert_eq!(from_ini(ini_on), Some(true));
        assert_eq!(from_ini(ini_auto), Some(false));
        assert_eq!(from_ini("[Upscalers]\nDx12Upscaler=fsr31\n"), Some(false));
        assert_eq!(from_ini("[Menu]\nShowFps = maybe\n"), None);
        assert_eq!(detect(None, Some(ini_on)), Some(true));
        assert_eq!(detect(Some(""), Some(ini_on)), Some(true), "a log without OptiScaler settings falls back to the ini");
        let off = format!("{HEAD}[2026-12-15 10:28:05.299] [info] Menu.ShowFps: false\n");
        assert_eq!(detect(Some(&off), Some(ini_on)), Some(false), "the log is what OptiScaler loaded");
        assert_eq!(detect(None, None), None);
    }

    /// The answer the old parse-based reader gave (kept here only to prove the
    /// scanner unchanged on sane files).
    fn via_parse(ini: &str) -> Option<bool> {
        let e = mbench_detect::ini::parse(ini);
        word(mbench_detect::ini::get(&e, "Menu", "ShowFps").unwrap_or("auto"))
    }

    const SANE: &[&str] = &[
        "[Menu]\r\nShowFps = true\r\nFpsOverlayType = 1\r\n",
        "[Menu]\nShowFps = auto\n",
        "[Upscalers]\nDx12Upscaler=fsr31\n",
        "[Menu]\nShowFps = maybe\n",
        "[Menu]\nShowFps=false\n",
        "[Menu]\nShowFps=1\n",
        "[Menu]\nShowFps=true\nShowFps=false\n",
        "[Menu]\nShowFps=false\n[Menu]\nshowfps = TRUE ; counter\n",
        "[Menu]\nShowFps=true\n[Log]\nShowFps=false\n",
        "[Log]\nShowFps=true\n",
        "ShowFps=true\n",
        "[Menu]\n; ShowFps = true\n# ShowFps = true\n",
        "  [ menu ]  \r\n  SHOWFPS   =   on  \r\n",
        "[Menu\nShowFps=true\n",
        "[Menu]\nShowFps\n",
        "[Menu]\nShowFps=\n",
        "",
        "\n\n\r\n",
        include_str!("../../mbench-sweep/tests/fixtures/pkg/bin/OptiScaler.ini.fixture"),
    ];

    #[test]
    fn ini_scanner_matches_the_old_reader_on_sane_files() {
        for ini in SANE {
            assert_eq!(from_ini(ini), via_parse(ini), "{ini:?}");
        }
    }

    #[test]
    fn ini_cases() {
        assert_eq!(from_ini("[Menu]\nShowFps=true\n"), Some(true));
        assert_eq!(from_ini("[Menu]\nShowFps=false\n"), Some(false));
        assert_eq!(from_ini("[Menu]\nFpsOverlayType=1\n"), Some(false), "absent key is auto, off");
        assert_eq!(from_ini("[Menu]\nShowFps=true\nShowFps=false\n"), Some(false), "last duplicate wins");
        assert_eq!(from_ini("[Menu]\nShowFps=false\n[Log]\nShowFps=true\n"), Some(false), "another section's key is ignored");
        assert_eq!(from_ini("[Menu]\n; ShowFps=true\n# ShowFps=true\n"), Some(false), "comment lines are skipped");
        assert_eq!(from_ini("[Menu]\r\nShowFps = true ; on\r\n"), Some(true), "CRLF and trailing comment");
        assert_eq!(from_ini("\u{feff}[Menu]\r\nShowFps=true\r\n"), Some(true), "a UTF-8 BOM is not part of the header");
        assert_eq!(from_ini("[Menu]\nShowFps=sometimes\n"), None);
        assert_eq!(from_ini("\u{0}\u{fffd}[[[]]]==\n[\n]\n="), Some(false), "junk never panics");
    }

    /// One huge section header followed by many keys: the old reader cloned the
    /// header into every entry (header length times key count). The scanner is
    /// linear, so the file at the read cap (and the old 4 MiB cap) is cheap.
    #[test]
    fn huge_header_and_many_keys_stay_linear() {
        for total in [256 * 1024, 4 * 1024 * 1024] {
            let header = total / 2;
            let mut ini = String::with_capacity(total + 64);
            ini.push('[');
            ini.push_str(&"x".repeat(header));
            ini.push_str("]\n");
            while ini.len() + 3 <= total {
                ini.push_str("a=\n");
            }
            assert_eq!(from_ini(&ini), Some(false), "no [Menu] section: default off");
            ini.push_str("[Menu]\nShowFps=true\n");
            assert_eq!(from_ini(&ini), Some(true));
        }
    }
}
