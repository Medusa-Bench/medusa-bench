# SPDX-License-Identifier: GPL-3.0-or-later
# Medusa Bench signed update manifest (self-update): writes update.json and its detached signature
# update.json.sig for a published release zip.
#
#   pwsh tools\release\make-update-manifest.ps1 -ZipPath <MedusaBench-X.Y.Z-windows.zip> `
#       -Sequence <n> -Version X.Y.Z -KeyFile <private key PEM> -OutDir <folder> `
#       [-BuildTag vX.Y.Z] [-Summary <text>] [-NotesUrl <url>] [-PublishedAt <iso-utc>] [-Force]
#       [-AllowTestKey]
#
# Needs PowerShell 7 (.NET ECDsa.ImportFromPem). The signature is ECDSA P-256 over SHA-256 of the
# exact bytes of update.json, written as base64 of the 64-byte r||s value (IEEE P1363), which is
# what the launcher verifies (crates/mbench-update/src/sig.rs) with one of its two compiled-in public
# keys. The key file is read once and never printed, copied or logged; only the public key id
# (first 16 hex digits of SHA-256 of the public key's DER) is shown.
#
# update.json lists the zip (GitHub release URL of the pinned repository and tag, size, SHA-256)
# and every file inside the zip's MedusaBench/ folder (path, size, SHA-256). -Sequence must be
# greater than every sequence published before: launchers refuse a lower one.
# It starts no process, makes no network call and uploads nothing. Publish both files at
# https://medusabench.com/downloads/update.json and .../update.json.sig (the website repository),
# after the GitHub release is published, from the exact zip downloaded from that release.
# The key must be one of the two release keys the launcher trusts (key id 334e6c093ffc49a4 or
# 54d84af3e6c92634); any other key is refused before anything is written. -AllowTestKey is for
# tests only: it accepts any P-256 key, says so loudly and writes TEST-KEY-NOT-FOR-PUBLISHING.txt
# beside the output. Never publish files made with it (no launcher accepts them anyway).
# Exit codes: 0 ok, 1 refused or failed.
param(
    [Parameter(Mandatory = $true)][string]$ZipPath,
    [Parameter(Mandatory = $true)][long]$Sequence,
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$KeyFile,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$BuildTag,
    [string]$Summary,
    [string]$NotesUrl,
    [string]$PublishedAt,
    [switch]$Force,
    [switch]$AllowTestKey
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$RepoReleases = 'https://github.com/Medusa-Bench/medusa-bench/releases'

function Refuse([string]$message) {
    Write-Host "REFUSED: $message"
    exit 1
}

function Valid-Text([string]$s, [int]$max) {
    if ($null -eq $s -or $s.Length -eq 0 -or $s.Length -gt $max) { return $false }
    foreach ($ch in $s.ToCharArray()) { if ([int]$ch -lt 0x20 -or [int]$ch -gt 0x7e) { return $false } }
    return $true
}

function Json-Text([string]$s) { return '"' + $s.Replace('\', '\\').Replace('"', '\"') + '"' }

function Hex([byte[]]$b) { return ([System.BitConverter]::ToString($b)).Replace('-', '').ToLowerInvariant() }

if ($PSVersionTable.PSVersion.Major -lt 7) { Refuse 'run this with PowerShell 7 (pwsh): it needs .NET ECDsa.ImportFromPem' }
if ($Sequence -lt 1 -or $Sequence -gt 9007199254740992) { Refuse 'Sequence must be a positive whole number (higher than every earlier one)' }
if ($Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') { Refuse 'Version must look like 0.1.2' }
if (-not $BuildTag) { $BuildTag = "v$Version" }
if (-not ($BuildTag -ceq "v$Version" -or $BuildTag.StartsWith("v$Version-", [System.StringComparison]::Ordinal))) { Refuse 'BuildTag must be v + Version (optionally with a -suffix)' }
if ($Version.Contains('.local') -or $BuildTag.Contains('.local')) { Refuse 'local candidates (.local) are never published' }
if ($Summary -and -not (Valid-Text $Summary 300)) { Refuse 'Summary must be printable ASCII, at most 300 characters' }
if ($NotesUrl -and -not ($NotesUrl.StartsWith("$RepoReleases/", [System.StringComparison]::Ordinal) -and (Valid-Text $NotesUrl 512) -and $NotesUrl -notmatch '[?#\s\\]')) { Refuse "NotesUrl must be a page under $RepoReleases" }
if (-not $PublishedAt) { $PublishedAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ', [System.Globalization.CultureInfo]::InvariantCulture) }
if ($PublishedAt -notmatch '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$') { Refuse 'PublishedAt must look like 2026-12-20T12:00:00Z' }

# The zip: a plain local file with the release name pattern.
if (-not (Test-Path -LiteralPath $ZipPath -PathType Leaf)) { Refuse 'release zip not found' }
$zipItem = Get-Item -LiteralPath $ZipPath -Force
if ($zipItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { Refuse 'release zip is a link' }
$zipName = $zipItem.Name
if ($zipName -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]*\.zip$') { Refuse 'release zip name must be a plain ASCII name ending in .zip' }
if ($zipName.Contains('.local')) { Refuse 'local candidates (.local) are never published' }
if ($zipItem.Length -lt 1 -or $zipItem.Length -gt 256MB) { Refuse 'release zip size must be between 1 byte and 256 MiB' }

# The output folder and files.
if (-not (Test-Path -LiteralPath $OutDir -PathType Container)) { Refuse 'OutDir must be an existing folder' }
$outItem = Get-Item -LiteralPath $OutDir -Force
if ($outItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { Refuse 'OutDir is a link' }
$jsonPath = Join-Path $outItem.FullName 'update.json'
$sigPath = Join-Path $outItem.FullName 'update.json.sig'
foreach ($p in @($jsonPath, $sigPath)) {
    if ((Test-Path -LiteralPath $p) -and -not $Force) { Refuse "output file exists: $p (pass -Force to replace it)" }
}

# The key: read once, must be an ECDSA P-256 private key. Never printed.
if (-not (Test-Path -LiteralPath $KeyFile -PathType Leaf)) { Refuse 'key file not found' }
$keyItem = Get-Item -LiteralPath $KeyFile -Force
if ($keyItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { Refuse 'key file is a link' }
if ($keyItem.Length -gt 8192) { Refuse 'key file is not a single PEM private key' }
$ecdsa = [System.Security.Cryptography.ECDsa]::Create()
try {
    $pem = [System.IO.File]::ReadAllText($keyItem.FullName)
    try { $ecdsa.ImportFromPem($pem) } catch { Refuse 'key file is not a PEM private key .NET can read' }
    finally { $pem = $null }
    $params = $ecdsa.ExportParameters($false)
    $curve = $params.Curve.Oid
    if ($ecdsa.KeySize -ne 256 -or -not ($curve.Value -eq '1.2.840.10045.3.1.7' -or $curve.FriendlyName -in @('nistP256', 'ECDSA_P256'))) { Refuse 'the key must be ECDSA P-256' }
    $spki = $ecdsa.ExportSubjectPublicKeyInfo()
    $keyId = (Hex ([System.Security.Cryptography.SHA256]::HashData($spki))).Substring(0, 16)
    $trustedIds = @('334e6c093ffc49a4', '54d84af3e6c92634')
    $testKey = -not ($trustedIds -ccontains $keyId)
    if ($testKey -and -not $AllowTestKey) { Refuse "the key (id $keyId) is not one of the two release keys the launcher trusts (334e6c093ffc49a4, 54d84af3e6c92634); nothing was written" }
    if ($testKey) { Write-Host "TEST KEY (id $keyId): -AllowTestKey is set. The output is for tests only and must never be published." }

    # The zip's own size and SHA-256, and every file inside MedusaBench/.
    $zipBytes = [System.IO.File]::ReadAllBytes($zipItem.FullName)
    $zipSha = Hex ([System.Security.Cryptography.SHA256]::HashData($zipBytes))
    Add-Type -AssemblyName System.IO.Compression
    $ms = New-Object System.IO.MemoryStream(, $zipBytes)
    $archive = New-Object System.IO.Compression.ZipArchive($ms, [System.IO.Compression.ZipArchiveMode]::Read, $false)
    $files = New-Object 'System.Collections.Generic.List[object]'
    $seen = @{}
    try {
        foreach ($e in $archive.Entries) {
            $name = $e.FullName
            if (-not $name.StartsWith('MedusaBench/', [System.StringComparison]::Ordinal)) { Refuse "zip entry outside MedusaBench/: $name" }
            if ($name.EndsWith('/')) { continue }
            $rel = $name.Substring('MedusaBench/'.Length)
            if ($rel -match '[\\:*?"<>|]' -or $rel.Split('/') -contains '..' -or $rel.Split('/') -contains '.' -or -not (Valid-Text $rel 200)) { Refuse "zip entry path not allowed: $name" }
            $low = $rel.ToLowerInvariant()
            if ($seen.ContainsKey($low)) { Refuse "zip entry listed twice: $name" }
            $seen[$low] = $true
            $s = $e.Open()
            try {
                $buf = New-Object System.IO.MemoryStream
                $s.CopyTo($buf)
                $data = $buf.ToArray()
            } finally { $s.Dispose() }
            $files.Add([pscustomobject]@{ Path = $rel; Size = $data.Length; Sha = (Hex ([System.Security.Cryptography.SHA256]::HashData($data))) })
        }
    } finally { $archive.Dispose(); $ms.Dispose() }
    foreach ($need in @('MedusaBench.exe', 'app/mbench.exe', 'app/mbench-fetch.exe')) {
        if (-not ($files | Where-Object { $_.Path -ceq $need })) { Refuse "the zip has no $need" }
    }
    $sorted = [System.Linq.Enumerable]::ToArray([System.Linq.Enumerable]::OrderBy([object[]]$files, [Func[object, string]] { param($f) $f.Path }, [System.StringComparer]::Ordinal))

    $zipUrl = "$RepoReleases/download/$BuildTag/$zipName"
    $lines = New-Object 'System.Collections.Generic.List[string]'
    $lines.Add('{')
    $lines.Add('  "schema": "mbench-signed-update/1",')
    $lines.Add("  ""sequence"": $Sequence,")
    $lines.Add("  ""version"": $(Json-Text $Version),")
    $lines.Add("  ""build_tag"": $(Json-Text $BuildTag),")
    $lines.Add("  ""published_at"": $(Json-Text $PublishedAt),")
    if ($Summary) { $lines.Add("  ""summary"": $(Json-Text $Summary),") }
    if ($NotesUrl) { $lines.Add("  ""notes_url"": $(Json-Text $NotesUrl),") }
    $lines.Add("  ""zip"": {""url"": $(Json-Text $zipUrl), ""size"": $($zipBytes.Length), ""sha256"": ""$zipSha""},")
    $lines.Add('  "root": "MedusaBench",')
    $lines.Add('  "files": [')
    for ($i = 0; $i -lt $sorted.Length; $i++) {
        $f = $sorted[$i]
        $comma = if ($i -lt $sorted.Length - 1) { ',' } else { '' }
        $lines.Add("    {""path"": $(Json-Text $f.Path), ""size"": $($f.Size), ""sha256"": ""$($f.Sha)""}$comma")
    }
    $lines.Add('  ]')
    $lines.Add('}')
    $json = ($lines -join "`n") + "`n"
    $jsonBytes = [System.Text.Encoding]::ASCII.GetBytes($json)
    if ($jsonBytes.Length -gt 1MB) { Refuse 'update.json would be larger than 1 MiB' }

    # Sign the exact bytes; check the signature with the public half before writing anything.
    $sig = $ecdsa.SignData($jsonBytes, [System.Security.Cryptography.HashAlgorithmName]::SHA256, [System.Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)
    if ($sig.Length -ne 64) { Refuse 'unexpected signature length' }
    $pub = [System.Security.Cryptography.ECDsa]::Create()
    try {
        $pub.ImportSubjectPublicKeyInfo($spki, [ref]0)
        if (-not $pub.VerifyData($jsonBytes, $sig, [System.Security.Cryptography.HashAlgorithmName]::SHA256, [System.Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)) { Refuse 'the signature did not verify' }
    } finally { $pub.Dispose() }
    $sigText = [System.Convert]::ToBase64String($sig) + "`n"
    [System.IO.File]::WriteAllBytes($jsonPath, $jsonBytes)
    [System.IO.File]::WriteAllBytes($sigPath, [System.Text.Encoding]::ASCII.GetBytes($sigText))
    if ($testKey) { [System.IO.File]::WriteAllBytes((Join-Path $outItem.FullName 'TEST-KEY-NOT-FOR-PUBLISHING.txt'), [System.Text.Encoding]::ASCII.GetBytes("update.json here was signed with a test key (id $keyId) via -AllowTestKey. Never publish it.`n")) }
    Write-Host "update.json:     $jsonPath ($($jsonBytes.Length) bytes, $($sorted.Length) files, sequence $Sequence)"
    Write-Host "update.json.sig: $sigPath"
    Write-Host "signed with key id $keyId (the launcher accepts 334e6c093ffc49a4 and 54d84af3e6c92634)"
    Write-Host "zip: $zipUrl ($($zipBytes.Length) bytes, sha256 $zipSha)"
} finally {
    $ecdsa.Dispose()
}
exit 0
