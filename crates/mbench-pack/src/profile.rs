// SPDX-License-Identifier: GPL-3.0-or-later
//! The global run profile (everyone, not one PC): the console profile the game
//! is started with (Series S or Series X), the render resolution (1080p, 1440p
//! "2K" or 4K), the upscaler mode and the title's own frame-generation switch.
//!
//! The default is the profile most players use: Series X at 2560x1440. The
//! resolution, upscaler and frame generation become one id of the closed
//! preset table ([`crate::pack::PRESETS`]); `tools\run-test.ps1`
//! (`Get-PresetValues`) is the only writer of the settings that id names, and
//! the console is passed to it as `-Console`. Strings only; no paths.

use crate::pack::PRESETS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    SeriesS,
    SeriesX,
}

impl Console {
    pub fn parse(s: &str) -> Option<Console> {
        match s {
            "series-s" => Some(Console::SeriesS),
            "series-x" => Some(Console::SeriesX),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Console::SeriesS => "series-s",
            Console::SeriesX => "series-x",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    P1080,
    P1440,
    P2160,
}

impl Resolution {
    /// `1080p`, `1440p` (also `2k`) or `4k`.
    pub fn parse(s: &str) -> Option<Resolution> {
        match s {
            "1080p" => Some(Resolution::P1080),
            "1440p" | "2k" => Some(Resolution::P1440),
            "4k" | "2160p" => Some(Resolution::P2160),
            _ => None,
        }
    }
    /// The id part of a preset: `1080p`, `1440p`, `4k`.
    pub fn as_str(self) -> &'static str {
        match self {
            Resolution::P1080 => "1080p",
            Resolution::P1440 => "1440p",
            Resolution::P2160 => "4k",
        }
    }
    /// The settings value: `1920x1080`, `2560x1440`, `3840x2160`.
    pub fn size(self) -> (u32, u32) {
        match self {
            Resolution::P1080 => (1920, 1080),
            Resolution::P1440 => (2560, 1440),
            Resolution::P2160 => (3840, 2160),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upscaler {
    Native,
    Quality,
    Balanced,
    Performance,
}

impl Upscaler {
    pub fn parse(s: &str) -> Option<Upscaler> {
        match s {
            "native" => Some(Upscaler::Native),
            "quality" => Some(Upscaler::Quality),
            "balanced" => Some(Upscaler::Balanced),
            "performance" => Some(Upscaler::Performance),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Upscaler::Native => "native",
            Upscaler::Quality => "quality",
            Upscaler::Balanced => "balanced",
            Upscaler::Performance => "performance",
        }
    }
}

/// One run profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub console: Console,
    pub resolution: Resolution,
    pub upscaler: Upscaler,
    /// The title's own frame-generation switch (`frame_generation = 2x`); the
    /// OptiScaler layer is pinned separately.
    pub frame_gen: bool,
}

impl Default for Profile {
    /// Series X, 2560x1440, balanced upscaler, the title's frame generation off.
    fn default() -> Profile {
        Profile { console: Console::SeriesX, resolution: Resolution::P1440, upscaler: Upscaler::Balanced, frame_gen: false }
    }
}

impl Profile {
    /// The id of [`PRESETS`] naming this profile's resolution, upscaler and frame generation.
    pub fn preset_id(&self) -> String {
        format!("{}-{}-fg-{}", self.resolution.as_str(), self.upscaler.as_str(), if self.frame_gen { "on" } else { "off" })
    }

    /// The profile of a preset id (console given by the caller).
    pub fn from_preset(console: Console, id: &str) -> Option<Profile> {
        if !PRESETS.contains(&id) {
            return None;
        }
        let mut it = id.split('-');
        let res = Resolution::parse(it.next()?)?;
        let up = Upscaler::parse(it.next()?)?;
        let fg = match (it.next()?, it.next()?) {
            ("fg", "on") => true,
            ("fg", "off") => false,
            _ => return None,
        };
        Some(Profile { console, resolution: res, upscaler: up, frame_gen: fg })
    }

    /// `Series X 2560x1440 balanced` (frame generation noted when on).
    pub fn label(&self) -> String {
        let (w, h) = self.resolution.size();
        let console = match self.console {
            Console::SeriesS => "Series S",
            Console::SeriesX => "Series X",
        };
        format!("{console} {w}x{h} {}{}", self.upscaler.as_str(), if self.frame_gen { " fg" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_series_x_1440p() {
        let p = Profile::default();
        assert_eq!(p.console, Console::SeriesX);
        assert_eq!(p.resolution.size(), (2560, 1440));
        assert!(PRESETS.contains(&p.preset_id().as_str()));
        assert_eq!(p.label(), "Series X 2560x1440 balanced");
    }

    #[test]
    fn every_combination_is_one_closed_preset_and_back() {
        let mut n = 0;
        for r in [Resolution::P1080, Resolution::P1440, Resolution::P2160] {
            for u in [Upscaler::Native, Upscaler::Quality, Upscaler::Balanced, Upscaler::Performance] {
                for fg in [false, true] {
                    let p = Profile { console: Console::SeriesS, resolution: r, upscaler: u, frame_gen: fg };
                    assert!(PRESETS.contains(&p.preset_id().as_str()), "{}", p.preset_id());
                    assert_eq!(Profile::from_preset(Console::SeriesS, &p.preset_id()), Some(p));
                    n += 1;
                }
            }
        }
        assert_eq!(n, PRESETS.len());
        assert_eq!(Profile::from_preset(Console::SeriesX, "4k-ultra-fg-off"), None);
    }

    #[test]
    fn words_parse() {
        assert_eq!(Resolution::parse("2k"), Some(Resolution::P1440));
        assert_eq!(Resolution::parse("1440P"), None);
        assert_eq!(Console::parse("series-x"), Some(Console::SeriesX));
        assert_eq!(Console::parse("Series X"), None);
        assert_eq!(Upscaler::parse("ultra"), None);
    }
}
