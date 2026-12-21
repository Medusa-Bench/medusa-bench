// SPDX-License-Identifier: GPL-3.0-or-later
//! Source and repo gates: SR11 write-API grep gate (replaces A#4's audit),
//! DLL-safety code audit (A#7), repo hygiene (A#9), supply chain (A#21).

use std::path::{Path, PathBuf};
use std::process::Command;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let ft = e.file_type().unwrap();
        if ft.is_dir() && !ft.is_symlink() && p.file_name().unwrap() != "target" {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn sources() -> Vec<(PathBuf, String)> {
    let mut v = Vec::new();
    rust_files(&workspace().join("crates"), &mut v);
    v.into_iter().map(|p| (p.clone(), std::fs::read_to_string(&p).unwrap())).collect()
}

fn is_testkit(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "mbench-testkit")
}

/// The one output module (R3-1): write APIs are allowed here and in the test kit only.
fn is_out_module(p: &Path) -> bool {
    let comps: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    comps.ends_with(&["mbench-detect".to_string(), "src".to_string(), "out.rs".to_string()])
}

/// SEC5-2: `mbench-detect/src/fsread.rs` may name the std open-options builder
/// (for its read-only deny-write and folder-query opens) and nothing else.
fn is_fsread(p: &Path) -> bool {
    let comps: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    comps.ends_with(&["mbench-detect".to_string(), "src".to_string(), "fsread.rs".to_string()])
}

/// V1-1 named edit (R1 SECV1-1, SECV11-2, A7): the sweep runner's two
/// writers, `mbench-sweep/src/apply.rs` (the allowlisted test-copy writer)
/// and `mbench-sweep/src/durable.rs` (marker, journal, sweep folders).
fn is_sweep_writer(p: &Path) -> bool {
    let comps: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let n = comps.len();
    n >= 3 && comps[n - 3] == "mbench-sweep" && comps[n - 2] == "src" && (comps[n - 1] == "apply.rs" || comps[n - 1] == "durable.rs")
}

/// Install wizard (R21 W2/W4): the one writer of `mbench-setup` is `src/store.rs`
/// (atomic file write, new folder, new-file copy, rename, delete of a file, delete
/// of an empty folder). Every other file of the crate, its tests included, is gated.
/// G10 named edit (process gate only): `lbench/src/clip.rs` spawns ffmpeg.
fn is_clip_module(p: &Path) -> bool {
    ends_with(p, &["mbench", "src", "clip.rs"])
}

/// T6 named edit (process gate only): `mbench/src/overlay_burn.rs` spawns ffmpeg like `clip.rs`.
fn is_overlay_burn_module(p: &Path) -> bool {
    ends_with(p, &["mbench", "src", "overlay_burn.rs"])
}

/// R31 S1 named edit (process gate only): the two icon build scripts run the
/// Windows SDK `rc.exe` to compile the shared app-icon resource into OUT_DIR.
fn is_icon_build_script(p: &Path) -> bool {
    ends_with(p, &["mbench", "build.rs"]) || ends_with(p, &["mbench-ui", "build.rs"])
}

/// Self-update named edit (SR11): the one writer of `mbench-update` is
/// `src/write.rs` (staging folder, journaled switch, update record). Every
/// other file of the crate, its tests included, is gated.
fn is_update_writer(p: &Path) -> bool {
    ends_with(p, &["mbench-update", "src", "write.rs"])
}

fn is_setup_writer(p: &Path) -> bool {
    let comps: Vec<_> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let n = comps.len();
    n >= 3 && comps[n - 3] == "mbench-setup" && comps[n - 2] == "src" && comps[n - 1] == "store.rs"
}

fn is_presentmon(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "mbench-presentmon")
}

/// Write / create / rename / delete API names. Built with `concat` so this
/// file does not match its own gate. `symlink_metadata` is a read and must not
/// match: only `symlink_file`, `symlink_dir` and `os::windows::fs::symlink` do.
fn write_patterns() -> Vec<String> {
    [
        ["Open", "Options"],
        ["File::", "create"],
        ["File::", "options"],
        ["fs::", "write"],
        ["create", "_dir"],
        ["Create", "Directory"],
        ["ren", "ame("],
        ["remove", "_"],
        ["set_", "permissions"],
        ["fs::", "copy"],
        ["io::", "copy"],
        ["hard", "_link"],
        ["symlink", "_file"],
        ["symlink", "_dir"],
        ["os::windows::fs::", "symlink"],
        ["Move", "File"],
        ["Delete", "File"],
        ["Create", "File"],
        ["Copy", "File"],
        ["Create", "HardLink"],
        ["Create", "SymbolicLink"],
        ["Replace", "File"],
        ["SetFileInformation", "ByHandle"],
        ["Write", "File"],
        ["tempfile", "::"],
    ]
    .iter()
    .map(|p| p.concat())
    .collect()
}

/// Gate violations in one source file (`path` decides the allowlist).
fn write_violations(path: &Path, text: &str) -> Vec<String> {
    if is_testkit(path) || is_out_module(path) || is_sweep_writer(path) || is_setup_writer(path) || is_update_writer(path) {
        return Vec::new();
    }
    let pats = write_patterns();
    let open_options = ["Open", "Options"].concat();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim_start().starts_with("//") {
            continue;
        }
        for pat in &pats {
            if is_fsread(path) && *pat == open_options {
                continue;
            }
            if l.contains(pat.as_str()) {
                bad.push(format!("{}:{}: {pat}", path.display(), i + 1));
            }
        }
    }
    bad
}

/// SR11: write / create / rename / delete APIs appear only in the one output
/// module (`mbench-detect/src/out.rs`) and the test kit (temp dirs only).
/// Covers src and tests of every crate.
#[test]
fn sr11_write_api_grep_gate() {
    let mut bad = Vec::new();
    for (p, text) in sources() {
        bad.extend(write_violations(&p, &text));
    }
    assert!(bad.is_empty(), "write APIs outside the output module:\n{}", bad.join("\n"));
}

/// R3-1 acceptance: the gate itself catches a deliberate violation in a
/// non-allowlisted crate, does not flag a read-only `symlink_metadata`, and
/// allows exactly the output module and the test kit.
#[test]
fn sr11_gate_probes() {
    let other = Path::new("crates/mbench-logs/src/x.rs");
    let probe = |l: &str| write_violations(other, l).len();
    assert!(probe(&["let f = File::", "options().write(true).open(p);"].concat()) >= 1);
    assert!(probe(&["Create", "DirectoryW(p);"].concat()) >= 1);
    assert!(probe(&["std::os::windows::fs::", "symlink", "_dir(a, b);"].concat()) >= 1);
    assert!(probe(&["std::fs::remove", "_dir(p);"].concat()) >= 1);
    assert_eq!(probe(&["let m = std::fs::symlink", "_metadata(p);"].concat()), 0);
    let probe_text = ["File::", "options().write(true)"].concat();
    assert!(write_violations(Path::new("crates/mbench-detect/src/out.rs"), &probe_text).is_empty());
    assert!(write_violations(Path::new("crates/mbench-testkit/src/lib.rs"), &probe_text).is_empty());
    // Not the whole crate: other files of mbench-detect are gated.
    assert!(!write_violations(Path::new("crates/mbench-detect/src/guard.rs"), &probe_text).is_empty());
    assert!(!write_violations(Path::new("crates/mbench-detect/tests/out.rs"), &probe_text).is_empty());
}

/// R31 S1: the icon build scripts are on the process allowlist only; the SR11
/// write gate still covers them and its matcher fires on them.
#[test]
fn r31_icon_build_scripts_stay_write_gated() {
    let icon_write = ["std::fs::", "write(p, b).unwrap();"].concat();
    for f in ["crates/mbench/build.rs", "crates/mbench-ui/build.rs"] {
        assert!(!write_violations(Path::new(f), &icon_write).is_empty(), "{f}");
    }
}

/// a6 (S5): the shared application manifest is embedded into the Windows
/// binaries (mbench.exe, mbench-fetch.exe, mbench-launcher.exe) and enables
/// longPathAware; elevation stays asInvoker.
#[test]
fn windows_manifests_enable_long_paths_without_elevation() {
    let rc = std::fs::read_to_string(workspace().join("crates/mbench-ui/assets/app-icon.rc")).unwrap();
    assert!(rc.lines().any(|l| l.trim() == r#"1 24 "app.manifest""#), "app-icon.rc does not embed the manifest:\n{rc}");
    let manifest = std::fs::read_to_string(workspace().join("crates/mbench-ui/assets/app.manifest")).unwrap();
    assert!(manifest.contains("<longPathAware") && manifest.contains(">true</longPathAware>"), "manifest lacks longPathAware:\n{manifest}");
    let admin = ["requireAdmin", "istrator"].concat();
    assert!(manifest.contains(r#"level="asInvoker""#) && !manifest.contains(&admin), "{manifest}");
    for b in ["crates/mbench/build.rs", "crates/mbench-ui/build.rs"] {
        let text = std::fs::read_to_string(workspace().join(b)).unwrap();
        assert!(text.contains("app.manifest") && text.contains("rerun-if-changed"), "{b} does not track the manifest");
    }
}

/// SEC5-2 content rule: fsread.rs never asks for write, append, create,
/// truncate, generic write/all, file-write, DACL or owner access (any line,
/// comments included).
fn fsread_content_violations(text: &str) -> Vec<String> {
    let pats: Vec<String> = [
        [".wr", "ite("],
        [".app", "end("],
        [".cre", "ate("],
        [".create", "_new("],
        [".trun", "cate("],
        ["GENERIC", "_WRITE"],
        ["GENERIC", "_ALL"],
        ["FILE_", "WRITE_"],
        ["FILE_APPEND", "_DATA"],
        ["WRITE", "_DAC"],
        ["WRITE", "_OWNER"],
    ]
    .iter()
    .map(|p| p.concat())
    .collect();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        for p in &pats {
            if l.contains(p.as_str()) {
                bad.push(format!("fsread.rs:{}: {p}", i + 1));
            }
        }
    }
    bad
}

#[test]
fn sec5_2_fsread_content_gate() {
    let t = std::fs::read_to_string(workspace().join("crates/mbench-detect/src/fsread.rs")).unwrap();
    assert!(t.contains(&["Open", "Options"].concat()), "fsread.rs is expected to hold the deny-write open");
    let bad = fsread_content_violations(&t);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // Probes: a write request in fsread.rs fails the content rule; the
    // open-options exemption is for fsread.rs only.
    assert!(!fsread_content_violations(&["let f = x.wr", "ite(true);"].concat()).is_empty());
    assert!(!fsread_content_violations(&["access_mode(FILE_", "WRITE_DATA)"].concat()).is_empty());
    let oo = ["let f = fs::Open", "Options::new().read(true);"].concat();
    assert!(write_violations(Path::new("crates/mbench-detect/src/fsread.rs"), &oo).is_empty());
    assert!(!write_violations(Path::new("crates/mbench-detect/src/fsread.rs"), &["File::", "create(p)"].concat()).is_empty());
    assert!(!write_violations(Path::new("crates/mbench-detect/src/guard.rs"), &oo).is_empty());
}

/// S5-14a: SR11 applies to mbench-presentmon (src and tests): probes.
#[test]
fn s5_14a_presentmon_write_probes() {
    let f = Path::new("crates/mbench-presentmon/src/locate.rs");
    let t = Path::new("crates/mbench-presentmon/tests/verify.rs");
    for probe in [["let f = File::", "create(p);"].concat(), ["Create", "FileW(p, GENERIC_READ);"].concat(), ["let o = std::fs::Open", "Options::new();"].concat()] {
        assert!(!write_violations(f, &probe).is_empty(), "{probe}");
        assert!(!write_violations(t, &probe).is_empty(), "{probe}");
    }
}

/// S5-14a / §3.2: no PATH lookup anywhere in mbench-presentmon.
fn path_lookup_violations(path: &Path, text: &str) -> Vec<String> {
    if !is_presentmon(path) {
        return Vec::new();
    }
    let pats: Vec<String> = [["Search", "Path"], ["which", "::"], ["\"PA", "TH\""]].iter().map(|p| p.concat()).collect();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
        for p in &pats {
            if l.contains(p.as_str()) {
                bad.push(format!("{}:{}: {p}", path.display(), i + 1));
            }
        }
    }
    bad
}

#[test]
fn s5_14a_no_path_lookup() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (p, text) in sources() {
        n += usize::from(is_presentmon(&p));
        bad.extend(path_lookup_violations(&p, &text));
    }
    assert!(n >= 5, "mbench-presentmon sources not found");
    assert!(bad.is_empty(), "PATH lookup in mbench-presentmon:\n{}", bad.join("\n"));
    let f = Path::new("crates/mbench-presentmon/src/locate.rs");
    assert!(!path_lookup_violations(f, &["let n = Search", "PathW(None, w!(\"PresentMon.exe\"));"].concat()).is_empty());
    assert!(!path_lookup_violations(f, &["let p = std::env::var_os(\"PA", "TH\");"].concat()).is_empty());
    assert!(!path_lookup_violations(f, &["let p = which", "::which(\"x\");"].concat()).is_empty());
    assert!(path_lookup_violations(f, "let p = env.presentmon.clone();").is_empty());
}

/// A#7: no LoadLibrary* without System32-only search or datafile flags, and
/// SetDefaultDllDirectories runs first in main, before any DXGI use.
#[test]
fn a7_dll_loading_audit() {
    for (p, text) in sources() {
        // Shipped code only: src dirs outside the test kit.
        let rel = p.strip_prefix(workspace().join("crates")).unwrap();
        if is_testkit(&p) || !rel.components().any(|c| c.as_os_str() == "src") {
            continue;
        }
        for l in text.lines().filter(|l| !l.trim_start().starts_with("//") && l.contains("LoadLibrary") && l.contains('(')) {
            if l.trim_start().starts_with("use ") {
                continue;
            }
            assert!(
                l.contains("LOAD_LIBRARY_SEARCH_SYSTEM32") || (l.contains("LOAD_LIBRARY_AS_DATAFILE") && l.contains("LOAD_LIBRARY_AS_IMAGE_RESOURCE")),
                "{}: unsafe LoadLibrary call: {l}",
                p.display()
            );
        }
    }
    let main = std::fs::read_to_string(workspace().join("crates/mbench/src/main.rs")).unwrap();
    let body = &main[main.find("fn main()").unwrap()..];
    let first_stmt = body.lines().skip(1).map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).unwrap();
    assert!(first_stmt.contains("sys::harden_dll_search()"), "first statement of main: {first_stmt}");
    let h = main.find("harden_dll_search()").unwrap();
    assert!(main.find("real_gpu(").unwrap() > h);
    let sys = std::fs::read_to_string(workspace().join("crates/mbench-detect/src/sys.rs")).unwrap();
    assert!(sys.contains("SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)"));
}

fn git(args: &[&str]) -> String {
    let o = Command::new("git").current_dir(workspace()).args(args).output().expect("git");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A#9: no remote; no real-user files committed; no personal paths or names in
/// committed files.
#[test]
fn a9_repo_hygiene() {
    // The only allowed remotes: the public organisation repo, and the user-approved private dev repo
    // (2026-12-14) that private checkouts still use; drop the second once no private checkout needs it.
    let private_dev = "github.com/turiddu25/medusa-bench";
    let remotes = git(&["remote", "-v"]);
    assert!(
        remotes.lines().all(|l| l.contains("github.com/Medusa-Bench/medusa-bench") || l.contains(private_dev)),
        "unexpected git remote: {remotes}"
    );
    let files = git(&["ls-files"]);
    for f in files.lines() {
        let name = f.rsplit('/').next().unwrap().to_lowercase();
        assert!(
            !["play.log", "user.ps1", "user.env", "settings.ini", "optiscaler.ini", "dxgi.dll", "options.ini"].contains(&name.as_str()) && !name.ends_with(".log"),
            "real-user file committed: {f}"
        );
    }
    let mut needles: Vec<String> = vec![["C:\\Games\\", "Larp\\", "main"].concat().to_lowercase(), ["C:/Games/", "Larp/", "main"].concat().to_lowercase()];
    for k in ["USERNAME", "COMPUTERNAME", "USERPROFILE"] {
        if let Some(v) = std::env::var_os(k) {
            let v = v.to_string_lossy().to_lowercase();
            if v.len() >= 3 {
                needles.push(v);
            }
        }
    }
    for f in files.lines().filter(|f| f.starts_with("crates/") || f.ends_with(".toml")) {
        let text = std::fs::read_to_string(workspace().join(f)).unwrap_or_default().to_lowercase();
        for n in &needles {
            assert!(!text.contains(n.as_str()), "{f} contains a personal literal");
        }
    }
}

/// A#21: no networking crates in the normal dependency tree; SR10: crates.io only.
#[test]
fn a21_dependency_tree() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(workspace()).args(["tree", "-e", "normal", "--locked", "--offline", "--workspace", "--prefix", "none"]).output().unwrap();
    assert!(o.status.success());
    let t = String::from_utf8_lossy(&o.stdout);
    for bad in ["hyper ", "reqwest ", "ureq ", "curl ", "tokio ", "native-tls ", "openssl "] {
        assert!(!t.lines().any(|l| l.starts_with(bad)), "network crate {bad}in tree");
    }
    let lock = std::fs::read_to_string(workspace().join("Cargo.lock")).unwrap();
    for l in lock.lines().filter(|l| l.starts_with("source = ")) {
        assert!(l.contains("registry+https://github.com/rust-lang/crates.io-index"), "non-crates.io source: {l}");
    }
}

/// SEC-F7: no `#[serde(flatten)]` or `#[serde(untagged)]` in the crates that
/// read untrusted JSON (core, stats, report) or define the runtime profile
/// schema (runtime, V1-0 G4): both defeat `deny_unknown_fields` or make the
/// accepted shape ambiguous.
fn f7_violations(text: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for l in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
        // Iterator `.flatten()` is fine; any other `flatten` / `untagged` is not.
        let attr_flatten = l.replace(".flatten(", "").contains("flatten");
        if attr_flatten || l.contains("untagged") {
            bad.push(l.to_string());
        }
    }
    bad
}

#[test]
fn sec_f7_no_flatten_or_untagged() {
    let mut files = Vec::new();
    // V1-7a named edit (SECV17-6): mbench-submit reads untrusted run.json and
    // evidence.json and defines the diagnostics schema.
    for c in ["mbench-core", "mbench-stats", "mbench-report", "mbench-runtime", "mbench-submit"] {
        rust_files(&workspace().join("crates").join(c).join("src"), &mut files);
    }
    assert!(files.len() > 10);
    assert!(files.iter().any(|f| comps(f).first().is_some_and(|c| c == "mbench-runtime")), "mbench-runtime not scanned");
    assert!(files.iter().any(|f| comps(f).first().is_some_and(|c| c == "mbench-submit")), "mbench-submit not scanned");
    for f in files {
        let t = std::fs::read_to_string(&f).unwrap();
        let bad = f7_violations(&t);
        assert!(bad.is_empty(), "{}: {}", f.display(), bad.join("\n"));
    }
    // Probes (G4): a flatten attribute in a runtime profile struct is caught;
    // an iterator `.flatten()` is not.
    assert!(!f7_violations(&["#[serde(fla", "tten)]\n    pub env: EnvSection,"].concat()).is_empty());
    assert!(!f7_violations(&["#[serde(unt", "agged)]"].concat()).is_empty());
    assert!(f7_violations("let v: Vec<_> = it.flatten().collect();").is_empty());
}

// ---------------------------------------------------------------------------
// S5-14b (plan §9 as amended by SEC5-5 / SEC5-12 / R4-A7). Every pattern list
// is built with `concat` so this file does not match its own gates.
// ---------------------------------------------------------------------------

/// Path components below the last `crates` component (the workspace itself
/// lives under a folder named `src`, which must not count).
fn comps(p: &Path) -> Vec<String> {
    let all: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match all.iter().rposition(|c| c == "crates") {
        Some(i) => all[i + 1..].to_vec(),
        None => all,
    }
}

fn ends_with(p: &Path, tail: &[&str]) -> bool {
    let c = comps(p);
    c.len() >= tail.len() && c[c.len() - tail.len()..].iter().zip(tail).all(|(a, b)| a == b)
}

/// A file under a crate's `tests` folder (integration tests run the built
/// `mbench.exe`, cargo or git).
fn is_test_file(p: &Path) -> bool {
    comps(p).iter().any(|c| c == "tests")
}

fn is_src_file(p: &Path) -> bool {
    comps(p).iter().any(|c| c == "src")
}

fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")).map(|(i, l)| (i + 1, l))
}

fn pats(v: &[[&str; 2]]) -> Vec<String> {
    v.iter().map(|p| p.concat()).collect()
}

/// Process creation: only `mbench-presentmon/src/spawn.rs`, the test kit,
/// integration-test files (they run the built exe, cargo, git) and the two
/// icon build scripts (`mbench/build.rs`, `mbench-ui/build.rs` run `rc.exe`).
/// Comment lines are skipped.
fn process_violations(path: &Path, text: &str) -> Vec<String> {
    // V1-1 named edit: the sweep runner's one process creation (the launch
    // tool in a kill-on-close Job object) lives in mbench-sweep/src/spawn.rs.
    // N6 / SECUI-3 named edit: the launcher's own process creation (mbench,
    // clip, explorer; never killed, no kill-on-close job) lives in
    // mbench-ui/src/spawn.rs and nowhere else in that crate. G10 named edit: the
    // `mbench clip` ffmpeg spawn (PATH lookup, no shell) lives in mbench/src/clip.rs.
    // R31 S1 named edit: the icon resource build scripts run rc.exe.
    // Self-update named edit: the update's one start of a hash-checked
    // program (the switch helper, the new launcher) lives in mbench-update/src/launch.rs.
    if is_testkit(path) || is_test_file(path) || ends_with(path, &["mbench-update", "src", "launch.rs"]) || ends_with(path, &["mbench-presentmon", "src", "spawn.rs"]) || ends_with(path, &["mbench-sweep", "src", "spawn.rs"]) || ends_with(path, &["mbench-ui", "src", "spawn.rs"]) || is_clip_module(path) || is_overlay_burn_module(path) || is_icon_build_script(path) {
        return Vec::new();
    }
    let ps = pats(&[["Create", "Process"], ["std::process::", "Command"], ["Command", "::new"], ["Shell", "Execute"], ["Win", "Exec"]]);
    let mut bad = Vec::new();
    for (n, l) in code_lines(text) {
        for p in &ps {
            if l.contains(p.as_str()) {
                bad.push(format!("{}:{n}: {p}", path.display()));
            }
        }
    }
    bad
}

#[test]
fn s5_14b_process_creation_only_in_spawn() {
    let mut bad = Vec::new();
    for (p, text) in sources() {
        bad.extend(process_violations(&p, &text));
    }
    assert!(bad.is_empty(), "process creation outside spawn.rs:\n{}", bad.join("\n"));
    let stats = Path::new("crates/mbench-stats/src/x.rs");
    assert!(!process_violations(stats, &["let c = std::process::", "Command::new(\"x\");"].concat()).is_empty());
    assert!(!process_violations(stats, &["let c = Command", "::new(\"x\");"].concat()).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-presentmon/src/capture.rs"), &["unsafe { Create", "ProcessW(a, b) }"].concat()).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-presentmon/src/selftest.rs"), &["Shell", "ExecuteW(None, w!(\"open\"), p);"].concat()).is_empty());
    assert!(process_violations(Path::new("crates/mbench-presentmon/src/spawn.rs"), &["let r = unsafe { Create", "ProcessW(a) };"].concat()).is_empty());
    // N6: exactly mbench-ui's spawn.rs, not its other files.
    let ui_cmd = ["let c = Command", "::new(\"x\");"].concat();
    assert!(process_violations(Path::new("crates/mbench-ui/src/spawn.rs"), &ui_cmd).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-ui/src/ui.rs"), &ui_cmd).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-ui/src/gamewin.rs"), &ui_cmd).is_empty());
    // R31 S1: only the two icon build scripts may run rc.exe; other build
    // scripts and src files named build.rs stay gated.
    assert!(process_violations(Path::new("crates/mbench/build.rs"), &ui_cmd).is_empty());
    assert!(process_violations(Path::new("crates/mbench-ui/build.rs"), &ui_cmd).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-logs/build.rs"), &ui_cmd).is_empty());
    assert!(!process_violations(Path::new("crates/mbench/src/build.rs"), &ui_cmd).is_empty());
    assert!(!process_violations(Path::new("crates/mbench-ui/src/build.rs"), &ui_cmd).is_empty());
}

/// No elevation anywhere: in no source line (comments included) and no
/// manifest. Case-insensitive.
///
/// 0.1.3 named edit: the launcher opens web pages with the shell's "open"
/// verb (explorer.exe split the approval address at `=` and opened the
/// Documents folder). In `mbench-ui/src/spawn.rs` only, exactly two lines may
/// name that API: its import, and a call whose verb is the literal "open".
/// Any other verb, form or file stays a violation (and the elevation verb is refused
/// everywhere by the first pattern).
fn elevation_violations(path: &Path, text: &str) -> Vec<String> {
    let ps: Vec<String> = pats(&[["ru", "nas"], ["Shell", "Execute"], ["restart_as", "_admin"], ["SeDebug", "Privilege"], ["AdjustToken", "Privileges"], ["requireAdmin", "istrator"]]).into_iter().map(|p| p.to_lowercase()).collect();
    let shell = ["Shell", "Execute"].concat().to_lowercase();
    let ui_spawn = ends_with(path, &["mbench-ui", "src", "spawn.rs"]);
    let open_import = ["use windows::Win32::UI::Shell::", "Shell", "ExecuteW;"].concat();
    let open_call = ["let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    let mut bad = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let l = raw.to_lowercase();
        let named = ui_spawn && (raw.trim() == open_import || raw.trim() == open_call);
        for p in &ps {
            if l.contains(p.as_str()) && !(named && *p == shell) {
                bad.push(format!("{}:{}: {p}", path.display(), i + 1));
            }
        }
    }
    bad
}

/// 0.1.3 follow-up: each named open-verb line occurs exactly once in spawn.rs,
/// and the call sits inside `fn shell_open_web`, after its `web_url_ok` check.
/// A second copy of either line, or a call anywhere else, is a violation.
fn open_verb_placement(text: &str) -> Vec<String> {
    let import = ["use windows::Win32::UI::Shell::", "Shell", "ExecuteW;"].concat();
    let call = ["let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    let lines: Vec<&str> = text.lines().collect();
    let mut bad = Vec::new();
    let imports = lines.iter().filter(|l| l.trim() == import).count();
    if imports != 1 {
        bad.push(format!("open-verb import occurs {imports} times (must be once)"));
    }
    let calls: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim() == call).map(|(i, _)| i).collect();
    if calls.len() != 1 {
        bad.push(format!("open-verb call occurs {} times (must be once)", calls.len()));
        return bad;
    }
    let c = calls[0];
    let Some(f) = lines.iter().position(|l| l.starts_with("fn shell_open_web(")) else {
        bad.push("no fn shell_open_web".to_string());
        return bad;
    };
    let end = lines[f..].iter().position(|l| *l == "}").map(|e| f + e);
    let inside = f < c && end.is_some_and(|e| c < e);
    if !inside || !lines[f..c].iter().any(|l| l.trim() == "if !web_url_ok(url) {") {
        bad.push(format!("open-verb call (line {}) is not inside fn shell_open_web after its web_url_ok check", c + 1));
    }
    bad
}

/// A minimal spawn.rs shape that passes [`open_verb_placement`], for its self-tests.
fn open_verb_sample() -> String {
    [
        "fn shell_open_web(url: &str) -> bool {\n",
        "    use windows::Win32::UI::Shell::", "Shell", "ExecuteW;\n",
        "    if !web_url_ok(url) {\n        return false;\n    }\n",
        "    unsafe {\n        let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);\n    }\n",
        "}\n",
    ]
    .concat()
}

fn open_verb_self_tests() {
    let ok = open_verb_sample();
    assert!(open_verb_placement(&ok).is_empty(), "{:?}", open_verb_placement(&ok));
    let call = ok.lines().find(|l| l.contains("let r = ")).unwrap().to_string();
    let import = ok.lines().find(|l| l.contains("use windows::Win32::UI::Shell::")).unwrap().to_string();
    // A second copy of the call, in another function or the same one, fails.
    assert!(!open_verb_placement(&format!("{ok}fn other() {{\n{call}\n}}\n")).is_empty());
    assert!(!open_verb_placement(&ok.replacen(&call, &format!("{call}\n{call}"), 1)).is_empty());
    // A second copy of the import fails.
    assert!(!open_verb_placement(&format!("{import}\n{ok}")).is_empty());
    // The call before the check, or with no check, fails.
    let check = "    if !web_url_ok(url) {\n        return false;\n    }\n";
    assert!(!open_verb_placement(&ok.replace(check, "")).is_empty());
    let moved = ok.replace(check, "").replace("    }\n}\n", &format!("    }}\n{check}}}\n"));
    assert!(!open_verb_placement(&moved).is_empty());
    // The call only outside fn shell_open_web fails.
    let outside = format!("{}fn other() {{\n{call}\n}}\n", ok.replace(&format!("{call}\n"), ""));
    assert!(!open_verb_placement(&outside).is_empty());
}

/// Manifests and build inputs: every `Cargo.toml`, `*.manifest`, `*.rc` and
/// `build.rs` in the workspace (outside `target` and `.git`).
fn manifest_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let ft = e.file_type().unwrap();
        let name = e.file_name().to_string_lossy().to_lowercase();
        if ft.is_dir() && !ft.is_symlink() && name != "target" && name != ".git" {
            manifest_files(&p, out);
        } else if name == "cargo.toml" || name == "build.rs" || name.ends_with(".manifest") || name.ends_with(".rc") {
            out.push(p);
        }
    }
}

#[test]
fn s5_14b_no_elevation() {
    let mut bad = Vec::new();
    for (p, text) in sources() {
        bad.extend(elevation_violations(&p, &text));
    }
    let mut m = Vec::new();
    manifest_files(&workspace(), &mut m);
    assert!(m.len() >= 10, "manifests not found");
    for p in m {
        bad.extend(elevation_violations(&p, &std::fs::read_to_string(&p).unwrap()));
    }
    assert!(bad.is_empty(), "elevation patterns:\n{}", bad.join("\n"));
    let f = Path::new("crates/mbench-lab/src/x.rs");
    assert!(!elevation_violations(f, &["let v = w!(\"ru", "nas\");"].concat()).is_empty());
    assert!(!elevation_violations(f, &["// uses Shell", "ExecuteW"].concat()).is_empty());
    assert!(!elevation_violations(f, &["args.push(\"--restart_as", "_admin\");"].concat()).is_empty());
    assert!(!elevation_violations(Path::new("crates/mbench/mbench.manifest"), &["<requestedExecutionLevel level=\"requireAdmin", "istrator\"/>"].concat()).is_empty());
    // 0.1.3 named edit: only the import and the "open" call, only in the launcher's spawn.rs.
    let ui = Path::new("crates/mbench-ui/src/spawn.rs");
    let import = ["    use windows::Win32::UI::Shell::", "Shell", "ExecuteW;"].concat();
    let call = ["        let r = ", "Shell", "ExecuteW(None, w!(\"open\"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);"].concat();
    assert!(elevation_violations(ui, &import).is_empty());
    assert!(elevation_violations(ui, &call).is_empty());
    assert!(!elevation_violations(ui, &call.replace("\"open\"", "\"ru\u{6e}as\"")).is_empty());
    assert!(!elevation_violations(ui, &call.replace("\"open\"", "\"edit\"")).is_empty());
    assert!(!elevation_violations(ui, &call.replace("ExecuteW(", "ExecuteExW(")).is_empty());
    assert!(!elevation_violations(ui, &["// the Shell", "ExecuteW API"].concat()).is_empty());
    assert!(!elevation_violations(Path::new("crates/mbench-ui/src/ui.rs"), &call).is_empty());
    assert!(!elevation_violations(Path::new("crates/mbench/src/spawn.rs"), &call).is_empty());
    // Each named line exactly once, the call inside shell_open_web after its check.
    let spawn: Vec<String> = sources().into_iter().filter(|(p, _)| ends_with(p, &["mbench-ui", "src", "spawn.rs"])).map(|(_, t)| t).collect();
    assert_eq!(spawn.len(), 1, "mbench-ui/src/spawn.rs not found");
    let placed = open_verb_placement(&spawn[0]);
    assert!(placed.is_empty(), "{}", placed.join("\n"));
    open_verb_self_tests();
}

/// §4.2 forbidden PresentMon flags and foreign session names: nowhere in any
/// `src` folder (comments included).
///
/// Live-numbers named edit: the stdout output flag is allowed in
/// `mbench-presentmon/src/cmd.rs` only (its one constant and `build_stdout`,
/// chosen by `cmd::stdout_mode`) and stays forbidden everywhere else. §4.2
/// gives no reason of its own for listing it; what the list protects is (a)
/// the recorder runs only the reviewed argument vector, built in one pure,
/// golden-tested place, and (b) the scored CSV lands only as
/// `<staging>\capture.csv` in the protected staging folder, with stdout
/// private and never printed (§4.3 / §4.4). Both hold: the flag can still be
/// emitted from `cmd.rs` alone, it only replaces `--output_file <csv>` in the
/// otherwise identical validated vector, and only for the pinned exe with an
/// ASCII target name; the stdout bytes go to mbench's own writer
/// (`mbench-presentmon/src/stream.rs`), which writes that same staging file
/// through `mbench_detect::out` (create-new, size cap, every existing seal,
/// ingest, promote and discard check), and to an in-process overlay queue
/// that yields numbers only. Nothing of it is printed or exported.
fn pm_flag_violations(path: &Path, text: &str) -> Vec<String> {
    if !is_src_file(path) {
        return Vec::new();
    }
    let stdout_flag = ["--output", "_stdout"].concat();
    let stdout_ok = ends_with(path, &["mbench-presentmon", "src", "cmd.rs"]);
    let ps = pats(&[
        ["--restart_as", "_admin"],
        ["--stop_existing", "_session"],
        ["--terminate_existing", "_session"],
        ["--process", "_name"],
        ["--exc", "lude"],
        ["--etl", "_file"],
        ["--output", "_stdout"],
        ["--hot", "key"],
        ["--v1", "_metrics"],
        ["--v2", "_metrics"],
        ["\"Present", "Mon\""],
        ["\"PM", "Service\""],
    ]);
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        for p in &ps {
            if stdout_ok && *p == stdout_flag {
                continue;
            }
            if l.contains(p.as_str()) {
                bad.push(format!("{}:{}: {p}", path.display(), i + 1));
            }
        }
    }
    bad
}

#[test]
fn s5_14b_forbidden_presentmon_flags() {
    let mut bad = Vec::new();
    for (p, text) in sources() {
        bad.extend(pm_flag_violations(&p, &text));
    }
    assert!(bad.is_empty(), "forbidden PresentMon flags / session names:\n{}", bad.join("\n"));
    let f = Path::new("crates/mbench-presentmon/src/cmd.rs");
    assert!(!pm_flag_violations(f, &["    \"--stop_existing", "_session\","].concat()).is_empty());
    assert!(!pm_flag_violations(f, &["    \"--restart_as", "_admin\","].concat()).is_empty());
    assert!(!pm_flag_violations(f, &["let s = SessionName(\"PM", "Service\".into());"].concat()).is_empty());
    assert!(pm_flag_violations(f, "    \"--terminate_after_timed\",").is_empty());
    // Live-numbers named edit: the stdout flag passes in cmd.rs only; every
    // other file (any crate, any other mbench-presentmon file, a file named
    // cmd.rs elsewhere) is still refused, and cmd.rs still refuses the rest.
    let stdout_line = ["pub const OUTPUT_STDOUT: &str = \"--output", "_stdout\";"].concat();
    assert!(pm_flag_violations(f, &stdout_line).is_empty());
    for other in ["crates/mbench-presentmon/src/spawn.rs", "crates/mbench-presentmon/src/capture.rs", "crates/mbench-presentmon/src/stream.rs", "crates/mbench/src/hudfeed.rs", "crates/mbench-sweep/src/pmcap.rs", "crates/mbench/src/cmd.rs"] {
        assert!(!pm_flag_violations(Path::new(other), &stdout_line).is_empty(), "{other}");
    }
    assert!(!pm_flag_violations(f, &["    \"--etl", "_file\","].concat()).is_empty());
    // The workspace's own `...\src\mbench\` prefix does not make a tests file a src file.
    let t = Path::new(r"C:\w\src\mbench\crates\mbench-testkit\tests\x.rs");
    assert!(pm_flag_violations(t, &["run(\"Present", "Mon\")"].concat()).is_empty());
    assert!(!pm_flag_violations(Path::new(r"C:\w\src\mbench\crates\mbench-testkit\src\x.rs"), &["run(\"Present", "Mon\")"].concat()).is_empty());
}

/// SEC5-5: raw ETW control only in `mbench-presentmon/src/etw.rs` (and the
/// test kit's own session helper). Comment lines are skipped.
fn etw_violations(path: &Path, text: &str) -> Vec<String> {
    if is_testkit(path) || ends_with(path, &["mbench-presentmon", "src", "etw.rs"]) {
        return Vec::new();
    }
    let ps = pats(&[["Control", "Trace"], ["Stop", "Trace"], ["QueryAll", "Traces"], ["Start", "Trace"], ["Enable", "Trace"], ["Flush", "Trace"]]);
    let mut bad = Vec::new();
    for (n, l) in code_lines(text) {
        for p in &ps {
            if l.contains(p.as_str()) {
                bad.push(format!("{}:{n}: {p}", path.display()));
            }
        }
    }
    bad
}

#[test]
fn s5_14b_etw_only_in_etw_rs() {
    let mut bad = Vec::new();
    for (p, text) in sources() {
        bad.extend(etw_violations(&p, &text));
    }
    assert!(bad.is_empty(), "raw ETW control outside etw.rs:\n{}", bad.join("\n"));
    let spawn = Path::new("crates/mbench-presentmon/src/spawn.rs");
    assert!(!etw_violations(spawn, &["    let r = unsafe { Control", "TraceW(h, name, props, EVENT_TRACE_CONTROL_STOP) };"].concat()).is_empty());
    assert!(!etw_violations(Path::new("crates/mbench/src/main.rs"), &["unsafe { Stop", "TraceW(h, n, p) };"].concat()).is_empty());
    assert!(etw_violations(spawn, "    etw::stop(&session);").is_empty());
    assert!(etw_violations(Path::new("crates/mbench-presentmon/src/etw.rs"), &["unsafe { Control", "TraceW(a, b, c, d) }"].concat()).is_empty());
}

/// S5-9: every `fn for_test` in shipped `src` sits in an item gated by
/// `#[cfg(any(test, feature = "testkit"))]` (or `#[cfg(test)]`), so release
/// builds (testkit off, SEC5-12) do not contain it.
fn ungated_test_ctors(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let needle = ["fn for", "_test"].concat();
    let gated = |idx: usize| -> bool {
        // Attributes / docs directly above line `idx`.
        let mut j = idx;
        while j > 0 {
            j -= 1;
            let l = lines[j].trim();
            if l.starts_with("///") || l.starts_with("//") || l.is_empty() {
                continue;
            }
            if l.starts_with("#[") {
                if l == ["#[cfg(any(test, feature = \"test", "kit\"))]"].concat() || l == "#[cfg(test)]" {
                    return true;
                }
                continue;
            }
            return false;
        }
        false
    };
    let mut bad = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if !l.contains(needle.as_str()) || l.trim_start().starts_with("//") {
            continue;
        }
        let ok = if !l.starts_with(' ') && !l.starts_with('\t') {
            gated(i)
        } else {
            // The enclosing top-level item (`impl …` / `mod …`) must be gated.
            (0..i).rev().find(|&k| !lines[k].is_empty() && !lines[k].starts_with([' ', '\t', '}', '/'])).is_some_and(gated)
        };
        if !ok {
            bad.push(i + 1);
        }
    }
    bad
}

#[test]
fn s5_9_test_constructor_absent_from_release() {
    let mut n = 0;
    for (p, text) in sources() {
        if is_testkit(&p) || !is_src_file(&p) {
            continue;
        }
        n += text.matches(&["fn for", "_test"].concat()).count();
        let bad = ungated_test_ctors(&text);
        assert!(bad.is_empty(), "{}: ungated test constructor at lines {bad:?}", p.display());
    }
    assert!(n >= 1, "VerifiedExe test constructor not found");
    let gate = ["#[cfg(any(test, feature = \"test", "kit\"))]"].concat();
    let f = ["fn for", "_test"].concat();
    assert!(ungated_test_ctors(&format!("{gate}\nimpl X {{\n    /// doc\n    pub {f}() {{}}\n}}\n")).is_empty());
    assert_eq!(ungated_test_ctors(&format!("impl X {{\n    pub {f}() {{}}\n}}\n")), [2]);
    assert_eq!(ungated_test_ctors(&format!("#[inline]\npub {f}() {{}}\n")), [2]);
    assert!(ungated_test_ctors(&format!("{gate}\n#[inline]\npub {f}() {{}}\n")).is_empty());
}

/// SEC5-12 matcher over `cargo tree -e features,normal` output. V1-1 named
/// edit (SECV11-D1-1, A10c): any workspace crate's `testkit` feature, not
/// only mbench-presentmon's.
fn testkit_feature_enabled(tree: &str) -> bool {
    tree.lines().any(|l| l.contains(&[" feature \"test", "kit\""].concat()))
}

fn cargo_tree_features(dir: &Path) -> String {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(dir).args(["tree", "-e", "features,normal", "-p", "mbench", "--locked", "--offline"]).output().unwrap();
    assert!(o.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// SEC5-12: the `testkit` feature of mbench-presentmon is off in the normal
/// (release) dependency tree of mbench. Probe: a temp copy of the workspace
/// whose mbench manifest enables the feature on the normal dependency makes
/// the matcher fire.
#[test]
fn sec5_12_testkit_feature_off_in_release() {
    let real = cargo_tree_features(&workspace());
    assert!(real.contains("mbench-presentmon feature \"default\""), "unexpected cargo tree format:\n{real}");
    assert!(!testkit_feature_enabled(&real), "testkit feature enabled in the normal tree");

    let t = mbench_testkit::temp();
    for f in git(&["ls-files"]).lines() {
        let rel = f.replace('/', "\\");
        let dst = t.path().join(&rel);
        mbench_testkit::mkdir(t.path(), &Path::new(&rel).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        mbench_testkit::copy(&workspace().join(&rel), &dst);
    }
    let man = Path::new("crates").join("mbench").join("Cargo.toml");
    let text = std::fs::read_to_string(t.path().join(&man)).unwrap();
    let dep = "mbench-presentmon = { version = \"0.1.0\", path = \"../mbench-presentmon\" }";
    assert_eq!(text.matches(dep).count(), 1, "mbench manifest shape changed");
    let probe = text.replace(dep, &["mbench-presentmon = { version = \"0.1.0\", path = \"../mbench-presentmon\", features = [\"test", "kit\"] }"].concat());
    mbench_testkit::put(t.path(), &man.to_string_lossy(), probe);
    let probed = cargo_tree_features(t.path());
    assert!(testkit_feature_enabled(&probed), "the gate's matcher misses an enabled testkit feature:\n{probed}");
}

/// R4-A7 (static): no `lbench-pm` folder literal (the schema names
/// `lbench-pm<word>/1` are not one) and no `%TEMP%`-derived out or staging
/// path in the S5b out / self-test / capture / CLI sources.
fn r4_a7_violations(text: &str) -> Vec<String> {
    let lit = ["lbench", "-pm"].concat();
    let temp = pats(&[["\"TE", "MP\""], ["\"T", "MP\""], ["GetTemp", "Path"], ["temp", "_dir("], ["env.te", "mp"], ["host.te", "mp"]]);
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        for (k, _) in l.match_indices(lit.as_str()) {
            if !l[k + lit.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
                bad.push(format!("{}: {lit}", i + 1));
            }
        }
        for p in &temp {
            if l.contains(p.as_str()) {
                bad.push(format!("{}: {p}", i + 1));
            }
        }
    }
    bad
}

#[test]
fn r4_a7_no_temp_out_paths() {
    for f in ["crates/mbench-detect/src/out.rs", "crates/mbench-presentmon/src/selftest.rs", "crates/mbench-presentmon/src/capture.rs", "crates/mbench/src/main.rs", "crates/mbench/src/director_run.rs"] {
        let bad = r4_a7_violations(&std::fs::read_to_string(workspace().join(f)).unwrap());
        assert!(bad.is_empty(), "{f}: {}", bad.join(", "));
    }
    assert!(!r4_a7_violations(&["let d = tmp.join(\"lbench", "-pm\");"].concat()).is_empty());
    assert!(!r4_a7_violations(&["let t = std::env::temp", "_dir();"].concat()).is_empty());
    assert!(!r4_a7_violations(&["let t = std::env::var_os(\"TE", "MP\");"].concat()).is_empty());
    assert!(r4_a7_violations(&["\"schema\": \"lbench", "-pmselftest/1\","].concat()).is_empty());
}

/// R1-3 matcher over `cargo tree -e normal -p mbench-presentmon --prefix none`:
/// a line naming the `mbench-report` package.
fn lists_mbench_report(tree: &str) -> bool {
    let pkg = ["lbench-", "report "].concat();
    tree.lines().any(|l| l.trim_start().starts_with(&pkg))
}

/// R1-3 / R5-A1: `mbench-presentmon` must not depend on `mbench-report` (a
/// crate cycle, since the report calls `fg_evidence`); its normal tree lists
/// `mbench-core` and `regex`. Probes: the matcher fires on a tree line naming
/// `mbench-report`, and not on `lbench-reporting` or on prose.
#[test]
fn r1_3_presentmon_does_not_depend_on_report() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(workspace()).args(["tree", "-e", "normal", "-p", "mbench-presentmon", "--locked", "--offline", "--prefix", "none"]).output().unwrap();
    assert!(o.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&o.stderr));
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(t.lines().any(|l| l.starts_with("mbench-core ")), "mbench-core missing:\n{t}");
    assert!(t.lines().any(|l| l.starts_with("regex ")), "regex missing:\n{t}");
    assert!(!lists_mbench_report(&t), "mbench-presentmon depends on mbench-report:\n{t}");
    assert!(lists_mbench_report(&["lbench-", "report v0.1.0 (C:\\x\\crates\\mbench-report)\n"].concat()));
    assert!(!lists_mbench_report("lbench-reporting v1.0.0\nlbench-core v0.1.0\n"));
    assert!(!lists_mbench_report("mbench-presentmon v0.1.0 (mbench-report is not here)\n"));
}

/// PLAN-S6 §9 item 1 (S6a, constraint 8, T11): `mbench-vicehook` (src and
/// tests) never loads, maps or runs anything and never writes directly
/// (its one write, the bin baseline, goes through `out.rs`). Patterns are
/// built with `concat` so this file does not match them.
fn vicehook_violations(path: &Path, text: &str) -> Vec<String> {
    if !path.components().any(|c| c.as_os_str() == "mbench-vicehook") {
        return Vec::new();
    }
    let pats = pats(&[
        ["Load", "Library"],
        ["GetProc", "Address"],
        ["Create", "Process"],
        ["Shell", "Execute"],
        ["Command", "::new"],
        ["process", "::Command"],
        ["Open", "Options"],
        ["File::", "create"],
        ["fs::", "write"],
        ["ren", "ame("],
        ["remove", "_"],
        ["fs::", "copy"],
        ["io::", "copy"],
        ["Copy", "File"],
        ["set_", "permissions"],
        ["MapView", "OfFile"],
        ["CreateFil", "eMapping"],
        ["mem", "map"],
    ]);
    let mut bad = Vec::new();
    for (i, l) in code_lines(text) {
        for p in &pats {
            if l.contains(p.as_str()) {
                bad.push(format!("{}:{}: {p}", path.display(), i + 1));
            }
        }
    }
    bad
}

#[test]
fn s6_9_1_vicehook_never_loads_runs_or_writes() {
    let mut n = 0;
    let mut bad = Vec::new();
    for (p, text) in sources() {
        if p.components().any(|c| c.as_os_str() == "mbench-vicehook") {
            n += 1;
            bad.extend(vicehook_violations(&p, &text));
        }
    }
    assert!(n >= 7, "mbench-vicehook sources not found ({n})");
    assert!(bad.is_empty(), "forbidden API in mbench-vicehook:\n{}", bad.join("\n"));
    // Probes (plan §9): `Command::new("x")` and `LoadLibraryExW` in verify.rs fire.
    let v = Path::new("crates/mbench-vicehook/src/verify.rs");
    assert!(!vicehook_violations(v, &["let c = Command", "::new(\"x\");"].concat()).is_empty());
    assert!(!vicehook_violations(v, &["let h = unsafe { Load", "LibraryExW(p, None, f) };"].concat()).is_empty());
    assert!(!vicehook_violations(Path::new("crates/mbench-vicehook/tests/state.rs"), &["std::fs::", "write(p, b)"].concat()).is_empty());
    // Comments and other crates are not in scope; a plain read is allowed.
    assert!(vicehook_violations(v, &["// Load", "Library is never called"].concat()).is_empty());
    assert!(vicehook_violations(Path::new("crates/mbench-presentmon/src/trust.rs"), &["Load", "LibraryExW(a, b, c)"].concat()).is_empty());
    assert!(vicehook_violations(v, "let b = std::fs::read(p)?;").is_empty());
}

/// `name version` of every package in a Cargo.lock text, with ` source=<s>`
/// appended when the package has a `source =` line (V1-0 G1, SECV1-0-1: a
/// registry package never matches a path member's entry).
fn lock_packages(lock: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut cur: Option<(Option<String>, Option<String>, Option<String>)> = None;
    let flush = |c: Option<(Option<String>, Option<String>, Option<String>)>, out: &mut std::collections::BTreeSet<String>| {
        if let Some((Some(n), Some(v), s)) = c {
            out.insert(match s {
                Some(s) => format!("{n} {v} source={s}"),
                None => format!("{n} {v}"),
            });
        }
    };
    for l in lock.lines() {
        if l == "[[package]]" {
            flush(cur.take(), &mut out);
            cur = Some((None, None, None));
        } else if let Some(c) = cur.as_mut() {
            if let Some(v) = l.strip_prefix("name = ") {
                c.0 = Some(v.trim_matches('"').to_string());
            } else if let Some(v) = l.strip_prefix("version = ") {
                c.1 = Some(v.trim_matches('"').to_string());
            } else if let Some(v) = l.strip_prefix("source = ") {
                c.2 = Some(v.trim_matches('"').to_string());
            }
        }
    }
    flush(cur, &mut out);
    out
}

/// The workspace members allowed to be added to the S6 base: exactly these
/// names at exactly this version, with **no** `source =` line (path members;
/// G1: no prefix match, any other version or a registry source is reported).
/// V1-1 named edit: `mbench-sweep 0.1.0` added (path member, no new registry package).
/// SC-1 named edit: `mbench-score 0.1.0` added (path member, no registry deps).
/// V1-7a named edit (PV17a-1): `mbench-submit 0.1.0` added (path member, no
/// new registry package).
/// N6 named edit: `mbench-ui 0.1.0` added (path member, no new registry package).
/// Install wizard named edit: `mbench-setup 0.1.0` added (path member, no new registry package).
/// 0.1.1 named edit: the members carry the workspace version ([`WS_VERSION`]) instead of a fixed
/// 0.1.0; the names, the no-source rule and every registry check are unchanged.
const LOCK_MEMBER_NAMES: [&str; 9] = ["mbench-vicehook", "mbench-runtime", "mbench-pack", "mbench-sweep", "mbench-submit", "mbench-score", "mbench-ui", "mbench-setup", "mbench-update"];

/// The workspace version now, and the one the S6 base lock was made at. Path packages (no
/// `source =`) of the base at [`BASE_WS_VERSION`] are compared at [`WS_VERSION`], so a version
/// bump of the workspace alone is no lock delta; a registry package is never re-versioned.
const WS_VERSION: &str = env!("CARGO_PKG_VERSION");
const BASE_WS_VERSION: &str = "0.1.0";

fn lock_members() -> Vec<String> {
    LOCK_MEMBER_NAMES.iter().map(|n| format!("{n} {WS_VERSION}")).collect()
}

/// V1-3 SECV13-7 named gate edit: the exact registry packages V1-3 adds to
/// the lock (`toml` with default features off, `parse` + `serde`, and its
/// dependencies), as `(name, version, checksum)`. Each must come from the
/// crates.io index. Captured from the resolved lock on 2026-12-11 (see the
/// V1-3 report); a missing, extra, re-versioned or re-sourced package, or a
/// checksum change, fails.
const V13_REGISTRY_ADDS: [(&str, &str, &str); 5] = [
    ("serde_spanned", "1.1.3", "9c187e0a369471c550af028cba56d4f4fa2a489ad28151ae95a4d340a2a8b782"),
    ("toml", "1.2.3+spec-1.1.0", "26b1f26e9485c1fa43ee89fe76e9f3fb9e2e52bb227f8594b4d687496b83d073"),
    ("toml_datetime", "1.1.3+spec-1.1.0", "173f25c883cd2176a2d8212155638c0a60d484a9d84546d270866f40f56b6e49"),
    ("toml_parser", "1.1.7+spec-1.1.0", "0bb28d6e049a9766c3bd91a8326e6179f5b132dec87906bb97018ef7a2f3431a"),
    ("winnow", "1.0.5", "8c3b93199df0ab874cdf0c6a94f0a0dc3423fe41f1cafb62b8bd7b1deb277aef"),
];

const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// `name version` -> checksum, for every lock package with a checksum.
fn lock_checksums(lock: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let (mut n, mut v) = (String::new(), String::new());
    for l in lock.lines() {
        if l == "[[package]]" {
            n.clear();
            v.clear();
        } else if let Some(x) = l.strip_prefix("name = ") {
            n = x.trim_matches('"').to_string();
        } else if let Some(x) = l.strip_prefix("version = ") {
            v = x.trim_matches('"').to_string();
        } else if let Some(x) = l.strip_prefix("checksum = ") {
            out.insert(format!("{n} {v}"), x.trim_matches('"').to_string());
        }
    }
    out
}

/// V1-3 lock rule: the delta against the S6 base (path members excluded)
/// must be exactly `V13_REGISTRY_ADDS` from crates.io, with their checksums.
fn v13_lock_violations(base: &str, now: &str) -> Vec<String> {
    let want: std::collections::BTreeSet<String> = V13_REGISTRY_ADDS.iter().map(|(n, v, _)| format!("added {n} {v} source={CRATES_IO}")).collect();
    let got: std::collections::BTreeSet<String> = s6_lock_delta(base, now).into_iter().collect();
    let mut bad: Vec<String> = got.difference(&want).map(|d| format!("unexpected: {d}")).collect();
    bad.extend(want.difference(&got).map(|d| format!("missing: {d}")));
    let sums = lock_checksums(now);
    for (n, v, c) in V13_REGISTRY_ADDS {
        if sums.get(&format!("{n} {v}")).map(String::as_str) != Some(c) {
            bad.push(format!("checksum: {n} {v}"));
        }
    }
    bad
}

/// Packages added to / removed from `base` in `now`, except the path members.
fn s6_lock_delta(base: &str, now: &str) -> Vec<String> {
    let a: std::collections::BTreeSet<String> = lock_packages(base)
        .into_iter()
        .map(|p| match p.strip_suffix(&format!(" {BASE_WS_VERSION}")) {
            Some(name) if !p.contains(" source=") => format!("{name} {WS_VERSION}"),
            _ => p,
        })
        .collect();
    let b = lock_packages(now);
    let members = lock_members();
    let mut d: Vec<String> = b.difference(&a).filter(|p| !members.contains(p)).map(|p| format!("added {p}")).collect();
    d.extend(a.difference(&b).map(|p| format!("removed {p}")));
    d
}

/// PLAN-S6 §9 item 4, as amended by V1-3 (SECV13-7, named edit): the
/// `Cargo.lock` package set equals the S6 base (mbench `1e3b54d`) plus the
/// path members `mbench-vicehook` (S6), `mbench-runtime` (V1-0) and
/// `mbench-pack` (V1-3), plus exactly `V13_REGISTRY_ADDS`. (A#21's
/// network-crate gate runs separately.)
#[test]
fn s6_9_4_lock_package_set_unchanged() {
    // R2 rename: the base lock still names the crates lbench-*; the rename is the only difference, so normalise those names (registry packages are untouched).
    // The base is vendored (the public repository has no history); where history exists it must equal git's copy.
    let vendored = std::fs::read_to_string(workspace().join("crates/mbench/tests/fixtures/base/cargo-lock-1e3b54d.txt")).expect("vendored base Cargo.lock");
    let hist = git(&["show", "1e3b54d:Cargo.lock"]);
    assert!(hist.is_empty() || hist == vendored, "vendored base Cargo.lock differs from git history at 1e3b54d");
    let base = vendored.replace("name = \"lbench", "name = \"mbench");
    assert!(lock_packages(&base).len() > 50, "base Cargo.lock not readable");
    let now = std::fs::read_to_string(workspace().join("Cargo.lock")).unwrap();
    for member in lock_members() {
        assert!(lock_packages(&now).contains(&member), "{member}");
    }
    let bad = v13_lock_violations(&base, &now);
    assert!(bad.is_empty(), "Cargo.lock package set differs from S6 base + V1-3's named set:\n{}", bad.join("\n"));
    // Probe: an added crate is reported (and nothing else); the members are not.
    let probe = format!("{now}\n[[package]]\nname = \"hyper\"\nversion = \"1.0.0\"\n");
    assert_eq!(v13_lock_violations(&base, &probe), ["unexpected: added hyper 1.0.0"]);
    // G1 probes (SECV1-0-1): a registry look-alike name, a registry-sourced
    // member name, and another version are each reported.
    for (name, version, source) in [("mbench-runtimex", "0.1.0", Some(CRATES_IO)), ("mbench-runtime", "0.1.0", Some(CRATES_IO)), ("mbench-vicehook", "0.1.0", Some(CRATES_IO)), ("mbench-pack", "0.1.0", Some(CRATES_IO)), ("mbench-runtime", "0.2.0", None), ("mbench-submit", "0.1.0", Some(CRATES_IO))] {
        let src = source.map(|s| format!("source = \"{s}\"\n")).unwrap_or_default();
        let probe = format!("{now}\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n{src}");
        let d = v13_lock_violations(&base, &probe);
        assert_eq!(d.len(), 1, "{name} {version} {source:?}: {d:?}");
        assert!(d[0].starts_with(&format!("unexpected: added {name} {version}")), "{d:?}");
    }
    // V1-3 probes: a re-versioned, a re-sourced and a missing named package,
    // and a changed checksum, each fail.
    let reversioned = now.replace("name = \"winnow\"\nversion = \"1.0.5\"", "name = \"winnow\"\nversion = \"1.0.6\"");
    assert!(v13_lock_violations(&base, &reversioned).iter().any(|d| d.starts_with("unexpected: added winnow 1.0.6")));
    assert!(v13_lock_violations(&base, &reversioned).iter().any(|d| d.starts_with("missing: added winnow 1.0.5")));
    let resourced = now.replace(&format!("name = \"winnow\"\nversion = \"1.0.5\"\nsource = \"{CRATES_IO}\""), "name = \"winnow\"\nversion = \"1.0.5\"\nsource = \"git+https://example.invalid/winnow\"");
    assert_ne!(resourced, now);
    assert!(!v13_lock_violations(&base, &resourced).is_empty());
    let resummed = now.replace(V13_REGISTRY_ADDS[1].2, &"0".repeat(64));
    assert_eq!(v13_lock_violations(&base, &resummed), ["checksum: toml 1.2.3+spec-1.1.0"]);
}

/// S6-12 (S6a part): DEPENDENCIES.md lists ViceHook (MIT, commit, tree, DLL
/// hash) and MinHook (BSD-2-Clause, commit, tree), states "built locally, not
/// CI" (D2), and carries the same values as `pin.rs`; it holds no build-root
/// literal (R1-22: allowed in the build record only).
#[test]
fn s6_12_dependencies_md_lists_vicehook() {
    use mbench_vicehook::pin;
    let d = std::fs::read_to_string(workspace().join("DEPENDENCIES.md")).unwrap();
    for must in [pin::VH_COMMIT, pin::VH_TREE, pin::MINHOOK_COMMIT, pin::MINHOOK_TREE, pin::NATIVE_TABLE_BLOB, &pin::hex(&pin::VH_DLL_SHA256), &pin::hex(&pin::BUILD_CMD_SHA256), "1,039,872 bytes", "MIT", "BSD-2-Clause", "CC BY 4.0", "**Built locally, not CI**"] {
        assert!(d.contains(must), "DEPENDENCIES.md lacks {must}");
    }
    for imp in pin::VH_IMPORTS {
        assert!(d.contains(&format!("`{imp}`")), "DEPENDENCIES.md lacks import {imp}");
    }
    assert!(!d.to_lowercase().contains(&["lbench", "-build"].concat()), "build-root literal in DEPENDENCIES.md");
}

/// PLAN-S6 §9 item 2 (S6b): no literal mods-folder write path. In
/// `mbench-vicehook` src and `mbench`'s `main.rs`, no code line within
/// [`MODS_WINDOW`] lines of an `out::` / `Staging` / staging call names a
/// mods folder: `larp\mods` or `larp/mods` in any spelling, the string
/// literals `"larp"` and `"mods"` together, `LOCALAPPDATA` together with
/// `larp`, or (V1-0 G2, SECV1-0-2) one of the runtime-profile accessor
/// identifiers `package_dirs`, `per_user_load_dirs`, `load_dirs`, `mfg_dirs`
/// (names fixed by the plan). Patterns are built with `concat` so this file
/// does not match.
const MODS_WINDOW: usize = 8;

fn mods_write_violations(path: &Path, text: &str) -> Vec<String> {
    let in_scope = (path.components().any(|c| c.as_os_str() == "mbench-vicehook") && path.components().any(|c| c.as_os_str() == "src")) || ends_with(path, &["mbench", "src", "main.rs"]);
    if !in_scope {
        return Vec::new();
    }
    let lines: Vec<(usize, String)> = code_lines(text).map(|(i, l)| (i, l.to_string())).collect();
    let writes = pats(&[["out", "::"], ["Stag", "ing"], ["create_", "staging"], [".prom", "ote("]]);
    let larp_q = ["\"", "larp\""].concat();
    let mods_q = ["\"", "mods\""].concat();
    let local = ["LOCAL", "APPDATA"].concat();
    let accessors = pats(&[["package", "_dirs"], ["per_user_load", "_dirs"], ["load", "_dirs"], ["mfg", "_dirs"]]);
    let mods_path = |l: &str| {
        let low = l.to_lowercase().replace("\\\\", "\\");
        low.contains(&["larp", "\\mods"].concat()) || low.contains(&["larp", "/mods"].concat())
    };
    let mut bad = Vec::new();
    for (k, (i, l)) in lines.iter().enumerate() {
        if !writes.iter().any(|w| l.contains(w.as_str())) {
            continue;
        }
        let lo = k.saturating_sub(MODS_WINDOW);
        let hi = (k + MODS_WINDOW + 1).min(lines.len());
        let win: Vec<&str> = lines[lo..hi].iter().map(|(_, s)| s.as_str()).collect();
        let joined = win.join("\n");
        let hit = win.iter().any(|w| mods_path(w))
            || (joined.contains(&larp_q) && joined.contains(&mods_q))
            || (joined.contains(&local) && joined.to_lowercase().contains("larp"))
            || accessors.iter().any(|a| joined.contains(a.as_str()));
        if hit {
            bad.push(format!("{}:{}: mods-folder path next to a write", path.display(), i + 1));
        }
    }
    bad
}

#[test]
fn s6_9_2_no_mods_folder_write_path() {
    let mut n = 0;
    let mut bad = Vec::new();
    for (p, text) in sources() {
        let v = mods_write_violations(&p, &text);
        if (p.components().any(|c| c.as_os_str() == "mbench-vicehook") && p.components().any(|c| c.as_os_str() == "src")) || ends_with(&p, &["mbench", "src", "main.rs"]) {
            n += 1;
        }
        bad.extend(v);
    }
    assert!(n >= 7, "in-scope sources not found ({n})");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // Probes: each spelling next to a staging call fires; the same text far
    // from any write, or in another crate, does not.
    let f = Path::new("crates/mbench-vicehook/src/script.rs");
    let st = ["let mut st = out::create_", "staging_protected(&d, &roots)?;"].concat();
    for p in [
        ["let d = la.join(\"larp\\\\", "mods\");"].concat(),
        ["let d = la.join(\"larp/", "mods\");"].concat(),
        ["let d = la.join(\"lar", "p\").join(\"mod", "s\");"].concat(),
        ["let d = PathBuf::from(env(\"LOCAL", "APPDATA\")).join(\"larp\");"].concat(),
    ] {
        assert_eq!(mods_write_violations(f, &format!("{p}\n{st}\n")).len(), 1, "{p}");
    }
    let far = format!("let d = la.join(\"larp\\\\mods\");\n{}{st}\n", "let x = 1;\n".repeat(MODS_WINDOW + 1));
    assert!(mods_write_violations(f, &far).is_empty());
    assert!(mods_write_violations(Path::new("crates/mbench-logs/src/x.rs"), &format!("let d = \"larp\\\\mods\";\n{st}\n")).is_empty());
    assert!(mods_write_violations(f, &format!("// larp\\mods\n{st}\n")).is_empty(), "comments are not code");
    // G2 probes: each profile accessor identifier next to a staging call fires.
    for p in [
        ["let d = profile.mods.per_user", "_load_dirs[0].path.as_str();"].concat(),
        ["let d = profile.mods.package", "_dirs[0].path.as_str();"].concat(),
        ["let d = profile.mods.load", "_dirs();"].concat(),
        ["let d = profile.mods.mfg", "_dirs[0].path.as_str();"].concat(),
    ] {
        assert_eq!(mods_write_violations(f, &format!("{p}\n{st}\n")).len(), 1, "{p}");
        let far = format!("{p}\n{}{st}\n", "let x = 1;\n".repeat(MODS_WINDOW + 1));
        assert!(mods_write_violations(f, &far).is_empty(), "{p}");
    }
}

/// The §0.1 allowlist names plus the one unusable `guide` row (§5.1).
const NATIVE_NAMES: [&str; 30] = [
    "ADD_EXPLOSION",
    "CLEAR_OVERRIDE_WEATHER",
    "CLEAR_WEATHER_TYPE_PERSIST",
    "CREATE_CAMERA",
    "CREATE_CAMERA_WITH_PARAMS",
    "DESTROY_CAM",
    "FORCE_LIGHTNING_FLASH",
    "GET_CAM_COORD",
    "GET_CAM_FOV",
    "GET_CAM_ROT",
    "GET_ENTITY_COORDS",
    "GET_FINAL_RENDERED_CAM_COORD",
    "GET_FINAL_RENDERED_CAM_FOV",
    "GET_FRAME_COUNT",
    "GET_GAME_TIMER",
    "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS",
    "IS_CAM_INTERPOLATING",
    "PAUSE_CLOCK",
    "POINT_CAM_AT_COORD",
    "RENDER_SCRIPT_CAMS",
    "SET_CAM_ACTIVE",
    "SET_CAM_ACTIVE_WITH_INTERP",
    "SET_CAM_COORD",
    "SET_CAM_FOV",
    "SET_CAM_ROT",
    "SET_CLOCK_TIME",
    "SET_ENTITY_INVINCIBLE",
    "SET_MAX_WANTED_LEVEL",
    "SET_WEATHER_TYPE",
    "_SET_WEATHER_TYPE_FROZEN",
];

/// Names in `row!(0x…, "NAME", …)` lines of a natives.rs text.
fn native_row_names(text: &str) -> Vec<String> {
    code_lines(text)
        .filter_map(|(_, l)| l.trim_start().strip_prefix("row!(0x"))
        .filter_map(|r| r.split_once(", \"").and_then(|(_, n)| n.split_once('"')).map(|(n, _)| n.to_string()))
        .collect()
}

/// PLAN-S6 §9 item 3 (S6b): `natives.rs` rows only from the §0.1 list, both
/// in the source text and in the compiled table.
#[test]
fn s6_9_3_native_rows_only_from_the_list() {
    let text = std::fs::read_to_string(workspace().join("crates").join("mbench-vicehook").join("src").join("natives.rs")).unwrap();
    let mut names = native_row_names(&text);
    names.sort();
    assert_eq!(names, NATIVE_NAMES, "natives.rs rows differ from the §0.1 list");
    let mut compiled: Vec<&str> = mbench_vicehook::natives::NATIVES.iter().map(|r| r.name).collect();
    compiled.sort();
    assert_eq!(compiled, NATIVE_NAMES);
    let usable: Vec<&str> = mbench_vicehook::natives::NATIVES.iter().filter(|r| !r.usable()).map(|r| r.name).collect();
    assert_eq!(usable, ["_SET_WEATHER_TYPE_FROZEN"]);
    // Probes: a CALL-style row and a FLOW row are caught.
    for extra in ["CALL", "FLOW"] {
        let probe = format!("{text}\n    row!(0x0000000000000001, \"{extra}\", \"\", \"\", \"corroborated\"),\n");
        let mut n = native_row_names(&probe);
        n.sort();
        assert_ne!(n, NATIVE_NAMES, "{extra} row not caught");
    }
}

/// S6-12 (S6b part): DEPENDENCIES.md carries the NativeDB subset entry
/// (CC BY 4.0 attribution, the table's ids) and the storm weather source.
#[test]
fn s6_12_dependencies_md_lists_native_subset() {
    let d = std::fs::read_to_string(workspace().join("DEPENDENCIES.md")).unwrap();
    let sec = &d[d.find("## Data: NativeDB native subset (S6b)").expect("NativeDB section")..];
    for must in [mbench_vicehook::pin::NATIVE_TABLE_BLOB, mbench_vicehook::natives::NATIVE_TABLE_SHA256, "CC BY 4.0", "ScriptHook VI", mbench_vicehook::script::STORM_WEATHER, "weather_types.inc:36"] {
        assert!(sec.contains(must), "NativeDB section lacks {must}");
    }
}

// ---------------------------------------------------------------------------
// PLAN-V1 V1-0 (as amended by R2 / SECV1-0): source gates of the portability
// refactor. A test file, a test-kit file, or an inline `#[cfg(test)] mod`
// block is test source; everything else under `crates/` is non-test source.
// ---------------------------------------------------------------------------

/// `text` with every inline `#[cfg(test)]` module (the attribute line, a
/// `mod … {` line and everything up to the closing `}` at column 0) blanked.
fn strip_test_modules(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let next_is_mod = lines.get(i + 1).is_some_and(|l| {
            let t = l.trim_start();
            (t.starts_with("mod ") || t.starts_with("pub mod ")) && t.trim_end().ends_with('{')
        });
        if lines[i].trim() == "#[cfg(test)]" && next_is_mod {
            while i < lines.len() && lines[i] != "}" {
                out.push("");
                i += 1;
            }
            out.push("");
            i += 1;
            continue;
        }
        out.push(lines[i]);
        i += 1;
    }
    out.join("\n")
}

/// Non-test source files: under some crate's `src`, outside the test kit.
fn non_test_sources() -> Vec<(PathBuf, String)> {
    sources().into_iter().filter(|(p, _)| !is_testkit(p) && !is_test_file(p) && is_src_file(p)).map(|(p, t)| (p, strip_test_modules(&t))).collect()
}

fn in_crate(p: &Path, krate: &str) -> bool {
    comps(p).first().is_some_and(|c| c == krate)
}

/// A token of Rust source: string-literal contents (normal, raw, byte) and
/// the code outside comments and literals.
struct Lexed {
    literals: Vec<(usize, String)>,
    code: String,
}

/// A small Rust lexer: line and block comments, char literals and
/// lifetimes, `"…"` with escapes, `r"…"`, `r#"…"#`, `b"…"`, `br"…"`, `br#"…"#`.
fn lex(text: &str) -> Lexed {
    let b: Vec<char> = text.chars().collect();
    let (mut i, mut line) = (0usize, 1usize);
    let mut lits = Vec::new();
    let mut code = String::new();
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            code.push('\n');
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                if b[i] == '\n' {
                    line += 1;
                    code.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            // Char literal or lifetime.
            if b.get(i + 1) == Some(&'\\') {
                i += 2;
                while i < b.len() && b[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if b.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                code.push(c);
                i += 1;
            }
            code.push(' ');
        } else if (c == 'r' || c == 'b') && (i == 0 || !ident(b[i - 1])) && {
            let mut j = i + 1;
            if c == 'b' && b.get(j) == Some(&'r') {
                j += 1;
            }
            while b.get(j) == Some(&'#') {
                j += 1;
            }
            b.get(j) == Some(&'"') && (c == 'b' || j > i + 1 || b.get(i + 1) == Some(&'"') || b.get(i + 1) == Some(&'#'))
        } {
            // Raw or byte string.
            let mut j = i + 1;
            let raw = c == 'r' || b.get(j) == Some(&'r');
            if c == 'b' && b.get(j) == Some(&'r') {
                j += 1;
            }
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            j += 1; // the opening quote
            let start_line = line;
            let mut s = String::new();
            while let Some(&ch) = b.get(j) {
                if raw {
                    if ch == '"' && (1..=hashes).all(|k| b.get(j + k) == Some(&'#')) {
                        j += 1 + hashes;
                        break;
                    }
                } else if ch == '\\' {
                    s.push(ch);
                    if let Some(&n) = b.get(j + 1) {
                        s.push(n);
                    }
                    j += 2;
                    continue;
                } else if ch == '"' {
                    j += 1;
                    break;
                }
                if ch == '\n' {
                    line += 1;
                    code.push('\n');
                }
                s.push(ch);
                j += 1;
            }
            lits.push((start_line, s));
            code.push_str("\"\"");
            i = j;
        } else if c == '"' {
            let start_line = line;
            let mut s = String::new();
            let mut j = i + 1;
            while j < b.len() && b[j] != '"' {
                if b[j] == '\\' {
                    s.push(b[j]);
                    if let Some(&n) = b.get(j + 1) {
                        if n == '\n' {
                            line += 1;
                        }
                        s.push(n);
                    }
                    j += 2;
                    continue;
                }
                if b[j] == '\n' {
                    line += 1;
                    code.push('\n');
                }
                s.push(b[j]);
                j += 1;
            }
            lits.push((start_line, s));
            code.push_str("\"\"");
            i = j + 1;
        } else {
            code.push(c);
            i += 1;
        }
    }
    Lexed { literals: lits, code }
}

/// V1-0 A3: the pre-named literal allowlist (R2.2, SECV1-0-5), keyed by file
/// (path below `crates/`) and literal text. Nothing else may be added
/// without a plan change.
const LARP_LITERAL_ALLOWLIST: [(&str, &str, &str); 6] = [
    ("mbench-detect/src/guard.rs", "larp.exe", "S1 package recognition / protected-root literal, must stay literal"),
    ("mbench-detect/src/scan.rs", "larp.exe", "S1 package recognition / protected-root literal, must stay literal"),
    ("mbench/src/main.rs", "larp.exe", "S1 package recognition / protected-root literal, must stay literal"),
    ("mbench-lab/src/render.rs", "larp.exe sha256   {}", "v0 output label; byte-identical output (A2); the label changes only with V1-7"),
    ("mbench-report/src/view.rs", "larp.exe SHA-256", "v0 output label; byte-identical output (A2); the label changes only with V1-7"),
    ("mbench-detect/src/lib.rs", "larp.exe SHA-256:", "line key of the larp package's BUILD.txt, parsed by S1 detect; byte-identical detect --json (A2)"),
];

fn rel_crates(p: &Path) -> String {
    comps(p).join("/")
}

/// Literal-gate hits in one non-test source text: `(line, literal)` of every
/// string literal starting `LARP_` (case-sensitive) or `larp.exe` (any case).
fn larp_literals(text: &str) -> Vec<(usize, String)> {
    lex(text).literals.into_iter().filter(|(_, s)| s.starts_with(&["LA", "RP_"].concat()) || s.to_lowercase().starts_with(&["larp", ".exe"].concat())).collect()
}

/// The gate over `(path, non-test text)` pairs: hits not on the allowlist,
/// and allowlist entries never hit (a stale entry fails too).
fn literal_gate(files: &[(PathBuf, String)]) -> (Vec<String>, Vec<&'static str>) {
    let mut bad = Vec::new();
    let mut used = [false; LARP_LITERAL_ALLOWLIST.len()];
    for (p, t) in files {
        if in_crate(p, "mbench-runtime") {
            continue;
        }
        let rel = rel_crates(p);
        for (n, s) in larp_literals(t) {
            match LARP_LITERAL_ALLOWLIST.iter().position(|(f, lit, _)| *f == rel && *lit == s) {
                Some(k) => used[k] = true,
                None => bad.push(format!("{rel}:{n}: {s:?}")),
            }
        }
    }
    let stale = LARP_LITERAL_ALLOWLIST.iter().zip(used).filter(|(_, u)| !u).map(|((f, _, _), _)| *f).collect();
    (bad, stale)
}

#[test]
fn v1_0_a3_larp_literal_gate() {
    let files = non_test_sources();
    assert!(files.len() > 50, "sources not found");
    let (bad, stale) = literal_gate(&files);
    assert!(bad.is_empty(), "LARP_ / larp.exe literals outside mbench-runtime:\n{}", bad.join("\n"));
    assert!(stale.is_empty(), "allowlist entries with no literal: {stale:?}");
    // Exactly the six R2.2 entries: three not owned, three owned; each has a reason.
    assert_eq!(LARP_LITERAL_ALLOWLIST.len(), 6);
    assert!(LARP_LITERAL_ALLOWLIST.iter().all(|(_, _, why)| !why.is_empty()));
    // The moved sites hold no such literal in non-test source.
    for f in ["mbench-detect/src/launchenv.rs", "mbench-lab/src/plan.rs", "mbench-lab/src/rules.rs"] {
        let (_, t) = files.iter().find(|(p, _)| rel_crates(p) == f).unwrap();
        assert!(larp_literals(t).is_empty(), "{f}");
    }
    let (_, lib) = files.iter().find(|(p, _)| rel_crates(p) == "mbench-detect/src/lib.rs").unwrap();
    assert_eq!(larp_literals(lib).iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), [["larp", ".exe SHA-256:"].concat()]);

    // Probes in mbench-lab/src/plan.rs: normal, raw and byte literals fire.
    let plan = workspace().join("crates/mbench-lab/src/plan.rs");
    let text = strip_test_modules(&std::fs::read_to_string(&plan).unwrap());
    let q = '"';
    for probe in [format!("let x = {q}LARP_X{q};"), format!("let x = r{q}LARP_X{q};"), format!("let x = b{q}LARP_X{q};"), format!("let x = r#{q}LARP_X{q}#;"), format!("let x = br{q}LARP_X{q};"), format!("let x = {q}Larp.EXE{q};")] {
        let probed = vec![(plan.clone(), format!("{text}\n{probe}\n"))];
        assert_eq!(literal_gate(&probed).0.len(), 1, "{probe}");
    }
    // A probe in a tests/ file and in an inline #[cfg(test)] module does not fire.
    let probe = format!("let x = {q}LARP_X{q};");
    let tests_file = workspace().join("crates/mbench-lab/tests/plan.rs");
    assert!(non_test_sources().iter().all(|(p, _)| *p != tests_file));
    let in_mod = strip_test_modules(&format!("fn a() {{}}\n#[cfg(test)]\nmod tests {{\n    {probe}\n}}\n"));
    assert!(larp_literals(&in_mod).is_empty());
    // Not a hit: a literal that contains but does not start with the name, a
    // lower-case target name, a char literal next to a string.
    assert!(larp_literals(&format!("let a = {q}no bin\\\\larp.exe here{q}; let b = {q}larp_gpu{q}; let c = '{q}';")).is_empty());
}

/// V1-0 A4 (SECV1-0-7/-8): no default, fallback or build script in
/// mbench-runtime; exactly one `LazyLock` reaches the embedded profile and
/// it `expect`s; no other crate parses or caches a profile.
fn runtime_fallback_violations(text: &str) -> Vec<String> {
    let ps = pats(&[["serde(", "default"], ["derive(", "Default"], ["unwrap_or", "_default"], ["unwrap_or(", "vec!"], ["unwrap_or_else(", "Vec::new"]]);
    let mut bad = Vec::new();
    for (n, l) in text.lines().enumerate() {
        for p in &ps {
            if l.contains(p.as_str()) {
                bad.push(format!("{}: {p}", n + 1));
            }
        }
        // `Default` anywhere in a derive list, not only first.
        if l.contains("derive(") && has_ident(l, &["De", "fault"].concat()) && !ps.iter().any(|p| l.contains(p.as_str())) {
            bad.push(format!("{}: derive Default", n + 1));
        }
    }
    bad
}

#[test]
fn v1_0_a4_runtime_has_no_fallback() {
    let dir = workspace().join("crates/mbench-runtime");
    let mut files = Vec::new();
    rust_files(&dir, &mut files);
    assert!(files.len() >= 3);
    let mut lazy = Vec::new();
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap();
        let bad = runtime_fallback_violations(&t);
        assert!(bad.is_empty(), "{}: {bad:?}", f.display());
        lazy.extend(t.lines().filter(|l| l.contains(&["Lazy", "Lock::new("].concat())).map(str::to_string));
    }
    assert!(!dir.join("build.rs").exists(), "mbench-runtime has a build script");
    let mut m = Vec::new();
    manifest_files(&dir, &mut m);
    assert!(m.iter().all(|p| !p.ends_with("build.rs")));
    assert_eq!(lazy.len(), 1, "{lazy:?}");
    assert!(lazy[0].contains("LARP_PROFILE_JSON") && lazy[0].contains(".expect("), "{}", lazy[0]);
    // No second parse, copy or cache of a profile outside mbench-runtime.
    for (p, t) in non_test_sources() {
        if !in_crate(&p, "mbench-runtime") {
            for needle in [["RuntimeProfile::", "parse"].concat(), ["LARP_PROFILE", "_JSON"].concat(), ["profiles/", "larp.json"].concat()] {
                assert!(!t.contains(&needle), "{}: {needle}", p.display());
            }
        }
    }
    // Probes: each banned form fires.
    for probe in [["#[serde(", "default)]"].concat(), ["#[derive(Debug, ", "Default)]"].concat(), ["x.unwrap_or", "_default()"].concat(), ["x.unwrap_or(", "vec![])"].concat(), ["x.unwrap_or_else(", "Vec::new)"].concat()] {
        assert_eq!(runtime_fallback_violations(&probe).len(), 1, "{probe}");
    }
}

/// Word-boundary search for an identifier in lexed code.
fn has_ident(code: &str, id: &str) -> bool {
    code.match_indices(id).any(|(i, _)| {
        let before = code[..i].chars().next_back();
        let after = code[i + id.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// V1-0 A6 (SECV1-0-11 a): `match_runtime`, `RUNTIME_UNPINNED` and `Match`
/// are named only inside mbench-runtime, which converts a `Match` into
/// nothing and depends on no other mbench crate.
#[test]
fn v1_0_a6_match_runtime_stays_in_mbench_runtime() {
    let names = [["match", "_runtime"].concat(), ["RUNTIME", "_UNPINNED"].concat(), ["Mat", "ch"].concat()];
    let mut seen_inside = 0;
    for (p, t) in non_test_sources() {
        let code = lex(&t).code;
        if in_crate(&p, "mbench-runtime") {
            seen_inside += usize::from(names.iter().all(|n| has_ident(&code, n)) || has_ident(&code, &names[0]));
            // No conversion out of (or into) any mbench-runtime type at all.
            let flat = code.replace(char::is_whitespace, "");
            for conv in [["implFr", "om<"].concat(), ["implIn", "to<"].concat(), ["implTryFr", "om<"].concat(), ["implTryIn", "to<"].concat()] {
                assert!(!flat.contains(&conv), "{}: {conv}", p.display());
            }
            continue;
        }
        for n in &names {
            assert!(!has_ident(&code, n), "{}: names {n}", p.display());
        }
    }
    assert!(seen_inside >= 1, "match_runtime not found in mbench-runtime");
    let man = std::fs::read_to_string(workspace().join("crates/mbench-runtime/Cargo.toml")).unwrap();
    let deps = &man[man.find("[dependencies]").unwrap()..];
    assert!(!deps.contains("mbench-"), "mbench-runtime depends on another mbench crate");
    // Probes: an outside mention fires; a word that only contains the name does not.
    assert!(has_ident(&lex("let m: mbench_runtime::Match = x;").code, &names[2]));
    assert!(!has_ident(&lex("BaselineStatus::BinBaselineMatch").code, &names[2]));
    assert!(!has_ident(&lex("// Match in a comment\nlet s = \"Match\";").code, &names[2]));
}

/// The body of `fn <name>(` in `text`, up to the next `}` at column 0.
fn fn_body<'a>(text: &'a str, name: &str) -> &'a str {
    let i = text.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("fn {name} not found"));
    let rest = &text[i..];
    &rest[..rest.find("\n}").unwrap()]
}

/// V1-0 A8 (source part): the removed consts and the literal folder names
/// are gone from non-test source, and each R2.2 call site reads the accessor.
#[test]
fn v1_0_a8_consts_removed_and_call_sites_read_the_accessor() {
    let consts = [["PROXY", "_DENYLIST"].concat(), ["PIN", "NED"].concat(), ["RC1_RUNTIME", "_ONLY"].concat(), ["HEAD_EXTRA", "_RUNTIME_ONLY"].concat(), ["HEAD", "_PLACES"].concat()];
    for (p, t) in non_test_sources() {
        let code = lex(&t).code;
        for c in &consts {
            assert!(!has_ident(&code, c), "{}: {c}", p.display());
        }
        for (_, s) in lex(&t).literals {
            assert!(s != ["LARP_PRE", "LOAD_"].concat() && s != ["LARP_", "LOG_"].concat(), "{}: {s}", p.display());
        }
    }
    let read = |f: &str| strip_test_modules(&std::fs::read_to_string(workspace().join("crates").join(f)).unwrap());
    let state = read("mbench-vicehook/src/state.rs");
    let plan = read("mbench-lab/src/plan.rs");
    let lits = |t: &str| lex(t).literals.into_iter().map(|(_, s)| s).collect::<Vec<_>>();
    let mut folder_names: Vec<String> = ["mods", "mfg", "mfg-unlocker", "larp", "darner", "root_mods", "root_bin_mods", "localappdata_larp_mods", "root_bin_mfg", "root_mfg"].iter().map(|s| s.to_string()).collect();
    folder_names.extend(["localappdata_larp_mfg", "localappdata_larp_mfg_unlocker", "localappdata_darner_mfg", "localappdata_darner_mfg_unlocker"].iter().map(|s| s.to_string()));
    let sl = lits(&state);
    for n in &folder_names {
        assert!(!sl.contains(n), "state.rs still holds {n:?}");
    }
    let pl = lits(&plan);
    let role_values = ["SEEDED", "CACHED", "FOREIGN_MODS", "larp", "dxgi.dll", "winmm.dll", "xinput1_4.dll", "d3d9.dll", "user.ps1", "user.env", "options.ini", "optiscaler.ini", "build.txt", "game-dir.txt"];
    for n in role_values {
        assert!(!pl.iter().any(|s| s == n), "plan.rs still holds {n:?}");
    }
    let rules = read("mbench-lab/src/rules.rs");
    let launchenv = read("mbench-detect/src/launchenv.rs");
    let detect = read("mbench-detect/src/lib.rs");
    for (text, f, needles) in [
        (&state, "bin_dlls", vec!["larp().proxy_slots"]),
        (&state, "read_baseline", vec!["larp().proxy_slots"]),
        (&state, "mfg_folders", vec!["larp().mods.mfg_dirs"]),
        (&state, "state", vec!["larp().mods", "mods.package_dirs", "mods.per_user_load_dirs"]),
        (&plan, "plan_slot", vec!["larp().proxy_slots", "larp().lab.pinned_files", "larp().lab.slot_exclusions"]),
        (&plan, "check_lab_root", vec!["larp().lab.root_refused_segment"]),
        (&plan, "lab_env", vec!["larp().lab.env_redirects"]),
        (&rules, "affects_blobs", vec!["mbench_runtime::larp().env", "env.prefix", "env.runtime_only_rc1", "env.runtime_only_prefixes", "env.runtime_only_head_extra", "env.places_head"]),
        (&launchenv, "launch_defaults", vec!["mbench_runtime::larp().env.launch_defaults"]),
        (&detect, "detect", vec!["mbench_runtime::larp().exe_names"]),
    ] {
        let body = fn_body(text, f);
        for n in needles {
            assert!(body.contains(n), "fn {f} does not read {n}");
        }
    }
}

// ------------------------------------------------------------------ V1-3 gates

/// Workspace `Cargo.toml` files (root and crates).
fn cargo_tomls() -> Vec<(PathBuf, String)> {
    let mut v = vec![workspace().join("Cargo.toml")];
    let mut more = Vec::new();
    manifest_files(&workspace().join("crates"), &mut more);
    v.extend(more.into_iter().filter(|p| p.file_name().is_some_and(|n| n == "Cargo.toml")));
    v.into_iter().map(|p| (p.clone(), std::fs::read_to_string(&p).unwrap())).collect()
}

/// Packages in `lock` that list `dep` among their dependencies.
fn lock_dependents(lock: &str, dep: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in lock.split("[[package]]") {
        let name = block.lines().find_map(|l| l.strip_prefix("name = ")).map(|x| x.trim_matches('"').to_string());
        let deps = block.split("dependencies = [").nth(1).map(|d| d.split(']').next().unwrap_or("").to_string()).unwrap_or_default();
        if deps.lines().any(|l| l.trim().trim_end_matches(',').trim_matches('"').split(' ').next() == Some(dep)) {
            out.extend(name);
        }
    }
    out
}

/// SECV13-7: only `mbench-pack` depends on `toml` (E3-8: profiles stay JSON),
/// with default features off; no workspace manifest names `unbounded` or
/// `preserve_order`.
#[test]
fn v1_3_toml_only_in_mbench_pack_and_no_unbounded() {
    let lock = std::fs::read_to_string(workspace().join("Cargo.lock")).unwrap();
    assert_eq!(lock_dependents(&lock, "toml"), ["mbench-pack"]);
    let probe = format!("{lock}\n[[package]]\nname = \"lbench-x\"\nversion = \"0.1.0\"\ndependencies = [\n \"toml\",\n]\n");
    assert_eq!(lock_dependents(&probe, "toml"), ["mbench-pack", "lbench-x"]);
    let mut toml_in = Vec::new();
    for (p, t) in cargo_tomls() {
        for l in t.lines() {
            let l = l.trim();
            if l.starts_with("toml ") || l.starts_with("toml=") {
                toml_in.push(rel_crates(&p));
                assert!(l.contains("default-features = false") && l.contains("version = \"=1.2.3\""), "{l}");
            }
            assert!(!l.contains("unbounded") && !l.contains("preserve_order"), "{}: {l}", p.display());
        }
    }
    assert_eq!(toml_in, ["mbench-pack/Cargo.toml"]);
}

/// SECV13-3: no workspace manifest turns overflow checks off.
#[test]
fn v1_3_no_overflow_checks_off() {
    let off = |t: &str| t.lines().any(|l| l.replace(' ', "").starts_with("overflow-checks=false"));
    for (p, t) in cargo_tomls() {
        assert!(!off(&t), "{}", p.display());
    }
    assert!(off("[profile.test]\noverflow-checks = false\n"));
}

/// SR10 / SECV13-7: every V1-3 registry package has a DEPENDENCIES.md row
/// (name, version, licence).
#[test]
fn v1_3_dependencies_md_rows() {
    let d = std::fs::read_to_string(workspace().join("DEPENDENCIES.md")).unwrap();
    for (n, v, _) in V13_REGISTRY_ADDS {
        let row = d.lines().find(|l| l.starts_with(&format!("| `{n}` |"))).unwrap_or_else(|| panic!("no DEPENDENCIES.md row for {n}"));
        let licence = if n == "winnow" { "| MIT |" } else { "| MIT OR Apache-2.0 |" };
        assert!(row.contains(v) && row.contains(licence), "{row}");
    }
}

/// SECV13-1: every `in_game` manifest entry and buffer kind carries a
/// non-empty `proof_source`; the parser refuses one that does not.
#[test]
fn v1_3_manifest_proof_source() {
    use mbench_pack::manifest::{self, Manifest, Proof};
    let m = manifest::builtin();
    assert!(m.natives.iter().filter(|e| e.proof == Proof::InGame).all(|e| !e.proof_source.trim().is_empty()));
    assert!(m.buffers.iter().filter(|b| b.proof == Proof::InGame).all(|b| !b.proof_source.trim().is_empty()));
    let bad = manifest::MANIFEST_TOML.replacen("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"  \"", 1);
    assert!(Manifest::parse(&bad).is_err());
    let cut = manifest::MANIFEST_TOML.find("[[buffer]]").unwrap();
    let bad_buf = format!("{}{}", &manifest::MANIFEST_TOML[..cut], manifest::MANIFEST_TOML[cut..].replacen("proof = \"table_only\"\nproof_source = \"\"", "proof = \"in_game\"\nproof_source = \"\"", 1));
    assert!(Manifest::parse(&bad_buf).is_err());
}

fn nonce_source_violations(text: &str) -> Vec<String> {
    let banned = ["SystemTime", "Instant", "process::id", "GetTickCount", "QueryPerformanceCounter", "Prng", "corpus", "rand::"];
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim_start().starts_with("//") {
            continue;
        }
        for b in banned {
            if l.contains(b) {
                bad.push(format!("nonce.rs:{}: {b}", i + 1));
            }
        }
    }
    bad
}

/// SECV13-11: the nonce module draws from the system CSPRNG only; it names
/// no clock, process id, counter or the corpus PRNG.
#[test]
fn v1_3_nonce_source_gate() {
    let t = std::fs::read_to_string(workspace().join("crates/mbench-pack/src/nonce.rs")).unwrap();
    assert!(t.contains("getrandom::fill(&mut buf)"));
    let bad = nonce_source_violations(&t);
    assert!(bad.is_empty(), "{bad:?}");
    for probe in ["let t = std::time::SystemTime::now();", "let n = std::process::id();", "let mut r = crate::corpus::Prng::new(1);", "let i = Instant::now();"] {
        assert!(!nonce_source_violations(probe).is_empty(), "{probe}");
    }
}

fn coord_violations(rel: &str, text: &str) -> Vec<String> {
    let allowed = rel.ends_with("/anchors.toml") || rel.contains("/paths/");
    if allowed || !rel.ends_with(".toml") {
        return Vec::new();
    }
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let code = l.split('#').next().unwrap_or("");
        let triple = code.split('[').skip(1).any(|seg| {
            let inner = seg.split(']').next().unwrap_or("");
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            parts.len() >= 2 && parts.iter().all(|x| x.parse::<f64>().is_ok())
        });
        let key = ["pos", "position", "coords", "rot_deg"].iter().any(|k| code.trim_start().starts_with(&format!("{k} ")) || code.contains(&format!(" {k} =")) || code.contains(&format!("{{ {k} =")));
        if triple || key {
            bad.push(format!("{rel}:{}", i + 1));
        }
    }
    bad
}

/// E5 as amended by SECV13-12: coordinates live only in
/// `packs/**/anchors.toml` and `packs/**/paths/*.toml`.
#[test]
fn v1_3_e5_coordinates_only_in_anchor_and_path_files() {
    let mut files = Vec::new();
    let mut stack = vec![workspace().join("packs")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    assert!(files.len() >= 8, "packs not found");
    let mut bad = Vec::new();
    for p in &files {
        let rel = p.strip_prefix(workspace()).unwrap().to_string_lossy().replace('\\', "/");
        bad.extend(coord_violations(&rel, &std::fs::read_to_string(p).unwrap()));
    }
    assert!(bad.is_empty(), "coordinates outside anchor/path files: {bad:?}");
    assert!(!coord_violations("packs/x/pack.toml", "events = [{ at_frame = 1, pos = [1.0, 2.0, 3.0] }]").is_empty());
    assert!(!coord_violations("packs/x/pack.toml", "pose = [1.5, 2.5, 3.5]").is_empty());
    assert!(coord_violations("packs/x/anchors.toml", "pos = [1.0, 2.0, 3.0]").is_empty());
    assert!(coord_violations("packs/x/paths/a.toml", "pos = [1.0, 2.0, 3.0]").is_empty());
}

// ---------------------------------------------------------------------------
// V1-1 gates (PLAN-V1 V1-1 body A7, R1 SECV1-1, SECV11, PV11, SECV11-D1).
// Pattern strings are built with `concat` where this file would otherwise
// match its own gates.
// ---------------------------------------------------------------------------

/// SR11 probes for the V1-1 named edit: apply.rs and durable.rs may use write
/// APIs; every other mbench-sweep file (src and tests) may not.
#[test]
fn v1_1_a7_write_apis_only_in_apply_durable_and_out() {
    let probe = ["let f = fs::Open", "Options::new().write(true).open(p);"].concat();
    assert!(write_violations(Path::new("crates/mbench-sweep/src/apply.rs"), &probe).is_empty());
    assert!(write_violations(Path::new("crates/mbench-sweep/src/durable.rs"), &probe).is_empty());
    // SECST-9: saveguard.rs is not an exemption (its primitives live in durable.rs).
    assert!(!write_violations(Path::new("crates/mbench-sweep/src/saveguard.rs"), &probe).is_empty());
    for f in ["crates/mbench-sweep/src/runner.rs", "crates/mbench-sweep/src/pins.rs", "crates/mbench-sweep/src/report.rs", "crates/mbench-sweep/tests/unit/run_tests.rs", "crates/mbench-sweep/src/x/apply.rs"] {
        assert!(!write_violations(Path::new(f), &probe).is_empty(), "{f}");
    }
    assert!(!write_violations(Path::new("crates/mbench-sweep/src/runner.rs"), &["std::fs::remove", "_file(p);"].concat()).is_empty());
    let n = sources().iter().filter(|(p, _)| in_crate(p, "mbench-sweep") && is_src_file(p)).count();
    assert!(n >= 10, "mbench-sweep sources not found ({n})");
}

/// Install wizard: only `mbench-setup/src/store.rs` may use write APIs; the rest of
/// the crate (lib, cli, tests) may not, and store.rs is the only writer file there.
#[test]
fn setup_write_apis_only_in_store() {
    let probe = ["let f = fs::Open", "Options::new().write(true).open(p);"].concat();
    assert!(write_violations(Path::new("crates/mbench-setup/src/store.rs"), &probe).is_empty());
    for f in ["crates/mbench-setup/src/lib.rs", "crates/mbench-setup/src/cli.rs", "crates/mbench-setup/src/tests.rs", "crates/mbench-setup/src/x/store.rs", "crates/mbench-ui/src/store.rs"] {
        assert!(!write_violations(Path::new(f), &probe).is_empty(), "{f}");
    }
    assert!(!write_violations(Path::new("crates/mbench-setup/src/lib.rs"), &["std::fs::remove", "_dir_all(p);"].concat()).is_empty());
    let n = sources().iter().filter(|(p, _)| in_crate(p, "mbench-setup") && is_src_file(p)).count();
    assert!(n >= 3, "mbench-setup sources not found ({n})");
    // Nobody deletes recursively, anywhere in the wizard.
    for (p, t) in sources() {
        if in_crate(&p, "mbench-setup") {
            assert!(!t.contains(&["remove", "_dir_all"].concat()), "{}", p.display());
        }
    }
}

/// Self-update named edits: only `mbench-update/src/write.rs` may use write
/// APIs and only `mbench-update/src/launch.rs` may start a process; every
/// other file of the crate (staging, switch, tests) stays gated.
#[test]
fn update_write_and_process_apis_only_in_their_one_file() {
    let probe = ["let f = fs::Open", "Options::new().write(true).open(p);"].concat();
    assert!(write_violations(Path::new("crates/mbench-update/src/write.rs"), &probe).is_empty());
    for f in ["crates/mbench-update/src/stage.rs", "crates/mbench-update/src/switch.rs", "crates/mbench-update/src/launch.rs", "crates/mbench-update/tests/ps_tool.rs", "crates/mbench-update/src/x/write.rs", "crates/mbench-ui/src/write.rs"] {
        assert!(!write_violations(Path::new(f), &probe).is_empty(), "{f}");
    }
    let spawn = ["let r = unsafe { Create", "ProcessW(a) };"].concat();
    assert!(process_violations(Path::new("crates/mbench-update/src/launch.rs"), &spawn).is_empty());
    for f in ["crates/mbench-update/src/stage.rs", "crates/mbench-update/src/switch.rs", "crates/mbench-update/src/write.rs", "crates/mbench-update/src/x/launch.rs"] {
        assert!(!process_violations(Path::new(f), &spawn).is_empty(), "{f}");
    }
    let n = sources().iter().filter(|(p, _)| in_crate(p, "mbench-update") && is_src_file(p)).count();
    assert!(n >= 10, "mbench-update sources not found ({n})");
}

/// The functions of `text` (`fn name(` at any indent) as (name, first line, last line).
fn fn_spans(text: &str) -> Vec<(String, usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        let t = t.strip_prefix("pub ").unwrap_or(t);
        if let Some(rest) = t.strip_prefix("fn ") {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let indent = l.len() - l.trim_start().len();
            let close = " ".repeat(indent) + "}";
            let end = (i + 1..lines.len()).find(|&k| lines[k] == close).unwrap_or(lines.len() - 1);
            out.push((name, i, end));
        }
    }
    out
}

/// A7 (R1 SECV1-1, SECV11-2, SECV11-7): inside apply.rs, write-capable calls
/// appear only in the allowlisted writer, the backup sync and the exact-name
/// stage-leftover removal; `open_verified` opens for reading only.
fn apply_scope_violations(text: &str) -> Vec<String> {
    const WRITERS: [&str; 3] = ["write_allowlisted", "sync_backup", "clear_stage_leftover"];
    let spans = fn_spans(text);
    let pats = write_patterns();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let t = l.trim_start();
        if t.starts_with("//") || t.starts_with("use ") || t.starts_with("GetFile") || t.starts_with("};") {
            continue;
        }
        if !pats.iter().any(|p| l.contains(p.as_str())) {
            continue;
        }
        let owner = spans.iter().filter(|(_, a, b)| *a <= i && i <= *b).map(|(n, _, _)| n.as_str()).next_back();
        match owner {
            Some(n) if WRITERS.contains(&n) => {}
            Some("open_verified") => {
                for w in [".wr", ".cre", ".app", ".trun", "access_"] {
                    let full = match w {
                        ".wr" => ".write(",
                        ".cre" => ".create",
                        ".app" => ".append(",
                        ".trun" => ".truncate(",
                        _ => "access_mode(",
                    };
                    if l.contains(full) {
                        bad.push(format!("apply.rs:{}: open_verified asks for write ({full})", i + 1));
                    }
                }
            }
            other => bad.push(format!("apply.rs:{}: write API outside the writer functions ({other:?})", i + 1)),
        }
    }
    bad
}

#[test]
fn v1_1_a7_apply_write_apis_only_in_the_writer_functions() {
    let t = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/apply.rs")).unwrap();
    let bad = apply_scope_violations(&t);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(t.contains("fn write_allowlisted(") && t.contains("fn sync_backup(") && t.contains("MOVEFILE_WRITE_THROUGH"));
    // Probes: a write in another function, and a write request in open_verified.
    let probe = format!("{t}\nfn helper() {{\n    let _ = std::fs::{}(p, b);\n}}\n", ["wr", "ite"].concat());
    assert_eq!(apply_scope_violations(&probe).len(), 1);
    let probe2 = t.replacen(".read(true).share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE)", ".read(true).write(true).share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE)", 1);
    assert_ne!(probe2, t);
    assert!(!apply_scope_violations(&probe2).is_empty());
}

/// SECST-9 (BUILD-LOOP D1): saveguard.rs names no write API (SR11 covers
/// it, unchanged); the raw primitives in `durable::saves_io` are named only
/// in durable.rs and saveguard.rs, and in saveguard.rs only inside the six
/// writer functions, each of which starts with `guard(`; no recursive delete
/// in either file; `read_file` opens through the deny-write reader only.
fn saveguard_scope_violations(text: &str, durable: &str, others: &[(String, String)]) -> Vec<String> {
    const WRITERS: [&str; 7] = ["make_dir", "write_new", "copy_new", "replace_file", "drop_file", "drop_empty_dir", "move_dir"];
    let io = ["saves", "_io"].concat();
    let spans = fn_spans(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut bad = write_violations(Path::new("crates/mbench-sweep/src/saveguard.rs"), text);
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("//") || t.starts_with("use ") || !l.contains(&format!("{io}::")) {
            continue;
        }
        let owner = spans.iter().filter(|(_, a, b)| *a <= i && i <= *b).map(|(n, _, _)| n.as_str()).next_back();
        if !owner.is_some_and(|n| WRITERS.contains(&n)) {
            bad.push(format!("saveguard.rs:{}: a write primitive outside the writer functions ({owner:?})", i + 1));
        }
    }
    for w in WRITERS {
        match spans.iter().find(|(n, _, _)| n == w) {
            Some((_, a, b)) => {
                let first = lines[a + 1..=*b].iter().map(|l| l.trim()).find(|l| !l.is_empty() && !l.starts_with("//")).unwrap_or("");
                if !first.starts_with("guard(") {
                    bad.push(format!("saveguard.rs: {w} does not start with guard("));
                }
            }
            None => bad.push(format!("saveguard.rs: no writer {w}")),
        }
    }
    let rec = ["remove", "_dir_all"].concat();
    for (name, t) in [("saveguard.rs", text), ("durable.rs", durable)] {
        if t.contains(&rec) {
            bad.push(format!("{name}: recursive delete"));
        }
    }
    for (rel, t) in others {
        if t.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(&io)) {
            bad.push(format!("{rel}: names the saves write primitives"));
        }
    }
    bad
}

#[test]
fn secst9_saveguard_write_primitives_only_behind_the_guard() {
    let rd = |r: &str| std::fs::read_to_string(workspace().join(r)).unwrap().replace("\r\n", "\n");
    let t = rd("crates/mbench-sweep/src/saveguard.rs");
    let d = rd("crates/mbench-sweep/src/durable.rs");
    let me = ["gates", ".rs"].concat();
    let others: Vec<(String, String)> = sources().into_iter().filter(|(p, _)| !ends_with(p, &["mbench-sweep", "src", "saveguard.rs"]) && !ends_with(p, &["mbench-sweep", "src", "durable.rs"]) && !ends_with(p, &["lbench", "tests", me.as_str()])).map(|(p, s)| (p.display().to_string(), s)).collect();
    assert!(others.len() > 50);
    let bad = saveguard_scope_violations(&t, &d, &others);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(t.contains("open_read_deny_write(") && d.contains("MOVEFILE_WRITE_THROUGH"));
    // Probes: a primitive outside a writer, a write API in saveguard.rs, a
    // recursive delete, a writer without its guard, another caller.
    let io = ["saves", "_io"].concat();
    let probe = format!("{t}\nfn helper(p: &Path) {{\n    let _ = {io}::unlink_plain(p);\n}}\n");
    assert_eq!(saveguard_scope_violations(&probe, &d, &others).len(), 1);
    let probe = format!("{t}\nfn helper(p: &Path) {{\n    let _ = std::fs::{}(p, b);\n}}\n", ["wr", "ite"].concat());
    assert!(!saveguard_scope_violations(&probe, &d, &others).is_empty());
    let probe = format!("{d}\nfn x(p: &Path) {{ let _ = std::fs::{}(p); }}\n", ["remove", "_dir_all"].concat());
    assert_eq!(saveguard_scope_violations(&t, &probe, &others).len(), 1);
    let g = "fn drop_file(t: &Target, p: &Path, zone: Zone) -> Res<()> {\n    guard(t, p, zone)?;";
    assert!(t.contains(g));
    assert_eq!(saveguard_scope_violations(&t.replacen(g, "fn drop_file(t: &Target, p: &Path, zone: Zone) -> Res<()> {\n    let _ = (t, zone);", 1), &d, &others).len(), 1);
    let mut o2 = others.clone();
    o2.push(("crates/mbench-sweep/src/runner.rs".into(), format!("use crate::durable::{io};\n")));
    assert_eq!(saveguard_scope_violations(&t, &d, &o2).len(), 1);
}

/// SECST-9: in `core` the saves target check comes first (before any
/// process, nonce or plan), the session (lock + leftover recovery) opens
/// before the nonce, the snapshot is taken before the spawn, and the
/// explicit restore runs after the spawn and before `pack-run.json`.
#[test]
fn secst9_core_order() {
    let run = std::fs::read_to_string(workspace().join("crates/mbench/src/director_run.rs")).unwrap().replace("\r\n", "\n");
    let order = |text: &str| -> Result<(), String> {
        let nt = strip_cfg_test_items(&lex(text).code);
        let a = nt.find("fn core(").ok_or("no core")?;
        let body = &nt[a..];
        let at = |p: &str| body.find(p).ok_or(format!("no {p}"));
        let chk = at("saveguard::check_target(")?;
        let open = at("saveguard::Session::open(")?;
        let snap = at(".snapshot()")?;
        let (probe, nonce, tool, restore, record) = (at("probe_step_from_cli(")?, at("new_nonce(")?, at("run_tool(")?, at(".restore()")?, at("record_run(")?);
        if !(chk < probe && probe < open && open < snap && snap < nonce && nonce < tool && tool < restore && restore < record) {
            return Err("order".into());
        }
        Ok(())
    };
    assert_eq!(order(&run), Ok(()));
    let c = "saveguard::check_target(";
    let moved = run.replacen(c, "saveguard::check_target_x(", 1);
    assert!(order(&moved).is_err());
}

/// R1 SECV1-1 gate: `check_target` (not owned, unchanged) still refuses the
/// test-copy root, `data\`, `data\<id>\`, `bin\` and `cache\`, on a fake
/// package tree and by literal path.
#[test]
fn v1_1_check_target_still_refuses_the_test_copy() {
    use mbench_detect::guard::{check_target, protected_roots};
    let host = mbench_detect::sys::host_env();
    let t = mbench_testkit::temp();
    mbench_testkit::put(t.path(), r"bin\larp.exe", b"MZ");
    mbench_testkit::mkdir(t.path(), r"data\7952987A");
    mbench_testkit::mkdir(t.path(), "cache");
    let roots = protected_roots(&host, Some(t.path()));
    for rel in ["", "data", r"data\7952987A", "bin", "cache"] {
        let p = if rel.is_empty() { t.path().to_path_buf() } else { t.path().join(rel) };
        assert!(check_target(&p, &roots).is_err(), "fake tree {rel:?} accepted");
    }
    let cfg = mbench_detect::config::load_or_default();
    let root = cfg.bench_root.as_path();
    let roots = protected_roots(&host, Some(root));
    for rel in ["", "data", r"data\7952987A", "bin", "cache"] {
        let p = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
        assert!(check_target(&p, &roots).is_err(), "literal {rel:?} accepted");
    }
}

/// PV11-3 / SECV11-3: the pins file is reached only through `include_str!`
/// in pins.rs; no non-test source names it otherwise or names the fixture
/// pins; pins.rs holds no write API.
#[test]
fn v1_1_pins_never_written_and_fixture_pins_test_only() {
    let files = non_test_sources();
    let mut namers = Vec::new();
    for (p, t) in &files {
        let lx = lex(t);
        if lx.literals.iter().any(|(_, s)| s.contains("config-baseline")) {
            namers.push(rel_crates(p));
        }
        let fixture = ["config-baseline.fix", "ture"].concat();
        let fpath = ["fixtures/", "pins"].concat();
        assert!(!lx.literals.iter().any(|(_, s)| s.contains(&fixture) || s.replace('\\', "/").contains(&fpath)), "{}", rel_crates(p));
        assert!(!lx.code.contains(&fixture), "{}", rel_crates(p));
    }
    assert_eq!(namers, ["mbench-sweep/src/pins.rs"]);
    let pins = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/pins.rs")).unwrap();
    assert!(pins.contains(r#"include_str!("../pins/config-baseline.json")"#));
    assert!(write_violations(Path::new("crates/mbench-sweep/src/pins.rs"), &pins).is_empty());
    let shipped: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(workspace().join("crates/mbench-sweep/pins/config-baseline.json")).unwrap()).unwrap();
    assert!(shipped["entries"].as_array().unwrap().iter().all(|e| e["source"].as_str().is_some_and(|s| !s.trim().is_empty())));
}

/// V1-1G G-A3 (replaces V1-1 A10's "fixed refusal" check): armgate.rs is
/// the only non-test arm-gate entry and runs the V1-P gate for arm `sweep`
/// through `decide`; `ARM_GATE_UNAVAILABLE` is gone from non-test source and
/// from run-test.ps1; no non-test source names the testkit's passing gate;
/// the production entry points take no gate argument.
#[test]
fn v1_1g_g_a3_real_gate_wired_and_no_stub() {
    let files = non_test_sources();
    let entry = ["fn arm_gate", "_check"].concat();
    let defs: Vec<String> = files.iter().filter(|(_, t)| t.contains(&entry)).map(|(p, _)| rel_crates(p)).collect();
    assert_eq!(defs, ["mbench-sweep/src/armgate.rs"]);
    let (_, a) = files.iter().find(|(p, _)| rel_crates(p) == "mbench-sweep/src/armgate.rs").unwrap();
    let body = &a[a.find(&entry).unwrap()..];
    let body = &body[..body.find("\n}").unwrap()];
    assert!(body.contains("evaluate(Arm::Sweep)"), "{body}");
    assert!(a.contains("state::state_with_embedded_gate(") && a.contains("decide_for(&r.arm_gate, arm)"));
    let stub = ["ARM_GATE_UNAV", "AILABLE"].concat();
    for (p, t) in &files {
        assert!(!t.contains(&stub), "{}", rel_crates(p));
    }
    let tool = std::fs::read_to_string(workspace().join("tools").join("run-test.ps1")).unwrap();
    assert!(!tool.contains(&stub), "run-test.ps1 still names the stub");
    let pass = ["passing_arm", "_gate"].concat();
    for (p, t) in &files {
        assert!(!t.contains(&pass), "{}", rel_crates(p));
    }
    // The production entry points take no gate argument.
    let r = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/runner.rs")).unwrap();
    for sig in ["pub fn run(ctx: &Ctx, spec_bytes: &[u8], unattended: bool)", "pub fn resume(ctx: &Ctx, spec_bytes: &[u8], run: &RunId, unattended: bool)", "pub fn capture(ctx: &Ctx)"] {
        assert!(r.contains(sig) || std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/capture.rs")).unwrap().contains(sig), "{sig}");
    }
    assert!(r.contains("crate::armgate::arm_gate_check()") && r.contains("crate::armgate::capture_gate_check()"));
}

/// V1-1G G-A5 (source gate): the masker and `MASK`, and the R1 value rule,
/// are defined only in mbench-runtime/src/ini.rs; the sweep's `MASK` is a
/// re-export and `table::value_chars_ok` a one-line delegate.
#[test]
fn v1_1g_g_a5_one_masker_one_value_rule() {
    let files = non_test_sources();
    let mut mask_defs = Vec::new();
    let mut masked_fns = Vec::new();
    let mut rule = Vec::new();
    for (p, t) in &files {
        let code = lex(t).code;
        if code.contains(&["const M", "ASK:"].concat()) {
            mask_defs.push(rel_crates(p));
        }
        if code.contains(&["fn mas", "ked(&self"].concat()) && code.contains("extend_from_slice(MASK)") {
            masked_fns.push(rel_crates(p));
        }
        if code.contains(&["!b\";#[]=\".con", "tains("].concat()) || code.contains(&["(0x21..=0x7e).con", "tains("].concat()) {
            rule.push(rel_crates(p));
        }
    }
    assert_eq!(mask_defs, ["mbench-runtime/src/ini.rs"]);
    assert_eq!(masked_fns, ["mbench-runtime/src/ini.rs"]);
    assert_eq!(rule, ["mbench-runtime/src/ini.rs"]);
    let t = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/table.rs")).unwrap();
    let body = &t[t.find("pub fn value_chars_ok(v: &str) -> bool {").unwrap()..];
    let body = &body[..body.find("\n}").unwrap() + 2];
    assert_eq!(body, "pub fn value_chars_ok(v: &str) -> bool {\n    mbench_runtime::ini::value_ok(v.as_bytes())\n}");
    let i = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/ini.rs")).unwrap();
    assert!(i.contains("pub use mbench_runtime::ini::MASK;"));
}

/// V1-1G G-A8 matcher: lines of a test source that invoke the mbench binary
/// with `sweep run`/`sweep resume` outside the refusing helper.
fn unrefused_sweep_runs(text: &str) -> Vec<usize> {
    if !text.contains("CARGO_BIN_EXE_mbench") || !text.contains("sweep") {
        return Vec::new();
    }
    let pats = ["[\"run\"", "[\"resume\"", "\"sweep\", \"run\"", "\"sweep\", \"resume\"", "arg(\"run\")", "arg(\"resume\")"];
    code_lines(text).filter(|(_, l)| pats.iter().any(|p| l.contains(p)) && !l.contains("sweep_refused(")).map(|(i, _)| i).collect()
}

/// V1-1G G-A8 (scope 5): no test can launch the game. No test source invokes
/// the binary with `sweep run`/`resume` outside `sweep_refused`; the matcher
/// fires on a probe that calls `run` with a valid spec outside the helper.
#[test]
fn v1_1g_g_a8_no_launch_from_tests() {
    let mut bad = Vec::new();
    for (p, t) in sources() {
        if comps(&p).iter().any(|c| c == "tests") {
            for l in unrefused_sweep_runs(&t) {
                bad.push(format!("{}:{l}", rel_crates(&p)));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
    let s = std::fs::read_to_string(workspace().join("crates/mbench/tests/sweep.rs")).unwrap();
    assert!(s.contains("fn sweep_refused(") && s.contains("spec::check(") && s.contains("sweep_refused(&[\"run\""));
    let probe = "fn exe() { env!(\"CARGO_BIN_EXE_mbench\"); }\nfn t() {\n    let (code, _, _) = sweep(&[\"run\", \"--unattended\"], &spec);\n}\n";
    assert_eq!(unrefused_sweep_runs(probe), [3]);
    let probe2 = "fn exe() { env!(\"CARGO_BIN_EXE_mbench\"); }\nfn t() { Command::new(exe()).args([\"sweep\", \"resume\", \"x\"]); }\n";
    assert_eq!(unrefused_sweep_runs(probe2), [2]);
    assert!(unrefused_sweep_runs("fn exe() { env!(\"CARGO_BIN_EXE_mbench\"); }\nlet x = sweep_refused(&[\"run\"], &bad); // sweep\n").is_empty());
}

/// A10a seam rule: every line of mbench-sweep src naming the injection seam
/// or a test hook sits under `#[cfg(test)]` / `#[cfg(any(test, feature =
/// "testkit"))]` (on itself or its enclosing top-level item).
fn ungated_seams(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let gate = ["#[cfg(any(test, feature = \"test", "kit\"))]"].concat();
    let ids = [["ArmGate", "Seam"].concat(), ["kill", "_after_"].concat(), ["self", ".gate"].concat(), ["gate: ", "Option"].concat(), ["gate: ", "None"].concat(), ["passing_arm", "_gate"].concat(), ["fn for", "_test"].concat()];
    let attrs_gated = |i: usize| -> bool {
        let mut j = i;
        while j > 0 {
            j -= 1;
            let l = lines[j].trim();
            if l.starts_with("//") || l.is_empty() {
                continue;
            }
            if l.starts_with("#[") {
                if l == gate || l == "#[cfg(test)]" {
                    return true;
                }
                continue;
            }
            return false;
        }
        false
    };
    let mut bad = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with("//") || !ids.iter().any(|id| l.contains(id.as_str())) {
            continue;
        }
        let top = (0..i).rev().find(|&k| !lines[k].is_empty() && !lines[k].starts_with([' ', '\t', '}', '/', '#', ')']));
        if !(attrs_gated(i) || top.is_some_and(attrs_gated)) {
            bad.push(i + 1);
        }
    }
    bad
}

#[test]
fn v1_1_a10a_arm_gate_seam_is_cfg_gated() {
    let mut n = 0;
    for (p, t) in sources() {
        if !in_crate(&p, "mbench-sweep") || !is_src_file(&p) {
            continue;
        }
        n += 1;
        let bad = ungated_seams(&t);
        assert!(bad.is_empty(), "{}: ungated seam at lines {bad:?}", p.display());
    }
    assert!(n >= 10);
    let seam = ["pub type ArmGate", "Seam = fn() -> Result<(), &'static str>;"].concat();
    let gate = ["#[cfg(any(test, feature = \"test", "kit\"))]"].concat();
    assert_eq!(ungated_seams(&format!("/// doc\n{seam}\n")), [2]);
    assert!(ungated_seams(&format!("{gate}\n{seam}\n")).is_empty());
    let field = ["pub struct Ctx {\n    pub gate: ", "Option<ArmGate", "Seam>,\n}\n"].concat();
    assert_eq!(ungated_seams(&field), [2]);
}

/// A10b (SECV11-D1-1): mbench-testkit is not in the normal graph of mbench.
#[test]
fn v1_1_a10b_testkit_not_in_the_normal_graph() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(workspace()).args(["tree", "-e", "normal", "-p", "mbench", "--locked", "--offline", "--prefix", "none"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(t.lines().any(|l| l.starts_with("mbench-sweep ")), "mbench-sweep missing:\n{t}");
    assert!(!t.lines().any(|l| l.starts_with("mbench-testkit")), "mbench-testkit in the normal graph:\n{t}");
}

/// A10c (SECV11-D1-1): no workspace crate's `testkit` feature is on in the
/// normal graph of mbench; a probe enabling `mbench-sweep/testkit` on the
/// normal dependency makes the (generalised) matcher fire.
#[test]
fn v1_1_a10c_sweep_testkit_feature_off_in_release() {
    let real = cargo_tree_features(&workspace());
    assert!(real.contains("mbench-sweep feature \"default\""), "unexpected cargo tree format:\n{real}");
    assert!(!testkit_feature_enabled(&real));
    assert!(testkit_feature_enabled(&["mbench-sweep feature \"test", "kit\"\n"].concat()));
    let t = mbench_testkit::temp();
    for f in git(&["ls-files"]).lines() {
        let rel = f.replace('/', "\\");
        mbench_testkit::mkdir(t.path(), &Path::new(&rel).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        mbench_testkit::copy(&workspace().join(&rel), &t.path().join(&rel));
    }
    let man = Path::new("crates").join("mbench").join("Cargo.toml");
    let text = std::fs::read_to_string(t.path().join(&man)).unwrap();
    let dep = "mbench-sweep = { version = \"0.1.0\", path = \"../mbench-sweep\" }";
    assert_eq!(text.matches(dep).count(), 1, "mbench manifest shape changed");
    let probe = text.replace(dep, &["mbench-sweep = { version = \"0.1.0\", path = \"../mbench-sweep\", features = [\"test", "kit\"] }"].concat());
    mbench_testkit::put(t.path(), &man.to_string_lossy(), probe);
    let probed = cargo_tree_features(t.path());
    assert!(testkit_feature_enabled(&probed), "the matcher misses mbench-sweep/testkit:\n{probed}");
}

/// SECV11 build acceptance: the production test root, marker path and pins
/// come only from compiled-in constants; nothing on the CLI or in the env
/// overrides them.
#[test]
fn v1_1_compiled_in_places_not_overridable() {
    for (p, t) in non_test_sources() {
        if !in_crate(&p, "mbench-sweep") {
            continue;
        }
        let code = lex(&t).code;
        for bad in [["var", "_os("].concat(), ["env::", "var("].concat(), ["env::", "args"].concat(), ["Command", "Line"].concat()] {
            assert!(!code.contains(&bad), "{}: {bad}", rel_crates(&p));
        }
    }
    let main = std::fs::read_to_string(workspace().join("crates/mbench/src/main.rs")).unwrap();
    let s = &main[main.find("enum SweepCmd").unwrap()..];
    let s = &s[..s.find("\n}").unwrap()];
    for f in ["root", "runs", "marker", "pins", "package", "tool", "allowlist", "table"] {
        assert!(!s.contains(&format!("{f}:")), "sweep CLI field {f}");
    }
    assert!(s.contains("spec: PathBuf") && s.contains("run_id: String"));
}

/// V1-P A4: no code path writes the test-copy pins file. The file name
/// appears in exactly one non-comment source line (its `include_str!` in
/// `mbench-runtime/src/pins.rs`); the two V1-P modules hold no write API
/// (the SR11 gate covers every crate; this pins it to them by name), and
/// the capture verb's code prints and never writes.
#[test]
fn v1p_a4_no_code_path_writes_the_pins_file() {
    let name = ["larp-testcopy", "-pins.json"].concat();
    let mut hits = Vec::new();
    for (p, text) in sources() {
        for (i, l) in text.lines().enumerate() {
            if !l.trim_start().starts_with("//") && l.contains(&name) {
                hits.push(format!("{}:{}", p.display(), i + 1));
            }
        }
    }
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(hits[0].replace('\\', "/").contains("mbench-runtime/src/pins.rs"), "{hits:?}");
    let pins = std::fs::read_to_string(workspace().join("crates/mbench-runtime/src/pins.rs")).unwrap();
    assert!(pins.contains(&format!("include_str!(\"../profiles/{name}\")")));
    for f in ["crates/mbench-runtime/src/pins.rs", "crates/mbench-vicehook/src/manifest.rs"] {
        let p = workspace().join(f);
        let bad = write_violations(&p, &std::fs::read_to_string(&p).unwrap());
        assert!(bad.is_empty(), "{bad:?}");
    }
    // The capture verb: its function body calls `emit` (stdout/stderr) and no writer.
    let main = std::fs::read_to_string(workspace().join("crates/mbench/src/main.rs")).unwrap();
    let body = &main[main.find("fn run_vh_pins_capture(").expect("capture verb")..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(write_violations(Path::new("main.rs"), body).is_empty());
    for w in ["write_baseline", "create_staging", "promote(", "out::"] {
        assert!(!body.contains(w), "{w} in the capture verb");
    }
}

/// SECV17-11 (V1-7a named edit): field names and field types that would carry
/// a position, coordinate or rotation, in one source text.
fn position_field_violations(rel: &str, text: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let code = lex(text).code;
    for (n, l) in code.lines().enumerate() {
        let t = l.trim_start();
        let t = t.strip_prefix("pub(crate) ").or_else(|| t.strip_prefix("pub ")).unwrap_or(t);
        let ident: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let rest = &t[ident.len()..];
        let is_field = !ident.is_empty() && rest.trim_start().starts_with(':') && !rest.trim_start().starts_with("::") && !["let", "fn", "const", "static", "type", "use", "impl", "where"].contains(&ident.as_str());
        let lower = ident.to_ascii_lowercase();
        if is_field && (["pos", "position", "coords"].contains(&lower.as_str()) || lower.starts_with("rot")) {
            bad.push(format!("{rel}:{}: field {ident}", n + 1));
        }
        let flat: String = l.chars().filter(|c| !c.is_whitespace()).collect();
        for ty in [["[f32;", "3]"].concat(), ["[f64;", "3]"].concat(), ["(f32,f32,", "f32)"].concat(), ["(f64,f64,", "f64)"].concat(), ["(Finite,Finite,", "Finite)"].concat(), ["[Finite;", "3]"].concat()] {
            if flat.contains(&ty) {
                bad.push(format!("{rel}:{}: type {ty}", n + 1));
            }
        }
    }
    bad
}

/// SECV17-11 (V1-7a named edit): no type in the run/2, evidence, diagnostics
/// or v2 share schema has a `pos`/`position`/`coords`/`rot*` field or a
/// 3-float array or tuple. Scanned: `mbench-core/src/run2.rs` (v2 blocks and
/// evidence), `mbench-report/src/run.rs` (`RunDoc2`), `mbench-report/src/
/// share.rs` (LB2 types) and every file under `mbench-submit/src`
/// (diagnostics). Positive probes (a planted field or type in a copy of the
/// text is flagged) and the negative probe (the real tree is clean).
#[test]
fn v1_7_no_position_fields_in_outputs() {
    let mut files = vec![
        workspace().join("crates/mbench-core/src/run2.rs"),
        workspace().join("crates/mbench-report/src/run.rs"),
        workspace().join("crates/mbench-report/src/share.rs"),
    ];
    let before = files.len();
    rust_files(&workspace().join("crates/mbench-submit/src"), &mut files);
    assert!(files.len() >= before + 2, "mbench-submit sources not found");
    let mut texts = Vec::new();
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap_or_else(|_| panic!("{} missing", f.display()));
        let rel = rel_crates(f);
        let bad = position_field_violations(&rel, &t);
        assert!(bad.is_empty(), "position-like fields in output types:\n{}", bad.join("\n"));
        texts.push((rel, t));
    }
    // Positive probes: each planted form in a copy of a real file is flagged.
    let (rel, run2) = texts.iter().find(|(r, _)| r == "mbench-core/src/run2.rs").unwrap();
    let anchor = "pub struct EvidenceWindow {\n";
    assert!(run2.contains(anchor));
    for plant in [
        ["    pub p", "os: u32,\n"].concat(),
        ["    pub posi", "tion: u32,\n"].concat(),
        ["    co", "ords: u32,\n"].concat(),
        ["    pub rot", "_x: f64,\n"].concat(),
        ["    pub at: [f64", "; 3],\n"].concat(),
        ["    pub at: (f32, f32", ", f32),\n"].concat(),
    ] {
        let probed = run2.replacen(anchor, &format!("{anchor}{plant}"), 1);
        assert_eq!(position_field_violations(rel, &probed).len(), 1, "{plant}");
    }
    // Not a hit: names that only contain the words, 2-arrays, paths.
    assert!(position_field_violations("x", "    pub scene_position_label: u32,\n    pub ci95: Option<[Finite; 2]>,\n    report_class: AbsentOnly,\n    let pos: u32 = 1;\n").is_empty());
}

// ---------------------------------------------------------------------------
// V1-4 gates (PLAN-V1 V1-4, SECV14, PV14-1, PV14-2, PV14-5, PV14-8, PV14-9):
// exactly the enumerated list 1-8. Pattern strings that would match an
// earlier gate in this file are built with `concat`.
// ---------------------------------------------------------------------------

/// The Director's non-test C sources: `director/*.c|h` (not `gen/`, not `tests/`).
fn director_c_sources() -> Vec<(String, String)> {
    let dir = workspace().join("director");
    let mut v: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "c" || x == "h"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
        .collect();
    v.sort();
    assert!(v.len() >= 8 && v.iter().any(|(n, _)| n == "director.c") && v.iter().any(|(n, _)| n == "backend_vicehook.c"), "director sources not found");
    v
}

/// C source with comments, string literals and char literals blanked
/// (newlines kept, so line numbers stay).
fn c_code(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                if b[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
            out.push(' ');
        } else if c == '"' || c == '\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            out.push_str(if c == '"' { "\"\"" } else { "' '" });
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The text between the `(` at `open` and its matching `)`.
fn paren_arg(code: &str, open: usize) -> &str {
    let mut depth = 0;
    for (k, ch) in code[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &code[open + 1..open + k];
                }
            }
            _ => {}
        }
    }
    &code[open + 1..]
}

/// The first argument of an argument list (up to a `,` at depth 0).
fn first_arg(args: &str) -> &str {
    let mut depth = 0;
    for (k, ch) in args.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => return args[..k].trim(),
            _ => {}
        }
    }
    args.trim()
}

/// Occurrences of `name(` at an identifier boundary in C code: (offset of
/// the `(`, whether the word before it is a type, i.e. a definition or a
/// declaration).
fn c_calls(code: &str, name: &str) -> Vec<(usize, bool)> {
    let pat = format!("{name}(");
    code.match_indices(&pat)
        .filter_map(|(i, _)| {
            if code[..i].chars().next_back().is_some_and(ident_char) {
                return None;
            }
            let head = code[..i].trim_end();
            let prev: String = head.chars().rev().take_while(|c| ident_char(*c)).collect::<Vec<_>>().into_iter().rev().collect();
            let decl = ["int", "void", "uint64_t", "BOOL", "APIENTRY", "VH_API"].contains(&prev.as_str()) || head.ends_with('*');
            Some((i + name.len(), decl))
        })
        .collect()
}

/// The body `{…}` of the C function definition `name(`.
fn c_fn_body<'a>(code: &'a str, name: &str) -> Option<&'a str> {
    for (open, decl) in c_calls(code, name) {
        if !decl {
            continue;
        }
        let close = open + paren_arg(code, open).len() + 1;
        let rest = &code[close + 1..];
        let t = rest.trim_start();
        if !t.starts_with('{') {
            continue;
        }
        let start = close + 1 + (rest.len() - t.len());
        let mut depth = 0;
        for (k, ch) in code[start..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&code[start + 1..start + k]);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Gate 1 (SECV14-2): no integer literal with more than 8 hex digits and no
/// decimal literal above `u32::MAX` in the Director's own sources; every
/// native id reaches `nativeInit` from a generated `LB_DN_*` constant or a
/// decoded record's `native_id`. BUILD-DECISION: the B1 shim's one
/// `nativeInit(id)` forwards the id of its only caller chain, `call()` in
/// director.c (through the hook table), whose every call site is checked.
fn director_id_violations(name: &str, text: &str) -> Vec<String> {
    let code = c_code(text);
    let b: Vec<char> = code.chars().collect();
    let mut bad = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start_ok = i == 0 || !(ident_char(b[i - 1]) || b[i - 1] == '.');
        if b[i].is_ascii_digit() && start_ok {
            let line = b[..i].iter().filter(|c| **c == '\n').count() + 1;
            if b[i] == '0' && matches!(b.get(i + 1), Some('x') | Some('X')) {
                let mut j = i + 2;
                while j < b.len() && b[j].is_ascii_hexdigit() {
                    j += 1;
                }
                if j - (i + 2) > 8 {
                    bad.push(format!("{name}:{line}: hex literal with {} digits", j - i - 2));
                }
                i = j;
            } else {
                let mut j = i;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                let digits: String = b[i..j].iter().collect();
                if digits.len() > 10 || digits.parse::<u64>().unwrap() > u64::from(u32::MAX) {
                    bad.push(format!("{name}:{line}: decimal literal above u32::MAX"));
                }
                i = j;
            }
            while i < b.len() && ident_char(b[i]) {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    let native_init = ["native", "Init"].concat();
    let inits = c_calls(&code, &native_init);
    for (open, decl) in &inits {
        let arg = paren_arg(&code, *open).trim().to_string();
        let ok = (name == "vh_sdk.h" && *decl && arg == "uint64_t id") || (name == "backend_vicehook.c" && !*decl && arg == "id" && c_fn_body(&code, "vh_native_call").is_some_and(|f| f.contains(&format!("{native_init}(id)"))));
        if !ok {
            bad.push(format!("{name}: {native_init}({arg})"));
        }
    }
    if name == "backend_vicehook.c" && inits.len() != 1 {
        bad.push(format!("{name}: {} {native_init} calls", inits.len()));
    }
    for (open, _) in c_calls(&code, "native_call") {
        let arg = first_arg(paren_arg(&code, open));
        let in_call = name == "director.c" && c_fn_body(&code, "call").is_some_and(|f| f.contains("native_call(id,"));
        if !(in_call && arg == "id") {
            bad.push(format!("{name}: native_call({arg}, ...)"));
        }
    }
    if name == "director.c" {
        for (open, decl) in c_calls(&code, "call") {
            let arg = first_arg(paren_arg(&code, open));
            let generated = arg.len() > 6 && arg.starts_with("LB_DN_") && arg[6..].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            let record = arg.ends_with(".native_id") || arg.ends_with("->native_id");
            if !(decl || generated || record) {
                bad.push(format!("{name}: call({arg}, ...)"));
            }
        }
    }
    bad
}

#[test]
fn v1_4_gate1_director_id_literals_and_native_init() {
    let files = director_c_sources();
    let mut bad = Vec::new();
    for (n, t) in &files {
        bad.extend(director_id_violations(n, t));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let get = |n: &str| files.iter().find(|(f, _)| f == n).unwrap().1.clone();
    let director = get("director.c");
    let backend = get("backend_vicehook.c");
    // Positive probes: a planted 16-hex literal; a decimal above u32::MAX.
    let anchor = "static lb_d D;";
    assert!(director.contains(anchor));
    let p1 = director.replacen(anchor, &format!("{anchor}\nstatic const uint64_t X = 0x6471F11F{}ull;", "F69D8A77"), 1);
    assert!(!director_id_violations("director.c", &p1).is_empty());
    let p1b = director.replacen(anchor, &format!("{anchor}\nstatic const uint64_t Y = 72390012{};", "34567"), 1);
    assert!(!director_id_violations("director.c", &p1b).is_empty());
    // Positive probes: a literal nativeInit argument in the shim; a literal id at a call site.
    let ni = ["native", "Init(id);"].concat();
    assert!(backend.contains(&ni));
    let p2 = backend.replacen(&ni, &["native", "Init(0x1234);"].concat(), 1);
    assert!(!director_id_violations("backend_vicehook.c", &p2).is_empty());
    let p3 = director.replacen("call(LB_DN_GAME_TIMER,", "call(0x5820,", 1);
    assert_ne!(p3, director);
    assert!(!director_id_violations("director.c", &p3).is_empty());
    // Negative probe: hex in a comment or a string, an 8-digit hex, a float.
    assert!(director_id_violations("x.c", "/* 0x6471F11FF69D8A77 */ const char *s = \"0123456789abcdef\"; unsigned c = 0xEDB88320u; float f = 50.0f;\n").is_empty());
}

/// Gate 2 (SECV14-1 d): the `DLL_PROCESS_DETACH` branch is empty (comments
/// only: no `CloseHandle`, `ReleaseMutex` or native call), and no Director
/// source releases a mutex.
fn detach_violations(text: &str) -> Vec<String> {
    let code = c_code(text);
    let key = "DLL_PROCESS_DETACH";
    let mut bad = Vec::new();
    let hits: Vec<usize> = code.match_indices(key).map(|(i, _)| i).collect();
    if hits.len() != 1 {
        bad.push(format!("{key} named {} times", hits.len()));
        return bad;
    }
    let rest = &code[hits[0]..];
    let Some(open) = rest.find('{') else { return vec!["no branch".into()] };
    let Some(close) = rest[open..].find('}') else { return vec!["no branch end".into()] };
    let body = &rest[open + 1..open + close];
    if !body.trim().is_empty() || rest[..open].contains(';') {
        bad.push(format!("{key} branch is not empty: {}", body.trim()));
    }
    let release = ["Release", "Mutex"].concat();
    if code.contains(&release) {
        bad.push(release);
    }
    bad
}

#[test]
fn v1_4_gate2_dll_process_detach_does_nothing() {
    let backend = std::fs::read_to_string(workspace().join("director/backend_vicehook.c")).unwrap();
    assert!(detach_violations(&backend).is_empty(), "{:?}", detach_violations(&backend));
    for f in director_c_sources() {
        assert!(!c_code(&f.1).contains(&["Release", "Mutex"].concat()), "{}", f.0);
    }
    let anchor = "if (reason == DLL_PROCESS_DETACH) {";
    assert!(backend.contains(anchor));
    for plant in ["CloseHandle(h);", "ReleaseMutex(m);", "lb_director_step();"] {
        let p = backend.replacen(anchor, &format!("{anchor}\n        {plant}"), 1);
        assert!(!detach_violations(&p).is_empty(), "{plant}");
    }
}

/// Gate 3 (SECV14-12): `DllMain` calls only `scriptRegister`; the DLL entry
/// calls only `__security_init_cookie` and `DllMain`. No file I/O, env read,
/// mutex or event call, hashing or native call runs under the loader lock.
fn dllmain_violations(text: &str) -> Vec<String> {
    let code = c_code(text);
    let mut bad = Vec::new();
    for (f, allowed) in [("DllMain", &["scriptRegister"][..]), ("lb_dll_entry", &["__security_init_cookie", "DllMain"][..])] {
        let Some(body) = c_fn_body(&code, f) else {
            bad.push(format!("{f} not found"));
            continue;
        };
        let b: Vec<char> = body.chars().collect();
        let mut i = 0;
        while i < b.len() {
            if ident_char(b[i]) && (i == 0 || !ident_char(b[i - 1])) {
                let j = (i..b.len()).find(|&k| !ident_char(b[k])).unwrap_or(b.len());
                let id: String = b[i..j].iter().collect();
                let next = b[j..].iter().find(|c| !c.is_whitespace());
                if next == Some(&'(') && !["if", "while", "for", "switch", "return", "sizeof"].contains(&id.as_str()) && !allowed.contains(&id.as_str()) {
                    bad.push(format!("{f} calls {id}"));
                }
                i = j;
            } else {
                i += 1;
            }
        }
        for banned in [["Create", "FileW"].concat(), "GetEnvironmentVariableW".to_string(), "CreateMutexW".to_string(), "CreateEventW".to_string(), "lb_sha256".to_string(), "native".to_string()] {
            if body.contains(banned.as_str()) {
                bad.push(format!("{f} names {banned}"));
            }
        }
    }
    bad
}

#[test]
fn v1_4_gate3_dllmain_body() {
    let backend = std::fs::read_to_string(workspace().join("director/backend_vicehook.c")).unwrap();
    assert!(dllmain_violations(&backend).is_empty(), "{:?}", dllmain_violations(&backend));
    let anchor = "        scriptRegister(module, script_main);";
    assert!(backend.contains(anchor));
    for plant in [["Create", "FileW(L\"x\", 0, 0, NULL, 0, 0, NULL);"].concat(), "GetEnvironmentVariableW(L\"X\", b, 8);".to_string(), "CreateMutexW(NULL, FALSE, L\"m\");".to_string(), "lb_sha256(p, 1, d);".to_string(), "nativeExists(1);".to_string(), "lb_director_step();".to_string()] {
        let p = backend.replacen(anchor, &format!("{anchor}\n        {plant}"), 1);
        assert!(!dllmain_violations(&p).is_empty(), "{plant}");
    }
}

/// Gate 4 (V4-2): no static or global holds a named-object (arm event,
/// marker, mutex) handle. Only `os_win.c` names `HANDLE`; its file-scope
/// handles are the two file handles `LOG_FILE` and `IMAGE_FILE`; no
/// function-local `static HANDLE`; `OpenEventW` only in `os_event_exists`,
/// which closes the handle it opened.
fn handle_violations(name: &str, text: &str) -> Vec<String> {
    let code = c_code(text);
    let mut bad = Vec::new();
    if name != "os_win.c" {
        if has_ident(&code, "HANDLE") {
            bad.push(format!("{name}: HANDLE"));
        }
        if code.contains("OpenEventW") {
            bad.push(format!("{name}: OpenEventW"));
        }
        return bad;
    }
    let mut depth = 0i32;
    for (n, l) in code.lines().enumerate() {
        let t = l.trim();
        if has_ident(t, "HANDLE") {
            let file_scope = depth == 0 && !t.contains('(');
            if file_scope && !(t == "static HANDLE LOG_FILE = INVALID_HANDLE_VALUE;" || t == "static HANDLE IMAGE_FILE = INVALID_HANDLE_VALUE;") {
                bad.push(format!("{name}:{}: file-scope HANDLE", n + 1));
            }
            if depth > 0 && t.starts_with("static") {
                bad.push(format!("{name}:{}: static HANDLE", n + 1));
            }
        }
        depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
    }
    let opens = code.matches("OpenEventW(").count();
    let body = c_fn_body(&code, "os_event_exists").unwrap_or("");
    if opens != 1 || !body.contains("HANDLE h = OpenEventW(") || !body.contains("CloseHandle(h);") {
        bad.push(format!("{name}: OpenEventW outside os_event_exists or not closed"));
    }
    bad
}

#[test]
fn v1_4_gate4_no_static_arm_event_handle() {
    let files = director_c_sources();
    let mut bad = Vec::new();
    for (n, t) in &files {
        bad.extend(handle_violations(n, t));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let os = &files.iter().find(|(n, _)| n == "os_win.c").unwrap().1;
    let director = &files.iter().find(|(n, _)| n == "director.c").unwrap().1;
    let anchor = "static HANDLE IMAGE_FILE = INVALID_HANDLE_VALUE;";
    assert!(os.contains(anchor));
    assert!(!handle_violations("os_win.c", &os.replacen(anchor, &format!("{anchor}\nstatic HANDLE ARM_EVENT = NULL;"), 1)).is_empty());
    let close = "    CloseHandle(h);\n    return 1;";
    assert!(os.contains(close));
    assert!(!handle_violations("os_win.c", &os.replacen(close, "    return 1;", 1)).is_empty());
    assert!(!handle_violations("director.c", &director.replacen("static lb_d D;", "static lb_d D;\nHANDLE armed;", 1)).is_empty());
    let f = "static int os_event_exists(const wchar_t *name)\n{";
    assert!(os.contains(f));
    assert!(!handle_violations("os_win.c", &os.replacen(f, &format!("{f}\n    static HANDLE keep;"), 1)).is_empty());
}

/// Gate 6 (PV14-1): the temp plan goes through `mbench_detect::out` only:
/// `director_run.rs` names no write API, calls `create_staging_protected`
/// and `discard`, and never `promote`.
fn temp_plan_violations(text: &str) -> Vec<String> {
    let p = workspace().join("crates/mbench/src/director_run.rs");
    let mut bad = write_violations(&p, text);
    let code = lex(text).code;
    if !code.contains("create_staging_protected(") {
        bad.push("no create_staging_protected".into());
    }
    if !code.contains(".discard()") {
        bad.push("no discard".into());
    }
    if has_ident(&code, "promote") {
        bad.push("promote".into());
    }
    bad
}

#[test]
fn v1_4_temp_plan_via_out() {
    let t = std::fs::read_to_string(workspace().join("crates/mbench/src/director_run.rs")).unwrap();
    assert!(temp_plan_violations(&t).is_empty(), "{:?}", temp_plan_violations(&t));
    let anchor = "let plan_path = st.staging_dir().join(\"plan.lbplan\");";
    assert!(t.contains(anchor));
    assert!(!temp_plan_violations(&t.replacen(anchor, &format!("{anchor}\n    let _ = st.promote(&plan_dir);"), 1)).is_empty());
    assert!(!temp_plan_violations(&t.replacen(anchor, &format!("{anchor}\n    std::{}(&plan_path, b\"x\").ok();", ["fs::", "write"].concat()), 1)).is_empty());
}

/// Rust code with every `#[cfg(test)]` item removed: the attribute (and any
/// further attributes) and the next item, up to its matching `}` for a
/// block item, else up to the next `;` or `,` at depth 0. Works on lexed
/// code (no comments or string contents). Newlines are kept.
fn strip_cfg_test_items(code: &str) -> String {
    let b: Vec<char> = code.chars().collect();
    let attr: Vec<char> = "#[cfg(test)]".chars().collect();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(&attr) {
            let mut j = i + attr.len();
            loop {
                while j < b.len() && b[j].is_whitespace() {
                    j += 1;
                }
                if b.get(j) == Some(&'#') && b.get(j + 1) == Some(&'[') {
                    let mut d = 0;
                    while j < b.len() {
                        if b[j] == '[' {
                            d += 1;
                        } else if b[j] == ']' {
                            d -= 1;
                            if d == 0 {
                                j += 1;
                                break;
                            }
                        }
                        j += 1;
                    }
                } else {
                    break;
                }
            }
            let mut depth = 0i32;
            while j < b.len() {
                match b[j] {
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth -= 1,
                    '{' => {
                        let mut d = 0;
                        while j < b.len() {
                            if b[j] == '{' {
                                d += 1;
                            } else if b[j] == '}' {
                                d -= 1;
                                if d == 0 {
                                    break;
                                }
                            }
                            j += 1;
                        }
                        if depth == 0 {
                            j += 1;
                            break;
                        }
                    }
                    ';' | ',' if depth == 0 => {
                        j += 1;
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            for &c in &b[i..j.min(b.len())] {
                if c == '\n' {
                    out.push('\n');
                }
            }
            i = j;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `fn NAME` items in lexed Rust code: (name, offset of `fn`, body `{`,
/// matching `}`).
fn rust_fns(code: &str) -> Vec<(String, usize, usize, usize)> {
    let mut v = Vec::new();
    for (i, _) in code.match_indices("fn ") {
        if code[..i].chars().next_back().is_some_and(ident_char) {
            continue;
        }
        let name: String = code[i + 3..].chars().take_while(|c| ident_char(*c)).collect();
        if name.is_empty() {
            continue;
        }
        let Some(open_rel) = code[i..].find('{') else { continue };
        if code[i..i + open_rel].contains(';') {
            continue;
        }
        let open = i + open_rel;
        let mut d = 0;
        let mut end = code.len();
        for (k, ch) in code[open..].char_indices() {
            if ch == '{' {
                d += 1;
            } else if ch == '}' {
                d -= 1;
                if d == 0 {
                    end = open + k;
                    break;
                }
            }
        }
        v.push((name, i, open, end));
    }
    v
}

/// Call sites of `name(` (identifier boundary; `fn name(` excluded).
fn call_sites(code: &str, name: &str) -> Vec<usize> {
    let pat = format!("{name}(");
    code.match_indices(&pat).filter(|(i, _)| !code[..*i].chars().next_back().is_some_and(ident_char) && !code[..*i].ends_with("fn ")).map(|(i, _)| i).collect()
}

/// Gate 7 (PV14-2, PV14-7, PV14-8, PV14-9): the run verb's test seam.
fn seam_violations(run: &str, main: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let nt = strip_cfg_test_items(&lex(run).code);
    let fns = rust_fns(&nt);
    let body = |n: &str| fns.iter().find(|f| f.0 == n).map(|f| &nt[f.2..f.3]);
    let sig = |n: &str| fns.iter().find(|f| f.0 == n).map(|f| &nt[f.1..f.2]);
    // (a)
    if fns.iter().filter(|f| f.0 == "core").count() != 1 || !sig("core").is_some_and(|s| s.contains("&CoreInputs")) {
        bad.push("(a) not exactly one non-test fn core(.., &CoreInputs)".to_string());
    }
    let core_body = body("core").unwrap_or("");
    if !(core_body.contains("state_with_embedded_gate(") && core_body.contains("Arm::Director)")) {
        bad.push("(a) core does not call state_with_embedded_gate with Arm::Director".to_string());
    }
    if nt.contains("Arm::DirectorInstalled") {
        bad.push("(a) Arm::DirectorInstalled in non-test code".to_string());
    }
    // (b)
    for id in ["RunSeam", "seam", "for_test", "mbench_testkit"] {
        if has_ident(&nt, id) {
            bad.push(format!("(b) {id} outside #[cfg(test)]"));
        }
    }
    if nt.contains("state_with_gate(") {
        bad.push("(b) state_with_gate( outside #[cfg(test)]".to_string());
    }
    // (c)
    let helpers = ["state_with_gate(", "state_with_embedded_gate(", "new_nonce(", "create_arm_event(", "CreateEventW", "create_staging_protected(", "ensure_director_plan_dir(", "run_tool(", "powershell_path("];
    match (sig("pack_run"), body("pack_run")) {
        (Some(s), Some(b)) => {
            if s.contains("RunSeam") || s.contains("CoreInputs") {
                bad.push("(c) pack_run takes a seam or inputs".to_string());
            }
            if !(b.contains("CoreInputs::production_for(") && !call_sites(b, "core").is_empty()) {
                bad.push("(c) pack_run does not build production inputs and call core".to_string());
            }
            for h in helpers {
                if b.contains(h) {
                    bad.push(format!("(c) pack_run calls {h}"));
                }
            }
        }
        _ => bad.push("(c) no pack_run".to_string()),
    }
    // (d)
    let prod = fns.iter().find(|f| f.0 == "production_for").map(|f| (f.2, f.3));
    for (i, _) in nt.match_indices("CoreInputs {") {
        let in_prod = prod.is_some_and(|(a, z)| i > a && i < z);
        let is_decl = nt[..i].trim_end().ends_with("struct") || nt[..i].trim_end().ends_with("impl");
        if !(in_prod || is_decl) {
            bad.push("(d) CoreInputs literal outside production".to_string());
        }
    }
    for f in ["root", "tool_script", "env", "minute", "poll", "counters"] {
        let pat = format!("inputs.{f} =");
        if nt.match_indices(&pat).any(|(i, _)| !nt[i + pat.len()..].starts_with('=')) {
            bad.push(format!("(d) assigns inputs.{f}"));
        }
    }
    // (e)
    let sites = call_sites(&nt, "core");
    let pr = fns.iter().find(|f| f.0 == "pack_run").map(|f| (f.2, f.3));
    if sites.len() != 1 || !pr.is_some_and(|(a, z)| sites[0] > a && sites[0] < z) {
        bad.push(format!("(e) core( has {} non-test call sites", sites.len()));
    }
    let m = strip_cfg_test_items(&lex(&strip_test_modules(main)).code);
    if !m.contains("director_run::pack_run(") {
        bad.push("(e) main.rs does not call director_run::pack_run(".to_string());
    }
    // (f) order inside core: the arm event is created before the plan is
    // staged, and staging precedes the tool spawn (BUILD-DECISION 7).
    let at = |pat: &str| core_body.find(pat);
    match (at("create_arm_event("), at("create_staging_protected("), at("run_tool(")) {
        (Some(e), Some(s), Some(t)) if e < s && s < t => {}
        o => bad.push(format!("(f) core order create_arm_event < create_staging_protected < run_tool broken: {o:?}")),
    }
    // (e1)
    for (n, _, a, z) in &fns {
        if n == "core" || n == "pack_run" {
            continue;
        }
        for h in helpers {
            if nt[*a..*z].contains(h) {
                bad.push(format!("(e1) {n} calls {h}"));
            }
        }
    }
    // (e2)
    for l in m.lines() {
        if l.contains("state_with") && l.contains("Arm::Director") {
            bad.push("(e2) main.rs gates with a literal Arm::Director".to_string());
        }
    }
    for h in ["create_arm_event(", "hold_armed_marker(", "create_staging_protected(", "ensure_director_plan_dir(", "run_tool(", "powershell_path("] {
        if m.contains(h) {
            bad.push(format!("(e2) main.rs calls {h}"));
        }
    }
    bad
}

#[test]
fn v1_4_gate7_run_verb_seam() {
    let run = std::fs::read_to_string(workspace().join("crates/mbench/src/director_run.rs")).unwrap().replace("\r\n", "\n");
    let main = std::fs::read_to_string(workspace().join("crates/mbench/src/main.rs")).unwrap().replace("\r\n", "\n");
    assert!(seam_violations(&run, &main).is_empty(), "{:?}", seam_violations(&run, &main));
    let pr_old = "pub fn pack_run(args: PackRunArgs) -> Res<RunOutcome> {\n    let inputs = CoreInputs::production_for(args.runtime.is_some())?;\n    core(&args, &inputs)\n}";
    assert!(run.contains(pr_old));
    let field = "    #[cfg(test)]\n    pub seam: Option<RunSeam>,";
    assert!(run.contains(field));
    let pr = |b: &str| format!("pub fn pack_run(args: PackRunArgs) -> Res<RunOutcome> {{\n{b}\n}}");
    let probes: Vec<(&str, String)> = vec![
        ("p1", run.replacen(field, "    pub seam: Option<RunSeam>,", 1)),
        ("p2", run.replacen(field, &["    #[cfg(any(test, feature = \"test", "kit\"))]\n    pub seam: Option<RunSeam>,"].concat(), 1)),
        ("p3", run.replacen(pr_old, &pr("    let inputs = CoreInputs::production_for(args.runtime.is_some())?;\n    let _ = state::state_with_gate(&inputs.root, &inputs.env, &Pin::VICEHOOK, None, Arm::Director, &p, &d);\n    core(&args, &inputs)"), 1)),
        ("p4", run.replacen(pr_old, &pr("    let inputs = CoreInputs::production_for(args.runtime.is_some())?;\n    let _r = state::state_with_embedded_gate(&inputs.root, &inputs.env, &Pin::VICEHOOK, None, Arm::Director);\n    let _n = nonce::new_nonce();\n    let _t = spawn::run_tool(&t, &a, w);\n    refuse(codes::BAD_ARGS, x)"), 1)),
        ("p5", run.replacen(pr_old, &pr("    let _p = CoreInputs::production_for(args.runtime.is_some())?;\n    let inputs = CoreInputs { root: PathBuf::new(), tool_script: PathBuf::new(), env: VhEnv::from_process(), minute: Duration::from_secs(1), poll: Duration::from_secs(1), counters: Counters::default() };\n    core(&args, &inputs)"), 1)),
        ("p6", run.replacen(pr_old, &format!("{pr_old}\n\npub fn pack_run_again(args: PackRunArgs) -> Res<RunOutcome> {{\n    let inputs = CoreInputs::production_for(args.runtime.is_some())?;\n    core(&args, &inputs)\n}}"), 1)),
        ("p7", run.replacen(pr_old, &format!("{pr_old}\n\nfn helper(r: &Path, e: &VhEnv) {{\n    let _ = state::state_with_embedded_gate(r, e, &Pin::VICEHOOK, None, Arm::Director);\n}}"), 1)),
        ("p8", run.replacen("None, Arm::Director),", "None, Arm::DirectorInstalled),", 1)),
        ("p9", run.replacen(pr_old, &format!("{pr_old}\n\nfn spawn_again(t: &ToolCmd, a: &[String], w: Duration) {{\n    let _ = spawn::run_tool(t, a, w);\n}}"), 1)),
        ("p10", run.replacen(pr_old, &pr("    let inputs = CoreInputs::production_for(args.runtime.is_some())?;\n    let _ps = spawn::powershell_path();\n    core(&args, &inputs)"), 1)),
        ("p11", run.replacen("held.event = Some(arm::create_arm_event(&n)", "held.event = Some(arm::create_arm_event_late(&n)", 1)),
        ("p12", run.replacen("out::create_staging_protected(&plan_dir, &roots)", "out::create_staging_protected_x(&plan_dir, &roots)", 1)),
    ];
    for (name, p) in probes {
        assert_ne!(p, run, "{name} did not apply");
        assert!(!seam_violations(&p, &main).is_empty(), "{name} not flagged");
    }
}

/// Gate 8 (SECV14-5, PV14-5): `ProbeStep::Corpus` is confined to corpus
/// generation and test code; the CLI map names only `ld3-smoke` and (V1-5b.VS
/// SECVS-6, named SECV14-5 amendment) `vs-base`, (V1-8 SECMO-2) `vs-motion`
/// and (MO-3 SECMO3-1) `vs-world` and `v01`.
fn probe_step_violations(files: &[(String, String)]) -> Vec<String> {
    let mut bad = Vec::new();
    for (rel, text) in files {
        let code = strip_cfg_test_items(&lex(&strip_test_modules(text)).code);
        let squeezed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        // (a)
        if squeezed.contains("ProbeStep::Corpus") && rel != "mbench-pack/src/corpus.rs" {
            bad.push(format!("(a) {rel}: ProbeStep::Corpus"));
        }
        // (c)
        for l in code.lines() {
            let t: String = l.chars().filter(|c| !c.is_whitespace()).collect();
            if t.starts_with("use") || t.starts_with("pubuse") {
                for p in ["ProbeStep::*", "ProbeStep::{", "ProbeStep::Corpus"] {
                    if t.contains(p) {
                        bad.push(format!("(c) {rel}: use {p}"));
                    }
                }
            }
            if t.starts_with("type") && t.ends_with("=ProbeStep;") || (t.starts_with("pubtype") && t.ends_with("=ProbeStep;")) {
                bad.push(format!("(c) {rel}: type alias of ProbeStep"));
            }
        }
        // (d) trait impls
        for (i, _) in squeezed.match_indices("forProbeStep") {
            let head = &squeezed[..i];
            let start = head.rfind("impl").unwrap_or(0);
            for tr in ["FromStr", "TryFrom", "From", "Default", "Deserialize", "ValueEnum"] {
                if head[start..].contains(tr) {
                    bad.push(format!("(d) {rel}: impl {tr} for ProbeStep"));
                }
            }
        }
        // (f)
        if rel == "mbench/src/main.rs" || rel == "mbench/src/director_run.rs" {
            if squeezed.contains("ProbeStep::") || squeezed.contains("corpus::base_plans") {
                bad.push(format!("(f) {rel}: ProbeStep:: or corpus::base_plans"));
            }
            for (i, _) in code.match_indices("ProbeMode::On") {
                let stmt = &code[i..(i + 120).min(code.len())];
                if !stmt.contains("probe_step_from_cli(") {
                    bad.push(format!("(f) {rel}: ProbeMode::On without probe_step_from_cli"));
                }
            }
        }
        if rel == "mbench-pack/src/pack.rs" {
            // (b)
            let span = |at: Option<usize>| -> (usize, usize) {
                let Some(a) = at else { return (0, 0) };
                let open = a + code[a..].find('{').unwrap();
                let mut d = 0;
                for (k, ch) in code[open..].char_indices() {
                    if ch == '{' {
                        d += 1;
                    } else if ch == '}' {
                        d -= 1;
                        if d == 0 {
                            return (open, open + k);
                        }
                    }
                }
                (open, code.len())
            };
            let enum_at = code.find("pub enum ProbeStep {");
            let (ea, ez) = span(enum_at);
            let (ia, iz) = span(code.find("impl ProbeStep {"));
            for (i, _) in code.match_indices("Corpus") {
                if code[..i].chars().next_back().is_some_and(ident_char) || code[i + 6..].chars().next().is_some_and(ident_char) {
                    continue;
                }
                let in_enum = i > ea && i < ez;
                let in_impl_self = i > ia && i < iz && code[..i].trim_end().ends_with("Self::");
                if !(in_enum || in_impl_self) {
                    bad.push("(b) pack.rs: Corpus outside the enum and the impl ProbeStep Self:: paths".to_string());
                }
            }
            // (d) derive list
            let derive = code[..enum_at.unwrap_or(0)].lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            if derive != "#[derive(Debug, Clone, Copy, PartialEq, Eq)]" {
                bad.push(format!("(d) ProbeStep derive list: {derive}"));
            }
            // (e)
            let raw = strip_test_modules(text);
            let fb = fn_body(&raw, "probe_step_from_cli");
            let lx = lex(fb);
            let lits: Vec<&str> = lx.literals.iter().map(|(_, s)| s.as_str()).collect();
            // R20 S3a (SECST-10): `vs-spawn` is the seventh literal; R21 S4a
            // (SECDR-4): `vs-seat` the eighth; R21 S4b: `vs-drive` the ninth; G1-G3: `vs-combat` the tenth;
            // OL1: `vs-full` the last.
            if lits != ["ld3-smoke", "vs-base", "vs-motion", "vs-world", "v01", "vs-fx", "vs-spawn", "vs-seat", "vs-drive", "vs-combat", "vs-full"]
                || !lx.code.contains("ProbeStep::LD3Smoke")
                || !lx.code.contains("ProbeStep::VsBase")
                || !lx.code.contains("ProbeStep::VsMotion")
                || !lx.code.contains("ProbeStep::VsWorld")
                || !lx.code.contains("ProbeStep::V01")
                || !lx.code.contains("ProbeStep::VsFx")
                || !lx.code.contains("ProbeStep::VsSpawn")
                || !lx.code.contains("ProbeStep::VsSeat")
                || !lx.code.contains("ProbeStep::VsDrive")
                || !lx.code.contains("ProbeStep::VsCombat")
                || !lx.code.contains("ProbeStep::VsFull")
                || has_ident(&lx.code, "Corpus")
            {
                bad.push(format!("(e) probe_step_from_cli body: literals {lits:?}"));
            }
        }
    }
    bad
}

#[test]
fn v1_4_probe_step_corpus_confined() {
    let files: Vec<(String, String)> = sources().into_iter().filter(|(p, _)| !is_testkit(p) && !is_test_file(p) && is_src_file(p)).map(|(p, t)| (rel_crates(&p), t.replace("\r\n", "\n"))).collect();
    assert!(files.iter().any(|(r, _)| r == "mbench-pack/src/pack.rs") && files.iter().any(|(r, _)| r == "mbench/src/director_run.rs") && files.iter().any(|(r, _)| r == "mbench-pack/src/corpus.rs"));
    let bad = probe_step_violations(&files);
    assert!(bad.is_empty(), "{bad:?}");
    let with = |rel: &str, f: &dyn Fn(&str) -> String| -> Vec<(String, String)> { files.iter().map(|(r, t)| (r.clone(), if r == rel { f(t) } else { t.clone() })).collect() };
    let anchor_main = "mod director_run;";
    let anchor_run = "/// The verb, shared by `pack_run` and every test fixture (PV14-2a).";
    let cli = "        \"ld3-smoke\" => Ok(ProbeStep::LD3Smoke),";
    let vs_cli = "        \"vs-base\" => Ok(ProbeStep::VsBase),";
    let mo_cli = "        \"vs-motion\" => Ok(ProbeStep::VsMotion),";
    let wo_cli = "        \"vs-world\" => Ok(ProbeStep::VsWorld),";
    let v01_cli = "        \"v01\" => Ok(ProbeStep::V01),";
    let derive = "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum ProbeStep";
    let corpus_variant = ["Corp", "us"].concat();
    let probes: Vec<(&str, Vec<(String, String)>)> = vec![
        ("p1", with("mbench/src/main.rs", &|t| t.replacen(anchor_main, &format!("{anchor_main}\nconst _S: mbench_pack::pack::ProbeStep = mbench_pack::pack::ProbeStep::{corpus_variant};"), 1))),
        ("p2", with("mbench/src/director_run.rs", &|t| t.replacen(anchor_run, &format!("const _S: ProbeStep = ProbeStep :: {corpus_variant};\n{anchor_run}"), 1))),
        ("p3", with("mbench/src/main.rs", &|t| t.replacen(anchor_main, &format!("{anchor_main}\nuse mbench_pack::pack::ProbeStep::*;"), 1))),
        ("p4", with("mbench-pack/src/pack.rs", &|t| t.replacen(cli, &format!("{cli}\n        \"corpus\" => Ok(ProbeStep::{corpus_variant}),"), 1))),
        ("p5", with("mbench-pack/src/pack.rs", &|t| t.replacen(derive, "#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]\npub enum ProbeStep", 1))),
        ("p6", with("mbench/src/director_run.rs", &|t| t.replacen(anchor_run, &format!("type Step = ProbeStep;\n{anchor_run}"), 1))),
        ("p7", with("mbench/src/director_run.rs", &|t| t.replacen(anchor_run, &format!("fn _p() {{ let _ = mbench_pack::corpus::base_plans(mbench_pack::manifest::builtin()); }}\n{anchor_run}"), 1))),
        // V1-5b.VS (SECVS-6): the (e) literal set is exactly the two names.
        ("p8", with("mbench-pack/src/pack.rs", &|t| t.replacen(vs_cli, "        \"vs-base\" => Ok(ProbeStep::LD3Smoke),", 1))),
        ("p9", with("mbench-pack/src/pack.rs", &|t| t.replacen(vs_cli, &format!("{vs_cli}\n        \"vs-base-2\" => Ok(ProbeStep::VsBase),"), 1))),
        ("p10", with("mbench-pack/src/pack.rs", &|t| t.replacen(vs_cli, "", 1))),
        ("p11", with("mbench-pack/src/pack.rs", &|t| t.replacen(vs_cli, &format!("        \"vs-base\" => Ok(ProbeStep::{corpus_variant}),"), 1))),
        // V1-8 (SECMO-2): `vs-motion` is the third and last literal.
        ("p12", with("mbench-pack/src/pack.rs", &|t| t.replacen(mo_cli, "        \"vs-motion\" => Ok(ProbeStep::VsBase),", 1))),
        ("p13", with("mbench-pack/src/pack.rs", &|t| t.replacen(mo_cli, &format!("{mo_cli}\n        \"motion\" => Ok(ProbeStep::VsMotion),"), 1))),
        ("p14", with("mbench-pack/src/pack.rs", &|t| t.replacen(mo_cli, &format!("        \"vs-motion\" => Ok(ProbeStep::{corpus_variant}),"), 1))),
        // MO-3 (SECMO3-1): `vs-world` and `v01` are the fourth and fifth (last) literals.
        ("p15", with("mbench-pack/src/pack.rs", &|t| t.replacen(wo_cli, "        \"vs-world\" => Ok(ProbeStep::V01),", 1))),
        ("p16", with("mbench-pack/src/pack.rs", &|t| t.replacen(v01_cli, &format!("{v01_cli}\n        \"v01-fx\" => Ok(ProbeStep::V01),"), 1))),
        ("p17", with("mbench-pack/src/pack.rs", &|t| t.replacen(v01_cli, &format!("        \"v01\" => Ok(ProbeStep::{corpus_variant}),"), 1))),
        ("p18", with("mbench-pack/src/pack.rs", &|t| t.replacen(wo_cli, "", 1))),
        // MO-4: the fx step mapped elsewhere, or dropped.
        ("p19", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-fx\" => Ok(ProbeStep::VsFx),", "        \"vs-fx\" => Ok(ProbeStep::V01),", 1))),
        ("p20", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-fx\" => Ok(ProbeStep::VsFx),\n", "", 1))),
        // R20 S3a: the spawn step mapped elsewhere, dropped, or a second name for it.
        ("p21", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-spawn\" => Ok(ProbeStep::VsSpawn),", "        \"vs-spawn\" => Ok(ProbeStep::VsFx),", 1))),
        ("p22", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-spawn\" => Ok(ProbeStep::VsSpawn),\n", "", 1))),
        ("p23", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-spawn\" => Ok(ProbeStep::VsSpawn),", "        \"vs-spawn\" => Ok(ProbeStep::VsSpawn),\n        \"spawn\" => Ok(ProbeStep::VsSpawn),", 1))),
        // OL1: the combined step mapped elsewhere, dropped, or a second name for it.
        ("p24", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-full\" => Ok(ProbeStep::VsFull),", "        \"vs-full\" => Ok(ProbeStep::VsCombat),", 1))),
        ("p25", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-full\" => Ok(ProbeStep::VsFull),\n", "", 1))),
        ("p26", with("mbench-pack/src/pack.rs", &|t| t.replacen("        \"vs-full\" => Ok(ProbeStep::VsFull),", "        \"vs-full\" => Ok(ProbeStep::VsFull),\n        \"full\" => Ok(ProbeStep::VsFull),", 1))),
    ];
    for (name, fs) in probes {
        assert!(fs.iter().zip(&files).any(|(a, b)| a.1 != b.1), "{name} did not apply");
        assert!(!probe_step_violations(&fs).is_empty(), "{name} not flagged");
    }
}

// ---------------------------------------------------------------------------
// V1-1F.1 (F-A11b): PresentMon in sweeps. Appended only; the gates above
// are unchanged. Pattern literals are split with `concat` so this file does
// not match its own gates.
// ---------------------------------------------------------------------------

/// Lines of a non-test source text naming the removed sweep refusal code.
fn presentmon_unsupported_hits(text: &str) -> Vec<usize> {
    let code = ["PRESENTMON_", "UNSUPPORTED"].concat();
    code_lines(text).filter(|(_, l)| l.contains(code.as_str())).map(|(n, _)| n).collect()
}

/// F-A11b: no `PRESENTMON_UNSUPPORTED` in non-test source (V1-1F.1 accepts
/// spec `presentmon: true`); the matcher fires on a probe.
#[test]
fn v1_1f1_no_presentmon_unsupported_in_source() {
    let files = non_test_sources();
    assert!(files.iter().any(|(p, _)| ends_with(p, &["mbench-sweep", "src", "spec.rs"])));
    let mut bad = Vec::new();
    for (p, t) in &files {
        for n in presentmon_unsupported_hits(t) {
            bad.push(format!("{}:{n}", rel_crates(p)));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
    let probe = ["return refuse(codes::PRESENTMON_", "UNSUPPORTED, \"x\");"].concat();
    assert_eq!(presentmon_unsupported_hits(&probe), [1]);
}

/// F-A11b: the process-creation gate and the SR11 write gate cover
/// `mbench-sweep/src/pmcap.rs`, which is on neither allowlist and names no
/// write or process API (folder creation is in `durable.rs`, the summary
/// write goes through `mbench_detect::out`, PresentMon is started only by
/// `mbench-presentmon/src/spawn.rs`). Probes in that file fire both gates.
#[test]
fn v1_1f1_pmcap_in_scope_of_the_write_and_process_gates() {
    let all = sources();
    let (p, t) = all.iter().find(|(p, _)| ends_with(p, &["mbench-sweep", "src", "pmcap.rs"])).expect("pmcap.rs");
    assert!(write_violations(p, t).is_empty(), "{:?}", write_violations(p, t));
    assert!(process_violations(p, t).is_empty(), "{:?}", process_violations(p, t));
    assert!(!is_sweep_writer(p), "pmcap.rs is not a sweep writer");
    let pm = Path::new("crates/mbench-sweep/src/pmcap.rs");
    assert!(!write_violations(pm, &["std::fs::create", "_dir_all(&d);"].concat()).is_empty());
    assert!(!write_violations(pm, &["std::fs::", "write(&p, b);"].concat()).is_empty());
    assert!(!process_violations(pm, &["let c = std::process::", "Command::new(\"PresentMon.exe\");"].concat()).is_empty());
    // durable.rs stays the writer of the pm folders.
    let d = all.iter().find(|(p, _)| ends_with(p, &["mbench-sweep", "src", "durable.rs"])).map(|(_, t)| t.clone()).unwrap();
    assert!(d.contains("pub fn create_pm_dir(") && d.contains("pub fn check_pm_dir("));
}

/// Lines of a text calling `capture::run(` (the persisting capture).
fn persisting_capture_calls(text: &str) -> Vec<usize> {
    let pat = ["capture::", "run("].concat();
    code_lines(text).filter(|(_, l)| l.contains(pat.as_str())).map(|(n, _)| n).collect()
}

/// F-A11b: no `capture::run(` call in mbench-sweep (src and tests); the
/// sweep captures only through `run_unpersisted`.
#[test]
fn v1_1f1_sweep_never_calls_the_persisting_capture() {
    let mut n = 0;
    let mut bad = Vec::new();
    for (p, t) in sources() {
        if !in_crate(&p, "mbench-sweep") {
            continue;
        }
        n += 1;
        for l in persisting_capture_calls(&t) {
            bad.push(format!("{}:{l}", rel_crates(&p)));
        }
    }
    assert!(n >= 10);
    assert!(bad.is_empty(), "{bad:?}");
    let pm = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/pmcap.rs")).unwrap();
    assert!(pm.contains(&["capture::", "run_unpersisted("].concat()));
    assert_eq!(persisting_capture_calls(&["let r = capture::", "run(input, &mut OsNonce, &mut RealRunner);"].concat()), [1]);
    assert!(persisting_capture_calls(&["capture::", "run_unpersisted(i, rule, n, r)"].concat()).is_empty());
}

/// V1-8 MO-2 (SECMO-12/14): `director_run.rs` starts PresentMon only through the
/// sweep's `pmcap` path (`watch` + `capture_production`, which end in
/// `run_unpersisted`), names no process-creation or write API, never calls the
/// persisting `capture::run(`, and the `pm windows` verb opens no CSV.
#[test]
fn mo2_presentmon_only_through_the_pmcap_path() {
    let rel = "crates/mbench/src/director_run.rs";
    let t = std::fs::read_to_string(workspace().join(rel)).unwrap().replace("\r\n", "\n");
    let p = Path::new(rel);
    assert!(process_violations(p, &t).is_empty(), "{:?}", process_violations(p, &t));
    assert!(write_violations(p, &t).is_empty(), "{:?}", write_violations(p, &t));
    assert!(persisting_capture_calls(&t).is_empty());
    let code = lex(&t).code;
    assert!(code.contains("pmcap::watch(") && code.contains("pmcap::capture_production"), "the one capture entry");
    assert!(code.contains("pmcap::pm_readiness(") && code.contains("list_mbench()"));
    assert!(!code.contains("run_unpersisted") && !code.contains("mbench_presentmon::spawn"), "no second spawner");
    // Probes.
    assert!(!process_violations(p, &[&t, "\nfn _p() { let c = std::process::", "Command::new(\"PresentMon.exe\"); }\n"].concat()).is_empty());
    assert_eq!(persisting_capture_calls(&["let r = capture::", "run(i, n, r);"].concat()), [1]);
    // The pm windows verb reads capture.json, never a CSV.
    let m = std::fs::read_to_string(workspace().join("crates/mbench/src/main.rs")).unwrap().replace("\r\n", "\n");
    let a = m.find("fn run_pm_windows(").expect("run_pm_windows");
    let body = &m[a..a + m[a..].find("\nfn run_pm_ingest(").expect("end")];
    let body_code = lex(body).code;
    assert!(!body_code.contains("ingest_file") && !body_code.contains("CSV_NAME") && !body_code.contains("capture.csv") && !body.contains(".csv"), "the cut opens no csv");
    assert!(body.contains("PmCapture"));
}

// ---------------------------------------------------------------------------
// PLAN-V1 V1-2a (rev 2) B10: the overhead gate's source cases. New cases
// only; every existing gate above is unchanged.
// ---------------------------------------------------------------------------

/// B10: `(file, line, literal)` of mbench-sweep non-test string literals
/// naming a launch-tool hook switch outside `plan.rs` `overhead_tool_args`,
/// or any Director plan / console switch anywhere.
fn v1_2a_switch_literal_violations(files: &[(PathBuf, String)]) -> Vec<String> {
    let hook = [["-Overhead", "Hooked"].concat(), ["-Vice", "Hook"].concat(), ["-Dir", "ector"].concat()];
    let never = [["-Pl", "an"].concat(), ["-OmitEnv", "Nonce"].concat(), ["-Console", "Script"].concat()];
    let mut bad = Vec::new();
    for (p, t) in files {
        if !in_crate(p, "mbench-sweep") {
            continue;
        }
        let rel = rel_crates(p);
        let span = if rel == "mbench-sweep/src/plan.rs" { fn_spans(t).into_iter().find(|(n, _, _)| n == "overhead_tool_args").map(|(_, a, b)| (a + 1, b + 1)) } else { None };
        for (n, s) in lex(t).literals {
            if never.iter().any(|x| s.contains(x.as_str())) {
                bad.push(format!("{rel}:{n}: {s:?}"));
            }
            if hook.iter().any(|x| s.contains(x.as_str())) && !span.is_some_and(|(a, b)| (a..=b).contains(&n)) {
                bad.push(format!("{rel}:{n}: {s:?}"));
            }
        }
    }
    bad
}

#[test]
fn v1_2a_b10_tool_switch_literals_only_in_overhead_tool_args() {
    let files = non_test_sources();
    assert!(files.iter().any(|(p, _)| rel_crates(p) == "mbench-sweep/src/plan.rs"));
    assert_eq!(v1_2a_switch_literal_violations(&files), Vec::<String>::new());
    // The three hook switches are there, inside overhead_tool_args.
    let (_, plan) = files.iter().find(|(p, _)| rel_crates(p) == "mbench-sweep/src/plan.rs").unwrap();
    let lits: Vec<String> = lex(plan).literals.into_iter().map(|(_, s)| s).collect();
    for s in [["-Overhead", "Hooked"].concat(), ["-Vice", "Hook"].concat(), ["-Dir", "ector"].concat(), ["-Frame", "Cap"].concat()] {
        assert_eq!(lits.iter().filter(|l| **l == s).count(), 1, "{s}");
    }
    // Probes: the matcher fires outside the function and on a plan switch.
    let probe = |rel: &str, text: &str| v1_2a_switch_literal_violations(&[(workspace().join("crates").join(rel), text.to_string())]);
    let inside = ["pub fn overhead_tool_args() {\n    let a = \"-Vice", "Hook\";\n}\n"].concat();
    assert!(probe("mbench-sweep/src/plan.rs", &inside).is_empty());
    assert_eq!(probe("mbench-sweep/src/plan.rs", &["pub fn tool_args() {\n    let a = \"-Dir", "ector\";\n}\n"].concat()).len(), 1);
    assert_eq!(probe("mbench-sweep/src/runner.rs", &inside).len(), 1);
    assert_eq!(probe("mbench-sweep/src/plan.rs", &["pub fn overhead_tool_args() {\n    let a = \"-Plan", "Nonce\";\n}\n"].concat()).len(), 1);
    assert_eq!(probe("mbench-sweep/src/report.rs", &["const X: &str = \"-Console", "Script\";\n"].concat()).len(), 1);
    assert!(probe("mbench-sweep/src/report.rs", "// -ViceHook in a comment\nconst X: &str = \"vicehook\";\n").is_empty());
}

/// The number of `ctx.arm_gate()` calls in master's (`4841a95`) runner.rs
/// non-test code: the plan decision line, each spawn and preflight.
const V1_2A_MASTER_ARM_GATE_CALLS: usize = 3;

/// B10 / SECV12a-r2-4: in `launch_once` (non-test code) `ctx.arm_gate()?`
/// precedes `ctx.capture_gate()?`, which precedes `Record::Started`; a
/// `ctx.capture_gate()` follows `spawn::wait_no_game(`; the file's
/// `ctx.arm_gate()` count equals master's.
fn v1_2a_gate_order_violations(runner: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let lines: Vec<&str> = runner.lines().collect();
    let Some((_, a, b)) = fn_spans(runner).into_iter().find(|(n, _, _)| n == "launch_once") else { return vec!["no launch_once".into()] };
    let body = lex(&lines[a..=b].join("\n")).code;
    let pos = |needle: &str, from: usize| body[from..].find(needle).map(|i| i + from);
    match pos("ctx.arm_gate()?", 0) {
        None => bad.push("no ctx.arm_gate()? in launch_once".into()),
        Some(g) => match pos("ctx.capture_gate()?", g) {
            None => bad.push("no ctx.capture_gate()? after ctx.arm_gate()?".into()),
            Some(c) => {
                if pos("Record::Started", c).is_none() {
                    bad.push("Record::Started is not after ctx.capture_gate()?".into());
                }
                if body.find("Record::Started").is_some_and(|s| s < c) {
                    bad.push("a Record::Started before the gates".into());
                }
            }
        },
    }
    match pos("spawn::wait_no_game(", 0) {
        None => bad.push("no spawn::wait_no_game( in launch_once".into()),
        Some(w) => {
            if pos("ctx.capture_gate()", w).is_none() {
                bad.push("no ctx.capture_gate() after spawn::wait_no_game(".into());
            }
        }
    }
    let n = lex(runner).code.matches("ctx.arm_gate()").count();
    if n != V1_2A_MASTER_ARM_GATE_CALLS {
        bad.push(format!("{n} ctx.arm_gate() calls, master has {V1_2A_MASTER_ARM_GATE_CALLS}"));
    }
    bad
}

#[test]
fn v1_2a_b10_secv12a_r2_4_gate_order_in_the_spawn_path() {
    let r = non_test_sources().into_iter().find(|(p, _)| rel_crates(p) == "mbench-sweep/src/runner.rs").map(|(_, t)| t).unwrap();
    assert_eq!(v1_2a_gate_order_violations(&r), Vec::<String>::new());
    // Probes: each rule fires.
    let ok = "fn launch_once() {\n    ctx.arm_gate()?;\n    ctx.capture_gate()?;\n    append(Record::Started {});\n    let left = spawn::wait_no_game(x);\n    ctx.capture_gate()\n}\nfn a() { ctx.arm_gate(); ctx.arm_gate(); }\n";
    assert!(v1_2a_gate_order_violations(ok).is_empty(), "{:?}", v1_2a_gate_order_violations(ok));
    let swapped = ok.replace("    ctx.arm_gate()?;\n    ctx.capture_gate()?;\n", "    ctx.capture_gate()?;\n    ctx.arm_gate()?;\n");
    assert!(!v1_2a_gate_order_violations(&swapped).is_empty());
    let late = ok.replace("    ctx.capture_gate()?;\n    append(Record::Started {});\n", "    append(Record::Started {});\n    ctx.capture_gate()?;\n");
    assert!(!v1_2a_gate_order_violations(&late).is_empty());
    let no_after = ok.replace("    ctx.capture_gate()\n}", "    0\n}");
    assert!(!v1_2a_gate_order_violations(&no_after).is_empty());
    let commented = ok.replace("    ctx.capture_gate()\n}", "    // ctx.capture_gate()\n}");
    assert!(!v1_2a_gate_order_violations(&commented).is_empty(), "a comment is not a call");
    let extra = ok.replace("fn a() {", "fn a() { ctx.arm_gate();");
    assert!(!v1_2a_gate_order_violations(&extra).is_empty(), "the arm_gate count changed");
}

// ---------------------------------------------------------------------------
// PLAN-V1 V1-2b (rev 2) C7: the host-idle arm's source cases. New cases
// only; every existing gate above is unchanged.
// ---------------------------------------------------------------------------

/// C7: `(file, line, literal)` of mbench-sweep `src` non-test string
/// literals containing the host-idle tool switch outside `plan.rs`
/// `overhead_tool_args`.
fn v1_2b_host_idle_literal_violations(files: &[(PathBuf, String)]) -> Vec<String> {
    let switch = ["-Overhead", "HostIdle"].concat();
    let mut bad = Vec::new();
    for (p, t) in files {
        let rel = rel_crates(p);
        if !rel.starts_with("mbench-sweep/src/") {
            continue;
        }
        let span = if rel == "mbench-sweep/src/plan.rs" { fn_spans(t).into_iter().find(|(n, _, _)| n == "overhead_tool_args").map(|(_, a, b)| (a + 1, b + 1)) } else { None };
        for (n, s) in lex(t).literals {
            if s.contains(switch.as_str()) && !span.is_some_and(|(a, b)| (a..=b).contains(&n)) {
                bad.push(format!("{rel}:{n}: {s:?}"));
            }
        }
    }
    bad
}

#[test]
fn v1_2b_host_idle_literal_only_in_overhead_tool_args() {
    let files = non_test_sources();
    assert!(files.iter().any(|(p, _)| rel_crates(p) == "mbench-sweep/src/plan.rs"));
    assert_eq!(v1_2b_host_idle_literal_violations(&files), Vec::<String>::new());
    // It is there, once, inside overhead_tool_args.
    let (_, plan) = files.iter().find(|(p, _)| rel_crates(p) == "mbench-sweep/src/plan.rs").unwrap();
    let switch = ["-Overhead", "HostIdle"].concat();
    assert_eq!(lex(plan).literals.iter().filter(|(_, s)| *s == switch).count(), 1);
    // Probes: the matcher fires outside the function, in another src file,
    // and ignores comments.
    let probe = |rel: &str, text: &str| v1_2b_host_idle_literal_violations(&[(workspace().join("crates").join(rel), text.to_string())]);
    let inside = ["pub fn overhead_tool_args() {\n    let a = \"-Overhead", "HostIdle\";\n}\n"].concat();
    assert!(probe("mbench-sweep/src/plan.rs", &inside).is_empty());
    assert_eq!(probe("mbench-sweep/src/plan.rs", &["pub fn tool_args() {\n    let a = \"-Overhead", "HostIdle\";\n}\n"].concat()).len(), 1);
    assert_eq!(probe("mbench-sweep/src/runner.rs", &inside).len(), 1);
    assert_eq!(probe("mbench-sweep/src/report.rs", &["const X: &str = \"x -Overhead", "HostIdle y\";\n"].concat()).len(), 1);
    assert!(probe("mbench-sweep/src/report.rs", &["// -Overhead", "HostIdle in a comment\nconst X: &str = \"host_idle\";\n"].concat()).is_empty());
}

/// C7: `(line, literal)` of every `-Director` literal inside `plan.rs`
/// `overhead_tool_args` whose innermost enclosing block does not open on a
/// line naming `HookedDormant` (and no other arm).
fn v1_2b_director_outside_hooked_branch(plan: &str) -> Vec<String> {
    let director = ["-Dir", "ector"].concat();
    let lines: Vec<&str> = plan.lines().collect();
    let Some((_, a, b)) = fn_spans(plan).into_iter().find(|(n, _, _)| n == "overhead_tool_args") else { return vec!["no overhead_tool_args".into()] };
    let body = lines[a..=b].join("\n");
    let lx = lex(&body);
    let code: Vec<&str> = lx.code.split('\n').collect();
    if code.len() != b - a + 1 {
        return vec!["lexer line drift".into()];
    }
    let mut bad = Vec::new();
    for (n, s) in &lx.literals {
        if !s.contains(director.as_str()) {
            continue;
        }
        // Walk back from the literal's line to the `{` that opens its block.
        let mut depth = 0usize;
        let mut opener = None;
        'scan: for j in (0..*n).rev() {
            let text = if j + 1 == *n { code[j].split("\"\"").next().unwrap_or("") } else { code[j] };
            for c in text.chars().rev() {
                match c {
                    '}' => depth += 1,
                    '{' if depth == 0 => {
                        opener = Some(j);
                        break 'scan;
                    }
                    '{' => depth -= 1,
                    _ => {}
                }
            }
        }
        let ok = opener.is_some_and(|j| j > 0 && code[j].contains("HookedDormant") && !code[j].contains("HostIdle") && !code[j].contains("Plain") && !code[j].contains("None") && !code[j].contains("!="));
        if !ok {
            bad.push(format!("plan.rs:{}: {s:?}", a + n));
        }
    }
    bad
}

#[test]
fn v1_2b_host_idle_branch_has_no_director_literal() {
    let plan = std::fs::read_to_string(workspace().join("crates/mbench-sweep/src/plan.rs")).unwrap();
    assert_eq!(v1_2b_director_outside_hooked_branch(&plan), Vec::<String>::new());
    // The literal is there (the hooked_dormant branch emits it).
    let d = ["-Dir", "ector"].concat();
    let f = |body: &str| ["pub fn overhead_tool_args(c: &C) -> Vec<String> {\n", body, "}\n"].concat();
    // Probes: the shapes that pass and the ones that fire.
    let ok_if = f(&["    let arm = c.arm;\n    a.push(\"-ViceHook\".into());\n    if arm == Some(OverheadArm::HookedDormant) {\n        a.push(\"", &d, "\".into());\n    }\n    a\n"].concat());
    assert!(v1_2b_director_outside_hooked_branch(&ok_if).is_empty(), "{:?}", v1_2b_director_outside_hooked_branch(&ok_if));
    let ok_match = f(&["    match c.arm {\n        Some(OverheadArm::HookedDormant) => {\n            a.push(\"", &d, "\".into());\n        }\n        _ => {}\n    }\n    a\n"].concat());
    assert!(v1_2b_director_outside_hooked_branch(&ok_match).is_empty());
    let unconditional = f(&["    let arm = c.arm;\n    a.push(\"", &d, "\".into());\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&unconditional).len(), 1, "unconditional");
    let in_host_idle = f(&["    match c.arm {\n        Some(OverheadArm::HostIdle) => {\n            a.push(\"", &d, "\".into());\n        }\n        _ => {}\n    }\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&in_host_idle).len(), 1, "host_idle branch");
    let any_hook = f(&["    if c.arm.is_some_and(OverheadArm::loads_hook) {\n        a.push(\"", &d, "\".into());\n    }\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&any_hook).len(), 1, "loads_hook branch");
    let both = f(&["    if matches!(c.arm, Some(OverheadArm::HookedDormant | OverheadArm::HostIdle)) {\n        a.push(\"", &d, "\".into());\n    }\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&both).len(), 1, "both arms");
    let negated = f(&["    if c.arm != Some(OverheadArm::HookedDormant) {\n        a.push(\"", &d, "\".into());\n    }\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&negated).len(), 1, "negated");
    let after_block = f(&["    if arm == Some(OverheadArm::HookedDormant) {\n        a.push(\"x\".into());\n    }\n    a.push(\"", &d, "\".into());\n    a\n"].concat());
    assert_eq!(v1_2b_director_outside_hooked_branch(&after_block).len(), 1, "after the hooked block");
    assert_eq!(v1_2b_director_outside_hooked_branch("fn other() {}\n"), vec!["no overhead_tool_args".to_string()]);
}

// ---------------------------------------------------------------------------
// V1-5a gate (B9): the placeholder marker and the pack version agree.
// ---------------------------------------------------------------------------

const V1_5A_MARKER: &str = "# PLACEHOLDER (V1-5a): synthetic numbers, not game locations. V1-5b replaces this file.";

/// A pack is labelled `0.x` exactly while any of its `anchors.toml` or
/// `paths/*.toml` starts with the placeholder marker.
fn v1_5a_marker_violations(pack_toml: &str, data_files: &[String]) -> Vec<String> {
    let marked = data_files.iter().any(|t| t.starts_with(V1_5A_MARKER));
    let version = pack_toml.lines().map(str::trim_start).find_map(|l| l.strip_prefix("version = \"")).and_then(|r| r.split('"').next()).unwrap_or("");
    let zero = version.starts_with("0.");
    match (marked, zero) {
        (true, false) => vec![format!("a placeholder marker remains but the version is {version:?}")],
        (false, true) => vec![format!("no placeholder marker remains but the version is {version:?}")],
        _ => Vec::new(),
    }
}

#[test]
fn v1_5a_placeholder_marker_and_version_agree() {
    for name in ["quick", "standard"] {
        let root = workspace().join("packs").join(name);
        let mut data = vec![std::fs::read_to_string(root.join("anchors.toml")).unwrap()];
        for e in std::fs::read_dir(root.join("paths")).unwrap().flatten() {
            data.push(std::fs::read_to_string(e.path()).unwrap());
        }
        assert!(data.len() >= 2, "{name}: data files not found");
        let pack = std::fs::read_to_string(root.join("pack.toml")).unwrap();
        assert_eq!(v1_5a_marker_violations(&pack, &data), Vec::<String>::new(), "{name}");
    }
    let marked = vec![format!("{V1_5A_MARKER}\nid = 1\n")];
    let clean = vec!["interp = \"linear\"\n".to_string()];
    assert!(!v1_5a_marker_violations("[pack]\nversion = \"1.0.0\"\n", &marked).is_empty());
    assert!(!v1_5a_marker_violations("[pack]\nversion = \"0.1.0\"\n", &clean).is_empty());
    assert!(v1_5a_marker_violations("[pack]\nversion = \"0.1.0\"\n", &marked).is_empty());
    assert!(v1_5a_marker_violations("[pack]\nversion = \"1.0.0\"\n", &clean).is_empty());
}

// ---------------------------------------------------------------------------
// V1-8 MO-1c (SECMO-16): no real coordinate pair outside `packs/`.
// ---------------------------------------------------------------------------

/// Every number token of `line` (signs and decimal points kept).
fn mo_numbers(line: &str) -> Vec<f64> {
    line.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'))
        .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
        .filter_map(|t| t.trim_matches('.').parse::<f64>().ok())
        .collect()
}

/// The (x, y) pairs of the `pos = [x, y, z]` lines of a pack anchor/path file.
fn mo_pos_pairs(text: &str) -> Vec<(f64, f64)> {
    text.lines().filter(|l| l.trim_start().starts_with("pos = [")).filter_map(|l| {
        let n = mo_numbers(l);
        (n.len() == 3).then(|| (n[0], n[1]))
    }).collect()
}

/// The (x, y) pairs of research/R15/anchors-candidates.toml (outside the repo; when present):
/// `x = ` / `y = ` pairs, `[x, y, z]` arrays and `[t, x, y, z, pitch, yaw]` waypoints.
fn mo_candidate_pairs(text: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut x = None;
    for l in text.lines().map(|l| l.split('#').next().unwrap_or("").trim()) {
        if let Some(v) = l.strip_prefix("x = ") {
            x = v.trim().parse::<f64>().ok();
        } else if let (Some(v), Some(xv)) = (l.strip_prefix("y = "), x) {
            if let Ok(y) = v.trim().parse::<f64>() {
                out.push((xv, y));
            }
            x = None;
        } else if l.contains('[') {
            let n = mo_numbers(l);
            match n.len() {
                3 => out.push((n[0], n[1])),
                6 => out.push((n[1], n[2])),
                _ => {}
            }
        }
    }
    out
}

/// The real (not FAKE / PLACEHOLDER) pack anchor and path files and their (x, y) pairs.
fn mo_real_pack_pairs() -> (Vec<String>, Vec<(f64, f64)>) {
    let mut files = Vec::new();
    let mut stack = vec![workspace().join("packs")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                files.push(e.path());
            }
        }
    }
    let mut names = Vec::new();
    let mut pairs = Vec::new();
    for p in files {
        let rel = p.strip_prefix(workspace()).unwrap().to_string_lossy().replace('\\', "/");
        if !(rel.ends_with("/anchors.toml") || rel.contains("/paths/")) {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        if first.starts_with("# FAKE") || first.starts_with("# PLACEHOLDER") {
            continue;
        }
        names.push(rel);
        pairs.extend(mo_pos_pairs(&text));
    }
    names.sort();
    (names, pairs)
}

/// Needle forms of one (x, y) pair: little-endian f32 hex of x then y (the plan cell layout).
fn mo_hex_pair(x: f64, y: f64) -> String {
    let h = |v: f64| (v as f32).to_le_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!("{}{}", h(x), h(y))
}

/// SECMO-16 violations of one file text: two consecutive number tokens equal (as f32) to a
/// real pair, or the pair's f32 hex (any case).
fn mo_coord_hits(rel: &str, text: &str, pairs: &[(f64, f64)]) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let n = mo_numbers(l);
        if n.windows(2).any(|w| pairs.iter().any(|&(x, y)| w[0] as f32 == x as f32 && w[1] as f32 == y as f32)) {
            bad.push(format!("{rel}:{} (decimal pair)", i + 1));
        }
    }
    for &(x, y) in pairs {
        if lower.contains(&mo_hex_pair(x, y)) {
            bad.push(format!("{rel} (f32 hex pair)"));
        }
    }
    bad
}

/// V1-8 MO-1c (SECMO-16): the real coordinates of the repo's packs (vs-base, motion-pan, motion-dolly,
/// motion-flight) and, when the research data file is present next to the repo, every R15 candidate,
/// appear nowhere outside `packs/` (Director tests, `motion-cases` and the other vectors, fixtures,
/// docs, sources), neither as decimal pairs nor as f32 plan-cell hex. A planted real pair is flagged.
/// Local, gitignored run outputs (`target/`, `fixtures-private/`, `*.log`) are out of scope (E5 raw logs).
#[test]
fn mo1c_secmo16_no_real_coordinates_outside_packs() {
    let (names, mut pairs) = mo_real_pack_pairs();
    for want in ["packs/test/vs-base/anchors.toml", "packs/test/motion-pan/anchors.toml", "packs/test/motion-dolly/anchors.toml", "packs/test/motion-flight/anchors.toml", "packs/test/motion-flight/paths/flight-str-02.toml"] {
        assert!(names.iter().any(|n| n == want), "real pack file {want} not found: {names:?}");
    }
    pairs.retain(|&(x, y)| x.abs() >= 100.0 || y.abs() >= 100.0);
    assert!(pairs.len() >= 20, "real pairs: {}", pairs.len());
    let research = workspace().join("..").join("..").join("research").join("R15").join("anchors-candidates.toml");
    if let Ok(t) = std::fs::read_to_string(&research) {
        let c = mo_candidate_pairs(&t);
        assert!(c.len() >= 40, "candidate pairs: {}", c.len());
        pairs.extend(c.into_iter().filter(|&(x, y)| x.abs() >= 100.0 || y.abs() >= 100.0));
    }
    let mut files = Vec::new();
    let mut stack = vec![workspace()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let ft = e.file_type().unwrap();
            if ft.is_dir() && !ft.is_symlink() {
                // Dependency installs (site/node_modules) are not source and
                // can be huge; skip them at any depth. A top-level cargo build
                // folder under another name (`CARGO_TARGET_DIR=<wt>\target-b`)
                // is build output, not source: only a top-level `target*` folder
                // whose CACHEDIR.TAG carries cargo's cache-directory signature.
                // Nothing tracked can hide there: check-diff-hygiene.ps1 (CI) and
                // check-public-tree.ps1 refuse any tracked top-level `target*/` path.
                let cargo_out = d == workspace()
                    && name.starts_with("target")
                    && std::fs::read(e.path().join("CACHEDIR.TAG"))
                        .is_ok_and(|t| t.starts_with(b"Signature: 8a477f597d28d172789f06886806bc55"));
                let skip = (d == workspace() && ["target", ".git", "packs", "fixtures-private"].contains(&name.as_str())) || name == "node_modules" || cargo_out;
                if !skip {
                    stack.push(e.path());
                }
            } else if ft.is_file() && !name.ends_with(".log") && !name.ends_with(".snap.new") && !name.ends_with(".stackdump") && name != ".git" {
                files.push(e.path());
            }
        }
    }
    let rels: Vec<String> = files.iter().map(|p| p.strip_prefix(workspace()).unwrap().to_string_lossy().replace('\\', "/")).collect();
    for want in ["director/tests/fixtures.txt", "crates/mbench-pack/tests/corpus/motion-cases", "crates/mbench-pack/tests/corpus/motion-poses", "tools/vs-window-fps-test.py"] {
        assert!(rels.iter().any(|r| r == want), "{want} not scanned");
    }
    assert!(!rels.iter().any(|r| r.starts_with("packs/") || r.starts_with("target/")));
    let mut bad = Vec::new();
    for (p, rel) in files.iter().zip(&rels) {
        let text = String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned();
        bad.extend(mo_coord_hits(rel, &text, &pairs));
    }
    assert!(bad.is_empty(), "real coordinates outside packs/: {bad:?}");
    // Planted (in memory only): a real pair as text and as plan-cell hex in a Director test file;
    // the FAKE motion-a pair stays allowed.
    let (x, y) = pairs[0];
    let fx = |v: f64| format!("{v:?}");
    assert!(!mo_coord_hits("director/tests/x.c", &format!("static const float p[3] = {{{}f, {}f, 1.0f}};", fx(x), fx(y)), &pairs).is_empty());
    assert!(!mo_coord_hits("director/tests/fixtures.txt", &format!("x\tARMED\t00ff{}00", mo_hex_pair(x, y).to_uppercase()), &pairs).is_empty());
    assert!(!mo_coord_hits("director/tests/x.c", &format!("{:.6} {:.6}", x as f32, y as f32), &pairs).is_empty());
    assert!(mo_coord_hits("director/tests/x.c", "pos = [1111.125, -2222.25, 33.5]", &pairs).is_empty());
}

// ---------------------------------------------------------------------------
// S0 "not the dev PC" gate: shipped source and the launch tool carry no dev
// assumptions. Test code (`tests/` files, `#[cfg(test)]` items and test-only
// module files) and the test kit are out of scope. The allowlist is the full
// set of known findings, each with the finding id and the slice removing it.
// ---------------------------------------------------------------------------

/// One allowed dev-assumption hit: exact file, rule, detail token, trimmed
/// source line and occurrence count. A substring or an extra hit on the same
/// line is not allowed.
struct DevAllow {
    file: &'static str,
    rule: &'static str,
    detail: &'static str,
    line: &'static str,
    count: usize,
    finding: &'static str,
    slice: &'static str,
}

const DEV_IDENTIFIERS: [&str; 5] = ["DEV_BENCH_ROOT", "DEV_RUNS_ROOT", "DEV_PRESENTMON", "TEST_ROOT", "RUNS_DIR"];

/// One hit of the no-dev-assumptions scanner.
#[derive(Debug)]
struct DevHit {
    file: String,
    line: usize,
    rule: &'static str,
    detail: String,
    text: String,
}

/// The complete allowlist for [the no-dev gate]: every entry names the file,
/// rule, detail token and exact trimmed line it allows (with the exact number
/// of occurrences) and the finding id / slice that will remove it. No
/// unreferenced entries; a stale or short-count entry fails the gate too.
/// Empty since the main-install path became a developer build variable
/// (`MBENCH_DEV_MAIN_ROOT`, empty in normal builds): no dev path literal is left.
const DEV_ALLOW: [DevAllow; 0] = [];

/// End of the `#[...]` attribute starting at `b[start] == '#'`.
fn dev_attribute_end(b: &[char], start: usize) -> Option<usize> {
    let mut j = start + 1;
    while j < b.len() && b[j].is_whitespace() {
        j += 1;
    }
    if b.get(j) != Some(&'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut k = j;
    while k < b.len() {
        match b[k] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// A test-only attribute: `#[test]`, `#[cfg(test)]`, or a test/testkit seam
/// (`#[cfg(any(test, ...))]` / `#[cfg(all(test, ...))]`). `#[cfg(not(test))]`
/// is production and is not matched.
fn dev_is_test_attr(inside: &str) -> bool {
    let n: String = inside.chars().filter(|c| !c.is_whitespace()).collect();
    if n == "test" || n == "cfg(test)" {
        return true;
    }
    match n.strip_prefix("cfg(").and_then(|r| r.strip_suffix(')')) {
        Some(rest) => rest == "test" || rest.starts_with("any(test,") || rest.starts_with("all(test,"),
        None => false,
    }
}

/// `mod name ;` at `b[j..]` (a test-only module file declared with `#[cfg(test)]`).
fn dev_mod_decl(b: &[char], j: usize) -> Option<String> {
    let mut k = j;
    let word = |k: &mut usize| -> Option<String> {
        let start = *k;
        while *k < b.len() && (b[*k].is_alphanumeric() || b[*k] == '_') {
            *k += 1;
        }
        (*k > start).then(|| b[start..*k].iter().collect())
    };
    if word(&mut k)? != "mod" {
        return None;
    }
    while k < b.len() && b[k].is_whitespace() {
        k += 1;
    }
    let name = word(&mut k)?;
    while k < b.len() && b[k].is_whitespace() {
        k += 1;
    }
    (k < b.len() && b[k] == ';').then_some(name)
}

/// Character ranges of `#[cfg(test)]`/`#[test]` items in `code` (comments
/// removed, string bodies blanked) and the test-module file names declared
/// with `#[cfg(test)] mod name;`.
fn dev_test_ranges(code: &str) -> (Vec<(usize, usize)>, Vec<String>) {
    let b: Vec<char> = code.chars().collect();
    let n = b.len();
    let mut out = Vec::new();
    let mut mods = Vec::new();
    let mut i = 0;
    while i < n {
        if b[i] != '#' {
            i += 1;
            continue;
        }
        let Some(ae) = dev_attribute_end(&b, i) else {
            i += 1;
            continue;
        };
        let attr: String = b[i + 1..ae].iter().collect();
        let inside = attr.trim().trim_start_matches('[').trim_end_matches(']');
        if !dev_is_test_attr(inside) {
            i = ae;
            continue;
        }
        let mut j = ae;
        loop {
            while j < n && b[j].is_whitespace() {
                j += 1;
            }
            if j < n && b[j] == '#' {
                if let Some(ae2) = dev_attribute_end(&b, j) {
                    j = ae2;
                    continue;
                }
            }
            break;
        }
        if let Some(name) = dev_mod_decl(&b, j) {
            mods.push(name);
            let mut k = j;
            while k < n && b[k] != ';' {
                k += 1;
            }
            let end = (k + 1).min(n);
            out.push((i, end));
            i = end.max(i + 1);
            continue;
        }
        let base_depth: i32 = b[..i].iter().fold(0, |d, &c| match c {
            '{' => d + 1,
            '}' => d - 1,
            _ => d,
        });
        let mut k = j;
        let (mut brace, mut paren, mut bracket, mut seen_brace) = (0i32, 0i32, 0i32, false);
        let mut end = n;
        while k < n {
            match b[k] {
                '{' => {
                    brace += 1;
                    seen_brace = true;
                }
                '}' => {
                    if brace > 0 {
                        brace -= 1;
                        if seen_brace && brace == 0 {
                            k += 1;
                            while k < n && b[k].is_whitespace() {
                                k += 1;
                            }
                            if k < n && b[k] == ';' {
                                k += 1;
                            }
                            end = k;
                            break;
                        }
                    } else {
                        end = k;
                        break;
                    }
                }
                '(' => paren += 1,
                ')' => paren -= 1,
                '[' => bracket += 1,
                ']' => bracket -= 1,
                ';' if !seen_brace && paren <= 0 && bracket <= 0 => {
                    end = k + 1;
                    break;
                }
                ',' if !seen_brace && paren <= 0 && bracket <= 0 && base_depth > 0 => {
                    end = k + 1;
                    break;
                }
                _ => {}
            }
            k += 1;
        }
        out.push((i, end));
        i = end.max(i + 1);
    }
    (out, mods)
}

fn dev_blank(code: &str, ranges: &[(usize, usize)]) -> String {
    let mut b: Vec<char> = code.chars().collect();
    let n = b.len();
    for &(a, z) in ranges {
        for c in b.iter_mut().take(z.min(n)).skip(a) {
            if *c != '\n' {
                *c = ' ';
            }
        }
    }
    b.into_iter().collect()
}

fn dev_line_of(code: &str, off: usize) -> usize {
    code.chars().take(off).filter(|&c| c == '\n').count() + 1
}

/// Character positions of the `""` placeholders the lexer writes for each
/// string literal, in source order (one per entry of `lx.literals`).
fn dev_lit_placeholders(code: &str) -> Vec<usize> {
    let b: Vec<char> = code.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == '"' && b[i + 1] == '"' {
            out.push(i);
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

/// True when `b[i..]` starts with the whole identifier `concat`.
fn dev_concat_ident(b: &[char], i: usize) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let n = b.len();
    i + 6 <= n
        && b[i] == 'c' && b[i + 1] == 'o' && b[i + 2] == 'n' && b[i + 3] == 'c' && b[i + 4] == 'a' && b[i + 5] == 't'
        && (i == 0 || !is_ident(b[i - 1]))
        && (i + 6 >= n || !is_ident(b[i + 6]))
}

/// Parse the element list of a `concat!(...)` / nested array up to `close`:
/// string literals, nested `concat!(...)` calls and arrays of those. Returns
/// the index just after `close` and collects literal indices in `out`.
fn dev_parse_concat_seq(
    b: &[char],
    mut m: usize,
    close: char,
    ph: &[usize],
    lits: &[(usize, String)],
    out: &mut Vec<usize>,
) -> Option<usize> {
    loop {
        while m < b.len() && b[m].is_whitespace() {
            m += 1;
        }
        if m >= b.len() {
            return None;
        }
        if b[m] == close {
            return Some(m + 1);
        }
        if b[m] == '"' && b.get(m + 1) == Some(&'"') {
            let idx = ph.binary_search(&m).ok()?;
            if idx >= lits.len() {
                return None;
            }
            out.push(idx);
            m += 2;
        } else if b[m] == '[' {
            m = dev_parse_concat_seq(b, m + 1, ']', ph, lits, out)?;
        } else if dev_concat_ident(b, m) {
            m += 6;
            while m < b.len() && b[m].is_whitespace() {
                m += 1;
            }
            if b.get(m) != Some(&'!') {
                return None;
            }
            m += 1;
            while m < b.len() && b[m].is_whitespace() {
                m += 1;
            }
            if b.get(m) != Some(&'(') {
                return None;
            }
            m = dev_parse_concat_seq(b, m + 1, ')', ph, lits, out)?;
        } else {
            return None;
        }
        while m < b.len() && b[m].is_whitespace() {
            m += 1;
        }
        if m >= b.len() {
            return None;
        }
        if b[m] == close {
            return Some(m + 1);
        }
        if b[m] != ',' {
            return None;
        }
        m += 1;
    }
}

/// The effective literal strings of `code`: a pure string-literal `concat!(...)`
/// call (including nested `concat!` calls and arrays of literal pieces) is
/// compacted into one string at the macro's line; every other literal stays as
/// written. Literal contents keep their raw escapes, so either separator form
/// matches.
fn dev_effective_literals(code: &str, lits: &[(usize, String)]) -> Vec<(usize, String)> {
    let b: Vec<char> = code.chars().collect();
    let n = b.len();
    let ph = dev_lit_placeholders(code);
    if ph.len() != lits.len() {
        return lits.to_vec();
    }
    let mut consumed = vec![false; lits.len()];
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < n {
        if b[i] == '"' && b.get(i + 1) == Some(&'"') {
            i += 2;
            continue;
        }
        if dev_concat_ident(&b, i) {
            let mut j = i + 6;
            while j < n && b[j].is_whitespace() {
                j += 1;
            }
            if j < n && b[j] == '!' {
                j += 1;
                while j < n && b[j].is_whitespace() {
                    j += 1;
                }
                if j < n && b[j] == '(' {
                    let mut depth = 0usize;
                    let mut k = j;
                    while k < n {
                        if b[k] == '"' && b.get(k + 1) == Some(&'"') {
                            k += 2;
                            continue;
                        }
                        if b[k] == '(' {
                            depth += 1;
                        } else if b[k] == ')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        k += 1;
                    }
                    if k < n {
                        let mut pieces: Vec<usize> = Vec::new();
                        if let Some(end) = dev_parse_concat_seq(&b, j + 1, ')', &ph, lits, &mut pieces) {
                            if end == k + 1 && !pieces.is_empty() {
                                let mut s = String::new();
                                for &idx in &pieces {
                                    consumed[idx] = true;
                                    s.push_str(&lits[idx].1);
                                }
                                let line = b[..i].iter().filter(|&&c| c == '\n').count() + 1;
                                out.push((line, s));
                                i = k + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    for (idx, (line, s)) in lits.iter().enumerate() {
        if !consumed[idx] {
            out.push((*line, s.clone()));
        }
    }
    out
}

/// True when `line` (whitespace ignored) names `env!(` or `option_env!(` as a
/// whole identifier, with any spacing between the name, `!` and `(`.
fn dev_env_call(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    for pat in ["option_env!(", "env!("] {
        let mut from = 0;
        while let Some(off) = compact[from..].find(pat) {
            let idx = from + off;
            if idx == 0 || !compact[..idx].chars().next_back().is_some_and(is_ident) {
                return true;
            }
            from = idx + 1;
        }
    }
    false
}

/// `env!("CARGO_MANIFEST_DIR")` / `option_env!("CARGO_MANIFEST_DIR")` with the
/// macro on the literal's line or on the nearest preceding code line (blank
/// and comment-only lines between are skipped: the lexer blanks comments);
/// allows `env ! (` and a line break between `env!` and `(`. A macro on the
/// next line or behind another code line does not count.
fn dev_manifest_dir_hit(mlines: &[&str], line: usize) -> bool {
    let Some(same) = line.checked_sub(1).and_then(|i| mlines.get(i)) else { return false };
    if dev_env_call(same) {
        return true;
    }
    let mut idx = line.checked_sub(2);
    let mut prev = "";
    while let Some(i) = idx {
        let l = mlines.get(i).copied().unwrap_or("");
        if !l.trim().is_empty() {
            prev = l;
            break;
        }
        idx = i.checked_sub(1);
    }
    if prev.is_empty() {
        return false;
    }
    dev_env_call(prev) || dev_env_call(&format!("{prev}\n{same}"))
}

/// All dev-assumption hits in one non-test source text.
fn dev_hits_in_file(file: &str, text: &str) -> Vec<DevHit> {
    let lx = lex(text);
    let (ranges, _) = dev_test_ranges(&lx.code);
    let test_lines: Vec<(usize, usize)> = ranges.iter().map(|&(a, z)| (dev_line_of(&lx.code, a), dev_line_of(&lx.code, a.max(z.saturating_sub(1))))).collect();
    let in_test = |line: usize| test_lines.iter().any(|&(a, z)| line >= a && line <= z);
    let masked = dev_blank(&lx.code, &ranges);
    let mlines: Vec<&str> = masked.split('\n').collect();
    let rlines: Vec<&str> = text.split('\n').collect();
    let rline = |n: usize| rlines.get(n.saturating_sub(1)).map_or("", |s| s.trim()).to_string();
    let mut hits = Vec::new();
    let store_owner = file == "mbench-detect/src/config.rs" || file == "mbench-detect/src/out.rs";
    for (i, ml) in mlines.iter().enumerate() {
        let ln = i + 1;
        // The masked code already blanked every test-only range character by
        // character, so a production item sharing a line with a cfg(test) item
        // is still seen here.
        for id in DEV_IDENTIFIERS {
            if has_ident(ml, id) {
                hits.push(DevHit { file: file.to_string(), line: ln, rule: "ident", detail: id.to_string(), text: rline(ln) });
            }
        }
        if !store_owner && ml.contains(".join(") {
            let store_id = has_ident(ml, "STORE_DIR") || has_ident(ml, "LEGACY_STORE_DIR");
            let lit_store = lx.literals.iter().any(|(l, s)| *l == ln && !in_test(*l) && (s == "mbench" || s == "lbench"));
            if store_id || lit_store {
                hits.push(DevHit { file: file.to_string(), line: ln, rule: "store-dir", detail: if store_id { "STORE_DIR" } else { "join mbench" }.to_string(), text: rline(ln) });
            }
        }
    }
    for (ln, s) in dev_effective_literals(&lx.code, &lx.literals) {
        if in_test(ln) {
            continue;
        }
        let low = s.to_ascii_lowercase();
        let games = low.contains(r"games\\larp") || low.contains(r"games\larp") || low.contains("games/larp");
        if games {
            hits.push(DevHit { file: file.to_string(), line: ln, rule: "literal", detail: s.clone(), text: rline(ln) });
        }
        if low.contains(r"\\main\\") || low.contains("\\main\\") || low.contains("/main/") {
            hits.push(DevHit { file: file.to_string(), line: ln, rule: "main-substring", detail: s.clone(), text: rline(ln) });
        }
        if s == "CARGO_MANIFEST_DIR" && dev_manifest_dir_hit(&mlines, ln) {
            hits.push(DevHit { file: file.to_string(), line: ln, rule: "manifest-dir", detail: "env!(CARGO_MANIFEST_DIR)".into(), text: rline(ln) });
        }
    }
    hits
}

/// Non-test production source files under `crates/*/src`, with test-only
/// module files (`#[cfg(test)] mod tests;`) excluded.
fn dev_sources() -> Vec<(String, String)> {
    let mut ps = Vec::new();
    rust_files(&workspace().join("crates"), &mut ps);
    let mut files: Vec<(PathBuf, String)> = ps.into_iter().filter(|p| is_src_file(p) && !is_testkit(p) && !is_test_file(p)).map(|p| {
        let t = std::fs::read_to_string(&p).unwrap();
        (p, t)
    }).collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut skip: Vec<PathBuf> = Vec::new();
    for (p, t) in &files {
        let lx = lex(t);
        let (_, mods) = dev_test_ranges(&lx.code);
        for name in mods {
            let dir = p.parent().expect("source parent").to_path_buf();
            for cand in [dir.join(format!("{name}.rs")), dir.join(name).join("mod.rs")] {
                if cand.is_file() {
                    skip.push(cand);
                }
            }
        }
    }
    files.into_iter().filter(|(p, _)| !skip.contains(p)).map(|(p, t)| (rel_crates(&p), t)).collect()
}

/// Logical PowerShell lines: physical lines joined across a trailing backtick
/// continuation or a trailing binary `+`. Each entry is (first physical line
/// number, joined text).
fn dev_ps_logical_lines(text: &str) -> Vec<(usize, String)> {
    let raw: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let start = i + 1;
        let mut line = raw[i].to_string();
        loop {
            let t = line.trim_end();
            if t.trim_start().starts_with('#') {
                break;
            }
            if let Some(stripped) = t.strip_suffix('`') {
                line = stripped.to_string();
            } else if t.ends_with('+') {
                line = t.to_string();
            } else {
                break;
            }
            if i + 1 >= raw.len() {
                break;
            }
            i += 1;
            line.push(' ');
            line.push_str(raw[i].trim_start());
        }
        out.push((start, line));
        i += 1;
    }
    out
}

/// Compact a PowerShell logical line for matching: join string pieces split by
/// `+` (any spacing around `+`, single or double quotes) and lower-case.
fn dev_ps_compact(t: &str) -> String {
    let mut s: Vec<char> = t.chars().collect();
    loop {
        let mut hit = None;
        let mut i = 0;
        while i < s.len() {
            let q = s[i];
            if q == '\'' || q == '"' {
                let mut j = i + 1;
                while j < s.len() && (s[j] == ' ' || s[j] == '\t') {
                    j += 1;
                }
                if j < s.len() && s[j] == '+' {
                    j += 1;
                    while j < s.len() && (s[j] == ' ' || s[j] == '\t') {
                        j += 1;
                    }
                    if j < s.len() && s[j] == q {
                        hit = Some((i, j));
                        break;
                    }
                }
            }
            i += 1;
        }
        match hit {
            Some((i, j)) => {
                s.drain(i..=j);
            }
            None => break,
        }
    }
    s.into_iter().collect::<String>().to_ascii_lowercase()
}

/// Dev-assumption hits in `tools/run-test.ps1`. The script has no inline
/// probe/test blocks (tools/run-test-probes.ps1 loads its pure functions by
/// AST), so every non-comment logical line is production code. Any
/// `Games\Larp` literal (single, doubled or forward-slash, split with any
/// spacing or a backtick/operator continuation) fires, not only the
/// test/runs fallback shapes.
fn dev_ps_hits(text: &str) -> Vec<DevHit> {
    let file = "tools/run-test.ps1";
    let raw: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut hits = Vec::new();
    for (start, line) in dev_ps_logical_lines(text) {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let compact = dev_ps_compact(t);
        let dev = compact.matches(r"games\larp").count() + compact.matches(r"games\\larp").count() + compact.matches("games/larp").count();
        let src_line = raw.get(start - 1).map_or(t, |l| l.trim()).to_string();
        for _ in 0..dev {
            hits.push(DevHit { file: file.to_string(), line: start, rule: "ps-dev-fallback", detail: "Games\\Larp".into(), text: src_line.clone() });
        }
        if compact.contains("-match") && compact.contains(r"\main") {
            hits.push(DevHit { file: file.to_string(), line: start, rule: "ps-main-regex", detail: "main regex".into(), text: src_line });
        }
    }
    hits
}

/// Unallowlisted hit messages plus the indices of allowlist entries whose
/// exact (file, rule, detail, trimmed line) count did not match.
fn dev_allow_hits(hits: &[DevHit], allow: &[DevAllow]) -> (Vec<String>, Vec<usize>) {
    let mut used = vec![0usize; allow.len()];
    let mut bad = Vec::new();
    for h in hits {
        let text = h.text.trim();
        let mut ok = false;
        for (i, a) in allow.iter().enumerate() {
            if a.file == h.file && a.rule == h.rule && a.detail == h.detail && a.line == text {
                used[i] += 1;
                if used[i] <= a.count {
                    ok = true;
                }
            }
        }
        if !ok {
            bad.push(format!("{}:{} [{}] {}: {}", h.file, h.line, h.rule, h.detail, h.text));
        }
    }
    let stale = used.iter().enumerate().filter(|(i, n)| **n != allow[*i].count).map(|(i, _)| i).collect();
    (bad, stale)
}

#[test]
fn no_dev_assumptions_gate() {
    let files = dev_sources();
    assert!(files.len() > 50, "sources not found ({})", files.len());
    assert!(files.iter().any(|(f, _)| f == "mbench-sweep/src/paths.rs"));
    assert!(files.iter().any(|(f, _)| f == "mbench-ui/src/host.rs"));
    assert!(!files.iter().any(|(f, _)| f.starts_with("mbench-testkit/") || f.contains("/tests/") || f == "mbench-setup/src/tests.rs"), "test source in scope");
    let mut hits = Vec::new();
    for (f, t) in &files {
        hits.extend(dev_hits_in_file(f, t));
    }
    let ps = std::fs::read_to_string(workspace().join("tools").join("run-test.ps1")).unwrap();
    hits.extend(dev_ps_hits(&ps));
    assert!(ps.contains("function Get-BenchRootsDecision"), "run-test.ps1 not the launch tool");
    let (bad, stale) = dev_allow_hits(&hits, &DEV_ALLOW);
    assert!(bad.is_empty(), "dev assumptions outside the allowlist:\n{}", bad.join("\n"));
    assert!(stale.is_empty(), "stale allowlist entries: {:?}", stale.iter().map(|&i| (DEV_ALLOW[i].file, DEV_ALLOW[i].rule, DEV_ALLOW[i].line)).collect::<Vec<_>>());
    assert!(DEV_ALLOW.iter().all(|a| !a.finding.is_empty() && !a.slice.is_empty() && !a.line.is_empty() && !a.rule.is_empty() && !a.detail.is_empty() && a.count >= 1));
    assert_eq!(DEV_ALLOW.len(), 0, "allowlist changed");
}

#[test]
fn no_dev_assumptions_gate_probes() {
    let f = "mbench-logs/src/x.rs";
    for (rule, src) in [
        ("ident", "let a = DEV_BENCH_ROOT;"),
        ("ident", "let a = DEV_RUNS_ROOT;"),
        ("ident", "let a = DEV_PRESENTMON;"),
        ("ident", "let a = TEST_ROOT;"),
        ("ident", "let a = RUNS_DIR;"),
        ("literal", concat!(r#"let p = r"C:"#, r#"\Games\Larp\test";"#)),
        ("literal", r#"let p = "C:\\Games\\Larp\\test";"#),
        ("literal", concat!(r#"let p = "C:"#, r#"/Games/Larp/test";"#)),
        ("main-substring", r#"let m = lower.contains("\\main\\");"#),
        ("main-substring", r#"let m = lower.contains(r"\main\");"#),
        ("manifest-dir", r#"let m = Path::new(env!("CARGO_MANIFEST_DIR"));"#),
        ("manifest-dir", "let m = Path::new(env!(\n    \"CARGO_MANIFEST_DIR\"\n));"),
        ("manifest-dir", "let m = Path::new(option_env!(\n    \"CARGO_MANIFEST_DIR\"\n));"),
        ("manifest-dir", "let m = env ! ( \"CARGO_MANIFEST_DIR\" );"),
        ("manifest-dir", "let m = Path::new(option_env ! (\n    \"CARGO_MANIFEST_DIR\"\n));"),
        ("store-dir", "let s = la.join(mbench_detect::config::STORE_DIR);"),
        ("store-dir", r#"let s = la.join("mbench");"#),
    ] {
        let hits = dev_hits_in_file(f, src);
        assert!(hits.iter().any(|h| h.rule == rule), "{rule}: {src}: {hits:?}");
    }
    // concat!-split dev literals are compacted before matching (escaped and
    // raw forms, single or multiple pieces, nested concat! and array pieces).
    for src in [
        r#"let p = concat!("C:\\Games\\", "Larp\\test");"#,
        r#"let p = concat!(r"C:\Games\", r"Larp\test");"#,
        r#"let p = concat!("C:", "\\Games\\", "Larp\\main\\x");"#,
        r#"let p = concat!(concat!("C:\\Games\\", "Larp\\test"));"#,
        r#"let p = concat!(["C:\\Games\\", "Larp\\test"]);"#,
        r#"let p = concat!(r"C:\Games\", ["Larp\\", "main\\x"]);"#,
    ] {
        let hits = dev_hits_in_file(f, src);
        assert!(hits.iter().any(|h| h.rule == "literal"), "concat split literal missed: {src}: {hits:?}");
        assert_eq!(hits.iter().filter(|h| h.rule == "literal").count(), 1, "concat pieces must yield one hit: {src}: {hits:?}");
    }
    // The manifest-dir check looks at the literal's line and the nearest code
    // line before it: blank/comment lines between do not hide the macro, while
    // an unrelated macro on the next line or a code line in between does not count.
    assert!(dev_hits_in_file(f, "let s = \"CARGO_MANIFEST_DIR\";\nlet m = env!(\"OTHER\");\n").iter().all(|h| h.rule != "manifest-dir"));
    assert!(dev_hits_in_file(f, "let s = \"CARGO_MANIFEST_DIR\";\n").is_empty());
    for src in [
        "let m = env!(\n    // explanation\n    \"CARGO_MANIFEST_DIR\"\n);\n",
        "let m = option_env!(\n\n    /* note */\n    \"CARGO_MANIFEST_DIR\"\n);\n",
        "let m = env!(\n\n\n    \"CARGO_MANIFEST_DIR\"\n);\n",
    ] {
        assert!(dev_hits_in_file(f, src).iter().any(|h| h.rule == "manifest-dir"), "comment/blank gap missed: {src}");
    }
    assert!(dev_hits_in_file(f, "let m = env!(\"OTHER\");\nlet x = 1;\nlet s = \"CARGO_MANIFEST_DIR\";\n").iter().all(|h| h.rule != "manifest-dir"));
    assert!(dev_hits_in_file(f, "let m = env!(\n    let x = 1;\n    \"CARGO_MANIFEST_DIR\"\n);\n").iter().all(|h| h.rule != "manifest-dir"));
    // Comments, literals that merely spell an identifier, and the store_dir
    // owner files do not fire.
    assert!(dev_hits_in_file(f, concat!(r#"// DEV_BENCH_ROOT "C:"#, r#"\Games\Larp" "\main\" env!("CARGO_MANIFEST_DIR")"#)).is_empty());
    assert!(dev_hits_in_file(f, r#"let a = "DEV_BENCH_ROOT";"#).is_empty());
    assert!(!dev_hits_in_file("mbench-detect/src/config.rs", "let s = local_appdata.join(STORE_DIR);").iter().any(|h| h.rule == "store-dir"));
    // cfg(test) modules/items, #[test] functions and testkit seams are test
    // source; cfg(not(test)) is production and still fires.
    for src in [
        "#[cfg(test)]\nmod tests {\n    let a = DEV_BENCH_ROOT;\n    let p = r\"C:\\Games\\Larp\\test\";\n    let m = env!(\"CARGO_MANIFEST_DIR\");\n}\n",
        "#[cfg(test)]\nfn helper() { let a = DEV_BENCH_ROOT; }\n",
        "#[test]\nfn t() { let p = r\"C:\\Games\\Larp\\test\"; }\n",
        "#[cfg(any(test, feature = \"testkit\"))]\nimpl X { fn for_test() { let a = DEV_BENCH_ROOT; } }\n",
        "struct S {\n    #[cfg(test)]\n    seam: Option<u8>,\n    prod: u8,\n}\n",
    ] {
        assert!(dev_hits_in_file(f, src).is_empty(), "{src}");
    }
    let prod = dev_hits_in_file(f, "#[cfg(not(test))]\nfn prod() { let a = DEV_BENCH_ROOT; }\n");
    assert_eq!(prod.len(), 1, "{prod:?}");
    let field = dev_hits_in_file(f, "struct S {\n    #[cfg(test)]\n    seam: Option<u8>,\n    prod: u8,\n}\nlet p = DEV_RUNS_ROOT;\n");
    assert_eq!(field.iter().map(|h| h.line).collect::<Vec<_>>(), [6]);
    let after_mod = dev_hits_in_file(f, "#[cfg(test)]\nmod tests { fn t() { let _ = DEV_BENCH_ROOT; } }\nlet p = DEV_RUNS_ROOT;\n");
    assert_eq!(after_mod.iter().map(|h| (h.line, h.detail.as_str())).collect::<Vec<_>>(), [(3, "DEV_RUNS_ROOT")]);
    let (_, mods) = dev_test_ranges("#[cfg(test)]\nmod tests;\n");
    assert_eq!(mods, ["tests"]);
    let (_, no_mod) = dev_test_ranges("#[cfg(test)]\nmod tests {\n}\n");
    assert!(no_mod.is_empty());
    // Allowlist matching is exact on (file, rule, detail, trimmed line) and
    // count: an entry allows only its exact hit, a wrong file/rule/detail/line
    // or a stale entry fails, and extra hits on an allowed line fail too.
    let src = "let a = DEV_BENCH_ROOT;";
    let hits = dev_hits_in_file(f, src);
    let ok = [DevAllow { file: f, rule: "ident", detail: "DEV_BENCH_ROOT", line: src, count: 1, finding: "probe", slice: "S9" }];
    assert_eq!(dev_allow_hits(&hits, &ok), (Vec::new(), Vec::new()));
    let wrong_file = [DevAllow { file: "mbench-logs/src/other.rs", rule: "ident", detail: "DEV_BENCH_ROOT", line: src, count: 1, finding: "probe", slice: "S9" }];
    assert_eq!(dev_allow_hits(&hits, &wrong_file).0.len(), 1);
    assert_eq!(dev_allow_hits(&hits, &wrong_file).1, [0]);
    let wrong_rule = [DevAllow { file: f, rule: "literal", detail: "DEV_BENCH_ROOT", line: src, count: 1, finding: "probe", slice: "S9" }];
    assert_eq!(dev_allow_hits(&hits, &wrong_rule).0.len(), 1);
    assert_eq!(dev_allow_hits(&hits, &wrong_rule).1, [0]);
    let stale = [DevAllow { file: f, rule: "ident", detail: "DEV_RUNS_ROOT", line: src, count: 1, finding: "probe", slice: "S9" }];
    assert_eq!(dev_allow_hits(&hits, &stale).0.len(), 1);
    assert_eq!(dev_allow_hits(&hits, &stale).1, [0]);
    // Substring matching is gone: a hit whose text merely contains the allowed
    // line (or a different line ending with it) is not allowed.
    let substring_hit = [DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: format!("let b = 1; {src}") }];
    assert_eq!(dev_allow_hits(&substring_hit, &ok).0.len(), 1);
    assert_eq!(dev_allow_hits(&substring_hit, &ok).1, [0]);
    // A new hit on an allowed line (another rule/detail, or an extra
    // occurrence past the count) fails.
    let new_on_line = [
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
        DevHit { file: f.into(), line: 1, rule: "literal", detail: concat!(r"C:", r"\Games\Larp\test").into(), text: src.into() },
    ];
    let (bad, stale) = dev_allow_hits(&new_on_line, &ok);
    assert_eq!(bad.len(), 1, "a new hit on an allowed line must fail: {bad:?}");
    assert!(stale.is_empty(), "the original allowed hit was present: {stale:?}");
    let twice = [
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
    ];
    let (bad2, stale2) = dev_allow_hits(&twice, &ok);
    assert_eq!(bad2.len(), 1, "a second occurrence past the count must fail: {bad2:?}");
    assert_eq!(stale2, [0], "the occurrence count differs from the allow entry");
    // A count of 2 allows two exact hits and flags a third.
    let ok2 = [DevAllow { file: f, rule: "ident", detail: "DEV_BENCH_ROOT", line: src, count: 2, finding: "probe", slice: "S9" }];
    assert_eq!(dev_allow_hits(&twice, &ok2), (Vec::new(), Vec::new()));
    let thrice = [
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
        DevHit { file: f.into(), line: 1, rule: "ident", detail: "DEV_BENCH_ROOT".into(), text: src.into() },
    ];
    assert_eq!(dev_allow_hits(&thrice, &ok2).0.len(), 1, "a third occurrence fails");
    // A hidden hit on an allowed line with a different detail fails even when
    // the allowed hit is also present (per-rule/detail matching, not line-only).
    let (bad_line, stale_line) = dev_allow_hits(&new_on_line, &ok);
    assert_eq!((bad_line.len(), stale_line.len()), (1, 0));
    // PowerShell script probes: ANY Games\Larp literal fires (split, single,
    // double-slash or forward-slash), comments do not, and the legacy
    // main-install regex fires.
    let ps = [
        r"$devBench = ('C:\Games\' + 'Larp\test\Larp')",
        r"$devRuns = ('C:\Games\' + 'Larp\benchmark\runs')",
        r"$devMain = ('C:\Games\' + 'Larp\' + 'main')",
        concat!(r"$arbitrary = 'C:", r"\Games\Larp\whatever'"),
        r"$relative = 'Games\Larp\data'",
        concat!(r"$fwd = 'C:", r"/Games/Larp/x'"),
        r"$dbl = 'C:\\Games\\Larp\\x'",
        r"if ($Path -match '\\main(\\|$)') { }",
        concat!(r"# C:", r"\Games\Larp\test\Larp in a comment"),
        r"$ok = ('C:\Games\' + 'Other\x')",
    ].join("\n");
    let ph = dev_ps_hits(&ps);
    assert_eq!(ph.iter().filter(|h| h.rule == "ps-dev-fallback").count(), 7, "{ph:?}");
    assert_eq!(ph.iter().filter(|h| h.rule == "ps-main-regex").count(), 1, "{ph:?}");
    assert!(dev_ps_hits("# C:\\Games\\Larp\\test\\Larp").is_empty());
    // Two dev literals on one PS line are two hits; an allow count of one fails.
    let two_ps = dev_ps_hits(concat!(r"$a = 'C:", r"\Games\Larp\a'; $b = 'C:", r"\Games\Larp\b'"));
    assert_eq!(two_ps.len(), 2, "{two_ps:?}");
    let ps_ok = [DevAllow { file: "tools/run-test.ps1", rule: "ps-dev-fallback", detail: "Games\\Larp", line: r"$devMain = ('C:\Games\' + 'Larp\' + 'main')", count: 1, finding: "probe", slice: "S9" }];
    let one_ps = dev_ps_hits(r"$devMain = ('C:\Games\' + 'Larp\' + 'main')");
    assert_eq!(dev_allow_hits(&one_ps, &ps_ok), (Vec::new(), Vec::new()));
    // Different spacing around + and backtick / + line continuations do not evade.
    let ps_split = [
        r"$a = ('C:\Games\' + 'Larp\test')",
        r"$b = ('C:\Games\'+'Larp\test')",
        r"$c = ('C:\Games\'   +    'Larp\test')",
        "$d = ('C:\\Games\\' + `",
        "    'Larp\\test')",
        "$e = ('C:\\Games\\' +`",
        "    'Larp\\test')",
        "$f = ('C:\\Games\\' +",
        "    'Larp\\test')",
    ].join("\n");
    let sh = dev_ps_hits(&ps_split);
    assert_eq!(sh.iter().filter(|h| h.rule == "ps-dev-fallback").count(), 6, "{sh:?}");
    assert_eq!(sh.iter().map(|h| h.line).collect::<Vec<_>>(), vec![1, 2, 3, 4, 6, 8], "{sh:?}");
    let ps_cont_ok = dev_ps_hits("$x = `\n    'nothing dev'");
    assert!(ps_cont_ok.is_empty(), "{ps_cont_ok:?}");
    let two_line = concat!(r"$a = 'C:", r"\Games\Larp\a'; $b = 'C:", r"\Games\Larp\b'");
    let ps_two_ok = [DevAllow { file: "tools/run-test.ps1", rule: "ps-dev-fallback", detail: "Games\\Larp", line: two_line, count: 1, finding: "probe", slice: "S9" }];
    let (bad_ps, stale_ps) = dev_allow_hits(&dev_ps_hits(two_line), &ps_two_ok);
    assert_eq!(bad_ps.len(), 1, "a second PS hit past the count fails: {bad_ps:?}");
    assert_eq!(stale_ps, [0], "the PS occurrence count differs from the allow entry");
}
