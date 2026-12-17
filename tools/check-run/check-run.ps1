# SPDX-License-Identifier: GPL-3.0-or-later
<#
.SYNOPSIS
  Guided ~20 minute check run of Medusa Bench on the TEST COPY. You start it by hand.

.DESCRIPTION
  Steps: (1) mbench recover, (2) a short pack run (v02-drive, probe vs-drive, --spawn) with PresentMon,
  (3) a second run that is stopped with `mbench pack stop` after the first MEASURE_OPEN in the Director log,
  (4) a --my-settings run of the same pack. Then it prints a pass/fail sheet and lists the manual checks.
  Uses the same flags as the full-run-6 wrapper. Writes only to the folder given by -OutDir.
  Refuses to start if the game is running or if it is pointed at the real install.
  See CHECKLIST.md next to this file.
#>
[CmdletBinding()]
param(
  [string]$Mbench     = ('C:\Games\' + 'Larp\benchmark\src\lbench\target\release\mbench.exe'),
  [string]$Packs      = ('C:\Games\' + 'Larp\benchmark\src\lbench\packs'),
  [string]$Pack       = 'v02-drive',
  [string]$PresentMon = ('C:\Games\' + 'Larp\benchmark\tools\presentmon\PresentMon-2.6.1-x64.exe'),
  [string]$RunsRoot   = ('C:\Games\' + 'Larp\benchmark\runs'),
  [string]$OutDir     = (('C:\Games\' + 'Larp\benchmark\runs\check-run-') + (Get-Date -Format 'yyyyMMdd-HHmmss')),
  [int]$StopWaitMinutes = 12
)
$ErrorActionPreference = 'Stop'
$results = New-Object System.Collections.Generic.List[object]
function Add-Check($name, $ok, $detail) { $results.Add([pscustomobject]@{ Check = $name; Result = $(if ($ok) { 'PASS' } else { 'FAIL' }); Detail = $detail }) }
function Add-Skip($name, $detail) { $results.Add([pscustomobject]@{ Check = $name; Result = 'SKIP'; Detail = $detail }) }

# --- refusals -------------------------------------------------------------------------------
if (Get-Process -Name 'larp' -ErrorAction SilentlyContinue) { throw 'Larp.exe is already running. Close the game first; this script will not start over a running game.' }
if (-not (Test-Path $Mbench)) { throw "mbench.exe not found: $Mbench" }
if (-not (Test-Path (Join-Path $Packs $Pack))) { throw "Pack folder not found: $(Join-Path $Packs $Pack)" }
if (-not (Test-Path $PresentMon)) { throw "PresentMon not found: $PresentMon" }
foreach ($p in @($Mbench, $Packs, $OutDir)) { if ($p -match '(?i)\\Larp\\main(\\|$)') { throw "Refusing: '$p' points into the real install (main)." } }
$env:MBENCH_PRESENTMON = $PresentMon
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$started = Get-Date
$packPath = Join-Path $Packs $Pack
# Same flags as full-run-6.sh for the drive part.
$common = @('pack','run','--pack',$packPath,'--max-launches','1','--max-wall-minutes','30','--profile','series-x','--resolution','1440p','--presentmon')
$driveArgs = @('--probe','vs-drive','--spawn')

Write-Host "Check run started $started. Output: $OutDir" -ForegroundColor Cyan
Write-Host 'Do not touch the game window with the mouse during the runs. Stay near the PC for step 3.' -ForegroundColor Yellow
Read-Host 'Press Enter to begin (Ctrl+C to abort)' | Out-Null

function Newest-RunFolder($since) {
  Get-ChildItem -Path $RunsRoot -Recurse -Directory -Filter 'director-*' -Depth 3 -ErrorAction SilentlyContinue |
    Where-Object { $_.LastWriteTime -ge $since } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
}
function Run-Part($tag, $extra) {
  $con = Join-Path $OutDir "$tag.console.txt"
  Write-Host "[$tag] running (about 5 min)..." -ForegroundColor Cyan
  $t0 = Get-Date
  & $Mbench @common @driveArgs @extra *> $con
  $code = $LASTEXITCODE
  Start-Sleep -Seconds 2
  return [pscustomobject]@{ Tag = $tag; Console = $con; Exit = $code; Start = $t0; Folder = (Newest-RunFolder $t0) }
}

# --- 1. recover -----------------------------------------------------------------------------
Write-Host '[1/4] mbench recover' -ForegroundColor Cyan
$recCon = Join-Path $OutDir 'recover.console.txt'
& $Mbench recover *> $recCon
Add-Check 'recover exits cleanly' ($LASTEXITCODE -eq 0) "exit=$LASTEXITCODE (see recover.console.txt)"
$saveSnapshot = $null

# --- 2. normal run --------------------------------------------------------------------------
Write-Host '[2/4] normal pack run' -ForegroundColor Cyan
$a = Run-Part 'a-normal' @()
$aText = if (Test-Path $a.Console) { Get-Content $a.Console -Raw } else { '' }
Add-Check 'normal run finished VALID' (($a.Exit -eq 0) -and ($aText -match 'pack run: VALID')) "exit=$($a.Exit)"
Add-Check 'MBENCH SCORE line printed' ($aText -match 'MBENCH SCORE') (($aText -split "`n" | Where-Object { $_ -match 'MBENCH SCORE' } | Select-Object -First 1))
$aDir = $null
if ($a.Folder) { $aDir = $a.Folder.FullName }
$aDirLog = if ($aDir) { Join-Path $aDir 'vh\lbench-director.log' } else { $null }
if ($aDirLog -and (Test-Path $aDirLog)) {
  $crowd = @(Select-String -Path $aDirLog -Pattern ' CROWD ' | ForEach-Object { $_.Line })
  Add-Check 'CROWD lines present' ($crowd.Count -ge 1) "$($crowd.Count) line(s)"
  # sane: peds=min/med/max vehicles=min/med/max samples>0, bad small, median within min..max
  $sane = $crowd.Count -ge 1
  $why = @()
  foreach ($l in $crowd) {
    if ($l -match 'peds=(\d+)/(\d+)/(\d+) vehicles=(\d+)/(\d+)/(\d+) samples=(\d+) bad=(\d+)') {
      $v = $Matches[1..8] | ForEach-Object { [int]$_ }
      $ok = ($v[0] -le $v[1]) -and ($v[1] -le $v[2]) -and ($v[3] -le $v[4]) -and ($v[4] -le $v[5]) -and ($v[6] -gt 0) -and ($v[7] -le ($v[6] / 4)) -and ($v[2] -lt 500) -and ($v[5] -lt 500)
      if (-not $ok) { $sane = $false; $why += $l }
    } else { $sane = $false; $why += "unparsed: $l" }
  }
  Add-Check 'CROWD lines sane (min<=median<=max, samples>0, bad<=25%)' $sane $(if ($why) { $why -join ' | ' } else { ($crowd | Select-Object -First 1) })
} else { Add-Check 'CROWD lines present' $false 'no vh\lbench-director.log in the new run folder' }

# --- 3. stop run ----------------------------------------------------------------------------
Write-Host '[3/4] run that is stopped mid-run (script sends the stop request)' -ForegroundColor Cyan
$stopCon = Join-Path $OutDir 'b-stop.console.txt'
$t0 = Get-Date
$proc = Start-Process -FilePath $Mbench -ArgumentList ($common + $driveArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) `
  -RedirectStandardOutput $stopCon -RedirectStandardError (Join-Path $OutDir 'b-stop.err.txt') -PassThru -WindowStyle Hidden
$stopSent = $false
$deadline = (Get-Date).AddMinutes($StopWaitMinutes)
$candidates = @("$env:TEMP\ViceHook\lbench-director.log", "$env:LOCALAPPDATA\mbench\vicehook\lbench-director.log", "$env:LOCALAPPDATA\mbench\director\lbench-director.log")
while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
  Start-Sleep -Seconds 3
  foreach ($c in $candidates) {
    if ((Test-Path $c) -and ((Get-Item $c).LastWriteTime -ge $t0) -and (Select-String -Path $c -Pattern ' MEASURE_OPEN' -Quiet)) {
      Start-Sleep -Seconds 5   # let the window get going
      & $Mbench pack stop *> (Join-Path $OutDir 'pack-stop.console.txt')
      $stopSent = $true; Write-Host "  stop requested (first MEASURE_OPEN seen in $c)" -ForegroundColor Green; break
    }
  }
  if ($stopSent) { break }
}
if (-not $stopSent -and -not $proc.HasExited) {
  Write-Host '  Could not find the live Director log. Watch the run; when the overlay shows Measuring, press Enter here to send the stop.' -ForegroundColor Yellow
  Read-Host 'Enter = send stop now' | Out-Null
  & $Mbench pack stop *> (Join-Path $OutDir 'pack-stop.console.txt'); $stopSent = $true
}
if (-not $proc.WaitForExit($StopWaitMinutes * 60000)) { Add-Check 'stopped run ended' $false "still running after $StopWaitMinutes min; close it by hand, then run mbench recover"; try { $proc.Kill() } catch {} }
Start-Sleep -Seconds 2
$bText = if (Test-Path $stopCon) { Get-Content $stopCon -Raw } else { '' }
$bFolder = Newest-RunFolder $t0
Add-Check 'stop request was sent after MEASURE_OPEN' $stopSent 'timed by the script'
$bLog = if ($bFolder) { Join-Path $bFolder.FullName 'vh\lbench-director.log' } else { $null }
$bJsonl = if ($bFolder) { Join-Path $bFolder.FullName 'lbench.log.jsonl' } else { $null }
$stoppedSeen = ($bText -match 'RUN_STOPPED') -or ($bJsonl -and (Test-Path $bJsonl) -and (Select-String -Path $bJsonl -Pattern 'RUN_STOPPED' -Quiet))
Add-Check 'RUN_STOPPED reported' $stoppedSeen 'console or lbench.log.jsonl'
$bRec = if ($bFolder) { Join-Path $bFolder.FullName 'pack-run.json' } else { $null }
if ($bRec -and (Test-Path $bRec)) {
  $r = Get-Content $bRec -Raw | ConvertFrom-Json
  Add-Check 'record: saves_restored = true' ($r.saves_restored -eq $true) "saves_restored=$($r.saves_restored)"
  Add-Check 'record: stopped_early = true (partial run)' ($r.stopped_early -eq $true) "stopped_early=$($r.stopped_early)"
} else { Add-Check 'record: saves_restored / stopped_early' $false 'no pack-run.json found for the stopped run' }
& $Mbench recover *> (Join-Path $OutDir 'recover-after-stop.console.txt')
Add-Check 'recover after stop reports nothing left to do' ($LASTEXITCODE -eq 0) "exit=$LASTEXITCODE"
if (Get-Process -Name 'larp' -ErrorAction SilentlyContinue) { Add-Check 'game closed after stop' $false 'Larp.exe still running' } else { Add-Check 'game closed after stop' $true '' }

# --- 4. my settings run ---------------------------------------------------------------------
Write-Host '[4/4] --my-settings run' -ForegroundColor Cyan
$c = Run-Part 'c-mysettings' @('--my-settings')
$cText = if (Test-Path $c.Console) { Get-Content $c.Console -Raw } else { '' }
Add-Check 'my-settings run finished' ($c.Exit -eq 0) "exit=$($c.Exit)"
$cRec = if ($c.Folder) { Join-Path $c.Folder.FullName 'pack-run.json' } else { $null }
if ($cRec -and (Test-Path $cRec)) {
  $r = Get-Content $cRec -Raw | ConvertFrom-Json
  Add-Check 'personal tag in record (personal = true, preset my-settings)' (($r.personal -eq $true) -and ($r.preset -eq 'my-settings')) "personal=$($r.personal) preset=$($r.preset)"
} else { Add-Check 'personal tag in record' $false 'no pack-run.json' }
Add-Check 'personal tag on the card text' ($cText -match '(?i)my.settings|personal') 'console output mentions my settings / personal'

# --- 5. data and logs -----------------------------------------------------------------------
$data = Join-Path $env:LOCALAPPDATA 'mbench'
Add-Check 'data folder %LOCALAPPDATA%\mbench exists with content' ((Test-Path $data) -and @(Get-ChildItem $data -Recurse -File -ErrorAction SilentlyContinue).Count -gt 0) $data
Add-Check 'no new data written to old %LOCALAPPDATA%\lbench' (-not (Get-ChildItem (Join-Path $env:LOCALAPPDATA 'lbench') -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -ge $started })) 'nothing in lbench modified since start'
$folders = @($a.Folder, $bFolder, $c.Folder) | Where-Object { $_ }
$jsonl = @($folders | Where-Object { Test-Path (Join-Path $_.FullName 'lbench.log.jsonl') })
Add-Check 'lbench.log.jsonl in every run folder' ($jsonl.Count -eq 3) "$($jsonl.Count) of 3 run folders"
$osev = @($folders | Where-Object { Test-Path (Join-Path $_.FullName 'os-events.json') })
Add-Check 'os-events.json in every run folder' ($osev.Count -eq 3) "$($osev.Count) of 3 run folders"
Add-Check 'three distinct run folders found' (@($folders | Select-Object -Unique).Count -eq 3) "found $(@($folders).Count)"

# --- sheet ----------------------------------------------------------------------------------
$sheet = $results | Format-Table -AutoSize -Wrap | Out-String
$manual = @'
MANUAL CHECKS (look at the screen / launcher; tick on paper or in CHECKLIST.md)
  [ ] Taskbar button showed progress during runs (green/normal while running, cleared at the end)
  [ ] Launcher window opened at the same position and size as last time (move it, close it, reopen)
  [ ] Overlay showed a stage and a percent during the runs; clicking did not matter
  [ ] Stopped run: the card says partial / stopped, not a score for the missing scenes
  [ ] Card for the my-settings run shows the personal tag, not a preset name
  [ ] The game was closed and the normal launcher still starts it (saves look right)
'@
$out = Join-Path $OutDir 'check-sheet.txt'
$fails = @($results | Where-Object Result -eq 'FAIL').Count
$text = "Medusa Bench check run, $started`nOutput: $OutDir`n`n$sheet`n$($results.Count - $fails) ok/skipped, $fails FAIL`n`n$manual"
$text | Set-Content -Path $out -Encoding UTF8
Write-Host $text
Write-Host "Sheet saved: $out" -ForegroundColor Cyan
if ($fails) { exit 1 }
