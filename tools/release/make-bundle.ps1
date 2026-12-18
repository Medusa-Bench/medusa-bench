# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release bundle builder (F9/RB4).
#
#   tools\release\make-bundle.ps1 [-TargetDir <dir>] [-ViceHook <file>] [-Director <file>] [-PresentMon <file>]
#
# Creates <TargetDir>\bundle (default: <repo>\target\release\bundle) holding the exact pinned files
# the setup wizard installs beside mbench.exe:
#   ViceHook.dll, lbench-director.asi, PresentMon-2.6.1-x64.exe
#
# The three sources can be given as parameters or through MBENCH_BUNDLE_VICEHOOK /
# MBENCH_BUNDLE_DIRECTOR / MBENCH_BUNDLE_PRESENTMON. Each source must be a plain file with the
# exact pinned size and SHA-256 (same constants as mbench-vicehook/src/pin.rs and
# mbench-presentmon/src/pin.rs). All three are checked BEFORE the bundle folder is created.
# An existing destination with different bytes is refused and never overwritten; identical files
# are left in place.
# Exit codes: 0 ok, 1 refused, 2 usage.
param(
    [string]$TargetDir,
    [string]$ViceHook,
    [string]$Director,
    [string]$PresentMon
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $TargetDir) {
    $TargetDir = Join-Path (Join-Path $repo 'target') 'release'
}
if (-not [System.IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir = Join-Path (Get-Location).ProviderPath $TargetDir
}
$TargetDir = [System.IO.Path]::GetFullPath($TargetDir)

$pins = @(
    @{
        Name = 'ViceHook.dll'
        Size = [int64]1039872
        Sha = '8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c'
        Arg = '-ViceHook'
        Env = 'MBENCH_BUNDLE_VICEHOOK'
        Value = $ViceHook
    },
    @{
        Name = 'lbench-director.asi'
        Size = [int64]178176
        Sha = 'bfa66432060662451eb461ca559fe290c49f91ce645d5c2f987187ec0d5ee0ee'
        Arg = '-Director'
        Env = 'MBENCH_BUNDLE_DIRECTOR'
        Value = $Director
    },
    @{
        Name = 'PresentMon-2.6.1-x64.exe'
        Size = [int64]980320
        Sha = '809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a'
        Arg = '-PresentMon'
        Env = 'MBENCH_BUNDLE_PRESENTMON'
        Value = $PresentMon
    }
)

# Resolve parameter -> environment variable, and report every missing source at once.
$missing = New-Object System.Collections.Generic.List[string]
foreach ($p in $pins) {
    if (-not $p.Value) {
        $p.Value = [Environment]::GetEnvironmentVariable($p.Env)
    }
    if (-not $p.Value) {
        $missing.Add("$($p.Arg) (or $($p.Env))")
    }
}
if ($missing.Count -gt 0) {
    Write-Host "USAGE: missing source path for: $($missing -join ', ')"
    Write-Host "  make-bundle.ps1 [-TargetDir <dir>] -ViceHook <file> -Director <file> -PresentMon <file>"
    Write-Host "  (or set MBENCH_BUNDLE_VICEHOOK, MBENCH_BUNDLE_DIRECTOR, MBENCH_BUNDLE_PRESENTMON)"
    exit 2
}

function Test-Reparse([System.IO.FileSystemInfo]$item) {
    return (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
}

if (-not (Test-Path -LiteralPath $TargetDir -PathType Container)) {
    Write-Host "REFUSED: target folder not found: $TargetDir"
    exit 1
}
$targetItem = Get-Item -LiteralPath $TargetDir -Force
if ((Test-Reparse $targetItem)) {
    Write-Host "REFUSED: target folder is a link or junction"
    exit 1
}
$bundleDir = Join-Path $TargetDir 'bundle'

# 1) Verify all three sources before creating or writing anything.
$sources = @{}
foreach ($p in $pins) {
    $raw = $p.Value
    $full = $raw
    if (-not [System.IO.Path]::IsPathRooted($full)) {
        $full = Join-Path (Get-Location).ProviderPath $full
    }
    $item = Get-Item -LiteralPath $full -Force -ErrorAction SilentlyContinue
    if (-not $item) {
        Write-Host "REFUSED: $($p.Name) source file not found: $full"
        exit 1
    }
    if ((Test-Reparse $item) -or $item.PSIsContainer) {
        Write-Host "REFUSED: $($p.Name) source is not a plain file: $full"
        exit 1
    }
    if ($item.Length -ne $p.Size) {
        Write-Host "REFUSED: $($p.Name) source size is $($item.Length) bytes, expected $($p.Size) (not the pinned build)"
        exit 1
    }
    $hash = (Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -ne $p.Sha) {
        Write-Host "REFUSED: $($p.Name) source SHA-256 is $hash, expected $($p.Sha) (not the pinned build)"
        exit 1
    }
    $sources[$p.Name] = $full
}

# 2) Check the destinations before writing anything: never overwrite a different file.
$identical = @{}
if (Test-Path -LiteralPath $bundleDir) {
    $bundleItem = Get-Item -LiteralPath $bundleDir -Force
    if ((Test-Reparse $bundleItem) -or -not $bundleItem.PSIsContainer) {
        Write-Host "REFUSED: bundle path exists and is not a plain folder: $bundleDir"
        exit 1
    }
    foreach ($p in $pins) {
        $dest = Join-Path $bundleDir $p.Name
        if (Test-Path -LiteralPath $dest) {
            $di = Get-Item -LiteralPath $dest -Force
            if ((Test-Reparse $di) -or $di.PSIsContainer) {
                Write-Host "REFUSED: bundle\$($p.Name) exists and is not a plain file"
                exit 1
            }
            $dh = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($di.Length -ne $p.Size -or $dh -ne $p.Sha) {
                Write-Host "REFUSED: bundle\$($p.Name) already exists with different bytes; refusing to overwrite"
                exit 1
            }
            $identical[$p.Name] = $true
        }
    }
}

# 3) Create the plain bundle folder when missing, then place each missing file via a temp file
#    in the same folder so a destination with different bytes can never be replaced.
if (-not (Test-Path -LiteralPath $bundleDir)) {
    try {
        [void](New-Item -ItemType Directory -Path $bundleDir -ErrorAction Stop)
    } catch {
        Write-Host "REFUSED: could not create bundle folder: $bundleDir"
        exit 1
    }
    $bundleItem = Get-Item -LiteralPath $bundleDir -Force
    if ((Test-Reparse $bundleItem) -or -not $bundleItem.PSIsContainer) {
        Write-Host "REFUSED: bundle path is not a plain folder"
        exit 1
    }
}

$placed = 0
foreach ($p in $pins) {
    if ($identical.ContainsKey($p.Name)) {
        continue
    }
    $dest = Join-Path $bundleDir $p.Name
    if (Test-Path -LiteralPath $dest) {
        Write-Host "REFUSED: bundle\$($p.Name) appeared while copying; refusing to overwrite"
        exit 1
    }
    $tmp = Join-Path $bundleDir ('.mbench-bundle-' + $PID + '-' + [Guid]::NewGuid().ToString('N'))
    try {
        [System.IO.File]::Copy($sources[$p.Name], $tmp, $false)
        $th = (Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash.ToLowerInvariant()
        $ti = Get-Item -LiteralPath $tmp -Force
        if ($ti.Length -ne $p.Size -or $th -ne $p.Sha) {
            throw "copied file does not match the pin"
        }
        if (Test-Path -LiteralPath $dest) {
            throw "destination appeared while copying"
        }
        [System.IO.File]::Move($tmp, $dest)
    } catch {
        if (Test-Path -LiteralPath $tmp) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        }
        Write-Host "REFUSED: could not place bundle\$($p.Name): $($_.Exception.Message)"
        exit 1
    }
    $placed++
}

# 4) Re-hash the final files in the bundle and compare them to the pins before reporting OK.
$hashes = New-Object System.Collections.Generic.List[string]
foreach ($p in $pins) {
    $dest = Join-Path $bundleDir $p.Name
    $di = Get-Item -LiteralPath $dest -Force -ErrorAction SilentlyContinue
    if (-not $di -or (Test-Reparse $di) -or $di.PSIsContainer) {
        Write-Host "REFUSED: final bundle file is missing or not a plain file: bundle\$($p.Name)"
        exit 1
    }
    if ($di.Length -ne $p.Size) {
        Write-Host "REFUSED: final bundle\$($p.Name) size is $($di.Length) bytes, expected $($p.Size)"
        exit 1
    }
    $h = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($h -ne $p.Sha) {
        Write-Host "REFUSED: final bundle\$($p.Name) SHA-256 is $h, expected $($p.Sha)"
        exit 1
    }
    $hashes.Add("$($p.Name) $h")
}
$line = $hashes -join ', '
Write-Host "OK: bundle ready at $bundleDir ($line)"
exit 0
