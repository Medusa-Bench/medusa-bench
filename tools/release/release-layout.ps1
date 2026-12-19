# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench release layout (0.1.1, one program). Dot-sourced by make-release.ps1 and by the
# release-layout test (crates\mbench\tests\release_dlls.rs); it defines functions only and does
# nothing when loaded.
#
# Inside the zip's top folder MedusaBench\ a user sees exactly:
#   MedusaBench.exe     the launcher (the built mbench-launcher.exe under its release name)
#   README.txt          a few plain lines: start MedusaBench.exe; where the licences and docs are
#   app\                everything else, unchanged inside: mbench.exe, mbench-fetch.exe, bundle\,
#                       packs\, tools\, docs\, licenses\, crates\ and the texts
# The launcher finds its runner only as app\mbench.exe beside its own image (a plain folder and a
# plain file); the runner finds packs, tools and the bundle beside its own image in app\.

$script:ReleaseAppDir = 'app'
$script:ReleaseLauncherBuilt = 'mbench-launcher.exe'
$script:ReleaseLauncherName = 'MedusaBench.exe'
$script:ReleaseReadmeName = 'README.txt'

# The path inside MedusaBench\ (forward slashes) of a file whose flat (0.1.0) path is $FlatRel.
function Get-ReleaseZipRel([string]$FlatRel) {
    if ($FlatRel -ceq $script:ReleaseLauncherBuilt) { return $script:ReleaseLauncherName }
    return ($script:ReleaseAppDir + '/' + $FlatRel)
}

# The fixed README.txt text: ASCII, CRLF line ends.
function Get-ReleaseReadmeText {
    $lines = @(
        'Medusa Bench',
        '',
        'To start: double-click MedusaBench.exe.',
        '',
        'Everything else the program needs is in the app folder. Keep it next to',
        'MedusaBench.exe and do not move or rename it.',
        '',
        'Licences: app\LICENSE, app\NOTICE, app\THIRD-PARTY-LICENSES.md and app\licenses\',
        'Documentation: app\README.md, app\CHANGELOG.md and app\docs\',
        '',
        'Updating: press Update now at the bottom left of the Medusa Bench window; it',
        'installs the new version and keeps the previous one in the .update folder.',
        'To update by hand, extract the new zip into a new, empty folder, or delete',
        'this folder first. Do not extract it over this folder.',
        '',
        'Website: https://medusabench.com',
        'Community server: https://fluxer.gg/kppkPHaG',
        'Releases: https://github.com/Medusa-Bench/medusa-bench/releases'
    )
    return (($lines -join "`r`n") + "`r`n")
}

# $null when the list of paths inside MedusaBench\ is the one-program layout, else the reason.
# Top level: exactly MedusaBench.exe, README.txt and app/; app/ must hold the runner, the helper
# and the run script; no second launcher name and no leftover flat-layout file.
function Test-ReleaseLayout([string[]]$Rels) {
    $app = $script:ReleaseAppDir + '/'
    $seen = @{}
    foreach ($r in $Rels) {
        if ([string]::IsNullOrEmpty($r)) { return 'an empty path is in the release list' }
        if ($r.Contains('\')) { return "a release path uses a backslash: $r" }
        if ($seen.ContainsKey($r)) { return "a release path is listed twice: $r" }
        $seen[$r] = $true
        $top = ($r -ceq $script:ReleaseLauncherName) -or ($r -ceq $script:ReleaseReadmeName)
        if ((-not $top) -and (-not $r.StartsWith($app, [System.StringComparison]::Ordinal))) {
            return "a file outside app/ is at the top level: $r"
        }
        $leaf = ($r -split '/')[-1]
        if (($leaf -ieq $script:ReleaseLauncherBuilt) -or ($leaf -ieq 'Start Medusa Bench.cmd')) { return "a flat-layout file is in the release list: $r" }
        if (($leaf -ieq $script:ReleaseLauncherName) -and ($r -cne $script:ReleaseLauncherName)) { return "a second launcher is in the release list: $r" }
    }
    foreach ($need in @($script:ReleaseLauncherName, $script:ReleaseReadmeName, ($app + 'mbench.exe'), ($app + 'mbench-fetch.exe'), ($app + 'tools/run-test.ps1'))) {
        if (-not $seen.ContainsKey($need)) { return "the release list has no $need" }
    }
    return $null
}
