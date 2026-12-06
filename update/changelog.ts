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
    title: "Больше открытий, меньше повторов",
    added: [
      "Настройки <hl>Дайва</hl>: язык вокала, популярность исполнителей, близость жанра и баланс между знакомой и новой музыкой.",
      "Определение языка песен по текстам.",
      "Расширенная диагностика рекомендаций и воспроизведения.",
    ],
    changed: [
      "Дайв заранее подготавливает рекомендации и расширяет поиск, когда подходящих треков становится мало.",
      "Улучшено разнообразие исполнителей и жанровая совместимость рекомендаций.",
      "Усилена защита от повторов композиций, включая ремиксы и альтернативные версии.",
      "Воспроизведение больше не должно зависеть от подготовки следующих рекомендаций.",
      "Улучшен подбор русскоязычной музыки.",
      "Обновлены кнопки плеера, переключатели настроек, анимации очереди и появления обложек.",
      "Обновлены внутренние компоненты приложения и расширено автоматическое тестирование.",
      "Исходный код Bezdna опубликован под лицензией <hl>GNU GPL v3</hl>.",
    ],
    fixed: [
      "Задержки при переключении между треками.",
      "Ошибки восстановления рекомендаций при нехватке подходящей музыки.",
      "Лишние сетевые запросы во время определения языка песен.",
      "Ошибки синхронизации очереди воспроизведения и рекомендаций.",
      "Потеря контекста Дайва при очистке очереди.",
    ],
    removed: [],
  },
  en: {
    title: "More Discovery, Less Repetition",
    added: [
      "<hl>Dive</hl> preferences: vocal language, artist popularity, genre affinity, and the balance between familiar and new music.",
      "Lyrics-based song language detection.",
      "Extended recommendation and playback diagnostics.",
    ],
    changed: [
      "Dive prepares recommendations ahead of time and expands its search when suitable tracks run low.",
      "Improved artist diversity and genre compatibility.",
      "Stronger repetition control, including remixes and alternative versions of the same song.",
      "Playback is designed to continue independently of recommendation generation.",
      "Improved Russian-language music recommendations.",
      "Refined playback controls, settings toggles, queue animations, and cover transitions.",
      "Updated internal components and expanded automated testing.",
      "Bezdna's source code is now licensed under <hl>GNU GPL v3</hl>.",
    ],
    fixed: [
      "Delays when switching between tracks.",
      "Recommendation recovery issues when suitable tracks run low.",
      "Unnecessary network requests during language detection.",
      "Synchronization issues between playback and recommendation queues.",
      "Loss of Dive context when clearing the queue.",
    ],
    removed: [],
  },
};
