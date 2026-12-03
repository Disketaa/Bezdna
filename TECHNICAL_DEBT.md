# Technical Debt

## Dive / Wave Validation

- Stage 10 is not complete until the full automated suite and real playback for
  Video Game Soundtrack, Indie Rock / Alternative, and Breakcore / Jungle are
  verified. Capture 20 consecutive recommendations per direction, including
  context compatibility, origin, and discovery reason, and compare with the
  baseline at `1076895`.
- Existing v1 fatigue records that cannot be reconstructed exactly from
  listening history are retained rather than guessed. They can still contain
  the old inflated totals, and the migration does not automatically retry those
  records after writing v2. The v1 backup is retained.
- Identifying the same composition across different titles remains open:
  transliteration, ambiguous names such as "Eva 2.0", other artists' remixes,
  and reissues require reliable evidence to avoid merging unrelated tracks.
- Historical variant records are not reconstructed into recording groups; old
  snapshots lack the per-version timestamps needed for the shared cooldown.
- Validate recording MBID lookup and selective asynchronous ListenBrainz genre
  enrichment end-to-end on real Yandex tracks during playback.
- Long-duration stability testing: RAM and CPU over extended playback sessions.
