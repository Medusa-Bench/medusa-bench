// SPDX-License-Identifier: GPL-3.0-or-later
//! Shell layout and navigation model for the launcher (P2a): the four
//! destinations, the Results and System tabs, and the measured geometry of the
//! header, the content column and the bottom status bar at any client size.
//! Pure layout math in logical pixels; nothing here touches Win32, so the
//! geometry is tested and the window code only paints what this computes.

use crate::theme::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    Benchmark,
    Results,
    Setup,
    System,
}

impl Dest {
    pub const ALL: [Dest; 4] = [Dest::Benchmark, Dest::Results, Dest::Setup, Dest::System];

    pub fn label(self) -> &'static str {
        match self {
            Dest::Benchmark => "Benchmark",
            Dest::Results => "Results",
            Dest::Setup => "Setup",
            Dest::System => "System",
        }
    }

    pub fn index(self) -> usize {
        Dest::ALL.iter().position(|d| *d == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultsTab {
    Summary,
    Details,
    History,
    Compare,
    Sweep,
}

impl ResultsTab {
    pub const ALL: [ResultsTab; 5] = [ResultsTab::Summary, ResultsTab::Details, ResultsTab::History, ResultsTab::Compare, ResultsTab::Sweep];

    pub fn label(self) -> &'static str {
        match self {
            ResultsTab::Summary => "Summary",
            ResultsTab::Details => "Details",
            ResultsTab::History => "History",
            ResultsTab::Compare => "Compare",
            ResultsTab::Sweep => "Sweep",
        }
    }

    pub fn index(self) -> usize {
        ResultsTab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemTab {
    ThisPc,
    GameSettings,
    Logs,
}

impl SystemTab {
    pub const ALL: [SystemTab; 3] = [SystemTab::ThisPc, SystemTab::GameSettings, SystemTab::Logs];

    pub fn label(self) -> &'static str {
        match self {
            SystemTab::ThisPc => "This PC",
            SystemTab::GameSettings => "Game settings",
            SystemTab::Logs => "Logs",
        }
    }

    pub fn index(self) -> usize {
        SystemTab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

pub const HEADER_H: i32 = 56;
pub const FOOTER_H: i32 = 32;
pub const SIDE_PAD: i32 = 28;
pub const CONTENT_MAX_W: i32 = 1064;
/// Space kept on the right of the content column for the scrollbar.
pub const SCROLL_RESERVE: i32 = 12;
pub const CONTENT_PAD_TOP: i32 = 18;
pub const CONTENT_PAD_BOTTOM: i32 = 14;
/// Smallest client size the window allows (logical pixels).
pub const MIN_W: i32 = 980;
pub const MIN_H: i32 = 680;
/// The initial client size (logical pixels).
pub const BASE_W: i32 = 1120;
pub const BASE_H: i32 = 800;

fn scaled(v: i32, scale: f64) -> i32 {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (f64::from(v) * s).round() as i32
}

/// The initial client size: the base size at `scale`, clamped so the window
/// (client plus `frame`) fits the monitor's work area `work_w` x `work_h`.
pub fn initial_client_size(scale: f64, work_w: i32, work_h: i32, frame: (i32, i32)) -> (i32, i32) {
    let want_w = scaled(BASE_W, scale).max(1);
    let want_h = scaled(BASE_H, scale).max(1);
    let max_w = (work_w - frame.0.max(0)).max(1);
    let max_h = (work_h - frame.1.max(0)).max(1);
    (want_w.min(max_w), want_h.min(max_h))
}

/// The smallest allowed client size at `scale`, also clamped so the minimum
/// window (client plus `frame`) never exceeds the work area `work_w` x `work_h`.
pub fn min_client_size(scale: f64, work_w: i32, work_h: i32, frame: (i32, i32)) -> (i32, i32) {
    let want_w = scaled(MIN_W, scale).max(1);
    let want_h = scaled(MIN_H, scale).max(1);
    let max_w = (work_w - frame.0.max(0)).max(1);
    let max_h = (work_h - frame.1.max(0)).max(1);
    (want_w.min(max_w), want_h.min(max_h))
}

pub const NAV_W: [i32; 4] = [108, 88, 76, 84];
pub const NAV_H: i32 = 34;
pub const NAV_GAP: i32 = 2;
pub const NAV_MARGIN: i32 = 24;
pub const BRAND_LOGO: i32 = 28;

/// Geometry of the shell for one client size, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub client: Rc,
    pub header: Rc,
    pub footer: Rc,
    /// The rect passed to the content scroll area.
    pub viewport: Rc,
    pub content_x: i32,
    /// Width of the content column (before the scrollbar reserve).
    pub column_w: i32,
    pub logo: Rc,
    pub brand: Rc,
    pub nav: [Rc; 4],
    pub foot_version: Rc,
    pub foot_summary: Rc,
    pub foot_status: Rc,
}

impl Layout {
    pub fn new(client: Rc) -> Layout {
        let (w, h) = (client.w.max(0), client.h.max(0));
        let column_w = (w - 2 * SIDE_PAD).clamp(0, CONTENT_MAX_W);
        let content_x = (w - column_w) / 2;
        let body_h = (h - HEADER_H - FOOTER_H).max(0);
        let viewport = Rc::new(content_x, HEADER_H, column_w, body_h);
        let total_nav: i32 = NAV_W.iter().sum::<i32>() + NAV_GAP * (NAV_W.len() as i32 - 1);
        let nav_x = (w - NAV_MARGIN - total_nav).max(0);
        let mut nav = [Rc::new(0, 0, 0, 0); 4];
        let mut x = nav_x;
        for (i, slot) in nav.iter_mut().enumerate() {
            *slot = Rc::new(x, (HEADER_H - NAV_H) / 2, NAV_W[i], NAV_H);
            x += NAV_W[i] + NAV_GAP;
        }
        let foot_y = (h - FOOTER_H).max(0);
        let status_w = 360.min(w / 2);
        let status_x = (w - NAV_MARGIN - status_w).max(0);
        let version_w = 170.min(w / 3);
        let summary_x = NAV_MARGIN + version_w;
        let summary_w = (status_x - 16 - summary_x).max(0);
        Layout {
            client: Rc::new(0, 0, w, h),
            header: Rc::new(0, 0, w, HEADER_H),
            footer: Rc::new(0, foot_y, w, FOOTER_H),
            viewport,
            content_x,
            column_w,
            logo: Rc::new(NAV_MARGIN, (HEADER_H - BRAND_LOGO) / 2, BRAND_LOGO, BRAND_LOGO),
            brand: Rc::new(NAV_MARGIN + BRAND_LOGO + 8, 0, 220.min((nav_x - NAV_MARGIN - BRAND_LOGO - 16).max(0)), HEADER_H),
            nav,
            foot_version: Rc::new(NAV_MARGIN, foot_y, version_w, FOOTER_H),
            foot_summary: Rc::new(summary_x, foot_y, summary_w, FOOTER_H),
            foot_status: Rc::new(status_x, foot_y, status_w, FOOTER_H),
        }
    }

    /// Usable content width inside the scroll area (scrollbar space kept free).
    pub fn content_w(&self) -> i32 {
        (self.column_w - SCROLL_RESERVE).max(0)
    }

    /// The content rect inside the scrolled area's `inner` rect: below the top pad.
    pub fn content_rect(&self, inner: Rc) -> Rc {
        Rc::new(inner.x, inner.y + CONTENT_PAD_TOP, self.content_w(), inner.h.max(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fits_inside_the_client_at_three_sizes() {
        for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
            let l = Layout::new(Rc::new(0, 0, w, h));
            assert!(l.header.within(&l.client) && l.footer.within(&l.client) && l.viewport.within(&l.client), "{w}x{h}");
            assert_eq!(l.header.h, HEADER_H);
            assert_eq!(l.footer.h, FOOTER_H);
            assert_eq!(l.footer.bottom(), h);
            assert_eq!(l.viewport.y, HEADER_H);
            assert_eq!(l.viewport.bottom(), h - FOOTER_H);
            assert!(l.content_w() > 0 && l.content_w() <= CONTENT_MAX_W);
            assert!(l.logo.within(&l.header) && l.brand.within(&l.header));
            for (i, n) in l.nav.iter().enumerate() {
                assert!(n.within(&l.header), "nav {i} at {w}x{h}");
                assert!(n.right() <= w - NAV_MARGIN);
                assert!(!n.overlaps(&l.brand), "nav {i} overlaps the brand");
                if i > 0 {
                    assert!(!n.overlaps(&l.nav[i - 1]));
                    assert!(n.x > l.nav[i - 1].right());
                }
            }
            for f in [l.foot_version, l.foot_summary, l.foot_status] {
                assert!(f.within(&l.footer), "{f:?}");
            }
            assert!(!l.foot_version.overlaps(&l.foot_summary) && !l.foot_summary.overlaps(&l.foot_status));
        }
    }

    #[test]
    fn content_column_centres_and_caps_on_wide_windows() {
        let wide = Layout::new(Rc::new(0, 0, 1440, 900));
        assert_eq!(wide.column_w, CONTENT_MAX_W);
        assert_eq!(wide.content_x, (1440 - CONTENT_MAX_W) / 2);
        let base = Layout::new(Rc::new(0, 0, 1120, 800));
        assert_eq!(base.column_w, 1064);
        assert_eq!(base.content_x, 28);
        let narrow = Layout::new(Rc::new(0, 0, 980, 680));
        assert_eq!(narrow.column_w, 924);
        assert_eq!(narrow.content_x, 28);
    }

    #[test]
    fn window_sizes_fit_the_work_area_at_common_monitors() {
        const FRAME: (i32, i32) = (16, 39);
        // (name, scale, work area, expected initial client size)
        let cases = [
            ("1920x1080@150%", 1.5, (1920, 1040), (1680, 1001)),
            ("1366x768@100%", 1.0, (1366, 728), (1120, 689)),
            ("1024x768@100%", 1.0, (1024, 728), (1008, 689)),
            ("3840x2160@200%", 2.0, (3840, 2120), (2240, 1600)),
        ];
        for (name, scale, (ww, wh), want) in cases {
            let (cw, ch) = initial_client_size(scale, ww, wh, FRAME);
            assert_eq!((cw, ch), want, "{name}");
            assert!(cw > 0 && ch > 0 && cw + FRAME.0 <= ww && ch + FRAME.1 <= wh, "{name}: {cw}x{ch} in {ww}x{wh}");
            let (mw, mh) = min_client_size(scale, ww, wh, FRAME);
            assert!(mw > 0 && mh > 0 && mw + FRAME.0 <= ww && mh + FRAME.1 <= wh, "{name} min: {mw}x{mh} in {ww}x{wh}");
            assert!(mw <= cw && mh <= ch, "{name}: minimum {mw}x{mh} fits inside initial {cw}x{ch}");
        }
        // A monitor smaller than the scaled minimum clamps the minimum down too.
        let (mw, mh) = min_client_size(1.5, 900, 600, FRAME);
        assert!(mw + FRAME.0 <= 900 && mh + FRAME.1 <= 600 && mw > 0 && mh > 0);
    }

    #[test]
    fn destinations_and_tabs_have_plain_labels() {
        assert_eq!(Dest::ALL.map(|d| d.label()), ["Benchmark", "Results", "Setup", "System"]);
        assert_eq!(ResultsTab::ALL.map(|t| t.label()), ["Summary", "Details", "History", "Compare", "Sweep"]);
        assert_eq!(SystemTab::ALL.map(|t| t.label()), ["This PC", "Game settings", "Logs"]);
        for d in Dest::ALL {
            assert_eq!(Dest::ALL[d.index()], d);
        }
        for t in ResultsTab::ALL {
            assert_eq!(ResultsTab::ALL[t.index()], t);
        }
        for t in SystemTab::ALL {
            assert_eq!(SystemTab::ALL[t.index()], t);
        }
    }
}
