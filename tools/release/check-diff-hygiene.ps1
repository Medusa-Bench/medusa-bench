# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench CI hygiene guard (used by .github\workflows\ci.yml; also runnable locally).
#
#   tools\release\check-diff-hygiene.ps1 [-Base <sha>] [-Head <sha>]
#
# 1) Tracked-file guard (whole tree, `git ls-files`): no tracked .exe/.dll/.pdb/.log/.zip/.asi/
#    .env/.dmp files, no fixtures-private/, __pycache__/ or node_modules/ paths, nothing under a
#    top-level target*/ folder (cargo build output, whatever CARGO_TARGET_DIR named it).
# 2) Diff guard (added lines only, Base..Head): reject personal paths/handles (a local game folder
#    path, a personal user folder, a bot folder) and secret-looking strings (GitHub/AWS/Slack-style
#    tokens, private key blocks, Discord/Fluxer webhook URLs).
#    The file list of the diff is also checked with the tracked-file rule.
# With no -Base (or an all-zero -Base, e.g. a brand-new branch) only the tracked-file guard runs.
# Secret values are never printed; only file, line and pattern name.
# Exit codes: 0 ok, 1 hygiene failure, 2 usage/git error.
param(
    [string]$Base,
    [string]$Head = 'HEAD'
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$errors = New-Object System.Collections.Generic.List[string]

function Invoke-Git([string[]]$gitArgs) {
    $out = & git -C $repo @gitArgs 2>&1
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: git $($gitArgs -join ' '): $out"
        exit 2
    }
    return $out
}

$badFilePattern = '(?i)(\.(exe|dll|pdb|log|zip|7z|rar|msi|asi|env|dmp|stackdump)$|(^|/)\.env($|\.)|(^|/)fixtures-private(/|$)|(^|/)(__pycache__|node_modules)(/|$)|^target[^/]*/)'

# --- 1) Tracked-file guard -------------------------------------------------------------------
$tracked = @(Invoke-Git @('ls-files'))
foreach ($rel in $tracked) {
    if ($rel -match $badFilePattern) { $errors.Add("tracked binary/log/env/fixtures path: $rel") }
}

# --- 2) Diff guard ----------------------------------------------------------------------------
$revPattern = '^[A-Za-z0-9][A-Za-z0-9._/-]{0,199}$'
$hasBase = $false
if ($Base -and $Base -notmatch '^0+$') {
    if ($Base -notmatch $revPattern -or $Base.Contains('..')) { Write-Host 'USAGE: -Base must be a git revision'; exit 2 }
    $hasBase = $true
}
if ($Head -notmatch $revPattern -or $Head.Contains('..')) {
    Write-Host 'USAGE: -Head must be a git revision'
    exit 2
}
if (-not $hasBase) {
    Write-Host 'NOTE: no diff base; skipping added-line scan (tracked-file guard still ran).'
} else {
    $changed = @(Invoke-Git @('diff', '--name-only', '--diff-filter=ACMRT', $Base, $Head))
    foreach ($rel in $changed) {
        if ($rel -match $badFilePattern) { $errors.Add("binary/log/env/fixtures file added or changed in diff: $rel") }
    }

    $personalPatterns = @(
        @{ Name = 'local game path'; Pattern = ('(?i)C:' + '[\\/]Games[\\/]Larp(?![A-Za-z0-9])') },
        @{ Name = 'personal user path'; Pattern = ('(?i)C:' + '[\\/]Users[\\/](?:Col' + 'in|User)(?![A-Za-z0-9_-])') },
        @{ Name = 'personal bot folder'; Pattern = ('(?i)hermes' + '-bots') }
    )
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

    $diff = @(Invoke-Git @('diff', '--unified=0', '--no-color', '--no-ext-diff', $Base, $Head))
    $file = $null
    $newLine = 0
    $inHunk = $false
    foreach ($line in $diff) {
        if ($line -like 'diff --git *') { $file = $null; $inHunk = $false; continue }
        if (-not $inHunk -and $line -match '^\+\+\+ b/(.*)$') { $file = $Matches[1]; continue }
        if (-not $inHunk -and $line -match '^\+\+\+ /dev/null$') { $file = $null; continue }
        if ($line -match '^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@') {
            $newLine = [int]$Matches[1]
            $inHunk = $true
            continue
        }
        if (-not $inHunk) { continue }
        if ($line.StartsWith('+')) {
            $text = $line.Substring(1)
            foreach ($p in $personalPatterns) {
                if ($text -match $p.Pattern) {
                    $errors.Add(("$file`:$newLine personal path/handle: $($p.Name)"))
                }
            }
            foreach ($p in $secretPatterns) {
                if ($text -match $p.Pattern) {
                    $errors.Add(("$file`:$newLine secret-looking string: $($p.Name)"))
                }
            }
            if ($text -match $secretAssignPattern) {
                if ($Matches[1] -notmatch $placeholderValuePattern) {
                    $errors.Add(("$file`:$newLine secret-looking string: secret-looking assignment"))
                }
            }
            $newLine++
        } elseif ($line.StartsWith('-') -or $line.StartsWith('\')) {
            # removed line or "\ No newline at end of file": no new-file line number change
        } else {
            $newLine++
        }
    }
}

if ($errors.Count -gt 0) {
    foreach ($e in $errors) { Write-Host "ERROR: $e" }
    Write-Host "HYGIENE FAILED: $($errors.Count) problem(s)"
    exit 1
}
Write-Host 'HYGIENE OK'
exit 0
