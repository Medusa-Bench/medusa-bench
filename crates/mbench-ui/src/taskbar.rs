// SPDX-License-Identifier: GPL-3.0-or-later
//! L3: the launcher's taskbar button mirrors the overlay strip: the same
//! percentage, normal while a run goes, paused while a stop is pending,
//! error when the last run ended with an error. The mapping is pure
//! ([`plan`], tested); [`Taskbar`] only hands it to `ITaskbarList3`.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPFLAG, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED};

/// What the taskbar button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    None,
    /// The game is starting: no percentage yet.
    Indeterminate,
    Normal(u32),
    /// A graceful stop was asked for and the run is still finishing its scene.
    Paused(u32),
    /// The last run ended with an error (filled bar).
    Error,
}

/// The mode for the current state. `pct` is the overlay's percentage when the
/// progress is known; `error` is the last run's refusal (shown until the next run).
pub fn plan(running: bool, pct: Option<u32>, stop_asked: bool, error: bool) -> Mode {
    match (running, pct) {
        (true, None) => Mode::Indeterminate,
        (true, Some(p)) if stop_asked => Mode::Paused(p.min(100)),
        (true, Some(p)) => Mode::Normal(p.min(100)),
        (false, _) if error => Mode::Error,
        (false, _) => Mode::None,
    }
}

pub struct Taskbar {
    list: ITaskbarList3,
    hwnd: HWND,
    last: Option<Mode>,
}

impl Taskbar {
    /// None when the shell has no taskbar list (an older shell, or none at all).
    pub fn create(hwnd: HWND) -> Option<Taskbar> {
        // SAFETY: COM on the window's own thread; the list is used on this thread only.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
            list.HrInit().ok()?;
            Some(Taskbar { list, hwnd, last: None })
        }
    }

    /// The taskbar button was (re)created: forget what was shown.
    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn set(&mut self, mode: Mode) {
        if self.last == Some(mode) {
            return;
        }
        let (flag, value): (TBPFLAG, Option<u32>) = match mode {
            Mode::None => (TBPF_NOPROGRESS, None),
            Mode::Indeterminate => (TBPF_INDETERMINATE, None),
            Mode::Normal(p) => (TBPF_NORMAL, Some(p)),
            Mode::Paused(p) => (TBPF_PAUSED, Some(p)),
            Mode::Error => (TBPF_ERROR, Some(100)),
        };
        // SAFETY: valid list and this process's own window.
        unsafe {
            if let Some(v) = value {
                let _ = self.list.SetProgressValue(self.hwnd, u64::from(v), 100);
            }
            let _ = self.list.SetProgressState(self.hwnd, flag);
        }
        self.last = Some(mode);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_follow_the_run() {
        assert_eq!(plan(false, None, false, false), Mode::None);
        assert_eq!(plan(true, None, false, false), Mode::Indeterminate);
        assert_eq!(plan(true, Some(42), false, false), Mode::Normal(42));
        assert_eq!(plan(true, Some(250), false, false), Mode::Normal(100));
        assert_eq!(plan(true, Some(42), true, false), Mode::Paused(42));
        assert_eq!(plan(false, None, false, true), Mode::Error);
        // A new run clears the old error.
        assert_eq!(plan(true, Some(5), false, true), Mode::Normal(5));
        assert_eq!(plan(false, Some(100), true, false), Mode::None);
    }
}
