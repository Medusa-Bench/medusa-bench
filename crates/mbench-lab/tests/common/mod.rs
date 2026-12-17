// SPDX-License-Identifier: GPL-3.0-or-later
//! Fake package trees for the S4 tests. Everything is written under a temp dir
//! made by the test kit; no real install is read or written.
#![allow(dead_code)]

use mbench_lab::cli::{execute, Args, Outcome};
use mbench_lab::plan::{fnv1a64, DstorageMode, Host};
use mbench_detect::fsread::sha256_bytes;
use mbench_detect::scan::HostEnv;
use mbench_detect::sys;
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub struct Fake {
    pub t: tk::TempDir,
    pub pkg: PathBuf,
    /// The fake `%LOCALAPPDATA%` (a folder inside the temp dir).
    pub la: PathBuf,
}

pub const T0: u64 = 1_790_000_000;

pub fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

pub fn container(name: &str) -> String {
    let enc: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("{enc}~{:016x}", fnv1a64(name.as_bytes()))
}

pub const SCID: &str = "00000000-0000-0000-0000-00007952987a";

pub fn save_dir(pkg: &Path, name: &str, v: u32) -> PathBuf {
    pkg.join("data").join("7952987A").join("saves").join("0009000000000001").join(SCID).join(container(name)).join(format!("v{v}"))
}

/// The acceptance-1 fake package, with `Commit: <commit>` in BUILD.txt.
pub fn fake(commit: &str) -> Fake {
    let t = tk::temp();
    let root = t.path().to_path_buf();
    let pkg = tk::mkdir(&root, "pkg");
    let la = tk::mkdir(&root, "localappdata");
    let larp = b"MZ fake larp.exe, bytes only".to_vec();
    tk::put(&pkg, "bin/larp.exe", &larp);
    tk::put(&pkg, "BUILD.txt", format!("larp v0.0.1 - Windows x64 [rc.1] (FULL)\r\nBranch: main\r\nCommit: {commit}\r\nlarp.exe SHA-256: {}\r\n", sha256_bytes(&larp)));
    tk::put(&pkg, "bin/dxgi.dll", tk::optiscaler_dll());
    tk::put(&pkg, "bin/version.dll", tk::pe_with_version(Some(&[("ProductName", "Some Other Tool")]), false));
    tk::put(&pkg, "bin/winmm.dll", b"garbage, not a PE");
    tk::put(&pkg, "bin/D3D12/D3D12Core.dll", b"fake agility core");
    tk::put(&pkg, "bin/D3D12/d3d12.dll", b"fake agility d3d12");
    tk::put(&pkg, "bin/OptiScaler.ini", "[Spoofing]\r\nDxgi=auto\r\n");
    tk::put(&pkg, "bin/fakenvapi.log", "runtime log");
    tk::put(&pkg, "user.ps1", "$env:LARP_PROMPTS = 'keys'\r\n");
    tk::put(&pkg, "mods/x.asi", "mod");
    tk::put(&pkg, "logs/play.log", "");
    tk::put(&pkg, "data/7952987A/settings.ini", "[Graphics]\r\nupscaler=dlss\r\n");
    tk::put(&pkg, "data/7952987A/storage/settings/settings.xml", "<settings/>");
    for (name, v, secs) in [("SARC0015", 1, T0), ("SARC0016", 2, T0 + 60), ("Player", 1, T0), ("SettingsProfileSettings", 1, T0)] {
        let d = save_dir(&pkg, name, v);
        tk::put(&d, "0", format!("blob of {name}"));
        tk::set_mtime(&d, at(secs));
    }
    tk::sparse(&pkg, "cache/dstorage/data.bin", 3_000_000);
    tk::sparse(&pkg, "cache/dstorage/index.bin", 1_000_000);
    tk::put(&pkg, "cache/images/c", vec![7u8; 100_000]);
    tk::sparse(&pkg, "cache/pipelines/a", 2_000_000);
    tk::sparse(&pkg, "cache/shaders/b", 1_500_000);
    Fake { t, pkg, la }
}

impl Fake {
    pub fn root(&self) -> &Path {
        self.t.path()
    }
    pub fn env(&self) -> HostEnv {
        HostEnv { local_appdata: Some(self.la.clone()), ..sys::host_env() }
    }
    pub fn lab_root(&self) -> PathBuf {
        self.root().join("lbench-lab-test")
    }
}

pub fn args(f: &Fake) -> Args {
    Args { package: Some(f.pkg.clone()), lab_root: Some(f.lab_root()), json: true, include_private: false, dstorage: DstorageMode::Snapshot }
}

pub fn gpu() -> sys::Gpu {
    sys::Gpu { name: "Fake GPU".into(), vendor_id: 0x1002, device_id: 0x1234, dedicated_vram_mb: 16384, shared_system_memory_mb: 8192, umd_version: Some("32.0.1.2".into()) }
}

/// Run the command in-process with a fake host. `free` is the fake free space.
pub fn run(f: &Fake, a: &Args, free: u64) -> Outcome {
    let env = f.env();
    let needles = sys::host_needles(&env);
    let mut fixed = sys::drive_is_fixed;
    let mut fb = move |_: &Path| Some(free);
    let mut host = Host { env, system32: PathBuf::from("C:\\Windows\\System32"), gpu: Some(gpu()), drive_is_fixed: &mut fixed, free_bytes: &mut fb, budget: Default::default() };
    execute(a, &mut host, &needles)
}

pub fn plan_json(f: &Fake, a: &Args) -> serde_json::Value {
    let o = run(f, a, u64::MAX / 2);
    assert_eq!(o.code, 0, "{}", o.stderr);
    serde_json::from_str(&o.stdout).unwrap()
}

/// `(op, src, dst)` of every op, in order.
pub fn ops(v: &serde_json::Value) -> Vec<(String, String, String)> {
    v["ops"].as_array().unwrap().iter().map(|o| (o["op"].as_str().unwrap().to_string(), o["src"].as_str().unwrap_or("").to_string(), o["dst"].as_str().unwrap_or("").to_string())).collect()
}

/// SHA-256 of every file plus `(rel path, size, mtime, attributes)`, sorted.
pub fn listing(root: &Path) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    let mut v = Vec::new();
    for p in tk::walk(root) {
        let m = std::fs::symlink_metadata(&p).unwrap();
        let sha = if m.is_file() { sha256_bytes(&std::fs::read(&p).unwrap()) } else { String::new() };
        let t = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
        v.push(format!("{}|{}|{:?}|{}|{}", p.strip_prefix(root).unwrap().display(), m.len(), t, m.file_attributes(), sha));
    }
    v.sort();
    v
}

/// "Delete" a file by moving it out of the tree (the test kit has no remove).
pub fn gone(f: &Fake, p: &Path) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = tk::mkdir(f.root(), "graveyard");
    tk::mv(p, &dir.join(format!("g{n}")));
}
