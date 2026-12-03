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
- Extend Dive popularity presets with artist audience, within-artist popular-track
  rank, and genre-relative artist-audience percentile. Persist unique-artist genre
  observations with metadata confidence; require a configurable minimum sample and
  keep unknown signals neutral. Replace Balanced with backward-compatible Adaptive
  anchored to the session seed, and validate preset behavior with matched Quick
  Evaluation scenarios (anchors, genres, missing data, buffer starvation, no drift
  on automatic transitions). Do not use unverified playCount/likesCount or change
  base ranking weights; UI and Full Evaluation remain out of scope.
- Long-duration stability testing: RAM and CPU over extended playback sessions.
- Dive language affinity uses LRCLIB metadata (artist, title, version and
  duration matched) with `whatlang`; only language, confidence and an
  instrumental/unknown status are cached in SQLite, never lyrics text. Network
  errors are not cached as missing lyrics. The Session Anchor is resolved first
  and its confirmed language rebuilds only unpinned future automatic buffer
  entries. When a candidate language arrives later, already buffered future
  automatic entries are re-checked and confirmed mismatches are removed and
  replenished under strict affinity. Strict affinity excludes confirmed
  language mismatches; unknown and instrumental candidates stay eligible and
  neutral. Real-playback validation
  is still required for both the explicit Session Anchor and candidates. Low
  confidence, short, repetitive, missing and mixed-language lyrics must remain
  unknown; evaluate false positives and coverage before calibrating the current
  score adjustments.
- Preset changes should rebuild only future automatic Dive buffer entries without
  touching the current track or manual queue. Add regression tests and compare
  genre-affinity and discovery presets using representative simulated profiles.
- Investigate repeated TrackRadio recommendations across app restarts and explicit
  Session Anchor reuse. Buffered exposure is a soft penalty, not a playback
  cooldown; confirm actual playback events and track identities before changing
  cooldown behavior.
- Popularity enrichment for non-Balanced presets is awaited during refill; measure
  live latency, provider artist-ID conversion, request volume, and failure handling.
  Existing synthetic A/B results do not validate real provider coverage or latency.
- Restore a passing `npm run build` formatting check without discarding unrelated
  work; validate live settings interactions and the application after rebuilding.
