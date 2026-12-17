# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench crate licence collector (release zip, THIRD-PARTY-LICENSES.md section 3).
#
#   tools\release\collect-crate-licenses.ps1 -OutDir <folder> [-Force]
#
# Lists every crates.io crate linked into the shipped exes (mbench.exe, mbench-fetch.exe from
# package mbench; mbench-launcher.exe from package mbench-ui) with
#   cargo tree --locked --offline -e normal --prefix none -p mbench -p mbench-ui --target x86_64-pc-windows-msvc
# (normal edges only: build- and dev-only crates are left out; workspace crates are ours and skipped).
# For each crate it copies the licence / notice files (top-level LICENSE*, LICENCE*, COPYING*,
# NOTICE*, COPYRIGHT*, UNLICENSE*, and files in a top-level LICENSES folder) from the LOCAL cargo
# registry source folder of that exact version (CARGO_HOME\registry\src\*\<name>-<version>) into
# <OutDir>\<name>-<version>\. No network: cargo runs with --offline and nothing is downloaded.
#
# Refused (exit 1): a crate's registry source folder is missing (run a normal cargo build once so
# cargo unpacks it), or a linked crate ships no licence file at all. For such a crate the script
# writes <OutDir>\<name>-<version>\NOTICE.txt with the SPDX expression from its Cargo.toml and lists
# the names, so the gap is visible; the exit code stays 1.
# <OutDir> must not exist or be empty (or pass -Force to clear it).
# Prints "crates: <n>" (one folder per linked crate) on success.
# Exit codes: 0 ok, 1 refused or failed, 2 usage.
param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'

function Refuse([string]$message) {
    Write-Host "REFUSED: $message"
    exit 1
}

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not [System.IO.Path]::IsPathRooted($OutDir)) { $OutDir = Join-Path (Get-Location).ProviderPath $OutDir }
$OutDir = [System.IO.Path]::GetFullPath($OutDir)
if ($OutDir -match '^\\\\') { Write-Host 'USAGE: OutDir must be a local path'; exit 2 }

# --- linked crates ----------------------------------------------------------------------------
Push-Location -LiteralPath $repo
try {
    $treeOut = @(& cargo tree --locked --offline -e normal --prefix none -p mbench -p mbench-ui --target x86_64-pc-windows-msvc 2>&1)
    $treeCode = $LASTEXITCODE
} finally {
    Pop-Location
}
if ($treeCode -ne 0) {
    $treeOut | ForEach-Object { Write-Host "  $_" }
    Refuse "cargo tree failed (exit $treeCode)"
}
$crates = New-Object 'System.Collections.Generic.SortedDictionary[string,object]' ([System.StringComparer]::Ordinal)
foreach ($line in $treeOut) {
    $l = "$line".Trim()
    if (-not $l) { continue }
    # Registry crates: "name vX.Y.Z", optionally "(proc-macro)" and/or "(*)". Workspace crates carry
    # their path in brackets and are skipped.
    if ($l -match '^([A-Za-z0-9_-]+) v(\S+)( \(proc-macro\))?( \(\*\))?$') {
        $key = "$($Matches[1])-$($Matches[2])"
        if (-not $crates.ContainsKey($key)) {
            $crates[$key] = [pscustomobject]@{ Name = $Matches[1]; Version = $Matches[2] }
        }
    } elseif ($l -notmatch '^[A-Za-z0-9_-]+ v\S+ \([A-Za-z]:\\') {
        Refuse "unexpected cargo tree line: $l"
    }
}
if ($crates.Count -eq 0) { Refuse 'cargo tree listed no registry crates' }

# --- registry source folders ------------------------------------------------------------------
$profileDir = [Environment]::GetFolderPath('UserProfile')
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $profileDir '.cargo' }
$srcRoot = Join-Path (Join-Path $cargoHome 'registry') 'src'
if (-not (Test-Path -LiteralPath $srcRoot -PathType Container)) { Refuse "cargo registry source folder not found: $srcRoot" }
$indexDirs = @(Get-ChildItem -LiteralPath $srcRoot -Directory -Force | Sort-Object Name)

$missingSrc = New-Object System.Collections.Generic.List[string]
foreach ($c in $crates.Values) {
    $c | Add-Member -NotePropertyName Src -NotePropertyValue $null
    foreach ($d in $indexDirs) {
        $p = Join-Path $d.FullName "$($c.Name)-$($c.Version)"
        if (Test-Path -LiteralPath (Join-Path $p 'Cargo.toml') -PathType Leaf) { $c.Src = $p; break }
    }
    if (-not $c.Src) { $missingSrc.Add("$($c.Name)-$($c.Version)") }
}
if ($missingSrc.Count -gt 0) {
    Refuse ("no local registry source folder for: " + ($missingSrc -join ', ') + " (under $srcRoot; run cargo fetch --locked or a normal build once; this script never downloads)")
}

# --- output folder ----------------------------------------------------------------------------
if (Test-Path -LiteralPath $OutDir) {
    $oi = Get-Item -LiteralPath $OutDir -Force
    if (-not $oi.PSIsContainer -or ($oi.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) { Refuse "OutDir is not a plain folder: $OutDir" }
    if (@(Get-ChildItem -LiteralPath $OutDir -Force).Count -gt 0) {
        if (-not $Force) { Refuse "OutDir is not empty: $OutDir (pass -Force to clear it)" }
        Get-ChildItem -LiteralPath $OutDir -Force | Remove-Item -Recurse -Force
    }
} else {
    [void][System.IO.Directory]::CreateDirectory($OutDir)
}

# --- copy licence files -----------------------------------------------------------------------
$licencePattern = '(?i)^(licen[cs]e|copying|notice|copyright|unlicense)'
$utf8 = New-Object System.Text.UTF8Encoding($false)
$noLicence = New-Object System.Collections.Generic.List[string]
$fileCount = 0
foreach ($c in $crates.Values) {
    $dest = Join-Path $OutDir "$($c.Name)-$($c.Version)"
    [void][System.IO.Directory]::CreateDirectory($dest)
    $found = New-Object System.Collections.Generic.List[object]
    foreach ($f in (Get-ChildItem -LiteralPath $c.Src -File -Force)) {
        if ($f.Name -match $licencePattern) { $found.Add([pscustomobject]@{ File = $f; Rel = $f.Name }) }
    }
    foreach ($ld in (Get-ChildItem -LiteralPath $c.Src -Directory -Force | Where-Object { $_.Name -ieq 'LICENSES' })) {
        foreach ($f in (Get-ChildItem -LiteralPath $ld.FullName -File -Force)) {
            $found.Add([pscustomobject]@{ File = $f; Rel = "$($ld.Name)\$($f.Name)" })
        }
    }
    foreach ($x in $found) {
        if ($x.File.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { Refuse "licence file is a link: $($x.File.FullName)" }
        $to = Join-Path $dest $x.Rel
        $toDir = Split-Path -Parent $to
        if (-not (Test-Path -LiteralPath $toDir)) { [void][System.IO.Directory]::CreateDirectory($toDir) }
        [System.IO.File]::Copy($x.File.FullName, $to, $false)
        $fileCount++
    }
    if ($found.Count -eq 0) {
        $spdx = $null
        $inPackage = $false
        foreach ($line in [System.IO.File]::ReadAllLines((Join-Path $c.Src 'Cargo.toml'))) {
            if ($line -match '^\s*\[(.+)\]\s*$') { $inPackage = ($Matches[1] -eq 'package') }
            elseif ($inPackage -and $line -match '^\s*license\s*=\s*"([^"]+)"') { $spdx = $Matches[1]; break }
        }
        if (-not $spdx) { $spdx = 'NOASSERTION (no license field in Cargo.toml)' }
        $notice = "$($c.Name) $($c.Version): the crate source package ships no licence file.`r`nSPDX-License-Identifier: $spdx`r`n"
        [System.IO.File]::WriteAllText((Join-Path $dest 'NOTICE.txt'), $notice, $utf8)
        $noLicence.Add("$($c.Name)-$($c.Version) ($spdx)")
    }
}

if ($noLicence.Count -gt 0) {
    Write-Host "NO LICENCE FILE ($($noLicence.Count)): $($noLicence -join ', ')"
    Refuse "linked crates without a licence file (NOTICE.txt with the SPDX expression written for each, see above)"
}
Write-Host "OK: $fileCount licence file(s) for $($crates.Count) crate(s) in $OutDir"
Write-Host "crates: $($crates.Count)"
exit 0
