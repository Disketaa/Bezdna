# Bezdna: Project Map
Desktop music player: TypeScript + Vite frontend and Tauri + Rust backend. Recommendations are **Dive**. Legacy `radio_*` is a separate pipeline; audio streams and third-party APIs use their own terminology.

## Frontend
- `index.html` -> `src/main.ts`: creates screens and components; coordinates search, playback, queue, Dive, appearance and Tauri events. Start here to trace interactions.
- `src/views/{explore-view,search-view,settings-view}.{ts,css}`: screens. `settings-fields.ts` and `settings-search.ts`: settings definitions and search. `layout.css`: sidebar, titlebar, content and dock layout.
- `src/components/`: custom elements using `src/core/component.ts` and adjacent CSS. Player: `dive.ts` (queue/player view), `playback-dock.ts`, `now-playing.ts`, `transport-controls.ts`, `track-progress.ts`, `volume-control.ts`. Track UI: `music-card.ts`, `track-row.ts`, `track-list.ts`, `album-cover.ts`, `album-metadata.ts`.
- `src/core/ipc.ts`: typed Tauri commands and events. `src/core/playback-queue.ts`: queue intents, serialized mutations and revision-conflict retries. `queue-navigation.ts`, `shuffle-queue.ts`, `virtual-queue.ts`: navigation and virtualization.
- `src/assets/translations.ts` and `src/core/i18n.ts`: EN/RU strings, interpolation and pluralization. Add UI text to both languages. Tooltips use `data-tooltip`, not native `title`.

## Design
- `src/styles/tokens.css`: typography, spacing, colors, radii, dimensions and motion; use tokens instead of literal hex, `px` or `rem` in other CSS. `base.css`: global styles and focus. Preserve the existing dark visual language.
- `src/core/appearance-settings.ts` and `src/views/settings-fields.ts`: appearance preferences; `applyAppearance` in `src/main.ts` applies them. `src/core/averagecolor.ts` extracts cover colors for adaptive accent.
- `src/components/gradient-canvas.ts`, `album-cover.ts`, `pause-spectrum.ts`: visual effects. `src/core/reveal.ts` and `src/styles/{reveal-outline,glint,ambient-glow,reactive-outline}.css`: interaction effects. Respect reduced motion and `src/core/visual-visibility.ts` when adding animation.
- `src/components/modal-dialog.ts`: shared modal, focus trap and Escape handling. `window-titlebar.ts` handles the custom window frame; native window settings are in `src-tauri/tauri.conf.json`. Shared styles: `src/styles/{surface-button,range,modal-content,confirmation}.css`.

## Backend and Audio
- `src-tauri/src/lib.rs`: configuration, `AppState`, SQLite, providers, audio and Tauri command registration. `commands.rs`: IPC boundary. `http_pool.rs`: shared HTTP clients; `error.rs`: backend errors.
- `src-tauri/src/sources/mod.rs`: `MusicSource`, `Track` and stream metadata. `router.rs` routes `ym:` to Yandex and `sc:` to SoundCloud; implementations are `yandex.rs` and `soundcloud.rs`. `auth.rs` stores Yandex credentials in the OS keyring.
- `src-tauri/src/audio/mod.rs`: audio commands, playback state, prefetch slot, decoder setup and crossfade. `http_reader.rs`: progressive HTTP range reader; `hls_reader.rs`: HLS sessions and segments; `symphonia_source.rs`: decoding; `ring_buffer.rs`: PCM buffering; `loudness.rs`, `peaks.rs`, `diagnostics.rs`: loudness, visualizer and diagnostics.
- Flow: `play_track` resolves the stream or consumes a prefetch matching the track and queue entry -> decoder -> PCM ring -> audio output -> `player:state` / `player:peaks`. Backend generations reject stale play/prefetch work; the frontend uses `play_seq` to ignore stale player events. Progressive playback can reuse initial bytes, and Yandex URLs have a bounded lifetime. Never block the audio callback on network I/O. Check `commands.rs` before changing authorization, prefetch or URL expiry.
- `src-tauri/src/queue/mod.rs`: authoritative playback queue with entry IDs and revisions. It is separate from legacy radio and Dive's internal buffer. Preserve manual queue priority. Keep track identity, queue entry ID and playback occurrence ID distinct. Replaying a single queue entry can produce multiple valid playback occurrences.

## Dive Pipeline
1. IPC in `commands.rs` builds a seed; `recommendations/dive/state.rs` defines seed, session anchor and lifecycle. `dive/controller.rs` owns orchestration, state and asynchronous generation; `dive/persistence.rs` restores state.
2. `dive/refill.rs` coordinates candidate retrieval and backoff. `candidates/engine.rs`, `scheduler.rs`, `strategies/` and `providers/` generate provider-scoped candidates, deduplicate and apply exclusions.
3. `ranking/` scores candidates; `fatigue/` applies listening fatigue and cooldowns; `discovery/` applies context gates and selection. `dive/buffer.rs` manages the internal recommendation buffer. Playback events and feedback feed `intelligence/` and persistence.
4. `recommendations/enrich.rs` and `listenbrainz.rs` enrich metadata; `genre.rs` and `recommendations/intelligence/genre.rs` normalize/classify genres. `trace.rs` and `dive/diagnostics.rs` aid diagnosis; `evaluation/` contains fixtures and simulations.

Keep the original anchor across automatic transitions. Explicit seed changes invalidate stale results. Guard async enrichment with revision/playback context. Provider identity must come from verified metadata. Preserve raw tags for enrichment and future taxonomy updates. Ranking, including GenreRadio relationship scoring, requires taxonomy recognition before a label can serve as genre evidence. Keep thematic categories distinct from musical genres.

## Storage and Checks
- `src-tauri/src/config.rs` is the configuration source of truth; `config.example.toml` may lag behind it. `src-tauri/src/db/mod.rs` owns SQLite schema and migrations. Dive, intelligence, fatigue and playback queue have separate persisted state; account for existing data when changing keys or formats. Do not commit credentials.
- `npm run tauri -- dev`: desktop development. `npm run build`: typecheck, translation/tooltip/token/comment checks, formatting check and Vite build; it does not run tests. `npm run lint`, `npm run format:check`, `npm run format`, `npm run typecheck` are separate commands.
- `node --test`; `cargo test --manifest-path src-tauri/Cargo.toml` (append a filter for focused checks); `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`. Ignored diagnostics may need credentials/network or run for a long time. `bench/README.md` documents benchmark side effects.
- Open work: `.kilo/TECHNICAL_DEBT.md`. Release instructions: `.kilo/commands/release.md`; do not run a local Tauri release build by default. Commit messages are single-line, direct and have no Conventional Commits prefix.

## Engineering Invariants
- Reuse existing systems before introducing new abstractions.
- Never change global recommendation weights without
  regression evidence and measurable justification.
- Automatic recommendations must respect explicit dislikes and manual queue priority. Use `dive/artist_diversity.rs` with projected playback occurrences for artist diversity. Reuse `fatigue/track.rs` and the Dive scheduling checks for composition matching.
- Every Discovery fallback tier, including `Degraded`, must preserve recording cooldown and scheduled composition restrictions. Leave the buffer short when no eligible candidate remains. Earlier queue entries are governed by timestamped cooldown, and a temporary cooldown must not permanently remove a candidate.
- Distinguish candidate acceptance from actual queue insertion.
- Do not treat passing unit tests as proof of live behavior.
- Close technical debt only after verifying its acceptance
  criteria. Do not silently expand the task scope.

## Comment Policy

- Comment only if the code cannot explain itself. Prefer clear names and
  structure over explanatory comments.
- Protected comments (must not be auto-removed or reformatted): Rustdoc/JSDoc,
  license/copyright headers, compiler/linter directives, SAFETY and lock-order
  explanations, invariants and transaction boundaries, public API guarantees,
  mathematical formulas/units/domain constants, compatibility workarounds,
  examples and documentation links.
- Documentation syntax is preserved, but it is not automatically semantically
  useful: redundant Rustdoc/JSDoc may still be reported by the audit.

### Compact Comment Style (Phase 2)

Single-line ordinary comments:
```
// Preserve the queue revision.
```

Multiline ordinary comments:
```
/* Preserve the lock acquisition order.
Never await while holding the transaction guard. */
```

External Rust documentation and applicable JSDoc:
```
/** Reserves a candidate without consuming its buffer entry.
The reservation remains valid until the queue revision changes. */
```

Internal Rust module documentation:
```
/*! Transactional queue management.
Preserves playback occurrence identity. */
```

CSS:
```
/* Playback controls */
```

Rules:
- Opening and closing delimiters share lines with content.
- No decorative gutter stars.
- No extra indentation beyond surrounding code's base indentation.
- No unnecessary empty lines inside or between ordinary comments.
- No consecutive ordinary `//` lines when one compact block is appropriate.
- Prefer compact block documentation over chains of Rustdoc line comments.
- Never convert TypeScript triple-slash directives into block comments.
- Preserve meaningful Markdown paragraphs, examples, formulas and structured documentation.

Trailing comments are forbidden. Move useful trailing comments above their
associated code only when attachment and syntax can be preserved.
Exempt position-sensitive directives.

Split comments are forbidden. Merge into one compact block comment.
Do not merge comments belonging to different declarations, documentation
scopes or semantic contexts.

Decorative separators and banners (`---`, `=====`, `*****`, `--- Phase N ...`)
are detected and forbidden. Remove when unequivocally safe. Preserve meaningful
headings as ordinary comments without decoration.

Comments inside functions are an audit signal, not independently a violation.
Report narration of obvious operations, comments repeating names, tutorial-style
steps, artificial section headers, AI implementation narration. Preserve local
invariants, lock ordering, non-obvious workarounds, safety constraints,
mathematical and domain-specific reasoning.

- Consecutive compatible line comments form one logical comment block for the
  length budget (3 content lines for TS/JS/Rust, 6 for CSS) and split-comment
  checks.
- No trailing comments (comment sharing a line with code).
- No split comments (two comment blocks separated only by a blank line).
- No Cyrillic in comments - write comments in English.
- Tooling: `npm run check:comments` (C001-C009 lint), `npm run format:comments:check`
  (formatter check), `npm run format:comments` (formatter write), `npm run audit:comments`
  (read-only semantic audit), `npm run test:comments` (toolchain tests).
- Comments are not general English-language detection; Cyrillic detection is
  specific to Cyrillic characters only.
