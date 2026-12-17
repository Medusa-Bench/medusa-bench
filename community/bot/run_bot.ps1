<#
Keeps the Medusa Bench community bot running: starts medusa_bot.py and starts it again whenever it stops.

  powershell -NoProfile -ExecutionPolicy Bypass -File community\bot\run_bot.ps1 -DataDir <folder>

The bot reads FLUXER_BOT_TOKEN, FLUXER_INSTANCE, FLUXER_GUILD_ID (and the optional site token) from the environment
only; this script never reads, prints or stores them. Files in -DataDir:
  server.toml               config (default; -Config overrides)
  medusa_bot.log*           bot log (rotated, 4 files of 1 MB)
  bot_state.json            bot state: keep it when replacing the bot
  results_inbox\            manual results inbox (done\ and failed\ inside)
  runner.log                one line per bot exit (MB_RUNNER)
  bot_stderr.txt            error output of the last run only (start-up errors, crashes)
Restart delay: 30 s, or 5 minutes when the bot stopped within 60 s of starting (bad config, bad token).
#>
param(
    [Parameter(Mandatory = $true)][string]$DataDir,
    [string]$Python = "python",
    [string]$Config = "",
    [string]$Bot = "",
    [int]$MaxRuns = 0   # 0 = forever; a small number is only for testing this script
)
$ErrorActionPreference = "Stop"
if (-not $Bot) { $Bot = Join-Path $PSScriptRoot "medusa_bot.py" }
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$DataDir = (Resolve-Path $DataDir).Path
if (-not $Config) { $Config = Join-Path $DataDir "server.toml" }
$log = Join-Path $DataDir "medusa_bot.log"
$runner = Join-Path $DataDir "runner.log"
$stderr = Join-Path $DataDir "bot_stderr.txt"
$stdout = Join-Path $DataDir "bot_stdout.txt"
$botArgs = @("`"$Bot`"", "--config", "`"$Config`"", "--log-file", "`"$log`"", "--no-console")
$runs = 0
while ($true) {
    $runs++
    $start = Get-Date
    try {
        $p = Start-Process -FilePath $Python -ArgumentList $botArgs -NoNewWindow -Wait -PassThru `
            -RedirectStandardError $stderr -RedirectStandardOutput $stdout
        $code = $p.ExitCode
    } catch {
        $code = "not started ($($_.Exception.Message))"
    }
    $wait = if (((Get-Date) - $start).TotalSeconds -lt 60) { 300 } else { 30 }
    $line = "{0} MB_RUNNER bot stopped with exit code {1}; " -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $code
    if ($MaxRuns -gt 0 -and $runs -ge $MaxRuns) {
        Add-Content -Path $runner -Value ($line + "not restarting (MaxRuns)") -Encoding UTF8
        break
    }
    Add-Content -Path $runner -Value ($line + "restarting in $wait s") -Encoding UTF8
    Start-Sleep -Seconds $wait
}
