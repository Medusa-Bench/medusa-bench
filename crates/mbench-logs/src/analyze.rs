// SPDX-License-Identifier: GPL-3.0-or-later
//! Segments, in-world marking, time-weighted fps, budget drops and flags, from
//! the windows and events the parser collected. Pure computation.

use mbench_core::{Flag, LogEvent, LogEventKind, ManifestState, MeterWindow, SegStart, Segment, UnparsedCounts, Variant, IN_WORLD_DRAWS};
use std::collections::BTreeSet;

/// BudgetDrop threshold (section 6.6: +-64 MB).
pub const BUDGET_STEP_MB: u32 = 64;
/// A gap longer than this always starts a new segment.
pub const GAP_MS: f64 = 30_000.0;
/// `CAPPED`: share of in-world time at the selected interval, and its tolerance.
pub const CAP_SHARE: f64 = 0.5;
pub const CAP_TOL: f64 = 0.03;

/// A reported scene break (sessionwatch).
#[derive(Debug, Clone, Copy)]
pub struct Break {
    /// Timestamp of the sessionwatch line.
    pub t_line_ms: i64,
    /// Seconds under 500 draws.
    pub seconds: u32,
    /// Seconds of the world already seen after the break when the line was
    /// printed (0 when the line does not say). The break ended that long before the line.
    pub since_s: u32,
}

impl Break {
    /// `[start, end]` of the break in log ms.
    pub fn span_ms(&self) -> (f64, f64) {
        let end = self.t_line_ms as f64 - f64::from(self.since_s) * 1000.0;
        (end - f64::from(self.seconds) * 1000.0, end)
    }
}

pub struct Extras<'a> {
    pub breaks: &'a [Break],
    /// Window counts at which a second dstorage / manifest line was seen.
    pub session_marks: &'a [usize],
    /// The selected frame interval: G-FI, else 1000 / LARP_FRAME_RATE.
    pub selected_interval_ms: Option<f64>,
}

/// The log's meter variant: the first of the runtime profile's `meter` ids
/// (in its order) whose registry layout produced a window; else `Unknown`.
pub fn variant(canonical: u32, victory: u32) -> Variant {
    let ids: Vec<String> = mbench_runtime::larp().meter.iter().map(|g| g.as_str().to_string()).collect();
    variant_with(canonical, victory, &ids)
}

/// The log's meter variant against an explicit ordered grammar-id list.
pub fn variant_with(canonical: u32, victory: u32, ids: &[String]) -> Variant {
    let seen = |v: Variant| match v {
        Variant::LarpCanonical => canonical,
        Variant::ForkVictory => victory,
        Variant::Unknown => 0,
    };
    ids.iter().filter_map(|id| crate::grammar::GRAMMAR_SET.get(id.as_str())).map(|l| l.variant).find(|v| seen(*v) > 0).unwrap_or(Variant::Unknown)
}

/// Window length in ms: `n * 1000 / fps` (the printed ms/frame is rounded).
pub fn dt_ms(w: &MeterWindow) -> Option<f64> {
    w.n_frames.map(|n| f64::from(n) * 1000.0 / w.fps)
}

fn start_ms(w: &MeterWindow) -> f64 {
    w.t_end_ms as f64 - dt_ms(w).unwrap_or(0.0)
}

/// Median; even counts average the two middle values.
pub fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    Some(if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 })
}

/// Time-weighted fps: `sum(n) / sum(n / fps)` over windows with a frame count.
pub fn tw_fps<'a>(ws: impl Iterator<Item = &'a MeterWindow>) -> Option<f64> {
    let (mut n, mut secs) = (0.0f64, 0.0f64);
    for w in ws {
        if let Some(c) = w.n_frames {
            n += f64::from(c);
            secs += f64::from(c) / w.fps;
        }
    }
    (secs > 0.0).then(|| n / secs)
}

fn precedence(s: SegStart) -> u8 {
    match s {
        SegStart::FileStart => 4,
        SegStart::NewSession => 3,
        SegStart::SceneBreak => 2,
        SegStart::Gap => 1,
    }
}

/// For each break (in its order): the first window, in window order, whose
/// start is at or after the break's start; `None` when there is none.
///
/// Same result as `ws.iter().position(|w| start_ms(w) >= from)` per break, in
/// O((windows + breaks) log windows): the first index whose start reaches
/// `from` is the first index whose running maximum of starts reaches it, and
/// the running maximum is ordered, so it is binary searched. A NaN start never
/// reaches `from` and never raises the running maximum (`f64::max` skips NaN),
/// so the running maximum holds no NaN and `m < from` is exactly `!(m >= from)`.
fn scene_break_starts(ws: &[MeterWindow], breaks: &[Break]) -> Vec<Option<usize>> {
    let mut run = f64::NEG_INFINITY;
    let run_max: Vec<f64> = ws.iter().map(|w| {
        run = run.max(start_ms(w));
        run
    }).collect();
    breaks.iter().map(|b| {
        let from = b.span_ms().0;
        let i = run_max.partition_point(|m| *m < from);
        (i < run_max.len()).then_some(i)
    }).collect()
}

/// The reported breaks' `[from, to]` spans sorted by `from`, with the running
/// maximum of `to`: a point lies in some span exactly when the spans that start
/// at or before it reach it, i.e. when that prefix's maximum `to` is at or after it.
struct BreakSpans {
    from: Vec<f64>,
    to_max: Vec<f64>,
}

impl BreakSpans {
    fn new(breaks: &[Break]) -> Self {
        let mut spans: Vec<(f64, f64)> = breaks.iter().map(Break::span_ms).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut run = f64::NEG_INFINITY;
        let to_max = spans.iter().map(|s| {
            run = run.max(s.1);
            run
        }).collect();
        BreakSpans { from: spans.into_iter().map(|s| s.0).collect(), to_max }
    }

    /// Same result as `breaks.iter().any(|b| from <= s && s <= to)`.
    fn contains(&self, s: f64) -> bool {
        let k = self.from.partition_point(|f| *f <= s);
        k > 0 && self.to_max[k - 1] >= s
    }
}

/// Mark `in_world` / `in_break`, assign segments, and derive the segment table,
/// the budget-drop events and the flags.
pub fn analyze(ws: &mut [MeterWindow], events: &[LogEvent], unparsed: &UnparsedCounts, ex: &Extras) -> (Vec<Segment>, Vec<LogEvent>, Vec<Flag>) {
    let mut flags: BTreeSet<Flag> = BTreeSet::new();
    if unparsed.meter > 0 {
        flags.insert(Flag::MeterUnparsed);
    }
    // Boundaries: window index -> why a segment starts there.
    let mut bounds: Vec<(usize, SegStart)> = Vec::new();
    if !ws.is_empty() {
        bounds.push((0, SegStart::FileStart));
        let mut gaps: Vec<f64> = ws.windows(2).map(|p| (p[1].t_end_ms - p[0].t_end_ms) as f64).collect();
        let med = median(&mut gaps).unwrap_or(0.0);
        for (i, p) in ws.windows(2).enumerate() {
            let gap = (p[1].t_end_ms - p[0].t_end_ms) as f64;
            if gap > GAP_MS || (med > 0.0 && gap > 3.0 * med) {
                bounds.push((i + 1, SegStart::Gap));
            }
        }
        for i in scene_break_starts(ws, ex.breaks).into_iter().flatten() {
            bounds.push((i, SegStart::SceneBreak));
        }
        for &m in ex.session_marks {
            if m < ws.len() {
                bounds.push((m, SegStart::NewSession));
            }
        }
    }
    bounds.sort_by_key(|&(i, s)| (i, std::cmp::Reverse(precedence(s))));
    bounds.dedup_by_key(|b| b.0);
    // in_break: windows whose start lies inside a reported break.
    let in_break = BreakSpans::new(ex.breaks);
    for w in ws.iter_mut() {
        w.in_break = in_break.contains(start_ms(w));
        // Threshold only: the sessionwatch break span is approximate (the line is
        // timed to the second and windows are about 5 s), so `in_break` is a
        // separate marker and is not folded into `in_world`.
        w.in_world = w.draws.is_some_and(|d| d >= IN_WORLD_DRAWS);
    }
    // Segments.
    let mut segments: Vec<Segment> = Vec::new();
    for (k, &(from, start)) in bounds.iter().enumerate() {
        let to = bounds.get(k + 1).map_or(ws.len(), |b| b.0);
        let id = k as u32;
        for w in &mut ws[from..to] {
            w.segment = id;
        }
        let seg = &ws[from..to];
        let in_world: Vec<&MeterWindow> = seg.iter().filter(|w| w.in_world).collect();
        let counted: Vec<&MeterWindow> = seg.iter().filter(|w| w.n_frames.is_some()).collect();
        let frames = (!counted.is_empty()).then(|| counted.iter().map(|w| u64::from(w.n_frames.unwrap_or(0))).sum());
        let seconds = if counted.is_empty() {
            (seg[seg.len() - 1].t_end_ms - seg[0].t_end_ms) as f64 / 1000.0
        } else {
            counted.iter().filter_map(|w| dt_ms(w)).fold(0.0, |a, b| a + b) / 1000.0
        };
        let mut fps: Vec<f64> = in_world.iter().map(|w| w.fps).collect();
        let capped = ex.selected_interval_ms.and_then(|sel| {
            let timed: Vec<(f64, f64)> = in_world.iter().filter_map(|w| dt_ms(w).map(|d| (d, w.ms_per_frame))).collect();
            let total: f64 = timed.iter().map(|t| t.0).sum();
            (total > 0.0).then(|| timed.iter().filter(|t| (t.1 - sel).abs() <= CAP_TOL * sel).map(|t| t.0).fold(0.0, |a, b| a + b) / total)
        });
        if capped.is_some_and(|s| s > CAP_SHARE) {
            flags.insert(Flag::Capped);
        }
        segments.push(Segment {
            id,
            first_seq: seg[0].seq,
            last_seq: seg[seg.len() - 1].seq,
            start,
            windows: seg.len() as u32,
            in_world: in_world.len() as u32,
            frames,
            seconds,
            tw_fps: tw_fps(in_world.iter().copied()),
            median_window_fps: median(&mut fps),
            min_budget_mb: seg.iter().filter_map(|w| w.vram.map(|v| v.local_budget_mb)).min(),
            capped_time_share: capped,
        });
    }
    if ws.iter().any(|w| w.n_frames.is_none()) {
        flags.insert(Flag::NoFrameCount);
    }
    // Budget drops (decreases only) and the VRAM flags.
    let mut derived = Vec::new();
    let (mut prev, mut run_max, mut cur_seg) = (None::<u32>, 0u32, u32::MAX);
    for w in ws.iter() {
        let Some(v) = w.vram else { continue };
        let b = v.local_budget_mb;
        if w.segment != cur_seg {
            cur_seg = w.segment;
            run_max = b;
        }
        if let Some(p) = prev {
            // `run_max >= p > b` here, so the subtraction cannot underflow; the
            // old `b + BUDGET_STEP_MB` overflowed near u32::MAX (S3 carry-over 1).
            if b < p && run_max.saturating_sub(b) >= BUDGET_STEP_MB {
                derived.push(LogEvent { kind: LogEventKind::BudgetDrop { from_mb: p, to_mb: b }, after_seq: Some(w.seq), t_ms: w.t_end_ms });
            }
        }
        run_max = run_max.max(b);
        prev = Some(b);
        if v.local_budget_mb > 0 && f64::from(v.local_used_mb) >= 0.95 * f64::from(v.local_budget_mb) {
            flags.insert(Flag::VramNearBudget);
        }
    }
    let budgets: Vec<u32> = ws.iter().filter_map(|w| w.vram.map(|v| v.local_budget_mb)).collect();
    let dropped = |start: u32, min: u32| start > 0 && f64::from(start - min.min(start)) >= 0.05 * f64::from(start);
    if let (Some(&s), Some(&m)) = (budgets.first(), budgets.iter().min()) {
        if dropped(s, m) {
            flags.insert(Flag::VramBudgetDropped);
        }
    }
    for seg in &segments {
        let mut it = ws.iter().filter(|w| w.segment == seg.id).filter_map(|w| w.vram.map(|v| v.local_budget_mb));
        if let (Some(s), Some(m)) = (it.next(), seg.min_budget_mb) {
            if dropped(s, m) {
                flags.insert(Flag::VramBudgetDropped);
            }
        }
    }
    // Event-driven flags.
    let mut first_manifest = None;
    let mut cold_ready = false;
    for e in events {
        match &e.kind {
            LogEventKind::PipelineWait { ms, .. } if *ms >= 100 => {
                flags.insert(Flag::ShaderCompile);
            }
            LogEventKind::DeviceRemoved => {
                flags.insert(Flag::DeviceRemoved);
            }
            LogEventKind::WarmManifest { state } => {
                first_manifest.get_or_insert(*state);
            }
            LogEventKind::PipelinesReady { created_without_blob, .. } if *created_without_blob > 0 => cold_ready = true,
            _ => {}
        }
    }
    match first_manifest {
        Some(s) if s != ManifestState::Loaded => {
            flags.insert(Flag::ColdManifest);
        }
        None if cold_ready => {
            flags.insert(Flag::ColdManifest);
        }
        _ => {}
    }
    (segments, derived, flags.into_iter().collect())
}

/// Figures over a set of windows.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    pub windows: usize,
    pub frames: Option<u64>,
    pub seconds: f64,
    pub tw_fps: Option<f64>,
    pub median_fps: Option<f64>,
}

fn figures<'a>(ws: impl Iterator<Item = &'a MeterWindow> + Clone) -> Figures {
    let counted: Vec<&MeterWindow> = ws.clone().filter(|w| w.n_frames.is_some()).collect();
    let mut fps: Vec<f64> = ws.clone().map(|w| w.fps).collect();
    Figures {
        windows: ws.count(),
        frames: (!counted.is_empty()).then(|| counted.iter().map(|w| u64::from(w.n_frames.unwrap_or(0))).sum()),
        seconds: counted.iter().filter_map(|w| dt_ms(w)).fold(0.0, |a, b| a + b) / 1000.0,
        tw_fps: tw_fps(counted.iter().copied()),
        median_fps: median(&mut fps),
    }
}

/// Whole-log figures (not part of `mbench-windows/1`; printed by the human view).
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub all: Figures,
    pub in_world: Figures,
    pub span_seconds: f64,
    pub first_budget_mb: Option<u32>,
    pub min_budget_mb: Option<u32>,
    pub budget_drops: usize,
    pub windows_being_made: usize,
    pub longest_wait_ms: Option<u32>,
}

pub fn summarize(doc: &mbench_core::WindowsDoc) -> Summary {
    let ws = &doc.windows;
    let budgets: Vec<u32> = ws.iter().filter_map(|w| w.vram.map(|v| v.local_budget_mb)).collect();
    Summary {
        all: figures(ws.iter()),
        in_world: figures(ws.iter().filter(|w| w.in_world)),
        span_seconds: match (ws.first(), ws.last()) {
            (Some(a), Some(b)) => (b.t_end_ms - a.t_end_ms) as f64 / 1000.0,
            _ => 0.0,
        },
        first_budget_mb: budgets.first().copied(),
        min_budget_mb: budgets.iter().copied().min(),
        budget_drops: doc.events.iter().filter(|e| matches!(e.kind, LogEventKind::BudgetDrop { .. })).count(),
        windows_being_made: ws.iter().filter(|w| w.being_made.is_some_and(|b| b > 0)).count(),
        longest_wait_ms: doc.events.iter().filter_map(|e| if let LogEventKind::PipelineWait { ms, .. } = e.kind { Some(ms) } else { None }).max(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pre-fix logic (windows x breaks), kept as the reference.
    fn starts_reference(ws: &[MeterWindow], breaks: &[Break]) -> Vec<Option<usize>> {
        breaks.iter().map(|b| ws.iter().position(|w| start_ms(w) >= b.span_ms().0)).collect()
    }

    fn in_break_reference(ws: &[MeterWindow], breaks: &[Break]) -> Vec<bool> {
        ws.iter()
            .map(|w| {
                let s = start_ms(w);
                breaks.iter().any(|b| {
                    let (from, to) = b.span_ms();
                    s >= from && s <= to
                })
            })
            .collect()
    }

    fn in_break_fast(ws: &[MeterWindow], breaks: &[Break]) -> Vec<bool> {
        let spans = BreakSpans::new(breaks);
        ws.iter().map(|w| spans.contains(start_ms(w))).collect()
    }

    fn assert_same(ws: &[MeterWindow], breaks: &[Break], what: &str) {
        assert_eq!(scene_break_starts(ws, breaks), starts_reference(ws, breaks), "starts: {what}");
        assert_eq!(in_break_fast(ws, breaks), in_break_reference(ws, breaks), "in_break: {what}");
    }

    fn window(seq: u32, t_end_ms: i64, n_frames: Option<u32>, fps: f64) -> MeterWindow {
        MeterWindow {
            seq,
            t_end_ms,
            n_frames,
            fps,
            ms_per_frame: 1000.0 / fps,
            draws: Some(2000),
            busy_pct: None,
            dropped: None,
            being_made: None,
            indirect: None,
            iv: None,
            vram: None,
            segment: 0,
            in_world: false,
            in_break: false,
        }
    }

    /// Small deterministic generator (no extra dependency).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    fn generated(rng: &mut Lcg, nw: usize, nb: usize) -> (Vec<MeterWindow>, Vec<Break>) {
        let mut t = rng.below(20_000) as i64;
        let ws = (0..nw)
            .map(|i| {
                t += rng.below(12_000) as i64;
                // Varied lengths make window starts non-monotone; some carry no count,
                // some odd fps values (zero, negative, NaN) cover the edge comparisons.
                let fps = match rng.below(20) {
                    0 => 0.0,
                    1 => -30.0,
                    2 => f64::NAN,
                    _ => 5.0 + rng.below(200) as f64,
                };
                let n = (rng.below(5) != 0).then(|| rng.below(1500) as u32);
                window(i as u32, t, n, fps)
            })
            .collect();
        let span = t + 40_000;
        let breaks = (0..nb).map(|_| Break { t_line_ms: rng.below(span as u64) as i64, seconds: rng.below(60) as u32, since_s: rng.below(30) as u32 }).collect();
        (ws, breaks)
    }

    #[test]
    fn corpus_fixtures_match_the_old_logic() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("corpus");
        let mut checked = 0;
        for e in std::fs::read_dir(&dir).expect("corpus dir") {
            let p = e.expect("entry").path();
            let (ws, breaks) = crate::parse::windows_and_breaks(std::fs::File::open(&p).expect("open"));
            assert_same(&ws, &breaks, &p.display().to_string());
            checked += 1;
        }
        assert!(checked >= 8, "corpus files read: {checked}");
        // The sessionwatch fixture alone carries breaks; pair its breaks with every
        // fixture's windows too, so the comparison sees real windows against real breaks.
        let (_, sw_breaks) = crate::parse::windows_and_breaks(std::fs::File::open(dir.join("sessionwatch.txt")).expect("open"));
        assert!(!sw_breaks.is_empty());
        for e in std::fs::read_dir(&dir).expect("corpus dir") {
            let p = e.expect("entry").path();
            let (ws, _) = crate::parse::windows_and_breaks(std::fs::File::open(&p).expect("open"));
            assert_same(&ws, &sw_breaks, &p.display().to_string());
        }
    }

    #[test]
    fn generated_windows_and_breaks_match_the_old_logic() {
        let mut rng = Lcg(0x5eed_0001);
        for round in 0..400 {
            let nw = rng.below(60) as usize;
            let nb = rng.below(40) as usize;
            let (ws, breaks) = generated(&mut rng, nw, nb);
            assert_same(&ws, &breaks, &format!("round {round}"));
        }
        assert_same(&[], &[], "empty");
        let (ws, breaks) = generated(&mut rng, 0, 10);
        assert_same(&ws, &breaks, "no windows");
    }

    #[test]
    fn full_analyze_matches_reference_marks_on_generated_logs() {
        let mut rng = Lcg(0x5eed_0002);
        for _ in 0..50 {
            let (mut ws, breaks) = generated(&mut rng, 80, 30);
            let want_in_break = in_break_reference(&ws, &breaks);
            let ex = Extras { breaks: &breaks, session_marks: &[], selected_interval_ms: None };
            let (segs, _, _) = analyze(&mut ws, &[], &UnparsedCounts::default(), &ex);
            assert_eq!(ws.iter().map(|w| w.in_break).collect::<Vec<_>>(), want_in_break);
            // Every reference break start is a segment start (unless a stronger reason took it).
            let starts: BTreeSet<u32> = segs.iter().map(|s| s.first_seq).collect();
            for i in starts_reference(&ws, &breaks).into_iter().flatten() {
                assert!(starts.contains(&ws[i].seq));
            }
        }
    }

    #[test]
    fn many_breaks_and_windows_finish_quickly() {
        let mut rng = Lcg(0x5eed_0003);
        let (mut ws, breaks) = generated(&mut rng, 5_000, 200_000);
        let ex = Extras { breaks: &breaks, session_marks: &[], selected_interval_ms: None };
        let t0 = std::time::Instant::now();
        let _ = analyze(&mut ws, &[], &UnparsedCounts::default(), &ex);
        let took = t0.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "analyze took {took:?}");
    }
}
