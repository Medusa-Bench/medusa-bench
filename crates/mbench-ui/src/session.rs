// SPDX-License-Identifier: GPL-3.0-or-later
//! What the reader threads share with the window: the newest parsed progress
//! line, the capped stdout, the error code. Child output is never logged.

use crate::parse::{self, Progress, Sensitive};
use std::time::Instant;

#[derive(Debug)]
pub struct Shared {
    pub progress: Option<Progress>,
    /// The newest live HUD line (`parse::hud_line`).
    pub hud: Option<parse::HudFrame>,
    /// When the launcher saw the stage last change.
    pub stage_changed: Instant,
    pub stdout: Vec<u8>,
    pub stdout_capped: bool,
    pub error: Option<String>,
    /// Reader threads that have reached end of stream (0..=2).
    pub readers_done: u8,
    sens: Sensitive,
}

impl Shared {
    pub fn new(sens: Sensitive) -> Shared {
        Shared { progress: None, hud: None, stage_changed: Instant::now(), stdout: Vec::new(), stdout_capped: false, error: None, readers_done: 0, sens }
    }

    pub fn on_stderr_line(&mut self, line: &str) {
        if let Some(p) = parse::progress_line(line, &self.sens) {
            if self.progress.as_ref().map(|o| o.stage) != Some(p.stage) {
                self.stage_changed = Instant::now();
            }
            self.progress = Some(p);
        } else if let Some(h) = parse::hud_line(line) {
            self.hud = Some(h);
        } else if let Some(c) = parse::error_code(line) {
            self.error = Some(c);
        }
    }

    pub fn on_stdout_line(&mut self, line: &str) {
        if self.stdout.len() + line.len() + 1 > parse::MAX_STDOUT {
            self.stdout_capped = true;
            return;
        }
        self.stdout.extend_from_slice(line.as_bytes());
        self.stdout.push(b'\n');
        if let Some(c) = parse::error_code(line) {
            self.error = Some(c);
        } else if self.error.is_none() {
            // uiwire item 3a: a run code with its own card (an `error:` line still wins).
            if let Some(c) = parse::card_code_of_codes_line(line) {
                self.error = Some(c);
            }
        }
    }

    pub fn card(&self) -> Option<String> {
        parse::card_text(&self.stdout, &self.sens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdout_is_capped_and_errors_keep_only_the_code() {
        let mut s = Shared::new(Sensitive::default());
        for _ in 0..10_000 {
            s.on_stdout_line("x".repeat(100).as_str());
        }
        assert!(s.stdout.len() <= parse::MAX_STDOUT);
        assert!(s.stdout_capped);
        s.on_stderr_line(r"error: PACK_MISSING: C:\secret\where");
        assert_eq!(s.error.as_deref(), Some("PACK_MISSING"));
    }

    #[test]
    fn stage_change_time_moves_only_on_a_new_stage() {
        let mut s = Shared::new(Sensitive::default());
        s.on_stderr_line("[0:01] launch 1/1 scene -/2 Loading world 1%");
        let t = s.stage_changed;
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.on_stderr_line("[0:02] launch 1/1 scene -/2 Loading world 2%");
        assert_eq!(s.stage_changed, t);
        s.on_stderr_line("[0:03] launch 1/1 scene 1/2 Settling 3%");
        assert!(s.stage_changed > t);
    }
}
