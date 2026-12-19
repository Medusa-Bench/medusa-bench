# Unattended larp test harness for the mbench overnight runs.
# Launches larp.exe from the configured benchmark copy (developer test copy by default) ONLY (refuses anything else), with the same environment
# bin\launch.ps1 + user.ps1 would give it, plus a LARP_INPUT_SCRIPT that taps A through the title screens.
# Watches logs\play.log, records when the world is reached (draws/frame >= 500), soaks for -SoakMinutes,
# then kills the game and copies the logs + a summary.json into benchmark\runs\<date>\<name>\.
#
# S6 (PLAN-S6 R1; this file lives in the mbench repo, tools\run-test.ps1):
# - every run sets LARP_NO_MODS=1, except -ViceHook runs;
# - -ViceHook <dll> installs the pinned ViceHook.dll into <test root>\mods for this session only and
#   removes it in `finally`; -ConsoleScript arms checked console scripts once the world is reached;
# - -PlanOnly runs every read-only preflight, prints the plan and exits before any write;
# - the startup check (marker runs\vh-armed.json, vh state, %TEMP%\ViceHook) runs first, -PlanOnly included.
# V1-4 (PLAN-V1 SECV14, PV14-8): -Director <asi> [-Plan <file> -PlanNonce <32 hex> -PlanSha256 <64 hex>]
#   installs our pinned Director next to the pinned ViceHook for this session only (needs -ViceHook, never with
#   -ConsoleScript), checks the plan's digest and nonce from the bytes read once, re-checks the tree with
#   `vh state --arm director-installed` after the copy, sets LBENCH_PLAN_NONCE / LBENCH_PLAN_SHA256 itself after
#   wiping every MBENCH_*, LBENCH_* and LARP_* name, and removes the three Director names in `finally` and RECOVER.
# V1-2a (PLAN-V1 V1-2a rev 2, scope 6): -OverheadHooked admits exactly one combination, the sweep path
#   (-SweepId) with the V1-4 dormant -ViceHook -Director path (no -Plan, -PlanNonce, -PlanSha256, -OmitEnvNonce,
#   -ConsoleScript or -ExtraEnv); it has no behaviour of its own. -FrameCap 60|120|240 (sweep only) sets
#   LARP_FRAME_RATE; LARP_FRAME_RATE in -ExtraEnv stays refused on the sweep path.
# V1-2b (PLAN-V1 V1-2b rev 2, scope 6): -OverheadHostIdle admits -SweepId with the ViceHook-only -ViceHook path only.
# T3: -Runtime <exe> [-AllowUnpinned] [-DirectorPin <64 hex>] runs through another detected runtime (VODKA, ...)
#   instead of the test copy's own bin\larp.exe: its exe sha256 must be on the pin list
#   (crates\mbench-runtime\profiles\runtime-exe-pins.json) or -AllowUnpinned is given (recorded in summary.json);
#   the staging folder is <exe folder>\mods (staged for the run only, removed after), the data folder is the
#   runtime's own (beside the exe), the game launches as `<exe> run "<game>" --execute --console <profile>`.
#   The test copy stays the game package (title pins, preflight CLEAN); the staged files are checked by hash
#   here (vh state only sees the test copy's mods). Never the main install. Without -Runtime nothing changes.
# First start: -FirstStart launches the benchmark copy once on the plain arm (no plugin staged, LARP_NO_MODS=1,
#   the same environment block, refusals, input script and kill path) and ends the game 20 s after the copy's
#   data\7952987A\saves folder and settings.ini exist, or after -MaxWaitWorldMinutes. It takes no plugin, plan,
#   sweep, runtime, preset, console-script or extra-env argument, and refuses a copy that already holds both files.
#   -FirstStartAgain (only with -FirstStart; mbench passes it when an earlier first start made both files but the
#   game closed by itself) skips only that refusal; the game is then ended 20 s after the first check.
#   sgv2c F2: a generic first start (launch facts inferred) is ended only once the copy's cache folder has also not
#   grown for 45 s (the game build's one-time shader preparation); still growing at -MaxWaitWorldMinutes ends it with
#   the stop reason 'first start still preparing'. The larp.exe first start is unchanged.
# mbench.exe is ..\mbench.exe beside tools\ in a release, or the checkout's ..\target\release\mbench.exe when the
# folder above tools\ is a source checkout (Get-MbenchExeDecision).
# Never prints or writes a ViceConsole.log result value (R1-15): only indices, counts and codes.
param(
    [string]$Name = '',
    [int]$SoakMinutes = 30,
    [int]$MaxWaitWorldMinutes = 45,
    [string[]]$ExtraEnv = @(),          # NAME=value pairs
    [switch]$SeriesX,                   # kept: same as -ConsoleProfile series-x
    [string]$ConsoleProfile = 'series-x', # the game's console profile: series-x (default) or series-s
    [string]$ViceHook = '',             # the pinned ViceHook.dll to install for this session
    [string[]]$ConsoleScript = @(),     # <id>.run files under %LOCALAPPDATA%\mbench\vicehook\scripts\ (needs -ViceHook)
    [int]$SettleSeconds = 60,           # wait after the world is reached before the first script is armed
    [switch]$RecoverOnly,               # G4: run only the startup recovery check (+ shadow pre-step), then exit; starts no game
    [switch]$PlanOnly,                  # read-only preflight + plan; writes nothing, starts no game
    [string]$LocalAppDataOverride = '', # tests only, -PlanOnly only: LOCALAPPDATA of the vh state child
    [string]$SweepId = '',              # V1-1: the mbench sweep run id (32 lower-case hex); see the sweep checks
    [string]$Director = '',             # V1-4: %LOCALAPPDATA%\mbench\director\out\lbench-director.asi (needs -ViceHook)
    [string]$Plan = '',                 # V1-4: the run verb's temp plan (%LOCALAPPDATA%\mbench\director\plan\.staging-*\plan.lbplan)
    [string]$PlanNonce = '',            # V1-4: 32 lower-case hex; must equal the plan header's nonce
    [string]$PlanSha256 = '',           # V1-4: 64 lower-case hex; must equal the plan's sha256 before and after the copy
    [switch]$OmitEnvNonce,              # V1-4 SECV14-13 L-D2 knob: leave LBENCH_PLAN_NONCE unset
    [switch]$OverheadHooked,            # V1-2a: the overhead gate's hooked arm (-SweepId -ViceHook -Director only)
    [switch]$OverheadHostIdle,          # V1-2b: the overhead gate's ViceHook host-idle arm (-SweepId -ViceHook only)
    [int]$FrameCap = 0,                 # V1-2a: 0 (not given) or 60, 120, 240; needs -SweepId
    [string]$Runtime = '',              # T3: a runtime exe other than the test copy's bin\larp.exe (see the header)
    [switch]$AllowUnpinned,             # T3: let an exe that is not on the pin list run anyway (needs -Runtime; recorded)
    [string]$DirectorPin = '',          # T3: with -Runtime -Director: the pinned Director sha256 (64 lower-case hex) from mbench
    [string]$PlayInstall = '',          # a2: the configured play install (fixed-drive plain path); never a run target or runtime
    [string]$Preset = '',               # Phase 1: a preset id of Get-PresetValues (test copy settings.ini, restored after)
    [string]$LaunchProfileJson = '',    # P0: validated launch block JSON from mbench (default: larpcity direct block)
    [switch]$FirstStart,                # first start of the benchmark copy (see the header); plain arm only
    [switch]$FirstStartAgain            # g10: with -FirstStart: the copy holds the files of an unconfirmed first start
)
$ErrorActionPreference = 'Stop'

# I-1 (0.1.1 security check): which mbench.exe this script runs, by the same three-shape rule as the programs
# (mbench-sweep paths.rs resolve_app_root). The folder above tools\ is a source checkout only when its Cargo.toml
# has a [workspace] table header on a line of its own (CargoTomlText = that file's text, or $null when it is not a
# plain file): then the checkout's target\release\mbench.exe. Every other folder (the app folder of a release, or
# a flat 0.1.0 folder) uses mbench.exe beside tools\ and never a target\release below it. No fallback between them.
function Get-MbenchExeDecision {
    param([AllowNull()][string]$CargoTomlText)
    if (-not $CargoTomlText) { return 'BESIDE' }
    foreach ($line in ($CargoTomlText -split "`n")) {
        if ((($line -split '#', 2)[0]).Trim() -ceq '[workspace]') { return 'CHECKOUT' }
    }
    return 'BESIDE'
}

# R3 (rename to mbench): the per-user data folder is %LOCALAPPDATA%\mbench; while only the old
# %LOCALAPPDATA%\lbench exists (the one-time copy has not happened yet) that one is used, exactly as
# mbench-detect's config::store_dir does. Returns the folder NAME, never a path.
function Get-StoreDirName {
    param([string]$LocalAppData)
    if ([string]::IsNullOrEmpty($LocalAppData)) { return 'mbench' }
    $new = Join-Path $LocalAppData 'mbench'
    $old = Join-Path $LocalAppData 'lbench'
    if ((-not (Test-Path -LiteralPath $new)) -and (Test-Path -LiteralPath $old -PathType Container)) { return 'lbench' }
    return 'mbench'
}

# Top-level trap: the last terminating error goes to <store>\last-tool-error.txt (the active store folder,
# mbench or the old lbench, as mbench-detect::config::store_dir resolves it) so mbench can show it in
# TOOL_EXIT (mbench gives this process no stdio handles). mbench ignores a file older than its spawn; best effort, never throws.
$script:gameSpawnStarted = $false
$script:ToolErrFile = $(if ($env:LOCALAPPDATA) { Join-Path (Join-Path $env:LOCALAPPDATA (Get-StoreDirName -LocalAppData $env:LOCALAPPDATA)) 'last-tool-error.txt' } else { $null })
trap {
    if ($script:ToolErrFile) {
        try {
            $t = ("{0} | {1}" -f $_.Exception.Message, $_.InvocationInfo.PositionMessage) -replace '\s+', ' '
            if ($t.Length -gt 1500) { $t = $t.Substring($t.Length - 1500) }
            [IO.File]::WriteAllText($script:ToolErrFile, $t)
        } catch { }
    }
    # Defect A (g9): a stop before the game process was ever created exits 7, so mbench can tell a
    # refusal before launch from a run (the flag is set just before the one game Start-Process and
    # never cleared: once set, the old exit stays, fail closed).
    if (-not $script:gameSpawnStarted) { exit 7 }
    break
}

# ---------------------------------------------------------------------------------------------------
# Pure decision functions (R1-4, R1-16, R1-19, R1-24). Their bodies read no file, start no process and
# call no command; tools\run-test-probes.ps1 loads them by AST and feeds canned inputs.
# ---------------------------------------------------------------------------------------------------

# R1-4: refuse an elevated token. Input: the principal result.
function Get-VhElevationDecision {
    param([bool]$IsAdmin)
    if ($IsAdmin) { return 'REFUSE' }
    return 'PROCEED'
}

# First start: -FirstStart is the plain arm only. Inputs: whether each other argument was given.
function Get-FirstStartArgsDecision {
    param([bool]$ViceHook, [bool]$Director, [bool]$Plan, [bool]$PlanNonce, [bool]$PlanSha256, [bool]$OmitEnvNonce, [bool]$Sweep,
        [bool]$Runtime, [bool]$AllowUnpinned, [bool]$DirectorPin, [int]$ConsoleScripts, [int]$ExtraEnvPairs, [bool]$Preset,
        [bool]$RecoverOnly)
    if ($ViceHook -or $Director -or $Plan -or $PlanNonce -or $PlanSha256 -or $OmitEnvNonce -or $DirectorPin) { return 'REFUSE: FIRST_START_ARGS: -FirstStart stages no plugin and takes no plan' }
    # The overhead switches and -FrameCap need -SweepId (Get-OverheadArgsDecision), so refusing -SweepId refuses them.
    if ($Sweep) { return 'REFUSE: FIRST_START_ARGS: -FirstStart is not a sweep' }
    if ($Runtime -or $AllowUnpinned) { return 'REFUSE: FIRST_START_ARGS: -FirstStart starts only the benchmark copy' }
    if (($ConsoleScripts -ne 0) -or ($ExtraEnvPairs -ne 0) -or $Preset -or $RecoverOnly) { return 'REFUSE: FIRST_START_ARGS: -FirstStart takes no scripts, extra environment, preset or recovery' }
    return 'PROCEED'
}

# First start: when to end the game. FoundAt is the elapsed second both files were first seen (-1: not yet).
# FOUND once both exist, DONE SettleS later, TIMEOUT at MaxWaitS without them, else WAIT.
function Get-FirstStartWaitDecision {
    param([bool]$SavesPresent, [bool]$SettingsPresent, [double]$FoundAt, [double]$Elapsed, [double]$MaxWaitS, [double]$SettleS = 20)
    if ($FoundAt -ge 0) {
        if (($Elapsed - $FoundAt) -ge $SettleS) { return 'DONE' }
        return 'WAIT'
    }
    if ($SavesPresent -and $SettingsPresent) { return 'FOUND' }
    if ($Elapsed -ge $MaxWaitS) { return 'TIMEOUT' }
    return 'WAIT'
}

# sgv2c F2: a generic first start (launch facts inferred) also waits for the game build's one-time shader
# preparation. Asked only once Get-FirstStartWaitDecision says DONE: DONE once the copy's cache folder has not
# grown for QuietS seconds, STILL at MaxWaitS while it still grows, else WAIT.
function Get-FirstStartPrepDecision {
    param([double]$QuietFor, [double]$QuietS, [double]$Elapsed, [double]$MaxWaitS)
    if ($QuietFor -ge $QuietS) { return 'DONE' }
    if ($Elapsed -ge $MaxWaitS) { return 'STILL' }
    return 'WAIT'
}

# sgv2c F2: the number of entries below the copy's cache folder, the growth signal of the shader preparation.
# Read-only: lists folders only (never opens a file), never enters a link or junction (a reparse point is counted,
# never followed), bounded in entries and seconds. A cache folder that does not exist, or that is itself a link or
# junction (not followed), counts 0 and so never grows: quiet. Complete is $false when a bound was hit or a folder
# could not be listed; the caller counts that as growth.
function Get-FirstStartCacheCount {
    param([string]$Path, [int]$MaxEntries = 1000000, [double]$MaxSeconds = 5)
    $rp = [IO.FileAttributes]::ReparsePoint
    try {
        $ri = New-Object IO.DirectoryInfo($Path)
        if (-not $ri.Exists) { return [pscustomobject]@{ Count = 0; Complete = $true } }
        if (($ri.Attributes -band $rp) -ne 0) { return [pscustomobject]@{ Count = 0; Complete = $true } }
    } catch { return [pscustomobject]@{ Count = 0; Complete = $false } }
    $n = 0
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $stack = New-Object 'System.Collections.Generic.Stack[IO.DirectoryInfo]'
    $stack.Push($ri)
    while ($stack.Count -gt 0) {
        $d = $stack.Pop()
        try {
            foreach ($e in $d.EnumerateFileSystemInfos()) {
                $n++
                if ((($e.Attributes -band [IO.FileAttributes]::Directory) -ne 0) -and (($e.Attributes -band $rp) -eq 0)) { $stack.Push([IO.DirectoryInfo]$e) }
                if (($n -ge $MaxEntries) -or ($sw.Elapsed.TotalSeconds -ge $MaxSeconds)) { return [pscustomobject]@{ Count = $n; Complete = $false } }
            }
        } catch { return [pscustomobject]@{ Count = $n; Complete = $false } }
    }
    return [pscustomobject]@{ Count = $n; Complete = $true }
}

# R1-1 / R1-19: the startup recovery decision.
function Get-VhStartupDecision {
    param(
        [bool]$MarkerPresent,
        [string]$VhState,
        [bool]$TempViceHookPresent,
        [bool]$LarpRunning,
        [bool]$OtherFoldersEmpty,
        [bool]$PlanOnly
    )
    $trigger = $MarkerPresent -or ($VhState -cne 'CLEAN') -or $TempViceHookPresent
    if (-not $trigger) { return 'PROCEED' }
    if ($PlanOnly) { return 'PLAN_REPORT_EXIT' }
    if (($VhState -ceq 'INSTALLED') -and (-not $LarpRunning) -and $OtherFoldersEmpty -and (-not $TempViceHookPresent)) {
        return 'RECOVER'
    }
    return 'REFUSE'
}

# a3/b10: normalized comparison form of a drive path: `/` -> `\`, `\\?\X:` -> `X:`, ASCII lower case,
# trailing separator trimmed. UNC, `\\?\UNC\`, `\\.\`, `\??\` and relative forms give $null.
function Get-NormPath {
    param([AllowNull()][string]$Path)
    if ([string]::IsNullOrEmpty($Path)) { return $null }
    $s = $Path.Replace('/', '\')
    if ($s.StartsWith('\\?\')) {
        $rest = $s.Substring(4)
        if ($rest -cmatch '^[A-Za-z]:') { $s = $rest } else { return $null }
    } elseif ($s.StartsWith('\\')) { return $null }
    if ($s.Length -lt 2 -or $s[1] -ne ':') { return $null }
    $s = $s.TrimEnd('\').ToLowerInvariant()
    if ($s.Length -eq 2) { $s = $s + '\' }
    return $s
}

# Component-wise: Path equals Root or lies below it (normalized; never a substring test).
function Test-PathUnderOrEqual {
    param([AllowNull()][string]$Path, [AllowNull()][string]$Root)
    $p = Get-NormPath -Path $Path
    $r = Get-NormPath -Path $Root
    if (($null -eq $p) -or ($null -eq $r)) { return $false }
    if ($p -ceq $r) { return $true }
    return $p.StartsWith($r.TrimEnd('\') + '\', [StringComparison]::Ordinal)
}

# Component-wise overlap in either direction: equal, one inside the other, or
# holding the other (normalized; never a substring test; invalid paths are false).
function Test-PathOverlap {
    param([AllowNull()][string]$A, [AllowNull()][string]$B)
    if (($null -eq (Get-NormPath -Path $A)) -or ($null -eq (Get-NormPath -Path $B))) { return $false }
    return ((Test-PathUnderOrEqual -Path $A -Root $B) -or (Test-PathUnderOrEqual -Path $B -Root $A))
}

# T3: may this runtime exe be started? Pure. Path: full canonical path of an .exe; Sha256: its hash ($null when
# unreadable); Pins: objects with sha256 and label. MainRoot/PlayInstall: normalized component-wise refusal roots
# (empty = not checked). PinsState: the pin list's read state (only OK lets the match run).
# PROCEED: pinned <label> / PROCEED: unpinned (...) / REFUSE: ...
function Get-RuntimeExeDecision {
    param([string]$Path, [AllowNull()][string]$Sha256, [object[]]$Pins, [bool]$AllowUnpinned, [string]$MainRoot = '', [string]$PlayInstall = '', [string]$PinsState = '')
    if (($Path -cnotmatch '^[A-Za-z]:\\[^/]*\.exe\z') -or $Path.Contains('\\') -or $Path.Contains('\.\') -or $Path.Contains('\..\')) { return 'REFUSE: RUNTIME_PATH: not a full canonical path to an exe' }
    if ($MainRoot -and (Test-PathOverlap -A $Path -B $MainRoot)) { return 'REFUSE: RUNTIME_IS_MAIN: the main install is never used' }
    if ($PlayInstall -and (Test-PathOverlap -A $Path -B $PlayInstall)) { return 'REFUSE: RUNTIME_IS_PLAY_INSTALL: the play install is never used' }
    if (($null -eq $Sha256) -or ($Sha256 -cnotmatch '^[0-9a-f]{64}\z')) { return 'REFUSE: RUNTIME_UNREADABLE: the exe cannot be hashed, so it cannot be checked' }
    # S-RUN rule 7: the pin list itself must have been read whole and well-formed (state OK), -AllowUnpinned included.
    if ($PinsState -ceq 'MISSING') { return 'REFUSE: RUNTIME_PINS_UNREADABLE: the runtime pin list is missing, so no runner can be checked; reinstall the benchmark' }
    if ($PinsState -cne 'OK') { return 'REFUSE: RUNTIME_PINS_UNREADABLE: the runtime pin list is damaged, so no runner can be checked; reinstall the benchmark' }
    foreach ($p in @($Pins)) {
        if (($null -ne $p) -and ($p.sha256 -is [string]) -and ($p.sha256 -ceq $Sha256)) { return ('PROCEED: pinned ' + ([string]$p.label -replace '[^A-Za-z0-9 ._-]', '?')) }
    }
    if ($AllowUnpinned) { return 'PROCEED: unpinned (-AllowUnpinned)' }
    return 'REFUSE: RUNTIME_UNPINNED: the exe is not on the pin list; pass -AllowUnpinned to run with it anyway'
}

# S-RUN rule 7 (pure): the runtime pins document's bytes ($null = the file is missing) ->
# [pscustomobject]@{ State = 'OK' | 'MISSING' | 'DAMAGED'; Pins = @({ sha256; label }) }. Empty, over 64 KiB, not
# UTF-8, not JSON, not an object, a schema other than mbench-runtime-exe-pins/1, pins absent or not an array, or any
# entry without a string id, a string label and a 64 lower-hex sha256 = DAMAGED with no pins.
function ConvertFrom-RuntimePinsBytes {
    param([AllowNull()][byte[]]$Bytes)
    if ($null -eq $Bytes) { return [pscustomobject]@{ State = 'MISSING'; Pins = @() } }
    $bad = [pscustomobject]@{ State = 'DAMAGED'; Pins = @() }
    if (($Bytes.Length -eq 0) -or ($Bytes.Length -gt 65536)) { return $bad }
    try {
        $t = (New-Object System.Text.UTF8Encoding($false, $true)).GetString($Bytes)
        if ($t.StartsWith([string][char]0xFEFF, [StringComparison]::Ordinal)) { $t = $t.Substring(1) }
        $j = ConvertFrom-Json -InputObject $t -ErrorAction Stop
    } catch { return $bad }
    if ($j -isnot [System.Management.Automation.PSCustomObject]) { return $bad }
    $sp = $j.PSObject.Properties['schema']
    $pp = $j.PSObject.Properties['pins']
    if (($null -eq $sp) -or ($sp.Value -isnot [string]) -or ($sp.Value -cne 'mbench-runtime-exe-pins/1')) { return $bad }
    if (($null -eq $pp) -or ($pp.Value -isnot [array])) { return $bad }
    $list = New-Object System.Collections.Generic.List[object]
    foreach ($en in $pp.Value) {
        if ($en -isnot [System.Management.Automation.PSCustomObject]) { return $bad }
        $id = $en.PSObject.Properties['id']; $lb = $en.PSObject.Properties['label']; $sh = $en.PSObject.Properties['sha256']
        if (($null -eq $id) -or ($id.Value -isnot [string]) -or ($null -eq $lb) -or ($lb.Value -isnot [string]) -or ($null -eq $sh) -or ($sh.Value -isnot [string]) -or ($sh.Value -cnotmatch '^[0-9a-f]{64}\z')) { return $bad }
        $list.Add([pscustomobject]@{ sha256 = [string]$sh.Value; label = [string]$lb.Value })
    }
    return [pscustomobject]@{ State = 'OK'; Pins = $list.ToArray() }
}

# S-RUN rule 5 (pure): may <RtDir>\cache be a runner run's planned cache? CacheAttrs / ImagesAttrs: the attributes
# of <RtDir>\cache and <RtDir>\cache\images ($null = absent; -1 = unreadable). Each that exists must be a plain
# folder (directory; no reparse point, offline or recall flag). Neither may overlap the main install, the play
# install, the mods folder, or the benchmark copy root (only when the copy is usable and is not RtDir itself).
function Get-RunnerCacheDecision {
    param([string]$RtDir, [AllowNull()]$CacheAttrs, [AllowNull()]$ImagesAttrs, [string]$MainRoot = '', [string]$PlayInstall = '', [string]$Mods = '', [string]$BenchRoot = '', [bool]$BenchUsable = $false)
    $rn = Get-NormPath -Path $RtDir
    if (($null -eq $rn) -or $RtDir.Contains('\..\') -or $RtDir.Contains('\.\')) { return 'REFUSE: RUNNER_CACHE_PATH: the runner folder is not a plain drive path' }
    $cache = $RtDir.TrimEnd('\') + '\cache'
    $images = $cache + '\images'
    foreach ($a in @($CacheAttrs, $ImagesAttrs)) {
        if ($null -eq $a) { continue }
        $v = [int64]$a
        if (($v -lt 0) -or (($v -band 0x10) -eq 0) -or (($v -band 0x441400) -ne 0)) { return 'REFUSE: RUNNER_CACHE_NOT_PLAIN: the runner cache or cache\images folder is a link, not a folder, or unreadable' }
    }
    $benchOn = $BenchUsable -and $BenchRoot -and ((Get-NormPath -Path $BenchRoot) -cne $rn)
    foreach ($c in @($cache, $images)) {
        if ($MainRoot -and (Test-PathOverlap -A $c -B $MainRoot)) { return 'REFUSE: RUNNER_CACHE_OVERLAP: the runner cache overlaps the main install' }
        if ($PlayInstall -and (Test-PathOverlap -A $c -B $PlayInstall)) { return 'REFUSE: RUNNER_CACHE_OVERLAP: the runner cache overlaps your game install' }
        if ($Mods -and (Test-PathOverlap -A $c -B $Mods)) { return 'REFUSE: RUNNER_CACHE_OVERLAP: the runner cache overlaps the mods folder' }
        if ($benchOn -and (Test-PathOverlap -A $c -B $BenchRoot)) { return 'REFUSE: RUNNER_CACHE_OVERLAP: the runner cache overlaps the benchmark copy' }
    }
    return 'PROCEED'
}

# S-RUN rule 5 (pure): a warning when an allow rule lets Users (S-1-5-32-545), Authenticated Users (S-1-5-11) or
# Everyone (S-1-1-0) write to the folder (write data, append, delete, change permissions or owner, generic write/all).
# Rules: @({ Sid; Type; Mask }). Warn only; never a refusal.
function Get-RunnerCacheAclWarning {
    param([object[]]$Rules)
    $writeMask = [int64](0x2 -bor 0x4 -bor 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000)
    foreach ($r in @($Rules)) {
        if ($null -eq $r) { continue }
        if (([string]$r.Type -ceq 'Allow') -and (@('S-1-5-32-545', 'S-1-5-11', 'S-1-1-0') -ccontains [string]$r.Sid) -and ((([int64]$r.Mask) -band $writeMask) -ne 0)) { return 'other accounts on this PC can change the runner cache folder, which holds code the game loads; if other people use this PC, move the runner into a folder only you can change (for example under your user folder) and pick it again' }
    }
    return $null
}

# S-RUN rule 8 (pure): is the foreground window the game's? FgPid: the foreground window's process id (0 = none);
# FgParentPid / FgImage: that process's parent id and full image path (-1 / $null = unreadable). The launched pid
# counts; in runner mode also a direct child of the launched pid whose image path lies under RtDir (component by
# component). Never matched by window title or class; anything unreadable is not the game.
function Get-GoFocusOwnerDecision {
    param([int64]$LaunchedPid, [int64]$FgPid, [int64]$FgParentPid = -1, [AllowNull()][string]$FgImage = $null, [bool]$RtMode = $false, [string]$RtDir = '')
    if (($LaunchedPid -le 0) -or ($FgPid -le 0)) { return 'NOT_GAME' }
    if ($FgPid -eq $LaunchedPid) { return 'GAME' }
    if ((-not $RtMode) -or (-not $RtDir) -or ($FgParentPid -le 0) -or ($FgParentPid -ne $LaunchedPid) -or [string]::IsNullOrEmpty($FgImage)) { return 'NOT_GAME' }
    if ($FgImage.Contains('\..\') -or $FgImage.Contains('\.\') -or $RtDir.Contains('\..\') -or $RtDir.Contains('\.\')) { return 'NOT_GAME' }
    $img = Get-NormPath -Path $FgImage
    $rd = Get-NormPath -Path $RtDir
    if (($null -eq $img) -or ($null -eq $rd) -or ($img -ceq $rd)) { return 'NOT_GAME' }
    if (Test-PathUnderOrEqual -Path $FgImage -Root $RtDir) { return 'GAME' }
    return 'NOT_GAME'
}

# S-RUN rule 8 (pure): the GO signal waits for the game window. DueAt: elapsed seconds when Get-DirectorGoDecision
# first said GO (-1 = not yet). TIMEOUT once 60 s have passed since DueAt; else GO when the game is in front; else WAIT.
function Get-GoFocusGateDecision {
    param([double]$DueAt, [double]$Elapsed, [bool]$InFront)
    if ($DueAt -lt 0) { return 'WAIT' }
    if (($Elapsed - $DueAt) -ge 60) { return 'TIMEOUT' }
    if ($InFront) { return 'GO' }
    return 'WAIT'
}

# T3: what is in a runtime's mods folder. Names: entry names ('<name>' for a folder or reparse point).
# CLEAN = empty/absent, INSTALLED = only our own staged names, FOREIGN = anything else. Pure.
function Get-RuntimeModsVerdict {
    param([AllowNull()][string[]]$Names)
    $known = @('ViceHook.dll', 'lbench-director.asi', 'lbench-director.lbplan', 'lbench-director.log', 'ViceConsole.run', 'ViceHook.log', 'ViceConsole.log', 'ViceTrace.log', 'ViceOverlay.png')
    $seen = 0
    foreach ($n in @($Names)) {
        if ($null -eq $n) { continue }
        $seen++
        if ($known -cnotcontains $n) { return 'FOREIGN' }
    }
    if ($seen -eq 0) { return 'CLEAN' }
    return 'INSTALLED'
}

# T3: the staged files of a runtime's mods folder against what was written. Found/Expected: name -> sha256.
# PROCEED only when the same names with the same hashes; an extra, missing or changed file refuses. Pure.
function Get-RuntimeStagedDecision {
    param($Found, $Expected)
    if (($null -eq $Found) -or ($null -eq $Expected)) { return 'REFUSE: nothing to compare' }
    foreach ($k in @($Found.Keys)) { if (-not $Expected.ContainsKey($k)) { return 'REFUSE: an unexpected file in the mods folder' } }
    foreach ($k in @($Expected.Keys)) {
        if (-not $Found.ContainsKey($k)) { return 'REFUSE: a staged file is missing' }
        if (($Found[$k] -isnot [string]) -or ($Found[$k] -cne [string]$Expected[$k])) { return 'REFUSE: a staged file differs from what was written' }
    }
    return 'PROCEED'
}

# A label or code from mbench's JSON, made printable (letters, digits, '_' only).
function Format-VhGateValue {
    param($Value, [bool]$Present)
    if (-not $Present) { return '(absent)' }
    if ($null -eq $Value) { return '(null)' }
    if ($Value -isnot [string]) { return '(not a string)' }
    $s = $Value -replace '[^A-Za-z0-9_]', '?'
    if ($s.Length -gt 48) { $s = $s.Substring(0, 48) }
    if ($s.Length -eq 0) { return '(empty)' }
    return $s
}

# R1-24 A1/B: the arm gate over the parsed `vh state --json` object. No exit code input.
# Returns 'PROCEED' or 'REFUSE: <first failing reason>'.
# S-TESTER (R3): -Tier is the arm-gated `vh state` trust_tier of the same phase. Tier `pinned`: no global
# bin-baseline.json = PROCEED on this clause, a matching one = PROCEED, one that does not match =
# BIN_BASELINE_STALE (the old global file may only refuse more). Tier `recorded` (defect B, g9): the
# copy's own baseline is its record (copy-records\<copy id>\record.json, protected folder, keyed by the
# marker's copy id): the arm gate gave `recorded` only after the record's proxy-slot DLLs matched exactly
# (clause b), so the global file, written for another copy, is not compared: MATCH, MISSING and MISMATCH
# all PROCEED on this clause; an unreadable or invalid global file still refuses (fail closed). Any other
# tier (`none`, absent) = the old rule: the global file must match.
function Get-VhArmGate {
    param($State, [string]$Phase, [string]$Tier)
    if ($null -eq $State) { return 'REFUSE: vh state unreadable' }
    $names = @($State.PSObject.Properties.Name)
    $hasBb = $names -contains 'bin_baseline'
    $bb = $null
    if ($hasBb) { $bb = $State.bin_baseline }
    $tiered = ($Tier -ceq 'pinned') -or ($Tier -ceq 'recorded')
    if (($Tier -ceq 'recorded') -and ($bb -is [string]) -and ($bb -ceq 'BIN_BASELINE_MISMATCH')) { $bb = 'BIN_BASELINE_MISSING' }
    if ($tiered -and ($bb -is [string]) -and ($bb -ceq 'BIN_BASELINE_MISMATCH')) {
        return 'REFUSE: BIN_BASELINE_STALE: an old bin-baseline.json does not match this copy; delete it in your mbench data folder (or write it again), then start again'
    }
    $bbOk = ($bb -is [string]) -and (($bb -ceq 'BIN_BASELINE_MATCH') -or ($tiered -and ($bb -ceq 'BIN_BASELINE_MISSING')))
    if (-not $bbOk) {
        return ('REFUSE: bin baseline ' + (Format-VhGateValue -Value $bb -Present $hasBb))
    }
    if (-not ($names -contains 'foreign_loaders')) { return 'REFUSE: foreign_loaders missing' }
    $fl = $State.foreign_loaders
    if (($null -eq $fl) -or ($fl -isnot [array])) { return 'REFUSE: foreign_loaders not an array' }
    foreach ($e in $fl) {
        if ($null -eq $e) { return 'REFUSE: foreign loader entry empty' }
        $what = $e.what
        if (($what -is [string]) -and ($what -ceq 'mfg_folder')) {
            $en = @($e.PSObject.Properties.Name)
            return ('REFUSE: mfg folder ' + (Format-VhGateValue -Value $e.name -Present ($en -contains 'name')))
        }
        if (-not (($what -is [string]) -and ($what -ceq 'bin_proxy'))) { return 'REFUSE: unknown foreign loader' }
    }
    $want = $null
    if ($Phase -ceq 'preflight') { $want = 'CLEAN' }
    if ($Phase -ceq 'prelaunch') { $want = 'INSTALLED' }
    # V1-4 (PV14-8): after the Director copy.
    if ($Phase -ceq 'postcopy') { $want = 'PINNED_DIRECTOR' }
    if ($null -eq $want) { return 'REFUSE: unknown phase' }
    $v = $State.verdict
    if (-not (($v -is [string]) -and ($v -ceq $want))) {
        return ('REFUSE: vh state ' + (Format-VhGateValue -Value $v -Present ($names -contains 'verdict')) + ', expected ' + $want)
    }
    $b = $State.build
    if (-not (($b -is [string]) -and ($b -ceq 'BUILD_KNOWN'))) {
        return ('REFUSE: game build ' + (Format-VhGateValue -Value $b -Present ($names -contains 'build')))
    }
    return 'PROCEED'
}

# The components of an absolute drive path, from the drive root down ($null if the form is not plain).
function Get-VhPathChain {
    param([string]$Path)
    if (($null -eq $Path) -or ($Path -cnotmatch '^[A-Za-z]:\\')) { return $null }
    $parts = $Path.TrimEnd('\').Split('\')
    $chain = [System.Collections.Generic.List[string]]::new()
    $acc = $parts[0] + '\'
    $chain.Add($acc)
    for ($i = 1; $i -lt $parts.Length; $i++) {
        $c = $parts[$i]
        if (($c.Length -eq 0) -or ($c -ceq '.') -or ($c -ceq '..')) { return $null }
        if ($i -eq 1) { $acc = $acc + $c } else { $acc = $acc + '\' + $c }
        $chain.Add($acc)
    }
    return , $chain.ToArray()
}

# R1-24 A2: attribute list (drive root .. bin), ints or $null. REFUSE on a reparse / offline / recall
# attribute anywhere (fsread.rs ATTR_SKIP), a missing entry, or a last entry that is not a folder.
function Get-VhBinDirDecision {
    param([object[]]$Attrs)
    if (($null -eq $Attrs) -or ($Attrs.Length -eq 0)) { return 'REFUSE' }
    foreach ($a in $Attrs) {
        if ($null -eq $a) { return 'REFUSE' }
        if (([int64]$a -band 0x441400) -ne 0) { return 'REFUSE' }
    }
    $last = $Attrs[$Attrs.Length - 1]
    if (([int64]$last -band 0x10) -eq 0) { return 'REFUSE' }
    return 'PROCEED'
}

# FIX-5: one ViceHook shadow folder <root>\<Name>. ChainAttrs: drive root .. the folder (ints or $null).
# Entries: { Name; Attrs (int64 or $null); Sha256 (string or $null) }, or $null when the folder cannot be listed.
# REMOVE only for the launched pid's own folder that holds nothing but the pinned lbench-director.asi.
function Get-VhShadowFolderDecision {
    param([int64]$LaunchedPid, [string]$Name, [object[]]$ChainAttrs, [object[]]$Entries, [string]$PinnedSha, [bool]$GameGone)
    if (-not $GameGone) { return 'LEAVE: game_running' }
    if ($LaunchedPid -le 0) { return 'LEAVE: no_pid' }
    if (($null -eq $Name) -or ($Name -cnotmatch ('^' + [string]$LaunchedPid + '-[0-9]{1,10}\z'))) { return 'LEAVE: pid_mismatch' }
    if (($null -eq $PinnedSha) -or ($PinnedSha -cnotmatch '^[0-9a-f]{64}\z')) { return 'LEAVE: no_pin' }
    if (($null -eq $ChainAttrs) -or ($ChainAttrs.Length -eq 0)) { return 'LEAVE: not_plain' }
    foreach ($a in $ChainAttrs) {
        if ($null -eq $a) { return 'LEAVE: not_plain' }
        if (([int64]$a -band 0x441400) -ne 0) { return 'LEAVE: not_plain' }
    }
    if (([int64]$ChainAttrs[$ChainAttrs.Length - 1] -band 0x10) -eq 0) { return 'LEAVE: not_folder' }
    if ($null -eq $Entries) { return 'LEAVE: unreadable' }
    foreach ($e in $Entries) {
        if (($null -eq $e) -or ($null -eq $e.Attrs)) { return 'LEAVE: unreadable' }
        $ea = [int64]$e.Attrs
        if (($ea -band 0x441400) -ne 0) { return 'LEAVE: not_plain' }
        if (($ea -band 0x10) -ne 0) { return 'LEAVE: subdir' }
        if (($null -eq $e.Name) -or (-not [string]::Equals([string]$e.Name, 'lbench-director.asi', [StringComparison]::Ordinal))) { return 'LEAVE: extra_file' }
        if (($null -eq $e.Sha256) -or (-not [string]::Equals([string]$e.Sha256, $PinnedSha, [StringComparison]::Ordinal))) { return 'LEAVE: wrong_hash' }
    }
    return 'REMOVE'
}

# FIX-5: a shadow root (%TMP%\ViceHook or %TEMP%\ViceHook) after the folder pass. EntryCount -1 = unreadable.
function Get-VhShadowRootDecision {
    param([object[]]$ChainAttrs, [int]$EntryCount)
    if (($null -eq $ChainAttrs) -or ($ChainAttrs.Length -eq 0)) { return 'LEAVE: not_plain' }
    foreach ($a in $ChainAttrs) {
        if ($null -eq $a) { return 'LEAVE: not_plain' }
        if (([int64]$a -band 0x441400) -ne 0) { return 'LEAVE: not_plain' }
    }
    if (([int64]$ChainAttrs[$ChainAttrs.Length - 1] -band 0x10) -eq 0) { return 'LEAVE: not_folder' }
    if ($EntryCount -lt 0) { return 'LEAVE: unreadable' }
    if ($EntryCount -gt 0) { return 'KEEP: not_empty' }
    return 'REMOVE'
}

# R1-10: a -ConsoleScript path (or, with -Restore, its <id>.restore.run). FullPath is already resolved;
# Attrs are its chain's attributes (drive root .. file).
function Get-VhScriptPathDecision {
    param([string]$FullPath, [string]$ScriptsDir, [object[]]$Attrs, [bool]$Restore)
    if (($null -eq $FullPath) -or ($null -eq $ScriptsDir) -or ($ScriptsDir.Length -lt 4)) { return 'REFUSE: path' }
    $prefix = $ScriptsDir.TrimEnd('\') + '\'
    if (-not $FullPath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { return 'REFUSE: not in the scripts folder' }
    $leaf = $FullPath.Substring($prefix.Length)
    if ($leaf.Contains('\') -or $leaf.Contains('/')) { return 'REFUSE: not directly in the scripts folder' }
    if ($Restore) {
        if ($leaf -cnotmatch '^[a-z0-9-]{1,32}\.restore\.run$') { return 'REFUSE: name is not <id>.restore.run' }
    } elseif ($leaf -cnotmatch '^[a-z0-9-]{1,32}\.run$') { return 'REFUSE: name is not <id>.run' }
    if (($null -eq $Attrs) -or ($Attrs.Length -eq 0)) { return 'REFUSE: attributes' }
    foreach ($a in $Attrs) {
        if ($null -eq $a) { return 'REFUSE: missing' }
        if (([int64]$a -band 0x441400) -ne 0) { return 'REFUSE: reparse point or placeholder on the path' }
    }
    if (([int64]$Attrs[$Attrs.Length - 1] -band 0x10) -ne 0) { return 'REFUSE: a folder' }
    return 'PROCEED'
}

# R1-3: one -ExtraEnv NAME=value pair.
function Get-VhExtraEnvDecision {
    param([string]$Pair)
    if ($null -eq $Pair) { return 'REFUSE: bad extra env' }
    $i = $Pair.IndexOf('=')
    if ($i -lt 1) { return 'REFUSE: bad extra env' }
    $k = $Pair.Substring(0, $i)
    $v = $Pair.Substring($i + 1)
    if (($k -cnotmatch '^LARP_[A-Z0-9_]+$') -or ($v -cnotmatch '^[A-Za-z0-9._-]+$')) { return 'REFUSE: bad extra env' }
    $u = $k.ToUpperInvariant()
    if (($u -ceq 'LARP_NO_MODS') -or $u.StartsWith('LARP_MFG_UNLOCKER') -or ($u -ceq 'LARP_HOST_NAME') -or ($u -ceq 'LARP_FG_BACKEND')) {
        return ('REFUSE: ExtraEnv ' + $u + ' is not allowed')
    }
    # V1-1 SECV11-4 (every path): no path, folder or input-script name, no value starting with '.'.
    if ($u.EndsWith('_DIR') -or $u.EndsWith('_PATH') -or ($u -ceq 'LARP_INPUT_SCRIPT')) {
        return ('REFUSE: ExtraEnv ' + $u + ' is not allowed (a path, folder or input-script name)')
    }
    if ($v.StartsWith('.')) { return 'REFUSE: an ExtraEnv value must not start with .' }
    return 'PROCEED'
}

# V1-P (SECV1P-4): armed (non-sweep) paths refuse an -ExtraEnv name ending _PATH or _DIR and
# LARP_INPUT_SCRIPT, in this function of its own (Get-VhExtraEnvDecision is V1-1's and stays untouched).
function Get-VhArmedExtraEnvDecision {
    param([string]$Pair)
    if ($null -eq $Pair) { return 'REFUSE: bad extra env' }
    $i = $Pair.IndexOf('=')
    if ($i -lt 1) { return 'REFUSE: bad extra env' }
    $u = $Pair.Substring(0, $i).ToUpperInvariant()
    if ($u.EndsWith('_PATH') -or $u.EndsWith('_DIR') -or ($u -ceq 'LARP_INPUT_SCRIPT')) {
        return ('REFUSE: ExtraEnv ' + $u + ' is not allowed on an armed path (a path, folder or input-script name)')
    }
    return 'PROCEED'
}

# V1-P (SECV1P-6, -11): launch trust from one parsed `vh state --arm <arm> --include-private --json`
# run. PROCEED only if arm_gate.result is PROCEED for exactly the expected arm and the validated title
# path equals the tool's own (both full canonical paths, ordinal case-insensitive). NOT_EVALUATED,
# a refusal, an arm mismatch or any missing field refuses. Get-VhArmGate stays as a second layer.
# S-TESTER (R3, rule 8): arm_gate.trust_tier is required (`pinned` with copy_record NOT_APPLICABLE,
# or `recorded` with copy_record MATCH, which mbench reports only with the consent present); arm
# `sweep` never runs `recorded`; -PriorTier (the tier of an earlier phase of this launch) must equal it.
function Get-VhLaunchTrustDecision {
    param($State, [string]$ExpectedArm, [string]$TitleFull, [string]$PriorTier)
    if ($null -eq $State) { return 'REFUSE: vh state unreadable' }
    # Key names are exact: PowerShell member access ignores case, so a key read below that is present only in
    # another case refuses instead of being read.
    $kn = @('arm_gate', 'private', 'arm', 'result', 'failed_clause', 'record_codes', 'trust_tier', 'copy_record', 'record_digest12', 'title_path')
    foreach ($o in @($State, $State.arm_gate, $State.private)) {
        if ($null -eq $o) { continue }
        foreach ($pp in @($o.PSObject.Properties)) {
            if (($kn -contains $pp.Name) -and ($kn -cnotcontains $pp.Name)) { return 'REFUSE: a vh state key name differs in case' }
        }
    }
    $g = $State.arm_gate
    if ($null -eq $g) { return 'REFUSE: arm_gate missing' }
    if (($g.result -isnot [string]) -or ($g.result -cne 'PROCEED')) {
        $c = 'none'
        if ($g.failed_clause -is [string]) { $c = $g.failed_clause }
        $rc = ''
        $rcs = @($g.record_codes)
        if (($rcs.Count -gt 0) -and ($rcs[0] -is [string]) -and ($rcs[0] -cmatch '^[A-Z_]{1,48}$')) { $rc = '; ' + $rcs[0] }
        return ('REFUSE: arm gate ' + [string]$g.result + ' (failed clause ' + $c + $rc + ')')
    }
    if (($g.arm -isnot [string]) -or ($g.arm -cne $ExpectedArm)) { return 'REFUSE: arm gate evaluated for another arm' }
    $tier = $g.trust_tier
    $cr = $g.copy_record
    if (($tier -isnot [string]) -or ($cr -isnot [string])) { return 'REFUSE: trust tier missing' }
    if ($tier -ceq 'pinned') {
        if ($cr -cne 'NOT_APPLICABLE') { return 'REFUSE: trust tier pinned with a copy record state' }
    } elseif ($tier -ceq 'recorded') {
        if ($cr -cne 'MATCH') { return 'REFUSE: recorded runtime without a matching, accepted record' }
        if ($ExpectedArm -ceq 'sweep') { return 'REFUSE: a sweep never runs on a recorded runtime' }
        if (($g.record_digest12 -isnot [string]) -or ($g.record_digest12 -cnotmatch '^[0-9a-f]{12}\z')) { return 'REFUSE: record digest missing' }
    } else {
        return 'REFUSE: trust tier not pinned or recorded'
    }
    if ((-not [string]::IsNullOrEmpty($PriorTier)) -and ($PriorTier -cne $tier)) { return 'REFUSE: trust tier changed between phases' }
    $p = $State.private
    if (($null -eq $p) -or ($p.title_path -isnot [string])) { return 'REFUSE: title_path missing' }
    foreach ($t in @($p.title_path, $TitleFull)) {
        if (($t -isnot [string]) -or ($t -cnotmatch '^[A-Za-z]:\\[^/]*$') -or $t.Contains('\\') -or $t.Contains('\.\') -or $t.Contains('\..\') -or $t.EndsWith('\') -or $t.EndsWith('.')) {
            return 'REFUSE: title path is not a full canonical path'
        }
    }
    if (-not [string]::Equals($p.title_path, $TitleFull, [StringComparison]::OrdinalIgnoreCase)) { return 'REFUSE: title path differs from the tool''s' }
    return 'PROCEED'
}

# V1-1 SECV11-4: the typed -SweepId.
function Get-SweepIdDecision {
    param([string]$SweepId)
    if ($SweepId -cmatch '^[0-9a-f]{32}$') { return 'PROCEED' }
    return 'REFUSE: -SweepId must be 32 lower-case hex digits'
}

# V1-1G: the sweep arm gate. Pure: one parsed `vh state --arm sweep --include-private --json` run,
# through Get-VhLaunchTrustDecision for the expected arm 'sweep', mapped to PROCEED or
# ARM_GATE_REFUSED: <reason>. NOT_EVALUATED, a refusal, another arm or a missing field refuses.
function Get-SweepArmGateDecision {
    param($State, [string]$TitleFull)
    $d = Get-VhLaunchTrustDecision -State $State -ExpectedArm 'sweep' -TitleFull $TitleFull
    if ($d -ceq 'PROCEED') { return 'PROCEED' }
    return ('ARM_GATE_REFUSED: ' + $d.Substring(8))
}

# V1-1 SECV11-4: with -SweepId, an -ExtraEnv name of the tool's base env is refused.
function Get-SweepExtraEnvDecision {
    param([string]$Pair, [string[]]$BaseNames)
    if ($null -eq $Pair) { return 'REFUSE: bad extra env' }
    $i = $Pair.IndexOf('=')
    if ($i -lt 1) { return 'REFUSE: bad extra env' }
    $u = $Pair.Substring(0, $i).ToUpperInvariant()
    if ($BaseNames -ccontains $u) { return ('REFUSE: ExtraEnv ' + $u + ' is in the base env (sweep path)') }
    return 'PROCEED'
}

# V1-1 SECV11-4: while the sweep marker exists, only a launch carrying its run id proceeds.
# V1-1G SECV1G-3: with -SweepId and no marker, SWEEP_NOT_ARMED (the runner arms the run first).
function Get-SweepArmedDecision {
    param([bool]$MarkerPresent, [string]$MarkerRunId, [string]$SweepId)
    if (-not $MarkerPresent) {
        if ($SweepId) { return 'SWEEP_NOT_ARMED' }
        return 'PROCEED'
    }
    if ($SweepId -and ($MarkerRunId -cmatch '^[0-9a-f]{32}$') -and ($SweepId -ceq $MarkerRunId)) { return 'PROCEED' }
    return 'SWEEP_ARMED_OTHER'
}

# V1-1 SECV11-9: the tool's own output-folder clash refusal (with -SweepId).
function Get-SweepOutputDecision {
    param([bool]$OutExists)
    if ($OutExists) { return 'SWEEP_OUTPUT_EXISTS' }
    return 'PROCEED'
}

# V1-2a (scope 6): the overhead arguments. Pure; called once, before Get-DirectorArgsDecision and before
# any mbench call or write. -OverheadHooked needs -SweepId, -ViceHook and -Director and refuses every Director
# plan and console argument and -ExtraEnv; -FrameCap is 0 or 60/120/240, and a non-zero value needs -SweepId.
function Get-OverheadArgsDecision {
    param([bool]$OverheadHooked, [bool]$Sweep, [bool]$ViceHook, [bool]$Director, [bool]$Plan, [string]$PlanNonce, [string]$PlanSha256, [bool]$OmitEnvNonce, [int]$ConsoleScripts, [int]$ExtraEnvPairs, [int]$FrameCap, [bool]$OverheadHostIdle = $false)
    if (-not (($FrameCap -eq 0) -or ($FrameCap -eq 60) -or ($FrameCap -eq 120) -or ($FrameCap -eq 240))) { return 'REFUSE: -FrameCap must be 60, 120 or 240' }
    if (($FrameCap -ne 0) -and (-not $Sweep)) { return 'REFUSE: -FrameCap needs -SweepId' }
    # V1-2b (scope 6): -OverheadHostIdle admits -SweepId with -ViceHook alone (no Director, plan, console or env argument).
    if ($OverheadHooked -and $OverheadHostIdle) { return 'REFUSE: -OverheadHooked and -OverheadHostIdle are exclusive' }
    if ($OverheadHostIdle) {
        if (-not $Sweep) { return 'REFUSE: -OverheadHostIdle needs -SweepId' }
        if (-not $ViceHook) { return 'REFUSE: -OverheadHostIdle needs -ViceHook' }
        if ($Director) { return 'REFUSE: -OverheadHostIdle takes no -Director' }
        if ($Plan -or $PlanNonce -or $PlanSha256 -or $OmitEnvNonce) { return 'REFUSE: -OverheadHostIdle takes no -Plan, -PlanNonce, -PlanSha256 or -OmitEnvNonce' }
        if ($ConsoleScripts -ne 0) { return 'REFUSE: -OverheadHostIdle takes no -ConsoleScript' }
        if ($ExtraEnvPairs -ne 0) { return 'REFUSE: -OverheadHostIdle takes no -ExtraEnv' }
        return 'PROCEED'
    }
    if (-not $OverheadHooked) { return 'PROCEED' }
    if (-not $Sweep) { return 'REFUSE: -OverheadHooked needs -SweepId' }
    if (-not $ViceHook) { return 'REFUSE: -OverheadHooked needs -ViceHook' }
    if (-not $Director) { return 'REFUSE: -OverheadHooked needs -Director' }
    if ($Plan -or $PlanNonce -or $PlanSha256 -or $OmitEnvNonce) { return 'REFUSE: -OverheadHooked takes no -Plan, -PlanNonce, -PlanSha256 or -OmitEnvNonce' }
    if ($ConsoleScripts -ne 0) { return 'REFUSE: -OverheadHooked takes no -ConsoleScript' }
    if ($ExtraEnvPairs -ne 0) { return 'REFUSE: -OverheadHooked takes no -ExtraEnv' }
    return 'PROCEED'
}

# V1-4 (SECV14-3, SECV1-5, V4-5): the typed Director arguments. Pure; before any write or file copy.
function Get-DirectorArgsDecision {
    param([bool]$Director, [bool]$Plan, [string]$PlanNonce, [string]$PlanSha256, [bool]$OmitEnvNonce, [bool]$ViceHook, [int]$ConsoleScripts, [bool]$Sweep)
    if (-not $Director) {
        if ($Plan -or $PlanNonce -or $PlanSha256 -or $OmitEnvNonce) { return 'REFUSE: -Plan, -PlanNonce, -PlanSha256 and -OmitEnvNonce need -Director' }
        return 'PROCEED'
    }
    if ($ConsoleScripts -gt 0) { return 'DIRECTOR_WITH_CONSOLE' }
    if (-not $ViceHook) { return 'REFUSE: -Director needs -ViceHook' }
    if ($Sweep) { return 'REFUSE: -Director does not take -SweepId' }
    if ($Plan) {
        if ($PlanNonce -cnotmatch '^[0-9a-f]{32}$') { return 'REFUSE: -PlanNonce must be 32 lower-case hex digits' }
        if ($PlanSha256 -cnotmatch '^[0-9a-f]{64}$') { return 'REFUSE: -PlanSha256 must be 64 lower-case hex digits' }
    } elseif ($PlanNonce -or $PlanSha256 -or $OmitEnvNonce) {
        return 'REFUSE: -PlanNonce, -PlanSha256 and -OmitEnvNonce need -Plan'
    }
    return 'PROCEED'
}

# V1-4 (PV14-1): the -Plan path is the run verb's temp plan: <PlanDir>\.staging-*\plan.lbplan exactly.
function Get-DirectorPlanPathDecision {
    param([string]$FullPath, [string]$PlanDir, [object[]]$Attrs)
    if (($null -eq $FullPath) -or ($null -eq $PlanDir) -or ($PlanDir.Length -lt 4)) { return 'REFUSE: plan path' }
    $prefix = $PlanDir.TrimEnd('\') + '\'
    if (-not $FullPath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { return 'REFUSE: plan not in the Director plan folder' }
    $rest = $FullPath.Substring($prefix.Length)
    if ($rest -cnotmatch '^\.staging-[0-9]{1,10}-[0-9]{1,10}\\plan\.lbplan$') { return 'REFUSE: plan path is not .staging-<pid>-<n>\plan.lbplan' }
    if (($null -eq $Attrs) -or ($Attrs.Length -eq 0)) { return 'REFUSE: attributes' }
    foreach ($a in $Attrs) {
        if ($null -eq $a) { return 'REFUSE: missing' }
        if (([int64]$a -band 0x441400) -ne 0) { return 'REFUSE: reparse point or placeholder on the path' }
    }
    if (([int64]$Attrs[$Attrs.Length - 1] -band 0x10) -ne 0) { return 'REFUSE: a folder' }
    return 'PROCEED'
}

# V1-4 (SECV1-5, V4-5): the plan bytes read once: size, magic, digest, then the header nonce.
function Get-DirectorPlanDecision {
    param([byte[]]$Bytes, [string]$Sha256, [string]$PlanNonce, [string]$PlanSha256)
    if (($null -eq $Bytes) -or ($Bytes.Length -lt 128) -or ($Bytes.Length -gt 131072)) { return 'REFUSE: plan size' }
    $magic = @(0x4C, 0x42, 0x50, 0x4C, 0x41, 0x4E, 0, 0)
    for ($i = 0; $i -lt 8; $i++) { if ($Bytes[$i] -ne $magic[$i]) { return 'REFUSE: plan magic' } }
    if ($Sha256 -cne $PlanSha256) { return 'PLAN_DIGEST' }
    $hex = ''
    for ($i = 48; $i -lt 64; $i++) { $hex += $Bytes[$i].ToString('x2') }
    if ($hex -cne $PlanNonce) { return 'NONCE_MISMATCH' }
    return 'PROCEED'
}

# V1-4 (SECV1-6, SECV14-11): Director names left in <root>\mods at startup. With the R1-1 marker: RECOVER;
# without it: PLAN_LEFTOVER / LOG_LEFTOVER / refuse (touch nothing).
function Get-DirectorLeftoverDecision {
    param([bool]$MarkerPresent, [bool]$PlanPresent, [bool]$LogPresent, [bool]$AsiPresent)
    if (-not ($PlanPresent -or $LogPresent -or $AsiPresent)) { return 'PROCEED' }
    if ($MarkerPresent) { return 'RECOVER' }
    if ($PlanPresent) { return 'PLAN_LEFTOVER' }
    if ($LogPresent) { return 'LOG_LEFTOVER' }
    return 'REFUSE: a Director file without the marker'
}

# V1-4 (SECV1-14, V4-6): the env-side offline repeat on the final env names: the allowlist union (the tool's
# base env and the two LBENCH_PLAN_* names; V1-1's allowlist is empty here). Anything else: OFFLINE_CONFIG_REFUSED.
function Get-DirectorEnvDecision {
    param([string[]]$Names, [string[]]$Allowed)
    foreach ($n in $Names) {
        if (($null -eq $n) -or (-not ($Allowed -ccontains $n.ToUpperInvariant()))) { return ('OFFLINE_CONFIG_REFUSED: ' + $n) }
    }
    return 'PROCEED'
}


# P0: closed, validated launch profile (sanitized fields passed by mbench; never raw user argv).
# Returns $null on any unknown/missing field, wrong type or unsafe value (fail closed).
function Get-LaunchProfileDecision {
    param($Profile)
    if ($null -eq $Profile) { return $null }
    $topKeys = @('exe', 'exe_names', 'env_prefix', 'env', 'log', 'banner', 'console_required', 'game_dir_source', 'mods_dirs', 'run_args', 'runtime_profile', 'settings_ini')
    $keys = @($Profile.PSObject.Properties.Name)
    if ($keys.Count -ne $topKeys.Count) { return $null }
    foreach ($k in $topKeys) { if ($keys -cnotcontains $k) { return $null } }
    $rel = '^[A-Za-z0-9._ -]+(\\[A-Za-z0-9._ -]+)*$'
    $safeRel = { param($v) ($v -is [string]) -and ($v.Length -gt 0) -and ($v.Length -le 200) -and ($v -cmatch $rel) -and (-not ($v -cmatch '(^|\\)\.\.?(\\|$)')) -and (-not ($v -match '[<>:"|?*]')) }
    if (-not (& $safeRel ([string]$Profile.exe))) { return $null }
    if ($Profile.exe_names -isnot [array]) { return $null }
    $ex = @($Profile.exe_names)
    if ($ex.Count -lt 1 -or $ex.Count -gt 16) { return $null }
    foreach ($n in $ex) { if (($n -isnot [string]) -or ($n -cnotmatch '^[A-Za-z0-9._ -]+\.exe$')) { return $null } }
    if (($Profile.env_prefix -isnot [string]) -or ($Profile.env_prefix -cnotmatch '^[A-Z0-9_]+_$') -or ($Profile.env_prefix.Length -gt 64)) { return $null }
    $prefix = [string]$Profile.env_prefix
    $envKeys = @('data_dir', 'cache_dir', 'game_dir', 'input_script', 'no_mods', 'frame_rate', 'dlss_path', 'fsr_path', 'ds_triggers', 'prompts', 'trainer')
    if ($null -eq $Profile.env) { return $null }
    $ekeys = @($Profile.env.PSObject.Properties.Name)
    # S-OPTI (O3): one optional slot, `resolution`: exactly LARP_RESOLUTION on a LARP_ block, or null.
    $hasRes = $ekeys -ccontains 'resolution'
    if ($ekeys.Count -ne ($envKeys.Count + $(if ($hasRes) { 1 } else { 0 }))) { return $null }
    foreach ($k in $envKeys) { if ($ekeys -cnotcontains $k) { return $null } }
    if ($hasRes -and ($null -ne $Profile.env.resolution) -and ((([string]$Profile.env.resolution) -cne 'LARP_RESOLUTION') -or ($prefix -cne 'LARP_'))) { return $null }
    if ($hasRes) { $envKeys = @($envKeys) + @('resolution') }
    $seen = @{}
    foreach ($k in $envKeys) {
        $v = $Profile.env.$k
        if ($null -eq $v) { continue }
        if (($v -isnot [string]) -or ($v -cnotmatch '^[A-Z0-9_]+$') -or ($v.Length -gt 64) -or (-not $v.StartsWith($prefix, [StringComparison]::Ordinal))) { return $null }
        if ($seen.ContainsKey($v)) { return $null }
        $seen[$v] = $true
    }
    if ($null -eq $Profile.log) { return $null }
    $logKeys = @('path', 'meter_targets', 'grammar', 'world_layout', 'crash_prefixes', 'gpu_banner')
    $lkeys = @($Profile.log.PSObject.Properties.Name)
    if ($lkeys.Count -ne $logKeys.Count) { return $null }
    foreach ($k in $logKeys) { if ($lkeys -cnotcontains $k) { return $null } }
    if (-not (& $safeRel ([string]$Profile.log.path))) { return $null }
    if ($Profile.log.path -cnotmatch '\.log$') { return $null }
    if ($Profile.log.meter_targets -isnot [array]) { return $null }
    $mt = @($Profile.log.meter_targets)
    if ($mt.Count -lt 1 -or $mt.Count -gt 32) { return $null }
    foreach ($t in $mt) { if (($t -isnot [string]) -or ($t -cnotmatch '^[a-z0-9_]+$')) { return $null } }
    if ($Profile.log.grammar -isnot [array]) { return $null }
    $gr = @($Profile.log.grammar)
    if ($gr.Count -lt 1 -or $gr.Count -gt 8) { return $null }
    foreach ($g in $gr) { if (($g -isnot [string]) -or (@('larp-canonical', 'fork-victory') -cnotcontains $g)) { return $null } }
    if (($Profile.log.world_layout -isnot [string]) -or (@('semicolon', 'comma') -cnotcontains $Profile.log.world_layout)) { return $null }
    if ($Profile.log.crash_prefixes -isnot [array]) { return $null }
    $cp = @($Profile.log.crash_prefixes)
    if ($cp.Count -gt 16) { return $null }
    foreach ($c in $cp) { if (($c -isnot [string]) -or ($c -cnotmatch '^[a-z0-9_]+$')) { return $null } }
    if ($Profile.log.gpu_banner -isnot [bool]) { return $null }
    if (($Profile.banner -isnot [string]) -or ($Profile.banner -cnotmatch '^[a-z0-9_-]+$') -or ($Profile.banner.Length -gt 32)) { return $null }
    if ($Profile.console_required -isnot [bool]) { return $null }
    if (($Profile.game_dir_source -isnot [string]) -or (@('package', 'runner_launcher_config') -cnotcontains $Profile.game_dir_source)) { return $null }
    if ($Profile.mods_dirs -isnot [array]) { return $null }
    $md = @($Profile.mods_dirs)
    if ($md.Count -lt 1 -or $md.Count -gt 8) { return $null }
    foreach ($m in $md) { if (-not (& $safeRel ([string]$m))) { return $null } }
    if ($Profile.run_args -isnot [array]) { return $null }
    $ra = @($Profile.run_args)
    if ($ra.Count -lt 1 -or $ra.Count -gt 16) { return $null }
    foreach ($a in $ra) {
        if (($a -isnot [string]) -or ($a.Length -lt 1) -or ($a.Length -gt 256) -or ($a -match '[\x00-\x1f"]')) { return $null }
        if ($a -match '[{}]' -and (@('{game}', '{console}', '{exe}', '{console_flag}') -cnotcontains $a)) { return $null }
    }
    if ($ra -cnotcontains '{game}') { return $null }
    if (($Profile.runtime_profile -isnot [string]) -or ($Profile.runtime_profile -cnotmatch '^[a-z0-9_-]+$') -or ($Profile.runtime_profile.Length -gt 64)) { return $null }
    if (-not (& $safeRel ([string]$Profile.settings_ini))) { return $null }
    return $Profile
}

function Get-LaunchProfileFromJson {
    param([string]$Json)
    if ([string]::IsNullOrEmpty($Json) -or ($Json.Length -gt 16384)) { return $null }
    try { $o = $Json | ConvertFrom-Json } catch { return $null }
    return Get-LaunchProfileDecision -Profile $o
}

function Get-LaunchDefaultProfile {
    return [pscustomobject]@{
        exe = 'bin\larp.exe'
        exe_names = @('larp.exe')
        env_prefix = 'LARP_'
        env = [pscustomobject]@{ data_dir = 'LARP_DATA_DIR'; cache_dir = 'LARP_CACHE_DIR'; game_dir = $null; input_script = 'LARP_INPUT_SCRIPT'; no_mods = 'LARP_NO_MODS'; frame_rate = 'LARP_FRAME_RATE'; dlss_path = 'LARP_DLSS_PATH'; fsr_path = 'LARP_FSR_PATH'; ds_triggers = 'LARP_DS_TRIGGERS'; prompts = 'LARP_PROMPTS'; trainer = 'LARP_TRAINER' }
        log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @('larp_gpu', 'larp_hle', 'victory_gpu', 'clancy_gpu', 'darner_gpu', 'jaxe_gpu'); grammar = @('larp-canonical', 'fork-victory'); world_layout = 'semicolon'; crash_prefixes = @('larp', 'victory'); gpu_banner = $true }
        banner = 'larp'
        console_required = $false
        game_dir_source = 'package'
        mods_dirs = @('mods')
        run_args = @('run', '{game}', '--execute', '--console', '{console}', '--', '-skipToIIS')
        runtime_profile = 'larp'
        settings_ini = 'data\7952987A\settings.ini'
    }
}

# P0: arguments from the profile template; only {game}, {console}, {exe} placeholders.
function Get-LaunchArgsFromTemplate {
    param([string[]]$Tokens, [string]$Game, [string]$ConsoleWord, [string]$Exe, [bool]$IncludeConsole)
    $out = New-Object System.Collections.Generic.List[string]
    for ($i = 0; $i -lt $Tokens.Count; $i++) {
        $t = $Tokens[$i]
        if (($t -ceq '--console') -and (($i + 1) -lt $Tokens.Count) -and ($Tokens[$i + 1] -ceq '{console}') -and (-not $IncludeConsole)) { $i++; continue }
        if ($t -ceq '{console_flag}') {
            if ($IncludeConsole) { $out.Add('--' + $ConsoleWord) }
            continue
        }
        $a = $t.Replace('{game}', $Game).Replace('{console}', $ConsoleWord).Replace('{exe}', $Exe)
        $out.Add($a)
    }
    # No unary comma: the caller wraps the result in @(), which would nest a one-element string[] and
    # Windows PowerShell 5.1 Start-Process -ArgumentList rejects the nested array.
    return $out.ToArray()
}

# The final LARP_* environment of the game (launch.ps1 lines 44-53 + user.ps1 + extras). ExtraEnv is
# applied first, then LARP_NO_MODS=1 for every run except -ViceHook (R1-3). Every other LARP_* is removed.
function Get-VhPlannedEnv {
    param([string]$Here, [string]$InputScript, [string[]]$ExtraPairs, [bool]$ViceHook, [int]$FrameCap = 60, [bool]$OwnData = $false, $Launch = $null, [string]$GameDir = '', [string]$CacheDir = '', $LoaderRoots = $null, [string]$PresetResolution = '')
    $bin = $Here + '\bin'
    # S-RUN rule 5: a runner run passes <rtDir>\cache (the folder the Director reads); otherwise <Here>\cache.
    $cache = $(if ($CacheDir) { $CacheDir } else { $Here + '\cache' })
    # S-OPTI (O3): a runtime run passes its checked loader roots (Get-RuntimeLoaderRootDecision); otherwise <Here>\bin\<kind>.
    # F5b: a root the decision did not name (DEFAULT, or no slot) is never set, not even as an empty string.
    $dlssRoot = $(if ($null -ne $LoaderRoots) { [string]$LoaderRoots['dlss'] } else { $bin + '\dlss' })
    $fsrRoot = $(if ($null -ne $LoaderRoots) { [string]$LoaderRoots['fsr'] } else { $bin + '\fsr' })
    $e = [ordered]@{}
    if ($null -eq $Launch) {
        $e['LARP_CACHE_DIR'] = $cache
        # T3: a -Runtime keeps its own data folder (no LARP_DATA_DIR into the test copy).
        if (-not $OwnData) { $e['LARP_DATA_DIR'] = $Here + '\data' }
        $e['LARP_FRAME_RATE'] = [string]$FrameCap
        if ($dlssRoot) { $e['LARP_DLSS_PATH'] = $dlssRoot }
        if ($fsrRoot) { $e['LARP_FSR_PATH'] = $fsrRoot }
        $e['LARP_DS_TRIGGERS'] = '1'
        $e['LARP_PROMPTS'] = 'keys'
        $e['LARP_TRAINER'] = '1'
        $e['LARP_INPUT_SCRIPT'] = $InputScript
        foreach ($kv in $ExtraPairs) {
            $i = $kv.IndexOf('=')
            $e[$kv.Substring(0, $i)] = $kv.Substring($i + 1)
        }
        if (-not $ViceHook) { $e['LARP_NO_MODS'] = '1' }
        return $e
    }
    $ev = $Launch.env
    if ($ev.cache_dir) { $e[$ev.cache_dir] = $cache }
    if ((-not $OwnData) -and $ev.data_dir) { $e[$ev.data_dir] = $Here + '\data' }
    if ($ev.frame_rate) { $e[$ev.frame_rate] = [string]$FrameCap }
    if ($ev.dlss_path -and $dlssRoot) { $e[$ev.dlss_path] = $dlssRoot }
    if ($ev.fsr_path -and $fsrRoot) { $e[$ev.fsr_path] = $fsrRoot }
    if ($ev.ds_triggers) { $e[$ev.ds_triggers] = '1' }
    if ($ev.prompts) { $e[$ev.prompts] = 'keys' }
    if ($ev.trainer) { $e[$ev.trainer] = '1' }
    if ($ev.input_script) { $e[$ev.input_script] = $InputScript }
    if ($ev.game_dir -and $GameDir) { $e[$ev.game_dir] = $GameDir }
    foreach ($kv in $ExtraPairs) {
        $i = $kv.IndexOf('=')
        $e[$kv.Substring(0, $i)] = $kv.Substring($i + 1)
    }
    # S-OPTI (O3): the preset's resolution through the profile's own resolution slot (LARP_RESOLUTION only), after
    # -ExtraEnv (a preset run refuses that name there anyway).
    if ($PresetResolution -and ($ev.PSObject.Properties.Name -ccontains 'resolution') -and (([string]$ev.resolution) -ceq 'LARP_RESOLUTION')) { $e['LARP_RESOLUTION'] = $PresetResolution }
    if ((-not $ViceHook) -and $ev.no_mods) { $e[$ev.no_mods] = '1' }
    return $e
}

# S-OPTI (O3): the state of a loader folder from its Get-VhPathAttrs chain (drive .. folder): PLAIN (every component
# there, no reparse / offline / recall bit, the last a folder), MISSING (only the last is absent), else BAD.
function Get-LoaderAttrState {
    param([object[]]$Attrs)
    if (($null -eq $Attrs) -or ($Attrs.Count -lt 2)) { return 'BAD' }
    $last = $Attrs.Count - 1
    for ($i = 0; $i -lt $last; $i++) {
        if (($null -eq $Attrs[$i]) -or ((([int64]$Attrs[$i]) -band 0x441400) -ne 0)) { return 'BAD' }
    }
    if ($null -eq $Attrs[$last]) { return 'MISSING' }
    if (((([int64]$Attrs[$last]) -band 0x441400) -ne 0) -or ((([int64]$Attrs[$last]) -band 0x10) -eq 0)) { return 'BAD' }
    return 'PLAIN'
}

# S-OPTI (O3, amended F5): the FSR / DLSS loader root of a launcher runtime run. The runtime's own <rtDir>\<kind> when
# it is a plain folder (no reparse point on its path); a link or junction there refuses. When the runtime has none, the
# gated benchmark copy's bin\<kind>, only if that copy's gate passed in this run and the folder is plain; a run that
# HAS a copy whose gate did not pass refuses. A runner-only run (-NoBench: no gated copy at all) with no own folder
# answers DEFAULT: the variable is left UNSET for the child (never an empty string, never an unchecked path; inherited
# values are wiped), so the runtime uses its built-in default as when a user starts it (note LOADER_ROOT_DEFAULT).
# Never an empty or drive-relative root.
function Get-RuntimeLoaderRootDecision {
    param([string]$RtDir, [string]$Kind, [object[]]$OwnAttrs, [string]$BenchRoot = '', [bool]$BenchGatePassed = $false, [object[]]$BenchAttrs = $null, [bool]$NoBench = $false)
    if (@('dlss', 'fsr') -cnotcontains $Kind) { return 'REFUSE: RUNTIME_LOADER_ROOT: not a loader kind' }
    if ([string]::IsNullOrEmpty($RtDir) -or ($RtDir -cnotmatch '^[A-Za-z]:\\[^\\]')) { return 'REFUSE: RUNTIME_LOADER_ROOT: no runtime root (never an empty or drive-relative loader folder)' }
    $own = Get-LoaderAttrState -Attrs $OwnAttrs
    if ($own -ceq 'PLAIN') { return ('PROCEED:' + $RtDir.TrimEnd('\') + '\' + $Kind) }
    if ($own -cne 'MISSING') { return ('REFUSE: RUNTIME_LOADER_ROOT: the runtime''s ' + $Kind + ' folder is a link, a junction or not a plain folder') }
    if ($NoBench) { return 'DEFAULT' }
    if ((-not $BenchGatePassed) -or [string]::IsNullOrEmpty($BenchRoot) -or ($BenchRoot -cnotmatch '^[A-Za-z]:\\[^\\]')) { return ('REFUSE: RUNTIME_LOADER_ROOT: the runtime has no ' + $Kind + ' folder beside its exe and no benchmark copy passed its gate in this run') }
    if ((Get-LoaderAttrState -Attrs $BenchAttrs) -cne 'PLAIN') { return ('REFUSE: RUNTIME_LOADER_ROOT: the runtime has no ' + $Kind + ' folder and the benchmark copy''s bin\' + $Kind + ' is missing or not a plain folder') }
    return ('PROCEED:' + $BenchRoot.TrimEnd('\') + '\bin\' + $Kind)
}

# R1-16: the read-back of the protected mods DACL. Input: a Get-Acl-shaped facts object
# (AreAccessRulesProtected, OwnerSid, Rules = @({Sid, Type, Rights, Inherited})).
function Get-VhModsAclDecision {
    param($Acl, [string]$UserSid)
    if ($null -eq $Acl) { return 'REFUSE: no ACL' }
    if (($null -eq $UserSid) -or ($UserSid -cnotmatch '^S-1-[0-9-]+$') -or ($UserSid -ceq 'S-1-5-18')) { return 'REFUSE: user SID' }
    if (-not (($Acl.AreAccessRulesProtected -is [bool]) -and $Acl.AreAccessRulesProtected)) { return 'REFUSE: DACL not protected' }
    if (-not (($Acl.OwnerSid -is [string]) -and ($Acl.OwnerSid -ceq $UserSid))) { return 'REFUSE: owner is not the current user' }
    $rules = @($Acl.Rules)
    if ($rules.Length -ne 2) { return 'REFUSE: ACE count' }
    $seenUser = $false
    $seenSystem = $false
    foreach ($r in $rules) {
        if ($null -eq $r) { return 'REFUSE: ACE' }
        if (-not (($r.Inherited -is [bool]) -and (-not $r.Inherited))) { return 'REFUSE: inherited ACE' }
        if (-not (($r.Type -is [string]) -and ($r.Type -ceq 'Allow'))) { return 'REFUSE: ACE type' }
        if (-not (($r.Rights -is [string]) -and ($r.Rights -ceq 'FullControl'))) { return 'REFUSE: ACE rights' }
        if (($r.Sid -is [string]) -and ($r.Sid -ceq $UserSid)) { $seenUser = $true }
        elseif (($r.Sid -is [string]) -and ($r.Sid -ceq 'S-1-5-18')) { $seenSystem = $true }
        else { return 'REFUSE: foreign ACE' }
    }
    if (-not ($seenUser -and $seenSystem)) { return 'REFUSE: ACE set' }
    return 'PROCEED'
}

# One ViceConsole.log line -> an event with a kind and, for results, the index only (never the value).
function Get-VhConsoleEvent {
    param([string]$Line)
    if ($null -eq $Line) { return @{ Kind = 'other' } }
    $l = $Line.TrimEnd("`r")
    if (($l.Length -lt 22) -or ($l[0] -ne '[') -or ($l[20] -ne ']') -or ($l[21] -ne ' ')) { return @{ Kind = 'other' } }
    $m = $l.Substring(22)
    if ($m.StartsWith('ViceHook console: type help.')) { return @{ Kind = 'session' } }
    if ($m -cmatch '^ViceConsole\.run changed: ([0-9]{1,6}) lines$') { return @{ Kind = 'changed'; N = [int]$Matches[1] } }
    if ($m -cmatch '^\$([0-9]{1,9}) = ') { return @{ Kind = 'result'; K = [int64]$Matches[1] } }
    if ($m.Contains(' faulted (0x')) { return @{ Kind = 'fault' } }
    if ($m.StartsWith('missing argument ') -or $m.StartsWith('too many arguments') -or
        ($m.StartsWith('argument ') -and ($m.Contains(": can't read ") -or $m.Contains(' is a vector3'))) -or
        $m.StartsWith('no native or command ') -or $m.EndsWith(' is not in this game build')) {
        return @{ Kind = 'error' }
    }
    return @{ Kind = 'other' }
}

# V1-5b.VS (SECVS-10): one running larp.exe at the preflight "already running" check. FIXTURE (not counted) only
# for a non-null canonical long-form path under <TempLong>\lbench-test-<non-empty>\ whose sha256 is known and is
# not a pinned game exe (GameShas must hold at least one valid hash). Anything else counts as running.
function Get-VhLarpFixtureDecision {
    param([string]$Path, [string]$TempLong, [string]$Sha256, [string[]]$GameShas)
    if ([string]::IsNullOrEmpty($Path)) { return 'COUNTS: no path' }
    if ([string]::IsNullOrEmpty($TempLong)) { return 'COUNTS: no temp path' }
    foreach ($t in @($Path, $TempLong)) {
        if (($t -cnotmatch '^[A-Za-z]:\\[^/~:*?"<>|]*\z') -or $t.Contains('\\') -or $t.Contains('\.\') -or $t.Contains('\..\') -or $t.EndsWith('\') -or $t.EndsWith('.')) {
            return 'COUNTS: not a canonical long-form path'
        }
    }
    $prefix = $TempLong + '\lbench-test-'
    if (-not $Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { return 'COUNTS: not a test fixture folder' }
    if ($Path.Substring($prefix.Length) -cnotmatch '^[^\\]+\\[^\\]') { return 'COUNTS: not a test fixture folder' }
    if (($null -eq $Sha256) -or ($Sha256 -cnotmatch '^[0-9a-f]{64}\z')) { return 'COUNTS: image unreadable' }
    $pins = 0
    foreach ($g in @($GameShas)) {
        if (($g -is [string]) -and ($g -cmatch '^[0-9a-f]{64}\z')) {
            $pins++
            if ($g -ceq $Sha256) { return 'COUNTS: a game exe' }
        }
    }
    if ($pins -eq 0) { return 'COUNTS: no game hash to compare' }
    return 'FIXTURE'
}

# V1-5b.VS (SECVS-10): the preflight check over every larp process ({ Path; Sha256 }; $null entries count).
function Get-VhLarpRunningDecision {
    param([object[]]$Procs, [string]$TempLong, [string[]]$GameShas)
    if ($null -eq $Procs) { return 'RUNNING' }
    foreach ($pr in $Procs) {
        if ($null -eq $pr) { return 'RUNNING' }
        $d = Get-VhLarpFixtureDecision -Path $pr.Path -TempLong $TempLong -Sha256 $pr.Sha256 -GameShas $GameShas
        if ($d -cne 'FIXTURE') { return 'RUNNING' }
    }
    return 'PROCEED'
}

# V1-5b.VS (SECVS-11): END if the Director log text holds a complete (LF-terminated) END or REFUSE line.
function Get-DirectorEndLineDecision {
    param([string]$Text)
    if ([string]::IsNullOrEmpty($Text)) { return 'NONE' }
    $parts = $Text.Split("`n")
    for ($i = 0; $i -lt ($parts.Length - 1); $i++) {
        if ($parts[$i] -cmatch '^(0|[1-9][0-9]{0,9}) (END|REFUSE [A-Z][A-Z_]{0,39})\z') { return 'END' }
    }
    return 'NONE'
}

# V1-5b.VS (SECVS-11): the soak ends 5 s (game time since launch, safety grace) after the END/REFUSE line was first seen.
function Get-DirectorSoakEndDecision {
    param([double]$EndSeenAt, [double]$Elapsed)
    if ($EndSeenAt -lt 0) { return 'CONTINUE' }
    if (($Elapsed - $EndSeenAt) -ge 5) { return 'END_SOAK' }
    return 'CONTINUE'
}

# V1-5b.VS (SECVS-3): the go event, once, 30 s after the world was reached (WorldAt -1 = not yet).
# SECVS-14 (amended): and not before 5 s after the last scheduled A tap (LastTapS -1 = no tap scheduled), so
# no tap of the input script falls after the go event: go at max(WorldAt + 30, LastTapS + 5).
# Phase 1 presets: the closed preset table. Keys are the test copy's own settings.ini keys
# (data\7952987A\settings.ini, read 2026-12-13): resolution (values 2560x1440, 1920x1080, ...),
# upscaler_mode (native, quality, ...), frame_generation (off, 2x, ...). Not pinned (recorded as
# unenforced): the upscaler itself (the test copy routes its upscaler through OptiScaler; which
# upscaler value works on every card is unproven) and the OptiScaler frame-generation layer
# (bin\OptiScaler.ini, pinned separately; frame_generation here is the title layer's).
function Get-PresetValues {
    param([string]$Preset)
    # The id is <resolution>-<upscaler>-fg-<off|on> (the closed table in mbench-pack, crates\mbench-pack\src\pack.rs PRESETS).
    if (-not ($Preset -cmatch '^(1080p|1440p|4k)-(native|quality|balanced|performance)-fg-(off|on)$')) { return $null }
    $size = switch -CaseSensitive ($Matches[1]) { '1080p' { '1920x1080' } '1440p' { '2560x1440' } '4k' { '3840x2160' } }
    return [ordered]@{ resolution = $size; upscaler_mode = $Matches[2]; frame_generation = $(if ($Matches[3] -ceq 'on') { '2x' } else { 'off' }) }
}

# v0.2: read a text file while another process may still hold it open (null when it cannot be read).
function Read-SharedText {
    param([string]$Path)
    try {
        $fs = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)
        try { $sr = New-Object IO.StreamReader($fs); return $sr.ReadToEnd() } finally { $fs.Dispose() }
    } catch { return $null }
}

# v0.2: copy one file with read sharing (capped); false when it cannot be copied.
function Copy-LogFileShared {
    param([string]$From, [string]$To, [long]$MaxBytes = 536870912)
    $in = $null; $o = $null
    try {
        if (-not (Test-Path -LiteralPath $From -PathType Leaf)) { return $false }
        $in = [IO.File]::Open($From, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)
        if ($in.Length -gt $MaxBytes) { return $false }
        $o = [IO.File]::Create($To)
        $in.CopyTo($o)
        return $true
    } catch { return $false } finally { if ($in) { $in.Dispose() }; if ($o) { $o.Dispose() } }
}

# v0.2: copy a log folder file by file with read sharing; one locked file does not stop the others.
function Copy-LogFolderShared {
    param([string]$From, [string]$To)
    New-Item -ItemType Directory -Force -Path $To | Out-Null
    foreach ($f in @(Get-ChildItem -LiteralPath $From -File -ErrorAction SilentlyContinue)) {
        if (-not (Copy-LogFileShared -From $f.FullName -To (Join-Path $To $f.Name))) { Write-Host ('warning: not copied: ' + $f.Name) }
    }
}

# The console profile word (a closed pair); anything else is refused.
function Get-ConsoleDecision {
    param([string]$Console, [bool]$SeriesXSwitch)
    if ($SeriesXSwitch) { return 'series-x' }
    if ($Console -ceq 'series-x' -or $Console -ceq 'series-s') { return $Console }
    return $null
}

# Install wizard W0: one path of the per-user setup file (%LOCALAPPDATA%\mbench\config.toml). Absolute
# drive path, no . or .. component, no trailing dot or space, no device or UNC form; returns the path
# without a trailing backslash, or $null.
function Get-BenchConfigPath {
    param([string]$Value)
    if (($null -eq $Value) -or ($Value -cnotmatch '^[A-Za-z]:\\[^<>"|?*\x00-\x1f]+$') -or ($Value.Substring(2).Contains(':'))) { return $null }
    $v = $Value.TrimEnd('\')
    foreach ($c in $v.Substring(3).Split('\')) {
        if (($c -ceq '') -or ($c -ceq '.') -or ($c -ceq '..') -or $c.EndsWith('.') -or $c.EndsWith(' ')) { return $null }
    }
    return $v
}

# Install wizard W0 (second layer; mbench's own config reader is the first): the setup file text -> the
# benchmark copy root and the runs folder. $null text = no file = the per-user store defaults under
# %LOCALAPPDATA%\<store> (matching config::defaults_for); never a developer layout. A present but
# wrong file is a refusal, never a fallback. The benchmark copy may not be, lie inside or contain the
# play install.
function Get-BenchRootsDecision {
    param([AllowNull()][object]$ConfigText, [string]$LocalAppData, [string]$StoreName = 'mbench')
    $store = if ([string]::IsNullOrEmpty($StoreName)) { 'mbench' } else { $StoreName }
    if ([string]::IsNullOrEmpty($LocalAppData) -or ($LocalAppData -cnotmatch '^[A-Za-z]:\\') -or ($LocalAppData.EndsWith('\'))) {
        return [pscustomobject]@{ Verdict = 'REFUSE: NO_LOCALAPPDATA: Windows did not say where your user data folder is'; Bench = $null; Runs = $null; Dev = $false; Play = $null }
    }
    $base = $LocalAppData.TrimEnd('\')
    if ($null -eq $ConfigText) {
        return [pscustomobject]@{ Verdict = 'PROCEED'; Bench = ($base + '\' + $store + '\bench-copy'); Runs = ($base + '\' + $store + '\runs'); Dev = $false; Play = $null }
    }
    $kv = @{}
    foreach ($line in ($ConfigText -split "`r?`n")) {
        $l = $line.Trim()
        if (($l -ceq '') -or $l.StartsWith('#')) { continue }
        $m = [regex]::Match($l, "^([a-z_]+)\s*=\s*(?:'([^']*)'|`"((?:[^`"\\]|\\[\\`"])*)`")$")
        if (-not $m.Success) { return [pscustomobject]@{ Verdict = 'REFUSE: CONFIG_SYNTAX: the setup file is damaged'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
        $val = if ($m.Groups[2].Success) { $m.Groups[2].Value } else { $m.Groups[3].Value -replace '\\(.)', '$1' }
        if ((@('play_install', 'bench_root', 'runs_root', 'presentmon') -cnotcontains $m.Groups[1].Value) -or $kv.ContainsKey($m.Groups[1].Value)) { return [pscustomobject]@{ Verdict = 'REFUSE: CONFIG_KEY: the setup file is damaged'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
        $p = Get-BenchConfigPath -Value $val
        if ($null -eq $p) { return [pscustomobject]@{ Verdict = 'REFUSE: CONFIG_BAD_PATH: the setup file is damaged'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
        $kv[$m.Groups[1].Value] = $p
    }
    if (-not $kv.ContainsKey('bench_root')) { return [pscustomobject]@{ Verdict = 'REFUSE: CONFIG_NO_BENCH_ROOT: the setup file names no benchmark copy'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
    $bench = $kv['bench_root']
    $runs = if ($kv.ContainsKey('runs_root')) { $kv['runs_root'] } else { ($LocalAppData.TrimEnd('\') + '\' + $StoreName + '\runs') }
    if ($kv.ContainsKey('play_install')) {
        $playRoot = $kv['play_install']
        if (Test-PathOverlap -A $bench -B $playRoot) { return [pscustomobject]@{ Verdict = 'REFUSE: TARGET_IS_PLAY_INSTALL: the benchmark copy must be a separate folder from the play install'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
        if (Test-PathOverlap -A $runs -B $playRoot) { return [pscustomobject]@{ Verdict = 'REFUSE: TARGET_IS_PLAY_INSTALL: the runs folder must be a separate folder from the play install'; Bench = $null; Runs = $null; Dev = $false; Play = $null } }
    }
    $play = if ($kv.ContainsKey('play_install')) { $kv['play_install'] } else { $null }
    return [pscustomobject]@{ Verdict = 'PROCEED'; Bench = $bench; Runs = $runs; Dev = $false; Play = $play }
}

# Install wizard W0: a copy that is not the developer's own must carry the marker mbench wrote when it
# made the copy (random copy_id, created_by mbench).
function Get-BenchMarkerDecision {
    param([bool]$IsDev, [AllowNull()][object]$MarkerText)
    if ($IsDev) { return 'PROCEED' }
    if ([string]::IsNullOrEmpty($MarkerText)) { return 'REFUSE: NO_MARKER: the benchmark copy has no mbench marker' }
    if (($MarkerText -cnotmatch '"created_by"\s*:\s*"(mbench|lbench)"') -or ($MarkerText -cnotmatch '"copy_id"\s*:\s*"[0-9a-f]{32}"')) { return 'REFUSE: MARKER_MISMATCH: the benchmark copy marker was not made by mbench' }
    return 'PROCEED'
}

# Phase 1: the settings file must be exactly <test root>\data\7952987A\settings.ini of the test
# copy, and no component of its path a reparse point (Attrs from Get-VhPathAttrs, drive .. file).
# -ExpectedRoot is the configured benchmark copy (required; no developer default).
function Get-PresetPathDecision {
    param([string]$SettingsPath, [string]$TestRoot, [object[]]$Attrs, [string]$ExpectedRoot = '')
    if (($ExpectedRoot -ceq '') -or ($TestRoot -cne $ExpectedRoot)) { return 'REFUSE: PRESET_PATH: not the test copy' }
    if ($SettingsPath -ine ($TestRoot + '\data\7952987A\settings.ini')) { return 'REFUSE: PRESET_PATH: not the test copy settings file' }
    if ($null -eq $Attrs -or $Attrs.Count -lt 2) { return 'REFUSE: PRESET_PATH: attributes unreadable' }
    foreach ($a in $Attrs) {
        if ($null -eq $a) { return 'REFUSE: PRESET_PATH: attributes unreadable' }
        if (([int64]$a -band 0x400) -ne 0) { return 'REFUSE: PRESET_PATH: reparse point' }
    }
    if (([int64]$Attrs[$Attrs.Count - 1] -band 0x10) -ne 0) { return 'REFUSE: PRESET_PATH: a folder' }
    return 'PROCEED'
}

# Phase 1: the settings text with each preset key set (line endings and every other byte kept).
# Each key must appear exactly once as a 'key = value' line, else REFUSE (never a guess).
function Set-PresetSettingsText {
    param([string]$Text, $Values)
    $cr = [string][char]13
    $lines = $Text.Split([char]10)
    $missing = [System.Collections.Generic.List[string]]::new()
    foreach ($k in $Values.Keys) {
        $hits = 0
        for ($i = 0; $i -lt $lines.Length; $i++) {
            $l = $lines[$i]
            $hasCr = $l.EndsWith($cr)
            $body = $(if ($hasCr) { $l.Substring(0, $l.Length - 1) } else { $l })
            if ($body -cmatch ('^' + [regex]::Escape($k) + '\s*=')) {
                $hits++
                $lines[$i] = $k + ' = ' + $Values[$k] + $(if ($hasCr) { $cr } else { '' })
            }
        }
        if ($hits -gt 1) { return ('REFUSE: PRESET_KEY: ' + $k + ' found ' + $hits + ' times') }
        if ($hits -eq 0) { $missing.Add($k) }
    }
    if ($missing.Count -gt 0) {
        # Phase 1 sparse settings (a runner's own data file): insert the missing keys at the end of the
        # existing [picture] section, before the next section or EOF; every other byte is kept.
        $pic = @()
        for ($i = 0; $i -lt $lines.Length; $i++) {
            $l = $lines[$i]
            $body = $(if ($l.EndsWith($cr)) { $l.Substring(0, $l.Length - 1) } else { $l })
            if ($body -imatch '^\s*\[picture\]\s*$') { $pic += $i }
        }
        if ($pic.Count -eq 0) { return 'REFUSE: PRESET_SECTION: no [picture] section for a missing preset key' }
        if ($pic.Count -gt 1) { return ('REFUSE: PRESET_SECTION: [picture] found ' + $pic.Count + ' times') }
        $insertAt = $lines.Length
        for ($i = $pic[0] + 1; $i -lt $lines.Length; $i++) {
            $l = $lines[$i]
            $body = $(if ($l.EndsWith($cr)) { $l.Substring(0, $l.Length - 1) } else { $l })
            if ($body -match '^\s*\[[^\]]+\]\s*$') { $insertAt = $i; break }
        }
        # A file that ends with a newline has a final empty element after the last line: insert before it.
        $hadFinalNewline = ($lines.Length -gt 0) -and ($lines[$lines.Length - 1] -ceq '')
        if (($insertAt -eq $lines.Length) -and $hadFinalNewline) { $insertAt = $lines.Length - 1 }
        $crlf = $false
        foreach ($l in $lines) { if (($l.Length -gt 0) -and $l.EndsWith($cr)) { $crlf = $true; break } }
        $ins = [System.Collections.Generic.List[string]]::new()
        for ($m = 0; $m -lt $missing.Count; $m++) {
            $k = $missing[$m]
            $suffix = ''
            if ($crlf -and -not (($insertAt -eq $lines.Length) -and ($m -eq ($missing.Count - 1)))) { $suffix = $cr }
            $ins.Add($k + ' = ' + $Values[$k] + $suffix)
        }
        $out = [System.Collections.Generic.List[string]]::new()
        for ($i = 0; $i -lt $insertAt; $i++) { $out.Add($lines[$i]) }
        foreach ($x in $ins) { $out.Add($x) }
        for ($i = $insertAt; $i -lt $lines.Length; $i++) { $out.Add($lines[$i]) }
        $lines = $out.ToArray()
    }
    return ('PROCEED:' + ($lines -join [string][char]10))
}

# Phase 1: an environment override wins over settings.ini; a preset run refuses them.
# S-OPTI (O3): one exception, the tool's own preset resolution: the name exactly LARP_RESOLUTION, the launch
# profile's resolution slot exactly that name, and process value == planned value == the preset resolution
# (ordinal). Any -ExtraEnv of the three names refuses; every other preset name stays refused.
function Get-PresetEnvDecision {
    param([string[]]$Names, [string]$ResolutionName = '', $Planned = $null, $ProcessValues = $null, [string]$PresetResolution = '', [string[]]$ExtraNames = @())
    $three = @('LARP_RESOLUTION', 'LARP_UPSCALER_SCALE', 'LARP_FRAME_GENERATION')
    foreach ($n in @($ExtraNames)) {
        $u = ([string]$n).ToUpperInvariant()
        if ($three -contains $u) { return ('REFUSE: PRESET_ENV: -ExtraEnv ' + $u + ' overrides the preset') }
    }
    foreach ($n in $Names) {
        $u = ([string]$n).ToUpperInvariant()
        if ($three -contains $u) {
            $exact = 0
            if ($null -ne $Planned) { foreach ($pk in @($Planned.Keys)) { if (([string]$pk) -ceq 'LARP_RESOLUTION') { $exact++ } } }
            $plannedOk = ($exact -eq 1) -and (([string]$Planned['LARP_RESOLUTION']) -ceq $PresetResolution)
            $processOk = ($null -ne $ProcessValues) -and (([string]$ProcessValues[[string]$n]) -ceq $PresetResolution)
            if ((([string]$n) -ceq 'LARP_RESOLUTION') -and ($ResolutionName -ceq 'LARP_RESOLUTION') -and ($PresetResolution -cne '') -and $plannedOk -and $processOk) { continue }
            return ('REFUSE: PRESET_ENV: ' + $u + ' overrides the preset')
        }
    }
    return 'PROCEED'
}

# S-OPTI (O2): whether this run edits the gated benchmark copy's bin\OptiScaler.ini (through
# `mbench opti-preset apply`, never PowerShell): only a frame-generation-off preset on the gated plugin path
# of the benchmark copy. A launcher runtime run (-Runtime), a sweep, a first start, a run without the plugin
# gate and a frame-generation-on preset write no OptiScaler.ini.
function Get-OptiPresetDecision {
    param([string]$Preset, [bool]$RuntimeMode, [bool]$Sweep, [bool]$ViceHook, [bool]$Director, [bool]$FirstStart)
    if (-not $Preset) { return 'SKIP: no preset' }
    if ($RuntimeMode) { return 'SKIP: a launcher runtime run writes no OptiScaler.ini' }
    if ($Sweep) { return 'SKIP: a sweep run writes no OptiScaler.ini here' }
    if ($FirstStart) { return 'SKIP: a first start writes no OptiScaler.ini' }
    if (-not $ViceHook) { return 'SKIP: only the gated plugin path edits OptiScaler.ini' }
    if ($Preset -cnotmatch '^(1080p|1440p|4k)-(native|quality|balanced|performance)-fg-off$') { return 'SKIP: the preset does not turn frame generation off (it is never turned on)' }
    if ($Director) { return 'APPLY: director-installed' }
    return 'APPLY: vicehook'
}

function Get-DirectorGoDecision {
    param([double]$WorldAt, [double]$Elapsed, [bool]$Done, [double]$LastTapS = -1)
    if ($Done -or ($WorldAt -lt 0)) { return 'WAIT' }
    if ((($Elapsed - $WorldAt) -ge 30) -and (($LastTapS -lt 0) -or (($Elapsed - $LastTapS) -ge 5))) { return 'GO' }
    return 'WAIT'
}

# Input script (open-loop, read by larp once at HUB start; times are since launch). Plain runs: A every 5 s from
# 10 s to 600 s, every 10 s to 1500 s (unchanged). V1-5b.VS SECVS-14 (amended): a -Director -Plan run taps A
# every 5 s from 10 s to 110 s and never after, so no A tap reaches the go event or a measurement window.
function Get-VhInputScriptLines {
    param([bool]$DirectorPlan)
    $lines = @('# lbench: tap A through the title screens (open-loop)')
    if ($DirectorPlan) {
        for ($s = 10; $s -le 110; $s += 5) { $lines += "${s}s press A" }   # was 150 (2026-12-15): world is reached by ~50-100 s; GO waits for the last tap
        return , $lines
    }
    for ($s = 10; $s -le 600; $s += 5) { $lines += "${s}s press A" }
    for ($s = 610; $s -le 1500; $s += 10) { $lines += "${s}s press A" }
    return , $lines
}

# True when an existing menu.txt is the tool's own (the canonical default MENU_TXT, or a script this
# tool generated: plain 210 lines ending at 1500 s, or -Director -Plan 22 lines ending at 110 s), so
# it may be replaced; a user-edited file is never overwritten.
function Test-VhInputScriptReplaceable {
    param([string[]]$Lines, [double]$LastTap)
    if (($null -eq $Lines) -or ($Lines.Count -eq 0)) { return $false }
    if (($Lines.Count -eq 1) -and ($Lines[0] -ceq '# lbench lab input script (v0 placeholder: no scripted input)')) { return $true }
    if ($Lines[0] -cne '# lbench: tap A through the title screens (open-loop)') { return $false }
    return ((($Lines.Count -eq 22) -and ($LastTap -eq 110)) -or (($Lines.Count -eq 210) -and ($LastTap -eq 1500)))
}

# The last scheduled tap (seconds since launch) of an input script, -1 if none. Any line that is not a comment
# or an exact `<n>s press A` tap is unknown and gives 1e9 (the go event is then never created: fail closed).
function Get-VhInputScriptLastTap {
    param([string[]]$Lines)
    $last = -1.0
    foreach ($l in @($Lines)) {
        if ($null -eq $l) { return 1e9 }
        if ($l.StartsWith('#')) { continue }
        if ($l -cmatch '^(0|[1-9]\d{0,5})s press A\z') { $last = [Math]::Max($last, [double]$Matches[1]); continue }
        return 1e9
    }
    return $last
}

# ---------------------------------------------------------------------------------------------------
# Gatherers (read the real state; no writes).
# ---------------------------------------------------------------------------------------------------

function Get-VhIsAdmin {
    $pr = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    return ($pr.IsInRole('Administrators') -or $pr.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))
}

# Attributes of each path component without following the last one ([IO.File]::GetAttributes returns a
# link's own attributes); $null for a component that cannot be read.
function Get-VhPathAttrs {
    param([string]$Path)
    $chain = Get-VhPathChain -Path $Path
    if ($null -eq $chain) { return , @($null) }
    $out = New-Object 'object[]' $chain.Length
    for ($i = 0; $i -lt $chain.Length; $i++) {
        try { $out[$i] = [int64][IO.File]::GetAttributes($chain[$i]) } catch { $out[$i] = $null }
    }
    return , $out
}

# R1-24 A2 gatherer: drive root .. <root>\bin.
function Get-VhBinDirAttrs {
    param([string]$Root)
    return , (Get-VhPathAttrs -Path ($Root.TrimEnd('\') + '\bin'))
}

function Get-VhAclFacts {
    param([string]$Path)
    $a = Get-Acl -LiteralPath $Path
    $rules = @()
    foreach ($r in $a.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
        $rules += [pscustomobject]@{ Sid = [string]$r.IdentityReference.Value; Type = [string]$r.AccessControlType; Rights = [string]$r.FileSystemRights; Inherited = [bool]$r.IsInherited }
    }
    return [pscustomobject]@{ AreAccessRulesProtected = [bool]$a.AreAccessRulesProtected; OwnerSid = [string]$a.GetOwner([Security.Principal.SecurityIdentifier]).Value; Rules = $rules }
}

# Run mbench.exe with arguments; stdout and stderr captured. -LocalAppData sets LOCALAPPDATA for that
# child only (R1-24 B override plumbing). Exit codes are returned, never used to pass the arm gate.
# V1-1: the run id of the sweep marker, read size-capped (16 KiB); '' when unreadable or absent.
function Read-SweepMarkerRunId {
    param([string]$Path)
    $fi = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (($null -eq $fi) -or $fi.PSIsContainer -or ($fi.Length -gt 16384)) { return '' }
    $m = [regex]::Match([IO.File]::ReadAllText($Path), '"run_id"\s*:\s*"([0-9a-f]{32})"')
    if ($m.Success) { return $m.Groups[1].Value }
    return ''
}

function Invoke-Mbench {
    param([string[]]$Arguments, [string]$LocalAppData = '')
    foreach ($a in $Arguments) {
        if ($a.Contains('"') -or $a.EndsWith('\')) { throw "refused: mbench argument form" }
    }
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $script:mbench
    $psi.Arguments = (($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [Text.Encoding]::UTF8
    if ($LocalAppData) { $psi.EnvironmentVariables['LOCALAPPDATA'] = $LocalAppData }
    $proc = [System.Diagnostics.Process]::Start($psi)
    $errTask = $proc.StandardError.ReadToEndAsync()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $proc.WaitForExit()
    return [pscustomobject]@{ ExitCode = $proc.ExitCode; StdOut = $stdout; StdErr = $errTask.Result }
}

function ConvertFrom-MbenchJson {
    param([string]$Text)
    if (($null -eq $Text) -or ($Text.Trim().Length -eq 0)) { return $null }
    try { return ($Text | ConvertFrom-Json) } catch { return $null }
}

# `vh state --package $here [--bin-baseline <real LA baseline>] --json`, parsed whatever the exit code.
function Get-VhState {
    param([switch]$WithBaseline)
    $a = @('vh', 'state', '--package', $script:here)
    if ($WithBaseline) { $a += @('--bin-baseline', $script:vhBaseline) }
    $a += '--json'
    $r = Invoke-Mbench -Arguments $a -LocalAppData $script:LocalAppDataOverride
    # The exit code is logged only (R1-24 A1).
    $script:vhStateExitCodes += $r.ExitCode
    return (ConvertFrom-MbenchJson -Text $r.StdOut)
}

# V1-P: `vh state --package $here --arm <arm> --include-private --json`, parsed. The private part
# (title path, manifest names) is held in memory only and never written to the run folder.
function Get-VhTrustState {
    param([string]$Arm)
    $r = Invoke-Mbench -Arguments @('vh', 'state', '--package', $script:here, '--arm', $Arm, '--include-private', '--json') -LocalAppData $script:LocalAppDataOverride
    $script:vhStateExitCodes += $r.ExitCode
    return (ConvertFrom-MbenchJson -Text $r.StdOut)
}

# A2 then A1 for one phase: returns the parsed state, or throws a refusal.
# S-TESTER (R3): -Arm runs the arm-gated `vh state` first (kept in $script:vhLastTrust for the
# launch-trust decision of the same phase) and passes its trust tier to Get-VhArmGate.
function Get-VhGatedState {
    param([string]$Phase, [string]$Arm)
    if ((Get-VhBinDirDecision -Attrs (Get-VhBinDirAttrs -Root $script:here)) -cne 'PROCEED') {
        throw 'refused: bin folder not plain'
    }
    $script:vhLastTrust = Get-VhTrustState -Arm $Arm
    $tier = 'none'
    if (($null -ne $script:vhLastTrust) -and ($null -ne $script:vhLastTrust.arm_gate) -and ($script:vhLastTrust.arm_gate.trust_tier -is [string])) { $tier = $script:vhLastTrust.arm_gate.trust_tier }
    $st = Get-VhState -WithBaseline
    $g = Get-VhArmGate -State $st -Phase $Phase -Tier $tier
    if ($g -cne 'PROCEED') { throw ('refused: ' + $g.Substring(8)) }
    return $st
}

# S-TESTER (rule 8): after a PROCEED, keep the phase's tier (every later phase must report the same)
# and the record digest prefix (summary.json carries the tier and this prefix only).
function Set-VhTrustTier {
    param($State)
    $script:vhTrustTier = [string]$State.arm_gate.trust_tier
    $script:vhRecordDigest12 = $null
    if ($script:vhTrustTier -ceq 'recorded') { $script:vhRecordDigest12 = [string]$State.arm_gate.record_digest12 }
}
$script:vhTrustTier = ''
$script:vhRecordDigest12 = $null
$script:vhLastTrust = $null

# S-GENERIC (G4): the launch facts of one phase's arm-gated state. `launch_facts` and `engine_exe` must be in
# arm_gate with exact-case keys and equal at every phase call. On `inferred`: no -ExtraEnv, never -Runtime, and
# the launch block must be the generic block for exactly the recorded exe; a generic block on a profiled runtime
# refuses too. Codes: GENERIC_STATE_FIELD, GENERIC_EXTRA_ENV, GENERIC_BLOCK_MISMATCH.
# S-GENERIC v2 (R1 + R3, R5): an engine family stem the tool accepts: ^[a-z][a-z0-9]{3,15}$ and not on the one deny
# list. The list mirrors ENGINE_STEM_DENY in crates\mbench-runtime\src\compat.rs (a probe row checks they agree).
function Test-VhEngineStem {
    param([string]$Stem)
    $deny = @(
        'mbench', 'lbench', 'medusa', 'medusa-bench', 'medusabench', 'vicehook', 'vh', 'director', 'presentmon', 'optiscaler',
        'temp', 'tmp', 'microsoft', 'packages', 'programs', 'publishers', 'virtualstore', 'history', 'comms', 'connecteddevicesplatform', 'crashdumps', 'd3dscache', 'placeholdertilelogofolder', 'peerdistrepub',
        'elevateddiagnostics', 'diagnostics', 'packagestaging', 'microsoftedge', 'windows', 'windowsapps', 'system32', 'fontcache', 'iconcache', 'inetcache', 'speech', 'squirreltemp',
        'local', 'locallow', 'roaming', 'appdata', 'low',
        'nvidia', 'amd', 'ati', 'intel', 'dxcache', 'glcache', 'nv_cache',
        'cache', 'caches', 'data', 'logs', 'crashreports', 'crashpad',
        'conin$', 'conout$', 'comspec', 'path', 'pathext', 'windir', 'systemroot', 'systemdrive', 'homedrive', 'homepath', 'username', 'userprofile', 'userdomain', 'computername',
        'programdata', 'programfiles', 'programw6432', 'public', 'psmodulepath', 'os', 'processor_architecture', 'number_of_processors', 'allusersprofile',
        'commonprogramfiles', 'driverdata', 'logonserver', 'onedrive', 'sessionname', 'localappdata', 'prompt',
        'con', 'nul', 'aux', 'prn', 'com0', 'com1', 'com2', 'com3', 'com4', 'com5', 'com6', 'com7', 'com8', 'com9', 'lpt0', 'lpt1', 'lpt2', 'lpt3', 'lpt4', 'lpt5', 'lpt6', 'lpt7', 'lpt8', 'lpt9',
        'processor', 'number', 'common', 'program', 'system', 'user', 'session', 'logon', 'powershell', 'pwsh', 'dotnet', 'nuget', 'msbuild', 'vscode', 'java', 'jdk', 'gradle', 'maven', 'python', 'pipenv', 'poetry', 'conda',
        'node', 'yarn', 'pnpm', 'cargo', 'rustup', 'rust', 'gopath', 'docker', 'kube', 'azure', 'google', 'mozilla', 'discord', 'steam', 'dropbox', 'bitwarden', 'onepassword', 'keepass', 'lastpass',
        'http', 'https', 'proxy', 'cuda', 'dxvk', 'mesa', 'xdg', 'home', 'generic', 'larpcity',
        'explorer', 'svchost', 'lsass', 'winlogon', 'conhost', 'rundll32', 'taskmgr', 'notepad', 'psmodule', 'complus',
        'csrss', 'wininit', 'services', 'smss', 'dwm', 'msedge', 'chrome', 'firefox')
    if ([string]::IsNullOrEmpty($Stem) -or ($Stem -cnotmatch '^[a-z][a-z0-9]{3,15}\z')) { return $false }
    return (-not ($deny -ccontains $Stem))
}

# S-GENERIC v2 (R5, R7): the generic block rebuilt from (stem, exe): for `larp` the larpcity block's prefix, names,
# meters, crash prefixes and banner; for another family UPPER(stem)_ names, <stem>_gpu / <stem>_hle, crash prefix and
# banner the stem. The optional slots' null-ness is taken by the caller from the block it checks.
function Get-VhGenericBlockFor {
    param([string]$Stem, [string]$Exe)
    $p = $(if ($Stem -ceq 'larp') { 'LARP_' } else { $Stem.ToUpperInvariant() + '_' })
    $meters = $(if ($Stem -ceq 'larp') { @('larp_gpu', 'larp_hle', 'victory_gpu', 'clancy_gpu', 'darner_gpu', 'jaxe_gpu') } else { @(($Stem + '_gpu'), ($Stem + '_hle')) })
    $crash = $(if ($Stem -ceq 'larp') { @('larp', 'victory') } else { @($Stem) })
    return [pscustomobject]@{
        exe = 'bin\' + $Exe
        exe_names = @($Exe)
        env_prefix = $p
        env = [pscustomobject]@{ data_dir = ($p + 'DATA_DIR'); cache_dir = ($p + 'CACHE_DIR'); game_dir = $null; input_script = ($p + 'INPUT_SCRIPT'); no_mods = ($p + 'NO_MODS'); frame_rate = ($p + 'FRAME_RATE'); dlss_path = ($p + 'DLSS_PATH'); fsr_path = ($p + 'FSR_PATH'); ds_triggers = ($p + 'DS_TRIGGERS'); prompts = ($p + 'PROMPTS'); trainer = ($p + 'TRAINER') }
        log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @($meters); grammar = @('larp-canonical', 'fork-victory'); world_layout = 'semicolon'; crash_prefixes = @($crash); gpu_banner = $true }
        banner = $Stem
        console_required = $false
        game_dir_source = 'package'
        mods_dirs = @('mods')
        run_args = @('run', '{game}', '--execute', '--console', '{console}', '--', '-skipToIIS')
        runtime_profile = 'generic-larp'
        settings_ini = 'data\7952987A\settings.ini'
    }
}

function Get-VhLaunchFactsDecision {
    param($State, [string]$PriorFacts, [string]$PriorExe, $LaunchProfile, [int]$ExtraEnvPairs, [bool]$RuntimeMode, [string]$PriorStem = '')
    $g = $null
    if ($null -ne $State) { $g = $State.arm_gate }
    if ($null -eq $g) { return 'REFUSE: GENERIC_STATE_FIELD: arm_gate missing' }
    $want = @('launch_facts', 'engine_exe', 'engine_stem')
    $names = @($g.PSObject.Properties | ForEach-Object { [string]$_.Name })
    foreach ($n in $names) { if (($want -contains $n) -and ($want -cnotcontains $n)) { return 'REFUSE: GENERIC_STATE_FIELD: a launch-facts key differs in case' } }
    foreach ($k in $want) { if ($names -cnotcontains $k) { return ('REFUSE: GENERIC_STATE_FIELD: ' + $k + ' missing') } }
    $f = $g.launch_facts
    $e = $g.engine_exe
    if (($f -isnot [string]) -or (@('profiled', 'inferred') -cnotcontains $f)) { return 'REFUSE: GENERIC_STATE_FIELD: launch_facts is not profiled or inferred' }
    if (($e -isnot [string]) -or ($e -cnotmatch '^[a-z0-9_-][a-z0-9._-]{0,43}\.exe\z')) { return 'REFUSE: GENERIC_STATE_FIELD: engine_exe is not a plain exe name' }
    # S-GENERIC v2 (R5): the family stem from the consented record, re-checked here (shape + the one deny list).
    $st = $g.engine_stem
    if (($st -isnot [string]) -or (-not (Test-VhEngineStem -Stem $st))) { return 'REFUSE: GENERIC_STEM_REFUSED: engine_stem is not an allowed engine family' }
    if ((-not [string]::IsNullOrEmpty($PriorFacts)) -or (-not [string]::IsNullOrEmpty($PriorExe)) -or (-not [string]::IsNullOrEmpty($PriorStem))) {
        if (($PriorFacts -cne $f) -or ($PriorExe -cne $e) -or ($PriorStem -cne $st)) { return 'REFUSE: GENERIC_STATE_FIELD: launch facts changed between phases' }
    }
    if (($f -ceq 'profiled') -and ($st -cne 'larp')) { return 'REFUSE: GENERIC_STATE_FIELD: a profiled runtime is of the larp family' }
    if (($st -cne 'larp') -and ($e -cne ($st + '.exe'))) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: the engine exe is not named after its family' }
    $isGeneric = ($null -ne $LaunchProfile) -and ($LaunchProfile.runtime_profile -ceq 'generic-larp')
    if ($f -ceq 'profiled') {
        if ($isGeneric) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block for a profiled runtime' }
        return 'PROCEED'
    }
    if ($ExtraEnvPairs -ne 0) { return 'REFUSE: GENERIC_EXTRA_ENV: -ExtraEnv is not allowed when the launch settings were inferred' }
    if ($RuntimeMode) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: -Runtime is not allowed when the launch settings were inferred' }
    if (-not $isGeneric) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block is not the generic block' }
    $xn = @($LaunchProfile.exe_names)
    if (([string]$LaunchProfile.exe -cne ('bin\' + $e)) -or ($xn.Count -ne 1) -or ([string]$xn[0] -cne $e)) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block is for another exe' }
    # S-GENERIC (P3): the whole block must equal the one rebuilt here from the exe name and the slots by the fixed
    # rule of compat::generic_block: the larpcity block with only exe, exe_names, runtime_profile and the absent
    # optional env slots (null) changed. The four required slots are never null. Self-contained on purpose.
    # S-GENERIC v2 (R5): rebuilt from (stem, exe, slots) by Get-VhGenericBlockFor (compat::generic_block_for).
    function Test-VhJsonSame {
        param($A, $B)
        if (($null -eq $A) -or ($null -eq $B)) { return (($null -eq $A) -and ($null -eq $B)) }
        if ($A -is [string]) { return (($B -is [string]) -and ($A -ceq $B)) }
        if ($A -is [bool]) { return (($B -is [bool]) -and ($A -eq $B)) }
        if ($A -is [array]) {
            if (($B -isnot [array]) -or ($A.Count -ne $B.Count)) { return $false }
            for ($i = 0; $i -lt $A.Count; $i++) { if (-not (Test-VhJsonSame -A $A[$i] -B $B[$i])) { return $false } }
            return $true
        }
        if ($A -is [System.Management.Automation.PSCustomObject]) {
            if ($B -isnot [System.Management.Automation.PSCustomObject]) { return $false }
            $an = @($A.PSObject.Properties | ForEach-Object { [string]$_.Name })
            $bn = @($B.PSObject.Properties | ForEach-Object { [string]$_.Name })
            if ($an.Count -ne $bn.Count) { return $false }
            foreach ($n in $an) {
                if ($bn -cnotcontains $n) { return $false }
                if (-not (Test-VhJsonSame -A $A.$n -B $B.$n)) { return $false }
            }
            return $true
        }
        return $false
    }
    $gw = Get-VhGenericBlockFor -Stem $st -Exe $e
    foreach ($k in @('frame_rate', 'dlss_path', 'fsr_path', 'ds_triggers', 'prompts', 'trainer')) {
        if (($null -ne $LaunchProfile.env) -and ($null -eq $LaunchProfile.env.$k)) { $gw.env.$k = $null }
    }
    if (-not (Test-VhJsonSame -A $gw -B $LaunchProfile)) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block differs from the generic block for this exe' }
    return 'PROCEED'
}

# S-GENERIC order: where a generic launch block may run. The gated -ViceHook -Director path (no sweep), or the
# first start of an accepted copy (-FirstStart with no plugin and no sweep). Every other combination refuses.
function Get-GenericBlockPathDecision {
    param([bool]$Generic, [bool]$ViceHook, [bool]$Director, [bool]$Sweep, [bool]$FirstStart)
    if (-not $Generic) { return 'PROCEED' }
    if ($FirstStart) {
        if ($ViceHook -or $Director -or $Sweep) { return 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic first start stages no plugin and is not a sweep' }
        return 'PROCEED'
    }
    if ($ViceHook -and $Director -and (-not $Sweep)) { return 'PROCEED' }
    return 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block needs the gated -ViceHook -Director path'
}

# S-GENERIC order: a generic first start also sets the recorded exe stem's no-mods name (UPPER(stem)_NO_MODS=1)
# beside the block's LARP_NO_MODS. Empty on every other path. G9 P4: only a game stem: the recorded exe's shape
# (generic_exe_shape_ok), not reserved (the list below, com1-9/lpt1-9), and not the name of a variable this process has.
function Get-VhFirstStartStemNoMods {
    param([bool]$FirstStart, [string]$Facts, [string]$EngineExe)
    if ((-not $FirstStart) -or ($Facts -cne 'inferred')) { return '' }
    # The reserved exe stems: the mirror of GENERIC_STEM_DENY in crates\mbench-runtime\src\compat.rs (a probe row
    # checks they agree), the Windows device names, and the names of Windows' own environment variables.
    $deny = @(
        'mbench', 'lbench', 'medusa', 'medusa-bench', 'medusabench', 'vicehook', 'vh', 'director', 'presentmon', 'optiscaler',
        'temp', 'tmp', 'microsoft', 'packages', 'programs', 'publishers', 'virtualstore', 'history', 'comms', 'connecteddevicesplatform', 'crashdumps', 'd3dscache', 'placeholdertilelogofolder', 'peerdistrepub',
        'elevateddiagnostics', 'diagnostics', 'packagestaging', 'microsoftedge', 'windows', 'windowsapps', 'system32', 'fontcache', 'iconcache', 'inetcache', 'speech', 'squirreltemp',
        'local', 'locallow', 'roaming', 'appdata', 'low',
        'nvidia', 'amd', 'ati', 'intel', 'dxcache', 'glcache', 'nv_cache',
        'cache', 'caches', 'data', 'logs', 'crashreports', 'crashpad',
        'con', 'prn', 'aux', 'nul', 'conin$', 'conout$',
        'comspec', 'path', 'pathext', 'windir', 'systemroot', 'systemdrive', 'homedrive', 'homepath', 'username', 'userprofile', 'userdomain', 'computername',
        'programdata', 'programfiles', 'programw6432', 'public', 'psmodulepath', 'os', 'processor_architecture', 'number_of_processors', 'allusersprofile',
        'commonprogramfiles', 'driverdata', 'logonserver', 'onedrive', 'sessionname', 'localappdata', 'prompt', 'larp', 'lbench', 'mbench')
    if ($EngineExe -cnotmatch '^[a-z0-9_-][a-z0-9._-]{0,43}\.exe\z') { return '' }
    $stem = $EngineExe.Substring(0, $EngineExe.Length - 4).TrimEnd('.')
    $first = $stem.Split('.')[0]
    if (($stem.Length -eq 0) -or ($deny -contains $stem) -or ($deny -contains $first) -or ($first -match '^(com|lpt)[0-9]\z')) { return '' }
    if (Test-Path -LiteralPath ('Env:' + $stem)) { return '' }
    return ($stem.ToUpperInvariant() + '_NO_MODS')
}

# S-GENERIC (G4): after a PROCEED keep the phase's launch facts (every later phase must report the same).
function Set-VhLaunchFacts {
    param($State)
    $script:vhLaunchFacts = [string]$State.arm_gate.launch_facts
    $script:vhEngineExe = [string]$State.arm_gate.engine_exe
    $script:vhEngineStem = [string]$State.arm_gate.engine_stem
}
$script:vhLaunchFacts = ''
$script:vhEngineExe = ''
$script:vhEngineStem = ''

# S-GENERIC (G4/rule 6): the env prefixes wiped before the launch and checked by the offline repeat: the block's
# prefix, and on `inferred` also LARP_, UPPER(family stem)_ (S-GENERIC v2, R5) and UPPER(recorded exe stem)_.
# They may only wipe or refuse more.
function Get-VhWipePrefixes {
    param([string]$LaunchPrefix, [string]$Facts, [string]$EngineExe, [string]$EngineStem = '')
    $out = @($LaunchPrefix)
    if ($Facts -ceq 'inferred') {
        $out += 'LARP_'
        if ($EngineStem -cmatch '^[a-z][a-z0-9]{3,15}\z') { $out += ($EngineStem.ToUpperInvariant() + '_') }
        $stem = $EngineExe
        if ($stem.EndsWith('.exe', [StringComparison]::OrdinalIgnoreCase)) { $stem = $stem.Substring(0, $stem.Length - 4) }
        if ($stem.Length -gt 0) { $out += ($stem.ToUpperInvariant() + '_') }
    }
    return , @($out | Where-Object { $_ } | Select-Object -Unique)
}

function Test-VhWipeName {
    param([string]$Name, [string[]]$Prefixes)
    foreach ($wp in @($Prefixes)) { if ($wp -and $Name.StartsWith($wp, [StringComparison]::OrdinalIgnoreCase)) { return $true } }
    return $false
}

# S-GENERIC (G4): a game process image path strictly under <Root>\ (separator included, no wildcard).
function Test-VhUnderRoot {
    param([string]$Path, [string]$Root)
    if ([string]::IsNullOrEmpty($Path) -or [string]::IsNullOrEmpty($Root)) { return $false }
    return $Path.StartsWith($Root.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)
}

function Get-VhLarpAlive {
    $names = @($script:procNames); if ($names.Count -eq 0) { $names = @('larp') }
    $out = New-Object System.Collections.Generic.List[object]
    foreach ($n in $names) {
        foreach ($pr in @(Get-Process -Name $n -ErrorAction SilentlyContinue)) {
            if (($null -eq $pr.Path) -or $pr.Path.StartsWith($script:here + '\', [StringComparison]::OrdinalIgnoreCase)) { $out.Add($pr) }
        }
    }
    return , $out.ToArray()
}

# FIX-5 (FIX5-D4, SECFIX5-4): the shadow roots, GetFullPath(<v>)\ViceHook for TMP then TEMP, distinct
# (OrdinalIgnoreCase). A raw value that is not a drive path, a GetFullPath error or a result with an empty,
# '.' or '..' component is skipped silently. Paths are returned, never printed.
function Get-VhShadowRoots {
    $roots = [System.Collections.Generic.List[string]]::new()
    foreach ($v in @($env:TMP, $env:TEMP)) {
        try {
            if (($null -eq $v) -or ($v -cnotmatch '^[A-Za-z]:\\')) { continue }
            $r = [IO.Path]::GetFullPath($v).TrimEnd('\') + '\ViceHook'
            if ($null -eq (Get-VhPathChain -Path $r)) { continue }
            $dup = $false
            foreach ($x in $roots) { if ([string]::Equals($x, $r, [StringComparison]::OrdinalIgnoreCase)) { $dup = $true } }
            if (-not $dup) { $roots.Add($r) }
        } catch { $r = $null }
    }
    return , $roots.ToArray()
}

# FIX-5: the facts of one shadow folder, read only. Entries are listed only when the folder's chain is plain;
# a pinned-name candidate (plain, not a folder) is hashed through one handle, capped at 1 MiB on the open
# handle (SECFIX5-9). A listing error gives Entries $null; a hash that cannot be taken gives Sha256 $null.
function Get-VhShadowFacts {
    param([string]$Folder)
    $chain = Get-VhPathAttrs -Path $Folder
    $plain = ($null -ne $chain) -and ($chain.Length -gt 0)
    if ($plain) { foreach ($a in $chain) { if (($null -eq $a) -or (([int64]$a -band 0x441400) -ne 0)) { $plain = $false } } }
    if (-not $plain) { return [pscustomobject]@{ ChainAttrs = $chain; Entries = $null } }
    $entries = $null
    try {
        $list = [System.Collections.Generic.List[object]]::new()
        foreach ($fsi in @(([IO.DirectoryInfo]::new($Folder)).EnumerateFileSystemInfos())) {
            $at = $null
            try { $at = [int64]$fsi.Attributes } catch { $at = $null }
            $sha = $null
            if (($null -ne $at) -and (($at -band 0x441410) -eq 0) -and [string]::Equals([string]$fsi.Name, 'lbench-director.asi', [StringComparison]::Ordinal)) {
                $fs = $null
                try {
                    $fs = [IO.File]::OpenRead($Folder + '\' + $fsi.Name)
                    if ($fs.Length -le 1048576) {
                        $buf = New-Object byte[] 1048577
                        $n = 0
                        while ($n -lt 1048577) { $k = $fs.Read($buf, $n, 1048577 - $n); if ($k -le 0) { break }; $n += $k }
                        if ($n -le 1048576) {
                            $sha = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($buf, 0, $n)) -replace '-', '').ToLowerInvariant()
                        }
                    }
                } catch { $sha = $null } finally { if ($null -ne $fs) { $fs.Dispose() } }
            }
            $list.Add([pscustomobject]@{ Name = [string]$fsi.Name; Attrs = $at; Sha256 = $sha })
        }
        $entries = $list.ToArray()
    } catch { $entries = $null }
    return [pscustomobject]@{ ChainAttrs = $chain; Entries = $entries }
}

# FIX-5 (SECFIX5-7): the marker's game_pid, read through one handle (at most 16385 bytes); 0 when the file is
# missing, a folder, over 16384 bytes, holds the key not exactly once, has no valid value, or on any error.
function Read-VhMarkerPid {
    param([string]$Path)
    try {
        if (-not [IO.File]::Exists($Path)) { return [int64]0 }
        $buf = New-Object byte[] 16385
        $n = 0
        $fs = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
        try {
            while ($n -lt 16385) { $k = $fs.Read($buf, $n, 16385 - $n); if ($k -le 0) { break }; $n += $k }
        } finally { $fs.Dispose() }
        if ($n -gt 16384) { return [int64]0 }
        $text = [Text.Encoding]::UTF8.GetString($buf, 0, $n)
        $i = $text.IndexOf('"game_pid"', [StringComparison]::Ordinal)
        if (($i -lt 0) -or ($text.IndexOf('"game_pid"', $i + 1, [StringComparison]::Ordinal) -ge 0)) { return [int64]0 }
        $m = [regex]::Match($text, '"game_pid"\s*:\s*([1-9][0-9]{0,9})\b')
        if (-not $m.Success) { return [int64]0 }
        $v = [int64]$m.Groups[1].Value
        if ($v -gt 4294967295) { return [int64]0 }
        return $v
    } catch { return [int64]0 }
}

# V1-5b.VS (SECVS-10): sha256 of a file through one read-only handle (at most 512 MiB), $null on any error.
function Get-VhFileSha256Capped {
    param([string]$Path)
    if ([string]::IsNullOrEmpty($Path)) { return $null }
    $fs = $null
    try {
        $fs = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        if ($fs.Length -gt 536870912) { return $null }
        return ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($fs)) -replace '-', '').ToLowerInvariant()
    } catch { return $null } finally { if ($null -ne $fs) { $fs.Dispose() } }
}

# V1-5b.VS (SECVS-10): every running larp process as { Path; Sha256 } (either $null when unreadable).
function Get-VhLarpProcFacts {
    $list = [System.Collections.Generic.List[object]]::new()
    $names = @($script:procNames); if ($names.Count -eq 0) { $names = @('larp') }
    foreach ($n in $names) {
        foreach ($pr in @(Get-Process -Name $n -ErrorAction SilentlyContinue)) {
            $path = $null
            try { $path = [string]$pr.Path } catch { $path = $null }
            if ([string]::IsNullOrEmpty($path)) { $path = $null }
            $list.Add([pscustomobject]@{ Path = $path; Sha256 = (Get-VhFileSha256Capped -Path $path) })
        }
    }
    return , $list.ToArray()
}

# T3: the pin list (crates\mbench-runtime\profiles\runtime-exe-pins.json, 64 KiB cap); an unreadable or
# damaged file pins nothing (fail closed).
# S-RUN rule 7 gatherer: one open, one read of at most 64 KiB + 1 bytes, then ConvertFrom-RuntimePinsBytes.
# A file or folder that is not there = MISSING; any other read failure = DAMAGED.
function Get-RuntimeExePins {
    param([string]$Path = '')
    if (-not $Path) { $Path = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\crates\mbench-runtime\profiles\runtime-exe-pins.json')) }
    $bytes = $null
    try {
        $fs = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        try {
            $buf = New-Object byte[] 65537
            $got = 0
            while ($got -lt $buf.Length) {
                $n = $fs.Read($buf, $got, $buf.Length - $got)
                if ($n -le 0) { break }
                $got += $n
            }
        } finally { $fs.Dispose() }
        $bytes = New-Object byte[] $got
        [Array]::Copy($buf, $bytes, $got)
    } catch {
        $ex = $_.Exception
        while (($null -ne $ex) -and ($ex -is [System.Management.Automation.MethodInvocationException]) -and ($null -ne $ex.InnerException)) { $ex = $ex.InnerException }
        if (($ex -is [System.IO.FileNotFoundException]) -or ($ex -is [System.IO.DirectoryNotFoundException])) { return (ConvertFrom-RuntimePinsBytes -Bytes $null) }
        return [pscustomobject]@{ State = 'DAMAGED'; Pins = @() }
    }
    return (ConvertFrom-RuntimePinsBytes -Bytes $bytes)
}

# S-RUN rule 5 gatherers (read only). The attributes of one path: $null when it is not there, -1 when unreadable.
function Get-RunnerCacheAttr {
    param([string]$Path)
    try { return [int64][IO.File]::GetAttributes($Path) } catch {
        $ex = $_.Exception
        while (($null -ne $ex) -and ($ex -is [System.Management.Automation.MethodInvocationException]) -and ($null -ne $ex.InnerException)) { $ex = $ex.InnerException }
        if (($ex -is [System.IO.FileNotFoundException]) -or ($ex -is [System.IO.DirectoryNotFoundException])) { return $null }
        return -1
    }
}

# The summary facts of a runner cache: whether the folder existed, how many larp-image-<16 hex>.dll files
# cache\images holds (-1 = unreadable), and the ACL warning (or $null).
function Get-RunnerCacheFacts {
    param([string]$Cache)
    $f = [ordered]@{ root = $Cache; existed = $false; image_count = 0; warning = $null }
    $f.existed = Test-Path -LiteralPath $Cache -PathType Container
    if (-not $f.existed) { return $f }
    try {
        $img = Join-Path $Cache 'images'
        if (Test-Path -LiteralPath $img -PathType Container) {
            $f.image_count = @([IO.Directory]::GetFiles($img, 'larp-image-*.dll') | Where-Object { [IO.Path]::GetFileName($_) -match '^larp-image-[0-9a-fA-F]{16}\.dll\z' }).Count
        }
    } catch { $f.image_count = -1 }
    try {
        $rules = @()
        foreach ($r in (Get-Acl -LiteralPath $Cache).GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
            $rules += [pscustomobject]@{ Sid = [string]$r.IdentityReference.Value; Type = [string]$r.AccessControlType; Mask = [int64][int]$r.FileSystemRights }
        }
        $f.warning = Get-RunnerCacheAclWarning -Rules $rules
    } catch { $f.warning = 'the runner cache folder permissions could not be read' }
    return $f
}

# S-RUN rule 8 gatherer: the foreground window's process id, that process's parent id and full image path, through
# the probe type defined once before launch. Reads only; sends no input and never changes the foreground.
function Get-GoFocusFacts {
    $fg = [int64][MbenchSrun.FocusProbe]::ForegroundPid()
    $parent = [int64]-1
    $img = $null
    if ($fg -gt 0) {
        $parent = [int64][MbenchSrun.FocusProbe]::ParentPid([int]$fg)
        $img = [MbenchSrun.FocusProbe]::ImagePath([int]$fg)
    }
    return @{ FgPid = $fg; FgParentPid = $parent; FgImage = $img }
}

# T3: the entry names of a runtime's mods folder ('<name>' for a folder or reparse point); $null when it is
# not a plain folder at all (counts as foreign).
function Get-RuntimeModsNames {
    param([string]$Mods)
    if (-not (Test-Path -LiteralPath $Mods)) { return @() }
    $mi = Get-Item -LiteralPath $Mods -Force
    if ((-not $mi.PSIsContainer) -or (([int64]$mi.Attributes -band 0x441400) -ne 0)) { return @('<mods>') }
    return @(Get-ChildItem -LiteralPath $Mods -Force | ForEach-Object { if ($_.PSIsContainer -or (([int64]$_.Attributes -band 0x441400) -ne 0)) { '<' + $_.Name + '>' } else { [string]$_.Name } })
}

# T3: name -> sha256 of the files in a runtime's mods folder (a folder or a file that cannot be hashed gives $null).
function Get-RuntimeModsHashes {
    param([string]$Mods)
    $h = @{}
    foreach ($n in @(Get-RuntimeModsNames -Mods $Mods)) {
        if ($n.StartsWith('<')) { $h[$n] = $null } else { $h[$n] = Get-VhFileSha256Capped -Path (Join-Path $Mods $n) }
    }
    return $h
}

# V1-5b.VS (SECVS-10): the game exe hashes a fixture must not have: the test-copy pins' larp_exe and title_exe
# (crates\mbench-runtime\profiles\larp-testcopy-pins.json, 1 MiB cap) and the test copy's own larp.exe.
function Get-VhGameExeShas {
    param([string]$TestExe)
    $shas = [System.Collections.Generic.List[string]]::new()
    try {
        $pf = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\crates\mbench-runtime\profiles\larp-testcopy-pins.json'))
        if (([IO.FileInfo]::new($pf)).Length -le 1048576) {
            $pj = [IO.File]::ReadAllText($pf) | ConvertFrom-Json
            foreach ($k in @('larp_exe', 'title_exe')) {
                $e = $pj.$k
                if (($null -ne $e) -and ($e.sha256 -is [string]) -and ($e.sha256 -cmatch '^[0-9a-f]{64}\z')) { $shas.Add($e.sha256) }
            }
        }
    } catch { $shas.Clear() }
    $own = Get-VhFileSha256Capped -Path $TestExe
    if ($null -ne $own) { $shas.Add($own) }
    return , $shas.ToArray()
}

# V1-5b.VS (SECVS-11): the Director log read-only (ReadWrite|Delete sharing), first 256 KiB, ASCII; $null when
# missing or unreadable. Never writes, truncates or deletes the log.
function Read-DirectorLogHead {
    param([string]$Path)
    try {
        if (-not [IO.File]::Exists($Path)) { return $null }
        $buf = New-Object byte[] 262144
        $n = 0
        $fs = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            while ($n -lt 262144) { $k = $fs.Read($buf, $n, 262144 - $n); if ($k -le 0) { break }; $n += $k }
        } finally { $fs.Dispose() }
        return [Text.Encoding]::ASCII.GetString($buf, 0, $n)
    } catch { return $null }
}

# ---------------------------------------------------------------------------------------------------
# Writers. Every write target is under $here\mods, $out, $inDir, $logs, $env:LARP_CACHE_DIR, or the
# marker runs\vh-armed.json (S6-11). Nothing is written under %LOCALAPPDATA%.
# S-RUN rule 5: on a runner run $env:LARP_CACHE_DIR is <rtDir>\cache; that folder is created only when missing,
# after the main/play refusals and the runner cache decision (plain folders, no overlap).
# ---------------------------------------------------------------------------------------------------

# R1-2 steps 4-7 (and the log copies before them). Shared by `finally` and the startup RECOVER branch.
# Each copy and each removal sits in its own try/catch; a failure is recorded and never stops the rest.
function Invoke-VhRemoval {
    param([string]$Mods, [string]$CopyTo)
    $res = @{ copy_failures = 0; removal_failures = 0 }
    if ($CopyTo) {
        try { New-Item -ItemType Directory -Force -Path $CopyTo | Out-Null } catch { $res.copy_failures++ }
        foreach ($n in @('ViceHook.log', 'ViceConsole.log', 'ViceTrace.log', 'ViceOverlay.png')) {
            try {
                $src = Join-Path $Mods $n
                if (Test-Path -LiteralPath $src -PathType Leaf) { Copy-Item -LiteralPath $src -Destination (Join-Path $CopyTo $n) -ErrorAction Stop }
            } catch { $res.copy_failures++ }
        }
        # V1-4 (SECV14-11): the Director log, read-only copy, size-capped (256 KiB), before its removal.
        try {
            $src = Join-Path $Mods 'lbench-director.log'
            if (Test-Path -LiteralPath $src -PathType Leaf) {
                if ((Get-Item -LiteralPath $src -Force).Length -le 262144) { Copy-Item -LiteralPath $src -Destination (Join-Path $CopyTo 'lbench-director.log') -ErrorAction Stop } else { $res.copy_failures++ }
            }
        } catch { $res.copy_failures++ }
    }
    # V1-4 (SECV14-11, PV14-8): the three Director names.
    foreach ($n in @('lbench-director.asi', 'lbench-director.lbplan', 'lbench-director.log')) {
        try { $f = Join-Path $Mods $n; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    }
    # 4. ViceConsole.run
    try { $f = Join-Path $Mods 'ViceConsole.run'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    # 5. ViceHook.dll
    try { $f = Join-Path $Mods 'ViceHook.dll'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    # 6. ViceHook outputs
    try { $f = Join-Path $Mods 'ViceHook.log'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    try { $f = Join-Path $Mods 'ViceConsole.log'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    try { $f = Join-Path $Mods 'ViceTrace.log'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    try { $f = Join-Path $Mods 'ViceOverlay.png'; if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction Stop } } catch { $res.removal_failures++ }
    # 7. the mods folder, only if empty (never recursive)
    try {
        if (Test-Path -LiteralPath $Mods -PathType Container) {
            if (@(Get-ChildItem -LiteralPath $Mods -Force).Count -eq 0) { Remove-Item -LiteralPath $Mods -Force -ErrorAction Stop }
        }
    } catch { $res.removal_failures++ }
    return $res
}

# FIX-5 (SECFIX5-1/-2): the only delete path of the shadow cleanup. Re-reads the whole chain right before the
# delete and refuses a reparse / offline / recall bit, an unreadable level or a changed kind. A folder delete is
# never recursive (the OS refuses a non-empty folder). $true only when the entry is gone.
function Remove-VhPlainEntry {
    param([string]$Path, [bool]$IsDir)
    $a = Get-VhPathAttrs -Path $Path
    if (($null -eq $a) -or ($a.Length -eq 0)) { return $false }
    foreach ($x in $a) { if (($null -eq $x) -or (([int64]$x -band 0x441400) -ne 0)) { return $false } }
    if (((([int64]$a[$a.Length - 1]) -band 0x10) -ne 0) -ne $IsDir) { return $false }
    try {
        if ($IsDir) { [IO.Directory]::Delete($Path, $false) } else { [IO.File]::Delete($Path) }
    } catch { return $false }
    return ((-not [IO.Directory]::Exists($Path)) -and (-not [IO.File]::Exists($Path)))
}

# FIX-5: ViceHook shadow folders of the launched pid that hold only the pinned Director. Every other entry is
# left untouched and reported by leaf name or (other); no path and no error text leaves this function.
function Invoke-VhShadowCleanup {
    param([string[]]$Roots, [int64]$LaunchedPid, [string]$PinnedSha, [bool]$GameGone)
    $removed = [System.Collections.Generic.List[object]]::new()
    $left = [System.Collections.Generic.List[object]]::new()
    $failures = 0
    $rootRemoved = 0
    foreach ($root in @($Roots)) {
        if ([string]::IsNullOrEmpty($root)) { continue }
        $rc = Get-VhPathAttrs -Path $root
        if (($null -eq $rc[$rc.Length - 1]) -and (-not [IO.Directory]::Exists($root)) -and (-not [IO.File]::Exists($root))) { continue }
        $rd = Get-VhShadowRootDecision -ChainAttrs $rc -EntryCount 0
        if ($rd.StartsWith('LEAVE: ')) { $left.Add([ordered]@{ folder = '(other)'; reason = $rd.Substring(7) }); continue }
        $items = $null
        try { $items = @(([IO.DirectoryInfo]::new($root)).EnumerateFileSystemInfos()) } catch { $items = $null }
        if ($null -eq $items) { $left.Add([ordered]@{ folder = '(other)'; reason = 'unreadable' }); $failures++; continue }
        foreach ($it in $items) {
            $name = [string]$it.Name
            $label = '(other)'
            if ($name -cmatch '^[0-9]{1,10}-[0-9]{1,10}\z') { $label = $name }
            $ia = $null
            try { $ia = [int64]$it.Attributes } catch { $ia = $null }
            if (($null -eq $ia) -or (($ia -band 0x441400) -ne 0)) { $left.Add([ordered]@{ folder = '(other)'; reason = 'not_plain' }); continue }
            if (($ia -band 0x10) -eq 0) { $left.Add([ordered]@{ folder = '(other)'; reason = 'not_folder' }); continue }
            $folder = $root.TrimEnd('\') + '\' + $name
            $facts = $null
            try { $facts = Get-VhShadowFacts -Folder $folder } catch { $facts = $null }
            if ($null -eq $facts) { $left.Add([ordered]@{ folder = $label; reason = 'unreadable' }); $failures++; continue }
            $d = Get-VhShadowFolderDecision -LaunchedPid $LaunchedPid -Name $name -ChainAttrs $facts.ChainAttrs -Entries $facts.Entries -PinnedSha $PinnedSha -GameGone $GameGone
            if (-not [string]::Equals($d, 'REMOVE', [StringComparison]::Ordinal)) { $left.Add([ordered]@{ folder = $label; reason = $d.Substring(7) }); continue }
            $gone = $false
            $sha = $null
            try {
                $filesOk = $true
                foreach ($e in @($facts.Entries)) {
                    $sha = $e.Sha256
                    $ok = $false
                    for ($t = 0; $t -lt 3; $t++) {
                        if ($t -gt 0) { Start-Sleep -Seconds 1 }
                        if (Remove-VhPlainEntry -Path ($folder + '\' + [string]$e.Name) -IsDir $false) { $ok = $true; break }
                    }
                    if (-not $ok) { $filesOk = $false }
                }
                $n = -1
                try { $n = @(([IO.DirectoryInfo]::new($folder)).EnumerateFileSystemInfos()).Count } catch { $n = -1 }
                if ($filesOk -and ($n -eq 0)) { $gone = Remove-VhPlainEntry -Path $folder -IsDir $true }
            } catch { $gone = $false }
            if ($gone) { $removed.Add([ordered]@{ folder = $label; sha256 = $sha }) }
            else { $left.Add([ordered]@{ folder = $label; reason = 'remove_failed' }); $failures++ }
        }
        $n = -1
        try { $n = @(([IO.DirectoryInfo]::new($root)).EnumerateFileSystemInfos()).Count } catch { $n = -1 }
        $rd = Get-VhShadowRootDecision -ChainAttrs (Get-VhPathAttrs -Path $root) -EntryCount $n
        if ([string]::Equals($rd, 'REMOVE', [StringComparison]::Ordinal)) {
            if (Remove-VhPlainEntry -Path $root -IsDir $true) { $rootRemoved++ } else { $failures++ }
        } elseif ($rd.StartsWith('LEAVE: ')) { $failures++ }
    }
    return @{ removed = $removed.ToArray(); left = $left.ToArray(); failures = $failures; root_removed = $rootRemoved }
}

# R1-10 / R1-11: every .run write is a content write from memory (mtime = now), >= 1 s apart.
function Write-VhRun {
    param([byte[]]$Bytes)
    $since = ([DateTime]::UtcNow - $script:vhLastRunWrite).TotalMilliseconds
    if ($since -lt 1100) { Start-Sleep -Milliseconds ([int](1100 - $since)) }
    $script:vhArmedEver = $true
    [IO.File]::WriteAllBytes($script:vhRunPath, $Bytes)
    $script:vhLastRunWrite = [DateTime]::UtcNow
}

# V1-5b.VS (SECVS-3): create the go event Local\lbench-go-<nonce> once. Returns @{ Handle; State }: State
# 'created' (handle held by the caller until after the kill), 'preexisting' (someone else made the name: our
# handle is closed at once and the go is never signalled by us) or 'failed'. The name is never printed.
function New-DirectorGoEvent {
    param([string]$Nonce)
    if ($Nonce -cnotmatch '^[0-9a-f]{32}\z') { return @{ Handle = $null; State = 'failed' } }
    $created = $false
    $h = $null
    try {
        $h = [System.Threading.EventWaitHandle]::new($false, [System.Threading.EventResetMode]::ManualReset, ('Local\lbench-go-' + $Nonce), [ref]$created)
    } catch { return @{ Handle = $null; State = 'failed' } }
    if (-not $created) {
        try { $h.Dispose() } catch { }
        return @{ Handle = $null; State = 'preexisting' }
    }
    return @{ Handle = $h; State = 'created' }
}

# New complete lines of ViceConsole.log since the last call (read-only, shared read).
function Read-VhConsoleTail {
    $path = $script:vhConsoleLog
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return }
    $fs = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
    try {
        if ($fs.Length -lt $script:vhTailPos) { $script:vhTailPos = 0; $script:vhTailRest = '' }
        $want = [Math]::Min([int64]1048576, $fs.Length - $script:vhTailPos)
        $buf = New-Object byte[] $want
        $null = $fs.Seek($script:vhTailPos, 'Begin')
        $n = 0
        while ($n -lt $want) { $k = $fs.Read($buf, $n, $want - $n); if ($k -le 0) { break }; $n += $k }
        $script:vhTailPos += $n
    } finally { $fs.Dispose() }
    $text = $script:vhTailRest + [Text.Encoding]::UTF8.GetString($buf, 0, $n)
    $parts = $text.Split("`n")
    $script:vhTailRest = $parts[$parts.Length - 1]
    if ($parts.Length -le 1) { return }
    return $parts[0..($parts.Length - 2)]
}

# Follow one armed segment (the one that starts with `ViceConsole.run changed: <Lines> lines`).
# R1-11 live index check: the segment's first `$<k> =` must equal ExpectFirst (0 = not checked).
function Wait-VhSegment {
    param([int]$Lines, [int64]$ExpectFirst, [int64]$ExpectLast, [int]$WindowMs, [int]$SeenWithinMs, [bool]$StopAtLast)
    $seg = @{ seen = $false; first_ok = $null; results = 0; errors = 0; faults = 0; shift = $false; exited = $false; done = $false; last = $null }
    $deadline = [DateTime]::UtcNow.AddMilliseconds($WindowMs)
    $seenBy = [DateTime]::UtcNow.AddMilliseconds($SeenWithinMs)
    while ($true) {
        foreach ($line in (Read-VhConsoleTail)) {
            $e = Get-VhConsoleEvent -Line $line
            if ($e.Kind -ceq 'result' -and $e.K -gt $script:vhMaxK) { $script:vhMaxK = $e.K }
            if (-not $seg.seen) {
                if ($e.Kind -ceq 'changed' -and $e.N -eq $Lines) { $seg.seen = $true }
                continue
            }
            if ($e.Kind -ceq 'result') {
                $seg.results++
                if ($null -eq $seg.first_ok) {
                    $seg.first_ok = ($ExpectFirst -le 0) -or ($e.K -eq $ExpectFirst)
                    if (-not $seg.first_ok) { $seg.shift = $true }
                }
                $seg.last = $e.K
            } elseif ($e.Kind -ceq 'fault') { $seg.errors++; $seg.faults++ }
            elseif ($e.Kind -ceq 'error') { $seg.errors++ }
        }
        if ($seg.shift -or ($seg.errors -gt 0)) { return $seg }
        if ($StopAtLast -and $seg.seen -and ($null -ne $seg.last) -and ($seg.last -eq $ExpectLast)) { $seg.done = $true; return $seg }
        if ($script:vhProc.HasExited) { $seg.exited = $true; return $seg }
        $now = [DateTime]::UtcNow
        if ((-not $seg.seen) -and ($now -gt $seenBy)) { return $seg }
        if ($now -gt $deadline) { return $seg }
        Start-Sleep -Milliseconds 500
    }
}

function Add-VhSegment {
    param([string]$Id, [string]$Kind, $Seg)
    $script:vhSegments += [ordered]@{
        id = $Id; kind = $Kind; seen = $Seg.seen; first_index_ok = $Seg.first_ok; results = $Seg.results
        errors = $Seg.errors; faults = $Seg.faults; index_shift = $Seg.shift; confirmed = $Seg.done
    }
}

# Arm each checked script in turn (R1-10, R1-11, PLAN-S6 6.2). Returns $null, or a stop reason.
function Invoke-VhArm {
    foreach ($s in $script:vhScripts) {
        # Drain what is already in the log, so the next `changed:` line is this script's.
        foreach ($line in (Read-VhConsoleTail)) {
            $e = Get-VhConsoleEvent -Line $line
            if ($e.Kind -ceq 'result' -and $e.K -gt $script:vhMaxK) { $script:vhMaxK = $e.K }
        }
        Write-VhRun -Bytes $s.Bytes
        Write-Host "armed $($s.Id) sha256 $($s.Sha256)"
        $seg = Wait-VhSegment -Lines $s.Lines -ExpectFirst $s.ResultsFrom -ExpectLast ($s.ResultsFrom + $s.Results - 1) -WindowMs ([int]($s.TotalWaitMs + 10000)) -SeenWithinMs 10000 -StopAtLast $false
        Add-VhSegment -Id $s.Id -Kind 'test' -Seg $seg
        if ($seg.exited) { return 'exited while armed' }
        if (-not $seg.seen) { Write-VhRun -Bytes ([byte[]]@()); $script:vhCodes += 'vh_script_not_seen'; return 'vh script not seen' }
        if ($seg.shift) { Write-VhRun -Bytes ([byte[]]@()); $script:vhCodes += 'vh_index_shift'; return 'vh index shift' }
        $fault = $seg.errors -gt 0
        $complete = (-not $fault) -and ($seg.results -eq $s.Results)
        if ((-not $fault) -and (-not $complete)) { $script:vhCodes += 'vh_script_incomplete' }
        # Restore, then confirm its line count and its sentinel result (R1-11), then the empty file.
        $expectSentinel = $script:vhMaxK + $s.Restore.Results
        $expectFirst = 0
        if ($complete) { $expectFirst = $s.Restore.ResultsFrom }
        Write-VhRun -Bytes $s.Restore.Bytes
        Write-Host "armed $($s.Restore.Id) sha256 $($s.Restore.Sha256)"
        $rseg = Wait-VhSegment -Lines $s.Restore.Lines -ExpectFirst $expectFirst -ExpectLast $expectSentinel -WindowMs 30000 -SeenWithinMs 30000 -StopAtLast $true
        Add-VhSegment -Id $s.Restore.Id -Kind 'restore' -Seg $rseg
        Write-VhRun -Bytes ([byte[]]@())
        if (-not $rseg.done) { $script:vhCodes += 'vh_restore_unconfirmed' }
        if ($fault) { $script:vhCodes += 'vh_fault'; return 'vh fault' }
        if ($rseg.exited) { return 'exited while armed' }
        if ($rseg.shift) { $script:vhCodes += 'vh_index_shift'; return 'vh index shift' }
        if ($rseg.errors -gt 0) { $script:vhCodes += 'vh_fault'; return 'vh fault' }
    }
    return $null
}

# ---------------------------------------------------------------------------------------------------
# 1. Elevation (R1-4): the first check, every mode.
# ---------------------------------------------------------------------------------------------------
if ((Get-VhElevationDecision -IsAdmin (Get-VhIsAdmin)) -cne 'PROCEED') { throw 'refused: elevated token; run run-test.ps1 unelevated' }

# Argument checks: pure, before any process start or write (R1-9 first).
if ($LocalAppDataOverride -and -not $PlanOnly) { throw 'refused: -LocalAppDataOverride is accepted only with -PlanOnly' }
if ($LocalAppDataOverride -and (($LocalAppDataOverride -cnotmatch '^[A-Za-z]:\\') -or $LocalAppDataOverride.Contains('"') -or $LocalAppDataOverride.EndsWith('\'))) { throw 'refused: -LocalAppDataOverride must be an absolute drive path' }
$consoleWord = Get-ConsoleDecision -Console $ConsoleProfile -SeriesXSwitch $SeriesX.IsPresent
if ($null -eq $consoleWord) { throw 'refused: CONSOLE_UNKNOWN: -ConsoleProfile is series-x or series-s' }
$scriptArgs = @($ConsoleScript | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
if ($scriptArgs.Count -and -not $ViceHook) { throw 'refused: -ConsoleScript needs -ViceHook' }
# V1-2a (scope 6): the overhead arguments, once, before the Director arguments and any mbench call or write.
$ovArgs = Get-OverheadArgsDecision -OverheadHooked $OverheadHooked.IsPresent -Sweep ([bool]$SweepId) -ViceHook ([bool]$ViceHook) -Director ([bool]$Director) -Plan ([bool]$Plan) -PlanNonce $PlanNonce -PlanSha256 $PlanSha256 -OmitEnvNonce $OmitEnvNonce.IsPresent -ConsoleScripts $scriptArgs.Count -ExtraEnvPairs (@($ExtraEnv | ForEach-Object { $_ -split ',' } | Where-Object { $_ })).Count -FrameCap $FrameCap -OverheadHostIdle $OverheadHostIdle.IsPresent
if ($ovArgs -cne 'PROCEED') { throw ('refused: ' + $ovArgs.Substring(8)) }
# V1-4 (SECV14-3): the Director arguments, before any file copy (DIRECTOR_WITH_CONSOLE first).
$dirArgs = Get-DirectorArgsDecision -Director ([bool]$Director) -Plan ([bool]$Plan) -PlanNonce $PlanNonce -PlanSha256 $PlanSha256 -OmitEnvNonce $OmitEnvNonce.IsPresent -ViceHook ([bool]$ViceHook) -ConsoleScripts $scriptArgs.Count -Sweep ([bool]$SweepId -and -not $OverheadHooked)
if ($dirArgs -ceq 'DIRECTOR_WITH_CONSOLE') { throw 'refused: DIRECTOR_WITH_CONSOLE: -Director never takes -ConsoleScript; nothing copied' }
if ($dirArgs -cne 'PROCEED') { throw ('refused: ' + $dirArgs.Substring(8)) }
if ($FirstStart) {
    $fsArgs = Get-FirstStartArgsDecision -ViceHook ([bool]$ViceHook) -Director ([bool]$Director) -Plan ([bool]$Plan) -PlanNonce ([bool]$PlanNonce) -PlanSha256 ([bool]$PlanSha256) -OmitEnvNonce $OmitEnvNonce.IsPresent -Sweep ([bool]$SweepId) -Runtime ([bool]$Runtime) -AllowUnpinned $AllowUnpinned.IsPresent -DirectorPin ([bool]$DirectorPin) -ConsoleScripts $scriptArgs.Count -ExtraEnvPairs (@($ExtraEnv | ForEach-Object { $_ -split ',' } | Where-Object { $_ })).Count -Preset ([bool]$Preset) -RecoverOnly $RecoverOnly.IsPresent
    if ($fsArgs -cne 'PROCEED') { throw ('refused: ' + $fsArgs.Substring(8)) }
}
if ($FirstStartAgain -and -not $FirstStart) { throw 'refused: FIRST_START_ARGS: -FirstStartAgain needs -FirstStart' }
if (-not $Name) { if ($PlanOnly) { $Name = 'plan' } elseif ($RecoverOnly) { $Name = 'recover' } else { throw 'refused: -Name is required' } }
if (($Name -cnotmatch '^[A-Za-z0-9._-]{1,64}$') -or ($Name -ceq '.') -or ($Name -ceq '..')) { throw 'refused: -Name must be 1-64 of A-Z a-z 0-9 . _ -' }
if ($SettleSeconds -lt 0 -or $SettleSeconds -gt 3600) { throw 'refused: -SettleSeconds must be 0..3600' }
$extraPairs = @($ExtraEnv | ForEach-Object { $_ -split ',' } | Where-Object { $_ })   # -File passes "A=1,B=2" as one string
foreach ($kv in $extraPairs) {
    $d = Get-VhExtraEnvDecision -Pair $kv
    if ($d -cne 'PROCEED') { throw ('refused: ' + $d.Substring(8)) }
}
# V1-P (SECV1P-4): the armed-path -ExtraEnv refusal (non-sweep armed paths: -ViceHook).
if ($ViceHook) {
    foreach ($kv in $extraPairs) {
        $d = Get-VhArmedExtraEnvDecision -Pair $kv
        if ($d -cne 'PROCEED') { throw ('refused: ' + $d.Substring(8)) }
    }
}
# V1-1 (SECV11-4): the sweep path. -SweepId is typed; its base-env refusal comes right after parameter
# validation. The sweep arm gate (V1-1G) runs once $mbench and $titleFull are known, below.
$sweepArmGate = 'PROCEED'
if ($SweepId) {
    $d = Get-SweepIdDecision -SweepId $SweepId
    if ($d -cne 'PROCEED') { throw ('refused: ' + $d.Substring(8)) }
    if ($ViceHook -and -not ($OverheadHooked -or $OverheadHostIdle)) { throw 'refused: -SweepId does not take -ViceHook' }
    $baseNames = @((Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $false).Keys)
    foreach ($kv in $extraPairs) {
        $d = Get-SweepExtraEnvDecision -Pair $kv -BaseNames $baseNames
        if ($d -cne 'PROCEED') { throw ('refused: ' + $d.Substring(8)) }
    }
}

# P0: profile-driven launch block (validated JSON passed by mbench; default larpcity direct block).
$launchProfile = $null
if ($LaunchProfileJson) {
    $launchProfile = Get-LaunchProfileFromJson -Json $LaunchProfileJson
    if ($null -eq $launchProfile) { throw 'refused: LAUNCH_PROFILE_INVALID: the launch profile is not valid' }
}
if ($null -eq $launchProfile) { $launchProfile = Get-LaunchDefaultProfile }
$launchExeNames = @($launchProfile.exe_names | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension([string]$_) } | Select-Object -Unique)
if ($launchExeNames.Count -eq 0) { $launchExeNames = @('larp') }
$script:procNames = $launchExeNames
# S-GENERIC (G4): a generic block's game is {recorded exe, larp.exe}; preflight checks that the block is the copy's own.
if ([string]$launchProfile.runtime_profile -ceq 'generic-larp') { $script:procNames = @(@($launchExeNames) + @('larp') | Select-Object -Unique) }
# S-GENERIC (G4): a generic launch block only runs on the gated Director path (its launch-facts checks run there),
# or as the first start of an accepted copy (-FirstStart: no plugin, no sweep; gated preflight below).
$gpDec = Get-GenericBlockPathDecision -Generic ([string]$launchProfile.runtime_profile -ceq 'generic-larp') -ViceHook ([bool]$ViceHook) -Director ([bool]$Director) -Sweep ([bool]$SweepId) -FirstStart $FirstStart.IsPresent
if ($gpDec -cne 'PROCEED') { throw ('refused: ' + $gpDec.Substring(8)) }
$script:procName = [string]$launchExeNames[0]
$launchExeRel = ([string]$launchProfile.exe) -replace '/', '\'
$launchModsRel = ([string]$launchProfile.mods_dirs[0]) -replace '/', '\'
$launchLogRel = ([string]$launchProfile.log.path) -replace '/', '\'
$launchSettingsRel = ([string]$launchProfile.settings_ini) -replace '/', '\'
$launchPrefix = [string]$launchProfile.env_prefix

# Install wizard W0: the benchmark copy and runs folder come from %LOCALAPPDATA%\mbench\config.toml (old: lbench)
# (the developer layout when there is no file); a wrong file or a copy that is the play install is refused.
$cfgText = $null
if ($env:LOCALAPPDATA -and ($env:LOCALAPPDATA -cmatch '^[A-Za-z]:\\')) {
    $cfgFile = Join-Path $env:LOCALAPPDATA ((Get-StoreDirName -LocalAppData $env:LOCALAPPDATA) + '\config.toml')
    if (Test-Path -LiteralPath $cfgFile -PathType Leaf) { $cfgText = [IO.File]::ReadAllText($cfgFile) }
}
# Developer-only setting (never set on a user's PC): the developer's own play install ("main
# install"), refused in addition to the configured play install ($playInstall). Empty = none; the
# rule that protects the install the user configured is the play-install check in every caller.
$devMainRoot = [string]$env:MBENCH_DEV_MAIN_ROOT
$rtRequested = [bool]$Runtime
$benchUsable = $false
$benchGatePassed = $false; $presetValues = $null   # S-OPTI (O3)
if ($rtRequested -and ($null -eq $cfgText)) {
    # P1-3 (b2/c2): a runner-only clean profile has no config.toml and no benchmark copy:
    # the runs folder is the per-user default; the runner exe/data/mods are checked below.
    $runsDefault = Join-Path $env:LOCALAPPDATA ((Get-StoreDirName -LocalAppData $env:LOCALAPPDATA) + '\runs')
    $benchDec = [pscustomobject]@{ Verdict = 'PROCEED'; Bench = $runsDefault; Runs = $runsDefault; Dev = $false; Play = $null }
} else {
    $benchDec = Get-BenchRootsDecision -ConfigText $cfgText -LocalAppData $env:LOCALAPPDATA -StoreName (Get-StoreDirName -LocalAppData $env:LOCALAPPDATA)
    if ($benchDec.Verdict -cne 'PROCEED') { throw ('refused: ' + $benchDec.Verdict.Substring(8)) }
    $benchMarkerText = $null
    if (-not $benchDec.Dev) { foreach ($bmn in @('mbench-benchcopy.json', 'lbench-benchcopy.json')) { $bmf = Join-Path $benchDec.Bench $bmn; if (($null -eq $benchMarkerText) -and (Test-Path -LiteralPath $bmf -PathType Leaf)) { $benchMarkerText = [IO.File]::ReadAllText($bmf) } } }
    $benchMarkerDec = Get-BenchMarkerDecision -IsDev $benchDec.Dev -MarkerText $benchMarkerText
    if ($rtRequested) {
        # A selected runner does not need the benchmark copy: an absent/unmarked or incomplete copy is skipped, not fatal.
        $benchPkg = (Test-Path -LiteralPath (Join-Path $benchDec.Bench 'bin\larp.exe') -PathType Leaf) -and (((Test-Path -LiteralPath (Join-Path $benchDec.Bench 'BUILD.txt') -PathType Leaf)) -or (Test-Path -LiteralPath (Join-Path $benchDec.Bench 'game-dir.txt') -PathType Leaf))
        $benchUsable = ($benchMarkerDec -ceq 'PROCEED') -and $benchPkg
    } else {
        if ($benchMarkerDec -cne 'PROCEED') { throw ('refused: ' + $benchMarkerDec.Substring(8)) }
        $benchUsable = $true
    }
}
$here = $benchDec.Bench
$runsRoot = $benchDec.Runs
$bin = Split-Path -Parent (Join-Path $here $launchExeRel)
$exe = Join-Path $here $launchExeRel
$mods = Join-Path $here $launchModsRel
if (-not $benchUsable) { $here = ''; $bin = ''; $exe = ''; $mods = '' }
# First start: the two files the game makes on its first start; a copy that holds both is refused.
$fsSaves = $(if ($here) { Join-Path $here 'data\7952987A\saves' } else { '' })
$fsSettings = $(if ($here) { Join-Path $here $launchSettingsRel } else { '' })
if ($FirstStart -and ((-not $here) -or ((-not $FirstStartAgain) -and (Test-Path -LiteralPath $fsSaves -PathType Container) -and (Test-Path -LiteralPath $fsSettings -PathType Leaf)))) { throw 'refused: FIRST_START_DONE: the benchmark copy already holds its saves and settings (or is not usable); nothing started' }
# a2: the configured play install (explicit -PlayInstall from mbench or the setup file): never a run target.
$playInstall = ''
if ($PlayInstall) {
    $pv = Get-BenchConfigPath -Value $PlayInstall
    if ($null -eq $pv) { throw 'refused: PLAY_INSTALL_INVALID: -PlayInstall must be an absolute plain path' }
    $playInstall = $pv
} elseif (($benchDec.PSObject.Properties.Name -contains 'Play') -and $benchDec.Play) { $playInstall = [string]$benchDec.Play }
# T3: -Runtime: another runtime than the test copy's own bin\larp.exe (default: nothing below runs).
$rtMode = $false; $rtNoBench = $false; $rtSha = $null; $rtPin = $null; $rtDataRoot = $null; $rtName = $null; $rtDir = $null; $rtCache = ''; $rtCacheFacts = $null
if ($Runtime) {
    if ($Runtime -cnotmatch '^[A-Za-z]:\\') { throw 'refused: -Runtime must be an absolute path' }
    $rtFull = [IO.Path]::GetFullPath($Runtime)
    if (-not [string]::Equals($rtFull, $exe, [StringComparison]::OrdinalIgnoreCase)) {
        if ($SweepId) { throw 'refused: -Runtime is for the Director path; not with -SweepId' }
        foreach ($a in (Get-VhPathAttrs -Path $rtFull)) { if (($null -eq $a) -or (([int64]$a -band 0x441400) -ne 0)) { throw 'refused: -Runtime path has a reparse point or a missing component' } }
        $rtSha = Get-VhFileSha256Capped -Path $rtFull
        $rtPinsRead = Get-RuntimeExePins
        $rtDec = Get-RuntimeExeDecision -Path $rtFull -Sha256 $rtSha -Pins @($rtPinsRead.Pins) -PinsState ([string]$rtPinsRead.State) -AllowUnpinned $AllowUnpinned.IsPresent -MainRoot $devMainRoot -PlayInstall $playInstall
        if ($rtDec.StartsWith('REFUSE')) { throw ('refused: ' + $rtDec.Substring(8)) }
        $rtPin = $rtDec.Substring(9)
        if ($Director -and ($DirectorPin -cnotmatch '^[0-9a-f]{64}$')) { throw 'refused: -Runtime with -Director needs -DirectorPin (64 lower-case hex)' }
        $rtDir = Split-Path -Parent $rtFull
        if ($playInstall -and (Test-PathOverlap -A $rtDir -B $playInstall)) { throw 'refused: RUNTIME_IS_PLAY_INSTALL: the runtime is inside your game install' }
        if (Test-PathOverlap -A $rtDir -B $devMainRoot) { throw 'refused: RUNTIME_IS_MAIN: the main install is never used' }
        if (-not (Test-Path -LiteralPath (Join-Path $rtDir 'data') -PathType Container)) { throw 'refused: the runtime has no data folder beside its exe (only that layout runs yet; start it once by hand)' }
        $rtMode = $true
        $rtDataRoot = $rtDir
        $rtName = [IO.Path]::GetFileNameWithoutExtension($rtFull)
        $exe = $rtFull
        $mods = Join-Path $rtDir $launchModsRel
        # S-RUN rule 5: the runner's planned cache, from $rtDir (the Director reads <root>\cache\images there).
        $rtCache = $rtDir.TrimEnd('\') + '\cache'
        if (-not $benchUsable) {
            # Runner-only: no test copy; the runtime's folder stands in for cache/log paths and the test-copy gates are skipped.
            $rtNoBench = $true
            $here = $rtDir
            $bin = Split-Path -Parent (Join-Path $here $launchExeRel)
        }
        Write-Host "runtime: $rtFull ($rtPin; sha256 $rtSha); mods $mods"
    }
} elseif ($AllowUnpinned -or $DirectorPin) { throw 'refused: -AllowUnpinned and -DirectorPin need -Runtime' }
$marker = Join-Path $runsRoot 'vh-armed.json'
# FIX-5 (FIX5-D1): the pinned Director sha256 (= pin.rs DIRECTOR_ASI_SHA256, checked by the probes). It only
# authorizes the ViceHook shadow-copy delete; it is never an input to install, launch or trust decisions.
$vhDirectorPin = '2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69'
$realLocalAppData = $env:LOCALAPPDATA
if (($null -eq $realLocalAppData) -or ($realLocalAppData -cnotmatch '^[A-Za-z]:\\')) { throw 'refused: LOCALAPPDATA is not an absolute drive path' }
$storeName = Get-StoreDirName -LocalAppData $realLocalAppData
$vhRoot = Join-Path $realLocalAppData ($storeName + '\vicehook')
$vhBaseline = Join-Path $vhRoot 'bin-baseline.json'
$vhScriptsDir = Join-Path $vhRoot 'scripts'
$mbenchManifest = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\Cargo.toml'))
$mbenchManifestText = $null
if (Test-Path -LiteralPath $mbenchManifest -PathType Leaf) {
    $mbenchManifestItem = Get-Item -LiteralPath $mbenchManifest -Force
    if ((-not ($mbenchManifestItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) -and ($mbenchManifestItem.Length -le 262144)) { $mbenchManifestText = [IO.File]::ReadAllText($mbenchManifest) }
}
$mbenchRel = if ((Get-MbenchExeDecision -CargoTomlText $mbenchManifestText) -ceq 'CHECKOUT') { '..\target\release\mbench.exe' } else { '..\mbench.exe' }
$mbench = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot $mbenchRel))
if (-not (Test-Path -LiteralPath $mbench -PathType Leaf)) { throw "refused: no mbench at $mbench (extract the whole Medusa Bench zip again; in a source checkout: cargo build --release first)" }
$useRunnerGameDir = $rtNoBench -or ((([string]$launchProfile.game_dir_source) -ceq 'runner_launcher_config') -and (-not (Test-Path -LiteralPath (Join-Path $here 'game-dir.txt') -PathType Leaf)))
if ($useRunnerGameDir) {
    # P1-3: the runner supplies the game folder: launcher-config.json paths.gameDir beside the exe
    # (portable) or under %APPDATA%\app.skuza.vodka, else game-dir.txt beside the exe or its parent.
    $gameDir = ''
    $cfgCandidates = @((Join-Path $rtDir 'launcher-config.json'))
    if ($env:APPDATA) { $cfgCandidates += (Join-Path $env:APPDATA 'app.skuza.vodka\launcher-config.json') }
    foreach ($cf in $cfgCandidates) {
        if (($gameDir -ceq '') -and (Test-Path -LiteralPath $cf -PathType Leaf)) {
            try {
                $gj = [IO.File]::ReadAllText($cf) | ConvertFrom-Json
                $gv = [string]$gj.paths.gameDir
                if ($gv) { $gp = Get-BenchConfigPath -Value $gv; if ($gp) { $gameDir = $gp } }
            } catch { }
        }
    }
    if ($gameDir -ceq '') {
        $gdDirs = @($rtDir)
        $rtParent = Split-Path -Parent $rtDir
        if ($rtParent) { $gdDirs += $rtParent }
        foreach ($gdDir in $gdDirs) {
            $gdf = Join-Path $gdDir 'game-dir.txt'
            if (($gameDir -ceq '') -and (Test-Path -LiteralPath $gdf -PathType Leaf)) {
                try {
                    $line = ((Get-Content -LiteralPath $gdf -TotalCount 1) -replace "^﻿", '').Trim()
                    $gp = Get-BenchConfigPath -Value $line
                    if ($gp) { $gameDir = $gp }
                } catch { }
            }
        }
    }
    if ($gameDir -ceq '') { throw 'refused: RUN_EXE_UNUSABLE: the runner does not say where the game is; start it once by hand or set the game folder in the runner' }
    $title = Join-Path $gameDir 'game_scarlett_master.exe'
    if (-not (Test-Path -LiteralPath $title)) { throw 'refused: RUN_EXE_UNUSABLE: no game executable in the game folder the runner names' }
} else {
    $gameDir = (Get-Content (Join-Path $here 'game-dir.txt') -TotalCount 1).Trim()
    $title = Join-Path $gameDir 'game_scarlett_master.exe'
    if (-not (Test-Path -LiteralPath $title)) { throw "no game at $title" }
}
$titleFull = [IO.Path]::GetFullPath($title)
$vhStateExitCodes = @()
# small item 5: the game was still running at the end and this script closed it (taskkill /F gives exit code 1).
$endedByTool = $false
$date = Get-Date -Format 'yyyy-MM-dd'
$out = Join-Path (Join-Path $runsRoot $date) $Name
$inDir = Join-Path $runsRoot 'input'
$script = Join-Path $inDir 'menu.txt'

# V1-1G (SECV1G-4): the sweep arm gate on every -SweepId run (-PlanOnly included): the V1-P gate for
# arm 'sweep', before the startup check and any env, menu.txt, marker or output-folder write, and
# before any spawn other than the read-only `mbench vh state` child. The private JSON stays in memory.
if ($SweepId) {
    $sweepArmGate = Get-SweepArmGateDecision -State (Get-VhTrustState -Arm 'sweep') -TitleFull $titleFull
    if (($sweepArmGate -cne 'PROCEED') -and (-not $PlanOnly)) { throw ('refused: ' + $sweepArmGate + '; nothing written, nothing started') }
}

# V1-1 (SECV11-4, SECV11-9): the sweep-marker startup check (every launch, -PlanOnly included) and,
# with -SweepId, the output-folder clash. Reads only; -PlanOnly reports and exits like PLAN_REPORT_EXIT.
$sweepMarker = Join-Path $runsRoot 'sweep-armed.json'
$smPresent = Test-Path -LiteralPath $sweepMarker
$smRunId = ''
if ($smPresent) { $smRunId = Read-SweepMarkerRunId -Path $sweepMarker }
$sweepArmed = Get-SweepArmedDecision -MarkerPresent $smPresent -MarkerRunId $smRunId -SweepId $SweepId
$sweepOutput = 'PROCEED'
if ($SweepId) { $sweepOutput = Get-SweepOutputDecision -OutExists (Test-Path -LiteralPath $out) }
if ($PlanOnly -and (($sweepArmGate -cne 'PROCEED') -or ($sweepArmed -cne 'PROCEED') -or ($sweepOutput -cne 'PROCEED'))) {
    Write-Host "sweep check: arm gate $sweepArmGate; sweep marker $sweepArmed; output folder $sweepOutput"
    Write-Host 'plan only: refused before any write; nothing written, no process started'
    exit 3
}
if ($sweepArmed -ceq 'SWEEP_NOT_ARMED') { throw 'refused: SWEEP_NOT_ARMED: -SweepId needs runs\sweep-armed.json for this run id (mbench sweep run arms it); nothing written' }
if ($sweepArmed -cne 'PROCEED') { throw 'refused: SWEEP_ARMED_OTHER: runs\sweep-armed.json exists for another sweep run; run mbench sweep recover first' }
if ($sweepOutput -cne 'PROCEED') { throw 'refused: SWEEP_OUTPUT_EXISTS: the output folder already exists' }

# ---------------------------------------------------------------------------------------------------
# 2. Startup recovery check (R1-1, R1-19): first step after the elevation check, -PlanOnly included.
# ---------------------------------------------------------------------------------------------------
$suMarker = Test-Path -LiteralPath $marker
# V1-4 (SECV1-6, SECV14-11): a Director plan, log or .asi in mods is a leftover: recover through the marker,
# else refuse (PLAN_LEFTOVER / LOG_LEFTOVER) and touch nothing.
$suDir = Get-DirectorLeftoverDecision -MarkerPresent $suMarker -PlanPresent (Test-Path -LiteralPath (Join-Path $mods 'lbench-director.lbplan')) -LogPresent (Test-Path -LiteralPath (Join-Path $mods 'lbench-director.log')) -AsiPresent (Test-Path -LiteralPath (Join-Path $mods 'lbench-director.asi'))
if (($suDir -cne 'PROCEED') -and ($suDir -cne 'RECOVER')) {
    if ($PlanOnly) { Write-Host "startup check: $suDir (a Director file in $mods without the marker); nothing touched"; exit 3 }
    throw ('refused: ' + $suDir + ': a Director file is in the mods folder without the marker; nothing was touched')
}
# FIX-5 (c3, FIX5-D5, FIX5-D8): the startup shadow pre-step. With the marker, a marker game_pid whose process is
# gone and no larp at any path, the ViceHook shadow folders of that pid holding only the pinned Director go;
# anything else stays and the startup check below sees it. -PlanOnly reports the pid only and touches nothing.
$suShadow = [ordered]@{ shadow_checked = $false; shadow_removed = @(); shadow_left = @(); shadow_failures = 0; shadow_root_removed = 0 }
$suShadowRan = $false
if ($suMarker) {
    try {
        $suPid = Read-VhMarkerPid -Path $marker
        if ($PlanOnly) {
            if ($suPid -gt 0) { Write-Host "startup shadow cleanup: would check folders of marker pid $suPid" } else { Write-Host 'startup shadow cleanup: no marker pid' }
        } else {
            $suShadowRan = $true
            $suAnyLarp = $true
            try { $suAnyLarp = $false; foreach ($gn in @(@($script:procNames) + @('larp') | Select-Object -Unique)) { if (([Diagnostics.Process]::GetProcessesByName([string]$gn)).Length -gt 0) { $suAnyLarp = $true } } } catch { $suAnyLarp = $true }
            $suPidGone = $false
            if (($suPid -gt 0) -and ($suPid -le [int]::MaxValue)) {
                try { $null = [Diagnostics.Process]::GetProcessById([int]$suPid); $suPidGone = $false } catch [System.ArgumentException] { $suPidGone = $true } catch { $suPidGone = $false }
            }
            if ((-not $PlanOnly) -and $suMarker -and ($suPid -gt 0) -and (-not $suAnyLarp) -and $suPidGone) {
                $suShadow.shadow_checked = $true
                $suSr = Invoke-VhShadowCleanup -Roots (Get-VhShadowRoots) -LaunchedPid $suPid -PinnedSha $vhDirectorPin -GameGone $true
                $suShadow.shadow_removed = @($suSr.removed)
                $suShadow.shadow_left = @($suSr.left)
                $suShadow.shadow_failures = [int]$suSr.failures
                $suShadow.shadow_root_removed = [int]$suSr.root_removed
                if (@($suSr.removed).Count -gt 0) { Write-Host ('startup shadow cleanup: removed ' + @($suSr.removed).Count + ' folder(s)') }
                if ((@($suSr.left).Count -gt 0) -or ($suSr.failures -gt 0)) { Write-Host ('startup shadow cleanup: left ' + @($suSr.left).Count + ', failures ' + $suSr.failures) }
            }
        }
    } catch {
        $suShadow.shadow_failures = $suShadow.shadow_failures + 1
        Write-Host 'startup shadow cleanup: failed (no detail)'
    }
}
$suState = Get-VhState
$suVerdict = 'FOREIGN'
$suOthersEmpty = $false
if (($null -ne $suState) -and ($suState.verdict -is [string]) -and (($suState.verdict -ceq 'CLEAN') -or ($suState.verdict -ceq 'INSTALLED'))) { $suVerdict = $suState.verdict }
# V1-4: our own pinned files (ViceHook + Director) with the marker recover like INSTALLED; any other
# Director state stays FOREIGN (refused, touch nothing).
if (($null -ne $suState) -and ($suState.verdict -is [string]) -and ($suState.verdict -ceq 'PINNED_DIRECTOR') -and [string]::Equals($suDir, 'RECOVER', [StringComparison]::Ordinal)) { $suVerdict = 'INSTALLED' }
if (($null -ne $suState) -and ($suState.folders -is [array])) {
    $quiet = @($suState.folders | Where-Object { (($_.label -ceq 'root_bin_mods') -or ($_.label -ceq 'localappdata_larp_mods')) -and (($_.state -ceq 'ABSENT') -or ($_.state -ceq 'EMPTY')) })
    $suOthersEmpty = $quiet.Count -eq 2
}
if ($rtMode) {
    # T3: vh state only sees the test copy; the runtime's own mods folder is judged here.
    $suRt = Get-RuntimeModsVerdict -Names (Get-RuntimeModsNames -Mods $mods)
    if ($rtNoBench) {
        # Runner-only (no test copy): the runtime's mods folder is the only mods state.
        if (($suRt -ceq 'CLEAN') -or ($suRt -ceq 'INSTALLED') -or ($suRt -ceq 'FOREIGN')) { $suVerdict = $suRt } else { $suVerdict = 'FOREIGN' }
        $suOthersEmpty = ($suRt -ceq 'CLEAN') -or ($suRt -ceq 'INSTALLED')
    } elseif ($suOthersEmpty -and ($suVerdict -ceq 'CLEAN') -and (($suRt -ceq 'CLEAN') -or ($suRt -ceq 'INSTALLED'))) { $suVerdict = $suRt } else { $suVerdict = 'FOREIGN' }
}
$suTemp = $false
foreach ($t in @($env:TMP, $env:TEMP)) { if ($t -and (Test-Path -LiteralPath (Join-Path $t 'ViceHook'))) { $suTemp = $true } }
$suLarp = (@(Get-Process -Name $script:procName -ErrorAction SilentlyContinue)).Count -gt 0
$startup = Get-VhStartupDecision -MarkerPresent $suMarker -VhState $suVerdict -TempViceHookPresent $suTemp -LarpRunning $suLarp -OtherFoldersEmpty $suOthersEmpty -PlanOnly $PlanOnly.IsPresent
if ($startup -ceq 'PROCEED') {
    Write-Host 'startup check: no trigger'
} else {
    Write-Host "startup check: $startup (marker present: $suMarker; vh state: $suVerdict; %TEMP%\ViceHook present: $suTemp; larp running: $suLarp; other mods folders empty: $suOthersEmpty)"
    if ($startup -ceq 'PLAN_REPORT_EXIT') {
        Write-Host 'recovery plan for a real run:'
        Write-Host '  only if no larp process runs, vh state = INSTALLED, the other two mods folders are absent or empty and %TEMP%\ViceHook is absent:'
        Write-Host "  copy the ViceHook logs and lbench-director.log to $out\vh-recovered, remove lbench-director.asi, lbench-director.lbplan, lbench-director.log, ViceConsole.run, ViceHook.dll, ViceHook.log, ViceConsole.log, ViceTrace.log, ViceOverlay.png, then $mods if empty;"
        Write-Host '  then vh state must be CLEAN, and only then the marker is removed. Any other state: refuse, touch nothing.'
        Write-Host '  Do not launch the test copy with series-s.cmd / launch.ps1 while the marker exists.'
        Write-Host '  FIX-5 pre-step (real run, before this check): if the marker names a game_pid whose process is gone and no larp runs, ViceHook shadow folders <game_pid>-<n> that hold only the pinned lbench-director.asi are removed; anything else is left.'
        exit 3
    }
    if ($startup -ceq 'RECOVER') {
        $rec = Invoke-VhRemoval -Mods $mods -CopyTo (Join-Path $out 'vh-recovered')
        if ($rtNoBench) {
            $recoveredOk = (Get-RuntimeModsVerdict -Names (Get-RuntimeModsNames -Mods $mods)) -ceq 'CLEAN'
        } else {
            $after = Get-VhState
            $recoveredOk = ($null -ne $after) -and ($after.verdict -is [string]) -and ($after.verdict -ceq 'CLEAN')
        }
        if ($recoveredOk) {
            if (Test-Path -LiteralPath $marker) { Remove-Item -LiteralPath $marker -Force }
            Write-Host "startup check: recovered (vh state CLEAN; copy failures $($rec.copy_failures))"
        } else {
            Write-Host 'VICEHOOK UNINSTALL FAILED (startup recovery); the marker stays'
            throw 'refused: startup recovery did not reach vh state CLEAN'
        }
    } else {
        throw 'refused: startup check (a leftover or foreign state; nothing was touched)'
    }
}

# G4: `mbench recover` runs this switch: the recovery above is all it does.
if ($RecoverOnly) { Write-Host 'recover only: vh leftovers handled (vh state CLEAN or refused above)'; exit 0 }

# ---------------------------------------------------------------------------------------------------
# 3. Preflight (read-only).
# ---------------------------------------------------------------------------------------------------
if (Test-PathOverlap -A $here -B $devMainRoot) { throw 'refusing: main install' }
if ($playInstall -and (Test-PathOverlap -A $here -B $playInstall)) { throw 'refusing: play install' }
if ($rtMode -and $playInstall -and (Test-PathOverlap -A $rtDataRoot -B $playInstall)) { throw 'refusing: play install' }
# S-RUN rule 5: <rtDir>\cache and <rtDir>\cache\images must be plain folders (or absent) and overlap nothing protected.
if ($rtMode) {
    $rtCacheDec = Get-RunnerCacheDecision -RtDir $rtDir -CacheAttrs (Get-RunnerCacheAttr -Path $rtCache) -ImagesAttrs (Get-RunnerCacheAttr -Path ($rtCache + '\images')) -MainRoot $devMainRoot -PlayInstall $playInstall -Mods $mods -BenchRoot ([string]$benchDec.Bench) -BenchUsable $benchUsable
    if ($rtCacheDec -cne 'PROCEED') { throw ('refused: ' + $rtCacheDec.Substring(8)) }
    $rtCacheFacts = Get-RunnerCacheFacts -Cache $rtCache
    Write-Host ("runner cache: $rtCache (existed: {0}; images: {1})" -f $rtCacheFacts.existed, $rtCacheFacts.image_count)
    if ($rtCacheFacts.warning) { Write-Host ('warning: ' + $rtCacheFacts.warning) }
}
if (-not (Test-Path -LiteralPath $exe)) { throw "no $exe" }
# V1-5b.VS (SECVS-10): test-fixture larp.exe processes under %TEMP%\lbench-test-*\ do not count; anything
# unreadable, any other path and any game exe hash does (fail closed). Other larp checks are unchanged.
$larpRun = 'RUNNING'
try { $larpRun = Get-VhLarpRunningDecision -Procs (Get-VhLarpProcFacts) -TempLong ([IO.Path]::GetTempPath().TrimEnd('\')) -GameShas (Get-VhGameExeShas -TestExe $exe) } catch { $larpRun = 'RUNNING' }
if ($larpRun -cne 'PROCEED') { throw 'refusing: a larp.exe is already running' }
if ($rtMode -and (@(Get-Process -Name $rtName -ErrorAction SilentlyContinue).Count -gt 0)) { throw "refusing: $rtName is already running" }

# S-OPTI (O2): a preset edit of the benchmark copy's bin\OptiScaler.ini an earlier run left is restored before the
# preflight gate (the gate judges the user's bytes); when mbench cannot restore it, the run refuses (never a run on top).
$optiDec = Get-OptiPresetDecision -Preset $Preset -RuntimeMode $rtMode -Sweep ([bool]$SweepId) -ViceHook ([bool]$ViceHook) -Director ([bool]$Director) -FirstStart $FirstStart.IsPresent
$optiAttempted = $false
if ($PlanOnly) {
    Write-Host ('plan: OptiScaler.ini preset edit: ' + $optiDec + ' (a pending edit an earlier run left is restored first)')
} elseif ($benchUsable -and (-not $SweepId)) {
    $optiLeft = Invoke-Mbench -Arguments @('opti-preset', 'restore')
    if ($optiLeft.ExitCode -ne 0) { throw ('refused: OPTI_PRESET_PENDING: ' + ([string]$optiLeft.StdErr).Trim()) }
    if (([string]$optiLeft.StdOut) -cnotmatch 'nothing to restore') { Write-Host ([string]$optiLeft.StdOut).Trim() }
}

# Phase 1 presets: preflight (before anything is written). A leftover backup from an earlier run is
# restored first (that run's settings were not put back); -PlanOnly only reports it.
$presetRoot = $here
if ($rtMode) { $presetRoot = $rtDataRoot }
$presetSettings = Join-Path $presetRoot $launchSettingsRel
$presetBak = $presetSettings + '.mbench-preset.bak'
# R3: a leftover of the build before the rename (.lbench-preset.bak) is still found and restored; never written.
$presetBakOld = $presetSettings + '.lbench-preset.bak'
$presetLatin = [Text.Encoding]::GetEncoding(28591)
$presetOrig = $null; $presetNew = $null; $presetApplied = $false; $presetRestored = $null
$presetPathDec = Get-PresetPathDecision -SettingsPath $presetSettings -TestRoot $presetRoot -Attrs (Get-VhPathAttrs -Path $presetSettings) -ExpectedRoot $(if ($rtMode) { $presetRoot } else { $benchDec.Bench })
if ((Test-Path -LiteralPath $presetBakOld) -or (Test-Path -LiteralPath ($presetBakOld + '.tmp'))) {
    if ($PlanOnly) { Write-Host 'plan: a leftover preset backup (old .lbench-preset.bak) of settings.ini would be restored first' }
    else {
        if ($presetPathDec -cne 'PROCEED') { throw ('refused: ' + $presetPathDec.Substring(8)) }
        if (Test-Path -LiteralPath $presetBakOld) {
            $b = [IO.File]::ReadAllBytes($presetBakOld)
            [IO.File]::WriteAllBytes($presetSettings, $b)
            $back = [IO.File]::ReadAllBytes($presetSettings)
            if ([Convert]::ToBase64String($back) -cne [Convert]::ToBase64String($b)) { throw 'refused: PRESET_RESTORE: settings.ini differs from the leftover backup after the restore' }
            Remove-Item -LiteralPath $presetBakOld
            Write-Host 'settings.ini restored from a leftover preset backup (old name)'
        }
        if (Test-Path -LiteralPath ($presetBakOld + '.tmp')) { Remove-Item -LiteralPath ($presetBakOld + '.tmp') }
    }
}
if ((Test-Path -LiteralPath $presetBak) -or (Test-Path -LiteralPath ($presetBak + '.tmp'))) {
    if ($PlanOnly) { Write-Host 'plan: a leftover preset backup of settings.ini would be restored first' }
    else {
        if ($presetPathDec -cne 'PROCEED') { throw ('refused: ' + $presetPathDec.Substring(8)) }
        if (Test-Path -LiteralPath $presetBak) {
            $b = [IO.File]::ReadAllBytes($presetBak)
            [IO.File]::WriteAllBytes($presetSettings, $b)
            $back = [IO.File]::ReadAllBytes($presetSettings)
            if ([Convert]::ToBase64String($back) -cne [Convert]::ToBase64String($b)) { throw 'refused: PRESET_RESTORE: settings.ini differs from the leftover backup after the restore' }
            Remove-Item -LiteralPath $presetBak
            Write-Host 'settings.ini restored from a leftover preset backup'
        }
        if (Test-Path -LiteralPath ($presetBak + '.tmp')) { Remove-Item -LiteralPath ($presetBak + '.tmp') }
    }
}
if ($Preset) {
    $presetValues = Get-PresetValues -Preset $Preset
    if ($null -eq $presetValues) { throw 'refused: PRESET_UNKNOWN: not a preset id' }
    # S-OPTI (O3): -ExtraEnv may not carry a preset name (LARP_RESOLUTION included) on a preset run; before any write.
    $pe0 = Get-PresetEnvDecision -Names @() -ExtraNames @($extraPairs | ForEach-Object { ([string]$_).Split('=')[0] })
    if ($pe0 -cne 'PROCEED') { throw ('refused: ' + $pe0.Substring(8)) }
    if ($presetPathDec -cne 'PROCEED') { throw ('refused: ' + $presetPathDec.Substring(8)) }
    $presetOrig = [IO.File]::ReadAllBytes($presetSettings)
    if ($presetOrig.Length -gt 1048576) { throw 'refused: PRESET_PATH: settings.ini over 1 MiB' }
    $r = Set-PresetSettingsText -Text $presetLatin.GetString($presetOrig) -Values $presetValues
    if (-not $r.StartsWith('PROCEED:')) { throw ('refused: ' + $r.Substring(8)) }
    $presetNew = $presetLatin.GetBytes($r.Substring(8))
    Write-Host ('preset ' + $Preset + ': ' + (($presetValues.Keys | ForEach-Object { $_ + '=' + $presetValues[$_] }) -join ', ') + ' (test copy settings.ini, restored after the run)')
}


$vhDllBytes = $null
$vhDllSha = $null
$vhScripts = @()
if ($ViceHook) {
    # The pinned DLL: read once; `vh verify` over the same path must report this exact SHA-256.
    if ($ViceHook -cnotmatch '^[A-Za-z]:\\') { throw 'refused: -ViceHook must be an absolute path' }
    $vhDllPath = [IO.Path]::GetFullPath($ViceHook)
    $vhDllBytes = [IO.File]::ReadAllBytes($vhDllPath)
    $vhDllSha = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($vhDllBytes)) -replace '-', '').ToLowerInvariant()
    $v = Invoke-Mbench -Arguments @('vh', 'verify', '--dll', $vhDllPath, '--json')
    $vj = ConvertFrom-MbenchJson -Text $v.StdOut
    if (($v.ExitCode -ne 0) -or ($null -eq $vj) -or ($vj.ok -ne $true) -or ($vj.sha256 -isnot [string]) -or ($vj.sha256.ToLowerInvariant() -cne $vhDllSha)) {
        throw 'refused: vh verify failed for -ViceHook (not the pinned build)'
    }
    Write-Host "vh verify: ViceHook $($vj.version), commit $($vj.commit), sha256 $vhDllSha"

    # R1-10 / R1-23: each script and its restore, read once; mbench checks the same bytes by hash.
    $expectRf = 1
    foreach ($sa in $scriptArgs) {
        if ($sa -cnotmatch '^[A-Za-z]:\\') { throw 'refused: -ConsoleScript must be an absolute path' }
        $full = [IO.Path]::GetFullPath($sa)
        $d = Get-VhScriptPathDecision -FullPath $full -ScriptsDir $vhScriptsDir -Attrs (Get-VhPathAttrs -Path $full) -Restore $false
        if ($d -cne 'PROCEED') { throw ('refused: -ConsoleScript ' + $d.Substring(8)) }
        $id = [IO.Path]::GetFileNameWithoutExtension($full)
        $rfull = $vhScriptsDir + '\' + $id + '.restore.run'
        $rd = Get-VhScriptPathDecision -FullPath $rfull -ScriptsDir $vhScriptsDir -Attrs (Get-VhPathAttrs -Path $rfull) -Restore $true
        if ($rd -cne 'PROCEED') { throw ('refused: restore script ' + $rd.Substring(8)) }
        $tb = [IO.File]::ReadAllBytes($full)
        $rb = [IO.File]::ReadAllBytes($rfull)
        $sha = [Security.Cryptography.SHA256]::Create()
        $th = ([BitConverter]::ToString($sha.ComputeHash($tb)) -replace '-', '').ToLowerInvariant()
        $rh = ([BitConverter]::ToString($sha.ComputeHash($rb)) -replace '-', '').ToLowerInvariant()
        $tc = Invoke-Mbench -Arguments @('vh', 'script', 'check', $full, '--expect-sha256', $th, '--json')
        $tj = ConvertFrom-MbenchJson -Text $tc.StdOut
        if (($tc.ExitCode -ne 0) -or ($null -eq $tj) -or ($tj.ok -ne $true) -or ($tj.sha256 -cne $th) -or ($tj.id -cne $id) -or ($null -ne $tj.pred)) {
            throw "refused: vh script check failed for $id"
        }
        $rc = Invoke-Mbench -Arguments @('vh', 'script', 'check', $rfull, '--expect-sha256', $rh, '--pred', $full, '--pred-expect-sha256', $th, '--json')
        $rj = ConvertFrom-MbenchJson -Text $rc.StdOut
        if (($rc.ExitCode -ne 0) -or ($null -eq $rj) -or ($rj.ok -ne $true) -or ($rj.sha256 -cne $rh) -or ($rj.id -cne ($id + '.restore')) -or ($null -eq $rj.pred) -or ($rj.pred.id -cne $id)) {
            throw "refused: vh script check failed for $id.restore"
        }
        # Session-global $k (PLAN-S6 5.5): each script must start where the previous restore ended.
        if ([int64]$tj.results_from -ne $expectRf) { throw "refused: $id results-from $($tj.results_from), expected $expectRf in this session" }
        $expectRf = [int64]$rj.results_from + [int64]$rj.results
        $vhScripts += [pscustomobject]@{
            Id = $id; Sha256 = $th; Bytes = $tb; Lines = [int]$tj.lines; Results = [int64]$tj.results; ResultsFrom = [int64]$tj.results_from; TotalWaitMs = [int64]$tj.total_wait_ms
            Restore = [pscustomobject]@{ Id = ($id + '.restore'); Sha256 = $rh; Bytes = $rb; Lines = [int]$rj.lines; Results = [int64]$rj.results; ResultsFrom = [int64]$rj.results_from }
        }
        Write-Host "vh script check: $id OK ($($tj.lines) lines, $($tj.results) results from `$$($tj.results_from), total wait $($tj.total_wait_ms) ms, sha256 $th); $id.restore OK (sha256 $rh)"
    }

    # V1-4 (SECV1-6, PV14-1, V4-5): the Director .asi and the plan, each read once into memory. The .asi's
    # folder must pass the protected-DACL rule; its hash is checked by mbench after the copy
    # (`vh state --arm director-installed`; the tool holds no Director hash). The plan must be the run verb's
    # temp plan, and its digest and header nonce must equal -PlanSha256 / -PlanNonce.
    $dirAsiBytes = $null
    $dirAsiSha = $null
    $dirPlanBytes = $null
    if ($Director) {
        $dirOut = Join-Path $realLocalAppData ($storeName + '\director\out')
        $dirAsiPath = [IO.Path]::GetFullPath($Director)
        if (-not [string]::Equals($dirAsiPath, (Join-Path $dirOut 'lbench-director.asi'), [StringComparison]::OrdinalIgnoreCase)) { throw 'refused: -Director must be %LOCALAPPDATA%\mbench\director\out\lbench-director.asi (or the old lbench folder while that is the store)' }
        foreach ($a in (Get-VhPathAttrs -Path $dirAsiPath)) { if (($null -eq $a) -or (([int64]$a -band 0x441400) -ne 0)) { throw 'refused: -Director path has a reparse point or a missing component' } }
        $dacl = Get-VhModsAclDecision -Acl (Get-VhAclFacts -Path $dirOut) -UserSid ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)
        if ($dacl -cne 'PROCEED') { throw ('refused: Director out folder ' + $dacl.Substring(8)) }
        $dirAsiBytes = [IO.File]::ReadAllBytes($dirAsiPath)
        $dirAsiSha = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($dirAsiBytes)) -replace '-', '').ToLowerInvariant()
        if ($Plan) {
            $planDir = Join-Path $realLocalAppData ($storeName + '\director\plan')
            $planFull = [IO.Path]::GetFullPath($Plan)
            $pd = Get-DirectorPlanPathDecision -FullPath $planFull -PlanDir $planDir -Attrs (Get-VhPathAttrs -Path $planFull)
            if ($pd -cne 'PROCEED') { throw ('refused: -Plan ' + $pd.Substring(8)) }
            $dirPlanBytes = [IO.File]::ReadAllBytes($planFull)
            $ps = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($dirPlanBytes)) -replace '-', '').ToLowerInvariant()
            $pdec = Get-DirectorPlanDecision -Bytes $dirPlanBytes -Sha256 $ps -PlanNonce $PlanNonce -PlanSha256 $PlanSha256
            if ($pdec -cne 'PROCEED') { throw ('refused: plan ' + $pdec) }
        }
    }

    if ($rtNoBench) {
        # P1-3: runner-only (no test copy) skips the test-copy vh state gates; the runner exe pin,
        # data-folder layout, mods folder and elevation checks are kept (above and below).
        Write-Host 'vh state (preflight): runner-only (no benchmark copy); runtime checks PROCEED'
    } else {
        # R1-24 A2 + A1 (preflight): bin folder plain, then the gate on `vh state --bin-baseline --json`.
        # V1-P: the launch-trust gate (compiled-in pins), next to the S6c gate above. V1-4 (PV14-8): with
        # -Director the arm is `director` (CLEAN, no Director file copied yet) instead of `none`.
        if ($Director) {
            $pre = Get-VhGatedState -Phase 'preflight' -Arm 'director'
            $trust = Get-VhLaunchTrustDecision -State $script:vhLastTrust -ExpectedArm 'director' -TitleFull $titleFull -PriorTier $script:vhTrustTier
        } else {
            $pre = Get-VhGatedState -Phase 'preflight' -Arm 'none'
            $trust = Get-VhLaunchTrustDecision -State $script:vhLastTrust -ExpectedArm 'none' -TitleFull $titleFull -PriorTier $script:vhTrustTier
        }
        if ($trust -cne 'PROCEED') { throw ('refused: launch trust (preflight): ' + $trust.Substring(8)) }
        Set-VhTrustTier -State $script:vhLastTrust
        $lf = Get-VhLaunchFactsDecision -State $script:vhLastTrust -PriorFacts $script:vhLaunchFacts -PriorExe $script:vhEngineExe -PriorStem $script:vhEngineStem -LaunchProfile $launchProfile -ExtraEnvPairs $extraPairs.Count -RuntimeMode $rtMode
        if ($lf -cne 'PROCEED') { throw ('refused: ' + $lf.Substring(8)) }
        Set-VhLaunchFacts -State $script:vhLastTrust
        # S-OPTI (O3): the benchmark copy's gate passed in this run (a runtime run may fall back to its loader folders).
        $benchGatePassed = $true
        Write-Host "vh state (preflight): $($pre.verdict), $($pre.bin_baseline), $($pre.build); arm gate PROCEED; launch trust PROCEED"
    }
} elseif ($rtNoBench) {
    Write-Host 'vh state (preflight): runner-only (no benchmark copy); runtime checks PROCEED'
} elseif ($FirstStart -and ([string]$launchProfile.runtime_profile -ceq 'generic-larp')) {
    # S-GENERIC order: a generic first start runs the arm-gated state (arm none: CLEAN, the record accepted and
    # unchanged) and the exact launch-facts check of the gated path; nothing is staged.
    $pre = Get-VhGatedState -Phase 'preflight' -Arm 'none'
    $trust = Get-VhLaunchTrustDecision -State $script:vhLastTrust -ExpectedArm 'none' -TitleFull $titleFull -PriorTier $script:vhTrustTier
    if ($trust -cne 'PROCEED') { throw ('refused: launch trust (preflight): ' + $trust.Substring(8)) }
    Set-VhTrustTier -State $script:vhLastTrust
    $lf = Get-VhLaunchFactsDecision -State $script:vhLastTrust -PriorFacts $script:vhLaunchFacts -PriorExe $script:vhEngineExe -PriorStem $script:vhEngineStem -LaunchProfile $launchProfile -ExtraEnvPairs $extraPairs.Count -RuntimeMode $rtMode
    if ($lf -cne 'PROCEED') { throw ('refused: ' + $lf.Substring(8)) }
    Set-VhLaunchFacts -State $script:vhLastTrust
    Write-Host "vh state (preflight): $($pre.verdict), $($pre.bin_baseline), $($pre.build); arm gate PROCEED; launch trust PROCEED (generic first start)"
} else {
    # Default runs: CLEAN only (R1-1); the bin baseline and MFG folders are reported, not gated.
    $bd = Get-VhBinDirDecision -Attrs (Get-VhBinDirAttrs -Root $here)
    if ($bd -ceq 'PROCEED') { $pre = Get-VhState -WithBaseline } else { Write-Host 'warning: bin folder not plain; bin baseline not compared'; $pre = Get-VhState }
    if (($null -eq $pre) -or ($pre.verdict -isnot [string]) -or ($pre.verdict -cne 'CLEAN')) { throw 'refused: vh state is not CLEAN' }
    Write-Host "vh state (preflight): $($pre.verdict), bin baseline $(Format-VhGateValue -Value $pre.bin_baseline -Present $true) (report only)"
    foreach ($fl in @($pre.foreign_loaders)) {
        if (($null -ne $fl) -and ($fl.what -ceq 'mfg_folder')) { Write-Host ('warning: mfg folder ' + (Format-VhGateValue -Value $fl.name -Present $true) + ' holds files (LARP_MFG_* cannot be set: ExtraEnv refuses them)') }
    }
}

# S-OPTI (O3, amended F5): a launcher runtime's FSR / DLSS loader roots: its own plain folders, else the gated
# benchmark copy's (only after that copy's gate passed in this run); a runner-only run with no own folder leaves the
# variable unset (DEFAULT, note LOADER_ROOT_DEFAULT); refused otherwise (never an empty or drive-relative root).
$loaderRoots = $null
$loaderDefault = @()
if ($rtMode) {
    $loaderRoots = @{}
    foreach ($lk in @('dlss', 'fsr')) {
        # F5b: no launch profile block (no -LaunchProfileJson): the built-in names, never a skipped decision.
        $slot = $(if ($null -eq $launchProfile -or $null -eq $launchProfile.env) { $(if ($lk -ceq 'dlss') { 'LARP_DLSS_PATH' } else { 'LARP_FSR_PATH' }) } elseif ($lk -ceq 'dlss') { $launchProfile.env.dlss_path } else { $launchProfile.env.fsr_path })
        if (-not $slot) { continue }
        $benchForLoader = $(if ($rtNoBench) { '' } else { [string]$benchDec.Bench })
        $ld = Get-RuntimeLoaderRootDecision -RtDir $rtDir -Kind $lk -OwnAttrs (Get-VhPathAttrs -Path ($rtDir.TrimEnd('\') + '\' + $lk)) -BenchRoot $benchForLoader -BenchGatePassed $benchGatePassed -BenchAttrs $(if ($benchForLoader) { Get-VhPathAttrs -Path ($benchForLoader.TrimEnd('\') + '\bin\' + $lk) } else { $null }) -NoBench $rtNoBench
        if ($ld -ceq 'DEFAULT') { $loaderDefault += $slot; Write-Host ('note: LOADER_ROOT_DEFAULT: runtime loader root (' + $lk + ') left unset; the runtime uses its own default'); continue }
        if (-not $ld.StartsWith('PROCEED:')) { throw ('refused: ' + $ld.Substring(8)) }
        $loaderRoots[$lk] = $ld.Substring(8)
        Write-Host ('runtime loader root (' + $lk + '): ' + $loaderRoots[$lk])
    }
}
$presetResolution = $(if ($null -ne $presetValues) { [string]$presetValues['resolution'] } else { '' })
$planEnv = Get-VhPlannedEnv -Here $here -InputScript $script -ExtraPairs $extraPairs -ViceHook ([bool]$ViceHook) -OwnData $rtMode -Launch $launchProfile -GameDir $gameDir -LoaderRoots $loaderRoots -PresetResolution $presetResolution -CacheDir $rtCache -FrameCap $(if ($FrameCap -ne 0) { $FrameCap } else { 60 })
# S-OPTI (F5): a DEFAULT loader root is never set for the child (not even as an empty string).
foreach ($ldn in $loaderDefault) { if ($planEnv.Contains($ldn)) { $planEnv.Remove($ldn) } }
$fsStemNoMods = Get-VhFirstStartStemNoMods -FirstStart $FirstStart.IsPresent -Facts $script:vhLaunchFacts -EngineExe $script:vhEngineExe
if ($fsStemNoMods) { $planEnv[$fsStemNoMods] = '1' }

# ---------------------------------------------------------------------------------------------------
# 4. -PlanOnly: print the plan and exit before any write.
# ---------------------------------------------------------------------------------------------------
if ($PlanOnly) {
    Write-Host 'plan: environment of the game (every other LARP_* is removed):'
    foreach ($k in $planEnv.Keys) { Write-Host "  $k=$($planEnv[$k])" }
    Write-Host 'plan: writes before launch:'
    Write-Host "  create $out; write $script (missing, or a generated script; a user-edited file is kept)"
    Write-Host "  create (if missing) the cache folder $(if ($rtCache) { $rtCache } else { Join-Path $here 'cache' }) and the log folder"
    if ($Director -and $Plan) { Write-Host '  the go event waits until the game window is in front (at most 60 s, else GO_FOCUS_TIMEOUT)' }
    if ($ViceHook) {
        Write-Host 'plan: file operations under the test root (in order):'
        Write-Host "  1. write marker $marker"
        Write-Host "  2. create mods: $mods (an EMPTY one is removed and recreated)"
        Write-Host '  3. protected DACL + read-back (current user + SYSTEM, full control, no inheritance)'
        Write-Host "  4. write DLL: $mods\ViceHook.dll (sha256 $vhDllSha, from memory)"
        Write-Host '  5. re-verify: vh verify on the installed DLL, bin folder check, vh state --bin-baseline = INSTALLED + arm gate'
        if ($Director) {
            Write-Host "  5a. write Director: $mods\lbench-director.asi (sha256 $dirAsiSha, from memory)"
            if ($Plan) { Write-Host "  5b. write plan: $mods\lbench-director.lbplan (sha256 $PlanSha256, from memory; re-hashed after the write)" }
            Write-Host '  5c. vh state --bin-baseline = PINNED_DIRECTOR + arm gate; vh state --arm director-installed = PROCEED'
            Write-Host '  5d. env: wipe LARP_*, LBENCH_* and MBENCH_*, set the planned env and LBENCH_PLAN_SHA256 / LBENCH_PLAN_NONCE; offline env repeat'
        }
        Write-Host '  6. launch'
        $i = 7
        foreach ($s in $vhScripts) {
            Write-Host "  $i. arm: write $mods\ViceConsole.run = $($s.Id) (sha256 $($s.Sha256), $($s.Lines) lines, results from `$$($s.ResultsFrom)); wait $($s.TotalWaitMs) ms + 10 s"
            Write-Host "     then $mods\ViceConsole.run = $($s.Restore.Id) (sha256 $($s.Restore.Sha256)); confirm its $($s.Restore.Lines) lines and its sentinel result (30 s)"
            Write-Host "     then $mods\ViceConsole.run = empty"
            $i++
        }
        Write-Host 'plan: uninstall list (finally):'
        Write-Host "  empty $mods\ViceConsole.run while the game runs (if armed), wait 1.5 s; kill; Wait-Process 30 s"
        Write-Host "  copy ViceHook.log, ViceConsole.log, ViceTrace.log, ViceOverlay.png and the armed scripts to $out\vh"
        Write-Host "  copy lbench-director.log (if any, <= 256 KiB) to $out\vh"
        Write-Host "  remove $mods\lbench-director.asi, $mods\lbench-director.lbplan, $mods\lbench-director.log, $mods\ViceConsole.run, $mods\ViceHook.dll, $mods\ViceHook.log, $mods\ViceConsole.log, $mods\ViceTrace.log, $mods\ViceOverlay.png, then $mods if empty"
        Write-Host "  vh state must be CLEAN (summary.json vh_state_after); only then $marker is removed"
    }
    Write-Host 'plan only: nothing written, no process started besides mbench'
    exit 0
}

# ---------------------------------------------------------------------------------------------------
# 5. The run.
# ---------------------------------------------------------------------------------------------------
# S-RUN rule 8: the foreground probe for the go event, defined once before launch from this fixed source (reads the
# foreground window's process, its parent and image path; sends no input). No probe = no run.
if ($Director -and $Plan) {
    $goFocusProbeSrc = @'
using System;
using System.Runtime.InteropServices;
using System.Text;
namespace MbenchSrun {
public static class FocusProbe {
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder buf, ref uint size);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint pid);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32FirstW(IntPtr snap, ref Entry e);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32NextW(IntPtr snap, ref Entry e);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Entry { public uint dwSize; public uint cntUsage; public uint th32ProcessID; public IntPtr th32DefaultHeapID; public uint th32ModuleID; public uint cntThreads; public uint th32ParentProcessID; public int pcPriClassBase; public uint dwFlags; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile; }
    public static long ForegroundPid() {
        IntPtr w = GetForegroundWindow();
        if (w == IntPtr.Zero) { return 0; }
        uint pid;
        if (GetWindowThreadProcessId(w, out pid) == 0) { return 0; }
        return pid;
    }
    public static string ImagePath(int pid) {
        IntPtr h = OpenProcess(0x1000, false, (uint)pid);
        if (h == IntPtr.Zero) { return null; }
        try {
            StringBuilder sb = new StringBuilder(1024);
            uint n = 1024;
            if (!QueryFullProcessImageNameW(h, 0, sb, ref n) || n == 0 || n >= 1024) { return null; }
            return sb.ToString(0, (int)n);
        } finally { CloseHandle(h); }
    }
    public static long ParentPid(int pid) {
        IntPtr s = CreateToolhelp32Snapshot(2, 0);
        if (s == IntPtr.Zero || s == new IntPtr(-1)) { return -1; }
        try {
            Entry e = new Entry();
            e.dwSize = (uint)Marshal.SizeOf(typeof(Entry));
            if (!Process32FirstW(s, ref e)) { return -1; }
            do { if (e.th32ProcessID == (uint)pid) { return e.th32ParentProcessID; } } while (Process32NextW(s, ref e));
            return -1;
        } finally { CloseHandle(s); }
    }
}
}
'@
    try {
        if (-not ('MbenchSrun.FocusProbe' -as [type])) { Add-Type -TypeDefinition $goFocusProbeSrc -Language CSharp -ErrorAction Stop }
        $null = [MbenchSrun.FocusProbe]::ForegroundPid()
    } catch { throw 'refused: GO_FOCUS_PROBE: the game-window check could not be set up, so the run was not started' }
}

New-Item -ItemType Directory -Force $out | Out-Null

# Input script: fixed path (it is part of larp's cache identity). A every 5 s from 10 s to 600 s, every 10 s to 1500 s;
# -Director -Plan: A every 5 s from 10 s to 150 s only (SECVS-14 amended; the go event waits for the last tap + 5 s).
# A missing file is created with these lines (the tool's own generated scripts are replaced when switching
# plain <-> -Director -Plan); an existing user-edited file is left untouched and its taps drive the go wait.
New-Item -ItemType Directory -Force $inDir | Out-Null
$lines = Get-VhInputScriptLines -DirectorPlan ([bool]($Director -and $Plan))
$scriptLines = $lines
$writeInput = $true
if (Test-Path -LiteralPath $script -PathType Leaf) {
    $existingLines = @([IO.File]::ReadAllText($script) -split "`r?`n" | Where-Object { $_ -ne '' })
    $existingTap = Get-VhInputScriptLastTap -Lines $existingLines
    $ours = Test-VhInputScriptReplaceable -Lines $existingLines -LastTap $existingTap
    if (-not $ours) {
        $scriptLines = $existingLines
        $writeInput = $false
        Write-Host 'input script: keeping the existing menu.txt'
    }
}
$lastTapS = Get-VhInputScriptLastTap -Lines $scriptLines
if ($writeInput) { [IO.File]::WriteAllLines($script, $lines) }

# Environment: exactly the planned one.
# V1-4 (SECV1-5): MBENCH_* is wiped with LARP_* on every run; only the -Director arm sets the two names.
$wipePrefixes = Get-VhWipePrefixes -LaunchPrefix $launchPrefix -Facts $script:vhLaunchFacts -EngineExe $script:vhEngineExe -EngineStem $script:vhEngineStem
foreach ($k in @([Environment]::GetEnvironmentVariables().Keys)) {
    if ((Test-VhWipeName -Name ([string]$k) -Prefixes $wipePrefixes) -or ([string]$k -like 'LBENCH_*') -or ([string]$k -like 'MBENCH_*')) { [Environment]::SetEnvironmentVariable([string]$k, $null, 'Process') }
}
foreach ($k in $planEnv.Keys) { [Environment]::SetEnvironmentVariable($k, $planEnv[$k], 'Process') }
if ($Director -and $Plan) {
    [Environment]::SetEnvironmentVariable('LBENCH_PLAN_SHA256', $PlanSha256, 'Process')
    if (-not $OmitEnvNonce) { [Environment]::SetEnvironmentVariable('LBENCH_PLAN_NONCE', $PlanNonce, 'Process') }
}
$log = Join-Path $here $launchLogRel
$logs = Split-Path -Parent $log
$cacheVarName = if ($launchProfile.env.cache_dir) { [string]$launchProfile.env.cache_dir } else { '' }
$cacheDirPath = if ($cacheVarName) { [Environment]::GetEnvironmentVariable($cacheVarName) } else { $null }
if ([string]::IsNullOrEmpty($cacheDirPath)) { $cacheDirPath = $(if ($rtCache) { $rtCache } else { Join-Path $here 'cache' }) }
New-Item -ItemType Directory -Force $cacheDirPath, $logs | Out-Null
Set-Location $here

$includeConsole = [bool]($launchProfile.console_required -or $rtMode -or ($consoleWord -ceq 'series-s'))
$args_ = @(Get-LaunchArgsFromTemplate -Tokens @($launchProfile.run_args) -Game ("`"$title`"") -ConsoleWord $consoleWord -Exe $exe -IncludeConsole $includeConsole)

$envDump = Get-ChildItem ("env:" + $launchPrefix + '*') | ForEach-Object { "$($_.Name)=$($_.Value)" }
$fpsRe = [regex]'(\d+(?:\.\d+)?) fps, (\d+(?:\.\d+)?) ms/frame .*?, (\d+) draws/frame[;,]'
$memRe = [regex]'card memory, the system''s count: the card''s own in use (\d+) MB of a budget of (\d+) MB'
$drRe  = [regex]'device removed: |0x887A0005|0x887A0006'
$pos = @{ $log = 0L; "$log.err" = 0L }; $worldAt = $null; $windows = 0; $worldFps = New-Object System.Collections.Generic.List[double]
$minBudget = $null; $maxUsed = 0; $deviceRemoved = 0; $panics = 0; $reason = 'unknown'
$p = $null; $sw = $null; $startedAt = Get-Date

# ViceHook session state.
$vhRunPath = Join-Path $mods 'ViceConsole.run'
$vhConsoleLog = Join-Path $mods 'ViceConsole.log'
$vhLastRunWrite = [DateTime]::MinValue
$vhArmedEver = $false
$vhArmDone = $false
$vhMarkerWritten = $false
$vhModsCreated = $false
$vhTailPos = 0L; $vhTailRest = ''; $vhMaxK = 0L
$vhSegments = @(); $vhCodes = @()
$vhStateAfter = $null; $vhUninstallFailed = $false; $vhRemoval = $null; $vhProc = $null; $dirRunSeen = $null
$vhShadow = [ordered]@{ shadow_checked = $false; shadow_removed = @(); shadow_left = @(); shadow_failures = 0; shadow_root_removed = 0 }
# V1-5b.VS (SECVS-3, SECVS-11): -Director -Plan session state (go event, END-aware soak end).
$dirGo = $null; $dirGoState = 'not_created'; $dirGoAt = $null; $dirEndAt = -1.0; $dirGoDueAt = -1.0
$dirLogPath = Join-Path $mods 'lbench-director.log'
$fsFoundAt = -1.0
# sgv2c F2: a generic first start (launch facts inferred) keeps the game running until the copy's cache folder is quiet.
$fsPrep = $FirstStart.IsPresent -and ([string]$launchProfile.runtime_profile -ceq 'generic-larp') -and ($script:vhLaunchFacts -ceq 'inferred')
$fsCache = $(if ($here) { Join-Path $here 'cache' } else { '' })
$fsCacheLast = -1
$fsCacheGrewAt = 0.0

try {
    if ($null -ne $presetNew -and -not $PlanOnly) {
        # Phase 1: byte backup (tmp, then rename), then the preset bytes, then a read-back.
        [IO.File]::WriteAllBytes($presetBak + '.tmp', $presetOrig)
        Move-Item -LiteralPath ($presetBak + '.tmp') -Destination $presetBak
        $presetApplied = $true
        [IO.File]::WriteAllBytes($presetSettings, $presetNew)
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($presetSettings)) -cne [Convert]::ToBase64String($presetNew)) { throw 'refused: PRESET_APPLY: settings.ini read-back differs' }
    }
    if ($ViceHook) {
        # R1-1 marker, then R1-16: create mods -> protected DACL -> read back -> write DLL -> re-verify.
        $mk = [ordered]@{ name = $Name; started = $startedAt.ToString('s'); dll_sha256 = $vhDllSha; scripts = @($vhScripts | ForEach-Object { [ordered]@{ id = $_.Id; sha256 = $_.Sha256; restore_sha256 = $_.Restore.Sha256 } }) }
        [IO.File]::WriteAllBytes($marker, [Text.Encoding]::UTF8.GetBytes(($mk | ConvertTo-Json -Depth 4)))
        $vhMarkerWritten = $true
        if (Test-Path -LiteralPath $mods) {
            $mi = Get-Item -LiteralPath $mods -Force
            if ((-not $mi.PSIsContainer) -or (([int64]$mi.Attributes -band 0x441400) -ne 0) -or (@(Get-ChildItem -LiteralPath $mods -Force).Count -ne 0)) { throw 'refused: mods is not an empty plain folder' }
            Remove-Item -LiteralPath $mods -Force
        }
        New-Item -ItemType Directory -Path $mods | Out-Null
        $vhModsCreated = $true
        $userSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $sec = New-Object System.Security.AccessControl.DirectorySecurity
        $sec.SetAccessRuleProtection($true, $false)
        foreach ($sid in @($userSid, 'S-1-5-18')) {
            $rule = [System.Security.AccessControl.FileSystemAccessRule]::new(
                [System.Security.Principal.SecurityIdentifier]::new($sid),
                [System.Security.AccessControl.FileSystemRights]::FullControl,
                [System.Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit',
                [System.Security.AccessControl.PropagationFlags]::None,
                [System.Security.AccessControl.AccessControlType]::Allow)
            $sec.AddAccessRule($rule)
        }
        Set-Acl -LiteralPath $mods -AclObject $sec
        $acl = Get-VhModsAclDecision -Acl (Get-VhAclFacts -Path $mods) -UserSid $userSid
        if ($acl -cne 'PROCEED') { throw ('refused: mods ' + $acl.Substring(8)) }
        if (@(Get-ChildItem -LiteralPath $mods -Force).Count -ne 0) { throw 'refused: mods not empty after the DACL was set' }
        [IO.File]::WriteAllBytes((Join-Path $mods 'ViceHook.dll'), $vhDllBytes)
        $iv = Invoke-Mbench -Arguments @('vh', 'verify', '--dll', (Join-Path $mods 'ViceHook.dll'), '--json')
        $ivj = ConvertFrom-MbenchJson -Text $iv.StdOut
        if (($iv.ExitCode -ne 0) -or ($null -eq $ivj) -or ($ivj.ok -ne $true) -or ($ivj.sha256 -isnot [string]) -or ($ivj.sha256.ToLowerInvariant() -cne $vhDllSha)) { throw 'refused: installed DLL failed vh verify' }
        if ($rtMode) {
            # T3: vh state cannot see the runtime's mods folder; the staged file is checked by hash instead.
            $rtSd = Get-RuntimeStagedDecision -Found (Get-RuntimeModsHashes -Mods $mods) -Expected @{ 'ViceHook.dll' = $vhDllSha }
            if ($rtSd -cne 'PROCEED') { throw ('refused: runtime mods (prelaunch): ' + $rtSd.Substring(8)) }
            Write-Host "ViceHook installed in the runtime's mods (sha256 $vhDllSha); checked by hash; the test copy stays CLEAN"
        } else {
            $null = Get-VhGatedState -Phase 'prelaunch' -Arm 'vicehook'
            $trust = Get-VhLaunchTrustDecision -State $script:vhLastTrust -ExpectedArm 'vicehook' -TitleFull $titleFull -PriorTier $script:vhTrustTier
            if ($trust -cne 'PROCEED') { throw ('refused: launch trust (prelaunch): ' + $trust.Substring(8)) }
            Set-VhTrustTier -State $script:vhLastTrust
            $lf = Get-VhLaunchFactsDecision -State $script:vhLastTrust -PriorFacts $script:vhLaunchFacts -PriorExe $script:vhEngineExe -PriorStem $script:vhEngineStem -LaunchProfile $launchProfile -ExtraEnvPairs $extraPairs.Count -RuntimeMode $rtMode
            if ($lf -cne 'PROCEED') { throw ('refused: ' + $lf.Substring(8)) }
            Set-VhLaunchFacts -State $script:vhLastTrust
            Write-Host "ViceHook installed (sha256 $vhDllSha); vh state INSTALLED; arm gate PROCEED; launch trust PROCEED"
        }
        if ($Director) {
            # V1-4 (PV14-8 tool sequence): copy the Director and the plan from memory, then one post-copy re-check.
            [IO.File]::WriteAllBytes((Join-Path $mods 'lbench-director.asi'), $dirAsiBytes)
            if ($Plan) {
                $planDest = Join-Path $mods 'lbench-director.lbplan'
                [IO.File]::WriteAllBytes($planDest, $dirPlanBytes)
                $back = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes($planDest))) -replace '-', '').ToLowerInvariant()
                if ($back -cne $PlanSha256) { throw 'refused: PLAN_DIGEST: the copied plan differs from -PlanSha256' }
            }
            if ($rtMode) {
                # T3: the Director must be the pinned build (hash from mbench), and every staged file is checked by hash.
                if ($dirAsiSha -cne $DirectorPin) { throw 'refused: runtime mods (post-copy): the Director is not the pinned build' }
                $rtExp = @{ 'ViceHook.dll' = $vhDllSha; 'lbench-director.asi' = $dirAsiSha }
                if ($Plan) { $rtExp['lbench-director.lbplan'] = $PlanSha256 }
                $rtSd = Get-RuntimeStagedDecision -Found (Get-RuntimeModsHashes -Mods $mods) -Expected $rtExp
                if ($rtSd -cne 'PROCEED') { throw ('refused: runtime mods (post-copy): ' + $rtSd.Substring(8)) }
            } else {
                $null = Get-VhGatedState -Phase 'postcopy' -Arm 'director-installed'
                $trust = Get-VhLaunchTrustDecision -State $script:vhLastTrust -ExpectedArm 'director-installed' -TitleFull $titleFull -PriorTier $script:vhTrustTier
                if ($trust -cne 'PROCEED') { throw ('refused: launch trust (post-copy): ' + $trust.Substring(8)) }
                Set-VhTrustTier -State $script:vhLastTrust
                $lf = Get-VhLaunchFactsDecision -State $script:vhLastTrust -PriorFacts $script:vhLaunchFacts -PriorExe $script:vhEngineExe -PriorStem $script:vhEngineStem -LaunchProfile $launchProfile -ExtraEnvPairs $extraPairs.Count -RuntimeMode $rtMode
                if ($lf -cne 'PROCEED') { throw ('refused: ' + $lf.Substring(8)) }
                Set-VhLaunchFacts -State $script:vhLastTrust
            }
            # SECV1-14 (V4-6): the env-side offline repeat on the final env, just before the spawn.
            $allowed = @($planEnv.Keys | ForEach-Object { ([string]$_).ToUpperInvariant() }) + @('LBENCH_PLAN_NONCE', 'LBENCH_PLAN_SHA256')
            $finalNames = @([Environment]::GetEnvironmentVariables().Keys | Where-Object { (Test-VhWipeName -Name ([string]$_) -Prefixes $wipePrefixes) -or ([string]$_ -like 'LBENCH_*') -or ([string]$_ -like 'MBENCH_*') } | ForEach-Object { [string]$_ })
            $envDec = Get-DirectorEnvDecision -Names $finalNames -Allowed $allowed
            if ($envDec -cne 'PROCEED') { throw ('refused: ' + $envDec) }
            Write-Host "Director installed (sha256 $dirAsiSha); $(if ($rtMode) { 'runtime mods checked by hash' } else { 'vh state PINNED_DIRECTOR; launch trust (director-installed) PROCEED' }); offline env PROCEED"
        }
    }

    # S-OPTI (O2): after the last arm gate passed on the user's bytes, a frame-generation-off preset sets
    # [FrameGen] Enabled and [Menu] ShowFps off in the gated copy's bin\OptiScaler.ini for this run only
    # (mbench writes, by handle, with its backup in the copy's protected record folder; restored below once
    # no game runs). A refusal writes nothing and the run goes on with the copy's own frame generation.
    if ((-not $PlanOnly) -and $optiDec.StartsWith('APPLY: ')) {
        $optiAttempted = $true
        $oa = Invoke-Mbench -Arguments @('opti-preset', 'apply', '--preset', $Preset, '--arm', $optiDec.Substring(7), '--expect-root', $here)
        if ($oa.ExitCode -eq 0) { Write-Host ([string]$oa.StdOut).Trim() } else { Write-Host ('warning: OptiScaler.ini not set for this run (frame generation stays as the copy has it): ' + ([string]$oa.StdErr).Trim()) }
    }
    if ($presetApplied) {
        $peNames = @([Environment]::GetEnvironmentVariables().Keys | ForEach-Object { [string]$_ })
        $peValues = @{}
        foreach ($pn in $peNames) { if ($pn -ieq 'LARP_RESOLUTION') { $peValues[$pn] = [Environment]::GetEnvironmentVariable($pn, 'Process') } }
        $peSlot = $(if ($launchProfile.env.PSObject.Properties.Name -ccontains 'resolution') { [string]$launchProfile.env.resolution } else { '' })
        $pe = Get-PresetEnvDecision -Names $peNames -ResolutionName $peSlot -Planned $planEnv -ProcessValues $peValues -PresetResolution $presetResolution -ExtraNames @($extraPairs | ForEach-Object { ([string]$_).Split('=')[0] })
        if ($pe -cne 'PROCEED') { throw ('refused: ' + $pe.Substring(8)) }
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $startedAt = Get-Date
    $script:gameSpawnStarted = $true
    $p = Start-Process -FilePath $exe -ArgumentList $args_ -NoNewWindow -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    $null = $p.Handle
    $vhProc = $p
    # FIX-5 (c1, FIX5-D2): the marker gains game_pid, same fields and form (SECFIX5-10: no error text).
    if ($vhMarkerWritten) {
        try {
            $mk['game_pid'] = [int64]$p.Id
            [IO.File]::WriteAllBytes($marker, [Text.Encoding]::UTF8.GetBytes(($mk | ConvertTo-Json -Depth 4)))
        } catch {
            $vhCodes += 'vh_marker_pid_failed'
        }
    }
    Write-Host "started pid $($p.Id) at $startedAt"

    while ($true) {
        Start-Sleep -Seconds $(if ($dirEndAt -ge 0) { 2 } elseif (($dirGoDueAt -ge 0) -and ($dirGoState -ceq 'not_created')) { 1 } else { 10 })   # fast poll once the Director END is seen or while the go waits for the game window
        $elapsed = $sw.Elapsed.TotalSeconds
        # larp writes its summary to stdout (play.log) and its tracing (meter lines included) to stderr (play.log.err).
        foreach ($f in @($log, "$log.err")) {
            if (-not (Test-Path -LiteralPath $f)) { continue }
            $fs = [IO.File]::Open($f, 'Open', 'Read', 'ReadWrite')
            try {
                $null = $fs.Seek($pos[$f], 'Begin')
                $sr = New-Object IO.StreamReader($fs)
                $chunk = $sr.ReadToEnd()
                $pos[$f] = $fs.Position
            } finally { $fs.Dispose() }
            $chunk = $chunk -replace "\x1b\[[0-9;]*m", ''
            foreach ($line in ($chunk -split "`n")) {
                $m = $fpsRe.Match($line)
                if ($m.Success) {
                    $windows++
                    if ([int]$m.Groups[3].Value -ge 500) {
                        if (-not $worldAt) { $worldAt = $elapsed; Write-Host ("world reached at {0:N0} s" -f $elapsed) }
                        $worldFps.Add([double]$m.Groups[1].Value)
                    }
                }
                $mm = $memRe.Match($line)
                if ($mm.Success) {
                    $u = [int]$mm.Groups[1].Value; $b = [int]$mm.Groups[2].Value
                    if ($u -gt $maxUsed) { $maxUsed = $u }
                    if (-not $minBudget -or $b -lt $minBudget) { $minBudget = $b }
                }
                if ($drRe.IsMatch($line)) { $deviceRemoved++ }
                if ($line -match 'panicked at') { $panics++ }
            }
        }
        if ($p.HasExited) { $reason = "exited code $($p.ExitCode)"; break }
        if ($deviceRemoved -gt 0) { Start-Sleep -Seconds 15; $reason = 'device removed'; break }
        if ($ViceHook -and $vhScripts.Count -and $worldAt -and -not $vhArmDone -and ($elapsed - $worldAt) -ge $SettleSeconds) {
            $vhArmDone = $true
            $stop = Invoke-VhArm
            if ($stop) { $reason = $stop; break }
        }
        if ($Director -and $Plan) {
            # V1-5b.VS (SECVS-3, SECVS-14 amended): -Director -Plan only: the go event, once, at
            # max(world reached + 30 s, last scheduled A tap + 5 s).
            if (($dirGoDueAt -lt 0) -and ((Get-DirectorGoDecision -WorldAt $(if ($worldAt) { [double]$worldAt } else { -1.0 }) -LastTapS $lastTapS -Elapsed $elapsed -Done ($dirGoState -cne 'not_created')) -ceq 'GO')) {
                $dirGoDueAt = $elapsed
                Write-Host ("director go due at {0:N0} s; waiting for the game window to be in front" -f $elapsed)
            }
            # S-RUN rule 8: the go event only once the game window is in front, at most 60 s past due.
            if (($dirGoDueAt -ge 0) -and ($dirGoState -ceq 'not_created')) {
                $fgIn = $false
                try {
                    $ff = Get-GoFocusFacts
                    $fgIn = (Get-GoFocusOwnerDecision -LaunchedPid ([int64]$p.Id) -FgPid $ff.FgPid -FgParentPid $ff.FgParentPid -FgImage $ff.FgImage -RtMode $rtMode -RtDir ([string]$rtDir)) -ceq 'GAME'
                } catch { $fgIn = $false }
                $fgDec = Get-GoFocusGateDecision -DueAt $dirGoDueAt -Elapsed $elapsed -InFront $fgIn
                if ($fgDec -ceq 'GO') {
                    $g = New-DirectorGoEvent -Nonce $PlanNonce
                    $dirGo = $g.Handle; $dirGoState = $g.State; $dirGoAt = $elapsed
                    Write-Host ("director go event: {0} at {1:N0} s" -f $dirGoState, $elapsed)
                } elseif ($fgDec -ceq 'TIMEOUT') {
                    $dirGoState = 'focus_timeout'
                    $reason = 'GO_FOCUS_TIMEOUT: the game window was not in front within 60 s, so no scene was measured'
                    Write-Host 'GO_FOCUS_TIMEOUT: the game window was not in front within 60 s, so no scene was measured. Keep the game in front during a run.'
                    break
                }
            }
            # V1-5b.VS (SECVS-11): the soak ends 5 s after an END or REFUSE line first appears in the Director log.
            if (($dirEndAt -lt 0) -and ((Get-DirectorEndLineDecision -Text (Read-DirectorLogHead -Path $dirLogPath)) -ceq 'END')) {
                $dirEndAt = $elapsed
                Write-Host ("director END or REFUSE seen at {0:N0} s" -f $elapsed)
            }
            if ((Get-DirectorSoakEndDecision -EndSeenAt $dirEndAt -Elapsed $elapsed) -ceq 'END_SOAK') { $reason = 'director end'; break }
        }
        if ($FirstStart) {
            if ($fsPrep) {
                $fsCc = Get-FirstStartCacheCount -Path $fsCache
                if ((-not $fsCc.Complete) -or ($fsCc.Count -ne $fsCacheLast)) { $fsCacheLast = $fsCc.Count; $fsCacheGrewAt = $elapsed }
            }
            $fsDec = Get-FirstStartWaitDecision -SavesPresent (Test-Path -LiteralPath $fsSaves -PathType Container) -SettingsPresent (Test-Path -LiteralPath $fsSettings -PathType Leaf) -FoundAt $fsFoundAt -Elapsed $elapsed -MaxWaitS ([double]$MaxWaitWorldMinutes * 60)
            if ($fsDec -ceq 'FOUND') { $fsFoundAt = $elapsed; Write-Host ("first start: saves and settings found at {0:N0} s" -f $elapsed) }
            elseif ($fsDec -ceq 'DONE') {
                $fsPd = $(if ($fsPrep) { Get-FirstStartPrepDecision -QuietFor ($elapsed - $fsCacheGrewAt) -QuietS 45 -Elapsed $elapsed -MaxWaitS ([double]$MaxWaitWorldMinutes * 60) } else { 'DONE' })
                if ($fsPd -ceq 'DONE') { $reason = 'first start done'; break }
                if ($fsPd -ceq 'STILL') { $reason = 'first start still preparing'; break }
            }
            elseif ($fsDec -ceq 'TIMEOUT') { $reason = 'first start not done in time'; break }
            continue
        }
        if ($worldAt -and ($elapsed - $worldAt) -ge $SoakMinutes * 60) { $reason = 'soak complete'; break }
        # G1: a run that never reaches the playable world ends at -MaxWaitWorldMinutes with its own code.
        if (-not $worldAt -and $elapsed -ge $MaxWaitWorldMinutes * 60) {
            $reason = "WORLD_NOT_REACHED: the game did not reach the playable world after $MaxWaitWorldMinutes minutes, so no scene was measured"
            Write-Host "WORLD_NOT_REACHED: the game did not reach the playable world after $MaxWaitWorldMinutes minutes, so no scene was measured."
            break
        }
    }
} finally {
    if ($reason -ceq 'unknown' -and -not $p) { $reason = 'not launched' }
    $total = $(if ($sw) { $sw.Elapsed.TotalSeconds } else { 0 })
    # R1-1 / R1-2 step 1: an empty ViceConsole.run while the game is still alive.
    if ($vhArmedEver -and $p -and -not $p.HasExited) {
        try { [IO.File]::WriteAllBytes($vhRunPath, [byte[]]@()) } catch { $vhCodes += 'vh_empty_write_failed' }
        for ($i = 0; $i -lt 3; $i++) { Start-Sleep -Milliseconds 500 }
    }
    # Step 2: kill as before.
    try {
        if ($p -and -not $p.HasExited) {
            $endedByTool = $true
            & taskkill.exe /PID $p.Id /T /F | Out-Null
            Start-Sleep -Seconds 5
        }
        foreach ($pn in @($script:procNames)) { Get-Process -Name $pn -ErrorAction SilentlyContinue | Where-Object { Test-VhUnderRoot -Path ([string]$_.Path) -Root $here } | Stop-Process -Force }
        if ($rtMode) { foreach ($pn in @($script:procNames) + @($rtName)) { Get-Process -Name $pn -ErrorAction SilentlyContinue | Where-Object { Test-VhUnderRoot -Path ([string]$_.Path) -Root $rtDir } | Stop-Process -Force } }
        if ($p) { Start-Sleep -Seconds 3 }
    } catch { Write-Host 'warning: kill step failed' }
    # V1-5b.VS (SECVS-3): the go event handle is held until after the kill.
    if ($null -ne $dirGo) { try { $dirGo.Dispose() } catch { }; $dirGo = $null }
    # Phase 1: the preset's settings.ini restored byte-for-byte on every exit path (after the kill);
    # the backup is removed only after a matching read-back, else it stays for the next start.
    if ($presetApplied) {
        $presetRestored = $false
        try {
            [IO.File]::WriteAllBytes($presetSettings, $presetOrig)
            if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($presetSettings)) -ceq [Convert]::ToBase64String($presetOrig)) {
                Remove-Item -LiteralPath $presetBak
                $presetRestored = $true
            }
        } catch { }
        if (-not $presetRestored) { Write-Host 'warning: settings.ini not restored; the backup stays and is restored at the next start' }
    }
    # Step 3: every larp under the test root must be gone (30 s), else no removal and the marker stays.
    $vhAlive = $false
    if ($vhMarkerWritten) {
        try {
            $alive = Get-VhLarpAlive
            if ($alive.Count) { try { $alive | Wait-Process -Timeout 30 -ErrorAction Stop } catch { } }
            $vhAlive = (Get-VhLarpAlive).Count -gt 0
        } catch { $vhAlive = $true }
    }
    # S-OPTI (O2): the copy's OptiScaler.ini back from the preset backup once no game runs under the root (mbench
    # checks again); when it cannot be restored now, the backup stays for mbench recover and the next run.
    if ($optiAttempted) {
        $optiRestored = $false
        try {
            $orr = Invoke-Mbench -Arguments @('opti-preset', 'restore')
            if ($orr.ExitCode -eq 0) { $optiRestored = $true; Write-Host ([string]$orr.StdOut).Trim() }
        } catch { }
        if (-not $optiRestored) { Write-Host 'warning: OptiScaler.ini not restored yet; mbench recover (or the next run) restores it' }
    }
    # v0.2 robustness: three separate steps, so a lingering or dying game (files still open) cannot stop the others;
    # reads share the file with the writer (FileShare ReadWrite|Delete).
    try {
        if ($p -and (Test-Path -LiteralPath "$log.err")) {
            $errText = Read-SharedText -Path "$log.err"
            if ($null -ne $errText) { Add-Content -LiteralPath $log -Value $errText; Remove-Item -LiteralPath "$log.err" -ErrorAction SilentlyContinue } else { Write-Host 'warning: stderr merge failed' }
        }
    } catch { Write-Host 'warning: stderr merge failed' }
    try {
        if ($p) { Copy-LogFolderShared -From $logs -To (Join-Path $out 'logs') }
    } catch { Write-Host 'warning: log copy failed' }
    try {
        Copy-Item -Force $script (Join-Path $out 'input-script.txt')
    } catch { Write-Host 'warning: input-script copy failed' }
    if ($vhMarkerWritten) {
        $vhDir = Join-Path $out 'vh'
        foreach ($s in $vhScripts) {
            try {
                New-Item -ItemType Directory -Force -Path $vhDir | Out-Null
                [IO.File]::WriteAllBytes((Join-Path $vhDir ($s.Id + '.run')), $s.Bytes)
                [IO.File]::WriteAllBytes((Join-Path $vhDir ($s.Restore.Id + '.run')), $s.Restore.Bytes)
            } catch { $vhCodes += 'vh_script_copy_failed' }
        }
        if ($vhAlive) {
            $vhUninstallFailed = $true
            $vhCodes += 'vh_game_still_running'
            # v0.2: the game lingers: still keep a read-only copy of the Director log (no removal, no uninstall).
            try { New-Item -ItemType Directory -Force -Path $vhDir | Out-Null; Copy-LogFileShared -From (Join-Path $mods 'lbench-director.log') -To (Join-Path $vhDir 'lbench-director.log') -MaxBytes 262144 } catch { $vhCodes += 'vh_log_copy_failed' }
        } elseif ($vhModsCreated) {
            # V1-4 (SECV14-3): record whether a ViceConsole.run existed (L-D steps record none did).
            $dirRunSeen = Test-Path -LiteralPath (Join-Path $mods 'ViceConsole.run')
            # Steps 4-7 (copies first), the same code as the startup RECOVER branch.
            $vhRemoval = Invoke-VhRemoval -Mods $mods -CopyTo $vhDir
        }
        # FIX-5 (c2, SECFIX5-3/-8): the launched pid's ViceHook shadow folders, only once the game is gone.
        try {
            $vhAnyLarp = $true
            try { $vhAnyLarp = $false; foreach ($gn in @(@($script:procNames) + @('larp') | Select-Object -Unique)) { if (([Diagnostics.Process]::GetProcessesByName([string]$gn)).Length -gt 0) { $vhAnyLarp = $true } } } catch { $vhAnyLarp = $true }
            if ($vhMarkerWritten -and -not $vhAlive -and $p -and $p.HasExited -and ((Get-VhLarpAlive).Count -eq 0) -and -not $vhAnyLarp) {
                $vhShadow.shadow_checked = $true
                $vhSr = Invoke-VhShadowCleanup -Roots (Get-VhShadowRoots) -LaunchedPid ([int64]$p.Id) -PinnedSha $vhDirectorPin -GameGone $true
                $vhShadow.shadow_removed = @($vhSr.removed)
                $vhShadow.shadow_left = @($vhSr.left)
                $vhShadow.shadow_failures = [int]$vhSr.failures
                $vhShadow.shadow_root_removed = [int]$vhSr.root_removed
                Write-Host ('vh shadow cleanup: removed ' + @($vhSr.removed).Count + ' folder(s), left ' + @($vhSr.left).Count + ', failures ' + $vhSr.failures)
                if ((@($vhSr.left).Count -gt 0) -or ($vhSr.failures -gt 0)) { $vhCodes += 'vh_shadow_foreign'; $vhUninstallFailed = $true }
            }
        } catch {
            $vhCodes += 'vh_shadow_foreign'
            $vhUninstallFailed = $true
            $vhShadow.shadow_failures = $vhShadow.shadow_failures + 1
            Write-Host 'vh shadow cleanup: failed (no detail)'
        }
        # Step 8.
        if ($rtNoBench) {
            $vhStateAfter = 'CLEAN'
        } else {
            try {
                $after = Get-VhState
                if (($null -ne $after) -and ($after.verdict -is [string])) { $vhStateAfter = Format-VhGateValue -Value $after.verdict -Present $true } else { $vhStateAfter = 'UNREADABLE' }
            } catch { $vhStateAfter = 'UNREADABLE' }
        }
        # T3: the runtime's own mods folder must be empty or gone as well.
        if ($rtMode) {
            try { if ((Get-RuntimeModsVerdict -Names (Get-RuntimeModsNames -Mods $mods)) -cne 'CLEAN') { $vhStateAfter = 'RUNTIME_MODS_LEFT' } } catch { $vhStateAfter = 'UNREADABLE' }
        }
        if ($vhStateAfter -cne 'CLEAN') { $vhUninstallFailed = $true }
        if ($vhUninstallFailed) {
            Write-Host 'VICEHOOK UNINSTALL FAILED: the marker stays; run run-test.ps1 -PlanOnly before any launch of the test copy'
        } else {
            try { Remove-Item -LiteralPath $marker -Force -ErrorAction Stop } catch { $vhUninstallFailed = $true; Write-Host 'VICEHOOK UNINSTALL FAILED: marker not removed' }
        }
    }
    $sorted = $worldFps.ToArray(); [Array]::Sort($sorted)
    $median = if ($sorted.Length) { if ($sorted.Length % 2) { $sorted[[int][Math]::Floor($sorted.Length/2)] } else { ($sorted[$sorted.Length/2-1] + $sorted[$sorted.Length/2]) / 2 } } else { $null }
    $summary = [ordered]@{
        name = $Name; started = $startedAt.ToString('s'); stop_reason = $reason
        preset = $(if ($Preset) { $Preset } else { $null }); preset_restored = $presetRestored
        exit_code = $(if ($p -and $p.HasExited) { $p.ExitCode } else { $null })
        ended_by_tool = $endedByTool
        total_s = [Math]::Round($total); world_reached_s = $(if ($worldAt) { [Math]::Round($worldAt) } else { $null })
        soak_s = $(if ($worldAt) { [Math]::Round($total - $worldAt) } else { 0 })
        meter_windows = $windows; world_windows = $worldFps.Count; world_median_fps = $median
        vram_max_used_mb = $maxUsed; vram_min_budget_mb = $minBudget
        device_removed_lines = $deviceRemoved; panic_lines = $panics
        console = $consoleWord; env = $envDump
    }
    # FIX-5 (FIX5-D6): the startup shadow pre-step's result, when it ran.
    if ($suShadowRan) { $summary['startup_shadow'] = $suShadow }
    # S-TESTER (rule 8): the launch's trust tier and, for a recorded runtime, the record digest prefix.
    if ($script:vhTrustTier) { $summary['trust_tier'] = $script:vhTrustTier; if ($script:vhRecordDigest12) { $summary['copy_record_digest12'] = $script:vhRecordDigest12 } }
    # T3: which runtime ran, its exe hash and whether -AllowUnpinned let it run (only for a -Runtime).
    if ($rtMode) { $summary['runtime'] = [ordered]@{ name = $rtName; exe_sha256 = $rtSha; pin = $rtPin; allow_unpinned = $AllowUnpinned.IsPresent; mods = 'runtime' } }
    # S-RUN rule 5: the runner cache (root, existed, image count, permissions warning); rule 6: the DLSS / FSR code-load roots.
    if ($rtMode -and $rtCacheFacts) { $summary['runner_cache'] = $rtCacheFacts }
    if ($loaderDefault.Count) { $summary['loader_root_notes'] = @('LOADER_ROOT_DEFAULT') }
    if ($planEnv) {
        $clrNames = $(if ($launchProfile -and $launchProfile.env) { @([string]$launchProfile.env.dlss_path, [string]$launchProfile.env.fsr_path) } else { @('LARP_DLSS_PATH', 'LARP_FSR_PATH') })
        $summary['code_load_roots'] = @($clrNames | Where-Object { $_ -and $planEnv.Contains($_) } | ForEach-Object { [ordered]@{ name = $_; path = [string]$planEnv[$_] } })
    }
    if ($ViceHook) {
        # Counts and codes only (R1-15): no ViceConsole.log result value.
        $summary['vicehook'] = [ordered]@{
            dll_sha256 = $vhDllSha
            scripts = @($vhScripts | ForEach-Object { [ordered]@{ id = $_.Id; sha256 = $_.Sha256; results_from = $_.ResultsFrom; results = $_.Results; restore_sha256 = $_.Restore.Sha256 } })
            segments = $vhSegments
            codes = @($vhCodes | Select-Object -Unique)
            vh_restore_unconfirmed = ($vhCodes -contains 'vh_restore_unconfirmed')
            vh_state_after = $vhStateAfter
            vh_uninstall_failed = $vhUninstallFailed
            copy_failures = $(if ($vhRemoval) { $vhRemoval.copy_failures } else { $null })
            removal_failures = $(if ($vhRemoval) { $vhRemoval.removal_failures } else { $null })
            vh_state_exit_codes = $vhStateExitCodes
            shadow_checked = $vhShadow.shadow_checked
            shadow_removed = @($vhShadow.shadow_removed)
            shadow_left = @($vhShadow.shadow_left)
            shadow_failures = $vhShadow.shadow_failures
            shadow_root_removed = $vhShadow.shadow_root_removed
        }
        if ($Director) {
            # Hashes and flags only (no nonce, no env value).
            $summary['director'] = [ordered]@{ asi_sha256 = $dirAsiSha; plan_sha256 = $(if ($Plan) { $PlanSha256 } else { $null }); omit_env_nonce = $OmitEnvNonce.IsPresent; console_run_seen = $dirRunSeen; go_event = $(if ($Plan) { $dirGoState } else { $null }); go_event_s = $(if ($null -ne $dirGoAt) { [Math]::Round($dirGoAt) } else { $null }); end_seen_s = $(if ($dirEndAt -ge 0) { [Math]::Round($dirEndAt) } else { $null }) }
        }
    }
    try {
        $summary | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $out 'summary.json')
    } catch { Write-Host 'warning: summary.json not written' }
    Write-Host ($summary | ConvertTo-Json -Depth 6)
}
if ($vhUninstallFailed) { exit 5 }
