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
    title: "История обновлений и надёжность",
    added: [
      "В окне изменений отображаются <hl>номер версии и дата выпуска</hl>.",
    ],
    changed: [
      "История версий загружается на выбранном языке и <hl>кэшируется</hl> для повторного просмотра.",
      "Плавнее загрузка изображений и переходы между выпусками; обновлён внешний вид поиска.",
      "Токен ListenBrainz можно сохранить нажатием <hl>Enter</hl>.",
    ],
    fixed: [
      "Проверка обновлений использует <hl>резервный способ</hl> при недоступности GitHub API.",
      "История версий может загружаться из кэша или тегов при недоступности GitHub API.",
    ],
    removed: [],
  },
  en: {
    title: "Update History and Reliability",
    added: [
      "The What's New window now shows the <hl>version number and release date</hl>.",
    ],
    changed: [
      "Version history loads in the selected language and is <hl>cached</hl> for later viewing.",
      "Smoother image loading and release transitions, with a refreshed search appearance.",
      "Save the ListenBrainz token by pressing <hl>Enter</hl>.",
    ],
    fixed: [
      "Update checks use a <hl>fallback</hl> when the GitHub API is unavailable.",
      "Version history can load from cache or tags when the GitHub API is unavailable.",
    ],
    removed: [],
  },
};
