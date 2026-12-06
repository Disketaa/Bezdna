import { Component } from "../core/component";
import { t, trackCount } from "../core/i18n";
import type { AudioPeaks, Track } from "../core/ipc";
import "./music-card";
import type { MusicCard } from "./music-card";
import { closeIcon } from "./close-icon";
import { virtualQueueRange } from "../core/virtual-queue";
import { stepScroll, syncScrollFade } from "../core/scroll-fade";
import { createConfirmation } from "../core/confirmation";
import "../styles/confirmation.css";
import { chevronUp } from "./chevron";
import "../styles/scroll-fade.css";
import "./dive.css";

const DEFAULT_VISIBLE_QUEUE_CARDS = 6;
const QUEUE_HIDDEN_KEY = "bezdna:queueHidden";
const DRAG_THRESHOLD_PX = 6;
const REMOVE_THRESHOLD_PX = 48;
const SLIDE_DURATION_MS = 320;
const EXIT_DURATION_MS = 240;
const ENTER_STAGGER_MS = 35;
const SLIDE_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

type QueueNotificationIcon =
  | "shuffle"
  | "play"
  | "pause"
  | "trash"
  | "repeat"
  | "send"
  | "volume"
  | "volume_mute"
  | "heart"
  | "heart_filled"
  | "broken_heart"
  | "broken_heart_filled"
  | "skip_next"
  | "skip_previous"
  | "profile"
  | "dive_on"
  | "dive_off";

interface DragSession {
  pointerId: number;
  card: MusicCard;
  fromSlot: number;
  targetSlot: number;
  removing: boolean;
  startX: number;
  startY: number;
  active: boolean;
  cards: MusicCard[];
  rects: DOMRect[];
  slotPitch: number;
  expanded: boolean;
  sourceIndex: number;
  targetIndex: number;
  pointerX: number;
  pointerY: number;
  ghost: HTMLDivElement | null;
  scrollFrame: number | null;
}

export class Dive extends Component {
  private queueEl: HTMLDivElement | null = null;
  private flashEnabled = true;
  private queueHeader: HTMLDivElement | null = null;
  private expanded = false;
  private userQueueHidden = Dive.loadQueueHidden();
  private queueOnly = false;
  private tempQueueHidden: boolean | null = null;

  private static loadQueueHidden(): boolean {
    try {
      return localStorage.getItem(QUEUE_HIDDEN_KEY) === "1";
    } catch {
      return false;
    }
  }

  private saveQueueHidden(): void {
    try {
      localStorage.setItem(QUEUE_HIDDEN_KEY, this.userQueueHidden ? "1" : "0");
    } catch {
      // Ignore storage failures.
    }
  }
  private clearConfirmReset: (() => void) | null = null;
  private queueNotificationTimer: number | null = null;
  private queueNotificationSwapTimer: number | null = null;
  private pendingQueueNotification: { message: string; icon: QueueNotificationIcon } | null = null;
  private queueNotificationTotal: { kind: "added" | "removed" | "seek"; value: number } | null =
    null;
  private layoutAnimations: Animation[] = [];
  private activeQueueAnimations = new Set<Animation>();
  private pendingTransitionSync = false;
  private tracks: Track[] = [];
  private diveLoading = false;
  private queueEntries: Array<{ track: Track; key: string }> = [];
  private nextQueueKey = 0;
  private activeIndex = -1;
  private previousIndex = -1;
  private queuePositionMs = 0;
  private remainingDurationMs = 0;
  private playing = false;
  private visibleCardCount = DEFAULT_VISIBLE_QUEUE_CARDS;
  private queueResizeObserver: ResizeObserver | null = null;
  private virtualFrame: number | null = null;
  private scrollIdleTimer: number | null = null;
  private expandedBatchFrame: number | null = null;
  private expandedBatchGen = 0;
  private virtualScrollTarget: number | null = null;
  private virtualRange = { start: 0, end: 0, top: 0, bottom: 0 };

  private mountedCards = new Map<string, MusicCard>();
  private diveGlintEntryIds = new Set<string>();
  private diveEntryIds: Array<string | null> = [];
  private lastSlots: Array<{ key: string; index: number }> = [];
  private lastActiveKey: string | null = null;
  private drag: DragSession | null = null;
  private suppressClick = false;
  private pendingVisualRects: Map<string, DOMRect> | null = null;
  private pendingFromDrag = false;
  private pendingSync = false;

  protected override render(): void {
    if (!this.queueEl) {
      this.queueEl = this.querySelector<HTMLDivElement>(".dive__queue");
      if (!this.queueEl) {
        this.queueEl = document.createElement("div");
        this.queueEl.className = "dive__queue";
        this.queueEl.hidden = true;
        this.appendChild(this.queueEl);
      }
      this.queueHeader = document.createElement("div");
      this.queueHeader.className = "dive__queue-header";
      const summary = document.createElement("button");
      summary.type = "button";
      summary.className = "dive__queue-summary";
      summary.innerHTML = `<span class="dive__queue-summary-icon">${chevronUp("dive__queue-chevron")}<span class="dive__queue-notification-icon" aria-hidden="true"></span></span><span class="dive__queue-summary-content"><span class="dive__queue-summary-text"></span><span class="dive__queue-notification" role="status" aria-live="polite"></span></span>`;
      summary.setAttribute("aria-expanded", "false");
      summary.setAttribute("aria-label", t("showQueue"));
      summary.addEventListener("click", () => {
        if (this.isQueueBodyHidden()) {
          this.toggleQueueHidden();
        } else {
          this.toggleQueue();
        }
      });
      const clear = document.createElement("button");
      clear.type = "button";
      clear.className = "dive__queue-clear";
      clear.innerHTML = `<span class="dive__queue-clear-label confirmation-label">${t("clear")}</span><span class="dive__queue-clear-confirm confirmation-prompt" aria-hidden="true">${t("confirmClear")}</span><span class="dive__queue-clear-icon" aria-hidden="true"></span>`;
      clear.setAttribute("aria-label", t("clearQueue"));
      const confirmation = createConfirmation((confirming) => {
        clear.classList.toggle("dive__queue-clear--confirming", confirming);
        clear.classList.toggle("is-confirming", confirming);
        clear.setAttribute("aria-label", t(confirming ? "confirmClearQueue" : "clearQueue"));
        if (this.tracks.length === 1)
          clear.dataset.tooltip = t(confirming ? "confirmClearQueue" : "clearQueue");
      });
      this.clearConfirmReset = confirmation.reset;
      clear.addEventListener("blur", confirmation.reset);
      clear.addEventListener("click", () => {
        if (confirmation.confirm()) {
          this.dispatchEvent(new CustomEvent("queue-clear", { bubbles: true, composed: true }));
        }
      });
      const hide = document.createElement("button");
      hide.type = "button";
      hide.className = "dive__queue-hide";
      hide.innerHTML =
        '<svg class="dive__queue-hide-chevron" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M4 6L8 10L12 6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>';
      hide.setAttribute("aria-label", t("hideQueue"));
      hide.setAttribute("aria-pressed", "false");
      hide.dataset.tooltip = t("hideQueue");
      hide.dataset.shortcut = "Alt Q";
      hide.addEventListener("click", () => this.toggleQueueHidden());
      this.queueHeader.append(hide, summary, clear);
      this.bindQueueEvents(this.queueEl);
      this.queueEl.addEventListener(
        "scroll",
        () => {
          if (this.queueEl) {
            syncScrollFade(this.queueEl, this.expanded);
            if (this.expanded) {
              this.queueEl.classList.add("dive__queue--scrolling");
              if (this.scrollIdleTimer !== null) window.clearTimeout(this.scrollIdleTimer);
              this.scrollIdleTimer = window.setTimeout(() => {
                this.scrollIdleTimer = null;
                this.queueEl?.classList.remove("dive__queue--scrolling");
              }, 120);
            }
          }
          if (!this.expanded || this.expandedBatchFrame !== null || this.virtualFrame !== null)
            return;
          this.virtualFrame = requestAnimationFrame(() => {
            this.virtualFrame = null;
            if (this.expandedBatchFrame !== null) return;
            const range = this.getVirtualRange();
            if (
              range.start !== this.virtualRange.start ||
              range.end > this.virtualRange.end ||
              range.top !== this.virtualRange.top
            )
              this.syncQueue();
            if (this.drag?.expanded && this.drag.active) this.updateExpandedDrag();
          });
        },
        { passive: true },
      );
    }
    window.addEventListener("keydown", this.onQueueKeyDown);
    document.addEventListener("pointerdown", this.onOutsidePointerDown);
    if (!this.queueResizeObserver && typeof ResizeObserver !== "undefined") {
      this.queueResizeObserver = new ResizeObserver(() => {
        if (!this.queueEl || this.queueEl.hidden || this.expandedBatchFrame !== null) return;
        const expandedHeight = this.expanded ? this.queueEl.offsetHeight : 0;
        const queueRect = this.queueEl.getBoundingClientRect();
        const selfRect = this.getBoundingClientRect();
        const style = getComputedStyle(this.queueEl);
        const inset = queueRect.left - selfRect.left;
        const width = this.expanded
          ? Math.max(
              0,
              this.queueEl.clientWidth -
                (parseFloat(style.paddingLeft) || 0) -
                (parseFloat(style.paddingRight) || 0),
            )
          : Math.max(0, this.clientWidth - 2 * inset);
        const gap = parseFloat(style.columnGap) || 0;
        const cardWidth = (parseFloat(style.getPropertyValue("--space-16")) || 64) * 2;
        const overflowWidth = parseFloat(style.getPropertyValue("--space-10")) || 40;
        const columns = this.expanded ? style.gridTemplateColumns : "";
        const collapsedCount =
          width > 0
            ? Math.max(1, Math.floor((width + gap) / (Math.min(width, cardWidth) + gap)))
            : 0;
        const count =
          this.expanded && columns && columns !== "none"
            ? columns.trim().split(/\s+/).length
            : collapsedCount;

        if (this.expanded) this.style.setProperty("--queue-expanded-height", `${expandedHeight}px`);
        syncScrollFade(this.queueEl, this.expanded);
        this.syncBackdropHeight(queueRect.height);
        if (collapsedCount > 1) {
          this.queueEl.style.setProperty(
            "--queue-card-width",
            `${Math.max(0, (width - overflowWidth - gap * (collapsedCount - 1)) / (collapsedCount - 1))}px`,
          );
        }
        if (count < 1) return;
        const columnsChanged = count !== this.visibleCardCount;
        this.visibleCardCount = count;
        const range = this.expanded ? this.getVirtualRange() : null;
        if (
          !columnsChanged &&
          (!range ||
            (range.start >= this.virtualRange.start &&
              range.end <= this.virtualRange.end &&
              range.top === this.virtualRange.top))
        )
          return;
        if (this.drag?.active) this.pendingSync = true;
        else this.syncQueue();
      });
      this.queueResizeObserver.observe(this.queueEl);
      this.queueResizeObserver.observe(this);
    }
    this.syncQueue();
  }

  disconnectedCallback(): void {
    if (this.drag?.expanded)
      this.onPointerEnd({ pointerId: this.drag.pointerId } as PointerEvent, true);
    window.removeEventListener("keydown", this.onQueueKeyDown);
    document.removeEventListener("pointerdown", this.onOutsidePointerDown);
    this.clearConfirmReset?.();
    if (this.queueNotificationTimer !== null) window.clearTimeout(this.queueNotificationTimer);
    this.queueNotificationTimer = null;
    if (this.queueNotificationSwapTimer !== null)
      window.clearTimeout(this.queueNotificationSwapTimer);
    this.queueNotificationSwapTimer = null;
    this.pendingQueueNotification = null;
    this.queueNotificationTotal = null;
    this.layoutAnimations.forEach((animation) => animation.cancel());
    this.layoutAnimations = [];
    this.queueHeader
      ?.querySelector(".dive__queue-summary")
      ?.classList.remove("dive__queue-summary--notifying", "dive__queue-summary--switching");
    const notification = this.queueHeader?.querySelector(".dive__queue-notification");
    if (notification) notification.textContent = "";
    this.queueHeader
      ?.querySelector(".dive__queue-clear")
      ?.classList.remove("dive__queue-clear--confirming");
    this.queueHeader
      ?.querySelector(".dive__queue-clear")
      ?.setAttribute("aria-label", t("clearQueue"));
    this.queueResizeObserver?.disconnect();
    this.queueResizeObserver = null;
    if (this.virtualFrame !== null) cancelAnimationFrame(this.virtualFrame);
    this.virtualFrame = null;
    if (this.scrollIdleTimer !== null) window.clearTimeout(this.scrollIdleTimer);
    this.scrollIdleTimer = null;
    this.queueEl?.classList.remove("dive__queue--scrolling");
    if (this.expandedBatchFrame !== null) cancelAnimationFrame(this.expandedBatchFrame);
    this.expandedBatchFrame = null;
    this.expandedBatchGen += 1;
  }

  setQueue(
    tracks: Track[],
    activeIndex: number,
    previousIndex = -1,
    diveEntryIds: Array<string | null> = [],
  ): void {
    if (this.drag?.expanded && this.drag.active)
      this.onPointerEnd({ pointerId: this.drag.pointerId } as PointerEvent, true);
    if (
      activeIndex !== this.activeIndex ||
      tracks[activeIndex]?.id !== this.tracks[this.activeIndex]?.id
    )
      this.queuePositionMs = 0;
    this.tracks = tracks;
    this.diveEntryIds = diveEntryIds;
    this.syncQueueEntries();
    this.activeIndex = activeIndex;
    this.previousIndex = previousIndex;
    const start = activeIndex >= 0 && activeIndex < tracks.length ? activeIndex : 0;
    this.remainingDurationMs = tracks
      .slice(start)
      .reduce(
        (sum, track) =>
          sum + Math.max(0, Number.isFinite(track.duration_ms) ? track.duration_ms : 0),
        0,
      );
    this.syncQueueSummary();
    if (this.drag?.active) {
      this.pendingSync = true;
      return;
    }
    this.syncQueue();
  }

  markDiveTrack(track: Track, entryId = track.dive_entry_id): void {
    if (entryId) {
      this.diveGlintEntryIds.add(entryId);
    }
  }

  private scheduleDiveGlint(card: MusicCard, entryId: string): void {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        const skeletonVisible = Boolean(
          this.queueEl?.querySelector(":scope > .dive__dive-loading"),
        );
        if (skeletonVisible) {
          this.diveGlintEntryIds.add(entryId);
          return;
        }
        if (!card.isConnected) {
          if (this.diveEntryIds.includes(entryId)) {
            this.diveGlintEntryIds.add(entryId);
          }
          return;
        }
        const track = card.track;
        const queueIndex = Number(card.dataset.queueIndex);
        const cardEntryId = Number.isInteger(queueIndex) ? this.diveEntryIds[queueIndex] : null;
        if (!track || cardEntryId !== entryId) {
          return;
        }
        const onTextGlintStart = (event: AnimationEvent): void => {
          if (event.animationName !== "dive-text-glint") return;
        };
        card.addEventListener("animationstart", onTextGlintStart);
        card.classList.add("music-card--dive-glint");
        const onGlintEnd = (event: AnimationEvent): void => {
          if (event.animationName !== "dive-card-glint") return;
          card.classList.remove("music-card--dive-glint");
          card.removeEventListener("animationend", onGlintEnd);
          card.removeEventListener("animationstart", onTextGlintStart);
        };
        card.addEventListener("animationend", onGlintEnd);
      });
    });
  }

  setDiveLoading(loading: boolean, sync = true): void {
    if (this.diveLoading === loading) return;
    this.diveLoading = loading;
    if (!sync) return;
    if (this.drag?.active) {
      this.pendingSync = true;
      return;
    }
    this.syncQueue();
  }

  private syncDiveLoading(): void {
    const queue = this.queueEl;
    if (!queue) return;
    queue.setAttribute("aria-busy", String(this.diveLoading));
    const visible = this.isDiveSkeletonVisible();
    const existing = queue.querySelector<HTMLElement>(":scope > .dive__dive-loading");
    if (!visible) {
      existing?.remove();
      return;
    }
    if (existing) return;
    const row = document.createElement("div");
    row.className = "dive__dive-loading";
    row.setAttribute("aria-hidden", "true");
    row.innerHTML =
      '<div class="music-card dive__dive-loading-card"><span class="music-card__bg cover-loading"></span><span class="music-card__title"></span><span class="music-card__author-row"><span class="music-card__author"></span></span></div>';
    const title = row.querySelector<HTMLElement>(".music-card__title");
    const author = row.querySelector<HTMLElement>(".music-card__author");
    if (title) title.textContent = "\u00a0";
    if (author) author.textContent = "\u00a0";
    queue.appendChild(row);
  }

  setPosition(positionMs: number): void {
    this.queuePositionMs = Number.isFinite(positionMs) ? Math.max(0, positionMs) : 0;
    this.syncQueueSummary();
  }

  showQueueNotification(message: string, icon: QueueNotificationIcon): void {
    if (!this.queueHeader) return;
    this.queueNotificationTotal = null;
    const summary = this.queueHeader.querySelector<HTMLElement>(".dive__queue-summary");
    const notification = this.queueHeader.querySelector<HTMLElement>(".dive__queue-notification");
    if (!summary || !notification) return;
    if (this.queueNotificationTimer !== null) window.clearTimeout(this.queueNotificationTimer);
    const changed =
      notification.textContent !== message || summary.dataset.notificationIcon !== icon;
    const updatingVolume = icon === "volume" && summary.dataset.notificationIcon === icon;
    if (this.queueNotificationSwapTimer !== null) {
      this.pendingQueueNotification = { message, icon };
    } else if (
      changed &&
      summary.classList.contains("dive__queue-summary--notifying") &&
      !updatingVolume
    ) {
      this.pendingQueueNotification = { message, icon };
      summary.classList.add("dive__queue-summary--switching");
      this.queueNotificationSwapTimer = window.setTimeout(
        () => {
          const pending = this.pendingQueueNotification;
          this.pendingQueueNotification = null;
          this.queueNotificationSwapTimer = null;
          if (pending) {
            notification.textContent = pending.message;
            summary.dataset.notificationIcon = pending.icon;
          }
          summary.classList.remove("dive__queue-summary--switching");
        },
        this.prefersReducedMotion() ? 0 : 200,
      );
    } else {
      if (notification.textContent !== message) notification.textContent = message;
      summary.dataset.notificationIcon = icon;
    }
    const wasHidden = this.queueEl?.hidden;
    this.queueNotificationTimer = window.setTimeout(() => {
      summary.classList.remove("dive__queue-summary--notifying");
      this.queueNotificationTimer = window.setTimeout(() => {
        this.queueNotificationTimer = null;
        this.queueNotificationTotal = null;
        notification.textContent = "";
        if (this.tracks.length === 0) this.syncQueue();
      }, 200);
    }, 3000);
    if (this.tracks.length === 0) this.syncQueue();
    if (wasHidden) {
      void summary.offsetWidth;
      requestAnimationFrame(() => {
        if (this.queueNotificationTimer !== null)
          summary.classList.add("dive__queue-summary--notifying");
      });
    } else {
      summary.classList.add("dive__queue-summary--notifying");
    }
  }

  notifyTracksAdded(count: number): void {
    this.accumulateQueueNotification("added", count);
  }

  notifyTracksRemoved(count = 1): void {
    this.accumulateQueueNotification("removed", count);
  }

  notifySeek(deltaMs: number, positionMs: number): void {
    if (Math.abs(deltaMs) < 500) return;
    this.accumulateQueueNotification("seek", deltaMs, positionMs);
  }

  private accumulateQueueNotification(
    kind: "added" | "removed" | "seek",
    value: number,
    positionMs = 0,
  ): void {
    const total =
      (this.queueNotificationTotal?.kind === kind ? this.queueNotificationTotal.value : 0) + value;
    if (kind === "added") {
      this.showQueueNotification(`+${trackCount(total)}`, "send");
    } else if (kind === "removed") {
      this.showQueueNotification(`-${trackCount(total)}`, "trash");
    } else {
      const seconds = Math.round(Math.abs(total) / 1000);
      const position = Math.floor(Math.max(0, positionMs) / 1000);
      const time = `${Math.floor(position / 60)}:${String(position % 60).padStart(2, "0")}`;
      this.showQueueNotification(
        `${t("seekOffset", { value: `${total < 0 ? "-" : "+"}${seconds}` })} • ${time}`,
        total < 0 ? "skip_previous" : "skip_next",
      );
    }
    this.queueNotificationTotal = { kind, value: total };
  }

  private syncQueueSummary(): void {
    const summary = this.queueHeader?.querySelector<HTMLElement>(".dive__queue-summary-text");
    if (summary) {
      const count = this.tracks.length;
      const currentDuration = Math.max(0, this.tracks[this.activeIndex]?.duration_ms || 0);
      const remainingMinutes = Math.ceil(
        Math.max(0, this.remainingDurationMs - Math.min(this.queuePositionMs, currentDuration)) /
          60000,
      );
      const hours = Math.floor(remainingMinutes / 60);
      const minutes = remainingMinutes % 60;
      const duration =
        hours > 0 ? t("durationHours", { hours, minutes }) : t("durationMinutes", { minutes });
      const text = `${trackCount(count)} \u2022 ${duration}`;
      if (summary.textContent !== text) summary.textContent = text;
    }
  }

  private onQueueKeyDown = (event: KeyboardEvent): void => {
    if (event.key !== "Escape" || !this.expanded) return;
    event.preventDefault();
    event.stopPropagation();
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    this.setExpanded(false);
  };

  private onOutsidePointerDown = (event: PointerEvent): void => {
    if (
      !this.expanded ||
      !(event.target instanceof Element) ||
      this.queueEl?.contains(event.target)
    )
      return;
    if (event.target.closest("search-view")) {
      this.setExpanded(false);
      return;
    }
    if (event.target.closest("button, a, input, select, textarea, [contenteditable='true']"))
      return;
    this.setExpanded(false);
  };

  setQueueOnly(queueOnly: boolean): void {
    if (this.queueOnly === queueOnly) return;
    this.queueOnly = queueOnly;
    this.toggleAttribute("data-queue-only", queueOnly);
    this.tempQueueHidden = queueOnly ? true : null;
    if (this.expanded) {
      this.setExpanded(false);
    } else {
      this.syncQueue();
    }
  }

  private isQueueBodyHidden(): boolean {
    if (this.tempQueueHidden !== null) return this.tempQueueHidden;
    return this.userQueueHidden;
  }

  private syncBackdropHeight(height?: number): void {
    if (!this.queueEl) return;
    const h = height ?? this.queueEl.getBoundingClientRect().height;
    this.style.setProperty("--queue-backdrop-height", `${Math.ceil(h)}px`);
  }

  private setQueueBodyHidden(nextHidden: boolean): void {
    if (this.queueOnly) {
      this.tempQueueHidden = nextHidden;
    } else {
      this.userQueueHidden = nextHidden;
      this.saveQueueHidden();
    }
  }

  toggleQueueHidden(): boolean {
    if (this.tracks.length === 0) return false;
    const nextHidden = !this.isQueueBodyHidden();
    this.setQueueBodyHidden(nextHidden);
    if (nextHidden && this.expanded) {
      this.setExpanded(false);
    } else {
      this.syncQueue();
    }
    return true;
  }

  toggleQueue(): boolean {
    if (this.tracks.length === 0) return false;
    if (this.isQueueBodyHidden()) {
      this.setQueueBodyHidden(false);
      this.syncQueue();
      return true;
    }
    if (!this.expanded && this.tracks.length + Number(this.diveLoading) <= this.visibleCardCount) {
      return this.toggleQueueHidden();
    }
    this.setExpanded(!this.expanded);
    return true;
  }

  get isQueueExpanded(): boolean {
    return this.expanded && !this.hidden;
  }

  scrollExpandedQueue(direction: -1 | 1): boolean {
    if (!this.expanded || !this.queueEl || this.hidden) return false;
    return stepScroll(this.queueEl, direction);
  }

  private setExpanded(expanded: boolean): void {
    if (expanded && this.tracks.length + Number(this.diveLoading) <= this.visibleCardCount) return;
    this.cancelActiveQueueAnimations();
    if (!expanded && this.drag?.expanded)
      this.onPointerEnd({ pointerId: this.drag.pointerId } as PointerEvent, true);
    let preGap = 0;
    let preRowHeight = 64;
    if (expanded && !this.expanded && this.queueEl) {
      const style = getComputedStyle(this.queueEl);
      const margin = parseFloat(style.marginTop) || 0;
      preGap = parseFloat(style.rowGap) || 0;
      preRowHeight = parseFloat(style.getPropertyValue("--queue-expanded-card-height")) || 64;
      this.style.setProperty(
        "--queue-collapsed-height",
        `${this.queueEl.getBoundingClientRect().height + margin}px`,
      );
    }
    this.expanded = expanded && this.tracks.length > 0;
    this.queueEl?.classList.toggle("dive__queue--expanded", this.expanded);
    const summary = this.queueHeader?.querySelector<HTMLButtonElement>(".dive__queue-summary");
    if (summary) {
      summary.setAttribute("aria-expanded", String(this.expanded));
      const label = t(this.expanded ? "collapseQueue" : "showQueue");
      summary.setAttribute("aria-label", label);
      summary.dataset.tooltip = label;
      summary.dataset.shortcut = "Q";
    }
    if (this.expanded && this.activeIndex >= 0 && this.queueEl) {
      const viewport = Math.min(window.innerHeight / 2, 336);
      this.virtualScrollTarget = Math.max(
        0,
        Math.floor(this.activeIndex / this.visibleCardCount) * (preRowHeight + preGap) -
          viewport / 2,
      );
    } else {
      this.virtualScrollTarget = null;
    }
    this.syncQueue();
  }

  setPlaying(playing: boolean): void {
    this.playing = playing;
    for (const card of this.mountedCards.values()) {
      card.setPlaying(playing && card.hasAttribute("active"));
    }
  }

  setPeaks(peaks: AudioPeaks): void {
    if (!this.lastActiveKey) return;
    this.mountedCards.get(this.lastActiveKey)?.setPeaks(peaks);
  }

  private bindQueueEvents(queueEl: HTMLDivElement): void {
    queueEl.addEventListener(
      "click",
      (event) => {
        if (this.suppressClick) {
          this.suppressClick = false;
          event.preventDefault();
          event.stopPropagation();
        }
      },
      true,
    );

    queueEl.addEventListener("card-select", (event) => {
      if (this.suppressClick) {
        event.stopPropagation();
        return;
      }
      const card = (event.target as HTMLElement).closest<MusicCard>("music-card");
      if (!card) return;
      const index = Number(card.dataset.queueIndex);
      const track = this.tracks[index];
      if (!Number.isInteger(index) || !track) return;
      this.dispatchEvent(
        new CustomEvent("queue-select", {
          detail: { index, track },
          bubbles: true,
          composed: true,
        }),
      );
    });

    queueEl.addEventListener("pointerdown", (event) => this.onPointerDown(event));
    queueEl.addEventListener("pointermove", (event) => this.onPointerMove(event));
    queueEl.addEventListener("pointerup", (event) => this.onPointerEnd(event, false));
    queueEl.addEventListener("pointercancel", (event) => this.onPointerEnd(event, true));
  }

  private onPointerDown(event: PointerEvent): void {
    if (event.button !== 0 || !this.queueEl || this.drag) return;
    if ((event.target as Element).closest(".dive__card-remove")) return;
    if (this.expanded && event.pointerType === "touch") return;
    const card = (event.target as HTMLElement).closest<MusicCard>("music-card");
    if (!card || !this.queueEl.contains(card)) return;
    const cards = Array.from(this.queueEl.querySelectorAll<MusicCard>(":scope > music-card"));
    if (cards.length === 0) return;
    const fromSlot = cards.indexOf(card);
    if (fromSlot < 0) return;
    const index = Number(card.dataset.queueIndex);
    if (!Number.isInteger(index)) return;

    this.drag = {
      pointerId: event.pointerId,
      card,
      fromSlot,
      targetSlot: fromSlot,
      removing: false,
      startX: event.clientX,
      startY: event.clientY,
      active: false,
      cards,
      rects: [],
      slotPitch: 0,
      expanded: this.expanded,
      sourceIndex: index,
      targetIndex: index,
      pointerX: event.clientX,
      pointerY: event.clientY,
      ghost: null,
      scrollFrame: null,
    };
  }

  private onPointerMove(event: PointerEvent): void {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.pointerId || !this.queueEl) return;

    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (drag.expanded) {
      drag.pointerX = event.clientX;
      drag.pointerY = event.clientY;
      if (!drag.active) {
        if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
        drag.active = true;
        const rect = drag.card.getBoundingClientRect();
        drag.ghost = this.createGhost(drag.card, rect);
        drag.ghost.classList.add("dive__queue-drag-preview");
        drag.ghost.style.left = `${rect.left}px`;
        drag.ghost.style.top = `${rect.top}px`;
        document.body.append(drag.ghost);
        this.queueEl.classList.add("dive__queue--dragging");
        this.queueEl.setPointerCapture(event.pointerId);
      }
      this.updateExpandedDrag();
      return;
    }
    if (!drag.active) {
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
      drag.active = true;
      drag.rects = drag.cards.map((c) => c.getBoundingClientRect());
      drag.slotPitch =
        drag.rects.length >= 2
          ? drag.rects[1]!.left - drag.rects[0]!.left
          : (drag.rects[0]?.width ?? 0);
      this.queueEl.classList.add("dive__queue--dragging");
      drag.card.classList.add("music-card--dragging");
      for (const anim of drag.card.getAnimations()) {
        anim.cancel();
      }
      this.queueEl.setPointerCapture(event.pointerId);
    }

    const liftY = dy < 0 ? Math.max(-72, dy * 0.7) : Math.min(14, dy * 0.25);
    const nextRemoving = dy <= -REMOVE_THRESHOLD_PX;
    const scale = nextRemoving ? 0.96 : 1.03;
    drag.card.style.transform = `translate3d(${dx}px, ${liftY}px, 0) scale(${scale})`;
    drag.card.style.opacity = nextRemoving ? "0.68" : "";
    drag.card.classList.toggle("music-card--removing", nextRemoving);
    this.queueEl.classList.toggle("dive__queue--removing", nextRemoving);

    const originRect = drag.rects[drag.fromSlot];
    if (!originRect) return;
    const dragCenter = originRect.left + originRect.width * 0.5 + dx;

    let nextTarget = drag.fromSlot;
    if (!nextRemoving) {
      let bestDist = Infinity;
      for (let i = 0; i < drag.rects.length; i += 1) {
        const r = drag.rects[i]!;
        const center = r.left + r.width * 0.5;
        const dist = Math.abs(dragCenter - center);
        if (dist < bestDist) {
          bestDist = dist;
          nextTarget = i;
        }
      }
    }

    if (nextTarget !== drag.targetSlot || nextRemoving !== drag.removing) {
      drag.targetSlot = nextTarget;
      drag.removing = nextRemoving;
      for (let i = 0; i < drag.cards.length; i += 1) {
        const sibling = drag.cards[i]!;
        if (sibling === drag.card) continue;
        let shift = 0;
        if (drag.removing) {
          if (i > drag.fromSlot) {
            shift = -drag.slotPitch;
          }
        } else if (drag.targetSlot > drag.fromSlot && i > drag.fromSlot && i <= drag.targetSlot) {
          shift = -drag.slotPitch;
        } else if (drag.targetSlot < drag.fromSlot && i >= drag.targetSlot && i < drag.fromSlot) {
          shift = drag.slotPitch;
        }
        sibling.style.transform = shift !== 0 ? `translate3d(${shift}px, 0, 0)` : "";
      }
    }
  }

  private onPointerEnd(event: PointerEvent, cancelled: boolean): void {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.pointerId) return;
    this.drag = null;
    if (drag.scrollFrame !== null) cancelAnimationFrame(drag.scrollFrame);

    if (this.queueEl?.hasPointerCapture(event.pointerId)) {
      this.queueEl.releasePointerCapture(event.pointerId);
    }

    if (!drag.active) {
      if (this.pendingSync) {
        this.pendingSync = false;
        this.syncQueue();
      }
      return;
    }

    if (drag.expanded) {
      drag.ghost?.remove();
      this.queueEl?.classList.remove("dive__queue--dragging", "dive__queue--removing");
      this.queueEl
        ?.querySelectorAll(".dive__drag-source, .dive__drag-target")
        .forEach((card) => card.classList.remove("dive__drag-source", "dive__drag-target"));
      this.queueEl?.querySelectorAll<HTMLElement>(":scope > music-card").forEach((card) => {
        card.style.transform = "";
      });
      this.suppressClick = true;
      window.setTimeout(() => {
        this.suppressClick = false;
      }, 0);
      this.pendingSync = false;
      if (!cancelled && drag.removing) {
        this.queueEntries.splice(drag.sourceIndex, 1);
        this.dispatchEvent(
          new CustomEvent("queue-remove", {
            detail: { index: drag.sourceIndex, track: this.tracks[drag.sourceIndex] },
            bubbles: true,
            composed: true,
          }),
        );
      } else if (!cancelled && drag.targetIndex !== drag.sourceIndex) {
        this.moveQueueEntry(drag.sourceIndex, drag.targetIndex);
        this.dispatchEvent(
          new CustomEvent("queue-reorder", {
            detail: {
              fromIndex: drag.sourceIndex,
              toIndex: drag.targetIndex,
              fromSlot: drag.fromSlot,
              toSlot: drag.targetSlot,
            },
            bubbles: true,
            composed: true,
          }),
        );
      }
      this.syncQueue();
      return;
    }

    this.suppressClick = true;
    window.setTimeout(() => {
      this.suppressClick = false;
    }, 0);

    const visualRects = new Map<string, DOMRect>();
    for (const card of drag.cards) {
      const key = card.dataset.cardKey;
      if (key) {
        visualRects.set(key, card.getBoundingClientRect());
      }
    }

    const fromIndex = Number(drag.card.dataset.queueIndex);
    const targetCard = drag.cards[drag.targetSlot];
    const toIndex = targetCard ? Number(targetCard.dataset.queueIndex) : fromIndex;
    const didRemove = !cancelled && drag.removing && Number.isInteger(fromIndex);
    const didReorder =
      !cancelled &&
      !didRemove &&
      drag.targetSlot !== drag.fromSlot &&
      Number.isInteger(fromIndex) &&
      Number.isInteger(toIndex);

    this.queueEl?.classList.remove("dive__queue--dragging", "dive__queue--removing");
    drag.card.classList.remove("music-card--dragging", "music-card--removing");
    drag.card.style.opacity = "";
    for (const card of drag.cards) {
      card.style.transform = "";
    }

    if (didRemove) {
      const key = drag.card.dataset.cardKey;
      const cardRect = key ? visualRects.get(key) : undefined;
      if (key) {
        visualRects.delete(key);
      }

      const ghost =
        cardRect && !this.prefersReducedMotion() ? this.createGhost(drag.card, cardRect) : null;
      if (ghost) {
        ghost.classList.add("music-card--removing");
      }

      const removedTrack = this.tracks[fromIndex];
      this.queueEntries.splice(fromIndex, 1);
      this.tracks = this.tracks.slice();
      this.tracks.splice(fromIndex, 1);
      if (this.tracks.length === 0) {
        this.activeIndex = -1;
        this.previousIndex = -1;
      } else if (fromIndex < this.activeIndex) {
        this.activeIndex -= 1;
      } else if (fromIndex === this.activeIndex) {
        this.activeIndex = Math.min(fromIndex, this.tracks.length - 1);
      }
      this.pendingVisualRects = visualRects;
      this.pendingFromDrag = true;
      this.pendingSync = false;
      this.dispatchEvent(
        new CustomEvent("queue-remove", {
          detail: { index: fromIndex, track: removedTrack },
          bubbles: true,
          composed: true,
        }),
      );
      if (this.pendingVisualRects) {
        this.syncQueue();
      }

      if (ghost && cardRect) {
        const host = !this.queueEl || this.queueEl.hidden ? this : this.queueEl;
        const hostRect = host.getBoundingClientRect();
        ghost.style.left = `${cardRect.left - hostRect.left}px`;
        ghost.style.top = `${cardRect.top - hostRect.top}px`;
        host.appendChild(ghost);
        const anim = ghost.animate(
          [
            { transform: "translate3d(0, 0, 0) scale(0.96)", opacity: 0.68 },
            { transform: "translate3d(0, -40px, 0) scale(0.84)", opacity: 0 },
          ],
          { duration: EXIT_DURATION_MS, easing: SLIDE_EASING, fill: "forwards" },
        );
        anim.onfinish = () => ghost.remove();
        anim.oncancel = () => ghost.remove();
      }
      return;
    }

    if (didReorder) {
      this.moveQueueEntry(fromIndex, toIndex);
      this.tracks = this.tracks.slice();
      const [movedTrack] = this.tracks.splice(fromIndex, 1);
      if (movedTrack) this.tracks.splice(toIndex, 0, movedTrack);
      if (this.activeIndex === fromIndex) this.activeIndex = toIndex;
      else if (fromIndex < toIndex && this.activeIndex > fromIndex && this.activeIndex <= toIndex) {
        this.activeIndex -= 1;
      } else if (
        toIndex < fromIndex &&
        this.activeIndex >= toIndex &&
        this.activeIndex < fromIndex
      ) {
        this.activeIndex += 1;
      }
      this.pendingVisualRects = visualRects;
      this.pendingFromDrag = true;
      this.pendingSync = false;
      this.dispatchEvent(
        new CustomEvent("queue-reorder", {
          detail: { fromIndex, toIndex, fromSlot: drag.fromSlot, toSlot: drag.targetSlot },
          bubbles: true,
          composed: true,
        }),
      );
      if (this.pendingVisualRects) {
        this.syncQueue();
      }
      return;
    }

    this.animateFromVisualRects(drag.cards, visualRects);
    if (this.pendingSync) {
      this.pendingSync = false;
      this.syncQueue();
    }
  }

  private animateFromVisualRects(cards: MusicCard[], visualRects: Map<string, DOMRect>): void {
    if (this.prefersReducedMotion()) return;
    for (const card of cards) {
      const key = card.dataset.cardKey;
      const oldRect = key ? visualRects.get(key) : undefined;
      if (!oldRect) continue;
      const newRect = card.getBoundingClientRect();
      const dx = oldRect.left - newRect.left;
      const dy = oldRect.top - newRect.top;
      if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
        card.animate(
          [
            { transform: `translate3d(${dx}px, ${dy}px, 0)` },
            { transform: "translate3d(0, 0, 0)" },
          ],
          { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
        );
      }
    }
  }

  private createGhost(card: MusicCard, rect: DOMRect, parentRect?: DOMRect): HTMLDivElement {
    const ghost = document.createElement("div");
    ghost.className = "dive__queue-ghost";
    ghost.setAttribute("aria-hidden", "true");
    const accent = card.style.getPropertyValue("--card-accent");
    if (accent) {
      ghost.style.setProperty("--card-accent", accent);
    }
    if (parentRect) {
      ghost.style.left = `${rect.left - parentRect.left}px`;
      ghost.style.top = `${rect.top - parentRect.top}px`;
    }
    ghost.style.width = `${rect.width}px`;
    ghost.style.height = `${rect.height}px`;
    const btn = card.querySelector(".music-card");
    if (btn) {
      const clonedBtn = btn.cloneNode(true) as HTMLElement;
      clonedBtn.style.setProperty("--reveal-opacity", "0");
      ghost.appendChild(clonedBtn);
    }
    return ghost;
  }

  private prefersReducedMotion(): boolean {
    return (
      typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  private getVirtualRange() {
    const style = this.queueEl ? getComputedStyle(this.queueEl) : null;
    const rowHeight =
      parseFloat(style?.getPropertyValue("--queue-expanded-card-height") ?? "") || 64;
    const gap = parseFloat(style?.rowGap ?? "") || 0;
    const padY =
      (parseFloat(style?.paddingTop ?? "") || 0) + (parseFloat(style?.paddingBottom ?? "") || 0);
    const maxViewport = Math.max(
      0,
      (typeof window === "undefined" ? 336 : Math.min(window.innerHeight / 2, 336)) - padY,
    );
    const rawClient = this.queueEl?.clientHeight
      ? Math.max(0, this.queueEl.clientHeight - padY)
      : 0;
    const viewport = Math.max(rawClient, maxViewport);
    const scrollTop = this.virtualScrollTarget ?? this.queueEl?.scrollTop ?? 0;
    return virtualQueueRange(
      this.tracks.length,
      this.visibleCardCount,
      Math.max(0, scrollTop),
      viewport,
      rowHeight,
      gap,
    );
  }

  setFlashEnabled(enabled: boolean): void {
    this.flashEnabled = enabled;
    for (const card of this.mountedCards.values()) card.setFlashEnabled(enabled);
  }

  private updateExpandedDrag(): void {
    const drag = this.drag;
    const queue = this.queueEl;
    if (!drag?.expanded || !drag.active || !queue) return;
    const bounds = queue.getBoundingClientRect();
    const wasRemoving = drag.removing;
    drag.removing = drag.pointerY < bounds.top - 24;
    queue.classList.toggle("dive__queue--removing", drag.removing);
    drag.ghost?.classList.toggle("music-card--removing", drag.removing);
    if (drag.ghost) {
      drag.ghost.style.transform = `translate3d(${drag.pointerX - drag.startX}px, ${drag.pointerY - drag.startY}px, 0)`;
      drag.ghost.style.opacity = drag.removing ? "0.68" : "1";
    }

    if (drag.removing) {
      if (drag.scrollFrame !== null) cancelAnimationFrame(drag.scrollFrame);
      drag.scrollFrame = null;
      if (!wasRemoving) {
        queue.querySelectorAll<HTMLElement>(":scope > music-card").forEach((card) => {
          card.style.transform = "";
        });
      }
      return;
    }

    let closest: MusicCard | null = null;
    let distance = Infinity;
    for (const card of queue.querySelectorAll<MusicCard>(":scope > music-card")) {
      const left = bounds.left + card.offsetLeft;
      const top = bounds.top + card.offsetTop - queue.scrollTop;
      const index = Number(card.dataset.queueIndex);
      card.classList.toggle("dive__drag-source", index === drag.sourceIndex);
      card.classList.remove("dive__drag-target");
      if (top + card.offsetHeight <= bounds.top || top >= bounds.bottom) continue;
      const dx = drag.pointerX - (left + card.offsetWidth / 2);
      const dy = drag.pointerY - (top + card.offsetHeight / 2);
      const nextDistance = dx * dx + dy * dy;
      if (nextDistance < distance) {
        distance = nextDistance;
        closest = card;
      }
    }
    if (closest && !drag.removing) {
      drag.targetIndex = Number(closest.dataset.queueIndex);
      drag.targetSlot = Array.from(queue.querySelectorAll(":scope > music-card")).indexOf(closest);
    }

    const cards = Array.from(queue.querySelectorAll<MusicCard>(":scope > music-card"));
    const positions = new Map(
      cards.map((card) => [
        Number(card.dataset.queueIndex),
        { left: card.offsetLeft, top: card.offsetTop },
      ]),
    );
    for (const card of cards) {
      const index = Number(card.dataset.queueIndex);
      let destination = index;
      if (
        drag.targetIndex > drag.sourceIndex &&
        index > drag.sourceIndex &&
        index <= drag.targetIndex
      )
        destination = index - 1;
      else if (
        drag.targetIndex < drag.sourceIndex &&
        index >= drag.targetIndex &&
        index < drag.sourceIndex
      )
        destination = index + 1;
      const from = positions.get(index);
      const to = positions.get(destination);
      card.style.transform =
        from && to && destination !== index
          ? `translate3d(${to.left - from.left}px, ${to.top - from.top}px, 0)`
          : "";
    }

    const edge = 36;
    const scrollDirection =
      !drag.removing && drag.pointerY < bounds.top + edge
        ? -1
        : !drag.removing && drag.pointerY > bounds.bottom - edge
          ? 1
          : 0;
    if (scrollDirection && drag.scrollFrame === null) {
      drag.scrollFrame = requestAnimationFrame(() => {
        drag.scrollFrame = null;
        const before = queue.scrollTop;
        queue.scrollTop += scrollDirection * 12;
        if (queue.scrollTop !== before) this.updateExpandedDrag();
      });
    } else if (!scrollDirection && drag.scrollFrame !== null) {
      cancelAnimationFrame(drag.scrollFrame);
      drag.scrollFrame = null;
    }
  }

  private hasOverflowWithoutLoading(): boolean {
    if (this.visibleCardCount < 2 || this.tracks.length <= this.visibleCardCount) return false;
    if (this.activeIndex < 0 || this.activeIndex >= this.tracks.length) return true;
    return this.tracks.length - this.activeIndex - 1 > this.visibleCardCount - 2;
  }

  private isDiveSkeletonVisible(): boolean {
    return (
      this.diveLoading &&
      (this.tracks.length === 0 ||
        (!this.isQueueBodyHidden() && (this.expanded || !this.hasOverflowWithoutLoading())))
    );
  }

  private hasOverflowCard(): boolean {
    if (this.hasOverflowWithoutLoading()) return true;
    const available = Math.max(0, this.visibleCardCount - Number(this.isDiveSkeletonVisible()));
    if (available < 2 || this.tracks.length <= available) return false;
    if (this.activeIndex < 0 || this.activeIndex >= this.tracks.length) return true;
    return this.tracks.length - this.activeIndex - 1 > available - 2;
  }

  private syncQueueEntries(): void {
    if (
      this.queueEntries.length === this.tracks.length &&
      this.queueEntries.every((entry, index) => entry.track === this.tracks[index])
    )
      return;
    const byTrack = new Map<Track, Array<{ track: Track; key: string }>>();
    const byId = new Map<string, Array<{ track: Track; key: string }>>();
    for (const entry of this.queueEntries) {
      const tracks = byTrack.get(entry.track) ?? [];
      tracks.push(entry);
      byTrack.set(entry.track, tracks);
      const ids = byId.get(entry.track.id) ?? [];
      ids.push(entry);
      byId.set(entry.track.id, ids);
    }
    const used = new Set<string>();
    const take = (entries: Array<{ track: Track; key: string }> | undefined) => {
      // oxlint-disable-next-line eslint/no-unmodified-loop-condition -- entries.shift() mutates entries.length
      while (entries?.length) {
        const entry = entries.shift()!;
        if (!used.has(entry.key)) return entry;
      }
      return undefined;
    };
    const matches = this.tracks.map((track) => {
      const entry = take(byTrack.get(track));
      if (entry) used.add(entry.key);
      return entry;
    });
    this.queueEntries = this.tracks.map((track, index) => {
      const entry = matches[index] ?? take(byId.get(track.id));
      const key = entry?.key ?? `queue:${this.nextQueueKey++}`;
      used.add(key);
      return { track, key };
    });
  }

  private moveQueueEntry(from: number, to: number): void {
    const [entry] = this.queueEntries.splice(from, 1);
    if (entry) this.queueEntries.splice(to, 0, entry);
  }

  private computeVisibleSlots(): Array<{ index: number; key: string }> {
    this.syncQueueEntries();
    if (this.expanded) {
      this.virtualRange = this.getVirtualRange();
      const { start, end } = this.virtualRange;
      return this.queueEntries
        .slice(start, end)
        .map((entry, offset) => ({ index: start + offset, key: `expanded:${entry.key}` }));
    }
    const showLoading = !this.expanded && this.isDiveSkeletonVisible();
    const available = Math.max(0, this.visibleCardCount - Number(showLoading));
    const targetCount = this.hasOverflowCard()
      ? available - 1
      : Math.min(available, this.tracks.length);
    const indices: number[] = [];
    const seen = new Set<number>();
    const pushIfNew = (idx: number): void => {
      if (idx >= 0 && idx < this.tracks.length && !seen.has(idx) && indices.length < targetCount) {
        seen.add(idx);
        indices.push(idx);
      }
    };

    const hasValidActive = this.activeIndex >= 0 && this.activeIndex < this.tracks.length;
    const hasValidPrev =
      this.previousIndex >= 0 &&
      this.previousIndex < this.tracks.length &&
      this.previousIndex !== this.activeIndex;

    if (hasValidActive) {
      const futureCount = this.tracks.length - this.activeIndex - 1;
      const previousSlots = Math.max(0, targetCount - 1 - futureCount);
      const previousIndices: number[] = [];
      if (hasValidPrev) previousIndices.push(this.previousIndex);
      for (let i = this.activeIndex - 1; i >= 0 && previousIndices.length < previousSlots; i -= 1) {
        if (!previousIndices.includes(i)) previousIndices.push(i);
      }
      previousIndices.reverse().forEach(pushIfNew);
      pushIfNew(this.activeIndex);
      for (
        let i = this.activeIndex + 1;
        i < this.tracks.length && indices.length < targetCount;
        i += 1
      ) {
        pushIfNew(i);
      }
    } else {
      for (let i = 0; i < this.tracks.length && indices.length < targetCount; i += 1) {
        pushIfNew(i);
      }
    }

    return indices.map((index) => ({ index, key: this.queueEntries[index]!.key }));
  }

  private trackQueueAnimation(anim: Animation, onDone?: () => void): void {
    this.activeQueueAnimations.add(anim);
    const settle = (): void => {
      onDone?.();
      if (!this.activeQueueAnimations.delete(anim)) return;
      if (this.activeQueueAnimations.size === 0 && this.pendingTransitionSync) {
        this.pendingTransitionSync = false;
        this.syncQueue();
      }
    };
    anim.onfinish = settle;
    anim.oncancel = settle;
  }

  private cancelActiveQueueAnimations(): void {
    this.pendingTransitionSync = false;
    if (this.activeQueueAnimations.size === 0) return;
    for (const anim of Array.from(this.activeQueueAnimations)) {
      anim.cancel();
    }
    this.activeQueueAnimations.clear();
  }

  private syncQueue(): void {
    if (!this.queueEl) return;
    for (const anim of Array.from(this.activeQueueAnimations)) {
      if (anim.playState === "finished" || anim.playState === "idle") {
        this.activeQueueAnimations.delete(anim);
      }
    }
    if (this.tracks.length === 0 && !this.diveLoading) {
      this.cancelActiveQueueAnimations();
    } else if (this.activeQueueAnimations.size > 0 && !this.expanded) {
      this.pendingTransitionSync = true;
      return;
    }
    this.expandedBatchGen += 1;
    if (this.expandedBatchFrame !== null) {
      cancelAnimationFrame(this.expandedBatchFrame);
      this.expandedBatchFrame = null;
    }
    const canExpand = this.tracks.length + Number(this.diveLoading) > this.visibleCardCount;
    const showOverflow = !this.expanded && this.hasOverflowCard();
    const oldOverflow = this.queueEl.querySelector<HTMLElement>(":scope > .dive__queue-overflow");
    const oldOverflowCount = oldOverflow?.querySelector(
      ".dive__queue-overflow-button span",
    )?.textContent;
    if (oldOverflow && !showOverflow && !this.prefersReducedMotion()) {
      const rect = oldOverflow.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        oldOverflow.style.position = "fixed";
        oldOverflow.style.left = `${rect.left}px`;
        oldOverflow.style.top = `${rect.top}px`;
        oldOverflow.style.width = `${rect.width}px`;
        oldOverflow.style.height = `${rect.height}px`;
        oldOverflow.style.zIndex = "10";
        oldOverflow.style.pointerEvents = "none";
        oldOverflow.setAttribute("aria-hidden", "true");
        oldOverflow.setAttribute("inert", "");
        document.body.append(oldOverflow);
        const animation = oldOverflow.animate(
          [
            { opacity: 1, transform: "scale(1)" },
            { opacity: 0, transform: "scale(0.92)" },
          ],
          { duration: EXIT_DURATION_MS, easing: SLIDE_EASING, fill: "forwards" },
        );
        animation.onfinish = animation.oncancel = () => oldOverflow.remove();
      }
    }
    if (!canExpand && this.expanded) {
      this.expanded = false;
      this.virtualScrollTarget = null;
      this.queueEl.classList.remove("dive__queue--expanded");
    }
    const bodyHidden = this.isQueueBodyHidden();
    const summary = this.queueHeader?.querySelector<HTMLButtonElement>(".dive__queue-summary");
    if (summary) {
      summary.disabled = !bodyHidden && !canExpand;
      if (bodyHidden) {
        const label = t("revealQueue");
        summary.setAttribute("aria-expanded", "false");
        summary.setAttribute("aria-label", label);
        summary.dataset.tooltip = label;
        summary.dataset.shortcut = "Alt Q";
      } else if (canExpand) {
        const label = t(this.expanded ? "collapseQueue" : "showQueue");
        summary.setAttribute("aria-expanded", String(this.expanded));
        summary.setAttribute("aria-label", label);
        summary.dataset.tooltip = label;
        summary.dataset.shortcut = "Q";
      } else {
        summary.removeAttribute("aria-expanded");
        summary.removeAttribute("aria-label");
        delete summary.dataset.tooltip;
        delete summary.dataset.shortcut;
      }
    }
    const hideBtn = this.queueHeader?.querySelector<HTMLButtonElement>(".dive__queue-hide");
    if (hideBtn) {
      const label = t(bodyHidden ? "revealQueue" : "hideQueue");
      hideBtn.setAttribute("aria-pressed", String(bodyHidden));
      hideBtn.setAttribute("aria-label", label);
      hideBtn.dataset.tooltip = label;
    }
    const isSingle = this.tracks.length === 1;
    this.queueEl.toggleAttribute("data-single-track", isSingle);
    const clearBtn = this.queueHeader?.querySelector<HTMLButtonElement>(".dive__queue-clear");
    if (clearBtn) {
      if (isSingle) {
        clearBtn.dataset.tooltip = t(
          clearBtn.classList.contains("dive__queue-clear--confirming")
            ? "confirmClearQueue"
            : "clearQueue",
        );
      } else {
        delete clearBtn.dataset.tooltip;
      }
    }
    if ((this.tracks.length === 0 && !this.diveLoading) || (this.tracks.length > 0 && bodyHidden)) {
      this.queueEl.removeAttribute("data-dive-empty");
      this.queueEl.setAttribute("aria-busy", String(this.diveLoading));
      const layoutElements = Array.from(
        this.querySelectorAll<HTMLElement>(":scope > .dive__row, :scope > album-metadata"),
      );
      const oldPositions = layoutElements.map((element) => element.getBoundingClientRect().top);
      this.layoutAnimations.forEach((animation) => animation.cancel());
      this.layoutAnimations = [];
      syncScrollFade(this.queueEl, false);
      const isEmpty = this.tracks.length === 0;
      const notifying = isEmpty && this.queueNotificationTimer !== null;
      const showHeaderOnly = !isEmpty || notifying;
      if (!showHeaderOnly) this.queueHeader?.remove();
      this.queueHeader?.classList.remove("dive__queue-header--expanded");
      this.expanded = false;
      this.queueEl.classList.remove("dive__queue--expanded");
      this.queueEl.classList.toggle("dive__queue--fill", !isEmpty && !canExpand);
      if (!isEmpty && !canExpand) {
        this.queueEl.style.setProperty("--queue-fill-count", String(this.tracks.length));
      }
      this.pendingVisualRects = null;
      this.pendingFromDrag = false;
      this.queueEl.hidden = !showHeaderOnly;
      this.queueEl.toggleAttribute("data-notification-only", notifying);
      this.queueEl.toggleAttribute("data-queue-hidden", !isEmpty && bodyHidden);
      if (
        !showHeaderOnly ||
        this.queueHeader?.parentElement !== this.queueEl ||
        this.queueEl.children.length !== 1
      ) {
        this.queueEl.replaceChildren(
          ...(showHeaderOnly && this.queueHeader ? [this.queueHeader] : []),
        );
      }
      this.mountedCards.clear();
      this.lastSlots = [];
      this.lastActiveKey = null;
      if (!this.prefersReducedMotion()) {
        layoutElements.forEach((element, index) => {
          const offset = oldPositions[index]! - element.getBoundingClientRect().top;
          if (Math.abs(offset) > 0.5) {
            this.layoutAnimations.push(
              element.animate(
                [{ transform: `translateY(${offset}px)` }, { transform: "translateY(0)" }],
                { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
              ),
            );
          }
        });
      }
      return;
    }

    const wasLoading = Boolean(this.queueEl.querySelector(":scope > .dive__dive-loading"));
    const reducedMotion = this.prefersReducedMotion();
    const fromDrag = this.pendingFromDrag;
    const overrideRects = this.pendingVisualRects;
    this.pendingVisualRects = null;
    this.pendingFromDrag = false;

    const wasHidden = this.queueEl.hidden;
    const queueRect = !wasHidden ? this.queueEl.getBoundingClientRect() : null;
    const canMeasureOld = Boolean(
      !this.expanded && !reducedMotion && queueRect && queueRect.width > 0,
    );
    const oldRects = new Map<string, DOMRect>();
    if (canMeasureOld) {
      for (const [key, card] of this.mountedCards) {
        oldRects.set(key, overrideRects?.get(key) ?? card.getBoundingClientRect());
      }
    }

    const prevVirtualTop = this.virtualRange.top;
    const prevVirtualBottom = this.virtualRange.bottom;
    const nextSlots = this.computeVisibleSlots();
    const nextKeySet = new Set(nextSlots.map((s) => s.key));
    const diveGlintCards: Array<{ card: MusicCard; entryId: string }> = [];
    const nextActiveSlot = nextSlots.find((s) => s.index === this.activeIndex);
    const nextActiveKey = nextActiveSlot?.key ?? null;
    const prevActiveKey = this.lastActiveKey;

    let shiftDx = 0;
    const oldKeysOrder = this.lastSlots.map((s) => s.key);
    if (oldRects.size >= 2) {
      const sortedLefts = Array.from(oldRects.values())
        .map((r) => r.left)
        .sort((a, b) => a - b);
      const pitch = sortedLefts.length >= 2 ? sortedLefts[1]! - sortedLefts[0]! : 0;
      if (pitch > 0) {
        let deltaSlots = 0;
        for (let newSlot = 0; newSlot < nextSlots.length; newSlot += 1) {
          const oldSlot = oldKeysOrder.indexOf(nextSlots[newSlot]!.key);
          if (oldSlot >= 0 && oldSlot !== newSlot) {
            deltaSlots = newSlot - oldSlot;
            break;
          }
        }
        shiftDx = deltaSlots * pitch;
      }
    }

    const outgoingClones: Array<{ el: HTMLElement; rect: DOMRect }> = [];
    if (canMeasureOld && !fromDrag && queueRect && shiftDx !== 0) {
      for (const [key, oldCard] of this.mountedCards) {
        if (nextKeySet.has(key)) continue;
        const rect = oldRects.get(key);
        if (!rect || rect.width <= 0) continue;
        const ghost = this.createGhost(oldCard, rect, queueRect);
        outgoingClones.push({ el: ghost, rect });
      }
    }

    const nextMounted = new Map<string, MusicCard>();
    const nextCards = nextSlots.map(({ index, key }) => {
      const track = this.tracks[index]!;
      const card =
        this.mountedCards.get(key) ?? (document.createElement("music-card") as MusicCard);
      const isActive = index === this.activeIndex;
      card.setFlashEnabled(this.flashEnabled);
      card.dataset.cardKey = key;
      card.dataset.queueIndex = String(index);
      card.setTrack(track);
      const diveEntryId = this.diveEntryIds[index];
      if (diveEntryId && this.diveGlintEntryIds.has(diveEntryId)) {
        diveGlintCards.push({ card, entryId: diveEntryId });
      }
      card.toggleAttribute("active", isActive);
      card.toggleAttribute("data-queue-past", this.activeIndex >= 0 && index < this.activeIndex);
      card.setPlaying(this.playing && isActive);
      if (!card.querySelector(".dive__card-remove")) {
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "dive__card-remove";
        remove.innerHTML = closeIcon;
        remove.addEventListener("click", (event) => {
          event.stopPropagation();
          const currentIndex = Number(card.dataset.queueIndex);
          const currentTrack = this.tracks[currentIndex];
          if (currentTrack) {
            const restoreFocus = event.detail === 0 && document.activeElement === remove;
            this.queueEntries.splice(currentIndex, 1);
            this.dispatchEvent(
              new CustomEvent("queue-remove", {
                detail: { index: currentIndex, track: currentTrack },
                bubbles: true,
                composed: true,
              }),
            );
            if (restoreFocus && this.queueEl && !this.queueEl.hidden) {
              const cards = Array.from(
                this.queueEl.querySelectorAll<MusicCard>(":scope > music-card"),
              );
              const next =
                cards.find((item) => Number(item.dataset.queueIndex) >= currentIndex) ??
                cards.at(-1);
              next?.querySelector<HTMLButtonElement>(".dive__card-remove")?.focus();
            }
          }
        });
        card.append(remove);
      }
      const remove = card.querySelector<HTMLButtonElement>(".dive__card-remove");
      if (remove) {
        const label = t("removeFromQueue", { name: track.title });
        remove.setAttribute("aria-label", label);
        remove.dataset.tooltip = t("removeFromQueueTooltip");
      }
      nextMounted.set(key, card);
      return card;
    });

    let overflow: HTMLDivElement | null = null;
    if (showOverflow) {
      const shown = new Set(nextSlots.map((slot) => slot.index));
      const active =
        this.activeIndex >= 0 && this.activeIndex < this.tracks.length ? this.activeIndex : -1;
      const hiddenUpcoming = this.tracks.filter((_, index) => index > active && !shown.has(index));
      overflow = document.createElement("div");
      overflow.className = "dive__queue-overflow";
      const button = document.createElement("button");
      button.type = "button";
      button.className = "music-card reveal-outline dive__queue-overflow-button";
      const count = document.createElement("span");
      count.textContent = String(hiddenUpcoming.length);
      button.append(count);
      button.insertAdjacentHTML(
        "beforeend",
        '<svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M4 10L8 6L12 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>',
      );
      button.setAttribute("aria-label", t("hiddenTracks", { count: hiddenUpcoming.length }));
      button.dataset.tooltip = t("showQueue");
      button.addEventListener("click", () => this.setExpanded(true));
      overflow.append(button);
    }

    const sameSlots =
      nextSlots.length === this.lastSlots.length &&
      nextSlots.every((slot, index) => slot.key === this.lastSlots[index]?.key);
    const nextOverflowCount = overflow?.querySelector(
      ".dive__queue-overflow-button span",
    )?.textContent;
    const showLoading = this.isDiveSkeletonVisible();
    const loadingMatches =
      Boolean(this.queueEl.querySelector(":scope > .dive__dive-loading")) === showLoading;
    if (
      this.expanded &&
      loadingMatches &&
      !wasHidden &&
      !fromDrag &&
      this.queueHeader?.parentElement === this &&
      sameSlots &&
      nextActiveKey === prevActiveKey &&
      this.virtualRange.top === prevVirtualTop &&
      this.virtualRange.bottom === prevVirtualBottom
    ) {
      this.lastSlots = nextSlots;
      return;
    }
    if (
      !this.expanded &&
      loadingMatches &&
      !wasHidden &&
      !fromDrag &&
      this.queueHeader?.parentElement === this.queueEl &&
      sameSlots &&
      nextActiveKey === prevActiveKey &&
      Boolean(oldOverflow) === Boolean(overflow) &&
      oldOverflowCount === nextOverflowCount
    ) {
      this.lastSlots = nextSlots;
      return;
    }

    this.queueEl.removeAttribute("data-notification-only");
    this.queueEl.removeAttribute("data-queue-hidden");
    this.queueEl.toggleAttribute("data-dive-empty", this.tracks.length === 0);
    if (this.tracks.length === 0) this.syncQueueSummary();
    const useFill = !this.expanded && (this.tracks.length > 0 || showLoading) && !canExpand;
    this.queueEl.classList.toggle("dive__queue--fill", useFill);
    if (useFill) {
      this.queueEl.style.setProperty(
        "--queue-fill-count",
        String(this.tracks.length + Number(showLoading)),
      );
    }
    if (showOverflow) {
      this.queueEl.style.setProperty(
        "--queue-overflow-columns",
        this.visibleCardCount > 1
          ? `repeat(${this.visibleCardCount - 1 - Number(showLoading)}, minmax(0, 1fr)) var(--space-10)${showLoading ? " minmax(0, 1fr)" : ""}`
          : "minmax(0, 1fr)",
      );
    }

    const prevMountedCount = this.mountedCards.size;
    this.mountedCards = nextMounted;
    this.lastSlots = nextSlots;
    this.lastActiveKey = nextActiveKey;

    this.queueEl.hidden = false;
    this.queueHeader?.classList.toggle("dive__queue-header--expanded", this.expanded);
    if (this.expanded && this.queueHeader && this.queueHeader.parentElement !== this)
      this.append(this.queueHeader);
    const scrollTop = this.virtualScrollTarget ?? this.queueEl.scrollTop;
    const spacer = (height: number): HTMLDivElement => {
      const el = document.createElement("div");
      el.className = "dive__queue-spacer";
      el.style.height = `${height}px`;
      el.setAttribute("aria-hidden", "true");
      return el;
    };
    const focused =
      document.activeElement instanceof HTMLElement && this.queueEl.contains(document.activeElement)
        ? document.activeElement
        : null;
    const initialLimit =
      this.expanded &&
      !this.drag?.active &&
      nextCards.length > 12 &&
      prevMountedCount <= this.visibleCardCount
        ? Math.max(6, Math.min(12, this.visibleCardCount * 2))
        : nextCards.length;
    const batchCards =
      initialLimit < nextCards.length ? nextCards.slice(0, initialLimit) : nextCards;
    const deferredCards = initialLimit < nextCards.length ? nextCards.slice(initialLimit) : [];
    const cols = Math.max(1, this.visibleCardCount);
    const estPitch = 64 + (parseFloat(getComputedStyle(this.queueEl).rowGap) || 0);
    const deferredRows = Math.ceil(deferredCards.length / cols);
    const initialBottomHeight = this.virtualRange.bottom + deferredRows * estPitch;
    const bottomSpacer =
      this.expanded && initialBottomHeight > 0 ? spacer(initialBottomHeight) : null;
    const desiredChildren: Node[] = [
      ...(!this.expanded && this.queueHeader ? [this.queueHeader] : []),
      ...(this.expanded && this.virtualRange.top > 0 ? [spacer(this.virtualRange.top)] : []),
      ...batchCards,
      ...(overflow ? [overflow] : []),
      ...(bottomSpacer ? [bottomSpacer] : []),
      ...outgoingClones.map((g) => g.el),
    ];
    const existingLoading = showLoading
      ? this.queueEl.querySelector<HTMLElement>(":scope > .dive__dive-loading")
      : null;
    const desiredSet = new Set<Node>(desiredChildren);
    if (existingLoading) desiredSet.add(existingLoading);
    for (let child = this.queueEl.firstChild; child;) {
      const next = child.nextSibling;
      if (!desiredSet.has(child)) this.queueEl.removeChild(child);
      child = next;
    }
    let cursor = this.queueEl.firstChild;
    for (const node of desiredChildren) {
      if (cursor === node) {
        cursor = cursor.nextSibling;
      } else {
        this.queueEl.insertBefore(node, cursor);
      }
    }
    this.syncDiveLoading();
    for (const { card, entryId } of diveGlintCards) {
      if (this.diveGlintEntryIds.delete(entryId)) this.scheduleDiveGlint(card, entryId);
    }
    if (deferredCards.length > 0 && this.expanded) {
      const gen = this.expandedBatchGen;
      const perFrame = Math.max(4, cols);
      let batchCursor = 0;
      let remainingBottom = initialBottomHeight;
      const appendBatch = (): void => {
        this.expandedBatchFrame = null;
        if (gen !== this.expandedBatchGen || !this.expanded || !this.queueEl) return;
        const frag = document.createDocumentFragment();
        const end = Math.min(deferredCards.length, batchCursor + perFrame);
        for (let i = batchCursor; i < end; i += 1) {
          frag.appendChild(deferredCards[i]!);
        }
        const addedRows = Math.ceil((end - batchCursor) / cols);
        batchCursor = end;
        remainingBottom = Math.max(0, remainingBottom - addedRows * estPitch);
        if (bottomSpacer && bottomSpacer.parentElement === this.queueEl) {
          this.queueEl.insertBefore(frag, bottomSpacer);
          if (remainingBottom > 0) {
            bottomSpacer.style.height = `${remainingBottom}px`;
          } else {
            bottomSpacer.remove();
          }
        } else {
          this.queueEl.appendChild(frag);
        }
        if (batchCursor < deferredCards.length) {
          this.expandedBatchFrame = requestAnimationFrame(appendBatch);
        } else {
          this.syncBackdropHeight();
        }
      };
      this.expandedBatchFrame = requestAnimationFrame(appendBatch);
    }
    if (focused?.isConnected && document.activeElement !== focused)
      focused.focus({ preventScroll: true });
    const overflowCount = overflow?.querySelector<HTMLElement>(".dive__queue-overflow-button span");
    if (
      overflowCount &&
      oldOverflowCount != null &&
      oldOverflowCount !== overflowCount.textContent &&
      !reducedMotion
    ) {
      overflowCount.animate(
        [
          { opacity: 0.35, transform: "scale(1.08)" },
          { opacity: 1, transform: "scale(1)" },
        ],
        { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
      );
    }
    if (nextActiveKey) this.mountedCards.get(nextActiveKey)?.setPlaying(this.playing);
    if (this.expanded) this.queueEl.scrollTop = scrollTop;
    if (this.expanded) {
      requestAnimationFrame(() => {
        if (!this.expanded || !this.queueEl) return;
        this.style.setProperty("--queue-expanded-height", `${this.queueEl.offsetHeight}px`);
        this.syncBackdropHeight();
        syncScrollFade(this.queueEl, true);
      });
      this.virtualScrollTarget = null;
      if (this.drag?.expanded && this.drag.active) this.updateExpandedDrag();
      return;
    }
    syncScrollFade(this.queueEl, this.expanded);
    this.virtualScrollTarget = null;

    const postRect = this.queueEl.getBoundingClientRect();
    if (reducedMotion || postRect.width <= 0) return;

    const exitX = shiftDx === 0 ? 0 : Math.sign(shiftDx) * 24;
    for (const { el } of outgoingClones) {
      const anim = el.animate(
        [
          { transform: "translate3d(0, 0, 0) scale(1)", opacity: 1 },
          { transform: `translate3d(${exitX}px, 8px, 0) scale(0.92)`, opacity: 0 },
        ],
        { duration: EXIT_DURATION_MS, easing: SLIDE_EASING, fill: "forwards" },
      );
      this.trackQueueAnimation(anim, () => el.remove());
    }

    let enterOrder = 0;

    const loadingNode = this.queueEl.querySelector<HTMLElement>(":scope > .dive__dive-loading");
    if (showLoading && !wasLoading && loadingNode) {
      const anim = loadingNode.animate(
        [
          { opacity: 0, transform: "scale(0.96)" },
          { opacity: 1, transform: "scale(1)" },
        ],
        { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
      );
      this.trackQueueAnimation(anim);
    }

    for (const card of nextCards) {
      for (const anim of card.getAnimations()) {
        if (anim.id === "queue-flip") anim.cancel();
      }
      const key = card.dataset.cardKey ?? "";
      const oldRect = oldRects.get(key);
      if (oldRect) {
        const newRect = card.getBoundingClientRect();
        const dx = oldRect.left - newRect.left;
        const rawDy = oldRect.top - newRect.top;
        const dy = Math.abs(rawDy) < 1 ? 0 : rawDy;
        if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5) {
          const anim = card.animate(
            [
              { transform: `translate3d(${dx}px, ${dy}px, 0)` },
              { transform: "translate3d(0, 0, 0)" },
            ],
            { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
          );
          anim.id = "queue-flip";
          this.trackQueueAnimation(anim);
        } else if (!fromDrag && key === nextActiveKey && key !== prevActiveKey) {
          const anim = card.animate(
            [
              { transform: "scale(0.96)" },
              { transform: "scale(1.02)", offset: 0.55 },
              { transform: "scale(1)" },
            ],
            { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
          );
          anim.id = "queue-flip";
          this.trackQueueAnimation(anim);
        }
      } else if (fromDrag) {
        const anim = card.animate(
          [
            { transform: "translateY(8px) scale(0.92)", opacity: 0 },
            { transform: "translateY(0) scale(1)", opacity: 1 },
          ],
          { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
        );
        anim.id = "queue-flip";
        this.trackQueueAnimation(anim);
      } else if (wasLoading && !showLoading && enterOrder === 0) {
        enterOrder += 1;
        const anim = card.animate([{ opacity: 0.35 }, { opacity: 1 }], {
          duration: SLIDE_DURATION_MS,
          easing: SLIDE_EASING,
        });
        anim.id = "queue-flip";
        this.trackQueueAnimation(anim);
      } else {
        const delay = Math.min(enterOrder, 5) * ENTER_STAGGER_MS;
        enterOrder += 1;
        const anim = card.animate(
          [
            { transform: "translateY(8px) scale(0.92)", opacity: 0 },
            { transform: "translateY(0) scale(1)", opacity: 1 },
          ],
          { duration: SLIDE_DURATION_MS, delay, easing: SLIDE_EASING, fill: "backwards" },
        );
        anim.id = "queue-flip";
        this.trackQueueAnimation(anim);
      }
    }
  }
}

if (!customElements.get("dive-block")) {
  customElements.define("dive-block", Dive);
}
