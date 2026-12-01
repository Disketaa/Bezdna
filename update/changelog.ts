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
    title: "Плавность и поиск",
    added: [
      "Автоматический показ списка изменений после обновления приложения.",
      "Автозапуск воспроизведения при добавлении трека в пустую очередь.",
      "Тултип <hl>Ctrl+K</hl> для закрытой строки поиска и отключение эффектов во время прокрутки.",
    ],
    changed: [
      "Минималистичная строка поиска с лёгким фоном до нажатия.",
    ],
    fixed: [
      "Исправлена прокрутка до самого конца длинных очередей.",
      "Более плавное свечение (<hl>glow</hl>) заголовка трека от аудиопиков.",
      "Скрытие кнопки лайка, когда очередь пуста и ничего не играет.",
    ],
    removed: [],
  },
  en: {
    title: "Smooth Scroll & Search Polish",
    added: [
      "Automatically shows What's New after updating the app.",
      "Auto-play when adding tracks to an empty queue.",
      "<hl>Ctrl+K</hl> tooltip on the collapsed search bar and scroll-time effect throttling.",
    ],
    changed: [
      "Minimalist search bar with subtle background until focused.",
    ],
    fixed: [
      "Fixed virtual scrolling reaching the very bottom of long queues.",
      "Smoothed track title <hl>glow</hl> response to audio peaks.",
      "Hidden like button when the queue is empty and no track is loaded.",
    ],
    removed: [],
  },
};
