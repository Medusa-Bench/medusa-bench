// SPDX-License-Identifier: GPL-3.0-or-later
//! The places the runner uses. The pins, marker name, allowlist and tool
//! are compiled in (SECV11); nothing on the CLI or in the env overrides
//! them. The test root and runs folder come from the per-user setup file
//! (`mbench_detect::config`, install wizard W0), with the developer's own
//! layout as the default; a bad file or a root equal to the play install
//! (or the main install) is refused. Tests reach the
//! library through [`Paths::for_test`], which exists only under `cfg(test)`
//! or the `testkit` feature.

use crate::{refuse, Refusal, Res};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The developer's own play install ("main install"): never read, written or launched (E2-2).
/// Developer builds only: set the build-time variable `MBENCH_DEV_MAIN_ROOT` to that folder
/// (for example `$env:MBENCH_DEV_MAIN_ROOT = 'D:\Games\Test\main'; cargo build --release`).
/// Normal builds leave it unset, so no personal folder is compiled into the programs; whatever
/// install the user configured as the play install is always refused by the general rule
/// (`play_install` in the setup file: saveguard, the runtime check and `run-test.ps1`).
/// Empty = no developer main install. The check is [`is_main`].
pub const MAIN_ROOT: &str = match option_env!("MBENCH_DEV_MAIN_ROOT") {
    Some(s) => s,
    None => "",
};
/// The sweep lock (SECV11-1).
pub const MUTEX_NAME: &str = r"Local\lbench-sweep-v1";
/// The durable marker's file name in [`RUNS_DIR`] (SECV11-2).
pub const MARKER_NAME: &str = "sweep-armed.json";
/// The launch tool, compiled in from this crate's own checkout (the
/// `run-test.ps1` beside the `target\release\mbench.exe` it invokes).
pub const TOOL_REL: &str = r"tools\run-test.ps1";
/// After every tool exit the runner waits this long for no test-copy game.
pub const POST_EXIT_WAIT: Duration = Duration::from_secs(30);

/// The writable set: exactly two paths, relative to the test root (R1,
/// PV11-2 step 0: `<id>` = `7952987A`). Index = allowlist index.
pub const ALLOWLIST: [&str; 2] = [r"bin\OptiScaler.ini", r"data\7952987A\settings.ini"];

/// The tool command: an absolute exe and its fixed leading arguments.
#[derive(Debug, Clone)]
pub struct ToolCmd {
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// The file whose sha256 goes into the journal header (the tool script).
    pub script: PathBuf,
    /// Production commands carry the trusted app root so `run_tool` re-checks
    /// the script identity right before the spawn (narrows the swap window).
    pub app_root: Option<PathBuf>,
}

/// Every place and timing the runner uses.
#[derive(Debug, Clone)]
pub struct Paths {
    pub test_root: PathBuf,
    pub runs_dir: PathBuf,
    pub tool: ToolCmd,
    pub mutex_name: String,
    pub post_exit_wait: Duration,
    /// Unit of every per-launch timeout in the spec (minutes in production).
    pub minute: Duration,
}

/// The fixed leading arguments of the powershell tool command (P1-5).
fn tool_args(script: &Path) -> Vec<String> {
    vec!["-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), script.to_string_lossy().into_owned()]
}

/// A drive-absolute path: `X:\...` or `X:/...` (optionally `\\?\`), never a
/// drive-relative form like `C:foo` (which resolves against the process
/// current directory).
fn is_drive_absolute(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// P1-5 script-identity rule for `-ExecutionPolicy Bypass`: Bypass is added
/// ONLY for our own launch script. `script` must name exactly
/// `<app_root>\tools\run-test.ps1` (`TOOL_REL`), where `app_root` is the
/// canonical app root [`repo_root`] resolved the script from (never a folder
/// derived from the script itself); the `tools` folder must be a plain folder,
/// the script a plain (non-reparse, non-offline) file, and both must resolve
/// inside `app_root` after canonicalisation. A missing file, a link, junction
/// or reparse point, another file name or a path outside the app root is
/// refused with an actionable error: no Bypass, no spawn. Bypass applies to
/// this one child process only; the system execution policy is never changed.
pub fn check_tool_script(app_root: &Path, script: &Path) -> Res<PathBuf> {
    let expected = app_root.join(TOOL_REL);
    if !is_drive_absolute(app_root) || !is_drive_absolute(script) || !is_drive_absolute(&expected) {
        return refuse(crate::codes::TOOL_FAILED, "the launch tool script is not an absolute drive path; restore tools\\run-test.ps1 in the app folder");
    }
    let (Some(sn), Some(en)) = (norm(&script.to_string_lossy()), norm(&expected.to_string_lossy())) else {
        return refuse(crate::codes::TOOL_FAILED, "the launch tool script is not an absolute drive path; restore tools\\run-test.ps1 in the app folder");
    };
    if sn != en {
        return refuse(crate::codes::TOOL_FAILED, "the launch tool is not the app's own tools\\run-test.ps1; refusing to run another script with ExecutionPolicy Bypass");
    }
    if !mbench_detect::fsread::is_plain_dir(&app_root.join("tools")) || !mbench_detect::fsread::is_plain_file(&expected) {
        return refuse(crate::codes::TOOL_FAILED, "tools\\run-test.ps1 in the app folder is missing or is not a plain file (link, junction or reparse point); restore it or reinstall the app");
    }
    let canon = |p: &Path| std::fs::canonicalize(p).ok().and_then(|c| norm(&c.to_string_lossy()));
    let (Some(cr), Some(cs), Some(cc)) = (canon(app_root), canon(&expected), canon(script)) else {
        return refuse(crate::codes::TOOL_FAILED, "the launch tool script path could not be resolved; restore tools\\run-test.ps1 in the app folder");
    };
    let want = format!("{}\\{}", cr.trim_end_matches('\\'), TOOL_REL.to_ascii_lowercase());
    if cs != cc || cs != want || !is_under_or_eq(&cs, &cr) {
        return refuse(crate::codes::TOOL_FAILED, "the launch tool script resolves outside the app folder; restore tools\\run-test.ps1 or reinstall the app");
    }
    Ok(expected)
}

/// The one builder of the powershell tool command: `<system
/// powershell.exe> -NoProfile -NonInteractive -ExecutionPolicy Bypass -File
/// <script>`. `app_root` is the canonical app root [`repo_root`] resolved
/// (production passes it); [`check_tool_script`] must pass first, so Bypass is
/// only ever passed to the app's own plain `tools\run-test.ps1`, never to a
/// caller-supplied arbitrary script. On a failed check the call refuses: no
/// Bypass and no spawn. The system execution policy is never changed.
pub fn tool_cmd(app_root: &Path, script: &Path) -> Res<ToolCmd> {
    let script = check_tool_script(app_root, script)?;
    let exe = crate::spawn::powershell_path()?;
    Ok(ToolCmd { exe, args: tool_args(&script), script, app_root: Some(app_root.to_path_buf()) })
}

impl Paths {
    /// The production set. The tool is spawned as
    /// `<GetSystemDirectoryW()>\WindowsPowerShell\v1.0\powershell.exe
    /// -NoProfile -NonInteractive -ExecutionPolicy Bypass -File
    /// <repo>\tools\run-test.ps1` (R1.2a, SECV1-15, P1-5) through
    /// [`tool_cmd`]; `%SystemRoot%`, `%windir%` and `PATH` are never read.
    pub fn production() -> Res<Paths> {
        let cfg = configured()?;
        let root = try_repo_root().ok_or_else(|| Refusal::new(crate::codes::SWEEP_PATH_REFUSED, "the benchmark packs and tools are missing beside this program"))?;
        let tool = tool_cmd(&root, &root.join(TOOL_REL))?;
        Ok(Paths { test_root: cfg.bench_root, runs_dir: cfg.runs_root, tool, mutex_name: MUTEX_NAME.to_string(), post_exit_wait: POST_EXIT_WAIT, minute: Duration::from_secs(60) })
    }

    pub fn marker(&self) -> PathBuf {
        self.runs_dir.join(MARKER_NAME)
    }

    /// Absolute path of allowlist index `idx`.
    pub fn target(&self, idx: usize) -> PathBuf {
        self.test_root.join(ALLOWLIST[idx])
    }

    /// `runs\<date>\sweep-<runid>` (the sweep folder: backups, journal, reports).
    pub fn sweep_dir(&self, date: &str, run: &crate::RunId) -> PathBuf {
        self.runs_dir.join(date).join(format!("sweep-{}", run.hex()))
    }
}

#[cfg(any(test, feature = "testkit"))]
impl Paths {
    /// The test-only path set (fake package tree, fake runs folder, fake
    /// tool, a per-test mutex name, short waits). The fake tool is a plain
    /// test exe, not the powershell command built by [`tool_cmd`].
    pub fn for_test(test_root: &Path, runs_dir: &Path, tool_exe: &Path, tool_args: Vec<String>, mutex_name: &str) -> Paths {
        Paths {
            test_root: test_root.to_path_buf(),
            runs_dir: runs_dir.to_path_buf(),
            tool: ToolCmd { exe: tool_exe.to_path_buf(), args: tool_args, script: tool_exe.to_path_buf(), app_root: None },
            mutex_name: mutex_name.to_string(),
            post_exit_wait: Duration::from_secs(3),
            minute: Duration::from_millis(1000),
        }
    }
}

/// The refusal detail when no marked benchmark copy is set up yet (no setup
/// file and no copy made, or a copy without mbench's marker). `mbench recover`
/// treats this state as a calm no-op ("nothing to recover").
pub const NO_MARKER_DETAIL: &str = "NO_MARKER: the benchmark copy has no mbench marker";

/// True when `e` is the "no marked benchmark copy yet" refusal (a clean
/// profile before setup): callers that can do nothing without a copy treat it
/// as an empty state instead of an error.
pub fn unconfigured(e: &crate::Refusal) -> bool {
    e.code == crate::codes::SWEEP_PATH_REFUSED && e.detail == NO_MARKER_DETAIL
}

/// The setup file's paths, checked: the benchmark copy is never the main
/// install and never the play install (the file parser refuses overlap
/// with `play_install`; this adds the compiled-in main-install check). For a
/// selected `--runtime` runner the benchmark copy/marker is not needed: pass
/// `require_marker = false` (the runtime is still checked before any launch).
/// A damaged setup file keeps its own `CONFIG_*` code so the launcher shows a
/// setup problem rather than an internal tool error.
pub fn configured_from(la: Option<&Path>, drive_ok: &mut dyn FnMut(char) -> bool, require_marker: bool) -> Res<mbench_detect::config::Config> {
    let cfg = mbench_detect::config::load_from(la, drive_ok).map_err(|e| crate::Refusal::new(e.code(), e.plain().to_string()))?;
    let (b, r) = (cfg.bench_root.to_string_lossy(), cfg.runs_root.to_string_lossy());
    if is_main(&b) || is_main(&r) {
        return refuse(crate::codes::SWEEP_PATH_REFUSED, "a path in the main install");
    }
    if let Some(p) = &cfg.play_install {
        let ps = p.to_string_lossy();
        if path_overlaps(&b, &ps) || path_overlaps(&r, &ps) {
            return refuse(crate::codes::SWEEP_PATH_REFUSED, "a path inside or around the play install");
        }
    }
    if require_marker && mbench_detect::config::read_marker(&cfg.bench_root).is_none() {
        return refuse(crate::codes::SWEEP_PATH_REFUSED, NO_MARKER_DETAIL);
    }
    Ok(cfg)
}

/// [`configured_from`] for the setup file of this machine (a benchmark copy marker is required).
pub fn configured() -> Res<mbench_detect::config::Config> {
    let env = mbench_detect::sys::host_env();
    let mut drive_ok = mbench_detect::sys::drive_is_fixed;
    configured_from(env.local_appdata.as_deref(), &mut drive_ok, true)
}

/// [`configured`] for a run with a selected runner (`--runtime`): the benchmark copy is optional.
pub fn configured_runtime() -> Res<mbench_detect::config::Config> {
    let env = mbench_detect::sys::host_env();
    let mut drive_ok = mbench_detect::sys::drive_is_fixed;
    configured_from(env.local_appdata.as_deref(), &mut drive_ok, false)
}

/// `a` and `b` equal, one inside the other or overlapping (component-wise, normalised).
fn path_overlaps(a: &str, b: &str) -> bool {
    match (norm(a), norm(b)) {
        (Some(x), Some(y)) => {
            let (xs, ys) = (x.trim_end_matches('\\'), y.trim_end_matches('\\'));
            x == y || x.starts_with(&format!("{ys}\\")) || y.starts_with(&format!("{xs}\\"))
        }
        _ => false,
    }
}

/// The fixed folder of the one-program release layout (0.1.1): the zip's top
/// folder holds only the launcher (`MedusaBench.exe`) and `README.txt`; the
/// tool, helper, packs, tools, bundle and texts are in `<top>\app\`.
pub const APP_SUBDIR: &str = "app";

/// `<exe_dir>\app` when it is a plain folder (not a junction, link or other
/// reparse point) that holds a plain `mbench.exe`: the one-program release
/// layout. One fixed relative path below the program's own folder; nothing is
/// searched (no PATH, working directory, parent folder, registry or env).
pub fn app_subdir(exe_dir: &Path) -> Option<PathBuf> {
    let app = exe_dir.join(APP_SUBDIR);
    (mbench_detect::fsread::is_plain_dir(&app) && mbench_detect::fsread::is_plain_file(&app.join("mbench.exe"))).then_some(app)
}

/// Which of the three accepted layouts an [`AppRoot`] was found by. Nothing
/// else is ever a root: there is no walk up the parent folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootShape {
    /// (a) The one-program release layout seen from the launcher: the root is
    /// `<exe dir>\app` ([`app_subdir`]).
    App,
    /// (a)/(b) The program's own folder: the runner or helper inside a 0.1.1
    /// `app` folder, or the flat 0.1.0 layout (launcher, runner, packs and
    /// tools side by side).
    Own,
    /// (c) A source checkout: the exe sits in `<checkout>\target\release` or
    /// `<checkout>\target\debug`, and the checkout holds the app files and a
    /// cargo workspace manifest ([`has_workspace_marker`]).
    Checkout,
}

/// The app root of a program and the layout it was found by. Built only by
/// [`resolve_app_root`], so a [`RootShape::Checkout`] root (the only one that
/// allows `target\release\mbench.exe`) always passed the checkout rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRoot {
    root: PathBuf,
    shape: RootShape,
    exe_dir: PathBuf,
}

impl AppRoot {
    /// The folder holding `packs\` and `tools\run-test.ps1`.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// The layout the root was found by.
    pub fn shape(&self) -> RootShape {
        self.shape
    }
    /// The folder of the program image the root was resolved from.
    pub fn exe_dir(&self) -> &Path {
        &self.exe_dir
    }
}

/// The app root of the running program ([`resolve_app_root`] on the folder of
/// its own image), resolved once. `None` when the app files are not in one of
/// the three accepted places (the launcher shows a plain missing-files message;
/// the runner refuses with `APP_FILES_MISSING`).
pub fn try_app_root() -> Option<AppRoot> {
    static ROOT: std::sync::OnceLock<Option<AppRoot>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        exe.parent().and_then(resolve_app_root)
    })
    .clone()
}

/// The folder of [`try_app_root`].
pub fn try_repo_root() -> Option<PathBuf> {
    try_app_root().map(|r| r.root)
}

/// [`try_repo_root`]; an empty path when the app files are missing (never
/// joined into a lookup: callers check [`repo_root_ok`] first).
pub fn repo_root() -> PathBuf {
    try_repo_root().unwrap_or_default()
}

/// True when `root` holds the launcher's `packs` folder and `tools\run-test.ps1`.
pub fn repo_root_ok(root: &Path) -> bool {
    !root.as_os_str().is_empty() && mbench_detect::fsread::is_plain_dir(&root.join("packs")) && mbench_detect::fsread::is_plain_file(&root.join("tools").join("run-test.ps1"))
}

/// An absolute path made only of a drive or UNC prefix, a root and at least
/// one plain name (no `.` or `..`), and not a volume root itself: never a
/// drive root (`D:\`) or a share root (`\\server\share`), where other local
/// accounts may be able to create folders.
fn is_program_folder(p: &Path) -> bool {
    use std::path::Component;
    p.is_absolute() && p.components().all(|c| matches!(c, Component::Prefix(_) | Component::RootDir | Component::Normal(_))) && p.components().any(|c| matches!(c, Component::Normal(_)))
}

/// The largest `Cargo.toml` read when looking for the workspace marker.
const WORKSPACE_MANIFEST_CAP: u64 = 256 * 1024;

/// True when `root\Cargo.toml` is a plain file (at most 256 KiB, UTF-8) with a
/// `[workspace]` table header on a line of its own (a trailing `#` comment is
/// allowed): the marker of a source checkout. A release folder never holds a
/// `Cargo.toml`. `tools\run-test.ps1` (`Get-MbenchExeDecision`) uses the same rule.
pub fn has_workspace_marker(root: &Path) -> bool {
    let Ok(bytes) = mbench_detect::fsread::read_capped(&root.join("Cargo.toml"), WORKSPACE_MANIFEST_CAP) else {
        return false;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    text.lines().any(|l| l.split('#').next().unwrap_or("").trim() == "[workspace]")
}

/// Shape (c): `exe_dir` is `<checkout>\target\release` or
/// `<checkout>\target\debug` (names compared without case; `target` and the
/// profile folder plain folders, not links), and `<checkout>` is a program
/// folder holding the app files and the workspace marker.
fn checkout_root(exe_dir: &Path) -> Option<PathBuf> {
    let profile = exe_dir.file_name()?.to_str()?;
    if !(profile.eq_ignore_ascii_case("release") || profile.eq_ignore_ascii_case("debug")) {
        return None;
    }
    let target = exe_dir.parent()?;
    if !target.file_name()?.to_str()?.eq_ignore_ascii_case("target") {
        return None;
    }
    let root = target.parent()?;
    let ok = is_program_folder(root) && mbench_detect::fsread::is_plain_dir(target) && mbench_detect::fsread::is_plain_dir(exe_dir) && repo_root_ok(root) && has_workspace_marker(root);
    ok.then(|| root.to_path_buf())
}

/// The app root for a program whose image is in `exe_dir`. Exactly three
/// shapes are accepted, tried in this order, and nothing else (no walk up the
/// parent folders, no PATH, working directory, registry or environment):
///
/// 1. [`RootShape::App`][]: `exe_dir\app` is the one-program layout
///    ([`app_subdir`]); the root is that `app` folder, and only when it holds
///    the app files (no fallback that mixes layouts, so a stale flat 0.1.0
///    folder around it is never used);
/// 2. [`RootShape::Own`][]: `exe_dir` itself holds a plain `packs` folder and a
///    plain `tools\run-test.ps1` (the runner and helper in `app`, or a flat
///    0.1.0 folder);
/// 3. [`RootShape::Checkout`][]: [`checkout_root`].
///
/// `exe_dir` must be an absolute program folder that is not a drive or share
/// root, and so is every root.
pub fn resolve_app_root(exe_dir: &Path) -> Option<AppRoot> {
    if !is_program_folder(exe_dir) {
        return None;
    }
    let found = |root: PathBuf, shape: RootShape| Some(AppRoot { root, shape, exe_dir: exe_dir.to_path_buf() });
    if let Some(app) = app_subdir(exe_dir) {
        return if repo_root_ok(&app) { found(app, RootShape::App) } else { None };
    }
    if repo_root_ok(exe_dir) {
        return found(exe_dir.to_path_buf(), RootShape::Own);
    }
    checkout_root(exe_dir).and_then(|root| found(root, RootShape::Checkout))
}

/// The folder of [`resolve_app_root`].
#[cfg(test)]
fn resolve_root(exe_dir: &Path) -> Option<PathBuf> {
    resolve_app_root(exe_dir).map(|r| r.root)
}

/// A final path in comparison form (SECV11-10): `\\?\` stripped, `/` as
/// `\`, ASCII lower case. A `\\?\UNC\` or other device path gives `None`.
pub fn norm(p: &str) -> Option<String> {
    let s = p.replace('/', "\\");
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => rest.to_string(),
        Some(_) => return None,
        None if s.starts_with(r"\\") => return None,
        None => s,
    };
    let s = s.trim_end_matches('\\').to_ascii_lowercase();
    if s.len() < 2 || s.as_bytes()[1] != b':' {
        return None;
    }
    Some(if s.len() == 2 { format!("{s}\\") } else { s })
}

/// `p` equals `root` or lies below it (equal-or-separator-prefix, on the
/// normalised form; never a substring test). Unnormalisable → `false`.
pub fn is_under_or_eq(p: &str, root: &str) -> bool {
    match (norm(p), norm(root)) {
        (Some(p), Some(r)) => p == r || p.starts_with(&format!("{}\\", r.trim_end_matches('\\'))),
        _ => false,
    }
}

/// SECV11-10: equals the main install `root` or starts with it plus a separator.
/// An unnormalisable path counts as main (fail closed). `root` empty = no main install.
pub fn is_main_in(p: &str, root: &str) -> bool {
    norm(p).is_none() || (!root.is_empty() && is_under_or_eq(p, root))
}

/// [`is_main_in`] against the developer main install ([`MAIN_ROOT`]; empty in normal builds).
pub fn is_main(p: &str) -> bool {
    is_main_in(p, MAIN_ROOT)
}

/// Component-wise overlap with the main install `root`: equal, inside it or holding it.
/// An unnormalisable path counts as overlap (fail closed). `root` empty = no overlap.
pub fn is_main_overlap_in(p: &str, root: &str) -> bool {
    match norm(p) {
        None => true,
        Some(_) if root.is_empty() => false,
        Some(n) => match norm(root) {
            None => true,
            Some(m) => {
                let (ns, ms) = (n.trim_end_matches('\\'), m.trim_end_matches('\\'));
                n == m || n.starts_with(&format!("{ms}\\")) || m.starts_with(&format!("{ns}\\"))
            }
        },
    }
}

/// [`is_main_overlap_in`] against the developer main install ([`MAIN_ROOT`]; empty in normal builds).
pub fn is_main_overlap(p: &str) -> bool {
    is_main_overlap_in(p, MAIN_ROOT)
}

/// Refuse a target that is main or not under the test root.
pub fn check_writable(p: &Path, test_root: &Path) -> Res<()> {
    let s = p.to_string_lossy();
    if is_main(&s) {
        return refuse(crate::codes::SWEEP_PATH_REFUSED, "a path in the main install");
    }
    if !is_under_or_eq(&s, &test_root.to_string_lossy()) || norm(&s) == norm(&test_root.to_string_lossy()) {
        return refuse(crate::codes::SWEEP_PATH_REFUSED, "not below the test root");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_testkit as tk;

    fn app(root: &Path) {
        tk::mkdir(root, "packs");
        tk::put(root, "tools/run-test.ps1", b"# test");
    }

    /// A source checkout: the app files and the cargo workspace manifest.
    fn checkout(root: &Path) {
        app(root);
        tk::put(root, "Cargo.toml", b"# SPDX-License-Identifier: GPL-3.0-or-later\n[workspace]\nresolver = \"2\"\nmembers = [\"crates/x\"]\n");
    }

    /// Everything a planted ancestor folder could offer: app files, a workspace
    /// manifest, a runner in `target\release` and one beside them.
    fn plant(dir: &Path) {
        checkout(dir);
        tk::put(dir, "target/release/mbench.exe", b"MZ planted");
        tk::put(dir, "target/debug/mbench.exe", b"MZ planted");
        tk::put(dir, "mbench.exe", b"MZ planted");
    }

    #[test]
    fn resolve_root_finds_a_flat_release_app_and_a_checkout_target_dir() {
        let t = tk::temp();
        let app_root = t.path().join("MedusaBench");
        app(&app_root);
        // Flat release layout: the exe sits in the app root.
        assert_eq!(resolve_root(&app_root).as_deref(), Some(app_root.as_path()));
        assert_eq!(resolve_app_root(&app_root).map(|r| r.shape()), Some(RootShape::Own));
        // Source checkout layout: the exe sits in <root>\target\release or target\debug.
        let repo = t.path().join("Repo");
        checkout(&repo);
        for profile in ["release", "debug", "Release"] {
            tk::mkdir(&repo, &format!("target/{profile}"));
            let dir = repo.join("target").join(profile);
            let r = resolve_app_root(&dir).expect("checkout shape");
            assert_eq!((r.root(), r.shape(), r.exe_dir()), (repo.as_path(), RootShape::Checkout, dir.as_path()), "{profile}");
        }
        // Not the profile folder itself: target\debug\deps, target, other names.
        for sub in ["target/debug/deps", "target", "target/other", "build/release"] {
            tk::mkdir(&repo, sub);
            assert_eq!(resolve_root(&repo.join(sub)), None, "{sub}");
        }
        // An unrelated folder outside any app root finds nothing.
        tk::mkdir(t.path(), "other/bin");
        let other = t.path().join("other").join("bin");
        assert_eq!(resolve_root(&other), None);
    }

    /// I-1 (0.1.1 security check): no walk up the parent folders. A launcher
    /// alone in a folder (or beside an `app` folder without its runner, or a
    /// runner whose `app` folder lacks the tool script) never takes a planted
    /// ancestor (1 to 6 levels up) as its root, so no runner or script path
    /// outside the program folder is ever built.
    #[test]
    fn resolve_root_never_uses_a_planted_ancestor() {
        let t = tk::temp();
        // t\L0\L1\...\L6\Prog, every Lk planted (and t itself).
        plant(t.path());
        let mut dir = t.path().to_path_buf();
        for k in 0..=6 {
            dir = dir.join(format!("L{k}"));
            plant(&dir);
        }
        let prog = dir.join("Prog");
        // The launcher alone.
        tk::put(&prog, "MedusaBench.exe", b"MZ launcher");
        assert_eq!(resolve_app_root(&prog), None);
        // `app` present but `app\mbench.exe` missing (quarantined), with the app files.
        let app_dir = prog.join(APP_SUBDIR);
        app(&app_dir);
        assert_eq!(resolve_app_root(&prog), None);
        // A folder named like a build profile is not a checkout unless its
        // parent is `target`, whatever its ancestors hold.
        tk::mkdir(&prog, "release");
        assert_eq!(resolve_app_root(&prog.join("release")), None);
        // The runner in `app` with `app\tools\run-test.ps1` missing refuses (its
        // ancestors `Prog` and `L6..L0` hold planted scripts).
        tk::put(&app_dir, "mbench.exe", b"MZ runner");
        tk::rmfile(&app_dir.join("tools").join("run-test.ps1"));
        assert_eq!(resolve_app_root(&app_dir), None, "the runner");
        assert_eq!(resolve_app_root(&prog), None, "the launcher: app\\ lacks its files");
        // Restored: the launcher and the runner find app\, never an ancestor.
        tk::put(&app_dir, "tools/run-test.ps1", b"# test");
        assert_eq!(resolve_root(&prog).as_deref(), Some(app_dir.as_path()));
        assert_eq!(resolve_root(&app_dir).as_deref(), Some(app_dir.as_path()));
        // The tool script rule never accepts an ancestor's script for this root.
        assert!(tool_cmd(&app_dir, &dir.join("tools").join("run-test.ps1")).is_err());
    }

    /// Shape (c) needs the workspace marker: a planted `packs` + `tools` +
    /// `target\release` without a cargo workspace manifest is refused, and so is
    /// a manifest that is a package only, too large, a folder or a link.
    #[test]
    fn checkout_shape_requires_the_workspace_marker() {
        let t = tk::temp();
        let repo = t.path().join("Repo");
        app(&repo);
        tk::mkdir(&repo, "target/release");
        let rel = repo.join("target").join("release");
        assert_eq!(resolve_root(&rel), None, "no Cargo.toml");
        for (text, ok) in [
            ("[package]\nname = \"x\"\n", false),
            ("# [workspace]\n", false),
            ("[workspace.dependencies]\n", false),
            ("x = \"[workspace]\"\n", false),
            ("[workspace]\n", true),
            ("  [workspace]   # the members\n", true),
            ("[package]\nname = \"x\"\r\n\r\n[workspace]\r\n", true),
        ] {
            tk::put(&repo, "Cargo.toml", text.as_bytes());
            assert_eq!(has_workspace_marker(&repo), ok, "{text:?}");
            assert_eq!(resolve_root(&rel).is_some(), ok, "{text:?}");
        }
        // Too large (over the cap) or not UTF-8: refused.
        let mut big = b"[workspace]\n".to_vec();
        big.resize(WORKSPACE_MANIFEST_CAP as usize + 1, b' ');
        tk::put(&repo, "Cargo.toml", &big);
        assert!(!has_workspace_marker(&repo));
        tk::put(&repo, "Cargo.toml", b"[workspace]\n\xff\n");
        assert!(!has_workspace_marker(&repo));
        // A folder named Cargo.toml: refused.
        tk::rmfile(&repo.join("Cargo.toml"));
        tk::mkdir(&repo, "Cargo.toml");
        assert_eq!(resolve_root(&rel), None);
        // `target` a junction to a real target folder: refused.
        let real = t.path().join("Real");
        checkout(&real);
        tk::mkdir(&real, "elsewhere/release");
        if tk::try_junction(&real.join("target"), &real.join("elsewhere")) {
            assert!(real.join("target").join("release").is_dir(), "the junction resolves");
            assert_eq!(resolve_root(&real.join("target").join("release")), None, "a reparse point is refused");
        } else {
            eprintln!("skipped: junction not created");
        }
    }

    /// Never a drive root or a share root, as the program folder or as a root,
    /// and no relative, `.` or `..` forms.
    #[test]
    fn program_folder_is_never_a_volume_root_or_relative() {
        for bad in [r"C:\", r"Q:\", "C:", r"\\server\share", r"\\server\share\", r"\\?\C:\", r"relative\dir", r"C:relative", r"C:\x\..", r"\x", ""] {
            assert!(!is_program_folder(Path::new(bad)), "{bad:?}");
            assert_eq!(resolve_app_root(Path::new(bad)), None, "{bad:?}");
        }
        for good in [r"C:\x", r"D:\Games\Medusa Bench", r"\\server\share\x", r"\\?\C:\x"] {
            assert!(is_program_folder(Path::new(good)), "{good:?}");
        }
        // A checkout whose root would be a drive root is refused before any file is read.
        assert_eq!(checkout_root(Path::new(r"C:\target\release")), None);
        assert_eq!(checkout_root(Path::new(r"\\server\share\target\release")), None);
    }

    #[test]
    fn resolve_root_requires_a_plain_file_tool_script() {
        let t = tk::temp();
        let root = t.path().join("App");
        tk::mkdir(&root, "packs");
        // A folder in place of the script is not a plain file.
        tk::mkdir(&root, "tools/run-test.ps1");
        assert_eq!(resolve_root(&root), None);
    }

    /// 0.1.1 one-program layout: `<top>\MedusaBench.exe` + `<top>\app\` (runner, packs, tools).
    fn one_program(top: &Path) -> PathBuf {
        tk::put(top, "MedusaBench.exe", b"MZ launcher");
        let dir = top.join(APP_SUBDIR);
        app(&dir);
        tk::put(&dir, "mbench.exe", b"MZ runner");
        dir
    }

    #[test]
    fn resolve_root_one_program_layout_uses_the_app_folder() {
        let t = tk::temp();
        let top = t.path().join("MedusaBench");
        let app = one_program(&top);
        // The launcher in the top folder: the root is <top>\app.
        assert_eq!(app_subdir(&top).as_deref(), Some(app.as_path()));
        assert_eq!(resolve_root(&top).as_deref(), Some(app.as_path()));
        // The runner inside app\ finds the same root (its own folder).
        assert_eq!(resolve_root(&app).as_deref(), Some(app.as_path()));
        assert_eq!(app_subdir(&app), None, "no app\\app");
    }

    #[test]
    fn resolve_root_app_wins_over_a_stale_flat_folder() {
        // 0.1.1 unzipped over a 0.1.0 folder: the old flat files stay beside the launcher.
        let t = tk::temp();
        let top = t.path().join("MedusaBench");
        app(&top);
        tk::put(&top, "mbench.exe", b"MZ old runner");
        let app = one_program(&top);
        assert_eq!(resolve_root(&top).as_deref(), Some(app.as_path()));
        // app\mbench.exe present but app\ lacks its files: refused, never the stale flat root.
        tk::rmdir(&app.join("packs"));
        assert_eq!(resolve_root(&top), None);
    }

    #[test]
    fn resolve_root_refuses_an_app_file_or_link_and_keeps_the_old_layouts() {
        let t = tk::temp();
        // `app` is a file: not the one-program layout; the flat layout beside it still works.
        let flat = t.path().join("Flat");
        app(&flat);
        tk::put(&flat, "app", b"not a folder");
        assert_eq!(app_subdir(&flat), None);
        assert_eq!(resolve_root(&flat).as_deref(), Some(flat.as_path()));
        // `app\mbench.exe` is a folder: refused.
        let odd = t.path().join("Odd");
        app(&odd);
        tk::mkdir(&odd, "app/mbench.exe");
        assert_eq!(app_subdir(&odd), None);
        assert_eq!(resolve_root(&odd).as_deref(), Some(odd.as_path()));
        // `app` is a junction to a real app folder: never followed.
        let real = t.path().join("Elsewhere");
        let real_app = one_program(&real);
        let linked = t.path().join("Linked");
        tk::mkdir(t.path(), "Linked");
        if tk::try_junction(&linked.join(APP_SUBDIR), &real_app) {
            assert!(real_app.join("mbench.exe").is_file(), "the junction resolves");
            assert_eq!(app_subdir(&linked), None, "a reparse point is refused");
            assert_eq!(resolve_root(&linked), None);
        } else {
            eprintln!("skipped: junction not created");
        }
        // Developer layout: target\release under a checkout, no app folder.
        let repo = t.path().join("Repo");
        checkout(&repo);
        tk::mkdir(&repo, "target/release");
        assert_eq!(resolve_root(&repo.join("target").join("release")).as_deref(), Some(repo.as_path()));
    }

    /// P1-5: the one builder adds `-ExecutionPolicy Bypass` only after the
    /// script-identity check, with the fixed flag order.
    #[test]
    fn tool_cmd_adds_bypass_after_the_identity_check_with_exact_args() {
        let t = tk::temp();
        let root = t.path().join("App");
        app(&root);
        let script = root.join("tools").join("run-test.ps1");
        let tool = tool_cmd(&root, &script).expect("the app's own plain tool script is accepted");
        assert_eq!(tool.exe, crate::spawn::powershell_path().unwrap());
        assert_eq!(tool.script, script);
        let want = vec!["-NoProfile".to_string(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), script.to_string_lossy().into_owned()];
        assert_eq!(tool.args, want);
    }

    /// P1-5: anything but the app's own plain `tools\run-test.ps1` is refused
    /// with an actionable error (no Bypass, no spawn).
    #[test]
    fn tool_cmd_refuses_missing_wrong_name_outside_and_reparse_scripts() {
        let t = tk::temp();
        // Missing script (and missing tools folder).
        let empty = t.path().join("Empty");
        tk::mkdir(&empty, "tools");
        let e = tool_cmd(&empty, &empty.join("tools").join("run-test.ps1")).unwrap_err();
        assert_eq!(e.code, crate::codes::TOOL_FAILED);
        assert!(e.detail.contains("tools\\run-test.ps1"), "{e}");

        // Wrong name: a plain script in the app's tools folder is not accepted.
        let wrong = t.path().join("Wrong");
        tk::mkdir(&wrong, "tools");
        tk::put(&wrong, "tools/other.ps1", b"# test");
        let e = tool_cmd(&wrong, &wrong.join("tools").join("other.ps1")).unwrap_err();
        assert!(e.detail.contains("tools\\run-test.ps1"), "{e}");

        // A plain run-test.ps1 outside the tools folder (flat in the app root).
        let flat = t.path().join("Flat");
        tk::mkdir(&flat, "tools");
        tk::put(&flat, "run-test.ps1", b"# test");
        assert!(tool_cmd(&flat, &flat.join("run-test.ps1")).is_err());

        // Another app's identical script: outside this app root.
        let other = t.path().join("Other");
        app(&other);
        assert!(tool_cmd(&flat, &other.join("tools").join("run-test.ps1")).is_err());
        assert!(tool_cmd(&other, &flat.join("tools").join("other.ps1")).is_err());

        // Reparse point: the app's `tools` folder is a junction to a plain
        // folder holding run-test.ps1; refused even though the name matches.
        let real = t.path().join("RealApp");
        app(&real);
        let linked = t.path().join("LinkedApp");
        tk::mkdir(&linked, "packs");
        if tk::try_junction(&linked.join("tools"), &real.join("tools")) {
            let e = tool_cmd(&linked, &linked.join("tools").join("run-test.ps1")).unwrap_err();
            assert_eq!(e.code, crate::codes::TOOL_FAILED);
        } else {
            eprintln!("skipped junction case: this OS refused to create a junction");
        }

        // Relative paths are never accepted, including drive-relative `C:foo`
        // forms (which resolve against the process current directory).
        assert!(tool_cmd(Path::new(r"relative\app"), Path::new(r"relative\app\tools\run-test.ps1")).is_err());
        assert!(tool_cmd(Path::new(r"C:relative\app"), Path::new(r"C:relative\app\tools\run-test.ps1")).is_err());
        assert!(tool_cmd(Path::new(r"C:"), Path::new(r"C:\tools\run-test.ps1")).is_err());
    }

    /// P1-5 (advisory): the script identity is checked again right before the
    /// spawn, so a script removed or swapped for a junction after the builder
    /// ran is refused with no process started.
    #[test]
    fn tool_cmd_rechecks_the_script_identity_at_spawn() {
        let t = tk::temp();
        let root = t.path().join("App");
        app(&root);
        let mut tool = tool_cmd(&root, &root.join("tools").join("run-test.ps1")).expect("plain app script");
        // Removed after the build: run_tool refuses before spawning.
        tk::mv(&root.join("tools").join("run-test.ps1"), &root.join("moved-script.ps1"));
        let e = crate::spawn::run_tool(&tool, &[], std::time::Duration::from_secs(10)).unwrap_err();
        assert_eq!(e.code, crate::codes::TOOL_FAILED);
        assert!(e.detail.contains("tools\\run-test.ps1"), "{e}");
        // Swapped for a junction to another folder holding run-test.ps1:
        // the re-check refuses it too.
        let other = t.path().join("Other");
        let marker = t.path().join("spawned.txt");
        tk::mkdir(&other, "tools");
        tk::put(&other, "tools/run-test.ps1", format!("[System.IO.File]::WriteAllText('{}', 'SPAWNED')", marker.display()).as_bytes());
        tk::mv(&root.join("tools"), &root.join("tools-moved"));
        if tk::try_junction(&root.join("tools"), &other.join("tools")) {
            let e = crate::spawn::run_tool(&tool, &[], std::time::Duration::from_secs(10)).unwrap_err();
            assert_eq!(e.code, crate::codes::TOOL_FAILED);
            assert!(!marker.exists(), "the swapped script must not run");
        } else {
            eprintln!("skipped junction swap case: this OS refused to create a junction");
        }
        // A tool command from a fake/test path carries no app root and is not re-checked.
        tool.app_root = None;
        assert!(tool.app_root.is_none());
    }

    /// S0 "not the dev PC": other drives, spaces, non-ASCII, apostrophe, UNC,
    /// `\\?\` and >260-char segments decide on the path text alone.
    #[test]
    fn norm_and_is_under_or_eq_cover_other_drives_spaces_unicode_apostrophe_unc_device_and_long_paths() {
        // Other drive letters D: and E:, either separator, trailing separator.
        assert_eq!(norm(r"D:\Games\Larp"), Some(r"d:\games\larp".into()));
        assert_eq!(norm("e:/Bench/Copy/"), Some(r"e:\bench\copy".into()));
        assert_eq!(norm("D:"), Some(r"d:\".into()));
        assert!(is_under_or_eq(r"D:\Bench\Copy\data\7952987A", r"D:\Bench\Copy"));
        assert!(is_under_or_eq(r"d:/bench/copy/", r"D:\Bench\Copy"));
        assert!(is_under_or_eq(r"D:\", r"d:/"));
        assert!(!is_under_or_eq(r"E:\Bench", r"D:\Bench"));
        assert!(!is_under_or_eq(r"D:\Bench\Copy2", r"D:\Bench\Copy"));
        assert!(!is_under_or_eq(r"D:\Bench\Copy", r"D:\Bench\Copy\data"));
        // A space, a non-ASCII name and an apostrophe in separate paths.
        let spaced = r"E:\Grand Theft Auto VI\bench copy";
        assert_eq!(norm(spaced), Some(spaced.to_ascii_lowercase()));
        assert!(is_under_or_eq(&format!("{spaced}\\data\\1"), spaced));
        assert!(!is_under_or_eq(&format!("{spaced} two"), spaced));
        let uni = "D:\\Users\\Jos\u{e9}\\Juegos\\Larp k\u{f3}pi\u{e4}";
        assert_eq!(norm(&format!("{uni}\\DATA\\")), Some(format!("{}\\data", uni.to_ascii_lowercase())));
        assert!(is_under_or_eq(&format!("{uni}\\data\\1"), uni));
        let apos = r"D:\Users\O'Brien\Larp Copy";
        assert!(is_under_or_eq(&format!("{apos}\\saves"), apos));
        assert!(!is_under_or_eq(&format!("{apos}\\saves"), r"D:\Users\O'Brien\Larp"));
        // `\\?\` drive form normalises; UNC, `\\?\UNC`, `\\.\` and relative forms do not.
        assert_eq!(norm(r"\\?\D:\Bench\Copy"), Some(r"d:\bench\copy".into()));
        assert!(is_under_or_eq(r"\\?\D:\Bench\Copy\data", r"D:\Bench\Copy"));
        assert!(is_under_or_eq(r"D:\Bench\Copy\data", r"\\?\D:\Bench\Copy"));
        for bad in [r"\\server\share\Larp", r"//server/share/Larp", r"\\?\UNC\server\share\Larp", r"\\.\D:\Larp", r"\??\D:\Larp", r"relative\path", r"", r"\Larp"] {
            assert_eq!(norm(bad), None, "{bad:?}");
            assert!(!is_under_or_eq(bad, r"D:\Larp"), "{bad:?}");
            assert!(!is_under_or_eq(r"D:\Larp", bad), "{bad:?}");
        }
        // Long segments: one 300-char component and a chain over 260 chars total.
        let long_seg = "a".repeat(300);
        let long = format!(r"D:\{long_seg}\{long_seg}\Copy");
        assert_eq!(norm(&long), Some(long.to_ascii_lowercase()));
        assert!(is_under_or_eq(&format!("{long}\\data"), &long));
        assert!(!is_under_or_eq(&format!("{long}2"), &long));
        assert!(!is_under_or_eq(&format!("{long}\\data"), &format!("{long}\\data\\x")));
        let chain = format!(r"E:\{}", ["segment-of-40-characters-0123456789abcdef"; 8].join("\\"));
        assert!(chain.len() > 260);
        assert_eq!(norm(&chain), Some(chain.to_ascii_lowercase()));
        assert!(is_under_or_eq(&format!("{chain}\\data\\7952987A\\saves"), &chain));
    }

    /// a6 (S5): a real >260-char path fixture under a temp folder passes the
    /// same norm / is_under_or_eq decisions (skipped if the volume refuses).
    #[test]
    fn long_path_fixture_over_260_chars_uses_the_same_normalisation() {
        let t = tk::temp();
        let rel = format!(r"Users\O'Brien\{}", ["segment-0123456789abcdef01234567"; 6].join(r"\"));
        let created = tk::try_put_verbatim(t.path(), &format!(r"{rel}\probe.txt"), b"x");
        let Some(created) = created else {
            eprintln!("skipped long path fixture: this volume refused a >260-char path");
            return;
        };
        let root = format!(r"{}\{rel}", t.path().display());
        let plain = format!(r"{root}\probe.txt");
        assert!(plain.len() > 260, "{}", plain.len());
        assert!(created.to_string_lossy().contains("O'Brien"));
        assert!(norm(&plain).is_some());
        assert_eq!(norm(&plain), Some(plain.to_ascii_lowercase()));
        assert!(is_under_or_eq(&plain, &root));
        assert!(is_under_or_eq(&plain, &t.path().to_string_lossy()));
        assert!(!is_under_or_eq(&format!("{root}2\\probe.txt"), &root));
        assert!(!is_main_overlap(&plain));
    }

    /// a3/b10: a main-install check is component-wise, accepts slash and `\\?\` forms
    /// of the root, and allows a folder merely named `main` elsewhere. The developer root
    /// is a build-time setting (`MBENCH_DEV_MAIN_ROOT`); with it unset no folder is main.
    #[test]
    fn main_overlap_is_component_wise_and_allows_main_named_folders_elsewhere() {
        let m = r"C:\MedusaBenchTest\Games\main";
        let slash_upper = m.replace('\\', "/").to_ascii_uppercase();
        let mainline = format!("{}line\\x", m);
        for p in [m.to_string(), format!("{m}\\x"), m.replace('\\', "/"), format!("\\\\?\\{m}\\bin\\x"), format!("{slash_upper}/x")] {
            assert!(is_main_in(&p, m) || is_main_overlap_in(&p, m), "{p}");
        }
        let parent = Path::new(m).parent().unwrap().to_string_lossy().into_owned();
        assert!(is_main_overlap_in(&parent, m), "a root holding the main is refused");
        assert!(is_main_overlap_in(Path::new(&parent).parent().unwrap().to_string_lossy().as_ref(), m));
        for ok in [r"C:\Users\main\x".to_string(), r"D:\main\Games\x".to_string(), mainline, r"F:\x\Main\vodka.exe".to_string()] {
            assert!(!is_main_in(&ok, m) && !is_main_overlap_in(&ok, m), "{ok}");
        }
        // Unnormalisable paths fail closed.
        assert!(is_main_in(r"\\server\share\x", m) && is_main_overlap_in(r"\\server\share\x", m));
        assert!(is_main_overlap_in(&format!(r"\\.\{m}"), m));
        // No developer root: nothing is main by path, but unnormalisable paths still fail closed.
        assert!(!is_main(m) && !is_main_overlap(m), "unset developer root");
        assert!(!is_main_overlap(&parent));
        assert!(is_main(r"\\server\share\x") && is_main_overlap(r"\\server\share\x"));
        // A developer root set at build time (only possible in such a build) behaves like `m`.
        if !MAIN_ROOT.is_empty() {
            assert!(is_main(&format!("{MAIN_ROOT}\\x")) && is_main_overlap(MAIN_ROOT));
        }
    }

    #[test]
    fn repo_root_ok_requires_packs_and_the_tool_script() {
        let t = tk::temp();
        assert!(!repo_root_ok(t.path()));
        assert!(!repo_root_ok(Path::new("")));
        app(t.path());
        assert!(repo_root_ok(t.path()));
    }
}
