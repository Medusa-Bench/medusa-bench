// SPDX-License-Identifier: GPL-3.0-or-later
//! §4.3 / SEC5-6: the only module of mbench that creates a process (gate
//! S5-14b). Raw `CreateProcessW` (std `Command` cannot restrict inherited
//! handles or set a mitigation policy):
//!
//! - `lpApplicationName` = the verified exe's final path (no search), command
//!   line from [`cmd::command_line`] (SEC5-7 ASCII rule on every element);
//! - `CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT |
//!   EXTENDED_STARTUPINFO_PRESENT | CREATE_NEW_PROCESS_GROUP`;
//! - `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` = exactly {stdin `NUL`, stdout and
//!   stderr pipe write ends}; nothing else of mbench is inheritable into it;
//! - `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` = image load prefer-System32,
//!   no remote images, no low-label images (all always-on); refused by the OS
//!   → `PM_MITIGATION_UNAVAILABLE`, never silently dropped;
//! - environment = `SystemDrive`, `SystemRoot`, `TEMP`, `TMP`, `windir` only
//!   (`SystemRoot`/`windir` from `GetSystemWindowsDirectoryW`, `TEMP`/`TMP` =
//!   the staging folder); CWD = System32 (SEC5-3b);
//! - order: create suspended → assign to the job (fail: terminate,
//!   `PM_JOB_FAILED`) → `QueryFullProcessImageNameW` must equal the expected
//!   image (else terminate, `PM_IMAGE_SWAPPED`) → `ResumeThread`;
//! - job: kill-on-close, die-on-unhandled-exception, `ActiveProcessLimit = 1`,
//!   1 GiB process memory. If mbench dies, the child dies.
//!
//! stdout / stderr are read on two threads into 64 KiB capped buffers. They
//! are private: callers only match fixed substrings and never print them.
//! In stdout mode ([`spawn_streaming`]) the stdout thread also hands every
//! chunk to a [`Sink`], which writes `capture.csv` (see `crate::stream`); the
//! wait gives it the same grace as the readers, and an unfinished writer is
//! reported as such ([`SinkOut::finished`] false) and told to stop writing.
//! A console control handler (CTRL_C / CTRL_BREAK / CTRL_CLOSE) terminates the
//! job and stops this run's own ETW session, then lets the default handler run.

use crate::cmd::{self, CmdErr};
use crate::etw::{self, SessionName};
use crate::locate::VerifiedExe;
use crate::stream::{Sink, SinkOut};
use std::ffi::{c_void, OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{SetHandleInformation, ERROR_ELEVATION_REQUIRED, ERROR_INVALID_PARAMETER, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList, QueryFullProcessImageNameW, ResumeThread,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

/// winnt.h `PROCESS_CREATION_MITIGATION_POLICY_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON`.
const MIT_NO_REMOTE: u64 = 1 << 52;
/// winnt.h `PROCESS_CREATION_MITIGATION_POLICY_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON`.
const MIT_NO_LOW_LABEL: u64 = 1 << 56;
/// winnt.h `PROCESS_CREATION_MITIGATION_POLICY_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON`.
const MIT_PREFER_SYSTEM32: u64 = 1 << 60;
/// The mitigation policy every child gets.
pub const MITIGATIONS: u64 = MIT_NO_REMOTE | MIT_NO_LOW_LABEL | MIT_PREFER_SYSTEM32;

/// Per-stream capture cap (§4.4); excess is counted, not kept.
pub const CAPTURE_CAP: usize = 64 * 1024;
/// Job memory limit per process (SEC5-6).
pub const PROCESS_MEMORY_LIMIT: usize = 1 << 30;
/// After the child exits, how long the readers may take to reach EOF.
const READER_GRACE: Duration = Duration::from_secs(2);
/// Poll period of [`Child::wait`] (SEC5-5: session query every 100 ms).
pub const POLL: Duration = Duration::from_millis(100);

static SPAWNS: AtomicUsize = AtomicUsize::new(0);

/// Number of `CreateProcessW` calls made by this process (tests: "spawn
/// counter 0" for refusals that must happen before any spawn).
pub fn spawn_count() -> usize {
    SPAWNS.load(Ordering::SeqCst)
}

/// Why no child is running. Messages carry no path and no child output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnErr {
    /// SEC5-7 (exit 2).
    Cmd(CmdErr),
    /// `CreateProcessW` gave 740 (exit 6). Never a shell-execute fallback.
    ElevationRequired,
    /// The OS refused the mitigation policy (exit 7).
    MitigationUnavailable,
    /// Job creation, limits or assignment failed (exit 7).
    JobFailed,
    /// The suspended child's image is not the verified exe (exit 3).
    ImageSwapped,
    /// Any other setup or creation failure, with its Win32 code (exit 7).
    Failed(u32),
}

impl SpawnErr {
    pub fn code(&self) -> &'static str {
        match self {
            SpawnErr::Cmd(e) => e.code(),
            SpawnErr::ElevationRequired => "PM_ELEVATION_REQUIRED",
            SpawnErr::MitigationUnavailable => "PM_MITIGATION_UNAVAILABLE",
            SpawnErr::JobFailed => "PM_JOB_FAILED",
            SpawnErr::ImageSwapped => "PM_IMAGE_SWAPPED",
            SpawnErr::Failed(_) => "PM_SPAWN_FAILED",
        }
    }

    pub fn exit(&self) -> u8 {
        match self {
            SpawnErr::Cmd(e) => e.exit(),
            SpawnErr::ElevationRequired => 6,
            SpawnErr::ImageSwapped => 3,
            _ => 7,
        }
    }

    pub fn message(&self) -> String {
        match self {
            SpawnErr::Cmd(e) => e.message(),
            SpawnErr::ElevationRequired => "PresentMon asked for administrator rights; mbench never elevates. Use Performance Log Users membership instead.".into(),
            SpawnErr::MitigationUnavailable => "Windows refused the DLL-loading protections mbench requires for PresentMon; mbench does not run it without them.".into(),
            SpawnErr::JobFailed => "PresentMon could not be placed in a job object; it was stopped before it ran.".into(),
            SpawnErr::ImageSwapped => "the started process is not the verified PresentMon exe; it was stopped before it ran.".into(),
            SpawnErr::Failed(c) => format!("PresentMon could not be started (Windows error {c})."),
        }
    }
}

/// Map a `CreateProcessW` / attribute failure (SEC5-6; unit-tested for 740).
pub fn map_create_error(win32: u32) -> SpawnErr {
    if win32 == ERROR_ELEVATION_REQUIRED.0 {
        SpawnErr::ElevationRequired
    } else if win32 == ERROR_INVALID_PARAMETER.0 {
        SpawnErr::MitigationUnavailable
    } else {
        SpawnErr::Failed(win32)
    }
}

fn win32_of(e: &windows::core::Error) -> u32 {
    (e.code().0 as u32) & 0xFFFF
}

/// What a stream produced. Private: match fixed substrings only.
#[derive(Debug, Default, Clone)]
pub struct Captured {
    bytes: Vec<u8>,
    excess: u64,
}

impl Captured {
    /// Case-insensitive search for a fixed ASCII substring.
    pub fn contains_lower(&self, needle: &str) -> bool {
        let hay = self.bytes.to_ascii_lowercase();
        let n = needle.as_bytes();
        !n.is_empty() && hay.windows(n.len()).any(|w| w == n)
    }
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
    pub fn excess(&self) -> u64 {
        self.excess
    }
    /// Test-only view of the private bytes (the spawn probe's JSON report).
    #[cfg(any(test, feature = "testkit"))]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// How a child ended.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// `None` = it overran the budget and the job was terminated.
    pub exit_code: Option<u32>,
    pub stdout: Captured,
    pub stderr: Captured,
    /// A reader did not reach EOF within its grace period (a pipe end leaked).
    pub reader_timeout: bool,
    /// Stdout mode only: what the `capture.csv` writer did (`None` in file mode).
    pub sink: Option<SinkOut>,
}

impl Outcome {
    pub fn timed_out(&self) -> bool {
        self.exit_code.is_none()
    }
}

/// The ctrl handler's view of the running child: job handle value and session.
struct CtrlState {
    job: isize,
    session: Option<SessionName>,
}

static CTRL: Mutex<Option<CtrlState>> = Mutex::new(None);
static CTRL_INSTALL: Once = Once::new();

unsafe extern "system" fn on_ctrl(ctrl: u32) -> BOOL {
    // CTRL_C_EVENT 0, CTRL_BREAK_EVENT 1, CTRL_CLOSE_EVENT 2.
    if ctrl <= 2 {
        if let Ok(g) = CTRL.lock() {
            if let Some(s) = g.as_ref() {
                // SAFETY: the job handle stays open while it is registered here
                // (the guard clears it under this lock before closing).
                let _ = unsafe { TerminateJobObject(HANDLE(s.job as *mut c_void), 1) };
                if let Some(n) = &s.session {
                    etw::stop(n);
                }
            }
        }
    }
    BOOL(0)
}

/// Clears the ctrl handler's state before the job handle closes.
struct CtrlGuard;

impl CtrlGuard {
    fn register(job: &OwnedHandle, session: Option<SessionName>) -> CtrlGuard {
        CTRL_INSTALL.call_once(|| {
            // SAFETY: a static `extern "system"` handler; adding only.
            let _ = unsafe { SetConsoleCtrlHandler(Some(on_ctrl), true) };
        });
        if let Ok(mut g) = CTRL.lock() {
            *g = Some(CtrlState { job: job.as_raw_handle() as isize, session });
        }
        CtrlGuard
    }
}

impl Drop for CtrlGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = CTRL.lock() {
            *g = None;
        }
    }
}

/// A started (resumed) child inside its job. Dropping it closes the job,
/// which kills the child (kill-on-close).
pub struct Child {
    // Field order = drop order: the ctrl state is cleared before the job closes.
    _ctrl: CtrlGuard,
    process: OwnedHandle,
    job: OwnedHandle,
    pid: u32,
    out_rx: mpsc::Receiver<(Captured, Option<SinkOut>)>,
    err_rx: mpsc::Receiver<(Captured, Option<SinkOut>)>,
    /// Stdout mode: the writer's stop flag, set when the wait gives up on it.
    abandon: Option<Arc<AtomicBool>>,
}

impl Child {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Wait up to `budget`, calling `tick` about every [`POLL`] while the child
    /// runs. On overrun the job is terminated (the caller then stops its own
    /// ETW session). Never hangs on a leaked pipe end: readers get
    /// [`READER_GRACE`] after the child is gone.
    pub fn wait(self, budget: Duration, tick: &mut dyn FnMut()) -> Outcome {
        let start = Instant::now();
        let h = HANDLE(self.process.as_raw_handle());
        let mut timed_out = false;
        loop {
            // SAFETY: valid process handle owned by `self`.
            if unsafe { WaitForSingleObject(h, POLL.as_millis() as u32) } == WAIT_OBJECT_0 {
                break;
            }
            tick();
            if start.elapsed() >= budget {
                // SAFETY: job handle owned by `self`.
                let _ = unsafe { TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1) };
                // SAFETY: as above; bounded wait for the kill to land.
                let _ = unsafe { WaitForSingleObject(h, 5000) };
                timed_out = true;
                break;
            }
        }
        let mut code = 0u32;
        // SAFETY: valid process handle, local out parameter.
        let got = unsafe { GetExitCodeProcess(h, &mut code) }.is_ok();
        let (outcome, sink) = collect(&self.out_rx, &self.err_rx, self.abandon.as_deref(), READER_GRACE);
        let (stdout, stderr, reader_timeout) = outcome;
        Outcome { exit_code: if timed_out || !got { None } else { Some(code) }, stdout, stderr, reader_timeout, sink }
    }
}

fn wide_z(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn sys_dir(f: unsafe fn(Option<&mut [u16]>) -> u32) -> Option<PathBuf> {
    let mut buf = vec![0u16; 512];
    // SAFETY: sized buffer.
    let n = unsafe { f(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
}

/// SEC5-6: `SystemRoot`/`windir` = `GetSystemWindowsDirectoryW`, `SystemDrive` =
/// its first two characters; `TEMP`/`TMP` = the staging folder. Nothing from
/// mbench's own environment. Sorted case-insensitively, double-NUL ended.
pub fn env_block(windows_dir: &Path, staging: &Path) -> Vec<u16> {
    let win: Vec<u16> = windows_dir.as_os_str().encode_wide().collect();
    let drive: Vec<u16> = win.iter().take(2).copied().collect();
    let st: Vec<u16> = staging.as_os_str().encode_wide().collect();
    let mut v = Vec::new();
    for (k, val) in [("SystemDrive", &drive), ("SystemRoot", &win), ("TEMP", &st), ("TMP", &st), ("windir", &win)] {
        v.extend(k.encode_utf16());
        v.push(u16::from(b'='));
        v.extend(val.iter());
        v.push(0);
    }
    v.push(0);
    v
}

fn owned(h: HANDLE) -> OwnedHandle {
    // SAFETY: `h` is a freshly created, valid handle we own exclusively.
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

fn inheritable(h: &impl AsRawHandle) -> Result<(), SpawnErr> {
    // SAFETY: valid handle owned by the caller.
    unsafe { SetHandleInformation(HANDLE(h.as_raw_handle()), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.map_err(|e| SpawnErr::Failed(win32_of(&e)))
}

/// A non-inheritable pipe: (read end, write end). The write end is made
/// inheritable separately and handed to the child via the handle list only.
fn pipe() -> Result<(OwnedHandle, OwnedHandle), SpawnErr> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    // SAFETY: out parameters are locals; no security attributes = not inheritable.
    unsafe { CreatePipe(&mut r, &mut w, None, 0) }.map_err(|e| SpawnErr::Failed(win32_of(&e)))?;
    Ok((owned(r), owned(w)))
}

type ReaderRx = mpsc::Receiver<(Captured, Option<SinkOut>)>;

/// The readers' results: each gets `grace`; one that does not report in time
/// sets `reader_timeout`. Stdout mode: a writer that does not report is told
/// to stop writing (`abandon`) and reported as not finished.
fn collect(out_rx: &ReaderRx, err_rx: &ReaderRx, abandon: Option<&AtomicBool>, grace: Duration) -> ((Captured, Captured, bool), Option<SinkOut>) {
    let mut reader_timeout = false;
    let mut recv = |rx: &ReaderRx| {
        rx.recv_timeout(grace).ok().unwrap_or_else(|| {
            reader_timeout = true;
            (Captured::default(), None)
        })
    };
    let (stdout, sink) = recv(out_rx);
    let (stderr, _) = recv(err_rx);
    let sink = match (abandon, sink) {
        (None, _) => None,
        (Some(_), Some(s)) => Some(s),
        (Some(a), None) => {
            a.store(true, Ordering::SeqCst);
            Some(SinkOut { finished: false, ..SinkOut::default() })
        }
    };
    ((stdout, stderr, reader_timeout), sink)
}

/// Read `src` to its end into a capped [`Captured`]; with a sink, every
/// chunk also goes to it (stdout mode).
fn read_all(mut src: impl Read, mut sink: Option<Sink>) -> (Captured, Option<SinkOut>) {
    let mut c = Captured::default();
    let mut buf = vec![0u8; 64 * 1024];
    while let Ok(n) = src.read(&mut buf) {
        if n == 0 {
            break;
        }
        let room = CAPTURE_CAP.saturating_sub(c.bytes.len());
        let take = n.min(room);
        c.bytes.extend_from_slice(&buf[..take]);
        c.excess += (n - take) as u64;
        if let Some(s) = sink.as_mut() {
            s.feed(&buf[..n]);
        }
    }
    (c, sink.map(Sink::finish))
}

fn reader(read_end: OwnedHandle, sink: Option<Sink>) -> ReaderRx {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read_all(File::from(read_end), sink));
    });
    rx
}

fn job() -> Result<OwnedHandle, SpawnErr> {
    // SAFETY: unnamed job, default security.
    let j = owned(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|_| SpawnErr::JobFailed)?);
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    info.ProcessMemoryLimit = PROCESS_MEMORY_LIMIT;
    // SAFETY: struct of the size passed; valid job handle.
    unsafe {
        SetInformationJobObject(
            HANDLE(j.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .map_err(|_| SpawnErr::JobFailed)?;
    Ok(j)
}

/// The full Win32 image path of a process (`PROCESS_NAME_WIN32`).
fn image_of(process: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    let mut n = buf.len() as u32;
    // SAFETY: sized buffer; `n` in/out.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) }.ok()?;
    Some(PathBuf::from(OsString::from_wide(&buf[..n as usize])))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let low = |p: &Path| p.as_os_str().to_string_lossy().to_lowercase();
    low(a) == low(b)
}

/// The attribute list, freed on drop.
struct AttrList {
    buf: Vec<u64>,
}

impl AttrList {
    fn new(count: u32) -> Result<AttrList, SpawnErr> {
        let mut size = 0usize;
        // SAFETY: size query (expected to fail with ERROR_INSUFFICIENT_BUFFER).
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut size) };
        let mut buf = vec![0u64; size.div_ceil(8).max(1)];
        // SAFETY: buffer of at least `size` bytes, 8-byte aligned.
        unsafe { InitializeProcThreadAttributeList(Some(LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr() as *mut c_void)), count, None, &mut size) }
            .map_err(|e| SpawnErr::Failed(win32_of(&e)))?;
        Ok(AttrList { buf })
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.buf.as_mut_ptr() as *mut c_void)
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

/// Start `exe` with `args` (from [`cmd::build`]) for a run whose staging
/// folder is `staging`. `session` is this run's own ETW session name (the
/// ctrl handler stops it). Returns a resumed child in its job.
pub fn spawn(exe: &VerifiedExe, args: &[OsString], staging: &Path, session: Option<&SessionName>) -> Result<Child, SpawnErr> {
    spawn_inner(exe, args, staging, session, None)
}

/// [`spawn`] in stdout mode (`args` from [`cmd::build_stdout`]): the stdout
/// reader thread is the `capture.csv` writer `sink`. Everything else (handle
/// list, mitigations, environment, job, image check) is the same.
pub fn spawn_streaming(exe: &VerifiedExe, args: &[OsString], staging: &Path, session: Option<&SessionName>, sink: Sink) -> Result<Child, SpawnErr> {
    spawn_inner(exe, args, staging, session, Some(sink))
}

fn spawn_inner(exe: &VerifiedExe, args: &[OsString], staging: &Path, session: Option<&SessionName>, sink: Option<Sink>) -> Result<Child, SpawnErr> {
    let app = exe.final_path();
    let cmdline = cmd::command_line(app, args).map_err(SpawnErr::Cmd)?;
    if !cmd::ascii_ok(staging.as_os_str()) {
        return Err(SpawnErr::Cmd(CmdErr::PathNotAscii));
    }
    let windir = sys_dir(GetSystemWindowsDirectoryW).ok_or(SpawnErr::Failed(0))?;
    let system32 = sys_dir(GetSystemDirectoryW).ok_or(SpawnErr::Failed(0))?;
    let env = env_block(&windir, staging);

    let job = job()?;
    // stdin = NUL (read only), opened non-inheritable, then made inheritable
    // for the handle list only (SEC5-2).
    let nul = File::open("NUL").map_err(|e| SpawnErr::Failed(e.raw_os_error().unwrap_or(0) as u32))?;
    inheritable(&nul)?;
    let (out_r, out_w) = pipe()?;
    let (err_r, err_w) = pipe()?;
    inheritable(&out_w)?;
    inheritable(&err_w)?;

    let handles: [HANDLE; 3] = [HANDLE(nul.as_raw_handle()), HANDLE(out_w.as_raw_handle()), HANDLE(err_w.as_raw_handle())];
    let policy: u64 = MITIGATIONS;
    let mut attrs = AttrList::new(2)?;
    // SAFETY: `handles` and `policy` outlive the attribute list's use in CreateProcessW.
    unsafe {
        UpdateProcThreadAttribute(attrs.ptr(), 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(handles.as_ptr() as *const c_void), size_of::<[HANDLE; 3]>(), None, None)
            .map_err(|e| SpawnErr::Failed(win32_of(&e)))?;
        UpdateProcThreadAttribute(attrs.ptr(), 0, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY as usize, Some(&policy as *const u64 as *const c_void), size_of::<u64>(), None, None)
            .map_err(|e| map_create_error(win32_of(&e)))?;
    }

    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = handles[0];
    si.StartupInfo.hStdOutput = handles[1];
    si.StartupInfo.hStdError = handles[2];
    si.lpAttributeList = attrs.ptr();

    let app_w = wide_z(app.as_os_str());
    let mut cmd_w: Vec<u16> = cmdline.encode_utf16().chain([0]).collect();
    let cwd_w = wide_z(system32.as_os_str());
    let mut pi = PROCESS_INFORMATION::default();
    SPAWNS.fetch_add(1, Ordering::SeqCst);
    // SAFETY: every pointer refers to a live local; the command-line buffer is
    // mutable as CreateProcessW requires.
    let created = unsafe {
        CreateProcessW(
            PCWSTR(app_w.as_ptr()),
            Some(PWSTR(cmd_w.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NEW_PROCESS_GROUP,
            Some(env.as_ptr() as *const c_void),
            PCWSTR(cwd_w.as_ptr()),
            &si.StartupInfo,
            &mut pi,
        )
    };
    // The parent's copies of the child's std handles close right away
    // (SEC5-6), whether or not the child exists.
    drop(attrs);
    drop(nul);
    drop(out_w);
    drop(err_w);
    created.map_err(|e| map_create_error(win32_of(&e)))?;
    let process = owned(pi.hProcess);
    let thread = owned(pi.hThread);
    let kill = |p: &OwnedHandle| {
        // SAFETY: valid process handle.
        let _ = unsafe { TerminateProcess(HANDLE(p.as_raw_handle()), 1) };
    };

    // SAFETY: valid job and (suspended) process handles.
    if unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process.as_raw_handle())) }.is_err() {
        kill(&process);
        return Err(SpawnErr::JobFailed);
    }
    match image_of(HANDLE(process.as_raw_handle())) {
        Some(img) if same_path(&img, exe.expected_image()) => {}
        _ => {
            kill(&process);
            return Err(SpawnErr::ImageSwapped);
        }
    }
    let ctrl = CtrlGuard::register(&job, session.cloned());
    let abandon = sink.as_ref().map(Sink::abandon_flag);
    let out_rx = reader(out_r, sink);
    let err_rx = reader(err_r, None);
    // SAFETY: valid thread handle of the suspended child.
    if unsafe { ResumeThread(HANDLE(thread.as_raw_handle())) } == u32::MAX {
        kill(&process);
        return Err(SpawnErr::Failed(0));
    }
    drop(thread);
    Ok(Child { _ctrl: ctrl, process, job, pid: pi.dwProcessId, out_rx, err_rx, abandon })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::etw::OsNonce;
    use crate::etw::NonceSource;
    use windows::Win32::System::Threading::CreateEventW;
    use windows::Win32::Foundation::WAIT_TIMEOUT;

    fn probe_exe(expect: Option<PathBuf>) -> (mbench_testkit::TempDir, VerifiedExe) {
        let t = mbench_testkit::protected_local_temp();
        let exe = t.path().join("spawn-probe.exe");
        mbench_testkit::copy(&mbench_testkit::helper_exe("spawn-probe"), &exe);
        let v = VerifiedExe::for_test(&exe, expect).expect("wrap probe");
        (t, v)
    }

    fn json(o: &Outcome) -> serde_json::Value {
        serde_json::from_slice(o.stdout.bytes()).unwrap_or_else(|e| panic!("probe output not JSON ({e}): {:?}", String::from_utf8_lossy(o.stdout.bytes())))
    }

    /// Stdout mode: a writer thread that does not finish within the grace is
    /// told to stop writing and reported as not finished, which refuses the
    /// capture; one that finishes reports its result; file mode has no sink.
    #[test]
    fn an_unfinished_writer_is_abandoned_and_refuses() {
        let t = mbench_testkit::temp();
        // A writer stuck in its source (the pipe never ends within the grace).
        let sink = Sink::new(t.path().to_path_buf(), 1 << 20, None);
        let abandon = sink.abandon_flag();
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        err_tx.send((Captured::default(), None)).unwrap();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let src = std::io::Cursor::new(b"h\r\n".to_vec()).chain(Blocking(go_rx));
            let _ = out_tx.send(read_all(src, Some(sink)));
        });
        let start = Instant::now();
        let ((_, _, reader_timeout), s) = collect(&out_rx, &err_rx, Some(&abandon), Duration::from_millis(300));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(reader_timeout);
        let s = s.expect("stdout mode reports a sink");
        assert!(!s.finished);
        assert_eq!(s.refusal().map(|r| r.0), Some(crate::stream::WRITE_FAILED));
        assert!(abandon.load(Ordering::SeqCst), "the writer was told to stop");
        // Released afterwards, it writes nothing more: no capture file appears.
        drop(go_tx);
        stuck.join().unwrap();
        assert!(!t.path().join(cmd::CSV_NAME).exists());
        // A writer that finishes reports what it wrote.
        let sink = Sink::new(t.path().to_path_buf(), 1 << 20, None);
        let abandon = sink.abandon_flag();
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        out_tx.send(read_all(&b"h\r\nx\r\n"[..], Some(sink))).unwrap();
        err_tx.send((Captured::default(), None)).unwrap();
        let ((stdout, _, reader_timeout), s) = collect(&out_rx, &err_rx, Some(&abandon), Duration::from_millis(300));
        assert!(!reader_timeout && stdout.len() == 6);
        assert_eq!(s.map(|s| (s.finished, s.bytes_written, s.refusal())), Some((true, 6, None)));
        assert_eq!(std::fs::read(t.path().join(cmd::CSV_NAME)).unwrap(), b"h\r\nx\r\n");
        // File mode: no sink at all.
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        out_tx.send((Captured::default(), None)).unwrap();
        err_tx.send((Captured::default(), None)).unwrap();
        assert_eq!(collect(&out_rx, &err_rx, None, Duration::from_millis(300)).1, None);
    }

    /// Stdout mode with a real child process (the spawn probe standing in for
    /// the recorder; same handle list, job, mitigations and image check): its
    /// stdout reaches `capture.csv` through the writer byte for byte, the
    /// writer reports finished, and the stderr reader is unaffected.
    #[test]
    fn stdout_mode_writes_a_real_childs_stdout_to_the_capture_file() {
        let (t, exe) = probe_exe(None);
        let staging = mbench_testkit::mkdir(t.path(), "st");
        let tap = Arc::new(crate::live::LiveQueue::new());
        let sink = Sink::new(staging.clone(), crate::csv::MAX_FILE_BYTES, Some(tap.clone()));
        let o = spawn_streaming(&exe, &[], &staging, None, sink).expect("spawn probe").wait(Duration::from_secs(30), &mut || {});
        assert_eq!(o.exit_code, Some(0));
        assert!(!o.reader_timeout);
        let s = o.sink.expect("stdout mode reports the writer");
        let file = std::fs::read(staging.join(cmd::CSV_NAME)).expect("capture.csv written by the writer");
        assert!(!file.is_empty() && file.len() < CAPTURE_CAP);
        assert_eq!(file, o.stdout.bytes(), "the file holds exactly the child's stdout");
        assert_eq!((s.finished, s.bytes_in, s.bytes_written, s.refusal()), (true, file.len() as u64, file.len() as u64, None));
        let copy: Vec<u8> = tap.drain().into_iter().flat_map(|i| if let crate::live::LiveItem::Bytes(b) = i { b } else { Vec::new() }).collect();
        assert_eq!(copy, file, "the overlay got the same bytes");
        let _: serde_json::Value = serde_json::from_slice(&file).expect("the probe's report, intact");
    }

    /// A source that blocks until its sender is dropped, then ends.
    struct Blocking(mpsc::Receiver<()>);
    impl Read for Blocking {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    #[test]
    fn map_740_and_87() {
        assert_eq!(map_create_error(740), SpawnErr::ElevationRequired);
        assert_eq!(SpawnErr::ElevationRequired.exit(), 6);
        assert_eq!(SpawnErr::ElevationRequired.code(), "PM_ELEVATION_REQUIRED");
        assert_eq!(map_create_error(87), SpawnErr::MitigationUnavailable);
        assert_eq!(map_create_error(2), SpawnErr::Failed(2));
    }

    #[test]
    fn env_block_shape() {
        let b = env_block(Path::new(r"C:\WINDOWS"), Path::new(r"C:\x\.staging-1"));
        let s = String::from_utf16(&b).unwrap();
        assert_eq!(s, "SystemDrive=C:\0SystemRoot=C:\\WINDOWS\0TEMP=C:\\x\\.staging-1\0TMP=C:\\x\\.staging-1\0windir=C:\\WINDOWS\0\0");
    }

    /// S5-9 / SEC5-3b / SEC5-6: handle list, mitigations, env, CWD, job,
    /// ActiveProcessLimit, image check.
    #[test]
    fn s5_9_spawn_hygiene() {
        let (t, exe) = probe_exe(None);
        let staging = mbench_testkit::mkdir(t.path(), "st");
        // An inheritable sentinel event; it must not reach the child.
        let sa = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        // SAFETY: unnamed manual-reset event; attributes valid.
        let ev = owned(unsafe { CreateEventW(Some(&sa), true, false, PCWSTR::null()) }.unwrap());
        let args: Vec<OsString> = vec!["--sentinel".into(), (ev.as_raw_handle() as usize).to_string().into()];
        let child = spawn(&exe, &args, &staging, None).expect("spawn probe");
        let o = child.wait(Duration::from_secs(30), &mut || {});
        assert_eq!(o.exit_code, Some(0), "probe exit");
        assert!(!o.reader_timeout);
        let j = json(&o);
        // The child's `sentinel_inherited` only says the handle VALUE is valid
        // there, which can collide with an unrelated handle of the child. The
        // probe signals a valid sentinel; the parent's event staying unsignalled
        // proves the event itself was not inherited.
        // SAFETY: `ev` is a live event handle.
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(ev.as_raw_handle()), 0) }, WAIT_TIMEOUT, "sentinel event reached the child: {j}");
        assert_eq!(j["prefer_system32"], true, "{j}");
        assert_eq!(j["no_remote"], true, "{j}");
        assert_eq!(j["no_low_label"], true, "{j}");
        assert_eq!(j["in_job"], true, "{j}");
        assert_eq!(j["child_spawn_ok"], false, "ActiveProcessLimit = 1: {j}");
        let names: Vec<&str> = j["env_names"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(names, ["SystemDrive", "SystemRoot", "TEMP", "TMP", "windir"], "{j}");
        let windir = sys_dir(GetSystemWindowsDirectoryW).unwrap();
        assert_eq!(j["env"]["SystemRoot"], windir.to_string_lossy().as_ref());
        assert_eq!(j["env"]["windir"], windir.to_string_lossy().as_ref());
        assert_eq!(j["env"]["SystemDrive"], &windir.to_string_lossy()[..2]);
        assert_eq!(j["env"]["TEMP"], staging.to_string_lossy().as_ref());
        assert_eq!(j["env"]["TMP"], staging.to_string_lossy().as_ref());
        let cwd = j["cwd"].as_str().unwrap().trim_end_matches('\\').to_lowercase();
        assert_eq!(cwd, sys_dir(GetSystemDirectoryW).unwrap().to_string_lossy().to_lowercase(), "CWD = System32");
    }

    /// Negative control for `s5_9_spawn_hygiene`: its sentinel check CAN fail.
    /// The same inheritable event, handed to the same probe by a plain
    /// `Command` (which inherits every inheritable handle), is signalled by
    /// the probe, so the parent's `WaitForSingleObject` returns WAIT_OBJECT_0.
    #[test]
    fn s5_9_sentinel_check_detects_an_inherited_event() {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        let (_t, exe) = probe_exe(None);
        let sa = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        // SAFETY: unnamed manual-reset event; attributes valid.
        let ev = owned(unsafe { CreateEventW(Some(&sa), true, false, PCWSTR::null()) }.unwrap());
        // SAFETY: `ev` is a live event handle.
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(ev.as_raw_handle()), 0) }, WAIT_TIMEOUT, "event starts unsignalled");
        let out = std::process::Command::new(exe.final_path()).arg("--sentinel").arg((ev.as_raw_handle() as usize).to_string()).output().expect("run probe");
        assert!(out.status.success());
        let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(j["sentinel_inherited"], true, "sentinel_inherited={} sentinel_err={}", j["sentinel_inherited"], j["sentinel_err"]);
        // SAFETY: `ev` is a live event handle.
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(ev.as_raw_handle()), 5000) }, WAIT_OBJECT_0, "an inherited event must be signalled by the probe (sentinel_inherited={})", j["sentinel_inherited"]);
    }

    /// SEC5-6: the image check runs while the child is suspended; on a
    /// mismatch the probe never runs (its marker file never appears).
    #[test]
    fn image_mismatch_kills_suspended_child() {
        let (t, exe) = probe_exe(Some(PathBuf::from(r"C:\nowhere\other.exe")));
        let staging = mbench_testkit::mkdir(t.path(), "st");
        let marker = t.path().join("marker.txt");
        let before = spawn_count();
        let r = spawn(&exe, &["--marker".into(), marker.clone().into_os_string()], &staging, None);
        assert_eq!(r.err(), Some(SpawnErr::ImageSwapped));
        assert!(spawn_count() > before);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!marker.exists(), "probe ran despite the image mismatch");
    }

    /// SEC5-7: a non-ASCII staging path is refused before any process exists.
    #[test]
    fn non_ascii_refused_before_spawn() {
        let (t, exe) = probe_exe(None);
        for bad in ["st\u{FF02}x", "st\u{e9}"] {
            let staging = t.path().join(bad);
            let csv = staging.join("capture.csv");
            let r = spawn(&exe, &["--output_file".into(), csv.into_os_string()], &staging, None);
            assert_eq!(r.err().map(|e| e.code()), Some("PM_PATH_NOT_ASCII"));
        }
    }

    /// §4.4 / S5-12: a child that never exits is terminated at the budget,
    /// and the wait returns (no hang on the readers).
    #[test]
    fn timeout_terminates_job() {
        let t = mbench_testkit::protected_local_temp();
        let fake = mbench_testkit::fake_presentmon(t.path(), mbench_testkit::FakePmMode::NeverExits, None);
        let exe = VerifiedExe::for_test(&fake, None).unwrap();
        let staging = mbench_testkit::mkdir(t.path(), "st");
        let n = SessionName::new_mbench(std::process::id(), OsNonce.next_nonce());
        let child = spawn(&exe, &[], &staging, Some(&n)).unwrap();
        let pid = child.pid();
        let start = Instant::now();
        let mut ticks = 0;
        let o = child.wait(Duration::from_millis(800), &mut || ticks += 1);
        assert!(o.timed_out());
        assert!(ticks >= 3);
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(pid > 0);
    }

    /// SEC5-6: a fake child that exits returns well within the budget, with
    /// its stderr captured (access-denied text) and its exit code.
    #[test]
    fn reader_returns_after_exit() {
        let t = mbench_testkit::protected_local_temp();
        let fake = mbench_testkit::fake_presentmon(t.path(), mbench_testkit::FakePmMode::AccessDenied, None);
        let exe = VerifiedExe::for_test(&fake, None).unwrap();
        let staging = mbench_testkit::mkdir(t.path(), "st");
        let start = Instant::now();
        let o = spawn(&exe, &[], &staging, None).unwrap().wait(Duration::from_secs(20), &mut || {});
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(o.exit_code, Some(1));
        assert!(o.stderr.contains_lower("access denied"));
        assert!(!o.reader_timeout);
    }
}
