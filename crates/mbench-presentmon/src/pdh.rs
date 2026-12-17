// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S5: a 1 Hz PDH sampler (CPU % per core, RAM used, GPU dedicated memory) that runs in
//! the host process (never inside the game) while the benchmark windows are open, and the
//! `pdh.json` document it produces (`mbench-pdh/1`, numbers only). The sampler only reads
//! the system's performance counters; it starts no process and opens no game handle.
//! A counter that is missing on this PC is left out (its field is `null`/absent).

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Performance::{PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA};

pub const SCHEMA: &str = "mbench-pdh/1";
pub const FILE: &str = "pdh.json";
/// Sampling period.
pub const INTERVAL: Duration = Duration::from_secs(1);
/// At most this many samples are kept (one hour at 1 Hz).
pub const MAX_SAMPLES: usize = 3600;
/// At most this many cores are recorded per sample.
const MAX_CORES: usize = 256;

/// One second's reading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// Seconds since the sampler started.
    pub t_s: f64,
    /// `% Processor Time` of every logical core.
    pub cores: Vec<f64>,
    /// Physical RAM in use (total minus available), MB.
    pub ram_used_mb: Option<f64>,
    /// Dedicated GPU memory in use (the largest adapter), MB.
    pub vram_mb: Option<f64>,
}

/// The card's summary of a whole run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Summary {
    pub samples: u32,
    /// Mean over samples of the average of all cores.
    pub cpu_avg_pct: Option<f64>,
    /// Mean over samples of the busiest core (a single-thread limit shows here).
    pub cpu_busiest_core_avg_pct: Option<f64>,
    pub cpu_peak_core_pct: Option<f64>,
    pub ram_used_peak_mb: Option<f64>,
    pub ram_total_mb: Option<u64>,
    pub vram_peak_mb: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub schema: String,
    pub interval_s: f64,
    pub summary: Summary,
    pub samples: Vec<Sample>,
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Pure: the summary of a sample list.
pub fn summarize(samples: &[Sample], ram_total_mb: Option<u64>) -> Summary {
    let mean = |v: Vec<f64>| (!v.is_empty()).then(|| r1(v.iter().sum::<f64>() / v.len() as f64));
    let max = |v: Vec<f64>| v.into_iter().fold(None, |a: Option<f64>, x| Some(a.map_or(x, |m| m.max(x)))).map(r1);
    let cores: Vec<&Sample> = samples.iter().filter(|s| !s.cores.is_empty()).collect();
    Summary {
        samples: samples.len() as u32,
        cpu_avg_pct: mean(cores.iter().map(|s| s.cores.iter().sum::<f64>() / s.cores.len() as f64).collect()),
        cpu_busiest_core_avg_pct: mean(cores.iter().map(|s| s.cores.iter().cloned().fold(0.0, f64::max)).collect()),
        cpu_peak_core_pct: max(cores.iter().flat_map(|s| s.cores.iter().cloned()).collect()),
        ram_used_peak_mb: max(samples.iter().filter_map(|s| s.ram_used_mb).collect()),
        ram_total_mb,
        vram_peak_mb: max(samples.iter().filter_map(|s| s.vram_mb).collect()),
    }
}

/// Pure: the document of a finished sampling.
pub fn document(samples: Vec<Sample>, ram_total_mb: Option<u64>) -> Doc {
    Doc { schema: SCHEMA.into(), interval_s: INTERVAL.as_secs_f64(), summary: summarize(&samples, ram_total_mb), samples }
}

impl Doc {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serialize") + "\n"
    }
}

type OpenQueryFn = unsafe extern "system" fn(PCWSTR, usize, *mut PDH_HQUERY) -> u32;
type AddCounterFn = unsafe extern "system" fn(PDH_HQUERY, PCWSTR, usize, *mut PDH_HCOUNTER) -> u32;
type CollectFn = unsafe extern "system" fn(PDH_HQUERY) -> u32;
type ValueFn = unsafe extern "system" fn(PDH_HCOUNTER, PDH_FMT, *mut u32, *mut PDH_FMT_COUNTERVALUE) -> u32;
type ArrayFn = unsafe extern "system" fn(PDH_HCOUNTER, PDH_FMT, *mut u32, *mut u32, *mut PDH_FMT_COUNTERVALUE_ITEM_W) -> u32;

/// `pdh.dll`, loaded at run time from System32 only (never a static import, like DXGI and wintrust).
#[derive(Clone, Copy)]
struct Api {
    open: OpenQueryFn,
    add: AddCounterFn,
    collect: CollectFn,
    value: ValueFn,
    array: ArrayFn,
    close: CollectFn,
}

impl Api {
    fn load() -> Option<Api> {
        let name = wide("pdh.dll");
        // SAFETY: System32-only search; the module stays loaded for the process.
        let m = unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        macro_rules! f {
            ($n:literal, $t:ty) => {
                // SAFETY: NUL-terminated static ASCII name; the signature is the documented one of that export.
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(GetProcAddress(m, windows::core::PCSTR(concat!($n, "\0").as_ptr()))?) }
            };
        }
        Some(Api { open: f!("PdhOpenQueryW", OpenQueryFn), add: f!("PdhAddEnglishCounterW", AddCounterFn), collect: f!("PdhCollectQueryData", CollectFn), value: f!("PdhGetFormattedCounterValue", ValueFn), array: f!("PdhGetFormattedCounterArrayW", ArrayFn), close: f!("PdhCloseQuery", CollectFn) })
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Query {
    api: Api,
    q: PDH_HQUERY,
    cpu: Option<PDH_HCOUNTER>,
    avail: Option<PDH_HCOUNTER>,
    vram: Option<PDH_HCOUNTER>,
}

impl Query {
    fn open() -> Option<Query> {
        let api = Api::load()?;
        let mut q = PDH_HQUERY::default();
        // SAFETY: valid out-pointer; a null data source is the live system.
        if unsafe { (api.open)(PCWSTR::null(), 0, &mut q) } != 0 {
            return None;
        }
        let add = |path: &str| -> Option<PDH_HCOUNTER> {
            let mut h = PDH_HCOUNTER::default();
            let p = wide(path);
            // SAFETY: `p` is NUL-terminated and outlives the call.
            (unsafe { (api.add)(q, PCWSTR(p.as_ptr()), 0, &mut h) } == 0).then_some(h)
        };
        let me = Query { api, q, cpu: add(r"\Processor(*)\% Processor Time"), avail: add(r"\Memory\Available MBytes"), vram: add(r"\GPU Adapter Memory(*)\Dedicated Usage") };
        // The first collect only primes the rate counters.
        // SAFETY: valid query handle.
        unsafe { (api.collect)(me.q) };
        Some(me)
    }

    fn collect(&self) -> bool {
        // SAFETY: valid query handle.
        unsafe { (self.api.collect)(self.q) == 0 }
    }

    fn scalar(&self, h: PDH_HCOUNTER) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: valid counter handle and out-pointer.
        if unsafe { (self.api.value)(h, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut v) } != 0 || v.CStatus != 0 {
            return None;
        }
        // SAFETY: PDH_FMT_DOUBLE was requested, so the double member is the one written.
        let x = unsafe { v.Anonymous.doubleValue };
        x.is_finite().then_some(x)
    }

    /// `(instance name, value)` of a wildcard counter.
    fn array(&self, h: PDH_HCOUNTER) -> Vec<(String, f64)> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: a zero-size probe: PDH reports the size it needs.
        let r = unsafe { (self.api.array)(h, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) };
        if r != PDH_MORE_DATA || size == 0 || size > 16 * 1024 * 1024 {
            return Vec::new();
        }
        // u64 elements: the item structs need 8-byte alignment.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        // SAFETY: the buffer is at least `size` bytes and aligned.
        if unsafe { (self.api.array)(h, PDH_FMT_DOUBLE, &mut size, &mut count, items) } != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for i in 0..count as usize {
            // SAFETY: PDH wrote `count` items into the buffer; the names point into the same buffer.
            let it = unsafe { &*items.add(i) };
            if it.FmtValue.CStatus != 0 || it.szName.0.is_null() {
                continue;
            }
            // SAFETY: a NUL-terminated wide string inside the buffer.
            let name = unsafe { it.szName.to_string() }.unwrap_or_default();
            // SAFETY: PDH_FMT_DOUBLE was requested.
            let v = unsafe { it.FmtValue.Anonymous.doubleValue };
            if v.is_finite() {
                out.push((name, v));
            }
        }
        out
    }

    fn sample(&self, t_s: f64, ram_total_mb: Option<u64>) -> Sample {
        let mut cores: Vec<(usize, f64)> = self.cpu.map(|h| self.array(h)).unwrap_or_default().into_iter().filter_map(|(n, v)| Some((n.parse::<usize>().ok()?, v.clamp(0.0, 100.0)))).collect();
        cores.sort_by_key(|c| c.0);
        cores.truncate(MAX_CORES);
        let ram_used_mb = match (ram_total_mb, self.avail.and_then(|h| self.scalar(h))) {
            (Some(t), Some(a)) => Some(r1((t as f64 - a).max(0.0))),
            _ => None,
        };
        let vram_mb = self.vram.map(|h| self.array(h)).and_then(|v| v.into_iter().map(|x| x.1).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |m| m.max(x))))).map(|b| r1(b / (1024.0 * 1024.0)));
        Sample { t_s: r1(t_s), cores: cores.into_iter().map(|c| r1(c.1)).collect(), ram_used_mb, vram_mb }
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed once.
        unsafe { (self.api.close)(self.q) };
    }
}

/// A running sampler. Samples are kept only while [`Sampler::set_measuring`] is on.
pub struct Sampler {
    stop: Arc<AtomicBool>,
    measuring: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<(Vec<Sample>, Option<u64>)>>,
}

impl Sampler {
    pub fn start() -> Sampler {
        let stop = Arc::new(AtomicBool::new(false));
        let measuring = Arc::new(AtomicBool::new(false));
        let (s, m) = (Arc::clone(&stop), Arc::clone(&measuring));
        let handle = std::thread::spawn(move || {
            let ram_total = mbench_detect::sys::ram_mb();
            let mut samples = Vec::new();
            let Some(q) = Query::open() else { return (samples, ram_total) };
            let t0 = std::time::Instant::now();
            'outer: loop {
                // Sleep one interval in short steps so a stop is quick.
                let until = std::time::Instant::now() + INTERVAL;
                while std::time::Instant::now() < until {
                    if s.load(Ordering::SeqCst) {
                        break 'outer;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if q.collect() && m.load(Ordering::SeqCst) && samples.len() < MAX_SAMPLES {
                    samples.push(q.sample(t0.elapsed().as_secs_f64(), ram_total));
                }
            }
            (samples, ram_total)
        });
        Sampler { stop, measuring, handle: Some(handle) }
    }

    /// Record samples (a benchmark window is open) or not.
    pub fn set_measuring(&self, on: bool) {
        self.measuring.store(on, Ordering::SeqCst);
    }

    /// Stop and return the document; `None` when no sample was taken.
    pub fn finish(mut self) -> Option<Doc> {
        self.stop.store(true, Ordering::SeqCst);
        let (samples, ram) = self.handle.take()?.join().ok()?;
        (!samples.is_empty()).then(|| document(samples, ram))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: f64, cores: &[f64], ram: Option<f64>, vram: Option<f64>) -> Sample {
        Sample { t_s: t, cores: cores.to_vec(), ram_used_mb: ram, vram_mb: vram }
    }

    #[test]
    fn summary_is_exact() {
        let v = vec![s(1.0, &[10.0, 90.0], Some(8000.0), Some(4000.0)), s(2.0, &[30.0, 50.0], Some(9000.0), None)];
        let m = summarize(&v, Some(32768));
        assert_eq!((m.samples, m.cpu_avg_pct, m.cpu_busiest_core_avg_pct, m.cpu_peak_core_pct), (2, Some(45.0), Some(70.0), Some(90.0)));
        assert_eq!((m.ram_used_peak_mb, m.ram_total_mb, m.vram_peak_mb), (Some(9000.0), Some(32768), Some(4000.0)));
        let e = summarize(&[], None);
        assert_eq!((e.samples, e.cpu_avg_pct, e.ram_used_peak_mb), (0, None, None));
    }

    #[test]
    fn document_round_trips() {
        let d = document(vec![s(1.0, &[5.0], Some(1.0), None)], Some(2));
        let back: Doc = serde_json::from_str(&d.to_json()).unwrap();
        assert_eq!(back, d);
        assert_eq!(back.schema, SCHEMA);
    }

    /// The live counters: sampling while measuring yields cores and RAM on this PC.
    #[test]
    fn live_sampler_reads_this_pc() {
        let p = Sampler::start();
        p.set_measuring(true);
        std::thread::sleep(Duration::from_millis(3300));
        let d = p.finish().expect("samples");
        assert!(d.samples.len() >= 2, "{}", d.samples.len());
        assert!(!d.samples[0].cores.is_empty());
        assert!(d.summary.ram_used_peak_mb.is_some() && d.summary.cpu_avg_pct.is_some());
        // Not measuring: nothing is kept.
        let q = Sampler::start();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(q.finish().is_none());
    }
}
