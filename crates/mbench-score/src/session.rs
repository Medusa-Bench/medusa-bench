// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.4: one benchmark = one run. A benchmark (one press of Start in the launcher,
//! or one `mbench pack run --session` launch) has a random id, a test word and
//! whether its explosions part was included ([`Tag`]). A chained launch keeps them in
//! its launch folder's `session.json` and in every part folder's `session-part.json`
//! (beside the part's place); a launcher benchmark run as one launch per part (or a
//! one-part benchmark such as Explosions only) keeps them in each run folder's
//! `session-part.json`, which then has no launch folder. The keys are additive:
//! older readers ignore them, and files without them still load. The share file's
//! `session` object (`mbench-share/4`) is read from here ([`of_dir`]); a benchmark
//! saved before 0.1.4 gets its id once, for all its parts, in its `session.json`
//! ([`of_dir_or_mint`]).

use crate::share::{session_id_ok, session_test_ok, ShareSession, SESSION_MAX_PARTS};
use mbench_detect::fsread::read_capped;
use serde_json::Value;
use std::path::Path;

/// The launch folder's session index.
pub const SESSION_FILE: &str = "session.json";
/// A part folder's (or a one-part benchmark's) place in its benchmark.
pub const PART_FILE: &str = "session-part.json";
pub const SESSION_SCHEMA: &str = "mbench-session/1";
pub const PART_SCHEMA: &str = "mbench-session-part/1";
/// The additive keys, the same in both files.
pub const KEY_ID: &str = "session_id";
pub const KEY_TEST: &str = "test";
pub const KEY_EXPLOSIONS: &str = "explosions";
const PART_CAP: u64 = 4096;
/// The launcher's History reads `session.json` with the same cap.
const SESSION_CAP: u64 = 16 * 1024;
/// The staged copy while `session.json` gets its id ([`of_dir_or_mint`]).
const STAGE: &str = "session.next.json";

/// What every part of one benchmark shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// 32 lowercase hex characters, random (never derived from a folder, a time or the PC).
    pub id: String,
    /// One of [`crate::share::SESSION_TESTS`].
    pub test: String,
    pub explosions: bool,
}

impl Tag {
    /// A new benchmark with a fresh random id.
    pub fn new(test: &str, explosions: bool) -> Tag {
        Tag { id: crate::share::new_submission_id(), test: test.to_string(), explosions }
    }

    pub fn valid(&self) -> bool {
        session_id_ok(&self.id) && session_test_ok(&self.test)
    }

    /// Add the three keys to a JSON object (`session.json` or `session-part.json`).
    pub fn put(&self, v: &mut Value) {
        if let Some(o) = v.as_object_mut() {
            o.insert(KEY_ID.into(), Value::from(self.id.as_str()));
            o.insert(KEY_TEST.into(), Value::from(self.test.as_str()));
            o.insert(KEY_EXPLOSIONS.into(), Value::from(self.explosions));
        }
    }

    /// The tag a JSON object holds; `None` when a key is missing or not valid.
    pub fn of(v: &Value) -> Option<Tag> {
        let t = Tag { id: v.get(KEY_ID)?.as_str()?.to_string(), test: v.get(KEY_TEST)?.as_str()?.to_string(), explosions: v.get(KEY_EXPLOSIONS)?.as_bool()? };
        t.valid().then_some(t)
    }

    /// The share file's session object for part `part` of `of`; `None` when not valid.
    pub fn session(&self, part: u8, of: u8) -> Option<ShareSession> {
        let s = ShareSession { id: self.id.clone(), test: self.test.clone(), explosions: self.explosions, part, of };
        s.valid().then_some(s)
    }
}

/// A `session-part.json` document: schema, the launch folder (a chained launch's part
/// only), the 1-based place and, when known, the benchmark's tag.
pub fn part_doc(launch_folder: Option<&str>, part: usize, of: usize, tag: Option<&Tag>) -> Value {
    let mut v = serde_json::json!({"schema": PART_SCHEMA, "part": part, "of": of});
    if let Some(l) = launch_folder {
        v["launch_folder"] = Value::from(l);
    }
    if let Some(t) = tag {
        t.put(&mut v);
    }
    v
}

fn read_json(p: &Path, cap: u64) -> Option<Value> {
    let t = String::from_utf8(read_capped(p, cap).ok()?).ok()?;
    let v: Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()?;
    v.is_object().then_some(v)
}

/// The part's place: `1 <= part <= of <= 8`.
fn place(v: &Value) -> Option<(u8, u8)> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).and_then(|x| u8::try_from(x).ok());
    let (part, of) = (n("part")?, n("of")?);
    ((1..=SESSION_MAX_PARTS).contains(&of) && (1..=of).contains(&part)).then_some((part, of))
}

fn session_doc(base: &Path) -> Option<Value> {
    let v = read_json(&base.join(SESSION_FILE), SESSION_CAP)?;
    matches!(v.get("schema").and_then(Value::as_str), Some("mbench-session/1" | "lbench-session/1")).then_some(v)
}

/// The benchmark of a run folder, read only: its `session-part.json` place, with the tag
/// from that file or else from its launch folder's `session.json`. `None` for a run
/// that is not part of a known benchmark (a plain command-line run, a run saved before
/// 0.1.4 whose benchmark has no id yet, a damaged file).
pub fn of_dir(dir: &Path) -> Option<ShareSession> {
    let pv = read_json(&dir.join(PART_FILE), PART_CAP)?;
    let (part, of) = place(&pv)?;
    let tag = Tag::of(&pv).or_else(|| crate::load::launch_dir_of_part(dir).and_then(|b| session_doc(&b)).and_then(|v| Tag::of(&v)))?;
    tag.session(part, of)
}

/// [`of_dir`], and for a part of a chained launch saved before 0.1.4 (no id anywhere):
/// mint one id for the whole benchmark and record it, with the test word and the
/// explosions flag `infer` gives for its declared pack ids, in the launch folder's
/// `session.json` (replaced through a staged copy), so every part reads the same id.
/// Nothing is written when the part file or `session.json` is missing or odd, or when
/// `session.json` does not list exactly `of` parts. 0.1.5: when any listed part's
/// `pack-run.json` says `quick`, the test word is `custom` (a quick run is never a named test).
pub fn of_dir_or_mint(dir: &Path, infer: &dyn Fn(&[String]) -> (String, bool)) -> Option<ShareSession> {
    if let Some(s) = of_dir(dir) {
        return Some(s);
    }
    let pv = read_json(&dir.join(PART_FILE), PART_CAP)?;
    let (_, of) = place(&pv)?;
    if Tag::of(&pv).is_some() {
        return None;
    }
    let base = crate::load::launch_dir_of_part(dir)?;
    let mut v = session_doc(&base)?;
    if v.get(KEY_ID).is_some() || v.get(KEY_TEST).is_some() || v.get(KEY_EXPLOSIONS).is_some() {
        return None;
    }
    let ids: Vec<String> = v.get("parts")?.as_array()?.iter().map(|p| p.get("pack_id").and_then(Value::as_str).map(str::to_string)).collect::<Option<_>>()?;
    if ids.len() != usize::from(of) {
        return None;
    }
    let (test, explosions) = infer(&ids);
    let parent = base.parent()?;
    let quick = v.get("parts")?.as_array()?.iter().filter_map(|p| p.get("folder").and_then(Value::as_str)).any(|f| part_is_quick(&parent.join(f)));
    let test = if session_test_ok(&test) && !quick { test } else { "custom".to_string() };
    Tag::new(&test, explosions).put(&mut v);
    let bytes = serde_json::to_string_pretty(&v).ok()? + "\n";
    if bytes.len() as u64 > SESSION_CAP {
        return None;
    }
    mbench_detect::out::replace_loose_file_in(&base, SESSION_FILE, STAGE, bytes.as_bytes()).ok()?;
    of_dir(dir)
}

/// A part folder whose `pack-run.json` records a quick run (a plain folder name only).
fn part_is_quick(dir: &Path) -> bool {
    let name_ok = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.is_empty() && n.len() <= 48 && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
    name_ok
        && read_capped(&dir.join(crate::record::FILE), 4 * 1024 * 1024).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| crate::record::PackRunRecord::parse(&t)).is_some_and(|r| r.quick == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn tag() -> Tag {
        Tag { id: ID.into(), test: "standard".into(), explosions: true }
    }

    fn infer(ids: &[String]) -> (String, bool) {
        (if ids == ["v02", "v02-drive"] { "standard" } else { "custom" }.to_string(), ids.iter().any(|i| i.contains("explosions")))
    }

    #[test]
    fn tag_round_trips_and_refuses_bad_values() {
        let mut v = part_doc(Some("director-1"), 2, 3, Some(&tag()));
        assert_eq!(Tag::of(&v), Some(tag()));
        assert_eq!(place(&v), Some((2, 3)));
        assert_eq!(v["launch_folder"], "director-1");
        assert!(Tag::new("night", false).valid() && Tag::new("night", false).id != Tag::new("night", false).id, "fresh random ids");
        for (k, bad) in [(KEY_ID, Value::from("0123456789ABCDEF0123456789ABCDEF")), (KEY_ID, Value::from("abc")), (KEY_TEST, Value::from("full")), (KEY_EXPLOSIONS, Value::from("yes")), (KEY_ID, Value::from(1))] {
            let mut w = v.clone();
            w[k] = bad;
            assert_eq!(Tag::of(&w), None, "{k}");
        }
        for (part, of) in [(0, 1), (2, 1), (1, 9), (1, 0)] {
            v["part"] = Value::from(part);
            v["of"] = Value::from(of);
            assert_eq!(place(&v), None, "{part} of {of}");
        }
        assert!(part_doc(None, 1, 1, None).get("launch_folder").is_none() && Tag::of(&part_doc(None, 1, 1, None)).is_none());
        assert_eq!(tag().session(9, 9), None);
    }

    /// A chained launch's part reads the tag from its own file, else from the launch folder.
    #[test]
    fn a_part_reads_its_benchmark() {
        let t = tk::temp();
        let r = t.path();
        tk::put(r, "director-7/session.json", format!(r#"{{"schema":"mbench-session/1","parts":[{{"folder":"director-7-p1","pack_id":"v02"}},{{"folder":"director-7-p2","pack_id":"v02-drive"}}],"session_id":"{ID}","test":"standard","explosions":false}}"#));
        tk::put(r, "director-7-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-7","part":1,"of":2}"#);
        let s = of_dir(&r.join("director-7-p1")).expect("from the launch folder");
        assert_eq!((s.id.as_str(), s.test.as_str(), s.explosions, s.part, s.of), (ID, "standard", false, 1, 2));
        // The part's own tag wins (a one-part benchmark has only that).
        tk::put(r, "single/session-part.json", serde_json::to_string(&part_doc(None, 1, 1, Some(&tag()))).unwrap());
        assert_eq!(of_dir(&r.join("single")), tag().session(1, 1));
        // No part file, or one with no tag and no launch folder: no benchmark.
        tk::mkdir(r, "plain");
        assert_eq!(of_dir(&r.join("plain")), None);
        tk::put(r, "old/session-part.json", r#"{"launch_folder":"director-1000","part":1}"#);
        assert_eq!(of_dir(&r.join("old")), None);
    }

    /// A benchmark saved before 0.1.4: one id is minted once, in `session.json`, and every
    /// part reads that same id; the old keys and parts stay as they were.
    #[test]
    fn an_old_benchmark_gets_one_id_for_all_its_parts() {
        let t = tk::temp();
        let r = t.path();
        let old = r#"{"schema": "mbench-session/1", "parts": [{"folder": "director-9-p1", "pack_id": "v02", "first_scene": 0, "scenes": 3}, {"folder": "director-9-p2", "pack_id": "v02-drive", "first_scene": 3, "scenes": 1}]}"#;
        tk::put(r, "director-9/session.json", old);
        for k in 1..=2 {
            tk::put(r, &format!("director-9-p{k}/session-part.json"), format!(r#"{{"schema":"mbench-session-part/1","launch_folder":"director-9","part":{k},"of":2}}"#));
        }
        assert_eq!(of_dir(&r.join("director-9-p2")), None, "no id yet");
        let s2 = of_dir_or_mint(&r.join("director-9-p2"), &infer).expect("minted");
        let s1 = of_dir_or_mint(&r.join("director-9-p1"), &infer).expect("read");
        assert_eq!((s1.id.clone(), s1.part, s2.part, s1.test.as_str(), s1.explosions), (s2.id.clone(), 1, 2, "standard", false));
        assert!(session_id_ok(&s1.id));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(r.join("director-9").join(SESSION_FILE)).unwrap()).unwrap();
        assert_eq!(v["session_id"], s1.id.as_str());
        assert_eq!(v["parts"], serde_json::from_str::<Value>(old).unwrap()["parts"], "the parts list is kept");
        assert!(!r.join("director-9").join(STAGE).exists());
        // Asking again changes nothing.
        let before = std::fs::read(r.join("director-9").join(SESSION_FILE)).unwrap();
        assert_eq!(of_dir_or_mint(&r.join("director-9-p1"), &infer), Some(s1));
        assert_eq!(std::fs::read(r.join("director-9").join(SESSION_FILE)).unwrap(), before);
    }

    #[test]
    fn nothing_is_minted_for_odd_or_missing_files() {
        let t = tk::temp();
        let r = t.path();
        // The part count does not match the part's `of`.
        tk::put(r, "director-5/session.json", r#"{"schema":"mbench-session/1","parts":[{"folder":"director-5-p1","pack_id":"v02"}]}"#);
        tk::put(r, "director-5-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-5","part":1,"of":2}"#);
        // An unknown schema.
        tk::put(r, "director-6/session.json", r#"{"schema":"other/1","parts":[{"folder":"director-6-p1","pack_id":"v02"}]}"#);
        tk::put(r, "director-6-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-6","part":1,"of":1}"#);
        // The launch folder is gone.
        tk::put(r, "director-8-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-8","part":1,"of":1}"#);
        // A plain run.
        tk::mkdir(r, "plain");
        for d in ["director-5-p1", "director-6-p1", "director-8-p1", "plain"] {
            assert_eq!(of_dir_or_mint(&r.join(d), &infer), None, "{d}");
        }
        assert!(!std::fs::read_to_string(r.join("director-5").join(SESSION_FILE)).unwrap().contains(KEY_ID));
        assert!(!std::fs::read_to_string(r.join("director-6").join(SESSION_FILE)).unwrap().contains(KEY_ID));
        // 0.1.5: a quick part makes the whole old benchmark custom, whatever its part list.
        tk::put(r, "director-3/session.json", r#"{"schema":"mbench-session/1","parts":[{"folder":"director-3-p1","pack_id":"v02"},{"folder":"director-3-p2","pack_id":"v02-drive"}]}"#);
        tk::put(r, "director-3-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-3","part":1,"of":2}"#);
        tk::put(r, "director-3-p2/pack-run.json", crate::record::PackRunRecord::new("v02-drive", &"a".repeat(64), 3, Some(0)).with_quick(true).to_json());
        assert_eq!(of_dir_or_mint(&r.join("director-3-p1"), &infer).map(|s| s.test), Some("custom".to_string()));
        // An unknown inferred test word is recorded as custom.
        tk::put(r, "director-4/session.json", r#"{"schema":"mbench-session/1","parts":[{"folder":"director-4-p1","pack_id":"x"}]}"#);
        tk::put(r, "director-4-p1/session-part.json", r#"{"schema":"mbench-session-part/1","launch_folder":"director-4","part":1,"of":1}"#);
        let s = of_dir_or_mint(&r.join("director-4-p1"), &|_: &[String]| ("full".to_string(), true)).unwrap();
        assert_eq!((s.test.as_str(), s.explosions), ("custom", true));
    }
}
