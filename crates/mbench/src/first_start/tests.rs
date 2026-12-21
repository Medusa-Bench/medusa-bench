// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench setup first-start` over temp trees with a stub launch tool (no game).

use super::*;
use mbench_testkit as tk;

/// The stub tool: records its arguments, then acts per `<tree>\mode.txt`:
/// `create` makes the copy's saves folder and settings.ini (what a first start
/// does) and exits 0; `none` exits 0 without them; `fail` exits 5. Like the
/// real tool, it writes `runs\<date>\<Name>\summary.json` with its stop reason
/// and the game's exit code (`first start done` and 1: the tool closed the game).
/// g10 modes: `crash-driver` makes the files, then the game dies in a graphics
/// driver (crash log entry, exit -1073741819); `crash-plain` makes them, then
/// exits 3 by itself; `crash-nofiles` dies before making them; `late-crash`
/// dies with a crash code after the tool decided to close it; `crash-escape`
/// dies after writing into the user's own data; `nosum` writes no summary.
/// sgv2c F2 modes (the tool's quiet decision itself is probed in run-test-probes.ps1):
/// `prep-quiet` makes the files, then grows the copy's cache folder and ends `first start
/// done`; `prep-limit` grows it and ends `first start still preparing`; `prep-nocache` makes
/// no cache folder; `prep-junction` makes the cache folder a junction to a folder of files.
const STUB: &str = r#"param([string]$Name, [switch]$FirstStart, [int]$MaxWaitWorldMinutes, [string]$LaunchProfileJson, [string]$PlayInstall, [string]$ViceHook, [string]$Director, [switch]$FirstStartAgain)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$mode = (Get-Content -LiteralPath (Join-Path $root 'mode.txt') -TotalCount 1).Trim()
$res = Join-Path $root 'result.txt'
function Write-Sum([string]$Reason, [int]$Code) {
    $d = Join-Path $root ('runs\2026-01-01\' + $Name)
    New-Item -ItemType Directory -Force $d | Out-Null
    [ordered]@{ name = $Name; stop_reason = $Reason; exit_code = $Code } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $d 'summary.json')
}
function New-Files {
    New-Item -ItemType Directory -Force (Join-Path $copy 'data\7952987A\saves') | Out-Null
    Set-Content -LiteralPath (Join-Path $copy 'data\7952987A\settings.ini') -Value '[picture]'
}
function Add-DriverCrash {
    $t = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    Add-Content -LiteralPath (Join-Path $copy 'data\7952987A\crashes.log') -Value @(('unix time ' + $t + ', process 4242'), 'larp: unhandled exception 0xc0000005 at amdxc64.dll+0x1234 (read)', '  #0 amdxc64.dll+0x1234', '  #1 larp.exe+0x99')
}
Add-Content -LiteralPath $res -Value ('name=' + $Name)
Add-Content -LiteralPath $res -Value ('first_start=' + $FirstStart.IsPresent)
Add-Content -LiteralPath $res -Value ('again=' + $FirstStartAgain.IsPresent)
Add-Content -LiteralPath $res -Value ('max_wait=' + $MaxWaitWorldMinutes)
Add-Content -LiteralPath $res -Value ('profile=' + [bool]$LaunchProfileJson)
Add-Content -LiteralPath $res -Value ('play=' + [bool]$PlayInstall)
Add-Content -LiteralPath $res -Value ('plugin=' + ([bool]$ViceHook -or [bool]$Director))
if ($LaunchProfileJson) { Add-Content -LiteralPath $res -Value ('rp=' + (ConvertFrom-Json $LaunchProfileJson).runtime_profile + ' exe=' + (ConvertFrom-Json $LaunchProfileJson).exe) }
$copy = Get-Content -LiteralPath (Join-Path $root 'copy.txt') -TotalCount 1
switch ($mode) {
    'create' {
        Start-Sleep -Milliseconds 300
        New-Item -ItemType Directory -Force (Join-Path $copy 'data\7952987A\saves') | Out-Null
        Set-Content -LiteralPath (Join-Path $copy 'data\7952987A\settings.ini') -Value '[picture]'
        Start-Sleep -Milliseconds 300
        Write-Sum 'first start done' 1
        exit 0
    }
    'crash-driver' { New-Files; Add-DriverCrash; Write-Sum 'exited code -1073741819' -1073741819; exit 0 }
    'crash-plain' { New-Files; Write-Sum 'exited code 3' 3; exit 0 }
    'crash-nofiles' { Write-Sum 'exited code -1073741819' -1073741819; exit 0 }
    'late-crash' { New-Files; Write-Sum 'first start done' -1073741819; exit 0 }
    'nosum' { New-Files; exit 0 }
    { $_ -like 'prep-*' } {
        New-Files
        $cache = Join-Path $copy 'cache'
        if ($mode -eq 'prep-junction') {
            $out = Join-Path $root 'elsewhere'
            New-Item -ItemType Directory -Force $out | Out-Null
            for ($n = 0; $n -lt 3; $n++) { Set-Content -LiteralPath (Join-Path $out ('p' + $n + '.bin')) -Value 'x' }
            New-Item -ItemType Junction -Path $cache -Target $out | Out-Null
        }
        for ($n = 0; $n -lt 6; $n++) {
            if (($mode -eq 'prep-quiet') -or ($mode -eq 'prep-limit')) { New-Item -ItemType Directory -Force (Join-Path $cache 'p') | Out-Null; Set-Content -LiteralPath (Join-Path $cache ('p\s' + $n + '.bin')) -Value 'x' }
            Start-Sleep -Milliseconds 250
        }
        if ($mode -eq 'prep-limit') { Write-Sum 'first start still preparing' 1 } else { Write-Sum 'first start done' 1 }
        exit 0
    }
    'crash-escape' {
        $la = Get-Content -LiteralPath (Join-Path $root 'la.txt') -TotalCount 1
        New-Item -ItemType Directory -Force (Join-Path $la 'larp') | Out-Null
        Set-Content -LiteralPath (Join-Path $la 'larp\escaped.txt') -Value 'x'
        New-Files; Add-DriverCrash; Write-Sum 'exited code -1073741819' -1073741819; exit 0
    }
    'escape' {
        # A generic engine that writes into the user's own data folder (watched root).
        $la = Get-Content -LiteralPath (Join-Path $root 'la.txt') -TotalCount 1
        New-Item -ItemType Directory -Force (Join-Path $la 'larp') | Out-Null
        Set-Content -LiteralPath (Join-Path $la 'larp\escaped.txt') -Value 'x'
        New-Item -ItemType Directory -Force (Join-Path $copy 'data\7952987A\saves') | Out-Null
        Set-Content -LiteralPath (Join-Path $copy 'data\7952987A\settings.ini') -Value '[picture]'
        Write-Sum 'first start done' 1
        exit 0
    }
    'binwrite' {
        # A generic engine that also writes a new file into the recorded bin folder.
        New-Item -ItemType Directory -Force (Join-Path $copy 'data\7952987A\saves') | Out-Null
        Set-Content -LiteralPath (Join-Path $copy 'data\7952987A\settings.ini') -Value '[picture]'
        Set-Content -LiteralPath (Join-Path $copy 'bin\shader.bin') -Value 'x'
        Write-Sum 'first start done' 1
        exit 0
    }
    { $_ -like 'refuse*' } {
        # Defect A (g9): the tool's trap: its error file, then exit 7 (no game process was created)
        # or, for `refuse-ran`, the old exit 1 (the game may have run).
        $la = Get-Content -LiteralPath (Join-Path $root 'la.txt') -TotalCount 1
        if ($mode -eq 'refuse-escape') {
            New-Item -ItemType Directory -Force (Join-Path $la 'larp') | Out-Null
            Set-Content -LiteralPath (Join-Path $la 'larp\escaped.txt') -Value 'x'
        }
        New-Item -ItemType Directory -Force (Join-Path $la 'mbench') | Out-Null
        [IO.File]::WriteAllText((Join-Path $la 'mbench\last-tool-error.txt'), 'refused: BIN_BASELINE_STALE: an old bin-baseline.json does not match this copy; delete it in your mbench data folder (or write it again), then start again | At C:\x\run-test.ps1:1341 char:5')
        if ($mode -eq 'refuse-ran') { exit 1 }
        exit 7
    }
    'none' { exit 0 }
    default { exit 5 }
}
"#;

struct T {
    t: tk::TempDir,
    root: PathBuf,
    app: PathBuf,
}

impl T {
    fn mode(&self, m: &str) {
        tk::put(self.t.path(), "mode.txt", m);
    }
    fn results(&self) -> String {
        std::fs::read_to_string(self.t.path().join("result.txt")).unwrap_or_default()
    }
    fn inputs(&self) -> Inputs {
        let base = self.t.path();
        Inputs {
            root: self.root.clone(),
            layout: saveguard::Layout { pinned_root: self.root.clone(), extra_roots: Vec::new(), main_root: base.join("main-install"), play_install: None, runs_dir: base.join("runs"), lock_name: format!(r"Local\mbench-first-start-test-{}-{}", std::process::id(), base.file_name().unwrap().to_string_lossy()), game_wait: Duration::from_secs(2) },
            app_root: self.app.clone(),
            tool_script: self.app.join(paths::TOOL_REL),
            runs_root: base.join("runs"),
            play_install: None,
            minutes: 1,
            minute: Duration::from_secs(60),
            poll: Duration::from_millis(50),
            report_every: Duration::from_millis(200),
            prep_every: Duration::from_millis(50),
            generic_minutes: None,
            game_running: |_| false,
            screen: || mbench_sweep::screen::DisplayPower::On,
            remote: || false,
            elevated: Some(false),
            env: mbench_vicehook::state::VhEnv { host: mbench_detect::scan::HostEnv { local_appdata: Some(base.join("la")), ..Default::default() }, temp: Some(base.join("tmp")) },
            seam: None,
        }
    }
}

/// `layout`: `larpcity` (LarpCity-style package) or `different-pc` (a copy in a
/// folder with spaces under another parent, like another PC's drive layout).
fn tree(layout: &str) -> T {
    let t = tk::protected_local_temp();
    let parent = if layout == "different-pc" { tk::mkdir(t.path(), "Bench Copies\\Tester PC") } else { t.path().to_path_buf() };
    let root = tk::vh::vh_package(&parent, Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    tk::put(&root, mbench_detect::config::MARKER_NAME, r#"{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"00112233445566778899aabbccddeeff","created":1,"files":1}"#);
    // A first-start copy: the data folder exists (make-copy copies it) but not the saves folder.
    tk::mkdir(&root, "data\\7952987A");
    tk::mkdir(t.path(), "runs");
    let app = tk::mkdir(t.path(), "app");
    tk::put(&app, "tools\\run-test.ps1", STUB);
    tk::put(t.path(), "copy.txt", root.to_string_lossy().as_bytes());
    let tt = T { t, root, app };
    tt.mode("create");
    tt
}

fn go(i: &Inputs) -> (Report, Vec<String>) {
    let mut lines = Vec::new();
    let r = run(i, &mut |l: &str| lines.push(l.to_string()));
    (r, lines)
}

#[test]
fn first_start_launches_the_plain_arm_and_ends_when_the_files_exist() {
    for layout in ["larpcity", "different-pc"] {
        let t = tree(layout);
        assert!(!saveguard::copy_started(&t.root));
        let (r, lines) = go(&t.inputs());
        assert!(matches!(r.result, Ok(Outcome::Done { .. })), "{layout}: {:?}", r.result);
        assert!(r.launched);
        assert!(saveguard::copy_started(&t.root));
        let res = t.results();
        assert!(res.contains("first_start=True") && res.contains("max_wait=1") && res.contains("profile=True") && res.contains("plugin=False"), "{res}");
        assert!(res.contains("name=first-start-"), "{res}");
        assert!(lines.first().is_some_and(|l| l.starts_with("first start: starting the benchmark copy")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("saves and settings found")), "{lines:?}");
        let root_s = t.root.to_string_lossy().to_string();
        assert!(lines.iter().all(|l| !l.contains(&root_s) && !l.contains(":\\")), "no path in a progress line: {lines:?}");
        // Already done: plain, nothing launched again.
        tk::rmfile(&t.t.path().join("result.txt"));
        let (again, _) = go(&t.inputs());
        assert_eq!(again.result, Ok(Outcome::AlreadyDone));
        assert!(!again.launched && t.results().is_empty());
    }
}

#[test]
fn first_start_reports_a_game_that_made_no_files_or_a_failed_tool() {
    let t = tree("larpcity");
    t.mode("none");
    let (r, _) = go(&t.inputs());
    assert_eq!(r.result.unwrap_err().code, "FIRST_START_INCOMPLETE");
    assert!(r.launched);
    t.mode("fail");
    let (r, _) = go(&t.inputs());
    assert_eq!(r.result.unwrap_err().code, "FIRST_START_FAILED");
}

#[test]
fn first_start_refuses_anything_but_the_marked_configured_copy() {
    // Not marked.
    let t = tree("larpcity");
    tk::rmfile(&t.root.join(mbench_detect::config::MARKER_NAME));
    let (r, _) = go(&t.inputs());
    assert_eq!(r.result.unwrap_err().code, "COPY_MARKER_MISSING");
    assert!(!r.launched && t.results().is_empty());
    // Not the configured (pinned) copy: a runner root (VODKA-style) is never started from here.
    let t = tree("larpcity");
    let mut i = t.inputs();
    let vodka = tk::mkdir(t.t.path(), "vodka-test");
    tk::put(&vodka, "vodka.exe", "x");
    i.layout.pinned_root = vodka.clone();
    i.layout.extra_roots = vec![t.root.clone()];
    let (r, _) = go(&i);
    assert_eq!(r.result.unwrap_err().code, codes::SAVES_TARGET_REFUSED);
    assert!(!r.launched && t.results().is_empty());
    // The main install holds it, or it is the play install: refused before any launch.
    let mut i = t.inputs();
    i.layout.main_root = t.t.path().to_path_buf();
    let (r, _) = go(&i);
    assert_eq!(r.result.unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    let mut i = t.inputs();
    i.layout.play_install = Some(t.root.clone());
    let (r, _) = go(&i);
    assert_eq!(r.result.unwrap_err().code, codes::SAVES_MAIN_REFUSED);
    assert!(t.results().is_empty());
}

#[test]
fn first_start_refuses_a_running_game_a_held_lock_elevation_and_a_bad_bound() {
    let t = tree("larpcity");
    let mut i = t.inputs();
    i.game_running = |_| true;
    assert_eq!(go(&i).0.result.unwrap_err().code, "GAME_RUNNING");
    let i = t.inputs();
    let held = spawn::acquire(&i.layout.lock_name).unwrap();
    // The lock is per thread-owned mutex: another thread asks for it.
    let code = std::thread::scope(|s| s.spawn(|| go(&i).0.result.unwrap_err().code).join().unwrap());
    assert_eq!(code, codes::SAVES_BUSY);
    drop(held);
    let mut i = t.inputs();
    i.elevated = Some(true);
    assert_eq!(go(&i).0.result.unwrap_err().code, "ELEVATED");
    let mut i = t.inputs();
    i.minutes = 0;
    assert_eq!(go(&i).0.result.unwrap_err().code, "FIRST_START_ARGS");
    i.minutes = MAX_MINUTES + 1;
    assert_eq!(go(&i).0.result.unwrap_err().code, "FIRST_START_ARGS");
    assert!(t.results().is_empty(), "nothing launched");
}

/// G-2: a screen that is off refuses the first start (larp.exe and generic) before the
/// lock and the launch, with the pack run's sentence; a dimmed screen goes on.
#[test]
fn first_start_refuses_display_off_before_launching() {
    use mbench_sweep::screen::DisplayPower;
    let t = tree("larpcity");
    let mut i = t.inputs();
    i.screen = || DisplayPower::Off;
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!((f.code, f.text.as_str()), (crate::director_run::codes::DISPLAY_OFF, crate::director_run::DISPLAY_OFF_MESSAGE));
    assert!(!r.launched && lines.is_empty() && t.results().is_empty(), "nothing launched: {lines:?}");
    assert!(!saveguard::copy_started(&t.root));
    // A game running is still named first (every earlier refusal stays reachable).
    i.game_running = |_| true;
    assert_eq!(go(&i).0.result.unwrap_err().code, "GAME_RUNNING");
    let (g, seam) = generic_tree(true);
    let mut i = gen_inputs(&g, &seam);
    i.screen = || DisplayPower::Off;
    let r = go(&i).0;
    assert_eq!(r.result.unwrap_err().code, crate::director_run::codes::DISPLAY_OFF);
    assert!(!r.launched && g.results().is_empty() && !marker(&g) && blocked(&g).is_none());
    i.screen = || DisplayPower::Dimmed;
    assert!(matches!(go(&i).0.result, Ok(Outcome::DoneGeneric { .. })), "a dimmed screen goes on");
}

/// 0.1.5: under Remote Desktop the console screen also reads off; the first start names the
/// real cause with the pack run's own sentence, before the screen check, and launches nothing.
#[test]
fn first_start_names_remote_desktop_before_the_screen() {
    use mbench_sweep::screen::DisplayPower;
    let t = tree("larpcity");
    let mut i = t.inputs();
    i.remote = || true;
    i.screen = || DisplayPower::Off;
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!((f.code, f.text.as_str()), (crate::director_run::codes::REMOTE_DESKTOP, crate::director_run::REMOTE_DESKTOP_MESSAGE));
    assert!(!r.launched && lines.is_empty() && t.results().is_empty(), "nothing launched: {lines:?}");
    i.screen = || DisplayPower::On;
    assert_eq!(go(&i).0.result.unwrap_err().code, crate::director_run::codes::REMOTE_DESKTOP);
}

/// S-GENERIC order: a `bin\vespera.exe` copy (never started) with its config in
/// the stand-in `%LOCALAPPDATA%`; the seam pins are the larp tree's, so path A
/// refuses and path B (the v2 record) decides. `accept`: record and accept it.
fn generic_tree(accept: bool) -> (T, crate::director_run::RunSeam) {
    let t = tree("larpcity");
    let base = t.t.path().to_path_buf();
    let title = base.join("Game").join("game_scarlett_master.exe");
    tk::put(&t.root, "bin\\dxgi.dll", tk::optiscaler_dll());
    tk::put(&t.root, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
    tk::put(&t.root, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
    let text = mbench_vicehook::manifest::capture(&t.root, Some(&title)).expect("capture");
    let seam = crate::director_run::RunSeam { pins: mbench_runtime::TestCopyPins::parse(&text).expect("pins"), digest: mbench_vicehook::state::pins_digest(&text) };
    tk::vh::make_generic(&t.root, "vespera.exe");
    let la = tk::mkdir(&base, "la");
    tk::mkdir(&base, "tmp");
    let cfg = mbench_detect::config::Config { bench_root: t.root.clone(), ..mbench_detect::config::defaults_for(&la) };
    tk::put(&la, &mbench_detect::config::config_path(&la).strip_prefix(&la).unwrap().to_string_lossy(), mbench_detect::config::render(&cfg));
    tk::put(&base, "la.txt", la.to_string_lossy().as_bytes());
    if accept {
        let d = record(&t, None).expect("record a never-started generic copy");
        assert!(d.written && !d.consented);
        assert!(record(&t, Some(d.prefix())).unwrap().consented);
    }
    (t, seam)
}

fn record(t: &T, accept: Option<&str>) -> Result<mbench_setup::record::Done, mbench_setup::Refusal> {
    let i = t.inputs();
    mbench_setup::record::record_copy_in(&i.env.host, i.env.temp.clone(), &t.root, accept, mbench_setup::record::Mode::Verb, &mbench_setup::record::Checks { game_running: &|| false, import_save: &mbench_setup::record::no_import })
}

fn gen_inputs(t: &T, seam: &crate::director_run::RunSeam) -> Inputs {
    Inputs { seam: Some(seam.clone()), ..t.inputs() }
}

fn records_dir(t: &T) -> PathBuf {
    mbench_vicehook::record::context(&t.root, Some(&t.t.path().join("la"))).expect("record context").records_dir
}

fn blocked(t: &T) -> Option<String> {
    std::fs::read_to_string(mbench_vicehook::record::context(&t.root, Some(&t.t.path().join("la"))).expect("record context").dir.join(mbench_vicehook::record::BLOCKED_NAME)).ok()
}

fn marker(t: &T) -> bool {
    records_dir(t).join(mbench_sweep::realwatch::RUNNING_NAME).exists()
}

/// S-GENERIC order, the whole way on a synthetic `bin\vespera.exe` copy:
/// make-copy -> record (never started) -> accept -> first start (the generic
/// block, no plugin, under the watch; the engine makes its saves in the copy)
/// -> the record is unchanged and nothing is blocked or left marked; a second
/// first start does nothing.
#[test]
fn generic_first_start_follows_the_order_and_runs_under_the_watch() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::DoneGeneric { .. })), "{:?} {lines:?}", r.result);
    assert!(r.launched && saveguard::copy_started(&t.root));
    let res = t.results();
    assert!(res.contains("first_start=True") && res.contains("plugin=False") && res.contains(r"rp=generic-larp exe=bin\vespera.exe"), "{res}");
    assert!(blocked(&t).is_none() && !marker(&t), "{:?}", blocked(&t));
    assert!(lines.iter().all(|l| !l.contains(":\\")), "{lines:?}");
    let (st, g) = mbench_setup::record::record_state_in(&i.env.host, i.env.temp.clone(), &t.root);
    assert_eq!((st, g), (mbench_setup::record::RecState::Accepted, true));
    tk::rmfile(&t.t.path().join("result.txt"));
    assert!(matches!(go(&i).0.result, Ok(Outcome::AlreadyDone)));
    assert!(t.results().is_empty(), "a started copy is never launched again");
}

/// S-GENERIC order: without the accepted record nothing starts (record
/// missing, then not accepted), with a plain sentence naming the next step;
/// a blocked copy refuses GENERIC_BLOCKED. Nothing launched, no marker.
#[test]
fn generic_first_start_is_refused_without_an_accepted_record() {
    let (t, seam) = generic_tree(false);
    let i = gen_inputs(&t, &seam);
    let before = tk::walk(&t.root);
    let f = go(&i).0.result.unwrap_err();
    assert_eq!(f.code, "COPY_RECORD_MISSING");
    assert!(f.text.contains("mbench setup record-copy") && f.text.contains("Nothing was started"), "{}", f.text);
    let d = record(&t, None).unwrap();
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, "COPY_CONSENT_MISSING");
    assert!(f.text.contains("--accept") && !r.launched && lines.is_empty(), "{}", f.text);
    assert!(t.results().is_empty() && !marker(&t));
    assert_eq!(tk::walk(&t.root), before, "the copy changed");
    // Accepted but blocked: GENERIC_BLOCKED (record again and accept).
    record(&t, Some(d.prefix())).unwrap();
    let ctx = mbench_vicehook::record::context(&t.root, Some(&t.t.path().join("la"))).unwrap();
    mbench_detect::out::write_new_file_in(&ctx.dir, mbench_vicehook::record::BLOCKED_NAME, &mbench_vicehook::record::blocked_bytes("GENERIC_DATA_ESCAPED", "1", "r1")).unwrap();
    assert_eq!(go(&i).0.result.unwrap_err().code, "GENERIC_BLOCKED");
    assert!(t.results().is_empty());
}

/// S-GENERIC order: the engine writes into the user's own data folder during
/// the first start: GENERIC_DATA_ESCAPED, the copy is blocked, the next first
/// start (and run) refuses GENERIC_BLOCKED.
#[test]
fn generic_first_start_with_escaped_data_blocks_the_copy() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("escape");
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, mbench_sweep::realwatch::GENERIC_DATA_ESCAPED, "{lines:?}");
    assert!(r.launched && blocked(&t).is_some_and(|b| b.contains("GENERIC_DATA_ESCAPED")));
    assert!(!marker(&t), "the outcome is durable (blocked), so the marker goes");
    let (st, _) = mbench_setup::record::record_state_in(&i.env.host, i.env.temp.clone(), &t.root);
    assert_eq!(st, mbench_setup::record::RecState::Blocked("GENERIC_DATA_ESCAPED".into()));
}

/// Defect A (g9): the launch tool refused before it created the game process
/// (exit 7): the tool's own code and sentence, the watch closed (no marker),
/// the copy NOT blocked, and the next first start runs. Fail closed: the same
/// refusal text with the old exit 1 (the game may have run) still blocks
/// GENERIC_NO_COPY_PROOF; exit 7 with escaped data blocks GENERIC_DATA_ESCAPED.
#[test]
fn generic_first_start_refused_before_launch_is_not_blocked() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("refuse");
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, "BIN_BASELINE_STALE", "{lines:?}");
    assert!(f.text.contains("does not match this copy") && f.text.contains("not blocked") && !f.text.contains("run-test.ps1") && !f.text.contains(":\\"), "{}", f.text);
    assert!(blocked(&t).is_none() && !marker(&t), "{:?}", blocked(&t));
    fn saves_copies(d: &Path, n: &mut usize) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if e.file_name() == mbench_sweep::durable::generic_backup::DIR {
                    *n += std::fs::read_dir(e.path()).map(|r| r.count()).unwrap_or(0);
                } else {
                    saves_copies(&e.path(), n);
                }
            }
        }
    }
    let mut n = 0;
    saves_copies(t.t.path(), &mut n);
    assert_eq!(n, 0, "the saves copy goes");
    t.mode("create");
    assert!(matches!(go(&i).0.result, Ok(Outcome::DoneGeneric { .. })), "the copy can start again");

    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("refuse-ran");
    assert_eq!(go(&i).0.result.unwrap_err().code, mbench_sweep::realwatch::GENERIC_NO_COPY_PROOF);
    assert!(blocked(&t).is_some_and(|b| b.contains("GENERIC_NO_COPY_PROOF")));

    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("refuse-escape");
    assert_eq!(go(&i).0.result.unwrap_err().code, mbench_sweep::realwatch::GENERIC_DATA_ESCAPED);
    assert!(blocked(&t).is_some_and(|b| b.contains("GENERIC_DATA_ESCAPED")) && !marker(&t));
}

/// S-GENERIC order (c): the first start wrote into a recorded location: the
/// answer is DoneRecordChanged and nothing proceeds (the next first start /
/// run refuses COPY_RECORD_CHANGED until recorded again and accepted).
#[test]
fn generic_first_start_that_changes_the_record_says_record_again() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("binwrite");
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::DoneRecordChanged { .. })), "{:?}", r.result);
    assert!(lines.iter().any(|l| l.contains("CHANGED")), "{lines:?}");
    let (st, _) = mbench_setup::record::record_state_in(&i.env.host, i.env.temp.clone(), &t.root);
    assert_eq!(st, mbench_setup::record::RecState::Changed);
    assert!(blocked(&t).is_none() && !marker(&t));
}

/// S-GENERIC order: a first start killed with its marker written (mbench
/// ended mid-launch): the next first start refuses GENERIC_RUN_UNFINISHED
/// until Recover; after Recover (nothing changed) it runs.
#[test]
fn killed_generic_first_start_refuses_until_recover() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    let block = mbench_runtime::compat::generic_block_json("vespera.exe", &mbench_runtime::compat::GENERIC_SLOTS.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    assert!(i.layout.runs_dir.is_dir(), "the tree has its runs folder");
    let w = crate::director_run::RealWatch::open(&i.env.host, &i.layout, &t.root, "vespera.exe", "larp", &block, false).expect("open");
    std::mem::forget(w);
    assert!(marker(&t));
    let f = go(&i).0.result.unwrap_err();
    assert_eq!(f.code, mbench_sweep::realwatch::GENERIC_RUN_UNFINISHED);
    assert!(t.results().is_empty());
    let la = t.t.path().join("la");
    crate::director_run::recover_generic_with(&la, &i.layout.runs_dir, &i.env.host, || Ok((Some(la.clone()), None))).expect("recover");
    assert!(!marker(&t));
    assert!(matches!(go(&i).0.result, Ok(Outcome::DoneGeneric { .. })));
}

/// Item 2: a folder nested beyond the watch's depth limit inside a watched
/// root refuses before launch (GENERIC_WATCH_TOO_DEEP): nothing launched, no
/// marker, no saves copy left, nothing blocked.
#[test]
fn generic_first_start_refuses_a_watched_root_nested_too_deep() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    let deep = vec!["d"; mbench_sweep::realwatch::WATCH_DEPTH + 1].join("\\");
    tk::put(&t.t.path().join("la").join("larp"), &format!("{deep}\\x.txt"), b"x");
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, mbench_sweep::realwatch::GENERIC_WATCH_TOO_DEEP, "{lines:?}");
    assert!(f.text.contains("Nothing was started") && !f.text.contains(":\\"), "{}", f.text);
    assert!(t.results().is_empty() && !marker(&t) && blocked(&t).is_none());
    assert!(!saveguard::copy_started(&t.root));
}

fn note(t: &T) -> PathBuf {
    t.t.path().join("runs").join(UNCONFIRMED_NAME)
}

/// g10 (larp.exe path): a game that made its saves and settings and then died by itself is not a
/// done first start. A graphics-driver crash gives the GAME_CRASHED_BEFORE_START headline, any
/// other self-close FIRST_START_GAME_CLOSED (also a crash code after the tool's decision); the
/// next first start runs once again (`-FirstStartAgain`) and, closed by the tool, is done; after
/// that the copy is done for good. A healthy first start leaves no note.
#[test]
fn first_start_that_the_game_closed_itself_is_not_done_and_starts_again() {
    for layout in ["larpcity", "different-pc"] {
        let t = tree(layout);
        t.mode("crash-driver");
        let (r, lines) = go(&t.inputs());
        let f = r.result.unwrap_err();
        assert_eq!(f.code, mbench_score::crashlog::GAME_CRASHED_BEFORE_START, "{layout}: {lines:?}");
        assert!(f.text.starts_with("The game build crashed before the benchmark started; this is inside the game build, not the benchmark (crash in the graphics driver, exit code -1073741819)."), "{}", f.text);
        assert!(f.text.contains("not blocked") && f.text.contains("mbench setup first-start") && !f.text.contains(":\\"), "{}", f.text);
        // W1: the text names the first start again, directly, and no Recover step.
        assert!(f.text.ends_with(AGAIN_TEXT) && f.text.contains("run the first start again directly") && !f.text.contains("press Recover") && !f.text.contains("Press Recover"), "{}", f.text);
        assert!(r.launched && saveguard::copy_started(&t.root) && note(&t).is_file(), "{layout}");
        assert!(lines.iter().any(|l| l.contains("closed by itself")), "{lines:?}");
        // The next starts follow within seconds: the entry above would still be in their window.
        tk::rmfile(&t.root.join("data\\7952987A\\crashes.log"));
        // The game crashed again on the retry, without a crash log entry: the plain code.
        t.mode("crash-plain");
        tk::rmfile(&t.t.path().join("result.txt"));
        let f = go(&t.inputs()).0.result.unwrap_err();
        assert_eq!(f.code, FIRST_START_GAME_CLOSED);
        assert!(f.text.contains("closed by itself") && f.text.contains("exit code 3") && f.text.contains("not blocked"), "{}", f.text);
        assert!(f.text.ends_with(AGAIN_TEXT), "{}", f.text);
        assert!(t.results().contains("again=True"), "{}", t.results());
        // A crash code after the tool decided to close it is a self-close too.
        t.mode("late-crash");
        assert_eq!(go(&t.inputs()).0.result.unwrap_err().code, FIRST_START_GAME_CLOSED);
        // Closed by the tool: done, the note goes, and the copy is done for good.
        t.mode("create");
        tk::rmfile(&t.t.path().join("result.txt"));
        let (r, lines) = go(&t.inputs());
        assert!(matches!(r.result, Ok(Outcome::Done { .. })), "{:?} {lines:?}", r.result);
        assert!(t.results().contains("again=True") && !note(&t).exists());
        assert!(lines.iter().any(|l| l.contains("not confirmed")), "{lines:?}");
        tk::rmfile(&t.t.path().join("result.txt"));
        assert_eq!(go(&t.inputs()).0.result, Ok(Outcome::AlreadyDone));
        assert!(t.results().is_empty());
    }
    // A healthy first start: done at once, no note, the tool is not told "again".
    let t = tree("larpcity");
    assert!(matches!(go(&t.inputs()).0.result, Ok(Outcome::Done { .. })));
    assert!(t.results().contains("again=False") && !note(&t).exists());
}

/// g10: a game that died before it made any file: the plain code, no note (the next first start
/// is an ordinary one); a missing tool summary with the files made is not confirmed
/// (FIRST_START_FAILED, note written); a note naming another copy does not count.
#[test]
fn first_start_without_files_or_summary_and_a_foreign_note() {
    let t = tree("larpcity");
    t.mode("crash-nofiles");
    let f = go(&t.inputs()).0.result.unwrap_err();
    assert_eq!(f.code, FIRST_START_GAME_CLOSED, "{}", f.text);
    assert!(f.text.contains("exit code -1073741819") && !note(&t).exists());
    t.mode("nosum");
    let f = go(&t.inputs()).0.result.unwrap_err();
    assert_eq!(f.code, "FIRST_START_FAILED");
    assert!(f.text.contains("did not confirm") && note(&t).is_file(), "{}", f.text);
    tk::rmfile(&t.t.path().join("result.txt"));
    t.mode("create");
    assert!(matches!(go(&t.inputs()).0.result, Ok(Outcome::Done { .. })));
    assert!(t.results().contains("again=True"));
    // Started copy, a note that names another folder: already done, nothing launched.
    tk::put(&t.t.path().join("runs"), UNCONFIRMED_NAME, "c:\\somewhere\\else");
    tk::rmfile(&t.t.path().join("result.txt"));
    assert_eq!(go(&t.inputs()).0.result, Ok(Outcome::AlreadyDone));
    assert!(t.results().is_empty());
}

/// g10 (generic path): a game that died by itself is not blocked by that (no copy proof asked),
/// the watch's marker goes, and the next first start runs once again and is done; data written
/// into the user's own folders still blocks (GENERIC_DATA_ESCAPED) even when the game crashed.
#[test]
fn generic_first_start_that_the_game_closed_itself_is_not_blocked_and_starts_again() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("crash-nofiles");
    let (r, lines) = go(&i);
    assert_eq!(r.result.unwrap_err().code, FIRST_START_GAME_CLOSED, "{lines:?}");
    assert!(blocked(&t).is_none() && !marker(&t), "{:?}", blocked(&t));
    t.mode("crash-driver");
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, mbench_score::crashlog::GAME_CRASHED_BEFORE_START, "{lines:?}");
    assert!(blocked(&t).is_none() && !marker(&t) && note(&t).is_file());
    t.mode("create");
    tk::rmfile(&t.t.path().join("result.txt"));
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::DoneGeneric { .. })), "{:?} {lines:?}", r.result);
    assert!(t.results().contains("again=True") && !note(&t).exists() && blocked(&t).is_none() && !marker(&t));
    let (st, _) = mbench_setup::record::record_state_in(&i.env.host, i.env.temp.clone(), &t.root);
    assert_eq!(st, mbench_setup::record::RecState::Accepted);

    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("crash-escape");
    assert_eq!(go(&i).0.result.unwrap_err().code, mbench_sweep::realwatch::GENERIC_DATA_ESCAPED);
    assert!(blocked(&t).is_some_and(|b| b.contains("GENERIC_DATA_ESCAPED")) && !marker(&t));
}

#[test]
fn the_tool_summary_says_who_closed_the_game() {
    assert_eq!(end_of(br#"{"stop_reason":"first start done","exit_code":1}"#), End::Closed);
    assert_eq!(end_of(b"\xEF\xBB\xBF{\"stop_reason\":\"first start done\",\"exit_code\":null}"), End::Closed);
    assert_eq!(end_of(br#"{"stop_reason":"first start done","exit_code":-1073741819}"#), End::SelfClosed(Some(-1073741819)));
    assert_eq!(end_of(br#"{"stop_reason":"first start done","exit_code":3221225477}"#), End::SelfClosed(Some(3221225477)));
    assert_eq!(end_of(br#"{"stop_reason":"exited code 0","exit_code":0}"#), End::SelfClosed(Some(0)));
    assert_eq!(end_of(br#"{"stop_reason":"first start not done in time","exit_code":1}"#), End::Other);
    assert_eq!(end_of(br#"{"stop_reason":"device removed","exit_code":1}"#), End::Other);
    assert_eq!(end_of(br#"{"exit_code":1}"#), End::Other);
    assert_eq!(end_of(b"not json"), End::Other);
}

/// sgv2c F2: the shader-preparation line of a generic first start: the cache folder's files
/// while it grows, then done (the tool closed the game once quiet); the larp.exe path prints no
/// such line. Without `--max-minutes` a generic copy waits 45 minutes, larp.exe keeps its wait.
#[test]
fn sgv2c_generic_first_start_waits_for_the_shader_preparation() {
    let (t, seam) = generic_tree(true);
    let i = Inputs { generic_minutes: Some(GENERIC_DEFAULT_MINUTES), ..gen_inputs(&t, &seam) };
    t.mode("prep-quiet");
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::DoneGeneric { .. })), "{:?} {lines:?}", r.result);
    let prep: Vec<&String> = lines.iter().filter(|l| l.starts_with("first start: preparing shaders: ") && l.ends_with(" files so far (this happens once and can take 10 to 30 minutes)")).collect();
    assert!(!prep.is_empty() && prep.iter().any(|l| !l.contains(": 0 files")), "{lines:?}");
    assert!(t.results().contains("max_wait=45") && !note(&t).exists() && blocked(&t).is_none() && !marker(&t), "{}", t.results());
    // larp.exe: no preparation line, its own wait (the generic default is not used).
    let t = tree("larpcity");
    let i = Inputs { generic_minutes: Some(GENERIC_DEFAULT_MINUTES), ..t.inputs() };
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::Done { .. })), "{:?} {lines:?}", r.result);
    assert!(t.results().contains("max_wait=1") && lines.iter().all(|l| !l.contains("preparing shaders")), "{lines:?}");
}

/// sgv2c F2: still preparing at the limit: not done, FIRST_START_STILL_PREPARING with its
/// sentence, the "unconfirmed" note written, the copy not blocked; the next first start runs
/// once again (-FirstStartAgain) and is done.
#[test]
fn sgv2c_still_preparing_at_the_limit_is_not_done_and_starts_again() {
    let (t, seam) = generic_tree(true);
    let i = gen_inputs(&t, &seam);
    t.mode("prep-limit");
    let (r, lines) = go(&i);
    let f = r.result.unwrap_err();
    assert_eq!((f.code, f.text.as_str()), (FIRST_START_STILL_PREPARING, STILL_PREPARING_TEXT), "{lines:?}");
    assert_eq!(STILL_PREPARING_TEXT, "The game build was still preparing its shaders. Run the first start again; it continues where it stopped.");
    assert!(note(&t).is_file() && blocked(&t).is_none() && !marker(&t));
    t.mode("prep-quiet");
    tk::rmfile(&t.t.path().join("result.txt"));
    let (r, lines) = go(&i);
    assert!(matches!(r.result, Ok(Outcome::DoneGeneric { .. })), "{:?} {lines:?}", r.result);
    assert!(t.results().contains("again=True") && !note(&t).exists() && blocked(&t).is_none());
}

/// sgv2c F2: no cache folder counts 0 files (the tool then calls it quiet after 45 s); a
/// junction as the cache folder is never followed and also counts 0 (quiet), although the
/// folder it points to holds files.
#[test]
fn sgv2c_no_cache_folder_or_a_junction_counts_nothing() {
    for mode in ["prep-nocache", "prep-junction"] {
        let (t, seam) = generic_tree(true);
        let i = gen_inputs(&t, &seam);
        t.mode(mode);
        let (r, lines) = go(&i);
        // A junction in the copy's top folder is a change the runtime record sees (record again).
        assert!(matches!(r.result, Ok(Outcome::DoneGeneric { .. })) || (mode == "prep-junction" && matches!(r.result, Ok(Outcome::DoneRecordChanged { .. }))), "{mode}: {:?} {lines:?}", r.result);
        let prep: Vec<&String> = lines.iter().filter(|l| l.contains("preparing shaders")).collect();
        assert!(!prep.is_empty() && prep.iter().all(|l| l.contains("preparing shaders: 0 files so far")), "{mode}: {lines:?}");
    }
    let d = tk::temp();
    assert_eq!(cache_files(&d.path().join("missing")), 0);
    let c = tk::mkdir(d.path(), "cache");
    tk::put(&c, r"a\one.bin", b"x");
    tk::put(&c, r"a\b\two.bin", b"x");
    let out = tk::mkdir(d.path(), "elsewhere");
    for n in 0..4 {
        tk::put(&out, &format!("f{n}"), b"x");
    }
    tk::junction(&c.join("link"), &out);
    assert_eq!(cache_files(&c), 2, "a junction inside is never entered");
    tk::junction(&d.path().join("jcache"), &out);
    assert_eq!(cache_files(&d.path().join("jcache")), 0, "a junction as the cache folder is not followed");
}
