// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-5a B10: `mbench pack check|compile|show` on the placeholder packs
//! exits 2 under the real manifest and vocabulary, names the refusal, prints
//! no coordinate, nonce, hash-like token or canonical JSON, and leaves no
//! plan or JSON file behind. Placeholder numbers are read from the pack
//! files at test time.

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

fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter_map(|t| t.trim_matches('.').parse::<f64>().ok()).collect()
}

/// Every `pos = [..]` triple in the anchor and path files of both packs.
fn placeholder_points() -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for name in ["quick", "standard"] {
        let root = repo().join("packs").join(name);
        let mut files = vec![root.join("anchors.toml")];
        files.extend(std::fs::read_dir(root.join("paths")).unwrap().map(|e| e.unwrap().path()));
        for f in files {
            for l in std::fs::read_to_string(f).unwrap().lines() {
                if let Some(rest) = l.strip_prefix("pos = [") {
                    let v: Vec<f64> = rest.trim_end_matches(']').split(',').map(|x| x.trim().parse().unwrap()).collect();
                    out.push([v[0], v[1], v[2]]);
                }
            }
        }
    }
    assert!(out.len() >= 20, "placeholder points not found");
    out
}

fn assert_clean(text: &str, points: &[[f64; 3]]) {
    let host = mbench_detect::sys::host_env();
    assert!(mbench_detect::sys::host_needles(&host).self_test(text.as_bytes()).is_empty(), "needle hit: {text}");
    let no_hashes: String = text.split_whitespace().map(|t| if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) { "#" } else { t }).collect::<Vec<_>>().join(" ");
    let nums = numbers(&no_hashes);
    for p in points {
        for c in p.iter().copied().filter(|c| c.abs() >= 100.0) {
            assert!(!nums.contains(&c) && !nums.contains(&c.abs()), "coordinate {c} in output: {text}");
        }
        assert!(!nums.windows(3).any(|w| w == p), "coordinate triple in output");
    }
    for tok in text.split(|c: char| !c.is_ascii_hexdigit()) {
        assert!(tok.len() != 32, "a 32-hex token in output: {tok}");
    }
    assert!(!text.contains("\"schema\""), "canonical JSON in output");
}

#[test]
fn v1_5a_b10_pack_verbs_refuse_placeholder_packs_cleanly() {
    let points = placeholder_points();
    let t = tk::temp();
    for name in ["quick", "standard"] {
        let dir = repo().join("packs").join(name);
        let d = dir.to_str().unwrap();
        for verb in ["check", "compile", "show"] {
            let o = mbench(t.path(), &["pack", verb, "--pack", d]);
            let out = String::from_utf8(o.stdout).unwrap();
            let err = String::from_utf8(o.stderr).unwrap();
            assert_eq!(o.status.code(), Some(2), "{name} {verb}: {err}");
            assert!(err.contains("PROOF_TOO_LOW") || err.contains("CAP_MISSING"), "{name} {verb}: {err}");
            assert_clean(&out, &points);
            assert_clean(&err, &points);
        }
    }
    for p in tk::walk(t.path()) {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        assert!(ext != "lbplan" && ext != "json", "left behind: {}", p.display());
    }
}
