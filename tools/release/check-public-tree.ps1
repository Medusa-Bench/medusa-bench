# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench public-tree checker (R31 S5/S6). Read-only: writes nothing, starts no process
# other than git.
#
#   tools\release\check-public-tree.ps1 [-Path <checkout or folder>]
#
# Default (no -Path, or -Path naming the top folder of a git checkout): runs git ls-files on the
# checkout and scans the tracked files, as before.
# Folder mode (-Path naming any other folder, e.g. a plain export or an unzipped snapshot with no
# .git): scans every file under the folder (links are skipped and reported); git is not needed.
#
# Reports:
#   ERROR  excluded internal paths tracked (docs/ecosystem/, docs/BRIEF.md, docs/OPEN-QUESTIONS.md,
#          docs/PITCH-DRAFT.md, research/, feedback/, runs/) - must be removed from the public snapshot
#   ERROR  tracked binaries/logs/env/fixtures-private (exe/dll/pdb/log/zip/asi/env/...) and any
#          path under a top-level target*/ folder (cargo build output)
#   ERROR  secret-looking strings (GitHub/AWS/Slack-style tokens, private keys, webhook URLs)
#   ERROR  personal paths/handles (a local game folder path, a personal user folder, a bot folder)
#   WARN   generic user-folder fixture paths (review; neutral test fixtures are fine)
#   WARN   the GitHub owner handle outside the intended repo URL path or @mention
#   WARN   old names (lbench, Leonida Bench, .medusa) in user-facing files; legacy format names
#          (lbench-director.asi, lbench-* schemas, LB1. share codes) are intentional and may appear
# Exit codes: 0 no errors (warnings allowed), 1 errors found, 2 usage/git error.
param(
    [string]$Path = '.'
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Path -PathType Container)) {
    Write-Host "USAGE: path not found: $Path"
    exit 2
}
$root = (Resolve-Path -LiteralPath $Path).ProviderPath.TrimEnd('\')
$folderMode = $false
$top = $null
try { $top = & git -C $root rev-parse --show-toplevel 2>$null } catch { $top = $null }
$gitOk = ($LASTEXITCODE -eq 0 -and $top)
if ($gitOk) {
    $gitRoot = [System.IO.Path]::GetFullPath((($top | Select-Object -First 1).Trim()).Replace('/', '\')).TrimEnd('\')
}
if (-not $PSBoundParameters.ContainsKey('Path')) {
    if (-not $gitOk) {
        Write-Host "FAILED: not a git checkout: $root (pass -Path <folder> to scan a plain folder)"
        exit 2
    }
} elseif (-not $gitOk -or ($gitRoot -ine $root)) {
    $folderMode = $true
}
$skippedLinks = 0
if ($folderMode) {
    $gitRoot = $root
    $list = New-Object System.Collections.Generic.List[string]
    # Relative paths are built from the names walked, never sliced from FullName: on a short (8.3)
    # temp path (the GitHub runner's RUNNER~1) Get-ChildItem returns the long form of FullName and a
    # substring by length lands inside the path.
    $pending = New-Object System.Collections.Generic.Stack[object]
    $pending.Push(@($root, ''))
    while ($pending.Count -gt 0) {
        $pair = $pending.Pop()
        $dir = [string]$pair[0]
        $rel = [string]$pair[1]
        foreach ($item in (Get-ChildItem -LiteralPath $dir -Force)) {
            $childRel = if ($rel) { $rel + '/' + $item.Name } else { $item.Name }
            if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
                $skippedLinks++
                Write-Host "WARN:  link skipped: $childRel"
                continue
            }
            if ($item.PSIsContainer) { $pending.Push(@($item.FullName, $childRel)) }
            else { $list.Add($childRel) }
        }
    }
    $arr = $list.ToArray()
    [Array]::Sort($arr, [System.StringComparer]::Ordinal)
    $tracked = @($arr)
    Write-Host "INFO:  folder mode: scanning all $($tracked.Count) files under $root (no git)"
} else {
    $tracked = @(& git -C $gitRoot ls-files)
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: git ls-files failed in $gitRoot"
        exit 2
    }
}

$errors = 0
$warnings = $skippedLinks
$turidduAllowed = 0

function Add-Error([string]$msg) {
    $script:errors++
    Write-Host "ERROR: $msg"
}
function Add-Warn([string]$msg) {
    $script:warnings++
    Write-Host "WARN:  $msg"
}

$excludedExact = @('docs/BRIEF.md', 'docs/OPEN-QUESTIONS.md', 'docs/PITCH-DRAFT.md')
$excludedPrefixes = @('docs/ecosystem/', 'research/', 'feedback/', 'runs/')

$badFilePattern = '(?i)(\.(exe|dll|pdb|log|zip|7z|rar|msi|asi|env|dmp|stackdump)$|(^|/)\.env($|\.)|(^|/)fixtures-private(/|$)|(^|/)(__pycache__|node_modules)(/|$)|^target[^/]*/)'
$binaryExt = @('.png', '.jpg', '.jpeg', '.gif', '.webp', '.ico', '.woff', '.woff2', '.ttf', '.otf', '.pdf',
    '.zip', '.gz', '.exe', '.dll', '.so', '.dylib', '.asi', '.pdb', '.sqlite', '.db', '.mp4', '.wav', '.mp3')

$secretPatterns = @(
    @{ Name = 'GitHub token'; Pattern = '\bgh[pousr]_[A-Za-z0-9]{20,}\b' },
    @{ Name = 'GitHub fine-grained token'; Pattern = '\bgithub_pat_[A-Za-z0-9_]{20,}\b' },
    @{ Name = 'AWS access key'; Pattern = '\bAKIA[0-9A-Z]{16}\b' },
    @{ Name = 'Slack token'; Pattern = '\bxox[baprs]-[A-Za-z0-9-]{10,}\b' },
    @{ Name = 'private key block'; Pattern = '-----BEGIN [A-Z ]*PRIVATE KEY-----' },
    @{ Name = 'Discord/Fluxer webhook URL'; Pattern = '(?i)https://(?:discord|fluxer)\.(?:com|gg)/api/webhooks/\d+/[A-Za-z0-9_-]+' }
)
$secretAssignPattern = '(?i)(?:api[_-]?key|client[_-]?secret|bot[_-]?token|access[_-]?token)\s*[:=]\s*["'']([A-Za-z0-9_\-]{20,})["'']'
$placeholderValuePattern = '(?i)test|example|placeholder|not-a-secret|fake|dummy|sample|redacted|changeme'

$personalErrorPatterns = @(
    @{ Name = 'local game path'; Pattern = ('(?i)C:' + '[\\/]Games[\\/]Larp(?![A-Za-z0-9])') },
    @{ Name = 'personal user path'; Pattern = ('(?i)C:' + '[\\/]Users[\\/](?:Col' + 'in|User)(?![A-Za-z0-9_-])') },
    @{ Name = 'personal bot folder'; Pattern = ('(?i)hermes' + '-bots') }
)
$ownerHandle = 'turiddu' + '25'
$ownerRepo = $ownerHandle + '/medusa-bench'
$ownerMention = '@' + $ownerHandle

function Is-UserFacing([string]$rel) {
    if ($rel -in @('README.md', 'SECURITY.md', 'CONTRIBUTING.md', 'CHANGELOG.md', 'TRADEMARKS.md')) { return $true }
    if ($rel -like 'docs/*.md') { return $true }
    if ($rel -eq 'packs/README.md') { return $true }
    if ($rel -eq 'site/README.md') { return $true }
    if ($rel -like 'site/public/*.html' -or $rel -like 'site/public/*.md') { return $true }
    if ($rel -like 'brand/*.md') { return $true }
    return $false
}

foreach ($rel in $tracked) {
    $isExcluded = ($rel -in $excludedExact)
    if (-not $isExcluded) {
        foreach ($pref in $excludedPrefixes) {
            if ($rel.StartsWith($pref, [System.StringComparison]::OrdinalIgnoreCase)) { $isExcluded = $true; break }
        }
    }
    if ($isExcluded) {
        Add-Error "excluded internal path tracked: $rel"
        continue
    }
    if ($rel -match $badFilePattern) {
        Add-Error "tracked binary/log/env/fixtures path: $rel"
        continue
    }
    $ext = [System.IO.Path]::GetExtension($rel).ToLowerInvariant()
    if ($binaryExt -contains $ext) { continue }
    $full = Join-Path $gitRoot ($rel.Replace('/', '\'))
    try {
        $bytes = [System.IO.File]::ReadAllBytes($full)
    } catch {
        Add-Warn "$rel`: could not read file"
        continue
    }
    $probe = [Math]::Min($bytes.Length, 8192)
    $isBinary = $false
    for ($i = 0; $i -lt $probe; $i++) { if ($bytes[$i] -eq 0) { $isBinary = $true; break } }
    if ($isBinary) { continue }
    $text = [System.Text.Encoding]::UTF8.GetString($bytes)
    if ($text.Length -gt 0 -and $text[0] -eq [char]0xFEFF) { $text = $text.Substring(1) }
    $lines = $text -split "`r?`n"
    $userFacing = Is-UserFacing $rel
    for ($ln = 0; $ln -lt $lines.Length; $ln++) {
        $line = $lines[$ln]
        $lineNo = $ln + 1
        if ($line.Length -eq 0) { continue }
        foreach ($p in $secretPatterns) {
            if ($line -match $p.Pattern) {
                Add-Error "$rel`:$lineNo secret-looking string ($($p.Name))"
            }
        }
        if ($line -match $secretAssignPattern) {
            if ($Matches[1] -notmatch $placeholderValuePattern) {
                Add-Error "$rel`:$lineNo secret-looking string (secret-looking assignment)"
            }
        }
        $personalMatched = $false
        foreach ($p in $personalErrorPatterns) {
            if ($line -match $p.Pattern) {
                Add-Error "$rel`:$lineNo personal path/handle ($($p.Name))"
                $personalMatched = $true
            }
        }
        if (-not $personalMatched -and ($line -match '(?i)C:[\\/]Users[\\/][A-Za-z0-9_]')) {
            Add-Warn "$rel`:$lineNo generic C:\Users path (review; neutral test fixture if synthetic)"
        }
        if ($line.Contains($ownerHandle)) {
            $total = ([regex]::Matches($line, [regex]::Escape($ownerHandle))).Count
            $ok = ([regex]::Matches($line, [regex]::Escape($ownerRepo))).Count
            $at = ([regex]::Matches($line, [regex]::Escape($ownerMention))).Count
            $script:turidduAllowed += $ok + $at
            if ($total -gt ($ok + $at)) {
                Add-Warn "$rel`:$lineNo handle $ownerHandle outside the intended $ownerRepo path or @mention"
            }
        }
        if ($userFacing) {
            if ($line -match '(?i)lbench') {
                Add-Warn "$rel`:$lineNo old name 'lbench' in a user-facing file"
            }
            if ($line -match '(?i)Leonida Bench') {
                Add-Warn "$rel`:$lineNo old name 'Leonida Bench' in a user-facing file"
            }
            if ($line -match '(?i)\.medusa\b') {
                Add-Warn "$rel`:$lineNo old name '.medusa' in a user-facing file"
            }
        }
    }
}

Write-Host "INFO:  $ownerHandle in intended $ownerRepo paths/@mentions: $turidduAllowed occurrence(s)"
$kind = if ($folderMode) { 'files' } else { 'tracked files' }
Write-Host "SUMMARY: $errors error(s), $warnings warning(s) over $($tracked.Count) $kind"
if ($errors -gt 0) {
    Write-Host 'PUBLIC TREE FAILED'
    exit 1
}
Write-Host 'PUBLIC TREE OK (warnings are review notes only)'
exit 0
