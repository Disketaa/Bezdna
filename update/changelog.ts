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
    title: "Первый релиз",
    added: [
      "Интеграция с <hl>Яндекс Музыкой</hl>, радио по трекам и лайки.",
      "Плеер с управлением воспроизведением, повтором, перемешиванием и <hl>перемоткой</hl>.",
      "Очередь воспроизведения с перетаскиванием треков и очисткой.",
      "Быстрый <hl>поиск</hl> треков, альбомов и исполнителей по <hl>Ctrl+K</hl>.",
      "<hl>Нормализация громкости</hl> (ITU-R BS.1770) с настройкой цели, силы и защитой от клиппинга.",
      "Смена языка (<hl>EN / RU</hl>) и горячие клавиши для плеера и вкладок.",
    ],
    changed: [],
    fixed: [],
    removed: [],
  },
  en: {
    title: "Initial Release",
    added: [
      "<hl>Yandex Music</hl> integration, track radio, and track likes.",
      "Audio player with playback controls, repeat, shuffle, and <hl>seeking</hl>.",
      "Playback queue with drag-and-drop reordering and quick clear.",
      "Fast <hl>search</hl> for tracks, albums, and artists via <hl>Ctrl+K</hl>.",
      "<hl>Loudness normalization</hl> (ITU-R BS.1770) with target, strength, and clipping protection.",
      "<hl>EN / RU</hl> language switching and keyboard shortcuts for playback and tabs.",
    ],
    changed: [],
    fixed: [],
    removed: [],
  },
};
