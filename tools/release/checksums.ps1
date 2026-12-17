# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release checksums: a SHA-256 list of the files of a LOCAL release folder.
#
#   checksums.ps1 -ReleaseDir <folder> [-OutFile <file>]
#
# Reads the files under <folder> (never anything else) and prints one line per file, sorted by
# relative path, in the format of `sha256sum -b`:  <64 lower-case hex> *<relative/path>
# With -OutFile the same lines are written to that new file (an existing file is never replaced, and
# the file may not be inside <folder>, so the list never lists itself).
# It starts no process, makes no network call and uploads nothing: publishing a release, if the owner
# ever decides to, is a separate manual step.
# Exit codes: 0 ok, 1 usage or refused, 2 a file could not be read.
param(
    [Parameter(Mandatory = $true)][string]$ReleaseDir,
    [string]$OutFile
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $ReleaseDir -PathType Container)) {
    Write-Host "REFUSED: release folder not found"
    exit 1
}
$root = (Resolve-Path -LiteralPath $ReleaseDir).ProviderPath.TrimEnd('\')
if ($root -match '^\\\\') {
    Write-Host "REFUSED: network or device path"
    exit 1
}
if ($OutFile) {
    $outFull = [System.IO.Path]::GetFullPath($OutFile)
    if (Test-Path -LiteralPath $outFull) {
        Write-Host "REFUSED: output file exists"
        exit 1
    }
    if ($outFull.StartsWith($root + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        Write-Host "REFUSED: output file is inside the release folder"
        exit 1
    }
}

$lines = New-Object System.Collections.Generic.List[string]
$files = Get-ChildItem -LiteralPath $root -Recurse -File -Force
foreach ($f in $files) {
    # A link could point outside the release folder: refuse rather than follow it.
    if ($f.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
        Write-Host "REFUSED: a link inside the release folder"
        exit 1
    }
    try {
        $h = (Get-FileHash -LiteralPath $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    } catch {
        Write-Host "FAILED: a file could not be read"
        exit 2
    }
    $rel = $f.FullName.Substring($root.Length + 1).Replace('\', '/')
    $lines.Add("$h *$rel")
}
$sorted = $lines | Sort-Object { $_.Substring(67) } -CaseSensitive
if ($OutFile) {
    [System.IO.File]::WriteAllText($outFull, (($sorted -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "wrote $($sorted.Count) lines"
} else {
    $sorted
}
exit 0
