// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-8 MO-2 (SECMO-13/15): the QPC window cut over the real ingest of the
//! synthetic fixtures. `xefg2x.csv` / `fgoff.csv`: QPC at 6 MHz, first row at
//! 100000 ms, rows every 16.67 ms, 12 s long (XeFG: Application every 33.33 ms).

use mbench_core::pm::{PmCapture, PmProvenance, PmSeries, PmTimeUnit};
use mbench_core::pmwin::{self, WindowSpec};
use mbench_presentmon::{ingest_reader, IngestReq, QpcFreq};
use std::path::Path;

fn ingest(name: &str, hz: u64) -> PmCapture {
    let b = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("pm").join(name)).unwrap();
    ingest_reader(&b[..], &IngestReq { provenance: PmProvenance::External, pinned_header: None, pid: None, qpc: QpcFreq { hz, assumed: false }, launch_id: None }).unwrap()
}

fn w(s: u32, q0: u64, ms: u64) -> WindowSpec {
    WindowSpec { scene: s, qpc0_ms: Some(q0), qpc_ms: ms }
}

#[test]
fn the_ingest_keeps_the_absolute_qpc_origin() {
    let c = ingest("xefg2x.csv", 6_000_000);
    assert_eq!(c.summary.time_unit, PmTimeUnit::Qpc);
    assert_eq!(c.private.series.qpc0_ms, Some(100_000.0));
    // A different frequency moves the origin: the QPC ticks are the same.
    assert_eq!(ingest("xefg2x.csv", 10_000_000).private.series.qpc0_ms, Some(60_000.0));
    // The shareable summary never carries it.
    let j = serde_json::to_string(&c.summary).unwrap();
    assert!(!j.contains("qpc0") && !j.contains("100000.0"), "{j}");
    // An older capture.json (no qpc0_ms) still reads; none serialises as no key.
    let mut s: PmSeries = c.private.series.clone();
    s.qpc0_ms = None;
    let js = serde_json::to_string(&s).unwrap();
    assert!(!js.contains("qpc0_ms"));
    assert_eq!(serde_json::from_str::<PmSeries>(&js).unwrap().qpc0_ms, None);
}

/// XeFG 2x: rendered 30 fps (Application rows), displayed 60 fps; both bases.
#[test]
fn xefg2x_gives_both_bases_with_exact_counts() {
    let s = ingest("xefg2x.csv", 6_000_000).private.series;
    // Window [102000, 110000] is cut as [103000, 109000]: 6 s.
    let r = pmwin::cut(&s, &[w(0, 102_000, 8_000)]).unwrap();
    let x = &r.windows[0];
    assert_eq!(x.status, pmwin::OK);
    let (a, d) = (x.rendered.as_ref().unwrap(), x.displayed.as_ref().unwrap());
    // Application rows sit at 100016.667 + 33.333 k ms: k = 90..=269 in the cut.
    assert_eq!((a.frames, a.intervals), (180, 179));
    assert!((a.avg_fps - 30.0).abs() < 1e-6 && (d.avg_fps - 60.0).abs() < 1e-6, "{a:?} {d:?}");
    assert_eq!((a.hitch_50, a.hitch_100, d.hitch_50), (0, 0, 0));
    assert!((a.p99_ms - 33.333333333).abs() < 1e-6 && (a.low1_fps - 30.0).abs() < 1e-6);
}

#[test]
fn fgoff_every_row_is_both_bases() {
    let s = ingest("fgoff.csv", 6_000_000).private.series;
    let r = pmwin::cut(&s, &[w(0, 102_000, 8_000)]).unwrap();
    let (a, d) = (r.windows[0].rendered.as_ref().unwrap(), r.windows[0].displayed.as_ref().unwrap());
    // Every row is an Application row (frame generation off): both bases hold the same 361 rows;
    // the fixture's MsBetweenAppStart (33.3 ms) and MsBetweenDisplayChange (16.7 ms) differ, and
    // each basis reports its own column.
    assert_eq!((a.frames, d.frames), (361, 361));
    assert!((a.avg_fps - 30.0).abs() < 1e-6 && (d.avg_fps - 60.0).abs() < 1e-6, "{a:?} {d:?}");
}

/// A 2 % meter disagreement is flagged, 0.5 % is not; a QPC offset moves the cut.
#[test]
fn two_percent_is_flagged_and_a_qpc_offset_moves_the_window() {
    let s = ingest("xefg2x.csv", 6_000_000).private.series;
    let mut r = pmwin::cut(&s, &[w(0, 102_000, 8_000), w(1, 103_000, 8_000)]).unwrap();
    assert_eq!(r.windows[1].status, pmwin::OK);
    r.apply_meter(&[(0, 30.6), (1, 30.15)]);
    assert!(r.windows[0].meter_disagree && !r.windows[1].meter_disagree);
    // The same window 1 s later holds a different number of rows only at the edges: still ~180.
    assert!(r.windows[1].rendered.as_ref().unwrap().frames.abs_diff(180) <= 1);
}

/// The capture ending mid-window (and one starting after it) is uncovered, no partial stats.
#[test]
fn capture_ending_mid_window_is_uncovered() {
    let s = ingest("xefg2x.csv", 6_000_000).private.series;
    // The capture spans 100000..112000 ms.
    let r = pmwin::cut(&s, &[w(0, 106_000, 8_000), w(1, 98_000, 8_000), w(2, 101_000, 8_000)]).unwrap();
    assert_eq!(r.windows[0].status, pmwin::UNCOVERED);
    assert_eq!(r.windows[1].status, pmwin::UNCOVERED);
    assert_eq!(r.windows[2].status, pmwin::OK);
    assert!(r.windows[..2].iter().all(|x| x.rendered.is_none() && x.displayed.is_none()));
}
