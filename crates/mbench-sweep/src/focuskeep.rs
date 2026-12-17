// SPDX-License-Identifier: GPL-3.0-or-later
//! Foreground diagnostics and the focus keeper: when a Windows shell surface
//! (Start menu, search, shell experience host) sits over the game during a
//! run, bring the verified game window forward; only if that fails send one
//! `VK_ESCAPE` while that host is still foreground. The explorer shell
//! itself (taskbar, desktop) is rescued the same key-free way, never with a
//! key; explorer file windows and any other foreground app
//! is left alone (the user may be using it; FOCUS_LOST stays honest). Our own
//! console/terminal host is re-asserted over like a shell host (never keyed);
//! the launch-moment grab (any holder, bounded) lives in the caller.
//!
//! The pure decision ([`classify`], [`decide`], [`RateLimit`]) is tested
//! without a desktop. Only image names from a fixed allow-list leave this
//! module; no title, path or handle is kept.

use std::time::{Duration, Instant};

/// The foreground owner's class, from its image name only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    StartMenu,
    Search,
    ShellExperience,
    /// An explorer.exe file window (`CabinetWClass`) or any other explorer window: never acted on.
    Explorer,
    /// The explorer shell: the taskbar or the desktop. Brought-forward over, never keyed.
    ExplorerShell,
    /// Our own console or terminal host (the window the run was started from): re-asserted over.
    Console,
    /// A foreground window whose process name cannot be read (e.g. elevated):
    /// distinct from "no foreground window"; brought-forward over, never keyed.
    Unreadable,
    /// Known game-overlay hosts (Steam, Xbox Game Bar, NVIDIA, Discord and
    /// similar overlays): actionable and logged under their own key.
    SteamOverlay,
    GameBar,
    NvidiaOverlay,
    Discord,
    OverlayHost,
    Other,
}

impl Owner {
    /// The counter key (closed set).
    pub fn key(self) -> &'static str {
        match self {
            Owner::StartMenu => "StartMenuExperienceHost",
            Owner::Search => "SearchHost",
            Owner::ShellExperience => "ShellExperienceHost",
            Owner::Explorer => "explorer",
            Owner::ExplorerShell => "explorer_shell",
            Owner::Console => "console",
            Owner::Unreadable => "unreadable",
            Owner::SteamOverlay => "steam_overlay",
            Owner::GameBar => "gamebar",
            Owner::NvidiaOverlay => "nvidia_overlay",
            Owner::Discord => "discord",
            Owner::OverlayHost => "overlay_host",
            Owner::Other => "other",
        }
    }

    /// The three shell hosts, the explorer shell (taskbar, desktop), our own
    /// terminal, unreadable foreground windows and known overlay hosts may be
    /// brought-forward over; explorer file windows and other apps never.
    pub fn actionable(self) -> bool {
        matches!(
            self,
            Owner::StartMenu
                | Owner::Search
                | Owner::ShellExperience
                | Owner::ExplorerShell
                | Owner::Console
                | Owner::Unreadable
                | Owner::SteamOverlay
                | Owner::GameBar
                | Owner::NvidiaOverlay
                | Owner::Discord
                | Owner::OverlayHost
        )
    }

    /// Only the three shell hosts may be sent the last-resort `VK_ESCAPE`.
    pub fn escape_ok(self) -> bool {
        matches!(self, Owner::StartMenu | Owner::Search | Owner::ShellExperience)
    }
}

/// The suffix `foreground_owner` puts on `explorer.exe` when the foreground
/// window is the shell's own (see [`shell_window_class`]).
pub const SHELL_TAG: &str = "#shell";

/// Pure: whether a top-level window class is the explorer shell: the taskbar
/// (`Shell_TrayWnd`, `Shell_SecondaryTrayWnd`) or the desktop (`Progman`,
/// `WorkerW`). File windows (`CabinetWClass`) and everything else are not.
pub fn shell_window_class(class: &str) -> bool {
    matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW")
}

pub fn classify(image_name: &str) -> Owner {
    match image_name.to_ascii_lowercase().as_str() {
        "" => Owner::Unreadable,
        "explorer.exe#shell" => Owner::ExplorerShell,
        "startmenuexperiencehost.exe" => Owner::StartMenu,
        "searchhost.exe" => Owner::Search,
        "shellexperiencehost.exe" => Owner::ShellExperience,
        "explorer.exe" => Owner::Explorer,
        "windowsterminal.exe" | "openconsole.exe" | "conhost.exe" | "cmd.exe" | "powershell.exe" | "pwsh.exe" => Owner::Console,
        "steamwebhelper.exe" => Owner::SteamOverlay,
        "gamebar.exe" | "xboxgamebar.exe" | "gamebarftserver.exe" => Owner::GameBar,
        "nvidia overlay.exe" | "nvidia share.exe" | "nvsphelper64.exe" => Owner::NvidiaOverlay,
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => Owner::Discord,
        "overwolf.exe" | "overwolfbrowser.exe" | "rtss.exe" | "msiafterburner.exe" => Owner::OverlayHost,
        _ => Owner::Other,
    }
}

/// What one poll decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The game (or nothing) is foreground.
    Fine,
    /// Not the game; counted, not acted on.
    Count(Owner),
    /// Counted and the keeper should act now.
    Act(Owner),
}

/// Pure: `fg` is the foreground window's (pid, image name), if any.
pub fn decide(game_pid: Option<u32>, fg: Option<(u32, &str)>, limit: &mut RateLimit, now: Instant) -> Decision {
    let Some((pid, name)) = fg else { return Decision::Fine };
    if Some(pid) == game_pid {
        return Decision::Fine;
    }
    let o = classify(name);
    if o.actionable() && game_pid.is_some() && limit.allow(now) {
        Decision::Act(o)
    } else {
        Decision::Count(o)
    }
}

/// At most one action per `gap`.
#[derive(Debug, Clone, Copy)]
pub struct RateLimit {
    gap: Duration,
    last: Option<Instant>,
}

impl RateLimit {
    pub fn new(gap: Duration) -> RateLimit {
        RateLimit { gap, last: None }
    }
    pub fn allow(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|l| now.saturating_duration_since(l) < self.gap) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

pub const ACT_GAP: Duration = Duration::from_secs(2);

/// The foreground window's owner: (pid, image file name).
pub fn foreground_owner() -> Option<(u32, String)> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: query-only calls; the process handle is closed before return.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            // No foreground window at all (distinct from an unreadable one below).
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 {
            return Some((0, String::new()));
        }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // The foreground window exists but its process cannot be opened
            // (e.g. elevated): an empty name marks it unreadable, not absent.
            return Some((pid, String::new()));
        };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return Some((pid, String::new()));
        }
        let full = String::from_utf16_lossy(&buf[..n as usize]);
        let mut name = full.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        if name.eq_ignore_ascii_case("explorer.exe") {
            let mut cls = [0u16; 64];
            let len = GetClassNameW(fg, &mut cls);
            if len > 0 && shell_window_class(&String::from_utf16_lossy(&cls[..len as usize])) {
                name.push_str(SHELL_TAG);
            }
        }
        Some((pid, name))
    }
}

/// LF2-3: the advisory when an administrator (higher-integrity) window holds
/// the foreground: Windows refuses to bring the game in front of it.
pub const FOCUS_BLOCKED_ELEVATED: &str = "FOCUS_BLOCKED_ELEVATED";
/// LF2-3: the plain message of [`FOCUS_BLOCKED_ELEVATED`].
pub const FOCUS_BLOCKED_ELEVATED_MESSAGE: &str = "An administrator window is in front of the game. Minimise it and run again.";

/// LF2-3, pure: is the foreground owner above us? `fg` and `own` are the
/// mandatory integrity RIDs (`None` = the token could not be read);
/// `denied` = the owner's token was refused to us (a higher-integrity
/// process denies its token to a lower one). Unknown is never "higher".
pub fn integrity_higher(fg: Option<u32>, own: Option<u32>, denied: bool) -> bool {
    match (fg, own) {
        (Some(f), Some(o)) => f > o,
        (None, _) => denied,
        _ => false,
    }
}

/// The mandatory integrity RID of a token (`None` on a failed read).
fn token_integrity(token: windows::Win32::Foundation::HANDLE) -> Option<u32> {
    use windows::Win32::Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL};
    let mut buf = [0u64; 16];
    let mut len = 0u32;
    // SAFETY: an aligned, sized buffer; `len` out; a valid token handle with TOKEN_QUERY.
    unsafe { GetTokenInformation(token, TokenIntegrityLevel, Some(buf.as_mut_ptr().cast()), std::mem::size_of_val(&buf) as u32, &mut len) }.ok()?;
    // SAFETY: on success the buffer starts with a TOKEN_MANDATORY_LABEL whose SID points into it.
    unsafe {
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        if sid.0.is_null() {
            return None;
        }
        let n = *GetSidSubAuthorityCount(sid);
        if n == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, u32::from(n) - 1))
    }
}

/// LF2-3: does `pid` (the foreground owner) run at a higher integrity level
/// than this process, or refuse its token to us for that reason? Query-only;
/// asks for no privilege. A process that is gone or cannot be opened at all
/// is not called higher.
pub fn owner_above_us(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    let own = {
        let mut t = HANDLE::default();
        // SAFETY: the pseudo handle of this process; the token is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) }.is_ok() {
            let r = token_integrity(t);
            // SAFETY: opened above, closed once.
            let _ = unsafe { CloseHandle(t) };
            r
        } else {
            None
        }
    };
    // SAFETY: query-only access; the handle is closed below.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
    let mut t = HANDLE::default();
    // SAFETY: a valid process handle; the token is closed below.
    let (fg, denied) = match unsafe { OpenProcessToken(h, TOKEN_QUERY, &mut t) } {
        Ok(()) => {
            let r = token_integrity(t);
            // SAFETY: opened above, closed once.
            let _ = unsafe { CloseHandle(t) };
            (r, false)
        }
        Err(e) => (None, e.code() == ERROR_ACCESS_DENIED.to_hresult()),
    };
    // SAFETY: opened above, closed once.
    let _ = unsafe { CloseHandle(h) };
    integrity_higher(fg, own, denied)
}

struct Find {
    pid: u32,
    hwnd: Option<windows::Win32::Foundation::HWND>,
}

unsafe extern "system" fn find_cb(hwnd: windows::Win32::Foundation::HWND, lp: windows::Win32::Foundation::LPARAM) -> windows::core::BOOL {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW};
    // SAFETY: `lp` is the `&mut Find` of `game_hwnd`'s synchronous enumeration.
    let f = unsafe { &mut *(lp.0 as *mut Find) };
    let mut pid = 0u32;
    // SAFETY: query-only calls.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let aux = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 || GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        if pid == f.pid && IsWindowVisible(hwnd).as_bool() && !aux && f.hwnd.is_none() {
            f.hwnd = Some(hwnd);
        }
    }
    windows::core::BOOL(1)
}

/// Bring the game's first visible top-level window forward without keys:
/// attach to the foreground thread's input queue, then `SetForegroundWindow`
/// + `BringWindowToTop`. Returns whether the game is foreground afterwards.
pub fn bring_game_forward(game_pid: u32) -> bool {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    let mut f = Find { pid: game_pid, hwnd: None };
    // SAFETY: synchronous enumeration with `f` outliving the call; the other
    // calls act on handles just obtained (failures are tolerated).
    unsafe {
        let _ = EnumWindows(Some(find_cb), LPARAM(&mut f as *mut Find as isize));
        let Some(game) = f.hwnd else { return false };
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        if IsIconic(game).as_bool() {
            let _ = ShowWindow(game, SW_RESTORE);
        }
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(game);
        let _ = SetForegroundWindow(game);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        if GetForegroundWindow() == game {
            return true;
        }
        // The foreground lock refused: a bare Alt tap (no other key) lets this process take the foreground.
        alt_tap();
        let _ = SetForegroundWindow(game);
        GetForegroundWindow() == game
    }
}

/// A bare Alt press and release (the foreground-lock workaround).
fn alt_tap() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    // SAFETY: two plain key events.
    unsafe {
        keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

/// One `VK_ESCAPE` press and release (last resort, only while a shell host is foreground).
pub fn send_escape() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYBD_EVENT_FLAGS, VK_ESCAPE};
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_ESCAPE, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    // SAFETY: a well-formed two-element INPUT array.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_allow_list() {
        assert_eq!(classify("StartMenuExperienceHost.exe"), Owner::StartMenu);
        assert_eq!(classify("searchhost.exe"), Owner::Search);
        assert_eq!(classify("ShellExperienceHost.exe"), Owner::ShellExperience);
        assert_eq!(classify("explorer.exe"), Owner::Explorer);
        assert_eq!(classify("chrome.exe"), Owner::Other);
        assert_eq!(classify(""), Owner::Unreadable, "a foreground window with an unreadable process is distinct");
        assert_eq!(classify("WindowsTerminal.exe"), Owner::Console);
        assert_eq!(classify("pwsh.exe"), Owner::Console);
        assert!(Owner::Console.actionable() && !Owner::Console.escape_ok());
        // Known overlay hosts are actionable and logged under distinct keys.
        for (name, o, key) in [
            ("steamwebhelper.exe", Owner::SteamOverlay, "steam_overlay"),
            ("GameBar.exe", Owner::GameBar, "gamebar"),
            ("NVIDIA Overlay.exe", Owner::NvidiaOverlay, "nvidia_overlay"),
            ("Discord.exe", Owner::Discord, "discord"),
            ("Overwolf.exe", Owner::OverlayHost, "overlay_host"),
        ] {
            assert_eq!(classify(name), o, "{name}");
            assert_eq!(o.key(), key);
            assert!(o.actionable() && !o.escape_ok(), "{name}");
        }
        assert!(Owner::Unreadable.actionable() && !Owner::Unreadable.escape_ok());
        assert_eq!(Owner::Unreadable.key(), "unreadable");
    }

    #[test]
    fn shell_classes_are_taskbar_and_desktop_only() {
        for c in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"] {
            assert!(shell_window_class(c), "{c}");
        }
        for c in ["CabinetWClass", "ExploreWClass", "#32770", "Chrome_WidgetWin_1", "", "shell_traywnd"] {
            assert!(!shell_window_class(c), "{c}");
        }
    }

    #[test]
    fn explorer_shell_is_rescued_but_never_keyed_and_file_windows_never_acted_on() {
        assert_eq!(classify("explorer.exe#shell"), Owner::ExplorerShell);
        assert_eq!(classify("Explorer.EXE#shell"), Owner::ExplorerShell);
        assert!(Owner::ExplorerShell.actionable() && !Owner::ExplorerShell.escape_ok());
        assert!(!Owner::Explorer.actionable() && !Owner::Other.actionable());
        // A tag on another image is just another app.
        assert_eq!(classify("chrome.exe#shell"), Owner::Other);
        let now = Instant::now();
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(Some(10), Some((99, "explorer.exe#shell")), &mut l, now), Decision::Act(Owner::ExplorerShell));
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(Some(10), Some((99, "explorer.exe")), &mut l, now), Decision::Count(Owner::Explorer));
        for o in [Owner::StartMenu, Owner::Search, Owner::ShellExperience] {
            assert!(o.escape_ok());
        }
    }

    #[test]
    fn only_shell_hosts_are_acted_on() {
        let now = Instant::now();
        for (name, acts) in [
            ("StartMenuExperienceHost.exe", true),
            ("SearchHost.exe", true),
            ("ShellExperienceHost.exe", true),
            ("explorer.exe", false),
            ("chrome.exe", false),
            ("", true),
            ("steamwebhelper.exe", true),
            ("GameBar.exe", true),
            ("NVIDIA Overlay.exe", true),
            ("Discord.exe", true),
        ] {
            let mut l = RateLimit::new(ACT_GAP);
            let d = decide(Some(10), Some((99, name)), &mut l, now);
            assert_eq!(matches!(d, Decision::Act(_)), acts, "{name}");
            assert!(matches!(d, Decision::Act(_) | Decision::Count(_)));
        }
        // An unreadable foreground window is actionable as its own class when the game pid is known.
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(Some(10), Some((99, "")), &mut l, now), Decision::Act(Owner::Unreadable));
        // No foreground window at all is distinct: nothing to act on.
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(Some(10), None, &mut l, now), Decision::Fine);
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(None, Some((99, "")), &mut l, now), Decision::Count(Owner::Unreadable));
    }

    #[test]
    fn game_foreground_or_no_pid_never_acts() {
        let now = Instant::now();
        let mut l = RateLimit::new(ACT_GAP);
        assert_eq!(decide(Some(10), Some((10, "StartMenuExperienceHost.exe")), &mut l, now), Decision::Fine);
        assert_eq!(decide(Some(10), None, &mut l, now), Decision::Fine);
        // Unverified game pid: count, never act.
        assert_eq!(decide(None, Some((99, "SearchHost.exe")), &mut l, now), Decision::Count(Owner::Search));
    }

    #[test]
    fn rate_limited_to_one_per_two_seconds() {
        let t0 = Instant::now();
        let mut l = RateLimit::new(ACT_GAP);
        let fg = Some((99, "StartMenuExperienceHost.exe"));
        assert_eq!(decide(Some(10), fg, &mut l, t0), Decision::Act(Owner::StartMenu));
        assert_eq!(decide(Some(10), fg, &mut l, t0 + Duration::from_millis(1900)), Decision::Count(Owner::StartMenu));
        assert_eq!(decide(Some(10), fg, &mut l, t0 + Duration::from_millis(2000)), Decision::Act(Owner::StartMenu));
    }

    #[test]
    fn elevated_owner_rule() {
        // Medium (0x2000) under high (0x3000): higher. Equal or lower: not.
        assert!(integrity_higher(Some(0x3000), Some(0x2000), false));
        assert!(!integrity_higher(Some(0x2000), Some(0x2000), false));
        assert!(!integrity_higher(Some(0x2000), Some(0x3000), false));
        // The token refused for access: higher; unknown otherwise.
        assert!(integrity_higher(None, Some(0x2000), true));
        assert!(!integrity_higher(None, Some(0x2000), false));
        assert!(!integrity_higher(Some(0x3000), None, false));
        // Live: this process is never above itself; pid 0 is never above.
        assert!(!owner_above_us(std::process::id()));
        assert!(!owner_above_us(0));
        assert!(FOCUS_BLOCKED_ELEVATED_MESSAGE.contains("administrator window"));
    }

    #[test]
    fn live_foreground_query_does_not_panic() {
        let _ = foreground_owner();
    }
}
