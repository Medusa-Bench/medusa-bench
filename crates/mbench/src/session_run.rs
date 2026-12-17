// SPDX-License-Identifier: GPL-3.0-or-later
//! T5 session mode, host side: after one chained launch, cut the launch's run
//! folder into one run folder per pack. Each part folder holds the launch's
//! logs with the director log sliced to the part's scenes (renumbered from 0),
//! its own `pack-run.json` (the pack's own id and hash, so the comparability
//! key is the one a single-pack launch would give) and `session-part.json`
//! linking it to the launch folder. The launch folder itself keeps the raw
//! logs and a `session.json`; it has no `pack-run.json`, so it is never scored.

use mbench_detect::fsread::read_capped;
use mbench_detect::out;
use mbench_pack::manifest::hex;
use mbench_pack::session::{slice_director_log, slice_windows_json, PartSpan};
use mbench_score::record::{PackRunRecord, FILE as RECORD_FILE};
use serde_json::json;
use std::path::{Path, PathBuf};

const CAP: u64 = 64 * 1024 * 1024;
/// The launch folder's session index (replaces `pack-run.json` there).
pub const SESSION_FILE: &str = "session.json";
pub const PART_FILE: &str = "session-part.json";

/// The part's record: the launch's, with the pack's own identity and positions.
pub fn part_record(rec: &PackRunRecord, s: &PartSpan) -> PackRunRecord {
    let mut r = rec.clone();
    r.pack_id = s.pack_id.clone();
    r.pack_sha256 = hex(&s.pack_sha256);
    r.unscored_positions = s.unscored.clone();
    r.stress_positions = s.stress.clone();
    r.route_sha256 = s.routes.iter().map(|h| hex(h)).collect();
    let (lo, hi) = (u32::from(s.first_scene), u32::from(s.first_scene) + u32::from(s.scenes));
    r.scenes = rec
        .scenes
        .iter()
        .filter(|m| (lo..hi).contains(&m.scene))
        .map(|m| {
            let mut m = m.clone();
            m.scene -= lo;
            m
        })
        .collect();
    r
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), out::OutErr> {
    out::write_new_loose_in(dir, name, bytes)
}

fn text(p: &Path) -> Option<String> {
    read_capped(p, CAP).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn copy_files(from: &Path, to: &Path, skip: &[&str]) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if skip.contains(&name.as_str()) || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if let Ok(b) = read_capped(&e.path(), CAP) {
            let _ = put(to, &name, &b);
        }
    }
}

/// Write one folder per part next to `launch_dir` (`<name>-p1`, `-p2`, ...).
/// Best effort like `record_run`: the launch has happened; a part that cannot be
/// written is skipped. Returns the folders made.
pub fn split(launch_dir: &Path, rec: &PackRunRecord, spans: &[PartSpan]) -> Vec<PathBuf> {
    let Some(parent) = launch_dir.parent() else { return Vec::new() };
    let name = launch_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let director = text(&launch_dir.join("vh").join("lbench-director.log"));
    let _ = put(
        launch_dir,
        SESSION_FILE,
        (serde_json::to_string_pretty(&json!({
            "schema": "mbench-session/1",
            "parts": spans.iter().enumerate().map(|(i, s)| json!({"folder": format!("{name}-p{}", i + 1), "pack_id": s.pack_id, "first_scene": s.first_scene, "scenes": s.scenes})).collect::<Vec<_>>(),
        }))
        .expect("serialize")
            + "\n")
            .as_bytes(),
    );
    let mut made = Vec::new();
    for (i, s) in spans.iter().enumerate() {
        let Ok(dir) = out::ensure_dir_in(parent, &format!("{name}-p{}", i + 1)) else { continue };
        // Raw files of the launch (summary, input script, ...), then the per-scene ones sliced.
        copy_files(launch_dir, &dir, &[SESSION_FILE, RECORD_FILE, mbench_score::display::FILE, mbench_score::pm::FILE]);
        for sub in ["logs", "vh"] {
            if let Ok(to) = out::ensure_dir_in(&dir, sub) {
                copy_files(&launch_dir.join(sub), &to, &["lbench-director.log"]);
            }
        }
        if let Some(d) = &director {
            let _ = put(&dir.join("vh"), "lbench-director.log", slice_director_log(d, s.first_scene, s.scenes).as_bytes());
        }
        for f in [mbench_score::display::FILE, mbench_score::pm::FILE] {
            if let Some(t) = text(&launch_dir.join(f)).and_then(|t| slice_windows_json(&t, s.first_scene, s.scenes)) {
                let _ = put(&dir, f, t.as_bytes());
            }
        }
        for k in 0..s.scenes {
            if let Ok(b) = read_capped(&launch_dir.join(format!("scene-{}.png", s.first_scene + k)), CAP) {
                let _ = put(&dir, &format!("scene-{k}.png"), &b);
            }
        }
        let _ = put(&dir, PART_FILE, (serde_json::to_string_pretty(&json!({"schema": "mbench-session-part/1", "launch_folder": name, "part": i + 1, "of": spans.len()})).expect("serialize") + "\n").as_bytes());
        if put(&dir, RECORD_FILE, part_record(rec, s).to_json().as_bytes()).is_ok() {
            made.push(dir);
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_writes_a_scoreable_folder_per_part() {
        let tmp = mbench_testkit::temp();
        let root = tmp.path().to_path_buf();
        let launch = mbench_testkit::mkdir(&root, "director-1797255638489");
        mbench_testkit::put(&launch, "vh/lbench-director.log", "LBDIRECTOR 1\n5 START hook=1 build=1\n6 ARMED records=2 scenes=3 probe=1\n7 GO\n10 SCENE 0 DONE\n20 SCENE 1 DONE\n30 SCENE 2 DONE\n40 END\n");
        mbench_testkit::put(&launch, "vh/ViceHook.log", "hook\n");
        mbench_testkit::put(&launch, "logs/play.log", "play\n");
        mbench_testkit::put(&launch, "scene-2.png", b"png2");
        mbench_testkit::put(&launch, "display.json", r#"{"windows":[{"scene":1},{"scene":2}]}"#);
        let spans = vec![
            PartSpan { pack_id: "a".into(), pack_sha256: [1; 32], first_scene: 0, scenes: 2, unscored: vec![0], stress: vec![], routes: vec![] },
            PartSpan { pack_id: "b".into(), pack_sha256: [2; 32], first_scene: 2, scenes: 1, unscored: vec![], stress: vec![], routes: vec![] },
        ];
        let rec = PackRunRecord::new("a+b", &"0".repeat(64), 1797255638489, Some(0)).with_scene_meta(vec![
            mbench_score::record::SceneMeta { scene: 0, time_min: Some(720), population: None, pair: None, motion: None },
            mbench_score::record::SceneMeta { scene: 2, time_min: Some(1320), population: Some(mbench_score::metrics::CrowdBand::Sterile), pair: None, motion: None },
        ]);
        let made = split(&launch, &rec, &spans);
        assert_eq!(made.len(), 2);
        assert!(launch.join(SESSION_FILE).exists() && !launch.join(RECORD_FILE).exists(), "the launch folder is not a scored run");
        let r1 = PackRunRecord::parse(&std::fs::read_to_string(made[1].join(RECORD_FILE)).unwrap()).expect("parses");
        assert_eq!((r1.pack_id.as_str(), r1.pack_sha256.as_str()), ("b", "02".repeat(32).as_str()));
        assert_eq!(r1.scenes.len(), 1);
        assert_eq!((r1.scenes[0].scene, r1.scenes[0].time_min), (0, Some(1320)), "scene metadata is sliced and renumbered");
        let d1 = std::fs::read_to_string(made[1].join("vh").join("lbench-director.log")).unwrap();
        assert!(d1.contains("30 SCENE 0 DONE") && d1.contains("scenes=1") && !d1.contains("SCENE 1"), "{d1}");
        assert_eq!(std::fs::read(made[1].join("scene-0.png")).unwrap(), b"png2");
        assert!(made[1].join("logs").join("play.log").exists() && made[1].join("vh").join("ViceHook.log").exists());
        let w: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(made[1].join("display.json")).unwrap()).unwrap();
        assert_eq!(w["windows"].as_array().unwrap().len(), 1);
        let r0 = PackRunRecord::parse(&std::fs::read_to_string(made[0].join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(r0.unscored_positions, vec![0]);
        assert_eq!((r0.scenes.len(), r0.scenes[0].scene), (1, 0));
    }
}
