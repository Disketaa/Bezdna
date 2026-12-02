# Bezdna Wave — Context Relevance & Genre Drift Fix

**Проект:** `C:\Bezdna`  
**Ветка:** `feat/recommendation-wave`  
**Режим:** по этапам, один этап за раз. Для каждого этапа добавлять профильные тесты; запуск тестов — на этапе 10.

---

## Правила работы

- Не переписывать существующий рекомендательный движок.
- Не создавать дубли профиля, очереди, метаданных, жанрового ранкера.
- Не менять текущую композицию автоматически и не ломать ручную очередь.
- Не увеличивать сетевые запросы без лимитов (request budget, backoff сохраняются).
- Не считать проблему закрытой по одним unit-тестам: нужен прогон на реальном воспроизведении.
- Каждый этап = отдельный логический коммит. Добавлять затронутые unit-/frontend-тесты вместе с реализацией.
- Тесты не запускать до этапа 10; до этого допускаются форматирование, typecheck и compile/check.

## Команды проверки

> Профильные фильтры запускаются по мере выполнения этапов; ниже также перечислены команды финального прогона.

```powershell
# Rust
cargo test --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml <фильтр>
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# TypeScript
npm run typecheck
node --test                 # авто-поиск *.test.mjs
node --test src/components/stream.test.mjs   # точечно

# Полная сборка
npm run build
```

`simulation_full_evaluation_suite` writes flushed progress directly to stderr at each simulation run and final suite, so its percentages are visible even under the default Rust test output capture.

---

## Этап 0 — Baseline и карта кода (отложено до этапа 10)

> **Решение:** отдельный baseline не снимаем, чтобы не тратить время. Код «до» доступен в git `HEAD 1076895` — при необходимости сравнение «до/после» делаем из worktree уже на этапе 10.

- [ ] Зафиксировать `git status` / текущий HEAD.
- [ ] (отложено до этапа 10) Прогнать baseline: `cargo test`, `npm run typecheck`, `node --test`.
- [ ] Записать текущее число тестов и известные падения (если есть).
- [ ] Подтвердить реальные точки вызова:
  - [ ] `src-tauri/src/genre.rs` → `normalize_genre`, `alias_map`, `noise_tokens`, `is_genre_like_lower`.
  - [ ] `src-tauri/src/recommendations/enrich.rs` → `GenreEnricher::resolve`.
  - [ ] `src-tauri/src/recommendations/engine.rs` → `RecommendationEngine::enrich_track`.
  - [ ] `src-tauri/src/commands.rs` → `enrich_track_genre`.
  - [ ] `src/main.ts` → `setNowPlaying`, `enrichTrackGenre`, `setManualWaveSeed`, `prepareWaveTrack`.
  - [ ] `src-tauri/src/recommendations/wave/state.rs` → `WaveSeedContext`.
  - [ ] `src-tauri/src/recommendations/wave/controller.rs` → `WaveController`, `set_seed_context`, `enable_with_seed`, `refill_pool_internal`, `on_playback_event`.
  - [ ] `src-tauri/src/recommendations/ranking/scorers/genre.rs` → `GenreScorer`, `is_adjacent_genre`.
  - [ ] `src-tauri/src/recommendations/ranking/{config,scoring,features}.rs`.
  - [ ] `src-tauri/src/recommendations/discovery/{engine,config}.rs` → `select`, `DiscoveryConfig`.
  - [ ] `src-tauri/src/recommendations/candidates/pool.rs` → `CandidatePool`, `PooledCandidate`.
  - [ ] `src-tauri/src/recommendations/candidates/strategies/genre_radio.rs`.
  - [ ] `src-tauri/src/recommendations/trace.rs` → `SeedContext`, `TraceDetail`, `CandidateTraceData`.
  - [ ] `src-tauri/src/recommendations/intelligence/genre.rs` → `classify_genre`, `parent_broad_genre`.
  - [ ] `src-tauri/src/recommendations/evaluation/*` → существующий offline-харнесс для симуляций.
- [ ] Снять baseline-снимок: 20 рекомендаций на каждом из 3 направлений (Video Game / Indie Rock / Breakcore) — до изменений.
- [ ] Записать метрику дрейфа для Test D (доля African Hip-Hop за 100 шагов).

**Готово когда:** есть baseline-цифры и подтверждённые пути вызовов.

---

## ✅ Этап 1 — Нормализация жанров (Задача 1) + Test A — ВЫПОЛНЕНО

**Файлы:** `src-tauri/src/genre.rs`

- [x] Переписать порядок `normalize_genre`:
  1. lowercase;
  2. collapse пробелов (`split_whitespace().join(" ")`);
  3. известные составные теги и алиасы (точное совпадение);
  4. нормализация известных жанров;
  5. только потом проверка шумовых токенов.
- [x] Добавить в `alias_map` (до фильтрации слов):
  - [x] `video game` → `Video Game`
  - [x] `video game music` → `Video Game`
  - [x] `video game soundtrack` → `Video Game` (дополнительно)
  - [x] `game soundtrack` → `Game Soundtrack`
  - [x] `original soundtrack` → `Soundtrack`
  - [x] `atmospheric jungle` → `Atmospheric Jungle`
  - [x] `soundtrack` → `Soundtrack`
- [x] Вынести проверку шума в `is_noise_lower`, добавить `collapse_whitespace`.
- [x] Убедиться, что `official music video` → `None` (шумовые `official` / `video`).
- [x] Не приравнивать `Video Game` к `Ambient`/`Electronic` (это тематическая категория).
- [x] Сохранить `is_genre_like` согласованным с новым порядком.
- [x] Unit-тесты Test A (`recognizes_compound_tags_before_noise_filtering`):
  - [x] `video game` → `Some("Video Game")`
  - [x] `video game music` → `Some("Video Game")`
  - [x] `video game soundtrack` → `Some("Video Game")`
  - [x] `game soundtrack` → `Some("Game Soundtrack")`
  - [x] `original soundtrack` → `Some("Soundtrack")`
  - [x] `dark ambient` → `Some("Dark Ambient")`
  - [x] `atmospheric jungle` → `Some("Atmospheric Jungle")`
  - [x] `official music video` → `None`
- [x] Прогнать `cargo test genre` (один раз, до решения «тесты в конце»): **14 passed, 0 failed, 1 ignored**.
- [x] `cargo fmt -- --check` — чисто.

**Заметки:**
- `normalize_genre` теперь явно следует порядку из ТЗ; `find_alias` срабатывает до `is_noise_lower`, поэтому `video game` выживает, а `official music video` — нет.
- Добавлен `video game soundtrack` как естественный составной тег (сверх таблицы ТЗ) — маппится в `Video Game`.
- `is_genre_like` тоже использует `collapse_whitespace`, чтобы поведение было одинаковым.
- Тестовая сборка один раз упала с `LNK1104` из-за зависшего процесса `bezdna_lib-*.exe`; процесс остановлен, повторный прогон успешен.
- Clippy по изменению не догоняли: прервано по решению «тесты в конце».

**Готово когда:** таблица из ТЗ проходит, существующие тесты `genre.rs` зелёные. ✅

---

## ✅ Этап 2 — Асинхронное обогащение метаданных (Задача 2) + Tests B, C — ВЫПОЛНЕНО

**Файлы:** `src/main.ts`, `src/core/ipc.ts`, `src-tauri/src/recommendations/engine.rs`, `commands.rs`, `wave/controller.rs`, `wave/mod.rs`, `intelligence/mod.rs`, `intelligence/timescale.rs`, `lib.rs`

- [x] Воспроизведение по-прежнему не блокируется на enrichment.
- [x] После `GenreEnricher::resolve` в backend пробрасываются:
  - [x] `track_id` исходного запроса;
  - [x] `playback_id` исходного запроса;
  - [x] `revision` актуального Anchor/seed (для проверки актуальности).
- [x] Добавлен backend-метод применения результата `WaveController::apply_enrichment`:
  - [x] всегда писать в `genre_cache` (существующий `GenreEnricher`);
  - [x] проверять актуальность `revision` + `playback_id`;
  - [x] обновлять метаданные трека в Candidate Pool и в элементах очереди (по provider id, чтобы не терять ремиксы);
  - [x] обновлять Seed Context **только** если результат относится к актуальному seed;
  - [x] обновлять профиль **без** нового события прослушивания (`apply_genre_evidence`, только genre-timescales);
  - [x] переранжировать оставшийся Candidate Pool (существующий `GenreScorer` получает `seed_genres`);
  - [x] при необходимости заменять только unpinned future Wave-треки (текущий, manual и pinned не трогаются).
- [x] Если enrichment опоздал: результат остаётся в кеше, контекст не меняется (`stale = true`).
- [x] `ListeningEvent` ради жанра не создаётся.
- [x] Из `main.ts` убрана ветка, где поздний жанр вызывал `setManualWaveSeed` и сброс будущей очереди.
- [x] `set_seed_context` при повторном выборе того же трека сохраняет уже обогащённые жанры.
- [x] Добавлены `wave_anchor_revision` (команда + IPC) и `anchor_revision` в контроллере.
- [x] Тесты:
  - [x] **Test B** `enrichment_updates_seed_and_replaces_future_buffer`.
  - [x] **Test C** `stale_enrichment_does_not_rewrite_new_anchor`.
- [x] Запуск тестов B/C отложен до этапа 10 (по решению «тесты в конце»).
- [x] `cargo check --all-targets` — чисто.
- [x] `npm run typecheck` — чисто.

**Заметки:**
- Freshness: `revision` сверяется с `anchor_revision`, `playback_id` — с последним записанным playback. Если playback ещё не записан, решает только revision (чтобы не терять легитимный результат).
- `anchor_revision` увеличивается только при смене seed (`set_seed_context`, `enable_with_seed`, смена legacy seed в `refill_if_needed`) и не увеличивается при enrichment — это дополнение того же контекста.
- Вес жанрового свидетельства из enrichment — `0.25`, только long/short-term genres; track/artist affinity не трогаются, чтобы не задвоить прослушивание.
- `refresh_buffer_locked` теперь передаёт `g.seed.genres` в существующий `RankingContext`, поэтому обновлённый Anchor реально влияет на переранжирование.
- Поиск трека в пуле/очереди идёт по `external_refs.external_id` (полный provider id), а не только по canonical key — иначе ремиксы с суффиксом `::remix` не обновились бы.

**Готово когда:** поздний жанр применяется к актуальному seed и не ломает контекст при переключении. ✅ (проверка тестами — этап 10)

---

## Этап 3 — Session Anchor (Задача 3) + Test G

**Файлы:** `src-tauri/src/recommendations/wave/state.rs`, `wave/controller.rs`, `src/main.ts`, `commands.rs`, при необходимости `wave/persistence.rs`

- [x] Добавить `SessionAnchor` (в `WaveSeedContext` или рядом в controller):
  ```rust
  pub struct SessionAnchor {
      pub track_id: Option<String>, // для жанрового Anchor без трека
      pub artist_ids: Vec<String>, // или Vec<BezdnaArtistId>
      pub genres: Vec<String>,
      pub updated_at: i64,
      pub revision: u64,
  }
  ```
- [x] Использовать существующие идентификаторы track/provider и artist credits; artist-radio seed также хранит исходное имя исполнителя.
- [x] Устанавливать/менять Anchor только при:
  - [x] ручном выборе трека;
  - [x] запуске радио по исполнителю;
  - [x] выборе жанра пользователем;
  - [x] явной смене направления;
  - [x] первоначальном выборе предпочтений Cold Start.
- [x] НЕ менять Anchor при:
  - [x] автоматическом переходе к следующему Wave-треку;
  - [x] пополнении Candidate Pool;
  - [x] завершении автоматической композиции;
  - [x] одиночном лайке рекомендации;
  - [x] получении новых кандидатов.
- [x] Async enrichment может **дополнять** жанры существующего Anchor, не создавая новый контекст.
- [x] При смене Anchor: `revision += 1`, отменять устаревшие задачи генерации.
- [x] Автоматические композиции продолжают влиять на Session Profile.
- [x] При завершении сессии — существующие правила Session Lifecycle сохранены.
- [x] Тест **G:** ручное переключение Breakcore → Ambient; Anchor обновлён, устаревший буфер заменён.
- [x] Добавить Test G; запуск — в этапе 10.

**Готово когда:** Anchor меняется только по явным действиям и переживает авто-переходы.

---

## Этап 4 — Contextual Genre Similarity (Задача 4)

**Файлы:** `src-tauri/src/recommendations/ranking/scorers/genre.rs`, `ranking/config.rs`, `intelligence/genre.rs` (иерархия), возможно `genre.rs` (enum)

- [x] Добавить enum:
  ```rust
  pub enum GenreMatch { Exact, Related, BroadMatch, Mismatch, Unknown }
  ```
- [x] Вынести оценки в конфигурацию:
  | Результат | Score |
  |---|---:|
  | Exact | 1.00 |
  | Related | 0.75 |
  | BroadMatch | 0.55 |
  | Unknown | 0.40 |
  | Mismatch | 0.15 |
- [x] Расширить **существующий** `GenreScorer`, не создавать второй ранкер.
- [x] Использовать существующую иерархию `parent_broad_genre` и подтверждённые `is_adjacent_genre` связи.
- [x] Не считать все Electronic-жанры близкими только из-за общего родителя.
- [x] Не придумывать связи между микрожанрами.
- [x] Если у Anchor нет жанров — совместимость нейтральная (не Mismatch).
- [x] Если у кандидата нет жанров, но есть подтверждённая связь с исходным треком/исполнителем — не считать это Mismatch (результат Unknown, кандидат не отбрасывается).
- [x] Не приравнивать отсутствие информации к подтверждённому несовпадению.
- [x] Unit-тесты на каждый `GenreMatch` и на neutral/unknown.

**Готово когда:** `GenreScorer` возвращает типизированный `GenreMatch` и корректные score.

---

## Этап 5 — Anchor Relevance (Задача 5)

**Файлы:** `ranking/scoring.rs`, `ranking/features.rs`, `ranking/scorers/genre.rs`, `ranking/config.rs`, `wave/controller.rs`

- [x] Оставить существующий Original Relevance Score без изменений.
- [x] Дополнительно вычислять:
  ```text
  ContextCompatibility =
      0.60 × GenreCompatibility
    + 0.25 × ArtistRelationship
    + 0.15 × SeedRelationship
  ```
- [x] Все компоненты clamp в `[0, 1]`; нечисловые значения получают нейтральное/неуверенное значение.
- [x] `ArtistRelationship` — только подтверждённые identity IDs или proof от Similar Artists, связанный с Anchor.
- [x] `SeedRelationship` подтверждает Track Radio / Artist Radio / artist-origin только при совпадении seed reference; Genre Radio помогает лишь при неизвестных жанрах.
- [x] `PersonalWave` не получает высокий `SeedRelationship`.
- [x] При отсутствии признака сохраняются нейтральный score и нулевая уверенность.
- [x] Повторяющиеся artist IDs и origins дедуплицируются; одна и та же artist-связь не учитывается повторно в SeedRelationship.
- [x] Добавлен отдельный `Thematic` GenreMatch для Video Game / Soundtrack-подобных категорий.
- [x] Добавлены unit-тесты формулы, границ, подтверждённых отношений, происхождения и thematic match.

**Проверки:** `cargo fmt --check`, `cargo check --all-targets`, `npm run typecheck` — чисто; frontend queue tests — 13 passed. Rust all-target тест был запущен до последнего решения о переносе тестов и его результат не проверялся; новые Rust unit-тесты ожидают этапа 10.

**Дополнительно:** исправляется повторное добавление Wave-трека: при запросе исключаются все записи playback queue и отдельный `currentTrack`; очередь также проверяет canonical key и provider external ref. Поиск через SoundCloud/ListenBrainz не включается и не меняется.

### 2026-12-02 — Этап 5: Anchor Relevance

**Изменено:** `src-tauri/src/recommendations/ranking/{scoring,features,engine,config,mod}.rs`, `src-tauri/src/recommendations/ranking/scorers/genre.rs`, `src-tauri/src/recommendations/wave/{controller,buffer}.rs`, `src-tauri/src/recommendations/models.rs`, `src-tauri/src/commands.rs`, `src/core/{playback-queue.ts,playback-queue.test.mjs}`, `src/main.ts`

- `ScoreBreakdownV2` теперь дополнительно содержит `ContextCompatibility`; формула и компоненты clamp-ятся в `[0, 1]`, а существующий `final_score` не менялся.
- Artist evidence учитывает точные canonical artist IDs и подтверждённые Similar Artists proofs; radio/origin evidence принимается только при совпадении seed reference и provider.
- Повторяющиеся artist IDs/origins не усиливают оценку повторно; совпадение artist identity не засчитывается второй раз как Artist Radio seed evidence.
- Добавлен отдельный `Thematic` GenreMatch для Video Game / Soundtrack-подобных категорий.
- Wave теперь исключает все треки playback queue при запросе следующего; текущий трек учитывается даже если его нет в queue snapshot. Сравнение backend дополнительно использует provider external refs.
- Провайдерная идентификация переиспользует provider prefix; это не включает поиск SoundCloud или ListenBrainz.
- Добавлены тесты формулы/границ/отношений и queue exclusions.

**Проверки:** `cargo fmt --check`, `cargo check --all-targets`, `npm run typecheck` — чисто; frontend queue tests — 13 passed. Новые Rust unit-тесты и прочие Rust tests отложены до этапа 10 согласно последнему решению. Rust all-target тест, запущенный до этого решения, был оставлен без повторного запуска.

**Дальше:** этап 6 — Context Relevance Gate.

**Готово когда:** Context Compatibility считается рядом с Original Relevance и не искажает его.

---

## Этап 6 — Context Relevance Gate (Задача 6) + Tests F, H

**Файлы:** `discovery/engine.rs`, `discovery/config.rs`, `wave/controller.rs`, `candidates/pool.rs`

- [x] Добавить проверку перед окончательным Discovery Selection.
- [x] НЕ удалять неподходящие треки из всего Candidate Pool: отфильтрованные кандидаты не попадают в decisions, а контроллер удаляет из пула только выбранные треки.
- [x] Конфигурируемые пороги:
  - [x] `>= 0.65` — приоритетные рекомендации;
  - [x] `>= 0.45` — допустимые смежные;
  - [x] `< 0.45` — не выбирать автоматически при подтверждённом контексте.
- [x] Экспериментальные рекомендации тоже проходят минимальный контекстный порог.
- [x] Discovery не обходит порог ради квоты новых исполнителей: фильтр применяется до распределения квот.
- [x] Явный лайк кандидата может разрешить более широкое исследование для знакомых категорий; экспериментальные категории исключение не получают.
- [x] Если Anchor неинформативен — не блокировать выдачу (низкая уверенность трактуется нейтрально).
- [x] Тесты:
  - [x] **Test F:** Anchor Indie Rock; Indie Rock и Alternative проходят с разным приоритетом, Russian Hip-Hop отсекается по контексту.
  - [x] **Test H:** House от Breakcore-исполнителя отсекается при уверенном genre mismatch, несмотря на Artist Affinity; сам Candidate Pool не мутируется gate-ом.
- [x] Добавить Tests F/H; запуск — в этапе 10.

**Заметки:**
- `DiscoveryConfig` задаёт пороги `0.65`/`0.45` и минимальную уверенность контекстного свидетельства (`0.15`).
- Совместимость с высокой уверенностью ниже `0.45` не попадает в выбор; неизвестный/неинформативный контекст не блокируется.
- Контекстный tier сравнивается до score/квот Discovery, поэтому квота новых исполнителей не проталкивает отсеянного кандидата.
- Кандидат, явно добавленный в `liked_tracks`, может пройти gate как знакомое предпочтение; категории `AdjacentGenre` и `UnexploredTerritory` всё равно должны пройти минимальный порог.
- Unit-тесты добавлены, но не запускались по решению «тесты на этапе 10».

**Проверки:** `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` и `cargo check --manifest-path src-tauri/Cargo.toml --all-targets` — чисто. Тесты не запускались.

**Готово когда:** gate применяется до финального выбора и не чистит пул.

---

## Этап 7 — Поведение при недостатке кандидатов (Задача 7) + Test I

**Файлы:** `src-tauri/src/recommendations/discovery/engine.rs`, `src-tauri/src/recommendations/wave/controller.rs`

- [x] Реализовать порядок fallback в Discovery:
  1. кандидаты с сильным контекстом;
  2. Track Radio с подтверждённой связью с исходным Anchor;
  3. Artist Radio / Similar Artists с подтверждённой связью;
  4. Genre Radio при подтверждённой совместимости;
  5. подтверждённые Related / BroadMatch направления;
  6. неизвестные жанры при подтверждённой artist/seed связи;
  7. знакомые релевантные треки с `CooldownStatus::Clear`;
  8. при недозаполненном Wave-буфере — состояние `Degraded` и существующий refill.
- [x] Не выбирать заведомо нерелевантную музыку ради заполнения буфера: контекстный gate работает до выбора, неизвестные жанры при информативном Anchor требуют подтверждённой связи.
- [x] Не обходить cooldown, блокировки и недоступность: active/relaxed cooldown, explicit dislikes и playable-фильтр сохранены.
- [x] Сохранить request budget, backoff, single-flight и защиту от повторных запросов; повторный refill использует существующий CandidateEngine/Scheduler и его лимиты.
- [x] Если буфер не заполнен, `Degraded` запускает refill даже при большом сыром Candidate Pool; минимальный refill cooldown сохраняется.
- [x] Расширить fatigue selection на весь текущий ranked pool, чтобы контекстный gate не обрезал релевантные альтернативы фиксированным `needed + 4`.
- [x] Тест **I:** 20 Breakcore-кандидатов исчерпываются без выбора House; неподходящие записи остаются в пуле, Wave переходит в `Degraded`, и условие refill становится истинным.
- [x] Добавить Test I; запуск — в этапе 10.

**Заметки:**
- Стратегии по-прежнему запускаются существующим bounded scheduler; fallback-порядок применяется к выбору по подтверждённым origin/context evidence, сетевой бюджет не увеличен.
- Если доступных релевантных кандидатов недостаточно, очередь остаётся короче целевого буфера и Wave деградирует, вместо заполнения заведомо чужим жанром.
- Test I добавлен в controller; тесты не запускались по решению «тесты на этапе 10».

**Проверки:** `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` и `cargo check --manifest-path src-tauri/Cargo.toml --all-targets` — чисто. Тесты не запускались.

**Готово когда:** при дефиците движок деградирует/пополняет, но не дрейфует.

---

## Этап 8 — Genre Radio Validation (Задача 8) + Test J

**Файлы:** `candidates/strategies/genre_radio.rs`, `providers/yandex.rs`, `genre.rs`, `candidates/strategies/mod.rs`

- [x] Перед запросом Genre Radio проверять нормализацию жанра и наличие provider-specific station ID.
- [x] Не отправлять произвольную нормализованную строку в API Яндекс Музыки; неподдерживаемые жанры пропускаются без Rotor-запроса.
- [x] `Video Game` остаётся локально нормализованным, но не подменяется на `Electronic`; Track Radio / Artist Radio остаются независимыми стратегиями по Anchor.
- [x] Добавлен Test J для нормализации, отсутствующего station ID и доступности Track/Artist Radio; запуск — в этапе 10.

Для Яндекс Музыки в allowlist включён только `electronic` — единственный Genre Radio ID, уже используемый в проверочном Rotor probe. Остальные жанры требуют подтверждения до добавления в mapping.

**Готово когда:** неподдерживаемый жанр не уходит в API и не подменяется.

---

## Этап 9 — Diagnostics (Задача 9)

**Файлы:** `recommendations/trace.rs`, `recommendations/wave/controller.rs`, `recommendations/discovery/*`, `config.rs`, `commands.rs`, `lib.rs`

- [x] Краткие решения, выбранные треки, ошибки источников и refill-события выводятся через существующий `tracing` в stderr/терминал с префиксами `[DIVE]`, `[ACCEPT]`, `[REJECT]`, `[REFILL]`.
- [x] Подробная JSONL-трасса хранится в `<data_local_dir>/logs/dive-trace.jsonl`; включается при `general.log_level = "debug"` или соответствующем `RUST_LOG`.
- [x] Записываются принятые и отклонённые кандидаты: Anchor Track/Artists/Genres, Anchor Revision, Candidate Genres, Genre Match, Context Compatibility, Original Relevance, Fatigue Penalty, Discovery Category, Origin, Decision/Reason и fallback state.
- [x] Запись асинхронная через ограниченную неблокирующую очередь; при переполнении предупреждение выводится через `tracing`.
- [x] Ротация ограничена пятью файлами по 10 МБ каждый.
- [x] Добавлена IPC-команда `wave_export_dive_trace` для экспорта JSONL; отдельный диагностический интерфейс не создавался.
- [x] Поля трассы закрыты и типизированы; внешние текстовые значения проходят `safe_text`, ошибки провайдера сохраняются только как имена источников, токены и URL не записываются.
- [x] Добавлены тесты JSONL-сериализации, ротации/лимита размера и отбрасывания секретных метаданных; запуск — в этапе 10.

**Готово когда:** по трассе можно объяснить каждое решение.

---

## Этап 10 — Обязательные тесты D, E и финальная проверка

### Test D — Genre Drift

- [ ] Использовать существующий offline-харнесс `recommendations/evaluation/*` (сценарии/симуляция) для последовательности:
  `Breakcore → Jungle → DnB → Electronic → Trap → African Hip-Hop`.
- [ ] 100 рекомендаций; при наличии релевантных альтернатив движок не уходит в African Hip-Hop.
- [ ] Зафиксировать метрику дрейфа до/после.

### Test E — Unknown Metadata

- [ ] Трек без жанра, полученный через подтверждённую связь с исходным исполнителем, не исключается автоматически.

### Test F/G/H/I/J

- [ ] Убедиться, что все тесты из этапов 4–8 присутствуют и зелёные.

### Финальный прогон

- [ ] `cargo test --manifest-path src-tauri/Cargo.toml`
- [ ] `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
- [ ] `npm run typecheck`
- [ ] `node --test`
- [ ] `npm run build`
- [ ] Реальное воспроизведение на 3 направлениях:
  - [ ] Video Game Soundtrack;
  - [ ] Indie Rock / Alternative;
  - [ ] Breakcore / Jungle.
- [ ] Для каждого — 20 последовательных рекомендаций с: жанрами, Context Compatibility, Candidate Origin, Discovery Reason.
- [ ] Сравнить до/после.
- [ ] Итоговый отчёт: изменённые файлы, результаты тестов, оставшиеся проблемы, неподтверждённые гипотезы.

---

## Порядок и зависимости

```text
0 Baseline
  └─ 1 Genre normalization (независимо)
       └─ 2 Async enrichment ──┐
       └─ 3 Session Anchor ────┤
                               ├─ 4 GenreMatch
                               ├─ 5 Anchor Relevance
                               ├─ 6 Context Gate
                               ├─ 7 Replenishment
                               └─ 8 Genre Radio validation
                                     └─ 9 Diagnostics
                                          └─ 10 Tests D/E + финал
```

Этапы 4–8 можно делать последовательно после 1–3; 9 и 10 — только после стабилизации логики.

---

## Открытые вопросы / гипотезы (проверить по коду)

- [ ] Где именно хранится «исходный seed» для `SeedRelationship`: `WaveSeedContext` или `RecommendationContext`?
- [ ] Нужна ли персистенция `SessionAnchor` между запусками (сейчас `WaveSeedContext` сериализуется в persistence).
- [ ] Поддерживает ли Яндекс Rotor жанровые станции через `genre_radio`, и какой формат `provider genre ID`?
- [ ] Достаточно ли существующего `is_adjacent_genre` для `Related`, или нужна таблица подтверждённых связей.
- [ ] Как offline-харнесс симулирует 100 шагов: через `simulation.rs` или нужен новый сценарий.
- [ ] Не конфликтует ли новый gate с `min_experimental_relevance` / `min_discovery_relevance`.

---

## Журнал

### 2026-12-02 — Этап 1: нормализация жанров

**Изменено:** `src-tauri/src/genre.rs`

- Добавлены алиасы: `video game`, `video game music`, `video game soundtrack`, `game soundtrack`, `original soundtrack`, `soundtrack`, `atmospheric jungle`.
- `normalize_genre` переписан под порядок ТЗ; добавлены `collapse_whitespace` и `is_noise_lower`.
- `is_genre_like` использует тот же collapse.
- Добавлен Test A `recognizes_compound_tags_before_noise_filtering`.

**Проверки:** `cargo test genre` → 14 passed / 0 failed / 1 ignored; `cargo fmt --check` → чисто.

**Инцидент:** `LNK1104` из-за зависшего процесса `bezdna_lib-*.exe`; процесс остановлен, повторный прогон успешен.

**Не сделано:** clippy (прерван по решению «тесты в конце»), полный `cargo test` (перенесён на этап 10).

**Дальше:** этап 2 — асинхронное обогащение метаданных.

### 2026-12-02 — Этап 2: асинхронное обогащение метаданных

**Изменено:** `src/main.ts`, `src/core/ipc.ts`, `src-tauri/src/recommendations/engine.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/recommendations/wave/{controller,mod}.rs`, `src-tauri/src/recommendations/intelligence/{mod,timescale}.rs`

- `enrich_track_genre` принимает `track_id`, `playback_id`, `revision`; добавлена команда `wave_anchor_revision`.
- `WaveController::apply_enrichment` проверяет revision/playback, обновляет seed/pool/queue, применяет genre-evidence в профиль, переранжирует пул и заменяет только unpinned future Wave.
- `main.ts` больше не вызывает `setManualWaveSeed` и не сбрасывает очередь после позднего жанра — контекст обновляет backend.
- `set_seed_context` сохраняет обогащённые жанры при повторной передаче того же трека.
- `refresh_buffer_locked` передаёт `seed_genres` в существующий `RankingContext`.
- Добавлены Test B/C.

**Проверки:** `cargo check --all-targets` — чисто; `npm run typecheck` — чисто. Тесты B/C не запускались (перенесены на этап 10).

**Заметки:** freshness-проверка revision + playback_id; вес enrichment-жанра 0.25; track/artist affinity не меняются; матчинг по provider id, чтобы обновлять ремиксы.

**Дальше:** этап 3 — Session Anchor.

### 2026-12-02 — Этап 3: Session Anchor

**Изменено:** `src-tauri/src/recommendations/wave/{state,controller,mod}.rs`, `src-tauri/src/commands.rs`, `src/core/ipc.ts`, `src/main.ts`

- Добавлен `SessionAnchor` с provider track id, artist ids/именем, жанрами, временем обновления и revision.
- Явная смена seed обновляет Anchor, увеличивает revision и через lifecycle отменяет старую генерацию. Повторный запуск Wave с тем же seed сохраняет revision.
- Enrichment дополняет жанры текущего Anchor без увеличения revision.
- Выбор жанра, ручной выбор трека и запуск радио закрепляют соответствующее направление; playback/replenishment сами Anchor не меняют.
- Добавлен Test G: автоматический трек сохраняет Breakcore Anchor; явное переключение на Ambient инвалидирует старый буфер и generation, затем формируется Ambient-буфер.

**Проверки:** `cargo check --all-targets`, `npm run typecheck`, `cargo fmt --check` — чисто. Тесты не запускались по плану «тесты в конце»; Test G отложен до этапа 10.

**Дальше:** этап 4 — Contextual Genre Similarity.

### 2026-12-02 — Этап 4: Contextual Genre Similarity

**Изменено:** `src-tauri/src/recommendations/ranking/{config,engine,mod}.rs`, `src-tauri/src/recommendations/ranking/scorers/{genre,mod,long_term,provider,session,short_term}.rs`, `src-tauri/src/recommendations/evaluation/simulation.rs`

- Добавлены `GenreMatch` и настраиваемые оценки: Exact 1.00, Related 0.75, BroadMatch 0.55, Unknown 0.40, Mismatch 0.15.
- Существующий `GenreScorer` возвращает типизированный результат; применяются только заданные смежные связи и подтверждённая broad↔micro иерархия.
- Разные Electronic-микрожанры не считаются родственными по одному только общему broad parent.
- Нет Anchor targets — нейтральный score 0.5 и Unknown; отсутствие жанров у кандидата также даёт Unknown, а не Mismatch.
- Добавлены unit-тесты для всех пяти результатов, нейтрального Anchor и неизвестных тегов.

**Проверки:** `cargo check --all-targets`, `cargo fmt --check` — чисто. Тесты не запускались по плану «тесты в конце»; добавленные unit-тесты ждут этапа 10.

**Дальше:** этап 5 — Anchor Relevance.

---

## Статус

| Этап | Статус |
|---|---|
| 0 Baseline | ⏸ отложено (снимок «до» — git `HEAD 1076895`) |
| 1 Genre normalization | ✅ готово (2026-12-02) |
| 2 Async enrichment | ✅ готово (2026-12-02, тесты B/C ждут этапа 10) |
| 3 Session Anchor | ✅ готово (2026-12-02, Test G ждёт этапа 10) |
| 4 GenreMatch | ✅ готово (2026-12-02, unit-тесты ждут этапа 10) |
| 5 Anchor Relevance | ✅ реализован (2026-12-02; Rust tests ждут этапа 10) |
| 6 Context Gate | ✅ реализован (2026-12-02; Tests F/H ждут этапа 10) |
| 7 Replenishment | ✅ реализован (2026-12-02; Test I ждёт этапа 10) |
| 8 Genre Radio validation | ✅ реализован; Test J ждёт этапа 10 |
| 9 Diagnostics | ✅ реализован; тесты ждут этапа 10 |
| 10 Tests D/E + финал | ⬜ не начат |
