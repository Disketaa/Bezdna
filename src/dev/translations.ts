import { getLanguage } from "../core/i18n";

const labels = {
  en: {
    layoutInspector: "Toggle layout inspector",
    layoutInspectorActive: "Exit layout inspector",
    layoutInspectorGrid: "Grid",
    layoutInspectorGuides: "Guides",
    layoutInspectorElements: "Elements",
    layoutInspectorContainers: "Containers",
    copyQueueLog: "Copy compact queue log",
    copyQueueAudit: "Copy detailed queue audit",
    queueLogCopied: "Queue log copied",
    queueLogCopyFailed: "Could not copy queue log",
    minimize: "Minimize",
    maximize: "Maximize",
    restore: "Restore",
    close: "Close",
  },
  ru: {
    layoutInspector: "Инспектор макета",
    layoutInspectorActive: "Выйти из инспектора макета",
    layoutInspectorGrid: "Сетка",
    layoutInspectorGuides: "Направляющие",
    layoutInspectorElements: "Элементы",
    layoutInspectorContainers: "Контейнеры",
    copyQueueLog: "Скопировать компактный лог очереди",
    copyQueueAudit: "Скопировать подробный аудит очереди",
    queueLogCopied: "Лог очереди скопирован",
    queueLogCopyFailed: "Не удалось скопировать лог очереди",
    minimize: "Свернуть",
    maximize: "Развернуть",
    restore: "Восстановить",
    close: "Закрыть",
  },
} as const;

type DevTextKey = keyof typeof labels.en;

export function devT(key: DevTextKey): string {
  return labels[getLanguage()][key];
}
