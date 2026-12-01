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
      "Добавлено <hl>окно изменений</hl> — открывается по клику на название и версию в тайтлбаре.",
      "Автоматическое обновление версии при сборке релиза.",
    ],
    changed: [
      "Обновлён <hl>интерфейс</hl> тайтлбара и модальных окон.",
    ],
    fixed: [
      "Исправлено отображение <hl>блюра</hl> и отступов прокрутки.",
    ],
    removed: [],
  },
  en: {
    title: "Initial Release",
    added: [
      "Added <hl>changelog modal</hl> accessible from the titlebar version button.",
      "Automatic version bumping on release builds.",
    ],
    changed: [
      "Refined <hl>titlebar</hl> and modal dialog styling.",
    ],
    fixed: [
      "Fixed modal <hl>backdrop blur</hl> and scrollbar spacing.",
    ],
    removed: [],
  },
};
