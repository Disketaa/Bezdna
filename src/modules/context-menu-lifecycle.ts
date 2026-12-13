import type { BezdnaContextMenu, ContextMenuItem } from "../ui/components/context-menu";
import { dismissActiveTooltip } from "../ui/primitives/tooltip";
import { cssTimeToMilliseconds } from "../ui/primitives/css-time";
import { menuPosition } from "./context-menu-position";

export function createContextMenuLifecycle(doc: Document) {
  let menu: BezdnaContextMenu | null = null;
  let previous: HTMLElement | null = null;
  let target: HTMLElement | null = null;
  let closing: BezdnaContextMenu | null = null;
  let timer = 0;
  let handlers = new Map<string, () => void>();
  let currentItems: ContextMenuItem[] = [];
  const clearClosing = (): void => {
    doc.defaultView?.clearTimeout(timer);
    closing?.remove();
    closing = null;
  };
  const close = (restore = false, immediate = false): void => {
    clearClosing();
    target?.classList.remove("context-menu-target");
    target = null;
    const old = menu;
    menu = null;
    if (old) {
      const view = doc.defaultView;
      const duration =
        !immediate && view && !view.matchMedia("(prefers-reduced-motion: reduce)").matches
          ? cssTimeToMilliseconds(
              view.getComputedStyle(old).getPropertyValue("--motion-interaction"),
            )
          : 0;
      if (view && duration > 0) {
        closing = old;
        old.inert = true;
        old.setAttribute("aria-hidden", "true");
        old.setAttribute("data-closing", "");
        timer = view.setTimeout(clearClosing, duration);
      } else old.remove();
    }
    handlers.clear();
    currentItems = [];
    if (restore && previous?.isConnected) previous.focus();
    previous = null;
  };
  const onSelect = (event: Event): void => {
    if (!menu || !menu.contains(event.target as Node)) return;
    const id = (event as CustomEvent<string>).detail;
    const item = currentItems.find((entry) => !("separator" in entry) && entry.id === id);
    if (!item || "separator" in item || item.disabled) return;
    const action = handlers.get(id);
    close(true);
    action?.();
  };
  const onPointer = (event: PointerEvent): void => {
    if (doc.documentElement.hasAttribute("data-layout-inspector-active")) return;
    if (menu && !menu.contains(event.target as Node)) close(false);
  };
  const onKey = (event: KeyboardEvent): void => {
    if (!menu || doc.documentElement.hasAttribute("data-layout-inspector-active")) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (
      ["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End", "Tab"].includes(event.key)
    ) {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "ArrowLeft" || event.key === "ArrowRight") return;
      const buttons = [...menu.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
      if (!buttons.length) return;
      const current = buttons.indexOf(doc.activeElement as HTMLButtonElement);
      const backwards = event.key === "ArrowUp" || (event.key === "Tab" && event.shiftKey);
      const index =
        event.key === "Home"
          ? 0
          : event.key === "End"
            ? buttons.length - 1
            : current < 0
              ? backwards
                ? buttons.length - 1
                : 0
              : (current + (backwards ? -1 : 1) + buttons.length) % buttons.length;
      buttons[index]?.focus();
      return;
    }
    if (["Enter", " "].includes(event.key) && !menu.contains(doc.activeElement)) {
      event.preventDefault();
      event.stopPropagation();
    } else if (!["Enter", " ", "F1"].includes(event.key)) event.stopPropagation();
  };
  const onBlur = (): void => {
    if (!doc.documentElement.hasAttribute("data-layout-inspector-active")) close();
  };
  doc.addEventListener("menu-select", onSelect);
  doc.addEventListener("pointerdown", onPointer, true);
  doc.addEventListener("keydown", onKey, true);
  doc.defaultView?.addEventListener("blur", onBlur);
  const open = (
    event: MouseEvent,
    items: ContextMenuItem[],
    actions: Map<string, () => void>,
    source: HTMLElement | null,
  ) => {
    close(false, true);
    if (!items.length) return null;
    target = source;
    target?.classList.add("context-menu-target");
    dismissActiveTooltip(doc);
    previous = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
    menu = doc.createElement("bezdna-context-menu") as BezdnaContextMenu;
    menu.dataset.floating = "";
    menu.items = items;
    handlers = actions;
    currentItems = items;
    doc.body.append(menu);
    const opened = menu;
    const focusMenu = (): void => {
      const buttons = opened.querySelectorAll<HTMLButtonElement>("button:not(:disabled)");
      (buttons[0] ?? opened).focus();
    };
    const position = (): void => {
      const width = opened.offsetWidth;
      const height = opened.offsetHeight;
      const margin =
        parseFloat(getComputedStyle(opened).getPropertyValue("--primitive-space-2")) || 0;
      const point = menuPosition(
        event.clientX,
        event.clientY,
        width,
        height,
        doc.documentElement.clientWidth,
        doc.documentElement.clientHeight,
        margin,
      );
      opened.style.left = `${point.x}px`;
      opened.style.top = `${point.y}px`;
      opened.toggleAttribute("data-origin-right", event.clientX > point.x + width / 2);
      opened.toggleAttribute("data-origin-bottom", event.clientY > point.y + height / 2);
    };
    position();
    focusMenu();
    return {
      update(next: ContextMenuItem[]): void {
        if (menu !== opened || (source && !source.isConnected)) return;
        currentItems = next;
        opened.items = next;
        position();
        if (!opened.contains(doc.activeElement)) focusMenu();
      },
    };
  };
  return {
    open,
    close,
    dispose(): void {
      close(false, true);
      doc.removeEventListener("menu-select", onSelect);
      doc.removeEventListener("pointerdown", onPointer, true);
      doc.removeEventListener("keydown", onKey, true);
      doc.defaultView?.removeEventListener("blur", onBlur);
    },
  };
}
