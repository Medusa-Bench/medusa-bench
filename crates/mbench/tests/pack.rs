// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A6 (pack verb output: needle scan, no coordinates, no nonce, no
//! plan or canonical JSON left) and A8 (`pack corpus --out`).

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn mbench(cwd: &Path, args: &[&str]) -> Output {
    Command::new(exe()).args(args).current_dir(cwd).output().unwrap()
}

/// Copy a synthetic pack into `dst` (test kit writes only).
fn copy_pack(name: &str, dst: &Path) {
    let src = repo().join("packs").join("test").join(name);
    for rel in ["pack.toml", "anchors.toml", "paths/cam-a.toml", "paths/fly-a.toml"] {
        let p = src.join(rel);
        if p.is_file() {
            tk::put(dst, rel, std::fs::read(&p).unwrap());
        }
    }
}

/// Every number in `text`.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter_map(|t| t.trim_matches('.').parse::<f64>().ok()).collect()
}

/// The fake anchor and path points of the synthetic packs.
const POINTS: [[f64; 3]; 4] = [[1111.125, -2222.25, 33.5], [-4444.5, 5555.75, 6.25], [1100.5, -2210.75, 41.0], [1000.0, -2000.0, 50.0]];

fn assert_clean(text: &str) {
    let host = mbench_detect::sys::host_env();
    assert!(mbench_detect::sys::host_needles(&host).self_test(text.as_bytes()).is_empty(), "needle hit: {text}");
    // Hashes (64 hex) are not numbers.
    let no_hashes: String = text.split_whitespace().map(|t| if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) { "#" } else { t }).collect::<Vec<_>>().join(" ");
    let nums = numbers(&no_hashes);
    for p in POINTS {
        // Every distinctive (|c| >= 100) coordinate value, alone.
        for c in p.into_iter().filter(|c| c.abs() >= 100.0) {
            assert!(!nums.contains(&c) && !nums.contains(&c.abs()), "coordinate {c} in output: {text}");
        }
        assert!(!nums.windows(3).any(|w| w == p), "coordinate triple in output");
    }
    // No 32-hex token (a nonce); hashes are 64 hex.
    for tok in text.split(|c: char| !c.is_ascii_hexdigit()) {
        assert!(tok.len() != 32, "a 32-hex token in output: {tok}");
    }
    assert!(!text.contains("\"schema\""), "canonical JSON in output");
}

fn no_plan_or_json(root: &Path) {
    for p in tk::walk(root) {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        assert!(ext != "lbplan" && ext != "json", "left behind: {}", p.display());
    }
}

#[test]
fn a6_pack_verbs_print_no_coordinates_nonce_or_canonical_json() {
    let t = tk::temp();
    let probe = t.path().join("probe-a");
    let basic = t.path().join("basic");
    let smoke = t.path().join("ld3-smoke");
    copy_pack("probe-a", &probe);
    copy_pack("basic", &basic);
    copy_pack("ld3-smoke", &smoke);
    let p = probe.to_str().unwrap();
    // V1-4 (PV14-5): the CLI accepts only the `ld3-smoke` step, so the
    // success loop runs on the L-D3 smoke pack (no camera path).
    let s = smoke.to_str().unwrap();
    for verb in ["check", "compile", "show"] {
        let o = mbench(t.path(), &["pack", verb, "--pack", s, "--probe", "ld3-smoke"]);
        let out = String::from_utf8(o.stdout).unwrap();
        let err = String::from_utf8(o.stderr).unwrap();
        assert!(o.status.success(), "{verb}: {err}");
        assert!(out.starts_with("ok: pack ld3-smoke") || out.starts_with("pack ld3-smoke"), "{out}");
        assert_clean(&out);
        assert_clean(&err);
    }
    // Two compiles never print anything that differs by a nonce.
    let a = mbench(t.path(), &["pack", "compile", "--pack", s, "--probe", "ld3-smoke"]);
    let b = mbench(t.path(), &["pack", "compile", "--pack", s, "--probe", "ld3-smoke"]);
    assert_eq!(a.stdout, b.stdout);
    // probe-a (camera, explosion, fire, spawn) is outside the LD3Smoke set.
    let o = mbench(t.path(), &["pack", "check", "--pack", p, "--probe", "ld3-smoke"]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("PROBE_STEP_SET"), "{err}");
    assert_clean(&err);
    // Refusals: real manifest is table_only, so `basic` is PROOF_TOO_LOW; probe pack without --probe.
    let o = mbench(t.path(), &["pack", "check", "--pack", basic.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("PROOF_TOO_LOW"), "{err}");
    assert_clean(&err);
    let o = mbench(t.path(), &["pack", "show", "--pack", p]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8(o.stderr).unwrap().contains("PROBE_NOT_ENABLED"));
    no_plan_or_json(t.path());
}

fn corpus_digest(dir: &Path) -> String {
    let mut all = Vec::new();
    for c in ['a', 'b', 'c', 'd'] {
        all.extend(std::fs::read(dir.join(format!("corpus-{c}.lbcorpus"))).unwrap());
    }
    mbench_detect::fsread::sha256_bytes(&all)
}

#[test]
fn pack_corpus_out() {
    let t = tk::temp();
    let committed = std::fs::read_to_string(repo().join("crates/mbench-pack/tests/corpus/corpus.sha256")).unwrap();
    // (i) writes the four files; the digest recomputed from them matches.
    let out = tk::mkdir(t.path(), "out");
    let o = mbench(t.path(), &["pack", "corpus", "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(corpus_digest(&out), committed.trim());
    let names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 4, "{names:?}");
    // (ii) an --out inside a fake package tree is refused by the out guard.
    let pkg = tk::mkdir(t.path(), "pkg");
    tk::put(&pkg, "bin/larp.exe", b"MZ");
    let inside = tk::mkdir(&pkg, "out");
    let o = mbench(t.path(), &["pack", "corpus", "--out", inside.to_str().unwrap()]);
    assert!(!o.status.success());
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("CORPUS_OUT") && err.contains("HoldsPackage"), "{err}");
    assert!(tk::walk(&inside).is_empty(), "nothing written inside the package tree");
    // (iii) the library digest check with an injected wrong digest writes nothing.
    let out3 = tk::mkdir(t.path(), "out3");
    let host = mbench_detect::sys::host_env();
    let roots = mbench_detect::guard::protected_roots(&host, None);
    let e = mbench_pack::corpus::write_out(&out3, &roots, mbench_pack::manifest::builtin(), &"0".repeat(64)).unwrap_err();
    assert_eq!(e.code, mbench_pack::Code::CorpusDigest);
    assert!(tk::walk(&out3).is_empty(), "no .staging-* and no file");
    // (iv) no .lbplan anywhere; no .lbcorpus outside --out.
    for p in tk::walk(t.path()) {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        assert_ne!(ext, "lbplan", "{}", p.display());
        if ext == "lbcorpus" {
            assert_eq!(p.parent().unwrap(), out.as_path());
        }
    }
}

/// SECV14-5 (PV14-5): every `--probe` value but `ld3-smoke` is refused with
/// PROBE_STEP_UNKNOWN before the pack is loaded; nothing is written.
#[test]
fn v1_4_probe_step_unknown_on_check_compile_show() {
    let t = tk::temp();
    let smoke = t.path().join("ld3-smoke");
    copy_pack("ld3-smoke", &smoke);
    let s = smoke.to_str().unwrap();
    let before = tk::walk(t.path());
    for verb in ["check", "compile", "show"] {
        for v in ["corpus", "Corpus", "test-step", "a6-step", "LD3Smoke", "ld3-smoke ", " ld3-smoke", "LD3-SMOKE", ""] {
            let o = mbench(t.path(), &["pack", verb, "--pack", s, "--probe", v]);
            assert_eq!(o.status.code(), Some(2), "{verb} {v:?}");
            let err = String::from_utf8(o.stderr).unwrap();
            assert!(err.contains("PROBE_STEP_UNKNOWN"), "{verb} {v:?}: {err}");
            assert_clean(&err);
            assert!(o.stdout.is_empty(), "{verb} {v:?}");
        }
    }
    assert_eq!(tk::walk(t.path()), before, "the temp tree is unchanged");
    no_plan_or_json(t.path());
}

/// V1-5b.VS (SECVS-6): `--probe vs-base` maps to `VsBase`; probe-a (camera,
/// explosion, fire, spawn) is outside it (`PROBE_STEP_SET`); the smoke pack
/// (a subset) checks under it.
#[test]
fn vs_base_probe_step_on_check() {
    let t = tk::temp();
    let smoke = t.path().join("ld3-smoke");
    copy_pack("ld3-smoke", &smoke);
    let pa = t.path().join("probe-a");
    copy_pack("probe-a", &pa);
    let o = mbench(t.path(), &["pack", "check", "--pack", smoke.to_str().unwrap(), "--probe", "vs-base"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let o = mbench(t.path(), &["pack", "check", "--pack", pa.to_str().unwrap(), "--probe", "vs-base"]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("PROBE_STEP_SET"), "{err}");
    assert_clean(&err);
    no_plan_or_json(t.path());
}

/// V1-5b.VS: the real `packs/test/vs-base` pack (one anchor scene, static script camera, settle 60 s,
/// window 60 s) compiles under `--probe vs-base` only, and `pack check` prints none of its coordinates.
#[test]
fn vs_base_pack_checks_under_vs_base_only() {
    let t = tk::temp();
    let dst = t.path().join("vs-base");
    let src = repo().join("packs").join("test").join("vs-base");
    for rel in ["pack.toml", "anchors.toml", "paths/cam-base-01.toml"] {
        tk::put(&dst, rel, std::fs::read(src.join(rel)).unwrap());
    }
    let mut secret: Vec<String> = Vec::new();
    for f in ["anchors.toml", "paths/cam-base-01.toml"] {
        let text = std::fs::read_to_string(src.join(f)).unwrap();
        let line = text.lines().find(|l| l.starts_with("pos = [")).expect("pos line");
        for v in line["pos = [".len()..line.len() - 1].split(',') {
            let c: f64 = v.trim().parse().unwrap();
            if c.abs() >= 100.0 {
                secret.push(format!("{}", c.trunc().abs() as i64));
            }
        }
    }
    assert!(secret.len() >= 4, "the anchor and camera carry real x/y values");
    let leak = |text: &str| {
        let no_hashes: String = text.split_whitespace().filter(|w| !(w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()))).collect::<Vec<_>>().join(" ");
        secret.iter().any(|s| no_hashes.contains(s.as_str()))
    };
    let o = mbench(t.path(), &["pack", "check", "--pack", dst.to_str().unwrap(), "--probe", "vs-base"]);
    let (out, err) = (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string());
    assert_eq!(o.status.code(), Some(0), "vs-base pack check failed (stderr withheld: may hold coordinates)");
    assert!(out.contains("ok: pack vs-base 1.0.0: 2 positions"), "unexpected summary (withheld)");
    assert!(!leak(&out) && !leak(&err), "pack check printed a coordinate");
    let o = mbench(t.path(), &["pack", "check", "--pack", dst.to_str().unwrap(), "--probe", "ld3-smoke"]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(2));
    assert!(err.contains("PROBE_STEP_SET"), "ld3-smoke must refuse the camera records");
    assert!(!leak(&err), "pack check printed a coordinate");
    no_plan_or_json(t.path());
}

/// V1-8 MO-1c: the real motion packs (`packs/test/motion-pan`, `motion-dolly`, `motion-flight`; paths from
/// research/R15/anchors-candidates.toml data only) compile under `--probe vs-motion` only (SECMO-18 as
/// resolved: `c2lite` is `CAP_MISSING` under every other step and without a probe step), and `pack check`
/// prints none of their coordinates (SECMO-16). The values are read from the pack files at run time.
#[test]
fn mo1c_motion_packs_check_under_vs_motion_only() {
    for (name, positions) in [("motion-pan", 2), ("motion-dolly", 2), ("motion-flight", 2)] {
        let t = tk::temp();
        let dst = t.path().join(name);
        let src = repo().join("packs").join("test").join(name);
        let mut rels = vec!["pack.toml".to_string(), "anchors.toml".to_string()];
        for e in std::fs::read_dir(src.join("paths")).unwrap().flatten() {
            rels.push(format!("paths/{}", e.file_name().to_string_lossy()));
        }
        let mut secret: Vec<String> = Vec::new();
        for rel in &rels {
            let bytes = std::fs::read(src.join(rel)).unwrap();
            tk::put(&dst, rel, bytes.clone());
            for line in String::from_utf8(bytes).unwrap().lines().filter(|l| l.starts_with("pos = [")) {
                for v in line["pos = [".len()..line.len() - 1].split(',') {
                    let c: f64 = v.trim().parse().unwrap();
                    if c.abs() >= 100.0 {
                        secret.push(format!("{}", c.trunc().abs() as i64));
                    }
                }
            }
        }
        assert!(rels.len() >= 3 && secret.len() >= 6, "{name}: the anchor and the path carry real x/y values");
        let leak = |text: &str| {
            let no_hashes: String = text.split_whitespace().filter(|w| !(w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit()))).collect::<Vec<_>>().join(" ");
            secret.iter().any(|s| no_hashes.contains(s.as_str()))
        };
        let o = mbench(t.path(), &["pack", "check", "--pack", dst.to_str().unwrap(), "--probe", "vs-motion"]);
        let (out, err) = (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string());
        assert_eq!(o.status.code(), Some(0), "{name}: pack check failed (stderr withheld: may hold coordinates)");
        assert!(out.contains(&format!("ok: pack {name} 1.0.0: {positions} positions")), "{name}: unexpected summary (withheld)");
        assert!(!leak(&out) && !leak(&err), "{name}: pack check printed a coordinate");
        for probe in [Some("vs-base"), Some("ld3-smoke"), None] {
            let mut a = vec!["pack", "check", "--pack", dst.to_str().unwrap()];
            if let Some(p) = probe {
                a.extend(["--probe", p]);
            }
            let o = mbench(t.path(), &a);
            let err = String::from_utf8_lossy(&o.stderr).to_string();
            assert_eq!(o.status.code(), Some(2), "{name} {probe:?}");
            assert!(err.contains("CAP_MISSING"), "{name} {probe:?}: c2lite must be CAP_MISSING outside vs-motion");
            assert!(!leak(&err), "{name}: pack check printed a coordinate");
        }
        no_plan_or_json(t.path());
    }
}
