// SPDX-License-Identifier: GPL-3.0-or-later
//! The setup a run is measured at: console class, resolution and upscaler.
//! Closed table (SECUI-3): the ids below are the only values the launcher can
//! hand to `mbench`, and only when the build of `mbench` it starts knows the
//! flag (compile-time choice, never a `--help` parse).

/// Whether `mbench pack run --profile series-x|series-s --resolution 1080p|1440p|4k`
/// exist in this build (they do on master since the v0.2 flights merge).
pub const MBENCH_HAS_PROFILE: bool = true;
/// Whether the launcher's upscaler ids map onto `mbench pack run --upscaler`
/// (native|quality|balanced|performance): the game's own upscaler modes (H6).
pub const MBENCH_HAS_UPSCALER: bool = true;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    SeriesS,
    SeriesX,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Res {
    P1080,
    P1440,
    P2160,
}

pub const CONSOLES: [Console; 2] = [Console::SeriesS, Console::SeriesX];
pub const RESOLUTIONS: [Res; 3] = [Res::P1080, Res::P1440, Res::P2160];

impl Console {
    pub fn label(self) -> &'static str {
        match self {
            Console::SeriesS => "Series S",
            Console::SeriesX => "Series X",
        }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            Console::SeriesS => "Lighter settings, like the small console",
            Console::SeriesX => "Full settings, like the big console",
        }
    }
}

impl Res {
    pub fn label(self) -> &'static str {
        match self {
            Res::P1080 => "1080p",
            Res::P1440 => "1440p (2K)",
            Res::P2160 => "4K",
        }
    }
    /// The pixel size the fixed preset applies.
    pub fn pixels(self) -> (u32, u32) {
        match self {
            Res::P1080 => (1920, 1080),
            Res::P1440 => (2560, 1440),
            Res::P2160 => (3840, 2160),
        }
    }
}

/// Pure: does the fixed preset's resolution fit a monitor of `monitor_w` x
/// `monitor_h` pixels?
pub fn preset_fits_display(res: Res, monitor_w: u32, monitor_h: u32) -> bool {
    let (w, h) = res.pixels();
    monitor_w > 0 && monitor_h > 0 && w <= monitor_w && h <= monitor_h
}

/// A profile id the Flights track knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub console: Console,
    pub res: Res,
}

/// The default: Series X at 1440p.
pub const DEFAULT: Profile = Profile { console: Console::SeriesX, res: Res::P1440 };

impl Profile {
    /// `None` for a pair no profile exists for (Series S has no 4K).
    pub fn new(console: Console, res: Res) -> Option<Profile> {
        (!(console == Console::SeriesS && res == Res::P2160)).then_some(Profile { console, res })
    }

    pub fn id(self) -> &'static str {
        match (self.console, self.res) {
            (Console::SeriesX, Res::P1080) => "seriesx-1080p",
            (Console::SeriesX, Res::P1440) => "seriesx-1440p",
            (Console::SeriesX, Res::P2160) => "seriesx-2160p",
            (Console::SeriesS, Res::P1080) => "seriess-1080p",
            (Console::SeriesS, _) => "seriess-1440p",
        }
    }

    pub fn label(self) -> String {
        format!("{} {}", self.console.label(), self.res.label())
    }
}

pub const ALL_IDS: [&str; 5] = ["seriesx-1440p", "seriesx-1080p", "seriesx-2160p", "seriess-1080p", "seriess-1440p"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upscaler {
    Native,
    Quality,
    Balanced,
    Performance,
}

pub const UPSCALERS: [Upscaler; 4] = [Upscaler::Native, Upscaler::Quality, Upscaler::Balanced, Upscaler::Performance];

impl Upscaler {
    pub fn id(self) -> &'static str {
        match self {
            Upscaler::Native => "native",
            Upscaler::Quality => "quality",
            Upscaler::Balanced => "balanced",
            Upscaler::Performance => "performance",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Upscaler::Native => "Native",
            Upscaler::Quality => "Quality",
            Upscaler::Balanced => "Balanced",
            Upscaler::Performance => "Performance",
        }
    }
}

/// What the window holds as the pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    pub profile: Profile,
    pub upscaler: Upscaler,
    /// M2: "My settings (personal)": the game's own in-game settings are used;
    /// resolution and upscaler are not passed. Default off ("Fixed preset (comparable)").
    pub my_settings: bool,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { profile: DEFAULT, upscaler: Upscaler::Balanced, my_settings: false }
    }
}

impl Setup {
    /// What the fixed preset sets in the game's ini (the frame-generation switch is off in every launcher preset).
    pub fn wanted(self) -> mbench_detect::gamesettings::Wanted {
        let size = match self.profile.res {
            Res::P1080 => "1920x1080",
            Res::P1440 => "2560x1440",
            Res::P2160 => "3840x2160",
        };
        mbench_detect::gamesettings::Wanted { resolution: size.into(), upscaler: self.upscaler.id().into(), frame_generation_on: false }
    }

    /// `Series X 1440p (2K), Balanced`
    pub fn label_short(self) -> String {
        format!("{}, {}", self.profile.label(), self.upscaler.label())
    }

    /// Picking a console or resolution keeps the pair valid.
    pub fn with_console(self, c: Console) -> Setup {
        let res = if Profile::new(c, self.profile.res).is_some() { self.profile.res } else { Res::P1440 };
        Setup { profile: Profile { console: c, res }, ..self }
    }
    pub fn with_res(self, r: Res) -> Setup {
        match Profile::new(self.profile.console, r) {
            Some(p) => Setup { profile: p, ..self },
            None => self,
        }
    }
    /// The largest resolution for the chosen console that fits a monitor of
    /// `monitor_w` x `monitor_h` pixels.
    pub fn suggested_res(self, monitor_w: u32, monitor_h: u32) -> Option<Res> {
        let mut best: Option<Res> = None;
        for r in RESOLUTIONS {
            if Profile::new(self.profile.console, r).is_none() || !preset_fits_display(r, monitor_w, monitor_h) {
                continue;
            }
            let bigger = best.is_none_or(|b| {
                let (bw, bh) = b.pixels();
                let (rw, rh) = r.pixels();
                rw * rh > bw * bh
            });
            if bigger {
                best = Some(r);
            }
        }
        best
    }

    /// A plain warning when the fixed preset is larger than the monitor (the
    /// preset is still applied to the benchmark copy only). `None` for My
    /// settings, a fitting preset, or an unknown monitor.
    pub fn display_warning(self, monitor: Option<(u32, u32)>) -> Option<String> {
        if self.my_settings {
            return None;
        }
        let (mw, mh) = monitor?;
        if mw == 0 || mh == 0 || preset_fits_display(self.profile.res, mw, mh) {
            return None;
        }
        let label = self.profile.res.label();
        let choose = match self.suggested_res(mw, mh) {
            Some(r) => format!(" Choose {} or My settings.", r.label()),
            None => " Choose My settings.".to_string(),
        };
        Some(format!("{label} is larger than this monitor ({mw}x{mh}); the game window may be clipped or unsupported.{choose}"))
    }

    /// The extra arguments of the child, only for flags this build knows.
    pub fn extra_args(self) -> Vec<String> {
        let mut v = Vec::new();
        if MBENCH_HAS_PROFILE {
            let console = match self.profile.console {
                Console::SeriesS => "series-s",
                Console::SeriesX => "series-x",
            };
            let res = match self.profile.res {
                Res::P1080 => "1080p",
                Res::P1440 => "1440p",
                Res::P2160 => "4k",
            };
            v.extend(["--profile".to_string(), console.to_string()]);
            if !self.my_settings {
                v.extend(["--resolution".to_string(), res.to_string()]);
            }
        }
        if self.my_settings {
            v.push("--my-settings".to_string());
        } else if MBENCH_HAS_UPSCALER {
            v.extend(["--upscaler".to_string(), self.upscaler.id().to_string()]);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_series_x_1440p() {
        assert_eq!(Setup::default().profile.id(), "seriesx-1440p");
        assert_eq!(DEFAULT.label(), "Series X 1440p (2K)");
    }

    #[test]
    fn every_pair_maps_to_a_known_id_and_series_s_has_no_4k() {
        let mut seen = Vec::new();
        for c in CONSOLES {
            for r in RESOLUTIONS {
                if let Some(p) = Profile::new(c, r) {
                    assert!(ALL_IDS.contains(&p.id()), "{}", p.id());
                    seen.push(p.id());
                } else {
                    assert_eq!((c, r), (Console::SeriesS, Res::P2160));
                }
            }
        }
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 5);
        assert_eq!(Profile::new(Console::SeriesS, Res::P1440).unwrap().id(), "seriess-1440p");
    }

    #[test]
    fn switching_console_keeps_a_valid_pair() {
        let s = Setup::default().with_res(Res::P2160);
        assert_eq!(s.profile.id(), "seriesx-2160p");
        assert_eq!(s.with_console(Console::SeriesS).profile.id(), "seriess-1440p");
        assert_eq!(Setup::default().with_console(Console::SeriesS).with_res(Res::P2160).profile.id(), "seriess-1440p", "refused pair keeps the pick");
    }

    #[test]
    fn my_settings_passes_no_preset_parts() {
        let s = Setup { my_settings: true, ..Setup::default() };
        assert_eq!(s.extra_args(), ["--profile", "series-x", "--my-settings"]);
        assert!(!Setup::default().my_settings);
        assert!(!Setup::default().extra_args().contains(&"--my-settings".to_string()));
    }

    #[test]
    fn preset_fits_monitor_and_warns_with_a_suggestion() {
        assert!(preset_fits_display(Res::P1080, 1920, 1080));
        assert!(preset_fits_display(Res::P1440, 2560, 1440));
        assert!(preset_fits_display(Res::P2160, 3840, 2160));
        assert!(!preset_fits_display(Res::P1440, 1920, 1080));
        assert!(!preset_fits_display(Res::P2160, 2560, 1440));
        assert!(!preset_fits_display(Res::P1080, 0, 0));
        // 1920x1080 monitor + default Setup (Series X 1440p): warning suggesting 1080p.
        let d = Setup::default();
        let w = d.display_warning(Some((1920, 1080))).expect("warning");
        assert!(w.contains("1440p (2K)") && w.contains("1920x1080") && w.contains("1080p"), "{w}");
        assert_eq!(d.suggested_res(1920, 1080), Some(Res::P1080));
        // 3840x2160 super-wide monitor + 1440p monitor: warning, suggesting 1440p.
        let u = Setup { profile: Profile { console: Console::SeriesX, res: Res::P2160 }, ..Setup::default() };
        let w = u.display_warning(Some((2560, 1440))).expect("warning");
        assert!(w.contains("4K") && w.contains("2560x1440") && w.contains("1440p"), "{w}");
        assert_eq!(u.suggested_res(2560, 1440), Some(Res::P1440));
        // My settings never warns and the choice is kept; fitting presets do not warn.
        assert!(Setup { my_settings: true, ..u }.display_warning(Some((1920, 1080))).is_none());
        assert!(d.display_warning(Some((2560, 1440))).is_none());
        assert!(d.display_warning(Some((3840, 2160))).is_none());
        assert!(d.display_warning(None).is_none());
        assert_eq!(u.suggested_res(1024, 768), None, "no preset fits a 1024x768 monitor");
    }

    #[test]
    fn extra_args_follow_the_build_flags() {
        let a = Setup::default().extra_args();
        assert_eq!(a.is_empty(), !(MBENCH_HAS_PROFILE || MBENCH_HAS_UPSCALER));
        if MBENCH_HAS_PROFILE {
            assert_eq!(a, ["--profile", "series-x", "--resolution", "1440p", "--upscaler", "balanced"]);
        }
        for x in &a {
            assert!(!x.contains(' ') && !x.contains('\\'));
        }
    }
}
