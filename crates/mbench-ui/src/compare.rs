// SPDX-License-Identifier: GPL-3.0-or-later
//! Run against run: deltas, the "within noise" call and which fingerprint
//! fields changed. Pure logic over two [`Report`]s.

use crate::report::{Fingerprint, GpuSource, Report};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Delta {
    pub abs: f64,
    /// Percent of the older value; `None` when that is not positive.
    pub pct: Option<f64>,
}

pub fn delta(new: f64, old: f64) -> Option<Delta> {
    (new.is_finite() && old.is_finite()).then(|| Delta { abs: new - old, pct: (old > 0.0).then(|| 100.0 * (new - old) / old) })
}

/// Smaller than the runs' own spread (the larger CV of the two, in percent)?
/// `None` when neither run has a spread to judge by.
pub fn within_noise(d: &Delta, cv_new: Option<f64>, cv_old: Option<f64>) -> Option<bool> {
    let spread = match (cv_new, cv_old) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    d.pct.map(|p| p.abs() < spread)
}

/// "+3.2 fps (+4.1 %)", "-1.0 fps (-1.6 %)", "+0.0 fps".
pub fn delta_text(d: &Delta) -> String {
    match d.pct {
        Some(p) => format!("{:+.1} fps ({:+.1} %)", d.abs, p),
        None => format!("{:+.1} fps", d.abs),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneDelta {
    pub scene: u32,
    pub name: String,
    pub old: f64,
    pub new: f64,
    pub delta: Delta,
    pub within_noise: Option<bool>,
    /// 1 % low fps in each run, when recorded.
    pub low1_old: Option<f64>,
    pub low1_new: Option<f64>,
    pub low1_delta: Option<Delta>,
    /// p99 frame time in ms in each run, when recorded.
    pub p99_old: Option<f64>,
    pub p99_new: Option<f64>,
    pub p99_delta: Option<Delta>,
    /// Stutters per minute (frames over 50 ms) in each run, when recorded.
    pub stutter_old: Option<f64>,
    pub stutter_new: Option<f64>,
    pub stutter_delta: Option<Delta>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub overall: Option<Delta>,
    pub overall_within_noise: Option<bool>,
    /// The runs' own spread (the larger CV, percent) the call was made against.
    pub overall_spread: Option<f64>,
    pub scenes: Vec<SceneDelta>,
    pub changed: Vec<&'static str>,
    /// Performance-relevant setup lines recorded in both runs with different values
    /// (non-performance lines such as Focus keeper, Shader warm-up, Progress overlay
    /// and Present mode are ignored).
    pub changed_setup: Vec<String>,
    /// Plain-word reasons these two runs must not be compared directly; empty when
    /// they share a comparable baseline.
    pub incomparable: Vec<String>,
    /// Rendered fps delta (PresentMon base frames) when both runs have it.
    pub overall_rendered: Option<Delta>,
    /// Optional score, 1 % low and p99 deltas across the two runs.
    pub score_delta: Option<Delta>,
    pub low1_delta: Option<Delta>,
    pub p99_delta: Option<Delta>,
    /// Plain-word caveats that do not block the comparison (for example, when
    /// the run artifacts did not record the graphics card or driver).
    pub notes: Vec<String>,
}

/// Largest per-scene spread of a run, as the run-level noise figure.
fn run_cv(r: &Report) -> Option<f64> {
    r.scenes.iter().filter_map(|s| s.cv_pct).fold(None, |m, c| Some(m.map_or(c, |m: f64| m.max(c))))
}

/// Fields recorded in both runs and different. A field missing on either side
/// is not reported (it cannot be told).
pub fn changed_fields(new: &Fingerprint, old: &Fingerprint) -> Vec<&'static str> {
    let mut v = Vec::new();
    let mut chk = |name: &'static str, a: &Option<String>, b: &Option<String>| {
        if matches!((a, b), (Some(x), Some(y)) if x != y) {
            v.push(name);
        }
    };
    chk("pack", &new.pack, &old.pack);
    chk("game build", &new.game_build, &old.game_build);
    chk("driver", &new.driver, &old.driver);
    chk("frame generation", &new.frame_gen, &old.frame_gen);
    v
}

/// Every setup label present in both runs with a different value (including
/// non-performance lines such as Focus keeper and Present mode).
pub fn all_setup_diff(new: &Report, old: &Report) -> Vec<String> {
    new.setup.iter().filter(|(k, v)| old.setup.iter().any(|(k2, v2)| k2 == k && v2 != v)).map(|(k, _)| k.clone()).collect()
}

/// Non-performance setup lines that never explain an fps change.
fn perf_setup_key(k: &str) -> bool {
    !matches!(k, "Focus keeper" | "Shader warm-up" | "Progress overlay" | "Test") && !k.starts_with("Present mode")
}

/// GPU and driver are only this run's hardware when both runs recorded them;
/// a current-machine fallback must never count as evidence either way.
fn gpu_recorded(new: &Report, old: &Report) -> bool {
    new.gpu_source == GpuSource::Recorded && old.gpu_source == GpuSource::Recorded
}

/// Performance-relevant setup labels present in both runs with a different value:
/// ignores Focus keeper, Shader warm-up, Progress overlay, Present mode and the
/// test name so the comparability caveat only mentions real differences.
pub fn perf_setup_diff(new: &Report, old: &Report) -> Vec<String> {
    let gpu_ok = gpu_recorded(new, old);
    new.setup.iter().filter(|(k, v)| perf_setup_key(k) && (gpu_ok || !matches!(k.as_str(), "Graphics" | "GPU" | "Driver")) && old.setup.iter().any(|(k2, v2)| k2 == k && v2 != v)).map(|(k, _)| k.clone()).collect()
}

/// Labels of the performance-relevant setup lines that differ between two runs
/// (see [`perf_setup_diff`]).
pub fn changed_setup(new: &Report, old: &Report) -> Vec<String> {
    perf_setup_diff(new, old)
}

fn setup_val<'a>(r: &'a Report, key: &str) -> Option<&'a str> {
    r.setup.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn setup_any<'a>(r: &'a Report, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| setup_val(r, k))
}

/// Plain-word reasons two reports must not be compared directly. Empty when they
/// share a comparable baseline. A field missing on either side is not reported
/// (legacy runs predate some fields).
pub fn incomparable_reasons(new: &Report, old: &Report) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !v.contains(&s) {
            v.push(s);
        }
    };
    if !new.pack_id.is_empty() && !old.pack_id.is_empty() && new.pack_id != old.pack_id {
        add(format!("different test packs ({} vs {})", new.pack_id, old.pack_id));
    }
    if new.quick != old.quick {
        add(if new.quick { "newer run is quick mode, older is full length".into() } else { "older run is quick mode, newer is full length".into() });
    }
    if new.personal != old.personal {
        add("one run used My settings (personal), the other a fixed preset".into());
    } else if new.personal && old.personal && new.my_settings != old.my_settings {
        add("different in-game settings (both runs used My settings)".into());
    }
    if let (Some(a), Some(b)) = (new.overlay, old.overlay) {
        if a != b {
            add("progress overlay was shown in only one run".into());
        }
    }
    if new.fps_basis != old.fps_basis {
        add(format!("different fps basis ({} vs {})", new.fps_basis.label(), old.fps_basis.label()));
    }
    if let (Some(a), Some(b)) = (&new.fp.game_build, &old.fp.game_build) {
        if a != b {
            add(format!("different game build ({a} vs {b})"));
        }
    }
    if gpu_recorded(new, old) {
        if let (Some(a), Some(b)) = (setup_any(new, &["Graphics", "GPU"]), setup_any(old, &["Graphics", "GPU"])) {
            if a != b {
                add(format!("different graphics card ({a} vs {b})"));
            }
        }
        let driver = |r: &Report| r.fp.driver.clone().or_else(|| setup_val(r, "Driver").map(str::to_string));
        if let (Some(a), Some(b)) = (driver(new), driver(old)) {
            if a != b {
                add(format!("different graphics driver ({a} vs {b})"));
            }
        }
    }
    if let (Some(a), Some(b)) = (&new.console, &old.console) {
        if a != b {
            add(format!("different console profile ({a} vs {b})"));
        }
    }
    if let (Some(a), Some(b)) = (&new.resolution, &old.resolution) {
        if a != b {
            add(format!("different resolution ({a} vs {b})"));
        }
    }
    let upscaler = |r: &Report| setup_any(r, &["In-game upscaler mode", "In-game upscaler", "Upscaler"]).map(str::to_string);
    if let (Some(a), Some(b)) = (upscaler(new), upscaler(old)) {
        if a != b {
            add(format!("different upscaler ({a} vs {b})"));
        }
    }
    if let (Some(a), Some(b)) = (&new.preset, &old.preset) {
        if a != b {
            add(format!("different preset ({a} vs {b})"));
        }
    }
    if let (Some(a), Some(b)) = (&new.save_bucket, &old.save_bucket) {
        if a != b {
            add(format!("different save completion bucket ({a} vs {b})"));
        }
    }
    drop(add);
    // The card's comparability key also covers the game executable hash; if it
    // differs for a reason not named above, still say the baselines differ.
    if v.is_empty() {
        if let (Some(a), Some(b)) = (&new.comparability, &old.comparability) {
            if a != b {
                v.push("different comparability key (preset, build, executable or save progress differs)".into());
            }
        }
    }
    v
}

/// True when a direct comparison is valid: no incomparable reason and neither
/// run is a personal ("My settings") run.
pub fn comparable(new: &Report, old: &Report) -> bool {
    !new.personal && !old.personal && incomparable_reasons(new, old).is_empty()
}

fn opt_delta(new: Option<f64>, old: Option<f64>) -> Option<Delta> {
    new.zip(old).and_then(|(n, o)| delta(n, o))
}

/// Caveats that do not make the runs incomparable but limit what they prove.
fn compare_notes(new: &Report, old: &Report) -> Vec<String> {
    let mut v = Vec::new();
    if !gpu_recorded(new, old) {
        v.push("Graphics card and driver were not recorded in one of the runs.".to_string());
    }
    v
}

/// Full comparison: deltas, noise calls, per-scene 1 % low / p99 / stutter
/// deltas, changed fields, performance-only setup differences and the
/// incomparable reasons.
pub fn compare_detailed(new: &Report, old: &Report) -> Comparison {
    let same_basis = new.fps_basis == old.fps_basis;
    let overall = if same_basis { opt_delta(new.overall_fps, old.overall_fps) } else { None };
    let mut changed = changed_fields(&new.fp, &old.fp);
    if !gpu_recorded(new, old) {
        changed.retain(|f| *f != "driver");
    }
    let overall_within_noise = overall.as_ref().and_then(|d| within_noise(d, run_cv(new), run_cv(old)));
    let overall_spread = match (run_cv(new), run_cv(old)) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let scenes = new
        .scenes
        .iter()
        .filter_map(|n| {
            let o = old.scenes.iter().find(|o| o.scene == n.scene)?;
            let d = delta(n.fps_median, o.fps_median)?;
            Some(SceneDelta {
                scene: n.scene,
                name: n.name.clone(),
                old: o.fps_median,
                new: n.fps_median,
                within_noise: within_noise(&d, n.cv_pct, o.cv_pct),
                delta: d,
                low1_old: o.low1_fps,
                low1_new: n.low1_fps,
                low1_delta: opt_delta(n.low1_fps, o.low1_fps),
                p99_old: o.p99_ms,
                p99_new: n.p99_ms,
                p99_delta: opt_delta(n.p99_ms, o.p99_ms),
                stutter_old: o.hitches_per_min,
                stutter_new: n.hitches_per_min,
                stutter_delta: opt_delta(n.hitches_per_min, o.hitches_per_min),
            })
        })
        .collect();
    Comparison {
        overall,
        overall_within_noise,
        overall_spread,
        scenes,
        changed,
        changed_setup: perf_setup_diff(new, old),
        incomparable: incomparable_reasons(new, old),
        overall_rendered: opt_delta(new.rendered_fps, old.rendered_fps),
        score_delta: if same_basis { opt_delta(new.score, old.score) } else { None },
        low1_delta: opt_delta(new.low1_fps, old.low1_fps),
        p99_delta: opt_delta(new.p99_ms, old.p99_ms),
        notes: compare_notes(new, old),
    }
}

pub fn compare(new: &Report, old: &Report) -> Comparison {
    compare_detailed(new, old)
}

pub fn noise_text(within: Option<bool>) -> &'static str {
    match within {
        Some(true) => "within noise",
        Some(false) => "beyond noise",
        None => "spread unknown",
    }
}

/// "Compared to your last run: ..." plus the noise call.
pub fn headline(c: &Comparison) -> String {
    match &c.overall {
        None => "No earlier run of this pack to compare with.".into(),
        Some(d) => {
            let tag = match c.overall_within_noise {
                Some(true) => "  - within noise",
                Some(false) => "  - beyond noise",
                None => "",
            };
            format!("Compared to your last run: {}{tag}", delta_text(d))
        }
    }
}

/// Headline naming both runs A (newer) and B (older), e.g. for the Compare screen.
pub fn headline_ab(c: &Comparison, a_label: &str, b_label: &str) -> String {
    if !c.incomparable.is_empty() {
        return format!("{a_label} and {b_label} are not directly comparable: {}", c.incomparable.join("; "));
    }
    match &c.overall {
        None => format!("No comparable earlier run to compare {a_label} with."),
        Some(d) => {
            let tag = match c.overall_within_noise {
                Some(true) => "  - within noise",
                Some(false) => "  - beyond noise",
                None => "",
            };
            format!("{a_label} vs {b_label}: {}{tag}", delta_text(d))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    /// The gap is smaller than the runs' own spread.
    NoRealDifference,
    /// The gap is larger than the spread; `faster` is whether the newer (A) run is faster.
    Real { faster: bool },
    /// Cannot be told: no spread recorded, or nothing to compare.
    Unknown,
}

/// "Is the gap real?" in one sentence: the overall gap against the runs' own spread (the larger CV of the two).
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub gap: Gap,
    pub text: String,
    /// Scenes (of those matched) whose own gap is beyond their spread.
    pub scenes_beyond: usize,
    pub scenes_total: usize,
}

pub fn verdict(c: &Comparison) -> Verdict {
    let (scenes_total, scenes_beyond) = (c.scenes.len(), c.scenes.iter().filter(|s| s.within_noise == Some(false)).count());
    let mk = |gap, text: String| Verdict { gap, text, scenes_beyond, scenes_total };
    if !c.incomparable.is_empty() {
        let caveat = if c.changed.is_empty() && c.changed_setup.is_empty() { String::new() } else { " The runs also differ in setup, so a gap is not only the thing you changed.".to_string() };
        return mk(Gap::Unknown, format!("These runs are not directly comparable: {}.{caveat}", c.incomparable.join("; ")));
    }
    let Some(d) = c.overall.as_ref() else { return mk(Gap::Unknown, "Nothing to compare: one of the runs has no overall fps.".into()) };
    let Some(pct) = d.pct else { return mk(Gap::Unknown, "Cannot tell: the older run has no usable fps.".into()) };
    let (Some(within), Some(spread)) = (c.overall_within_noise, c.overall_spread) else {
        return mk(Gap::Unknown, format!("Cannot tell if the {:+.1} % gap is real: neither run recorded how much its repeats vary.", pct));
    };
    let caveat = if c.changed.is_empty() && c.changed_setup.is_empty() { String::new() } else { " The runs also differ in setup, so a gap is not only the thing you changed.".to_string() };
    if within {
        mk(Gap::NoRealDifference, format!("No real difference: the {:+.1} % gap is inside the runs' own spread of {:.1} %.{caveat}", pct, spread))
    } else {
        let faster = d.abs > 0.0;
        mk(Gap::Real { faster }, format!("The gap is real: {} by {:.1} %, beyond the runs' own spread of {:.1} %.{caveat}", if faster { "A is faster" } else { "A is slower" }, pct.abs(), spread))
    }
}

/// The history row before `idx` (rows are newest first) with the same pack id.
pub fn previous_same_pack(pack_ids: &[&str], idx: usize) -> Option<usize> {
    let id = pack_ids.get(idx)?;
    (idx + 1..pack_ids.len()).find(|&j| pack_ids[j] == *id)
}

/// The first older report (index > `idx`, list newest first) that is directly
/// comparable with `reports[idx]` (same test/length/settings/hardware and not
/// personal), for the "since your last run" card.
pub fn previous_comparable(reports: &[Report], idx: usize) -> Option<usize> {
    let cur = reports.get(idx)?;
    (idx + 1..reports.len()).find(|&j| comparable(cur, &reports[j]))
}

/// [`previous_comparable`] over history entries (single runs and chained sessions).
pub fn previous_comparable_entries(entries: &[crate::history::HistoryEntry], idx: usize) -> Option<usize> {
    let cur = entries.get(idx)?;
    if cur.personal {
        return None;
    }
    (idx + 1..entries.len()).find(|&j| cur.same_baseline(&entries[j]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{FpsBasis, SceneRow};

    fn rep(fps: f64, scenes: &[(u32, f64, Option<f64>)], build: Option<&str>) -> Report {
        Report {
            pack_id: "v01".into(),
            score: Some(fps / 0.6),
            overall_fps: Some(fps),
            scenes: scenes
                .iter()
                .map(|&(s, f, cv)| SceneRow {
                    scene: s,
                    name: String::new(),
                    fps_median: f,
                    fps_min: f,
                    cv_pct: cv,
                    noise: "ok".into(),
                    low1_fps: None,
                    p99_ms: None,
                    low01_fps: None,
                    longest_ms: None,
                    rendered_fps: None,
                    displayed_fps: None,
                    hitches_per_min: None,
                    gpu_bound_pct: None,
                    crowd: None,
                    p50_ms: None,
                    p90_ms: None,
                    p95_ms: None,
                    p999_ms: None,
                    min_frame_fps: None,
                    pct_gt_33ms: None,
                    pct_gt_50ms: None,
                    low_1s_fps: None,
                    still: None,
                    motion: None,
                    warnings: vec![],
                    vram_headroom: None,
                    frame_gen_ratio: None,
                })
                .collect(),
            fp: Fingerprint { game_build: build.map(Into::into), ..Fingerprint::default() },
            ..Report::empty()
        }
    }

    fn rep_with(scene_extras: bool) -> Report {
        let mut r = rep(60.0, &[(0, 60.0, Some(1.0))], Some("b1"));
        if scene_extras {
            r.scenes[0].low1_fps = Some(40.0);
            r.scenes[0].p99_ms = Some(30.0);
            r.scenes[0].hitches_per_min = Some(1.0);
        }
        r
    }

    #[test]
    fn delta_math_and_text() {
        let d = delta(66.0, 60.0).unwrap();
        assert_eq!(d.abs, 6.0);
        assert!((d.pct.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(delta_text(&d), "+6.0 fps (+10.0 %)");
        assert_eq!(delta_text(&delta(59.0, 60.0).unwrap()), "-1.0 fps (-1.7 %)");
        assert_eq!(delta_text(&delta(5.0, 0.0).unwrap()), "+5.0 fps");
        assert_eq!(delta(f64::NAN, 1.0), None);
    }

    #[test]
    fn within_noise_uses_the_larger_spread() {
        let small = delta(60.6, 60.0).unwrap(); // +1.0 %
        assert_eq!(within_noise(&small, Some(0.5), Some(2.0)), Some(true));
        assert_eq!(within_noise(&small, Some(0.5), Some(0.8)), Some(false));
        assert_eq!(within_noise(&small, None, Some(3.0)), Some(true));
        assert_eq!(within_noise(&small, None, None), None);
        let neg = delta(59.4, 60.0).unwrap();
        assert_eq!(within_noise(&neg, Some(1.5), None), Some(true), "sign does not matter");
        assert_eq!(within_noise(&delta(1.0, 0.0).unwrap(), Some(1.0), None), None, "no percent, no call");
    }

    #[test]
    fn compare_matches_scenes_and_flags_changed_fields() {
        let new = rep(66.0, &[(0, 70.0, Some(0.5)), (1, 62.0, Some(3.0)), (4, 9.0, None)], Some("b2"));
        let old = rep(60.0, &[(0, 60.0, Some(0.4)), (1, 61.0, Some(3.5))], Some("b1"));
        let c = compare(&new, &old);
        assert_eq!(c.scenes.len(), 2, "scene 4 has no partner");
        assert_eq!(c.scenes[0].within_noise, Some(false));
        assert_eq!(c.scenes[1].within_noise, Some(true), "+1.6 % under a 3.5 % spread");
        assert_eq!(c.overall_within_noise, Some(false));
        assert_eq!(c.changed, vec!["game build"]);
        assert_eq!(headline(&c), "Compared to your last run: +6.0 fps (+10.0 %)  - beyond noise");
        let no_build = rep(60.0, &[], None);
        assert!(compare(&new, &no_build).changed.is_empty(), "unrecorded is not a change");
        assert!(headline(&compare(&rep(1.0, &[], None), &Report { overall_fps: None, ..rep(1.0, &[], None) })).starts_with("No earlier"));
    }

    #[test]
    fn verdict_says_no_real_difference_inside_the_noise() {
        let old = rep(60.0, &[(0, 60.0, Some(2.0))], None);
        let new = rep(60.5, &[(0, 60.5, Some(1.0))], None);
        let v = verdict(&compare(&new, &old));
        assert_eq!(v.gap, Gap::NoRealDifference);
        assert!(v.text.starts_with("No real difference") && v.text.contains("2.0 %"), "{}", v.text);
        assert_eq!((v.scenes_beyond, v.scenes_total), (0, 1));
    }

    #[test]
    fn verdict_calls_a_gap_beyond_the_noise_real_in_either_direction() {
        let a = rep(66.0, &[(0, 66.0, Some(0.5))], None);
        let b = rep(60.0, &[(0, 60.0, Some(0.4))], None);
        let up = verdict(&compare(&a, &b));
        assert_eq!(up.gap, Gap::Real { faster: true });
        assert!(up.text.contains("A is faster by 10.0 %"));
        let down = verdict(&compare(&b, &a));
        assert_eq!(down.gap, Gap::Real { faster: false });
        assert!(down.text.contains("A is slower by 9.1 %"), "{}", down.text);
        assert_eq!(up.scenes_beyond, 1);
    }

    #[test]
    fn verdict_does_not_guess_without_a_spread_or_a_partner() {
        let a = rep(66.0, &[(0, 66.0, None)], None);
        let b = rep(60.0, &[(0, 60.0, None)], None);
        let v = verdict(&compare(&a, &b));
        assert_eq!(v.gap, Gap::Unknown);
        assert!(v.text.contains("Cannot tell"));
        let none = Report { overall_fps: None, ..rep(1.0, &[], None) };
        assert_eq!(verdict(&compare(&a, &none)).gap, Gap::Unknown);
    }

    #[test]
    fn verdict_mentions_a_changed_setup() {
        let mut a = rep(60.2, &[(0, 60.2, Some(2.0))], Some("b2"));
        let b = rep(60.0, &[(0, 60.0, Some(2.0))], Some("b1"));
        a.setup = vec![];
        assert!(verdict(&compare(&a, &b)).text.contains("also differ in setup"));
    }

    #[test]
    fn setup_lines_that_differ_are_named() {
        let mut a = rep(60.0, &[], None);
        let mut b = a.clone();
        a.setup = vec![("GPU".into(), "X".into()), ("Resolution".into(), "1440p".into()), ("CPU".into(), "C".into())];
        b.setup = vec![("GPU".into(), "X".into()), ("Resolution".into(), "1080p".into())];
        assert_eq!(changed_setup(&a, &b), ["Resolution"]);
        assert_eq!(compare(&a, &b).changed_setup, ["Resolution"]);
    }

    #[test]
    fn previous_run_of_the_same_pack() {
        let ids = ["v01", "motion-pan", "v01", "v01"];
        assert_eq!(previous_same_pack(&ids, 0), Some(2));
        assert_eq!(previous_same_pack(&ids, 1), None);
        assert_eq!(previous_same_pack(&ids, 3), None);
        assert_eq!(previous_same_pack(&ids, 9), None);
    }

    #[test]
    fn incomparable_reasons_cover_every_baseline_field() {
        let base = rep(60.0, &[(0, 60.0, Some(1.0))], Some("b1"));
        let check = |label: &str, a: &Report, b: &Report, want: &str| {
            let r = incomparable_reasons(a, b);
            assert!(r.iter().any(|s| s.contains(want)), "{label}: {r:?}");
            assert!(!comparable(a, b), "{label}");
        };
        assert!(incomparable_reasons(&base, &base.clone()).is_empty());
        assert!(comparable(&base, &base.clone()));

        let mut b = base.clone();
        b.pack_id = "v02".into();
        check("pack", &base, &b, "pack");

        let mut b = base.clone();
        b.quick = true;
        check("quick", &base, &b, "quick");

        let mut b = base.clone();
        b.personal = true;
        check("personal", &base, &b, "My settings");

        let mut a = base.clone();
        let mut b = base.clone();
        a.personal = true;
        b.personal = true;
        a.my_settings = vec![("resolution".into(), "2560x1440".into())];
        b.my_settings = vec![("resolution".into(), "1920x1080".into())];
        let r = incomparable_reasons(&a, &b);
        assert!(r.iter().any(|s| s.contains("in-game settings")), "{r:?}");
        assert!(!comparable(&a, &b), "personal runs are never comparable for 'since your last run'");

        let mut a = base.clone();
        let mut b = base.clone();
        a.overlay = Some(true);
        b.overlay = Some(false);
        check("overlay", &a, &b, "overlay");

        let mut a = base.clone();
        let mut b = base.clone();
        a.fps_basis = FpsBasis::Rendered;
        a.score_basis = "rendered";
        a.rendered_fps = Some(60.0);
        b.rendered_fps = Some(60.0);
        b.fps_basis = FpsBasis::Meter;
        let c = compare(&a, &b);
        assert!(c.incomparable.iter().any(|s| s.contains("fps basis")), "{:?}", c.incomparable);
        assert!(c.overall.is_none(), "rendered and meter headlines are never mixed");
        assert_eq!(verdict(&c).gap, Gap::Unknown);
        assert!(verdict(&c).text.contains("not directly comparable"));

        let mut a = base.clone();
        let mut b = base.clone();
        a.fp.game_build = Some("b2".into());
        b.fp.game_build = Some("b1".into());
        check("build", &a, &b, "game build");

        let mut a = base.clone();
        let mut b = base.clone();
        a.gpu_source = GpuSource::Recorded;
        b.gpu_source = GpuSource::Recorded;
        a.setup = vec![("Graphics".into(), "Card A".into()), ("Driver".into(), "1.0".into())];
        b.setup = vec![("Graphics".into(), "Card B".into()), ("Driver".into(), "1.0".into())];
        check("gpu", &a, &b, "graphics card");

        let mut a = base.clone();
        let mut b = base.clone();
        a.gpu_source = GpuSource::Recorded;
        b.gpu_source = GpuSource::Recorded;
        a.fp.driver = Some("32.0.1".into());
        b.fp.driver = Some("32.0.2".into());
        check("driver", &a, &b, "graphics driver");

        let mut a = base.clone();
        let mut b = base.clone();
        a.console = Some("series-x".into());
        b.console = Some("series-s".into());
        check("console", &a, &b, "console");

        let mut a = base.clone();
        let mut b = base.clone();
        a.resolution = Some("2560x1440".into());
        b.resolution = Some("1920x1080".into());
        check("resolution", &a, &b, "resolution");

        let mut a = base.clone();
        let mut b = base.clone();
        a.setup = vec![("In-game upscaler mode".into(), "quality".into())];
        b.setup = vec![("In-game upscaler mode".into(), "balanced".into())];
        check("upscaler", &a, &b, "upscaler");

        let mut a = base.clone();
        let mut b = base.clone();
        a.preset = Some("1440p-balanced-fg-off".into());
        b.preset = Some("1440p-quality-fg-off".into());
        check("preset", &a, &b, "preset");

        let mut a = base.clone();
        let mut b = base.clone();
        a.save_bucket = Some("<30".into());
        b.save_bucket = Some("30-70".into());
        check("save bucket", &a, &b, "save completion");

        let mut a = base.clone();
        let mut b = base.clone();
        a.comparability = Some("k1".into());
        b.comparability = Some("k2".into());
        check("comparability key", &a, &b, "comparability key");
    }

    #[test]
    fn per_scene_low1_p99_and_stutter_deltas_and_overall_deltas() {
        let mut old = rep_with(true);
        old.rendered_fps = Some(60.0);
        old.fps_basis = FpsBasis::Rendered;
        old.score_basis = "rendered";
        old.score = Some(100.0);
        old.low1_fps = Some(40.0);
        old.p99_ms = Some(30.0);
        let mut new = old.clone();
        new.overall_fps = Some(66.0);
        new.rendered_fps = Some(66.0);
        new.score = Some(110.0);
        new.low1_fps = Some(44.0);
        new.p99_ms = Some(25.0);
        new.scenes[0].fps_median = 66.0;
        new.scenes[0].fps_min = 66.0;
        new.scenes[0].low1_fps = Some(44.0);
        new.scenes[0].p99_ms = Some(25.0);
        new.scenes[0].hitches_per_min = Some(2.0);
        let c = compare_detailed(&new, &old);
        assert_eq!(c.overall.unwrap().abs, 6.0);
        assert_eq!(c.overall_rendered.unwrap().abs, 6.0);
        assert_eq!(c.score_delta.unwrap().abs, 10.0);
        assert_eq!(c.low1_delta.unwrap().abs, 4.0);
        assert_eq!(c.p99_delta.unwrap().abs, -5.0);
        let s = &c.scenes[0];
        assert_eq!((s.low1_old, s.low1_new, s.low1_delta.as_ref().unwrap().abs), (Some(40.0), Some(44.0), 4.0));
        assert_eq!((s.p99_old, s.p99_new, s.p99_delta.as_ref().unwrap().abs), (Some(30.0), Some(25.0), -5.0));
        assert_eq!((s.stutter_old, s.stutter_new, s.stutter_delta.as_ref().unwrap().abs), (Some(1.0), Some(2.0), 1.0));
        assert_eq!(s.within_noise, Some(false));
        // A run without extras leaves the optional deltas empty rather than inventing them.
        let plain = compare(&rep(66.0, &[(0, 66.0, Some(1.0))], None), &rep(60.0, &[(0, 60.0, Some(1.0))], None));
        assert!(plain.scenes[0].low1_delta.is_none() && plain.scenes[0].p99_delta.is_none() && plain.scenes[0].stutter_delta.is_none());
        assert!(plain.score_delta.is_some());
    }

    #[test]
    fn unrecorded_gpu_never_creates_a_gpu_or_driver_mismatch() {
        let mut a = rep(60.0, &[(0, 60.0, Some(1.0))], None);
        let mut b = rep(60.0, &[(0, 60.0, Some(1.0))], None);
        a.gpu_source = GpuSource::CurrentMachine;
        b.gpu_source = GpuSource::CurrentMachine;
        a.setup = vec![("Graphics".into(), "Card A".into()), ("Driver".into(), "1.0".into())];
        b.setup = vec![("Graphics".into(), "Card B".into()), ("Driver".into(), "2.0".into())];
        a.fp.driver = Some("1.0".into());
        b.fp.driver = Some("2.0".into());
        let c = compare_detailed(&a, &b);
        assert!(!c.incomparable.iter().any(|s| s.contains("graphics")), "{:?}", c.incomparable);
        assert!(!c.changed.contains(&"driver"), "{:?}", c.changed);
        assert!(!c.changed_setup.iter().any(|k| k == "Graphics" || k == "Driver"), "{:?}", c.changed_setup);
        assert!(c.notes.iter().any(|s| s.contains("not recorded")), "{:?}", c.notes);

        // One recorded, one only the current machine: still not evidence either way.
        let mut one = a.clone();
        one.gpu_source = GpuSource::Recorded;
        let c = compare_detailed(&one, &b);
        assert!(!c.incomparable.iter().any(|s| s.contains("graphics")), "{:?}", c.incomparable);
        assert!(c.notes.iter().any(|s| s.contains("not recorded")), "{:?}", c.notes);

        // Both recorded: the differences are real mismatch reasons and there is no note.
        let mut rec_a = a.clone();
        let mut rec_b = b.clone();
        rec_a.gpu_source = GpuSource::Recorded;
        rec_b.gpu_source = GpuSource::Recorded;
        let c = compare_detailed(&rec_a, &rec_b);
        assert!(c.incomparable.iter().any(|s| s.contains("different graphics card")), "{:?}", c.incomparable);
        assert!(c.incomparable.iter().any(|s| s.contains("different graphics driver")), "{:?}", c.incomparable);
        assert!(c.changed.contains(&"driver"), "{:?}", c.changed);
        assert!(c.notes.is_empty(), "{:?}", c.notes);
    }

    #[test]
    fn score_delta_is_not_computed_across_fps_bases() {
        let mut old = rep(60.0, &[(0, 60.0, Some(1.0))], None);
        old.fps_basis = FpsBasis::Meter;
        old.score_basis = "meter";
        old.score = Some(100.0);
        let mut new = old.clone();
        new.fps_basis = FpsBasis::Rendered;
        new.score_basis = "rendered";
        new.score = Some(110.0);
        new.rendered_fps = Some(66.0);
        new.overall_fps = Some(66.0);
        let c = compare_detailed(&new, &old);
        assert!(c.overall.is_none());
        assert!(c.score_delta.is_none(), "scores from different fps bases must not be subtracted");
        assert!(c.incomparable.iter().any(|s| s.contains("fps basis")), "{:?}", c.incomparable);
        assert!(verdict(&c).text.contains("not directly comparable"));

        let mut old_same = new.clone();
        old_same.score = Some(100.0);
        let same = compare_detailed(&new, &old_same);
        assert_eq!(same.score_delta.unwrap().abs, 10.0);
    }

    #[test]
    fn changed_fields_and_perf_only_setup_diff() {
        let fa = Fingerprint { pack: Some("a".into()), game_build: Some("1".into()), driver: Some("d1".into()), frame_gen: Some("xefg".into()) };
        let fb = Fingerprint { pack: Some("b".into()), game_build: Some("2".into()), driver: Some("d2".into()), frame_gen: Some("off".into()) };
        assert_eq!(changed_fields(&fa, &fb), ["pack", "game build", "driver", "frame generation"]);
        assert!(changed_fields(&Fingerprint { pack: Some("a".into()), ..Default::default() }, &Fingerprint::default()).is_empty());

        let mut a = rep(60.0, &[], None);
        let mut b = rep(60.0, &[], None);
        a.setup = vec![
            ("Graphics".into(), "X".into()),
            ("Focus keeper".into(), "game kept focus".into()),
            ("Shader warm-up".into(), "cold (no warm-up run: first-run shader building may show)".into()),
            ("Progress overlay".into(), "shown during the run".into()),
            ("Present mode, scene 1".into(), "Independent Flip 100 %".into()),
            ("Resolution".into(), "1440p".into()),
        ];
        b.setup = vec![
            ("Graphics".into(), "X".into()),
            ("Focus keeper".into(), "3 rescues".into()),
            ("Shader warm-up".into(), "warm (an unmeasured warm-up run came first)".into()),
            ("Progress overlay".into(), "not shown".into()),
            ("Present mode, scene 1".into(), "Composed Flip 100 %".into()),
            ("Resolution".into(), "1080p".into()),
        ];
        assert_eq!(perf_setup_diff(&a, &b), ["Resolution"]);
        assert_eq!(changed_setup(&a, &b), ["Resolution"]);
        let c = compare(&a, &b);
        assert_eq!(c.changed_setup, ["Resolution"]);
        let all = all_setup_diff(&a, &b);
        for k in ["Focus keeper", "Shader warm-up", "Progress overlay", "Present mode, scene 1", "Resolution"] {
            assert!(all.iter().any(|x| x == k), "{k} missing from {all:?}");
        }
    }

    #[test]
    fn headline_ab_names_both_runs_and_previous_comparable_skips_mismatches() {
        let new = rep(66.0, &[(0, 66.0, Some(0.5))], None);
        let old = rep(60.0, &[(0, 60.0, Some(0.4))], None);
        let c = compare(&new, &old);
        assert_eq!(headline_ab(&c, "Run A", "Run B"), "Run A vs Run B: +6.0 fps (+10.0 %)  - beyond noise");
        let mut bad = old.clone();
        bad.pack_id = "v02".into();
        let c = compare(&bad, &old);
        assert!(headline_ab(&c, "Run A", "Run B").contains("not directly comparable"));
        let none = compare(&rep(1.0, &[], None), &Report { overall_fps: None, ..rep(1.0, &[], None) });
        assert!(headline_ab(&none, "Run A", "Run B").contains("Run A"));

        // Newest first: rows 1..4 each differ in one baseline field; row 5 is compatible.
        let base = rep(60.0, &[(0, 60.0, Some(1.0))], Some("b1"));
        let mut preset_base = base.clone();
        preset_base.preset = Some("1440p-balanced-fg-off".into());
        let mut wrong_pack = preset_base.clone();
        wrong_pack.pack_id = "v02".into();
        let mut quick = preset_base.clone();
        quick.quick = true;
        let mut personal = preset_base.clone();
        personal.personal = true;
        let mut preset = preset_base.clone();
        preset.preset = Some("1440p-quality-fg-off".into());
        let mut good = preset_base.clone();
        good.overall_fps = Some(66.0);
        let reports = vec![preset_base.clone(), wrong_pack, quick, personal, preset, good];
        assert_eq!(previous_comparable(&reports, 0), Some(5));
        assert_eq!(previous_comparable(&[reports[0].clone(), reports[4].clone()], 0), None);
        assert_eq!(previous_comparable(&reports, 5), None, "newest has no older run");
        assert_eq!(previous_comparable_entries(&[], 0), None);
    }
}
