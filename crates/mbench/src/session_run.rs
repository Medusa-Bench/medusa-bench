// SPDX-License-Identifier: GPL-3.0-or-later
//! T5 session mode, host side: after one chained launch, cut the launch's run
//! folder into one run folder per pack. Each part folder holds the launch's
//! logs with the director log sliced to the part's scenes (renumbered from 0),
//! its own `pack-run.json` (the pack's own id and hash, so the comparability
//! key is the one a single-pack launch would give) and `session-part.json`
//! linking it to the launch folder. The launch folder itself keeps the raw
//! logs and a `session.json`; it has no `pack-run.json`, so it is never scored.
//! 0.1.4: both files carry the benchmark's random id, test word and explosions
//! flag ([`mbench_score::session::Tag`]), so the share files of the parts say
//! they are one benchmark. A one-part launcher benchmark gets the same in its
//! run folder's `session-part.json` ([`write_single`]).

use mbench_detect::fsread::read_capped;
use mbench_detect::out;
use mbench_pack::manifest::hex;
use mbench_pack::session::{slice_director_log, slice_windows_json, PartSpan};
use mbench_score::record::{PackRunRecord, FILE as RECORD_FILE};
use mbench_score::session::{part_doc, Tag};
use mbench_vicehook::director_log::{self, HostFacts, DRIVE_CODES, PLAYER_CODES};
use serde_json::json;
use std::path::{Path, PathBuf};

const CAP: u64 = 64 * 1024 * 1024;
/// The launch folder's session index (replaces `pack-run.json` there).
pub const SESSION_FILE: &str = mbench_score::session::SESSION_FILE;
pub const PART_FILE: &str = mbench_score::session::PART_FILE;

/// Codes the director-log analysis derives from one scene's own lines (stalls,
/// budget, timer checks, readbacks, motion, density, drive and player bits).
/// Every other code is about the whole launch.
const SCENE_CODES: [&str; 17] = [
    "DIRECTOR_STALL",
    "WINDOW_STALL",
    "COUNTER_DISAGREE",
    "LONG_FRAMES",
    "DIRECTOR_BUDGET",
    "DIRECTOR_SPIKE",
    "DIRECTOR_DRIFT",
    "WEATHER_UNVERIFIED",
    "CLOCK_PIN_MISMATCH",
    "CLOCK_DRIFT",
    "CAMERA_DEVIATION",
    "TICK_COVERAGE",
    "TICK_COVERAGE_WARN",
    "PATH_EXHAUSTED",
    "DENSITY_TICK_MISSED",
    "DENSITY_TICK_WARN",
    "FIRE_LEFTOVER",
];

fn scene_code(c: &str) -> bool {
    SCENE_CODES.contains(&c) || DRIVE_CODES.contains(&c) || PLAYER_CODES.contains(&c)
}

/// 0.1.3: a part's codes. The launch's codes that come from scenes are kept only
/// when the part's own director log (`part_log`, sliced to its scenes) gives
/// them too; codes about the whole launch stay on every part. Before, every part
/// carried the launch's full list (DIRECTOR_STALL on all five Extended parts).
/// With no readable part log the full list is kept (never fewer notes by
/// accident). The records' codes are notes: the verdict comes from the score.
pub fn part_codes(codes: &[String], part_log: Option<&str>) -> Vec<String> {
    let Some(log) = part_log else { return codes.to_vec() };
    let a = director_log::analyze(Ok(log.as_bytes().to_vec()), Ok(Vec::new()), HostFacts { marker_held: true });
    if a.director.is_none() {
        return codes.to_vec();
    }
    codes.iter().filter(|c| !scene_code(c) || a.codes.contains(&c.as_str())).cloned().collect()
}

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

/// A per-scene picture (`scene-<n>.png`): never copied whole, each part gets its own, renumbered.
fn is_scene_png(name: &str) -> bool {
    name.strip_prefix("scene-").and_then(|n| n.strip_suffix(".png")).is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

fn copy_files(from: &Path, to: &Path, skip: &[&str]) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if skip.contains(&name.as_str()) || is_scene_png(&name) || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if let Ok(b) = read_capped(&e.path(), CAP) {
            let _ = put(to, &name, &b);
        }
    }
}

/// What [`split`] made: the part folders, and a plain note for each part whose
/// scene pictures could not all be written (also kept in its `session-part.json`).
#[derive(Debug, Default)]
pub struct Split {
    pub dirs: Vec<PathBuf>,
    pub notes: Vec<String>,
}

/// 0.1.4: a one-part benchmark's (or one launch of a benchmark run one launch per
/// part) `session-part.json` in its run folder: its place and the benchmark's tag,
/// no launch folder. Best effort; `true` when written.
pub fn write_single(dir: &Path, tag: &Tag, part: u8, of: u8) -> bool {
    put(dir, PART_FILE, (serde_json::to_string_pretty(&part_doc(None, usize::from(part), usize::from(of), Some(tag))).expect("serialize") + "\n").as_bytes()).is_ok()
}

/// Write one folder per part next to `launch_dir` (`<name>-p1`, `-p2`, ...).
/// Best effort like `record_run`: the launch has happened; a part that cannot be
/// written is skipped. Each part holds only its own scenes' pictures, renumbered
/// from 0 like its director log. `tag` is the benchmark's (one id for every part).
pub fn split(launch_dir: &Path, rec: &PackRunRecord, spans: &[PartSpan], tag: &Tag) -> Split {
    let mut made = Split::default();
    let Some(parent) = launch_dir.parent() else { return made };
    let name = launch_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let director = text(&launch_dir.join("vh").join("lbench-director.log"));
    let mut index = json!({
        "schema": mbench_score::session::SESSION_SCHEMA,
        "parts": spans.iter().enumerate().map(|(i, s)| json!({"folder": format!("{name}-p{}", i + 1), "pack_id": s.pack_id, "first_scene": s.first_scene, "scenes": s.scenes})).collect::<Vec<_>>(),
    });
    tag.put(&mut index);
    let _ = put(launch_dir, SESSION_FILE, (serde_json::to_string_pretty(&index).expect("serialize") + "\n").as_bytes());
    for (i, s) in spans.iter().enumerate() {
        let Ok(dir) = out::ensure_dir_in(parent, &format!("{name}-p{}", i + 1)) else { continue };
        // Raw files of the launch (summary, input script, ...), then the per-scene ones sliced.
        copy_files(launch_dir, &dir, &[SESSION_FILE, RECORD_FILE, mbench_score::display::FILE, mbench_score::pm::FILE]);
        for sub in ["logs", "vh"] {
            if let Ok(to) = out::ensure_dir_in(&dir, sub) {
                copy_files(&launch_dir.join(sub), &to, &["lbench-director.log"]);
            }
        }
        let part_log = director.as_deref().map(|d| slice_director_log(d, s.first_scene, s.scenes));
        if let Some(d) = &part_log {
            let _ = put(&dir.join("vh"), "lbench-director.log", d.as_bytes());
        }
        for f in [mbench_score::display::FILE, mbench_score::pm::FILE] {
            if let Some(t) = text(&launch_dir.join(f)).and_then(|t| slice_windows_json(&t, s.first_scene, s.scenes)) {
                let _ = put(&dir, f, t.as_bytes());
            }
        }
        // A scene without a picture in the launch folder has none here either; a picture
        // that is there but cannot be written is a note, never silence.
        let failed: Vec<String> = (0..s.scenes)
            .filter(|k| read_capped(&launch_dir.join(format!("scene-{}.png", s.first_scene + k)), CAP).is_ok_and(|b| put(&dir, &format!("scene-{k}.png"), &b).is_err()))
            .map(|k| (k + 1).to_string())
            .collect();
        let mut part = part_doc(Some(&name), i + 1, spans.len(), Some(tag));
        if !failed.is_empty() {
            let note = format!("Part {} ({}): the picture of scene {} could not be saved in this part's folder, so it has no picture there.", i + 1, s.pack_id, failed.join(", "));
            part["notes"] = json!([note]);
            made.notes.push(note);
        }
        let _ = put(&dir, PART_FILE, (serde_json::to_string_pretty(&part).expect("serialize") + "\n").as_bytes());
        let mut record = part_record(rec, s);
        record.codes = part_codes(&rec.codes, part_log.as_deref());
        if put(&dir, RECORD_FILE, record.to_json().as_bytes()).is_ok() {
            made.dirs.push(dir);
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag() -> Tag {
        Tag { id: "00112233445566778899aabbccddeeff".into(), test: "standard".into(), explosions: false }
    }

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
        let made = split(&launch, &rec, &spans, &tag()).dirs;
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
        assert!(!made[0].join("scene-2.png").exists() && !made[1].join("scene-2.png").exists(), "no part keeps the launch's numbering");
        // 0.1.4: the launch folder and every part carry the benchmark's one id, and each
        // part reads its own place in it.
        let index: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(launch.join(SESSION_FILE)).unwrap()).unwrap();
        assert_eq!(Tag::of(&index), Some(tag()));
        assert_eq!(index["parts"][1]["folder"], "director-1797255638489-p2");
        for (k, d) in made.iter().enumerate() {
            let part: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join(PART_FILE)).unwrap()).unwrap();
            assert_eq!((part["schema"].as_str(), part["launch_folder"].as_str(), Tag::of(&part)), (Some("mbench-session-part/1"), Some("director-1797255638489"), Some(tag())));
            assert_eq!(mbench_score::session::of_dir(d), tag().session(k as u8 + 1, 2));
        }
    }

    /// 0.1.4: a one-part benchmark's run folder gets its place and tag, no launch folder.
    #[test]
    fn a_single_part_benchmark_gets_its_tag() {
        let tmp = mbench_testkit::temp();
        let d = mbench_testkit::mkdir(tmp.path(), "director-1797255638491");
        let t = Tag { test: "explosions".into(), explosions: true, ..tag() };
        assert!(write_single(&d, &t, 1, 1));
        let part: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join(PART_FILE)).unwrap()).unwrap();
        assert!(part.get("launch_folder").is_none());
        assert_eq!(mbench_score::session::of_dir(&d), t.session(1, 1));
        assert!(!write_single(&d, &t, 1, 1), "never replaces the file");
    }

    /// 0.1.3 fault: every part's pack-run.json carried the launch's whole code list
    /// (DIRECTOR_STALL on all five Extended parts). A scene code stays only on the part
    /// whose scenes gave it; a launch code stays on every part.
    #[test]
    fn each_part_carries_only_its_own_scene_codes() {
        let tmp = mbench_testkit::temp();
        let launch = mbench_testkit::mkdir(tmp.path(), "director-1797255638490");
        // Three complete scenes (the director's own line order); a tolerated stall in scene 0.
        let scene = |k: u64| {
            let t = |ms: u64| k * 200_000 + ms;
            let mut v = vec![format!("{} SCENE {k} GATE", t(42)), format!("{} SCENE {k} PIN", t(43)), format!("{} SCENE {k} STREAM", t(44)), format!("{} SCENE {k} TELEPORT", t(2044)), format!("{} READBACK {k} coords 1", t(5000)), format!("{} SCENE {k} STAGE", t(5000))];
            if k == 0 {
                v.push(format!("{} STALL 0 2001", t(6000)));
            }
            v.extend([format!("{} SCENE {k} MEASURE_OPEN", t(68001)), format!("{} SCENE {k} MEASURE_CLOSE", t(128001)), format!("{} WINDOW {k} game_ms=60000 qpc_ms=60001 qpc0_ms={}", t(128001), t(100500)), format!("{} SCENE {k} TEARDOWN", t(128003)), format!("{} TEARDOWN {k} 1", t(128004)), format!("{} SCENE {k} DONE", t(128005))]);
            v
        };
        let mut log = vec!["LBDIRECTOR 1".to_string(), "5 START hook=000600 build=1794606036".into(), "40 ARMED records=60 scenes=3 probe=1".into(), "41 GO".into()];
        for k in 0..3 {
            log.extend(scene(k));
        }
        log.push("700000 END".into());
        mbench_testkit::put(&launch, "vh/lbench-director.log", log.join("\n") + "\n");
        let whole = director_log::analyze(Ok(std::fs::read(launch.join("vh").join("lbench-director.log")).unwrap()), Ok(Vec::new()), HostFacts { marker_held: true });
        assert!(whole.director.is_some() && whole.codes.contains(&"DIRECTOR_STALL"), "fixture: {:?} {:?}", whole.director_log, whole.codes);
        let spans = vec![
            PartSpan { pack_id: "a".into(), pack_sha256: [1; 32], first_scene: 0, scenes: 2, unscored: vec![0], stress: vec![], routes: vec![] },
            PartSpan { pack_id: "b".into(), pack_sha256: [2; 32], first_scene: 2, scenes: 1, unscored: vec![], stress: vec![], routes: vec![] },
        ];
        let rec = PackRunRecord::new("a+b", &"0".repeat(64), 1797255638490, Some(0)).with_codes(&["DIRECTOR_STALL", "PM_NOT_CAPTURED"]);
        let made = split(&launch, &rec, &spans, &tag()).dirs;
        assert_eq!(made.len(), 2);
        let codes = |d: &Path| PackRunRecord::parse(&std::fs::read_to_string(d.join(RECORD_FILE)).unwrap()).unwrap().codes;
        assert_eq!(codes(&made[0]), ["DIRECTOR_STALL", "PM_NOT_CAPTURED"], "the stall was in part 1's scene");
        assert_eq!(codes(&made[1]), ["PM_NOT_CAPTURED"], "part 2 keeps only the launch code");
        // No readable part log: the full list is kept.
        assert_eq!(part_codes(&rec.codes, None), rec.codes);
        assert_eq!(part_codes(&rec.codes, Some("not a director log")), rec.codes);
    }

    /// A three-part launch (3 + 1 + 1 scenes, like the stored session): each part holds only
    /// its own scenes' pictures, renumbered from 0, so its stills are its own scenes'.
    #[test]
    fn split_gives_each_part_its_own_pictures() {
        let tmp = mbench_testkit::temp();
        let root = tmp.path().to_path_buf();
        let launch = mbench_testkit::mkdir(&root, "director-1797555404150");
        mbench_testkit::put(&launch, "vh/lbench-director.log", "LBDIRECTOR 1\n5 START hook=1 build=1\n6 ARMED records=5 scenes=5 probe=1\n7 GO\n10 SCENE 0 DONE\n20 SCENE 1 DONE\n30 SCENE 2 DONE\n40 SCENE 3 DONE\n50 SCENE 4 DONE\n60 END\n");
        // Scene n's picture is a flat grey of level 50 * n, so each still tells its scene.
        let grey = |n: u8| {
            let px: Vec<u8> = (0..8 * 8).flat_map(|_| [50 * n; 3]).collect();
            mbench_sweep::shot::encode_png(&mbench_sweep::shot::Rgb { w: 8, h: 8, px })
        };
        for n in 0..5 {
            mbench_testkit::put(&launch, &format!("scene-{n}.png"), grey(n));
        }
        let span = |id: &str, first: u16, scenes: u16| PartSpan { pack_id: id.into(), pack_sha256: [first as u8; 32], first_scene: first, scenes, unscored: vec![], stress: vec![], routes: vec![] };
        let spans = vec![span("v02", 0, 3), span("v02-drive", 3, 1), span("v02-combat", 4, 1)];
        let rec = PackRunRecord::new("v02+v02-drive+v02-combat", &"0".repeat(64), 1797555404150, Some(0));
        let made = split(&launch, &rec, &spans, &tag());
        assert_eq!(made.dirs.len(), 3);
        assert!(made.notes.is_empty(), "{:?}", made.notes);
        let pictures = |d: &Path| {
            let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_scene_png(n)).map(|n| (n.clone(), std::fs::read(d.join(&n)).unwrap())).collect();
            v.sort();
            v
        };
        let want = |v: &[(u8, u8)]| v.iter().map(|(k, n)| (format!("scene-{k}.png"), grey(*n))).collect::<Vec<_>>();
        assert_eq!(pictures(&made.dirs[0]), want(&[(0, 0), (1, 1), (2, 2)]));
        assert_eq!(pictures(&made.dirs[1]), want(&[(0, 3)]));
        assert_eq!(pictures(&made.dirs[2]), want(&[(0, 4)]));
        // The still values a part's result (and its share file) carries come from its own scenes.
        let lumas = |d: &Path| mbench_score::load::load_run(d, Some(0)).meta.stills.iter().map(|(k, st)| (*k, st.mean_luma.round() as u32)).collect::<Vec<_>>();
        assert_eq!(lumas(&made.dirs[0]), vec![(0, 0), (1, 50), (2, 100)]);
        assert_eq!(lumas(&made.dirs[1]), vec![(0, 150)]);
        assert_eq!(lumas(&made.dirs[2]), vec![(0, 200)]);
    }

    /// A picture that cannot be written (a stale file of the same name in the part
    /// folder) is a recorded note, in `session-part.json` and in what `split` returns.
    #[test]
    fn a_picture_that_cannot_be_written_is_a_note() {
        let tmp = mbench_testkit::temp();
        let root = tmp.path().to_path_buf();
        let launch = mbench_testkit::mkdir(&root, "director-1797555404150");
        mbench_testkit::put(&launch, "vh/lbench-director.log", "LBDIRECTOR 1\n5 START hook=1 build=1\n6 ARMED records=2 scenes=2 probe=1\n7 GO\n10 SCENE 0 DONE\n20 SCENE 1 DONE\n30 END\n");
        mbench_testkit::put(&launch, "scene-0.png", b"a");
        mbench_testkit::put(&launch, "scene-1.png", b"b");
        mbench_testkit::put(&root, "director-1797555404150-p2/scene-0.png", b"stale");
        let span = |id: &str, first: u16| PartSpan { pack_id: id.into(), pack_sha256: [first as u8; 32], first_scene: first, scenes: 1, unscored: vec![], stress: vec![], routes: vec![] };
        let rec = PackRunRecord::new("a+b", &"0".repeat(64), 1797555404150, Some(0));
        let made = split(&launch, &rec, &[span("a", 0), span("b", 1)], &tag());
        assert_eq!(made.dirs.len(), 2, "the part is still made");
        assert_eq!(made.notes.len(), 1, "{:?}", made.notes);
        assert!(made.notes[0].starts_with("Part 2 (b): the picture of scene 1 could not be saved"), "{}", made.notes[0]);
        let part: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(made.dirs[1].join(PART_FILE)).unwrap()).unwrap();
        assert_eq!(part["notes"][0].as_str(), Some(made.notes[0].as_str()));
        let first: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(made.dirs[0].join(PART_FILE)).unwrap()).unwrap();
        assert!(first.get("notes").is_none(), "a part without a failure has no notes");
        assert_eq!(std::fs::read(made.dirs[0].join("scene-0.png")).unwrap(), b"a");
    }
}
