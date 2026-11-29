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
| after | all three | 20 each | pending live run (network) |