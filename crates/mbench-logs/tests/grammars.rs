// SPDX-License-Identifier: GPL-3.0-or-later
//! S2 acceptance 1-6: the synthetic golden corpus (`tests/corpus/*.txt`, read by
//! explicit path, never filtered by extension) and generated fixtures.

use mbench_core::*;
use mbench_logs::analyze::{dt_ms, summarize};
use mbench_logs::{parse_reader, Parsed};
use std::path::Path;

fn corpus(name: &str) -> Parsed {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("corpus").join(name);
    parse_reader(std::fs::File::open(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
}

fn parse_str(s: &str) -> Parsed {
    parse_reader(s.as_bytes())
}

/// `2026-12-09T10:00:00Z` plus `t_ms`.
fn ts(t_ms: i64) -> String {
    let s = t_ms / 1000;
    format!("2026-12-09T{:02}:{:02}:{:02}.{:03}000Z", 10 + s / 3600, (s / 60) % 60, s % 60, t_ms % 1000)
}

fn l(t_ms: i64, target: &str, msg: &str) -> String {
    format!("{}  INFO {target}: {msg}", ts(t_ms))
}

const H: &str = "larp_gpu::host";

fn iv_line(n: u32) -> String {
    format!("times between presents over {n} frames: shortest 1.0 ms, median 16.7, 95th percentile 17.0, 99th 17.5, longest 20.0; change from one to the next: median 0.1 ms, 95th percentile 0.2, largest 0.5")
}

fn fps_line(fps: f64, draws: u32) -> String {
    format!(
        "{fps:.1} fps, {:.1} ms/frame (0.5 ms preparing: copies 0.1 ms 2.5 MB; 9.0 ms on the GPU; 0.2 ms copying back 0.4 MB), {draws} draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions; the card about 50% busy",
        1000.0 / fps
    )
}

fn mem_line(budget: u32, used: u32) -> String {
    format!("  card memory, the system's count: the card's own in use {used} MB of a budget of {budget} MB, the PC's shared with the card in use 900 MB of 15132 MB")
}

/// One window ending at `t_end_ms`: G-IV, G-FPS and optionally G-MEM.
fn win(t_end_ms: i64, n: u32, fps: f64, draws: u32, budget: Option<u32>) -> Vec<String> {
    let mut v = vec![l(t_end_ms, H, &iv_line(n)), l(t_end_ms, H, &fps_line(fps, draws))];
    if let Some(b) = budget {
        v.push(l(t_end_ms, H, &mem_line(b, b / 2)));
    }
    v
}

fn log(lines: Vec<String>) -> String {
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

/// A log of 5 s windows (n=300, fps=60) ending at 5000, 10000, ...
fn steady(count: usize, draws: u32) -> Vec<String> {
    (1..=count as i64).flat_map(|i| win(i * 5000, 300, 60.0, draws, None)).collect()
}

fn events(p: &Parsed) -> Vec<&LogEventKind> {
    p.doc.events.iter().map(|e| &e.kind).collect()
}

#[test]
fn corpus_files_are_not_dot_log() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("corpus");
    let names: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.len() >= 8);
    assert!(names.iter().all(|n| n.ends_with(".txt") && n != "play.log"), "{names:?}");
}

#[test]
fn g_iv_g_fps_busy_g_mem_exact_values() {
    let p = corpus("canonical_window.txt");
    let d = &p.doc;
    assert_eq!(d.variant, Variant::LarpCanonical);
    assert_eq!(d.session_date.as_ref().unwrap().as_str(), "2026-12-09");
    assert_eq!(d.windows.len(), 2);
    assert_eq!((d.unparsed.meter, d.unparsed.meter_orphan), (0, 0));
    let w = &d.windows[0];
    assert_eq!((w.seq, w.t_end_ms, w.n_frames), (0, 5000, Some(300)));
    assert_eq!((w.fps, w.ms_per_frame), (60.0, 16.7));
    assert_eq!((w.draws, w.busy_pct, w.dropped, w.being_made, w.indirect), (Some(1200), Some(55), Some(3), Some(2), Some(7)));
    let iv = w.iv.as_ref().unwrap();
    assert_eq!((iv.shortest, iv.p50, iv.p95, iv.p99, iv.longest), (1.5, 16.7, 17.2, 20.5, 261.7));
    assert_eq!((iv.step_p50, iv.step_p95, iv.step_max), (0.3, 1.1, 257.9));
    assert_eq!(w.vram, Some(Vram { local_used_mb: 9000, local_budget_mb: 15419, shared_used_mb: 900, shared_total_mb: 15132 }));
    assert!((dt_ms(w).unwrap() - 5000.0).abs() < 1e-9);
    // The BUSY "unknown" form.
    let w = &d.windows[1];
    assert_eq!((w.t_end_ms, w.n_frames, w.fps, w.ms_per_frame, w.draws), (10_000, Some(250), 50.0, 20.0, Some(800)));
    assert_eq!((w.busy_pct, w.being_made), (None, Some(0)));
    assert!((dt_ms(w).unwrap() - 5000.0).abs() < 1e-9);
    assert_eq!(w.vram.unwrap().shared_used_mb, 950);
    assert!(matches!(events(&p)[0], LogEventKind::FrameInterval { requested_ms, selected_ms } if *requested_ms == 16.667 && *selected_ms == 16.667));
}

#[test]
fn assembly_interleaving_alone_and_orphans() {
    let p = corpus("assembly.txt");
    let d = &p.doc;
    assert_eq!(d.windows.len(), 3);
    // Interleaved lines between G-IV and G-FPS: still one window with iv and memory.
    assert!(d.windows[0].iv.is_some());
    assert_eq!(d.windows[0].vram.unwrap().local_used_mb, 8000);
    // G-FPS alone.
    assert!(d.windows[1].iv.is_none() && d.windows[1].n_frames.is_none());
    assert_eq!(d.windows[1].vram.unwrap().local_used_mb, 8100);
    // A second G-MEM and a G-IV that waited too long are orphans.
    assert_eq!(d.unparsed.meter_orphan, 2);
    assert!(d.windows[2].iv.is_none());
    assert_eq!(d.unparsed.meter, 0);
    assert_eq!(d.unparsed.by_target.values().sum::<u64>(), 4 + 1, "four same-target non-meter host lines and one reflex line");
}

#[test]
fn crlf_and_ansi_coloured_targets() {
    let p = corpus("crlf_ansi.txt");
    assert_eq!(p.doc.windows.len(), 1);
    let w = &p.doc.windows[0];
    assert_eq!((w.n_frames, w.fps, w.draws, w.busy_pct), (Some(288), 57.2, Some(1), Some(6)));
    assert_eq!(p.doc.unparsed.meter, 0);
    assert_eq!(p.doc.unparsed.no_envelope, 0);
    assert!(events(&p).contains(&&LogEventKind::PipelineWait { ms: 965, frame: 74079 }));
}

#[test]
fn sessionwatch_rows() {
    let p = corpus("sessionwatch.txt");
    let ev = events(&p);
    assert_eq!(ev.len(), 5);
    assert_eq!(*ev[0], LogEventKind::SessionMinute { minute: 1, fps: Some(37.4), gpu_wait_ms: Some(3.0) });
    assert_eq!(*ev[1], LogEventKind::SessionMinute { minute: 2, fps: Some(33.8), gpu_wait_ms: Some(5.0) });
    assert_eq!(*ev[2], LogEventKind::SessionMinute { minute: 3, fps: None, gpu_wait_ms: None });
    assert_eq!(*ev[3], LogEventKind::SceneBreak { index: 1, seconds: 14 });
    assert_eq!(*ev[4], LogEventKind::SceneBreak { index: 2, seconds: 3 });
    // The one line nobody has a grammar for is counted, nothing else.
    assert_eq!(p.doc.unparsed.by_target.len(), 1);
    assert_eq!(p.doc.unparsed.by_target.values().sum::<u64>(), 1);
}

#[test]
fn pipeline_and_manifest_rows() {
    let p = corpus("pipeline.txt");
    let ev = events(&p);
    assert_eq!(ev[0], &LogEventKind::WarmManifest { state: ManifestState::Loaded });
    assert_eq!(ev[1], &LogEventKind::PipelinesReady { made: 89442, created_without_blob: 0, loaded_with_blob: 6753, skipped_with_blob: 82689, manifest_skipped: 82686 });
    assert_eq!(ev[2], &LogEventKind::PipelineWait { ms: 965, frame: 74079 });
    // The wait without `frame=` is not an event: counted, not guessed.
    assert_eq!(p.doc.unparsed.by_target.values().sum::<u64>(), 1);
    let states: Vec<ManifestState> = p.doc.events.iter().filter_map(|e| if let LogEventKind::WarmManifest { state } = e.kind { Some(state) } else { None }).collect();
    assert_eq!(states, [ManifestState::Loaded, ManifestState::Off, ManifestState::NotRead, ManifestState::NoEntries, ManifestState::Unknown]);
    assert!(p.doc.flags.contains(&Flag::ShaderCompile));
    assert!(!p.doc.flags.contains(&Flag::ColdManifest), "the first state is Loaded");
}

#[test]
fn frame_interval_dstorage_device_removed_panic_and_foreign() {
    let p = corpus("misc.txt");
    let ev = events(&p);
    assert!(ev.contains(&&LogEventKind::FrameInterval { requested_ms: 16.667, selected_ms: 16.667 }));
    assert!(ev.contains(&&LogEventKind::DstorageStore { entries: 24596, mb: 3240, cap_gb: 256, bad_records: 2 }));
    assert_eq!(ev.iter().filter(|k| ***k == LogEventKind::DeviceRemoved).count(), 2, "an ERROR text and a WARN with 0x887A0005");
    assert!(ev.contains(&&LogEventKind::Panic));
    assert!(p.doc.flags.contains(&Flag::DeviceRemoved));
    assert_eq!(p.doc.unparsed.foreign_target, 1);
    assert_eq!(p.doc.unparsed.no_envelope, 2);
    assert_eq!(p.doc.unparsed.by_target.len(), 2, "vehicle and an INFO tdr line");
    // The dir value is a path: only in the private facts.
    assert!(p.private.dstorage_dir.as_deref().unwrap().contains("Synthetic"));
    assert!(!serde_json::to_string(&p.doc).unwrap().contains("Synthetic"));
}

#[test]
fn optiscaler_rows() {
    let p = corpus("optiscaler.txt");
    let ev = events(&p);
    assert_eq!(p.doc.variant, Variant::Unknown);
    assert!(p.doc.windows.is_empty());
    assert!(matches!(ev[0], LogEventKind::OptiLoaded { version, commit } if version.as_str() == "0.9.5-final" && commit.as_ref().unwrap().as_str() == "90d9568"));
    let fg: Vec<(OptiFgKey, String)> = p.doc.events.iter().filter_map(|e| if let LogEventKind::OptiFgConfig { key, value } = &e.kind { Some((*key, value.to_string())) } else { None }).collect();
    assert_eq!(fg, [(OptiFgKey::Enabled, "true".into()), (OptiFgKey::FGInput, "upscaler".into()), (OptiFgKey::FGOutput, "xefg".into())]);
    assert!(ev.contains(&&LogEventKind::OptiFrameCountJump));
    assert!(ev.iter().any(|k| matches!(k, LogEventKind::OptiLoaded { version, commit: None } if version.as_str() == "0.7.0")));
    assert_eq!(p.doc.unparsed.opti_upscaler_lines, 1);
}

#[test]
fn victory_fork_variant() {
    let p = corpus("victory.txt");
    let d = &p.doc;
    assert_eq!(d.variant, Variant::ForkVictory);
    assert_eq!(d.windows.len(), 2);
    let w = &d.windows[0];
    assert_eq!((w.n_frames, w.fps, w.ms_per_frame, w.draws, w.busy_pct, w.dropped, w.being_made, w.indirect), (None, 61.5, 16.3, Some(1500), Some(70), Some(4), Some(1), Some(6)));
    assert!(w.iv.is_none() && w.vram.is_none());
    assert!(d.flags.contains(&Flag::NoFrameCount));
    // Time-weighted fps is not computed without frame counts; the median still is.
    assert_eq!(d.segments[0].tw_fps, None);
    assert_eq!(d.segments[0].median_window_fps, Some(61.5), "only the 1500-draw window is in the world");
    assert_eq!(d.unparsed.meter, 0);
}

#[test]
fn fail_closed_table() {
    let origin = l(0, "larp_gpu::frame", "frame interval: requested and selected interval=16.667ms selected=16.667ms");
    let good_fps = fps_line(60.0, 900);
    let cases: Vec<(&str, String)> = vec![
        ("field removed", good_fps.replace("0.2 ms copying back 0.4 MB", "")),
        ("NaN fps", good_fps.replacen("60.0 fps", "NaN fps", 1)),
        ("changed word", good_fps.replace("draws/frame", "draws per frame")),
        ("G-MEM without MB", mem_line(15419, 9000).replace("9000 MB of", "9000 of")),
        ("G-IV with a NaN", iv_line(300).replace("shortest 1.0", "shortest NaN")),
        ("negative number", good_fps.replacen("60.0 fps", "-60.0 fps", 1)),
        ("70 KiB meter line", format!("times between presents over 300 frames: {}", "x".repeat(70 * 1024))),
    ];
    for (what, msg) in cases {
        let p = parse_str(&log(vec![origin.clone(), l(5000, H, &msg)]));
        assert!(p.doc.unparsed.meter >= 1, "{what}");
        assert!(p.doc.flags.contains(&Flag::MeterUnparsed), "{what}");
        assert!(p.doc.windows.is_empty(), "{what}: no number from a failed line");
        assert!(p.doc.events.iter().all(|e| !matches!(e.kind, LogEventKind::BudgetDrop { .. })), "{what}");
    }
    let p = parse_str(&log(vec![origin.clone(), l(5000, H, &format!("times between presents over 300 frames: {}", "x".repeat(70 * 1024)))]));
    assert_eq!(p.doc.unparsed.long_lines, 1);
    // A long line that is not a meter line is only counted as long.
    let p = parse_str(&log(vec![origin, l(5000, "larp_gpu::reflex", &"y".repeat(70 * 1024))]));
    assert_eq!((p.doc.unparsed.long_lines, p.doc.unparsed.meter), (1, 0));
}

#[test]
fn time_weighted_fps_golden() {
    let mut v = Vec::new();
    v.push(l(0, "larp_gpu::frame", "frame interval: requested and selected interval=16.667ms selected=16.667ms"));
    v.extend(win(5000, 100, 20.0, 499, None)); // draws 499: excluded from both figures
    v.extend(win(10_000, 300, 60.0, 900, None));
    v.extend(win(15_000, 250, 50.0, 900, None));
    v.extend(win(18_000, 120, 40.0, 900, None));
    let p = parse_str(&log(v));
    let d = &p.doc;
    let dts: Vec<f64> = d.windows.iter().map(|w| dt_ms(w).unwrap()).collect();
    assert_eq!(dts, [5000.0, 5000.0, 5000.0, 3000.0]);
    let s = summarize(d);
    assert_eq!(s.in_world.windows, 3);
    assert!((s.in_world.tw_fps.unwrap() - 670.0 / 13.0).abs() < 1e-9, "{:?}", s.in_world.tw_fps);
    assert_eq!(s.in_world.median_fps, Some(50.0));
    assert_eq!(d.segments.len(), 1);
    assert!((d.segments[0].tw_fps.unwrap() - 51.538_461_538_461_54).abs() < 1e-9);
    assert_eq!(d.segments[0].median_window_fps, Some(50.0));
    assert_eq!((d.segments[0].windows, d.segments[0].in_world), (4, 3));
    assert!(!d.windows[0].in_world);
}

#[test]
fn segments_break_gap_and_new_session() {
    // 14 s scene break: windows ending 5000..60000; the break line at 40 s.
    let mut v = steady(12, 1000);
    v.push(l(40_000, "larp_gpu::sessionwatch", "session watch: scene break 1 (14 s with under 500 draws a frame: a load, a menu or a cut to black)"));
    let d = parse_str(&log(v)).doc;
    let in_break: Vec<u32> = d.windows.iter().filter(|w| w.in_break).map(|w| w.seq).collect();
    assert_eq!(in_break, [6, 7, 8], "starts 30000, 35000 and 40000 lie in [26000, 40000]");
    assert_eq!(d.segments.len(), 2);
    assert_eq!((d.segments[0].start, d.segments[1].start), (SegStart::FileStart, SegStart::SceneBreak));
    assert_eq!((d.segments[1].first_seq, d.segments[0].last_seq), (6, 5));
    assert_eq!(d.windows[7].segment, 1);

    // A 40 s gap starts a new segment.
    let mut v = steady(6, 1000);
    v.extend(win(70_000, 300, 60.0, 1000, None));
    v.extend(win(75_000, 300, 60.0, 1000, None));
    let d = parse_str(&log(v)).doc;
    assert_eq!(d.segments.len(), 2);
    assert_eq!((d.segments[1].start, d.segments[1].first_seq, d.segments[1].windows), (SegStart::Gap, 6, 2));

    // A second warm-manifest line starts a new session segment.
    let mut v = vec![l(0, "larp_gpu::pipeline::manifest", "pipeline warm manifest: loaded, x")];
    v.extend(steady(4, 1000));
    v.push(l(21_000, "larp_gpu::pipeline::manifest", "pipeline warm manifest: loaded, x"));
    v.extend((5..=8).flat_map(|i| win(i * 5000 + 2000, 300, 60.0, 1000, None)));
    let d = parse_str(&log(v)).doc;
    assert_eq!(d.segments.len(), 2);
    assert_eq!((d.segments[1].start, d.segments[1].first_seq), (SegStart::NewSession, 4));

    // And a second dstorage line too.
    let ds = "dstorage store: read dir=D:\\x entries=1 mb=2 cap_gb=3 bad_records=0";
    let mut v = vec![l(0, "larp_hle::modules::dstorage::store", ds)];
    v.extend(steady(3, 1000));
    v.push(l(16_000, "larp_hle::modules::dstorage::store", ds));
    v.extend(win(20_000, 300, 60.0, 1000, None));
    let d = parse_str(&log(v)).doc;
    assert_eq!(d.segments.len(), 2);
    assert_eq!(d.segments[1].start, SegStart::NewSession);
}

fn budget_log(budgets: &[u32]) -> Parsed {
    let v: Vec<String> = budgets.iter().enumerate().flat_map(|(i, b)| win((i as i64 + 1) * 5000, 300, 60.0, 1000, Some(*b))).collect();
    parse_str(&log(v))
}

fn drops(p: &Parsed) -> Vec<(u32, u32)> {
    p.doc.events.iter().filter_map(|e| if let LogEventKind::BudgetDrop { from_mb, to_mb } = e.kind { Some((from_mb, to_mb)) } else { None }).collect()
}

#[test]
fn budget_drops_fire_on_decreases_only() {
    let p = budget_log(&[15419, 15419, 14110, 13751, 14112]);
    assert_eq!(drops(&p), [(15419, 14110), (14110, 13751)]);
    assert_eq!(p.doc.segments[0].min_budget_mb, Some(13751));
    assert!(p.doc.flags.contains(&Flag::VramBudgetDropped));
    let p = budget_log(&[14110, 14111]);
    assert!(drops(&p).is_empty());
    assert!(!p.doc.flags.contains(&Flag::VramBudgetDropped));
    // A decrease smaller than 64 MB below the running maximum is noise.
    assert!(drops(&budget_log(&[15419, 15380, 15419])).is_empty());
    // Near budget.
    let mut v = win(5000, 300, 60.0, 1000, None);
    v.push(l(5000, H, &mem_line(1000, 960)));
    assert!(parse_str(&log(v)).doc.flags.contains(&Flag::VramNearBudget));
}

#[test]
fn pipeline_wait_manifest_and_cap_flags() {
    let wait = l(1000, "larp_gpu::pipeline::make", "pipeline: a draw or dispatch waited for its pipeline in play ms=965 shaders=[x] frame=74079");
    let p = parse_str(&log(vec![wait]));
    assert_eq!(p.doc.events[0].kind, LogEventKind::PipelineWait { ms: 965, frame: 74079 });
    assert!(p.doc.flags.contains(&Flag::ShaderCompile));
    let quick = l(1000, "larp_gpu::pipeline::make", "pipeline: a draw or dispatch waited for its pipeline in play ms=99 frame=1");
    assert!(!parse_str(&log(vec![quick])).doc.flags.contains(&Flag::ShaderCompile));

    let cold = parse_str(&log(vec![l(0, "larp_gpu::pipeline::manifest", "pipeline warm manifest: not read")]));
    assert!(cold.doc.flags.contains(&Flag::ColdManifest));
    let ready = "pipelines: every queued one is made, the title gets its input made=10 loaded_with_blob=0 skipped_with_blob=0 created_without_blob=7 manifest_skipped=0";
    let no_manifest = parse_str(&log(vec![l(0, "larp_gpu::pipeline::make", ready)]));
    assert!(no_manifest.doc.flags.contains(&Flag::ColdManifest));
    let warm = parse_str(&log(vec![l(0, "larp_gpu::pipeline::make", &ready.replace("created_without_blob=7", "created_without_blob=0"))]));
    assert!(!warm.doc.flags.contains(&Flag::ColdManifest));

    // CAPPED: 60% of the in-world time at the selected 16.667 ms interval.
    let mut v = vec![l(0, "larp_gpu::frame", "frame interval: requested and selected interval=16.667ms selected=16.667ms")];
    for i in 1..=3 {
        v.extend(win(i * 5000, 300, 60.0, 1000, None));
    }
    for i in 4..=5 {
        v.extend(win(i * 5000, 150, 30.0, 1000, None));
    }
    let d = parse_str(&log(v)).doc;
    assert!((d.segments[0].capped_time_share.unwrap() - 0.6).abs() < 1e-9, "{:?}", d.segments[0].capped_time_share);
    assert!(d.flags.contains(&Flag::Capped));
}

#[test]
fn json_round_trip_and_private_wrapper_is_rejected() {
    let p = corpus("canonical_window.txt");
    let j = serde_json::to_string(&p.doc).unwrap();
    assert_eq!(serde_json::from_str::<WindowsDoc>(&j).unwrap(), p.doc);
    let wrapped = serde_json::to_string(&mbench_logs::cli::PrivateWindowsOut { doc: &p.doc, private: &p.private }).unwrap();
    assert!(serde_json::from_str::<WindowsDoc>(&wrapped).is_err(), "S2-11: S3 must reject --include-private output");
}

#[test]
fn utf16_and_garbage_do_not_panic() {
    let mut u16log: Vec<u8> = vec![0xFF, 0xFE];
    for c in log(steady(2, 1000)).encode_utf16() {
        u16log.extend_from_slice(&c.to_le_bytes());
    }
    let p = parse_reader(&u16log[..]);
    assert!(p.doc.windows.is_empty(), "UTF-16 is not guessed");
    assert!(p.doc.unparsed.undecodable_lines >= 1);
    let junk: Vec<u8> = (0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let _ = parse_reader(&junk[..]);
    let big = vec![b'x'; 10 * 1024 * 1024];
    let p = parse_reader(&big[..]);
    assert_eq!(p.doc.unparsed.long_lines, 1);
}
