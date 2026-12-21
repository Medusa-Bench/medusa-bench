// SPDX-License-Identifier: GPL-3.0-or-later
//! Host facts: real GPU via the System32 DXGI (constraint 8), CPU, RAM, OS
//! build, and the privacy needles (user name, computer name, profile folders,
//! 8.3 forms, SID). No admin, no WMI, no d3d12.dll.

use crate::scan::HostEnv;
use mbench_core::{NeedleKind, Needles};
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::core::{Interface, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetShortPathNameW};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RRF_NOEXPAND};
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetActiveProcessorCount, GetCurrentProcess, OpenProcessToken, ALL_PROCESSOR_GROUPS};
use windows::Win32::System::WindowsProgramming::GetUserNameW;

const DRIVE_FIXED: u32 = 3;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// Constraint 8: from here on, DLLs load from System32 only (no exe dir, no
/// CWD, no PATH). Must run first thing in `main`, before any DXGI use.
pub fn harden_dll_search() -> bool {
    // SAFETY: plain Win32 call with a constant flag.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32).is_ok() }
}

/// The real GPU as DXGI reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    pub name: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub dedicated_vram_mb: u64,
    /// Shared system memory reported by DXGI (`SharedSystemMemory`), MB.
    pub shared_system_memory_mb: u64,
    /// UMD driver version from `CheckInterfaceSupport`, as `a.b.c.d`.
    pub umd_version: Option<String>,
}

/// Integrated / UMA adapter: a known integrated-GPU vendor whose dedicated
/// memory aperture is tiny or whose shared system memory is its working budget.
/// NVIDIA adapters are discrete; Intel and AMD (and Qualcomm) ship both kinds.
pub fn is_integrated_gpu(vendor_id: u16, dedicated_vram_mb: u64, shared_system_memory_mb: u64) -> bool {
    match vendor_id {
        0x10de => false,
        0x8086 => dedicated_vram_mb < 1024 || (shared_system_memory_mb > dedicated_vram_mb && dedicated_vram_mb < 2048),
        0x1002 => dedicated_vram_mb < 1024,
        0x5143 => dedicated_vram_mb < 1024 || shared_system_memory_mb > dedicated_vram_mb,
        _ => shared_system_memory_mb > dedicated_vram_mb && dedicated_vram_mb < 1024,
    }
}

impl Gpu {
    /// Integrated / UMA adapter (see [`is_integrated_gpu`]).
    pub fn is_integrated(&self) -> bool {
        is_integrated_gpu(self.vendor_id, self.dedicated_vram_mb, self.shared_system_memory_mb)
    }
}

/// One enumerated adapter and the monitor handles its outputs attach to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub gpu: Gpu,
    /// Opaque `HMONITOR` values; never printed.
    pub monitors: Vec<isize>,
}

/// Choose the adapter to record: the one driving `monitor` (when given); else
/// the one the runtime banner names (vendor, and device when given); else the
/// discrete adapter with the most dedicated VRAM.
pub fn preferred_adapter(adapters: &[Adapter], banner: Option<(Option<u16>, Option<u16>)>, monitor: Option<isize>) -> Option<&Adapter> {
    let has_banner = banner.is_some_and(|(v, d)| v.is_some() || d.is_some());
    let banner_match = |a: &Adapter| has_banner && banner.is_some_and(|(v, d)| v.is_none_or(|x| x == a.gpu.vendor_id) && d.is_none_or(|x| x == a.gpu.device_id));
    let mon_match = |a: &Adapter| monitor.is_some_and(|m| a.monitors.contains(&m));
    adapters.iter().max_by_key(|a| (mon_match(a), banner_match(a), !a.gpu.is_integrated(), a.gpu.dedicated_vram_mb, a.gpu.shared_system_memory_mb))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuErr {
    DxgiUnavailable,
    NoAdapter,
}

/// Enumerate adapters through the System32 `dxgi.dll` (loaded at run time,
/// never imported statically) and pick the non-software adapter (vendor !=
/// 0x1414) preferred by [`preferred_adapter`] (discrete/VRAM first).
pub fn real_gpu() -> Result<Gpu, GpuErr> {
    preferred_adapter(&all_adapters()?, None, None).map(|a| a.gpu.clone()).ok_or(GpuErr::NoAdapter)
}

/// Every non-software adapter DXGI reports, discrete/largest first.
pub fn all_gpus() -> Result<Vec<Gpu>, GpuErr> {
    Ok(all_adapters()?.into_iter().map(|a| a.gpu).collect())
}

/// Every non-software adapter DXGI reports with its monitor handles,
/// discrete/largest first.
pub fn all_adapters() -> Result<Vec<Adapter>, GpuErr> {
    type CreateFactory1 = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
    let dll = wide("dxgi.dll");
    // SAFETY: System32-only search; the module stays loaded for the process.
    let h = unsafe { LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|_| GpuErr::DxgiUnavailable)?;
    // SAFETY: name is a static NUL-terminated ASCII string.
    let p = unsafe { GetProcAddress(h, windows::core::s!("CreateDXGIFactory1")) }.ok_or(GpuErr::DxgiUnavailable)?;
    // SAFETY: CreateDXGIFactory1 has exactly this signature.
    let create: CreateFactory1 = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFactory1>(p) };
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid IID and out-pointer.
    unsafe { create(&IDXGIFactory1::IID, &mut raw) }.ok().map_err(|_| GpuErr::DxgiUnavailable)?;
    if raw.is_null() {
        return Err(GpuErr::DxgiUnavailable);
    }
    // SAFETY: `raw` is an owned IDXGIFactory1 reference returned above.
    let factory = unsafe { IDXGIFactory1::from_raw(raw) };
    let mut found: Vec<(u64, Adapter)> = Vec::new();
    for i in 0..64u32 {
        // SAFETY: COM call on a valid factory.
        let Ok(a) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        // SAFETY: COM call on a valid adapter.
        let Ok(d) = (unsafe { a.GetDesc1() }) else { continue };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || d.VendorId == 0x1414 {
            continue;
        }
        let vram = d.DedicatedVideoMemory as u64 / (1024 * 1024);
        let shared = d.SharedSystemMemory as u64 / (1024 * 1024);
        let n = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
        // SAFETY: COM call; IDXGIDevice is the documented interface for the UMD version query.
        let umd = unsafe { a.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok().map(|v| {
            let v = v as u64;
            format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
        });
        let mut monitors: Vec<isize> = Vec::new();
        if let Ok(adapter0) = a.cast::<IDXGIAdapter>() {
            for j in 0..8u32 {
                // SAFETY: COM call on a valid adapter.
                let Ok(out) = (unsafe { adapter0.EnumOutputs(j) }) else { break };
                // SAFETY: COM call on a valid output.
                if let Ok(desc) = unsafe { out.GetDesc() } {
                    let m = desc.Monitor.0 as isize;
                    if m != 0 {
                        monitors.push(m);
                    }
                }
            }
        }
        let luid = (u64::from(d.AdapterLuid.HighPart as u32) << 32) | u64::from(d.AdapterLuid.LowPart);
        found.push((luid, Adapter {
            gpu: Gpu {
                name: String::from_utf16_lossy(&d.Description[..n]).trim().to_string(),
                vendor_id: d.VendorId as u16,
                device_id: d.DeviceId as u16,
                dedicated_vram_mb: vram,
                shared_system_memory_mb: shared,
                umd_version: umd,
            },
            monitors,
        }));
    }
    let mut found = dedup_adapters(found);
    found.sort_by_key(|a| (a.gpu.is_integrated(), std::cmp::Reverse(a.gpu.dedicated_vram_mb), std::cmp::Reverse(a.gpu.shared_system_memory_mb)));
    if found.is_empty() {
        return Err(GpuErr::NoAdapter);
    }
    Ok(found)
}

/// 0.1.5: one entry per graphics card. DXGI can list the same card twice (the same adapter
/// LUID, or the same card again under another one), which showed one card twice on the
/// System page and a false "2 graphics cards found". Entries with the same LUID, or the same
/// vendor, device and name, are one card (their monitors joined); the first one stays.
pub fn dedup_adapters(list: Vec<(u64, Adapter)>) -> Vec<Adapter> {
    let mut out: Vec<(u64, Adapter)> = Vec::new();
    for (luid, a) in list {
        let same = out.iter_mut().find(|(l, b)| *l == luid || (b.gpu.vendor_id == a.gpu.vendor_id && b.gpu.device_id == a.gpu.device_id && b.gpu.name == a.gpu.name));
        match same {
            Some((_, b)) => {
                for m in a.monitors {
                    if !b.monitors.contains(&m) {
                        b.monitors.push(m);
                    }
                }
            }
            None => out.push((luid, a)),
        }
    }
    out.into_iter().map(|(_, a)| a).collect()
}

/// 0.1.5: logical processors of every processor group (the play.log banner's "16 logical
/// processors"), for the run record when the runtime writes no banner.
pub fn cpu_threads() -> Option<u32> {
    // SAFETY: plain query, no pointers.
    let n = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    (n > 0).then_some(n)
}

/// CPU brand string via CPUID (no DLL, no registry).
pub fn cpu_name() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let max = __cpuid(0x8000_0000).eax;
        if max < 0x8000_0004 {
            return None;
        }
        let mut b = Vec::with_capacity(48);
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = __cpuid(leaf);
            for x in [r.eax, r.ebx, r.ecx, r.edx] {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        let s = String::from_utf8_lossy(&b).trim_matches(char::from(0)).trim().to_string();
        Some(s)
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

pub fn ram_mb() -> Option<u64> {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: dwLength set; valid out-pointer.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.ullTotalPhys / (1024 * 1024))
}

fn reg_string(root: HKEY, key: &str, value: &str, expand: bool) -> Option<String> {
    let (k, v) = (wide(key), wide(value));
    let flags = if expand { RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND } else { RRF_RT_REG_SZ };
    let mut buf = vec![0u16; 1024];
    let mut cb = (buf.len() * 2) as u32;
    // SAFETY: buffer and size are consistent.
    let r = unsafe { RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), flags, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut cb)) };
    if r.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

fn reg_dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
    let (k, v) = (wide(key), wide(value));
    let mut d = 0u32;
    let mut cb = 4u32;
    // SAFETY: 4-byte buffer for a DWORD.
    let r = unsafe { RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut d as *mut u32 as *mut c_void), Some(&mut cb)) };
    r.is_ok().then_some(d)
}

/// OS build as `10.0.<build>.<ubr>`.
pub fn os_build() -> Option<String> {
    let k = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = reg_string(HKEY_LOCAL_MACHINE, k, "CurrentBuildNumber", false)?;
    let ubr = reg_dword(HKEY_LOCAL_MACHINE, k, "UBR").unwrap_or(0);
    Some(format!("10.0.{build}.{ubr}"))
}

fn expand(s: &str) -> String {
    let w = wide(s);
    let mut buf = vec![0u16; 2048];
    // SAFETY: valid source string and destination slice.
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n.saturating_sub(1)])
}

fn shell_folder(value: &str) -> Option<PathBuf> {
    let s = reg_string(HKEY_CURRENT_USER, "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\User Shell Folders", value, true)?;
    Some(PathBuf::from(expand(&s)))
}

fn fixed_drives() -> Vec<char> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .filter(|d| drive_is_fixed(*d))
        .collect()
}

/// `GetDriveTypeW("X:\") == DRIVE_FIXED`.
pub fn drive_is_fixed(d: char) -> bool {
    let w = wide(&format!("{d}:\\"));
    // SAFETY: NUL-terminated root path.
    unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) == DRIVE_FIXED }
}

/// The real host environment. Env vars are read here, once, and injected.
pub fn host_env() -> HostEnv {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let up = var("USERPROFILE");
    HostEnv {
        local_appdata: var("LOCALAPPDATA"),
        appdata: var("APPDATA"),
        desktop: shell_folder("Desktop").or_else(|| up.as_ref().map(|u| u.join("Desktop"))),
        documents: shell_folder("Personal").or_else(|| up.as_ref().map(|u| u.join("Documents"))),
        downloads: shell_folder("{374DE290-123F-4565-9164-39C4925E467B}").or_else(|| up.as_ref().map(|u| u.join("Downloads"))),
        user_profile: up,
        fixed_drives: fixed_drives(),
        minivi_home: var("MINIVI_LAUNCHER_HOME"),
        xsemu_runners: var("XSEMU_RUNNERS_DIR"),
        darner_home: var("DARNER_HOME"),
    }
}

fn short_path(p: &Path) -> Option<String> {
    let w = wide_path(p);
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid source and destination.
    let n = unsafe { GetShortPathNameW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| OsString::from_wide(&buf[..n]).to_string_lossy().into_owned())
}

fn user_name() -> Option<String> {
    let mut buf = vec![0u16; 257];
    let mut n = buf.len() as u32;
    // SAFETY: buffer and size are consistent.
    unsafe { GetUserNameW(Some(PWSTR(buf.as_mut_ptr())), &mut n) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]))
}

fn computer_name() -> Option<String> {
    let mut buf = vec![0u16; 256];
    let mut n = buf.len() as u32;
    // SAFETY: buffer and size are consistent.
    unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(buf.as_mut_ptr())), &mut n) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..n as usize]))
}

fn user_sid() -> Option<String> {
    let mut tok = HANDLE::default();
    // SAFETY: pseudo-handle of this process; out-pointer valid.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.ok()?;
    let mut buf = vec![0u8; 256];
    let mut len = 0u32;
    // SAFETY: buffer and length are consistent; token is valid.
    let r = unsafe { GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), buf.len() as u32, &mut len) };
    let out = r.ok().and_then(|_| {
        // SAFETY: GetTokenInformation(TokenUser) filled a TOKEN_USER at the start of buf.
        let tu = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        let mut s = PWSTR::null();
        // SAFETY: valid SID; the returned string is freed with LocalFree.
        unsafe { ConvertSidToStringSidW(tu.User.Sid, &mut s) }.ok()?;
        // SAFETY: s is a valid NUL-terminated string from the call above.
        let v = unsafe { s.to_string() }.ok();
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(Some(HLOCAL(s.0 as *mut c_void))) };
        v
    });
    // SAFETY: token handle opened above.
    unsafe {
        let _ = CloseHandle(tok);
    }
    out
}

/// Every privacy needle for this host (SR3).
pub fn host_needles(env: &HostEnv) -> Needles {
    let mut n = Needles::base();
    if let Some(u) = user_name() {
        n.add(NeedleKind::Username, &u);
    }
    if let Some(u) = std::env::var_os("USERNAME") {
        n.add(NeedleKind::Username, &u.to_string_lossy());
    }
    if let Some(c) = computer_name() {
        n.add(NeedleKind::ComputerName, &c);
    }
    if let Some(c) = std::env::var_os("COMPUTERNAME") {
        n.add(NeedleKind::ComputerName, &c.to_string_lossy());
    }
    let folders = [
        (NeedleKind::UserProfile, &env.user_profile),
        (NeedleKind::LocalAppData, &env.local_appdata),
        (NeedleKind::AppData, &env.appdata),
        (NeedleKind::Downloads, &env.downloads),
        (NeedleKind::Documents, &env.documents),
        (NeedleKind::Desktop, &env.desktop),
    ];
    for (k, p) in folders {
        if let Some(p) = p {
            n.add(k, &p.to_string_lossy());
            if let Some(s) = short_path(p) {
                n.add(NeedleKind::ShortPath, &s);
            }
        }
    }
    if let Some(s) = user_sid() {
        n.add(NeedleKind::UserSid, &s);
    }
    n
}

/// A host knob read from the environment: `MBENCH_<X>` first, then the
/// legacy `LBENCH_<X>` (R2 rename). `name` is the full new name
/// (`MBENCH_PRESENTMON`). A fallback hit prints one deprecation line to
/// stderr, once per process.
pub fn env_knob(name: &str) -> Option<OsString> {
    if let Some(v) = std::env::var_os(name) {
        return Some(v);
    }
    let old = name.strip_prefix("MBENCH_").map(|s| format!("LBENCH_{s}"))?;
    let v = std::env::var_os(&old)?;
    static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !NOTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("note: {old} is the old name of {name}; please use {name}");
    }
    Some(v)
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    fn gpu(name: &str, vendor: u16, device: u16, vram: u64, shared: u64) -> Gpu {
        Gpu { name: name.into(), vendor_id: vendor, device_id: device, dedicated_vram_mb: vram, shared_system_memory_mb: shared, umd_version: None }
    }

    #[test]
    fn integrated_detection_uses_vendor_and_shared_memory_not_names() {
        let intel = gpu("Intel(R) UHD Graphics", 0x8086, 0x9a49, 128, 4096);
        let nvidia = gpu("NVIDIA GeForce RTX 4060 Laptop GPU", 0x10de, 0x28e0, 8192, 16384);
        let arc = gpu("Intel(R) Arc(TM) A770", 0x8086, 0x56a0, 8192, 16384);
        let apu = gpu("AMD Radeon(TM) Graphics", 0x1002, 0x1638, 512, 8192);
        assert!(intel.is_integrated() && apu.is_integrated());
        assert!(!nvidia.is_integrated() && !arc.is_integrated());
        // Names alone decide nothing.
        assert!(is_integrated_gpu(0x8086, 128, 0));
        assert!(!is_integrated_gpu(0x10de, 128, 0), "an NVIDIA adapter is never classified as integrated");
    }

    #[test]
    fn adapter_preference_monitor_then_banner_then_discrete() {
        let intel = Adapter { gpu: gpu("Intel UHD", 0x8086, 0x9a49, 128, 4096), monitors: vec![1] };
        let nvidia = Adapter { gpu: gpu("NVIDIA RTX", 0x10de, 0x28e0, 8192, 16384), monitors: vec![2] };
        let all = vec![intel.clone(), nvidia.clone()];
        // Banner naming the Intel adapter picks Intel for recording (hybrid laptop).
        assert_eq!(preferred_adapter(&all, Some((Some(0x8086), None)), None), Some(&intel));
        // Banner ids matching the NVIDIA adapter pick NVIDIA.
        assert_eq!(preferred_adapter(&all, Some((Some(0x10de), Some(0x28e0))), None), Some(&nvidia));
        // Monitor match wins when known.
        assert_eq!(preferred_adapter(&all, Some((Some(0x8086), None)), Some(2)), Some(&nvidia));
        assert_eq!(preferred_adapter(&all, Some((Some(0x10de), Some(0x28e0))), Some(1)), Some(&intel));
        // A banner matching no adapter falls back to the discrete adapter.
        assert_eq!(preferred_adapter(&all, Some((Some(0x1002), Some(0x7550))), None), Some(&nvidia));
        assert_eq!(preferred_adapter(&all, None, None), Some(&nvidia));
    }

    /// 0.1.5 fault: the System page listed one graphics card twice and warned "2 graphics cards
    /// found": DXGI reported the same card twice. Same LUID, or same vendor, device and name: one card.
    #[test]
    fn the_same_card_listed_twice_is_one_card() {
        let rx = |m: isize| Adapter { gpu: gpu("AMD Radeon RX 9070", 0x1002, 0x7550, 16191, 16000), monitors: vec![m] };
        let apu = Adapter { gpu: gpu("AMD Radeon(TM) Graphics", 0x1002, 0x13c0, 512, 8192), monitors: vec![] };
        let one = dedup_adapters(vec![(7, rx(1)), (9, rx(2)), (11, apu.clone())]);
        assert_eq!(one.len(), 2, "{one:?}");
        assert_eq!(one[0].monitors, vec![1, 2], "the monitors of both entries stay");
        let mut renamed = rx(3);
        renamed.gpu.name = "Same LUID, other text".into();
        assert_eq!(dedup_adapters(vec![(7, rx(1)), (7, renamed)]).len(), 1, "same LUID");
        assert_eq!(dedup_adapters(vec![(7, rx(1)), (8, apu)]).len(), 2, "two different cards stay two");
        assert!(cpu_threads().is_some_and(|n| n >= 1));
    }
}

#[cfg(test)]
mod knob_tests {
    use super::env_knob;

    #[test]
    fn new_name_wins_then_old_name_then_none() {
        // Names unique to this test: no other test reads them.
        assert_eq!(env_knob("MBENCH_KNOBNONE"), None);
        std::env::set_var("LBENCH_KNOBTEST", "old");
        assert_eq!(env_knob("MBENCH_KNOBTEST").unwrap(), "old");
        std::env::set_var("MBENCH_KNOBTEST", "new");
        assert_eq!(env_knob("MBENCH_KNOBTEST").unwrap(), "new");
    }
}
