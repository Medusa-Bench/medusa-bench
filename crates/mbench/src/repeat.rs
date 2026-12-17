//! `mbench repeat <runs dir> [--json]` (R26 slice 7): how repeatable is each
//! scene across pack runs that are comparable. Read-only.
//!
//! Runs group only when pack id, pack hash, console profile, resolution,
//! preset (which names the upscaler and frame generation setting), frame-gen
//! output and build fingerprint (title build, larp.exe hash, runtime) all
//! match. Invalid runs and excluded windows never reach the statistics: a
//! run's per-scene number is the median meter fps of its included windows,
//! the same number the score card prints.

use mbench_score::RunInput;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Spread verdict limits (coefficient of variation, percent, inclusive).
pub const TIGHT_PCT: f64 = 2.0;
pub const OK_PCT: f64 = 5.0;

const MAX_DEPTH: usize = 4;
const MAX_RUNS: usize = 5000;

/// One valid run reduced to what grouping and statistics need.
#[derive(Debug, Clone, PartialEq)]
pub struct RunPoint {
    pub label: String,
    pub key: GroupKey,
    /// (scene, median fps of the run's included windows)
    pub scenes: Vec<(u32, f64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GroupKey {
    pub pack_id: String,
    pub pack_sha12: String,
    pub console: String,
    pub resolution: String,
    pub preset: String,
    pub frame_gen: String,
    pub build: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneStats {
    pub scene: u32,
    pub n: usize,
    pub median: f64,
    pub min: f64,
    pub max: f64,
    pub cv_pct: Option<f64>,
    pub mad: f64,
    pub verdict: &'static str,
    pub values: Vec<(String, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub key: GroupKey,
    pub runs: usize,
    pub scenes: Vec<SceneStats>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub groups: Vec<Group>,
    /// (run folder, why it was left out)
    pub skipped: Vec<(String, String)>,
}

pub fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

/// Median absolute deviation from the median, in fps.
pub fn mad(v: &[f64]) -> f64 {
    let m = median(v);
    median(&v.iter().map(|x| (x - m).abs()).collect::<Vec<_>>())
}

/// Sample standard deviation over the mean, percent. `None` under 2 values or a non-positive mean.
pub fn cv_pct(v: &[f64]) -> Option<f64> {
    if v.len() < 2 {
        return None;
    }
    let n = v.len() as f64;
    let m = v.iter().sum::<f64>() / n;
    if m <= 0.0 {
        return None;
    }
    let s = (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0)).sqrt();
    Some(100.0 * s / m)
}

pub fn verdict(cv: Option<f64>) -> &'static str {
    match cv {
        None => "n/a",
        Some(c) if c <= TIGHT_PCT => "tight",
        Some(c) if c <= OK_PCT => "ok",
        Some(_) => "noisy",
    }
}

fn scene_stats(scene: u32, values: Vec<(String, f64)>) -> SceneStats {
    let v: Vec<f64> = values.iter().map(|x| x.1).collect();
    let cv = cv_pct(&v);
    SceneStats {
        scene,
        n: v.len(),
        median: median(&v),
        min: v.iter().cloned().fold(f64::INFINITY, f64::min),
        max: v.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        cv_pct: cv,
        mad: mad(&v),
        verdict: verdict(cv),
        values,
    }
}

/// Group comparable runs and compute per-scene statistics.
pub fn build_report(points: Vec<RunPoint>, skipped: Vec<(String, String)>) -> Report {
    let mut by_key: BTreeMap<GroupKey, Vec<RunPoint>> = BTreeMap::new();
    for p in points {
        by_key.entry(p.key.clone()).or_default().push(p);
    }
    let groups = by_key
        .into_iter()
        .map(|(key, mut runs)| {
            runs.sort_by(|a, b| a.label.cmp(&b.label));
            let mut scenes: BTreeMap<u32, Vec<(String, f64)>> = BTreeMap::new();
            for r in &runs {
                for (s, f) in &r.scenes {
                    scenes.entry(*s).or_default().push((r.label.clone(), *f));
                }
            }
            Group { key, runs: runs.len(), scenes: scenes.into_iter().map(|(s, v)| scene_stats(s, v)).collect() }
        })
        .collect();
    Report { groups, skipped }
}

/// Reduce one loaded run to a [`RunPoint`], or say why it is left out.
pub fn point_from(r: &RunInput) -> Result<RunPoint, String> {
    if let Err(code) = &r.result {
        return Err(format!("invalid run: {code}"));
    }
    let card = mbench_score::build_card(std::slice::from_ref(r), None);
    let scenes: Vec<(u32, f64)> = card.scenes.iter().chain(&card.stress_scenes).chain(&card.unscored_scenes).map(|s| (s.scene, s.fps_median)).collect();
    if scenes.is_empty() {
        return Err("no valid windows".into());
    }
    if r.meta.personal {
        return Err("My settings run: personal, not comparable".into());
    }
    let pack_id = r.meta.pack_id.clone().ok_or("no pack-run record")?;
    let q = |o: &Option<String>| o.clone().unwrap_or_else(|| "?".into());
    let build = format!(
        "title {} | exe {} | {}",
        r.result.as_ref().ok().and_then(|w| w.game_build).map_or("?".into(), |b| b.to_string()),
        q(&r.meta.game_exe_sha12),
        r.meta.build.as_ref().and_then(|b| b.runtime_label()).unwrap_or_else(|| "runtime ?".into()),
    );
    let key = GroupKey {
        pack_id,
        pack_sha12: r.meta.pack_sha256.as_deref().map_or("?".into(), |s| s.chars().take(12).collect()),
        console: q(&r.meta.console),
        resolution: q(&r.meta.resolution),
        preset: q(&r.meta.preset),
        frame_gen: q(&r.meta.frame_gen_output),
        build,
    };
    Ok(RunPoint { label: r.label.clone(), key, scenes })
}

/// Every folder under `root` (depth-limited, no links) that holds a `pack-run.json`.
pub fn find_run_dirs(root: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if out.len() >= MAX_RUNS {
            return;
        }
        if d.join(mbench_score::record::FILE).is_file() {
            out.push(d.to_path_buf());
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut subs: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).filter(|p| mbench_detect::fsread::is_plain_dir(p)).collect();
        subs.sort();
        for s in subs {
            walk(&s, depth - 1, out);
        }
    }
    let mut out = Vec::new();
    walk(root, MAX_DEPTH, &mut out);
    out
}

pub fn render_text(rep: &Report) -> String {
    let mut o = String::new();
    o.push_str("MBENCH REPEATABILITY\n");
    o.push_str(&format!("verdict: tight <= {TIGHT_PCT}%, ok <= {OK_PCT}%, noisy above (coefficient of variation of the per-run scene medians)\n\n"));
    if rep.groups.is_empty() {
        o.push_str("no comparable valid runs found\n");
    }
    for g in &rep.groups {
        let k = &g.key;
        o.push_str(&format!("pack {} ({}) | {} | {} | {} | frame gen {} | {} | {} run(s)\n", k.pack_id, k.pack_sha12, k.console, k.resolution, k.preset, k.frame_gen, k.build, g.runs));
        o.push_str("scene  n  median   min      max      CV%    MAD    verdict\n");
        for s in &g.scenes {
            let cv = s.cv_pct.map_or("n/a".to_string(), |c| format!("{c:.2}"));
            o.push_str(&format!("{:<6} {:<2} {:<8.1} {:<8.1} {:<8.1} {:<6} {:<6.2} {}\n", s.scene, s.n, s.median, s.min, s.max, cv, s.mad, s.verdict));
        }
        o.push('\n');
    }
    if !rep.skipped.is_empty() {
        o.push_str(&format!("left out ({}):\n", rep.skipped.len()));
        for (d, why) in &rep.skipped {
            o.push_str(&format!("  {d}: {why}\n"));
        }
    }
    o
}

pub fn render_json(rep: &Report) -> String {
    let groups: Vec<Value> = rep
        .groups
        .iter()
        .map(|g| {
            let k = &g.key;
            json!({
                "pack_id": k.pack_id, "pack_sha12": k.pack_sha12, "console": k.console, "resolution": k.resolution,
                "preset": k.preset, "frame_gen": k.frame_gen, "build": k.build, "runs": g.runs,
                "scenes": g.scenes.iter().map(|s| json!({
                    "scene": s.scene, "n": s.n, "median_of_medians": s.median, "min": s.min, "max": s.max,
                    "cv_pct": s.cv_pct, "mad": s.mad, "verdict": s.verdict,
                    "runs": s.values.iter().map(|(l, f)| json!({"run": l, "fps_median": f})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let skipped: Vec<Value> = rep.skipped.iter().map(|(d, w)| json!({"run": d, "why": w})).collect();
    let v = json!({"schema": "mbench-repeat/1", "tight_pct": TIGHT_PCT, "ok_pct": OK_PCT, "groups": groups, "skipped": skipped});
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pack: &str, sha: &str) -> GroupKey {
        GroupKey { pack_id: pack.into(), pack_sha12: sha.into(), console: "series-x".into(), resolution: "2560x1440".into(), preset: "p".into(), frame_gen: "xefg".into(), build: "b".into() }
    }
    fn pt(label: &str, k: GroupKey, scenes: &[(u32, f64)]) -> RunPoint {
        RunPoint { label: label.into(), key: k, scenes: scenes.to_vec() }
    }

    #[test]
    fn stats_basics() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[1.0, 2.0, 3.0, 10.0]), 2.5);
        assert_eq!(mad(&[10.0, 12.0, 14.0, 100.0]), 2.0);
        let cv = cv_pct(&[100.0, 102.0, 98.0]).unwrap();
        assert!((cv - 2.0).abs() < 1e-9, "{cv}");
        assert_eq!(cv_pct(&[5.0]), None);
    }

    #[test]
    fn verdict_edges_inclusive() {
        assert_eq!(verdict(Some(2.0)), "tight");
        assert_eq!(verdict(Some(2.01)), "ok");
        assert_eq!(verdict(Some(5.0)), "ok");
        assert_eq!(verdict(Some(5.01)), "noisy");
        assert_eq!(verdict(None), "n/a");
    }

    #[test]
    fn only_identical_keys_group() {
        let pts = vec![
            pt("a", key("combat", "aaa"), &[(0, 50.0)]),
            pt("b", key("combat", "aaa"), &[(0, 51.0)]),
            pt("c", key("combat", "bbb"), &[(0, 80.0)]),
        ];
        let r = build_report(pts, vec![]);
        assert_eq!(r.groups.len(), 2);
        let g = r.groups.iter().find(|g| g.key.pack_sha12 == "aaa").unwrap();
        assert_eq!((g.runs, g.scenes[0].n), (2, 2));
        assert_eq!(g.scenes[0].median, 50.5);
        let lone = r.groups.iter().find(|g| g.key.pack_sha12 == "bbb").unwrap();
        assert_eq!(lone.scenes[0].verdict, "n/a");
    }

    #[test]
    fn scene_missing_in_one_run_counts_fewer() {
        let k = key("p", "x");
        let r = build_report(vec![pt("a", k.clone(), &[(0, 40.0), (1, 60.0)]), pt("b", k, &[(0, 41.0)])], vec![]);
        let g = &r.groups[0];
        assert_eq!((g.scenes[0].n, g.scenes[1].n), (2, 1));
    }

    #[test]
    fn renders_json_and_text() {
        let k = key("p", "x");
        let r = build_report(vec![pt("a", k.clone(), &[(0, 100.0)]), pt("b", k, &[(0, 110.0)])], vec![("d".into(), "invalid run: X".into())]);
        let j: Value = serde_json::from_str(&render_json(&r)).unwrap();
        assert_eq!(j["groups"][0]["scenes"][0]["verdict"], "noisy");
        assert_eq!(j["skipped"][0]["run"], "d");
        let t = render_text(&r);
        assert!(t.contains("noisy") && t.contains("left out (1)"));
    }

    #[test]
    fn finds_run_dirs_and_skips_invalid() {
        let t = mbench_testkit::temp();
        let a = mbench_testkit::put(t.path(), "day/director-1/pack-run.json", "{}").parent().unwrap().to_path_buf();
        mbench_testkit::mkdir(t.path(), "other");
        assert_eq!(find_run_dirs(t.path()), vec![a.clone()]);
        // A folder with a record but no logs is an invalid run, not a crash.
        let run = mbench_score::load::load_run(&a, None);
        assert!(point_from(&run).is_err());
    }
}
