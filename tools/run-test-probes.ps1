# In-memory probes of tools\run-test.ps1 (PLAN-S6 R1-19, R1-24). Parses run-test.ps1 with
# [System.Management.Automation.Language.Parser]::ParseFile, defines only the named top-level functions
# in this scope (run-test.ps1's own top-level code never runs) and feeds them canned inputs.
# Writes no file. Runs no game and no mbench; the one behavioral launch-args row starts only
# powershell.exe (Windows PowerShell 5.1) and a harmless `cmd.exe /c exit 0`.
#
#   run-test-probes.ps1               canned tables + static checks; exit 0 when every row passes and every
#                                     harness-negative row is reported as a failure, else 1
#   run-test-probes.ps1 -BinDirCheck  R1-24 A2 on the real <test root>\bin: prints PROCEED or REFUSE, exit 0/1
param([switch]$BinDirCheck)
$ErrorActionPreference = 'Stop'

$target = Join-Path $PSScriptRoot 'run-test.ps1'
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($target, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -ne 0) { Write-Host "run-test.ps1: $($parseErrors.Count) parse errors"; exit 2 }

# Pure decision functions: no command calls except other pure functions, no file/process/env types.
$pure = @('Get-VhElevationDecision', 'Get-VhStartupDecision', 'Format-VhGateValue', 'Get-VhArmGate', 'Get-VhPathChain',
    'Get-VhBinDirDecision', 'Get-VhScriptPathDecision', 'Get-VhExtraEnvDecision', 'Get-VhPlannedEnv',
    'Get-VhModsAclDecision', 'Get-VhConsoleEvent',
    'Get-SweepIdDecision', 'Get-SweepArmGateDecision', 'Get-SweepExtraEnvDecision', 'Get-SweepArmedDecision', 'Get-SweepOutputDecision',
    'Get-VhLaunchTrustDecision', 'Get-VhArmedExtraEnvDecision',
    'Get-DirectorArgsDecision', 'Get-DirectorPlanPathDecision', 'Get-DirectorPlanDecision', 'Get-DirectorLeftoverDecision', 'Get-DirectorEnvDecision',
    'Get-OverheadArgsDecision',
    'Get-VhShadowFolderDecision', 'Get-VhShadowRootDecision',
    'Get-VhLarpFixtureDecision', 'Get-VhLarpRunningDecision', 'Get-DirectorEndLineDecision', 'Get-DirectorSoakEndDecision', 'Get-DirectorGoDecision',
    'Get-VhInputScriptLines', 'Get-VhInputScriptLastTap', 'Test-VhInputScriptReplaceable',
    'Get-PresetValues', 'Get-PresetPathDecision', 'Set-PresetSettingsText', 'Get-PresetEnvDecision', 'Get-ConsoleDecision',
    'Get-BenchConfigPath', 'Get-BenchRootsDecision', 'Get-BenchMarkerDecision',
    'Get-RuntimeExeDecision', 'Get-RuntimeModsVerdict', 'Get-RuntimeStagedDecision', 'Get-NormPath', 'Test-PathUnderOrEqual', 'Test-PathOverlap',
    'Get-RunnerCacheDecision', 'Get-RunnerCacheAclWarning', 'Get-GoFocusOwnerDecision', 'Get-GoFocusGateDecision',
    'Get-FirstStartArgsDecision', 'Get-FirstStartWaitDecision', 'Get-FirstStartPrepDecision',
    'Get-OptiPresetDecision', 'Get-LoaderAttrState', 'Get-RuntimeLoaderRootDecision', 'Get-MbenchExeDecision')
$gatherers = @('Get-FirstStartCacheCount', 'Get-VhPathAttrs', 'Get-VhBinDirAttrs', 'Read-SharedText', 'Copy-LogFileShared', 'Copy-LogFolderShared')
$p0Fns = @('Get-LaunchProfileDecision', 'Get-LaunchProfileFromJson', 'Get-LaunchDefaultProfile', 'Get-LaunchArgsFromTemplate')
# S-RUN: the pins parser (deterministic; uses ConvertFrom-Json, so outside the pure list) and the pins gatherer.
$srunFns = @('ConvertFrom-RuntimePinsBytes', 'Get-RuntimeExePins')

$text0 = [IO.File]::ReadAllText($target)
$top = @{}
foreach ($st in $ast.EndBlock.Statements) {
    if ($st -is [System.Management.Automation.Language.FunctionDefinitionAst]) { $top[$st.Name] = $st }
}
$load = if ($BinDirCheck) { @('Get-VhPathChain', 'Get-VhBinDirDecision') + $gatherers } else { @($pure) + @($gatherers) + @($p0Fns) + @($srunFns) }
foreach ($n in $load) {
    if (-not $top.ContainsKey($n)) { Write-Host "run-test.ps1 has no top-level function $n"; exit 2 }
    . ([scriptblock]::Create($top[$n].Extent.Text))
}

# $here: a test fixture package root used by the Path/A2 checks below; run-test.ps1 itself takes $here
# from the setup-file decision (install wizard W0), checked below.
$hereAst = $ast.EndBlock.Statements | Where-Object {
    $_ -is [System.Management.Automation.Language.AssignmentStatementAst] -and
    $_.Left.Extent.Text -ceq '$here' -and
    $_.Right.Extent.Text -ceq '$benchDec.Bench'
} | Select-Object -First 1
if (-not $hereAst) { Write-Host 'run-test.ps1: $here is not taken from the bench root decision'; exit 2 }
$here = ('C:\Games\' + 'Larp\test\Larp')

if ($BinDirCheck) {
    $d = Get-VhBinDirDecision -Attrs (Get-VhBinDirAttrs -Root $here)
    Write-Host $d
    if ($d -ceq 'PROCEED') { exit 0 } else { exit 1 }
}

$script:fail = 0
$script:pass = 0
$script:negCaught = 0
$script:negMissed = 0
function Test-Row {
    param([string]$Table, [string]$Row, $Got, $Want, [switch]$HarnessNegative)
    $ok = ($Got -is [string]) -and ($Want -is [string]) -and ($Got -ceq $Want)
    if ($HarnessNegative) {
        if ($ok) { $script:negMissed++; Write-Host ("HARNESS-NEGATIVE NOT CAUGHT {0} {1}: got {2}, deliberately wrong expectation {3}" -f $Table, $Row, $Got, $Want) }
        else { $script:negCaught++; Write-Host ("harness-negative caught  {0} {1}: got {2}, deliberately wrong expectation {3} -> reported as FAIL" -f $Table, $Row, $Got, $Want) }
        return
    }
    if ($ok) { $script:pass++; Write-Host ("pass {0} {1}: {2}" -f $Table, $Row, $Got) }
    else { $script:fail++; Write-Host ("FAIL {0} {1}: got {2}, want {3}" -f $Table, $Row, $Got, $Want) }
}
function Get-Verdict { param([string]$s) if ($s.StartsWith('REFUSE')) { 'REFUSE' } else { $s } }

# --- R1-19: Get-VhStartupDecision ------------------------------------------------------------------
$su = @(
    @{ r = '1'; m = $false; s = 'CLEAN'; t = $false; l = $false; o = $true; p = $true; want = 'PROCEED' }
    @{ r = '2 planted marker'; m = $true; s = 'CLEAN'; t = $false; l = $false; o = $true; p = $true; want = 'PLAN_REPORT_EXIT' }
    @{ r = '3 stand-in INSTALLED'; m = $false; s = 'INSTALLED'; t = $false; l = $false; o = $true; p = $true; want = 'PLAN_REPORT_EXIT' }
    @{ r = '4 TEMP ViceHook'; m = $false; s = 'CLEAN'; t = $true; l = $false; o = $true; p = $true; want = 'PLAN_REPORT_EXIT' }
    @{ r = '5 FOREIGN plan'; m = $false; s = 'FOREIGN'; t = $false; l = $false; o = $true; p = $true; want = 'PLAN_REPORT_EXIT' }
    @{ r = '6'; m = $false; s = 'CLEAN'; t = $false; l = $false; o = $true; p = $false; want = 'PROCEED' }
    @{ r = '7'; m = $true; s = 'INSTALLED'; t = $false; l = $false; o = $true; p = $false; want = 'RECOVER' }
    @{ r = '8 larp running'; m = $true; s = 'INSTALLED'; t = $false; l = $true; o = $true; p = $false; want = 'REFUSE' }
    @{ r = '9 FOREIGN real'; m = $false; s = 'FOREIGN'; t = $false; l = $false; o = $true; p = $false; want = 'REFUSE' }
)
foreach ($c in $su) {
    $got = Get-VhStartupDecision -MarkerPresent $c.m -VhState $c.s -TempViceHookPresent $c.t -LarpRunning $c.l -OtherFoldersEmpty $c.o -PlanOnly $c.p
    Test-Row -Table 'startup' -Row $c.r -Got $got -Want $c.want
}
$got = Get-VhStartupDecision -MarkerPresent $false -VhState 'INSTALLED' -TempViceHookPresent $false -LarpRunning $false -OtherFoldersEmpty $true -PlanOnly $true
Test-Row -Table 'startup' -Row '3 (expects PROCEED)' -Got $got -Want 'PROCEED' -HarnessNegative

# --- I-1 (0.1.1 security check): Get-MbenchExeDecision, the three-shape rule for the mbench.exe this script runs ----
foreach ($c in @(
    @{ r = 'no Cargo.toml (release app folder or flat 0.1.0)'; t = $null; want = 'BESIDE' }
    @{ r = 'empty Cargo.toml'; t = ''; want = 'BESIDE' }
    @{ r = 'package only'; t = "[package]`nname = `"x`"`n"; want = 'BESIDE' }
    @{ r = 'commented header'; t = "# [workspace]`n"; want = 'BESIDE' }
    @{ r = 'workspace.dependencies only'; t = "[workspace.dependencies]`n"; want = 'BESIDE' }
    @{ r = 'header inside a value'; t = "x = `"[workspace]`"`n"; want = 'BESIDE' }
    @{ r = 'upper case header'; t = "[WORKSPACE]`n"; want = 'BESIDE' }
    @{ r = 'workspace header'; t = "[workspace]`nmembers = []`n"; want = 'CHECKOUT' }
    @{ r = 'indented header with comment'; t = "  [workspace]   # members`n"; want = 'CHECKOUT' }
    @{ r = 'CRLF after a package'; t = "[package]`r`nname = `"x`"`r`n`r`n[workspace]`r`n"; want = 'CHECKOUT' }
)) { Test-Row -Table 'I-1 mbench exe' -Row $c.r -Got (Get-MbenchExeDecision -CargoTomlText $c.t) -Want $c.want }
$wsCargo = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\Cargo.toml'))
Test-Row -Table 'I-1 mbench exe' -Row 'this checkout is a checkout' -Got (Get-MbenchExeDecision -CargoTomlText $wsCargo) -Want 'CHECKOUT'
Test-Row -Table 'I-1 mbench exe' -Row 'no Cargo.toml (expects CHECKOUT)' -Got (Get-MbenchExeDecision -CargoTomlText $null) -Want 'CHECKOUT' -HarnessNegative
$mbAssign = @($ast.EndBlock.Statements | Where-Object { $_ -isnot [System.Management.Automation.Language.FunctionDefinitionAst] -and $_.Extent.Text -match '^\$mbench(Rel)? = ' })
Test-Row -Table 'I-1 mbench exe' -Row 'static: $mbench comes only from the decision (beside tools\ or the checkout build), no target\release fallback' -Got ([string](($mbAssign.Count -eq 2) -and $mbAssign[0].Extent.Text.Contains("(Get-MbenchExeDecision -CargoTomlText `$mbenchManifestText) -ceq 'CHECKOUT'") -and $mbAssign[1].Extent.Text.Contains('Join-Path $PSScriptRoot $mbenchRel') -and (([regex]::Matches($text0, '''\.\.\\target\\release\\mbench\.exe''')).Count -eq 1))) -Want 'True'

# --- R1-4: Get-VhElevationDecision -----------------------------------------------------------------
Test-Row -Table 'elevation' -Row 'canned elevated' -Got (Get-VhElevationDecision -IsAdmin $true) -Want 'REFUSE'
Test-Row -Table 'elevation' -Row 'canned unelevated' -Got (Get-VhElevationDecision -IsAdmin $false) -Want 'PROCEED'

# --- R1-24 A1/B: Get-VhArmGate ---------------------------------------------------------------------
function New-StateObject {
    param([hashtable]$Change, [string[]]$Remove = @())
    $h = [ordered]@{
        schema = 'lbench-vh-state/1'; verdict = 'CLEAN'; build = 'BUILD_KNOWN'; bin_baseline = 'BIN_BASELINE_MATCH'
        flags = @('FOREIGN_LOADER'); foreign_loaders = @([pscustomobject]@{ what = 'bin_proxy'; name = 'dxgi.dll' })
    }
    foreach ($k in $Change.Keys) { $h[$k] = $Change[$k] }
    foreach ($k in $Remove) { $h.Remove($k) }
    return [pscustomobject]$h
}
$gate = @(
    @{ r = 'G1 MATCH'; o = (New-StateObject @{}); want = 'PROCEED' }
    @{ r = 'G2 MISMATCH'; o = (New-StateObject @{ bin_baseline = 'BIN_BASELINE_MISMATCH' }); want = 'REFUSE' }
    @{ r = 'G3 MISSING'; o = (New-StateObject @{ bin_baseline = 'BIN_BASELINE_MISSING' }); want = 'REFUSE' }
    @{ r = 'G4 INVALID'; o = (New-StateObject @{ bin_baseline = 'BIN_BASELINE_INVALID' }); want = 'REFUSE' }
    @{ r = 'G5 NOT_CHECKED'; o = (New-StateObject @{ bin_baseline = 'NOT_CHECKED' }); want = 'REFUSE' }
    @{ r = 'G6 field absent'; o = (New-StateObject @{} -Remove @('bin_baseline')); want = 'REFUSE' }
    @{ r = 'G7 null'; o = (New-StateObject @{ bin_baseline = $null }); want = 'REFUSE' }
    @{ r = 'G8 lower case'; o = (New-StateObject @{ bin_baseline = 'bin_baseline_match' }); want = 'REFUSE' }
    @{ r = 'G9 trailing space'; o = (New-StateObject @{ bin_baseline = 'BIN_BASELINE_MATCH ' }); want = 'REFUSE' }
    @{ r = 'G10 mfg_folder'; o = (New-StateObject @{ foreign_loaders = @([pscustomobject]@{ what = 'bin_proxy'; name = 'dxgi.dll' }, [pscustomobject]@{ what = 'mfg_folder'; name = 'localappdata_larp_mfg' }) }); want = 'REFUSE' }
    @{ r = 'G11 what=other'; o = (New-StateObject @{ foreign_loaders = @([pscustomobject]@{ what = 'other'; name = 'x' }) }); want = 'REFUSE' }
    @{ r = 'G12 foreign_loaders absent'; o = (New-StateObject @{} -Remove @('foreign_loaders')); want = 'REFUSE' }
    # Extra fail-closed rows.
    @{ r = 'X1 bin_baseline array'; o = (New-StateObject @{ bin_baseline = @('BIN_BASELINE_MATCH') }); want = 'REFUSE' }
    @{ r = 'X2 foreign_loaders not array'; o = (New-StateObject @{ foreign_loaders = 'bin_proxy' }); want = 'REFUSE' }
    @{ r = 'X3 verdict FOREIGN'; o = (New-StateObject @{ verdict = 'FOREIGN' }); want = 'REFUSE' }
    @{ r = 'X4 BUILD_UNKNOWN'; o = (New-StateObject @{ build = 'BUILD_UNKNOWN' }); want = 'REFUSE' }
    @{ r = 'X5 no loaders'; o = (New-StateObject @{ foreign_loaders = @() }); want = 'PROCEED' }
    @{ r = 'X6 null object'; o = $null; want = 'REFUSE' }
)
foreach ($c in $gate) { Test-Row -Table 'arm gate (preflight)' -Row $c.r -Got (Get-Verdict (Get-VhArmGate -State $c.o -Phase 'preflight')) -Want $c.want }
$g10 = Get-VhArmGate -State $gate[9].o -Phase 'preflight'
Test-Row -Table 'arm gate (preflight)' -Row 'G10 message' -Got $g10 -Want 'REFUSE: mfg folder localappdata_larp_mfg'
Test-Row -Table 'arm gate (prelaunch)' -Row 'INSTALLED' -Got (Get-VhArmGate -State (New-StateObject @{ verdict = 'INSTALLED' }) -Phase 'prelaunch') -Want 'PROCEED'
Test-Row -Table 'arm gate (prelaunch)' -Row 'CLEAN at prelaunch' -Got (Get-Verdict (Get-VhArmGate -State (New-StateObject @{}) -Phase 'prelaunch')) -Want 'REFUSE'
Test-Row -Table 'arm gate (prelaunch)' -Row 'INSTALLED + NOT_CHECKED' -Got (Get-Verdict (Get-VhArmGate -State (New-StateObject @{ verdict = 'INSTALLED'; bin_baseline = 'NOT_CHECKED' }) -Phase 'prelaunch')) -Want 'REFUSE'
Test-Row -Table 'arm gate' -Row 'unknown phase' -Got (Get-Verdict (Get-VhArmGate -State (New-StateObject @{}) -Phase 'Preflight')) -Want 'REFUSE'
# Parsed JSON (the real input shape), both a passing and a refusing document.
$json = '{"schema":"lbench-vh-state/1","verdict":"CLEAN","folders":[],"flags":["FOREIGN_LOADER"],"foreign_loaders":[{"what":"bin_proxy","name":"dxgi.dll"}],"build":"BUILD_KNOWN","bin_baseline":"BIN_BASELINE_MATCH"}'
Test-Row -Table 'arm gate (json)' -Row 'MATCH, one bin_proxy' -Got (Get-VhArmGate -State ($json | ConvertFrom-Json) -Phase 'preflight') -Want 'PROCEED'
Test-Row -Table 'arm gate (json)' -Row 'mfg_folder' -Got (Get-VhArmGate -State (($json -replace 'bin_proxy', 'mfg_folder' -replace 'dxgi.dll', 'root_mfg') | ConvertFrom-Json) -Phase 'preflight') -Want 'REFUSE: mfg folder root_mfg'
Test-Row -Table 'arm gate' -Row 'G5 (expects PROCEED)' -Got (Get-Verdict (Get-VhArmGate -State $gate[4].o -Phase 'preflight')) -Want 'PROCEED' -HarnessNegative

# --- R1-24 A2: Get-VhBinDirDecision ------------------------------------------------------------------
$bd = @(
    @{ r = 'all plain folders'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x10); want = 'PROCEED' }
    @{ r = 'bin junction 0x410'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x410); want = 'REFUSE' }
    @{ r = 'ancestor junction 0x410'; a = @(0x16, 0x10, 0x410, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'bin offline 0x1010'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x1010); want = 'REFUSE' }
    @{ r = 'bin missing'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, $null); want = 'REFUSE' }
    @{ r = 'bin is a file 0x20'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x20); want = 'REFUSE' }
    @{ r = 'recall on open 0x40010'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x40010); want = 'REFUSE' }
    @{ r = 'recall on data 0x400010'; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x400010); want = 'REFUSE' }
    @{ r = 'empty list'; a = @(); want = 'REFUSE' }
)
foreach ($c in $bd) { Test-Row -Table 'bin dir' -Row $c.r -Got (Get-VhBinDirDecision -Attrs $c.a) -Want $c.want }
Test-Row -Table 'bin dir' -Row 'bin junction (expects PROCEED)' -Got (Get-VhBinDirDecision -Attrs $bd[1].a) -Want 'PROCEED' -HarnessNegative

# --- R1-16: Get-VhModsAclDecision ----------------------------------------------------------------------
$u = 'S-1-5-21-1000000000-2000000000-3000000000-1001'
function New-Rule { param([string]$Sid, [bool]$Inh = $false, [string]$Rights = 'FullControl') [pscustomobject]@{ Sid = $Sid; Type = 'Allow'; Rights = $Rights; Inherited = $Inh } }
$aclRows = @(
    @{ r = 'protected 2-ACE'; a = [pscustomobject]@{ AreAccessRulesProtected = $true; OwnerSid = $u; Rules = @((New-Rule $u), (New-Rule 'S-1-5-18')) }; want = 'PROCEED' }
    @{ r = 'inherited ACL'; a = [pscustomobject]@{ AreAccessRulesProtected = $false; OwnerSid = $u; Rules = @((New-Rule $u $true), (New-Rule 'S-1-5-18' $true)) }; want = 'REFUSE' }
    @{ r = 'extra Authenticated Users ACE'; a = [pscustomobject]@{ AreAccessRulesProtected = $true; OwnerSid = $u; Rules = @((New-Rule $u), (New-Rule 'S-1-5-18'), (New-Rule 'S-1-5-11' $false 'Modify, Synchronize')) }; want = 'REFUSE' }
    @{ r = 'foreign owner'; a = [pscustomobject]@{ AreAccessRulesProtected = $true; OwnerSid = 'S-1-5-32-544'; Rules = @((New-Rule $u), (New-Rule 'S-1-5-18')) }; want = 'REFUSE' }
    @{ r = 'AU instead of SYSTEM'; a = [pscustomobject]@{ AreAccessRulesProtected = $true; OwnerSid = $u; Rules = @((New-Rule $u), (New-Rule 'S-1-5-11')) }; want = 'REFUSE' }
    @{ r = 'SYSTEM read only'; a = [pscustomobject]@{ AreAccessRulesProtected = $true; OwnerSid = $u; Rules = @((New-Rule $u), (New-Rule 'S-1-5-18' $false 'ReadAndExecute, Synchronize')) }; want = 'REFUSE' }
)
foreach ($c in $aclRows) { Test-Row -Table 'mods DACL' -Row $c.r -Got (Get-Verdict (Get-VhModsAclDecision -Acl $c.a -UserSid $u)) -Want $c.want }

# --- R1-10: Get-VhScriptPathDecision -------------------------------------------------------------------
$sd = 'D:\LA\lbench\vicehook\scripts'
$fa = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x20)
$sp = @(
    @{ r = 'x10-c1.run in the folder'; p = "$sd\x10-c1.run"; a = $fa; x = $false; want = 'PROCEED' }
    @{ r = 'restore name as restore'; p = "$sd\x10-c1.restore.run"; a = $fa; x = $true; want = 'PROCEED' }
    @{ r = 'restore file as -ConsoleScript'; p = "$sd\x10-c1.restore.run"; a = $fa; x = $false; want = 'REFUSE' }
    @{ r = 'outside the folder'; p = 'C:\Games\x10-c1.run'; a = $fa; x = $false; want = 'REFUSE' }
    @{ r = 'sibling prefix folder'; p = "$sd-evil\x10-c1.run"; a = $fa; x = $false; want = 'REFUSE' }
    @{ r = 'sub folder'; p = "$sd\sub\x10-c1.run"; a = $fa; x = $false; want = 'REFUSE' }
    @{ r = 'reparse on the path'; p = "$sd\x10-c1.run"; a = @(0x16, 0x10, 0x410, 0x10, 0x10, 0x20); x = $false; want = 'REFUSE' }
    @{ r = 'file is a link'; p = "$sd\x10-c1.run"; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x420); x = $false; want = 'REFUSE' }
    @{ r = 'missing file'; p = "$sd\x10-c1.run"; a = @(0x16, 0x10, 0x10, 0x10, 0x10, $null); x = $false; want = 'REFUSE' }
    @{ r = 'a folder named .run'; p = "$sd\x10-c1.run"; a = @(0x16, 0x10, 0x10, 0x10, 0x10, 0x10); x = $false; want = 'REFUSE' }
    @{ r = 'upper case name'; p = "$sd\X10-C1.run"; a = $fa; x = $false; want = 'REFUSE' }
)
foreach ($c in $sp) { Test-Row -Table 'script path' -Row $c.r -Got (Get-Verdict (Get-VhScriptPathDecision -FullPath $c.p -ScriptsDir $sd -Attrs $c.a -Restore $c.x)) -Want $c.want }

# --- R1-3: Get-VhExtraEnvDecision and Get-VhPlannedEnv ------------------------------------------------
$ee = @(
    @{ r = 'LARP_NO_MODS'; p = 'LARP_NO_MODS=0'; want = 'REFUSE' }
    @{ r = 'LARP_MFG_UNLOCKER'; p = 'LARP_MFG_UNLOCKER=1'; want = 'REFUSE' }
    @{ r = 'LARP_MFG_UNLOCKER_DLL'; p = 'LARP_MFG_UNLOCKER_DLL=x.dll'; want = 'REFUSE' }
    @{ r = 'LARP_HOST_NAME'; p = 'LARP_HOST_NAME=x'; want = 'REFUSE' }
    @{ r = 'LARP_FG_BACKEND'; p = 'LARP_FG_BACKEND=x'; want = 'REFUSE' }
    @{ r = 'lower-case larp_no_mods'; p = 'larp_no_mods=0'; want = 'REFUSE' }
    @{ r = 'bad value'; p = 'LARP_X=a b'; want = 'REFUSE' }
    @{ r = 'not LARP_'; p = 'PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_BVH_FENCES=1'; p = 'LARP_BVH_FENCES=1'; want = 'PROCEED' }
)
foreach ($c in $ee) { Test-Row -Table 'ExtraEnv' -Row $c.r -Got (Get-Verdict (Get-VhExtraEnvDecision -Pair $c.p)) -Want $c.want }
$pe = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @('LARP_BVH_FENCES=1') -ViceHook $false
$keys = @($pe.Keys)
Test-Row -Table 'planned env' -Row 'default: last key' -Got $keys[$keys.Count - 1] -Want 'LARP_NO_MODS'
Test-Row -Table 'planned env' -Row 'default: LARP_NO_MODS value' -Got $pe['LARP_NO_MODS'] -Want '1'
Test-Row -Table 'planned env' -Row 'default: extra applied' -Got $pe['LARP_BVH_FENCES'] -Want '1'
$pv = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true
Test-Row -Table 'planned env' -Row 'ViceHook: no LARP_NO_MODS' -Got ([string]$pv.Contains('LARP_NO_MODS')) -Want 'False'

# --- V1-1 SECV11-4 (A8): ExtraEnv refusals on every path; the sweep path ------------------------------
$ev = @(
    @{ r = 'LARP_CACHE_DIR'; p = 'LARP_CACHE_DIR=x'; want = 'REFUSE' }
    @{ r = 'LARP_X_PATH'; p = 'LARP_X_PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_INPUT_SCRIPT'; p = 'LARP_INPUT_SCRIPT=x'; want = 'REFUSE' }
    @{ r = 'value ..'; p = 'LARP_X=..'; want = 'REFUSE' }
    @{ r = 'value .x'; p = 'LARP_X=.x'; want = 'REFUSE' }
    @{ r = 'LARP_FRAME_RATE=120 without -SweepId'; p = 'LARP_FRAME_RATE=120'; want = 'PROCEED' }
)
foreach ($c in $ev) { Test-Row -Table 'ExtraEnv V1-1' -Row $c.r -Got (Get-Verdict (Get-VhExtraEnvDecision -Pair $c.p)) -Want $c.want }
$bn = @((Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $false).Keys)
Test-Row -Table 'sweep ExtraEnv' -Row 'LARP_FRAME_RATE=120 with -SweepId' -Got (Get-Verdict (Get-SweepExtraEnvDecision -Pair 'LARP_FRAME_RATE=120' -BaseNames $bn)) -Want 'REFUSE'
Test-Row -Table 'sweep ExtraEnv' -Row 'LARP_PROMPTS with -SweepId' -Got (Get-Verdict (Get-SweepExtraEnvDecision -Pair 'LARP_PROMPTS=pad' -BaseNames $bn)) -Want 'REFUSE'
Test-Row -Table 'sweep ExtraEnv' -Row 'LARP_NO_MODS with -SweepId' -Got (Get-Verdict (Get-SweepExtraEnvDecision -Pair 'LARP_NO_MODS=0' -BaseNames $bn)) -Want 'REFUSE'
Test-Row -Table 'sweep ExtraEnv' -Row 'LARP_BVH_FENCES=1 with -SweepId' -Got (Get-Verdict (Get-SweepExtraEnvDecision -Pair 'LARP_BVH_FENCES=1' -BaseNames $bn)) -Want 'PROCEED'
$sid = '0123456789abcdef0123456789abcdef'
$sid2 = 'fedcba9876543210fedcba9876543210'
$si = @(
    @{ r = 'well-formed'; s = $sid; want = 'PROCEED' }
    @{ r = 'upper case'; s = '0123456789ABCDEF0123456789ABCDEF'; want = 'REFUSE' }
    @{ r = '31 digits'; s = $sid.Substring(1); want = 'REFUSE' }
    @{ r = 'not hex'; s = '0123456789abcdef0123456789abcdeg'; want = 'REFUSE' }
    @{ r = 'path'; s = '..\x'; want = 'REFUSE' }
)
foreach ($c in $si) { Test-Row -Table 'sweep id' -Row $c.r -Got (Get-Verdict (Get-SweepIdDecision -SweepId $c.s)) -Want $c.want }
$sa = @(
    @{ r = 'no marker'; m = $false; mid = ''; s = ''; want = 'PROCEED' }
    @{ r = 'no marker, sweep (SECV1G-3)'; m = $false; mid = ''; s = $sid; want = 'SWEEP_NOT_ARMED' }
    @{ r = 'marker, no -SweepId'; m = $true; mid = $sid; s = ''; want = 'SWEEP_ARMED_OTHER' }
    @{ r = 'marker, other -SweepId'; m = $true; mid = $sid; s = $sid2; want = 'SWEEP_ARMED_OTHER' }
    @{ r = 'marker, matching -SweepId'; m = $true; mid = $sid; s = $sid; want = 'PROCEED' }
    @{ r = 'unreadable marker'; m = $true; mid = ''; s = $sid; want = 'SWEEP_ARMED_OTHER' }
)
foreach ($c in $sa) { Test-Row -Table 'sweep marker' -Row $c.r -Got (Get-SweepArmedDecision -MarkerPresent $c.m -MarkerRunId $c.mid -SweepId $c.s) -Want $c.want }
Test-Row -Table 'sweep output' -Row 'exists' -Got (Get-SweepOutputDecision -OutExists $true) -Want 'SWEEP_OUTPUT_EXISTS'
Test-Row -Table 'sweep output' -Row 'absent' -Got (Get-SweepOutputDecision -OutExists $false) -Want 'PROCEED'

# --- R1-11 / R1-15: Get-VhConsoleEvent (indices only, never values) ------------------------------------
$ce = @(
    @{ r = 'changed'; l = '[2026-12-11 12:01:00] ViceConsole.run changed: 8 lines'; want = 'changed:8' }
    @{ r = 'result'; l = '[2026-12-11 12:01:00] $12 = -1234.567, 4321.765, 98.123'; want = 'result:12' }
    @{ r = 'fault'; l = '[2026-12-11 12:01:00] SET_CAM_COORD faulted (0xC0000005): wrong arguments?'; want = 'fault' }
    @{ r = 'error'; l = '[2026-12-11 12:01:00] no native or command FOO'; want = 'error' }
    @{ r = 'session'; l = '[2026-12-11 12:00:05] ViceHook console: type help. Calls and results also go to ViceConsole.log.'; want = 'session' }
    @{ r = 'echo'; l = '[2026-12-11 12:01:00] > GET_FRAME_COUNT'; want = 'other' }
    @{ r = 'no stamp'; l = '$12 = 5'; want = 'other' }
)
foreach ($c in $ce) {
    $e = Get-VhConsoleEvent -Line $c.l
    $g = $e.Kind
    if ($e.ContainsKey('N')) { $g = "${g}:$($e.N)" }
    if ($e.ContainsKey('K')) { $g = "${g}:$($e.K)" }
    Test-Row -Table 'console event' -Row $c.r -Got $g -Want $c.want
}
$e = Get-VhConsoleEvent -Line $ce[1].l
$leak = ($e.Values | ForEach-Object { [string]$_ }) -join '|'
Test-Row -Table 'console event' -Row 'result carries no value' -Got ([string]($leak.Contains('1234') -or $leak.Contains('4321') -or $leak.Contains('98.1'))) -Want 'False'

# --- V1-P A8: Get-VhLaunchTrustDecision and Get-VhArmedExtraEnvDecision ----------------------------------
$tt = 'C:\Games\DemoGame\test\Game\game_scarlett_master.exe'
function New-TrustState {
    param([string]$Result = 'PROCEED', $Arm = 'none', [string]$Clause = $null, $Title = $tt, [switch]$NoGate, [switch]$NoPrivate)
    $o = [ordered]@{ verdict = 'CLEAN' }
    # S-TESTER (R3): mbench now always reports trust_tier/copy_record on an arm-gated state; a pinned PROCEED is the shape below.
    if (-not $NoGate) { $o.arm_gate = [pscustomobject]@{ arm = $Arm; result = $Result; failed_clause = $Clause; failed_clauses = @(); trust_tier = $(if ($Result -ceq 'PROCEED') { 'pinned' } else { 'none' }); copy_record = 'NOT_APPLICABLE' } }
    if (-not $NoPrivate) { $o.private = [pscustomobject]@{ package = 'C:\Games\DemoGame\test\Larp'; title_path = $Title } }
    return [pscustomobject]$o
}
$lt = @(
    @{ r = 'full match, none'; st = (New-TrustState); arm = 'none'; want = 'PROCEED' }
    @{ r = 'full match, vicehook'; st = (New-TrustState -Arm 'vicehook'); arm = 'vicehook'; want = 'PROCEED' }
    @{ r = 'title path case differs only'; st = (New-TrustState -Title $tt.ToUpperInvariant()); arm = 'none'; want = 'PROCEED' }
    @{ r = 'NOT_EVALUATED'; st = (New-TrustState -Result 'NOT_EVALUATED' -Arm $null); arm = 'none'; want = 'REFUSE' }
    @{ r = 'ARM_GATE_REFUSED (pins)'; st = (New-TrustState -Result 'ARM_GATE_REFUSED' -Clause 'pins'); arm = 'none'; want = 'REFUSE' }
    @{ r = 'ARM_GATE_REFUSED (d)'; st = (New-TrustState -Result 'ARM_GATE_REFUSED' -Arm 'vicehook' -Clause 'd'); arm = 'vicehook'; want = 'REFUSE' }
    @{ r = 'arm mismatch'; st = (New-TrustState -Arm 'none'); arm = 'vicehook'; want = 'REFUSE' }
    @{ r = 'arm case differs'; st = (New-TrustState -Arm 'None'); arm = 'none'; want = 'REFUSE' }
    @{ r = 'result case differs'; st = (New-TrustState -Result 'proceed'); arm = 'none'; want = 'REFUSE' }
    @{ r = 'arm_gate missing'; st = (New-TrustState -NoGate); arm = 'none'; want = 'REFUSE' }
    @{ r = 'private missing'; st = (New-TrustState -NoPrivate); arm = 'none'; want = 'REFUSE' }
    @{ r = 'title_path null'; st = (New-TrustState -Title $null); arm = 'none'; want = 'REFUSE' }
    @{ r = 'title path mismatch'; st = (New-TrustState -Title 'C:\Games\Other\game_scarlett_master.exe'); arm = 'none'; want = 'REFUSE' }
    @{ r = 'title path not canonical'; st = (New-TrustState -Title 'C:\Games\DemoGame\test\..\test\Game\game_scarlett_master.exe'); arm = 'none'; want = 'REFUSE' }
    @{ r = 'state unreadable'; st = $null; arm = 'none'; want = 'REFUSE' }
)
foreach ($c in $lt) { Test-Row -Table 'launch trust' -Row $c.r -Got (Get-Verdict (Get-VhLaunchTrustDecision -State $c.st -ExpectedArm $c.arm -TitleFull $tt)) -Want $c.want }
$ae = @(
    @{ r = 'LARP_DLSS_PATH'; p = 'LARP_DLSS_PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_FSR_PATH'; p = 'LARP_FSR_PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_DITTOSR_PATH'; p = 'LARP_DITTOSR_PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_SDL_PATH'; p = 'LARP_SDL_PATH=x'; want = 'REFUSE' }
    @{ r = 'LARP_STREAMLINE_DIR'; p = 'LARP_STREAMLINE_DIR=x'; want = 'REFUSE' }
    @{ r = 'LARP_INPUT_SCRIPT'; p = 'LARP_INPUT_SCRIPT=x'; want = 'REFUSE' }
    @{ r = 'lower-case _path name'; p = 'larp_dlss_path=x'; want = 'REFUSE' }
    @{ r = 'LARP_BVH_FENCES=1'; p = 'LARP_BVH_FENCES=1'; want = 'PROCEED' }
)
foreach ($c in $ae) { Test-Row -Table 'armed ExtraEnv' -Row $c.r -Got (Get-Verdict (Get-VhArmedExtraEnvDecision -Pair $c.p)) -Want $c.want }
# Static: both functions are called on the -ViceHook path (inside `if ($ViceHook)`) and never on the
# -SweepId path (inside `if ($SweepId)`).
function Get-IfConditionsAbove {
    param($Node)
    $conds = @()
    for ($a = $Node.Parent; $null -ne $a; $a = $a.Parent) {
        if ($a -is [System.Management.Automation.Language.IfStatementAst]) {
            foreach ($cl in $a.Clauses) {
                $inBody = ($Node.Extent.StartOffset -ge $cl.Item2.Extent.StartOffset) -and ($Node.Extent.EndOffset -le $cl.Item2.Extent.EndOffset)
                if ($inBody) { $conds += $cl.Item1.Extent.Text }
            }
        }
    }
    return $conds
}
# V1-4 (PV14-8): Get-VhLaunchTrustDecision gains the `director` preflight and the `director-installed`
# post-copy calls, both on the -ViceHook path (4 calls, was 2).
foreach ($fn in @(@{ n = 'Get-VhLaunchTrustDecision'; count = 5 }, @{ n = 'Get-VhArmedExtraEnvDecision'; count = 1 })) {
    # V1-1G: the one call inside Get-SweepArmGateDecision (arm 'sweep') is checked by the sweep rows below.
    $sg = $top['Get-SweepArmGateDecision'].Extent
    $calls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq $fn.n -and -not (($x.Extent.StartOffset -ge $sg.StartOffset) -and ($x.Extent.EndOffset -le $sg.EndOffset)) }, $true))
    Test-Row -Table 'static' -Row "$($fn.n) call count" -Got ([string]$calls.Count) -Want ([string]$fn.count)
    $onVh = @($calls | Where-Object { (Get-IfConditionsAbove $_) -ccontains '$ViceHook' }).Count
    $onSweep = @($calls | Where-Object { @(Get-IfConditionsAbove $_ | Where-Object { $_ -match 'SweepId' }).Count -gt 0 }).Count
    # S-GENERIC first-start order: one launch-trust call sits in the generic first start's own clause (no plugin).
    $onFs = @($calls | Where-Object { (Get-IfConditionsAbove $_) -ccontains "`$FirstStart -and ([string]`$launchProfile.runtime_profile -ceq 'generic-larp')" }).Count
    Test-Row -Table 'static' -Row "$($fn.n) called only under if (`$ViceHook) or the generic first start clause" -Got ([string]$onVh + ' ' + [string]$onFs) -Want $(if ($fn.n -ceq 'Get-VhLaunchTrustDecision') { [string]($fn.count - 1) + ' 1' } else { [string]$fn.count + ' 0' })
    Test-Row -Table 'static' -Row "$($fn.n) not on the -SweepId path" -Got ([string]$onSweep) -Want '0'
}
$sweepIf = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.IfStatementAst] -and $x.Clauses[0].Item1.Extent.Text -ceq '$SweepId' }, $true))
Test-Row -Table 'static' -Row 'the -SweepId block names neither V1-P function' -Got ([string](@($sweepIf | Where-Object { $_.Extent.Text -match 'Get-VhLaunchTrustDecision|Get-VhArmedExtraEnvDecision' }).Count)) -Want '0'
Test-Row -Table 'static' -Row 'trust state asks --include-private with --arm' -Got ([string]($top['Get-VhTrustState'].Body.Extent.Text.Contains("'--arm', `$Arm, '--include-private', '--json'"))) -Want 'True'

# --- V1-1G G-A2: the sweep arm gate (pure) and its one call site ------------------------------------------
$sg = @(
    @{ r = 'PROCEED, arm sweep, matching title'; st = (New-TrustState -Arm 'sweep'); want = 'PROCEED' }
    @{ r = 'title case differs only'; st = (New-TrustState -Arm 'sweep' -Title $tt.ToUpperInvariant()); want = 'PROCEED' }
    @{ r = 'NOT_EVALUATED'; st = (New-TrustState -Result 'NOT_EVALUATED' -Arm $null); want = 'ARM_GATE_REFUSED' }
    @{ r = 'ARM_GATE_REFUSED (pins)'; st = (New-TrustState -Result 'ARM_GATE_REFUSED' -Arm 'sweep' -Clause 'pins'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'ARM_GATE_REFUSED (a)'; st = (New-TrustState -Result 'ARM_GATE_REFUSED' -Arm 'sweep' -Clause 'a'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'ARM_GATE_REFUSED (f)'; st = (New-TrustState -Result 'ARM_GATE_REFUSED' -Arm 'sweep' -Clause 'f'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'PROCEED for arm none'; st = (New-TrustState -Arm 'none'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'PROCEED for arm vicehook'; st = (New-TrustState -Arm 'vicehook'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'arm case differs'; st = (New-TrustState -Arm 'Sweep'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'arm_gate missing'; st = (New-TrustState -Arm 'sweep' -NoGate); want = 'ARM_GATE_REFUSED' }
    @{ r = 'private missing'; st = (New-TrustState -Arm 'sweep' -NoPrivate); want = 'ARM_GATE_REFUSED' }
    @{ r = 'title_path null'; st = (New-TrustState -Arm 'sweep' -Title $null); want = 'ARM_GATE_REFUSED' }
    @{ r = 'title path mismatch'; st = (New-TrustState -Arm 'sweep' -Title 'C:\Games\Other\game_scarlett_master.exe'); want = 'ARM_GATE_REFUSED' }
    @{ r = 'state unreadable'; st = $null; want = 'ARM_GATE_REFUSED' }
)
foreach ($c in $sg) {
    $g = Get-SweepArmGateDecision -State $c.st -TitleFull $tt
    if ($g -cne 'PROCEED') { $g = $g.Split(':')[0] }
    Test-Row -Table 'sweep arm gate' -Row $c.r -Got $g -Want $c.want
}
Test-Row -Table 'sweep arm gate' -Row 'refusal keeps the reason' -Got (Get-SweepArmGateDecision -State (New-TrustState -Result 'ARM_GATE_REFUSED' -Arm 'sweep' -Clause 'f') -TitleFull $tt) -Want 'ARM_GATE_REFUSED: arm gate ARM_GATE_REFUSED (failed clause f)'
$sgBody = $top['Get-SweepArmGateDecision'].Body
$sgCalls = @($sgBody.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] }, $true))
Test-Row -Table 'static' -Row 'sweep gate calls only Get-VhLaunchTrustDecision, arm sweep' -Got ([string](($sgCalls.Count -eq 1) -and ($sgCalls[0].GetCommandName() -ceq 'Get-VhLaunchTrustDecision') -and $sgCalls[0].Extent.Text.Contains("-ExpectedArm 'sweep'"))) -Want 'True'
# The one call site: under `if ($SweepId)`, reading Get-VhTrustState -Arm 'sweep'.
$gateCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-SweepArmGateDecision' }, $true))
Test-Row -Table 'static' -Row 'sweep gate: one call site' -Got ([string]$gateCalls.Count) -Want '1'
Test-Row -Table 'static' -Row 'sweep gate call reads vh state --arm sweep' -Got ([string]$gateCalls[0].Extent.Text.Contains("-State (Get-VhTrustState -Arm 'sweep') -TitleFull `$titleFull")) -Want 'True'
Test-Row -Table 'static' -Row 'sweep gate call under if ($SweepId)' -Got ([string]((Get-IfConditionsAbove $gateCalls[0]) -ccontains '$SweepId')) -Want 'True'
# SECV1G-4 AST order: $mbench -> the moved $titleFull lines -> the gate -> -PlanOnly exit -> startup
# check / RECOVER -> first env/menu.txt/marker/output write -> spawn.
$top2 = @($ast.EndBlock.Statements)
function Get-StmtIndex { param([scriptblock]$Pred) for ($i = 0; $i -lt $top2.Count; $i++) { if (($top2[$i] -isnot [System.Management.Automation.Language.FunctionDefinitionAst]) -and (& $Pred $top2[$i])) { return $i } }; return -1 }
$iLb = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('$mbench = ') }
$iGd = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('if ($useRunnerGameDir)') -and $x.Extent.Text.Contains("game_scarlett_master.exe") }
$iTf = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('$titleFull = ') }
$iGate = Get-StmtIndex { param($x) $x.Extent.Text.Contains('Get-SweepArmGateDecision -State') }
$iPlan = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('if ($PlanOnly -and (($sweepArmGate') }
$iStart = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('$startup = Get-VhStartupDecision') }
$iRec = Get-StmtIndex { param($x) $x.Extent.Text.Contains("-ceq 'RECOVER'") }
$iWrite = Get-StmtIndex { param($x) $x.Extent.Text -match 'Set-Content|New-Item|Out-File|Copy-Item|Remove-Item|WriteAllText|WriteAllBytes|SetEnvironmentVariable|\$env:\w+\s*=[^=]' }
$iSpawn = Get-StmtIndex { param($x) $x.Extent.Text -match 'Start-Process|Process\]::Start' }
$order = (0 -le $iLb) -and ($iLb -lt $iGd) -and ($iGd -lt $iTf) -and ($iTf -lt $iGate) -and ($iGate -lt $iPlan) -and ($iPlan -lt $iStart) -and ($iStart -le $iRec) -and ($iRec -le $iWrite) -and ($iWrite -le $iSpawn)
Test-Row -Table 'static' -Row 'SECV1G-4 order: lbench, titleFull, gate, PlanOnly exit, RECOVER, write, spawn' -Got ([string]$order) -Want 'True'
$movedText = @("`$gameDir = (Get-Content (Join-Path `$here 'game-dir.txt') -TotalCount 1).Trim()", "`$title = Join-Path `$gameDir 'game_scarlett_master.exe'", "if (-not (Test-Path -LiteralPath `$title)) { throw `"no game at `$title`" }", "`$titleFull = [IO.Path]::GetFullPath(`$title)")
$movedOk = ($iGd -ge 0) -and ($top2[$iGd].Extent.Text.Contains("if (`$useRunnerGameDir)")) -and $top2[$iGd].Extent.Text.Contains($movedText[0]) -and $top2[$iGd].Extent.Text.Contains($movedText[1]) -and $top2[$iGd].Extent.Text.Contains($movedText[2]) -and ($top2[$iTf].Extent.Text -ceq $movedText[3])
Test-Row -Table 'static' -Row 'SECV1G-4: the title lines appear once, inside the runner-aware game folder resolution' -Got ([string]$movedOk) -Want 'True'
Test-Row -Table 'static' -Row 'no ARM_GATE_UNAVAILABLE in run-test.ps1' -Got ([string]$text0.Contains('ARM_GATE_UNAV' + 'AILABLE')) -Want 'False'
# The -ViceHook path still calls Get-VhLaunchTrustDecision with 'none' / 'vicehook' (unchanged).
# V1-4 (PV14-8): plus 'director' and 'director-installed' (the arm pattern now admits '-').
$vt = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhLaunchTrustDecision' }, $true) | ForEach-Object { if ($_.Extent.Text -match "-ExpectedArm '([a-z-]+)'") { $Matches[1] } })
Test-Row -Table 'static' -Row 'trust calls by arm' -Got (($vt | Sort-Object) -join ',') -Want 'director,director-installed,none,none,sweep,vicehook'

# --- V1-4: the Director arm (SECV14-3, SECV14-11, SECV1-5, SECV1-6, SECV1-14, PV14-1, PV14-8) -----------------
$da = @(
    @{ r = 'no Director, nothing else'; a = @{}; want = 'PROCEED' }
    @{ r = 'Director + ViceHook, no plan (L-D1)'; a = @{ Director = $true; ViceHook = $true }; want = 'PROCEED' }
    @{ r = 'Director + plan + typed values'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('0' * 31 + 'a'); PlanSha256 = ('f' * 64) }; want = 'PROCEED' }
    @{ r = 'Director + ConsoleScript'; a = @{ Director = $true; ViceHook = $true; ConsoleScripts = 1 }; want = 'DIRECTOR_WITH_CONSOLE' }
    @{ r = 'Director + ConsoleScript, no ViceHook'; a = @{ Director = $true; ConsoleScripts = 2 }; want = 'DIRECTOR_WITH_CONSOLE' }
    @{ r = 'Director without ViceHook'; a = @{ Director = $true }; want = 'REFUSE' }
    @{ r = 'Director + SweepId'; a = @{ Director = $true; ViceHook = $true; Sweep = $true }; want = 'REFUSE' }
    @{ r = 'nonce upper case'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('A' * 32); PlanSha256 = ('f' * 64) }; want = 'REFUSE' }
    @{ r = 'nonce 31 hex'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('a' * 31); PlanSha256 = ('f' * 64) }; want = 'REFUSE' }
    @{ r = 'nonce non-hex'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('g' * 32); PlanSha256 = ('f' * 64) }; want = 'REFUSE' }
    @{ r = 'sha 63 hex'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('a' * 32); PlanSha256 = ('f' * 63) }; want = 'REFUSE' }
    @{ r = 'sha with a space'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('a' * 32); PlanSha256 = (' ' + 'f' * 63) }; want = 'REFUSE' }
    @{ r = 'plan without Director'; a = @{ Plan = $true; PlanNonce = ('a' * 32); PlanSha256 = ('f' * 64) }; want = 'REFUSE' }
    @{ r = 'nonce without plan'; a = @{ Director = $true; ViceHook = $true; PlanNonce = ('a' * 32) }; want = 'REFUSE' }
    @{ r = 'OmitEnvNonce without plan'; a = @{ Director = $true; ViceHook = $true; OmitEnvNonce = $true }; want = 'REFUSE' }
    @{ r = 'OmitEnvNonce with plan'; a = @{ Director = $true; ViceHook = $true; Plan = $true; PlanNonce = ('a' * 32); PlanSha256 = ('f' * 64); OmitEnvNonce = $true }; want = 'PROCEED' }
)
foreach ($c in $da) {
    $a = $c.a
    $d = Get-DirectorArgsDecision -Director ([bool]$a.Director) -Plan ([bool]$a.Plan) -PlanNonce ([string]$a.PlanNonce) -PlanSha256 ([string]$a.PlanSha256) -OmitEnvNonce ([bool]$a.OmitEnvNonce) -ViceHook ([bool]$a.ViceHook) -ConsoleScripts ([int]$a.ConsoleScripts) -Sweep ([bool]$a.Sweep)
    Test-Row -Table 'director args' -Row $c.r -Got (Get-Verdict $d) -Want $c.want
}
$pdir = 'C:\Users\u\AppData\Local\lbench\director\plan'
$okAttrs = @(0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x20)
$pp = @(
    @{ r = 'the temp plan'; f = ($pdir + '\.staging-123-0\plan.lbplan'); at = $okAttrs; want = 'PROCEED' }
    @{ r = 'another name'; f = ($pdir + '\.staging-123-0\x.lbplan'); at = $okAttrs; want = 'REFUSE' }
    @{ r = 'not in a staging folder'; f = ($pdir + '\plan.lbplan'); at = $okAttrs; want = 'REFUSE' }
    @{ r = 'outside the plan folder'; f = 'C:\Games\DemoGame\test\Larp\mods\plan.lbplan'; at = $okAttrs; want = 'REFUSE' }
    @{ r = 'nested deeper'; f = ($pdir + '\.staging-1-0\a\plan.lbplan'); at = $okAttrs; want = 'REFUSE' }
    @{ r = 'reparse on the path'; f = ($pdir + '\.staging-1-0\plan.lbplan'); at = @(0x10, 0x10, 0x410, 0x20); want = 'REFUSE' }
    @{ r = 'a folder'; f = ($pdir + '\.staging-1-0\plan.lbplan'); at = @(0x10, 0x10); want = 'REFUSE' }
    @{ r = 'missing component'; f = ($pdir + '\.staging-1-0\plan.lbplan'); at = @(0x10, $null, 0x20); want = 'REFUSE' }
)
foreach ($c in $pp) { Test-Row -Table 'director plan path' -Row $c.r -Got (Get-Verdict (Get-DirectorPlanPathDecision -FullPath $c.f -PlanDir $pdir -Attrs $c.at)) -Want $c.want }
function New-PlanBytes { param([int]$Len = 224, [byte]$NonceByte = 0x5a) $b = New-Object byte[] $Len; $m = [byte[]]@(0x4C, 0x42, 0x50, 0x4C, 0x41, 0x4E, 0, 0); for ($i = 0; $i -lt 8; $i++) { $b[$i] = $m[$i] }; for ($i = 48; $i -lt 64; $i++) { $b[$i] = $NonceByte }; return , $b }
$pb = New-PlanBytes
$pn = '5a' * 16
$psha = 'ab' * 32
$pl = @(
    @{ r = 'digest and nonce match'; b = $pb; s = $psha; want = 'PROCEED' }
    @{ r = 'digest differs'; b = $pb; s = ('cd' * 32); want = 'PLAN_DIGEST' }
    @{ r = 'nonce differs'; b = (New-PlanBytes -NonceByte 0x33); s = $psha; want = 'NONCE_MISMATCH' }
    @{ r = 'too short'; b = (New-PlanBytes -Len 64); s = $psha; want = 'REFUSE' }
    @{ r = 'too long'; b = (New-PlanBytes -Len 131073); s = $psha; want = 'REFUSE' }
    @{ r = 'between old and new cap'; b = (New-PlanBytes -Len 100000); s = $psha; want = 'PROCEED' }
    @{ r = 'bad magic'; b = [byte[]](@(0x4D) + $pb[1..($pb.Length - 1)]); s = $psha; want = 'REFUSE' }
)
foreach ($c in $pl) { Test-Row -Table 'director plan bytes' -Row $c.r -Got (Get-Verdict (Get-DirectorPlanDecision -Bytes $c.b -Sha256 $c.s -PlanNonce $pn -PlanSha256 $psha)) -Want $c.want }
$lo = @(
    @{ r = 'nothing left'; a = @($false, $false, $false, $false); want = 'PROCEED' }
    @{ r = 'plan, no marker'; a = @($false, $true, $false, $false); want = 'PLAN_LEFTOVER' }
    @{ r = 'log, no marker'; a = @($false, $false, $true, $false); want = 'LOG_LEFTOVER' }
    @{ r = 'plan and log, no marker'; a = @($false, $true, $true, $false); want = 'PLAN_LEFTOVER' }
    @{ r = 'asi only, no marker'; a = @($false, $false, $false, $true); want = 'REFUSE' }
    @{ r = 'plan, marker'; a = @($true, $true, $false, $false); want = 'RECOVER' }
    @{ r = 'log, marker'; a = @($true, $false, $true, $false); want = 'RECOVER' }
    @{ r = 'marker only'; a = @($true, $false, $false, $false); want = 'PROCEED' }
)
foreach ($c in $lo) { Test-Row -Table 'director leftovers' -Row $c.r -Got (Get-Verdict (Get-DirectorLeftoverDecision -MarkerPresent $c.a[0] -PlanPresent $c.a[1] -LogPresent $c.a[2] -AsiPresent $c.a[3])) -Want $c.want }
$allowedEnv = @((Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $true).Keys | ForEach-Object { ([string]$_).ToUpperInvariant() }) + @('LBENCH_PLAN_NONCE', 'LBENCH_PLAN_SHA256')
$baseEnv = @((Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $true).Keys)
$de = @(
    @{ r = 'base env + both LBENCH names'; n = ($baseEnv + @('LBENCH_PLAN_NONCE', 'LBENCH_PLAN_SHA256')); want = 'PROCEED' }
    @{ r = 'LARP_HOST_NAME'; n = ($baseEnv + @('LARP_HOST_NAME')); want = 'OFFLINE_CONFIG_REFUSED' }
    @{ r = 'an extra LARP name'; n = ($baseEnv + @('LARP_BVH_FENCES')); want = 'OFFLINE_CONFIG_REFUSED' }
    @{ r = 'a third LBENCH name'; n = ($baseEnv + @('MBENCH_X')); want = 'OFFLINE_CONFIG_REFUSED' }
    @{ r = 'LARP_NO_MODS on a Director run'; n = ($baseEnv + @('LARP_NO_MODS')); want = 'OFFLINE_CONFIG_REFUSED' }
)
foreach ($c in $de) { Test-Row -Table 'director offline env' -Row $c.r -Got ((Get-DirectorEnvDecision -Names $c.n -Allowed $allowedEnv).Split(':')[0]) -Want $c.want }
# PV14-8: the postcopy phase wants PINNED_DIRECTOR; trust for director-installed refuses arm director.
Test-Row -Table 'arm gate (postcopy)' -Row 'PINNED_DIRECTOR' -Got (Get-VhArmGate -State (New-StateObject @{ verdict = 'PINNED_DIRECTOR' }) -Phase 'postcopy') -Want 'PROCEED'
foreach ($v in @('CLEAN', 'INSTALLED', 'FOREIGN')) { Test-Row -Table 'arm gate (postcopy)' -Row $v -Got (Get-Verdict (Get-VhArmGate -State (New-StateObject @{ verdict = $v }) -Phase 'postcopy')) -Want 'REFUSE' }
Test-Row -Table 'arm gate (prelaunch)' -Row 'PINNED_DIRECTOR at prelaunch' -Got (Get-Verdict (Get-VhArmGate -State (New-StateObject @{ verdict = 'PINNED_DIRECTOR' }) -Phase 'prelaunch')) -Want 'REFUSE'
Test-Row -Table 'launch trust' -Row 'director-installed vs arm director' -Got (Get-Verdict (Get-VhLaunchTrustDecision -State (New-TrustState -Arm 'director') -ExpectedArm 'director-installed' -TitleFull $tt)) -Want 'REFUSE'
Test-Row -Table 'launch trust' -Row 'director-installed match' -Got (Get-VhLaunchTrustDecision -State (New-TrustState -Arm 'director-installed') -ExpectedArm 'director-installed' -TitleFull $tt) -Want 'PROCEED'
Test-Row -Table 'launch trust' -Row 'director vs arm none' -Got (Get-Verdict (Get-VhLaunchTrustDecision -State (New-TrustState -Arm 'none') -ExpectedArm 'director' -TitleFull $tt)) -Want 'REFUSE'
# Static: removal and recovery name the three Director names; DIRECTOR_WITH_CONSOLE refuses before any write.
$rem = $top['Invoke-VhRemoval'].Body.Extent.Text
Test-Row -Table 'static' -Row 'Invoke-VhRemoval removes the three Director names' -Got ([string]($rem.Contains("@('lbench-director.asi', 'lbench-director.lbplan', 'lbench-director.log')"))) -Want 'True'
Test-Row -Table 'static' -Row 'Invoke-VhRemoval copies the Director log first' -Got ([string]($rem.IndexOf("Join-Path `$Mods 'lbench-director.log'") -lt $rem.IndexOf("foreach (`$n in @('lbench-director.asi'"))) -Want 'True'
$iDwc = Get-StmtIndex { param($x) $x.Extent.Text.Contains('DIRECTOR_WITH_CONSOLE') }
$iDirW = Get-StmtIndex { param($x) $x.Extent.Text -match 'WriteAllBytes|New-Item|Copy-Item' }
Test-Row -Table 'static' -Row 'DIRECTOR_WITH_CONSOLE before any write' -Got ([string](($iDwc -ge 0) -and ($iDwc -lt $iDirW) -and ($iDwc -lt $iStart))) -Want 'True'
$wipe = @($top2 | Where-Object { $_.Extent.Text.Contains("-like 'LBENCH_*'") -and $_.Extent.Text.Contains("-like 'MBENCH_*'") -and $_.Extent.Text.Contains("Test-VhWipeName -Name ([string]`$k) -Prefixes `$wipePrefixes") -and $_.Extent.Text.Contains('SetEnvironmentVariable([string]$k, $null') })
$wipePrefixStmt = @($top2 | Where-Object { $_.Extent.Text.StartsWith('$wipePrefixes = Get-VhWipePrefixes -LaunchPrefix $launchPrefix -Facts $script:vhLaunchFacts -EngineExe $script:vhEngineExe') })
Test-Row -Table 'static' -Row 'MBENCH_* wiped with the profile env prefix on every run' -Got ([string]($wipe.Count + $wipePrefixStmt.Count)) -Want '2'
$envDumpOk = $text0.Contains('$envDump = Get-ChildItem ("env:" + $launchPrefix + ''*'') |')
Test-Row -Table 'static' -Row 'env dump uses the profile env prefix (V4-7)' -Got ([string]$envDumpOk) -Want 'True'

# --- V1-2a (scope 6, B8): Get-OverheadArgsDecision, Get-VhPlannedEnv -FrameCap, static rows --------------------
$ohSet = @{ OverheadHooked = $true; Sweep = $true; ViceHook = $true; Director = $true }
function New-OhArgs { param([hashtable]$Base, [hashtable]$Set) $h = @{}; foreach ($k in $Base.Keys) { $h[$k] = $Base[$k] }; foreach ($k in $Set.Keys) { $h[$k] = $Set[$k] }; return $h }
$oa = @(
    @{ r = 'the exact hooked set'; a = $ohSet; want = 'PROCEED' }
    @{ r = 'hooked, -FrameCap 0'; a = (New-OhArgs $ohSet @{ FrameCap = 0 }); want = 'PROCEED' }
    @{ r = 'hooked, -FrameCap 60'; a = (New-OhArgs $ohSet @{ FrameCap = 60 }); want = 'PROCEED' }
    @{ r = 'hooked, -FrameCap 120'; a = (New-OhArgs $ohSet @{ FrameCap = 120 }); want = 'PROCEED' }
    @{ r = 'hooked, -FrameCap 240'; a = (New-OhArgs $ohSet @{ FrameCap = 240 }); want = 'PROCEED' }
    @{ r = 'plain sweep, -FrameCap 0'; a = @{ Sweep = $true; FrameCap = 0 }; want = 'PROCEED' }
    @{ r = 'plain sweep, -FrameCap 60'; a = @{ Sweep = $true; FrameCap = 60 }; want = 'PROCEED' }
    @{ r = 'plain sweep, -FrameCap 120'; a = @{ Sweep = $true; FrameCap = 120 }; want = 'PROCEED' }
    @{ r = 'plain sweep, -FrameCap 240'; a = @{ Sweep = $true; FrameCap = 240 }; want = 'PROCEED' }
    @{ r = 'nothing given'; a = @{}; want = 'PROCEED' }
    @{ r = 'L-D1 dormant launch (no -OverheadHooked)'; a = @{ ViceHook = $true; Director = $true }; want = 'PROCEED' }
    @{ r = 'hooked without -SweepId'; a = (New-OhArgs $ohSet @{ Sweep = $false }); want = 'REFUSE' }
    @{ r = 'hooked without -ViceHook'; a = (New-OhArgs $ohSet @{ ViceHook = $false }); want = 'REFUSE' }
    @{ r = 'hooked without -Director'; a = (New-OhArgs $ohSet @{ Director = $false }); want = 'REFUSE' }
    @{ r = 'hooked with -Plan'; a = (New-OhArgs $ohSet @{ Plan = $true }); want = 'REFUSE' }
    @{ r = 'hooked with -PlanNonce'; a = (New-OhArgs $ohSet @{ PlanNonce = ('a' * 32) }); want = 'REFUSE' }
    @{ r = 'hooked with -PlanSha256'; a = (New-OhArgs $ohSet @{ PlanSha256 = ('f' * 64) }); want = 'REFUSE' }
    @{ r = 'hooked with -OmitEnvNonce'; a = (New-OhArgs $ohSet @{ OmitEnvNonce = $true }); want = 'REFUSE' }
    @{ r = 'hooked with one -ConsoleScript'; a = (New-OhArgs $ohSet @{ ConsoleScripts = 1 }); want = 'REFUSE' }
    @{ r = 'hooked with one -ExtraEnv pair'; a = (New-OhArgs $ohSet @{ ExtraEnvPairs = 1 }); want = 'REFUSE' }
    @{ r = '-FrameCap 59'; a = @{ Sweep = $true; FrameCap = 59 }; want = 'REFUSE' }
    @{ r = '-FrameCap 61'; a = @{ Sweep = $true; FrameCap = 61 }; want = 'REFUSE' }
    @{ r = '-FrameCap 121'; a = @{ Sweep = $true; FrameCap = 121 }; want = 'REFUSE' }
    @{ r = '-FrameCap 1000'; a = @{ Sweep = $true; FrameCap = 1000 }; want = 'REFUSE' }
    @{ r = '-FrameCap -1'; a = @{ Sweep = $true; FrameCap = -1 }; want = 'REFUSE' }
    @{ r = 'hooked, -FrameCap 59'; a = (New-OhArgs $ohSet @{ FrameCap = 59 }); want = 'REFUSE' }
    @{ r = '-FrameCap 120 without -SweepId'; a = @{ FrameCap = 120 }; want = 'REFUSE' }
    @{ r = '-FrameCap 60 without -SweepId'; a = @{ FrameCap = 60 }; want = 'REFUSE' }
)
foreach ($c in $oa) {
    $a = $c.a
    $d = Get-OverheadArgsDecision -OverheadHooked ([bool]$a.OverheadHooked) -Sweep ([bool]$a.Sweep) -ViceHook ([bool]$a.ViceHook) -Director ([bool]$a.Director) -Plan ([bool]$a.Plan) -PlanNonce ([string]$a.PlanNonce) -PlanSha256 ([string]$a.PlanSha256) -OmitEnvNonce ([bool]$a.OmitEnvNonce) -ConsoleScripts ([int]$a.ConsoleScripts) -ExtraEnvPairs ([int]$a.ExtraEnvPairs) -FrameCap ([int]$a.FrameCap)
    Test-Row -Table 'overhead args' -Row $c.r -Got (Get-Verdict $d) -Want $c.want
}
$pf = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -FrameCap 120
Test-Row -Table 'planned env' -Row '-FrameCap 120: LARP_FRAME_RATE' -Got $pf['LARP_FRAME_RATE'] -Want '120'
$pf = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -FrameCap 240
Test-Row -Table 'planned env' -Row '-FrameCap 240, ViceHook: LARP_FRAME_RATE' -Got $pf['LARP_FRAME_RATE'] -Want '240'
$pf = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false
Test-Row -Table 'planned env' -Row 'default: LARP_FRAME_RATE' -Got $pf['LARP_FRAME_RATE'] -Want '60'
# Static (B8): one Get-OverheadArgsDecision call, before Get-DirectorArgsDecision, any mbench call and any write.
$ohCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-OverheadArgsDecision' }, $true))
Test-Row -Table 'static' -Row 'Get-OverheadArgsDecision: one call site' -Got ([string]$ohCalls.Count) -Want '1'
$iOh = Get-StmtIndex { param($x) $x.Extent.Text.Contains('Get-OverheadArgsDecision -OverheadHooked') }
$iDa = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('$dirArgs = Get-DirectorArgsDecision') }
$iLbCall = Get-StmtIndex { param($x) $x.Extent.Text.Contains('Invoke-Mbench') }
Test-Row -Table 'static' -Row 'Get-OverheadArgsDecision right before Get-DirectorArgsDecision, before any mbench call or write' -Got ([string](($iOh -ge 0) -and ($iOh + 2 -eq $iDa) -and ($iOh -lt $iLbCall) -and ($iOh -lt $iWrite) -and ($iOh -lt $iDirW))) -Want 'True'
Test-Row -Table 'static' -Row 'Get-OverheadArgsDecision refusal throws right after the call' -Got ([string]($top2[$iOh + 1].Extent.Text -ceq "if (`$ovArgs -cne 'PROCEED') { throw ('refused: ' + `$ovArgs.Substring(8)) }")) -Want 'True'
Test-Row -Table 'static' -Row 'Get-OverheadArgsDecision -ExtraEnvPairs counted as $extraPairs is' -Got ([string]$top2[$iOh].Extent.Text.Contains("-ExtraEnvPairs (@(`$ExtraEnv | ForEach-Object { `$_ -split ',' } | Where-Object { `$_ })).Count")) -Want 'True'
Test-Row -Table 'static' -Row 'call-site edit: Get-DirectorArgsDecision -Sweep' -Got ([string]$top2[$iDa].Extent.Text.EndsWith("-Sweep ([bool]`$SweepId -and -not `$OverheadHooked)")) -Want 'True'
Test-Row -Table 'static' -Row 'call-site edit: -SweepId takes -ViceHook only with -OverheadHooked or -OverheadHostIdle (V1-2b re-pin)' -Got ([string](([regex]::Matches($text0, [regex]::Escape("if (`$ViceHook -and -not (`$OverheadHooked -or `$OverheadHostIdle)) { throw 'refused: -SweepId does not take -ViceHook' }"))).Count)) -Want '1'
Test-Row -Table 'static' -Row 'no other -SweepId/-ViceHook throw' -Got ([string]$text0.Contains("if (`$ViceHook) { throw 'refused: -SweepId does not take -ViceHook' }")) -Want 'False'
# SECV12a-10: only the main Get-VhPlannedEnv call takes -FrameCap ($FrameCap when non-zero, else 60).
$peCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhPlannedEnv' }, $true))
$peFc = @($peCalls | Where-Object { $_.Extent.Text.Contains('-FrameCap') })
Test-Row -Table 'static' -Row 'Get-VhPlannedEnv: -FrameCap on the main call only' -Got ([string](($peFc.Count -eq 1) -and $peFc[0].Extent.Text.EndsWith("-FrameCap `$(if (`$FrameCap -ne 0) { `$FrameCap } else { 60 })") -and $peFc[0].Parent.Parent.Extent.Text.StartsWith('$planEnv = '))) -Want 'True'
# sgv2 x integ merge (2026-12-17): the -ViceHook/-Director body hash was re-pinned. The body is the integ body
# (S-OPTI 9a5d945c..., below) plus the S-GENERIC v2 argument: 9a5d945c... is reproduced when ' -PriorStem
# $script:vhEngineStem' is removed from the merged body text. New: ea468bb0....
# S-GENERIC v2 (2026-12-17): the -ViceHook/-Director body hash was re-pinned. Old a88c08e9... is reproduced when
# ' -PriorStem $script:vhEngineStem' is removed from the body text: the only change in the body is that argument on
# its Get-VhLaunchFactsDecision call (R5: the family stem equal at every phase). New: ddb8322f....
# S-OPTI (2026-12-17): the -ViceHook/-Director body hash was re-pinned. Old a88c08e9... reproduces from master
# 2fe3202; the text diff inside the body is only two added lines after the preflight Set-VhLaunchFacts: a comment
# and `$benchGatePassed = $true` (the runtime loader-root fallback needs the copy's gate to have passed in this run).
# New: 9a5d945c.... The 38-function hash is unchanged (the three new functions are in $soptiNames, own rows).
# S-GENERIC G4 (2026-12-16): the -ViceHook/-Director body hash was re-pinned. Old 082c6e7e... reproduces from
# a9b18db; the text diff inside the body is only the three-line Get-VhLaunchFactsDecision / Set-VhLaunchFacts
# block after the preflight Set-VhTrustTier (the prelaunch and post-copy blocks, the env wipe and the offline
# repeat filter sit outside this body). New: a88c08e9.... The 39-function hash is unchanged (the five new
# functions are listed in $sgenericNames with their own rows).
# S-GENERIC finding b (2026-12-16): the 39-function hash was re-pinned. Old 39 c070ffb2... reproduces from master
# dcba18b; the text diff is only Get-VhLaunchTrustDecision: the exact key-name loop and the digest regex end '\z'
# instead of '$'. New: 39 2b1c41aa.... The -ViceHook/-Director body hash is unchanged.
# S-TESTER (2026-12-16): the two hashes below were re-pinned after the merge with master 6c30788. Old values
# 2a6cd4ac... (body) and 39 47255f82... (functions) reproduce from master's run-test.ps1; the text diff is
# exactly the S-TESTER edits: the preflight Get-VhGatedState call moved into each arm branch with -Arm, the
# three launch-trust calls take $script:vhLastTrust and -PriorTier, Set-VhTrustTier after each PROCEED;
# Get-VhArmGate (-Tier, BIN_BASELINE_STALE), Get-VhGatedState (-Arm, tier from the arm-gated state) and
# Get-VhLaunchTrustDecision (-PriorTier, tier/copy_record/digest checks, record code in refusals). The new
# Set-VhTrustTier stays outside the 39 (its own rows in the S-TESTER block). New: 082c6e7e... and 39 c070ffb2....
# R2/R3 rename (2026-12-14): the two hashes below were re-pinned. The 39-function hash changed ONLY by the
# lbench -> mbench identifier rename (the old value is reproduced when mbench/Mbench is mapped back to
# lbench/Lbench in the text); the -ViceHook/-Director body hash also moved by the R3 data-folder edit
# ($storeName instead of the literal 'lbench' in the vicehook / director\out / director\plan paths).
# AST-identical to master 4841a95 (SHA-256 of the extent text, LF): Get-DirectorArgsDecision, the
# -ViceHook/-Director path body, the default branch and every function other than Get-VhPlannedEnv and
# Get-OverheadArgsDecision. The row "Director + SweepId -> REFUSE" above passes unchanged.
function Get-TextSha { param([string]$s) ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($s.Replace("`r`n", "`n")))) -replace '-', '').ToLowerInvariant() }
Test-Row -Table 'static' -Row 'Get-DirectorArgsDecision AST-identical to master' -Got (Get-TextSha $top['Get-DirectorArgsDecision'].Extent.Text) -Want '3d34dbcca36646126c50682c6fd7a6b343d146308948aeb126d1382847f995f8'
$vhIf = @($ast.EndBlock.Statements | Where-Object { $_ -is [System.Management.Automation.Language.IfStatementAst] -and $_.Clauses[0].Item1.Extent.Text -ceq '$ViceHook' -and $null -ne $_.ElseClause -and $_.Clauses[0].Item2.Extent.Text.Contains("'vh', 'verify'") })
Test-Row -Table 'static' -Row 'the -ViceHook/-Director path: one top-level if' -Got ([string]$vhIf.Count) -Want '1'
Test-Row -Table 'static' -Row 'the -ViceHook/-Director path body pinned (runner-only preflight skip added)' -Got (Get-TextSha $vhIf[0].Clauses[0].Item2.Extent.Text) -Want 'ea468bb097a664e0c26449c0f828cf710697ff62c0dec9db0e84c629fb1a0cff'
Test-Row -Table 'static' -Row 'the default branch AST-identical to master' -Got (Get-TextSha $vhIf[0].ElseClause.Extent.Text) -Want 'ef9f420f9a457404964ca3019ca3fe9d8aedfb1c2b7a63da252d3d1e66d7bc48'
$fix5Names = @('Get-VhShadowFolderDecision', 'Get-VhShadowRootDecision', 'Get-VhShadowRoots', 'Get-VhShadowFacts', 'Invoke-VhShadowCleanup', 'Remove-VhPlainEntry', 'Read-VhMarkerPid')
# V1-5b.VS: its new functions are outside the 39 (their own rows below); the 39 stay AST-identical.
$vsNames = @('Get-VhLarpFixtureDecision', 'Get-VhLarpRunningDecision', 'Get-DirectorEndLineDecision', 'Get-DirectorSoakEndDecision', 'Get-DirectorGoDecision',
    'Get-VhFileSha256Capped', 'Get-VhLarpProcFacts', 'Get-VhGameExeShas', 'Read-DirectorLogHead', 'New-DirectorGoEvent',
    'Get-VhInputScriptLines', 'Get-VhInputScriptLastTap', 'Test-VhInputScriptReplaceable')
# Phase 1 presets: its new functions are outside the 39 too (their own rows in the preset tables).
$presetNames = @('Get-PresetValues', 'Get-PresetPathDecision', 'Set-PresetSettingsText', 'Get-PresetEnvDecision', 'Get-ConsoleDecision', 'Read-SharedText', 'Copy-LogFileShared', 'Copy-LogFolderShared',
    'Get-BenchConfigPath', 'Get-BenchRootsDecision', 'Get-BenchMarkerDecision', 'Get-StoreDirName')   # install wizard W0: new functions, their own rows (Get-StoreDirName: R3, the mbench data folder name)
# T3: -Runtime: its new functions are outside the 39 too (their own rows in the runtime tables).
$rtNames = @('Get-RuntimeExeDecision', 'Get-RuntimeModsVerdict', 'Get-RuntimeStagedDecision', 'Get-RuntimeExePins', 'Get-RuntimeModsNames', 'Get-RuntimeModsHashes', 'Get-NormPath', 'Test-PathUnderOrEqual', 'Test-PathOverlap',
    'ConvertFrom-RuntimePinsBytes', 'Get-RunnerCacheDecision', 'Get-RunnerCacheAclWarning', 'Get-GoFocusOwnerDecision', 'Get-GoFocusGateDecision', 'Get-RunnerCacheAttr', 'Get-RunnerCacheFacts', 'Get-GoFocusFacts')   # S-RUN: new functions, their own rows
$stesterNames = @('Set-VhTrustTier')   # S-TESTER: new function, its own rows
$sgenericNames = @('Get-VhLaunchFactsDecision', 'Set-VhLaunchFacts', 'Get-VhWipePrefixes', 'Test-VhWipeName', 'Test-VhUnderRoot', 'Get-GenericBlockPathDecision', 'Get-VhFirstStartStemNoMods', 'Test-VhEngineStem', 'Get-VhGenericBlockFor')   # S-GENERIC (G4, first-start order): new functions, their own rows
$firstStartNames = @('Get-FirstStartArgsDecision', 'Get-FirstStartWaitDecision', 'Get-FirstStartPrepDecision', 'Get-FirstStartCacheCount')   # first start (sgv2c F2 prep wait included): new functions, their own rows
$soptiNames = @('Get-OptiPresetDecision', 'Get-LoaderAttrState', 'Get-RuntimeLoaderRootDecision')   # S-OPTI (O2, O3): new functions, their own rows
$g9Names = @('Get-VhArmGate')   # g9 defect B: the recorded-tier baseline rule changed; its own rows (S-TESTER arm gate baseline table)
$i1Names = @('Get-MbenchExeDecision')   # I-1 (0.1.1 security check): which mbench.exe the script runs; its own rows
$notOwned = @($top.Keys | Where-Object { ($soptiNames -cnotcontains $_) -and ($g9Names -cnotcontains $_) -and ($i1Names -cnotcontains $_) -and ($sgenericNames -cnotcontains $_) -and ($firstStartNames -cnotcontains $_) -and ($stesterNames -cnotcontains $_) -and ($rtNames -cnotcontains $_) -and ($_ -cne 'Get-VhPlannedEnv') -and ($_ -cne 'Get-OverheadArgsDecision') -and ($fix5Names -cnotcontains $_) -and ($vsNames -cnotcontains $_) -and ($presetNames -cnotcontains $_) -and ($p0Fns -cnotcontains $_) } | Sort-Object)
$notOwnedText = ($notOwned | ForEach-Object { $_ + "`n" + $top[$_].Extent.Text }) -join "`n"
Test-Row -Table 'static' -Row 'the 38 other functions AST-identical except P0 process-name parameterization' -Got ([string]$notOwned.Count + ' ' + (Get-TextSha $notOwnedText)) -Want '38 ed391660bb62920497bea7dc0d386c9a27c047cd6a4463515dd4b82b54b4d60a'


# --- T3: -Runtime (allow-list of runtime exes, mods verdict, staged files, own data folder) ---------------------
# Fixture layouts: LarpCity test copy, VODKA portable, an unpinned build, a path in the main install. Pure inputs only.
$rtLarp = 'a' * 64; $rtVodka = 'b' * 64; $rtOther = 'c' * 64
$rtPins = @([pscustomobject]@{ sha256 = $rtLarp; label = 'LarpCity larp.exe' }, [pscustomobject]@{ sha256 = $rtVodka; label = 'VODKA 0.7.3' })
$rtRows = @(
    @{ r = 'LarpCity larp.exe pinned'; p = 'D:\Games\LarpCity\test\bin\larp.exe'; h = $rtLarp; a = $false; want = 'PROCEED: pinned LarpCity larp.exe' }
    @{ r = 'VODKA portable pinned (other drive)'; p = 'E:\tools\vodka-test\vodka.exe'; h = $rtVodka; a = $false; want = 'PROCEED: pinned VODKA 0.7.3' }
    @{ r = 'unpinned refused'; p = 'E:\tools\vodka-test\vodka.exe'; h = $rtOther; a = $false; want = 'REFUSE' }
    @{ r = 'unpinned allowed by the flag'; p = 'E:\tools\vodka-test\vodka.exe'; h = $rtOther; a = $true; want = 'PROCEED: unpinned (-AllowUnpinned)' }
    @{ r = 'unreadable exe refused even with the flag'; p = 'E:\tools\vodka-test\vodka.exe'; h = $null; a = $true; want = 'REFUSE' }
    @{ r = 'short hash refused'; p = 'E:\tools\vodka-test\vodka.exe'; h = 'abc'; a = $true; want = 'REFUSE' }
    @{ r = 'upper-case hash is not a pin match'; p = 'E:\tools\vodka-test\vodka.exe'; h = $rtVodka.ToUpperInvariant(); a = $false; want = 'REFUSE' }
    @{ r = 'dev main install refused even when pinned'; p = ('C:\Games\' + 'Larp\main\bin\larp.exe'); h = $rtLarp; a = $true; want = 'REFUSE' }
    @{ r = 'a main folder elsewhere is allowed'; p = 'F:\x\Main\vodka.exe'; h = $rtVodka; a = $true; want = 'PROCEED: pinned VODKA 0.7.3' }
    @{ r = 'a user named main is allowed'; p = 'C:\Users\main\vodka.exe'; h = $rtVodka; a = $true; want = 'PROCEED: pinned VODKA 0.7.3' }
    @{ r = 'folder main\Games is allowed'; p = 'D:\main\Games\vodka.exe'; h = $rtVodka; a = $true; want = 'PROCEED: pinned VODKA 0.7.3' }
    @{ r = 'forward-slash form of dev main refused'; p = ('C:/Games/' + 'Larp/main/bin/larp.exe'); h = $rtLarp; a = $true; want = 'REFUSE' }
    @{ r = 'device form of dev main refused'; p = ('\\?\C:\Games\' + 'Larp\main\bin\larp.exe'); h = $rtLarp; a = $true; want = 'REFUSE' }
    @{ r = 'relative path refused'; p = 'vodka.exe'; h = $rtVodka; a = $false; want = 'REFUSE' }
    @{ r = 'dot-dot refused'; p = 'E:\a\..\vodka.exe'; h = $rtVodka; a = $false; want = 'REFUSE' }
    @{ r = 'not an exe refused'; p = 'E:\a\vodka.dll'; h = $rtVodka; a = $false; want = 'REFUSE' }
    @{ r = 'no pins, no flag'; p = 'E:\a\vodka.exe'; h = $rtVodka; a = $false; pins = @(); want = 'REFUSE' }
)
foreach ($c in $rtRows) {
    $pn = $rtPins; if ($c.ContainsKey('pins')) { $pn = $c.pins }
    $got = Get-RuntimeExeDecision -Path $c.p -Sha256 $c.h -Pins $pn -PinsState 'OK' -AllowUnpinned $c.a -MainRoot ('C:\Games\' + 'Larp\' + 'main') -PlayInstall ''
    if ($c.want -ceq 'REFUSE') { $got = Get-Verdict $got }
    Test-Row -Table 'runtime exe allow-list' -Row $c.r -Got $got -Want $c.want
}
# a2: a runtime exe under the configured play install is refused.
Test-Row -Table 'runtime exe allow-list' -Row 'play install refused' -Got (Get-Verdict (Get-RuntimeExeDecision -Path 'E:\Games\Larp\VODKA\vodka.exe' -Sha256 $rtVodka -Pins $rtPins -PinsState 'OK' -AllowUnpinned $true -MainRoot ('C:\Games\' + 'Larp\' + 'main') -PlayInstall 'E:\Games\Larp')) -Want 'REFUSE'
Test-Row -Table 'runtime exe allow-list' -Row 'sibling of play install allowed' -Got (Get-RuntimeExeDecision -Path 'E:\Games\Larp-bench\vodka.exe' -Sha256 $rtVodka -Pins $rtPins -PinsState 'OK' -AllowUnpinned $false -MainRoot ('C:\Games\' + 'Larp\' + 'main') -PlayInstall 'E:\Games\Larp') -Want 'PROCEED: pinned VODKA 0.7.3'
# a3/b10: normalized component-wise path checks (slash/device forms, other drives).
$npRoot = 'C:\Games\' + 'Larp\' + 'main'
$npRows = @(
    @{ r = 'dev main equal'; p = ('C:\Games\' + 'Larp\main'); w = 'True' }
    @{ r = 'dev main under'; p = ('C:\Games\' + 'Larp\main\Larp\bin'); w = 'True' }
    @{ r = 'dev main case'; p = ('c:\GAMES\' + 'larp\MAIN\X'); w = 'True' }
    @{ r = 'dev main forward slashes'; p = ('C:/Games/' + 'Larp/main/x'); w = 'True' }
    @{ r = 'dev main device form'; p = ('\\?\C:\Games\' + 'Larp\main\x'); w = 'True' }
    @{ r = 'dev main trailing slash'; p = ('C:\Games\' + 'Larp\main\'); w = 'True' }
    @{ r = 'main named folder elsewhere'; p = 'C:\Users\main\Games'; w = 'False' }
    @{ r = 'D:\main\Games'; p = 'D:\main\Games\x'; w = 'False' }
    @{ r = 'sibling mainline'; p = ('C:\Games\' + 'Larp\mainline\x'); w = 'False' }
    @{ r = 'UNC'; p = ('\\server\share\C:\Games\' + 'Larp\main'); w = 'False' }
    @{ r = 'relative'; p = 'Games\Larp\main\x'; w = 'False' }
)
foreach ($c in $npRows) { Test-Row -Table 'path normalization' -Row $c.r -Got ([string](Test-PathUnderOrEqual -Path $c.p -Root $npRoot)) -Want $c.w }
Test-Row -Table 'path normalization' -Row 'root other drive' -Got ([string](Test-PathUnderOrEqual -Path 'D:\Games\Larp\main\x' -Root 'D:\Games\Larp\main')) -Want 'True'
Test-Row -Table 'path normalization' -Row 'main\\x is not under main' -Got ([string](Test-PathUnderOrEqual -Path ('C:\Games\' + 'Larp\mainx') -Root ('C:\Games\' + 'Larp\main'))) -Want 'False'
# P4 (S6): two-directional normalized overlap (equal, inside or holding; never a substring).
$ovRows = @(
    @{ r = 'equal'; a = ('C:\Games\' + 'Larp\main'); b = ('C:\Games\' + 'Larp\main'); w = 'True' }
    @{ r = 'first inside second'; a = 'E:\Games\Larp\bench'; b = 'E:\Games\Larp'; w = 'True' }
    @{ r = 'second inside first'; a = 'E:\Games\Larp'; b = 'E:\Games\Larp\bench'; w = 'True' }
    @{ r = 'mixed slashes'; a = 'E:\Games/Larp/bench'; b = 'E:\Games\Larp'; w = 'True' }
    @{ r = 'device form'; a = '\\?\E:\Games\Larp\bench'; b = 'E:\Games\Larp'; w = 'True' }
    @{ r = 'case differs'; a = 'e:\GAMES\larp\BENCH'; b = 'E:\Games\Larp'; w = 'True' }
    @{ r = 'sibling'; a = 'E:\Games\Larp-bench'; b = 'E:\Games\Larp'; w = 'False' }
    @{ r = 'other drive'; a = 'D:\Games\Larp'; b = 'E:\Games\Larp'; w = 'False' }
    @{ r = 'UNC'; a = '\\server\share\x'; b = 'E:\Games\Larp'; w = 'False' }
    @{ r = 'relative'; a = 'Games\Larp'; b = 'E:\Games\Larp'; w = 'False' }
    @{ r = 'empty'; a = ''; b = 'E:\Games\Larp'; w = 'False' }
)
foreach ($c in $ovRows) { Test-Row -Table 'path normalization' -Row ('overlap: ' + $c.r) -Got ([string](Test-PathOverlap -A $c.a -B $c.b)) -Want $c.w }
$rtMv = @(
    @{ r = 'absent'; n = @(); want = 'CLEAN' }
    @{ r = 'null'; n = $null; want = 'CLEAN' }
    @{ r = 'our files only'; n = @('ViceHook.dll', 'lbench-director.asi', 'lbench-director.lbplan', 'ViceConsole.log'); want = 'INSTALLED' }
    @{ r = 'a user mod'; n = @('ViceHook.dll', 'cool-mod.asi'); want = 'FOREIGN' }
    @{ r = 'a sub folder'; n = @('<scripts>'); want = 'FOREIGN' }
    @{ r = 'case differs'; n = @('vicehook.dll'); want = 'FOREIGN' }
)
foreach ($c in $rtMv) { Test-Row -Table 'runtime mods verdict' -Row $c.r -Got (Get-RuntimeModsVerdict -Names $c.n) -Want $c.want }
$rtH = 'd' * 64
$rtSt = @(
    @{ r = 'same names and hashes'; f = @{ 'ViceHook.dll' = $rtH }; e = @{ 'ViceHook.dll' = $rtH }; want = 'PROCEED' }
    @{ r = 'extra file'; f = @{ 'ViceHook.dll' = $rtH; 'x.asi' = $rtH }; e = @{ 'ViceHook.dll' = $rtH }; want = 'REFUSE' }
    @{ r = 'missing file'; f = @{}; e = @{ 'ViceHook.dll' = $rtH }; want = 'REFUSE' }
    @{ r = 'changed file'; f = @{ 'ViceHook.dll' = ('e' * 64) }; e = @{ 'ViceHook.dll' = $rtH }; want = 'REFUSE' }
    @{ r = 'unhashable file'; f = @{ 'ViceHook.dll' = $null }; e = @{ 'ViceHook.dll' = $rtH }; want = 'REFUSE' }
    @{ r = 'director and plan'; f = @{ 'ViceHook.dll' = $rtH; 'lbench-director.asi' = $rtH; 'lbench-director.lbplan' = $rtH }; e = @{ 'ViceHook.dll' = $rtH; 'lbench-director.asi' = $rtH; 'lbench-director.lbplan' = $rtH }; want = 'PROCEED' }
)
foreach ($c in $rtSt) { Test-Row -Table 'runtime staged files' -Row $c.r -Got (Get-Verdict (Get-RuntimeStagedDecision -Found $c.f -Expected $c.e)) -Want $c.want }
# Default behaviour byte-identical: the planned env of the test copy is unchanged; -OwnData only drops LARP_DATA_DIR.
$rtE0 = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false
$rtE1 = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -OwnData $false
$rtE2 = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -OwnData $true
Test-Row -Table 'runtime env' -Row 'default env unchanged' -Got (($rtE0.Keys | ForEach-Object { $_ + '=' + $rtE0[$_] }) -join ';') -Want (($rtE1.Keys | ForEach-Object { $_ + '=' + $rtE1[$_] }) -join ';')
Test-Row -Table 'runtime env' -Row 'default has LARP_DATA_DIR' -Got ([string]$rtE0.Contains('LARP_DATA_DIR')) -Want 'True'
Test-Row -Table 'runtime env' -Row 'own data drops LARP_DATA_DIR only' -Got ([string]($rtE2.Contains('LARP_DATA_DIR') -or ($rtE2.Count -ne ($rtE0.Count - 1)))) -Want 'False'
$rtPinFile = Get-Content -Raw (Join-Path $PSScriptRoot '..\crates\mbench-runtime\profiles\runtime-exe-pins.json') | ConvertFrom-Json
$rtLarpPin = (Get-Content -Raw (Join-Path $PSScriptRoot '..\crates\mbench-runtime\profiles\larp-testcopy-pins.json') | ConvertFrom-Json).larp_exe.sha256
Test-Row -Table 'runtime pins file' -Row 'LarpCity pin equals the test copy larp_exe pin' -Got ([string](@($rtPinFile.pins | Where-Object { $_.id -ceq 'larpcity' -and $_.sha256 -ceq $rtLarpPin }).Count)) -Want '1'
Test-Row -Table 'runtime pins file' -Row 'VODKA 0.7.3 pinned' -Got ([string](@($rtPinFile.pins | Where-Object { $_.id -ceq 'vodka' -and $_.sha256 -cmatch '^[0-9a-f]{64}$' }).Count)) -Want '1'
Test-Row -Table 'runtime pins file' -Row 'run-test.ps1 has a -Runtime and a -AllowUnpinned parameter' -Got ([string](($ast.ParamBlock.Parameters | Where-Object { $_.Name.VariablePath.UserPath -in @('Runtime', 'AllowUnpinned') }).Count)) -Want '2'

# --- S-RUN rule 7: the runtime pins file has its own state; only OK lets the match run (-AllowUnpinned too) ----------
function Get-AsciiBytes { param([string]$s) return , ([Text.Encoding]::UTF8.GetBytes($s)) }
$spGood = '{"schema":"mbench-runtime-exe-pins/1","pins":[{"id":"vodka","label":"VODKA 0.7.3","sha256":"' + $rtVodka + '"}]}'
$spBig = New-Object byte[] 65537; for ($i = 0; $i -lt $spBig.Length; $i++) { $spBig[$i] = 0x20 }
$spCases = @(
    @{ r = 'pins missing'; b = $null; state = 'MISSING' }
    @{ r = 'pins oversize'; b = $spBig; state = 'DAMAGED' }
    @{ r = 'pins empty file'; b = (New-Object byte[] 0); state = 'DAMAGED' }
    @{ r = 'pins bad JSON'; b = (Get-AsciiBytes '{"schema":'); state = 'DAMAGED' }
    @{ r = 'pins not UTF-8'; b = [byte[]]@(0x7B, 0xFF, 0x7D); state = 'DAMAGED' }
    @{ r = 'pins wrong schema'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/2","pins":[]}'); state = 'DAMAGED' }
    @{ r = 'pins schema not a string'; b = (Get-AsciiBytes '{"schema":1,"pins":[]}'); state = 'DAMAGED' }
    @{ r = 'pins not an array'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/1","pins":{}}'); state = 'DAMAGED' }
    @{ r = 'pins absent'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/1"}'); state = 'DAMAGED' }
    @{ r = 'pins top level an array'; b = (Get-AsciiBytes '[1]'); state = 'DAMAGED' }
    @{ r = 'pins malformed entry (short hash)'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/1","pins":[{"id":"a","label":"b","sha256":"zz"}]}'); state = 'DAMAGED' }
    @{ r = 'pins malformed entry (no id)'; b = (Get-AsciiBytes ('{"schema":"mbench-runtime-exe-pins/1","pins":[{"label":"b","sha256":"' + $rtVodka + '"}]}')); state = 'DAMAGED' }
    @{ r = 'pins malformed entry (not an object)'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/1","pins":[7]}'); state = 'DAMAGED' }
    @{ r = 'pins one good, one malformed'; b = (Get-AsciiBytes ('{"schema":"mbench-runtime-exe-pins/1","pins":[{"id":"v","label":"V","sha256":"' + $rtVodka + '"},{"id":"x","label":"X","sha256":"' + $rtVodka.ToUpperInvariant() + '"}]}')); state = 'DAMAGED' }
    @{ r = 'pins valid empty'; b = (Get-AsciiBytes '{"schema":"mbench-runtime-exe-pins/1","pins":[]}'); state = 'OK' }
    @{ r = 'pins valid with BOM'; b = ([byte[]]@(0xEF, 0xBB, 0xBF) + (Get-AsciiBytes $spGood)); state = 'OK' }
    @{ r = 'pins valid one entry'; b = (Get-AsciiBytes $spGood); state = 'OK' }
)
foreach ($c in $spCases) {
    $sp = ConvertFrom-RuntimePinsBytes -Bytes $c.b
    Test-Row -Table 'runtime pins state' -Row $c.r -Got ([string]$sp.State + ' ' + @($sp.Pins).Count) -Want ($c.state + ' ' + $(if ($c.state -ceq 'OK' -and $c.r -cne 'pins valid empty') { 1 } else { 0 }))
    foreach ($a in @($false, $true)) {
        foreach ($h in @($rtVodka, $rtOther)) {
            $d = Get-RuntimeExeDecision -Path 'E:\tools\vodka-test\vodka.exe' -Sha256 $h -Pins @($sp.Pins) -PinsState ([string]$sp.State) -AllowUnpinned $a -MainRoot ('C:\Games\' + 'Larp\' + 'main') -PlayInstall ''
            $hn = $(if ($h -ceq $rtVodka) { 'match' } else { 'no match' })
            if ($c.state -cne 'OK') { $want = 'REFUSE: RUNTIME_PINS_UNREADABLE' } elseif (($hn -ceq 'match') -and ($c.r -cne 'pins valid empty')) { $want = 'PROCEED: pinned' } elseif ($a) { $want = 'PROCEED: unpinned' } else { $want = 'REFUSE: RUNTIME_UNPINNED' }
            Test-Row -Table 'runtime pins state' -Row ("{0}, {1}, -AllowUnpinned {2}" -f $c.r, $hn, $a) -Got ([string]$d.StartsWith($want)) -Want 'True'
        }
    }
}
Test-Row -Table 'runtime pins state' -Row 'missing and damaged have their own words' -Got ([string]((Get-RuntimeExeDecision -Path 'E:\a\v.exe' -Sha256 $rtVodka -Pins @() -PinsState 'MISSING' -AllowUnpinned $true).Contains('missing') -and (Get-RuntimeExeDecision -Path 'E:\a\v.exe' -Sha256 $rtVodka -Pins @() -PinsState 'DAMAGED' -AllowUnpinned $true).Contains('damaged'))) -Want 'True'
Test-Row -Table 'runtime pins state' -Row 'no state given refuses' -Got (Get-Verdict (Get-RuntimeExeDecision -Path 'E:\a\v.exe' -Sha256 $rtVodka -Pins $rtPins -AllowUnpinned $true)) -Want 'REFUSE'
Test-Row -Table 'runtime pins state' -Row 'gatherer: a missing file is MISSING' -Got ([string](Get-RuntimeExePins -Path (Join-Path ([IO.Path]::GetTempPath()) ('mbench-no-such-' + [guid]::NewGuid().ToString('N') + '\pins.json'))).State) -Want 'MISSING'
$spShip = Get-RuntimeExePins -Path ([IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\crates\mbench-runtime\profiles\runtime-exe-pins.json')))
Test-Row -Table 'runtime pins state' -Row 'gatherer: the shipped file is OK with every row' -Got ([string]$spShip.State + ' ' + [string](@($spShip.Pins).Count -eq @($rtPinFile.pins).Count)) -Want 'OK True'
Test-Row -Table 'runtime pins state' -Row 'call site passes the read state' -Got ([string]$text0.Contains("-Pins @(`$rtPinsRead.Pins) -PinsState ([string]`$rtPinsRead.State)")) -Want 'True'

# --- S-RUN rule 5: the runner cache is <rtDir>\cache, plain folders, no overlap -------------------------------------
$rcMain = 'C:\Games\' + 'Larp\' + 'main'
$rcDir = 0x10; $rcJn = 0x410
$rcRows = @(
    @{ r = 'absent cache, no copy'; rt = 'E:\VODKA'; ca = $null; ia = $null; bench = ''; bu = $false; want = 'PROCEED' }
    @{ r = 'plain cache and images, mods beside, no copy'; rt = 'E:\VODKA'; ca = $rcDir; ia = $rcDir; bench = ''; bu = $false; want = 'PROCEED' }
    @{ r = 'plain cache and images, mods beside, with a copy'; rt = 'E:\VODKA'; ca = $rcDir; ia = $rcDir; bench = 'D:\Bench\Larp'; bu = $true; want = 'PROCEED' }
    @{ r = 'runner-only: copy root is rtDir itself'; rt = 'E:\VODKA'; ca = $rcDir; ia = $rcDir; bench = 'E:\VODKA'; bu = $true; want = 'PROCEED' }
    @{ r = 'unusable copy holding the runner is not checked'; rt = 'D:\Bench\VODKA'; ca = $rcDir; ia = $null; bench = 'D:\Bench'; bu = $false; want = 'PROCEED' }
    @{ r = 'cache is a junction'; rt = 'E:\VODKA'; ca = $rcJn; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'images is a junction'; rt = 'E:\VODKA'; ca = $rcDir; ia = $rcJn; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'cache is a file'; rt = 'E:\VODKA'; ca = 0x20; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'cache unreadable'; rt = 'E:\VODKA'; ca = -1; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'images offline'; rt = 'E:\VODKA'; ca = $rcDir; ia = 0x1010; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'cache inside the benchmark copy'; rt = 'D:\Bench\VODKA'; ca = $rcDir; ia = $rcDir; bench = 'D:\Bench'; bu = $true; want = 'REFUSE' }
    @{ r = 'cache holding the benchmark copy'; rt = 'D:\R'; ca = $rcDir; ia = $rcDir; bench = 'D:\R\cache\images\x'; bu = $true; want = 'REFUSE' }
    @{ r = 'cache in the main install'; rt = ($rcMain + '\VODKA'); ca = $null; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'cache in the play install'; rt = 'F:\Play\VODKA'; ca = $null; ia = $null; bench = ''; bu = $false; play = 'F:\Play'; want = 'REFUSE' }
    @{ r = 'not a drive path'; rt = '\\srv\share\VODKA'; ca = $null; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
    @{ r = 'dot-dot in the runner folder'; rt = 'E:\x\..\VODKA'; ca = $null; ia = $null; bench = ''; bu = $false; want = 'REFUSE' }
)
foreach ($c in $rcRows) {
    $pl = $(if ($c.ContainsKey('play')) { $c.play } else { '' })
    $d = Get-RunnerCacheDecision -RtDir $c.rt -CacheAttrs $c.ca -ImagesAttrs $c.ia -MainRoot $rcMain -PlayInstall $pl -Mods ($c.rt + '\mods') -BenchRoot $c.bench -BenchUsable $c.bu
    Test-Row -Table 'runner cache' -Row $c.r -Got (Get-Verdict $d) -Want $c.want
}
Test-Row -Table 'runner cache' -Row 'cache overlapping the mods folder refused' -Got (Get-Verdict (Get-RunnerCacheDecision -RtDir 'E:\VODKA' -CacheAttrs $null -ImagesAttrs $null -Mods 'E:\VODKA\cache\images\mods')) -Want 'REFUSE'
$rcEnv = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -CacheDir 'E:\VODKA\cache'
$rcEnvDef = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true
Test-Row -Table 'runner cache' -Row 'planned env: runner cache from its own parameter' -Got ([string]$rcEnv['LARP_CACHE_DIR'] + ' | ' + [string]$rcEnvDef['LARP_CACHE_DIR'] + ' | ' + [string]$rcEnv['LARP_DLSS_PATH']) -Want 'E:\VODKA\cache | D:\Bench\Larp\cache | D:\Bench\Larp\bin\dlss'
Test-Row -Table 'runner cache' -Row 'main call passes -CacheDir $rtCache' -Got ([string]$text0.Contains('-CacheDir $rtCache -FrameCap')) -Want 'True'
Test-Row -Table 'runner cache' -Row '$rtCache computed from $rtDir' -Got ([string]$text0.Contains("`$rtCache = `$rtDir.TrimEnd('\') + '\cache'")) -Want 'True'
$hereAssigns = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.AssignmentStatementAst] -and $x.Left.Extent.Text -ceq '$here' }, $true))
Test-Row -Table 'runner cache' -Row 'no new reassignment of $here (3: bench root, cleared, runner-only)' -Got ([string]$hereAssigns.Count) -Want '3'
$rcIdx = $text0.IndexOf('$rtCacheDec = Get-RunnerCacheDecision'); $rcMainIdx = $text0.IndexOf("if (Test-PathOverlap -A `$here -B `$devMainRoot) { throw 'refusing: main install' }"); $rcNewIdx = $text0.IndexOf('New-Item -ItemType Directory -Force $cacheDirPath')
Test-Row -Table 'runner cache' -Row 'decision after the main/play refusals, creation after the decision' -Got ([string](($rcMainIdx -gt 0) -and ($rcIdx -gt $rcMainIdx) -and ($rcNewIdx -gt $rcIdx))) -Want 'True'
$rcAcl = @(
    @{ r = 'owner and SYSTEM only'; rules = @([pscustomobject]@{ Sid = 'S-1-5-18'; Type = 'Allow'; Mask = 0x1F01FF }); want = '' }
    @{ r = 'Users read and execute'; rules = @([pscustomobject]@{ Sid = 'S-1-5-32-545'; Type = 'Allow'; Mask = 0x1200A9 }); want = '' }
    @{ r = 'Authenticated Users modify'; rules = @([pscustomobject]@{ Sid = 'S-1-5-11'; Type = 'Allow'; Mask = 0x1301BF }); want = 'warn' }
    @{ r = 'Everyone full control'; rules = @([pscustomobject]@{ Sid = 'S-1-1-0'; Type = 'Allow'; Mask = 0x1F01FF }); want = 'warn' }
    @{ r = 'Users write denied'; rules = @([pscustomobject]@{ Sid = 'S-1-5-32-545'; Type = 'Deny'; Mask = 0x2 }); want = '' }
)
foreach ($c in $rcAcl) { Test-Row -Table 'runner cache' -Row ('acl: ' + $c.r) -Got $(if (Get-RunnerCacheAclWarning -Rules $c.rules) { 'warn' } else { '' }) -Want $c.want }

# --- S-RUN rule 8: the go event waits for the game window (pid, or a runner's direct child under rtDir) -------------
$gfRows = @(
    @{ r = 'launched pid in front'; fg = 100; par = 4; img = 'C:\x\y.exe'; rt = $false; want = 'GAME' }
    @{ r = 'launched pid in front (runner)'; fg = 100; par = -1; img = $null; rt = $true; want = 'GAME' }
    @{ r = 'direct child under rtDir accepted'; fg = 200; par = 100; img = 'E:\VODKA\game\larp.exe'; rt = $true; want = 'GAME' }
    @{ r = 'direct child under rtDir, other case'; fg = 200; par = 100; img = 'e:\vodka\LARP.EXE'; rt = $true; want = 'GAME' }
    @{ r = 'child outside rtDir refused'; fg = 200; par = 100; img = 'E:\Other\larp.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'child in a sibling-prefix folder refused'; fg = 200; par = 100; img = 'E:\VODKA2\larp.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'child path with dot-dot refused'; fg = 200; par = 100; img = 'E:\VODKA\..\Other\larp.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'child unreadable image refused'; fg = 200; par = 100; img = $null; rt = $true; want = 'NOT_GAME' }
    @{ r = 'child unreadable parent refused'; fg = 200; par = -1; img = 'E:\VODKA\larp.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'grandchild (parent not launched) refused'; fg = 300; par = 200; img = 'E:\VODKA\larp.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'child accepted only in runner mode'; fg = 200; par = 100; img = 'E:\VODKA\larp.exe'; rt = $false; want = 'NOT_GAME' }
    @{ r = 'no foreground window'; fg = 0; par = -1; img = $null; rt = $true; want = 'NOT_GAME' }
    @{ r = 'another program in front'; fg = 555; par = 4; img = 'C:\Windows\explorer.exe'; rt = $true; want = 'NOT_GAME' }
    @{ r = 'UNC child image refused'; fg = 200; par = 100; img = '\\srv\VODKA\larp.exe'; rt = $true; want = 'NOT_GAME' }
)
foreach ($c in $gfRows) { Test-Row -Table 'go focus' -Row $c.r -Got (Get-GoFocusOwnerDecision -LaunchedPid 100 -FgPid $c.fg -FgParentPid $c.par -FgImage $c.img -RtMode $c.rt -RtDir 'E:\VODKA') -Want $c.want }
Test-Row -Table 'go focus' -Row 'gate: not due' -Got (Get-GoFocusGateDecision -DueAt -1 -Elapsed 500 -InFront $true) -Want 'WAIT'
Test-Row -Table 'go focus' -Row 'gate: in front at due' -Got (Get-GoFocusGateDecision -DueAt 230 -Elapsed 230 -InFront $true) -Want 'GO'
Test-Row -Table 'go focus' -Row 'gate: not in front, waits' -Got (Get-GoFocusGateDecision -DueAt 230 -Elapsed 250 -InFront $false) -Want 'WAIT'
Test-Row -Table 'go focus' -Row 'gate: not in front then in front' -Got ((Get-GoFocusGateDecision -DueAt 230 -Elapsed 240 -InFront $false) + ' ' + (Get-GoFocusGateDecision -DueAt 230 -Elapsed 289 -InFront $true)) -Want 'WAIT GO'
Test-Row -Table 'go focus' -Row 'gate: timeout at 60 s' -Got ((Get-GoFocusGateDecision -DueAt 230 -Elapsed 289.9 -InFront $false) + ' ' + (Get-GoFocusGateDecision -DueAt 230 -Elapsed 290 -InFront $false) + ' ' + (Get-GoFocusGateDecision -DueAt 230 -Elapsed 290 -InFront $true)) -Want 'WAIT TIMEOUT TIMEOUT'
$gfSrc = [regex]::Match($text0, "(?s)\`$goFocusProbeSrc = @'\r?\n(.*?)\r?\n'@").Groups[1].Value
Test-Row -Table 'go focus' -Row 'probe: one fixed here-string, defined once, before launch' -Got ([string](($gfSrc.Length -gt 0) -and (([regex]::Matches($text0, 'Add-Type ')).Count -eq 1) -and ($text0.IndexOf('Add-Type -TypeDefinition $goFocusProbeSrc') -lt $text0.IndexOf('$p = Start-Process -FilePath $exe')))) -Want 'True'
Test-Row -Table 'go focus' -Row 'probe: no input, no focus change, no title or class' -Got ([string]($gfSrc -match 'SendInput|keybd_event|mouse_event|PostMessage|SendMessage|SetForegroundWindow|GetWindowText|GetClassName|AttachThreadInput|ShowWindow|SetWindowPos')) -Want 'False'
Test-Row -Table 'go focus' -Row 'probe failure refuses before launch' -Got ([string]$text0.Contains("throw 'refused: GO_FOCUS_PROBE:")) -Want 'True'
Test-Row -Table 'go focus' -Row 'timeout ends the run with GO_FOCUS_TIMEOUT, no go event' -Got ([string]($text0.Contains("`$reason = 'GO_FOCUS_TIMEOUT:") -and $text0.Contains("`$dirGoState = 'focus_timeout'"))) -Want 'True'
# G1: a run that never reaches the world ends at -MaxWaitWorldMinutes with WORLD_NOT_REACHED (summary stop_reason).
Test-Row -Table 'world wait' -Row 'world wait ends the run with WORLD_NOT_REACHED' -Got ([string]($text0.Contains("if (-not `$worldAt -and `$elapsed -ge `$MaxWaitWorldMinutes * 60) {") -and $text0.Contains("`$reason = `"WORLD_NOT_REACHED: the game did not reach the playable world after `$MaxWaitWorldMinutes minutes"))) -Want 'True'
Test-Row -Table 'world wait' -Row 'the old reason text is gone' -Got ([string]$text0.Contains("'world not reached in time'")) -Want 'False'
Test-Row -Table 'world wait' -Row 'MaxWaitWorldMinutes is an int parameter' -Got ([string]$text0.Contains('[int]$MaxWaitWorldMinutes = 45,')) -Want 'True'

# --- V1-2b (scope 6, C6): Get-OverheadArgsDecision -OverheadHostIdle, static rows ---------------------------------
$hiSet = @{ OverheadHostIdle = $true; Sweep = $true; ViceHook = $true }
$hi = @(
    @{ r = 'the exact host-idle set'; a = $hiSet; want = 'PROCEED' }
    @{ r = 'host idle, -FrameCap 0'; a = (New-OhArgs $hiSet @{ FrameCap = 0 }); want = 'PROCEED' }
    @{ r = 'host idle, -FrameCap 60'; a = (New-OhArgs $hiSet @{ FrameCap = 60 }); want = 'PROCEED' }
    @{ r = 'host idle, -FrameCap 120'; a = (New-OhArgs $hiSet @{ FrameCap = 120 }); want = 'PROCEED' }
    @{ r = 'host idle, -FrameCap 240'; a = (New-OhArgs $hiSet @{ FrameCap = 240 }); want = 'PROCEED' }
    @{ r = 'host idle without -SweepId'; a = (New-OhArgs $hiSet @{ Sweep = $false }); want = 'REFUSE' }
    @{ r = 'host idle without -ViceHook'; a = (New-OhArgs $hiSet @{ ViceHook = $false }); want = 'REFUSE' }
    @{ r = 'host idle with -Director'; a = (New-OhArgs $hiSet @{ Director = $true }); want = 'REFUSE' }
    @{ r = 'host idle with -Plan'; a = (New-OhArgs $hiSet @{ Plan = $true }); want = 'REFUSE' }
    @{ r = 'host idle with -PlanNonce'; a = (New-OhArgs $hiSet @{ PlanNonce = ('a' * 32) }); want = 'REFUSE' }
    @{ r = 'host idle with -PlanSha256'; a = (New-OhArgs $hiSet @{ PlanSha256 = ('f' * 64) }); want = 'REFUSE' }
    @{ r = 'host idle with -OmitEnvNonce'; a = (New-OhArgs $hiSet @{ OmitEnvNonce = $true }); want = 'REFUSE' }
    @{ r = 'host idle with one -ConsoleScript'; a = (New-OhArgs $hiSet @{ ConsoleScripts = 1 }); want = 'REFUSE' }
    @{ r = 'host idle with one -ExtraEnv pair'; a = (New-OhArgs $hiSet @{ ExtraEnvPairs = 1 }); want = 'REFUSE' }
    @{ r = 'host idle with -OverheadHooked (no -Director)'; a = (New-OhArgs $hiSet @{ OverheadHooked = $true }); want = 'REFUSE' }
    @{ r = 'host idle with -OverheadHooked and -Director'; a = (New-OhArgs $hiSet @{ OverheadHooked = $true; Director = $true }); want = 'REFUSE' }
    @{ r = 'host idle, -FrameCap 59'; a = (New-OhArgs $hiSet @{ FrameCap = 59 }); want = 'REFUSE' }
)
foreach ($c in $hi) {
    $a = $c.a
    $d = Get-OverheadArgsDecision -OverheadHooked ([bool]$a.OverheadHooked) -Sweep ([bool]$a.Sweep) -ViceHook ([bool]$a.ViceHook) -Director ([bool]$a.Director) -Plan ([bool]$a.Plan) -PlanNonce ([string]$a.PlanNonce) -PlanSha256 ([string]$a.PlanSha256) -OmitEnvNonce ([bool]$a.OmitEnvNonce) -ConsoleScripts ([int]$a.ConsoleScripts) -ExtraEnvPairs ([int]$a.ExtraEnvPairs) -FrameCap ([int]$a.FrameCap) -OverheadHostIdle ([bool]$a.OverheadHostIdle)
    Test-Row -Table 'overhead host-idle args' -Row $c.r -Got (Get-Verdict $d) -Want $c.want
}
$d = Get-OverheadArgsDecision -OverheadHooked $true -Sweep $true -ViceHook $true -Director $true -Plan $false -PlanNonce '' -PlanSha256 '' -OmitEnvNonce $false -ConsoleScripts 0 -ExtraEnvPairs 0 -FrameCap 0 -OverheadHostIdle $true
Test-Row -Table 'overhead host-idle args' -Row 'both switches: the exclusive refusal text' -Got $d -Want 'REFUSE: -OverheadHooked and -OverheadHostIdle are exclusive'
$d = Get-OverheadArgsDecision -OverheadHooked $false -Sweep $true -ViceHook $true -Director $true -Plan $false -PlanNonce '' -PlanSha256 '' -OmitEnvNonce $false -ConsoleScripts 0 -ExtraEnvPairs 0 -FrameCap 0 -OverheadHostIdle $true
Test-Row -Table 'overhead host-idle args' -Row 'with -Director: the refusal text' -Got $d -Want 'REFUSE: -OverheadHostIdle takes no -Director'
# Static (C6): the one call site passes -OverheadHostIdle last; the re-pinned throw is above; outside the function's
# own definition, $OverheadHostIdle appears only in the param block, that call and that throw.
Test-Row -Table 'static' -Row 'V1-2b: Get-OverheadArgsDecision call site ends with -OverheadHostIdle $OverheadHostIdle.IsPresent' -Got ([string](($ohCalls.Count -eq 1) -and $ohCalls[0].Extent.Text.EndsWith("-OverheadHostIdle `$OverheadHostIdle.IsPresent"))) -Want 'True'
Test-Row -Table 'static' -Row 'V1-2b: the V1-2a throw text is gone' -Got ([string]$text0.Contains("if (`$ViceHook -and -not `$OverheadHooked) {")) -Want 'False'
$ohDef = $top['Get-OverheadArgsDecision'].Extent
$hiVars = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.VariableExpressionAst] -and $x.VariablePath.UserPath -eq 'OverheadHostIdle' }, $true) | Where-Object { ($_.Extent.StartOffset -lt $ohDef.StartOffset) -or ($_.Extent.StartOffset -ge $ohDef.EndOffset) })
$hiThrow = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.IfStatementAst] -and $x.Extent.Text -ceq "if (`$ViceHook -and -not (`$OverheadHooked -or `$OverheadHostIdle)) { throw 'refused: -SweepId does not take -ViceHook' }" }, $true))
$inParam = @($hiVars | Where-Object { $_.Parent -is [System.Management.Automation.Language.ParameterAst] -and $_.Parent.Parent -eq $ast.ParamBlock })
$inCall = @($hiVars | Where-Object { ($ohCalls.Count -eq 1) -and ($_.Extent.StartOffset -ge $ohCalls[0].Extent.StartOffset) -and ($_.Extent.EndOffset -le $ohCalls[0].Extent.EndOffset) })
$inThrow = @($hiVars | Where-Object { ($hiThrow.Count -eq 1) -and ($_.Extent.StartOffset -ge $hiThrow[0].Extent.StartOffset) -and ($_.Extent.EndOffset -le $hiThrow[0].Extent.EndOffset) })
Test-Row -Table 'static' -Row 'V1-2b: $OverheadHostIdle outside its function only in the param block, the call and the throw' -Got ('{0} {1} {2} {3}' -f $hiVars.Count, $inParam.Count, $inCall.Count, $inThrow.Count) -Want '3 1 1 1'
# Text form too (no ${...}, $PSBoundParameters or Get-Variable use): outside the function, the name occurs only in
# the header comment line, the param line, the call (switch and variable) and the throw.
$ohText = $text0.Substring(0, $ohDef.StartOffset) + $text0.Substring($ohDef.EndOffset)
Test-Row -Table 'static' -Row 'V1-2b: the name OverheadHostIdle outside its function: header 1, param 1, call 2, throw 1' -Got ([string]([regex]::Matches($ohText, 'OverheadHostIdle', 'IgnoreCase')).Count) -Want '5'

# --- FIX-5: ViceHook shadow-copy cleanup (pure tables, static rows) ---------------------------------------------
$shP = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'
$shC = @([int64]0x10, [int64]0x10, [int64]0x10, [int64]0x10)
function New-ShEntry { param([string]$Name, $Attrs, $Sha) return [pscustomobject]@{ Name = $Name; Attrs = $Attrs; Sha256 = $Sha } }
$shAsi = New-ShEntry 'lbench-director.asi' ([int64]0x20) $shP
$sf = @(
    @{ r = 'S1 ours, pinned asi only'; n = '4242-1'; c = $shC; e = @($shAsi); want = 'REMOVE' }
    @{ r = 'S2 ours, empty folder'; n = '4242-1'; c = $shC; e = @(); want = 'REMOVE' }
    @{ r = 'S3 pid mismatch (4243-1)'; n = '4243-1'; c = $shC; e = @($shAsi); want = 'LEAVE: pid_mismatch' }
    @{ r = 'S4 pid prefix (42420-1)'; n = '42420-1'; c = $shC; e = @($shAsi); want = 'LEAVE: pid_mismatch' }
    @{ r = 'S5 suffix not digits (4242-1x)'; n = '4242-1x'; c = $shC; e = @($shAsi); want = 'LEAVE: pid_mismatch' }
    @{ r = 'S6 no pid (0)'; lp = 0; n = '0-1'; c = $shC; e = @($shAsi); want = 'LEAVE: no_pid' }
    @{ r = 'S7 game running'; gg = $false; n = '4242-1'; c = $shC; e = @($shAsi); want = 'LEAVE: game_running' }
    @{ r = 'S8 extra file'; n = '4242-1'; c = $shC; e = @($shAsi, (New-ShEntry 'x.txt' ([int64]0x20) $null)); want = 'LEAVE: extra_file' }
    @{ r = 'S9 name case differs (Lbench-director.asi)'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'Lbench-director.asi' ([int64]0x20) $shP)); want = 'LEAVE: extra_file' }
    @{ r = 'S10 wrong hash'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x20) ('f' * 64))); want = 'LEAVE: wrong_hash' }
    @{ r = 'S11 hash null'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x20) $null)); want = 'LEAVE: wrong_hash' }
    @{ r = 'S12 subdir'; n = '4242-1'; c = $shC; e = @($shAsi, (New-ShEntry 'sub' ([int64]0x10) $null)); want = 'LEAVE: subdir' }
    @{ r = 'S13 reparse in chain (temp folder)'; n = '4242-1'; c = @([int64]0x10, [int64]0x410, [int64]0x10, [int64]0x10); e = @($shAsi); want = 'LEAVE: not_plain' }
    @{ r = 'S14 folder itself a reparse point'; n = '4242-1'; c = @([int64]0x10, [int64]0x10, [int64]0x10, [int64]0x410); e = @($shAsi); want = 'LEAVE: not_plain' }
    @{ r = 'S15 entry file reparse'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x420) $shP)); want = 'LEAVE: not_plain' }
    @{ r = 'S16 entry junction (0x410)'; n = '4242-1'; c = $shC; e = @($shAsi, (New-ShEntry 'j' ([int64]0x410) $null)); want = 'LEAVE: not_plain' }
    @{ r = 'S17a offline bit'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x1020) $shP)); want = 'LEAVE: not_plain' }
    @{ r = 'S17b recall-on-open bit'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x40020) $shP)); want = 'LEAVE: not_plain' }
    @{ r = 'S17c recall-on-data bit'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' ([int64]0x400020) $shP)); want = 'LEAVE: not_plain' }
    @{ r = 'S18 chain entry unreadable (null)'; n = '4242-1'; c = @([int64]0x10, $null, [int64]0x10, [int64]0x10); e = @($shAsi); want = 'LEAVE: not_plain' }
    @{ r = 'S19 last chain entry not a folder'; n = '4242-1'; c = @([int64]0x10, [int64]0x10, [int64]0x10, [int64]0x20); e = @($shAsi); want = 'LEAVE: not_folder' }
    @{ r = 'S20 entry attrs null'; n = '4242-1'; c = $shC; e = @((New-ShEntry 'lbench-director.asi' $null $shP)); want = 'LEAVE: unreadable' }
    @{ r = 'S21 entries null'; n = '4242-1'; c = $shC; e = $null; want = 'LEAVE: unreadable' }
    @{ r = 'S22a pin uppercase'; pin = $shP.ToUpperInvariant(); n = '4242-1'; c = $shC; e = @($shAsi); want = 'LEAVE: no_pin' }
    @{ r = 'S22b pin 63 chars'; pin = $shP.Substring(1); n = '4242-1'; c = $shC; e = @($shAsi); want = 'LEAVE: no_pin' }
    @{ r = 'S23 name with trailing newline (4242-1 LF)'; n = "4242-1`n"; c = $shC; e = @($shAsi); want = 'LEAVE: pid_mismatch' }
)
foreach ($c in $sf) {
    $lp = 4242; if ($c.ContainsKey('lp')) { $lp = $c.lp }
    $gg = $true; if ($c.ContainsKey('gg')) { $gg = $c.gg }
    $pin = $shP; if ($c.ContainsKey('pin')) { $pin = $c.pin }
    Test-Row -Table 'shadow folder' -Row $c.r -Got (Get-VhShadowFolderDecision -LaunchedPid $lp -Name $c.n -ChainAttrs $c.c -Entries $c.e -PinnedSha $pin -GameGone $gg) -Want $c.want
}
$sr = @(
    @{ r = 'R1 empty-after, plain'; c = $shC; n = 0; want = 'REMOVE' }
    @{ r = 'R2 not empty after'; c = $shC; n = 2; want = 'KEEP: not_empty' }
    @{ r = 'R3 root reparse'; c = @([int64]0x10, [int64]0x10, [int64]0x10, [int64]0x410); n = 0; want = 'LEAVE: not_plain' }
    @{ r = 'R4 root not a folder'; c = @([int64]0x10, [int64]0x10, [int64]0x10, [int64]0x20); n = 0; want = 'LEAVE: not_folder' }
    @{ r = 'R5 count unreadable (-1)'; c = $shC; n = -1; want = 'LEAVE: unreadable' }
)
foreach ($c in $sr) { Test-Row -Table 'shadow root' -Row $c.r -Got (Get-VhShadowRootDecision -ChainAttrs $c.c -EntryCount $c.n) -Want $c.want }

# Static FIX-5 rows.
function Test-Fix5 { param([string]$Row, $Got, [string]$Want = 'True') Test-Row -Table 'static' -Row ('FIX-5: ' + $Row) -Got ([string]$Got) -Want $Want }
function Get-NearestTry { param($Node) for ($a = $Node.Parent; $null -ne $a; $a = $a.Parent) { if ($a -is [System.Management.Automation.Language.TryStatementAst]) { return $a } }; return $null }
function Get-BadVarCount {
    param($Node)
    $v = @($Node.FindAll({ param($x) $x -is [System.Management.Automation.Language.VariableExpressionAst] -and (@('_', 'PSItem', 'Error') -contains $x.VariablePath.UserPath) }, $true))
    $m = @($Node.FindAll({ param($x) $x -is [System.Management.Automation.Language.MemberExpressionAst] -and $x.Member.Extent.Text -eq 'Exception' }, $true))
    $t = 0; if ($Node.Extent.Text -match '\.Exception\b') { $t = 1 }
    return ($v.Count + $m.Count + $t)
}
function Test-ConstCatch {
    param($Try)
    if (($null -eq $Try) -or ($Try.CatchClauses.Count -ne 1) -or (-not $Try.CatchClauses[0].IsCatchAll)) { return $false }
    $body = $Try.CatchClauses[0].Body
    if ((Get-BadVarCount $body) -ne 0) { return $false }
    foreach ($w in @($body.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] }, $true))) {
        if ($w.GetCommandName() -ne 'Write-Host') { return $false }
        for ($k = 1; $k -lt $w.CommandElements.Count; $k++) { if ($w.CommandElements[$k] -isnot [System.Management.Automation.Language.StringConstantExpressionAst]) { return $false } }
    }
    return $true
}
$fxCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Invoke-VhShadowCleanup' }, $true))
$c2Call = @($fxCalls | Where-Object { (Get-IfConditionsAbove $_) -match [regex]::Escape('$p.HasExited') })
$c3Call = @($fxCalls | Where-Object { (Get-IfConditionsAbove $_) -ccontains '$suMarker' })
$c1Node = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.AssignmentStatementAst] -and $x.Left.Extent.Text -ceq "`$mk['game_pid']" }, $true))
$cleanTxt = $top['Invoke-VhShadowCleanup'].Body.Extent.Text
$plainBody = $top['Remove-VhPlainEntry'].Body
Test-Fix5 'Invoke-VhShadowCleanup has no -Recurse, Copy-Item, Move-Item, Rename-Item, Set-Content, Out-File, WriteAll or Write-Host' (-not ($cleanTxt -match '-Recurse|Copy-Item|Move-Item|Rename-Item|Set-Content|Out-File|WriteAll|Write-Host'))
Test-Fix5 'Invoke-VhShadowCleanup and Remove-VhPlainEntry have no Remove-Item' (-not (($cleanTxt + $plainBody.Extent.Text) -match 'Remove-Item'))
$cleanDel = @($top['Invoke-VhShadowCleanup'].Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $x.Member.Extent.Text -eq 'Delete' }, $true))
$cleanVia = @($top['Invoke-VhShadowCleanup'].Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Remove-VhPlainEntry' }, $true))
Test-Fix5 'Invoke-VhShadowCleanup deletes only through Remove-VhPlainEntry' (($cleanDel.Count -eq 0) -and (-not ($cleanTxt -match '::Delete|\.Delete\(')) -and ($cleanVia.Count -ge 2))
$pDel = @($plainBody.FindAll({ param($x) $x -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $x.Member.Extent.Text -eq 'Delete' }, $true))
$pFile = @($pDel | Where-Object { $_.Expression -is [System.Management.Automation.Language.TypeExpressionAst] -and $_.Expression.TypeName.FullName -eq 'IO.File' })
$pDir = @($pDel | Where-Object { $_.Expression -is [System.Management.Automation.Language.TypeExpressionAst] -and $_.Expression.TypeName.FullName -eq 'IO.Directory' })
$pAttrs = @($plainBody.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhPathAttrs' }, $true))
$pOk = ($pDel.Count -eq 2) -and ($pFile.Count -eq 1) -and ($pDir.Count -eq 1) -and ($pAttrs.Count -ge 1) -and
    ($pAttrs[0].Extent.StartOffset -lt $pFile[0].Extent.StartOffset) -and ($pAttrs[0].Extent.StartOffset -lt $pDir[0].Extent.StartOffset) -and
    ($pDir[0].Arguments.Count -eq 2) -and ($pDir[0].Arguments[1] -is [System.Management.Automation.Language.VariableExpressionAst]) -and ($pDir[0].Arguments[1].VariablePath.UserPath -eq 'false') -and
    ($pFile[0].Arguments.Count -eq 1)
Test-Fix5 'Remove-VhPlainEntry calls Get-VhPathAttrs before its only [IO.File]::Delete and its only [IO.Directory]::Delete, whose second argument is the literal $false' $pOk
$bad7 = 0; foreach ($n in $fix5Names) { $bad7 += (Get-BadVarCount $top[$n]) }
Test-Fix5 'the seven new functions have no $_, $PSItem, $Error or .Exception' (($fix5Names.Count -eq 7) -and ($bad7 -eq 0))
$c1Try = $null; if ($c1Node.Count -eq 1) { $c1Try = Get-NearestTry $c1Node[0] }
$c2Try = $null; if ($c2Call.Count -eq 1) { $c2Try = Get-NearestTry $c2Call[0] }
$c3Try = $null; if ($c3Call.Count -eq 1) { $c3Try = Get-NearestTry $c3Call[0] }
$c2In = ($null -ne $c2Try) -and $c2Try.Body.Extent.Text.Contains('Get-VhShadowRoots') -and $c2Try.Body.Extent.Text.Contains('Get-VhLarpAlive') -and $c2Try.Body.Extent.Text.Contains('GetProcessesByName')
$c3In = ($null -ne $c3Try) -and $c3Try.Body.Extent.Text.Contains('Read-VhMarkerPid -Path $marker') -and $c3Try.Body.Extent.Text.Contains('GetProcessById') -and $c3Try.Body.Extent.Text.Contains('GetProcessesByName') -and $c3Try.Body.Extent.Text.Contains('Get-VhShadowRoots')
$c1In = ($null -ne $c1Try) -and $c1Try.Body.Extent.Text.Contains('WriteAllBytes($marker')
Test-Fix5 '(c1), (c2) and (c3) each sit in one try whose catch writes only string constants and has no $_, $PSItem, $Error or .Exception' ($c1In -and $c2In -and $c3In -and (Test-ConstCatch $c1Try) -and (Test-ConstCatch $c2Try) -and (Test-ConstCatch $c3Try) -and $c1Try.CatchClauses[0].Body.Extent.Text.Contains("'vh_marker_pid_failed'"))
Test-Fix5 '(c2) catch adds vh_shadow_foreign and sets $vhUninstallFailed' (($null -ne $c2Try) -and $c2Try.CatchClauses[0].Body.Extent.Text.Contains("`$vhCodes += 'vh_shadow_foreign'") -and $c2Try.CatchClauses[0].Body.Extent.Text.Contains('$vhUninstallFailed = $true'))
$nameRe = @(foreach ($n in @('Get-VhShadowFolderDecision', 'Invoke-VhShadowCleanup')) { $top[$n].Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.StringConstantExpressionAst] -and $x.Value.Contains('[0-9]{1,10}') }, $true) })
Test-Fix5 'the shadow name regexes end in \z and contain no $ anchor' (($nameRe.Count -eq 2) -and (@($nameRe | Where-Object { $_.Value.EndsWith('\z') -and -not $_.Value.Contains('$') }).Count -eq 2))
$gpi = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $x.Member.Extent.Text -eq 'GetProcessById' }, $true))
$gpiOk = $false
if ($gpi.Count -eq 1) {
    $gt = Get-NearestTry $gpi[0]
    $gpiOk = ($null -ne $gt) -and ($gt.CatchClauses.Count -eq 2) -and ($gt.CatchClauses[0].CatchTypes.Count -eq 1) -and
        (@('System.ArgumentException', 'ArgumentException') -contains $gt.CatchClauses[0].CatchTypes[0].TypeName.FullName) -and
        ($gt.CatchClauses[0].Body.Extent.Text -ceq '{ $suPidGone = $true }') -and $gt.CatchClauses[1].IsCatchAll -and ($gt.CatchClauses[1].Body.Extent.Text -ceq '{ $suPidGone = $false }') -and
        $gt.Body.Extent.Text.Contains('$suPidGone = $false') -and (([regex]::Matches($text0, [regex]::Escape('$suPidGone = $true'))).Count -eq 1) -and
        ($null -ne $c3Try) -and ($gpi[0].Extent.StartOffset -gt $c3Try.Extent.StartOffset) -and ($gpi[0].Extent.EndOffset -lt $c3Try.Body.Extent.EndOffset)
}
Test-Fix5 'startup pre-step pid check uses GetProcessById and treats only ArgumentException as gone' $gpiOk
$cleanCmds = @($top['Invoke-VhShadowCleanup'].Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] }, $true) | ForEach-Object { $_.GetCommandName() })
Test-Fix5 'Invoke-VhShadowCleanup calls Get-VhShadowFolderDecision and Get-VhShadowRootDecision' (($cleanCmds -ccontains 'Get-VhShadowFolderDecision') -and ($cleanCmds -ccontains 'Get-VhShadowRootDecision'))
$rootsBody = $top['Get-VhShadowRoots'].Body
$rootsEnv = @($rootsBody.FindAll({ param($x) $x -is [System.Management.Automation.Language.VariableExpressionAst] -and $x.VariablePath.UserPath -match '^env:' }, $true) | ForEach-Object { $_.VariablePath.UserPath })
Test-Fix5 'Get-VhShadowRoots has no Write-Host and reads only TMP and TEMP' ((-not ($rootsBody.Extent.Text -match 'Write-Host')) -and ($rootsEnv.Count -eq 2) -and ($rootsEnv[0] -ceq 'env:TMP') -and ($rootsEnv[1] -ceq 'env:TEMP'))
$rt = $rootsBody.Extent.Text
$ri1 = $rt.IndexOf("`$v -cnotmatch '^[A-Za-z]:\\'"); $ri2 = $rt.IndexOf('[IO.Path]::GetFullPath($v)'); $ri3 = $rt.IndexOf('Get-VhPathChain -Path $r')
Test-Fix5 'Get-VhShadowRoots tests the raw value with ^[A-Za-z]:\\ before GetFullPath and calls Get-VhPathChain on the result' (($ri1 -ge 0) -and ($ri1 -lt $ri2) -and ($ri2 -lt $ri3))
$ws = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$pinAst = @($ast.EndBlock.Statements | Where-Object { $_ -is [System.Management.Automation.Language.AssignmentStatementAst] -and $_.Left.Extent.Text -ceq '$vhDirectorPin' -and $_.Right.Expression -is [System.Management.Automation.Language.StringConstantExpressionAst] })
$pinRs = [IO.File]::ReadAllText((Join-Path $ws 'crates\mbench-vicehook\src\pin.rs'))
$pinM = [regex]::Match($pinRs, 'pub const DIRECTOR_ASI_SHA256: Option<\[u8; 32\]> = Some\(\[([^\]]*)\]\);')
$pinHex = ''
if ($pinM.Success) { $bm = [regex]::Matches($pinM.Groups[1].Value, '0x([0-9a-fA-F]{2})'); if ($bm.Count -eq 32) { $pinHex = (($bm | ForEach-Object { $_.Groups[1].Value }) -join '').ToLowerInvariant() } }
$depM = [regex]::Match([IO.File]::ReadAllText((Join-Path $ws 'DEPENDENCIES.md')), '(?m)^\| lbench-director\.asi \| ([0-9a-f]{64}) \|')
Test-Fix5 '$vhDirectorPin equals pin.rs DIRECTOR_ASI_SHA256 and the DEPENDENCIES.md lbench-director.asi row' (($pinAst.Count -eq 1) -and ($pinHex.Length -eq 64) -and $depM.Success -and ($pinAst[0].Right.Expression.Value -ceq $pinHex) -and ($depM.Groups[1].Value -ceq $pinHex))
$pinVars = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.VariableExpressionAst] -and $x.VariablePath.UserPath -eq 'vhDirectorPin' }, $true))
$pinPlaced = @($pinVars | Where-Object { $v = $_; (($pinAst.Count -eq 1) -and ($v.Parent -eq $pinAst[0])) -or (@($fxCalls | Where-Object { ($v.Extent.StartOffset -ge $_.Extent.StartOffset) -and ($v.Extent.EndOffset -le $_.Extent.EndOffset) }).Count -eq 1) })
$pinGot = [string]$pinVars.Count; if ($pinPlaced.Count -ne $pinVars.Count) { $pinGot += ' (misplaced)' }
$pinTxt = ([regex]::Matches($text0, 'vhDirectorPin', 'IgnoreCase')).Count
if ($pinTxt -ne $pinVars.Count) { $pinGot += ' (text ' + $pinTxt + ')' }
Test-Fix5 '$vhDirectorPin occurs at the assignment and the two cleanup calls only' $pinGot '3'
Test-Fix5 'Invoke-VhShadowCleanup call sites' $fxCalls.Count '2'
$iSuDir = Get-StmtIndex { param($x) $x.Extent.Text.StartsWith('$suDir = Get-DirectorLeftoverDecision') }
$iPre = Get-StmtIndex { param($x) ($x -is [System.Management.Automation.Language.IfStatementAst]) -and ($x.Clauses[0].Item1.Extent.Text -ceq '$suMarker') -and $x.Extent.Text.Contains('Invoke-VhShadowCleanup') }
$iSuSt = Get-StmtIndex { param($x) $x.Extent.Text.Contains('Get-VhState') }
$preOk = ($iSuDir -ge 0) -and ($top2[$iSuDir + 1].Extent.Text.Contains("'refused: ' + `$suDir")) -and ($iSuDir + 1 -lt $iPre) -and ($iPre -lt $iSuSt) -and $top2[$iSuSt].Extent.Text.StartsWith('$suState = Get-VhState')
Test-Fix5 'startup pre-step after the Director leftover refusal and before the first startup Get-VhState' $preOk
$c3Conds = @(); if ($c3Call.Count -eq 1) { $c3Conds = @(Get-IfConditionsAbove $c3Call[0]) }
$c3Guard = ($c3Conds.Count -ge 1) -and $c3Conds[0].Contains('(-not $PlanOnly)') -and $c3Conds[0].Contains('$suMarker') -and $c3Conds[0].Contains('($suPid -gt 0)') -and $c3Conds[0].Contains('(-not $suAnyLarp)') -and $c3Conds[0].Contains('$suPidGone') -and
    ($c3Conds -ccontains '$suMarker') -and (([regex]::Matches($text0, [regex]::Escape("try { `$suAnyLarp = `$false; foreach (`$gn in @(@(`$script:procNames) + @('larp') | Select-Object -Unique)) { if (([Diagnostics.Process]::GetProcessesByName([string]`$gn)).Length -gt 0) { `$suAnyLarp = `$true } } } catch { `$suAnyLarp = `$true }"))).Count -eq 1)
Test-Fix5 'startup pre-step guarded by -not $PlanOnly, the marker, a marker pid and no larp process' $c3Guard
$finTry = @($ast.EndBlock.Statements | Where-Object { $_ -is [System.Management.Automation.Language.TryStatementAst] -and $null -ne $_.Finally -and $_.Finally.Extent.Text.Contains('Invoke-VhRemoval -Mods $mods -CopyTo $vhDir') })
$finOk = $false
if (($finTry.Count -eq 1) -and ($c2Call.Count -eq 1)) {
    $fin = $finTry[0].Finally
    $oRem = $fin.Extent.StartOffset + $fin.Extent.Text.IndexOf('Invoke-VhRemoval -Mods $mods -CopyTo $vhDir')
    $oS8 = $fin.Extent.StartOffset + $fin.Extent.Text.IndexOf('$after = Get-VhState')
    $c2Conds = @(Get-IfConditionsAbove $c2Call[0])
    $finOk = ($c2Call[0].Extent.StartOffset -gt $oRem) -and ($c2Call[0].Extent.EndOffset -lt $oS8) -and ($c2Call[0].Extent.StartOffset -gt $fin.Extent.StartOffset) -and
        $c2Conds[0].Contains('-not $vhAlive') -and $c2Conds[0].Contains('$p.HasExited') -and $c2Conds[0].Contains('((Get-VhLarpAlive).Count -eq 0)') -and $c2Conds[0].Contains('-not $vhAnyLarp') -and
        (([regex]::Matches($text0, [regex]::Escape("try { `$vhAnyLarp = `$false; foreach (`$gn in @(@(`$script:procNames) + @('larp') | Select-Object -Unique)) { if (([Diagnostics.Process]::GetProcessesByName([string]`$gn)).Length -gt 0) { `$vhAnyLarp = `$true } } } catch { `$vhAnyLarp = `$true }"))).Count -eq 1)
}
Test-Fix5 'finally cleanup after Invoke-VhRemoval and before step 8 Get-VhState, guarded by $p.HasExited, Get-VhLarpAlive and an any-path larp query' $finOk
$spCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Start-Process' }, $true))
$c1Ok = ($c1Node.Count -eq 1) -and ($spCalls.Count -eq 1) -and ($c1Node[0].Extent.StartOffset -gt $spCalls[0].Extent.StartOffset) -and
    ($c1Node[0].Extent.StartOffset -lt $text0.IndexOf('Write-Host "started pid')) -and ((Get-IfConditionsAbove $c1Node[0]) -ccontains '$vhMarkerWritten') -and
    ($c1Node[0].Right.Extent.Text -ceq '[int64]$p.Id')
Test-Fix5 'marker game_pid rewrite after Start-Process' $c1Ok
$sumVh = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.AssignmentStatementAst] -and $x.Left.Extent.Text -ceq "`$summary['vicehook']" }, $true))
$sumOk = ($sumVh.Count -eq 1)
foreach ($k in @('shadow_removed', 'shadow_left', 'shadow_failures', 'shadow_root_removed', 'shadow_checked')) { if ($sumOk -and -not $sumVh[0].Right.Extent.Text.Contains($k + ' = ')) { $sumOk = $false } }
Test-Fix5 'summary vicehook has shadow_removed, shadow_left, shadow_failures, shadow_root_removed, shadow_checked' $sumOk

# --- V1-5b.VS: larp.exe fixture filter (SECVS-10), END-aware soak (SECVS-11), go event (SECVS-3) -------------
$vsT = 'C:\Users\u\AppData\Local\Temp'
$vsGood = 'aa' * 32
$vsGame = 'bb' * 32
$vsPins = @($vsGame, ('cc' * 32))
$vsFx = @(
    @{ r = 'main install path blocks'; p = 'C:\Games\DemoGame\main\bin\larp.exe'; t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'test copy path blocks'; p = 'C:\Games\DemoGame\test\Larp\bin\larp.exe'; t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'fixture allowed'; p = ($vsT + '\lbench-test-1a2b\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'FIXTURE' }
    @{ r = 'fixture nested allowed'; p = ($vsT + '\lbench-test-x\bin\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'FIXTURE' }
    @{ r = 'fixture case-insensitive prefix'; p = ($vsT.ToUpperInvariant() + '\LBENCH-TEST-ab\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'FIXTURE' }
    @{ r = 'null path blocks'; p = $null; t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'empty path blocks'; p = ''; t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'bare lbench-test-\ blocks'; p = ($vsT + '\lbench-test-\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'lbench-test-x without a file below blocks'; p = ($vsT + '\lbench-test-x'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'lbench-testx (no dash) blocks'; p = ($vsT + '\lbench-testx\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'sibling of TEMP blocks'; p = ($vsT + '2\lbench-test-a\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = '8.3 TEMP, long path: no hole'; p = ($vsT + '\lbench-test-a\larp.exe'); t = 'C:\Users\U~1\AppData\Local\Temp'; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = '8.3 TEMP, 8.3 path: no hole'; p = 'C:\Users\U~1\AppData\Local\Temp\lbench-test-a\larp.exe'; t = 'C:\Users\U~1\AppData\Local\Temp'; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = '8.3 fixture folder name blocks'; p = ($vsT + '\LBENCH~1\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'dot-dot escape blocks'; p = ($vsT + '\lbench-test-a\..\..\x\larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'forward slash blocks'; p = ($vsT + '\lbench-test-a/larp.exe'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'stream name blocks'; p = ($vsT + '\lbench-test-a\larp.exe:x'); t = $vsT; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'UNC path blocks'; p = '\\srv\t\lbench-test-a\larp.exe'; t = '\\srv\t'; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'real game hash under the fixture prefix blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $vsT; h = $vsGame; g = $vsPins; want = 'COUNTS' }
    @{ r = 'unreadable image (null hash) blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $vsT; h = $null; g = $vsPins; want = 'COUNTS' }
    @{ r = 'upper-case hash blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $vsT; h = $vsGood.ToUpperInvariant(); g = $vsPins; want = 'COUNTS' }
    @{ r = 'no game hash to compare blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $vsT; h = $vsGood; g = @(); want = 'COUNTS' }
    @{ r = 'only malformed game hashes blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $vsT; h = $vsGood; g = @('xyz', $null); want = 'COUNTS' }
    @{ r = 'null TEMP blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = $null; h = $vsGood; g = $vsPins; want = 'COUNTS' }
    @{ r = 'TEMP with trailing \ blocks'; p = ($vsT + '\lbench-test-a\larp.exe'); t = ($vsT + '\'); h = $vsGood; g = $vsPins; want = 'COUNTS' }
)
foreach ($c in $vsFx) {
    $d = Get-VhLarpFixtureDecision -Path $c.p -TempLong $c.t -Sha256 $c.h -GameShas $c.g
    if ($d.StartsWith('COUNTS')) { $d = 'COUNTS' }
    Test-Row -Table 'vs larp fixture' -Row $c.r -Got $d -Want $c.want
}
$vsFxOk = [pscustomobject]@{ Path = ($vsT + '\lbench-test-a\larp.exe'); Sha256 = $vsGood }
$vsReal = [pscustomobject]@{ Path = 'C:\Games\DemoGame\test\Larp\bin\larp.exe'; Sha256 = $vsGame }
$vsNull = [pscustomobject]@{ Path = $null; Sha256 = $null }
Test-Row -Table 'vs larp running' -Row 'no larp' -Got (Get-VhLarpRunningDecision -Procs @() -TempLong $vsT -GameShas $vsPins) -Want 'PROCEED'
Test-Row -Table 'vs larp running' -Row 'fixtures only' -Got (Get-VhLarpRunningDecision -Procs @($vsFxOk, $vsFxOk) -TempLong $vsT -GameShas $vsPins) -Want 'PROCEED'
Test-Row -Table 'vs larp running' -Row 'fixture + test copy' -Got (Get-VhLarpRunningDecision -Procs @($vsFxOk, $vsReal) -TempLong $vsT -GameShas $vsPins) -Want 'RUNNING'
Test-Row -Table 'vs larp running' -Row 'unreadable process' -Got (Get-VhLarpRunningDecision -Procs @($vsNull) -TempLong $vsT -GameShas $vsPins) -Want 'RUNNING'
Test-Row -Table 'vs larp running' -Row 'null entry' -Got (Get-VhLarpRunningDecision -Procs @($vsFxOk, $null) -TempLong $vsT -GameShas $vsPins) -Want 'RUNNING'
Test-Row -Table 'vs larp running' -Row 'null list' -Got (Get-VhLarpRunningDecision -Procs $null -TempLong $vsT -GameShas $vsPins) -Want 'RUNNING'
# Static (SECVS-10): the filter is applied at the preflight check only; the other larp checks are unchanged.
$vsLr = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhLarpRunningDecision' }, $true))
$vsLrOk = ($vsLr.Count -eq 1) -and $text0.Contains("try { `$larpRun = Get-VhLarpRunningDecision -Procs (Get-VhLarpProcFacts) -TempLong ([IO.Path]::GetTempPath().TrimEnd('\')) -GameShas (Get-VhGameExeShas -TestExe `$exe) } catch { `$larpRun = 'RUNNING' }") -and
    $text0.Contains("if (`$larpRun -cne 'PROCEED') { throw 'refusing: a larp.exe is already running' }") -and ($text0.IndexOf('$larpRun = ''RUNNING''') -lt $text0.IndexOf('try { $larpRun = Get-VhLarpRunningDecision'))
Test-Row -Table 'static' -Row 'VS: one larp filter call site, fail closed to RUNNING, same refusal text' -Got ([string]$vsLrOk) -Want 'True'
Test-Row -Table 'static' -Row 'VS: the old preflight larp check is gone' -Got ([string]$text0.Contains("if (Get-Process -Name larp -ErrorAction SilentlyContinue) { throw")) -Want 'False'
$vsOther = (([regex]::Matches($text0, [regex]::Escape("`$suLarp = (@(Get-Process -Name `$script:procName -ErrorAction SilentlyContinue)).Count -gt 0"))).Count -eq 1) -and
    (([regex]::Matches($text0, [regex]::Escape("Get-Process -Name `$pn -ErrorAction SilentlyContinue | Where-Object { Test-VhUnderRoot -Path ([string]`$_.Path) -Root `$here } | Stop-Process -Force"))).Count -eq 1)
Test-Row -Table 'static' -Row 'VS: startup larp check and kill use the profile process names' -Got ([string]$vsOther) -Want 'True'
$vsLpf = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhLarpProcFacts' }, $true))
Test-Row -Table 'static' -Row 'VS: Get-VhLarpProcFacts one call site' -Got ([string]$vsLpf.Count) -Want '1'

# SECVS-11: END-aware soak end.
$vsEnd = @(
    @{ r = 'END line'; t = "LBDIRECTOR 1`n4 START hook=000600 build=1`n90000 END`n"; want = 'END' }
    @{ r = 'REFUSE line'; t = "LBDIRECTOR 1`n6144 REFUSE THREAD_LOST`n"; want = 'END' }
    @{ r = 'REFUSE TIMEOUT at t 0'; t = "0 REFUSE TIMEOUT`n"; want = 'END' }
    @{ r = 'partial END line (no LF)'; t = "LBDIRECTOR 1`n90000 END"; want = 'NONE' }
    @{ r = 'embedded END'; t = "12 SCENE 0 END`n13 XEND`n14 ENDX`n x 15 END`n"; want = 'NONE' }
    @{ r = 'END with CR'; t = "90000 END`r`n"; want = 'NONE' }
    @{ r = 'END with trailing space'; t = "90000 END `n"; want = 'NONE' }
    @{ r = 'leading zero time'; t = "090000 END`n"; want = 'NONE' }
    @{ r = '11-digit time'; t = "12345678901 END`n"; want = 'NONE' }
    @{ r = 'REFUSE lower case'; t = "5 REFUSE timeout`n"; want = 'NONE' }
    @{ r = 'REFUSE no code'; t = "5 REFUSE `n"; want = 'NONE' }
    @{ r = 'REFUSE code 41 chars'; t = ("5 REFUSE A" + ('B' * 40) + "`n"); want = 'NONE' }
    @{ r = 'REFUSE code 40 chars'; t = ("5 REFUSE A" + ('B' * 39) + "`n"); want = 'END' }
    @{ r = 'DORMANT is not END'; t = "5 DORMANT HOST_LOST`n"; want = 'NONE' }
    @{ r = 'unreadable (null)'; t = $null; want = 'NONE' }
    @{ r = 'empty'; t = ''; want = 'NONE' }
)
foreach ($c in $vsEnd) { Test-Row -Table 'vs director end' -Row $c.r -Got (Get-DirectorEndLineDecision -Text $c.t) -Want $c.want }
# V1-8 MO-1c: VsMotion runs (`pack run --probe vs-motion`) use the same -Director -Plan path; the probe step travels
# only inside the compiled plan. The motion lines never end the soak; the motion refusals (SECMO-1/-3/-17) do.
$moLog = "LBDIRECTOR 1`n40 ARMED records=20 scenes=1 probe=1`n41 GO`n5001 SCENE 0 CAMERA`n8001 SCENE 0 SETTLE`n68001 SCENE 0 MEASURE_OPEN`n128001 SCENE 0 MEASURE_CLOSE`n128001 WINDOW 0 game_ms=60000 qpc_ms=60001 qpc0_ms=123456789012`n128002 MOTION 0 ticks=28800 frames=28800 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0`n128004 TEARDOWN 0 1`n"
$moEnd = @(
    @{ r = 'motion log without END'; t = $moLog; want = 'NONE' }
    @{ r = 'motion log with END'; t = ($moLog + "128100 END`n"); want = 'END' }
    @{ r = 'MOTION line'; t = "128002 MOTION 0 ticks=1 frames=1 readbacks=0 dev_max_dm=0 off_ms=0 exhausted=1`n"; want = 'NONE' }
    @{ r = 'SKIP CAMERA_NOT_RENDERING'; t = "15001 SKIP 0 CAMERA_NOT_RENDERING`n"; want = 'NONE' }
    @{ r = 'WINDOW with qpc0_ms'; t = "128001 WINDOW 0 game_ms=60000 qpc_ms=60001 qpc0_ms=123456789012`n"; want = 'NONE' }
    @{ r = 'WINDOW with qpc0_ms and clamp_ms (0.1.1)'; t = "128001 WINDOW 0 game_ms=57808 qpc_ms=60018 qpc0_ms=123456789012 clamp_ms=2209`n"; want = 'NONE' }
    @{ r = 'REFUSE ARG_DOMAIN (SECMO-1)'; t = ($moLog + "70000 REFUSE ARG_DOMAIN`n"); want = 'END' }
    @{ r = 'REFUSE PATH_SHAPE (SECMO-3)'; t = "57 REFUSE PATH_SHAPE`n"; want = 'END' }
    @{ r = 'REFUSE INTERNAL (SECMO-17)'; t = "9000 REFUSE INTERNAL`n"; want = 'END' }
    @{ r = 'DORMANT PATH_SHAPE is not END'; t = "57 DORMANT PATH_SHAPE`n"; want = 'NONE' }
)
foreach ($c in $moEnd) { Test-Row -Table 'vs-motion director end' -Row $c.r -Got (Get-DirectorEndLineDecision -Text $c.t) -Want $c.want }
$moText = [IO.File]::ReadAllText($target)
Test-Row -Table 'static' -Row 'vs-motion: run-test.ps1 names no probe step (the step is inside the plan only)' -Got ([string](($moText -cmatch 'vs-motion|VsMotion|vs-base|VsBase|ld3-smoke|LD3Smoke'))) -Want 'False'
Test-Row -Table 'vs soak end' -Row 'not seen' -Got (Get-DirectorSoakEndDecision -EndSeenAt -1 -Elapsed 5000) -Want 'CONTINUE'
Test-Row -Table 'vs soak end' -Row '4 s after' -Got (Get-DirectorSoakEndDecision -EndSeenAt 300 -Elapsed 304) -Want 'CONTINUE'
Test-Row -Table 'vs soak end' -Row '5 s after' -Got (Get-DirectorSoakEndDecision -EndSeenAt 300 -Elapsed 305) -Want 'END_SOAK'
Test-Row -Table 'vs soak end' -Row 'seen at 0 s, 5 s' -Got (Get-DirectorSoakEndDecision -EndSeenAt 0 -Elapsed 5) -Want 'END_SOAK'
# SECVS-3: go decision.
Test-Row -Table 'vs go' -Row 'world not reached' -Got (Get-DirectorGoDecision -WorldAt -1 -Elapsed 900 -Done $false) -Want 'WAIT'
Test-Row -Table 'vs go' -Row '29 s after world' -Got (Get-DirectorGoDecision -WorldAt 200 -Elapsed 229 -Done $false) -Want 'WAIT'
Test-Row -Table 'vs go' -Row '30 s after world' -Got (Get-DirectorGoDecision -WorldAt 200 -Elapsed 230 -Done $false) -Want 'GO'
Test-Row -Table 'vs go' -Row 'already done' -Got (Get-DirectorGoDecision -WorldAt 200 -Elapsed 500 -Done $true) -Want 'WAIT'
# SECVS-14 (amended): -Director -Plan input script taps A only up to 110 s; go at max(world + 30 s, last tap + 5 s).
$isDir = Get-VhInputScriptLines -DirectorPlan $true
$isDirTaps = @($isDir | Where-Object { $_ -cmatch '^\d+s press A\z' } | ForEach-Object { [int]($_ -replace 's press A$', '') })
Test-Row -Table 'vs taps' -Row 'director plan: no tap after 110 s, last tap 110 s' -Got ('{0} {1} {2} {3}' -f @($isDirTaps | Where-Object { $_ -gt 110 }).Count, (Get-VhInputScriptLastTap -Lines $isDir), $isDirTaps.Count, $isDirTaps[0]) -Want '0 110 21 10'
Test-Row -Table 'vs taps' -Row 'director plan: every non-comment line is a tap' -Got ([string](@($isDir | Where-Object { -not $_.StartsWith('#') }).Count -eq $isDirTaps.Count)) -Want 'True'
$isOld = @('# lbench: tap A through the title screens (open-loop)')
for ($s = 10; $s -le 600; $s += 5) { $isOld += "${s}s press A" }
for ($s = 610; $s -le 1500; $s += 10) { $isOld += "${s}s press A" }
$isPlain = Get-VhInputScriptLines -DirectorPlan $false
Test-Row -Table 'vs taps' -Row 'plain run: tap script unchanged (10..600 s by 5, 610..1500 s by 10)' -Got ('{0} {1} {2}' -f $isPlain.Count, (Get-TextSha ($isPlain -join "`n")), (Get-VhInputScriptLastTap -Lines $isPlain)) -Want ('{0} {1} 1500' -f $isOld.Count, (Get-TextSha ($isOld -join "`n")))
Test-Row -Table 'vs taps' -Row 'last tap: no taps -> -1' -Got ([string](Get-VhInputScriptLastTap -Lines @('# only a comment'))) -Want '-1'
# FIX 4a: an existing menu.txt is replaced only when it is the tool's own (the canonical Rust/lab default
# MENU_TXT or a script this tool generated); a user-edited file is kept untouched.
Test-Row -Table 'vs taps' -Row 'clean-profile default MENU_TXT is replaceable by the tool tap script' -Got ([string](Test-VhInputScriptReplaceable -Lines @('# lbench lab input script (v0 placeholder: no scripted input)') -LastTap (Get-VhInputScriptLastTap -Lines @('# lbench lab input script (v0 placeholder: no scripted input)')))) -Want 'True'
Test-Row -Table 'vs taps' -Row 'generated plain tap script is replaceable' -Got ([string](Test-VhInputScriptReplaceable -Lines $isPlain -LastTap (Get-VhInputScriptLastTap -Lines $isPlain))) -Want 'True'
Test-Row -Table 'vs taps' -Row 'generated -Director -Plan tap script is replaceable' -Got ([string](Test-VhInputScriptReplaceable -Lines $isDir -LastTap (Get-VhInputScriptLastTap -Lines $isDir))) -Want 'True'
Test-Row -Table 'vs taps' -Row 'user-edited menu.txt is kept untouched' -Got ([string](Test-VhInputScriptReplaceable -Lines @('# my own script', '10s press A') -LastTap (Get-VhInputScriptLastTap -Lines @('# my own script', '10s press A')))) -Want 'False'
Test-Row -Table 'vs taps' -Row 'empty menu.txt is kept untouched' -Got ([string](Test-VhInputScriptReplaceable -Lines @() -LastTap -1)) -Want 'False'
Test-Row -Table 'vs taps' -Row 'last tap: unknown line -> never (fail closed)' -Got ([string](Get-VhInputScriptLastTap -Lines @('10s press A', '20s press B'))) -Want '1000000000'
Test-Row -Table 'vs go' -Row 'world early (60 s): 114 s (last tap 110) waits' -Got (Get-DirectorGoDecision -WorldAt 60 -Elapsed 114 -Done $false -LastTapS 110) -Want 'WAIT'
Test-Row -Table 'vs go' -Row 'world early (60 s): go at last tap + 5 = 115 s' -Got (Get-DirectorGoDecision -WorldAt 60 -Elapsed 115 -Done $false -LastTapS 110) -Want 'GO'
Test-Row -Table 'vs go' -Row 'world late (200 s): 229 s waits (last tap 150)' -Got (Get-DirectorGoDecision -WorldAt 200 -Elapsed 229 -Done $false -LastTapS 150) -Want 'WAIT'
Test-Row -Table 'vs go' -Row 'world late (200 s): go at world + 30 = 230 s' -Got (Get-DirectorGoDecision -WorldAt 200 -Elapsed 230 -Done $false -LastTapS 110) -Want 'GO'
Test-Row -Table 'vs go' -Row 'world at 85 s: both bounds 115 s' -Got ((Get-DirectorGoDecision -WorldAt 85 -Elapsed 114.9 -Done $false -LastTapS 110) + ' ' + (Get-DirectorGoDecision -WorldAt 85 -Elapsed 115 -Done $false -LastTapS 110)) -Want 'WAIT GO'
Test-Row -Table 'vs go' -Row 'unknown script line (last tap 1e9): never go' -Got (Get-DirectorGoDecision -WorldAt 60 -Elapsed 100000 -Done $false -LastTapS 1e9) -Want 'WAIT'
# Static (SECVS-3, SECVS-11): both only under if ($Director -and $Plan) in the soak loop; the handle is disposed
# after the kill in finally; the go name is never printed; the log is opened read-only and never written.
$vsGoCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'New-DirectorGoEvent' }, $true))
$vsEndCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and ($x.GetCommandName() -ceq 'Get-DirectorEndLineDecision' -or $x.GetCommandName() -ceq 'Get-DirectorSoakEndDecision' -or $x.GetCommandName() -ceq 'Read-DirectorLogHead' -or $x.GetCommandName() -ceq 'Get-DirectorGoDecision') }, $true))
$vsGuarded = ($vsGoCalls.Count -eq 1) -and ($vsEndCalls.Count -eq 4) -and (@(@($vsGoCalls) + @($vsEndCalls) | Where-Object { (Get-IfConditionsAbove $_) -ccontains '$Director -and $Plan' }).Count -eq 5)
Test-Row -Table 'static' -Row 'VS: go event and END soak only under if ($Director -and $Plan)' -Got ([string]$vsGuarded) -Want 'True'
# Static: the run writes Get-VhInputScriptLines' lines (director plan iff -Director -Plan) and the go call passes their last tap.
$isWrite = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhInputScriptLines' }, $true))
$isText = [IO.File]::ReadAllText($target)
$isOk = ($isWrite.Count -eq 1) -and ($isWrite[0].Extent.Text -ceq 'Get-VhInputScriptLines -DirectorPlan ([bool]($Director -and $Plan))') -and
    ($isText.Contains("`$lines = Get-VhInputScriptLines -DirectorPlan ([bool](`$Director -and `$Plan))")) -and
    ($isText.Contains("`$lastTapS = Get-VhInputScriptLastTap -Lines `$scriptLines`nif (`$writeInput) { [IO.File]::WriteAllLines(`$script, `$lines) }")) -and
    ($isText.Contains("Write-Host 'input script: keeping the existing menu.txt'")) -and
    (@($vsEndCalls | Where-Object { $_.GetCommandName() -ceq 'Get-DirectorGoDecision' -and $_.Extent.Text.Contains('-LastTapS $lastTapS') }).Count -eq 1) -and
    (@([regex]::Matches($isText, 'press A')).Count -eq 5) -and (@([regex]::Matches($isText, '\$lastTapS')).Count -eq 2)
Test-Row -Table 'static' -Row 'VS: input script from Get-VhInputScriptLines (director plan iff -Director -Plan), go call passes its last tap' -Got ([string]$isOk) -Want 'True'
$vsFin = @($ast.EndBlock.Statements | Where-Object { $_ -is [System.Management.Automation.Language.TryStatementAst] -and $null -ne $_.Finally -and $_.Finally.Extent.Text.Contains('taskkill.exe') })
$vsDisp = $false
if ($vsFin.Count -eq 1) { $ft = $vsFin[0].Finally.Extent.Text; $vsDisp = ($ft.IndexOf('$dirGo.Dispose()') -gt $ft.IndexOf('taskkill.exe')) -and ($ft.IndexOf('$dirGo.Dispose()') -gt $ft.IndexOf("Write-Host 'warning: kill step failed'")) -and ($ft.IndexOf('$dirGo.Dispose()') -lt $ft.IndexOf('$vhAlive = $false')) }
Test-Row -Table 'static' -Row 'VS: go handle disposed in finally after the kill step' -Got ([string]$vsDisp) -Want 'True'
$vsGoBody = $top['New-DirectorGoEvent'].Body.Extent.Text
Test-Row -Table 'static' -Row 'VS: go event needs createdNew; a pre-existing name is closed, never kept' -Got ([string]($vsGoBody.Contains('[ref]$created)') -and $vsGoBody.Contains("if (-not `$created) {") -and $vsGoBody.Contains('$h.Dispose()') -and -not $vsGoBody.Contains('.Set()'))) -Want 'True'
$vsNamePrinted = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Write-Host' -and ($x.Extent.Text -match 'lbench-go|PlanNonce|\$Nonce') }, $true)).Count
Test-Row -Table 'static' -Row 'VS: the go event name and nonce are never printed' -Got ([string]$vsNamePrinted) -Want '0'
Test-Row -Table 'static' -Row 'VS: the go name appears once' -Got ([string]([regex]::Matches($text0, [regex]::Escape("'Local\lbench-go-'"))).Count) -Want '1'
$vsRd = $top['Read-DirectorLogHead'].Body.Extent.Text
Test-Row -Table 'static' -Row 'VS: Director log read-only, ReadWrite|Delete sharing, 256 KiB, no write/delete' -Got ([string]($vsRd.Contains('[IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)') -and $vsRd.Contains('262144') -and -not ($vsRd -match '\.Write\(|WriteAll|Delete\(|Remove-Item|Truncate|SetLength|Set-Content|Out-File|FileAccess\]::(Write|ReadWrite)'))) -Want 'True'
Test-Row -Table 'static' -Row 'VS: END detection reads the Director log each pass until first seen' -Got ([string]$text0.Contains("if ((`$dirEndAt -lt 0) -and ((Get-DirectorEndLineDecision -Text (Read-DirectorLogHead -Path `$dirLogPath)) -ceq 'END')) {")) -Want 'True'
# S-RUN rule 8: the GO decision now marks the go as due; the event is created only on the focus gate's GO after that.
Test-Row -Table 'static' -Row 'VS: go creation on the GO decision only (then the S-RUN focus gate)' -Got ([string]($text0.Contains("-Elapsed `$elapsed -Done (`$dirGoState -cne 'not_created')) -ceq 'GO')) {") -and $text0.Contains("if (`$fgDec -ceq 'GO') {`n                    `$g = New-DirectorGoEvent -Nonce `$PlanNonce") -and ([regex]::Matches($text0, 'New-DirectorGoEvent -Nonce').Count -eq 1))) -Want 'True'
Test-Row -Table 'static' -Row 'VS: the Director log path is mods\lbench-director.log' -Got ([string]$text0.Contains("`$dirLogPath = Join-Path `$mods 'lbench-director.log'")) -Want 'True'
Test-Row -Table 'static' -Row 'VS: soak end reason director end' -Got ([string]$text0.Contains("-ceq 'END_SOAK') { `$reason = 'director end'; break }")) -Want 'True'

# --- Phase 1: presets (closed table, path refusal, apply text, restore, env override) --------------
$pv = Get-PresetValues -Preset '1440p-native-fg-off'
Test-Row -Table 'preset' -Row 'table: 1440p-native-fg-off' -Got (($pv.Keys | ForEach-Object { $_ + '=' + $pv[$_] }) -join ',') -Want 'resolution=2560x1440,upscaler_mode=native,frame_generation=off'
$pv = Get-PresetValues -Preset '1440p-quality-fg-on'
Test-Row -Table 'preset' -Row 'table: 1440p-quality-fg-on' -Got (($pv.Keys | ForEach-Object { $_ + '=' + $pv[$_] }) -join ',') -Want 'resolution=2560x1440,upscaler_mode=quality,frame_generation=2x'
$pv = Get-PresetValues -Preset '1080p-quality-fg-off'
Test-Row -Table 'preset' -Row 'table: 1080p-quality-fg-off' -Got (($pv.Keys | ForEach-Object { $_ + '=' + $pv[$_] }) -join ',') -Want 'resolution=1920x1080,upscaler_mode=quality,frame_generation=off'
$pv = Get-PresetValues -Preset '4k-balanced-fg-off'
Test-Row -Table 'preset' -Row 'table: 4k-balanced-fg-off' -Got (($pv.Keys | ForEach-Object { $_ + '=' + $pv[$_] }) -join ',') -Want 'resolution=3840x2160,upscaler_mode=balanced,frame_generation=off'
$pv = Get-PresetValues -Preset '1440p-balanced-fg-on'
Test-Row -Table 'preset' -Row 'table: 1440p-balanced-fg-on' -Got (($pv.Keys | ForEach-Object { $_ + '=' + $pv[$_] }) -join ',') -Want 'resolution=2560x1440,upscaler_mode=balanced,frame_generation=2x'
Test-Row -Table 'preset' -Row 'table: ultra upscaler unknown' -Got ([string]($null -eq (Get-PresetValues -Preset '1440p-ultra-fg-off'))) -Want 'True'
Test-Row -Table 'preset' -Row 'table: trailing text unknown' -Got ([string]($null -eq (Get-PresetValues -Preset '1440p-native-fg-off-x'))) -Want 'True'
Test-Row -Table 'console' -Row 'default series-x' -Got (Get-ConsoleDecision -Console 'series-x' -SeriesXSwitch $false) -Want 'series-x'
Test-Row -Table 'console' -Row 'series-s' -Got (Get-ConsoleDecision -Console 'series-s' -SeriesXSwitch $false) -Want 'series-s'
Test-Row -Table 'console' -Row '-SeriesX switch wins' -Got (Get-ConsoleDecision -Console 'series-s' -SeriesXSwitch $true) -Want 'series-x'
Test-Row -Table 'console' -Row 'unknown word refused' -Got ([string]($null -eq (Get-ConsoleDecision -Console 'series-z' -SeriesXSwitch $false))) -Want 'True'
Test-Row -Table 'console' -Row 'case differs refused' -Got ([string]($null -eq (Get-ConsoleDecision -Console 'Series-X' -SeriesXSwitch $false))) -Want 'True'
$shT = Join-Path $env:TEMP ('lbench-probe-share-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $shT | Out-Null
[IO.File]::WriteAllText((Join-Path $shT 'a.log'), 'line one')
$shLock = [IO.File]::Open((Join-Path $shT 'a.log'), [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
Test-Row -Table 'teardown' -Row 'read of a file the game still holds open' -Got (Read-SharedText -Path (Join-Path $shT 'a.log')) -Want 'line one'
Test-Row -Table 'teardown' -Row 'read of a missing file is null, not a throw' -Got ([string]($null -eq (Read-SharedText -Path (Join-Path $shT 'none.log')))) -Want 'True'
Copy-LogFolderShared -From $shT -To (Join-Path $shT 'out')
Test-Row -Table 'teardown' -Row 'folder copy of a held file' -Got ([IO.File]::ReadAllText((Join-Path $shT 'out\a.log'))) -Want 'line one'
Test-Row -Table 'teardown' -Row 'oversize file not copied' -Got ([string](Copy-LogFileShared -From (Join-Path $shT 'a.log') -To (Join-Path $shT 'big.log') -MaxBytes 3)) -Want 'False'
$shLock.Dispose(); Remove-Item -LiteralPath $shT -Recurse -Force
$p0IncOk = $text0.Contains('$includeConsole = [bool]($launchProfile.console_required -or $rtMode -or ($consoleWord -ceq ''series-s''))')
$p0TplOk = $text0.Contains('$args_ = @(Get-LaunchArgsFromTemplate -Tokens @($launchProfile.run_args)')
$p0OldOk = -not $text0.Contains("`$args_ += @('--', '-skipToIIS')")
$p0LaunchOk = [string]($p0IncOk -and $p0TplOk -and $p0OldOk)
Test-Row -Table 'static' -Row 'the launch args come from the profile template (no forced series-s)' -Got $p0LaunchOk -Want 'True'
# FIX A: Get-LaunchArgsFromTemplate returns a flat array: no unary-comma return (that nests a
# one-element string[] when the caller wraps it in @(), which Windows PowerShell 5.1 rejects in
# Start-Process -ArgumentList). Checked on the AST body, then behaviorally under powershell.exe.
$tplBody = $top['Get-LaunchArgsFromTemplate'].Body.Extent.Text
$tplFlatOk = $tplBody.Contains('return $out.ToArray()') -and -not ($tplBody -match 'return\s*,\s*\$out\.ToArray\(\)')
Test-Row -Table 'P0 launch args' -Row 'Get-LaunchArgsFromTemplate returns a flat array (no unary comma)' -Got ([string]$tplFlatOk) -Want 'True'
Test-Row -Table 'P0 launch args' -Row 'empty token list is an empty array under @()' -Got ([string](@(Get-LaunchArgsFromTemplate -Tokens @() -Game '' -ConsoleWord '' -Exe '' -IncludeConsole $false).Count)) -Want '0'
$tplSingle = @(Get-LaunchArgsFromTemplate -Tokens @('/c') -Game '' -ConsoleWord '' -Exe '' -IncludeConsole $false)
Test-Row -Table 'P0 launch args' -Row 'single token is one flat string under @()' -Got ([string](($tplSingle.Count -eq 1) -and ($tplSingle[0] -is [string]) -and ($tplSingle[0] -ceq '/c'))) -Want 'True'
$ps51 = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$ps51Script = Join-Path $PSScriptRoot 'run-test-ps51-args.ps1'
if (Test-Path -LiteralPath $ps51 -PathType Leaf) {
    $ps51Out = (& $ps51 -NoProfile -ExecutionPolicy Bypass -File $ps51Script -RunTest $target 2>&1 | Out-String).Trim()
    $ps51Last = @($ps51Out -split "`r?`n" | Where-Object { $_ -ne '' } | Select-Object -Last 1)[0]
    Test-Row -Table 'P0 launch args' -Row 'Windows PowerShell 5.1: @(Get-LaunchArgsFromTemplate ...) -> Start-Process -ArgumentList works' -Got $ps51Last -Want 'OK'
} else {
    Write-Host 'skip P0 launch args Windows PowerShell 5.1 check: powershell.exe not found'
}
Test-Row -Table 'preset' -Row 'table: unknown id' -Got ([string]($null -eq (Get-PresetValues -Preset '4k-ultra'))) -Want 'True'
Test-Row -Table 'preset' -Row 'table: case differs' -Got ([string]($null -eq (Get-PresetValues -Preset '1440P-native-fg-off'))) -Want 'True'
$devBenchWant = 'C:\Games\' + 'Larp\test\Larp'
$devRunsWant = 'C:\Games\' + 'Larp\benchmark\runs'
$tr = $devBenchWant
$okPath = $tr + '\data\7952987A\settings.ini'
$okAttrs = @(16, 16, 16, 16, 16, 16, 16, 32)
Test-Row -Table 'preset path' -Row 'test copy settings.ini' -Got (Get-PresetPathDecision -SettingsPath $okPath -TestRoot $tr -Attrs $okAttrs -ExpectedRoot $tr) -Want 'PROCEED'
Test-Row -Table 'preset path' -Row 'main install refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath 'C:\Games\DemoGame\main\Larp\data\7952987A\settings.ini' -TestRoot $tr -Attrs $okAttrs -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'root not the test copy refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath 'C:\Games\DemoGame\main\Larp\data\7952987A\settings.ini' -TestRoot 'C:\Games\DemoGame\main\Larp' -Attrs $okAttrs -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'no expected root refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath $okPath -TestRoot $tr -Attrs $okAttrs)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'other file in the test copy refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath ($tr + '\options.ini') -TestRoot $tr -Attrs $okAttrs -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'dot-dot escape refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath ($tr + '\data\..\..\..\main\Larp\data\7952987A\settings.ini') -TestRoot $tr -Attrs $okAttrs -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'reparse point in chain refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath $okPath -TestRoot $tr -Attrs @(16, 16, 16, 16, 16, 1040, 16, 32) -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'unreadable attribute refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath $okPath -TestRoot $tr -Attrs @(16, 16, $null, 32) -ExpectedRoot $tr)) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'a folder refused' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath $okPath -TestRoot $tr -Attrs @(16, 16, 16, 16, 16, 16, 16, 16) -ExpectedRoot $tr)) -Want 'REFUSE'
# Install wizard W0: the setup file decides the benchmark copy; with no file the per-user store defaults
# (matching config::defaults_for), never a developer layout; the marker rules still apply afterwards.
$bd = Get-BenchRootsDecision -ConfigText $null -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'no file = per-user store defaults' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs + '|' + $bd.Dev) -Want 'PROCEED|C:\Users\u\AppData\Local\mbench\bench-copy|C:\Users\u\AppData\Local\mbench\runs|False'
$bd = Get-BenchRootsDecision -ConfigText $null -LocalAppData 'C:\Users\u\AppData\Local' -StoreName 'lbench'
Test-Row -Table 'bench root' -Row 'no file = per-user store defaults (old store folder)' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs + '|' + $bd.Dev) -Want 'PROCEED|C:\Users\u\AppData\Local\lbench\bench-copy|C:\Users\u\AppData\Local\lbench\runs|False'
Test-Row -Table 'bench root' -Row 'no file without LOCALAPPDATA refused' -Got (Get-Verdict (Get-BenchRootsDecision -ConfigText $null -LocalAppData '').Verdict) -Want 'REFUSE'
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'configured copy, default runs' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs + '|' + $bd.Dev + '|' + [string]$bd.Play) -Want 'PROCEED|D:\Bench|C:\Users\u\AppData\Local\mbench\runs|False|E:\Games\Larp'
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`n" -LocalAppData 'C:\Users\u\AppData\Local' -StoreName 'lbench'
Test-Row -Table 'bench root' -Row 'configured copy, default runs, old store folder' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs + '|' + $bd.Dev) -Want 'PROCEED|D:\Bench|C:\Users\u\AppData\Local\lbench\runs|False'
$bd = Get-BenchRootsDecision -ConfigText "bench_root = `"D:\\Bench`"`nruns_root = 'D:\R'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'basic string with escapes' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs) -Want 'PROCEED|D:\Bench|D:\R'
# S5 a7/b8: render writes an apostrophe path as a double-quoted basic string with \\ escapes; the parser unescapes it.
$bd = Get-BenchRootsDecision -ConfigText "bench_root = `"D:\\Users\\O'Brien\\Larp Copy`"`nplay_install = `"E:\\Games\\O'Brien`"`nruns_root = `"C:\\Users\\O'Brien\\runs`"`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'double-quoted apostrophe paths' -Got ($bd.Verdict + '|' + $bd.Bench + '|' + $bd.Runs + '|' + [string]$bd.Play) -Want "PROCEED|D:\Users\O'Brien\Larp Copy|C:\Users\O'Brien\runs|E:\Games\O'Brien"
# A single-quoted literal cannot carry an apostrophe; that stays a syntax refusal.
$badApos = Get-BenchRootsDecision -ConfigText "bench_root = 'D:\Users\O'Brien\Larp'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'single-quoted apostrophe refused' -Got (Get-Verdict $badApos.Verdict) -Want 'REFUSE'
# P4 (S6): play-install overlap is two-directional and normalized through Get-NormPath.
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp'`nbench_root = 'E:\Games/Larp/bench'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'mixed-slash copy inside play install refused' -Got (Get-Verdict $bd.Verdict) -Want 'REFUSE'
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`nruns_root = 'E:\Games/Larp/runs'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'mixed-slash runs inside play install refused' -Got (Get-Verdict $bd.Verdict) -Want 'REFUSE'
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp/bench'`nbench_root = 'E:\Games\Larp'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'copy holding a mixed-slash play install refused' -Got (Get-Verdict $bd.Verdict) -Want 'REFUSE'
$bd = Get-BenchRootsDecision -ConfigText "play_install = 'E:\Games\Larp'`nbench_root = 'E:\Games\Larp-bench'`n" -LocalAppData 'C:\Users\u\AppData\Local'
Test-Row -Table 'bench root' -Row 'sibling copy next to play install allowed' -Got (Get-Verdict $bd.Verdict) -Want 'PROCEED'
foreach ($bad in @(
    @{ r = 'copy is the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'e:\games\larp'`n" },
    @{ r = 'copy inside the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'E:\Games\Larp\bench'`n" },
    @{ r = 'copy above the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'E:\Games'`n" },
    @{ r = 'runs inside the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`nruns_root = 'E:\Games\Larp\runs'`n" },
    @{ r = 'runs equal the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`nruns_root = 'E:\Games\Larp'`n" },
    @{ r = 'runs above the play install'; t = "play_install = 'E:\Games\Larp'`nbench_root = 'D:\Bench'`nruns_root = 'E:\Games'`n" },
    @{ r = 'no bench_root'; t = "runs_root = 'D:\R'`n" },
    @{ r = 'unknown key'; t = "bench_root = 'D:\B'`nx = 'y'`n" },
    @{ r = 'duplicate key'; t = "bench_root = 'D:\B'`nbench_root = 'D:\C'`n" },
    @{ r = 'UNC path'; t = "bench_root = '\\srv\share\x'`n" },
    @{ r = 'device path'; t = "bench_root = '\\?\C:\x'`n" },
    @{ r = 'dot-dot'; t = "bench_root = 'D:\a\..\b'`n" },
    @{ r = 'trailing dot'; t = "bench_root = 'D:\a.'`n" },
    @{ r = 'not a string'; t = "bench_root = D:\a`n" })) {
    Test-Row -Table 'bench root' -Row $bad.r -Got (Get-Verdict (Get-BenchRootsDecision -ConfigText $bad.t -LocalAppData 'C:\L').Verdict) -Want 'REFUSE'
}
Test-Row -Table 'bench marker' -Row 'developer copy needs none' -Got (Get-BenchMarkerDecision -IsDev $true -MarkerText $null) -Want 'PROCEED'
Test-Row -Table 'bench marker' -Row 'other copy without marker' -Got (Get-Verdict (Get-BenchMarkerDecision -IsDev $false -MarkerText $null)) -Want 'REFUSE'
Test-Row -Table 'bench marker' -Row 'marker from mbench' -Got (Get-BenchMarkerDecision -IsDev $false -MarkerText '{"created_by":"mbench","copy_id":"0123456789abcdef0123456789abcdef"}') -Want 'PROCEED'
Test-Row -Table 'bench marker' -Row 'marker from lbench (before the rename)' -Got (Get-BenchMarkerDecision -IsDev $false -MarkerText '{"created_by":"lbench","copy_id":"0123456789abcdef0123456789abcdef"}') -Want 'PROCEED'
Test-Row -Table 'bench marker' -Row 'marker not from mbench' -Got (Get-Verdict (Get-BenchMarkerDecision -IsDev $false -MarkerText '{"created_by":"adopt","copy_id":"0123456789abcdef0123456789abcdef"}')) -Want 'REFUSE'
Test-Row -Table 'bench marker' -Row 'marker with a short id' -Got (Get-Verdict (Get-BenchMarkerDecision -IsDev $false -MarkerText '{"created_by":"lbench","copy_id":"abc"}')) -Want 'REFUSE'
Test-Row -Table 'preset path' -Row 'configured copy accepted' -Got (Get-PresetPathDecision -SettingsPath 'D:\Bench\data\7952987A\settings.ini' -TestRoot 'D:\Bench' -Attrs $okAttrs -ExpectedRoot 'D:\Bench') -Want 'PROCEED'
Test-Row -Table 'preset path' -Row 'developer root refused when another is configured' -Got (Get-Verdict (Get-PresetPathDecision -SettingsPath ($tr + '\data\7952987A\settings.ini') -TestRoot $tr -Attrs $okAttrs -ExpectedRoot 'D:\Bench')) -Want 'REFUSE'
$cr = [string][char]13; $lf = [string][char]10
$orig = '; Resolution. x' + $cr + $lf + '; resolution = 1280x720' + $cr + $lf + 'resolution = default' + $cr + $lf + 'upscaler = dlss' + $cr + $lf + 'upscaler_mode = balanced' + $cr + $lf + 'frame_generation = off' + $cr + $lf + 'frame_generator = default' + $cr + $lf
$want = '; Resolution. x' + $cr + $lf + '; resolution = 1280x720' + $cr + $lf + 'resolution = 2560x1440' + $cr + $lf + 'upscaler = dlss' + $cr + $lf + 'upscaler_mode = quality' + $cr + $lf + 'frame_generation = 2x' + $cr + $lf + 'frame_generator = default' + $cr + $lf
$applied = Set-PresetSettingsText -Text $orig -Values (Get-PresetValues -Preset '1440p-quality-fg-on')
Test-Row -Table 'preset apply' -Row 'keys set, CRLF and comments kept' -Got ([string]($applied -ceq ('PROCEED:' + $want))) -Want 'True'
$lfOnly = $orig.Replace($cr, '')
$appliedLf = Set-PresetSettingsText -Text $lfOnly -Values (Get-PresetValues -Preset '1440p-quality-fg-on')
Test-Row -Table 'preset apply' -Row 'LF file stays LF' -Got ([string]($appliedLf -ceq ('PROCEED:' + $want.Replace($cr, '')))) -Want 'True'
Test-Row -Table 'preset apply' -Row 'missing key without [picture] section refused' -Got (Get-Verdict (Set-PresetSettingsText -Text ('upscaler_mode = x' + $lf + 'frame_generation = off' + $lf) -Values (Get-PresetValues -Preset '1440p-native-fg-off'))) -Want 'REFUSE'
Test-Row -Table 'preset apply' -Row 'duplicate key refused' -Got (Get-Verdict (Set-PresetSettingsText -Text ($orig + 'resolution = 1920x1080' + $cr + $lf) -Values (Get-PresetValues -Preset '1440p-native-fg-off'))) -Want 'REFUSE'
Test-Row -Table 'preset apply' -Row 'prefix key not matched (frame_generator)' -Got (Get-Verdict (Set-PresetSettingsText -Text ('resolution = default' + $lf + 'upscaler_mode = x' + $lf + 'frame_generator = default' + $lf) -Values (Get-PresetValues -Preset '1440p-native-fg-off'))) -Want 'REFUSE'
# Phase 1 sparse [picture] (FIX E): a runner's own data settings.ini may hold only the keys it wrote.
# Missing preset keys are inserted at the end of the existing [picture] section (before the next section
# or EOF), never duplicating an existing key; every other byte and the line endings are kept.
$sparse = '[picture]' + $cr + $lf + 'frame_generation = 2x' + $cr + $lf + 'frame_generator = xess' + $cr + $lf
$sparseWant = '[picture]' + $cr + $lf + 'frame_generation = off' + $cr + $lf + 'frame_generator = xess' + $cr + $lf + 'resolution = 2560x1440' + $cr + $lf + 'upscaler_mode = balanced' + $cr + $lf
$sparseApp = Set-PresetSettingsText -Text $sparse -Values (Get-PresetValues -Preset '1440p-balanced-fg-off')
Test-Row -Table 'preset apply' -Row 'sparse [picture] file: existing key replaced in place, missing keys inserted once, CRLF and other bytes kept' -Got ([string]($sparseApp -ceq ('PROCEED:' + $sparseWant))) -Want 'True'
$sparseLf = $sparse.Replace($cr, '')
$sparseLfWant = $sparseWant.Replace($cr, '')
Test-Row -Table 'preset apply' -Row 'sparse [picture] LF file stays LF' -Got ([string]((Set-PresetSettingsText -Text $sparseLf -Values (Get-PresetValues -Preset '1440p-balanced-fg-off')) -ceq ('PROCEED:' + $sparseLfWant))) -Want 'True'
$twoSec = '[video]' + $lf + 'vsync = on' + $lf + '[picture]' + $lf + 'frame_generation = 2x' + $lf + '[audio]' + $lf + 'volume = 3' + $lf
$twoSecWant = '[video]' + $lf + 'vsync = on' + $lf + '[picture]' + $lf + 'frame_generation = off' + $lf + 'resolution = 2560x1440' + $lf + 'upscaler_mode = balanced' + $lf + '[audio]' + $lf + 'volume = 3' + $lf
Test-Row -Table 'preset apply' -Row 'sparse [picture] before another section: missing keys inserted inside [picture] only' -Got ([string]((Set-PresetSettingsText -Text $twoSec -Values (Get-PresetValues -Preset '1440p-balanced-fg-off')) -ceq ('PROCEED:' + $twoSecWant))) -Want 'True'
$emptyPic = '[picture]' + $cr + $lf + '[other]' + $cr + $lf
$emptyPicWant = '[picture]' + $cr + $lf + 'resolution = 2560x1440' + $cr + $lf + 'upscaler_mode = balanced' + $cr + $lf + 'frame_generation = 2x' + $cr + $lf + '[other]' + $cr + $lf
Test-Row -Table 'preset apply' -Row 'empty [picture] section gets all missing keys in table order' -Got ([string]((Set-PresetSettingsText -Text $emptyPic -Values (Get-PresetValues -Preset '1440p-balanced-fg-on')) -ceq ('PROCEED:' + $emptyPicWant))) -Want 'True'
$noEol = '[picture]' + $lf + 'frame_generator = xess'
$noEolWant = '[picture]' + $lf + 'frame_generator = xess' + $lf + 'resolution = 2560x1440' + $lf + 'upscaler_mode = balanced' + $lf + 'frame_generation = 2x'
Test-Row -Table 'preset apply' -Row 'sparse [picture] at EOF without final newline keeps no trailing newline' -Got ([string]((Set-PresetSettingsText -Text $noEol -Values (Get-PresetValues -Preset '1440p-balanced-fg-on')) -ceq ('PROCEED:' + $noEolWant))) -Want 'True'
Test-Row -Table 'preset apply' -Row 'no [picture] section refused for missing keys' -Got (Get-Verdict (Set-PresetSettingsText -Text ('[video]' + $lf + 'vsync = on' + $lf) -Values (Get-PresetValues -Preset '1440p-balanced-fg-off'))) -Want 'REFUSE'
Test-Row -Table 'preset apply' -Row 'duplicate [picture] sections refused for missing keys' -Got (Get-Verdict (Set-PresetSettingsText -Text ($sparse + '[picture]' + $lf + 'resolution = 1920x1080' + $lf) -Values (Get-PresetValues -Preset '1440p-balanced-fg-off'))) -Want 'REFUSE'
Test-Row -Table 'preset apply' -Row 'duplicate key inside [picture] still refused' -Got (Get-Verdict (Set-PresetSettingsText -Text ($sparse + 'frame_generation = off' + $lf) -Values (Get-PresetValues -Preset '1440p-balanced-fg-off'))) -Want 'REFUSE'
Test-Row -Table 'preset apply' -Row 'sparse key order is deterministic (resolution, upscaler_mode, frame_generation)' -Got ([string]($sparseApp.StartsWith('PROCEED:') -and ($sparseApp.IndexOf('resolution = 2560x1440') -lt $sparseApp.IndexOf('upscaler_mode = balanced')))) -Want 'True'
# Restore: the run writes back the bytes it read before the apply; apply then restore is the original.
$latin = [Text.Encoding]::GetEncoding(28591)
$origBytes = $latin.GetBytes($orig)
$restored = $latin.GetBytes($latin.GetString($origBytes))
Test-Row -Table 'preset restore' -Row 'byte round trip of the backup' -Got ([string]([Convert]::ToBase64String($restored) -ceq [Convert]::ToBase64String($origBytes))) -Want 'True'
$sparseBytes = $latin.GetBytes($sparse)
$sparseRestored = $latin.GetBytes($latin.GetString($sparseBytes))
Test-Row -Table 'preset restore' -Row 'sparse runner settings backup round trip restores the original bytes' -Got ([string]([Convert]::ToBase64String($sparseRestored) -ceq [Convert]::ToBase64String($sparseBytes))) -Want 'True'
Test-Row -Table 'preset env' -Row 'no override' -Got (Get-PresetEnvDecision -Names @('LARP_FRAME_RATE', 'LARP_INPUT_SCRIPT', 'PATH')) -Want 'PROCEED'
Test-Row -Table 'preset env' -Row 'LARP_RESOLUTION refused' -Got (Get-Verdict (Get-PresetEnvDecision -Names @('PATH', 'LARP_RESOLUTION'))) -Want 'REFUSE'
Test-Row -Table 'preset env' -Row 'larp_upscaler_scale (case) refused' -Got (Get-Verdict (Get-PresetEnvDecision -Names @('larp_upscaler_scale'))) -Want 'REFUSE'
Test-Row -Table 'preset env' -Row 'LARP_FRAME_GENERATION refused' -Got (Get-Verdict (Get-PresetEnvDecision -Names @('LARP_FRAME_GENERATION'))) -Want 'REFUSE'
# Static: apply only inside the main try, after the backup rename; restore in finally after the kill;
# the leftover backup is restored only after the already-running refusal.
$i_try = $text0.IndexOf("try {`n    if (`$null -ne `$presetNew -and -not `$PlanOnly) {")
if ($i_try -lt 0) { $i_try = $text0.IndexOf("try {`r`n    if (`$null -ne `$presetNew -and -not `$PlanOnly) {") }
$i_bak = $text0.IndexOf("Move-Item -LiteralPath (`$presetBak + '.tmp') -Destination `$presetBak")
$i_apply = $text0.IndexOf("[IO.File]::WriteAllBytes(`$presetSettings, `$presetNew)")
$i_fin = $text0.IndexOf("} finally {`n    if (`$reason -ceq 'unknown'")
if ($i_fin -lt 0) { $i_fin = $text0.IndexOf("} finally {`r`n    if (`$reason -ceq 'unknown'") }
$i_kill = $text0.IndexOf("& taskkill.exe /PID `$p.Id /T /F")
$i_rest = $text0.IndexOf("[IO.File]::WriteAllBytes(`$presetSettings, `$presetOrig)")
$i_run = $text0.IndexOf("throw 'refusing: a larp.exe is already running'")
$i_left = $text0.IndexOf("[IO.File]::WriteAllBytes(`$presetSettings, `$b)")
Test-Row -Table 'static' -Row 'preset: apply inside the main try, after the backup' -Got ([string](($i_try -ge 0) -and ($i_try -lt $i_bak) -and ($i_bak -lt $i_apply) -and ($i_apply -lt $i_fin))) -Want 'True'
Test-Row -Table 'static' -Row 'preset: restore in finally after the kill' -Got ([string](($i_fin -lt $i_kill) -and ($i_kill -lt $i_rest))) -Want 'True'
Test-Row -Table 'static' -Row 'preset: leftover restore after the running refusal' -Got ([string](($i_run -ge 0) -and ($i_run -lt $i_left) -and ($i_left -lt $i_try))) -Want 'True'
Test-Row -Table 'static' -Row 'preset: one write of the preset bytes' -Got ([string](([regex]::Matches($text0, [regex]::Escape("WriteAllBytes(`$presetSettings, `$presetNew)"))).Count)) -Want '1'


# --- P0: profile-driven launch block (closed schema, template args, custom env names) --------------------------
$lpDefault = Get-LaunchDefaultProfile
$lpDec = Get-LaunchProfileDecision -Profile $lpDefault
Test-Row -Table 'P0 launch profile' -Row 'default larpcity profile validates' -Got ([string]($null -ne $lpDec)) -Want 'True'
$lpJson = $lpDefault | ConvertTo-Json -Depth 6 -Compress
$lpFromJson = Get-LaunchProfileFromJson -Json $lpJson
Test-Row -Table 'P0 launch profile' -Row 'sanitized JSON round-trips' -Got ([string]($null -ne $lpFromJson)) -Want 'True'
Test-Row -Table 'P0 launch profile' -Row 'bad JSON refused' -Got ([string]($null -eq (Get-LaunchProfileFromJson -Json '{not json'))) -Want 'True'
$lpUnknown = $lpDefault.PSObject.Copy(); $lpUnknown | Add-Member -NotePropertyName 'extra' -NotePropertyValue 1
# Copy() plus Add-Member keeps the old count; build an explicit extra-field object instead:
$lpExtra = [pscustomobject]@{ exe = $lpDefault.exe; exe_names = @('larp.exe'); env_prefix = 'LARP_'; env = $lpDefault.env; log = $lpDefault.log; banner = 'larp'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}'); runtime_profile = 'larp'; settings_ini = $lpDefault.settings_ini; extra = 1 }
Test-Row -Table 'P0 launch profile' -Row 'unknown top-level field refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpExtra))) -Want 'True'
$lpBadPrefix = [pscustomobject]@{ exe = 'bin\larp.exe'; exe_names = @('larp.exe'); env_prefix = 'LARP_'; env = [pscustomobject]@{ data_dir = 'OTHER_DATA'; cache_dir = 'LARP_CACHE_DIR'; game_dir = $null; input_script = 'LARP_INPUT_SCRIPT'; no_mods = 'LARP_NO_MODS'; frame_rate = 'LARP_FRAME_RATE'; dlss_path = 'LARP_DLSS_PATH'; fsr_path = 'LARP_FSR_PATH'; ds_triggers = 'LARP_DS_TRIGGERS'; prompts = 'LARP_PROMPTS'; trainer = 'LARP_TRAINER' }; log = $lpDefault.log; banner = 'larp'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}'); runtime_profile = 'larp'; settings_ini = $lpDefault.settings_ini }
Test-Row -Table 'P0 launch profile' -Row 'env var outside the prefix refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpBadPrefix))) -Want 'True'
$lpBadArg = [pscustomobject]@{ exe = 'bin\larp.exe'; exe_names = @('larp.exe'); env_prefix = 'LARP_'; env = $lpDefault.env; log = $lpDefault.log; banner = 'larp'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{inject}'); runtime_profile = 'larp'; settings_ini = $lpDefault.settings_ini }
Test-Row -Table 'P0 launch profile' -Row 'unknown template placeholder refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpBadArg))) -Want 'True'
$lpBadGram = [pscustomobject]@{ exe = 'bin\larp.exe'; exe_names = @('larp.exe'); env_prefix = 'LARP_'; env = $lpDefault.env; log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @('larp_gpu'); grammar = @('unknown-grammar'); world_layout = 'semicolon'; crash_prefixes = @('larp'); gpu_banner = $true }; banner = 'larp'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}'); runtime_profile = 'larp'; settings_ini = $lpDefault.settings_ini }
Test-Row -Table 'P0 launch profile' -Row 'unknown grammar refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpBadGram))) -Want 'True'
# Template args: larpcity direct (series-x drops --console; series-s keeps it; -- -skipToIIS stays).
$tLarp = Get-LaunchArgsFromTemplate -Tokens @('run', '{game}', '--execute', '--console', '{console}', '--', '-skipToIIS') -Game '"G:\g.exe"' -ConsoleWord 'series-x' -Exe 'C:\bin\larp.exe' -IncludeConsole $false
Test-Row -Table 'P0 launch args' -Row 'larpcity series-x' -Got ($tLarp -join '|') -Want 'run|"G:\g.exe"|--execute|--|-skipToIIS'
$tLarpS = Get-LaunchArgsFromTemplate -Tokens @('run', '{game}', '--execute', '--console', '{console}', '--', '-skipToIIS') -Game '"G:\g.exe"' -ConsoleWord 'series-s' -Exe 'C:\bin\larp.exe' -IncludeConsole $true
Test-Row -Table 'P0 launch args' -Row 'larpcity series-s' -Got ($tLarpS -join '|') -Want 'run|"G:\g.exe"|--execute|--console|series-s|--|-skipToIIS'
$tVodka = Get-LaunchArgsFromTemplate -Tokens @('run', '{game}', '--execute', '--console', '{console}') -Game '"G:\g.exe"' -ConsoleWord 'series-x' -Exe 'C:\vodka.exe' -IncludeConsole $true
Test-Row -Table 'P0 launch args' -Row 'VODKA template byte-for-byte' -Got ($tVodka -join '|') -Want 'run|"G:\g.exe"|--execute|--console|series-x'
$tExe = Get-LaunchArgsFromTemplate -Tokens @('--launcher', '{exe}', '--game={game}') -Game 'g.exe' -ConsoleWord 'series-x' -Exe 'C:\x.exe' -IncludeConsole $true
Test-Row -Table 'P0 launch args' -Row '{exe} placeholder' -Got ($tExe -join '|') -Want '--launcher|C:\x.exe|--game=g.exe'
# Custom env names/prefix come from the block; default (no -Launch) stays byte-identical to LARP_.
$lpCustom = [pscustomobject]@{ exe = 'bin\victory.exe'; exe_names = @('victory.exe'); env_prefix = 'VICTORY_'; env = [pscustomobject]@{ data_dir = 'VICTORY_DATA_DIR'; cache_dir = 'VICTORY_CACHE_DIR'; game_dir = 'VICTORY_GAME_DIR'; input_script = 'VICTORY_INPUT_SCRIPT'; no_mods = 'VICTORY_NO_MODS'; frame_rate = 'VICTORY_FRAME_RATE'; dlss_path = 'VICTORY_DLSS_PATH'; fsr_path = 'VICTORY_FSR_PATH'; ds_triggers = 'VICTORY_DS_TRIGGERS'; prompts = 'VICTORY_PROMPTS'; trainer = 'VICTORY_TRAINER' }; log = $lpDefault.log; banner = 'victory'; console_required = $true; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}', '--execute', '--console', '{console}'); runtime_profile = 'victory'; settings_ini = $lpDefault.settings_ini }
$lpCustomDec = Get-LaunchProfileDecision -Profile $lpCustom
$ce = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -Launch $lpCustomDec
Test-Row -Table 'P0 launch env' -Row 'custom prefix env names' -Got ((@($ce.Keys) -join ',') + '|' + $ce['VICTORY_CACHE_DIR'] + '|' + $ce['VICTORY_NO_MODS']) -Want 'VICTORY_CACHE_DIR,VICTORY_DATA_DIR,VICTORY_FRAME_RATE,VICTORY_DLSS_PATH,VICTORY_FSR_PATH,VICTORY_DS_TRIGGERS,VICTORY_PROMPTS,VICTORY_TRAINER,VICTORY_INPUT_SCRIPT,VICTORY_NO_MODS|C:\T\cache|1'
$ceOwn = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -Launch $lpCustomDec
Test-Row -Table 'P0 launch env' -Row 'own data drops the profile data var only' -Got ([string]($ceOwn.Contains('VICTORY_DATA_DIR') -or $ceOwn.Contains('VICTORY_NO_MODS') -or ($ceOwn.Count -ne ($ce.Count - 2)))) -Want 'False'
# Static: logs/args/mod paths and world regex are profile-driven; draws/frame, is accepted.
Test-Row -Table 'P0 static' -Row 'world regex accepts fork-victory draws/frame,' -Got ([string]$text0.Contains("draws/frame[;,]")) -Want 'True'
Test-Row -Table 'P0 static' -Row 'log path from profile' -Got ([string]$text0.Contains('$log = Join-Path $here $launchLogRel')) -Want 'True'
Test-Row -Table 'P0 static' -Row 'settings path from profile' -Got ([string]$text0.Contains('$presetSettings = Join-Path $presetRoot $launchSettingsRel')) -Want 'True'
Test-Row -Table 'P0 static' -Row 'exe path from profile' -Got ([string]$text0.Contains('$exe = Join-Path $here $launchExeRel')) -Want 'True'

# --- P1-P3: profile-driven blocks (clancy/darner/jaxe, victory family, MiniXS placeholder) --------------
$lpClancy = [pscustomobject]@{ exe = 'bin\clancy.exe'; exe_names = @('clancy.exe'); env_prefix = 'CLANCY_'; env = [pscustomobject]@{ data_dir = 'CLANCY_DATA_DIR'; cache_dir = 'CLANCY_CACHE_DIR'; game_dir = 'CLANCY_GAME_DIR'; input_script = 'CLANCY_INPUT_SCRIPT'; no_mods = 'CLANCY_NO_MODS'; frame_rate = 'CLANCY_FRAME_RATE'; dlss_path = 'CLANCY_DLSS_PATH'; fsr_path = 'CLANCY_FSR_PATH'; ds_triggers = 'CLANCY_DS_TRIGGERS'; prompts = 'CLANCY_PROMPTS'; trainer = 'CLANCY_TRAINER' }; log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @('clancy_gpu'); grammar = @('larp-canonical'); world_layout = 'semicolon'; crash_prefixes = @('clancy'); gpu_banner = $true }; banner = 'clancy'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods', 'bin\mods'); run_args = @('run', '{game}', '--execute', '--console', '{console}'); runtime_profile = 'clancy'; settings_ini = 'data\7952987A\settings.ini' }
$lpClancyDec = Get-LaunchProfileDecision -Profile $lpClancy
Test-Row -Table 'P1-P3 launch profile' -Row 'clancy block validates' -Got ([string]($null -ne $lpClancyDec)) -Want 'True'
$lpVictory = [pscustomobject]@{ exe = 'victory.exe'; exe_names = @('victory.exe'); env_prefix = 'VICTORY_'; env = [pscustomobject]@{ data_dir = 'VICTORY_DATA_DIR'; cache_dir = 'VICTORY_CACHE_DIR'; game_dir = 'VICTORY_GAME_DIR'; input_script = $null; no_mods = 'VICTORY_NO_MODS'; frame_rate = $null; dlss_path = $null; fsr_path = $null; ds_triggers = $null; prompts = 'VICTORY_PROMPTS'; trainer = $null }; log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @('victory_gpu'); grammar = @('fork-victory'); world_layout = 'comma'; crash_prefixes = @(); gpu_banner = $false }; banner = 'victory'; console_required = $true; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}', '--execute', '--console', '{console}'); runtime_profile = 'victory'; settings_ini = 'data\7952987A\settings.ini' }
$lpVictoryDec = Get-LaunchProfileDecision -Profile $lpVictory
Test-Row -Table 'P1-P3 launch profile' -Row 'victory block validates (empty crash prefixes, partial env)' -Got ([string]($null -ne $lpVictoryDec)) -Want 'True'
$lpMini = [pscustomobject]@{ exe = 'MiniXS.exe'; exe_names = @('MiniXS.exe'); env_prefix = 'LARP_'; env = $lpDefault.env; log = $lpDefault.log; banner = 'larp'; console_required = $true; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('play', '{game}', '{console_flag}'); runtime_profile = 'minixs'; settings_ini = $lpDefault.settings_ini }
$lpMiniDec = Get-LaunchProfileDecision -Profile $lpMini
Test-Row -Table 'P1-P3 launch profile' -Row 'minixs block validates ({console_flag})' -Got ([string]($null -ne $lpMiniDec)) -Want 'True'
$lpBadCrash = [pscustomobject]@{ exe = 'bin\larp.exe'; exe_names = @('larp.exe'); env_prefix = 'LARP_'; env = $lpDefault.env; log = [pscustomobject]@{ path = 'logs\play.log'; meter_targets = @('larp_gpu'); grammar = @('larp-canonical'); world_layout = 'semicolon'; crash_prefixes = @('BAD-PREFIX'); gpu_banner = $true }; banner = 'larp'; console_required = $false; game_dir_source = 'package'; mods_dirs = @('mods'); run_args = @('run', '{game}'); runtime_profile = 'larp'; settings_ini = $lpDefault.settings_ini }
Test-Row -Table 'P1-P3 launch profile' -Row 'bad crash prefix refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpBadCrash))) -Want 'True'
$tClancy = Get-LaunchArgsFromTemplate -Tokens @('run', '{game}', '--execute', '--console', '{console}') -Game '"G:\g.exe"' -ConsoleWord 'series-x' -Exe 'C:\bin\clancy.exe' -IncludeConsole $true
Test-Row -Table 'P1-P3 launch args' -Row 'clancy template' -Got ($tClancy -join '|') -Want 'run|"G:\g.exe"|--execute|--console|series-x'
$tMini = Get-LaunchArgsFromTemplate -Tokens @('play', '{game}', '{console_flag}') -Game '"G:\g.exe"' -ConsoleWord 'series-s' -Exe 'C:\MiniXS.exe' -IncludeConsole $true
Test-Row -Table 'P1-P3 launch args' -Row 'minixs console_flag series-s' -Got ($tMini -join '|') -Want 'play|"G:\g.exe"|--series-s'
$tMiniDrop = Get-LaunchArgsFromTemplate -Tokens @('play', '{game}', '{console_flag}') -Game '"G:\g.exe"' -ConsoleWord 'series-x' -Exe 'C:\MiniXS.exe' -IncludeConsole $false
Test-Row -Table 'P1-P3 launch args' -Row 'minixs console_flag dropped without console' -Got ($tMiniDrop -join '|') -Want 'play|"G:\g.exe"'
$ceGame = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -Launch $lpClancyDec -GameDir 'C:\Games\Title'
Test-Row -Table 'P1-P3 launch env' -Row 'game_dir env wired from GameDir' -Got ([string]$ceGame['CLANCY_GAME_DIR']) -Want 'C:\Games\Title'
Test-Row -Table 'P1-P3 launch env' -Row 'clancy prefix env set' -Got ([string]($ceGame['CLANCY_DATA_DIR'] -ceq 'C:\T\data' -and $ceGame['CLANCY_NO_MODS'] -ceq '1' -and $ceGame['CLANCY_INPUT_SCRIPT'] -ceq 'C:\I\menu.txt')) -Want 'True'
$ceV = Get-VhPlannedEnv -Here 'C:\T' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $false -Launch $lpVictoryDec -GameDir 'C:\Games\Title'
Test-Row -Table 'P1-P3 launch env' -Row 'victory partial env omits null vars' -Got ([string]($ceV['VICTORY_GAME_DIR'] -ceq 'C:\Games\Title' -and (-not $ceV.Contains('VICTORY_INPUT_SCRIPT')) -and (-not $ceV.Contains('VICTORY_FRAME_RATE')) -and $ceV['VICTORY_NO_MODS'] -ceq '1')) -Want 'True'

# --- Static checks over run-test.ps1 (S6-11 parts that are mechanical) ----------------------------------
$pureSet = @{}
foreach ($n in $pure) { $pureSet[$n] = $true }
function Get-PurityText {
    param($Fn)
    $cmds = @($Fn.Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] }, $true))
    $bad = @($cmds | Where-Object { -not $pureSet.ContainsKey($_.GetCommandName()) })
    $types = @($Fn.Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.TypeExpressionAst] -and $x.TypeName.FullName -match '^(System\.)?(IO\.|Diagnostics\.|Environment$|Net\.|Microsoft\.Win32)' }, $true))
    $vars = @($Fn.Body.FindAll({ param($x) $x -is [System.Management.Automation.Language.VariableExpressionAst] -and ($x.VariablePath.UserPath -match '^(env:|script:|global:)') }, $true))
    return ('commands ' + $bad.Count + ', file/process types ' + $types.Count + ', env/script vars ' + $vars.Count)
}
foreach ($n in $pure) {
    Test-Row -Table 'static' -Row "$n body is pure" -Got (Get-PurityText $top[$n]) -Want 'commands 0, file/process types 0, env/script vars 0'
}
# The purity check itself must see a file read, a .NET file call and an env read in a synthetic function.
$synth = [System.Management.Automation.Language.Parser]::ParseInput('function Get-X { $a = Get-Content x; $b = [IO.File]::ReadAllBytes("x"); $c = $env:TEMP; Get-VhArmGate }', [ref]$null, [ref]$null)
Test-Row -Table 'static' -Row 'purity check sees impure calls' -Got (Get-PurityText $synth.EndBlock.Statements[0]) -Want 'commands 1, file/process types 1, env/script vars 1'
$text = [IO.File]::ReadAllText($target)
Test-Row -Table 'static' -Row 'no $LASTEXITCODE' -Got ([string]$text.Contains('$LASTEXITCODE')) -Want 'False'
Test-Row -Table 'static' -Row 'gate compares -ceq BIN_BASELINE_MATCH' -Got ([string]$top['Get-VhArmGate'].Body.Extent.Text.Contains("-ceq 'BIN_BASELINE_MATCH'")) -Want 'True'
$copyInto = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -eq 'Copy-Item' -and $x.Extent.Text -match '\$mods|\\mods' }, $true))
Test-Row -Table 'static' -Row 'no Copy-Item into mods' -Got ([string]$copyInto.Count) -Want '0'
Test-Row -Table 'static' -Row 'main-install refusal kept (component-wise, no regex)' -Got ([string](($text.Contains("if (Test-PathOverlap -A `$here -B `$devMainRoot) { throw 'refusing: main install' }")) -and (-not $text.Contains("-match '\\main(\\|`$)'")))) -Want 'True'
Test-Row -Table 'static' -Row 'play/main overlap checks are two-directional (component-wise)' -Got ([string](($text.Contains("if (Test-PathOverlap -A `$here -B `$devMainRoot) { throw 'refusing: main install' }") -and $text.Contains("if (Test-PathOverlap -A `$rtDir -B `$devMainRoot) { throw 'refused: RUNTIME_IS_MAIN: the main install is never used' }") -and $text.Contains("if (`$playInstall -and (Test-PathOverlap -A `$here -B `$playInstall)) { throw 'refusing: play install' }")))) -Want 'True'
Test-Row -Table 'static' -Row 'tool error tail uses the active store folder' -Got ([string]$text.Contains("Join-Path `$env:LOCALAPPDATA (Get-StoreDirName -LocalAppData `$env:LOCALAPPDATA)) 'last-tool-error.txt'")) -Want 'True'
# g9 defect A: a stop before the game process was ever created exits 7 (mbench: refused before launch, copy
# not blocked); the flag is set exactly once, just before the one game Start-Process, and never cleared.
$g9Set = '$script:gameSpawnStarted = $true'
$g9Spawn = '$p = Start-Process -FilePath $exe -ArgumentList $args_ -NoNewWindow -PassThru'
$g9SetAt = $text.IndexOf($g9Set)
Test-Row -Table 'static' -Row 'g9 A: trap exits 7 only while no game was spawned' -Got ([string]$text.Contains('if (-not $script:gameSpawnStarted) { exit 7 }')) -Want 'True'
Test-Row -Table 'static' -Row 'g9 A: flag starts false before the trap' -Got ([string](($text.IndexOf('$script:gameSpawnStarted = $false') -ge 0) -and ($text.IndexOf('$script:gameSpawnStarted = $false') -lt $text.IndexOf('trap {')))) -Want 'True'
Test-Row -Table 'static' -Row 'g9 A: flag set once, right before the one game Start-Process' -Got ([string](($g9SetAt -ge 0) -and ($text.IndexOf($g9Set, $g9SetAt + 1) -lt 0) -and ($text.IndexOf($g9Spawn) -gt $g9SetAt) -and ($text.Substring($g9SetAt, $text.IndexOf($g9Spawn) - $g9SetAt).Trim() -ceq $g9Set) -and (([regex]::Matches($text, '= Start-Process')).Count -eq 1))) -Want 'True'
Test-Row -Table 'static' -Row 'g9 A: the flag is never cleared after it is set' -Got ([string](([regex]::Matches($text, [regex]::Escape('$script:gameSpawnStarted = ')).Count) -eq 2)) -Want 'True'

# --- S-TESTER (PLAN-TRUST R3, rule 8) begin -------------------------------------------------------------
# Get-VhArmGate baseline mapping by trust tier (four combinations plus pinned + stale), and the
# launch-trust tier rules (tier required, consent = copy_record MATCH, same tier across phases, no
# recorded sweep).
$stBb = @(
    @{ r = 'pinned + no global file'; tier = 'pinned'; bb = 'BIN_BASELINE_MISSING'; want = 'PROCEED' }
    @{ r = 'pinned + matching file'; tier = 'pinned'; bb = 'BIN_BASELINE_MATCH'; want = 'PROCEED' }
    @{ r = 'recorded + no global file'; tier = 'recorded'; bb = 'BIN_BASELINE_MISSING'; want = 'PROCEED' }
    @{ r = 'recorded + matching file'; tier = 'recorded'; bb = 'BIN_BASELINE_MATCH'; want = 'PROCEED' }
    @{ r = 'pinned + stale file'; tier = 'pinned'; bb = 'BIN_BASELINE_MISMATCH'; want = 'BIN_BASELINE_STALE' }
    @{ r = 'recorded + another copy''s file (g9 defect B)'; tier = 'recorded'; bb = 'BIN_BASELINE_MISMATCH'; want = 'PROCEED' }
    @{ r = 'recorded + invalid file'; tier = 'recorded'; bb = 'BIN_BASELINE_INVALID'; want = 'REFUSE' }
    @{ r = 'recorded + absent field'; tier = 'recorded'; bb = $null; want = 'REFUSE' }
    @{ r = 'none + another copy''s file'; tier = 'none'; bb = 'BIN_BASELINE_MISMATCH'; want = 'REFUSE' }
    @{ r = 'tier case differs (Recorded) + stale file'; tier = 'Recorded'; bb = 'BIN_BASELINE_MISMATCH'; want = 'REFUSE' }
    @{ r = 'none + no global file'; tier = 'none'; bb = 'BIN_BASELINE_MISSING'; want = 'REFUSE' }
    @{ r = 'none + matching file (as today)'; tier = 'none'; bb = 'BIN_BASELINE_MATCH'; want = 'PROCEED' }
    @{ r = 'absent tier + no global file'; tier = ''; bb = 'BIN_BASELINE_MISSING'; want = 'REFUSE' }
    @{ r = 'pinned + invalid file'; tier = 'pinned'; bb = 'BIN_BASELINE_INVALID'; want = 'REFUSE' }
    @{ r = 'tier case differs'; tier = 'Pinned'; bb = 'BIN_BASELINE_MISSING'; want = 'REFUSE' }
)
foreach ($c in $stBb) {
    $got = Get-VhArmGate -State (New-StateObject @{ bin_baseline = $c.bb }) -Phase 'preflight' -Tier $c.tier
    if ($got.StartsWith('REFUSE: BIN_BASELINE_STALE')) { $got = 'BIN_BASELINE_STALE' } else { $got = Get-Verdict $got }
    Test-Row -Table 'S-TESTER arm gate baseline' -Row $c.r -Got $got -Want $c.want
}
function New-TierState {
    param([string]$Tier = 'recorded', [string]$Record = 'MATCH', $Digest = '0123456789ab', $Arm = 'none')
    $st = New-TrustState -Arm $Arm
    $st.arm_gate.trust_tier = $Tier
    $st.arm_gate.copy_record = $Record
    $st.arm_gate | Add-Member -NotePropertyName record_digest12 -NotePropertyValue $Digest
    return $st
}
$stLt = @(
    @{ r = 'recorded + MATCH'; st = (New-TierState); arm = 'none'; prior = ''; want = 'PROCEED' }
    @{ r = 'recorded + NO_CONSENT'; st = (New-TierState -Record 'NO_CONSENT'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'recorded + CHANGED'; st = (New-TierState -Record 'CHANGED'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'recorded + NOT_APPLICABLE'; st = (New-TierState -Record 'NOT_APPLICABLE'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'recorded, digest missing'; st = (New-TierState -Digest $null); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'recorded, digest not hex'; st = (New-TierState -Digest '0123456789AB'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'pinned + MATCH'; st = (New-TierState -Tier 'pinned' -Record 'MATCH'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'tier none on PROCEED'; st = (New-TierState -Tier 'none' -Record 'NOT_APPLICABLE'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'tier unknown word'; st = (New-TierState -Tier 'trusted'); arm = 'none'; prior = ''; want = 'REFUSE' }
    @{ r = 'recorded sweep'; st = (New-TierState -Arm 'sweep'); arm = 'sweep'; prior = ''; want = 'REFUSE' }
    @{ r = 'same tier across phases'; st = (New-TierState -Arm 'vicehook'); arm = 'vicehook'; prior = 'recorded'; want = 'PROCEED' }
    @{ r = 'tier changed across phases'; st = (New-TierState -Arm 'vicehook'); arm = 'vicehook'; prior = 'pinned'; want = 'REFUSE' }
    @{ r = 'pinned after pinned'; st = (New-TrustState -Arm 'vicehook'); arm = 'vicehook'; prior = 'pinned'; want = 'PROCEED' }
)
foreach ($c in $stLt) { Test-Row -Table 'S-TESTER launch trust' -Row $c.r -Got (Get-Verdict (Get-VhLaunchTrustDecision -State $c.st -ExpectedArm $c.arm -TitleFull $tt -PriorTier $c.prior)) -Want $c.want }
$noTier = New-TrustState
$noTier.arm_gate.PSObject.Properties.Remove('trust_tier')
Test-Row -Table 'S-TESTER launch trust' -Row 'trust_tier absent' -Got (Get-Verdict (Get-VhLaunchTrustDecision -State $noTier -ExpectedArm 'none' -TitleFull $tt)) -Want 'REFUSE'
$refB = New-TrustState -Result 'ARM_GATE_REFUSED' -Clause 'd'
$refB.arm_gate | Add-Member -NotePropertyName record_codes -NotePropertyValue @('COPY_CONSENT_MISSING')
Test-Row -Table 'S-TESTER launch trust' -Row 'refusal names the record code' -Got (Get-VhLaunchTrustDecision -State $refB -ExpectedArm 'none' -TitleFull $tt) -Want 'REFUSE: arm gate ARM_GATE_REFUSED (failed clause d; COPY_CONSENT_MISSING)'
Test-Row -Table 'S-TESTER static' -Row 'summary carries tier and digest prefix only' -Got ([string]($text.Contains("`$summary['trust_tier'] = `$script:vhTrustTier") -and $text.Contains("`$summary['copy_record_digest12'] = `$script:vhRecordDigest12"))) -Want 'True'
Test-Row -Table 'S-TESTER static' -Row 'three phases (and the generic first start preflight) pass the prior tier' -Got ([string]([regex]::Matches($text, '-PriorTier \$script:vhTrustTier').Count)) -Want '5'
# Set-VhTrustTier (outside the 39): behaviour on a pinned and a recorded state, its text pinned, and exactly
# one call right after each of the three launch-trust refusal throws (preflight, prelaunch, post-copy).
. ([scriptblock]::Create($top['Set-VhTrustTier'].Extent.Text))
Set-VhTrustTier -State (New-TierState)
Test-Row -Table 'S-TESTER tier keep' -Row 'recorded: tier and digest prefix kept' -Got ($script:vhTrustTier + ' ' + $script:vhRecordDigest12) -Want 'recorded 0123456789ab'
Set-VhTrustTier -State (New-TrustState)
Test-Row -Table 'S-TESTER tier keep' -Row 'pinned: digest prefix cleared' -Got ($script:vhTrustTier + ' ' + [string]($null -eq $script:vhRecordDigest12)) -Want 'pinned True'
Test-Row -Table 'S-TESTER static' -Row 'Set-VhTrustTier text pinned' -Got (Get-TextSha $top['Set-VhTrustTier'].Extent.Text) -Want '3b1da7cea22649718648f10eab649ca1e88cf1c24b47092f312ac8a115c678c4'
$stSetCalls = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Set-VhTrustTier' }, $true))
$stSetAfter = @($stSetCalls | Where-Object {
    $blk = $_.Parent.Parent; $i = [array]::IndexOf(@($blk.Statements), $_.Parent)
    ($i -ge 1) -and ($blk.Statements[$i - 1].Extent.Text -cmatch "^if \(\`$trust -cne 'PROCEED'\) \{ throw \('refused: launch trust \((preflight|prelaunch|post-copy)\): '") -and ($_.Extent.Text -ceq 'Set-VhTrustTier -State $script:vhLastTrust') })
Test-Row -Table 'S-TESTER static' -Row 'Set-VhTrustTier: three calls (and the generic first start), each right after a launch-trust refusal throw' -Got ([string]$stSetCalls.Count + ' ' + [string]$stSetAfter.Count) -Want '4 4'
# --- S-TESTER end ------------------------------------------------------------------------------------------
# --- S-GENERIC (finding b): exact digest and exact key names in Get-VhLaunchTrustDecision --------------------
$sgDigNl = New-TierState -Digest "0123456789ab`n"
Test-Row -Table 'S-GENERIC launch trust' -Row 'digest with a trailing newline' -Got (Get-Verdict (Get-VhLaunchTrustDecision -State $sgDigNl -ExpectedArm 'none' -TitleFull $tt)) -Want 'REFUSE'
function New-SgCaseState {
    param([string]$Level, [string]$Key)
    $st = New-TierState
    $o = $st
    if ($Level -ceq 'gate') { $o = $st.arm_gate } elseif ($Level -ceq 'private') { $o = $st.private }
    $v = $o.PSObject.Properties[$Key].Value
    $o.PSObject.Properties.Remove($Key)
    $o | Add-Member -NotePropertyName ($Key.Substring(0, 1).ToUpperInvariant() + $Key.Substring(1)) -NotePropertyValue $v
    return $st
}
$sgCase = @(
    @{ r = 'Arm_Gate'; l = 'top'; k = 'arm_gate' }
    @{ r = 'Private'; l = 'top'; k = 'private' }
    @{ r = 'Trust_tier'; l = 'gate'; k = 'trust_tier' }
    @{ r = 'Copy_record'; l = 'gate'; k = 'copy_record' }
    @{ r = 'Record_digest12'; l = 'gate'; k = 'record_digest12' }
    @{ r = 'Result'; l = 'gate'; k = 'result' }
    @{ r = 'Arm'; l = 'gate'; k = 'arm' }
    @{ r = 'Title_path'; l = 'private'; k = 'title_path' }
)
foreach ($c in $sgCase) { Test-Row -Table 'S-GENERIC launch trust' -Row ('key in another case: ' + $c.r) -Got (Get-VhLaunchTrustDecision -State (New-SgCaseState -Level $c.l -Key $c.k) -ExpectedArm 'none' -TitleFull $tt) -Want 'REFUSE: a vh state key name differs in case' }
Test-Row -Table 'S-GENERIC launch trust' -Row 'exact keys still proceed' -Got (Get-VhLaunchTrustDecision -State (New-TierState) -ExpectedArm 'none' -TitleFull $tt) -Want 'PROCEED'

# --- S-GENERIC (G4): launch facts at every phase, -ExtraEnv, block for another exe, wipe prefixes, kill filter ----
foreach ($n in $sgenericNames) { . ([scriptblock]::Create($top[$n].Extent.Text)) }
function New-SgFactsState {
    param([string]$Facts = 'inferred', [string]$Exe = 'vespera.exe', [string[]]$Omit = @(), [string]$CaseKey = '', [string]$Stem = 'larp')
    $st = New-TierState
    foreach ($kv in @(@('launch_facts', $Facts), @('engine_exe', $Exe), @('engine_stem', $Stem))) {
        if ($Omit -ccontains $kv[0]) { continue }
        $k = $kv[0]
        if ($CaseKey -ceq $k) { $k = $k.Substring(0, 1).ToUpperInvariant() + $k.Substring(1) }
        $st.arm_gate | Add-Member -NotePropertyName $k -NotePropertyValue $kv[1]
    }
    return $st
}
$sgGolden = Join-Path $PSScriptRoot '..\crates\mbench-runtime\tests\golden'
$sgAll = Get-LaunchProfileFromJson -Json ([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-all.json')).Trim())
$sgTwo = Get-LaunchProfileFromJson -Json ([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-two-missing.json')).Trim())
Test-Row -Table 'S-GENERIC block' -Row 'golden (all slots) passes the tool validator' -Got ([string]($null -ne $sgAll)) -Want 'True'
Test-Row -Table 'S-GENERIC block' -Row 'golden (two slots missing) passes the tool validator' -Got ([string]($null -ne $sgTwo)) -Want 'True'
$sgDefault = Get-LaunchDefaultProfile
$sgOther = Get-LaunchProfileFromJson -Json (([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-all.json')).Trim()) -replace 'vespera\.exe', 'kestrel.exe')
$sgLf = @(
    @{ r = 'profiled (pinned) + default block'; st = (New-SgFactsState -Facts 'profiled' -Exe 'larp.exe'); pf = ''; pe = ''; lp = $sgDefault; x = 0; rt = $false; want = 'PROCEED' }
    @{ r = 'inferred + its own generic block'; st = (New-SgFactsState); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'PROCEED' }
    @{ r = 'inferred, same facts at a later phase'; st = (New-SgFactsState); pf = 'inferred'; pe = 'vespera.exe'; lp = $sgAll; x = 0; rt = $false; want = 'PROCEED' }
    @{ r = 'launch_facts missing'; st = (New-SgFactsState -Omit @('launch_facts')); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: launch_facts missing' }
    @{ r = 'engine_exe missing'; st = (New-SgFactsState -Omit @('engine_exe')); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: engine_exe missing' }
    @{ r = 'Launch_facts in another case'; st = (New-SgFactsState -CaseKey 'launch_facts'); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: a launch-facts key differs in case' }
    @{ r = 'Engine_exe in another case'; st = (New-SgFactsState -CaseKey 'engine_exe'); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: a launch-facts key differs in case' }
    @{ r = 'launch_facts value in another case'; st = (New-SgFactsState -Facts 'Inferred'); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: launch_facts is not profiled or inferred' }
    @{ r = 'engine_exe with a folder'; st = (New-SgFactsState -Exe 'bin\vespera.exe'); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: engine_exe is not a plain exe name' }
    @{ r = 'phase mismatch: facts'; st = (New-SgFactsState -Facts 'profiled' -Exe 'larp.exe'); pf = 'inferred'; pe = 'larp.exe'; lp = $sgDefault; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: launch facts changed between phases' }
    @{ r = 'phase mismatch: exe'; st = (New-SgFactsState); pf = 'inferred'; pe = 'kestrel.exe'; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_STATE_FIELD: launch facts changed between phases' }
    @{ r = 'inferred + -ExtraEnv'; st = (New-SgFactsState); pf = ''; pe = ''; lp = $sgAll; x = 1; rt = $false; want = 'REFUSE: GENERIC_EXTRA_ENV: -ExtraEnv is not allowed when the launch settings were inferred' }
    @{ r = 'inferred + block for another exe'; st = (New-SgFactsState); pf = ''; pe = ''; lp = $sgOther; x = 0; rt = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block is for another exe' }
    @{ r = 'inferred + the default larp block'; st = (New-SgFactsState); pf = ''; pe = ''; lp = $sgDefault; x = 0; rt = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block is not the generic block' }
    @{ r = 'inferred + -Runtime'; st = (New-SgFactsState); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $true; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: -Runtime is not allowed when the launch settings were inferred' }
    @{ r = 'profiled + a generic block'; st = (New-SgFactsState -Facts 'profiled' -Exe 'larp.exe'); pf = ''; pe = ''; lp = $sgAll; x = 0; rt = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block for a profiled runtime' }
)
foreach ($c in $sgLf) { Test-Row -Table 'S-GENERIC launch facts' -Row $c.r -Got (Get-VhLaunchFactsDecision -State $c.st -PriorFacts $c.pf -PriorExe $c.pe -PriorStem $(if ($c.pf -or $c.pe) { 'larp' } else { '' }) -LaunchProfile $c.lp -ExtraEnvPairs $c.x -RuntimeMode $c.rt) -Want $c.want }
# --- S-GENERIC v2 (R5): the engine family stem from the consented record, at every phase, re-checked here --------
$sgClancyText = ([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-clancy-all.json')).Trim())
$sgClancy = Get-LaunchProfileFromJson -Json $sgClancyText
Test-Row -Table 'S-GENERIC v2 family' -Row 'golden clancy block passes the tool validator' -Got ([string]($null -ne $sgClancy)) -Want 'True'
$sgVesperaAsClancy = Get-LaunchProfileFromJson -Json ((([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-all.json')).Trim())) -replace 'vespera\.exe', 'clancy.exe')
$sgStemBad = 'REFUSE: GENERIC_STEM_REFUSED: engine_stem is not an allowed engine family'
$sgV2 = @(
    @{ r = 'clancy family + its own block'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'clancy'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = 'PROCEED' }
    @{ r = 'clancy family, same facts at a later phase'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'clancy'); pf = 'inferred'; pe = 'clancy.exe'; ps = 'clancy'; lp = $sgClancy; want = 'PROCEED' }
    @{ r = 'stem changed between record and launch (phase)'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'clancy'); pf = 'inferred'; pe = 'clancy.exe'; ps = 'larp'; lp = $sgClancy; want = 'REFUSE: GENERIC_STATE_FIELD: launch facts changed between phases' }
    @{ r = 'engine_stem missing'; st = (New-SgFactsState -Omit @('engine_stem')); pf = ''; pe = ''; ps = ''; lp = $sgAll; want = 'REFUSE: GENERIC_STATE_FIELD: engine_stem missing' }
    @{ r = 'Engine_stem in another case'; st = (New-SgFactsState -CaseKey 'engine_stem'); pf = ''; pe = ''; ps = ''; lp = $sgAll; want = 'REFUSE: GENERIC_STATE_FIELD: a launch-facts key differs in case' }
    @{ r = 'clancy family + the larp-style block renamed'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'clancy'); pf = ''; pe = ''; ps = ''; lp = $sgVesperaAsClancy; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block differs from the generic block for this exe' }
    @{ r = 'larp family + the clancy block'; st = (New-SgFactsState -Exe 'clancy.exe'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block differs from the generic block for this exe' }
    @{ r = 'clancy family, exe not named after it'; st = (New-SgFactsState -Stem 'clancy'); pf = ''; pe = ''; ps = ''; lp = $sgAll; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: the engine exe is not named after its family' }
    @{ r = 'profiled with another family'; st = (New-SgFactsState -Facts 'profiled' -Exe 'larp.exe' -Stem 'clancy'); pf = ''; pe = ''; ps = ''; lp = $sgDefault; want = 'REFUSE: GENERIC_STATE_FIELD: a profiled runtime is of the larp family' }
    @{ r = 'stem upper case'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'Clancy'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem too short'; st = (New-SgFactsState -Exe 'abc.exe' -Stem 'abc'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem with a separator'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem 'clan_cy'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem processor (wipes PROCESSOR_*)'; st = (New-SgFactsState -Exe 'processor.exe' -Stem 'processor'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem dotnet'; st = (New-SgFactsState -Exe 'dotnet.exe' -Stem 'dotnet'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem steam (another program folder)'; st = (New-SgFactsState -Exe 'steam.exe' -Stem 'steam'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem com1 (device)'; st = (New-SgFactsState -Exe 'com1.exe' -Stem 'com1'); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
    @{ r = 'stem not a string'; st = (New-SgFactsState -Exe 'clancy.exe' -Stem ''); pf = ''; pe = ''; ps = ''; lp = $sgClancy; want = $sgStemBad }
)
foreach ($c in $sgV2) { Test-Row -Table 'S-GENERIC v2 family' -Row $c.r -Got (Get-VhLaunchFactsDecision -State $c.st -PriorFacts $c.pf -PriorExe $c.pe -PriorStem $c.ps -LaunchProfile $c.lp -ExtraEnvPairs 0 -RuntimeMode $false) -Want $c.want }
foreach ($c in @(@('larp', 'True'), @('clancy', 'True'), @('vodka2', 'True'), @('Clancy', 'False'), @('abc', 'False'), @('a2345678901234567', 'False'), @('1abc', 'False'), @('', 'False'), @('larpcity', 'False'), @('generic', 'False'), @('lpt9', 'False'))) {
    Test-Row -Table 'S-GENERIC v2 family' -Row ('stem ' + $c[0]) -Got ([string](Test-VhEngineStem -Stem $c[0])) -Want $c[1]
}
# R3: the tool's deny list and the Rust ENGINE_STEM_DENY hold exactly the same entries (less larp, the default family),
# and every entry that has the stem shape is refused here.
$sgEngBlock = [regex]::Match([IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\crates\mbench-runtime\src\compat.rs')), '(?s)pub const ENGINE_STEM_DENY: &\[&str\] = &\[(.*?)\];').Groups[1].Value
$sgEngRsText = ($sgEngBlock -split "`n" | ForEach-Object { ($_ -split '//')[0] }) -join "`n"
$sgEngRs = @([regex]::Matches($sgEngRsText, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
$sgEngPsText = [regex]::Match([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'run-test.ps1')), '(?s)\nfunction Test-VhEngineStem \{.*?\n\}').Value
$sgEngPs = @([regex]::Matches(([regex]::Match($sgEngPsText, '(?s)\$deny = @\((.*?)\)\s*\n')).Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
$sgEngMissPs = @($sgEngRs | Where-Object { $sgEngPs -cnotcontains $_ })
$sgEngMissRs = @($sgEngPs | Where-Object { $sgEngRs -cnotcontains $_ })
$sgEngLet = @($sgEngRs | Where-Object { ($_ -cmatch '^[a-z][a-z0-9]{3,15}$') -and (Test-VhEngineStem -Stem $_) })
Test-Row -Table 'S-GENERIC v2 family' -Row 'the tool deny list mirrors ENGINE_STEM_DENY' -Got ([string]($sgEngRs.Count -gt 150) + '|' + ($sgEngMissPs -join ',') + '|' + ($sgEngMissRs -join ',') + '|' + ($sgEngLet -join ',')) -Want 'True|||'
# F1 (independent check): Windows program names are never accepted as an engine family stem.
Test-Row -Table 'S-GENERIC v2 family' -Row 'Windows program names are refused as stems' -Got ((@('explorer', 'svchost', 'lsass', 'winlogon', 'conhost', 'rundll32', 'taskmgr', 'notepad', 'psmodule', 'complus', 'csrss', 'wininit', 'services', 'smss', 'msedge', 'chrome', 'firefox') | Where-Object { Test-VhEngineStem -Stem $_ }) -join ',') -Want ''
$sgWpC = Get-VhWipePrefixes -LaunchPrefix 'CLANCY_' -Facts 'inferred' -EngineExe 'clancy.exe' -EngineStem 'clancy'
Test-Row -Table 'S-GENERIC v2 family' -Row 'wipe: block prefix, LARP_, family and exe stem' -Got ($sgWpC -join ',') -Want 'CLANCY_,LARP_'
Test-Row -Table 'S-GENERIC v2 family' -Row 'wipe: larp family unchanged' -Got ((Get-VhWipePrefixes -LaunchPrefix 'LARP_' -Facts 'inferred' -EngineExe 'vespera.exe' -EngineStem 'larp') -join ',') -Want 'LARP_,VESPERA_'
Test-Row -Table 'S-GENERIC v2 family' -Row 'wipe: a bad stem adds nothing' -Got ((Get-VhWipePrefixes -LaunchPrefix 'LARP_' -Facts 'inferred' -EngineExe 'vespera.exe' -EngineStem 'PATH') -join ',') -Want 'LARP_,VESPERA_'
$sgFsEnvC = Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $false -Launch $sgClancy
Test-Row -Table 'S-GENERIC v2 family' -Row 'clancy block env: CLANCY_ names only' -Got ([string]((@($sgFsEnvC.Keys | Where-Object { -not ([string]$_).StartsWith('CLANCY_') }).Count -eq 0) -and ($sgFsEnvC['CLANCY_NO_MODS'] -ceq '1') -and ($sgFsEnvC['CLANCY_DATA_DIR'] -ceq 'C:\x\data'))) -Want 'True'
$sgAnyGame = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $x.Extent.Text -ceq "[Diagnostics.Process]::GetProcessesByName('larp')" }, $true))
Test-Row -Table 'S-GENERIC v2 family' -Row 'no game check looks only for larp processes' -Got ([string]$sgAnyGame.Count) -Want '0'
Test-Row -Table 'S-GENERIC launch facts' -Row 'no state' -Got (Get-VhLaunchFactsDecision -State $null -LaunchProfile $sgAll) -Want 'REFUSE: GENERIC_STATE_FIELD: arm_gate missing'
# S-GENERIC (P3, verifier finding of 2026-12-16): an inferred block must equal the generic block the tool rebuilds
# from the exe name and the slots (the larpcity block; only exe, exe_names, runtime_profile and absent optional
# slots differ). Each variant below keeps exe and runtime_profile and passes the field validator.
$sgText = ([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-all.json')).Trim())
$sgMis = 'REFUSE: GENERIC_BLOCK_MISMATCH: the launch block differs from the generic block for this exe'
$sgExact = @(
    @{ r = 'golden, two optional slots missing'; j = ([IO.File]::ReadAllText((Join-Path $sgGolden 'generic-vespera-two-missing.json')).Trim()); want = 'PROCEED' }
    @{ r = 'env.data_dir null'; j = $sgText.Replace('"data_dir":"LARP_DATA_DIR"', '"data_dir":null'); want = $sgMis }
    @{ r = 'env.cache_dir null'; j = $sgText.Replace('"cache_dir":"LARP_CACHE_DIR"', '"cache_dir":null'); want = $sgMis }
    @{ r = 'env.no_mods null'; j = $sgText.Replace('"no_mods":"LARP_NO_MODS"', '"no_mods":null'); want = $sgMis }
    @{ r = 'env.input_script null'; j = $sgText.Replace('"input_script":"LARP_INPUT_SCRIPT"', '"input_script":null'); want = $sgMis }
    @{ r = 'env.data_dir another name'; j = $sgText.Replace('"data_dir":"LARP_DATA_DIR"', '"data_dir":"LARP_DATA_DIRX"'); want = $sgMis }
    @{ r = 'env.frame_rate another name'; j = $sgText.Replace('"frame_rate":"LARP_FRAME_RATE"', '"frame_rate":"LARP_FPS"'); want = $sgMis }
    @{ r = 'env.game_dir set'; j = $sgText.Replace('"game_dir":null', '"game_dir":"LARP_GAME_DIR"'); want = $sgMis }
    @{ r = 'env_prefix VESPERA_ (all names)'; j = $sgText.Replace('LARP_', 'VESPERA_'); want = $sgMis }
    @{ r = 'log.path another log'; j = $sgText.Replace('"path":"logs\\play.log"', '"path":"logs\\other.log"'); want = $sgMis }
    @{ r = 'log.meter_targets one dropped'; j = $sgText.Replace('"larp_gpu","larp_hle",', '"larp_gpu",'); want = $sgMis }
    @{ r = 'log.gpu_banner false'; j = $sgText.Replace('"gpu_banner":true', '"gpu_banner":false'); want = $sgMis }
    @{ r = 'console_required true'; j = $sgText.Replace('"console_required":false', '"console_required":true'); want = $sgMis }
    @{ r = 'run_args changed'; j = $sgText.Replace('"-skipToIIS"', '"-evil"'); want = $sgMis }
    @{ r = 'mods_dirs bin\mfg'; j = $sgText.Replace('"mods_dirs":["mods"]', '"mods_dirs":["bin\\mfg"]'); want = $sgMis }
    @{ r = 'settings_ini another file'; j = $sgText.Replace('"settings_ini":"data\\7952987A\\settings.ini"', '"settings_ini":"x.ini"'); want = $sgMis }
)
foreach ($c in $sgExact) {
    if ($c.j -ceq $sgText) { Test-Row -Table 'S-GENERIC exact block' -Row ($c.r + ' (variant built)') -Got 'unchanged' -Want 'changed'; continue }
    $lp = Get-LaunchProfileFromJson -Json $c.j
    $got = if ($null -eq $lp) { 'LAUNCH_PROFILE_INVALID' } else { Get-VhLaunchFactsDecision -State (New-SgFactsState) -PriorFacts '' -PriorExe '' -LaunchProfile $lp -ExtraEnvPairs 0 -RuntimeMode $false }
    Test-Row -Table 'S-GENERIC exact block' -Row $c.r -Got $got -Want $c.want
}
$sgWp = Get-VhWipePrefixes -LaunchPrefix 'LARP_' -Facts 'inferred' -EngineExe 'vespera.exe'
Test-Row -Table 'S-GENERIC env wipe' -Row 'inferred: LARP_ and VESPERA_' -Got ($sgWp -join ',') -Want 'LARP_,VESPERA_'
Test-Row -Table 'S-GENERIC env wipe' -Row 'profiled: the block prefix only' -Got ((Get-VhWipePrefixes -LaunchPrefix 'LARP_' -Facts 'profiled' -EngineExe 'larp.exe') -join ',') -Want 'LARP_'
foreach ($c in @(@('LARP_TRAINER', 'True'), @('larp_data_dir', 'True'), @('VESPERA_MODS', 'True'), @('vespera_data_dir', 'True'), @('VICTORY_MODS', 'False'), @('PATH', 'False'), @('VESPERAX', 'False'))) {
    Test-Row -Table 'S-GENERIC env wipe' -Row ('inherited ' + $c[0]) -Got ([string](Test-VhWipeName -Name $c[0] -Prefixes $sgWp)) -Want $c[1]
}
foreach ($c in @(
        @('C:\B\copy[1]\bin\vespera.exe', 'C:\B\copy[1]', 'True'),
        @('C:\B\copy1\bin\vespera.exe', 'C:\B\copy[1]', 'False'),
        @('C:\B\copy[1]x\bin\vespera.exe', 'C:\B\copy[1]', 'False'),
        @('C:\B\copyX\bin\larp.exe', 'C:\B\copy', 'False'),
        @('C:\B\COPY\bin\larp.exe', 'C:\B\copy\', 'True'),
        @('', 'C:\B\copy', 'False'),
        @('C:\B\copy\bin\larp.exe', '', 'False'))) {
    Test-Row -Table 'S-GENERIC kill filter' -Row ($c[0] + ' under ' + $c[1]) -Got ([string](Test-VhUnderRoot -Path $c[0] -Root $c[1])) -Want $c[2]
}
$sgPhase = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Get-VhLaunchFactsDecision' }, $true))
Test-Row -Table 'S-GENERIC static' -Row 'launch facts checked at the three phase calls (preflight, prelaunch, post-copy) and the generic first start preflight' -Got ([string]$sgPhase.Count) -Want '4'
# S-GENERIC first-start order: a generic block runs only on the gated Director path or as a plugin-free first start.
foreach ($c in @(
        @{ r = 'not generic: any path'; g = $false; v = $false; d = $false; s = $false; f = $false; want = 'PROCEED' }
        @{ r = 'generic on the gated Director path'; g = $true; v = $true; d = $true; s = $false; f = $false; want = 'PROCEED' }
        @{ r = 'generic first start, no plugin'; g = $true; v = $false; d = $false; s = $false; f = $true; want = 'PROCEED' }
        @{ r = 'generic plain run (no -FirstStart)'; g = $true; v = $false; d = $false; s = $false; f = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block needs the gated -ViceHook -Director path' }
        @{ r = 'generic -ViceHook without -Director'; g = $true; v = $true; d = $false; s = $false; f = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block needs the gated -ViceHook -Director path' }
        @{ r = 'generic Director path as a sweep'; g = $true; v = $true; d = $true; s = $true; f = $false; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic launch block needs the gated -ViceHook -Director path' }
        @{ r = 'generic first start with -ViceHook'; g = $true; v = $true; d = $false; s = $false; f = $true; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic first start stages no plugin and is not a sweep' }
        @{ r = 'generic first start with -ViceHook -Director'; g = $true; v = $true; d = $true; s = $false; f = $true; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic first start stages no plugin and is not a sweep' }
        @{ r = 'generic first start as a sweep'; g = $true; v = $false; d = $false; s = $true; f = $true; want = 'REFUSE: GENERIC_BLOCK_MISMATCH: a generic first start stages no plugin and is not a sweep' })) {
    Test-Row -Table 'S-GENERIC block path' -Row $c.r -Got (Get-GenericBlockPathDecision -Generic $c.g -ViceHook $c.v -Director $c.d -Sweep $c.s -FirstStart $c.f) -Want $c.want
}
foreach ($c in @(@($true, 'inferred', 'vespera.exe', 'VESPERA_NO_MODS'), @($true, 'inferred', 'larp.exe', ''), @($true, 'profiled', 'vespera.exe', ''), @($false, 'inferred', 'vespera.exe', ''), @($true, 'inferred', '..\x.exe', ''), @($true, 'inferred', '', ''), @($true, 'inferred', 'comspec.exe', ''), @($true, 'inferred', 'path.exe', ''), @($true, 'inferred', 'mbench.exe', ''), @($true, 'inferred', 'nvidia.exe', ''), @($true, 'inferred', 'con.x.exe', ''), @($true, 'inferred', 'com1.exe', ''), @($true, 'inferred', 'Vespera.exe', ''), @($true, 'inferred', 'vespera', ''), @($true, 'inferred', 'my-game_2.exe', 'MY-GAME_2_NO_MODS'))) {
    Test-Row -Table 'S-GENERIC first start env' -Row ('first start ' + $c[0] + ' ' + $c[1] + ' ' + $c[2]) -Got (Get-VhFirstStartStemNoMods -FirstStart $c[0] -Facts $c[1] -EngineExe $c[2]) -Want $c[3]
}
# G9 P4: the script's reserved stems hold every entry of the Rust GENERIC_STEM_DENY list.
$sgDenyRs = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\crates\mbench-runtime\src\compat.rs'))
$sgDenyBlock = [regex]::Match($sgDenyRs, '(?s)pub const GENERIC_STEM_DENY: &\[&str\] = &\[(.*?)\];').Groups[1].Value
$sgDenyMissing = @([regex]::Matches($sgDenyBlock, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value } | Where-Object { -not $top['Get-VhFirstStartStemNoMods'].Extent.Text.Contains("'" + $_ + "'") })
Test-Row -Table 'S-GENERIC first start env' -Row 'the reserved stems mirror GENERIC_STEM_DENY' -Got ([string]($sgDenyBlock.Length -gt 100) + '|' + ($sgDenyMissing -join ',')) -Want 'True|'
$sgFsEnv = Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $false -Launch (Get-LaunchProfileFromJson -Json $sgText)
Test-Row -Table 'S-GENERIC first start env' -Row 'the generic block without ViceHook sets LARP_NO_MODS' -Got ([string]$sgFsEnv['LARP_NO_MODS']) -Want '1'
$sgFsIf = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.IfStatementAst] -and @($x.Clauses | Where-Object { $_.Item1.Extent.Text -ceq "`$FirstStart -and ([string]`$launchProfile.runtime_profile -ceq 'generic-larp')" }).Count -eq 1 }, $true))
Test-Row -Table 'S-GENERIC static' -Row 'the generic first start preflight runs the arm-gated state with arm none' -Got ([string]($sgFsIf.Count -eq 1 -and $sgFsIf[0].Extent.Text.Contains("Get-VhGatedState -Phase 'preflight' -Arm 'none'") -and $sgFsIf[0].Extent.Text.Contains('Get-VhLaunchTrustDecision'))) -Want 'True'
Test-Row -Table 'S-GENERIC static' -Row 'the block path decision runs before any write' -Got ([string]($text.IndexOf('$gpDec = Get-GenericBlockPathDecision') -gt 0 -and $text.IndexOf('$gpDec = Get-GenericBlockPathDecision') -lt $text.IndexOf('New-Item -ItemType Directory -Force $cacheDirPath'))) -Want 'True'
$sgKill = @($ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -ceq 'Stop-Process' }, $true) | Where-Object { $_.Parent.Extent.Text -match '-like' })
Test-Row -Table 'S-GENERIC static' -Row 'no kill filter compares with -like' -Got ([string]$sgKill.Count) -Want '0'

# --- FIRST START (-FirstStart: the plain arm only, ends once the copy's saves and settings exist) -----------
# The overhead switches and -FrameCap need -SweepId (Get-OverheadArgsDecision), which -FirstStart refuses.
$fsNone = @{ ViceHook = $false; Director = $false; Plan = $false; PlanNonce = $false; PlanSha256 = $false; OmitEnvNonce = $false; Sweep = $false; Runtime = $false; AllowUnpinned = $false; DirectorPin = $false; ConsoleScripts = 0; ExtraEnvPairs = 0; Preset = $false; RecoverOnly = $false }
Test-Row -Table 'first start args' -Row 'plain arm' -Got (Get-FirstStartArgsDecision @fsNone) -Want 'PROCEED'
foreach ($k in @('ViceHook', 'Director', 'Plan', 'PlanNonce', 'PlanSha256', 'OmitEnvNonce', 'Sweep', 'Runtime', 'AllowUnpinned', 'DirectorPin', 'Preset', 'RecoverOnly')) {
    $a = $fsNone.Clone(); $a[$k] = $true
    Test-Row -Table 'first start args' -Row ("refuses -" + $k) -Got (Get-Verdict (Get-FirstStartArgsDecision @a)) -Want 'REFUSE'
}
foreach ($k in @('ConsoleScripts', 'ExtraEnvPairs')) {
    $a = $fsNone.Clone(); $a[$k] = 60
    Test-Row -Table 'first start args' -Row ("refuses " + $k) -Got (Get-Verdict (Get-FirstStartArgsDecision @a)) -Want 'REFUSE'
}
$fsWait = @(
    @{ r = 'nothing yet'; s = $false; t = $false; f = -1.0; e = 100.0; want = 'WAIT' }
    @{ r = 'settings only (copied by make-copy)'; s = $false; t = $true; f = -1.0; e = 100.0; want = 'WAIT' }
    @{ r = 'saves only'; s = $true; t = $false; f = -1.0; e = 100.0; want = 'WAIT' }
    @{ r = 'both found'; s = $true; t = $true; f = -1.0; e = 100.0; want = 'FOUND' }
    @{ r = 'found, settling'; s = $true; t = $true; f = 100.0; e = 110.0; want = 'WAIT' }
    @{ r = 'found, settled'; s = $true; t = $true; f = 100.0; e = 120.0; want = 'DONE' }
    @{ r = 'bound reached without the files'; s = $false; t = $true; f = -1.0; e = 1800.0; want = 'TIMEOUT' }
    @{ r = 'found at the bound still settles'; s = $true; t = $true; f = 1795.0; e = 1805.0; want = 'WAIT' }
)
foreach ($c in $fsWait) { Test-Row -Table 'first start wait' -Row $c.r -Got (Get-FirstStartWaitDecision -SavesPresent $c.s -SettingsPresent $c.t -FoundAt $c.f -Elapsed $c.e -MaxWaitS 1800) -Want $c.want }
# sgv2c F2: the generic first start's shader-preparation wait (asked only after the wait decision says DONE).
$fsPrepRows = @(
    @{ r = 'cache grew 10 s ago'; q = 10.0; e = 300.0; want = 'WAIT' }
    @{ r = 'cache quiet 44 s'; q = 44.0; e = 300.0; want = 'WAIT' }
    @{ r = 'cache quiet 45 s'; q = 45.0; e = 300.0; want = 'DONE' }
    @{ r = 'still growing at the limit'; q = 0.0; e = 2700.0; want = 'STILL' }
    @{ r = 'quiet at the limit is done'; q = 60.0; e = 2700.0; want = 'DONE' }
)
foreach ($c in $fsPrepRows) { Test-Row -Table 'first start prep' -Row $c.r -Got (Get-FirstStartPrepDecision -QuietFor $c.q -QuietS 45 -Elapsed $c.e -MaxWaitS 2700) -Want $c.want }
$fsT = Join-Path ([IO.Path]::GetTempPath()) ('mbench-probe-fscache-' + [guid]::NewGuid().ToString('N'))
try {
    $fsC = Join-Path $fsT 'cache'
    $fsAbs = Get-FirstStartCacheCount -Path $fsC
    Test-Row -Table 'first start prep' -Row 'no cache folder: 0, complete (quiet)' -Got ('{0} {1}' -f $fsAbs.Count, $fsAbs.Complete) -Want '0 True'
    New-Item -ItemType Directory -Force (Join-Path $fsC 'a\b') | Out-Null
    [IO.File]::WriteAllText((Join-Path $fsC 'a\one.bin'), 'x'); [IO.File]::WriteAllText((Join-Path $fsC 'a\b\two.bin'), 'x')
    $fsOut = New-Item -ItemType Directory -Force (Join-Path $fsT 'elsewhere')
    for ($i = 0; $i -lt 5; $i++) { [IO.File]::WriteAllText((Join-Path $fsOut.FullName ('f' + $i)), 'x') }
    $fsJ = New-Item -ItemType Junction -Path (Join-Path $fsC 'link') -Target $fsOut.FullName
    $fsN = Get-FirstStartCacheCount -Path $fsC
    Test-Row -Table 'first start prep' -Row 'a tree counts its entries; a junction inside is counted, never entered' -Got ('{0} {1}' -f $fsN.Count, $fsN.Complete) -Want '5 True'
    $fsB = Get-FirstStartCacheCount -Path $fsC -MaxEntries 2
    Test-Row -Table 'first start prep' -Row 'the entry bound ends the walk incomplete (counted as growth)' -Got ('{0} {1}' -f $fsB.Count, $fsB.Complete) -Want '2 False'
    $fsJr = New-Item -ItemType Junction -Path (Join-Path $fsT 'jcache') -Target $fsOut.FullName
    $fsR = Get-FirstStartCacheCount -Path $fsJr.FullName
    Test-Row -Table 'first start prep' -Row 'a junction as the cache folder is not followed: 0, complete (quiet)' -Got ('{0} {1}' -f $fsR.Count, $fsR.Complete) -Want '0 True'
} finally {
    foreach ($j in @((Join-Path $fsT 'jcache'), (Join-Path $fsT 'cache\link'))) { if (Test-Path -LiteralPath $j) { [IO.Directory]::Delete($j) } }
    if (Test-Path -LiteralPath $fsT) { Remove-Item -LiteralPath $fsT -Recurse -Force }
}
Test-Row -Table 'first start static' -Row 'the prep wait is only for a generic first start with inferred launch facts' -Got ([string]$text.Contains("`$fsPrep = `$FirstStart.IsPresent -and ([string]`$launchProfile.runtime_profile -ceq 'generic-larp') -and (`$script:vhLaunchFacts -ceq 'inferred')")) -Want 'True'
Test-Row -Table 'first start static' -Row 'the larp.exe first start ends as before (no prep: DONE)' -Got ([string]$text.Contains("`$fsPd = `$(if (`$fsPrep) { Get-FirstStartPrepDecision -QuietFor (`$elapsed - `$fsCacheGrewAt) -QuietS 45 -Elapsed `$elapsed -MaxWaitS ([double]`$MaxWaitWorldMinutes * 60) } else { 'DONE' })")) -Want 'True'
Test-Row -Table 'first start static' -Row 'still preparing ends through the existing kill path' -Got ([string]([regex]::Matches($text, '\$reason = ''first start still preparing''; break').Count)) -Want '1'
Test-Row -Table 'first start static' -Row '-FirstStart is a switch parameter' -Got ([string](@($ast.ParamBlock.Parameters | Where-Object { $_.Name.VariablePath.UserPath -ceq 'FirstStart' -and $_.StaticType -eq [System.Management.Automation.SwitchParameter] }).Count)) -Want '1'
Test-Row -Table 'first start static' -Row 'args decision is checked before any write' -Got ([string]($text.IndexOf('$fsArgs = Get-FirstStartArgsDecision') -gt 0 -and $text.IndexOf('$fsArgs = Get-FirstStartArgsDecision') -lt $text.IndexOf('New-Item -ItemType Directory -Force $out'))) -Want 'True'
Test-Row -Table 'first start static' -Row 'a started copy is refused before launch' -Got ([string]($text.Contains("throw 'refused: FIRST_START_DONE:") -and $text.IndexOf("throw 'refused: FIRST_START_DONE:") -lt $text.IndexOf('$p = Start-Process'))) -Want 'True'
Test-Row -Table 'first start static' -Row 'the loop ends through the existing kill path (break, no own kill)' -Got ([string]([regex]::Matches($text, '\$reason = ''first start (done|not done in time)''; break').Count)) -Want '2'
Test-Row -Table 'first start static' -Row '-FirstStartAgain is a switch parameter' -Got ([string](@($ast.ParamBlock.Parameters | Where-Object { $_.Name.VariablePath.UserPath -ceq 'FirstStartAgain' -and $_.StaticType -eq [System.Management.Automation.SwitchParameter] }).Count)) -Want '1'
Test-Row -Table 'first start static' -Row '-FirstStartAgain without -FirstStart is refused before any write' -Got ([string]($text.Contains("if (`$FirstStartAgain -and -not `$FirstStart) { throw 'refused: FIRST_START_ARGS:") -and $text.IndexOf("if (`$FirstStartAgain -and -not `$FirstStart)") -lt $text.IndexOf('New-Item -ItemType Directory -Force $out'))) -Want 'True'
Test-Row -Table 'first start static' -Row '-FirstStartAgain skips only the both-files refusal (an unusable copy still refuses)' -Got ([string]$text.Contains('if ($FirstStart -and ((-not $here) -or ((-not $FirstStartAgain) -and (Test-Path -LiteralPath $fsSaves')) -Want 'True'
Test-Row -Table 'first start static' -Row '-FirstStartAgain appears only in the param block, the args check and the both-files refusal' -Got ([string]([regex]::Matches($text, '\$FirstStartAgain').Count)) -Want '3'
Test-Row -Table 'first start static' -Row 'the plain arm env: no ViceHook means LARP_NO_MODS' -Got ((Get-VhPlannedEnv -Here 'C:\x' -InputScript 'C:\x\menu.txt' -ExtraPairs @() -ViceHook $false)['LARP_NO_MODS']) -Want '1'
# --- FIRST START end ---------------------------------------------------------------------------------------

# --- S-OPTI (O2 preset edit of the gated copy's OptiScaler.ini; O3 preset resolution and runtime loader roots) ---
$od = @{ Preset = '1440p-balanced-fg-off'; RuntimeMode = $false; Sweep = $false; ViceHook = $true; Director = $true; FirstStart = $false }
Test-Row -Table 'S-OPTI edit decision' -Row 'Director run, fg-off preset: apply after the director-installed gate' -Got (Get-OptiPresetDecision @od) -Want 'APPLY: director-installed'
$a = $od.Clone(); $a.Director = $false
Test-Row -Table 'S-OPTI edit decision' -Row 'ViceHook-only run: apply after the vicehook gate' -Got (Get-OptiPresetDecision @a) -Want 'APPLY: vicehook'
$a = $od.Clone(); $a.RuntimeMode = $true
Test-Row -Table 'S-OPTI edit decision' -Row 'a runtime run writes no OptiScaler.ini' -Got (Get-Verdict (Get-OptiPresetDecision @a)) -Want 'SKIP: a launcher runtime run writes no OptiScaler.ini'
$a = $od.Clone(); $a.Sweep = $true
Test-Row -Table 'S-OPTI edit decision' -Row 'a sweep run writes none' -Got ([string](Get-OptiPresetDecision @a).StartsWith('SKIP')) -Want 'True'
$a = $od.Clone(); $a.FirstStart = $true
Test-Row -Table 'S-OPTI edit decision' -Row 'a first start writes none' -Got ([string](Get-OptiPresetDecision @a).StartsWith('SKIP')) -Want 'True'
$a = $od.Clone(); $a.ViceHook = $false; $a.Director = $false
Test-Row -Table 'S-OPTI edit decision' -Row 'a run without the plugin gate writes none' -Got ([string](Get-OptiPresetDecision @a).StartsWith('SKIP')) -Want 'True'
$a = $od.Clone(); $a.Preset = '1440p-balanced-fg-on'
Test-Row -Table 'S-OPTI edit decision' -Row 'a frame-generation-on preset writes none (never turned on)' -Got ([string](Get-OptiPresetDecision @a).StartsWith('SKIP')) -Want 'True'
foreach ($bad in @('', '1440p-ultra-fg-off', '1440P-balanced-fg-off', '1440p-balanced-fg-off ')) {
    $a = $od.Clone(); $a.Preset = $bad
    Test-Row -Table 'S-OPTI edit decision' -Row ("not a closed fg-off preset id: '" + $bad + "'") -Got ([string](Get-OptiPresetDecision @a).StartsWith('SKIP')) -Want 'True'
}
$iOptiLeft = $text0.IndexOf('$optiLeft = Invoke-Mbench -Arguments @(''opti-preset'', ''restore'')')
$iPreGate = $text0.IndexOf("`$pre = Get-VhGatedState -Phase 'preflight'")
$iOptiApply = $text0.IndexOf('$oa = Invoke-Mbench -Arguments @(''opti-preset'', ''apply''')
$iPostGate = $text0.IndexOf("Get-VhGatedState -Phase 'postcopy'")
$iPreLaunchGate = $text0.IndexOf("Get-VhGatedState -Phase 'prelaunch'")
$iSpawn = $text0.IndexOf('$p = Start-Process')
$iFinally = $text0.IndexOf("} finally {`n    if (`$reason -ceq 'unknown'")
if ($iFinally -lt 0) { $iFinally = $text0.IndexOf("} finally {`r`n    if (`$reason -ceq 'unknown'") }
$iAliveWait = $text0.IndexOf('$vhAlive = (Get-VhLarpAlive).Count -gt 0')
$iOptiRestore = $text0.IndexOf('$orr = Invoke-Mbench -Arguments @(''opti-preset'', ''restore'')')
Test-Row -Table 'S-OPTI static' -Row 'a pending edit is restored before the preflight gate (else the run refuses)' -Got ([string](($iOptiLeft -gt 0) -and ($iOptiLeft -lt $iPreGate) -and $text0.Contains("if (`$optiLeft.ExitCode -ne 0) { throw ('refused: OPTI_PRESET_PENDING: '"))) -Want 'True'
Test-Row -Table 'S-OPTI static' -Row 'the edit runs after the last arm gate and before the spawn' -Got ([string](($iOptiApply -gt $iPostGate) -and ($iOptiApply -gt $iPreLaunchGate) -and ($iOptiApply -lt $iSpawn) -and ($iPostGate -gt 0))) -Want 'True'
Test-Row -Table 'S-OPTI static' -Row 'the edit runs only on the APPLY decision and names the gated root' -Got ([string]$text0.Contains("if ((-not `$PlanOnly) -and `$optiDec.StartsWith('APPLY: ')) {") + ' ' + [string]$text0.Contains("'--arm', `$optiDec.Substring(7), '--expect-root', `$here)")) -Want 'True True'
Test-Row -Table 'S-OPTI static' -Row 'the restore runs in finally after the game-gone wait' -Got ([string](($iOptiRestore -gt $iFinally) -and ($iOptiRestore -gt $iAliveWait) -and ($iFinally -gt 0))) -Want 'True'
Test-Row -Table 'S-OPTI static' -Row 'PowerShell never writes OptiScaler.ini (mbench is the one writer)' -Got ([string]([regex]::Matches($text0, '(WriteAllBytes|WriteAllText|Set-Content|Out-File)[^\r\n]*[Oo]pti[Ss]caler').Count)) -Want '0'
Test-Row -Table 'S-OPTI static' -Row 'one apply call, two restore calls' -Got ([string]([regex]::Matches($text0, "'opti-preset', 'apply'").Count) + ' ' + [string]([regex]::Matches($text0, "'opti-preset', 'restore'").Count)) -Want '1 2'

# O3: the preset resolution through the profile's own slot only (process == planned == preset, ordinal).
$resPlanned = [ordered]@{ LARP_CACHE_DIR = 'E:\VODKA\cache'; LARP_RESOLUTION = '2560x1440' }
$resOk = @{ Names = @('PATH', 'LARP_RESOLUTION'); ResolutionName = 'LARP_RESOLUTION'; Planned = $resPlanned; ProcessValues = @{ LARP_RESOLUTION = '2560x1440' }; PresetResolution = '2560x1440' }
Test-Row -Table 'S-OPTI preset env' -Row "the tool's own value accepted" -Got (Get-PresetEnvDecision @resOk) -Want 'PROCEED'
$a = $resOk.Clone(); $a.ProcessValues = @{ LARP_RESOLUTION = '1920x1080' }
Test-Row -Table 'S-OPTI preset env' -Row 'a process value different from the preset refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.Planned = [ordered]@{ LARP_RESOLUTION = '1920x1080' }
Test-Row -Table 'S-OPTI preset env' -Row 'a planned value different from the preset refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.Planned = [ordered]@{ LARP_CACHE_DIR = 'x' }
Test-Row -Table 'S-OPTI preset env' -Row "a user's LARP_RESOLUTION the tool did not plan refused" -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.ResolutionName = ''
Test-Row -Table 'S-OPTI preset env' -Row "a user's LARP_RESOLUTION on a profile whose prefix is not LARP_ (no slot) refused" -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.ExtraNames = @('LARP_RESOLUTION')
Test-Row -Table 'S-OPTI preset env' -Row '-ExtraEnv LARP_RESOLUTION refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
Test-Row -Table 'S-OPTI preset env' -Row '-ExtraEnv larp_resolution (case) refused before any write' -Got (Get-Verdict (Get-PresetEnvDecision -Names @() -ExtraNames @('larp_resolution'))) -Want 'REFUSE'
$a = $resOk.Clone(); $a.Names = @('larp_resolution'); $a.ProcessValues = @{ larp_resolution = '2560x1440' }
Test-Row -Table 'S-OPTI preset env' -Row 'a name not exactly LARP_RESOLUTION (case) refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.Names = @('LARP_RESOLUTION', 'LARP_UPSCALER_SCALE')
Test-Row -Table 'S-OPTI preset env' -Row 'every other preset name stays refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
$a = $resOk.Clone(); $a.PresetResolution = ''; $a.ProcessValues = @{ LARP_RESOLUTION = '' }; $a.Planned = [ordered]@{ LARP_RESOLUTION = '' }
Test-Row -Table 'S-OPTI preset env' -Row 'no preset resolution: refused' -Got (Get-Verdict (Get-PresetEnvDecision @a)) -Want 'REFUSE'
Test-Row -Table 'S-OPTI static' -Row 'the -ExtraEnv preset-name refusal sits in the preset preflight (before any write)' -Got ([string](($text0.IndexOf('$pe0 = Get-PresetEnvDecision -Names @() -ExtraNames') -gt 0) -and ($text0.IndexOf('$pe0 = Get-PresetEnvDecision -Names @() -ExtraNames') -lt $text0.IndexOf('New-Item -ItemType Directory -Force $out')))) -Want 'True'
# The VODKA profile slot (launchers.json) and the profile validator.
$vodkaEnv = [pscustomobject]@{ data_dir = 'LARP_DATA_DIR'; cache_dir = 'LARP_CACHE_DIR'; game_dir = $null; input_script = 'LARP_INPUT_SCRIPT'; no_mods = 'LARP_NO_MODS'; frame_rate = 'LARP_FRAME_RATE'; dlss_path = 'LARP_DLSS_PATH'; fsr_path = 'LARP_FSR_PATH'; ds_triggers = 'LARP_DS_TRIGGERS'; prompts = 'LARP_PROMPTS'; trainer = 'LARP_TRAINER'; resolution = 'LARP_RESOLUTION' }
$lpVodka = [pscustomobject]@{ exe = 'vodka.exe'; exe_names = @('vodka.exe'); env_prefix = 'LARP_'; env = $vodkaEnv; log = $lpDefault.log; banner = 'larp'; console_required = $true; game_dir_source = 'runner_launcher_config'; mods_dirs = @('mods'); run_args = @('run', '{game}', '--execute', '--console', '{console}'); runtime_profile = 'larp'; settings_ini = 'data\7952987A\settings.ini' }
$lpVodkaDec = Get-LaunchProfileDecision -Profile $lpVodka
Test-Row -Table 'S-OPTI launch profile' -Row 'the resolution slot LARP_RESOLUTION accepted' -Got ([string]($null -ne $lpVodkaDec)) -Want 'True'
$lpBadRes = $lpVodka.PSObject.Copy(); $lpBadRes.env = $vodkaEnv.PSObject.Copy(); $lpBadRes.env.resolution = 'LARP_RES'
Test-Row -Table 'S-OPTI launch profile' -Row 'another resolution slot name refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpBadRes))) -Want 'True'
$clancyRes = $lpClancy.env.PSObject.Copy(); $clancyRes | Add-Member -NotePropertyName resolution -NotePropertyValue 'LARP_RESOLUTION'
$lpClancyRes = $lpClancy.PSObject.Copy(); $lpClancyRes.env = $clancyRes
Test-Row -Table 'S-OPTI launch profile' -Row 'LARP_RESOLUTION on a profile whose prefix is not LARP_ refused' -Got ([string]($null -eq (Get-LaunchProfileDecision -Profile $lpClancyRes))) -Want 'True'
$lpNullRes = $lpVodka.PSObject.Copy(); $lpNullRes.env = $vodkaEnv.PSObject.Copy(); $lpNullRes.env.resolution = $null
Test-Row -Table 'S-OPTI launch profile' -Row 'a null resolution slot accepted (sets nothing)' -Got ([string]($null -ne (Get-LaunchProfileDecision -Profile $lpNullRes))) -Want 'True'
$veRes = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -Launch $lpVodkaDec -CacheDir 'E:\VODKA\cache' -LoaderRoots @{ dlss = 'E:\VODKA\dlss'; fsr = 'E:\VODKA\fsr' } -PresetResolution '2560x1440'
Test-Row -Table 'S-OPTI planned env' -Row 'VODKA preset run: LARP_RESOLUTION = the preset, loader roots from the decision' -Got ([string]$veRes['LARP_RESOLUTION'] + ' | ' + [string]$veRes['LARP_FSR_PATH'] + ' | ' + [string]$veRes['LARP_DLSS_PATH']) -Want '2560x1440 | E:\VODKA\fsr | E:\VODKA\dlss'
$veNo = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -Launch $lpVodkaDec -CacheDir 'E:\VODKA\cache'
Test-Row -Table 'S-OPTI planned env' -Row 'no preset: no LARP_RESOLUTION' -Got ([string]$veNo.Contains('LARP_RESOLUTION')) -Want 'False'
$veLarp = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -Launch $lpDefault -PresetResolution '2560x1440'
Test-Row -Table 'S-OPTI planned env' -Row 'a profile without the slot never gets LARP_RESOLUTION' -Got ([string]$veLarp.Contains('LARP_RESOLUTION') + ' ' + [string]$veLarp['LARP_FSR_PATH']) -Want 'False D:\Bench\Larp\bin\fsr'
# F5b: a -Runtime run with no -LaunchProfileJson (no launch block, or loader roots the decision left unnamed):
# never an empty-string LARP_DLSS_PATH / LARP_FSR_PATH in the planned env.
$veF5bNull = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -CacheDir 'E:\VODKA\cache' -LoaderRoots @{}
Test-Row -Table 'S-OPTI planned env' -Row 'F5b: no launch block, no root named: both loader names absent (never empty)' -Got ([string]$veF5bNull.Contains('LARP_DLSS_PATH') + ' ' + [string]$veF5bNull.Contains('LARP_FSR_PATH')) -Want 'False False'
$veF5bOne = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -CacheDir 'E:\VODKA\cache' -LoaderRoots @{ fsr = 'E:\VODKA\fsr' }
Test-Row -Table 'S-OPTI planned env' -Row 'F5b: no launch block, fsr root decided: that root, dlss absent' -Got ([string]$veF5bOne['LARP_FSR_PATH'] + ' ' + [string]$veF5bOne.Contains('LARP_DLSS_PATH')) -Want 'E:\VODKA\fsr False'
$veF5bProf = Get-VhPlannedEnv -Here 'D:\Bench\Larp' -InputScript 'C:\I\menu.txt' -ExtraPairs @() -ViceHook $true -OwnData $true -Launch $lpDefault -CacheDir 'E:\VODKA\cache' -LoaderRoots @{ dlss = 'E:\VODKA\dlss' }
Test-Row -Table 'S-OPTI planned env' -Row 'F5b: default launch block, dlss root decided: that root, fsr absent' -Got ([string]$veF5bProf['LARP_DLSS_PATH'] + ' ' + [string]$veF5bProf.Contains('LARP_FSR_PATH')) -Want 'E:\VODKA\dlss False'
$veF5bAll = @($veF5bNull, $veF5bOne, $veF5bProf) | ForEach-Object { $h = $_; @($h.Keys | Where-Object { ([string]$h[$_]) -ceq '' }) }
Test-Row -Table 'S-OPTI planned env' -Row 'F5b: no empty-string value in any of these planned envs' -Got ([string]@($veF5bAll).Count) -Want '0'
Test-Row -Table 'S-OPTI static' -Row 'F5b: the runtime loader-root loop falls back to the built-in names without a launch block' -Got ([string]$text0.Contains("`$(if (`$null -eq `$launchProfile -or `$null -eq `$launchProfile.env) { `$(if (`$lk -ceq 'dlss') { 'LARP_DLSS_PATH' } else { 'LARP_FSR_PATH' }) }")) -Want 'True'
# O3: runtime loader roots (attrs: drive .. folder; 0x10 folder, 0x410 junction folder, 0x20 file).
$ldRows = @(
    @{ r = "the runtime's own plain fsr folder"; rt = 'E:\VODKA'; own = @(0x10, 0x10, 0x10); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'PROCEED:E:\VODKA\fsr' }
    @{ r = 'an empty root refused'; rt = ''; own = @(0x10, 0x10); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'a drive-relative root refused'; rt = '\bin'; own = @(0x10, 0x10); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'a drive root alone refused'; rt = 'E:\'; own = @(0x10, 0x10); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'a junctioned runtime fsr folder refused (no fallback)'; rt = 'E:\VODKA'; own = @(0x10, 0x10, 0x410); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'a reparse point above the runtime fsr folder refused'; rt = 'E:\VODKA'; own = @(0x10, 0x410, 0x10); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'a file named fsr refused'; rt = 'E:\VODKA'; own = @(0x10, 0x10, 0x20); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = "no own folder: the gated copy's bin\fsr"; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'PROCEED:D:\Bench\Larp\bin\fsr' }
    @{ r = "no own folder, the copy's gate did not pass in this run: refused"; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = 'D:\Bench\Larp'; g = $false; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
    @{ r = 'no own folder, a copy in the run but no root named: refused'; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = ''; g = $true; ba = $null; want = 'REFUSE' }
    @{ r = 'F5: no own folder, runner-only (no copy at all): DEFAULT (left unset, LOADER_ROOT_DEFAULT)'; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = ''; g = $false; ba = $null; nb = $true; want = 'DEFAULT' }
    @{ r = "F5: runner-only with the runtime's own plain folder: that folder"; rt = 'E:\VODKA'; own = @(0x10, 0x10, 0x10); b = ''; g = $false; ba = $null; nb = $true; want = 'PROCEED:E:\VODKA\fsr' }
    @{ r = "F5: runner-only with a junction as the runtime's folder: refused (never DEFAULT)"; rt = 'E:\VODKA'; own = @(0x10, 0x10, 0x410); b = ''; g = $false; ba = $null; nb = $true; want = 'REFUSE' }
    @{ r = 'F5: runner-only, a reparse point above the missing folder: refused'; rt = 'E:\VODKA'; own = @(0x10, 0x410, $null); b = ''; g = $false; ba = $null; nb = $true; want = 'REFUSE' }
    @{ r = "no own folder, the copy's bin\fsr a junction: refused"; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x410); want = 'REFUSE' }
    @{ r = "no own folder, the copy's bin\fsr missing: refused"; rt = 'E:\VODKA'; own = @(0x10, 0x10, $null); b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, $null); want = 'REFUSE' }
    @{ r = 'unreadable attributes refused'; rt = 'E:\VODKA'; own = $null; b = 'D:\Bench\Larp'; g = $true; ba = @(0x10, 0x10, 0x10, 0x10, 0x10); want = 'REFUSE' }
)
foreach ($c in $ldRows) {
    Test-Row -Table 'S-OPTI loader root' -Row $c.r -Got (Get-Verdict (Get-RuntimeLoaderRootDecision -RtDir $c.rt -Kind 'fsr' -OwnAttrs $c.own -BenchRoot $c.b -BenchGatePassed $c.g -BenchAttrs $c.ba -NoBench ([bool]$c.nb))) -Want $c.want
}
Test-Row -Table 'S-OPTI static' -Row 'F5: -NoBench only from the runner-only flag; DEFAULT is skipped (never a root) and removed from the planned env' -Got ([string]$text0.Contains('-NoBench $rtNoBench') + ' ' + [string]$text0.Contains("if (`$ld -ceq 'DEFAULT') { `$loaderDefault += `$slot;") + ' ' + [string]$text0.Contains('foreach ($ldn in $loaderDefault) { if ($planEnv.Contains($ldn)) { $planEnv.Remove($ldn) } }') + ' ' + [string]($text0.IndexOf('foreach ($ldn in $loaderDefault)') -gt $text0.IndexOf('$planEnv = Get-VhPlannedEnv -Here $here'))) -Want 'True True True True'
Test-Row -Table 'S-OPTI static' -Row 'F5: the summary records LOADER_ROOT_DEFAULT' -Got ([string]$text0.Contains("if (`$loaderDefault.Count) { `$summary['loader_root_notes'] = @('LOADER_ROOT_DEFAULT') }")) -Want 'True'
Test-Row -Table 'S-OPTI loader root' -Row 'not a loader kind refused' -Got (Get-Verdict (Get-RuntimeLoaderRootDecision -RtDir 'E:\VODKA' -Kind 'xess' -OwnAttrs @(0x10, 0x10, 0x10))) -Want 'REFUSE'
Test-Row -Table 'S-OPTI static' -Row 'loader roots only on a runtime run, after the copy gate flag, passed to the main env call' -Got ([string](($text0.IndexOf('$loaderRoots = $null') -gt $text0.IndexOf('$benchGatePassed = $true')) -and $text0.Contains("if (`$rtMode) {`n    `$loaderRoots = @{}") -or $text0.Contains("if (`$rtMode) {`r`n    `$loaderRoots = @{}")) + ' ' + [string]$text0.Contains('-LoaderRoots $loaderRoots -PresetResolution $presetResolution -CacheDir $rtCache')) -Want 'True True'
Test-Row -Table 'S-OPTI static' -Row 'the copy gate flag is set only after the preflight launch trust passed' -Got ([string](([regex]::Matches($text0, '\$benchGatePassed = \$true').Count -eq 1) -and ($text0.IndexOf('$benchGatePassed = $true') -gt $text0.IndexOf("`$trust = Get-VhLaunchTrustDecision -State `$script:vhLastTrust -ExpectedArm 'none'")))) -Want 'True'
# --- S-OPTI end ---------------------------------------------------------------------------------------------

Write-Host ("probes: {0} pass, {1} fail; harness-negative rows caught {2}, missed {3}" -f $script:pass, $script:fail, $script:negCaught, $script:negMissed)
if ($script:fail -eq 0 -and $script:negMissed -eq 0 -and $script:negCaught -eq 4) { Write-Host 'PROBES OK'; exit 0 }
Write-Host 'PROBES FAILED'
exit 1
