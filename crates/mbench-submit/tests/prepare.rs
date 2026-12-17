// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-7a `submit --prepare` acceptance (A3, A4; SECV17-2, -4, -7, -9, -10;
//! PV17a-3, PV17a-4): the bundle's file set and bytes, the preview equal to
//! the written bytes, the manifest, coarsening, the four input refusals, the
//! write discipline, the exact read set, the DLL entries and the plants.

mod common;
use common::*;
use mbench_core::run2::{HwDetail, Opt};
use mbench_core::Needles;
use mbench_detect::guard::{protected_roots, GuardErr};
use mbench_detect::out::OutErr;
use mbench_detect::scan::HostEnv;
use mbench_report::evidence::sha256_hex;
use mbench_report::run::{RunDoc2, GB_BUCKETS};
use mbench_report::runinput::RealFs;
use mbench_submit::diag::{dll_entries, Diagnostics, SafeDllName, DLL_BASIS_TEXT};
use mbench_submit::{prepare, write_bundle, Ctx, SubmitErr, BUNDLE_FILES, SELF_BUILT_LABEL};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};

fn bundle_names() -> Vec<String> {
    let mut v: Vec<String> = BUNDLE_FILES.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

fn empty_pins() -> mbench_runtime::TestCopyPins {
    fixture_pins(&[("a.dll", 'a')])
}

/// Every byte under `dir`, for a "nothing written" check.
fn snap(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>, bool)> {
    tk::snapshot(dir)
}

/// A4: preview bytes == written bytes; evidence copied byte-exact; every
/// manifest line matches its file; run.json coarsened by default; labels.
#[test]
fn a4_preview_equals_written_and_manifest() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    let out = tk::mkdir(t.path(), "bundle");
    let pins = fixture_pins(&[("a.dll", 'a'), ("sub\\B.dll", 'b'), ("x.txt", 'c')]);
    let p = prep(&run, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap_or_else(|e| panic!("{}", e.code()));
    assert_eq!(names(&out), bundle_names());
    let mut w = p.written.clone();
    w.sort();
    assert_eq!(w, bundle_names());
    for f in BUNDLE_FILES {
        let disk = std::fs::read(out.join(f)).unwrap();
        assert_eq!(preview_section(&p.preview, f), disk.as_slice(), "{f}: preview == written bytes");
    }
    // Evidence is copied byte for byte; its hash in the bundle's run.json still holds.
    let ev = std::fs::read(out.join("evidence.json")).unwrap();
    assert_eq!(ev, std::fs::read(run.join("evidence.json")).unwrap());
    let d: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    d.validate().unwrap();
    assert_eq!(d.evidence_ref.as_option().unwrap().file_sha256, sha256_hex(&ev));
    // Manifest: one sorted `sha256  name` line per other file.
    let m = String::from_utf8(std::fs::read(out.join("manifest.sha256")).unwrap()).unwrap();
    let lines: Vec<&str> = m.lines().collect();
    assert_eq!(lines.len(), 3);
    let mut sorted = lines.clone();
    sorted.sort_by_key(|l| l[66..].to_string());
    assert_eq!(lines, sorted);
    for l in &lines {
        let (h, name) = (&l[..64], &l[66..]);
        assert_eq!(&l[64..66], "  ");
        assert_eq!(h, sha256_hex(&std::fs::read(out.join(name)).unwrap()).as_str(), "{name}");
    }
    // Coarse hardware by default: RAM/VRAM are GB bucket edges.
    assert_eq!(d.hardware_detail, HwDetail::CoarseGb);
    let Opt::Present(mach) = &d.machine else { panic!("machine") };
    assert_eq!(mach.ram_mb, Some(32 * 1024));
    assert_eq!(mach.gpu.as_ref().unwrap().dedicated_vram_mb, 16 * 1024);
    assert!(GB_BUCKETS.contains(&32) && GB_BUCKETS.contains(&16));
    let src: RunDoc2 = serde_json::from_slice(&std::fs::read(run.join("run.json")).unwrap()).unwrap();
    assert_eq!(src.hardware_detail, HwDetail::Exact);
    // Labels in the preview.
    assert!(p.preview.contains("hardware: coarse GB buckets"));
    assert_eq!(p.preview.matches(SELF_BUILT_LABEL).count(), 2, "exe and tool hashes are labelled");
    assert!(p.preview.contains(DLL_BASIS_TEXT));
    assert!(p.preview.contains("self-reported, unverified"));
    assert!(p.preview.contains(mbench_report::evidence::THREAT_MODEL_TEXT));
    // Diagnostics (PV17a-4).
    let diag: Diagnostics = serde_json::from_slice(&std::fs::read(out.join("diagnostics.json")).unwrap()).unwrap();
    assert_eq!(diag.tool_sha256.as_str(), hex('7'));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("diagnostics.json")).unwrap()).unwrap();
    for f in ["detect_summary", "meter_series", "presentmon_frame_types", "unpinned_dll_count", "gate_hits", "director_self_timing"] {
        assert_eq!(v[f], "absent", "{f}");
    }
    // No staging folder is left.
    assert!(!names(&out).iter().any(|n| n.starts_with(".staging")));
}

/// SECV17-10: `--fine-hardware` gives whole GB and the preview says so.
#[test]
fn fine_hardware_is_an_explicit_opt_in() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    let out = tk::mkdir(t.path(), "bundle");
    let p = prep(&run, &out, true, &empty_pins(), &needles(), &[], &mut RealFs).unwrap();
    let d: RunDoc2 = serde_json::from_slice(&std::fs::read(out.join("run.json")).unwrap()).unwrap();
    assert_eq!(d.hardware_detail, HwDetail::FineGb);
    let Opt::Present(mach) = &d.machine else { panic!("machine") };
    assert_eq!(mach.ram_mb, Some(32 * 1024));
    assert_eq!(mach.gpu.as_ref().unwrap().dedicated_vram_mb, 16 * 1024);
    assert!(p.preview.contains("by your --fine-hardware opt-in"));
}

/// PV17a-3: `submit --prepare` reads exactly `<dir>\run.json` and
/// `<dir>\evidence.json`, once each, through the `InputFs` seam.
#[test]
fn reads_exactly_run_and_evidence_once() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    let out = tk::mkdir(t.path(), "bundle");
    let mut fs = RecordingFs::default();
    prep(&run, &out, false, &empty_pins(), &needles(), &[], &mut fs).unwrap();
    assert_eq!(fs.reads, [run.join("run.json"), run.join("evidence.json")]);
    // S-TESTER (R4): plus one plain-file probe of pack-run.json (absent here, so not read).
    assert_eq!(fs.plain_checks, 3);
}

// --- S-TESTER (PLAN-TRUST R4) begin ---
/// A run on a recorded (untested) runtime is refused with its own code and
/// nothing is written (so no `basis: pinned` output exists); `pinned` and
/// no field behave as before.
#[test]
fn s_tester_recorded_runtime_is_refused() {
    let t = tk::temp();
    let run = make_run(t.path(), "rec", true);
    tk::put(&run, "pack-run.json", r#"{"schema":"x","trust_tier":"recorded"}"#);
    refused(t.path(), "recorded", &run, "SUBMIT_UNTESTED_RUNTIME", 3);
    let out = t.path().join("out-recorded");
    assert!(std::fs::read_dir(&out).unwrap().next().is_none(), "no bundle, no diagnostics with basis pinned");
    let run2 = make_run(t.path(), "pinned", true);
    tk::put(&run2, "pack-run.json", r#"{"schema":"x","trust_tier":"pinned"}"#);
    let out2 = tk::mkdir(t.path(), "bundle2");
    prep(&run2, &out2, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap();
    let run3 = make_run(t.path(), "bad", true);
    tk::put(&run3, "pack-run.json", "not json");
    refused(t.path(), "bad", &run3, "SUBMIT_JSON", 3);
}
// --- S-TESTER end ---

/// S-GENERIC finding c: a `pack-run.json` entry that is not a plain readable
/// file (here a directory) used to read as "no tier field" and let a
/// recorded run through; it must refuse, writing nothing.
#[test]
fn s_generic_pack_run_not_plain_is_refused() {
    let t = tk::temp();
    let run = make_run(t.path(), "dir", true);
    tk::mkdir(&run, "pack-run.json");
    let out = tk::mkdir(t.path(), "out-dir");
    let before = snap(&out);
    let e = prep(&run, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!(e.code(), "INPUT_NOT_PLAIN_FILE");
    assert_eq!(snap(&out), before, "something was written");
}

/// S-GENERIC (G7): `launch_facts: inferred` refuses as an untested runtime,
/// even with a pinned tier field.
#[test]
fn s_generic_inferred_run_is_refused() {
    let t = tk::temp();
    let run = make_run(t.path(), "inf", true);
    tk::put(&run, "pack-run.json", r#"{"schema":"x","trust_tier":"pinned","launch_facts":"inferred"}"#);
    refused(t.path(), "inferred", &run, "SUBMIT_UNTESTED_RUNTIME", 3);
}

/// cardfix item 2: a Director pack-run folder (pack-run.json, no run.json),
/// as `pack run` writes it. Submitting those is V1-7b (deferred), so the verb
/// refuses in plain words with its own code; the trust-tier refusal still
/// fires first for a recorded (or inferred) run; a pack-run.json that is not
/// a plain file or not JSON fails closed; nothing is written in every case.
#[test]
fn cardfix_director_run_folder_is_refused_in_plain_words() {
    let t = tk::temp();
    let director = |name: &str, record: &str| {
        let d = tk::mkdir(t.path(), name);
        tk::put(&d, "pack-run.json", record);
        tk::put(&d, "summary.json", "{}");
        tk::mkdir(&d, "vh");
        d
    };
    // The live recorded copy's case: tier recorded -> SUBMIT_UNTESTED_RUNTIME, out folder empty.
    let rec = director("d-rec", r#"{"schema":"x","trust_tier":"recorded"}"#);
    refused(t.path(), "d-rec", &rec, "SUBMIT_UNTESTED_RUNTIME", 3);
    assert!(std::fs::read_dir(t.path().join("out-d-rec")).unwrap().next().is_none(), "out folder empty");
    let inf = director("d-inf", r#"{"schema":"x","trust_tier":"pinned","launch_facts":"inferred"}"#);
    refused(t.path(), "d-inf", &inf, "SUBMIT_UNTESTED_RUNTIME", 3);
    // A pinned (or untagged) Director run: the plain "not available yet" refusal.
    for (tag, record) in [("d-pin", r#"{"schema":"x","trust_tier":"pinned","launch_facts":"profiled"}"#), ("d-old", r#"{"schema":"x"}"#)] {
        let d = director(tag, record);
        refused(t.path(), tag, &d, mbench_submit::DIRECTOR_RUN_NOT_YET_CODE, 3);
        let e = prep(&d, &tk::mkdir(t.path(), &format!("o2-{tag}")), false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
        assert_eq!(e, SubmitErr::DirectorRunNotYet);
        let plain = e.plain().unwrap();
        assert!(plain.contains("not available yet") && plain.contains("mbench score") && plain.contains("share export"), "{plain}");
        assert!(!plain.contains(":\\") && !plain.contains("%LOCALAPPDATA%"), "no path: {plain}");
    }
    // Fail closed: a bad or non-plain pack-run.json is refused as before.
    let bad = director("d-bad", "not json");
    refused(t.path(), "d-bad", &bad, "SUBMIT_JSON", 3);
    let d = tk::mkdir(t.path(), "d-dir");
    tk::mkdir(&d, "pack-run.json");
    refused(t.path(), "d-dir", &d, "INPUT_NOT_PLAIN_FILE", 2);
    // A folder with neither file keeps the old input refusal.
    let empty = tk::mkdir(t.path(), "d-none");
    refused(t.path(), "d-none", &empty, "INPUT_NOT_PLAIN_FILE", 2);
    // A run.json beside pack-run.json keeps the old path: the tier refusal still fires.
    let both = make_run(t.path(), "both", true);
    tk::put(&both, "pack-run.json", r#"{"schema":"x","trust_tier":"recorded"}"#);
    refused(t.path(), "both", &both, "SUBMIT_UNTESTED_RUNTIME", 3);
}

fn refused(t: &Path, tag: &str, run: &Path, want: &str, exit: u8) {
    let out = tk::mkdir(t, &format!("out-{tag}"));
    let before = snap(&out);
    let e = prep(run, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!(e.code(), want, "{tag}");
    assert_eq!(e.exit_code(), exit, "{tag}");
    assert_eq!(snap(&out), before, "{tag}: something was written");
}

/// SECV17-2 / SECV17-4 A4: the four refusals (and the summary recompute),
/// each with nothing written.
#[test]
fn refusals_write_nothing() {
    let t = tk::temp();
    let good = make_run(t.path(), "good", true);
    let ev = std::fs::read(good.join("evidence.json")).unwrap();
    let run2: RunDoc2 = serde_json::from_slice(&std::fs::read(good.join("run.json")).unwrap()).unwrap();
    // A v1 document (with an evidence file beside it).
    let d = tk::mkdir(t.path(), "v1");
    tk::put(&d, "run.json", report_golden("v1-run-single4.json"));
    tk::put(&d, "evidence.json", &ev);
    refused(t.path(), "not-v2", &d, "SUBMIT_NOT_V2", 3);
    // A v1 document read through the v1 reader and saved as v2.
    let d = tk::mkdir(t.path(), "legacy");
    let legacy = RunDoc2::from_legacy_v1(serde_json::from_slice(&report_golden("v1-run-single4.json")).unwrap());
    tk::put(&d, "run.json", serde_json::to_vec_pretty(&legacy).unwrap());
    tk::put(&d, "evidence.json", &ev);
    refused(t.path(), "legacy", &d, "SUBMIT_LEGACY", 3);
    // A hand-made local v2 document with evidence_ref absent.
    let d = tk::mkdir(t.path(), "noev");
    let noev = RunDoc2::local(run2.body(), None);
    noev.validate().unwrap();
    tk::put(&d, "run.json", serde_json::to_vec_pretty(&noev).unwrap());
    tk::put(&d, "evidence.json", &ev);
    refused(t.path(), "no-evidence", &d, "SUBMIT_NO_EVIDENCE", 3);
    // An edited evidence.json.
    let d = tk::mkdir(t.path(), "edited");
    tk::put(&d, "run.json", std::fs::read(good.join("run.json")).unwrap());
    tk::put(&d, "evidence.json", String::from_utf8(ev.clone()).unwrap().replacen("\"fps\":50.0", "\"fps\":50.5", 1));
    refused(t.path(), "edited", &d, "EVIDENCE_MISMATCH", 3);
    // A run.json whose summary differs from the series (hash re-pointed).
    let d = tk::mkdir(t.path(), "summary");
    let mut r = run2.clone();
    r.scenes[0].per_launch[0].windows += 1;
    tk::put(&d, "run.json", serde_json::to_vec_pretty(&r).unwrap());
    tk::put(&d, "evidence.json", &ev);
    refused(t.path(), "summary", &d, "EVIDENCE_MISMATCH", 3);
    // V1-7a repair (verifier F1): run.json's comparison claim or gates
    // edited, evidence and hash unchanged (2+2 A/B launches, one block).
    let ab: Vec<_> = (0..4).map(|i| launch_json(&format!("l{i}"), if i < 2 { "A" } else { "B" }, 1, &doc(50.0 + i as f64), "off")).collect();
    let abrun = make_run_with(t.path(), "ab", true, serde_json::Value::Array(ab));
    let ab_ev = std::fs::read(abrun.join("evidence.json")).unwrap();
    let ab2: serde_json::Value = serde_json::from_slice(&std::fs::read(abrun.join("run.json")).unwrap()).unwrap();
    let put_ab = |name: &str, r: &serde_json::Value| {
        serde_json::from_value::<RunDoc2>(r.clone()).unwrap().validate().unwrap();
        let d = tk::mkdir(t.path(), name);
        tk::put(&d, "run.json", serde_json::to_vec_pretty(r).unwrap());
        tk::put(&d, "evidence.json", &ab_ev);
        d
    };
    let mut r = ab2.clone();
    let c = &mut r["comparisons"][0];
    (c["effect_pct"], c["ci95_pct"], c["mde_pct"], c["claim"]) = (serde_json::json!(25.0), serde_json::json!([20.0, 30.0]), serde_json::json!(1.0), serde_json::json!("B_FASTER"));
    refused(t.path(), "claim", &put_ab("claim", &r), "EVIDENCE_MISMATCH", 3);
    let mut r = ab2.clone();
    let below = |g: &serde_json::Value| g["code"] != "LAUNCHES_BELOW_MIN";
    assert!(!r["reasons"].as_array().unwrap().iter().all(below));
    r["reasons"].as_array_mut().unwrap().retain(below);
    for s in r["scenes"].as_array_mut().unwrap() {
        s["gates"].as_array_mut().unwrap().retain(below);
    }
    refused(t.path(), "gatedrop", &put_ab("gatedrop", &r), "EVIDENCE_MISMATCH", 3);
    let out = tk::mkdir(t.path(), "out-ab");
    prep(&abrun, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap();
    // `report --import` output (a view) is no run folder.
    let d = tk::mkdir(t.path(), "view");
    tk::put(&d, "report.html", std::fs::read(good.join("report.html")).unwrap());
    refused(t.path(), "view", &d, "INPUT_NOT_PLAIN_FILE", 2);
    // A relative run folder is rejected by the path rules.
    refused(t.path(), "relative", Path::new("good"), "PATH_REJECTED_NOTABSOLUTEDRIVE", 2);
    // The control still passes.
    let out = tk::mkdir(t.path(), "out-good");
    prep(&good, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap();
}

/// SECV17-9: incomplete needles → exit 4 before any read, nothing written.
#[test]
fn incomplete_needles_exit_4_before_any_read() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", false);
    let out = tk::mkdir(t.path(), "bundle");
    let mut fs = RecordingFs::default();
    let e = prep(&run, &out, false, &empty_pins(), &Needles::base(), &[], &mut fs).unwrap_err();
    assert_eq!((e.exit_code(), e), (4, SubmitErr::NeedlesIncomplete));
    assert!(fs.reads.is_empty() && fs.plain_checks == 0 && fs.probes == 0);
    assert!(names(&out).is_empty());
}

/// Input 4: the tool's own hash cannot be read → refused, nothing written.
#[test]
fn tool_hash_failure_writes_nothing() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", false);
    let out = tk::mkdir(t.path(), "bundle");
    let pins = empty_pins();
    let n = needles();
    let e = prepare(&run, &out, false, &mut Ctx { roots: &[], needles: &n, fs: &mut RealFs, pins: &pins, tool_sha256: no_tool }).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("SUBMIT_TOOL_HASH", 2));
    assert!(names(&out).is_empty());
    // The real own-exe hash is a full SHA-256.
    assert!(mbench_submit::own_exe_sha256().is_some());
}

/// SECV17-9: any other file name → SUBMIT_FILE_NAME, nothing promoted, no staging left.
#[test]
fn extra_file_name_refused() {
    let t = tk::temp();
    let out = tk::mkdir(t.path(), "bundle");
    let n = needles();
    for bad in ["extra.txt", "x.lbplan", "canonical.json", "director.log", "RUN.json"] {
        let files: Vec<(&str, Vec<u8>)> = vec![("run.json", b"{}".to_vec()), (bad, b"x".to_vec())];
        let e = write_bundle(&out, &[], &n, &files, "h").unwrap_err();
        assert_eq!(e.code(), "SUBMIT_FILE_NAME", "{bad}");
        assert!(names(&out).is_empty(), "{bad}");
    }
}

/// SECV17-9: `--out` inside a fake package tree or on a protected root is
/// refused (exit 6), nothing written.
#[test]
fn out_guard() {
    let t = tk::temp();
    let run = make_run(t.path(), "run", false);
    let pkg = tk::mkdir(t.path(), "Pkg");
    tk::put(&pkg, "bin\\larp.exe", b"MZ");
    let under = tk::mkdir(&pkg, "bundles");
    let e = prep(&run, &under, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!(e, SubmitErr::Output(OutErr::Guard(GuardErr::HoldsPackage)));
    assert_eq!(e.exit_code(), 6);
    assert!(names(&under).is_empty());
    let local = tk::mkdir(t.path(), "Local");
    let prot = tk::mkdir(&tk::mkdir(&local, "LarpLauncher"), "out");
    let roots = protected_roots(&HostEnv { local_appdata: Some(local), ..HostEnv::default() }, None);
    let e = prep(&run, &prot, false, &empty_pins(), &needles(), &roots, &mut RealFs).unwrap_err();
    assert_eq!(e, SubmitErr::Output(OutErr::Guard(GuardErr::Protected)));
    assert!(names(&prot).is_empty());
    // An existing bundle file is never replaced.
    let out = tk::mkdir(t.path(), "busy");
    tk::put(&out, "run.json", b"mine");
    let e = prep(&run, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!(e, SubmitErr::Output(OutErr::DestinationExists("run.json".into())));
    assert_eq!(names(&out), ["run.json"]);
}

/// PV17a-4 / PV17a-6: the DLL entries of a fixture pins document; no `source`
/// plant and no unpinned name appears anywhere in the bundle or preview.
#[test]
fn dll_entries_from_fixture_pins() {
    let pins = fixture_pins(&[("a.dll", 'a'), ("sub\\B.dll", 'b'), ("x.txt", 'c')]);
    let e = dll_entries(&pins).unwrap();
    assert_eq!(e.iter().map(|x| (x.name.as_str(), x.sha256.as_str().to_string())).collect::<Vec<_>>(), [("a.dll", hex('a')), ("sub\\B.dll", hex('b'))]);
    let v = serde_json::to_value(&e).unwrap();
    assert!(v.as_array().unwrap().iter().all(|x| x["basis"] == "pinned" && x["version"] == "absent"));
    let t = tk::temp();
    let run = make_run(t.path(), "run", true);
    let out = tk::mkdir(t.path(), "bundle");
    let p = prep(&run, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap();
    let mut all = vec![p.preview.clone().into_bytes()];
    all.extend(BUNDLE_FILES.iter().map(|f| std::fs::read(out.join(f)).unwrap()));
    for b in &all {
        for gone in ["bobbuilder", "bob builder", "companyname", "unpinned.dll", "sometestuser.dll", "x.txt"] {
            assert!(!contains_ci(b, gone), "{gone} in the bundle");
        }
    }
    // Unpinned names are never listed: the entries are a pure function of the pins.
    assert!(!e.iter().any(|x| x.name.as_str().eq_ignore_ascii_case("unpinned.dll")));
}

/// PV17a-6: a pinned `Users\x.dll` (which `parse` accepts) → SUBMIT_DIAG_NAME,
/// nothing written.
#[test]
fn users_dll_name_refused() {
    let pins = fixture_pins(&[("Users\\x.dll", 'a')]);
    assert!(mbench_runtime::pins::rel_name_ok("Users\\x.dll"));
    let t = tk::temp();
    let run = make_run(t.path(), "run", false);
    let out = tk::mkdir(t.path(), "bundle");
    let e = prep(&run, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!((e.code().as_str(), e.exit_code()), ("SUBMIT_DIAG_NAME", 3));
    assert!(names(&out).is_empty());
}

/// PV17a-4: over the embedded pins, one entry per folded `.dll` manifest name,
/// each a valid SafeDllName.
#[test]
fn embedded_pins_entry_count() {
    let pins = mbench_runtime::larp_testcopy_pins();
    let want = pins.manifest.iter().filter(|m| m.folded.ends_with(".dll")).count();
    assert!(want > 0);
    let e = dll_entries(&pins).unwrap();
    assert_eq!(e.len(), want);
    assert!(e.iter().all(|x| SafeDllName::new(x.name.as_str()).is_some()));
    let mut folded: Vec<String> = e.iter().map(|x| x.name.as_str().to_lowercase()).collect();
    let sorted = {
        let mut s = folded.clone();
        s.sort();
        s
    };
    assert_eq!(folded, sorted, "sorted by folded name");
    folded.dedup();
    assert_eq!(folded.len(), want);
}

/// Every string leaf of `v`.
fn leaves(v: &serde_json::Value, cur: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        serde_json::Value::String(_) => out.push(cur.clone()),
        serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| {
            cur.push(i.to_string());
            leaves(x, cur, out);
            cur.pop();
        }),
        serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| {
            cur.push(k.clone());
            leaves(x, cur, out);
            cur.pop();
        }),
        _ => {}
    }
}

fn at<'a>(v: &'a mut serde_json::Value, p: &[String]) -> &'a mut serde_json::Value {
    p.iter().fold(v, |c, k| if let Ok(i) = k.parse::<usize>() { &mut c[i] } else { &mut c[k.as_str()] })
}

/// The plant outcome: refused with nothing written, or written with the plant
/// absent from every bundle file and the preview.
fn plant_outcome(t: &Path, tag: &str, run: &Path, pins: &mbench_runtime::TestCopyPins, needle: &str) {
    let out = tk::mkdir(t, &format!("o-{tag}"));
    match prep(run, &out, false, pins, &needles(), &[], &mut RealFs) {
        Err(_) => assert!(names(&out).is_empty(), "{tag}: refused but wrote"),
        Ok(p) => {
            assert!(!contains_ci(p.preview.as_bytes(), needle), "{tag}: plant in the preview");
            for f in BUNDLE_FILES {
                assert!(!contains_ci(&std::fs::read(out.join(f)).unwrap(), needle), "{tag}: plant in {f}");
            }
        }
    }
}

/// A3 (body + SECV17-6/-7 as narrowed for V1-7a): every plant in every string
/// field of run.json (incl. the detect-derived machine/setup fields and every
/// SafeStr field) is refused or absent from the bundle; plants as extra
/// fields are refused; a plant consistent in run.json and evidence.json (a
/// user name as the launch id) is caught by the self-test (exit 4).
#[test]
fn a3_plants_in_run_json_are_refused_or_removed() {
    let t = tk::temp();
    let good = make_run(t.path(), "good", true);
    let ev = std::fs::read(good.join("evidence.json")).unwrap();
    let base: serde_json::Value = serde_json::from_slice(&std::fs::read(good.join("run.json")).unwrap()).unwrap();
    let mut paths = Vec::new();
    leaves(&base, &mut vec![], &mut paths);
    assert!(paths.len() > 40, "{}", paths.len());
    for must in [&["machine", "present", "cpu"][..], &["runtime", "id"], &["runtime", "profile_id", "present"], &["gpu", "driver", "present"], &["setup_effective", "present", "package", "branch"]] {
        assert!(paths.iter().any(|p| p.iter().map(String::as_str).eq(must.iter().copied())), "{must:?} not planted");
    }
    let pins = empty_pins();
    let mut n = 0;
    for (i, p) in paths.iter().enumerate() {
        for (j, (what, plant, needle)) in plants().into_iter().enumerate() {
            // A bare user name also in lower case (SafeProfileId is lower case).
            for value in [plant.clone(), plant.to_lowercase()] {
                let mut v = base.clone();
                *at(&mut v, p) = serde_json::json!(value);
                let d = tk::mkdir(t.path(), &format!("r{i}-{j}-{}", value == plant));
                tk::put(&d, "run.json", serde_json::to_vec_pretty(&v).unwrap());
                tk::put(&d, "evidence.json", &ev);
                plant_outcome(t.path(), &format!("{i}-{j}-{}", value == plant), &d, &pins, &needle);
                n += 1;
                let _ = what;
            }
        }
    }
    assert!(n > 500);
    // Extra (unknown) fields carrying device identifiers are refused.
    for obj in [&[][..], &["machine", "present"][..], &["machine", "present", "gpu"][..], &["gpu"][..], &["runtime"][..]] {
        for (k, (_, plant, _)) in ["guid", "mac", "serial", "luid", "subsys", "version_info"].iter().zip(plants().into_iter().skip(6)) {
            let mut v = base.clone();
            let o = obj.iter().fold(&mut v, |c, k| &mut c[*k]);
            o[*k] = serde_json::json!(plant);
            let d = tk::mkdir(t.path(), &format!("x-{}-{k}", obj.join("-")));
            tk::put(&d, "run.json", serde_json::to_vec_pretty(&v).unwrap());
            tk::put(&d, "evidence.json", &ev);
            let out = tk::mkdir(t.path(), &format!("ox-{}-{k}", obj.join("-")));
            let e = prep(&d, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap_err();
            assert_eq!(e.code(), "SUBMIT_JSON", "{obj:?}.{k}");
            assert!(names(&out).is_empty());
        }
    }
    // A user name as the launch id in both files passes the typed parse and
    // the evidence check, and is caught by the self-test: exit 4, nothing written.
    let ls: Vec<_> = (0..4).map(|i| launch_json(if i == 0 { USER } else { ["l1", "l2", "l3"][i - 1] }, "A", 1, &doc(50.0 + i as f64), "off")).collect();
    let inp = tk::put(t.path(), "named.in.json", serde_json::to_vec(&serde_json::json!({"schema": "mbench-runinput/1", "launches": ls})).unwrap());
    let named = tk::mkdir(t.path(), "named");
    // Written on a PC whose user is someone else (so `report` itself passes).
    let mut other = Needles::base();
    other.add(mbench_core::NeedleKind::UserProfile, "C:\\Users\\SomebodyElse");
    mbench_report::cli::report(&inp, &named, None, &mut mbench_report::cli::Ctx { roots: &[], needles: &other, fs: &mut RealFs, opts: Default::default(), view_hook: None }).unwrap();
    let out = tk::mkdir(t.path(), "o-named");
    let e = prep(&named, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap_err();
    assert!(matches!(e, SubmitErr::Privacy(_)), "{}", e.code());
    assert_eq!(e.exit_code(), 4);
    assert!(names(&out).is_empty());
}

/// A3 through evidence.json: a plant in its string fields breaks the hash
/// (refused); a position-readback field is refused by the typed parse.
#[test]
fn a3_plants_in_evidence_are_refused() {
    let t = tk::temp();
    let good = make_run(t.path(), "good", false);
    let run = std::fs::read(good.join("run.json")).unwrap();
    let base: serde_json::Value = serde_json::from_slice(&std::fs::read(good.join("evidence.json")).unwrap()).unwrap();
    let mut paths = Vec::new();
    leaves(&base, &mut vec![], &mut paths);
    let pins = empty_pins();
    for (i, p) in paths.iter().enumerate() {
        for (j, (_, plant, needle)) in plants().into_iter().enumerate() {
            let mut v = base.clone();
            *at(&mut v, p) = serde_json::json!(plant);
            let d = tk::mkdir(t.path(), &format!("e{i}-{j}"));
            tk::put(&d, "run.json", &run);
            tk::put(&d, "evidence.json", serde_json::to_vec(&v).unwrap());
            plant_outcome(t.path(), &format!("e{i}-{j}"), &d, &pins, &needle);
        }
    }
    let mut v = base.clone();
    v["launches"][0]["windows"][0]["pos"] = serde_json::json!([1.0, 2.0, 3.0]);
    let d = tk::mkdir(t.path(), "pos");
    tk::put(&d, "run.json", &run);
    tk::put(&d, "evidence.json", serde_json::to_vec(&v).unwrap());
    let out = tk::mkdir(t.path(), "o-pos");
    let e = prep(&d, &out, false, &pins, &needles(), &[], &mut RealFs).unwrap_err();
    assert_eq!(e.code(), "EVIDENCE_JSON");
    assert!(names(&out).is_empty());
}

/// SECV17-7 second line: a device identifier typed into a free token field
/// (here a MAC as the launch id in both files) is refused by the bundle's
/// identifier scan: exit 4, nothing written.
#[test]
fn device_id_in_a_token_field_is_refused() {
    let t = tk::temp();
    let ls: Vec<_> = (0..4).map(|i| launch_json(if i == 0 { "00-1A-2B-3C-4D-5E" } else { ["l1", "l2", "l3"][i - 1] }, "A", 1, &doc(50.0 + i as f64), "off")).collect();
    let run = make_run_with(t.path(), "mac", false, serde_json::Value::Array(ls));
    let out = tk::mkdir(t.path(), "o");
    let e = prep(&run, &out, false, &empty_pins(), &needles(), &[], &mut RealFs).unwrap_err();
    assert!(matches!(e, SubmitErr::DeviceId(_)), "{}", e.code());
    assert_eq!(e.exit_code(), 4);
    assert!(names(&out).is_empty());
}
