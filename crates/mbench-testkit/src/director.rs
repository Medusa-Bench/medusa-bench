// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-4 (PV14-2, PV14-9) run-verb fakes: a fake package tree for the
//! Director arm (CLEAN `mods`, a pinnable `bin\`), its stand-in
//! `%LOCALAPPDATA%` and `%TEMP%`, and a stub launch tool script. Temp dirs
//! only; nothing here touches a real package.

use crate::{mkdir, put, TempDir};
use std::path::{Path, PathBuf};

/// A temp tree: `Larp\` (fake package), `Game\` (title stand-in), `la\`
/// (`%LOCALAPPDATA%`), `Temp\`, and `app\tools\run-test.ps1` (the stub tool,
/// at the P1-5 app-script location under its own `app\` root).
pub struct DirectorTree {
    pub t: TempDir,
    pub pkg: PathBuf,
    pub title: PathBuf,
    pub la: PathBuf,
    pub temp: PathBuf,
    /// The stub tool's app root (`app\`).
    pub app: PathBuf,
    pub stub: PathBuf,
}

impl DirectorTree {
    /// The stub's result lines (`key=value`), in order.
    pub fn results(&self) -> Vec<String> {
        std::fs::read_to_string(self.t.path().join("result.txt")).map(|s| s.lines().map(|l| l.to_string()).collect()).unwrap_or_default()
    }
    pub fn result(&self, key: &str) -> Option<String> {
        self.results().iter().find_map(|l| l.strip_prefix(&format!("{key}=")).map(|v| v.to_string()))
    }
    /// Select the stub's behaviour (`normal`, `sleep`, `fault`, `junction`,
    /// `fail`, `noworld` (G1: summary stop_reason WORLD_NOT_REACHED), `stream` (a live two-scene Director log); SECST-9: `saves` (change the saves and settings.ini, exit 0),
    /// `savescrash` (the same, exit 7), `saveskill` (the same, then hang
    /// until the wall budget kills the tool)).
    pub fn mode(&self, m: &str) {
        put(self.t.path(), "mode.txt", m);
    }
    /// The Director temp-plan folder under the `%LOCALAPPDATA%` stand-in.
    pub fn plan_dir(&self) -> PathBuf {
        self.la.join("mbench").join("director").join("plan")
    }
}

/// SECST-9 fixture saves (relative to the package root): a slot with two
/// versions and a manifest, an empty folder, and `settings.ini`.
pub const FIXTURE_SAVES: [(&str, &str); 4] = [
    ("data\\7952987A\\saves\\0009\\slot~a\\v15\\0", "slot zero bytes"),
    ("data\\7952987A\\saves\\0009\\slot~a\\v15\\1", "slot one bytes"),
    ("data\\7952987A\\saves\\0009\\slot~a\\v15\\manifest", "manifest bytes"),
    ("data\\7952987A\\settings.ini", "[picture]\r\nresolution = 2560x1440\r\n"),
];

/// Build the tree. `bin\` holds the OptiScaler proxy and the two INI files
/// the V1-P gate pins; `mods` is absent (CLEAN). SECST-9: the package has a
/// saves folder and `settings.ini` ([`FIXTURE_SAVES`], plus an empty
/// `saves\0009\empty`), and `runs\` beside it takes the saves snapshots.
pub fn director_tree() -> DirectorTree {
    let t = crate::protected_local_temp();
    let pkg = crate::vh::vh_package(t.path(), Some(0x6AF7_83D4));
    put(&pkg, "bin\\dxgi.dll", crate::optiscaler_dll());
    put(&pkg, "bin\\OptiScaler.ini", "[Upscalers]\r\nDx12Upscaler=fsr31\r\n[Plugins]\r\nLoadAsiPlugins=false\r\n");
    put(&pkg, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
    for (rel, text) in FIXTURE_SAVES {
        put(&pkg, rel, text);
    }
    mkdir(&pkg, "data\\7952987A\\saves\\0009\\empty");
    mkdir(t.path(), "runs");
    let title = t.path().join("Game").join("game_scarlett_master.exe");
    let la = mkdir(t.path(), "la");
    let temp = mkdir(t.path(), "Temp");
    let app = mkdir(t.path(), "app");
    let stub = put(&app, "tools\\run-test.ps1", STUB_TOOL_PS1);
    put(t.path(), "mode.txt", "normal");
    DirectorTree { t, pkg, title, la, temp, app, stub }
}

/// Append one line to the fake `ViceHook.log` in `mods`.
pub fn vicehook_log_line(mods: &Path, line: &str) {
    mkdir(mods, "");
    let p = mods.join("ViceHook.log");
    let mut s = std::fs::read_to_string(&p).unwrap_or_default();
    s.push_str(line);
    s.push('\n');
    std::fs::write(p, s).unwrap();
}

/// Whether a process with `pid` is alive (`tasklist`).
pub fn pid_alive(pid: u32) -> bool {
    let o = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().expect("tasklist");
    String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\""))
}

/// The stub launch tool (same parameters as `tools/run-test.ps1`'s Director
/// arm). It lives in `<tree>\app\tools\run-test.ps1` and records what it saw
/// in `<tree>\result.txt` (never the nonce), then acts per `<tree>\mode.txt`.
pub const STUB_TOOL_PS1: &str = r#"param([string]$Name, [int]$SoakMinutes, [string]$ViceHook, [string]$Director, [string]$Plan, [string]$PlanNonce, [string]$PlanSha256, [switch]$OmitEnvNonce, [int]$MaxWaitWorldMinutes = -1)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$mode = (Get-Content -LiteralPath (Join-Path $root 'mode.txt') -TotalCount 1).Trim()
$res = Join-Path $root 'result.txt'
$mods = Join-Path $root 'Larp\mods'
$outDir = Join-Path $root 'out'
function Out-R([string]$l) { Add-Content -LiteralPath $res -Value $l }
function Test-Ev([string]$n) { $h = $null; $ok = [Threading.EventWaitHandle]::TryOpenExisting($n, [ref]$h); if ($ok) { $h.Dispose() }; return $ok }
Out-R ('pid=' + $PID)
Out-R ('exe=' + (Get-Process -Id $PID).Path)
Out-R ('plan_exists=' + (Test-Path -LiteralPath $Plan))
Out-R ('plan_sha=' + (Get-FileHash -LiteralPath $Plan -Algorithm SHA256).Hash.ToLowerInvariant())
Out-R ('arg_sha=' + $PlanSha256)
Out-R ('plan_parent=' + (Split-Path -Leaf (Split-Path -Parent $Plan)))
Out-R ('plan_dir_entries=' + @(Get-ChildItem -LiteralPath (Split-Path -Parent (Split-Path -Parent $Plan)) -Force).Count)
Out-R ('omit=' + $OmitEnvNonce.IsPresent)
Out-R ('max_wait_world=' + $MaxWaitWorldMinutes)
Out-R ('nonce_len=' + $PlanNonce.Length)
Out-R ('nonce=' + $PlanNonce)
Out-R ('event=' + (Test-Ev ('Local\lbench-arm-' + $PlanNonce)))
$b = [IO.File]::ReadAllBytes($Plan)
Out-R ('expiry=' + [BitConverter]::ToUInt64($b, 40))
Out-R ('plan_version=' + [BitConverter]::ToUInt16($b, 8))
Out-R ('now=' + [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
Out-R ('director_leaf=' + (Split-Path -Leaf $Director))
Out-R ('vicehook_leaf=' + (Split-Path -Leaf $ViceHook))
New-Item -ItemType Directory -Force $outDir | Out-Null
Set-Content -LiteralPath (Join-Path $outDir 'summary.json') -Value '{"name":"stub"}'
$lpi = [array]::IndexOf(@($args), '-LaunchProfileJson'); if ($lpi -ge 0) { Out-R ('launch_profile=' + @($args)[$lpi + 1]) }
if ($mode -like 'refuse*') {
    # Defect A (g9): the real tool's trap: its error file, then exit 7 (no game process was created) or,
    # for 'refuse-ran', the old exit 1 (the game may have run); 'refuse-escape' also writes into a watched root.
    # A1: 'refuse-game' starts a stub game first (the copy's Larp\stubgame\vespera.exe, put there by the test) and ends it
    # before the exit 7; 'refuse-pid' writes the tool marker's game_pid (runs folder Larp\no-runs) with no game process.
    if ($mode -ceq 'refuse-game') { $g = Start-Process -FilePath (Join-Path $root 'Larp\stubgame\vespera.exe') -ArgumentList '30' -PassThru -WindowStyle Hidden; Start-Sleep -Milliseconds 1500; Stop-Process -Id $g.Id -Force; $g.WaitForExit() }
    if ($mode -ceq 'refuse-pid') { New-Item -ItemType Directory -Force (Join-Path $root 'Larp\no-runs') | Out-Null; [IO.File]::WriteAllText((Join-Path $root 'Larp\no-runs\vh-armed.json'), ('{"created_by":"stub","game_pid":' + $PID + '}')) }
    if ($mode -ceq 'refuse-escape') { New-Item -ItemType Directory -Force (Join-Path $root 'la\larp') | Out-Null; [IO.File]::WriteAllText((Join-Path $root 'la\larp\escaped.txt'), 'x') }
    New-Item -ItemType Directory -Force (Join-Path $root 'la\mbench') | Out-Null
    [IO.File]::WriteAllText((Join-Path $root 'la\mbench\last-tool-error.txt'), 'refused: BIN_BASELINE_STALE: an old bin-baseline.json does not match this copy; delete it in your mbench data folder (or write it again), then start again | At C:\x\run-test.ps1:1341 char:5')
    if ($mode -ceq 'refuse-ran') { exit 1 }
    exit 7
}
if ($mode -like 'generic-*') {
    # S-GENERIC: every generic mode writes the game log (the tool's own output, never a copy proof).
    # 'generic-ok' / 'generic-escape': the engine writes its own settings file into the copy's data folder (the proof);
    # 'generic-settings': the engine rewrites settings.ini only; 'generic-quiet': the engine writes nothing;
    # 'generic-save': the engine rewrites settings.ini and writes a save in the copy's saves folder (the proof on a preset run).
    # 'generic-escape' also writes into a watched root; 'generic-blockfail' (quiet) puts a folder where the blocked file goes.
    New-Item -ItemType Directory -Force (Join-Path $root 'Larp\logs') | Out-Null
    [IO.File]::WriteAllText((Join-Path $root 'Larp\logs\play.log'), 'log')
    if (($mode -ceq 'generic-ok') -or ($mode -ceq 'generic-escape')) { [IO.File]::WriteAllText((Join-Path $root 'Larp\data\7952987A\engine-settings.cfg'), 'engine settings') }
    if ($mode -ceq 'generic-save') { New-Item -ItemType Directory -Force (Join-Path $root 'Larp\data\7952987A\saves\0001') | Out-Null; [IO.File]::WriteAllText((Join-Path $root 'Larp\data\7952987A\saves\0001\engine.sav'), 'engine save') }
    if (($mode -ceq 'generic-settings') -or ($mode -ceq 'generic-save')) { [IO.File]::WriteAllText((Join-Path $root 'Larp\data\7952987A\settings.ini'), "[picture]`r`nresolution = 1920x1080 (written by the engine)`r`n") }
    if ($mode -ceq 'generic-blockfail') { Get-ChildItem -LiteralPath (Join-Path $root 'la\mbench\copy-records') -Directory | ForEach-Object { New-Item -ItemType Directory -Force (Join-Path $_.FullName 'generic-blocked.json') | Out-Null } }
    if ($mode -ceq 'generic-escape') { New-Item -ItemType Directory -Force (Join-Path $root 'la\larp') | Out-Null; [IO.File]::WriteAllText((Join-Path $root 'la\larp\escaped.txt'), 'x') }
    # sgv2c F1: 'generic-cache' writes only into the copy's cache folder (no proof); 'generic-cache-ok' writes a
    # cache file and an engine file in data (the proof); 'generic-flood' writes 64 files into data (over a lowered cap).
    if ($mode -like 'generic-cache*') { New-Item -ItemType Directory -Force (Join-Path $root 'Larp\cache\0') | Out-Null; [IO.File]::WriteAllText((Join-Path $root 'Larp\cache\0\pipeline.bin'), 'cache') }
    if ($mode -ceq 'generic-cache-ok') { [IO.File]::WriteAllText((Join-Path $root 'Larp\data\7952987A\engine-settings.cfg'), 'engine settings') }
    if ($mode -ceq 'generic-flood') { for ($n = 0; $n -lt 64; $n++) { [IO.File]::WriteAllText((Join-Path $root ('Larp\data\7952987A\flood' + $n + '.bin')), 'x') } }
    $mode = 'normal'
}
switch ($mode) {
    'normal' {
        New-Item -ItemType Directory -Force $mods | Out-Null
        $mk = New-Object Threading.EventWaitHandle($false, 'ManualReset', ('Local\lbench-armed-' + $PlanNonce))
        $log = "LBDIRECTOR 1`n1 START hook=000600 build=1794606036`n2 ARMED records=8 scenes=2 probe=1`n3 END`n"
        [IO.File]::WriteAllText((Join-Path $mods 'lbench-director.log'), $log)
        Start-Sleep -Milliseconds 2500
        $mk.Dispose()
        Copy-Item -LiteralPath (Join-Path $mods 'lbench-director.log') -Destination (Join-Path $outDir 'lbench-director.log')
        Remove-Item -LiteralPath (Join-Path $mods 'lbench-director.log')
    }
    'sleep' { Start-Sleep -Seconds 120; Out-R 'completed' }
    'stream' {
        # A realistic two-scene Director log written live: scene 0 opens its window, closes it 5 s
        # later, finishes 1 s after that; scene 1 starts 3 s after that. Markers go to result.txt.
        New-Item -ItemType Directory -Force $mods | Out-Null
        $mk = New-Object Threading.EventWaitHandle($false, 'ManualReset', ('Local\lbench-armed-' + $PlanNonce))
        $lg = Join-Path $mods 'lbench-director.log'
        function W([string]$t) { [IO.File]::AppendAllText($lg, $t + "`n") }
        W 'LBDIRECTOR 1'; W '1 START hook=000600 build=1794606036'; W '2 ARMED records=8 scenes=2 probe=1'; W '3 GO'
        W '10 SCENE 0 GATE'; W '11 SCENE 0 PIN'; W '12 SCENE 0 STREAM'; W '2000 SCENE 0 TELEPORT'; W '3000 SCENE 0 STAGE'; W '4000 SCENE 0 SETTLE'
        W '5000 SCENE 0 MEASURE_OPEN'
        Out-R 's0_open=1'
        Start-Sleep -Seconds 5
        W '10000 SCENE 0 MEASURE_CLOSE'; W '10000 WINDOW 0 game_ms=5000 qpc_ms=5001 qpc0_ms=100500'
        Out-R 's0_closed=1'
        Start-Sleep -Seconds 1
        W '11000 SCENE 0 TEARDOWN'; W '11001 SCENE 0 DONE'
        Out-R 's0_done=1'
        Start-Sleep -Seconds 3
        W '14000 SCENE 1 GATE'; W '14001 SCENE 1 PIN'
        Out-R 's1_gate=1'
        Start-Sleep -Seconds 4
        W '18000 SCENE 1 MEASURE_OPEN'
        Start-Sleep -Seconds 60
        $mk.Dispose()
    }
    'fault' {
        New-Item -ItemType Directory -Force $mods | Out-Null
        $t0 = [DateTime]::UtcNow
        Add-Content -LiteralPath (Join-Path $mods 'ViceHook.log') -Value '[12:00:00.000] native 0x0000000000000001: faulted (0xC0000005)'
        $gone = -1
        for ($i = 0; $i -lt 100; $i++) {
            if (-not (Test-Ev ('Local\lbench-arm-' + $PlanNonce))) { $gone = [int]([DateTime]::UtcNow - $t0).TotalMilliseconds; break }
            Start-Sleep -Milliseconds 100
        }
        Out-R ('fault_gap_ms=' + $gone)
    }
    'junction' {
        $st = Split-Path -Parent $Plan
        $moved = Join-Path $root 'moved-staging'
        Move-Item -LiteralPath $st -Destination $moved
        & cmd.exe /c mklink /J "$st" "$moved" | Out-Null
        Out-R 'swapped=True'
    }
    'fail' { Out-R 'failing=True'; exit 7 }
    # G1: the real tool's world wait ran out (its summary.json in the run folder).
    'noworld' {
        $rd = Join-Path $root ('Larp\no-runs\2026-01-01\' + $Name)
        New-Item -ItemType Directory -Force $rd | Out-Null
        Set-Content -LiteralPath (Join-Path $rd 'summary.json') -Value ('{"name":"' + $Name + '","stop_reason":"WORLD_NOT_REACHED: the game did not reach the playable world after ' + $MaxWaitWorldMinutes + ' minutes, so no scene was measured"}')
        Out-R 'noworld=True'
    }
    { $_ -in @('saves', 'savescrash', 'saveskill') } {
        $sv = Join-Path $root 'Larp\data\7952987A\saves\0009'
        Set-Content -LiteralPath (Join-Path $sv 'slot~a\v15\0') -Value 'changed by the run'
        Remove-Item -LiteralPath (Join-Path $sv 'slot~a\v15\1')
        Remove-Item -LiteralPath (Join-Path $sv 'empty')
        New-Item -ItemType Directory -Force (Join-Path $sv 'slot~a\v16\deep') | Out-Null
        Set-Content -LiteralPath (Join-Path $sv 'slot~a\v16\deep\0') -Value 'a new autosave'
        Set-Content -LiteralPath (Join-Path $root 'Larp\data\7952987A\settings.ini') -Value 'changed settings'
        Out-R 'saves_changed=True'
        if ($mode -eq 'savescrash') { exit 7 }
        if ($mode -eq 'saveskill') { Start-Sleep -Seconds 120 }
    }
}
Out-R 'done=True'
exit 0
"#;
