# SPDX-License-Identifier: GPL-3.0-or-later
# Windows PowerShell 5.1 behavioral check for Get-LaunchArgsFromTemplate (tools\run-test.ps1).
# run-test-probes.ps1 runs under PowerShell 7, where a nested string[] argument list does not
# throw; the launcher and the CLI spawn run-test.ps1 with powershell.exe (5.1), where
# `@(Get-LaunchArgsFromTemplate ...)` passed to `Start-Process -ArgumentList` fails with
# "Specified method is not supported." unless the function returns a flat array.
# Starts only powershell.exe (this process) and one harmless `cmd.exe /c exit 0`; no game, no mbench.
param([Parameter(Mandatory = $true)][string]$RunTest)
$ErrorActionPreference = 'Stop'
try {
    $tokens = $null
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($RunTest, [ref]$tokens, [ref]$parseErrors)
    if ($parseErrors.Count -ne 0) { Write-Host 'FAIL parse errors'; exit 1 }
    $fn = $ast.EndBlock.Statements | Where-Object {
        $_ -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $_.Name -ceq 'Get-LaunchArgsFromTemplate'
    } | Select-Object -First 1
    if ($null -eq $fn) { Write-Host 'FAIL function not found'; exit 1 }
    . ([scriptblock]::Create($fn.Extent.Text))
    $empty = @(Get-LaunchArgsFromTemplate -Tokens @() -Game '' -ConsoleWord '' -Exe '' -IncludeConsole $false)
    if ($empty.Count -ne 0) { Write-Host "FAIL empty token list: count $($empty.Count)"; exit 1 }
    $single = @(Get-LaunchArgsFromTemplate -Tokens @('/c') -Game '' -ConsoleWord '' -Exe '' -IncludeConsole $false)
    if (($single.Count -ne 1) -or ($single[0] -isnot [string]) -or ($single[0] -cne '/c')) { Write-Host 'FAIL single token: not a flat string array'; exit 1 }
    $args_ = @(Get-LaunchArgsFromTemplate -Tokens @('/c', 'exit', '0') -Game '' -ConsoleWord '' -Exe '' -IncludeConsole $false)
    $bad = @($args_ | Where-Object { $_ -isnot [string] }).Count
    if (($args_.Count -ne 3) -or ($bad -ne 0)) { Write-Host "FAIL multi token: count $($args_.Count), non-string $bad"; exit 1 }
    $p = Start-Process -FilePath $env:ComSpec -ArgumentList $args_ -NoNewWindow -PassThru -Wait
    if ($p.ExitCode -ne 0) { Write-Host "FAIL Start-Process exit $($p.ExitCode)"; exit 1 }
    Write-Host 'OK'
    exit 0
} catch {
    Write-Host ('FAIL ' + $_.Exception.Message)
    exit 1
}
