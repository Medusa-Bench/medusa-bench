// SPDX-License-Identifier: GPL-3.0-or-later
//! S6a binary tests for `mbench vh verify` and `mbench vh state` (S6-3,
//! S6-4): exit codes, JSON schemas, no path in the shareable output, and
//! the CLI wiring of `--bin-baseline` / `--write-bin-baseline`. The built
//! DLL cases need `MBENCH_VICEHOOK_DLL` and skip without it. Every fake tree
//! is written by the test kit under a test temp dir; the child gets its
//! `LOCALAPPDATA` / `TMP` / `TEMP` through `Command::env` (nothing calls
//! `set_var`).

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn real_dll() -> Option<PathBuf> {
    std::env::var_os("MBENCH_VICEHOOK_DLL").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn run(args: &[&std::ffi::OsStr], env: &[(&str, &Path)]) -> Output {
    let mut c = Command::new(exe());
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn s(o: &Output) -> (i32, String, String) {
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("warning: mbench's own folder")).map(|l| format!("{l}\n")).collect())
}

fn verify(dll: &Path, json: bool) -> (i32, String, String) {
    let mut a: Vec<&std::ffi::OsStr> = vec!["vh".as_ref(), "verify".as_ref(), "--dll".as_ref(), dll.as_os_str()];
    if json {
        a.push("--json".as_ref());
    }
    s(&run(&a, &[]))
}

/// S6-3: the built DLL verifies (exit 0, the human line, the JSON schema, no
/// path); a flipped and a truncated copy exit 3 with VH_HASH_MISMATCH.
#[test]
fn s6_3_cli_built_dll() {
    let Some(p) = real_dll() else {
        eprintln!("skipped: MBENCH_VICEHOOK_DLL unset");
        return;
    };
    let (code, out, err) = verify(&p, false);
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("ViceHook 0.6.0, commit 61ea9b7, hash OK, imports OK\n"), "{out}");
    let (code, out, _) = verify(&p, true);
    assert_eq!(code, 0);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((j["schema"].as_str(), j["ok"].as_bool()), (Some("lbench-vh-verify/1"), Some(true)));
    assert_eq!(j["sha256"], "8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c");
    let ps = p.to_string_lossy().to_lowercase();
    assert!(!out.to_lowercase().contains(&ps) && !out.to_lowercase().contains("\\users\\"), "a path in the output");

    let b = std::fs::read(&p).unwrap();
    let t = tk::temp();
    let mut flipped = b.clone();
    flipped[b.len() / 3] ^= 0x10;
    for f in [tk::put(t.path(), "flip\\ViceHook.dll", &flipped), tk::put(t.path(), "trunc\\ViceHook.dll", &b[..b.len() - 1])] {
        let (code, out, err) = verify(&f, true);
        assert_eq!(code, 3, "{err}");
        let j: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!((j["ok"].as_bool(), j["code"].as_str()), (Some(false), Some("VH_HASH_MISMATCH")));
        assert!(err.contains("VH_HASH_MISMATCH") && !err.to_lowercase().contains("\\users\\"), "{err}");
    }
}

/// S6-3 refusals that need no built DLL: a look-alike of another size or
/// hash (3), a directory (3), a junction on the way (3), a missing file (2),
/// a relative path (2). No panic, no path in any output.
#[test]
fn s6_3_cli_refusals() {
    let t = tk::temp();
    let look = tk::put(t.path(), "real\\ViceHook.dll", tk::vh::vh_like_dll());
    let dir = tk::mkdir(t.path(), "dir\\ViceHook.dll");
    tk::junction(&t.path().join("j"), &t.path().join("real"));
    let cases: [(PathBuf, i32, &str); 5] = [
        (look, 3, "VH_HASH_MISMATCH"),
        (dir, 3, "VH_NOT_REGULAR"),
        (t.path().join("j").join("ViceHook.dll"), 3, "VH_NOT_REGULAR"),
        (t.path().join("none.dll"), 2, "VH_DLL_NOT_FOUND"),
        (PathBuf::from("ViceHook.dll"), 2, "VH_PATH_REJECTED"),
    ];
    for (p, want, codew) in cases {
        let (code, out, err) = verify(&p, false);
        assert_eq!((code, out.as_str()), (want, ""), "{}: {err}", p.display());
        assert!(err.starts_with(&format!("error: {codew}: ")), "{err}");
        assert!(!err.contains("panicked"), "{err}");
        assert!(!err.to_lowercase().contains("\\users\\") && !err.contains("lbench-test-"), "a path in: {err}");
    }
}

struct Fake {
    t: tk::TempDir,
    pkg: PathBuf,
    la: PathBuf,
    tmp: PathBuf,
}

fn fake() -> Fake {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(t.path(), Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    let la = tk::mkdir(t.path(), "la");
    let tmp = tk::mkdir(t.path(), "tmp");
    Fake { t, pkg, la, tmp }
}

impl Fake {
    fn state(&self, extra: &[&str]) -> (i32, String, String) {
        let mut a: Vec<&std::ffi::OsStr> = vec!["vh".as_ref(), "state".as_ref(), "--package".as_ref(), self.pkg.as_os_str()];
        a.extend(extra.iter().map(|x| -> &std::ffi::OsStr { x.as_ref() }));
        s(&run(&a, &[("LOCALAPPDATA", &self.la), ("TMP", &self.tmp), ("TEMP", &self.tmp)]))
    }
}

/// S6-4 through the CLI: CLEAN (exit 0), a foreign DLL in the
/// %LOCALAPPDATA%\larp\mods stand-in (exit 3), JSON schema, the shareable
/// output holds no path or foreign name, `--include-private` does.
#[test]
fn s6_4_cli_state() {
    let f = fake();
    let (code, out, err) = f.state(&[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("ViceHook state: CLEAN\n") && out.contains("game build: BUILD_KNOWN"), "{out}");
    tk::vh::mods_file(&f.la.join("larp").join("mods"), "secret-name.dll", "x");
    let (code, out, _) = f.state(&["--json"]);
    assert_eq!(code, 3);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((j["schema"].as_str(), j["verdict"].as_str()), (Some("lbench-vh-state/1"), Some("FOREIGN")));
    assert_eq!(j["folders"][2]["state"], "FOREIGN");
    let root = f.t.path().to_string_lossy().to_lowercase();
    assert!(!out.to_lowercase().contains(&root) && !out.contains("secret-name"), "private data in the shareable output");
    assert!(j.get("private").is_none());
    let (code, out, _) = f.state(&["--json", "--include-private"]);
    assert_eq!(code, 3);
    assert!(out.contains("secret-name.dll"));
    // A junction as <root>\mods: FOREIGN, exit 3.
    let g = fake();
    let elsewhere = tk::mkdir(g.t.path(), "elsewhere");
    tk::junction(&g.pkg.join("mods"), &elsewhere);
    let (code, out, _) = g.state(&[]);
    assert_eq!(code, 3);
    assert!(out.contains("root_mods: FOREIGN") && out.contains("NOT_A_PLAIN_FOLDER"), "{out}");
    // Not a package: exit 2, nothing on stdout.
    let (code, out, err) = s(&run(&["vh".as_ref(), "state".as_ref(), "--package".as_ref(), g.t.path().as_os_str()], &[]));
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.starts_with("error: VH_PACKAGE_INVALID: "), "{err}");
}

/// R1-13 through the CLI: `--write-bin-baseline --out DIR` writes the
/// baseline; `--bin-baseline FILE` then reports a match, and a changed
/// `bin\dxgi.dll` a mismatch. The baseline status never changes the exit
/// code (the verdict does).
#[test]
fn r1_13_cli_bin_baseline() {
    let f = fake();
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    let out_dir = tk::protected_local_temp();
    let od = out_dir.path().to_str().unwrap().to_string();
    let (code, out, err) = f.state(&["--json", "--write-bin-baseline", "--out", &od]);
    assert_eq!(code, 0, "{err}");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["bin_baseline_written"], true);
    let bl = out_dir.path().join("bin-baseline.json");
    let bls = bl.to_str().unwrap().to_string();
    let (code, out, _) = f.state(&["--json", "--bin-baseline", &bls]);
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&out).unwrap()["bin_baseline"], "BIN_BASELINE_MATCH");
    // Written again: refused, never replaced, exit 3.
    let before = std::fs::read(&bl).unwrap();
    let (code, _, err) = f.state(&["--write-bin-baseline", "--out", &od]);
    assert_eq!(code, 3);
    assert!(err.contains("VH_BASELINE_EXISTS"), "{err}");
    assert_eq!(std::fs::read(&bl).unwrap(), before);
    // A changed proxy: mismatch, exit still 0 (CLEAN).
    tk::put(&f.pkg, "bin\\dxgi.dll", b"changed".as_slice());
    let (code, out, _) = f.state(&["--bin-baseline", &bls]);
    assert_eq!(code, 0);
    assert!(out.contains("bin baseline: BIN_BASELINE_MISMATCH"), "{out}");
    // A missing baseline file.
    let missing = out_dir.path().join("none.json");
    let (_, out, _) = f.state(&["--json", "--bin-baseline", missing.to_str().unwrap()]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&out).unwrap()["bin_baseline"], "BIN_BASELINE_MISSING");
}

/// V1-P through the CLI: `--arm` is a closed enum; without it the gate is
/// NOT_EVALUATED and bin_manifest null; with it the gate runs against the
/// embedded pins (the binary has no seam that selects other pins) and the
/// exit code is the verdict's. The fake tree is refused whatever the
/// embedded pins hold: empty pins refuse first (`pins`, PINS_EMPTY); the
/// user-confirmed capture of the real test copy never matches a fake
/// `bin\` (clause d). Empty-pins-refuse-first against a fixture empty pins
/// document is `mbench-vicehook`'s `armgate::a2_empty_pins_refuse_first`.
#[test]
fn v1p_cli_arm_gate() {
    let embedded = mbench_runtime::larp_testcopy_pins();
    let digest = mbench_vicehook::state::pins_digest(mbench_runtime::pins::LARP_TESTCOPY_PINS_JSON);
    let f = fake();
    let (code, out, err) = f.state(&["--json"]);
    assert_eq!(code, 0, "{err}");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["arm_gate"], serde_json::json!({ "arm": null, "result": "NOT_EVALUATED", "failed_clause": null, "failed_clauses": [] }));
    assert!(j["bin_manifest"].is_null());
    for arm in ["none", "vicehook"] {
        let (code, out, err) = f.state(&["--json", "--arm", arm]);
        assert_eq!(code, 0, "{err}");
        let j: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(j["arm_gate"]["arm"], arm);
        assert_eq!(j["arm_gate"]["result"], "ARM_GATE_REFUSED");
        assert_eq!(j["bin_manifest"]["pins_digest"].as_str().map(str::len), Some(64));
        assert_eq!(j["bin_manifest"]["pins_digest"], digest.as_str());
        assert_eq!(j["bin_manifest"]["pinned"], embedded.manifest.len());
        if embedded.is_empty() {
            assert_eq!(j["arm_gate"]["failed_clause"], "pins");
            assert_eq!(j["arm_gate"]["failed_clauses"], serde_json::json!(["pins"]));
            assert_eq!(j["bin_manifest"]["codes"], serde_json::json!(["PINS_EMPTY"]));
        } else {
            let clauses: Vec<&str> = j["arm_gate"]["failed_clauses"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
            assert!(!clauses.contains(&"pins") && clauses.contains(&"d"), "{arm}: {clauses:?}");
            assert_eq!(j["arm_gate"]["failed_clause"], clauses[0]);
            assert!(!j["bin_manifest"]["codes"].as_array().unwrap().iter().any(|c| c == "PINS_EMPTY"), "{j}");
        }
        assert!(j.get("private").is_none());
    }
    // The private part carries title_path (SECV1P-11).
    let (_, out, _) = f.state(&["--json", "--arm", "none", "--include-private"]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(j["private"]["title_path"].as_str().is_some_and(|p| p.ends_with("game_scarlett_master.exe")));
    // Closed enum: anything else is a usage error, nothing on stdout.
    // (V1-4 adds `director` and `director-installed` to the enum: they are
    // accepted, `crates/mbench/tests/director.rs`; near misses stay refused.)
    for bad in ["Director", "director_installed", "directorinstalled", "None", ""] {
        let (code, out, _) = f.state(&["--json", "--arm", bad]);
        assert_eq!((code, out.as_str()), (2, ""), "{bad:?}");
    }
}

/// V1-P A4 / PV1P-3: `vh pins-capture` prints candidate pins for a CLEAN
/// package and writes nothing; a non-CLEAN package is refused with stdout
/// empty and nothing written.
#[test]
fn v1p_cli_pins_capture() {
    let f = fake();
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(&f.pkg, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
    tk::put(&f.pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\n");
    let capture = |f: &Fake| s(&run(&["vh".as_ref(), "pins-capture".as_ref(), "--package".as_ref(), f.pkg.as_os_str()], &[("LOCALAPPDATA", &f.la), ("TMP", &f.tmp), ("TEMP", &f.tmp)]));
    let before = tk::snapshot(f.t.path());
    let (code, out, err) = capture(&f);
    assert_eq!(code, 0, "{err}");
    assert_eq!(tk::snapshot(f.t.path()), before, "pins-capture wrote something");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["schema"], "lbench-testcopy-pins/1");
    let names: Vec<&str> = j["manifest"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["dxgi.dll", "larp.exe"]);
    let root = f.t.path().to_string_lossy().to_lowercase();
    assert!(!out.to_lowercase().replace("\\\\", "\\").contains(&root), "no absolute path in the capture");
    // Not CLEAN: refused, stdout empty, nothing written.
    tk::vh::mods_file(&f.pkg.join("mods"), "x.asi", "x");
    let before = tk::snapshot(f.t.path());
    let (code, out, err) = capture(&f);
    assert_eq!((code, out.as_str()), (3, ""));
    assert!(err.starts_with("error: VH_CAPTURE_NOT_CLEAN"), "{err}");
    assert_eq!(tk::snapshot(f.t.path()), before);
}

// ---------------------------------------------------------------------------
// V1-1G G-A7: `vh pins-capture` prints the masked `OptiScaler.ini` pin; every
// other byte equals the `2ca121c` binary's output for the same fixture
// (golden taken from the base binary with the ignored printer below:
// `MBENCH_V1G_BASE_EXE=<2ca121c mbench.exe> cargo test -p mbench --test vh
// v1_1g_print_base_vh_pins_capture -- --ignored --nocapture`).
// ---------------------------------------------------------------------------

const V1G_OPTI: &str = "; OptiScaler\r\n[Upscalers]\r\nDx12Upscaler = fsr31 ; fsr31, xess, fsr22\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n";

fn v1g_capture_fixture() -> Fake {
    let f = fake();
    tk::put(&f.pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(&f.pkg, "bin\\OptiScaler.ini", V1G_OPTI);
    tk::put(&f.pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\n");
    f
}

fn v1g_capture_with(exe: &Path, f: &Fake) -> (i32, String, String) {
    let o = Command::new(exe).args(["vh".as_ref(), "pins-capture".as_ref(), "--package".as_ref(), f.pkg.as_os_str()]).env("LOCALAPPDATA", &f.la).env("TMP", &f.tmp).env("TEMP", &f.tmp).output().unwrap();
    s(&o)
}

/// Remove the one added member (4 pretty-printed lines) from a capture.
fn strip_masked_member(out: &str) -> String {
    let mut res = String::new();
    let mut skipping = false;
    for l in out.split_inclusive('\n') {
        if l.starts_with("  \"optiscaler_ini_sweep_masked\": {") {
            skipping = true;
            continue;
        }
        if skipping {
            if l.trim() == "}," {
                skipping = false;
            }
            continue;
        }
        res.push_str(l);
    }
    res
}

#[test]
fn v1_1g_g_a7_vh_pins_capture_golden() {
    let f = v1g_capture_fixture();
    let before = tk::snapshot(f.t.path());
    let (code, out, err) = v1g_capture_with(&exe(), &f);
    assert_eq!(code, 0, "{err}");
    assert_eq!(tk::snapshot(f.t.path()), before, "pins-capture wrote something");
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    let m = &j["optiscaler_ini_sweep_masked"];
    assert_eq!(m["source"], "lbench vh pins-capture (user-confirmed capture, V1-1G masked form)");
    let masked = V1G_OPTI.replace("Dx12Upscaler = fsr31 ;", "Dx12Upscaler = <lbench-masked> ;");
    assert_eq!(m["sha256"].as_str().unwrap(), mbench_detect::fsread::sha256_bytes(masked.as_bytes()));
    assert_eq!(j["optiscaler_ini"]["sha256"].as_str().unwrap(), mbench_detect::fsread::sha256_bytes(V1G_OPTI.as_bytes()));
    let golden = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("v1-1g").join("vh-pins-capture.2ca121c.json")).unwrap();
    assert_eq!(strip_masked_member(&out), golden.replace("\r\n", "\n"), "every other byte equals the 2ca121c output");
    assert_ne!(strip_masked_member(&out), out);
    // An out-of-domain value: refused, stdout empty, nothing written.
    tk::put(&f.pkg, "bin\\OptiScaler.ini", V1G_OPTI.replace("= fsr31", "= dlss"));
    let (code, out, err) = v1g_capture_with(&exe(), &f);
    assert_eq!((code, out.as_str()), (3, ""));
    assert!(err.starts_with("error: SWEEP_MASK_VALUE"), "{err}");
}

#[test]
#[ignore = "prints the base golden; needs MBENCH_V1G_BASE_EXE"]
fn v1_1g_print_base_vh_pins_capture() {
    let base = PathBuf::from(std::env::var_os("MBENCH_V1G_BASE_EXE").expect("MBENCH_V1G_BASE_EXE"));
    let f = v1g_capture_fixture();
    let (code, out, err) = v1g_capture_with(&base, &f);
    assert_eq!(code, 0, "{err}");
    print!("{out}");
}
