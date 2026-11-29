# Fixes: audio glitches and UI load

Branch: `fix/audio-glitches`. Each fix is a separate commit, in order.
Diagnostics are not extended further; existing `MUSICSTREAMER_DIAGNOSTICS_JSONL` events are reused.

## Fix 1 — MP3 seek: pre-roll, decoder reset, fade-in, Range margin

**Changed**
- `SymphoniaSource::try_seek` now seeks to `target - preroll` (default 2 MP3 frames,
  configurable `audio.seek_preroll_frames`, 0–4), calls `decoder.reset()`, then
  discards every sample decoded before the target. Works for both coarse and
  accurate seeks (previously only the accurate path skipped to the target).
- `HttpRangeReader::seek` pulls a forward `SeekFrom::Start` back by
  `audio.seek_range_margin_bytes` (default 4096) so the demuxer resynchronises on a
  frame boundary instead of starting mid-frame.
- New `PcmRing::flush_with_fade`; the seek handler uses it with
  `audio.seek_fade_in_ms` (default 8 ms). `RingOutputSource` applies the fade-in
  when it observes the generation change from a seek.
- New `[audio]` config section (`AudioConfig`) with the three knobs above; defaults
  match the previous behaviour except the added pre-roll/fade.
- `DecoderSession::seek` added for tests.

**Risk**
- Pre-roll and Range margin add a small amount of extra decode/network work per seek.
- A very short track could seek before 0; the target is clamped by the caller.
- Fade-in slightly attenuates the first ~8 ms after a seek (intended).

**Revert**
- `git revert <commit>` or set `seek_preroll_frames = 0`, `seek_fade_in_ms = 0`,
  `seek_range_margin_bytes = 0` in `config.toml`.

**Verification**
- `cargo test --lib`: 72 passed, 0 failed (5 network tests ignored).
- `cargo fmt`, `npm run build`: pass.
- Unit tests: `seek_with_preroll_emits_samples_after_target`,
  `flush_with_fade_ramps_output_after_seek`.
- Live 20-seek × 3-track warning counter: `tests/seek_stress_diagnostic.rs`
  (ignored; requires network). Before/after table below.

### Seek warning table (Symphonia warnings in first 2 s after each seek)

| Build | Track | Seeks | Warnings |
| --- | --- | ---: | ---: |
| before (observed in UI run log) | Eminem — Lose Yourself | 2 | 1 (`invalid main_data_begin`, underflow 502 bytes) |
| after (live run 2026-11-29, battery) | Lose Yourself | 20 | 20 |
| after (live run 2026-11-29, battery) | Rap God | 20 | 20 |
| after (live run 2026-11-29, battery) | Not Afraid | 20 | 20 |

The live run shows ~1 Symphonia warning per seek persists after the fix. The
pre-roll/reset/fade-in did not remove the demuxer warning; whether it maps to an
audible click is not established by this counter. The counter matches lines
containing `underflow` or `invalid main_data_begin`.

## Fix 2 — Distinguish read/network errors from EOF; count decode errors

**Changed**
- `SymphoniaSource::fill` now classifies `format.next_packet()` failures:
  - `IoError(UnexpectedEof)` → clean EOF (no counter, no retry).
  - any other I/O or demux error → `read_errors += 1`, a `input_error`
    diagnostic event (kind, position, attempt), then up to
    `MAX_READ_RETRIES = 3` reconnects. A reconnect seeks the demuxer back to the
    current decoded position and resets the decoder, so a transient network drop
    no longer ends the track.
  - `decoder.decode()` errors → `decode_errors += 1` and a `decode_error`
    diagnostic event (kind, position); the packet is skipped, playback continues.
- `decoder_input_ended` now carries `read_errors`, `decode_errors`, `recoveries`
  and `position_ms`.
- Counters exposed via `read_errors()`, `decode_errors()`, `recoveries()`,
  `position()`.

**Risk**
- A persistent transport failure now costs up to 3 reconnects (~300 ms sleep) before
  the track ends, instead of ending immediately.
- Reconnect uses an accurate seek, which may re-decode a small window.

**Revert**
- `git revert <commit>`.

**Verification**
- `cargo test --lib`: 73 passed, 0 failed (5 network tests ignored).
- New unit test `truncated_stream_is_clean_eof_not_read_error`.
- `cargo fmt`, `npm run build`: pass.

## Fix 3a — Range read-ahead and 401/403 link refresh (mechanism)

**Changed**
- `HttpRangeReader::new_with_options(url, pool, seek_margin, refresher, prefetch_blocks)`.
- Keeps up to `prefetch_blocks` (default 2, `audio.prefetch_blocks`) 512 KiB blocks
  ready ahead of playback; a block is served from the queue when it covers the
  current position.
- On `401`/`403` the reader calls the injected `UrlRefresher`, swaps the URL and
  retries the **same byte range** (bounded by `MAX_RETRIES`). A mid-block body
  abort is retried as well.
- `AudioConfig.prefetch_blocks` added (default 2).

**Risk**
- Read-ahead runs inline on the decoder thread (not a separate thread), so a slow
  prefetch can delay the next block.
- **Production passes `refresher: None` for now**, so a real expired Yandex link
  still ends playback. Wiring the resolver is Fix 3b.

**Revert**
- `git revert <commit>` or set `audio.prefetch_blocks = 0`.

**Verification**
- `cargo test --lib`: 73 passed, 0 failed (6 ignored).
- Mock test `prefetch_and_expired_link_recovery` is `#[ignore]`: the system proxy
  intercepts `127.0.0.1`, so it needs a no-proxy client to run.
- `cargo fmt`, `npm run build`: pass.

## Fix 3b — Wire the production link resolver

**Changed**
- `AppState` now builds a `UrlRefresher` from the real `MusicSource`: it resolves
  the current `track_id` to a fresh URL when a stream answers `401`/`403`.
- The current track id is shared with the engine (`Arc<Mutex<String>>`) and set on
  every `Play`; the refresher is passed through `AudioEngine` → `EngineState` →
  `start_decoder_session_with_loudness` → `HttpRangeReader`.
- Refresh is rate-limited to one per 5 s and logs `stream_link_refresh` without
  URLs or tokens.

**Risk**
- `resolve` is async and is called with `block_on` from the decoder thread; a slow
  resolver blocks that thread briefly (bounded by the HTTP client timeout).
- If the resolver fails, the reader still ends the track (no infinite retry).

**Revert**
- `git revert <commit>`.

**Verification**
- `cargo test --lib`: 73 passed, 0 failed (6 ignored).
- `cargo fmt`, `npm run build`: pass.
- Live 401-mid-track behaviour not exercised (needs a real expired link).

## Audio fix 4 — larger ring + prebuffer after seek (underrun 0.4–0.7 s)

**Root cause (from `playback.jsonl`):** all 20 underruns were `after seek`
(seek 12–730 ms earlier), buffer 0, Range 150–354 ms, no input errors. The ring
was flushed on seek and output resumed before the decoder refilled it.

**Changed (config `[audio]`, defaults)**
- `ring_seconds` 4 → 12.
- `seek_fill_ms` 300: output emits silence (not counted as underrun) until this
  much is buffered after a seek.
- `start_fill_ms` 1000 (reserved for track start).

**Risk**
- Slightly longer silence after a seek (up to ~300 ms) instead of a click.
- More memory for the ring (~12 s PCM).

**Revert**
- `git revert <commit>` or set `ring_seconds = 4`, `seek_fill_ms = 0`.

**Verification**
- `cargo test --lib`: 73 passed.
- Live before/after underrun count not measured yet.

## UI fix 1 — pause background when hidden; optional low-FX background

**Changed**
- `gradient-canvas.ts`: the RAF loop stops when `document.hidden` or the window
  loses focus, and resumes on `visibilitychange`/`focus`. Visually neutral.
- Optional low-FX mode behind `localStorage["ui-lowfx"] = "1"` (default off):
  caps the background to ~30 fps and renders it at half resolution, stretched by
  CSS. Default behaviour is unchanged.

**Risk**
- Low-FX can show banding/soft edges; it is off by default and needs a visual
  check before enabling.
- Pausing on blur means the background freezes while the window is unfocused.

**Revert**
- `git revert <commit>` or clear `ui-lowfx`.

**Verification**
- `npm run build` (tsc) passes.
- Benchmark (debug, 1100×720, DPR 1, outlet, one run):
  - pause: CPU 1,99%, rAF 6,9/7,1 ms;
  - queue+Next: CPU 28,99% (WebView 27,4%), rAF median 7,0 ms, p99 41,7/48,9 ms;
  - playback+seek: CPU 12,30%, rAF 13,9/20,8 ms.
- The focused-CPU target is not met: queue/Next is the hotspot (WebView ~27%).
  This fix is visually neutral and does not change focused numbers; the next
  changes must target cover/queue work.