// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher profile id of a run when the launcher did not name itself
//! (`MBENCH_LAUNCHER` unset): the runtime family plus the build channel in the
//! version, against the launcher profiles. The same rule and the same data as the
//! website (`site/public/launcher-id.js`, step 2 of `resolveLauncherId`; its data
//! is generated from this file), so a result file carries the id the site shows.

use serde_json::Value;

/// The launcher profiles (`crates/mbench-runtime/profiles/launchers.json`).
const LAUNCHERS_JSON: &str = include_str!("../../mbench-runtime/profiles/launchers.json");

fn low(s: &str) -> String {
    s.trim().to_lowercase()
}

fn strs(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(low).collect()).unwrap_or_default()
}

/// The profile id for `family` and `version`, or `None` when the family names no
/// profile or the result stays ambiguous. A build channel in the version (`amd` in
/// `v1.3.1-amd-rc.3`) picks the one profile with that channel; without one, the
/// profile whose id is the family, else the one launchable profile without a channel.
pub fn from_family(family: Option<&str>, version: Option<&str>) -> Option<String> {
    let fam = low(family?);
    if fam.is_empty() {
        return None;
    }
    let doc: Value = serde_json::from_str(LAUNCHERS_JSON).ok()?;
    let id = |p: &Value| p.get("id").and_then(Value::as_str).map(str::to_string);
    let cands: Vec<&Value> = doc.get("profiles")?.as_array()?.iter().filter(|p| id(p).map(|i| low(&i)).into_iter().chain(strs(p, "launcher_names")).chain(strs(p, "exe_stems")).any(|n| n == fam)).collect();
    let toks: Vec<String> = low(version.unwrap_or("")).split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_string).collect();
    let by_channel: Vec<&&Value> = cands.iter().filter(|p| strs(p, "build_channels").iter().any(|c| toks.contains(c))).collect();
    match by_channel.len() {
        1 => id(by_channel[0]),
        0 => {
            let plain = |p: &&&Value| strs(p, "build_channels").is_empty();
            if let Some(p) = cands.iter().filter(|p| plain(p)).find(|p| id(p).is_some_and(|i| low(&i) == fam)) {
                return id(p);
            }
            let launchable: Vec<&&Value> = cands.iter().filter(|p| plain(p) && p.get("launch").and_then(Value::as_str).is_some_and(|l| !l.is_empty() && l != "detect")).collect();
            (launchable.len() == 1).then(|| id(launchable[0])).flatten()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_and_channel_give_the_sites_id() {
        // site/tests/launcher-id.test.ts: larp + v1.3.1-amd-rc.3 -> larp-amd; larp without a channel -> larpcity.
        assert_eq!(from_family(Some("larp"), Some("v1.3.1-amd-rc.3")).as_deref(), Some("larp-amd"));
        assert_eq!(from_family(Some("larp"), Some("v1.3.1")).as_deref(), Some("larpcity"));
        assert_eq!(from_family(Some("LARP"), None).as_deref(), Some("larpcity"));
        assert_eq!(from_family(Some("vodka"), Some("2.0")).as_deref(), Some("vodka"));
    }

    #[test]
    fn an_unknown_family_stays_unnamed() {
        assert_eq!(from_family(Some("no-such-runtime"), Some("v1.3.1-amd-rc.3")), None);
        assert_eq!(from_family(Some(""), Some("v1")), None);
        assert_eq!(from_family(None, Some("v1.3.1-amd-rc.3")), None);
    }
}
