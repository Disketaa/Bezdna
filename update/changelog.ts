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
    title: "Обновлённые настройки и сервисы",
    added: [
      "Появились <hl>настройки внешнего вида</hl>: размытие, подсветка рамок, блик текста, подсказки, адаптивный цвет и градиент фона.",
      "Добавлены <hl>единые модальные окна</hl> подключения Яндекс Музыки и ListenBrainz с пошаговой инструкцией.",
      "На других вкладках отображается <hl>свёрнутая очередь</hl>, а клик по текущему треку возвращает в плеер.",
      "При первом запуске после проверки обновлений автоматически предлагается <hl>подключение Яндекс Музыки</hl>.",
    ],
    changed: [
      "Полностью обновлён дизайн <hl>настроек</hl>: сворачиваемые разделы, поиск и единый стиль строк и кнопок.",
      "Оформление модальных окон унифицировано с плавным появлением секций и подсказками хоткеев.",
    ],
    fixed: [
      "Нижний градиент очереди теперь скрывается при её сворачивании и корректно масштабируется для высокой развёрнутой очереди.",
    ],
    removed: [],
  },
  en: {
    title: "Refreshed Settings and Services",
    added: [
      "Added <hl>appearance controls</hl>: blur, outline glow, text glint, tooltips, adaptive color, and background gradient.",
      "Added <hl>unified connection modals</hl> for Yandex Music and ListenBrainz with step-by-step guidance.",
      "A <hl>minimized queue</hl> stays accessible on other tabs, and clicking the now-playing track returns to Stream.",
      "On first launch, <hl>Yandex Music setup</hl> opens automatically after the update check.",
    ],
    changed: [
      "Redesigned <hl>Settings</hl> with collapsible sections, search, and unified row and button styling.",
      "Unified modal layouts with staggered reveal animations and keyboard shortcut tooltips.",
    ],
    fixed: [
      "The queue bottom gradient now hides when minimized and scales properly for tall expanded queues.",
    ],
    removed: [],
  },
};
