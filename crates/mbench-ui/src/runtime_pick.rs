// SPDX-License-Identifier: GPL-3.0-or-later
//! N14: the "Run with" picker model. Pure logic (no drawing, so it does not
//! conflict with the launcher restyle): the list of detected runtimes with a
//! status label, the selected one, and cycling. The widget only paints
//! `label()` and calls `cycle()` on click.

use mbench_detect::runtimes::{LaunchBlock, RuntimeInfo};
use mbench_runtime::exe_pins::ExePin;
use std::path::Path;

/// What the selected runtime means for a run (one predicate for every launcher screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The benchmark copy / default path: no `--runtime` is passed.
    BenchCopy,
    /// A launchable runner forwarded with `--runtime`.
    Runner,
    /// Not usable as a run target; the plain note says why.
    Blocked(&'static str),
}

/// The role of `r` for the launcher: a forwarded runner must be a portable, pinned
/// `launch == "run"` profile outside the main install and the play install; a direct
/// install is never forwarded (it is copy material, not a runner); a benchmark copy
/// uses the default path (no `--runtime`).
pub fn role(r: &RuntimeInfo, bench_root: &Path, play_install: Option<&Path>, pins: &[ExePin]) -> Role {
    if detect_only(r) {
        return Role::Blocked(LaunchBlock::DetectOnly.plain());
    }
    let src = source_of(r, bench_root);
    let runnerish = r.launch == "run" || src == Source::Runner;
    if runnerish {
        if let Err(b) = mbench_detect::runtimes::runner_block(r, pins) {
            return Role::Blocked(b.plain());
        }
        let exe_s = r.exe.to_string_lossy();
        let data_s = r.data_root.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        if mbench_sweep::paths::is_main_overlap(&exe_s) || (!data_s.is_empty() && mbench_sweep::paths::is_main_overlap(&data_s)) {
            return Role::Blocked("Runner is inside the main install - not launchable");
        }
        if let Some(pi) = play_install {
            let ps = pi.to_string_lossy();
            let overlaps = |p: &str| mbench_sweep::paths::is_under_or_eq(p, &ps) || mbench_sweep::paths::is_under_or_eq(&ps, p);
            if overlaps(&exe_s) || (!data_s.is_empty() && overlaps(&data_s)) {
                return Role::Blocked("Runner is inside your game install - not launchable");
            }
        }
        return Role::Runner;
    }
    if src == Source::BenchCopy {
        Role::BenchCopy
    } else {
        Role::Blocked(LaunchBlock::NotRunner.plain())
    }
}

/// The blocking note for a runner that cannot be started (None when it can be).
pub fn runner_block_note(r: &RuntimeInfo, bench_root: &Path, play_install: Option<&Path>, pins: &[ExePin]) -> Option<&'static str> {
    if r.launch != "run" && source_of(r, bench_root) != Source::Runner {
        return None;
    }
    match role(r, bench_root, play_install, pins) {
        Role::Blocked(n) => Some(n),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuntimePicker {
    pub items: Vec<RuntimeInfo>,
    pub selected: usize,
}

/// True for a fork profile that is detected only: this launcher can list it
/// and show where it is, but it has no verified launch path yet (`launch ==
/// "detect"`). Never selectable as the runtime for a run.
pub fn detect_only(r: &RuntimeInfo) -> bool {
    r.launch == "detect"
}

/// A `launch == "run"` runner has its data folder beside the exe (the portable layout).
fn portable_runner(r: &RuntimeInfo) -> bool {
    r.launch == "run" && r.data_root.as_deref().is_some_and(|d| r.exe.parent().is_some_and(|p| d.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())))
}

/// A runtime this launcher may start a run with: the shared [`role`] predicate
/// (detect-only, non-portable, unpinned, unreadable, main/play-install blocked
/// rows and direct installs are all refused consistently with Start).
pub fn launchable(r: &RuntimeInfo, bench_root: &Path, play_install: Option<&Path>, pins: &[ExePin]) -> bool {
    matches!(role(r, bench_root, play_install, pins), Role::Runner | Role::BenchCopy)
}

/// The plain row note for a detect-only profile (None for launchable ones).
pub fn row_note(r: &RuntimeInfo) -> Option<&'static str> {
    detect_only(r).then_some("Detected - not launchable with this launcher")
}

impl RuntimePicker {
    pub fn new(items: Vec<RuntimeInfo>) -> Self {
        RuntimePicker { items, selected: 0 }
    }

    /// The text shown in the picker: `Run with: VODKA 0.7.3 (untested)`; a
    /// detect-only profile says plainly that it cannot be launched.
    pub fn label(&self) -> String {
        match self.items.get(self.selected) {
            Some(r) if detect_only(r) => format!("Run with: {} {} ({}, detect only - not launchable)", r.display, r.version.as_deref().unwrap_or("version unknown"), r.status),
            Some(r) if r.launch == "run" && !portable_runner(r) => format!("Run with: {} {} ({}, not launchable: no portable data folder)", r.display, r.version.as_deref().unwrap_or("version unknown"), r.status),
            Some(r) => format!("Run with: {} {} ({})", r.display, r.version.as_deref().unwrap_or("version unknown"), r.status),
            None => "Run with: no runtime found".into(),
        }
    }

    /// Next launchable runtime (wraps, skipping detect-only and blocked rows
    /// by the shared role predicate); no-op for an empty list or when nothing
    /// is launchable.
    pub fn cycle(&mut self, bench_root: &Path, play_install: Option<&Path>, pins: &[ExePin]) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        let ok = |r: &RuntimeInfo| launchable(r, bench_root, play_install, pins);
        // Nothing is selected yet (usize::MAX after apply_state): start at the
        // first launchable row instead of adding to the sentinel.
        if self.selected >= n {
            if let Some(i) = self.items.iter().position(ok) {
                self.selected = i;
            }
            return;
        }
        for step in 1..=n {
            let i = (self.selected + step) % n;
            if ok(&self.items[i]) {
                self.selected = i;
                return;
            }
        }
    }

    /// Select the launchable entry whose exe is `exe` (case-insensitive); no
    /// change when none is (a detect-only or blocked row is never selected).
    pub fn select_exe(&mut self, exe: &std::path::Path, bench_root: &Path, play_install: Option<&Path>, pins: &[ExePin]) {
        if let Some(i) = self.items.iter().position(|r| launchable(r, bench_root, play_install, pins) && r.exe.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy())) {
            self.selected = i;
        }
    }

    pub fn current(&self) -> Option<&RuntimeInfo> {
        self.items.get(self.selected)
    }
}

/// What a detected runtime is, for the first-time setup list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A larp package the player can copy from.
    Install,
    /// A benchmark copy (the developer's, or one mbench made): nothing to copy.
    BenchCopy,
    /// A runner folder with no larp program files (VODKA): it cannot be copied.
    Runner,
}

/// The folder that holds the game for a runner exe: the package folder for `...\bin\larp.exe`, else the exe's folder.
pub fn root_of(exe: &std::path::Path) -> std::path::PathBuf {
    let dir = exe.parent().unwrap_or(exe);
    if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
        dir.parent().unwrap_or(dir).to_path_buf()
    } else {
        dir.to_path_buf()
    }
}

/// Classify one runtime against the configured benchmark copy folder.
pub fn source_of(r: &RuntimeInfo, bench_root: &std::path::Path) -> Source {
    use mbench_detect::config;
    let root = root_of(&r.exe);
    if config::read_marker(&root).is_some() || !config::disjoint(&root, bench_root) {
        Source::BenchCopy
    } else if mbench_detect::scan::is_package(&root) {
        Source::Install
    } else {
        Source::Runner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn rt(id: &str, status: &str) -> RuntimeInfo {
        RuntimeInfo { id: id.into(), display: id.to_uppercase(), exe: PathBuf::from("x.exe"), version: None, game_build: None, status: status.into(), launch: "direct".into(), mods_dir: PathBuf::from("mods"), portable: false, data_root: None, vicehook: "untested".into() }
    }

    #[test]
    fn setup_list_names_installs_copies_and_runners() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let mk = |rel: &str| {
            tk::put(t.path(), &format!(r"{rel}\bin\larp.exe"), b"MZ");
            tk::put(t.path(), &format!(r"{rel}\BUILD.txt"), "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
            t.path().join(rel).join("bin").join("larp.exe")
        };
        let (a, b, c) = (mk("a\\Larp"), mk("b\\Larp"), mk("c\\Larp"));
        tk::put(t.path(), r"vodka-test\vodka.exe", b"MZ");
        tk::put(t.path(), r"vodka-test\vodka-portable.txt", b"");
        let v = t.path().join("vodka-test").join("vodka.exe");
        let bench = t.path().join("b").join("Larp");
        let at = |exe: &std::path::Path| RuntimeInfo { exe: exe.to_path_buf(), ..rt("larp", "untested") };
        assert_eq!(source_of(&at(&a), &bench), Source::Install);
        assert_eq!(source_of(&at(&c), &bench), Source::Install);
        assert_eq!(source_of(&at(&b), &bench), Source::BenchCopy);
        assert_eq!(source_of(&at(&v), &bench), Source::Runner);
        assert_eq!(root_of(&a), t.path().join("a").join("Larp"));
        assert_eq!(root_of(&v), t.path().join("vodka-test"));
    }

    fn marked_copy(root: &std::path::Path, rel: &str) -> (RuntimeInfo, PathBuf) {
        let dir = mbench_testkit::mkdir(root, rel);
        mbench_testkit::put(&dir, r"bin\larp.exe", b"MZ-larp");
        mbench_testkit::put(&dir, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
        mbench_testkit::put(&dir, mbench_detect::config::MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{}"}}"#, "a".repeat(32)));
        let info = RuntimeInfo { exe: dir.join(r"bin\larp.exe"), data_root: Some(dir.clone()), ..rt("larpcity", "supported") };
        (info, dir)
    }

    fn pinned_runner(root: &std::path::Path, rel: &str, bytes: &[u8]) -> (RuntimeInfo, ExePin) {
        let dir = mbench_testkit::mkdir(root, rel);
        let exe = mbench_testkit::put(&dir, "vodka.exe", bytes);
        mbench_testkit::put(&dir, "vodka-portable.txt", b"");
        mbench_testkit::mkdir(&dir, "data");
        let pin = pin_for(&exe, "vodka");
        let info = RuntimeInfo { exe, portable: true, data_root: Some(dir), ..rt("vodka", "untested") };
        (info, pin)
    }

    #[test]
    fn label_and_cycle() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let (a, a_dir) = marked_copy(t.path(), "Bench A");
        let (b, _b_dir) = marked_copy(t.path(), "Bench B");
        let mut p = RuntimePicker::new(vec![a.clone(), b.clone()]);
        assert_eq!(p.label(), "Run with: LARPCITY version unknown (supported)");
        p.cycle(&a_dir, None, &[]);
        assert_eq!(p.current().unwrap().exe, b.exe);
        p.cycle(&a_dir, None, &[]);
        assert_eq!(p.selected, 0);
        let mut p2 = RuntimePicker::new(vec![a.clone(), b.clone()]);
        p2.select_exe(std::path::Path::new(&b.exe), &a_dir, None, &[]);
        assert_eq!(p2.current().unwrap().exe, b.exe);
        p2.select_exe(std::path::Path::new(r"C:\none.exe"), &a_dir, None, &[]);
        assert_eq!(p2.current().unwrap().exe, b.exe);
        let mut e = RuntimePicker::default();
        e.cycle(&a_dir, None, &[]);
        assert_eq!(e.label(), "Run with: no runtime found");
    }

    fn pin_for(path: &std::path::Path, id: &str) -> ExePin {
        let (sha, _) = mbench_detect::fsread::sha256_file(path, None).unwrap();
        ExePin { id: id.into(), label: format!("{id} fixture"), sha256: sha }
    }

    #[test]
    fn b4_b5_role_is_one_predicate_for_bench_copy_runners_and_direct_installs() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let bench = t.path().join("Bench Larp");
        tk::put(&bench, r"bin\larp.exe", b"MZ-larp");
        tk::put(&bench, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
        let id = "0123456789abcdef0123456789abcdef";
        tk::put(&bench, mbench_detect::config::MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        let copy = RuntimeInfo { exe: bench.join(r"bin\larp.exe"), portable: false, data_root: Some(bench.clone()), ..rt("larpcity", "supported") };
        // Portable pinned VODKA: a forwarded runner.
        let vdir = t.path().join("Vodka Portable");
        let vexe = tk::put(&vdir, "vodka.exe", b"MZ-vodka");
        tk::put(&vdir, "vodka-portable.txt", b"");
        tk::mkdir(&vdir, "data");
        let pins = [pin_for(&vexe, "vodka")];
        let runner = RuntimeInfo { exe: vexe.clone(), portable: true, data_root: Some(vdir.clone()), ..rt("vodka", "untested") };
        assert_eq!(role(&runner, &bench, None, &pins), Role::Runner);
        assert_eq!(runner_block_note(&runner, &bench, None, &pins), None);
        // Non-portable VODKA (data folder not beside the exe): not launchable, with a plain note.
        let np = RuntimeInfo { portable: false, data_root: Some(t.path().join("elsewhere")), ..runner.clone() };
        assert!(matches!(role(&np, &bench, None, &pins), Role::Blocked(n) if n.contains("no portable data folder")));
        assert_eq!(runner_block_note(&np, &bench, None, &pins), Some(LaunchBlock::NotPortable.plain()));
        // Unpinned build: not launchable (the launcher never passes --allow-unpinned).
        let wrong = [ExePin { id: "vodka".into(), label: "other".into(), sha256: "0".repeat(64) }];
        assert!(matches!(role(&runner, &bench, None, &wrong), Role::Blocked(n) if n.contains("not a pinned version")));
        // Inside the play install: not launchable either.
        assert!(matches!(role(&runner, &bench, Some(&vdir), &pins), Role::Blocked(n) if n.contains("game install")));
        // The benchmark copy is the default path (no --runtime).
        assert_eq!(role(&copy, &bench, None, &pins), Role::BenchCopy);
        // A direct larp install is copy material, never a forwarded runner.
        let inst_dir = t.path().join("Old Larp");
        tk::put(&inst_dir, r"bin\larp.exe", b"MZ-larp");
        tk::put(&inst_dir, "BUILD.txt", "LarpCity v1.1.8-amd - Windows AMD\n");
        let inst = RuntimeInfo { exe: inst_dir.join(r"bin\larp.exe"), data_root: Some(inst_dir.clone()), ..rt("larpcity", "untested") };
        assert!(matches!(role(&inst, &bench, None, &pins), Role::Blocked(n) if n.contains("make a benchmark copy")));
        assert_eq!(runner_block_note(&inst, &bench, None, &pins), None);
    }

    #[test]
    fn detect_only_profiles_are_marked_and_never_selected_by_cycling() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let (c1, bench) = marked_copy(t.path(), "Copy A");
        let (c2, _) = marked_copy(t.path(), "Copy B");
        let mut d = rt("leila", "untested");
        d.launch = "detect".into();
        d.display = "Leila".into();
        assert!(detect_only(&d) && !launchable(&d, &bench, None, &[]));
        assert_eq!(row_note(&d), Some("Detected - not launchable with this launcher"));
        assert!(!detect_only(&c1) && launchable(&c1, &bench, None, &[]));
        assert_eq!(row_note(&c1), None);
        let mut p = RuntimePicker::new(vec![c1.clone(), d.clone(), c2.clone()]);
        p.selected = 0;
        p.cycle(&bench, None, &[]);
        assert_eq!(p.current().unwrap().exe, c2.exe, "cycle skips the detect-only row");
        p.cycle(&bench, None, &[]);
        assert_eq!(p.current().unwrap().exe, c1.exe);
        let mut only = RuntimePicker::new(vec![d.clone()]);
        only.cycle(&bench, None, &[]);
        assert_eq!(only.selected, 0, "nothing to launch: selection stays put");
        assert!(only.label().contains("detect only - not launchable"), "{}", only.label());
        assert!(!only.label().contains("--"), "no command-line flag in launcher text");
        let mut sel = RuntimePicker::new(vec![d.clone(), c1.clone()]);
        sel.selected = 1;
        sel.select_exe(&d.exe, &bench, None, &[]);
        assert_eq!(sel.current().unwrap().exe, c1.exe, "select_exe refuses a detect-only exe");
        sel.select_exe(&c1.exe, &bench, None, &[]);
        assert_eq!(sel.current().unwrap().exe, c1.exe);
        // Nothing selected (usize::MAX): cycle picks the first launchable row
        // and never overflows; with nothing launchable it stays a safe no-op.
        let mut none_selected = RuntimePicker::new(vec![d.clone(), c1.clone()]);
        none_selected.selected = usize::MAX;
        none_selected.cycle(&bench, None, &[]);
        assert_eq!(none_selected.selected, 1, "first launchable row is picked from the no-selection sentinel");
        let mut only_detect = RuntimePicker::new(vec![d.clone()]);
        only_detect.selected = usize::MAX;
        only_detect.cycle(&bench, None, &[]);
        assert_eq!(only_detect.selected, usize::MAX, "nothing launchable leaves the sentinel untouched");
        let mut over = RuntimePicker::new(vec![c1.clone()]);
        over.selected = usize::MAX - 1;
        over.cycle(&bench, None, &[]);
        assert_eq!(over.selected, 0, "out-of-range selection never adds over usize::MAX");
        let mut empty = RuntimePicker { selected: usize::MAX, ..Default::default() };
        empty.cycle(&bench, None, &[]);
        assert_eq!(empty.selected, usize::MAX);
    }

    /// S2 P3: cycling and select_exe use the shared role predicate, so unpinned,
    /// non-portable and play-install-blocked runner rows are skipped too.
    #[test]
    fn cycle_skips_every_blocked_runner_row_not_only_detect_only() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let (c1, bench) = marked_copy(t.path(), "Copy A");
        let (c2, _) = marked_copy(t.path(), "Copy B");
        let (unpinned_rt, _unpinned_pin) = pinned_runner(t.path(), "Unpinned", b"MZ-unpinned");
        let (good_rt, good_pin) = pinned_runner(t.path(), "Good", b"MZ-good");
        let mut non_portable = good_rt.clone();
        non_portable.portable = false;
        non_portable.data_root = Some(t.path().join("elsewhere"));
        non_portable.exe = t.path().join("NonPortable").join("vodka.exe");
        let pins = [good_pin.clone()];
        // Without its pin the runner is blocked; with the right pin but inside the play install it is blocked.
        assert!(!launchable(&unpinned_rt, &bench, None, &pins));
        assert!(!launchable(&non_portable, &bench, None, &pins));
        let play_root = t.path().to_path_buf();
        assert!(launchable(&good_rt, &bench, None, &pins));
        assert!(!launchable(&good_rt, &bench, Some(&play_root), &pins), "inside the play install is blocked");
        let items = vec![c1.clone(), unpinned_rt.clone(), non_portable.clone(), good_rt.clone(), c2.clone()];
        let mut p = RuntimePicker::new(items.clone());
        p.selected = 0;
        p.cycle(&bench, None, &pins);
        assert_eq!(p.current().unwrap().exe, good_rt.exe, "unpinned and non-portable rows are skipped");
        p.cycle(&bench, None, &pins);
        assert_eq!(p.current().unwrap().exe, c2.exe);
        // With the play install blocking the good runner, only the two bench copies remain cyclable.
        let mut q = RuntimePicker::new(items);
        q.selected = 0;
        q.cycle(&bench, Some(&play_root), &pins);
        assert_eq!(q.current().unwrap().exe, c2.exe, "play-install-blocked runner is skipped");
        q.select_exe(&good_rt.exe, &bench, Some(&play_root), &pins);
        assert_eq!(q.current().unwrap().exe, c2.exe, "select_exe refuses a blocked runner");
        // A pinned, portable runner outside the play install is selectable.
        let mut r = RuntimePicker::new(vec![c1, good_rt.clone()]);
        r.selected = 0;
        r.select_exe(&good_rt.exe, &bench, None, &pins);
        assert_eq!(r.current().unwrap().exe, good_rt.exe);
    }
}
