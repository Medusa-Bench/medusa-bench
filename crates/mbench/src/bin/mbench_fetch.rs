// SPDX-License-Identifier: GPL-3.0-or-later
//! RB12: `mbench-fetch`, the one-click online helper for pinned third-party
//! tools. It downloads only a closed, compiled-in asset list (today:
//! `presentmon`, the pinned PresentMon 2.6.1 exe from its official GitHub
//! release), verifies its exact size and SHA-256 before placing anything, and
//! never overwrites a different file.
//!
//! R31: `mbench-fetch update check` / `update download` read the closed
//! update manifest `https://medusabench.com/downloads/latest.json`
//! (`mbench-update/1`), compare its build tag with this build's compile-time
//! tag (`MBENCH_BUILD_TAG`), and can download the release zip into the user
//! store (`<store_dir>\updates\`), verifying exact size and SHA-256 first. It
//! never executes anything and never replaces any program file.
//!
//! Network code lives only here, in its own binary crate root: neither
//! `mbench.exe` nor `mbench-fetch.exe` statically imports winhttp.dll /
//! wininet.dll / ws2_32.dll (A#11). winhttp.dll is loaded at run time from
//! System32 only and its entry points are resolved with GetProcAddress, so a
//! planted winhttp.dll beside the exe is never loaded.
//!
//! Output contract (the launcher reads it): detail lines, then exactly one
//! last line, `OK: <plain sentence>` (exit 0) or `REFUSED <CODE>: <plain
//! sentence>` (exit 3).

use mbench_detect::config;
use mbench_detect::fsread;
use mbench_detect::guard::{self, GuardErr};
use mbench_detect::paths::cmp_form;
use mbench_detect::scan::HostEnv;
use mbench_detect::sys;
use mbench_presentmon::pin::{PM_ASSET, PM_SHA256, PM_SIZE, PM_VERSION};
use std::cmp::Ordering;
use std::ffi::c_void;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

// WinHTTP constants and entry points are used through run-time loading, so the
// crate's WinHTTP feature is not enabled; the values match winhttp.h.
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
const WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;
const WINHTTP_OPTION_AUTOLOGON_POLICY: u32 = 77;
const WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH: u32 = 2;
const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
const WINHTTP_DISABLE_COOKIES: u32 = 1;
const WINHTTP_DISABLE_AUTHENTICATION: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const WINHTTP_OPTION_URL: u32 = 34;

type FnOpen = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> *mut c_void;
type FnSetTimeouts = unsafe extern "system" fn(*mut c_void, i32, i32, i32, i32) -> i32;
type FnSetOption = unsafe extern "system" fn(*mut c_void, u32, *const c_void, u32) -> i32;
type FnConnect = unsafe extern "system" fn(*mut c_void, *const u16, u16, u32) -> *mut c_void;
type FnOpenRequest = unsafe extern "system" fn(*mut c_void, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> *mut c_void;
type FnSendRequest = unsafe extern "system" fn(*mut c_void, *const u16, u32, *const c_void, u32, u32, usize) -> i32;
type FnReceiveResponse = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
type FnQueryHeaders = unsafe extern "system" fn(*mut c_void, u32, *const u16, *mut c_void, *mut u32, *mut u32) -> i32;
type FnQueryOption = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, *mut u32) -> i32;
type FnReadData = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> i32;
type FnCloseHandle = unsafe extern "system" fn(*mut c_void) -> i32;

/// The System32 winhttp.dll loaded at run time. The module handle is kept
/// (as an integer so the table can live in a `OnceLock`) and FreeLibrary is
/// never called, so the DLL stays loaded for the whole process.
struct WinHttpApi {
    _module: usize,
    open: FnOpen,
    set_timeouts: FnSetTimeouts,
    set_option: FnSetOption,
    connect: FnConnect,
    open_request: FnOpenRequest,
    send_request: FnSendRequest,
    receive_response: FnReceiveResponse,
    query_headers: FnQueryHeaders,
    query_option: FnQueryOption,
    read_data: FnReadData,
    close_handle: FnCloseHandle,
}

fn load_winhttp() -> Option<WinHttpApi> {
    let dll = wide("winhttp.dll");
    // SAFETY: System32-only search; the module handle is kept in WinHttpApi for the process lifetime.
    let m: HMODULE = unsafe { LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    macro_rules! sym {
        ($n:literal, $t:ty) => {{
            // SAFETY: static NUL-terminated export name; the signature below is the documented one.
            let p = unsafe { GetProcAddress(m, windows::core::s!($n)) }?;
            // SAFETY: the exported WinHTTP function has exactly this signature.
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p) }
        }};
    }
    Some(WinHttpApi {
        _module: m.0 as usize,
        open: sym!("WinHttpOpen", FnOpen),
        set_timeouts: sym!("WinHttpSetTimeouts", FnSetTimeouts),
        set_option: sym!("WinHttpSetOption", FnSetOption),
        connect: sym!("WinHttpConnect", FnConnect),
        open_request: sym!("WinHttpOpenRequest", FnOpenRequest),
        send_request: sym!("WinHttpSendRequest", FnSendRequest),
        receive_response: sym!("WinHttpReceiveResponse", FnReceiveResponse),
        query_headers: sym!("WinHttpQueryHeaders", FnQueryHeaders),
        query_option: sym!("WinHttpQueryOption", FnQueryOption),
        read_data: sym!("WinHttpReadData", FnReadData),
        close_handle: sym!("WinHttpCloseHandle", FnCloseHandle),
    })
}

fn winhttp() -> Option<&'static WinHttpApi> {
    static API: OnceLock<Option<WinHttpApi>> = OnceLock::new();
    API.get_or_init(load_winhttp).as_ref()
}

const USER_AGENT: &str = "mbench-fetch/0.1";
/// Small floor above the pinned size for a server that pads the response.
const SIZE_SLACK: u64 = 4 * 1024;
const READ_CHUNK: usize = 16 * 1024;
/// This build's compile-time tag (set by `crates/mbench/build.rs` from
/// `MBENCH_BUILD_TAG`, default `v0.1.0-rc1`).
const BUILD_TAG: &str = env!("MBENCH_BUILD_TAG");
const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");
const UPDATE_SCHEMA: &str = "mbench-update/1";
const MANIFEST_URL: &str = "https://medusabench.com/downloads/latest.json";
const MANIFEST_HOST: &str = "medusabench.com";
const MANIFEST_PATH: &str = "/downloads/latest.json";
/// Maximum manifest response size (64 KiB).
const MANIFEST_MAX: u64 = 64 * 1024;
/// Maximum release zip size allowed by the manifest (256 MiB).
const UPDATE_ZIP_MAX: u64 = 256 * 1024 * 1024;
/// Releases path of the one GitHub repository allowed to host release zips and notes (exact case).
/// Zips are accepted only under `{UPDATE_RELEASES_PATH}/download/<build tag>/`.
const UPDATE_RELEASES_PATH: &str = "/Medusa-Bench/medusa-bench/releases";
/// Hosts an update zip download may end on after HTTPS redirects.
const ZIP_REDIRECT_HOSTS: &[&str] = &["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"];
const HELP: &str = "\
mbench-fetch: download a pinned third-party helper or an update for Medusa Bench.

Usage:
  mbench-fetch presentmon [--out <file>]
  mbench-fetch update check [--json]
  mbench-fetch update download [--out <dir/file>]

Assets (closed list; only the pinned SHA-256 and size are accepted):
  presentmon   PresentMon 2.6.1 (PresentMon-2.6.1-x64.exe)

Update commands:
  update check     Ask medusabench.com/downloads/latest.json whether a newer build is published.
                   --json prints one JSON detail line before the final OK:/REFUSED line.
  update download  Download the published update zip into the updates folder (or --out) after
                   checking its exact size and SHA-256. It is never run or extracted.

Options:
  --out <dir/file>  Where to save it. For presentmon the default is
                    <user data folder>\\mbench\\presentmon\\PresentMon-2.6.1-x64.exe.
                    For update download the default is
                    <user data folder>\\mbench\\updates\\medusa-bench-<build_tag>.zip.
  -h, --help        Show this help

The asset URL and the manifest URL are compiled in: there is no URL, proxy or
environment override. A file is written to a fresh temp file beside the
destination and renamed into place only after its size and SHA-256 match. An
existing file with other bytes is never overwritten.

Exit codes: 0 ok, 3 refused (last line starts with REFUSED <CODE>:).";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    code: &'static str,
    text: String,
}

fn refuse<T>(code: &'static str, text: &str) -> Result<T, Refusal> {
    Err(Refusal { code, text: text.to_string() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asset {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    size: u64,
    sha256: [u8; 32],
}

/// The closed asset list. Nothing else can be fetched; the URL is not
/// overridable by arguments or environment.
const ASSETS: &[Asset] = &[Asset {
    name: "presentmon",
    version: PM_VERSION,
    url: "https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe",
    size: PM_SIZE,
    sha256: PM_SHA256,
}];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Expected {
    size: u64,
    sha256: [u8; 32],
}

impl Asset {
    fn expected(self) -> Expected {
        Expected { size: self.size, sha256: self.sha256 }
    }
}

fn lookup_asset(name: &str) -> Result<&'static Asset, Refusal> {
    ASSETS
        .iter()
        .find(|a| a.name == name)
        .ok_or(Refusal { code: "FETCH_ASSET_UNKNOWN", text: "Unknown asset. The only asset is presentmon.".into() })
}

/// Split a fixed `https://host/path` URL. Refuses anything but HTTPS without
/// userinfo or control characters.
fn parse_https_url(url: &str) -> Result<(&str, &str), Refusal> {
    let bad = || Refusal { code: "FETCH_HTTP_FAILED", text: "The asset URL is not a plain HTTPS address; refusing to download.".into() };
    let rest = url.strip_prefix("https://").ok_or_else(bad)?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') || authority.chars().any(|c| c.is_control()) || authority.contains('\\') {
        return Err(bad());
    }
    if !path.starts_with('/') || path.chars().any(|c| (c as u32) < 0x20 || c == '\\' || c == ' ') {
        return Err(bad());
    }
    Ok((authority, path))
}

/// The public `https://` host/path of an asset; used by the downloader.
fn asset_endpoint(asset: &Asset) -> Result<(&'static str, &'static str), Refusal> {
    let (host, path) = parse_https_url(asset.url)?;
    // `asset.url` is a `&'static str`, so both slices are static too.
    Ok((host, path))
}

enum Parsed {
    Help,
    Fetch { asset: &'static Asset, out: Option<String> },
    UpdateCheck { json: bool },
    UpdateDownload { out: Option<String> },
}

fn usage<T>(text: &str) -> Result<T, Refusal> {
    refuse("FETCH_USAGE", text)
}

fn parse_update_cli(args: &[String]) -> Result<Parsed, Refusal> {
    let Some(sub) = args.first() else {
        return usage("Give an update command (check or download). Run with --help for usage.");
    };
    let rest = &args[1..];
    match sub.as_str() {
        "check" => {
            let mut json = false;
            for a in rest {
                if a == "--json" {
                    if json {
                        return usage("--json was given twice.");
                    }
                    json = true;
                } else {
                    return usage("Unknown option for update check; only --json is accepted (no URL, proxy or environment override).");
                }
            }
            Ok(Parsed::UpdateCheck { json })
        }
        "download" => {
            let mut out: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                let a = &rest[i];
                if a == "--out" {
                    if out.is_some() {
                        return usage("--out was given twice.");
                    }
                    i += 1;
                    let Some(v) = rest.get(i) else { return usage("--out needs a folder or file path.") };
                    if v.is_empty() {
                        return usage("--out needs a folder or file path.");
                    }
                    out = Some(v.clone());
                } else if let Some(v) = a.strip_prefix("--out=") {
                    if out.is_some() {
                        return usage("--out was given twice.");
                    }
                    if v.is_empty() {
                        return usage("--out needs a folder or file path.");
                    }
                    out = Some(v.to_string());
                } else {
                    return usage("Unknown option for update download; only --out is accepted (no URL, proxy or environment override).");
                }
                i += 1;
            }
            Ok(Parsed::UpdateDownload { out })
        }
        _ => usage("Give 'update check' or 'update download'. Run with --help for usage."),
    }
}

fn parse_cli(args: &[String]) -> Result<Parsed, Refusal> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Parsed::Help);
    }
    if args.is_empty() {
        return usage("Give an asset name (presentmon) or an update command. Run with --help for usage.");
    }
    if args[0] == "update" {
        return parse_update_cli(&args[1..]);
    }
    let mut asset_name: Option<&str> = None;
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--out" {
            if out.is_some() {
                return usage("--out was given twice.");
            }
            i += 1;
            let Some(v) = args.get(i) else { return usage("--out needs a file path.") };
            if v.is_empty() {
                return usage("--out needs a file path.");
            }
            out = Some(v.clone());
        } else if let Some(v) = a.strip_prefix("--out=") {
            if out.is_some() {
                return usage("--out was given twice.");
            }
            if v.is_empty() {
                return usage("--out needs a file path.");
            }
            out = Some(v.to_string());
        } else if a.starts_with('-') {
            return usage("Unknown option; only the pinned asset URL is used (no URL, proxy or environment override).");
        } else if asset_name.is_none() {
            asset_name = Some(a.as_str());
        } else {
            return usage("Only one asset name can be given.");
        }
        i += 1;
    }
    let Some(name) = asset_name else { return usage("Give an asset name (presentmon). Run with --help for usage.") };
    let asset = lookup_asset(name)?;
    Ok(Parsed::Fetch { asset, out })
}

fn out_invalid<T>() -> Result<T, Refusal> {
    refuse("FETCH_OUT_INVALID", "The output path must be an absolute path on a local fixed drive, without links, device names or dots.")
}

/// Validate the `--out` text as a plain fixed-drive file path.
fn validate_out_string(raw: &str, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<PathBuf, Refusal> {
    if raw.is_empty() || raw.ends_with('\\') || raw.ends_with('/') {
        return out_invalid();
    }
    let p = config::check_path(raw, drive_ok).map_err(|_| Refusal { code: "FETCH_OUT_INVALID", text: "The output path must be an absolute path on a local fixed drive, without links, device names or dots.".into() })?;
    if p.file_name().is_none() {
        return out_invalid();
    }
    Ok(p)
}

fn path_under(dest: &Path, root: &Path) -> bool {
    let d = cmp_form(&dest.to_string_lossy());
    let r = cmp_form(&root.to_string_lossy());
    d == r || d.strip_prefix(&r).is_some_and(|rest| rest.starts_with('\\'))
}

fn guard_refusal(e: GuardErr) -> Refusal {
    let text = match e {
        GuardErr::Protected => "The output path is inside, around or on top of a protected launcher or game folder.",
        GuardErr::HoldsPackage => "The output path is inside a larp package folder.",
        GuardErr::Reparse => "The output path goes through a link or junction.",
        GuardErr::CloudSync => "The output path is in a folder managed by OneDrive or another cloud sync. Move it to a local folder and try again.",
        _ => "The output path must be an absolute path on a local fixed drive, without links, device names or dots.",
    };
    Refusal { code: "FETCH_OUT_INVALID", text: text.into() }
}

#[derive(Debug)]
struct PreparedOut {
    path: PathBuf,
    /// When the parent is missing (only allowed under the user's store):
    /// the existing plain root to create the missing folders under.
    create_root: Option<PathBuf>,
}

/// Validate the destination path, including plain-chain and guard checks. Does
/// not create or download anything. Missing parent folders are allowed only at
/// or below the per-user store folder.
fn prepare_out_path(out: Option<&str>, env: &HostEnv, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<PreparedOut, Refusal> {
    let default = env.local_appdata.as_deref().map(|la| config::store_dir(la).join("presentmon").join(PM_ASSET));
    prepare_dest(out, default, env, drive_ok)
}

fn prepare_dest(out: Option<&str>, default_path: Option<PathBuf>, env: &HostEnv, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<PreparedOut, Refusal> {
    let raw = match out {
        Some(s) => s.to_string(),
        None => {
            let Some(p) = default_path else {
                return refuse("FETCH_OUT_INVALID", "No output file was given and Windows did not say where your user data folder is.");
            };
            let Some(s) = p.to_str() else { return out_invalid() };
            s.to_string()
        }
    };
    let candidate = validate_out_string(&raw, drive_ok)?;
    let roots = guard::protected_roots(env, None);
    let resolved = guard::check_target(&candidate, &roots).map_err(guard_refusal)?;
    let dest = resolved.as_path().to_path_buf();
    let store = env.local_appdata.as_deref().map(|la| guard::resolve(&config::store_dir(la)));
    let under_store = store.as_deref().is_some_and(|s| path_under(&dest, s));

    let all: Vec<_> = dest.components().collect();
    if all.is_empty() {
        return out_invalid();
    }
    let last_idx = all.len() - 1;
    let mut cur = PathBuf::new();
    let mut missing_seen = false;
    let mut missing_parent = false;
    for (idx, c) in all.iter().enumerate() {
        cur.push(c.as_os_str());
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let is_last = idx == last_idx;
        match fsread::meta(&cur) {
            None => {
                if is_last {
                    continue;
                }
                if !under_store || !store.as_deref().is_some_and(|s| path_under(&cur, s)) {
                    return refuse("FETCH_OUT_INVALID", "The parent folder of the output file does not exist.");
                }
                missing_seen = true;
                missing_parent = true;
            }
            Some(_) => {
                if missing_seen {
                    return out_invalid();
                }
                if is_last {
                    if !fsread::is_plain_file(&cur) {
                        return refuse("FETCH_OUT_INVALID", "The output path exists and is not a plain file.");
                    }
                } else if !fsread::is_plain_dir(&cur) {
                    return refuse("FETCH_OUT_INVALID", "The output path goes through something that is not a plain folder.");
                }
            }
        }
    }
    let create_root = if missing_parent {
        match env.local_appdata.as_deref() {
            Some(la) => Some(guard::resolve(la)),
            None => return out_invalid(),
        }
    } else {
        None
    };
    Ok(PreparedOut { path: dest, create_root })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DestState {
    Missing,
    AlreadyOk,
}

/// If `dest` already exists: exact pinned file -> `AlreadyOk`; any other plain
/// file -> `FETCH_ALREADY_DIFFERENT`; anything non-plain -> invalid.
fn inspect_dest(dest: &Path, want: &Expected) -> Result<DestState, Refusal> {
    if !fsread::exists_nofollow(dest) {
        return Ok(DestState::Missing);
    }
    if !fsread::is_plain_file(dest) {
        return refuse("FETCH_OUT_INVALID", "The output path exists and is not a plain file.");
    }
    match fsread::sha256_file(dest, Some(want.size)) {
        Ok((h, n)) if n == want.size && h.eq_ignore_ascii_case(&fsread::hex(&want.sha256)) => Ok(DestState::AlreadyOk),
        _ => refuse("FETCH_ALREADY_DIFFERENT", "A different file is already at the output path, so it was not overwritten."),
    }
}

fn within_cap(total: u64, expected: u64) -> bool {
    total <= expected.saturating_add(SIZE_SLACK)
}

fn content_length_check(len: Option<u64>, expected: u64) -> Result<(), Refusal> {
    if let Some(n) = len {
        if n > expected.saturating_add(SIZE_SLACK) {
            return refuse("FETCH_TOO_LARGE", "The download is larger than the pinned file allows, so it was stopped.");
        }
        if n != expected {
            return refuse("FETCH_SIZE_MISMATCH", "The download announced a different size than the pinned file.");
        }
    }
    Ok(())
}

fn verify_downloaded(bytes: &[u8], want: &Expected) -> Result<String, Refusal> {
    if bytes.len() as u64 != want.size {
        return refuse("FETCH_SIZE_MISMATCH", "The downloaded file size does not match the pinned file, so it was not saved.");
    }
    let got = fsread::sha256_bytes(bytes);
    if got != fsread::hex(&want.sha256) {
        return refuse("FETCH_HASH_MISMATCH", "The downloaded file is not the pinned build (SHA-256 mismatch), so it was not saved.");
    }
    Ok(got)
}

/// Verify `bytes`, then place them at `dest` unless an identical file is
/// already there. Returns (sha256, already_in_place).
fn place_downloaded(dest: &Path, bytes: &[u8], want: &Expected) -> Result<(String, bool), Refusal> {
    let sha = verify_downloaded(bytes, want)?;
    if inspect_dest(dest, want)? == DestState::AlreadyOk {
        return Ok((sha, true));
    }
    match mbench_setup::place_new_file(dest, bytes) {
        Ok(()) => Ok((sha, false)),
        // AlreadyExists means the destination appeared meanwhile only when it
        // is actually there; temp-name exhaustion is a write failure.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && fsread::exists_nofollow(dest) => refuse("FETCH_ALREADY_DIFFERENT", "A different file is already at the output path, so it was not overwritten."),
        Err(_) => refuse("FETCH_WRITE_FAILED", "The verified download could not be saved to the output path."),
    }
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            if let Some(api) = winhttp() {
                // SAFETY: handle from WinHttpOpen/Connect/OpenRequest, closed once here.
                unsafe {
                    let _ = (api.close_handle)(self.0);
                }
            }
        }
    }
}

fn check_handle(h: *mut c_void, what: &str) -> Result<Handle, Refusal> {
    if h.is_null() {
        Err(http_refusal(what))
    } else {
        Ok(Handle(h))
    }
}

fn http_refusal(what: &str) -> Refusal {
    Refusal { code: "FETCH_HTTP_FAILED", text: format!("The download could not complete ({what}). Check your internet connection and try again.") }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn set_u32_option(api: &WinHttpApi, handle: *mut c_void, option: u32, value: u32, what: &str) -> Result<(), Refusal> {
    let bytes = value.to_le_bytes();
    // SAFETY: handle is a live WinHTTP handle; the 4-byte buffer lives across the call.
    let ok = unsafe { (api.set_option)(handle, option, bytes.as_ptr() as *const c_void, bytes.len() as u32) } != 0;
    if ok {
        Ok(())
    } else {
        Err(http_refusal(what))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyLimit {
    /// Exact expected size with the small padding slack (pinned assets and update zips).
    Pinned(u64),
    /// Hard cap with no expected size (the manifest).
    Cap(u64),
}

fn body_limit_len_check(limit: BodyLimit, len: Option<u64>) -> Result<(), Refusal> {
    match limit {
        BodyLimit::Pinned(n) => content_length_check(len, n),
        BodyLimit::Cap(max) => {
            if len.is_some_and(|n| n > max) {
                return refuse("FETCH_TOO_LARGE", "The download is larger than allowed, so it was stopped.");
            }
            Ok(())
        }
    }
}

fn body_limit_ok(limit: BodyLimit, total: u64) -> bool {
    match limit {
        BodyLimit::Pinned(n) => within_cap(total, n),
        BodyLimit::Cap(max) => total <= max,
    }
}

fn final_url_check(text: &str, final_hosts: Option<&[&str]>) -> Result<(), Refusal> {
    if !text.starts_with("https://") {
        return refuse("FETCH_HTTP_FAILED", "The download did not stay on HTTPS; refusing the file.");
    }
    if let Some(hosts) = final_hosts {
        let ok = parse_https_url(text).map(|(host, _)| hosts.contains(&host)).unwrap_or(false);
        if !ok {
            return refuse("FETCH_HTTP_FAILED", "The download ended on an unexpected host; refusing the file.");
        }
    }
    Ok(())
}

/// Download one HTTPS URL with WinHTTP. The redirect policy refuses HTTPS ->
/// HTTP, cookies and authentication are disabled, the content length and
/// stream are bounded by `limit`, and when `final_hosts` is given the reported
/// final URL must be HTTPS on one of those hosts. Only the response bytes are
/// returned (the caller verifies size and SHA-256 before writing anything).
fn http_get(host: &str, path: &str, limit: BodyLimit, final_hosts: Option<&[&str]>) -> Result<Vec<u8>, Refusal> {
    let Some(api) = winhttp() else {
        return Err(http_refusal("could not start WinHTTP"));
    };
    let agent = wide(USER_AGENT);
    // SAFETY: all pointers are valid for the call; WinHTTP handles are wrapped and closed on drop.
    let session = check_handle(unsafe { (api.open)(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0) }, "could not start WinHTTP")?;
    // SAFETY: live session handle.
    if unsafe { (api.set_timeouts)(session.0, 15_000, 15_000, 15_000, 30_000) } == 0 {
        return Err(http_refusal("could not set timeouts"));
    }
    set_u32_option(api, session.0, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, "could not set the HTTPS redirect policy")?;
    set_u32_option(api, session.0, WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, "could not set the logon policy")?;

    let host_w = wide(host);
    // SAFETY: live session handle, NUL-terminated host.
    let connect = check_handle(unsafe { (api.connect)(session.0, host_w.as_ptr(), 443, 0) }, "could not connect to the download server")?;
    let get_w = wide("GET");
    let path_w = wide(path);
    // SAFETY: live connect handle, NUL-terminated verb and path; HTTPS flag set, no referrer/accept types.
    let req = check_handle(
        unsafe { (api.open_request)(connect.0, get_w.as_ptr(), path_w.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) },
        "could not create the HTTPS request",
    )?;
    // SAFETY: live request handle; 4-byte option value lives across the call.
    if let Err(_e) = set_u32_option(api, req.0, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION, "") {
        // WinHTTP versions differ on this option; the request sets no cookies
        // and no credentials, so the download stays credential-free either way.
    }
    // SAFETY: live request handle; GET with no body or extra headers.
    if unsafe { (api.send_request)(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) } == 0 {
        return Err(http_refusal("could not send the request"));
    }
    // SAFETY: live request handle.
    if unsafe { (api.receive_response)(req.0, std::ptr::null_mut()) } == 0 {
        return Err(http_refusal("no response from the server"));
    }

    let mut status = 0u32;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: live request handle, out-buffer and size match.
    let status_ok = unsafe {
        (api.query_headers)(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut status_len,
            std::ptr::null_mut(),
        )
    } != 0;
    if !status_ok {
        return Err(http_refusal("could not read the HTTP status"));
    }
    if status != 200 {
        return Err(Refusal { code: "FETCH_HTTP_FAILED", text: format!("The download server answered with HTTP {status}, not 200.") });
    }

    // Defence in depth: if WinHTTP reports the final URL, it must still be HTTPS
    // (and on an allowlisted host when the caller requires it).
    let mut url_buf = [0u16; 2048];
    let mut url_len = (url_buf.len() * 2) as u32;
    // SAFETY: live request handle, UTF-16 buffer and byte length match.
    let url_ok = unsafe { (api.query_option)(req.0, WINHTTP_OPTION_URL, url_buf.as_mut_ptr() as *mut c_void, &mut url_len) } != 0 && url_len >= 2;
    if url_ok {
        let units = ((url_len as usize) / 2).min(url_buf.len());
        let text = String::from_utf16_lossy(&url_buf[..units]);
        final_url_check(text.trim_end_matches('\0'), final_hosts)?;
    } else if final_hosts.is_some() {
        return refuse("FETCH_HTTP_FAILED", "The download's final address could not be checked; refusing the file.");
    }

    let mut clen = 0u32;
    let mut clen_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: live request handle; a missing Content-Length is not an error.
    let clen_ok = unsafe {
        (api.query_headers)(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut clen as *mut u32 as *mut c_void,
            &mut clen_len,
            std::ptr::null_mut(),
        )
    } != 0;
    body_limit_len_check(limit, clen_ok.then_some(clen as u64))?;

    let cap = match limit {
        BodyLimit::Pinned(n) | BodyLimit::Cap(n) => n,
    };
    let mut body = Vec::with_capacity((cap.min(4 * 1024 * 1024)) as usize);
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let mut got = 0u32;
        // SAFETY: live request handle, buffer and received-byte out-pointer match.
        let read_ok = unsafe { (api.read_data)(req.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut got) } != 0;
        if !read_ok {
            return Err(http_refusal("the download stream failed"));
        }
        if got == 0 {
            break;
        }
        let total = body.len() as u64 + got as u64;
        if !body_limit_ok(limit, total) {
            return refuse("FETCH_TOO_LARGE", "The download is larger than allowed, so it was stopped.");
        }
        body.extend_from_slice(&buf[..got as usize]);
    }
    Ok(body)
}

fn download_asset(asset: &Asset) -> Result<Vec<u8>, Refusal> {
    let (host, path) = asset_endpoint(asset)?;
    http_get(host, path, BodyLimit::Pinned(asset.size), None)
}

// ------------------------------------------------------------------------
// Update manifest (`mbench-update/1`) and update commands (R31)
// ------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    core: [u64; 3],
    pre: Vec<String>,
}

fn is_printable_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

fn parse_version(s: &str) -> Option<SemVer> {
    if s.is_empty() || s.len() > 32 || !is_printable_ascii(s) {
        return None;
    }
    let (core_s, pre_s) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let parts: Vec<&str> = core_s.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut core = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        core[i] = p.parse().ok()?;
    }
    let mut pre = Vec::new();
    if let Some(p) = pre_s {
        if p.is_empty() || p.len() > 32 {
            return None;
        }
        for id in p.split('.') {
            if id.is_empty() || id.len() > 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return None;
            }
            pre.push(id.to_string());
        }
    }
    Some(SemVer { core, pre })
}

fn parse_build_tag(tag: &str) -> Option<SemVer> {
    if tag.len() > 64 || !tag.starts_with('v') {
        return None;
    }
    parse_version(&tag[1..])
}

fn cmp_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Natural comparison for non-numeric prerelease identifiers so `rc2 < rc10`.
fn cmp_pre_id(x: &str, y: &str) -> Ordering {
    fn runs(s: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let digit = bytes[i].is_ascii_digit();
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() == digit {
                i += 1;
            }
            out.push((digit, &s[start..i]));
        }
        out
    }
    let (rx, ry) = (runs(x), runs(y));
    for ((dx, xr), (dy, yr)) in rx.iter().zip(ry.iter()) {
        let ord = match (dx, dy) {
            (true, true) => cmp_digits(xr, yr),
            (false, false) => xr.cmp(yr),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    rx.len().cmp(&ry.len())
}

/// SemVer ordering with prerelease rules (`v0.1.0-rc1 < v0.1.0-rc2 < v0.1.0`),
/// with natural ordering inside identifiers (`rc2 < rc10`).
fn cmp_semver(a: &SemVer, b: &SemVer) -> Ordering {
    a.core.cmp(&b.core).then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.pre.iter().zip(b.pre.iter()) {
                let xd = x.bytes().all(|b| b.is_ascii_digit());
                let yd = y.bytes().all(|b| b.is_ascii_digit());
                let ord = match (xd, yd) {
                    (true, true) => cmp_digits(x, y),
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => cmp_pre_id(x, y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.pre.len().cmp(&b.pre.len())
        }
    })
}

fn valid_published_at(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(|c| c.is_ascii_digit()));
    if !(digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && b[19] == b'Z')
    {
        return false;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<u32>().ok()).unwrap_or(999);
    let (y, mo, d, h, mi, se) = (num(0..4), num(5..7), num(8..10), num(11..13), num(14..16), num(17..19));
    let max_day = match mo {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=12).contains(&mo) && d >= 1 && d <= max_day && h <= 23 && mi <= 59 && se <= 59 && y <= 9999
}

fn plain_zip_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.ends_with(".zip")
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Only GitHub release assets of the pinned repository/tag or our own
/// `/downloads/` folder may be an update zip URL.
fn valid_zip_url(url: &str, build_tag: &str) -> bool {
    if url.is_empty() || url.len() > 512 || !is_printable_ascii(url) {
        return false;
    }
    let Ok((host, path)) = parse_https_url(url) else { return false };
    if host == "github.com" {
        let prefix = format!("{UPDATE_RELEASES_PATH}/download/{build_tag}/");
        let Some(name) = path.strip_prefix(&prefix) else { return false };
        plain_zip_name(name)
    } else if host == "medusabench.com" {
        let Some(name) = path.strip_prefix("/downloads/") else { return false };
        plain_zip_name(name)
    } else {
        false
    }
}

fn valid_notes_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 512 || !is_printable_ascii(url) || url.contains('?') || url.contains('#') {
        return false;
    }
    let Ok((host, path)) = parse_https_url(url) else { return false };
    if host == "github.com" {
        path.strip_prefix(UPDATE_RELEASES_PATH).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    } else if host == "medusabench.com" {
        path == "/downloads" || path.starts_with("/downloads/")
    } else {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ZipFile {
    url: String,
    size: u64,
    sha256: [u8; 32],
}

impl ZipFile {
    fn expected(&self) -> Expected {
        Expected { size: self.size, sha256: self.sha256 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Manifest {
    version: String,
    build_tag: String,
    #[allow(dead_code)]
    published_at: String,
    summary: Option<String>,
    notes_url: Option<String>,
    min_version: Option<String>,
    published: bool,
    zip: Option<ZipFile>,
}

fn manifest_invalid<T>(what: &str) -> Result<T, Refusal> {
    Err(Refusal { code: "UPDATE_MANIFEST_INVALID", text: format!("The update manifest is not valid ({what}).") })
}

fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Strict parser for `mbench-update/1`: closed fields, printable ASCII
/// strings, bounded sizes and allowed https URLs only.
fn parse_manifest(bytes: &[u8]) -> Result<Manifest, Refusal> {
    if bytes.len() as u64 > MANIFEST_MAX {
        return manifest_invalid("too large");
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return manifest_invalid("not text");
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return manifest_invalid("not JSON");
    };
    let Some(obj) = value.as_object() else {
        return manifest_invalid("not an object");
    };
    const KEYS: &[&str] = &["schema", "version", "build_tag", "published_at", "summary", "notes_url", "min_version", "published", "files"];
    if obj.keys().any(|k| !KEYS.contains(&k.as_str())) {
        return manifest_invalid("unknown field");
    }
    if obj.get("schema").and_then(|v| v.as_str()) != Some(UPDATE_SCHEMA) {
        return manifest_invalid("unsupported schema");
    }
    let text_field = |key: &str, max: usize| -> Option<String> {
        let s = obj.get(key)?.as_str()?;
        (s.len() <= max && is_printable_ascii(s)).then(|| s.to_string())
    };
    let Some(version) = text_field("version", 32).filter(|s| !s.is_empty() && parse_version(s).is_some()) else {
        return manifest_invalid("version");
    };
    let Some(build_tag) = text_field("build_tag", 64).filter(|s| parse_build_tag(s).is_some()) else {
        return manifest_invalid("build_tag");
    };
    let want_tag = format!("v{version}");
    if !(build_tag == want_tag || build_tag.strip_prefix(&want_tag).is_some_and(|rest| rest.starts_with('-'))) {
        return manifest_invalid("build_tag and version disagree");
    }
    let Some(published_at) = text_field("published_at", 32).filter(|s| valid_published_at(s)) else {
        return manifest_invalid("published_at");
    };
    let summary = match obj.get("summary") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if s.len() <= 300 && is_printable_ascii(s) => Some(s.to_string()),
            _ => return manifest_invalid("summary"),
        },
    };
    let notes_url = match obj.get("notes_url") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if valid_notes_url(s) => Some(s.to_string()),
            _ => return manifest_invalid("notes_url"),
        },
    };
    let min_version = match obj.get("min_version") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if s.len() <= 32 && parse_version(s).is_some() => Some(s.to_string()),
            _ => return manifest_invalid("min_version"),
        },
    };
    let published = match obj.get("published") {
        None => true,
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return manifest_invalid("published"),
        },
    };
    let mut zip: Option<ZipFile> = None;
    if let Some(files) = obj.get("files") {
        let Some(files_obj) = files.as_object() else {
            return manifest_invalid("files");
        };
        if files_obj.keys().any(|k| k != "zip") {
            return manifest_invalid("unknown file entry");
        }
        match files_obj.get("zip") {
            None | Some(serde_json::Value::Null) => {}
            Some(zv) => {
                let Some(z) = zv.as_object() else {
                    return manifest_invalid("zip");
                };
                if z.len() != 3 || !["url", "size", "sha256"].iter().all(|k| z.contains_key(*k)) {
                    return manifest_invalid("zip fields");
                }
                let url = match z.get("url").and_then(|v| v.as_str()) {
                    Some(u) if valid_zip_url(u, &build_tag) => u.to_string(),
                    _ => return manifest_invalid("zip url"),
                };
                let size = match z.get("size").and_then(|v| v.as_u64()) {
                    Some(n) if (1..=UPDATE_ZIP_MAX).contains(&n) => n,
                    _ => return manifest_invalid("zip size"),
                };
                let Some(sha256) = z.get("sha256").and_then(|v| v.as_str()).and_then(parse_hex32) else {
                    return manifest_invalid("zip sha256");
                };
                zip = Some(ZipFile { url, size, sha256 });
            }
        }
    }
    if published && zip.is_none() {
        return manifest_invalid("published manifest has no zip");
    }
    Ok(Manifest { version, build_tag, published_at, summary, notes_url, min_version, published, zip })
}

/// Compare the manifest's build tag with this build. `available` requires a
/// newer, published manifest with a zip; `manual` is set when this build's
/// version is below the manifest's optional `min_version`.
fn update_available(manifest: &Manifest, current_tag: &str, current_version: &str) -> Result<(bool, bool), Refusal> {
    let Some(current) = parse_build_tag(current_tag) else {
        return refuse("UPDATE_CURRENT_INVALID", "This build's tag is not valid, so updates cannot be compared.");
    };
    let Some(latest) = parse_build_tag(&manifest.build_tag) else {
        return manifest_invalid("build_tag");
    };
    let newer = cmp_semver(&latest, &current) == Ordering::Greater;
    let manual = manifest.min_version.as_deref().is_some_and(|min| match parse_version(min) {
        Some(min) => parse_version(current_version).is_none_or(|cur| cmp_semver(&min, &cur) == Ordering::Greater),
        None => true,
    });
    Ok((newer && manifest.published && manifest.zip.is_some(), manual))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CheckResult {
    current: String,
    latest: String,
    available: bool,
    manual: bool,
    manifest: Manifest,
}

fn run_check_with<F>(current_tag: &str, current_version: &str, fetch_manifest: F) -> Result<CheckResult, Refusal>
where
    F: FnOnce() -> Result<Vec<u8>, Refusal>,
{
    let bytes = fetch_manifest()?;
    let manifest = parse_manifest(&bytes)?;
    let (available, manual) = update_available(&manifest, current_tag, current_version)?;
    Ok(CheckResult { current: current_tag.to_string(), latest: manifest.build_tag.clone(), available, manual, manifest })
}

fn format_check_lines(r: &CheckResult, json: bool) -> Vec<String> {
    let zip_url = r.manifest.zip.as_ref().map(|z| z.url.as_str()).unwrap_or("-");
    let zip_size = r.manifest.zip.as_ref().map(|z| z.size).unwrap_or(0);
    let zip_sha = r.manifest.zip.as_ref().map_or_else(|| "-".to_string(), |z| fsread::hex(&z.sha256));
    let notes = r.manifest.summary.as_deref().unwrap_or("-");
    let notes_url = r.manifest.notes_url.as_deref().unwrap_or("-");
    let mut lines = Vec::new();
    if json {
        let obj = serde_json::json!({
            "schema": "mbench-update-check/1",
            "current": r.current,
            "latest": r.latest,
            "version": r.manifest.version,
            "available": r.available,
            "manual": r.manual,
            "zip_url": zip_url,
            "zip_size": zip_size,
            "zip_sha256": zip_sha,
            "notes": notes,
            "notes_url": notes_url,
        });
        lines.push(serde_json::to_string(&obj).unwrap_or_else(|_| "{}".to_string()));
    } else {
        lines.push(format!("current: {}", r.current));
        lines.push(format!("latest: {}", r.latest));
        lines.push(format!("available: {}", if r.available { "yes" } else { "no" }));
        lines.push(format!("manual: {}", if r.manual { "yes" } else { "no" }));
        lines.push(format!("zip_url: {zip_url}"));
        lines.push(format!("zip_size: {zip_size}"));
        lines.push(format!("zip_sha256: {zip_sha}"));
        lines.push(format!("notes: {notes}"));
        lines.push(format!("notes_url: {notes_url}"));
    }
    if r.available {
        lines.push(format!("OK: Update {} is available.", r.latest));
    } else {
        lines.push("OK: You are up to date.".to_string());
    }
    lines
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UpdateDownloadResult {
    current: String,
    latest: String,
    sha: String,
    size: u64,
    path: PathBuf,
    already: bool,
}

fn update_zip_filename(build_tag: &str) -> String {
    format!("medusa-bench-{build_tag}.zip")
}

/// Resolve `--out` for an update zip: an existing plain folder or a path ending
/// with a separator receives `medusa-bench-<build_tag>.zip`; anything else is a
/// file path. The default is `<store_dir>\updates\medusa-bench-<build_tag>.zip`.
fn resolve_update_out(out: Option<&str>, build_tag: &str, env: &HostEnv, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<PreparedOut, Refusal> {
    let file_name = update_zip_filename(build_tag);
    let chosen: Option<String> = match out {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim_end_matches(['\\', '/']);
            let ends_sep = trimmed.len() < raw.len();
            let is_dir = ends_sep || (!raw.is_empty() && fsread::is_plain_dir(Path::new(raw)));
            if is_dir {
                let joined = if raw.is_empty() { PathBuf::from(&file_name) } else { Path::new(raw).join(&file_name) };
                Some(joined.to_string_lossy().into_owned())
            } else {
                Some(raw.to_string())
            }
        }
    };
    let default = env.local_appdata.as_deref().map(|la| config::store_dir(la).join("updates").join(&file_name));
    prepare_dest(chosen.as_deref(), default, env, drive_ok)
}

#[allow(clippy::too_many_arguments)]
fn run_download_with<F, G>(
    current_tag: &str,
    current_version: &str,
    out: Option<&str>,
    env: &HostEnv,
    drive_ok: &mut dyn FnMut(char) -> bool,
    fetch_manifest: F,
    fetch_zip: G,
) -> Result<UpdateDownloadResult, Refusal>
where
    F: FnOnce() -> Result<Vec<u8>, Refusal>,
    G: FnOnce(&str, u64, &str) -> Result<Vec<u8>, Refusal>,
{
    let check = run_check_with(current_tag, current_version, fetch_manifest)?;
    if !check.available {
        return refuse("UPDATE_NOT_AVAILABLE", "No newer published update is available for this build.");
    }
    if check.manual {
        return refuse("UPDATE_MANUAL", "This update needs a fresh download from the release page.");
    }
    let Some(zip) = check.manifest.zip.as_ref() else {
        return refuse("UPDATE_NOT_AVAILABLE", "No newer published update is available for this build.");
    };
    let prepared = resolve_update_out(out, &check.manifest.build_tag, env, drive_ok)?;
    let want = zip.expected();
    if inspect_dest(&prepared.path, &want)? == DestState::AlreadyOk {
        return Ok(UpdateDownloadResult { current: check.current, latest: check.latest, sha: fsread::hex(&want.sha256), size: want.size, path: prepared.path, already: true });
    }
    let bytes = fetch_zip(&zip.url, zip.size, &check.manifest.build_tag)?;
    // Verify exact size and SHA-256 BEFORE creating folders or placing any bytes.
    verify_downloaded(&bytes, &want)?;
    if let Some(root) = &prepared.create_root {
        let Some(parent) = prepared.path.parent() else { return out_invalid() };
        mbench_setup::ensure_plain_dirs_under(root, parent).map_err(|_| Refusal { code: "FETCH_WRITE_FAILED", text: "The output folder could not be created.".into() })?;
    }
    let (sha, already) = place_downloaded(&prepared.path, &bytes, &want)?;
    Ok(UpdateDownloadResult { current: check.current, latest: check.latest, sha, size: want.size, path: prepared.path, already })
}

fn format_download_lines(r: &UpdateDownloadResult) -> Vec<String> {
    let mut lines = vec![format!("current: {}", r.current), format!("latest: {}", r.latest), format!("size: {} bytes", r.size), format!("sha256: {}", r.sha)];
    if r.already {
        lines.push(format!("already in place: {}", r.path.display()));
    } else {
        lines.push(format!("saved: {}", r.path.display()));
    }
    lines.push(format!("OK: Update {} is saved as a zip. Close Medusa Bench, extract the zip over the folder, then start the launcher again.", r.latest));
    lines
}

fn manifest_endpoint() -> Result<(&'static str, &'static str), Refusal> {
    let (host, path) = parse_https_url(MANIFEST_URL)?;
    if host != MANIFEST_HOST || path != MANIFEST_PATH {
        return refuse("UPDATE_MANIFEST_INVALID", "The built-in update address is not valid.");
    }
    Ok((host, path))
}

fn fetch_manifest_live() -> Result<Vec<u8>, Refusal> {
    let (host, path) = manifest_endpoint()?;
    http_get(host, path, BodyLimit::Cap(MANIFEST_MAX), Some(&[MANIFEST_HOST]))
}

fn fetch_update_zip_live(url: &str, size: u64, build_tag: &str) -> Result<Vec<u8>, Refusal> {
    if !valid_zip_url(url, build_tag) {
        return refuse("UPDATE_MANIFEST_INVALID", "The update zip address is not allowed; refusing to download.");
    }
    let (host, path) = parse_https_url(url)?;
    http_get(host, path, BodyLimit::Pinned(size), Some(ZIP_REDIRECT_HOSTS))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Downloaded { sha: String },
    AlreadyOk { sha: String },
}

struct FetchDone {
    outcome: Outcome,
    path: PathBuf,
    asset: &'static Asset,
}

fn run_fetch_with<F>(parsed: Parsed, env: &HostEnv, drive_ok: &mut dyn FnMut(char) -> bool, fetch: F) -> Result<FetchDone, Refusal>
where
    F: FnOnce(&Asset) -> Result<Vec<u8>, Refusal>,
{
    let Parsed::Fetch { asset, out } = parsed else { return usage("Give an asset name (presentmon).") };
    let prepared = prepare_out_path(out.as_deref(), env, drive_ok)?;
    let want = asset.expected();
    if inspect_dest(&prepared.path, &want)? == DestState::AlreadyOk {
        return Ok(FetchDone { outcome: Outcome::AlreadyOk { sha: fsread::hex(&want.sha256) }, path: prepared.path, asset });
    }
    let bytes = fetch(asset)?;
    // Verify size and SHA-256 BEFORE creating folders or placing any bytes.
    verify_downloaded(&bytes, &want)?;
    if let Some(root) = &prepared.create_root {
        let Some(parent) = prepared.path.parent() else { return out_invalid() };
        mbench_setup::ensure_plain_dirs_under(root, parent).map_err(|_| Refusal { code: "FETCH_WRITE_FAILED", text: "The output folder could not be created.".into() })?;
    }
    let (sha, already) = place_downloaded(&prepared.path, &bytes, &want)?;
    let outcome = if already { Outcome::AlreadyOk { sha } } else { Outcome::Downloaded { sha } };
    Ok(FetchDone { outcome, path: prepared.path, asset })
}

fn print_success(done: &FetchDone) {
    println!("asset: {} (PresentMon {})", done.asset.name, done.asset.version);
    println!("size: {} bytes", done.asset.size);
    match &done.outcome {
        Outcome::AlreadyOk { sha } => {
            println!("already in place: {}", done.path.display());
            println!("sha256: {sha}");
        }
        Outcome::Downloaded { sha } => {
            println!("sha256: {sha}");
            println!("saved: {}", done.path.display());
        }
    }
    println!("OK: PresentMon {} is in place and matches the pinned build.", done.asset.version);
}

fn main() -> ExitCode {
    if !sys::harden_dll_search() {
        eprintln!("error: SetDefaultDllDirectories failed; refusing to continue");
        return ExitCode::from(1);
    }
    let raw_args: Vec<String> = match std::env::args_os().skip(1).map(|a| a.into_string()).collect::<Result<Vec<_>, _>>() {
        Ok(v) => v,
        Err(_) => {
            println!("REFUSED FETCH_USAGE: Arguments must be valid text.");
            return ExitCode::from(3);
        }
    };
    let parsed = match parse_cli(&raw_args) {
        Ok(p) => p,
        Err(r) => {
            println!("REFUSED {}: {}", r.code, r.text);
            return ExitCode::from(3);
        }
    };
    match parsed {
        Parsed::Help => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Parsed::UpdateCheck { json } => match run_check_with(BUILD_TAG, BUILD_VERSION, fetch_manifest_live) {
            Ok(r) => {
                for line in format_check_lines(&r, json) {
                    println!("{line}");
                }
                ExitCode::SUCCESS
            }
            Err(r) => {
                println!("REFUSED {}: {}", r.code, r.text);
                ExitCode::from(3)
            }
        },
        Parsed::UpdateDownload { out } => {
            let env = sys::host_env();
            let mut drive_ok = sys::drive_is_fixed;
            match run_download_with(BUILD_TAG, BUILD_VERSION, out.as_deref(), &env, &mut drive_ok, fetch_manifest_live, fetch_update_zip_live) {
                Ok(r) => {
                    for line in format_download_lines(&r) {
                        println!("{line}");
                    }
                    ExitCode::SUCCESS
                }
                Err(r) => {
                    println!("REFUSED {}: {}", r.code, r.text);
                    ExitCode::from(3)
                }
            }
        }
        Parsed::Fetch { .. } => {
            let env = sys::host_env();
            let mut drive_ok = sys::drive_is_fixed;
            match run_fetch_with(parsed, &env, &mut drive_ok, download_asset) {
                Ok(done) => {
                    print_success(&done);
                    ExitCode::SUCCESS
                }
                Err(r) => {
                    println!("REFUSED {}: {}", r.code, r.text);
                    ExitCode::from(3)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn expected_for(bytes: &[u8]) -> Expected {
        let hex = fsread::sha256_bytes(bytes);
        let mut sha = [0u8; 32];
        for i in 0..32 {
            sha[i] = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex");
        }
        Expected { size: bytes.len() as u64, sha256: sha }
    }

    fn env_with(la: &Path) -> HostEnv {
        HostEnv { local_appdata: Some(la.to_path_buf()), ..Default::default() }
    }

    #[test]
    fn asset_table_has_only_the_pinned_presentmon() {
        assert_eq!(ASSETS.len(), 1);
        let a = &ASSETS[0];
        assert_eq!(a.name, "presentmon");
        assert_eq!(a.version, "2.6.1");
        assert_eq!(a.size, 980_320);
        assert_eq!(fsread::hex(&a.sha256), "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a");
        assert_eq!(a.url, "https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe");
        assert_eq!(lookup_asset("presentmon").unwrap().name, "presentmon");
        for bad in ["", "director", "vicehook", "presentmon2", "../presentmon"] {
            assert_eq!(lookup_asset(bad).unwrap_err().code, "FETCH_ASSET_UNKNOWN", "{bad}");
        }
        let mixed_case = ["Present", "Mon"].concat();
        assert_eq!(lookup_asset(&mixed_case).unwrap_err().code, "FETCH_ASSET_UNKNOWN");
    }

    #[test]
    fn asset_url_is_fixed_https_and_rejects_overrides() {
        let (host, path) = parse_https_url(ASSETS[0].url).unwrap();
        assert_eq!(host, "github.com");
        assert!(path.starts_with("/GameTechDev/PresentMon/releases/download/"));
        for bad in ["http://github.com/x", "https://user@github.com/x", "https://", "https:///x", "ftp://github.com/x", "https://github.com/a b"] {
            assert!(parse_https_url(bad).is_err(), "{bad}");
        }
        // No CLI URL override or proxy option exists.
        for args in [vec!["presentmon", "--url", "https://example.com/x"], vec!["presentmon", "--proxy", "x"], vec!["presentmon", "--env-url"]] {
            let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(parse_cli(&a).err().unwrap().code, "FETCH_USAGE");
        }
        assert_eq!(lookup_asset("presentmon").unwrap().url, ASSETS[0].url);
    }

    #[test]
    fn cli_parsing_and_help() {
        assert!(matches!(parse_cli(&["--help".to_string()]).unwrap(), Parsed::Help));
        assert!(matches!(parse_cli(&["presentmon".to_string(), "-h".to_string()]).unwrap(), Parsed::Help));
        assert!(HELP.contains("presentmon") && HELP.contains("--out"));
        let p = parse_cli(&["presentmon".to_string()]).unwrap();
        match p {
            Parsed::Fetch { asset, out } => {
                assert_eq!(asset.name, "presentmon");
                assert!(out.is_none());
            }
            _ => panic!("expected fetch"),
        }
        let p = parse_cli(&["presentmon".to_string(), "--out".to_string(), "C:\\x\\PresentMon.exe".to_string()]).unwrap();
        match p {
            Parsed::Fetch { out, .. } => assert_eq!(out.as_deref(), Some("C:\\x\\PresentMon.exe")),
            _ => panic!("expected fetch"),
        }
        let p = parse_cli(&["presentmon".to_string(), "--out=C:\\x\\P.exe".to_string()]).unwrap();
        match p {
            Parsed::Fetch { out, .. } => assert_eq!(out.as_deref(), Some("C:\\x\\P.exe")),
            _ => panic!("expected fetch"),
        }
        assert_eq!(parse_cli(&[]).err().unwrap().code, "FETCH_USAGE");
        assert_eq!(parse_cli(&["not-an-asset".to_string()]).err().unwrap().code, "FETCH_ASSET_UNKNOWN");
        assert_eq!(parse_cli(&["presentmon".to_string(), "--out".to_string()]).err().unwrap().code, "FETCH_USAGE");
        assert_eq!(parse_cli(&["presentmon".to_string(), "--out".to_string(), "C:\\a".to_string(), "--out".to_string(), "C:\\b".to_string()]).err().unwrap().code, "FETCH_USAGE");
        assert_eq!(parse_cli(&["presentmon".to_string(), "extra".to_string()]).err().unwrap().code, "FETCH_USAGE");
    }

    #[test]
    fn out_path_validation_refuses_unsafe_paths() {
        for bad in [
            "relative\\PresentMon.exe",
            "\\\\server\\share\\PresentMon.exe",
            "\\\\.\\pipe\\PresentMon.exe",
            "\\\\?\\C:\\x\\PresentMon.exe",
            "C:\\a\\..\\b\\PresentMon.exe",
            "C:\\a\\.\\PresentMon.exe",
            "C:\\a\\CON",
            "C:\\a\\nul.txt",
            "C:\\a\\file.",
            "C:\\a\\file ",
            "C:\\a\\dir\\",
            "",
        ] {
            assert_eq!(validate_out_string(bad, &mut |_| true).unwrap_err().code, "FETCH_OUT_INVALID", "{bad}");
        }
        let got = validate_out_string("C:\\Users\\x\\PresentMon.exe", &mut |d| d == 'C').unwrap();
        assert_eq!(got, PathBuf::from("C:\\Users\\x\\PresentMon.exe"));
        assert_eq!(validate_out_string("D:\\x\\PresentMon.exe", &mut |d| d == 'C').unwrap_err().code, "FETCH_OUT_INVALID");
    }

    #[test]
    fn prepare_out_allows_missing_dirs_only_under_the_store_and_refuses_links() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let env = env_with(&la);
        let mut fixed = |_| true;

        // Default path lives under the fresh clean store.
        let p = prepare_out_path(None, &env, &mut fixed).unwrap();
        let want = la.join("mbench").join("presentmon").join(PM_ASSET);
        assert_eq!(p.path, guard::resolve(&want));
        assert!(p.create_root.is_some(), "the default store folders are missing and may be created");

        // Missing parent folders under the store are allowed (creation is deferred).
        let inside = la.join("mbench").join("presentmon").join("PresentMon-2.6.1-x64.exe");
        let p = prepare_out_path(Some(inside.to_str().unwrap()), &env, &mut fixed).unwrap();
        assert_eq!(p.path, guard::resolve(&inside));

        // Missing parent outside the store is refused.
        let outside = t.path().join("other").join("nested").join("PresentMon-2.6.1-x64.exe");
        assert_eq!(prepare_out_path(Some(outside.to_str().unwrap()), &env, &mut fixed).unwrap_err().code, "FETCH_OUT_INVALID");

        // Existing plain parent outside the store is fine.
        let flat = tk::mkdir(t.path(), "flat");
        let ok = flat.join("PresentMon-2.6.1-x64.exe");
        let p = prepare_out_path(Some(ok.to_str().unwrap()), &env, &mut fixed).unwrap();
        assert_eq!(p.path, guard::resolve(&ok));
        assert!(p.create_root.is_none());

        // Protected launcher roots under LOCALAPPDATA are refused.
        let protected = la.join("VILauncher").join("PresentMon-2.6.1-x64.exe");
        assert_eq!(prepare_out_path(Some(protected.to_str().unwrap()), &env, &mut fixed).unwrap_err().code, "FETCH_OUT_INVALID");

        // Existing destination that is a folder is refused.
        let dir_dest = tk::mkdir(t.path(), "flat\\PresentMon-2.6.1-x64.exe");
        assert_eq!(prepare_out_path(Some(dir_dest.to_str().unwrap()), &env, &mut fixed).unwrap_err().code, "FETCH_OUT_INVALID");

        // A junction on the path is refused.
        let real = tk::mkdir(t.path(), "real");
        tk::junction(&la.join("linked"), &real);
        let via_link = la.join("linked").join("PresentMon-2.6.1-x64.exe");
        assert_eq!(prepare_out_path(Some(via_link.to_str().unwrap()), &env, &mut fixed).unwrap_err().code, "FETCH_OUT_INVALID");

        // No LOCALAPPDATA and no --out is refused.
        let no_la = HostEnv::default();
        assert_eq!(prepare_out_path(None, &no_la, &mut fixed).unwrap_err().code, "FETCH_OUT_INVALID");
    }

    #[test]
    fn size_cap_and_content_length_rules() {
        let e = 1000u64;
        assert!(within_cap(0, e));
        assert!(within_cap(e, e));
        assert!(within_cap(e + SIZE_SLACK, e));
        assert!(!within_cap(e + SIZE_SLACK + 1, e));
        assert!(content_length_check(None, e).is_ok());
        assert!(content_length_check(Some(e), e).is_ok());
        assert_eq!(content_length_check(Some(e + 1), e).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        assert_eq!(content_length_check(Some(e - 1), e).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        assert_eq!(content_length_check(Some(e + SIZE_SLACK), e).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        assert_eq!(content_length_check(Some(e + SIZE_SLACK + 1), e).unwrap_err().code, "FETCH_TOO_LARGE");
    }

    #[test]
    fn hash_and_size_verify_before_writing() {
        let good = b"pinned bytes for the test";
        let want = expected_for(good);
        assert_eq!(verify_downloaded(good, &want).unwrap(), fsread::sha256_bytes(good));
        assert_eq!(verify_downloaded(&good[..good.len() - 1], &want).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        let mut extra = good.to_vec();
        extra.push(b'!');
        assert_eq!(verify_downloaded(&extra, &want).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        let mut same_len = good.to_vec();
        same_len[0] ^= 0xff;
        assert_eq!(verify_downloaded(&same_len, &want).unwrap_err().code, "FETCH_HASH_MISMATCH");
    }

    #[test]
    fn existing_good_is_kept_and_different_is_never_overwritten() {
        let t = tk::temp();
        let dir = tk::mkdir(t.path(), "out");
        let dest = dir.join("asset.bin");
        let good = b"good pinned content";
        let want = expected_for(good);

        // Missing destination -> Missing.
        assert_eq!(inspect_dest(&dest, &want).unwrap(), DestState::Missing);

        // Place writes the file; no temp file remains.
        let (sha, already) = place_downloaded(&dest, good, &want).unwrap();
        assert_eq!(sha, fsread::sha256_bytes(good));
        assert!(!already);
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), good);
        assert_eq!(tk::walk(&dir).len(), 1, "temp file left behind");

        // Existing identical file -> AlreadyOk; place keeps it.
        assert_eq!(inspect_dest(&dest, &want).unwrap(), DestState::AlreadyOk);
        let (_, already) = place_downloaded(&dest, good, &want).unwrap();
        assert!(already);
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), good);

        // Existing different bytes -> refused, original untouched.
        tk::overwrite(&dest, b"user file with other bytes");
        assert_eq!(inspect_dest(&dest, &want).unwrap_err().code, "FETCH_ALREADY_DIFFERENT");
        assert_eq!(place_downloaded(&dest, good, &want).unwrap_err().code, "FETCH_ALREADY_DIFFERENT");
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), b"user file with other bytes");

        // Wrong downloaded bytes are refused before any write.
        let fresh = dir.join("fresh.bin");
        assert_eq!(place_downloaded(&fresh, b"not the pinned bytes", &want).unwrap_err().code, "FETCH_SIZE_MISMATCH");
        assert!(!fresh.exists());
        let mut bad_same = good.to_vec();
        bad_same[0] ^= 0xff;
        assert_eq!(place_downloaded(&fresh, &bad_same, &want).unwrap_err().code, "FETCH_HASH_MISMATCH");
        assert!(!fresh.exists());
    }

    /// Temp-name exhaustion is a write failure, not "a different file is there".
    #[test]
    fn temp_name_exhaustion_is_a_write_failure() {
        let t = tk::temp();
        let dir = tk::mkdir(t.path(), "full");
        let pid = std::process::id();
        for n in 0u32..64 {
            tk::put(&dir, &format!(".mbench-fetch-tmp-{pid}-{n}"), b"occupied");
        }
        let dest = dir.join("asset.bin");
        let good = b"good pinned content";
        let want = expected_for(good);
        assert_eq!(place_downloaded(&dest, good, &want).unwrap_err().code, "FETCH_WRITE_FAILED");
        assert!(!dest.exists(), "nothing may appear at the destination");
    }

    #[test]
    fn a_bad_download_creates_nothing_and_leaves_no_file() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let env = env_with(&la);
        let mut fixed = |_| true;
        let parsed = Parsed::Fetch { asset: &ASSETS[0], out: None };
        // A wrong payload (all zeros, pinned size) must fail the hash check.
        let fake = vec![0u8; PM_SIZE as usize];
        let err = run_fetch_with(parsed, &env, &mut fixed, |_| Ok(fake)).err().expect("must refuse");
        assert_eq!(err.code, "FETCH_HASH_MISMATCH");
        assert!(!la.join("mbench").exists(), "store folders must not be created before verification");
    }

    // ---------------------------------------------------------------- update

    fn sargs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn test_zip_url(tag: &str) -> String {
        format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/medusa-bench-{tag}.zip")
    }

    fn manifest_json(tag: &str, version: &str, published: bool, zip: Option<(&str, u64, &str)>, min: Option<&str>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "schema": UPDATE_SCHEMA,
            "version": version,
            "build_tag": tag,
            "published_at": "2026-12-20T12:00:00Z",
            "summary": "Test update",
            "notes_url": "https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0",
            "published": published,
        });
        if let Some(m) = min {
            v["min_version"] = serde_json::json!(m);
        }
        v["files"] = match zip {
            Some((url, size, sha)) => serde_json::json!({ "zip": { "url": url, "size": size, "sha256": sha } }),
            None => serde_json::json!({ "zip": null }),
        };
        v
    }

    fn manifest_bytes(tag: &str, version: &str, published: bool, zip: Option<(&str, u64, &str)>, min: Option<&str>) -> Vec<u8> {
        serde_json::to_vec(&manifest_json(tag, version, published, zip, min)).unwrap()
    }

    #[test]
    fn build_tag_and_manifest_endpoint_are_valid() {
        let want_prefix = format!("v{}", env!("CARGO_PKG_VERSION"));
        assert!(BUILD_TAG == want_prefix || BUILD_TAG.starts_with(&format!("{want_prefix}-")), "{BUILD_TAG}");
        assert!(parse_build_tag(BUILD_TAG).is_some());
        let (host, path) = manifest_endpoint().unwrap();
        assert_eq!(host, "medusabench.com");
        assert_eq!(path, "/downloads/latest.json");
        assert_eq!(MANIFEST_URL, "https://medusabench.com/downloads/latest.json");
        assert_eq!(MANIFEST_MAX, 64 * 1024);
    }

    #[test]
    fn cli_parses_update_commands_only_with_closed_options() {
        assert!(matches!(parse_cli(&sargs(&["update", "check"])).unwrap(), Parsed::UpdateCheck { json: false }));
        assert!(matches!(parse_cli(&sargs(&["update", "check", "--json"])).unwrap(), Parsed::UpdateCheck { json: true }));
        assert!(matches!(parse_cli(&sargs(&["update", "download"])).unwrap(), Parsed::UpdateDownload { out: None }));
        match parse_cli(&sargs(&["update", "download", "--out", "C:\\x\\u"])).unwrap() {
            Parsed::UpdateDownload { out } => assert_eq!(out.as_deref(), Some("C:\\x\\u")),
            _ => panic!("expected update download"),
        }
        match parse_cli(&sargs(&["update", "download", "--out=C:\\x\\u"])).unwrap() {
            Parsed::UpdateDownload { out } => assert_eq!(out.as_deref(), Some("C:\\x\\u")),
            _ => panic!("expected update download"),
        }
        for bad in [
            vec!["update"],
            vec!["update", "other"],
            vec!["update", "check", "--json", "--json"],
            vec!["update", "check", "--url", "https://example.com/x"],
            vec!["update", "check", "--current", "v9.9.9"],
            vec!["update", "download", "--url", "https://example.com/x"],
            vec!["update", "download", "--out"],
            vec!["update", "download", "--out", "a", "--out", "b"],
            vec!["update", "download", "extra"],
        ] {
            assert_eq!(parse_cli(&sargs(&bad)).err().unwrap().code, "FETCH_USAGE", "{bad:?}");
        }
        assert!(HELP.contains("update check") && HELP.contains("update download") && HELP.contains("--json"));
    }

    #[test]
    fn manifest_parser_accepts_published_and_unpublished_and_rejects_bad_fields() {
        let url = test_zip_url("v0.2.0");
        let sha = "ab".repeat(32);
        let m = parse_manifest(&manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, 1000, &sha)), Some("0.1.0"))).unwrap();
        assert_eq!((m.version.as_str(), m.build_tag.as_str(), m.published), ("0.2.0", "v0.2.0", true));
        assert_eq!(m.zip.as_ref().unwrap().size, 1000);
        assert_eq!(m.min_version.as_deref(), Some("0.1.0"));
        assert_eq!(m.summary.as_deref(), Some("Test update"));
        let unpub = parse_manifest(&manifest_bytes("v0.1.0-rc1", "0.1.0", false, None, None)).unwrap();
        assert!(!unpub.published && unpub.zip.is_none());

        let base = manifest_json("v0.2.0", "0.2.0", true, Some((&url, 1000, &sha)), None);
        type Mutate<'a> = Box<dyn Fn(&mut serde_json::Value) + 'a>;
        let bad_cases: Vec<(&str, Mutate)> = vec![
            ("schema", Box::new(|v| v["schema"] = serde_json::json!("mbench-update/2"))),
            ("unknown", Box::new(|v| v["extra"] = serde_json::json!(1))),
            ("version", Box::new(|v| v["version"] = serde_json::json!("0.2"))),
            ("disagree", Box::new(|v| v["version"] = serde_json::json!("0.3.0"))),
            ("tag", Box::new(|v| v["build_tag"] = serde_json::json!("0.2.0"))),
            ("published_at", Box::new(|v| v["published_at"] = serde_json::json!("2026-13-40T99:00:00Z"))),
            ("summary", Box::new(|v| v["summary"] = serde_json::json!("caf\u{e9}"))),
            ("summary_long", Box::new(|v| v["summary"] = serde_json::json!("x".repeat(301)))),
            ("notes_url", Box::new(|v| v["notes_url"] = serde_json::json!("https://example.com/releases"))),
            ("notes_url_http", Box::new(|v| v["notes_url"] = serde_json::json!("http://github.com/Medusa-Bench/medusa-bench/releases"))),
            ("min_version", Box::new(|v| v["min_version"] = serde_json::json!("next"))),
            ("published", Box::new(|v| v["published"] = serde_json::json!("yes"))),
            ("no_zip", Box::new(|v| v["files"] = serde_json::json!({ "zip": null }))),
            ("files_extra", Box::new(|v| v["files"]["msi"] = serde_json::json!({}))),
            ("zip_extra", Box::new(|v| v["files"]["zip"]["x"] = serde_json::json!(1))),
            ("zip_url_http", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!(url.replace("https://", "http://")))),
            ("zip_url_host", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!(url.replace("github.com", "evil.example")))),
            ("zip_url_repo", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!(url.replace("medusa-bench/releases", "other/releases")))),
            ("zip_url_tag", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!(url.replace("download/v0.2.0", "download/v0.3.0")))),
            ("zip_url_query", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!(format!("{url}?x=1")))),
            ("zip_size_zero", Box::new(|v| v["files"]["zip"]["size"] = serde_json::json!(0))),
            ("zip_size_big", Box::new(|v| v["files"]["zip"]["size"] = serde_json::json!(UPDATE_ZIP_MAX + 1))),
            ("zip_sha_upper", Box::new(|v| v["files"]["zip"]["sha256"] = serde_json::json!("AB".repeat(32)))),
            ("zip_sha_short", Box::new(|v| v["files"]["zip"]["sha256"] = serde_json::json!("ab".repeat(31)))),
        ];
        for (name, mutate) in bad_cases {
            let mut v = base.clone();
            mutate(&mut v);
            let bytes = serde_json::to_vec(&v).unwrap();
            assert_eq!(parse_manifest(&bytes).unwrap_err().code, "UPDATE_MANIFEST_INVALID", "{name}");
        }
        assert_eq!(parse_manifest(b"not json").unwrap_err().code, "UPDATE_MANIFEST_INVALID");
        let mut too_big = manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, 1000, &sha)), None);
        too_big.resize(MANIFEST_MAX as usize + 1, b' ');
        assert_eq!(parse_manifest(&too_big).unwrap_err().code, "UPDATE_MANIFEST_INVALID");
        // Trailing garbage after the JSON object is refused.
        let mut trailing = manifest_bytes("v0.2.0", "0.2.0", false, None, None);
        trailing.push(b'x');
        assert_eq!(parse_manifest(&trailing).unwrap_err().code, "UPDATE_MANIFEST_INVALID");
    }

    #[test]
    fn zip_and_notes_urls_are_allowlisted() {
        let tag = "v0.2.0-rc1";
        for ok in [test_zip_url(tag), format!("https://medusabench.com/downloads/medusa-bench-{tag}.zip")] {
            assert!(valid_zip_url(&ok, tag), "{ok}");
        }
        for bad in [
            format!("http://github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/medusa-bench-{tag}.zip"),
            format!("https://user@github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/x.zip"),
            format!("https://github.com/Medusa-Bench/other/releases/download/{tag}/x.zip"),
            // Only the organisation repo, exact case: another owner or another case is refused.
            format!("https://github.com/someone/medusa-bench/releases/download/{tag}/x.zip"),
            format!("https://github.com/medusa-bench/medusa-bench/releases/download/{tag}/x.zip"),
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.3.0/x.zip".to_string(),
            format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/sub/x.zip"),
            format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/..zip"),
            format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/{tag}/x.exe"),
            format!("https://objects.githubusercontent.com/Medusa-Bench/medusa-bench/releases/download/{tag}/x.zip"),
            "https://medusabench.com/downloads/other/x.zip".to_string(),
            "https://medusabench.com/other/x.zip".to_string(),
            "https://evil.example/x.zip".to_string(),
        ] {
            assert!(!valid_zip_url(&bad, tag), "{bad}");
        }
        assert!(valid_notes_url("https://github.com/Medusa-Bench/medusa-bench/releases"));
        assert!(valid_notes_url("https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.2.0"));
        assert!(valid_notes_url("https://medusabench.com/downloads/"));
        for bad in ["http://github.com/Medusa-Bench/medusa-bench/releases", "https://github.com/other/repo/releases", "https://evil.example/releases", "https://github.com/Medusa-Bench/medusa-bench/releases?x=1", "https://github.com/someone/medusa-bench/releases", "https://github.com/medusa-bench/medusa-bench/releases", "https://github.com/Medusa-Bench/medusa-bench/releases-x", "https://github.com/Medusa-Bench/medusa-bench/releasesx/tag/v1"] {
            assert!(!valid_notes_url(bad), "{bad}");
        }
        assert!(final_url_check("https://release-assets.githubusercontent.com/x", Some(ZIP_REDIRECT_HOSTS)).is_ok());
        assert!(final_url_check("https://objects.githubusercontent.com/x", Some(ZIP_REDIRECT_HOSTS)).is_ok());
        assert!(final_url_check("https://evil.example/x", Some(ZIP_REDIRECT_HOSTS)).is_err());
        assert!(final_url_check("http://github.com/x", Some(ZIP_REDIRECT_HOSTS)).is_err());
        assert!(final_url_check("https://github.com/x", None).is_ok());
        assert!(final_url_check("http://github.com/x", None).is_err());
    }

    #[test]
    fn build_tag_comparison_handles_prereleases() {
        let order = ["v0.1.0-alpha", "v0.1.0-rc1", "v0.1.0-rc2", "v0.1.0-rc10", "v0.1.0", "v0.1.1", "v0.2.0-rc1", "v0.2.0", "v1.0.0"];
        for w in order.windows(2) {
            let (a, b) = (parse_build_tag(w[0]).unwrap(), parse_build_tag(w[1]).unwrap());
            assert_eq!(cmp_semver(&a, &b), Ordering::Less, "{} < {}", w[0], w[1]);
            assert_eq!(cmp_semver(&b, &a), Ordering::Greater);
        }
        assert_eq!(cmp_semver(&parse_build_tag("v0.1.0-rc1").unwrap(), &parse_build_tag("v0.1.0-rc1").unwrap()), Ordering::Equal);
        for bad in ["", "v", "v1.2", "1.2.3", "v1.2.3-", "v1.2.3-a b", "v1.2.3-a_b", "v1.2.3-a..b", "v1234567.0.0"] {
            assert!(parse_build_tag(bad).is_none(), "{bad}");
        }
        assert!(parse_version("0.1.0-rc1").is_some());
        assert!(parse_version("0.1.0-").is_none());
        assert!(parse_version("0.1.0-rc 1").is_none());
    }

    #[test]
    fn availability_needs_newer_tag_published_zip_and_manual_gate() {
        let sha = "ab".repeat(32);
        let check = |tag: &str, ver: &str, published: bool, zip: Option<(u64, &str)>, min: Option<&str>, cur: &str, cver: &str| {
            let url = test_zip_url(tag);
            let zip_arg = zip.map(|(size, digest)| (url.as_str(), size, digest));
            let m = parse_manifest(&manifest_bytes(tag, ver, published, zip_arg, min)).unwrap();
            update_available(&m, cur, cver).unwrap()
        };
        // Same build, older build, unpublished newer, newer without zip: no update.
        assert_eq!(check("v0.1.0-rc1", "0.1.0", true, Some((10, &sha)), None, "v0.1.0-rc1", "0.1.0"), (false, false));
        assert_eq!(check("v0.1.0-rc1", "0.1.0", true, Some((10, &sha)), None, "v0.1.0-rc2", "0.1.0"), (false, false));
        assert_eq!(check("v0.2.0", "0.2.0", false, None, None, "v0.1.0-rc1", "0.1.0"), (false, false));
        assert_eq!(check("v0.2.0", "0.2.0", false, Some((10, &sha)), None, "v0.1.0-rc1", "0.1.0"), (false, false));
        // Newer published zip: available.
        assert_eq!(check("v0.2.0", "0.2.0", true, Some((10, &sha)), None, "v0.1.0-rc1", "0.1.0"), (true, false));
        assert_eq!(check("v0.1.0-rc2", "0.1.0", true, Some((10, &sha)), None, "v0.1.0-rc1", "0.1.0"), (true, false));
        // min_version above this build: available but manual.
        assert_eq!(check("v0.2.0", "0.2.0", true, Some((10, &sha)), Some("0.2.0"), "v0.1.0-rc1", "0.1.0"), (true, true));
        assert_eq!(check("v0.2.0", "0.2.0", true, Some((10, &sha)), Some("0.1.0"), "v0.1.0-rc1", "0.1.0"), (true, false));
        let url = test_zip_url("v0.2.0");
        let m = parse_manifest(&manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, 10, &sha)), None)).unwrap();
        assert_eq!(update_available(&m, "not-a-tag", "0.1.0").unwrap_err().code, "UPDATE_CURRENT_INVALID");
    }

    #[test]
    fn check_output_contract_and_json_line() {
        let url = test_zip_url("v0.2.0");
        let sha = "ab".repeat(32);
        let bytes = manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, 1000, &sha)), None);
        let r = run_check_with("v0.1.0-rc1", "0.1.0", || Ok(bytes.clone())).unwrap();
        assert!(r.available && !r.manual && r.latest == "v0.2.0" && r.current == "v0.1.0-rc1");
        let lines = format_check_lines(&r, false);
        assert!(lines.iter().any(|l| l == "current: v0.1.0-rc1"));
        assert!(lines.iter().any(|l| l == "latest: v0.2.0"));
        assert!(lines.iter().any(|l| l == "available: yes"));
        assert!(lines.iter().any(|l| l == "manual: no"));
        assert!(lines.iter().any(|l| l.as_str() == format!("zip_sha256: {sha}")));
        assert_eq!(lines.last().unwrap(), "OK: Update v0.2.0 is available.");
        let jlines = format_check_lines(&r, true);
        assert_eq!(jlines.len(), 2);
        let v: serde_json::Value = serde_json::from_str(&jlines[0]).unwrap();
        assert_eq!(v["current"], "v0.1.0-rc1");
        assert_eq!(v["available"], true);
        assert_eq!(v["zip_size"], 1000);
        assert_eq!(jlines.last().unwrap(), "OK: Update v0.2.0 is available.");

        let same = manifest_bytes("v0.1.0-rc1", "0.1.0", false, None, None);
        let r = run_check_with("v0.1.0-rc1", "0.1.0", || Ok(same)).unwrap();
        assert!(!r.available && !r.manual);
        let lines = format_check_lines(&r, false);
        assert!(lines.iter().any(|l| l == "zip_url: -"));
        assert_eq!(lines.last().unwrap(), "OK: You are up to date.");
        // A refused manifest fetch passes the refusal through untouched.
        let e = run_check_with("v0.1.0-rc1", "0.1.0", || refuse("FETCH_HTTP_FAILED", "offline")).err().unwrap();
        assert_eq!(e.code, "FETCH_HTTP_FAILED");
    }

    #[test]
    fn download_places_verified_zip_and_never_overwrites_other_bytes() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let env = env_with(&la);
        let mut fixed = |_| true;
        let payload = b"fake update zip bytes";
        let want = expected_for(payload);
        let sha = fsread::hex(&want.sha256);
        let url = test_zip_url("v0.2.0");
        let mb = manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, payload.len() as u64, &sha)), None);
        let mut calls = 0;
        let res = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(mb.clone()), |u, sz, tag| {
            calls += 1;
            assert_eq!(u, url);
            assert_eq!(sz, payload.len() as u64);
            assert_eq!(tag, "v0.2.0");
            Ok(payload.to_vec())
        })
        .unwrap();
        let dest = guard::resolve(&la.join("mbench").join("updates").join("medusa-bench-v0.2.0.zip"));
        assert_eq!(res.path, dest);
        assert!(!res.already && res.size == payload.len() as u64 && res.sha == sha);
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), payload);
        assert_eq!(tk::walk(&la.join("mbench").join("updates")).len(), 1, "temp file left behind");
        assert_eq!(calls, 1);
        let lines = format_download_lines(&res);
        assert!(lines.iter().any(|l| l == &format!("saved: {}", dest.display())));
        assert!(lines.last().unwrap().starts_with("OK: Update v0.2.0 is saved as a zip."));

        // Existing identical zip is kept and not downloaded again.
        let res = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(mb.clone()), |_, _, _| panic!("zip must not be fetched when already saved")).unwrap();
        assert!(res.already);
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), payload);

        // A different file at the destination is never overwritten.
        tk::overwrite(&dest, b"user file with other bytes");
        let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(mb.clone()), |_, _, _| panic!("zip must not be fetched when destination differs")).err().unwrap();
        assert_eq!(err.code, "FETCH_ALREADY_DIFFERENT");
        assert_eq!(fsread::read_capped(&dest, 1024).unwrap(), b"user file with other bytes");
    }

    #[test]
    fn download_refuses_bad_bytes_before_creating_anything() {
        let t = tk::temp();
        let payload: &[u8] = b"fake update zip bytes";
        let want = expected_for(payload);
        let sha = fsread::hex(&want.sha256);
        let url = test_zip_url("v0.2.0");
        let make_env = |name: &str| env_with(&tk::mkdir(t.path(), name));
        let mut fixed = |_| true;
        let cases = [
            ("hash", manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, payload.len() as u64, &"00".repeat(32))), None), "FETCH_HASH_MISMATCH"),
            ("size", manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, payload.len() as u64, &sha)), None), "FETCH_SIZE_MISMATCH"),
        ];
        for (name, mb, code) in cases {
            let env = make_env(name);
            let bytes = if name == "size" { payload[..payload.len() - 1].to_vec() } else { payload.to_vec() };
            let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(mb.clone()), |_, _, _| Ok(bytes.clone())).err().unwrap();
            assert_eq!(err.code, code, "{name}");
            assert!(!env.local_appdata.unwrap().join("mbench").exists(), "{name}: store folders must not be created");
        }
        // Unavailable, manual and invalid manifests never fetch a zip.
        let env = make_env("gates");
        let mut fixed = |_| true;
        let same = manifest_bytes("v0.1.0-rc1", "0.1.0", false, None, None);
        let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(same.clone()), |_, _, _| panic!("no zip for unavailable update")).err().unwrap();
        assert_eq!(err.code, "UPDATE_NOT_AVAILABLE");
        let manual = manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, payload.len() as u64, &sha)), Some("0.2.0"));
        let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(manual.clone()), |_, _, _| panic!("no zip for manual update")).err().unwrap();
        assert_eq!(err.code, "UPDATE_MANUAL");
        let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &env, &mut fixed, || Ok(b"bad".to_vec()), |_, _, _| panic!("no zip for bad manifest")).err().unwrap();
        assert_eq!(err.code, "UPDATE_MANIFEST_INVALID");
    }

    #[test]
    fn download_out_accepts_a_folder_or_file_and_refuses_unsafe_paths() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let env = env_with(&la);
        let mut fixed = |_| true;
        let payload = b"fake update zip bytes";
        let want = expected_for(payload);
        let sha = fsread::hex(&want.sha256);
        let url = test_zip_url("v0.2.0");
        let mb = manifest_bytes("v0.2.0", "0.2.0", true, Some((&url, payload.len() as u64, &sha)), None);
        // Existing folder: the zip goes inside under its default name.
        let folder = tk::mkdir(t.path(), "outdir");
        let res = run_download_with("v0.1.0-rc1", "0.1.0", Some(folder.to_str().unwrap()), &env, &mut fixed, || Ok(mb.clone()), |_, _, _| Ok(payload.to_vec())).unwrap();
        assert_eq!(res.path, guard::resolve(&folder.join("medusa-bench-v0.2.0.zip")));
        // Trailing separator under the store: folder is created.
        let store_out = format!("{}\\", la.join("mbench").join("updates").display());
        let res = run_download_with("v0.1.0-rc1", "0.1.0", Some(&store_out), &env, &mut fixed, || Ok(mb.clone()), |_, _, _| Ok(payload.to_vec())).unwrap();
        assert_eq!(res.path, guard::resolve(&la.join("mbench").join("updates").join("medusa-bench-v0.2.0.zip")));
        // Explicit file path with an existing plain parent.
        let file = folder.join("my-update.zip");
        let res = run_download_with("v0.1.0-rc1", "0.1.0", Some(file.to_str().unwrap()), &env, &mut fixed, || Ok(mb.clone()), |_, _, _| Ok(payload.to_vec())).unwrap();
        assert_eq!(res.path, guard::resolve(&file));
        // Relative, UNC, dots and protected launcher roots are refused before any download.
        for bad in ["update.zip", r"\\server\share\u.zip", r"C:\a\..\u.zip", r"C:\a\.\u.zip", r"C:\a\CON"] {
            let err = run_download_with("v0.1.0-rc1", "0.1.0", Some(bad), &env, &mut fixed, || Ok(mb.clone()), |_, _, _| panic!("no zip for bad out")).err().unwrap();
            assert_eq!(err.code, "FETCH_OUT_INVALID", "{bad}");
        }
        let protected = la.join("VILauncher").join("u.zip");
        let err = run_download_with("v0.1.0-rc1", "0.1.0", Some(protected.to_str().unwrap()), &env, &mut fixed, || Ok(mb.clone()), |_, _, _| panic!("no zip for protected out")).err().unwrap();
        assert_eq!(err.code, "FETCH_OUT_INVALID");
        // No LOCALAPPDATA and no --out is refused.
        let no_la = HostEnv::default();
        let err = run_download_with("v0.1.0-rc1", "0.1.0", None, &no_la, &mut fixed, || Ok(mb.clone()), |_, _, _| panic!("no zip for missing store")).err().unwrap();
        assert_eq!(err.code, "FETCH_OUT_INVALID");
    }

    #[test]
    fn committed_static_manifest_is_valid_and_not_an_active_update() {
        // The website (and its static update manifest) lives in its own repository: this check
        // runs where the website checkout sits beside the code (the private development tree);
        // the public repository has no site/ folder.
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("site").join("public").join("downloads").join("latest.json");
        let Ok(bytes) = std::fs::read(&p) else { return };
        // Valid and closed to the allowed hosts and paths (parse_manifest checks every field). Since
        // the first published release it may name a real download; an unpublished one names none.
        let m = parse_manifest(&bytes).expect("valid mbench-update/1 manifest");
        let (available, _manual) = update_available(&m, BUILD_TAG, BUILD_VERSION).unwrap();
        assert!(m.published || !available, "an unpublished manifest must not advertise a download");
    }
}
