// SPDX-License-Identifier: GPL-3.0-or-later
//! G4: `mbench recover` cleans every interrupted-run leftover, never by a blind
//! delete: the ViceHook/Director files (through `tools\run-test.ps1 -RecoverOnly`,
//! the same recovery as a real run's startup check), the Director plan and PM
//! `.staging-*` folders (moved into the recover folder), and leaked `mbench-*` (and old `lbench-*`)
//! ETW sessions (stopped, nothing else). One plain line per action.
//! Nothing is touched while a test-copy game runs (or cannot be ruled out).

use std::path::{Path, PathBuf};

/// The injectable parts, so tests use temp dirs and fakes.
pub struct Seams<'a> {
    /// `true` = a game runs or cannot be ruled out (fail closed).
    pub game_running: &'a dyn Fn() -> bool,
    /// Plain lines of the vh recovery, or the failure line.
    pub vh_recover: &'a dyn Fn() -> Result<Vec<String>, String>,
    pub list_sessions: &'a dyn Fn() -> Result<Vec<String>, u32>,
    /// F6: is the owner process (the pid in a session name) running? A session
    /// of a living owner is its capture: never stopped, only reported.
    pub owner_alive: &'a dyn Fn(u32) -> bool,
    /// Stop one printable `mbench-*` (or old `lbench-*`) session; the Win32 result.
    pub stop_session: &'a dyn Fn(&str) -> u32,
    /// Move one plain folder to `dest_dir/new_name`; `false` on any failure
    /// (including a cross-volume rename; the caller then tries the store area).
    pub move_dir: &'a dyn Fn(&Path, &Path, &str) -> bool,
}

pub struct Where {
    /// `%LOCALAPPDATA%`.
    pub local_appdata: PathBuf,
    /// Staging folders are moved to `<dest>\<parent>-<name>`.
    pub dest: PathBuf,
}

/// A2a: why a capture session whose owner pid is alive is left: the pid is
/// alive, which may be the owner or an unrelated program with a reused number.
const ETW_LEFT_ALONE: &str = "a running program has the same process number; the next clean-up after that program closes, or after a restart of the PC, removes it";

/// `(lines, all_ok)`.
pub fn recover(w: &Where, s: &Seams) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    if (s.game_running)() {
        lines.push("leftovers: a test-copy game or an mbench run is running (or cannot be ruled out); nothing touched".to_string());
        return (lines, false);
    }
    let mut ok = true;
    match (s.vh_recover)() {
        Ok(l) => lines.extend(l.into_iter().map(|x| format!("vh: {x}"))),
        Err(e) => {
            lines.push(format!("vh: not recovered: {e}"));
            ok = false;
        }
    }
    for parent in ["director\\plan", "pm"] {
        ok &= staging(w, parent, s, &mut lines);
    }
    match (s.list_sessions)() {
        Err(c) => {
            lines.push(format!("etw: session list failed (code {c}); nothing stopped"));
            ok = false;
        }
        Ok(all) => {
            let mut any = false;
            let names = mbench_presentmon::etw::leftovers(all.clone(), None, s.owner_alive);
            for n in all.iter().filter(|n| !names.contains(n)) {
                // A2a: the pid may have been reused by an unrelated program, so the line
                // claims only what is known (no path, no program name).
                lines.push(format!("etw: left session {n} alone: {ETW_LEFT_ALONE}"));
            }
            for n in names {
                let Some(sn) = mbench_presentmon::etw::SessionName::from_listed(&n) else { continue };
                any = true;
                let r = (s.stop_session)(sn.as_str());
                if r == 0 || r == mbench_presentmon::etw::ERR_NOT_FOUND {
                    lines.push(format!("etw: stopped leaked session {}", sn.as_str()));
                } else {
                    lines.push(format!("etw: could not stop session {} (code {r})", sn.as_str()));
                    ok = false;
                }
            }
            if !any {
                lines.push("etw: no leaked mbench session".to_string());
            }
        }
    }
    (lines, ok)
}

/// Move each `.staging-*` folder of `<store>\<label>` into the recover folder
/// under the runs folder (`w.dest`). When that rename fails (the runs folder is
/// on another drive), move it to `<store>\recover\<name>` on the store's own
/// volume instead. Never deletes a folder recursively; reports where it went.
fn staging(w: &Where, label: &str, s: &Seams, lines: &mut Vec<String>) -> bool {
    let store = mbench_detect::config::store_dir(&w.local_appdata);
    let dir = store.join(label.replace('\\', "/"));
    let Ok(rd) = std::fs::read_dir(&dir) else {
        lines.push(format!("staging {label}: none"));
        return true;
    };
    let fallback = store.join("recover");
    let mut ok = true;
    let mut n = 0;
    let mut to_store = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().starts_with(".staging-") {
            continue;
        }
        let p = e.path();
        n += 1;
        let new_name = format!("{}-{}", label.replace('\\', "-"), name.trim_start_matches('.'));
        if (s.move_dir)(&p, &w.dest, &new_name) {
            lines.push(format!("staging {label}: moved {name} to the recover folder"));
        } else if (s.move_dir)(&p, &fallback, &new_name) {
            to_store += 1;
            lines.push(format!("staging {label}: moved {name} to the store recover folder (the runs folder is on another drive or not writable)"));
        } else {
            lines.push(format!("staging {label}: left {name} (not a plain folder, or the move failed)"));
            ok = false;
        }
    }
    if n == 0 {
        lines.push(format!("staging {label}: none"));
    }
    if to_store > 0 {
        lines.push(format!("staging {label}: {to_store} leftover(s) moved to the store recover folder"));
    }
    ok
}

/// G4: production wiring of [`leftovers::recover`].
pub fn run_production() -> Result<(Vec<String>, bool), String> {
    use mbench_sweep::{paths::Paths, spawn};
    let p = Paths::production().map_err(|e| e.detail.clone())?;
    let la = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(std::path::PathBuf::from).ok_or("LOCALAPPDATA is unknown")?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = format!("recover-{secs}");
    let dest = p.runs_dir.join(mbench_sweep::date::today()).join(&name);
    let (root, tool) = (p.test_root.clone(), p.tool.clone());
    // A live pack run or attach capture is kept out by the caller: `mbench recover`
    // runs this under `director_run::recover_when_idle` (saves + sweep lock held).
    let running = || spawn::game_pids(&root, &spawn::game_exe_names()).is_none_or(|v| !v.is_empty());
    let vh = || -> Result<Vec<String>, String> {
        let r = spawn::run_tool(&tool, &["-RecoverOnly".to_string(), "-Name".to_string(), name.clone()], std::time::Duration::from_secs(120)).map_err(|e| e.detail.clone())?;
        match (r.timed_out, r.code) {
            (false, Some(0)) => Ok(vec!["recovery script finished (vh state clean or nothing to do)".to_string()]),
            (true, _) => Err("the recovery script timed out".to_string()),
            (_, c) => Err(format!("the recovery script refused (exit {}); see its message above and run-test.ps1 notes", c.map_or("?".to_string(), |c| c.to_string()))),
        }
    };
    let list = mbench_presentmon::etw::list_mbench;
    let stop = |n: &str| mbench_presentmon::etw::SessionName::from_listed(n).map_or(1, |s| mbench_presentmon::etw::stop(&s));
    let mv = |from: &Path, dest_dir: &Path, name: &str| mbench_detect::out::move_plain_dir(from, dest_dir, name);
    let seams = Seams { game_running: &running, vh_recover: &vh, list_sessions: &list, owner_alive: &mbench_presentmon::etw::owner_alive, stop_session: &stop, move_dir: &mv };
    Ok(recover(&Where { local_appdata: la, dest }, &seams))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn seams<'a>(running: &'a dyn Fn() -> bool, sessions: &'a dyn Fn() -> Result<Vec<String>, u32>, stop: &'a dyn Fn(&str) -> u32, vh: &'a dyn Fn() -> Result<Vec<String>, String>, mv: &'a dyn Fn(&Path, &Path, &str) -> bool) -> Seams<'a> {
        Seams { game_running: running, vh_recover: vh, list_sessions: sessions, owner_alive: &|_| false, stop_session: stop, move_dir: mv }
    }

    fn plain_mv(from: &Path, dest_dir: &Path, name: &str) -> bool {
        mbench_detect::out::move_plain_dir(from, dest_dir, name)
    }

    #[test]
    fn cleans_staging_and_only_mbench_sessions() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        mbench_testkit::put(&la, "mbench/director/plan/.staging-a/plan.lbplan", b"x");
        mbench_testkit::put(&la, "mbench/director/plan/keep.txt", b"k");
        mbench_testkit::put(&la, "mbench/pm/.staging-b/f.csv", b"y");
        let dest = t.path().join("runs").join("recover-1");
        let stopped = RefCell::new(Vec::new());
        let stop = |n: &str| {
            stopped.borrow_mut().push(n.to_string());
            0
        };
        let (lines, ok) = recover(
            &Where { local_appdata: la.clone(), dest: dest.clone() },
            &seams(&|| false, &|| Ok(vec!["lbench-12-0000abcd".into(), "mbench-13-0000abce".into(), "PresentMon_x".into(), "lbench-bad name".into(), "mbench-bad name".into()]), &stop, &|| Ok(vec!["state CLEAN".into()]), &plain_mv),
        );
        assert!(ok, "{lines:?}");
        assert_eq!(*stopped.borrow(), ["lbench-12-0000abcd", "mbench-13-0000abce"]);
        assert!(!la.join("mbench/director/plan/.staging-a").exists() && !la.join("mbench/pm/.staging-b").exists());
        assert!(la.join("mbench/director/plan/keep.txt").exists());
        assert!(dest.join("director-plan-staging-a/plan.lbplan").exists() && dest.join("pm-staging-b/f.csv").exists());
        assert!(lines.iter().any(|l| l == "vh: state CLEAN") && lines.len() == 5, "{lines:?}");
    }

    /// F6: a session whose owner process is running (another run, a test) is
    /// never stopped; only those of gone owners are.
    #[test]
    fn never_stops_a_living_owners_session() {
        let t = mbench_testkit::temp();
        let stopped = RefCell::new(Vec::new());
        let stop = |n: &str| {
            stopped.borrow_mut().push(n.to_string());
            0
        };
        let list = || Ok(vec!["mbench-12-0000abcd".into(), "mbench-13-0000abce".into()]);
        let s = Seams { game_running: &|| false, vh_recover: &|| Ok(vec!["state CLEAN".into()]), list_sessions: &list, owner_alive: &|p| p == 13, stop_session: &stop, move_dir: &plain_mv };
        let (lines, ok) = recover(&Where { local_appdata: t.path().join("la"), dest: t.path().join("d") }, &s);
        assert!(ok, "{lines:?}");
        assert_eq!(*stopped.borrow(), ["mbench-12-0000abcd"]);
        assert!(lines.iter().any(|l| l == "etw: left session mbench-13-0000abce alone: a running program has the same process number; the next clean-up after that program closes, or after a restart of the PC, removes it"), "{lines:?}");
    }

    #[test]
    fn refuses_everything_while_a_game_runs() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        mbench_testkit::put(&la, "mbench/pm/.staging-b/f.csv", b"y");
        let boom = |_: &str| -> u32 { panic!("must not stop") };
        let (lines, ok) = recover(&Where { local_appdata: la.clone(), dest: t.path().join("d") }, &seams(&|| true, &|| panic!("no list"), &boom, &|| panic!("no vh"), &|_, _, _| panic!("no move")));
        assert!(!ok && lines.len() == 1);
        assert!(la.join("mbench/pm/.staging-b").exists());
    }

    #[test]
    fn failures_are_reported_and_do_not_stop_the_rest() {
        let t = mbench_testkit::temp();
        let (lines, ok) = recover(&Where { local_appdata: t.path().join("none"), dest: t.path().join("d") }, &seams(&|| false, &|| Err(5), &|_| 0, &|| Err("FOREIGN".into()), &plain_mv));
        assert!(!ok);
        assert!(lines.iter().any(|l| l.starts_with("vh: not recovered")) && lines.iter().any(|l| l.starts_with("etw: session list failed")) && lines.iter().filter(|l| l.ends_with(": none")).count() == 2, "{lines:?}");
    }

    /// f4: when the runs folder is on another drive (the rename fails), the
    /// leftover is moved to `<store>\recover\<name>` on the store's own volume,
    /// never deleted; recover still succeeds and reports the count.
    #[test]
    fn cross_volume_move_falls_back_to_the_store_recover_folder() {
        let t = mbench_testkit::temp();
        let la = t.path().join("la");
        mbench_testkit::put(&la, "mbench/pm/.staging-b/f.csv", b"y");
        mbench_testkit::put(&la, "mbench/director/plan/.staging-a/plan.lbplan", b"x");
        let dest = t.path().join("external-drive").join("runs").join("recover-1");
        let mv = |from: &Path, dest_dir: &Path, name: &str| {
            if dest_dir == dest.as_path() {
                return false;
            }
            mbench_detect::out::move_plain_dir(from, dest_dir, name)
        };
        let stop = |_: &str| 0;
        let (lines, ok) = recover(&Where { local_appdata: la.clone(), dest: dest.clone() }, &Seams { game_running: &|| false, vh_recover: &|| Ok(vec!["state CLEAN".into()]), list_sessions: &|| Ok(Vec::new()), owner_alive: &|_| false, stop_session: &stop, move_dir: &mv });
        assert!(ok, "{lines:?}");
        let store = mbench_detect::config::store_dir(&la);
        assert!(store.join("recover").join("pm-staging-b").join("f.csv").is_file(), "{lines:?}");
        assert!(store.join("recover").join("director-plan-staging-a").join("plan.lbplan").is_file(), "{lines:?}");
        assert!(!la.join("mbench/pm/.staging-b").exists() && !la.join("mbench/director/plan/.staging-a").exists());
        assert!(!dest.exists(), "nothing was left in the unreachable runs folder");
        assert!(lines.iter().any(|l| l.contains("store recover folder") && l.contains("1 leftover")), "{lines:?}");
        assert_eq!(lines.iter().filter(|l| l.contains("1 leftover(s)")).count(), 2, "{lines:?}");
    }
}
