// SPDX-License-Identifier: GPL-3.0-or-later
//! §3.2 / §3.3 (+ SEC5-2, SEC5-3, SEC5-8, SEC5-9): find and verify the pinned
//! PresentMon exe. Read-only: no process is started, nothing is written.
//!
//! Order (any failure refuses, nothing is started):
//! a. S1 path validator (drive-letter path on a fixed volume, no device / UNC
//!    forms, no `.`, trailing-dot or trailing-space components);
//! b. no reparse / offline / recall entry on any component of the path as given;
//! c. not inside / over a protected root, and no ancestor holding a package
//!    (`bin\larp.exe` or `game-dir.txt`), via `guard::check_target`;
//! d. the exe's folder holds exactly one entry, the regular exe file;
//! d2. the folder's owner and DACL pass `acl::check_dir`;
//! e. regular file of the pinned size;
//! f. open with the deny-write handle (`fsread::open_read_deny_write`); the
//!    handle's final path equals `guard::resolve(input)`;
//! g. SHA-256 streamed from that handle equals the pin;
//! h. file pointer reset, then Authenticode from that handle, signer O= and
//!    thumbprint exactly pinned;
//! i. no network client module loaded into mbench afterwards.
//!
//! The handle is kept in the returned [`VerifiedExe`] for as long as the exe
//! is in use. A residual same-user race between the path checks and the open
//! is accepted (SEC5-15); every later check runs on the held handle.

use crate::acl;
use crate::pin::{hex, Pin, PM_VERSION};
use crate::trust::{self, SigFail, SigVerifier, WinTrust};
use mbench_detect::fsread::{self, ReadErr, ATTR_SKIP};
use mbench_detect::guard::{self, GuardErr};
use mbench_detect::paths::validate_fixed_path;
use mbench_detect::scan::HostEnv;
use mbench_detect::sys;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, SetFilePointerEx, FILE_BEGIN, FILE_NAME_NORMALIZED};

/// Environment facts for `pm`: the S1 host env plus `MBENCH_PRESENTMON`, read
/// once in `main` (tests inject the struct; nothing calls `set_var`).
#[derive(Debug, Clone, Default)]
pub struct PmEnv {
    pub host: HostEnv,
    pub presentmon: Option<PathBuf>,
}

/// Why the exe was refused. Messages never contain the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PmRefuse {
    ExeNotConfigured,
    ExeNotFound,
    PathRejected,
    PathReparse,
    PathProtected,
    DirUnsafe { files: usize, dirs: usize, other: usize },
    DirWeakAcl(acl::AclFail),
    SizeMismatch,
    OpenFailed,
    PathMoved,
    HashMismatch { expected: String, found: String },
    /// `WinVerifyTrust` status, or `None` when wintrust / crypt32 could not be loaded.
    SignatureInvalid(Option<i32>),
    SignerUnexpected,
    NetModuleLoaded,
}

impl PmRefuse {
    pub fn code(&self) -> &'static str {
        match self {
            PmRefuse::ExeNotConfigured => "PM_EXE_NOT_CONFIGURED",
            PmRefuse::ExeNotFound => "PM_EXE_NOT_FOUND",
            PmRefuse::PathRejected => "PM_PATH_REJECTED",
            PmRefuse::PathReparse => "PM_PATH_REPARSE",
            PmRefuse::PathProtected => "PM_PATH_PROTECTED",
            PmRefuse::DirUnsafe { .. } => "PM_DIR_UNSAFE",
            PmRefuse::DirWeakAcl(_) => "PM_DIR_WEAK_ACL",
            PmRefuse::SizeMismatch => "PM_SIZE_MISMATCH",
            PmRefuse::OpenFailed => "PM_OPEN_FAILED",
            PmRefuse::PathMoved => "PM_PATH_MOVED",
            PmRefuse::HashMismatch { .. } => "PM_HASH_MISMATCH",
            PmRefuse::SignatureInvalid(_) => "PM_SIGNATURE_INVALID",
            PmRefuse::SignerUnexpected => "PM_SIGNER_UNEXPECTED",
            PmRefuse::NetModuleLoaded => "PM_NET_MODULE_LOADED",
        }
    }

    /// Exit code: 2 = not configured, 3 = every verification refusal (§4.4).
    pub fn exit(&self) -> u8 {
        match self {
            PmRefuse::ExeNotConfigured => 2,
            _ => 3,
        }
    }

    /// Plain-English sentence (no path, no user name).
    pub fn message(&self) -> String {
        match self {
            PmRefuse::ExeNotConfigured => "no PresentMon exe configured: pass --presentmon <file> or set MBENCH_PRESENTMON to the official PresentMon-2.6.1-x64.exe, alone in a folder of its own".into(),
            PmRefuse::ExeNotFound => "the configured PresentMon exe does not exist".into(),
            PmRefuse::PathRejected => "the PresentMon path must be an absolute path on a fixed local drive (no network, device, `.` or trailing-dot / trailing-space names)".into(),
            PmRefuse::PathReparse => "the PresentMon path goes through a junction, symbolic link or cloud placeholder".into(),
            PmRefuse::PathProtected => "the PresentMon exe sits inside or above a larp package, game, cache or launcher folder".into(),
            PmRefuse::DirUnsafe { files, dirs, other } => {
                format!("the PresentMon exe's folder must hold only that one file; it also holds {files} other file(s), {dirs} folder(s), {other} link/other entr(ies)")
            }
            PmRefuse::DirWeakAcl(f) => format!("the PresentMon exe's folder can be changed by accounts other than you, SYSTEM and Administrators ({f:?})"),
            PmRefuse::SizeMismatch => "the PresentMon exe is not a regular file of the pinned size".into(),
            PmRefuse::OpenFailed => "the PresentMon exe could not be opened read-only with writers denied (is another program writing it?)".into(),
            PmRefuse::PathMoved => "the PresentMon exe's final path differs from the path given".into(),
            PmRefuse::HashMismatch { expected, found } => format!("SHA-256 mismatch: expected {expected}, found {found}"),
            PmRefuse::SignatureInvalid(Some(hr)) => format!("the Authenticode signature did not verify (WinVerifyTrust 0x{:08x})", *hr as u32),
            PmRefuse::SignatureInvalid(None) => "the Authenticode check could not run (wintrust / crypt32 unavailable)".into(),
            PmRefuse::SignerUnexpected => "the exe is not signed by the pinned Intel Corporation certificate".into(),
            PmRefuse::NetModuleLoaded => "a network client module (winhttp / wininet) was loaded into mbench during verification".into(),
        }
    }
}

/// An exe that passed every check, with its deny-write handle still held.
/// Only [`verify`] / [`verify_with`] construct it.
#[derive(Debug)]
pub struct VerifiedExe {
    file: File,
    final_path: PathBuf,
    sha256: [u8; 32],
    signer_o: String,
    flags: Vec<&'static str>,
    /// Test-only (S5-9 / SEC5-6 image-mismatch check): the image path the
    /// post-create check expects instead of `final_path`. Absent from release.
    #[cfg(any(test, feature = "testkit"))]
    test_expect: Option<PathBuf>,
}

impl VerifiedExe {
    pub fn file(&self) -> &File {
        &self.file
    }
    /// Private: the path is never part of shareable output.
    pub fn final_path(&self) -> &Path {
        &self.final_path
    }
    pub fn version(&self) -> &'static str {
        PM_VERSION
    }
    pub fn sha256_hex(&self) -> String {
        hex(&self.sha256)
    }
    pub fn signer_o(&self) -> &str {
        &self.signer_o
    }
    pub fn flags(&self) -> &[&'static str] {
        &self.flags
    }
    /// The image path `spawn` requires of the suspended child (SEC5-6). Always
    /// `final_path` outside tests.
    pub fn expected_image(&self) -> &Path {
        #[cfg(any(test, feature = "testkit"))]
        if let Some(p) = &self.test_expect {
            return p;
        }
        &self.final_path
    }
}

/// S5-9: tests wrap a testkit helper (`spawn-probe.exe`, `fake-presentmon.exe`)
/// in place of PresentMon. No pin, size or signature check. This constructor
/// does not exist in release builds (`testkit` is off there, SEC5-12).
#[cfg(any(test, feature = "testkit"))]
impl VerifiedExe {
    /// Open `path` with the same deny-write hold as [`verify`] and use its
    /// final path. `expect` overrides the image path the post-create check
    /// requires (image-mismatch test).
    pub fn for_test(path: &Path, expect: Option<PathBuf>) -> Option<VerifiedExe> {
        let file = fsread::open_read_deny_write(path).ok()?;
        let final_path = final_path_of(&file)?;
        Some(VerifiedExe { file, final_path, sha256: [0; 32], signer_o: "test".into(), flags: Vec::new(), test_expect: expect })
    }
}

/// §3.2: `--presentmon` first, then `MBENCH_PRESENTMON`; never PATH, never
/// an implicit location.
pub fn locate(arg: Option<&Path>, env: &PmEnv) -> Result<PathBuf, PmRefuse> {
    arg.map(Path::to_path_buf).or_else(|| env.presentmon.clone()).ok_or(PmRefuse::ExeNotConfigured)
}

/// §3.3 against the real pin and the real Authenticode check.
pub fn verify(path: &Path, env: &PmEnv) -> Result<VerifiedExe, PmRefuse> {
    verify_with(path, env, &Pin::PRESENTMON, &WinTrust)
}

fn final_path_of(f: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid handle; sized buffer. VOLUME_NAME_DOS (0) | normalized.
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(f.as_raw_handle()), &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = std::ffi::OsString::from_wide(&buf[..n]).into_string().ok()?;
    let r = s.strip_prefix("\\\\?\\")?;
    if r.to_ascii_uppercase().starts_with("UNC\\") {
        return None;
    }
    Some(PathBuf::from(r))
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// §3.3 with an injected pin and signature verifier (tests).
pub fn verify_with(path: &Path, env: &PmEnv, pin: &Pin, sig: &dyn SigVerifier) -> Result<VerifiedExe, PmRefuse> {
    // a. validator.
    let s = path.to_str().ok_or(PmRefuse::PathRejected)?;
    validate_fixed_path(s, &mut sys::drive_is_fixed).map_err(|_| PmRefuse::PathRejected)?;
    if s.trim() != s {
        return Err(PmRefuse::PathRejected);
    }
    for c in s[3..].split(['\\', '/']) {
        if c.is_empty() || c == "." || c.ends_with('.') || c.ends_with(' ') {
            return Err(PmRefuse::PathRejected);
        }
    }
    // b. no reparse / offline / recall entry anywhere on the path as given.
    let mut cur = PathBuf::new();
    for c in path.components() {
        cur.push(c);
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match fsread::meta(&cur) {
            Some(m) if m.file_attributes() & ATTR_SKIP != 0 => return Err(PmRefuse::PathReparse),
            Some(_) => {}
            None => return Err(PmRefuse::ExeNotFound),
        }
    }
    // c. protected roots and package ancestors.
    let roots = guard::protected_roots(&env.host, None);
    let resolved = guard::check_target(path, &roots).map_err(|e| match e {
        GuardErr::Protected | GuardErr::HoldsPackage => PmRefuse::PathProtected,
        GuardErr::Reparse | GuardErr::CloudSync => PmRefuse::PathReparse,
        _ => PmRefuse::PathRejected,
    })?;
    // d. the folder holds exactly the exe (long names: an 8.3 input is resolved).
    let resolved = resolved.as_path();
    let name = resolved.file_name().ok_or(PmRefuse::PathRejected)?.to_string_lossy().to_lowercase();
    let dir = resolved.parent().ok_or(PmRefuse::PathRejected)?;
    let (mut files, mut dirs, mut other, mut found) = (0usize, 0usize, 0usize, false);
    let rd = std::fs::read_dir(dir).map_err(|_| PmRefuse::ExeNotFound)?;
    for e in rd {
        let e = e.map_err(|_| PmRefuse::DirUnsafe { files, dirs, other: other + 1 })?;
        let p = e.path();
        let m = fsread::meta(&p);
        let reparse = m.as_ref().is_none_or(|m| m.file_attributes() & ATTR_SKIP != 0);
        let is_exe = e.file_name().to_string_lossy().to_lowercase() == name;
        match m {
            _ if reparse => other += 1,
            Some(m) if m.is_file() && is_exe && !found => found = true,
            Some(m) if m.is_file() => files += 1,
            Some(m) if m.is_dir() => dirs += 1,
            _ => other += 1,
        }
    }
    if !found || files + dirs + other > 0 {
        return Err(PmRefuse::DirUnsafe { files, dirs, other });
    }
    // d2. folder owner and DACL.
    acl::check_dir(dir).map_err(PmRefuse::DirWeakAcl)?;
    // e. regular file of the pinned size.
    if !fsread::is_plain_file(path) || fsread::meta(path).map(|m| m.len()) != Some(pin.size) {
        return Err(PmRefuse::SizeMismatch);
    }
    // f. open and hold; identity of the held file.
    let file = fsread::open_read_deny_write(path).map_err(|e| match e {
        ReadErr::Missing => PmRefuse::ExeNotFound,
        ReadErr::NotRegular => PmRefuse::PathReparse,
        _ => PmRefuse::OpenFailed,
    })?;
    if file.metadata().map(|m| m.len()).ok() != Some(pin.size) {
        return Err(PmRefuse::SizeMismatch);
    }
    let final_path = final_path_of(&file).ok_or(PmRefuse::PathMoved)?;
    if !same_path(&final_path, resolved) {
        return Err(PmRefuse::PathMoved);
    }
    // g. hash from the handle.
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut n_total = 0u64;
    loop {
        let n = (&file).read(&mut buf).map_err(|_| PmRefuse::OpenFailed)?;
        if n == 0 {
            break;
        }
        n_total += n as u64;
        h.update(&buf[..n]);
    }
    let digest: [u8; 32] = h.finalize().into();
    if n_total != pin.size {
        return Err(PmRefuse::SizeMismatch);
    }
    if digest != pin.sha256 {
        return Err(PmRefuse::HashMismatch { expected: hex(&pin.sha256), found: hex(&digest) });
    }
    // h. signature from the same handle, file pointer reset first.
    // SAFETY: valid handle; read-side seek only.
    unsafe { SetFilePointerEx(HANDLE(file.as_raw_handle()), 0, None, FILE_BEGIN) }.map_err(|_| PmRefuse::OpenFailed)?;
    let signer = sig.verify(&file, &final_path).map_err(|e| match e {
        SigFail::Invalid(hr) => PmRefuse::SignatureInvalid(Some(hr)),
        SigFail::Unavailable => PmRefuse::SignatureInvalid(None),
        SigFail::NoSigner => PmRefuse::SignerUnexpected,
    })?;
    if !trust::signer_ok(&signer, pin) {
        return Err(PmRefuse::SignerUnexpected);
    }
    // i. SEC5-9 module check.
    let mods = trust::loaded_modules();
    if mods.iter().any(|m| trust::NET_MODULES.contains(&m.as_str())) {
        return Err(PmRefuse::NetModuleLoaded);
    }
    let mut flags = Vec::new();
    if mods.iter().any(|m| m == trust::CRYPTNET) {
        flags.push("PM_CRYPTNET_LOADED");
    }
    Ok(VerifiedExe {
        file,
        final_path,
        sha256: digest,
        signer_o: signer.org,
        flags,
        #[cfg(any(test, feature = "testkit"))]
        test_expect: None,
    })
}
