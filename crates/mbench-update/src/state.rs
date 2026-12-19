// SPDX-License-Identifier: GPL-3.0-or-later
//! Requirement 2, anti-rollback: the record `<store>\update\state.json` in the
//! user store (`%LOCALAPPDATA%\mbench`):
//!
//! ```json
//! {"schema":"mbench-update-state/1","seen_sequence":5,"installed":{"<install key>":5}}
//! ```
//!
//! * `seen_sequence`: the highest `sequence` of any correctly signed manifest
//!   this account has seen. A manifest with a lower sequence is refused (an
//!   old signed manifest replayed by the server or a network attacker).
//! * `installed[<install key>]`: the sequence of the update last installed
//!   into that install folder (key: first 16 hex digits of SHA-256 of the
//!   folder's comparison form). An update whose sequence is not greater is
//!   refused.
//!
//! The version must also be newer than the running build. A record that
//! cannot be read fails closed (no update) with a plain sentence.
//!
//! The same folder holds `last-apply.txt`, the helper's one-line result for
//! the launcher (`OK <version>` or `REFUSED <CODE>: <sentence>`).

use crate::manifest::Manifest;
use crate::{refuse, Refusal};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "mbench-update-state/1";
pub const STATE_NAME: &str = "state.json";
pub const RESULT_NAME: &str = "last-apply.txt";
/// The record folder's name inside the store.
pub const RECORD_DIR: &str = "update";
const STATE_MAX: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub seen: u64,
    pub installed: BTreeMap<String, u64>,
}

/// `<store>\update` for a `%LOCALAPPDATA%`.
pub fn record_dir(local_appdata: &Path) -> PathBuf {
    mbench_detect::config::store_dir(local_appdata).join(RECORD_DIR)
}

/// The key of one install folder in the record.
pub fn install_key(root: &Path) -> String {
    let form = mbench_detect::paths::cmp_form(&root.to_string_lossy());
    crate::hex(&crate::sha256(form.as_bytes())[..8])
}

fn state_bad<T>() -> Result<T, Refusal> {
    refuse("UPDATE_STATE_INVALID", "The update record in your user data folder (mbench\\update\\state.json) cannot be read, so no update is installed. Delete that file to reset it.")
}

pub fn parse(bytes: &[u8]) -> Result<State, Refusal> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return state_bad() };
    let Some(o) = v.as_object() else { return state_bad() };
    if o.keys().any(|k| !["schema", "seen_sequence", "installed"].contains(&k.as_str())) || o.get("schema").and_then(|s| s.as_str()) != Some(SCHEMA) {
        return state_bad();
    }
    let Some(seen) = o.get("seen_sequence").and_then(|s| s.as_u64()) else { return state_bad() };
    let mut installed = BTreeMap::new();
    let Some(map) = o.get("installed").and_then(|s| s.as_object()) else { return state_bad() };
    if map.len() > 256 {
        return state_bad();
    }
    for (k, val) in map {
        let Some(n) = val.as_u64() else { return state_bad() };
        if k.len() != 16 || !k.bytes().all(|b| b.is_ascii_hexdigit()) {
            return state_bad();
        }
        installed.insert(k.clone(), n);
    }
    Ok(State { seen, installed })
}

pub fn to_bytes(s: &State) -> Vec<u8> {
    let installed: serde_json::Map<String, serde_json::Value> = s.installed.iter().map(|(k, v)| (k.clone(), (*v).into())).collect();
    let v = serde_json::json!({"schema": SCHEMA, "seen_sequence": s.seen, "installed": installed});
    let mut b = serde_json::to_vec(&v).unwrap_or_default();
    b.push(b'\n');
    b
}

/// Read the record in `dir` (`<store>\update`). Missing = empty record.
pub fn load(dir: &Path) -> Result<State, Refusal> {
    let p = dir.join(STATE_NAME);
    if !mbench_detect::fsread::exists_nofollow(&p) {
        return Ok(State::default());
    }
    match mbench_detect::fsread::read_capped(&p, STATE_MAX) {
        Ok(b) => parse(&b),
        Err(_) => state_bad(),
    }
}

/// Write the record into `dir`, creating the folder (and the store) when missing.
pub fn save(dir: &Path, s: &State) -> Result<(), Refusal> {
    let fail = || Refusal::new("UPDATE_STATE_INVALID", "The update record in your user data folder could not be saved.");
    if let Some(store) = dir.parent() {
        crate::write::ensure_dir(store).map_err(|_| fail())?;
    }
    crate::write::ensure_dir(dir).map_err(|_| fail())?;
    crate::write::put_atomic(&dir.join(STATE_NAME), &to_bytes(s)).map_err(|_| fail())
}

/// A correctly signed manifest was seen: refuse one older than the highest
/// sequence seen before.
pub fn check_seen(s: &State, m: &Manifest) -> Result<(), Refusal> {
    if m.sequence < s.seen {
        return refuse("UPDATE_ROLLBACK", "The update information is older than one this PC already received, so it was not used.");
    }
    Ok(())
}

/// Requirement 2 for installing into `root`: the sequence must be greater
/// than the last one installed there, and the version newer than the running
/// build.
pub fn check_install(s: &State, m: &Manifest, root: &Path, running_version: &str) -> Result<(), Refusal> {
    check_sequence(s, m, root)?;
    if !crate::version::is_newer(&m.version, running_version) {
        return refuse("UPDATE_NOT_NEWER", "This update is not newer than the running version, so it was not installed.");
    }
    Ok(())
}

/// The sequence half of [`check_install`] (the switch helper: the launcher
/// already compared the version with the running build).
pub fn check_sequence(s: &State, m: &Manifest, root: &Path) -> Result<(), Refusal> {
    check_seen(s, m)?;
    if s.installed.get(&install_key(root)).is_some_and(|n| m.sequence <= *n) {
        return refuse("UPDATE_ROLLBACK", "This update is not newer than the one already installed in this folder, so it was not installed.");
    }
    Ok(())
}

/// Note a seen sequence (never lowers it).
pub fn note_seen(s: &mut State, m: &Manifest) {
    s.seen = s.seen.max(m.sequence);
}

/// Note an installed sequence for `root`.
pub fn note_installed(s: &mut State, m: &Manifest, root: &Path) {
    note_seen(s, m);
    s.installed.insert(install_key(root), m.sequence);
}

/// Write the helper's one-line result for the launcher.
pub fn put_result(dir: &Path, line: &str) -> bool {
    let store_ok = dir.parent().is_none_or(|s| crate::write::ensure_dir(s).is_ok());
    store_ok && crate::write::ensure_dir(dir).is_ok() && crate::write::put_atomic(&dir.join(RESULT_NAME), format!("{line}\n").as_bytes()).is_ok()
}

/// The helper's last result, read and then deleted (shown once).
pub fn take_result(dir: &Path) -> Option<String> {
    let p = dir.join(RESULT_NAME);
    let b = mbench_detect::fsread::read_capped(&p, 4096).ok()?;
    let _ = crate::write::drop_file(&p);
    let s: String = String::from_utf8_lossy(&b).lines().next()?.chars().filter(|c| (' '..='~').contains(c)).take(300).collect();
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn m(seq: u64, version: &str) -> Manifest {
        let v = crate::manifest::tests::sample_json(seq, version);
        crate::manifest::parse(serde_json::to_string(&v).unwrap().as_bytes()).unwrap()
    }

    #[test]
    fn rollback_refusals() {
        let root = Path::new(r"C:\Games\MedusaBench");
        let mut s = State::default();
        assert!(check_install(&s, &m(1, "0.1.2"), root, "0.1.1").is_ok());
        // Not newer than the running version.
        assert_eq!(check_install(&s, &m(1, "0.1.1"), root, "0.1.1").unwrap_err().code, "UPDATE_NOT_NEWER");
        assert_eq!(check_install(&s, &m(1, "0.1.0"), root, "0.1.1").unwrap_err().code, "UPDATE_NOT_NEWER");
        // A higher sequence was seen: an older manifest is refused, the same one is fine.
        note_seen(&mut s, &m(5, "0.1.2"));
        assert_eq!(check_seen(&s, &m(4, "0.1.9")).unwrap_err().code, "UPDATE_ROLLBACK");
        assert!(check_seen(&s, &m(5, "0.1.2")).is_ok());
        note_seen(&mut s, &m(3, "0.1.0"));
        assert_eq!(s.seen, 5, "never lowered");
        // Installed into this folder: the same or a lower sequence is refused,
        // even with a version that looks newer.
        note_installed(&mut s, &m(5, "0.1.2"), root);
        assert_eq!(check_install(&s, &m(5, "0.1.3"), root, "0.1.1").unwrap_err().code, "UPDATE_ROLLBACK");
        assert!(check_install(&s, &m(6, "0.1.3"), root, "0.1.2").is_ok());
        // The key is per folder and case-insensitive.
        assert_eq!(install_key(Path::new(r"c:\games\medusabench\")), install_key(root));
        assert!(check_install(&s, &m(5, "0.1.3"), Path::new(r"D:\Other"), "0.1.1").is_ok());
    }

    #[test]
    fn record_round_trip_and_fail_closed() {
        let t = tk::temp();
        let dir = t.path().join("mbench").join(RECORD_DIR);
        assert_eq!(load(&dir).unwrap(), State::default());
        let mut s = State::default();
        note_installed(&mut s, &m(7, "0.1.2"), Path::new(r"C:\x"));
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir).unwrap(), s);
        tk::overwrite(&dir.join(STATE_NAME), "{not json");
        assert_eq!(load(&dir).unwrap_err().code, "UPDATE_STATE_INVALID");
        assert!(parse(br#"{"schema":"mbench-update-state/1","seen_sequence":1,"installed":{"zz":1}}"#).is_err());
        assert!(parse(br#"{"schema":"mbench-update-state/1","seen_sequence":-1,"installed":{}}"#).is_err());
        assert!(parse(br#"{"schema":"other","seen_sequence":1,"installed":{}}"#).is_err());
        assert!(put_result(&dir, "OK 0.1.2"));
        assert_eq!(take_result(&dir).as_deref(), Some("OK 0.1.2"));
        assert_eq!(take_result(&dir), None, "shown once");
    }
}
