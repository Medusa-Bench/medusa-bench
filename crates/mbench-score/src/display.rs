// SPDX-License-Identifier: GPL-3.0-or-later
//! DM-1 (record only): the game window's mode, client size and focus at go
//! and at each measuring window's open, written by `pack run` as
//! `display.json` next to `pack-run.json`. No position, monitor rectangle,
//! title or handle is ever recorded.
//!
//! A window during which the game was not the foreground window (sampled
//! by the host about once a second while the window was open) is excluded
//! with `FOCUS_LOST`.

use serde::{Deserialize, Serialize};

pub const FILE: &str = "display.json";
pub const SCHEMA: &str = "mbench-display/1";
/// The per-window exclusion code.
pub const FOCUS_LOST: &str = "FOCUS_LOST";

/// One sample of the game window. `found = false`: no single game window of
/// the verified game pid could be read (the other fields are then zero /
/// `"unknown"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub found: bool,
    /// `windowed`, `borderless`, `other` or `unknown`.
    pub mode: String,
    pub client_w: u32,
    pub client_h: u32,
    pub foreground: bool,
}

impl Sample {
    pub fn unknown() -> Sample {
        Sample { found: false, mode: "unknown".into(), client_w: 0, client_h: 0, foreground: false }
    }

    /// `2560x1440 borderless` (or `unknown`).
    pub fn label(&self) -> String {
        if !self.found {
            return "unknown".into();
        }
        format!("{}x{} {}", self.client_w, self.client_h, self.mode)
    }
}

/// One measuring window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowDisplay {
    pub scene: u32,
    pub at_open: Sample,
    /// The game was not the foreground window at some sample while the window was open.
    pub focus_lost: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRecord {
    pub schema: String,
    pub at_go: Option<Sample>,
    pub windows: Vec<WindowDisplay>,
    /// v0.2: the host read the window sizes as a per-monitor DPI aware process
    /// (physical pixels). Absent in older records, whose sizes may be scaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi_aware: Option<bool>,
    /// D3: how many scene screenshots the host saved (a count only; no path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshots: Option<u32>,
    /// The active display refresh rate in Hz at run time (`DM_DISPLAYFREQUENCY`),
    /// when recorded. Older records omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_hz: Option<f64>,
    /// Foreground diagnostics: polls on which the game was not foreground,
    /// by the owner's image class (closed allow-list names or "other").
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub focus_thieves: std::collections::BTreeMap<String, u32>,
    /// How many times the focus keeper acted (count only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_rescues: Option<u32>,
}

impl DisplayRecord {
    pub fn new() -> DisplayRecord {
        DisplayRecord { schema: SCHEMA.into(), at_go: None, windows: Vec::new(), dpi_aware: None, screenshots: None, refresh_hz: None, focus_thieves: Default::default(), focus_rescues: None }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialize") + "\n"
    }

    /// Strict parse: wrong schema, an unknown mode word, an implausible size
    /// or more than 64 windows give `None`.
    pub fn parse(text: &str) -> Option<DisplayRecord> {
        let r: DisplayRecord = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let ok = |s: &Sample| ["windowed", "borderless", "other", "unknown"].contains(&s.mode.as_str()) && s.client_w <= 16384 && s.client_h <= 16384;
        let refresh_ok = r.refresh_hz.is_none_or(|hz| hz.is_finite() && (10.0..=1000.0).contains(&hz));
        (crate::schema_is(&r.schema, SCHEMA) && r.windows.len() <= 64 && refresh_ok && r.at_go.as_ref().is_none_or(ok) && r.windows.iter().all(|w| ok(&w.at_open))).then_some(r)
    }

    /// The scenes whose window lost focus.
    pub fn focus_lost_scenes(&self) -> Vec<u32> {
        self.windows.iter().filter(|w| w.focus_lost).map(|w| w.scene).collect()
    }

    /// Distinct `WxH mode` labels of the found samples (go first).
    pub fn labels(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for s in self.at_go.iter().chain(self.windows.iter().map(|w| &w.at_open)) {
            let l = s.label();
            if s.found && !v.contains(&l) {
                v.push(l);
            }
        }
        v
    }
}

impl Default for DisplayRecord {
    fn default() -> Self {
        DisplayRecord::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(w: u32, mode: &str, fg: bool) -> Sample {
        Sample { found: true, mode: mode.into(), client_w: w, client_h: w * 9 / 16, foreground: fg }
    }

    #[test]
    fn round_trip_labels_and_focus() {
        let mut r = DisplayRecord::new();
        r.at_go = Some(s(2560, "borderless", true));
        r.refresh_hz = Some(180.0);
        r.windows.push(WindowDisplay { scene: 0, at_open: s(2560, "borderless", true), focus_lost: false });
        r.windows.push(WindowDisplay { scene: 1, at_open: s(1920, "windowed", false), focus_lost: true });
        r.windows.push(WindowDisplay { scene: 2, at_open: Sample::unknown(), focus_lost: true });
        let back = DisplayRecord::parse(&r.to_json()).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.labels(), ["2560x1440 borderless", "1920x1080 windowed"]);
        assert_eq!(back.focus_lost_scenes(), [1, 2]);
    }

    #[test]
    fn strict_parse() {
        let mut r = DisplayRecord::new();
        r.at_go = Some(s(2560, "fullscreen-ish", true));
        assert!(DisplayRecord::parse(&r.to_json()).is_none(), "unknown mode word");
        let r = DisplayRecord { schema: "x".into(), ..DisplayRecord::new() };
        assert!(DisplayRecord::parse(&r.to_json()).is_none(), "schema");
        let mut bad_hz = DisplayRecord::new();
        bad_hz.refresh_hz = Some(0.0);
        assert!(DisplayRecord::parse(&bad_hz.to_json()).is_none(), "implausible refresh rate");
        // No position or title field is accepted.
        assert!(DisplayRecord::parse(r#"{"schema":"mbench-display/1","at_go":{"found":true,"mode":"windowed","client_w":1,"client_h":1,"foreground":true,"x":5},"windows":[]}"#).is_none());
        assert!(DisplayRecord::parse(r#"{"schema":"mbench-display/1","at_go":null,"windows":[],"title":"t"}"#).is_none());
    }
}
