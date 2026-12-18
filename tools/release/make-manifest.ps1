# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release manifest generator (R31): writes the static update
# manifest (`mbench-update/1`) and a SHA256SUMS file from a release zip.
#
#   tools\release\make-manifest.ps1 -ZipPath <zip> -Version 0.2.0 -BuildTag v0.2.0-rc1 `
#       [-MinVersion 0.1.0] [-Summary <text> | -NotesFile <txt>] [-NotesUrl <url>] `
#       [-OutFile <json>] [-SumsFile <file>] [-PublishedAt <iso-utc>] [-Unpublished] [-Force]
#
# It starts no process, makes no network call and uploads nothing. The default
# output is site\public\downloads\latest.json (served as a static asset at
# https://medusabench.com/downloads/latest.json); the default SHA256SUMS file
# goes beside the zip. Existing output files are refused unless -Force is given.
#
# The zip URL is closed to the GitHub release path of the pinned repository
# and tag: https://github.com/Medusa-Bench/medusa-bench/releases/download/<tag>/<zip name>
# (zip name MedusaBench-<tag without v>-windows.zip). Run it only after the release is published,
# on the exact zip downloaded from that release.
# (exact case: the launcher compares the repository path case-sensitively)
# Local candidates (make-release.ps1 -LocalCandidate: a version or tag ending in ".local", or a zip
# name holding ".local") are never published and are refused.
# Exit codes: 0 ok, 1 refused or failed.
param(
    [Parameter(Mandatory = $true)][string]$ZipPath,
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$BuildTag,
    [string]$MinVersion,
    [string]$Summary,
    [string]$NotesFile,
    [string]$NotesUrl,
    [string]$OutFile,
    [string]$SumsFile,
    [string]$PublishedAt,
    [switch]$Unpublished,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
# The one GitHub repository whose releases the launcher accepts (must match UPDATE_RELEASES_PATH
# in crates/mbench/src/bin/mbench_fetch.rs and crates/mbench-ui/src/spawn.rs).
$RepoReleases = 'https://github.com/Medusa-Bench/medusa-bench/releases'

function Refuse([string]$message) {
    Write-Host "REFUSED: $message"
    exit 1
}

function Valid-Text([string]$s, [int]$max) {
    if ($null -eq $s -or $s.Length -eq 0 -or $s.Length -gt $max) { return $false }
    foreach ($ch in $s.ToCharArray()) {
        $code = [int]$ch
        if ($code -lt 0x20 -or $code -gt 0x7e) { return $false }
    }
    return $true
}

function Json-Text([string]$s) {
    return $s.Replace('\', '\\').Replace('"', '\"')
}

$semver = '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$'
if ($Version -notmatch $semver) { Refuse 'Version must look like 0.2.0 or 0.2.0-rc1' }
if (-not $BuildTag) { $BuildTag = "v$Version" }
if ($BuildTag -notmatch '^v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') { Refuse 'BuildTag must look like v0.2.0 or v0.2.0-rc1' }
$wantPrefix = "v$Version"
if (-not ($BuildTag -eq $wantPrefix -or $BuildTag.StartsWith("$wantPrefix-"))) { Refuse 'BuildTag must start with v + Version' }
if ($MinVersion -and ($MinVersion -notmatch $semver)) { Refuse 'MinVersion must look like 0.1.0' }
if ($Version.EndsWith('.local', [System.StringComparison]::OrdinalIgnoreCase) -or $BuildTag.EndsWith('.local', [System.StringComparison]::OrdinalIgnoreCase)) {
    Refuse "build $BuildTag is a local candidate (.local) and is never published"
}

if (-not (Test-Path -LiteralPath $ZipPath -PathType Leaf)) { Refuse 'release zip not found' }
$zipItem = Get-Item -LiteralPath $ZipPath -Force
if ($zipItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { Refuse 'release zip is a link' }
$zipFull = $zipItem.FullName
if ($zipFull -match '^\\\\') { Refuse 'release zip is on a network or device path' }
$zipName = [System.IO.Path]::GetFileName($zipFull)
if ($zipName -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*\.zip$') { Refuse 'release zip name must be a plain ASCII name ending in .zip' }
if ($zipName.IndexOf('.local', [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { Refuse "release zip $zipName is a local candidate (.local) and is never published" }
$zipSize = $zipItem.Length
if ($zipSize -lt 1 -or $zipSize -gt (256 * 1024 * 1024)) { Refuse 'release zip size must be between 1 byte and 256 MiB' }

if (-not $Summary -and $NotesFile) {
    if (-not (Test-Path -LiteralPath $NotesFile -PathType Leaf)) { Refuse 'notes file not found' }
    $lines = Get-Content -LiteralPath $NotesFile | ForEach-Object { $_.Trim() } | Where-Object { $_ }
    $Summary = ($lines -join ' ')
}
if (-not $Summary) { $Summary = "Medusa Bench $BuildTag." }
if (-not (Valid-Text $Summary 300)) { Refuse 'Summary must be 1..300 printable ASCII characters' }

if (-not $NotesUrl) {
    if ($Unpublished) {
        $NotesUrl = $RepoReleases
    } else {
        $NotesUrl = "$RepoReleases/tag/$BuildTag"
    }
}
$notesOk = ($NotesUrl -cmatch ('^' + [regex]::Escape($RepoReleases) + '(/|$)')) -or ($NotesUrl -match '^https://medusabench\.com/downloads(/|$)')
if (-not (Valid-Text $NotesUrl 512) -or $NotesUrl.Contains('?') -or $NotesUrl.Contains('#') -or -not $notesOk) {
    Refuse 'NotesUrl must be a plain https GitHub release or medusabench.com/downloads address'
}

if (-not $PublishedAt) { $PublishedAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
if ($PublishedAt -notmatch '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$') { Refuse 'PublishedAt must look like 2026-12-20T12:00:00Z' }

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $OutFile) { $OutFile = Join-Path (Join-Path (Join-Path $repo 'site') 'public') (Join-Path 'downloads' 'latest.json') }
if (-not $SumsFile) { $SumsFile = Join-Path (Split-Path -Parent $zipFull) 'SHA256SUMS' }
$outFull = [System.IO.Path]::GetFullPath($OutFile)
$sumsFull = [System.IO.Path]::GetFullPath($SumsFile)
foreach ($p in @($outFull, $sumsFull)) {
    if ((Test-Path -LiteralPath $p) -and -not $Force) { Refuse "output file exists: $p (pass -Force to replace it)" }
}

$hash = (Get-FileHash -LiteralPath $zipFull -Algorithm SHA256).Hash.ToLowerInvariant()
$zipUrl = "$RepoReleases/download/$BuildTag/$zipName"
$minLine = ''
if ($MinVersion) { $minLine = "  `"min_version`": `"$MinVersion`",`n" }
$json = "{`n"
$json += "  `"schema`": `"mbench-update/1`",`n"
$json += "  `"version`": `"$(Json-Text $Version)`",`n"
$json += "  `"build_tag`": `"$(Json-Text $BuildTag)`",`n"
$json += "  `"published_at`": `"$PublishedAt`",`n"
$json += "  `"summary`": `"$(Json-Text $Summary)`",`n"
$json += "  `"notes_url`": `"$(Json-Text $NotesUrl)`",`n"
$json += $minLine
if ($Unpublished) {
    $json += "  `"published`": false,`n"
    $json += "  `"files`": {`n    `"zip`": null`n  }`n"
} else {
    $json += "  `"published`": true,`n"
    $json += "  `"files`": {`n    `"zip`": {`n"
    $json += "      `"url`": `"$(Json-Text $zipUrl)`",`n"
    $json += "      `"size`": $zipSize,`n"
    $json += "      `"sha256`": `"$hash`"`n"
    $json += "    }`n  }`n"
}
$json += "}`n"

$utf8 = New-Object System.Text.UTF8Encoding($false)
$outDir = Split-Path -Parent $outFull
if ($outDir -and -not (Test-Path -LiteralPath $outDir)) { [void][System.IO.Directory]::CreateDirectory($outDir) }
[System.IO.File]::WriteAllText($outFull, $json, $utf8)
[System.IO.File]::WriteAllText($sumsFull, "$hash *$zipName`n", $utf8)

Write-Host "OK: manifest written to $outFull"
Write-Host "OK: checksums written to $sumsFull"
exit 0
