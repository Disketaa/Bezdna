# Bench tools
Run commands from the repository root. PowerShell scripts require Windows;
JavaScript tools require Node.js, the Python trace analyzer requires Python 3,
and the UI benchmark requires a global `WebSocket`.
`bench/results/` is ignored by Git and contains user data. Choose a new output
filename before recording; replace the example paths below with available names.

## UI

Run the isolated queue benchmark with an installed Chromium browser:

```powershell
node bench/ui/queue-benchmark.mjs 'C:\Program Files\Google\Chrome\Application\chrome.exe'
```

It mounts the development dock, reverses scrolling every 12 frames, and clears
each queue. It reports peak DOM elements, renderer task time, the 95th percentile
frame interval, synthetic image requests and the JavaScript heap delta. Cover
bytes are served in memory. The heap delta excludes native and GPU allocations.
Build the debug application and ensure the WebView profile's parent directory
exists. Launch the application in one PowerShell window and the test in another:

```powershell
.\bench\ui\launch-ui-benchmark.ps1 -WebViewData "$env:TEMP\kilo\bezdna-benchmark-webview"
node bench/ui/ui-benchmark.mjs
```

The launcher enables CDP on local port 9222 and refuses to start if it is in use.
The test uses the running WebView and prints JSON to stdout. It performs real
searches, playback, navigation and seeks; it changes the current track and search
history and may disable shuffle. The WebView profile persists between runs, and
the test may require a running service and authentication. Do not expose the
debugging port to external connections.

### Minimized playback CPU (Windows)
Launch the debug application as above, authenticate if necessary, and start a
track long enough to play throughout the run. Keep exactly one Bezdna
process running, with its window visible (not minimized). In another PowerShell:

```powershell
Get-Process bezdna
node bench/ui/minimized-benchmark.mjs <PID> 10
```

The optional final argument is seconds per phase (3-300, default 10). Node.js
must provide global `fetch` and `WebSocket`; PowerShell, CIM and WebView2 CDP
on localhost:9222 are required. The benchmark checks that playback is marked
active before and after each phase, minimizes the native Tauri window, and
restores its original normal/maximized state even on errors or Ctrl+C. It does
not start or pause playback. Avoid interacting with the player during the run.
The JSON report on stdout contains separate visible, minimized and restored
intervals and CPU averages for the backend, WebView and total. No results files
are created. The existing process-tree sampler collects CPU independently of
WebView timers or animation frames; percentages are normalized by logical CPU
count, and samples crossing phase boundaries are apportioned by time. The
playback flag is not proof of audible output or uninterrupted audio; window
restoration cannot be guaranteed after forced termination or system failure.
The script waits for the sampler to finish after the phases; sampler startup and
window transitions add time beyond the requested phase durations.

## Playback queue SQLite

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --lib benchmark_playback_queue_cursor_writes -- --ignored --nocapture
```

The benchmark runs 100 cursor changes per scenario against a disposable SQLite
database for 10, 100 and 999 entries. Four-writer scenarios intentionally submit
the same revision. The reported byte count is the JSON value passed to SQLite,
and does not include physical WAL or disk writes. The benchmark checks that the
last committed queue survives reopening the database.

In the Windows debug benchmark, moving JSON encoding outside the queue mutex
reduced p95 lock hold from 4.99 ms to 2.63 ms with one writer and 999 entries.
The commit still writes a 140,813-byte JSON value. This measures lock hold time,
so encoding time outside the lock is excluded.

## CPU
```powershell
.\bench\cpu\cpu-sample.ps1 -ProcessId <PID> -DurationSeconds 30 -OutputPath bench/results/<new-cpu-file>.jsonl
node bench/cpu/summarize-cpu.mjs bench/results/<cpu-file>.jsonl 2026-11-29T00:00:00Z 2026-11-29T00:01:00Z
```

Substitute the running `bezdna` PID, actual paths and a UTC interval.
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
```

The Python tool analyzes Chrome trace JSON. Its test file is
`bench/trace/test_analyze.py`.

## Playback prefetch

Set `BEZDNA_DIAGNOSTICS_JSONL` to a new file before launching the player,
then run:

```powershell
node bench/trace/prefetch-summary.mjs bench/results/audio.jsonl
```

The summary groups hits and misses by provider and reports p50/p95 audio
initialization time. It groups attempts with no provider event as unknown.
Initialization time starts inside the audio engine and does not measure audible
output, provider resolution or recommendation wait.
