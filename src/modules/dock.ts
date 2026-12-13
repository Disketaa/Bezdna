import {
  matchesShortcut,
  playbackShortcuts,
  previousTrackShortcuts,
  nextTrackShortcuts,
  shuffleShortcuts,
  repeatShortcuts,
  muteShortcuts,
  likeShortcuts,
  dislikeShortcuts,
  volumeUpShortcuts,
  showCurrentTrackShortcuts,
  toggleQueueShortcuts,
  clearQueueShortcuts,
  queueScrollLeftShortcuts,
  queueScrollRightShortcuts,
  queueStartShortcuts,
  queueEndShortcuts,
  volumeDownShortcuts,
} from "../core/shortcuts";
import { t, trackCount } from "../core/i18n";
import { loadDockQueueCollapsed, saveDockQueueCollapsed } from "../core/session-storage";
import { formatPlaybackTime } from "../core/time";
import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaSeekBar, SliderBehavior } from "../ui/primitives/seek-bar";
import type { BezdnaIcon } from "../ui/primitives/icon";
import type { BezdnaSkeleton } from "../ui/primitives/skeleton";
import type { BezdnaText } from "../ui/primitives/text";
import type { Track } from "../core/ipc";
import type { BezdnaQueueStrip, QueueStripItem } from "../ui/components/queue-strip";
import type { PlaybackEntry } from "../core/playback-queue";
import { createImageLoader, type ImageResources, type ImageLease } from "./image-resources";

export const volumeSliderBehavior: SliderBehavior = {
  wheelStep: 5,
  continuous: true,
  followPosition: true,
  preview: (target, position, hoverTarget) => ({
    text: `${target}%`,
    shortcuts: (hoverTarget < position ? volumeDownShortcuts : volumeUpShortcuts).join(" "),
  }),
};

export function mountDockPlayback(
  constructors: {
    button: typeof BezdnaButton;
    icon: typeof BezdnaIcon;
    seekBar: typeof BezdnaSeekBar;
    text: typeof BezdnaText;
    skeleton: typeof BezdnaSkeleton;
    queueStrip: typeof BezdnaQueueStrip;
  },
  dock: HTMLElement,
  toggle: () => void,
  skip: (direction: -1 | 1) => void,
  shuffle: () => void,
  repeat: () => void,
  seek: (positionMs: number) => void,
  selectQueueEntry: (id: string) => void,
  removeQueueEntry: (id: string) => Promise<void>,
  reorderQueueEntry: (id: string, targetId: string) => Promise<void>,
  clearQueue: () => void,
  setVolume: (volume: number) => void,
  toggleMute: () => void,
  images: ImageResources,
  resolveArtistAvatar: (artistId: string) => Promise<string | null>,
  toggleLike: (dislike: boolean) => void,
  setArtworkWidth: (width: number | null) => void,
): {
  update: (playing: boolean, available: boolean, repeating: boolean, track: Track | null) => void;
  animatePress: () => void;
  readonly queueCollapsed: boolean;
  showCurrentTrack: () => void;
  toggleQueueVisibility: () => void;
  requestClearQueue: () => void;
  scrollQueue: (direction: -1 | 1, toBoundary?: boolean) => void;
  animateSkip: (direction: -1 | 1) => void;
  animateMode: (mode: "shuffle" | "repeat") => void;
  animateMute: () => void;
  animateSeek: () => void;
  animateVolume: () => void;
  updateSeek: (positionMs: number, durationMs: number, loading: boolean) => void;
  updateQueue: (entries: PlaybackEntry[], currentIndex: number, shuffle?: boolean) => void;
  updateVolume: (volume: number, muted: boolean) => void;
  updateLike: (liked: boolean, disliked: boolean) => void;
  dispose: () => void;
} {
  let disposed = false;
  const button = new constructors.button();
  button.variant = "playback";
  button.shortcut = playbackShortcuts.join(" ");
  const icon = new constructors.icon();
  icon.size = 32;
  button.content = [icon];
  button.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "mouse") event.preventDefault();
  });
  button.addEventListener("click", toggle);
  const createControl = (
    name: string,
    label: string,
    shortcut: readonly string[],
    action: () => void,
  ): { frame: HTMLElement; button: BezdnaButton } => {
    const frame = dock.ownerDocument.createElement("div");
    frame.className = "dock-control";
    const control = new constructors.button();
    control.variant = "navigation";
    control.size = "compact";
    control.shortcut = shortcut.join(" ");
    control.label = label;
    const glyph = new constructors.icon();
    glyph.name = name;
    glyph.size = 32;
    control.content = [glyph];
    control.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "mouse") event.preventDefault();
    });
    control.addEventListener("click", action);
    frame.append(control);
    return { frame, button: control };
  };
  const previous = createControl("previous", t("previousTrack"), previousTrackShortcuts, () =>
    skip(-1),
  );
  const next = createControl("next", t("nextTrack"), nextTrackShortcuts, () => skip(1));
  const shuffleControl = createControl("shuffle", t("shuffleQueue"), shuffleShortcuts, shuffle);
  const repeatControl = createControl("loop", t("repeat"), repeatShortcuts, repeat);
  const seekFrame = dock.ownerDocument.createElement("div");
  seekFrame.className = "dock-seek";
  const seekBar = new constructors.seekBar();
  seekBar.showDisabledTrack = true;
  seekBar.label = t("seekPosition");
  seekBar.duration = 0;
  seekBar.addEventListener("seek", (event) => seek((event as CustomEvent<number>).detail));
  seekFrame.append(seekBar);
  const queueFrame = dock.ownerDocument.createElement("div");
  queueFrame.className = "dock-queue";
  const elapsedFrame = dock.ownerDocument.createElement("div");
  elapsedFrame.className = "dock-queue-time dock-elapsed";
  const animateDigitChange = (frame: HTMLElement, text: BezdnaText, value: string): void => {
    frame.classList.remove("dock-digit-appear");
    text.value = value;
    void frame.offsetWidth;
    frame.classList.add("dock-digit-appear");
  };
  const elapsedDigits: { frame: HTMLElement; text: BezdnaText }[] = [];
  const updateElapsed = (value: string): void => {
    elapsedFrame.setAttribute("aria-label", value);
    while (elapsedDigits.length < value.length) {
      const frame = dock.ownerDocument.createElement("span");
      frame.setAttribute("aria-hidden", "true");
      const text = new constructors.text();
      frame.append(text);
      elapsedFrame.prepend(frame);
      elapsedDigits.unshift({ frame, text });
    }
    while (elapsedDigits.length > value.length) elapsedDigits.shift()?.frame.remove();
    for (const [index, digit] of elapsedDigits.entries()) {
      const character = value[index] ?? "";
      if (digit.text.textContent === character) continue;
      animateDigitChange(digit.frame, digit.text, character);
    }
  };
  updateElapsed("0:00");
  const queueContent = dock.ownerDocument.createElement("div");
  queueContent.className = "dock-queue-content";
  const queueCards = dock.ownerDocument.createElement("div");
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
  const queueHeader = dock.ownerDocument.createElement("div");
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
  dock.ownerDocument.addEventListener("wheel", onQueueShortcutWheel, {
    capture: true,
    passive: false,
  });
  queueContent.addEventListener("wheel", onQueueWheel, { passive: false });
  let queueLength = 0;
  let queueCurrentIndex = -1;
  let locationEntryId: string | undefined;
  const createQueueControl = (kind: "left" | "right" | "location" | "action") => {
    const frame = dock.ownerDocument.createElement("div");
    frame.className = "dock-queue-control";
    const control = new constructors.button();
    control.variant = "navigation";
    control.setAttribute("data-queue-scroll", kind);
    control.rounded = true;
    control.tooltipAbove = true;
    frame.append(control);
    return { frame, control };
  };
  const { frame: queueSummary, control: queueToggle } = createQueueControl("action");
  queueSummary.classList.add("dock-queue-summary");
  queueSummary.hidden = true;
  const queueToggleIcon = new constructors.icon();
  queueToggleIcon.size = 16;
  queueToggleIcon.animateChanges = true;
  queueToggle.shortcut = toggleQueueShortcuts.join(" ");
  queueToggle.content = [queueToggleIcon, queueSummaryText];
  const queueArrows = ([-1, 1] as const).map((direction) => {
    const side = direction < 0 ? "left" : "right";
    const { frame, control } = createQueueControl(side);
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
    const countSlot = dock.ownerDocument.createElement("span");
    countSlot.className = "dock-queue-arrow-count";
    countSlot.append(count);
    count.value = "0";
    control.disabled = true;
    const content = dock.ownerDocument.createElement("span");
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
  const { frame: clearFrame, control: clearButton } = createQueueControl("action");
  clearButton.shortcut = clearQueueShortcuts.join(" ");
  clearButton.danger = true;
  const clearText = new constructors.text();
  const clearIcon = new constructors.icon();
  clearIcon.size = 16;
  clearIcon.animateChanges = true;
  clearText.value = t("clearQueueShort");
  const clearContent = dock.ownerDocument.createElement("span");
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
    clearIcon.tone = armed ? "danger" : "";
    clearButton.label = t(armed ? "confirmClearQueue" : "clearQueue");
    if (armed) clearTimer = window.setTimeout(() => setClearArmed(false), 5000);
  };
  setClearArmed(false);
  const requestClearQueue = (): void => {
    if (queueLength === 0) return;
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
  dock.ownerDocument.addEventListener("pointerdown", cancelClearOnPointer, true);
  dock.ownerDocument.addEventListener("keydown", cancelClearOnKey, true);
  dock.ownerDocument.addEventListener("wheel", cancelClearOnWheel, true);
  clearButton.addEventListener("click", requestClearQueue);
  clearButton.addEventListener("focusout", () => setClearArmed(false));
  clearButton.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && clearArmed) {
      event.stopPropagation();
      setClearArmed(false);
    }
  });
  const locationTrack = dock.ownerDocument.createElement("div");
  locationTrack.className = "dock-queue-location-track";
  const { frame: locationFrame, control: locationButton } = createQueueControl("location");
  locationFrame.classList.add("dock-queue-location");
  locationButton.label = t("queueCurrentTrack");
  locationButton.shortcut = showCurrentTrackShortcuts.join(" ");
  locationButton.disabled = true;
  const locationGlyph = dock.ownerDocument.createElement("span");
  locationGlyph.className = "dock-queue-location-glyph";
  const locationIcon = new constructors.icon();
  locationIcon.name = "thick_location";
  locationIcon.size = 16;
  locationGlyph.append(locationIcon);
  locationButton.content = [locationGlyph];
  const showCurrentTrack = (): void => queueStrip.scrollToTrack(queueCurrentIndex);
  locationButton.addEventListener("click", showCurrentTrack);
  locationTrack.append(locationFrame);
  queueHeader.append(
    queueSummary,
    queueArrows[0]!.frame,
    locationTrack,
    queueArrows[1]!.frame,
    clearFrame,
  );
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
    if (validCurrent) {
      const center = currentLeft + cardWidth / 2;
      const aligned = center - locationTrack.offsetLeft;
      const trackWidth = locationTrack.clientWidth;
      const bounded = Math.max(0, Math.min(1, center / width)) * trackWidth;
      const position = aligned + (bounded - aligned) * proximity;
      locationFrame.style.left = `${Math.max(0, Math.min(trackWidth, position))}px`;
    }
    locationFrame.hidden = !validCurrent;
    locationFrame.inert = queueCollapsed || !validCurrent;
    const angle = 45 * Math.sign(distance);
    locationGlyph.style.rotate = `${angle}deg`;
    locationButton.disabled = !validCurrent;
  };
  const updateQueueArrows = (): void => {
    const { width, gap, step } = queueStrip.geometry;
    const overflow = queueLength * step - gap > width + 1;
    const destination = queueStrip.scrollDestination;
    const left = step > 0 ? Math.max(0, Math.ceil((destination - 1) / step)) : 0;
    const right =
      step > 0 ? Math.max(0, queueLength - Math.floor((destination + width + gap + 1) / step)) : 0;
    for (const [index, count] of [left, right].entries()) {
      const arrow = queueArrows[index]!;
      const unavailable = !overflow || count === 0;
      arrow.frame.toggleAttribute("data-edge-hidden", unavailable);
      arrow.frame.inert = queueCollapsed || unavailable;
      arrow.control.disabled = unavailable;
      const value = count > 99 ? "99+" : String(count);
      if (arrow.count.textContent !== value)
        animateDigitChange(arrow.countSlot, arrow.count, value);
    }
  };
  const updateQueueNavigation = (): void => {
    updateQueueLocation();
    updateQueueArrows();
  };
  const syncQueueVisibility = (): void => {
    queueContent.toggleAttribute("data-collapsed", queueCollapsed);
    queueStrip.inert = queueCollapsed;
    updateQueueNavigation();
    queueToggle.label = t(queueCollapsed ? "revealQueue" : "hideQueue");
    queueToggleIcon.name = queueCollapsed ? "thick_chevron_up" : "thick_chevron_down";
  };
  syncQueueVisibility();
  const toggleQueueVisibility = (): void => {
    queueCollapsed = !queueCollapsed;
    if (queueCollapsed) queueStrip.cancelDrag();
    syncQueueVisibility();
    saveDockQueueCollapsed(queueCollapsed);
  };
  queueToggle.addEventListener("click", toggleQueueVisibility);
  queueStrip.addEventListener("scroll", updateQueueNavigation);
  queueStrip.addEventListener("queue-visible", updateQueueNavigation);
  queueStrip.addEventListener("queue-scroll-target", updateQueueArrows);
  const onQueueResize = (): void => {
    const { width, gap, step } = queueStrip.geometry;
    if (width > 0) setArtworkWidth(step * 2 - gap);
    updateQueueNavigation();
  };
  queueStrip.addEventListener("queue-geometry", onQueueResize);
  const durationFrame = dock.ownerDocument.createElement("div");
  durationFrame.className = "dock-queue-time";
  const duration = new constructors.text();
  duration.value = "0:00";
  durationFrame.append(duration);
  queueFrame.append(elapsedFrame, queueContent, durationFrame);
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
  const updateQueue = (entries: PlaybackEntry[], currentIndex: number, shuffled = false): void => {
    queueLength = entries.length;
    queueCurrentIndex = currentIndex >= 0 && currentIndex < entries.length ? currentIndex : -1;
    const currentEntryId = entries[queueCurrentIndex]?.id;
    if (currentEntryId !== locationEntryId) {
      locationEntryId = currentEntryId;
      if (currentEntryId !== undefined) {
        const appearance = dock.ownerDocument.createElement("span");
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
    queueSummary.hidden = queueLength === 0;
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
  const coverFrame = dock.ownerDocument.createElement("div");
  coverFrame.className = "dock-cover";
  const artworkFrame = dock.ownerDocument.createElement("div");
  artworkFrame.className = "artwork-frame dock-artwork-frame";
  artworkFrame.hidden = true;
  const skeleton = new constructors.skeleton();
  skeleton.hidden = true;
  const cover = dock.ownerDocument.createElement("img");
  cover.className = "dock-artwork";
  cover.alt = "";
  cover.hidden = true;
  const likeFrame = dock.ownerDocument.createElement("div");
  likeFrame.className = "dock-like";
  const likeButton = new constructors.button();
  likeButton.variant = "navigation";
  likeButton.rounded = true;
  const likeIcon = new constructors.icon();
  likeIcon.size = 16;
  likeIcon.animateChanges = true;
  likeButton.content = [likeIcon];
  let altHeld = false;
  let liked = false;
  let disliked = false;
  likeButton.addEventListener("click", (event) =>
    toggleLike(altHeld || (event instanceof MouseEvent && event.altKey)),
  );
  likeFrame.append(likeButton);
  const details = dock.ownerDocument.createElement("div");
  details.className = "dock-track-details text-appear";
  const titleFrame = dock.ownerDocument.createElement("div");
  titleFrame.className = "dock-track-title";
  const artistFrame = dock.ownerDocument.createElement("div");
  artistFrame.className = "dock-track-artist";
  const title = new constructors.text();
  title.variant = "track-title";
  const artist = new constructors.text();
  const artistLabel = dock.ownerDocument.createElement("div");
  artistLabel.className = "dock-artist-label";
  artistLabel.append(artist);
  const avatar = dock.ownerDocument.createElement("img");
  avatar.className = "dock-artist-avatar";
  avatar.alt = "";
  avatar.hidden = true;
  const avatarFrame = dock.ownerDocument.createElement("span");
  avatarFrame.className = "dock-artist-avatar-frame";
  avatarFrame.append(avatar);
  titleFrame.append(title);
  artistFrame.append(artistLabel, avatarFrame);
  details.append(titleFrame, artistFrame);
  artworkFrame.append(skeleton, cover, likeFrame);
  coverFrame.append(artworkFrame, details);
  const coverImage = createImageLoader(images, cover, (loading) => {
    skeleton.hidden = !loading;
  });
  const updateCover = (url: string | null): void => {
    artworkFrame.hidden = !url;
    coverImage.update(url);
  };
  const avatarImage = createImageLoader(images, avatar);
  let avatarKey = "";
  let avatarRevision = 0;
  const updateTrackAvatar = (track: Track | null): void => {
    const direct = track?.avatar_url ?? "";
    const artistId = track?.id.startsWith("ym:") ? (track.artist_id ?? "") : "";
    const key = direct ? `url:${direct}` : artistId ? `yandex:${artistId}` : "";
    if (key === avatarKey) return;
    avatarKey = key;
    const revision = ++avatarRevision;
    avatarImage.update(direct || null);
    if (direct || !artistId) return;
    void resolveArtistAvatar(artistId)
      .then((url) => {
        if (!disposed && avatarRevision === revision) avatarImage.update(url);
      })
      .catch((error: unknown) => {
        if (avatarRevision === revision) console.warn("Artist avatar could not be resolved", error);
      });
  };
  const controls = dock.ownerDocument.createElement("div");
  controls.className = "dock-controls";
  controls.append(shuffleControl.frame, previous.frame, button, next.frame, repeatControl.frame);
  const volumeFrame = dock.ownerDocument.createElement("div");
  volumeFrame.className = "dock-volume";
  const volumeButton = new constructors.button();
  const volumeButtonFrame = dock.ownerDocument.createElement("div");
  volumeButtonFrame.className = "dock-control";
  volumeButton.variant = "navigation";
  volumeButton.size = "compact";
  volumeButton.shortcut = muteShortcuts.join(" ");
  volumeButton.addEventListener("click", toggleMute);
  const volumeIcon = new constructors.icon();
  volumeIcon.size = 32;
  volumeIcon.animateChanges = true;
  volumeButton.content = [volumeIcon];
  const volumeTrack = dock.ownerDocument.createElement("div");
  volumeTrack.className = "dock-volume-track";
  const volumeBar = new constructors.seekBar();
  volumeBar.rounded = true;
  volumeBar.behavior = volumeSliderBehavior;
  volumeBar.label = t("volumeLabel");
  volumeBar.duration = 100;
  volumeBar.addEventListener("seek", (event) => {
    setVolume((event as CustomEvent<number>).detail / 100);
  });
  volumeTrack.append(volumeBar);
  volumeButtonFrame.append(volumeButton);
  volumeFrame.append(volumeButtonFrame, volumeTrack);
  dock.append(queueFrame, seekFrame, coverFrame, controls, volumeFrame);
  const syncLike = (): void => {
    const showDislike = altHeld || disliked;
    coverFrame.toggleAttribute("data-liked", liked && !altHeld);
    coverFrame.toggleAttribute("data-disliked", showDislike);
    coverFrame.toggleAttribute("data-dislike-mode", altHeld);
    likeButton.pressed = showDislike ? disliked : liked;
    likeButton.label = t(
      showDislike ? (disliked ? "removeDislike" : "dislike") : liked ? "removeLike" : "like",
    );
    likeButton.shortcut = (
      altHeld
        ? dislikeShortcuts
        : disliked
          ? likeShortcuts
          : [...likeShortcuts, ...dislikeShortcuts]
    ).join(" ");
    likeIcon.name = showDislike
      ? disliked
        ? "broken_heart_filled"
        : "broken_heart"
      : liked
        ? "heart_filled"
        : "heart";
    likeIcon.tone = showDislike ? "danger" : "";
  };
  const setAlt = (value: boolean): void => {
    if (altHeld === value) return;
    altHeld = value;
    syncLike();
    for (const arrow of queueArrows) {
      const left = arrow.direction < 0;
      arrow.glyph.name = value
        ? left
          ? "thick_chevron_stop_left"
          : "thick_chevron_stop_right"
        : left
          ? "thick_chevron_left"
          : "thick_chevron_right";
      arrow.control.label = t(
        value
          ? left
            ? "queueScrollStart"
            : "queueScrollEnd"
          : left
            ? "queueScrollLeft"
            : "queueScrollRight",
      );
      arrow.control.shortcut = (
        value
          ? left
            ? queueStartShortcuts
            : queueEndShortcuts
          : left
            ? queueScrollLeftShortcuts
            : queueScrollRightShortcuts
      ).join(" ");
    }
  };
  const view = dock.ownerDocument.defaultView!;
  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key === "Alt") event.preventDefault();
    setAlt(
      !dock.ownerDocument.documentElement.hasAttribute("data-layout-inspector-active") &&
        (event.altKey || event.key === "Alt"),
    );
  };
  const onKeyUp = (event: KeyboardEvent): void => {
    if (event.key === "Alt") event.preventDefault();
    setAlt(event.key === "Alt" ? false : event.altKey);
  };
  const onBlur = (): void => setAlt(false);
  view.addEventListener("keydown", onKeyDown, true);
  view.addEventListener("keyup", onKeyUp, true);
  view.addEventListener("blur", onBlur);
  let displayedTrackId: string | null = null;
  const observer = new MutationObserver(() => {
    if (!dock.isConnected) dispose();
  });
  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    window.clearTimeout(clearTimer);
    dock.ownerDocument.removeEventListener("pointerdown", cancelClearOnPointer, true);
    dock.ownerDocument.removeEventListener("keydown", cancelClearOnKey, true);
    dock.ownerDocument.removeEventListener("wheel", cancelClearOnWheel, true);
    dock.ownerDocument.removeEventListener("wheel", onQueueShortcutWheel, true);
    avatarRevision += 1;
    observer.disconnect();
    view.removeEventListener("keydown", onKeyDown, true);
    view.removeEventListener("keyup", onKeyUp, true);
    view.removeEventListener("blur", onBlur);
    coverImage.dispose();
    queueContent.removeEventListener("wheel", onQueueWheel);
    queueStrip.removeEventListener("queue-geometry", onQueueResize);
    queueStrip.removeEventListener("scroll", updateQueueNavigation);
    queueStrip.removeEventListener("queue-visible", updateQueueNavigation);
    queueStrip.removeEventListener("queue-scroll-target", updateQueueArrows);
    avatarImage.dispose();
    for (const image of queueImages.values()) image.lease.release();
    queueImages.clear();
  };
  observer.observe(dock.ownerDocument, { childList: true, subtree: true });
  return {
    dispose,
    updateQueue,
    updateLike: (nextLiked, nextDisliked) => {
      liked = nextLiked;
      disliked = nextDisliked;
      syncLike();
    },
    updateVolume: (volume, muted) => {
      const effective = muted ? 0 : volume;
      volumeBar.position = Math.round(effective * 100);
      const iconName = effective <= 0 ? "volume_mute" : effective >= 0.5 ? "volume_max" : "volume";
      if (volumeIcon.name !== iconName) volumeIcon.name = iconName;
      volumeIcon.tone = effective <= 0 ? "danger" : "";
      volumeButton.label = t(effective <= 0 ? "unmute" : "mute");
    },
    update: (playing, available, repeating, track) => {
      updateCover(track?.thumbnail_url ?? null);
      updateTrackAvatar(track);
      if (title.textContent !== (track?.title ?? "")) title.value = track?.title ?? "";
      if (artist.textContent !== (track?.artist ?? "")) artist.value = track?.artist ?? "";
      const trackId = track?.id ?? null;
      if (trackId !== displayedTrackId) {
        displayedTrackId = trackId;
        details.classList.remove("text-appear");
        if (trackId) {
          void details.offsetWidth;
          details.classList.add("text-appear");
        }
      }
      button.disabled = !available;
      previous.button.disabled = !available;
      next.button.disabled = !available;
      shuffleControl.button.disabled = !available;
      repeatControl.button.disabled = !available;
      repeatControl.button.pressed = repeating;
      repeatControl.button.label = t(repeating ? "disableRepeat" : "repeat");
      button.label = t(playing ? "pause" : "play");
      button.pressed = playing;
      icon.name = playing ? "pause" : "play";
    },
    updateSeek: (positionMs, durationMs, loading) => {
      const elapsedText = formatPlaybackTime(Math.max(0, positionMs));
      const durationText = formatPlaybackTime(Math.max(0, durationMs));
      updateElapsed(elapsedText);
      if (duration.textContent !== durationText) duration.value = durationText;
      seekBar.loading = loading;
      seekBar.duration = durationMs;
      seekBar.position = positionMs;
    },
    animatePress: () => button.animatePress(),
    get queueCollapsed() {
      return queueCollapsed;
    },
    showCurrentTrack: () => {
      locationButton.animatePress();
      showCurrentTrack();
    },
    toggleQueueVisibility: () => {
      queueToggle.animatePress();
      toggleQueueVisibility();
    },
    requestClearQueue: () => {
      clearButton.animatePress();
      requestClearQueue();
    },
    scrollQueue: (direction, toBoundary) =>
      queueArrows[direction === -1 ? 0 : 1]!.activate(toBoundary),
    animateMute: () => {
      volumeButton.animatePress();
      volumeBar.animateHover();
    },
    animateSeek: () => seekBar.animateHover(),
    animateVolume: () => volumeBar.animateHover(),
    animateSkip: (direction) => (direction === -1 ? previous : next).button.animatePress(),
    animateMode: (mode) =>
      (mode === "shuffle" ? shuffleControl : repeatControl).button.animatePress(),
  };
}
