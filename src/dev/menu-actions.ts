import { layoutInspectorShortcuts } from "../core/shortcuts";
import type { DevelopmentMenuItem } from "../modules/context-menu";
import { devT } from "./translations";

export function developmentMenuItems(
  notify: (message: string, error?: boolean) => void,
): DevelopmentMenuItem[] {
  const copy = async (mode: "compact" | "full"): Promise<void> => {
    try {
      const { copyQueueLog } = await import("./queue-diagnostics");
      await copyQueueLog(mode);
      notify(devT("queueLogCopied"));
    } catch (error) {
      console.error("Failed to copy queue log", error);
      notify(devT("queueLogCopyFailed"), true);
    }
  };
  return [
    {
      id: "gallery",
      label: devT("gallery"),
      icon: "components",
      run: () => void import("./gallery").then(({ openGallery }) => openGallery()),
    },
    {
      id: "layoutInspector",
      label: devT("layoutInspector"),
      icon: "grid",
      shortcut: layoutInspectorShortcuts.join(" "),
      run: () => document.dispatchEvent(new Event("bezdna-inspector-toggle")),
    },
    { id: "compact", label: devT("copyQueueLog"), icon: "file", run: () => void copy("compact") },
    { id: "full", label: devT("copyQueueAudit"), icon: "log", run: () => void copy("full") },
  ];
}
