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
    title: "Авторы, история версий и полировка",
    added: [
      "Кликабельные авторы в плеере и поиске с эффектом <hl>глинта</hl>, плавным наведением и автодокруткой при ховере.",
      "Переключатель прошлых версий в окне изменений с загрузкой из <hl>GitHub Releases</hl>, подсветкой непрочитанных, хоткеями <hl>A / D</hl> и плавным перелистыванием.",
    ],
    changed: [
      "Единый степовый скролл по <hl>W / S</hl> в модальных окнах и раскрытой очереди.",
      "Адаптивное сокращение кнопок <hl>Топ / Нов</hl> в карточке артиста при узком окне.",
    ],
    fixed: [
      "Синхронизация статуса воспроизведения, кнопки паузы и сикбара после обновления страницы (<hl>F5</hl>).",
      "Исправлено наложение свечения обложки на название трека и двойная рамка фокуса у авторов.",
      "Убрана мерцающая анимация свечения заголовка трека и улучшены отступы в модальных окнах.",
    ],
    removed: [],
  },
  en: {
    title: "Clickable Authors and Version History",
    added: [
      "Clickable authors in the player and search results with a wave <hl>glint</hl>, smooth hover, and marquee nudge-into-view.",
      "Version history switcher in What's New loaded from <hl>GitHub Releases</hl> with unread <hl>inner glow</hl>, <hl>A / D</hl> shortcuts, and smooth page transitions.",
    ],
    changed: [
      "Unified stepped <hl>W / S</hl> keyboard scrolling across modals and the expanded queue.",
      "Adaptive compact <hl>Top / New</hl> mode buttons in narrow search artist hero layouts.",
    ],
    fixed: [
      "Fixed playback status, pause button, and seekbar sync after page reload (<hl>F5</hl>).",
      "Fixed album cover glow overlapping the track title and duplicate focus outlines on author links.",
      "Replaced track title glow animation with a clean static glow and improved modal body spacing.",
    ],
    removed: [],
  },
};
