// SPDX-License-Identifier: GPL-3.0-or-later
//! Before a run: how much disk space is left and how busy the PC already is.
//! The decision ([`judge`]) is a pure function over [`Facts`]; [`gather`] reads the
//! numbers from Windows (one free-space query, two CPU time readings and one
//! GPU engine counter pair, about a second in all) and writes nothing.

use std::path::Path;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Performance::{PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA};
use windows::Win32::System::Threading::GetSystemTimes;

const GIB: u64 = 1024 * 1024 * 1024;
/// A run is refused with less free space than this on the results drive.
pub const MIN_FREE_BYTES: u64 = 5 * GIB;
/// A warning is shown below this.
pub const WARN_FREE_BYTES: u64 = 15 * GIB;
/// Other programs using more of the processor than this (percent) get a warning.
pub const BUSY_CPU_PCT: f64 = 35.0;
/// The same for the graphics card's 3D engine.
pub const BUSY_GPU_PCT: f64 = 25.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Load {
    pub cpu_pct: Option<f64>,
    pub gpu_pct: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Facts {
    /// Free bytes on the drive of the results folder; `None` when it could not be read.
    pub free_bytes: Option<u64>,
    pub load: Load,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Why the run must not start (disk space).
    pub refuse: Option<String>,
    /// Things worth knowing before the run; the player may go on.
    pub warn: Vec<String>,
}

pub fn gb_text(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GIB as f64)
}

/// Pure decision. Unknown values never refuse and never claim a problem; an unreadable
/// free-space figure is said out loud as a warning.
pub fn judge(f: &Facts) -> Verdict {
    let mut v = Verdict::default();
    match f.free_bytes {
        Some(b) if b < MIN_FREE_BYTES => v.refuse = Some(format!("Only {} is free on the drive for results (at least {} is needed). Free some space and press Start again.", gb_text(b), gb_text(MIN_FREE_BYTES))),
        Some(b) if b < WARN_FREE_BYTES => v.warn.push(format!("Only {} is free on the drive for results. A long run with recording can use several GB.", gb_text(b))),
        Some(_) => {}
        None => v.warn.push("Could not read the free space of the results drive.".into()),
    }
    let mut busy = Vec::new();
    if let Some(c) = f.load.cpu_pct.filter(|c| *c >= BUSY_CPU_PCT) {
        busy.push(format!("the processor is {c:.0} % busy"));
    }
    if let Some(g) = f.load.gpu_pct.filter(|g| *g >= BUSY_GPU_PCT) {
        busy.push(format!("the graphics card is {g:.0} % busy"));
    }
    if !busy.is_empty() {
        v.warn.push(format!("Other programs are working: {}. Close them for a cleaner result.", busy.join(" and ")));
    }
    v
}

/// Free bytes for the caller on the drive holding `p` (the nearest existing parent when `p` does not exist yet).
pub fn free_bytes(p: &Path) -> Option<u64> {
    let mut dir = p;
    while !dir.exists() {
        dir = dir.parent()?;
    }
    let w: Vec<u16> = dir.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: NUL-terminated path that outlives the call; one valid out-pointer.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

fn ft(f: FILETIME) -> u64 {
    (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
}

fn cpu_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: three valid out-pointers.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    // Kernel time includes idle time.
    Some((ft(idle), ft(kernel) + ft(user)))
}

/// Percent busy from two readings of (idle, total).
pub fn cpu_pct(a: (u64, u64), b: (u64, u64)) -> Option<f64> {
    let total = b.1.checked_sub(a.1)?;
    let idle = b.0.checked_sub(a.0)?;
    (total > 0).then(|| (100.0 * (total.saturating_sub(idle)) as f64 / total as f64).clamp(0.0, 100.0))
}

type OpenQueryFn = unsafe extern "system" fn(PCWSTR, usize, *mut PDH_HQUERY) -> u32;
type AddCounterFn = unsafe extern "system" fn(PDH_HQUERY, PCWSTR, usize, *mut PDH_HCOUNTER) -> u32;
type CollectFn = unsafe extern "system" fn(PDH_HQUERY) -> u32;
type ArrayFn = unsafe extern "system" fn(PDH_HCOUNTER, PDH_FMT, *mut u32, *mut u32, *mut PDH_FMT_COUNTERVALUE_ITEM_W) -> u32;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The busiest adapter's 3D engine use (percent), summed over every process; `None` when the counter is missing.
fn gpu_pct(gap: Duration) -> Option<f64> {
    let name = wide("pdh.dll");
    // SAFETY: System32-only search; the module stays loaded for the process.
    let m = unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    macro_rules! f {
        ($n:literal, $t:ty) => {
            // SAFETY: NUL-terminated static ASCII name; the signature is the documented one of that export.
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(GetProcAddress(m, windows::core::PCSTR(concat!($n, "\0").as_ptr()))?) }
        };
    }
    let open: OpenQueryFn = f!("PdhOpenQueryW", OpenQueryFn);
    let add: AddCounterFn = f!("PdhAddEnglishCounterW", AddCounterFn);
    let collect: CollectFn = f!("PdhCollectQueryData", CollectFn);
    let array: ArrayFn = f!("PdhGetFormattedCounterArrayW", ArrayFn);
    let close: CollectFn = f!("PdhCloseQuery", CollectFn);
    let mut q = PDH_HQUERY::default();
    // SAFETY: valid out-pointer; a null data source is the live system.
    if unsafe { open(PCWSTR::null(), 0, &mut q) } != 0 {
        return None;
    }
    let out = (|| {
        let mut h = PDH_HCOUNTER::default();
        let p = wide(r"\GPU Engine(*)\Utilization Percentage");
        // SAFETY: NUL-terminated path outlives the call.
        if unsafe { add(q, PCWSTR(p.as_ptr()), 0, &mut h) } != 0 {
            return None;
        }
        // SAFETY: valid query handle; the first collect only primes the rate counter.
        unsafe { collect(q) };
        std::thread::sleep(gap);
        // SAFETY: valid query handle.
        if unsafe { collect(q) } != 0 {
            return None;
        }
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: a zero-size probe: PDH reports the size it needs.
        let r = unsafe { array(h, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) };
        if r != PDH_MORE_DATA || size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        // SAFETY: the buffer is at least `size` bytes and 8-byte aligned.
        if unsafe { array(h, PDH_FMT_DOUBLE, &mut size, &mut count, items) } != 0 {
            return None;
        }
        let mut rows = Vec::new();
        for i in 0..count as usize {
            // SAFETY: PDH wrote `count` items; the names point into the same buffer.
            let it = unsafe { &*items.add(i) };
            if it.FmtValue.CStatus != 0 || it.szName.0.is_null() {
                continue;
            }
            // SAFETY: NUL-terminated wide string inside the buffer.
            let n = unsafe { it.szName.to_string() }.unwrap_or_default();
            // SAFETY: PDH_FMT_DOUBLE was requested.
            rows.push((n, unsafe { it.FmtValue.Anonymous.doubleValue }));
        }
        busiest_3d(&rows)
    })();
    // SAFETY: the handle was opened above and is closed once.
    unsafe { close(q) };
    out
}

/// Pure: sum the 3D engine instances (`pid_..._luid_<adapter>_phys_0_eng_0_engtype_3D`) per adapter, keep the largest.
pub fn busiest_3d(rows: &[(String, f64)]) -> Option<f64> {
    let mut per: Vec<(String, f64)> = Vec::new();
    for (n, v) in rows {
        let l = n.to_ascii_lowercase();
        if !l.ends_with("engtype_3d") || !v.is_finite() {
            continue;
        }
        let key = l.split("_luid_").nth(1).and_then(|r| r.split("_phys").next()).unwrap_or("").to_string();
        match per.iter_mut().find(|p| p.0 == key) {
            Some(p) => p.1 += v,
            None => per.push((key, *v)),
        }
    }
    per.into_iter().map(|p| p.1.clamp(0.0, 100.0)).reduce(f64::max)
}

/// Read the machine (about half a second to a second).
pub fn sample_load() -> Load {
    let gap = Duration::from_millis(600);
    let a = cpu_times();
    let gpu = gpu_pct(gap);
    let cpu = a.zip(cpu_times()).and_then(|(a, b)| cpu_pct(a, b));
    Load { cpu_pct: cpu, gpu_pct: gpu }
}

pub fn gather(results_dir: &Path) -> Facts {
    Facts { free_bytes: free_bytes(results_dir), load: sample_load() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(free: Option<u64>, cpu: Option<f64>, gpu: Option<f64>) -> Facts {
        Facts { free_bytes: free, load: Load { cpu_pct: cpu, gpu_pct: gpu } }
    }

    #[test]
    fn low_disk_refuses_and_says_how_much_is_free() {
        let v = judge(&f(Some(2 * GIB), Some(3.0), Some(1.0)));
        assert!(v.refuse.as_deref().unwrap().contains("2.0 GB"));
        assert!(v.warn.is_empty());
    }

    #[test]
    fn disk_edges() {
        assert!(judge(&f(Some(MIN_FREE_BYTES), None, None)).refuse.is_none());
        assert!(judge(&f(Some(MIN_FREE_BYTES - 1), None, None)).refuse.is_some());
        assert_eq!(judge(&f(Some(10 * GIB), None, None)).warn.len(), 1);
        assert!(judge(&f(Some(WARN_FREE_BYTES), None, None)).warn.is_empty());
    }

    #[test]
    fn busy_pc_warns_but_never_refuses() {
        let v = judge(&f(Some(100 * GIB), Some(60.0), Some(40.0)));
        assert!(v.refuse.is_none());
        assert_eq!(v.warn.len(), 1);
        assert!(v.warn[0].contains("processor is 60 % busy") && v.warn[0].contains("graphics card is 40 % busy"));
        assert!(judge(&f(Some(100 * GIB), Some(34.0), Some(24.0))).warn.is_empty());
    }

    #[test]
    fn unknown_values_do_not_invent_problems() {
        let v = judge(&f(None, None, None));
        assert!(v.refuse.is_none());
        assert_eq!(v.warn.len(), 1, "only the unreadable disk is mentioned");
        assert!(v.warn[0].contains("Could not read"));
    }

    #[test]
    fn cpu_percent_from_two_readings() {
        assert_eq!(cpu_pct((0, 0), (50, 100)), Some(50.0));
        assert_eq!(cpu_pct((10, 10), (10, 10)), None);
        assert_eq!(cpu_pct((5, 5), (0, 0)), None, "a clock that went backwards is not a reading");
    }

    #[test]
    fn gpu_engine_rows_sum_per_adapter() {
        let r = |n: &str, v: f64| (n.to_string(), v);
        let rows = [r("pid_1_luid_0x00000000_0x0001_phys_0_eng_0_engtype_3D", 10.0), r("pid_2_luid_0x00000000_0x0001_phys_0_eng_0_engtype_3D", 15.0), r("pid_2_luid_0x00000000_0x0001_phys_0_eng_3_engtype_Copy", 90.0), r("pid_3_luid_0x00000000_0x0002_phys_0_eng_0_engtype_3D", 5.0)];
        assert_eq!(busiest_3d(&rows), Some(25.0));
        assert_eq!(busiest_3d(&[]), None);
    }

    #[test]
    fn the_real_machine_gives_a_free_space_figure() {
        let t = mbench_testkit::temp();
        assert!(free_bytes(&t.path().join("not").join("yet")).is_some_and(|b| b > 0));
    }
}
