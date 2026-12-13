import { getActionNotification, getActionTooltip } from "../core/actions";
import { t, trackCount } from "../core/i18n";
import { NotificationController, type NotificationPayload } from "../core/notifications";
import type { PlaybackEntry } from "../core/playback-queue";
import { loadDockQueueCollapsed, saveDockQueueCollapsed } from "../core/session-storage";
import {
  clearQueueShortcuts,
  matchesShortcut,
  queueEndShortcuts,
  queueScrollLeftShortcuts,
  queueScrollRightShortcuts,
  queueStartShortcuts,
} from "../core/shortcuts";
import type { BezdnaQueueStrip, QueueStripItem } from "../ui/components/queue-strip";
import type { BezdnaNotification } from "../ui/components/notification";
import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaIcon } from "../ui/primitives/icon";
import type { BezdnaText } from "../ui/primitives/text";
import type { ImageLease, ImageResources } from "./image-resources";

export interface DockQueueConstructors {
  button: typeof BezdnaButton;
  icon: typeof BezdnaIcon;
  text: typeof BezdnaText;
  queueStrip: typeof BezdnaQueueStrip;
  notification: typeof BezdnaNotification;
}

export interface DockQueueOptions {
  document: Document;
  constructors: DockQueueConstructors;
  images: ImageResources;
  animateDigitChange: (frame: HTMLElement, text: BezdnaText, value: string) => void;
  selectQueueEntry: (id: string) => void;
  removeQueueEntry: (id: string) => Promise<void>;
  reorderQueueEntry: (id: string, targetId: string) => Promise<void>;
  clearQueue: () => void;
}

export interface DockQueueController {
  readonly element: HTMLElement;
  readonly queueStrip: BezdnaQueueStrip;
  readonly collapsed: boolean;
  update: (entries: PlaybackEntry[], currentIndex: number, shuffled?: boolean) => void;
  showCurrentTrack: (animate?: boolean) => void;
  scroll: (direction: -1 | 1, toBoundary?: boolean) => void;
  toggleVisibility: (animate?: boolean) => void;
  requestClear: (animate?: boolean) => void;
  setBoundaryMode: (boundary: boolean) => void;
  cancelClear: () => void;
  showNotification: (payload: NotificationPayload) => void;
  notifyAdded: (count: number) => void;
  notifyRemoved: (count?: number) => void;
  notifySeek: (deltaMs: number, positionMs: number) => void;
  dispose: () => void;
}

export function mountDockQueue({
  document: doc,
  constructors,
  images,
  animateDigitChange,
  selectQueueEntry,
  removeQueueEntry,
  reorderQueueEntry,
  clearQueue,
}: DockQueueOptions): DockQueueController {
  let disposed = false;
  const queueContent = doc.createElement("div");
  queueContent.className = "dock-queue-content";
  const queueCards = doc.createElement("div");
  queueCards.className = "dock-queue-cards";
  const queueStrip = new constructors.queueStrip();
  queueStrip.playLabel = t("playCard");
  queueStrip.addEventListener("queue-select", (event) =>
    selectQueueEntry((event as CustomEvent<string>).detail),
  );
  queueStrip.addEventListener(
    "queue-remove",
    (event) =>
      void removeQueueEntry((event as CustomEvent<string>).detail).finally(() =>
        queueStrip.finishDrop(),
      ),
  );
  queueStrip.addEventListener("queue-reorder", (event) => {
    const { id, targetId } = (event as CustomEvent<{ id: string; targetId: string }>).detail;
    void reorderQueueEntry(id, targetId).finally(() => queueStrip.finishDrop());
  });
  const queueSummaryText = new constructors.text();
  const queueHeader = doc.createElement("div");
  queueHeader.className = "dock-queue-header";
  queueCards.append(queueStrip);
  queueContent.append(queueCards, queueHeader);

  let queueCollapsed = loadDockQueueCollapsed();
  const onQueueWheel = (event: WheelEvent): void => {
    if (!event.defaultPrevented && !queueCollapsed && !queueStrip.hidden)
      queueStrip.handleWheel(event);
  };
  const onQueueShortcutWheel = (event: WheelEvent): void => {
    if (!event.shiftKey || event.defaultPrevented) return;
    onQueueWheel(event);
    if (event.defaultPrevented) event.stopPropagation();
  };
  doc.addEventListener("wheel", onQueueShortcutWheel, { capture: true, passive: false });
  queueContent.addEventListener("wheel", onQueueWheel, { passive: false });

  let queueLength = 0;
  let queueCurrentIndex = -1;
  let locationEntryId: string | undefined;

  const createQueueControl = () => {
    const frame = doc.createElement("div");
    frame.className = "dock-queue-control";
    const control = new constructors.button();
    control.variant = "navigation";
    control.size = "compact";
    control.rounded = true;
    control.tooltipAbove = true;
    frame.append(control);
    return { frame, control };
  };

  const { frame: queueSummary, control: queueToggle } = createQueueControl();
  queueSummary.classList.add("dock-queue-summary");
  queueSummary.hidden = true;
  const queueToggleIcon = new constructors.icon();
  queueToggleIcon.size = 16;
  queueToggleIcon.animateChanges = true;
  queueToggle.shortcut = getActionTooltip("queueVisibility").shortcuts;
  queueToggle.content = [queueToggleIcon, queueSummaryText];

  const queueArrows = ([-1, 1] as const).map((direction) => {
    const side = direction < 0 ? "left" : "right";
    const { frame, control } = createQueueControl();
    frame.classList.add("dock-queue-arrow");
    frame.dataset.direction = side;
    frame.setAttribute("data-edge-hidden", "");
    frame.inert = true;
    control.label = t(direction < 0 ? "queueScrollLeft" : "queueScrollRight");
    control.shortcut = (direction < 0 ? queueScrollLeftShortcuts : queueScrollRightShortcuts).join(
      " ",
    );
    const glyph = new constructors.icon();
    glyph.name = direction < 0 ? "thick_chevron_left" : "thick_chevron_right";
    glyph.size = 16;
    glyph.animateChanges = true;
    const count = new constructors.text();
    const countSlot = doc.createElement("span");
    countSlot.className = "dock-queue-arrow-count";
    countSlot.append(count);
    count.value = "0";
    control.disabled = true;
    const content = doc.createElement("span");
    content.className = "dock-queue-arrow-content";
    if (direction < 0) content.append(glyph, countSlot);
    else content.append(countSlot, glyph);
    control.content = [content];
    const activate = (toBoundary?: boolean): void => {
      control.animatePress();
      if (toBoundary) queueStrip.scrollToBoundary(direction);
      else queueStrip.scrollCards(direction);
    };
    control.addEventListener("click", (event) => activate(event.altKey));
    return { frame, count, countSlot, control, glyph, direction, activate };
  });

  const { frame: clearFrame, control: clearButton } = createQueueControl();
  clearButton.shortcut = getActionTooltip("queueClear").shortcuts;
  clearButton.danger = true;
  const clearText = new constructors.text();
  const clearIcon = new constructors.icon();
  clearIcon.size = 16;
  clearIcon.animateChanges = true;
  clearText.value = t("clearQueueShort");
  const clearContent = doc.createElement("span");
  clearContent.className = "dock-queue-clear-content";
  clearContent.append(clearText, clearIcon);
  clearButton.content = [clearContent];

  let clearArmed = false;
  let clearTimer = 0;
  const setClearArmed = (armed: boolean): void => {
    window.clearTimeout(clearTimer);
    clearArmed = armed;
    clearButton.pressed = armed;
    clearIcon.name = armed ? "thick_trash_filled" : "thick_trash";
    clearButton.label = getActionTooltip("queueClear", { armed }).label;
    if (armed) clearTimer = window.setTimeout(() => setClearArmed(false), 5000);
  };
  setClearArmed(false);

  const requestClearQueue = (): void => {
    if (queueLength === 0) return;
    clearButton.animatePress();
    if (!clearArmed) {
      setClearArmed(true);
      return;
    }
    setClearArmed(false);
    clearQueue();
  };
  const cancelClearOnPointer = (event: PointerEvent): void => {
    if (clearArmed && event.target instanceof Node && !clearButton.contains(event.target)) {
      setClearArmed(false);
    }
  };
  const cancelClearOnKey = (event: KeyboardEvent): void => {
    if (!clearArmed || event.repeat) return;
    if (["Alt", "Control", "Shift", "Meta"].includes(event.key)) return;
    const target = event.target instanceof Element ? event.target : null;
    const editing = target?.closest(
      'input, textarea, select, [contenteditable]:not([contenteditable="false"])',
    );
    if (!editing && matchesShortcut(event, clearQueueShortcuts)) return;
    if (target && clearButton.contains(target) && (event.key === "Enter" || event.key === " "))
      return;
    setClearArmed(false);
  };
  const cancelClearOnWheel = (): void => {
    if (clearArmed) setClearArmed(false);
  };
  doc.addEventListener("pointerdown", cancelClearOnPointer, true);
  doc.addEventListener("keydown", cancelClearOnKey, true);
  doc.addEventListener("wheel", cancelClearOnWheel, true);
  clearButton.addEventListener("click", requestClearQueue);
  clearButton.addEventListener("focusout", () => setClearArmed(false));
  clearButton.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && clearArmed) {
      event.stopPropagation();
      setClearArmed(false);
    }
  });

  const locationTrack = doc.createElement("div");
  locationTrack.className = "dock-queue-location-track";
  const { frame: locationFrame, control: locationButton } = createQueueControl();
  locationFrame.classList.add("dock-queue-location");
  const locationTooltip = getActionTooltip("queueShowCurrent");
  locationButton.label = locationTooltip.label;
  locationButton.shortcut = locationTooltip.shortcuts;
  locationButton.disabled = true;
  const locationGlyph = doc.createElement("span");
  locationGlyph.className = "dock-queue-location-glyph";
  const locationIcon = new constructors.icon();
  locationIcon.name = "thick_location";
  locationIcon.size = 16;
  locationGlyph.append(locationIcon);
  locationButton.content = [locationGlyph];
  const showCurrentTrack = (): void => queueStrip.scrollToTrack(queueCurrentIndex);
  locationButton.addEventListener("click", showCurrentTrack);
  const notificationFrame = doc.createElement("div");
  notificationFrame.className = "dock-queue-notification";
  const notificationElement = new constructors.notification();
  notificationFrame.append(notificationElement);
  const notifications = new NotificationController({
    prefersReducedMotion: () =>
      doc.defaultView?.matchMedia("(prefers-reduced-motion: reduce)").matches ?? false,
    onChange: (state) => {
      const active = Boolean(state?.visible);
      queueHeader.toggleAttribute("data-notifying", active);
      locationFrame.inert = active || queueCollapsed || locationFrame.hasAttribute("hidden");
      if (!state) {
        notificationElement.visible = false;
        notificationElement.continuous = false;
        return;
      }
      notificationElement.continuous = state.continuous;
      notificationElement.message = state.message;
      notificationElement.icon = "";
      notificationElement.tone = state.tone;
      notificationElement.visible = state.visible;
    },
  });
  locationTrack.append(locationFrame);

  queueHeader.append(
    queueSummary,
    queueArrows[0]!.frame,
    locationTrack,
    queueArrows[1]!.frame,
    clearFrame,
    notificationFrame,
  );

  let locationTrackLeft = 0;
  let locationTrackWidth = 0;
  const measureLocationTrack = (): void => {
    locationTrackLeft = locationTrack.offsetLeft;
    locationTrackWidth = locationTrack.clientWidth;
  };

  const updateQueueLocation = (): void => {
    const { width, gap, step } = queueStrip.geometry;
    const cardWidth = step - gap;
    const validCurrent =
      queueCurrentIndex >= 0 && queueCurrentIndex < queueLength && width > 0 && cardWidth > 0;
    const currentLeft = queueCurrentIndex * step - queueStrip.scrollLeft;
    const outsideLeft = Math.max(0, -currentLeft - 1);
    const outsideRight = Math.max(0, currentLeft + cardWidth - width - 1);
    const distance = validCurrent ? outsideLeft - outsideRight : 0;
    const proximity = validCurrent ? Math.min(1, Math.abs(distance) / cardWidth) : 0;
    let delta = distance;
    if (validCurrent && locationTrackWidth > 0) {
      const center = currentLeft + cardWidth / 2;
      const aligned = center - locationTrackLeft;
      const bounded = Math.max(0, Math.min(1, center / width)) * locationTrackWidth;
      const position = aligned + (bounded - aligned) * proximity;
      const clamped = Math.max(0, Math.min(locationTrackWidth, position));
      locationFrame.style.left = `${clamped}px`;
      delta = locationTrackLeft + clamped - center;
    }
    locationFrame.hidden = !validCurrent;
    locationFrame.inert =
      queueCollapsed || !validCurrent || queueHeader.hasAttribute("data-notifying");
    const angle = Math.abs(delta) > 1 ? 45 * Math.sign(delta) : 0;
    locationGlyph.style.rotate = `${angle}deg`;
    locationButton.disabled = !validCurrent;
  };

  const updateQueueArrows = (): boolean => {
    const { width, gap, step } = queueStrip.geometry;
    const overflow = queueLength * step - gap > width + 1;
    const destination = queueStrip.scrollDestination;
    const left = step > 0 ? Math.max(0, Math.ceil((destination - 1) / step)) : 0;
    const right =
      step > 0 ? Math.max(0, queueLength - Math.floor((destination + width + gap + 1) / step)) : 0;
    let layoutChanged = false;
    for (const [index, count] of [left, right].entries()) {
      const arrow = queueArrows[index]!;
      const unavailable = !overflow || count === 0;
      if (arrow.frame.hasAttribute("data-edge-hidden") !== unavailable) {
        arrow.frame.toggleAttribute("data-edge-hidden", unavailable);
        layoutChanged = true;
      }
      arrow.frame.inert = queueCollapsed || unavailable;
      arrow.control.disabled = unavailable;
      const value = count > 99 ? "99+" : String(count);
      if (arrow.count.textContent !== value)
        animateDigitChange(arrow.countSlot, arrow.count, value);
    }
    return layoutChanged;
  };

  const updateQueueNavigation = (): void => {
    if (updateQueueArrows() || locationTrackWidth === 0) measureLocationTrack();
    updateQueueLocation();
  };

  const syncQueueVisibility = (): void => {
    queueContent.toggleAttribute("data-collapsed", queueCollapsed);
    queueStrip.inert = queueCollapsed;
    updateQueueNavigation();
    queueToggle.label = getActionTooltip("queueVisibility", { collapsed: queueCollapsed }).label;
    queueToggleIcon.name = queueCollapsed ? "thick_chevron_up" : "thick_chevron_down";
  };
  syncQueueVisibility();

  const toggleVisibility = (): void => {
    queueCollapsed = !queueCollapsed;
    if (queueCollapsed) queueStrip.cancelDrag();
    syncQueueVisibility();
    saveDockQueueCollapsed(queueCollapsed);
    const feedback = getActionNotification("queueVisibility", { collapsed: queueCollapsed });
    if (feedback) notifications.show(feedback);
  };
  queueToggle.addEventListener("click", toggleVisibility);
  queueStrip.addEventListener("scroll", updateQueueNavigation);
  queueStrip.addEventListener("queue-visible", updateQueueNavigation);
  queueStrip.addEventListener("queue-scroll-target", updateQueueArrows);

  const onQueueResize = (): void => {
    measureLocationTrack();
    updateQueueNavigation();
  };
  queueStrip.addEventListener("queue-geometry", onQueueResize);
  const locationTrackObserver =
    typeof ResizeObserver !== "undefined"
      ? new ResizeObserver(() => {
          measureLocationTrack();
          updateQueueLocation();
        })
      : undefined;
  locationTrackObserver?.observe(locationTrack);

  const queueImages = new Map<
    string,
    { source: string; lease: ImageLease; url?: string; settled: boolean }
  >();
  let queueItemsById = new Map<string, QueueStripItem>();
  let visibleIds: string[] = [];
  let visibleUpdatePending = false;
  queueStrip.addEventListener("queue-visible", (event) => {
    visibleIds = (event as CustomEvent<string[]>).detail;
    if (visibleUpdatePending) return;
    visibleUpdatePending = true;
    queueMicrotask(() => {
      visibleUpdatePending = false;
      if (disposed) return;
      const visible = new Set(visibleIds);
      for (const [id, image] of queueImages) {
        const item = queueItemsById.get(id);
        if (item?.imageKey !== image.source) {
          image.lease.release();
          queueImages.delete(id);
        }
      }
      for (const id of visible) {
        const source = queueItemsById.get(id)?.imageKey;
        if (!source) continue;
        const retained = queueImages.get(id);
        if (retained) {
          queueImages.delete(id);
          queueImages.set(id, retained);
          continue;
        }
        const image = {
          source,
          lease: images.acquire(source),
          url: undefined as string | undefined,
          settled: false,
        };
        queueImages.set(id, image);
        void image.lease.url.then((url) => {
          const item = queueItemsById.get(id);
          if (disposed || queueImages.get(id) !== image || item?.imageKey !== source) return;
          image.url = url ?? undefined;
          image.settled = true;
          item.image = image.url;
          item.loading = false;
          queueStrip.updateArtwork(id, image.url);
        });
      }
      let offscreen = 0;
      for (const id of queueImages.keys()) {
        if (!visible.has(id)) offscreen++;
      }
      for (const [id, image] of queueImages) {
        if (visible.has(id)) continue;
        if (offscreen <= 32 && (!image.settled || image.url)) continue;
        image.lease.release();
        queueImages.delete(id);
        const item = queueItemsById.get(id);
        if (item) {
          item.image = undefined;
          item.loading = true;
        }
        offscreen--;
      }
    });
  });

  const update = (entries: PlaybackEntry[], currentIndex: number, shuffled = false): void => {
    queueLength = entries.length;
    queueCurrentIndex = currentIndex >= 0 && currentIndex < entries.length ? currentIndex : -1;
    const currentEntryId = entries[queueCurrentIndex]?.id;
    if (currentEntryId !== locationEntryId) {
      locationEntryId = currentEntryId;
      if (currentEntryId !== undefined) {
        const appearance = doc.createElement("span");
        appearance.className = "text-appear";
        appearance.append(locationGlyph);
        locationButton.content = [appearance];
      }
    }
    clearButton.disabled = queueLength === 0;
    if (!queueLength) setClearArmed(false);
    const totalMs = entries.reduce((sum, entry) => {
      const trackDuration = entry.track.duration_ms;
      return sum + (Number.isFinite(trackDuration) ? Math.max(0, trackDuration) : 0);
    }, 0);
    const minutes = Math.floor(totalMs / 60000);
    const durationLabel =
      minutes >= 60
        ? t("durationHours", { hours: Math.floor(minutes / 60), minutes: minutes % 60 })
        : t("durationMinutes", { minutes });
    queueSummaryText.value = `${trackCount(queueLength)} \u2022 ${durationLabel}`;
    const wasSummaryHidden = queueSummary.hidden;
    queueSummary.hidden = queueLength === 0;
    if (wasSummaryHidden !== queueSummary.hidden || locationTrackWidth === 0)
      measureLocationTrack();
    const queueItems = entries.map((entry): QueueStripItem => {
      const image = queueImages.get(entry.id);
      const source = entry.track.thumbnail_url;
      const matching = image?.source === source;
      return {
        id: entry.id,
        title: entry.track.title,
        artist: entry.track.artist,
        active: entry.id === currentEntryId,
        disabled: entry.track.playable === false,
        image: matching ? image?.url : undefined,
        imageKey: source,
        loading: Boolean(source && (!matching || !image?.settled)),
      };
    });
    queueItemsById = new Map(queueItems.map((item) => [item.id, item]));
    queueStrip.setItems(queueItems, shuffled);
    updateQueueNavigation();
  };

  return {
    element: queueContent,
    queueStrip,
    get collapsed() {
      return queueCollapsed;
    },
    update,
    showCurrentTrack: (animate = false) => {
      if (animate) locationButton.animatePress();
      showCurrentTrack();
    },
    scroll: (direction, toBoundary) => {
      queueArrows[direction < 0 ? 0 : 1]?.activate(toBoundary);
    },
    toggleVisibility: (animate = false) => {
      if (animate) queueToggle.animatePress();
      toggleVisibility();
    },
    requestClear: (animate = false) => {
      if (animate) clearButton.animatePress();
      requestClearQueue();
    },
    setBoundaryMode: (boundary) => {
      for (const arrow of queueArrows) {
        const left = arrow.direction < 0;
        arrow.glyph.name = boundary
          ? left
            ? "thick_chevron_stop_left"
            : "thick_chevron_stop_right"
          : left
            ? "thick_chevron_left"
            : "thick_chevron_right";
        arrow.control.label = t(
          boundary
            ? left
              ? "queueScrollStart"
              : "queueScrollEnd"
            : left
              ? "queueScrollLeft"
              : "queueScrollRight",
        );
        arrow.control.shortcut = (
          boundary
            ? left
              ? queueStartShortcuts
              : queueEndShortcuts
            : left
              ? queueScrollLeftShortcuts
              : queueScrollRightShortcuts
        ).join(" ");
      }
    },
    cancelClear: () => setClearArmed(false),
    showNotification: (payload) => notifications.show(payload),
    notifyAdded: (count) => notifications.notifyAdded(count),
    notifyRemoved: (count) => notifications.notifyRemoved(count),
    notifySeek: (deltaMs, positionMs) => notifications.notifySeek(deltaMs, positionMs),
    dispose: () => {
      disposed = true;
      notifications.dispose();
      locationTrackObserver?.disconnect();
      window.clearTimeout(clearTimer);
      doc.removeEventListener("wheel", onQueueShortcutWheel, true);
      doc.removeEventListener("pointerdown", cancelClearOnPointer, true);
      doc.removeEventListener("keydown", cancelClearOnKey, true);
      doc.removeEventListener("wheel", cancelClearOnWheel, true);
      for (const image of queueImages.values()) image.lease.release();
      queueImages.clear();
    },
  };
}
