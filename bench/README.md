# Bench tools
Run commands from the repository root. PowerShell scripts require Windows;
JavaScript tools require Node.js, the Python trace analyzer requires Python 3,
and the UI benchmark requires a global `WebSocket`.
`bench/results/` is ignored by Git and contains user data. Choose a new output
filename before recording; replace the example paths below with available names.

## UI
Build the debug application and ensure the WebView profile's parent directory
exists. Launch the application in one PowerShell window and the test in another:

```powershell
.\bench\ui\launch-ui-benchmark.ps1 -WebViewData "$env:TEMP\kilo\music-streamer-benchmark-webview"
node bench/ui/ui-benchmark.mjs
```

The launcher enables CDP on local port 9222 and refuses to start if it is in use.
The test uses the running WebView and prints JSON to stdout. It performs real
searches, playback, navigation and seeks; it changes the current track and search
history and may disable shuffle. The WebView profile persists between runs, and
the test may require a running service and authentication. Do not expose the
debugging port to external connections.

## CPU
```powershell
.\bench\cpu\cpu-sample.ps1 -ProcessId <PID> -DurationSeconds 30 -OutputPath bench/results/<new-cpu-file>.jsonl
node bench/cpu/summarize-cpu.mjs bench/results/<cpu-file>.jsonl 2026-11-29T00:00:00Z 2026-11-29T00:01:00Z
```

Substitute the running `music-streamer` PID, actual paths and a UTC interval.
The sampler measures the application and its WebView child processes, writes
JSONL and **overwrites** `OutputPath`. The summary is printed to stdout;
percentages are normalized by the number of logical processors.

## Network
```powershell
.\bench\network\wifi-sample.ps1 -OutputPath bench/results/<new-wifi-file>.jsonl
```

Sampling runs every five seconds until Ctrl+C and **appends** to the output file.
The parser expects English field names from `netsh wlan show interfaces`; values
may be empty on localized Windows installations.

## UI Trace
```powershell
python bench/trace/analyze.py bench/results/<trace-file>.json
node bench/streaming/analyze-trace.mjs bench/results/<trace-file>.json
```

Both tools analyze Chrome trace JSON. The Node.js analyzer requires the project's
installed dependencies. Their test files are `bench/trace/test_analyze.py` and
`bench/streaming/analyze-trace.test.mjs`.
