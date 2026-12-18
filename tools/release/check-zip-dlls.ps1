# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release check (A12): no .dll in a release zip except the ones on the explicit
# allow-list below. A test helper DLL (mbench_canary.dll, built by the workspace for the A#12
# DLL-planting test) or any other stray DLL in the zip fails the build.
#
#   check-zip-dlls.ps1 -ZipPath <file>
#
# Reads the zip's entry names only (nothing is extracted or run).
# Exit codes: 0 ok, 1 a DLL that is not allowed (or the zip could not be read), 2 usage.
param(
    [Parameter(Mandatory = $true)][string]$ZipPath
)
$ErrorActionPreference = 'Stop'

# Entry names (folder/file, forward slashes, as make-release.ps1 writes them) that may be a DLL.
# Since 0.1.1 the bundle sits under app\ (one-program layout, release-layout.ps1).
$DllAllow = @('MedusaBench/app/bundle/ViceHook.dll')
# Names that must never ship, whatever folder they are in (the exclude list).
$NeverShip = @('mbench_canary.dll')

if (-not (Test-Path -LiteralPath $ZipPath -PathType Leaf)) {
    Write-Host 'REFUSED: zip not found'
    exit 2
}
try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $ZipPath).ProviderPath)
} catch {
    Write-Host 'REFUSED: the zip could not be read'
    exit 1
}
$bad = New-Object System.Collections.Generic.List[string]
$odd = New-Object System.Collections.Generic.List[string]
try {
    foreach ($e in $zip.Entries) {
        $name = $e.FullName.Replace('\', '/')
        $leaf = ($name -split '/')[-1]
        # Windows drops a trailing dot or space and reads 'name:x' as a stream of 'name',
        # so such an entry could land as a DLL whatever its extension looks like: refuse it.
        if ($leaf.Contains(':') -or $leaf.EndsWith('.') -or $leaf.EndsWith(' ')) { $odd.Add($name); continue }
        $leaf = (($leaf -split ':')[0]).TrimEnd('. ')
        if ($NeverShip -contains $leaf.ToLowerInvariant()) { $bad.Add($name); continue }
        if ($leaf.ToLowerInvariant().EndsWith('.dll') -and ($DllAllow -cnotcontains $name)) { $bad.Add($name) }
    }
} finally {
    $zip.Dispose()
}
if ($odd.Count -gt 0) {
    Write-Host ("REFUSED: a file name in the zip ends in a dot or a space or holds a ':': " + (($odd | ForEach-Object { "'" + $_ + "'" }) -join ', '))
    exit 1
}
if ($bad.Count -gt 0) {
    Write-Host ("REFUSED: DLL not on the release allow-list: " + ($bad -join ', '))
    exit 1
}
Write-Host 'OK: no DLL outside the allow-list'
exit 0
