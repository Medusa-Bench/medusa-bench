# FIX-5 file-system fixture for the ViceHook shadow-copy cleanup in tools\run-test.ps1 (PLAN-V1 FIX-5, SECFIX5).
# Loads Get-VhPathChain, Get-VhPathAttrs and the seven FIX-5 functions from run-test.ps1 through the AST
# (run-test.ps1's own top-level code never runs), builds every case under its own scratch tree
# <workspace>\target\fix5-fixture\<guid>\ and calls the functions on it. It never reads, lists or writes the
# real %TEMP%\ViceHook, starts no process and never launches the game.
#
#   powershell.exe -NoProfile -NonInteractive -File tools\run-test-shadow-fixture.ps1
#   prints SHADOW FIXTURE OK (exit 0) or SHADOW FIXTURE FAILED (exit 1); a refusal exits 2.
$ErrorActionPreference = 'Stop'

if (-not (@([Environment]::GetCommandLineArgs()) | Where-Object { $_ -ieq '-NonInteractive' })) {
    Write-Host 'refused: run under powershell.exe -NonInteractive (any host prompt must throw)'
    exit 2
}

$target = Join-Path $PSScriptRoot 'run-test.ps1'
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($target, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -ne 0) { Write-Host "run-test.ps1: $($parseErrors.Count) parse errors"; exit 2 }
$top = @{}
foreach ($st in $ast.EndBlock.Statements) {
    if ($st -is [System.Management.Automation.Language.FunctionDefinitionAst]) { $top[$st.Name] = $st }
}
$load = @('Get-VhPathChain', 'Get-VhPathAttrs', 'Get-VhShadowFolderDecision', 'Get-VhShadowRootDecision', 'Get-VhShadowRoots',
    'Get-VhShadowFacts', 'Invoke-VhShadowCleanup', 'Remove-VhPlainEntry', 'Read-VhMarkerPid')
foreach ($n in $load) {
    if (-not $top.ContainsKey($n)) { Write-Host "run-test.ps1 has no top-level function $n"; exit 2 }
    . ([scriptblock]::Create($top[$n].Extent.Text))
}

# The scratch tree, and the refusal: it must not equal, lie under or contain any real shadow root.
$ws = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$fixRoot = $ws.TrimEnd('\') + '\target\fix5-fixture'
$guid = [guid]::NewGuid().ToString('N')
$base = $fixRoot + '\' + $guid
foreach ($r in @(Get-VhShadowRoots)) {
    $rp = $r.TrimEnd('\') + '\'
    $bp = $base + '\'
    if ($bp.StartsWith($rp, [StringComparison]::OrdinalIgnoreCase) -or $rp.StartsWith($bp, [StringComparison]::OrdinalIgnoreCase)) {
        Write-Host 'refused: the scratch tree overlaps a real shadow root'
        exit 2
    }
}
if ($null -eq (Get-VhPathChain -Path $base)) { Write-Host 'refused: scratch path form'; exit 2 }
[void][IO.Directory]::CreateDirectory($base)

$PF = ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::ASCII.GetBytes('fix5-fixture'))) -replace '-', '').ToLowerInvariant()
$asiBytes = [Text.Encoding]::ASCII.GetBytes('fix5-fixture')
$otherBytes = [Text.Encoding]::ASCII.GetBytes('fix5-fixture-other')
$script:fail = 0
$script:pass = 0
$script:handles = [System.Collections.Generic.List[object]]::new()
$script:denied = [System.Collections.Generic.List[object]]::new()

function Test-Case {
    param([string]$Case, [bool]$Ok, [string]$Detail = '')
    if ($Ok) { $script:pass++; Write-Host "pass $Case" } else { $script:fail++; Write-Host "FAIL $Case $Detail" }
}
function New-Dir { param([string]$P) [void][IO.Directory]::CreateDirectory($P); return $P }
function New-Asi { param([string]$Dir, [byte[]]$Bytes = $asiBytes) $f = $Dir + '\lbench-director.asi'; [IO.File]::WriteAllBytes($f, $Bytes); return $f }
function New-Junction {
    param([string]$Link, [string]$To)
    $null = New-Item -ItemType Junction -Path $Link -Value $To
    if ((([int64][IO.File]::GetAttributes($Link)) -band 0x400) -eq 0) { throw 'fixture: junction not created' }
}
function Test-Bytes { param([string]$F, [byte[]]$B) return ([IO.File]::Exists($F) -and ([Convert]::ToBase64String([IO.File]::ReadAllBytes($F)) -ceq [Convert]::ToBase64String($B))) }
function Format-Pairs {
    param($Items, [string]$Second)
    return ((@($Items) | ForEach-Object { [string]$_['folder'] + '|' + $(if ($null -eq $_[$Second]) { '<null>' } else { [string]$_[$Second] }) }) -join ',')
}
function Add-Deny {
    param([string]$Dir)
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($sid, [Security.AccessControl.FileSystemRights]::ListDirectory, [Security.AccessControl.AccessControlType]::Deny)
    $acl = [IO.Directory]::GetAccessControl($Dir)
    $acl.AddAccessRule($rule)
    [IO.Directory]::SetAccessControl($Dir, $acl)
    $script:denied.Add([pscustomobject]@{ Dir = $Dir; Rule = $rule })
}
function Remove-Denies {
    foreach ($d in $script:denied) {
        try { $acl = [IO.Directory]::GetAccessControl($d.Dir); $null = $acl.RemoveAccessRule($d.Rule); [IO.Directory]::SetAccessControl($d.Dir, $acl) } catch { Write-Host 'warning: deny ACE not removed' }
    }
    $script:denied.Clear()
}
# One cleanup call; every stream other than the result is captured. The case fails on any stream record.
function Invoke-Case {
    param([string]$Root, [bool]$GameGone = $true)
    $all = @(& { Invoke-VhShadowCleanup -Roots @($Root) -LaunchedPid 4242 -PinnedSha $PF -GameGone $GameGone } *>&1)
    $res = @($all | Where-Object { $_ -is [hashtable] -and $_.ContainsKey('removed') })
    $other = @($all | Where-Object { -not ($_ -is [hashtable] -and $_.ContainsKey('removed')) })
    $leak = @($other | Where-Object { ([string]$_).Contains($guid) }).Count
    return [pscustomobject]@{ R = $(if ($res.Count -eq 1) { $res[0] } else { $null }); Streams = $other.Count; Leak = $leak }
}
function Test-Result {
    param([string]$Case, $X, [string]$Removed, [string]$Left, [int]$RootRemoved = -1, [int]$Failures = -1, [int]$MinFailures = -1, [bool]$Extra = $true)
    if ($null -eq $X.R) { Test-Case $Case $false 'no single result'; return }
    $gotRem = Format-Pairs $X.R.removed 'sha256'
    $gotLeft = Format-Pairs $X.R.left 'reason'
    $ok = ($gotRem -ceq $Removed) -and ($gotLeft -ceq $Left) -and ($X.Streams -eq 0) -and ($X.Leak -eq 0) -and $Extra
    if ($RootRemoved -ge 0) { $ok = $ok -and ($X.R.root_removed -eq $RootRemoved) }
    if ($Failures -ge 0) { $ok = $ok -and ($X.R.failures -eq $Failures) }
    if ($MinFailures -ge 0) { $ok = $ok -and ($X.R.failures -ge $MinFailures) }
    Test-Case $Case $ok ("removed [$gotRem] left [$gotLeft] root_removed $($X.R.root_removed) failures $($X.R.failures) streams $($X.Streams) leak $($X.Leak) extra $Extra")
}
function New-CaseRoot { param([string]$Id) $c = New-Dir ($base + '\' + $Id); return [pscustomobject]@{ Case = $c; Root = (New-Dir ($c + '\ViceHook')) } }

try {
    # F1
    $t = New-CaseRoot 'F1'; $null = New-Asi (New-Dir ($t.Root + '\4242-1'))
    $x = Invoke-Case $t.Root
    Test-Result 'F1 one pinned folder' $x "4242-1|$PF" '' -RootRemoved 1 -Failures 0 -Extra (-not [IO.Directory]::Exists($t.Root))
    # F2
    $t = New-CaseRoot 'F2'; $null = New-Asi (New-Dir ($t.Root + '\4242-1')); $null = New-Asi (New-Dir ($t.Root + '\4242-2'))
    $x = Invoke-Case $t.Root
    Test-Result 'F2 two pinned folders' $x "4242-1|$PF,4242-2|$PF" '' -RootRemoved 1 -Failures 0 -Extra (-not [IO.Directory]::Exists($t.Root))
    # F3
    $t = New-CaseRoot 'F3'; $f = New-Asi (New-Dir ($t.Root + '\4243-1'))
    $x = Invoke-Case $t.Root
    Test-Result 'F3 pid mismatch' $x '' '4243-1|pid_mismatch' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($t.Root))
    # F4
    $t = New-CaseRoot 'F4'; $f = New-Asi (New-Dir ($t.Root + '\42420-1'))
    $x = Invoke-Case $t.Root
    Test-Result 'F4 pid prefix' $x '' '42420-1|pid_mismatch' -RootRemoved 0 -Extra (Test-Bytes $f $asiBytes)
    # F5
    $t = New-CaseRoot 'F5'; $d = New-Dir ($t.Root + '\4242-1'); $f = New-Asi $d; [IO.File]::WriteAllBytes($d + '\x.txt', $otherBytes)
    $x = Invoke-Case $t.Root
    Test-Result 'F5 extra file' $x '' '4242-1|extra_file' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and (Test-Bytes ($d + '\x.txt') $otherBytes))
    # F6
    $t = New-CaseRoot 'F6'; $f = New-Asi (New-Dir ($t.Root + '\4242-1')) $otherBytes
    $x = Invoke-Case $t.Root
    Test-Result 'F6 wrong hash' $x '' '4242-1|wrong_hash' -RootRemoved 0 -Extra (Test-Bytes $f $otherBytes)
    # F7
    $t = New-CaseRoot 'F7'; $d = New-Dir ($t.Root + '\4242-1'); $f = New-Asi $d; $null = New-Dir ($d + '\sub')
    $x = Invoke-Case $t.Root
    Test-Result 'F7 subdir' $x '' '4242-1|subdir' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($d + '\sub'))
    # F8
    $t = New-CaseRoot 'F8'; $tgt = New-Dir ($t.Case + '\tgt'); $f = New-Asi $tgt; New-Junction ($t.Root + '\4242-1') $tgt
    $x = Invoke-Case $t.Root
    Test-Result 'F8 folder is a junction' $x '' '(other)|not_plain' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($t.Root + '\4242-1'))
    # F9
    $t = New-CaseRoot 'F9'; $d = New-Dir ($t.Root + '\4242-1'); $f = New-Asi $d; $tgt = New-Dir ($t.Case + '\tgt'); [IO.File]::WriteAllBytes($tgt + '\t.txt', $otherBytes); New-Junction ($d + '\j') $tgt
    $x = Invoke-Case $t.Root
    Test-Result 'F9 entry junction' $x '' '4242-1|not_plain' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and (Test-Bytes ($tgt + '\t.txt') $otherBytes) -and [IO.Directory]::Exists($d + '\j'))
    # F10
    $c = New-Dir ($base + '\F10'); $rt = New-Dir ($c + '\rt'); $f = New-Asi (New-Dir ($rt + '\4242-1')); New-Junction ($c + '\ViceHook') $rt
    $x = Invoke-Case ($c + '\ViceHook')
    Test-Result 'F10 root is a junction' $x '' '(other)|not_plain' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($c + '\ViceHook'))
    # F11
    $t = New-CaseRoot 'F11'; $null = New-Asi (New-Dir ($t.Root + '\4242-1')); $f = New-Asi (New-Dir ($t.Root + '\4243-1'))
    $x = Invoke-Case $t.Root
    Test-Result 'F11 empty-after keeps root' $x "4242-1|$PF" '4243-1|pid_mismatch' -RootRemoved 0 -Extra ((-not [IO.Directory]::Exists($t.Root + '\4242-1')) -and (Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($t.Root))
    # F12
    $t = New-CaseRoot 'F12'; $f = New-Asi (New-Dir ($t.Root + '\4242-1'))
    $x = Invoke-Case $t.Root -GameGone $false
    Test-Result 'F12 game running' $x '' '4242-1|game_running' -RootRemoved 0 -Extra (Test-Bytes $f $asiBytes)
    # F13
    $t = New-CaseRoot 'F13'; $null = New-Dir ($t.Root + '\4242-3')
    $x = Invoke-Case $t.Root
    Test-Result 'F13 empty pid folder' $x '4242-3|<null>' '' -RootRemoved 1 -Failures 0 -Extra ((-not [IO.Directory]::Exists($t.Root)) -and ($null -eq $x.R.removed[0]['sha256']))
    # F14
    $t = New-CaseRoot 'F14'; [IO.File]::WriteAllBytes($t.Root + '\note.txt', $otherBytes)
    $x = Invoke-Case $t.Root
    Test-Result 'F14 stray file in root' $x '' '(other)|not_folder' -RootRemoved 0 -Extra ((Test-Bytes ($t.Root + '\note.txt') $otherBytes) -and [IO.Directory]::Exists($t.Root))
    # F15a: the asi held open with FileShare.Read only (no delete sharing).
    $t = New-CaseRoot 'F15a'; $d = New-Dir ($t.Root + '\4242-1'); $f = New-Asi $d
    $h = [IO.File]::Open($f, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    $script:handles.Add($h)
    try { $x = Invoke-Case $t.Root } finally { $h.Dispose(); $null = $script:handles.Remove($h) }
    Test-Result 'F15a locked asi' $x '' '4242-1|remove_failed' -RootRemoved 0 -MinFailures 1 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($d) -and [IO.Directory]::Exists($t.Root))
    # F15b
    $t = New-CaseRoot 'F15b'; $d = New-Dir ($t.Root + '\4242-1'); [IO.File]::WriteAllBytes($d + '\keep.txt', $otherBytes)
    $tgt = New-Dir ($t.Case + '\tgt'); [IO.File]::WriteAllBytes($tgt + '\t.txt', $otherBytes); New-Junction ($d + '\j') $tgt
    $all = @(& { Remove-VhPlainEntry -Path $d -IsDir $true } *>&1)
    Test-Case 'F15b plain-delete refuses a non-empty folder' (($all.Count -eq 1) -and ($all[0] -is [bool]) -and (-not $all[0]) -and (Test-Bytes ($d + '\keep.txt') $otherBytes) -and [IO.Directory]::Exists($d + '\j') -and (Test-Bytes ($tgt + '\t.txt') $otherBytes))
    # F15c
    $t = New-CaseRoot 'F15c'; $tgt = New-Dir ($t.Case + '\tgt'); New-Junction ($t.Root + '\4242-1') $tgt
    $all = @(& { Remove-VhPlainEntry -Path ($t.Root + '\4242-1') -IsDir $true } *>&1)
    Test-Case 'F15c plain-delete refuses a junction folder' (($all.Count -eq 1) -and ($all[0] -is [bool]) -and (-not $all[0]) -and [IO.Directory]::Exists($t.Root + '\4242-1') -and [IO.Directory]::Exists($tgt))
    # F15d
    $t = New-CaseRoot 'F15d'; $tgt = New-Dir ($t.Case + '\tgt'); $f = New-Asi $tgt; New-Junction ($t.Root + '\4242-1') $tgt
    $all = @(& { Remove-VhPlainEntry -Path ($t.Root + '\4242-1\lbench-director.asi') -IsDir $false } *>&1)
    Test-Case 'F15d plain-delete refuses a file under a junction' (($all.Count -eq 1) -and ($all[0] -is [bool]) -and (-not $all[0]) -and (Test-Bytes $f $asiBytes))
    # F15e
    $t = New-CaseRoot 'F15e'; $d = New-Dir ($t.Root + '\4242-1'); $f = $t.Root + '\file.bin'; [IO.File]::WriteAllBytes($f, $otherBytes)
    $a1 = @(& { Remove-VhPlainEntry -Path $d -IsDir $false } *>&1)
    $a2 = @(& { Remove-VhPlainEntry -Path $f -IsDir $true } *>&1)
    Test-Case 'F15e plain-delete kind mismatch' (($a1.Count -eq 1) -and ($a1[0] -is [bool]) -and (-not $a1[0]) -and ($a2.Count -eq 1) -and ($a2[0] -is [bool]) -and (-not $a2[0]) -and [IO.Directory]::Exists($d) -and (Test-Bytes $f $otherBytes))
    # F15f
    $t = New-CaseRoot 'F15f'; $d = New-Dir ($t.Root + '\4242-1'); $f = $t.Root + '\file.bin'; [IO.File]::WriteAllBytes($f, $otherBytes)
    $a1 = @(& { Remove-VhPlainEntry -Path $d -IsDir $true } *>&1)
    $a2 = @(& { Remove-VhPlainEntry -Path $f -IsDir $false } *>&1)
    Test-Case 'F15f plain-delete happy path' (($a1.Count -eq 1) -and ($a1[0] -is [bool]) -and $a1[0] -and ($a2.Count -eq 1) -and ($a2[0] -is [bool]) -and $a2[0] -and (-not [IO.Directory]::Exists($d)) -and (-not [IO.File]::Exists($f)))
    # F16a: an unlistable pid folder (deny ListDirectory for the current user).
    $t = New-CaseRoot 'F16a'; $d = New-Dir ($t.Root + '\4242-1'); $f = New-Asi $d
    Add-Deny $d
    $probeDenied = $false
    try { $null = @(([IO.DirectoryInfo]::new($d)).EnumerateFileSystemInfos()) } catch { $probeDenied = $true }
    $x = Invoke-Case $t.Root
    Remove-Denies
    if (-not $probeDenied) { Test-Case 'F16a unlistable pid folder' $false 'BUILD-GAP: a deny ACE did not make the listing fail on this machine' }
    else { Test-Result 'F16a unlistable pid folder' $x '' '4242-1|unreadable' -RootRemoved 0 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($t.Root)) }
    # F16b: an unlistable root.
    $t = New-CaseRoot 'F16b'; $f = New-Asi (New-Dir ($t.Root + '\4242-1'))
    Add-Deny $t.Root
    $probeDenied = $false
    try { $null = @(([IO.DirectoryInfo]::new($t.Root)).EnumerateFileSystemInfos()) } catch { $probeDenied = $true }
    $x = Invoke-Case $t.Root
    Remove-Denies
    if (-not $probeDenied) { Test-Case 'F16b unlistable root' $false 'BUILD-GAP: a deny ACE did not make the listing fail on this machine' }
    else { Test-Result 'F16b unlistable root' $x '' '(other)|unreadable' -RootRemoved 0 -Failures 1 -Extra ((Test-Bytes $f $asiBytes) -and [IO.Directory]::Exists($t.Root)) }
    # F17: Read-VhMarkerPid, one row each.
    $md = New-Dir ($base + '\marker')
    $mi = 0
    function Test-Marker {
        param([string]$Row, $Content, [int64]$Want)
        $script:mi++
        $p = $md + '\m' + $script:mi + '.json'
        if ($Content -is [string]) { [IO.File]::WriteAllBytes($p, [Text.Encoding]::UTF8.GetBytes($Content)) }
        elseif ($Content -is [byte[]]) { [IO.File]::WriteAllBytes($p, $Content) }
        elseif ($Content -ceq 'DIR') { }
        $all = @(& { Read-VhMarkerPid -Path $p } *>&1)
        Test-Case ("F17 Read-VhMarkerPid $Row") (($all.Count -eq 1) -and ($all[0] -is [int64]) -and ($all[0] -eq $Want)) ("got [" + ($all -join ',') + "]")
    }
    Test-Marker 'M1 missing' $null 0
    $mdir = $md + '\m-dir.json'; $null = New-Dir $mdir
    $all = @(& { Read-VhMarkerPid -Path $mdir } *>&1)
    Test-Case 'F17 Read-VhMarkerPid M2 a folder at the path' (($all.Count -eq 1) -and ($all[0] -is [int64]) -and ($all[0] -eq 0)) ("got [" + ($all -join ',') + "]")
    $big = '{"game_pid": 4242, "pad": "' ; $big = $big + ('x' * (16385 - $big.Length - 2)) + '"}'
    if ([Text.Encoding]::UTF8.GetByteCount($big) -ne 16385) { throw 'fixture: M3 size' }
    Test-Marker 'M3 16385 bytes holding a valid key' $big 0
    Test-Marker 'M4 game_pid 0' '{"game_pid": 0}' 0
    Test-Marker 'M5 leading zero 04242' '{"game_pid": 04242}' 0
    Test-Marker 'M6 12345678901' '{"game_pid": 12345678901}' 0
    Test-Marker 'M7 4294967296' '{"game_pid": 4294967296}' 0
    Test-Marker 'M8 4294967295' '{"game_pid": 4294967295}' 4294967295
    Test-Marker 'M9 two game_pid keys' '{"game_pid": 4242, "game_pid": 4243}' 0
    Test-Marker 'M10 string value' '{"game_pid": "4242"}' 0
    $mk = [ordered]@{ name = '"game_pid": 1'; started = '2026-12-12T00:00:00'; dll_sha256 = $PF; scripts = @(); game_pid = [int64]4242 }
    Test-Marker 'M11 real marker shape, name holding the key text' ($mk | ConvertTo-Json -Depth 4) 4242
    # F18
    $t = New-CaseRoot 'F18'; [IO.File]::WriteAllBytes($t.Root + '\4242-1', $otherBytes)
    $x = Invoke-Case $t.Root
    Test-Result 'F18 file named like a pid folder' $x '' '(other)|not_folder' -RootRemoved 0 -Extra ((Test-Bytes ($t.Root + '\4242-1') $otherBytes) -and [IO.Directory]::Exists($t.Root))
} catch {
    $script:fail++
    Write-Host ('FAIL fixture error: ' + $_.Exception.GetType().FullName)
} finally {
    # Teardown (SECFIX5-11): close handles, remove deny ACEs, unlink every junction in the <guid> tree found
    # without following reparse points, then remove the <guid> tree after an ordinal prefix check.
    foreach ($h in @($script:handles)) { try { $h.Dispose() } catch { } }
    Remove-Denies
    $links = [System.Collections.Generic.List[string]]::new()
    $stack = [System.Collections.Generic.Stack[string]]::new()
    if ([IO.Directory]::Exists($base)) { $stack.Push($base) }
    $walkOk = $true
    while ($stack.Count -gt 0) {
        $dir = $stack.Pop()
        try {
            foreach ($e in @(([IO.DirectoryInfo]::new($dir)).EnumerateFileSystemInfos())) {
                $ea = [int64]$e.Attributes
                if (($ea -band 0x400) -ne 0) { $links.Add($e.FullName) } elseif (($ea -band 0x10) -ne 0) { $stack.Push($e.FullName) }
            }
        } catch { $walkOk = $false }
    }
    foreach ($l in $links) {
        if ($l.StartsWith($base + '\', [StringComparison]::Ordinal)) { try { [IO.Directory]::Delete($l) } catch { $walkOk = $false } } else { $walkOk = $false }
    }
    # No reparse point may remain before the recursive delete.
    $left = 0
    if ([IO.Directory]::Exists($base)) {
        foreach ($e in @(([IO.DirectoryInfo]::new($base)).EnumerateFileSystemInfos('*', [IO.SearchOption]::AllDirectories))) { if (([int64]$e.Attributes -band 0x400) -ne 0) { $left++ } }
    }
    if ($walkOk -and ($left -eq 0) -and $base.StartsWith($fixRoot + '\', [StringComparison]::Ordinal) -and ($base.Length -eq $fixRoot.Length + 33)) {
        try { [IO.Directory]::Delete($base, $true) } catch { $walkOk = $false }
    } else { $walkOk = $false }
    if ([IO.Directory]::Exists($base)) { $walkOk = $false }
    try { if (@(([IO.DirectoryInfo]::new($fixRoot)).EnumerateFileSystemInfos()).Count -eq 0) { [IO.Directory]::Delete($fixRoot, $false) } } catch { }
    if (-not $walkOk) { $script:fail++; Write-Host 'FAIL teardown: the scratch tree was not fully removed' }
}

Write-Host ("shadow fixture: {0} pass, {1} fail" -f $script:pass, $script:fail)
if ($script:fail -eq 0) { Write-Host 'SHADOW FIXTURE OK'; exit 0 }
Write-Host 'SHADOW FIXTURE FAILED'
exit 1
