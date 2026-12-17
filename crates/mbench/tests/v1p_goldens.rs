// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-P golden test (PV1P-4, PV1P-5; acceptance A6). The goldens under
//! `tests/fixtures/v1p/` were captured from the unchanged base binary
//! (master `98cb099`, V1-P's start) **before** any V1-P code change (step-1
//! commit). The ignored `print_base_goldens` test prints them to stdout; it
//! writes nothing (SR11).
//!
//! Every fixture tree is built at test time by the test kit under a temp
//! root (never committed). The child gets `LOCALAPPDATA`, `TMP` and `TEMP`
//! inside that root, and `game-dir.txt` names a stand-in title exe inside
//! it. Before comparing, every occurrence of the temp root in stdout is
//! replaced by `<ROOT>` (PV1P-5 (3)); `lab plan`'s live host fields (free
//! disk bytes and the disk verdict) are replaced by fixed tokens too, since
//! they are not fixture data. The comparison is byte-for-byte after one
//! allowed-difference step (PV1P-4): the added keys `arm_gate`,
//! `bin_manifest` and `private.title_path` are removed from the new output,
//! and in the `lab plan` fixture the `d3dcompiler_47.dll` entry is removed
//! from both sides (with the op renumbering and `required_bytes` it implies). Any other byte difference fails.
//!
//! The INSTALLED fixture needs the real pinned ViceHook DLL and runs only
//! when `MBENCH_VICEHOOK_DLL` is set; it is skipped with a printed reason
//! otherwise. Its golden is still committed.

#[path = "../../mbench-lab/tests/common/mod.rs"]
mod common;

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("v1p")
}

fn real_dll() -> Option<PathBuf> {
    std::env::var_os("MBENCH_VICEHOOK_DLL").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Replace every form of `root` in `s` with `<ROOT>`: the plain form and the
/// JSON-escaped form, in any letter case.
fn normalize_root(s: &str, root: &Path) -> String {
    let plain = root.to_string_lossy().into_owned();
    let escaped = plain.replace('\\', "\\\\");
    let mut out = s.to_string();
    for needle in [escaped, plain] {
        out = replace_ci(&out, &needle, "<ROOT>");
    }
    out
}

/// ASCII case-insensitive replace (paths are compared ordinal
/// case-insensitively on Windows).
fn replace_ci(hay: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return hay.to_string();
    }
    let (lh, ln) = (hay.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::new();
    let mut i = 0;
    while let Some(k) = lh[i..].find(&ln) {
        out.push_str(&hay[i..i + k]);
        out.push_str(with);
        i += k + ln.len();
    }
    out.push_str(&hay[i..]);
    out
}

/// One `vh state` fixture: a fake package plus stand-ins for
/// `%LOCALAPPDATA%` and `%TEMP%`, all under one temp root.
struct VhFixture {
    t: tk::TempDir,
    pkg: PathBuf,
    la: PathBuf,
    tmp: PathBuf,
    extra: Vec<String>,
}

fn vh_fixture(name: &str) -> Option<VhFixture> {
    let t = tk::temp();
    let pkg = tk::vh::vh_package(t.path(), Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    let la = tk::mkdir(t.path(), "la");
    let tmp = tk::mkdir(t.path(), "tmp");
    let mut extra = Vec::new();
    match name {
        "clean" => {}
        "installed" => {
            let dll = real_dll()?;
            tk::put(&pkg, "mods\\ViceHook.dll", std::fs::read(dll).unwrap());
        }
        "foreign_loader" => {
            tk::put(&pkg, "bin\\dxgi.dll", tk::optiscaler_dll());
        }
        "mfg_loader" => {
            tk::put(&pkg, "mfg\\unlocker.bin", "x");
        }
        "baseline_match" | "baseline_mismatch" => {
            let dll = tk::optiscaler_dll();
            tk::put(&pkg, "bin\\dxgi.dll", &dll);
            let h = if name == "baseline_match" { mbench_detect::fsread::sha256_bytes(&dll) } else { "0".repeat(64) };
            let doc = format!("{{\n  \"schema\": \"lbench-vh-binbaseline/1\",\n  \"files\": [\n    {{\n      \"name\": \"dxgi.dll\",\n      \"sha256\": \"{h}\"\n    }}\n  ]\n}}\n");
            let bl = tk::put(t.path(), "bl\\bin-baseline.json", doc);
            extra.push("--bin-baseline".into());
            extra.push(bl.to_string_lossy().into_owned());
        }
        other => panic!("unknown fixture {other}"),
    }
    Some(VhFixture { t, pkg, la, tmp, extra })
}

impl VhFixture {
    /// `vh state --json [--include-private]`, normalized stdout and exit code.
    fn state(&self, private: bool) -> (i32, String) {
        let mut c = Command::new(exe());
        c.args(["vh", "state", "--package"]).arg(&self.pkg).args(&self.extra).arg("--json");
        if private {
            c.arg("--include-private");
        }
        c.env("LOCALAPPDATA", &self.la).env("TMP", &self.tmp).env("TEMP", &self.tmp);
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), normalize_root(&String::from_utf8_lossy(&o.stdout), self.t.path()))
    }
}

/// The `lab plan --json` fixture: the lab test kit's fake package plus a
/// planted `bin\d3dcompiler_47.dll`.
fn lab_plan_d3dc() -> (i32, String) {
    let f = common::fake("cd23ba3");
    tk::put(&f.pkg, "bin/d3dcompiler_47.dll", b"fake compiler dll");
    // The D3D12 mtimes feed the identity; pin them so the fixture is stable.
    for n in ["bin/D3D12/D3D12Core.dll", "bin/D3D12/d3d12.dll"] {
        tk::set_mtime(&f.pkg.join(n), common::at(common::T0));
    }
    let lab_root = f.lab_root();
    let o = Command::new(exe()).env("LOCALAPPDATA", &f.la).env("TMP", &f.la).env("TEMP", &f.la).args(["lab", "plan", "--package"]).arg(&f.pkg).arg("--lab-root").arg(&lab_root).arg("--json").output().unwrap();
    let s = normalize_root(&String::from_utf8_lossy(&o.stdout), f.root());
    (o.status.code().unwrap_or(-1), mask_live_host(&s))
}

/// `lab plan`'s live host fields are not fixture data: the free disk bytes
/// and the disk verdict that depends on them, the host GPU's UMD driver
/// version (null on a host with no real GPU adapter), and the identity key
/// that hashes it (the key's fixed value is pinned by mbench-lab's
/// injected-GPU identity test). Each line is replaced by a fixed token,
/// keeping its indentation and trailing comma.
fn mask_live_host(s: &str) -> String {
    let mut out = String::new();
    for line in s.split_inclusive('\n') {
        let t = line.trim_start();
        let ind = &line[..line.len() - t.len()];
        let comma = if t.trim_end().ends_with(',') { "," } else { "" };
        if t.starts_with("\"free_bytes\":") {
            out.push_str(&format!("{ind}\"free_bytes\": \"<LIVE>\"{comma}\n"));
        } else if t.starts_with("\"verdict\":") && out.ends_with("\"<LIVE>\",\n") {
            out.push_str(&format!("{ind}\"verdict\": \"<LIVE>\"{comma}\n"));
        } else if t.starts_with("\"umd_driver_version\":") {
            out.push_str(&format!("{ind}\"umd_driver_version\": \"<LIVE>\"{comma}\n"));
        } else if t.starts_with("\"identity_key\":") {
            out.push_str(&format!("{ind}\"identity_key\": \"<LIVE>\"{comma}\n"));
        } else {
            out.push_str(line);
        }
    }
    out
}

/// The allowed-difference step (PV1P-4). `keys` are `(indent, name)`: a
/// member at exactly that indentation is removed (with its nested lines),
/// then a trailing comma left dangling before a closing bracket is dropped.
fn strip_members(s: &str, keys: &[(usize, &str)]) -> String {
    let lines: Vec<&str> = s.split_inclusive('\n').collect();
    let mut kept: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        let ind = l.len() - t.len();
        let hit = keys.iter().any(|(k_ind, k)| ind == *k_ind && t.starts_with(&format!("\"{k}\": ")));
        if !hit {
            kept.push(l.to_string());
            i += 1;
            continue;
        }
        let v = t.trim_end().trim_end_matches(',');
        let opens = v.ends_with('{') || v.ends_with('[');
        i += 1;
        if opens {
            while i < lines.len() {
                let lt = lines[i].trim_start();
                let li = lines[i].len() - lt.len();
                i += 1;
                if li == ind && (lt.starts_with('}') || lt.starts_with(']')) {
                    break;
                }
            }
        }
    }
    // Drop a comma left before a closing bracket by a removed last member.
    let mut out = String::new();
    for (k, l) in kept.iter().enumerate() {
        let next_closes = kept.get(k + 1).map(|n| {
            let nt = n.trim_start();
            nt.starts_with('}') || nt.starts_with(']')
        });
        if next_closes == Some(true) && l.trim_end().ends_with(',') {
            let body = l.trim_end().trim_end_matches(',');
            out.push_str(body);
            out.push('\n');
        } else {
            out.push_str(l);
        }
    }
    out
}

/// `required_bytes` is `raw + raw * MARGIN_PCT / 100`; recover `raw`
/// exactly and recompute it without `removed` bytes.
fn required_without(required: u64, removed: u64) -> u64 {
    if removed == 0 {
        return required;
    }
    let m = mbench_lab::plan::MARGIN_PCT;
    let f = |r: u64| r + r * m / 100;
    let guess = required * 100 / (100 + m);
    let raw = (guess.saturating_sub(2)..=guess + 2).find(|&r| f(r) == required).expect("required_bytes has the margin form");
    f(raw - removed)
}

/// The named `lab plan` change (PV1P-4): V1-P moves `bin\d3dcompiler_47.dll`
/// from a `COPY` op to an `excluded` `FOREIGN_PROXY` entry. On either side,
/// every array element (an object at indent 4) naming it is removed; the
/// ops are renumbered in order, and the removed `COPY` sizes are taken off
/// `required_bytes` (through its margin formula). Everything else stays byte-for-byte.
fn strip_d3dc_entry(s: &str) -> String {
    let lines: Vec<&str> = s.split_inclusive('\n').collect();
    let mut kept: Vec<String> = Vec::new();
    let mut removed_size: u64 = 0;
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim_end() == "    {" {
            let mut j = i;
            while j < lines.len() && !matches!(lines[j].trim_end(), "    }" | "    },") {
                j += 1;
            }
            let obj = lines[i..=j.min(lines.len() - 1)].concat();
            if obj.to_ascii_lowercase().contains("d3dcompiler_47.dll") {
                if obj.contains("\"op\": \"COPY\"") {
                    for l in &lines[i..=j] {
                        if let Some(v) = l.trim().strip_prefix("\"size\": ") {
                            removed_size += v.trim_end_matches(',').parse::<u64>().expect("size");
                        }
                    }
                }
                i = j + 1;
                continue;
            }
        }
        kept.push(lines[i].to_string());
        i += 1;
    }
    let mut n = 0u64;
    for l in kept.iter_mut() {
        if l.starts_with("      \"n\": ") {
            n += 1;
            *l = format!("      \"n\": {n},\n");
        } else if let Some(v) = l.strip_prefix("    \"required_bytes\": ") {
            let x: u64 = v.trim().trim_end_matches(',').parse().expect("required_bytes");
            *l = format!("    \"required_bytes\": {},\n", required_without(x, removed_size));
        }
    }
    strip_members(&kept.concat(), &[])
}

const VH_FIXTURES: &[&str] = &["clean", "installed", "foreign_loader", "mfg_loader", "baseline_match", "baseline_mismatch"];

fn golden_name(fixture: &str, private: bool) -> String {
    format!("vh-state.{fixture}{}.json", if private { ".private" } else { "" })
}

fn read_golden(name: &str) -> String {
    let p = golden_dir().join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("golden {name}: {e}"))
}

/// Byte-for-byte equality; on failure, report the first differing line
/// only (the documents are long).
fn assert_same(got: &str, want: &str, what: &str) {
    if got == want {
        return;
    }
    let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
    let k = (0..g.len().max(w.len())).find(|&i| g.get(i) != w.get(i)).unwrap_or(0);
    panic!("{what}: output differs from the base golden beyond the named change, first at line {}: got {:?}, golden {:?}", k + 1, g.get(k), w.get(k));
}

/// A golden file holds the exit code on its first line, then stdout.
fn golden_doc(code: i32, stdout: &str) -> String {
    format!("exit {code}\n{stdout}")
}

/// A6: every `vh state` fixture, with and without `--include-private`.
#[test]
fn v1p_vh_state_goldens() {
    for fx in VH_FIXTURES {
        let Some(f) = vh_fixture(fx) else {
            eprintln!("skipped: {fx}: MBENCH_VICEHOOK_DLL unset (its golden is still committed)");
            continue;
        };
        for private in [false, true] {
            let (code, out) = f.state(private);
            let mut keys = vec![(2usize, "arm_gate"), (2, "bin_manifest")];
            if private {
                keys.push((4, "title_path"));
            }
            let got = strip_members(&golden_doc(code, &out), &keys);
            let want = read_golden(&golden_name(fx, private));
            assert_same(&got, &want, &format!("{fx} (private: {private})"));
        }
    }
}

/// Normalize the identity-derived cache folder token (`R:caches\\<14-16 lowercase hex>`),
/// which depends on the host identity/driver (no GPU on CI, another hash on a real card),
/// to `R:caches\\<CACHE_ID>`. Narrow: only a 14-16 lowercase hex directory directly under
/// `R:caches\\`; `R:caches\\shared` and any other name are untouched.
fn mask_cache_id(s: &str) -> String {
    let mut out = String::new();
    let needle = r"R:caches\\";
    let mut rest = s;
    while let Some(i) = rest.find(needle) {
        out.push_str(&rest[..i + needle.len()]);
        let after = &rest[i + needle.len()..];
        let n = after.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        let lower_hex = after.bytes().take(n).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let boundary = after.as_bytes().get(n).is_none_or(|b| !b.is_ascii_hexdigit());
        if (14..=16).contains(&n) && lower_hex && boundary {
            out.push_str("<CACHE_ID>");
            rest = &after[n..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A6: the `lab plan` fixture holding `bin\d3dcompiler_47.dll`.
#[test]
fn v1p_lab_plan_golden() {
    let (code, out) = lab_plan_d3dc();
    let got = mask_cache_id(&strip_d3dc_entry(&golden_doc(code, &out)));
    let want = mask_cache_id(&strip_d3dc_entry(&read_golden("lab-plan.d3dcompiler_47.json")));
    assert_same(&got, &want, "lab plan d3dcompiler_47");
}

#[test]
fn cache_id_masking_is_narrow() {
    assert_eq!(mask_cache_id(r#"R:caches\\304d37139574c600"#), r#"R:caches\\<CACHE_ID>"#);
    assert_eq!(mask_cache_id(r#"R:caches\\e6156c95ecced457\\pipelines"#), r#"R:caches\\<CACHE_ID>\\pipelines"#);
    assert_eq!(mask_cache_id(r#"R:caches\\shared"#), r#"R:caches\\shared"#);
    assert_eq!(mask_cache_id(r#"R:caches\\shared\\dstorage"#), r#"R:caches\\shared\\dstorage"#);
    assert_eq!(mask_cache_id(r#"R:caches\\abcdef"#), r#"R:caches\\abcdef"#);
    assert_eq!(mask_cache_id(r#"R:caches\\ABCDEF0123456789"#), r#"R:caches\\ABCDEF0123456789"#);
    assert_eq!(mask_cache_id(r#"R:caches\\e6156c95ecced457ff"#), r#"R:caches\\e6156c95ecced457ff"#);
}

/// PV1P-5 (3): no committed golden holds an absolute path.
#[test]
fn v1p_goldens_hold_no_absolute_path() {
    let mut n = 0;
    for e in std::fs::read_dir(golden_dir()).unwrap() {
        let p = e.unwrap().path();
        let s = std::fs::read_to_string(&p).unwrap();
        let l = s.to_ascii_lowercase();
        let drive = l.as_bytes().windows(3).any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && (w[2] == b'\\' || w[2] == b'/'));
        assert!(!drive && !l.contains("\\users\\") && !l.contains("\\\\users\\\\") && !l.contains("lbench-test-"), "{}: an absolute path", p.display());
        n += 1;
    }
    assert_eq!(n, VH_FIXTURES.len() * 2 + 1, "golden count");
}

/// Print the goldens from the binary under test (stdout only: this test
/// writes nothing, SR11). Run once, on the base binary, before any V1-P
/// change: `cargo test -p mbench --test v1p_goldens -- --ignored
/// --nocapture print_base_goldens`; each document is printed between
/// `=== <name>` and `=== end` lines and saved by hand into
/// `tests/fixtures/v1p/` (the step-1 commit holds them).
#[test]
#[ignore]
fn print_base_goldens() {
    for fx in VH_FIXTURES {
        let f = vh_fixture(fx).unwrap_or_else(|| panic!("{fx}: printing needs MBENCH_VICEHOOK_DLL"));
        for private in [false, true] {
            let (code, out) = f.state(private);
            print!("=== {}\n{}=== end\n", golden_name(fx, private), golden_doc(code, &out));
        }
    }
    let (code, out) = lab_plan_d3dc();
    print!("=== lab-plan.d3dcompiler_47.json\n{}=== end\n", golden_doc(code, &out));
}
