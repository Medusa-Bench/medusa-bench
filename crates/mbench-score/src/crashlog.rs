// SPDX-License-Identifier: GPL-3.0-or-later
//! A-3: the test copy's own `crashes.log` (written by the game runtime's
//! unhandled-exception filter, R27): did an entry fall inside this run?
//! Pure text in, the exception code word out. The entry's registers, module
//! names, offsets and stack are never kept, and the `.dmp` files next to it are
//! never read or copied (they can hold account names and paths).
//!
//! Entry layout: `unix time <secs>, process <pid>` then
//! `larp: unhandled exception 0x... at <module>+<offset> ...`.

/// `GAME_CRASHED`: a crash entry fell inside the run window (the run is still scored for the scenes measured).
pub const GAME_CRASHED: &str = "GAME_CRASHED";
/// How far past the run's two edges an entry still counts (clock rounding, process teardown).
pub const SLACK_S: u64 = 5;
/// Only this much of the file's end is read (it grows over the game's life).
pub const TAIL_BYTES: usize = 256 * 1024;

/// `GAME_CRASHED_BEFORE_START`: the game died inside a graphics driver before the benchmark scene
/// armed, with no benchmark plugin on the crash stack (the headline of such a run; every other
/// code of the run is kept).
pub const GAME_CRASHED_BEFORE_START: &str = "GAME_CRASHED_BEFORE_START";
/// The crash-module class of a faulting module in [`DRIVER_MODULES`].
pub const CLASS_GRAPHICS_DRIVER: &str = "graphics driver";
/// The headline sentence of [`GAME_CRASHED_BEFORE_START`] (no path, no name).
pub const BEFORE_START_TEXT: &str = "the game build crashed before the benchmark started; this is inside the game build, not the benchmark";

/// User-mode graphics driver modules (lower case): AMD, NVIDIA and Intel D3D12/D3D11 drivers
/// and their shader compilers. Only the class is ever kept, never the name.
const DRIVER_MODULES: &[&str] = &[
    "amdxc64.dll",
    "amdxx64.dll",
    "amdxn64.dll",
    "atidxx64.dll",
    "atiumd64.dll",
    "atiumdag.dll",
    "amdenc64.dll",
    "nvwgf2umx.dll",
    "nvgpucomp64.dll",
    "nvldumdx.dll",
    "nvoglv64.dll",
    "igd12umd64.dll",
    "igd10iumd64.dll",
    "igc64.dll",
    "igdusc64.dll",
];

/// What one crash entry says, reduced to words that hold no path or module name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashFacts {
    /// The exception code word (`0xc0000005`) or `unknown`.
    pub code: String,
    /// [`CLASS_GRAPHICS_DRIVER`] when the faulting module is a known graphics driver.
    pub class: Option<&'static str>,
    /// A benchmark plugin module (ViceHook or an `.asi` plugin) is on the crash stack or faulted.
    pub plugin_frame: bool,
}

/// The module of `<module>+0x...` (lower case), when the word has that shape.
fn module_of(word: &str) -> Option<String> {
    let (m, off) = word.split_once('+')?;
    (!m.is_empty() && off.starts_with("0x")).then(|| m.to_ascii_lowercase())
}

/// A3: the file-name part of a module word that may carry a path (either separator); the
/// caller has already case-folded it.
fn file_part(m: &str) -> &str {
    m.rsplit(['\\', '/']).next().unwrap_or(m)
}

fn is_plugin_module(m: &str) -> bool {
    let f = file_part(m);
    f == "vicehook.dll" || f.ends_with(".asi")
}

fn is_driver_module(m: &str) -> bool {
    DRIVER_MODULES.contains(&file_part(m))
}

/// The exception word of the newest entry inside `[from_s - slack, to_s + slack]` (unix seconds);
/// `Some("unknown")` when the entry has no readable code. `None`: no entry in the window.
pub fn crash_in_window(log: &str, from_s: u64, to_s: u64) -> Option<String> {
    crash_facts_in_window(log, from_s, to_s).map(|f| f.code)
}

/// [`crash_in_window`] plus the faulting module's class and whether a plugin frame is on the
/// entry's stack (the module names are read and dropped here).
pub fn crash_facts_in_window(log: &str, from_s: u64, to_s: u64) -> Option<CrashFacts> {
    crash_facts_in_window_for(log, from_s, to_s, "larp")
}

/// S-GENERIC v2 (R7): [`crash_facts_in_window`] for an engine family whose crash lines start
/// `<stem>: unhandled exception` (`larp` gives exactly [`crash_facts_in_window`]).
pub fn crash_facts_in_window_for(log: &str, from_s: u64, to_s: u64, stem: &str) -> Option<CrashFacts> {
    let head_prefix = format!("{stem}: unhandled exception ");
    let log = if log.len() > TAIL_BYTES {
        let mut i = log.len() - TAIL_BYTES;
        while !log.is_char_boundary(i) {
            i += 1;
        }
        &log[i..]
    } else {
        log
    };
    let (lo, hi) = (from_s.saturating_sub(SLACK_S), to_s.saturating_add(SLACK_S));
    let mut found = None;
    let mut lines = log.lines().map(|l| l.trim_end_matches('\r')).peekable();
    while let Some(l) = lines.next() {
        let Some(rest) = l.strip_prefix("unix time ") else { continue };
        let Some(secs) = rest.split(',').next().and_then(|s| s.trim().parse::<u64>().ok()) else { continue };
        if !(lo..=hi).contains(&secs) {
            continue;
        }
        let head = lines.peek().and_then(|n| n.strip_prefix(head_prefix.as_str()));
        let code = head
            .and_then(|r| r.split_whitespace().next())
            .filter(|c| c.len() <= 12 && c.starts_with("0x") && c.len() > 2 && c[2..].bytes().all(|b| b.is_ascii_hexdigit()))
            .map_or_else(|| "unknown".to_string(), str::to_ascii_lowercase);
        // `... at <module>+0x... (...)`: the faulting module.
        let fault = head.and_then(|r| r.split_once(" at ")).and_then(|(_, r)| r.split_whitespace().next()).and_then(module_of);
        if head.is_some() {
            lines.next();
        }
        // The entry's stack: `#<n> <module>+0x...` lines up to the next entry.
        let mut plugin_frame = fault.as_deref().is_some_and(is_plugin_module);
        while let Some(n) = lines.peek() {
            if n.starts_with("unix time ") {
                break;
            }
            if let Some(m) = n.trim_start().strip_prefix('#').and_then(|r| r.split_whitespace().nth(1)).and_then(module_of) {
                plugin_frame |= is_plugin_module(&m);
            }
            lines.next();
        }
        let class = fault.as_deref().filter(|m| is_driver_module(m)).map(|_| CLASS_GRAPHICS_DRIVER);
        found = Some(CrashFacts { code, class, plugin_frame });
    }
    found
}

/// The headline of a run whose game died before the benchmark scene armed: `Some` only when the
/// faulting module is a graphics driver and no plugin frame is on the stack. `exit_code` is the
/// game's own exit code when the launch tool recorded it.
pub fn before_start_headline(f: &CrashFacts, armed: bool, exit_code: Option<i64>) -> Option<String> {
    if armed || f.plugin_frame {
        return None;
    }
    let class = f.class?;
    let exit = exit_code.map_or_else(|| format!("exception {}", f.code), |c| format!("exit code {c}"));
    Some(format!("{GAME_CRASHED_BEFORE_START}: {BEFORE_START_TEXT} (crash in the {class}, {exit})"))
}

/// Read the `crashes.log` of every title folder under the test copy's `data` folder (read-only,
/// capped) and return the code of a crash inside the window. Never reads any other file.
pub fn scan_test_copy(root: &std::path::Path, from_ms: u64, to_ms: u64) -> Option<String> {
    scan_test_copy_facts(root, from_ms, to_ms).map(|f| f.code)
}

/// [`scan_test_copy`] with the entry's [`CrashFacts`].
pub fn scan_test_copy_facts(root: &std::path::Path, from_ms: u64, to_ms: u64) -> Option<CrashFacts> {
    scan_test_copy_facts_for(root, from_ms, to_ms, "larp")
}

/// S-GENERIC v2 (R7): [`scan_test_copy_facts`] with the engine family's crash prefix.
pub fn scan_test_copy_facts_for(root: &std::path::Path, from_ms: u64, to_ms: u64, stem: &str) -> Option<CrashFacts> {
    let rd = std::fs::read_dir(root.join("data")).ok()?;
    for e in rd.flatten().take(16) {
        let f = e.path().join("crashes.log");
        let Ok(bytes) = mbench_detect::fsread::read_capped(&f, 8 * 1024 * 1024) else { continue };
        if let Some(c) = crash_facts_in_window_for(&String::from_utf8_lossy(&bytes), from_ms / 1000, to_ms / 1000, stem) {
            return Some(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "unix time 1797100000, process 111\nlarp: unhandled exception 0xC0000005 at larp-image-x.dll+0x1 (write 0x0)\n  rax 0x0\n  #0  a.dll+0x1\n\nunix time 1797188674, process 18724\nlarp: unhandled exception 0xc0000005 at larp-image-b99f.dll+0x23cf683 (write 0x0: nothing mapped there)\n  rax 0x0 rbx 0x0\n  #0  larp-image-b99f.dll+0x23cf683\nunix time 1797190000, process 5\nno code here\n";

    #[test]
    fn entry_inside_window_is_found_and_outside_is_not() {
        assert_eq!(crash_in_window(LOG, 1797188000, 1797188700).as_deref(), Some("0xc0000005"));
        assert_eq!(crash_in_window(LOG, 1797100000, 1797100001).as_deref(), Some("0xc0000005"), "case folded");
        assert_eq!(crash_in_window(LOG, 1797150000, 1797160000), None);
        // The slack catches an entry a few seconds after the run's last record.
        assert!(crash_in_window(LOG, 1797188000, 1797188670).is_some());
        assert_eq!(crash_in_window(LOG, 1797188000, 1797188660), None);
    }

    #[test]
    fn entry_without_code_is_unknown_and_junk_is_ignored() {
        assert_eq!(crash_in_window(LOG, 1797189990, 1797190010).as_deref(), Some("unknown"));
        assert_eq!(crash_in_window("garbage\nunix time x, process 1\n", 0, u64::MAX / 2), None);
        assert_eq!(crash_in_window("", 0, 10), None);
    }

    #[test]
    fn no_registers_or_modules_leak() {
        let c = crash_in_window(LOG, 1797188000, 1797188700).unwrap();
        assert!(c.len() <= 12 && !c.contains("larp") && !c.contains("dll"));
    }

    /// A driver crash as the runtime writes it (two entries: the second has a plugin frame).
    const DRIVER_LOG: &str = "unix time 1797476477, process 23428\nlarp: unhandled exception 0xc0000005 at amdxc64.dll+0x861b9f (read 0x8: nothing mapped there)\n  rax 0x1 rbx 0x2\n  #0  amdxc64.dll+0x861b9f\n  #1  amdxc64.dll+0x957eba\n  #28 D3D12Core.dll+0x10af92\n  #36 vespera.exe+0x598dba\n  fault memory (MiB) thread=1 commit=2\n  fault code (amdxc64.dll+0x861b9f): 48 8b 79 08\n\nunix time 1797476544, process 7420\nlarp: unhandled exception 0xc0000005 at AMDXC64.DLL+0x861b9f (read 0x8)\n  #0  amdxc64.dll+0x861b9f\n  #7  ViceHook.dll+0x1234\n  #8  vespera.exe+0x1\n";

    #[test]
    fn driver_fault_is_classed_and_plugin_frames_are_seen() {
        let a = crash_facts_in_window(DRIVER_LOG, 1797476470, 1797476480).unwrap();
        assert_eq!(a, CrashFacts { code: "0xc0000005".into(), class: Some(CLASS_GRAPHICS_DRIVER), plugin_frame: false });
        let b = crash_facts_in_window(DRIVER_LOG, 1797476540, 1797476550).unwrap();
        assert_eq!((b.class, b.plugin_frame), (Some(CLASS_GRAPHICS_DRIVER), true), "case folded; a ViceHook frame counts");
        let asi = DRIVER_LOG.replace("ViceHook.dll", "lbench-director.asi");
        assert!(crash_facts_in_window(&asi, 1797476540, 1797476550).unwrap().plugin_frame, "an .asi plugin frame counts");
        // The old entry point still gives the code word only.
        assert_eq!(crash_in_window(DRIVER_LOG, 1797476470, 1797476480).as_deref(), Some("0xc0000005"));
        // A fault in the game's own code is not a driver crash.
        let own = crash_facts_in_window(LOG, 1797188000, 1797188700).unwrap();
        assert_eq!((own.class, own.plugin_frame), (None, false));
    }

    /// S-GENERIC v2 (R7): a renamed family's crash lines use its stem as the prefix.
    #[test]
    fn family_crash_prefix_uses_the_stem() {
        let c = "unix time 100, process 1\nclancy: unhandled exception 0xc0000005 at amdxc64.dll+0x1 (read 0x8)\n  #0  amdxc64.dll+0x1\n";
        assert_eq!(crash_facts_in_window_for(c, 100, 100, "clancy").unwrap(), CrashFacts { code: "0xc0000005".into(), class: Some(CLASS_GRAPHICS_DRIVER), plugin_frame: false });
        assert_eq!(crash_facts_in_window(c, 100, 100).unwrap().code, "unknown", "the larp prefix does not read another family's line");
        assert_eq!(crash_facts_in_window_for(LOG, 1797188000, 1797188700, "larp"), crash_facts_in_window(LOG, 1797188000, 1797188700));
    }

    /// A3: path-qualified frames (either separator, any case) are judged by their file name.
    #[test]
    fn path_qualified_modules_are_judged_by_their_file_name() {
        let log = "unix time 100, process 1\nlarp: unhandled exception 0xc0000005 at C:\\Windows\\System32\\DriverStore\\AMDXC64.DLL+0x1 (read 0x8)\n  #0  C:\\Windows\\System32\\DriverStore\\AMDXC64.DLL+0x1\n  #1  vespera.exe+0x2\n";
        assert_eq!(crash_facts_in_window(log, 100, 100).unwrap(), CrashFacts { code: "0xc0000005".into(), class: Some(CLASS_GRAPHICS_DRIVER), plugin_frame: false });
        for frame in [r"C:\Games\x\mods\ViceHook.dll", "C:/Games/x/mods/VICEHOOK.DLL", r"D:\x\mods/lbench-director.ASI", "mods/foo.asi"] {
            let l = format!("{log}  #2  {frame}+0x10\n");
            assert!(crash_facts_in_window(&l, 100, 100).unwrap().plugin_frame, "{frame}");
        }
        let faulted = log.replace(r"at C:\Windows\System32\DriverStore\AMDXC64.DLL+0x1", r"at C:\x\mods\ViceHook.dll+0x1");
        let f = crash_facts_in_window(&faulted, 100, 100).unwrap();
        assert!(f.plugin_frame && f.class.is_none(), "{f:?}");
        // A file name that only contains a driver or plugin name is neither.
        let other = log.replace("AMDXC64.DLL", "notamdxc64.dll") + "  #3  C:\\x\\vicehook.dll.bak+0x1\n";
        assert_eq!(crash_facts_in_window(&other, 100, 100).unwrap(), CrashFacts { code: "0xc0000005".into(), class: None, plugin_frame: false });
    }

    #[test]
    fn before_start_headline_only_for_a_driver_crash_without_plugin_frames_before_arming() {
        let a = crash_facts_in_window(DRIVER_LOG, 1797476470, 1797476480).unwrap();
        let h = before_start_headline(&a, false, Some(-1073741819)).unwrap();
        assert_eq!(h, "GAME_CRASHED_BEFORE_START: the game build crashed before the benchmark started; this is inside the game build, not the benchmark (crash in the graphics driver, exit code -1073741819)");
        assert!(!h.contains(".dll") && !h.contains(".exe") && !h.contains('\\'), "no module or path: {h}");
        assert!(before_start_headline(&a, false, None).unwrap().ends_with("(crash in the graphics driver, exception 0xc0000005)"));
        assert_eq!(before_start_headline(&a, true, Some(-1)), None, "armed: the run had started");
        let b = crash_facts_in_window(DRIVER_LOG, 1797476540, 1797476550).unwrap();
        assert_eq!(before_start_headline(&b, false, Some(-1)), None, "a plugin frame: not said to be the build's");
        let own = crash_facts_in_window(LOG, 1797188000, 1797188700).unwrap();
        assert_eq!(before_start_headline(&own, false, Some(-1)), None, "not a driver module");
    }

    #[test]
    fn scan_reads_only_crashes_log_in_data_folders() {
        let t = mbench_testkit::temp();
        let d = t.path().to_path_buf();
        mbench_testkit::put(&d, "data/7952987A/crashes.log", LOG);
        mbench_testkit::put(&d, "data/7952987A/temp/x.crash.log", "unix time 1797188674, process 1\n");
        assert_eq!(scan_test_copy(&d, 1_797_188_000_000, 1_797_188_700_000).as_deref(), Some("0xc0000005"));
        assert_eq!(scan_test_copy(&d, 1_000_000, 2_000_000), None);
        assert_eq!(scan_test_copy(&d.join("nope"), 0, 10), None);
    }
}
