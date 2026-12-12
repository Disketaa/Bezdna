# Technical Debt
Open work. Passing mocked tests does not establish live provider reliability.

## 1.3 — Recommendation Reliability and Intelligence
### P0 — Queue replenishment and playback identity
- Verify live Dive recovery after starvation and transient provider failures.
  Confirm that a recovered buffer populates the authoritative queue without a
  skip and that rapid navigation does not reinsert the current recording.
  Audit the cooldown-excluded exception to the low-yield retry limit.
- Eliminate timing-dependent failures in `slow_failed_and_recovery`. Phase 8.4
  reported both 10/12 and 12/12 filled slots in different runs. Establish a
  deterministic regression test without weakening the existing assertions.

### P0 — Session compatibility and evaluation
- Audit the context gate, fallback tiers and genre evidence before tuning ranking.
  Live sessions reject many plausibly related tracks while accepting weaker matches.
  For example, the Monetochka session rejects other tracks by Monetochka and
  related artists on context grounds. Establish whether metadata quality,
  classification, confidence or scoring is responsible. Do not simply lower all
  thresholds or bypass artist diversity to fill the queue.
- Separate musical compatibility from personalized ranking. Evaluate genre and
  semantic evidence, artist/track relationships and confidence-aware language
  affinity. Familiarity or popularity should not alone justify an incompatible
  recommendation. Preserve the explicit strict SourceLanguage preset.
- Audit simulation methodology before calibrating weights or thresholds. Verify
  persona behavior, catalogue representativeness, ground-truth labels, feedback
  assumptions, leakage and reproducibility. Use matched baselines and report
  relevance, novelty, diversity, repeat rate, fill, starvation, latency and request
  cost. Synthetic relevance scores are not proof of listener satisfaction.
- Revalidate the Phase 8 live behavior after the queue fixes. The latest mocked
  sparse-pool benchmark fills 90% of slots, below the provisional 95% target.
  Live playback also shows occasional transitions above five seconds; distinguish
  audio initialization, provider latency, lock contention and recommendation waits.
  Measure actual playback and recommendation latency separately.

### P1 — Language, metadata and retrieval
- Validate LRCLIB/whatlang language classification on real tracks, including mixed,
  short, repetitive, missing and instrumental lyrics. Measure false positives,
  coverage, ambiguity, retry behavior and lookup latency for both anchors and
  candidates. Preserve the distinction between unresolved language and a confirmed
  mismatch. Never persist lyrics text; network errors must not become missing-lyrics
  cache entries.
- The current strict SourceLanguage policy blocks automatic publication while the
  anchor is unresolved and accepts confirmed matching languages or explicitly
  instrumental candidates for a known-language anchor. Instrumental anchors may
  admit any language. Unknown candidates are not neutral eligible candidates in
  this preset. Manual playback must remain independent. Evaluate confidence-aware
  language affinity in flexible modes without weakening strict mode.
- Measure the live quality and yield of language-constrained Yandex Rotor retrieval
  and alternative retrieval scopes. A provider language constraint is not proof
  of track language or musical compatibility. Audit partial failures, exhaustion
  classification, pagination, request budgets and negative-cache behavior.
- Validate recording MBID lookup and selective asynchronous ListenBrainz genre
  enrichment end-to-end on real Yandex tracks. Measure metadata confidence and
  distinguish recording-level evidence from broad artist-level genre labels.
- Validate existing popularity, genre-affinity and discovery presets using matched
  scenarios and real settings interactions. Check anchor stability, missing data,
  automatic-transition drift, future-only rebuilding and preservation of manual,
  pinned and current entries. Measure popularity-enrichment latency, artist-ID
  conversion, coverage, request volume and failures; unknown signals remain neutral.
  Do not assume synthetic A/B results establish real provider behavior.
- Investigate remaining cross-title composition identification cases, including
  transliteration, ambiguous names such as "Eva 2.0", other artists' remixes and
  reissues. Existing composition cooldowns do not establish reliable identity across
  all such variants. Avoid merging unrelated tracks based on title alone.
- Investigate repeated TrackRadio recommendations across restarts and explicit
  anchor reuse. Buffered exposure is a soft penalty, not a playback occurrence.
  Confirm actual playback events and track identities before changing cooldowns.

### P1 — Audio intelligence and comparative validation
- Research and benchmark local audio feature extraction and embeddings before
  adopting a model. Evaluate musical similarity, model and weight licensing,
  inference latency, CPU/RAM, cache size and compatibility with supported systems.
  Introduce hybrid audio/metadata ranking only if it improves measured quality.
- Capture at least 20 consecutive recommendations per representative direction:
  Video Game Soundtrack, Indie Rock / Alternative and Breakcore / Jungle, plus
  Russian-language, multilingual and sparse-metadata sessions. Record context
  compatibility, retrieval origin, fallback reason, language, diversity and actual
  playback outcomes. Compare with a frozen, versioned baseline; retain `1076895`
  as a historical reference where comparable. Include rapid skipping, anchor changes,
  restart, provider failure and automatic recovery. Run the full evaluation suite
  explicitly, separately from routine quality gates.

## 1.4 — Architecture and Performance
- Decompose `src/main.ts` into focused modules. Preserve
  queue authority, transaction boundaries, lock ordering, reservation semantics,
  public IPC contracts and existing test coverage. Avoid unrelated rewrites.
- Persist playback occurrence history across restarts where required for diversity
  and fatigue. Queue entry identity alone is not occurrence identity; legitimate
  replays must remain separate events. Audit crash consistency and persistence
  failures without claiming exactly-once behavior across crashes.
- Profile per-component rendering cost and long-session RAM and CPU in WebView2.
- Add end-to-end coverage across the Tauri IPC boundary for playback authorization
  and stale player events.
- Profile SQLite access, cache eviction and recommendation work under extended
  playback. Optimize measured bottlenecks rather than applying speculative tuning.
- Measure physical SQLite and WAL writes during cursor changes in a release
  build. The current write still stores the full queue JSON. Investigate smaller
  writes if write amplification warrants a storage change. Preserve restart
  recovery, conflict retries and failure atomicity. See `bench/README.md`.
- Capture at least 100 live playback transitions per provider. Use the prefetch
  summary in `bench/README.md` for hit rate and engine initialization. Also
  measure time until audible playback, underruns and recommendation wait
  separately for cold starts and prefetch hits.
- Capture p95 periodic session save time in WebView2 on 10, 100 and 999 entries.
  Target under 1 ms for payload preparation at 999 entries. Validate live
  restart with repeated tracks and a legacy session.
