# SPDX-License-Identifier: GPL-3.0-or-later
# RB10 / S7 headless clean-profile end-to-end check.
#
#   tools\clean-profile-e2e.ps1 -GameSource <larp package folder> [-ReleaseDir <dir>] [-Keep]
#   tools\clean-profile-e2e.ps1 -Synthetic [-ReleaseDir <dir>] [-SkipInstall] [-Keep]
#
# Creates a fresh temp user environment (new LOCALAPPDATA / USERPROFILE / APPDATA / HOME /
# TEMP), stages the one-program release layout (0.1.1) in a temp folder: <tmp>\MedusaBench\
# MedusaBench.exe (the launcher) and <tmp>\MedusaBench\app\ with mbench.exe, the other release
# exes, the bundle, packs, profiles and tools\run-test.ps1, then runs the real flow:
#   1. mbench setup status --json            (first_run true, defaults under the clean store)
#   2. mbench setup make-copy --from <src>   (target: <clean store>\bench-copy)
#   3. mbench setup install --bundle <app>\bundle
#   4. mbench setup status --json            (copy ready, tools installed/verified, presentmon ok)
#   5. verifies the installed tool hashes on disk against the pins
#
# -Synthetic needs no real game binary: the script builds a minimal larp package fixture
# (bin\larp.exe + BUILD.txt) and runs fake-profile cases in temp profiles:
#   S1  absent config.toml -> per-user store defaults; mbench recover on a clean profile is a
#       calm exit-0 no-op;
#   S2  fresh marked copy without saves: status shows copy ready and first-start to-do; recover
#       does not fail; after the game-created saves/settings appear the to-do is done;
#   S3  missing bundle -> plain refusal; when a pinned bundle is present, the full install and
#       pinned-hash checks also run (-SkipInstall skips them);
#   S4  profile root with spaces, an apostrophe and a non-ASCII character (make-copy, status,
#       recover);
#   S5  persisted scan-roots.txt picks up a stub portable runner (vodka.exe copy of
#       mbench-sleeper.exe; it is never launched).
#   S0  layout: the staged top folder holds only MedusaBench.exe and app\, and app\mbench.exe runs.
#   S6  S-TESTER: a foreign package (not the developer's pinned copy; a PE title stand-in with
#       the known build) is refused COPY_RECORD_MISSING, recorded with `setup record-copy`,
#       accepted with `--accept <12 hex>` (a wrong code is refused) and then reports tier
#       `recorded`; a file changed afterwards gives COPY_RECORD_CHANGED.
# -PinnedCopy <benchmark copy> (optional, read-only `vh state` only): that copy must still report
# tier `pinned` (a synthetic fixture cannot equal the compiled capture).
# Nothing is written to the real user profile, the game source or any main install. The temp
# folder is removed afterwards unless -Keep is given.
# Exit codes: 0 ok, 1 check failed, 2 usage / bad arguments.
param(
    [string]$ReleaseDir,
    [string]$GameSource,
    [switch]$Synthetic,
    [switch]$SkipInstall,
    [switch]$Keep,
    [string]$PinnedCopy
)
$ErrorActionPreference = 'Stop'

# mbench prints UTF-8 JSON; decode the child's output as UTF-8 so paths with
# non-ASCII profile folders compare equal to PowerShell's own strings.
$savedOutputEncoding = [Console]::OutputEncoding
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }

# mbench recover refuses to run elevated (SWEEP_ELEVATED); on such a host the
# script verifies that refusal instead of the normal recover output.
$elevated = $false
try {
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    $elevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
} catch {
    $elevated = $false
}

$repo = Split-Path -Parent $PSScriptRoot
if (-not $ReleaseDir) {
    $ReleaseDir = Join-Path (Join-Path $repo 'target') 'release'
}

if (-not $Synthetic -and -not $GameSource) {
    Write-Host "USAGE: -GameSource <larp package folder> (or -Synthetic) is required."
    exit 2
}
if (-not (Test-Path -LiteralPath $ReleaseDir -PathType Container)) {
    Write-Host "ERROR: release folder not found: $ReleaseDir"
    exit 2
}
$releaseFull = (Resolve-Path -LiteralPath $ReleaseDir).ProviderPath
# -ReleaseDir may be an extracted one-program release (MedusaBench.exe + app\): the tool files
# are then in app\ and the launcher is MedusaBench.exe; else a build or flat folder.
$releaseLauncher = Join-Path $releaseFull 'mbench-launcher.exe'
if (Test-Path -LiteralPath (Join-Path $releaseFull 'app\mbench.exe') -PathType Leaf) {
    $releaseLauncher = Join-Path $releaseFull 'MedusaBench.exe'
    $releaseFull = Join-Path $releaseFull 'app'
}

$mbenchExe = Join-Path $releaseFull 'mbench.exe'
if (-not (Test-Path -LiteralPath $mbenchExe -PathType Leaf)) {
    Write-Host "ERROR: mbench.exe not found in $releaseFull; build the release first."
    exit 2
}
$releaseBundle = Join-Path $releaseFull 'bundle'
$bundlePinned = @('ViceHook.dll', 'lbench-director.asi', 'PresentMon-2.6.1-x64.exe')
$hasBundle = $true
foreach ($need in $bundlePinned) {
    if (-not (Test-Path -LiteralPath (Join-Path $releaseBundle $need) -PathType Leaf)) { $hasBundle = $false }
}
if (-not $Synthetic) {
    if (-not (Test-Path -LiteralPath $releaseBundle -PathType Container)) {
        Write-Host "ERROR: bundle folder not found in $releaseFull; run tools\release\make-bundle.ps1 first."
        exit 2
    }
    if (-not (Test-Path -LiteralPath $GameSource -PathType Container)) {
        Write-Host "ERROR: game package folder not found: $GameSource"
        exit 2
    }
    $gameFull = (Resolve-Path -LiteralPath $GameSource).ProviderPath.TrimEnd('\')
    # Never accept a main-install style path (any drive: ...\Games\Larp\main or below).
    $parts = $gameFull.ToLowerInvariant().Split('\')
    for ($i = 0; $i + 2 -lt $parts.Length; $i++) {
        if ($parts[$i] -eq 'games' -and $parts[$i + 1] -eq 'larp' -and $parts[$i + 2] -eq 'main') {
            Write-Host "REFUSED: -GameSource is a main-install path; use a separate copy or a fixture."
            exit 2
        }
    }
    $hasLarp = Test-Path -LiteralPath (Join-Path $gameFull 'bin\larp.exe') -PathType Leaf
    $hasMarker = (Test-Path -LiteralPath (Join-Path $gameFull 'BUILD.txt') -PathType Leaf) -or (Test-Path -LiteralPath (Join-Path $gameFull 'game-dir.txt') -PathType Leaf)
    if (-not ($hasLarp -and $hasMarker)) {
        Write-Host "ERROR: -GameSource is not a larp package folder (needs bin\larp.exe and BUILD.txt or game-dir.txt)."
        exit 2
    }
}

if ($PinnedCopy) {
    if (-not (Test-Path -LiteralPath $PinnedCopy -PathType Container)) { Write-Host "ERROR: -PinnedCopy folder not found: $PinnedCopy"; exit 2 }
    $pinnedFull = (Resolve-Path -LiteralPath $PinnedCopy).ProviderPath.TrimEnd('\')
    $pp = $pinnedFull.ToLowerInvariant().Split('\')
    for ($i = 0; $i + 2 -lt $pp.Length; $i++) {
        if ($pp[$i] -eq 'games' -and $pp[$i + 1] -eq 'larp' -and $pp[$i + 2] -eq 'main') { Write-Host 'REFUSED: -PinnedCopy is a main-install path.'; exit 2 }
    }
}

$root = Join-Path ([System.IO.Path]::GetTempPath()) ('mbench-clean-e2e-' + [Guid]::NewGuid().ToString('N').Substring(0, 12))
$la = Join-Path $root 'localappdata'
$up = Join-Path $root 'userprofile'
$ad = Join-Path $root 'appdata'
$hm = Join-Path $root 'home'
$tp = Join-Path $root 'temp'
$top = Join-Path $root 'MedusaBench'
$app = Join-Path $top 'app'
$store = Join-Path $la 'mbench'
$benchCopy = Join-Path $store 'bench-copy'
$pmOut = Join-Path $store 'presentmon\PresentMon-2.6.1-x64.exe'

$savedEnv = @{
    LOCALAPPDATA = $env:LOCALAPPDATA
    USERPROFILE = $env:USERPROFILE
    APPDATA = $env:APPDATA
    HOME = $env:HOME
    TEMP = $env:TEMP
    TMP = $env:TMP
}

function Restore-Env {
    foreach ($k in $savedEnv.Keys) {
        if ($null -eq $savedEnv[$k]) {
            Remove-Item -Path "Env:$k" -ErrorAction SilentlyContinue
        } else {
            Set-Item -Path "Env:$k" -Value $savedEnv[$k]
        }
    }
}

function Set-Profile([string]$localAppData, [string]$userProfile, [string]$appData, [string]$homeDir, [string]$tempDir) {
    $env:LOCALAPPDATA = $localAppData
    $env:USERPROFILE = $userProfile
    $env:APPDATA = $appData
    $env:HOME = $homeDir
    $env:TEMP = $tempDir
    $env:TMP = $tempDir
}

function Normalize-Path([string]$p) {
    # Existing paths go through Get-Item, which expands 8.3 short names (the
    # hosted runner's %TEMP% can be C:\Users\RUNNER~1\... while mbench prints
    # the resolved long path).
    try {
        if (Test-Path -LiteralPath $p) { return (Get-Item -LiteralPath $p -Force).FullName.TrimEnd('\') }
    } catch { }
    try { return [System.IO.Path]::GetFullPath($p).TrimEnd('\') } catch { return $null }
}

function Same-Path([string]$a, [string]$b) {
    if ([string]::IsNullOrWhiteSpace($a) -or [string]::IsNullOrWhiteSpace($b)) { return $false }
    try {
        $x = Normalize-Path $a
        $y = Normalize-Path $b
        if ($null -eq $x -or $null -eq $y) { return $false }
        return $x.Equals($y, [System.StringComparison]::OrdinalIgnoreCase)
    } catch {
        return $false
    }
}

function Assert-True([bool]$cond, [string]$msg) {
    if (-not $cond) { throw $msg }
}

function Invoke-MbenchRaw {
    param([string[]]$CliArgs)
    $exe = Join-Path $app 'mbench.exe'
    $raw = & $exe @CliArgs 2>&1
    $code = $LASTEXITCODE
    $lines = @()
    foreach ($o in $raw) { $lines += ($o | Out-String).TrimEnd() }
    return [pscustomobject]@{ Code = [int]$code; Lines = $lines; Text = ($lines -join "`n") }
}

function Invoke-Mbench {
    param(
        [string]$Step,
        [string[]]$CliArgs,
        [switch]$Json
    )
    $r = Invoke-MbenchRaw -CliArgs $CliArgs
    if ($r.Code -ne 0) {
        throw "$Step exited with code $($r.Code)`n$($r.Text)"
    }
    $lines = $r.Lines
    if ($lines.Count -eq 0) { throw "$Step printed nothing" }
    $last = $lines[$lines.Count - 1]
    if (-not $last.StartsWith('OK: ')) { throw "$Step did not end with an OK line: $last" }
    if ($Json) {
        $j = $null
        for ($i = $lines.Count - 1; $i -ge 0; $i--) {
            if ($lines[$i].TrimStart().StartsWith('{')) {
                try { $j = $lines[$i] | ConvertFrom-Json; break } catch { }
            }
        }
        if ($null -eq $j) { throw "$Step printed no JSON line`n$($lines -join "`n")" }
        return $j
    }
    return $lines
}

function Invoke-Recover([string]$Step) {
    $r = Invoke-MbenchRaw -CliArgs @('recover')
    if ($elevated) {
        if ($r.Code -ne 2 -or $r.Text -notmatch 'SWEEP_ELEVATED') {
            throw "${Step}: an elevated host must refuse recover with SWEEP_ELEVATED (exit $($r.Code)):`n$($r.Text)"
        }
        Write-Host "SKIP $Step recover body: the host token is elevated; the SWEEP_ELEVATED refusal was verified."
        return $r
    }
    if ($r.Code -ne 0) { throw "$Step exited with code $($r.Code)`n$($r.Text)" }
    if ($r.Text -match '(?m)^error:') { throw "$Step reported an error:`n$($r.Text)" }
    return $r
}

function Invoke-Refusal([string]$Step, [string[]]$CliArgs, [string]$expectCode) {
    $r = Invoke-MbenchRaw -CliArgs $CliArgs
    if ($r.Code -eq 0) { throw "$Step unexpectedly succeeded:`n$($r.Text)" }
    $last = if ($r.Lines.Count -gt 0) { $r.Lines[$r.Lines.Count - 1] } else { '' }
    if (-not $last.StartsWith('REFUSED ')) { throw "$Step did not print a plain REFUSED line (exit $($r.Code)):`n$($r.Text)" }
    if ($expectCode -and -not $last.StartsWith("REFUSED $expectCode")) { throw "$Step refused with the wrong code: $last" }
    return $r
}

$pins = @(
    @{ Rel = 'vicehook\out\ViceHook.dll'; Size = [int64]1039872; Sha = '8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c' },
    @{ Rel = 'director\out\lbench-director.asi'; Size = [int64]178688; Sha = '2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69' },
    @{ Rel = 'presentmon\PresentMon-2.6.1-x64.exe'; Size = [int64]980320; Sha = '809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a' }
)

function Assert-InstalledHashes([string]$storeDir, [string]$step) {
    foreach ($p in $pins) {
        $f = Join-Path $storeDir $p.Rel
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw "$step`: installed file missing: $($p.Rel)" }
        $fi = Get-Item -LiteralPath $f -Force
        if ($fi.Length -ne $p.Size) { throw "$step`: $($p.Rel) size $($fi.Length), expected $($p.Size)" }
        $h = (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($h -ne $p.Sha) { throw "$step`: $($p.Rel) SHA-256 $h, expected $($p.Sha)" }
    }
}

function Invoke-InstallFlow([string]$prefix, [string]$storeDir, [string]$expectedPmOut) {
    $bundleApp = Join-Path $app 'bundle'
    $r = Invoke-Mbench "$prefix setup install" @('setup', 'install', '--bundle', $bundleApp)
    $st = Invoke-Mbench "$prefix setup status after install" @('setup', 'status', '--json') -Json
    Assert-True ($st.first_run -eq $false) "$prefix install: expected first_run false"
    Assert-True ($st.config_present -eq $true) "$prefix install: expected config_present true"
    Assert-True ($null -eq $st.config_error) "$prefix install: unexpected config_error"
    Assert-True ($st.benchmark_copy.status -eq 'ready') "$prefix install: expected benchmark_copy ready, got $($st.benchmark_copy.status)"
    Assert-True ($st.tools.status -eq 'installed') "$prefix install: expected tools installed, got $($st.tools.status)"
    Assert-True ($st.tools.verified -eq $true) "$prefix install: expected tools verified true"
    Assert-True ($st.presentmon.status -eq 'ok') "$prefix install: expected presentmon ok, got $($st.presentmon.status)"
    Assert-True (Same-Path $st.presentmon.path $expectedPmOut) "$prefix install: presentmon path mismatch: $($st.presentmon.path)"
    Assert-InstalledHashes $storeDir "$prefix step 5"
}

$failure = $null
$cleanupFailure = $null
try {
    foreach ($d in @($root, $la, $up, $ad, $hm, $tp, $top, $app)) {
        [void](New-Item -ItemType Directory -Path $d -ErrorAction Stop)
    }
    # One-program layout: the launcher alone at the top as MedusaBench.exe, the rest in app\.
    if (Test-Path -LiteralPath $releaseLauncher -PathType Leaf) {
        Copy-Item -LiteralPath $releaseLauncher -Destination (Join-Path $top 'MedusaBench.exe') -ErrorAction Stop
    }
    foreach ($name in @('mbench.exe', 'mbench-sleeper.exe', 'mbench-fetch.exe')) {
        $src = Join-Path $releaseFull $name
        if (Test-Path -LiteralPath $src -PathType Leaf) {
            Copy-Item -LiteralPath $src -Destination (Join-Path $app $name) -ErrorAction Stop
        }
    }
    $stagedBundle = Join-Path $app 'bundle'
    if (Test-Path -LiteralPath $releaseBundle -PathType Container) {
        Copy-Item -LiteralPath $releaseBundle -Destination $stagedBundle -Recurse -ErrorAction Stop
    }
    if (-not $Synthetic) {
        foreach ($need in $bundlePinned) {
            if (-not (Test-Path -LiteralPath (Join-Path $stagedBundle $need) -PathType Leaf)) {
                throw "copied bundle is missing $need"
            }
        }
    }
    # Mirror a release zip layout (app folder): packs, the run script and the runtime
    # profiles sit beside mbench.exe so the staged app never needs the source checkout.
    $appSrc = if ((Test-Path -LiteralPath (Join-Path $releaseFull 'packs') -PathType Container) -and (Test-Path -LiteralPath (Join-Path $releaseFull 'tools\run-test.ps1') -PathType Leaf)) { $releaseFull } else { Split-Path -Parent $PSScriptRoot }
    foreach ($rel in @('packs', 'crates\mbench-runtime\profiles')) {
        $s = Join-Path $appSrc $rel
        if (Test-Path -LiteralPath $s -PathType Container) {
            $d = Join-Path $app $rel
            [void](New-Item -ItemType Directory -Path (Split-Path -Parent $d) -Force -ErrorAction Stop)
            Copy-Item -LiteralPath $s -Destination $d -Recurse -ErrorAction Stop
        }
    }
    $runScript = Join-Path $appSrc 'tools\run-test.ps1'
    if (Test-Path -LiteralPath $runScript -PathType Leaf) {
        [void](New-Item -ItemType Directory -Path (Join-Path $app 'tools') -Force -ErrorAction Stop)
        Copy-Item -LiteralPath $runScript -Destination (Join-Path $app 'tools\run-test.ps1') -ErrorAction Stop
    }

    Set-Profile $la $up $ad $hm $tp

    if (-not $Synthetic) {
        # 1. Fresh profile status: first run, defaults under the clean store.
        $st1 = Invoke-Mbench 'step 1 (setup status)' @('setup', 'status', '--json') -Json
        Assert-True ($st1.first_run -eq $true) 'step 1: expected first_run true'
        Assert-True ($st1.config_present -eq $false) 'step 1: expected config_present false'
        Assert-True ($null -eq $st1.config_error) 'step 1: unexpected config_error'
        Assert-True ($st1.benchmark_copy.status -eq 'missing') "step 1: expected benchmark_copy missing, got $($st1.benchmark_copy.status)"
        Assert-True (Same-Path $st1.benchmark_copy.path $benchCopy) "step 1: benchmark copy default is not under the clean store: $($st1.benchmark_copy.path)"
        Assert-True ($st1.tools.status -eq 'missing') "step 1: expected tools missing, got $($st1.tools.status)"
        Assert-True ($st1.tools.verified -eq $false) 'step 1: expected tools not verified'
        Assert-True ($st1.presentmon.status -eq 'missing') "step 1: expected presentmon missing, got $($st1.presentmon.status)"
        Assert-True (Same-Path $st1.presentmon.path $pmOut) "step 1: presentmon default is not under the clean store: $($st1.presentmon.path)"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $store 'config.toml'))) 'step 1: status wrote config.toml'
        Write-Host 'PASS 1: clean profile reports first run and store defaults'

        # 2. Make the benchmark copy into the clean store.
        $r = Invoke-Mbench 'step 2 (setup make-copy)' @('setup', 'make-copy', '--from', $gameFull)
        Assert-True (Test-Path -LiteralPath $benchCopy -PathType Container) 'step 2: benchmark copy folder was not created'
        Assert-True (Test-Path -LiteralPath (Join-Path $benchCopy 'mbench-benchcopy.json') -PathType Leaf) 'step 2: benchmark copy marker missing'
        Assert-True (Test-Path -LiteralPath (Join-Path $benchCopy 'bin\larp.exe') -PathType Leaf) 'step 2: copied package is missing bin\larp.exe'
        Assert-True (Test-Path -LiteralPath (Join-Path $store 'config.toml') -PathType Leaf) 'step 2: setup config was not written'
        Write-Host 'PASS 2: benchmark copy made under the clean store'

        # 3. Install the pinned tools from the bundle.
        $bundleApp = Join-Path $app 'bundle'
        $r = Invoke-Mbench 'step 3 (setup install)' @('setup', 'install', '--bundle', $bundleApp)
        Write-Host 'PASS 3: setup install accepted the bundle'

        # 4. Status is Ready: copy ready, tools installed/verified, presentmon ok.
        $st2 = Invoke-Mbench 'step 4 (setup status)' @('setup', 'status', '--json') -Json
        Assert-True ($st2.first_run -eq $false) 'step 4: expected first_run false'
        Assert-True ($st2.config_present -eq $true) 'step 4: expected config_present true'
        Assert-True ($null -eq $st2.config_error) 'step 4: unexpected config_error'
        Assert-True ($st2.benchmark_copy.status -eq 'ready') "step 4: expected benchmark_copy ready, got $($st2.benchmark_copy.status)"
        Assert-True (Same-Path $st2.benchmark_copy.path $benchCopy) "step 4: benchmark copy path mismatch: $($st2.benchmark_copy.path)"
        Assert-True ($st2.tools.status -eq 'installed') "step 4: expected tools installed, got $($st2.tools.status)"
        Assert-True ($st2.tools.verified -eq $true) 'step 4: expected tools verified true'
        Assert-True ($st2.presentmon.status -eq 'ok') "step 4: expected presentmon ok, got $($st2.presentmon.status)"
        Assert-True (Same-Path $st2.presentmon.path $pmOut) "step 4: presentmon path mismatch: $($st2.presentmon.path)"
        Write-Host 'PASS 4: status reports copy ready, tools verified and presentmon ok'

        # 5. Verify the installed files on disk against the compiled-in pins.
        Assert-InstalledHashes $store 'step 5'
        Write-Host 'PASS 5: installed tool hashes match the pins'
    } else {
        # S0: the one-program layout. The top folder holds only the launcher and app\, and the
        # runner starts from app\ (its own root lookup is covered by the mbench-sweep unit tests;
        # the launcher's runner lookup by the mbench-ui unit tests).
        $topNames = @(Get-ChildItem -LiteralPath $top -Force | ForEach-Object { $_.Name } | Sort-Object)
        $wantTop = @('app')
        if (Test-Path -LiteralPath $releaseLauncher -PathType Leaf) { $wantTop = @('app', 'MedusaBench.exe') }
        Assert-True (($topNames -join '|') -ceq ($wantTop -join '|')) "S0: the top folder holds $($topNames -join ', ')"
        Push-Location -LiteralPath $root
        try { $ver = Invoke-MbenchRaw -CliArgs @('--version') } finally { Pop-Location }
        Assert-True ($ver.Code -eq 0) "S0: app\mbench.exe --version failed ($($ver.Code)): $($ver.Text)"
        Write-Host "PASS S0: top folder is $($wantTop -join ' + '); app\mbench.exe runs from app\"

        # Synthetic minimal larp package fixture (no real game binary).
        $synthGame = Join-Path $root 'synth-larp'
        $synthData = Join-Path $synthGame 'data\7952987A'
        [void](New-Item -ItemType Directory -Path (Join-Path $synthGame 'bin') -Force -ErrorAction Stop)
        [void](New-Item -ItemType Directory -Path (Join-Path $synthData 'saves') -Force -ErrorAction Stop)
        [System.IO.File]::WriteAllBytes((Join-Path $synthGame 'bin\larp.exe'), [byte[]](0x4D, 0x5A, 0x90, 0x00))
        [System.IO.File]::WriteAllText((Join-Path $synthGame 'BUILD.txt'), "LarpCity v1.3.1-amd-rc.1 - Windows AMD`n")
        # run-test.ps1 -RecoverOnly reads game-dir.txt and checks the title exe exists.
        [System.IO.File]::WriteAllText((Join-Path $synthGame 'game-dir.txt'), ($synthData + "`r`n"))
        [System.IO.File]::WriteAllBytes((Join-Path $synthData 'game_scarlett_master.exe'), [byte[]](0x4D, 0x5A, 0x90, 0x00))
        # Source carries saves and settings; make-copy copies the save only through the save import.
        [System.IO.File]::WriteAllText((Join-Path $synthData 'saves\slot.sav'), "not a real save`n")
        [System.IO.File]::WriteAllText((Join-Path $synthData 'settings.ini'), "[Graphics]`r`n")

        # S1: absent config.toml -> per-user store defaults; clean-profile recover is a no-op.
        $st1 = Invoke-Mbench 'synthetic S1 (setup status)' @('setup', 'status', '--json') -Json
        Assert-True ($st1.first_run -eq $true) 'S1: expected first_run true'
        Assert-True ($st1.config_present -eq $false) 'S1: expected config_present false'
        Assert-True ($null -eq $st1.config_error) 'S1: unexpected config_error'
        Assert-True ($st1.benchmark_copy.status -eq 'missing') "S1: expected benchmark_copy missing, got $($st1.benchmark_copy.status)"
        Assert-True (Same-Path $st1.benchmark_copy.path $benchCopy) "S1: benchmark copy default is not under the clean store: $($st1.benchmark_copy.path)"
        Assert-True ($st1.tools.status -eq 'missing') "S1: expected tools missing, got $($st1.tools.status)"
        Assert-True ($st1.presentmon.status -eq 'missing') "S1: expected presentmon missing, got $($st1.presentmon.status)"
        Assert-True (Same-Path $st1.presentmon.path $pmOut) "S1: presentmon default is not under the clean store: $($st1.presentmon.path)"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $store 'config.toml'))) 'S1: status wrote config.toml'
        $rec = Invoke-Recover 'S1 (recover on clean profile)'
        if (-not $elevated) {
            Assert-True ($rec.Text -match 'nothing to recover') "S1: clean-profile recover did not report a no-op:`n$($rec.Text)"
        }
        Write-Host 'PASS S1: absent config uses store defaults; recover on a clean profile exits 0 as a no-op'

        # S2: fresh marked copy without saves (--no-save) -> copy ready + first-start to-do; recover works.
        $synthSaveHash = (Get-FileHash -LiteralPath (Join-Path $synthData 'saves\slot.sav') -Algorithm SHA256).Hash
        $r = Invoke-Mbench 'synthetic S2 (setup make-copy)' @('setup', 'make-copy', '--from', $synthGame, '--no-save')
        Assert-True (Test-Path -LiteralPath $benchCopy -PathType Container) 'S2: benchmark copy folder was not created'
        Assert-True (Test-Path -LiteralPath (Join-Path $benchCopy 'mbench-benchcopy.json') -PathType Leaf) 'S2: benchmark copy marker missing'
        Assert-True (Test-Path -LiteralPath (Join-Path $benchCopy 'bin\larp.exe') -PathType Leaf) 'S2: copied package is missing bin\larp.exe'
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $benchCopy 'data\7952987A\saves'))) 'S2: fresh copy must not contain saves'
        Assert-True (Test-Path -LiteralPath (Join-Path $store 'config.toml') -PathType Leaf) 'S2: setup config was not written'
        $st2 = Invoke-Mbench 'synthetic S2 (setup status)' @('setup', 'status', '--json') -Json
        Assert-True ($st2.first_run -eq $false) 'S2: expected first_run false'
        Assert-True ($st2.config_present -eq $true) 'S2: expected config_present true'
        Assert-True ($null -eq $st2.config_error) 'S2: unexpected config_error'
        Assert-True ($st2.benchmark_copy.status -eq 'ready') "S2: expected benchmark_copy ready, got $($st2.benchmark_copy.status)"
        Assert-True (Same-Path $st2.benchmark_copy.path $benchCopy) "S2: benchmark copy path mismatch: $($st2.benchmark_copy.path)"
        Assert-True ($st2.first_start_todo -eq $true) "S2: expected first_start_todo true, got $($st2.first_start_todo)"
        Assert-True ($st2.no_save_todo -eq $true) "S2: expected no_save_todo true, got $($st2.no_save_todo)"
        $rec = Invoke-Recover 'S2 (recover on fresh copy)'
        # Simulate the game's first start: it creates saves and settings in the copy.
        [void](New-Item -ItemType Directory -Path (Join-Path $benchCopy 'data\7952987A\saves') -Force -ErrorAction Stop)
        [System.IO.File]::WriteAllText((Join-Path $benchCopy 'data\7952987A\settings.ini'), "[Graphics]`r`n")
        $st3 = Invoke-Mbench 'synthetic S2 (setup status after first start)' @('setup', 'status', '--json') -Json
        Assert-True ($st3.benchmark_copy.status -eq 'ready') "S2: copy not ready after first start: $($st3.benchmark_copy.status)"
        Assert-True ($st3.first_start_todo -eq $false) "S2: first_start_todo should be done after first start, got $($st3.first_start_todo)"
        Assert-True ($st3.no_save_todo -eq $true) "S2: an empty saves folder still needs a save, got $($st3.no_save_todo)"
        $rec = Invoke-Recover 'S2 (recover after first start)'
        # Save import: one plain line, the install's save byte for byte, the install unchanged.
        $imp = Invoke-Mbench 'synthetic S2 (setup import-save)' @('setup', 'import-save')
        Assert-True (@($imp | Where-Object { $_ -ceq 'OK: Copied 1 save file into the benchmark copy. Your own save was not changed.' }).Count -eq 1) "S2: import-save line:`n$($imp -join "`n")"
        Assert-True ((Get-FileHash -LiteralPath (Join-Path $benchCopy 'data\7952987A\saves\slot.sav') -Algorithm SHA256).Hash -eq $synthSaveHash) 'S2: the imported save differs from the install''s'
        Assert-True ((Get-FileHash -LiteralPath (Join-Path $synthData 'saves\slot.sav') -Algorithm SHA256).Hash -eq $synthSaveHash) 'S2: the install''s save changed'
        $st3b = Invoke-Mbench 'synthetic S2 (setup status after import)' @('setup', 'status', '--json') -Json
        Assert-True ($st3b.no_save_todo -eq $false) "S2: no_save_todo should be done after the import, got $($st3b.no_save_todo)"
        $null = Invoke-Refusal 'S2 (import-save again)' @('setup', 'import-save') 'IMPORT_TARGET_HAS_SAVE'
        $rec = Invoke-Recover 'S2 (recover after import)'
        Write-Host 'PASS S2: fresh copy is ready with first-start and save to-dos; import-save copies the save once; recover exits 0 throughout'

        # S3: missing bundle -> plain refusal; install flow when a pinned bundle is staged.
        $missingBundle = Join-Path $root 'no-such-bundle'
        $ref = Invoke-Refusal 'S3 (install with missing bundle)' @('setup', 'install', '--bundle', $missingBundle) 'BUNDLE_MISSING'
        $stNo = Invoke-Mbench 'synthetic S3 (status after refused install)' @('setup', 'status', '--json') -Json
        Assert-True ($stNo.tools.status -eq 'missing') "S3: a refused install must not install tools, got $($stNo.tools.status)"
        Write-Host 'PASS S3a: missing bundle is a plain refusal and installs nothing'
        if ($hasBundle -and -not $SkipInstall) {
            Invoke-InstallFlow 'S3b' $store $pmOut
            Write-Host 'PASS S3b: synthetic profile installed the pinned tools; hashes match the pins'
        } else {
            Write-Host 'SKIP S3b: no complete pinned bundle in the release folder (synthetic mode runs without it).'
        }

        # S4: profile root with spaces, an apostrophe and a non-ASCII character.
        $oddBase = Join-Path $root ("Profil O'Brien Spa ce caf" + [char]0x00E9)
        $la2 = Join-Path $oddBase 'LocalAppData'
        $up2 = Join-Path $oddBase 'UserProfile'
        $ad2 = Join-Path $oddBase 'AppData'
        $hm2 = Join-Path $oddBase 'Home'
        $tp2 = Join-Path $oddBase 'Temp'
        foreach ($d in @($oddBase, $la2, $up2, $ad2, $hm2, $tp2)) {
            [void](New-Item -ItemType Directory -Path $d -ErrorAction Stop)
        }
        $store2 = Join-Path $la2 'mbench'
        $benchCopy2 = Join-Path $store2 'bench-copy'
        $pmOut2 = Join-Path $store2 'presentmon\PresentMon-2.6.1-x64.exe'
        Set-Profile $la2 $up2 $ad2 $hm2 $tp2
        $st4 = Invoke-Mbench 'S4 (setup status)' @('setup', 'status', '--json') -Json
        Assert-True ($st4.first_run -eq $true) 'S4: expected first_run true'
        Assert-True ($st4.config_present -eq $false) 'S4: expected config_present false'
        Assert-True (Same-Path $st4.benchmark_copy.path $benchCopy2) "S4: copy default is not under the odd profile: $($st4.benchmark_copy.path)"
        Assert-True (Same-Path $st4.presentmon.path $pmOut2) "S4: presentmon default is not under the odd profile: $($st4.presentmon.path)"
        $rec = Invoke-Recover 'S4 (recover on clean odd profile)'
        $r = Invoke-Mbench 'S4 (setup make-copy)' @('setup', 'make-copy', '--from', $synthGame)
        Assert-True (Test-Path -LiteralPath (Join-Path $benchCopy2 'mbench-benchcopy.json') -PathType Leaf) 'S4: marker missing under the odd profile'
        Assert-True (Test-Path -LiteralPath (Join-Path $store2 'config.toml') -PathType Leaf) 'S4: setup config was not written under the odd profile'
        $st5 = Invoke-Mbench 'S4 (setup status after copy)' @('setup', 'status', '--json') -Json
        Assert-True ($null -eq $st5.config_error) "S4: config error with an apostrophe/space/non-ASCII path: $($st5.config_error.code)"
        Assert-True ($st5.benchmark_copy.status -eq 'ready') "S4: expected benchmark_copy ready, got $($st5.benchmark_copy.status)"
        Assert-True (Same-Path $st5.benchmark_copy.path $benchCopy2) "S4: copy path mismatch: $($st5.benchmark_copy.path)"
        # make-copy brought the install's save and settings: nothing left to do for the copy.
        Assert-True (@($r | Where-Object { $_ -ceq 'Copied 1 save file into the benchmark copy. Your own save was not changed.' }).Count -eq 1) "S4: make-copy did not import the save:`n$($r -join "`n")"
        Assert-True ((Get-FileHash -LiteralPath (Join-Path $benchCopy2 'data\7952987A\saves\slot.sav') -Algorithm SHA256).Hash -eq $synthSaveHash) 'S4: the imported save differs from the install''s'
        Assert-True ($st5.first_start_todo -eq $false) "S4: expected first_start_todo false after the save import, got $($st5.first_start_todo)"
        Assert-True ($st5.no_save_todo -eq $false) "S4: expected no_save_todo false after the save import, got $($st5.no_save_todo)"
        $rec = Invoke-Recover 'S4 (recover after copy)'
        Write-Host 'PASS S4: profile root with spaces, apostrophe and non-ASCII works for status, copy (with its save) and recover'

        # S5: persisted scan-roots.txt finds a stub portable runner (never launched).
        Set-Profile $la $up $ad $hm $tp
        $customRoot = Join-Path $root 'custom-root'
        $runnerDir = Join-Path $customRoot 'VODKA Stub'
        [void](New-Item -ItemType Directory -Path (Join-Path $runnerDir 'data') -Force -ErrorAction Stop)
        $sleeper = Join-Path $app 'mbench-sleeper.exe'
        $runnerExe = Join-Path $runnerDir 'vodka.exe'
        if (Test-Path -LiteralPath $sleeper -PathType Leaf) {
            Copy-Item -LiteralPath $sleeper -Destination $runnerExe -ErrorAction Stop
        } else {
            [System.IO.File]::WriteAllBytes($runnerExe, [byte[]](0x4D, 0x5A, 0x90, 0x00))
        }
        [System.IO.File]::WriteAllBytes((Join-Path $runnerDir 'vodka-portable.txt'), (New-Object byte[] 0))
        [void](New-Item -ItemType Directory -Path $store -Force -ErrorAction Stop)
        $utf8 = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText((Join-Path $store 'scan-roots.txt'), ($customRoot + "`n"), $utf8)
        $detRaw = Invoke-MbenchRaw -CliArgs @('setup', 'detect', '--json')
        Assert-True ($detRaw.Code -eq 0) "S5: setup detect failed (exit $($detRaw.Code)):`n$($detRaw.Text)"
        $detObjs = @()
        foreach ($ln in $detRaw.Lines) {
            if ($ln.TrimStart().StartsWith('{')) {
                try { $detObjs += ($ln | ConvertFrom-Json) } catch { }
            }
        }
        $runnerHit = @($detObjs | Where-Object { $_.role -eq 'runner' -and $_.runner_exe -and (Same-Path $_.runner_exe $runnerExe) })
        Assert-True ($runnerHit.Count -ge 1) "S5: persisted scan root did not surface the stub runner:`n$($detRaw.Text)"
        $st6 = Invoke-Mbench 'S5 (setup status with stub runner)' @('setup', 'status', '--json') -Json
        $rtHit = @($st6.runtime.runtimes | Where-Object { $_.exe -and (Same-Path $_.exe $runnerExe) })
        Assert-True ($rtHit.Count -ge 1) "S5: setup status did not list the stub runner as a runtime: $($st6.runtime | ConvertTo-Json -Depth 4 -Compress)"
        Write-Host 'PASS S5: persisted scan roots find a stub portable runner (not launched)'

        # --- S6 (S-TESTER, PLAN-TRUST contract + revision 2) begin --------------------------------
        # A foreign package: not the developer's pinned copy (its own dxgi.dll, larp.exe and inis),
        # the supported game build (a PE title stand-in carrying pin.rs VH_KNOWN_BUILD), in a fresh
        # profile. The game folder starts without the title, so make-copy cannot record (the state a
        # tester is in when the game folder was not ready); then the gate must say COPY_RECORD_MISSING.
        $vhKnownBuild = [uint32]1794606036   # = crates\mbench-vicehook\src\pin.rs VH_KNOWN_BUILD
        $s6 = Join-Path $root 's6'
        $la6 = Join-Path $s6 'LocalAppData'; $up6 = Join-Path $s6 'UserProfile'; $ad6 = Join-Path $s6 'AppData'; $hm6 = Join-Path $s6 'Home'; $tp6 = Join-Path $s6 'Temp'
        foreach ($d in @($s6, $la6, $up6, $ad6, $hm6, $tp6)) { [void](New-Item -ItemType Directory -Path $d -Force -ErrorAction Stop) }
        $store6 = Join-Path $la6 'mbench'
        $copy6 = Join-Path $store6 'bench-copy'
        $fGame = Join-Path $s6 'foreign\Game'
        $fPkg = Join-Path $s6 'foreign\Larp'
        [void](New-Item -ItemType Directory -Path $fGame -Force -ErrorAction Stop)
        [void](New-Item -ItemType Directory -Path (Join-Path $fPkg 'bin') -Force -ErrorAction Stop)
        $ascii = New-Object System.Text.ASCIIEncoding
        [System.IO.File]::WriteAllBytes((Join-Path $fPkg 'bin\larp.exe'), $ascii.GetBytes('a foreign larp.exe build'))
        [System.IO.File]::WriteAllBytes((Join-Path $fPkg 'bin\dxgi.dll'), $ascii.GetBytes('a foreign dxgi.dll build'))
        [System.IO.File]::WriteAllBytes((Join-Path $fPkg 'bin\fakenvapi.dll'), $ascii.GetBytes('fakenvapi'))
        [System.IO.File]::WriteAllBytes((Join-Path $fPkg 'bin\OptiScaler.ini'), $ascii.GetBytes("[Upscalers]`r`nDx12Upscaler=fsr31`r`n[Plugins]`r`nLoadAsiPlugins=false`r`n[Hotfix]`r`nCheckForUpdate=false`r`n"))
        [System.IO.File]::WriteAllBytes((Join-Path $fPkg 'bin\fakenvapi.ini'), $ascii.GetBytes("[fakenvapi]`r`nenable_logs=1`r`n"))
        [System.IO.File]::WriteAllText((Join-Path $fPkg 'BUILD.txt'), "LarpCity v9.9.9 - Windows AMD [Foreign]`n")
        [System.IO.File]::WriteAllText((Join-Path $fPkg 'game-dir.txt'), ($fGame + "`r`n"))
        # The title stand-in: the minimal AMD64 PE32+ image of mbench-testkit vh::game_exe (0x400 header
        # + one 0x200 .data section, characteristics 0x22), with the given TimeDateStamp. Never run.
        function New-PeTitleStandIn([uint32]$Stamp) {
            $b = New-Object byte[] 0x600
            $w16 = { param($o, $v) [BitConverter]::GetBytes([uint16]$v).CopyTo($b, $o) }
            $w32 = { param($o, $v) [BitConverter]::GetBytes([uint32]$v).CopyTo($b, $o) }
            $b[0] = 0x4D; $b[1] = 0x5A; & $w32 0x3C 0x80
            $b[0x80] = 0x50; $b[0x81] = 0x45
            & $w16 0x84 0x8664; & $w16 0x86 1; & $w32 0x88 $Stamp; & $w16 0x94 240; & $w16 0x96 0x22
            & $w16 0x98 0x20B; & $w32 (0x98 + 108) 16
            $sh = 0x98 + 240
            $ascii.GetBytes('.data').CopyTo($b, $sh)
            & $w32 ($sh + 8) 0x200; & $w32 ($sh + 12) 0x1000; & $w32 ($sh + 16) 0x200; & $w32 ($sh + 20) 0x400
            return , $b
        }
        $exe6 = Join-Path $app 'mbench.exe'
        # `vh state` (read-only): stdout only, parsed whole; its exit code is not an input (as run-test.ps1).
        function Get-S6State([string[]]$Extra) {
            $o = & $exe6 @(@('vh', 'state', '--package', $copy6) + $Extra + @('--json')) 2>$null
            $t = ($o | Out-String).Trim()
            try { return ($t | ConvertFrom-Json) } catch { throw "S6: vh state printed no JSON:`n$t" }
        }
        function Get-S6Gate([string]$Arm) { return Get-S6State @('--arm', $Arm, '--include-private') }
        function Get-S6Prefix($Lines) {
            $m = @($Lines | Where-Object { $_ -cmatch '^runtime record: [0-9a-f]{12}$' })
            if ($m.Count -ne 1) { throw "S6: record-copy printed no single digest line:`n$($Lines -join "`n")" }
            return $m[0].Substring(16)
        }
        Set-Profile $la6 $up6 $ad6 $hm6 $tp6
        $mc = Invoke-Mbench 'S6 (setup make-copy, foreign package)' @('setup', 'make-copy', '--from', $fPkg)
        # First start: a fresh copy has no saves yet, so make-copy's note names COPY_NOT_STARTED (not a run leftover).
        Assert-True (@($mc | Where-Object { $_ -like 'note: the runtime is recorded after the first start (COPY_NOT_STARTED)*' }).Count -eq 1) "S6: make-copy of a never-started copy should say COPY_NOT_STARTED:`n$($mc -join "`n")"
        $null = Invoke-Refusal 'S6 (record-copy before the first start)' @('setup', 'record-copy') 'COPY_NOT_STARTED'
        # The first start's two files (what `mbench setup first-start` waits for), then the title is still missing.
        [void](New-Item -ItemType Directory -Path (Join-Path $copy6 'data\7952987A\saves') -Force -ErrorAction Stop)
        [System.IO.File]::WriteAllText((Join-Path $copy6 'data\7952987A\settings.ini'), "[picture]`r`n")
        $null = Invoke-Refusal 'S6 (record-copy without the title)' @('setup', 'record-copy') 'RECORD_GAME_DIR_MISSING'
        [System.IO.File]::WriteAllBytes((Join-Path $fGame 'game_scarlett_master.exe'), (New-PeTitleStandIn $vhKnownBuild))
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'ARM_GATE_REFUSED') -and ($g.arm_gate.trust_tier -ceq 'none') -and ($g.arm_gate.copy_record -ceq 'MISSING')) "S6: before recording, expected a refusal with copy_record MISSING: $($g.arm_gate | ConvertTo-Json -Compress)"
        Assert-True (@($g.arm_gate.record_codes)[0] -ceq 'COPY_RECORD_MISSING') "S6: expected COPY_RECORD_MISSING, got $(@($g.arm_gate.record_codes) -join ',')"
        Assert-True ($g.build -ceq 'BUILD_KNOWN') "S6: the PE title stand-in did not read as the known build: $($g.build)"
        Write-Host 'PASS S6a: a foreign copy is refused COPY_RECORD_MISSING before recording (path A refuses, tier none)'
        # Record (no consent), then a wrong code, then the shown code.
        $rc = Invoke-Mbench 'S6 (setup record-copy)' @('setup', 'record-copy')
        $prefix = Get-S6Prefix $rc
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'ARM_GATE_REFUSED') -and ($g.arm_gate.copy_record -ceq 'NO_CONSENT') -and (@($g.arm_gate.record_codes)[0] -ceq 'COPY_CONSENT_MISSING')) "S6: recorded without consent must refuse COPY_CONSENT_MISSING: $($g.arm_gate | ConvertTo-Json -Compress)"
        $wrong = if ($prefix.StartsWith('0')) { '111111111111' } else { '000000000000' }
        $null = Invoke-Refusal 'S6 (record-copy with a wrong code)' @('setup', 'record-copy', '--accept', $wrong) 'COPY_CONSENT_PREFIX'
        $null = Invoke-Refusal 'S6 (record-copy with an upper-case code)' @('setup', 'record-copy', '--accept', $prefix.ToUpperInvariant()) 'COPY_CONSENT_PREFIX'
        Assert-True ((Get-S6Gate 'none').arm_gate.copy_record -ceq 'NO_CONSENT') 'S6: a refused code must leave no consent'
        $acc = Invoke-Mbench 'S6 (setup record-copy --accept)' @('setup', 'record-copy', '--accept', $prefix)
        Assert-True ((Get-S6Prefix $acc) -ceq $prefix) 'S6: accept printed another digest'
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'PROCEED') -and ($g.arm_gate.trust_tier -ceq 'recorded') -and ($g.arm_gate.copy_record -ceq 'MATCH') -and ($g.arm_gate.record_digest12 -ceq $prefix)) "S6: after consent expected PROCEED, tier recorded, MATCH, digest $prefix : $($g.arm_gate | ConvertTo-Json -Compress)"
        $gd = Get-S6Gate 'director'
        Assert-True (($gd.arm_gate.result -ceq 'PROCEED') -and ($gd.arm_gate.trust_tier -ceq 'recorded')) "S6: arm director should run recorded: $($gd.arm_gate | ConvertTo-Json -Compress)"
        $gs = Get-S6Gate 'sweep'
        Assert-True (($gs.arm_gate.result -ceq 'ARM_GATE_REFUSED') -and ($gs.arm_gate.trust_tier -ceq 'none')) "S6: arm sweep must never run recorded: $($gs.arm_gate | ConvertTo-Json -Compress)"
        Write-Host "PASS S6b: record-copy, a wrong code refused, --accept $prefix; the gate reports tier recorded (sweep stays refused)"
        # The tool's own decisions (run-test.ps1, unchanged text) over this real output.
        $rtText = [System.IO.File]::ReadAllText((Join-Path $app 'tools\run-test.ps1'))
        $rtAst = [System.Management.Automation.Language.Parser]::ParseInput($rtText, [ref]$null, [ref]$null)
        foreach ($fn in @('Format-VhGateValue', 'Get-VhArmGate', 'Get-VhLaunchTrustDecision')) {
            $def = $rtAst.Find({ param($x) $x -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $x.Name -ceq $fn }, $false)
            Assert-True ($null -ne $def) "S6: run-test.ps1 has no function $fn"
            . ([scriptblock]::Create($def.Extent.Text))
        }
        $lt = Get-VhLaunchTrustDecision -State $g -ExpectedArm 'none' -TitleFull ([string]$g.private.title_path) -PriorTier ''
        Assert-True ($lt -ceq 'PROCEED') "S6: launch trust over the real recorded state: $lt"
        $bb = Get-S6State @('--bin-baseline', (Join-Path $store6 'vicehook\bin-baseline.json'))
        Assert-True ($bb.bin_baseline -ceq 'BIN_BASELINE_MISSING') "S6: expected no global baseline, got $($bb.bin_baseline)"
        Assert-True ((Get-VhArmGate -State $bb -Phase 'preflight' -Tier 'recorded') -ceq 'PROCEED') 'S6: arm gate (tier recorded, no global baseline) did not PROCEED'
        Assert-True ((Get-VhArmGate -State $bb -Phase 'preflight' -Tier 'none').StartsWith('REFUSE: bin baseline')) 'S6: tier none without a global baseline must refuse as before'
        Write-Host 'PASS S6c: run-test.ps1 launch trust and arm gate PROCEED on the real recorded state'
        # First launch: the runtime writes bin\fakenvapi.log (a compiled mutable name); the record holds.
        [System.IO.File]::WriteAllText((Join-Path $copy6 'bin\fakenvapi.log'), "first launch`n")
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'PROCEED') -and ($g.arm_gate.copy_record -ceq 'MATCH')) "S6: the log a first launch writes must not change the record: $($g.arm_gate | ConvertTo-Json -Compress)"
        # Any other change: COPY_RECORD_CHANGED, named in the private diff; record-copy shows it and
        # replaces nothing without the new code; the old code is refused; the new code re-records.
        [System.IO.File]::WriteAllBytes((Join-Path $copy6 'bin\dxgi.dll'), $ascii.GetBytes('an updated dxgi.dll build'))
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'ARM_GATE_REFUSED') -and ($g.arm_gate.copy_record -ceq 'CHANGED') -and (@($g.arm_gate.record_codes)[0] -ceq 'COPY_RECORD_CHANGED')) "S6: a changed file must give COPY_RECORD_CHANGED: $($g.arm_gate | ConvertTo-Json -Compress)"
        Assert-True ((@($g.private.copy_record_diff) -join '|') -ceq 'changed: dxgi.dll') "S6: the diff should name dxgi.dll once: $(@($g.private.copy_record_diff) -join ', ')"
        $ra = Invoke-Mbench 'S6 (record-copy after a change)' @('setup', 'record-copy')
        $prefix2 = Get-S6Prefix $ra
        Assert-True (($prefix2 -cne $prefix) -and (@($ra | Where-Object { $_.Trim() -ceq 'changed: dxgi.dll' }).Count -eq 1)) "S6: record-copy should show the new code and the change:`n$($ra -join "`n")"
        Assert-True ((Get-S6Gate 'none').arm_gate.copy_record -ceq 'CHANGED') 'S6: record-copy without --accept must not replace the record'
        $null = Invoke-Refusal 'S6 (the old code after a change)' @('setup', 'record-copy', '--accept', $prefix) 'COPY_CONSENT_PREFIX'
        $null = Invoke-Mbench 'S6 (record-copy --accept, record again)' @('setup', 'record-copy', '--accept', $prefix2)
        $g = Get-S6Gate 'none'
        Assert-True (($g.arm_gate.result -ceq 'PROCEED') -and ($g.arm_gate.trust_tier -ceq 'recorded') -and ($g.arm_gate.record_digest12 -ceq $prefix2)) "S6: record-again with the new code should run recorded: $($g.arm_gate | ConvertTo-Json -Compress)"
        Write-Host 'PASS S6d: a first-launch log keeps the record; a changed file gives COPY_RECORD_CHANGED; record-again needs the new code'
        # --- S6 end ------------------------------------------------------------------------------
        # --- S7 (S-GENERIC G8) begin --------------------------------------------------------------
        # A renamed-engine package of the larp family: bin\vespera.exe (a synthetic x64 console PE header plus
        # the five stem markers and the slot names; never run), no BUILD.txt, a bin\mfg folder that make-copy
        # must leave out. make-copy -> record-copy -> --accept -> the gate reports tier recorded, launch_facts
        # inferred, engine_exe vespera.exe. (The stub pack run of an inferred copy is covered by the Rust
        # director_run generic_run_* tests; the v1 record path is S6 above.)
        $s7 = Join-Path $root 's7'
        $la7 = Join-Path $s7 'LocalAppData'; $up7 = Join-Path $s7 'UserProfile'; $ad7 = Join-Path $s7 'AppData'; $hm7 = Join-Path $s7 'Home'; $tp7 = Join-Path $s7 'Temp'
        foreach ($d in @($s7, $la7, $up7, $ad7, $hm7, $tp7)) { [void](New-Item -ItemType Directory -Path $d -Force -ErrorAction Stop) }
        $copy7 = Join-Path (Join-Path $la7 'mbench') 'bench-copy'
        $gGame = Join-Path $s7 'fork\Game'
        $gPkg = Join-Path $s7 'fork\Vespera'
        foreach ($d in @($gGame, (Join-Path $gPkg 'bin\mfg'))) { [void](New-Item -ItemType Directory -Path $d -Force -ErrorAction Stop) }
        $eng = New-Object byte[] 0x400
        $eng[0] = 0x4D; $eng[1] = 0x5A
        [BitConverter]::GetBytes([uint32]0x40).CopyTo($eng, 0x3C)
        $eng[0x40] = 0x50; $eng[0x41] = 0x45
        [BitConverter]::GetBytes([uint16]0x8664).CopyTo($eng, 0x44)
        [BitConverter]::GetBytes([uint16]240).CopyTo($eng, 0x54)
        [BitConverter]::GetBytes([uint16]0x22).CopyTo($eng, 0x56)
        [BitConverter]::GetBytes([uint16]0x20B).CopyTo($eng, 0x58)
        [BitConverter]::GetBytes([uint16]3).CopyTo($eng, 0x58 + 68)
        [BitConverter]::GetBytes([uint32]16).CopyTo($eng, 0x58 + 108)
        $mk = $ascii.GetBytes("`0crates\larp-gpu\src\rt.rs`0apps\larp\src\mods.rs`0set LARP_CACHE_DIR and LARP_DATA_DIRlarp`0LARP_NO_MODSLARP_INPUT_SCRIPTLARP_DATA_DIRLARP_CACHE_DIRLARP_FRAME_RATE`0LARP_DLSS_PATHLARP_FSR_PATHLARP_DS_TRIGGERSLARP_PROMPTSLARP_TRAINER`0")
        [System.IO.File]::WriteAllBytes((Join-Path $gPkg 'bin\vespera.exe'), [byte[]]($eng + $mk))
        [System.IO.File]::WriteAllBytes((Join-Path $gPkg 'bin\dxgi.dll'), $ascii.GetBytes('a fork dxgi.dll build'))
        [System.IO.File]::WriteAllBytes((Join-Path $gPkg 'bin\OptiScaler.ini'), $ascii.GetBytes("[Upscalers]`r`nDx12Upscaler=fsr31`r`n[Plugins]`r`nLoadAsiPlugins=false`r`n"))
        [System.IO.File]::WriteAllBytes((Join-Path $gPkg 'bin\mfg\framegen.dll'), $ascii.GetBytes('frame generation'))
        [System.IO.File]::WriteAllText((Join-Path $gPkg 'game-dir.txt'), ($gGame + "`r`n"))
        [System.IO.File]::WriteAllBytes((Join-Path $gGame 'game_scarlett_master.exe'), (New-PeTitleStandIn $vhKnownBuild))
        function Get-S7Gate([string]$Arm) {
            $o = & $exe6 @('vh', 'state', '--package', $copy7, '--arm', $Arm, '--include-private', '--json') 2>$null
            $t = ($o | Out-String).Trim()
            try { return ($t | ConvertFrom-Json) } catch { throw "S7: vh state printed no JSON:`n$t" }
        }
        Set-Profile $la7 $up7 $ad7 $hm7 $tp7
        $mc7 = Invoke-Mbench 'S7 (setup make-copy, renamed-engine package)' @('setup', 'make-copy', '--from', $gPkg)
        Assert-True (@($mc7 | Where-Object { $_ -like 'note: bin\mfg was left out*' }).Count -eq 1) "S7: make-copy should say bin\mfg was left out:`n$($mc7 -join "`n")"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $copy7 'bin\mfg'))) 'S7: bin\mfg was copied'
        Assert-True (Test-Path -LiteralPath (Join-Path $gPkg 'bin\mfg\framegen.dll')) 'S7: the source package was changed'
        $g7 = Get-S7Gate 'none'
        Assert-True (($g7.arm_gate.result -ceq 'ARM_GATE_REFUSED') -and ($g7.arm_gate.trust_tier -ceq 'none')) "S7: before consent the gate must refuse: $($g7.arm_gate | ConvertTo-Json -Compress)"
        # S-GENERIC order: make-copy -> record -> accept -> first start -> (record again only if the first start
        # changed recorded files) -> run. make-copy already recorded the never-started copy (no COPY_NOT_STARTED).
        Assert-True (@($mc7 | Where-Object { $_ -like 'note: the runtime is recorded after the first start*' }).Count -eq 0) "S7: a generic copy is recorded before its first start:`n$($mc7 -join "`n")"
        $st7 = Invoke-Mbench 'S7 (setup status before accept)' @('setup', 'status')
        Assert-True (@($st7 | Where-Object { $_ -ceq 'first start: to do (after the runtime is recorded and accepted)' }).Count -eq 1) "S7: status should hold the first start until the record is accepted:`n$($st7 -join "`n")"
        Assert-True (@($st7 | Where-Object { $_ -like 'runtime record: not accepted. Next: record and accept*' }).Count -eq 1) "S7: status should name the record step:`n$($st7 -join "`n")"
        # The first start refuses before anything starts while the record is not accepted (no tool, no launch).
        # mbench setup first-start refuses to run elevated (ELEVATED) before anything else; on such a host
        # (GitHub's runner) that refusal is what is verified, as for recover. No tool, no launch either way.
        $fs7Code = $(if ($elevated) { 'ELEVATED' } else { 'COPY_CONSENT_MISSING' })
        $fs7 = Invoke-Refusal 'S7 (first-start before accept)' @('setup', 'first-start') $fs7Code
        if ($elevated) { Write-Host 'SKIP S7 (first-start before accept) body: the host token is elevated; the ELEVATED refusal was verified.' }
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $copy7 'data\7952987A\saves'))) 'S7: a refused first start made files'
        $rc7 = Invoke-Mbench 'S7 (setup record-copy)' @('setup', 'record-copy')
        $p7 = Get-S6Prefix $rc7
        $null = Invoke-Mbench 'S7 (setup record-copy --accept)' @('setup', 'record-copy', '--accept', $p7)
        $st7 = Invoke-Mbench 'S7 (setup status after accept)' @('setup', 'status')
        Assert-True (@($st7 | Where-Object { $_ -ceq 'runtime record: recorded and accepted. Next: the first start (mbench setup first-start)' }).Count -eq 1) "S7: status should name the first start next:`n$($st7 -join "`n")"
        # The launch itself (generic block, RealWatch, stub tool) is the Rust first_start generic_* tests; the
        # synthetic exe is never started. Here the game-made files stand in for a first start.
        [void](New-Item -ItemType Directory -Path (Join-Path $copy7 'data\7952987A\saves') -Force -ErrorAction Stop)
        [System.IO.File]::WriteAllText((Join-Path $copy7 'data\7952987A\settings.ini'), "[picture]`r`n")
        if ($elevated) {
            $null = Invoke-Refusal 'S7 (first-start on a started copy)' @('setup', 'first-start') 'ELEVATED'
            Write-Host 'SKIP S7 (first-start on a started copy) body: the host token is elevated; the ELEVATED refusal was verified.'
        } else {
            $fs7 = Invoke-Mbench 'S7 (first-start on a started copy: nothing started)' @('setup', 'first-start')
            Assert-True (@($fs7 | Where-Object { $_ -like 'OK: The first start is already done*' }).Count -eq 1) "S7: a started copy is never started again:`n$($fs7 -join "`n")"
        }
        $st7 = Invoke-Mbench 'S7 (setup status after the first start)' @('setup', 'status')
        Assert-True (@($st7 | Where-Object { $_ -ceq 'runtime record: recorded and accepted' }).Count -eq 1) "S7: the game's own files leave the record unchanged:`n$($st7 -join "`n")"
        foreach ($arm in @('none', 'director')) {
            $g7 = Get-S7Gate $arm
            Assert-True (($g7.arm_gate.result -ceq 'PROCEED') -and ($g7.arm_gate.trust_tier -ceq 'recorded') -and ($g7.arm_gate.copy_record -ceq 'MATCH') -and ($g7.arm_gate.launch_facts -ceq 'inferred') -and ($g7.arm_gate.engine_exe -ceq 'vespera.exe') -and ($g7.arm_gate.record_digest12 -ceq $p7)) "S7: arm $arm expected PROCEED, recorded, inferred, vespera.exe: $($g7.arm_gate | ConvertTo-Json -Compress)"
        }
        $g7s = Get-S7Gate 'sweep'
        Assert-True ($g7s.arm_gate.result -ceq 'ARM_GATE_REFUSED') "S7: arm sweep must never run an inferred copy: $($g7s.arm_gate | ConvertTo-Json -Compress)"
        [System.IO.File]::WriteAllText((Join-Path $copy7 'bin\shader.bin'), 'written by the engine')
        $st7 = Invoke-Mbench 'S7 (setup status, record changed)' @('setup', 'status')
        Assert-True (@($st7 | Where-Object { $_ -like 'runtime record: CHANGED*record again and accept*' }).Count -eq 1) "S7: status should say CHANGED and name the step:`n$($st7 -join "`n")"
        $g7c = Get-S7Gate 'director'
        Assert-True ($g7c.arm_gate.result -ceq 'ARM_GATE_REFUSED') "S7: nothing proceeds on a CHANGED record: $($g7c.arm_gate | ConvertTo-Json -Compress)"
        $rc7 = Invoke-Mbench 'S7 (setup record-copy, again)' @('setup', 'record-copy')
        $p7b = Get-S6Prefix $rc7
        $null = Invoke-Mbench 'S7 (setup record-copy --accept, again)' @('setup', 'record-copy', '--accept', $p7b)
        $g7c = Get-S7Gate 'director'
        Assert-True (($g7c.arm_gate.result -ceq 'PROCEED') -and ($g7c.arm_gate.launch_facts -ceq 'inferred')) "S7: recorded again and accepted, the gate proceeds: $($g7c.arm_gate | ConvertTo-Json -Compress)"
        Write-Host "PASS S7: renamed-engine package: bin\mfg left out, record (never started), first-start refused before accept, --accept $p7; the gate reports recorded + inferred (vespera.exe); a changed record is named and recorded again"
        # --- S7 end ------------------------------------------------------------------------------
    }
    if ($PinnedCopy) {
        # Read-only: the developer's pinned copy still reports tier pinned (path A, record not read).
        Set-Profile $la $up $ad $hm $tp
        $o = & (Join-Path $app 'mbench.exe') vh state --package $pinnedFull --arm none --include-private --json 2>$null
        $pj = ($o | Out-String).Trim() | ConvertFrom-Json
        Assert-True (($pj.arm_gate.result -ceq 'PROCEED') -and ($pj.arm_gate.trust_tier -ceq 'pinned') -and ($pj.arm_gate.copy_record -ceq 'NOT_APPLICABLE')) "PinnedCopy: expected PROCEED, tier pinned, NOT_APPLICABLE: $($pj.arm_gate | ConvertTo-Json -Compress)"
        Write-Host 'PASS P1: the pinned copy still reports tier pinned (record not applicable)'
    }
} catch {
    $failure = $_.Exception.Message
} finally {
    Restore-Env
    try { [Console]::OutputEncoding = $savedOutputEncoding } catch { }
    if (-not $Keep) {
        if ($root -and (Test-Path -LiteralPath $root)) {
            try {
                Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction Stop
            } catch {
                $cleanupFailure = $_.Exception.Message
            }
            if (Test-Path -LiteralPath $root) {
                if (-not $cleanupFailure) {
                    $cleanupFailure = "temp folder still exists after removal"
                }
            }
        }
    } else {
        Write-Host "kept: $root"
    }
}

if ($failure) {
    Write-Host "FAILED: $failure"
    if ($cleanupFailure) {
        Write-Host "FAILED: temp folder could not be removed: $root ($cleanupFailure)"
    }
    exit 1
}
if ($cleanupFailure) {
    Write-Host "FAILED: temp folder could not be removed: $root ($cleanupFailure)"
    exit 1
}
Write-Host "OK: clean-profile e2e passed (release folder: $releaseFull)."
exit 0
