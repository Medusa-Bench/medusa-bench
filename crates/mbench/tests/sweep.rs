// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1 / V1-1G CLI checks of `mbench sweep` on the built binary with the
//! production constants (compiled-in test root, marker path, pins). Every
//! verb here stops before any write, and nothing is launched: since V1-1G
//! the real arm gate can pass on this PC, so `run`/`resume` are invoked
//! only through [`sweep_refused`], with a spec that `spec::check` refuses
//! (asserted in-process first) or a malformed `--run-id` (scope 5; the G-A8
//! gate in gates.rs enforces this). `plan` never writes and never spawns.

use mbench_sweep::spawn::Principal;
use mbench_testkit::FakeProfile;
use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

const SPEC: &str = r#"{
  "schema": "mbench-sweep/1",
  "baseline": { "id": "a-fsr31", "edits": [] },
  "variants": [
    { "id": "v1-xess", "edits": [ { "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "xess" } ] },
    { "id": "v2-fsr22", "edits": [ { "kind": "optiscaler_ini", "section": "Upscalers", "key": "Dx12Upscaler", "value": "fsr22" } ] }
  ],
  "repeats": 3, "window_minutes": 5, "presentmon": false, "frame_cap": 60,
  "budget": { "launches": 26, "wall_minutes": 600 },
  "stop": { "variant_consecutive_failures": 2, "total_failures": 3, "disk_free_floor_mb": 4096 },
  "timeouts": { "launch_minutes": 60, "world_minutes": 45 }
}"#;

/// Hashes of the two allowlisted test-copy files (absent → empty) and
/// whether the sweep marker exists: the parts a sweep verb could write.
fn state(fake: &FakeProfile) -> (Vec<Option<Vec<u8>>>, bool) {
    let cfg = mbench_detect::config::defaults_for(&fake.local_appdata());
    let files = mbench_sweep::paths::ALLOWLIST.iter().map(|r| std::fs::read(cfg.bench_root.join(r)).ok()).collect();
    (files, cfg.runs_root.join(mbench_sweep::paths::MARKER_NAME).exists())
}

/// The only way a test may invoke `sweep run`/`sweep resume` on the
/// production paths (scope 5, G-A8): the spec must be refused by
/// `spec::check` in-process first, or the `--run-id` must be malformed, so
/// the binary refuses before the lock, the gate or any write.
fn sweep_refused(args: &[&str], spec: &Path, fake: &FakeProfile) -> (i32, String, String) {
    let id_ok = args.windows(2).find(|w| w[0] == "--run-id").map(|w| mbench_sweep::RunId::parse(w[1]).is_some());
    let spec_ok = mbench_sweep::spec::check(&std::fs::read(spec).unwrap(), &mbench_sweep::table::production()).is_ok();
    assert!(!spec_ok || id_ok == Some(false), "sweep_refused needs a refused spec or a malformed --run-id");
    assert!(matches!(args.first(), Some(&"run") | Some(&"resume")));
    sweep(fake, args, spec)
}

fn sweep(fake: &FakeProfile, args: &[&str], spec: &Path) -> (i32, String, String) {
    let env = fake.host_env();
    let o = Command::new(exe())
        .arg("sweep")
        .args(args)
        .arg(spec)
        .env("SystemRoot", r"C:\fake-system-root")
        .env("windir", r"C:\fake-system-root")
        .env("PATH", r"C:\fake-path")
        .env("LOCALAPPDATA", env.local_appdata.expect("local appdata"))
        .env("APPDATA", env.appdata.expect("appdata"))
        .env("USERPROFILE", fake.user_profile())
        .env("TEMP", fake.temp_dir())
        .env("TMP", fake.temp_dir())
        .env("MBENCH_NO_MIGRATE", "1")
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn a10d_plan_reports_the_real_gate_and_writes_nothing() {
    let fake = FakeProfile::new();
    fake.make_bench_copy();
    let t = mbench_testkit::temp();
    let spec = mbench_testkit::put(t.path(), "spec.json", SPEC);
    let before = state(&fake);
    let (code, out, err) = sweep(&fake, &["plan"], &spec);
    assert_eq!(code, 0, "{err}");
    let decision = out.lines().find_map(|l| l.strip_prefix("launch decision: ")).expect("a decision line");
    let elevated = mbench_sweep::spawn::ProcessToken.elevated() != Some(false);
    if elevated {
        assert_eq!(decision, "SWEEP_ELEVATED", "the host token is elevated; the sweep refuses first: {out}");
    } else {
        assert!(["PROCEED", "ARM_GATE_REFUSED", "CONFIG_BASELINE_UNPINNED", "CONFIG_BASELINE_MISMATCH"].contains(&decision), "{out}");
    }
    assert!(!out.contains(["ARM_GATE_UNAV", "AILABLE"].concat().as_str()), "{out}");
    assert!(out.contains("26 launches (13 warm-ups, discarded)"), "{out}");
    assert!(out.contains("plan only: nothing written"));
    // R1.2a / SECV1-15: a fake SystemRoot, windir and PATH do not change the tool path.
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), 260) } as usize;
    let sys = String::from_utf16_lossy(&buf[..n]);
    assert!(out.contains(&format!(r"launch tool: {sys}\WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File ")), "{out}");
    assert!(out.contains(r"tools\run-test.ps1"), "{out}");
    assert!(!out.contains("fake-system-root") && !out.contains("fake-path"));
    assert_eq!(state(&fake), before);
}

#[test]
fn a4_run_and_resume_refuse_before_any_write() {
    // A spec that spec::check refuses (a never-allowlisted key): refused
    // before the lock, the gate and any write. The gate-refusal cases are
    // library tests on fake roots (mbench-sweep gate_tests).
    let fake = FakeProfile::new();
    fake.make_bench_copy();
    let t = mbench_testkit::temp();
    let bad = mbench_testkit::put(t.path(), "spec.json", SPEC.replace(r#""section": "Upscalers", "key": "Dx12Upscaler", "value": "xess""#, r#""section": "Plugins", "key": "LoadAsiPlugins", "value": "true""#));
    let before = state(&fake);
    let (code, _, err) = sweep_refused(&["run", "--unattended"], &bad, &fake);
    assert_eq!(code, 2);
    assert!(err.contains("KEY_NEVER_ALLOWLISTED"), "{err}");
    let (code, _, err) = sweep_refused(&["resume", "--run-id", "0123456789abcdef0123456789abcdef"], &bad, &fake);
    assert_eq!(code, 2);
    assert!(err.contains("KEY_NEVER_ALLOWLISTED"), "{err}");
    let good = mbench_testkit::put(t.path(), "good.json", SPEC);
    let (code, _, err) = sweep_refused(&["resume", "--run-id", "../x"], &good, &fake);
    assert_eq!(code, 2);
    assert!(err.contains("--run-id must be 32 lower-case hex digits"), "{err}");
    assert_eq!(state(&fake), before);
}

#[test]
fn a2_cli_refuses_a_never_allowlisted_key() {
    let fake = FakeProfile::new();
    fake.make_bench_copy();
    let t = mbench_testkit::temp();
    let spec = mbench_testkit::put(t.path(), "spec.json", SPEC.replace(r#""section": "Upscalers", "key": "Dx12Upscaler", "value": "xess""#, r#""section": "Update", "key": "CheckForUpdate", "value": "false""#));
    let (code, _, err) = sweep(&fake, &["plan"], &spec);
    assert_eq!(code, 2);
    assert!(err.contains("KEY_NEVER_ALLOWLISTED"), "{err}");
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buf: *mut u16, size: u32) -> u32;
}
