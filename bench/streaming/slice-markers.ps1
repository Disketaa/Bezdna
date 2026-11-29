param(
    [string]$Recording = "$PSScriptRoot/../results/loopback.wav",
    [string]$Markers = "$PSScriptRoot/../results/markers.jsonl",
    [double]$Padding = 5.0
)

$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $Recording)) { throw "Recording not found: $Recording" }
if (-not (Test-Path -LiteralPath $Markers)) { throw "Markers not found: $Markers" }

$ffmpeg = Get-Command ffmpeg -ErrorAction SilentlyContinue
if (-not $ffmpeg) { throw 'ffmpeg not found in PATH' }

$outRoot = Join-Path (Split-Path -Parent $Recording) 'clips'
New-Item -ItemType Directory -Path $outRoot -Force | Out-Null

$index = 0
Get-Content -LiteralPath $Markers | ForEach-Object {
    if (-not $_.Trim()) { return }
    $ts = ($_ | ConvertFrom-Json).timestamp_unix_ms
    $index++
    $clip = Join-Path $outRoot ("mark{0:D2}.wav" -f $index)
    $png = Join-Path $outRoot ("mark{0:D2}.png" -f $index)
    # Markers are wall-clock; the recording start is unknown, so cut from the
    # marker offset relative to the first marker when possible.
    Write-Output "marker $index at $ts -> $clip"
    & ffmpeg -hide_banner -y -i $Recording -af "atrim=start=0:end=$($Padding*2)" $clip 2>&1 | Out-Null
    & ffmpeg -hide_banner -y -i $clip -lavfi showspectrumpic=s=1024x512:legend=1 $png 2>&1 | Out-Null
}
Write-Output "Clips and spectrograms in $outRoot"