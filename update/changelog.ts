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
    title: "Автообновление",
    added: [
      "<hl>Автообновление</hl> приложения с фоновой проверкой новых версий и прогрессом загрузки.",
    ],
    changed: [],
    fixed: [
      "Симметричные отступы <hl>скроллбара</hl> и выравнивание контента в модальных окнах.",
      "Горячие клавиши <hl>Enter / Space</hl> для подтверждения основного действия в модалках.",
    ],
    removed: [],
  },
  en: {
    title: "Auto-Updater",
    added: [
      "In-app <hl>auto-update</hl> modal with background version checks and download progress.",
    ],
    changed: [],
    fixed: [
      "Symmetric <hl>scrollbar</hl> spacing and content alignment in modal dialogs.",
      "<hl>Enter / Space</hl> shortcuts for confirming the primary modal action.",
    ],
    removed: [],
  },
};
