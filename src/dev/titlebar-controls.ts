import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaIcon } from "../ui/primitives/icon";
import { layoutInspectorShortcuts } from "../core/shortcuts";
import { devT } from "./translations";

export function createDevelopmentControls(doc: Document) {
  const definitions = [
    ["gallery", "components"],
    ["layoutInspector", "grid"],
    ["copyQueueLog", "file"],
    ["copyQueueAudit", "log"],
  ] as const;
  const [gallery, editor, compact, full] = definitions.map(([label, icon]) => {
    const button = doc.createElement("bezdna-button") as BezdnaButton;
    button.setAttribute("variant", "navigation");
    button.size = "compact";
    button.rounded = true;
    button.label = devT(label);
    const glyph = doc.createElement("bezdna-icon") as BezdnaIcon;
    glyph.name = icon;
    glyph.size = 16;
    button.content = [glyph];
    return button;
  }) as [BezdnaButton, BezdnaButton, BezdnaButton, BezdnaButton];
  editor.pressed = false;
  editor.dataset.layoutInspectorTrigger = "";
  editor.shortcut = layoutInspectorShortcuts.join(" ");
  return { gallery, editor, compact, full, buttons: [gallery, editor, compact, full] };
}
