param(
    [int]$Seconds = 120,
    [string]$Output = "$PSScriptRoot/../results/loopback.wav"
)

$ErrorActionPreference = 'Stop'
$outputDir = Split-Path -Parent $Output
if (-not (Test-Path -LiteralPath $outputDir)) {
    New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
}

$ffmpeg = Get-Command ffmpeg -ErrorAction SilentlyContinue
if (-not $ffmpeg) { throw 'ffmpeg not found in PATH' }

$listing = & ffmpeg -hide_banner -list_devices true -f dshow -i dummy 2>&1 | Out-String
$device = $listing -split "`n" |
    Where-Object { $_ -match 'Alternative name|\(audio\)' -and $_ -match 'Stereo Mix|Loopback' } |
    Select-Object -First 1

if (-not $device) {
    Write-Output 'No Stereo Mix / Loopback device found. Enable "Stereo Mix" in Sound settings, or pass -Device.'
    Write-Output $listing
    exit 1
}

$name = ($device -replace '.*"(.*)".*', '$1').Trim()
Write-Output "Recording $name for $Seconds s -> $Output"
& ffmpeg -hide_banner -y -f dshow -i "audio=$name" -t $Seconds -ac 2 -ar 48000 $Output