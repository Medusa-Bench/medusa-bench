#Requires -Version 7.0
# SPDX-License-Identifier: GPL-3.0-or-later
<#
.SYNOPSIS
  lbench S6-0 mechanical scans (PLAN-S6 R1-5, R1-18). Read-only: this script writes no file.
  Every result goes to stdout; the caller redirects it into an owned path.

.DESCRIPTION
  Source mode (R1-5, run on the fetched trees before any build):
    pwsh -NoProfile -NonInteractive -File scan-src.ps1 -ViceHookRoot <dir> -MinHookRoot <dir>
  - Inventory of every file in both trees (the .git folder is skipped), counts by extension,
    every .asm/.rc/.def/binary file listed.
  - Compiled set = the ViceHook.dll and selftest.exe sources named in CMakeLists.txt at the pin
    plus the MinHook files linked into them, closed over their #include lines (both branches of
    every #if are followed, so the set is a superset). Reviewed set = compiled set + the build and
    licence files named in PLAN-S6 section 3.1.
  - Refusals (exit 1) in the compiled or reviewed set: bidi or invisible control characters
    (U+202A-202E, U+2066-2069, U+200B-200F, U+061C, U+FEFF outside offset 0, plus U+00AD, U+115F,
    U+1160, U+180E, U+2028, U+2029, U+2060-2064, U+3164, U+FFA0, U+FFF9-FFFB, U+E0000-E007F);
    NUL bytes; other C0 control bytes; lone CR; invalid UTF-8; an #include that is absolute,
    escapes the tree, or (quoted form) does not resolve inside the trees; a missing compiled file;
    a reparse point anywhere in a tree.
  - Listings: every non-ASCII code point (file:line:col, code point, UTF-8 byte count, lexical
    class code/comment/string) and every line over 300 characters, for the compiled and reviewed
    set; per-file counts elsewhere.
  - Checklist hits (file:line:col, matched token, lexical class) in every text file of both trees,
    tagged C (compiled), R (reviewed, not compiled) or O (other). Categories marked STOP are stop
    candidates: when one hits in the compiled set the exit code is 3 and the section 3.1 reviewer
    must dispose of each hit. No source line text is printed (no-spoiler rule); only tokens.
  - native_table.inc row shape check.

  Needle mode (R1-18, run on a built DLL):
    pwsh -NoProfile -NonInteractive -File scan-src.ps1 -NeedleScan <file>
  Needles N1-N7 are read at run time and never printed: N1 %USERNAME%, N2 %COMPUTERNAME%,
  N3 %USERPROFILE%, N4 its 8.3 short form (skipped if equal to N3), N5 the current user's SID,
  N6 the literal \Users\, N7 the literal lbench-build. Case-insensitive, each in UTF-8 and
  UTF-16LE. Output: label, encoding, hit count only. N1 and N3-N7 match as raw substrings; N2
  (2 characters on this PC) matches as a token (R1-20): a hit counts only if the byte (UTF-8) or
  code unit (UTF-16LE) on each side is not [A-Za-z0-9]; its raw count is printed beside it.
  R1-21 tightens N2 further: a token hit counts only if it lies inside a maximal run of >= 4
  printable units, i.e. >= 4 printable ASCII bytes (UTF-8) or >= 4 printable UTF-16LE code units
  (low byte printable, high byte 0). Printable = 0x20-0x7E plus TAB, LF and CR (counting these
  can only lengthen a run, so it can only add counted hits). Token hits in shorter runs are not
  counted as hits; they are printed as a count with the PE section names they fall in (headers,
  a section name, or overlay; "file" if the input is not a PE). The output never carries an
  offset, a byte or a needle value.

  Include-closure mode (R1-5, run on the cl /showIncludes stderr logs that build.cmd writes):
    pwsh -NoProfile -NonInteractive -File scan-src.ps1 -IncludeLog <log>[,<log>...] -ViceHookRoot <dir> -MinHookRoot <dir>
  Every "Note: including file:" entry must be a file of the compiled set (the same seeds and
  #include closure as source mode) or sit under the pinned MSVC 14.29.30133 include folder or the
  SDK 10.0.19041.0 include folder. Prints the de-duplicated transitive list (tree files as
  vicehook/... or minhook/..., toolchain files relative to their root); an entry outside is printed
  by leaf name only.

  Exit codes. Source mode: 0 clean; 1 refusal; 3 stop candidates in the compiled set (no refusal);
  2 usage or read error. Needle mode: 0 no hit; 1 hit(s); 2 error. Include-closure mode: 0 every
  entry allowed; 1 an entry outside; 2 error (including a log with no include entry at all).
#>
[CmdletBinding(DefaultParameterSetName = 'Source')]
param(
    [Parameter(ParameterSetName = 'Source', Mandatory)]
    [Parameter(ParameterSetName = 'Include', Mandatory)][string]$ViceHookRoot,
    [Parameter(ParameterSetName = 'Source', Mandatory)]
    [Parameter(ParameterSetName = 'Include', Mandatory)][string]$MinHookRoot,
    [Parameter(ParameterSetName = 'Needle', Mandatory)][string]$NeedleScan,
    [Parameter(ParameterSetName = 'Include', Mandatory)][string[]]$IncludeLog
)
Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------- shared helpers

function Get-PlainDir([string]$p, [string]$label) {
    $full = [IO.Path]::GetFullPath($p)
    $di = [IO.DirectoryInfo]::new($full)
    if (-not $di.Exists) { throw "$label does not exist" }
    if ($di.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$label is a reparse point" }
    return $di.FullName.TrimEnd('\')
}

function Get-Sha256([byte[]]$b) {
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($b))
}

function ConvertTo-SafeToken([string]$s) {
    $sb = [Text.StringBuilder]::new()
    foreach ($ch in $s.ToCharArray()) {
        $c = [int]$ch
        if ($c -ge 0x20 -and $c -le 0x7E) { [void]$sb.Append($ch) } else { [void]$sb.Append('?') }
        if ($sb.Length -ge 80) { [void]$sb.Append('...'); break }
    }
    return $sb.ToString()
}

# ---------------------------------------------------------------- needle mode

function Test-AlnumByte([int]$b) {
    return ($b -ge 0x30 -and $b -le 0x39) -or ($b -ge 0x41 -and $b -le 0x5A) -or ($b -ge 0x61 -and $b -le 0x7A)
}

# R1-20 token rule (N2 only): a hit counts only if the neighbouring byte (UTF-8, $w = 1) or code unit
# (UTF-16LE, $w = 2) on each side is not [A-Za-z0-9]. The start or end of the file counts as a boundary.
function Test-TokenBounded([byte[]]$b, [int]$at, [int]$len, [int]$w) {
    $end = $at + $len
    if ($w -eq 1) {
        if ($at -ge 1 -and (Test-AlnumByte $b[$at - 1])) { return $false }
        if ($end -lt $b.Length -and (Test-AlnumByte $b[$end])) { return $false }
        return $true
    }
    if ($at -ge 2 -and $b[$at - 1] -eq 0 -and (Test-AlnumByte $b[$at - 2])) { return $false }
    if ($end + 1 -lt $b.Length -and $b[$end + 1] -eq 0 -and (Test-AlnumByte $b[$end])) { return $false }
    return $true
}

# R1-21 run rule (N2 only). Printable unit: 0x20-0x7E, TAB, LF, CR. For UTF-16LE ($w = 2) a unit is
# printable only if its high byte is 0. Returns the length in units of the maximal printable run that
# contains the hit [$at, $at + $len). The hit's own units always count as printable (fail closed if
# a needle value ever holds non-ASCII characters), so the run is never shorter than the hit.
function Test-PrintableByte([int]$c) {
    return ($c -ge 0x20 -and $c -le 0x7E) -or $c -eq 0x09 -or $c -eq 0x0A -or $c -eq 0x0D
}

function Test-PrintableUnit([byte[]]$b, [int]$i, [int]$w) {
    if ($i -lt 0 -or $i + $w - 1 -ge $b.Length) { return $false }
    if ($w -eq 2 -and $b[$i + 1] -ne 0) { return $false }
    return (Test-PrintableByte $b[$i])
}

function Get-PrintableRun([byte[]]$b, [int]$at, [int]$len, [int]$w) {
    $units = [int][Math]::Ceiling($len / $w)
    $i = $at - $w
    while (Test-PrintableUnit $b $i $w) { $units++; $i -= $w }
    $i = $at + $len
    while (Test-PrintableUnit $b $i $w) { $units++; $i += $w }
    return $units
}

# PE section table for naming where a hit lies (names only, no offsets are printed). Returns $null if
# the input is not a well-formed PE; then every location is "file".
function Get-PeSections([byte[]]$b) {
    try {
        if ($b.Length -lt 0x40 -or $b[0] -ne 0x4D -or $b[1] -ne 0x5A) { return $null }
        $pe = [BitConverter]::ToInt32($b, 0x3C)
        if ($pe -lt 0 -or $pe + 24 -gt $b.Length) { return $null }
        if ($b[$pe] -ne 0x50 -or $b[$pe + 1] -ne 0x45 -or $b[$pe + 2] -ne 0 -or $b[$pe + 3] -ne 0) { return $null }
        $n = [BitConverter]::ToUInt16($b, $pe + 6)
        $opt = [BitConverter]::ToUInt16($b, $pe + 20)
        $tab = $pe + 24 + $opt
        if ($tab + 40 * $n -gt $b.Length) { return $null }
        $list = [Collections.Generic.List[object]]::new()
        for ($k = 0; $k -lt $n; $k++) {
            $s = $tab + 40 * $k
            $name = ConvertTo-SafeToken ([Text.Encoding]::ASCII.GetString($b, $s, 8).TrimEnd([char]0))
            $size = [BitConverter]::ToUInt32($b, $s + 16)
            $ptr = [BitConverter]::ToUInt32($b, $s + 20)
            if ($size -gt 0) { $list.Add([pscustomobject]@{ Name = $name; Start = [int64]$ptr; End = [int64]$ptr + $size }) }
        }
        return , $list
    } catch { return $null }
}

function Get-SectionName($sections, [int64]$at) {
    if ($null -eq $sections) { return 'file' }
    $first = [int64]::MaxValue; $last = 0
    foreach ($s in $sections) {
        if ($at -ge $s.Start -and $at -lt $s.End) { return $s.Name }
        if ($s.Start -lt $first) { $first = $s.Start }
        if ($s.End -gt $last) { $last = $s.End }
    }
    if ($at -lt $first) { return 'headers' }
    if ($at -ge $last) { return 'overlay' }
    return 'gap'
}

function Format-SectionCounts([hashtable]$h) {
    if ($h.Count -eq 0) { return '-' }
    return (($h.Keys | Sort-Object) | ForEach-Object { "${_}:$($h[$_])" }) -join ','
}

function Invoke-NeedleScan([string]$path) {
    $fi = [IO.FileInfo]::new([IO.Path]::GetFullPath($path))
    if (-not $fi.Exists) { throw 'needle scan input does not exist' }
    if ($fi.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'needle scan input is a reparse point' }
    $bytes = [IO.File]::ReadAllBytes($fi.FullName)
    $latin1 = [Text.Encoding]::Latin1
    # Byte-preserving fold: Latin-1 maps each byte to one char, so lowering both sides the same way
    # gives ASCII case-insensitivity (extra folds in 0xC0-0xDE can only add hits, never hide one).
    $hay = $latin1.GetString($bytes).ToLowerInvariant()

    $userProfile = [Environment]::GetEnvironmentVariable('USERPROFILE')
    $short = $null
    if ($userProfile) {
        $fso = New-Object -ComObject Scripting.FileSystemObject
        try { $short = $fso.GetFolder($userProfile).ShortPath } finally { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($fso) }
    }
    $needles = [ordered]@{
        N1 = [Environment]::GetEnvironmentVariable('USERNAME')
        N2 = [Environment]::GetEnvironmentVariable('COMPUTERNAME')
        N3 = $userProfile
        N4 = $short
        N5 = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        N6 = '\Users\'
        N7 = 'lbench-build'
    }
    $sections = Get-PeSections $bytes
    'NEEDLE-SCAN v2'
    'INPUT name=' + (ConvertTo-SafeToken $fi.Name) + ' bytes=' + $bytes.Length + ' sha256=' + (Get-Sha256 $bytes) + ' pe=' + ($(if ($null -eq $sections) { 'no' } else { 'yes' }))
    $total = 0
    foreach ($label in $needles.Keys) {
        $v = $needles[$label]
        if ([string]::IsNullOrEmpty($v)) { throw "needle $label has no value" }
        if ($label -eq 'N4' -and [string]::Equals($v, $needles['N3'], [StringComparison]::OrdinalIgnoreCase)) {
            "$label same-as-N3 skipped"
            continue
        }
        foreach ($enc in @(@{ n = 'utf8'; e = [Text.Encoding]::UTF8; w = 1 }, @{ n = 'utf16le'; e = [Text.Encoding]::Unicode; w = 2 })) {
            $needle = $latin1.GetString($enc.e.GetBytes($v)).ToLowerInvariant()
            $count = 0; $raw = 0; $tok = 0; $short = 0
            $hitSec = @{}; $shortSec = @{}
            $at = $hay.IndexOf($needle, 0, [StringComparison]::Ordinal)
            while ($at -ge 0) {
                $raw++
                if ($label -ne 'N2') {
                    $count++
                } elseif (Test-TokenBounded $bytes $at $needle.Length $enc.w) {
                    $tok++
                    $sec = Get-SectionName $sections $at
                    if ((Get-PrintableRun $bytes $at $needle.Length $enc.w) -ge 4) {
                        $count++; $hitSec[$sec] = 1 + [int]$hitSec[$sec]
                    } else {
                        $short++; $shortSec[$sec] = 1 + [int]$shortSec[$sec]
                    }
                }
                $at = $hay.IndexOf($needle, $at + 1, [StringComparison]::Ordinal)
            }
            if ($label -eq 'N2') {
                "$label $($enc.n) $count run>=4 sections=$(Format-SectionCounts $hitSec) | token=$tok raw=$raw short-run=$short short-run-sections=$(Format-SectionCounts $shortSec)"
            } else { "$label $($enc.n) $count" }
            $total += $count
        }
    }
    "RESULT hits=$total"
    if ($total -gt 0) { return 1 }
    return 0
}

# ---------------------------------------------------------------- source mode: tables

$TextExt = @('.c', '.cpp', '.cc', '.cxx', '.h', '.hpp', '.hxx', '.inc', '.txt', '.md', '.cmake', '.json', '.py',
    '.ps1', '.psm1', '.yml', '.yaml', '.html', '.htm', '.css', '.js', '.sh', '.bat', '.cmd', '.def', '.rc',
    '.asm', '.s', '.sln', '.vcxproj', '.vcproj', '.filters', '.editorconfig', '.gitignore', '.gitattributes',
    '.xml', '.ini', '.cfg', '.toml', '')
$CExt = @('.c', '.cpp', '.cc', '.cxx', '.h', '.hpp', '.hxx', '.inc')
$SpecialExt = @('.asm', '.s', '.rc', '.def', '.res', '.obj', '.lib', '.dll', '.exe', '.bin', '.a', '.o', '.pdb', '.manifest')

# Compiled seeds (CMakeLists.txt at 61ea9b7: targets ViceHook and selftest; minhook STATIC sources).
$ViceSeeds = @('src/core.cpp', 'src/overlay.cpp', 'src/console.cpp', 'src/trace.cpp', 'src/input.cpp',
    'src/spawn.cpp', 'src/flow.cpp', 'tests/selftest.cpp')
$MinSeeds = @('src/buffer.c', 'src/hook.c', 'src/trampoline.c', 'src/hde/hde64.c')
$ViceReviewed = @('CMakeLists.txt', 'LICENSE', 'NOTICE.md')
$MinReviewed = @('LICENSE.txt')

# Invisible / bidi controls (refused in C and R, listed elsewhere).
$InvisibleRe = [regex]::new('[\u202A-\u202E\u2066-\u2069\u200B-\u200F\u061C\uFEFF\u00AD\u115F\u1160\u180E\u2028\u2029\u2060-\u2064\u3164\uFFA0\uFFF9-\uFFFB]|\uDB40[\uDC00-\uDC7F]')
$CtrlRe = [regex]::new('[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]')
$LoneCrRe = [regex]::new('\r(?!\n)')
$NonAsciiRe = [regex]::new('[^\x00-\x7F]')
$IncludeRe = [regex]::new('(?m)^[ \t]*#[ \t]*include[ \t]*([<"])([^>"\r\n]+)[>"]')
$LexRe = [regex]::new(
    '(?<lc>//(?:[^\\\n]|\\\r?\n|\\.)*)' +
    '|(?<bc>/\*[\s\S]*?(?:\*/|\z))' +
    '|(?<raw>(?:u8|u|U|L)?R"(?<d>[^()\\\s"]{0,16})\([\s\S]*?\)\k<d>")' +
    '|(?<str>(?:u8|u|U|L)?"(?:[^"\\\n]|\\[\s\S])*"?)' +
    '|(?<chr>(?<![0-9A-Za-z_])(?:u8|u|U|L)?''(?:[^''\\\n]|\\[\s\S])*''?)')

# Checklist: category, severity (STOP = stop candidate in the compiled set; REVIEW = must be answered
# with file:line in the section 3.1 review), regex. Case-sensitive unless (?i).
$Checks = @(
    , @('NET', 'STOP', '\b(?:WinHttp\w*|Internet(?:Open|Connect|ReadFile|WriteFile|Crack)\w*|Http(?:OpenRequest|SendRequest|QueryInfo)\w*|URLDownload\w*|URLOpen\w*|WSA\w+|getaddrinfo|GetAddrInfo\w*|gethostbyname|inet_addr|inet_pton|InetPton\w*|DnsQuery\w*|IXMLHTTPRequest\w*|IWinHttpRequest|IBackgroundCopy\w*)\b')
    , @('NET', 'STOP', '\b(?:socket|connect|send|sendto|recv|recvfrom|bind|listen|accept|closesocket)\s*\(')
    , @('NET', 'STOP', '(?i)\b(?:winhttp|wininet|ws2_32|wsock32|urlmon|mswsock|dnsapi|iphlpapi|winsock2?)\b')
    , @('NET_URL', 'URL', '(?i)\b(?:https?|ftp|wss?)://[A-Za-z0-9.\-]*')
    , @('PROC', 'STOP', '\b(?:CreateProcess\w*|ShellExecute\w*|WinExec|_w?popen|popen|_w?spawn[lv]p?e?|_w?exec[lv]p?e?|CreateProcessWithToken\w*|CreateProcessWithLogon\w*)\b')
    , @('PROC', 'STOP', '\bsystem\s*\(')
    , @('PROC', 'STOP', '(?i)\b(?:cmd\.exe|powershell|pwsh|rundll32|regsvr32|mshta|wscript|cscript|schtasks|bitsadmin|certutil)\b')
    , @('XPROC', 'STOP', '\b(?:OpenProcess|NtOpenProcess|WriteProcessMemory|ReadProcessMemory|CreateRemoteThread\w*|NtCreateThreadEx|RtlCreateUserThread|Virtual(?:Alloc|Protect|Free|Query)Ex|QueueUserAPC\w*|NtQueueApcThread\w*|DebugActiveProcess\w*|DuplicateHandle|SetWindowsHookEx\w*|NtMapViewOfSection|ZwMapViewOfSection)\b')
    , @('PROC_ENUM', 'REVIEW', '\b(?:CreateToolhelp32Snapshot|Process32(?:First|Next)\w*|Module32(?:First|Next)\w*|Thread32(?:First|Next)|EnumProcesses|EnumProcessModules\w*|NtQuerySystemInformation)\b')
    , @('THREAD_CTRL', 'REVIEW', '\b(?:OpenThread|SuspendThread|ResumeThread|GetThreadContext|SetThreadContext|TerminateThread|TerminateProcess|ExitProcess|CreateThread|_beginthreadex?)\b')
    , @('REG', 'REVIEW', '\b(?:Reg(?:Set|Create|Delete|Save|Restore|Replace|Load|Unload|Open|Connect|Query|Get|Enum|Copy|Rename)\w*|SHSetValue\w*|SHDeleteKey\w*|SHDeleteValue\w*|SHRegSet\w*)\b')
    , @('SVC', 'STOP', '\b(?:OpenSCManager\w*|CreateService\w*|StartService\w*|ControlService\w*|DeleteService|ChangeServiceConfig\w*|DeviceIoControl|NtLoadDriver|ZwLoadDriver|NtSetSystemInformation)\b')
    , @('PRIV', 'REVIEW', '\b(?:AdjustTokenPrivileges|LookupPrivilegeValue\w*|OpenProcessToken|OpenThreadToken|ImpersonateLoggedOnUser|ImpersonateSelf|SetTokenInformation|DuplicateTokenEx?|CreateProcessAsUser\w*|LogonUser\w*|SetSecurityInfo|SetNamedSecurityInfo\w*|SetFileSecurity\w*|SetKernelObjectSecurity)\b')
    , @('FILEW', 'REVIEW', '\b(?:_?w?fopen(?:_s)?|_w?fsopen|_w?sopen(?:_s)?|_w?open|_w?creat|freopen\w*|_wfreopen\w*|CreateFile\w*|ofstream|fstream|basic_ofstream|basic_fstream|WriteFile\w*|CopyFile\w*|MoveFile\w*|ReplaceFile\w*|DeleteFile\w*|CreateDirectory\w*|RemoveDirectory\w*|SHFileOperation\w*|SHCreateDirectory\w*|CreateHardLink\w*|CreateSymbolicLink\w*|SetFileAttributes\w*|InitializeFromFilename|SHCreateStreamOnFile\w*|SetEndOfFile|_w?rename|_w?remove|_w?unlink|std::filesystem::\w+)\s*[(<]')
    , @('FILEW', 'REVIEW', '(?<![\w:.>])(?:rename|remove|unlink)\s*\(')
    , @('LOADLIB', 'REVIEW', '\b(?:LoadLibrary\w*|LoadPackagedLibrary|LdrLoadDll|GetProcAddress|AddDllDirectory|RemoveDllDirectory|SetDllDirectory\w*|SetDefaultDllDirectories|LoadModule|GetModuleHandle\w*|FreeLibrary\w*)\b')
    , @('HOOK', 'REVIEW', '\b(?:MH_(?:CreateHook\w*|EnableHook|DisableHook|QueueEnableHook|QueueDisableHook|ApplyQueued|Initialize|Uninitialize|RemoveHook)|SetWindowsHookEx\w*|Detour\w*|VirtualProtect|VirtualAlloc|VirtualFree|FlushInstructionCache|AddVectoredExceptionHandler|AddVectoredContinueHandler|SetUnhandledExceptionFilter|RtlAddFunctionTable|RtlInstallFunctionTableCallback|PAGE_EXECUTE\w*)\b')
    , @('ENV', 'REVIEW', '\b(?:getenv|_wgetenv|_w?dupenv_s|getenv_s|_wgetenv_s|GetEnvironmentVariable\w*|GetEnvironmentStrings\w*|ExpandEnvironmentStrings\w*|SetEnvironmentVariable\w*|_w?putenv(?:_s)?|SHGetFolderPath\w*|SHGetKnownFolderPath|SHGetSpecialFolderPath\w*|GetTempPath\w*|GetTempFileName\w*|GetUserName\w*|GetComputerName\w*|GetCommandLine\w*|CommandLineToArgvW|FindFirstFile\w*|FindNextFile\w*|GetUserProfileDirectory\w*|GetModuleFileName\w*)\b')
    , @('TIME', 'REVIEW', '\b(?:GetSystemTime\w*|GetLocalTime|_?localtime(?:_s|32|64)?\w*|_?gmtime\w*|mktime|system_clock|GetTickCount\w*|NtQuerySystemTime|GetDateFormat\w*|GetTimeFormat\w*|strftime|wcsftime)\b')
    , @('TIME', 'REVIEW', '\b_?time(?:32|64)?\s*\(')
    , @('IPC', 'REVIEW', '\b(?:CreateNamedPipe\w*|CallNamedPipe\w*|ConnectNamedPipe|WaitNamedPipe\w*|CreateFileMapping\w*|OpenFileMapping\w*|MapViewOfFile\w*|CreateEvent\w*|OpenEvent\w*|CreateMutex\w*|OpenMutex\w*|CreateSemaphore\w*|OpenSemaphore\w*|CreateMailslot\w*|RegisterWindowMessage\w*|SendMessage\w*|PostMessage\w*|PostThreadMessage\w*|FindWindow\w*|WM_COPYDATA|OpenClipboard|SetClipboardData|GetClipboardData|SendInput|keybd_event|mouse_event)\b')
    , @('IPC', 'REVIEW', '(?i)\\\\\\\\\.\\\\pipe|\b(?:Global|Local)\\\\')
    , @('INCLUDE_OTHER', 'REVIEW', '(?m)^[ \t]*#[ \t]*include[ \t]*[^<"\s]|\b__has_include\b')
    , @('LINK_PRAGMA', 'REVIEW', '#\s*pragma\s+comment\b')
    , @('IMPORT_USING', 'STOP', '(?m)^[ \t]*#[ \t]*(?:import|using)\b')
    , @('TLS_SECTION', 'REVIEW', '#\s*pragma\s+(?:section|init_seg|data_seg|code_seg|const_seg|bss_seg|alloc_text)\b|__declspec\s*\(\s*allocate|\.CRT\$X|\b(?:_tls_used|_tls_callback\w*|PIMAGE_TLS_CALLBACK|tls_callback\w*)\b')
    , @('LOADER', 'REVIEW', '\b(?:DllMain|DllEntryPoint|_DllMainCRTStartup|DisableThreadLibraryCalls)\b')
    , @('STAMP', 'STOP', '\b(?:__FILE__|__FILEW__|__DATE__|__TIME__|__TIMESTAMP__|__builtin_FILE|source_location)\b')
    , @('OBF_ASM', 'STOP', '\b(?:__asm|_asm|_emit|__emit)\b')
    , @('OBF_WORD', 'REVIEW', '(?i)\b(?:xor|decrypt\w*|encrypt\w*|obfuscat\w*|deobfuscat\w*|base64|rc4|aes|cipher\w*|shellcode|payload)\b')
)
$CheckRes = foreach ($c in $Checks) { , @($c[0], $c[1], [regex]::new($c[2])) }
$HexByteRe = [regex]::new('\b0[xX][0-9A-Fa-f]{1,2}\b')
$EscRe = [regex]::new('\\(?:x[0-9A-Fa-f]{1,4}|[0-7]{1,3})')
$B64Re = [regex]::new('^[A-Za-z0-9+/=]{64,}$')
$TableRowRe = [regex]::new('^\{0x([0-9A-F]{16})ull, "([A-Z0-9_]+|_0x[0-9A-F]{16})", "[ihfbeva]*", "(?:c[0-9]+|[ihfbeva])?", "[a-z-]*"\},$')

# ---------------------------------------------------------------- source mode: helpers

$script:Out = [Collections.Generic.List[string]]::new()
$script:Refusals = 0
$script:StopCandidates = 0
$script:Counts = @{}

function Add-Count([string]$cat, [string]$set) {
    if (-not $script:Counts.ContainsKey($cat)) { $script:Counts[$cat] = @{ C = 0; R = 0; O = 0 } }
    $script:Counts[$cat][$set]++
}

function Get-Files([string]$root) {
    $res = [Collections.Generic.List[IO.FileInfo]]::new()
    $stack = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    $stack.Push([IO.DirectoryInfo]::new($root))
    while ($stack.Count -gt 0) {
        $d = $stack.Pop()
        foreach ($e in $d.EnumerateFileSystemInfos()) {
            if ($e.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                $script:Out.Add('REFUSE REPARSE ' + (ConvertTo-SafeToken $e.FullName.Substring($root.Length + 1).Replace('\', '/')))
                $script:Refusals++
                continue
            }
            if ($e -is [IO.DirectoryInfo]) {
                if ($d.FullName.TrimEnd('\') -eq $root -and $e.Name -eq '.git') { continue }
                $stack.Push($e)
            } else { $res.Add($e) }
        }
    }
    return , $res
}

function Get-LineStarts([string]$s) {
    $l = [Collections.Generic.List[int]]::new()
    $l.Add(0)
    $i = $s.IndexOf("`n")
    while ($i -ge 0) { $l.Add($i + 1); $i = $s.IndexOf("`n", $i + 1) }
    return , $l.ToArray()
}

function Get-Loc([int[]]$starts, [int]$idx) {
    $k = [Array]::BinarySearch($starts, $idx)
    if ($k -lt 0) { $k = (-bnot $k) - 1 }
    return "$($k + 1):$($idx - $starts[$k] + 1)"
}

function Get-Lex([string]$s) {
    $st = [Collections.Generic.List[int]]::new(); $en = [Collections.Generic.List[int]]::new(); $cl = [Collections.Generic.List[string]]::new()
    $splices = [Collections.Generic.List[int]]::new(); $unterminated = [Collections.Generic.List[int]]::new()
    foreach ($m in $LexRe.Matches($s)) {
        $st.Add($m.Index); $en.Add($m.Index + $m.Length)
        if ($m.Groups['lc'].Success) {
            $cl.Add('comment')
            if ($m.Value -match '\\\r?\n') { $splices.Add($m.Index) }
        } elseif ($m.Groups['bc'].Success) {
            $cl.Add('comment')
            if (-not $m.Value.EndsWith('*/') -or $m.Length -lt 4) { $unterminated.Add($m.Index) }
        } else { $cl.Add('string') }
    }
    return @{ S = $st.ToArray(); E = $en.ToArray(); C = $cl.ToArray(); Splices = $splices; Unterminated = $unterminated }
}

function Get-Class($lex, [int]$idx) {
    if ($null -eq $lex) { return '-' }
    $k = [Array]::BinarySearch($lex.S, $idx)
    if ($k -lt 0) { $k = (-bnot $k) - 1 }
    if ($k -ge 0 -and $idx -lt $lex.E[$k]) { return $lex.C[$k] }
    return 'code'
}

# ---------------------------------------------------------------- source mode

function Invoke-SourceScan([string]$viceRoot, [string]$minRoot) {
    $roots = [ordered]@{ vicehook = $viceRoot; minhook = $minRoot }
    $script:Out.Add('SCAN-SRC v1')
    $script:Out.Add('PWSH ' + $PSVersionTable.PSVersion.ToString())
    $script:Out.Add('UTC ' + [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'))
    foreach ($k in $roots.Keys) { $script:Out.Add("ROOT $k " + (ConvertTo-SafeToken $roots[$k])) }

    # --- inventory
    $all = [ordered]@{}
    foreach ($k in $roots.Keys) {
        $files = Get-Files $roots[$k]
        $byExt = @{}
        $script:Out.Add("== INVENTORY $k files=$($files.Count)")
        foreach ($f in ($files | Sort-Object { $_.FullName.Substring($roots[$k].Length + 1).Replace('\', '/') } -Culture ([Globalization.CultureInfo]::InvariantCulture))) {
            $rel = $f.FullName.Substring($roots[$k].Length + 1).Replace('\', '/')
            $ext = $f.Extension.ToLowerInvariant()
            $extKey = if ($ext) { $ext } else { '(none)' }
            $byExt[$extKey] = 1 + $(if ($byExt.ContainsKey($extKey)) { $byExt[$extKey] } else { 0 })
            $all["$k/$rel"] = @{ Root = $k; Rel = $rel; File = $f; Ext = $ext }
        }
        foreach ($e in ($byExt.Keys | Sort-Object)) { $script:Out.Add("EXT $k $e $($byExt[$e])") }
    }

    # --- compiled set: seeds + include closure
    $minInc = Join-Path $minRoot 'include'
    $compiled = [ordered]@{}
    $sysInc = [Collections.Generic.SortedSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $queue = [Collections.Generic.Queue[string]]::new()
    foreach ($s in $ViceSeeds) { $queue.Enqueue("vicehook/$s") }
    foreach ($s in $MinSeeds) { $queue.Enqueue("minhook/$s") }
    $script:Out.Add('== INCLUDES')
    while ($queue.Count -gt 0) {
        $key = $queue.Dequeue()
        if ($compiled.Contains($key)) { continue }
        if (-not $all.Contains($key)) {
            $script:Out.Add("REFUSE MISSING_COMPILED_FILE $key"); $script:Refusals++; continue
        }
        $compiled[$key] = $true
        $ent = $all[$key]
        $text = [IO.File]::ReadAllText($ent.File.FullName, [Text.Encoding]::Latin1)
        $starts = Get-LineStarts $text
        foreach ($m in $IncludeRe.Matches($text)) {
            $form = $m.Groups[1].Value; $name = $m.Groups[2].Value.Trim()
            $loc = "${key}:" + (Get-Loc $starts $m.Index)
            if ([IO.Path]::IsPathRooted($name) -or $name -match '^[A-Za-z]:') {
                $script:Out.Add("REFUSE INCLUDE_ABSOLUTE $loc " + (ConvertTo-SafeToken $name)); $script:Refusals++; continue
            }
            $cands = @()
            if ($form -eq '"') { $cands += $ent.File.DirectoryName }
            $cands += $minInc
            $hit = $null
            foreach ($d in $cands) {
                $p = [IO.Path]::GetFullPath([IO.Path]::Combine($d, $name))
                if ([IO.File]::Exists($p)) { $hit = $p; break }
            }
            if ($null -eq $hit) {
                if ($form -eq '"') { $script:Out.Add("REFUSE INCLUDE_UNRESOLVED $loc " + (ConvertTo-SafeToken $name)); $script:Refusals++ }
                else { [void]$sysInc.Add($name) }
                continue
            }
            $rk = $null
            foreach ($k in $roots.Keys) {
                if ($hit.StartsWith($roots[$k] + '\', [StringComparison]::OrdinalIgnoreCase)) { $rk = "$k/" + $hit.Substring($roots[$k].Length + 1).Replace('\', '/') }
            }
            if ($null -eq $rk) { $script:Out.Add("REFUSE INCLUDE_ESCAPE $loc " + (ConvertTo-SafeToken $name)); $script:Refusals++; continue }
            $script:Out.Add("INCLUDE $loc $form -> $rk")
            if (-not $compiled.Contains($rk)) { $queue.Enqueue($rk) }
        }
    }
    foreach ($s in $sysInc) { $script:Out.Add("SYSINC <$s>") }
    $reviewed = [ordered]@{}
    foreach ($s in $ViceReviewed) { $reviewed["vicehook/$s"] = $true }
    foreach ($s in $MinReviewed) { $reviewed["minhook/$s"] = $true }
    foreach ($k in $reviewed.Keys) { if (-not $all.Contains($k)) { $script:Out.Add("REFUSE MISSING_REVIEWED_FILE $k"); $script:Refusals++ } }

    $script:Out.Add("== COMPILED SET files=$($compiled.Count)")
    foreach ($k in ($compiled.Keys | Sort-Object -Culture ([Globalization.CultureInfo]::InvariantCulture))) {
        $b = [IO.File]::ReadAllBytes($all[$k].File.FullName)
        $script:Out.Add("FILE C $k bytes=$($b.Length) sha256=$(Get-Sha256 $b)")
    }
    foreach ($k in $reviewed.Keys) {
        if (-not $all.Contains($k)) { continue }
        $b = [IO.File]::ReadAllBytes($all[$k].File.FullName)
        $script:Out.Add("FILE R $k bytes=$($b.Length) sha256=$(Get-Sha256 $b)")
    }

    # --- special and binary files
    $script:Out.Add('== SPECIAL AND BINARY FILES')
    $textKeys = [Collections.Generic.List[string]]::new()
    foreach ($key in $all.Keys) {
        $ent = $all[$key]
        $set = if ($compiled.Contains($key)) { 'C' } elseif ($reviewed.Contains($key)) { 'R' } else { 'O' }
        $ent.Set = $set
        if ($SpecialExt -contains $ent.Ext) { $script:Out.Add("SPECIAL $key $set ext=$($ent.Ext) compiled=$(if ($set -eq 'C') { 'yes' } else { 'no' })") }
        if ($TextExt -contains $ent.Ext) { $textKeys.Add($key) }
        else {
            $b = [IO.File]::ReadAllBytes($ent.File.FullName)
            $script:Out.Add("BINARY $key $set ext=$($ent.Ext) bytes=$($b.Length) sha256=$(Get-Sha256 $b)")
            if ($set -ne 'O') { $script:Out.Add("REFUSE BINARY_IN_SET $key"); $script:Refusals++ }
        }
    }

    # --- per text file checks
    $hits = [Collections.Generic.List[string]]::new()
    $nonAscii = [Collections.Generic.List[string]]::new()
    $longLines = [Collections.Generic.List[string]]::new()
    $strict = [Text.UTF8Encoding]::new($false, $true)
    foreach ($key in $textKeys) {
        $ent = $all[$key]; $set = $ent.Set; $inSet = ($set -ne 'O')
        $bytes = [IO.File]::ReadAllBytes($ent.File.FullName)
        if ([Array]::IndexOf($bytes, [byte]0) -ge 0) {
            $n = 0; foreach ($x in $bytes) { if ($x -eq 0) { $n++ } }
            if ($inSet) { $script:Out.Add("REFUSE NUL $key count=$n"); $script:Refusals++ } else { $script:Out.Add("WARN NUL $key count=$n") }
            Add-Count 'NUL' $set
        }
        try { $text = $strict.GetString($bytes) }
        catch {
            if ($inSet) { $script:Out.Add("REFUSE INVALID_UTF8 $key"); $script:Refusals++ } else { $script:Out.Add("WARN INVALID_UTF8 $key") }
            Add-Count 'INVALID_UTF8' $set
            $text = [Text.Encoding]::Latin1.GetString($bytes)
        }
        $starts = Get-LineStarts $text
        $lex = if ($CExt -contains $ent.Ext) { Get-Lex $text } else { $null }

        foreach ($m in $InvisibleRe.Matches($text)) {
            if ($m.Index -eq 0 -and $m.Value -eq [string][char]0xFEFF) { $hits.Add("INFO BOM $key $set utf8-bom-at-offset-0"); continue }
            $cp = [Char]::ConvertToUtf32($m.Value, 0)
            $line = "${key}:$(Get-Loc $starts $m.Index) $set $(Get-Class $lex $m.Index) U+$('{0:X4}' -f $cp)"
            if ($inSet) { $hits.Add("REFUSE INVISIBLE $line"); $script:Refusals++ } else { $hits.Add("WARN INVISIBLE $line") }
            Add-Count 'INVISIBLE' $set
        }
        foreach ($m in $CtrlRe.Matches($text)) {
            if ([int][char]$m.Value -eq 0) { continue }  # counted as NUL above
            $line = "${key}:$(Get-Loc $starts $m.Index) $set $(Get-Class $lex $m.Index) byte=0x$('{0:X2}' -f [int][char]$m.Value)"
            if ($inSet) { $hits.Add("REFUSE CTRL $line"); $script:Refusals++ } else { $hits.Add("WARN CTRL $line") }
            Add-Count 'CTRL' $set
        }
        foreach ($m in $LoneCrRe.Matches($text)) {
            $line = "${key}:$(Get-Loc $starts $m.Index) $set"
            if ($inSet) { $hits.Add("REFUSE LONE_CR $line"); $script:Refusals++ } else { $hits.Add("WARN LONE_CR $line") }
            Add-Count 'LONE_CR' $set
        }
        if ($null -ne $lex) {
            foreach ($i in $lex.Splices) { $hits.Add("REVIEW COMMENT_SPLICE ${key}:$(Get-Loc $starts $i) $set comment"); Add-Count 'COMMENT_SPLICE' $set }
            foreach ($i in $lex.Unterminated) { $hits.Add("REVIEW COMMENT_UNTERMINATED ${key}:$(Get-Loc $starts $i) $set comment"); Add-Count 'COMMENT_UNTERMINATED' $set }
        }

        # non-ASCII and long lines
        $naCount = 0; $naLines = [Collections.Generic.HashSet[int]]::new()
        foreach ($m in $NonAsciiRe.Matches($text)) {
            if ([Char]::IsLowSurrogate($m.Value[0])) { continue }
            $naCount++
            $loc = Get-Loc $starts $m.Index
            [void]$naLines.Add([int]$loc.Split(':')[0])
            if ($inSet) {
                $cp = if ([Char]::IsHighSurrogate($m.Value[0]) -and $m.Index + 1 -lt $text.Length) { [Char]::ConvertToUtf32($text[$m.Index], $text[$m.Index + 1]) } else { [int][char]$m.Value }
                $nb = [Text.Encoding]::UTF8.GetByteCount([Char]::ConvertFromUtf32($(if ($cp -ge 0xD800 -and $cp -le 0xDFFF) { 0xFFFD } else { $cp })))
                $nonAscii.Add("NONASCII ${key}:$loc $set $(Get-Class $lex $m.Index) U+$('{0:X4}' -f $cp) bytes=$nb")
            }
        }
        if ($naCount -gt 0) {
            Add-Count 'NONASCII' $set
            if (-not $inSet) { $nonAscii.Add("NONASCII-FILE $key $set chars=$naCount lines=$($naLines.Count)") }
        }
        $longN = 0
        for ($li = 0; $li -lt $starts.Length; $li++) {
            $end = if ($li + 1 -lt $starts.Length) { $starts[$li + 1] - 1 } else { $text.Length }
            $len = $end - $starts[$li]
            if ($len -gt 0 -and $text[$end - 1] -eq "`r") { $len-- }
            if ($len -gt 300) {
                $longN++
                if ($inSet) { $longLines.Add("LONGLINE ${key}:$($li + 1) $set len=$len") }
            }
        }
        if ($longN -gt 0) {
            Add-Count 'LONGLINE' $set
            if (-not $inSet) { $longLines.Add("LONGLINE-FILE $key $set lines=$longN") }
        }

        # checklist patterns
        foreach ($c in $CheckRes) {
            foreach ($m in $c[2].Matches($text)) {
                $cls = Get-Class $lex $m.Index
                $sev = $c[1]
                if ($sev -eq 'URL') { $sev = if ($cls -eq 'string' -or $cls -eq 'code') { 'STOP' } else { 'REVIEW' } }
                if ($sev -eq 'STOP' -and $set -eq 'C') { $script:StopCandidates++ }
                $hits.Add("HIT $sev $($c[0]) ${key}:$(Get-Loc $starts $m.Index) $set $cls token=$(ConvertTo-SafeToken $m.Value.Trim())")
                Add-Count $c[0] $set
            }
        }
        # obfuscation heuristics (C-family only)
        if ($null -ne $lex) {
            for ($li = 0; $li -lt $starts.Length; $li++) {
                $end = if ($li + 1 -lt $starts.Length) { $starts[$li + 1] } else { $text.Length }
                $n = $HexByteRe.Matches($text.Substring($starts[$li], $end - $starts[$li])).Count
                if ($n -ge 16) {
                    if ($set -eq 'C') { $script:StopCandidates++ }
                    $hits.Add("HIT STOP OBF_HEXRUN ${key}:$($li + 1):1 $set $(Get-Class $lex $starts[$li]) hexbytes=$n")
                    Add-Count 'OBF_HEXRUN' $set
                }
            }
            for ($j = 0; $j -lt $lex.S.Length; $j++) {
                if ($lex.C[$j] -ne 'string') { continue }
                $lit = $text.Substring($lex.S[$j], $lex.E[$j] - $lex.S[$j])
                $esc = $EscRe.Matches($lit).Count
                $body = $lit.Trim([char[]]@([char]34, [char]39))
                $b64 = $B64Re.IsMatch($body)
                if ($esc -ge 8 -or $b64 -or $lit.Length -gt 300) {
                    if ($set -eq 'C') { $script:StopCandidates++ }
                    $hits.Add("HIT STOP OBF_LITERAL ${key}:$(Get-Loc $starts $lex.S[$j]) $set string len=$($lit.Length) escapes=$esc base64like=$b64")
                    Add-Count 'OBF_LITERAL' $set
                }
            }
        }

        # native table shape
        if ($key -eq 'vicehook/src/native_table.inc') {
            $rows = 0; $bad = 0; $nameMismatch = 0; $comment = 0
            $lines = $text.Split([char]10)
            for ($li = 0; $li -lt $lines.Length; $li++) {
                $ln = $lines[$li].TrimEnd([char]13)
                if ($ln.Length -eq 0 -and $li -eq $lines.Length - 1) { continue }
                if ($li -eq 0 -and $ln.StartsWith('// ')) { $comment++; continue }
                $m = $TableRowRe.Match($ln)
                if (-not $m.Success) { $bad++; $hits.Add("REVIEW TABLE_BAD_ROW ${key}:$($li + 1) $set"); continue }
                $rows++
                if ($m.Groups[2].Value.StartsWith('_0x') -and $m.Groups[2].Value.Substring(3) -ne $m.Groups[1].Value) { $nameMismatch++; $hits.Add("REVIEW TABLE_NAME_ID_MISMATCH ${key}:$($li + 1) $set") }
            }
            $script:Out.Add("TABLE $key rows=$rows header_comment=$comment bad=$bad unnamed_id_mismatch=$nameMismatch")
        }
    }

    $script:Out.Add('== HITS'); $script:Out.AddRange($hits)
    $script:Out.Add('== NONASCII'); $script:Out.AddRange($nonAscii)
    $script:Out.Add('== LONGLINES'); $script:Out.AddRange($longLines)
    $script:Out.Add('== SUMMARY (files with >=1 hit for NUL/INVALID_UTF8/NONASCII/LONGLINE; hits otherwise)')
    foreach ($cat in ($script:Counts.Keys | Sort-Object)) {
        $v = $script:Counts[$cat]
        $script:Out.Add("COUNT $cat C=$($v.C) R=$($v.R) O=$($v.O)")
    }
    $exit = if ($script:Refusals -gt 0) { 1 } elseif ($script:StopCandidates -gt 0) { 3 } else { 0 }
    $script:Out.Add("RESULT refusals=$($script:Refusals) stop_candidates_in_compiled_set=$($script:StopCandidates) exit=$exit")
    return $exit
}

# ---------------------------------------------------------------- include-closure mode

# Pinned toolchain include roots (R1-5): MSVC 14.29.30133 and Windows SDK 10.0.19041.0.
$ToolIncludeRoots = [ordered]@{
    'msvc' = 'C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\MSVC\14.29.30133\include'
    'sdk'  = 'C:\Program Files (x86)\Windows Kits\10\include\10.0.19041.0'
}

# The compiled set as full paths: the same seeds and #include resolution as source mode (quoted form:
# the including file's folder, then MinHook's include folder; angle form: MinHook's include folder).
function Get-CompiledClosure([string]$viceRoot, [string]$minRoot) {
    $roots = [ordered]@{ vicehook = $viceRoot; minhook = $minRoot }
    $minInc = Join-Path $minRoot 'include'
    $set = [Collections.Generic.Dictionary[string, string]]::new([StringComparer]::OrdinalIgnoreCase)
    $queue = [Collections.Generic.Queue[string]]::new()
    foreach ($s in $ViceSeeds) { $queue.Enqueue([IO.Path]::GetFullPath((Join-Path $viceRoot $s))) }
    foreach ($s in $MinSeeds) { $queue.Enqueue([IO.Path]::GetFullPath((Join-Path $minRoot $s))) }
    while ($queue.Count -gt 0) {
        $full = $queue.Dequeue()
        if ($set.ContainsKey($full)) { continue }
        if (-not [IO.File]::Exists($full)) { throw 'compiled-set file missing' }
        $rk = $null
        foreach ($k in $roots.Keys) {
            if ($full.StartsWith($roots[$k] + '\', [StringComparison]::OrdinalIgnoreCase)) { $rk = "$k/" + $full.Substring($roots[$k].Length + 1).Replace('\', '/') }
        }
        if ($null -eq $rk) { throw 'compiled-set file outside the trees' }
        $set[$full] = $rk
        $text = [IO.File]::ReadAllText($full, [Text.Encoding]::Latin1)
        foreach ($m in $IncludeRe.Matches($text)) {
            $form = $m.Groups[1].Value; $name = $m.Groups[2].Value.Trim()
            if ([IO.Path]::IsPathRooted($name) -or $name -match '^[A-Za-z]:') { throw 'absolute include in the compiled set' }
            $cands = @()
            if ($form -eq '"') { $cands += [IO.Path]::GetDirectoryName($full) }
            $cands += $minInc
            foreach ($d in $cands) {
                $p = [IO.Path]::GetFullPath([IO.Path]::Combine($d, $name))
                if ([IO.File]::Exists($p)) { $queue.Enqueue($p); break }
            }
        }
    }
    return , $set
}

function Invoke-IncludeClosure([string[]]$logs, [string]$viceRoot, [string]$minRoot) {
    $closure = Get-CompiledClosure $viceRoot $minRoot
    'INCLUDE-CLOSURE v1'
    "COMPILED-SET files=$($closure.Count)"
    $seen = [Collections.Generic.SortedSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $outside = [Collections.Generic.List[string]]::new()
    $entries = 0; $other = 0
    $prefix = 'Note: including file:'
    foreach ($log in $logs) {
        $fi = [IO.FileInfo]::new([IO.Path]::GetFullPath($log))
        if (-not $fi.Exists) { throw 'include log does not exist' }
        if ($fi.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'include log is a reparse point' }
        $lines = [IO.File]::ReadAllLines($fi.FullName, [Text.Encoding]::Default)
        "LOG name=$(ConvertTo-SafeToken $fi.Name) lines=$($lines.Count)"
        foreach ($ln in $lines) {
            if (-not $ln.StartsWith($prefix, [StringComparison]::Ordinal)) { if ($ln.Trim().Length -gt 0) { $other++ }; continue }
            $entries++
            $p = [IO.Path]::GetFullPath($ln.Substring($prefix.Length).Trim())
            if ($closure.ContainsKey($p)) { [void]$seen.Add('TREE ' + $closure[$p]); continue }
            $tool = $null
            foreach ($k in $ToolIncludeRoots.Keys) {
                $r = $ToolIncludeRoots[$k]
                if ($p.StartsWith($r + '\', [StringComparison]::OrdinalIgnoreCase)) { $tool = "TOOL $k/" + $p.Substring($r.Length + 1).Replace('\', '/') }
            }
            if ($null -ne $tool) { [void]$seen.Add($tool); continue }
            $outside.Add('REFUSE OUTSIDE leaf=' + (ConvertTo-SafeToken ([IO.Path]::GetFileName($p))))
        }
    }
    if ($entries -eq 0) { throw 'no include entry in the logs (was /showIncludes on, English toolchain?)' }
    $seen
    $outside | Sort-Object -Unique
    $tree = @($seen | Where-Object { $_.StartsWith('TREE ') }).Count
    $exit = if ($outside.Count -gt 0) { 1 } else { 0 }
    "RESULT entries=$entries unique_tree=$tree unique_tool=$($seen.Count - $tree) outside=$($outside.Count) other_lines=$other exit=$exit"
    return $exit
}

# ---------------------------------------------------------------- main

try {
    if ($PSCmdlet.ParameterSetName -eq 'Needle') {
        $code = 2
        Invoke-NeedleScan $NeedleScan | ForEach-Object { if ($_ -is [int]) { $code = $_ } else { $_ } }
        exit $code
    }
    $v = Get-PlainDir $ViceHookRoot 'ViceHookRoot'
    $m = Get-PlainDir $MinHookRoot 'MinHookRoot'
    if ($PSCmdlet.ParameterSetName -eq 'Include') {
        $code = 2
        Invoke-IncludeClosure $IncludeLog $v $m | ForEach-Object { if ($_ -is [int]) { $code = $_ } else { $_ } }
        exit $code
    }
    $code = Invoke-SourceScan $v $m
    $script:Out
    exit $code
} catch {
    'ERROR ' + (ConvertTo-SafeToken $_.Exception.Message)
    exit 2
}
