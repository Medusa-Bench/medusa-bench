# Minimise (default) or hide the console/terminal window this script was started from, so a desktop recording
# of a multi-part session does not show terminal text between parts. Usage: powershell -NoProfile -File tools\min-console.ps1 [-Restore]
# Walks up the parent processes to the first one with a top-level window (Windows Terminal, conhost, ...).
param([switch]$Restore)
Add-Type -Namespace W -Name K -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
'@
$cim = Get-CimInstance Win32_Process
$id = $PID
for ($i = 0; $i -lt 12 -and $id; $i++) {
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    if ($p -and $p.MainWindowHandle -ne 0) {
        # SW_MINIMIZE = 6, SW_SHOWNOACTIVATE = 4 (restore without taking the foreground from the game)
        [void][W.K]::ShowWindow($p.MainWindowHandle, $(if ($Restore) { 4 } else { 6 }))
        break
    }
    $id = ($cim | Where-Object { $_.ProcessId -eq $id }).ParentProcessId
}
