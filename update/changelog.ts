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
    title: "Оптимизация и полировка",
    added: [],
    changed: [
      "Плавное порционное раскрытие больших очередей и поэтапная загрузка обложек со скелетонами.",
    ],
    fixed: [
      "Снижена нагрузка WebView2 на CPU/GPU в свёрнутом состоянии и на паузе.",
      "Убрано обрезание свечения (<hl>glow</hl>) у активной карточки в развёрнутой очереди.",
      "Скрыт лишний левый шеврон в развёрнутой очереди.",
    ],
    removed: [],
  },
  en: {
    title: "Performance & Polish",
    added: [],
    changed: [
      "Incremental rendering for expanded queues and batched cover loading with skeleton placeholders.",
    ],
    fixed: [
      "Reduced WebView2 CPU/GPU usage when the window is minimized or playback is paused.",
      "Fixed ambient <hl>glow</hl> clipping on the active card in the expanded queue.",
      "Removed redundant collapse chevron in the expanded queue header.",
    ],
    removed: [],
  },
};
