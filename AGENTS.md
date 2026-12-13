# Bezdna: Project Map
Desktop music player: TypeScript + Vite frontend and Tauri + Rust backend. Recommendations are **Dive**. Audio streams and third-party APIs use their own terminology.

## Frontend
- `index.html` -> `src/main.ts`: coordinates playback, queue, Dive, headless search and settings state, and Tauri events. Supporting logic includes `src/core/{dive-coordinator,session-storage}.ts`. Start here to trace interactions.
- The `redesign` branch reset the previous visual layer. `src/modules/dock.ts` composes playback controls and the queue; `src/modules/main-artwork.ts` owns the main cover and reactive artwork. Both are mounted through `src/modules/application-visuals.ts` in development and production. `src/ui/components/queue-strip.ts` owns the virtualized strip; `src/ui/primitives/` owns its reusable controls.
- `src/modules/image-resources.ts` shares image leases and handles asynchronous image lifetimes. `src/modules/artwork-{background,glow,peaks}.ts` support cover effects. `src/dev/` contains the component gallery, layout inspector and diagnostics.
- `src/core/ipc.ts`: typed Tauri commands and events. `src/core/playback-queue.ts`: queue intents, serialized mutations and revision-conflict retries. `queue-navigation.ts` and `shuffle-queue.ts` handle navigation and shuffle; strip virtualization is in `src/ui/components/queue-strip.ts`.
- `src/assets/translations.ts` and `src/core/i18n.ts`: EN/RU strings, interpolation and pluralization. Add UI text to both languages. Use the button tooltip API, not native `title`.

## Design
- `src/design/{tokens,colors,typography}.css` owns the design system. Follow `docs/ui-foundation.md` for token and component ownership; preserve the existing dark visual language. `src/core/averagecolor.ts` extracts adaptive cover colors.
- `src/modules/main-artwork.ts` and the artwork modules own reactive effects; respect reduced motion, visibility and resource cleanup. The development layout inspector is `src/dev/layout-inspector.ts`; its active state is reflected on the document root.
- `src/modules/titlebar.ts` owns the redesigned titlebar; native window settings are in `src-tauri/tauri.conf.json`.

## Queue performance context
- At `c4b8242`, `refreshDock` invokes `updateQueue` for player refreshes; the dock serializes queue fields to detect changes. The strip virtualizes cards with overscan, but recomputes geometry and reads layout during scrolling. Image completion resets the full strip item list, while offscreen image leases are released immediately.
- Preserve queue entry identity, revision and playback cursor semantics when optimizing. Test queue mutation, rapid reverse scrolling and disposal; measure image churn before adding retention. Main artwork currently reaches the queue through a DOM query for bass intensity. Scroll interpolation currently uses a fixed per-frame factor.
- Requested performance work includes 10, 100 and 999 entry measurements for DOM nodes, renderer task and frame timing, image requests and memory. Existing benchmarks in `bench/README.md` do not establish these queue-specific results. Do not claim live gains without measurements.

## Backend and Audio
- `src-tauri/src/lib.rs`: configuration, `AppState`, SQLite, providers, audio and Tauri command registration. `commands/` (`mod,search,playback,window,feedback,dive`): IPC boundary. `http_pool.rs`: shared HTTP clients; `error.rs`: backend errors.
- `src-tauri/src/sources/mod.rs`: `MusicSource`, `Track` and stream metadata. `router.rs` routes `ym:` to Yandex and `sc:` to SoundCloud; implementations are `yandex.rs` and `soundcloud.rs`. `auth.rs` stores Yandex credentials in the OS keyring.
- `src-tauri/src/audio/mod.rs`: audio commands, playback state, prefetch slot, decoder setup and crossfade. `http_reader.rs`: progressive HTTP range reader; `hls_reader.rs`: HLS sessions and segments; `symphonia_source.rs`: decoding; `ring_buffer.rs`: PCM buffering; `loudness.rs`, `peaks.rs`, `diagnostics.rs`: loudness, visualizer and diagnostics.
- Flow: `play_track` resolves the stream or consumes a prefetch matching the track and queue entry -> decoder -> PCM ring -> audio output -> `player:state` / `player:peaks`. Backend generations reject stale play/prefetch work; the frontend uses `play_seq` to ignore stale player events. Progressive playback can reuse initial bytes, and Yandex URLs have a bounded lifetime. Never block the audio callback on network I/O. Check `commands/playback.rs` before changing authorization, prefetch or URL expiry.
- `src-tauri/src/queue/mod.rs`: authoritative playback queue with entry IDs and revisions. It is separate from Dive's internal buffer. Preserve manual queue priority. Keep track identity, queue entry ID and playback occurrence ID distinct. Replaying a single queue entry can produce multiple valid playback occurrences.

## Dive Pipeline
1. IPC in `commands/dive.rs` builds a seed; `recommendations/dive/state.rs` defines seed, session anchor and lifecycle. `dive/controller/` (`mod,language,refill,selection,reservation,playback_sync,popularity,diagnostics`) owns orchestration, state and asynchronous generation; `dive/persistence.rs` restores state.
2. `dive/refill.rs` coordinates candidate retrieval and backoff. `candidates/engine.rs`, `scheduler.rs`, `strategies/` and `providers/` generate provider-scoped candidates, deduplicate and apply exclusions.
3. `ranking/` scores candidates; `fatigue/` applies listening fatigue and cooldowns; `discovery/` applies context gates and selection. `dive/buffer.rs` manages the internal recommendation buffer. Playback events and feedback feed `intelligence/` and persistence.
4. `recommendations/enrich.rs` and `listenbrainz.rs` enrich metadata; `genre.rs` and `recommendations/intelligence/genre.rs` normalize/classify genres. `trace.rs` and `dive/diagnostics.rs` aid diagnosis; `evaluation/` contains fixtures and simulations.

Keep the original anchor across automatic transitions. Explicit seed changes invalidate stale results. Guard async enrichment with revision/playback context. Provider identity must come from verified metadata. Preserve raw tags for enrichment and future taxonomy updates. Ranking, including GenreRadio relationship scoring, requires taxonomy recognition before a label can serve as genre evidence. Keep thematic categories distinct from musical genres.

## Storage and Checks
- `src-tauri/src/config.rs` is the configuration source of truth; `config.example.toml` may lag behind it. `src-tauri/src/db/mod.rs` owns SQLite schema and migrations. Dive, intelligence, fatigue and playback queue have separate persisted state; account for existing data when changing keys or formats. Do not commit credentials.
- `npm run tauri -- dev`: desktop development. `npm run build`: typecheck, translation/tooltip/token/comment checks, formatting check and Vite build; it does not run tests. `npm run lint`, `npm run format:check`, `npm run format`, `npm run typecheck`, `npm run lint:aux` are separate commands.
- `npm run check:quick`: fast formatting, typecheck, JS/CSS lints. `npm run check`: full quality gate (lints, regular tests, build; skips heavy `evaluation::` simulations). `npm run check:simulation`: recommendation simulations. `npm run check:full`: `check` + `check:simulation`.
- `npm test`: frontend and comment tests. Use `npm run test:frontend` or `npm run test:comments` for focused checks.
- `cargo test --manifest-path src-tauri/Cargo.toml --lib`: Rust tests. Append a filter for focused checks.
- `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`: strict Rust lint.
- `npm run audit`, `cargo machete`, `npx knip`: dependency audits. Verify reported findings before removing dependencies or exports.
- Ignored diagnostics may require credentials, network access or long execution times. `bench/README.md` documents benchmark side effects.
- Open work: `.kilo/TECHNICAL_DEBT.md`. Release instructions: `.kilo/commands/release.md`; do not run a local Tauri release build by default. Commit messages are single-line, direct and have no Conventional Commits prefix.

## Engineering Invariants
- Reuse existing systems before introducing new abstractions.
- Never change global recommendation weights without regression evidence and measurable justification.
- Automatic recommendations must respect explicit dislikes and manual queue priority. Use `dive/artist_diversity.rs` with projected playback occurrences for artist diversity. Reuse `fatigue/track.rs` and the Dive scheduling checks for composition matching.
- Every Discovery fallback tier, including `Degraded`, must preserve recording cooldown and scheduled composition restrictions. Leave the buffer short when no eligible candidate remains. Earlier queue entries are governed by timestamped cooldown, and a temporary cooldown must not permanently remove a candidate.
- Distinguish candidate acceptance from actual queue insertion.
- Do not treat passing unit tests as proof of live behavior.
- Close technical debt only after verifying its acceptance criteria. Do not silently expand the task scope.
- Preserve strict SourceLanguage eligibility in production. Evaluation fixtures unrelated to language may explicitly use Flexible affinity.
- Keep esbuild as a test-only dependency. Production builds use Vite, Rolldown, Oxc and Lightning CSS.
- Do not upgrade dependencies solely for version freshness. Check compatibility, dependency duplication and security advisories.

## Comment Policy
- Explain why, not what. Use English and keep prose within 100 columns including indentation and delimiters.
- Use one `//` line or a compact block at base indentation. No banners, trailing comments, or split prose. Keep native syntax in other languages.
- Preserve directives, licenses, doc rendering, formulas and safety contracts. Do not equate a formatter skip with compliance.
- Check with `npm run check:comments`; preview formatting with `npm run format:comments:check`.

## UI development rules
- Inspect `src/ui/registry.json` before implementing UI and reuse approved components.
- Do not invent tokens, visual variants or component implementations without authorization.
- Develop components in the gallery first and register every supported variant and state.
- A maintainer must approve designs explicitly; agents must never approve their own designs.
- Never bypass UI lint rules to complete a task.
- Follow the ownership boundaries documented in `docs/ui-foundation.md`.
