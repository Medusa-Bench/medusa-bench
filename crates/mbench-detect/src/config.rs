// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-user setup file `%LOCALAPPDATA%\mbench\config.toml` (install wizard
//! slice W0). It holds exactly four paths:
//!
//! * `play_install`: the user's own larp install. Read-only reference: mbench
//!   never writes in or below it, and refuses a benchmark copy that is it,
//!   inside it or above it.
//! * `bench_root`: the benchmark copy, the only game tree mbench writes.
//! * `runs_root`: where run folders and markers go.
//! * `presentmon`: the pinned PresentMon exe.
//!
//! This module only reads and checks (the writer is `mbench-setup`). With no
//! file, every path defaults to the user's own store under `%LOCALAPPDATA%`
//! (never a hard-coded developer path). A file that is present but wrong is an
//! error, never a fallback.

use crate::fsread::{decode_text, exists_nofollow, is_plain_dir, is_plain_file, meta, read_capped, ReadErr, TEXT_CAP};
use crate::paths::{cmp_form, validate_fixed_path};
use crate::sys;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "config.toml";
/// The marker mbench writes into a benchmark copy it made (last step of the copy).
pub const MARKER_NAME: &str = "mbench-benchcopy.json";
/// The marker the tool wrote before the 2026-12 rename (R3): still recognised
/// (read, adopted, deleted with the copy), never written.
pub const LEGACY_MARKER_NAME: &str = "lbench-benchcopy.json";
/// `created_by` of a marker, new and old spelling.
pub const MARKER_CREATED_BY: &str = "mbench";
pub const LEGACY_MARKER_CREATED_BY: &str = "lbench";
/// What setup installed (tool store), for the uninstall.
pub const MANIFEST_NAME: &str = "setup-manifest.json";
const PM_FILE: &str = "PresentMon-2.6.1-x64.exe";
/// The default benchmark copy folder name under the per-user store.
pub const BENCH_COPY_DIR: &str = "bench-copy";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub play_install: Option<PathBuf>,
    pub bench_root: PathBuf,
    pub runs_root: PathBuf,
    pub presentmon: PathBuf,
}

impl Default for Config {
    /// The per-user defaults for this machine (from `%LOCALAPPDATA%` when it is
    /// set); never the developer's layout. A real `config.toml` always wins.
    fn default() -> Self {
        match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            Some(la) => defaults_for(Path::new(&la)),
            None => Config { play_install: None, bench_root: PathBuf::new(), runs_root: PathBuf::new(), presentmon: PathBuf::new() },
        }
    }
}

/// The no-config defaults for `local_appdata`: every path is under the user's
/// store (`store_dir(local_appdata)`).
pub fn defaults_for(local_appdata: &Path) -> Config {
    let store = store_dir(local_appdata);
    Config { play_install: None, bench_root: store.join(BENCH_COPY_DIR), runs_root: store.join("runs"), presentmon: store.join("presentmon").join(PM_FILE) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigErr {
    /// The file exists but could not be read (too large, locked, not a plain file).
    Unreadable,
    /// A line is not `key = "value"` or the text is not UTF-8.
    Syntax,
    UnknownKey,
    DuplicateKey,
    /// A path failed the fixed-drive validator or has a dot/space component.
    BadPath,
    /// The benchmark copy or the runs folder is the play install, inside it or above it.
    OverlapsPlayInstall,
    /// `bench_root` is missing in a file that is present.
    NoBenchRoot,
    /// `%LOCALAPPDATA%` is unknown, so the per-user defaults cannot be made.
    NoLocalAppData,
}

impl ConfigErr {
    pub fn code(self) -> &'static str {
        match self {
            ConfigErr::Unreadable => "CONFIG_UNREADABLE",
            ConfigErr::Syntax => "CONFIG_SYNTAX",
            ConfigErr::UnknownKey => "CONFIG_UNKNOWN_KEY",
            ConfigErr::DuplicateKey => "CONFIG_DUPLICATE_KEY",
            ConfigErr::BadPath => "CONFIG_BAD_PATH",
            ConfigErr::OverlapsPlayInstall => "TARGET_IS_PLAY_INSTALL",
            ConfigErr::NoBenchRoot => "CONFIG_NO_BENCH_ROOT",
            ConfigErr::NoLocalAppData => "NO_LOCALAPPDATA",
        }
    }

    /// Plain words for the launcher.
    pub fn plain(self) -> &'static str {
        match self {
            ConfigErr::OverlapsPlayInstall => "The benchmark copy and the runs folder must be separate folders from your own game install.",
            ConfigErr::NoBenchRoot => "The setup file does not name a benchmark copy. Run the first-time setup again.",
            ConfigErr::NoLocalAppData => "Windows did not say where your user data folder is.",
            _ => "The setup file is damaged. Run the first-time setup again.",
        }
    }
}

/// The per-user data folder's name since the 2026-12 rename (R3).
pub const STORE_DIR: &str = "mbench";
/// Its name before the rename. `%LOCALAPPDATA%\lbench` is only ever copied
/// from (see `out::migrate_legacy_store`), never deleted by the tool.
pub const LEGACY_STORE_DIR: &str = "lbench";

/// `%LOCALAPPDATA%\mbench`; when that is missing and the old
/// `%LOCALAPPDATA%\lbench` is a plain folder (the one-time copy has not
/// happened yet, or was refused while a save backup is pending), the old
/// folder, so nothing the user set up is hidden. Pure: no copy is made here.
pub fn store_dir(local_appdata: &Path) -> PathBuf {
    let new = local_appdata.join(STORE_DIR);
    if meta(&new).is_none() {
        let old = local_appdata.join(LEGACY_STORE_DIR);
        if is_plain_dir(&old) {
            return old;
        }
    }
    new
}

/// g10: the note in the runs folder that the first start of a copy made its files but was not
/// confirmed (the game closed or crashed by itself before mbench closed it). Written and removed
/// only by `mbench setup first-start`; read by it, by `setup status` and by the pack-run preflight.
pub const FIRST_START_UNCONFIRMED_NAME: &str = "first-start-unconfirmed.txt";

/// The copy's path as [`FIRST_START_UNCONFIRMED_NAME`] holds it (lower case, `\` separators,
/// no trailing one).
pub fn first_start_note_form(root: &Path) -> String {
    root.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// g10: whether `runs_dir` holds the "not confirmed" note naming exactly `root` (a plain file,
/// read capped at 4 KiB; a link, a folder or a note for another copy counts as no note).
pub fn first_start_unconfirmed(runs_dir: &Path, root: &Path) -> bool {
    let f = runs_dir.join(FIRST_START_UNCONFIRMED_NAME);
    is_plain_file(&f) && read_capped(&f, 4096).is_ok_and(|b| String::from_utf8_lossy(&b).trim() == first_start_note_form(root))
}

/// The folder name [`store_dir`] resolved to (`mbench` or `lbench`).
pub fn store_dir_name(local_appdata: &Path) -> String {
    store_dir(local_appdata).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| STORE_DIR.to_string())
}

/// Does `root` hold a benchmark-copy marker file (new or old name)?
pub fn marker_file_present(root: &Path) -> bool {
    is_plain_file(&root.join(MARKER_NAME)) || is_plain_file(&root.join(LEGACY_MARKER_NAME))
}

pub fn config_path(local_appdata: &Path) -> PathBuf {
    store_dir(local_appdata).join(FILE_NAME)
}

fn comps(p: &Path) -> Vec<String> {
    cmp_form(&p.to_string_lossy()).split('\\').filter(|c| !c.is_empty()).map(str::to_string).collect()
}

/// True when neither path equals, lies inside, or contains the other
/// (whole-component, case-insensitive, on the string form).
pub fn disjoint(a: &Path, b: &Path) -> bool {
    let (x, y) = (comps(a), comps(b));
    let n = x.len().min(y.len());
    x[..n] != y[..n]
}

/// A path as the config accepts it: fixed-drive absolute, no `.`/`..`, no
/// trailing dot or space, no line break (the file format cannot hold one). An
/// apostrophe is allowed: [`render`] writes such a value as a double-quoted
/// basic string; a double quote or control character is refused by the fixed
/// path validator.
pub fn check_path(s: &str, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<PathBuf, ConfigErr> {
    if s.trim() != s || s.contains(['\r', '\n']) {
        return Err(ConfigErr::BadPath);
    }
    let v = validate_fixed_path(s, drive_ok).map_err(|_| ConfigErr::BadPath)?;
    for c in v[3..].split(['\\', '/']) {
        if c == "." || c.ends_with('.') || c.ends_with(' ') {
            return Err(ConfigErr::BadPath);
        }
    }
    Ok(PathBuf::from(v.trim_end_matches(['\\', '/'])))
}

fn unquote(v: &str) -> Option<String> {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        let inner = &v[1..v.len() - 1];
        return (!inner.contains('\'')).then(|| inner.to_string());
    }
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let mut out = String::new();
        let mut it = v[1..v.len() - 1].chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => match it.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    _ => return None,
                },
                '"' => return None,
                c => out.push(c),
            }
        }
        return Some(out);
    }
    None
}

/// Parse the file text. `local_appdata` supplies the defaults of keys a
/// present file leaves out (`runs_root`, `presentmon`).
pub fn parse(text: &str, local_appdata: Option<&Path>, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<Config, ConfigErr> {
    let (mut play, mut bench, mut runs, mut pm) = (None, None, None, None);
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let (k, v) = l.split_once('=').ok_or(ConfigErr::Syntax)?;
        let v = unquote(v).ok_or(ConfigErr::Syntax)?;
        let slot = match k.trim() {
            "play_install" => &mut play,
            "bench_root" => &mut bench,
            "runs_root" => &mut runs,
            "presentmon" => &mut pm,
            _ => return Err(ConfigErr::UnknownKey),
        };
        if slot.is_some() {
            return Err(ConfigErr::DuplicateKey);
        }
        *slot = Some(check_path(&v, drive_ok)?);
    }
    let bench_root = bench.ok_or(ConfigErr::NoBenchRoot)?;
    if let Some(p) = &play {
        if !disjoint(&bench_root, p) {
            return Err(ConfigErr::OverlapsPlayInstall);
        }
    }
    let store = local_appdata.map(store_dir);
    let runs_root = match (runs, &store) {
        (Some(r), _) => r,
        (None, Some(s)) => s.join("runs"),
        (None, None) => return Err(ConfigErr::BadPath),
    };
    if let Some(p) = &play {
        if !disjoint(&runs_root, p) {
            return Err(ConfigErr::OverlapsPlayInstall);
        }
    }
    let presentmon = match (pm, &store) {
        (Some(p), _) => p,
        (None, Some(s)) => s.join("presentmon").join(PM_FILE),
        (None, None) => return Err(ConfigErr::BadPath),
    };
    Ok(Config { play_install: play, bench_root, runs_root, presentmon })
}

/// One `key = 'value'` line: single-quoted when the path has no apostrophe
/// (a Windows path needs no escapes), otherwise a double-quoted basic string
/// with `\\` and `\"` escapes (the parser's `unquote` accepts exactly those).
fn render_path_line(s: &mut String, key: &str, p: &Path) {
    let v = p.to_string_lossy();
    if v.contains('\'') {
        s.push_str(key);
        s.push_str(" = \"");
        for c in v.chars() {
            match c {
                '\\' => s.push_str("\\\\"),
                '"' => s.push_str("\\\""),
                c => s.push(c),
            }
        }
        s.push_str("\"\n");
    } else {
        s.push_str(&format!("{key} = '{v}'\n"));
    }
}

/// The file text for `c`: a path with no apostrophe is single-quoted as a
/// literal string; a path with an apostrophe is double-quoted with `\\` and
/// `\"` escaping, so every accepted path round-trips through [`parse`].
pub fn render(c: &Config) -> String {
    let mut s = String::from("# Medusa Bench setup. Written by `mbench setup`; safe to delete (run the setup again).\n");
    if let Some(p) = &c.play_install {
        render_path_line(&mut s, "play_install", p);
    }
    render_path_line(&mut s, "bench_root", &c.bench_root);
    render_path_line(&mut s, "runs_root", &c.runs_root);
    render_path_line(&mut s, "presentmon", &c.presentmon);
    s
}

/// Load from `local_appdata`. No file: the per-user defaults. Present but
/// unreadable or invalid: an error (fail closed).
pub fn load_from(local_appdata: Option<&Path>, drive_ok: &mut dyn FnMut(char) -> bool) -> Result<Config, ConfigErr> {
    let Some(la) = local_appdata else { return Err(ConfigErr::NoLocalAppData) };
    let p = config_path(la);
    if !exists_nofollow(&p) {
        return Ok(defaults_for(la));
    }
    let bytes = read_capped(&p, TEXT_CAP).map_err(|_: ReadErr| ConfigErr::Unreadable)?;
    let text = decode_text(&bytes).ok_or(ConfigErr::Syntax)?;
    parse(&text, Some(la), drive_ok)
}

/// True when `root` is a larp package that is a valid benchmark copy: it carries
/// a valid marker mbench wrote (new or old name: JSON with `created_by` mbench
/// or lbench and a 32-hex `copy_id`).
pub fn is_ready_copy(root: &Path) -> bool {
    (crate::scan::is_package(root) || crate::scan::is_generic_package(root)) && read_marker(root).is_some()
}

/// The marker mbench wrote into a benchmark copy it made: `created_by` is
/// `mbench` (or `lbench`, from before the rename) and `copy_id` is 32
/// lower-case hex digits. The new file name wins; the old one is read when the
/// new one is absent. Returns the copy id.
pub fn read_marker(root: &Path) -> Option<String> {
    let bytes = read_capped(&root.join(MARKER_NAME), TEXT_CAP).or_else(|_| read_capped(&root.join(LEGACY_MARKER_NAME), TEXT_CAP)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let id = v.get("copy_id")?.as_str()?;
    (matches!(v.get("created_by")?.as_str()?, MARKER_CREATED_BY | LEGACY_MARKER_CREATED_BY) && id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| id.to_string())
}

/// The effective configuration of this machine.
pub fn load() -> Result<Config, ConfigErr> {
    let env = sys::host_env();
    load_from(env.local_appdata.as_deref(), &mut sys::drive_is_fixed)
}

/// The effective configuration, the per-user default when the file is bad
/// (display uses only: anything that writes or launches calls [`load`]).
pub fn load_or_default() -> Config {
    load().unwrap_or_default()
}

/// R3: once per process start, before anything reads the data folder: the
/// one-time COPY of `%LOCALAPPDATA%\lbench` to `%LOCALAPPDATA%\mbench`
/// ([`crate::out::migrate_legacy_store`]). One line on stderr says what
/// happened; a refusal (a save backup or sweep marker is pending) keeps the
/// old folder in use and names the command that clears it.
pub fn migrate_legacy_store_on_start() {
    // Set by `.cargo/config.toml` for `cargo test` / `cargo run`: tests must never copy the real data folder.
    if std::env::var_os("MBENCH_NO_MIGRATE").is_some() {
        return;
    }
    let env = sys::host_env();
    let Some(la) = env.local_appdata.as_deref() else { return };
    // The configured runs folder may hold the pending backup; read it from whichever store is in use.
    let runs: Vec<PathBuf> = load_from(Some(la), &mut sys::drive_is_fixed).map(|c| vec![c.runs_root]).unwrap_or_default();
    match crate::out::migrate_legacy_store(la, &runs) {
        crate::out::Migrate::NotNeeded => {}
        crate::out::Migrate::Copied { files } => eprintln!("note: copied %LOCALAPPDATA%\\lbench to %LOCALAPPDATA%\\mbench ({files} files); the old folder was left in place"),
        crate::out::Migrate::Refused(code) => {
            if code == "CONFIG_NOT_MIGRATED" {
                eprintln!("note: %LOCALAPPDATA%\\lbench not copied to %LOCALAPPDATA%\\mbench (the setup file could not be updated); the old folder stays in use");
            } else {
                eprintln!("note: %LOCALAPPDATA%\\lbench not copied to %LOCALAPPDATA%\\mbench yet ({code}): run `mbench recover` first; the old folder stays in use");
            }
        }
        crate::out::Migrate::Failed => eprintln!("note: could not copy %LOCALAPPDATA%\\lbench to %LOCALAPPDATA%\\mbench; the old folder stays in use"),
    }
}

/// What the first-run screen shows. Read-only facts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Status {
    pub config_present: bool,
    pub play_chosen: bool,
    /// The configured benchmark copy is a larp package and ready to use (marked
    /// by mbench, or the developer layout named explicitly in the setup file).
    pub copy_marked: bool,
    pub tools_installed: bool,
    /// No setup file and no valid benchmark copy configured: a new user. The
    /// existence of an unrelated folder (such as the developer's test copy on
    /// another PC's path) is never treated as setup.
    pub first_run: bool,
}

pub fn status_from(local_appdata: Option<&Path>, drive_ok: &mut dyn FnMut(char) -> bool) -> Status {
    let Some(la) = local_appdata else { return Status::default() };
    let config_present = exists_nofollow(&config_path(la));
    let cfg = load_from(Some(la), drive_ok).unwrap_or_else(|_| defaults_for(la));
    let copy_marked = is_ready_copy(&cfg.bench_root);
    Status {
        config_present,
        play_chosen: cfg.play_install.is_some(),
        copy_marked,
        tools_installed: is_plain_file(&store_dir(la).join(MANIFEST_NAME)),
        first_run: !config_present && !copy_marked,
    }
}

pub fn status() -> Status {
    let env = sys::host_env();
    status_from(env.local_appdata.as_deref(), &mut sys::drive_is_fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Result<Config, ConfigErr> {
        parse(t, Some(Path::new(r"C:\Users\u\AppData\Local")), &mut |_| true)
    }

    #[test]
    fn parses_literal_and_basic_strings_with_defaults() {
        let c = p("bench_root = 'D:\\Bench'\nplay_install = \"E:\\\\Games\\\\Larp\"\n").unwrap();
        assert_eq!(c.bench_root, PathBuf::from(r"D:\Bench"));
        assert_eq!(c.play_install, Some(PathBuf::from(r"E:\Games\Larp")));
        assert_eq!(c.runs_root, PathBuf::from(r"C:\Users\u\AppData\Local\mbench\runs"));
    }

    #[test]
    fn render_round_trips() {
        let c = Config { play_install: Some(r"E:\Games\Larp".into()), bench_root: r"D:\Bench".into(), runs_root: r"D:\Runs".into(), presentmon: r"D:\pm\PresentMon.exe".into() };
        assert_eq!(p(&render(&c)).unwrap(), c);
    }

    #[test]
    fn refuses_bad_files() {
        assert_eq!(p("runs_root = 'D:\\r'\n"), Err(ConfigErr::NoBenchRoot));
        assert_eq!(p("bench_root = 'D:\\a'\nbench_root = 'D:\\b'\n"), Err(ConfigErr::DuplicateKey));
        assert_eq!(p("bench_root = 'D:\\a'\nmystery = 'x'\n"), Err(ConfigErr::UnknownKey));
        assert_eq!(p("bench_root = D:\\a\n"), Err(ConfigErr::Syntax));
        for bad in [r"\\srv\share\x", r"\\?\C:\x", r"D:\a\..\b", r"D:\a.", r"D:\a ", r"relative", r"D:\con"] {
            assert_eq!(p(&format!("bench_root = '{bad}'\n")), Err(ConfigErr::BadPath), "{bad}");
        }
        let mut no_drive = |_c: char| false;
        assert_eq!(parse("bench_root = 'D:\\a'\n", Some(Path::new(r"C:\L")), &mut no_drive), Err(ConfigErr::BadPath));
    }

    #[test]
    fn copy_and_runs_may_not_be_play_inside_or_above_it() {
        for bench in [r"E:\Games\Larp", r"e:\games\larp\sub", r"E:\Games", r"E:\Games\Larp\"] {
            let t = format!("play_install = 'E:\\Games\\Larp'\nbench_root = '{bench}'\n");
            assert_eq!(p(&t), Err(ConfigErr::OverlapsPlayInstall), "{bench}");
        }
        assert!(p("play_install = 'E:\\Games\\Larp'\nbench_root = 'E:\\Games\\Larp-bench'\n").is_ok());
        // a2: the runs folder is held to the same rule as the copy.
        for runs in [r"E:\Games\Larp", r"E:\Games\Larp\runs", r"E:\Games", r"E:\Games\Larp\"] {
            let t = format!("play_install = 'E:\\Games\\Larp'\nbench_root = 'D:\\Bench'\nruns_root = '{runs}'\n");
            assert_eq!(p(&t), Err(ConfigErr::OverlapsPlayInstall), "{runs}");
        }
        let ok = p("play_install = 'E:\\Games\\Larp'\nbench_root = 'D:\\Bench'\nruns_root = 'E:\\Games\\Larp-bench-runs'\n").unwrap();
        assert_eq!(ok.runs_root, PathBuf::from(r"E:\Games\Larp-bench-runs"));
    }

    #[test]
    fn a2_fake_profile_clean_env_rejects_runs_and_copy_under_play_install() {
        let fake = mbench_testkit::FakeProfile::new();
        // The play install is D:\Games\Larp; a clean fake profile has no dev paths at all.
        mbench_testkit::put(&fake.store_dir(), config_file(), "play_install = 'D:\\Games\\Larp'\nbench_root = 'D:\\Bench'\nruns_root = 'D:\\Games\\Larp\\runs'\n");
        assert_eq!(load_from(Some(&fake.local_appdata()), &mut |_| true), Err(ConfigErr::OverlapsPlayInstall));
        mbench_testkit::put(&fake.store_dir(), config_file(), "play_install = 'D:\\Games\\Larp'\nbench_root = 'D:\\Games\\Larp\\bench'\nruns_root = 'D:\\Runs'\n");
        assert_eq!(load_from(Some(&fake.local_appdata()), &mut |_| true), Err(ConfigErr::OverlapsPlayInstall));
        mbench_testkit::put(&fake.store_dir(), config_file(), "play_install = 'D:\\Games\\Larp'\nbench_root = 'D:\\Bench'\nruns_root = 'D:\\Runs'\n");
        let ok = load_from(Some(&fake.local_appdata()), &mut |_| true).unwrap();
        assert_eq!(ok.play_install.as_deref(), Some(std::path::Path::new(r"D:\Games\Larp")));
    }

    fn config_file() -> &'static str {
        FILE_NAME
    }

    #[test]
    fn no_file_is_the_per_user_default_and_a_bad_file_is_an_error() {
        let t = mbench_testkit::temp();
        assert_eq!(load_from(Some(t.path()), &mut |_| true).unwrap(), defaults_for(t.path()));
        mbench_testkit::put(t.path(), r"mbench\config.toml", "bench_root = 'nope'\n");
        assert_eq!(load_from(Some(t.path()), &mut |_| true), Err(ConfigErr::BadPath));
        assert_eq!(load_from(None, &mut |_| true), Err(ConfigErr::NoLocalAppData));
    }

    #[test]
    fn clean_pc_defaults_are_per_user_and_never_dev_paths() {
        let t = mbench_testkit::temp();
        let c = load_from(Some(t.path()), &mut |_| true).unwrap();
        let store = store_dir(t.path());
        assert_eq!(c.play_install, None);
        assert_eq!(c.bench_root, store.join("bench-copy"));
        assert_eq!(c.runs_root, store.join("runs"));
        assert_eq!(c.presentmon, store.join("presentmon").join(PM_FILE));
        for p in [&c.bench_root, &c.runs_root, &c.presentmon] {
            let s = p.to_string_lossy().to_lowercase();
            assert!(!s.contains("games\\larp") && !s.contains("benchmark\\runs") && !s.contains("tools\\presentmon"), "{s}");
        }
        let d = Config::default();
        for p in [&d.bench_root, &d.runs_root, &d.presentmon] {
            let s = p.to_string_lossy().to_lowercase();
            assert!(!s.contains("games\\larp") && !s.contains("benchmark\\runs") && !s.contains("tools\\presentmon"), "{s}");
        }
        // A clean store is first run even when the developer copy exists on this PC.
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(s.first_run && !s.config_present && !s.copy_marked);
    }

    #[test]
    fn marker_needs_mbench_and_a_32_hex_id() {
        let t = mbench_testkit::temp();
        assert_eq!(read_marker(t.path()), None);
        let id = "0123456789abcdef0123456789abcdef";
        mbench_testkit::put(t.path(), MARKER_NAME, format!(r#"{{"created_by":"lbench","copy_id":"{id}"}}"#));
        assert_eq!(read_marker(t.path()).as_deref(), Some(id));
        for bad in [r#"{"created_by":"adopt","copy_id":"0123456789abcdef0123456789abcdef"}"#, r#"{"created_by":"lbench","copy_id":"ABCDEF"}"#, "not json"] {
            mbench_testkit::put(t.path(), MARKER_NAME, bad);
            assert_eq!(read_marker(t.path()), None, "{bad}");
        }
    }

    /// R3 (d): a marker from before the rename is adopted; the new name wins when both exist.
    #[test]
    fn an_old_marker_is_adopted_and_the_new_one_wins() {
        let t = mbench_testkit::temp();
        let (old, new) = ("0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210");
        mbench_testkit::put(t.path(), LEGACY_MARKER_NAME, format!(r#"{{"schema":"lbench-benchcopy/1","created_by":"lbench","copy_id":"{old}"}}"#));
        assert_eq!(read_marker(t.path()).as_deref(), Some(old));
        assert!(marker_file_present(t.path()));
        mbench_testkit::put(t.path(), MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{new}"}}"#));
        assert_eq!(read_marker(t.path()).as_deref(), Some(new));
        let t2 = mbench_testkit::temp();
        mbench_testkit::put(t2.path(), MARKER_NAME, format!(r#"{{"created_by":"somebody","copy_id":"{new}"}}"#));
        assert_eq!(read_marker(t2.path()), None);
    }

    #[test]
    fn the_store_is_mbench_unless_only_the_old_folder_exists() {
        let t = mbench_testkit::temp();
        assert_eq!(store_dir(t.path()), t.path().join("mbench"));
        mbench_testkit::mkdir(t.path(), "lbench");
        assert_eq!(store_dir(t.path()), t.path().join("lbench"));
        assert_eq!(store_dir_name(t.path()), "lbench");
        mbench_testkit::mkdir(t.path(), "mbench");
        assert_eq!(store_dir(t.path()), t.path().join("mbench"));
    }

    #[test]
    fn status_reports_steps() {
        let t = mbench_testkit::temp();
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(!s.config_present && !s.play_chosen);
        mbench_testkit::put(t.path(), r"mbench\config.toml", "play_install = 'D:\\Play'\nbench_root = 'D:\\Bench'\n");
        mbench_testkit::put(t.path(), r"mbench\setup-manifest.json", "{}");
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(s.config_present && s.play_chosen && s.tools_installed && !s.copy_marked && !s.first_run);
    }

    #[test]
    fn status_copy_is_ready_only_for_a_marked_package() {
        let t = mbench_testkit::temp();
        let bench = mbench_testkit::mkdir(t.path(), "bench");
        mbench_testkit::put(&bench, r"bin\larp.exe", b"MZ");
        mbench_testkit::put(&bench, "BUILD.txt", "x");
        mbench_testkit::put(t.path(), r"mbench\config.toml", format!("bench_root = '{}'\n", bench.display()));
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(s.config_present && !s.copy_marked && !s.first_run);
        let id = "0123456789abcdef0123456789abcdef";
        mbench_testkit::put(&bench, MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(s.config_present && s.copy_marked && !s.first_run);
    }

    #[test]
    fn a_plain_invalid_marker_file_is_not_a_ready_copy() {
        let t = mbench_testkit::temp();
        let bench = store_dir(t.path()).join(BENCH_COPY_DIR);
        mbench_testkit::put(&bench, r"bin\larp.exe", b"MZ");
        mbench_testkit::put(&bench, "BUILD.txt", "x");
        mbench_testkit::put(&bench, MARKER_NAME, "not json");
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(!s.config_present && !s.copy_marked && s.first_run);
        for bad in [r#"{"created_by":"other","copy_id":"0123456789abcdef0123456789abcdef"}"#, r#"{"created_by":"mbench","copy_id":"abc"}"#] {
            mbench_testkit::put(&bench, MARKER_NAME, bad);
            let s = status_from(Some(t.path()), &mut |_| true);
            assert!(!s.copy_marked && s.first_run, "{bad}");
        }
        let id = "0123456789abcdef0123456789abcdef";
        mbench_testkit::put(&bench, MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        let s = status_from(Some(t.path()), &mut |_| true);
        assert!(!s.config_present && s.copy_marked && !s.first_run);
    }

    /// S0 "not the dev PC": other drives, spaces, non-ASCII, apostrophes,
    /// UNC/`\\?\` and >260-char segments, with the exact decisions this parser
    /// makes today.
    #[test]
    fn other_drive_and_shaped_paths_round_trip_or_refuse_as_decided() {
        let mut ok = |d: char| d == 'D' || d == 'E';
        let la = Path::new(r"C:\Users\u\AppData\Local");
        let long = format!("D:\\{}", "long-segment-0123456789".repeat(15));
        assert!(long.len() > 260);
        let uni = "E:\\Users\\Jos\u{e9}\\Juegos\\Larp";
        let apos = r"D:\Users\O'Brien\Larp Copy";
        for p in [r"D:\Bench", r"D:\Bench Copy", r"D:/Bench/Copy", r"E:\Juegos\Larp", uni, long.as_str()] {
            let pb = check_path(p, &mut ok).unwrap_or_else(|e| panic!("{p}: {e:?}"));
            let cfg = Config { play_install: None, bench_root: pb, runs_root: r"E:\Runs".into(), presentmon: r"D:\pm\PresentMon.exe".into() };
            let parsed = parse(&render(&cfg), Some(la), &mut ok).unwrap_or_else(|e| panic!("round trip {p}: {e:?}"));
            assert_eq!(parsed, cfg, "{p}");
        }
        // Other-drive validation is injected: D: and E: are accepted, C: is
        // not fixed here, and unknown drives are refused.
        let mut only_de = |d: char| d == 'D' || d == 'E';
        assert_eq!(parse("bench_root = 'C:\\Bench'\nruns_root = 'D:\\Runs'\npresentmon = 'D:\\pm.exe'\n", Some(la), &mut only_de), Err(ConfigErr::BadPath));
        assert!(parse("bench_root = 'E:\\Bench'\nruns_root = 'D:\\Runs'\npresentmon = 'D:\\pm.exe'\n", Some(la), &mut only_de).is_ok());
        // Shape refusals (all become ConfigErr::BadPath).
        for bad in [r"\\server\share\Larp", r"\\?\D:\Larp", r"relative", r"D:\a\..\b", r"D:\dir.", r"D:\dir ", r"D:\a\b ", r" D:\Bench", r#"D:\a"b"#] {
            assert_eq!(check_path(bad, &mut ok), Err(ConfigErr::BadPath), "{bad}");
        }
        assert_eq!(check_path("D:\\a\\b\n", &mut ok), Err(ConfigErr::BadPath));
        // a7/b8 (S5): an apostrophe path is accepted; render switches it to a
        // double-quoted basic string with `\\` escapes and it round-trips.
        let pb = check_path(apos, &mut ok).unwrap_or_else(|e| panic!("{apos}: {e:?}"));
        let cfg = Config { play_install: None, bench_root: pb, runs_root: r"E:\Runs".into(), presentmon: r"D:\pm.exe".into() };
        let text = render(&cfg);
        assert!(text.contains(r#"bench_root = "D:\\Users\\O'Brien\\Larp Copy""#), "{text}");
        assert_eq!(parse(&text, Some(la), &mut ok).unwrap(), cfg);
        let quoted = format!("bench_root = \"{}\"\nruns_root = 'E:\\Runs'\npresentmon = 'D:\\pm.exe'\n", apos.replace('\\', "\\\\"));
        assert_eq!(parse(&quoted, Some(la), &mut ok).unwrap(), cfg);
        // A single-quoted literal cannot hold an apostrophe: still a syntax error.
        assert_eq!(p("bench_root = 'D:\\O'Brien\\Larp'\n"), Err(ConfigErr::Syntax));
        // Unknown or unsupported escapes in a basic string stay syntax errors.
        assert_eq!(p("bench_root = \"D:\\q\\x\"\nruns_root = 'E:\\Runs'\npresentmon = 'D:\\pm.exe'\n"), Err(ConfigErr::Syntax));
        // A decoded double quote is not a valid Windows path component.
        assert_eq!(p("bench_root = \"D:\\\\a\\\"b\"\nruns_root = 'E:\\Runs'\npresentmon = 'D:\\pm.exe'\n"), Err(ConfigErr::BadPath));
    }

    /// a7/b8: apostrophes, spaces, non-ASCII and backslashes all round-trip;
    /// apostrophes in any of the four fields force double-quoted rendering.
    #[test]
    fn apostrophe_paths_render_double_quoted_and_round_trip() {
        let mut ok = |d: char| matches!(d, 'C' | 'D' | 'E');
        let la = Path::new(r"C:\Users\u\AppData\Local");
        for bench in [r"C:\Users\O'Brien\Games\Larp", r"D:\O'Brien's Bench Copy\data", "E:\\Users\\Jos\u{e9}\\O'Brien\\Larp"] {
            let pb = check_path(bench, &mut ok).unwrap_or_else(|e| panic!("{bench}: {e:?}"));
            let cfg = Config { play_install: Some(r"C:\O'Brien\play".into()), bench_root: pb, runs_root: r"D:\Users\O'Brien\runs".into(), presentmon: r"C:\Users\O'Brien\presentmon\PresentMon-2.6.1-x64.exe".into() };
            let text = render(&cfg);
            for field in ["play_install", "bench_root", "runs_root", "presentmon"] {
                assert!(text.lines().any(|l| l.starts_with(&format!("{field} = \"")) && l.ends_with('"')), "{field} not double-quoted:\n{text}");
            }
            assert_eq!(parse(&text, Some(la), &mut ok).unwrap_or_else(|e| panic!("round trip {bench}: {e:?}")), cfg);
        }
        // Backslash-only escaping still uses the single-quoted form.
        let plain = Config { play_install: None, bench_root: r"D:\Bench Copy\Larp".into(), runs_root: r"D:\Runs".into(), presentmon: r"D:\pm\PresentMon.exe".into() };
        let text = render(&plain);
        assert!(!text.contains('"'), "{text}");
        assert_eq!(parse(&text, Some(la), &mut ok).unwrap(), plain);
    }

    /// S5: a >260-char path with an apostrophe round-trips through config and
    /// a real file can be created under it (skipped when the volume refuses).
    #[test]
    fn long_path_fixture_over_260_chars_round_trips_through_config() {
        let t = mbench_testkit::temp();
        let rel = format!(r"Users\O'Brien\{}", ["long-segment-0123456789abcdef01234567"; 6].join(r"\"));
        let long_plain = format!(r"{}\{rel}\Larp Copy", t.path().display());
        assert!(long_plain.len() > 260, "fixture is only {} chars", long_plain.len());
        if mbench_testkit::try_put_verbatim(t.path(), &format!(r"{rel}\probe.txt"), b"x").is_none() {
            eprintln!("skipped long path fixture: this volume refused a >260-char path");
            return;
        }
        let drive = long_plain.chars().next().unwrap();
        let mut ok = move |d: char| d == drive;
        let pb = check_path(&long_plain, &mut ok).unwrap_or_else(|e| panic!("{long_plain}: {e:?}"));
        assert_eq!(pb, PathBuf::from(&long_plain));
        let other = format!(r"{drive}:\Runs");
        let pm = format!(r"{drive}:\pm\PresentMon.exe");
        let cfg = Config { play_install: None, bench_root: pb, runs_root: other.into(), presentmon: pm.into() };
        let text = render(&cfg);
        assert_eq!(parse(&text, Some(Path::new(r"C:\Users\u\AppData\Local")), &mut ok).unwrap(), cfg);
    }
}
