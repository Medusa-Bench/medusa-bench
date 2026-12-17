// SPDX-License-Identifier: GPL-3.0-or-later
//! Process work of the sweep runner (SECV11-1, R1.2a SECV1-15, E3-1):
//! the elevation refusal, the single-instance lock, the live-game check,
//! the disk-free floor, and the one process creation: the launch tool,
//! spawned suspended into a kill-on-close Job object (no breakaway), then
//! resumed. No shell-execute fallback, no elevation prompt, no handle
//! inheritance. The tool path is built from `GetSystemDirectoryW`, never
//! from `%SystemRoot%`, `%windir%` or `PATH`. The tool gets an explicit
//! Unicode environment block copied from this process without PSModulePath,
//! so Windows PowerShell 5.1 uses its own module path (RB13).

use crate::paths::ToolCmd;
use crate::{codes, refuse, Refusal, Res};
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateMutexW, CreateProcessW, GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, ReleaseMutex, ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};

/// An owned Win32 handle, closed on drop.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: a handle this module opened and owns.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

fn wide_z(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// `<GetSystemDirectoryW()>\WindowsPowerShell\v1.0\powershell.exe`, checked
/// to exist as a file by handle.
pub fn powershell_path() -> Res<PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: sized buffer.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return refuse(codes::TOOL_FAILED, "GetSystemDirectoryW failed");
    }
    let p = PathBuf::from(OsString::from_wide(&buf[..n])).join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    match std::fs::File::open(&p).and_then(|f| f.metadata()) {
        Ok(m) if m.is_file() => Ok(p),
        _ => refuse(codes::TOOL_FAILED, "powershell.exe was not found in the system folder"),
    }
}

// ---------------------------------------------------------------- elevation

/// The token fact the elevation refusal needs (canned in tests).
pub trait Principal {
    /// `Some(true)` elevated, `Some(false)` not, `None` unknown.
    fn elevated(&self) -> Option<bool>;
}

/// This process's token.
pub struct ProcessToken;

impl Principal for ProcessToken {
    fn elevated(&self) -> Option<bool> {
        let mut tok = HANDLE::default();
        // SAFETY: pseudo-handle of this process; out-pointer valid.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.ok()?;
        let tok = Owned(tok);
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        // SAFETY: `e` has the size passed; valid token.
        let r = unsafe { GetTokenInformation(tok.0, TokenElevation, Some(&mut e as *mut _ as *mut c_void), size_of::<TOKEN_ELEVATION>() as u32, &mut len) };
        r.ok().map(|_| e.TokenIsElevated != 0)
    }
}

/// E3-1: refuse to run elevated; an unknown token state is refused too.
pub fn elevation_check(p: &dyn Principal) -> Res<()> {
    match p.elevated() {
        Some(false) => Ok(()),
        Some(true) => refuse(codes::SWEEP_ELEVATED, "mbench sweep refuses to run elevated; run it from an unelevated prompt"),
        None => refuse(codes::SWEEP_ELEVATED, "the token's elevation could not be read"),
    }
}

// ---------------------------------------------------------------- lock

/// The held sweep mutex; released and closed on drop.
pub struct Lock(Owned);

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: a mutex this thread owns.
        let _ = unsafe { ReleaseMutex((self.0).0) };
    }
}

/// SECV11-1: acquire `name` (`WAIT_ABANDONED` counts as acquired); held → `SWEEP_BUSY`.
pub fn acquire(name: &str) -> Res<Lock> {
    let w = wide_z(std::ffi::OsStr::new(name));
    // SAFETY: NUL-terminated name; default security.
    let h = Owned(unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }.map_err(|_| Refusal::new(codes::SWEEP_BUSY, "the sweep lock could not be created"))?);
    // SAFETY: valid mutex handle.
    let r = unsafe { WaitForSingleObject(h.0, 0) };
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        Ok(Lock(h))
    } else {
        refuse(codes::SWEEP_BUSY, "another mbench sweep holds the lock")
    }
}

/// Save import (F1): like [`acquire`], but waits up to `wait` for a holder to
/// let go (one bounded kernel wait, no polling); still held → `SWEEP_BUSY`.
pub fn acquire_within(name: &str, wait: Duration) -> Res<Lock> {
    let w = wide_z(std::ffi::OsStr::new(name));
    // SAFETY: NUL-terminated name; default security.
    let h = Owned(unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }.map_err(|_| Refusal::new(codes::SWEEP_BUSY, "the sweep lock could not be created"))?);
    let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: valid mutex handle; bounded wait.
    let r = unsafe { WaitForSingleObject(h.0, ms) };
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        Ok(Lock(h))
    } else {
        refuse(codes::SWEEP_BUSY, "another mbench sweep holds the lock")
    }
}

// ---------------------------------------------------------------- live game

/// Number of live processes with one of `exe_names` whose image lies below
/// `root` (equal-or-separator prefix). An image path that cannot be read
/// counts as live (fail closed). A failed process snapshot counts as
/// `usize::MAX` (V1-1F.1: through [`game_pids`], unchanged).
pub fn live_game_count(root: &Path, exe_names: &[&str]) -> usize {
    match game_pids(root, exe_names) {
        None => usize::MAX,
        Some(v) => v.len(),
    }
}

/// V1-1F.1 (SR-1F-2), read-only: the pids [`live_game_count`] counts,
/// name-matched pids whose image cannot be read included (fail closed).
/// `None` when the process snapshot fails, never an empty set.
pub fn game_pids(root: &Path, exe_names: &[&str]) -> Option<Vec<u32>> {
    // SAFETY: plain snapshot call.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return None };
    let snap = Owned(snap);
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut pids = Vec::new();
    // SAFETY: valid snapshot; sized entry.
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) }.is_ok();
    let root_s = root.to_string_lossy().into_owned();
    while ok {
        let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        let name = String::from_utf16_lossy(&e.szExeFile[..len]);
        if exe_names.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
            match image_of(e.th32ProcessID) {
                Some(img) if !crate::paths::is_under_or_eq(&img, &root_s) => {}
                _ => pids.push(e.th32ProcessID),
            }
        }
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap.0, &mut e) }.is_ok();
    }
    Some(pids)
}

/// One live process of a snapshot, for the save guard's running-game check
/// (`crate::saveguard::game_running_in`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcEntry {
    pub pid: u32,
    /// The bare exe name from the process snapshot.
    pub name: String,
    /// The image path, `None` when it cannot be read (another account, a
    /// protected process).
    pub image: Option<String>,
}

/// Save import (F2), read-only: every live process with its name and, when it
/// can be read, its image path. This process and the idle process are left
/// out; a process whose image cannot be read and that ended after the
/// snapshot is left out too. `None` when the snapshot fails (callers fail
/// closed), never an empty list.
pub fn process_list() -> Option<Vec<ProcEntry>> {
    // SAFETY: plain snapshot call.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return None };
    let snap = Owned(snap);
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut v = Vec::new();
    let me = std::process::id();
    // SAFETY: valid snapshot; sized entry.
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) }.is_ok();
    while ok {
        let pid = e.th32ProcessID;
        if pid != 0 && pid != me {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let image = image_of(pid);
            if image.is_some() || !gone(pid) {
                v.push(ProcEntry { pid, name, image });
            }
        }
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap.0, &mut e) }.is_ok();
    }
    Some(v)
}

/// DM-1 / Phase 0: the verified game pid: exactly one `exe_names` process
/// whose image could be read and lies under `root` (an unreadable image or
/// a second process is no pid: fail closed).
pub fn verified_game_pid(root: &Path, exe_names: &[&str]) -> Option<u32> {
    let v = game_pids(root, exe_names)?;
    let [pid] = v.as_slice() else { return None };
    let img = image_of(*pid)?;
    crate::paths::is_under_or_eq(&img, &root.to_string_lossy()).then_some(*pid)
}

/// The process target of one run: `exe_names` processes whose image lies under
/// `root`, plus processes whose image equals exactly one of `exact_images`
/// (a single file path, never a directory; e.g. a runner's child title exe).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameTarget {
    pub root: PathBuf,
    pub exe_names: Vec<String>,
    pub exact_images: Vec<PathBuf>,
}

/// S2b: the test-copy target: `root` and the runtime profile's exe names.
pub fn larp_target(root: &Path) -> GameTarget {
    GameTarget { root: root.to_path_buf(), exe_names: game_exe_names().into_iter().map(str::to_string).collect(), exact_images: Vec::new() }
}

fn exact_image(img: &str, exact: &[PathBuf]) -> bool {
    crate::paths::norm(img).is_some_and(|i| exact.iter().any(|p| crate::paths::norm(&p.to_string_lossy()).is_some_and(|e| e == i)))
}

impl GameTarget {
    /// The matching pids; `None` when the snapshot fails, never an empty set.
    /// An unreadable image whose process name could match is kept (fail closed).
    pub fn pids(&self) -> Option<Vec<u32>> {
        // SAFETY: plain snapshot call.
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return None };
        let snap = Owned(snap);
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut pids = Vec::new();
        // SAFETY: valid snapshot; sized entry.
        let mut ok = unsafe { Process32FirstW(snap.0, &mut e) }.is_ok();
        let root_s = self.root.to_string_lossy().into_owned();
        let exact_name = |name: &str| self.exact_images.iter().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)));
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let named = self.exe_names.iter().any(|x| x.eq_ignore_ascii_case(&name));
            if named || exact_name(&name) {
                match image_of(e.th32ProcessID) {
                    Some(img) if (named && crate::paths::is_under_or_eq(&img, &root_s)) || exact_image(&img, &self.exact_images) => pids.push(e.th32ProcessID),
                    Some(_) => {}
                    None => pids.push(e.th32ProcessID),
                }
            }
            // SAFETY: as above.
            ok = unsafe { Process32NextW(snap.0, &mut e) }.is_ok();
        }
        Some(pids)
    }

    /// Exactly one target pid whose image could be read and matches the target
    /// (an unreadable image, a second process or no match is no pid: fail closed).
    pub fn verified_pid(&self) -> Option<u32> {
        let v = self.pids()?;
        let [pid] = v.as_slice() else { return None };
        let img = image_of(*pid)?;
        let name = img.rsplit(['\\', '/']).next().unwrap_or("");
        let named = self.exe_names.iter().any(|x| x.eq_ignore_ascii_case(name));
        let root_s = self.root.to_string_lossy();
        ((named && crate::paths::is_under_or_eq(&img, &root_s)) || exact_image(&img, &self.exact_images)).then_some(*pid)
    }
}

/// The process ended after the snapshot (it can no longer be opened at all:
/// `ERROR_INVALID_PARAMETER`); any other failure is not "gone" (fail closed).
fn gone(pid: u32) -> bool {
    // SAFETY: query-only access.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => {
            drop(Owned(h));
            false
        }
        Err(e) => e.code() == windows::Win32::Foundation::ERROR_INVALID_PARAMETER.to_hresult(),
    }
}

fn image_of(pid: u32) -> Option<String> {
    // SAFETY: query-only access.
    let h = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: sized buffer; `len` in/out.
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// A job object for short helper children of the launcher (setup, wizard
/// checks, online helpers, recovery). It is never used for the benchmark run
/// itself: that job is membership-only and never kills. With `kill_on_close`
/// the job carries `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; dropping the handle or
/// calling [`HelperJob::terminate`] ends every process still in the job, so a
/// timed-out helper (or one whose launcher exited) cannot leave an orphan.
pub struct HelperJob(Owned);

impl HelperJob {
    /// Create an unnamed job; `kill_on_close` adds `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub fn new(kill_on_close: bool) -> Option<HelperJob> {
        // SAFETY: unnamed job, default security; the handle is owned by `HelperJob`.
        let h = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok()?;
        let job = Owned(h);
        if kill_on_close {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `info` has the size passed; `job.0` is a valid job handle.
            unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) }.ok()?;
        }
        Some(HelperJob(job))
    }

    /// Put `process` (a borrowed process handle) into the job.
    pub fn assign(&self, process: HANDLE) -> bool {
        // SAFETY: both handles are valid for the call.
        unsafe { AssignProcessToJobObject((self.0).0, process) }.is_ok()
    }

    /// End every process in the job now.
    pub fn terminate(&self) {
        // SAFETY: valid job handle owned by this value.
        let _ = unsafe { TerminateJobObject((self.0).0, 1) };
    }
}

/// Last-resort termination of one helper process id when it could not be put
/// into a [`HelperJob`] (for example a job-assignment error). Only for short
/// helper children, never for a benchmark run.
pub fn terminate_helper_pid(pid: u32) -> bool {
    // SAFETY: query/terminate handle opened below; closed by `Owned`.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }) else { return false };
    let h = Owned(h);
    // SAFETY: valid process handle with PROCESS_TERMINATE.
    unsafe { TerminateProcess(h.0, 1) }.is_ok()
}

/// The runtime profile's exe names.
pub fn game_exe_names() -> Vec<&'static str> {
    mbench_runtime::larp().exe_names.value.iter().map(|n| n.as_str()).collect()
}

/// Wait up to `wait` for no live game below `root`; the count left.
pub fn wait_no_game(root: &Path, wait: Duration) -> usize {
    let names = game_exe_names();
    let end = Instant::now() + wait;
    loop {
        let n = live_game_count(root, &names);
        if n == 0 || Instant::now() >= end {
            return n;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Free bytes for this user on the volume of `p`.
pub fn disk_free(p: &Path) -> Option<u64> {
    let w = wide_z(p.as_os_str());
    let mut free = 0u64;
    // SAFETY: NUL-terminated path; out-pointer valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

// ---------------------------------------------------------------- spawn

/// One argument quoted for `CommandLineToArgvW`.
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut s = String::from("\"");
    let mut bs = 0;
    for c in a.chars() {
        match c {
            '\\' => bs += 1,
            '"' => {
                s.push_str(&"\\".repeat(bs * 2 + 1));
                s.push('"');
                bs = 0;
            }
            _ => {
                s.push_str(&"\\".repeat(bs));
                s.push(c);
                bs = 0;
            }
        }
    }
    s.push_str(&"\\".repeat(bs * 2));
    s.push('"');
    s
}

/// How a tool run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<u32>,
    pub timed_out: bool,
    /// L2: ended on the caller's cancel flag (a graceful stop), not on its own.
    pub cancelled: bool,
}

/// How long [`run_tool`] waits, and what else ends it early (L2).
#[derive(Debug, Clone, Copy)]
pub struct Limit<'a> {
    pub timeout: Duration,
    /// When set to true the tool's job is torn down like on a timeout.
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
}

impl From<Duration> for Limit<'_> {
    fn from(timeout: Duration) -> Self {
        Limit { timeout, cancel: None }
    }
}

impl<'a> Limit<'a> {
    pub fn cancelled_by(timeout: Duration, cancel: &'a std::sync::atomic::AtomicBool) -> Limit<'a> {
        Limit { timeout, cancel: Some(cancel) }
    }
}

/// The one inherited variable dropped from the tool's environment: a
/// PowerShell 7 / Developer PowerShell value breaks Windows PowerShell 5.1's
/// module loading and the tool script's `Get-Acl` with it.
pub(crate) const DROP_ENV: &str = "PSModulePath";

/// A Win32 environment block (`NAME=VALUE\0...\0`, double-NUL ended) built
/// from `vars` with `drop_name` removed in any casing; entries are sorted
/// case-insensitively by name (Unicode uppercase of UTF-16 code units) as
/// `CreateProcessW` requires. Every other variable is kept unchanged.
pub(crate) fn env_block_without<I>(vars: I, drop_name: &str) -> Vec<u16>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    let mut entries: Vec<(Vec<u16>, Vec<u16>)> = Vec::new();
    for (key, val) in vars {
        let name = key.to_string_lossy();
        if name.eq_ignore_ascii_case(drop_name) {
            continue;
        }
        let sort_key: Vec<u16> = name.to_uppercase().encode_utf16().collect();
        let mut entry: Vec<u16> = key.encode_wide().collect();
        entry.push(u16::from(b'='));
        entry.extend(val.encode_wide());
        entries.push((sort_key, entry));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block = Vec::new();
    for (_, entry) in entries {
        block.extend(entry);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// The environment block this process passes to the launch tool.
fn tool_env_block() -> Vec<u16> {
    env_block_without(std::env::vars_os(), DROP_ENV)
}

/// Spawn the tool with `args` after its fixed args, suspended, into a
/// kill-on-close Job object, then resume it; wait up to `timeout`. On a
/// timeout the whole job is terminated. After any exit the job is
/// terminated too (no in-job descendant survives), then closed.
pub fn run_tool<'a>(tool: &ToolCmd, args: &[String], limit: impl Into<Limit<'a>>) -> Res<Exit> {
    let limit = limit.into();
    let timeout = limit.timeout;
    let fail = |w: &str| Refusal::new(codes::TOOL_FAILED, w.to_string());
    // SAFETY: unnamed job, default security.
    let job = Owned(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|_| fail("job"))?);
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: struct of the size passed; valid job handle.
    unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) }.map_err(|_| fail("job limits"))?;
    // P1-5: a production tool command re-checks the script identity right
    // before the spawn, so a swap of `tools` or the script after the builder
    // ran is refused (TOOL_FAILED, no process).
    if let Some(root) = &tool.app_root {
        crate::paths::check_tool_script(root, &tool.script)?;
    }
    let mut cmd = quote_arg(&tool.exe.to_string_lossy());
    for a in tool.args.iter().chain(args) {
        cmd.push(' ');
        cmd.push_str(&quote_arg(a));
    }
    let app = wide_z(tool.exe.as_os_str());
    let mut cmd_w: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
    let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    // RB13: the environment block stays alive for the call and is Unicode.
    let env_block = tool_env_block();
    // SAFETY: every pointer refers to a live local; the command line is mutable.
    unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(cmd_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env_block.as_ptr() as *const c_void),
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    }
    .map_err(|_| fail("the launch tool could not be started"))?;
    let process = Owned(pi.hProcess);
    let thread = Owned(pi.hThread);
    // SAFETY: valid job and suspended process handles.
    if unsafe { AssignProcessToJobObject(job.0, process.0) }.is_err() {
        // SAFETY: valid process handle.
        let _ = unsafe { TerminateProcess(process.0, 1) };
        return Err(fail("the tool could not be put in the job"));
    }
    // SAFETY: valid thread handle of the suspended child.
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        // SAFETY: valid job handle.
        let _ = unsafe { TerminateJobObject(job.0, 1) };
        return Err(fail("resume failed"));
    }
    drop(thread);
    let end = Instant::now() + timeout;
    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        // SAFETY: valid process handle.
        if unsafe { WaitForSingleObject(process.0, 200) } == WAIT_OBJECT_0 {
            break;
        }
        if limit.cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst)) {
            cancelled = true;
            break;
        }
        if Instant::now() >= end {
            timed_out = true;
            break;
        }
    }
    // SAFETY: valid job handle; kills the tool (on a timeout) and every
    // remaining in-job descendant.
    let _ = unsafe { TerminateJobObject(job.0, 1) };
    // SAFETY: valid process handle.
    let _ = unsafe { WaitForSingleObject(process.0, 5000) };
    let mut code = 0u32;
    // SAFETY: valid process handle; out-pointer valid.
    let got = unsafe { GetExitCodeProcess(process.0, &mut code) }.is_ok();
    Ok(Exit { code: (got && !timed_out && !cancelled).then_some(code), timed_out, cancelled })
}
