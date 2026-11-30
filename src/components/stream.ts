import { Component } from "../core/component";
import type { AudioPeaks, Track } from "../core/ipc";
import "./music-card";
import type { MusicCard } from "./music-card";
import { closeIcon } from "./close-icon";
import { virtualQueueRange } from "../core/virtual-queue";
import "./stream.css";

const DEFAULT_VISIBLE_QUEUE_CARDS = 6;
const DRAG_THRESHOLD_PX = 6;
const REMOVE_THRESHOLD_PX = 48;
const SLIDE_DURATION_MS = 320;
const EXIT_DURATION_MS = 240;
const ENTER_STAGGER_MS = 35;
const SLIDE_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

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
}

export class Stream extends Component {
  private queueEl: HTMLDivElement | null = null;
  private queueHeader: HTMLDivElement | null = null;
  private expanded = false;
  private clearConfirmTimer: number | null = null;
  private tracks: Track[] = [];
  private activeIndex = -1;
  private previousIndex = -1;
  private playing = false;
  private visibleCardCount = DEFAULT_VISIBLE_QUEUE_CARDS;
  private queueResizeObserver: ResizeObserver | null = null;
  private virtualFrame: number | null = null;
  private virtualScrollTarget: number | null = null;
  private virtualRange = { start: 0, end: 0, top: 0, bottom: 0 };

  private mountedCards = new Map<string, MusicCard>();
  private lastSlots: Array<{ key: string; index: number }> = [];
  private lastActiveKey: string | null = null;
  private drag: DragSession | null = null;
  private suppressClick = false;
  private pendingVisualRects: Map<string, DOMRect> | null = null;
  private pendingFromDrag = false;
  private pendingSync = false;

  protected override render(): void {
    if (!this.queueEl) {
      this.queueEl = this.querySelector<HTMLDivElement>(".stream__queue");
      if (!this.queueEl) {
        this.queueEl = document.createElement("div");
        this.queueEl.className = "stream__queue";
        this.queueEl.hidden = true;
        this.appendChild(this.queueEl);
      }
      this.queueHeader = document.createElement("div");
      this.queueHeader.className = "stream__queue-header";
      const summary = document.createElement("button");
      summary.type = "button";
      summary.className = "stream__queue-summary";
      summary.innerHTML = '<svg class="stream__queue-chevron" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M4 10L8 6L12 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg><span class="stream__queue-summary-text"></span>';
      summary.setAttribute("aria-expanded", "false");
      summary.setAttribute("aria-label", "Показать всю очередь");
      summary.addEventListener("click", () => this.setExpanded(!this.expanded));
      const clear = document.createElement("button");
      clear.type = "button";
      clear.className = "stream__queue-clear";
      clear.innerHTML = '<span class="stream__queue-clear-label">Очистить</span><span class="stream__queue-clear-confirm" aria-hidden="true">Подтвердить очистку</span>';
      clear.setAttribute("aria-label", "Очистить очередь");
      const resetClear = () => {
        if (this.clearConfirmTimer !== null) window.clearTimeout(this.clearConfirmTimer);
        this.clearConfirmTimer = null;
        clear.classList.remove("stream__queue-clear--confirming");
        clear.setAttribute("aria-label", "Очистить очередь");
      };
      clear.addEventListener("blur", resetClear);
      clear.addEventListener("click", () => {
        if (this.clearConfirmTimer !== null) {
          resetClear();
          this.dispatchEvent(new CustomEvent("queue-clear", { bubbles: true, composed: true }));
          return;
        }
        clear.classList.add("stream__queue-clear--confirming");
        clear.setAttribute("aria-label", "Подтвердить очистку очереди");
        this.clearConfirmTimer = window.setTimeout(resetClear, 5000);
      });
      this.queueHeader.append(summary, clear);
      this.bindQueueEvents(this.queueEl);
      this.queueEl.addEventListener("scroll", () => {
        if (!this.expanded || this.virtualFrame !== null) return;
        this.virtualFrame = requestAnimationFrame(() => {
          this.virtualFrame = null;
          const range = this.getVirtualRange();
          if (range.start !== this.virtualRange.start || range.end !== this.virtualRange.end) this.syncQueue();
        });
      }, { passive: true });
    }
    window.addEventListener("keydown", this.onQueueKeyDown);
    document.addEventListener("pointerdown", this.onOutsidePointerDown);
    if (!this.queueResizeObserver && typeof ResizeObserver !== "undefined") {
      this.queueResizeObserver = new ResizeObserver(() => {
        if (!this.queueEl || this.queueEl.hidden) return;
        this.style.setProperty("--queue-backdrop-height", `${Math.ceil(this.queueEl.getBoundingClientRect().height)}px`);
        const style = getComputedStyle(this.queueEl);
        const columns = style.gridTemplateColumns;
        let count = columns && columns !== "none" ? columns.trim().split(/\s+/).length : 0;
        if (this.queueEl.querySelector(":scope > .stream__queue-overflow")) {
          const width = this.queueEl.clientWidth;
          const gap = parseFloat(style.columnGap) || 0;
          const cardWidth = (parseFloat(style.getPropertyValue("--space-16")) || 64) * 2;
          count = width > 0 ? Math.max(1, Math.floor((width + gap) / (Math.min(width, cardWidth) + gap))) : 0;
        }
        if (count < 1) return;
        const columnsChanged = count !== this.visibleCardCount;
        this.visibleCardCount = count;
        const range = this.expanded ? this.getVirtualRange() : null;
        if (!columnsChanged && (!range || (range.start === this.virtualRange.start && range.end === this.virtualRange.end && range.top === this.virtualRange.top && range.bottom === this.virtualRange.bottom))) return;
        if (this.drag?.active) this.pendingSync = true;
        else this.syncQueue();
      });
      this.queueResizeObserver.observe(this.queueEl);
    }
    this.syncQueue();
  }

  disconnectedCallback(): void {
    window.removeEventListener("keydown", this.onQueueKeyDown);
    document.removeEventListener("pointerdown", this.onOutsidePointerDown);
    if (this.clearConfirmTimer !== null) window.clearTimeout(this.clearConfirmTimer);
    this.clearConfirmTimer = null;
    this.queueHeader?.querySelector(".stream__queue-clear")?.classList.remove("stream__queue-clear--confirming");
    this.queueHeader?.querySelector(".stream__queue-clear")?.setAttribute("aria-label", "Очистить очередь");
    this.queueResizeObserver?.disconnect();
    this.queueResizeObserver = null;
    if (this.virtualFrame !== null) cancelAnimationFrame(this.virtualFrame);
    this.virtualFrame = null;
  }

  setQueue(tracks: Track[], activeIndex: number, previousIndex = -1): void {
    this.tracks = tracks;
    this.activeIndex = activeIndex;
    this.previousIndex = previousIndex;
    const summary = this.queueHeader?.querySelector<HTMLElement>(".stream__queue-summary-text");
    if (summary) {
      const count = tracks.length;
      const suffix = count % 10 === 1 && count % 100 !== 11 ? "трек" : count % 10 >= 2 && count % 10 <= 4 && (count % 100 < 12 || count % 100 > 14) ? "трека" : "треков";
      const seconds = Math.floor(tracks.reduce((sum, track) => sum + Math.max(0, Number.isFinite(track.duration_ms) ? track.duration_ms : 0), 0) / 1000);
      const hours = Math.floor(seconds / 3600);
      const minutes = Math.floor(seconds % 3600 / 60);
      const duration = hours > 0 ? `${hours} ч ${minutes} мин` : `${minutes} мин`;
      summary.textContent = `${count} ${suffix} \u2022 ${duration}`;
    }
    if (this.drag?.active) {
      this.pendingSync = true;
      return;
    }
    this.syncQueue();
  }

  private onQueueKeyDown = (event: KeyboardEvent): void => {
    if (event.key !== "Escape" || !this.expanded) return;
    event.preventDefault();
    event.stopPropagation();
    this.setExpanded(false);
    this.queueHeader?.querySelector<HTMLButtonElement>(".stream__queue-summary")?.focus();
  };

  private onOutsidePointerDown = (event: PointerEvent): void => {
    if (!this.expanded || !(event.target instanceof Element) || this.queueEl?.contains(event.target)) return;
    if (event.target.closest("search-view")) {
      this.setExpanded(false);
      return;
    }
    if (event.target.closest("button, a, input, select, textarea, [contenteditable='true']")) return;
    this.setExpanded(false);
  };

  private setExpanded(expanded: boolean): void {
    if (expanded && this.tracks.length <= this.visibleCardCount) return;
    if (expanded && !this.expanded && this.queueEl) {
      const margin = parseFloat(getComputedStyle(this.queueEl).marginTop) || 0;
      this.style.setProperty("--queue-collapsed-height", `${Math.ceil(this.queueEl.getBoundingClientRect().height + margin)}px`);
    }
    this.expanded = expanded && this.tracks.length > 0;
    this.queueEl?.classList.toggle("stream__queue--expanded", this.expanded);
    const summary = this.queueHeader?.querySelector<HTMLButtonElement>(".stream__queue-summary");
    summary?.setAttribute("aria-expanded", String(this.expanded));
    summary?.setAttribute("aria-label", this.expanded ? "Свернуть очередь" : "Показать всю очередь");
    if (this.expanded && this.activeIndex >= 0 && this.queueEl) {
      const style = getComputedStyle(this.queueEl);
      const rowHeight = parseFloat(style.getPropertyValue("--queue-expanded-card-height")) || 64;
      const gap = parseFloat(style.rowGap) || 0;
      const viewport = Math.min(window.innerHeight / 2, 336);
      this.virtualScrollTarget = Math.max(0, Math.floor(this.activeIndex / this.visibleCardCount) * (rowHeight + gap) - viewport / 2);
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
    if (this.expanded) return;
    if (event.button !== 0 || !this.queueEl || this.drag) return;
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
    };
  }

  private onPointerMove(event: PointerEvent): void {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.pointerId || !this.queueEl) return;

    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    const index = Number(drag.card.dataset.queueIndex);
    const activeSlot = drag.cards.findIndex((card) => Number(card.dataset.queueIndex) === this.activeIndex);
    const movable = index !== this.activeIndex && index !== this.previousIndex && (activeSlot < 0 || drag.fromSlot > activeSlot);

    if (!drag.active) {
      if (!movable && dy > -DRAG_THRESHOLD_PX) return;
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
      drag.active = true;
      drag.rects = drag.cards.map((c) => c.getBoundingClientRect());
      drag.slotPitch =
        drag.rects.length >= 2
          ? drag.rects[1]!.left - drag.rects[0]!.left
          : drag.rects[0]?.width ?? 0;
      this.queueEl.classList.add("stream__queue--dragging");
      drag.card.classList.add("music-card--dragging");
      for (const anim of drag.card.getAnimations()) {
        anim.cancel();
      }
      this.queueEl.setPointerCapture(event.pointerId);
    }

    const liftY = dy < 0 ? Math.max(-72, dy * 0.7) : Math.min(14, dy * 0.25);
    const nextRemoving = dy <= -REMOVE_THRESHOLD_PX;
    const scale = nextRemoving ? 0.96 : 1.03;
    const firstMovableSlot = activeSlot >= 0 ? activeSlot + 1 : 0;
    const minDx = ((drag.rects[firstMovableSlot]?.left ?? drag.rects[drag.fromSlot]?.left ?? 0) - (drag.rects[drag.fromSlot]?.left ?? 0));
    drag.card.style.transform = `translate3d(${movable ? Math.max(dx, minDx) : 0}px, ${liftY}px, 0) scale(${scale})`;
    drag.card.style.opacity = nextRemoving ? "0.68" : "";
    drag.card.classList.toggle("music-card--removing", nextRemoving);
    this.queueEl.classList.toggle("stream__queue--removing", nextRemoving);

    const originRect = drag.rects[drag.fromSlot];
    if (!originRect) return;
    const dragCenter = originRect.left + originRect.width * 0.5 + dx;

    let nextTarget = drag.fromSlot;
    if (!nextRemoving && movable) {
      let bestDist = Infinity;
      for (let i = firstMovableSlot; i < drag.rects.length; i += 1) {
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
    const activeSlot = drag.cards.findIndex((card) => Number(card.dataset.queueIndex) === this.activeIndex);
    const movable = Number.isInteger(fromIndex) && fromIndex !== this.activeIndex && fromIndex !== this.previousIndex && (activeSlot < 0 || drag.fromSlot > activeSlot);
    const didRemove = !cancelled && drag.removing && Number.isInteger(fromIndex);
    const didReorder =
      !cancelled &&
      !didRemove &&
      movable &&
      (activeSlot < 0 || drag.targetSlot > activeSlot) &&
      drag.targetSlot !== drag.fromSlot &&
      Number.isInteger(fromIndex) &&
      Number.isInteger(toIndex);

    this.queueEl?.classList.remove("stream__queue--dragging", "stream__queue--removing");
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
        cardRect && !this.prefersReducedMotion()
          ? this.createGhost(drag.card, cardRect)
          : null;
      if (ghost) {
        ghost.classList.add("music-card--removing");
      }

      const removedTrack = this.tracks[fromIndex];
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
        this.animateFromVisualRects(drag.cards, visualRects);
        this.pendingVisualRects = null;
        this.pendingFromDrag = false;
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
      this.pendingVisualRects = visualRects;
      this.pendingFromDrag = true;
      this.pendingSync = false;
      this.dispatchEvent(
        new CustomEvent("queue-reorder", {
          detail: {
            fromIndex,
            toIndex,
            fromSlot: drag.fromSlot,
            toSlot: drag.targetSlot,
          },
          bubbles: true,
          composed: true,
        }),
      );
      if (this.pendingVisualRects) {
        this.animateFromVisualRects(drag.cards, visualRects);
        this.pendingVisualRects = null;
        this.pendingFromDrag = false;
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
    ghost.className = "stream__queue-ghost";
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
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  private getVirtualRange() {
    const style = this.queueEl ? getComputedStyle(this.queueEl) : null;
    const rowHeight = parseFloat(style?.getPropertyValue("--queue-expanded-card-height") ?? "") || 64;
    const gap = parseFloat(style?.rowGap ?? "") || 0;
    const viewport = this.queueEl?.clientHeight || (typeof window === "undefined" ? 336 : Math.min(window.innerHeight / 2, 336));
    return virtualQueueRange(this.tracks.length, this.visibleCardCount, this.virtualScrollTarget ?? this.queueEl?.scrollTop ?? 0, viewport, rowHeight, gap);
  }

  private hasOverflowCard(): boolean {
    if (this.tracks.length <= this.visibleCardCount) return false;
    if (this.activeIndex < 0 || this.activeIndex >= this.tracks.length) return true;
    return this.tracks.length - this.activeIndex - 1 > Math.max(0, this.visibleCardCount - 2);
  }

  private computeVisibleSlots(): Array<{ index: number; key: string }> {
    if (this.expanded) {
      this.virtualRange = this.getVirtualRange();
      const { start, end } = this.virtualRange;
      return this.tracks.slice(start, end).map((track, offset) => ({ index: start + offset, key: `expanded:${track.id}:${start + offset}` }));
    }
    const targetCount = this.hasOverflowCard()
      ? this.visibleCardCount - 1
      : Math.min(this.visibleCardCount, this.tracks.length);
    const indices: number[] = [];
    const seen = new Set<number>();
    const pushIfNew = (idx: number): void => {
      if (idx >= 0 && idx < this.tracks.length && !seen.has(idx) && indices.length < targetCount) {
        seen.add(idx);
        indices.push(idx);
      }
    };

    const hasValidActive =
      this.activeIndex >= 0 && this.activeIndex < this.tracks.length;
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
      for (let i = this.activeIndex + 1; i < this.tracks.length && indices.length < targetCount; i += 1) {
        pushIfNew(i);
      }
    } else {
      for (
        let i = 0;
        i < this.tracks.length && indices.length < targetCount;
        i += 1
      ) {
        pushIfNew(i);
      }
    }

    const occurrences = new Map<string, number>();
    return indices.map((index) => {
      const track = this.tracks[index]!;
      const count = occurrences.get(track.id) ?? 0;
      occurrences.set(track.id, count + 1);
      return {
        index,
        key: count === 0 ? track.id : `${track.id}#${count}`,
      };
    });
  }

  private syncQueue(): void {
    if (!this.queueEl) return;
    const canExpand = this.tracks.length > this.visibleCardCount;
    const showOverflow = !this.expanded && this.hasOverflowCard();
    if (showOverflow) {
      this.queueEl.style.setProperty("--queue-overflow-columns", this.visibleCardCount > 1
        ? `repeat(${this.visibleCardCount - 1}, minmax(0, 1fr)) var(--space-10)`
        : "minmax(0, 1fr)");
    }
    const oldOverflow = this.queueEl.querySelector<HTMLElement>(":scope > .stream__queue-overflow");
    const oldOverflowCount = oldOverflow?.querySelector(".stream__queue-overflow-button span")?.textContent;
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
          [{ opacity: 1, transform: "scale(1)" }, { opacity: 0, transform: "scale(0.92)" }],
          { duration: EXIT_DURATION_MS, easing: SLIDE_EASING, fill: "forwards" },
        );
        animation.onfinish = animation.oncancel = () => oldOverflow.remove();
      }
    }
    if (!canExpand && this.expanded) {
      this.expanded = false;
      this.virtualScrollTarget = null;
      this.queueEl.classList.remove("stream__queue--expanded");
    }
    const summary = this.queueHeader?.querySelector<HTMLButtonElement>(".stream__queue-summary");
    if (summary) {
      summary.disabled = !canExpand;
      if (canExpand) {
        summary.setAttribute("aria-expanded", String(this.expanded));
        summary.setAttribute("aria-label", this.expanded ? "Свернуть очередь" : "Показать всю очередь");
      } else {
        summary.removeAttribute("aria-expanded");
        summary.removeAttribute("aria-label");
      }
    }
    if (this.tracks.length === 0) {
      this.expanded = false;
      this.queueEl.classList.remove("stream__queue--expanded");
      this.pendingVisualRects = null;
      this.pendingFromDrag = false;
      this.queueEl.hidden = true;
      this.queueEl.replaceChildren();
      this.mountedCards.clear();
      this.lastSlots = [];
      this.lastActiveKey = null;
      return;
    }

    const reducedMotion = this.prefersReducedMotion();
    const fromDrag = this.pendingFromDrag;
    const overrideRects = this.pendingVisualRects;
    this.pendingVisualRects = null;
    this.pendingFromDrag = false;

    const wasHidden = this.queueEl.hidden;
    const queueRect = !wasHidden ? this.queueEl.getBoundingClientRect() : null;
    const canMeasureOld = Boolean(!this.expanded && !reducedMotion && queueRect && queueRect.width > 0);
    const oldRects = new Map<string, DOMRect>();
    if (canMeasureOld) {
      for (const [key, card] of this.mountedCards) {
        oldRects.set(key, overrideRects?.get(key) ?? card.getBoundingClientRect());
      }
    }

    const nextSlots = this.computeVisibleSlots();
    const nextKeySet = new Set(nextSlots.map((s) => s.key));
    const nextActiveSlot = nextSlots.find((s) => s.index === this.activeIndex);
    const nextActiveKey = nextActiveSlot?.key ?? null;
    const prevActiveKey = this.lastActiveKey;

    let shiftDx = 0;
    const oldKeysOrder = this.lastSlots.map((s) => s.key);
    if (oldRects.size >= 2) {
      const sortedLefts = Array.from(oldRects.values())
        .map((r) => r.left)
        .sort((a, b) => a - b);
      const pitch =
        sortedLefts.length >= 2 ? sortedLefts[1]! - sortedLefts[0]! : 0;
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
        this.mountedCards.get(key) ??
        (document.createElement("music-card") as MusicCard);
      const isActive = index === this.activeIndex;
      card.dataset.cardKey = key;
      card.dataset.queueIndex = String(index);
      card.setTrack(track);
      card.toggleAttribute("active", isActive);
      card.setPlaying(this.playing && isActive);
      if (this.expanded && !card.querySelector(".stream__expanded-remove")) {
        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "stream__expanded-remove";
        remove.innerHTML = closeIcon;
        remove.setAttribute("aria-label", `Удалить из очереди: ${track.title}`);
        remove.addEventListener("click", (event) => {
          event.stopPropagation();
          const currentIndex = Number(card.dataset.queueIndex);
          const currentTrack = this.tracks[currentIndex];
          if (currentTrack) this.dispatchEvent(new CustomEvent("queue-remove", { detail: { index: currentIndex, track: currentTrack }, bubbles: true, composed: true }));
        });
        card.append(remove);
      }
      nextMounted.set(key, card);
      return card;
    });

    let overflow: HTMLDivElement | null = null;
    if (showOverflow) {
      const shown = new Set(nextSlots.map((slot) => slot.index));
      const active = this.activeIndex >= 0 && this.activeIndex < this.tracks.length ? this.activeIndex : -1;
      const hiddenUpcoming = this.tracks.filter((_, index) => index > active && !shown.has(index));
      overflow = document.createElement("div");
      overflow.className = "stream__queue-overflow";
      const button = document.createElement("button");
      button.type = "button";
      button.className = "music-card reveal-outline stream__queue-overflow-button";
      const count = document.createElement("span");
      count.textContent = String(hiddenUpcoming.length);
      button.append(count);
      button.insertAdjacentHTML("beforeend", '<svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M4 10L8 6L12 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>');
      button.setAttribute("aria-label", `Показать всю очередь: следующих треков скрыто ${hiddenUpcoming.length}`);
      button.addEventListener("click", () => this.setExpanded(true));
      overflow.append(button);
    }

    this.mountedCards = nextMounted;
    this.lastSlots = nextSlots;
    this.lastActiveKey = nextActiveKey;

    this.queueEl.hidden = false;
    const scrollTop = this.virtualScrollTarget ?? this.queueEl.scrollTop;
    const spacer = (height: number): HTMLDivElement => {
      const el = document.createElement("div");
      el.className = "stream__queue-spacer";
      el.style.height = `${height}px`;
      el.setAttribute("aria-hidden", "true");
      return el;
    };
    this.queueEl.replaceChildren(
      ...(this.queueHeader ? [this.queueHeader] : []),
      ...(this.expanded && this.virtualRange.top > 0 ? [spacer(this.virtualRange.top)] : []),
      ...nextCards,
      ...(overflow ? [overflow] : []),
      ...(this.expanded && this.virtualRange.bottom > 0 ? [spacer(this.virtualRange.bottom)] : []),
      ...outgoingClones.map((g) => g.el),
    );
    const overflowCount = overflow?.querySelector<HTMLElement>(".stream__queue-overflow-button span");
    if (overflowCount && oldOverflowCount != null && oldOverflowCount !== overflowCount.textContent && !reducedMotion) {
      overflowCount.animate(
        [{ opacity: 0.35, transform: "scale(1.08)" }, { opacity: 1, transform: "scale(1)" }],
        { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
      );
    }
    if (nextActiveKey) this.mountedCards.get(nextActiveKey)?.setPlaying(this.playing);
    if (this.expanded) this.queueEl.scrollTop = scrollTop;
    this.virtualScrollTarget = null;
    if (this.expanded) return;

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
      anim.onfinish = () => el.remove();
      anim.oncancel = () => el.remove();
    }

    let enterOrder = 0;

    for (const card of nextCards) {
      for (const anim of card.getAnimations()) {
        anim.cancel();
      }
      const key = card.dataset.cardKey ?? "";
      const oldRect = oldRects.get(key);
      if (oldRect) {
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
        } else if (!fromDrag && key === nextActiveKey && key !== prevActiveKey) {
          card.animate(
            [
              { transform: "scale(0.96)" },
              { transform: "scale(1.02)", offset: 0.55 },
              { transform: "scale(1)" },
            ],
            { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
          );
        }
      } else if (fromDrag) {
        card.animate(
          [
            { transform: "translateY(8px)", opacity: 0 },
            { transform: "translateY(0)", opacity: 1 },
          ],
          { duration: SLIDE_DURATION_MS, easing: SLIDE_EASING },
        );
      } else {
        const delay = Math.min(enterOrder, 5) * ENTER_STAGGER_MS;
        enterOrder += 1;
        card.animate(
          [
            { transform: "translateY(8px)", opacity: 0 },
            { transform: "translateY(0)", opacity: 1 },
          ],
          {
            duration: SLIDE_DURATION_MS,
            delay,
            easing: SLIDE_EASING,
            fill: "backwards",
          },
        );
      }
    }
  }
}

if (!customElements.get("stream-block")) {
  customElements.define("stream-block", Stream);
}
