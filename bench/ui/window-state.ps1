param(
    [Parameter(Mandatory = $true)][int]$ProcessId,
    [Parameter(Mandatory = $true)][ValidateSet('inspect', 'minimize', 'restore', 'maximize')][string]$Action
)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class BenchWindow {
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int command);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
'@
$process = Get-Process -Id $ProcessId -ErrorAction Stop
if ($process.ProcessName -ne 'music-streamer' -or $process.MainWindowHandle -eq [IntPtr]::Zero) { throw 'Player window unavailable' }
$handle = $process.MainWindowHandle
if (-not [BenchWindow]::IsWindowVisible($handle)) { throw 'Player window is hidden' }
if ($Action -ne 'inspect') {
    $command = switch ($Action) { 'minimize' { 6 } 'restore' { 9 } 'maximize' { 3 } }
    [void][BenchWindow]::ShowWindowAsync($handle, $command)
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        Start-Sleep -Milliseconds 100
        if (-not [BenchWindow]::IsWindow($handle)) { throw 'Player window disappeared' }
        $ok = switch ($Action) {
            'minimize' { [BenchWindow]::IsIconic($handle) }
            'restore' { -not [BenchWindow]::IsIconic($handle) }
            'maximize' { [BenchWindow]::IsZoomed($handle) }
        }
    } while (-not $ok -and [DateTime]::UtcNow -lt $deadline)
    if (-not $ok) { throw 'Window state change timed out' }
}
@{ minimized = [BenchWindow]::IsIconic($handle); maximized = [BenchWindow]::IsZoomed($handle); playerCount = @(Get-Process -Name 'music-streamer' -ErrorAction SilentlyContinue).Count } | ConvertTo-Json -Compress
