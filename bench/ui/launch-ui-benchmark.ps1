# Launch the debug application with an isolated WebView debugging profile.
param(
    [string]$Executable = "$PSScriptRoot/../../src-tauri/target/debug/music-streamer.exe",
    [string]$WebViewData = "$env:TEMP/kilo/music-streamer-benchmark-webview"
)

$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) {
    throw 'Debug executable not found. Build the application first.'
}
if (-not (Test-Path -LiteralPath (Split-Path -Parent $WebViewData) -PathType Container)) {
    throw 'The parent of the benchmark WebView data directory does not exist.'
}
if (Get-NetTCPConnection -LocalPort 9222 -State Listen -ErrorAction SilentlyContinue) {
    throw 'Port 9222 is already in use; refusing to attach to another browser.'
}
$env:WEBVIEW2_USER_DATA_FOLDER = $WebViewData
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9222'
& $Executable
