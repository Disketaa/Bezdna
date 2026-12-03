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
    title: "Дайв и плавное воспроизведение",
    added: [
      "Переключатель <hl>Дайва</hl> в основных настройках: новые установки начинают с включёнными рекомендациями.",
      "Выход из настроек в Дайв по клавише <hl>Esc</hl>.",
    ],
    changed: [
      "Обновлены управление воспроизведением, визуальные эффекты и читаемость очереди.",
      "Улучшены рекомендации, восстановление контекста Дайва и контроль повторов.",
      "Снижена нагрузка на процессор, когда окно скрыто, свёрнуто или перекрыто.",
    ],
    fixed: [
      "Переходы по существующей очереди сохраняют её и контекст рекомендаций.",
      "Исправлено восстановление сессии Дайва после перезапуска.",
    ],
    removed: [],
  },
  en: {
    title: "Dive and Smooth Playback",
    added: [
      "A <hl>Dive</hl> toggle in general settings; recommendations are enabled by default for new installations.",
      "Return from settings to Dive with <hl>Esc</hl>.",
    ],
    changed: [
      "Refined playback controls, visual effects, and queue readability.",
      "Improved recommendations, Dive context restoration, and repetition control.",
      "Reduced CPU usage when the window is hidden, minimized, or covered.",
    ],
    fixed: [
      "Navigating an existing queue now preserves the queue and recommendation context.",
      "Dive session restoration after restarting the app.",
    ],
    removed: [],
  },
};
