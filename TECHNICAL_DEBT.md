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
- Deduplicated candidates retain only one Similar Artists relationship proof;
  candidates with several source artists may lose additional valid evidence.
- Existing v1 fatigue records that cannot be reconstructed exactly from
  listening history are retained rather than guessed. They can still contain
  the old inflated totals, and the migration does not automatically retry those
  records after writing v2. The v1 backup is retained.
- Original and remix titles containing version descriptors can produce
  different base-recording keys, so cross-version fatigue is not guaranteed.
- Enrichment freshness in the frontend is checked through separate IPC calls;
  the enrichment response does not report whether the backend applied it.
- Proxy settings were deliberately removed by the user. Do not restore them as
  a regression fix; deployments requiring an application-specific proxy no
  longer have the former `sources.proxy` / `BEZDNA_PROXY` configuration.
- ListenBrainz genre enrichment now falls back to metadata lookup without an
  input MBID, accepting tags only after normalized artist/title/version and
  available duration checks. Cached metadata is applied before Wave ranking;
  network enrichment is limited to the highest-ranked candidates and the
  remaining refill request budget. The current-track lookup retains its
  1.5-second debounce to avoid requests for transient tracks during rapid skips.
  Stage 10 still needs to validate these paths with the full tests and playback.
## Stage 10 status

Stage 10 is technically passed but awaits user validation. Automated checks:
- Rust lib tests: 206 passed, 0 failed, 12 ignored (ignored tests require
  credentials/network or are long-running representative comparisons).
- Frontend tests: 68/68 passed.
- TypeScript typecheck, production build, strict Clippy: passed.
- Live Yandex smoke test: Wave Active, 4 future tracks, stream URL resolved.
- Simulation suite: stopped at 350/484 runs (72%) by user request due to long
  runtime; representative Day30 FullBezdnaWave comparison passed with identical
  track traces and metrics after journal optimization (~30% faster on sample).

Outstanding user validation:
- Real playback validation for three genre directions: Video Game Soundtrack,
  Indie Rock / Alternative, Breakcore / Jungle. Capture 20 consecutive
  recommendations per direction with context compatibility, origin, discovery
  reason; compare with baseline at `1076895`.
- Search and validate recording MBID for Yandex tracks so ListenBrainz
  microgenre enrichment can be enabled safely.
- Selective asynchronous enrichment of candidates (Wave queue prefetch
  implemented; MBID-backed ListenBrainz path remains limited).
- Long-duration stability testing: RAM and CPU over extended playback sessions.
