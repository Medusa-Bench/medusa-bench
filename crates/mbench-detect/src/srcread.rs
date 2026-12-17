// SPDX-License-Identifier: GPL-3.0-or-later
//! N1: the save import's SOURCE reader. One source save file is opened for
//! reading only (sharing read, write and delete, reparse points refused; see
//! `fsread::open_read_shared_overlapped`) and a read + handle opportunistic
//! lock is requested on that handle (`FSCTL_REQUEST_OPLOCK`, level
//! `READ | HANDLE`, overlapped). The user's game must never be blocked by
//! this reader: a game that writes the save, opens it without sharing,
//! deletes it, renames it, or renames a new file over it (MoveFileEx with
//! replace) breaks the oplock; a watcher thread then closes the handle at
//! once (closing acknowledges the break), the game's operation goes on, and
//! every later read answers [`SourceChanged`] so the caller drops what it
//! copied. When the file system does not support the request, the reader
//! falls back to the plain shared read (no oplock). When the file system
//! supports oplocks but will not grant one (another program has the file
//! open for writing), the open is refused ([`OpenErr::Busy`]) and no handle
//! is kept. Nothing here can write, rename or delete anything.
//!
//! A (round 4): the open and the oplock are one step: the same open with
//! `FILE_FLAG_OPEN_REQUIRING_OPLOCK` (the NT create option
//! `FILE_OPEN_REQUIRING_OPLOCK`; read access, full sharing, overlapped, the
//! reparse point itself), so no other program's open can fall between the
//! open and the oplock request. When that open reports that an oplock cannot
//! be granted or is not supported (or fails in any other way), the reader
//! falls back to the two-step open above, exactly as before.

use crate::fsread::{self, ReadErr};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANNOT_GRANT_REQUESTED_OPLOCK, ERROR_HANDLE_EOF, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_NOT_SUPPORTED, ERROR_OPLOCK_NOT_GRANTED, HANDLE, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::ReadFile;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{DeviceIoControl, GetOverlappedResult, OVERLAPPED};

/// `FSCTL_REQUEST_OPLOCK` = CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 144, METHOD_BUFFERED, FILE_ANY_ACCESS).
const FSCTL_REQUEST_OPLOCK: u32 = 0x0009_0240;
const OPLOCK_LEVEL_CACHE_READ: u32 = 0x1;
const OPLOCK_LEVEL_CACHE_HANDLE: u32 = 0x2;
const REQUEST_OPLOCK_INPUT_FLAG_REQUEST: u32 = 0x1;
const REQUEST_OPLOCK_CURRENT_VERSION: u16 = 1;
/// How long a closed handle's pending oplock request may take to complete
/// before its buffers are leaked instead of freed (never freed while pending).
const COMPLETE_WAIT_MS: u32 = 10_000;
/// One overlapped read asks for at most this many bytes.
const READ_MAX: usize = 1 << 20;

/// `REQUEST_OPLOCK_INPUT_BUFFER` (winioctl.h).
#[repr(C)]
struct OplockIn {
    version: u16,
    length: u16,
    level: u32,
    flags: u32,
}

/// `REQUEST_OPLOCK_OUTPUT_BUFFER` (winioctl.h).
#[repr(C)]
#[derive(Default)]
struct OplockOut {
    version: u16,
    length: u16,
    original_level: u32,
    new_level: u32,
    flags: u32,
    access: u32,
    share: u16,
}

/// The pending request's OVERLAPPED and output buffer: written by the kernel
/// until the request completes, so it lives on the heap and is freed only
/// after its event is signalled (or leaked).
struct OpState {
    ov: OVERLAPPED,
    out: OplockOut,
}

/// A manual-reset event handle.
struct Ev(HANDLE);
// SAFETY: an event handle may be used from any thread.
unsafe impl Send for Ev {}
unsafe impl Sync for Ev {}
impl Ev {
    fn new() -> io::Result<Ev> {
        // SAFETY: plain unnamed event, no security attributes.
        unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Ev).map_err(|_| io::Error::last_os_error())
    }
    fn wait(&self, ms: u32) -> bool {
        // SAFETY: valid event handle owned by self.
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}
impl Drop for Ev {
    fn drop(&mut self) {
        // SAFETY: the handle is owned and closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The heap state of a pending oplock request, moved into the watcher.
struct RawOp(*mut OpState);
// SAFETY: the pointer is owned by exactly one thread at a time (the opener
// until the watcher starts, then the watcher).
unsafe impl Send for RawOp {}

struct Shared {
    /// The source handle; `None` once the watcher closed it.
    file: Mutex<Option<File>>,
    broken: AtomicBool,
    stop: Ev,
}

/// Why a source file could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenErr {
    Open(ReadErr),
    /// The file system supports oplocks but would not grant one: another
    /// program has the file open in a way that conflicts (for example for
    /// writing). No handle is kept.
    Busy,
}

/// The error every read gives after the oplock broke (another program
/// changed, replaced, renamed or deleted the file, or wants to).
#[derive(Debug)]
pub struct SourceChanged;
impl std::fmt::Display for SourceChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another program changed or wants to replace this file")
    }
}
impl std::error::Error for SourceChanged {}

/// `e` came from a source reader whose oplock broke.
pub fn is_source_changed(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<SourceChanged>())
}

/// One open source save file (see the module text).
pub struct SourceRead {
    sh: Arc<Shared>,
    watcher: Option<JoinHandle<()>>,
    read_ev: Ev,
    pos: u64,
}

fn code_of(e: &windows::core::Error, w: WIN32_ERROR) -> bool {
    e.code() == w.to_hresult()
}

/// A: open `p` and request the oplock as one atomic step
/// (`FILE_FLAG_OPEN_REQUIRING_OPLOCK`, which the open passes on as the NT
/// create option `FILE_OPEN_REQUIRING_OPLOCK`). `None` = fall back to the
/// two-step open (the oplock cannot be granted, is not supported, or the open
/// failed in any other way).
fn open_requiring_oplock(p: &Path) -> Option<Result<File, ReadErr>> {
    match fsread::open_read_shared_overlapped_requiring_oplock(p) {
        Ok(f) => Some(Ok(f)),
        Err(ReadErr::NotRegular) => Some(Err(ReadErr::NotRegular)),
        Err(_) => None,
    }
}

/// Open `p` for the save import (see the module text).
pub fn open(p: &Path) -> Result<SourceRead, OpenErr> {
    let f = match open_requiring_oplock(p) {
        Some(r) => r.map_err(OpenErr::Open)?,
        None => fsread::open_read_shared_overlapped(p).map_err(OpenErr::Open)?,
    };
    with_oplock(f)
}

/// Request the read + handle oplock on the open source handle `f`.
fn with_oplock(f: File) -> Result<SourceRead, OpenErr> {
    let read_ev = Ev::new().map_err(|_| OpenErr::Open(ReadErr::Io))?;
    let sh = Arc::new(Shared { file: Mutex::new(None), broken: AtomicBool::new(false), stop: Ev::new().map_err(|_| OpenErr::Open(ReadErr::Io))? });
    let op_ev = Ev::new().map_err(|_| OpenErr::Open(ReadErr::Io))?;
    let h = HANDLE(f.as_raw_handle());
    let raw = Box::into_raw(Box::new(OpState { ov: OVERLAPPED { hEvent: op_ev.0, ..Default::default() }, out: OplockOut::default() }));
    let inp = OplockIn { version: REQUEST_OPLOCK_CURRENT_VERSION, length: size_of::<OplockIn>() as u16, level: OPLOCK_LEVEL_CACHE_READ | OPLOCK_LEVEL_CACHE_HANDLE, flags: REQUEST_OPLOCK_INPUT_FLAG_REQUEST };
    // SAFETY: `h` is a live overlapped handle; the input buffer is copied at
    // the call (METHOD_BUFFERED); `raw` stays allocated until the request has
    // completed (see `finish_request`).
    let r = unsafe { DeviceIoControl(h, FSCTL_REQUEST_OPLOCK, Some(&inp as *const OplockIn as *const _), size_of::<OplockIn>() as u32, Some(&raw mut (*raw).out as *mut _), size_of::<OplockOut>() as u32, None, Some(&raw mut (*raw).ov)) };
    match r {
        Err(e) if code_of(&e, ERROR_IO_PENDING) => {}
        other => {
            // Not pending: nothing of `raw` is used by the kernel any more.
            // SAFETY: allocated above by Box::into_raw, not shared.
            drop(unsafe { Box::from_raw(raw) });
            return match other {
                // Completed at once (already broken) or refused: never read it.
                Ok(()) => Err(OpenErr::Busy),
                Err(e) if code_of(&e, ERROR_OPLOCK_NOT_GRANTED) || code_of(&e, ERROR_CANNOT_GRANT_REQUESTED_OPLOCK) => Err(OpenErr::Busy),
                // The file system has no oplocks: the plain shared read.
                Err(e) if [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER].iter().any(|w| code_of(&e, *w)) => {
                    *sh.file.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
                    Ok(SourceRead { sh, watcher: None, read_ev, pos: 0 })
                }
                Err(_) => Err(OpenErr::Open(ReadErr::Io)),
            };
        }
    }
    *sh.file.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
    let (sh2, op) = (sh.clone(), RawOp(raw));
    match std::thread::Builder::new().name("mbench-srcread".into()).spawn(move || watch(sh2, op, op_ev)) {
        Ok(w) => Ok(SourceRead { sh, watcher: Some(w), read_ev, pos: 0 }),
        Err(_) => {
            // The closure (and with it `op_ev`) was dropped unrun; `raw` was
            // not freed by it. Close the handle (completes the request), then
            // free `raw` only if its completion can be seen: the event is
            // gone, so leak it (a few bytes, once, on a failed thread start).
            drop(sh.file.lock().unwrap_or_else(PoisonError::into_inner).take());
            Err(OpenErr::Open(ReadErr::Io))
        }
    }
}

/// The watcher: waits for the oplock to break (or for the reader to finish),
/// closes the source handle at once, then frees the request's buffers once
/// the request has completed.
fn watch(sh: Arc<Shared>, op: RawOp, op_ev: Ev) {
    // SAFETY: both handles are live events.
    let w = unsafe { WaitForMultipleObjects(&[op_ev.0, sh.stop.0], false, INFINITE) };
    if w == WAIT_OBJECT_0 {
        // The request completed while the reader still had the file: the
        // oplock broke (or ended for another reason). Treat it as a change.
        sh.broken.store(true, Ordering::SeqCst);
    }
    // Closing the handle acknowledges a break and completes a pending request.
    drop(sh.file.lock().unwrap_or_else(PoisonError::into_inner).take());
    finish_request(op, &op_ev);
}

/// Free the request's buffers after it completed; leak them if it did not.
fn finish_request(op: RawOp, op_ev: &Ev) {
    if op_ev.wait(COMPLETE_WAIT_MS) {
        // SAFETY: the request completed (event signalled after the kernel
        // wrote the OVERLAPPED and output buffer); nobody else holds `op`.
        drop(unsafe { Box::from_raw(op.0) });
    }
}

impl SourceRead {
    /// An oplock guards this handle (false = the plain shared-read fallback).
    pub fn oplocked(&self) -> bool {
        self.watcher.is_some()
    }

    /// Close the file; `true` when the oplock broke while it was open (the
    /// caller must then treat what it read as changed).
    pub fn finish(mut self) -> bool {
        self.close();
        self.sh.broken.load(Ordering::SeqCst)
    }

    fn close(&mut self) {
        // SAFETY: valid event owned by `sh`.
        unsafe {
            let _ = SetEvent(self.sh.stop.0);
        }
        match self.watcher.take() {
            Some(w) => {
                let _ = w.join();
            }
            None => drop(self.sh.file.lock().unwrap_or_else(PoisonError::into_inner).take()),
        }
    }
}

impl Drop for SourceRead {
    fn drop(&mut self) {
        self.close();
    }
}

impl Read for SourceRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let g = self.sh.file.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some(f), false) = (g.as_ref(), self.sh.broken.load(Ordering::SeqCst)) else {
            return Err(io::Error::other(SourceChanged));
        };
        let h = HANDLE(f.as_raw_handle());
        let n = buf.len().min(READ_MAX);
        let mut ov = OVERLAPPED { hEvent: self.read_ev.0, ..Default::default() };
        ov.Anonymous.Anonymous.Offset = self.pos as u32;
        ov.Anonymous.Anonymous.OffsetHigh = (self.pos >> 32) as u32;
        // SAFETY: `buf` and `ov` outlive the read: it either fails at once
        // (nothing pending) or is waited for below before either is dropped.
        match unsafe { ReadFile(h, Some(&mut buf[..n]), None, Some(&mut ov)) } {
            Ok(()) => {}
            Err(e) if code_of(&e, ERROR_IO_PENDING) => {}
            Err(e) if code_of(&e, ERROR_HANDLE_EOF) => return Ok(0),
            Err(_) => return Err(io::Error::last_os_error()),
        }
        let mut got = 0u32;
        // SAFETY: waits for the read issued above on the same handle.
        match unsafe { GetOverlappedResult(h, &ov, &mut got, true) } {
            Ok(()) => {}
            Err(e) if code_of(&e, ERROR_HANDLE_EOF) => return Ok(0),
            Err(_) => return Err(io::Error::last_os_error()),
        }
        self.pos += u64::from(got);
        Ok(got as usize)
    }
}
