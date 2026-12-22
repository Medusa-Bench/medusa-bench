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
//! `mbench-fetch upload --file <path> [--file <path> ...]` shares one to six
//! result files (`.lbshare`) from the user's runs folder on
//! `https://medusabench.com` after the person approves it in the browser (see
//! the upload section below for the exact stdout contract). It is the only
//! command that sends anything, and only the bytes of the named files.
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
use std::io::Read;
use std::process::ExitCode;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

// WinHTTP constants and entry points are used through run-time loading, so the
// crate's WinHTTP feature is not enabled; the values match winhttp.h.
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;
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
/// `MBENCH_BUILD_TAG`, default `v0.1.7-rc1`).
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
  mbench-fetch update prepare
  mbench-fetch update apply --install <dir> --record <dir> --manifest-sha256 <hex>
                            --launcher-sha256 <hex> --wait-pid <pid> [--start]
  mbench-fetch update download [--out <dir/file>]
  mbench-fetch upload --file <result.lbshare> [--file <result.lbshare> ...]
  mbench-fetch delete --id <result id> [--id <result id> ...]

Assets (closed list; only the pinned SHA-256 and size are accepted):
  presentmon   PresentMon 2.6.1 (PresentMon-2.6.1-x64.exe)

Update commands:
  update check     Read the signed update information (medusabench.com/downloads/update.json and
                   its signature, checked against the built-in release keys before it is read).
                   --json prints one JSON detail line before the final OK:/REFUSED line.
  update prepare   Download the signed update's zip from the GitHub release, check its size,
                   SHA-256 and every file, and extract it into the .update folder of this release
                   folder. Nothing in use is replaced.
  update apply     Used by the launcher after it closed: waits until Medusa Bench has exited,
                   then swaps in the checked update (the old version is kept one step back).
  update download  Legacy: read medusabench.com/downloads/latest.json and download the published zip
                   into the updates folder (or --out) after checking its exact size and SHA-256.
                   It is never run or extracted.

Upload command:
  upload           Share 1 to 6 result files (.lbshare in your runs folder) on medusabench.com.
                   Prints an approval code; nothing is sent until you approve it in the browser.
                   MBENCH_NO_UPLOAD=1 turns uploading off.

Delete command:
  delete           Remove 1 to 6 of your uploaded results from medusabench.com with the delete
                   keys this PC saved when they were uploaded. The site also removes every other
                   part of the same benchmark that came from the same upload. Cannot be undone.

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
    UpdatePrepare,
    UpdateApply(ApplyArgs),
    Upload { files: Vec<String> },
    Delete { ids: Vec<String> },
}

/// `update apply` arguments (the launcher passes them; see [`run_apply`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ApplyArgs {
    install: PathBuf,
    record: PathBuf,
    manifest_sha256: [u8; 32],
    launcher_sha256: [u8; 32],
    wait_pid: u32,
    start: bool,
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
        "prepare" => {
            if !rest.is_empty() {
                return usage("update prepare takes no options (no URL, proxy or environment override).");
            }
            Ok(Parsed::UpdatePrepare)
        }
        "apply" => parse_apply_cli(rest).map(Parsed::UpdateApply),
        _ => usage("Give 'update check', 'update prepare', 'update apply' or 'update download'. Run with --help for usage."),
    }
}

/// `update apply --install <dir> --record <dir> --manifest-sha256 <hex>
/// --launcher-sha256 <hex> --wait-pid <n> [--start]`: every option once,
/// absolute plain paths, exact lower-case hex.
fn parse_apply_cli(rest: &[String]) -> Result<ApplyArgs, Refusal> {
    let mut vals: std::collections::BTreeMap<&str, String> = std::collections::BTreeMap::new();
    let mut start = false;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        if a == "--start" {
            if start {
                return usage("--start was given twice.");
            }
            start = true;
            i += 1;
            continue;
        }
        let key = match a {
            "--install" | "--record" | "--manifest-sha256" | "--launcher-sha256" | "--wait-pid" => a,
            _ => return usage("Unknown option for update apply."),
        };
        let Some(v) = rest.get(i + 1).filter(|v| !v.is_empty()) else { return usage("An update apply option needs a value.") };
        if vals.insert(key, v.clone()).is_some() {
            return usage("An update apply option was given twice.");
        }
        i += 2;
    }
    let need = |k: &str| vals.get(k).cloned().ok_or(Refusal { code: "FETCH_USAGE", text: format!("update apply needs {k}.") });
    let abs = |s: String| -> Result<PathBuf, Refusal> {
        let p = PathBuf::from(&s);
        let plain = p.is_absolute() && !s.starts_with(r"\\") && p.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir));
        if plain {
            Ok(p)
        } else {
            usage("update apply paths must be absolute local paths without dots.")
        }
    };
    let hex = |s: String| -> Result<[u8; 32], Refusal> { mbench_update::parse_hex32(&s).ok_or(Refusal { code: "FETCH_USAGE", text: "update apply hashes must be 64 lower-case hex digits.".into() }) };
    let install = abs(need("--install")?)?;
    let record = abs(need("--record")?)?;
    let manifest_sha256 = hex(need("--manifest-sha256")?)?;
    let launcher_sha256 = hex(need("--launcher-sha256")?)?;
    let wait_pid = match need("--wait-pid")?.parse::<u32>() {
        Ok(n) if n > 0 => n,
        _ => return usage("--wait-pid needs a process id."),
    };
    Ok(ApplyArgs { install, record, manifest_sha256, launcher_sha256, wait_pid, start })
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
    if args[0] == "upload" {
        return parse_upload_cli(&args[1..]);
    }
    if args[0] == "delete" {
        return parse_delete_cli(&args[1..]);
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

/// Only GitHub release assets of the pinned repository/tag may be an update
/// zip URL. The website is not a zip host: the release tools never publish a
/// zip there, and accepting one would let the site alone deliver any bytes
/// (the manifest that pins the hash comes from the same site).
fn valid_zip_url(url: &str, build_tag: &str) -> bool {
    if url.is_empty() || url.len() > 512 || !is_printable_ascii(url) {
        return false;
    }
    let Ok((host, path)) = parse_https_url(url) else { return false };
    if host != "github.com" {
        return false;
    }
    let prefix = format!("{UPDATE_RELEASES_PATH}/download/{build_tag}/");
    let Some(name) = path.strip_prefix(&prefix) else { return false };
    plain_zip_name(name)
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

/// The legacy `latest.json` check output (kept for its contract tests; the
/// live `update check` prints [`format_signed_check`]).
#[cfg(test)]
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
    lines.push(format!("OK: Update {} is saved as a zip. Close Medusa Bench, extract the zip into a new, empty folder (or delete the old folder first; do not extract it over the old one), then start MedusaBench.exe from it.", r.latest));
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

// ------------------------------------------------------------------------
// Signed self-update (`mbench-signed-update/1`): check, prepare, apply
// ------------------------------------------------------------------------
//
// `update check` reads https://medusabench.com/downloads/update.json and its
// detached signature update.json.sig; the signature is verified over the exact
// bytes against the compiled-in keys before the JSON is parsed (crate
// `mbench-update`). Only when the site has no signed manifest yet (HTTP 404)
// does it fall back to the legacy latest.json, and then only as a manual
// update (open the releases page). `update prepare` downloads the zip named by
// the signed manifest (GitHub release asset only), checks its signed size and
// SHA-256 and every entry, and extracts it into `<install>\.update\staged`.
// `update apply` is the switch helper the launcher starts from a private copy
// after it closed; it never touches the network.

use mbench_update::keys::PublicKey;
use mbench_update::stage::Install;

/// True when an HTTP refusal is a plain 404 (the site has no signed manifest yet).
fn is_not_found(r: &Refusal) -> bool {
    r.code == "FETCH_HTTP_FAILED" && r.text.contains("HTTP 404,")
}

fn fetch_signed_live() -> Result<(Vec<u8>, Vec<u8>), Refusal> {
    let host = mbench_update::MANIFEST_HOST;
    if host != MANIFEST_HOST {
        return refuse("UPDATE_MANIFEST_INVALID", "The built-in update address is not valid.");
    }
    let m = http_get(host, mbench_update::MANIFEST_PATH, BodyLimit::Cap(mbench_update::MANIFEST_MAX), Some(&[MANIFEST_HOST]))?;
    let s = http_get(host, mbench_update::SIGNATURE_PATH, BodyLimit::Cap(mbench_update::SIGNATURE_MAX), Some(&[MANIFEST_HOST]))?;
    Ok((m, s))
}

fn lib_refusal(r: mbench_update::Refusal) -> Refusal {
    Refusal { code: r.code, text: r.text }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SignedCheck {
    current: String,
    latest: String,
    available: bool,
    /// Set when an update is available but cannot be installed here by
    /// itself (the reason code): the launcher offers the releases page.
    manual: Option<&'static str>,
    sequence: u64,
    summary: Option<String>,
    notes_url: Option<String>,
}

/// The record folder (`<store>\update`) of this account.
fn record_dir_of(env: &HostEnv) -> Result<PathBuf, Refusal> {
    match env.local_appdata.as_deref() {
        Some(la) => Ok(mbench_update::state::record_dir(la)),
        None => refuse("UPDATE_STATE_INVALID", "Windows did not say where your user data folder is, so updates cannot be checked."),
    }
}

/// `update check`: the signed manifest first (legacy `latest.json` only after a 404).
fn run_signed_check_with<F, L>(running: &str, fetch: F, keys: &[PublicKey], record: &Path, install: Result<Install, mbench_update::Refusal>, legacy: L) -> Result<SignedCheck, Refusal>
where
    F: FnOnce() -> Result<(Vec<u8>, Vec<u8>), Refusal>,
    L: FnOnce() -> Result<CheckResult, Refusal>,
{
    let (mb, sb) = match fetch() {
        Ok(v) => v,
        Err(r) if is_not_found(&r) => {
            let c = legacy()?;
            return Ok(SignedCheck {
                current: running.to_string(),
                latest: c.manifest.version.clone(),
                available: c.available,
                manual: c.available.then_some("UPDATE_UNSIGNED"),
                sequence: 0,
                summary: c.manifest.summary.clone(),
                notes_url: c.manifest.notes_url.clone(),
            });
        }
        Err(r) => return Err(r),
    };
    let (m, _key) = mbench_update::manifest::verify_and_parse(&mb, &sb, keys).map_err(lib_refusal)?;
    let mut st = mbench_update::state::load(record).map_err(lib_refusal)?;
    mbench_update::state::check_seen(&st, &m).map_err(lib_refusal)?;
    if m.sequence > st.seen {
        mbench_update::state::note_seen(&mut st, &m);
        // Best effort: a record that cannot be saved does not hide an update.
        let _ = mbench_update::state::save(record, &st);
    }
    let installed_here = install.as_ref().ok().and_then(|i| st.installed.get(&mbench_update::state::install_key(&i.root)).copied());
    let available = mbench_update::version::is_newer(&m.version, running) && installed_here.is_none_or(|n| m.sequence > n);
    let manual = if available {
        match &install {
            Err(e) => Some(e.code),
            Ok(i) => mbench_update::stage::check_writable(i).err().map(|e| e.code),
        }
    } else {
        None
    };
    Ok(SignedCheck { current: running.to_string(), latest: m.version.clone(), available, manual, sequence: m.sequence, summary: m.summary.clone(), notes_url: m.notes_url.clone() })
}

fn format_signed_check(r: &SignedCheck, json: bool) -> Vec<String> {
    let notes = r.summary.as_deref().unwrap_or("-");
    let notes_url = r.notes_url.as_deref().unwrap_or("-");
    let mut lines = Vec::new();
    if json {
        let obj = serde_json::json!({
            "schema": "mbench-update-check/2",
            "current": r.current,
            "latest": r.latest,
            "available": r.available,
            "manual": r.manual.is_some(),
            "manual_reason": r.manual.unwrap_or("-"),
            "sequence": r.sequence,
            "notes": notes,
            "notes_url": notes_url,
        });
        lines.push(serde_json::to_string(&obj).unwrap_or_else(|_| "{}".to_string()));
    } else {
        lines.push(format!("current: {}", r.current));
        lines.push(format!("latest: {}", r.latest));
        lines.push(format!("available: {}", if r.available { "yes" } else { "no" }));
        lines.push(format!("manual: {}", if r.manual.is_some() { "yes" } else { "no" }));
        lines.push(format!("manual_reason: {}", r.manual.unwrap_or("-")));
        lines.push(format!("sequence: {}", r.sequence));
        lines.push(format!("notes: {notes}"));
        lines.push(format!("notes_url: {notes_url}"));
    }
    lines.push(if r.available { format!("OK: Update {} is available.", r.latest) } else { "OK: You are up to date.".to_string() });
    lines
}

/// `update prepare`: download, verify and stage the signed update for `inst`.
fn run_prepare_with<F, Z>(running: &str, inst: &Install, fetch: F, fetch_zip: Z, keys: &[PublicKey], record: &Path) -> Result<mbench_update::stage::Staged, Refusal>
where
    F: FnOnce() -> Result<(Vec<u8>, Vec<u8>), Refusal>,
    Z: FnOnce(&str, u64, &str) -> Result<Vec<u8>, Refusal>,
{
    let (mb, sb) = fetch().map_err(|r| if is_not_found(&r) { Refusal { code: "UPDATE_NOT_AVAILABLE", text: "This update can only be installed by hand. Download it from the releases page.".into() } } else { r })?;
    let (m, _) = mbench_update::manifest::verify_and_parse(&mb, &sb, keys).map_err(lib_refusal)?;
    let st = mbench_update::state::load(record).map_err(lib_refusal)?;
    mbench_update::state::check_install(&st, &m, &inst.root, running).map_err(lib_refusal)?;
    mbench_update::stage::check_writable(inst).map_err(lib_refusal)?;
    let zip = fetch_zip(&m.zip.url, m.zip.size, &m.build_tag)?;
    mbench_update::stage::prepare(inst, &mb, &sb, &zip, keys, running, record).map_err(lib_refusal)
}

fn format_prepare_lines(s: &mbench_update::stage::Staged) -> Vec<String> {
    vec![
        format!("version: {}", s.manifest.version),
        format!("staged: {}", s.dir.display()),
        format!("manifest_sha256: {}", mbench_update::hex(&s.manifest_sha256)),
        format!("OK: Update {} is downloaded and checked. Restart Medusa Bench to install it.", s.manifest.version),
    ]
}

/// How long the helper waits for the launcher to close, and then for every
/// program of the install (and any game) to end.
const APPLY_WAIT_LAUNCHER: std::time::Duration = std::time::Duration::from_secs(60);
const APPLY_WAIT_CLEAR: std::time::Duration = std::time::Duration::from_secs(90);

/// `update apply`: the switch helper. The launcher verified the staged
/// manifest's signature with the compiled-in keys and passes the SHA-256 of
/// those exact bytes; the helper re-reads them, checks that hash, re-checks
/// the sequence, waits until nothing of the install and no game runs,
/// re-hashes every staged file against the list, then does the journaled
/// switch. On error the manifest (when it was read) comes back too, so the
/// caller can restart whichever launcher is now in place.
fn run_apply(a: &ApplyArgs) -> Result<mbench_update::manifest::Manifest, (Refusal, Option<Box<mbench_update::manifest::Manifest>>)> {
    use mbench_update::{procs, stage, state, switch};
    // F1: a folder whose interrupted switch left no app\ is accepted for the
    // recovery only; the release shape is checked again right after it.
    let inst = Install::at_or_for_recovery(&a.install).map_err(|r| (lib_refusal(r), None))?;
    if !procs::wait_for_pid(a.wait_pid, APPLY_WAIT_LAUNCHER) {
        return Err((Refusal { code: "UPDATE_BUSY", text: "Medusa Bench did not close, so the update was not installed. Close it and try again.".into() }, None));
    }
    let lock = inst.lock().map_err(|r| (lib_refusal(r), None))?;
    switch::recover_locked(&inst).map_err(|r| (lib_refusal(r), None))?;
    let inst = Install::at(&a.install).map_err(|r| (lib_refusal(r), None))?;
    let not_staged = || Refusal { code: "UPDATE_NOT_STAGED", text: "The downloaded update is incomplete. Press Update now to download it again.".into() };
    let bytes = fsread::read_capped(&inst.staged_manifest(), mbench_update::MANIFEST_MAX).map_err(|_| (not_staged(), None))?;
    if mbench_update::sha256(&bytes) != a.manifest_sha256 {
        return Err((Refusal { code: "UPDATE_FILE_MISMATCH", text: "The downloaded update changed after it was checked, so it was not installed.".into() }, None));
    }
    let m = mbench_update::manifest::parse(&bytes).map_err(|r| (lib_refusal(r), None))?;
    let with_m = |r: mbench_update::Refusal| (lib_refusal(r), Some(Box::new(m.clone())));
    let mut st = state::load(&a.record).map_err(with_m)?;
    state::check_sequence(&st, &m, &inst.root).map_err(with_m)?;
    procs::wait_until_clear(&inst.root, APPLY_WAIT_CLEAR).map_err(with_m)?;
    stage::check_writable(&inst).map_err(with_m)?;
    stage::verify_tree(&inst.staged_dir(), &m, true).map_err(with_m)?;
    match switch::switch(&inst, &m, &mut |_| true) {
        Ok(()) => {}
        // The new version is in place; only the tidy-up is left for the next start.
        Err(e) if e.code == "UPDATE_CLEANUP_FAILED" => {}
        Err(e) => return Err(with_m(e)),
    }
    state::note_installed(&mut st, &m, &inst.root);
    let _ = state::save(&a.record, &st);
    drop(lock);
    Ok(m)
}

/// Run the helper, record its one-line result for the launcher, and with
/// `--start` start the launcher that is now in place (the new one after a
/// switch, else the old one) after checking its SHA-256.
fn apply_and_report(a: &ApplyArgs) -> (bool, String) {
    let res = run_apply(a);
    let (ok, line, wants) = match &res {
        Ok(m) => (true, format!("OK {}", m.version), m.file(mbench_update::LAUNCHER_NAME).map(|f| vec![f.sha256]).unwrap_or_default()),
        Err((r, m)) => {
            let mut w = vec![a.launcher_sha256];
            if let Some(f) = m.as_ref().and_then(|m| m.file(mbench_update::LAUNCHER_NAME)) {
                w.push(f.sha256);
            }
            (false, format!("REFUSED {}: {}", r.code, r.text), w)
        }
    };
    mbench_update::state::put_result(&a.record, &line);
    if a.start {
        let launcher = a.install.join(mbench_update::LAUNCHER_NAME);
        for want in wants {
            if mbench_update::launch::start_verified(&launcher, &[], &a.install, &want, true).is_ok() {
                break;
            }
        }
    }
    (ok, line)
}

// ------------------------------------------------------------------------
// Result upload (`mbench-fetch upload`)
// ------------------------------------------------------------------------
//
// stdout contract of `mbench-fetch upload --file <path> [--file <path> ...]`
// (one line each, in this order; the launcher reads them):
//
//   CODE <code> <seconds>
//       The approval code (exactly 8 characters from [a-z2-7]) and how many
//       seconds it stays valid (60..=900). The launcher builds the approval
//       address itself: https://medusabench.com/device?code=<code>.
//   APPROVED
//       The person approved the upload in the browser; sending starts.
//   RESULT <n> <new|existing> https://medusabench.com/r/<id>
//       File number <n> (1-based, in --file order) is on the site. `existing`:
//       the site already held these exact bytes and returned that result (no
//       new delete token). <id> is exactly 26 characters from [a-z2-7].
//   OK: <sentence>               (exit 0), or
//   REFUSED <CODE>: <sentence>   (exit 3)
//       Always the last line. RESULT lines printed before a REFUSED line are
//       published on the site.
//
// Launcher watch (L5): when stdin is a pipe (the launcher holds its other end
// and never writes to it), the end of that pipe means the launcher is gone.
// Before approval the helper then exits at once (exit 4, no last line, nothing
// sent). From the moment it accepts the approval it ignores the launcher: it
// sends every file, saves each delete token before printing that file's RESULT
// line, and a broken stdout never stops it. Whatever happens, it ends itself
// [`UPLOAD_HARD_DEADLINE`] after it started (exit 5, no last line); a send
// that is under way at that moment is finished and its token saved first, for
// at most [`UPLOAD_CRITICAL_GRACE`] more, and no new send starts.
//
// Nothing else is printed, and nothing at all goes to stderr. The session
// ticket lives in memory only (never printed, logged, written or taken from
// the command line). The delete token of a new result is written to
// `<store>\upload-tokens\<id>.json` (protected folder, user and SYSTEM only)
// and never printed.

/// The only host results are sent to.
const SITE_HOST: &str = "medusabench.com";
const SITE_ORIGIN: &str = "https://medusabench.com";
const SESSIONS_PATH: &str = "/api/v1/upload-sessions";
const RESULTS_PATH: &str = "/api/v1/results";
/// 0.1.1: six, enough for every part of the longest launcher choice (Extended with
/// explosions has five); the site's upload session lists as many (`SESSION_MAX_PAYLOADS`).
const UPLOAD_MAX_FILES: usize = 6;
/// The site's body cap for one result file.
const SHARE_MAX_BYTES: u64 = 65_536;
/// Answer caps: session creation and polling, and one upload answer.
const SESSION_ANSWER_MAX: u64 = 4 * 1024;
const RESULT_ANSWER_MAX: u64 = 32 * 1024;
const POLL_SECS: u64 = 3;
/// Consecutive failed polls (network, 5xx) before giving up.
const POLL_FAILURES_MAX: u32 = 3;
/// L4: after a 429 on a poll, the next poll waits this long instead of
/// [`POLL_SECS`] (the site allows 60 polls per minute per address and code;
/// a 429 is never counted as a failure, the code's lifetime still bounds it).
const POLL_LIMITED_SECS: u64 = 20;
/// L5: the helper's own bound for a whole upload, from its start. One request
/// is bounded by the WinHTTP timeouts below (15 s resolve + 15 s connect + 15 s
/// send + 30 s per receive: under 3 minutes with the answer read). Worst case:
/// the session request, up to 15 minutes until the approval (the longest code
/// lifetime; the site refuses sends after it), then up to 6 sends
/// ([`UPLOAD_MAX_FILES`]): 165 + 900 + 6 x 165 s, about 34 minutes. 35 minutes
/// is past every legitimate upload, and an orphaned helper can never stay longer. (The launcher already stops a helper that is not
/// approved after 20 minutes.)
const UPLOAD_HARD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(35 * 60);
/// I-2: how long the hard deadline waits for a send-and-save step that is under
/// way (one POST is bounded by the request timeouts, 165 s at worst, then the
/// token write and the RESULT line). The helper's lifetime is therefore at most
/// [`UPLOAD_HARD_DEADLINE`] + this (38 minutes).
const UPLOAD_CRITICAL_GRACE: std::time::Duration = std::time::Duration::from_secs(3 * 60);
/// Exit codes outside the stdout contract (no last line is printed): the
/// launcher went away before approval; the hard deadline passed.
const EXIT_LAUNCHER_GONE: i32 = 4;
const EXIT_DEADLINE: i32 = 5;
const UPLOAD_TOKENS_DIR: &str = "upload-tokens";
const UPLOAD_TOKEN_SCHEMA: &str = "mbench-upload-token/1";

fn parse_upload_cli(args: &[String]) -> Result<Parsed, Refusal> {
    let mut files: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let v = if a == "--file" {
            i += 1;
            match args.get(i) {
                Some(v) => v.clone(),
                None => return usage("--file needs a result file path."),
            }
        } else if let Some(v) = a.strip_prefix("--file=") {
            v.to_string()
        } else {
            return usage("Unknown option for upload; only --file is accepted (no URL, proxy, ticket or environment override).");
        };
        if v.is_empty() {
            return usage("--file needs a result file path.");
        }
        if files.iter().any(|f| cmp_form(f) == cmp_form(&v)) {
            return usage("The same file was given twice.");
        }
        files.push(v);
        i += 1;
    }
    if files.is_empty() {
        return usage("Give at least one --file <result.lbshare>.");
    }
    if files.len() > UPLOAD_MAX_FILES {
        return usage("At most 6 files can be shared at once.");
    }
    Ok(Parsed::Upload { files })
}

/// 0.1.6: `delete --id <id> [--id <id> ...]`: 1 to [`DELETE_MAX_IDS`] distinct result ids,
/// each exactly 26 characters `[a-z2-7]`; nothing else is accepted.
fn parse_delete_cli(args: &[String]) -> Result<Parsed, Refusal> {
    let mut ids: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let v = if a == "--id" {
            i += 1;
            match args.get(i) {
                Some(v) => v.clone(),
                None => return usage("--id needs a result id."),
            }
        } else if let Some(v) = a.strip_prefix("--id=") {
            v.to_string()
        } else {
            return usage("Unknown option for delete; only --id is accepted (no URL, key, proxy or environment override).");
        };
        if !is_b32(&v, 26) {
            return usage("A result id is 26 characters a-z and 2-7.");
        }
        if ids.contains(&v) {
            return usage("The same result id was given twice.");
        }
        ids.push(v);
        i += 1;
    }
    if ids.is_empty() {
        return usage("Give at least one --id <result id>.");
    }
    if ids.len() > DELETE_MAX_IDS {
        return usage("At most 6 results can be removed at once.");
    }
    Ok(Parsed::Delete { ids })
}

/// `MBENCH_NO_UPLOAD`: any value other than empty or `0` turns uploading off.
fn upload_opted_out(v: Option<std::ffi::OsString>) -> bool {
    v.is_some_and(|v| !v.is_empty() && v != "0")
}

/// A secret held in memory only: never formatted, zeroed when dropped.
struct Secret(Vec<u8>);

impl Secret {
    fn from_string(s: String) -> Self {
        Secret(s.into_bytes())
    }
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<secret>")
    }
}

fn is_b32(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// One result file, read once; `bytes` is exactly what is sent.
struct Payload {
    bytes: Vec<u8>,
    sha256: String,
}

fn file_invalid<T>() -> Result<T, Refusal> {
    refuse("UPLOAD_FILE_INVALID", "Each file must be a .lbshare result inside your Medusa Bench runs folder, not a link, a folder or a file elsewhere.")
}

/// The runs folders a shared file may come from: `<store>\runs` and the
/// configured runs folder (literal paths, never resolved through links).
fn upload_runs_roots(env: &HostEnv, drive_ok: &mut dyn FnMut(char) -> bool) -> Vec<PathBuf> {
    let Some(la) = env.local_appdata.as_deref() else { return Vec::new() };
    let mut roots = vec![config::store_dir(la).join("runs")];
    if let Ok(c) = config::load_from(Some(la), drive_ok) {
        if !roots.iter().any(|r| cmp_form(&r.to_string_lossy()) == cmp_form(&c.runs_root.to_string_lossy())) {
            roots.push(c.runs_root);
        }
    }
    roots
}

/// Check one file path, read it once and validate those bytes.
fn load_payload(raw: &str, roots: &[PathBuf], drive_ok: &mut dyn FnMut(char) -> bool, privacy_ok: &dyn Fn(&[u8]) -> bool) -> Result<Payload, Refusal> {
    let Ok(p) = config::check_path(raw, drive_ok) else { return file_invalid() };
    if p.extension().and_then(|e| e.to_str()) != Some(mbench_score::share::EXT) {
        return file_invalid();
    }
    let form = cmp_form(&p.to_string_lossy());
    let under = roots.iter().any(|r| {
        let rf = cmp_form(&r.to_string_lossy());
        !rf.is_empty() && form.strip_prefix(&rf).is_some_and(|rest| rest.len() > 1 && rest.starts_with('\\'))
    });
    if !under {
        return file_invalid();
    }
    // Every component from the drive down must be a plain folder and the last
    // one a plain file: no link, junction or other reparse point anywhere.
    let comps: Vec<Component> = p.components().collect();
    let mut cur = PathBuf::new();
    for (i, c) in comps.iter().enumerate() {
        cur.push(c.as_os_str());
        if matches!(c, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        let ok = if i + 1 == comps.len() { fsread::is_plain_file(&cur) } else { fsread::is_plain_dir(&cur) };
        if !ok {
            return file_invalid();
        }
    }
    // One read through a handle that opens a reparse point as itself (and
    // refuses it) and denies writers while it is open.
    let Ok(f) = fsread::open_read_deny_write(&p) else { return file_invalid() };
    let mut bytes = Vec::new();
    if f.take(SHARE_MAX_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return file_invalid();
    }
    if bytes.len() as u64 > SHARE_MAX_BYTES {
        return refuse("UPLOAD_FILE_TOO_LARGE", "A result file is larger than 65,536 bytes, which the site does not accept.");
    }
    check_payload(bytes, privacy_ok)
}

/// The share checker and privacy self-test on the exact bytes to send.
fn check_payload(bytes: Vec<u8>, privacy_ok: &dyn Fn(&[u8]) -> bool) -> Result<Payload, Refusal> {
    let not_result = || Refusal { code: "UPLOAD_NOT_A_RESULT", text: "A file is not a result file written by Medusa Bench (mbench-share/4, /3, /2 or /1).".into() };
    let text = std::str::from_utf8(&bytes).map_err(|_| not_result())?;
    if text.starts_with('\u{feff}') {
        return Err(not_result());
    }
    let doc = mbench_score::share::parse(text).ok_or_else(not_result)?;
    if doc.result.partial {
        return refuse("UPLOAD_PARTIAL", "A result is partial (not every scene finished), so it cannot be shared.");
    }
    if !doc.validity.valid || !mbench_score::validate::is_ok(&mbench_score::validate::validate(&doc)) {
        return refuse("UPLOAD_NOT_VALID", "A result is not a valid run, so it cannot be shared.");
    }
    if !privacy_ok(&bytes) {
        return refuse("UPLOAD_PRIVACY", "A result file holds this PC's user or host name, so nothing was sent.");
    }
    let sha256 = fsread::sha256_bytes(&bytes);
    Ok(Payload { bytes, sha256 })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Get,
    Post,
    Delete,
}

/// One request to the fixed site. The host is not part of it: the live
/// transport always talks to [`SITE_HOST`].
struct ApiRequest<'a> {
    method: Method,
    path: String,
    ticket: Option<&'a Secret>,
    /// A delete token, sent as `Authorization: Bearer <token>`.
    bearer: Option<&'a Secret>,
    body: Option<&'a [u8]>,
    cap: u64,
}

struct ApiResponse {
    status: u32,
    body: Vec<u8>,
}

trait Transport {
    fn send(&mut self, req: &ApiRequest) -> Result<ApiResponse, Refusal>;
    fn wait(&mut self, secs: u64);
}

/// Where the delete token of a new result goes.
trait TokenStore {
    fn prepare(&mut self) -> Result<(), Refusal>;
    fn save(&mut self, upload_id: &str, token: &Secret, url: &str, payload_sha256: &str) -> Result<(), Refusal>;
}

fn bad_answer<T>() -> Result<T, Refusal> {
    refuse("UPLOAD_BAD_ANSWER", "The site sent an answer this version does not accept, so nothing more was sent.")
}

/// Network failures and oversized answers, with plain upload wording.
fn net_refusal(e: Refusal, what: &str) -> Refusal {
    if e.code == "FETCH_TOO_LARGE" {
        return Refusal { code: "UPLOAD_BAD_ANSWER", text: "The site sent an answer larger than allowed, so nothing more was sent.".into() };
    }
    Refusal { code: "UPLOAD_NETWORK", text: format!("{what} Check your internet connection and try again.") }
}

/// Strict JSON object: UTF-8, nothing after it, and (when given) exactly these keys.
fn answer_object(body: &[u8], exact: Option<&[&str]>) -> Result<serde_json::Map<String, serde_json::Value>, Refusal> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return bad_answer() };
    let serde_json::Value::Object(o) = v else { return bad_answer() };
    if let Some(keys) = exact {
        if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
            return bad_answer();
        }
    }
    Ok(o)
}

fn result_link(upload_id: &str) -> String {
    format!("{SITE_ORIGIN}/r/{upload_id}")
}

/// The site's relative result path must be exactly `/r/<id>` for the id it gave.
fn checked_link(o: &serde_json::Map<String, serde_json::Value>) -> Result<(String, String), Refusal> {
    let Some(id) = o.get("upload_id").and_then(|v| v.as_str()).filter(|s| is_b32(s, 26)) else { return bad_answer() };
    if o.get("url").and_then(|v| v.as_str()) != Some(format!("/r/{id}").as_str()) {
        return bad_answer();
    }
    Ok((id.to_string(), result_link(id)))
}

struct Session {
    code: String,
    ticket: Secret,
    expires_in: u64,
}

fn parse_session(mut body: Vec<u8>, want_results: usize) -> Result<Session, Refusal> {
    let parsed = answer_object(&body, Some(&["code", "ticket", "url", "expires_at", "expires_in", "results"]));
    body.fill(0);
    let mut o = parsed?;
    let code = match o.get("code").and_then(|v| v.as_str()) {
        Some(c) if is_b32(c, 8) => c.to_string(),
        _ => return bad_answer(),
    };
    let ticket = match o.remove("ticket") {
        Some(serde_json::Value::String(t)) => Secret::from_string(t),
        _ => return bad_answer(),
    };
    if !is_b32(ticket.as_str(), 52) {
        return bad_answer();
    }
    let Some(expires_in) = o.get("expires_in").and_then(|v| v.as_u64()).filter(|n| (60..=900).contains(n)) else { return bad_answer() };
    if o.get("results").and_then(|v| v.as_u64()) != Some(want_results as u64) {
        return bad_answer();
    }
    if !o.get("url").is_some_and(|v| v.is_string()) || !o.get("expires_at").is_some_and(|v| v.is_string()) {
        return bad_answer();
    }
    Ok(Session { code, ticket, expires_in })
}

/// Map a refused POST answer to a refusal. Only fixed texts: nothing the site
/// sends is echoed.
fn post_refusal(status: u32, body: &[u8]) -> Refusal {
    let r = |code: &'static str, text: &str| Refusal { code, text: text.into() };
    if (300..=399).contains(&status) {
        return r("UPLOAD_REDIRECT", "The site answered with a redirect, which is refused; it was not followed and nothing more was sent.");
    }
    let v = serde_json::from_slice::<serde_json::Value>(body).ok();
    let field = |k: &str| v.as_ref().and_then(|v| v.get(k).and_then(|e| e.as_str()).map(str::to_string));
    let err = field("error");
    match (status, err.as_deref()) {
        // 0.1.5: a part that cannot join its benchmark on the site. The same stop as every other
        // refused file; the code names why from a closed table (the launcher shows its own
        // sentence per code), and so does the sentence.
        (409, Some("session_conflict")) => {
            let (code, words) = session_conflict(field("reason").as_deref());
            r(code, &format!("The site could not add this part to its benchmark ({words})."))
        }
        (403, Some("payload_not_listed")) => r("UPLOAD_REJECTED", "The site refused a file the approval did not list."),
        (403, Some("payload_used")) => r("UPLOAD_REJECTED", "The site says this file was already sent in this approval."),
        (403, Some("session_used")) => r("UPLOAD_REJECTED", "The approval was already used up. Share again to get a new code."),
        (403, Some("expired")) => r("UPLOAD_EXPIRED", "The approval expired before the upload finished. Share again to get a new code."),
        (409, _) => r("UPLOAD_REJECTED", "The site already holds a result with this submission id."),
        (413, _) => r("UPLOAD_REJECTED", "The site says the result file is too large."),
        (400 | 422, _) => r("UPLOAD_REJECTED", "The site found the result file not valid."),
        (429, _) => r("UPLOAD_RATE_LIMITED", "The site is receiving too many uploads from this connection. Wait a minute and share again."),
        _ => Refusal { code: "UPLOAD_REJECTED", text: format!("The site refused the upload (HTTP {status}).") },
    }
}

/// 0.1.5: the site's `session_conflict` reason as a closed refusal code and plain words
/// (fixed texts only; an unknown reason is never echoed and gets `UPLOAD_CONFLICT`).
fn session_conflict(reason: Option<&str>) -> (&'static str, &'static str) {
    match reason {
        Some("test") => ("UPLOAD_CONFLICT_TEST", "the benchmark on the site is a different test"),
        Some("part_count") => ("UPLOAD_CONFLICT_PART_COUNT", "the benchmark on the site has a different number of parts"),
        Some("pack") => ("UPLOAD_CONFLICT_PACK", "this part's pack does not belong to that benchmark"),
        Some("part") => ("UPLOAD_CONFLICT_PART", "that part of the benchmark is already on the site"),
        Some("setup") => ("UPLOAD_CONFLICT_SETUP", "this part was run with different settings or hardware than the rest of the benchmark"),
        Some("full") => ("UPLOAD_CONFLICT_FULL", "the benchmark on the site already has all its parts"),
        Some("expired") => ("UPLOAD_CONFLICT_EXPIRED", "the benchmark on the site no longer takes new parts"),
        _ => ("UPLOAD_CONFLICT", "the parts do not match"),
    }
}

/// Wait until the session is approved, polling at most until it expires
/// (counted in waited seconds, so a slower poll after a 429 does not extend it).
fn wait_for_approval(transport: &mut dyn Transport, s: &Session) -> Result<(), Refusal> {
    let budget = s.expires_in + POLL_SECS;
    let mut waited = 0u64;
    let mut next = POLL_SECS;
    let mut failures = 0u32;
    let path = format!("{SESSIONS_PATH}/{}", s.code);
    while waited < budget {
        transport.wait(next);
        waited += next;
        next = POLL_SECS;
        let req = ApiRequest { method: Method::Get, path: path.clone(), ticket: Some(&s.ticket), bearer: None, body: None, cap: SESSION_ANSWER_MAX };
        let res = match transport.send(&req) {
            Ok(r) => r,
            Err(e) if e.code == "FETCH_TOO_LARGE" => return Err(net_refusal(e, "")),
            Err(_) => {
                failures += 1;
                if failures >= POLL_FAILURES_MAX {
                    return refuse("UPLOAD_NETWORK", "The site could not be reached while waiting for approval. Check your internet connection and share again.");
                }
                continue;
            }
        };
        match res.status {
            200 => failures = 0,
            300..=399 => return Err(post_refusal(res.status, &[])),
            404 => return refuse("UPLOAD_SESSION_LOST", "The site no longer knows this approval. Share again to get a new code."),
            // Rate limited: back off politely; not a failure (the lifetime bounds it).
            429 => {
                next = POLL_LIMITED_SECS;
                continue;
            }
            500..=599 => {
                failures += 1;
                if failures >= POLL_FAILURES_MAX {
                    return refuse("UPLOAD_NETWORK", "The site did not answer while waiting for approval. Share again later.");
                }
                continue;
            }
            _ => return bad_answer(),
        }
        let o = answer_object(&res.body, Some(&["status", "expires_at", "approved_at", "used_at", "upload_id"]))?;
        match o.get("status").and_then(|v| v.as_str()) {
            Some("pending") => continue,
            Some("approved") => return Ok(()),
            Some("expired") => return refuse("UPLOAD_EXPIRED", "The approval code expired before it was approved. Nothing was sent."),
            Some("used") => return refuse("UPLOAD_SESSION_LOST", "This approval was already used. Share again to get a new code."),
            _ => return bad_answer(),
        }
    }
    refuse("UPLOAD_TIMEOUT", "Nobody approved the upload in time. Nothing was sent.")
}

/// The whole upload: check and read the files, create a session listing their
/// SHA-256, print the code, wait for approval, then send each file once.
/// `commit` is asked once, when the site reports the approval and before
/// anything is sent: `false` (the launcher is already gone) sends nothing.
/// Returns how many results are on the site.
#[allow(clippy::too_many_arguments)]
fn run_upload(
    files: &[String],
    env: &HostEnv,
    drive_ok: &mut dyn FnMut(char) -> bool,
    opted_out: bool,
    privacy_ok: &dyn Fn(&[u8]) -> bool,
    transport: &mut dyn Transport,
    store: &mut dyn TokenStore,
    emit: &mut dyn FnMut(&str),
    commit: &mut dyn FnMut() -> bool,
) -> Result<usize, Refusal> {
    if opted_out {
        return refuse("UPLOAD_DISABLED", "Uploading is turned off on this PC (MBENCH_NO_UPLOAD). Nothing was read or sent.");
    }
    if files.is_empty() || files.len() > UPLOAD_MAX_FILES {
        return usage("Give 1 to 6 result files.");
    }
    let roots = upload_runs_roots(env, drive_ok);
    if roots.is_empty() {
        return file_invalid();
    }
    let mut payloads: Vec<Payload> = Vec::with_capacity(files.len());
    for f in files {
        let p = load_payload(f, &roots, drive_ok, privacy_ok)?;
        if payloads.iter().any(|q| q.sha256 == p.sha256) {
            return refuse("UPLOAD_SAME_FILE", "Two of the files hold the same result. Share each result once.");
        }
        payloads.push(p);
    }
    store.prepare()?;

    let listed: Vec<&str> = payloads.iter().map(|p| p.sha256.as_str()).collect();
    let req_body = serde_json::to_vec(&serde_json::json!({ "payloads": listed })).map_err(|_| Refusal { code: "UPLOAD_NETWORK", text: "The request could not be built.".into() })?;
    let req = ApiRequest { method: Method::Post, path: SESSIONS_PATH.to_string(), ticket: None, bearer: None, body: Some(&req_body), cap: SESSION_ANSWER_MAX };
    let res = transport.send(&req).map_err(|e| net_refusal(e, "The site could not be reached, so nothing was sent."))?;
    match res.status {
        201 => {}
        300..=399 => return Err(post_refusal(res.status, &[])),
        429 => return refuse("UPLOAD_RATE_LIMITED", "The site is receiving too many requests from this connection. Wait a minute and share again."),
        _ => return Err(Refusal { code: "UPLOAD_SESSION_FAILED", text: format!("The site could not start an upload (HTTP {}). Nothing was sent.", res.status) }),
    }
    let session = parse_session(res.body, payloads.len())?;
    emit(&format!("CODE {} {}", session.code, session.expires_in));
    wait_for_approval(transport, &session)?;
    if !commit() {
        return refuse("UPLOAD_SESSION_LOST", "The launcher closed before the upload was approved. Nothing was sent.");
    }
    emit("APPROVED");

    let mut done = 0usize;
    for (i, p) in payloads.iter().enumerate() {
        let n = i + 1;
        // I-2: from here (a POST may reach the site) until this file's token is saved and its
        // RESULT line written, the hard deadline waits (bounded by UPLOAD_CRITICAL_GRACE). Once
        // the deadline has passed, no new send starts.
        let Some(_critical) = CriticalPart::enter() else {
            std::process::exit(EXIT_DEADLINE);
        };
        let req = ApiRequest { method: Method::Post, path: RESULTS_PATH.to_string(), ticket: Some(&session.ticket), bearer: None, body: Some(&p.bytes), cap: RESULT_ANSWER_MAX };
        // Never retried: a failed send may still have been stored.
        let mut res = transport.send(&req).map_err(|e| net_refusal(e, &format!("The connection failed while sending result {n}; check the site before sharing it again.")))?;
        match res.status {
            201 => {
                let parsed = answer_object(&res.body, None);
                let token = parsed.and_then(|mut o| {
                    let (id, link) = checked_link(&o)?;
                    if o.get("duplicate").is_some() {
                        return bad_answer();
                    }
                    match o.remove("delete_token") {
                        Some(serde_json::Value::String(t)) if is_b32(&t, 52) => Ok((id, link, Secret::from_string(t))),
                        Some(serde_json::Value::String(t)) => {
                            drop(Secret::from_string(t));
                            bad_answer()
                        }
                        _ => bad_answer(),
                    }
                });
                res.body.fill(0);
                let (id, link, token) = token?;
                let saved = store.save(&id, &token, &link, &p.sha256);
                emit(&format!("RESULT {n} new {link}"));
                saved?;
            }
            200 => {
                let o = answer_object(&res.body, Some(&["duplicate", "upload_id", "url"]))?;
                if o.get("duplicate").and_then(|v| v.as_bool()) != Some(true) {
                    return bad_answer();
                }
                let (_, link) = checked_link(&o)?;
                emit(&format!("RESULT {n} existing {link}"));
            }
            s => return Err(post_refusal(s, &res.body)),
        }
        done += 1;
    }
    Ok(done)
}

/// One HTTPS request to [`SITE_HOST`] with WinHTTP: redirects are never
/// followed (a 3xx comes back as its status), cookies and authentication are
/// off, the final address must still be the site, and the answer is capped.
fn http_api(req: &ApiRequest) -> Result<ApiResponse, Refusal> {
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
    set_u32_option(api, session.0, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, "could not turn redirects off")?;
    set_u32_option(api, session.0, WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, "could not set the logon policy")?;
    let host_w = wide(SITE_HOST);
    // SAFETY: live session handle, NUL-terminated host.
    let connect = check_handle(unsafe { (api.connect)(session.0, host_w.as_ptr(), 443, 0) }, "could not connect to the site")?;
    let verb_w = wide(match req.method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Delete => "DELETE",
    });
    let path_w = wide(&req.path);
    // SAFETY: live connect handle, NUL-terminated verb and path; HTTPS flag set, no referrer/accept types.
    let request = check_handle(
        unsafe { (api.open_request)(connect.0, verb_w.as_ptr(), path_w.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) },
        "could not create the HTTPS request",
    )?;
    set_u32_option(api, request.0, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, "could not turn redirects off")?;
    if let Err(_e) = set_u32_option(api, request.0, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION, "") {
        // As in http_get: the request sets no cookies and no credentials either way.
    }
    let mut headers: Vec<u16> = Vec::new();
    headers.extend("Accept: application/json\r\n".encode_utf16());
    if req.body.is_some() {
        headers.extend("Content-Type: application/json\r\n".encode_utf16());
    }
    if let Some(t) = req.ticket {
        headers.extend("X-Upload-Session-Ticket: ".encode_utf16());
        headers.extend(t.as_str().encode_utf16());
        headers.extend("\r\n".encode_utf16());
    }
    if let Some(t) = req.bearer {
        headers.extend("Authorization: Bearer ".encode_utf16());
        headers.extend(t.as_str().encode_utf16());
        headers.extend("\r\n".encode_utf16());
    }
    let header_len = headers.len() as u32;
    headers.push(0);
    let (body_ptr, body_len) = match req.body {
        Some(b) => (b.as_ptr() as *const c_void, b.len() as u32),
        None => (std::ptr::null(), 0),
    };
    // SAFETY: live request handle; header buffer and body slice outlive the call and their lengths match.
    let sent = unsafe { (api.send_request)(request.0, headers.as_ptr(), header_len, body_ptr, body_len, body_len, 0) } != 0;
    headers.fill(0);
    std::hint::black_box(&headers);
    if !sent {
        return Err(http_refusal("could not send the request"));
    }
    // SAFETY: live request handle.
    if unsafe { (api.receive_response)(request.0, std::ptr::null_mut()) } == 0 {
        return Err(http_refusal("no response from the server"));
    }
    let mut status = 0u32;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: live request handle, out-buffer and size match.
    let status_ok = unsafe {
        (api.query_headers)(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut status as *mut u32 as *mut c_void, &mut status_len, std::ptr::null_mut())
    } != 0;
    if !status_ok {
        return Err(http_refusal("could not read the HTTP status"));
    }
    if (300..=399).contains(&status) {
        // Never followed and never read.
        return Ok(ApiResponse { status, body: Vec::new() });
    }
    let mut url_buf = [0u16; 2048];
    let mut url_len = (url_buf.len() * 2) as u32;
    // SAFETY: live request handle, UTF-16 buffer and byte length match.
    let url_ok = unsafe { (api.query_option)(request.0, WINHTTP_OPTION_URL, url_buf.as_mut_ptr() as *mut c_void, &mut url_len) } != 0 && url_len >= 2;
    if !url_ok {
        return refuse("FETCH_HTTP_FAILED", "The answer's address could not be checked; refusing it.");
    }
    let units = ((url_len as usize) / 2).min(url_buf.len());
    final_url_check(String::from_utf16_lossy(&url_buf[..units]).trim_end_matches('\0'), Some(&[SITE_HOST]))?;
    let mut clen = 0u32;
    let mut clen_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: live request handle; a missing Content-Length is not an error.
    let clen_ok = unsafe {
        (api.query_headers)(request.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut clen as *mut u32 as *mut c_void, &mut clen_len, std::ptr::null_mut())
    } != 0;
    body_limit_len_check(BodyLimit::Cap(req.cap), clen_ok.then_some(clen as u64))?;
    let mut body = Vec::new();
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let mut got = 0u32;
        // SAFETY: live request handle, buffer and received-byte out-pointer match.
        let read_ok = unsafe { (api.read_data)(request.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut got) } != 0;
        if !read_ok {
            return Err(http_refusal("the answer stream failed"));
        }
        if got == 0 {
            break;
        }
        if body.len() as u64 + got as u64 > req.cap {
            return refuse("FETCH_TOO_LARGE", "The answer is larger than allowed, so it was stopped.");
        }
        body.extend_from_slice(&buf[..got as usize]);
    }
    buf.fill(0);
    Ok(ApiResponse { status, body })
}

struct LiveTransport;

impl Transport for LiveTransport {
    fn send(&mut self, req: &ApiRequest) -> Result<ApiResponse, Refusal> {
        http_api(req)
    }
    fn wait(&mut self, secs: u64) {
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
}

// L5: the upload helper's launcher watch and hard deadline (see the contract above).
const PHASE_WAITING: u8 = 0;
const PHASE_SENDING: u8 = 1;
const PHASE_LAUNCHER_GONE: u8 = 2;

/// Whether stdin is a pipe: the launcher starts the helper with one and keeps
/// its writing end open while it runs. A console, NUL or a file is not watched.
fn stdin_is_pipe() -> bool {
    use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
    use windows::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
    // SAFETY: plain queries on this process's own standard handle.
    match unsafe { GetStdHandle(STD_INPUT_HANDLE) } {
        Ok(h) if !h.is_invalid() && !h.0.is_null() => (unsafe { GetFileType(h) }) == FILE_TYPE_PIPE,
        _ => false,
    }
}

/// Block until the writing end of `r` is gone (end of file or a broken pipe).
/// Anything read is discarded: the launcher never sends anything.
fn wait_for_pipe_end(mut r: impl Read) {
    let mut buf = [0u8; 64];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return,
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

/// I-2: the send-and-save steps under way (low bits) and the "deadline passed"
/// bit. Set only by [`CriticalPart`] and [`deadline_reached`].
static UPLOAD_CRITICAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const CRITICAL_DEADLINE_BIT: u32 = 1 << 31;

/// One send-and-save step: from the moment a POST may reach the site until its
/// delete token is saved and its RESULT line written. While one is held, the
/// hard deadline waits (at most its grace); after the deadline no new one starts.
struct CriticalPart;

impl CriticalPart {
    /// `None` once the hard deadline has passed (no new send may start).
    // `fetch_update` keeps older toolchains building (its newer name is not available there).
    #[allow(deprecated)]
    fn enter() -> Option<CriticalPart> {
        use std::sync::atomic::Ordering;
        UPLOAD_CRITICAL.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| (v & CRITICAL_DEADLINE_BIT == 0).then_some(v + 1)).ok().map(|_| CriticalPart)
    }
}

impl Drop for CriticalPart {
    fn drop(&mut self) {
        UPLOAD_CRITICAL.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The hard deadline: block new sends, wait until no send-and-save step is
/// under way or `grace` has passed, then exit [`EXIT_DEADLINE`].
fn deadline_reached(grace: std::time::Duration) -> ! {
    use std::sync::atomic::Ordering;
    UPLOAD_CRITICAL.fetch_or(CRITICAL_DEADLINE_BIT, Ordering::SeqCst);
    let start = std::time::Instant::now();
    while UPLOAD_CRITICAL.load(Ordering::SeqCst) & !CRITICAL_DEADLINE_BIT != 0 && start.elapsed() < grace {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::process::exit(EXIT_DEADLINE);
}

/// Start the hard-deadline thread and, with `watch_launcher`, the launcher
/// watch on stdin. Returns the shared phase: [`PHASE_WAITING`] until the
/// approval is accepted with [`accept_approval`]. At `deadline` the helper
/// ends ([`deadline_reached`]: a send-and-save step under way is finished
/// first, for at most `grace`).
fn start_upload_guard(deadline: std::time::Duration, grace: std::time::Duration, watch_launcher: bool) -> Result<std::sync::Arc<std::sync::atomic::AtomicU8>, Refusal> {
    use std::sync::atomic::{AtomicU8, Ordering};
    let not_started = || Refusal { code: "UPLOAD_NETWORK", text: "The upload could not be started on this PC. Nothing was sent.".into() };
    let phase = std::sync::Arc::new(AtomicU8::new(PHASE_WAITING));
    std::thread::Builder::new()
        .spawn(move || {
            std::thread::sleep(deadline);
            deadline_reached(grace);
        })
        .map_err(|_| not_started())?;
    if watch_launcher {
        let p = std::sync::Arc::clone(&phase);
        std::thread::Builder::new()
            .spawn(move || {
                wait_for_pipe_end(std::io::stdin());
                // Before the approval was accepted: stop now, nothing was sent.
                // After it: keep going until every token is saved.
                if p.compare_exchange(PHASE_WAITING, PHASE_LAUNCHER_GONE, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    std::process::exit(EXIT_LAUNCHER_GONE);
                }
            })
            .map_err(|_| not_started())?;
    }
    Ok(phase)
}

/// Accept the approval: from now on the helper finishes even without the
/// launcher. `false` when the launcher left first (the watch is exiting).
fn accept_approval(phase: &std::sync::atomic::AtomicU8) -> bool {
    use std::sync::atomic::Ordering;
    phase.compare_exchange(PHASE_WAITING, PHASE_SENDING, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// One stdout line that never panics or stops the helper: once the launcher is
/// gone the pipe is broken, and the remaining sends and token saves must still
/// happen. Write errors are ignored.
fn out_line(line: &str) {
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

/// The upload command after its guard is running: the upload, then its last
/// line. Returns the exit code (0 or 3).
#[allow(clippy::too_many_arguments)]
fn upload_and_report(
    files: &[String],
    env: &HostEnv,
    drive_ok: &mut dyn FnMut(char) -> bool,
    opted_out: bool,
    privacy_ok: &dyn Fn(&[u8]) -> bool,
    transport: &mut dyn Transport,
    store: &mut dyn TokenStore,
    phase: &std::sync::atomic::AtomicU8,
) -> u8 {
    let mut commit = || {
        if accept_approval(phase) {
            return true;
        }
        // The launcher watch already decided to stop; never send after that.
        std::process::exit(EXIT_LAUNCHER_GONE);
    };
    let res = run_upload(files, env, drive_ok, opted_out, privacy_ok, transport, store, &mut |l: &str| out_line(l), &mut commit);
    let (line, exit) = upload_last_line(&res);
    out_line(&line);
    exit
}

/// The upload's last stdout line and exit code (`OK:` 0, `REFUSED <CODE>:` 3).
fn upload_last_line(res: &Result<usize, Refusal>) -> (String, u8) {
    match res {
        Ok(n) => (format!("OK: {n} result{} shared on medusabench.com.", if *n == 1 { " is" } else { "s are" }), 0),
        Err(r) => (format!("REFUSED {}: {}", r.code, r.text), 3),
    }
}

/// Delete tokens in `<store>\upload-tokens\<id>.json`: a folder created with
/// the protected DACL of the copy records (user and SYSTEM only) and checked
/// before every write; files are created new, never replaced.
struct FileTokenStore {
    local_appdata: Option<PathBuf>,
}

impl FileTokenStore {
    fn dir(&self) -> Option<PathBuf> {
        self.local_appdata.as_deref().map(|la| config::store_dir(la).join(UPLOAD_TOKENS_DIR))
    }
}

fn token_folder_weak() -> Refusal {
    Refusal { code: "UPLOAD_TOKEN_FOLDER", text: "The folder that keeps your delete tokens is missing, a link or not protected. Remove the upload-tokens folder in your mbench data folder, then share again.".into() }
}

impl TokenStore for FileTokenStore {
    fn prepare(&mut self) -> Result<(), Refusal> {
        let Some(la) = self.local_appdata.as_deref() else { return Err(token_folder_weak()) };
        let store = config::store_dir(la);
        if !fsread::is_plain_dir(&store) || !mbench_vicehook::record::no_reparse(&store) {
            return Err(token_folder_weak());
        }
        let dir = store.join(UPLOAD_TOKENS_DIR);
        if !fsread::exists_nofollow(&dir) {
            let user = mbench_detect::out::current_user_sid().ok_or_else(token_folder_weak)?;
            mbench_detect::out::create_protected_dir(&dir, &user).map_err(|_| token_folder_weak())?;
        }
        if !mbench_vicehook::record::no_reparse(&dir) || !mbench_vicehook::record::protected_dir_ok(&dir) {
            return Err(token_folder_weak());
        }
        Ok(())
    }

    fn save(&mut self, upload_id: &str, token: &Secret, url: &str, payload_sha256: &str) -> Result<(), Refusal> {
        let not_saved = || Refusal { code: "UPLOAD_TOKEN_NOT_SAVED", text: "The result is on the site, but its delete token could not be saved, so it can only be removed by the site owner.".into() };
        if !is_b32(upload_id, 26) {
            return Err(not_saved());
        }
        self.prepare().map_err(|_| not_saved())?;
        let dir = self.dir().ok_or_else(not_saved)?;
        let mut bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema": UPLOAD_TOKEN_SCHEMA,
            "upload_id": upload_id,
            "url": url,
            "payload_sha256": payload_sha256,
            "delete_token": token.as_str(),
        }))
        .map_err(|_| not_saved())?;
        let r = mbench_detect::out::write_new_file_in(&dir, &format!("{upload_id}.json"), &bytes);
        bytes.fill(0);
        std::hint::black_box(&bytes);
        r.map_err(|_| not_saved())
    }
}

// 0.1.6: `mbench-fetch delete --id <id> [--id <id> ...]` removes uploaded results with the
// delete keys `upload` saved. For each id in order it reads that id's key file from the
// key folder (the same folder rules and ACL check as when it was written, read only),
// sends `DELETE /api/v1/results/<id>` with `Authorization: Bearer <key>` (no redirect
// followed, answer capped at [`DELETE_ANSWER_MAX`] and parsed strictly, never retried) and
// prints, one line each:
//
// * `DELETED <id>`: the site removed this result (one line per id it reports; it removes
//   every part of the benchmark that came from the same upload). Its key file is then removed.
// * `GONE <id>`: the site has no result with this id for this key (404
//   `not_found_or_bad_token`): already removed, or the key does not match. The key file stays.
// * last line `DONE` (exit 0) or `REFUSED <CODE>: <sentence>` (exit 3). Lines printed
//   before a refusal stay true.
//
// An id the site already reported is not sent again. The key is never printed or logged.

/// Most ids one `delete` takes (one benchmark: the upload's file cap).
const DELETE_MAX_IDS: usize = UPLOAD_MAX_FILES;
/// The site's delete answer is three short keys and at most a few ids.
const DELETE_ANSWER_MAX: u64 = 4 * 1024;
/// Most `DELETED` / `GONE` lines one run prints (the site reports at most 17 ids per
/// delete; one benchmark has at most 8 parts). More is refused as a bad answer.
const DELETE_REPORTED_MAX: usize = 48;
/// A key file is about 250 bytes.
const TOKEN_FILE_MAX: u64 = 4 * 1024;

/// Reads (and after a confirmed delete removes) the delete key of one result.
trait KeyStore {
    fn load(&mut self, upload_id: &str) -> Result<Secret, Refusal>;
    fn forget(&mut self, upload_id: &str);
}

fn key_missing() -> Refusal {
    Refusal { code: "DELETE_KEY_MISSING", text: "This PC has no delete key for that result (it was uploaded from another PC, or its key was not saved), so it was not removed.".into() }
}
fn key_folder_weak() -> Refusal {
    Refusal { code: "DELETE_KEY_FOLDER", text: "The folder that keeps your delete keys is a link or not protected, so no key was read and nothing was removed.".into() }
}
fn key_invalid() -> Refusal {
    Refusal { code: "DELETE_KEY_INVALID", text: "The delete key file for that result is not one this helper wrote, so it was not used and nothing was removed.".into() }
}

impl FileTokenStore {
    /// The key folder, checked as [`TokenStore::prepare`] checks it, without creating anything.
    fn existing_dir(&self) -> Result<PathBuf, Refusal> {
        let Some(la) = self.local_appdata.as_deref() else { return Err(key_missing()) };
        let store = config::store_dir(la);
        if !fsread::exists_nofollow(&store) {
            return Err(key_missing());
        }
        if !fsread::is_plain_dir(&store) || !mbench_vicehook::record::no_reparse(&store) {
            return Err(key_folder_weak());
        }
        let dir = store.join(UPLOAD_TOKENS_DIR);
        if !fsread::exists_nofollow(&dir) {
            return Err(key_missing());
        }
        if !mbench_vicehook::record::no_reparse(&dir) || !mbench_vicehook::record::protected_dir_ok(&dir) {
            return Err(key_folder_weak());
        }
        Ok(dir)
    }
}

impl KeyStore for FileTokenStore {
    fn load(&mut self, upload_id: &str) -> Result<Secret, Refusal> {
        if !is_b32(upload_id, 26) {
            return Err(key_invalid());
        }
        let dir = self.existing_dir()?;
        let path = dir.join(format!("{upload_id}.json"));
        if !fsread::exists_nofollow(&path) {
            return Err(key_missing());
        }
        // A plain file only (a link is refused by the read), at most TOKEN_FILE_MAX bytes.
        let mut bytes = fsread::read_capped(&path, TOKEN_FILE_MAX).map_err(|_| key_invalid())?;
        let parsed = serde_json::from_slice::<serde_json::Value>(&bytes);
        bytes.fill(0);
        std::hint::black_box(&bytes);
        let Ok(serde_json::Value::Object(mut o)) = parsed else { return Err(key_invalid()) };
        let token = match o.remove("delete_token") {
            Some(serde_json::Value::String(t)) => Secret::from_string(t),
            _ => return Err(key_invalid()),
        };
        let keys_ok = o.len() == 4 && ["schema", "upload_id", "url", "payload_sha256"].iter().all(|k| o.contains_key(*k));
        let fields_ok = o.get("schema").and_then(|v| v.as_str()) == Some(UPLOAD_TOKEN_SCHEMA)
            && o.get("upload_id").and_then(|v| v.as_str()) == Some(upload_id)
            && o.get("url").and_then(|v| v.as_str()) == Some(result_link(upload_id).as_str())
            && o.get("payload_sha256").is_some_and(|v| v.is_string());
        if !keys_ok || !fields_ok || !is_b32(token.as_str(), 52) {
            return Err(key_invalid());
        }
        Ok(token)
    }

    fn forget(&mut self, upload_id: &str) {
        if !is_b32(upload_id, 26) {
            return;
        }
        if let Ok(dir) = self.existing_dir() {
            let _ = mbench_detect::out::discard_loose_file_in(&dir, &format!("{upload_id}.json"));
        }
    }
}

fn delete_bad_answer<T>() -> Result<T, Refusal> {
    refuse("DELETE_BAD_ANSWER", "medusabench.com sent an answer this version does not accept. The result may or may not be removed; open its page to check.")
}

/// The ids a `200` delete answer reports: exactly `{deleted:true, upload_ids:[...], session_deleted}`,
/// 1 to [`DELETE_REPORTED_MAX`] distinct ids of 26 characters `[a-z2-7]`, the one asked for among them.
fn parse_deleted(body: &[u8], asked: &str) -> Result<Vec<String>, Refusal> {
    let o = answer_object(body, Some(&["deleted", "upload_ids", "session_deleted"])).or_else(|_| delete_bad_answer())?;
    if o.get("deleted").and_then(|v| v.as_bool()) != Some(true) || !o.get("session_deleted").is_some_and(|v| v.is_boolean()) {
        return delete_bad_answer();
    }
    let Some(list) = o.get("upload_ids").and_then(|v| v.as_array()) else { return delete_bad_answer() };
    if list.is_empty() || list.len() > DELETE_REPORTED_MAX {
        return delete_bad_answer();
    }
    let mut ids: Vec<String> = Vec::with_capacity(list.len());
    for v in list {
        match v.as_str() {
            Some(id) if is_b32(id, 26) && !ids.iter().any(|x| x == id) => ids.push(id.to_string()),
            _ => return delete_bad_answer(),
        }
    }
    if !ids.iter().any(|x| x == asked) {
        return delete_bad_answer();
    }
    Ok(ids)
}

/// The whole delete: one request per id the site has not already reported. Returns how many
/// ids were reported (`DELETED` and `GONE` lines).
fn run_delete(ids: &[String], transport: &mut dyn Transport, keys: &mut dyn KeyStore, emit: &mut dyn FnMut(&str)) -> Result<usize, Refusal> {
    if ids.is_empty() || ids.len() > DELETE_MAX_IDS || !ids.iter().all(|i| is_b32(i, 26)) {
        return usage("Give 1 to 6 result ids.");
    }
    let mut reported: Vec<String> = Vec::new();
    for id in ids {
        if reported.contains(id) {
            continue;
        }
        let token = keys.load(id)?;
        // Never retried: a request that failed on the way may still have reached the site.
        let sent = transport.send(&ApiRequest { method: Method::Delete, path: format!("{RESULTS_PATH}/{id}"), ticket: None, bearer: Some(&token), body: None, cap: DELETE_ANSWER_MAX });
        drop(token);
        let res = sent.map_err(|e| {
            if e.code == "FETCH_TOO_LARGE" {
                Refusal { code: "DELETE_BAD_ANSWER", text: "medusabench.com sent an answer larger than allowed. The result may or may not be removed; open its page to check.".into() }
            } else {
                Refusal { code: "DELETE_NETWORK", text: "The connection to medusabench.com failed. Check your internet connection and try again.".into() }
            }
        })?;
        match res.status {
            200 => {
                let gone = parse_deleted(&res.body, id)?;
                let new: Vec<String> = gone.into_iter().filter(|g| !reported.contains(g)).collect();
                if reported.len() + new.len() > DELETE_REPORTED_MAX {
                    return delete_bad_answer();
                }
                for g in new {
                    emit(&format!("DELETED {g}"));
                    keys.forget(&g);
                    reported.push(g);
                }
            }
            404 => {
                let o = answer_object(&res.body, Some(&["error"])).or_else(|_| delete_bad_answer())?;
                if o.get("error").and_then(|v| v.as_str()) != Some("not_found_or_bad_token") || reported.len() >= DELETE_REPORTED_MAX {
                    return delete_bad_answer();
                }
                emit(&format!("GONE {id}"));
                reported.push(id.clone());
            }
            300..=399 => return refuse("DELETE_REDIRECT", "medusabench.com answered with a redirect, which is refused; it was not followed and nothing more was sent."),
            429 => return refuse("DELETE_RATE_LIMITED", "medusabench.com is receiving too many requests from this connection. Wait a minute and try again."),
            s => return Err(Refusal { code: "DELETE_FAILED", text: format!("medusabench.com did not remove the result (HTTP {s}).") }),
        }
    }
    Ok(reported.len())
}

/// The delete command: its lines, then its last line. Returns the exit code (0 or 3).
fn delete_and_report(ids: &[String], transport: &mut dyn Transport, keys: &mut dyn KeyStore) -> u8 {
    match run_delete(ids, transport, keys, &mut |l: &str| out_line(l)) {
        Ok(_) => {
            out_line("DONE");
            0
        }
        Err(r) => {
            out_line(&format!("REFUSED {}: {}", r.code, r.text));
            3
        }
    }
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
        Parsed::UpdateCheck { json } => {
            let env = sys::host_env();
            let res = record_dir_of(&env).and_then(|record| {
                let install = std::env::current_exe().map_err(|_| mbench_update::Refusal::new("UPDATE_NOT_INSTALLED", "")).and_then(|exe| Install::of_helper(&exe));
                run_signed_check_with(BUILD_VERSION, fetch_signed_live, &mbench_update::keys::trusted(), &record, install, || run_check_with(BUILD_TAG, BUILD_VERSION, fetch_manifest_live))
            });
            match res {
                Ok(r) => {
                    for line in format_signed_check(&r, json) {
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
        Parsed::UpdatePrepare => {
            let env = sys::host_env();
            let res = record_dir_of(&env).and_then(|record| {
                let exe = std::env::current_exe().map_err(|_| Refusal { code: "UPDATE_NOT_INSTALLED", text: "This program could not find its own folder.".into() })?;
                let inst = Install::of_helper(&exe).map_err(lib_refusal)?;
                run_prepare_with(BUILD_VERSION, &inst, fetch_signed_live, fetch_update_zip_live, &mbench_update::keys::trusted(), &record)
            });
            match res {
                Ok(s) => {
                    for line in format_prepare_lines(&s) {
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
        Parsed::UpdateApply(a) => {
            let (ok, line) = apply_and_report(&a);
            if ok {
                println!("OK: {line}");
                ExitCode::SUCCESS
            } else {
                println!("{line}");
                ExitCode::from(3)
            }
        }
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
        Parsed::Upload { files } => {
            // First, so a launcher that is already gone ends the helper at once.
            let phase = match start_upload_guard(UPLOAD_HARD_DEADLINE, UPLOAD_CRITICAL_GRACE, stdin_is_pipe()) {
                Ok(p) => p,
                Err(r) => {
                    out_line(&format!("REFUSED {}: {}", r.code, r.text));
                    return ExitCode::from(3);
                }
            };
            let env = sys::host_env();
            let mut drive_ok = sys::drive_is_fixed;
            let opted_out = upload_opted_out(std::env::var_os("MBENCH_NO_UPLOAD"));
            let needles = sys::host_needles(&env);
            let privacy_ok = |b: &[u8]| needles.self_test(b).is_empty();
            let mut store = FileTokenStore { local_appdata: env.local_appdata.clone() };
            ExitCode::from(upload_and_report(&files, &env, &mut drive_ok, opted_out, &privacy_ok, &mut LiveTransport, &mut store, &phase))
        }
        Parsed::Delete { ids } => {
            let env = sys::host_env();
            let mut store = FileTokenStore { local_appdata: env.local_appdata.clone() };
            ExitCode::from(delete_and_report(&ids, &mut LiveTransport, &mut store))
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
            ("zip_url_site", Box::new(|v| v["files"]["zip"]["url"] = serde_json::json!("https://medusabench.com/downloads/medusa-bench-v0.2.0.zip"))),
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
        assert!(valid_zip_url(&test_zip_url(tag), tag));
        for bad in [
            // The website is not a zip host (the site alone must not be able to deliver an update).
            format!("https://medusabench.com/downloads/medusa-bench-{tag}.zip"),
            format!("https://www.medusabench.com/downloads/medusa-bench-{tag}.zip"),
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
        assert!(final_url_check("https://medusabench.com/downloads/x.zip", Some(ZIP_REDIRECT_HOSTS)).is_err(), "the site is not a zip redirect host");
        assert!(!ZIP_REDIRECT_HOSTS.contains(&"medusabench.com"));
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

    // ---------------------------------------------------------------- upload

    const FAKE_CODE: &str = "fakecode";
    // Obviously fake secrets in the site's alphabet ([a-z2-7]).
    const FAKE_TICKET: &str = "faketicketfaketicketfaketicketfaketicketfaketicket22";
    const FAKE_DELETE: &str = "fakedeletetokenfakedeletetokenfakedeletetokenfakedel";
    const FAKE_ID: &str = "fakeuploadidfakeuploadid22";
    const FAKE_ID2: &str = "otheruploadidotheruploadid";

    fn share_doc(fps: [f64; 3]) -> mbench_score::share::ShareDoc {
        use mbench_score::share;
        let s = |n, fps: f64| share::ShareScene { scene: n, windows: 3, fps_median: fps, fps_min: fps - 1.0, cv_pct: Some(1.0), low1_fps: Some(fps * 0.8), p99_ms: Some(1000.0 / (fps * 0.8)), rendered_fps: Some(fps), hitches_per_min: None, gpu_bound_pct: None, crowd: None, p50_ms: None, p90_ms: None, p95_ms: None, p999_ms: None, min_frame_fps: None, pct_gt_33ms: None, pct_gt_50ms: None, low_1s_fps: None, still: None, motion: None, warnings: vec![], vram_headroom: None, frame_gen_ratio: None };
        let scenes = vec![s(1, fps[0]), s(2, fps[1]), s(3, fps[2])];
        let score = ((fps[0] * fps[1] * fps[2]).powf(1.0 / 3.0) * 100.0 / 60.0 * 10.0).round() / 10.0;
        share::ShareDoc {
            schema: share::SCHEMA.into(),
            client: share::Client { tool_version: "0".into() },
            submission_id: share::new_submission_id(),
            pack: share::Pack { pack_id: Some("v02".into()), pack_sha256: Some("a".repeat(64)), route_sha256: vec![] },
            game: share::Game { title_build: None, game_exe_sha12: None, save_bucket: None },
            runtime: share::Runtime { family: None, version: None, commit: None, gpu_line: None, backend: None, launcher: None },
            hw: share::Hw { gpu_name: None, gpu_vendor_id: None, driver: None, cpu_model: None, cpu_threads: None, ram_gb: None, os_build: None },
            settings: share::Settings { preset: None, console: None, resolution: None, frame_gen: None, frame_gen_on: false },
            result: share::ShareResult { score: Some(score), score_basis: "rendered".into(), reference_fps: 60.0, rendered_fps: Some(fps[1]), frame_gen_fps: None, low1_fps: None, partial: false, scenes, frame_gen_ratio: None, vram_headroom: None, light_deltas: vec![] },
            validity: share::Validity { valid: true, codes: vec![], comparability_key: None, attestation: share::ATTESTATION.into() },
            date: Some("2026-12-14".into()),
            personal: false,
            session: None,
        }
    }

    fn share_bytes(fps: [f64; 3]) -> Vec<u8> {
        let d = share_doc(fps);
        assert!(mbench_score::validate::is_ok(&mbench_score::validate::validate(&d)), "{:?}", mbench_score::validate::validate(&d));
        mbench_score::share::to_json(&d).into_bytes()
    }

    /// method, path, ticket, body
    type Sent = (Method, String, Option<String>, Option<Vec<u8>>);

    struct Fake {
        replies: std::collections::VecDeque<Result<ApiResponse, Refusal>>,
        sent: Vec<Sent>,
        waits: u32,
        wait_secs: Vec<u64>,
    }

    impl Fake {
        fn new(replies: Vec<(u32, String)>) -> Self {
            Fake { replies: replies.into_iter().map(|(status, b)| Ok(ApiResponse { status, body: b.into_bytes() })).collect(), sent: Vec::new(), waits: 0, wait_secs: Vec::new() }
        }
        fn posts_to(&self, path: &str) -> usize {
            self.sent.iter().filter(|s| s.0 == Method::Post && s.1 == path).count()
        }
    }

    impl Transport for Fake {
        fn send(&mut self, req: &ApiRequest) -> Result<ApiResponse, Refusal> {
            assert!(req.path.starts_with("/api/v1/"), "fixed API paths only: {}", req.path);
            self.sent.push((req.method, req.path.clone(), req.ticket.map(|t| t.as_str().to_string()), req.body.map(<[u8]>::to_vec)));
            self.replies.pop_front().unwrap_or_else(|| panic!("unexpected request {} {}", req.path, self.sent.len()))
        }
        fn wait(&mut self, secs: u64) {
            self.waits += 1;
            self.wait_secs.push(secs);
        }
    }

    #[derive(Default)]
    struct MemStore {
        saved: Vec<(String, String, String, String)>,
        fail_save: bool,
    }

    impl TokenStore for MemStore {
        fn prepare(&mut self) -> Result<(), Refusal> {
            Ok(())
        }
        fn save(&mut self, upload_id: &str, token: &Secret, url: &str, sha: &str) -> Result<(), Refusal> {
            if self.fail_save {
                return refuse("UPLOAD_TOKEN_NOT_SAVED", "test");
            }
            self.saved.push((upload_id.into(), token.as_str().into(), url.into(), sha.into()));
            Ok(())
        }
    }

    fn session_answer(n: usize) -> (u32, String) {
        (201, serde_json::json!({ "code": FAKE_CODE, "ticket": FAKE_TICKET, "url": format!("https://medusabench.com/device?code={FAKE_CODE}"), "expires_at": "2026-12-18T12:10:00Z", "expires_in": 600, "results": n }).to_string())
    }
    fn poll_answer(status: &str) -> (u32, String) {
        (200, serde_json::json!({ "status": status, "expires_at": "2026-12-18T12:10:00Z", "approved_at": null, "used_at": null, "upload_id": null }).to_string())
    }
    fn created_answer(id: &str) -> (u32, String) {
        (201, serde_json::json!({ "upload_id": id, "delete_token": FAKE_DELETE, "flags": [], "url": format!("/r/{id}"), "accepted_day": "2026-12-18", "attestation": "self-reported-unverified", "personal": false, "standing": null, "receipt": {} }).to_string())
    }
    fn existing_answer(id: &str) -> (u32, String) {
        (200, serde_json::json!({ "duplicate": true, "upload_id": id, "url": format!("/r/{id}") }).to_string())
    }

    struct UploadFixture {
        _t: tk::TempDir,
        env: HostEnv,
        runs: PathBuf,
    }

    fn upload_fixture() -> UploadFixture {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let runs = tk::mkdir(&la, "mbench\\runs\\2026-12-18\\run-1");
        UploadFixture { env: env_with(&la), runs, _t: t }
    }

    struct Outcome2 {
        res: Result<usize, Refusal>,
        lines: Vec<String>,
    }

    fn upload_with(fx: &UploadFixture, files: &[PathBuf], opted_out: bool, privacy: bool, fake: &mut Fake, store: &mut MemStore) -> Outcome2 {
        let files: Vec<String> = files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut lines: Vec<String> = Vec::new();
        let mut fixed = |_| true;
        let privacy_ok = |_: &[u8]| privacy;
        let res = run_upload(&files, &fx.env, &mut fixed, opted_out, &privacy_ok, fake, store, &mut |l: &str| lines.push(l.to_string()), &mut || true);
        // The ticket and the delete token never reach any output line or refusal.
        let mut all = lines.clone();
        if let Err(r) = &res {
            all.push(format!("REFUSED {}: {}", r.code, r.text));
            all.push(format!("{r:?}"));
        }
        for l in &all {
            assert!(!l.contains(FAKE_TICKET) && !l.contains(FAKE_DELETE), "secret in output: {l}");
        }
        Outcome2 { res, lines }
    }

    fn code_of(o: &Outcome2) -> &'static str {
        o.res.as_ref().err().map(|r| r.code).unwrap_or("OK")
    }

    #[test]
    fn upload_cli_takes_one_to_six_files_and_nothing_else() {
        match parse_cli(&sargs(&["upload", "--file", "C:\\a.lbshare", "--file=C:\\b.lbshare"])).unwrap() {
            Parsed::Upload { files } => assert_eq!(files, vec!["C:\\a.lbshare".to_string(), "C:\\b.lbshare".to_string()]),
            _ => panic!("expected upload"),
        }
        for bad in [
            vec!["upload"],
            vec!["upload", "--file"],
            vec!["upload", "--file", ""],
            vec!["upload", "--file", "C:\\a.lbshare", "--file", "c:\\A.lbshare"],
            vec!["upload", "--file", "1", "--file", "2", "--file", "3", "--file", "4", "--file", "5", "--file", "6", "--file", "7"],
            vec!["upload", "--file", "C:\\a.lbshare", "--ticket", "x"],
            vec!["upload", "--url", "https://example.invalid/"],
            vec!["upload", "C:\\a.lbshare"],
        ] {
            assert_eq!(parse_cli(&sargs(&bad)).err().unwrap().code, "FETCH_USAGE", "{bad:?}");
        }
        assert!(HELP.contains("upload --file") && HELP.contains("Share 1 to 6 result files"));
        let six = sargs(&["upload", "--file", "1", "--file", "2", "--file", "3", "--file", "4", "--file", "5", "--file", "6"]);
        assert!(matches!(parse_cli(&six).unwrap(), Parsed::Upload { files } if files.len() == UPLOAD_MAX_FILES), "six files are one share");
        assert!(upload_opted_out(Some("1".into())));
        assert!(upload_opted_out(Some("yes".into())));
        assert!(!upload_opted_out(Some("0".into())));
        assert!(!upload_opted_out(Some("".into())));
        assert!(!upload_opted_out(None));
    }

    #[test]
    fn upload_shares_files_after_approval_and_keeps_secrets_out_of_output() {
        let fx = upload_fixture();
        let a = share_bytes([60.0, 90.0, 45.0]);
        let b = share_bytes([61.0, 91.0, 46.0]);
        let fa = tk::put(&fx.runs, "a.lbshare", &a);
        let fb = tk::put(&fx.runs, "b.lbshare", &b);
        let mut fake = Fake::new(vec![session_answer(2), poll_answer("pending"), poll_answer("approved"), created_answer(FAKE_ID), existing_answer(FAKE_ID2)]);
        let mut store = MemStore::default();
        let o = upload_with(&fx, &[fa, fb], false, true, &mut fake, &mut store);
        assert_eq!(o.res.as_ref().ok(), Some(&2), "{:?}", o.res.as_ref().err());
        assert_eq!(
            o.lines,
            vec![
                format!("CODE {FAKE_CODE} 600"),
                "APPROVED".to_string(),
                format!("RESULT 1 new https://medusabench.com/r/{FAKE_ID}"),
                format!("RESULT 2 existing https://medusabench.com/r/{FAKE_ID2}"),
            ]
        );
        // The session lists exactly the SHA-256 of each payload, in order, with no ticket.
        let (m, path, ticket, body) = &fake.sent[0];
        assert_eq!((*m, path.as_str(), ticket.is_none()), (Method::Post, SESSIONS_PATH, true));
        let v: serde_json::Value = serde_json::from_slice(body.as_ref().unwrap()).unwrap();
        assert_eq!(v, serde_json::json!({ "payloads": [fsread::sha256_bytes(&a), fsread::sha256_bytes(&b)] }));
        // Polls carry the ticket; each POST carries the exact file bytes and the ticket, once.
        assert_eq!(fake.sent[1].1, format!("{SESSIONS_PATH}/{FAKE_CODE}"));
        assert_eq!(fake.sent[1].2.as_deref(), Some(FAKE_TICKET));
        assert_eq!(fake.sent[3].3.as_deref(), Some(a.as_slice()));
        assert_eq!(fake.sent[4].3.as_deref(), Some(b.as_slice()));
        assert!(fake.sent[3..].iter().all(|s| s.0 == Method::Post && s.1 == RESULTS_PATH && s.2.as_deref() == Some(FAKE_TICKET)));
        assert_eq!(fake.sent.len(), 5);
        // Only the new result has a delete token, and it went to the store.
        assert_eq!(store.saved, vec![(FAKE_ID.to_string(), FAKE_DELETE.to_string(), format!("https://medusabench.com/r/{FAKE_ID}"), fsread::sha256_bytes(&a))]);
    }

    #[test]
    fn upload_refuses_files_outside_the_runs_folder_links_and_oversized_files_before_any_request() {
        let fx = upload_fixture();
        let good = share_bytes([60.0, 90.0, 45.0]);
        let mut cases: Vec<(&str, PathBuf, &str)> = Vec::new();
        // Outside the store's runs folder.
        let outside = tk::mkdir(fx._t.path(), "elsewhere");
        cases.push(("outside", tk::put(&outside, "x.lbshare", &good), "UPLOAD_FILE_INVALID"));
        // The store itself, not its runs folder.
        let store_dir = fx.env.local_appdata.as_ref().unwrap().join("mbench");
        cases.push(("store", tk::put(&store_dir, "x.lbshare", &good), "UPLOAD_FILE_INVALID"));
        // A junction inside the runs folder pointing elsewhere.
        tk::junction(&fx.runs.join("linked"), &outside);
        cases.push(("junction", fx.runs.join("linked").join("x.lbshare"), "UPLOAD_FILE_INVALID"));
        // Wrong extension, dots, missing file, a folder.
        cases.push(("ext", tk::put(&fx.runs, "x.json", &good), "UPLOAD_FILE_INVALID"));
        cases.push(("dots", PathBuf::from(format!("{}\\..\\run-1\\x.lbshare", fx.runs.display())), "UPLOAD_FILE_INVALID"));
        cases.push(("missing", fx.runs.join("missing.lbshare"), "UPLOAD_FILE_INVALID"));
        cases.push(("folder", tk::mkdir(&fx.runs, "dir.lbshare"), "UPLOAD_FILE_INVALID"));
        // One byte over the site's cap.
        let mut big = good.clone();
        big.resize(SHARE_MAX_BYTES as usize + 1, b' ');
        cases.push(("oversized", tk::put(&fx.runs, "big.lbshare", &big), "UPLOAD_FILE_TOO_LARGE"));
        for (name, path, code) in cases {
            let mut fake = Fake::new(vec![]);
            let o = upload_with(&fx, &[path], false, true, &mut fake, &mut MemStore::default());
            assert_eq!(code_of(&o), code, "{name}");
            assert!(fake.sent.is_empty() && o.lines.is_empty(), "{name}: nothing may be sent or printed");
        }
    }

    #[test]
    fn upload_refuses_partial_invalid_private_and_repeated_results() {
        let fx = upload_fixture();
        let mut partial = share_doc([60.0, 90.0, 45.0]);
        partial.result.partial = true;
        let mut invalid = share_doc([60.0, 90.0, 45.0]);
        invalid.validity.valid = false;
        let mut implausible = share_doc([60.0, 90.0, 45.0]);
        implausible.result.score = Some(999.0);
        let good = share_bytes([60.0, 90.0, 45.0]);
        let mut bom = "\u{feff}".as_bytes().to_vec();
        bom.extend_from_slice(&good);
        let cases: Vec<(&str, Vec<u8>, bool, &str)> = vec![
            ("partial", mbench_score::share::to_json(&partial).into_bytes(), true, "UPLOAD_PARTIAL"),
            ("not valid", mbench_score::share::to_json(&invalid).into_bytes(), true, "UPLOAD_NOT_VALID"),
            ("implausible", mbench_score::share::to_json(&implausible).into_bytes(), true, "UPLOAD_NOT_VALID"),
            ("not json", b"not a result".to_vec(), true, "UPLOAD_NOT_A_RESULT"),
            ("bom", bom, true, "UPLOAD_NOT_A_RESULT"),
            ("not utf8", vec![0xff, 0xfe, b'{'], true, "UPLOAD_NOT_A_RESULT"),
            ("privacy", good.clone(), false, "UPLOAD_PRIVACY"),
        ];
        for (i, (name, bytes, privacy, code)) in cases.into_iter().enumerate() {
            let f = tk::put(&fx.runs, &format!("c{i}.lbshare"), &bytes);
            let mut fake = Fake::new(vec![]);
            let o = upload_with(&fx, &[f], false, privacy, &mut fake, &mut MemStore::default());
            assert_eq!(code_of(&o), code, "{name}");
            assert!(fake.sent.is_empty(), "{name}: nothing may be sent");
        }
        // The same bytes under two names.
        let f1 = tk::put(&fx.runs, "same1.lbshare", &good);
        let f2 = tk::put(&fx.runs, "same2.lbshare", &good);
        let mut fake = Fake::new(vec![]);
        assert_eq!(code_of(&upload_with(&fx, &[f1, f2], false, true, &mut fake, &mut MemStore::default())), "UPLOAD_SAME_FILE");
        assert!(fake.sent.is_empty());
    }

    /// 0.1.5: a part that cannot join its benchmark gets its own plain sentence (fixed words
    /// per reason, an unknown reason never echoed); a plain 409 keeps the duplicate sentence.
    #[test]
    fn session_conflict_has_its_own_sentence() {
        let r = post_refusal(409, br#"{"error":"session_conflict","reason":"setup"}"#);
        assert_eq!((r.code, r.text.as_str()), ("UPLOAD_CONFLICT_SETUP", "The site could not add this part to its benchmark (this part was run with different settings or hardware than the rest of the benchmark)."));
        let mut codes = std::collections::HashSet::new();
        for reason in ["test", "part_count", "pack", "part", "full", "expired"] {
            let r = post_refusal(409, format!(r#"{{"error":"session_conflict","reason":"{reason}"}}"#).as_bytes());
            assert!(r.text.starts_with("The site could not add this part to its benchmark (") && !r.text.contains("the parts do not match"), "{reason}: {}", r.text);
            assert_eq!(r.code, format!("UPLOAD_CONFLICT_{}", reason.to_ascii_uppercase()), "0.1.5: the reason is a closed code");
            assert!(codes.insert(r.code));
        }
        let odd = post_refusal(409, br#"{"error":"session_conflict","reason":"<script>"}"#);
        assert!(odd.text.ends_with("(the parts do not match).") && !odd.text.contains("script"), "{}", odd.text);
        assert_eq!(odd.code, "UPLOAD_CONFLICT", "an unknown reason is never echoed, not even in the code");
        assert_eq!(post_refusal(409, br#"{"error":"session_conflict"}"#).code, "UPLOAD_CONFLICT");
        assert_eq!(post_refusal(409, br#"{"error":"duplicate"}"#).text, "The site already holds a result with this submission id.");
    }

    /// 0.1.5 fault: a helper-only change to the refusal of a part that cannot join its benchmark
    /// never reached the screen (the launcher keeps only the code). The helper's real stdout for
    /// a three-part upload whose second part the site refuses, one block per reason, is kept in
    /// the launcher's test data; the launcher's test feeds exactly these lines through its reader
    /// and checks the sentence it shows. Set `MBENCH_BLESS=1` to rewrite the file after a
    /// deliberate change (then the launcher's test must still pass).
    #[test]
    fn upload_conflict_transcripts_match_the_launcher_fixture() {
        let fx = upload_fixture();
        let files: Vec<PathBuf> = (0..3).map(|i| tk::put(&fx.runs, &format!("p{i}.lbshare"), share_bytes([60.0 + i as f64, 90.0, 45.0]))).collect();
        let mut want = String::from(UPLOAD_CONFLICT_FIXTURE_HEAD);
        for reason in ["test", "part_count", "pack", "part", "setup", "full", "expired", "something_new"] {
            let body = format!(r#"{{"error":"session_conflict","reason":"{reason}"}}"#);
            let mut fake = Fake::new(vec![session_answer(3), poll_answer("approved"), created_answer(FAKE_ID), (409, body)]);
            let mut store = MemStore::default();
            let o = upload_with(&fx, &files, false, true, &mut fake, &mut store);
            assert_eq!(fake.posts_to(RESULTS_PATH), 2, "{reason}: the helper stops at the refused part");
            let (last, exit) = upload_last_line(&o.res);
            assert_eq!(exit, 3);
            want.push_str(&format!("reason {reason}\n"));
            for l in o.lines.iter().chain(std::iter::once(&last)) {
                want.push_str(l);
                want.push('\n');
            }
            want.push_str("end\n");
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-ui/testdata/helper-upload-conflict.txt");
        if std::env::var_os("MBENCH_BLESS").is_some_and(|v| v == "1") {
            tk::overwrite(&path, &want);
        }
        let have = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        assert_eq!(have, want, "the launcher's copy of the helper's output is out of date (MBENCH_BLESS=1 rewrites it; the launcher test must then pass)");
    }

    const UPLOAD_CONFLICT_FIXTURE_HEAD: &str = "# The online helper's real stdout (mbench-fetch upload) for a three-part upload whose second\n# part the site refuses with 409 session_conflict, one block per reason. Written and checked by\n# mbench-fetch's test upload_conflict_transcripts_match_the_launcher_fixture; read by the\n# launcher's test a_refused_part_shows_its_reason_and_the_partial_state.\n";

    /// 0.1.4: a /4 file with its benchmark session passes the checker; a bad session is not a
    /// result; an older /3 file still passes.
    #[test]
    fn share_v4_session_files_pass_the_checker() {
        let mut d = share_doc([60.0, 90.0, 45.0]);
        d.session = Some(mbench_score::share::ShareSession { id: "0123456789abcdef0123456789abcdef".into(), test: "standard".into(), explosions: true, part: 1, of: 3 });
        assert!(check_payload(mbench_score::share::to_json(&d).into_bytes(), &|_| true).is_ok());
        let mut bad = d.clone();
        bad.session.as_mut().unwrap().part = 4;
        assert_eq!(check_payload(mbench_score::share::to_json(&bad).into_bytes(), &|_| true).err().map(|r| r.code), Some("UPLOAD_NOT_A_RESULT"));
        let mut v3 = d;
        v3.schema = "mbench-share/3".into();
        v3.session = None;
        assert!(check_payload(mbench_score::share::to_json(&v3).into_bytes(), &|_| true).is_ok());
    }

    #[test]
    fn upload_opt_out_refuses_before_reading_or_sending() {
        let fx = upload_fixture();
        let mut fake = Fake::new(vec![]);
        let o = upload_with(&fx, &[fx.runs.join("does-not-exist.lbshare")], true, true, &mut fake, &mut MemStore::default());
        assert_eq!(code_of(&o), "UPLOAD_DISABLED");
        assert!(fake.sent.is_empty() && o.lines.is_empty());
    }

    #[test]
    fn upload_refuses_malformed_session_answers_without_printing_a_code() {
        let fx = upload_fixture();
        let f = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        let mut bad_answers: Vec<(&str, (u32, String), &str)> = Vec::new();
        for code in ["FAKECODE", "fakecod", "fakecode1", "fake-ode", "fakec0de", "fakecode\n"] {
            let mut v: serde_json::Value = serde_json::from_str(&session_answer(1).1).unwrap();
            v["code"] = serde_json::json!(code);
            bad_answers.push(("code", (201, v.to_string()), "UPLOAD_BAD_ANSWER"));
        }
        let mut mutate = |name: &'static str, f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value = serde_json::from_str(&session_answer(1).1).unwrap();
            f(&mut v);
            bad_answers.push((name, (201, v.to_string()), "UPLOAD_BAD_ANSWER"));
        };
        mutate("short ticket", &|v| v["ticket"] = serde_json::json!("abc"));
        mutate("results count", &|v| v["results"] = serde_json::json!(2));
        mutate("old site (no results)", &|v| {
            v.as_object_mut().unwrap().remove("results");
        });
        mutate("extra key", &|v| v["extra"] = serde_json::json!(1));
        mutate("lifetime", &|v| v["expires_in"] = serde_json::json!(86_400));
        bad_answers.push(("trailing", (201, format!("{} x", session_answer(1).1)), "UPLOAD_BAD_ANSWER"));
        bad_answers.push(("redirect", (302, String::new()), "UPLOAD_REDIRECT"));
        bad_answers.push(("rate", (429, String::new()), "UPLOAD_RATE_LIMITED"));
        bad_answers.push(("server", (500, String::new()), "UPLOAD_SESSION_FAILED"));
        for (name, answer, code) in bad_answers {
            let mut fake = Fake::new(vec![answer]);
            let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
            assert_eq!(code_of(&o), code, "{name}");
            assert!(o.lines.is_empty(), "{name}: no code line");
            assert_eq!(fake.sent.len(), 1, "{name}: no poll and no upload");
        }
    }

    #[test]
    fn upload_waits_until_expiry_and_stops_on_expired_or_lost_sessions() {
        let fx = upload_fixture();
        let f = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        // Never approved: bounded polls, then a timeout, and nothing is posted.
        let polls = (600 / POLL_SECS + 1) as usize;
        let mut replies = vec![session_answer(1)];
        replies.extend(std::iter::repeat_with(|| poll_answer("pending")).take(polls));
        let mut fake = Fake::new(replies);
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
        assert_eq!(code_of(&o), "UPLOAD_TIMEOUT");
        assert_eq!(fake.waits as usize, polls);
        assert_eq!(fake.posts_to(RESULTS_PATH), 0);
        assert_eq!(o.lines, vec![format!("CODE {FAKE_CODE} 600")]);
        for (answer, code) in [(poll_answer("expired"), "UPLOAD_EXPIRED"), (poll_answer("used"), "UPLOAD_SESSION_LOST"), ((404, "{}".to_string()), "UPLOAD_SESSION_LOST"), ((301, String::new()), "UPLOAD_REDIRECT"), (poll_answer("weird"), "UPLOAD_BAD_ANSWER")] {
            let mut fake = Fake::new(vec![session_answer(1), answer]);
            let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
            assert_eq!(code_of(&o), code);
            assert_eq!(fake.posts_to(RESULTS_PATH), 0);
        }
    }

    #[test]
    fn upload_post_redirects_refusals_and_bad_links_are_refused_without_retry() {
        let fx = upload_fixture();
        let f = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        let created_with = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value = serde_json::from_str(&created_answer(FAKE_ID).1).unwrap();
            f(&mut v);
            (201, v.to_string())
        };
        let cases: Vec<(&str, (u32, String), &str)> = vec![
            ("redirect 302", (302, String::new()), "UPLOAD_REDIRECT"),
            ("redirect 307", (307, String::new()), "UPLOAD_REDIRECT"),
            ("payload not listed", (403, r#"{"error":"payload_not_listed"}"#.to_string()), "UPLOAD_REJECTED"),
            ("session used", (403, r#"{"error":"session_used"}"#.to_string()), "UPLOAD_REJECTED"),
            ("expired", (403, r#"{"error":"expired"}"#.to_string()), "UPLOAD_EXPIRED"),
            ("submission duplicate", (409, r#"{"error":"duplicate"}"#.to_string()), "UPLOAD_REJECTED"),
            ("session conflict", (409, r#"{"error":"session_conflict","reason":"part_count"}"#.to_string()), "UPLOAD_CONFLICT_PART_COUNT"),
            ("invalid", (422, r#"{"error":"invalid","codes":["X"]}"#.to_string()), "UPLOAD_REJECTED"),
            ("rate", (429, String::new()), "UPLOAD_RATE_LIMITED"),
            ("server", (500, "<html>".to_string()), "UPLOAD_REJECTED"),
            ("absolute link", created_with(&|v| v["url"] = serde_json::json!(format!("https://evil.example/r/{FAKE_ID}"))), "UPLOAD_BAD_ANSWER"),
            ("other id", created_with(&|v| v["url"] = serde_json::json!(format!("/r/{FAKE_ID2}"))), "UPLOAD_BAD_ANSWER"),
            ("bad id", created_with(&|v| v["upload_id"] = serde_json::json!("../../x")), "UPLOAD_BAD_ANSWER"),
            ("bad token", created_with(&|v| v["delete_token"] = serde_json::json!("short")), "UPLOAD_BAD_ANSWER"),
            ("no token", created_with(&|v| {
                v.as_object_mut().unwrap().remove("delete_token");
            }), "UPLOAD_BAD_ANSWER"),
            ("existing without flag", (200, serde_json::json!({ "upload_id": FAKE_ID, "url": format!("/r/{FAKE_ID}") }).to_string()), "UPLOAD_BAD_ANSWER"),
            ("existing bad link", (200, serde_json::json!({ "duplicate": true, "upload_id": FAKE_ID, "url": "/r/x" }).to_string()), "UPLOAD_BAD_ANSWER"),
        ];
        for (name, answer, code) in cases {
            let mut fake = Fake::new(vec![session_answer(1), poll_answer("approved"), answer]);
            let mut store = MemStore::default();
            let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut store);
            assert_eq!(code_of(&o), code, "{name}");
            assert_eq!(fake.posts_to(RESULTS_PATH), 1, "{name}: a POST is never retried");
            assert!(store.saved.is_empty(), "{name}: nothing saved from a refused answer");
            assert!(!o.lines.iter().any(|l| l.starts_with("RESULT")), "{name}");
        }
        // A network failure on the POST is not retried either.
        let mut fake = Fake::new(vec![session_answer(1), poll_answer("approved")]);
        fake.replies.push_back(Err(Refusal { code: "FETCH_HTTP_FAILED", text: "offline".into() }));
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
        assert_eq!(code_of(&o), "UPLOAD_NETWORK");
        assert_eq!(fake.posts_to(RESULTS_PATH), 1);
        // A token that cannot be saved: the link is still printed, then the refusal.
        let mut fake = Fake::new(vec![session_answer(1), poll_answer("approved"), created_answer(FAKE_ID)]);
        let mut store = MemStore { fail_save: true, ..Default::default() };
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut store);
        assert_eq!(code_of(&o), "UPLOAD_TOKEN_NOT_SAVED");
        assert_eq!(o.lines.last().unwrap(), &format!("RESULT 1 new https://medusabench.com/r/{FAKE_ID}"));
    }

    #[test]
    fn delete_tokens_go_to_a_protected_folder_in_the_store() {
        let fx = upload_fixture();
        let la = fx.env.local_appdata.clone().unwrap();
        let mut store = FileTokenStore { local_appdata: Some(la.clone()) };
        store.prepare().unwrap();
        let dir = la.join("mbench").join(UPLOAD_TOKENS_DIR);
        assert!(mbench_vicehook::record::protected_dir_ok(&dir), "the token folder must be protected");
        let token = Secret::from_string(FAKE_DELETE.to_string());
        let link = result_link(FAKE_ID);
        store.save(FAKE_ID, &token, &link, &"ab".repeat(32)).unwrap();
        let saved = fsread::read_capped(&dir.join(format!("{FAKE_ID}.json")), 4096).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(v["schema"], UPLOAD_TOKEN_SCHEMA);
        assert_eq!(v["delete_token"], FAKE_DELETE);
        assert_eq!(v["url"], link.as_str());
        // Never replaced; a bad id is refused; a non-protected folder is refused.
        assert_eq!(store.save(FAKE_ID, &token, &link, "x").unwrap_err().code, "UPLOAD_TOKEN_NOT_SAVED");
        assert_eq!(store.save("../x", &token, &link, "x").unwrap_err().code, "UPLOAD_TOKEN_NOT_SAVED");
        assert_eq!(format!("{token:?}"), "<secret>");
        let t2 = tk::temp();
        let la2 = tk::mkdir(t2.path(), "la");
        tk::mkdir(&la2, "mbench\\upload-tokens");
        assert_eq!(FileTokenStore { local_appdata: Some(la2) }.prepare().unwrap_err().code, "UPLOAD_TOKEN_FOLDER");
        assert_eq!(FileTokenStore { local_appdata: None }.prepare().unwrap_err().code, "UPLOAD_TOKEN_FOLDER");
    }

    // ---- 0.1.6: delete (transport seam and the real key folder; never the real site)

    /// A fake answer (status, body) or a transport refusal code.
    type Reply = Result<(u32, String), &'static str>;
    /// A change made to a saved key file.
    type Tamper = Box<dyn Fn(&mut serde_json::Value)>;

    /// method, path, bearer, whether a ticket or body was sent
    struct DelFake {
        replies: std::collections::VecDeque<Result<ApiResponse, Refusal>>,
        sent: Vec<(Method, String, Option<String>, bool)>,
    }

    impl DelFake {
        fn new(replies: Vec<Reply>) -> Self {
            let replies = replies.into_iter().map(|r| r.map(|(status, b)| ApiResponse { status, body: b.into_bytes() }).map_err(|code| Refusal { code, text: "test".into() })).collect();
            DelFake { replies, sent: Vec::new() }
        }
    }

    impl Transport for DelFake {
        fn send(&mut self, req: &ApiRequest) -> Result<ApiResponse, Refusal> {
            assert!(req.path.starts_with("/api/v1/results/"), "fixed API paths only: {}", req.path);
            self.sent.push((req.method, req.path.clone(), req.bearer.map(|t| t.as_str().to_string()), req.ticket.is_some() || req.body.is_some()));
            self.replies.pop_front().unwrap_or_else(|| panic!("unexpected request {}", req.path))
        }
        fn wait(&mut self, _secs: u64) {
            panic!("delete never waits");
        }
    }

    /// The real key folder in a temp profile, with a saved key for each id.
    fn key_store_with(ids: &[&str]) -> (tk::TempDir, FileTokenStore, PathBuf) {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        tk::mkdir(&la, "mbench");
        let mut store = FileTokenStore { local_appdata: Some(la.clone()) };
        store.prepare().unwrap();
        for id in ids {
            store.save(id, &Secret::from_string(FAKE_DELETE.to_string()), &result_link(id), &"ab".repeat(32)).unwrap();
        }
        (t, store, la.join("mbench").join(UPLOAD_TOKENS_DIR))
    }

    /// The `i`-th of many distinct valid result ids.
    fn many_id(i: usize) -> String {
        const B32: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
        format!("{}{}{}", "q".repeat(24), B32[i / 32] as char, B32[i % 32] as char)
    }

    fn deleted_answer(ids: &[&str]) -> Reply {
        Ok((200, serde_json::json!({ "deleted": true, "upload_ids": ids, "session_deleted": true }).to_string()))
    }

    fn delete_with(ids: &[&str], fake: &mut DelFake, keys: &mut dyn KeyStore) -> (Result<usize, Refusal>, Vec<String>) {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        let mut lines: Vec<String> = Vec::new();
        let res = run_delete(&ids, fake, keys, &mut |l: &str| lines.push(l.to_string()));
        let mut all = lines.clone();
        if let Err(r) = &res {
            all.push(format!("REFUSED {}: {}", r.code, r.text));
        }
        for l in &all {
            assert!(!l.contains(FAKE_DELETE), "the delete key reached an output line: {l}");
        }
        (res, lines)
    }

    #[test]
    fn delete_cli_takes_one_to_six_result_ids_and_nothing_else() {
        match parse_cli(&sargs(&["delete", "--id", FAKE_ID, &format!("--id={FAKE_ID2}")])).unwrap() {
            Parsed::Delete { ids } => assert_eq!(ids, vec![FAKE_ID.to_string(), FAKE_ID2.to_string()]),
            _ => panic!("expected delete"),
        }
        let ids = |n: usize| std::iter::once("delete".to_string()).chain((0..n).flat_map(|i| ["--id".to_string(), many_id(i)])).collect::<Vec<String>>();
        assert!(matches!(parse_cli(&ids(DELETE_MAX_IDS)).unwrap(), Parsed::Delete { ids } if ids.len() == 6));
        assert_eq!(parse_cli(&ids(DELETE_MAX_IDS + 1)).err().unwrap().code, "FETCH_USAGE");
        for bad in [
            vec!["delete"],
            vec!["delete", "--id"],
            vec!["delete", "--id", ""],
            vec!["delete", "--id", "short"],
            vec!["delete", "--id", "FAKEUPLOADIDFAKEUPLOADID22"],
            vec!["delete", "--id", "../../../../../../../x.json"],
            vec!["delete", "--id", FAKE_ID, "--id", FAKE_ID],
            vec!["delete", "--id", FAKE_ID, "--token", FAKE_DELETE],
            vec!["delete", "--url", "https://example.invalid/"],
            vec!["delete", FAKE_ID],
        ] {
            assert_eq!(parse_cli(&sargs(&bad)).err().unwrap().code, "FETCH_USAGE", "{bad:?}");
        }
        assert!(HELP.contains("delete --id") && HELP.contains("Cannot be undone"));
    }

    #[test]
    fn delete_sends_the_saved_key_once_and_removes_every_key_the_site_reports() {
        let (_t, mut store, dir) = key_store_with(&[FAKE_ID, FAKE_ID2]);
        // The site removes both parts of the upload on the first request; the second id is not sent.
        let mut fake = DelFake::new(vec![deleted_answer(&[FAKE_ID, FAKE_ID2])]);
        let (res, lines) = delete_with(&[FAKE_ID, FAKE_ID2], &mut fake, &mut store);
        assert_eq!(res.unwrap(), 2);
        assert_eq!(lines, vec![format!("DELETED {FAKE_ID}"), format!("DELETED {FAKE_ID2}")]);
        assert_eq!(fake.sent.len(), 1, "never sent twice: {:?}", fake.sent.iter().map(|s| &s.1).collect::<Vec<_>>());
        let (method, path, bearer, extra) = &fake.sent[0];
        assert_eq!((*method, path.as_str(), bearer.as_deref(), *extra), (Method::Delete, format!("/api/v1/results/{FAKE_ID}").as_str(), Some(FAKE_DELETE), false));
        for id in [FAKE_ID, FAKE_ID2] {
            assert!(!dir.join(format!("{id}.json")).exists(), "the key of a removed result is removed");
        }
        // The exit contract: lines, then DONE (exit 0).
        let (_t2, mut store2, _) = key_store_with(&[FAKE_ID]);
        assert_eq!(delete_and_report(&[FAKE_ID.to_string()], &mut DelFake::new(vec![deleted_answer(&[FAKE_ID])]), &mut store2), 0);
    }

    #[test]
    fn delete_404_is_gone_and_keeps_the_key_and_a_redirect_is_never_followed() {
        let (_t, mut store, dir) = key_store_with(&[FAKE_ID, FAKE_ID2]);
        let mut fake = DelFake::new(vec![Ok((404, r#"{"error":"not_found_or_bad_token"}"#.into())), deleted_answer(&[FAKE_ID2])]);
        let (res, lines) = delete_with(&[FAKE_ID, FAKE_ID2], &mut fake, &mut store);
        assert_eq!(res.unwrap(), 2);
        assert_eq!(lines, vec![format!("GONE {FAKE_ID}"), format!("DELETED {FAKE_ID2}")]);
        assert!(dir.join(format!("{FAKE_ID}.json")).exists(), "a 404 is not a confirmed delete: the key stays");
        assert!(!dir.join(format!("{FAKE_ID2}.json")).exists());
        // Any other 404 body is not trusted as "gone".
        let (_t2, mut store2, _) = key_store_with(&[FAKE_ID]);
        let (res, lines) = delete_with(&[FAKE_ID], &mut DelFake::new(vec![Ok((404, "<html>not here</html>".into()))]), &mut store2);
        assert_eq!((res.unwrap_err().code, lines.len()), ("DELETE_BAD_ANSWER", 0));
        // A redirect: refused, not followed, no second request, the key stays.
        let (_t3, mut store3, dir3) = key_store_with(&[FAKE_ID, FAKE_ID2]);
        let mut fake = DelFake::new(vec![Ok((302, String::new()))]);
        let (res, lines) = delete_with(&[FAKE_ID, FAKE_ID2], &mut fake, &mut store3);
        assert_eq!((res.unwrap_err().code, lines.len(), fake.sent.len()), ("DELETE_REDIRECT", 0, 1));
        assert!(dir3.join(format!("{FAKE_ID}.json")).exists());
        assert_eq!(delete_and_report(&[FAKE_ID.to_string()], &mut DelFake::new(vec![Ok((302, String::new()))]), &mut store3), 3);
    }

    #[test]
    fn delete_refuses_garbled_oversized_and_unexpected_answers_and_never_retries() {
        let ok_body = |v: serde_json::Value| Ok((200, v.to_string()));
        let cases: Vec<(&str, Reply, &str)> = vec![
            ("oversized", Err("FETCH_TOO_LARGE"), "DELETE_BAD_ANSWER"),
            ("network", Err("FETCH_HTTP_FAILED"), "DELETE_NETWORK"),
            ("not json", Ok((200, "deleted".into())), "DELETE_BAD_ANSWER"),
            ("trailing", Ok((200, format!(r#"{{"deleted":true,"upload_ids":["{FAKE_ID}"],"session_deleted":true}} x"#))), "DELETE_BAD_ANSWER"),
            ("extra key", ok_body(serde_json::json!({ "deleted": true, "upload_ids": [FAKE_ID], "session_deleted": true, "x": 1 })), "DELETE_BAD_ANSWER"),
            ("not deleted", ok_body(serde_json::json!({ "deleted": false, "upload_ids": [FAKE_ID], "session_deleted": true })), "DELETE_BAD_ANSWER"),
            ("other id only", ok_body(serde_json::json!({ "deleted": true, "upload_ids": [FAKE_ID2], "session_deleted": false })), "DELETE_BAD_ANSWER"),
            ("bad id", ok_body(serde_json::json!({ "deleted": true, "upload_ids": [FAKE_ID, "../../x"], "session_deleted": false })), "DELETE_BAD_ANSWER"),
            ("duplicate id", ok_body(serde_json::json!({ "deleted": true, "upload_ids": [FAKE_ID, FAKE_ID], "session_deleted": false })), "DELETE_BAD_ANSWER"),
            ("too many", ok_body(serde_json::json!({ "deleted": true, "upload_ids": std::iter::once(FAKE_ID.to_string()).chain((0..48).map(many_id)).collect::<Vec<_>>(), "session_deleted": false })), "DELETE_BAD_ANSWER"),
            ("rate limited", Ok((429, String::new())), "DELETE_RATE_LIMITED"),
            ("server error", Ok((500, String::new())), "DELETE_FAILED"),
            ("no token", Ok((401, r#"{"error":"token_required"}"#.into())), "DELETE_FAILED"),
        ];
        for (what, reply, code) in cases {
            let (_t, mut store, dir) = key_store_with(&[FAKE_ID]);
            let mut fake = DelFake::new(vec![reply]);
            let (res, lines) = delete_with(&[FAKE_ID], &mut fake, &mut store);
            assert_eq!(res.unwrap_err().code, code, "{what}");
            assert!(lines.is_empty(), "{what}: {lines:?}");
            assert_eq!(fake.sent.len(), 1, "{what}: never retried");
            assert!(dir.join(format!("{FAKE_ID}.json")).exists(), "{what}: the key stays");
        }
    }

    #[test]
    fn delete_needs_a_saved_key_in_the_protected_folder() {
        // No profile, no store, no folder, no file: missing; nothing is sent.
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        for store in [FileTokenStore { local_appdata: None }, FileTokenStore { local_appdata: Some(la.clone()) }] {
            let mut store = store;
            let mut fake = DelFake::new(vec![]);
            assert_eq!(delete_with(&[FAKE_ID], &mut fake, &mut store).0.unwrap_err().code, "DELETE_KEY_MISSING");
        }
        let (_t, mut store, dir) = key_store_with(&[FAKE_ID]);
        let mut fake = DelFake::new(vec![]);
        assert_eq!(delete_with(&[FAKE_ID2], &mut fake, &mut store).0.unwrap_err().code, "DELETE_KEY_MISSING");
        // A key file that is not what the helper wrote: refused, never sent.
        let file = dir.join(format!("{FAKE_ID}.json"));
        let good = std::fs::read(&file).unwrap();
        let tamper = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
            f(&mut v);
            tk::overwrite(&file, serde_json::to_vec(&v).unwrap());
        };
        let bad: Vec<Tamper> = vec![
            Box::new(|v| v["schema"] = serde_json::json!("other/1")),
            Box::new(|v| v["upload_id"] = serde_json::json!(FAKE_ID2)),
            Box::new(|v| v["url"] = serde_json::json!("https://example.invalid/r/x")),
            Box::new(|v| v["delete_token"] = serde_json::json!("short")),
            Box::new(|v| v["extra"] = serde_json::json!(1)),
            Box::new(|v| {
                v.as_object_mut().unwrap().remove("payload_sha256");
            }),
        ];
        for f in &bad {
            tamper(f.as_ref());
            let mut fake = DelFake::new(vec![]);
            assert_eq!(delete_with(&[FAKE_ID], &mut fake, &mut store).0.unwrap_err().code, "DELETE_KEY_INVALID");
        }
        tk::overwrite(&file, vec![b' '; (TOKEN_FILE_MAX + 1) as usize]);
        assert_eq!(delete_with(&[FAKE_ID], &mut DelFake::new(vec![]), &mut store).0.unwrap_err().code, "DELETE_KEY_INVALID");
        // A key folder that is not protected (made by hand): refused, nothing read or sent.
        let t2 = tk::temp();
        let la2 = tk::mkdir(t2.path(), "la");
        let weak = tk::mkdir(&la2, "mbench\\upload-tokens");
        tk::put(&weak, &format!("{FAKE_ID}.json"), &good);
        let mut weak_store = FileTokenStore { local_appdata: Some(la2) };
        assert_eq!(delete_with(&[FAKE_ID], &mut DelFake::new(vec![]), &mut weak_store).0.unwrap_err().code, "DELETE_KEY_FOLDER");
        assert!(weak.join(format!("{FAKE_ID}.json")).exists());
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

    // ------------------------------------------------ L4/L5: polling back-off, launcher watch

    #[test]
    fn upload_poll_backs_off_after_a_429_and_never_counts_it_as_a_failure() {
        let fx = upload_fixture();
        let f = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        let rate = || (429, r#"{"error":"rate_limited"}"#.to_string());
        // Five 429 in a row (the 0.1.0 helper gave up after three): it waits longer and goes on.
        let mut replies = vec![session_answer(1)];
        replies.extend(std::iter::repeat_with(rate).take(5));
        replies.extend([poll_answer("pending"), poll_answer("approved"), created_answer(FAKE_ID)]);
        let mut fake = Fake::new(replies);
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
        assert_eq!(o.res.as_ref().ok(), Some(&1), "{:?}", o.res.as_ref().err());
        let l = POLL_LIMITED_SECS;
        assert_eq!(fake.wait_secs, vec![POLL_SECS, l, l, l, l, l, POLL_SECS]);
        // Always limited: polling still stops at the code's lifetime, and nothing is sent.
        let mut replies = vec![session_answer(1)];
        replies.extend(std::iter::repeat_with(rate).take(200));
        let mut fake = Fake::new(replies);
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
        assert_eq!(code_of(&o), "UPLOAD_TIMEOUT");
        assert!(fake.wait_secs.iter().sum::<u64>() <= 600 + POLL_SECS + POLL_LIMITED_SECS);
        assert!(fake.wait_secs.len() < 40, "polls while limited must be spaced out");
        assert_eq!(fake.posts_to(RESULTS_PATH), 0);
        // Server errors still count: three in a row end the wait.
        let mut replies = vec![session_answer(1)];
        replies.extend(std::iter::repeat_with(|| (503, String::new())).take(3));
        let mut fake = Fake::new(replies);
        let o = upload_with(&fx, std::slice::from_ref(&f), false, true, &mut fake, &mut MemStore::default());
        assert_eq!(code_of(&o), "UPLOAD_NETWORK");
    }

    #[test]
    fn upload_sends_nothing_when_the_approval_is_not_accepted() {
        let fx = upload_fixture();
        let f = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        let mut fake = Fake::new(vec![session_answer(1), poll_answer("pending"), poll_answer("approved"), created_answer(FAKE_ID)]);
        let mut store = MemStore::default();
        let mut lines: Vec<String> = Vec::new();
        let mut asked = 0;
        let files = vec![f.to_string_lossy().into_owned()];
        let res = run_upload(&files, &fx.env, &mut |_| true, false, &|_: &[u8]| true, &mut fake, &mut store, &mut |l: &str| lines.push(l.to_string()), &mut || {
            asked += 1;
            false
        });
        assert_eq!(res.unwrap_err().code, "UPLOAD_SESSION_LOST");
        assert_eq!(asked, 1, "asked once, when the approval arrives");
        assert_eq!(lines, vec![format!("CODE {FAKE_CODE} 600")]);
        assert_eq!(fake.posts_to(RESULTS_PATH), 0);
        assert!(store.saved.is_empty());
        // The guard's phase: accepted once, and never after the launcher left.
        let phase = std::sync::atomic::AtomicU8::new(PHASE_WAITING);
        assert!(accept_approval(&phase));
        assert!(!accept_approval(&phase));
        let gone = std::sync::atomic::AtomicU8::new(PHASE_LAUNCHER_GONE);
        assert!(!accept_approval(&gone));
    }

    #[test]
    fn upload_saves_each_delete_token_before_printing_its_result_line() {
        use std::cell::RefCell;
        use std::rc::Rc;
        struct LogStore(Rc<RefCell<Vec<String>>>);
        impl TokenStore for LogStore {
            fn prepare(&mut self) -> Result<(), Refusal> {
                Ok(())
            }
            fn save(&mut self, upload_id: &str, _t: &Secret, _u: &str, _s: &str) -> Result<(), Refusal> {
                self.0.borrow_mut().push(format!("saved {upload_id}"));
                Ok(())
            }
        }
        let fx = upload_fixture();
        let fa = tk::put(&fx.runs, "a.lbshare", share_bytes([60.0, 90.0, 45.0]));
        let fb = tk::put(&fx.runs, "b.lbshare", share_bytes([61.0, 91.0, 46.0]));
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut store = LogStore(Rc::clone(&log));
        let mut fake = Fake::new(vec![session_answer(2), poll_answer("approved"), created_answer(FAKE_ID), created_answer(FAKE_ID2)]);
        let files = vec![fa.to_string_lossy().into_owned(), fb.to_string_lossy().into_owned()];
        let res = run_upload(&files, &fx.env, &mut |_| true, false, &|_: &[u8]| true, &mut fake, &mut store, &mut |l: &str| log.borrow_mut().push(l.to_string()), &mut || true);
        assert_eq!(res.unwrap(), 2);
        let want = vec![
            format!("CODE {FAKE_CODE} 600"),
            "APPROVED".to_string(),
            format!("saved {FAKE_ID}"),
            format!("RESULT 1 new https://medusabench.com/r/{FAKE_ID}"),
            format!("saved {FAKE_ID2}"),
            format!("RESULT 2 new https://medusabench.com/r/{FAKE_ID2}"),
        ];
        assert_eq!(*log.borrow(), want);
    }

    #[test]
    fn upload_hard_deadline_covers_the_longest_legitimate_upload() {
        // One request at worst: 15 s resolve + 15 s connect + 15 s send + 30 s first answer + up to
        // three 30 s reads. The session request, then at most the code's lifetime (900 s) until the
        // approval, then up to UPLOAD_MAX_FILES (6) sends, each started on time: 2055 s.
        let request = 15 + 15 + 15 + 30 + 3 * 30;
        let worst = request + 900 + UPLOAD_MAX_FILES as u64 * request;
        assert!(UPLOAD_HARD_DEADLINE.as_secs() >= worst, "the deadline could end a legitimate upload ({worst} s)");
        assert!(UPLOAD_HARD_DEADLINE.as_secs() <= 60 * 60, "an orphaned helper must not linger");
        // I-2: the grace covers one whole send and its token write, and the total stays bounded.
        assert!(UPLOAD_CRITICAL_GRACE.as_secs() >= request + 10, "the grace could cut a send under way");
        assert!((UPLOAD_HARD_DEADLINE + UPLOAD_CRITICAL_GRACE).as_secs() <= 40 * 60, "an orphaned helper must not linger");
        assert!(![0, 3].contains(&EXIT_LAUNCHER_GONE) && ![0, 3].contains(&EXIT_DEADLINE) && EXIT_LAUNCHER_GONE != EXIT_DEADLINE);
    }

    // A real process tree: this test binary runs again as a stand-in launcher, which starts it once
    // more as the upload helper (the real guard, stdout writer, run_upload and token store, with the
    // fake site inside the helper), then dies at a chosen point. No network is used.

    const CHILD_TEST: &str = "tests::upload_child_role";
    const ROLE_VAR: &str = "MBENCH_FETCH_TEST_ROLE";
    const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

    fn role_var(k: &str) -> String {
        std::env::var(k).unwrap_or_else(|_| panic!("{k} not set"))
    }

    fn wait_for_file(p: &Path, limit: std::time::Duration) -> bool {
        let t = std::time::Instant::now();
        while !p.exists() {
            if t.elapsed() > limit {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }

    /// The fake site of [`Fake`] with real, short waits and per-request delays; every request
    /// is logged (one file each in `log`) before it is answered.
    struct TimedFake {
        inner: Fake,
        session_delay: std::time::Duration,
        post_delay: std::time::Duration,
        log: PathBuf,
    }

    impl Transport for TimedFake {
        fn send(&mut self, req: &ApiRequest) -> Result<ApiResponse, Refusal> {
            tk::put(&self.log, &format!("req-{:03}.txt", self.inner.sent.len()), format!("{:?} {}", req.method, req.path));
            let d = if req.path == SESSIONS_PATH { self.session_delay } else if req.path == RESULTS_PATH { self.post_delay } else { std::time::Duration::ZERO };
            std::thread::sleep(d);
            self.inner.send(req)
        }
        fn wait(&mut self, _secs: u64) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    fn role_helper() -> ! {
        let work = PathBuf::from(role_var("MBENCH_FETCH_TEST_WORK"));
        let n: Vec<u64> = role_var("MBENCH_FETCH_TEST_SCRIPT").split(',').map(|s| s.parse().unwrap()).collect();
        let (session_ms, pending, post_ms, deadline_ms) = (n[0], n[1] as usize, n[2], n[3]);
        let grace = n.get(4).map_or(UPLOAD_CRITICAL_GRACE, |&ms| std::time::Duration::from_millis(ms));
        // As main(): the guard first, watching stdin only when it is a pipe.
        let phase = start_upload_guard(std::time::Duration::from_millis(deadline_ms), grace, stdin_is_pipe()).unwrap();
        tk::put(&work, "helper-started", b"1");
        let files: Vec<String> = role_var("MBENCH_FETCH_TEST_FILES").split('|').map(str::to_string).collect();
        let la = PathBuf::from(role_var("MBENCH_FETCH_TEST_LA"));
        let mut replies = vec![session_answer(files.len())];
        replies.extend(std::iter::repeat_with(|| poll_answer("pending")).take(pending));
        replies.extend([poll_answer("approved"), created_answer(FAKE_ID), created_answer(FAKE_ID2)]);
        let mut site = TimedFake { inner: Fake::new(replies), session_delay: std::time::Duration::from_millis(session_ms), post_delay: std::time::Duration::from_millis(post_ms), log: work.join("requests") };
        let mut store = FileTokenStore { local_appdata: Some(la.clone()) };
        let code = upload_and_report(&files, &env_with(&la), &mut |_| true, false, &|_: &[u8]| true, &mut site, &mut store, &phase);
        std::process::exit(code as i32);
    }

    fn die_now() -> ! {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // SAFETY: ends this process, as a crash or Task Manager would.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), 9) };
        std::process::abort();
    }

    /// The stand-in launcher: starts the helper as the launcher does (stdin a pipe held open,
    /// stdout piped, stderr discarded, a small environment, no window, a job without
    /// kill-on-close), or with the 0.1.0 settings (`MBENCH_FETCH_TEST_OLD_SPAWN`: stdin NUL,
    /// kill-on-close job), then dies at `MBENCH_FETCH_TEST_DIE`.
    fn role_launcher() -> ! {
        use std::io::BufRead;
        use std::os::windows::io::AsRawHandle;
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        let work = PathBuf::from(role_var("MBENCH_FETCH_TEST_WORK"));
        let die = role_var("MBENCH_FETCH_TEST_DIE");
        let old = std::env::var_os("MBENCH_FETCH_TEST_OLD_SPAWN").is_some();
        let mut cmd = tk::self_test_command(CHILD_TEST);
        cmd.env_clear().stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW_FLAG);
        cmd.stdin(if old { Stdio::null() } else { Stdio::piped() });
        for (k, v) in std::env::vars_os() {
            let ks = k.to_string_lossy().to_ascii_uppercase();
            if ["SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP"].contains(&ks.as_str()) || (ks.starts_with("MBENCH_FETCH_TEST_") && ks != ROLE_VAR) {
                cmd.env(k, v);
            }
        }
        cmd.env(ROLE_VAR, "helper");
        let mut child = cmd.spawn().unwrap();
        let job = mbench_sweep::spawn::HelperJob::new(old).unwrap();
        assert!(job.assign(windows::Win32::Foundation::HANDLE(child.as_raw_handle())));
        let _held_stdin = child.stdin.take();
        tk::put(&work, "helper.pid", child.id().to_string());
        assert!(wait_for_file(&work.join("opened"), std::time::Duration::from_secs(30)));
        if die == "before_code" {
            assert!(wait_for_file(&work.join("helper-started"), std::time::Duration::from_secs(30)));
            die_now();
        }
        let want = match die.as_str() {
            "after_code" => Some("CODE "),
            "after_approved" => Some("APPROVED"),
            "between_posts" => Some("RESULT 1 "),
            _ => None,
        };
        let mut lines = Vec::new();
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let Ok(l) = line else { break };
            if want.is_some_and(|w| l.starts_with(w)) {
                die_now();
            }
            lines.push(l);
        }
        let code = child.wait().unwrap().code().unwrap_or(-1);
        tk::put(&work, "lines.txt", lines.join("\n"));
        tk::put(&work, "helper.exit", code.to_string());
        std::process::exit(0);
    }

    /// Entry point of the child roles; a no-op in a normal test run.
    #[test]
    fn upload_child_role() {
        match std::env::var(ROLE_VAR).as_deref() {
            Ok("launcher") => role_launcher(),
            Ok("helper") => role_helper(),
            _ => {}
        }
    }

    struct Chain {
        /// The helper's exit code.
        exit: u32,
        /// How long the helper lived on after the launcher died.
        after_launcher: std::time::Duration,
        /// Upload ids with a saved delete token.
        tokens: Vec<String>,
        requests: String,
        work: PathBuf,
        /// Keeps the temporary folders until the caller is done.
        _fx: UploadFixture,
    }

    /// Run one launcher/helper chain: `files` result files, the launcher dying at `die`,
    /// the site script `session_ms,pending_polls,post_ms,deadline_ms[,grace_ms]`.
    fn run_chain(die: &str, old_spawn: bool, files: usize, script: &str) -> Chain {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        let fx = upload_fixture();
        let la = fx.env.local_appdata.clone().unwrap();
        let paths: Vec<String> = (0..files).map(|i| tk::put(&fx.runs, &format!("r{i}.lbshare"), share_bytes([60.0 + i as f64, 90.0, 45.0])).to_string_lossy().into_owned()).collect();
        let work = tk::mkdir(fx._t.path(), "work");
        let mut cmd = tk::self_test_command(CHILD_TEST);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW_FLAG);
        cmd.env(ROLE_VAR, "launcher").env("MBENCH_FETCH_TEST_DIE", die).env("MBENCH_FETCH_TEST_WORK", &work).env("MBENCH_FETCH_TEST_LA", &la).env("MBENCH_FETCH_TEST_FILES", paths.join("|")).env("MBENCH_FETCH_TEST_SCRIPT", script);
        if old_spawn {
            cmd.env("MBENCH_FETCH_TEST_OLD_SPAWN", "1");
        } else {
            cmd.env_remove("MBENCH_FETCH_TEST_OLD_SPAWN");
        }
        let mut launcher = cmd.spawn().unwrap();
        assert!(wait_for_file(&work.join("helper.pid"), std::time::Duration::from_secs(60)), "{die}: the launcher did not start the helper");
        let t = std::time::Instant::now();
        let pid: u32 = loop {
            // The file may exist a moment before its content is written.
            if let Some(p) = std::fs::read_to_string(work.join("helper.pid")).ok().and_then(|s| s.trim().parse().ok()) {
                break p;
            }
            assert!(t.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        // SAFETY: a query/wait handle on the helper, closed below.
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.unwrap();
        tk::put(&work, "opened", b"1");
        let t = std::time::Instant::now();
        loop {
            if launcher.try_wait().unwrap().is_some() {
                break;
            }
            assert!(t.elapsed() < std::time::Duration::from_secs(90), "{die}: the launcher never ended");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let launcher_gone = std::time::Instant::now();
        // SAFETY: valid handle; bounded wait.
        let waited = unsafe { WaitForSingleObject(h, 90_000) };
        let after_launcher = launcher_gone.elapsed();
        let mut exit = 0u32;
        // SAFETY: valid handle, out-pointer to a local.
        unsafe { GetExitCodeProcess(h, &mut exit) }.unwrap();
        // SAFETY: the handle opened above.
        let _ = unsafe { CloseHandle(h) };
        assert_eq!(waited, WAIT_OBJECT_0, "{die}: the helper was still running 90 s after the launcher");
        let dir = la.join("mbench").join(UPLOAD_TOKENS_DIR);
        let mut tokens: Vec<String> = std::fs::read_dir(&dir).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().trim_end_matches(".json").to_string()).collect()).unwrap_or_default();
        tokens.sort();
        for id in &tokens {
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.json"))).unwrap()).unwrap();
            assert_eq!(v["delete_token"], FAKE_DELETE, "{die}: a whole token file");
        }
        let mut logged: Vec<PathBuf> = std::fs::read_dir(work.join("requests")).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
        logged.sort();
        let requests = logged.iter().map(|p| std::fs::read_to_string(p).unwrap_or_default() + "\n").collect::<String>();
        Chain { exit, after_launcher, tokens, requests, work, _fx: fx }
    }

    #[test]
    fn upload_helper_outlives_a_dead_launcher_only_after_approval() {
        let both = {
            let mut v = vec![FAKE_ID.to_string(), FAKE_ID2.to_string()];
            v.sort();
            v
        };
        let quick = std::time::Duration::from_secs(5);
        let posted = |c: &Chain| c.requests.lines().filter(|l| *l == format!("Post {RESULTS_PATH}")).count();

        // Launcher dies before CODE (the helper is still creating the session, 8 s): gone at once, nothing sent.
        let c = run_chain("before_code", false, 1, "8000,5,0,120000");
        assert_eq!(c.exit, EXIT_LAUNCHER_GONE as u32, "before CODE");
        assert!(c.after_launcher < quick, "before CODE: the helper lingered {:?}", c.after_launcher);
        assert!(c.tokens.is_empty() && posted(&c) == 0, "before CODE: {:?} / {}", c.tokens, c.requests);

        // Launcher dies after CODE (approval would come 10 s later): gone at once, nothing sent.
        let c = run_chain("after_code", false, 1, "0,100,0,120000");
        assert_eq!(c.exit, EXIT_LAUNCHER_GONE as u32, "after CODE");
        assert!(c.after_launcher < quick, "after CODE: the helper lingered {:?}", c.after_launcher);
        assert!(c.tokens.is_empty() && posted(&c) == 0, "after CODE: {:?} / {}", c.tokens, c.requests);

        // Launcher dies right after APPROVED (each send takes 1.5 s): both sends happen, both tokens are saved.
        let c = run_chain("after_approved", false, 2, "0,2,1500,120000");
        assert_eq!(c.exit, 0, "after APPROVED: a broken stdout must not stop the helper");
        assert_eq!(c.tokens, both, "after APPROVED");
        assert_eq!(posted(&c), 2);

        // Launcher dies between the two sends: the second still happens and both tokens are saved.
        let c = run_chain("between_posts", false, 2, "0,2,1500,120000");
        assert_eq!(c.exit, 0, "between sends");
        assert_eq!(c.tokens, both, "between sends");
        assert_eq!(posted(&c), 2);

        // A send that never answers: the hard deadline (4 s here) waits only its grace (2 s here)
        // for the send under way, then still ends the orphaned helper.
        let c = run_chain("after_approved", false, 1, "0,1,600000,4000,2000");
        assert_eq!(c.exit, EXIT_DEADLINE as u32, "deadline");
        assert!(c.after_launcher < std::time::Duration::from_secs(10), "deadline: the helper lingered {:?}", c.after_launcher);
        assert!(c.tokens.is_empty(), "deadline: {:?}", c.tokens);

        // I-2: the deadline (2 s) fires while the first send (4 s) is under way: it waits, the
        // first token is saved whole, the second send never starts, and the helper exits 5
        // right after (well inside the 60 s grace).
        let c = run_chain("after_approved", false, 2, "0,1,4000,2000,60000");
        assert_eq!(c.exit, EXIT_DEADLINE as u32, "deadline during a send");
        assert_eq!(c.tokens, vec![FAKE_ID.to_string()], "deadline during a send: the token of the send under way is saved");
        assert_eq!(posted(&c), 1, "deadline during a send: no new send after the deadline");
        assert!(c.after_launcher < std::time::Duration::from_secs(20), "deadline during a send: the helper lingered {:?}", c.after_launcher);

        // The failure L5 describes, with the 0.1.0 launcher settings (stdin NUL, kill-on-close job):
        // the launcher's death after APPROVED kills the helper and the tokens are lost.
        let c = run_chain("after_approved", true, 2, "0,2,1500,120000");
        assert!(c.tokens.is_empty(), "0.1.0 settings: the helper should have died with the launcher: {:?}", c.tokens);
        assert!(c.after_launcher < quick);

        // The normal flow with the new settings: the same lines and exit code as before, tokens saved.
        let c = run_chain("never", false, 2, "0,2,0,120000");
        let lines = std::fs::read_to_string(c.work.join("lines.txt")).unwrap();
        let contract: Vec<&str> = lines.lines().filter(|l| ["CODE ", "APPROVED", "RESULT ", "OK:", "REFUSED "].iter().any(|p| l.starts_with(p))).collect();
        assert_eq!(
            contract,
            vec![
                format!("CODE {FAKE_CODE} 600"),
                "APPROVED".to_string(),
                format!("RESULT 1 new https://medusabench.com/r/{FAKE_ID}"),
                format!("RESULT 2 new https://medusabench.com/r/{FAKE_ID2}"),
                "OK: 2 results are shared on medusabench.com.".to_string(),
            ]
        );
        assert_eq!(std::fs::read_to_string(c.work.join("helper.exit")).unwrap(), "0");
        assert_eq!(c.exit, 0);
        assert_eq!(c.tokens, both);
    }

    // ------------------------------------------------ signed self-update (check, prepare, apply CLI)

    fn signed(key: &mbench_update::sig::testkey::TestKey, seq: u64, version: &str) -> (Vec<u8>, Vec<u8>) {
        let h = "ab".repeat(32);
        let v = serde_json::json!({
            "schema": "mbench-signed-update/1", "sequence": seq, "version": version, "build_tag": format!("v{version}"),
            "published_at": "2026-12-20T12:00:00Z", "summary": "Fixes",
            "zip": {"url": format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/v{version}/MedusaBench-{version}-windows.zip"), "size": 10, "sha256": h},
            "root": "MedusaBench",
            "files": [{"path": "MedusaBench.exe", "size": 1, "sha256": h}, {"path": "app/mbench.exe", "size": 1, "sha256": h}, {"path": "app/mbench-fetch.exe", "size": 1, "sha256": h}]
        });
        let m = serde_json::to_vec(&v).unwrap();
        let s = key.sign_file(&m);
        (m, s)
    }

    fn no_legacy() -> Result<CheckResult, Refusal> {
        panic!("the legacy manifest is read only after a 404")
    }

    #[test]
    fn signed_check_verifies_before_parsing_and_reports_manual_installs() {
        let key = mbench_update::sig::testkey::TestKey::generate();
        let keys = [key.public.clone()];
        let t = tk::temp();
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let not_installed = || Err(mbench_update::Refusal::new("UPDATE_NOT_INSTALLED", ""));
        let (m, s) = signed(&key, 4, "0.1.2");
        let r = run_signed_check_with("0.1.1", || Ok((m.clone(), s.clone())), &keys, &record, not_installed(), no_legacy).unwrap();
        assert!(r.available && r.manual == Some("UPDATE_NOT_INSTALLED") && r.sequence == 4);
        let lines = format_signed_check(&r, false);
        assert!(lines.contains(&"manual_reason: UPDATE_NOT_INSTALLED".to_string()) && lines.last().unwrap() == "OK: Update 0.1.2 is available.", "{lines:?}");
        // Bad signature (another key) and a tampered byte: refused before parsing.
        let other = mbench_update::sig::testkey::TestKey::generate();
        let e = run_signed_check_with("0.1.1", || Ok((m.clone(), other.sign_file(&m))), &keys, &record, not_installed(), no_legacy).unwrap_err();
        assert_eq!(e.code, "UPDATE_SIGNATURE_INVALID");
        let mut bad = m.clone();
        bad[5] ^= 1;
        assert_eq!(run_signed_check_with("0.1.1", || Ok((bad.clone(), s.clone())), &keys, &record, not_installed(), no_legacy).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        // Not even JSON, but unsigned: still a signature refusal (never parsed).
        assert_eq!(run_signed_check_with("0.1.1", || Ok((b"{{{".to_vec(), s.clone())), &keys, &record, not_installed(), no_legacy).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        // The real release keys do not accept a throwaway key's manifest.
        assert_eq!(run_signed_check_with("0.1.1", || Ok((m.clone(), s.clone())), &mbench_update::keys::trusted(), &record, not_installed(), no_legacy).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        // Up to date, and an older (replayed) manifest after a newer one was seen.
        let r = run_signed_check_with("0.1.2", || Ok((m.clone(), s.clone())), &keys, &record, not_installed(), no_legacy).unwrap();
        assert!(!r.available && r.manual.is_none());
        let (m3, s3) = signed(&key, 3, "0.1.3");
        assert_eq!(run_signed_check_with("0.1.1", || Ok((m3.clone(), s3.clone())), &keys, &record, not_installed(), no_legacy).unwrap_err().code, "UPDATE_ROLLBACK");
        // Network errors pass through; only a 404 reads the legacy manifest, as a manual update.
        let net = || Err(Refusal { code: "FETCH_HTTP_FAILED", text: "The download could not complete (no response from the server).".into() });
        assert_eq!(run_signed_check_with("0.1.1", net, &keys, &record, not_installed(), no_legacy).unwrap_err().code, "FETCH_HTTP_FAILED");
        let missing = || Err(Refusal { code: "FETCH_HTTP_FAILED", text: "The download server answered with HTTP 404, not 200.".into() });
        let url = test_zip_url("v0.1.2");
        let legacy = || run_check_with("v0.1.1", "0.1.1", || Ok(manifest_bytes("v0.1.2", "0.1.2", true, Some((url.as_str(), 10, &"ab".repeat(32))), None)));
        let r = run_signed_check_with("0.1.1", missing, &keys, &record, not_installed(), legacy).unwrap();
        assert!(r.available && r.manual == Some("UPDATE_UNSIGNED"), "{r:?}");
    }

    #[test]
    fn apply_cli_takes_each_option_once_with_plain_values() {
        let h = "ab".repeat(32);
        let ok = sargs(&["update", "apply", "--install", r"C:\Tools\MedusaBench", "--record", r"C:\Users\x\AppData\Local\mbench\update", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "42", "--start"]);
        match parse_cli(&ok) {
            Ok(Parsed::UpdateApply(a)) => assert!(a.start && a.wait_pid == 42 && a.install.ends_with("MedusaBench")),
            _ => panic!("apply args not parsed"),
        }
        assert!(matches!(parse_cli(&sargs(&["update", "prepare"])), Ok(Parsed::UpdatePrepare)));
        assert!(parse_cli(&sargs(&["update", "prepare", "--url", "x"])).is_err());
        for bad in [
            vec!["update", "apply"],
            vec!["update", "apply", "--install", r"relative\x", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "1"],
            vec!["update", "apply", "--install", r"C:\a\..\b", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "1"],
            vec!["update", "apply", "--install", r"\\server\share", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "1"],
            vec!["update", "apply", "--install", r"C:\a", "--record", r"C:\r", "--manifest-sha256", "AB", "--launcher-sha256", &h, "--wait-pid", "1"],
            vec!["update", "apply", "--install", r"C:\a", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "0"],
            vec!["update", "apply", "--install", r"C:\a", "--install", r"C:\b", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "1"],
            vec!["update", "apply", "--install", r"C:\a", "--record", r"C:\r", "--manifest-sha256", &h, "--launcher-sha256", &h, "--wait-pid", "1", "--url", "x"],
        ] {
            assert!(parse_cli(&sargs(&bad)).is_err(), "{bad:?}");
        }
    }
}
