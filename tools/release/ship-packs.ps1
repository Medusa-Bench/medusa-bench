# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release: which files under packs\ the release zip ships (0.1.1).
#
#   . tools\release\ship-packs.ps1; Get-ShipPackFiles -PacksRoot <repo>\packs
#
# Dot-sourced by make-release.ps1. Reads <PacksRoot>\ship-list.txt (one entry per line: a pack
# folder the launcher can start, or a plain file directly under packs\; blank lines and lines
# starting with # are ignored) and returns the relative paths ('v02/pack.toml', 'LICENSE', ...)
# of every file of the listed entries, in ordinal order. Nothing else under packs\ ships (test,
# lab and older packs, the vocabulary files built into mbench.exe, the list itself).
# Throws (make-release refuses the build) when the list is missing, empty, names something that
# is not a plain name, names a missing entry, a link, or a folder without pack.toml, or when any
# file of a listed entry is a link.

function Get-ShipPackFiles([string]$PacksRoot) {
    $root = (Resolve-Path -LiteralPath $PacksRoot -ErrorAction Stop).ProviderPath.TrimEnd('\')
    $listPath = Join-Path $root 'ship-list.txt'
    $listItem = Get-Item -LiteralPath $listPath -Force -ErrorAction SilentlyContinue
    if (-not $listItem -or $listItem.PSIsContainer -or (($listItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw "packs\ship-list.txt is missing or not a plain file"
    }
    $names = New-Object 'System.Collections.Generic.List[string]'
    foreach ($line in [System.IO.File]::ReadAllLines($listPath)) {
        $name = $line.Trim()
        if ($name -eq '' -or $name.StartsWith('#')) { continue }
        if ($name -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$') { throw "packs\ship-list.txt: not a plain name: $name" }
        if ($names.Contains($name)) { throw "packs\ship-list.txt lists $name twice" }
        $item = Get-Item -LiteralPath (Join-Path $root $name) -Force -ErrorAction SilentlyContinue
        if (-not $item) { throw "packs\ship-list.txt names a missing entry: $name" }
        if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { throw "packs\ship-list.txt names a link: $name" }
        if ($item.PSIsContainer -and -not (Test-Path -LiteralPath (Join-Path $item.FullName 'pack.toml') -PathType Leaf)) {
            throw "packs\ship-list.txt names a folder without pack.toml: $name"
        }
        $names.Add($name)
    }
    if ($names.Count -eq 0) { throw "packs\ship-list.txt lists nothing" }
    $files = New-Object 'System.Collections.Generic.List[string]'
    foreach ($name in $names) {
        $item = Get-Item -LiteralPath (Join-Path $root $name) -Force
        if (-not $item.PSIsContainer) { $files.Add($name); continue }
        foreach ($f in (Get-ChildItem -LiteralPath $item.FullName -Recurse -Force)) {
            if (($f.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { throw "a packs file is a link: $($f.FullName)" }
            if ($f.PSIsContainer) { continue }
            $files.Add(($name + '\' + $f.FullName.Substring($item.FullName.Length + 1)).Replace('\', '/'))
        }
    }
    $arr = $files.ToArray()
    [Array]::Sort($arr, [System.StringComparer]::Ordinal)
    return ,$arr
}
