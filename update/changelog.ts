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
    title: "Плавное звучание",
    added: [],
    changed: [
      "<hl>Дайв</hl> точнее подбирает музыку по жанру и музыкальному контексту, а также лучше распознаёт альтернативные версии треков.",
      "Рекомендации по умолчанию больше не ограничиваются языком исходного трека.",
      "Предзагруженные треки запускаются с меньшим числом лишних сетевых запросов.",
      "Спектр на кнопке паузы больше не зависит от громкости и живо реагирует на музыку даже на 5–10%.",
      "Кнопка воспроизведения получила более плавное свечение в такт музыке, а активные кнопки в доке подсвечиваются своим цветом.",
      "Текст жанра и года на виниловой пластинке выровнен по кругу, длинные названия аккуратно обрезаются, а год стал мягче по цвету.",
      "Обновлены анимации загрузки, очереди и выравнивание переключателей в настройках.",
      "Переработана внутренняя архитектура приложения и удалено более 5 500 строк устаревшего кода.",
    ],
    fixed: [
      "Ситуации, когда очередь рекомендаций переставала пополняться.",
      "Сбои предварительной загрузки следующего трека при автоматическом переходе.",
      "Перемотка по полосе прогресса теперь блокируется, пока трек ещё загружается.",
      "Мелкие визуальные недочёты в сайдбаре и всплывающих подсказках.",
    ],
    removed: [],
  },
  en: {
    title: "Seamless Sound",
    added: [],
    changed: [
      "<hl>Dive</hl> matches genres and musical context more accurately and recognizes alternative track versions better.",
      "Recommendations are no longer restricted to the seed track's language by default.",
      "Prefetched tracks start with fewer redundant network requests.",
      "The pause button spectrum no longer depends on volume and stays responsive even at 5–10%.",
      "The play/pause button glow is smoother, and active dock buttons now glow in their accent color.",
      "Genre and year text on the vinyl record is evenly spaced, long genres truncate cleanly, and the year uses a softer tone.",
      "Refined loading shimmers, queue animations, and settings toggle alignment.",
      "Refactored the internal application architecture and removed over 5,500 lines of legacy code.",
    ],
    fixed: [
      "Cases where the recommendation queue stopped refilling.",
      "Missed prefetches on automatic track transitions.",
      "Seeking is now disabled while a track is still loading.",
      "Minor visual glitches in the sidebar and keyboard shortcut tooltips.",
    ],
    removed: [],
  },
};
