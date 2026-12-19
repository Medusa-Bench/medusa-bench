// SPDX-License-Identifier: GPL-3.0-or-later
//! The update notice at the bottom left of the launcher window (beside the
//! version) and the same words on the System > This PC card. Pure: the
//! launcher hands in its update state, this decides the words and the one
//! button.

use crate::spawn::UpdateCheck;

/// What the notice shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nothing to say (not checked, up to date, or a background check failed).
    Hidden,
    /// Automatic checks are turned off (`MBENCH_NO_UPDATE_CHECK=1`).
    Off,
    /// A newer version can be installed here with one click.
    Available,
    /// A newer version exists but must be installed by hand (folder not
    /// writable, not a release folder, or no signed update information).
    Manual,
    /// Downloading and checking the update.
    Downloading,
    /// Checked and waiting in the release folder; a restart installs it.
    Ready,
    /// The helper was started and the launcher is closing.
    Restarting,
    /// The last update step did not work.
    Failed,
    /// The update was installed (shown once after the restart).
    Updated,
}

/// The one button of the notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    UpdateNow,
    Restart,
    OpenReleases,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub phase: Phase,
    /// The short words beside the version.
    pub text: String,
    /// One plain sentence with more detail (tooltip and System card).
    pub detail: String,
    /// `(element id, label, action)`.
    pub button: Option<(&'static str, &'static str, Action)>,
}

/// The launcher's update state, as the notice needs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub checks_off: bool,
    pub answer: Option<&'a UpdateCheck>,
    pub preparing: bool,
    /// The version staged and ready.
    pub ready: Option<&'a str>,
    pub restarting: bool,
    /// `(plain sentence, offer the releases page)`.
    pub failed: Option<(&'a str, bool)>,
    /// The version just installed.
    pub updated: Option<&'a str>,
}

/// `0.1.2` from `0.1.2` or `v0.1.2`, printable ASCII only, bounded.
pub fn plain_version(s: &str) -> String {
    s.trim().trim_start_matches('v').chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).take(32).collect()
}

fn notice(phase: Phase, text: String, detail: &str, button: Option<(&'static str, &'static str, Action)>) -> Notice {
    Notice { phase, text, detail: detail.to_string(), button }
}

const RELEASES: (&str, &str, Action) = ("foot-update-releases", "Open releases page", Action::OpenReleases);

/// The notice for one state. Order: restarting, downloading, failed, ready,
/// available, updated, checks off, nothing.
pub fn decide(i: &Inputs) -> Notice {
    let latest = i.answer.filter(|a| a.ok && a.available).map(|a| plain_version(&a.latest)).filter(|v| !v.is_empty());
    if i.restarting {
        return notice(Phase::Restarting, "Restarting to update...".into(), "Medusa Bench closes, installs the update and opens again.", None);
    }
    if i.preparing {
        let v = latest.clone().or_else(|| i.ready.map(plain_version)).unwrap_or_default();
        let text = if v.is_empty() { "Downloading the update...".to_string() } else { format!("Downloading update {v}...") };
        return notice(Phase::Downloading, text, "The update is downloaded and checked against its signature. Nothing is changed until Medusa Bench restarts.", None);
    }
    if let Some((sentence, manual)) = i.failed {
        let button = if manual { Some(RELEASES) } else { Some(("foot-update-retry", "Try again", Action::UpdateNow)) };
        return notice(Phase::Failed, "Update not installed".into(), sentence, button);
    }
    if let Some(v) = i.ready.map(plain_version).filter(|v| !v.is_empty()) {
        return notice(Phase::Ready, format!("Update {v} is ready"), "Medusa Bench closes, installs the update and opens again. Your results and settings stay as they are.", Some(("foot-update-restart", "Restart to update", Action::Restart)));
    }
    if let (Some(v), Some(a)) = (latest, i.answer) {
        if a.manual {
            return notice(Phase::Manual, format!("Update {v} available"), manual_sentence(&a.manual_reason), Some(RELEASES));
        }
        return notice(Phase::Available, format!("Update {v} available"), "Downloads the new version, checks it and restarts Medusa Bench. Your results and settings stay as they are.", Some(("foot-update-now", "Update now", Action::UpdateNow)));
    }
    if let Some(v) = i.updated.map(plain_version).filter(|v| !v.is_empty()) {
        return notice(Phase::Updated, format!("Updated to {v}"), "The update was installed. The previous version is kept in the .update folder.", None);
    }
    if i.checks_off {
        return notice(Phase::Off, "Update checks are off".into(), "Automatic update checks are turned off (MBENCH_NO_UPDATE_CHECK=1). Press Check for updates on System > This PC to check now.", None);
    }
    notice(Phase::Hidden, String::new(), "", None)
}

/// Why an available update must be installed by hand.
pub fn manual_sentence(reason: &str) -> &'static str {
    match reason {
        "UPDATE_NOT_WRITABLE" => "Your Windows account cannot change the Medusa Bench folder, so this update cannot install itself. Download it from the releases page and extract it into a folder you own.",
        "UPDATE_NOT_INSTALLED" => "This copy is not a release folder, so it cannot update itself. Download the new version from the releases page.",
        _ => "This update is installed by hand: download it from the releases page and extract it into a new, empty folder.",
    }
}

/// The plain sentence for a failed update step, and whether the releases
/// page is the way forward (instead of trying again). The helper's own text
/// is never shown.
pub fn failure(code: &str) -> (&'static str, bool) {
    match code {
        "UPDATE_NOT_WRITABLE" => (manual_sentence("UPDATE_NOT_WRITABLE"), true),
        "UPDATE_NOT_INSTALLED" => (manual_sentence("UPDATE_NOT_INSTALLED"), true),
        "UPDATE_NOT_AVAILABLE" | "UPDATE_UNSIGNED" => (manual_sentence(""), true),
        "UPDATE_SIGNATURE_INVALID" => ("The update is not signed by the Medusa Bench release key, so it was not installed. Try again later.", false),
        "UPDATE_ZIP_MISMATCH" | "UPDATE_ZIP_INVALID" | "UPDATE_FILE_MISMATCH" | "FETCH_HASH_MISMATCH" | "FETCH_SIZE_MISMATCH" => ("The download did not match the signed release, so nothing was installed. Try again later.", false),
        "UPDATE_ROLLBACK" | "UPDATE_NOT_NEWER" => ("The update information is not newer than this version, so nothing was installed.", false),
        "UPDATE_BUSY" => ("A Medusa Bench program or a game is still running, so the update was not installed. Close it and try again.", false),
        "UPDATE_SWITCH_FAILED" | "UPDATE_ROLLBACK_FAILED" => ("The program files could not be replaced (a file was in use), so the previous version was kept. Close every Medusa Bench window and try again.", false),
        "UPDATE_WRITE_FAILED" => ("The update could not be written into the Medusa Bench folder (the disk may be full). Nothing was changed.", false),
        "UPDATE_STATE_INVALID" => ("The update record in your user data folder (mbench\\update\\state.json) cannot be read. Delete that file and try again.", false),
        "FETCH_HTTP_FAILED" | "FETCH_TOO_LARGE" | "FETCH_TIMEOUT" => ("The download could not finish. Check your internet connection and try again.", false),
        "UPDATE_HELPER_MISSING" | "FETCH_HELPER_MISSING" => ("The online helper (mbench-fetch.exe) is missing from the app folder, so the update cannot be downloaded. Download it from the releases page.", true),
        "UPDATE_RUN_ACTIVE" => ("A benchmark is running. The update can be installed when it has finished.", false),
        _ => ("The update could not be installed. Try again, or download it from the releases page.", true),
    }
}

/// The helper's last result line (`OK <version>` / `REFUSED <CODE>: ...`):
/// the version installed, or the failure.
pub fn last_result(line: &str) -> Result<String, (&'static str, bool)> {
    if let Some(v) = line.strip_prefix("OK ") {
        let v = plain_version(v);
        if !v.is_empty() {
            return Ok(v);
        }
    }
    let code: String = line.strip_prefix("REFUSED ").and_then(|r| r.split_once(':')).map(|(c, _)| c).unwrap_or("").chars().filter(|c| c.is_ascii_uppercase() || *c == '_').take(40).collect();
    Err(failure(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avail(manual: bool, reason: &str) -> UpdateCheck {
        UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.1.2".into(), available: true, manual, manual_reason: reason.into(), ..Default::default() }
    }

    #[test]
    fn every_phase_has_plain_words_and_the_right_button() {
        let up = UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.1.1".into(), ..Default::default() };
        let failed_check = UpdateCheck { ok: false, code: "FETCH_HTTP_FAILED".into(), ..Default::default() };
        let a = avail(false, "");
        let m = avail(true, "UPDATE_NOT_WRITABLE");
        // None: not checked, up to date, a failed background check.
        for ans in [None, Some(&up), Some(&failed_check)] {
            let n = decide(&Inputs { answer: ans, ..Default::default() });
            assert_eq!((n.phase, n.text.as_str(), n.button), (Phase::Hidden, "", None));
        }
        // Checks off.
        let n = decide(&Inputs { checks_off: true, ..Default::default() });
        assert_eq!((n.phase, n.text.as_str(), n.button), (Phase::Off, "Update checks are off", None));
        // Available.
        let n = decide(&Inputs { answer: Some(&a), ..Default::default() });
        assert_eq!((n.phase, n.text.as_str()), (Phase::Available, "Update 0.1.2 available"));
        assert_eq!(n.button, Some(("foot-update-now", "Update now", Action::UpdateNow)));
        // Manual (folder not writable): the releases page, with the reason.
        let n = decide(&Inputs { answer: Some(&m), ..Default::default() });
        assert_eq!((n.phase, n.button.map(|b| b.2)), (Phase::Manual, Some(Action::OpenReleases)));
        assert!(n.detail.contains("cannot change the Medusa Bench folder"));
        // Downloading.
        let n = decide(&Inputs { answer: Some(&a), preparing: true, ..Default::default() });
        assert_eq!((n.phase, n.text.as_str(), n.button), (Phase::Downloading, "Downloading update 0.1.2...", None));
        // Ready to restart.
        let n = decide(&Inputs { answer: Some(&a), ready: Some("0.1.2"), ..Default::default() });
        assert_eq!((n.phase, n.text.as_str()), (Phase::Ready, "Update 0.1.2 is ready"));
        assert_eq!(n.button, Some(("foot-update-restart", "Restart to update", Action::Restart)));
        // Restarting.
        let n = decide(&Inputs { answer: Some(&a), ready: Some("0.1.2"), restarting: true, ..Default::default() });
        assert_eq!((n.phase, n.button), (Phase::Restarting, None));
        // Failed: try again, or the releases page when that is the only way.
        let (s, manual) = failure("FETCH_HTTP_FAILED");
        let n = decide(&Inputs { answer: Some(&a), failed: Some((s, manual)), ..Default::default() });
        assert_eq!((n.phase, n.text.as_str(), n.button.map(|b| b.2)), (Phase::Failed, "Update not installed", Some(Action::UpdateNow)));
        assert!(n.detail.contains("internet connection"));
        let (s, manual) = failure("UPDATE_NOT_WRITABLE");
        let n = decide(&Inputs { answer: Some(&a), failed: Some((s, manual)), ..Default::default() });
        assert_eq!(n.button.map(|b| b.2), Some(Action::OpenReleases));
        // Updated (shown once after the restart).
        let n = decide(&Inputs { updated: Some("0.1.2"), ..Default::default() });
        assert_eq!((n.phase, n.text.as_str(), n.button), (Phase::Updated, "Updated to 0.1.2", None));
        // Checks off still shows a staged update.
        let n = decide(&Inputs { checks_off: true, ready: Some("0.1.2"), ..Default::default() });
        assert_eq!(n.phase, Phase::Ready);
    }

    #[test]
    fn words_are_short_and_plain() {
        for code in ["UPDATE_NOT_WRITABLE", "UPDATE_SIGNATURE_INVALID", "UPDATE_ZIP_MISMATCH", "UPDATE_BUSY", "UPDATE_SWITCH_FAILED", "FETCH_HTTP_FAILED", "WHATEVER"] {
            let (s, _) = failure(code);
            assert!(s.is_ascii() && s.ends_with('.') && !s.contains("REFUSED") && !s.contains(code), "{code}: {s}");
        }
        assert_eq!(plain_version("v0.1.2"), "0.1.2");
        assert!(plain_version("0.1.2 <b>x</b>\u{1b}").chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
        assert_eq!(last_result("OK 0.1.2"), Ok("0.1.2".to_string()));
        assert_eq!(last_result("REFUSED UPDATE_BUSY: Something."), Err(failure("UPDATE_BUSY")));
        assert_eq!(last_result("garbage"), Err(failure("")));
    }
}
