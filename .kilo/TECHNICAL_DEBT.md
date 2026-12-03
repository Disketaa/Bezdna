# Technical Debt
## Dive / Wave Validation
- Stage 10 is not complete until the full automated suite and real playback for
  Video Game Soundtrack, Indie Rock / Alternative, and Breakcore / Jungle are
  verified. Capture 20 consecutive recommendations per direction, including
  context compatibility, origin, and discovery reason, and compare with the
  baseline at `1076895`.
- Identifying the same composition across different titles remains open:
  transliteration, ambiguous names such as "Eva 2.0", other artists' remixes,
  and reissues require reliable evidence to avoid merging unrelated tracks.
- Validate recording MBID lookup and selective asynchronous ListenBrainz genre
  enrichment end-to-end on real Yandex tracks during playback.
- Long-duration stability testing: RAM and CPU over extended playback sessions.
- Queue navigation must not regenerate recommendations: any click or Previous/Next
  on an existing occurrence preserves Anchor, Candidate Pool and the whole queue.
  New recommendations are requested only after the last track of the current queue
  starts playing. Subagent work is in progress; verify rapid navigation and refill
  races before closing.
- Diagnose high CPU usage (~30%) when the application is minimized or another
  application is fullscreen; check audio engine ticks, prefetch loops and glow
  animations when not visible.
