# Appends samples until stopped with Ctrl+C.
param([string]$OutputPath = "$PSScriptRoot/../results/wifi.jsonl")

$outputDirectory = Split-Path -Parent $OutputPath
if (-not (Test-Path -LiteralPath $outputDirectory)) {
    New-Item -ItemType Directory -Path $outputDirectory -Force | Out-Null
}

while ($true) {
    $values = @{}
    netsh wlan show interfaces | ForEach-Object {
        if ($_ -match '^\s*(State|Radio type|Channel|Receive rate \(Mbps\)|Transmit rate \(Mbps\)|Signal)\s*:\s*(.+?)\s*$') {
            $values[$Matches[1]] = $Matches[2]
        }
    }
    $record = @{
        timestamp_utc = [DateTime]::UtcNow.ToString('o')
        stage = 'wifi_sample'
        state = $values['State']
        radio = $values['Radio type']
        channel = $values['Channel']
        receive_mbps = $values['Receive rate (Mbps)']
        transmit_mbps = $values['Transmit rate (Mbps)']
        signal = $values['Signal']
    }
    $record | ConvertTo-Json -Compress | Add-Content -LiteralPath $OutputPath -Encoding UTF8
    Start-Sleep -Seconds 5
}
