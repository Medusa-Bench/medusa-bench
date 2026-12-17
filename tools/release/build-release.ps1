# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench dev/release build (F9/RB4): build the workspace binaries, then create the
# bundle folder beside mbench.exe so the setup wizard can install the pinned tools in one click.
#
#   tools\release\build-release.ps1 [-TargetDir <dir>] [-ViceHook <file>] [-Director <file>] [-PresentMon <file>]
#
# Runs: cargo build --release --locked -j 4 -p mbench -p mbench-ui
#   with --remap-path-prefix for the user profile, CARGO_HOME, RUSTUP_HOME and the checkout, so the
#   exes carry no user name or machine path from the cargo registry (passed through a temporary
#   cargo --config file; the flags add to .cargo\config.toml, so crt-static stays on). The paths are
#   read from this machine at run time; none is hard-coded.
#   The same config adds -C link-arg=/Brepro (deterministic MSVC link: the PE time stamp, debug
#   directory time stamps and PDB GUID become content hashes), so two builds of one commit at the
#   same path give byte-identical exes. Release builds only; .cargo\config.toml, developer builds
#   and tests are unchanged.
# then: tools\release\make-bundle.ps1 with the same arguments (sources also fall back to
# MBENCH_BUNDLE_VICEHOOK / MBENCH_BUNDLE_DIRECTOR / MBENCH_BUNDLE_PRESENTMON).
# Exit codes: 0 ok, 1 build or bundle failure, 2 usage.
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

# Build-path remapping. Later entries win in rustc, so the most specific prefixes come last.
function ConvertTo-TomlString([string]$s) {
    return '"' + $s.Replace('\', '\\').Replace('"', '\"') + '"'
}
$profileDir = [Environment]::GetFolderPath('UserProfile')
if (-not $profileDir) { $profileDir = $env:USERPROFILE }
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } elseif ($profileDir) { Join-Path $profileDir '.cargo' } else { $null }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } elseif ($profileDir) { Join-Path $profileDir '.rustup' } else { $null }
$remaps = New-Object System.Collections.Generic.List[string]
foreach ($pair in @(@($profileDir, '/user'), @($cargoHome, '/cargo'), @($rustupHome, '/rustup'), @($repo, '/mbench'))) {
    if (-not $pair[0]) { continue }
    $from = [System.IO.Path]::GetFullPath($pair[0]).TrimEnd('\')
    $remaps.Add((ConvertTo-TomlString ("--remap-path-prefix=$from=" + $pair[1])))
}
$remapConfig = Join-Path ([System.IO.Path]::GetTempPath()) ('mbench-remap-' + $PID + '-' + [Guid]::NewGuid().ToString('N') + '.toml')
$utf8 = New-Object System.Text.UTF8Encoding($false)
$remaps.Add((ConvertTo-TomlString '-Clink-arg=/Brepro'))
$toml = "[target.x86_64-pc-windows-msvc]`nrustflags = [" + ($remaps -join ', ') + "]`n"
[System.IO.File]::WriteAllText($remapConfig, $toml, $utf8)

# A release never carries a developer's own install path: MBENCH_DEV_MAIN_ROOT is compiled into the
# programs when it is set (option_env!), so a release build refuses to start with it.
if ($env:MBENCH_DEV_MAIN_ROOT) {
    Write-Host 'REFUSED: MBENCH_DEV_MAIN_ROOT is set. Release builds must not compile in a developer install path; clear it for this shell (Remove-Item Env:MBENCH_DEV_MAIN_ROOT) and run again.'
    exit 1
}
$env:CARGO_INCREMENTAL = '0'
Push-Location -LiteralPath $repo
try {
    & cargo build --release --locked -j 4 --config $remapConfig -p mbench -p mbench-ui
    $code = $LASTEXITCODE
} finally {
    Pop-Location
    Remove-Item -LiteralPath $remapConfig -Force -ErrorAction SilentlyContinue
}
if ($code -ne 0) {
    Write-Host "FAILED: cargo build exited with $code"
    exit 1
}

$make = Join-Path $PSScriptRoot 'make-bundle.ps1'
$mbArgs = @{ TargetDir = $TargetDir }
if ($ViceHook) { $mbArgs.ViceHook = $ViceHook }
if ($Director) { $mbArgs.Director = $Director }
if ($PresentMon) { $mbArgs.PresentMon = $PresentMon }
& $make @mbArgs
exit $LASTEXITCODE
