import { getActionNotification, getActionTooltip } from "../core/actions";
import { queueEndShortcuts, queueStartShortcuts } from "../core/shortcuts";
import { t } from "../core/i18n";
import type { ContextMenuItem } from "../ui/components/context-menu";
import "../ui/components/context-menu";
import { createContextMenuLifecycle } from "./context-menu-lifecycle";
import { runContextOperation } from "./context-menu-operations";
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
  const lifecycle = createContextMenuLifecycle(doc);
  const notifyOperation = (work: () => Promise<void>): void => {
    runContextOperation(
      work,
      () => host.notify(t("contextCompleted")),
      () => host.notify(t("actionFailed"), true),
    );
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
    lifecycle.close(false, true);
    const items: ContextMenuItem[] = [];
    let feedbackState: Promise<string> | undefined;
    const handlers = new Map<string, () => void>();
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
    const addFeedback = (run: (dislike: boolean) => void, showShortcuts: boolean): void => {
      for (const [id, dislike] of [
        ["like", false],
        ["dislike", true],
      ] as const) {
        const info = getActionTooltip(id);
        add(
          id,
          info.label,
          getActionNotification(id, { active: false })!.icon,
          () => run(dislike),
          showShortcuts ? info.shortcuts : undefined,
          dislike,
        );
      }
    };
    const track = host.track();
    const copyText = (): void => {
      if (track && host.track() === track)
        notifyOperation(() => navigator.clipboard.writeText(`${track.artist} - ${track.title}`));
    };
    const card = target.closest<HTMLElement>(".queue-strip-card[data-entry-id]");
    const source = target.closest<HTMLElement>(
      ".queue-strip-card, .dock-artwork-frame, .main-artwork-clip, .main-track-title, .main-track-artist, .dock-queue-arrow",
    );
    const entryIdAtOpen = card?.dataset.entryId;
    if (card?.dataset.entryId) {
      const entryId = card.dataset.entryId;
      items.push({
        id: "queuePlayNext",
        label: t("contextPlayNext"),
        icon: "next",
        disabled: !host.queueCanPlayNext(entryId),
      });
      handlers.set("queuePlayNext", () => host.queuePlayNext(entryId));
      addFeedback((dislike) => host.queueFeedback(entryId, dislike), false);
      const remove = getActionTooltip("queueRemove");
      add("queueRemove", remove.label, "trash", () => host.queueRemove(entryId), undefined, true);
      feedbackState = host.queueFeedbackState(entryId);
    } else if (target.closest(".dock-artwork-frame") && track) {
      add("copyTrack", t("contextCopyTrack"), "copy", copyText);
      const image = doc.querySelector<HTMLImageElement>(".dock-artwork:not([hidden])");
      const imageSource = image?.src;
      if (image && imageSource)
        add("copyImage", t("contextCopyImage"), "image", () =>
          notifyOperation(async () => {
            if (!image.isConnected || image.src !== imageSource || host.track() !== track)
              throw new Error("Image unavailable");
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
      addFeedback((dislike) => {
        if (host.track() === track) host.feedback(dislike);
      }, true);
      feedbackState = Promise.resolve(host.currentFeedbackState());
    } else if (target.closest(".main-artwork-clip")) {
      const image = doc.querySelector<HTMLImageElement>(".main-artwork:not([hidden])");
      const imageSource = image?.src;
      if (image && imageSource)
        add("saveImage", t("contextSaveImage"), "image", () => {
          if (!image.isConnected || image.src !== imageSource) return;
          const link = doc.createElement("a");
          link.href = imageSource;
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
        const titlebar = target.closest<HTMLElement>("header.bezdna-titlebar");
        if (!titlebar) return;
        const controls = titlebar.querySelectorAll<HTMLElement>(
          ".bezdna-titlebar__development bezdna-button",
        );
        for (const [index, control] of [...controls].entries()) {
          const button = control.querySelector<HTMLButtonElement>("button");
          const label = button?.getAttribute("aria-label");
          const icon = control.querySelector("bezdna-icon")?.getAttribute("name");
          const id = control.hasAttribute("data-layout-inspector-trigger")
            ? "layoutInspector"
            : `tool${index}`;
          if (label && icon)
            add(
              id,
              label,
              icon,
              () => button?.click(),
              button?.getAttribute("aria-keyshortcuts") ?? undefined,
            );
        }
      }
    }
    if (!items.length) return;
    const opened = lifecycle.open(event, items, handlers, source);
    if (!opened) return;
    void feedbackState
      ?.then((state) => {
        if (card && card.dataset.entryId !== entryIdAtOpen) return;
        if (!card && track && host.track() !== track) return;
        for (const item of items) {
          if ("separator" in item || (item.id !== "like" && item.id !== "dislike")) continue;
          const active = state === (item.id === "like" ? "liked" : "disliked");
          item.checked = active;
          item.label = getActionTooltip(item.id, { active }).label;
          item.icon = getActionNotification(item.id, { active })!.icon;
        }
        opened.update(items);
      })
      .catch(() => {});
  };
  doc.addEventListener("contextmenu", onContext);
  return () => {
    doc.removeEventListener("contextmenu", onContext);
    lifecycle.dispose();
  };
}
