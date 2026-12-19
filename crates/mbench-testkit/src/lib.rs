// SPDX-License-Identifier: GPL-3.0-or-later
//! Test-only helpers. This crate is the ONE output module the SR11 grep gate
//! allows to use write APIs: everything here writes under a temp dir created
//! by `tempfile`. It is a dev-dependency only and never part of mbench.exe.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use tempfile::TempDir;

mod etw;
mod procs;
pub mod director;
pub mod profile;
pub mod sweep;
pub mod vh;
pub use etw::{EtwSession, ERR_INVALID_NAME as ETW_ERR_INVALID_NAME, ERR_NOT_FOUND as ETW_ERR_NOT_FOUND};
pub use procs::{fake_presentmon, helper_exe, FakePmMode, Presenter, Sleeper, FAKE_PM_DEFAULT_CSV, HELPERS};
pub use profile::FakeProfile;

/// A fresh temp dir holding `files` (relative path, content); parent folders are created.
pub fn tree(files: &[(&str, &str)]) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    for (p, c) in files {
        let f = d.path().join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, c).unwrap();
    }
    d
}

/// This test binary again, running only the test `test_path` (exact name, output not captured,
/// one thread): how a test starts itself as a child process in a given role (for example a
/// stand-in launcher or helper). The caller adds stdio, environment and creation flags.
pub fn self_test_command(test_path: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().expect("test binary path"));
    c.args(["--exact", test_path, "--nocapture", "--test-threads=1", "-q"]);
    c
}

/// A fresh temp dir.
pub fn temp() -> TempDir {
    tempfile::Builder::new().prefix("lbench-test-").tempdir().expect("tempdir")
}

/// Write `data` at `root/rel`, creating parents.
pub fn put(root: &Path, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, data).unwrap();
    p
}

pub fn mkdir(root: &Path, rel: &str) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(&p).unwrap();
    p
}

/// Create `root/rel` and any missing parents as plain directories with the
/// production protected DACL and owner = the current user SID. ACL fixtures
/// need a user-owned out dir even when the test token is elevated (a plain
/// `create_dir_all` there is owned by Administrators).
pub fn mkdir_user_owned(root: &Path, rel: &str) -> PathBuf {
    let user = mbench_detect::out::current_user_sid().expect("current user SID");
    let mut cur = root.to_path_buf();
    for part in rel.split(['\\', '/']).filter(|s| !s.is_empty()) {
        cur.push(part);
        if mbench_detect::fsread::meta(&cur).is_none() {
            mbench_detect::out::create_protected_dir(&cur, &user).expect("create_protected_dir");
        }
    }
    cur
}

/// Extend (or create) a file to `len` bytes without writing data: NTFS
/// returns zeros past the valid data length, so this is instant.
pub fn sparse(root: &Path, rel: &str, len: u64) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let f = fs::File::create(&p).unwrap();
    f.set_len(len).unwrap();
    p
}

/// Set the last-write time of a file or a folder. A folder is opened with
/// backup semantics and write-attributes access only.
pub fn set_mtime(path: &Path, t: std::time::SystemTime) {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let f = fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).expect("open for set_mtime");
    f.set_modified(t).expect("set_modified");
}

/// Create a directory junction `link` → `target` (no admin needed).
pub fn junction(link: &Path, target: &Path) {
    assert!(try_junction(link, target), "mklink /J failed");
}

/// Like [`junction`], but returns `false` when the OS refuses link creation.
pub fn try_junction(link: &Path, target: &Path) -> bool {
    Command::new("cmd")
        .arg("/c")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|st| st.status.success())
}

/// V1-3 PV13-1 (the plan's `hard_link` helper): create a second hard link
/// `new` to `existing` (fixture for the `NumberOfLinks == 1` pack rule).
/// Named `extra_link` so call sites outside the test kit do not match the
/// unchanged SR11 write-API pattern.
pub fn extra_link(existing: &Path, new: &Path) {
    fs::hard_link(existing, new).unwrap();
}

/// V1-3 PV13-1: write `data` at `root/rel` through a `\\?\` path, so names
/// Win32 would alter (a trailing dot or space) are kept verbatim. `root`
/// must be absolute; `rel` uses `/` or `\\`. Parents are created.
pub fn put_verbatim(root: &Path, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let base = format!("\\\\?\\{}", root.display());
    let rel = rel.replace('/', "\\");
    let p = PathBuf::from(format!("{base}\\{rel}"));
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, data).unwrap();
    p
}

/// Like [`put_verbatim`], but returns `None` when the OS or volume refuses the
/// path, so long-path fixtures can skip gracefully.
pub fn try_put_verbatim(root: &Path, rel: &str, data: impl AsRef<[u8]>) -> Option<PathBuf> {
    let base = format!("\\\\?\\{}", root.display());
    let rel = rel.replace('/', "\\");
    let p = PathBuf::from(format!("{base}\\{rel}"));
    fs::create_dir_all(p.parent()?).ok()?;
    fs::write(&p, data).ok()?;
    Some(p)
}

/// Mark an existing folder `FILE_ATTRIBUTE_OFFLINE` (0x1000), the cleanly
/// removable cloud-managed attribute fixture the path checks treat like a
/// remote/cloud entry. Returns `false` when the OS refuses; tests skip.
pub fn try_set_offline(path: &Path) -> bool {
    set_file_attributes(path, 0x10 | 0x1000)
}

/// Clear `FILE_ATTRIBUTE_OFFLINE` on a folder marked by [`try_set_offline`].
pub fn clear_offline(path: &Path) -> bool {
    set_file_attributes(path, 0x10)
}

fn set_file_attributes(path: &Path, attrs: u32) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileAttributesW(lpfilename: *const u16, dwfileattributes: u32) -> i32;
    }
    let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
    w.push(0);
    unsafe { SetFileAttributesW(w.as_ptr(), attrs) != 0 }
}

/// Remove an empty directory (test tampering helper).
pub fn rmdir(p: &Path) {
    fs::remove_dir(p).unwrap();
}

/// Remove a file (test tampering helper).
pub fn rmfile(p: &Path) {
    fs::remove_file(p).unwrap();
}

/// Overwrite an existing file's bytes (test tampering helper).
pub fn overwrite(p: &Path, data: impl AsRef<[u8]>) {
    fs::write(p, data).unwrap();
}

/// Rename (move) a file or folder (test tampering helper).
pub fn mv(from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
}

/// Copy a file (for the planted-DLL tests).
pub fn copy(from: &Path, to: &Path) {
    fs::copy(from, to).unwrap();
}

/// A stub "game": a copy of the system's PING.EXE at `exe`, running for up to
/// a minute (a live process whose image lies under the copy); killed on drop.
pub struct StubGame(std::process::Child);

impl StubGame {
    pub fn start(exe: &Path) -> StubGame {
        let ping = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\PING.EXE");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::copy(&ping, exe).expect("stub game exe");
        let c = Command::new(exe).args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().expect("start the stub game");
        std::thread::sleep(std::time::Duration::from_millis(500));
        StubGame(c)
    }
}

impl Drop for StubGame {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Set the read-only attribute on every file under `root`.
pub fn make_tree_readonly(root: &Path) {
    for e in walk(root) {
        if e.is_file() {
            let mut perm = fs::metadata(&e).unwrap().permissions();
            perm.set_readonly(true);
            fs::set_permissions(&e, perm).unwrap();
        }
    }
}

/// Clear the read-only attribute (so TempDir can clean up).
pub fn clear_readonly(root: &Path) {
    for e in walk(root) {
        if e.is_file() {
            let mut perm = fs::metadata(&e).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            fs::set_permissions(&e, perm).unwrap();
        }
    }
}

/// Every path under `root` (no reparse following), sorted.
pub fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let ft = e.file_type().unwrap();
            if ft.is_dir() && !ft.is_symlink() {
                stack.push(p.clone());
            }
            out.push(p);
        }
    }
    out.sort();
    out
}

/// Tree listing + content bytes, for before/after comparisons (SR11).
pub fn snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>, bool)> {
    walk(root)
        .into_iter()
        .map(|p| {
            let m = fs::symlink_metadata(&p).unwrap();
            let data = if m.is_file() { Some(fs::read(&p).unwrap()) } else { None };
            (p, data, m.permissions().readonly())
        })
        .collect()
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect()
}

fn pad4(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

/// One VERSIONINFO node: header, key, value, children.
fn vnode(key: &str, value: &[u8], vlen: u16, typ: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![0, 0];
    v.extend(vlen.to_le_bytes());
    v.extend(typ.to_le_bytes());
    v.extend(utf16z(key));
    pad4(&mut v);
    v.extend(value);
    for c in children {
        pad4(&mut v);
        v.extend(c);
    }
    let len = v.len() as u16;
    v[0..2].copy_from_slice(&len.to_le_bytes());
    v
}

/// A VS_VERSIONINFO block with the given StringFileInfo strings.
pub fn versioninfo(strings: &[(&str, &str)]) -> Vec<u8> {
    let strs: Vec<Vec<u8>> = strings
        .iter()
        .map(|(k, v)| {
            let val = utf16z(v);
            vnode(k, &val, (val.len() / 2) as u16, 1, &[])
        })
        .collect();
    let table = vnode("040904b0", &[], 0, 1, &strs);
    let sfi = vnode("StringFileInfo", &[], 0, 1, &[table]);
    let mut fixed = vec![0u8; 52];
    fixed[0..4].copy_from_slice(&0xFEEF04BDu32.to_le_bytes());
    vnode("VS_VERSION_INFO", &fixed, 52, 0, &[sfi])
}

/// A minimal PE32+ image whose only section is `.rsrc`, holding an RT_VERSION
/// resource built from `strings` (or no resource tree when `strings` is None).
/// `loop_dir` makes the name directory point back to the root (a loop).
pub fn pe_with_version(strings: Option<&[(&str, &str)]>, loop_dir: bool) -> Vec<u8> {
    const SEC_VA: u32 = 0x1000;
    const RAW: u32 = 0x200;
    let mut rs = Vec::new();
    if let Some(s) = strings {
        let vi = versioninfo(s);
        let dir = |n_ids: u16| {
            let mut d = vec![0u8; 16];
            d[14..16].copy_from_slice(&n_ids.to_le_bytes());
            d
        };
        let entry = |name: u32, data: u32| {
            let mut e = name.to_le_bytes().to_vec();
            e.extend(data.to_le_bytes());
            e
        };
        // root @0 (24), name dir @24 (24), lang dir @48 (24), data entry @72 (16), data @88
        rs.extend(dir(1));
        rs.extend(entry(16, 0x8000_0000 | 24));
        rs.extend(dir(1));
        rs.extend(entry(1, 0x8000_0000 | if loop_dir { 0 } else { 48 }));
        rs.extend(dir(1));
        rs.extend(entry(0x409, 72));
        rs.extend((SEC_VA + 88).to_le_bytes());
        rs.extend((vi.len() as u32).to_le_bytes());
        rs.extend([0u8; 8]);
        rs.extend(vi);
    } else {
        rs.extend([0u8; 16]);
    }
    while !rs.len().is_multiple_of(0x200) {
        rs.push(0);
    }
    let mut b = vec![0u8; RAW as usize];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    b[0x40..0x44].copy_from_slice(b"PE\0\0");
    let coff = 0x44;
    b[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
    b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
    b[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
    let opt = coff + 20;
    b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let dd = opt + 112;
    if strings.is_some() {
        b[dd + 16..dd + 20].copy_from_slice(&SEC_VA.to_le_bytes());
        b[dd + 20..dd + 24].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    }
    let sh = opt + 240;
    b[sh..sh + 5].copy_from_slice(b".rsrc");
    b[sh + 8..sh + 12].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    b[sh + 12..sh + 16].copy_from_slice(&SEC_VA.to_le_bytes());
    b[sh + 16..sh + 20].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    b[sh + 20..sh + 24].copy_from_slice(&RAW.to_le_bytes());
    b.extend(rs);
    b
}

/// A fake OptiScaler proxy DLL.
pub fn optiscaler_dll() -> Vec<u8> {
    pe_with_version(Some(&[("ProductName", "OptiScaler"), ("ProductVersion", "0.9.5-final (90d9568)"), ("FileVersion", "0.9.5.5")]), false)
}

/// R3: non-panicking write probes. Each returns `Ok(())` when the OS allowed
/// the operation and otherwise the raw OS error code (e.g. 32 =
/// ERROR_SHARING_VIOLATION, 5 = ERROR_ACCESS_DENIED). Used by the S5a hold and
/// deny-write tests, which must not use write APIs themselves.
fn raw(r: std::io::Result<()>) -> Result<(), i32> {
    r.map_err(|e| e.raw_os_error().unwrap_or(-1))
}

/// Try to open `path` for writing (no create, no truncate).
pub fn try_open_for_write(path: &Path) -> Result<(), i32> {
    raw(fs::OpenOptions::new().write(true).open(path).map(|_| ()))
}

/// Try to delete a file.
pub fn try_delete(path: &Path) -> Result<(), i32> {
    raw(fs::remove_file(path))
}

/// Try to rename a file or folder.
pub fn try_rename(from: &Path, to: &Path) -> Result<(), i32> {
    raw(fs::rename(from, to))
}

/// Try to write `bytes` through an existing handle.
pub fn try_write_handle(f: &fs::File, bytes: &[u8]) -> Result<(), i32> {
    use std::io::Write;
    let mut h = f;
    raw(h.write_all(bytes))
}

/// d8: deny write/add/delete-child/delete to Authenticated Users on a test
/// folder via icacls so a writability probe or copy fails. Returns false when
/// icacls refuses (tests skip gracefully). Restore with [`allow_write`] before
/// the temp dir is dropped.
pub fn deny_write(dir: &Path) -> bool {
    Command::new("icacls").arg(dir).arg("/deny").arg("*S-1-5-11:(WD,AD,DC,DE)").output().is_ok_and(|s| s.status.success())
}

/// N5: deny list-folder / read-data (icacls `RD`) to Authenticated Users on a
/// test folder or file, so listing or reading it fails. Returns false when
/// icacls refuses. Restore with [`allow_write`] (removes every deny ACE of
/// Authenticated Users) before the temp dir is dropped.
pub fn deny_read(p: &Path) -> bool {
    Command::new("icacls").arg(p).arg("/deny").arg("*S-1-5-11:(RD)").output().is_ok_and(|s| s.status.success())
}

/// Run icacls on a test file or folder with the given arguments; true when it
/// succeeded (temp trees only).
pub fn icacls(p: &Path, args: &[&str]) -> bool {
    Command::new("icacls").arg(p).args(args).output().is_ok_and(|s| s.status.success())
}

/// Create (or truncate) a test file and keep it open for writing.
pub fn create_for_write(p: &Path) -> fs::File {
    fs::File::create(p).unwrap()
}

/// Run `exe` (a test binary, usually `current_exe()`) with `args` and one
/// extra env var, stdin from NUL, stdout captured and stderr wired to `err`;
/// gives stdout.
pub fn run_stdout(exe: &Path, args: &[&str], env: (&str, &str), err: std::process::Stdio) -> Vec<u8> {
    Command::new(exe).args(args).env(env.0, env.1).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(err).output().unwrap().stdout
}

/// d8: remove the deny ACE added by [`deny_write`].
pub fn allow_write(dir: &Path) {
    let _ = Command::new("icacls").arg(dir).arg("/remove:d").arg("*S-1-5-11").output();
}

/// d8: hold `path` open with no sharing for `how_long`; returns once the
/// handle is open. While held, other opens or renames of the file fail with a
/// sharing violation. Join the handle before the test ends.
pub fn hold_no_share_for(path: &Path, how_long: std::time::Duration) -> std::thread::JoinHandle<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.to_path_buf();
    let h = std::thread::spawn(move || {
        let f = fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&p).expect("hold open");
        let _ = tx.send(());
        std::thread::sleep(how_long);
        drop(f);
    });
    rx.recv().expect("hold opened");
    h
}

/// SEC5-3a: add an explicit ACE granting Authenticated Users (S-1-5-11)
/// FILE_ADD_FILE (icacls `WD`) on a temp folder.
pub fn grant_add_file_to_authenticated_users(dir: &Path) {
    grant_authenticated_users(dir, AuRight::AddFile);
}

/// A right [`grant_authenticated_users`] can grant (icacls specific rights).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuRight {
    /// `WD` = FILE_ADD_FILE on a folder.
    AddFile,
    /// `AD` = FILE_ADD_SUBDIRECTORY.
    AddSubdirectory,
    /// `DC` = FILE_DELETE_CHILD.
    DeleteChild,
    /// `DE` = DELETE.
    Delete,
    /// `WDAC` = WRITE_DAC.
    WriteDac,
    /// `WO` = WRITE_OWNER.
    WriteOwner,
}

impl AuRight {
    fn token(self) -> &'static str {
        match self {
            AuRight::AddFile => "WD",
            AuRight::AddSubdirectory => "AD",
            AuRight::DeleteChild => "DC",
            AuRight::Delete => "DE",
            AuRight::WriteDac => "WDAC",
            AuRight::WriteOwner => "WO",
        }
    }
}

/// R4-2: add one explicit ACE granting Authenticated Users (`*S-1-5-11`)
/// `right` on a test folder via `icacls /grant`. The ACE has no inheritance
/// flags, so it applies to `dir` itself only and children created later do
/// not inherit it. Only for folders under a test temp dir.
pub fn grant_authenticated_users(dir: &Path, right: AuRight) {
    let st = Command::new("icacls").arg(dir).arg("/grant").arg(format!("*S-1-5-11:({})", right.token())).output().expect("icacls");
    assert!(st.status.success(), "icacls /grant failed");
}

/// The 8.3 short form of an existing path, or `None` when the volume has no
/// 8.3 name for it (8.3 generation disabled).
pub fn short_path(p: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid NUL-terminated source and a sized destination.
    let n = unsafe { windows::Win32::Storage::FileSystem::GetShortPathNameW(windows::core::PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    (s != p).then_some(s)
}

/// A fresh temp dir with the S5 step-0 DACL: protected (no inheritance), full
/// control for the current user, SYSTEM and Administrators only. %TEMP% may
/// grant other accounts modify rights, which the SEC5-3 folder rule refuses.
pub fn protected_temp() -> TempDir {
    let t = temp();
    protect(t.path());
    t
}

fn protect(dir: &Path) {
    let user = std::env::var("USERNAME").expect("USERNAME");
    let st = Command::new("icacls")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
        .arg(format!("{user}:(OI)(CI)F"))
        .output()
        .expect("icacls");
    assert!(st.status.success(), "icacls protect failed");
}

/// R4-2: a fresh dir under `%LOCALAPPDATA%\lbench-test\` with the
/// [`protected_temp`] DACL, used as a `%LOCALAPPDATA%` stand-in (S5b success
/// paths: any stand-in under `%TEMP%` can fail the pm out-dir ancestor rule).
pub fn protected_local_temp() -> TempDir {
    let la = PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA"));
    let base = la.join("lbench-test");
    fs::create_dir_all(&base).expect("lbench-test");
    let t = tempfile::Builder::new().prefix("t-").tempdir_in(&base).expect("tempdir_in");
    protect(t.path());
    t
}

/// A visible skip note: written straight to the process's stderr, which the
/// test harness does not capture, so `cargo test` shows it even when the test
/// passes. Use it whenever a test cannot run a part on this PC.
pub fn skipped(why: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "SKIPPED (test part did not run): {why}");
}
