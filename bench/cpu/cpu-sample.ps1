# Samples the application process tree; OutputPath is overwritten if provided.
param(
    [Parameter(Mandatory = $true)]
    [ValidateRange(1, 2147483647)]
    [int]$ProcessId,

    [Parameter(Mandatory = $true)]
    [ValidateRange(1, 86400)]
    [int]$DurationSeconds,

    [string]$OutputPath
)

$ErrorActionPreference = 'Stop'
$root = Get-Process -Id $ProcessId -ErrorAction Stop
if ($root.ProcessName -ne 'music-streamer') {
    throw "PID $ProcessId is not music-streamer."
}
$rootStart = $root.StartTime.ToUniversalTime()
$logicalProcessors = [Environment]::ProcessorCount
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$previous = @{}
$previousTime = 0.0
$totalWeighted = 0.0
$maxCpu = 0.0
$measuredSeconds = 0.0
$sampleCount = 0
$writer = if ($OutputPath) {
    $outputDirectory = Split-Path -Parent $OutputPath
    if ($outputDirectory -and -not (Test-Path -LiteralPath $outputDirectory)) {
        New-Item -ItemType Directory -Path $outputDirectory -Force | Out-Null
    }
    New-Object System.IO.StreamWriter($OutputPath, $false, (New-Object System.Text.UTF8Encoding($false)))
} else { $null }
function Write-Record($record) {
    $json = $record | ConvertTo-Json -Depth 5 -Compress
    if ($writer) { $writer.WriteLine($json); $writer.Flush() }
    $json
}

function Get-TreeSample {
    $snapshot = @(Get-CimInstance Win32_Process)
    $rootEntry = $snapshot | Where-Object { $_.ProcessId -eq $ProcessId } | Select-Object -First 1
    $rootPresent = $null -ne $rootEntry -and $rootEntry.Name -eq 'music-streamer.exe' -and
        [Math]::Abs(($rootEntry.CreationDate.ToUniversalTime() - $rootStart).TotalMilliseconds) -lt 1
    $tree = @{}
    if ($rootPresent) {
        $tree[[int]$ProcessId] = $rootEntry.CreationDate
        do {
            $added = $false
            foreach ($entry in $snapshot) {
                $id = [int]$entry.ProcessId
                if (-not $tree.ContainsKey($id) -and $tree.ContainsKey([int]$entry.ParentProcessId) -and
                    $entry.CreationDate -ge $tree[[int]$entry.ParentProcessId]) {
                    $tree[$id] = $entry.CreationDate
                    $added = $true
                }
            }
        } while ($added)
    }

    $processes = @{}
    foreach ($entry in $snapshot) {
        $id = [int]$entry.ProcessId
        if (-not $tree.ContainsKey($id) -or ($id -ne $ProcessId -and $entry.Name -ne 'msedgewebview2.exe')) {
            continue
        }
        try {
            $process = Get-Process -Id $id -ErrorAction Stop
            $start = $process.StartTime.ToUniversalTime()
            if ([Math]::Abs(($start - $entry.CreationDate.ToUniversalTime()).TotalMilliseconds) -ge 1) { continue }
            $processes["$id/$($start.Ticks)"] = @{
                pid = $id
                name = $entry.Name
                start_utc = $start.ToString('o')
                cpu_seconds = $process.TotalProcessorTime.TotalSeconds
            }
        } catch [System.ArgumentException] {
            continue
        } catch [System.InvalidOperationException] {
            continue
        } catch [Microsoft.PowerShell.Commands.ProcessCommandException] {
            continue
        }
    }
    return @{ root_present = $rootPresent; processes = $processes }
}

$baseline = Get-TreeSample
$previous = $baseline.processes
$previousTime = $clock.Elapsed.TotalSeconds
$previousUtc = [DateTime]::UtcNow
$deadline = $previousTime + $DurationSeconds
$nextSample = $previousTime + 1.0
while ($previousTime -lt $deadline) {
    $remaining = [Math]::Min($nextSample, $deadline) - $clock.Elapsed.TotalSeconds
    if ($remaining -gt 0) { Start-Sleep -Milliseconds ([int][Math]::Ceiling($remaining * 1000)) }
    $current = Get-TreeSample
    $now = $clock.Elapsed.TotalSeconds
    $nowUtc = [DateTime]::UtcNow
    $interval = $now - $previousTime
    $items = @()
    $totalCpu = 0.0
    foreach ($key in $current.processes.Keys) {
        $item = $current.processes[$key]
        $delta = if ($previous.ContainsKey($key)) {
            [Math]::Max(0.0, $item.cpu_seconds - $previous[$key].cpu_seconds)
        } elseif ([DateTime]::Parse($item.start_utc).ToUniversalTime() -ge $previousUtc) {
            $item.cpu_seconds
        } else {
            0.0
        }
        $percent = 100.0 * $delta / ($interval * $logicalProcessors)
        $totalCpu += $percent
        $items += @{ pid = $item.pid; name = $item.name; start_utc = $item.start_utc; cpu_percent = [Math]::Round($percent, 3) }
    }
    $sampleCount++
    $totalWeighted += $totalCpu * $interval
    $measuredSeconds += $interval
    $maxCpu = [Math]::Max($maxCpu, $totalCpu)
    Write-Record @{
        type = 'sample'; timestamp_utc = $nowUtc.ToString('o')
        elapsed_seconds = [Math]::Round($now - ($deadline - $DurationSeconds), 3)
        interval_seconds = [Math]::Round($interval, 3); root_present = $current.root_present
        cpu_percent = [Math]::Round($totalCpu, 3); processes = @($items | Sort-Object pid)
    }
    $previous = $current.processes
    $previousTime = $now
    $previousUtc = $nowUtc
    $nextSample += 1.0
}
Write-Record @{
    type = 'summary'; timestamp_utc = [DateTime]::UtcNow.ToString('o')
    root_pid = $ProcessId; root_start_utc = $rootStart.ToString('o')
    logical_processors = $logicalProcessors; requested_seconds = $DurationSeconds
    measured_seconds = [Math]::Round($measuredSeconds, 3); samples = $sampleCount
    average_cpu_percent = [Math]::Round($totalWeighted / $measuredSeconds, 3)
    maximum_cpu_percent = [Math]::Round($maxCpu, 3)
}
if ($writer) { $writer.Dispose() }
