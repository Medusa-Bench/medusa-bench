// SPDX-License-Identifier: GPL-3.0-or-later
//! S2 acceptance 2, 7-9 at CLI level: exit codes, share-safe output, hardening,
//! and the private real-log fixture (numbers only, no snapshots, SR11).

use mbench_core::{Flag, LogEventKind, ManifestState, WindowsDoc};
use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mbench"))
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(exe()).arg("analyze-log").args(args).output().unwrap()
}

fn run_file(f: &Path, extra: &[&str]) -> Output {
    let mut a: Vec<&std::ffi::OsStr> = vec![f.as_os_str()];
    a.extend(extra.iter().map(std::ffi::OsStr::new));
    run(&a)
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("mbench-logs").join("tests").join("corpus").join(name)
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn doc(o: &Output) -> WindowsDoc {
    serde_json::from_slice(&o.stdout).expect("bare mbench-windows/1 JSON")
}

#[test]
fn human_and_json_output_for_the_corpus() {
    let f = corpus("canonical_window.txt");
    let o = run_file(&f, &[]);
    assert_eq!(o.status.code(), Some(0));
    let h = out(&o);
    assert!(h.contains("windows        2 (2 in the world") && h.contains("larp-canonical"), "{h}");
    let o = run_file(&f, &["--json"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(doc(&o).windows.len(), 2);
}

#[test]
fn exit_2_for_missing_directory_and_junction() {
    let t = tk::temp();
    let missing = t.path().join("nope.txt");
    assert_eq!(run_file(&missing, &[]).status.code(), Some(2));
    assert_eq!(run_file(t.path(), &[]).status.code(), Some(2), "a directory");
    let target = tk::put(t.path(), "real\\play.txt", std::fs::read(corpus("canonical_window.txt")).unwrap());
    let link = t.path().join("link");
    tk::junction(&link, target.parent().unwrap());
    assert_eq!(run_file(&link, &[]).status.code(), Some(2), "a junction");
    assert_eq!(run_file(&link.join("play.txt"), &[]).status.code(), Some(0), "a plain file below a junction is a normal path, only the final component is checked");
}

#[test]
fn exit_5_when_no_windows_but_counts_are_printed() {
    let o = run_file(&corpus("optiscaler.txt"), &[]);
    assert_eq!(o.status.code(), Some(5));
    assert!(out(&o).contains("variant        unknown"), "{}", out(&o));
    assert!(out(&o).contains("unparsed"));
    // A UTF-16 log is not guessed.
    let t = tk::temp();
    let mut b = vec![0xFFu8, 0xFE];
    for c in std::fs::read_to_string(corpus("canonical_window.txt")).unwrap().encode_utf16() {
        b.extend_from_slice(&c.to_le_bytes());
    }
    let f = tk::put(t.path(), "u16.txt", b);
    let o = run_file(&f, &["--json"]);
    assert_eq!(o.status.code(), Some(5));
    assert!(doc(&o).unparsed.undecodable_lines >= 1);
}

#[test]
fn hardening_ten_mb_line_and_sparse_over_cap() {
    let t = tk::temp();
    let f = tk::put(t.path(), "big-line.txt", vec![b'x'; 10 * 1024 * 1024]);
    let d = doc(&run_file(&f, &["--json"]));
    assert_eq!(d.unparsed.long_lines, 1);
    let f = tk::sparse(t.path(), "sparse.txt", 300 * 1024 * 1024);
    let o = run_file(&f, &["--json"]);
    assert_eq!(o.status.code(), Some(5));
    assert!(doc(&o).unparsed.truncated);
}

/// Substrings and patterns that must never appear in default output.
fn assert_no_private_text(text: &str) {
    for bad in ["C:\\", "Users", "Downloads", "dir=", "Synthetic"] {
        assert!(!text.contains(bad), "default output contains {bad:?}");
    }
    let b = text.as_bytes();
    // time of day `hh:mm:ss`, and a 32-hex pipeline hash
    for w in b.windows(8) {
        let d = |i: usize| w[i].is_ascii_digit();
        assert!(!(d(0) && d(1) && w[2] == b':' && d(3) && d(4) && w[5] == b':' && d(6) && d(7)), "time of day in output");
    }
    let mut run = 0;
    for &c in b {
        run = if c.is_ascii_digit() || (b'a'..=b'f').contains(&c) { run + 1 } else { 0 };
        assert!(run < 32, "32-hex hash in output");
    }
}

#[test]
fn privacy_synthetic_log_with_personal_paths() {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "SomeName".into());
    let t = tk::temp();
    let log = format!(
        "{}\n{}\n{}\n[2026-12-09 10:00:00.100] [info] Config::Reload Trying to load ini from: C:\\Users\\{user}\\Downloads\\Pkg\\bin\\OptiScaler.ini\n[2026-12-09 10:00:00.200] [warning] OptiScaler v0.9.5-final (90d9568) loaded\n",
        "2026-12-09T10:00:00.000000Z  INFO larp_gpu::frame: frame interval: requested and selected interval=16.667ms selected=16.667ms",
        format_args!("2026-12-09T10:00:01.000000Z  INFO larp_hle::modules::dstorage::store: dstorage store: read dir=C:\\Users\\{user}\\Downloads\\Pkg\\Larp\\cache\\dstorage entries=1 mb=2 cap_gb=3 bad_records=0"),
        format_args!("2026-12-09T10:00:05.000000Z  INFO larp_gpu::host: times between presents over 300 frames: shortest 1.0 ms, median 16.7, 95th percentile 17.0, 99th 17.5, longest 20.0; change from one to the next: median 0.1 ms, 95th percentile 0.2, largest 0.5"),
    ) + "2026-12-09T10:00:05.000100Z  INFO larp_gpu::host: 60.0 fps, 16.7 ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), 900 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; the card about 50% busy\n";
    let f = tk::put(t.path(), "synthetic.txt", log);
    for extra in [&[][..], &["--json"][..]] {
        let o = run_file(&f, extra);
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let text = out(&o);
        assert!(!text.to_lowercase().contains(&user.to_lowercase()), "user name in default output");
        assert_no_private_text(&text);
    }
    // Private output carries the folder, and is not a bare WindowsDoc.
    let o = run_file(&f, &["--include-private"]);
    assert!(out(&o).contains("--- private (not share-safe) ---") && out(&o).contains("dstorage dir"));
    let o = run_file(&f, &["--json", "--include-private"]);
    assert!(serde_json::from_slice::<WindowsDoc>(&o.stdout).is_err());
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["private"]["dstorage_dir"].is_string() && v["doc"]["windows"].is_array());
}

/// Real-log numbers (S2 acceptance 7). `MBENCH_PRIVATE_FIXTURES` names a folder
/// holding a copy of the 12-09 `play.log`; skipped when unset. Numbers only.
#[test]
fn private_fixture_real_log_numbers() {
    let Some(dir) = std::env::var_os("MBENCH_PRIVATE_FIXTURES") else {
        eprintln!("skipped: MBENCH_PRIVATE_FIXTURES is not set");
        return;
    };
    let f = PathBuf::from(dir).join("play.log");
    let o = run_file(&f, &["--json"]);
    assert_eq!(o.status.code(), Some(0));
    assert_no_private_text(&out(&o));
    let d = doc(&o);
    let u = &d.unparsed;
    assert_eq!((u.meter, u.meter_orphan), (0, 0));
    assert_eq!(d.windows.len(), 1539);
    assert_eq!(serde_json::to_string(&d.variant).unwrap(), "\"larp-canonical\"");
    assert_eq!(d.windows.iter().filter(|w| w.iv.is_some() && w.vram.is_some()).count(), 1539);
    assert_eq!(d.windows.iter().filter(|w| w.in_world).count(), 1489);
    let s = mbench_logs::analyze::summarize(&d);
    let near = |a: Option<f64>, b: f64, tol: f64| assert!((a.unwrap() - b).abs() <= tol, "{a:?} vs {b}");
    near(s.all.median_fps, 34.3, 0.05);
    near(s.in_world.median_fps, 34.1, 0.05);
    near(s.all.tw_fps, 35.54, 0.05);
    near(s.in_world.tw_fps, 34.74, 0.05);
    assert!((s.all.seconds - 7814.5).abs() <= 78.145, "sum dt {}", s.all.seconds);
    assert!((s.span_seconds - 7809.0).abs() <= 8.0);
    assert!((s.all.seconds / s.span_seconds - 1.0).abs() < 0.005, "Sum dt is within 0.5% of the window span");
    // Budget.
    assert_eq!(d.windows[0].vram.unwrap().local_budget_mb, 15419);
    assert_eq!(d.windows.iter().take_while(|w| w.vram.unwrap().local_budget_mb == 15419).count(), 249);
    assert_eq!(d.windows[249].vram.unwrap().local_budget_mb, 14110);
    assert_eq!(s.min_budget_mb, Some(13751));
    assert!(d.flags.contains(&Flag::VramBudgetDropped));
    let drops: Vec<_> = d.events.iter().filter(|e| matches!(e.kind, LogEventKind::BudgetDrop { .. })).collect();
    assert_eq!((drops[0].kind.clone(), drops[0].after_seq), (LogEventKind::BudgetDrop { from_mb: 15419, to_mb: 14110 }, Some(249)));
    // Total count under the S2 rule (decrease, <= running max - 64, running max per segment).
    assert_eq!(drops.len(), 286);
    // Waits and events.
    let ev: Vec<&LogEventKind> = d.events.iter().map(|e| &e.kind).collect();
    assert_eq!(ev.iter().filter(|k| matches!(k, LogEventKind::PipelineWait { .. })).count(), 1);
    assert!(ev.contains(&&LogEventKind::PipelineWait { ms: 965, frame: 74079 }));
    assert_eq!(s.windows_being_made, 4);
    assert_eq!(ev.iter().filter(|k| matches!(k, LogEventKind::SceneBreak { .. })).count(), 10);
    let minutes: Vec<_> = ev.iter().filter_map(|k| if let LogEventKind::SessionMinute { fps, .. } = k { Some(fps.is_some()) } else { None }).collect();
    assert_eq!((minutes.len(), minutes.iter().filter(|x| **x).count()), (128, 126));
    assert!(!d.unparsed.by_target.keys().any(|k| k.as_str().ends_with("::sessionwatch")), "no sessionwatch line is unparsed");
    assert_eq!(ev.iter().filter(|k| matches!(k, LogEventKind::WarmManifest { .. })).count(), 1);
    assert!(ev.contains(&&LogEventKind::WarmManifest { state: ManifestState::Loaded }));
    assert!(ev.contains(&&LogEventKind::PipelinesReady { made: 89442, created_without_blob: 0, loaded_with_blob: 6753, skipped_with_blob: 82689, manifest_skipped: 82686 }));
    assert!(!d.flags.contains(&Flag::ColdManifest) && !d.flags.contains(&Flag::DeviceRemoved));
    let fi: Vec<f64> = ev.iter().filter_map(|k| if let LogEventKind::FrameInterval { selected_ms, .. } = k { Some(*selected_ms) } else { None }).collect();
    assert_eq!((fi.len(), fi[0]), (5, 16.667));
    assert!(ev.contains(&&LogEventKind::DstorageStore { entries: 24596, mb: 3240, cap_gb: 256, bad_records: 0 }));
    assert!(ev.iter().any(|k| matches!(k, LogEventKind::OptiLoaded { version, .. } if version.as_str() == "0.9.5-final")));
    assert_eq!(ev.iter().filter(|k| matches!(k, LogEventKind::OptiFrameCountJump)).count(), 3);
    let fg: Vec<String> = ev.iter().filter_map(|k| if let LogEventKind::OptiFgConfig { key, value } = k { Some(format!("{key:?}={value}")) } else { None }).collect();
    assert!(fg.contains(&"Enabled=true".to_string()) && fg.contains(&"FGInput=upscaler".to_string()));
    // Human output is also share-safe.
    assert_no_private_text(&out(&run_file(&f, &[])));
}

/// S3 carry-over 1: budgets next to u32::MAX must not overflow the drop test
/// (a debug build panicked: the parser's catch_unwind turned it into exit 5).
/// 4294967295 then 4294967290 is a 5 MB step: no BudgetDrop, exit 0.
#[test]
fn budget_near_u32_max_does_not_overflow() {
    let t = tk::temp();
    let win = |sec: u32, budget: u64| {
        format!(
            "2026-12-09T10:00:{sec:02}.000000Z  INFO larp_gpu::host: times between presents over 300 frames: shortest 1.0 ms, median 16.7, 95th percentile 17.0, 99th 17.5, longest 20.0; change from one to the next: median 0.1 ms, 95th percentile 0.2, largest 0.5\n\
             2026-12-09T10:00:{sec:02}.000100Z  INFO larp_gpu::host: 60.0 fps, 16.7 ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), 900 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; the card about 50% busy\n\
             2026-12-09T10:00:{sec:02}.000200Z  INFO larp_gpu::host:   card memory, the system's count: the card's own in use 9000 MB of a budget of {budget} MB, the PC's shared with the card in use 900 MB of 15132 MB\n"
        )
    };
    let f = tk::put(t.path(), "near-max.txt", win(5, 4_294_967_295) + &win(10, 4_294_967_290));
    let o = run_file(&f, &["--json"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let d = doc(&o);
    assert_eq!(d.windows.len(), 2);
    assert_eq!(d.windows[1].vram.unwrap().local_budget_mb, 4_294_967_290);
    assert!(!d.events.iter().any(|e| matches!(e.kind, LogEventKind::BudgetDrop { .. })), "a 5 MB step is not a drop");
}
