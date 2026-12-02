import type { Language } from "../src/core/i18n";

export interface UpdateChangelog {
  title?: string;
  added?: string[];
  changed?: string[];
  fixed?: string[];
  removed?: string[];
}

export const updateChangelog: Record<Language, UpdateChangelog> = {
  ru: {
    title: "Рекомендации и бесконечный дайв",
    added: [
      "<hl>Dive</hl> — персональный режим непрерывного музыкального поиска.",
      "Адаптивные рекомендации на основе истории прослушиваний, предпочтений и оценок.",
      "Рекомендации учитывают контекст и подстраиваются под текущее музыкальное направление.",
      "Поиск музыки через похожие треки, исполнителей и жанры.",
      "Умный контроль повторов и предотвращение усталости от прослушивания.",
      "Визуальные эффекты <hl>Dive</hl> и плавная интеграция с очередью воспроизведения.",
      "Добавлен переключатель «Не нравится» (Alt+F).",
      "Добавлена возможность сбросить локальные предпочтения.",
    ],
    changed: [
      "Улучшено сопоставление жанров и распознавание микрожанров.",
      "Улучшено обогащение метаданных через ListenBrainz и MusicBrainz.",
      "Повышена релевантность рекомендаций и стабильность контекста сессии.",
      "Улучшен выбор кандидатов и автоматическое пополнение очереди.",
      "Улучшена синхронизация очереди при смене музыкального направления.",
      "Улучшены кэширование метаданных и обработка сетевых ошибок.",
    ],
    fixed: [
      "Исправлен нежелательный уход в другие жанры при непрерывном воспроизведении.",
      "Устранено использование устаревших рекомендаций после смены музыкального направления.",
      "Устранён повторный расчёт усталости от прослушивания.",
      "Исправлено сохранение удалённых отметок «Нравится».",
      "Исправлено мерцание предзагрузки рекомендаций.",
      "Исправлена нормализация жанров и проверка радиостанций.",
    ],
    removed: [],
  },
  en: {
    title: "Recommendations and Infinite Dive",
    added: [
      "<hl>Dive</hl> — a personalized, continuous music discovery mode.",
      "Adaptive recommendations based on listening history, preferences, and feedback.",
      "Context-aware recommendations that adapt to your current musical direction.",
      "Music discovery through related tracks, artists, and genres.",
      "Intelligent repetition control and listening fatigue prevention.",
      "<hl>Dive</hl> visual effects and seamless playback queue integration.",
      "Dislike toggle (Alt+F).",
      "Option to reset local listening preferences.",
    ],
    changed: [
      "Genre matching and microgenre recognition.",
      "Metadata enrichment through ListenBrainz and MusicBrainz.",
      "Recommendation relevance and session context stability.",
      "Candidate selection and automatic queue replenishment.",
      "Playback queue synchronization when switching musical directions.",
      "Metadata caching and network error handling.",
    ],
    fixed: [
      "Unwanted genre drift during continuous playback.",
      "Stale recommendations after changing the current musical direction.",
      "Duplicate listening fatigue calculations.",
      "Incorrect persistence of removed likes.",
      "Recommendation preload flickering.",
      "Genre normalization and radio station validation.",
    ],
    removed: [],
  },
};
