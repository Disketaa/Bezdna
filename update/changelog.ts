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
    title: "Улучшения очереди",
    added: [
      "Сворачивание очереди до заголовка кнопкой-шевроном и горячей клавишей <hl>Alt+Q</hl> (и <hl>Q</hl> для компактной очереди) с сохранением состояния.",
      "Суммирующая красная нотификация при удалении треков из очереди (<hl>-1 трек</hl>).",
      "Градиентный индикатор загрузки (<hl>shimmer</hl>) и плавная анимация первого открытия модальных окон.",
    ],
    changed: [
      "Очередь из одного трека теперь отображается свёрнутой с центрированной разметкой и компактной кнопкой очистки.",
      "Добавление треков из поиска вставляет их сразу после текущего трека (с перемешиванием при активном <hl>Shuffle</hl>).",
    ],
    fixed: [
      "Передача <hl>OAuth-ключей</hl> Яндекс Музыки в релизные сборки.",
      "Убрано обрезание свечения (<hl>glow</hl>) у длинных и коротких названий треков.",
      "Плавное смещение карточек при удалении треков из непереполненной очереди.",
    ],
    removed: [],
  },
  en: {
    title: "Queue Improvements",
    added: [
      "Collapsible queue header with chevron button and <hl>Alt+Q</hl> shortcut (plus <hl>Q</hl> for compact queues), persisted across sessions.",
      "Accumulating red queue notification when removing tracks (<hl>-1 track</hl>).",
      "Gradient <hl>shimmer</hl> loading state and smooth first-open animation for modal dialogs.",
    ],
    changed: [
      "Single-track queues now appear collapsed by default with centered layout and compact clear icon.",
      "Adding tracks from search inserts them next in queue (shuffling with upcoming tracks when <hl>Shuffle</hl> is enabled).",
    ],
    fixed: [
      "Included Yandex Music <hl>OAuth credentials</hl> in release builds.",
      "Fixed <hl>glow</hl> clipping on the current track title.",
      "Smooth card shifting when removing tracks from non-overflowing queues.",
    ],
    removed: [],
  },
};
