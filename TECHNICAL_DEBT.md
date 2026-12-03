# Technical Debt

## Dive / Wave Validation

- Stage 10 is not complete until the full automated suite and real playback for
  Video Game Soundtrack, Indie Rock / Alternative, and Breakcore / Jungle are
  verified. Capture 20 consecutive recommendations per direction, including
  context compatibility, origin, and discovery reason, and compare with the
  baseline at `1076895`.
- Artist-only anchors do not carry a provider-qualified artist identity. Their
  IDs are not passed to provider strategies when the provider cannot be proven,
  and profile-based seeds can consequently dominate. Track-radio seeds also
  need explicit provider validation. Do not infer the provider from the active
  provider or from the artist name.
  The current Artist Radio UI uses the current track as its seed, retaining the
  track and genre context rather than constructing an artist-only anchor.
- Existing v1 fatigue records that cannot be reconstructed exactly from
  listening history are retained rather than guessed. They can still contain
  the old inflated totals, and the migration does not automatically retry those
  records after writing v2. The v1 backup is retained.
- Identifying the same composition across different titles remains open:
  transliteration, ambiguous names such as "Eva 2.0", other artists' remixes,
  and reissues require reliable evidence to avoid merging unrelated tracks.
- Historical variant records are not reconstructed into recording groups; old
  snapshots lack the per-version timestamps needed for the shared cooldown.
- Proxy settings were deliberately removed by the user. Do not restore them as
  a regression fix; deployments requiring an application-specific proxy no
  longer have the former `sources.proxy` / `BEZDNA_PROXY` configuration.
- Validate recording MBID lookup and selective asynchronous ListenBrainz genre
  enrichment end-to-end on real Yandex tracks during playback.
- Long-duration stability testing: RAM and CPU over extended playback sessions.
