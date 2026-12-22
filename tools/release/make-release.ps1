# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release zip builder (R31 S2/S5).
#
#   tools\release\make-release.ps1 -Tag v0.1.0-rc1 [-TargetDir <dir>] [-OutputDir <dir>]
#       [-ViceHook <file>] [-Director <file>] [-PresentMon <file>] [-SkipBuild]
#       [-BundleDir <dir>] [-ZipName <name>] [-DryRun] [-Force]
#       [-ManifestOutFile <json>] [-MinVersion <v>] [-Summary <text>] [-LocalCandidate]
#
# Assembles the one-program release layout described in docs\DEVELOPMENT.md ("Release zip layout";
# tools\release\release-layout.ps1 holds the mapping and the layout check):
#   MedusaBench\                    (top-level folder inside the zip)
#     MedusaBench.exe               (the built mbench-launcher.exe under its release name)
#     README.txt                    (start MedusaBench.exe; where the licences and docs are)
#     app\                          (everything below, unchanged inside)
#   MedusaBench\app\
#     mbench.exe, mbench-fetch.exe
#     bundle\ViceHook.dll, bundle\lbench-director.asi, bundle\PresentMon-2.6.1-x64.exe
#     packs\                        (only what packs\ship-list.txt names: the packs the launcher
#                                    can start and the pack data licence; tools\release\ship-packs.ps1)
#     crates\mbench-runtime\profiles\*.json
#     tools\run-test.ps1
#     README.md LICENSE NOTICE THIRD-PARTY-LICENSES.md CHANGELOG.md DEPENDENCIES.md docs\METHOD.md
#     licenses\                     (licence texts of the bundled tools and of the projects scene pack
#                                    positions come from, from tools\release\notices
#                                    and director\LICENSE; a missing one refuses the build)
#     licenses\crates\<name>-<ver>\  (licence files of every linked Rust crate, one folder per crate,
#                                    from tools\release\collect-crate-licenses.ps1; a crate without
#                                    a licence file or a missing registry source refuses the build)
#
# The three exes are scanned for the Windows user name and user profile path (plain and UTF-16);
# a hit refuses the build. tools\release\build-release.ps1 remaps build paths so a normal build passes.
#
# Output: <OutputDir>\<ZipName> (default MedusaBench-<tag without v>-windows.zip, e.g.
# MedusaBench-0.1.0-windows.zip; docs\RELEASE-CHECKLIST.md "Release naming") and <OutputDir>\SHA256SUMS
# written beside the zip, outside the staged release folder (<sha256> *<zip name>).
# The tag must match the workspace version in Cargo.toml (suffix allowed, e.g. v0.1.0-rc1),
# and CHANGELOG.md must have a "## <tag without v>" entry.
# -LocalCandidate: a local test build that is never published. The tag must end in ".local"
# (e.g. v0.1.0-rc.local) and needs no CHANGELOG entry; the zip name must hold ".local".
# make-manifest.ps1 refuses such a zip and tag. Without -LocalCandidate a ".local" tag is refused.
#
# The zip is reproducible: entries in ordinal path order, every entry time = the commit time of
# HEAD (git log -1 --format=%ct, written as UTC), no directory entries. With build-release.ps1
# (linker /Brepro) two builds of the same commit at the same path give byte-identical zips when
# run under the same PowerShell edition (Windows PowerShell 5.1 and PowerShell 7 ship different
# deflate code).
#
# Without -SkipBuild the script runs tools\release\build-release.ps1 first (cargo build --release
# --locked -j 4 -p mbench -p mbench-ui, then make-bundle.ps1 with the pinned bundle sources).
# The build sets MBENCH_BUILD_TAG to -Tag (a different preset value is refused), and
# mbench-fetch.exe / mbench-launcher.exe must hold that tag (checked with -SkipBuild too).
# -SkipBuild uses the exes and bundle already present in -TargetDir / -BundleDir and runs no cargo.
# -DryRun verifies every input (exes, bundle pins, packs, docs) and prints the planned file list
# without writing the zip or SHA256SUMS.
# Nothing is uploaded or published. Releases are built from the tagged commit with this script: by
# .github\workflows\release-draft.yml, and until that job's settings are complete by the maintainer
# on their own PC (docs\RELEASE-CHECKLIST.md).
#
# Exit codes: 0 ok, 1 refused or failed, 2 usage.
param(
    [Parameter(Mandatory = $true)][string]$Tag,
    [string]$TargetDir,
    [string]$OutputDir,
    [string]$ViceHook,
    [string]$Director,
    [string]$PresentMon,
    [string]$BundleDir,
    [string]$ZipName,
    [switch]$SkipBuild,
    [switch]$DryRun,
    [switch]$Force,
    [string]$ManifestOutFile,
    [string]$MinVersion,
    [string]$Summary,
    [switch]$LocalCandidate
)
$ErrorActionPreference = 'Stop'

$script:stageParent = $null
function Refuse([string]$message) {
    Write-Host "REFUSED: $message"
    if ($script:stageParent -and (Test-Path -LiteralPath $script:stageParent)) {
        Remove-Item -LiteralPath $script:stageParent -Recurse -Force -ErrorAction SilentlyContinue
    }
    exit 1
}

function Usage([string]$message) {
    Write-Host "USAGE: $message"
    Write-Host "  make-release.ps1 -Tag vX.Y.Z[-suffix] [-TargetDir <dir>] [-OutputDir <dir>] [-SkipBuild] [-DryRun]"
    exit 2
}

function Resolve-Full([string]$p, [string]$base) {
    if (-not [System.IO.Path]::IsPathRooted($p)) { $p = Join-Path $base $p }
    return [System.IO.Path]::GetFullPath($p)
}

function Test-Reparse([System.IO.FileSystemInfo]$item) {
    return (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
}

function Get-PlainFile([string]$path, [string]$label) {
    $item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
    if (-not $item) { Refuse "$label not found: $path" }
    if ((Test-Reparse $item) -or $item.PSIsContainer) { Refuse "$label is not a plain file: $path" }
    return $item
}

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$cwd = (Get-Location).ProviderPath

# A release never carries a developer's own install path (MBENCH_DEV_MAIN_ROOT is compiled into the
# programs when set). Refused for -SkipBuild too: the exes on disk may have been built with it.
if ($env:MBENCH_DEV_MAIN_ROOT) {
    Refuse 'MBENCH_DEV_MAIN_ROOT is set. Release builds must not compile in a developer install path; clear it for this shell (Remove-Item Env:MBENCH_DEV_MAIN_ROOT), rebuild and run again.'
}

# --- 1) Tag, workspace version and CHANGELOG entry -------------------------------------------
if ($Tag -notmatch '^v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') {
    Usage "Tag must look like v0.1.0 or v0.1.0-rc1 (got '$Tag')"
}
$tagNoV = $Tag.Substring(1)
$tagBase = $tagNoV.Split('-')[0]

$cargoPath = Join-Path $repo 'Cargo.toml'
$cargoItem = Get-PlainFile $cargoPath 'Cargo.toml'
$cargoVer = $null
$inWorkspace = $false
foreach ($line in [System.IO.File]::ReadAllLines($cargoItem.FullName)) {
    if ($line -match '^\s*\[(.+)\]\s*$') {
        $inWorkspace = ($Matches[1] -eq 'workspace.package')
    } elseif ($inWorkspace -and $line -match '^\s*version\s*=\s*"([^"]+)"\s*$') {
        $cargoVer = $Matches[1]
        break
    }
}
if (-not $cargoVer) { Refuse 'Cargo.toml has no [workspace.package] version' }
if ($tagBase -ne $cargoVer) {
    Refuse "tag $Tag does not match workspace version $cargoVer (v + Cargo.toml version, optional suffix)"
}

$isLocalTag = $Tag.EndsWith('.local', [System.StringComparison]::OrdinalIgnoreCase)
if ($LocalCandidate -and -not $isLocalTag) { Refuse "-LocalCandidate needs a tag ending in '.local' (got $Tag)" }
if ($isLocalTag -and -not $LocalCandidate) { Refuse "tag $Tag ends in '.local': local candidates are built only with -LocalCandidate" }

$changelogPath = Join-Path $repo 'CHANGELOG.md'
$changelogItem = Get-PlainFile $changelogPath 'CHANGELOG.md'
$changelog = [System.IO.File]::ReadAllText($changelogItem.FullName)
if ($LocalCandidate) {
    Write-Host "LOCAL CANDIDATE: $Tag (no CHANGELOG entry needed; never to be published)"
} elseif ($changelog -notmatch ('(?m)^##\s+' + [regex]::Escape($tagNoV) + '(\s|$)')) {
    Refuse "CHANGELOG.md has no '## $tagNoV' entry for tag $Tag"
}

# The exes must carry -Tag as their compiled build tag (MBENCH_BUILD_TAG, read by build.rs).
# CI sets it from the tag; a local build without it would compile the build.rs default, so the zip
# name and the version the launcher shows / the update check compares would disagree.
if ($env:MBENCH_BUILD_TAG -and ($env:MBENCH_BUILD_TAG -cne $Tag)) {
    Refuse "MBENCH_BUILD_TAG is '$($env:MBENCH_BUILD_TAG)' but -Tag is $Tag (unset it or make them equal)"
}

if (-not $ZipName) { $ZipName = "MedusaBench-$tagNoV-windows.zip" }
if ($ZipName -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*\.zip$') {
    Refuse 'ZipName must be a plain ASCII name ending in .zip'
}
if ($LocalCandidate -and -not $ZipName.Contains('.local')) { Refuse "a -LocalCandidate zip name must hold '.local' (got $ZipName)" }
if (-not $LocalCandidate -and $ZipName.Contains('.local')) { Refuse "ZipName holds '.local', which marks local candidates (use -LocalCandidate)" }

if (-not $TargetDir) { $TargetDir = Join-Path (Join-Path $repo 'target') 'release' }
$TargetDir = Resolve-Full $TargetDir $cwd
if (-not $OutputDir) { $OutputDir = Join-Path $repo 'dist' }
$OutputDir = Resolve-Full $OutputDir $cwd

if (-not $OutputDir -or ($OutputDir -match '^\\\\')) { Refuse 'OutputDir must be a local path' }
if (-not $TargetDir -or ($TargetDir -match '^\\\\')) { Refuse 'TargetDir must be a local path' }

if (-not $SkipBuild -and $BundleDir) {
    Usage '-BundleDir is only used with -SkipBuild'
}
if ($SkipBuild -and -not (Test-Path -LiteralPath $TargetDir -PathType Container)) {
    Refuse "TargetDir not found: $TargetDir"
}
if (-not $SkipBuild -and -not (Test-Path -LiteralPath $TargetDir -PathType Container)) {
    if ($DryRun) { Refuse "TargetDir not found: $TargetDir (build first or pass -TargetDir)" }
}

$bundlePath = if ($BundleDir) { Resolve-Full $BundleDir $cwd } else { Join-Path $TargetDir 'bundle' }

# --- 2) Build + bundle (unless -SkipBuild) ----------------------------------------------------
if (-not $SkipBuild) {
    $buildScript = Join-Path $PSScriptRoot 'build-release.ps1'
    $buildArgs = @{ TargetDir = $TargetDir }
    if ($ViceHook) { $buildArgs.ViceHook = $ViceHook }
    if ($Director) { $buildArgs.Director = $Director }
    if ($PresentMon) { $buildArgs.PresentMon = $PresentMon }
    $env:MBENCH_BUILD_TAG = $Tag
    & $buildScript @buildArgs
    if ($LASTEXITCODE -ne 0) { Refuse "build-release.ps1 failed (exit $LASTEXITCODE)" }
}

# --- 3) Verify the three release exes ---------------------------------------------------------
# The release ships mbench.exe, mbench-launcher.exe (as MedusaBench.exe at the top) and
# mbench-fetch.exe (both under app\). Test helpers (mbench-sleeper.exe etc.) are never copied.
$exeNames = @('mbench.exe', 'mbench-launcher.exe', 'mbench-fetch.exe')
foreach ($exe in $exeNames) {
    $p = Join-Path $TargetDir $exe
    $item = Get-PlainFile $p "release exe $exe"
    if ($item.Length -lt 2) { Refuse "release exe $exe is empty" }
    $bytes = [System.IO.File]::ReadAllBytes($item.FullName)
    if ($bytes.Length -lt 2 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
        Refuse "release exe $exe does not start with MZ"
    }
}

# --- 3a) The compiled build tag equals -Tag ---------------------------------------------------
# mbench-fetch.exe (update check) and mbench-launcher.exe (About line) compile MBENCH_BUILD_TAG in.
# Catches -SkipBuild with exes built for another tag or with the build.rs default. String
# literals are packed without separators (the fetch exe holds the tag directly followed by the
# package version; the launcher holds it inside "(...)"), so the tag counts only when it is
# followed by the package version or by a character that cannot continue a tag (not a letter,
# digit, '.', '+' or '-'). A plain substring test let the build.rs default vX.Y.Z-rc1 pass
# for the release tag vX.Y.Z.
function Test-HoldsBuildTag([string]$Text, [string]$TagText, [string]$PkgVersion) {
    $at = $Text.IndexOf($TagText, [System.StringComparison]::Ordinal)
    while ($at -ge 0) {
        $next = $at + $TagText.Length
        if ($next -ge $Text.Length) { return $true }
        $c = $Text[$next]
        if (-not ([char]::IsLetterOrDigit($c) -or $c -eq '.' -or $c -eq '+' -or $c -eq '-')) { return $true }
        if ([string]::CompareOrdinal($Text, $next, $PkgVersion, 0, $PkgVersion.Length) -eq 0) { return $true }
        $at = $Text.IndexOf($TagText, $at + 1, [System.StringComparison]::Ordinal)
    }
    return $false
}
$latin1 = [System.Text.Encoding]::GetEncoding(28591)
foreach ($exe in @('mbench-fetch.exe', 'mbench-launcher.exe')) {
    $text = $latin1.GetString([System.IO.File]::ReadAllBytes((Join-Path $TargetDir $exe)))
    if (-not (Test-HoldsBuildTag $text $Tag $cargoVer)) {
        Refuse "$exe was not built with build tag $Tag (set MBENCH_BUILD_TAG=$Tag and rebuild, or run without -SkipBuild)"
    }
}

# --- 3b) No user name or profile path in the exes -------------------------------------------
# build-release.ps1 remaps the cargo registry, toolchain and checkout paths. An exe built without
# it (plain cargo build, or -SkipBuild with old exes) holds the profile path and is refused here.
$profileDir = [Environment]::GetFolderPath('UserProfile')
if (-not $profileDir) { $profileDir = $env:USERPROFILE }
$userName = [Environment]::UserName
if (-not $profileDir -or -not $userName) { Refuse 'could not read the Windows user name and profile folder for the path scan' }
$needles = New-Object System.Collections.Generic.List[object]
$profileFull = [System.IO.Path]::GetFullPath($profileDir).TrimEnd('\')
foreach ($n in @($profileFull, $profileFull.Replace('\', '/'), $profileFull.Replace('\', '\\'))) {
    $needles.Add([pscustomobject]@{ Kind = 'user profile path'; Text = $n.ToLowerInvariant() })
}
# A short user name could match unrelated bytes, so names under 4 characters are only matched
# as a path segment.
if ($userName.Length -ge 4) {
    $needles.Add([pscustomobject]@{ Kind = 'user name'; Text = $userName.ToLowerInvariant() })
} else {
    foreach ($n in @("\$userName\", "/$userName/", "\\$userName\\")) {
        $needles.Add([pscustomobject]@{ Kind = 'user name'; Text = $n.ToLowerInvariant() })
    }
}
$latin1 = [System.Text.Encoding]::GetEncoding(28591)
foreach ($exe in $exeNames) {
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path $TargetDir $exe))
    $views = @(
        $latin1.GetString($bytes).ToLowerInvariant(),
        [System.Text.Encoding]::Unicode.GetString($bytes).ToLowerInvariant(),
        [System.Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1).ToLowerInvariant()
    )
    foreach ($nd in $needles) {
        $hits = 0
        foreach ($v in $views) {
            $at = $v.IndexOf($nd.Text, [System.StringComparison]::Ordinal)
            while ($at -ge 0) { $hits++; $at = $v.IndexOf($nd.Text, $at + 1, [System.StringComparison]::Ordinal) }
        }
        if ($hits -gt 0) {
            Refuse "$exe contains the Windows $($nd.Kind) ($hits time(s)). Build it with tools\release\build-release.ps1 (run make-release.ps1 without -SkipBuild), which remaps build paths."
        }
    }
}
Write-Host "OK: no user name or profile path in $($exeNames -join ', ')"

# --- 4) Verify the pinned bundle (same pins as make-bundle.ps1 and pin.rs) --------------------
$pins = @(
    @{ Name = 'ViceHook.dll'; Size = [int64]1039872; Sha = '8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c' },
    @{ Name = 'lbench-director.asi'; Size = [int64]178688; Sha = '2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69' },
    @{ Name = 'PresentMon-2.6.1-x64.exe'; Size = [int64]980320; Sha = '809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a' }
)
if (-not (Test-Path -LiteralPath $bundlePath -PathType Container)) {
    Refuse "bundle folder not found: $bundlePath (run make-bundle.ps1 or pass -ViceHook/-Director/-PresentMon)"
}
$bundleItem = Get-Item -LiteralPath $bundlePath -Force
if ((Test-Reparse $bundleItem) -or -not $bundleItem.PSIsContainer) { Refuse 'bundle folder is not a plain folder' }
foreach ($p in $pins) {
    $bp = Join-Path $bundlePath $p.Name
    $bi = Get-PlainFile $bp "bundle\$($p.Name)"
    if ($bi.Length -ne $p.Size) {
        Refuse "bundle\$($p.Name) size is $($bi.Length) bytes, expected $($p.Size) (not the pinned build)"
    }
    $h = (Get-FileHash -LiteralPath $bp -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($h -ne $p.Sha) {
        Refuse "bundle\$($p.Name) SHA-256 is $h, expected $($p.Sha) (not the pinned build)"
    }
}

# --- 5) Collect the release file list ---------------------------------------------------------
$entries = New-Object System.Collections.Generic.List[object]
foreach ($exe in $exeNames) {
    $entries.Add([pscustomobject]@{ Rel = $exe; Src = (Join-Path $TargetDir $exe) })
}
foreach ($p in $pins) {
    $entries.Add([pscustomobject]@{ Rel = "bundle/$($p.Name)"; Src = (Join-Path $bundlePath $p.Name) })
}

$staticFiles = @('README.md', 'LICENSE', 'NOTICE', 'THIRD-PARTY-LICENSES.md', 'CHANGELOG.md', 'DEPENDENCIES.md', 'docs/METHOD.md')
foreach ($rel in $staticFiles) {
    $src = Join-Path $repo ($rel.Replace('/', '\'))
    [void](Get-PlainFile $src $rel)
    $entries.Add([pscustomobject]@{ Rel = $rel; Src = $src })
}

# Licence texts of the bundled tools (THIRD-PARTY-LICENSES.md section 1) and of the projects scene
# pack positions come from (section 2). Each file must exist and
# hold its copyright line; a missing or changed file refuses the build.
$notices = @(
    @{ Rel = 'licenses/ViceHook-LICENSE.txt'; Src = 'tools/release/notices/ViceHook-LICENSE.txt'; Must = 'Copyright (c) 2026 Ethan Aldrich' },
    @{ Rel = 'licenses/MinHook-LICENSE.txt'; Src = 'tools/release/notices/MinHook-LICENSE.txt'; Must = 'Copyright (C) 2009-2017 Tsuda Kageyu.' },
    @{ Rel = 'licenses/NativeDB-CC-BY-4.0.txt'; Src = 'tools/release/notices/NativeDB-CC-BY-4.0.txt'; Must = 'Attribution 4.0 International' },
    @{ Rel = 'licenses/PresentMon-LICENSE.txt'; Src = 'tools/release/notices/PresentMon-LICENSE.txt'; Must = 'Copyright (C) 2017-2024 Intel Corporation' },
    @{ Rel = 'licenses/PresentMon-THIRD_PARTY.txt'; Src = 'tools/release/notices/PresentMon-THIRD_PARTY.txt'; Must = 'Notice from ADL interface' },
    @{ Rel = 'licenses/VIrage-LICENSE.txt'; Src = 'tools/release/notices/VIrage-LICENSE.txt'; Must = 'Copyright (c) 2026 The VIrage Team' },
    @{ Rel = 'licenses/VISE-LICENSE.txt'; Src = 'tools/release/notices/VISE-LICENSE.txt'; Must = 'Copyright (c) 2026 letilav0' },
    @{ Rel = 'licenses/Director-LICENSE.txt'; Src = 'director/LICENSE'; Must = 'Copyright (c) 2026 Medusa Bench contributors' }
)
foreach ($n in $notices) {
    $src = Join-Path $repo ($n.Src.Replace('/', '\'))
    $item = Get-Item -LiteralPath $src -Force -ErrorAction SilentlyContinue
    if (-not $item) { Refuse "licence notice missing: $($n.Src) (needed as $($n.Rel) in the zip)" }
    [void](Get-PlainFile $src $n.Src)
    $text = [System.IO.File]::ReadAllText($src)
    if (-not $text.Contains($n.Must)) { Refuse "licence notice $($n.Src) does not hold '$($n.Must)'" }
    $entries.Add([pscustomobject]@{ Rel = $n.Rel; Src = $src })
}

# Licence files of the linked Rust crates (THIRD-PARTY-LICENSES.md section 3), one folder per crate.
$script:stageParent = Join-Path ([System.IO.Path]::GetTempPath()) ('mbench-release-' + $PID + '-' + [Guid]::NewGuid().ToString('N'))
$crateLicDir = Join-Path $script:stageParent 'crate-licenses'
& (Join-Path $PSScriptRoot 'collect-crate-licenses.ps1') -OutDir $crateLicDir
if ($LASTEXITCODE -ne 0) { Refuse "collect-crate-licenses.ps1 failed (exit $LASTEXITCODE)" }
$crateLicRoot = [System.IO.Path]::GetFullPath($crateLicDir).TrimEnd('\')
foreach ($f in (Get-ChildItem -LiteralPath $crateLicRoot -Recurse -File -Force)) {
    $rel = $f.FullName.Substring($crateLicRoot.Length + 1).Replace('\', '/')
    $entries.Add([pscustomobject]@{ Rel = "licenses/crates/$rel"; Src = $f.FullName })
}

$profilesDir = Join-Path $repo 'crates\mbench-runtime\profiles'
if (-not (Test-Path -LiteralPath $profilesDir -PathType Container)) { Refuse 'crates\mbench-runtime\profiles not found' }
$profiles = @(Get-ChildItem -LiteralPath $profilesDir -File -Force | Where-Object { $_.Extension -ieq '.json' })
if ($profiles.Count -eq 0) { Refuse 'no runtime profile JSON files found' }
foreach ($f in ($profiles | Sort-Object Name)) {
    if (Test-Reparse $f) { Refuse "runtime profile is a link: $($f.Name)" }
    $entries.Add([pscustomobject]@{ Rel = "crates/mbench-runtime/profiles/$($f.Name)"; Src = $f.FullName })
}

$staticTools = @('tools/run-test.ps1')
foreach ($rel in $staticTools) {
    $src = Join-Path $repo ($rel.Replace('/', '\'))
    [void](Get-PlainFile $src $rel)
    $entries.Add([pscustomobject]@{ Rel = $rel; Src = $src })
}

$packsDir = Join-Path $repo 'packs'
if (-not (Test-Path -LiteralPath $packsDir -PathType Container)) { Refuse 'packs folder not found' }
$packRoot = (Resolve-Path -LiteralPath $packsDir).ProviderPath.TrimEnd('\')
# 0.1.1: only the entries packs\ship-list.txt names (ordinal order; a bad list or a link refuses).
. (Join-Path $PSScriptRoot 'ship-packs.ps1')
try { $packArr = Get-ShipPackFiles -PacksRoot $packRoot } catch { Refuse $_.Exception.Message }
foreach ($rel in $packArr) {
    $entries.Add([pscustomobject]@{ Rel = "packs/$rel"; Src = (Join-Path $packRoot ($rel.Replace('/', '\'))) })
}
if ($packArr.Count -eq 0) { Refuse 'no pack files found under packs\' }

# One-program layout (0.1.1): the launcher at the top as MedusaBench.exe, README.txt beside it,
# everything else under app\ (release-layout.ps1). The flat paths above map one to one.
. (Join-Path $PSScriptRoot 'release-layout.ps1')
foreach ($e in $entries) { $e.Rel = Get-ReleaseZipRel $e.Rel }
$entries.Add([pscustomobject]@{ Rel = $script:ReleaseReadmeName; Src = $null; Text = (Get-ReleaseReadmeText) })
$layoutError = Test-ReleaseLayout @($entries | ForEach-Object { $_.Rel })
if ($layoutError) { Refuse "release layout: $layoutError" }

# Sort by relative path (ordinal), keeping exes/docs/packs in a stable order.
$sorted = @($entries | Sort-Object -Property @{ Expression = { $_.Rel }; Ascending = $true })
# Sort-Object is culture/case-insensitive on strings; do a final ordinal insertion sort on Rel.
$list = New-Object System.Collections.Generic.List[object]
foreach ($e in $sorted) {
    $idx = $list.Count
    while ($idx -gt 0 -and [System.StringComparer]::Ordinal.Compare($list[$idx - 1].Rel, $e.Rel) -gt 0) { $idx-- }
    $list.Insert($idx, $e)
}

# A12: no DLL in the file list except the allow-list (check-zip-dlls.ps1 checks the zip again).
foreach ($e in $list) {
    $leaf = ($e.Rel -split '/')[-1]
    # Windows drops a trailing dot or space and reads 'name:x' as a stream of 'name': refuse such names.
    if ($leaf.Contains(':') -or $leaf.EndsWith('.') -or $leaf.EndsWith(' ')) { Refuse "a file name in the release list ends in a dot or a space or holds a ':': '$($e.Rel)'" }
    $leaf = (($leaf -split ':')[0]).TrimEnd('. ').ToLowerInvariant()
    if ($leaf -eq 'mbench_canary.dll') { Refuse "a test helper DLL is in the release list: $($e.Rel)" }
    if ($leaf.EndsWith('.dll') -and ($e.Rel -cne 'app/bundle/ViceHook.dll')) { Refuse "a DLL that is not on the release allow-list is in the release list: $($e.Rel)" }
}

$zipPath = Join-Path $OutputDir $ZipName
$sumsPath = Join-Path $OutputDir 'SHA256SUMS'

if ($DryRun) {
    Write-Host "DRY RUN: $($list.Count) files for $Tag"
    foreach ($e in $list) { Write-Host ("  MedusaBench/" + $e.Rel) }
    Write-Host "DRY RUN: would write $zipPath"
    Write-Host "DRY RUN: would write $sumsPath"
    Write-Host "OK: dry run passed (no files written)"
    Remove-Item -LiteralPath $script:stageParent -Recurse -Force -ErrorAction SilentlyContinue
    exit 0
}

# --- 6) Zip the release folder ----------------------------------------------
if (-not (Test-Path -LiteralPath $OutputDir -PathType Container)) {
    try { [void](New-Item -ItemType Directory -Path $OutputDir -ErrorAction Stop) }
    catch { Refuse "could not create OutputDir: $OutputDir" }
}
$outItem = Get-Item -LiteralPath $OutputDir -Force
if ((Test-Reparse $outItem) -or -not $outItem.PSIsContainer) { Refuse 'OutputDir is not a plain folder' }
foreach ($p in @($zipPath, $sumsPath)) {
    if (Test-Path -LiteralPath $p) {
        if (-not $Force) { Refuse "output file exists: $p (pass -Force to replace it)" }
        $oi = Get-Item -LiteralPath $p -Force
        if ((Test-Reparse $oi) -or $oi.PSIsContainer) { Refuse "output path is not a plain file: $p" }
        Remove-Item -LiteralPath $p -Force
    }
}

# Reproducible zip: entries written in the ordinal order of $list under MedusaBench/, each with the
# commit time of HEAD as its time (UTC wall clock, so the machine's time zone does not matter).
$ct = & git -C $repo log -1 --format=%ct 2>$null
if ($LASTEXITCODE -ne 0 -or "$ct" -notmatch '^\s*\d+\s*$') { Refuse 'could not read the commit time of HEAD (git log -1 --format=%ct); make-release needs a git checkout' }
$entryTime = [DateTimeOffset]::FromUnixTimeSeconds([int64]("$ct".Trim()))
$utf8 = New-Object System.Text.UTF8Encoding($false)
$zipStream = $null
$archive = $null
try {
    Add-Type -AssemblyName System.IO.Compression
    $zipStream = [System.IO.File]::Open($zipPath, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::ReadWrite)
    $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    foreach ($e in $list) {
        $entry = $archive.CreateEntry('MedusaBench/' + $e.Rel, [System.IO.Compression.CompressionLevel]::Optimal)
        $entry.LastWriteTime = $entryTime
        $bytes = if ($e.PSObject.Properties.Match('Text').Count -gt 0) { $utf8.GetBytes($e.Text) } else { [System.IO.File]::ReadAllBytes($e.Src) }
        $es = $entry.Open()
        try { $es.Write($bytes, 0, $bytes.Length) } finally { $es.Dispose() }
    }
    $archive.Dispose()
    $archive = $null
    $zipStream.Dispose()
    $zipStream = $null
} catch {
    if ($archive) { $archive.Dispose() }
    if ($zipStream) { $zipStream.Dispose() }
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force -ErrorAction SilentlyContinue }
    Refuse "could not build release zip: $($_.Exception.Message)"
}
Remove-Item -LiteralPath $script:stageParent -Recurse -Force -ErrorAction SilentlyContinue
$script:stageParent = $null

# A12: the built zip holds no DLL outside the allow-list (a stray DLL fails the build).
& (Join-Path $PSScriptRoot 'check-zip-dlls.ps1') -ZipPath $zipPath
if ($LASTEXITCODE -ne 0) {
    Remove-Item -LiteralPath $zipPath -Force -ErrorAction SilentlyContinue
    Refuse 'the release zip holds a DLL that is not on the allow-list (see the line above); zip removed'
}

$zipItem = Get-PlainFile $zipPath 'release zip'
$zipSize = $zipItem.Length
if ($zipSize -lt 1 -or $zipSize -gt (256 * 1024 * 1024)) { Refuse "release zip size is $zipSize bytes" }
$zipHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText($sumsPath, "$zipHash *$ZipName`n", $utf8)

Write-Host "OK: wrote $zipPath ($zipSize bytes, $($list.Count) files)"
Write-Host "OK: wrote $sumsPath"
Write-Host "zip: $ZipName"
Write-Host "zip_size: $zipSize"
Write-Host "zip_sha256: $zipHash"
Write-Host "manifest inputs: -Version $tagNoV -BuildTag $Tag"

if ($ManifestOutFile) {
    $manifestFull = Resolve-Full $ManifestOutFile $cwd
    $makeManifest = Join-Path $PSScriptRoot 'make-manifest.ps1'
    $mArgs = @{
        ZipPath  = $zipPath
        Version  = $tagNoV
        BuildTag = $Tag
        OutFile  = $manifestFull
        SumsFile = $sumsPath
        Force    = $true
    }
    if ($MinVersion) { $mArgs.MinVersion = $MinVersion }
    if ($Summary) { $mArgs.Summary = $Summary }
    & $makeManifest @mArgs
    if ($LASTEXITCODE -ne 0) { Refuse "make-manifest.ps1 failed (exit $LASTEXITCODE)" }
}
exit 0
