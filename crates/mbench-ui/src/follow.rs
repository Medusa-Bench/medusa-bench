// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the overlay strip goes, and when it must be re-placed, as pure logic
//! (no OS calls) so it can be tested. The strip is a separate window, so
//! every tick it follows the verified game window (`gamewin::Tracker`): a
//! resize, a move, a borderless/fullscreen switch from a preset, or a new
//! window handle after the swapchain is recreated all arrive here as a new
//! game rectangle.

/// A plain rectangle (screen pixels), independent of the Win32 type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rc {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Margin from the game window's top-left corner.
pub const MARGIN: i32 = 16;
/// Re-assert topmost (without activating) at least this often, in ticks:
/// a flip-model borderless game, OptiScaler or another topmost window can
/// land above the strip in the z-order after a resize or mode change.
pub const REASSERT_EVERY: u32 = 4;

/// Top-left of a `w` x `h` strip for `game`: inset by `margin` (scaled to the
/// game monitor's DPI), pulled back so the whole strip stays inside the game
/// window when that is small.
pub fn place_with_margin(game: &Rc, w: i32, h: i32, margin: i32) -> (i32, i32) {
    let x = (game.left + margin).min(game.right - w).max(game.left);
    let y = (game.top + margin).min(game.bottom - h).max(game.top);
    (x, y)
}

/// Top-left of a `w` x `h` strip for `game` with the logical [`MARGIN`].
pub fn place(game: &Rc, w: i32, h: i32) -> (i32, i32) {
    place_with_margin(game, w, h, MARGIN)
}

/// What the overlay must do this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// Move the strip here (position changed, or first show).
    pub move_to: Option<(i32, i32)>,
    /// Re-assert HWND_TOPMOST with SWP_NOACTIVATE.
    pub reassert: bool,
}

#[derive(Debug, Default)]
pub struct Follow {
    at: Option<(i32, i32)>,
    game: Option<Rc>,
    since_assert: u32,
}

impl Follow {
    pub fn new() -> Follow {
        Follow::default()
    }

    /// Feed the game rectangle of this tick (`None`: no verified window, so
    /// the strip is hidden). The next visible tick starts afresh.
    pub fn tick(&mut self, game: Option<&Rc>, w: i32, h: i32) -> Option<Step> {
        self.tick_with_margin(game, w, h, MARGIN)
    }

    /// As [`Follow::tick`], with the placement margin in screen pixels (the
    /// game monitor's DPI).
    pub fn tick_with_margin(&mut self, game: Option<&Rc>, w: i32, h: i32, margin: i32) -> Option<Step> {
        let Some(g) = game else {
            *self = Follow::default();
            return None;
        };
        let at = place_with_margin(g, w, h, margin);
        let geometry_changed = self.game != Some(*g);
        let moved = self.at != Some(at);
        self.since_assert += 1;
        // Any change of the game window (size, mode, handle) re-asserts at once.
        let reassert = moved || geometry_changed || self.since_assert >= REASSERT_EVERY;
        if reassert {
            self.since_assert = 0;
        }
        self.at = Some(at);
        self.game = Some(*g);
        Some(Step { move_to: moved.then_some(at), reassert })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rc(l: i32, t: i32, r: i32, b: i32) -> Rc {
        Rc { left: l, top: t, right: r, bottom: b }
    }

    #[test]
    fn placed_inset_and_inside_a_small_window() {
        assert_eq!(place(&rc(100, 100, 1380, 820), 480, 34), (116, 116));
        // Borderless fullscreen on a second monitor (negative origin).
        assert_eq!(place(&rc(-1920, 0, 0, 1080), 480, 34), (-1904, 16));
        // Narrower than the strip: pinned to the left edge, never outside.
        assert_eq!(place(&rc(50, 50, 300, 400), 480, 34), (50, 66));
    }

    #[test]
    fn follows_a_resize_and_a_mode_switch() {
        let mut f = Follow::new();
        let s = f.tick(Some(&rc(100, 100, 900, 700)), 480, 34).unwrap();
        assert_eq!(s, Step { move_to: Some((116, 116)), reassert: true });
        // Unchanged: no move, no reassert yet.
        let s = f.tick(Some(&rc(100, 100, 900, 700)), 480, 34).unwrap();
        assert_eq!(s, Step { move_to: None, reassert: false });
        // Windowed -> borderless fullscreen: moves and re-asserts at once.
        let s = f.tick(Some(&rc(0, 0, 2560, 1440)), 480, 34).unwrap();
        assert_eq!(s, Step { move_to: Some((16, 16)), reassert: true });
        // Same top-left, new size (resolution change): re-assert without a move.
        let s = f.tick(Some(&rc(0, 0, 1920, 1080)), 480, 34).unwrap();
        assert_eq!(s, Step { move_to: None, reassert: true });
    }

    #[test]
    fn reasserts_periodically_while_nothing_changes() {
        let mut f = Follow::new();
        let g = rc(0, 0, 1920, 1080);
        f.tick(Some(&g), 480, 34);
        let n = (0..20).filter(|_| f.tick(Some(&g), 480, 34).unwrap().reassert).count();
        assert_eq!(n, 20 / REASSERT_EVERY as usize);
    }

    #[test]
    fn margin_scales_with_the_monitor_dpi_and_pulls_back_inside_small_windows() {
        let g = rc(100, 100, 2660, 1540);
        assert_eq!(place_with_margin(&g, 580, 60, 16), (116, 116));
        assert_eq!(place_with_margin(&g, 580, 60, 32), (132, 132));
        // Narrower than the strip: pinned to the left edge whatever the margin.
        let small = rc(50, 50, 300, 400);
        assert_eq!(place_with_margin(&small, 580, 60, 32), (50, 82));
        let mut f = Follow::new();
        let s = f.tick_with_margin(Some(&g), 1280, 296, 32).unwrap();
        assert_eq!(s.move_to, Some((132, 132)));
    }

    #[test]
    fn loses_and_regains_the_window_cleanly() {
        let mut f = Follow::new();
        let g = rc(0, 0, 1920, 1080);
        f.tick(Some(&g), 480, 34);
        // Window gone (swapchain/window recreated): hidden, no step.
        assert_eq!(f.tick(None, 480, 34), None);
        // New window at the same place: placed again from scratch.
        let s = f.tick(Some(&g), 480, 34).unwrap();
        assert_eq!(s, Step { move_to: Some((16, 16)), reassert: true });
    }
}
