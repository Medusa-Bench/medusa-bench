// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench submit --prepare` through the real binary (V1-7a), plus the
//! source checks of V1-7 A4 and the V1-7a acceptance: no network API or
//! crate in mbench-submit, no V1-7a source naming mbench-pack or
//! mbench-vicehook, and the SR11 gate functions byte-identical to the V1-7a
//! base `54f117c`.

use mbench_core::{MeterWindow, SafeSchema, UnparsedCounts, Variant, WindowsDoc, IN_WORLD_DRAWS, WINDOWS_SCHEMA};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(exe()).args(args).output().unwrap()
}

fn os(s: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(s)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn doc(fps: f64) -> WindowsDoc {
    let windows = (0..12u32)
        .map(|i| MeterWindow {
            seq: i,
            t_end_ms: i64::from(i + 1) * 5000,
            n_frames: Some((fps * 5.0).round() as u32),
            fps,
            ms_per_frame: 1000.0 / fps,
            draws: Some(1000),
            busy_pct: None,
            dropped: None,
            being_made: None,
            indirect: None,
            iv: None,
            vram: None,
            segment: 0,
            in_world: true,
            in_break: false,
        })
        .collect();
    WindowsDoc {
        schema: SafeSchema::new(WINDOWS_SCHEMA).unwrap(),
        variant: Variant::LarpCanonical,
        session_date: mbench_core::SafeDate::new("2026-12-09"),
        in_world_draws: IN_WORLD_DRAWS,
        windows,
        events: vec![],
        segments: vec![],
        unparsed: UnparsedCounts::default(),
        flags: vec![],
    }
}

/// A run folder written by `mbench report`.
fn report_run(t: &Path) -> PathBuf {
    let ls: Vec<_> = (0..4)
        .map(|i| serde_json::json!({"id": format!("a{i}"), "arm": "A", "block": 1, "role": "measured", "windows": {"kind": "embedded", "doc": doc(50.0 + i as f64)}, "fg_configured": "off", "presentmon": false}))
        .collect();
    let inp = tk::put(t, "in.json", serde_json::to_vec(&serde_json::json!({"schema": "mbench-runinput/1", "launches": ls})).unwrap());
    let out = tk::mkdir(t, "run");
    let o = run(&[os("report"), inp.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    out
}

/// A4 through the binary: the printed preview holds the exact bytes of every
/// promoted file; a second run into the same folder is refused (6); usage
/// errors are 2; a legacy run folder is refused (3) with nothing written.
#[test]
fn submit_prepare_prints_the_written_bytes() {
    let t = tk::temp();
    let r = report_run(t.path());
    let out = tk::mkdir(t.path(), "bundle");
    let o = run(&[os("submit"), os("--prepare"), os("--run"), r.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(names(&out), ["diagnostics.json", "evidence.json", "manifest.sha256", "run.json"]);
    let stdout = String::from_utf8(o.stdout).unwrap();
    for f in ["run.json", "evidence.json", "diagnostics.json", "manifest.sha256"] {
        let bytes = std::fs::read(out.join(f)).unwrap();
        let head = format!("=== {f} ({} bytes) ===\n", bytes.len());
        let s = stdout.find(&head).unwrap_or_else(|| panic!("{f} not in the preview")) + head.len();
        assert_eq!(&stdout.as_bytes()[s..s + bytes.len()], bytes.as_slice(), "{f}");
    }
    assert!(stdout.contains("nothing is uploaded") && stdout.contains("self-built: this hash links your submissions together"));
    assert_eq!(std::fs::read(out.join("evidence.json")).unwrap(), std::fs::read(r.join("evidence.json")).unwrap());
    // Nothing is replaced.
    let o = run(&[os("submit"), os("--prepare"), os("--run"), r.as_os_str(), os("--out"), out.as_os_str()]);
    assert_eq!(o.status.code(), Some(6));
    // Usage: --prepare and --run are required.
    assert_eq!(run(&[os("submit"), os("--run"), r.as_os_str(), os("--out"), out.as_os_str()]).status.code(), Some(2));
    assert_eq!(run(&[os("submit"), os("--prepare"), os("--out"), out.as_os_str()]).status.code(), Some(2));
    // A v1 run folder: SUBMIT_NOT_V2, exit 3, nothing written.
    let v1 = tk::mkdir(t.path(), "v1");
    tk::put(&v1, "run.json", std::fs::read(workspace().join("crates/mbench-report/tests/golden/v1-run-single4.json")).unwrap());
    tk::put(&v1, "evidence.json", std::fs::read(r.join("evidence.json")).unwrap());
    let out2 = tk::mkdir(t.path(), "bundle2");
    let o = run(&[os("submit"), os("--prepare"), os("--run"), v1.as_os_str(), os("--out"), out2.as_os_str()]);
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stderr).contains("SUBMIT_NOT_V2"));
    assert!(names(&out2).is_empty());
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// V1-7 A4: no network API in mbench-submit (no WinHTTP, WinINet or socket
/// use, no networking Windows feature) and no HTTP crate in its normal tree.
#[test]
fn a4_no_network_in_mbench_submit() {
    let dir = workspace().join("crates/mbench-submit");
    let mut files = vec![dir.join("Cargo.toml")];
    rust_files(&dir.join("src"), &mut files);
    assert!(files.len() >= 4);
    let banned = [["win", "http"].concat(), ["win", "inet"].concat(), ["sock", "et"].concat(), ["Tcp", "Stream"].concat(), ["Udp", "Socket"].concat(), ["std::", "net"].concat(), ["Win32_", "Networking"].concat(), ["reqw", "est"].concat(), ["hyp", "er"].concat(), ["ur", "eq"].concat()];
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap().to_lowercase();
        for b in &banned {
            assert!(!t.contains(&b.to_lowercase()), "{}: {b}", f.display());
        }
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let o = Command::new(cargo).current_dir(workspace()).args(["tree", "-p", "mbench-submit", "-e", "normal", "--locked", "--offline", "--prefix", "none"]).output().unwrap();
    assert!(o.status.success());
    let tree = String::from_utf8_lossy(&o.stdout);
    assert!(tree.lines().any(|l| l.starts_with("mbench-submit ")));
    for bad in ["hyper ", "reqwest ", "ureq ", "curl ", "tokio ", "native-tls ", "openssl ", "rustls ", "http ", "mbench-pack ", "mbench-vicehook "] {
        assert!(!tree.lines().any(|l| l.starts_with(bad)), "{bad}in the mbench-submit tree");
    }
}

/// V1-7a acceptance: no V1-7a source file names mbench-pack or
/// mbench-vicehook.
#[test]
fn v1_7a_sources_do_not_use_pack_or_vicehook() {
    let mut files = vec![workspace().join("crates/mbench-core/src/run2.rs"), workspace().join("crates/mbench-report/src/evidence.rs"), workspace().join("crates/mbench-report/src/key.rs")];
    for d in ["crates/mbench-submit/src", "crates/mbench-submit/tests"] {
        rust_files(&workspace().join(d), &mut files);
    }
    files.push(workspace().join("crates/mbench-submit/Cargo.toml"));
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap();
        for n in [["mbench", "_pack"].concat(), ["mbench", "-pack"].concat(), ["mbench", "_vicehook"].concat(), ["mbench", "-vicehook"].concat()] {
            assert!(!t.contains(&n), "{}: {n}", f.display());
        }
    }
    for f in ["crates/mbench-report/Cargo.toml", "crates/mbench-core/Cargo.toml"] {
        let t = std::fs::read_to_string(workspace().join(f)).unwrap();
        assert!(!t.contains(&["mbench", "-pack"].concat()) && !t.contains(&["mbench", "-vicehook"].concat()), "{f}");
    }
}

/// `git args` when it succeeds (no history in the public repository: `None`).
fn git_try(args: &[&str]) -> Option<String> {
    let o = Command::new("git").current_dir(workspace()).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The text of `fn <name>(` up to the next `}` at column 0.
fn fn_text<'a>(text: &'a str, name: &str) -> &'a str {
    let i = text.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("fn {name}"));
    let rest = &text[i..];
    &rest[..rest.find("\n}").unwrap() + 2]
}

/// SECV17-9 A4: the SR11 write-gate functions (patterns, violations, every
/// exemption predicate and the gate test itself) are byte-identical to the
/// V1-7a base, so mbench-submit got no exemption; the gate itself runs over
/// every crate (including mbench-submit) in gates.rs.
#[test]
fn sr11_gate_unchanged_since_the_v1_7a_base() {
    // R2 rename: the base (at the old crate path) differs only by the lbench -> mbench names.
    // The compared functions are vendored (the public repository has no history); where history
    // exists they must equal git's copy, so the baseline cannot drift.
    const FNS: [&str; 10] = ["is_testkit", "is_out_module", "is_fsread", "is_sweep_writer", "write_patterns", "write_violations", "sr11_write_api_grep_gate", "sr11_gate_probes", "sources", "rust_files"];
    let vendored = std::fs::read_to_string(workspace().join("crates/mbench/tests/fixtures/base/sr11-54f117c.txt")).expect("vendored SR11 base");
    let base = match git_try(&["show", "54f117c:crates/lbench/tests/gates.rs"]) {
        Some(t) => {
            let b = t.replace("lbench", "mbench");
            for f in FNS {
                assert_eq!(fn_text(&b, f), fn_text(&vendored, f), "vendored base {f} differs from git history at 54f117c");
            }
            b
        }
        None => vendored,
    };
    let now = std::fs::read_to_string(workspace().join("crates/mbench/tests/gates.rs")).unwrap();
    for f in FNS {
        if f == "write_violations" {
            // Install wizard named edit: one more exemption, `mbench-setup/src/store.rs`
            // (`is_setup_writer`); self-update named edit: one more, `mbench-update/src/write.rs`
            // (`is_update_writer`); both checked below; the rest of the function is byte-identical.
            let want = fn_text(&base, f).replace("|| is_sweep_writer(path) {", "|| is_sweep_writer(path) || is_setup_writer(path) || is_update_writer(path) {");
            assert_eq!(fn_text(&now, f), want, "{f} changed since 54f117c beyond the setup and update exemptions");
            continue;
        }
        assert_eq!(fn_text(&now, f), fn_text(&base, f), "{f} changed since 54f117c");
    }
    let w = fn_text(&now, "is_setup_writer");
    assert!(w.contains("\"mbench-setup\"") && w.contains("\"store.rs\"") && !w.contains("submit"));
    let u = fn_text(&now, "is_update_writer");
    assert!(u.contains(r#"ends_with(p, &["mbench-update", "src", "write.rs"])"#) && !u.contains("submit"), "{u}");
    assert!(!fn_text(&now, "write_violations").contains("submit"));
}
