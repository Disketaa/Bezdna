import { getActionTooltip } from "../core/actions";
import { queueEndShortcuts, queueStartShortcuts } from "../core/shortcuts";
import { t } from "../core/i18n";
import { BezdnaContextMenu, type ContextMenuItem } from "../ui/components/context-menu";
import { dismissActiveTooltip } from "../ui/primitives/tooltip";
import { cssTimeToMilliseconds } from "../ui/primitives/css-time";
import { menuPosition } from "./context-menu-position";
import "./context-menu-target.css";

interface ContextMenuHost {
  track: () => { title: string; artist: string } | null;
  feedback: (dislike: boolean) => void;
  scroll: (direction: -1 | 1) => void;
  notify: (message: string, error?: boolean) => void;
  queueRemove: (id: string) => void;
  queuePlayNext: (id: string) => void;
  queueCanPlayNext: (id: string) => boolean;
  queueFeedback: (id: string, dislike: boolean) => void;
  queueFeedbackState: (id: string) => Promise<string>;
  currentFeedbackState: () => string;
}

export function installContextMenu(doc: Document, host: ContextMenuHost): () => void {
  let menu: BezdnaContextMenu | null = null;
  let previous: HTMLElement | null = null;
  let contextTarget: HTMLElement | null = null;
  let closingMenu: BezdnaContextMenu | null = null;
  let closingTimer = 0;
  let handlers = new Map<string, () => void>();
  const clearClosing = (): void => {
    doc.defaultView?.clearTimeout(closingTimer);
    closingMenu?.remove();
    closingMenu = null;
  };
  const close = (restore = false, immediate = false): void => {
    clearClosing();
    contextTarget?.classList.remove("context-menu-target");
    contextTarget = null;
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
        closingMenu = old;
        old.setAttribute("data-closing", "");
        closingTimer = view.setTimeout(clearClosing, duration);
      } else old.remove();
    }
    handlers.clear();
    if (restore && previous?.isConnected) previous.focus();
    previous = null;
  };
  const notifyOperation = (work: () => Promise<void>): void => {
    void work()
      .then(() => host.notify(t("contextCompleted")))
      .catch(() => host.notify(t("actionFailed"), true));
  };
  const copyText = (): void => {
    const track = host.track();
    if (track)
      notifyOperation(() => navigator.clipboard.writeText(`${track.artist} — ${track.title}`));
  };
  const onContext = (event: MouseEvent): void => {
    const target = event.target instanceof Element ? event.target : null;
    if (
      !target ||
      target.closest(
        'input:not([type="range"]), textarea, select, [contenteditable]:not([contenteditable="false"])',
      )
    )
      return;
    event.preventDefault();
    close(false, true);
    const items: ContextMenuItem[] = [];
    let feedbackState: Promise<string> | undefined;
    handlers = new Map();
    const add = (
      id: string,
      label: string,
      icon: string,
      run: () => void,
      shortcut?: string,
      destructive = false,
    ): void => {
      items.push({ id, label, icon, shortcut, destructive });
      handlers.set(id, run);
    };
    const track = host.track();
    const card = target.closest<HTMLElement>(".queue-strip-card[data-entry-id]");
    if (card?.dataset.entryId) {
      const entryId = card.dataset.entryId;
      items.push({
        id: "queuePlayNext",
        label: t("contextPlayNext"),
        icon: "next",
        disabled: !host.queueCanPlayNext(entryId),
      });
      handlers.set("queuePlayNext", () => host.queuePlayNext(entryId));
      for (const [id, dislike, icon] of [
        ["like", false, "heart"],
        ["dislike", true, "broken_heart"],
      ] as const) {
        const info = getActionTooltip(id);
        add(id, info.label, icon, () => host.queueFeedback(entryId, dislike), undefined, dislike);
      }
      const remove = getActionTooltip("queueRemove");
      add("queueRemove", remove.label, "trash", () => host.queueRemove(entryId), undefined, true);
      feedbackState = host.queueFeedbackState(entryId);
    } else if (target.closest(".dock-artwork-frame") && track) {
      add("copyTrack", t("contextCopyTrack"), "copy", copyText);
      const image = doc.querySelector<HTMLImageElement>(".dock-artwork:not([hidden])");
      if (image?.src)
        add("copyImage", t("contextCopyImage"), "image", () =>
          notifyOperation(async () => {
            const canvas = doc.createElement("canvas");
            canvas.width = image.naturalWidth;
            canvas.height = image.naturalHeight;
            const context = canvas.getContext("2d");
            if (!context || !canvas.width || !canvas.height) throw new Error("Image unavailable");
            context.drawImage(image, 0, 0);
            const blob = new Promise<Blob>((resolve, reject) =>
              canvas.toBlob(
                (value) => (value ? resolve(value) : reject(new Error("Image unavailable"))),
                "image/png",
              ),
            );
            await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
          }),
        );
      for (const [id, dislike, icon] of [
        ["like", false, "heart"],
        ["dislike", true, "broken_heart"],
      ] as const) {
        const info = getActionTooltip(id);
        add(id, info.label, icon, () => host.feedback(dislike), info.shortcuts, dislike);
      }
      feedbackState = Promise.resolve(host.currentFeedbackState());
    } else if (target.closest(".main-artwork-clip")) {
      const image = doc.querySelector<HTMLImageElement>(".main-artwork:not([hidden])");
      if (image?.src)
        add("saveImage", t("contextSaveImage"), "image", () => {
          const link = doc.createElement("a");
          link.href = image.src;
          link.download = "bezdna-artwork";
          link.click();
        });
    } else if (target.closest(".main-track-title, .main-track-artist") && track) {
      add("copyTrack", t("contextCopyTrack"), "copy", copyText);
    } else {
      const arrow = target.closest<HTMLElement>(".dock-queue-arrow");
      if (arrow) {
        const direction = arrow.dataset.direction === "left" ? -1 : 1;
        add(
          "queueBoundary",
          t(direction < 0 ? "queueScrollStart" : "queueScrollEnd"),
          direction < 0 ? "thick_chevron_stop_left" : "thick_chevron_stop_right",
          () => host.scroll(direction),
          (direction < 0 ? queueStartShortcuts : queueEndShortcuts).join(" "),
        );
      } else {
        const controls = doc.querySelectorAll<HTMLElement>(
          ".bezdna-titlebar__development bezdna-button",
        );
        for (const [index, control] of [...controls].entries()) {
          const button = control.querySelector<HTMLButtonElement>("button");
          const label = button?.getAttribute("aria-label");
          const icon = control.querySelector("bezdna-icon")?.getAttribute("name");
          const id = control.hasAttribute("data-layout-inspector-trigger")
            ? "layoutInspector"
            : `tool${index}`;
          if (label && icon) add(id, label, icon, () => button?.click());
        }
      }
    }
    if (!items.length) return;
    contextTarget = target.closest<HTMLElement>(
      ".queue-strip-card, .dock-artwork-frame, .main-artwork-clip, .main-track-title, .main-track-artist, .dock-queue-arrow",
    );
    contextTarget?.classList.add("context-menu-target");
    dismissActiveTooltip(doc);
    previous = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
    menu = doc.createElement("bezdna-context-menu") as BezdnaContextMenu;
    menu.dataset.floating = "";
    menu.items = items;
    doc.body.append(menu);
    const openedMenu = menu;
    const positionMenu = (): void => {
      const width = openedMenu.offsetWidth;
      const height = openedMenu.offsetHeight;
      const margin =
        parseFloat(getComputedStyle(openedMenu).getPropertyValue("--primitive-space-2")) || 0;
      const position = menuPosition(
        event.clientX,
        event.clientY,
        width,
        height,
        doc.documentElement.clientWidth,
        doc.documentElement.clientHeight,
        margin,
      );
      openedMenu.style.left = `${position.x}px`;
      openedMenu.style.top = `${position.y}px`;
      openedMenu.toggleAttribute("data-origin-right", event.clientX > position.x + width / 2);
      openedMenu.toggleAttribute("data-origin-bottom", event.clientY > position.y + height / 2);
    };
    void feedbackState
      ?.then((state) => {
        if (menu !== openedMenu) return;
        for (const item of items) {
          if ("separator" in item || (item.id !== "like" && item.id !== "dislike")) continue;
          const active = state === (item.id === "like" ? "liked" : "disliked");
          item.checked = active;
          item.label = getActionTooltip(item.id, { active }).label;
          item.icon =
            item.id === "like"
              ? active
                ? "heart_filled"
                : "heart"
              : active
                ? "broken_heart_filled"
                : "broken_heart";
        }
        openedMenu.items = items;
        positionMenu();
      })
      .catch(() => {});
    positionMenu();
  };
  const onSelect = (event: Event): void => {
    if (!menu || !menu.contains(event.target as Node)) return;
    const id = (event as CustomEvent<string>).detail;
    const action = handlers.get(id);
    if (id === "layoutInspector") {
      action?.();
      return;
    }
    close(true);
    action?.();
  };
  const onPointer = (event: PointerEvent): void => {
    if (doc.documentElement.hasAttribute("data-layout-inspector-active")) return;
    if (menu && !menu.contains(event.target as Node)) close();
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
      !["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Home", "End", "Tab"].includes(event.key)
    )
      return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") return;
    const buttons = [...menu.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    if (!buttons.length) return;
    const current = buttons.indexOf(doc.activeElement as HTMLButtonElement);
    const index =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? buttons.length - 1
          : current < 0
            ? event.key === "ArrowUp" || (event.key === "Tab" && event.shiftKey)
              ? buttons.length - 1
              : 0
            : (current +
                (event.key === "ArrowUp" || (event.key === "Tab" && event.shiftKey) ? -1 : 1) +
                buttons.length) %
              buttons.length;
    buttons[index]?.focus();
  };
  const onBlur = (): void => {
    if (!doc.documentElement.hasAttribute("data-layout-inspector-active")) close();
  };
  doc.addEventListener("contextmenu", onContext);
  doc.addEventListener("menu-select", onSelect);
  doc.addEventListener("pointerdown", onPointer, true);
  doc.addEventListener("keydown", onKey, true);
  doc.defaultView?.addEventListener("blur", onBlur);
  return () => {
    close(false, true);
    doc.removeEventListener("contextmenu", onContext);
    doc.removeEventListener("menu-select", onSelect);
    doc.removeEventListener("pointerdown", onPointer, true);
    doc.removeEventListener("keydown", onKey, true);
    doc.defaultView?.removeEventListener("blur", onBlur);
  };
}
