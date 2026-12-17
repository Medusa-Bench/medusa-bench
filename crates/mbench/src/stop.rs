// SPDX-License-Identifier: GPL-3.0-or-later
//! L2 graceful stop: the state machine behind "Stop after this scene".
//!
//! A request is a file (`mbench pack stop` writes it; the launcher button runs
//! that verb). The pack run polls it next to the Director log. The run then
//! walks `Idle -> Requested -> FinishingScene -> TearingDown -> TornDown`:
//!
//! - `Requested`: the file was seen; the next observation decides;
//! - `FinishingScene`: a scene is running, so the run waits for the Director to
//!   close it (its window is measured and kept);
//! - `TearingDown`: nothing more to wait for (the scene ended, or none had
//!   started): the host ends the tool through the same job teardown a timeout
//!   uses, then the saves are restored and the run is recorded as partial;
//! - `TornDown`: the teardown finished (terminal).
//!
//! The machine never touches a process; [`Stop::observe`] only says when the
//! host should end the tool.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Requested,
    FinishingScene { done_at_request: u32 },
    TearingDown,
    TornDown,
}

/// What the Director log says, as far as the machine cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub scene_running: bool,
    pub scenes_done: u32,
    /// The Director wrote its end (DONE / refusal): nothing left to wait for.
    pub finished: bool,
}

#[derive(Debug)]
pub struct Stop {
    state: State,
}

impl Stop {
    pub fn new() -> Stop {
        Stop { state: State::Idle }
    }

    #[cfg(test)]
    pub fn state(&self) -> State {
        self.state
    }

    /// True once a request was seen (the run is, or will be, partial when it
    /// ended before the Director finished).
    pub fn requested(&self) -> bool {
        self.state != State::Idle
    }

    /// One poll. `request` is whether the stop file exists now. Returns true
    /// when the host must end the tool now.
    pub fn observe(&mut self, request: bool, seen: Seen) -> bool {
        if self.state == State::Idle && request {
            self.state = State::Requested;
        }
        if self.state == State::Requested {
            self.state = if seen.finished || !seen.scene_running { State::TearingDown } else { State::FinishingScene { done_at_request: seen.scenes_done } };
        }
        if let State::FinishingScene { done_at_request } = self.state {
            if seen.finished || !seen.scene_running || seen.scenes_done > done_at_request {
                self.state = State::TearingDown;
            }
        }
        self.state == State::TearingDown
    }

    /// The host ended the tool (saves restoration follows in the caller).
    pub fn torn_down(&mut self) {
        if self.state == State::TearingDown {
            self.state = State::TornDown;
        }
    }

    /// Ended by the stop (not by the Director finishing first).
    pub fn stopped_early(&self) -> bool {
        self.state == State::TornDown
    }
}

impl Default for Stop {
    fn default() -> Self {
        Stop::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(scene_running: bool, scenes_done: u32, finished: bool) -> Seen {
        Seen { scene_running, scenes_done, finished }
    }

    #[test]
    fn no_request_never_stops() {
        let mut s = Stop::new();
        for done in 0..4 {
            assert!(!s.observe(false, seen(true, done, false)));
        }
        assert_eq!(s.state(), State::Idle);
        assert!(!s.requested() && !s.stopped_early());
    }

    #[test]
    fn requested_during_a_scene_waits_for_it_then_tears_down() {
        let mut s = Stop::new();
        assert!(!s.observe(false, seen(true, 1, false)));
        // The request arrives while scene 2 runs (one scene done).
        assert!(!s.observe(true, seen(true, 1, false)));
        assert_eq!(s.state(), State::FinishingScene { done_at_request: 1 });
        // Still running: keeps waiting, even if the file is gone again.
        assert!(!s.observe(false, seen(true, 1, false)));
        assert_eq!(s.state(), State::FinishingScene { done_at_request: 1 });
        // The scene ended.
        assert!(s.observe(true, seen(false, 2, false)));
        assert_eq!(s.state(), State::TearingDown);
        assert!(!s.stopped_early());
        s.torn_down();
        assert_eq!(s.state(), State::TornDown);
        assert!(s.stopped_early());
        // Terminal: further polls change nothing.
        assert!(!s.observe(true, seen(true, 2, false)));
        assert_eq!(s.state(), State::TornDown);
    }

    #[test]
    fn requested_between_scenes_or_before_the_first_tears_down_at_once() {
        let mut s = Stop::new();
        assert!(s.observe(true, seen(false, 0, false)));
        assert_eq!(s.state(), State::TearingDown);
        let mut s = Stop::new();
        assert!(s.observe(true, seen(false, 3, false)));
    }

    #[test]
    fn next_scene_gate_before_the_poll_still_counts_as_finished() {
        let mut s = Stop::new();
        assert!(!s.observe(true, seen(true, 1, false)));
        // The poll missed the gap: scene 3 already runs, scenes_done moved on.
        assert!(s.observe(true, seen(true, 2, false)));
    }

    #[test]
    fn director_finishing_first_still_tears_down_cleanly() {
        let mut s = Stop::new();
        assert!(!s.observe(true, seen(true, 0, false)));
        assert!(s.observe(true, seen(false, 1, true)));
    }

    #[test]
    fn torn_down_only_follows_tearing_down() {
        let mut s = Stop::new();
        s.torn_down();
        assert_eq!(s.state(), State::Idle);
    }
}
