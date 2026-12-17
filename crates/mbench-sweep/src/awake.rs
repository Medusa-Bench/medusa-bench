// SPDX-License-Identifier: GPL-3.0-or-later
//! Keep the PC awake for the whole run (R1): the first live run was lost
//! because the display went to sleep after the 15 minute idle timeout; the
//! game then stopped making frames and its own watchdog ended it.
//!
//! [`KeepAwake`] holds `SetThreadExecutionState(ES_CONTINUOUS |
//! ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)` on the thread that created it
//! and clears it when dropped (the state is tied to the calling thread, so the
//! guard must live on the thread that runs the whole verb). It simulates no
//! input and blocks none: a click during the run stays harmless.

use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE};

const HELD: EXECUTION_STATE = EXECUTION_STATE(ES_CONTINUOUS.0 | ES_SYSTEM_REQUIRED.0 | ES_DISPLAY_REQUIRED.0);

/// RAII holder; not `Send` in spirit (drop on the creating thread).
#[derive(Debug)]
pub struct KeepAwake {
    held: bool,
}

impl KeepAwake {
    /// Ask the OS to keep the system and the display on. `held()` tells whether it accepted.
    pub fn hold() -> KeepAwake {
        // SAFETY: plain call with flag bits; returns the previous state, or 0 on failure.
        let prev = unsafe { SetThreadExecutionState(HELD) };
        KeepAwake { held: prev.0 != 0 }
    }

    pub fn held(&self) -> bool {
        self.held
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if self.held {
            // SAFETY: clears the continuous request of this thread.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
    }
}

/// The calling thread's current execution-state flags (test and diagnostics:
/// reads by setting `ES_CONTINUOUS` alone is a write, so this restores nothing;
/// use only where the previous value is wanted back).
#[cfg(test)]
fn thread_flags() -> u32 {
    // SAFETY: `ES_CONTINUOUS` alone sets no requirement; the call returns the previous state.
    let prev = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    // Put the previous requirement back so the probe changes nothing.
    // SAFETY: as above.
    unsafe { SetThreadExecutionState(prev) };
    prev.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_system_and_display_until_dropped() {
        // Each test runs on its own thread, so the thread state starts clean.
        assert_eq!(thread_flags() & (ES_SYSTEM_REQUIRED.0 | ES_DISPLAY_REQUIRED.0), 0);
        {
            let g = KeepAwake::hold();
            assert!(g.held());
            let f = thread_flags();
            assert_eq!(f & ES_SYSTEM_REQUIRED.0, ES_SYSTEM_REQUIRED.0, "system required: {f:#x}");
            assert_eq!(f & ES_DISPLAY_REQUIRED.0, ES_DISPLAY_REQUIRED.0, "display required: {f:#x}");
            assert_eq!(f & ES_CONTINUOUS.0, ES_CONTINUOUS.0);
        }
        assert_eq!(thread_flags() & (ES_SYSTEM_REQUIRED.0 | ES_DISPLAY_REQUIRED.0), 0, "released on drop");
    }
}
