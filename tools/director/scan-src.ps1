# SPDX-License-Identifier: GPL-3.0-or-later
<#
.SYNOPSIS
  lbench V1-4 Director build checks (SECV14-4, -12, -15; PV14-3). Read-only: writes no file;
  every result goes to stdout. Called by tools/director/build.cmd; runs on Windows PowerShell 5.1.

.DESCRIPTION
  -SelfTest [-Repo <dir>]
      Runs the fixtures of every check below on canned text (PV14-3 A1 fixtures: a .def with an
      extra name, with an ordinal, with a name absent from a fixture export list, with a name absent
      from a fixture imports.allow, each refused; the real files clean). Exit 0 only if all pass.

  -Pre -Repo <dir> -VhSrc <dir> -VhDll <file> -Dumpbin <exe> -Git <exe>
      Before any compile: (a) director/vicehook.def grammar and its name set == the eleven SECV14-4 (+ R20 S3a spawnVehicle)
      names; (b) every .def name declared with VH_API in sdk\inc\main.h of the ViceHook tree whose
      HEAD and HEAD^{tree} equal the DEPENDENCIES.md pins (read with git show at the pinned commit);
      (c) every .def name in the export table of the pinned ViceHook.dll (dumpbin /EXPORTS, after
      its SHA-256 equals the DEPENDENCIES.md value); (d) every .def name in director/imports.allow;
      the SECV14-4 prototype gate (director/vh_sdk.h VH_API lines == main.h lines after whitespace
      normalisation, names == the .def names); the source scan of director/*.c|h (banned API
      tokens, #include allowlist, ASCII only).

  -Post -Repo <dir> -DllA <file> -DllB <file> -Dumpbin <exe>
      After the double build: byte-identical DLLs; import table (by name, no ordinal) a subset of
      imports.allow; no banned name or DLL; ViceHook imports a subset of the .def names;
      DependentLoadFlags 0x800. Prints the SHA-256 and the import list.

  Exit codes: 0 ok; 1 a check failed; 2 usage.
#>
[CmdletBinding()]
param(
    [switch]$SelfTest,
    [switch]$Pre,
    [switch]$Post,
    [string]$Repo,
    [string]$VhSrc,
    [string]$VhDll,
    [string]$Dumpbin,
    [string]$Git,
    [string]$DllA,
    [string]$DllB
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$Script:VhNames = @('scriptRegister', 'scriptUnregister', 'scriptWait', 'nativeInit', 'nativePush64', 'nativeCall', 'nativeExists', 'getGameVersion', 'getHookVersion', 'logLine', 'spawnVehicle')
$Script:BannedFns = @('GetProcAddress', 'LoadLibraryA', 'LoadLibraryW', 'LoadLibraryExA', 'LoadLibraryExW', 'WinExec')
$Script:BannedFnPrefixes = @('LoadLibrary', 'CreateProcess', 'ShellExecute')
$Script:BannedDlls = @('ws2_32.dll', 'winhttp.dll', 'wininet.dll', 'bcrypt.dll', 'ucrtbase.dll', 'msvcrt.dll')
$Script:BannedDllPrefixes = @('vcruntime', 'api-ms-win-crt-', 'msvcp')
$Script:BannedSrcTokens = @('GetProcAddress', 'LoadLibrary', 'CreateProcess', 'WinExec', 'ShellExecute', 'CreateThread', 'CreateRemoteThread', 'VirtualProtect', 'VirtualAlloc', 'WriteProcessMemory', 'WSAStartup', 'socket(', 'InternetOpen', 'WinHttp', 'URLDownload', 'system(', '_wsystem', '_popen', 'bcrypt', 'BCrypt', 'RegOpenKey', 'RegSetValue', 'DeleteFile', 'MoveFile', 'CopyFile', 'RemoveDirectory', 'CreateDirectory', 'SetEnvironmentVariable', 'TerminateProcess', 'ExitProcess', 'FreeLibrary')
$Script:AllowedSysIncludes = @('<windows.h>', '<stdint.h>', '<stddef.h>', '<string.h>', '<wchar.h>')

function Get-Lines([string]$Text) {
    return , ($Text -replace "`r`n", "`n" -split "`n")
}

# (a) .def grammar: LIBRARY ViceHook.dll / EXPORTS / one bare name per line; nothing else.
function Get-DefDecision([string]$Text) {
    $lines = Get-Lines $Text
    if ($lines.Count -gt 0 -and $lines[$lines.Count - 1] -eq '') { $lines = $lines[0..($lines.Count - 2)] }
    if ($lines.Count -lt 3) { return 'DEF_GRAMMAR: too short' }
    if (-not [string]::Equals($lines[0], 'LIBRARY ViceHook.dll', [StringComparison]::Ordinal)) { return 'DEF_GRAMMAR: line 1' }
    if (-not [string]::Equals($lines[1], 'EXPORTS', [StringComparison]::Ordinal)) { return 'DEF_GRAMMAR: line 2' }
    $names = @()
    for ($i = 2; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -cnotmatch '^[A-Za-z_][A-Za-z0-9_]*$') { return "DEF_GRAMMAR: line $($i + 1)" }
        if ($names -ccontains $lines[$i]) { return "DEF_GRAMMAR: duplicate $($lines[$i])" }
        $names += $lines[$i]
    }
    $a = ($names | Sort-Object -CaseSensitive) -join ','
    $b = ($Script:VhNames | Sort-Object -CaseSensitive) -join ','
    if (-not [string]::Equals($a, $b, [StringComparison]::Ordinal)) { return 'DEF_SET: the name set is not the eleven SECV14-4 + SECST-1 names' }
    return 'OK'
}

function Get-DefNames([string]$Text) {
    $lines = Get-Lines $Text
    return , @($lines | Select-Object -Skip 2 | Where-Object { $_ -ne '' })
}

function ConvertTo-Norm([string]$Line) {
    return (($Line -replace '\s+', ' ').Trim())
}

# VH_API declarations: name -> normalised line.
function Get-VhApiDecls([string]$Text) {
    $map = @{}
    foreach ($l in (Get-Lines $Text)) {
        if ($l -cmatch '^\s*#') { continue }
        if ($l -cmatch '^\s*VH_API\s.*?\b([A-Za-z_][A-Za-z0-9_]*)\s*\(') {
            $map[$Matches[1]] = ConvertTo-Norm $l
        }
    }
    return $map
}

# (b) and the prototype gate.
function Get-ProtoDecision([string]$SdkText, [string]$MainH, [string[]]$DefNames) {
    $ours = Get-VhApiDecls $SdkText
    $theirs = Get-VhApiDecls $MainH
    foreach ($n in $DefNames) {
        if (-not $theirs.ContainsKey($n)) { return "DEF_NOT_IN_MAINH: $n" }
    }
    foreach ($n in $ours.Keys) {
        if (-not $theirs.ContainsKey($n)) { return "PROTO_UNKNOWN: $n" }
        if (-not [string]::Equals($ours[$n], $theirs[$n], [StringComparison]::Ordinal)) { return "PROTO_DIFF: $n" }
    }
    $a = (@($ours.Keys) | Sort-Object -CaseSensitive) -join ','
    $b = ($DefNames | Sort-Object -CaseSensitive) -join ','
    if (-not [string]::Equals($a, $b, [StringComparison]::Ordinal)) { return 'PROTO_SET: vh_sdk.h names differ from the .def names' }
    return 'OK'
}

# dumpbin /EXPORTS: the name column of the export table.
function Get-DumpbinExports([string]$Text) {
    $names = @()
    $in = $false
    foreach ($l in (Get-Lines $Text)) {
        if ($l -cmatch '^\s+ordinal\s+hint\s+RVA\s+name') { $in = $true; continue }
        if ($in -and $l -cmatch '^\s+Summary') { break }
        if ($in -and $l -cmatch '^\s+\d+\s+[0-9A-F]+\s+[0-9A-F]{8}\s+([A-Za-z_][A-Za-z0-9_]*)') { $names += $Matches[1] }
    }
    return , $names
}

# (c)
function Get-DefExportDecision([string[]]$DefNames, [string[]]$Exports) {
    foreach ($n in $DefNames) { if (-not ($Exports -ccontains $n)) { return "DEF_NOT_EXPORTED: $n" } }
    return 'OK'
}

function Get-AllowList([string]$Text) {
    $set = @()
    foreach ($l in (Get-Lines $Text)) {
        $t = $l.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        if ($t -cnotmatch '^([A-Za-z0-9_.\-]+)!([A-Za-z_][A-Za-z0-9_]*)$') { throw "imports.allow: bad line '$t'" }
        $set += ($Matches[1].ToLowerInvariant() + '!' + $Matches[2])
    }
    return , $set
}

# (d)
function Get-DefAllowDecision([string[]]$DefNames, [string[]]$Allow) {
    foreach ($n in $DefNames) { if (-not ($Allow -ccontains ('vicehook.dll!' + $n))) { return "DEF_NOT_ALLOWED: $n" } }
    return 'OK'
}

# dumpbin /IMPORTS: "dll!name" (dll lower-case); an ordinal import becomes "dll!#ORDINAL".
function Get-DumpbinImports([string]$Text) {
    $out = @()
    $dll = $null
    foreach ($l in (Get-Lines $Text)) {
        if ($l -cmatch '^\s+Summary') { break }
        if ($l -cmatch '^    ([A-Za-z0-9_.\-]+\.(dll|DLL|Dll))\s*$') { $dll = $Matches[1].ToLowerInvariant(); continue }
        if ($null -eq $dll) { continue }
        if ($l -cmatch '^\s+Ordinal\s+\d+') { $out += ($dll + '!#ORDINAL'); continue }
        if ($l -cmatch '^\s+[0-9A-F]+\s+([A-Za-z_][A-Za-z0-9_]*)\s*$') { $out += ($dll + '!' + $Matches[1]) }
    }
    return , $out
}

function Get-ImportDecision([string[]]$Imports, [string[]]$Allow, [string[]]$DefNames) {
    if ($Imports.Count -eq 0) { return 'IMPORTS_EMPTY' }
    foreach ($i in $Imports) {
        $parts = $i.Split('!')
        $d = $parts[0]; $f = $parts[1]
        if ($f -eq '#ORDINAL') { return "IMPORT_ORDINAL: $d" }
        if ($Script:BannedDlls -contains $d) { return "IMPORT_BANNED_DLL: $d" }
        foreach ($p in $Script:BannedDllPrefixes) { if ($d.StartsWith($p)) { return "IMPORT_BANNED_DLL: $d" } }
        if ($Script:BannedFns -ccontains $f) { return "IMPORT_BANNED: $f" }
        foreach ($p in $Script:BannedFnPrefixes) { if ($f.StartsWith($p, [StringComparison]::Ordinal)) { return "IMPORT_BANNED: $f" } }
        if ($d -eq 'vicehook.dll' -and -not ($DefNames -ccontains $f)) { return "IMPORT_NOT_IN_DEF: $f" }
        if (-not ($Allow -ccontains $i)) { return "IMPORT_NOT_ALLOWED: $i" }
    }
    return 'OK'
}

function Get-LoadConfigDecision([string]$Text) {
    foreach ($l in (Get-Lines $Text)) {
        if ($l -cmatch '^\s+([0-9A-F]+)\s+Dependent Load Flag') {
            if ([Convert]::ToUInt32($Matches[1], 16) -eq 0x800) { return 'OK' }
            return "DEPENDENT_LOAD_FLAG: 0x$($Matches[1])"
        }
    }
    return 'DEPENDENT_LOAD_FLAG: absent'
}

# Source scan of one file (director/*.c|h outside gen/ and tests/): ASCII only (no bidi or
# invisible characters), no banned API token (comments included), #include allowlist.
function Get-SrcDecision([string]$Name, [byte[]]$Bytes, [string[]]$LocalHeaders) {
    foreach ($b in $Bytes) {
        if (($b -lt 0x20 -and $b -ne 9 -and $b -ne 10 -and $b -ne 13) -or $b -gt 0x7E) { return "SRC_BYTE: $Name" }
    }
    $text = [System.Text.Encoding]::ASCII.GetString($Bytes)
    $n = 0
    foreach ($l in (Get-Lines $text)) {
        $n++
        foreach ($t in $Script:BannedSrcTokens) {
            if ($l.IndexOf($t, [StringComparison]::Ordinal) -ge 0) { return "SRC_BANNED: ${Name}:${n} $t" }
        }
        if ($l -cmatch '^\s*#\s*include\s*(\S+)') {
            $inc = $Matches[1]
            if ($inc.StartsWith('<')) {
                if (-not ($Script:AllowedSysIncludes -ccontains $inc)) { return "SRC_INCLUDE: ${Name}:${n} $inc" }
            } elseif ($inc -cmatch '^"([A-Za-z0-9_]+(/[A-Za-z0-9_]+)?\.h)"$') {
                if (-not ($LocalHeaders -ccontains $Matches[1])) { return "SRC_INCLUDE: ${Name}:${n} $inc" }
            } else {
                return "SRC_INCLUDE: ${Name}:${n} $inc"
            }
        }
    }
    return 'OK'
}

function Get-FileSha256([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $fs = [System.IO.File]::OpenRead($Path)
    try { $h = $sha.ComputeHash($fs) } finally { $fs.Dispose() }
    return (($h | ForEach-Object { $_.ToString('x2') }) -join '')
}

function Get-DepPins([string]$Text) {
    $p = @{}
    if ($Text -cmatch 'pinned by commit\s+`([0-9a-f]{40})`\s+and tree\s+`([0-9a-f]{40})`') { $p.Commit = $Matches[1]; $p.Tree = $Matches[2] }
    if ($Text -cmatch '`ViceHook\.dll`: SHA-256 `([0-9a-f]{64})`') { $p.Dll = $Matches[1] }
    return $p
}

function Invoke-Tool([string]$Exe, [string[]]$ToolArgs) {
    $o = & $Exe @ToolArgs 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "$([IO.Path]::GetFileName($Exe)) exit $LASTEXITCODE" }
    return $o
}

function Get-RepoText([string]$Rel) {
    return [System.IO.File]::ReadAllText((Join-Path $Repo $Rel))
}

function Get-LocalHeaders {
    $d = Join-Path $Repo 'director'
    $h = @(Get-ChildItem -LiteralPath $d -Filter '*.h' -File | ForEach-Object { $_.Name })
    $h += @(Get-ChildItem -LiteralPath (Join-Path $d 'gen') -Filter '*.h' -File | ForEach-Object { 'gen/' + $_.Name })
    return , $h
}

function Invoke-SrcScan {
    $d = Join-Path $Repo 'director'
    $local = Get-LocalHeaders
    $files = @(Get-ChildItem -LiteralPath $d -File | Where-Object { $_.Extension -eq '.c' -or $_.Extension -eq '.h' })
    if ($files.Count -lt 8) { return 'SRC_SET: too few sources' }
    foreach ($f in $files) {
        if (($f.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return "SRC_REPARSE: $($f.Name)" }
        $r = Get-SrcDecision $f.Name ([System.IO.File]::ReadAllBytes($f.FullName)) $local
        if ($r -ne 'OK') { return $r }
    }
    return 'OK'
}

function Write-Check([string]$Name, [string]$Result) {
    if ($Result -eq 'OK') { Write-Output "CHECK $Name ok"; return }
    Write-Output "REFUSED: $Name $Result"
    $script:checkFailed = $true
}

# ------------------------------------------------------------------ self-test fixtures
$script:pass = 0
$script:fail = 0
function T([string]$What, $Got, $Want) {
    if ([string]::Equals([string]$Got, [string]$Want, [StringComparison]::Ordinal) -or ($Want -eq '*REFUSED*' -and $Got -ne 'OK')) { $script:pass++ }
    else { $script:fail++; Write-Output "FAIL $What : got '$Got' want '$Want'" }
}

function Invoke-SelfTest {
    $def = "LIBRARY ViceHook.dll`r`nEXPORTS`r`n" + ($Script:VhNames -join "`r`n") + "`r`n"
    T 'real-shape def' (Get-DefDecision $def) 'OK'
    T 'def extra spawnPed' (Get-DefDecision ($def + "spawnPed`r`n")) '*REFUSED*'
    T 'def extra spawnObject' (Get-DefDecision ($def + "spawnObject`r`n")) '*REFUSED*'
    T 'def extra giveWeapon' (Get-DefDecision ($def + "giveWeapon`r`n")) '*REFUSED*'
    T 'def missing spawnVehicle' (Get-DefDecision ($def -replace "spawnVehicle`r`n", '')) '*REFUSED*'
    T 'def ordinal' (Get-DefDecision ($def -replace 'nativeCall', 'nativeCall @7')) '*REFUSED*'
    T 'def NONAME' (Get-DefDecision ($def -replace 'logLine', 'logLine NONAME')) '*REFUSED*'
    T 'def DATA' (Get-DefDecision ($def -replace 'logLine', 'logLine DATA')) '*REFUSED*'
    T 'def PRIVATE' (Get-DefDecision ($def -replace 'logLine', 'logLine PRIVATE')) '*REFUSED*'
    T 'def alias' (Get-DefDecision ($def -replace 'logLine', 'logLine=x')) '*REFUSED*'
    T 'def missing name' (Get-DefDecision ($def -replace "logLine`r`n", '')) '*REFUSED*'
    T 'def other library' (Get-DefDecision ($def -replace 'ViceHook.dll', 'Other.dll')) '*REFUSED*'
    T 'def duplicate' (Get-DefDecision ($def + "logLine`r`n")) '*REFUSED*'
    $names = Get-DefNames $def
    $exp = "    ordinal hint RVA      name`r`n`r`n" + (($Script:VhNames | ForEach-Object { "          1    0 00001000 $_" }) -join "`r`n") + "`r`n`r`n  Summary`r`n"
    T 'exports clean' (Get-DefExportDecision $names (Get-DumpbinExports $exp)) 'OK'
    T 'name absent from exports' (Get-DefExportDecision $names (Get-DumpbinExports ($exp -replace ' getHookVersion', ' getHookVersionX'))) '*REFUSED*'
    $allow = "# c`r`n" + (($Script:VhNames | ForEach-Object { "ViceHook.dll!$_" }) -join "`r`n") + "`r`nKERNEL32.dll!CreateMutexW`r`n"
    T 'allow clean' (Get-DefAllowDecision $names (Get-AllowList $allow)) 'OK'
    T 'name absent from allow' (Get-DefAllowDecision $names (Get-AllowList ($allow -replace 'ViceHook.dll!scriptWait', ''))) '*REFUSED*'
    $mainh = "#define VH_API extern `"C`" __declspec(dllimport)`r`nVH_API void scriptRegister(HMODULE module, void (*main)());`r`nVH_API  uint64_t*  nativeCall();`r`n"
    $sdk = "#define VH_API __declspec(dllimport)`r`nVH_API void scriptRegister(HMODULE module,   void (*main)());`r`nVH_API uint64_t* nativeCall();`r`n"
    T 'proto clean' (Get-ProtoDecision $sdk $mainh @('scriptRegister', 'nativeCall')) 'OK'
    T 'proto differs' (Get-ProtoDecision ($sdk -replace 'nativeCall\(\)', 'nativeCall(int)') $mainh @('scriptRegister', 'nativeCall')) '*REFUSED*'
    T 'proto unknown name' (Get-ProtoDecision ($sdk + "VH_API void spawnPed();`r`n") $mainh @('scriptRegister', 'nativeCall')) '*REFUSED*'
    T 'def name not in main.h' (Get-ProtoDecision $sdk $mainh @('scriptRegister', 'nativeCall', 'logLine')) '*REFUSED*'
    $imp = "    ViceHook.dll`r`n             1 Import Address Table`r`n                           9 scriptWait`r`n    KERNEL32.dll`r`n                         26A GetLastError`r`n`r`n  Summary`r`n"
    $al = Get-AllowList ("ViceHook.dll!scriptWait`r`nKERNEL32.dll!GetLastError`r`n")
    T 'imports clean' (Get-ImportDecision (Get-DumpbinImports $imp) $al $Script:VhNames) 'OK'
    T 'import GetProcAddress' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'GetLastError', 'GetProcAddress')) ($al + 'kernel32.dll!GetProcAddress') $Script:VhNames) '*REFUSED*'
    T 'import LoadLibraryExW' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'GetLastError', 'LoadLibraryExW')) ($al + 'kernel32.dll!LoadLibraryExW') $Script:VhNames) '*REFUSED*'
    T 'import CreateProcessW' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'GetLastError', 'CreateProcessW')) ($al + 'kernel32.dll!CreateProcessW') $Script:VhNames) '*REFUSED*'
    T 'import ws2_32' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'KERNEL32.dll', 'WS2_32.dll')) ($al + 'ws2_32.dll!GetLastError') $Script:VhNames) '*REFUSED*'
    T 'import vcruntime' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'KERNEL32.dll', 'VCRUNTIME140.dll')) ($al + 'vcruntime140.dll!GetLastError') $Script:VhNames) '*REFUSED*'
    T 'import not allowed' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'GetLastError', 'Sleep')) $al $Script:VhNames) '*REFUSED*'
    T 'vicehook import not in def' (Get-ImportDecision (Get-DumpbinImports ($imp -replace 'scriptWait', 'spawnPed')) ($al + 'vicehook.dll!spawnPed') $Script:VhNames) '*REFUSED*'
    T 'ordinal import' (Get-ImportDecision (Get-DumpbinImports ($imp -replace '9 scriptWait', 'Ordinal     7')) $al $Script:VhNames) '*REFUSED*'
    T 'loadconfig 0x800' (Get-LoadConfigDecision "            0800 Dependent Load Flag`r`n") 'OK'
    T 'loadconfig other' (Get-LoadConfigDecision "            0000 Dependent Load Flag`r`n") '*REFUSED*'
    T 'loadconfig absent' (Get-LoadConfigDecision "nothing`r`n") '*REFUSED*'
    $ok = [Text.Encoding]::ASCII.GetBytes("#include <windows.h>`r`n#include `"plan.h`"`r`nint x;`r`n")
    T 'src clean' (Get-SrcDecision 'a.c' $ok @('plan.h')) 'OK'
    T 'src GetProcAddress' (Get-SrcDecision 'a.c' ([Text.Encoding]::ASCII.GetBytes("p = GetProcAddress(m, n);`n")) @()) '*REFUSED*'
    T 'src include' (Get-SrcDecision 'a.c' ([Text.Encoding]::ASCII.GetBytes("#include <winsock2.h>`n")) @()) '*REFUSED*'
    T 'src include escape' (Get-SrcDecision 'a.c' ([Text.Encoding]::ASCII.GetBytes("#include `"../x.h`"`n")) @()) '*REFUSED*'
    T 'src bidi' (Get-SrcDecision 'a.c' ([byte[]](0x69, 0xE2, 0x80, 0xAE, 0x0A)) @()) '*REFUSED*'
    $pins = Get-DepPins 'pinned by commit `61ea9b70f4b6ed92b6d3639b09e44f038740b887` and tree `2883ce8ecd6434eb5eed93cf9e8ad7b074d06e8a` x `ViceHook.dll`: SHA-256 `8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c`'
    T 'pins parse' ("$($pins.Commit)/$($pins.Tree)/$($pins.Dll)") '61ea9b70f4b6ed92b6d3639b09e44f038740b887/2883ce8ecd6434eb5eed93cf9e8ad7b074d06e8a/8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c'
    if ($Repo) {
        $realDef = Get-RepoText 'director\vicehook.def'
        T 'real .def' (Get-DefDecision $realDef) 'OK'
        T 'real .def in imports.allow' (Get-DefAllowDecision (Get-DefNames $realDef) (Get-AllowList (Get-RepoText 'director\imports.allow'))) 'OK'
        T 'real sources' (Invoke-SrcScan) 'OK'
    }
    Write-Output "scan-src self-test: $($script:pass) pass, $($script:fail) fail"
}

# ------------------------------------------------------------------ modes
$script:checkFailed = $false

if ($SelfTest) {
    Invoke-SelfTest
    if ($script:fail -ne 0 -or $script:pass -eq 0) { exit 1 }
    exit 0
}

if ($Pre) {
    if (-not ($Repo -and $VhSrc -and $VhDll -and $Dumpbin -and $Git)) { Write-Output 'usage: -Pre -Repo -VhSrc -VhDll -Dumpbin -Git'; exit 2 }
    $pins = Get-DepPins (Get-RepoText 'DEPENDENCIES.md')
    if (-not ($pins.ContainsKey('Commit') -and $pins.ContainsKey('Tree') -and $pins.ContainsKey('Dll'))) { Write-Output 'REFUSED: DEPENDENCIES.md ViceHook pins not found'; exit 1 }
    $gitc = @('-c', 'core.autocrlf=false', '-c', 'core.fsmonitor=false', '-c', 'protocol.file.allow=never', '-C', $VhSrc)
    $env:GIT_CONFIG_NOSYSTEM = '1'; $env:GIT_CONFIG_GLOBAL = 'NUL'; $env:GIT_TERMINAL_PROMPT = '0'; $env:GIT_OPTIONAL_LOCKS = '0'
    $head = (Invoke-Tool $Git ($gitc + @('rev-parse', 'HEAD'))).Trim()
    $tree = (Invoke-Tool $Git ($gitc + @('rev-parse', 'HEAD^{tree}'))).Trim()
    if ($head -ne $pins.Commit -or $tree -ne $pins.Tree) { Write-Output "REFUSED: ViceHook tree $head/$tree is not the pin"; exit 1 }
    Write-Output "CHECK vicehook source HEAD $head tree $tree"
    $mainh = Invoke-Tool $Git ($gitc + @('show', "$($pins.Commit):sdk/inc/main.h"))
    $dllHash = Get-FileSha256 $VhDll
    if ($dllHash -ne $pins.Dll) { Write-Output "REFUSED: ViceHook.dll SHA-256 $dllHash is not the pin"; exit 1 }
    Write-Output "CHECK pinned ViceHook.dll sha256 $dllHash"
    $exports = Get-DumpbinExports (Invoke-Tool $Dumpbin @('/NOLOGO', '/EXPORTS', $VhDll))
    $defText = Get-RepoText 'director\vicehook.def'
    $defNames = Get-DefNames $defText
    $allow = Get-AllowList (Get-RepoText 'director\imports.allow')
    Write-Check '(a) vicehook.def grammar and name set' (Get-DefDecision $defText)
    Write-Check '(b)+prototype gate vh_sdk.h vs main.h at the pin' (Get-ProtoDecision (Get-RepoText 'director\vh_sdk.h') $mainh $defNames)
    Write-Check '(c) .def names exported by the pinned ViceHook.dll' (Get-DefExportDecision $defNames $exports)
    Write-Check '(d) .def names in imports.allow' (Get-DefAllowDecision $defNames $allow)
    Write-Check 'source scan director/*.c|h' (Invoke-SrcScan)
    if ($script:checkFailed) { exit 1 }
    exit 0
}

if ($Post) {
    if (-not ($Repo -and $DllA -and $DllB -and $Dumpbin)) { Write-Output 'usage: -Post -Repo -DllA -DllB -Dumpbin'; exit 2 }
    $a = [System.IO.File]::ReadAllBytes($DllA)
    $b = [System.IO.File]::ReadAllBytes($DllB)
    $same = ($a.Length -eq $b.Length)
    if ($same) { for ($i = 0; $i -lt $a.Length; $i++) { if ($a[$i] -ne $b[$i]) { $same = $false; break } } }
    Write-Check 'A1 double build byte-identical' ($(if ($same) { 'OK' } else { 'DIFFERENT' }))
    $imports = Get-DumpbinImports (Invoke-Tool $Dumpbin @('/NOLOGO', '/IMPORTS', $DllA))
    $defNames = Get-DefNames (Get-RepoText 'director\vicehook.def')
    $allow = Get-AllowList (Get-RepoText 'director\imports.allow')
    Write-Check 'A1 imports subset of imports.allow, no banned name' (Get-ImportDecision $imports $allow $defNames)
    Write-Check 'A1 DependentLoadFlags 0x800' (Get-LoadConfigDecision (Invoke-Tool $Dumpbin @('/NOLOGO', '/LOADCONFIG', $DllA)))
    foreach ($i in $imports) { Write-Output "IMPORT $i" }
    Write-Output "SHA256 $(Get-FileSha256 $DllA) $($a.Length)"
    if ($script:checkFailed) { exit 1 }
    exit 0
}

Write-Output 'usage: scan-src.ps1 -SelfTest [-Repo <dir>] | -Pre ... | -Post ...'
exit 2
